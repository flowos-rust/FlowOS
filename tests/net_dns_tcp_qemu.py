#!/usr/bin/env python3
"""Check DNS UDP and TCP interoperability against an isolated synthetic peer."""
import argparse
from pathlib import Path
import shutil
import socket
import struct
import subprocess
from tempfile import TemporaryDirectory
import time

from net_dhcp_lease_qemu import (BCAST, BCAST_IP, CLIENT_MAC, COOKIE, FIRST, ORIGINAL,
                                SERVER_MAC, Peer, checksum, datagram)
from net_reconnect_qemu import terminal
from pe_address_wait_qemu import DEFAULT_KERNEL, build_disk
from usb_fat_qemu import Qmp, regular, wait_text

UDP = b'\x03udp\x04test\0\0\1\0\1'
SPLIT = b'\x05split\x04test\0\0\1\0\1'
BIG = b'\x03big\x04test\0\0\1\0\1'
EARLY = b'\x05early\x04test\0\0\1\0\1'
ANSWER = b'\xc0\x0c\0\1\0\1\0\0\0\x1e\0\4'
FIN, SYN, RST, PSH, ACK = 1, 2, 4, 8, 16


def ipv4(protocol, body):
    ip = struct.pack('!BBHHHBBH4s4s', 0x45, 0, 20 + len(body), 0, 0, 64, protocol, 0,
                     FIRST, ORIGINAL)
    ip = ip[:10] + struct.pack('!H', checksum(ip)) + ip[12:]
    return CLIENT_MAC + SERVER_MAC + b'\x08\x00' + ip + body


def answer(query, addr=None, question=None):
    flags, count, records = (0x8380, 0, b'') if addr is None else (0x8180, 1, ANSWER + addr)
    return query[:2] + struct.pack('!HHHHH', flags, 1, count, 0, 0) + (question or query[12:]) + records


class DnsPeer(Peer):
    def __init__(self, wire):
        super().__init__(wire)
        self.dns = []
        self.pending_query = None
        self.session = None

    def reply(self, request, kind, address, server=FIRST, broadcast=True):
        # Keep the lease valid for the whole DNS experiment.
        packet = bytearray(240)
        packet[:3] = b'\x02\x01\x06'
        packet[4:8], packet[16:20], packet[28:34] = request[4:8], address, request[28:34]
        packet[236:240] = COOKIE
        for code, data in ((53, bytes([kind])), (54, server), (51, (300).to_bytes(4, 'big')),
                           (1, b'\xff\xff\xff\x00'), (3, FIRST), (6, FIRST)):
            packet.extend(bytes([code, len(data)]) + data)
        packet.append(255)
        self.send(datagram(BCAST if broadcast else CLIENT_MAC, server,
                           BCAST_IP if broadcast else address, packet))

    def tcp(self, port, seq, ack, flags, payload=b''):
        seq, ack = seq & 0xffffffff, ack & 0xffffffff
        header = struct.pack('!HHIIBBHHH', 53, port, seq, ack, 5 << 4, flags, 8192, 0, 0)
        body = header + payload
        pseudo = FIRST + ORIGINAL + struct.pack('!BBH', 0, 6, len(body))
        self.send(ipv4(6, body[:16] + struct.pack('!H', checksum(pseudo + body)) + body[18:]))

    def receive(self, frame):
        if frame[6:12] != CLIENT_MAC or frame[12:14] != b'\x08\x00' or frame[30:34] != FIRST:
            return super().receive(frame)
        protocol = frame[23]
        if protocol not in (6, 17) or frame[36:38] != b'\0\x35':
            return super().receive(frame)
        assert frame[14] == 0x45 and frame[26:30] == ORIGINAL and frame[:6] == SERVER_MAC
        end = 14 + struct.unpack_from('!H', frame, 16)[0]
        port = struct.unpack_from('!H', frame, 34)[0]
        if protocol == 17:
            query = frame[42:end]
            question = query[12:]
            assert struct.unpack_from('!HHHHH', query, 2) == (0x100, 1, 0, 0, 0)
            assert question in (UDP, SPLIT, BIG, EARLY), question
            if question == UDP:
                responses = (answer(query, question=SPLIT), answer(query, b'\xc6\x33\x64\x08'))
                self.dns.append('udp')
            else:
                self.pending_query = query
                responses = (answer(query),)
                self.dns.append('truncated')
            for response in responses:
                self.send(ipv4(17, struct.pack('!HHHH', 53, port, 8 + len(response), 0) + response))
            return

        seq, ack = struct.unpack_from('!II', frame, 38)
        flags, start = frame[47], 34 + (frame[46] >> 4) * 4
        payload = frame[start:end]
        if flags == SYN:
            assert self.pending_query is not None, 'TCP attempted without a matching truncated response'
            self.session = {'port': port, 'seq': 700, 'ack': seq + 1, 'query': bytearray(), 'tail': b''}
            self.tcp(port, 700, seq + 1, SYN | ACK)
            self.session['seq'] += 1
            return
        s = self.session
        assert s is not None and port == s['port']
        if flags & RST:
            self.dns.append('rejected')
            self.pending_query = self.session = None
        elif flags & FIN:
            assert self.pending_query[12:] == SPLIT
            self.tcp(port, s['seq'], seq + 1, FIN | ACK)
            self.dns.append('split passed')
        elif payload:
            assert seq == s['ack'] & 0xffffffff
            s['query'].extend(payload)
            s['ack'] += len(payload)
            expected = struct.pack('!H', len(self.pending_query)) + self.pending_query
            assert expected.startswith(s['query'])
            if s['query'] != expected:
                self.tcp(port, s['seq'], s['ack'], ACK)
                return
            question = self.pending_query[12:]
            if question == BIG:
                self.tcp(port, s['seq'], s['ack'], PSH | ACK, struct.pack('!H', 4097))
                return
            if question == EARLY:
                self.tcp(port, s['seq'], s['ack'], PSH | FIN | ACK, b'\0\x40\x00')
                return
            assert question == SPLIT
            reply = answer(self.pending_query, b'\xc6\x33\x64\x09')
            # The next length byte and message only go out once Flow ACKs the first.
            response = struct.pack('!H', len(reply)) + reply
            self.tcp(port, s['seq'], s['ack'], PSH | ACK, response[:1])
            s['seq'] += 1
            s['tail'] = response[1:]
        elif s['tail'] and ack == s['seq']:
            self.tcp(port, s['seq'], s['ack'], PSH | ACK, s['tail'])
            s['seq'] += len(s['tail'])
            s['tail'] = b''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--kernel', type=Path, default=DEFAULT_KERNEL)
    parser.add_argument('--firmware', type=Path)
    for name in ('code', 'vars', 'out'):
        parser.add_argument('--' + name, type=Path, required=True)
    args = parser.parse_args()
    kernel, code, fw_vars = map(regular, (args.kernel, args.code, args.vars))
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    log = out / 'flow.serial'
    with TemporaryDirectory(prefix='flow-dns-tcp-') as tmp:
        tmp = Path(tmp)
        vars_copy = tmp / 'vars.fd'
        shutil.copyfile(fw_vars, vars_copy)
        disk = build_disk(tmp, kernel)
        host, guest = socket.socketpair()
        with host, guest, (out / 'qemu.stderr').open('wb') as stderr:
            peer = DnsPeer(host)
            cmd = ['qemu-system-x86_64']
            if args.firmware:
                cmd += ['-L', str(args.firmware)]
            cmd += ['-machine', 'q35,accel=tcg', '-m', '768', '-display', 'none',
                    '-vga', 'none', '-device', 'virtio-gpu-pci', '-monitor', 'none',
                    '-qmp', 'stdio', '-no-reboot', '-serial', f'file:{log}',
                    '-drive', f'if=pflash,format=raw,readonly=on,file={code}',
                    '-drive', f'if=pflash,format=raw,file={vars_copy}',
                    '-drive', f'if=none,format=raw,snapshot=on,file={disk},id=flow',
                    '-device', 'nvme,drive=flow,serial=FLOWDNSTCP,bootindex=1',
                    '-netdev', f'socket,id=fixture,fd={guest.fileno()}',
                    '-device', 'e1000,netdev=fixture,romfile=,mac=52:54:00:12:34:56']
            peer.thread.start()
            with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=stderr,
                                  pass_fds=(guest.fileno(),)) as proc:
                guest.close()
                q = Qmp(proc)
                try:
                    q.message()
                    q.call('qmp_capabilities')
                    wait_text(log, 'NET DHCP 192.0.2.16 mask', 45)
                    wait_text(log, 'desktop: System + Files open', 30)
                    time.sleep(2)
                    q.key('meta_l', 'r')
                    wait_text(log, "shortcut: Win+R typed 'run '", 4)
                    for _ in range(4):
                        q.key('backspace')
                    for name, marker, count in [('udp', 'udp', 1), ('split', 'split passed', 1),
                                                ('big', 'rejected', 1), ('early', 'rejected', 2)]:
                        terminal(q, f'dns {name}.test')
                        peer.wait(lambda: peer.dns.count(marker) == count, f'DNS test {name}', 12)
                        time.sleep(1)
                    q.shot(out / 'dns.ppm')
                    assert peer.dns == ['udp', 'truncated', 'split passed', 'truncated',
                                        'rejected', 'truncated', 'rejected'], peer.dns
                finally:
                    peer.stop.set()
                    if proc.poll() is None:
                        proc.terminate()
                    proc.wait(timeout=5)
                    peer.thread.join(timeout=2)
    print('DNS: matching UDP answer, split TCP framing, oversize and early-EOF rejection passed')


if __name__ == '__main__':
    main()
