//! Read-only NTFS, original code, as the second volume (drive D:
//! for Windows programs, its own place in Files).
//!
//! the author's rustyfiles agreement needs the filesystem his real
//! disks actually carry, and that is NTFS.  This module reads it
//! and only reads it: there is no write path here at all, so a
//! Flow bug cannot damage a Windows volume.  Writing stays exactly
//! where it was -- the guarded FLOWDATA writer in storage_write.rs.
//!
//! What is real: the boot sector is validated (OEM name, sector and
//! cluster geometry, MFT and MFT-mirror locations, record sizes,
//! the 0x55AA signature), the $MFT's own $DATA runlist is decoded
//! and bounds-checked, every MFT record and INDX block passes its
//! update-sequence (fixup) check before a byte of it is trusted,
//! directories are walked through their $INDEX_ROOT and
//! $INDEX_ALLOCATION B-tree blocks, names come back as UTF-8 from
//! the Win32/POSIX $FILE_NAME (Arabic and long names included),
//! and file data is read from resident values and from
//! non-resident runlists, sparse runs included.  The volume label
//! is read from $Volume, and a dirty volume is named in the log
//! and still only read.
//!
//! Named limits, refused rather than guessed: compressed or
//! encrypted attributes, attribute lists that spill into extension
//! records, alternate named $DATA streams (the unnamed stream is
//! the file), reparse points as anything but a listed name, and
//! any record whose fixup does not check out.  One NTFS volume at
//! a time: the first valid one found on the mounted disk or the
//! AHCI inventory.

use super::{le16, le32, le64, ptr, serial, Disk, Partition};

/// One NTFS directory entry, name as UTF-8.  NTFS names run to 255
/// UTF-16 units; 128 UTF-8 bytes hold every Arabic name the author
/// is likely to meet, and a longer one is truncated at a character
/// boundary and still listed, never dropped.
#[derive(Clone, Copy)]
pub struct NtfsEntry {
    pub name: [u8; 128],
    pub name_len: usize,
    /// The real name did not fit 128 UTF-8 bytes and `name` is a
    /// cut prefix of it: listed, but no caller may open, copy or
    /// preview by that prefix as if it were the whole name.
    pub name_truncated: bool,
    pub size: u64,
    pub directory: bool,
    /// FILETIME (100 ns since 1601) of last modification, 0 when
    /// the disk says nothing.
    pub modified: u64,
}

pub const NO_NTFS_ENTRY: NtfsEntry = NtfsEntry {
    name: [0; 128],
    name_len: 0,
    name_truncated: false,
    size: 0,
    directory: false,
    modified: 0,
};

#[derive(Clone, Copy)]
pub struct NtfsVolume {
    pub label: [u8; 64],
    pub label_len: usize,
    pub sectors: u64,
    pub cluster_bytes: u32,
}

#[derive(Clone, Copy)]
struct Run {
    lcn: i64, // -1: sparse
    clusters: u64,
}

const MAX_MFT_RUNS: usize = 8;

#[derive(Clone, Copy)]
struct Ntfs {
    disk: Disk,
    partition_start: u64,
    sectors_per_cluster: u64,
    total_sectors: u64,
    record_size: usize,
    index_block_size: usize,
    mft_runs: [Run; MAX_MFT_RUNS],
    mft_run_count: usize,
    mft_bytes: u64,
    label: [u8; 64],
    label_len: usize,
    dirty: bool,
}

static mut NTFS: Option<Ntfs> = None;

fn ntfs() -> Option<&'static Ntfs> {
    unsafe { (*ptr::addr_of!(NTFS)).as_ref() }
}

pub fn ntfs_volume() -> Option<NtfsVolume> {
    let n = ntfs()?;
    Some(NtfsVolume {
        label: n.label,
        label_len: n.label_len,
        sectors: n.total_sectors,
        cluster_bytes: (n.sectors_per_cluster * 512) as u32,
    })
}

// ---- low-level reads ---------------------------------------------------------

impl Ntfs {
    fn cluster_lba(&self, lcn: u64) -> u64 {
        self.partition_start + lcn * self.sectors_per_cluster
    }

    /// Read `count` sectors at an absolute LBA into `out`
    /// (out.len() == count * 512), through the shared DMA buffer.
    fn read_sectors_into(&self, lba: u64, out: &mut [u8]) -> bool {
        let mut done = 0usize;
        while done < out.len() {
            let chunk = (out.len() - done).min(64 * 1024);
            if !self
                .disk
                .read_sectors(lba + (done / 512) as u64, (chunk / 512) as u64)
            {
                return false;
            }
            out[done..done + chunk].copy_from_slice(self.disk.dma_bytes(0, chunk));
            done += chunk;
        }
        true
    }

    /// One MFT record by number, fixup checked and applied.
    /// Returns the record size; `buf` must hold 4096 bytes.
    fn read_record(&self, number: u64, buf: &mut [u8; 4096]) -> Option<usize> {
        let byte_offset = number.checked_mul(self.record_size as u64)?;
        if byte_offset + self.record_size as u64 > self.mft_bytes {
            return None;
        }
        // Walk the $MFT runlist to the cluster holding this record.
        let cluster_bytes = self.sectors_per_cluster * 512;
        let mut cluster_index = byte_offset / cluster_bytes;
        let within = (byte_offset % cluster_bytes) as usize;
        let mut lcn = None;
        for run in &self.mft_runs[..self.mft_run_count] {
            if cluster_index < run.clusters {
                if run.lcn < 0 {
                    return None; // a sparse $MFT is damage, not a volume
                }
                lcn = Some(run.lcn as u64 + cluster_index);
                break;
            }
            cluster_index -= run.clusters;
        }
        let lba = self.cluster_lba(lcn?) + (within / 512) as u64;
        let sectors = self.record_size / 512;
        if !self.read_sectors_into(lba, &mut buf[..self.record_size]) {
            return None;
        }
        let _ = sectors;
        if &buf[..4] != b"FILE" {
            return None;
        }
        apply_fixup(&mut buf[..self.record_size])?;
        // In use, and this is the record we asked for (the number
        // is stored from NTFS 3.1; a zero there is an old volume,
        // not a mismatch).
        if le16(buf, 22) & 1 == 0 {
            return None;
        }
        let stored = le32(buf, 44) as u64;
        if stored != 0 && stored != number {
            return None;
        }
        Some(self.record_size)
    }
}

/// The update sequence array: the last two bytes of every sector
/// must equal the sequence number, and are replaced by the saved
/// originals.  A record that fails this is torn or corrupt and is
/// refused whole.
fn apply_fixup(buf: &mut [u8]) -> Option<()> {
    let usa_offset = le16(buf, 4) as usize;
    let usa_count = le16(buf, 6) as usize;
    let sectors = buf.len() / 512;
    if usa_count != sectors + 1 || usa_offset + usa_count * 2 > buf.len() {
        return None;
    }
    let usn = le16(buf, usa_offset);
    for sector in 0..sectors {
        let end = sector * 512 + 510;
        if le16(buf, end) != usn {
            return None;
        }
        let saved = le16(buf, usa_offset + 2 + sector * 2);
        buf[end..end + 2].copy_from_slice(&saved.to_le_bytes());
    }
    Some(())
}

// ---- attributes ----------------------------------------------------------------

struct Attr<'a> {
    kind: u32,
    name: &'a [u8], // UTF-16LE bytes, may be empty
    flags: u16,
    resident: Option<&'a [u8]>,
    /// Non-resident: (lowest_vcn, highest_vcn, runlist, data_size,
    /// initialized_size).
    nonresident: Option<(u64, u64, &'a [u8], u64, u64)>,
}

/// Iterate the attributes of one record.  The visitor returns
/// false to stop.  A malformed attribute ends the walk: what was
/// already seen stays seen, nothing past damage is trusted.
fn each_attr(record: &[u8], visit: &mut dyn FnMut(Attr) -> bool) {
    let mut at = le16(record, 20) as usize;
    loop {
        if at + 16 > record.len() {
            return;
        }
        let kind = le32(record, at);
        if kind == 0xffff_ffff {
            return;
        }
        let len = le32(record, at + 4) as usize;
        if len < 16 || at + len > record.len() {
            return;
        }
        let body = &record[at..at + len];
        let name_len = body[9] as usize;
        let name_off = le16(body, 10) as usize;
        let name = if name_len > 0 && name_off + name_len * 2 <= body.len() {
            &body[name_off..name_off + name_len * 2]
        } else {
            &[]
        };
        let (resident, nonresident) = if body[8] == 0 {
            if len < 24 {
                return;
            }
            let value_len = le32(body, 16) as usize;
            let value_off = le16(body, 20) as usize;
            if value_off + value_len > body.len() {
                return;
            }
            (Some(&body[value_off..value_off + value_len]), None)
        } else {
            if len < 64 {
                return;
            }
            let runlist_off = le16(body, 32) as usize;
            if runlist_off > body.len() {
                return;
            }
            (
                None,
                Some((
                    le64(body, 16),
                    le64(body, 24),
                    &body[runlist_off..],
                    le64(body, 48),
                    le64(body, 56),
                )),
            )
        };
        let attr = Attr {
            kind,
            name,
            flags: le16(body, 12),
            resident,
            nonresident,
        };
        if !visit(attr) {
            return;
        }
        at += len;
    }
}

/// Decode a runlist into (lcn, clusters) runs; sparse runs carry
/// lcn -1.  Every run is bounds-checked against the volume.
fn decode_runs(
    runlist: &[u8],
    total_clusters: u64,
    out: &mut [Run],
) -> Option<usize> {
    let mut at = 0usize;
    let mut lcn: i64 = 0;
    let mut count = 0usize;
    loop {
        let header = *runlist.get(at)?;
        if header == 0 {
            return Some(count);
        }
        let len_bytes = (header & 0x0f) as usize;
        let off_bytes = (header >> 4) as usize;
        if len_bytes == 0 || len_bytes > 8 || off_bytes > 8 || at + 1 + len_bytes + off_bytes > runlist.len() {
            return None;
        }
        let mut clusters: u64 = 0;
        for i in 0..len_bytes {
            clusters |= (runlist[at + 1 + i] as u64) << (8 * i);
        }
        if clusters == 0 || clusters > total_clusters {
            return None;
        }
        let run_lcn = if off_bytes == 0 {
            -1
        } else {
            let mut delta: i64 = 0;
            for i in 0..off_bytes {
                delta |= (runlist[at + 1 + len_bytes + i] as i64) << (8 * i);
            }
            // Sign-extend from the last offset byte.
            let shift = 64 - 8 * off_bytes;
            delta = (delta << shift) >> shift;
            lcn += delta;
            if lcn < 0 || lcn as u64 + clusters > total_clusters {
                return None;
            }
            lcn
        };
        if count >= out.len() {
            return None; // more runs than we hold: named limit
        }
        out[count] = Run {
            lcn: run_lcn,
            clusters,
        };
        count += 1;
        at += 1 + len_bytes + off_bytes;
    }
}

// ---- names ---------------------------------------------------------------------

/// UTF-16LE to UTF-8 into `out`, truncating at a character
/// boundary.  Returns (bytes written, truncated): truncated is
/// true only when a real character did not fit, so a name of
/// exactly `out.len()` bytes is whole, not suspect.
fn utf16_to_utf8(units: &[u8], out: &mut [u8]) -> (usize, bool) {
    let mut written = 0usize;
    let mut i = 0usize;
    while i + 1 < units.len() {
        let mut unit = le16(units, i) as u32;
        i += 2;
        if (0xd800..0xdc00).contains(&unit) {
            if i + 1 < units.len() {
                let low = le16(units, i) as u32;
                if (0xdc00..0xe000).contains(&low) {
                    unit = 0x10000 + ((unit - 0xd800) << 10) + (low - 0xdc00);
                    i += 2;
                } else {
                    unit = 0xfffd;
                }
            } else {
                unit = 0xfffd;
            }
        } else if (0xdc00..0xe000).contains(&unit) {
            unit = 0xfffd;
        }
        if unit == 0 {
            break;
        }
        let mut tmp = [0u8; 4];
        let n = encode_utf8(unit, &mut tmp);
        if written + n > out.len() {
            return (written, true);
        }
        out[written..written + n].copy_from_slice(&tmp[..n]);
        written += n;
    }
    (written, false)
}

fn encode_utf8(unit: u32, out: &mut [u8; 4]) -> usize {
    if unit < 0x80 {
        out[0] = unit as u8;
        1
    } else if unit < 0x800 {
        out[0] = 0xc0 | (unit >> 6) as u8;
        out[1] = 0x80 | (unit & 0x3f) as u8;
        2
    } else if unit < 0x10000 {
        out[0] = 0xe0 | (unit >> 12) as u8;
        out[1] = 0x80 | ((unit >> 6) & 0x3f) as u8;
        out[2] = 0x80 | (unit & 0x3f) as u8;
        3
    } else {
        out[0] = 0xf0 | (unit >> 18) as u8;
        out[1] = 0x80 | ((unit >> 12) & 0x3f) as u8;
        out[2] = 0x80 | ((unit >> 6) & 0x3f) as u8;
        out[3] = 0x80 | (unit & 0x3f) as u8;
        4
    }
}

/// Name equality for lookup: ASCII folds case (NTFS Win32 names
/// are case-insensitive), everything else compares exactly.
fn name_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x.eq_ignore_ascii_case(y))
}

/// The best $FILE_NAME of a record: Win32/POSIX over DOS-only.
fn best_file_name(record: &[u8]) -> Option<NtfsEntry> {
    let mut best: Option<(u8, NtfsEntry)> = None;
    each_attr(record, &mut |attr| {
        if attr.kind != 0x30 {
            return true;
        }
        let Some(value) = attr.resident else {
            return true;
        };
        if let Some((namespace, entry)) = parse_file_name(value) {
            let rank = if namespace == 2 { 0 } else { 1 };
            if best.as_ref().is_none_or(|(r, _)| rank > *r) {
                best = Some((rank, entry));
            }
        }
        true
    });
    best.map(|(_, entry)| entry)
}

fn parse_file_name(value: &[u8]) -> Option<(u8, NtfsEntry)> {
    if value.len() < 66 {
        return None;
    }
    let name_units = value[64] as usize;
    let namespace = value[65];
    if 66 + name_units * 2 > value.len() {
        return None;
    }
    let mut entry = NO_NTFS_ENTRY;
    let (name_len, truncated) =
        utf16_to_utf8(&value[66..66 + name_units * 2], &mut entry.name);
    entry.name_len = name_len;
    entry.name_truncated = truncated;
    entry.size = le64(value, 48);
    entry.directory = le32(value, 56) & 0x1000_0000 != 0;
    entry.modified = le64(value, 16);
    Some((namespace, entry))
}

// ---- directory walking -----------------------------------------------------------

/// Every entry of one directory record: $INDEX_ROOT entries first,
/// then each INDX block of $INDEX_ALLOCATION.  The visitor gets
/// (record number, entry) and returns false to stop.
fn scan_directory(
    n: &Ntfs,
    record: &[u8],
    visit: &mut dyn FnMut(u64, NtfsEntry) -> bool,
) {
    let mut stopped = false;
    let mut allocation: Option<(u64, u64, [u8; 512], usize, u64)> = None;
    each_attr(record, &mut |attr| {
        if stopped {
            return false;
        }
        // Only the $I30 index is the directory; other indexes
        // (object ids, reparse) are not names to list.
        let is_i30 = attr.name.len() == 8
            && utf16_eq_ascii(attr.name, b"$I30");
        match attr.kind {
            0x90 if is_i30 => {
                if let Some(value) = attr.resident {
                    if value.len() >= 32 && le32(value, 0) == 0x30 {
                        scan_index_entries(&value[16..], visit, &mut stopped);
                    }
                }
            }
            0xa0 if is_i30 => {
                if let Some((lowest, highest, runlist, size, _)) = attr.nonresident {
                    let mut copy = [0u8; 512];
                    let take = runlist.len().min(copy.len());
                    copy[..take].copy_from_slice(&runlist[..take]);
                    allocation = Some((lowest, highest, copy, take, size));
                }
            }
            _ => {}
        }
        !stopped
    });
    if stopped {
        return;
    }
    let Some((lowest, _highest, runlist, runlist_len, size)) = allocation else {
        return;
    };
    if lowest != 0 {
        return; // extension-record index: named limit
    }
    let total_clusters = n.total_sectors / n.sectors_per_cluster;
    let mut runs = [Run {
        lcn: -1,
        clusters: 0,
    }; 32];
    let Some(run_count) = decode_runs(&runlist[..runlist_len], total_clusters, &mut runs)
    else {
        return;
    };
    let block = n.index_block_size;
    let mut buf = [0u8; 4096];
    let mut offset = 0u64;
    while offset + block as u64 <= size && !stopped {
        if !read_runs_at(n, &runs[..run_count], offset, &mut buf[..block]) {
            return;
        }
        if &buf[..4] == b"INDX" && apply_fixup(&mut buf[..block]).is_some() {
            // Index header sits at 24 in an INDX block.
            scan_index_entries(&buf[24..block], visit, &mut stopped);
        }
        offset += block as u64;
    }
}

fn utf16_eq_ascii(units: &[u8], ascii: &[u8]) -> bool {
    units.len() == ascii.len() * 2
        && ascii
            .iter()
            .enumerate()
            .all(|(i, &b)| le16(units, i * 2) == b as u16)
}

/// Index entries after an index header (entries offset is relative
/// to the header start, which is where `header` begins).
fn scan_index_entries(
    header: &[u8],
    visit: &mut dyn FnMut(u64, NtfsEntry) -> bool,
    stopped: &mut bool,
) {
    if header.len() < 16 {
        return;
    }
    let mut at = le32(header, 0) as usize;
    let used = (le32(header, 4) as usize).min(header.len());
    while at + 16 <= used {
        let entry = &header[at..];
        let entry_len = le16(entry, 8) as usize;
        let content_len = le16(entry, 10) as usize;
        let flags = le32(entry, 12);
        if entry_len < 16 || at + entry_len > header.len() {
            return;
        }
        if flags & 2 != 0 {
            return; // end marker
        }
        if content_len >= 66 && 16 + content_len <= entry_len {
            if let Some((namespace, parsed)) = parse_file_name(&entry[16..16 + content_len]) {
                // DOS-only aliases would double every long name.
                if namespace != 2 {
                    let record_number = le64(entry, 0) & 0x0000_ffff_ffff_ffff;
                    if !visit(record_number, parsed) {
                        *stopped = true;
                        return;
                    }
                }
            }
        }
        at += entry_len;
    }
}

/// Read `out` at byte `offset` of a non-resident attribute's runs.
fn read_runs_at(n: &Ntfs, runs: &[Run], offset: u64, out: &mut [u8]) -> bool {
    let cluster_bytes = n.sectors_per_cluster * 512;
    let mut done = 0usize;
    let mut pos = offset;
    while done < out.len() {
        let mut cluster_index = pos / cluster_bytes;
        let within = (pos % cluster_bytes) as usize;
        let mut found = None;
        for run in runs {
            if cluster_index < run.clusters {
                found = Some((run.lcn, run.clusters - cluster_index));
                break;
            }
            cluster_index -= run.clusters;
        }
        let Some((lcn, run_left)) = found else {
            return false;
        };
        let take = (out.len() - done)
            .min((run_left * cluster_bytes) as usize - within);
        if lcn < 0 {
            out[done..done + take].fill(0);
        } else {
            let lba = n.cluster_lba(lcn as u64 + cluster_index) + (within / 512) as u64;
            let byte_in_sector = within % 512;
            let sectors = (byte_in_sector + take).div_ceil(512);
            // Through the DMA buffer in bounded pieces.
            let mut copied = 0usize;
            while copied < take {
                let piece = (take - copied).min(64 * 1024 - 512);
                let piece_sectors = (byte_in_sector + piece).div_ceil(512).max(1);
                let _ = sectors;
                if !n.disk.read_sectors(
                    lba + (copied / 512) as u64,
                    piece_sectors as u64,
                ) {
                    return false;
                }
                let from = if copied == 0 { byte_in_sector } else { 0 };
                out[done + copied..done + copied + piece]
                    .copy_from_slice(n.disk.dma_bytes(from, piece));
                copied += piece;
            }
        }
        done += take;
        pos += take as u64;
    }
    true
}

// ---- path lookup -----------------------------------------------------------------

/// Resolve a UTF-8 path ("" or "/" is the root) to a record
/// number.  Components split on / and \.
fn lookup(n: &Ntfs, path: &[u8]) -> Option<u64> {
    let mut current = 5u64; // the root directory, always record 5
    let mut buf = [0u8; 4096];
    for component in path.split(|&b| b == b'/' || b == b'\\') {
        if component.is_empty() || component == b"." {
            continue;
        }
        if component == b".." {
            return None; // no parent pointers are trusted here
        }
        let size = n.read_record(current, &mut buf)?;
        if le16(&buf, 22) & 2 == 0 {
            return None; // not a directory
        }
        let record = &buf[..size];
        // Copy the record: scan_directory reads INDX blocks through
        // the same DMA buffer the record came from, but the record
        // itself is already in `buf`, so only the borrow matters.
        let mut found = None;
        scan_directory(n, record, &mut |number, entry| {
            if name_eq(&entry.name[..entry.name_len], component) {
                found = Some(number);
                false
            } else {
                true
            }
        });
        current = found?;
    }
    Some(current)
}

fn record_entry(n: &Ntfs, number: u64) -> Option<NtfsEntry> {
    let mut buf = [0u8; 4096];
    let size = n.read_record(number, &mut buf)?;
    let mut entry = best_file_name(&buf[..size])?;
    entry.directory = le16(&buf, 22) & 2 != 0;
    if !entry.directory {
        // The unnamed $DATA size is the truth; $FILE_NAME can lag.
        each_attr(&buf[..size], &mut |attr| {
            if attr.kind == 0x80 && attr.name.is_empty() {
                entry.size = match (attr.resident, attr.nonresident) {
                    (Some(value), _) => value.len() as u64,
                    (_, Some((_, _, _, size, _))) => size,
                    _ => entry.size,
                };
                return false;
            }
            true
        });
    }
    Some(entry)
}

// ---- public doors ------------------------------------------------------------------

/// List one NTFS directory.  Returns (written, total): total
/// counts every real entry, so a caller paging through a huge
/// folder knows the whole size without holding it.  `skip` pages.
/// System $-files hide at the root, as on Windows.
pub fn ntfs_list_dir(
    path: &[u8],
    skip: usize,
    out: &mut [NtfsEntry],
) -> (usize, usize) {
    let Some(n) = ntfs() else {
        return (0, 0);
    };
    let Some(number) = lookup(n, path) else {
        return (0, 0);
    };
    let mut buf = [0u8; 4096];
    let Some(size) = n.read_record(number, &mut buf) else {
        return (0, 0);
    };
    if le16(&buf, 22) & 2 == 0 {
        return (0, 0);
    }
    let at_root = number == 5;
    let mut total = 0usize;
    let mut written = 0usize;
    scan_directory(n, &buf[..size], &mut |_, entry| {
        if (at_root && entry.name_len > 0 && entry.name[0] == b'$')
            || &entry.name[..entry.name_len] == b"."
            || &entry.name[..entry.name_len] == b".."
        {
            return true;
        }
        if total >= skip && written < out.len() {
            out[written] = entry;
            written += 1;
        }
        total += 1;
        true
    });
    (written, total)
}

/// Sorted, searched paging over an NTFS folder, the same shape
/// as storage::list_dir_sorted_page: matches stream into a
/// bounded static cache (2048 entries), sorted once per
/// (path, needle, sort), pages copied out, total exact.
pub const MAX_NTFS_CACHE: usize = 2048;
static mut NTFS_CACHE: [NtfsEntry; MAX_NTFS_CACHE] = [NO_NTFS_ENTRY; MAX_NTFS_CACHE];
static mut NTFS_CACHE_ORDER: [u16; MAX_NTFS_CACHE] = [0; MAX_NTFS_CACHE];
static mut NTFS_CACHE_COUNT: usize = 0;
static mut NTFS_CACHE_TOTAL: usize = 0;
static mut NTFS_CACHE_KEY: ([u8; 160], usize, [u8; 32], usize, u8, bool) =
    // Sort 255 is no real sort: the first root listing (empty
    // path, empty search, sort 0) must not match an empty cache.
    ([0; 160], 0, [0; 32], 0, 255, false);


fn extension_of<'a>(x: &'a NtfsEntry) -> &'a [u8] {
    let name = &x.name[..x.name_len];
    match name.iter().rposition(|&c| c == b'.') {
        Some(i) => &name[i + 1..],
        None => &[][..],
    }
}

fn ntfs_entry_order(
    a: &NtfsEntry,
    b: &NtfsEntry,
    sort: u8,
    desc: bool,
) -> core::cmp::Ordering {
    use core::cmp::Ordering;
    if a.directory != b.directory {
        return if a.directory {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    let name_cmp = |x: &NtfsEntry, y: &NtfsEntry| {
        x.name[..x.name_len]
            .iter()
            .map(|c| c.to_ascii_uppercase())
            .cmp(y.name[..y.name_len].iter().map(|c| c.to_ascii_uppercase()))
    };
    let ord = match sort {
        1 => a.size.cmp(&b.size).then_with(|| name_cmp(a, b)),
        2 => extension_of(a)
            .iter()
            .map(|c| c.to_ascii_uppercase())
            .cmp(extension_of(b).iter().map(|c| c.to_ascii_uppercase()))
            .then_with(|| name_cmp(a, b)),
        _ => name_cmp(a, b),
    };
    if desc {
        ord.reverse()
    } else {
        ord
    }
}

pub fn ntfs_list_dir_sorted_page(
    path: &[u8],
    needle: &[u8],
    sort: u8,
    desc: bool,
    skip: usize,
    out: &mut [NtfsEntry],
) -> (usize, usize) {
    let Some(n) = ntfs() else {
        return (0, 0);
    };
    let key_matches = unsafe {
        let key = &*ptr::addr_of!(NTFS_CACHE_KEY);
        key.1 == path.len()
            && &key.0[..key.1] == path
            && key.3 == needle.len()
            && &key.2[..key.3] == needle
            && key.4 == sort
            && key.5 == desc
    };
    if !key_matches {
        let Some(number) = lookup(n, path) else {
            return (0, 0);
        };
        let mut buf = [0u8; 4096];
        let Some(size) = n.read_record(number, &mut buf) else {
            return (0, 0);
        };
        if le16(&buf, 22) & 2 == 0 {
            return (0, 0);
        }
        let at_root = number == 5;
        let mut count = 0usize;
        let mut total = 0usize;
        scan_directory(n, &buf[..size], &mut |_, entry| {
            if (at_root && entry.name_len > 0 && entry.name[0] == b'$')
                || &entry.name[..entry.name_len] == b"."
                || &entry.name[..entry.name_len] == b".."
            {
                return true;
            }
            let name = &entry.name[..entry.name_len];
            let hit = needle.is_empty()
                || name.windows(needle.len()).any(|window| {
                    window
                        .iter()
                        .zip(needle)
                        .all(|(a, b)| a.eq_ignore_ascii_case(b))
                });
            if hit {
                if count < MAX_NTFS_CACHE {
                    unsafe {
                        (*ptr::addr_of_mut!(NTFS_CACHE))[count] = entry;
                        (*ptr::addr_of_mut!(NTFS_CACHE_ORDER))[count] = count as u16;
                    }
                    count += 1;
                }
                total += 1;
            }
            true
        });
        for i in 1..count {
            let mut j = i;
            while j > 0 {
                let (a, b) = unsafe {
                    let order = &*ptr::addr_of!(NTFS_CACHE_ORDER);
                    let cache = &*ptr::addr_of!(NTFS_CACHE);
                    (cache[order[j - 1] as usize], cache[order[j] as usize])
                };
                if ntfs_entry_order(&a, &b, sort, desc) != core::cmp::Ordering::Greater {
                    break;
                }
                unsafe {
                    (*ptr::addr_of_mut!(NTFS_CACHE_ORDER)).swap(j - 1, j);
                }
                j -= 1;
            }
        }
        unsafe {
            *ptr::addr_of_mut!(NTFS_CACHE_COUNT) = count;
            *ptr::addr_of_mut!(NTFS_CACHE_TOTAL) = total;
            let key = &mut *ptr::addr_of_mut!(NTFS_CACHE_KEY);
            // As the FAT cache: a D: path past 160 bytes (Files
            // allows 192) is never cached under a cut key, whose
            // next compare would slice past the buffer.
            key.0 = [0; 160];
            key.0[..path.len().min(160)].copy_from_slice(&path[..path.len().min(160)]);
            key.1 = if path.len() <= 160 { path.len() } else { usize::MAX };
            key.2 = [0; 32];
            key.2[..needle.len().min(32)].copy_from_slice(&needle[..needle.len().min(32)]);
            key.3 = if needle.len() <= 32 { needle.len() } else { usize::MAX };
            key.4 = sort;
            key.5 = desc;
        }
    }
    let (count, total) = unsafe {
        (
            *ptr::addr_of!(NTFS_CACHE_COUNT),
            *ptr::addr_of!(NTFS_CACHE_TOTAL),
        )
    };
    let mut written = 0usize;
    while written < out.len() && skip + written < count {
        let index = unsafe { (*ptr::addr_of!(NTFS_CACHE_ORDER))[skip + written] } as usize;
        out[written] = unsafe { (*ptr::addr_of!(NTFS_CACHE))[index] };
        written += 1;
    }
    (written, total)
}

pub fn ntfs_path_info(path: &[u8]) -> Option<NtfsEntry> {
    let n = ntfs()?;
    let number = lookup(n, path)?;
    if number == 5 {
        let mut entry = NO_NTFS_ENTRY;
        entry.directory = true;
        return Some(entry);
    }
    record_entry(n, number)
}

/// Read a window of one NTFS file.  Compressed, encrypted,
/// attribute-list and extension-record files are refused whole
/// (None), never half-read.
pub fn ntfs_read_at(path: &[u8], offset: u64, out: &mut [u8]) -> Option<usize> {
    let n = ntfs()?;
    let number = lookup(n, path)?;
    let mut buf = [0u8; 4096];
    let size = n.read_record(number, &mut buf)?;
    if le16(&buf, 22) & 2 != 0 {
        return None;
    }
    let mut result = None;
    let mut refused = false;
    each_attr(&buf[..size], &mut |attr| {
        if attr.kind == 0x20 {
            refused = true; // attribute list: extension records
            return false;
        }
        if attr.kind != 0x80 || !attr.name.is_empty() {
            return true;
        }
        if attr.flags & 0x4001 != 0 {
            refused = true; // compressed or encrypted
            return false;
        }
        match (attr.resident, attr.nonresident) {
            (Some(value), _) => {
                let start = (offset as usize).min(value.len());
                let take = out.len().min(value.len() - start);
                out[..take].copy_from_slice(&value[start..start + take]);
                result = Some(take);
            }
            (_, Some((lowest, _highest, runlist, data_size, initialized))) => {
                if lowest != 0 {
                    refused = true;
                    return false;
                }
                if offset >= data_size {
                    result = Some(0);
                    return false;
                }
                let take = (out.len() as u64).min(data_size - offset) as usize;
                let total_clusters = n.total_sectors / n.sectors_per_cluster;
                let mut runs = [Run {
                    lcn: -1,
                    clusters: 0,
                }; 64];
                let Some(run_count) = decode_runs(runlist, total_clusters, &mut runs)
                else {
                    refused = true;
                    return false;
                };
                // Past the initialized size the bytes are zero by
                // definition; read only the initialized part.
                let real = if offset < initialized {
                    take.min((initialized - offset) as usize)
                } else {
                    0
                };
                if real > 0 && !read_runs_at(n, &runs[..run_count], offset, &mut out[..real]) {
                    refused = true;
                    return false;
                }
                out[real..take].fill(0);
                result = Some(take);
            }
            _ => {}
        }
        false
    });
    if refused {
        return None;
    }
    result
}

// ---- mounting ------------------------------------------------------------------------

/// Probe one partition as NTFS and mount it read-only if it
/// proves itself: boot sector geometry, $MFT runlist, root record
/// and $Volume label all checked before anything is listed.
pub(super) fn probe_ntfs(disk: Disk, partition: Partition) -> bool {
    if ntfs().is_some() {
        return true; // one volume, first valid wins
    }
    if !disk.read_sectors(partition.start, 1) {
        return false;
    }
    let mut boot = [0u8; 512];
    boot.copy_from_slice(disk.dma_bytes(0, 512));
    if &boot[3..11] != b"NTFS    " || boot[510] != 0x55 || boot[511] != 0xaa {
        return false;
    }
    let bytes_per_sector = le16(&boot, 11) as u64;
    let sectors_per_cluster = boot[13] as u64;
    let total_sectors = le64(&boot, 40);
    let mft_lcn = le64(&boot, 48);
    let mftmirr_lcn = le64(&boot, 56);
    if bytes_per_sector != 512
        || sectors_per_cluster == 0
        || !sectors_per_cluster.is_power_of_two()
        || sectors_per_cluster > 128
        || total_sectors == 0
        || total_sectors > partition.sectors
        || mft_lcn * sectors_per_cluster >= total_sectors
        || mftmirr_lcn * sectors_per_cluster >= total_sectors
    {
        return false;
    }
    let cluster_bytes = sectors_per_cluster * 512;
    let record_size = record_bytes(boot[64] as i8, cluster_bytes);
    let index_block_size = record_bytes(boot[68] as i8, cluster_bytes);
    let (Some(record_size), Some(index_block_size)) = (record_size, index_block_size)
    else {
        return false;
    };
    if !(512..=4096).contains(&record_size)
        || !record_size.is_power_of_two()
        || !(512..=4096).contains(&index_block_size)
        || !index_block_size.is_power_of_two()
    {
        return false;
    }

    let mut candidate = Ntfs {
        disk,
        partition_start: partition.start,
        sectors_per_cluster,
        total_sectors,
        record_size,
        index_block_size,
        mft_runs: [Run {
            lcn: -1,
            clusters: 0,
        }; MAX_MFT_RUNS],
        mft_run_count: 0,
        mft_bytes: 0,
        label: [0; 64],
        label_len: 0,
        dirty: false,
    };

    // Record 0 ($MFT itself) sits at mft_lcn before any runlist
    // exists to find it by; read it directly and take its $DATA
    // runlist as the map for every other record.
    let mut buf = [0u8; 4096];
    let lba = candidate.cluster_lba(mft_lcn);
    if !candidate.read_sectors_into(lba, &mut buf[..record_size])
        || &buf[..4] != b"FILE"
        || apply_fixup(&mut buf[..record_size]).is_none()
    {
        return false;
    }
    let total_clusters = total_sectors / sectors_per_cluster;
    let mut mft_ok = false;
    each_attr(&buf[..record_size], &mut |attr| {
        if attr.kind == 0x80 && attr.name.is_empty() {
            if let Some((lowest, _, runlist, size, _)) = attr.nonresident {
                if lowest == 0 {
                    if let Some(count) =
                        decode_runs(runlist, total_clusters, &mut candidate.mft_runs)
                    {
                        candidate.mft_run_count = count;
                        candidate.mft_bytes = size;
                        mft_ok = size >= 16 * record_size as u64;
                    }
                }
            }
            return false;
        }
        true
    });
    if !mft_ok {
        return false;
    }
    // The root directory must prove itself before mounting.
    let Some(size) = candidate.read_record(5, &mut buf) else {
        return false;
    };
    if le16(&buf, 22) & 2 == 0 {
        return false;
    }
    let mut has_index = false;
    each_attr(&buf[..size], &mut |attr| {
        if attr.kind == 0x90 && utf16_eq_ascii(attr.name, b"$I30") {
            has_index = true;
            return false;
        }
        true
    });
    if !has_index {
        return false;
    }
    // $Volume: label and dirty flag, read but never written back.
    if let Some(size) = candidate.read_record(3, &mut buf) {
        each_attr(&buf[..size], &mut |attr| {
            match attr.kind {
                0x60 => {
                    if let Some(value) = attr.resident {
                        candidate.label_len =
                            utf16_to_utf8(value, &mut candidate.label).0;
                    }
                }
                0x70 => {
                    if let Some(value) = attr.resident {
                        if value.len() >= 12 {
                            candidate.dirty = le16(value, 10) & 1 != 0;
                        }
                    }
                }
                _ => {}
            }
            true
        });
    }
    serial::write(b"storage: NTFS read-only volume '");
    serial::write(&candidate.label[..candidate.label_len]);
    serial::write(b"' partition LBA ");
    serial::num(partition.start);
    serial::write(b", sectors=");
    serial::num(total_sectors);
    serial::write(b", cluster bytes=");
    serial::num(cluster_bytes);
    if candidate.dirty {
        serial::write(b", DIRTY (read-only, nothing written back)");
    }
    serial::write(b"\n");
    unsafe { *ptr::addr_of_mut!(NTFS) = Some(candidate) };
    true
}

fn record_bytes(code: i8, cluster_bytes: u64) -> Option<usize> {
    if code < 0 {
        let shift = (-(code as i32)) as u32;
        if shift > 16 {
            return None;
        }
        Some(1usize << shift)
    } else {
        let bytes = code as u64 * cluster_bytes;
        usize::try_from(bytes).ok()
    }
}
