#!/usr/bin/env python3
"""Guest smoke test for the native multi-page PDF viewer; no real disks.

A new private copy of the supplied trial is populated with a synthetic PDF.
Use --reportlab to test independent ASCII85+Flate compressed PDF generation.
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
REPORTLAB_WORDS = {1: "DELTA RIVER", 2: "ECHO MEADOW"}
SCAN_WORDS = {1: "SCAN ALPHA", 2: "SCAN BRAVO"}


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


def reportlab_fixture(path):
    from reportlab.pdfgen.canvas import Canvas
    pdf=Canvas(str(path),pageCompression=1)
    for msg in REPORTLAB_WORDS.values():
        pdf.drawString(72,700,msg)
        pdf.showPage()
    pdf.save()
    if b"/ASCII85Decode /FlateDecode" not in path.read_bytes():
        raise ValueError("ReportLab did not generate the intended ASCII85+Flate filter chain")


def scanned_fixture(path):
    """Two independent large JPEG scans in strict full-page XObjects."""
    from PIL import Image,ImageDraw,ImageFont
    import io
    objs=[b"<< /Type /Catalog /Pages 2 0 R >>",b"<< /Type /Pages /Count 2 /Kids [3 0 R 6 0 R] >>"]
    font=ImageFont.truetype("DejaVuSans-Bold.ttf",165)
    for i,(message,color) in enumerate(zip(SCAN_WORDS.values(),[(16,99,162),(150,59,39)])):
        page=3+i*3; content=page+1; image=page+2
        im=Image.new('RGB',(1654,2339),'white');d=ImageDraw.Draw(im)
        d.rectangle((0,0,1653,110),fill=color);d.text((827,360),message,font=font,fill='black',anchor='mm')
        d.rectangle((120,650,1530,1020),fill=color)
        d.rectangle((120,1150,1530,1220),fill=(90,120,150))
        d.rectangle((120,1380,1530,1450),fill=(90,120,150))
        d.rectangle((120,1610,1530,1680),fill=(90,120,150))
        b=io.BytesIO();im.save(b,format='JPEG',quality=90,progressive=False);jpeg=b.getvalue()
        objs.append(f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /XObject << /Im0 {image} 0 R >> >> /Contents {content} 0 R >>".encode())
        objs.append(stream(b"q 595 0 0 842 0 0 cm /Im0 Do Q"))
        objs.append(f"<< /Type /XObject /Subtype /Image /Width 1654 /Height 2339 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {len(jpeg)} >>\nstream\n".encode()+jpeg+b"\nendstream")
    path.write_bytes(pack_pdf(objs))

def wait_new(serial, text, prior=0, timeout=20):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if serial.exists() and serial.read_text(errors="replace").count(text) > prior:
            return
        time.sleep(.25)
    raise RuntimeError("Missing new serial evidence: " + text)


def normalized(s):
    return " ".join(re.findall(r"[A-Z0-9]+", s.upper()))


def screenshot(q, out, label, page, tesseract, words=WORDS):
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
    if words[page] not in visible or any(v in visible for p,v in words.items() if p != page):
        raise AssertionError(f"{label}: expected only {words[page]!r}, OCR recorded in {label}.ocr.txt")
    if not re.search(rf"(?<!\d){page}\s*[/|]\s*{len(words)}(?!\d)",result.stdout):
        raise AssertionError(f"{label}: visible page counter not recognized; inspect screenshot and OCR")
    print(f"{label}: visible caption {words[page]}, counter {page}/{len(words)}", flush=True)


def vector_screenshot(q,out,label,page,tesseract,curves=False):
    from PIL import Image
    from pdf_vector_fixture import COLORS
    target=out/(label+".ppm");q.shot(target)
    png=out/(label+".png");im=Image.open(target).convert("RGB");im.save(png)
    wanted=set(COLORS[:2] if page==1 else COLORS[2:])
    forbidden=set(COLORS[2:] if page==1 else COLORS[:2])
    bounds={}
    for color in wanted|forbidden:
        coords=[(i%im.width,i//im.width) for i,p in enumerate(im.getdata())
                if max(abs(a-b) for a,b in zip(p,color))<=1]
        if color in wanted:
            assert len(coords)>400,(label,color,len(coords))
            bounds[color]=(min(x for x,y in coords),min(y for x,y in coords),
                           max(x for x,y in coords),max(y for x,y in coords))
        else:
            assert len(coords)<20,(label,color,len(coords))
    first,second=COLORS[:2] if page==1 else COLORS[2:]
    top,lower=bounds[first],bounds[second]
    assert top[3]<lower[1],(label,top,lower)
    # Derive the displayed page transform from the filled upper rectangle
    # and ring extent. Then sample the actual hole and painted rectangle.
    scale=(top[2]-top[0]+1)/220
    ox=top[0]-10*scale;oy=top[1]-10*scale
    def sample(x,y):
        return im.getpixel((round(ox+x*scale),round(oy+y*scale)))
    assert max(abs(a-b) for a,b in zip(sample(50,50),first))<=1
    assert sample(180,50)==(255,255,255),sample(180,50)
    if curves:
        # The circle and ring must have curved outer boundaries. The
        # upper corner would be filled by a straight rectangle approximation.
        assert sample(12,12)==(255,255,255),sample(12,12)
        assert max(abs(a-b) for a,b in zip(sample(60,55),first))<=1
        assert max(abs(a-b) for a,b in zip(sample(180,15),first))<=1
    assert max(abs(a-b) for a,b in zip(sample(180,180),second))<=1
    scaled=out/(label+"-ocr.png")
    im.resize((im.width*2,im.height*2),Image.Resampling.NEAREST).save(scaled)
    result=subprocess.run([str(tesseract),str(scaled),"stdout","--psm","11"],
                           check=True,capture_output=True,text=True,timeout=30)
    (out/(label+".ocr.txt")).write_text(result.stdout)
    assert re.search(rf"(?<!\d){page}\s*[/|]\s*2(?!\d)",result.stdout),(label,result.stdout)
    print(f"{label}: real painted PDF colors, ring hole and counter {page}/2",flush=True)

def stroke_screenshot(q,out,label,page,tesseract):
    from PIL import Image
    from pdf_vector_fixture import COLORS
    target=out/(label+".ppm");q.shot(target)
    png=out/(label+".png");im=Image.open(target).convert("RGB");im.save(png)
    first,second=COLORS[:2] if page==1 else COLORS[2:]
    forbidden=set(COLORS[2:] if page==1 else COLORS[:2])
    def match(pixel,color):return max(abs(a-b) for a,b in zip(pixel,color))<=1
    pixels=list(im.getdata())
    for color in forbidden:
        assert sum(match(pixel,color) for pixel in pixels)<20,(label,color)
    coords=[(i%im.width,i//im.width) for i,p in enumerate(pixels) if match(p,first)]
    assert len(coords)>400
    assert sum(match(pixel,second) for pixel in pixels)>400
    # Two independently generated filled squares anchor the page transform.
    left=min(x for x,y in coords);right=max(x for x,y in coords);top=min(y for x,y in coords)
    scale=(right-left+1)/220;ox=left-10*scale;oy=top-10*scale
    def sample(x,y):return im.getpixel((round(ox+x*scale),round(oy+y*scale)))
    white=(255,255,255)
    for x,y in [(37,42),(36,59),(155,42),(62,124),(60,185)]:
        assert sample(x,y)==white,(label,x,y,sample(x,y))
    for x,y in [(37,63),(36,80),(155,66),(60,150)]:
        assert match(sample(x,y),second),(label,x,y,sample(x,y))
    assert match(sample(155,195),first),(label,sample(155,195))
    scaled=out/(label+"-ocr.png")
    im.resize((im.width*2,im.height*2),Image.Resampling.NEAREST).save(scaled)
    result=subprocess.run([str(tesseract),str(scaled),"stdout","--psm","11"],
                           check=True,capture_output=True,text=True,timeout=30)
    (out/(label+".ocr.txt")).write_text(result.stdout)
    assert re.search(rf"(?<!\d){page}\s*[/|]\s*2(?!\d)",result.stdout),(label,result.stdout)
    print(f"{label}: true open paths, caps, curve outline, distinct fill/stroke, counter {page}/2",flush=True)

def main():
    ap = argparse.ArgumentParser(description=__doc__)
    for arg in ("qemu","firmware","code","vars","trial","out"):
        ap.add_argument("--"+arg, required=True, type=Path)
    ap.add_argument("--mcopy",default="mcopy")
    ap.add_argument("--tesseract",default="tesseract")
    kind=ap.add_mutually_exclusive_group()
    kind.add_argument("--reportlab",action="store_true",help="Use a genuine two-page ReportLab ASCII85+Flate PDF")
    kind.add_argument("--scanned",action="store_true",help="Use two full-page 1654x2339 baseline JPEG XObjects")
    kind.add_argument("--vector",action="store_true",help="Use independent ReportLab filled vector paths")
    kind.add_argument("--curves",action="store_true",help="Use independent ReportLab filled cubic Bézier paths")
    kind.add_argument("--strokes",action="store_true",help="Use independent ReportLab stroked paths")
    a = ap.parse_args()
    words=SCAN_WORDS if a.scanned else REPORTLAB_WORDS if (a.reportlab or a.vector or a.curves or a.strokes) else WORDS
    page_count=len(words)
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
    if a.vector or a.curves or a.strokes:
        from pdf_vector_fixture import make_vector_pdf,make_curves_pdf,make_strokes_pdf
        (make_strokes_pdf if a.strokes else make_curves_pdf if a.curves else make_vector_pdf)(pdf)
    elif a.scanned:
        scanned_fixture(pdf)
    elif a.reportlab:
        reportlab_fixture(pdf)
    else:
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
            def event_for(page):
                if a.vector or a.curves or a.strokes:return f"files: PDF vector page {page}/{page_count} fitted=768x768"
                return (f"files: PDF JPEG page {page}/{page_count} source=1654x2339 fitted=" if a.scanned else f"files: PDF page {page}/{page_count} shown=")
            def show(label,page):
                if a.strokes:stroke_screenshot(q,out,label,page,a.tesseract)
                elif a.vector or a.curves:vector_screenshot(q,out,label,page,a.tesseract,a.curves)
                else:screenshot(q,out,label,page,a.tesseract,words)
            def verify(page,label):
                event=event_for(page)
                wait_new(serial,event,visits[page],timeout=90 if a.scanned else 20)
                visits[page]+=1
                time.sleep(2)
                if a.scanned and sum(visits.values())==1:
                    q.shot(out/"00-fit-page.ppm")
                    q.key("f");time.sleep(2)
                show(label,page)
            verify(1,"01-first")
            for page in range(2,page_count+1):
                q.key("right")
                verify(page,"02-next" if page<page_count else "03-last")
            q.key("right"); time.sleep(2)
            assert serial.read_text(errors="replace").count(event_for(page_count))==1
            show("04-last-boundary",page_count)
            for page in range(page_count-1,0,-1):
                q.key("left")
                verify(page,"05-prev" if page>1 else "06-first-again")
            q.key("left"); time.sleep(2)
            assert serial.read_text(errors="replace").count(event_for(1))==2
            show("07-first-boundary",1)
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
    print(f"Guest navigation passed ({page_count} pages, both boundaries); trial SHA-256 unchanged:", original_sha)

if __name__ == "__main__":
    main()
