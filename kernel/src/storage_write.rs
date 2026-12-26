//! Guarded FAT32 writing on the mounted data disk, NVMe or AHCI.
//! The one other door is `write_flowos_cfg`, for the installer's
//! just-copied, just-verified target FLOWDATA and that one file
//! name only; every guard below applies to it unchanged.
//!
//! The guard, before any sector moves: the volume must be the one this
//! driver mounted with the FLOWDATA label and FAT mirroring
//! on (see probe_fat), every sector written is checked against that
//! GPT partition's bounds, paths may not contain `.`, `..`, control
//! characters or FAT-forbidden characters, new names are plain
//! 8.3 or long/Arabic LFN up to 128 UTF-8 bytes with a minted
//! short alias (an in-place save still touches only its short
//! entry's cluster, size and timestamps, never its name), `.EXE`/`.EFI`/`.DLL` code is protected
//! outright (HELLO.EXE, BADPE.EXE and any DLL the loader may run included), the account verifier
//! FLOWACCT.DAT is reachable only through the fixed-name account
//! doors at the bottom (never Files, the Terminal or an EXE), the
//! Mozilla root store under FLOWCA/ is never written, deleted or
//! renamed here (roots.rs; its compiled-in hash guards a disk
//! changed elsewhere),
//! a directory is never
//! overwritten as a file, and a whole folder moves, copies or is
//! deleted only through the bounded checked tree plan below.  The
//! local Store has the same shape of exception: six fixed root
//! names by catalogue index (never a path), an install that
//! refuses a taken name, and a caller that has already hashed
//! the package against the compiled-in catalogue (vault.rs).
//!
//! A save is ordered so a failure cannot corrupt what was there: the
//! new data goes to freshly allocated clusters first, the FAT chain
//! is written to every FAT copy, only then does the directory entry
//! point at it, and the old chain is freed last.  Shrinking and
//! growing are the same path, so clusters are always released.
//! FSInfo free counts are recomputed from the FAT itself, and every
//! operation ends in a transport flush (NVMe Flush or FLUSH CACHE
//! EXT) before it reports success.
//!
//! Rename is metadata only: a file or a checked folder may move
//! between folders, always to a free name (8.3 or long/Arabic)
//! and never over an existing entry.  The cluster chain, size,
//! attributes and timestamps are not copied or rewritten, so a
//! file larger than the 2 MiB write limit renames just as well.
//! Renaming to 8.3 removes the LFN entries; renaming to a long
//! name writes new pieces over a kept or minted alias.
//!
//! One more fixed door, the screenshot: the desktop's whole screen
//! as an uncompressed BMP under the first free SHOTnnnn.BMP name at
//! the root, bounded by its cluster table, never a caller's path
//! and never over an existing name.  Deleting one freed the chain
//! in chunks after checking it whole, because a picture outgrew
//! the old 1024-cluster table the day it existed.
//!
//! The trash is one more fixed door, at the bottom: FLOWTRSH at
//! the root, at most 32 files, each a metadata-only rename to a
//! numbered name beside a small record of where it came from, so
//! a screenshot larger than the generic write limit trashes and
//! restores without a byte of it being copied.  The generic doors
//! neither list, read nor write the folder; restore refuses a
//! taken name or a vanished folder instead of replacing or
//! guessing, and permanent deletion and
//! emptying are the caller's confirmed choice, never a side
//! effect.  There is no journal here either: the record is written
//! before the file moves and removed after it leaves, so a power
//! cut can leave a record with no file, which listing ignores,
//! rather than a file with no way home, which listing refuses.
//!
//! Honest limits: files up to 2 MiB per generic write (the
//! screenshot door above is the one larger, fixed-name exception),
//! new names up to 128 UTF-8 bytes (FAT's 255 UTF-16 units are
//! not carried whole; a longer foreign name reads by its alias),
//! a folder tree of at most 128 entries (16 MiB copied, no
//! protected code inside, folders never to the trash), one
//! directory scan holds at most the entry it was asked for (chains are
//! bounded), and there is no journal -- a power cut mid-save can leak
//! clusters, though the ordering above keeps the old file intact until
//! the entry flips.  A cross-folder file move writes the new entry
//! before deleting the old one, so a power cut between them can leave
//! two names for one chain rather than losing the file.

use super::*;
use crate::rtc;

const MAX_FILE: usize = 2 * 1024 * 1024;
// Only the native recorder's fixed-name, create-only door may use this
// larger whole-file cap. It buffers the capture in RAM until save so a
// cancellation never creates a recording or partially written file.
const MAX_RECORD_FILE: usize = crate::screen_record::CAPACITY;
/// The streamed door's bound: one Win32 file handle may grow a
/// file to 32 MiB, written and read in bounded chunks at an
/// offset, never as one whole-file snapshot.  The generic
/// whole-file writer above keeps its 2 MiB bound for Files, the
/// editor and the shell, whose callers really do hold the bytes.
pub const MAX_STREAM_FILE: usize = 32 * 1024 * 1024;
/// The screenshot door's own bound: clusters in one chain, held in
/// a static table.  At this image's 1 KiB clusters that is 16 MiB
/// (a 1280x800 BMP is under 3 MiB); a screen whose BMP needs more
/// is refused by name, never truncated into a smaller picture.
const MAX_SCREENSHOT_CLUSTERS: usize = 16 * 1024;

/// Which door a write or delete came through.  Normal is Files,
/// the Terminal, the editor, the shell and an EXE: `.EXE`/`.EFI`/`.DLL`
/// and the account verifier are protected outright.  Account and
/// Store exist only behind the fixed-name functions at the bottom
/// of this file -- a caller chooses an index into a list written
/// here, never a path -- and every other guard (FLOWDATA only,
/// inside the GPT partition, 2 MiB, new clusters before the entry
/// flips, flush before success) is the same code for all three.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Door {
    Normal,
    // Same narrow permissions as Normal, but creates a new name only.
    NewFile,
    // The recorder chooses one of 999 fixed root AVI names, never an external path.
    Recording,
    Account,
    Store,
    /// The trash doors at the bottom of this file only: fixed
    /// FLOWTRSH names by item number, never a caller's trash path.
    Trash,
}
const EOC: u32 = 0x0fff_ffff;
type Done = Result<(), &'static str>;

#[derive(Clone, Copy)]
struct Slot {
    lba: u64,
    offset: usize,
    cluster: u32,
}

#[derive(Clone, Copy)]
struct Raw {
    slot: Slot,
    lfn: [Slot; 20],
    lfn_count: usize,
    attributes: u8,
    cluster: u32,
    short: [u8; 11],
    /// The display name whole (long name decoded, or the short
    /// alias), so tree plans and guards judge the real name.
    name: [u8; MAX_NAME],
    name_len: usize,
}

struct Scan {
    found: Option<Raw>,
    free: Option<Slot>, // a deleted (0xE5) slot
    /// The longest run of deleted slots, for a long name's
    /// pieces plus its short entry (at most eleven slots).
    free_run: [Slot; 11],
    free_run_len: usize,
    end: Option<Slot>, // the 0x00 end marker
    last_cluster: u32,
}

const NO_SLOT: Slot = Slot {
    lba: 0,
    offset: 0,
    cluster: 0,
};

// ---- names and paths -----------------------------------------------------------

fn parse_83(name: &[u8]) -> Option<[u8; 11]> {
    let (stem, ext) = match name.iter().position(|&b| b == b'.') {
        Some(i) => (&name[..i], &name[i + 1..]),
        None => (name, &[][..]),
    };
    if stem.is_empty() || stem.len() > 8 || ext.len() > 3 || ext.contains(&b'.') {
        return None;
    }
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b"$%'-_@~`!(){}^#&".contains(&b);
    if !stem.iter().chain(ext).all(|&b| allowed(b)) {
        return None;
    }
    let mut short = [b' '; 11];
    for (i, &b) in stem.iter().enumerate() {
        short[i] = b.to_ascii_uppercase();
    }
    for (i, &b) in ext.iter().enumerate() {
        short[8 + i] = b.to_ascii_uppercase();
    }
    // DOS device names are not files, whatever the extension says.
    let stem_upper = &short[..8];
    let reserved: [&[u8]; 7] = [
        b"CON     ",
        b"PRN     ",
        b"AUX     ",
        b"NUL     ",
        b"COM1    ",
        b"LPT1    ",
        b"CLOCK$  ",
    ];
    if reserved.contains(&stem_upper)
        || ((stem_upper.starts_with(b"COM") || stem_upper.starts_with(b"LPT"))
            && stem_upper[3].is_ascii_digit()
            && stem_upper[4] == b' ')
    {
        return None;
    }
    Some(short)
}

fn format_83(short: &[u8; 11], out: &mut [u8; 12]) -> usize {
    let stem = short[..8]
        .iter()
        .rposition(|&b| b != b' ')
        .map_or(0, |i| i + 1);
    out[..stem].copy_from_slice(&short[..stem]);
    let ext = short[8..]
        .iter()
        .rposition(|&b| b != b' ')
        .map_or(0, |i| i + 1);
    if ext == 0 {
        return stem;
    }
    out[stem] = b'.';
    out[stem + 1..stem + 1 + ext].copy_from_slice(&short[8..8 + ext]);
    stem + 1 + ext
}

/// Split and validate a path. Returns component ranges; the root
/// itself (no components) is never a valid target.
fn split_path(path: &[u8]) -> Result<([(usize, usize); 8], usize), &'static str> {
    let mut parts = [(0, 0); 8];
    let mut count = 0;
    let mut at = 0;
    while at < path.len() {
        while at < path.len() && (path[at] == b'/' || path[at] == b'\\') {
            at += 1;
        }
        let start = at;
        while at < path.len() && path[at] != b'/' && path[at] != b'\\' {
            at += 1;
        }
        if start == at {
            break;
        }
        let part = &path[start..at];
        if part.len() > MAX_NAME {
            return Err("that name is longer than 128 bytes; nothing written");
        }
        if part == b"." || part == b".." {
            return Err("'.' and '..' are not allowed");
        }
        if part
            .iter()
            .any(|&b| b < 0x20 || b == 0x7f || b"<>:\\\"|?*".contains(&b))
        {
            return Err("that name has characters FAT forbids");
        }
        if count == parts.len() {
            return Err("path is too deep");
        }
        parts[count] = (start, at);
        count += 1;
    }
    if count == 0 {
        return Err("the root folder is not a file");
    }
    Ok((parts, count))
}

/// The verifier's short entry, so an LFN alias planted from another
/// system does not become a second name the generic doors accept.
fn account_short(short: &[u8; 11]) -> bool {
    short == b"FLOWACCTDAT"
}

fn protected(name: &[u8], short: Option<&[u8; 11]>) -> bool {
    let upper_ends = |suffix: &[u8]| {
        name.len() >= suffix.len() && name[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
    };
    upper_ends(b".EXE")
        || upper_ends(b".EFI")
        || upper_ends(b".DLL")
        || short.is_some_and(|s| &s[8..11] == b"EXE" || &s[8..11] == b"EFI" || &s[8..11] == b"DLL")
}

/// A new name Flow will write whole: at most 128 UTF-8 bytes,
/// well-formed UTF-8, no control or FAT-forbidden character, no
/// trailing dot or space (FAT would silently drop them), not
/// `.`/`..`, and no DOS device stem.  Anything else is refused
/// by name, never shortened into a different name.
pub fn validate_new_name(name: &[u8]) -> Result<(), &'static str> {
    if name.is_empty() || name.len() > MAX_NAME {
        return Err("that name is longer than 128 bytes; nothing written");
    }
    if name == b"." || name == b".."
        || name.iter().all(|&b| b == b'.')
        || name.last().is_some_and(|&b| b == b'.' || b == b' ')
    {
        return Err("that name has characters FAT forbids");
    }
    let mut at = 0;
    while at < name.len() {
        let Some((scalar, len)) = utf8_scalar(name, at) else {
            return Err("that name is not well-formed UTF-8; nothing written");
        };
        if scalar < 0x20
            || scalar == 0x7f
            || matches!(scalar, 0x22 | 0x2a | 0x2f | 0x3a | 0x3c | 0x3e | 0x3f | 0x5c | 0x7c)
        {
            return Err("that name has characters FAT forbids");
        }
        at += len;
    }
    // DOS device names are not files, whatever follows the dot.
    let stem_end = name.iter().position(|&b| b == b'.').unwrap_or(name.len());
    let stem = &name[..stem_end];
    let mut upper = [0u8; 8];
    if stem.len() <= upper.len() && stem.iter().all(|b| b.is_ascii()) {
        for (i, &b) in stem.iter().enumerate() {
            upper[i] = b.to_ascii_uppercase();
        }
        let stem = &upper[..stem.len()];
        if matches!(stem, b"CON" | b"PRN" | b"AUX" | b"NUL" | b"CLOCK$")
            || (stem.len() == 4
                && (stem.starts_with(b"COM") || stem.starts_with(b"LPT"))
                && stem[3].is_ascii_digit()
                && stem[3] != b'0')
        {
            return Err("that is a DOS device name, not a file name");
        }
    }
    Ok(())
}

/// The protected root places under either spelling, with the
/// one fixed door that may name its own place exactly.
fn guard_root_places(path: &[u8], door: Door) -> Done {
    if !root_place_protected(path, true) {
        return Ok(());
    }
    let own = match door {
        Door::Trash => is_trash_path(path),
        Door::Account => is_account_path(path),
        _ => false,
    };
    if own {
        Ok(())
    } else {
        Err("protected: that place is never written here")
    }
}

/// The long-name pieces for `name` over `short`, in disk order
/// (last piece first, flagged), and how many there are.  The
/// name was validated whole first; UTF-16 units, surrogate
/// pairs included, then the NUL and 0xffff padding FAT asks.
fn lfn_entries(name: &[u8], short: &[u8; 11]) -> ([[u8; 32]; 10], usize) {
    let mut units = [0u16; MAX_NAME];
    let mut count = 0usize;
    let mut at = 0;
    while at < name.len() {
        let (scalar, len) = utf8_scalar(name, at).unwrap_or((0xfffd, 1));
        if scalar < 0x1_0000 {
            units[count] = scalar as u16;
            count += 1;
        } else {
            let v = scalar - 0x1_0000;
            units[count] = 0xd800 + (v >> 10) as u16;
            units[count + 1] = 0xdc00 + (v & 0x3ff) as u16;
            count += 2;
        }
        at += len;
    }
    let pieces = (count + 1).div_ceil(13);
    let checksum = lfn_checksum(short);
    let offsets = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
    let mut out = [[0u8; 32]; 10];
    for piece in 0..pieces {
        let sequence = pieces - piece;
        let e = &mut out[piece];
        e[0] = sequence as u8 | if piece == 0 { 0x40 } else { 0 };
        e[11] = 0x0f;
        e[13] = checksum;
        for (i, offset) in offsets.iter().enumerate() {
            let index = (sequence - 1) * 13 + i;
            let unit = if index < count {
                units[index]
            } else if index == count {
                0
            } else {
                0xffff
            };
            e[*offset..*offset + 2].copy_from_slice(&unit.to_le_bytes());
        }
    }
    (out, pieces)
}

// ---- the writer ------------------------------------------------------------------

impl State {
    fn cluster_lba(&self, cluster: u32) -> u64 {
        self.fat.data_start + (cluster as u64 - 2) * self.fat.sectors_per_cluster
    }

    fn cluster_bytes(&self) -> usize {
        (self.fat.sectors_per_cluster * SECTOR) as usize
    }

    fn valid_cluster(&self, cluster: u32) -> bool {
        cluster >= 2 && cluster < self.fat.clusters + 2
    }

    fn read_sector(&self, lba: u64) -> Result<[u8; 512], &'static str> {
        if !self.disk.read_sectors(lba, 1) {
            return Err("disk read failed");
        }
        let mut sector = [0u8; 512];
        sector.copy_from_slice(self.disk.dma_bytes(0, 512));
        Ok(sector)
    }

    /// The one door every write goes through: writable FLOWDATA
    /// volume, and the whole range inside its GPT partition.
    fn write_checked(&self, lba: u64, count: u64, data: &[u8]) -> Done {
        let start = self.fat.partition_start;
        if !self.fat.writable
            || lba < start
            || lba
                .checked_add(count)
                .is_none_or(|e| e > start + self.fat.total_sectors)
        {
            return Err("refused: outside the FLOWDATA partition");
        }
        if !self.disk.write_sectors(lba, count, data) {
            return Err("disk write failed");
        }
        Ok(())
    }

    fn fat_get(&self, cluster: u32) -> Result<u32, &'static str> {
        self.fat_value(cluster).ok_or("disk read failed")
    }

    /// Set one FAT entry in every FAT copy, preserving the top bits.
    fn fat_set(&self, cluster: u32, value: u32) -> Done {
        invalidate_fat_cache();
        let offset = cluster as u64 * 4;
        for copy in 0..self.fat.fat_count {
            let lba = self.fat.fat_start + copy * self.fat.fat_size + offset / SECTOR;
            let mut sector = self.read_sector(lba)?;
            let at = (offset % SECTOR) as usize;
            let kept = le32(&sector, at) & 0xf000_0000;
            sector[at..at + 4].copy_from_slice(&(kept | value & 0x0fff_ffff).to_le_bytes());
            self.write_checked(lba, 1, &sector)?;
        }
        Ok(())
    }

    /// Set many FAT entries, one read and one write per FAT sector
    /// a run of the list touches, in every copy, preserving the top
    /// bits -- `fat_set` a cluster at a time would make a screenshot
    /// of three thousand clusters twelve thousand disk commands for
    /// its chain alone.  A list that revisits a sector later simply
    /// reads it again, so the order need not be sorted.
    fn fat_set_many(&self, clusters: &[u32], value: impl Fn(usize) -> u32) -> Done {
        invalidate_fat_cache();
        let mut at = 0;
        while at < clusters.len() {
            let sector = clusters[at] as u64 * 4 / SECTOR;
            let mut end = at + 1;
            while end < clusters.len() && clusters[end] as u64 * 4 / SECTOR == sector {
                end += 1;
            }
            for copy in 0..self.fat.fat_count {
                let lba = self.fat.fat_start + copy * self.fat.fat_size + sector;
                let mut bytes = self.read_sector(lba)?;
                for i in at..end {
                    let offset = (clusters[i] as u64 * 4 % SECTOR) as usize;
                    let kept = le32(&bytes, offset) & 0xf000_0000;
                    bytes[offset..offset + 4]
                        .copy_from_slice(&(kept | value(i) & 0x0fff_ffff).to_le_bytes());
                }
                self.write_checked(lba, 1, &bytes)?;
            }
            at = end;
        }
        Ok(())
    }

    /// A whole chain checked without holding it: every cluster
    /// valid, an end marker reached, and no more steps than the
    /// volume has clusters, so a cycle is a refusal and not a hang.
    fn check_chain(&self, first: u32) -> Done {
        let mut cluster = first;
        for _ in 0..=self.fat.clusters {
            if !self.valid_cluster(cluster) {
                return Err("corrupt cluster chain, refusing");
            }
            let next = self.fat_get(cluster)?;
            if next >= 0x0fff_fff8 {
                return Ok(());
            }
            cluster = next;
        }
        Err("corrupt cluster chain, refusing")
    }

    fn free_chain(&self, first: u32) -> Done {
        if first == 0 {
            return Ok(());
        }
        // Checked whole first, then freed in chunks: the old table
        // held 1024 clusters, which a screenshot outgrew the day it
        // existed, and a delete must never mark the entry gone and
        // then discover the chain was too large to free.
        self.check_chain(first)?;
        let mut cluster = first;
        loop {
            let mut chunk = [0u32; 1024];
            let mut count = 0;
            let mut next = 0;
            while count < chunk.len() {
                chunk[count] = cluster;
                count += 1;
                next = self.fat_get(cluster)?;
                if next >= 0x0fff_fff8 {
                    break;
                }
                cluster = next;
            }
            self.fat_set_many(&chunk[..count], |_| 0)?;
            if next >= 0x0fff_fff8 {
                return Ok(());
            }
        }
    }

    /// First-fit free clusters, read a FAT sector at a time. Nothing
    /// is marked used here; the caller writes data, then the chain.
    fn allocate(&self, wanted: usize, out: &mut [u32]) -> Done {
        let mut found = 0;
        let mut cluster = 2u32;
        while found < wanted {
            if cluster >= self.fat.clusters + 2 {
                return Err("the disk is full");
            }
            let offset = cluster as u64 * 4;
            let sector = self.read_sector(self.fat.fat_start + offset / SECTOR)?;
            while found < wanted && cluster < self.fat.clusters + 2 {
                let at = (cluster as u64 * 4 % SECTOR) as usize;
                if cluster as u64 * 4 / SECTOR != offset / SECTOR {
                    break;
                }
                if le32(&sector, at) & 0x0fff_ffff == 0 {
                    out[found] = cluster;
                    found += 1;
                }
                cluster += 1;
            }
        }
        Ok(())
    }

    /// Scan one directory for one name (long name whole, or its
    /// short alias), also remembering where a new entry could
    /// go: the longest deleted run, and the end marker.  A long
    /// name is believed only whole -- sequence order, the
    /// last-piece flag, one checksum, the short entry's own
    /// checksum, well-formed UTF-16 -- exactly as the reader
    /// believes it; anything less is the short alias alone.
    fn scan_dir(&self, first: u32, wanted: &[u8]) -> Result<Scan, &'static str> {
        let mut scan = Scan {
            found: None,
            free: None,
            free_run: [NO_SLOT; 11],
            free_run_len: 0,
            end: None,
            last_cluster: first,
        };
        let mut cluster = first;
        let mut long = [0u16; MAX_NAME];
        let mut long_checksum = 0u8;
        let mut long_next = 0usize;
        let mut long_ok = false;
        let mut lfn = [NO_SLOT; 20];
        let mut lfn_count = 0usize;
        let mut run = [NO_SLOT; 11];
        let mut run_len = 0usize;
        for _ in 0..1024 {
            if !self.valid_cluster(cluster) {
                return Err("corrupt directory chain, refusing");
            }
            scan.last_cluster = cluster;
            for s in 0..self.fat.sectors_per_cluster {
                let lba = self.cluster_lba(cluster) + s;
                let sector = self.read_sector(lba)?;
                for offset in (0..512).step_by(32) {
                    let e = &sector[offset..offset + 32];
                    let slot = Slot {
                        lba,
                        offset,
                        cluster,
                    };
                    if e[0] == 0 {
                        scan.end = Some(slot);
                        return Ok(scan);
                    }
                    if e[0] == 0xe5 {
                        if scan.free.is_none() {
                            scan.free = Some(slot);
                        }
                        if run_len < run.len() {
                            run[run_len] = slot;
                            run_len += 1;
                        }
                        if run_len > scan.free_run_len {
                            scan.free_run = run;
                            scan.free_run_len = run_len;
                        }
                        long_next = 0;
                        long_ok = false;
                        lfn_count = 0;
                        continue;
                    }
                    run_len = 0;
                    if e[11] == 0x0f {
                        let sequence = (e[0] & 0x1f) as usize;
                        if e[0] & 0x40 != 0 {
                            long = [0; MAX_NAME];
                            long_checksum = e[13];
                            long_next = sequence;
                            long_ok = (1..=10).contains(&sequence)
                                && e[12] == 0
                                && le16(e, 26) == 0;
                            lfn_count = 0;
                        }
                        if lfn_count < lfn.len() {
                            lfn[lfn_count] = slot;
                            lfn_count += 1;
                        }
                        if long_ok
                            && sequence == long_next
                            && sequence >= 1
                            && e[13] == long_checksum
                            && e[12] == 0
                            && le16(e, 26) == 0
                        {
                            let base = (sequence - 1) * 13;
                            for (i, at) in [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30]
                                .iter()
                                .enumerate()
                            {
                                if base + i < long.len() {
                                    long[base + i] = le16(e, *at);
                                } else if le16(e, *at) != 0 && le16(e, *at) != 0xffff {
                                    long_ok = false;
                                }
                            }
                            long_next = sequence - 1;
                        } else {
                            long_ok = false;
                            long_next = 0;
                        }
                        continue;
                    }
                    if e[11] & 0x08 != 0 {
                        long_next = 0;
                        long_ok = false;
                        lfn_count = 0;
                        continue; // volume label
                    }
                    let mut short = [0u8; 11];
                    short.copy_from_slice(&e[..11]);
                    let mut plain = [0u8; 12];
                    let plain_len = format_83(&short, &mut plain);
                    // The display name: the long name decoded
                    // whole, or the short alias.
                    let mut display = [0u8; MAX_NAME];
                    let mut display_len = 0usize;
                    let mut decoded = false;
                    if long_ok && long_next == 0 && lfn_checksum(&short) == long_checksum {
                        let units = long
                            .iter()
                            .position(|&u| u == 0)
                            .unwrap_or(long.len());
                        let mut at = 0usize;
                        decoded = units > 0;
                        while decoded && at < units {
                            let unit = long[at] as u32;
                            let scalar = if (0xd800..0xdc00).contains(&unit) {
                                if at + 1 >= units
                                    || !(0xdc00..0xe000).contains(&(long[at + 1] as u32))
                                {
                                    decoded = false;
                                    break;
                                }
                                at += 1;
                                0x1_0000 + ((unit - 0xd800) << 10)
                                    + (long[at] as u32 - 0xdc00)
                            } else if (0xdc00..0xe000).contains(&unit) {
                                decoded = false;
                                break;
                            } else {
                                unit
                            };
                            if scalar < 0x20
                                || scalar == 0x7f
                                || matches!(scalar, 0x22 | 0x2a | 0x2f | 0x3a | 0x3c
                                    | 0x3e | 0x3f | 0x5c | 0x7c)
                            {
                                decoded = false;
                                break;
                            }
                            let n = utf8_encode(scalar, &mut display[display_len..]);
                            if n == 0 {
                                decoded = false;
                                break;
                            }
                            display_len += n;
                            at += 1;
                        }
                    }
                    if !decoded {
                        display[..plain_len].copy_from_slice(&plain[..plain_len]);
                        display_len = plain_len;
                    }
                    let matches = name_eq(&plain[..plain_len], wanted)
                        || name_eq(&display[..display_len], wanted)
                        || parse_83(wanted).is_some_and(|p| p == short);
                    if matches && scan.found.is_none() {
                        scan.found = Some(Raw {
                            slot,
                            lfn,
                            lfn_count,
                            attributes: e[11],
                            cluster: ((le16(e, 20) as u32) << 16) | le16(e, 26) as u32,
                            short,
                            name: display,
                            name_len: display_len,
                        });
                    }
                    long_next = 0;
                    long_ok = false;
                    lfn_count = 0;
                }
            }
            let next = self.fat_get(cluster)?;
            if next >= 0x0fff_fff8 {
                return Ok(scan);
            }
            cluster = next;
        }
        Err("directory chain is too long, refusing")
    }

    /// Resolve all but the last component; returns the parent
    /// directory cluster and the final name.
    fn parent_of<'a>(
        &self,
        path: &'a [u8],
        parts: &[(usize, usize); 8],
        count: usize,
    ) -> Result<(u32, &'a [u8]), &'static str> {
        let mut cluster = self.fat.root_cluster;
        for &(a, b) in &parts[..count - 1] {
            let entry = self
                .scan_dir(cluster, &path[a..b])?
                .found
                .ok_or("a folder in that path does not exist")?;
            if entry.attributes & 0x10 == 0 {
                return Err("a folder in that path is a file");
            }
            cluster = entry.cluster;
        }
        let (a, b) = parts[count - 1];
        Ok((cluster, &path[a..b]))
    }

    /// Where a new entry goes: a deleted slot, the end marker, or a
    /// freshly linked directory cluster.
    fn entry_slot(&self, scan: &Scan) -> Result<Slot, &'static str> {
        if let Some(slot) = scan.free {
            return Ok(slot);
        }
        if let Some(slot) = scan.end {
            return Ok(slot);
        }
        let mut fresh = [0u32; 1];
        self.allocate(1, &mut fresh)?;
        let cluster = fresh[0];
        self.write_checked(self.cluster_lba(cluster), self.fat.sectors_per_cluster, &[])?;
        self.fat_set(cluster, EOC)?;
        self.fat_set(scan.last_cluster, cluster)?;
        Ok(Slot {
            lba: self.cluster_lba(cluster),
            offset: 0,
            cluster,
        })
    }

    fn put_entry(&self, slot: Slot, entry: &[u8; 32], was_end: bool) -> Done {
        let mut sector = self.read_sector(slot.lba)?;
        sector[slot.offset..slot.offset + 32].copy_from_slice(entry);
        if was_end {
            // Nothing valid followed the end marker; make that true
            // on disk too, in this sector and the rest of the cluster.
            sector[slot.offset + 32..].fill(0);
        }
        self.write_checked(slot.lba, 1, &sector)?;
        if was_end {
            let first = self.cluster_lba(slot.cluster);
            for lba in slot.lba + 1..first + self.fat.sectors_per_cluster {
                self.write_checked(lba, 1, &[])?;
            }
            let next = self.fat_get(slot.cluster)?;
            if self.valid_cluster(next) {
                self.write_checked(self.cluster_lba(next), 1, &[])?;
            }
        }
        Ok(())
    }

    /// A free short alias for a long name in one folder, the
    /// way Windows mints one: cleaned stem, `~n`, cleaned
    /// extension -- except a protected extension is never
    /// minted, so `evil.exee` cannot hide an `.EXE` alias, and
    /// the account alias is never minted either.  Every
    /// candidate is checked against the folder's display names
    /// and aliases both, so it collides with neither.
    fn alias_for(&self, parent: u32, name: &[u8]) -> Result<[u8; 11], &'static str> {
        let (stem, ext) = match name.iter().rposition(|&b| b == b'.') {
            Some(i) if i > 0 && i + 1 < name.len() => (&name[..i], &name[i + 1..]),
            _ => (name, &[][..]),
        };
        let clean = |bytes: &[u8], out: &mut [u8]| -> usize {
            let mut n = 0;
            for &b in bytes {
                if n >= out.len() {
                    break;
                }
                if b.is_ascii_alphanumeric() || b"$%'-_@~`!(){}^#&".contains(&b) {
                    out[n] = b.to_ascii_uppercase();
                    n += 1;
                }
            }
            n
        };
        let mut stem_clean = [0u8; 32];
        let mut stem_len = clean(stem, &mut stem_clean);
        if stem_len == 0 {
            stem_clean[..4].copy_from_slice(b"FLOW");
            stem_len = 4;
        }
        let mut ext_clean = [0u8; 3];
        let mut ext_len = clean(ext, &mut ext_clean);
        if matches!(&ext_clean[..ext_len], b"EXE" | b"EFI" | b"DLL") {
            ext_len = 0;
        }
        for n in 1..=9999u32 {
            let digits = if n < 10 {
                1
            } else if n < 100 {
                2
            } else if n < 1000 {
                3
            } else {
                4
            };
            let keep = (8 - 1 - digits).min(stem_len);
            let mut candidate = [0u8; 12];
            let mut at = 0;
            candidate[..keep].copy_from_slice(&stem_clean[..keep]);
            at += keep;
            candidate[at] = b'~';
            at += 1;
            let mut divisor = 10u32.pow(digits as u32 - 1);
            while divisor > 0 {
                candidate[at] = b'0' + (n / divisor % 10) as u8;
                at += 1;
                divisor /= 10;
            }
            if ext_len > 0 {
                candidate[at] = b'.';
                at += 1;
                candidate[at..at + ext_len].copy_from_slice(&ext_clean[..ext_len]);
                at += ext_len;
            }
            let Some(short) = parse_83(&candidate[..at]) else {
                continue;
            };
            if account_short(&short) {
                continue;
            }
            if self.scan_dir(parent, &candidate[..at])?.found.is_none() {
                return Ok(short);
            }
        }
        Err("no free short alias for that long name; nothing written")
    }

    /// The short name a new entry gets, and whether a long
    /// name rides over it: plain 8.3 stays exactly as it always
    /// was, anything else gets a minted alias and LFN pieces.
    fn new_short(&self, parent: u32, name: &[u8]) -> Result<([u8; 11], bool), &'static str> {
        validate_new_name(name)?;
        match parse_83(name) {
            Some(short) => Ok((short, false)),
            None => Ok((self.alias_for(parent, name)?, true)),
        }
    }

    /// Contiguous slots for `needed` entries (LFN pieces plus
    /// the short entry): a deleted run that fits, else the end
    /// marker onward, linking a fresh directory cluster when
    /// the chain runs out.  Reserving comes before data
    /// allocation, so data can never take a directory cluster
    /// the entry is about to need.  The second value says the
    /// slots began at the end marker (or a fresh cluster), so
    /// the tail after them must be zeroed into a new end.
    fn entry_slots(
        &self,
        scan: &Scan,
        needed: usize,
    ) -> Result<([Slot; 11], bool), &'static str> {
        let mut slots = [NO_SLOT; 11];
        if needed == 1 {
            slots[0] = self.entry_slot(scan)?;
            let was_end = scan.free.is_none()
                && scan
                    .end
                    .is_some_and(|e| e.lba == slots[0].lba && e.offset == slots[0].offset);
            return Ok((slots, was_end || scan.end.is_none() && scan.free.is_none()));
        }
        if scan.free_run_len >= needed {
            slots[..needed].copy_from_slice(&scan.free_run[..needed]);
            return Ok((slots, false));
        }
        let mut current = match scan.end {
            Some(slot) => slot,
            None => {
                let mut fresh = [0u32; 1];
                self.allocate(1, &mut fresh)?;
                let cluster = fresh[0];
                self.write_checked(
                    self.cluster_lba(cluster),
                    self.fat.sectors_per_cluster,
                    &[],
                )?;
                self.fat_set(cluster, EOC)?;
                self.fat_set(scan.last_cluster, cluster)?;
                Slot {
                    lba: self.cluster_lba(cluster),
                    offset: 0,
                    cluster,
                }
            }
        };
        for i in 0..needed {
            slots[i] = current;
            if i + 1 == needed {
                break;
            }
            if current.offset + 32 < 512 {
                current.offset += 32;
            } else if current.lba + 1
                < self.cluster_lba(current.cluster) + self.fat.sectors_per_cluster
            {
                current.lba += 1;
                current.offset = 0;
            } else {
                let next = self.fat_get(current.cluster)?;
                let cluster = if self.valid_cluster(next) {
                    next
                } else {
                    let mut fresh = [0u32; 1];
                    self.allocate(1, &mut fresh)?;
                    let cluster = fresh[0];
                    self.write_checked(
                        self.cluster_lba(cluster),
                        self.fat.sectors_per_cluster,
                        &[],
                    )?;
                    self.fat_set(cluster, EOC)?;
                    self.fat_set(current.cluster, cluster)?;
                    cluster
                };
                current = Slot {
                    lba: self.cluster_lba(cluster),
                    offset: 0,
                    cluster,
                };
            }
        }
        Ok((slots, true))
    }

    /// Write contiguous entries, LFN pieces first and the
    /// short entry last, so a stop halfway leaves orphan
    /// pieces rather than a file with a wrong name.  At the
    /// end marker the tail is zeroed into a fresh end, in the
    /// last sector, the rest of its cluster, and the first
    /// sector of any cluster after it.
    fn put_entries(&self, slots: &[Slot], entries: &[[u8; 32]], was_end: bool) -> Done {
        for (slot, entry) in slots.iter().zip(entries.iter()) {
            let mut sector = self.read_sector(slot.lba)?;
            sector[slot.offset..slot.offset + 32].copy_from_slice(entry);
            self.write_checked(slot.lba, 1, &sector)?;
        }
        if was_end {
            if let Some(slot) = slots.get(entries.len() - 1) {
                let mut sector = self.read_sector(slot.lba)?;
                sector[slot.offset + 32..].fill(0);
                self.write_checked(slot.lba, 1, &sector)?;
                let first = self.cluster_lba(slot.cluster);
                for lba in slot.lba + 1..first + self.fat.sectors_per_cluster {
                    self.write_checked(lba, 1, &[])?;
                }
                let next = self.fat_get(slot.cluster)?;
                if self.valid_cluster(next) {
                    self.write_checked(self.cluster_lba(next), 1, &[])?;
                }
            }
        }
        Ok(())
    }

    /// FSInfo free count and next-free, recomputed from the FAT so
    /// they cannot drift from the truth. Backup copy too, when valid.
    fn update_fsinfo(&self) -> Done {
        if self.fat.fsinfo == 0 {
            return Ok(());
        }
        let (mut free, mut next_free) = (0u32, 2u32);
        let mut cluster = 2u32;
        while cluster < self.fat.clusters + 2 {
            let offset = cluster as u64 * 4;
            let sector = self.read_sector(self.fat.fat_start + offset / SECTOR)?;
            while cluster < self.fat.clusters + 2 && cluster as u64 * 4 / SECTOR == offset / SECTOR
            {
                if le32(&sector, (cluster as u64 * 4 % SECTOR) as usize) & 0x0fff_ffff == 0 {
                    if free == 0 {
                        next_free = cluster;
                    }
                    free += 1;
                }
                cluster += 1;
            }
        }
        let mut targets = [self.fat.fsinfo, 0];
        if self.fat.backup_boot > 0 {
            targets[1] = self.fat.backup_boot + 1;
        }
        for relative in targets {
            if relative == 0 {
                continue;
            }
            let lba = self.fat.partition_start + relative;
            let mut sector = self.read_sector(lba)?;
            if le32(&sector, 0) != 0x4161_5252 || le32(&sector, 484) != 0x6141_7272 {
                continue;
            }
            sector[488..492].copy_from_slice(&free.to_le_bytes());
            sector[492..496].copy_from_slice(&next_free.to_le_bytes());
            self.write_checked(lba, 1, &sector)?;
        }
        Ok(())
    }

    fn finish(&self) -> Done {
        self.update_fsinfo()?;
        if !self.disk.flush() {
            return Err("disk flush failed");
        }
        Ok(())
    }

    fn write_file_inner(&self, path: &[u8], data: &[u8], door: Door) -> Done {
        if is_trash_path(path) != (door == Door::Trash) {
            return Err("protected: the trash is only reached through the trash itself");
        }
        if is_roots_path(path) {
            return Err("protected: the Mozilla root store is never written here");
        }
        if is_account_path(path) && door != Door::Account {
            return Err("protected: the account file is never written here");
        }
        guard_root_places(path, door)?;
        if !self.fat.writable {
            return Err("this disk is read-only (not FLOWDATA)");
        }
        if door == Door::Recording {
            if data.len() > MAX_RECORD_FILE {
                return Err("recording exceeds its bounded buffer");
            }
        } else if data.len() > MAX_FILE {
            return Err("file is larger than 2 MiB");
        }
        let (parts, count) = split_path(path)?;
        let (parent, name) = self.parent_of(path, &parts, count)?;
        if protected(name, None) && door != Door::Store {
            return Err("protected: .EXE/.EFI/.DLL code is never written here");
        }
        let scan = self.scan_dir(parent, name)?;
        let existing = scan.found;
        if let Some(entry) = existing {
            if matches!(door, Door::NewFile | Door::Recording) {
                return Err("conflict: that name already exists; nothing replaced");
            }
            if entry.attributes & 0x10 != 0 {
                return Err("that is a folder, not a file");
            }
            if protected(name, Some(&entry.short)) && door != Door::Store {
                return Err("protected: .EXE/.EFI/.DLL code is never written here");
            }
            if door == Door::Store {
                // An install never replaces anything: a name that
                // is taken is a conflict to name, not to overwrite.
                return Err("conflict: that name already exists; nothing installed");
            }
            if count == 1 && account_short(&entry.short) && door != Door::Account {
                return Err("protected: the account file is never written here");
            }
        }
        if existing.is_some() && super::flow_sharing_conflict(path, super::FLOW_SHARE_WRITE, super::FLOW_SHARE_ALL) {
            return Err(super::FLOW_SHARING_VIOLATION);
        }
        let (short, long_name) = match existing {
            Some(entry) => (entry.short, false),
            None => self.new_short(parent, name)?,
        };
        let (pieces, piece_count) = if long_name {
            lfn_entries(name, &short)
        } else {
            ([[0u8; 32]; 10], 0)
        };
        // Slots first (this may link a new directory cluster), so
        // data allocation can never take the directory's cluster.
        let (slots, was_end) = match existing {
            Some(entry) => {
                let mut slots = [NO_SLOT; 11];
                slots[0] = entry.slot;
                (slots, false)
            }
            None => self.entry_slots(&scan, piece_count + 1)?,
        };
        let slot = slots[0];

        let bytes = self.cluster_bytes();
        let needed = data.len().div_ceil(bytes);
        // Static: the largest bounded save is the recorder (under
        // 8 MiB at 512-byte clusters), not the generic writer's 2 MiB.
        // No such table on the kernel stack. Disk work is one
        // interrupts-off task at a time.
        const TABLE: usize = (MAX_RECORD_FILE + 511) / 512;
        static mut CLUSTERS: [u32; TABLE] = [0; TABLE];
        let clusters = unsafe { &mut *ptr::addr_of_mut!(CLUSTERS) };
        if needed > 0 {
            self.allocate(needed, clusters)?;
            // Contiguous runs in one DMA command each (64 KiB buffer),
            // and the FAT chain a sector at a time: a megabyte picture
            // is dozens of disk commands, not thousands.
            let mut at = 0;
            while at < needed {
                let mut run = 1;
                while at + run < needed
                    && clusters[at + run] == clusters[at + run - 1] + 1
                    && (run + 1) * bytes <= 64 * 1024
                {
                    run += 1;
                }
                let chunk = &data[at * bytes..data.len().min((at + run) * bytes)];
                self.write_checked(
                    self.cluster_lba(clusters[at]),
                    self.fat.sectors_per_cluster * run as u64,
                    chunk,
                )?;
                at += run;
            }
            let chain = &clusters[..needed];
            self.fat_set_many(chain, |i| if i + 1 < needed { chain[i + 1] } else { EOC })?;
        }
        let first = if needed > 0 { clusters[0] } else { 0 };
        let (date, time) = fat_timestamp();
        if let Some(entry) = existing {
            // In place: the name (LFN included) is not touched.
            let mut sector = self.read_sector(slot.lba)?;
            let e = &mut sector[slot.offset..slot.offset + 32];
            e[18..20].copy_from_slice(&date.to_le_bytes());
            e[20..22].copy_from_slice(&((first >> 16) as u16).to_le_bytes());
            e[22..24].copy_from_slice(&time.to_le_bytes());
            e[24..26].copy_from_slice(&date.to_le_bytes());
            e[26..28].copy_from_slice(&(first as u16).to_le_bytes());
            e[28..32].copy_from_slice(&(data.len() as u32).to_le_bytes());
            self.write_checked(slot.lba, 1, &sector)?;
            self.free_chain(entry.cluster)?;
        } else {
            let mut entry = [0u8; 32];
            entry[..11].copy_from_slice(&short);
            entry[11] = 0x20; // archive
            entry[14..16].copy_from_slice(&time.to_le_bytes());
            entry[16..18].copy_from_slice(&date.to_le_bytes());
            entry[18..20].copy_from_slice(&date.to_le_bytes());
            entry[20..22].copy_from_slice(&((first >> 16) as u16).to_le_bytes());
            entry[22..24].copy_from_slice(&time.to_le_bytes());
            entry[24..26].copy_from_slice(&date.to_le_bytes());
            entry[26..28].copy_from_slice(&(first as u16).to_le_bytes());
            entry[28..32].copy_from_slice(&(data.len() as u32).to_le_bytes());
            let mut entries = [[0u8; 32]; 11];
            entries[..piece_count].copy_from_slice(&pieces[..piece_count]);
            entries[piece_count] = entry;
            self.put_entries(&slots, &entries[..piece_count + 1], was_end)?;
        }
        self.finish()?;
        serial::write(b"storage: wrote ");
        serial::write(path);
        serial::write(b" (");
        serial::num(data.len() as u64);
        serial::write(b" bytes, flushed)\n");
        Ok(())
    }

    /// FSInfo free count moved by exactly the clusters a streamed
    /// write just linked, so the count stays true between chunks
    /// without rescanning the whole FAT (a thousand sectors) for
    /// every 64 KiB a program writes.  `finish` still recomputes
    /// it from the FAT itself on flush/close, so any drift from
    /// outside Flow is corrected there, never compounded.
    fn adjust_fsinfo(&self, delta: i64) -> Done {
        if self.fat.fsinfo == 0 || delta == 0 {
            return Ok(());
        }
        let mut targets = [self.fat.fsinfo, 0];
        if self.fat.backup_boot > 0 {
            targets[1] = self.fat.backup_boot + 1;
        }
        for relative in targets {
            if relative == 0 {
                continue;
            }
            let lba = self.fat.partition_start + relative;
            let mut sector = self.read_sector(lba)?;
            if le32(&sector, 0) != 0x4161_5252 || le32(&sector, 484) != 0x6141_7272 {
                continue;
            }
            let free = le32(&sector, 488);
            if free == 0xffff_ffff {
                continue; // the volume itself says unknown; leave it
            }
            let moved = (free as i64 + delta).max(0) as u32;
            sector[488..492].copy_from_slice(&moved.to_le_bytes());
            self.write_checked(lba, 1, &sector)?;
        }
        Ok(())
    }

    /// One bounded chunk written at an offset into an existing
    /// file: the streamed door behind a Win32 file handle.  The
    /// chain grows cluster-batch by cluster-batch as the file
    /// does, a seek past the end leaves real zeroes in the gap,
    /// bytes outside the chunk are preserved by reading each
    /// touched cluster before rewriting it, and the directory
    /// size moves only after the data is on the disk.  Nothing
    /// here holds the whole file: one cluster buffer, however
    /// large the file grows (32 MiB at most).  No transport flush
    /// per chunk -- `flush_writes` on FlushFileBuffers/CloseHandle
    /// recomputes FSInfo and flushes, as Windows separates the
    /// two -- but every sector is written through the same
    /// FLOWDATA/partition guard as every other door, and code,
    /// the account, the roots and the trash stay protected.
    fn write_at_inner(&self, path: &[u8], offset: usize, data: &[u8]) -> Result<usize, &'static str> {
        if is_trash_path(path) {
            return Err("protected: the trash is only reached through the trash itself");
        }
        if is_roots_path(path) {
            return Err("protected: the Mozilla root store is never written here");
        }
        if is_account_path(path) {
            return Err("protected: the account file is never written here");
        }
        guard_root_places(path, Door::Normal)?;
        if !self.fat.writable {
            return Err("this disk is read-only (not FLOWDATA)");
        }
        let end = offset
            .checked_add(data.len())
            .filter(|e| *e <= MAX_STREAM_FILE)
            .ok_or("file is larger than 32 MiB")?;
        let cluster_bytes = self.cluster_bytes();
        if cluster_bytes > 64 * 1024 {
            return Err("cluster size is larger than the streamed writer holds");
        }
        let (parts, count) = split_path(path)?;
        let (parent, name) = self.parent_of(path, &parts, count)?;
        if protected(name, None) {
            return Err("protected: .EXE/.EFI/.DLL code is never written here");
        }
        let scan = self.scan_dir(parent, name)?;
        let entry = scan.found.ok_or("that file does not exist")?;
        if entry.attributes & 0x10 != 0 {
            return Err("that is a folder, not a file");
        }
        if protected(name, Some(&entry.short)) {
            return Err("protected: .EXE/.EFI/.DLL code is never written here");
        }
        if count == 1 && account_short(&entry.short) {
            return Err("protected: the account file is never written here");
        }
        let sector = self.read_sector(entry.slot.lba)?;
        let old_size = le32(&sector, entry.slot.offset + 28) as usize;
        if old_size > MAX_STREAM_FILE {
            return Err("file is larger than 32 MiB");
        }
        let new_size = old_size.max(end);
        let needed = new_size.div_ceil(cluster_bytes);

        // The existing chain, checked whole before anything moves:
        // every cluster valid, an end marker reached, and enough
        // clusters for the size the entry already claims.
        let mut first = entry.cluster;
        let mut have = 0usize;
        let mut last = 0u32;
        if first != 0 {
            let mut cluster = first;
            loop {
                if !self.valid_cluster(cluster) || have > self.fat.clusters as usize {
                    return Err("corrupt cluster chain, refusing");
                }
                have += 1;
                last = cluster;
                let next = self.fat_get(cluster)?;
                if next >= 0x0fff_fff8 {
                    break;
                }
                cluster = next;
            }
        }
        if have < old_size.div_ceil(cluster_bytes) {
            return Err("corrupt cluster chain, refusing");
        }

        // Grow the chain in batches.  A failure part-way leaves a
        // longer chain under the old size -- valid FAT, no lost
        // clusters, FSInfo already moved by what was linked.
        while have < needed {
            let batch = (needed - have).min(1024);
            static mut FRESH: [u32; 1024] = [0; 1024];
            let fresh = unsafe { &mut *ptr::addr_of_mut!(FRESH) };
            self.allocate(batch, fresh)?;
            let chain = &fresh[..batch];
            self.fat_set_many(chain, |i| {
                if i + 1 < batch { chain[i + 1] } else { EOC }
            })?;
            if last != 0 {
                self.fat_set(last, chain[0])?;
            } else {
                first = chain[0];
            }
            last = chain[batch - 1];
            have += batch;
            self.adjust_fsinfo(-(batch as i64))?;
        }

        // The bytes: the zero gap (when seeking past the end) and
        // the chunk itself are one contiguous segment.  Each
        // touched cluster is read, patched and rewritten whole,
        // so neighbours outside the segment survive byte for byte.
        let segment_start = if offset > old_size { old_size } else { offset };
        if segment_start < end {
            static mut CLUSTER: [u8; 64 * 1024] = [0; 64 * 1024];
            let buffer = unsafe { &mut *ptr::addr_of_mut!(CLUSTER) };
            let mut cluster = first;
            let mut index = 0usize;
            loop {
                if !self.valid_cluster(cluster) {
                    return Err("corrupt cluster chain, refusing");
                }
                let cluster_start = index * cluster_bytes;
                let cluster_end = cluster_start + cluster_bytes;
                if cluster_end > segment_start && cluster_start < end {
                    if !self.disk.read_sectors(
                        self.cluster_lba(cluster),
                        self.fat.sectors_per_cluster,
                    ) {
                        return Err("disk read failed");
                    }
                    buffer[..cluster_bytes]
                        .copy_from_slice(self.disk.dma_bytes(0, cluster_bytes));
                    let from = segment_start.max(cluster_start);
                    let to = end.min(cluster_end);
                    if from < offset {
                        let zero_to = offset.min(to);
                        buffer[from - cluster_start..zero_to - cluster_start].fill(0);
                    }
                    if to > offset {
                        let data_from = offset.max(from);
                        buffer[data_from - cluster_start..to - cluster_start]
                            .copy_from_slice(&data[data_from - offset..to - offset]);
                    }
                    self.write_checked(
                        self.cluster_lba(cluster),
                        self.fat.sectors_per_cluster,
                        &buffer[..cluster_bytes],
                    )?;
                }
                if cluster_end >= end {
                    break;
                }
                let next = self.fat_get(cluster)?;
                if next >= 0x0fff_fff8 {
                    return Err("corrupt cluster chain, refusing");
                }
                cluster = next;
                index += 1;
            }
        }

        // Size and first cluster last, in place, LFN untouched.
        let (date, time) = fat_timestamp();
        let mut sector = self.read_sector(entry.slot.lba)?;
        let e = &mut sector[entry.slot.offset..entry.slot.offset + 32];
        e[18..20].copy_from_slice(&date.to_le_bytes());
        e[20..22].copy_from_slice(&((first >> 16) as u16).to_le_bytes());
        e[22..24].copy_from_slice(&time.to_le_bytes());
        e[24..26].copy_from_slice(&date.to_le_bytes());
        e[26..28].copy_from_slice(&(first as u16).to_le_bytes());
        e[28..32].copy_from_slice(&(new_size as u32).to_le_bytes());
        self.write_checked(entry.slot.lba, 1, &sector)?;
        Ok(data.len())
    }

    /// One whole screen as an uncompressed 24-bit BMP, through a
    /// door of its own: the generic writer's 2 MiB bound stays
    /// exactly where it was for Files, the Terminal, the editor and
    /// every EXE, and this is not a path a caller supplies -- the
    /// name is the first free SHOTnnnn.BMP at the FLOWDATA root, an
    /// existing name is never replaced, and the only bytes it can
    /// write are a BMP header and the pixels it was handed.  The
    /// ordering is the writer's usual one: data to freshly allocated
    /// clusters first (contiguous runs in one DMA command each, so a
    /// three-megabyte picture is dozens of writes, not thousands),
    /// the FAT chain to every copy, the directory entry last, then
    /// FSInfo and a transport flush before success is reported.  A
    /// failure before the entry leaves no file, at worst leaked
    /// clusters, exactly as the small writer says of itself.
    fn write_screenshot_inner(
        &self,
        width: u32,
        height: u32,
        origin_x: u32,
        origin_y: u32,
        stride: u32,
        pixels: &[u32],
    ) -> Result<([u8; 12], usize), &'static str> {
        if !self.fat.writable {
            return Err("this disk is read-only (not FLOWDATA)");
        }
        let (w, h) = (width as usize, height as usize);
        // Whole screen or one checked rectangle of it (the region
        // snip): the origin and stride must keep every pixel the
        // BMP reads inside the canvas handed in.
        let (ox, oy, stride) = (origin_x as usize, origin_y as usize, stride as usize);
        if w == 0 || h == 0 || w > 8192 || h > 8192 || stride < ox + w
            || pixels.len() < (oy + h - 1) * stride + ox + w
        {
            return Err("screenshot: the screen shape does not check out");
        }
        let row = (w * 3 + 3) / 4 * 4; // BMP rows pad to four bytes
        let image = row
            .checked_mul(h)
            .ok_or("screenshot: the screen is too large")?;
        let total = 54usize
            .checked_add(image)
            .ok_or("screenshot: the screen is too large")?;
        let bytes = self.cluster_bytes();
        let needed = total.div_ceil(bytes);
        if needed > MAX_SCREENSHOT_CLUSTERS {
            return Err("screenshot: this screen's BMP is past the writer's cluster bound");
        }
        // The first free name, and only ever a free one.
        let mut chosen = None;
        for n in 1..=999u32 {
            let mut name = *b"SHOT0000.BMP";
            name[4] = b'0' + (n / 1000) as u8;
            name[5] = b'0' + (n / 100 % 10) as u8;
            name[6] = b'0' + (n / 10 % 10) as u8;
            name[7] = b'0' + (n % 10) as u8;
            let scan = self.scan_dir(self.fat.root_cluster, &name)?;
            if scan.found.is_none() {
                chosen = Some((name, scan));
                break;
            }
        }
        let (name, scan) = chosen.ok_or("screenshot: SHOT0001 to SHOT0999 all exist")?;
        let short = parse_83(&name).ok_or("screenshot: the fixed name is not 8.3")?;
        // A slot first, so data allocation can never take a directory
        // cluster the entry is about to need.
        let slot = self.entry_slot(&scan)?;
        let was_end = scan.free.is_none()
            && scan
                .end
                .is_some_and(|e| e.lba == slot.lba && e.offset == slot.offset);

        let mut header = [0u8; 54];
        header[..2].copy_from_slice(b"BM");
        header[2..6].copy_from_slice(&(total as u32).to_le_bytes());
        header[10..14].copy_from_slice(&54u32.to_le_bytes());
        header[14..18].copy_from_slice(&40u32.to_le_bytes()); // BITMAPINFOHEADER
        header[18..22].copy_from_slice(&width.to_le_bytes());
        header[22..26].copy_from_slice(&height.to_le_bytes()); // positive: bottom-up
        header[26..28].copy_from_slice(&1u16.to_le_bytes());
        header[28..30].copy_from_slice(&24u16.to_le_bytes());
        header[34..38].copy_from_slice(&(image as u32).to_le_bytes());
        header[38..42].copy_from_slice(&2835u32.to_le_bytes()); // 72 dpi, nominal
        header[42..46].copy_from_slice(&2835u32.to_le_bytes());

        // Static, because disk work runs with interrupts off in one
        // task and neither table belongs on the desktop's stack.
        static mut CLUSTERS: [u32; MAX_SCREENSHOT_CLUSTERS] = [0; MAX_SCREENSHOT_CLUSTERS];
        static mut CHUNK: [u8; 64 * 1024] = [0; 64 * 1024];
        let clusters = unsafe { &mut *ptr::addr_of_mut!(CLUSTERS) };
        let chunk = unsafe { &mut *ptr::addr_of_mut!(CHUNK) };
        self.allocate(needed, clusters)?;
        let mut pos = 0usize; // the next file byte to generate
        let mut at = 0usize; // the next cluster to write
        while at < needed {
            // One contiguous run, at most one DMA buffer of it.
            let mut run = 1;
            while at + run < needed
                && clusters[at + run] == clusters[at + run - 1] + 1
                && (run + 1) * bytes <= chunk.len()
            {
                run += 1;
            }
            let want = (run * bytes).min(total - pos);
            let mut out = 0;
            while out < want {
                if pos < header.len() {
                    let take = (header.len() - pos).min(want - out);
                    chunk[out..out + take].copy_from_slice(&header[pos..pos + take]);
                    out += take;
                    pos += take;
                    continue;
                }
                let data = pos - header.len();
                let stored = data / row;
                let in_row = data % row;
                if in_row >= w * 3 {
                    let take = (row - in_row).min(want - out);
                    chunk[out..out + take].fill(0);
                    out += take;
                    pos += take;
                    continue;
                }
                // Bottom-up: the first stored row is the screen's last.
                let y = h - 1 - stored;
                let x = in_row / 3;
                let pixel = pixels[(oy + y) * stride + ox + x]; // 0x00RRGGBB
                let bgr = [pixel as u8, (pixel >> 8) as u8, (pixel >> 16) as u8];
                let take = (3 - in_row % 3).min(want - out);
                chunk[out..out + take].copy_from_slice(&bgr[in_row % 3..in_row % 3 + take]);
                out += take;
                pos += take;
            }
            self.write_checked(
                self.cluster_lba(clusters[at]),
                self.fat.sectors_per_cluster * run as u64,
                &chunk[..want],
            )?;
            at += run;
        }
        let chain = &clusters[..needed];
        self.fat_set_many(chain, |i| if i + 1 < needed { chain[i + 1] } else { EOC })?;
        let (date, time) = fat_timestamp();
        let mut entry = [0u8; 32];
        entry[..11].copy_from_slice(&short);
        entry[11] = 0x20; // archive
        entry[14..16].copy_from_slice(&time.to_le_bytes());
        entry[16..18].copy_from_slice(&date.to_le_bytes());
        entry[18..20].copy_from_slice(&date.to_le_bytes());
        entry[20..22].copy_from_slice(&((chain[0] >> 16) as u16).to_le_bytes());
        entry[22..24].copy_from_slice(&time.to_le_bytes());
        entry[24..26].copy_from_slice(&date.to_le_bytes());
        entry[26..28].copy_from_slice(&(chain[0] as u16).to_le_bytes());
        entry[28..32].copy_from_slice(&(total as u32).to_le_bytes());
        self.put_entry(slot, &entry, was_end)?;
        self.finish()?;
        serial::write(b"storage: wrote ");
        serial::write(&name);
        serial::write(b" (");
        serial::num(total as u64);
        serial::write(b" bytes, ");
        serial::num(needed as u64);
        serial::write(b" clusters, flushed)\n");
        Ok((name, total))
    }

    fn create_dir_inner(&self, path: &[u8], door: Door) -> Done {
        if is_trash_path(path) != (door == Door::Trash) {
            return Err("protected: the trash is only reached through the trash itself");
        }
        if is_roots_path(path) {
            return Err("protected: the Mozilla root store is never written here");
        }
        if is_account_path(path) {
            return Err("protected name");
        }
        guard_root_places(path, door)?;
        if !self.fat.writable {
            return Err("this disk is read-only (not FLOWDATA)");
        }
        let (parts, count) = split_path(path)?;
        let (parent, name) = self.parent_of(path, &parts, count)?;
        if protected(name, None) {
            return Err("protected name");
        }
        let scan = self.scan_dir(parent, name)?;
        if scan.found.is_some() {
            return Err("that name already exists");
        }
        let (short, long_name) = self.new_short(parent, name)?;
        let (pieces, piece_count) = if long_name {
            lfn_entries(name, &short)
        } else {
            ([[0u8; 32]; 10], 0)
        };
        let (slots, was_end) = self.entry_slots(&scan, piece_count + 1)?;
        let mut fresh = [0u32; 1];
        self.allocate(1, &mut fresh)?;
        let cluster = fresh[0];
        let (date, time) = fat_timestamp();
        // The new directory itself: '.' and '..' (0 for the root, per
        // the FAT specification), the rest zeroed.
        let mut first_sector = [0u8; 512];
        for (i, (label, target)) in [
            (&b".          "[..], cluster),
            (
                &b"..         "[..],
                if parent == self.fat.root_cluster {
                    0
                } else {
                    parent
                },
            ),
        ]
        .iter()
        .enumerate()
        {
            let e = &mut first_sector[i * 32..i * 32 + 32];
            e[..11].copy_from_slice(label);
            e[11] = 0x10;
            e[14..16].copy_from_slice(&time.to_le_bytes());
            e[16..18].copy_from_slice(&date.to_le_bytes());
            e[18..20].copy_from_slice(&date.to_le_bytes());
            e[20..22].copy_from_slice(&((target >> 16) as u16).to_le_bytes());
            e[22..24].copy_from_slice(&time.to_le_bytes());
            e[24..26].copy_from_slice(&date.to_le_bytes());
            e[26..28].copy_from_slice(&(*target as u16).to_le_bytes());
        }
        self.write_checked(
            self.cluster_lba(cluster),
            self.fat.sectors_per_cluster,
            &first_sector,
        )?;
        self.fat_set(cluster, EOC)?;
        let mut entry = [0u8; 32];
        entry[..11].copy_from_slice(&short);
        entry[11] = 0x10;
        entry[14..16].copy_from_slice(&time.to_le_bytes());
        entry[16..18].copy_from_slice(&date.to_le_bytes());
        entry[18..20].copy_from_slice(&date.to_le_bytes());
        entry[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
        entry[22..24].copy_from_slice(&time.to_le_bytes());
        entry[24..26].copy_from_slice(&date.to_le_bytes());
        entry[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
        let mut entries = [[0u8; 32]; 11];
        entries[..piece_count].copy_from_slice(&pieces[..piece_count]);
        entries[piece_count] = entry;
        self.put_entries(&slots, &entries[..piece_count + 1], was_end)?;
        self.finish()?;
        serial::write(b"storage: created folder ");
        serial::write(path);
        serial::write(b"\n");
        Ok(())
    }

    /// Change only the ordinary file's FAT attribute byte. This path does
    /// not allocate clusters, edit long names or change timestamps.
    fn set_file_attributes_inner(&self, path: &[u8], attributes: u8) -> Done {
        if attributes & !SETTABLE_FILE_ATTRIBUTES != 0 {
            return Err("unsupported file attributes");
        }
        guard_root_places(path, Door::Normal)?;
        if !self.fat.writable {
            return Err("this disk is read-only (not FLOWDATA)");
        }
        let (parts, count) = split_path(path)?;
        let (parent, name) = self.parent_of(path, &parts, count)?;
        validate_new_name(name)?;
        let entry = self.scan_dir(parent, name)?.found.ok_or("that file does not exist")?;
        if protected(name, Some(&entry.short))
            || protected(&entry.name[..entry.name_len], None)
            || (count == 1 && account_short(&entry.short))
        {
            return Err("protected: that file's attributes cannot be changed here");
        }
        // No DIRECTORY, VOLUME_ID, reserved bits, or READONLY mutations.
        // In particular NORMAL must not clear a pre-existing READONLY bit.
        if entry.attributes & !SETTABLE_FILE_ATTRIBUTES != 0 {
            return Err("unsupported existing file attributes");
        }
        if entry.attributes != attributes {
            let mut sector = self.read_sector(entry.slot.lba)?;
            sector[entry.slot.offset + 11] = attributes;
            self.write_checked(entry.slot.lba, 1, &sector)?;
            if !self.disk.flush() {
                return Err("disk flush failed");
            }
        }
        Ok(())
    }

    /// Update the requested fields in one existing short entry only.
    fn set_file_times_inner(&self, path: &[u8], changes: [Option<FatTimestamp>; 3]) -> Done {
        guard_root_places(path, Door::Normal)?;
        if !self.fat.writable {
            return Err("this disk is read-only (not FLOWDATA)");
        }
        let (parts, count) = split_path(path)?;
        let (parent, name) = self.parent_of(path, &parts, count)?;
        let entry = self.scan_dir(parent, name)?.found.ok_or("that file does not exist")?;
        if entry.attributes & !SETTABLE_FILE_ATTRIBUTES != 0
            || protected(name, Some(&entry.short))
            || protected(&entry.name[..entry.name_len], None)
            || (count == 1 && account_short(&entry.short))
        {
            return Err("protected: that file's times cannot be changed here");
        }
        if changes.iter().all(Option::is_none) { return Ok(()); }
        let mut sector = self.read_sector(entry.slot.lba)?;
        let e = &mut sector[entry.slot.offset..entry.slot.offset + 32];
        if let Some(t) = changes[0] {
            e[13] = t.ten_milliseconds;
            e[14..16].copy_from_slice(&t.time.to_le_bytes());
            e[16..18].copy_from_slice(&t.date.to_le_bytes());
        }
        if let Some(t) = changes[1] {
            e[18..20].copy_from_slice(&t.date.to_le_bytes());
        }
        if let Some(t) = changes[2] {
            e[22..24].copy_from_slice(&t.time.to_le_bytes());
            e[24..26].copy_from_slice(&t.date.to_le_bytes());
        }
        self.write_checked(entry.slot.lba, 1, &sector)?;
        if !self.disk.flush() { return Err("disk flush failed"); }
        Ok(())
    }

    fn delete_file_inner(&self, path: &[u8], door: Door) -> Done {
        if is_trash_path(path) != (door == Door::Trash) {
            return Err("protected: the trash is only reached through the trash itself");
        }
        if is_roots_path(path) {
            return Err("protected: the Mozilla root store is never deleted here");
        }
        if is_account_path(path) && door != Door::Account {
            return Err("protected: the account file is never deleted here");
        }
        guard_root_places(path, door)?;
        if !self.fat.writable {
            return Err("this disk is read-only (not FLOWDATA)");
        }
        let (parts, count) = split_path(path)?;
        let (parent, name) = self.parent_of(path, &parts, count)?;
        let entry = self
            .scan_dir(parent, name)?
            .found
            .ok_or("that file does not exist")?;
        if entry.attributes & 0x10 != 0 {
            return Err("folders are not deleted here");
        }
        if protected(name, Some(&entry.short)) && door != Door::Store {
            return Err("protected: .EXE/.EFI/.DLL code is never deleted here");
        }
        if count == 1 && account_short(&entry.short) && door != Door::Account {
            return Err("protected: the account file is never deleted here");
        }
        if self.path_has_flow_open(path) { return Err(super::FLOW_SHARING_VIOLATION); }
        // The chain whole before the name goes, so a corrupt or
        // cycling chain is a refusal with the file still there.
        if entry.cluster != 0 {
            self.check_chain(entry.cluster)?;
        }
        // LFN pieces and the short entry, marked deleted together.
        for slot in entry.lfn[..entry.lfn_count].iter().chain([&entry.slot]) {
            let mut sector = self.read_sector(slot.lba)?;
            sector[slot.offset] = 0xe5;
            self.write_checked(slot.lba, 1, &sector)?;
        }
        self.free_chain(entry.cluster)?;
        self.finish()?;
        serial::write(b"storage: deleted ");
        serial::write(path);
        serial::write(b"\n");
        Ok(())
    }

    fn mark_deleted(&self, slot: Slot) -> Done {
        let mut sector = self.read_sector(slot.lba)?;
        sector[slot.offset] = 0xe5;
        self.write_checked(slot.lba, 1, &sector)
    }

    /// Rename a file or folder, or move either to another folder.
    ///
    /// This never reads or copies the data and never touches a FAT
    /// chain.  The destination must be a free name -- plain 8.3,
    /// or a long/Arabic name with a minted short alias (the old
    /// alias is kept where it is free, as Windows keeps it) --
    /// and an existing display name or short alias is a refusal,
    /// not a replacement.  A folder crossing parents is checked
    /// whole first (the tree plan below): bounded, no protected
    /// code inside, the destination proved outside the folder
    /// itself by directory clusters, and its `..` entry found
    /// before anything moves, then rewritten to the new parent
    /// between the new name and the old one's removal.  The new
    /// name lands before the old one goes wherever the slots
    /// allow, so a stop halfway duplicates a name rather than
    /// stranding the chain with none.
    fn rename_inner(&self, source: &[u8], target: &[u8], door: Door) -> Done {
        // Normal never touches the trash; the trash door moves a
        // file exactly one way, in or out, never trash to trash.
        if (is_trash_path(source) ^ is_trash_path(target)) != (door == Door::Trash)
            || (is_trash_path(source) && is_trash_path(target))
        {
            return Err("protected: the trash is only reached through the trash itself");
        }
        if is_roots_path(source) || is_roots_path(target) {
            return Err("protected: the Mozilla root store is never renamed");
        }
        if is_account_path(source) || is_account_path(target) {
            return Err("protected: the account file is never renamed");
        }
        guard_root_places(source, door)?;
        guard_root_places(target, door)?;
        if !self.fat.writable {
            return Err("this disk is read-only (not FLOWDATA)");
        }
        let (source_parts, source_count) = split_path(source)?;
        let (source_parent, source_name) = self.parent_of(source, &source_parts, source_count)?;
        let (target_parts, target_count) = split_path(target)?;
        let (target_parent, target_name) = self.parent_of(target, &target_parts, target_count)?;
        if protected(target_name, None) {
            return Err("protected: .EXE/.EFI/.DLL names are never written");
        }
        validate_new_name(target_name)?;
        let entry = self
            .scan_dir(source_parent, source_name)?
            .found
            .ok_or("that source does not exist")?;
        if protected(source_name, Some(&entry.short))
            || protected(&entry.name[..entry.name_len], Some(&entry.short))
        {
            return Err("protected: .EXE/.EFI/.DLL code is never renamed");
        }
        if source_count == 1 && account_short(&entry.short) {
            return Err("protected: the account file is never renamed");
        }
        if self.path_has_flow_open(source) { return Err(super::FLOW_SHARING_VIOLATION); }
        let target_scan = self.scan_dir(target_parent, target_name)?;
        if target_scan.found.is_some() {
            return Err("that name already exists; nothing replaced");
        }
        // The new short name: the target itself when plain 8.3,
        // else the old alias kept where free (always in the
        // same folder), else a freshly minted one.
        let (short, long_name) = match parse_83(target_name) {
            Some(short) => (short, false),
            None => {
                let mut plain = [0u8; 12];
                let plain_len = format_83(&entry.short, &mut plain);
                let keep = !protected(&plain[..plain_len], Some(&entry.short))
                    && (source_parent == target_parent
                        || self
                            .scan_dir(target_parent, &plain[..plain_len])?
                            .found
                            .is_none());
                if keep {
                    (entry.short, true)
                } else {
                    (self.alias_for(target_parent, target_name)?, true)
                }
            }
        };
        let (pieces, piece_count) = if long_name {
            lfn_entries(target_name, &short)
        } else {
            ([[0u8; 32]; 10], 0)
        };
        let _ = target_count;

        if source_parent == target_parent && !long_name {
            // To plain 8.3: remove any LFN first; if this stops
            // halfway, the old short entry is still a valid
            // name for the same chain.
            for &slot in &entry.lfn[..entry.lfn_count] {
                self.mark_deleted(slot)?;
            }
            let mut sector = self.read_sector(entry.slot.lba)?;
            let raw = &mut sector[entry.slot.offset..entry.slot.offset + 32];
            raw[..11].copy_from_slice(&short);
            raw[12] = 0; // NTRes case flags belonged to the old name
            self.write_checked(entry.slot.lba, 1, &sector)?;
        } else if source_parent == target_parent
            && entry.lfn_count >= piece_count
            && entry.lfn_count > 0
            && {
                // The home slots and the short entry must be
                // one consecutive run, or the pieces would not
                // immediately precede their entry.
                let home = &entry.lfn[entry.lfn_count - piece_count..entry.lfn_count];
                let mut chain = [NO_SLOT; 11];
                chain[..piece_count].copy_from_slice(home);
                chain[piece_count] = entry.slot;
                chain[..piece_count + 1].windows(2).all(|pair| {
                    let (a, b) = (pair[0], pair[1]);
                    (a.lba == b.lba && b.offset == a.offset + 32)
                        || (a.offset == 480 && b.offset == 0 && b.lba > a.lba)
                })
            }
        {
            // A long name over the old pieces, in place: extra
            // old pieces go first, then the new pieces, then
            // the short entry's alias (unchanged) stands.
            for &slot in &entry.lfn[..entry.lfn_count - piece_count] {
                self.mark_deleted(slot)?;
            }
            // The pieces sit immediately before the short
            // entry; the last `piece_count` old slots are the
            // contiguous home the new pieces need.
            let home = &entry.lfn[entry.lfn_count - piece_count..entry.lfn_count];
            for (slot, piece) in home.iter().zip(pieces[..piece_count].iter()) {
                let mut sector = self.read_sector(slot.lba)?;
                sector[slot.offset..slot.offset + 32].copy_from_slice(piece);
                self.write_checked(slot.lba, 1, &sector)?;
            }
            let mut sector = self.read_sector(entry.slot.lba)?;
            let raw = &mut sector[entry.slot.offset..entry.slot.offset + 32];
            raw[..11].copy_from_slice(&short);
            raw[12] = 0;
            self.write_checked(entry.slot.lba, 1, &sector)?;
        } else {
            let folder = if entry.attributes & 0x10 != 0
                && source_parent != target_parent
            {
                if !matches!(door, Door::Normal | Door::Trash) {
                    return Err("folders never move through that door");
                }
                Some(self.move_folder_plan(
                    source,
                    target,
                    is_trash_path(source),
                    is_trash_path(target),
                )?)
            } else {
                None
            };
            let sector = self.read_sector(entry.slot.lba)?;
            let mut raw = [0u8; 32];
            raw.copy_from_slice(&sector[entry.slot.offset..entry.slot.offset + 32]);
            raw[..11].copy_from_slice(&short);
            raw[12] = 0; // NTRes case flags belonged to the old name
            let (slots, was_end) = self.entry_slots(&target_scan, piece_count + 1)?;
            let mut entries = [[0u8; 32]; 11];
            entries[..piece_count].copy_from_slice(&pieces[..piece_count]);
            entries[piece_count] = raw;
            // New name first, old name second.  Without a journal a
            // power cut can duplicate the name, but cannot strand
            // the chain with no directory entry at all.
            self.put_entries(&slots, &entries[..piece_count + 1], was_end)?;
            if let Some((stats, dotdot)) = folder {
                // `..` names the new parent now (0 for the root, per
                // the FAT specification), before the old name goes.
                let parent = if target_parent == self.fat.root_cluster {
                    0
                } else {
                    target_parent
                };
                let mut sector = self.read_sector(dotdot.lba)?;
                let e = &mut sector[dotdot.offset..dotdot.offset + 32];
                e[20..22].copy_from_slice(&((parent >> 16) as u16).to_le_bytes());
                e[26..28].copy_from_slice(&(parent as u16).to_le_bytes());
                self.write_checked(dotdot.lba, 1, &sector)?;
                log_folder(b"storage: moved folder ", target, stats);
            }
            for &old in &entry.lfn[..entry.lfn_count] {
                self.mark_deleted(old)?;
            }
            self.mark_deleted(entry.slot)?;
        }
        self.finish()?;
        serial::write(b"storage: renamed ");
        serial::write(source);
        serial::write(b" -> ");
        serial::write(target);
        serial::write(b" (metadata only, flushed)\n");
        Ok(())
    }

}

fn fat_timestamp() -> (u16, u16) {
    match rtc::now() {
        Some(t) => (
            (((t.year - 1980) as u16) << 9) | ((t.month as u16) << 5) | t.day as u16,
            ((t.hour as u16) << 11) | ((t.minute as u16) << 5) | (t.second / 2) as u16,
        ),
        None => ((46 << 9) | (1 << 5) | 1, 0), // 2026-01-01, no clock
    }
}

fn state() -> Result<&'static State, &'static str> {
    unsafe { (*ptr::addr_of!(STATE)).as_ref() }.ok_or("no disk")
}

pub fn writable() -> bool {
    state().is_ok_and(|s| s.fat.writable)
}

pub fn write_file(path: &[u8], data: &[u8]) -> Done {
    let result = state()?.write_file_inner(path, data, Door::Normal);
    if result.is_ok() {
        super::note_change(path);
    }
    result
}

/// Archive writes use this door rather than the editable-file door.
/// The directory scan in write_file_inner rejects both long-name and
/// short-name alias collisions, even when a prior listing was stale.
pub fn write_new_file(path: &[u8], data: &[u8]) -> Done {
    let result = state()?.write_file_inner(path, data, Door::NewFile);
    if result.is_ok() {
        super::note_change(path);
    }
    result
}

/// Native desktop recorder only. The caller supplies its finalized
/// AVI bytes, not a destination. Use the normal guarded writer and
/// strict create-only door, with the recorder-only larger bound.
/// Existing names are independently refused even if a lookup fails.
pub fn write_recording(data: &[u8]) -> Result<[u8; 12], &'static str> {
    if data.len() < 224 || data.len() > MAX_RECORD_FILE
        || &data[..4] != b"RIFF" || &data[8..12] != b"AVI "
        || le32(data, 4) as usize != data.len() - 8
    {
        return Err("record: invalid final AVI length or header");
    }
    let state = state()?;
    for n in 1..=999u32 {
        let mut name = *b"REC00000.AVI";
        name[5] = b'0' + (n / 100) as u8;
        name[6] = b'0' + (n / 10 % 10) as u8;
        name[7] = b'0' + (n % 10) as u8;
        if state.lookup(&name).is_some() {
            continue;
        }
        state.write_file_inner(&name, data, Door::Recording)?;
        super::note_change(&name);
        return Ok(name);
    }
    Err("record: no free REC00001 to REC00999 name")
}

/// Archive input is narrower than the ordinary read_file door: no
/// protected program, account, root-store or trashed files, even
/// when accessed by a short alias. Read exactly the size listed.
pub fn read_archive_source(path: &[u8], expected: usize, out: &mut [u8])
    -> Result<usize, &'static str>
{
    guard_root_places(path, Door::Normal)?;
    let state = state()?;
    let entry = state.lookup(path).ok_or("ZIP refused: input file not found")?;
    if entry.info.directory || protected(&entry.info.name[..entry.info.name_len], Some(&entry.short))
        || account_short(&entry.short) || is_account_path(path) || is_trash_path(path)
    {
        return Err("ZIP refused: protected code, account files and folders are not archived");
    }
    let size = entry.info.size as usize;
    if size != expected || size > out.len() {
        return Err("ZIP refused: input size changed or is out of bounds");
    }
    if size > 0 && state.chain_len(entry.cluster)? < size.div_ceil(state.cluster_bytes()) {
        return Err("ZIP refused: corrupt input cluster chain");
    }
    if size == 0 { return Ok(0); }
    let got = state.read_at(path, 0, &mut out[..size]).ok_or("ZIP refused: disk read failed")?;
    if got != size { return Err("ZIP refused: short read, nothing used"); }
    Ok(got)
}

/// A checked folder tree item, relative to the selected folder.
/// The first item has an empty relative path and represents the
/// selected folder itself (including an empty folder).
#[derive(Clone, Copy)]
pub struct ArchiveSource {
    pub rel: [u8; 256],
    pub rel_len: usize,
    pub directory: bool,
    pub size: u32,
}

pub const NO_ARCHIVE_SOURCE: ArchiveSource = ArchiveSource {
    rel: [0; 256], rel_len: 0, directory: false, size: 0,
};

/// Read/validate the whole source tree through the existing copy
/// planner, including file/dir cluster chains, protected names and
/// aliases, directory cycles and bounds. No writes; a caller with
/// a smaller ZIP record budget gets a refusal, not a truncated tree.
pub fn archive_folder_entries(path: &[u8], out: &mut [ArchiveSource])
    -> Result<usize, &'static str>
{
    let state = state()?;
    let (root, _) = state.folder_root(path, false)?;
    let (count, _, _) = state.plan_tree(root.cluster, TreeUse::Copy)?;
    if count + 1 > out.len() {
        return Err("ZIP refused: folder exceeds the archive record limit");
    }
    out[0] = ArchiveSource { directory: true, ..NO_ARCHIVE_SOURCE };
    for (i, slot) in out[1..count + 1].iter_mut().enumerate() {
        let item = tree_item(i);
        *slot = ArchiveSource { rel: item.rel, rel_len: item.len,
            directory: item.directory, size: item.size };
    }
    Ok(count + 1)
}

/// Verify the selected extraction base itself is an existing,
/// writable, non-protected directory. Root is a valid base too.
pub fn archive_destination(path: &[u8]) -> Done {
    let state = state()?;
    if !state.fat.writable { return Err("this disk is read-only (not FLOWDATA)"); }
    if !path.is_empty() { state.folder_root(path, false)?; }
    Ok(())
}

/// Check every planned new path before any directory or file is
/// created. Parents may be absent because the ZIP creates them.
/// This uses the writer's own accepted component/depth rules and
/// real lookup (including aliases, not the filtered Files view).
/// At execution create_dir and write_new_file check again.
pub fn archive_target_free(path: &[u8]) -> Done {
    let state = state()?;
    if !state.fat.writable { return Err("this disk is read-only (not FLOWDATA)"); }
    guard_root_places(path, Door::Normal)?;
    if is_roots_path(path) || is_trash_path(path) || is_account_path(path) {
        return Err("ZIP refused: destination is protected; nothing written");
    }
    let (parts, count) = split_path(path)?;
    for &(start, end) in &parts[..count] {
        let name = &path[start..end];
        validate_new_name(name)?;
        if protected(name, None) || name.eq_ignore_ascii_case(ACCOUNT_FILE) {
            return Err("ZIP refused: code and the account file are never extracted; nothing written");
        }
    }
    if state.lookup(path).is_some() {
        return Err("ZIP refused: a name already exists in the other pane; nothing written");
    }
    Ok(())
}

/// One chunk at an offset into an existing file, up to
/// MAX_STREAM_FILE bytes whole.  The caller created/truncated
/// the file through the guarded writer first; every guard is
/// rechecked here on every chunk.
pub fn write_at(path: &[u8], offset: usize, data: &[u8]) -> Result<usize, &'static str> {
    let result = state()?.write_at_inner(path, offset, data);
    if result.is_ok() {
        super::note_change(path);
    }
    result
}

/// FSInfo recomputed from the FAT and a transport flush: what
/// FlushFileBuffers and closing a written handle mean here.
/// A read-only volume has nothing of ours to flush.
pub fn flush_writes() -> Done {
    let state = state()?;
    if state.fat.writable {
        state.finish()
    } else {
        Ok(())
    }
}

/// The installer's narrow door: FLOWOS.CFG, on a FLOWDATA state the
/// installer built from the target it just copied sector for sector
/// and read back whole.  The name is fixed here, not a parameter,
/// and the writer's own guard (FLOWDATA label, FAT mirroring, every
/// sector inside the GPT partition, flush before success) decides.
pub(super) fn write_flowos_cfg(state: &State, data: &[u8]) -> Done {
    state.write_file_inner(b"FLOWOS.CFG", data, Door::Normal)
}

/// The account doors: FLOWACCT.DAT fixed here, never a parameter,
/// and every guard of the writer unchanged (FLOWDATA only, inside
/// the GPT partition, new clusters before the entry flips, flush
/// before success).  The desktop's account page is the only caller,
/// after the current password where one exists.  This is a kernel
/// rule, not a FAT permission: the disk in another system is open.
pub fn write_account(data: &[u8]) -> Done {
    let result = state()?.write_file_inner(ACCOUNT_FILE, data, Door::Account);
    if result.is_ok() {
        super::note_change(ACCOUNT_FILE);
    }
    result
}

pub fn delete_account() -> Done {
    let result = state()?.delete_file_inner(ACCOUNT_FILE, Door::Account);
    if result.is_ok() {
        super::note_change(ACCOUNT_FILE);
    }
    result
}

/// The Store's whole reach, fixed here in vault.rs's catalogue
/// order: six root names, chosen by index, never a path a caller
/// (let alone the Terminal or an EXE) supplies.  The desktop is
/// the only caller, and only after the FLOWPKG bytes hashed to
/// the compiled-in catalogue -- or, for a removal, after the
/// installed bytes and the package both did.  An install refuses
/// a taken name inside the writer itself, so no check above can
/// race it into an overwrite.
const STORE_TARGETS: [&[u8]; 6] = [
    b"FLOWGUI.EXE",
    b"CONTROLS.EXE",
    b"FILETEST.EXE",
    b"THREADS.EXE",
    b"UNICODE.EXE",
    b"FPUTEST.EXE",
];

pub fn store_install(index: usize, data: &[u8]) -> Done {
    let target = STORE_TARGETS.get(index).ok_or("no such package")?;
    let result = state()?.write_file_inner(target, data, Door::Store);
    if result.is_ok() {
        super::note_change(target);
    }
    result
}

pub fn store_remove(index: usize) -> Done {
    let target = STORE_TARGETS.get(index).ok_or("no such package")?;
    let result = state()?.delete_file_inner(target, Door::Store);
    if result.is_ok() {
        super::note_change(target);
    }
    result
}

/// The screenshot door: a whole screen of 0x00RRGGBB pixels in, the
/// first free SHOTnnnn.BMP at the FLOWDATA root out, never a path
/// and never over an existing name.  The desktop is the only caller,
/// after PrintScreen or Win+Shift+S on an unlocked screen; the
/// generic 2 MiB writer above did not move for it.
pub fn write_screenshot(
    width: u32,
    height: u32,
    origin_x: u32,
    origin_y: u32,
    stride: u32,
    pixels: &[u32],
) -> Result<([u8; 12], usize), &'static str> {
    let result =
        state()?.write_screenshot_inner(width, height, origin_x, origin_y, stride, pixels);
    if let Ok((name, len)) = &result {
        super::note_change(&name[..*len]);
    }
    result
}

pub fn create_dir(path: &[u8]) -> Done {
    let result = state()?.create_dir_inner(path, Door::Normal);
    if result.is_ok() {
        super::note_change(path);
    }
    result
}

pub fn set_file_attributes(path: &[u8], attributes: u8) -> Done {
    let result = state()?.set_file_attributes_inner(path, attributes);
    if result.is_ok() {
        super::note_change(path);
    }
    result
}

#[derive(Clone, Copy)]
pub struct FatTimestamp {
    pub date: u16,
    pub time: u16,
    pub ten_milliseconds: u8,
}

pub fn set_file_times(path: &[u8], changes: [Option<FatTimestamp>; 3]) -> Done {
    let result = state()?.set_file_times_inner(path, changes);
    if result.is_ok() && changes.iter().any(Option::is_some) {
        super::note_change(path);
    }
    result
}

pub fn delete_file(path: &[u8]) -> Done {
    let result = state()?.delete_file_inner(path, Door::Normal);
    if result.is_ok() {
        super::note_change(path);
    }
    result
}

pub fn rename(source: &[u8], target: &[u8]) -> Done {
    let result = state().and_then(|s| s.rename_inner(source, target, Door::Normal));
    if result.is_ok() {
        super::note_change(source);
        super::note_change(target);
    }
    if let Err(why) = result {
        serial::write(b"storage: rename refused: ");
        serial::write(why.as_bytes());
        serial::write(b"\n");
    }
    result
}

/// Copy a whole file (up to MAX_STREAM_FILE) in 64 KiB chunks
/// through the streamed writer, so a program's large file copies
/// without a whole-file snapshot anywhere.  The buffer is static
/// because disk work always runs with interrupts off in one task;
/// the UI stack could not hold it.  The target is truncated
/// through the guarded writer first, so a disk failure mid-copy
/// can leave a partial target -- stated, not hidden; the source
/// chain is checked whole before the target is touched.
pub fn copy_file(source: &[u8], target: &[u8]) -> Result<usize, &'static str> {
    if is_account_path(source) {
        return Err("protected: the account file is never copied");
    }
    if is_trash_path(source) || is_trash_path(target) {
        return Err("protected: the trash is only reached through the trash itself");
    }
    let result = state()?.copy_file_inner(source, target);
    // A partial copy still changed the target; watchers hear it.
    super::note_change(target);
    result
}

impl State {
    fn copy_file_inner(&self, source: &[u8], target: &[u8]) -> Result<usize, &'static str> {
        static mut BUFFER: [u8; 64 * 1024] = [0; 64 * 1024];
        let state = self;
        if source.eq_ignore_ascii_case(target) {
            return Err("source and target are the same file");
        }
        guard_root_places(source, Door::Normal)?;
        guard_root_places(target, Door::Normal)?;
        let entry = state.lookup(source).ok_or("source not found")?;
        if state.lookup(target).is_some_and(|dest| dest.location == entry.location) {
            return Err("source and target are the same file");
        }
        if super::flow_sharing_conflict(source, super::FLOW_SHARE_READ, super::FLOW_SHARE_ALL) {
            return Err(super::FLOW_SHARING_VIOLATION);
        }
        if protected(&entry.info.name[..entry.info.name_len], Some(&entry.short))
            || account_short(&entry.short)
        {
            return Err("protected: .EXE/.EFI/.DLL code is never copied here");
        }
        if entry.info.directory {
            return Err("source is a folder");
        }
        let size = entry.info.size as usize;
        if size > MAX_STREAM_FILE {
            return Err("source is larger than 32 MiB");
        }
        if size > 0
            && state.chain_len(entry.cluster)?
                < size.div_ceil(state.cluster_bytes())
        {
            return Err("corrupt cluster chain, refusing");
        }
        // Truncate/create the target through the guarded writer
        // (its protections decide), then stream chunk by chunk.
        state.write_file_inner(target, &[], Door::Normal)?;
        let buffer = unsafe { &mut *ptr::addr_of_mut!(BUFFER) };
        let mut at = 0usize;
        while at < size {
            let want = (size - at).min(buffer.len());
            let n = state
                .read_at(source, at, &mut buffer[..want])
                .ok_or("disk read failed")?;
            if n != want {
                return Err("short read, target left partial");
            }
            state.write_at_inner(target, at, &buffer[..want])?;
            at += want;
        }
        state.finish()?;
        Ok(size)
    }
}

/// Size of a regular file, so the editor can refuse what it cannot
/// hold instead of truncating it.
pub fn file_size(path: &[u8]) -> Option<u32> {
    if is_account_path(path) || is_trash_path(path) || root_place_protected(path, false) {
        return None;
    }
    let entry = state().ok()?.lookup(path)?;
    (!entry.info.directory).then_some(entry.info.size)
}

// ---- whole folders -------------------------------------------------------------
//
// One bounded tree plan behind folder copy, folder move and permanent
// folder deletion, so the three doors can never drift apart on what a
// folder may contain.  The whole tree is read and checked before the
// first byte moves: at most 128 entries under the folder, no cycle in
// its directory clusters, every chain whole and long enough for the
// size that names it, no EXE/EFI/DLL code (display name or short
// alias) and no account verifier anywhere inside, and no name Flow
// could not read whole.  Copy adds the writer's own shape -- plain
// names Flow writes whole, 2 MiB a file, 16 MiB the folder, and free clusters for
// all of it counted off the FAT first.  There is still no journal:
// a disk failure inside the writes can leave part of a copy, or part
// of a deletion done, and the status says exactly that.

#[derive(Clone, Copy)]
pub struct FolderStats {
    pub files: usize,
    /// The folder itself plus every folder under it.
    pub folders: usize,
    pub bytes: u64,
}

const MAX_TREE: usize = 128;
const MAX_TREE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum TreeUse {
    Copy,
    Move,
    Delete,
}

#[derive(Clone, Copy)]
struct TreeItem {
    rel: [u8; 256],
    len: usize,
    directory: bool,
    size: u32,
    cluster: u32,
    depth: usize,
}

const NO_TREE: TreeItem = TreeItem {
    rel: [0; 256],
    len: 0,
    directory: false,
    size: 0,
    cluster: 0,
    depth: 0,
};

/// The plan being executed.  Static for the same reason the copy
/// buffer is: disk work is one interrupts-off task at a time, and
/// 128 paths do not belong on a kernel stack.
static mut TREE: [TreeItem; MAX_TREE] = [NO_TREE; MAX_TREE];

fn tree_item(at: usize) -> TreeItem {
    unsafe { (*ptr::addr_of!(TREE))[at] }
}

fn joined(base: &[u8], rel: &[u8], out: &mut [u8; 384]) -> Option<usize> {
    let n = base.len() + 1 + rel.len();
    if n > out.len() {
        return None;
    }
    out[..base.len()].copy_from_slice(base);
    out[base.len()] = b'/';
    out[base.len() + 1..n].copy_from_slice(rel);
    Some(n)
}

impl State {
    fn chain_len(&self, first: u32) -> Result<usize, &'static str> {
        let mut cluster = first;
        for count in 1..=self.fat.clusters as usize + 1 {
            if !self.valid_cluster(cluster) {
                return Err("corrupt cluster chain, refusing");
            }
            let next = self.fat_get(cluster)?;
            if next >= 0x0fff_fff8 {
                return Ok(count);
            }
            cluster = next;
        }
        Err("corrupt cluster chain, refusing")
    }

    fn free_clusters(&self) -> Result<usize, &'static str> {
        let mut free = 0;
        let mut cluster = 2u32;
        while cluster < self.fat.clusters + 2 {
            let offset = cluster as u64 * 4;
            let sector = self.read_sector(self.fat.fat_start + offset / SECTOR)?;
            while cluster < self.fat.clusters + 2 && cluster as u64 * 4 / SECTOR == offset / SECTOR
            {
                if le32(&sector, (cluster as u64 * 4 % SECTOR) as usize) & 0x0fff_ffff == 0 {
                    free += 1;
                }
                cluster += 1;
            }
        }
        Ok(free)
    }

    /// The folder a whole-folder door may touch: FLOWDATA only, never
    /// the trash (unless the trash's own fixed door asked), the
    /// Mozilla roots, the account file or protected
    /// code, and really a folder.  Returns its raw entry and how
    /// many path components name it.
    fn folder_root(&self, path: &[u8], trash: bool) -> Result<(Raw, usize), &'static str> {
        guard_root_places(path, if trash { Door::Trash } else { Door::Normal })?;
        if is_trash_path(path) != trash {
            return Err("protected: the trash is only reached through the trash itself");
        }
        if is_roots_path(path) {
            return Err("protected: the Mozilla root store is never changed here");
        }
        if is_account_path(path) {
            return Err("protected: the account file is never changed here");
        }
        if !self.fat.writable {
            return Err("this disk is read-only (not FLOWDATA)");
        }
        let (parts, count) = split_path(path)?;
        let (parent, name) = self.parent_of(path, &parts, count)?;
        let entry = self
            .scan_dir(parent, name)?
            .found
            .ok_or("that folder does not exist")?;
        if entry.attributes & 0x10 == 0 {
            return Err("that is a file, not a folder");
        }
        if protected(name, Some(&entry.short)) || account_short(&entry.short) {
            return Err("protected: .EXE/.EFI/.DLL code is never changed here");
        }
        Ok((entry, count))
    }

    /// Read and check the whole tree under `root`, breadth first, so
    /// a copy can walk it forward (a folder before what it holds)
    /// and a deletion backward.  Nothing is written here.
    fn plan_tree(
        &self,
        root: u32,
        use_: TreeUse,
    ) -> Result<(usize, FolderStats, usize), &'static str> {
        self.chain_len(root)?;
        let mut count = 0usize;
        let mut stats = FolderStats {
            files: 0,
            folders: 1,
            bytes: 0,
        };
        let mut deepest = 0usize;
        let mut visited = [0u32; MAX_TREE + 1];
        visited[0] = root;
        let mut seen = 1usize;
        // Folders still to read: -1 is the root, anything else an
        // index into the plan.
        let mut queue = [-1i32; MAX_TREE + 1];
        let (mut head, mut tail) = (0usize, 1usize);
        while head < tail {
            let at = queue[head];
            head += 1;
            let (cluster, base, base_len, depth) = if at < 0 {
                (root, [0u8; 256], 0, 0)
            } else {
                let item = tree_item(at as usize);
                (item.cluster, item.rel, item.len, item.depth)
            };
            // One directory whole first: the reader's scan borrows
            // the DMA buffer, and checking a chain would move it.
            static mut HERE: [Entry; MAX_TREE + 1] = [Entry {
                info: NO_FILE,
                cluster: 0,
                location: (0, 0),
                short: [b' '; 11],
            }; MAX_TREE + 1];
            let here = unsafe { &mut *ptr::addr_of_mut!(HERE) };
            let mut found = 0usize;
            if !self.scan_checked(cluster, &mut |entry| {
                if found < here.len() { here[found] = entry; }
                found += 1;
                found <= MAX_TREE
            }) {
                return Err("folder could not be read whole; nothing changed");
            }
            if found > MAX_TREE || count + found > MAX_TREE {
                return Err("that folder holds more than 128 entries; nothing changed");
            }
            for i in 0..found {
                let entry = here[i];
                let name = &entry.info.name[..entry.info.name_len];
                if name.is_empty() {
                    return Err("that folder has a name Flow cannot read whole; nothing changed");
                }
                if protected(name, Some(&entry.short)) || account_short(&entry.short) {
                    return Err(
                        "protected EXE/EFI/DLL code or the account file is inside that folder; nothing changed",
                    );
                }
                if name
                    .iter()
                    .any(|&b| b < 0x20 || b == 0x7f || b"<>:\\\"|?*/".contains(&b))
                {
                    return Err("that folder has a name FAT forbids; nothing changed");
                }
                if use_ == TreeUse::Copy && validate_new_name(name).is_err() {
                    return Err("a name inside that folder cannot be written whole; nothing copied");
                }
                if depth + 1 > 6 {
                    return Err("that folder is nested too deep; nothing changed");
                }
                let mut item = NO_TREE;
                item.len = base_len + if base_len > 0 { 1 } else { 0 } + name.len();
                if item.len > item.rel.len() {
                    return Err("a path inside that folder is too long; nothing changed");
                }
                item.rel[..base_len].copy_from_slice(&base[..base_len]);
                if base_len > 0 {
                    item.rel[base_len] = b'/';
                }
                item.rel[item.len - name.len()..item.len].copy_from_slice(name);
                item.directory = entry.info.directory;
                item.size = entry.info.size;
                item.cluster = entry.cluster;
                item.depth = depth + 1;
                deepest = deepest.max(item.depth);
                if item.directory {
                    self.chain_len(item.cluster)?;
                    if visited[..seen].contains(&item.cluster) {
                        return Err("that folder's directories form a cycle; nothing changed");
                    }
                    visited[seen] = item.cluster;
                    seen += 1;
                    stats.folders += 1;
                    queue[tail] = count as i32;
                    tail += 1;
                } else {
                    if item.size > 0
                        && self.chain_len(item.cluster)?
                            < (item.size as usize).div_ceil(self.cluster_bytes())
                    {
                        return Err("a file inside that folder has a short chain; nothing changed");
                    }
                    if item.size == 0 && item.cluster != 0 {
                        self.chain_len(item.cluster)?;
                    }
                    stats.files += 1;
                    stats.bytes += item.size as u64;
                    if use_ == TreeUse::Copy && item.size as usize > MAX_FILE {
                        return Err(
                            "a file inside that folder is larger than 2 MiB; nothing copied",
                        );
                    }
                }
                unsafe { (*ptr::addr_of_mut!(TREE))[count] = item };
                count += 1;
            }
        }
        if use_ == TreeUse::Copy && stats.bytes > MAX_TREE_BYTES {
            return Err("that folder is larger than 16 MiB; nothing copied");
        }
        Ok((count, stats, deepest))
    }

    /// Where a folder may land: a free name, outside the
    /// folder itself (proved by directory clusters, so a long-name
    /// alias cannot talk its way in), and shallow enough that every
    /// path under it stays one Flow can name.
    fn folder_target(&self, root: u32, target: &[u8], deepest: usize, trash: bool) -> Result<u32, &'static str> {
        guard_root_places(target, if trash { Door::Trash } else { Door::Normal })?;
        if is_trash_path(target) != trash || is_roots_path(target) || is_account_path(target) {
            return Err("protected: that place is never written here");
        }
        let (parts, count) = split_path(target)?;
        if count + deepest > 8 {
            return Err("that place is too deep for everything inside the folder; nothing changed");
        }
        let mut cluster = self.fat.root_cluster;
        for &(a, b) in &parts[..count - 1] {
            if cluster == root {
                return Err("a folder cannot go inside itself; nothing changed");
            }
            let entry = self
                .scan_dir(cluster, &target[a..b])?
                .found
                .ok_or("a folder in that path does not exist")?;
            if entry.attributes & 0x10 == 0 {
                return Err("a folder in that path is a file");
            }
            cluster = entry.cluster;
        }
        if cluster == root {
            return Err("a folder cannot go inside itself; nothing changed");
        }
        let (a, b) = parts[count - 1];
        let name = &target[a..b];
        if protected(name, None) {
            return Err("protected: .EXE/.EFI/.DLL names are never written");
        }
        validate_new_name(name)?;
        if self.scan_dir(cluster, name)?.found.is_some() {
            return Err("that name already exists; nothing replaced, nothing changed");
        }
        Ok(cluster)
    }

    fn copy_folder_plan(
        &self,
        source: &[u8],
        target: &[u8],
    ) -> Result<(usize, FolderStats), &'static str> {
        let (root, _) = self.folder_root(source, false)?;
        let (count, stats, deepest) = self.plan_tree(root.cluster, TreeUse::Copy)?;
        self.folder_target(root.cluster, target, deepest, false)?;
        // Room for all of it before the first folder exists: the
        // data, a cluster a folder, and directory growth besides.
        let bytes = self.cluster_bytes();
        let mut needed = stats.folders + 1 + (count * 32).div_ceil(bytes) + stats.folders;
        for i in 0..count {
            let item = tree_item(i);
            if !item.directory {
                needed += (item.size as usize).div_ceil(bytes);
            }
        }
        if needed > self.free_clusters()? {
            return Err("the disk has no room for that whole folder; nothing copied");
        }
        Ok((count, stats))
    }

    /// The `..` entry a move has to rewrite, found and proved before
    /// anything moves: `.` must name the folder itself.
    fn dotdot(&self, root: u32) -> Result<Slot, &'static str> {
        let mut cluster = root;
        let mut dot = false;
        for _ in 0..1024 {
            if !self.valid_cluster(cluster) {
                return Err("corrupt directory chain, refusing");
            }
            for s in 0..self.fat.sectors_per_cluster {
                let lba = self.cluster_lba(cluster) + s;
                let sector = self.read_sector(lba)?;
                for offset in (0..512).step_by(32) {
                    let e = &sector[offset..offset + 32];
                    if e[0] == 0 {
                        return Err("that folder has no .. entry; nothing moved");
                    }
                    let named = ((le16(e, 20) as u32) << 16) | le16(e, 26) as u32;
                    if &e[..11] == b".          " {
                        dot = named == root && e[11] & 0x10 != 0;
                    } else if &e[..11] == b"..         " && e[11] & 0x10 != 0 {
                        if !dot {
                            return Err("that folder's . entry is damaged; nothing moved");
                        }
                        return Ok(Slot {
                            lba,
                            offset,
                            cluster,
                        });
                    }
                }
            }
            let next = self.fat_get(cluster)?;
            if next >= 0x0fff_fff8 {
                break;
            }
            cluster = next;
        }
        Err("that folder has no .. entry; nothing moved")
    }

    fn move_folder_plan(
        &self,
        source: &[u8],
        target: &[u8],
        from_trash: bool,
        to_trash: bool,
    ) -> Result<(FolderStats, Slot), &'static str> {
        let (root, _) = self.folder_root(source, from_trash)?;
        if self.path_has_flow_open(source) { return Err(super::FLOW_SHARING_VIOLATION); }
        let (_, stats, deepest) = self.plan_tree(root.cluster, TreeUse::Move)?;
        self.folder_target(root.cluster, target, deepest, to_trash)?;
        Ok((stats, self.dotdot(root.cluster)?))
    }

    fn delete_folder_plan(&self, source: &[u8], trash: bool) -> Result<(usize, FolderStats), &'static str> {
        let (root, components) = self.folder_root(source, trash)?;
        if self.path_has_flow_open(source) { return Err(super::FLOW_SHARING_VIOLATION); }
        let (count, stats, deepest) = self.plan_tree(root.cluster, TreeUse::Delete)?;
        if components + deepest > 8 {
            return Err("that folder is nested too deep to name whole; nothing deleted");
        }
        Ok((count, stats))
    }

    /// One empty folder gone: proved empty again here, its chain
    /// checked whole, the name marked deleted, then the clusters
    /// freed and flushed.  Only the whole-folder door calls this,
    /// after its plan emptied the folder deepest first.
    fn delete_empty_dir(&self, path: &[u8], trash: bool) -> Done {
        let (entry, _) = self.folder_root(path, trash)?;
        let mut inside = 0usize;
        self.scan(entry.cluster, &mut |_| {
            inside += 1;
            true
        });
        if inside > 0 {
            return Err("that folder is not empty; nothing deleted");
        }
        self.chain_len(entry.cluster)?;
        for slot in entry.lfn[..entry.lfn_count].iter().chain([&entry.slot]) {
            self.mark_deleted(*slot)?;
        }
        self.free_chain(entry.cluster)?;
        self.finish()
    }
}

fn log_folder(what: &[u8], path: &[u8], stats: FolderStats) {
    serial::write(what);
    serial::write(path);
    serial::write(b" files=");
    serial::num(stats.files as u64);
    serial::write(b" folders=");
    serial::num(stats.folders as u64);
    serial::write(b" bytes=");
    serial::num(stats.bytes);
    serial::write(b", flushed\n");
}

/// Would this folder copy whole?  Files asks for every selected
/// folder before the first selected byte moves.
pub fn folder_copy_check(source: &[u8], target: &[u8]) -> Result<FolderStats, &'static str> {
    Ok(state()?.copy_folder_plan(source, target)?.1)
}

pub fn folder_move_check(source: &[u8], target: &[u8]) -> Result<FolderStats, &'static str> {
    Ok(state()?.move_folder_plan(source, target, false, false)?.0)
}

pub fn folder_delete_check(source: &[u8]) -> Result<FolderStats, &'static str> {
    Ok(state()?.delete_folder_plan(source, false)?.1)
}

/// Free clusters and the bytes in one, counted off the FAT itself
/// (never the FSInfo hint).  Files asks once for a whole copy or
/// paste, so several folders and files that would each fit alone
/// cannot together start writing and run the disk out halfway.
/// The writer still allocates and refuses for itself; this only
/// moves the ordinary no-room answer before the first byte.
pub fn free_space() -> Result<(usize, usize), &'static str> {
    let state = state()?;
    Ok((state.free_clusters()?, state.cluster_bytes()))
}

/// Free and total data clusters, and logical sectors per cluster. Count the
/// mounted writable FLOWDATA FAT rather than guessing from partition size.
pub fn flowdata_space_geometry() -> Result<(u32, u32, u32), &'static str> {
    let state = state()?;
    let free = u32::try_from(state.free_clusters()?).map_err(|_| "too many free clusters")?;
    Ok((free, state.fat.clusters, state.fat.sectors_per_cluster as u32))
}

/// The native disk-space syscall cannot hold the interrupt gate
/// through an arbitrarily large FAT scan. No FSInfo hint is passed
/// off as an exact count when the mounted FAT exceeds the work budget.
pub fn bounded_flowdata_space_geometry(max_clusters: u32) -> Result<Option<(u32, u32, u32)>, &'static str> {
    let state = state()?;
    if !state.fat.flowdata || state.fat.clusters > max_clusters { return Ok(None); }
    flowdata_space_geometry().map(Some)
}

/// Copy a folder and everything inside it through the same guarded
/// writer as every single file, after the whole tree and the room
/// for it were checked.  A disk failure inside the writes can leave
/// part of the copy, and the error says so.
pub fn copy_folder(source: &[u8], target: &[u8]) -> Result<FolderStats, &'static str> {
    let state = state()?;
    let (count, stats) = state.copy_folder_plan(source, target)?;
    super::note_change(target);
    let stopped =
        "The folder copy stopped partway on a disk error; part of the copy is on the disk.";
    state
        .create_dir_inner(target, Door::Normal)
        .map_err(|_| stopped)?;
    for i in 0..count {
        let item = tree_item(i);
        let (mut from, mut to) = ([0u8; 384], [0u8; 384]);
        let (Some(n), Some(m)) = (
            joined(source, &item.rel[..item.len], &mut from),
            joined(target, &item.rel[..item.len], &mut to),
        ) else {
            return Err(stopped);
        };
        let done = if item.directory {
            state.create_dir_inner(&to[..m], Door::Normal)
        } else {
            state.copy_file_inner(&from[..n], &to[..m]).map(|_| ())
        };
        if let Err(why) = done {
            serial::write(b"storage: folder copy stopped: ");
            serial::write(why.as_bytes());
            serial::write(b"\n");
            return Err(stopped);
        }
    }
    log_folder(b"storage: copied folder ", target, stats);
    Ok(stats)
}

/// Delete a folder and everything inside it for good, deepest
/// first, after the whole tree was checked.  The caller has already
/// asked; this is never the trash and never a side effect.
pub fn delete_folder(source: &[u8]) -> Result<FolderStats, &'static str> {
    delete_folder_door(source, false)
}

/// The same whole-folder deletion for the trash's own fixed door,
/// which names an item number and never a caller's path.
fn delete_folder_door(source: &[u8], trash: bool) -> Result<FolderStats, &'static str> {
    let state = state()?;
    let (count, stats) = state.delete_folder_plan(source, trash)?;
    super::note_change(source);
    let stopped = "The folder deletion stopped partway on a disk error; what was deleted is gone.";
    for i in (0..count).rev() {
        let item = tree_item(i);
        let mut path = [0u8; 384];
        let Some(n) = joined(source, &item.rel[..item.len], &mut path) else {
            return Err(stopped);
        };
        let done = if item.directory {
            state.delete_empty_dir(&path[..n], trash)
        } else {
            state.delete_file_inner(&path[..n], if trash { Door::Trash } else { Door::Normal })
        };
        if let Err(why) = done {
            serial::write(b"storage: folder deletion stopped: ");
            serial::write(why.as_bytes());
            serial::write(b"\n");
            return Err(stopped);
        }
    }
    state.delete_empty_dir(source, trash).map_err(|_| stopped)?;
    log_folder(b"storage: deleted folder ", source, stats);
    Ok(stats)
}

// ---- the trash -------------------------------------------------------------------
//
// One folder, FLOWTRSH, and two fixed shapes inside it: Tnnnnnnn.DAT
// is the file or whole folder itself, renamed there with its
// chains, sizes and
// timestamps untouched, and Tnnnnnnn.INF is the small record of the
// path it came from.  Callers name an item number or a file outside
// the trash, never a path inside it, and the writer's own guard
// decides again underneath every operation here: FLOWDATA only,
// inside the partition, no code, never the account or the Mozilla
// roots, flushed before success.

pub const MAX_TRASH: usize = 32;
const TRASH_HEADER: &[u8] = b"FLOWTRASH1\n";
const TRASH_DAMAGED: &str =
    "The trash is damaged or was changed from another system; Flow will not guess.";

#[derive(Clone, Copy)]
pub struct TrashItem {
    pub id: u32,
    /// Where it lived, exactly as Files named it, like
    /// `DOCUMENTS/NOTES.TXT`.
    pub original: [u8; 192],
    pub original_len: usize,
    /// A file's bytes, or every file under a folder added up.
    pub size: u64,
    pub directory: bool,
    /// Files under a folder; 0 for a plain file.
    pub files: usize,
    /// FAT date and time words of the record: when it was trashed,
    /// exactly as stored, 0 when the disk says nothing.
    pub trashed_date: u16,
    pub trashed_time: u16,
}

pub const NO_TRASH_ITEM: TrashItem = TrashItem {
    id: 0,
    original: [0; 192],
    original_len: 0,
    size: 0,
    directory: false,
    files: 0,
    trashed_date: 0,
    trashed_time: 0,
};

fn trash_path(id: u32, record: bool) -> ([u8; 24], usize) {
    let mut out = [0u8; 24];
    out[..9].copy_from_slice(b"FLOWTRSH/");
    out[9] = b'T';
    let mut n = id;
    for i in (10..17).rev() {
        out[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    out[17..21].copy_from_slice(if record { b".INF" } else { b".DAT" });
    (out, 21)
}

/// `Tnnnnnnn.DAT` or `.INF`, and nothing else: an entry another
/// system planted in the folder is damage to name, not a file to
/// offer back.
fn trash_entry(name: &[u8]) -> Option<(u32, bool)> {
    if name.len() != 12 || name[0] != b'T' || name[8] != b'.' {
        return None;
    }
    let mut id = 0u32;
    for &b in &name[1..8] {
        if !b.is_ascii_digit() {
            return None;
        }
        id = id * 10 + (b - b'0') as u32;
    }
    let record = if &name[9..] == b"INF" {
        true
    } else if &name[9..] == b"DAT" {
        false
    } else {
        return None;
    };
    (id > 0).then_some((id, record))
}

/// A path the trash may hold and give back whole: a name Flow
/// writes whole (long/Arabic included) inside the record's
/// 192-byte path bound, no code, and none of the protected
/// places under either spelling.
fn trashable_path(path: &[u8]) -> Result<(), &'static str> {
    if path.is_empty() || path.len() > 192 {
        return Err("that path is too long for the trash record");
    }
    guard_root_places(path, Door::Normal)?;
    if is_trash_path(path) || is_roots_path(path) || is_account_path(path) {
        return Err("protected: that place is never trashed");
    }
    let (parts, count) = split_path(path)?;
    let (start, end) = parts[count - 1];
    let name = &path[start..end];
    if protected(name, None) {
        return Err("protected: .EXE/.EFI/.DLL code is never trashed here");
    }
    validate_new_name(name)?;
    Ok(())
}

impl State {
    /// Every whole item, in number order.  A record with no file is
    /// the power-cut shape the ordering allows, and is ignored; a
    /// file with no record, a record that does not parse whole, or
    /// a stranger in the folder is refused whole, because guessing
    /// where a deleted file belonged is worse than saying so.
    fn trash_items(&self, out: &mut [TrashItem; MAX_TRASH]) -> Result<usize, &'static str> {
        let Some(folder) = self.lookup(b"FLOWTRSH") else {
            return Ok(0);
        };
        if !folder.info.directory {
            return Err(TRASH_DAMAGED);
        }
        // (id, record, size, date, time), bounded well past a full
        // trash and its records so damage is named, never truncated.
        let mut found = [(0u32, false, 0u32, 0u16, 0u16, false, 0u32); MAX_TRASH * 2 + 16];
        let mut count = 0usize;
        let mut damaged = false;
        self.scan(folder.cluster, &mut |entry| {
            let name = &entry.info.name[..entry.info.name_len];
            match trash_entry(name) {
                Some((id, record)) if !(record && entry.info.directory) && count < found.len() => {
                    found[count] = (
                        id,
                        record,
                        entry.info.size,
                        entry.info.modified_date,
                        entry.info.modified_time,
                        entry.info.directory,
                        entry.cluster,
                    );
                    count += 1;
                }
                _ => damaged = true,
            }
            true
        });
        if damaged {
            return Err(TRASH_DAMAGED);
        }
        let mut items = 0usize;
        for &(id, record, size, _, _, directory, cluster) in &found[..count] {
            if record {
                continue;
            }
            let Some(&(_, _, record_size, date, time, _, _)) =
                found[..count].iter().find(|&&(i, r, ..)| i == id && r)
            else {
                return Err(TRASH_DAMAGED);
            };
            if items >= MAX_TRASH || record_size as usize > TRASH_HEADER.len() + 193 {
                return Err(TRASH_DAMAGED);
            }
            let (path, n) = trash_path(id, true);
            let mut bytes = [0u8; TRASH_HEADER.len() + 193];
            let read = self
                .read_at(&path[..n], 0, &mut bytes[..record_size as usize])
                .ok_or(TRASH_DAMAGED)?;
            let bytes = &bytes[..read];
            if read != record_size as usize
                || bytes.len() <= TRASH_HEADER.len() + 1
                || out[..items].iter().any(|item| item.id == id)
                || !bytes.starts_with(TRASH_HEADER)
                || bytes.last() != Some(&b'\n')
            {
                return Err(TRASH_DAMAGED);
            }
            let original = &bytes[TRASH_HEADER.len()..bytes.len() - 1];
            if original.contains(&b'\n') || original.contains(&b'\r') {
                return Err(TRASH_DAMAGED);
            }
            trashable_path(original).map_err(|_| TRASH_DAMAGED)?;
            let mut item = NO_TRASH_ITEM;
            item.id = id;
            item.original[..original.len()].copy_from_slice(original);
            item.original_len = original.len();
            item.directory = directory;
            if directory {
                // A trashed folder is offered back only whole: the
                // same bounded tree plan that let it in, so code
                // planted inside from another system, a cycle or a
                // short chain is damage to name, never to restore.
                let (_, stats, _) = self
                    .plan_tree(cluster, TreeUse::Delete)
                    .map_err(|_| TRASH_DAMAGED)?;
                item.size = stats.bytes;
                item.files = stats.files;
            } else {
                item.size = size as u64;
            }
            item.trashed_date = date;
            item.trashed_time = time;
            out[items] = item;
            items += 1;
        }
        // Number order, whatever order the directory held them in.
        for i in 1..items {
            let mut j = i;
            while j > 0 && out[j].id < out[j - 1].id {
                out.swap(j, j - 1);
                j -= 1;
            }
        }
        Ok(items)
    }

    fn trash_item(&self, id: u32) -> Result<TrashItem, &'static str> {
        let mut items = [NO_TRASH_ITEM; MAX_TRASH];
        let count = self.trash_items(&mut items)?;
        items[..count]
            .iter()
            .find(|item| item.id == id)
            .copied()
            .ok_or("that trash item is not there any more")
    }
}

pub fn trash_list(out: &mut [TrashItem; MAX_TRASH]) -> Result<usize, &'static str> {
    state()?.trash_items(out)
}

/// Would this file or folder go to the trash whole?  Files asks
/// for every selected row before the first one moves.  A folder
/// must pass the deletion plan at its own place too, so nothing
/// enters the trash that could not be named whole on the way back.
pub fn trash_check(path: &[u8]) -> Done {
    let state = state()?;
    trashable_path(path)?;
    let entry = state.lookup(path).ok_or("that file does not exist")?;
    if state.path_has_flow_open(path) { return Err(super::FLOW_SHARING_VIOLATION); }
    if entry.info.directory {
        state.delete_folder_plan(path, false)?;
        state.dotdot(entry.cluster)?;
    }
    Ok(())
}

/// Move one file or whole folder to the trash.  Metadata only, so
/// size does not matter and nothing is copied; a folder keeps its
/// tree, chains and timestamps and only its own entry and `..`
/// change.  The same name from two folders, or twice from one, is
/// two numbered items, never a replacement.
pub fn trash_file(path: &[u8]) -> Done {
    let state = state()?;
    trash_check(path)?;
    let entry = state.lookup(path).ok_or("that file does not exist")?;
    if state.lookup(b"FLOWTRSH").is_none() {
        state.create_dir_inner(b"FLOWTRSH", Door::Trash)?;
    }
    let mut items = [NO_TRASH_ITEM; MAX_TRASH];
    if state.trash_items(&mut items)? >= MAX_TRASH {
        return Err("the trash holds 32 items already; restore or empty some first");
    }
    let id = (1..=9999u32)
        .find(|&id| {
            let (data, dn) = trash_path(id, false);
            let (record, rn) = trash_path(id, true);
            state.lookup(&data[..dn]).is_none() && state.lookup(&record[..rn]).is_none()
        })
        .ok_or("no free trash number")?;
    let (record, rn) = trash_path(id, true);
    let (data, dn) = trash_path(id, false);
    let mut bytes = [0u8; TRASH_HEADER.len() + 193];
    bytes[..TRASH_HEADER.len()].copy_from_slice(TRASH_HEADER);
    bytes[TRASH_HEADER.len()..TRASH_HEADER.len() + path.len()].copy_from_slice(path);
    bytes[TRASH_HEADER.len() + path.len()] = b'\n';
    // The record first, the file second: a failure or a power cut
    // between them leaves a record listing ignores, never a file
    // with no way home.
    state.write_file_inner(
        &record[..rn],
        &bytes[..TRASH_HEADER.len() + path.len() + 1],
        Door::Trash,
    )?;
    if let Err(why) = state.rename_inner(path, &data[..dn], Door::Trash) {
        let _ = state.delete_file_inner(&record[..rn], Door::Trash);
        return Err(why);
    }
    serial::write(b"storage: trashed ");
    serial::write(path);
    serial::write(b" item=");
    serial::num(id as u64);
    serial::write(if entry.info.directory { b" folder" } else { b" bytes=" });
    if !entry.info.directory {
        serial::num(entry.info.size as u64);
    }
    serial::write(b" (metadata only, nothing copied)\n");
    super::note_change(path);
    Ok(())
}

/// Give one item back its exact old path.  A name taken since, or a
/// folder that is gone, is a refusal with the item still safe in
/// the trash; nothing is replaced and no folder is invented.
pub fn trash_restore(id: u32) -> Done {
    let state = state()?;
    let item = state.trash_item(id)?;
    let original = &item.original[..item.original_len];
    if state.lookup(original).is_some() {
        return Err("the original name is taken now; nothing replaced, still in the trash");
    }
    if let Some(slash) = original.iter().rposition(|&b| b == b'/' || b == b'\\') {
        match state.lookup(&original[..slash]) {
            Some(parent) if parent.info.directory => {}
            _ => return Err("the original folder is gone; still in the trash"),
        }
    }
    let (data, dn) = trash_path(id, false);
    let (record, rn) = trash_path(id, true);
    state.rename_inner(&data[..dn], original, Door::Trash)?;
    // The file is home; a record that would not go is the ignored
    // power-cut shape, not a failed restore.
    let _ = state.delete_file_inner(&record[..rn], Door::Trash);
    serial::write(b"storage: restored ");
    serial::write(original);
    serial::write(b" item=");
    serial::num(id as u64);
    serial::write(b" bytes=");
    serial::num(item.size);
    serial::write(b"\n");
    super::note_change(original);
    Ok(())
}

/// One item gone for good: the file's chain freed by the guarded
/// writer, then its record.  The caller asked first.
pub fn trash_delete(id: u32) -> Done {
    let state = state()?;
    let item = state.trash_item(id)?;
    let (data, dn) = trash_path(id, false);
    let (record, rn) = trash_path(id, true);
    if item.directory {
        // Whole tree checked again inside, deepest first.  The
        // record goes only after, so a failure partway leaves the
        // item named rather than orphaned.
        delete_folder_door(&data[..dn], true)?;
    } else {
        state.delete_file_inner(&data[..dn], Door::Trash)?;
    }
    let _ = state.delete_file_inner(&record[..rn], Door::Trash);
    serial::write(b"storage: trash deleted for good ");
    serial::write(&item.original[..item.original_len]);
    serial::write(b" item=");
    serial::num(id as u64);
    serial::write(b"\n");
    super::note_change(&item.original[..item.original_len]);
    Ok(())
}

/// Everything gone for good, item by item through the same door,
/// and how many there were.  The caller asked first.
pub fn trash_empty() -> Result<usize, &'static str> {
    let state = state()?;
    let mut items = [NO_TRASH_ITEM; MAX_TRASH];
    let count = state.trash_items(&mut items)?;
    for item in &items[..count] {
        trash_delete(item.id)?;
    }
    serial::write(b"storage: trash emptied items=");
    serial::num(count as u64);
    serial::write(b"\n");
    Ok(count)
}
