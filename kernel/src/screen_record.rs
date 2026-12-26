//! A deliberately small, silent desktop recording container.
//! No codec, audio capture, external process, or host access is required:
//! uncompressed 24-bit DIB frames and an AVI 1.0 index, written by Flow
//! after sampling its own presented canvas. This module only encodes
//! bytes into a caller's buffer; the desktop controls consent and I/O.

pub const WIDTH: usize = 320;
pub const HEIGHT: usize = 200;
pub const FPS: u32 = 2;
pub const QUICK_FRAMES: usize = 10;
pub const MAX_FRAMES: usize = 40;
pub const SAMPLE_TICKS: u64 = 50; // 100 Hz PIT
const ROW: usize = (WIDTH * 3 + 3) & !3;
const PIXEL_BYTES: usize = ROW * HEIGHT;
const FRAME_CHUNK: usize = PIXEL_BYTES + 8;
const MOVI_TYPE: usize = 220;
const FRAME_START: usize = MOVI_TYPE + 4;
pub const CAPACITY: usize = FRAME_START + MAX_FRAMES * FRAME_CHUNK + 8 + MAX_FRAMES * 16;
const _: () = assert!(CAPACITY <= 8 * 1024 * 1024);
const _: () = assert!(FRAME_START + QUICK_FRAMES * FRAME_CHUNK + 8 + QUICK_FRAMES * 16 <= 2 * 1024 * 1024);

fn fourcc(out: &mut [u8], at: usize, tag: &[u8; 4]) {
    out[at..at + 4].copy_from_slice(tag);
}

fn int(out: &mut [u8], at: usize, value: u32) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn short(out: &mut [u8], at: usize, value: u16) {
    out[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

/// Writes one frame only when all input and output bounds check out.
/// Source is a top-down packed 0x00RRGGBB canvas; AVI DIB is bottom-up
/// BGR24, letterboxed to keep the aspect ratio.
pub fn capture(out: &mut [u8], frame: usize, width: usize, height: usize, pixels: &[u32]) -> bool {
    if frame >= MAX_FRAMES || width == 0 || height == 0
        || width > 8192 || height > 8192
        || pixels.len() < width * height || out.len() < CAPACITY
    {
        return false;
    }
    let offset = FRAME_START + frame * FRAME_CHUNK;
    fourcc(out, offset, b"00db");
    int(out, offset + 4, PIXEL_BYTES as u32);
    let data = &mut out[offset + 8..offset + FRAME_CHUNK];
    data.fill(0);
    let (w, h) = if width * HEIGHT > height * WIDTH {
        (WIDTH, (height * WIDTH / width).max(1))
    } else {
        ((width * HEIGHT / height).max(1), HEIGHT)
    };
    let left = (WIDTH - w) / 2;
    let top = (HEIGHT - h) / 2;
    for y in 0..h {
        let sy = ((2 * y + 1) * height / (2 * h)).min(height - 1);
        let offset = (HEIGHT - 1 - top - y) * ROW + left * 3;
        let line = &mut data[offset..offset + w * 3];
        for x in 0..w {
            let sx = ((2 * x + 1) * width / (2 * w)).min(width - 1);
            let pixel = pixels[sy * width + sx];
            line[x * 3] = pixel as u8;
            line[x * 3 + 1] = (pixel >> 8) as u8;
            line[x * 3 + 2] = (pixel >> 16) as u8;
        }
    }
    true
}

/// Finalizes only the N frames already written by the caller. The AVI
/// header declares exactly that many frames, never unused buffer bytes.
/// idx1 addresses are relative to the 'movi' FOURCC, including its 4 bytes.
pub fn finish(out: &mut [u8], frames: usize) -> Option<usize> {
    if frames == 0 || frames > MAX_FRAMES || out.len() < CAPACITY {
        return None;
    }
    for i in 0..frames {
        let at = FRAME_START + i * FRAME_CHUNK;
        if &out[at..at + 4] != b"00db"
            || out[at + 4..at + 8] != (PIXEL_BYTES as u32).to_le_bytes()
        {
            return None;
        }
    }
    let index = FRAME_START + frames * FRAME_CHUNK;
    let length = index + 8 + frames * 16;
    let h = &mut out[..FRAME_START];
    h.fill(0);
    fourcc(h, 0, b"RIFF");
    int(h, 4, (length - 8) as u32);
    fourcc(h, 8, b"AVI ");
    fourcc(h, 12, b"LIST");
    int(h, 16, 192);
    fourcc(h, 20, b"hdrl");
    fourcc(h, 24, b"avih");
    int(h, 28, 56);
    int(h, 32, 1_000_000 / FPS);
    int(h, 36, FRAME_CHUNK as u32 * FPS);
    int(h, 44, 0x10); // AVIF_HASINDEX
    int(h, 48, frames as u32);
    int(h, 56, 1); // one video stream; no fictitious audio
    int(h, 60, PIXEL_BYTES as u32);
    int(h, 64, WIDTH as u32);
    int(h, 68, HEIGHT as u32);
    fourcc(h, 88, b"LIST");
    int(h, 92, 116);
    fourcc(h, 96, b"strl");
    fourcc(h, 100, b"strh");
    int(h, 104, 56);
    fourcc(h, 108, b"vids");
    fourcc(h, 112, b"DIB ");
    int(h, 128, 1); // dwScale
    int(h, 132, FPS);
    int(h, 140, frames as u32);
    int(h, 144, PIXEL_BYTES as u32);
    int(h, 148, u32::MAX);
    short(h, 160, WIDTH as u16);
    short(h, 162, HEIGHT as u16);
    fourcc(h, 164, b"strf");
    int(h, 168, 40);
    int(h, 172, 40);
    int(h, 176, WIDTH as u32);
    int(h, 180, HEIGHT as u32);
    short(h, 184, 1);
    short(h, 186, 24); // BI_RGB, compression = 0
    int(h, 192, PIXEL_BYTES as u32);
    fourcc(h, 212, b"LIST");
    int(h, 216, (4 + frames * FRAME_CHUNK) as u32);
    fourcc(h, MOVI_TYPE, b"movi");
    fourcc(out, index, b"idx1");
    int(out, index + 4, (frames * 16) as u32);
    for i in 0..frames {
        let p = index + 8 + i * 16;
        fourcc(out, p, b"00db");
        int(out, p + 4, 0x10); // every raw frame is a keyframe
        int(out, p + 8, (4 + i * FRAME_CHUNK) as u32);
        int(out, p + 12, PIXEL_BYTES as u32);
    }
    Some(length)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_input_and_short_file() {
        let mut out = vec![0; CAPACITY];
        assert!(!capture(&mut out, 0, 0, 1, &[]));
        assert!(!capture(&mut out, 0, 8193, 1, &[]));
        assert!(!capture(&mut out, 0, 2, 2, &[0; 3]));
        assert!(!capture(&mut out, MAX_FRAMES, 1, 1, &[0]));
        assert_eq!(finish(&mut out, 0), None);
        assert_eq!(finish(&mut out, 1), None);
        assert!(capture(&mut out, 0, 1, 1, &[0xff0000]));
        assert_eq!(finish(&mut out, 2), None);
        assert_eq!(finish(&mut out, 1), Some(FRAME_START + FRAME_CHUNK + 24));
    }
    #[test]
    fn bgr_order_vertical_direction_and_bars() {
        let mut out = vec![0; CAPACITY];
        assert!(capture(&mut out, 0, 2, 2, &[0xff0000, 0x00ff00, 0x0000ff, 0xffffff]));
        let base = FRAME_START + 8;
        assert_eq!(&out[base..base + 3], &[0, 0, 0]); // left letterbox
        assert_eq!(&out[base + 60 * 3..base + 61 * 3], &[255, 0, 0]); // lower-left blue
        let top = base + (HEIGHT - 1) * ROW + 60 * 3;
        assert_eq!(&out[top..top + 3], &[0, 0, 255]); // upper-left red
    }
    #[test]
    fn full_fixture() {
        let mut out = vec![0; CAPACITY];
        for i in 0..MAX_FRAMES {
            assert!(capture(&mut out, i, 2, 1, &[0xff0000 >> (i % 5), 0x00ff00]));
        }
        let length = finish(&mut out, MAX_FRAMES).unwrap();
        assert_eq!(length, CAPACITY);
        assert_eq!(u32::from_le_bytes(out[48..52].try_into().unwrap()), MAX_FRAMES as u32);
        let index = FRAME_START + MAX_FRAMES * FRAME_CHUNK;
        assert_eq!(&out[index..index + 4], b"idx1");
        assert_eq!(u32::from_le_bytes(out[index + 16..index + 20].try_into().unwrap()), 4);
        // Optional external decoder verification with a test-only file.
        if let Ok(path) = std::env::var("FLOW_RECORD_FIXTURE") {
            std::fs::write(path, &out[..length]).unwrap();
        }
    }
}
