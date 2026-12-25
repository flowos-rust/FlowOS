#[path = "../../../kernel/src/mp3.rs"]
mod mp3;
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let input = std::fs::read(&args[1]).unwrap();
    let info = mp3::inspect(&input).unwrap();
    let mut d = mp3::Playback::new();
    d.reset(info);
    let mut output = Vec::new();
    let mut segment = [0u8; 8192*4];
    let mut at = 0;
    while at < info.frames {
        d.fill(&input, info, &mut segment, at).unwrap();
        let len = (info.frames - at).min(8192) as usize*4;
        assert!(segment[len..].iter().all(|&b| b == 0));
        output.extend_from_slice(&segment[..len]);
        at += 8192;
    }
    let mut d2 = mp3::Playback::new();
    d2.reset(info);
    let mut second = vec![0u8; info.frames as usize * 4];
    d2.fill(&input, info, &mut second, 0).unwrap();
    assert_eq!(output, second);
    d.reset(info);
    d.fill(&input, info, &mut segment, 0).unwrap();
    assert_eq!(&segment[..output.len().min(segment.len())], &output[..output.len().min(segment.len())]);
    assert!(d.fill(&input, info, &mut segment, 0).is_err());
    // Truncated streams and wrong formats refuse cleanly.
    assert!(mp3::inspect(&input[..input.len()-1]).is_err());
    assert!(mp3::inspect(&[0;128]).is_err());
    assert!(mp3::inspect(b"ID3\x03\0\0\x7f\x7f\x7f\x7f").is_err());
    assert!(mp3::inspect(&vec![0;mp3::MAX_BYTES+1]).is_err());
    assert!(output.iter().any(|&b|b != 0));
    if info.channels == 1 { assert!(output.chunks_exact(4).all(|f| f[..2] == f[2..])); }
    std::fs::write(&args[2], &output).unwrap();
    println!("{}: bytes={} rate={} channels={} frames={} PCM bytes={} split/reset/EOF checks passed",args[1], input.len(), info.rate, info.channels, info.frames, output.len());
}
