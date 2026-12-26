#!/usr/bin/env python3
"""Raster pixel tests, strict unsupported operators and bounded PDF mutations."""
from pathlib import Path
import subprocess,tempfile,random,sys
from PIL import Image,ImageChops,ImageStat
from pdf_vector_fixture import make_vector_pdf,make_curves_pdf,make_strokes_pdf
from pdf_preview_qemu import pack_pdf,stream

ROOT=Path(__file__).resolve().parents[1]
RUST=r'''
#[path="browser_decoder.rs"] mod browser;
#[path="PDF_SOURCE"] mod pdf_preview;
fn main(){
 let mut scratch=vec![0;pdf_preview::MAX_CONTENT];
 let mut pixels=vec![0;768*768*3];
 for name in std::env::args().skip(1){
   let (page,path)=name.split_once('|').unwrap();
   let data=std::fs::read(path).unwrap();
   let result=pdf_preview::page_vector(&data,page.parse().unwrap(),&mut scratch,&mut pixels);
   match result {
     Ok(p)=>match p.dimensions{
       Ok((w,h))=>{
          let out=format!("{}.{}.ppm",path,page);
          let mut b=format!("P6\n{} {}\n255\n",w,h).into_bytes();
          b.extend_from_slice(&pixels[..w*h*3]);std::fs::write(out,b).unwrap();
          println!("OK {}",p.count);
       }
       Err(_)=>println!("REFUSED {}",p.count),
     },
     Err(_)=>println!("DOC_ERR"),
   }
 }
}
'''
def fixture(content, extra=b"", pagebox=b"[0 0 100 100]"):
    return pack_pdf([b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox "+pagebox+b" /Contents 4 0 R "+extra+b" >>",
        stream(content,True)])
with tempfile.TemporaryDirectory(prefix="flow-vector-host-") as temp:
    d=Path(temp); browser=(ROOT/"kernel/src/browser.rs").read_text()
    (d/"browser_decoder.rs").write_text(browser[browser.index("const GZIP_BAD: &str"):browser.index("/// One whole gzip member")])
    (d/"main.rs").write_text(RUST.replace("PDF_SOURCE",str(ROOT/"kernel/src/pdf_preview.rs").replace("\\","\\\\")))
    exe=d/"test"
    subprocess.run(["rustc","--edition=2021","-O","-A","warnings",str(d/"main.rs"),"-o",str(exe)],check=True)
    p=d/"geometry.pdf";make_vector_pdf(p)
    assert subprocess.check_output([str(exe),f"0|{p}",f"1|{p}"],text=True).splitlines()==["OK 2","OK 2"]
    subprocess.run(["pdftoppm","-scale-to","768","-aa","no","-aaVector","no","-png",str(p),str(d/"pop")],check=True,stdout=subprocess.DEVNULL)
    for page in range(2):
        ours=Image.open(f"{p}.{page}.ppm").convert("RGB")
        reference=Image.open(d/f"pop-{page+1}.png").convert("RGB")
        assert ours.size==reference.size==(768,768)
        diff=ImageChops.difference(ours,reference)
        # Solid colors agree to one RGB level; edge rasterization can differ
        # by a pixel. Mean absolute channel error must remain under 1.5.
        mean=sum(ImageStat.Stat(diff).mean)/3
        assert mean<1.5,mean
        for pos in [(100,100),(470,100),(570,150),(600,600),(120,670)]:
            assert max(abs(a-b) for a,b in zip(ours.getpixel(pos),reference.getpixel(pos)))<=1,pos
        print(f"ReportLab page {page+1}: independent Poppler mean abs RGB error {mean:.4f}")
    curves=d/"curves.pdf";make_curves_pdf(curves)
    assert subprocess.check_output([str(exe),f"0|{curves}",f"1|{curves}"],text=True).splitlines()==["OK 2","OK 2"]
    subprocess.run(["pdftoppm","-scale-to","768","-aa","no","-aaVector","no","-png",str(curves),str(d/"curve-pop")],check=True,stdout=subprocess.DEVNULL)
    for page in range(2):
        ours=Image.open(f"{curves}.{page}.ppm").convert("RGB")
        reference=Image.open(d/f"curve-pop-{page+1}.png").convert("RGB")
        assert ours.size==reference.size==(768,768)
        mean=sum(ImageStat.Stat(ImageChops.difference(ours,reference)).mean)/3
        assert mean<1.5,mean
        # White corners/hole and exact colored interiors, not straight chords.
        for pos in [(40,40),(192,192),(576,192),(576,48),(600,600),(120,670)]:
            assert max(abs(a-b) for a,b in zip(ours.getpixel(pos),reference.getpixel(pos)))<=1,pos
        assert ours.getpixel((40,40))==(255,255,255)
        assert ours.getpixel((192,192))!=(255,255,255)
        assert ours.getpixel((576,192))==(255,255,255)
        print(f"ReportLab curve page {page+1}: independent Poppler mean abs RGB error {mean:.4f}")
    # c, v, y equivalents: compare against independent Poppler with both
    # shorthand operators, a cusp/backtracking control polygon and a closed
    # loop (coincident endpoints).
    shorthand_content=(b"0 .5 1 rg 10 10 m 10 85 50 85 v 90 85 90 10 y h f "
                       b"1 .1 .1 rg 20 20 m 90 100 -70 100 20 20 c f")
    shorthand=d/"shorthand.pdf";shorthand.write_bytes(fixture(shorthand_content))
    assert subprocess.check_output([str(exe),f"0|{shorthand}"],text=True).strip()=="OK 1"
    subprocess.run(["pdftoppm","-scale-to","768","-aa","no","-aaVector","no","-png",str(shorthand),str(d/"short-pop")],check=True,stdout=subprocess.DEVNULL)
    ours=Image.open(f"{shorthand}.0.ppm").convert("RGB")
    reference=Image.open(d/"short-pop-1.png").convert("RGB")
    mean=sum(ImageStat.Stat(ImageChops.difference(ours,reference)).mean)/3
    assert mean<1.5,mean
    print(f"PDF c/v/y and endpoint loop: Poppler mean abs RGB error {mean:.4f}")
    strokes=d/"strokes.pdf";make_strokes_pdf(strokes)
    assert subprocess.check_output([str(exe),f"0|{strokes}",f"1|{strokes}"],text=True).splitlines()==["OK 2","OK 2"]
    subprocess.run(["pdftoppm","-scale-to","768","-aa","no","-aaVector","no","-png",str(strokes),str(d/"stroke-pop")],check=True,stdout=subprocess.DEVNULL)
    for page in range(2):
        ours=Image.open(f"{strokes}.{page}.ppm").convert("RGB")
        reference=Image.open(d/f"stroke-pop-{page+1}.png").convert("RGB")
        mean=sum(ImageStat.Stat(ImageChops.difference(ours,reference)).mean)/3
        assert mean<2,mean
        def pixel(x,y): return ours.getpixel((int(x*3.2),int(y*3.2)))
        white=(255,255,255)
        assert pixel(37,42)==white # butt end
        assert pixel(37,63)!=white # round extension
        assert pixel(36,59)==white # round excludes corner
        assert pixel(36,80)!=white # square includes corner
        assert pixel(155,42)==white # no implicit close of V
        assert pixel(155,66)!=white # miter corner
        assert pixel(62,124)==white # separate subpaths not connected
        assert pixel(60,185)==white # unfilled curve center
        assert pixel(60,150)!=white # stroked ellipse top
        assert pixel(155,195)!=white # fill+stroke interior
        print(f"ReportLab stroke page {page+1}: independent Poppler mean abs RGB error {mean:.4f}")
    # Test nonzero/even-odd mixed painting, close-and-stroke shorthand,
    # gray strokes, miter-limit fallback and clockwise/counterclockwise joins.
    mixed_content=(b".2 .4 .8 rg .3 G 4 w 10 10 80 80 re 30 30 40 40 re B* "
                   b"1 0 0 RG 6 w 1.1 M 0 j 12 45 m 20 85 l 28 45 l S "
                   b"0 .6 0 RG 2 j 67 20 m 73 85 l 79 20 l s "
                   b"0 0 0 RG 1 J 1 j 3 w 35 15 m 40 0 60 0 65 15 c S")
    mixed=d/"strokmix.pdf";mixed.write_bytes(fixture(mixed_content))
    assert subprocess.check_output([str(exe),f"0|{mixed}"],text=True).strip()=="OK 1"
    subprocess.run(["pdftoppm","-scale-to","768","-aa","no","-aaVector","no","-png",str(mixed),str(d/"mix-pop")],check=True,stdout=subprocess.DEVNULL)
    mean=sum(ImageStat.Stat(ImageChops.difference(Image.open(f"{mixed}.0.ppm").convert("RGB"),
        Image.open(d/"mix-pop-1.png").convert("RGB"))).mean)/3
    assert mean<2,mean
    print(f"Mixed stroke/close/even-odd/low miter limit: Poppler mean abs RGB error {mean:.4f}")
    cases={
        "simple":(b".1 .2 .3 rg 0 0 100 100 re f",b"",True),
        "hole":(b"0 g 0 0 100 100 re 25 25 50 50 re f*",b"",True),
        "nonzero":(b"0 g 0 0 100 100 re 25 25 50 50 re f",b"",True),
        "clipped-to-page":(b"0 g -100 -100 300 300 re f",b"",True),
        "offscreen":(b"0 g -100 -100 1 1 re f",b"",True),
        "transform":(b"q 0 1 -1 0 100 0 cm 1 0 0 rg 0 0 50 50 re f Q",b"",True),
        "stroke":(b"0 0 100 100 re S",b"",True),
        "stroke-width":(b"5 w 10 10 m 90 90 l S",b"",True),
        "stroke-round":(b"1 J 1 j 4 w 10 10 m 10 50 90 50 90 90 c S",b"",True),
        "stroke-square":(b"2 J 2 j 4 w 10 10 m 90 90 l S",b"",True),
        "stroke-close":(b"10 10 m 50 90 l 90 10 l s",b"",True),
        "stroke-b":(b"10 10 m 50 90 l 90 10 l b",b"",True),
        "stroke-bstar":(b"10 10 m 50 90 l 90 10 l b*",b"",True),
        "stroke-affine-uniform":(b"q 0 2 -2 0 100 0 cm 5 w 5 5 20 20 re S Q",b"",True),
        "stroke-reflect":(b"-1 0 0 1 100 0 cm 3 w 10 10 m 90 90 l S",b"",True),
        "stroke-width-negative":(b"-1 w 10 10 m 90 90 l S",b"",False),
        "stroke-hairline":(b"0 w 10 10 m 90 90 l S",b"",False),
        "stroke-bad-cap":(b"3 J 10 10 m 90 90 l S",b"",False),
        "stroke-bad-join":(b".5 j 10 10 m 90 90 l S",b"",False),
        "stroke-bad-miter":(b".5 M 10 10 m 90 90 l S",b"",False),
        "stroke-dash":(b"[2 3] 0 d 10 10 m 90 90 l S",b"",False),
        "stroke-shear":(b"1 .2 0 1 0 0 cm 10 10 m 90 90 l S",b"",False),
        "stroke-nonuniform":(b"1 0 0 2 0 0 cm 10 10 m 90 90 l S",b"",False),
        "stroke-cm-mid-path":(b"10 10 m 1 0 0 1 5 5 cm 90 90 l S",b"",False),
        "stroke-degenerate-round":(b"1 J 10 10 m 10 10 l S",b"",False),
        "stroke-degenerate-butt":(b"0 J 10 10 m 10 10 l S",b"",True),
        "stroke-work-budget":(b"40 w "+b"0 20 m 100 80 l S "*128,b"",False),
        "stroke-miter":(b"10 w 10 M 0 j 40 10 m 50 50 l 60 10 l S",b"",True),
        "stroke-miter-fallback":(b"10 w 1.1 M 0 j 40 10 m 50 50 l 60 10 l S",b"",True),
        "stroke-miter-epsilon":(b"4 w 100 M 0 j -2000 25 m 30 50 l -1999 25 l S",b"",True),
        "stroke-width-budget":(b"10000 w 0 0 m 100 100 l S",b"",False),
        "curve":(b"0 0 m 10 10 20 30 40 50 c f",b"",True),
        "curve-no-move":(b"10 10 20 30 40 50 c f",b"",False),
        "curve-short-args":(b"0 0 m 10 10 20 30 40 c f",b"",False),
        "curve-v-no-move":(b"10 10 20 20 v f",b"",False),
        "curve-y-short-args":(b"0 0 m 10 10 20 y f",b"",False),
        "curve-v-extra-args":(b"0 0 m 10 10 20 20 30 v f",b"",False),
        "curve-excessive-control":(b"0 0 m 100000 100000 -100000 -100000 0 0 c f",b"",False),
        "curve-edge-budget":(b"0 0 m "+b"0 100 100 100 100 0 c 100 -100 0 -100 0 0 c "*30+b"f",b"",False),
        "curve-degenerate-loop":(b"10 10 m 10 10 10 10 10 10 c f",b"",True),
        "curve-thin-single":(b"0 0 m 0 1000 0 -1000 0 100 c f",b"",True),
        "curve-thin-scan-budget":(b"0 0 m 0 1000 0 -1000 0 100 c f "*128,b"",False),
        "curve-offscreen-single":(b"-10000 -10000 m -9000 -10000 -11000 -10000 -10000 -10000 c f",b"",True),
        "curve-offscreen-subdivision-budget":(b"-10000 -10000 m -9000 -10000 -11000 -10000 -10000 -10000 c f "*128,b"",False),
        "text":(b"0 0 50 50 re f BT /F1 12 Tf (hidden) Tj ET",b"",False),
        "clip":(b"0 0 50 50 re W n 0 0 100 100 re f",b"",False),
        "image":(b"0 0 50 50 re f /Im0 Do",b"",False),
        "alpha":(b"/GS1 gs 0 0 50 50 re f",b"",False),
        "unbalanced":(b"q 0 0 50 50 re f",b"",False),
        "bad-stack":(b"Q 0 0 50 50 re f",b"",False),
        "bad-color":(b"2 g 0 0 50 50 re f",b"",False),
        "too-many-edges":(b"0 0 m "+b"1 1 l 2 2 l "*260+b"f",b"",False),
        "too-many-paints":(b"0 0 1 1 re f "*129,b"",False),
        "work-budget":(b"0 0 100 100 re f "*16,b"",False),
        "huge-transform":(b"100000 0 0 100000 0 0 cm 100000 0 0 100000 0 0 cm 0 0 1 1 re f",b"",False),
        "rotated-page":(b"0 0 50 50 re f",b"/Rotate 90",False),
        "cropped-page":(b"0 0 50 50 re f",b"/CropBox [0 0 50 50]",False),
        "annotation":(b"0 0 50 50 re f",b"/Annots []",False),
        "default-color":(b"0 0 50 50 re f",b"/Resources << /ColorSpace << /DefaultRGB /DeviceGray >> >>",False),
        "dangling-operands":(b"0 0 50 50 re f 1",b"",False),
        "unknown-operator":(b"0 0 50 50 re f unknown",b"",False),
    }
    args=[]
    for name,(content,extra,_) in cases.items():
        f=d/(name+".pdf");f.write_bytes(fixture(content,extra));args.append(f"0|{f}")
    lines=subprocess.check_output([str(exe),*args],text=True).splitlines()
    for (name,(_,_,ok)),line in zip(cases.items(),lines):
        assert line==("OK 1" if ok else "REFUSED 1"),(name,line)
    assert Image.open(d/"hole.pdf.0.ppm").getpixel((384,384))==(255,255,255)
    assert Image.open(d/"nonzero.pdf.0.ppm").getpixel((384,384))==(0,0,0)
    assert Image.open(d/"clipped-to-page.pdf.0.ppm").getpixel((0,0))==(0,0,0)
    assert Image.open(d/"offscreen.pdf.0.ppm").getpixel((384,384))==(255,255,255)
    assert Image.open(d/"stroke-miter.pdf.0.ppm").getpixel((384,300))==(0,0,0)
    assert Image.open(d/"stroke-miter-fallback.pdf.0.ppm").getpixel((384,300))==(255,255,255)
    print(f"{len(cases)} vector drawing/refusal and work-budget checks passed")
    rng=random.Random(491)
    for label,original in [("curves",curves.read_bytes()),("strokes",strokes.read_bytes())]:
        args=[]
        for i in range(250):
            b=bytearray(original)
            for _ in range(rng.randint(1,8)):b[rng.randrange(len(b))]=rng.randrange(256)
            f=d/f"mut-{label}-{i}.pdf";f.write_bytes(b);args.append(f"{i%2}|{f}")
        subprocess.run([str(exe),*args],check=True,stdout=subprocess.DEVNULL,timeout=90)
        print(f"250 {label} PDF structural mutations completed without panic")
    for label,box,raw,expected in [
        ("landscape",b"[0 0 150 100]",b"4 w 20 20 m 90 90 l S","OK 1"),
        ("extreme-aspect",b"[0 0 100000 1]",b"500 w 0 0 m 10000 1 l S","REFUSED 1"),
    ]:
        p=d/(label+".pdf");p.write_bytes(fixture(raw,pagebox=box))
        assert subprocess.check_output([str(exe),f"0|{p}"],text=True).strip()==expected
    print("2 additional fitted aspect-ratio checks passed")
    # Valid xref/Flate containers with varied valid/invalid graphics
    # operands exercise bounded geometry and joins, not merely checksums.
    args=[]
    ops=[b" S",b" s",b" B",b" B*",b" f",b" f*"]
    vals=[-100000,-1500,-100,-1,0,.01,1,50,99,100,1500,100000]
    for i in range(125):
        width=rng.choice([0,1,4,12,50,100000])
        cap=rng.randrange(3);join=rng.randrange(3)
        raw=f"{cap} J {join} j {width} w {rng.choice([1,5,10,100])} M 50 50 m ".encode()
        for _ in range(rng.randrange(1,6)):
            op=rng.choice([b"l",b"c",b"v",b"y",b"m"])
            count={b"l":2,b"c":6,b"v":4,b"y":4,b"m":2}[op]
            raw+=(" ".join(str(rng.choice(vals)) for _ in range(count))).encode()+b" "+op+b" "
        raw+=rng.choice(ops)
        f=d/f"program-{i}.pdf";f.write_bytes(fixture(raw));args.append(f"0|{f}")
    subprocess.run([str(exe),*args],check=True,stdout=subprocess.DEVNULL,timeout=90)
    print("125 varied stroke/fill operator programs completed without panic")
