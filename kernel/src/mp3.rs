//! Bounded, allocation-free MPEG Layer III decoding for Flow's HDA ring.
//! Copyright notices for the underlying decoder live in nanomp3-core
//! (MIT OR Apache-2.0); pin its exact tested version in Cargo.toml.
//! No std, filesystem or allocator is used here; host tests exercise this
//! exact module.  The HDA driver owns the input and supplies output segments.
//
// We check contiguous frame headers up front, strip leading ID3v2 and
// trailing ID3v1 tags, and reject mixed rates/channels, free-format audio,
// truncation and trailing junk. Decoder faults are returned to the caller;
// we never treat an undecodable frame as a successful silent segment.
use nanomp3_core::{Decoder, MAX_SAMPLES_PER_FRAME};

pub(super) const MAX_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_SECONDS: u64 = 900;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Info {
    pub start: usize,
    pub end: usize,
    pub rate: u32,
    pub channels: u16,
    pub frames: u64, // decoded PCM frames (samples per channel)
}

struct Header {
    bytes: usize,
    rate: u32,
    channels: u16,
    samples: usize,
}

fn header(bytes: &[u8]) -> Result<Header, &'static str> {
    let [a, b, c, d] = bytes.get(..4).ok_or("MP3: truncated header")?
        .try_into().map_err(|_| "MP3: truncated header")?;
    if a != 0xff || b & 0xe0 != 0xe0 || (b >> 1) & 3 != 1 {
        return Err("MP3: not a Layer III frame");
    }
    let version = (b >> 3) & 3;
    let bitrate = (c >> 4) as usize;
    let sr = ((c >> 2) & 3) as usize;
    if version == 1 || bitrate == 0 || bitrate == 15 || sr == 3 || d & 3 == 2 {
        return Err("MP3: invalid/reserved or free-format header");
    }
    let base_rates = [44100u32, 48000, 32000];
    let mpeg1_kbps = [0u32, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
    let mpeg2_kbps = [0u32, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let (divisor, coefficient, kbps, samples) = if version == 3 {
        (1, 144_000, mpeg1_kbps[bitrate], 1152)
    } else {
        (if version == 2 { 2 } else { 4 }, 72_000, mpeg2_kbps[bitrate], 576)
    };
    let rate = base_rates[sr] / divisor;
    let bytes = (coefficient * kbps / rate + ((c >> 1) & 1) as u32) as usize;
    if bytes < 4 {
        return Err("MP3: invalid frame length");
    }
    Ok(Header {
        bytes,
        rate,
        channels: if d >> 6 == 3 { 1 } else { 2 },
        samples,
    })
}

fn tag_bounds(input: &[u8]) -> Result<(usize, usize), &'static str> {
    let mut start = 0;
    let mut end = input.len();
    if end >= 128 && &input[end - 128..end - 125] == b"TAG" {
        end -= 128;
    }
    if input.starts_with(b"ID3") {
        let tag = input.get(..10).ok_or("MP3: truncated ID3 tag")?;
        let version = tag[3];
        if !(2..=4).contains(&version) || tag[4] == 0xff {
            return Err("MP3: unsupported ID3 tag version");
        }
        if tag[6..10].iter().any(|b| b & 0x80 != 0) {
            return Err("MP3: invalid ID3 tag size");
        }
        let size = tag[6..10].iter().fold(0usize, |n, b| (n << 7) | *b as usize);
        let footer = if version == 4 && tag[5] & 0x10 != 0 { 10 } else { 0 };
        start = 10 + size + footer;
        if start > end {
            return Err("MP3: ID3 tag exceeds the file");
        }
        if footer != 0 && !input[start - 10..start].starts_with(b"3DI") {
            return Err("MP3: missing ID3 footer");
        }
    }
    Ok((start, end))
}

pub(super) fn inspect(input: &[u8]) -> Result<Info, &'static str> {
    if input.is_empty() || input.len() > MAX_BYTES {
        return Err("MP3: empty or larger than 8 MiB");
    }
    let (start, end) = tag_bounds(input)?;
    if start == end {
        return Err("MP3: no audio frames");
    }
    let first = header(&input[start..end])?;
    let (rate, channels) = (first.rate, first.channels);
    let (mut at, mut frames) = (start, 0u64);
    while at < end {
        let h = header(&input[at..end])?;
        if h.rate != rate || h.channels != channels {
            return Err("MP3: sample rate or channel layout changes");
        }
        if h.bytes > end - at {
            return Err("MP3: truncated frame");
        }
        at += h.bytes;
        frames += h.samples as u64;
        if frames > rate as u64 * MAX_SECONDS {
            return Err("MP3: longer than 15 minutes");
        }
    }
    if frames == 0 {
        return Err("MP3: no audio frames");
    }
    Ok(Info { start, end, rate, channels, frames })
}

/// The decoder workspace is ~22 KiB; keep this in static storage,
/// not on Flow's 32 KiB desktop-task stack. Nothing here is heap
/// allocated. The only owner is the desktop audio driver.
pub(super) struct Playback {
    decoder: Decoder,
    pcm: [i16; MAX_SAMPLES_PER_FRAME],
    at: usize,
    pcm_at: usize,
    pcm_len: usize,
    next_segment: u64,
}
impl Playback {
    pub const fn new() -> Self {
        Self {
            decoder: Decoder::new(),
            pcm: [0; MAX_SAMPLES_PER_FRAME],
            at: 0, pcm_at: 0, pcm_len: 0, next_segment: 0,
        }
    }

    pub fn reset(&mut self, info: Info) {
        // This exact pinned crate's reset marks the internal header invalid
        // so the next decode clears filter and bit-reservoir state in place.
        // Avoid constructing a second decoder on the kernel stack.
        nanomp3_core::__private::init(&mut self.decoder);
        self.at = info.start;
        self.pcm_at = 0;
        self.pcm_len = 0;
        self.next_segment = 0;
    }

    /// Fill exactly one stereo PCM16 little-endian segment. Calls must
    /// be chronological; the final segment is zero padded beyond EOF.
    pub fn fill(
        &mut self, input: &[u8], info: Info, output: &mut [u8], frame: u64,
    ) -> Result<(), &'static str> {
        output.fill(0);
        if output.len() % 4 != 0 || frame != self.next_segment {
            return Err("MP3: nonsequential output");
        }
        self.next_segment += (output.len() / 4) as u64;
        let nch = info.channels as usize;
        for (i, out) in output.chunks_exact_mut(4).enumerate() {
            if frame + i as u64 >= info.frames {
                break;
            }
            if self.pcm_at == self.pcm_len {
                let rest = input.get(self.at..info.end).ok_or("MP3: bad input range")?;
                let expected = header(rest)?;
                let (consumed, result) = self.decoder.decode(rest, &mut self.pcm);
                let result = result.map_err(|_| "MP3: the audio frame could not be decoded")?;
                if consumed != expected.bytes || consumed > rest.len()
                    || result.layer != 3 || result.sample_rate != info.rate
                    || result.channels.num() as usize != nch
                    || result.samples_produced != expected.samples
                {
                    return Err("MP3: decoded frame differs from its header");
                }
                self.at += consumed;
                self.pcm_at = 0;
                self.pcm_len = result.samples_produced * nch;
            }
            let left = self.pcm[self.pcm_at];
            let right = if nch == 2 { self.pcm[self.pcm_at + 1] } else { left };
            self.pcm_at += nch;
            out[..2].copy_from_slice(&left.to_le_bytes());
            out[2..].copy_from_slice(&right.to_le_bytes());
        }
        Ok(())
    }
}
