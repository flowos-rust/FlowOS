//! Bounded original ZIP reader/writer and POSIX ustar reader for Files.
//!
//! This is not a general unzipper and does not pretend to be one.
//! It accepts only a single-disk ZIP of at most 512 KiB, with at
//! most sixteen file or folder records, every file stored or DEFLATE-compressed
//! (methods 0 and 8, through browser.rs's one checked DEFLATE
//! decoder), not encrypted, without ZIP64, data descriptors,
//! symlinks, unsafe paths or duplicate names.  An archive or entry comment
//! and ordinary extra fields are read for what they are; a ZIP64
//! extra field is a refusal. A relative path has up to eight components,
//! each a safe UTF-8 FAT name of at most 128 bytes, and a bounded
//! total length. Dot traversal, backslashes and drive names are refused.
//! The extraction plan also includes missing directory records and
//! catches file/directory conflicts before anything is written. Local and central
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
//! TAR accepts a strict POSIX ustar subset (regular files and directories),
//! with verified unsigned header checksums, bounded padded records, two zero
//! end blocks, and the same UTF-8 path and tree rules. TAR has no embedded
//! file-data CRC; our CRC tracks the already checked RAM snapshot only.
//! A .tar.gz/.tgz file is decoded into one separate bounded TAR snapshot
//! by the existing gzip decoder (one member, CRC-32 and ISIZE validated).

use super::browser;

pub const MAX_ARCHIVE: usize = 512 * 1024;
pub const MAX_ENTRY: usize = 2 * 1024 * 1024;
const MAX_TOTAL: usize = 8 * 1024 * 1024;
pub const MAX_ENTRIES: usize = 16;
pub const MAX_PATH: usize = 256;
pub const MAX_DEPTH: usize = 8;
pub const MAX_PLAN: usize = 32;
/// Whole unpacked TAR, including record padding and end blocks.
pub const MAX_TAR_IMAGE: usize = MAX_ENTRY + 32 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Zip, Tar, TarGzip }

impl Kind {
    pub fn from_name(name: &[u8]) -> Option<Self> {
        fn suffix(name: &[u8], ending: &[u8]) -> bool {
            name.len() > ending.len() && name[name.len() - ending.len()..].eq_ignore_ascii_case(ending)
        }
        if suffix(name, b".zip") { Some(Self::Zip) }
        else if suffix(name, b".tar") { Some(Self::Tar) }
        else if suffix(name, b".tar.gz") || suffix(name, b".tgz") { Some(Self::TarGzip) }
        else { None }
    }

    pub fn label(self) -> &'static [u8] {
        match self { Self::Zip => b"ZIP", Self::Tar => b"TAR", Self::TarGzip => b"TAR.GZ" }
    }
}

#[derive(Clone, Copy)]
pub struct Entry {
    pub name: [u8; MAX_PATH],
    pub name_len: usize,
    pub directory: bool,
    pub size: usize,
    /// Offset of the entry's bytes inside the archive buffer.
    pub at: usize,
    local: usize,
    pub method: u16,
    pub stored: usize,
    crc: u32,
}

pub const NO_ENTRY: Entry = Entry {
    name: [0; MAX_PATH],
    name_len: 0,
    directory: false,
    size: 0,
    at: 0,
    local: 0,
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

/// A single FAT-safe component. Keep names as UTF-8 instead of
/// interpreting a legacy ZIP code page or silently shortening a
/// name. Device names and invisible bidi controls are refused.
fn component_ok(name: &[u8]) -> bool {
    if name.is_empty() || name.len() > 128 || name.iter().all(|&b| b == b'.')
        || name.first() == Some(&b' ') || name.last().is_some_and(|&b| b == b'.' || b == b' ')
    { return false; }
    let Ok(text) = core::str::from_utf8(name) else { return false; };
    if text.chars().any(|c| c.is_control() || matches!(c,
        '"' | '*' | '/' | ':' | '<' | '>' | '?' | '\\' | '|'
        | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    { return false; }
    let stem = name.split(|&b| b == b'.').next().unwrap_or(&[]);
    let mut stem = stem;
    while stem.last() == Some(&b' ') { stem = &stem[..stem.len()-1]; }
    if [b"CON".as_slice(), b"PRN", b"AUX", b"NUL", b"CLOCK$"].iter()
        .any(|s| s.eq_ignore_ascii_case(stem)) { return false; }
    if stem.len() == 4 && (stem[..3].eq_ignore_ascii_case(b"COM")
        || stem[..3].eq_ignore_ascii_case(b"LPT")) && stem[3].is_ascii_digit()
    { return false; }
    // Win32 also reserves COM/LPT followed by these superscript digits.
    if stem.len() == 5 && (stem[..3].eq_ignore_ascii_case(b"COM")
        || stem[..3].eq_ignore_ascii_case(b"LPT"))
        && matches!(&stem[3..], b"\xc2\xb2" | b"\xc2\xb3" | b"\xc2\xb9")
    { return false; }
    true
}

fn canonical_path(name: &[u8], directory: bool) -> &[u8] {
    if directory { name.strip_suffix(b"/").unwrap_or(name) } else { name }
}

/// Paths always use ZIP's forward slash, never OS-dependent path
/// separators. The slash after a directory is part of its ZIP name.
fn valid_path(name: &[u8], directory: bool) -> bool {
    if name.len() > MAX_PATH || name.ends_with(b"/") != directory { return false; }
    let path = canonical_path(name, directory);
    let mut depth = 0;
    for part in path.split(|&b| b == b'/') {
        depth += 1;
        if depth > MAX_DEPTH || !component_ok(part) { return false; }
    }
    true
}

fn path_prefix(parent: &[u8], child: &[u8]) -> bool {
    child.len() > parent.len() && child[parent.len()] == b'/'
        && child[..parent.len()].eq_ignore_ascii_case(parent)
}

/// Identical names (including a file and directory with the same
/// spelling), and any file that is also an ancestor directory, are
/// not a tree Flow can safely create. Explicit parents may arrive
/// after their children in external ZIPs, which is perfectly valid.
fn conflicts(a: &[u8], a_dir: bool, c: &[u8], c_dir: bool) -> bool {
    let (a, c) = (canonical_path(a, a_dir), canonical_path(c, c_dir));
    a.eq_ignore_ascii_case(c) || (!a_dir && path_prefix(a, c)) || (!c_dir && path_prefix(c, a))
}

/// Bounded extraction plan: one item per real path including
/// implicit directories, no trailing slash in disk names. Directories
/// always precede their descendants; a file names its checked entry.
#[derive(Clone, Copy)]
pub struct PlanStep {
    pub name: [u8; MAX_PATH],
    pub name_len: usize,
    pub entry: Option<usize>,
}

pub const NO_STEP: PlanStep = PlanStep { name: [0; MAX_PATH], name_len: 0, entry: None };

pub fn plan(entries: &[Entry], steps: &mut [PlanStep; MAX_PLAN]) -> Result<usize, &'static str> {
    fn insert(steps: &mut [PlanStep; MAX_PLAN], count: &mut usize, name: &[u8],
              entry: Option<usize>) -> Result<(), &'static str> {
        if let Some(old) = steps[..*count].iter().find(|s|
            s.name[..s.name_len].eq_ignore_ascii_case(name))
        {
            if entry.is_none() && old.entry.is_none() { return Ok(()); }
            return Err("ZIP refused: file and folder paths conflict");
        }
        if *count == MAX_PLAN { return Err("ZIP refused: more than 32 extraction paths"); }
        let mut step = NO_STEP;
        step.name[..name.len()].copy_from_slice(name);
        step.name_len = name.len();
        step.entry = entry;
        steps[*count] = step;
        *count += 1;
        Ok(())
    }
    let mut count = 0;
    for (i, e) in entries.iter().enumerate() {
        let name = &e.name[..e.name_len];
        // All internal slashes denote parent folders; terminal slash
        // denoting the entry itself is handled exactly once as well.
        for (end, &b) in name.iter().enumerate() {
            if b == b'/' { insert(steps, &mut count, &name[..end], None)?; }
        }
        if !e.directory { insert(steps, &mut count, name, Some(i))?; }
    }
    Ok(count)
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
        return Err("ZIP refused: 1 to 16 records only");
    }
    if central_at.checked_add(central_size) != Some(end) {
        return Err("ZIP refused: central directory is out of place");
    }

    let mut at = central_at;
    let mut expanded = 0usize;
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
        let unix_kind = (external >> 16) & 0o170000;
        if !matches!(unix_kind, 0 | 0o100000 | 0o040000) {
            return Err("ZIP refused: links and special files are not supported");
        }
        let name_at = at + 46;
        let record_end = name_at
            .checked_add(name_len + extra_len + comment_len)
            .filter(|&e| e <= end)
            .ok_or("ZIP refused: central record is out of bounds")?;
        let name = &b[name_at..name_at + name_len];
        let directory = name.ends_with(b"/");
        if !valid_path(name, directory) {
            return Err("ZIP refused: unsafe, invalid or overlong UTF-8 path");
        }
        // No guessing CP437 encodings: non-ASCII names are explicitly UTF-8.
        if !name.is_ascii() && flags & 0x0800 == 0 {
            return Err("ZIP refused: non-ASCII name is not marked UTF-8");
        }
        if (!directory && (external & 0x10 != 0 || unix_kind == 0o040000))
            || (directory && (unix_kind == 0o100000 || size != 0 || crc != 0))
        {
            return Err("ZIP refused: directory name, attributes or size disagree");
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
        entry.directory = directory;
        entry.size = size as usize;
        entry.at = data_at;
        entry.local = local;
        entry.method = method;
        entry.stored = stored as usize;
        entry.crc = crc;
        // Stop an aggregate zip bomb before spending time inflating
        // its next entry. Every accepted entry is still CRC-checked.
        if entry.size > MAX_TOTAL - expanded {
            return Err("ZIP refused: over 8 MiB decompressed together");
        }
        expanded += entry.size;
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
            if conflicts(&a.name[..a.name_len], a.directory, &c.name[..c.name_len], c.directory) {
                return Err("ZIP refused: duplicate or conflicting paths");
            }
            // Include each local header and its name/extra fields, not
            // only the compressed payload; even empty files occupy bytes.
            if a.local < c.at + c.stored && c.local < a.at + a.stored {
                return Err("ZIP refused: entry records overlap each other");
            }
        }
    }
    Ok(total)
}

/// POSIX ASCII octal fields, no GNU base-256 or signed extension.
/// Leading spaces and the conventional NUL/space terminator are
/// accepted; digits after a terminator are malformed.
fn tar_octal(field: &[u8]) -> Option<usize> {
    let mut at = 0;
    while field.get(at) == Some(&b' ') { at += 1; }
    let mut val = 0usize;
    let start = at;
    while let Some(&b @ b'0'..=b'7') = field.get(at) {
        val = val.checked_mul(8)?.checked_add((b - b'0') as usize)?;
        at += 1;
    }
    if at == start || field[at..].iter().any(|b| !matches!(b, 0 | b' ')) {
        return None;
    }
    Some(val)
}

fn tar_string(field: &[u8]) -> Option<&[u8]> {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    if field[end..].iter().any(|&b| b != 0) { return None; }
    Some(&field[..end])
}

/// Strict, interoperable POSIX ustar reader. Here b is either the raw
/// TAR file or an entire, verified gzip member's decompressed TAR.
/// Refuse all extended records (including PAX and GNU long/sparse
/// names), links, special files and non-ustar layouts. Header CRC is
/// not a TAR feature: header checksums are checked and each file's
/// current bytes receive a RAM-only CRC for subsequent extraction.
pub fn parse_tar(b: &[u8], out: &mut [Entry; MAX_ENTRIES]) -> Result<usize, &'static str> {
    const BAD: &str = "TAR refused: malformed header, checksum, padding or end blocks";
    if b.len() > MAX_TAR_IMAGE {
        return Err("TAR refused: expanded archive exceeds 2 MiB plus 32 KiB");
    }
    if b.len() < 1024 || b.len() % 512 != 0 { return Err(BAD); }
    let mut at = 0;
    let mut count = 0;
    let mut records = 0;
    let mut root_seen = false;
    loop {
        let h = b.get(at..at + 512).ok_or(BAD)?;
        if h.iter().all(|&v| v == 0) {
            if b.len() - at < 1024 || b[at..].iter().any(|&v| v != 0) {
                return Err(BAD);
            }
            if count == 0 { return Err("TAR refused: no file or folder records"); }
            break;
        }
        if records == MAX_ENTRIES { return Err("TAR refused: at most 16 header records"); }
        records += 1;
        if h.get(257..265) != Some(b"ustar\x0000".as_slice()) {
            return Err("TAR refused: POSIX ustar only; extended formats unsupported");
        }
        // POSIX checksum counts bytes unsigned, with the entire checksum
        // field treated as ASCII spaces.
        let expected = tar_octal(&h[148..156]).ok_or(BAD)?;
        let actual: usize = h[..148].iter().chain(&h[156..]).map(|&v| v as usize).sum::<usize>() + 8 * 32;
        if actual != expected { return Err(BAD); }
        // Ordinary metadata is not applied to the extracted file. Check
        // that all numeric fields use the supported ASCII octal format.
        for field in [&h[100..108], &h[108..116], &h[116..124], &h[136..148]] {
            tar_octal(field).ok_or(BAD)?;
        }
        let size = tar_octal(&h[124..136]).ok_or(BAD)?;
        if size > MAX_ENTRY { return Err("TAR refused: entry larger than 2 MiB"); }
        let directory = match h[156] {
            0 | b'0' => false,
            b'5' => true,
            _ => return Err("TAR refused: links, special files and extended records unsupported"),
        };
        if directory && size != 0 || h[157..257].iter().any(|&v| v != 0) {
            return Err(BAD);
        }
        // Do not interpret unused tail or vendor extension fields.
        if h[500..512].iter().any(|&v| v != 0) { return Err(BAD); }
        let start = at + 512;
        let end = start.checked_add(size).ok_or(BAD)?;
        let next = end.checked_add(511).ok_or(BAD)? / 512 * 512;
        let data = b.get(start..end).ok_or(BAD)?;
        if b.get(end..next).ok_or(BAD)?.iter().any(|&v| v != 0) { return Err(BAD); }

        let basename = tar_string(&h[..100]).ok_or(BAD)?;
        let prefix = tar_string(&h[345..500]).ok_or(BAD)?;
        if basename.is_empty() { return Err(BAD); }
        let mut name = [0u8; MAX_PATH];
        let mut n = 0;
        if !prefix.is_empty() {
            name[..prefix.len()].copy_from_slice(prefix);
            n += prefix.len();
            name[n] = b'/'; n += 1;
        }
        // Bound checked even when both fields occupy all their bytes.
        if n + basename.len() > MAX_PATH { return Err(BAD); }
        name[n..n + basename.len()].copy_from_slice(basename);
        n += basename.len();
        let joined = &name[..n];
        if directory && matches!(joined, b"." | b"./") {
            // tar --format=ustar -cf file.tar . includes a benign root
            // directory header. It is not an extraction target.
            if root_seen { return Err(BAD); }
            root_seen = true;
            at = next;
            continue;
        }
        // Common tar producer prefix "./": remove one leading "./",
        // not arbitrary traversals in the middle of the path.
        let offset = if joined.starts_with(b"./") { 2 } else { 0 };
        let mut entry = NO_ENTRY;
        let mut len = n - offset;
        entry.name[..len].copy_from_slice(&name[offset..n]);
        if directory && !entry.name[..len].ends_with(b"/") {
            if len == MAX_PATH { return Err(BAD); }
            entry.name[len] = b'/'; len += 1;
        }
        if !valid_path(&entry.name[..len], directory) {
            return Err("TAR refused: unsafe, invalid or overlong UTF-8 path");
        }
        if out[..count].iter().any(|e|
            conflicts(&e.name[..e.name_len], e.directory, &entry.name[..len], directory)) {
            return Err("TAR refused: duplicate or conflicting paths");
        }
        entry.name_len = len;
        entry.directory = directory;
        entry.size = size;
        entry.at = start;
        entry.local = at;
        entry.method = 0; // bytes in the validated TAR snapshot
        entry.stored = size;
        entry.crc = crc32(data); // snapshot CRC, not an embedded TAR checksum
        out[count] = entry;
        count += 1;
        at = next;
    }
    Ok(count)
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
        self.add_record(name, data, false, slots)
    }

    pub fn add_directory(&mut self, name: &[u8],
                         slots: &mut [u32; ZIP_HASH_SLOTS]) -> Result<(), &'static str> {
        self.add_record(name, &[], true, slots)
    }

    fn add_record(&mut self, name: &[u8], data: &[u8], directory: bool,
                  slots: &mut [u32; ZIP_HASH_SLOTS]) -> Result<(), &'static str> {
        if self.count == MAX_ENTRIES {
            return Err("ZIP refused: 1 to 16 records only");
        }
        if !valid_path(name, directory) {
            return Err("ZIP refused: unsafe, invalid or overlong UTF-8 path");
        }
        if self.entries[..self.count].iter().any(|e|
            conflicts(&e.name[..e.name_len], e.directory, name, directory)) {
            return Err("ZIP refused: duplicate or conflicting paths");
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
        set16(header, 6, 0x0800); // exact UTF-8 names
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
        entry.directory = directory;
        entry.size = data.len();
        entry.at = start;
        entry.local = self.at;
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
            return Err("ZIP refused: 1 to 16 records only");
        }
        let central_at = self.at;
        for entry in &self.entries[..self.count] {
            let end = self.at + 46 + entry.name_len;
            let header = &mut self.out[self.at..end];
            header.fill(0);
            header[..4].copy_from_slice(b"PK\x01\x02");
            set16(header, 4, 20); // DOS creator, ZIP 2.0
            set16(header, 6, 20);
            set16(header, 8, 0x0800);
            set16(header, 10, entry.method);
            set16(header, 14, 33);
            set32(header, 16, entry.crc);
            set32(header, 20, entry.stored as u32);
            set32(header, 24, entry.size as u32);
            set16(header, 28, entry.name_len as u16);
            if entry.directory { set32(header, 38, 0x10); }
            set32(header, 42, entry.local as u32);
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
