#!/usr/bin/env python3
"""Compile exact native AVI encoder/parser, verify bounds and independent decoding."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT=Path(__file__).resolve().parents[1]

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--rustc',default='rustc')
    p.add_argument('--ffprobe',default='ffprobe')
    p.add_argument('--ffmpeg',default='ffmpeg')
    a=p.parse_args()
    with tempfile.TemporaryDirectory() as d:
        d=Path(d)
        rs=d/'harness.rs'
        rs.write_text(f'''
#[path={json.dumps(str(ROOT/'kernel/src/screen_record.rs'))}]
mod screen_record;
#[path={json.dumps(str(ROOT/'kernel/src/video.rs'))}]
mod video;
#[test]
fn native_decoder_roundtrip_and_refusals() {{
    let mut out = vec![0; screen_record::CAPACITY];
    let canvas = [0xff0000, 0x00ff00, 0x0000ff, 0xffffff];
    assert!(screen_record::capture(&mut out, 0, 2, 2, &canvas));
    assert!(screen_record::capture(&mut out, 1, 2, 2, &[0x00ff00;4]));
    let len = screen_record::finish(&mut out, 2).unwrap();
    out.truncate(len);
    let mut index = Box::new(video::Index::new());
    let info = video::parse(&out, &mut index);
    assert!(info.playable, "{{}}", info.refusal);
    assert_eq!(info.codec, *b"DIB ");
    assert_eq!((info.width,info.height,info.fps_num,info.fps_den,info.frame_count,info.duration_ms,info.audio_kind),(320,200,2,1,2,1000,0));
    assert!(screen_record::QUICK_FRAMES == 10 && screen_record::MAX_FRAMES == 40);
    let first = index.frames[0];
    let raw = &out[first.offset as usize..(first.offset+first.len) as usize];
    let mut pixels = vec![0;320*200*3];
    assert_eq!(video::decode_dib24(raw,&mut pixels,320,200).unwrap(), (320,200,320,200));
    let p = |x:usize,y:usize| &pixels[(y*320+x)*3..(y*320+x)*3+3];
    assert_eq!(p(0,0),[0,0,0]); // letterbox
    assert_eq!(p(60,0),[255,0,0]);
    assert_eq!(p(259,0),[0,255,0]);
    assert_eq!(p(60,199),[0,0,255]);
    assert_eq!(p(259,199),[255,255,255]);
    assert!(video::decode_dib24(&raw[..raw.len()-1],&mut pixels,320,200).is_err());
    assert!(video::decode_dib24(raw,&mut pixels[..3],320,200).is_err());
    assert!(video::decode_dib24(raw,&mut pixels,0,200).is_err());
    for (offset, value) in [(186usize, 32u8),(184, 2),(188, 1),(176, 0),(183, 128),(228, 0xff)] {{
        let mut bad=out.clone();
        bad[offset]=value;
        assert!(!video::parse(&bad,&mut index).playable,"accepted corrupt header at {{offset}}");
    }}
    assert!(!video::parse(&out[..out.len()-1],&mut index).playable);
    let mut full = vec![0;screen_record::CAPACITY];
    for f in 0..screen_record::MAX_FRAMES {{
        assert!(screen_record::capture(&mut full, f, 2, 2, &canvas));
    }}
    let full_len = screen_record::finish(&mut full, screen_record::MAX_FRAMES).unwrap();
    assert!(full_len > 2*1024*1024 && full_len < 8*1024*1024);
    let fi = video::parse(&full[..full_len], &mut index);
    assert!(fi.playable && fi.frame_count == 40 && fi.duration_ms == 20_000);
    let quick_len = screen_record::finish(&mut full, screen_record::QUICK_FRAMES).unwrap();
    let qi = video::parse(&full[..quick_len], &mut index);
    assert!(qi.playable && qi.frame_count == 10 && qi.duration_ms == 5_000 && quick_len < 2*1024*1024);
    // Deterministic damaged-input exercises: every parse must be bounded
    // and any accepted DIB frame must decode into the exact bounded buffer.
    let mut seed=0x7265636fu32;
    for _ in 0..300 {{
        seed=seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let at=(seed as usize)%out.len();
        let mut bad=out.clone();
        bad[at]^=(seed>>16) as u8|1;
        let i=video::parse(&bad,&mut index);
        if i.playable && i.codec==*b"DIB " {{
            for span in &index.frames[..i.frame_count] {{
                assert!(video::decode_dib24(&bad[span.offset as usize..(span.offset+span.len) as usize],&mut pixels,i.width,i.height).is_ok());
            }}
        }}
    }}
}}
''')
        bin=d/'test'
        subprocess.run([a.rustc,'--edition','2021','--test',str(rs),'-o',str(bin)],check=True)
        avi=d/'fixture.avi'
        subprocess.run([str(bin)],env={**os.environ,'FLOW_RECORD_FIXTURE':str(avi)},check=True)
        meta=json.loads(subprocess.check_output([a.ffprobe,'-v','error','-show_streams','-of','json',str(avi)]))
        st,=meta['streams']
        assert (st['codec_name'],st['width'],st['height'],st['nb_frames'],st['r_frame_rate'],float(st['duration']))==('rawvideo',320,200,'40','2/1',20.0)
        md5=subprocess.check_output([a.ffmpeg,'-v','error','-i',str(avi),'-f','framemd5','-'],text=True)
        frames=[l for l in md5.splitlines() if l and not l.startswith('#')]
        assert len(frames)==40 and len({l.rsplit(',',1)[-1].strip() for l in frames})>=2
        print('PASS 40-frame AVI independently decoded; 320x200, 2 fps, 20s, silent, distinct frames')
if __name__=='__main__':main()
