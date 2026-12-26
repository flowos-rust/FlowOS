//! Real storage inside the kernel: PCI -> NVMe or AHCI/SATA -> GPT ->
//! FAT32.
//!
//! AHCI came first on purpose.  Virtio is simpler but exists only in
//! virtual machines; NVMe is where modern hardware is going, but its
//! queue/admin machinery was a much bigger first driver.  AHCI is real
//! hardware that QEMU and a large amount of existing PCs still speak,
//! and a polling, one-command-at-a-time driver was small enough to
//! prove properly: PCI discovery, port setup, IDENTIFY, and READ DMA
//! EXT, with no firmware involved.  NVMe (nvme.rs) has since joined it
//! behind the same small block-device door below, so the GPT parser,
//! the FAT32 reader and the guarded writer exist exactly once.  The
//! order is documented and deliberate: the first NVMe controller is
//! tried first and mounts only a FLOWDATA volume; failing that it is
//! disabled again and the AHCI inventory is tried, FLOWDATA by
//! label first there too.
//!
//! GPT headers and entry arrays are CRC-checked, the FAT32 BPB is
//! validated before it is trusted, cluster chains are bounded, and
//! long file names are parsed alongside plain 8.3 names.
//!
//! Writing (storage_write.rs, a child module) is deliberately narrow:
//! the only volume that can ever be written is the data disk this
//! driver mounted, on either transport, only when its FAT label is
//! FLOWDATA, only inside its GPT partition, and only through guarded
//! file operations.
//!
//! The one separate exception is installer.rs, a QEMU-only
//! experiment behind two exact Terminal phrases: it may write a
//! different AHCI disk only after reading every byte of it and
//! finding all of them zero, and it has no force option at all.
//! Every AHCI disk found at boot is inventoried with its own command
//! structures so that choice is explicit; over AHCI a FLOWDATA label
//! now wins over any other FAT32 volume, with the original
//! first-FAT32 mount kept only as the read-only fallback.

use super::{io, nvme, ptr, serial, Frames, PAGE};

#[path = "storage_write.rs"]
mod write;
pub use write::{
    copy_file, copy_folder, create_dir, delete_account, delete_file, delete_folder, file_size,
    flush_writes, folder_copy_check, folder_delete_check, folder_move_check, free_space, rename,
    bounded_flowdata_space_geometry, flowdata_space_geometry, set_file_attributes,
    set_file_times, FatTimestamp,
    archive_destination, archive_folder_entries, archive_target_free, ArchiveSource,
    NO_ARCHIVE_SOURCE, read_archive_source, write_new_file, write_recording,
    store_install, store_remove, validate_new_name, trash_check, trash_delete, trash_empty, trash_file, trash_list,
    trash_restore, writable, write_account, write_at, write_file, write_screenshot, TrashItem,
    MAX_STREAM_FILE, MAX_TRASH, NO_TRASH_ITEM,
};

/// The one account verifier, at the FLOWDATA root.  Generic file
/// doors -- Files, the editor, the Terminal, the read_file syscall
/// and the Win32 layer, which all land below -- neither list, read
/// nor write it; only the fixed-name account doors do.  That is a
/// kernel rule, not a FAT one: FAT32 has no permissions, and anyone
/// holding the disk can still reach the file from another system.
pub(super) const ACCOUNT_FILE: &[u8] = b"FLOWACCT.DAT";

pub(super) fn is_account_path(path: &[u8]) -> bool {
    let mut parts = path
        .split(|&b| b == b'/' || b == b'\\')
        .filter(|p| !p.is_empty());
    matches!(parts.next(), Some(part) if part.eq_ignore_ascii_case(ACCOUNT_FILE))
        && parts.next().is_none()
}

/// Mozilla's root store (roots.rs).  Reading it is ordinary -- the
/// certificates are public and MANIFEST.TXT explains them -- but the
/// guarded writer refuses the whole folder, so Files, the Terminal,
/// the shell and an EXE cannot damage the store Flow trusts.  The
/// kernel's compiled-in hash is the real guard against a disk changed
/// elsewhere; this only keeps programs inside Flow from trying.
pub(super) fn is_roots_path(path: &[u8]) -> bool {
    path.split(|&b| b == b'/' || b == b'\\')
        .filter(|p| !p.is_empty())
        .next()
        .is_some_and(|part| part.eq_ignore_ascii_case(b"FLOWCA"))
}

/// The trash (storage_write.rs).  A deleted file is not a file
/// programs may keep reading: the generic doors neither list,
/// read nor write FLOWTRSH, and only the fixed trash doors in the
/// writer reach it, by item number.  Like the account rule this
/// is a kernel rule, not a FAT one; another system holding the
/// disk can still see the folder, and the docs say so.
pub(super) fn is_trash_path(path: &[u8]) -> bool {
    path.split(|&b| b == b'/' || b == b'\\')
        .filter(|p| !p.is_empty())
        .next()
        .is_some_and(|part| part.eq_ignore_ascii_case(b"FLOWTRSH"))
}

#[path = "installer.rs"]
mod installer;
pub use installer::{install_execute, install_preview, InstallPlan, InstallRefusal};

/// Read-only NTFS as the second volume (storage_ntfs.rs).  There
/// is deliberately no NTFS write door anywhere in the kernel.
#[path = "storage_ntfs.rs"]
mod ntfs;
pub use ntfs::{
    ntfs_list_dir, ntfs_list_dir_sorted_page, ntfs_path_info, ntfs_read_at, ntfs_volume,
    NtfsEntry, NtfsVolume, NO_NTFS_ENTRY,
};

const SECTOR: u64 = 512;
const DMA_PAGES: u64 = 16; // 64 KiB: the largest cluster we accept

// ---- PCI -------------------------------------------------------------------

#[derive(Clone, Copy)]
pub struct Controller {
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub abar: u64,
}

pub struct Controllers {
    pub items: [Controller; 4],
    pub count: usize,
}

fn pci_read(bus: u8, device: u8, function: u8, offset: u8) -> u32 {
    let address = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((device as u32) << 11)
        | ((function as u32) << 8)
        | (offset as u32 & 0xfc);
    unsafe {
        io::outl(0xcf8, address);
        io::inl(0xcfc)
    }
}

fn pci_write(bus: u8, device: u8, function: u8, offset: u8, value: u32) {
    let address = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((device as u32) << 11)
        | ((function as u32) << 8)
        | (offset as u32 & 0xfc);
    unsafe {
        io::outl(0xcf8, address);
        io::outl(0xcfc, value);
    }
}

/// Scan PCI configuration space through port I/O. This runs before
/// paging is activated, so the caller can map exactly the AHCI MMIO
/// windows found here -- and nothing else -- into the kernel tables.
pub fn discover() -> Controllers {
    let empty = Controller {
        bus: 0,
        device: 0,
        function: 0,
        abar: 0,
    };
    let mut found = Controllers {
        items: [empty; 4],
        count: 0,
    };
    for bus in 0..=255u16 {
        for device in 0..32u8 {
            if pci_read(bus as u8, device, 0, 0) & 0xffff == 0xffff {
                continue;
            }
            let header = (pci_read(bus as u8, device, 0, 0x0c) >> 16) as u8;
            let functions = if header & 0x80 != 0 { 8 } else { 1 };
            for function in 0..functions {
                let id = pci_read(bus as u8, device, function, 0);
                if id & 0xffff == 0xffff {
                    continue;
                }
                let class = pci_read(bus as u8, device, function, 0x08) >> 8;
                // Mass storage / SATA / AHCI 1.0.
                if class != 0x01_06_01 || found.count >= found.items.len() {
                    continue;
                }
                let bar5 = pci_read(bus as u8, device, function, 0x24);
                if bar5 & 1 != 0 || bar5 & !0xf == 0 {
                    continue; // ABAR must be a memory BAR
                }
                // Memory space + bus mastering, or DMA goes nowhere.
                let command = pci_read(bus as u8, device, function, 0x04);
                pci_write(
                    bus as u8,
                    device,
                    function,
                    0x04,
                    command | (1 << 1) | (1 << 2),
                );
                found.items[found.count] = Controller {
                    bus: bus as u8,
                    device,
                    function,
                    abar: (bar5 & !0xf) as u64,
                };
                found.count += 1;
                serial::write(b"PCI AHCI at ");
                serial::num(bus as u64);
                serial::write(b":");
                serial::num(device as u64);
                serial::write(b".");
                serial::num(function as u64);
                serial::write(b" ABAR=");
                serial::num((bar5 & !0xf) as u64);
                serial::write(b"\n");
            }
        }
    }
    found
}

// ---- AHCI ------------------------------------------------------------------

const HBA_GHC: u64 = 0x04;
const HBA_PI: u64 = 0x0c;

const PORT_CLB: u64 = 0x00;
const PORT_FB: u64 = 0x08;
const PORT_IS: u64 = 0x10;
const PORT_IE: u64 = 0x14;
const PORT_CMD: u64 = 0x18;
const PORT_TFD: u64 = 0x20;
const PORT_SIG: u64 = 0x24;
const PORT_SSTS: u64 = 0x28;
const PORT_SERR: u64 = 0x30;
const PORT_CI: u64 = 0x38;

const CMD_ST: u32 = 1 << 0;
const CMD_FRE: u32 = 1 << 4;
const CMD_FR: u32 = 1 << 14;
const CMD_CR: u32 = 1 << 15;

#[derive(Clone, Copy)]
struct AhciDisk {
    controller: Controller,
    port: u32,
    clb: u64,
    table: u64,
    dma: u64,
    sectors: u64,
}

fn reg(address: u64) -> u32 {
    unsafe { (address as *const u32).read_volatile() }
}

fn set_reg(address: u64, value: u32) {
    unsafe { (address as *mut u32).write_volatile(value) }
}

fn wait_until(mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..10_000_000 {
        if done() {
            return true;
        }
        core::hint::spin_loop();
    }
    done()
}

impl AhciDisk {
    fn port_base(&self) -> u64 {
        self.controller.abar + 0x100 + self.port as u64 * 0x80
    }

    fn stop(&self) -> bool {
        let p = self.port_base();
        set_reg(p + PORT_CMD, reg(p + PORT_CMD) & !CMD_ST);
        if !wait_until(|| reg(p + PORT_CMD) & CMD_CR == 0) {
            return false;
        }
        set_reg(p + PORT_CMD, reg(p + PORT_CMD) & !CMD_FRE);
        wait_until(|| reg(p + PORT_CMD) & CMD_FR == 0)
    }

    fn start(&self, fb: u64) -> bool {
        let p = self.port_base();
        if !self.stop() {
            return false;
        }
        unsafe {
            ptr::write_bytes(self.clb as *mut u8, 0, 1024);
            ptr::write_bytes(fb as *mut u8, 0, 256);
            ptr::write_bytes(self.table as *mut u8, 0, 512);
        }
        set_reg(p + PORT_CLB, self.clb as u32);
        set_reg(p + PORT_CLB + 4, (self.clb >> 32) as u32);
        set_reg(p + PORT_FB, fb as u32);
        set_reg(p + PORT_FB + 4, (fb >> 32) as u32);
        set_reg(p + PORT_IE, 0); // polling driver: no interrupts yet
        set_reg(p + PORT_SERR, u32::MAX);
        set_reg(p + PORT_IS, u32::MAX);
        set_reg(p + PORT_CMD, reg(p + PORT_CMD) | CMD_FRE);
        set_reg(p + PORT_CMD, reg(p + PORT_CMD) | CMD_ST);
        true
    }

    /// Issue one command in slot 0 and poll it to completion. Data
    /// moves through the DMA buffer; `bytes == 0` is a no-data command
    /// (FLUSH CACHE EXT), and `write` sets the header's write bit so
    /// the HBA sends the buffer to the disk instead of filling it.
    fn command(&self, fis: &[u8; 20], bytes: usize, write: bool) -> bool {
        if bytes as u64 > DMA_PAGES * PAGE {
            return false;
        }
        let p = self.port_base();
        if !wait_until(|| reg(p + PORT_TFD) & 0x88 == 0) {
            return false; // BSY or DRQ never cleared
        }
        unsafe {
            ptr::write_bytes(self.table as *mut u8, 0, 256);
            ptr::copy_nonoverlapping(fis.as_ptr(), self.table as *mut u8, fis.len());
            // One PRDT entry at table+0x80, when there is data.
            if bytes > 0 {
                let prdt = (self.table + 0x80) as *mut u32;
                prdt.write(self.dma as u32);
                prdt.add(1).write((self.dma >> 32) as u32);
                prdt.add(2).write(0);
                prdt.add(3).write(bytes as u32 - 1);
            }
            // Command header, slot 0: 5-dword FIS, write bit (6) when
            // sending, PRDT length in the top half.
            let header = self.clb as *mut u32;
            ptr::write_bytes(header as *mut u8, 0, 32);
            header.write(5 | if write { 1 << 6 } else { 0 } | if bytes > 0 { 1 << 16 } else { 0 });
            header.add(1).write(0);
            header.add(2).write(self.table as u32);
            header.add(3).write((self.table >> 32) as u32);
        }
        set_reg(p + PORT_IS, u32::MAX);
        set_reg(p + PORT_CI, 1);
        let finished = wait_until(|| reg(p + PORT_CI) & 1 == 0);
        finished && reg(p + PORT_IS) & (1 << 30) == 0 && reg(p + PORT_TFD) & 1 == 0
    }

    fn identify(&mut self) -> Option<([u8; 24], usize)> {
        let mut fis = [0u8; 20];
        fis[0] = 0x27; // host to device
        fis[1] = 0x80; // this is a command
        fis[2] = 0xec; // IDENTIFY DEVICE
        if !self.command(&fis, 512, false) {
            return None;
        }
        let word = |i: usize| unsafe { ((self.dma as *const u16).add(i)).read_unaligned() };
        let lba48 = (0..4).fold(0u64, |n, i| n | (word(100 + i) as u64) << (16 * i));
        self.sectors = if lba48 != 0 {
            lba48
        } else {
            word(60) as u64 | (word(61) as u64) << 16
        };
        let mut model = [0u8; 24];
        let mut len = 0;
        for i in 27..47 {
            for b in [(word(i) >> 8) as u8, word(i) as u8] {
                if (0x20..0x7f).contains(&b) && len < model.len() {
                    if b != b' ' || len > 0 {
                        model[len] = b;
                        len += 1;
                    }
                }
            }
        }
        while len > 0 && model[len - 1] == b' ' {
            len -= 1;
        }
        (self.sectors > 0).then_some((model, len))
    }

    fn read_sectors(&self, lba: u64, count: u64) -> bool {
        if count == 0
            || count > DMA_PAGES * PAGE / SECTOR
            || lba.checked_add(count).is_none_or(|end| end > self.sectors)
        {
            return false;
        }
        let mut fis = [0u8; 20];
        fis[0] = 0x27;
        fis[1] = 0x80;
        fis[2] = 0x25; // READ DMA EXT
        fis[4] = lba as u8;
        fis[5] = (lba >> 8) as u8;
        fis[6] = (lba >> 16) as u8;
        fis[7] = 0x40; // LBA mode
        fis[8] = (lba >> 24) as u8;
        fis[9] = (lba >> 32) as u8;
        fis[10] = (lba >> 40) as u8;
        fis[12] = count as u8;
        fis[13] = (count >> 8) as u8;
        self.command(&fis, (count * SECTOR) as usize, false)
    }

    /// WRITE DMA EXT. The only caller is the guarded FAT writer, which
    /// has already checked the range against the mounted data
    /// partition; this still refuses anything past the disk itself.
    /// `data` may be shorter than the sectors: the rest is zeroed, so
    /// a file's last cluster never leaks whatever the DMA buffer held.
    fn write_sectors(&self, lba: u64, count: u64, data: &[u8]) -> bool {
        if count == 0
            || count > DMA_PAGES * PAGE / SECTOR
            || lba.checked_add(count).is_none_or(|end| end > self.sectors)
            || data.len() as u64 > count * SECTOR
        {
            return false;
        }
        unsafe {
            ptr::write_bytes(self.dma as *mut u8, 0, (count * SECTOR) as usize);
            ptr::copy_nonoverlapping(data.as_ptr(), self.dma as *mut u8, data.len());
        }
        self.write_dma_sectors(lba, count)
    }

    /// WRITE DMA EXT of what the shared DMA buffer already holds.
    /// The guarded FAT writer reaches this through `write_sectors`
    /// above; the QEMU-only installer (installer.rs) uses it
    /// directly, because a partition chunk it just read from the
    /// source disk is already in the buffer and copying it onto
    /// itself would be wrong.  Bounds are still checked here, and
    /// the installer checks its own much narrower ones first.
    fn write_dma_sectors(&self, lba: u64, count: u64) -> bool {
        if count == 0
            || count > DMA_PAGES * PAGE / SECTOR
            || lba.checked_add(count).is_none_or(|end| end > self.sectors)
        {
            return false;
        }
        let mut fis = [0u8; 20];
        fis[0] = 0x27;
        fis[1] = 0x80;
        fis[2] = 0x35; // WRITE DMA EXT
        fis[4] = lba as u8;
        fis[5] = (lba >> 8) as u8;
        fis[6] = (lba >> 16) as u8;
        fis[7] = 0x40; // LBA mode
        fis[8] = (lba >> 24) as u8;
        fis[9] = (lba >> 32) as u8;
        fis[10] = (lba >> 40) as u8;
        fis[12] = count as u8;
        fis[13] = (count >> 8) as u8;
        self.command(&fis, (count * SECTOR) as usize, true)
    }

    /// FLUSH CACHE EXT: a save is only reported once the disk says the
    /// data left its cache.
    fn flush(&self) -> bool {
        let mut fis = [0u8; 20];
        fis[0] = 0x27;
        fis[1] = 0x80;
        fis[2] = 0xea; // FLUSH CACHE EXT
        self.command(&fis, 0, false)
    }

    fn dma_bytes(&self, offset: usize, len: usize) -> &[u8] {
        unsafe { core::slice::from_raw_parts((self.dma as *const u8).add(offset), len) }
    }
}

// ---- the block device ---------------------------------------------------------
//
// The one door GPT, FAT32 and the guarded writer go through, whichever
// transport mounted.  AHCI state is a handful of addresses and rides
// along here; NVMe queues are mutable (tails, heads, phase), so that
// state lives in nvme.rs and this side keeps only the size and the
// shared DMA buffer.  Disk work always runs with interrupts off, one
// command at a time, so the two can never interleave.

#[derive(Clone, Copy)]
enum Disk {
    Ahci(AhciDisk),
    Nvme { sectors: u64, dma: u64 },
}

impl Disk {
    fn sectors(&self) -> u64 {
        match self {
            Disk::Ahci(disk) => disk.sectors,
            Disk::Nvme { sectors, .. } => *sectors,
        }
    }

    fn read_sectors(&self, lba: u64, count: u64) -> bool {
        match self {
            Disk::Ahci(disk) => disk.read_sectors(lba, count),
            Disk::Nvme { .. } => nvme::read_sectors(lba, count),
        }
    }

    fn write_sectors(&self, lba: u64, count: u64, data: &[u8]) -> bool {
        match self {
            Disk::Ahci(disk) => disk.write_sectors(lba, count, data),
            Disk::Nvme { .. } => nvme::write_sectors(lba, count, data),
        }
    }

    fn flush(&self) -> bool {
        match self {
            Disk::Ahci(disk) => disk.flush(),
            Disk::Nvme { .. } => nvme::flush(),
        }
    }

    fn dma_bytes(&self, offset: usize, len: usize) -> &[u8] {
        match self {
            Disk::Ahci(disk) => disk.dma_bytes(offset, len),
            Disk::Nvme { dma, .. } => unsafe {
                core::slice::from_raw_parts((*dma as *const u8).add(offset), len)
            },
        }
    }

    /// Identity for the one-sector FAT cache below.  The installer
    /// builds a second State for its target disk at the same LBAs as
    /// the source, so the cache key must name the transport endpoint
    /// as well as the sector, never the sector alone.
    fn cache_key(&self) -> u64 {
        match self {
            Disk::Ahci(disk) => disk.port_base() ^ 0x4148_4349_0000_0000,
            Disk::Nvme { sectors, dma } => {
                dma ^ sectors.rotate_left(17) ^ 0x4e56_4d45_0000_0000
            }
        }
    }
}

// ---- GPT -------------------------------------------------------------------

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

fn le16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
fn le64(b: &[u8], at: usize) -> u64 {
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(bytes)
}

#[derive(Clone, Copy)]
struct Partition {
    start: u64,
    sectors: u64,
}

fn read_gpt(disk: &Disk) -> Option<([Partition; 8], usize)> {
    if !disk.read_sectors(1, 1) {
        return None;
    }
    let mut header = [0u8; 512];
    header.copy_from_slice(disk.dma_bytes(0, 512));
    if &header[..8] != b"EFI PART" {
        return None;
    }
    let header_size = le32(&header, 12) as usize;
    if !(92..=512).contains(&header_size) {
        return None;
    }
    let stored = le32(&header, 16);
    header[16..20].copy_from_slice(&[0; 4]);
    if crc32(&header[..header_size]) != stored {
        serial::write(b"GPT header CRC mismatch, refusing the disk\n");
        return None;
    }
    let entries_lba = le64(&header, 72);
    let count = le32(&header, 80) as usize;
    let size = le32(&header, 84) as usize;
    let entries_crc = le32(&header, 88);
    if count == 0 || count > 1024 || !(128..=512).contains(&size) {
        return None;
    }
    let bytes = count * size;
    if bytes as u64 > DMA_PAGES * PAGE
        || !disk.read_sectors(entries_lba, (bytes as u64).div_ceil(SECTOR))
    {
        return None;
    }
    if crc32(disk.dma_bytes(0, bytes)) != entries_crc {
        serial::write(b"GPT entries CRC mismatch, refusing the disk\n");
        return None;
    }
    let mut partitions = [Partition {
        start: 0,
        sectors: 0,
    }; 8];
    let mut found = 0;
    for i in 0..count {
        let e = disk.dma_bytes(i * size, 128);
        if e[..16].iter().all(|&b| b == 0) {
            continue;
        }
        let (start, end) = (le64(e, 32), le64(e, 40));
        if start == 0 || end < start || end >= disk.sectors() || found >= partitions.len() {
            continue;
        }
        partitions[found] = Partition {
            start,
            sectors: end - start + 1,
        };
        found += 1;
    }
    (found > 0).then_some((partitions, found))
}

// ---- FAT32 -------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Fat {
    sectors_per_cluster: u64,
    fat_start: u64,
    data_start: u64,
    root_cluster: u32,
    volume_serial: u32,
    clusters: u32,
    /// Write bounds and bookkeeping (storage_write.rs).
    partition_start: u64,
    total_sectors: u64,
    fat_count: u64,
    fat_size: u64,
    fsinfo: u64, // partition-relative, 0 when absent
    backup_boot: u64,
    /// The BPB label is FLOWDATA.  Executables are loaded only from
    /// this volume; writing additionally requires FAT mirroring.
    flowdata: bool,
    /// Only our own FLOWDATA volume, with FAT mirroring on, is ever
    /// written; anything else mounts read-only.
    writable: bool,
}

/// Entries one folder listing may hold.  The root Flow ships
/// already passed the old 32, which hid real programs from Files,
/// search and the scanner; 128 sees it whole with room to grow.
/// Callers own their buffer, so a small caller (the shell's
/// 48-row pipeline) keeps its own smaller, stated cap.
pub const MAX_LISTED: usize = 128;

/// Longest name Flow carries whole, in UTF-8 bytes: an Arabic
/// or long name is shown, opened and copied at this length or
/// refused by name, never silently cut.  FAT itself allows 255
/// UTF-16 units; a longer foreign name falls back to its short
/// alias here rather than arriving truncated.
pub const MAX_NAME: usize = 128;

/// FAT HIDDEN, SYSTEM and ARCHIVE may be changed by the Win32 setter.
pub const SETTABLE_FILE_ATTRIBUTES: u8 = 0x02 | 0x04 | 0x20;

#[derive(Clone, Copy)]
pub struct FileInfo {
    pub name: [u8; MAX_NAME],
    pub name_len: usize,
    /// The 8.3 alias under a long name (the name itself when it
    /// is plain 8.3), so a program can be told both, as Windows
    /// tells it, and no guard can be talked past by a display
    /// name hiding a protected alias.
    pub short_name: [u8; 12],
    pub short_len: usize,
    pub size: u32,
    pub directory: bool,
    /// Raw attributes in the FAT short directory entry.
    pub attributes: u8,
    /// FAT write date and time words, exactly as stored (0 when
    /// the disk says nothing); the Win32 layer converts a valid
    /// pair to a FILETIME and invents no date for an invalid one.
    pub modified_date: u16,
    pub modified_time: u16,
    /// Creation and last-access metadata are separate on FAT. Access
    /// has a date but no time, and creation's byte adds 10 ms steps.
    pub created_date: u16,
    pub created_time: u16,
    pub created_fraction: u8,
    pub accessed_date: u16,
}

pub const NO_FILE: FileInfo = FileInfo {
    name: [0; MAX_NAME],
    name_len: 0,
    short_name: [0; 12],
    short_len: 0,
    size: 0,
    directory: false,
    attributes: 0,
    modified_date: 0,
    modified_time: 0,
    created_date: 0,
    created_time: 0,
    created_fraction: 0,
    accessed_date: 0,
};

/// Name equality the FAT way: ASCII letters fold case, every
/// other byte (Arabic included) must match exactly.
pub(super) fn name_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|(x, y)| x.eq_ignore_ascii_case(y))
}

/// One UTF-8 scalar at `at`: (scalar, bytes), or None when the
/// bytes are not well-formed UTF-8 (overlong, surrogate and
/// past-U+10FFFF forms included).
pub(super) fn utf8_scalar(bytes: &[u8], at: usize) -> Option<(u32, usize)> {
    let first = *bytes.get(at)?;
    let (mut scalar, len, floor) = match first {
        0x00..=0x7f => return Some((first as u32, 1)),
        0xc2..=0xdf => ((first & 0x1f) as u32, 2, 0x80),
        0xe0..=0xef => ((first & 0x0f) as u32, 3, 0x800),
        0xf0..=0xf4 => ((first & 0x07) as u32, 4, 0x1_0000),
        _ => return None,
    };
    if at + len > bytes.len() {
        return None;
    }
    for i in 1..len {
        let b = bytes[at + i];
        if b & 0xc0 != 0x80 {
            return None;
        }
        scalar = (scalar << 6) | (b & 0x3f) as u32;
    }
    (scalar >= floor && scalar <= 0x10_ffff && !(0xd800..0xe000).contains(&scalar))
        .then_some((scalar, len))
}

/// Encode one scalar as UTF-8; bytes written, 0 when it does
/// not fit or is not a scalar.
pub(super) fn utf8_encode(scalar: u32, out: &mut [u8]) -> usize {
    let mut tmp = [0u8; 4];
    let len = if scalar < 0x80 {
        tmp[0] = scalar as u8;
        1
    } else if scalar < 0x800 {
        tmp[0] = 0xc0 | (scalar >> 6) as u8;
        tmp[1] = 0x80 | (scalar & 0x3f) as u8;
        2
    } else if scalar < 0x1_0000 {
        if (0xd800..0xe000).contains(&scalar) {
            return 0;
        }
        tmp[0] = 0xe0 | (scalar >> 12) as u8;
        tmp[1] = 0x80 | ((scalar >> 6) & 0x3f) as u8;
        tmp[2] = 0x80 | (scalar & 0x3f) as u8;
        3
    } else if scalar <= 0x10_ffff {
        tmp[0] = 0xf0 | (scalar >> 18) as u8;
        tmp[1] = 0x80 | ((scalar >> 12) & 0x3f) as u8;
        tmp[2] = 0x80 | ((scalar >> 6) & 0x3f) as u8;
        tmp[3] = 0x80 | (scalar & 0x3f) as u8;
        4
    } else {
        return 0;
    };
    if out.len() < len {
        return 0;
    }
    out[..len].copy_from_slice(&tmp[..len]);
    len
}

/// The FAT long-name checksum over the eleven short-name bytes.
pub(super) fn lfn_checksum(short: &[u8; 11]) -> u8 {
    short.iter().fold(0u8, |sum, &b| {
        ((sum & 1) << 7 | sum >> 1).wrapping_add(b)
    })
}

/// The display form of an eleven-byte short name: `NOTE.TXT`.
pub(super) fn short_display(short: &[u8; 11], out: &mut [u8; 12]) -> usize {
    let stem_len = short[..8]
        .iter()
        .rposition(|&b| b != b' ')
        .map_or(0, |i| i + 1);
    out[..stem_len].copy_from_slice(&short[..stem_len]);
    let ext_len = short[8..11]
        .iter()
        .rposition(|&b| b != b' ')
        .map_or(0, |i| i + 1);
    if ext_len == 0 {
        return stem_len;
    }
    out[stem_len] = b'.';
    out[stem_len + 1..stem_len + 1 + ext_len].copy_from_slice(&short[8..8 + ext_len]);
    stem_len + 1 + ext_len
}

/// Identity of an open FLOWDATA entry while it remains in its directory.
/// Long names and 8.3 aliases resolve to the same short directory entry.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct FileRangeId(u32, u32, [u8; 11]);

// An open Win32 file pins its FLOWDATA directory entry. FAT aliases
// share an identity, and moves/deletes of its ancestors must not turn
// an existing path-backed handle into access to a replacement file.
pub(crate) const FLOW_OPEN_SLOTS: usize = 8;
pub(crate) const FLOW_SHARE_READ: u8 = 1;
pub(crate) const FLOW_SHARE_WRITE: u8 = 2;
pub(crate) const FLOW_SHARE_ALL: u8 = 7;
pub(crate) const FLOW_SHARING_VIOLATION: &str = "file is in use by a Win32 handle";

#[derive(Clone, Copy)]
struct FlowOpen {
    file: FileRangeId,
    parents: [u32; 8],
    access: u8,
    share: u8,
}
static mut FLOW_OPEN: [Option<FlowOpen>; FLOW_OPEN_SLOTS] = [None; FLOW_OPEN_SLOTS];
fn flow_open() -> &'static mut [Option<FlowOpen>; FLOW_OPEN_SLOTS] {
    // Guest syscalls and desktop storage commands are serialized on one CPU.
    unsafe { &mut *ptr::addr_of_mut!(FLOW_OPEN) }
}

pub(crate) fn release_flow_open(slot: usize) { flow_open()[slot] = None; }

pub(crate) fn flow_sharing_conflict(path: &[u8], requested: u8, shared: u8) -> bool {
    // Attribute-only opens pin the entry but do not participate in data sharing.
    if requested == 0 || flow_open().iter().all(Option::is_none) { return false; }
    let Some(file) = file_range_id(path) else { return false; };
    flow_open().iter().flatten().any(|other| other.file == file && other.access != 0 && (
        requested & !other.share != 0 || other.access & !shared != 0
    ))
}

pub(crate) fn track_flow_open(slot: usize, path: &[u8], access: u8, share: u8) -> bool {
    let Some(file) = file_range_id(path) else { return false; };
    let Some(state) = (unsafe { (*ptr::addr_of!(STATE)).as_ref() }) else { return false; };
    let mut parents = [0; 8];
    for (i, (at, _)) in path.iter().enumerate().filter(|&(_, byte)| *byte == b'/').enumerate() {
        let Some(parent) = state.lookup(&path[..at]) else { return false; };
        let Some(saved) = parents.get_mut(i) else { return false; };
        if !parent.info.directory { return false; }
        *saved = parent.cluster;
    }
    flow_open()[slot] = Some(FlowOpen { file, parents, access, share });
    true
}

#[derive(Clone, Copy)]
struct Entry {
    info: FileInfo,
    cluster: u32,
    location: (u32, u32), // directory cluster and byte offset of the short entry
    /// The short alias under any long name, so the writer's code
    /// guard cannot be talked past with a friendly display name.
    short: [u8; 11],
}

#[derive(Clone, Copy)]
struct State {
    disk: Disk,
    fat: Fat,
}

static mut STATE: Option<State> = None;

fn probe_fat(disk: &Disk, partition: Partition) -> Option<Fat> {
    if !disk.read_sectors(partition.start, 1) {
        return None;
    }
    let b = disk.dma_bytes(0, 512);
    if b[510] != 0x55 || b[511] != 0xaa || le16(b, 11) != 512 {
        return None;
    }
    let sectors_per_cluster = b[13] as u64;
    let reserved = le16(b, 14) as u64;
    let fat_count = b[16] as u64;
    let root_entries = le16(b, 17);
    let fat_size = le32(b, 36) as u64;
    let total = if le16(b, 19) != 0 {
        le16(b, 19) as u64
    } else {
        le32(b, 32) as u64
    };
    if sectors_per_cluster == 0
        || !sectors_per_cluster.is_power_of_two()
        || sectors_per_cluster > DMA_PAGES * PAGE / SECTOR
        || reserved == 0
        || fat_count == 0
        || root_entries != 0
        || fat_size == 0
        || total == 0
        || total > partition.sectors
    {
        return None;
    }
    let fat_start = partition.start + reserved;
    let data_start = fat_start + fat_count * fat_size;
    let data_sectors = total.checked_sub(data_start - partition.start)?;
    let clusters = (data_sectors / sectors_per_cluster) as u32;
    // Small images can sit under the textbook FAT32 cluster
    // threshold; the BPB shape validated above is what we trust.
    let root_cluster = le32(b, 44);
    if root_cluster < 2 || root_cluster >= clusters + 2 {
        return None;
    }
    let fsinfo = le16(b, 48) as u64;
    let backup_boot = le16(b, 50) as u64;
    Some(Fat {
        sectors_per_cluster,
        fat_start,
        data_start,
        root_cluster,
        volume_serial: le32(b, 67),
        clusters,
        partition_start: partition.start,
        total_sectors: total,
        fat_count,
        fat_size,
        fsinfo: if fsinfo > 0 && fsinfo < reserved {
            fsinfo
        } else {
            0
        },
        backup_boot: if backup_boot > 0 && backup_boot + 1 < reserved {
            backup_boot
        } else {
            0
        },
        // Extended boot signature present, our label, and FAT
        // mirroring enabled (ext flags bit 7 clear) so updating every
        // FAT copy is the correct thing to do.
        flowdata: b[66] == 0x29 && &b[71..82] == b"FLOWDATA   ",
        writable: b[66] == 0x29 && &b[71..82] == b"FLOWDATA   " && le16(b, 40) & 0x80 == 0,
    })
}

/// One FAT sector, cached.  Walking a multi-megabyte file's chain
/// used to be one disk command per cluster (a 10 MiB program at
/// 1 KiB clusters: ten thousand commands before its first section
/// was even reached, and again for every streamed chunk that
/// restarted the walk).  Chains are usually near-sequential, so
/// one sector -- 128 entries -- removes almost all of that.  Disk
/// work is one interrupts-off task at a time, and every FAT write
/// in storage_write.rs invalidates this before it touches the
/// disk, so a cached sector can never outlive a chain change.
static mut FAT_CACHE: Option<(u64, u64, u64, [u8; 512])> = None;

pub(super) fn invalidate_fat_cache() {
    unsafe { *ptr::addr_of_mut!(FAT_CACHE) = None };
}

impl State {
    /// The raw FAT entry for one cluster, through the cache above.
    fn fat_value(&self, cluster: u32) -> Option<u32> {
        let offset = cluster as u64 * 4;
        let sector = offset / SECTOR;
        let key = (self.disk.cache_key(), self.fat.fat_start, sector);
        let cached = unsafe { &*ptr::addr_of!(FAT_CACHE) };
        if !matches!(cached, Some((a, b, c, _)) if (*a, *b, *c) == key) {
            if !self.disk.read_sectors(self.fat.fat_start + sector, 1) {
                return None;
            }
            let mut bytes = [0u8; 512];
            bytes.copy_from_slice(self.disk.dma_bytes(0, 512));
            unsafe { *ptr::addr_of_mut!(FAT_CACHE) = Some((key.0, key.1, key.2, bytes)) };
        }
        let (_, _, _, bytes) = unsafe { (*ptr::addr_of!(FAT_CACHE)).as_ref()? };
        Some(le32(bytes, (offset % SECTOR) as usize) & 0x0fff_ffff)
    }

    fn next_cluster(&self, cluster: u32) -> Option<u32> {
        let value = self.fat_value(cluster)?;
        (value >= 2 && value < self.fat.clusters + 2).then_some(value)
    }

    fn read_cluster(&self, cluster: u32) -> bool {
        cluster >= 2
            && cluster < self.fat.clusters + 2
            && self.disk.read_sectors(
                self.fat.data_start + (cluster as u64 - 2) * self.fat.sectors_per_cluster,
                self.fat.sectors_per_cluster,
            )
    }

    /// Every real entry of one directory, in disk order, until the
    /// visitor says stop.  The listing cap below is a display bound,
    /// never a lookup bound: a file created past the thirty-second
    /// root entry must still be found by name (the DXRT round proved
    /// the old shape lost exactly that file).
    fn scan(&self, first: u32, visit: &mut dyn FnMut(Entry) -> bool) {
        let _ = self.scan_checked(first, visit);
    }

    /// Same directory decoder, with an explicit failure signal for
    /// operations which promise an entire tree (not a partial listing).
    fn scan_checked(&self, first: u32, visit: &mut dyn FnMut(Entry) -> bool) -> bool {
        let mut cluster = first;
        // A long name in UTF-16 units, gathered last-piece-first
        // as FAT stores it and proved whole -- sequence order,
        // the last-piece flag, one checksum, the short entry's
        // own checksum -- before it is believed.  Anything less
        // falls back to the short alias, never to a mangled name.
        let mut long = [0u16; MAX_NAME];
        let mut long_checksum = 0u8;
        let mut long_next = 0usize; // next sequence expected, 0 = none
        let mut long_ok = false;
        // Bounded chain: a corrupt FAT must not spin the kernel.
        for _ in 0..4096 {
            let current = cluster;
            if !self.read_cluster(current) { return false; }
            let bytes = (self.fat.sectors_per_cluster * SECTOR) as usize;
            let mut ended = false;
            for at in (0..bytes).step_by(32) {
                let e = self.disk.dma_bytes(at, 32);
                if e[0] == 0 {
                    ended = true;
                    break;
                }
                if e[0] == 0xe5 {
                    long_next = 0;
                    long_ok = false;
                    continue;
                }
                let attributes = e[11];
                if attributes == 0x0f {
                    let sequence = (e[0] & 0x1f) as usize;
                    let last = e[0] & 0x40 != 0;
                    if last {
                        long = [0; MAX_NAME];
                        long_checksum = e[13];
                        long_next = sequence;
                        long_ok = (1..=10).contains(&sequence)
                            && e[12] == 0
                            && le16(e, 26) == 0;
                    }
                    if long_ok
                        && sequence == long_next
                        && sequence >= 1
                        && e[13] == long_checksum
                        && e[12] == 0
                        && le16(e, 26) == 0
                    {
                        let base = (sequence - 1) * 13;
                        let offsets = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
                        for (i, offset) in offsets.iter().enumerate() {
                            if base + i < long.len() {
                                long[base + i] = le16(e, *offset);
                            } else if le16(e, *offset) != 0 && le16(e, *offset) != 0xffff {
                                long_ok = false; // longer than Flow carries whole
                            }
                        }
                        long_next = sequence - 1;
                    } else {
                        long_ok = false;
                        long_next = 0;
                    }
                    continue;
                }
                if attributes & 0x08 != 0 {
                    long_next = 0;
                    long_ok = false;
                    continue; // volume label
                }
                let mut short = [b' '; 11];
                short.copy_from_slice(&e[..11]);
                let mut info = NO_FILE;
                info.short_len = short_display(&short, &mut info.short_name);
                let mut decoded = false;
                if long_ok && long_next == 0 && lfn_checksum(&short) == long_checksum {
                    // UTF-16 to UTF-8 whole: surrogate pairs
                    // included, a lone surrogate or a forbidden
                    // character refuses the long name whole.
                    let units = long
                        .iter()
                        .position(|&u| u == 0)
                        .unwrap_or(long.len());
                    let mut at = 0usize;
                    let mut out = 0usize;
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
                            || matches!(scalar, 0x22 | 0x2a | 0x2f | 0x3a | 0x3c | 0x3e
                                | 0x3f | 0x5c | 0x7c)
                        {
                            decoded = false;
                            break;
                        }
                        let n = utf8_encode(scalar, &mut info.name[out..]);
                        if n == 0 {
                            decoded = false;
                            break;
                        }
                        out += n;
                        at += 1;
                    }
                    if decoded {
                        info.name_len = out;
                    }
                }
                if !decoded {
                    info.name[..info.short_len]
                        .copy_from_slice(&info.short_name[..info.short_len]);
                    info.name_len = info.short_len;
                }
                long_next = 0;
                long_ok = false;
                if &info.name[..info.name_len] == b"." || &info.name[..info.name_len] == b".." {
                    continue;
                }
                info.size = le32(e, 28);
                info.directory = attributes & 0x10 != 0;
                info.attributes = attributes;
                info.modified_time = le16(e, 22);
                info.modified_date = le16(e, 24);
                info.created_fraction = e[13];
                info.created_time = le16(e, 14);
                info.created_date = le16(e, 16);
                info.accessed_date = le16(e, 18);
                if !visit(Entry {
                    info,
                    cluster: ((le16(e, 20) as u32) << 16) | le16(e, 26) as u32,
                    location: (current, at as u32),
                    short,
                }) {
                    return true; // visitor requested an early stop
                }
            }
            if ended { return true; }
            let Some(next) = self.fat_value(current) else { return false; };
            if next >= 0x0fff_fff8 { return true; }
            if next < 2 || next >= self.fat.clusters + 2 { return false; }
            cluster = next;
        }
        false // chain exceeded the directory scan bound
    }

    fn lookup(&self, path: &[u8]) -> Option<Entry> {
        let mut cluster = self.fat.root_cluster;
        let mut result = None;
        for component in path.split(|&b| b == b'/' || b == b'\\') {
            if component.is_empty() {
                continue;
            }
            let mut found = None;
            self.scan(cluster, &mut |entry| {
                // The long name or its short alias, as Windows
                // opens either; guards below check the alias
                // itself, so neither spelling talks past them.
                if name_eq(&entry.info.name[..entry.info.name_len], component)
                    || name_eq(&entry.info.short_name[..entry.info.short_len], component)
                {
                    found = Some(entry);
                    false
                } else {
                    true
                }
            });
            let entry = found?;
            result = Some(entry);
            cluster = entry.cluster;
        }
        result
    }

    fn path_has_flow_open(&self, path: &[u8]) -> bool {
        if !self.fat.flowdata || flow_open().iter().all(Option::is_none) { return false; }
        let Some(entry) = self.lookup(path) else { return false; };
        if entry.info.directory {
            entry.cluster >= 2 && flow_open().iter().flatten().any(|open| open.parents.contains(&entry.cluster))
        } else {
            let key = FileRangeId(entry.location.0, entry.location.1, entry.short);
            flow_open().iter().flatten().any(|open| open.file == key)
        }
    }

    fn read_at(&self, path: &[u8], offset: usize, out: &mut [u8]) -> Option<usize> {
        let entry = self.lookup(path)?;
        if entry.info.directory || offset >= entry.info.size as usize {
            return Some(0);
        }
        let wanted = out.len().min(entry.info.size as usize - offset);
        let cluster_bytes = (self.fat.sectors_per_cluster * SECTOR) as usize;
        let mut cluster = Some(entry.cluster);
        for _ in 0..offset / cluster_bytes {
            cluster = self.next_cluster(cluster?);
        }
        let mut done = 0;
        let mut within = offset % cluster_bytes;
        while done < wanted {
            let current = cluster?;
            if !(current >= 2 && current < self.fat.clusters + 2) {
                return None;
            }
            // Follow the chain a little way first, then read a
            // contiguous run in one DMA command (64 KiB buffer).
            // Loading a multi-megabyte EXE cluster by cluster was
            // thousands of polling commands for no safety at all:
            // every cluster here is still chain-checked and bounded.
            let mut run = 1usize;
            let mut last = current;
            let mut following = self.next_cluster(current);
            while within == 0
                && (run + 1) * cluster_bytes <= 64 * 1024
                && done + run * cluster_bytes < wanted
                && following == Some(last + 1)
            {
                last += 1;
                run += 1;
                following = self.next_cluster(last);
            }
            if !self.disk.read_sectors(
                self.fat.data_start + (current as u64 - 2) * self.fat.sectors_per_cluster,
                self.fat.sectors_per_cluster * run as u64,
            ) {
                return None;
            }
            let take = (run * cluster_bytes - within).min(wanted - done);
            out[done..done + take].copy_from_slice(self.disk.dma_bytes(within, take));
            done += take;
            within = 0;
            cluster = following;
        }
        Some(done)
    }
}

/// Whether a path's first component is one of the protected
/// root places under either spelling: its long name or the
/// short alias beneath it.  A friendly long name over
/// FLOWACCT.DAT, FLOWTRSH or FLOWCA is still that place.
pub(super) fn root_place_protected(path: &[u8], include_roots: bool) -> bool {
    let Some(first) = path
        .split(|&b| b == b'/' || b == b'\\')
        .find(|p| !p.is_empty())
    else {
        return false;
    };
    if name_eq(first, ACCOUNT_FILE)
        || name_eq(first, b"FLOWTRSH")
        || (include_roots && name_eq(first, b"FLOWCA"))
    {
        return true;
    }
    let Some(state) = (unsafe { (*ptr::addr_of!(STATE)).as_ref() }) else {
        return false;
    };
    let mut protected = false;
    state.scan(state.fat.root_cluster, &mut |entry| {
        if name_eq(&entry.info.name[..entry.info.name_len], first)
            || name_eq(&entry.info.short_name[..entry.info.short_len], first)
        {
            protected = name_eq(&entry.info.short_name[..entry.info.short_len], ACCOUNT_FILE)
                || name_eq(&entry.info.short_name[..entry.info.short_len], b"FLOWTRSH")
                || (include_roots
                    && name_eq(&entry.info.short_name[..entry.info.short_len], b"FLOWCA"))
                || name_eq(&entry.info.name[..entry.info.name_len], ACCOUNT_FILE)
                || name_eq(&entry.info.name[..entry.info.name_len], b"FLOWTRSH")
                || (include_roots
                    && name_eq(&entry.info.name[..entry.info.name_len], b"FLOWCA"));
            false
        } else {
            true
        }
    });
    protected
}

/// System-call entry point: read a named file from the mounted FAT32
/// volume, straight off the disk on every call. Read-only, root or
/// subdirectory path, bounded by the caller's buffer.
pub fn read_file(path: &[u8], out: &mut [u8]) -> Option<usize> {
    read_file_at(path, 0, out)
}

/// A bounded window of one file, straight off the disk: how the root
/// store is hashed in chunks, its index searched one entry at a
/// time, and only the one matching certificate loaded (roots.rs).
/// The account verifier stays hidden here exactly as in read_file.
pub fn read_file_at(path: &[u8], offset: usize, out: &mut [u8]) -> Option<usize> {
    if is_account_path(path) || is_trash_path(path) || root_place_protected(path, false) {
        return None; // neither the verifier nor a trashed file is programs' to read
    }
    unsafe { (*ptr::addr_of!(STATE)).as_ref()?.read_at(path, offset, out) }
}

/// The account door: the fixed name, its real size (so the strict
/// parser sees a truncated or padded file as what it is), and
/// `usize::MAX` for a folder or a failed read -- present, but never
/// a valid account, so the desktop fails closed instead of booting
/// past damage.  `None` is only a disk with no account at all.
pub fn read_account(out: &mut [u8]) -> Option<usize> {
    let state = unsafe { (*ptr::addr_of!(STATE)).as_ref()? };
    let entry = state.lookup(ACCOUNT_FILE)?;
    if entry.info.directory {
        return Some(usize::MAX);
    }
    let size = entry.info.size as usize;
    match state.read_at(ACCOUNT_FILE, 0, out) {
        Some(n) if n == size.min(out.len()) => Some(size),
        _ => Some(usize::MAX),
    }
}

/// Whether the mounted volume is the labelled FLOWDATA volume.
/// The EXE loader refuses every other volume, even for reading.
pub fn flowdata_mounted() -> bool {
    unsafe { (*ptr::addr_of!(STATE)).as_ref() }.is_some_and(|state| state.fat.flowdata)
}

/// Whether a path exists, whether it is a folder, and its size.
/// Used by the Win32 layer to return a real Windows error instead of
/// guessing from a failed read.
pub fn path_info(path: &[u8]) -> Option<(bool, u32)> {
    let info = path_entry_info(path)?;
    Some((info.directory, info.size))
}

/// The visible FAT name for a path looked up by either spelling.  This
/// uses the same protected-root checks as every ordinary file read.
pub fn path_entry_info(path: &[u8]) -> Option<FileInfo> {
    if is_account_path(path) || is_trash_path(path) || root_place_protected(path, false) {
        return None;
    }
    Some(unsafe { (*ptr::addr_of!(STATE)).as_ref()? }.lookup(path)?.info)
}

/// The FAT32 BPB volume ID, not the disk controller's device serial.
pub(crate) fn flowdata_volume_serial() -> Option<u32> {
    let state = unsafe { (*ptr::addr_of!(STATE)).as_ref()? };
    state.fat.flowdata.then_some(state.fat.volume_serial)
}

/// A live file's opaque ID follows its short entry slot, not its name
/// or its data cluster (which can be zero, or change as the file grows).
/// Open handles pin the entry. An ID can be reused after deletion.
pub(crate) fn flowdata_regular_file_identity(path: &[u8]) -> Option<(FileInfo, u32, u64)> {
    if is_account_path(path) || is_trash_path(path) || root_place_protected(path, false) {
        return None;
    }
    let state = unsafe { (*ptr::addr_of!(STATE)).as_ref()? };
    if !state.fat.flowdata { return None; }
    let entry = state.lookup(path).filter(|entry| !entry.info.directory)?;
    let (cluster, offset) = entry.location;
    Some((entry.info, state.fat.volume_serial, u64::from(cluster) << 32 | u64::from(offset)))
}

/// The actual FAT allocation, not the logical EOF rounded to a cluster.
/// Refuse invalid or expensive chains instead of guessing: this runs
/// synchronously with interrupts off and must bound both CPU and disk work.
pub(crate) fn flowdata_regular_file_sizes(path: &[u8]) -> Result<(u64, u64), &'static str> {
    if is_account_path(path) || is_trash_path(path) || root_place_protected(path, false) {
        return Err("not a regular file");
    }
    let state = unsafe { (*ptr::addr_of!(STATE)).as_ref() }.ok_or("not a regular file")?;
    let entry = state.lookup(path).filter(|e| state.fat.flowdata && !e.info.directory)
        .ok_or("not a regular file")?;
    let eof = u64::from(entry.info.size);
    let mut cluster = entry.cluster;
    if cluster == 0 {
        return if eof == 0 { Ok((0, 0)) } else { Err("invalid FAT chain") };
    }
    let cluster_bytes = state.fat.sectors_per_cluster * SECTOR;
    let mut previous_sector = u64::MAX;
    let mut sector_visits = 0;
    // Brent cycle detection performs no extra disk reads.
    let mut checkpoint = cluster;
    let mut span = 1;
    let mut distance = 0;
    for count in 1..=state.fat.clusters.min(128 * 1024) {
        let sector = u64::from(cluster) * 4 / SECTOR;
        if cluster < 2 || cluster - 2 >= state.fat.clusters || cluster >= 0x0fff_fff0
            || sector >= state.fat.fat_size
        {
            return Err("invalid FAT chain");
        }
        if sector != previous_sector {
            sector_visits += 1;
            if sector_visits > 1024 { return Err("FAT query bound"); }
            previous_sector = sector;
        }
        let next = state.fat_value(cluster).ok_or("could not read FAT")?;
        if next >= 0x0fff_fff8 {
            let allocation = u64::from(count) * cluster_bytes;
            return if eof <= allocation { Ok((allocation, eof)) } else { Err("invalid FAT chain") };
        }
        distance += 1;
        if next == checkpoint { return Err("invalid FAT chain"); }
        if distance == span {
            checkpoint = next;
            span *= 2;
            distance = 0;
        }
        cluster = next;
    }
    if state.fat.clusters > 128 * 1024 { Err("FAT query bound") } else { Err("invalid FAT chain") }
}

pub fn file_range_id(path: &[u8]) -> Option<FileRangeId> {
    if is_account_path(path) || is_trash_path(path) || root_place_protected(path, false) {
        return None;
    }
    let state = unsafe { (*ptr::addr_of!(STATE)).as_ref()? };
    let entry = state.lookup(path)?;
    (state.fat.flowdata && !entry.info.directory)
        .then_some(FileRangeId(entry.location.0, entry.location.1, entry.short))
}

/// List the root (empty path) or one subdirectory, straight off the
/// disk on every call.
pub fn list_dir(path: &[u8], out: &mut [FileInfo]) -> usize {
    list_dir_limited(path, out).0
}

/// `list_dir`, plus whether a real entry past the caller's buffer
/// was seen.  Flow Shield needs the second value: a report must
/// name a folder it could not see whole, and the hidden verifier
/// must not mask that by shrinking the count.  Entries go straight
/// into the caller's buffer: no fixed table here decides for every
/// caller, and the verifier is skipped before the cap, never after.
pub fn list_dir_limited(path: &[u8], out: &mut [FileInfo]) -> (usize, bool) {
    if is_trash_path(path) || root_place_protected(path, false) {
        return (0, false);
    }
    let Some(state) = (unsafe { (*ptr::addr_of!(STATE)).as_ref() }) else {
        return (0, false);
    };
    let cluster = if path.is_empty() {
        state.fat.root_cluster
    } else {
        match state.lookup(path) {
            Some(entry) if entry.info.directory => entry.cluster,
            _ => return (0, false),
        }
    };
    let mut count = 0;
    let mut truncated = false;
    state.scan(cluster, &mut |entry| {
        // The verifier is not listed at the root, so Files, search
        // and `ls` never offer it as something to open or delete.
        if path.is_empty()
            && (name_eq(&entry.info.name[..entry.info.name_len], ACCOUNT_FILE)
                || name_eq(&entry.info.name[..entry.info.name_len], b"FLOWTRSH")
                || name_eq(&entry.info.short_name[..entry.info.short_len], ACCOUNT_FILE)
                || name_eq(&entry.info.short_name[..entry.info.short_len], b"FLOWTRSH"))
        {
            return true;
        }
        if count < out.len() {
            out[count] = entry.info;
            count += 1;
        } else {
            truncated = true;
        }
        true
    });
    (count, truncated)
}

/// Walk every listed entry of one folder, however many there are,
/// without holding them: the huge-folder door.  Same hiding rules
/// as `list_dir_limited`.
fn scan_listed(path: &[u8], visit: &mut dyn FnMut(FileInfo) -> bool) {
    if is_trash_path(path) || root_place_protected(path, false) {
        return;
    }
    let Some(state) = (unsafe { (*ptr::addr_of!(STATE)).as_ref() }) else {
        return;
    };
    let cluster = if path.is_empty() {
        state.fat.root_cluster
    } else {
        match state.lookup(path) {
            Some(entry) if entry.info.directory => entry.cluster,
            _ => return,
        }
    };
    let mut stopped = false;
    state.scan(cluster, &mut |entry| {
        if stopped {
            return false;
        }
        if path.is_empty()
            && (name_eq(&entry.info.name[..entry.info.name_len], ACCOUNT_FILE)
                || name_eq(&entry.info.name[..entry.info.name_len], b"FLOWTRSH")
                || name_eq(&entry.info.short_name[..entry.info.short_len], ACCOUNT_FILE)
                || name_eq(&entry.info.short_name[..entry.info.short_len], b"FLOWTRSH"))
        {
            return true;
        }
        if !visit(entry.info) {
            stopped = true;
            return false;
        }
        true
    });
}

/// One page of a folder of any size, in disk order, plus the true
/// total.  Files pages through a folder with thousands of rows
/// holding only the page it shows; nothing is loaded whole.
pub fn list_dir_page(path: &[u8], skip: usize, out: &mut [FileInfo]) -> (usize, usize) {
    let mut total = 0usize;
    let mut written = 0usize;
    scan_listed(path, &mut |info| {
        if total >= skip && written < out.len() {
            out[written] = info;
            written += 1;
        }
        total += 1;
        true
    });
    (written, total)
}

/// Streaming name search over a folder of any size: every entry
/// is tested as it streams past, matches page into `out`, and the
/// total match count is exact.  ASCII case-insensitive substring,
/// the same rule Files always used.
pub fn search_dir_page(
    path: &[u8],
    needle: &[u8],
    skip: usize,
    out: &mut [FileInfo],
) -> (usize, usize) {
    let mut total = 0usize;
    let mut written = 0usize;
    scan_listed(path, &mut |info| {
        let name = &info.name[..info.name_len];
        let hit = needle.is_empty()
            || name.windows(needle.len()).any(|window| {
                window
                    .iter()
                    .zip(needle)
                    .all(|(a, b)| a.eq_ignore_ascii_case(b))
            });
        if hit {
            if total >= skip && written < out.len() {
                out[written] = info;
                written += 1;
            }
            total += 1;
        }
        true
    });
    (written, total)
}

/// Sorted, searched paging over a folder of any size.  The whole
/// folder is never held by the caller: matches stream into a
/// bounded static cache (4096 entries), are sorted there once per
/// (path, needle, sort, generation), and pages are copied out.
/// The total is exact even past the cache; past 4096 matches the
/// sorted order covers the first 4096 in disk order, which the
/// docs name instead of hiding.  Sort: 0 name, 1 size, 2 type;
/// folders first either way, as Files always showed them.
pub const MAX_DIR_CACHE: usize = 4096;
static mut DIR_CACHE: [FileInfo; MAX_DIR_CACHE] = [NO_FILE; MAX_DIR_CACHE];
static mut DIR_CACHE_ORDER: [u16; MAX_DIR_CACHE] = [0; MAX_DIR_CACHE];
static mut DIR_CACHE_COUNT: usize = 0;
static mut DIR_CACHE_TOTAL: usize = 0;
static mut DIR_CACHE_KEY: ([u8; 96], usize, [u8; 32], usize, u8, bool, u64) =
    ([0; 96], 0, [0; 32], 0, 0, false, u64::MAX);


fn extension_of<'a>(x: &'a FileInfo) -> &'a [u8] {
    let name = &x.name[..x.name_len];
    match name.iter().rposition(|&c| c == b'.') {
        Some(i) => &name[i + 1..],
        None => &[][..],
    }
}

fn entry_order(a: &FileInfo, b: &FileInfo, sort: u8, desc: bool) -> core::cmp::Ordering {
    use core::cmp::Ordering;
    if a.directory != b.directory {
        return if a.directory {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    let name_cmp = |x: &FileInfo, y: &FileInfo| {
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

pub fn list_dir_sorted_page(
    path: &[u8],
    needle: &[u8],
    sort: u8,
    desc: bool,
    skip: usize,
    out: &mut [FileInfo],
) -> (usize, usize) {
    let generation = change_generation();
    let key_matches = unsafe {
        let key = &*ptr::addr_of!(DIR_CACHE_KEY);
        key.1 == path.len()
            && &key.0[..key.1] == path
            && key.3 == needle.len()
            && &key.2[..key.3] == needle
            && key.4 == sort
            && key.5 == desc
            && key.6 == generation
    };
    if !key_matches {
        let mut count = 0usize;
        let mut total = 0usize;
        scan_listed(path, &mut |info| {
            let name = &info.name[..info.name_len];
            let hit = needle.is_empty()
                || name.windows(needle.len()).any(|window| {
                    window
                        .iter()
                        .zip(needle)
                        .all(|(a, b)| a.eq_ignore_ascii_case(b))
                });
            if hit {
                if count < MAX_DIR_CACHE {
                    unsafe {
                        (*ptr::addr_of_mut!(DIR_CACHE))[count] = info;
                        (*ptr::addr_of_mut!(DIR_CACHE_ORDER))[count] = count as u16;
                    }
                    count += 1;
                }
                total += 1;
            }
            true
        });
        // Insertion sort of indices; 4096 entries worst case is
        // about 8M comparisons once per folder change, not per
        // frame, because the key above caches it.
        for i in 1..count {
            let mut j = i;
            while j > 0 {
                let (a, b) = unsafe {
                    let order = &*ptr::addr_of!(DIR_CACHE_ORDER);
                    let cache = &*ptr::addr_of!(DIR_CACHE);
                    (
                        cache[order[j - 1] as usize],
                        cache[order[j] as usize],
                    )
                };
                if entry_order(&a, &b, sort, desc) != core::cmp::Ordering::Greater {
                    break;
                }
                unsafe {
                    (*ptr::addr_of_mut!(DIR_CACHE_ORDER)).swap(j - 1, j);
                }
                j -= 1;
            }
        }
        unsafe {
            *ptr::addr_of_mut!(DIR_CACHE_COUNT) = count;
            *ptr::addr_of_mut!(DIR_CACHE_TOTAL) = total;
            let key = &mut *ptr::addr_of_mut!(DIR_CACHE_KEY);
            // A path or needle past the key buffers is never
            // cached under a cut key (the next compare would
            // slice past the buffer): usize::MAX never matches,
            // so such a folder simply rescans each page.
            key.0 = [0; 96];
            key.0[..path.len().min(96)].copy_from_slice(&path[..path.len().min(96)]);
            key.1 = if path.len() <= 96 { path.len() } else { usize::MAX };
            key.2 = [0; 32];
            key.2[..needle.len().min(32)].copy_from_slice(&needle[..needle.len().min(32)]);
            key.3 = if needle.len() <= 32 { needle.len() } else { usize::MAX };
            key.4 = sort;
            key.5 = desc;
            key.6 = generation;
        }
    }
    let (count, total) = unsafe {
        (
            *ptr::addr_of!(DIR_CACHE_COUNT),
            *ptr::addr_of!(DIR_CACHE_TOTAL),
        )
    };
    let mut written = 0usize;
    while written < out.len() && skip + written < count {
        let index = unsafe { (*ptr::addr_of!(DIR_CACHE_ORDER))[skip + written] } as usize;
        out[written] = unsafe { (*ptr::addr_of!(DIR_CACHE))[index] };
        written += 1;
    }
    (written, total)
}

// ---- change watching -----------------------------------------------------------
//
// One generation counter for the FLOWDATA volume plus a ring of
// the last changed paths.  Every guarded write notes its path
// here; Files refreshes a pane whose folder changed under it,
// and a Windows program's change-notification handle signals when
// its watched folder is touched.  NTFS is read-only, so nothing
// inside Flow can change it and it needs no watcher.

const CHANGE_RING: usize = 8;
static mut CHANGE_GEN: u64 = 0;
static mut CHANGE_PATHS: [[u8; 384]; CHANGE_RING] = [[0; 384]; CHANGE_RING];
static mut CHANGE_LENS: [usize; CHANGE_RING] = [0; CHANGE_RING];
static mut CHANGE_GENS: [u64; CHANGE_RING] = [0; CHANGE_RING];

/// Called by the guarded writer after a change really landed.
pub(super) fn note_change(path: &[u8]) {
    unsafe {
        let gen = *ptr::addr_of!(CHANGE_GEN) + 1;
        *ptr::addr_of_mut!(CHANGE_GEN) = gen;
        let slot = (gen as usize) % CHANGE_RING;
        let take = path.len().min(384);
        (&mut (*ptr::addr_of_mut!(CHANGE_PATHS))[slot])[..take].copy_from_slice(&path[..take]);
        (*ptr::addr_of_mut!(CHANGE_LENS))[slot] = take;
        (*ptr::addr_of_mut!(CHANGE_GENS))[slot] = gen;
    }
}

pub fn change_generation() -> u64 {
    unsafe { *ptr::addr_of!(CHANGE_GEN) }
}

/// Did anything at or under `watch` (empty = the root, which
/// watches everything) change after generation `since`?  A change
/// to a parent folder counts too: the watched folder may have
/// been renamed or deleted whole.
pub fn changed_since(since: u64, watch: &[u8]) -> bool {
    if change_generation() == since {
        return false;
    }
    if watch.is_empty() {
        return true;
    }
    for slot in 0..CHANGE_RING {
        let (gen, len) = unsafe {
            (
                (*ptr::addr_of!(CHANGE_GENS))[slot],
                (*ptr::addr_of!(CHANGE_LENS))[slot],
            )
        };
        if gen <= since || len == 0 {
            continue;
        }
        let changed = unsafe { &(&(*ptr::addr_of!(CHANGE_PATHS))[slot])[..len] };
        if path_at_or_under(changed, watch) || path_at_or_under(watch, changed) {
            return true;
        }
    }
    // More changes than the ring holds since `since`: say yes
    // rather than risk a watcher sleeping through a real change.
    change_generation() - since > CHANGE_RING as u64
}

fn path_at_or_under(path: &[u8], folder: &[u8]) -> bool {
    if folder.is_empty() {
        return true;
    }
    path.len() >= folder.len()
        && path[..folder.len()].eq_ignore_ascii_case(folder)
        && (path.len() == folder.len()
            || path[folder.len()] == b'/'
            || path[folder.len()] == b'\\')
}

// ---- the AHCI inventory --------------------------------------------------------
//
// Every plain SATA disk on every AHCI controller found at boot, up to
// a fixed cap, whether or not it mounted.  Each port owns its command
// list, received-FIS area and command table (one frame, at the
// alignments AHCI asks for), because a port that is running points
// at those structures in hardware and they must never be reused for
// another port.  Only the 64 KiB data buffer is shared, and that is
// safe for the same reason the NVMe door shares it: disk work runs
// with interrupts off, one polling command at a time, so two
// commands can never be in the buffer at once.

const MAX_AHCI_DISKS: usize = 16;

#[derive(Clone, Copy)]
struct AhciEntry {
    disk: AhciDisk,
    model: [u8; 24],
    model_len: usize,
}

static mut AHCI_DISKS: [Option<AhciEntry>; MAX_AHCI_DISKS] = [None; MAX_AHCI_DISKS];
static mut AHCI_COUNT: usize = 0;

/// One inventoried AHCI disk, as the Terminal names it: `ahci<index>`
/// is stable for this boot, and the PCI address, port, model and size
/// are what IDENTIFY and PCI actually said.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct AhciSummary {
    pub index: usize,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub port: u32,
    pub sectors: u64,
    pub model: [u8; 24],
    pub model_len: usize,
    /// This is the disk whose FAT32 volume is mounted.
    pub mounted: bool,
}

pub const NO_AHCI: AhciSummary = AhciSummary {
    index: 0,
    bus: 0,
    device: 0,
    function: 0,
    port: 0,
    sectors: 0,
    model: [0; 24],
    model_len: 0,
    mounted: false,
};

fn same_ahci(a: &AhciDisk, b: &AhciDisk) -> bool {
    a.controller.bus == b.controller.bus
        && a.controller.device == b.controller.device
        && a.controller.function == b.controller.function
        && a.controller.abar == b.controller.abar
        && a.port == b.port
}

fn ahci_entry(index: usize) -> Option<AhciEntry> {
    if index >= unsafe { *ptr::addr_of!(AHCI_COUNT) } {
        return None;
    }
    unsafe { (*ptr::addr_of!(AHCI_DISKS))[index] }
}

fn ahci_count() -> usize {
    unsafe { *ptr::addr_of!(AHCI_COUNT) }
}

fn summarize(index: usize, entry: &AhciEntry) -> AhciSummary {
    let mounted = unsafe { (*ptr::addr_of!(STATE)).as_ref() }.is_some_and(
        |state| matches!(&state.disk, Disk::Ahci(disk) if same_ahci(disk, &entry.disk)),
    );
    AhciSummary {
        index,
        bus: entry.disk.controller.bus,
        device: entry.disk.controller.device,
        function: entry.disk.controller.function,
        port: entry.disk.port,
        sectors: entry.disk.sectors,
        model: entry.model,
        model_len: entry.model_len,
        mounted,
    }
}

/// The boot-time AHCI inventory, for `disks` and `install`.
pub fn ahci_disks(out: &mut [AhciSummary]) -> usize {
    let mut found = 0;
    for index in 0..ahci_count() {
        let Some(entry) = ahci_entry(index) else {
            continue;
        };
        if found >= out.len() {
            break;
        }
        out[found] = summarize(index, &entry);
        found += 1;
    }
    found
}

/// Start and IDENTIFY every plain SATA disk on the AHCI controllers,
/// once, at boot.  Reading nothing but IDENTIFY: a disk that is not
/// mounted is not probed for partitions here, and nothing is written
/// to any of them.  Ports beyond the cap are named in the log and
/// left alone rather than silently dropped.
fn inventory_ahci(controllers: &Controllers, frames: &mut Frames, dma: u64) {
    for controller in &controllers.items[..controllers.count] {
        // AHCI enable, without resetting a controller firmware may
        // have left perfectly usable.
        set_reg(
            controller.abar + HBA_GHC,
            reg(controller.abar + HBA_GHC) | (1 << 31),
        );
        let implemented = reg(controller.abar + HBA_PI);
        for port in 0..32 {
            if implemented & (1 << port) == 0 {
                continue;
            }
            // Present and a plain SATA disk?  Ask before spending a
            // frame on command structures for the port.
            let p = controller.abar + 0x100 + port as u64 * 0x80;
            if reg(p + PORT_SSTS) & 0xf != 3 || reg(p + PORT_SIG) != 0x0000_0101 {
                continue;
            }
            if ahci_count() >= MAX_AHCI_DISKS {
                serial::write(b"AHCI: inventory cap reached, later disks left alone\n");
                return;
            }
            let Some(frame) = frames.alloc(1) else {
                serial::write(b"AHCI: out of frames for a port's command structures\n");
                return;
            };
            // One frame per port: command list at +0 (1 KiB, 1 KiB
            // aligned), received FIS at +1024 (256 B), command table
            // at +2048 (128 B aligned).  Never shared, never reused.
            let mut disk = AhciDisk {
                controller: *controller,
                port,
                clb: frame,
                table: frame + 2048,
                dma,
                sectors: 0,
            };
            if !disk.start(frame + 1024) {
                continue;
            }
            let Some((model, model_len)) = disk.identify() else {
                continue;
            };
            let index = ahci_count();
            unsafe {
                (*ptr::addr_of_mut!(AHCI_DISKS))[index] = Some(AhciEntry {
                    disk,
                    model,
                    model_len,
                });
                *ptr::addr_of_mut!(AHCI_COUNT) = index + 1;
            }
            serial::write(b"AHCI ahci");
            serial::num(index as u64);
            serial::write(b" PCI ");
            serial::num(controller.bus as u64);
            serial::write(b":");
            serial::num(controller.device as u64);
            serial::write(b".");
            serial::num(controller.function as u64);
            serial::write(b" port ");
            serial::num(port as u64);
            serial::write(b": ");
            serial::write(&model[..model_len]);
            serial::write(b", sectors=");
            serial::num(disk.sectors);
            serial::write(b"\n");
        }
    }
}

// ---- bring-up ----------------------------------------------------------------

#[derive(Clone, Copy)]
pub struct Info {
    pub found: bool,
    pub writable: bool,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub port: u32,
    /// True when the mounted disk is NVMe (then `namespace` is real
    /// and `port` means nothing); false for AHCI, and the reverse.
    pub nvme: bool,
    pub namespace: u32,
    pub flowdata: bool,
    pub sectors: u64,
    pub model: [u8; 24],
    pub model_len: usize,
    pub partition_start: u64,
    pub partition_sectors: u64,
    pub files: [FileInfo; 12],
    pub file_count: usize,
    pub hello: [u8; 128],
    pub hello_len: usize,
    pub hello_size: u32,
    pub big_size: u32,
    pub big_checksum: u64,
    pub notes_size: u32,
}

static mut MOUNTED: Option<Info> = None;

/// The mounted disk as bring-up found it, for the Terminal's `disks`.
pub fn mounted() -> Option<Info> {
    unsafe { *ptr::addr_of!(MOUNTED) }
}

fn empty_info() -> Info {
    Info {
        found: false,
        writable: false,
        bus: 0,
        device: 0,
        function: 0,
        port: 0,
        nvme: false,
        namespace: 0,
        flowdata: false,
        sectors: 0,
        model: [0; 24],
        model_len: 0,
        partition_start: 0,
        partition_sectors: 0,
        files: [NO_FILE; 12],
        file_count: 0,
        hello: [0; 128],
        hello_len: 0,
        hello_size: 0,
        big_size: 0,
        big_checksum: 0,
        notes_size: 0,
    }
}

/// Mount one candidate disk: CRC-checked GPT, then partitions in
/// order.  NVMe passes `require_flowdata`, so a stranger's NVMe disk
/// can never hijack the desktop from the AHCI disk that really holds
/// FLOWDATA.  AHCI is tried in two passes over the whole inventory
/// (see `init`): FLOWDATA by label first, so another disk's FAT32
/// can no longer win just by being scanned earlier, and only then
/// the original first-FAT32 behaviour, read-only.  The proof reads below
/// (root listing, HELLO.TXT, a subdirectory, BIG.TXT whole) run on
/// whichever transport mounted, through the same code.
fn mount(disk: Disk, mut info: Info, require_flowdata: bool) -> Option<Info> {
    let (partitions, count) = read_gpt(&disk)?;
    for partition in &partitions[..count] {
        let Some(fat) = probe_fat(&disk, *partition) else {
            continue;
        };
        if require_flowdata && !fat.flowdata {
            continue;
        }
        let state = State { disk, fat };
        let mut entries = [Entry {
            info: NO_FILE,
            cluster: 0,
            location: (0, 0),
            short: [b' '; 11],
        }; MAX_LISTED];
        let mut found = 0;
        state.scan(fat.root_cluster, &mut |entry| {
            if found < entries.len() {
                entries[found] = entry;
                found += 1;
            }
            true
        });
        serial::write(b"storage: ");
        serial::write(if info.nvme { b"NVMe " } else { b"AHCI " });
        serial::write(if fat.writable {
            b"GPT+FAT32 FLOWDATA (guarded writing on): partition LBA "
        } else {
            b"GPT+FAT32 read-only: partition LBA "
        });
        serial::num(partition.start);
        serial::write(b", sectors=");
        serial::num(partition.sectors);
        serial::write(b", cluster sectors=");
        serial::num(fat.sectors_per_cluster);
        serial::write(b", root entries=");
        serial::num(found as u64);
        serial::write(b"\n");
        for entry in &entries[..found] {
            serial::write(b"  ");
            serial::write(&entry.info.name[..entry.info.name_len]);
            serial::write(if entry.info.directory { b"/\n" } else { b"  " });
            if !entry.info.directory {
                serial::num(entry.info.size as u64);
                serial::write(b" bytes\n");
            }
        }
        info.found = true;
        info.writable = fat.writable;
        info.flowdata = fat.flowdata;
        info.sectors = disk.sectors();
        info.partition_start = partition.start;
        info.partition_sectors = partition.sectors;
        info.file_count = found.min(info.files.len());
        for (i, entry) in entries[..info.file_count].iter().enumerate() {
            info.files[i] = entry.info;
        }
        if let Some(entry) = state.lookup(b"HELLO.TXT") {
            info.hello_size = entry.info.size;
            info.hello_len = state.read_at(b"HELLO.TXT", 0, &mut info.hello).unwrap_or(0);
            serial::write(b"HELLO.TXT from disk:\n");
            serial::write(&info.hello[..info.hello_len]);
        }
        if let Some(entry) = state.lookup(b"DOCUMENTS/NOTES.TXT") {
            info.notes_size = entry.info.size;
            let mut notes = [0u8; 128];
            let n = state
                .read_at(b"DOCUMENTS/NOTES.TXT", 0, &mut notes)
                .unwrap_or(0);
            serial::write(b"DOCUMENTS/NOTES.TXT from disk:\n");
            serial::write(&notes[..n]);
        }
        if let Some(entry) = state.lookup(b"BIG.TXT") {
            info.big_size = entry.info.size;
            // Whole file, cluster chain and all, summed.
            let mut offset = 0;
            let mut sum = 0u64;
            let mut chunk = [0u8; 512];
            while offset < entry.info.size as usize {
                match state.read_at(b"BIG.TXT", offset, &mut chunk) {
                    Some(0) | None => break,
                    Some(n) => {
                        sum += chunk[..n].iter().map(|&b| b as u64).sum::<u64>();
                        offset += n;
                    }
                }
            }
            if offset == entry.info.size as usize {
                info.big_checksum = sum;
            }
            serial::write(b"BIG.TXT bytes=");
            serial::num(offset as u64);
            serial::write(b" checksum=");
            serial::num(info.big_checksum);
            serial::write(b"\n");
        }
        unsafe {
            *ptr::addr_of_mut!(STATE) = Some(state);
            *ptr::addr_of_mut!(MOUNTED) = Some(info);
        }
        return Some(info);
    }
    None
}

/// Find the read-only NTFS volume, if this machine has one: the
/// mounted disk's other partitions first, then every inventoried
/// AHCI disk.  FLOWDATA mounting already decided by label, so an
/// NTFS partition can never hijack the desktop; it only ever
/// becomes the second, read-only volume.
fn mount_ntfs() {
    if ntfs_volume().is_some() {
        return;
    }
    let mut disks = [None; MAX_AHCI_DISKS + 1];
    let mut count = 0;
    if let Some(state) = unsafe { (*ptr::addr_of!(STATE)).as_ref() } {
        disks[count] = Some(state.disk);
        count += 1;
    }
    for index in 0..ahci_count() {
        if let Some(entry) = ahci_entry(index) {
            disks[count] = Some(Disk::Ahci(entry.disk));
            count += 1;
        }
    }
    for disk in disks[..count].iter().flatten() {
        let Some((partitions, found)) = read_gpt(disk) else {
            continue;
        };
        for partition in &partitions[..found] {
            if ntfs::probe_ntfs(*disk, *partition) {
                return;
            }
        }
    }
}

pub fn init(
    controllers: &Controllers,
    nvme_device: Option<nvme::Device>,
    frames: &mut Frames,
) -> Info {
    let info = empty_info();
    if controllers.count == 0 && nvme_device.is_none() {
        serial::write(b"storage: no NVMe or AHCI controller on PCI\n");
        return info;
    }
    // The 64 KiB data buffer is shared by both transports and by
    // every AHCI port, because disk work is one polling command at
    // a time with interrupts off.  Command structures are not
    // shared: NVMe owns its queues, and each AHCI port gets its own
    // frame in `inventory_ahci`.
    let Some(dma) = frames.alloc(DMA_PAGES) else {
        serial::write(b"storage: out of frames for DMA\n");
        return info;
    };

    // NVMe first, FLOWDATA only (see `mount`); a controller that
    // fails bring-up or holds no FLOWDATA is disabled again before
    // AHCI is tried, so the fallback starts from a clean machine.
    if let Some(device) = nvme_device {
        if let Some(disk) = nvme::init(device, frames, dma, DMA_PAGES) {
            let mut candidate = empty_info();
            candidate.nvme = true;
            candidate.namespace = disk.namespace;
            candidate.bus = device.bus;
            candidate.device = device.device;
            candidate.function = device.function;
            candidate.model = disk.model;
            candidate.model_len = disk.model_len;
            let block = Disk::Nvme {
                sectors: disk.sectors,
                dma,
            };
            if let Some(mounted) = mount(block, candidate, true) {
                // The mount is decided; still inventory AHCI, so
                // `disks` tells the whole truth about this machine.
                // IDENTIFY only, nothing probed and nothing written.
                inventory_ahci(controllers, frames, dma);
                mount_ntfs();
                return mounted;
            }
            serial::write(b"storage: NVMe holds no FLOWDATA GPT/FAT32, trying AHCI\n");
            nvme::shutdown();
        }
    }

    inventory_ahci(controllers, frames, dma);
    // Two passes over the inventory.  First FLOWDATA by label, on
    // any AHCI disk, so a stranger's FAT32 scanned earlier can no
    // longer hijack the desktop (or hide the real data disk from
    // the installer).  Only if no FLOWDATA exists anywhere does the
    // original behaviour run: the first FAT32, read-only.
    for require_flowdata in [true, false] {
        for index in 0..ahci_count() {
            let Some(entry) = ahci_entry(index) else {
                continue;
            };
            let mut candidate = empty_info();
            candidate.bus = entry.disk.controller.bus;
            candidate.device = entry.disk.controller.device;
            candidate.function = entry.disk.controller.function;
            candidate.port = entry.disk.port;
            candidate.model = entry.model;
            candidate.model_len = entry.model_len;
            if let Some(mounted) = mount(Disk::Ahci(entry.disk), candidate, require_flowdata) {
                serial::write(b"storage: mounted ahci");
                serial::num(index as u64);
                serial::write(if require_flowdata {
                    b" (FLOWDATA by label)\n"
                } else {
                    b" (no FLOWDATA anywhere; first FAT32, read-only)\n"
                });
                mount_ntfs();
                return mounted;
            }
        }
    }
    mount_ntfs();
    serial::write(b"storage: no GPT FAT32 disk found on NVMe or AHCI\n");
    info
}
