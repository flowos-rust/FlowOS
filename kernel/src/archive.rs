//! One deliberately small, original ZIP reader for Files.
//!
//! This is not a general unzipper and does not pretend to be one.
//! It accepts only a single-disk ZIP of at most 512 KiB, with at
//! most sixteen plain files, every one stored or DEFLATE-compressed
//! (methods 0 and 8, through browser.rs's one checked DEFLATE
//! decoder), not encrypted, without ZIP64, data descriptors,
//! folders, paths or duplicate names.  An archive or entry comment
//! and ordinary extra fields are read for what they are; a ZIP64
//! extra field is a refusal.  A name must be one new FAT 8.3
//! component; `.`, `..`, `/`, `\`, drive letters and control
//! bytes therefore have no spelling here at all.  Local and central
//! headers must agree, ranges may not overlap the central directory,
//! every entry is decompressed whole and its size and CRC-32 are
//! checked before the caller is even told the archive is usable,
//! and the named bounds (2 MiB a file, 8 MiB together) refuse a
//! zip bomb whole instead of filling the disk.  Extraction itself
//! stays in the desktop, through the same guarded FLOWDATA writer
//! as every other file, so EXE/EFI/DLL and account names are refused
//! there too.  BZip2, LZMA, AES and every other method are named as
//! unsupported, never fed to a hopeful decoder.

use super::browser;

pub const MAX_ARCHIVE: usize = 512 * 1024;
pub const MAX_ENTRY: usize = 2 * 1024 * 1024;
const MAX_TOTAL: usize = 8 * 1024 * 1024;
pub const MAX_ENTRIES: usize = 16;

#[derive(Clone, Copy)]
pub struct Entry {
    pub name: [u8; 12],
    pub name_len: usize,
    pub size: usize,
    /// Offset of the entry's bytes inside the archive buffer.
    pub at: usize,
    pub method: u16,
    pub stored: usize,
    crc: u32,
}

pub const NO_ENTRY: Entry = Entry {
    name: [0; 12],
    name_len: 0,
    size: 0,
    at: 0,
    method: 0,
    stored: 0,
    crc: 0,
};

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// CRC-32 (the ZIP polynomial), byte at a time.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

/// One new 8.3 component, spelled the way the FLOWDATA writer
/// accepts it.  The writer checks again; this check is what makes a
/// path or a traversal name a refusal of the whole archive before
/// anything is listed as extractable.
fn plain_83(name: &[u8]) -> bool {
    let (stem, ext) = match name.iter().position(|&b| b == b'.') {
        Some(i) => (&name[..i], &name[i + 1..]),
        None => (name, &[][..]),
    };
    if stem.is_empty() || stem.len() > 8 || ext.len() > 3 || ext.contains(&b'.') {
        return false;
    }
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b"$%'-_@~`!(){}^#&".contains(&b);
    if !stem.iter().chain(ext).all(|&b| allowed(b)) {
        return false;
    }
    let mut upper = [b' '; 8];
    for (i, &b) in stem.iter().enumerate() {
        upper[i] = b.to_ascii_uppercase();
    }
    !matches!(
        &upper,
        b"CON     " | b"PRN     " | b"AUX     " | b"NUL     " | b"CLOCK$  "
    ) && !((upper.starts_with(b"COM") || upper.starts_with(b"LPT"))
        && upper[3].is_ascii_digit()
        && upper[4] == b' ')
}

/// Ordinary extra fields, walked and bounded; ZIP64 (0x0001) or a
/// field that runs past its record refuses the archive.
fn extra_ok(b: &[u8]) -> bool {
    let mut at = 0;
    while at < b.len() {
        let (Some(id), Some(len)) = (u16_at(b, at), u16_at(b, at + 2)) else {
            return false;
        };
        if id == 0x0001 || at + 4 + len as usize > b.len() {
            return false;
        }
        at += 4 + len as usize;
    }
    at == b.len()
}

/// One checked entry's real bytes into the caller's buffer (at
/// least the entry's size): stored copied, DEFLATE through
/// browser.rs's decoder, size and CRC-32 proved again here so no
/// caller can write bytes this function did not check.
pub fn extract(b: &[u8], e: &Entry, out: &mut [u8]) -> Result<usize, &'static str> {
    let bytes = b.get(e.at..e.at + e.stored)
        .ok_or("ZIP refused: entry bytes out of bounds")?;
    let out = out.get_mut(..e.size)
        .ok_or("ZIP refused: entry larger than 2 MiB")?;
    let len = if e.method == 0 {
        out.copy_from_slice(bytes);
        e.size
    } else {
        browser::inflate_raw(bytes, out)
            .map_err(|_| "ZIP refused: damaged DEFLATE stream, nothing used")?
    };
    if len != e.size {
        return Err("ZIP refused: decompressed size does not match");
    }
    if crc32(out) != e.crc {
        return Err("ZIP refused: CRC-32 does not match");
    }
    Ok(len)
}

/// Parse and fully check one ZIP.  On success every entry in `out`
/// has a plain name, in-bounds bytes, and a size and CRC proved by
/// decompressing it whole into `scratch`; on failure nothing in
/// `out` may be used.
pub fn parse(b: &[u8], out: &mut [Entry; MAX_ENTRIES],
             scratch: &mut [u8]) -> Result<usize, &'static str> {
    if b.len() > MAX_ARCHIVE {
        return Err("ZIP refused: larger than 512 KiB");
    }
    if b.len() < 22 {
        return Err("ZIP refused: too small to be a ZIP");
    }
    // The end record is the last thing in the file but for its own
    // comment: only a signature whose comment length lands exactly
    // on the end of the file counts, so a signature inside file
    // data or a comment cannot pose as the record.
    let first = b.len().saturating_sub(22 + 65535);
    let Some(end) = (first..=b.len() - 22).rev().find(|&at| {
        &b[at..at + 4] == b"PK\x05\x06"
            && at + 22 + u16_at(b, at + 20).unwrap() as usize == b.len()
    }) else {
        return Err("ZIP refused: no end record at the end");
    };
    let disk = u16_at(b, end + 4).unwrap();
    let central_disk = u16_at(b, end + 6).unwrap();
    let here = u16_at(b, end + 8).unwrap() as usize;
    let total = u16_at(b, end + 10).unwrap() as usize;
    let central_size = u32_at(b, end + 12).unwrap() as usize;
    let central_at = u32_at(b, end + 16).unwrap() as usize;
    if disk != 0 || central_disk != 0 || here != total {
        return Err("ZIP refused: multi-disk archives are not supported");
    }
    if total == 0 || total > MAX_ENTRIES {
        return Err("ZIP refused: 1 to 16 files only");
    }
    if central_at.checked_add(central_size) != Some(end) {
        return Err("ZIP refused: central directory is out of place");
    }

    let mut at = central_at;
    for slot in out[..total].iter_mut() {
        if b.get(at..at + 4) != Some(b"PK\x01\x02".as_slice()) || at + 46 > end {
            return Err("ZIP refused: damaged central directory");
        }
        let flags = u16_at(b, at + 8).unwrap();
        let method = u16_at(b, at + 10).unwrap();
        let crc = u32_at(b, at + 16).unwrap();
        let stored = u32_at(b, at + 20).unwrap();
        let size = u32_at(b, at + 24).unwrap();
        let name_len = u16_at(b, at + 28).unwrap() as usize;
        let extra_len = u16_at(b, at + 30).unwrap() as usize;
        let comment_len = u16_at(b, at + 32).unwrap() as usize;
        let start_disk = u16_at(b, at + 34).unwrap();
        let external = u32_at(b, at + 38).unwrap();
        let local = u32_at(b, at + 42).unwrap() as usize;
        if flags & 1 != 0 {
            return Err("ZIP refused: encrypted entries are not supported");
        }
        if flags & (1 << 3) != 0 {
            return Err("ZIP refused: data descriptors are not supported");
        }
        // UTF-8 names and the DEFLATE option bits; anything else
        // (strong encryption, patched data, masking) is refused.
        if flags & !0x0806 != 0 {
            return Err("ZIP refused: unsupported entry flags");
        }
        if method != 0 && method != 8 {
            return Err("ZIP refused: stored and DEFLATE entries only");
        }
        if (method == 0 && stored != size) || size as usize > MAX_ENTRY
            || stored as usize > MAX_ARCHIVE
        {
            return Err("ZIP refused: entry size is out of bounds (2 MiB a file)");
        }
        if start_disk != 0 {
            return Err("ZIP refused: multi-disk archives are not supported");
        }
        // A DOS directory attribute, or a Unix file type that is not
        // a plain file, is not something to invent a file from.
        let unix_kind = (external >> 16) & 0o170000;
        if external & 0x10 != 0 || (unix_kind != 0 && unix_kind != 0o100000) {
            return Err("ZIP refused: folders and special files are not supported");
        }
        let name_at = at + 46;
        let record_end = name_at
            .checked_add(name_len + extra_len + comment_len)
            .filter(|&e| e <= end)
            .ok_or("ZIP refused: central record is out of bounds")?;
        let name = &b[name_at..name_at + name_len];
        if !plain_83(name) {
            return Err("ZIP refused: every name must be one plain 8.3 file, no paths");
        }
        // ZIP64 lives in extra fields and 0xffffffff sizes; sizes
        // were bounded above, and the extra fields are walked, not
        // skipped on trust.  An entry comment is just words.
        if !extra_ok(&b[name_at + name_len..name_at + name_len + extra_len]) {
            return Err("ZIP refused: ZIP64 or damaged extra fields");
        }

        if b.get(local..local + 4) != Some(b"PK\x03\x04".as_slice()) || local + 30 > central_at {
            return Err("ZIP refused: damaged local header");
        }
        let local_flags = u16_at(b, local + 6).unwrap();
        let local_method = u16_at(b, local + 8).unwrap();
        let local_crc = u32_at(b, local + 14).unwrap();
        let local_stored = u32_at(b, local + 18).unwrap();
        let local_size = u32_at(b, local + 22).unwrap();
        let local_name_len = u16_at(b, local + 26).unwrap() as usize;
        let local_extra_len = u16_at(b, local + 28).unwrap() as usize;
        if local_flags != flags
            || local_method != method
            || local_crc != crc
            || local_stored != stored
            || local_size != size
            || local_name_len != name_len
        {
            return Err("ZIP refused: local and central headers disagree");
        }
        let extra_at = local + 30 + local_name_len;
        let data_at = extra_at + local_extra_len;
        if data_at > central_at || &b[local + 30..extra_at] != name
            || !extra_ok(&b[extra_at..data_at])
        {
            return Err("ZIP refused: local name or extra fields disagree");
        }
        data_at.checked_add(stored as usize)
            .filter(|&e| e <= central_at)
            .ok_or("ZIP refused: entry bytes overlap the directory")?;
        let mut entry = NO_ENTRY;
        entry.name[..name_len].copy_from_slice(name);
        entry.name_len = name_len;
        entry.size = size as usize;
        entry.at = data_at;
        entry.method = method;
        entry.stored = stored as usize;
        entry.crc = crc;
        // Decompressed whole, size and CRC proved, before this
        // archive is called usable at all.
        extract(b, &entry, scratch)?;
        *slot = entry;
        at = record_end;
    }
    if at != end {
        return Err("ZIP refused: central directory has trailing bytes");
    }
    for i in 0..total {
        for j in i + 1..total {
            let (a, c) = (out[i], out[j]);
            if a.name[..a.name_len].eq_ignore_ascii_case(&c.name[..c.name_len]) {
                return Err("ZIP refused: duplicate names");
            }
            if a.stored > 0 && c.stored > 0 && a.at < c.at + c.stored && c.at < a.at + a.stored {
                return Err("ZIP refused: entry bytes overlap each other");
            }
        }
    }
    if out[..total].iter().map(|e| e.size).sum::<usize>() > MAX_TOTAL {
        return Err("ZIP refused: over 8 MiB decompressed together");
    }
    Ok(total)
}
