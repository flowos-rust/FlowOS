//! The pure halves of Photos, Music and Calendar: a strict
//! uncompressed-BMP reader, Gregorian calendar arithmetic, and the
//! bounded local-events file.  No drivers, no desktop types and no
//! allocation live here, so the whole file is also compiled by the
//! host tests and fed damaged input there before QEMU ever sees it.
//!
//! Honest scope.  This file's picture reader is uncompressed BMP
//! -- 24-bit or 32-bit BI_RGB with a BITMAPINFOHEADER or later,
//! bottom-up or top-down -- checked byte for byte.  Photos also
//! opens PNG and baseline JPEG off the disk, through the one
//! original checked decoder pair in browser.rs (never a second
//! copy); there is no GIF, WebP, palette BMP, RLE or colour
//! profile, and nothing pretends otherwise.  The calendar is
//! the proleptic Gregorian calendar the CMOS RTC already reports;
//! there is no timezone database, no holidays and no account sync.
//! Events are one small text file on FLOWDATA (FLOWCAL.TXT), one
//! event per day, and a damaged file is refused whole rather than
//! repaired by guessing.

/// One picture file, whole -- BMP here, and the same fixed buffer
/// holds a PNG or JPEG for Photos.  4 MiB is deliberate: Flow's own
/// whole-screen screenshot (1280x800, about 3 MiB) must open in
/// Photos, which the old 256 KiB bound refused.  No streaming, and
/// a refusal that names the limit instead of a truncation.
pub const MAX_BMP: usize = 4 * 1024 * 1024;
/// Either BMP dimension.  The file bound is the tighter rule in
/// practice; this one keeps a tall thin lie out of the scaler.
pub const MAX_DIMENSION: u32 = 2048;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Bmp {
    pub width: u32,
    pub height: u32,
    pub top_down: bool,
    pub bits: u16,
    /// Where the pixels start in the file.
    pub offset: usize,
    /// One stored row, padding included.
    pub row: usize,
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Check a whole BMP before one pixel is read.  Every length in the
/// file is checked against the bytes actually read, with checked
/// arithmetic, so a hostile header can only ever earn a named
/// refusal -- never a panic, a wrap, or a read past the buffer.
pub fn parse_bmp(b: &[u8]) -> Result<Bmp, &'static str> {
    if b.len() > MAX_BMP {
        return Err("BMP over 4 MiB; no streaming yet");
    }
    if b.len() < 54 || &b[..2] != b"BM" {
        return Err("not a BMP file (no BM header)");
    }
    // The declared file size may be zero (some writers leave it),
    // but it may never claim bytes the disk did not give us.
    let declared = u32_at(b, 2) as usize;
    if declared != 0 && (declared < 54 || declared > b.len()) {
        return Err("BMP header claims bytes past the file");
    }
    let offset = u32_at(b, 10) as usize;
    let dib = u32_at(b, 14) as usize;
    if dib < 40 {
        return Err("old BMP header (before BITMAPINFOHEADER) is not supported");
    }
    let header_end = 14usize
        .checked_add(dib)
        .ok_or("BMP header length overflows")?;
    if header_end > b.len() || offset < header_end || offset >= b.len() {
        return Err("BMP pixel offset is outside the file");
    }
    let width_raw = u32_at(b, 18) as i32;
    let height_raw = u32_at(b, 22) as i32;
    if width_raw <= 0 {
        return Err("BMP width is not positive");
    }
    // i32::MIN has no positive twin; checked_abs says so instead of
    // wrapping it into a plausible height.
    let height_abs = height_raw
        .checked_abs()
        .filter(|&h| h > 0)
        .ok_or("BMP height is zero or impossible")?;
    let (width, height) = (width_raw as u32, height_abs as u32);
    if width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err("BMP over 2048 pixels on a side");
    }
    if u16_at(b, 26) != 1 {
        return Err("BMP plane count is not one");
    }
    let bits = u16_at(b, 28);
    if !matches!(bits, 24 | 32) {
        return Err("24-bit or 32-bit BMP only (no palette)");
    }
    if u32_at(b, 30) != 0 {
        return Err("compressed BMP is not supported (BI_RGB only)");
    }
    // Rows are padded to four bytes.  Width and depth are already
    // bounded, but the arithmetic stays checked so the proof does
    // not depend on that order.
    let row = (width as usize)
        .checked_mul(bits as usize)
        .and_then(|n| n.checked_add(31))
        .map(|n| n / 32 * 4)
        .ok_or("BMP row length overflows")?;
    let needed = row
        .checked_mul(height as usize)
        .ok_or("BMP pixel length overflows")?;
    let end = offset
        .checked_add(needed)
        .ok_or("BMP pixel length overflows")?;
    if end > b.len() {
        return Err("BMP pixels run past the end of the file");
    }
    // A stated image size that is smaller than the pixels it
    // describes is a header disagreeing with itself.  Zero is
    // legal for BI_RGB and common, so zero is left alone.
    let image_size = u32_at(b, 34) as usize;
    if image_size != 0 && image_size < needed {
        return Err("BMP image size disagrees with its dimensions");
    }
    Ok(Bmp {
        width,
        height,
        top_down: height_raw < 0,
        bits,
        offset,
        row,
    })
}

/// One pixel as red, green, blue, with the row order the header
/// declared.  `None` outside the picture or the bytes, so the
/// scaler can ask carelessly and still never read past the file.
/// A 32-bit BMP's fourth byte is ignored: BI_RGB does not promise
/// it is alpha, so Flow does not invent transparency from it.
pub fn bmp_pixel(bmp: Bmp, b: &[u8], x: u32, y: u32) -> Option<(u8, u8, u8)> {
    if x >= bmp.width || y >= bmp.height {
        return None;
    }
    let stored = if bmp.top_down { y } else { bmp.height - 1 - y };
    let at = bmp
        .offset
        .checked_add(stored as usize * bmp.row)?
        .checked_add(x as usize * (bmp.bits as usize / 8))?;
    let px = b.get(at..at.checked_add(3)?)?;
    Some((px[2], px[1], px[0])) // BMP stores blue, green, red
}

// ---- the Gregorian calendar ---------------------------------------------------

pub fn is_leap(year: u16) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// Days in a month, or 0 for a month that does not exist.
pub fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// The years Flow's calendar will name.  The RTC driver already
/// refuses a clock outside 1980..=2107; the calendar allows a
/// little travel either way and then stops, so navigation can
/// never run into a year the events file cannot spell.
pub const FIRST_YEAR: u16 = 1980;
pub const LAST_YEAR: u16 = 2107;

pub fn valid_date(year: u16, month: u8, day: u8) -> bool {
    (FIRST_YEAR..=LAST_YEAR).contains(&year) && day >= 1 && day <= days_in_month(year, month)
}

/// Days since 1970-01-01, by the civil-calendar arithmetic that
/// counts 400-year eras (the leap rule is in the division, not in
/// a loop over years).  Only called on a date `valid_date` passed.
fn days_from_civil(year: u16, month: u8, day: u8) -> i64 {
    let y = year as i64 - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400; // year of era, 0..=399
    let mp = (month as i64 + 9) % 12; // March is month zero
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 0 is Sunday.  1970-01-01 was a Thursday, which is the one
/// remembered fact the whole grid hangs on; the host tests check
/// it against known dates, leap days and century years included.
pub fn weekday(year: u16, month: u8, day: u8) -> Option<u8> {
    valid_date(year, month, day)
        .then(|| (days_from_civil(year, month, day) + 4).rem_euclid(7) as u8)
}

/// The month `delta` months away, stopped at the calendar's own
/// first and last month instead of wrapping into another century.
pub fn shift_month(year: u16, month: u8, delta: i32) -> (u16, u8) {
    let first = FIRST_YEAR as i32 * 12;
    let last = LAST_YEAR as i32 * 12 + 11;
    let at = (year as i32 * 12 + month.saturating_sub(1) as i32 + delta).clamp(first, last);
    ((at / 12) as u16, (at % 12) as u8 + 1)
}

// ---- local events: FLOWCAL.TXT -------------------------------------------------
// One line per event, "2026-12-13 text", at most 32 events and one
// per day.  Plain text on purpose: the author can read it in the
// editor, and a file another system damaged is refused whole and
// never overwritten by the calendar that could not read it.

pub const MAX_EVENTS: usize = 32;
pub const MAX_EVENT_TEXT: usize = 64;
pub const MAX_EVENTS_FILE: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Event {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub text: [u8; MAX_EVENT_TEXT],
    pub len: usize,
}

pub const NO_EVENT: Event = Event {
    year: 0,
    month: 0,
    day: 0,
    text: [0; MAX_EVENT_TEXT],
    len: 0,
};

/// The characters an event may hold: exactly the editor's set
/// minus the newline -- printable ASCII and the Arabic letters,
/// tatweel, Arabic-Indic digits and punctuation the shaper and
/// baked font really have -- so what is saved is what is drawn.
pub fn event_char_ok(ch: char) -> bool {
    matches!(ch, ' '..='~')
        || matches!(ch as u32, 0x060c | 0x061b | 0x061f | 0x0621..=0x063a | 0x0640..=0x064a | 0x0660..=0x0669)
}

pub fn event_text_ok(text: &[u8]) -> bool {
    !text.is_empty()
        && text.len() <= MAX_EVENT_TEXT
        && core::str::from_utf8(text).is_ok_and(|s| s.chars().all(event_char_ok) && s.trim() == s)
}

fn digits(b: &[u8]) -> Option<u32> {
    b.iter().try_fold(0u32, |n, &c| {
        c.is_ascii_digit().then(|| n * 10 + (c - b'0') as u32)
    })
}

/// Parse the whole events file or refuse it whole.  Empty lines
/// are the one kindness; a bad date, a second event on one day,
/// text the font cannot draw, or a 33rd event is a named refusal
/// and the caller keeps its hands off the file.
pub fn parse_events(b: &[u8], out: &mut [Event; MAX_EVENTS]) -> Result<usize, &'static str> {
    if b.len() > MAX_EVENTS_FILE {
        return Err("FLOWCAL.TXT is over 4096 bytes; left untouched");
    }
    let mut count = 0;
    for raw in b.split(|&c| c == b'\n') {
        let line = raw.strip_suffix(b"\r").unwrap_or(raw);
        if line.is_empty() {
            continue;
        }
        if line.len() < 12 || line[4] != b'-' || line[7] != b'-' || line[10] != b' ' {
            return Err("FLOWCAL.TXT has a line that is not YYYY-MM-DD text");
        }
        let (Some(year), Some(month), Some(day)) = (
            digits(&line[..4]),
            digits(&line[5..7]),
            digits(&line[8..10]),
        ) else {
            return Err("FLOWCAL.TXT has a date that is not numbers");
        };
        let (year, month, day) = (year as u16, month as u8, day as u8);
        if !valid_date(year, month, day) {
            return Err("FLOWCAL.TXT has a day that does not exist");
        }
        let text = &line[11..];
        if !event_text_ok(text) {
            return Err("FLOWCAL.TXT has event text Flow cannot draw");
        }
        if out[..count]
            .iter()
            .any(|e| (e.year, e.month, e.day) == (year, month, day))
        {
            return Err("FLOWCAL.TXT has two events on one day");
        }
        if count >= MAX_EVENTS {
            return Err("FLOWCAL.TXT has over 32 events; left untouched");
        }
        let mut event = Event {
            year,
            month,
            day,
            text: [0; MAX_EVENT_TEXT],
            len: text.len(),
        };
        event.text[..text.len()].copy_from_slice(text);
        out[count] = event;
        count += 1;
    }
    out[..count].sort_unstable_by_key(|e| (e.year, e.month, e.day));
    Ok(count)
}

/// The file again, sorted by day, one line per event.  Returns
/// the bytes written; the caller's buffer is the file bound and
/// 32 longest lines are 2432 bytes, so it always fits.
pub fn write_events(events: &[Event], out: &mut [u8; MAX_EVENTS_FILE]) -> usize {
    let mut sorted = [NO_EVENT; MAX_EVENTS];
    let n = events.len().min(MAX_EVENTS);
    sorted[..n].copy_from_slice(&events[..n]);
    sorted[..n].sort_unstable_by_key(|e| (e.year, e.month, e.day));
    let mut at = 0;
    let mut push = |bytes: &[u8], at: &mut usize| {
        out[*at..*at + bytes.len()].copy_from_slice(bytes);
        *at += bytes.len();
    };
    for e in &sorted[..n] {
        let mut date = [b'0'; 11];
        let mut put = |from: usize, width: usize, mut value: u32| {
            for i in (0..width).rev() {
                date[from + i] = b'0' + (value % 10) as u8;
                value /= 10;
            }
        };
        put(0, 4, e.year as u32);
        put(5, 2, e.month as u32);
        put(8, 2, e.day as u32);
        date[4] = b'-';
        date[7] = b'-';
        date[10] = b' ';
        push(&date, &mut at);
        push(&e.text[..e.len.min(MAX_EVENT_TEXT)], &mut at);
        push(b"\n", &mut at);
    }
    at
}
