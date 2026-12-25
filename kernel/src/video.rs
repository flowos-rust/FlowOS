//! Original, bounded video-container parsing for Flow's built-in
//! player.  This module knows nothing about disks, windows or sound
//! hardware: it takes the bytes of one file the desktop already read
//! and either indexes real frames the player can decode, or names
//! exactly why it cannot.
//!
//! Playable here, honestly and only this far:
//!   * AVI whose video stream is Motion JPEG (`MJPG`/`JPEG`) -- every
//!     frame is an independent baseline JPEG, decoded by the same
//!     checked decoder Photos and the browser already use -- with an
//!     optional PCM16 audio stream.
//!   * AVI with a bottom-up, uncompressed 24-bit BI_RGB DIB stream
//!     (including the native desktop recorder's actual saved files).
//!   * MP4 (ISO-BMFF) whose video sample entry is `jpeg`/`mjpa`/`mjpb`,
//!     again Motion JPEG samples, with optional PCM16 audio
//!     (`sowt`/`twos`).  The sample tables (`stts`/`stsc`/`stsz`/
//!     `stco`/`co64`) are walked and every sample is bounds-checked
//!     against the file before it is indexed.
//!
//! Inspected but NOT played: MP4 `avc1` (H.264).  The `avcC` record,
//! its SPS (profile, level and the picture size the SPS itself
//! declares, Exp-Golomb parsed from the de-emulated RBSP) and the
//! length-prefixed NAL units of every sample are checked and
//! counted, so the player can say precisely what the file is.  No
//! H.264 picture is decoded by this module: `avc1` still comes back
//! `playable: false` for the built-in Motion JPEG player. The ring-3
//! preview uses the indexed AVC and AAC packet ranges.
//!
//! Bounds are part of the format claim: at most 640x480, at most
//! 30 fps, at most 3600 frames and 4096 audio chunks in one file,
//! which the desktop reads whole (16 MiB at most) before calling in.

pub const MAX_WIDTH: u32 = 640;
pub const MAX_HEIGHT: u32 = 480;
pub const MAX_FPS: u32 = 30;
pub const MAX_FRAMES: usize = 3600;
pub const MAX_AUDIO_CHUNKS: usize = 4096;
pub const MAX_FILE: usize = 16 * 1024 * 1024;

/// One indexed frame or audio chunk: a byte range of the file.
#[derive(Clone, Copy)]
pub struct Span {
    pub offset: u32,
    pub len: u32,
}

pub const NO_SPAN: Span = Span { offset: 0, len: 0 };

/// The index the desktop keeps in a static: frame ranges in play
/// order and audio chunk ranges in timeline order.  Audio chunks
/// concatenated are the PCM stream; a chunk boundary is not a gap.
pub struct Index {
    pub frames: [Span; MAX_FRAMES],
    pub audio: [Span; MAX_AUDIO_CHUNKS],
    /// Bounds-checked avcC data, present only after validating every AVC sample.
    pub avc_config: Span,
    /// Single-description, constant-rate video without composition offsets or nonidentity edits.
    pub avc_simple_timing: bool,
    /// Optional AAC-LC AudioSpecificConfig and a bounded linear timeline.
    pub aac: Option<AacTrack>,
}

impl Index {
    pub const fn new() -> Self {
        Index {
            frames: [NO_SPAN; MAX_FRAMES],
            audio: [NO_SPAN; MAX_AUDIO_CHUNKS],
            avc_config: NO_SPAN,
            avc_simple_timing: false,
            aac: None,
        }
    }
}

#[derive(Clone, Copy)]
pub struct AacTrack {
    pub config: Span,
    pub samples: usize,
    pub rate: u32,
    /// Decoded PCM frames before the presentation start.
    pub skip: usize,
    /// Frames in the presentation, after trimming encoder priming and padding.
    pub frames: usize,
}

/// What one file turned out to be.  `codec`/`audio_codec` are the
/// file's own four characters, so a refusal can name them.
#[derive(Clone, Copy)]
pub struct Info {
    /// 1 AVI, 2 MP4.
    pub kind: u8,
    pub playable: bool,
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub duration_ms: u64,
    pub frame_count: usize,
    pub codec: [u8; 4],
    /// 0 no audio stream, 1 PCM16 the player can sound, 2 an audio
    /// stream exists but is not PCM16 (the picture still plays,
    /// silently, and the player says so).
    pub audio_kind: u8,
    pub audio_codec: [u8; 4],
    pub audio_rate: u32,
    pub audio_channels: u16,
    pub audio_chunks: usize,
    /// Total PCM bytes across the audio chunks (kind 1 only).
    pub audio_bytes: u64,
    /// MP4 `twos` audio is big-endian PCM; everything else here is
    /// little-endian.
    pub audio_big_endian: bool,
    /// H.264 inspection (avc1 only): profile_idc, level_idc, the
    /// SPS-declared picture size, and NAL units counted across all
    /// samples with how many are IDR keyframes.
    pub h264_profile: u8,
    pub h264_level: u8,
    pub h264_width: u32,
    pub h264_height: u32,
    pub h264_nals: u32,
    pub h264_idr: u32,
    /// Why it will not play, when it will not.  Empty when playable.
    pub refusal: &'static str,
}

impl Info {
    fn blank(kind: u8) -> Self {
        Info {
            kind,
            playable: false,
            width: 0,
            height: 0,
            fps_num: 0,
            fps_den: 1,
            duration_ms: 0,
            frame_count: 0,
            codec: *b"????",
            audio_kind: 0,
            audio_codec: *b"????",
            audio_rate: 0,
            audio_channels: 0,
            audio_chunks: 0,
            audio_bytes: 0,
            audio_big_endian: false,
            h264_profile: 0,
            h264_level: 0,
            h264_width: 0,
            h264_height: 0,
            h264_nals: 0,
            h264_idr: 0,
            refusal: "",
        }
    }

    /// Whole frames per second, rounded, for display.
    pub fn fps_whole(&self) -> u32 {
        if self.fps_den == 0 {
            0
        } else {
            (self.fps_num + self.fps_den / 2) / self.fps_den
        }
    }

    /// The frame showing at `ms` into the file, clamped to the last.
    pub fn frame_at(&self, ms: u64) -> usize {
        if self.frame_count == 0 || self.fps_num == 0 {
            return 0;
        }
        let at = ms * self.fps_num as u64 / (1000 * self.fps_den.max(1) as u64);
        (at as usize).min(self.frame_count - 1)
    }
}

fn u16le(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(at)?, *b.get(at + 1)?]))
}
fn u32le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *b.get(at)?,
        *b.get(at + 1)?,
        *b.get(at + 2)?,
        *b.get(at + 3)?,
    ]))
}
fn u16be(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]))
}
fn u32be(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes([
        *b.get(at)?,
        *b.get(at + 1)?,
        *b.get(at + 2)?,
        *b.get(at + 3)?,
    ]))
}
fn u64be(b: &[u8], at: usize) -> Option<u64> {
    let mut v = 0u64;
    for i in 0..8 {
        v = v << 8 | *b.get(at + i)? as u64;
    }
    Some(v)
}
fn fourcc(b: &[u8], at: usize) -> Option<[u8; 4]> {
    Some([*b.get(at)?, *b.get(at + 1)?, *b.get(at + 2)?, *b.get(at + 3)?])
}
fn eq_ci(a: &[u8; 4], b: &[u8; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.eq_ignore_ascii_case(y))
}

/// Parse one whole file by its own bytes, never its name.  The
/// returned Info is filled as far as the file honestly allows even
/// when it refuses, so the player can show what it found.
pub fn parse(bytes: &[u8], index: &mut Index) -> Info {
    index.avc_config = NO_SPAN;
    index.avc_simple_timing = false;
    index.aac = None;
    if bytes.len() > MAX_FILE {
        let mut info = Info::blank(0);
        info.refusal = "video file over 16 MiB; no streaming yet";
        return info;
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"AVI " {
        parse_avi(bytes, index)
    } else if bytes.len() >= 8 && &bytes[4..8] == b"ftyp" {
        parse_mp4(bytes, index)
    } else {
        let mut info = Info::blank(0);
        info.refusal = "not an AVI or MP4 video, by its own bytes";
        info
    }
}

fn check_picture(info: &mut Info) -> bool {
    if info.width == 0 || info.height == 0 {
        info.refusal = "the video stream declares no picture size";
        return false;
    }
    if info.width > MAX_WIDTH || info.height > MAX_HEIGHT {
        info.refusal = "picture larger than 640x480; Flow decodes video up to 640x480 yet";
        return false;
    }
    if info.fps_num == 0 || info.fps_den == 0 {
        info.refusal = "the video stream declares no frame rate";
        return false;
    }
    if info.fps_num as u64 > MAX_FPS as u64 * info.fps_den as u64 {
        info.refusal = "faster than 30 frames a second; Flow plays video up to 30 fps yet";
        return false;
    }
    if info.frame_count == 0 {
        info.refusal = "no video frames in the file";
        return false;
    }
    true
}

fn finish_duration(info: &mut Info) {
    if info.fps_num > 0 {
        info.duration_ms =
            info.frame_count as u64 * 1000 * info.fps_den.max(1) as u64 / info.fps_num as u64;
    }
}

// ---- AVI ------------------------------------------------------------------
// RIFF chunks, walked with every length checked against the file.
// The header lists (hdrl/strl) say what the streams are; the movi
// list holds the frames themselves as `NNdc`/`NNdb` chunks and the
// sound as `NNwb`, NN being the stream number.  `idx1` is not
// trusted or needed: the movi walk is the index.

struct AviStream {
    kind: [u8; 4],    // vids / auds
    handler: [u8; 4], // codec fourcc for video
    scale: u32,
    rate: u32,
    // strf, video: BITMAPINFOHEADER; audio: WAVEFORMATEX.
    width: u32,
    height: u32,
    compression: [u8; 4],
    dib24: bool,
    format_tag: u16,
    channels: u16,
    sample_rate: u32,
    bits: u16,
}

const NO_STREAM: AviStream = AviStream {
    kind: *b"????",
    handler: *b"????",
    scale: 0,
    rate: 0,
    width: 0,
    height: 0,
    compression: *b"????",
    dib24: false,
    format_tag: 0,
    channels: 0,
    sample_rate: 0,
    bits: 0,
};

fn parse_avi(b: &[u8], index: &mut Index) -> Info {
    let mut info = Info::blank(1);
    let riff_end = match u32le(b, 4) {
        Some(n) => (8 + n as usize).min(b.len()),
        None => {
            info.refusal = "damaged AVI: no RIFF size";
            return info;
        }
    };
    let mut streams = [NO_STREAM; 4];
    let mut stream_count = 0usize;
    let mut avih_us_per_frame = 0u32;
    let mut movi: Option<(usize, usize)> = None; // body range

    // One chunk walk used for the top level and, recursively in
    // spirit, the header lists.  Depth is bounded by construction:
    // top -> hdrl -> strl, and movi's optional rec lists.
    fn walk(
        b: &[u8],
        mut at: usize,
        end: usize,
        depth: u8,
        streams: &mut [AviStream; 4],
        stream_count: &mut usize,
        avih_us: &mut u32,
        movi: &mut Option<(usize, usize)>,
        current: Option<usize>,
    ) -> Result<(), &'static str> {
        while at + 8 <= end {
            let id = fourcc(b, at).ok_or("damaged AVI chunk")?;
            let len = u32le(b, at + 4).ok_or("damaged AVI chunk")? as usize;
            let body = at + 8;
            if body + len > end || body + len > b.len() {
                return Err("an AVI chunk claims bytes past the file");
            }
            if &id == b"LIST" && len >= 4 {
                let what = fourcc(b, body).ok_or("damaged AVI list")?;
                if &what == b"movi" {
                    *movi = Some((body + 4, body + len));
                } else if depth < 3 {
                    let cur = if &what == b"strl" {
                        if *stream_count < streams.len() {
                            *stream_count += 1;
                            Some(*stream_count - 1)
                        } else {
                            None
                        }
                    } else {
                        current
                    };
                    walk(
                        b,
                        body + 4,
                        body + len,
                        depth + 1,
                        streams,
                        stream_count,
                        avih_us,
                        movi,
                        cur,
                    )?;
                }
            } else if &id == b"avih" && len >= 40 {
                *avih_us = u32le(b, body).unwrap_or(0);
                // dwWidth/dwHeight sit at 32/36 of MainAVIHeader.
                let _ = (u32le(b, body + 32), u32le(b, body + 36));
            } else if &id == b"strh" && len >= 56 {
                if let Some(s) = current.and_then(|i| streams.get_mut(i)) {
                    s.kind = fourcc(b, body).unwrap_or(*b"????");
                    s.handler = fourcc(b, body + 4).unwrap_or(*b"????");
                    s.scale = u32le(b, body + 20).unwrap_or(0);
                    s.rate = u32le(b, body + 24).unwrap_or(0);
                }
            } else if &id == b"strf" {
                if let Some(s) = current.and_then(|i| streams.get_mut(i)) {
                    if &s.kind == b"vids" && len >= 40 {
                        s.width = u32le(b, body + 4).unwrap_or(0);
                        s.height = (u32le(b, body + 8).unwrap_or(0) as i32).unsigned_abs();
                        s.compression = fourcc(b, body + 16).unwrap_or(*b"????");
                        let header_size = u32le(b, body).unwrap_or(0) as usize;
                        s.dib24 = header_size >= 40 && header_size <= len
                            && (u32le(b, body + 4).unwrap_or(0) as i32) > 0
                            && (u32le(b, body + 8).unwrap_or(0) as i32) > 0
                            && u16le(b, body + 12) == Some(1)
                            && u16le(b, body + 14) == Some(24)
                            && s.compression == [0; 4]
                            && (eq_ci(&s.handler, b"DIB ") || s.handler == [0; 4]);
                    } else if &s.kind == b"auds" && len >= 16 {
                        s.format_tag = u16le(b, body).unwrap_or(0);
                        s.channels = u16le(b, body + 2).unwrap_or(0);
                        s.sample_rate = u32le(b, body + 4).unwrap_or(0);
                        s.bits = u16le(b, body + 14).unwrap_or(0);
                    }
                }
            }
            at = body + len + (len & 1);
        }
        Ok(())
    }

    if let Err(why) = walk(
        b,
        12,
        riff_end,
        0,
        &mut streams,
        &mut stream_count,
        &mut avih_us_per_frame,
        &mut movi,
        None,
    ) {
        info.refusal = why;
        return info;
    }
    let video_at = (0..stream_count).find(|&i| &streams[i].kind == b"vids");
    let audio_at = (0..stream_count).find(|&i| &streams[i].kind == b"auds");
    let Some(video_at) = video_at else {
        info.refusal = "the AVI has no video stream";
        return info;
    };
    let vs = &streams[video_at];
    info.width = vs.width;
    info.height = vs.height;
    info.codec = if vs.compression != *b"????" && vs.compression != [0; 4] {
        vs.compression
    } else {
        vs.handler
    };
    if vs.rate > 0 && vs.scale > 0 {
        info.fps_num = vs.rate;
        info.fps_den = vs.scale;
    } else if avih_us_per_frame > 0 {
        info.fps_num = 1_000_000;
        info.fps_den = avih_us_per_frame;
    }
    // Reduce the frame rate so display and frame_at stay exact.
    let g = gcd(info.fps_num, info.fps_den);
    if g > 1 {
        info.fps_num /= g;
        info.fps_den /= g;
    }
    if let Some(ai) = audio_at {
        let a = &streams[ai];
        info.audio_rate = a.sample_rate;
        info.audio_channels = a.channels;
        info.audio_codec = match a.format_tag {
            1 => *b"PCM ",
            0x55 => *b"MP3 ",
            0x2000 => *b"AC3 ",
            0xff => *b"AAC ",
            _ => *b"????",
        };
        info.audio_kind = if a.format_tag == 1 && a.bits == 16 && matches!(a.channels, 1 | 2) {
            1
        } else {
            2
        };
    }
    let Some((movi_start, movi_end)) = movi else {
        info.refusal = "the AVI has no movi list of frames";
        return info;
    };
    // Index the frames and sound chunks in file order.
    fn index_movi(
        b: &[u8],
        mut at: usize,
        end: usize,
        video_at: usize,
        audio_at: Option<usize>,
        info: &mut Info,
        index: &mut Index,
        depth: usize,
    ) -> Result<(), &'static str> {
        if depth > 8 {
            return Err("AVI frame-list nesting exceeds eight levels");
        }
        while at + 8 <= end {
            let id = fourcc(b, at).ok_or("damaged AVI frame chunk")?;
            let len = u32le(b, at + 4).ok_or("damaged AVI frame chunk")? as usize;
            let body = at + 8;
            if body + len > end || body + len > b.len() {
                return Err("an AVI frame claims bytes past the file");
            }
            if &id == b"LIST" && len >= 4 && fourcc(b, body) == Some(*b"rec ") {
                index_movi(b, body + 4, body + len, video_at, audio_at, info, index, depth + 1)?;
            } else if id[0].is_ascii_digit() && id[1].is_ascii_digit() {
                let stream = ((id[0] - b'0') * 10 + (id[1] - b'0')) as usize;
                if stream == video_at && (&id[2..] == b"dc" || &id[2..] == b"db") && len > 0 {
                    if info.frame_count >= MAX_FRAMES {
                        return Err("more than 3600 frames; Flow indexes 3600 yet");
                    }
                    index.frames[info.frame_count] = Span {
                        offset: body as u32,
                        len: len as u32,
                    };
                    info.frame_count += 1;
                } else if Some(stream) == audio_at && &id[2..] == b"wb" && len > 0 {
                    if info.audio_chunks >= MAX_AUDIO_CHUNKS {
                        return Err("more than 4096 audio chunks; Flow indexes 4096 yet");
                    }
                    index.audio[info.audio_chunks] = Span {
                        offset: body as u32,
                        len: len as u32,
                    };
                    info.audio_chunks += 1;
                    info.audio_bytes += len as u64;
                }
            }
            at = body + len + (len & 1);
        }
        Ok(())
    }
    if let Err(why) = index_movi(b, movi_start, movi_end, video_at, audio_at, &mut info, index, 0) {
        info.refusal = why;
        return info;
    }
    if info.audio_kind == 1 {
        // Whole PCM frames only; a trailing partial frame is dropped
        // from the count the player sounds, never played as noise.
        let frame_bytes = (info.audio_channels.max(1) * 2) as u64;
        info.audio_bytes -= info.audio_bytes % frame_bytes;
        if info.audio_bytes == 0 || info.audio_rate == 0 {
            info.audio_kind = 2;
        }
    }
    if vs.dib24 {
        info.codec = *b"DIB ";
        if u32le(b, 4).is_none_or(|n| n as usize + 8 != b.len()) {
            info.refusal = "DIB AVI RIFF size does not match the file";
            return info;
        }
        if check_picture(&mut info) {
            let size = dib24_size(info.width, info.height);
            if size.is_some() && index.frames[..info.frame_count].iter().all(|f| Some(f.len as usize) == size) {
                info.playable = true;
            } else {
                info.refusal = "an AVI DIB frame does not match its 24-bit picture size";
            }
        }
        finish_duration(&mut info);
        return info;
    }
    if !eq_ci(&info.codec, b"MJPG") && !eq_ci(&info.codec, b"JPEG") {
        info.refusal = "AVI codec not supported; Flow plays MJPG or bottom-up 24-bit DIB AVI";
        finish_duration(&mut info);
        return info;
    }
    if !check_picture(&mut info) {
        finish_duration(&mut info);
        return info;
    }
    // The first frame must really be a JPEG; the decoder checks the
    // rest as they show, and a damaged later frame pauses with the
    // refusal named rather than drawing garbage.
    let first = index.frames[0];
    if b.get(first.offset as usize..first.offset as usize + 2) != Some(&[0xff, 0xd8][..]) {
        info.refusal = "the first AVI frame is not a JPEG picture";
        return info;
    }
    finish_duration(&mut info);
    info.playable = true;
    info
}

fn dib24_size(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 || width > MAX_WIDTH || height > MAX_HEIGHT {
        return None;
    }
    Some(((width as usize * 3 + 3) & !3) * height as usize)
}

/// Convert one validated 24-bit BI_RGB bottom-up padded DIB to the
/// player's top-down packed RGB buffer; never reads or writes outside.
pub fn decode_dib24(body: &[u8], pixels: &mut [u8], width: u32, height: u32)
    -> Result<(usize, usize, usize, usize), &'static str>
{
    if dib24_size(width, height) != Some(body.len()) {
        return Err("DIB frame geometry or size refused");
    }
    let (w, h) = (width as usize, height as usize);
    if pixels.len() < w * h * 3 {
        return Err("DIB output buffer too small");
    }
    let row = (w * 3 + 3) & !3;
    for y in 0..h {
        let source = &body[(h - 1 - y) * row..(h - 1 - y) * row + w * 3];
        let target = &mut pixels[y * w * 3..(y + 1) * w * 3];
        for (bgr, rgb) in source.chunks_exact(3).zip(target.chunks_exact_mut(3)) {
            rgb.copy_from_slice(&[bgr[2], bgr[1], bgr[0]]);
        }
    }
    Ok((w, h, w, h))
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

// ---- MP4 ------------------------------------------------------------------
// ISO-BMFF boxes.  Only the boxes the sample tables need are read;
// everything else is skipped by its checked size.  A track's samples
// are located the way the format says: stsc says how many samples
// each chunk holds, stco/co64 where chunks start, stsz how large
// each sample is.  No sample is indexed until its whole range is
// inside the file.

#[derive(Clone, Copy)]
struct Mp4Track {
    handler: [u8; 4],
    codec: [u8; 4],
    width: u32,
    height: u32,
    timescale: u32,
    duration: u64,
    channels: u16,
    sample_bits: u16,
    sample_rate: u32,
    // Sample-table box body ranges, resolved after the walk.
    stts: (usize, usize),
    stsc: (usize, usize),
    stsz: (usize, usize),
    stco: (usize, usize),
    co64: bool,
    avcc: (usize, usize),
    esds: (usize, usize),
    elst: (usize, usize),
    has_ctts: bool,
    sample_descriptions: u32,
}

const NO_TRACK: Mp4Track = Mp4Track {
    handler: *b"????",
    codec: *b"????",
    width: 0,
    height: 0,
    timescale: 0,
    duration: 0,
    channels: 0,
    sample_bits: 0,
    sample_rate: 0,
    stts: (0, 0),
    stsc: (0, 0),
    stsz: (0, 0),
    stco: (0, 0),
    co64: false,
    avcc: (0, 0),
    esds: (0, 0),
    elst: (0, 0),
    has_ctts: false,
    sample_descriptions: 0,
};

/// One box header at `at`: (type, body start, body end).  Size 1 is
/// the 64-bit largesize, size 0 runs to the end of the parent.
fn mp4_box(b: &[u8], at: usize, end: usize) -> Option<([u8; 4], usize, usize)> {
    if at + 8 > end {
        return None;
    }
    let size32 = u32be(b, at)? as usize;
    let kind = fourcc(b, at + 4)?;
    let (header, size) = if size32 == 1 {
        (16, u64be(b, at + 8)? as usize)
    } else if size32 == 0 {
        (8, end - at)
    } else {
        (8, size32)
    };
    let box_end = at.checked_add(size)?;
    if size < header || box_end > end || box_end > b.len() {
        return None;
    }
    Some((kind, at + header, box_end))
}

/// Bounded expandable descriptor length (at most four seven-bit groups).
fn descriptor(bytes: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, mut tail) = bytes.split_first()?;
    let mut len = 0usize;
    for _ in 0..4 {
        let (&next, rest) = tail.split_first()?;
        tail = rest;
        len = len * 128 + usize::from(next & 127);
        if next & 128 == 0 {
            return Some((tag, tail.get(..len)?, tail.get(len..)?));
        }
    }
    None
}

fn aac_config(b: &[u8], t: &Mp4Track) -> Option<Span> {
    if t.esds.0 == 0 || t.esds.1 - t.esds.0 > 256 {
        return None;
    }
    let body = b.get(t.esds.0..t.esds.1)?;
    if body.get(..4)? != [0; 4] { return None; }
    let (3, es, _) = descriptor(body.get(4..)?)? else { return None; };
    // ES_ID and flags. Reject dependency, URL and OCR fields in the preview.
    if *es.get(2)? & 0xe0 != 0 { return None; }
    let (4, dc, _) = descriptor(es.get(3..)?)? else { return None; };
    if dc.get(..2)? != [0x40, 0x15] { return None; }
    let (5, config, _) = descriptor(dc.get(13..)?)? else { return None; };
    if !(2..=16).contains(&config.len()) { return None; }
    Some(Span { offset: (config.as_ptr() as usize - b.as_ptr() as usize) as u32,
        len: config.len() as u32 })
}

/// No delay edits or speed changes. One non-negative media start and rate 1.0.
/// Returns (segment duration in movie ticks, start in media ticks).
fn simple_edit(b: &[u8], t: &Mp4Track) -> Option<(u64, u64)> {
    let bytes = b.get(t.elst.0..t.elst.1)?;
    if bytes.get(1..4)? != [0; 3] || u32be(bytes, 4)? != 1 { return None; }
    let (duration, start, rate) = match (bytes[0], bytes.len()) {
        (0, 20) => (u32be(bytes, 8)? as u64,
            u64::try_from(u32be(bytes, 12)? as i32).ok()?, u32be(bytes, 16)?),
        (1, 28) => (u64be(bytes, 8)?,
            u64::try_from(u64be(bytes, 16)? as i64).ok()?, u32be(bytes, 24)?),
        _ => return None,
    };
    (duration > 0 && rate == 0x10000).then_some((duration, start))
}

fn inspect_aac(b: &[u8], t: &Mp4Track, movie_rate: u32, samples: usize) -> Option<AacTrack> {
    let config = aac_config(b, t)?;
    if samples == 0 || t.timescale != t.sample_rate || t.has_ctts || t.sample_descriptions != 1
        || !matches!(t.sample_rate, 44100 | 48000)
    { return None; }
    let time = b.get(t.stts.0..t.stts.1)?;
    let duration = match (u32be(time, 4)?, time.len()) {
        (1, 16) if u32be(time, 8)? as usize == samples && u32be(time, 12)? == 1024 =>
            samples * 1024,
        (2, 24) if samples >= 2 && u32be(time, 8)? as usize == samples - 1
            && u32be(time, 12)? == 1024 && u32be(time, 16)? == 1 => {
            let last = u32be(time, 20)? as usize;
            if !(1..1024).contains(&last) { return None; }
            (samples - 1) * 1024 + last
        }
        _ => return None,
    };
    if t.duration != duration as u64 { return None; }
    let (skip, frames) = if t.elst.0 == 0 {
        (0, duration)
    } else {
        let (movie_len, start) = simple_edit(b, t)?;
        if movie_rate == 0 || start > 4096 { return None; }
        let frames = movie_len.checked_mul(u64::from(t.sample_rate))? / u64::from(movie_rate);
        let available = duration.checked_sub(start as usize)?;
        // Movie timescale may round the duration by one movie tick.
        if frames > (available as u64) + u64::from(t.sample_rate).div_ceil(u64::from(movie_rate)) {
            return None;
        }
        (start as usize, (frames as usize).min(available))
    };
    (frames > 0).then_some(AacTrack { config, samples, rate: t.sample_rate, skip, frames })
}

fn parse_mp4(b: &[u8], index: &mut Index) -> Info {
    let mut info = Info::blank(2);
    let mut tracks = [NO_TRACK; 4];
    let mut track_count = 0usize;
    let mut saw_moov = false;
    let mut movie_rate = 0;

    fn walk(
        b: &[u8],
        mut at: usize,
        end: usize,
        depth: u8,
        tracks: &mut [Mp4Track; 4],
        track_count: &mut usize,
        current: Option<usize>,
        saw_moov: &mut bool,
        movie_rate: &mut u32,
    ) -> Result<(), &'static str> {
        if depth > 8 { return Err("MP4 boxes nested too deep"); }
        while at < end {
            let Some((kind, body, box_end)) = mp4_box(b, at, end) else {
                return Err("a damaged MP4 box");
            };
            match &kind {
                b"moov" => {
                    *saw_moov = true;
                    walk(b, body, box_end, depth + 1, tracks, track_count, None, saw_moov, movie_rate)?;
                }
                b"trak" => {
                    let cur = if *track_count < tracks.len() {
                        *track_count += 1;
                        Some(*track_count - 1)
                    } else {
                        None
                    };
                    walk(b, body, box_end, depth + 1, tracks, track_count, cur, saw_moov, movie_rate)?;
                }
                b"mdia" | b"minf" | b"stbl" | b"edts" | b"dinf" => {
                    walk(b, body, box_end, depth + 1, tracks, track_count, current, saw_moov, movie_rate)?;
                }
                b"mvhd" => {
                    let movie = &b[body..box_end];
                    *movie_rate = match movie.first() {
                        Some(0) => u32be(movie, 12).unwrap_or(0),
                        Some(1) => u32be(movie, 20).unwrap_or(0),
                        _ => 0,
                    };
                }
                b"mdhd" => {
                    if let Some(t) = current.and_then(|i| tracks.get_mut(i)) {
                        let version = b.get(body).copied().unwrap_or(0);
                        if version == 1 {
                            t.timescale = u32be(b, body + 20).unwrap_or(0);
                            t.duration = u64be(b, body + 24).unwrap_or(0);
                        } else {
                            t.timescale = u32be(b, body + 12).unwrap_or(0);
                            t.duration = u32be(b, body + 16).unwrap_or(0) as u64;
                        }
                    }
                }
                b"hdlr" => {
                    if let Some(t) = current.and_then(|i| tracks.get_mut(i)) {
                        t.handler = fourcc(b, body + 8).unwrap_or(*b"????");
                    }
                }
                b"stsd" => {
                    // version/flags + entry count, then sample entries.
                    if let Some(t) = current.and_then(|i| tracks.get_mut(i)) {
                        t.sample_descriptions = u32be(&b[..box_end], body + 4).unwrap_or(0);
                        if t.sample_descriptions >= 1 {
                            if let Some((entry_kind, entry_body, entry_end)) =
                                mp4_box(b, body + 8, box_end)
                            {
                                t.codec = entry_kind;
                                if &t.handler == b"vide" {
                                    // VisualSampleEntry: width/height
                                    // at entry start +32/+34.
                                    let entry_at = body + 8;
                                    t.width = u16be(b, entry_at + 32).unwrap_or(0) as u32;
                                    t.height = u16be(b, entry_at + 34).unwrap_or(0) as u32;
                                    // Child boxes (avcC and friends)
                                    // follow the 86-byte entry header.
                                    let mut child = entry_at + 86;
                                    while child < entry_end {
                                        let Some((ck, cb, ce)) =
                                            mp4_box(b, child, entry_end)
                                        else {
                                            break;
                                        };
                                        if &ck == b"avcC" {
                                            t.avcc = (cb, ce);
                                        }
                                        child = ce;
                                    }
                                    let _ = entry_body;
                                } else if &t.handler == b"soun" {
                                    // AudioSampleEntry v0: channels at
                                    // +24, sample size +26, rate (16.16)
                                    // at +32, from the entry start.
                                    let entry_at = body + 8;
                                    let entry = &b[entry_at..entry_end];
                                    if &entry_kind != b"mp4a" || u16be(entry, 16) == Some(0) {
                                        t.channels = u16be(entry, 24).unwrap_or(0);
                                        t.sample_bits = u16be(entry, 26).unwrap_or(0);
                                        t.sample_rate = u32be(entry, 32).unwrap_or(0) >> 16;
                                        if &entry_kind == b"mp4a" {
                                            let mut child = entry_at + 36;
                                            while child < entry_end {
                                                let Some((ck, cb, ce)) = mp4_box(b, child, entry_end)
                                                else { break; };
                                                if &ck == b"esds" { t.esds = (cb, ce); }
                                                child = ce;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                b"ctts" | b"elst" => {
                    if let Some(t) = current.and_then(|i| tracks.get_mut(i)) {
                        if &kind == b"ctts" { t.has_ctts = true; }
                        else { t.elst = (body, box_end); }
                    }
                }
                b"stts" | b"stsc" | b"stsz" | b"stco" | b"co64" => {
                    if let Some(t) = current.and_then(|i| tracks.get_mut(i)) {
                        match &kind {
                            b"stts" => t.stts = (body, box_end),
                            b"stsc" => t.stsc = (body, box_end),
                            b"stsz" => t.stsz = (body, box_end),
                            _ => {
                                t.stco = (body, box_end);
                                t.co64 = &kind == b"co64";
                            }
                        }
                    }
                }
                _ => {}
            }
            at = box_end;
        }
        Ok(())
    }

    if let Err(why) = walk(b, 0, b.len(), 0, &mut tracks, &mut track_count, None, &mut saw_moov, &mut movie_rate) {
        info.refusal = why;
        return info;
    }
    if !saw_moov {
        info.refusal = "the MP4 has no moov index box";
        return info;
    }
    let video_at = (0..track_count).find(|&i| &tracks[i].handler == b"vide");
    let audio_at = (0..track_count).find(|&i| &tracks[i].handler == b"soun");
    let Some(video_at) = video_at else {
        info.refusal = "the MP4 has no video track";
        return info;
    };
    let vt = tracks[video_at];
    info.codec = vt.codec;
    info.width = vt.width;
    info.height = vt.height;
    // Frame rate from the first stts entry: timescale / delta.
    if vt.timescale > 0 && vt.stts.1 >= vt.stts.0 + 16 {
        let delta = u32be(b, vt.stts.0 + 12).unwrap_or(0);
        if delta > 0 {
            info.fps_num = vt.timescale;
            info.fps_den = delta;
            let g = gcd(info.fps_num, info.fps_den);
            if g > 1 {
                info.fps_num /= g;
                info.fps_den /= g;
            }
        }
    }
    if let Some(ai) = audio_at {
        let a = tracks[ai];
        info.audio_codec = a.codec;
        info.audio_rate = a.sample_rate;
        info.audio_channels = a.channels;
        info.audio_big_endian = &a.codec == b"twos";
        info.audio_kind = if (&a.codec == b"sowt" || &a.codec == b"twos")
            && a.sample_bits == 16
            && matches!(a.channels, 1 | 2)
            && a.sample_rate > 0
        {
            1
        } else {
            2
        };
    }

    // Index one track's samples into `out`, returning the count.
    fn index_track(
        b: &[u8],
        t: &Mp4Track,
        out: &mut [Span],
    ) -> Result<usize, &'static str> {
        let (stsz_at, stsz_end) = t.stsz;
        let (stsc_at, stsc_end) = t.stsc;
        let (stco_at, stco_end) = t.stco;
        if stsz_at == 0 || stsc_at == 0 || stco_at == 0 {
            return Err("an MP4 track is missing its sample tables");
        }
        let fixed_size = u32be(b, stsz_at + 4).ok_or("damaged MP4 stsz")?;
        let sample_count = u32be(b, stsz_at + 8).ok_or("damaged MP4 stsz")? as usize;
        if sample_count > out.len() {
            return Err("more samples than Flow indexes yet");
        }
        if fixed_size == 0 && stsz_at + 12 + sample_count * 4 > stsz_end {
            return Err("the MP4 sample-size table is truncated");
        }
        let stsc_count = u32be(b, stsc_at + 4).ok_or("damaged MP4 stsc")? as usize;
        if stsc_count == 0 || stsc_at + 8 + stsc_count * 12 > stsc_end {
            return Err("the MP4 sample-to-chunk table is truncated");
        }
        let chunk_count = u32be(b, stco_at + 4).ok_or("damaged MP4 stco")? as usize;
        let entry_bytes = if t.co64 { 8 } else { 4 };
        if chunk_count == 0 || stco_at + 8 + chunk_count * entry_bytes > stco_end {
            return Err("the MP4 chunk-offset table is truncated");
        }
        let sample_size = |i: usize| -> usize {
            if fixed_size > 0 {
                fixed_size as usize
            } else {
                u32be(b, stsz_at + 12 + i * 4).unwrap_or(0) as usize
            }
        };
        // stsc is sorted by first_chunk. Validate it once and walk in
        // linear time even for a malformed file with many chunk records.
        let mut last = 0;
        for e in 0..stsc_count {
            let at = stsc_at + 8 + e * 12;
            let first = u32be(b, at).unwrap_or(0) as usize;
            if first <= last || first > chunk_count || (e == 0 && first != 1)
                || u32be(b, at + 4) == Some(0) || u32be(b, at + 8) != Some(1)
            { return Err("invalid or multiple MP4 sample descriptions"); }
            last = first;
        }
        let mut sample = 0usize;
        let mut entry = 0;
        for chunk in 0..chunk_count {
            if entry + 1 < stsc_count
                && u32be(b, stsc_at + 8 + (entry + 1) * 12) == Some(chunk as u32 + 1)
            { entry += 1; }
            let per_chunk = u32be(b, stsc_at + 12 + entry * 12).unwrap_or(0) as usize;
            let mut offset = if t.co64 {
                u64be(b, stco_at + 8 + chunk * 8).ok_or("damaged MP4 co64")? as usize
            } else {
                u32be(b, stco_at + 8 + chunk * 4).ok_or("damaged MP4 stco")? as usize
            };
            for _ in 0..per_chunk {
                if sample >= sample_count {
                    break;
                }
                let len = sample_size(sample);
                if len == 0 || offset.checked_add(len).is_none_or(|end| end > b.len()) {
                    return Err("an MP4 sample claims bytes past the file");
                }
                out[sample] = Span {
                    offset: offset as u32,
                    len: len as u32,
                };
                offset += len;
                sample += 1;
            }
            if sample >= sample_count {
                break;
            }
        }
        if sample != sample_count {
            return Err("the MP4 sample tables disagree about the sample count");
        }
        Ok(sample_count)
    }

    match index_track(b, &vt, &mut index.frames) {
        Ok(n) => info.frame_count = n,
        Err(why) => {
            info.refusal = why;
            return info;
        }
    }
    if let Some(ai) = audio_at {
        if info.audio_kind == 1 {
            match index_track(b, &tracks[ai], &mut index.audio) {
                Ok(n) => {
                    info.audio_chunks = n;
                    info.audio_bytes =
                        index.audio[..n].iter().map(|s| s.len as u64).sum();
                    let frame_bytes = (info.audio_channels.max(1) * 2) as u64;
                    info.audio_bytes -= info.audio_bytes % frame_bytes;
                    if info.audio_bytes == 0 {
                        info.audio_kind = 2;
                    }
                }
                Err(_) => {
                    // A broken audio table silences the sound, not
                    // the picture; the player says the audio is not
                    // playable rather than refusing the whole file.
                    info.audio_kind = 2;
                    info.audio_chunks = 0;
                    info.audio_bytes = 0;
                }
            }
        }
    }
    if &vt.codec == b"avc1" {
        if let Some(ai) = audio_at.filter(|&i| &tracks[i].codec == b"mp4a") {
            let a = &tracks[ai];
            if let Ok(n) = index_track(b, a, &mut index.audio) {
                index.aac = inspect_aac(b, a, movie_rate, n);
            }
        }
    }
    finish_duration(&mut info);
    if info.duration_ms == 0 && vt.timescale > 0 && vt.duration > 0 {
        info.duration_ms = vt.duration.saturating_mul(1000) / vt.timescale as u64;
    }

    if &vt.codec == b"avc1" {
        if let Err(why) = inspect_h264(b, &vt, &mut info, index) {
            info.refusal = why;
            return info;
        }
        let identity_edit = vt.elst.0 == 0 || (movie_rate != 0 && simple_edit(b, &vt)
            .is_some_and(|(duration, start)| {
                start == 0 && ((duration as u128) * (vt.timescale as u128))
                    .abs_diff((vt.duration as u128) * (movie_rate as u128))
                    <= vt.timescale as u128
            }));
        index.avc_simple_timing = vt.sample_descriptions == 1 && !vt.has_ctts && identity_edit
            && vt.stts.1 >= vt.stts.0 + 16
            && u32be(b, vt.stts.0 + 4) == Some(1)
            && u32be(b, vt.stts.0 + 8) == Some(info.frame_count as u32)
            && info.fps_num != 0;
        info.refusal = "H.264 is not played by the built-in player";
        return info;
    }
    if &vt.codec != b"jpeg" && &vt.codec != b"mjpa" && &vt.codec != b"mjpb" {
        info.refusal = "MP4 video codec is not Motion JPEG; Flow plays jpeg MP4 yet";
        return info;
    }
    if !check_picture(&mut info) {
        return info;
    }
    let first = index.frames[0];
    if b.get(first.offset as usize..first.offset as usize + 2) != Some(&[0xff, 0xd8][..]) {
        info.refusal = "the first MP4 sample is not a JPEG picture";
        return info;
    }
    info.playable = true;
    info
}

// ---- H.264 inspection -----------------------------------------------------
// avcC + SPS + NAL counting only.  This is the foundation a decoder
// would stand on -- parameter sets located and parsed, sample NAL
// framing validated -- and it is reported as exactly that.

struct Bits<'a> {
    bytes: &'a [u8],
    at: usize, // bit position
}

impl Bits<'_> {
    fn bit(&mut self) -> Option<u32> {
        let byte = *self.bytes.get(self.at / 8)?;
        let v = (byte >> (7 - self.at % 8)) & 1;
        self.at += 1;
        Some(v as u32)
    }
    fn bits(&mut self, n: usize) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            v = v << 1 | self.bit()?;
        }
        Some(v)
    }
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0usize;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        let rest = if zeros == 0 { 0 } else { self.bits(zeros)? };
        Some((1u32 << zeros) - 1 + rest)
    }
    fn se(&mut self) -> Option<i32> {
        let v = self.ue()?;
        Some(if v % 2 == 0 { -((v / 2) as i32) } else { (v / 2 + 1) as i32 })
    }
}

/// De-emulate an RBSP (drop the 03 after 00 00) into a bounded
/// buffer, returning its length.
fn rbsp(nal: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut n = 0usize;
    let mut zeros = 0usize;
    for &byte in nal {
        if zeros >= 2 && byte == 0x03 {
            zeros = 0;
            continue;
        }
        if n >= out.len() {
            return None;
        }
        out[n] = byte;
        n += 1;
        zeros = if byte == 0 { zeros + 1 } else { 0 };
    }
    Some(n)
}

fn inspect_h264(b: &[u8], t: &Mp4Track, info: &mut Info, index: &mut Index) -> Result<(), &'static str> {
    const CONFIG: &str = "invalid MP4 AVC configuration";
    const SAMPLE: &str = "invalid length-prefixed H.264 sample";
    let (at, end) = t.avcc;
    let config = b.get(at..end).ok_or(CONFIG)?;
    if config.len() < 7 || config[0] != 1 || config.len() > 4096 { return Err(CONFIG); }
    let length_size = (config[4] & 3) as usize + 1;
    let sps_count = (config[5] & 0x1f) as usize;
    if length_size == 3 || sps_count == 0 { return Err(CONFIG); }
    info.h264_profile = config[1];
    info.h264_level = config[3];
    let mut p = 6;
    for i in 0..sps_count {
        let len = u16be(config, p).ok_or(CONFIG)? as usize;
        p += 2;
        let sps = config.get(p..p + len).ok_or(CONFIG)?;
        if sps.first().is_none_or(|x| x & 0x9f != 7) { return Err(CONFIG); }
        if i == 0 { parse_sps(sps, info); }
        p += len;
    }
    let pps_count = *config.get(p).ok_or(CONFIG)?;
    p += 1;
    if pps_count == 0 || info.h264_width == 0 || info.h264_height == 0 { return Err(CONFIG); }
    for _ in 0..pps_count {
        let len = u16be(config, p).ok_or(CONFIG)? as usize;
        p += 2;
        let pps = config.get(p..p + len).ok_or(CONFIG)?;
        if pps.first().is_none_or(|x| x & 0x9f != 8) { return Err(CONFIG); }
        p += len;
    }
    let mut nals = 0u32;
    let mut idr = 0u32;
    for frame in &index.frames[..info.frame_count] {
        let mut at = frame.offset as usize;
        let sample_end = at + frame.len as usize;
        while at < sample_end {
            let prefix = b.get(at..at + length_size).filter(|_| at + length_size <= sample_end).ok_or(SAMPLE)?;
            let len = prefix.iter().fold(0usize, |n, &byte| (n << 8) | byte as usize);
            at += length_size;
            if len == 0 || len > sample_end - at || b[at] & 0x80 != 0 { return Err(SAMPLE); }
            nals += 1;
            idr += u32::from(b[at] & 0x1f == 5);
            at += len;
        }
    }
    info.h264_nals = nals;
    info.h264_idr = idr;
    index.avc_config = Span { offset: at as u32, len: config.len() as u32 };
    Ok(())
}

/// Parse the SPS fields that name the picture: profile, level,
/// chroma, frame size in macroblocks and cropping.  Anything the
/// parser cannot follow leaves the avcC/stsd facts standing.
fn parse_sps(nal: &[u8], info: &mut Info) {
    if nal.len() < 4 || nal[0] & 0x1f != 7 {
        return;
    }
    let mut buf = [0u8; 256];
    let Some(n) = rbsp(&nal[1..], &mut buf) else { return };
    let mut r = Bits { bytes: &buf[..n], at: 0 };
    let Some(profile) = r.bits(8) else { return };
    let _constraint = r.bits(8);
    let Some(level) = r.bits(8) else { return };
    info.h264_profile = profile as u8;
    info.h264_level = level as u8;
    if r.ue().is_none() {
        return; // seq_parameter_set_id
    }
    let mut chroma = 1u32;
    if matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135) {
        let Some(c) = r.ue() else { return };
        chroma = c;
        if chroma == 3 && r.bit().is_none() {
            return; // separate_colour_plane_flag
        }
        if r.ue().is_none() || r.ue().is_none() {
            return; // bit_depth_luma/chroma minus8
        }
        if r.bit().is_none() {
            return; // qpprime_y_zero_transform_bypass
        }
        let Some(scaling) = r.bit() else { return };
        if scaling == 1 {
            // Scaling lists: walk them honestly or give up on size.
            let lists = if chroma != 3 { 8 } else { 12 };
            for i in 0..lists {
                let Some(present) = r.bit() else { return };
                if present == 1 {
                    let size = if i < 6 { 16 } else { 64 };
                    let mut last = 8i32;
                    let mut next = 8i32;
                    for _ in 0..size {
                        if next != 0 {
                            let Some(delta) = r.se() else { return };
                            next = (last + delta + 256) % 256;
                        }
                        last = if next == 0 { last } else { next };
                    }
                }
            }
        }
    }
    if r.ue().is_none() {
        return; // log2_max_frame_num_minus4
    }
    let Some(poc_type) = r.ue() else { return };
    match poc_type {
        0 => {
            if r.ue().is_none() {
                return;
            }
        }
        1 => {
            if r.bit().is_none() || r.se().is_none() || r.se().is_none() {
                return;
            }
            let Some(cycle) = r.ue() else { return };
            for _ in 0..cycle.min(255) {
                if r.se().is_none() {
                    return;
                }
            }
        }
        _ => {}
    }
    if r.ue().is_none() || r.bit().is_none() {
        return; // max_num_ref_frames, gaps flag
    }
    let (Some(w_mbs), Some(h_map)) = (r.ue(), r.ue()) else { return };
    if w_mbs >= 256 || h_map >= 256 { return; }
    let Some(frame_mbs_only) = r.bit() else { return };
    if frame_mbs_only == 0 && r.bit().is_none() {
        return; // mb_adaptive_frame_field_flag
    }
    if r.bit().is_none() {
        return; // direct_8x8_inference_flag
    }
    let (mut crop_x, mut crop_y) = (0u32, 0u32);
    if let Some(cropping) = r.bit() {
        if cropping == 1 {
            let (Some(l), Some(rr), Some(tp), Some(bt)) = (r.ue(), r.ue(), r.ue(), r.ue())
            else {
                return;
            };
            // 4:2:0 (the common case): crop units are 2 wide and
            // 2*(2-frame_mbs_only) tall.  Other chroma formats use
            // their own units; only 4:2:0 and monochrome are sized
            // here, the rest keep the macroblock size.
            if l > 4096 || rr > 4096 || tp > 4096 || bt > 4096 { return; }
            if chroma == 1 {
                crop_x = (l + rr) * 2;
                crop_y = (tp + bt) * 2 * (2 - frame_mbs_only);
            } else if chroma == 0 {
                crop_x = l + rr;
                crop_y = (tp + bt) * (2 - frame_mbs_only);
            }
        }
    }
    info.h264_width = ((w_mbs + 1) * 16).saturating_sub(crop_x);
    info.h264_height =
        ((2 - frame_mbs_only) * (h_map + 1) * 16).saturating_sub(crop_y);
}
