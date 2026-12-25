#!/usr/bin/env python3
"""Guest smoke test for the native three-page PDF viewer; no real disks.

A new private copy of the supplied trial is populated with a synthetic PDF.
All QEMU writes are snapshots and the original trial is hashed before/after.
The serial log proves page transitions; screenshots/OCR prove visible text.
The test output is intentionally kept for review, even if a check fails.
"""
import argparse
from collections import Counter
from pathlib import Path
import re
import shutil
import subprocess
import time
import zlib
from usb_fat_qemu import Qmp, digest, regular

NAME = "PDNAVTST.PDF"
DATA_OFFSET = 133120 * 512
WORDS = {1: "ALPHA ORCHARD", 2: "BRAVO GARDEN", 3: "CHARLIE FOREST"}


def pack_pdf(objs, extras=b""):
    """Build a real classic xref table from synthetic PDF objects."""
    pdf=bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
    offsets=[0]
    for num,obj in enumerate(objs,1):
        offsets.append(len(pdf));pdf.extend(f"{num} 0 obj\n".encode()+obj+b"\nendobj\n")
    xref=len(pdf)
    pdf.extend(f"xref\n0 {len(offsets)}\n0000000000 65535 f \n".encode())
    for off in offsets[1:]: pdf.extend(f"{off:010} 00000 n \n".encode())
    pdf.extend(f"trailer\n<< /Size {len(offsets)} /Root 1 0 R".encode()+extras+b" >>\n"+f"startxref\n{xref}\n%%EOF\n".encode())
    return bytes(pdf)


def stream(raw, flate=False):
    body=zlib.compress(raw) if flate else raw
    return b"<< /Length "+str(len(body)).encode()+(b" /Filter /FlateDecode" if flate else b"")+b" >>\nstream\n"+body+b"\nendstream"
def fixture():
    page = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 9 0 R >> >> /Contents "
    return pack_pdf([
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Count 3 /Kids [5 0 R 3 0 R 4 0 R] >>",
        page + b"7 0 R >>",
        page + b"8 0 R >>",
        page + b"6 0 R >>",
        stream(b"BT /F1 12 Tf 10 150 Td (ALPHA ORCHARD) Tj ET", True),
        stream(b"BT /F1 12 Tf 10 150 Td (BRAVO GARDEN) Tj ET"),
        stream(b"BT /F1 12 Tf 10 150 Td (CHARLIE FOREST) Tj ET", True),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ])


def wait_new(serial, text, prior=0, timeout=20):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if serial.exists() and serial.read_text(errors="replace").count(text) > prior:
            return
        time.sleep(.25)
    raise RuntimeError("Missing new serial evidence: " + text)


def normalized(s):
    return " ".join(re.findall(r"[A-Z0-9]+", s.upper()))


def screenshot(q, out, label, page, tesseract):
    """Assert the active page's own marker, no other page's marker."""
    from PIL import Image
    target = out / (label + ".ppm")
    q.shot(target)
    png = out / (label + ".png")
    Image.open(target).save(png)
    # Pixel grid rendering is easier to read with scaled input.
    scaled = out / (label + "-ocr.png")
    with Image.open(png) as im:
        im.resize((im.width * 2, im.height * 2), Image.Resampling.NEAREST).save(scaled)
    result = subprocess.run([str(tesseract),str(scaled),"stdout","--psm","11"],
                            check=True,capture_output=True,text=True,timeout=30)
    (out/(label+".ocr.txt")).write_text(result.stdout)
    visible = normalized(result.stdout)
    if WORDS[page] not in visible or any(v in visible for p,v in WORDS.items() if p != page):
        raise AssertionError(f"{label}: expected only {WORDS[page]!r}, OCR recorded in {label}.ocr.txt")
    if not re.search(rf"(?<!\d){page}\s*[/|]\s*3(?!\d)",result.stdout):
        raise AssertionError(f"{label}: visible page counter not recognized; inspect screenshot and OCR")
    print(f"{label}: visible caption {WORDS[page]}, counter {page}/3", flush=True)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    for arg in ("qemu","firmware","code","vars","trial","out"):
        ap.add_argument("--"+arg, required=True, type=Path)
    ap.add_argument("--mcopy",default="mcopy")
    ap.add_argument("--tesseract",default="tesseract")
    a = ap.parse_args()
    trial = regular(a.trial)
    a.out.mkdir(parents=True,exist_ok=False)
    out = a.out.resolve()
    original_sha = digest(trial)
    data_copy = out/"pdf-test.img"
    shutil.copyfile(trial,data_copy)
    assert digest(data_copy) == original_sha
    with data_copy.open("rb") as f:
        f.seek(DATA_OFFSET)
        b = f.read(512)
    if b[71:82] != b"FLOWDATA   " or b[510:512] != b"\x55\xaa":
        raise ValueError("Expected fixed FLOWDATA FAT32 layout; no fixture inserted")
    pdf = out/NAME
    pdf.write_bytes(fixture())
    img = f"{data_copy}@@{DATA_OFFSET}"
    subprocess.run([a.mcopy,"-i",img,"-o",str(pdf),"::/"+NAME],check=True)
    readback = out/"fixture-readback.pdf"
    subprocess.run([a.mcopy,"-i",img,"::/"+NAME,str(readback)],check=True)
    assert readback.read_bytes() == pdf.read_bytes()
    disk_sha = digest(data_copy)
    vars_copy = out/"vars.fd"
    shutil.copyfile(regular(a.vars),vars_copy)
    serial = out/"flow.serial"
    args=[
        str(a.qemu),"-L",str(a.firmware),"-machine","q35,accel=tcg","-m","768",
        "-display","none","-vga","std","-net","none","-no-reboot",
        "-snapshot","-qmp","stdio","-monitor","none","-serial","file:"+str(serial),
        "-drive","if=pflash,format=raw,readonly=on,file="+str(regular(a.code)),
        "-drive","if=pflash,format=raw,file="+str(vars_copy),
        "-device","ahci,id=flowahci","-drive","if=none,format=raw,id=flowdisk,file="+str(data_copy),
        "-device","ide-hd,drive=flowdisk,bus=flowahci.0,bootindex=1",
        "-device","qemu-xhci,id=xhci,p2=4,p3=0",
        "-device","usb-kbd,bus=xhci.0,port=1","-device","usb-mouse,bus=xhci.0,port=2",
    ]
    with (out/"qemu.log").open("wb") as errors:
        proc=subprocess.Popen(args,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=errors,bufsize=0)
        try:
            q=Qmp(proc)
            q.message()
            q.call("qmp_capabilities")
            wait_new(serial,"desktop: System + Files open",timeout=150)
            time.sleep(3)
            q.key("meta_l","e")
            q.key("left")
            q.key("slash")
            for c in "pdnavtst":
                q.key(c)
            wait_new(serial,"files: search 'pdnavtst' in C:/ matches=1")
            q.key("ret")
            q.key("home")
            q.key("spc")
            visits=Counter()
            def verify(page,label):
                event=f"files: PDF page {page}/3 shown="
                wait_new(serial,event,visits[page])
                visits[page]+=1
                time.sleep(2)
                screenshot(q,out,label,page,a.tesseract)
            verify(1,"01-first")
            q.key("right"); verify(2,"02-next")
            q.key("right"); verify(3,"03-last")
            q.key("right"); time.sleep(2)
            assert serial.read_text(errors="replace").count("files: PDF page 3/3 shown=")==1
            screenshot(q,out,"04-last-boundary",3,a.tesseract)
            q.key("left"); verify(2,"05-prev")
            q.key("left"); verify(1,"06-first-again")
            q.key("left"); time.sleep(2)
            assert serial.read_text(errors="replace").count("files: PDF page 1/3 shown=")==2
            screenshot(q,out,"07-first-boundary",1,a.tesseract)
            q.key("esc")
            time.sleep(1)
            q.shot(out/"08-closed.ppm")
            q.call("quit")
        finally:
            if proc.poll() is None:
                proc.terminate()
                try: proc.wait(timeout=10)
                except subprocess.TimeoutExpired: proc.kill(); proc.wait()
            if digest(trial) != original_sha or digest(data_copy) != disk_sha:
                raise RuntimeError("Trial image unexpectedly changed")
    print("Guest navigation passed: 1→2→3→3→2→1→1; trial SHA-256 unchanged:", original_sha)

if __name__ == "__main__":
    main()
