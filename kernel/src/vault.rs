//! The pure halves of the local Store and Backup: the compiled-in
//! package catalogue and the bounded backup manifest.  No drivers
//! and no allocation, so the host tests compile this file whole and
//! feed it damaged manifests before QEMU sees one.
//!
//! The Store is local in the plain sense: there is no server, no
//! account, no payment and no download.  Six original Flow test
//! programs (tools/win32/, built without any Microsoft code) ride
//! on the image under FLOWPKG/, and their exact sizes and SHA-256
//! hashes are compiled in below.  A package whose bytes do not
//! hash to the catalogue is refused, never installed, and nothing
//! is ever run automatically.  The kernel's own applications
//! (Files, Terminal, Browser, Photos, Music, Calendar, Settings
//! and the rest) are part of the kernel image, so the Store names
//! them as built in and offers no pretend install button for them.
//!
//! A backup is a copy on the same FLOWDATA disk -- useful against
//! a deleted or damaged file, worthless against a lost disk, and
//! the interface says so.  At most 16 files, each at most the
//! guarded writer's own 64 KiB (so every file restores through
//! that writer unchanged; nothing is widened), 256 KiB in all,
//! two folder levels below the root.  Executables, the account
//! verifier, FLOWOS.CFG, FLOWPKG and the backup itself are never
//! copied, and a file starting with an MZ header is refused
//! whatever its name says.  The manifest below records every
//! path, size and SHA-256 and is checksummed itself; the checksum
//! is unkeyed, so it catches corruption, not an attacker holding
//! the disk.

pub const MAX_BACKUP_FILES: usize = 16;
pub const MAX_BACKUP_FILE: usize = 64 * 1024;
pub const MAX_BACKUP_TOTAL: usize = 256 * 1024;
pub const MAX_BACKUP_PATH: usize = 64;
/// Folder levels below the FLOWDATA root a backup walks.
pub const MAX_BACKUP_DEPTH: usize = 2;

pub struct Package {
    pub id: &'static [u8],
    pub file: &'static [u8],
    pub size: usize,
    pub sha256: [u8; 32],
    pub title: &'static str,
    pub desc_en: &'static str,
    pub desc_ar: &'static str,
}

/// Order matters: storage_write.rs keeps the same fixed root names
/// behind its narrow store door, by this index and no other name.
pub const PACKAGES: [Package; 6] = [
    Package {
        id: b"FLOWGUI",
        file: b"FLOWGUI.EXE",
        size: 4608,
        sha256: [
            0x6a, 0x1c, 0xb2, 0x75, 0x84, 0xcf, 0x36, 0x67, 0xb8, 0x48, 0xdf, 0xcd, 0x69, 0x18,
            0x40, 0x4b, 0xd8, 0x4a, 0x7d, 0x36, 0xf8, 0x27, 0x26, 0x3c, 0x40, 0x31, 0xc9, 0x4a,
            0x6d, 0x1f, 0xb6, 0x38,
        ],
        title: "Flow GUI",
        desc_en: "Our Win32 window proof: clicks, keys, GDI text",
        desc_ar: "نافذة Win32 من صنعنا: نقر ومفاتيح ونص",
    },
    Package {
        id: b"CONTROLS",
        file: b"CONTROLS.EXE",
        size: 6144,
        sha256: [
            0xd7, 0xb5, 0xef, 0xb5, 0xc6, 0x91, 0x2d, 0xa8, 0x8b, 0xea, 0xed, 0x0b, 0x36, 0x77,
            0xea, 0x15, 0xaa, 0x10, 0xf3, 0x14, 0xa3, 0xb4, 0x79, 0xd7, 0x16, 0xda, 0x53, 0x53,
            0xce, 0xec, 0x4f, 0x3c,
        ],
        title: "Controls",
        desc_en: "Button, edit box and message box, original C",
        desc_ar: "زر وحقل نص ورسالة، كود أصلي",
    },
    Package {
        id: b"FILETEST",
        file: b"FILETEST.EXE",
        size: 5120,
        sha256: [
            0x90, 0x53, 0x63, 0xec, 0xf4, 0x61, 0x57, 0x55, 0x69, 0xa8, 0x9f, 0xe4, 0x88, 0xbf,
            0xf1, 0xb7, 0x5f, 0x97, 0x85, 0x1d, 0x9d, 0xf9, 0x42, 0x8a, 0x7c, 0x71, 0xaf, 0x17,
            0x6e, 0xa0, 0x6d, 0x00,
        ],
        title: "File Test",
        desc_en: "Console and guarded file calls from ring 3",
        desc_ar: "كونسول وملفات محروسة من الحلقة 3",
    },
    Package {
        id: b"THREADS",
        file: b"THREADS.EXE",
        size: 11264,
        sha256: [
            0x8e, 0x26, 0x63, 0x96, 0xb5, 0xa9, 0x59, 0x92, 0xf1, 0x90, 0x6e, 0x25, 0x6b, 0x1b,
            0x8b, 0x0a, 0x40, 0x79, 0xf9, 0x05, 0x0d, 0x41, 0x58, 0xf0, 0x6f, 0x75, 0xf5, 0xa2,
            0xc1, 0x51, 0x6e, 0x7a,
        ],
        title: "Threads",
        desc_en: "Real preemptive threads and atomic counters",
        desc_ar: "خيوط حقيقية وعدّادات ذرية",
    },
    Package {
        id: b"UNICODE",
        file: b"UNICODE.EXE",
        size: 9216,
        sha256: [
            0x79, 0x8d, 0x14, 0xd5, 0x39, 0x9b, 0x41, 0x62, 0xfc, 0x69, 0x21, 0x58, 0xd6, 0x03,
            0xd4, 0x8e, 0x94, 0x7b, 0xd4, 0x76, 0xb3, 0xac, 0xca, 0x8c, 0x31, 0x81, 0x59, 0xe9,
            0xf0, 0x7d, 0x7e, 0x9f,
        ],
        title: "Unicode",
        desc_en: "UTF-16 and UTF-8 conversion, strictly checked",
        desc_ar: "تحويل UTF-16 وUTF-8 بفحص صارم",
    },
    Package {
        id: b"FPUTEST",
        file: b"FPUTEST.EXE",
        size: 2560,
        sha256: [
            0x07, 0xe8, 0x71, 0x8c, 0x4b, 0x02, 0x40, 0x41, 0x19, 0x07, 0x89, 0x41, 0x18, 0xd6,
            0x50, 0x2a, 0x67, 0xd0, 0xf1, 0xff, 0xd0, 0xce, 0x9c, 0xb6, 0xb1, 0x8c, 0x08, 0x47,
            0x9b, 0x3f, 0xe0, 0xcb,
        ],
        title: "FPU Test",
        desc_en: "XMM and x87 state kept per task",
        desc_ar: "حالة XMM وx87 لكل مهمة",
    },
];

/// A catalogue index by id or file name, case aside.  Nothing else
/// is a package: a path from the Terminal can never become one.
pub fn package_index(name: &[u8]) -> Option<usize> {
    PACKAGES
        .iter()
        .position(|p| name.eq_ignore_ascii_case(p.id) || name.eq_ignore_ascii_case(p.file))
}

// ---- backup paths ----------------------------------------------------------------

fn name_char(b: u8) -> bool {
    b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_' || b == b'-'
}

/// Whether a FLOWDATA path may enter a backup at all.  New names in
/// Flow are 8.3, so the final name must be one (an existing LFN
/// file is skipped by name, never mangled into a second name);
/// parent folders may be the image's own DOCUMENTS, so they are
/// plain uppercase words that must still exist at restore time.
pub fn eligible_path(path: &[u8]) -> bool {
    if path.is_empty() || path.len() > MAX_BACKUP_PATH {
        return false;
    }
    let mut parts = [(&b""[..]); MAX_BACKUP_DEPTH + 1];
    let mut count = 0;
    for part in path.split(|&b| b == b'/') {
        if count >= parts.len() || part.is_empty() {
            return false;
        }
        parts[count] = part;
        count += 1;
    }
    if parts[0] == b"FLOWBAK" || parts[0] == b"FLOWPKG" || parts[0] == b"FLOWCA" || parts[0] == b"FLOWTRSH" {
        return false;
    }
    if path == b"FLOWACCT.DAT" || path == b"FLOWOS.CFG" {
        return false;
    }
    for parent in &parts[..count - 1] {
        if parent.len() > 12 || !parent.iter().all(|&b| name_char(b)) {
            return false;
        }
    }
    let name = parts[count - 1];
    let (stem, ext) = match name.iter().position(|&b| b == b'.') {
        Some(i) => (&name[..i], &name[i + 1..]),
        None => (name, &[][..]),
    };
    !stem.is_empty()
        && stem.len() <= 8
        && ext.len() <= 3
        && stem.iter().chain(ext).all(|&b| name_char(b))
        && ext != b"EXE"
        && ext != b"EFI"
        && ext != b"DLL"
}

// ---- the manifest ------------------------------------------------------------------
//
//   FLOWBAK 1
//   seq 3
//   created 2026-12-13_12:00:00
//   files 2 total 1234
//   file 0 100 <64 hex> HELLO.TXT
//   file 1 1134 <64 hex> DOCUMENTS/NOTES.TXT
//   end <64 hex: SHA-256 of every byte before this line>

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Entry {
    pub path: [u8; MAX_BACKUP_PATH],
    pub path_len: usize,
    pub size: u32,
    pub sha256: [u8; 32],
}

pub const NO_ENTRY: Entry = Entry {
    path: [0; MAX_BACKUP_PATH],
    path_len: 0,
    size: 0,
    sha256: [0; 32],
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Manifest {
    pub seq: u32,
    pub created: [u8; 24],
    pub created_len: usize,
    pub count: usize,
    pub total: u32,
    pub entries: [Entry; MAX_BACKUP_FILES],
}

pub const NO_MANIFEST: Manifest = Manifest {
    seq: 0,
    created: [0; 24],
    created_len: 0,
    count: 0,
    total: 0,
    entries: [NO_ENTRY; MAX_BACKUP_FILES],
};

const HEX: &[u8; 16] = b"0123456789abcdef";

fn push(out: &mut [u8], len: &mut usize, bytes: &[u8]) -> Option<()> {
    if *len + bytes.len() > out.len() {
        return None;
    }
    out[*len..*len + bytes.len()].copy_from_slice(bytes);
    *len += bytes.len();
    Some(())
}

fn push_num(out: &mut [u8], len: &mut usize, mut value: u64) -> Option<()> {
    let mut digits = [0u8; 20];
    let mut n = 0;
    loop {
        digits[n] = b'0' + (value % 10) as u8;
        n += 1;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    digits[..n].reverse();
    push(out, len, &digits[..n])
}

fn push_hash(out: &mut [u8], len: &mut usize, hash: &[u8; 32]) -> Option<()> {
    for &b in hash {
        push(out, len, &[HEX[(b >> 4) as usize], HEX[(b & 15) as usize]])?;
    }
    Some(())
}

/// The whole manifest, checksum line included.  `sha` is the
/// kernel's own SHA-256 (account.rs, boot-checked); taking it as a
/// parameter keeps this file free of kernel types for the host.
pub fn write_manifest(
    manifest: &Manifest,
    sha: fn(&[u8]) -> [u8; 32],
    out: &mut [u8],
) -> Option<usize> {
    if manifest.seq == 0
        || manifest.count == 0
        || manifest.count > MAX_BACKUP_FILES
        || manifest.total as usize > MAX_BACKUP_TOTAL
    {
        return None;
    }
    let mut len = 0;
    push(out, &mut len, b"FLOWBAK 1\nseq ")?;
    push_num(out, &mut len, manifest.seq as u64)?;
    push(out, &mut len, b"\ncreated ")?;
    push(out, &mut len, &manifest.created[..manifest.created_len])?;
    push(out, &mut len, b"\nfiles ")?;
    push_num(out, &mut len, manifest.count as u64)?;
    push(out, &mut len, b" total ")?;
    push_num(out, &mut len, manifest.total as u64)?;
    push(out, &mut len, b"\n")?;
    for (i, e) in manifest.entries[..manifest.count].iter().enumerate() {
        if !eligible_path(&e.path[..e.path_len]) || e.size as usize > MAX_BACKUP_FILE {
            return None;
        }
        push(out, &mut len, b"file ")?;
        push_num(out, &mut len, i as u64)?;
        push(out, &mut len, b" ")?;
        push_num(out, &mut len, e.size as u64)?;
        push(out, &mut len, b" ")?;
        push_hash(out, &mut len, &e.sha256)?;
        push(out, &mut len, b" ")?;
        push(out, &mut len, &e.path[..e.path_len])?;
        push(out, &mut len, b"\n")?;
    }
    let hash = sha(&out[..len]);
    push(out, &mut len, b"end ")?;
    push_hash(out, &mut len, &hash)?;
    push(out, &mut len, b"\n")?;
    Some(len)
}

fn parse_num(text: &[u8]) -> Option<u64> {
    if text.is_empty() || text.len() > 10 || (text.len() > 1 && text[0] == b'0') {
        return None;
    }
    let mut value = 0u64;
    for &b in text {
        if !b.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add((b - b'0') as u64)?;
    }
    Some(value)
}

fn parse_hash(text: &[u8]) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut hash = [0u8; 32];
    for (i, pair) in text.chunks(2).enumerate() {
        let digit = |b: u8| HEX.iter().position(|&h| h == b).map(|n| n as u8);
        hash[i] = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(hash)
}

/// Parse a manifest whole or refuse it whole: exact shape, bounded
/// counts, eligible unique paths, sizes that add up, and the
/// checksum over every byte before the last line.  A hand-edited
/// path (FLOWACCT.DAT, an .EXE, a deeper folder) dies here even
/// with a recomputed checksum, because eligibility is checked
/// again on the way in.
pub fn parse_manifest(bytes: &[u8], sha: fn(&[u8]) -> [u8; 32]) -> Result<Manifest, &'static str> {
    let bad = "backup manifest is damaged; nothing was restored";
    if bytes.is_empty() || bytes.len() > 4096 || !bytes.ends_with(b"\n") || bytes.contains(&b'\r') {
        return Err(bad);
    }
    let mut lines = [&b""[..]; MAX_BACKUP_FILES + 5];
    let mut count = 0;
    for line in bytes[..bytes.len() - 1].split(|&b| b == b'\n') {
        if count >= lines.len() || line.is_empty() {
            return Err(bad);
        }
        lines[count] = line;
        count += 1;
    }
    if count < 6 || lines[0] != b"FLOWBAK 1" {
        return Err(bad);
    }
    let mut manifest = NO_MANIFEST;
    manifest.seq = lines[1]
        .strip_prefix(b"seq ")
        .and_then(parse_num)
        .filter(|&n| n > 0 && n <= u32::MAX as u64)
        .ok_or(bad)? as u32;
    let created = lines[2].strip_prefix(b"created ").ok_or(bad)?;
    if created.is_empty()
        || created.len() > manifest.created.len()
        || !created
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b"-_:".contains(&b))
    {
        return Err(bad);
    }
    manifest.created[..created.len()].copy_from_slice(created);
    manifest.created_len = created.len();
    let head: [&[u8]; 4] = {
        let mut fields = [&b""[..]; 4];
        let mut n = 0;
        for f in lines[3].split(|&b| b == b' ') {
            if n >= 4 {
                return Err(bad);
            }
            fields[n] = f;
            n += 1;
        }
        if n != 4 {
            return Err(bad);
        }
        fields
    };
    if head[0] != b"files" || head[2] != b"total" {
        return Err(bad);
    }
    manifest.count = parse_num(head[1])
        .filter(|&n| n >= 1 && n <= MAX_BACKUP_FILES as u64)
        .ok_or(bad)? as usize;
    manifest.total = parse_num(head[3])
        .filter(|&n| n <= MAX_BACKUP_TOTAL as u64)
        .ok_or(bad)? as u32;
    if count != manifest.count + 5 {
        return Err(bad);
    }
    let mut total = 0u64;
    for i in 0..manifest.count {
        let mut fields = [&b""[..]; 5];
        let mut n = 0;
        for f in lines[4 + i].split(|&b| b == b' ') {
            if n >= 5 {
                return Err(bad);
            }
            fields[n] = f;
            n += 1;
        }
        if n != 5 || fields[0] != b"file" || parse_num(fields[1]) != Some(i as u64) {
            return Err(bad);
        }
        let size = parse_num(fields[2])
            .filter(|&n| n <= MAX_BACKUP_FILE as u64)
            .ok_or(bad)?;
        let path = fields[4];
        if !eligible_path(path)
            || manifest.entries[..i]
                .iter()
                .any(|e| &e.path[..e.path_len] == path)
        {
            return Err("backup manifest names a file Flow will not restore");
        }
        let mut entry = NO_ENTRY;
        entry.path[..path.len()].copy_from_slice(path);
        entry.path_len = path.len();
        entry.size = size as u32;
        entry.sha256 = parse_hash(fields[3]).ok_or(bad)?;
        manifest.entries[i] = entry;
        total += size;
    }
    if total != manifest.total as u64 {
        return Err(bad);
    }
    let end = lines[count - 1];
    let named = end.strip_prefix(b"end ").and_then(parse_hash).ok_or(bad)?;
    if sha(&bytes[..bytes.len() - end.len() - 1]) != named {
        return Err("backup manifest checksum does not match; nothing was restored");
    }
    Ok(manifest)
}
