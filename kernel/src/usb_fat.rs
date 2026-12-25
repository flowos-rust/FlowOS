//! Bounded read-only FAT16/FAT32 USB root filesystem reader.
//!
//! Sectors are supplied by the real transport or a host fixture. There
//! is no write operation, no mounting as FLOWDATA and no executable path.
//! We read only 512-byte sectors. The explicitly limited first data volume
//! can be a superfloppy, a primary MBR FAT partition or a CRC-validated GPT
//! Microsoft Basic Data partition. Root-directory short names only:
//! long names, subdirectory traversal, FAT12, exFAT and NTFS are not claimed.

pub const SECTOR: usize = 512;
pub const MAX_FILES: usize = 32;
pub const MAX_PREVIEW: usize = 2048;
const MAX_ROOT_SECTORS: usize = 64;
const MAX_ROOT_CLUSTERS: usize = 64;
const MAX_SECTOR_READS: usize = 192;

pub type Error = &'static str;
pub trait Reader {
    fn sectors(&self) -> u64;
    fn read_sector(&mut self, lba: u64, out: &mut [u8; SECTOR]) -> Result<(), Error>;
}

/// One operation is bounded even on malformed, very fragmented media.
pub struct Bounded<'a, R> {
    reader: &'a mut R,
    remaining: usize,
}
impl<'a, R> Bounded<'a, R> {
    pub fn new(reader: &'a mut R) -> Self {
        Self { reader, remaining: MAX_SECTOR_READS }
    }
}
impl<R: Reader> Reader for Bounded<'_, R> {
    fn sectors(&self) -> u64 { self.reader.sectors() }
    fn read_sector(&mut self, lba: u64, out: &mut [u8; SECTOR]) -> Result<(), Error> {
        if self.remaining == 0 { return Err("USB read limit reached"); }
        if lba >= self.sectors() { return Err("sector outside USB device"); }
        self.remaining -= 1;
        self.reader.read_sector(lba, out)
    }
}

fn le16(b: &[u8], at: usize) -> u16 { u16::from_le_bytes([b[at], b[at + 1]]) }
fn le32(b: &[u8], at: usize) -> u32 { u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) }
fn le64(b: &[u8], at: usize) -> u64 { u64::from_le_bytes(b[at..at + 8].try_into().unwrap()) }

fn crc32_more(mut state: u32, bytes: &[u8]) -> u32 {
    for &b in bytes {
        state ^= u32::from(b);
        for _ in 0..8 {
            state = (state >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(state & 1));
        }
    }
    state
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Fat16, Fat32 }

#[derive(Clone, Copy, Debug)]
struct Part { start: u64, count: u64 }
const NO_PART: Part = Part { start: 0, count: 0 };

fn part_end(p: Part) -> Option<u64> { p.start.checked_add(p.count) }
fn overlaps(a: Part, b: Part) -> bool {
    a.start < part_end(b).unwrap_or(0) && b.start < part_end(a).unwrap_or(0)
}

#[derive(Clone, Copy, Debug)]
pub struct Volume {
    pub kind: Kind,
    pub start: u64,
    pub sectors: u64,
    fat_start: u64, // active FAT, bounded by parsed geometry
    data_start: u64,
    root_start: u64,
    root_sectors: u64,
    root_cluster: u32,
    clusters: u32,
    spc: u32,
}

fn bpb(b: &[u8; SECTOR], part: Part) -> Result<Volume, Error> {
    if b[510..512] != [0x55, 0xaa] || !matches!(b[0], 0xe9 | 0xeb)
        || (b[0] == 0xeb && b[2] != 0x90) || le16(b, 11) != 512
    { return Err("not a supported FAT boot sector"); }
    let spc = u32::from(b[13]);
    let reserved = u64::from(le16(b, 14));
    let fats = u64::from(b[16]);
    let root_entries = u64::from(le16(b, 17));
    let total16 = u64::from(le16(b, 19));
    let total32 = u64::from(le32(b, 32));
    let fat16 = u64::from(le16(b, 22));
    if !spc.is_power_of_two() || spc > 128 || reserved == 0
        || !matches!(fats, 1 | 2) || (total16 != 0 && total32 != 0)
    { return Err("invalid FAT BPB geometry"); }
    let total = if total16 != 0 { total16 } else { total32 };
    if total == 0 || total > part.count || part.start.checked_add(total).is_none() {
        return Err("FAT volume exceeds partition");
    }
    let fat_size = if fat16 != 0 { fat16 } else { u64::from(le32(b, 36)) };
    if fat_size == 0 { return Err("empty FAT"); }
    let root_sectors = root_entries.checked_mul(32).ok_or("FAT root overflow")?.div_ceil(512);
    let root_rel = reserved.checked_add(fats.checked_mul(fat_size).ok_or("FAT overflow")?)
        .ok_or("FAT root overflow")?;
    let data_rel = root_rel.checked_add(root_sectors).ok_or("FAT data overflow")?;
    if data_rel >= total { return Err("FAT has no data area"); }
    let clusters64 = (total - data_rel) / u64::from(spc);
    // FAT12 isn't supported. FAT16/FAT32 are selected by cluster count,
    // not the often-incorrect ASCII type label in the boot sector.
    let (kind, entry_bytes, root_cluster, active_fat) = if (4085..65525).contains(&clusters64) {
        if fat16 == 0 || root_entries == 0 || root_entries % 16 != 0 {
            return Err("invalid FAT16 root");
        }
        (Kind::Fat16, 2, 0, 0)
    } else if (65525..=0x0fff_fff5 - 2).contains(&clusters64) {
        if fat16 != 0 || root_entries != 0 || total16 != 0 || le16(b, 42) != 0 {
            return Err("invalid FAT32 root or version");
        }
        let root = le32(b, 44);
        let flags = le16(b, 40);
        let active = if flags & 0x80 != 0 { u64::from(flags & 0x0f) } else { 0 };
        if root < 2 || u64::from(root) >= clusters64 + 2 || active >= fats {
            return Err("invalid FAT32 root or active FAT");
        }
        (Kind::Fat32, 4, root, active)
    } else {
        return Err("unsupported FAT cluster count");
    };
    if fat_size.checked_mul(512).ok_or("FAT size overflow")? / entry_bytes < clusters64 + 2 {
        return Err("FAT table too small");
    }
    Ok(Volume {
        kind, start: part.start, sectors: total, spc, clusters: clusters64 as u32,
        fat_start: part.start + reserved + active_fat * fat_size,
        root_start: part.start + root_rel, root_sectors, root_cluster,
        data_start: part.start + data_rel,
    })
}

fn gpt_parts<R: Reader>(r: &mut R, parts: &mut [Part; 128]) -> Result<usize, Error> {
    // GPT Microsoft Basic Data type GUID in little-endian disk order.
    const BASIC: [u8; 16] = [0xa2, 0xa0, 0xd0, 0xeb, 0xe5, 0xb9, 0x33, 0x44, 0x87, 0xc0, 0x68, 0xb6, 0xb7, 0x26, 0x99, 0xc7];
    let capacity = r.sectors();
    let mut b = [0; SECTOR];
    r.read_sector(1, &mut b)?;
    if &b[..8] != b"EFI PART" || le32(&b, 8) != 0x0001_0000 || le64(&b, 24) != 1 {
        return Err("invalid GPT header");
    }
    let len = le32(&b, 12) as usize;
    if !(92..=512).contains(&len) || le32(&b, 20) != 0 { return Err("invalid GPT header size"); }
    let expected = le32(&b, 16);
    b[16..20].fill(0);
    if !crc32_more(u32::MAX, &b[..len]) != expected { return Err("GPT header CRC mismatch"); }
    let backup = le64(&b, 32);
    let first = le64(&b, 40);
    let last = le64(&b, 48);
    let table = le64(&b, 72);
    let count = usize::try_from(le32(&b, 80)).map_err(|_| "GPT entry count")?;
    let size = le32(&b, 84);
    let table_crc = le32(&b, 88);
    if !(1..=128).contains(&count) || size != 128 || first > last || last >= backup
        || backup >= capacity || table < 2
        || table.checked_add((count as u64).div_ceil(4)).is_none_or(|end| end > first)
    { return Err("unsupported GPT geometry"); }
    let mut seen = [NO_PART; 128];
    let mut found = 0;
    let mut valid = 0;
    let mut crc = u32::MAX;
    for block in 0..count.div_ceil(4) {
        r.read_sector(table + block as u64, &mut b)?;
        let entries = (count - block * 4).min(4);
        crc = crc32_more(crc, &b[..entries * 128]);
        for e in b[..entries * 128].chunks_exact(128) {
            if e[..16].iter().all(|&x| x == 0) { continue; }
            let start = le64(e, 32);
            let end = le64(e, 40);
            if start < first || start > end || end > last { return Err("GPT partition bounds"); }
            let p = Part { start, count: end - start + 1 };
            if seen[..valid].iter().any(|&old| overlaps(old, p)) { return Err("overlapping GPT partitions"); }
            seen[valid] = p;
            valid += 1;
            if e[..16] == BASIC {
                parts[found] = p;
                found += 1;
            }
        }
    }
    if !crc != table_crc { return Err("GPT partition CRC mismatch"); }
    Ok(found)
}

fn mbr_parts<R: Reader>(r: &mut R, mbr: &[u8; 512], parts: &mut [Part; 128]) -> Result<usize, Error> {
    if mbr[510..512] != [0x55, 0xaa] { return Err("invalid MBR"); }
    if mbr[446..510].chunks_exact(16).any(|e| e[4] == 0xee) {
        return gpt_parts(r, parts); // never fall back to hybrid MBR
    }
    let mut seen = [NO_PART; 4];
    let mut valid = 0;
    let mut found = 0;
    for e in mbr[446..510].chunks_exact(16) {
        if e[4] == 0 { continue; }
        let start = u64::from(le32(e, 8));
        let count = u64::from(le32(e, 12));
        let p = Part { start, count };
        if !matches!(e[0], 0 | 0x80) || start == 0 || count == 0
            || part_end(p).is_none_or(|end| end > r.sectors())
            || seen[..valid].iter().any(|&old| overlaps(old, p))
        { return Err("invalid or overlapping MBR partition"); }
        seen[valid] = p;
        valid += 1;
        if matches!(e[4], 0x04 | 0x06 | 0x0b | 0x0c | 0x0e) {
            parts[found] = p;
            found += 1;
        }
    }
    Ok(found)
}

#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub name: [u8; 12],
    pub name_len: usize,
    pub size: u32,
    pub directory: bool,
    cluster: u32,
}
pub const NO_ENTRY: Entry = Entry { name: [0; 12], name_len: 0, size: 0, directory: false, cluster: 0 };
pub struct Listing {
    pub kind: Kind,
    pub entries: [Entry; MAX_FILES],
    pub count: usize,
    pub truncated: bool,
}
pub struct Preview {
    pub bytes: [u8; MAX_PREVIEW],
    pub count: usize,
}

fn name_valid(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'$' | b'~' | b'!' | b'#' | b'%' | b'&' | b'(' | b')' | b'@')
}
fn component_len(s: &[u8]) -> Option<usize> {
    let len = s.iter().rposition(|&b| b != b' ').map_or(0, |i| i + 1);
    if s[..len].iter().all(|&b| name_valid(b)) { Some(len) } else { None }
}
fn parse_entry(e: &[u8], kind: Kind) -> Option<Entry> {
    if e[0] == 0 || e[0] == 0xe5 || e[0] == b'.' || e[11] & 0xc8 != 0 || e[11] & 0x06 != 0 {
        return None; // unused, deleted, dot, volume, reserved, hidden/system
    }
    let stem = component_len(&e[..8])?;
    let ext = component_len(&e[8..11])?;
    if stem == 0 { return None; }
    let mut name = [0; 12];
    name[..stem].copy_from_slice(&e[..stem]);
    let name_len = if ext > 0 {
        name[stem] = b'.';
        name[stem + 1..stem + 1 + ext].copy_from_slice(&e[8..8 + ext]);
        stem + 1 + ext
    } else { stem };
    let hi = le16(e, 20);
    if (kind == Kind::Fat16 && hi != 0) || hi & 0xf000 != 0 { return None; }
    let cluster = (u32::from(hi) << 16) | u32::from(le16(e, 26));
    Some(Entry { name, name_len, cluster, size: le32(e, 28), directory: e[11] & 0x10 != 0 })
}

impl Volume {
    pub fn open<R: Reader>(r: &mut R) -> Result<Self, Error> {
        let mut sector = [0; 512];
        r.read_sector(0, &mut sector)?;
        if let Ok(fat) = bpb(&sector, Part { start: 0, count: r.sectors() }) {
            return Ok(fat);
        }
        let mut parts = [NO_PART; 128];
        let count = mbr_parts(r, &sector, &mut parts)?;
        for p in parts[..count].iter().copied() {
            r.read_sector(p.start, &mut sector)?;
            if let Ok(fat) = bpb(&sector, p) { return Ok(fat); }
        }
        Err("no supported FAT16/FAT32 data volume")
    }
    fn valid_cluster(&self, cluster: u32) -> bool {
        let reserved = if self.kind == Kind::Fat16 { 0xfff0 } else { 0x0fff_fff0 };
        (2..self.clusters + 2).contains(&cluster) && cluster < reserved
    }
    fn cluster_sector(&self, cluster: u32) -> Result<u64, Error> {
        if !self.valid_cluster(cluster) { return Err("FAT cluster outside volume"); }
        let at = self.data_start + u64::from(cluster - 2) * u64::from(self.spc);
        if at + u64::from(self.spc) > self.start + self.sectors {
            return Err("cluster overflows FAT volume");
        }
        Ok(at)
    }
    fn next<R: Reader>(&self, r: &mut R, cluster: u32) -> Result<Option<u32>, Error> {
        if !self.valid_cluster(cluster) { return Err("invalid FAT cluster"); }
        let bytes = if self.kind == Kind::Fat16 { 2 } else { 4 };
        let pos = u64::from(cluster) * bytes;
        let offset = (pos % 512) as usize;
        let mut b = [0; 512];
        r.read_sector(self.fat_start + pos / 512, &mut b)?;
        let next = if self.kind == Kind::Fat16 { u32::from(le16(&b, offset)) } else { le32(&b, offset) & 0x0fff_ffff };
        let (eoc, reserved) = if self.kind == Kind::Fat16 { (0xfff8, 0xfff0) } else { (0x0fff_fff8, 0x0fff_fff0) };
        if next >= eoc { return Ok(None); }
        if next >= reserved || !self.valid_cluster(next) {
            return Err("invalid, free, bad or reserved FAT chain entry");
        }
        Ok(Some(next))
    }
    /// Returns true for a complete scan, false for a bounded partial
    /// scan or visitor stop (only listings may accept partial results).
    fn scan<R: Reader>(&self, r: &mut R, mut visit: impl FnMut(Entry) -> bool) -> Result<bool, Error> {
        let mut sector = [0; 512];
        let mut scanned = 0;
        let mut seen = [0u32; MAX_ROOT_CLUSTERS];
        let mut clusters = 0;
        let mut cluster = self.root_cluster;
        loop {
            let (start, limit) = if self.kind == Kind::Fat16 {
                (self.root_start, self.root_sectors)
            } else {
                if seen[..clusters].contains(&cluster) { return Err("cyclic FAT root directory"); }
                if clusters == seen.len() { return Ok(false); }
                seen[clusters] = cluster;
                clusters += 1;
                (self.cluster_sector(cluster)?, u64::from(self.spc))
            };
            for i in 0..limit {
                if scanned >= MAX_ROOT_SECTORS { return Ok(false); }
                r.read_sector(start + i, &mut sector)?;
                scanned += 1;
                for raw in sector.chunks_exact(32) {
                    if raw[0] == 0 { return Ok(true); }
                    if let Some(e) = parse_entry(raw, self.kind) {
                        if !visit(e) { return Ok(false); }
                    }
                }
            }
            if self.kind == Kind::Fat16 { return Ok(true); }
            match self.next(r, cluster)? {
                Some(next) => cluster = next,
                None => return Ok(true),
            }
        }
    }

    pub fn list<R: Reader>(&self, r: &mut R) -> Result<Listing, Error> {
        let mut l = Listing { kind: self.kind, entries: [NO_ENTRY; MAX_FILES], count: 0, truncated: false };
        l.truncated = !self.scan(r, |e| {
            if l.count >= MAX_FILES { return false; }
            l.entries[l.count] = e;
            l.count += 1;
            true
        })?;
        Ok(l)
    }

    pub fn preview<R: Reader>(&self, r: &mut R, name: &[u8]) -> Result<Preview, Error> {
        if name.is_empty() || name.len() > 12 || name.iter().any(|&b| b != b'.' && !name_valid(b)) {
            return Err("use a root short filename, for example NOTES.TXT");
        }
        let mut found = None;
        let mut duplicate = false;
        let complete = self.scan(r, |e| {
            if e.name[..e.name_len].eq_ignore_ascii_case(name) {
                if found.is_some() { duplicate = true; }
                found = Some(e);
            }
            true
        })?;
        if !complete || duplicate { return Err("root scan incomplete or duplicate name"); }
        let e = found.ok_or("USB root file not found")?;
        if e.directory { return Err("subdirectory traversal is not supported"); }
        let size = e.size as usize;
        if size > MAX_PREVIEW { return Err("USB preview exceeds 2048 bytes"); }
        let mut out = Preview { bytes: [0; MAX_PREVIEW], count: 0 };
        if size == 0 {
            if e.cluster != 0 { return Err("empty file has nonzero cluster"); }
            return Ok(out);
        }
        let mut cluster = e.cluster;
        let mut seen = [0; MAX_PREVIEW / 512];
        let mut n = 0;
        let mut sector = [0; 512];
        while out.count < size {
            if seen[..n].contains(&cluster) || n >= seen.len() {
                return Err("cyclic or excessive FAT file chain");
            }
            seen[n] = cluster;
            n += 1;
            let start = self.cluster_sector(cluster)?;
            for i in 0..u64::from(self.spc) {
                if out.count == size { break; }
                r.read_sector(start + i, &mut sector)?;
                let len = (size - out.count).min(512);
                out.bytes[out.count..out.count + len].copy_from_slice(&sector[..len]);
                out.count += len;
            }
            match (out.count == size, self.next(r, cluster)?) {
                (true, None) => return Ok(out),
                (false, Some(next)) => cluster = next,
                _ => return Err("FAT file chain length mismatch"),
            }
        }
        Err("incomplete FAT file")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    struct Disk { cap: u64, data: BTreeMap<u64, [u8;512]>, reads: usize }
    impl Disk {
        fn new(cap: u64) -> Self { Self { cap, data: BTreeMap::new(), reads: 0 } }
        fn sector(&mut self, at: u64) -> &mut [u8;512] { self.data.entry(at).or_insert([0;512]) }
    }
    impl Reader for Disk {
        fn sectors(&self) -> u64 { self.cap }
        fn read_sector(&mut self, lba: u64, out: &mut [u8;512]) -> Result<(), Error> {
            assert!(lba < self.cap);
            self.reads += 1;
            *out = *self.data.get(&lba).unwrap_or(&[0;512]);
            Ok(())
        }
    }
    fn put16(b: &mut [u8], at: usize, v: u16) { b[at..at+2].copy_from_slice(&v.to_le_bytes()); }
    fn put32(b: &mut [u8], at: usize, v: u32) { b[at..at+4].copy_from_slice(&v.to_le_bytes()); }
    fn put64(b: &mut [u8], at: usize, v: u64) { b[at..at+8].copy_from_slice(&v.to_le_bytes()); }
    fn entry(b: &mut [u8], name: &[u8;11], c: u32, size: u32) {
        b[..11].copy_from_slice(name);
        b[11]=0x20;
        put16(b,20,(c>>16) as u16); put16(b,26,c as u16); put32(b,28,size);
    }
    fn fat16(d: &mut Disk, start: u64) {
        let b=d.sector(start); b[..3].copy_from_slice(&[0xeb,0x3c,0x90]); put16(b,11,512); b[13]=1;
        put16(b,14,1); b[16]=1; put16(b,17,32); put16(b,19,10000); put16(b,22,40); b[510..512].copy_from_slice(&[0x55,0xaa]);
        let fat=d.sector(start+1); put16(fat,4,3); put16(fat,6,0xffff);
        let root=d.sector(start+41); entry(root,b"FLOWTESTTXT",2,600);
        entry(&mut root[32..64],b"NOTES   TXT",0,0);
        d.sector(start+43).fill(b'A'); d.sector(start+44).fill(b'B');
    }
    fn fat32(d: &mut Disk, start: u64) {
        let b=d.sector(start); b[..3].copy_from_slice(&[0xeb,0x58,0x90]); put16(b,11,512); b[13]=1;
        put16(b,14,32); b[16]=1; put32(b,32,70000); put32(b,36,600); put32(b,44,2); b[510..512].copy_from_slice(&[0x55,0xaa]);
        let fat=d.sector(start+32); put32(fat,8,3); put32(fat,12,0x0fff_ffff); put32(fat,16,0x0fff_ffff);
        d.sector(start+632).fill(0xe5);
        entry(d.sector(start+633),b"HELLO   TXT",4,4);
        d.sector(start+634)[..4].copy_from_slice(b"TEST");
    }
    #[test] fn fat16_superfloppy_fragmented_file() {
        let mut d=Disk::new(10000); fat16(&mut d,0);
        let mut r=Bounded::new(&mut d); let v=Volume::open(&mut r).unwrap();
        assert_eq!(v.kind,Kind::Fat16); let l=v.list(&mut r).unwrap(); assert_eq!(l.count,2);
        assert_eq!(&l.entries[0].name[..l.entries[0].name_len],b"FLOWTEST.TXT");
        let p=v.preview(&mut r,b"flowtest.txt").unwrap(); assert_eq!(p.count,600);
        assert!(p.bytes[..512].iter().all(|&x|x==b'A')); assert!(p.bytes[512..600].iter().all(|&x|x==b'B'));
        assert_eq!(v.preview(&mut r,b"NOTES.TXT").unwrap().count,0);
        assert!(v.preview(&mut r,b"../NOTES.TXT").is_err());
    }
    #[test] fn mbr_fat32_chained_root_and_file() {
        let mut d=Disk::new(73000); fat32(&mut d,2048);
        let b=d.sector(0); b[510..512].copy_from_slice(&[0x55,0xaa]); b[450]=0x0c; put32(b,454,2048); put32(b,458,70000);
        let mut r=Bounded::new(&mut d); let v=Volume::open(&mut r).unwrap();
        assert_eq!(v.kind,Kind::Fat32); assert_eq!(v.start,2048);
        let l=v.list(&mut r).unwrap(); assert_eq!(l.count,1); assert_eq!(&l.entries[0].name[..9],b"HELLO.TXT");
        assert_eq!(&v.preview(&mut r,b"HELLO.TXT").unwrap().bytes[..4],b"TEST");
    }
    #[test] fn invalid_geometry_and_chain_refusals() {
        let mut d=Disk::new(10000); fat16(&mut d,0);
        put16(d.sector(0),22,1); assert!(Volume::open(&mut Bounded::new(&mut d)).is_err());
        fat16(&mut d,0); put16(d.sector(1),4,2); let mut r=Bounded::new(&mut d);
        let v=Volume::open(&mut r).unwrap(); assert!(v.preview(&mut r,b"FLOWTEST.TXT").is_err());
        put16(d.sector(1),4,0xffff); let mut r=Bounded::new(&mut d); assert!(v.preview(&mut r,b"FLOWTEST.TXT").is_err());
        put16(d.sector(1),4,3); put32(d.sector(41),28,(MAX_PREVIEW+1) as u32);
        assert!(v.preview(&mut Bounded::new(&mut d),b"FLOWTEST.TXT").is_err());
    }
    #[test] fn duplicate_name_and_cyclic_directory() {
        let mut d=Disk::new(10000); fat16(&mut d,0); entry(&mut d.sector(41)[32..64],b"FLOWTESTTXT",2,600);
        let mut r=Bounded::new(&mut d); let v=Volume::open(&mut r).unwrap();
        assert!(v.preview(&mut r,b"FLOWTEST.TXT").is_err());
        let mut d=Disk::new(70000); fat32(&mut d,0); put32(d.sector(32),8,2);
        let mut r=Bounded::new(&mut d); let v=Volume::open(&mut r).unwrap(); assert!(v.list(&mut r).is_err());
    }
    #[test] fn gpt_crc_and_partition_bounds() {
        let mut d=Disk::new(12500); fat16(&mut d,2048);
        let m=d.sector(0); m[510..512].copy_from_slice(&[0x55,0xaa]); m[450]=0xee; put32(m,454,1); put32(m,458,12499);
        let t=d.sector(2); t[..16].copy_from_slice(&[0xa2,0xa0,0xd0,0xeb,0xe5,0xb9,0x33,0x44,0x87,0xc0,0x68,0xb6,0xb7,0x26,0x99,0xc7]);
        put64(t,32,2048); put64(t,40,12047); let tc=!crc32_more(u32::MAX,&t[..128]);
        let h=d.sector(1); h[..8].copy_from_slice(b"EFI PART"); put32(h,8,0x10000); put32(h,12,92);
        put64(h,24,1); put64(h,32,12499); put64(h,40,34); put64(h,48,12466); put64(h,72,2); put32(h,80,1); put32(h,84,128); put32(h,88,tc);
        let hc=!crc32_more(u32::MAX,&h[..92]); put32(h,16,hc);
        let mut r=Bounded::new(&mut d); let v=Volume::open(&mut r).unwrap(); assert_eq!(v.start,2048);
        assert_eq!(v.preview(&mut r,b"FLOWTEST.TXT").unwrap().count,600);
        d.sector(2)[40]^=1; assert!(Volume::open(&mut Bounded::new(&mut d)).is_err());
    }
    #[test] fn reader_budget() {
        let mut d=Disk::new(4); let mut b=[0;512]; let mut r=Bounded::new(&mut d);
        for _ in 0..MAX_SECTOR_READS { assert!(r.read_sector(0,&mut b).is_ok()); }
        assert!(r.read_sector(0,&mut b).is_err()); assert_eq!(d.reads,MAX_SECTOR_READS);
    }
}
