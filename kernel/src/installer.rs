//! A real Flow OS installer inside the kernel -- for QEMU
//! experiments only, and built so that sentence is a limit, not a
//! suggestion.
//!
//! What it does, behind the Terminal's `install`, one explicit
//! system-language choice (`lang ar` or `lang en` -- Arabic and
//! English are the only languages Flow has; there is no Chinese or
//! any other yet, and none is offered), and two exact
//! confirmation phrases (desktop.rs): it takes the AHCI disk the
//! kernel actually mounted, proves that disk is a Flow OS boot
//! image (protective MBR, primary and backup GPT with every CRC,
//! exactly an EFI System Partition labelled FLOWESP and a FAT32
//! FLOWDATA, BPBs and sizes checked against the partition table),
//! and installs it onto a different inventoried AHCI disk by copying
//! the two partitions sector for sector under a brand new GPT --
//! protective MBR, primary and backup headers and entry arrays,
//! CRCs, and fresh disk and partition GUIDs, never the source's.
//! The partition contents are copied first and the primary header
//! is written last, and the disk is flushed.  The copy is proved
//! before anything else touches it (a 64-bit check over every byte
//! of both partitions, against the source bytes that were copied);
//! only then is the chosen system language written, as FLOWOS.CFG
//! on the target's own FLOWDATA through the guarded FAT32 writer
//! (storage_write.rs's one narrow installer door) -- the source is
//! never written, and a cancelled plan writes nothing anywhere.
//! The whole result is then read back: the same GPT/BPB validation
//! the source passed, the ESP check again, the final FLOWDATA
//! check, and FLOWOS.CFG itself byte for byte.  Success is reported
//! only after that read-back matches.
//!
//! The safety rules are in this code, not in the documentation:
//!
//!   * the target may not be the source disk, by PCI address and
//!     port, and an ambiguous target (several other disks, none
//!     named) is refused rather than guessed;
//!   * the target must be at least the size the copied layout plus
//!     the backup GPT needs, and at most 2 GiB -- this is a QEMU
//!     experiment, and a huge disk is not a plausible test image;
//!   * the target must be blank in the strictest sense: every
//!     sector is read and every byte must be zero.  Any GPT, MBR,
//!     signature or stray byte anywhere is a refusal, with the LBA
//!     named, and there is no marker, no override and no force
//!     option anywhere in the kernel;
//!   * a data-only disk with no ESP, a non-FLOWDATA mount, an NVMe
//!     mount, or a GPT with anything beyond ESP+FLOWDATA is refused
//!     as a source;
//!   * the plan (`install`) writes nothing, and execution rechecks
//!     the source identity and layout, the target identity and size,
//!     and the target's blankness -- the full read again --
//!     immediately before the first write;
//!   * a failure part way is reported as a failure and the target
//!     image is to be discarded.  Because it is no longer blank,
//!     this installer will refuse it from then on, on purpose.
//!
//! Honest limits: AHCI to AHCI only, 512-byte sectors, the copied
//! partitions keep the source's LBAs and sizes (no resizing, no
//! file-level install, and FLOWDATA arrives with whatever files the
//! source image had), the user interface is frozen while it runs
//! (one polling command at a time with interrupts off, like every
//! other disk operation here), and none of this has ever run on
//! real hardware.  scripts/run-installer.sh only ever attaches
//! image files; do not point this at a real disk.

use super::*;
use core::sync::atomic::Ordering;

const CHUNK: u64 = DMA_PAGES * PAGE / SECTOR; // 128 sectors, 64 KiB
/// 2 GiB.  A QEMU test image is hundreds of MiB; anything beyond
/// this is refused instead of being read end to end on a hunch.
const MAX_TARGET_SECTORS: u64 = 4_194_304;
const GPT_ENTRIES: u32 = 128;
const GPT_ENTRY_SIZE: u32 = 128;
const GPT_ENTRY_SECTORS: u64 = 32; // 128 * 128 bytes
const ESP_TYPE: [u8; 16] = [
    0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0x00, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b,
]; // C12A7328-F81F-11D2-BA4B-00A0C93EC93B, stored little-endian
const DATA_TYPE: [u8; 16] = [
    0xa2, 0xa0, 0xd0, 0xeb, 0xe5, 0xb9, 0x33, 0x44, 0x87, 0xc0, 0x68, 0xb6, 0xb7, 0x26, 0x99, 0xc7,
]; // EBD0A0A2-B9E5-4433-87C0-68B6B72699C7 (basic data)

#[derive(Clone, Copy)]
pub struct InstallRefusal {
    pub reason: &'static str,
    /// The sector that decided it, when one did (a nonzero byte in
    /// a supposedly blank target, above all).
    pub lba: Option<u64>,
}

#[derive(Clone, Copy)]
pub struct InstallPlan {
    pub source: AhciSummary,
    pub target: AhciSummary,
    pub esp_start: u64,
    pub esp_sectors: u64,
    pub data_start: u64,
    pub data_sectors: u64,
    pub minimum_sectors: u64,
}

/// What `install` found, written nothing: the disks it could name,
/// and then either a plan or the refusal.
#[derive(Clone, Copy)]
pub struct InstallPreview {
    pub source: Option<AhciSummary>,
    pub target: Option<AhciSummary>,
    pub minimum_sectors: Option<u64>,
    pub plan: Option<InstallPlan>,
    pub refusal: Option<InstallRefusal>,
}

#[derive(Clone, Copy)]
pub struct InstallReport {
    pub esp_check: u64,
    /// FLOWDATA as installed, FLOWOS.CFG language write included.
    /// The sector-for-sector copy was checked against the source
    /// before that one file was written, and logged.
    pub data_check: u64,
}

/// The installed system's FLOWOS.CFG: the language chosen during
/// the install, a keyboard layout that starts in that same language
/// (F2 changes only the keyboard afterwards), and the wallpaper the
/// source desktop was showing.  Same plain lines the desktop saves.
fn flowos_cfg(system_arabic: bool, wallpaper: u8) -> ([u8; 48], usize) {
    let mut data = [0u8; 48];
    let mut n = 0;
    let mut put = |bytes: &[u8], n: &mut usize| {
        data[*n..*n + bytes.len()].copy_from_slice(bytes);
        *n += bytes.len();
    };
    put(
        if system_arabic {
            b"lang=ar\n"
        } else {
            b"lang=en\n"
        },
        &mut n,
    );
    put(
        if system_arabic {
            b"keyboard=ar\n"
        } else {
            b"keyboard=en\n"
        },
        &mut n,
    );
    put(b"wallpaper=", &mut n);
    put(&[b'0' + wallpaper.min(2), b'\n'], &mut n);
    (data, n)
}

fn refuse(reason: &'static str) -> InstallRefusal {
    InstallRefusal { reason, lba: None }
}

fn refuse_at(reason: &'static str, lba: u64) -> InstallRefusal {
    InstallRefusal {
        reason,
        lba: Some(lba),
    }
}

fn log_refusal(r: InstallRefusal) {
    serial::write(b"installer: refused: ");
    serial::write(r.reason.as_bytes());
    if let Some(lba) = r.lba {
        serial::write(b" (LBA ");
        serial::num(lba);
        serial::write(b")");
    }
    serial::write(b"\n");
}

// ---- proving a disk is a Flow OS boot image ----------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
struct RawPartition {
    kind: [u8; 16],
    unique: [u8; 16],
    start: u64,
    end: u64,
}

struct Header {
    current: u64,
    backup: u64,
    first_usable: u64,
    last_usable: u64,
    guid: [u8; 16],
    entries_lba: u64,
    entries: u32,
    entry_size: u32,
    entries_crc: u32,
}

#[derive(Clone, Copy)]
struct Layout {
    esp: Partition,
    data: Partition,
    disk_guid: [u8; 16],
}

fn read_sector(disk: &AhciDisk, lba: u64) -> Result<[u8; 512], InstallRefusal> {
    if !disk.read_sectors(lba, 1) {
        return Err(refuse_at("a disk read failed", lba));
    }
    let mut sector = [0u8; 512];
    sector.copy_from_slice(disk.dma_bytes(0, 512));
    Ok(sector)
}

fn check_protective_mbr(disk: &AhciDisk) -> Result<(), InstallRefusal> {
    let mbr = read_sector(disk, 0)?;
    let bad = || refuse("no protective MBR (not a plain GPT boot image)");
    if mbr[510] != 0x55 || mbr[511] != 0xaa || mbr[446 + 4] != 0xee {
        return Err(bad());
    }
    if le32(&mbr, 446 + 8) != 1
        || le32(&mbr, 446 + 12) as u64 != (disk.sectors - 1).min(u32::MAX as u64)
        || mbr[462..510].iter().any(|&b| b != 0)
    {
        return Err(bad());
    }
    Ok(())
}

fn parse_header(disk: &AhciDisk, lba: u64) -> Result<Header, InstallRefusal> {
    let mut b = read_sector(disk, lba)?;
    if &b[..8] != b"EFI PART" || le32(&b, 8) != 0x0001_0000 {
        return Err(refuse_at("GPT header missing or not revision 1.0", lba));
    }
    let size = le32(&b, 12) as usize;
    if !(92..=512).contains(&size) {
        return Err(refuse_at("GPT header size is not believable", lba));
    }
    let stored = le32(&b, 16);
    b[16..20].copy_from_slice(&[0; 4]);
    if crc32(&b[..size]) != stored {
        return Err(refuse_at("GPT header CRC mismatch", lba));
    }
    let mut guid = [0u8; 16];
    guid.copy_from_slice(&b[56..72]);
    let header = Header {
        current: le64(&b, 24),
        backup: le64(&b, 32),
        first_usable: le64(&b, 40),
        last_usable: le64(&b, 48),
        guid,
        entries_lba: le64(&b, 72),
        entries: le32(&b, 80),
        entry_size: le32(&b, 84),
        entries_crc: le32(&b, 88),
    };
    if header.current != lba
        || header.first_usable == 0
        || header.first_usable > header.last_usable
        || header.last_usable >= disk.sectors
        || guid.iter().all(|&x| x == 0)
        || header.entries == 0
        || header.entries > 1024
        || !(128..=512).contains(&header.entry_size)
        // The entry array whole, on this disk, with no arithmetic
        // that a crafted header can wrap around.
        || header
            .entries_lba
            .checked_add((header.entries as u64 * header.entry_size as u64).div_ceil(SECTOR))
            .is_none_or(|end| end > disk.sectors)
    {
        return Err(refuse_at("GPT header bounds are not believable", lba));
    }
    Ok(header)
}

fn entry_sectors(header: &Header) -> u64 {
    (header.entries as u64 * header.entry_size as u64).div_ceil(SECTOR)
}

fn read_partitions(
    disk: &AhciDisk,
    header: &Header,
) -> Result<([RawPartition; 2], usize), InstallRefusal> {
    let bytes = header.entries as usize * header.entry_size as usize;
    if bytes as u64 > DMA_PAGES * PAGE
        || !disk.read_sectors(header.entries_lba, entry_sectors(header))
    {
        return Err(refuse_at(
            "GPT entry array cannot be read whole",
            header.entries_lba,
        ));
    }
    if crc32(disk.dma_bytes(0, bytes)) != header.entries_crc {
        return Err(refuse_at("GPT entries CRC mismatch", header.entries_lba));
    }
    let empty = RawPartition {
        kind: [0; 16],
        unique: [0; 16],
        start: 0,
        end: 0,
    };
    let mut found = [empty; 2];
    let mut count = 0;
    for i in 0..header.entries as usize {
        let e = disk.dma_bytes(i * header.entry_size as usize, header.entry_size as usize);
        if e[..16].iter().all(|&b| b == 0) {
            if e.iter().any(|&b| b != 0) {
                return Err(refuse("a GPT entry is half erased; refusing the disk"));
            }
            continue;
        }
        if count >= found.len() {
            return Err(refuse(
                "GPT holds more than ESP+FLOWDATA; this installer copies only a Flow image",
            ));
        }
        found[count].kind.copy_from_slice(&e[..16]);
        found[count].unique.copy_from_slice(&e[16..32]);
        found[count].start = le64(e, 32);
        found[count].end = le64(e, 40);
        count += 1;
    }
    Ok((found, count))
}

fn check_esp(disk: &AhciDisk, part: Partition) -> Result<(), InstallRefusal> {
    let b = read_sector(disk, part.start)?;
    let bad = || {
        refuse_at(
            "ESP is not a FLOWESP FAT16 volume of the GPT's size",
            part.start,
        )
    };
    let per_cluster = b[13] as u64;
    let reserved = le16(&b, 14) as u64;
    let fats = b[16] as u64;
    let root_entries = le16(&b, 17) as u64;
    let fat_size = le16(&b, 22) as u64;
    let total = if le16(&b, 19) != 0 {
        le16(&b, 19) as u64
    } else {
        le32(&b, 32) as u64
    };
    if b[510] != 0x55
        || b[511] != 0xaa
        || le16(&b, 11) != 512
        || per_cluster == 0
        || !per_cluster.is_power_of_two()
        || per_cluster > CHUNK
        || reserved == 0
        || fats == 0
        || root_entries == 0
        || fat_size == 0
        || total != part.sectors
        || le32(&b, 28) as u64 != part.start
        || b[38] != 0x29
        || &b[43..54] != b"FLOWESP    "
        || &b[54..62] != b"FAT16   "
    {
        return Err(bad());
    }
    let root_sectors = (root_entries * 32).div_ceil(SECTOR);
    let Some(data) = total.checked_sub(reserved + fats * fat_size + root_sectors) else {
        return Err(bad());
    };
    // The FAT16 cluster range itself, so a FAT12 or FAT32 shape
    // wearing our label is still refused.
    if !(4085..=65524).contains(&(data / per_cluster)) {
        return Err(bad());
    }
    Ok(())
}

fn check_data(disk: &AhciDisk, part: Partition) -> Result<(), InstallRefusal> {
    let b = read_sector(disk, part.start)?;
    let bad = || {
        refuse_at(
            "data partition is not a FLOWDATA FAT32 volume of the GPT's size",
            part.start,
        )
    };
    if le32(&b, 28) as u64 != part.start || &b[82..90] != b"FAT32   " {
        return Err(bad());
    }
    // The kernel's own FAT32 probe: BPB shape, FLOWDATA label, and
    // FAT mirroring on (its `writable`), then the exact size.
    let fat = probe_fat(&Disk::Ahci(*disk), part).ok_or_else(bad)?;
    if !fat.flowdata || !fat.writable || fat.total_sectors != part.sectors {
        return Err(bad());
    }
    Ok(())
}

/// The full proof, used on the source before anything is planned,
/// on the source again immediately before writing, and on the
/// target afterwards.  `mounted_data` is the FLOWDATA start the
/// kernel mounted, so a look-alike second volume cannot be copied
/// in its place.
fn validate_image(disk: &AhciDisk, mounted_data: u64) -> Result<Layout, InstallRefusal> {
    if disk.sectors < 68 {
        return Err(refuse("disk is too small to hold a GPT image"));
    }
    check_protective_mbr(disk)?;
    let primary = parse_header(disk, 1)?;
    if primary.backup != disk.sectors - 1
        || primary.entries_lba < 2
        || primary.entries_lba + entry_sectors(&primary) > primary.first_usable
    {
        return Err(refuse("primary GPT does not describe this disk"));
    }
    let backup = parse_header(disk, disk.sectors - 1)?;
    if backup.backup != 1
        || backup.guid != primary.guid
        || backup.first_usable != primary.first_usable
        || backup.last_usable != primary.last_usable
        || backup.entries != primary.entries
        || backup.entry_size != primary.entry_size
        || backup.entries_crc != primary.entries_crc
        || backup.entries_lba <= backup.last_usable
        || backup.entries_lba + entry_sectors(&backup) > disk.sectors - 1
    {
        return Err(refuse("backup GPT disagrees with the primary"));
    }
    let (partitions, count) = read_partitions(disk, &primary)?;
    if read_partitions(disk, &backup)? != (partitions, count) {
        return Err(refuse("backup GPT entries disagree with the primary"));
    }
    if count < 2 {
        return Err(refuse(
            "source has no ESP: a data-only disk cannot be installed from",
        ));
    }
    let esp = partitions
        .iter()
        .find(|p| p.kind == ESP_TYPE)
        .ok_or_else(|| refuse("GPT has no EFI System Partition"))?;
    let data = partitions
        .iter()
        .find(|p| p.kind == DATA_TYPE)
        .ok_or_else(|| refuse("GPT has no basic-data FLOWDATA partition"))?;
    if esp.unique.iter().all(|&b| b == 0)
        || data.unique.iter().all(|&b| b == 0)
        || esp.unique == data.unique
        || esp.start < primary.first_usable
        || esp.end < esp.start
        || data.end < data.start
        || esp.end >= data.start
        || data.end > primary.last_usable
    {
        return Err(refuse(
            "GPT partitions overlap, run backwards, or leave the usable range",
        ));
    }
    if data.start != mounted_data {
        return Err(refuse(
            "the GPT's FLOWDATA is not the volume the kernel mounted",
        ));
    }
    let layout = Layout {
        esp: Partition {
            start: esp.start,
            sectors: esp.end - esp.start + 1,
        },
        data: Partition {
            start: data.start,
            sectors: data.end - data.start + 1,
        },
        disk_guid: primary.guid,
    };
    check_esp(disk, layout.esp)?;
    check_data(disk, layout.data)?;
    Ok(layout)
}

// ---- blank, in full --------------------------------------------------------------

/// Every sector read, every byte zero.  There is deliberately no
/// sampling and no "looks empty": a signature in the last sector
/// refuses the disk exactly like a partition table in the first.
fn check_blank(disk: &AhciDisk) -> Result<(), InstallRefusal> {
    serial::write(b"installer: reading the whole target, sectors=");
    serial::num(disk.sectors);
    serial::write(b"\n");
    let mut lba = 0;
    while lba < disk.sectors {
        let count = CHUNK.min(disk.sectors - lba);
        if !disk.read_sectors(lba, count) {
            return Err(refuse_at("a target read failed", lba));
        }
        let bytes = disk.dma_bytes(0, (count * SECTOR) as usize);
        if let Some(word) = bytes.chunks_exact(8).position(|w| w != [0; 8]) {
            return Err(refuse_at(
                "target is not blank: nonzero byte found, and there is no force option",
                lba + (word as u64 * 8) / SECTOR,
            ));
        }
        lba += count;
    }
    serial::write(b"installer: target is all zero, every byte read\n");
    Ok(())
}

fn check_sizes(target: &AhciDisk, layout: &Layout) -> Result<u64, InstallRefusal> {
    // The partitions keep their LBAs; the backup entry array and
    // header need the 33 sectors after the last one.
    let minimum = layout.data.start + layout.data.sectors + GPT_ENTRY_SECTORS + 1;
    if target.sectors < minimum {
        return Err(refuse(
            "target is smaller than the layout plus the backup GPT",
        ));
    }
    if target.sectors > MAX_TARGET_SECTORS {
        return Err(refuse(
            "target is over the 2 GiB QEMU-experiment limit; refusing it",
        ));
    }
    Ok(minimum)
}

// ---- the plan ----------------------------------------------------------------------

fn preview_refused(
    source: Option<AhciSummary>,
    target: Option<AhciSummary>,
    minimum_sectors: Option<u64>,
    r: InstallRefusal,
) -> InstallPreview {
    log_refusal(r);
    InstallPreview {
        source,
        target,
        minimum_sectors,
        plan: None,
        refusal: Some(r),
    }
}

/// `install` / `install ahci<N>`: name the source and the candidate
/// target, prove both, write nothing.
pub fn install_preview(selected: Option<usize>) -> InstallPreview {
    let Some(state) = (unsafe { (*ptr::addr_of!(STATE)).as_ref() }) else {
        return preview_refused(None, None, None, refuse("no disk is mounted"));
    };
    let mounted = match &state.disk {
        Disk::Ahci(disk) => *disk,
        Disk::Nvme { .. } => {
            return preview_refused(
                None,
                None,
                None,
                refuse("the mounted disk is NVMe; this installer is AHCI to AHCI only"),
            )
        }
    };
    if !state.fat.flowdata {
        return preview_refused(
            None,
            None,
            None,
            refuse("the mounted volume is not FLOWDATA"),
        );
    }
    let mounted_data = state.fat.partition_start;
    let Some(source_index) =
        (0..ahci_count()).find(|&i| ahci_entry(i).is_some_and(|e| same_ahci(&e.disk, &mounted)))
    else {
        return preview_refused(
            None,
            None,
            None,
            refuse("the mounted AHCI disk is not in the inventory"),
        );
    };
    let source_entry = ahci_entry(source_index).unwrap();
    let source = summarize(source_index, &source_entry);

    let target_index = match selected {
        Some(index) => {
            if ahci_entry(index).is_none() {
                return preview_refused(
                    Some(source),
                    None,
                    None,
                    refuse("no such AHCI disk; 'disks' lists the inventory"),
                );
            }
            index
        }
        None => {
            let mut others = (0..ahci_count()).filter(|&i| i != source_index);
            match (others.next(), others.next()) {
                (None, _) => {
                    return preview_refused(
                        Some(source),
                        None,
                        None,
                        refuse("no other AHCI disk is attached"),
                    )
                }
                (Some(_), Some(_)) => {
                    return preview_refused(
                        Some(source),
                        None,
                        None,
                        refuse("several other AHCI disks; name one, for example install ahci1"),
                    )
                }
                (Some(index), None) => index,
            }
        }
    };
    let target_entry = ahci_entry(target_index).unwrap();
    let target = summarize(target_index, &target_entry);
    if same_ahci(&source_entry.disk, &target_entry.disk) {
        return preview_refused(
            Some(source),
            Some(target),
            None,
            refuse("that is the source disk itself"),
        );
    }
    let layout = match validate_image(&source_entry.disk, mounted_data) {
        Ok(layout) => layout,
        Err(r) => return preview_refused(Some(source), Some(target), None, r),
    };
    let minimum = layout.data.start + layout.data.sectors + GPT_ENTRY_SECTORS + 1;
    if let Err(r) = check_sizes(&target_entry.disk, &layout) {
        return preview_refused(Some(source), Some(target), Some(minimum), r);
    }
    if let Err(r) = check_blank(&target_entry.disk) {
        return preview_refused(Some(source), Some(target), Some(minimum), r);
    }
    serial::write(b"installer: plan ready, source ahci");
    serial::num(source_index as u64);
    serial::write(b" target ahci");
    serial::num(target_index as u64);
    serial::write(b" target sectors=");
    serial::num(target.sectors);
    serial::write(b"; nothing written\n");
    InstallPreview {
        source: Some(source),
        target: Some(target),
        minimum_sectors: Some(minimum),
        plan: Some(InstallPlan {
            source,
            target,
            esp_start: layout.esp.start,
            esp_sectors: layout.esp.sectors,
            data_start: layout.data.start,
            data_sectors: layout.data.sectors,
            minimum_sectors: minimum,
        }),
        refusal: None,
    }
}

// ---- writing, only after the second phrase -----------------------------------------

/// A fast 64-bit check over whole sectors: every byte is in it, in
/// order, with the length mixed in.  It is a copy check, not a
/// cryptographic hash, and is named that way everywhere it is shown.
fn check_bytes(state: &mut u64, bytes: &[u8]) {
    for word in bytes.chunks_exact(8) {
        *state ^= u64::from_le_bytes(word.try_into().unwrap());
        *state = state.rotate_left(13).wrapping_mul(0x0000_0100_0000_01b3);
    }
}

fn check_partition(disk: &AhciDisk, part: Partition) -> Result<u64, InstallRefusal> {
    let mut state = 0xcbf2_9ce4_8422_2325 ^ part.sectors;
    let mut done = 0;
    while done < part.sectors {
        let count = CHUNK.min(part.sectors - done);
        if !disk.read_sectors(part.start + done, count) {
            return Err(refuse_at("a read-back failed", part.start + done));
        }
        check_bytes(&mut state, disk.dma_bytes(0, (count * SECTOR) as usize));
        done += count;
    }
    Ok(state)
}

/// Sector for sector through the shared DMA buffer, returning the
/// check over the source bytes exactly as they were copied.
fn copy_partition(
    source: &AhciDisk,
    target: &AhciDisk,
    part: Partition,
    name: &[u8],
) -> Result<u64, InstallRefusal> {
    serial::write(b"installer: copying ");
    serial::write(name);
    serial::write(b" sector for sector, LBA ");
    serial::num(part.start);
    serial::write(b", sectors=");
    serial::num(part.sectors);
    serial::write(b"\n");
    let mut state = 0xcbf2_9ce4_8422_2325 ^ part.sectors;
    let mut done = 0;
    while done < part.sectors {
        let count = CHUNK.min(part.sectors - done);
        if !source.read_sectors(part.start + done, count) {
            return Err(refuse_at(
                "a source read failed mid-copy; discard the target image",
                part.start + done,
            ));
        }
        check_bytes(&mut state, source.dma_bytes(0, (count * SECTOR) as usize));
        // The chunk is already in the shared buffer, and the target
        // port has its own command structures; interrupts are off,
        // so nothing can move it between the read and this write.
        if !target.write_dma_sectors(part.start + done, count) {
            return Err(refuse_at(
                "a target write failed mid-copy; discard the target image",
                part.start + done,
            ));
        }
        done += count;
    }
    Ok(state)
}

fn put16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn put64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

/// Fresh GUIDs, never the source's: splitmix64 seeded from the RTC,
/// the tick, the target's identity and the source disk GUID, with
/// the version and variant bits set.  Unique enough for a test image
/// and honest about it -- there is no entropy driver in this kernel.
fn fresh_guid(seed: &mut u64) -> [u8; 16] {
    let mut guid = [0u8; 16];
    for half in 0..2 {
        *seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = *seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        guid[half * 8..half * 8 + 8].copy_from_slice(&(z ^ (z >> 31)).to_le_bytes());
    }
    guid[7] = (guid[7] & 0x0f) | 0x40;
    guid[8] = (guid[8] & 0x3f) | 0x80;
    guid
}

fn gpt_header(
    current: u64,
    backup: u64,
    last_usable: u64,
    guid: [u8; 16],
    entries_lba: u64,
    entries_crc: u32,
) -> [u8; 512] {
    let mut h = [0u8; 512];
    h[..8].copy_from_slice(b"EFI PART");
    put32(&mut h, 8, 0x0001_0000);
    put32(&mut h, 12, 92);
    put64(&mut h, 24, current);
    put64(&mut h, 32, backup);
    put64(&mut h, 40, 2 + GPT_ENTRY_SECTORS);
    put64(&mut h, 48, last_usable);
    h[56..72].copy_from_slice(&guid);
    put64(&mut h, 72, entries_lba);
    put32(&mut h, 80, GPT_ENTRIES);
    put32(&mut h, 84, GPT_ENTRY_SIZE);
    put32(&mut h, 88, entries_crc);
    let crc = crc32(&h[..92]);
    put32(&mut h, 16, crc);
    h
}

fn write_gpt(target: &AhciDisk, layout: &Layout, seed: &mut u64) -> Result<(), InstallRefusal> {
    let failed = || refuse("writing the new GPT failed; discard the target image");
    let disk_guid = fresh_guid(seed);
    // The entry array is 16 KiB -- as big as a whole task stack --
    // so it is built in the DMA buffer it will be written from.
    let bytes = (GPT_ENTRIES * GPT_ENTRY_SIZE) as usize;
    let entries = unsafe { core::slice::from_raw_parts_mut(target.dma as *mut u8, bytes) };
    entries.fill(0);
    for (index, (kind, part, name)) in [
        (ESP_TYPE, layout.esp, b"FlowESP".as_slice()),
        (DATA_TYPE, layout.data, b"FlowData".as_slice()),
    ]
    .iter()
    .enumerate()
    {
        let at = index * GPT_ENTRY_SIZE as usize;
        entries[at..at + 16].copy_from_slice(kind);
        entries[at + 16..at + 32].copy_from_slice(&fresh_guid(seed));
        put64(entries, at + 32, part.start);
        put64(entries, at + 40, part.start + part.sectors - 1);
        for (i, &ch) in name.iter().enumerate() {
            put16(entries, at + 56 + i * 2, ch as u16);
        }
    }
    let entries_crc = crc32(entries);
    let last = target.sectors - 1;
    // Backup array, then primary array, from the same buffer.
    if !target.write_dma_sectors(last - GPT_ENTRY_SECTORS, GPT_ENTRY_SECTORS)
        || !target.write_dma_sectors(2, GPT_ENTRY_SECTORS)
    {
        return Err(failed());
    }
    let mut mbr = [0u8; 512];
    mbr[446 + 4] = 0xee;
    mbr[447..450].copy_from_slice(&[0x00, 0x02, 0x00]);
    mbr[451..454].copy_from_slice(&[0xff, 0xff, 0xff]);
    put32(&mut mbr, 446 + 8, 1);
    put32(
        &mut mbr,
        446 + 12,
        (target.sectors - 1).min(u32::MAX as u64) as u32,
    );
    mbr[510] = 0x55;
    mbr[511] = 0xaa;
    let last_usable = target.sectors - GPT_ENTRY_SECTORS - 2;
    // Protective MBR and backup header next; the primary header,
    // the sector that makes this a GPT disk at all, goes last.
    if !target.write_sectors(0, 1, &mbr)
        || !target.write_sectors(
            last,
            1,
            &gpt_header(
                last,
                1,
                last_usable,
                disk_guid,
                last - GPT_ENTRY_SECTORS,
                entries_crc,
            ),
        )
        || !target.write_sectors(
            1,
            1,
            &gpt_header(1, last, last_usable, disk_guid, 2, entries_crc),
        )
    {
        return Err(failed());
    }
    Ok(())
}

/// The second exact phrase lands here.  Everything the plan proved
/// is proved again first -- identity, layout, size, and the full
/// blank read -- because the plan may be old and this is the moment
/// that matters.  `system_arabic` is the choice made before the two
/// phrases; it reaches the disk only here, only on the target, and
/// only after the copy itself has been read back whole.
pub fn install_execute(
    plan: InstallPlan,
    system_arabic: bool,
    wallpaper: u8,
) -> Result<InstallReport, InstallRefusal> {
    let run = || -> Result<InstallReport, InstallRefusal> {
        let source_entry = ahci_entry(plan.source.index)
            .ok_or_else(|| refuse("the source disk is no longer in the inventory"))?;
        let target_entry = ahci_entry(plan.target.index)
            .ok_or_else(|| refuse("the target disk is no longer in the inventory"))?;
        if summarize(plan.source.index, &source_entry) != plan.source
            || summarize(plan.target.index, &target_entry) != plan.target
            || same_ahci(&source_entry.disk, &target_entry.disk)
        {
            return Err(refuse("the disks are not the ones the plan named"));
        }
        let layout = validate_image(&source_entry.disk, plan.data_start)?;
        if layout.esp.start != plan.esp_start
            || layout.esp.sectors != plan.esp_sectors
            || layout.data.start != plan.data_start
            || layout.data.sectors != plan.data_sectors
            || check_sizes(&target_entry.disk, &layout)? != plan.minimum_sectors
        {
            return Err(refuse("the source layout changed since the plan"));
        }
        check_blank(&target_entry.disk)?;
        serial::write(b"installer: source and target rechecked; writing ahci");
        serial::num(plan.target.index as u64);
        serial::write(b"\n");

        let esp_check = copy_partition(&source_entry.disk, &target_entry.disk, layout.esp, b"ESP")?;
        let data_check = copy_partition(
            &source_entry.disk,
            &target_entry.disk,
            layout.data,
            b"FLOWDATA",
        )?;
        if !target_entry.disk.flush() {
            return Err(refuse("the target flush failed; discard the target image"));
        }
        // The copy, whole, against the source bytes -- before the
        // language file is allowed to change one byte of it.
        if check_partition(&target_entry.disk, layout.esp)? != esp_check
            || check_partition(&target_entry.disk, layout.data)? != data_check
        {
            return Err(refuse(
                "copied partitions do not match the source; discard the target image",
            ));
        }
        serial::write(b"installer: copy read back whole and matches the source\n");
        // Now the chosen system language, on the target only.  The
        // state is probed from the target's own copied BPB and must
        // be the writable FLOWDATA at the planned place, or nothing
        // is written through the guarded writer at all.
        let target_disk = Disk::Ahci(target_entry.disk);
        let fat = probe_fat(&target_disk, layout.data).filter(|fat| {
            fat.flowdata
                && fat.writable
                && fat.partition_start == plan.data_start
                && fat.total_sectors == plan.data_sectors
        });
        let Some(fat) = fat else {
            return Err(refuse(
                "the copied FLOWDATA does not probe as writable; discard the target image",
            ));
        };
        let installed_state = State {
            disk: target_disk,
            fat,
        };
        let (cfg, cfg_len) = flowos_cfg(system_arabic, wallpaper);
        if let Err(why) = write::write_flowos_cfg(&installed_state, &cfg[..cfg_len]) {
            serial::write(b"installer: FLOWOS.CFG write refused: ");
            serial::write(why.as_bytes());
            serial::write(b"\n");
            return Err(refuse(
                "writing the chosen language failed; discard the target image",
            ));
        }
        serial::write(b"installer: target FLOWOS.CFG lang=");
        serial::write(if system_arabic { b"ar" } else { b"en" });
        serial::write(b" (source not written)\n");
        let clock = crate::rtc::now().map_or(0, |t| {
            ((t.year as u64) << 40)
                | ((t.month as u64) << 32)
                | ((t.day as u64) << 24)
                | ((t.hour as u64) << 16)
                | ((t.minute as u64) << 8)
                | t.second as u64
        });
        let mut seed = clock
            ^ crate::TICKS.load(Ordering::SeqCst).rotate_left(21)
            ^ target_entry.disk.sectors.rotate_left(7)
            ^ ((target_entry.disk.port as u64) << 48)
            ^ u64::from_le_bytes(layout.disk_guid[..8].try_into().unwrap());
        write_gpt(&target_entry.disk, &layout, &mut seed)?;
        if !target_entry.disk.flush() {
            return Err(refuse("the target flush failed; discard the target image"));
        }

        // Read it all back before the word success exists: the same
        // proof the source passed, the same layout, the ESP check
        // again, the final FLOWDATA check, and the language file
        // itself, byte for byte, off the target.
        serial::write(b"installer: verifying the installed disk by reading it back\n");
        let installed = validate_image(&target_entry.disk, plan.data_start).map_err(|r| {
            refuse_at(
                "the installed disk failed its own GPT/BPB proof; discard it",
                r.lba.unwrap_or(0),
            )
        })?;
        if installed.esp.start != plan.esp_start
            || installed.esp.sectors != plan.esp_sectors
            || installed.data.start != plan.data_start
            || installed.data.sectors != plan.data_sectors
            || installed.disk_guid == layout.disk_guid
        {
            return Err(refuse(
                "the installed layout is not the planned one; discard it",
            ));
        }
        if check_partition(&target_entry.disk, layout.esp)? != esp_check {
            return Err(refuse(
                "read-back ESP check does not match the source; discard the target image",
            ));
        }
        let mut read_cfg = [0u8; 64];
        let cfg_ok = installed_state
            .lookup(b"FLOWOS.CFG")
            .is_some_and(|entry| entry.info.size as usize == cfg_len)
            && installed_state.read_at(b"FLOWOS.CFG", 0, &mut read_cfg) == Some(cfg_len)
            && read_cfg[..cfg_len] == cfg[..cfg_len];
        if !cfg_ok {
            return Err(refuse(
                "the installed FLOWOS.CFG does not read back as chosen; discard it",
            ));
        }
        let data_check = check_partition(&target_entry.disk, layout.data)?;
        serial::write(b"installer: FLOWOS.CFG read back byte for byte, lang=");
        serial::write(if system_arabic { b"ar" } else { b"en" });
        serial::write(b"\ninstaller: installed and verified, ESP check=");
        serial::num(esp_check);
        serial::write(b" FLOWDATA check=");
        serial::num(data_check);
        serial::write(b"\n");
        Ok(InstallReport {
            esp_check,
            data_check,
        })
    };
    run().map_err(|r| {
        log_refusal(r);
        r
    })
}
