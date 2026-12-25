#!/usr/bin/env python3
"""Guest Files UI smoke test for real folder ZIP creation/extraction.

Boot a NEW expendable copy of a rebuilt Flow trial. Seed synthetic UTF-8
files and empty/nested folders on its known FLOWDATA FAT32 partition, use
Files' Create ZIP/Extract ZIP toolbar buttons, then compare the guest's
on-disk results with the fixtures via mtools and Python zipfile. The input
trial is hashed before/after and is never given to QEMU for writing.
"""
import argparse
from pathlib import Path
import os
import shutil
import subprocess
import time
import zipfile
from usb_fat_qemu import Qmp, digest, regular

DATA_OFFSET = 133120 * 512
FOLDER = "ZIPTEST"
DEST = "ZIPDEST"
OUTDIR = "ZIPOUT"
ARABIC_FILE = "اسم ملف طويل.txt"
PAYLOADS = {
    "PLAIN.TXT": b"Flow guest ZIP verification\n" * 80,
    "SUB/" + ARABIC_FILE: "محتوى تجريبي للأرشيف\n".encode() * 35,
}


def wait_new(serial, text, prior=0, timeout=35):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if serial.exists() and serial.read_text(errors="replace").count(text) > prior:
            return
        time.sleep(.25)
    raise RuntimeError("Missing new serial evidence: " + text)


def search(q, word, previous=""):
    q.key("slash")
    for _ in previous:
        q.key("backspace")
    for c in word:
        q.key({".": "dot", " ": "spc"}.get(c, c))
    q.key("ret")
    q.key("home")


def shot(q, out, name):
    p = out / (name + ".ppm")
    q.shot(p)
    try:
        from PIL import Image
        Image.open(p).save(out / (name + ".png"))
    except ImportError:
        pass


def toolbar(q, position=False):
    # The default Files window on the rebuilt 1280x800 trial has
    # the conditional archive action at (1150,640). All navigation
    # before this uses the keyboard; its untouched cursor starts at
    # (640,400). The same action slot is then reused without moving.
    def hmp(command):
        return q.call("human-monitor-command", **{"command-line": command})
    if position:
        hmp("mouse_move 510 240")
        time.sleep(2)
    hmp("mouse_button 1")
    time.sleep(.30)
    hmp("mouse_button 0")
    time.sleep(1)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    for arg in ("qemu", "firmware", "code", "vars", "trial", "out"):
        ap.add_argument("--" + arg, required=True, type=Path)
    for arg in ("mcopy", "mmd", "mdir"):
        ap.add_argument("--" + arg, default=arg)
    a = ap.parse_args()
    trial = regular(a.trial)
    a.out.mkdir(parents=True, exist_ok=False)
    out = a.out.resolve()
    source_sha = digest(trial)
    copy = out / "archive-test.img"
    shutil.copyfile(trial, copy)
    assert digest(copy) == source_sha
    with copy.open("rb") as f:
        f.seek(DATA_OFFSET)
        b = f.read(512)
    if b[71:82] != b"FLOWDATA   " or b[510:512] != b"\x55\xaa":
        raise ValueError("Expected fixed FLOWDATA FAT32 layout; no fixture inserted")
    image = f"{copy}@@{DATA_OFFSET}"
    env = dict(os.environ, LC_ALL="C.UTF-8")

    def mtool(tool, *args, **opts):
        return subprocess.run([str(tool), "-i", image, *map(str,args)],
                              check=True, env=env, **opts)

    # No overwrite of any existing fixture on the private copy:
    # mmd fails on a taken directory. The input trial is never open.
    for folder in (FOLDER, FOLDER+"/SUB", FOLDER+"/EMPTY", DEST, OUTDIR):
        mtool(a.mmd, "::/" + folder)
    for path, data in PAYLOADS.items():
        local = out / ("fixture-" + str(len(list(out.glob("fixture-*")))) + ".txt")
        local.write_bytes(data)
        mtool(a.mcopy, str(local), "::/" + FOLDER + "/" + path)
        readback = local.with_suffix(".readback")
        mtool(a.mcopy, "::/" + FOLDER + "/" + path, str(readback))
        assert readback.read_bytes() == data
    vars_copy = out / "vars.fd"
    shutil.copyfile(regular(a.vars), vars_copy)
    serial = out / "flow.serial"
    args = [
        str(a.qemu), "-L", str(a.firmware), "-machine", "q35,accel=tcg", "-m", "768",
        "-display", "none", "-vga", "std", "-net", "none", "-no-reboot",
        # NO snapshot here: writes on the NEW private copy must be
        # inspectable afterwards. Firmware variables are copies too.
        "-qmp", "stdio", "-monitor", "none", "-serial", "file:" + str(serial),
        "-drive", "if=pflash,format=raw,readonly=on,file=" + str(regular(a.code)),
        "-drive", "if=pflash,format=raw,file=" + str(vars_copy),
        "-device", "ahci,id=flowahci", "-drive", "if=none,format=raw,id=flowdisk,file=" + str(copy),
        "-device", "ide-hd,drive=flowdisk,bus=flowahci.0,bootindex=1",
        "-device", "qemu-xhci,id=xhci,p2=4,p3=0",
        "-device", "usb-kbd,bus=xhci.0,port=1", "-device", "usb-mouse,bus=xhci.0,port=2",
    ]
    with (out / "qemu.log").open("wb") as errors:
        proc = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                stderr=errors, bufsize=0)
        try:
            q = Qmp(proc); q.message(); q.call("qmp_capabilities")
            wait_new(serial, "desktop: System + Files open", timeout=180)
            time.sleep(3)
            q.key("meta_l", "e")
            q.key("right")  # right pane starts in C:/DOCUMENTS
            q.key("backspace")
            search(q, DEST.lower())
            q.key("ret")
            wait_new(serial, "right=C:/" + DEST)
            q.key("left")
            search(q, FOLDER.lower())
            time.sleep(2)
            shot(q, out, "01-selected-folder")
            toolbar(q, position=True)
            wait_new(serial, f"files: created ZIP {DEST}/ARCHIVE.ZIP records=5")
            time.sleep(2)
            shot(q, out, "02-created-folder-zip")
            q.key("home")  # refresh cleared selection, search unchanged
            toolbar(q)
            wait_new(serial, f"files: created ZIP {DEST}/ARCHIVE1.ZIP records=5")
            # Extraction to left root must refuse because ZIPTEST exists.
            q.key("right")
            search(q, "archive.zip")
            toolbar(q)
            wait_new(serial, "files: ZIP preflight refused target " + FOLDER)
            wait_new(serial, "ZIP refused: a name already exists in the other pane; nothing written")
            time.sleep(2)
            shot(q, out, "03-existing-folder-refused")
            # Move left pane into an empty, separately seeded folder.
            q.key("left")
            search(q, OUTDIR.lower(), previous=FOLDER.lower())
            q.key("ret")
            wait_new(serial, "left=C:/" + OUTDIR)
            q.key("right")
            q.key("home")
            toolbar(q)
            wait_new(serial, f"files: extracted 2 ZIP files, folders=3 from {DEST}/ARCHIVE.ZIP")
            time.sleep(3)
            shot(q, out, "04-extracted-folder-tree")
            q.call("quit")
        finally:
            if proc.poll() is None:
                proc.terminate()
                try: proc.wait(timeout=10)
                except subprocess.TimeoutExpired: proc.kill(); proc.wait()
            if digest(trial) != source_sha:
                raise RuntimeError("Original trial changed unexpectedly")
    first, second = out / "first.zip", out / "second.zip"
    mtool(a.mcopy, f"::/{DEST}/ARCHIVE.ZIP", str(first))
    mtool(a.mcopy, f"::/{DEST}/ARCHIVE1.ZIP", str(second))
    assert first.read_bytes() == second.read_bytes(), "Repeated create changed first ZIP"
    with zipfile.ZipFile(first) as z:
        assert z.testzip() is None
        assert set(z.namelist()) == {FOLDER+"/", FOLDER+"/EMPTY/", FOLDER+"/SUB/"} | {
            FOLDER+"/"+path for path in PAYLOADS}
        for path, data in PAYLOADS.items():
            assert z.read(FOLDER+"/"+path) == data
        assert all(i.flag_bits & 0x800 for i in z.infolist())
    for i, (path, data) in enumerate(PAYLOADS.items()):
        original, extracted = out / f"original-{i}.txt", out / f"extracted-{i}.txt"
        mtool(a.mcopy, f"::/{FOLDER}/{path}", str(original))
        mtool(a.mcopy, f"::/{OUTDIR}/{FOLDER}/{path}", str(extracted))
        assert original.read_bytes() == extracted.read_bytes() == data
    mtool(a.mdir, f"::/{OUTDIR}/{FOLDER}/EMPTY")
    print("PASS: guest toolbar ZIP, nested/empty folders, real Arabic long name, "
          "unique names, duplicate target refusal, CRC and byte-identical extraction. "
          "Original trial SHA-256 unchanged:", source_sha, flush=True)


if __name__ == "__main__":
    main()
