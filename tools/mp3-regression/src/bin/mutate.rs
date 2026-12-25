#[path = "../../../../kernel/src/mp3.rs"]
mod mp3;
fn main() {
    let src=std::fs::read(std::env::args().nth(1).unwrap()).unwrap();
    let mut rng=0x91abd58375366fed_u64;
    fn rand(x:&mut u64)->u64{*x^=*x<<13;*x^=*x>>7;*x^=*x<<17;*x}
    let mut inspect_reject=0; let mut decode_reject=0; let mut decoded=0;
    for _ in 0..500 {
        let mut data=src.clone();
        for _ in 0..1+rand(&mut rng)%16 {
            let at=rand(&mut rng) as usize%data.len();
            data[at]^=1<<(rand(&mut rng)%8);
        }
        let Ok(info)=mp3::inspect(&data) else{inspect_reject+=1;continue};
        let mut dec=mp3::Playback::new();dec.reset(info);
        let mut out=[0u8;8192*4];let mut frame=0;
        let mut fail=false;
        while frame<info.frames {
            if dec.fill(&data,info,&mut out,frame).is_err(){fail=true;break}
            frame+=8192;
        }
        if fail {decode_reject+=1;} else {decoded+=1;}
    }
    println!("500 deterministic corrupt-stream mutations: inspect refused {}, decode refused {}, still decoded {}, no panic",inspect_reject,decode_reject,decoded);
}
