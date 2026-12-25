#!/usr/bin/env python3
"""Exercise native Flow PDF text preview and actual raw DEFLATE decoder."""
from pathlib import Path
import random
import subprocess
import sys
import tempfile
import zlib

ROOT=Path(__file__).resolve().parents[1]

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
    return pack_pdf(objs,b" /Info 10 0 R"+extras)

def stream(raw, flate=False):
    body=zlib.compress(raw) if flate else raw
    return b"<< /Length "+str(len(body)).encode()+(b" /Filter /FlateDecode" if flate else b"")+b" >>\nstream\n"+body+b"\nendstream"

def nested_objects():
    # Tree order 6,4,5,7 differs from physical objects 4,5,6,7.
    # Page 6's BT/ET spans adjacent compressed and raw streams.
    return [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Count 4 /Kids [3 0 R 7 0 R] >>",
        b"<< /Type /Pages /Parent 2 0 R /Count 3 /Kids [6 0 R 4 0 R 5 0 R] >>",
        b"<< /Type /Page /Parent 3 0 R /Contents 9 0 R >>",
        b"<< /Type /Page /Parent 3 0 R >>",
        b"<< /Type /Page /Parent 3 0 R /Contents [11 0 R 8 0 R] >>",
        b"<< /Type /Page /Parent 2 0 R /Contents 10 0 R >>",
        stream(b"(Across streams) Tj ET"),
        stream(b"BT (Page two) Tj ET"),
        stream(b"BT (Page four) Tj ET",True),
        stream(b"BT (Page one) Tj",True),
        b"<< /Title (Metadata secret) >>",
    ]

RUST=r'''
#[path="browser_decoder.rs"] mod browser;
#[path="PDF_SOURCE"] mod pdf_preview;
fn main(){
 let mut scratch=vec![0;pdf_preview::MAX_CONTENT];
 let mut out=vec![0;4096];
 for path in std::env::args().skip(1){
   if let Some((page,path))=path.split_once('|') {
      let input=std::fs::read(path).unwrap();
      let name=std::path::Path::new(path).file_name().unwrap().to_string_lossy();
      match pdf_preview::page_text(&input,page.parse().unwrap(),&mut scratch,&mut out) {
         Ok(p)=>match p.text_len {
             Ok(n)=>println!("{} {} PAGE_OK {} {}",name,page,p.count,out[..n].iter().map(|b|format!("{:02x}",b)).collect::<String>()),
             Err(e)=>println!("{} {} PAGE_ERR {} {}",name,page,p.count,e),
         }
         Err(e)=>println!("{} {} DOC_ERR 0 {}",name,page,e),
      }
      continue;
   }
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


    # Multi-page tests: exact tree order, one malformed page independent of
    # the rest, count validation, cycles/duplicates, and output/page budgets.
    variants={}
    objs=nested_objects()
    variants["nested.pdf"]=(pack_pdf(objs,b" /Info 12 0 R"),{
        0:("PAGE_OK",4,b"Page one\nAcross streams\n"),
        1:("PAGE_OK",4,b"Page two\n"),
        2:("PAGE_OK",4,b""),
        3:("PAGE_OK",4,b"Page four\n"),
        4:("DOC_ERR",0,None),
    })
    bad=objs[:];bad[9]=stream(b"BT (unclosed Tj ET",True)
    variants["bad-page.pdf"]=(pack_pdf(bad),{
        0:("PAGE_OK",4,b"Page one\nAcross streams\n"),
        3:("PAGE_ERR",4,None),
    })
    bad=objs[:];bad[10]=stream(b"BT ("+b"x"*40000+b") Tj",True);bad[7]=stream(b"("+b"y"*40000+b") Tj ET",True)
    variants["combined-overflow.pdf"]=(pack_pdf(bad),{
        0:("PAGE_ERR",4,None),1:("PAGE_OK",4,b"Page two\n"),
    })
    for name,index,value in [
        ("count",1,b"<< /Type /Pages /Count 5 /Kids [3 0 R 7 0 R] >>"),
        ("nested-count",2,b"<< /Type /Pages /Parent 2 0 R /Count 2 /Kids [6 0 R 4 0 R 5 0 R] >>"),
        ("duplicate",2,b"<< /Type /Pages /Parent 2 0 R /Count 3 /Kids [6 0 R 4 0 R 4 0 R] >>"),
        ("cycle",2,b"<< /Type /Pages /Parent 2 0 R /Count 3 /Kids [3 0 R 4 0 R 5 0 R] >>"),
        ("wrong-parent",4,b"<< /Type /Page /Parent 2 0 R >>"),
        ("missing-parent",4,b"<< /Type /Page >>"),
        ("root-not-pages",1,b"<< /Type /Page >>"),
        ("leaf-kids",4,b"<< /Type /Page /Parent 3 0 R /Kids [] >>"),
        ("no-pages",1,b"<< /Type /Pages /Count 0 /Kids [] >>"),
    ]:
        bad=objs[:];bad[index]=value
        variants[name+".pdf"]=(pack_pdf(bad),{0:("DOC_ERR",0,None)})
    for count in (256,257):
        many=[
            b"<< /Type /Catalog /Pages 2 0 R >>",
            f"<< /Type /Pages /Count {count} /Kids [".encode()+b" ".join(f"{n} 0 R".encode() for n in range(3,3+count))+b"] >>",
        ]+[b"<< /Type /Page /Parent 2 0 R >>"]*count
        variants[f"many-{count}.pdf"]=(pack_pdf(many),{
            count-1:("PAGE_OK",count,b"") if count==256 else ("DOC_ERR",0,None),
        })
    deep=[b"<< /Type /Catalog /Pages 2 0 R >>"]
    for n in range(2,19):
        parent=b"" if n==2 else f" /Parent {n-1} 0 R".encode()
        deep.append(b"<< /Type /Pages"+parent+f" /Count 1 /Kids [{n+1} 0 R] >>".encode())
    deep.append(b"<< /Type /Page /Parent 18 0 R >>")
    variants["too-deep.pdf"]=(pack_pdf(deep),{0:("DOC_ERR",0,None)})
    args=[];expected_multi={}
    for name,(data,expect) in variants.items():
        path=d/name;path.write_bytes(data)
        for page,want in expect.items():
            args.append(f"{page}|{path}")
            expected_multi[(name,str(page))]=want
    rows=subprocess.check_output([str(exe),*args],text=True).splitlines()
    assert len(rows)==len(expected_multi)
    for line in rows:
        name,page,status,count,detail=line.split(" ",4)
        want_status,want_count,want_text=expected_multi[(name,page)]
        assert (status,int(count))==(want_status,want_count),line
        if want_text is not None: assert bytes.fromhex(detail)==want_text,line
    print(f"{len(rows)} multi-page checks passed (tree order, accurate count, nested pages, page-local refusals, duplicate/cycle/parent/depth limits)")
    subprocess.run([str(exe),*[f"1|{p}" for p in d.glob("fuzz-*.pdf")]],check=True,stdout=subprocess.DEVNULL)
    print("200 deterministic damaged PDF mutations on a non-first page completed with no panic")

    # Real-world PDF producers often use ASCII85 followed by Flate. The
    # fixture construction below includes compressed/ASCII armoured content,
    # null DecodeParms, escaped names, and indirect stream-array objects.
    import base64
    raw=b"BT /F1 14 Tf (Practical PDF) Tj ET"
    ascii85=lambda b:base64.a85encode(b)+b"~>"
    asciihex=lambda b:b.hex().encode()+b">"
    def custom_stream(body,filters=b"",params=b""):
        return b"<< /Length "+str(len(body)).encode()+filters+params+b" >>\nstream\n"+body+b"\nendstream"
    def custom_pdf(body,filters=b"",params=b"",extras=b""):
        return pack_pdf([
            b"<< /Type /Catalog /Pages 2 0 R >>",
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>",
            custom_stream(body,filters,params),
        ],extras)
    want=b"Practical PDF\n"
    practical={
        "a85.pdf":(custom_pdf(ascii85(raw),b" /Filter /ASCII85Decode"),want),
        "a85-flate.pdf":(custom_pdf(ascii85(zlib.compress(raw)),b" /Filter [/ASCII85Decode /FlateDecode]",b" /DecodeParms [null null]"),want),
        "hex.pdf":(custom_pdf(asciihex(raw),b" /Filter /ASCIIHexDecode"),want),
        "hex-flate.pdf":(custom_pdf(asciihex(zlib.compress(raw)),b" /Filter [/ASCIIHexDecode /FlateDecode]"),want),
        "flate-array.pdf":(custom_pdf(zlib.compress(raw),b" /Filter [/FlateDecode]",b" /DecodeParms null"),want),
        "null-filter.pdf":(custom_pdf(raw,b" /Filter null"),want),
        "no-filters.pdf":(custom_pdf(raw,b" /Filter []"),want),
        "escaped-filter.pdf":(custom_pdf(zlib.compress(raw),b" /Fil#74er /Flate#44ecode"),want),
        "escaped-operation-name.pdf":(custom_pdf(b"BT /F#31 12 Tf (Practical PDF) Tj ET"),want),
        "a85-whitespace.pdf":(custom_pdf(b" ".join([ascii85(raw)[:20],ascii85(raw)[20:]]),b" /Filter /ASCII85Decode"),want),
        "a85-z.pdf":(custom_pdf(ascii85(b"\x00\x00\x00\x00"+raw),b" /Filter /ASCII85Decode"),want),
        "a85-nomarker.pdf":(custom_pdf(ascii85(raw)[:-2],b" /Filter /ASCII85Decode"),None),
        "a85-overflow.pdf":(custom_pdf(b"uuuuu~>",b" /Filter /ASCII85Decode"),None),
        "a85-digit-tail.pdf":(custom_pdf(b"!~>",b" /Filter /ASCII85Decode"),None),
        "a85-bad-z.pdf":(custom_pdf(b"!z~>",b" /Filter /ASCII85Decode"),None),
        "a85-trailing.pdf":(custom_pdf(ascii85(raw)+b"BB",b" /Filter /ASCII85Decode"),None),
        "hex-nomarker.pdf":(custom_pdf(asciihex(raw)[:-1],b" /Filter /ASCIIHexDecode"),None),
        "hex-invalid.pdf":(custom_pdf(b"4g>",b" /Filter /ASCIIHexDecode"),None),
        "hex-odd.pdf":(custom_pdf(asciihex(raw)[:-1]+b"0>",b" /Filter /ASCIIHexDecode"),want),
        "unsupported-predictor.pdf":(custom_pdf(zlib.compress(raw),b" /Filter /FlateDecode",b" /DecodeParms << /Predictor 12 >>"),None),
        "wrong-param-count.pdf":(custom_pdf(ascii85(zlib.compress(raw)),b" /Filter [/ASCII85Decode /FlateDecode]",b" /DecodeParms [null]"),None),
        "reverse-order.pdf":(custom_pdf(ascii85(zlib.compress(raw)),b" /Filter [/FlateDecode /ASCII85Decode]"),None),
        "three-filters.pdf":(custom_pdf(raw,b" /Filter [/ASCII85Decode /FlateDecode /ASCIIHexDecode]"),None),
        "escaped-encryption.pdf":(custom_pdf(raw,extras=b" /#45ncrypt 8 0 R"),None),
        "escaped-duplicate-root.pdf":(custom_pdf(raw,extras=b" /R#6Fot 4 0 R"),None),
        "duplicate-filter.pdf":(custom_pdf(raw,b" /Filter /FlateDecode /Filt#65r null"),None),
        "invalid-escape.pdf":(custom_pdf(raw,b" /Fi#zzlter null"),None),
        "nul-name.pdf":(custom_pdf(raw,b" /Fi#00lter null"),None),
        "armour-budget.pdf":(custom_pdf(b"z"*17000+b"~>",b" /Filter /ASCII85Decode"),None),
        "a85-flate-bomb.pdf":(custom_pdf(ascii85(zlib.compress(b"\0"*65536)),b" /Filter [/ASCII85Decode /FlateDecode]"),None),
    }
    # The page tree names are also compared after unescaping.
    practical["escaped-tree.pdf"]=(pack_pdf([
        b"<< /#54ype /Cat#61log /P#61ges 2 0 R >>",
        b"<< /Type /Pa#67es /C#6Funt 1 /Kids [3 0 R] >>",
        b"<< /Type /Pa#67e /Par#65nt 2 0 R /Contents 4 0 R >>",
        custom_stream(raw),
    ]),want)
    practical["indirect-content-array.pdf"]=(pack_pdf([
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
        b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
        b"[5 0 R 6 0 R]",
        custom_stream(b"BT (Practical PDF) Tj"),custom_stream(b"ET"),
    ]),want)
    files=[]
    for name,(data,_) in practical.items():
        path=d/name;path.write_bytes(data);files.append(str(path))
    rows=subprocess.check_output([str(exe),*files],text=True).splitlines()
    assert len(rows)==len(practical)
    for row in rows:
        name,status,detail=row.split(" ",2)
        desired=practical[name][1]
        if desired is None: assert status=="ERR",row
        else: assert status=="OK" and bytes.fromhex(detail)==desired,row
    print(f"{len(rows)} practical filter/name/array and rejection checks passed")
    for i in range(200):
        damaged=bytearray(practical["a85-flate.pdf"][0])
        for _ in range(rng.randint(1,6)):
            damaged[rng.randrange(len(damaged))]=rng.randrange(256)
        path=d/f"armour-fuzz-{i}.pdf";path.write_bytes(damaged)
    subprocess.run([str(exe),*[str(p) for p in d.glob("armour-fuzz-*.pdf")]],check=True,stdout=subprocess.DEVNULL)
    print("200 deterministic ASCII85+Flate damaged PDF mutations completed with no panic")

    # Optional independent producer, not required for the pure stdlib suite.
    try:
        from reportlab.pdfgen.canvas import Canvas
    except ImportError:
        print("ReportLab not available; independent producer smoke skipped")
    else:
        path=d/"reportlab-generated.pdf"
        pdf=Canvas(str(path),pageCompression=1)
        for msg in ("Independent first page","Independent second page"):
            pdf.drawString(72,700,msg)
            pdf.showPage()
        pdf.save()
        assert b"/ASCII85Decode /FlateDecode" in path.read_bytes()
        rows=subprocess.check_output([str(exe),f"0|{path}",f"1|{path}"],text=True).splitlines()
        for i,row in enumerate(rows):
            name,page,status,count,detail=row.split(" ",4)
            expect=(b"Independent first page\n",b"Independent second page\n")[i]
            assert (status,count,bytes.fromhex(detail))==("PAGE_OK","2",expect),row
        print("Independent ReportLab compressed PDF: both pages read exactly")
