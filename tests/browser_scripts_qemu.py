#!/usr/bin/env python3
"""Verify script text stays inert in Flow's browser against a loopback fixture."""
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

HTML = b'''<!doctype html><head><title>Script boundary check</title>
<noscript><style>p {display:none}</style></noscript>
<style>p {color:blue}</style></head><body>
<h1>Visible before</h1><script src="/worker.js">ignored</script>
<SCRIPT TYPE="text/example">ignored </script-data><style>h1 {display:none}</style>
<a href="/wrong">Script text must not appear</a></SCRIPT >
<script type="MoDuLe" src="/module.js"></script><script type="importmap">{}</script>
<script type="speculationrules">{}</script>
<!-- comment > stays hidden --><p title="a > b">Visible after</p>
<p>2 < 3 and 4 > 1</p><script-data>Custom element text</script-data>
<form action="/feedback"><p>Feedback form with a notes field</p>
<input name="subject"><textarea name="notes">Draft notes</textarea></form>
<noscript><p>JavaScript is off. <a href="/guide">Read the static guide</a>.</p></noscript>
<template><template><p>Inner draft</p><script src="/template.js"></script></template>
<style>p {display:none}</style><p>Outer draft</p></template>
<p>Visible after the template</p></body>'''


@contextmanager
def fixture():
    paths = []

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            paths.append(self.path)
            body = HTML if self.path == '/' else b''
            self.send_response(200 if body else 404)
            self.send_header('Content-Type', 'text/html')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    with HTTPServer(('127.0.0.1', 0), Handler) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server.server_port, paths
        finally:
            server.shutdown()
            thread.join()


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--kernel', type=Path, default=DEFAULT_KERNEL)
    p.add_argument('--firmware', type=Path)
    for arg in ('code', 'vars', 'out'):
        p.add_argument('--' + arg, type=Path, required=True)
    args = p.parse_args()
    kernel, code, fw_vars = map(regular, (args.kernel, args.code, args.vars))
    args.out.mkdir(parents=True)
    out = args.out.resolve()
    log = out / 'flow.serial'
    with TemporaryDirectory(prefix='flow-script-qemu-') as tmp, fixture() as (port, paths):
        tmp = Path(tmp)
        vars_copy = tmp / 'vars.fd'
        shutil.copyfile(fw_vars, vars_copy)
        disk = build_disk(tmp, kernel)
        cmd = ['qemu-system-x86_64']
        if args.firmware:
            cmd += ['-L', str(args.firmware)]
        cmd += ['-machine', 'q35,accel=tcg', '-m', '768', '-display', 'none',
                '-vga', 'none', '-device', 'virtio-gpu-pci', '-monitor', 'none',
                '-qmp', 'stdio', '-no-reboot', '-serial', f'file:{log}',
                '-drive', f'if=pflash,format=raw,readonly=on,file={code}',
                '-drive', f'if=pflash,format=raw,file={vars_copy}',
                '-drive', f'if=none,format=raw,snapshot=on,file={disk},id=flow',
                '-device', 'nvme,drive=flow,serial=FLOWWEB,bootindex=1',
                '-global', 'e1000.romfile=',
                '-nic', 'user,model=e1000']
        with (out / 'qemu.stderr').open('wb') as stderr, subprocess.Popen(
            cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=stderr
        ) as proc:
            q = Qmp(proc)
            try:
                q.message()
                q.call('qmp_capabilities')
                wait_text(log, 'desktop: System + Files open', 45)
                q.call('input-send-event', events=[
                    {'type':'rel','data':{'axis':'x','value':-71}},
                    {'type':'rel','data':{'axis':'y','value':343}}])
                for down in (True, False):
                    q.call('input-send-event', events=[{'type':'btn','data':{'button':'left','down':down}}])
                    time.sleep(.15)
                time.sleep(2)
                q.key('esc')
                for ch in f'10.0.2.2:{port}':
                    if ch == ':':
                        q.key('shift', 'semicolon')
                    else:
                        q.key('dot' if ch == '.' else ch)
                    time.sleep(.18)
                q.shot(out / 'address.ppm')
                q.key('ret')
                wait_text(log, 'scripts-skipped=5', 10)
                wait_text(log, 'desktop: browser RAM receipt', 10)
                time.sleep(5)  # Give the TCG desktop time to present the loaded page.
                q.shot(out / 'result.ppm')
                lines = log.read_text().splitlines()
                status = next(line for line in lines if 'scripts-skipped=5' in line)
                ram = next(line for line in lines if 'desktop: browser RAM receipt' in line)
                expected_body_bytes = len(b'ignored') + len(
                    b'ignored </script-data><style>h1 {display:none}</style>\n'
                    b'<a href="/wrong">Script text must not appear</a>') + len(b'{}{}')
                if ('css-rules=1' not in status or 'links=1 ' not in status
                        or 'scripts-with-src=2 ' not in status or 'scripts-with-type=4 ' not in status
                        or f'script-body-bytes={expected_body_bytes} ' not in status
                        or 'scripts-unclosed=0 ' not in status
                        or 'scripts-classic=1 scripts-module=1 scripts-import-map=1 ' not in status
                        or 'scripts-speculation-rules=1 scripts-data-or-unknown=1 ' not in status
                        or 'text=174 ' not in status or 'form=0 ' not in ram or paths != ['/']):
                    raise RuntimeError(f'unexpected browser receipt: {status}; {ram}; requests: {paths}')
            finally:
                if proc.poll() is None:
                    proc.terminate()
                proc.wait(timeout=5)
    print(f'Browser left scripts inert; its only request was for the page. Evidence: {out}')


if __name__ == '__main__':
    main()
