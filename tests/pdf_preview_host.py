#!/usr/bin/env python3
"""Exercise native Flow PDF text preview and actual raw DEFLATE decoder."""
from pathlib import Path
import random
import subprocess
import sys
import tempfile
import zlib

ROOT=Path(__file__).resolve().parents[1]

def make_pdf(content, *, compress=False, extras=b"", indirect=False, content_array=False):
    def stream(raw):
        body=zlib.compress(raw) if compress else raw
        size=b"7 0 R" if indirect else str(len(body)).encode()
        return b"<< /Length "+size+(b" /Filter /FlateDecode" if compress else b"")+b" >>\nstream\n"+body+b"\nendstream"
    # Two pages and a metadata object contain text that must NOT be shown.
    objs=[
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 9 0 R >> >> /Contents "+(b"[5 0 R 8 0 R]" if content_array else b"5 0 R")+b" >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 9 0 R >> >> /Contents 6 0 R >>",
        stream(content),
        b"<< /Length 28 >>\nstream\nBT (Second page secret) Tj ET\nendstream",
        str(len(zlib.compress(content) if compress else content)).encode(),
        b"<< /Length 24 >>\nstream\nBT (Next stream) Tj ET\nendstream",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        b"<< /Title (Metadata secret) >>",
    ]
    # Correct fixture stream lengths for secondary content; never fake xref.
    for i in (5,7):
        body=objs[i].split(b"stream\n",1)[1].rsplit(b"\nendstream",1)[0]
        objs[i]=b"<< /Length "+str(len(body)).encode()+b" >>\nstream\n"+body+b"\nendstream"
    pdf=bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
    offsets=[0]
    for num, obj in enumerate(objs,1):
        offsets.append(len(pdf))
        pdf.extend(f"{num} 0 obj\n".encode()+obj+b"\nendobj\n")
    xref=len(pdf)
    pdf.extend(f"xref\n0 {len(offsets)}\n0000000000 65535 f \n".encode())
    for off in offsets[1:]: pdf.extend(f"{off:010} 00000 n \n".encode())
    pdf.extend(f"trailer\n<< /Size {len(offsets)} /Root 1 0 R /Info 10 0 R".encode()+extras+b" >>\n"+f"startxref\n{xref}\n%%EOF\n".encode())
    return bytes(pdf)

RUST=r'''
#[path="browser_decoder.rs"] mod browser;
#[path="PDF_SOURCE"] mod pdf_preview;
fn main(){
 let mut scratch=vec![0;pdf_preview::MAX_CONTENT];
 let mut out=vec![0;4096];
 for path in std::env::args().skip(1){
   let input=std::fs::read(&path).unwrap();
   match pdf_preview::first_page_text(&input,&mut scratch,&mut out) {
      Ok(n)=>println!("{} OK {}",std::path::Path::new(&path).file_name().unwrap().to_string_lossy(),out[..n].iter().map(|b|format!("{:02x}",b)).collect::<String>()),
      Err(e)=>println!("{} ERR {}",std::path::Path::new(&path).file_name().unwrap().to_string_lossy(),e),
   }
 }
}
'''
with tempfile.TemporaryDirectory(prefix="flow-pdf-host-") as name:
    d=Path(name)
    browser=(ROOT/"kernel/src/browser.rs").read_text()
    start=browser.index("const GZIP_BAD: &str")
    end=browser.index("/// One whole gzip member",start)
    (d/"browser_decoder.rs").write_text(browser[start:end])
    (d/"main.rs").write_text(RUST.replace("PDF_SOURCE",str(ROOT/"kernel/src/pdf_preview.rs").replace("\\","\\\\")))
    exe=d/("test.exe" if sys.platform=="win32" else "test")
    subprocess.run(["rustc","--edition=2021","-O","-A","warnings",str(d/"main.rs"),"-o",str(exe)],check=True)
    content=br"BT /F1 12 Tf 10 100 Td (Hello \(Flow\)\041) Tj [(PDF) -120 ( preview)] TJ <414243> Tj ET"
    expected=b"Hello (Flow)!\nPDF preview\nABC\n"
    plain=make_pdf(content)
    compressed=make_pdf(content,compress=True,indirect=True)
    checks={
        "plain.pdf":(plain,expected),
        "flate.pdf":(compressed,expected),
        "array.pdf":(make_pdf(content,content_array=True),expected+b"Next stream\n"),
        "empty.pdf":(make_pdf(b"q Q"),b""),
        "truncated.pdf":(plain[:-6],None),
        "encrypt.pdf":(make_pdf(content,extras=b" /Encrypt 8 0 R"),None),
        "incremental.pdf":(make_pdf(content,extras=b" /Prev 42"),None),
        "ambiguous.pdf":(make_pdf(content,extras=b" /Root 4 0 R"),None),
        "inline-image.pdf":(make_pdf(b"BI /W 1 ID X EI BT (secret) Tj ET"),None),
        "malformed.pdf":(make_pdf(b"BT (unclosed Tj ET"),None),
        "large.pdf":(make_pdf(b"BT ("+b"x"*4100+b") Tj ET"),None),
        "bomb.pdf":(make_pdf(b"BT (" + b"x"*65536+b") Tj ET",compress=True),None),
    }
    damaged=bytearray(compressed)
    pos=damaged.index(b"stream\n")+7
    damaged[pos+len(zlib.compress(content))-1]^=1
    checks["crc.pdf"]=(bytes(damaged),None)
    files=[]
    for name,(data,_) in checks.items():
        f=d/name;f.write_bytes(data);files.append(str(f))
    result=subprocess.check_output([str(exe),*files],text=True)
    for row in result.splitlines():
        name,status,detail=row.split(" ",2)
        desired=checks[name][1]
        if desired is None: assert status=="ERR",row
        else: assert status=="OK" and bytes.fromhex(detail)==desired,row
    print(f"{len(checks)} PDF first-page checks passed (plain/Flate/array, escapes, metadata excluded, bounds, zlib checksum)")
    rng=random.Random(42)
    for i in range(200):
        damaged=bytearray(plain if i%2 else compressed)
        for _ in range(rng.randint(1,6)):
            damaged[rng.randrange(len(damaged))]=rng.randrange(256)
        path=d/f"fuzz-{i}.pdf";path.write_bytes(damaged)
    subprocess.run([str(exe),*[str(p) for p in d.glob("fuzz-*.pdf")]],check=True,stdout=subprocess.DEVNULL)
    print("200 deterministic damaged PDF mutations completed with no panic")
