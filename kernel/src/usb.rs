//! A first real USB stack: xHCI with boot-protocol HID keyboards and
//! mice, polled from the timer interrupt.
//!
//! xHCI was chosen over UHCI/EHCI on purpose, despite being the bigger
//! driver.  UHCI exists in QEMU and in PCs old enough to vote; modern
//! hardware -- the hardware Flow OS would actually meet -- speaks xHCI
//! for everything, including the USB 2 ports a keyboard sits on.  One
//! honest xHCI driver is worth more than a simpler driver for a
//! controller that is disappearing.
//!
//! What is here: PCI discovery (class 0x0c0330) with BAR0 sized and
//! bounded before paging maps exactly that MMIO window, the BIOS
//! legacy handoff where the extended capability exists, controller
//! reset, DCBAA with scratchpads, command and event rings, root-hub
//! port reset, slot allocation, Address Device, control transfers,
//! device/configuration descriptor parsing with every length checked,
//! Set Configuration, HID boot protocol, Configure Endpoint, and
//! interrupt-IN reports feeding the same key/mouse queues the PS/2
//! handlers feed.  Up to four HID devices, keyboards and mice in any
//! mix.  Every wait is bounded, every DMA structure is a frame this
//! kernel allocated, and a controller or device that misbehaves is
//! dropped with a serial line rather than taking the desktop with it.
//!
//! A read-only boot-time Mass Storage Bulk-Only Transport (USB 2.0
//! full/high-speed, transparent SCSI, LUN 0) probe also reads INQUIRY,
//! READ CAPACITY(10) and one real 512-byte LBA 0. The first verified
//! disk stays open for explicit, bounded Terminal FAT root listing
//! and short-file preview. It never enters the normal disk writer.
//! Runtime reads and timer HID polling share one guarded event-ring
//! consumer on Flow's single running CPU; HID completions are handled
//! while waiting for a bulk transfer, without masking the PIT ticks.
//!
//! What is NOT here, plainly: hot-plug after boot (ports are scanned
//! once), hubs, USB mount/File-manager integration, UAS, superspeed storage, report-protocol
//! HID parsing, isochronous endpoints, MSI/MSI-X interrupts
//! (the event ring is polled in the 100 Hz timer interrupt, because
//! a software-glass frame can take the desktop task far longer than
//! a keystroke should wait), suspend,
//! and a second xHCI controller.  PS/2 remains the fallback and works
//! exactly as before, with or without USB present.

use super::{
    io, ptr, push_key_event, push_mouse_event, serial, win_shortcut, Frames, KEY_ALT_DOWN,
    KEY_ALT_F4, KEY_ALT_SHIFT_TAB, KEY_ALT_TAB, KEY_CTRL_SHIFT_ESC, KEY_PRINT_SCREEN,
    KEY_SHIFT_DELETE, KEY_SHIFT_DOWN, KEY_SHIFT_END, KEY_SHIFT_HOME, KEY_SHIFT_TAB,
    KEY_CTRL_DOWN, KEY_CTRL_END, KEY_CTRL_HOME, KEY_CTRL_SPACE, KEY_CTRL_UP,
    KEY_SHIFT_LEFT, KEY_SHIFT_PAGE_DOWN, KEY_SHIFT_PAGE_UP, KEY_SHIFT_RIGHT,
    KEY_SHIFT_UP, KEY_WIN, KEY_WIN_DOWN, KEY_WIN_LEFT, KEY_WIN_RIGHT,
    KEY_WIN_CTRL_F4, KEY_WIN_CTRL_LEFT, KEY_WIN_CTRL_RIGHT,
    KEY_WIN_SHIFT_DOWN, KEY_WIN_SHIFT_UP, KEY_WIN_TAB, KEY_WIN_UP, MOD_CTRL,
    MOD_SHIFT, PAGE, TICKS,
    USB_MODIFIERS,
};
use core::sync::atomic::{fence, AtomicBool, AtomicU64, AtomicUsize, Ordering};
#[path = "usb_mass.rs"]
mod mass;
#[path = "usb_fat.rs"]
pub mod fat;

const MAX_DEVICES: usize = 4;
const RING_TRBS: usize = 64; // one page holds 256; 64 is plenty here
const EVENT_TRBS: usize = 64;

// TRB types (xHCI 1.2, table 6-91).
const TRB_NORMAL: u32 = 1;
const TRB_SETUP: u32 = 2;
const TRB_DATA: u32 = 3;
const TRB_STATUS: u32 = 4;
const TRB_LINK: u32 = 6;
const TRB_ENABLE_SLOT: u32 = 9;
const TRB_DISABLE_SLOT: u32 = 10;
const TRB_ADDRESS_DEVICE: u32 = 11;
const TRB_CONFIGURE_ENDPOINT: u32 = 12;
const TRB_RESET_ENDPOINT: u32 = 14;
const TRB_SET_DEQUEUE: u32 = 16;
const EVT_TRANSFER: u32 = 32;
const EVT_COMMAND: u32 = 33;

const CODE_SUCCESS: u32 = 1;
const CODE_SHORT_PACKET: u32 = 13;

static PRESENT: AtomicBool = AtomicBool::new(false);
static KEYBOARDS: AtomicUsize = AtomicUsize::new(0);
static MICE: AtomicUsize = AtomicUsize::new(0);
/// Boot detection/read probe counts, not available mounted drives.
static STORAGE_DETECTED: AtomicUsize = AtomicUsize::new(0);
static STORAGE_READABLE: AtomicUsize = AtomicUsize::new(0);
static STORAGE_AVAILABLE: AtomicBool = AtomicBool::new(false);
/// The UI can hold this while interrupts remain on. The timer's
/// poll acquires the same guard, so the event consumer and controller
/// state are never aliased. Only one CPU is running in this kernel.
static USB_BUSY: AtomicBool = AtomicBool::new(false);
struct Busy;
impl Busy {
    fn try_acquire() -> Option<Self> {
        USB_BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok().map(|_| Self)
    }
}
impl Drop for Busy {
    fn drop(&mut self) {
        USB_BUSY.store(false, Ordering::Release);
    }
}
static KEY_REPORTS: AtomicU64 = AtomicU64::new(0);
static MOUSE_REPORTS: AtomicU64 = AtomicU64::new(0);
static KEYS: AtomicU64 = AtomicU64::new(0);
/// Controller ports and PCI address as found, for Settings.
static PORTS: AtomicUsize = AtomicUsize::new(0);
static PCI: AtomicU64 = AtomicU64::new(0); // bus<<16 | device<<8 | function
/// Set only once enumeration is finished and the state is published,
/// so the timer can never steal a command or control event from the
/// synchronous boot path, and the ring has exactly one consumer.
static LIVE: AtomicBool = AtomicBool::new(false);

pub struct Status {
    pub present: bool,
    pub keyboards: usize,
    pub mice: usize,
    pub storage_detected: usize,
    pub storage_readable: usize,
    pub storage_available: bool,
    pub key_reports: u64,
    pub mouse_reports: u64,
    pub ports: usize,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}

pub fn status() -> Status {
    Status {
        present: PRESENT.load(Ordering::SeqCst),
        keyboards: KEYBOARDS.load(Ordering::SeqCst),
        mice: MICE.load(Ordering::SeqCst),
        storage_detected: STORAGE_DETECTED.load(Ordering::SeqCst),
        storage_readable: STORAGE_READABLE.load(Ordering::SeqCst),
        storage_available: STORAGE_AVAILABLE.load(Ordering::SeqCst),
        key_reports: KEY_REPORTS.load(Ordering::SeqCst),
        mouse_reports: MOUSE_REPORTS.load(Ordering::SeqCst),
        ports: PORTS.load(Ordering::SeqCst),
        bus: (PCI.load(Ordering::SeqCst) >> 16) as u8,
        device: (PCI.load(Ordering::SeqCst) >> 8) as u8,
        function: PCI.load(Ordering::SeqCst) as u8,
    }
}

// ---- PCI --------------------------------------------------------------------
//
// Third PCI driver, third small copy of the 0xcf8/0xcfc dance; net.rs
// said this was the moment to merge them, and it was right in spirit,
// but the copies are twenty lines and a shared module would touch two
// proven drivers in the same round that adds a third.  Next round.

#[derive(Clone, Copy)]
#[allow(dead_code)] // PCI identity is logged at discovery and kept for diagnosis
pub struct Device {
    pub mmio: u64,
    pub mmio_bytes: u64,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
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

/// Size BAR0 the way PCI requires, put it back exactly as found, and
/// only then enable memory space and bus mastering.  The interrupt
/// disable bit is set too: this driver polls the event ring, and an
/// interrupt nobody handles would be worse than none.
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
    // Capability, operational, runtime and doorbell registers for any
    // real xHCI fit comfortably in this; QEMU's window is 16 KiB.
    if !(0x1000..=16 * 1024 * 1024).contains(&bytes)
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

/// Scan PCI before paging, so the caller can map exactly the xHCI MMIO
/// window found here and no other.  Registers are not touched yet.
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
                // Serial bus / USB / xHCI.
                if pci_read(bus as u8, device, function, 0x08) >> 8 != 0x0c_03_30 {
                    continue;
                }
                let Some((mmio, mmio_bytes)) = bar0(bus as u8, device, function) else {
                    serial::write(b"USB xHCI with an unusable BAR0, skipped\n");
                    continue;
                };
                serial::write(b"PCI xHCI at ");
                serial::num(bus as u64);
                serial::write(b":");
                serial::num(device as u64);
                serial::write(b".");
                serial::num(function as u64);
                serial::write(b" MMIO=");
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

// ---- rings ------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Ring {
    base: u64,
    index: usize,
    cycle: bool,
}

impl Ring {
    fn new(base: u64) -> Self {
        unsafe { ptr::write_bytes(base as *mut u8, 0, PAGE as usize) };
        // Link TRB in the last slot, toggle-cycle, not yet valid: its
        // cycle bit is written when the producer reaches it.
        let link = base + (RING_TRBS as u64 - 1) * 16;
        unsafe {
            (link as *mut u32).write_volatile(base as u32);
            ((link + 4) as *mut u32).write_volatile((base >> 32) as u32);
            ((link + 12) as *mut u32).write_volatile((TRB_LINK << 10) | (1 << 1));
        }
        Ring {
            base,
            index: 0,
            cycle: true,
        }
    }

    /// Write one TRB (control word without its cycle bit) and return
    /// its address.  The cycle bit lands last, after a fence, so the
    /// controller can never see a valid TRB with stale fields.
    fn push(&mut self, trb: [u32; 4]) -> u64 {
        if self.index == RING_TRBS - 1 {
            let link = self.base + (RING_TRBS as u64 - 1) * 16;
            unsafe {
                ((link + 12) as *mut u32)
                    .write_volatile((TRB_LINK << 10) | (1 << 1) | self.cycle as u32)
            };
            self.cycle = !self.cycle;
            self.index = 0;
        }
        let at = self.base + self.index as u64 * 16;
        self.index += 1;
        unsafe {
            (at as *mut u32).write_volatile(trb[0]);
            ((at + 4) as *mut u32).write_volatile(trb[1]);
            ((at + 8) as *mut u32).write_volatile(trb[2]);
            fence(Ordering::SeqCst);
            ((at + 12) as *mut u32).write_volatile(trb[3] | self.cycle as u32);
        }
        at
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Keyboard,
    Mouse,
}

#[derive(Clone, Copy)]
struct Hid {
    slot: u8,
    kind: Kind,
    dci: u8,
    ring: Ring,
    report: u64,
    report_len: usize,
    previous: [u8; 6],
    /// The last report's modifier byte, and whether a key was
    /// pressed under the Windows key: a tap fires on release only
    /// when nothing was, exactly as on PS/2.
    modifiers: u8,
    win_used: bool,
    caps: bool,
    pending: bool,
    /// QEMU's usb-mouse (0627:0001) reports left/middle/right in
    /// bits 0/1/2, measured here; boot mice otherwise use
    /// left/right/middle, so only that device is remapped.
    qemu_mouse: bool,
}

struct Xhci {
    base: u64,
    bytes: u64,
    op: u64,
    runtime: u64,
    doorbell: u64,
    context: u64, // 32 or 64 bytes per context
    ac64: bool,
    dcbaa: u64,
    command: Ring,
    event: u64,
    event_index: usize,
    event_cycle: bool,
    buffer: u64, // one page for control-transfer data
    devices: [Option<Hid>; MAX_DEVICES],
    storage: Option<UsbStorage>,
}

static mut STATE: Option<Xhci> = None;

fn sleep_ms(ms: u64) {
    // Interrupts are on when this driver runs; the 100 Hz tick is the
    // clock, and other tasks get the CPU while we wait.
    let end = TICKS.load(Ordering::SeqCst) + ms.div_ceil(10).max(1);
    while TICKS.load(Ordering::SeqCst) < end {
        core::hint::spin_loop();
    }
}

impl Xhci {
    fn reg(&self, at: u64) -> u32 {
        if at + 4 > self.base + self.bytes || at < self.base {
            return 0;
        }
        unsafe { (at as *const u32).read_volatile() }
    }
    fn set(&self, at: u64, value: u32) {
        if at + 4 > self.base + self.bytes || at < self.base {
            return;
        }
        unsafe { (at as *mut u32).write_volatile(value) }
    }
    fn set64(&self, at: u64, value: u64) {
        self.set(at, value as u32);
        self.set(at + 4, (value >> 32) as u32);
    }
    fn ring_doorbell(&self, slot: u8, target: u32) {
        fence(Ordering::SeqCst);
        self.set(self.doorbell + slot as u64 * 4, target);
    }

    fn dma_ok(&self, addr: u64) -> bool {
        addr != 0 && (self.ac64 || addr < 0x1_0000_0000)
    }

    /// The next event, if the ring has one.  ERDP is published (with
    /// the event-handler-busy bit) for every event taken.
    fn next_event(&mut self) -> Option<[u32; 4]> {
        let at = self.event + self.event_index as u64 * 16;
        let control = unsafe { ((at + 12) as *const u32).read_volatile() };
        if control & 1 != self.event_cycle as u32 {
            return None;
        }
        fence(Ordering::SeqCst);
        let event = unsafe {
            [
                (at as *const u32).read_volatile(),
                ((at + 4) as *const u32).read_volatile(),
                ((at + 8) as *const u32).read_volatile(),
                control,
            ]
        };
        self.event_index += 1;
        if self.event_index == EVENT_TRBS {
            self.event_index = 0;
            self.event_cycle = !self.event_cycle;
        }
        let erdp = self.event + self.event_index as u64 * 16;
        self.set64(self.runtime + 0x20 + 0x18, erdp | (1 << 3));
        Some(event)
    }

    /// Wait for one event of a kind, dropping port-status noise.
    /// Only used during boot, before any interrupt endpoint is armed,
    /// so nothing else can be in the ring that matters.
    fn wait_event(&mut self, kind: u32, timeout_ms: u64) -> Option<[u32; 4]> {
        let end = TICKS.load(Ordering::SeqCst) + timeout_ms.div_ceil(10).max(1);
        loop {
            if let Some(event) = self.next_event() {
                if (event[3] >> 10) & 0x3f == kind {
                    return Some(event);
                }
                continue;
            }
            if TICKS.load(Ordering::SeqCst) >= end {
                return None;
            }
            core::hint::spin_loop();
        }
    }

    fn command(&mut self, trb: [u32; 4]) -> Option<[u32; 4]> {
        self.command.push(trb);
        self.ring_doorbell(0, 0);
        let event = self.wait_event(EVT_COMMAND, 2000)?;
        if event[2] >> 24 != CODE_SUCCESS {
            serial::write(b"USB command failed, code=");
            serial::num((event[2] >> 24) as u64);
            serial::write(b" type=");
            serial::num(((trb[3] >> 10) & 0x3f) as u64);
            serial::write(b"\n");
            return None;
        }
        Some(event)
    }

    /// Reset a halted endpoint and point the controller back at our
    /// producer position, so one stalled request does not wedge the
    /// ring for the rest of enumeration.
    fn recover(&mut self, slot: u8, dci: u8, ring: &Ring) {
        let _ = self.command([
            0,
            0,
            0,
            (TRB_RESET_ENDPOINT << 10) | ((dci as u32) << 16) | ((slot as u32) << 24),
        ]);
        let at = ring.base + ring.index as u64 * 16;
        let _ = self.command([
            (at as u32) | ring.cycle as u32,
            (at >> 32) as u32,
            0,
            (TRB_SET_DEQUEUE << 10) | ((dci as u32) << 16) | ((slot as u32) << 24),
        ]);
    }

    /// One control transfer on EP0.  Data (IN only here) lands in the
    /// shared buffer page; the caller copies out what it validated.
    fn control(
        &mut self,
        slot: u8,
        ring: &mut Ring,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        length: u16,
    ) -> bool {
        if length as u64 > PAGE {
            return false;
        }
        unsafe { ptr::write_bytes(self.buffer as *mut u8, 0, PAGE as usize) };
        let data_in = request_type & 0x80 != 0;
        let trt: u32 = if length == 0 {
            0
        } else if data_in {
            3
        } else {
            2
        };
        ring.push([
            request_type as u32 | ((request as u32) << 8) | ((value as u32) << 16),
            index as u32 | ((length as u32) << 16),
            8,                                          // setup packet length
            (TRB_SETUP << 10) | (1 << 6) | (trt << 16), // IDT
        ]);
        if length > 0 {
            ring.push([
                self.buffer as u32,
                (self.buffer >> 32) as u32,
                length as u32,
                (TRB_DATA << 10) | if data_in { 1 << 16 } else { 0 },
            ]);
        }
        // Status runs opposite the data stage, IN when there is none.
        let status_in = length == 0 || !data_in;
        ring.push([
            0,
            0,
            0,
            (TRB_STATUS << 10) | (1 << 5) | if status_in { 1 << 16 } else { 0 },
        ]);
        self.ring_doorbell(slot, 1);
        match self.wait_event(EVT_TRANSFER, 2000) {
            Some(event) if matches!(event[2] >> 24, CODE_SUCCESS | CODE_SHORT_PACKET) => true,
            Some(event) => {
                serial::write(b"USB control transfer failed, code=");
                serial::num((event[2] >> 24) as u64);
                serial::write(b" request=");
                serial::num(request as u64);
                serial::write(b"\n");
                let ring = *ring;
                self.recover(slot, 1, &ring);
                false
            }
            None => {
                serial::write(b"USB control transfer timed out\n");
                false
            }
        }
    }

    /// One bounded bulk TD. During runtime the synchronous consumer
    /// also handles unrelated HID transfer events. The DMA page belongs
    /// to this slot and is never freed or reused after a timeout.
    /// Match bulk events exactly by TRB address, slot, and endpoint.
    fn bulk(&mut self, slot: u8, dci: u8, ring: &mut Ring, page: u64, len: usize, input: bool, deadline: u64) -> Option<usize> {
        if !self.dma_ok(page) || len == 0 || len > PAGE as usize || TICKS.load(Ordering::SeqCst) >= deadline {
            return None;
        }
        let trb = ring.push([
            page as u32,
            (page >> 32) as u32,
            len as u32,
            (TRB_NORMAL << 10) | (1 << 5) | if input { 1 << 2 } else { 0 },
        ]);
        self.ring_doorbell(slot, dci as u32);
        let end = (TICKS.load(Ordering::SeqCst) + 300).min(deadline);
        while TICKS.load(Ordering::SeqCst) < end {
            let Some(e) = self.next_event() else {
                core::hint::spin_loop();
                continue;
            };
            if (e[3] >> 10) & 0x3f != EVT_TRANSFER {
                continue;
            }
            if (e[3] >> 24) as u8 != slot {
                // HID reports on OTHER slots keep arriving while the
                // timer is unable to consume the ring. Handle the exact
                // same path as normal polling, then continue waiting.
                handle_hid_event(self, e);
                continue;
            }
            if ((e[3] >> 16) & 0x1f) as u8 != dci
                || (u64::from(e[0]) | (u64::from(e[1]) << 32)) != trb
            {
                serial::write(b"USB BOT unmatched transfer event\n");
                return None;
            }
            let code = e[2] >> 24;
            let remaining = (e[2] & 0x00ff_ffff) as usize;
            if remaining > len || !(code == CODE_SUCCESS || (input && code == CODE_SHORT_PACKET)) {
                serial::write(b"USB BOT bulk transfer failed, code=");
                serial::num(code as u64);
                serial::write(b"\n");
                return None;
            }
            return Some(len - remaining);
        }
        serial::write(b"USB BOT transfer timed out\n");
        None
    }

    /// A CBW OUT, the command's data IN, and the CSW IN. No write
    /// CDB exists in mass::ReadCommand. Any inconsistent result fails
    /// closed; no reset recovery or retries after transport errors.
    fn bot_read(
        &mut self, bot: &mut BotProbe, cmd: mass::ReadCommand, data: &mut [u8], deadline: u64,
    ) -> Result<(), mass::StatusError> {
        let len = cmd.data_len();
        if data.len() != len {
            return Err(mass::StatusError::Invalid);
        }
        let tag = bot.tag;
        bot.tag = bot.tag.wrapping_add(1);
        let cbw = cmd.cbw(tag);
        unsafe {
            ptr::copy_nonoverlapping(cbw.as_ptr(), bot.page as *mut u8, cbw.len())
        };
        if self.bulk(bot.slot, bot.out_dci, &mut bot.out_ring, bot.page, cbw.len(), false, deadline) != Some(cbw.len()) {
            return Err(mass::StatusError::Invalid);
        }
        unsafe { ptr::write_bytes(bot.page as *mut u8, 0, len); }
        let actual = self.bulk(bot.slot, bot.in_dci, &mut bot.in_ring, bot.page, len, true, deadline)
            .ok_or(mass::StatusError::Invalid)?;
        unsafe {
            ptr::copy_nonoverlapping(bot.page as *const u8, data.as_mut_ptr(), actual);
            ptr::write_bytes(bot.page as *mut u8, 0, mass::CSW_LEN);
        }
        let csw_len = self.bulk(bot.slot, bot.in_dci, &mut bot.in_ring, bot.page, mass::CSW_LEN, true, deadline)
            .ok_or(mass::StatusError::Invalid)?;
        let mut csw = [0; mass::CSW_LEN];
        unsafe { ptr::copy_nonoverlapping(bot.page as *const u8, csw.as_mut_ptr(), csw_len) };
        mass::check_csw(&csw[..csw_len], tag, len, actual)
    }

    fn buffer_bytes(&self, n: usize) -> [u8; 512] {
        let mut out = [0u8; 512];
        let n = n.min(out.len());
        unsafe { ptr::copy_nonoverlapping(self.buffer as *const u8, out.as_mut_ptr(), n) };
        out
    }
}

struct BotProbe {
    slot: u8,
    in_dci: u8,
    out_dci: u8,
    in_ring: Ring,
    out_ring: Ring,
    page: u64,
    tag: u32,
}

struct UsbStorage {
    bot: BotProbe,
    sectors: u64,
    portsc: u64,
}

/// Configure a matching USB 2.0 device and prove the transport.
/// Keep the verified slot only on success; no data is printed.
fn probe_storage(
    x: &mut Xhci, frames: &mut Frames, slot: u8, ctrl_ring: &mut Ring,
    input_ctx: u64, device_ctx: u64, config_value: u8,
    ep: u64, page: u64, interface: mass::BotInterface,
) -> Option<(BotProbe, u64)> {
    let out_ep = frames.alloc(1)?;
    if !x.dma_ok(out_ep) {
        return None;
    }
    if !x.control(slot, ctrl_ring, 0x00, 9, config_value as u16, 0, 0) {
        return None;
    }
    let in_dci = interface.input.number * 2 + 1;
    let out_dci = interface.output.number * 2;
    let in_ring = Ring::new(ep);
    let out_ring = Ring::new(out_ep);
    unsafe { ptr::write_bytes(input_ctx as *mut u8, 0, PAGE as usize) };
    let ctx = x.context;
    put(input_ctx + 4, 1 | (1 << in_dci) | (1 << out_dci));
    let slot_ctx = input_ctx + ctx;
    for i in 0..8 {
        put(slot_ctx + i * 4, word(device_ctx + i * 4));
    }
    let entries = u32::from(in_dci.max(out_dci));
    put(slot_ctx, (word(slot_ctx) & !(0x1f << 27)) | (entries << 27));
    // EP Type 6 = Bulk IN, 2 = Bulk OUT. Interval/max ESIT are zero;
    // one USB 2.0 packet per burst. Contexts fit the allocated page.
    for (dci, ring, packet, ty) in [
        (in_dci, ep, interface.input.packet, 6u32),
        (out_dci, out_ep, interface.output.packet, 2u32),
    ] {
        let ep_ctx = input_ctx + (1 + u64::from(dci)) * ctx;
        put(ep_ctx + 4, (3 << 1) | (ty << 3) | (u32::from(packet) << 16));
        put(ep_ctx + 8, ring as u32 | 1);
        put(ep_ctx + 12, (ring >> 32) as u32);
        put(ep_ctx + 16, u32::from(packet));
    }
    x.command([
        input_ctx as u32,
        (input_ctx >> 32) as u32,
        0,
        (TRB_CONFIGURE_ENDPOINT << 10) | ((slot as u32) << 24),
    ])?;
    let mut bot = BotProbe {
        slot, in_dci, out_dci, in_ring, out_ring, page, tag: 1,
    };
    let deadline = TICKS.load(Ordering::SeqCst) + 1200;
    let mut inquiry = [0; 36];
    x.bot_read(&mut bot, mass::ReadCommand::Inquiry, &mut inquiry, deadline).ok()?;
    if !mass::direct_access(&inquiry) {
        serial::write(b"USB BOT LUN 0 is not a connected direct-access block device\n");
        return None;
    }
    let mut capacity = [0; 8];
    match x.bot_read(&mut bot, mass::ReadCommand::ReadCapacity10, &mut capacity, deadline) {
        Ok(()) => {}
        Err(mass::StatusError::CommandFailed) => {
            // Consume a bounded sense response for unit attention,
            // then retry capacity once. No retry on transport faults.
            let mut sense = [0; 18];
            x.bot_read(&mut bot, mass::ReadCommand::RequestSense, &mut sense, deadline).ok()?;
            x.bot_read(&mut bot, mass::ReadCommand::ReadCapacity10, &mut capacity, deadline).ok()?;
        }
        _ => return None,
    }
    let Some(sectors) = mass::sectors_512(&capacity) else {
        serial::write(b"USB BOT capacity unsupported (needs 512-byte sectors and RC10)\n");
        return None;
    };
    let mut sector = [0; 512];
    x.bot_read(&mut bot, mass::ReadCommand::ReadSector(0), &mut sector, deadline).ok()?;
    Some((bot, sectors))
}

fn word(at: u64) -> u32 {
    unsafe { (at as *const u32).read_volatile() }
}
fn put(at: u64, value: u32) {
    unsafe { (at as *mut u32).write_volatile(value) }
}

/// Enumerate one connected root-hub port.  Returns the armed HID
/// device (interrupt transfer not yet queued) or nothing, with the
/// reason on serial.  Descriptors are untrusted input: every length
/// is checked against the bytes actually requested before use.
fn enumerate(x: &mut Xhci, frames: &mut Frames, port: usize) -> Option<Hid> {
    let portsc = x.op + 0x400 + port as u64 * 16;
    let status = x.reg(portsc);
    if status & 1 == 0 {
        return None; // nothing connected
    }
    // Port reset.  Only power and the reset bit are written: writing
    // PED back would disable the port, and change bits are W1C.
    x.set(portsc, (status & (1 << 9)) | (1 << 4));
    let end = TICKS.load(Ordering::SeqCst) + 100;
    while x.reg(portsc) & (1 << 21) == 0 {
        if TICKS.load(Ordering::SeqCst) >= end {
            serial::write(b"USB port reset timed out\n");
            return None;
        }
        core::hint::spin_loop();
    }
    let status = x.reg(portsc);
    x.set(portsc, (status & (1 << 9)) | (status & 0x00fe_0000)); // clear changes
    if status & 0b11 != 0b11 {
        serial::write(b"USB port not enabled after reset\n");
        return None;
    }
    let speed = (status >> 10) & 0xf;
    sleep_ms(20); // device recovery after reset

    let event = x.command([0, 0, 0, TRB_ENABLE_SLOT << 10])?;
    let slot = (event[3] >> 24) as u8;
    if slot == 0 {
        return None;
    }
    let fail = |x: &mut Xhci| {
        let _ = x.command([0, 0, 0, (TRB_DISABLE_SLOT << 10) | ((slot as u32) << 24)]);
        None
    };

    let (Some(device_ctx), Some(input_ctx), Some(ctrl), Some(ep), Some(report)) = (
        frames.alloc(1),
        frames.alloc(1),
        frames.alloc(1),
        frames.alloc(1),
        frames.alloc(1),
    ) else {
        return fail(x);
    };
    if ![device_ctx, input_ctx, ctrl, ep, report]
        .iter()
        .all(|&a| x.dma_ok(a))
    {
        return fail(x);
    }
    unsafe {
        ptr::write_bytes(device_ctx as *mut u8, 0, PAGE as usize);
        ptr::write_bytes(input_ctx as *mut u8, 0, PAGE as usize);
        ptr::write_bytes(report as *mut u8, 0, PAGE as usize);
    }
    let mut ctrl_ring = Ring::new(ctrl);
    put(x.dcbaa + slot as u64 * 8, device_ctx as u32);
    put(x.dcbaa + slot as u64 * 8 + 4, (device_ctx >> 32) as u32);

    // Address Device: slot + EP0.  EP0 starts at the speed's floor
    // (8 for low/full); a device that could do 64 still answers in
    // 8-byte packets, so no Evaluate Context dance is needed here.
    let ep0_packet: u32 = match speed {
        3 => 64,
        4 => 512,
        _ => 8,
    };
    let ctx = x.context;
    put(input_ctx + 4, 0b11); // add slot and EP0
    let slot_ctx = input_ctx + ctx;
    put(slot_ctx, (speed << 20) | (1 << 27)); // speed, one context entry
    put(slot_ctx + 4, ((port as u32 + 1) & 0xff) << 16);
    let ep0 = input_ctx + 2 * ctx;
    put(ep0 + 4, (3 << 1) | (4 << 3) | (ep0_packet << 16)); // CErr, control
    put(ep0 + 8, (ctrl as u32) | 1);
    put(ep0 + 12, (ctrl >> 32) as u32);
    put(ep0 + 16, 8); // average TRB length
    if x.command([
        input_ctx as u32,
        (input_ctx >> 32) as u32,
        0,
        (TRB_ADDRESS_DEVICE << 10) | ((slot as u32) << 24),
    ])
    .is_none()
    {
        return fail(x);
    }

    if !x.control(slot, &mut ctrl_ring, 0x80, 6, 0x0100, 0, 18) {
        return fail(x);
    }
    let device = x.buffer_bytes(18);
    if device[0] < 18 || device[1] != 1 {
        serial::write(b"USB device descriptor is not one\n");
        return fail(x);
    }
    let vendor = u16::from_le_bytes([device[8], device[9]]);
    let product = u16::from_le_bytes([device[10], device[11]]);

    if !x.control(slot, &mut ctrl_ring, 0x80, 6, 0x0200, 0, 9) {
        return fail(x);
    }
    let head = x.buffer_bytes(9);
    let total = u16::from_le_bytes([head[2], head[3]]) as usize;
    if head[1] != 2 || !(9..=512).contains(&total) {
        serial::write(b"USB configuration descriptor out of bounds\n");
        return fail(x);
    }
    if !x.control(slot, &mut ctrl_ring, 0x80, 6, 0x0200, 0, total as u16) {
        return fail(x);
    }
    let config = x.buffer_bytes(total);
    let config_value = config[5];

    // First boot-HID keyboard or mouse interface and its interrupt-IN
    // endpoint.  Alternate settings and report-protocol-only devices
    // are skipped, not guessed at.
    let (mut kind, mut interface, mut endpoint) = (None, 0u8, None);
    let mut at = 0usize;
    let mut current: Option<(Kind, u8)> = None;
    while at + 2 <= total {
        let len = config[at] as usize;
        if len < 2 || at + len > total {
            break;
        }
        let d = &config[at..at + len];
        match d[1] {
            4 if len >= 9 => {
                current = if d[3] == 0 && d[5] == 3 && d[6] == 1 {
                    match d[7] {
                        1 => Some((Kind::Keyboard, d[2])),
                        2 => Some((Kind::Mouse, d[2])),
                        _ => None,
                    }
                } else {
                    None
                };
            }
            5 if len >= 7 && endpoint.is_none() => {
                if let Some((k, i)) = current {
                    if d[2] & 0x80 != 0 && d[3] & 0b11 == 0b11 {
                        let packet = u16::from_le_bytes([d[4], d[5]]) & 0x07ff;
                        if d[2] & 0x0f != 0 && (1..=64).contains(&packet) {
                            kind = Some(k);
                            interface = i;
                            endpoint = Some((d[2] & 0x0f, packet, d[6]));
                        }
                    }
                }
            }
            _ => {}
        }
        at += len;
    }
    let (Some(kind), Some((ep_num, packet, interval))) = (kind, endpoint) else {
        if let Ok(Some(interface)) = mass::parse_bot(&config[..total], speed) {
            STORAGE_DETECTED.fetch_add(1, Ordering::SeqCst);
            serial::write(b"USB BOT mass storage detected, port=");
            serial::num(port as u64 + 1);
            serial::write(b" (probing LUN 0, read only)\n");
            if x.storage.is_some() {
                serial::write(b"USB BOT extra disk skipped: only one supported\n");
                return fail(x);
            }
            if let Some((bot, sectors)) = probe_storage(
                x, frames, slot, &mut ctrl_ring, input_ctx, device_ctx,
                config_value, ep, report, interface,
            ) {
                STORAGE_READABLE.fetch_add(1, Ordering::SeqCst);
                serial::write(b"USB BOT read-only probe passed: INQUIRY, READ CAPACITY(10), READ(10) LBA 0; sectors=");
                serial::num(sectors);
                serial::write(b" (read-only Files/Terminal access, not mounted)\n");
                x.storage = Some(UsbStorage { bot, sectors, portsc });
                STORAGE_AVAILABLE.store(true, Ordering::SeqCst);
                return None; // keep storage slot, not a HID device
            } else {
                serial::write(b"USB BOT read-only probe did not complete; not mounted\n");
            }
            return fail(x);
        }
        serial::write(b"USB device ");
        serial::num(vendor as u64);
        serial::write(b":");
        serial::num(product as u64);
        serial::write(b" is not boot HID, skipped\n");
        return fail(x);
    };

    if !x.control(slot, &mut ctrl_ring, 0x00, 9, config_value as u16, 0, 0) {
        return fail(x);
    }
    // Boot protocol, so the report shape is the one decoded below.
    if !x.control(slot, &mut ctrl_ring, 0x21, 0x0b, 0, interface as u16, 0) {
        return fail(x);
    }

    let dci = ep_num * 2 + 1; // interrupt IN
    let ep_ring = Ring::new(ep);
    unsafe { ptr::write_bytes(input_ctx as *mut u8, 0, PAGE as usize) };
    put(input_ctx + 4, 1 | (1 << dci));
    // Slot context copied from the device's own, entries widened.
    for i in 0..8 {
        put(slot_ctx + i * 4, word(device_ctx + i * 4));
    }
    let entries = ((word(slot_ctx) >> 27) & 0x1f).max(dci as u32);
    put(slot_ctx, (word(slot_ctx) & !(0x1f << 27)) | (entries << 27));
    let ep_ctx = input_ctx + (1 + dci as u64) * ctx;
    // xHCI interval is 2^n x 125 us.  High/super bInterval already
    // counts microframes logarithmically; low/full counts milliseconds.
    let raw_interval = interval;
    let interval: u32 = if speed >= 3 {
        (interval.clamp(1, 16) - 1) as u32
    } else {
        3 + (31 - (interval.max(1) as u32).leading_zeros())
    }
    .min(15);
    put(ep_ctx, interval << 16);
    put(ep_ctx + 4, (3 << 1) | (7 << 3) | ((packet as u32) << 16)); // CErr, interrupt IN
    put(ep_ctx + 8, (ep as u32) | 1);
    put(ep_ctx + 12, (ep >> 32) as u32);
    put(ep_ctx + 16, packet as u32 | ((packet as u32) << 16));
    if x.command([
        input_ctx as u32,
        (input_ctx >> 32) as u32,
        0,
        (TRB_CONFIGURE_ENDPOINT << 10) | ((slot as u32) << 24),
    ])
    .is_none()
    {
        return fail(x);
    }

    serial::write(b"USB ");
    serial::write(if kind == Kind::Keyboard {
        b"keyboard"
    } else {
        b"mouse"
    });
    serial::write(b" port=");
    serial::num(port as u64 + 1);
    serial::write(b" slot=");
    serial::num(slot as u64);
    serial::write(b" speed=");
    serial::num(speed as u64);
    serial::write(b" id=");
    serial::num(vendor as u64);
    serial::write(b":");
    serial::num(product as u64);
    serial::write(b" endpoint=");
    serial::num(ep_num as u64);
    serial::write(b" packet=");
    serial::num(packet as u64);
    serial::write(b" bInterval=");
    serial::num(raw_interval as u64);
    serial::write(b"\n");
    Some(Hid {
        slot,
        kind,
        dci,
        ring: ep_ring,
        report,
        report_len: (packet as usize).min(8),
        previous: [0; 6],
        modifiers: 0,
        win_used: false,
        caps: false,
        pending: false,
        qemu_mouse: vendor == 0x0627 && product == 1,
    })
}

fn arm(x: &mut Xhci, index: usize) {
    let Some(device) = &mut x.devices[index] else {
        return;
    };
    unsafe { ptr::write_bytes(device.report as *mut u8, 0, 8) };
    device.ring.push([
        device.report as u32,
        (device.report >> 32) as u32,
        device.report_len as u32,
        (TRB_NORMAL << 10) | (1 << 5) | (1 << 2), // IOC + interrupt on short packet
    ]);
    device.pending = true;
    let (slot, dci) = (device.slot, device.dci);
    x.ring_doorbell(slot, dci as u32);
}

/// Bring the controller up and enumerate what is plugged in.  Called
/// after interrupts are on (delays run on the tick) and before the
/// desktop; absence or failure only means PS/2, as before.
pub fn init(found: Option<Device>, frames: &mut Frames) {
    let Some(found) = found else {
        serial::write(b"USB: no xHCI controller, PS/2 only\n");
        return;
    };
    let base = found.mmio;
    let raw = |at: u64| unsafe { (at as *const u32).read_volatile() };
    let cap = raw(base);
    let op = base + (cap & 0xff) as u64;
    let params1 = raw(base + 4);
    let params2 = raw(base + 8);
    let hcc = raw(base + 0x10);
    let max_slots = (params1 & 0xff).min(16);
    let max_ports = (params1 >> 24) & 0xff;
    let runtime = base + (raw(base + 0x18) & !0x1f) as u64;
    let doorbell = base + (raw(base + 0x14) & !0x3) as u64;
    if cap & 0xff < 0x20
        || max_slots == 0
        || max_ports == 0
        || max_ports > 64
        || op + 0x400 + max_ports as u64 * 16 > base + found.mmio_bytes
        || runtime + 0x40 > base + found.mmio_bytes
        || doorbell + (max_slots as u64 + 1) * 4 > base + found.mmio_bytes
    {
        serial::write(b"USB xHCI registers do not fit its BAR, skipped\n");
        return;
    }
    let (Some(dcbaa), Some(command), Some(event), Some(erst), Some(buffer)) = (
        frames.alloc(1),
        frames.alloc(1),
        frames.alloc(1),
        frames.alloc(1),
        frames.alloc(1),
    ) else {
        return;
    };
    let mut x = Xhci {
        base,
        bytes: found.mmio_bytes,
        op,
        runtime,
        doorbell,
        context: if hcc & (1 << 2) != 0 { 64 } else { 32 },
        ac64: hcc & 1 != 0,
        dcbaa,
        command: Ring::new(command),
        event,
        event_index: 0,
        event_cycle: true,
        buffer,
        devices: [None; MAX_DEVICES],
        storage: None,
    };
    if ![dcbaa, command, event, erst, buffer]
        .iter()
        .all(|&a| x.dma_ok(a))
    {
        serial::write(b"USB xHCI cannot address our DMA frames, skipped\n");
        return;
    }
    unsafe {
        ptr::write_bytes(dcbaa as *mut u8, 0, PAGE as usize);
        ptr::write_bytes(event as *mut u8, 0, PAGE as usize);
        ptr::write_bytes(erst as *mut u8, 0, PAGE as usize);
    }

    // BIOS legacy handoff, where the extended capability exists, so
    // firmware emulation is not still driving the same ports.
    let mut ext = ((hcc >> 16) & 0xffff) as u64 * 4;
    for _ in 0..32 {
        if ext == 0 || base + ext + 8 > base + x.bytes {
            break;
        }
        let cap = x.reg(base + ext);
        if cap & 0xff == 1 && cap & (1 << 16) != 0 {
            x.set(base + ext, cap | (1 << 24));
            let end = TICKS.load(Ordering::SeqCst) + 100;
            while x.reg(base + ext) & (1 << 16) != 0 && TICKS.load(Ordering::SeqCst) < end {
                core::hint::spin_loop();
            }
            serial::write(b"USB xHCI legacy handoff done\n");
        }
        let next = ((cap >> 8) & 0xff) as u64;
        if next == 0 {
            break;
        }
        ext += next * 4;
    }

    let wait = |x: &Xhci, done: &dyn Fn(&Xhci) -> bool| {
        let end = TICKS.load(Ordering::SeqCst) + 200;
        while !done(x) {
            if TICKS.load(Ordering::SeqCst) >= end {
                return false;
            }
            core::hint::spin_loop();
        }
        true
    };
    if !wait(&x, &|x| x.reg(x.op + 4) & (1 << 11) == 0) {
        serial::write(b"USB xHCI never became ready\n");
        return;
    }
    x.set(op, x.reg(op) & !1); // stop
    if !wait(&x, &|x| x.reg(x.op + 4) & 1 != 0) {
        serial::write(b"USB xHCI would not halt\n");
        return;
    }
    x.set(op, 1 << 1); // HCRST
    if !wait(&x, &|x| {
        x.reg(x.op) & (1 << 1) == 0 && x.reg(x.op + 4) & (1 << 11) == 0
    }) {
        serial::write(b"USB xHCI reset never finished\n");
        return;
    }
    if x.reg(op + 8) & 1 == 0 {
        serial::write(b"USB xHCI does not do 4 KiB pages, skipped\n");
        return;
    }

    // Scratchpads the controller asked for, or none.
    let scratch = (((params2 >> 21) & 0x1f) << 5) | ((params2 >> 27) & 0x1f);
    if scratch > 0 {
        if scratch > 64 {
            return;
        }
        let Some(array) = frames.alloc(1) else { return };
        unsafe { ptr::write_bytes(array as *mut u8, 0, PAGE as usize) };
        for i in 0..scratch as u64 {
            let Some(page) = frames.alloc(1) else { return };
            if !x.dma_ok(page) {
                return;
            }
            unsafe { ptr::write_bytes(page as *mut u8, 0, PAGE as usize) };
            put(array + i * 8, page as u32);
            put(array + i * 8 + 4, (page >> 32) as u32);
        }
        put(dcbaa, array as u32);
        put(dcbaa + 4, (array >> 32) as u32);
    }

    x.set(op + 0x38, max_slots); // CONFIG: slots enabled
    x.set64(op + 0x30, dcbaa);
    x.set64(op + 0x18, command | 1); // CRCR, consumer cycle state
                                     // Event ring, one segment, interrupter 0 with its interrupt off.
    put(erst, event as u32);
    put(erst + 4, (event >> 32) as u32);
    put(erst + 8, EVENT_TRBS as u32);
    x.set(runtime + 0x20, 0); // IMAN: no interrupt, we poll
    x.set(runtime + 0x20 + 8, 1); // ERSTSZ
    x.set64(runtime + 0x20 + 0x18, event); // ERDP before ERSTBA, per spec order
    x.set64(runtime + 0x20 + 0x10, erst);
    x.set(op, 1); // run
    if !wait(&x, &|x| x.reg(x.op + 4) & 1 == 0) {
        serial::write(b"USB xHCI would not start\n");
        return;
    }
    PRESENT.store(true, Ordering::SeqCst);
    PORTS.store(max_ports as usize, Ordering::SeqCst);
    PCI.store(
        ((found.bus as u64) << 16) | ((found.device as u64) << 8) | found.function as u64,
        Ordering::SeqCst,
    );
    sleep_ms(100); // ports settle, connections appear

    let mut count = 0;
    for port in 0..max_ports as usize {
        if count >= MAX_DEVICES {
            break;
        }
        let portsc = op + 0x400 + port as u64 * 16;
        if hcc & (1 << 3) != 0 && x.reg(portsc) & (1 << 9) == 0 {
            x.set(portsc, 1 << 9); // port power, where it is switched
            sleep_ms(100);
        }
        if let Some(device) = enumerate(&mut x, frames, port) {
            if device.kind == Kind::Keyboard {
                KEYBOARDS.fetch_add(1, Ordering::SeqCst);
            } else {
                MICE.fetch_add(1, Ordering::SeqCst);
            }
            x.devices[count] = Some(device);
            count += 1;
        }
    }
    // Interrupt endpoints armed only now, so enumeration above was
    // the only thing that could land in the event ring.
    for i in 0..count {
        arm(&mut x, i);
    }
    serial::write(b"USB xHCI running: ports=");
    serial::num(max_ports as u64);
    serial::write(b" keyboards=");
    serial::num(KEYBOARDS.load(Ordering::SeqCst) as u64);
    serial::write(b" mice=");
    serial::num(MICE.load(Ordering::SeqCst) as u64);
    serial::write(b" storage detected=");
    serial::num(STORAGE_DETECTED.load(Ordering::SeqCst) as u64);
    serial::write(b" read probe passed=");
    serial::num(STORAGE_READABLE.load(Ordering::SeqCst) as u64);
    serial::write(b" (PS/2 still live)\n");
    unsafe { *ptr::addr_of_mut!(STATE) = Some(x) };
    LIVE.store(true, Ordering::SeqCst);
}

// ---- HID reports --------------------------------------------------------------

/// Boot keyboard usage to the event bytes the PS/2 handler produces,
/// so the desktop cannot tell the two keyboards apart.
fn usage_key(usage: u8, shift: bool, ctrl: bool, caps: bool) -> Option<u8> {
    const DIGITS: &[u8] = b"1234567890";
    const DIGITS_SHIFTED: &[u8] = b"!@#$%^&*()";
    const PUNCT: &[(u8, u8, u8)] = &[
        (0x2d, b'-', b'_'),
        (0x2e, b'=', b'+'),
        (0x2f, b'[', b'{'),
        (0x30, b']', b'}'),
        (0x31, b'\\', b'|'),
        (0x33, b';', b':'),
        (0x34, b'\'', b'"'),
        (0x35, b'`', b'~'),
        (0x36, b',', b'<'),
        (0x37, b'.', b'>'),
        (0x38, b'/', b'?'),
    ];
    Some(match usage {
        0x04..=0x1d => {
            let letter = b'a' + (usage - 0x04);
            if shift ^ caps {
                letter.to_ascii_uppercase()
            } else {
                letter
            }
        }
        0x1e..=0x27 => {
            if shift {
                DIGITS_SHIFTED[(usage - 0x1e) as usize]
            } else {
                DIGITS[(usage - 0x1e) as usize]
            }
        }
        0x28 | 0x58 => 10, // enter, keypad enter
        0x29 => 27,
        0x2a => 8,
        0x2b => 9, // tab
        0x2c => if ctrl { KEY_CTRL_SPACE } else { b' ' },
        0x3b => 0xf2, // F2, the keyboard-layout key
        0x4a => if shift { KEY_SHIFT_HOME } else if ctrl { KEY_CTRL_HOME } else { 0x85 },
        0x4b => if shift { KEY_SHIFT_PAGE_UP } else { 0x87 }, // page up
        0x4c => 127,  // delete
        0x4d => if shift { KEY_SHIFT_END } else if ctrl { KEY_CTRL_END } else { 0x86 },
        0x4e => if shift { KEY_SHIFT_PAGE_DOWN } else { 0x88 }, // page down
        0x4f => if shift { KEY_SHIFT_RIGHT } else { 0x84 },
        0x50 => if shift { KEY_SHIFT_LEFT } else { 0x83 },
        0x51 => if shift { KEY_SHIFT_DOWN } else if ctrl { KEY_CTRL_DOWN } else { 0x82 },
        0x52 => if shift { KEY_SHIFT_UP } else if ctrl { KEY_CTRL_UP } else { 0x81 },
        _ => {
            let &(_, plain, shifted) = PUNCT.iter().find(|&&(u, _, _)| u == usage)?;
            if shift {
                shifted
            } else {
                plain
            }
        }
    })
}

fn keyboard_report(device: &mut Hid, report: &[u8]) {
    if report.len() < 8 {
        return;
    }
    KEY_REPORTS.fetch_add(1, Ordering::SeqCst);
    let modifiers = report[0];
    let shift = modifiers & 0x22 != 0;
    let ctrl = modifiers & 0x11 != 0;
    let alt = modifiers & 0x44 != 0;
    // Either GUI key is the Windows key.  Fn is not in a boot report
    // at all -- the keyboard's own controller keeps it -- so no Fn,
    // fan or vendor shortcut can honestly come from here either.
    let win = modifiers & 0x88 != 0;
    // The report is the whole state, so a released Ctrl or Shift is
    // published here too and the next mouse report is plain again.
    USB_MODIFIERS.store(
        (if ctrl { MOD_CTRL } else { 0 }) | (if shift { MOD_SHIFT } else { 0 }),
        Ordering::SeqCst,
    );
    if win && device.modifiers & 0x88 == 0 {
        device.win_used = false;
    }
    let keys: [u8; 6] = report[2..8].try_into().unwrap_or([0; 6]);
    for &usage in &keys {
        // New presses only; 0x01 is the rollover error, not a key.
        if usage <= 1 || device.previous.contains(&usage) {
            continue;
        }
        if usage == 0x39 && !win && !alt {
            device.caps = !device.caps;
            continue;
        }
        // The same shortcut bytes the PS/2 handler produces.  A key
        // under Alt or Windows that is not a shortcut Flow has is
        // swallowed, never typed into a document or a password.
        let shortcut = match usage {
            0x2b if alt => Some(if shift {
                KEY_ALT_SHIFT_TAB
            } else {
                KEY_ALT_TAB
            }),
            0x29 if ctrl && shift => Some(KEY_CTRL_SHIFT_ESC),
            0x3d if win && ctrl && !alt && !shift => Some(KEY_WIN_CTRL_F4),
            0x3d if alt => Some(KEY_ALT_F4), // F4
            0x51 if alt && !win && !shift => Some(KEY_ALT_DOWN), // Down
            0x2b if shift && !alt && !win => Some(KEY_SHIFT_TAB),
            0x46 if !win && !alt => Some(KEY_PRINT_SCREEN),
            0x4c if shift && !win && !alt => Some(KEY_SHIFT_DELETE),
            // The same Win+arrows the PS/2 path produces.
            // Shift+Left/Right stays swallowed below: another
            // monitor does not exist here.  Ctrl+Left/Right moves
            // between virtual desktops, as on Windows.
            0x50 if win && !alt && !shift && ctrl => Some(KEY_WIN_CTRL_LEFT),
            0x4f if win && !alt && !shift && ctrl => Some(KEY_WIN_CTRL_RIGHT),
            0x50 if win && !alt && !shift && !ctrl => Some(KEY_WIN_LEFT),
            0x4f if win && !alt && !shift && !ctrl => Some(KEY_WIN_RIGHT),
            0x52 if win && !alt && !ctrl => Some(if shift {
                KEY_WIN_SHIFT_UP
            } else {
                KEY_WIN_UP
            }),
            0x2b if win && !alt && !shift && !ctrl => Some(KEY_WIN_TAB),
            0x51 if win && !alt && !ctrl => Some(if shift {
                KEY_WIN_SHIFT_DOWN
            } else {
                KEY_WIN_DOWN
            }),
            0x04..=0x1d if win && !alt => win_shortcut(b'a' + (usage - 0x04), shift, ctrl),
            _ => None,
        };
        if win || alt {
            device.win_used = true;
        }
        if let Some(event) = shortcut {
            KEYS.fetch_add(1, Ordering::SeqCst);
            push_key_event(event);
            continue;
        }
        if win || alt {
            continue;
        }
        if let Some(key) = usage_key(usage, shift, ctrl, device.caps) {
            let key = if ctrl && key.is_ascii_alphabetic() {
                key.to_ascii_lowercase() & 0x1f
            } else {
                key
            };
            KEYS.fetch_add(1, Ordering::SeqCst);
            push_key_event(key);
        }
    }
    if !win && device.modifiers & 0x88 != 0 && !device.win_used {
        KEYS.fetch_add(1, Ordering::SeqCst);
        push_key_event(KEY_WIN);
    }
    device.modifiers = modifiers;
    device.previous = keys;
}

fn mouse_report(report: &[u8], qemu_mouse: bool) {
    if report.len() < 3 {
        return;
    }
    MOUSE_REPORTS.fetch_add(1, Ordering::SeqCst);
    // Boot mouse: buttons, then signed X and Y where Y already counts
    // down the screen, unlike PS/2.  If a device sends a fourth byte
    // it is the signed wheel; a strict three-byte boot report (QEMU's
    // included, in our test) simply has no wheel to pass on.
    push_mouse_event(
        report[1] as i8 as i32,
        report[2] as i8 as i32,
        if qemu_mouse { report[0] & 1 | (report[0] & 2) << 1 | (report[0] & 4) >> 1 } else { report[0] & 0x07 },
        report.get(3).map_or(0, |&b| b as i8 as i32),
    );
}

/// Dispatch one HID event in either synchronous bulk reads or the
/// timer. This function is never called concurrently on the same ring.
fn handle_hid_event(x: &mut Xhci, event: [u32; 4]) {
        if (event[3] >> 10) & 0x3f != EVT_TRANSFER {
            return; // port status after boot: no hot-plug yet
        }
        let slot = (event[3] >> 24) as u8;
        let dci = ((event[3] >> 16) & 0x1f) as u8;
        let code = event[2] >> 24;
        let residual = (event[2] & 0x00ff_ffff) as usize;
        let Some(index) = x
            .devices
            .iter()
            .position(|d| d.is_some_and(|d| d.slot == slot && d.dci == dci && d.pending))
        else {
            return;
        };
        if !matches!(code, CODE_SUCCESS | CODE_SHORT_PACKET) {
            serial::write(b"USB HID endpoint error, code=");
            serial::num(code as u64);
            serial::write(b" slot=");
            serial::num(slot as u64);
            serial::write(b" -- device dropped, PS/2 unaffected\n");
            if let Some(device) = &mut x.devices[index] {
                device.pending = false;
            }
            return;
        }
        let mut report = [0u8; 8];
        {
            let device = x.devices[index].as_mut().unwrap();
            device.pending = false;
            let len = device.report_len.saturating_sub(residual).min(8);
            unsafe { ptr::copy_nonoverlapping(device.report as *const u8, report.as_mut_ptr(), 8) };
            match device.kind {
                Kind::Keyboard => keyboard_report(device, &report[..len]),
                Kind::Mouse => mouse_report(&report[..len], device.qemu_mouse),
            }
        }
        arm(x, index);
}

/// The timer acquires the guard without waiting. A runtime USB
/// transaction leaves interrupts enabled, consumes the same ring,
/// and dispatches HID events itself. There is no lock wait in IRQ.
pub fn poll() {
    if !LIVE.load(Ordering::SeqCst) {
        return;
    }
    let Some(_guard) = Busy::try_acquire() else { return; };
    let Some(x) = (unsafe { &mut *ptr::addr_of_mut!(STATE) }).as_mut() else {
        return;
    };
    for _ in 0..64 {
        let Some(event) = x.next_event() else { break; };
        handle_hid_event(x, event);
    }
}

struct UsbReader<'a> {
    x: &'a mut Xhci,
    storage: &'a mut UsbStorage,
    deadline: u64,
    failed: bool,
}
impl fat::Reader for UsbReader<'_> {
    fn sectors(&self) -> u64 { self.storage.sectors }
    fn read_sector(&mut self, lba: u64, out: &mut [u8; fat::SECTOR]) -> Result<(), fat::Error> {
        if self.failed || lba >= self.storage.sectors || lba > u32::MAX as u64 {
            return Err("USB sector outside readable device");
        }
        // A disconnected or re-plugged port must never be treated as
        // the old medium. The CSC bit was cleared at enumeration.
        let port = self.x.reg(self.storage.portsc);
        if port & 3 != 3 || port & (1 << 17) != 0 {
            self.failed = true;
            return Err("USB disconnected or changed; reboot to enumerate");
        }
        if TICKS.load(Ordering::SeqCst) >= self.deadline {
            return Err("USB operation time limit reached");
        }
        if self.x.bot_read(
            &mut self.storage.bot, mass::ReadCommand::ReadSector(lba as u32),
            out, self.deadline,
        ).is_err() {
            // A command may still own its DMA page after a timeout.
            // Quarantine this entire storage slot until reboot. No
            // further writes to, or reuse of, its DMA page.
            self.failed = true;
            return Err("USB transfer failed; reboot to enumerate");
        }
        Ok(())
    }
}

/// Only a runtime Terminal/Files call with IF on may enter this path. PIT
/// ticks remain live (also while the scheduler switches tasks), so
/// the operation deadline is real. The other disk abstraction is not
/// involved; neither its IRQ-off lock nor write paths are entered.
fn with_storage<T>(copy: bool, f: impl FnOnce(&mut fat::Bounded<UsbReader<'_>>) -> Result<T, fat::Error>) -> Result<T, fat::Error> {
    let flags: u64;
    unsafe { core::arch::asm!("pushfq; pop {}", out(reg) flags, options(preserves_flags)); }
    if flags & (1 << 9) == 0 { return Err("USB read requires interrupts on"); }
    if !LIVE.load(Ordering::Acquire) { return Err("USB controller is not ready"); }
    let _guard = Busy::try_acquire().ok_or("USB controller is busy")?;
    let x = unsafe { &mut *ptr::addr_of_mut!(STATE) }.as_mut().ok_or("USB controller is not ready")?;
    let mut storage = x.storage.take().ok_or("no read-only USB disk available")?;
    let (result, failed) = {
        let mut reader = UsbReader {
            x, storage: &mut storage, deadline: TICKS.load(Ordering::SeqCst) + if copy { 3000 } else { 400 }, failed: false,
        };
        let result = if copy { f(&mut fat::Bounded::for_copy(&mut reader)) }
            else { f(&mut fat::Bounded::new(&mut reader)) };
        (result, reader.failed)
    };
    if failed {
        STORAGE_AVAILABLE.store(false, Ordering::SeqCst);
    } else {
        x.storage = Some(storage);
    }
    result
}

pub fn list_storage() -> Result<fat::Listing, fat::Error> { list_storage_path(b"") }

pub fn list_storage_path(path:&[u8]) -> Result<fat::Listing, fat::Error> {
    with_storage(false, |r| {
        let volume = fat::Volume::open(r)?;
        let listing = volume.list_path(r,path)?;
        serial::write(if path.is_empty() {b"USB FAT root listing passed (read only), entries="} else {b"USB FAT folder listing passed (read only), entries="});
        serial::num(listing.count as u64);
        serial::write(b"\n");
        Ok(listing)
    })
}

pub fn preview_storage(name: &[u8]) -> Result<fat::Preview, fat::Error> {
    with_storage(false, |r| {
        let volume = fat::Volume::open(r)?;
        let data = volume.preview(r, name)?;
        serial::write(b"USB FAT file preview read passed, bytes=");
        serial::num(data.count as u64);
        serial::write(b"\n");
        Ok(data)
    })
}

/// Explicit Files Copy >; unlike preview, allows one validated binary
/// file up to 512 KiB. A failed read never reaches the destination writer.
pub fn copy_storage(name:&[u8], expected:usize, out:&mut [u8])->Result<usize,fat::Error>{
    if expected>fat::MAX_COPY || expected>out.len(){return Err("USB copy exceeds 512 KiB bound");}
    with_storage(true, |r|{
        let volume=fat::Volume::open(r)?;
        let count=volume.copy_file(r,name,expected,out)?;
        serial::write(b"USB FAT whole file read passed, bytes=");
        serial::num(count as u64);
        serial::write(b"\n");
        Ok(count)
    })
}
