#!/usr/bin/env python3
"""Run the real bounded JPEG decoder on synthetic (no external) fixtures."""
import pathlib,random,subprocess,tempfile
from PIL import Image,ImageDraw
ROOT=pathlib.Path(__file__).resolve().parents[1]
source=(ROOT/'kernel/src/browser.rs').read_text()
section=source[source.index('const JPEG_BAD:'):source.index('const GIF_BAD:')]
RUST=r'''
mod decoder {
    const PNG_BIG: &str="past bounds";
    const IMAGE_WIDTH: usize=640;
    const IMAGE_HEIGHT: usize=300;
    include!("decoder.rs");
}
fn main() {
    let args:Vec<_>=std::env::args().collect();
    let mut scratch=vec![0x8a;208896]; let mut out=vec![0x5a; 1024*1024*3];
    let input=std::fs::read(&args[2]).unwrap();
    let (w,h)=(args[3].parse().unwrap(),args[4].parse().unwrap());
    let result=if args[1]=="old" {
        let mut full=vec![0;1280*960*3]; decoder::decode_jpeg(&input,&mut full,&mut out)
    } else if args[1]=="short" {
        decoder::decode_document_jpeg(&input,&mut scratch[..10],&mut out,w,h)
    } else if args[1]=="tinyout" {
        decoder::decode_document_jpeg(&input,&mut scratch,&mut out[..10],w,h)
    } else {
        decoder::decode_document_jpeg(&input,&mut scratch,&mut out,w,h)
    };
    match result {
        Ok((sw,sh,dw,dh))=> {
            assert!(out[dw*dh*3..].iter().all(|&x|x==0x5a));
            println!("OK {sw} {sh} {dw} {dh}");
            std::fs::write(&args[5],&out[..dw*dh*3]).unwrap();
        }
        Err(e)=>println!("ERR {e}")
    }
}
'''
with tempfile.TemporaryDirectory() as td:
    d=pathlib.Path(td)
    (d/'decoder.rs').write_text(section)
    (d/'main.rs').write_text(RUST)
    exe=d/'decode'
    subprocess.run(['rustc','--edition=2021','-O','-A','warnings',str(d/'main.rs'),'-o',str(exe)],check=True)
    out=d/'rgb.bin'
    def run(mode,p,w=640,h=600):
        r=subprocess.run([str(exe),mode,str(p),str(w),str(h),str(out)],capture_output=True,text=True,timeout=20)
        assert r.returncode==0,r.stderr
        parts=r.stdout.split()
        if parts[0]=='ERR':return None
        return tuple(map(int,parts[1:])),out.read_bytes()
    def picture(w,h):
        im=Image.new('RGB',(w,h),'white')
        draw=ImageDraw.Draw(im)
        draw.rectangle((0,0,w//2-1,h//2-1),fill=(220,30,40))
        draw.rectangle((w//2,0,w-1,h//2-1),fill=(25,190,50))
        draw.rectangle((0,h//2,w//2-1,h-1),fill=(20,40,210))
        draw.rectangle((w//2,h//2,w-1,h-1),fill=(245,220,30))
        for y in range(40,h-30,49):
            draw.line((w//5,y,w*4//5,y),fill=(20,20,20),width=2)
        return im
    p=d/'portrait.jpg';picture(1654,2339).save(p,'JPEG',quality=85)
    assert p.stat().st_size<512*1024
    dim,rgb=run('document',p);assert dim==(1654,2339,424,600),dim
    im=Image.frombytes('RGB',(424,600),rgb)
    for (x,y),expected in [((20,20),(220,30,40)),((400,20),(25,190,50)),((20,570),(20,40,210)),((400,570),(245,220,30))]:
        assert max(abs(a-b) for a,b in zip(im.getpixel((x,y)),expected))<8,(x,y,im.getpixel((x,y)))
    assert run('old',p) is None
    assert run('short',p) is None and run('tinyout',p) is None
    assert run('document',p,1025,600) is None
    small=d/'small.jpg';picture(211,333).save(small,'JPEG',quality=82)
    # Same source, same 640x300 fit, byte-identical old vs stripe output.
    a=run('old',small);b=run('document',small,640,300);assert a==b
    # Check a very small fit with boxes spanning multiple MCU stripes.
    tiny=run('document',small,1,1);assert tiny[0]==(211,333,1,1)
    full=run('document',small,211,333)[1]
    assert tiny[1]==bytes(sum(full[c::3])//(211*333) for c in range(3)),tiny
    # Ordinary grayscale and 4:4:4 portrait images fit and paint.
    gray=d/'gray.jpg';picture(1654,2339).convert('L').save(gray,'JPEG',quality=80)
    dims,pix=run('document',gray);assert dims==dim and pix[0]==pix[1]==pix[2]
    c444=d/'444.jpg';picture(1654,2339).save(c444,'JPEG',quality=75,subsampling=0)
    assert run('document',c444)[0]==dim
    progressive=d/'progressive.jpg';picture(211,333).save(progressive,'JPEG',progressive=True)
    assert run('document',progressive) is None
    too_big=d/'oversize.jpg';Image.new('RGB',(2049,100)).save(too_big,'JPEG')
    assert run('document',too_big) is None
    malformed=d/'bad.jpg'
    raw=small.read_bytes()
    for bad in [raw[:-2],raw[:50],raw[:len(raw)//2],b'\xff\xd8\xff\xd9']:
        malformed.write_bytes(bad);assert run('document',malformed) is None
    # Mutated source should either decode safely or refuse; never panic.
    rng=random.Random(345)
    rejects=0
    for i in range(120):
        bad=bytearray(raw)
        for _ in range(rng.randint(1,4)):
            pos=rng.randrange(len(bad));bad[pos]^=1<<rng.randrange(8)
        malformed.write_bytes(bad)
        rejects+=run('document',malformed,40,65) is None
    print(f"Portrait 1654x2339 -> 424x600, grayscale/4:4:4, old decoder equivalence, box crossing, bounds and truncation passed; 120 mutations, {rejects} refused, no panic.")
