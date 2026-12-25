//! A first real NVMe driver: one PCI controller, one namespace, one
//! I/O queue pair, polled.
//!
//! AHCI came first in this kernel because it was the smaller first
//! storage driver to prove; this is the modern hardware it was always
//! going to need next.  What is here, written from the NVMe
//! specification and nothing else: PCI discovery (class 01h, subclass
//! 08h, prog-if 02h) with BAR0 sized and bounded before paging maps
//! exactly that MMIO window, CAP/VS validation, a controller
//! disable/enable cycle with bounded waits, admin submission and
//! completion queues, Identify Controller, the active namespace list
//! and Identify Namespace, Set Features for the queue count, one I/O
//! completion and submission queue, and Read / Write / Flush with the
//! completion phase, command id and status checked on every command.
//! Data moves through PRP1, PRP2 or one PRP list page, in chunks no
//! larger than the controller's own MDTS, into kernel frames this
//! kernel allocated.  Interrupts are masked off and the completion
//! queues are polled, which is also why the waits below are bounded
//! spins rather than tick deadlines: disk work in this kernel runs
//! with interrupts off (one DMA buffer, one command at a time), so
//! the PIT tick cannot advance underneath a poll.
//!
//! What is NOT here, plainly: a second controller or namespace (the
//! first usable controller and its first active namespace are the
//! ones tried), logical blocks other than 512 bytes, metadata or
//! protection information, MSI/MSI-X or any interrupt, more than one
//! I/O queue pair or one outstanding command, SGLs, trim/deallocate,
//! datasets, reservations, hot-plug, power management, and shutdown
//! notification.  A controller that misbehaves is disabled and
//! dropped with a serial line, and storage falls back to AHCI.
//! Verified in QEMU only, like everything else here.

use super::{io, ptr, serial, Frames, PAGE};
use core::sync::atomic::{fence, Ordering};

const SECTOR: u64 = 512;
/// Queue depth we ask for, lowered to CAP.MQES when the controller
/// allows less.  One command is ever outstanding, so depth only has
/// to be honest, not large; 32 submission entries fit one page.
const DEPTH: u32 = 32;
/// Completion polls read kernel RAM, so this is a generous but finite
/// spin.  Register waits are MMIO and use the controller's own
/// CAP.TO instead (see `reset_spins`).
const COMMAND_SPINS: u64 = 100_000_000;

// Controller registers (NVMe 1.4, section 3.1).
const CAP: u64 = 0x00;
const VS: u64 = 0x08;
const INTMS: u64 = 0x0c;
const CC: u64 = 0x14;
const CSTS: u64 = 0x1c;
const AQA: u64 = 0x24;
const ASQ: u64 = 0x28;
const ACQ: u64 = 0x30;
const DOORBELLS: u64 = 0x1000;

const CC_EN: u32 = 1 << 0;
const CSTS_RDY: u32 = 1 << 0;
const CSTS_CFS: u32 = 1 << 1;

// Admin opcodes.
const ADMIN_CREATE_SQ: u32 = 0x01;
const ADMIN_CREATE_CQ: u32 = 0x05;
const ADMIN_IDENTIFY: u32 = 0x06;
const ADMIN_SET_FEATURES: u32 = 0x09;
// NVM I/O opcodes.
const IO_FLUSH: u32 = 0x00;
const IO_WRITE: u32 = 0x01;
const IO_READ: u32 = 0x02;

#[derive(Clone, Copy)]
pub struct Device {
    pub mmio: u64,
    pub mmio_bytes: u64,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}

/// What storage needs to mount and to tell the truth on screen.
pub struct DiskInfo {
    pub sectors: u64,
    pub namespace: u32,
    pub model: [u8; 24],
    pub model_len: usize,
}

// ---- PCI --------------------------------------------------------------------
// Fourth PCI driver, fourth small copy of the 0xcf8/0xcfc dance, for
// the same reason usb.rs gave: the copies are twenty lines, and a
// shared module would touch three proven drivers in the round that
// adds a fourth.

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

/// Size BAR0 the way PCI requires, put it back exactly as found, and
/// only then enable memory space and bus mastering.  The interrupt
/// disable bit is set too: this driver polls its completion queues,
/// and an interrupt nobody handles would be worse than none.
fn bar0(bus: u8, device: u8, function: u8) -> Option<(u64, u64)> {
    let low = pci_read(bus, device, function, 0x10);
    if low & 1 != 0 {
        return None;
    }
    let kind = (low >> 1) & 3;
    if kind != 0 && kind != 2 {
        return None;
    }
    let wide = kind == 2;
    let high = if wide {
        pci_read(bus, device, function, 0x14)
    } else {
        0
    };
    let base = ((high as u64) << 32) | (low & !0xf) as u64;
    if base == 0 {
        return None;
    }
    let command = pci_read(bus, device, function, 0x04) & 0xffff;
    pci_write(
        bus,
        device,
        function,
        0x04,
        command & !((1 << 1) | (1 << 2)),
    );
    pci_write(bus, device, function, 0x10, u32::MAX);
    if wide {
        pci_write(bus, device, function, 0x14, u32::MAX);
    }
    let size_low = pci_read(bus, device, function, 0x10);
    let size_high = if wide {
        pci_read(bus, device, function, 0x14)
    } else {
        0
    };
    if wide {
        pci_write(bus, device, function, 0x14, high);
    }
    pci_write(bus, device, function, 0x10, low);
    let mask = if wide {
        ((size_high as u64) << 32) | (size_low & !0xf) as u64
    } else {
        (size_low & !0xf) as u64
    };
    let bytes = if mask == 0 {
        0
    } else if wide {
        (!mask).wrapping_add(1)
    } else {
        (!(mask as u32)).wrapping_add(1) as u64
    };
    // The controller registers end at 0x1000 and the doorbells we use
    // sit just past it (checked against the real stride at init).
    // Anything smaller cannot be an NVMe window; anything far larger
    // is a window this one-queue driver refuses to map wholesale.
    if !(0x2000..=16 * 1024 * 1024).contains(&bytes)
        || !bytes.is_power_of_two()
        || base % bytes != 0
    {
        pci_write(bus, device, function, 0x04, command);
        return None;
    }
    pci_write(
        bus,
        device,
        function,
        0x04,
        command | (1 << 1) | (1 << 2) | (1 << 10),
    );
    Some((base, bytes))
}

/// Scan PCI before paging, so the caller can map exactly the NVMe MMIO
/// window found here and no other.  Registers are not touched yet, and
/// the first usable controller is the only one this driver drives.
pub fn discover() -> Option<Device> {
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
                // Mass storage / non-volatile memory / NVMe, on a
                // plain type-0 header (BAR0 means nothing otherwise).
                if pci_read(bus as u8, device, function, 0x08) >> 8 != 0x01_08_02
                    || (pci_read(bus as u8, device, function, 0x0c) >> 16) as u8 & 0x7f != 0
                {
                    continue;
                }
                let Some((mmio, mmio_bytes)) = bar0(bus as u8, device, function) else {
                    serial::write(b"NVMe with an unusable BAR0, skipped\n");
                    continue;
                };
                serial::write(b"PCI NVMe at ");
                serial::num(bus as u64);
                serial::write(b":");
                serial::num(device as u64);
                serial::write(b".");
                serial::num(function as u64);
                serial::write(b" vendor=");
                serial::num((id & 0xffff) as u64);
                serial::write(b" device=");
                serial::num((id >> 16) as u64);
                serial::write(b" BAR0=");
                serial::num(mmio);
                serial::write(b" bytes=");
                serial::num(mmio_bytes);
                serial::write(b"\n");
                return Some(Device {
                    mmio,
                    mmio_bytes,
                    bus: bus as u8,
                    device,
                    function,
                });
            }
        }
    }
    None
}

// ---- queues -------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Queue {
    id: u32,
    sq: u64,
    cq: u64,
    depth: u32,
    sq_tail: u32,
    cq_head: u32,
    phase: bool,
    next_cid: u16,
    sq_doorbell: u64, // MMIO offset, bounds-checked at init
    cq_doorbell: u64,
    /// A timeout or a completion that is not ours leaves the queue in
    /// a state we cannot reason about; it is never used again.
    broken: bool,
}

struct Controller {
    device: Device,
    admin: Queue,
    io_queue: Queue,
    namespace: u32,
    sectors: u64,
    dma: u64,
    dma_bytes: u64,
    prp_list: u64,
    max_transfer: u64,
    reset_spins: u64,
}

static mut STATE: Option<Controller> = None;

impl Device {
    /// Register access stays inside the discovered BAR0 window, the
    /// same window paging mapped; an offset outside it reads as zero
    /// and writes nowhere rather than faulting the kernel.
    fn reg(&self, offset: u64) -> u32 {
        if offset + 4 > self.mmio_bytes {
            return 0;
        }
        unsafe { ((self.mmio + offset) as *const u32).read_volatile() }
    }

    fn set_reg(&self, offset: u64, value: u32) {
        if offset + 4 > self.mmio_bytes {
            return;
        }
        unsafe { ((self.mmio + offset) as *mut u32).write_volatile(value) }
    }

    fn reg64(&self, offset: u64) -> u64 {
        self.reg(offset) as u64 | (self.reg(offset + 4) as u64) << 32
    }

    fn set_reg64(&self, offset: u64, value: u64) {
        self.set_reg(offset, value as u32);
        self.set_reg(offset + 4, (value >> 32) as u32);
    }

    /// Submit one 64-byte command and poll its completion.  The
    /// phase bit says the entry is new; the command id and queue id
    /// say it is ours; the status field (SC and SCT) must be zero.
    /// One command is outstanding at a time, so the next completion
    /// is always the one being waited for.
    fn submit(&self, queue: &mut Queue, command: &mut [u32; 16]) -> Option<[u32; 4]> {
        if queue.broken {
            return None;
        }
        let cid = queue.next_cid;
        queue.next_cid = queue.next_cid.wrapping_add(1);
        command[0] = (command[0] & 0xffff) | (cid as u32) << 16;
        unsafe {
            let entry = (queue.sq + queue.sq_tail as u64 * 64) as *mut u32;
            for (i, word) in command.iter().enumerate() {
                entry.add(i).write_volatile(*word);
            }
        }
        queue.sq_tail = (queue.sq_tail + 1) % queue.depth;
        // The command must be in memory before the doorbell rings.
        fence(Ordering::SeqCst);
        self.set_reg(queue.sq_doorbell, queue.sq_tail);

        let entry = (queue.cq + queue.cq_head as u64 * 16) as *const u32;
        let mut completion = [0u32; 4];
        let mut arrived = false;
        for _ in 0..COMMAND_SPINS {
            let status = unsafe { entry.add(3).read_volatile() };
            if (status >> 16) & 1 == queue.phase as u32 {
                arrived = true;
                break;
            }
            core::hint::spin_loop();
        }
        if !arrived {
            queue.broken = true;
            serial::write(b"nvme: command timed out, queue dropped\n");
            return None;
        }
        fence(Ordering::SeqCst);
        for (i, word) in completion.iter_mut().enumerate() {
            *word = unsafe { entry.add(i).read_volatile() };
        }
        queue.cq_head += 1;
        if queue.cq_head == queue.depth {
            queue.cq_head = 0;
            queue.phase = !queue.phase;
        }
        self.set_reg(queue.cq_doorbell, queue.cq_head);

        if completion[3] & 0xffff != cid as u32 || completion[2] >> 16 != queue.id {
            queue.broken = true;
            serial::write(b"nvme: completion for another command, queue dropped\n");
            return None;
        }
        let status = (completion[3] >> 17) & 0x7ff; // SC (8 bits) and SCT (3)
        if status != 0 {
            serial::write(b"nvme: command failed, SC=");
            serial::num((status & 0xff) as u64);
            serial::write(b" SCT=");
            serial::num((status >> 8) as u64);
            serial::write(b"\n");
            return None;
        }
        Some(completion)
    }
}

impl Controller {
    /// Point PRP1/PRP2 at a page-aligned kernel buffer.  Up to one
    /// page rides in PRP1 alone, two pages in PRP1+PRP2, and anything
    /// larger puts the rest of the pages in our one PRP list page --
    /// the DMA buffer is 64 KiB, so fifteen entries is the most.
    fn set_prps(&self, command: &mut [u32; 16], address: u64, bytes: u64) -> bool {
        if address % PAGE != 0 || bytes == 0 || bytes > self.dma_bytes.max(PAGE) {
            return false;
        }
        let pages = bytes.div_ceil(PAGE);
        if pages > 512 {
            return false;
        }
        command[6] = address as u32;
        command[7] = (address >> 32) as u32;
        let second = if pages == 2 {
            address + PAGE
        } else if pages > 2 {
            unsafe {
                ptr::write_bytes(self.prp_list as *mut u8, 0, PAGE as usize);
                for i in 1..pages {
                    ((self.prp_list as *mut u64).add(i as usize - 1))
                        .write_volatile(address + i * PAGE);
                }
            }
            self.prp_list
        } else {
            0
        };
        command[8] = second as u32;
        command[9] = (second >> 32) as u32;
        true
    }

    fn identify(&mut self, buffer: u64, namespace: u32, cns: u32) -> bool {
        unsafe { ptr::write_bytes(buffer as *mut u8, 0, PAGE as usize) };
        let mut command = [0u32; 16];
        command[0] = ADMIN_IDENTIFY;
        command[1] = namespace;
        command[10] = cns;
        self.set_prps(&mut command, buffer, PAGE) && self.admin_command(&mut command).is_some()
    }

    fn admin_command(&mut self, command: &mut [u32; 16]) -> Option<[u32; 4]> {
        let mut queue = self.admin;
        let result = self.device.submit(&mut queue, command);
        self.admin = queue;
        result
    }

    fn io_command(&mut self, command: &mut [u32; 16]) -> Option<[u32; 4]> {
        let mut queue = self.io_queue;
        let result = self.device.submit(&mut queue, command);
        self.io_queue = queue;
        result
    }

    /// Read or write whole sectors between the namespace and the DMA
    /// buffer, split at the controller's MDTS.  Full chunks are page
    /// multiples, so every chunk still starts page-aligned.
    fn transfer(&mut self, opcode: u32, lba: u64, count: u64) -> bool {
        if count == 0
            || count * SECTOR > self.dma_bytes
            || lba.checked_add(count).is_none_or(|end| end > self.sectors)
        {
            return false;
        }
        let mut done = 0u64;
        while done < count {
            let chunk = (count - done).min(self.max_transfer / SECTOR);
            let mut command = [0u32; 16];
            command[0] = opcode;
            command[1] = self.namespace;
            if !self.set_prps(&mut command, self.dma + done * SECTOR, chunk * SECTOR) {
                return false;
            }
            command[10] = (lba + done) as u32;
            command[11] = ((lba + done) >> 32) as u32;
            command[12] = (chunk - 1) as u32; // NLB is zero-based
            if self.io_command(&mut command).is_none() {
                return false;
            }
            done += chunk;
        }
        true
    }

    fn wait_ready(&self, ready: bool) -> bool {
        for _ in 0..self.reset_spins {
            let status = self.device.reg(CSTS);
            if status & CSTS_CFS != 0 {
                serial::write(b"nvme: controller fatal status\n");
                return false;
            }
            if (status & CSTS_RDY != 0) == ready {
                return true;
            }
            core::hint::spin_loop();
        }
        serial::write(b"nvme: controller never became ");
        serial::write(if ready { b"ready\n" } else { b"not-ready\n" });
        false
    }

    fn disable(&self) {
        if self.device.reg(CC) & CC_EN != 0 {
            self.device.set_reg(CC, self.device.reg(CC) & !CC_EN);
        }
        let _ = self.wait_ready(false);
    }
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

/// A space-padded ASCII identify field, trimmed and kept printable.
fn text(field: &[u8], out: &mut [u8]) -> usize {
    let mut len = 0;
    for &b in field {
        if (0x20..0x7f).contains(&b) && (b != b' ' || len > 0) && len < out.len() {
            out[len] = b;
            len += 1;
        }
    }
    while len > 0 && out[len - 1] == b' ' {
        len -= 1;
    }
    len
}

/// Bring the controller up and publish it as the one NVMe disk, or
/// disable it again and return None so storage can fall back to AHCI.
/// `dma` is storage's own contiguous, page-aligned DMA buffer, shared
/// because exactly one storage driver ends up mounted.
pub fn init(device: Device, frames: &mut Frames, dma: u64, dma_pages: u64) -> Option<DiskInfo> {
    let (Some(admin_sq), Some(admin_cq), Some(io_sq), Some(io_cq), Some(identify), Some(prp_list)) = (
        frames.alloc(1),
        frames.alloc(1),
        frames.alloc(1),
        frames.alloc(1),
        frames.alloc(1),
        frames.alloc(1),
    ) else {
        serial::write(b"nvme: out of frames for queues\n");
        return None;
    };
    for page in [admin_sq, admin_cq, io_sq, io_cq, identify, prp_list] {
        unsafe { ptr::write_bytes(page as *mut u8, 0, PAGE as usize) };
    }
    let queue = |id: u32, sq: u64, cq: u64| Queue {
        id,
        sq,
        cq,
        depth: DEPTH,
        sq_tail: 0,
        cq_head: 0,
        phase: true,
        next_cid: 1,
        sq_doorbell: 0,
        cq_doorbell: 0,
        broken: false,
    };
    let mut c = Controller {
        device,
        admin: queue(0, admin_sq, admin_cq),
        io_queue: queue(1, io_sq, io_cq),
        namespace: 0,
        sectors: 0,
        dma,
        dma_bytes: dma_pages * PAGE,
        prp_list,
        max_transfer: dma_pages * PAGE,
        reset_spins: 10_000_000,
    };
    match bring_up(&mut c, identify) {
        Some(info) => {
            unsafe { *ptr::addr_of_mut!(STATE) = Some(c) };
            Some(info)
        }
        None => {
            c.disable();
            serial::write(b"nvme: bring-up failed, controller disabled\n");
            None
        }
    }
}

fn bring_up(c: &mut Controller, identify: u64) -> Option<DiskInfo> {
    let cap = c.device.reg64(CAP);
    let version = c.device.reg(VS);
    let mqes = (cap & 0xffff) as u32 + 1;
    let timeout = (cap >> 24) & 0xff; // in 500 ms units
    let stride = 4u64 << ((cap >> 32) & 0xf);
    let mpsmin = (cap >> 48) & 0xf;
    serial::write(b"nvme: CAP=");
    serial::num(cap);
    serial::write(b" version ");
    serial::num((version >> 16) as u64);
    serial::write(b".");
    serial::num(((version >> 8) & 0xff) as u64);
    serial::write(b".");
    serial::num((version & 0xff) as u64);
    serial::write(b" MQES=");
    serial::num(mqes as u64);
    serial::write(b" doorbell stride=");
    serial::num(stride);
    serial::write(b"\n");
    // The NVM command set, 4 KiB host pages, queues at least two
    // deep, and both doorbell pairs inside the mapped window.
    if cap == 0
        || cap == u64::MAX
        || version >> 16 == 0
        || cap & (1 << 37) == 0
        || mpsmin != 0
        || mqes < 2
        || DOORBELLS + 3 * stride + 4 > c.device.mmio_bytes
    {
        serial::write(b"nvme: CAP/VS this driver cannot drive\n");
        return None;
    }
    // MMIO reads are the clock here, and CAP.TO is the controller's
    // own statement of how long a reset may take; the spin is bounded
    // either way and never calibrated into a promise.
    c.reset_spins = timeout.clamp(2, 40) * 1_000_000;
    let depth = DEPTH.min(mqes);
    c.admin.depth = depth;
    c.io_queue.depth = depth;
    c.admin.sq_doorbell = DOORBELLS;
    c.admin.cq_doorbell = DOORBELLS + stride;
    c.io_queue.sq_doorbell = DOORBELLS + 2 * stride;
    c.io_queue.cq_doorbell = DOORBELLS + 3 * stride;

    // Disable whatever the firmware left running, then configure the
    // admin queues and enable with the NVM command set, 4 KiB pages,
    // round-robin arbitration and 64/16-byte queue entries.
    c.disable();
    if c.device.reg(CSTS) & CSTS_RDY != 0 {
        return None;
    }
    c.device.set_reg(INTMS, u32::MAX); // polled: no interrupt is ever unmasked
    c.device.set_reg(AQA, (depth - 1) | (depth - 1) << 16);
    c.device.set_reg64(ASQ, c.admin.sq);
    c.device.set_reg64(ACQ, c.admin.cq);
    c.device.set_reg(CC, CC_EN | 6 << 16 | 4 << 20);
    if !c.wait_ready(true) {
        return None;
    }

    // Identify Controller (CNS 1).
    if !c.identify(identify, 0, 1) {
        serial::write(b"nvme: Identify Controller failed\n");
        return None;
    }
    let b = unsafe { core::slice::from_raw_parts(identify as *const u8, PAGE as usize) };
    let mut model = [0u8; 40];
    let model_len = text(&b[24..64], &mut model);
    let mut serial_number = [0u8; 20];
    let serial_len = text(&b[4..24], &mut serial_number);
    let mdts = b[77] as u32;
    let sqes = b[512];
    let cqes = b[513];
    let namespaces = le32(b, 516);
    // The entry sizes CC already asked for must be ones the
    // controller accepts, and there must be a namespace to find.
    if sqes & 0xf > 6 || sqes >> 4 < 6 || cqes & 0xf > 4 || cqes >> 4 < 4 || namespaces == 0 {
        serial::write(b"nvme: queue entry sizes or namespace count unusable\n");
        return None;
    }
    // MDTS is a power of two times the minimum page (4 KiB here);
    // zero means no controller limit.  Either way one transfer never
    // exceeds the DMA buffer storage handed us.
    c.max_transfer = if mdts == 0 {
        c.dma_bytes
    } else {
        (PAGE << mdts.min(16)).min(c.dma_bytes)
    };
    serial::write(b"nvme: ");
    serial::write(&model[..model_len]);
    serial::write(b" serial ");
    serial::write(&serial_number[..serial_len]);
    serial::write(b", namespaces=");
    serial::num(namespaces as u64);
    serial::write(b" MDTS=");
    serial::num(mdts as u64);
    serial::write(b" max transfer=");
    serial::num(c.max_transfer);
    serial::write(b" bytes\n");

    // The first active namespace (CNS 2), not an assumed NSID 1.
    if !c.identify(identify, 0, 2) {
        serial::write(b"nvme: active namespace list failed\n");
        return None;
    }
    let b = unsafe { core::slice::from_raw_parts(identify as *const u8, PAGE as usize) };
    let namespace = (0..1024).map(|i| le32(b, i * 4)).find(|&id| id != 0)?;
    c.namespace = namespace;

    // Identify Namespace (CNS 0).  512-byte blocks with no metadata
    // and no protection information are the whole of what the GPT and
    // FAT32 code above this driver speaks, so anything else is
    // refused by name rather than misread.
    if !c.identify(identify, namespace, 0) {
        serial::write(b"nvme: Identify Namespace failed\n");
        return None;
    }
    let b = unsafe { core::slice::from_raw_parts(identify as *const u8, PAGE as usize) };
    let sectors = le64(b, 0);
    let formats = b[25] as usize + 1;
    let format = (b[26] & 0xf) as usize | ((b[26] >> 5) as usize & 3) << 4;
    if sectors == 0 || format >= formats || format >= 64 {
        serial::write(b"nvme: namespace has no usable LBA format\n");
        return None;
    }
    let metadata = le16(b, 128 + format * 4);
    let block_shift = b[128 + format * 4 + 2];
    if block_shift != 9 || metadata != 0 || b[29] & 7 != 0 {
        serial::write(b"nvme: namespace is not plain 512-byte blocks (LBADS=");
        serial::num(block_shift as u64);
        serial::write(b" metadata=");
        serial::num(metadata as u64);
        serial::write(b"), refusing it\n");
        return None;
    }
    c.sectors = sectors;
    serial::write(b"nvme: namespace ");
    serial::num(namespace as u64);
    serial::write(b", sectors=");
    serial::num(sectors);
    serial::write(b", 512-byte blocks, no metadata\n");

    // One I/O queue pair, asked for properly: Set Features (number of
    // queues, zero-based), then the completion queue before the
    // submission queue that names it.  Both contiguous, interrupts
    // disabled in the completion queue itself as well as masked.
    let mut command = [0u32; 16];
    command[0] = ADMIN_SET_FEATURES;
    command[10] = 0x07;
    command[11] = 0; // one submission and one completion queue
    if c.admin_command(&mut command).is_none() {
        serial::write(b"nvme: Set Features (number of queues) failed\n");
        return None;
    }
    let mut command = [0u32; 16];
    command[0] = ADMIN_CREATE_CQ;
    command[6] = c.io_queue.cq as u32;
    command[7] = (c.io_queue.cq >> 32) as u32;
    command[10] = c.io_queue.id | (depth - 1) << 16;
    command[11] = 1; // physically contiguous, interrupts off
    if c.admin_command(&mut command).is_none() {
        serial::write(b"nvme: Create I/O Completion Queue failed\n");
        return None;
    }
    let mut command = [0u32; 16];
    command[0] = ADMIN_CREATE_SQ;
    command[6] = c.io_queue.sq as u32;
    command[7] = (c.io_queue.sq >> 32) as u32;
    command[10] = c.io_queue.id | (depth - 1) << 16;
    command[11] = 1 | c.io_queue.id << 16; // contiguous, its own CQ
    if c.admin_command(&mut command).is_none() {
        serial::write(b"nvme: Create I/O Submission Queue failed\n");
        return None;
    }
    serial::write(b"nvme: admin and one I/O queue pair up, depth=");
    serial::num(depth as u64);
    serial::write(b", polling\n");

    let mut short = [0u8; 24];
    let short_len = model_len.min(short.len());
    short[..short_len].copy_from_slice(&model[..short_len]);
    Some(DiskInfo {
        sectors,
        namespace,
        model: short,
        model_len: short_len,
    })
}

// ---- the mounted disk -----------------------------------------------------------
// Storage holds the only other reference and calls these with
// interrupts off, one command at a time, exactly as it calls AHCI.

pub fn read_sectors(lba: u64, count: u64) -> bool {
    unsafe { (*ptr::addr_of_mut!(STATE)).as_mut() }.is_some_and(|c| c.transfer(IO_READ, lba, count))
}

/// `data` may be shorter than the sectors: the rest is zeroed, so a
/// file's last cluster never leaks whatever the DMA buffer held.
/// The only caller is the guarded FAT writer, which has already
/// checked the range against the mounted FLOWDATA partition.
pub fn write_sectors(lba: u64, count: u64, data: &[u8]) -> bool {
    let Some(c) = (unsafe { (*ptr::addr_of_mut!(STATE)).as_mut() }) else {
        return false;
    };
    if count == 0 || count * SECTOR > c.dma_bytes || data.len() as u64 > count * SECTOR {
        return false;
    }
    unsafe {
        ptr::write_bytes(c.dma as *mut u8, 0, (count * SECTOR) as usize);
        ptr::copy_nonoverlapping(data.as_ptr(), c.dma as *mut u8, data.len());
    }
    c.transfer(IO_WRITE, lba, count)
}

/// Flush: a save is only reported once the controller says the data
/// left its volatile cache.
pub fn flush() -> bool {
    let Some(c) = (unsafe { (*ptr::addr_of_mut!(STATE)).as_mut() }) else {
        return false;
    };
    let mut command = [0u32; 16];
    command[0] = IO_FLUSH;
    command[1] = c.namespace;
    c.io_command(&mut command).is_some()
}

/// Storage found no FLOWDATA here and is falling back to AHCI; leave
/// the controller disabled rather than running a queue nobody owns.
pub fn shutdown() {
    if let Some(c) = unsafe { (*ptr::addr_of_mut!(STATE)).take() } {
        c.disable();
        serial::write(b"nvme: no FLOWDATA mounted, controller disabled\n");
    }
}
