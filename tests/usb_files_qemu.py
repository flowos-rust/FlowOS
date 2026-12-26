#!/usr/bin/env python3
"""Bounded interactive Files GUI FAT-on-USB smoke test. Regular images ONLY.

Provide a rebuilt Flow trial and an expendable regular FAT16/FAT32 image
holding a 600-byte root FLOWTEST.TXT with known content. Both are opened
without persistent writes. The test verifies the serial outcomes and
saves screenshots of the native Files GUI for content inspection.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import select
import shutil
import stat
import subprocess
import time

def regular(p):
    if not stat.S_ISREG(p.lstat().st_mode):
        raise ValueError(f"not a regular file: {p}")
    return p.resolve()

def digest(p):
    h = hashlib.sha256()
    with p.open("rb") as f:
        for b in iter(lambda: f.read(1024 * 1024), b""):
            h.update(b)
    return h.hexdigest()

class Qmp:
    def __init__(self, proc):
        self.proc = proc
        self.buffer = b""
    def message(self):
        deadline = time.monotonic() + 10
        while b"\n" not in self.buffer:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not select.select([self.proc.stdout], [], [], remaining)[0]:
                raise TimeoutError("QMP read")
            chunk = os.read(self.proc.stdout.fileno(), 8192)
            if not chunk:
                raise RuntimeError("QEMU exited during QMP read")
            self.buffer += chunk
        line, self.buffer = self.buffer.split(b"\n", 1)
        return json.loads(line)
    def call(self, execute, **args):
        request = json.dumps({"execute": execute, "arguments": args}) + "\n"
        self.proc.stdin.write(request.encode()); self.proc.stdin.flush()
        while True:
            response = self.message()
            if "error" in response:
                raise RuntimeError(f"QMP: {response['error']}")
            if "return" in response:
                return response["return"]
    def key(self, *keys):
        self.call("send-key", keys=[{"type":"qcode","data":k} for k in keys], **{"hold-time":70})
        time.sleep(.14)
    def text(self, s):
        for c in s:
            self.key({" ":"spc", ".":"dot"}.get(c,c))
        self.key("ret")
    def shot(self, p):
        self.call("screendump", filename=str(p))

def wait_text(serial, text, seconds):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if serial.exists() and text in serial.read_text(errors="replace"):
            return
        time.sleep(.25)
    raise RuntimeError(f"missing serial evidence: {text}")

def main():
    ap = argparse.ArgumentParser(description=__doc__)
    for arg in ("qemu", "firmware", "code", "vars", "trial", "usb", "out"):
        ap.add_argument("--" + arg, required=True, type=Path)
    a = ap.parse_args()
    trial, usb = regular(a.trial), regular(a.usb)
    if trial == usb:
        raise ValueError("must use a distinct disposable USB image")
    a.out.mkdir(parents=True, exist_ok=False)
    out = a.out.resolve()
    vars_copy = out / "vars.fd"
    shutil.copyfile(regular(a.vars), vars_copy)
    serial = out / "flow.serial"
    trace_events = out / "trace-events.txt"
    trace_events.write_text("usb_msd_*\nscsi_disk_new_request\n")
    before = (digest(trial), digest(usb))
    args = [
       str(a.qemu), "-L", str(a.firmware), "-machine", "q35,accel=tcg", "-m", "768",
       "-display", "none", "-vga", "std", "-net", "none", "-no-reboot",
       "-snapshot", "-qmp", "stdio", "-monitor", "none", "-serial", "file:"+str(serial),
       "-drive", "if=pflash,format=raw,readonly=on,file="+str(regular(a.code)),
       "-drive", "if=pflash,format=raw,file="+str(vars_copy),
       "-device", "ahci,id=flowahci", "-drive", "if=none,format=raw,id=flowdisk,file="+str(trial),
       "-device", "ide-hd,drive=flowdisk,bus=flowahci.0,bootindex=1",
       "-device", "qemu-xhci,id=xhci,p2=4,p3=0",
       "-device", "usb-kbd,bus=xhci.0,port=1", "-device", "usb-mouse,bus=xhci.0,port=2",
       "-drive", "if=none,format=raw,readonly=on,id=usbstorage,file="+str(usb),
       "-device", "usb-storage,bus=xhci.0,port=3,drive=usbstorage",
       "-trace", "events="+str(trace_events)+",file="+str(out/"usb.trace"),
    ]
    with (out/"qemu.log").open("wb") as errors:
        proc = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=errors, bufsize=0)
        try:
            q = Qmp(proc)
            q.message()
            q.call("qmp_capabilities")
            wait_text(serial, "desktop: System + Files open", 120)
            wait_text(serial, "USB BOT read-only probe passed", 1)
            time.sleep(3)
            q.key("meta_l","e")
            # Standard 1280x800 trial Files window: left pane header USB
            # chip at (776,210), initial mouse at (640,400).
            def hmp(cmd):
                q.call("human-monitor-command", **{"command-line":cmd})
            def click(dx=0,dy=0):
                if dx or dy:
                    hmp(f"mouse_move {dx} {dy}")
                    time.sleep(1)
                hmp("mouse_button 1"); time.sleep(.25)
                hmp("mouse_button 0"); time.sleep(.8)
            click(136,-190)
            wait_text(serial, "left=USB:/ (1/1)", 12)
            q.key("home")
            time.sleep(5)
            q.shot(out/"usb-files-list.ppm")
            q.key("spc")
            wait_text(serial, "files: USB preview passed", 12)
            time.sleep(5)
            q.shot(out/"usb-files-preview.ppm")
            q.key("esc")
            q.key("delete")
            wait_text(serial, "files: USB read-only refusal", 5)
            time.sleep(5)
            q.shot(out/"usb-files-refusal.ppm")
            q.key("shift","delete")
            q.key("ctrl","c")
            wait_text(serial,"files: USB clipboard refused",5)
            q.key("ctrl","x")
            q.key("ctrl","v")
            wait_text(serial,"files: USB paste refused",5)
            # Move button center (1022,640) from previous USB position.
            click(246,430)
            wait_text(serial,"files: USB transfer refused",5)
            # C: chip in the same pane, proving that navigation
            # is reversible with no path alias falling through.
            click(-286,-430)
            wait_text(serial,"files: drive switched; tab=1/1 left=C:/",10)
            time.sleep(5)
            q.shot(out/"usb-files-back-to-c.ppm")
            q.call("quit")
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    proc.kill(); proc.wait()
            after = (digest(trial), digest(usb))
            if before != after:
                raise RuntimeError("original disk image changed")
            print("Verified unchanged trial and USB SHA-256:", *after)
    print("USB Files list/read, delete, clipboard, paste, transfer refusals and return to C: passed. Inspect screenshots for known file contents.")

if __name__=="__main__":
    main()
