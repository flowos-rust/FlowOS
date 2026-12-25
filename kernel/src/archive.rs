//! One deliberately bounded, original ZIP reader and writer for Files.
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
//! Creation uses bounded fixed-Huffman compression with STORE fallback;
//! the resulting ZIP is parsed and CRC-checked before the desktop writes it.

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
        Some(i) if i + 1 < name.len() => (&name[..i], &name[i + 1..]),
        Some(_) => return false,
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

/// Bounded workspace for a simple fixed-Huffman DEFLATE encoder.
/// One previous position per hash, avoiding an unbounded search.
pub const ZIP_HASH_SLOTS: usize = 4096;
const LENGTH_BASE: [usize; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31,
    35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2,
    3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [usize; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193,
    257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193,
    12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6,
    7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13,
];

struct BitWriter<'a> {
    out: &'a mut [u8],
    len: usize,
    pending: u32,
    bits: u8,
}

impl BitWriter<'_> {
    fn put(&mut self, value: u16, n: u8) -> Option<()> {
        self.pending |= (value as u32) << self.bits;
        self.bits += n;
        while self.bits >= 8 {
            *self.out.get_mut(self.len)? = self.pending as u8;
            self.len += 1;
            self.pending >>= 8;
            self.bits -= 8;
        }
        Some(())
    }

    fn code(&mut self, canonical: u16, n: u8) -> Option<()> {
        self.put(canonical.reverse_bits() >> (16 - n), n)
    }

    fn literal(&mut self, symbol: u16) -> Option<()> {
        match symbol {
            0..=143 => self.code(0x30 + symbol, 8),
            144..=255 => self.code(0x190 + symbol - 144, 9),
            256..=279 => self.code(symbol - 256, 7),
            280..=287 => self.code(0xc0 + symbol - 280, 8),
            _ => None,
        }
    }

    fn pair(&mut self, len: usize, dist: usize) -> Option<()> {
        let i = LENGTH_BASE.iter().rposition(|&base| base <= len)?;
        self.literal(257 + i as u16)?;
        self.put((len - LENGTH_BASE[i]) as u16, LENGTH_EXTRA[i])?;
        let d = DIST_BASE.iter().rposition(|&base| base <= dist)?;
        self.code(d as u16, 5)?;
        self.put((dist - DIST_BASE[d]) as u16, DIST_EXTRA[d])
    }

    fn finish(mut self) -> Option<usize> {
        if self.bits != 0 {
            *self.out.get_mut(self.len)? = self.pending as u8;
            self.len += 1;
        }
        Some(self.len)
    }
}

fn zip_hash(bytes: &[u8], at: usize) -> usize {
    let key = ((bytes[at] as u32) << 16) | ((bytes[at + 1] as u32) << 8)
        | bytes[at + 2] as u32;
    (key.wrapping_mul(0x1e35_a7bd) >> 20) as usize
}

/// One final fixed-Huffman DEFLATE block. Greedy matching remembers
/// only the most recent position with a matching three-byte hash,
/// checks the actual bytes, caps the distance at 32 KiB and length
/// at 258, and never advances backwards. None means the bounded
/// output ran out of room: callers may store the original bytes.
fn deflate_fixed(bytes: &[u8], out: &mut [u8],
                 slots: &mut [u32; ZIP_HASH_SLOTS]) -> Option<usize> {
    slots.fill(0);
    let mut writer = BitWriter { out, len: 0, pending: 0, bits: 0 };
    writer.put(3, 3)?; // BFINAL=1, BTYPE=01 (fixed Huffman)
    let mut at = 0;
    while at < bytes.len() {
        let mut len = 0;
        let mut dist = 0;
        if at + 3 <= bytes.len() {
            let hash = zip_hash(bytes, at);
            let previous = slots[hash];
            if previous != 0 {
                let p = (previous - 1) as usize;
                dist = at - p;
                if dist <= 32768 {
                    let max = 258.min(bytes.len() - at);
                    while len < max && bytes[p + len] == bytes[at + len] {
                        len += 1;
                    }
                }
            }
        }
        if len >= 3 {
            writer.pair(len, dist)?;
        } else {
            writer.literal(bytes[at] as u16)?;
            len = 1;
        }
        // Record every consumed position, including inside matches.
        for i in at..at + len {
            if i + 3 <= bytes.len() {
                slots[zip_hash(bytes, i)] = (i + 1) as u32;
            }
        }
        at += len;
    }
    writer.literal(256)?;
    writer.finish()
}

fn set16(b: &mut [u8], at: usize, n: u16) {
    b[at..at + 2].copy_from_slice(&n.to_le_bytes());
}
fn set32(b: &mut [u8], at: usize, n: u32) {
    b[at..at + 4].copy_from_slice(&n.to_le_bytes());
}

/// One ZIP being assembled wholly in RAM, with the exact same
/// limits and path rules as the reader. Each file uses actual
/// fixed-Huffman DEFLATE if smaller, otherwise STORE (including an
/// empty file). Nothing is sent to disk until finish + parse succeed.
pub struct ZipBuilder<'a> {
    out: &'a mut [u8],
    entries: [Entry; MAX_ENTRIES],
    count: usize,
    at: usize,
    central_size: usize,
    total: usize,
}

impl<'a> ZipBuilder<'a> {
    pub fn new(out: &'a mut [u8]) -> Self {
        let size = out.len().min(MAX_ARCHIVE);
        Self { out: &mut out[..size], entries: [NO_ENTRY; MAX_ENTRIES],
            count: 0, at: 0, central_size: 0, total: 0 }
    }

    pub fn add_file(&mut self, name: &[u8], data: &[u8],
                    slots: &mut [u32; ZIP_HASH_SLOTS]) -> Result<(), &'static str> {
        if self.count == MAX_ENTRIES {
            return Err("ZIP refused: 1 to 16 files only");
        }
        if !plain_83(name) {
            return Err("ZIP refused: every name must be one plain 8.3 file, no paths");
        }
        if self.entries[..self.count].iter().any(|e|
            e.name[..e.name_len].eq_ignore_ascii_case(name)) {
            return Err("ZIP refused: duplicate names");
        }
        if data.len() > MAX_ENTRY {
            return Err("ZIP refused: entry larger than 2 MiB");
        }
        if data.len() > MAX_TOTAL - self.total {
            return Err("ZIP refused: over 8 MiB decompressed together");
        }
        let next_central = self.central_size + 46 + name.len();
        let start = self.at + 30 + name.len();
        // Reserve all central headers and the EOCD now, not after
        // writing file data, so a successful add cannot strand them.
        let end = self.out.len().checked_sub(next_central + 22)
            .filter(|&end| start <= end)
            .ok_or("ZIP refused: archive exceeds 512 KiB")?;
        // Limit the compressed candidate to strictly less than the
        // original size, as well as the space remaining in the ZIP.
        let dest = &mut self.out[start..end];
        let limit = dest.len().min(data.len().saturating_sub(1));
        let (method, stored) = if let Some(n) = deflate_fixed(data, &mut dest[..limit], slots) {
            (8, n)
        } else if data.len() <= dest.len() {
            dest[..data.len()].copy_from_slice(data);
            (0, data.len())
        } else {
            return Err("ZIP refused: archive exceeds 512 KiB");
        };
        let crc = crc32(data);
        let header = &mut self.out[self.at..start];
        header.fill(0);
        header[..4].copy_from_slice(b"PK\x03\x04");
        set16(header, 4, 20); // extract version
        set16(header, 8, method);
        set16(header, 12, 33); // Jan 1, 1980 (no source clock claim)
        set32(header, 14, crc);
        set32(header, 18, stored as u32);
        set32(header, 22, data.len() as u32);
        set16(header, 26, name.len() as u16);
        header[30..].copy_from_slice(name);
        let mut entry = NO_ENTRY;
        entry.name[..name.len()].copy_from_slice(name);
        entry.name_len = name.len();
        entry.size = data.len();
        entry.at = start;
        entry.method = method;
        entry.stored = stored;
        entry.crc = crc;
        self.entries[self.count] = entry;
        self.at = start + stored;
        self.count += 1;
        self.total += data.len();
        self.central_size = next_central;
        Ok(())
    }

    pub fn finish(mut self) -> Result<usize, &'static str> {
        if self.count == 0 {
            return Err("ZIP refused: 1 to 16 files only");
        }
        let central_at = self.at;
        for entry in &self.entries[..self.count] {
            let end = self.at + 46 + entry.name_len;
            let header = &mut self.out[self.at..end];
            header.fill(0);
            header[..4].copy_from_slice(b"PK\x01\x02");
            set16(header, 4, 20); // DOS creator, ZIP 2.0
            set16(header, 6, 20);
            set16(header, 10, entry.method);
            set16(header, 14, 33);
            set32(header, 16, entry.crc);
            set32(header, 20, entry.stored as u32);
            set32(header, 24, entry.size as u32);
            set16(header, 28, entry.name_len as u16);
            set32(header, 42, (entry.at - 30 - entry.name_len) as u32);
            header[46..].copy_from_slice(&entry.name[..entry.name_len]);
            self.at = end;
        }
        let end = &mut self.out[self.at..self.at + 22];
        end.fill(0);
        end[..4].copy_from_slice(b"PK\x05\x06");
        set16(end, 8, self.count as u16);
        set16(end, 10, self.count as u16);
        set32(end, 12, self.central_size as u32);
        set32(end, 16, central_at as u32);
        Ok(self.at + 22)
    }
}
