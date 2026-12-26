#!/usr/bin/env python3
"""Exercise TAR/TAR.GZ/TGZ in Flow's real Files GUI on a writable VM copy.

Independently produce ustar/gzip fixtures, preview and extract each via the
same Space and toolbar actions as a user. Verify destination bytes on FAT
and preflight refusals, preserve all original archives and input disk.
"""
import argparse
import gzip
import io
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import time
from archive_qemu import DATA_OFFSET, wait_new, search, shot, toolbar
from usb_fat_qemu import Qmp, digest, regular

ARABIC_FILE = "اسم ملف طويل.txt"
PAYLOADS = {
    "NORMAL.TXT": b"Flow OS real ustar extraction\n" * 40,
    "SUB/" + ARABIC_FILE: "محتوى تجريبي للأرشيف\n".encode() * 35,
    "ZERO.TXT": b"",
}


def archive(folder, payloads=PAYLOADS, *, protected=False):
    output = io.BytesIO()
    with tarfile.open(fileobj=output, mode="w", format=tarfile.USTAR_FORMAT) as t:
        def add(name, data=None):
            i = tarfile.TarInfo(name)
            if data is None:
                i.type = tarfile.DIRTYPE
                t.addfile(i)
            else:
                i.size = len(data)
                t.addfile(i, io.BytesIO(data))
        # Child before explicit parent, and empty folder.
        for name, data in payloads.items():
            add(folder + "/" + name, data)
        add(folder + "/SUB")
        add(folder + "/EMPTY")
        add(folder)
        if protected:
            add("BAD.EXE", b"must not create protected code")
    return output.getvalue()


def visible_shot(q, out, label, phrases, preview=False):
    # Guest input processing and actual framebuffer presentation are
    # decoupled. A serial success may precede multiple video frames,
    # particularly during concurrent TCG tests. Save a screenshot
    # only once the expected screen is visibly present.
    ocr = shutil.which("tesseract")
    try:
        from PIL import Image, ImageOps
    except ImportError:
        ocr = None
    if not ocr:
        time.sleep(8)
        shot(q, out, label)
        print("Screenshot captured after presentation wait (OCR unavailable):", label, flush=True)
        return
    deadline = time.monotonic() + 45
    crop_path = out / "ocr-temp.png"
    def norm(value):
        return "".join(c.lower() for c in value if c.isalnum())
    recent = ""
    while time.monotonic() < deadline:
        shot(q, out, label)
        img = Image.open(out / (label + ".ppm"))
        # Fixed 1280x800 test desktop. Preview header/content vs Files
        # status and destination list. Scale the small UI font for OCR.
        if preview:
            crop = img.crop((480, 135, 1145, 560))
        else:
            crop = img.crop((382, 190, 1238, 613))
        crop = ImageOps.autocontrast(crop.convert("L"))
        crop.resize((crop.width * 2, crop.height * 2)).save(crop_path)
        recent = subprocess.run([ocr, str(crop_path), "stdout", "--psm", "11"],
                                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                text=True, check=True).stdout
        if all(norm(phrase) in norm(recent) for phrase in phrases):
            crop_path.unlink(missing_ok=True)
            (out / (label + ".ocr.txt")).write_text(recent)
            return
        time.sleep(2)
    raise RuntimeError("Screenshot did not show " + repr(phrases) + ": " + recent)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    for arg in ("qemu", "firmware", "code", "vars", "trial", "out"):
        ap.add_argument("--" + arg, type=Path, required=True)
    for arg in ("mcopy", "mmd", "mdir"):
        ap.add_argument("--" + arg, default=arg)
    a = ap.parse_args()
    trial = regular(a.trial)
    a.out.mkdir(parents=True, exist_ok=False)
    out = a.out.resolve()
    original_hash = digest(trial)
    copy = out / "tar-test.img"
    shutil.copyfile(trial, copy)
    assert digest(copy) == original_hash
    with copy.open("rb") as f:
        f.seek(DATA_OFFSET)
        b = f.read(512)
    if b[71:82] != b"FLOWDATA   " or b[510:512] != b"\x55\xaa":
        raise ValueError("Expected fixed FLOWDATA FAT32 layout; no fixture inserted")
    image = f"{copy}@@{DATA_OFFSET}"
    env = dict(os.environ, LC_ALL="C.UTF-8")

    def mtool(tool, *args, **opts):
        return subprocess.run([str(tool), "-i", image, *map(str, args)],
                              check=True, env=env, **opts)

    def absent(path):
        res = subprocess.run([str(a.mdir), "-i", image, "::/" + path],
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env)
        assert res.returncode != 0, "Unexpected target: " + path

    mtool(a.mmd, "::/TARCASE")
    mtool(a.mmd, "::/TAROUT")
    fixtures = {
        "PLAIN.TAR": archive("PLAIN"),
        "PACKED.TGZ": gzip.compress(archive("PACKED"), mtime=0),
        "LONG.TAR.GZ": gzip.compress(archive("LONG"), mtime=0),
        "GUARD.TAR": archive("GUARD", protected=True),
        "BROKEN.TGZ": gzip.compress(archive("BROKEN"), mtime=0),
    }
    bad = bytearray(fixtures["BROKEN.TGZ"]); bad[-8] ^= 1
    fixtures["BROKEN.TGZ"] = bytes(bad)
    for name, data in fixtures.items():
        local = out / name
        local.write_bytes(data)
        mtool(a.mcopy, str(local), "::/TARCASE/" + name)

    vars_copy = out / "vars.fd"
    shutil.copyfile(regular(a.vars), vars_copy)
    serial = out / "flow.serial"
    args = [
        str(a.qemu), "-L", str(a.firmware), "-machine", "q35,accel=tcg", "-m", "768",
        "-display", "none", "-vga", "std", "-net", "none", "-no-reboot",
        "-qmp", "stdio", "-monitor", "none", "-serial", "file:" + str(serial),
        "-drive", "if=pflash,format=raw,readonly=on,file=" + str(regular(a.code)),
        "-drive", "if=pflash,format=raw,file=" + str(vars_copy),
        "-device", "ahci,id=flowahci",
        "-drive", "if=none,format=raw,id=flowdisk,file=" + str(copy),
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
            q.key("right")
            q.key("backspace")
            search(q, "tarcase")
            q.key("ret")
            wait_new(serial, "right=C:/TARCASE")
            q.key("left")
            search(q, "tarout")
            q.key("ret")
            wait_new(serial, "left=C:/TAROUT")
            q.key("right")
            # The folder search is reset after Enter. File search selects
            # one row; Space opens preview, Escape closes it.
            previous = ""
            for i, (name, kind) in enumerate([
                ("PLAIN.TAR", "TAR"), ("PACKED.TGZ", "TAR.GZ"),
                ("LONG.TAR.GZ", "TAR.GZ")]):
                search(q, name.lower(), previous)
                previous = name.lower()
                q.key("spc")
                wait_new(serial, "files: preview TARCASE/" + name)
                visible_shot(q, out, f"{i+1:02}-preview-{name.lower()}",
                             [name, "checked whole"], preview=True)
                q.key("esc")
                toolbar(q, position=(i == 0))
                wait_new(serial, f"files: extracted 3 {kind} files, folders=3 from TARCASE/{name}")
                visible_shot(q, out, f"{i+1:02}-extracted-{name.lower()}",
                             [name.split(".")[0], "extracted to the other pane"])
                q.key("home")
            toolbar(q)
            wait_new(serial, "files: TAR.GZ preflight refused target TAROUT/LONG")
            wait_new(serial, "Archive refused: a name already exists in the other pane; nothing written")
            visible_shot(q, out, "04-existing-refused", ["a name already exists"])
            search(q, "guard.tar", previous)
            toolbar(q)
            wait_new(serial, "files: TAR preflight refused target TAROUT/BAD.EXE")
            wait_new(serial, "Archive refused: code and the account file are never extracted; nothing written")
            visible_shot(q, out, "05-protected-refused", ["code and the account file"])
            search(q, "broken.tgz", "guard.tar")
            toolbar(q)
            wait_new(serial, "TAR.GZ refused: damaged gzip or expanded archive exceeds 2 MiB plus 32 KiB")
            visible_shot(q, out, "06-bad-crc-refused", ["damaged gzip"])
            q.call("quit")
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    proc.kill(); proc.wait()
            if digest(trial) != original_hash:
                raise RuntimeError("Original trial changed unexpectedly")

    for name, data in fixtures.items():
        recovered = out / ("recovered-" + name)
        mtool(a.mcopy, "::/TARCASE/" + name, str(recovered))
        assert recovered.read_bytes() == data
    for folder in ("PLAIN", "PACKED", "LONG"):
        for i, (name, data) in enumerate(PAYLOADS.items()):
            result = out / f"result-{folder}-{i}.bin"
            mtool(a.mcopy, "::/TAROUT/" + folder + "/" + name, str(result))
            assert result.read_bytes() == data
        mtool(a.mdir, "::/TAROUT/" + folder + "/EMPTY")
    for name in ("GUARD", "BAD.EXE", "BROKEN"):
        absent("TAROUT/" + name)
    print("PASS: real Files toolbar TAR/TAR.GZ/TGZ, previews, guarded duplicate/protected/CRC refusals, "
          "all nine exact file reads, nested Arabic and empty folders, source/archive untouched. Original SHA-256:", original_hash)


if __name__ == "__main__":
    main()
