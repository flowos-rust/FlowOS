//! Decode AAC-LC entirely in the PE process. Only stereo PCM16 crosses the
//! Flow syscall boundary; unsupported or invalid audio leaves the picture.
use crate::{section, video};
use alloc::{vec, vec::Vec};
use core::arch::asm;
use ruaac::{AacDecoder, AudioSpecificConfig, SbrSignal, SbrStatus};

const MAX_FRAMES: usize = 480_000;
const END_BIT: i64 = 1 << 32;

fn call(op: u64, a: u64, b: u64) -> i64 {
    let result: i64;
    // Flow's ABI preserves the general registers other than RAX, and this
    // call may read the PCM at the supplied pointer (no `nomem`).
    unsafe {
        asm!("int 0x80", inlateout("rax") 10u64 => result,
        in("rdi") op, in("rsi") a, in("rdx") b, options(nostack))
    };
    result
}

pub enum Position {
    Waiting,
    Sounding(u32),
    Finished(u32),
    Lost,
}

pub struct Sound {
    rate: u32,
}

impl Sound {
    pub fn upload(
        bytes: &[u8],
        track: video::AacTrack,
        spans: &[video::Span],
        video_frames: usize,
        fps_num: u32,
        fps_den: u32,
    ) -> Result<Self, &'static str> {
        let asc = section(bytes, track.config).ok_or("AAC configuration missing")?;
        // Explicit front/center or L/R. No PCE, HE-AAC, extension rates, or
        // channel reordering in the preview. `0x12 0x10` is 44.1 kHz stereo.
        if asc.len() < 2 || asc[0] >> 3 != 2 || !matches!((asc[1] >> 3) & 15, 1 | 2) {
            return Err("AAC preview needs LC mono or stereo");
        }
        let config = AudioSpecificConfig::parse(asc).map_err(|_| "AAC configuration rejected")?;
        if matches!(config.sbr(), SbrSignal::Present { .. }) {
            return Err("HE-AAC is not supported");
        }
        let mut decoder =
            AacDecoder::new(&config).map_err(|_| "AAC decoder refused this configuration")?;
        let channels = decoder.channels();
        if !matches!(channels, 1 | 2)
            || decoder.sample_rate() != track.rate
            || decoder.frame_length() != 1024
        {
            return Err("AAC config and sample tables disagree");
        }
        let max_for_video = (video_frames as u64 * u64::from(fps_den) * u64::from(track.rate)
            / u64::from(fps_num)) as usize;
        let frames = track.frames.min(max_for_video);
        if !(1..=MAX_FRAMES).contains(&frames) {
            return Err("AAC preview is limited to 480,000 PCM frames");
        }
        if call(0, track.rate as u64, frames as u64) != 0 {
            return Err("no free Flow HD Audio output");
        }
        let sound = Sound { rate: track.rate };
        // Drop the transport on every failure after BEGIN; nothing plays
        // unless the entire PCM buffer is decoded and supplied successfully.
        let mut planar = vec![0f32; 1024 * channels];
        let mut pcm: Vec<u8> = vec![0; 4096];
        let end = track.skip + frames;
        let mut written = 0;
        for (i, &span) in spans.iter().take(track.samples).enumerate() {
            let start = i * 1024;
            if start >= end {
                break;
            }
            if span.len > 8192 {
                return Err("AAC packet exceeds 8 KiB");
            }
            let data = section(bytes, span).ok_or("AAC packet out of range")?;
            let out = decoder
                .decode(data, &mut planar)
                .map_err(|_| "AAC packet rejected")?;
            if out.sbr != SbrStatus::Absent {
                return Err("HE-AAC packet is not supported");
            }
            if out.samples != 1024 || out.channels != channels {
                return Err("AAC frame layout changed");
            }
            let from = track.skip.saturating_sub(start).min(1024);
            let to = (end - start).min(1024);
            for (j, k) in (from..to).enumerate() {
                let convert = |x: f32| (x.clamp(-1.0, 1.0) * 32767.0) as i16;
                let l = convert(planar[k]);
                let r = convert(planar[k + 1024 * (channels - 1)]);
                pcm[j * 4..j * 4 + 2].copy_from_slice(&l.to_le_bytes());
                pcm[j * 4 + 2..j * 4 + 4].copy_from_slice(&r.to_le_bytes());
            }
            let count = to - from;
            if count != 0 && call(1, pcm.as_ptr() as u64, (count * 4) as u64) != 0 {
                return Err("Flow PCM upload refused");
            }
            written += count;
        }
        if written != frames {
            return Err("AAC track ended before its duration");
        }
        Ok(sound)
    }

    pub fn play(&self) -> bool {
        call(2, 0, 0) == 0
    }
    pub fn pause(&self) {
        call(3, 0, 0);
    }

    pub fn position(&self) -> Position {
        let n = call(4, 0, 0);
        let millis = |frames| ((frames as u64) * 1000 / u64::from(self.rate)) as u32;
        match n {
            -2 => Position::Waiting,
            n if n < 0 => Position::Lost,
            n if n & END_BIT != 0 => Position::Finished(millis(n & !END_BIT)),
            n => Position::Sounding(millis(n)),
        }
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        call(5, 0, 0);
    }
}
