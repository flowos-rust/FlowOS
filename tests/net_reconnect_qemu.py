#!/usr/bin/env python3
"""Exercise real e1000 carrier loss, fresh DHCP and loopback HTTP in QEMU."""
import argparse
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
from threading import Thread
import time

from pe_address_wait_qemu import DEFAULT_KERNEL, build_disk
from usb_fat_qemu import Qmp, regular, wait_text


@contextmanager
def web_fixture():
    receipts = []

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            body = b'Loopback received ' + self.path.encode('ascii') + b'\n'
            self.send_response(200)
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            receipts.append(self.path)

    with HTTPServer(('127.0.0.1', 0), Handler) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server.server_port, receipts
        finally:
            server.shutdown()
            thread.join()


def terminal(q, text):
    for char in text:
        q.key({' ': 'spc', '.': 'dot', '/': 'slash'}.get(char, char))
    q.key('ret')


def expect_requests(receipts, paths):
    for _ in range(50):
        if receipts == paths:
            return
        time.sleep(.1)
    raise RuntimeError(f'expected loopback HTTP paths {paths}, got {receipts}')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--kernel', type=Path, default=DEFAULT_KERNEL)
    parser.add_argument('--firmware', type=Path)
    parser.add_argument('--start-disconnected', action='store_true')
    for flag in ('code', 'vars', 'out'):
        parser.add_argument('--' + flag, type=Path, required=True)
    args = parser.parse_args()
    kernel, code, fw_vars = map(regular, (args.kernel, args.code, args.vars))
    args.out.mkdir(parents=True, exist_ok=False)
    out = args.out.resolve()
    log = out / 'flow.serial'
    with TemporaryDirectory(prefix='flow-net-reconnect-') as tmp, web_fixture() as (port, receipts):
        tmp = Path(tmp)
        vars_copy = tmp / 'vars.fd'
        shutil.copyfile(fw_vars, vars_copy)
        disk = build_disk(tmp, kernel)
        cmd = ['qemu-system-x86_64']
        if args.firmware:
            cmd += ['-L', str(args.firmware)]
        if args.start_disconnected:
            cmd += ['-S']
        cmd += ['-machine', 'q35,accel=tcg', '-m', '768', '-display', 'none',
                '-vga', 'none', '-device', 'virtio-gpu-pci', '-monitor', 'none',
                '-qmp', 'stdio', '-no-reboot', '-serial', f'file:{log}',
                '-drive', f'if=pflash,format=raw,readonly=on,file={code}',
                '-drive', f'if=pflash,format=raw,file={vars_copy}',
                '-drive', f'if=none,format=raw,snapshot=on,file={disk},id=flow',
                '-device', 'nvme,drive=flow,serial=FLOWRECONNECT,bootindex=1',
                '-netdev', 'user,id=fixture', '-device', 'e1000,id=flowlan,netdev=fixture,romfile=']
        with (out / 'qemu.stderr').open('wb') as stderr, subprocess.Popen(
            cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=stderr
        ) as proc:
            q = Qmp(proc)
            try:
                q.message()
                q.call('qmp_capabilities')
                if args.start_disconnected:
                    q.call('set_link', name='flowlan', up=False)
                    q.call('cont')
                wait_text(log, 'desktop: System + Files open', 60)
                time.sleep(2)
                q.key('meta_l', 'r')
                wait_text(log, "shortcut: Win+R typed 'run '", 4)
                for _ in range(4):
                    q.key('backspace')
                paths = []
                if args.start_disconnected:
                    wait_text(log, 'link down, DHCP skipped', 2)
                else:
                    wait_text(log, 'NET DHCP 10.0.2.15 mask', 2)
                    terminal(q, f'http 10.0.2.2 {port} /before')
                    paths.append('/before')
                    expect_requests(receipts, paths)
                    q.call('set_link', name='flowlan', up=False)
                    wait_text(log, 'NET link down, IPv4 lease and routes cleared', 4)
                terminal(q, 'net')
                terminal(q, f'http 10.0.2.2 {port} /down')
                time.sleep(2)
                if receipts != paths:
                    raise RuntimeError(f'link-down HTTP unexpectedly reached the host: {receipts}')
                q.shot(out / 'link-down.ppm')
                q.call('set_link', name='flowlan', up=True)
                wait_text(log, 'NET link up, starting fresh DHCP', 5)
                wait_text(log, 'NET DHCP reconnected 10.0.2.15', 9)
                terminal(q, 'net')
                terminal(q, f'http 10.0.2.2 {port} /after')
                paths.append('/after')
                expect_requests(receipts, paths)
                time.sleep(2)
                q.shot(out / 'result.ppm')
            finally:
                if proc.poll() is None:
                    proc.terminate()
                proc.wait(timeout=5)
    print(f'e1000 DHCP on carrier return and loopback HTTP verified: {out}')


if __name__ == '__main__':
    main()
