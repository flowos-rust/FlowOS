#!/usr/bin/env python3
"""Use an isolated DHCP peer to check e1000 timed renewal, rebinding and expiry."""
import argparse
from pathlib import Path
import shutil
import socket
import struct
import subprocess
from tempfile import TemporaryDirectory
from threading import Event, Thread
import time

from net_reconnect_qemu import terminal
from pe_address_wait_qemu import DEFAULT_KERNEL, build_disk
from usb_fat_qemu import Qmp, regular, wait_text

BCAST = b'\xff' * 6
BCAST_IP = b'\xff' * 4
ZERO = b'\0' * 4
FIRST, SECOND = b'\xc0\x00\x02\x01', b'\xc0\x00\x02\x02'
ORIGINAL, REPLACEMENT = b'\xc0\x00\x02\x10', b'\xc0\x00\x02\x11'
SERVER_MAC = b'\x02\x00\x00\x00\x00\x02'
CLIENT_MAC = b'\x52\x54\x00\x12\x34\x56'
REQUESTS = ('initial', 'renew', 'renew silent', 'rebind', 'final renew', 'final rebind', 'expired discover')
COOKIE = b'\x63\x82\x53\x63'


def checksum(data):
    words = struct.unpack(f'!{(len(data) + 1) // 2}H', data + b'\0' * (len(data) % 2))
    summed = sum(words)
    while summed >> 16:
        summed = (summed & 0xffff) + (summed >> 16)
    return (~summed) & 0xffff


def options(data):
    pos = 0
    found = {}
    while pos < len(data):
        code = data[pos]
        pos += 1
        if code == 0:
            continue
        if code == 255:
            return found
        count = data[pos]
        pos += 1
        assert pos + count <= len(data)
        found[code] = data[pos:pos + count]
        pos += count
    raise AssertionError('no DHCP option end')


def datagram(dst_mac, src_ip, dst_ip, body):
    udp = struct.pack('!HHHH', 67, 68, 8 + len(body), 0) + body
    ip = struct.pack('!BBHHHBBH4s4s', 0x45, 0, 20 + len(udp), 0, 0, 64, 17, 0, src_ip, dst_ip)
    ip = ip[:10] + struct.pack('!H', checksum(ip)) + ip[12:]
    return dst_mac + SERVER_MAC + b'\x08\x00' + ip + udp


class Peer:
    def __init__(self, wire):
        self.wire = wire
        self.wire.settimeout(.1)
        self.stop = Event()
        self.allow_new = Event()
        self.thread = Thread(target=self.loop, daemon=True)
        self.error = None
        self.seen = []
        self.arp_claims = []
        self.sent_xids = {}

    def send(self, frame):
        self.wire.sendall(struct.pack('!I', len(frame)) + frame)

    def probe(self, target):
        self.send(BCAST + SERVER_MAC + b'\x08\x06\x00\x01\x08\x00\x06\x04\x00\x01'
                  + SERVER_MAC + FIRST + b'\0' * 6 + target)

    def reply(self, request, kind, address, server=FIRST, broadcast=True):
        p = bytearray(240)
        p[:3] = b'\x02\x01\x06'
        p[4:8] = request[4:8]
        p[16:20] = address
        p[28:34] = request[28:34]
        p[236:240] = COOKIE
        for code, data in ((53, bytes([kind])), (54, server), (51, (12).to_bytes(4, 'big')),
                           (58, (3).to_bytes(4, 'big')), (59, (8).to_bytes(4, 'big')),
                           (1, b'\xff\xff\xff\x00'), (3, FIRST), (6, FIRST)):
            p.extend(bytes([code, len(data)]) + data)
        p.append(255)
        self.send(datagram(BCAST if broadcast else CLIENT_MAC, server,
                           BCAST_IP if broadcast else address, p))

    def receive(self, frame):
        if frame[6:12] != CLIENT_MAC:
            return
        if frame[12:14] == b'\x08\x06' and len(frame) >= 42:
            op = frame[20:22]
            target = frame[38:42]
            if op == b'\0\1' and target in (FIRST, SECOND):
                self.send(CLIENT_MAC + SERVER_MAC + b'\x08\x06\x00\x01\x08\x00\x06\x04\x00\x02'
                          + SERVER_MAC + target + CLIENT_MAC + frame[28:32])
            elif op == b'\0\2':
                self.arp_claims.append(frame[28:32])
            return
        if len(frame) < 282 or frame[12:14] != b'\x08\x00' or frame[23] != 17:
            return
        assert frame[14] == 0x45
        if frame[34:38] != b'\0\x44\0\x43':
            return
        length = struct.unpack_from('!H', frame, 38)[0]
        packet = frame[42:34 + length]
        assert packet[:3] == b'\x01\x01\x06' and packet[236:240] == COOKIE
        opts = options(packet[240:])
        source, target, ciaddr = frame[26:30], frame[30:34], packet[12:16]
        stage = len(self.seen)
        if opts[53] == b'\x01':
            assert source == ciaddr == ZERO and target == BCAST_IP and frame[:6] == BCAST
            if stage == 0:
                self.reply(packet, 2, ORIGINAL)
            elif stage >= 6:
                if stage == 6:
                    self.seen.append('expired discover')
                if self.allow_new.is_set():
                    self.reply(packet, 2, REPLACEMENT)
            return
        assert opts[53] == b'\x03'
        if ciaddr == ZERO:
            assert source == ZERO and target == BCAST_IP and frame[:6] == BCAST
            expected = ORIGINAL if stage == 0 else REPLACEMENT
            assert opts[50] == expected and opts[54] == FIRST
            if stage == 0:
                self.seen.append('initial')
            else:
                assert stage >= 7 and self.allow_new.is_set()
            self.reply(packet, 5, expected)
            return
        if ciaddr == REPLACEMENT:
            # The test already proved acquisition after expiration.
            return
        assert source == ciaddr == ORIGINAL and 50 not in opts and 54 not in opts
        assert stage in range(1, 6), (stage, source, target)
        self.sent_xids[stage] = packet[4:8]
        if stage in (1, 2, 4):
            assert target == (FIRST if stage != 4 else SECOND) and frame[:6] == SERVER_MAC
        else:
            assert target == BCAST_IP and frame[:6] == BCAST
        self.seen.append(REQUESTS[stage])
        if stage == 1:
            self.reply(packet, 5, ORIGINAL, broadcast=False)
        elif stage == 3:
            self.reply(packet, 5, ORIGINAL, SECOND, broadcast=True)

    def loop(self):
        pending = bytearray()
        try:
            while not self.stop.is_set():
                try:
                    data = self.wire.recv(65536)
                except TimeoutError:
                    continue
                if not data:
                    break
                pending.extend(data)
                while len(pending) >= 4:
                    size = struct.unpack_from('!I', pending)[0]
                    assert 14 <= size <= 2048
                    if len(pending) < 4 + size:
                        break
                    frame = bytes(pending[4:4 + size])
                    del pending[:4 + size]
                    self.receive(frame)
        except (AssertionError, OSError, IndexError, KeyError, struct.error) as error:
            if not self.stop.is_set():
                self.error = error

    def wait(self, condition, note, timeout=5):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if self.error is not None:
                raise RuntimeError(f'DHCP fixture failed after {self.seen}') from self.error
            if condition():
                return
            time.sleep(.05)
        raise RuntimeError(f'{note}; observed {self.seen}, ARP claims {self.arp_claims}')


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
    with TemporaryDirectory(prefix='flow-dhcp-lease-') as tmp:
        tmp = Path(tmp)
        vars_copy = tmp / 'vars.fd'
        shutil.copyfile(fw_vars, vars_copy)
        disk = build_disk(tmp, kernel)
        host, guest = socket.socketpair()
        with host, guest, (out / 'qemu.stderr').open('wb') as stderr:
            peer = Peer(host)
            cmd = ['qemu-system-x86_64']
            if args.firmware:
                cmd += ['-L', str(args.firmware)]
            cmd += ['-machine', 'q35,accel=tcg', '-m', '768', '-display', 'none',
                    '-vga', 'none', '-device', 'virtio-gpu-pci', '-monitor', 'none',
                    '-qmp', 'stdio', '-no-reboot', '-serial', f'file:{log}',
                    '-drive', f'if=pflash,format=raw,readonly=on,file={code}',
                    '-drive', f'if=pflash,format=raw,file={vars_copy}',
                    '-drive', f'if=none,format=raw,snapshot=on,file={disk},id=flow',
                    '-device', 'nvme,drive=flow,serial=FLOWDHCPLEASE,bootindex=1',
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
                    peer.wait(lambda: bool(peer.seen), 'no initial lease', 45)
                    wait_text(log, 'NET DHCP 192.0.2.16 mask', 8)
                    wait_text(log, 'desktop: System + Files open', 30)
                    peer.probe(ORIGINAL)
                    peer.wait(lambda: ORIGINAL in peer.arp_claims, 'bound address did not answer ARP')
                    wait_text(log, 'NET DHCP lease renewed', 10)
                    wait_text(log, 'NET DHCP lease rebound', 15)
                    wait_text(log, 'NET DHCP lease expired; IPv4 cleared', 17)
                    peer.wait(lambda: tuple(peer.seen) == REQUESTS, 'missing timed packets')
                    assert peer.sent_xids[2] != peer.sent_xids[3]
                    before = peer.arp_claims.count(ORIGINAL)
                    peer.probe(ORIGINAL)
                    time.sleep(1)
                    assert peer.arp_claims.count(ORIGINAL) == before, 'expired address still answered ARP'
                    q.key('meta_l', 'r')
                    wait_text(log, "shortcut: Win+R typed 'run '", 4)
                    for _ in range(4):
                        q.key('backspace')
                    terminal(q, 'net')
                    time.sleep(2)
                    q.shot(out / 'expired.ppm')
                    peer.allow_new.set()
                    wait_text(log, 'NET DHCP reconnected 192.0.2.17', 16)
                    peer.probe(REPLACEMENT)
                    peer.wait(lambda: REPLACEMENT in peer.arp_claims, 'replacement address did not answer ARP')
                    terminal(q, 'net')
                    time.sleep(2)
                    q.shot(out / 'reacquired.ppm')
                finally:
                    peer.stop.set()
                    if proc.poll() is None:
                        proc.terminate()
                    proc.wait(timeout=5)
                    peer.thread.join(timeout=2)
    print('e1000: T1 unicast renewal, T2 broadcast rebind, expiry and fresh address proved')


if __name__ == '__main__':
    main()
