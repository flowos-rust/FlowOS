//! A real GPU driver: modern VirtIO-GPU over PCI, 2D resources, a
//! two-resource flip chain for the desktop, and bounded contexts
//! and resources owned by the one ring-3 program.
//!
//! This is the direct display foundation under any later DirectX
//! work, written from the public VirtIO specification and nothing
//! else.  PCI capabilities name the common, notify, ISR and device
//! windows before paging, so exactly those pages are mapped.  The
//! driver resets the device, negotiates VirtIO 1.0 (and EDID when
//! offered), builds the control and cursor split virtqueues, reads
//! the device's display information and checksummed EDID, creates
//! host 2D resources, attaches guest backing pages to them, and
//! presents every desktop frame by TRANSFER_TO_HOST_2D,
//! SET_SCANOUT and RESOURCE_FLUSH on the inactive resource.  After
//! a resource's first full frame, the canvas is compared with that
//! resource's own backing (not the one on screen, which is a frame
//! newer), and only the changed horizontal bands -- at most eight,
//! each clipped to its changed columns -- are copied, transferred
//! and flushed; SET_SCANOUT still names the whole display.  A
//! backing touched by an aborted present is marked invalid and
//! goes full next time, as does a frame whose bands would cover
//! most of the screen anyway.  This saves guest copies and device
//! transfers, not rendering: the desktop still redraws its canvas
//! on the CPU, and the comparison itself reads both frames.  A small
//! third resource is created, backed, transferred, detached and
//! unreferenced at init, and a transfer naming a resource that does
//! not exist must come back as a device error, so the lifecycle and
//! the refusal path are both exercised before the desktop trusts it.
//!
//! A program reaches the device only through the small native ABI
//! at the bottom of this file (system call 9, documented for C in
//! `tools/win32/flow_gpu.h`): query the real device, open one of
//! two contexts, create one of four host 2D resources with kernel
//! backing it can never map, upload a checked rectangle of pixels
//! from its own pages (TRANSFER_TO_HOST_2D for exactly that
//! rectangle), present a display-sized resource on scanout 0, and
//! destroy what it made.  Handles carry generations, a resource
//! answers only to its own context, and every size, rectangle,
//! stride and pointer is checked before a byte moves.  Presenting
//! is exclusive and bounded: the desktop stops flipping while a
//! program resource is the scanout, Escape takes the screen back,
//! the lock screen always takes it back and refuses a new present,
//! and exit, a crash or `kill exe` closes the process's contexts
//! and unreferences its resources before the slot is reused.  One
//! control queue is shared by the desktop and the program, so every
//! command sequence runs with interrupts off (flags restored), the
//! same serialisation the disk drivers already use.
//!
//! What is NOT here, plainly: VirGL or any 3D command stream or
//! shaders (the narrow COM / DirectX subset in directx.rs stands
//! on these contexts and resources, and adds no 3D), windowed
//! compositing of a program
//! resource (VirtIO 2D has no blit or readback to composite with,
//! so a program frame is fullscreen or not shown), a hardware
//! cursor, more than one scanout, mode changes after boot,
//! interrupts, or a driver for Intel/AMD/NVIDIA hardware.  The
//! pixels are still filled by a CPU -- the desktop's renderer, or
//! the program itself; this driver owns the GPU device, contexts,
//! resources, transfers, scanout and presentation, and calling
//! that DirectX or 3D would be a lie.  When no VirtIO-GPU exists,
//! the bottom of this file drives a Bochs/QEMU std VGA instead
//! (PCI 1234:1111, class 0300) through the public Bochs VBE/dispi
//! registers: capabilities and VRAM read from the device, BAR0
//! sized and checked, the desktop's own size set at 32 bpp with
//! the linear framebuffer and read back, and frames copied into
//! that LFB by the CPU: the first whole, then only the changed
//! bands against a kernel shadow of what the LFB holds (the same
//! bands as VirtIO above; whole again when most of the screen
//! changed, and whole every time if no shadow could be spared).
//! That saves write-combining LFB writes, not rendering, and the
//! comparison reads both frames while a full frame also refreshes
//! the shadow.  No acceleration, no 3D,
//! and no program ABI or DirectX on that card.  On the QEMU this was proved
//! on there is no VirGL to use: the 2D device offers capsets=0 and
//! no VirGL feature, and the host has no DRM render node and no
//! libEGL for `virtio-gpu-gl-pci` / `egl-headless`.  Without either
//! supported card the kernel keeps the UEFI GOP framebuffer exactly
//! as before and the ABI answers NO_DEVICE.  Verified in QEMU only;
//! none of these is Intel/AMD/NVIDIA or real-hardware proof.

use super::{gfx::Canvas, io, ptr, serial, Frames, PAGE};
use core::arch::asm;
use core::sync::atomic::{fence, Ordering};

const VENDOR: u32 = 0x1af4;
const DEVICE_GPU: u32 = 0x1050; // modern VirtIO: 0x1040 + device 16
const SPINS: u64 = 100_000_000;

const STATUS_ACK: u8 = 1;
const STATUS_DRIVER: u8 = 2;
const STATUS_DRIVER_OK: u8 = 4;
const STATUS_FEATURES_OK: u8 = 8;
const STATUS_FAILED: u8 = 128;
const FEATURE_VIRGL: u32 = 1 << 0;
const FEATURE_EDID: u32 = 1 << 1;
const FEATURE_VERSION_1_HIGH: u32 = 1 << 0; // feature bit 32

const CMD_DISPLAY_INFO: u32 = 0x0100;
const CMD_CREATE_2D: u32 = 0x0101;
const CMD_UNREF: u32 = 0x0102;
const CMD_SET_SCANOUT: u32 = 0x0103;
const CMD_FLUSH: u32 = 0x0104;
const CMD_TRANSFER: u32 = 0x0105;
const CMD_ATTACH: u32 = 0x0106;
const CMD_DETACH: u32 = 0x0107;
const CMD_EDID: u32 = 0x010a;
const RESP_OK: u32 = 0x1100;
const RESP_DISPLAY_INFO: u32 = 0x1101;
const RESP_EDID: u32 = 0x1104;
const FORMAT_B8G8R8X8: u32 = 2;

/// The native program ABI, exactly as `tools/win32/flow_gpu.h`
/// states it.  Two contexts and thirteen resources are the whole
/// promise: backing for thirteen display-sized resources is
/// reserved at init (twelve D3D11 textures plus the transient
/// thirteenth a swap-chain ResizeBuffers needs before the old
/// back buffer goes), so a fourteenth is refused rather than
/// allocated from a bump allocator that could never take it back.
/// The wider pool is what lets one file-interface frame hold its
/// back buffer, four MRT layers, four sampled sources and a
/// staging readback at the same time.
pub const ABI_VERSION: u32 = 1;
const MAX_CONTEXTS: usize = 2;
const MAX_RESOURCES: usize = 13;
const FIRST_PROGRAM_ID: u32 = 16; // 1, 2 desktop; 3 was the probe
const MAX_DIMENSION: u64 = 4096;
const MAX_UPLOAD: u64 = 512 * 1024;

pub const OP_QUERY: u64 = 0;
pub const OP_OPEN: u64 = 1;
pub const OP_CLOSE: u64 = 2;
pub const OP_CREATE: u64 = 3;
pub const OP_UPLOAD: u64 = 4;
pub const OP_PRESENT: u64 = 5;
pub const OP_RELEASE: u64 = 6;
pub const OP_DESTROY: u64 = 7;

const ERR_INVALID: i64 = -1;
const ERR_NO_DEVICE: i64 = -2;
const ERR_BAD_HANDLE: i64 = -3;
const ERR_NO_SPACE: i64 = -4;
const ERR_UNSUPPORTED: i64 = -5;
const ERR_BAD_POINTER: i64 = -6;
const ERR_LOCKED: i64 = -7;
const ERR_DEVICE: i64 = -8;
const ERR_NOT_PRESENTABLE: i64 = -9;

#[derive(Clone, Copy)]
pub struct Device {
    pub windows: [(u64, u64); 4],
    pub window_count: usize,
    common: u64,
    notify: u64,
    notify_multiplier: u32,
    config: u64,
    bus: u8,
    device: u8,
    function: u8,
}

#[derive(Clone, Copy)]
pub struct Status {
    pub present: bool,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub scanouts: u32,
    pub capsets: u32,
    pub preferred_width: u32,
    pub preferred_height: u32,
    pub width: u32,
    pub height: u32,
    pub edid_bytes: u32,
    pub virgl_offered: bool,
    pub resources: u32,
    pub presents: u64,
    pub commands: u64,
    pub errors: u64,
    pub pool_resources: u32,
    pub program_contexts: u32,
    pub program_resources: u32,
    pub program_presents: u64,
    pub program_uploads: u64,
    pub program_scanout: bool,
    pub full_presents: u64,
    pub partial_presents: u64,
    pub unchanged_presents: u64,
    pub transferred_bytes: u64,
    pub last_dirty_bytes: u64,
    pub last_bands: u32,
}

const NO_STATUS: Status = Status {
    present: false,
    bus: 0,
    device: 0,
    function: 0,
    scanouts: 0,
    capsets: 0,
    preferred_width: 0,
    preferred_height: 0,
    width: 0,
    height: 0,
    edid_bytes: 0,
    virgl_offered: false,
    resources: 0,
    presents: 0,
    commands: 0,
    errors: 0,
    pool_resources: 0,
    program_contexts: 0,
    program_resources: 0,
    program_presents: 0,
    program_uploads: 0,
    program_scanout: false,
    full_presents: 0,
    partial_presents: 0,
    unchanged_presents: 0,
    transferred_bytes: 0,
    last_dirty_bytes: 0,
    last_bands: 0,
};

#[derive(Clone, Copy)]
struct Queue {
    size: u16,
    desc: u64,
    avail: u64,
    used: u64,
    notify_off: u16,
    next_avail: u16,
    last_used: u16,
}

#[derive(Clone, Copy)]
struct Context {
    used: bool,
    generation: u32,
    /// The PE process that opened it.  Handles are checked
    /// against the caller, so one program can never name, close
    /// or present through the other's context.
    owner: usize,
}

#[derive(Clone, Copy)]
struct Resource {
    used: bool,
    context: usize,
    generation: u32,
    width: u32,
    height: u32,
}

const NO_CONTEXT: Context = Context {
    used: false,
    generation: 0,
    owner: usize::MAX,
};
const NO_RESOURCE: Resource = Resource {
    used: false,
    context: 0,
    generation: 0,
    width: 0,
    height: 0,
};

struct Gpu {
    device: Device,
    control: Queue,
    request: u64,
    response: u64,
    backings: [u64; 2],
    active: usize,
    /// Whether each backing is known to match its host resource.
    /// Only then may a present diff against it and send bands.
    valid: [bool; 2],
    broken: bool,
    status: Status,
    /// Backing reserved at init for program resources, one
    /// display-sized slot each; a zero slot is one the frame
    /// allocator could not spare, and the pool is simply smaller.
    pool: [u64; MAX_RESOURCES],
    pool_bytes: u64,
    contexts: [Context; MAX_CONTEXTS],
    resources: [Resource; MAX_RESOURCES],
    /// The program resource on scanout 0, when one is.  The
    /// desktop flip chain stands still until this clears.
    scanout: Option<usize>,
    screen_locked: bool,
    next_generation: u32,
}

static mut GPU: Option<Gpu> = None;

/// The boot display's size, kept whether or not a GPU was found:
/// GetSystemMetrics must answer the same truth on the GOP fallback.
static SCREEN: (core::sync::atomic::AtomicU32, core::sync::atomic::AtomicU32) = (
    core::sync::atomic::AtomicU32::new(0),
    core::sync::atomic::AtomicU32::new(0),
);

pub fn screen_size() -> (u32, u32) {
    (
        SCREEN.0.load(Ordering::SeqCst),
        SCREEN.1.load(Ordering::SeqCst),
    )
}

/// One control queue, one request buffer, two callers (the desktop
/// task and a ring-3 system call): every command sequence runs
/// with interrupts off so the PIT can never interleave a second
/// sequence into the first.  The caller's interrupt flag is put
/// back exactly as found -- a system call arrives with interrupts
/// off and must leave that way.
fn locked<T>(f: impl FnOnce() -> T) -> T {
    let flags: u64;
    unsafe {
        asm!("pushfq", "pop {}", out(reg) flags, options(nomem));
        asm!("cli", options(nomem, nostack));
    }
    let result = f();
    if flags & (1 << 9) != 0 {
        unsafe { asm!("sti", options(nomem, nostack)) };
    }
    result
}

pub fn status() -> Status {
    locked(|| unsafe {
        (*ptr::addr_of!(GPU)).as_ref().map_or(NO_STATUS, |g| {
            let mut status = g.status;
            status.program_contexts = g.contexts.iter().filter(|c| c.used).count() as u32;
            status.program_resources = g.resources.iter().filter(|r| r.used).count() as u32;
            status.program_scanout = g.scanout.is_some();
            status
        })
    })
}

// ---- PCI --------------------------------------------------------------------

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

fn pci_u8(bus: u8, device: u8, function: u8, offset: u8) -> u8 {
    (pci_read(bus, device, function, offset & 0xfc) >> ((offset & 3) * 8)) as u8
}

fn bar_base(bus: u8, device: u8, function: u8, bar: u8) -> Option<u64> {
    if bar > 5 {
        return None;
    }
    let offset = 0x10 + bar * 4;
    let low = pci_read(bus, device, function, offset);
    if low & 1 != 0 {
        return None; // I/O BAR: modern VirtIO windows are memory
    }
    let kind = (low >> 1) & 3;
    let high = match kind {
        0 => 0,
        2 if bar < 5 => pci_read(bus, device, function, offset + 4),
        _ => return None,
    };
    let base = ((high as u64) << 32) | (low & !0xf) as u64;
    (base != 0).then_some(base)
}

/// Scan PCI before paging.  Only the modern VirtIO-GPU function is
/// claimed, and only when its common, notify and device capabilities
/// all name bounded memory windows; registers are not touched yet.
pub fn discover() -> Option<Device> {
    for bus in 0..=255u16 {
        for device in 0..32u8 {
            if pci_read(bus as u8, device, 0, 0) & 0xffff == 0xffff {
                continue;
            }
            let header = (pci_read(bus as u8, device, 0, 0x0c) >> 16) as u8;
            let functions = if header & 0x80 != 0 { 8 } else { 1 };
            for function in 0..functions {
                let (bus, id) = (bus as u8, pci_read(bus as u8, device, function, 0));
                if id & 0xffff != VENDOR || id >> 16 != DEVICE_GPU {
                    continue;
                }
                if (pci_read(bus, device, function, 0x0c) >> 16) as u8 & 0x7f != 0
                    || pci_read(bus, device, function, 0x04) >> 16 & (1 << 4) == 0
                {
                    continue;
                }
                let mut regions: [Option<(u64, u64)>; 5] = [None; 5];
                let mut notify_multiplier = 0u32;
                let mut cap = pci_u8(bus, device, function, 0x34) & 0xfc;
                let mut steps = 0;
                while cap >= 0x40 && steps < 48 {
                    steps += 1;
                    let next = pci_u8(bus, device, function, cap + 1) & 0xfc;
                    if pci_u8(bus, device, function, cap) == 0x09
                        && pci_u8(bus, device, function, cap + 2) >= 16
                    {
                        let kind = pci_u8(bus, device, function, cap + 3) as usize;
                        let bar = pci_u8(bus, device, function, cap + 4);
                        let offset = pci_read(bus, device, function, cap + 8) as u64;
                        let length = pci_read(bus, device, function, cap + 12) as u64;
                        if (1..=4).contains(&kind) && (4..=64 * 1024).contains(&length) {
                            if let Some(base) = bar_base(bus, device, function, bar) {
                                if let Some(start) = base.checked_add(offset) {
                                    regions[kind] = Some((start, length));
                                    if kind == 2 && pci_u8(bus, device, function, cap + 2) >= 20 {
                                        notify_multiplier =
                                            pci_read(bus, device, function, cap + 16);
                                    }
                                }
                            }
                        }
                    }
                    if next == cap {
                        break;
                    }
                    cap = next;
                }
                let (Some(common), Some(notify), Some(config)) =
                    (regions[1], regions[2], regions[4])
                else {
                    serial::write(b"VirtIO-GPU without usable modern capabilities, skipped\n");
                    continue;
                };
                if common.1 < 56 || config.1 < 16 {
                    continue;
                }
                let mut windows = [(0u64, 0u64); 4];
                let mut window_count = 0;
                for region in regions[1..=4].iter().flatten() {
                    if !windows[..window_count].contains(region) {
                        windows[window_count] = *region;
                        window_count += 1;
                    }
                }
                // Memory space and bus mastering on, legacy interrupt
                // off: completions are polled, like every driver here.
                let command = pci_read(bus, device, function, 0x04) & 0xffff;
                pci_write(
                    bus,
                    device,
                    function,
                    0x04,
                    command | (1 << 1) | (1 << 2) | (1 << 10),
                );
                serial::write(b"PCI VirtIO-GPU at ");
                serial::num(bus as u64);
                serial::write(b":");
                serial::num(device as u64);
                serial::write(b".");
                serial::num(function as u64);
                serial::write(b" common=");
                serial::num(common.0);
                serial::write(b" notify=");
                serial::num(notify.0);
                serial::write(b" multiplier=");
                serial::num(notify_multiplier as u64);
                serial::write(b"\n");
                return Some(Device {
                    windows,
                    window_count,
                    common: common.0,
                    notify: notify.0,
                    notify_multiplier,
                    config: config.0,
                    bus,
                    device,
                    function,
                });
            }
        }
    }
    None
}

// ---- registers and DMA words --------------------------------------------------

fn r8(at: u64) -> u8 {
    unsafe { (at as *const u8).read_volatile() }
}
fn r16(at: u64) -> u16 {
    unsafe { (at as *const u16).read_volatile() }
}
fn r32(at: u64) -> u32 {
    unsafe { (at as *const u32).read_volatile() }
}
fn w8(at: u64, v: u8) {
    unsafe { (at as *mut u8).write_volatile(v) }
}
fn w16(at: u64, v: u16) {
    unsafe { (at as *mut u16).write_volatile(v) }
}
fn w32(at: u64, v: u32) {
    unsafe { (at as *mut u32).write_volatile(v) }
}
fn w64(at: u64, v: u64) {
    unsafe { (at as *mut u64).write_volatile(v) }
}

fn zero(at: u64, bytes: u64) {
    unsafe { ptr::write_bytes(at as *mut u8, 0, bytes as usize) }
}

impl Gpu {
    fn command(&mut self, request_len: u32, response_len: u32) -> Option<u32> {
        if self.broken || request_len > PAGE as u32 || response_len > 2 * PAGE as u32 {
            return None;
        }
        zero(self.response, response_len as u64);
        let q = &mut self.control;
        // Descriptor 0: our request, device-readable, chained.
        // Descriptor 1: the response, device-writable.  One command
        // is ever outstanding, so the same pair is reused honestly.
        w64(q.desc, self.request);
        w32(q.desc + 8, request_len);
        w16(q.desc + 12, 1); // NEXT
        w16(q.desc + 14, 1);
        w64(q.desc + 16, self.response);
        w32(q.desc + 24, response_len);
        w16(q.desc + 28, 2); // WRITE
        w16(q.desc + 30, 0);
        let slot = (q.next_avail % q.size) as u64;
        w16(q.avail + 4 + slot * 2, 0);
        fence(Ordering::SeqCst);
        q.next_avail = q.next_avail.wrapping_add(1);
        w16(q.avail + 2, q.next_avail);
        fence(Ordering::SeqCst);
        w16(
            self.device.notify + q.notify_off as u64 * self.device.notify_multiplier as u64,
            0, // control queue index
        );
        self.status.commands += 1;
        for _ in 0..SPINS {
            if r16(q.used + 2) != q.last_used {
                fence(Ordering::SeqCst);
                let entry = q.used + 4 + (q.last_used % q.size) as u64 * 8;
                let (id, len) = (r32(entry), r32(entry + 4));
                q.last_used = q.last_used.wrapping_add(1);
                if id != 0 || len < 24 || len > response_len {
                    self.broken = true;
                    self.status.errors += 1;
                    return None;
                }
                return Some(r32(self.response));
            }
            core::hint::spin_loop();
        }
        // A queue whose completion never came is never used again.
        self.broken = true;
        self.status.errors += 1;
        serial::write(b"VirtIO-GPU control queue timeout; GOP fallback\n");
        None
    }

    fn begin(&mut self, kind: u32) {
        zero(self.request, 512);
        w32(self.request, kind);
    }

    fn ok(&mut self, request_len: u32) -> bool {
        match self.command(request_len, 24) {
            Some(RESP_OK) => true,
            _ => {
                self.status.errors += 1;
                false
            }
        }
    }

    fn rect(&mut self, at: u64, width: u32, height: u32) {
        self.rect_at(at, 0, 0, width, height);
    }

    fn rect_at(&mut self, at: u64, x: u32, y: u32, width: u32, height: u32) {
        w32(self.request + at, x);
        w32(self.request + at + 4, y);
        w32(self.request + at + 8, width);
        w32(self.request + at + 12, height);
    }

    fn create(&mut self, id: u32, width: u32, height: u32) -> bool {
        self.begin(CMD_CREATE_2D);
        w32(self.request + 24, id);
        w32(self.request + 28, FORMAT_B8G8R8X8);
        w32(self.request + 32, width);
        w32(self.request + 36, height);
        self.ok(40)
    }

    fn attach(&mut self, id: u32, backing: u64, bytes: u32) -> bool {
        self.begin(CMD_ATTACH);
        w32(self.request + 24, id);
        w32(self.request + 28, 1);
        w64(self.request + 32, backing);
        w32(self.request + 40, bytes);
        self.ok(48)
    }

    fn transfer(&mut self, id: u32, width: u32, height: u32) -> bool {
        self.transfer_rect(id, width, 0, 0, width, height)
    }

    /// TRANSFER_TO_HOST_2D for one rectangle: the offset is where
    /// that rectangle starts in the backing (its first pixel), and
    /// the device walks the backing at the resource's own stride
    /// from there, as the specification states.
    fn transfer_rect(
        &mut self,
        id: u32,
        resource_width: u32,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> bool {
        self.begin(CMD_TRANSFER);
        self.rect_at(24, x, y, width, height);
        w64(
            self.request + 40,
            (y as u64 * resource_width as u64 + x as u64) * 4,
        );
        w32(self.request + 48, id);
        self.ok(56)
    }

    fn set_scanout(&mut self, id: u32, width: u32, height: u32) -> bool {
        self.begin(CMD_SET_SCANOUT);
        self.rect(24, width, height);
        w32(self.request + 40, 0);
        w32(self.request + 44, id);
        self.ok(48)
    }

    fn flush_rect(&mut self, id: u32, r: Rect) -> bool {
        self.begin(CMD_FLUSH);
        self.rect_at(24, r.x, r.y, r.width, r.height);
        w32(self.request + 40, id);
        self.ok(48)
    }

    fn scanout_flush(&mut self, id: u32, width: u32, height: u32) -> bool {
        self.set_scanout(id, width, height)
            && self.flush_rect(
                id,
                Rect {
                    x: 0,
                    y: 0,
                    width,
                    height,
                },
            )
    }

    /// Give scanout 0 back to the desktop resource that last held
    /// it.  The desktop's next flip repaints it whole; until then
    /// the screen shows its last real frame, never a dead program's.
    fn restore_desktop(&mut self) -> bool {
        if self.scanout.take().is_none() {
            return true;
        }
        let (width, height) = (self.status.width, self.status.height);
        self.scanout_flush(self.active as u32 + 1, width, height)
    }

    fn simple(&mut self, kind: u32, id: u32) -> bool {
        self.begin(kind);
        w32(self.request + 24, id);
        self.ok(32)
    }
}

fn setup_queue(device: &Device, frames: &mut Frames, index: u16) -> Option<Queue> {
    let c = device.common;
    w16(c + 22, index);
    let maximum = r16(c + 24);
    if maximum < 8 {
        return None;
    }
    let mut size = 32u16;
    while size > maximum {
        size /= 2;
    }
    let desc = frames.alloc(1)?;
    let avail = frames.alloc(1)?;
    let used = frames.alloc(1)?;
    for page in [desc, avail, used] {
        zero(page, PAGE);
    }
    w16(c + 24, size);
    w16(c + 26, 0xffff); // no MSI-X vector
    let notify_off = r16(c + 30);
    w64(c + 32, desc);
    w64(c + 40, avail);
    w64(c + 48, used);
    w16(c + 28, 1);
    Some(Queue {
        size,
        desc,
        avail,
        used,
        notify_off,
        next_avail: 0,
        last_used: 0,
    })
}

/// Take the device over after paging, before the first desktop
/// frame.  Any failure leaves `GPU` empty and the GOP path in charge.
pub fn init(
    device: Option<Device>,
    vga: Option<VgaDevice>,
    frames: &mut Frames,
    width: i32,
    height: i32,
) {
    SCREEN.0.store(width.max(0) as u32, Ordering::SeqCst);
    SCREEN.1.store(height.max(0) as u32, Ordering::SeqCst);
    let Some(device) = device else {
        // VirtIO-GPU had first claim in discovery; only its absence
        // reaches the Bochs VGA, and only that card's absence or a
        // refused mode leaves the GOP framebuffer in charge.
        match vga {
            Some(vga) => init_vga(vga, frames),
            None => serial::write(b"GPU: no VirtIO-GPU, Bochs VGA, QXL VBE or SVGA II, UEFI GOP framebuffer\n"),
        }
        return;
    };
    if !(320..=4096).contains(&width) || !(200..=4096).contains(&height) {
        return;
    }
    let (width, height) = (width as u32, height as u32);
    let bytes = width as u64 * height as u64 * 4;
    if bytes > 32 * 1024 * 1024 {
        return;
    }
    let c = device.common;
    w8(c + 20, 0);
    let mut reset = false;
    for _ in 0..SPINS {
        if r8(c + 20) == 0 {
            reset = true;
            break;
        }
        core::hint::spin_loop();
    }
    if !reset || r16(c + 18) < 2 {
        serial::write(b"VirtIO-GPU reset or queue count refused; GOP fallback\n");
        return;
    }
    w8(c + 20, STATUS_ACK);
    w8(c + 20, STATUS_ACK | STATUS_DRIVER);
    w32(c, 0);
    let offered_low = r32(c + 4);
    w32(c, 1);
    let offered_high = r32(c + 4);
    if offered_high & FEATURE_VERSION_1_HIGH == 0 {
        w8(c + 20, STATUS_FAILED);
        serial::write(b"VirtIO-GPU is not VirtIO 1.0; GOP fallback\n");
        return;
    }
    // EDID is the only device feature this stage can honour.  VirGL
    // is recorded when offered, never negotiated and never claimed.
    let accepted_low = offered_low & FEATURE_EDID;
    w32(c + 8, 0);
    w32(c + 12, accepted_low);
    w32(c + 8, 1);
    w32(c + 12, FEATURE_VERSION_1_HIGH);
    w16(c + 16, 0xffff);
    w8(c + 20, STATUS_ACK | STATUS_DRIVER | STATUS_FEATURES_OK);
    if r8(c + 20) & STATUS_FEATURES_OK == 0 {
        w8(c + 20, STATUS_FAILED);
        serial::write(b"VirtIO-GPU refused our features; GOP fallback\n");
        return;
    }
    let Some(control) = setup_queue(&device, frames, 0) else {
        return;
    };
    let Some(_cursor) = setup_queue(&device, frames, 1) else {
        return;
    };
    let (Some(request), Some(response), Some(probe)) =
        (frames.alloc(1), frames.alloc(2), frames.alloc(1))
    else {
        return;
    };
    let pages = bytes.div_ceil(PAGE);
    let (Some(backing0), Some(backing1)) = (frames.alloc(pages), frames.alloc(pages)) else {
        return;
    };
    zero(probe, PAGE);
    zero(backing0, pages * PAGE);
    zero(backing1, pages * PAGE);
    // Program backing, reserved now because the frame allocator is
    // a bump allocator: thirteen display-sized slots, or as many
    // as memory spares.  A short pool shrinks the program ABI; it
    // never takes the desktop's display down with it.
    let mut pool = [0u64; MAX_RESOURCES];
    for slot in pool.iter_mut() {
        match frames.alloc(pages) {
            Some(backing) => *slot = backing,
            None => break,
        }
    }
    w8(
        c + 20,
        STATUS_ACK | STATUS_DRIVER | STATUS_FEATURES_OK | STATUS_DRIVER_OK,
    );

    let mut gpu = Gpu {
        device,
        control,
        request,
        response,
        backings: [backing0, backing1],
        active: 1, // first present flips to resource 1
        valid: [false; 2],
        broken: false,
        status: Status {
            present: true,
            bus: device.bus,
            device: device.device,
            function: device.function,
            scanouts: r32(device.config + 8),
            capsets: r32(device.config + 12),
            width,
            height,
            virgl_offered: offered_low & FEATURE_VIRGL != 0,
            pool_resources: pool.iter().filter(|b| **b != 0).count() as u32,
            ..NO_STATUS
        },
        pool,
        pool_bytes: pages * PAGE,
        contexts: [NO_CONTEXT; MAX_CONTEXTS],
        resources: [NO_RESOURCE; MAX_RESOURCES],
        scanout: None,
        screen_locked: false,
        next_generation: 1,
    };
    if gpu.status.scanouts == 0 || gpu.status.scanouts > 16 {
        return;
    }
    gpu.begin(CMD_DISPLAY_INFO);
    if gpu.command(24, 408) != Some(RESP_DISPLAY_INFO) {
        serial::write(b"VirtIO-GPU display info failed; GOP fallback\n");
        return;
    }
    // Scanout 0: rect, enabled, flags.
    if r32(gpu.response + 40) == 0 {
        serial::write(b"VirtIO-GPU scanout 0 disabled; GOP fallback\n");
        return;
    }
    gpu.status.preferred_width = r32(gpu.response + 32);
    gpu.status.preferred_height = r32(gpu.response + 36);

    if accepted_low & FEATURE_EDID != 0 {
        gpu.begin(CMD_EDID);
        w32(gpu.request + 24, 0);
        if gpu.command(32, 24 + 8 + 1024) == Some(RESP_EDID) {
            let size = r32(gpu.response + 24);
            let edid = gpu.response + 32;
            let header = [0u8, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0];
            let valid_header = (0..8).all(|i| r8(edid + i) == header[i as usize]);
            let checksum = (0..128u64).fold(0u8, |s, i| s.wrapping_add(r8(edid + i)));
            if (128..=1024).contains(&size) && size % 128 == 0 && valid_header && checksum == 0 {
                gpu.status.edid_bytes = size;
            }
        }
    }

    let backings = gpu.backings;
    for (i, backing) in backings.iter().enumerate() {
        if !gpu.create(i as u32 + 1, width, height)
            || !gpu.attach(i as u32 + 1, *backing, bytes as u32)
        {
            serial::write(b"VirtIO-GPU desktop resource failed; GOP fallback\n");
            return;
        }
    }
    // Full lifecycle on a third resource, then a refusal the device
    // itself must make: resource 99 was never created.
    if !gpu.create(3, 64, 64)
        || !gpu.attach(3, probe, 64 * 64 * 4)
        || !gpu.transfer(3, 64, 64)
        || !gpu.simple(CMD_DETACH, 3)
        || !gpu.simple(CMD_UNREF, 3)
    {
        serial::write(b"VirtIO-GPU resource lifecycle probe failed; GOP fallback\n");
        return;
    }
    gpu.begin(CMD_TRANSFER);
    gpu.rect(24, 64, 64);
    w32(gpu.request + 48, 99);
    let refusal = gpu.command(56, 24).unwrap_or(0);
    if refusal == RESP_OK || gpu.broken {
        serial::write(b"VirtIO-GPU accepted a missing resource; GOP fallback\n");
        return;
    }
    gpu.status.resources = 2;
    serial::write(b"VirtIO-GPU ready: scanouts=");
    serial::num(gpu.status.scanouts as u64);
    serial::write(b" preferred=");
    serial::num(gpu.status.preferred_width as u64);
    serial::write(b"x");
    serial::num(gpu.status.preferred_height as u64);
    serial::write(b" edid=");
    serial::num(gpu.status.edid_bytes as u64);
    serial::write(b" capsets=");
    serial::num(gpu.status.capsets as u64);
    serial::write(b" virglOffered=");
    serial::num(gpu.status.virgl_offered as u64);
    serial::write(b" resources=2 B8G8R8X8 lifecycle=ok missingResourceError=");
    serial::num(refusal as u64);
    serial::write(b" programPool=");
    serial::num(gpu.status.pool_resources as u64);
    serial::write(b" contexts=2 abi=1\n");
    unsafe { *ptr::addr_of_mut!(GPU) = Some(gpu) };
}

#[derive(Clone, Copy)]
struct Rect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

const MAX_BANDS: usize = 8;

/// Changed bands of `canvas` against one backing, or None for a
/// full frame (too much changed to be worth band commands).
/// Rows are compared two pixels at a time; dirty rows separated
/// by at most eight clean rows share a band, and bands then merge
/// across their smallest gaps until at most MAX_BANDS remain.
/// Every band is clipped to the columns that actually changed in
/// it, so an unchanged pixel is sent only inside a band's box.
fn dirty_bands(
    canvas: &Canvas,
    backing: u64,
    width: u32,
    height: u32,
) -> Option<([Rect; MAX_BANDS], usize)> {
    let src = canvas.pixels as *const u32;
    let old = backing as *const u32;
    let w = width as usize;
    // (y0, y1 exclusive, x0, x1 exclusive)
    let mut bands = [(0u32, 0u32, 0u32, 0u32); 64];
    let mut count = 0usize;
    for y in 0..height {
        let row = y as usize * w;
        let mut first = w;
        let mut last = 0usize;
        let mut x = 0usize;
        while x + 2 <= w {
            let a = unsafe { ptr::read_unaligned(src.add(row + x) as *const u64) };
            let b = unsafe { ptr::read_unaligned(old.add(row + x) as *const u64) };
            if a != b {
                for d in 0..2 {
                    if unsafe { *src.add(row + x + d) != *old.add(row + x + d) } {
                        first = first.min(x + d);
                        last = last.max(x + d + 1);
                    }
                }
            }
            x += 2;
        }
        if x < w && unsafe { *src.add(row + x) != *old.add(row + x) } {
            first = first.min(x);
            last = last.max(x + 1);
        }
        if first >= last {
            continue;
        }
        if count > 0 && y - bands[count - 1].1 <= 8 {
            let band = &mut bands[count - 1];
            band.1 = y + 1;
            band.2 = band.2.min(first as u32);
            band.3 = band.3.max(last as u32);
        } else if count == bands.len() {
            return None;
        } else {
            bands[count] = (y, y + 1, first as u32, last as u32);
            count += 1;
        }
    }
    while count > MAX_BANDS {
        let mut at = 0;
        for i in 1..count - 1 {
            if bands[i + 1].0 - bands[i].1 < bands[at + 1].0 - bands[at].1 {
                at = i;
            }
        }
        bands[at].1 = bands[at + 1].1;
        bands[at].2 = bands[at].2.min(bands[at + 1].2);
        bands[at].3 = bands[at].3.max(bands[at + 1].3);
        bands.copy_within(at + 2..count, at + 1);
        count -= 1;
    }
    let mut out = [Rect {
        x: 0,
        y: 0,
        width: 0,
        height: 0,
    }; MAX_BANDS];
    let mut bytes = 0u64;
    for (slot, &(y0, y1, x0, x1)) in out.iter_mut().zip(&bands[..count]) {
        *slot = Rect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        };
        bytes += (x1 - x0) as u64 * (y1 - y0) as u64 * 4;
    }
    // Bands covering three quarters of the frame cost more
    // commands than the quarter they save; send it whole.
    if bytes >= width as u64 * height as u64 * 3 {
        return None;
    }
    Some((out, count))
}

/// Present one CPU-rendered frame through the GPU flip chain.
/// False means the caller must use the GOP framebuffer instead.
/// While a program resource owns the scanout this stands still and
/// says so by succeeding: the desktop keeps updating and drawing
/// its canvas, it simply does not flip over the program's frame.
pub fn present(canvas: &Canvas) -> bool {
    if locked(|| unsafe { (*ptr::addr_of!(GPU)).is_none() }) {
        return present_vga(canvas);
    }
    let Some((next, backing, width, height, was_valid)) = locked(|| {
        let gpu = (unsafe { (*ptr::addr_of_mut!(GPU)).as_mut() })?;
        if gpu.broken {
            return None;
        }
        if gpu.scanout.is_some() {
            return Some((usize::MAX, 0, 0, 0, false));
        }
        let next = 1 - gpu.active;
        let was_valid = gpu.valid[next];
        // From here the backing may be written; until the device
        // has taken the result it no longer provably matches its
        // host resource, so an aborted present forces a full one.
        gpu.valid[next] = false;
        Some((
            next,
            gpu.backings[next],
            gpu.status.width,
            gpu.status.height,
            was_valid,
        ))
    }) else {
        return false;
    };
    if next == usize::MAX {
        return true;
    }
    // Diff and pixel copy run with interrupts on -- only the
    // desktop ever touches its own backing -- and the command
    // sequence below re-checks the scanout under the lock, in
    // case a program presented while the copy ran.
    let full = Rect {
        x: 0,
        y: 0,
        width,
        height,
    };
    let (bands, count, partial) = if was_valid {
        match dirty_bands(canvas, backing, width, height) {
            Some((bands, count)) => (bands, count, true),
            None => ([full; MAX_BANDS], 1, false),
        }
    } else {
        ([full; MAX_BANDS], 1, false)
    };
    for r in &bands[..count] {
        for y in r.y..r.y + r.height {
            let at = (y * width + r.x) as usize;
            unsafe {
                ptr::copy_nonoverlapping(
                    canvas.pixels.add(at),
                    (backing as *mut u32).add(at),
                    r.width as usize,
                )
            };
        }
    }
    fence(Ordering::SeqCst);
    locked(|| {
        let Some(gpu) = (unsafe { (*ptr::addr_of_mut!(GPU)).as_mut() }) else {
            return false;
        };
        if gpu.broken {
            return false;
        }
        if gpu.scanout.is_some() {
            return true; // backing stays invalid; next frame is full
        }
        let id = next as u32 + 1;
        for r in &bands[..count] {
            if !gpu.transfer_rect(id, width, r.x, r.y, r.width, r.height) {
                gpu.broken = true;
                return false;
            }
        }
        if !gpu.set_scanout(id, width, height) {
            gpu.broken = true;
            return false;
        }
        // An unchanged resource still gets one whole flush: it was
        // not the scanout a moment ago, and the device decides
        // what a scanout change alone repaints.
        let flushed: &[Rect] = if count == 0 { &[full] } else { &bands[..count] };
        for r in flushed {
            if !gpu.flush_rect(id, *r) {
                gpu.broken = true;
                return false;
            }
        }
        gpu.active = next;
        gpu.valid[next] = true;
        gpu.status.presents += 1;
        let bytes: u64 = bands[..count]
            .iter()
            .map(|r| r.width as u64 * r.height as u64 * 4)
            .sum();
        gpu.status.transferred_bytes += bytes;
        gpu.status.last_dirty_bytes = bytes;
        gpu.status.last_bands = count as u32;
        if !partial {
            gpu.status.full_presents += 1;
        } else if count == 0 {
            gpu.status.unchanged_presents += 1;
        } else {
            gpu.status.partial_presents += 1;
            if gpu.status.partial_presents == 1 {
                serial::write(b"VirtIO-GPU first partial present: bands=");
                serial::num(count as u64);
                serial::write(b" dirtyBytes=");
                serial::num(bytes);
                serial::write(b" fullBytes=");
                serial::num(width as u64 * height as u64 * 4);
                serial::write(b"\n");
            }
        }
        if gpu.status.presents == 1 {
            serial::write(b"VirtIO-GPU first frame presented: transfer+scanout+flush resource=1\n");
        }
        true
    })
}

/// Escape, from the desktop's key path: the screen comes back
/// whatever the program is doing.  Its contexts and resources stay
/// alive -- this reclaims the scanout, it does not kill anything.
pub fn reclaim_scanout() -> bool {
    reclaim_scanout_via(b"Escape")
}

/// The same reclaim for a desktop shortcut (Alt+Tab out of a
/// program's whole screen, say), named as what did it.
pub fn reclaim_scanout_via(via: &[u8]) -> bool {
    locked(|| {
        let Some(gpu) = (unsafe { (*ptr::addr_of_mut!(GPU)).as_mut() }) else {
            return false;
        };
        if gpu.scanout.is_none() {
            return false;
        }
        let restored = gpu.restore_desktop();
        serial::write(b"gpu: scanout reclaimed by ");
        serial::write(via);
        serial::write(b", desktop restored=");
        serial::num(restored as u64);
        serial::write(b"\n");
        true
    })
}

/// Whether a program's frame is the whole screen right now.  The
/// screenshot asks, because the desktop canvas behind such a frame
/// is not what the user is looking at and must not be saved as if
/// it were.
pub fn program_owns_scanout() -> bool {
    locked(|| unsafe { (*ptr::addr_of!(GPU)).as_ref() }.is_some_and(|g| g.scanout.is_some()))
}

/// The lock screen outranks every program: locking takes the
/// scanout back at once, and no present is accepted while locked,
/// so a program behind the lock can neither show itself nor read
/// the screen it lost.
pub fn set_screen_locked(locked_screen: bool) {
    locked(|| {
        if let Some(gpu) = unsafe { (*ptr::addr_of_mut!(GPU)).as_mut() } {
            gpu.screen_locked = locked_screen;
            if locked_screen && gpu.scanout.is_some() {
                let restored = gpu.restore_desktop();
                serial::write(b"gpu: scanout reclaimed by the lock screen, restored=");
                serial::num(restored as u64);
                serial::write(b"\n");
            }
        }
    })
}

/// Close everything one program holds: scanout back first if
/// it held it, then detach and unreference its resources, then
/// its contexts.  Called on exit, on a crash, on `kill exe` and
/// before a new load in the same slot, so a handle can never
/// cross programs and the device never keeps a dead process's
/// resources.  The other program's contexts, resources and
/// scanout are not touched.
pub fn close_process(owner: usize) {
    locked(|| {
        let Some(gpu) = (unsafe { (*ptr::addr_of_mut!(GPU)).as_mut() }) else {
            return;
        };
        let contexts = gpu.contexts.iter()
            .filter(|c| c.used && c.owner == owner).count();
        let resources = gpu.resources.iter()
            .filter(|r| r.used && gpu.contexts[r.context].owner == owner)
            .count();
        if contexts == 0 && resources == 0 {
            return;
        }
        let had_scanout = gpu.scanout.is_some_and(|slot| {
            gpu.contexts[gpu.resources[slot].context].owner == owner
        });
        let restored = if had_scanout { gpu.restore_desktop() } else { true };
        for slot in 0..MAX_RESOURCES {
            if gpu.resources[slot].used
                && gpu.contexts[gpu.resources[slot].context].owner == owner
            {
                gpu.destroy_resource(slot);
            }
        }
        for context in gpu.contexts.iter_mut() {
            if context.used && context.owner == owner {
                *context = NO_CONTEXT;
            }
        }
        serial::write(b"gpu: process cleanup owner=");
        serial::num(owner as u64);
        serial::write(b" contexts=");
        serial::num(contexts as u64);
        serial::write(b" resources=");
        serial::num(resources as u64);
        serial::write(b" scanoutWasProgram=");
        serial::num(had_scanout as u64);
        serial::write(b" desktopRestored=");
        serial::num(restored as u64);
        serial::write(b"\n");
    })
}

// ---- the native program ABI (system call 9) -----------------------------------
//
// One operation and a twelve-word argument block the caller owns,
// exactly the shape the Win32 call already uses.  `main.rs` copies
// the block in and lends this file three doors into the caller's
// pages -- read, write, and a whole-range check -- so no pointer is
// ever touched here that the process's own regions did not allow.
// Returns a handle or zero, or one of the ERR_ values above.

fn handle(kind: u64, generation: u32, slot: usize) -> i64 {
    ((kind << 48) | ((generation as u64) << 8) | (slot as u64 + 1)) as i64
}

impl Gpu {
    fn generation(&mut self) -> u32 {
        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        generation
    }

    fn context(&self, owner: usize, value: u64) -> Option<usize> {
        if value >> 48 != 1 {
            return None;
        }
        let slot = (value & 0xff).checked_sub(1)? as usize;
        let context = *self.contexts.get(slot)?;
        (context.used && context.owner == owner
            && context.generation == (value >> 8) as u32).then_some(slot)
    }

    fn resource(&self, context: usize, value: u64) -> Option<usize> {
        if value >> 48 != 2 {
            return None;
        }
        let slot = (value & 0xff).checked_sub(1)? as usize;
        let resource = *self.resources.get(slot)?;
        (resource.used && resource.context == context && resource.generation == (value >> 8) as u32)
            .then_some(slot)
    }

    fn destroy_resource(&mut self, slot: usize) -> bool {
        if self.scanout == Some(slot) {
            self.restore_desktop();
        }
        let id = FIRST_PROGRAM_ID + slot as u32;
        let ok = self.simple(CMD_DETACH, id) && self.simple(CMD_UNREF, id);
        self.resources[slot] = NO_RESOURCE;
        ok
    }
}

pub fn user_call(
    owner: usize,
    operation: u64,
    a: &[u64; 12],
    read: &dyn Fn(u64, &mut [u8]) -> bool,
    write: &dyn Fn(u64, &[u8]) -> bool,
    range_ok: &dyn Fn(u64, u64) -> bool,
) -> i64 {
    locked(|| {
        let Some(gpu) = (unsafe { (*ptr::addr_of_mut!(GPU)).as_mut() }) else {
            return ERR_NO_DEVICE;
        };
        if gpu.broken {
            return ERR_DEVICE;
        }
        match operation {
            OP_QUERY => {
                // Sixteen words of fact, in flow_gpu.h order.  The
                // VirGL fields are the device's own answer, not a
                // hope: capsets from its config, the feature bit it
                // offered at negotiation.
                let info: [u32; 16] = [
                    gpu.status.width,
                    gpu.status.height,
                    FORMAT_B8G8R8X8,
                    MAX_CONTEXTS as u32,
                    gpu.status.pool_resources,
                    MAX_DIMENSION as u32,
                    MAX_DIMENSION as u32,
                    (gpu.pool_bytes / 4) as u32,
                    gpu.status.capsets,
                    gpu.status.virgl_offered as u32,
                    gpu.contexts.iter()
                        .filter(|c| c.used && c.owner == owner).count() as u32,
                    gpu.resources.iter()
                        .filter(|r| r.used
                            && gpu.contexts[r.context].owner == owner)
                        .count() as u32,
                    gpu.scanout.is_some_and(|slot| {
                        gpu.contexts[gpu.resources[slot].context].owner == owner
                    }) as u32,
                    gpu.status.scanouts,
                    MAX_UPLOAD as u32,
                    ABI_VERSION,
                ];
                let mut bytes = [0u8; 64];
                for (i, value) in info.iter().enumerate() {
                    bytes[i * 4..i * 4 + 4].copy_from_slice(&value.to_le_bytes());
                }
                if write(a[0], &bytes) {
                    0
                } else {
                    ERR_BAD_POINTER
                }
            }
            OP_OPEN => {
                let Some(slot) = gpu.contexts.iter().position(|c| !c.used) else {
                    return ERR_NO_SPACE;
                };
                let generation = gpu.generation();
                gpu.contexts[slot] = Context {
                    used: true,
                    generation,
                    owner,
                };
                serial::write(b"gpu: program context opened slot=");
                serial::num(slot as u64);
                serial::write(b"\n");
                handle(1, generation, slot)
            }
            OP_CLOSE => {
                let Some(context) = gpu.context(owner, a[0]) else {
                    return ERR_BAD_HANDLE;
                };
                let mut ok = true;
                for slot in 0..MAX_RESOURCES {
                    if gpu.resources[slot].used && gpu.resources[slot].context == context {
                        ok &= gpu.destroy_resource(slot);
                    }
                }
                gpu.contexts[context] = NO_CONTEXT;
                if ok {
                    0
                } else {
                    ERR_DEVICE
                }
            }
            OP_CREATE => {
                let Some(context) = gpu.context(owner, a[0]) else {
                    return ERR_BAD_HANDLE;
                };
                let (width, height, format) = (a[1], a[2], a[3]);
                if format != FORMAT_B8G8R8X8 as u64 {
                    return ERR_UNSUPPORTED;
                }
                if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
                    return ERR_INVALID;
                }
                if width * height * 4 > gpu.pool_bytes {
                    return ERR_NO_SPACE;
                }
                let Some(slot) =
                    (0..MAX_RESOURCES).find(|&s| gpu.pool[s] != 0 && !gpu.resources[s].used)
                else {
                    return ERR_NO_SPACE;
                };
                let (width, height) = (width as u32, height as u32);
                let bytes = width as u64 * height as u64 * 4;
                zero(gpu.pool[slot], bytes);
                let id = FIRST_PROGRAM_ID + slot as u32;
                if !gpu.create(id, width, height) {
                    return ERR_DEVICE;
                }
                if !gpu.attach(id, gpu.pool[slot], bytes as u32) {
                    gpu.simple(CMD_UNREF, id);
                    return ERR_DEVICE;
                }
                let generation = gpu.generation();
                gpu.resources[slot] = Resource {
                    used: true,
                    context,
                    generation,
                    width,
                    height,
                };
                serial::write(b"gpu: program resource id=");
                serial::num(id as u64);
                serial::write(b" ");
                serial::num(width as u64);
                serial::write(b"x");
                serial::num(height as u64);
                serial::write(b" context=");
                serial::num(context as u64);
                serial::write(b"\n");
                handle(2, generation, slot)
            }
            OP_UPLOAD => {
                let Some(context) = gpu.context(owner, a[0]) else {
                    return ERR_BAD_HANDLE;
                };
                let Some(slot) = gpu.resource(context, a[1]) else {
                    return ERR_BAD_HANDLE;
                };
                let resource = gpu.resources[slot];
                let (ptr_at, len, x, y, width, height, stride) =
                    (a[2], a[3], a[4], a[5], a[6], a[7], a[8]);
                if width == 0
                    || height == 0
                    || x.checked_add(width)
                        .is_none_or(|e| e > resource.width as u64)
                    || y.checked_add(height)
                        .is_none_or(|e| e > resource.height as u64)
                    || stride < width * 4
                    || stride > MAX_UPLOAD
                    || len > MAX_UPLOAD
                    || len < (height - 1) * stride + width * 4
                {
                    return ERR_INVALID;
                }
                // The whole declared buffer, in the caller's own
                // pages, before one pixel moves: a rectangle that
                // walks off its buffer or into the kernel is a
                // refusal, never a partial upload.
                if !range_ok(ptr_at, len) {
                    return ERR_BAD_POINTER;
                }
                for row in 0..height {
                    let at = gpu.pool[slot] + ((y + row) * resource.width as u64 + x) * 4;
                    let line = unsafe {
                        core::slice::from_raw_parts_mut(at as *mut u8, (width * 4) as usize)
                    };
                    if !read(ptr_at + row * stride, line) {
                        return ERR_BAD_POINTER;
                    }
                }
                fence(Ordering::SeqCst);
                let id = FIRST_PROGRAM_ID + slot as u32;
                if !gpu.transfer_rect(
                    id,
                    resource.width,
                    x as u32,
                    y as u32,
                    width as u32,
                    height as u32,
                ) {
                    return ERR_DEVICE;
                }
                gpu.status.program_uploads += 1;
                0
            }
            OP_PRESENT => {
                let Some(context) = gpu.context(owner, a[0]) else {
                    return ERR_BAD_HANDLE;
                };
                let Some(slot) = gpu.resource(context, a[1]) else {
                    return ERR_BAD_HANDLE;
                };
                if gpu.screen_locked {
                    return ERR_LOCKED;
                }
                // One scanout: a frame already showing for the
                // other program is not stolen; this present is
                // refused until that program releases it or ends.
                if gpu.scanout.is_some_and(|held| {
                    gpu.contexts[gpu.resources[held].context].owner != owner
                }) {
                    return ERR_LOCKED;
                }
                let resource = gpu.resources[slot];
                if resource.width != gpu.status.width || resource.height != gpu.status.height {
                    // VirtIO 2D cannot blit or scale, so a frame is
                    // the display's size or it is not a frame.
                    return ERR_NOT_PRESENTABLE;
                }
                let id = FIRST_PROGRAM_ID + slot as u32;
                if !gpu.scanout_flush(id, resource.width, resource.height) {
                    return ERR_DEVICE;
                }
                gpu.scanout = Some(slot);
                gpu.status.program_presents += 1;
                serial::write(b"gpu: program resource id=");
                serial::num(id as u64);
                serial::write(b" presented on scanout 0, presents=");
                serial::num(gpu.status.program_presents);
                serial::write(b" uploads=");
                serial::num(gpu.status.program_uploads);
                serial::write(b"\n");
                0
            }
            OP_RELEASE => {
                let Some(context) = gpu.context(owner, a[0]) else {
                    return ERR_BAD_HANDLE;
                };
                let Some(slot) = gpu.scanout else {
                    return ERR_INVALID;
                };
                if gpu.resources[slot].context != context {
                    return ERR_BAD_HANDLE;
                }
                if gpu.restore_desktop() {
                    serial::write(b"gpu: program released the scanout\n");
                    0
                } else {
                    ERR_DEVICE
                }
            }
            OP_DESTROY => {
                let Some(context) = gpu.context(owner, a[0]) else {
                    return ERR_BAD_HANDLE;
                };
                let Some(slot) = gpu.resource(context, a[1]) else {
                    return ERR_BAD_HANDLE;
                };
                if gpu.destroy_resource(slot) {
                    0
                } else {
                    ERR_DEVICE
                }
            }
            _ => ERR_INVALID,
        }
    })
}

// ---- kernel-internal clear and copy, for directx.rs only --------------------
//
// VirtIO 2D has no blit, fill or readback command, so these are
// honest about what they are: the kernel CPU fills or copies the
// guest backing it already owns for the program's resources, then
// the device is given a real TRANSFER_TO_HOST_2D for exactly the
// rectangle that changed.  That is the bounded Direct3D clear/copy
// semantics over real host resources, not GPU acceleration and not
// 3D.  Handles, ownership and every bound are checked again here,
// under the same queue lock, whatever the caller already proved;
// these doors are not part of the native system call 9 ABI.

pub fn clear_program_resource(owner: usize, context: u64, resource: u64, pixel: u32) -> i64 {
    locked(|| {
        let Some(gpu) = (unsafe { (*ptr::addr_of_mut!(GPU)).as_mut() }) else {
            return ERR_NO_DEVICE;
        };
        if gpu.broken {
            return ERR_DEVICE;
        }
        let Some(context) = gpu.context(owner, context) else {
            return ERR_BAD_HANDLE;
        };
        let Some(slot) = gpu.resource(context, resource) else {
            return ERR_BAD_HANDLE;
        };
        let resource = gpu.resources[slot];
        let pixels = resource.width as usize * resource.height as usize;
        let backing =
            unsafe { core::slice::from_raw_parts_mut(gpu.pool[slot] as *mut u32, pixels) };
        backing.fill(pixel);
        fence(Ordering::SeqCst);
        if gpu.transfer(
            FIRST_PROGRAM_ID + slot as u32,
            resource.width,
            resource.height,
        ) {
            0
        } else {
            ERR_DEVICE
        }
    })
}

#[allow(clippy::too_many_arguments)]
pub fn copy_program_resource(
    owner: usize,
    context: u64,
    destination: u64,
    source: u64,
    dst_x: u32,
    dst_y: u32,
    src_x: u32,
    src_y: u32,
    width: u32,
    height: u32,
) -> i64 {
    locked(|| {
        let Some(gpu) = (unsafe { (*ptr::addr_of_mut!(GPU)).as_mut() }) else {
            return ERR_NO_DEVICE;
        };
        if gpu.broken {
            return ERR_DEVICE;
        }
        let Some(context) = gpu.context(owner, context) else {
            return ERR_BAD_HANDLE;
        };
        let (Some(dst), Some(src)) = (
            gpu.resource(context, destination),
            gpu.resource(context, source),
        ) else {
            return ERR_BAD_HANDLE;
        };
        let (to, from) = (gpu.resources[dst], gpu.resources[src]);
        if dst == src
            || width == 0
            || height == 0
            || src_x.checked_add(width).is_none_or(|e| e > from.width)
            || src_y.checked_add(height).is_none_or(|e| e > from.height)
            || dst_x.checked_add(width).is_none_or(|e| e > to.width)
            || dst_y.checked_add(height).is_none_or(|e| e > to.height)
        {
            return ERR_INVALID;
        }
        for row in 0..height as u64 {
            let at = gpu.pool[src] + ((src_y as u64 + row) * from.width as u64 + src_x as u64) * 4;
            let into = gpu.pool[dst] + ((dst_y as u64 + row) * to.width as u64 + dst_x as u64) * 4;
            unsafe {
                ptr::copy_nonoverlapping(at as *const u8, into as *mut u8, width as usize * 4)
            };
        }
        fence(Ordering::SeqCst);
        if gpu.transfer_rect(
            FIRST_PROGRAM_ID + dst as u32,
            to.width,
            dst_x,
            dst_y,
            width,
            height,
        ) {
            0
        } else {
            ERR_DEVICE
        }
    })
}

/// One checked visit to a program resource's guest backing, for
/// directx.rs Map/Unmap only.  The visitor copies the whole bounded
/// slice in or out and says whether it did; a writable visit that
/// succeeded is followed by a real transfer of the whole resource,
/// and a failed one transfers nothing.  VirtIO 2D has no readback
/// command, so this backing -- which every upload, clear and copy
/// here already went through -- is the resource's pixels, honestly
/// named: not a device readback of GPU-rendered work, because no
/// GPU rendering exists here.
pub fn visit_program_resource(
    owner: usize,
    context: u64,
    resource: u64,
    flush: bool,
    visit: &dyn Fn(&mut [u8]) -> bool,
) -> i64 {
    locked(|| {
        let Some(gpu) = (unsafe { (*ptr::addr_of_mut!(GPU)).as_mut() }) else {
            return ERR_NO_DEVICE;
        };
        if gpu.broken {
            return ERR_DEVICE;
        }
        let Some(context) = gpu.context(owner, context) else {
            return ERR_BAD_HANDLE;
        };
        let Some(slot) = gpu.resource(context, resource) else {
            return ERR_BAD_HANDLE;
        };
        let resource = gpu.resources[slot];
        let bytes = resource.width as usize * resource.height as usize * 4;
        let backing = unsafe { core::slice::from_raw_parts_mut(gpu.pool[slot] as *mut u8, bytes) };
        if !visit(backing) {
            return ERR_INVALID;
        }
        fence(Ordering::SeqCst);
        if !flush
            || gpu.transfer(
                FIRST_PROGRAM_ID + slot as u32,
                resource.width,
                resource.height,
            )
        {
            0
        } else {
            ERR_DEVICE
        }
    })
}

/// The draw door: like visit_program_resource, but the visitor
/// answers the one rectangle it actually changed (x, y, width,
/// height), or none when it changed nothing.  The device then
/// gets a real TRANSFER_TO_HOST_2D for exactly that rectangle --
/// a small draw no longer re-sends the whole target, and an empty
/// draw sends nothing at all.  The rectangle is proved inside the
/// resource here, whatever the caller already proved.  This saves
/// device transfer bytes only; the rasterizing is still CPU work
/// in the backing, and no speed of real hardware is claimed.
pub fn visit_program_resource_dirty(
    owner: usize,
    context: u64,
    resource: u64,
    visit: &dyn Fn(&mut [u8]) -> Option<[u32; 4]>,
) -> i64 {
    locked(|| {
        let Some(gpu) = (unsafe { (*ptr::addr_of_mut!(GPU)).as_mut() }) else {
            return ERR_NO_DEVICE;
        };
        if gpu.broken {
            return ERR_DEVICE;
        }
        let Some(context) = gpu.context(owner, context) else {
            return ERR_BAD_HANDLE;
        };
        let Some(slot) = gpu.resource(context, resource) else {
            return ERR_BAD_HANDLE;
        };
        let resource = gpu.resources[slot];
        let bytes = resource.width as usize * resource.height as usize * 4;
        let backing = unsafe { core::slice::from_raw_parts_mut(gpu.pool[slot] as *mut u8, bytes) };
        let Some([x, y, width, height]) = visit(backing) else {
            return 0; // nothing changed, nothing transferred
        };
        if width == 0
            || height == 0
            || x.checked_add(width).is_none_or(|e| e > resource.width)
            || y.checked_add(height).is_none_or(|e| e > resource.height)
        {
            return ERR_INVALID;
        }
        fence(Ordering::SeqCst);
        if gpu.transfer_rect(FIRST_PROGRAM_ID + slot as u32, resource.width, x, y, width, height)
        {
            0
        } else {
            ERR_DEVICE
        }
    })
}

/// The MRT draw door: one checked visit to several program
/// resources' guest backings at once, all the same size, so the
/// software rasterizer can write every bound render target in
/// the same pixel pass -- depth, stencil, discard and the pixel
/// program run once, and each target then blends against its own
/// old pixels.  The visitor answers the one rectangle it changed
/// (the targets share dimensions, so they share the rectangle);
/// every target gets a real TRANSFER_TO_HOST_2D for exactly that
/// rectangle, and a draw that changed nothing transfers nothing.
/// Duplicate resources, mixed sizes and more than eight targets
/// are refused before the visitor runs.
pub fn visit_program_resources_dirty(
    owner: usize,
    context: u64,
    resources: &[u64],
    visit: &dyn Fn(&mut [&mut [u8]]) -> Option<[u32; 4]>,
) -> i64 {
    locked(|| {
        let Some(gpu) = (unsafe { (*ptr::addr_of_mut!(GPU)).as_mut() }) else {
            return ERR_NO_DEVICE;
        };
        if gpu.broken {
            return ERR_DEVICE;
        }
        let Some(context) = gpu.context(owner, context) else {
            return ERR_BAD_HANDLE;
        };
        if resources.is_empty() || resources.len() > 8 {
            return ERR_INVALID;
        }
        let mut slots = [usize::MAX; 8];
        let (mut width, mut height) = (0u32, 0u32);
        for (i, &resource) in resources.iter().enumerate() {
            let Some(slot) = gpu.resource(context, resource) else {
                return ERR_BAD_HANDLE;
            };
            if slots[..i].contains(&slot) {
                return ERR_INVALID;
            }
            let shape = gpu.resources[slot];
            if i == 0 {
                (width, height) = (shape.width, shape.height);
            } else if shape.width != width || shape.height != height {
                return ERR_INVALID;
            }
            slots[i] = slot;
        }
        let bytes = width as usize * height as usize * 4;
        let mut slices: [&mut [u8]; 8] = core::array::from_fn(|_| -> &mut [u8] { &mut [] });
        for (i, &slot) in slots[..resources.len()].iter().enumerate() {
            slices[i] =
                unsafe { core::slice::from_raw_parts_mut(gpu.pool[slot] as *mut u8, bytes) };
        }
        let Some([x, y, rect_w, rect_h]) = visit(&mut slices[..resources.len()]) else {
            return 0; // nothing changed, nothing transferred
        };
        if rect_w == 0
            || rect_h == 0
            || x.checked_add(rect_w).is_none_or(|e| e > width)
            || y.checked_add(rect_h).is_none_or(|e| e > height)
        {
            return ERR_INVALID;
        }
        fence(Ordering::SeqCst);
        for &slot in &slots[..resources.len()] {
            if !gpu.transfer_rect(
                FIRST_PROGRAM_ID + slot as u32,
                width,
                x,
                y,
                rect_w,
                rect_h,
            ) {
                return ERR_DEVICE;
            }
        }
        0
    })
}

/// The compute door: one checked visit to several program
/// resources' guest backings at once, mixed sizes allowed, so a
/// Dispatch can load and store typed textures beside its
/// buffers.  The visitor answers which backings it changed;
/// each changed one gets a real TRANSFER_TO_HOST_2D for its
/// whole rectangle.  Duplicate resources and more than eight
/// are refused before the visitor runs.
pub fn visit_program_textures(
    owner: usize,
    context: u64,
    resources: &[u64],
    visit: &dyn Fn(&mut [&mut [u8]]) -> [bool; 8],
) -> i64 {
    locked(|| {
        let Some(gpu) = (unsafe { (*ptr::addr_of_mut!(GPU)).as_mut() }) else {
            return ERR_NO_DEVICE;
        };
        if gpu.broken {
            return ERR_DEVICE;
        }
        let Some(context) = gpu.context(owner, context) else {
            return ERR_BAD_HANDLE;
        };
        if resources.is_empty() || resources.len() > 8 {
            return ERR_INVALID;
        }
        let mut slots = [usize::MAX; 8];
        let mut shapes = [(0u32, 0u32); 8];
        for (i, &resource) in resources.iter().enumerate() {
            let Some(slot) = gpu.resource(context, resource) else {
                return ERR_BAD_HANDLE;
            };
            if slots[..i].contains(&slot) {
                return ERR_INVALID;
            }
            slots[i] = slot;
            shapes[i] = (gpu.resources[slot].width, gpu.resources[slot].height);
        }
        let mut slices: [&mut [u8]; 8] = core::array::from_fn(|_| -> &mut [u8] { &mut [] });
        for (i, &slot) in slots[..resources.len()].iter().enumerate() {
            let bytes = shapes[i].0 as usize * shapes[i].1 as usize * 4;
            slices[i] =
                unsafe { core::slice::from_raw_parts_mut(gpu.pool[slot] as *mut u8, bytes) };
        }
        let dirty = visit(&mut slices[..resources.len()]);
        fence(Ordering::SeqCst);
        for (i, &slot) in slots[..resources.len()].iter().enumerate() {
            if dirty[i]
                && !gpu.transfer_rect(
                    FIRST_PROGRAM_ID + slot as u32,
                    shapes[i].0,
                    0,
                    0,
                    shapes[i].0,
                    shapes[i].1,
                )
            {
                return ERR_DEVICE;
            }
        }
        0
    })
}

// ---- Bochs / QEMU std VGA (VBE/dispi), the second display driver --------------
//
// Original code from the public Bochs VBE extensions description:
// two 16-bit I/O ports (index 0x1ce, data 0x1cf), registers ID,
// XRES, YRES, BPP, ENABLE, BANK, VIRT_WIDTH, VIRT_HEIGHT, X/Y
// offset and VIDEO_MEMORY_64K, GETCAPS for the device's own limits,
// and the linear framebuffer in PCI BAR0.  Two exact PCI
// identities with display class 0300 are claimed, each named as
// itself: Bochs/QEMU std VGA 1234:1111, and (phase 36) the QEMU
// QXL VGA-compatible card 1b36:0100 in its documented VBE/dispi
// compatibility mode, whose BAR0 is its VRAM.  That is NOT the
// native QXL protocol: no QXL RAM header, command or cursor rings,
// surfaces, SPICE or 2D acceleration are touched, and the card is
// never called accelerated.  A Cirrus or any other card that
// happens to answer some of the same ports stays on GOP.  There is no acceleration of any
// kind here: the CPU renderer fills the canvas and the CPU copies
// it into the LFB -- whole for the first frame, then only changed
// bands against a dedicated kernel shadow (never read back from
// the write-combining LFB, which would be slow and is not a
// promise the card makes).  No contexts, resources, program ABI or
// DirectX stand on this card; those still answer NO_DEVICE /
// UNSUPPORTED, because a scanout is not a GPU command stream.

const VGA_VENDOR: u32 = 0x1234;
const VGA_DEVICE: u32 = 0x1111;
const QXL_VENDOR: u32 = 0x1b36;
const QXL_DEVICE: u32 = 0x0100;
const SVGA_VENDOR: u32 = 0x15ad;
const SVGA_DEVICE: u32 = 0x0405;
const DISPI_INDEX: u16 = 0x01ce;
const DISPI_DATA: u16 = 0x01cf;
const REG_ID: u16 = 0;
const REG_XRES: u16 = 1;
const REG_YRES: u16 = 2;
const REG_BPP: u16 = 3;
const REG_ENABLE: u16 = 4;
const REG_BANK: u16 = 5;
const REG_VIRT_WIDTH: u16 = 6;
const REG_VIRT_HEIGHT: u16 = 7;
const REG_X_OFFSET: u16 = 8;
const REG_Y_OFFSET: u16 = 9;
const REG_VIDEO_MEMORY_64K: u16 = 0x0a;
const ENABLE_ON: u16 = 0x01;
const ENABLE_GETCAPS: u16 = 0x02;
const ENABLE_LFB: u16 = 0x40;
const ENABLE_NOCLEAR: u16 = 0x80;

fn dispi_read(register: u16) -> u16 {
    unsafe {
        io::outw(DISPI_INDEX, register);
        io::inw(DISPI_DATA)
    }
}

fn dispi_write(register: u16, value: u16) {
    unsafe {
        io::outw(DISPI_INDEX, register);
        io::outw(DISPI_DATA, value);
    }
}

#[derive(Clone, Copy)]
pub struct VgaDevice {
    /// The one window paging must add, write-combining like the GOP
    /// framebuffer, when the LFB is not already inside that mapping.
    /// Exactly the desktop frame's pages, never all of VRAM.
    pub map_window: Option<(u64, u64)>,
    bus: u8,
    device: u8,
    function: u8,
    revision: u8,
    vbe_id: u16,
    vram: u64,
    lfb: u64,
    bar_bytes: u64,
    width: u32,
    height: u32,
    kind: u8,
    /// SVGA I/O base; zero for the dispi cards.
    io_base: u16,
}

#[derive(Clone, Copy)]
pub struct VgaStatus {
    pub present: bool,
    /// 0 Bochs, 1 QXL VBE compat, 2 VMware SVGA II.
    pub kind: u8,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub revision: u8,
    pub vbe_id: u16,
    pub vram: u64,
    pub bar_bytes: u64,
    pub lfb: u64,
    pub max_width: u32,
    pub max_height: u32,
    pub max_bpp: u32,
    pub width: u32,
    pub height: u32,
    pub presents: u64,
    pub full_presents: u64,
    pub partial_presents: u64,
    pub unchanged_presents: u64,
    /// Bytes written to the LFB itself.  The shadow refresh of the
    /// same bands is ordinary RAM and is not counted here.
    pub copied_bytes: u64,
    pub last_dirty_bytes: u64,
    pub last_bands: u32,
    /// Dedicated kernel shadow of the LFB, or 0 when the frame
    /// allocator could not spare one (then every frame is full).
    pub shadow: u64,
    /// Whether the shadow provably matches the LFB right now.
    shadow_valid: bool,
}

const NO_VGA: VgaStatus = VgaStatus {
    present: false,
    kind: 0,
    bus: 0,
    device: 0,
    function: 0,
    revision: 0,
    vbe_id: 0,
    vram: 0,
    bar_bytes: 0,
    lfb: 0,
    max_width: 0,
    max_height: 0,
    max_bpp: 0,
    width: 0,
    height: 0,
    presents: 0,
    full_presents: 0,
    partial_presents: 0,
    unchanged_presents: 0,
    copied_bytes: 0,
    last_dirty_bytes: 0,
    last_bands: 0,
    shadow: 0,
    shadow_valid: false,
};

static mut VGA: Option<VgaStatus> = None;

pub fn vga_status() -> VgaStatus {
    locked(|| unsafe { (*ptr::addr_of!(VGA)).unwrap_or(NO_VGA) })
}

pub fn vga_name(kind: u8) -> &'static str {
    match kind { 1 => "QXL VBE", 2 => "VMware SVGA II", _ => "Bochs VGA" }
}

// VMware SVGA II (15ad:0405), original code from the public device
// register description: an index/value pair of 32-bit I/O ports in
// BAR0 (port offsets 0 and 1), register 0 answering the
// 0x90000002 version id, limits, VRAM and framebuffer offset read
// from the device, and the linear framebuffer in BAR1.  Mode set
// and CPU dirty-band copies only: no FIFO command ring, no 2D or
// 3D acceleration, no cursor, no screens or surfaces, and no
// program ABI or DirectX on this card either.
const SVGA_ID: u32 = 0x9000_0002;
fn svga_read(base: u16, register: u32) -> u32 {
    unsafe { io::outl(base, register); io::inl(base + 1) }
}
fn svga_write(base: u16, register: u32, value: u32) {
    unsafe { io::outl(base, register); io::outl(base + 1, value); }
}

/// Base and size of a memory BAR, sized the PCI way (all ones in,
/// mask out) with memory decode off for exactly that moment and
/// every original value put back before it goes on again.
fn bar_memory(bus: u8, device: u8, function: u8, bar: u8) -> Option<(u64, u64)> {
    let offset = 0x10 + bar * 4;
    let low = pci_read(bus, device, function, offset);
    if low & 1 != 0 {
        return None; // an I/O BAR is not a framebuffer
    }
    let wide = match (low >> 1) & 3 {
        0 => false,
        2 if bar < 5 => true,
        _ => return None,
    };
    let high = if wide {
        pci_read(bus, device, function, offset + 4)
    } else {
        0
    };
    let command = pci_read(bus, device, function, 0x04);
    pci_write(bus, device, function, 0x04, command & !(1 << 1));
    pci_write(bus, device, function, offset, 0xffff_ffff);
    if wide {
        pci_write(bus, device, function, offset + 4, 0xffff_ffff);
    }
    let mask_low = pci_read(bus, device, function, offset);
    let mask_high = if wide {
        pci_read(bus, device, function, offset + 4)
    } else {
        0
    };
    pci_write(bus, device, function, offset, low);
    if wide {
        pci_write(bus, device, function, offset + 4, high);
    }
    pci_write(bus, device, function, 0x04, command);
    let base = ((high as u64) << 32) | (low & !0xf) as u64;
    // A 32-bit BAR's mask is inverted in 32 bits, or the high half
    // nobody implemented would invent a window exabytes wide.
    let mask = if wide {
        ((mask_high as u64) << 32) | (mask_low & !0xf) as u64
    } else {
        ((mask_low & !0xf) as u64) | 0xffff_ffff_0000_0000
    };
    if base == 0 || mask == 0 {
        return None;
    }
    let bytes = (!mask).checked_add(1)?;
    // A real BAR is a power of two, at least a page, and the base
    // firmware assigned is aligned to it; anything else is not a
    // window this kernel will map.
    if bytes < PAGE || !bytes.is_power_of_two() || base % bytes.min(1 << 20) != 0 {
        return None;
    }
    base.checked_add(bytes)?;
    Some((base, bytes))
}

/// Scan PCI before paging, only when no VirtIO-GPU was found.  The
/// VBE ID and VRAM registers are read (nothing is reprogrammed yet),
/// BAR0 is sized, and the desktop frame is checked against VRAM,
/// the BAR and the GOP mapping with checked arithmetic throughout.
/// The GOP framebuffer is mapped write-combining before any MMIO,
/// so an LFB already inside it needs no second mapping -- remapping
/// it uncached would only slow every frame down -- a disjoint LFB
/// gets exactly the frame's pages on the same terms, and a partial
/// overlap is refused outright rather than mapped half and half.
pub fn discover_vga(width: i32, height: i32, gop_base: u64, gop_bytes: u64) -> Option<VgaDevice> {
    if !(320..=4096).contains(&width) || !(200..=4096).contains(&height) {
        return None;
    }
    let (width, height) = (width as u32, height as u32);
    let frame = (width as u64).checked_mul(height as u64)?.checked_mul(4)?;
    for bus in 0..=255u16 {
        for device in 0..32u8 {
            if pci_read(bus as u8, device, 0, 0) & 0xffff == 0xffff {
                continue;
            }
            let header = (pci_read(bus as u8, device, 0, 0x0c) >> 16) as u8;
            let functions = if header & 0x80 != 0 { 8 } else { 1 };
            for function in 0..functions {
                let (bus, id) = (bus as u8, pci_read(bus as u8, device, function, 0));
                let kind = if id & 0xffff == QXL_VENDOR && id >> 16 == QXL_DEVICE { 1 }
                    else if id & 0xffff == SVGA_VENDOR && id >> 16 == SVGA_DEVICE { 2 }
                    else if id & 0xffff == VGA_VENDOR && id >> 16 == VGA_DEVICE { 0 }
                    else { continue };
                let class = pci_read(bus, device, function, 0x08);
                if class >> 16 != 0x0300
                    || (pci_read(bus, device, function, 0x0c) >> 16) as u8 & 0x7f != 0
                {
                    serial::write(b"Bochs VGA identity with an unexpected class, skipped\n");
                    continue;
                }
                // I/O and memory space on, legacy interrupt off, no
                // bus mastering: this card never DMAs for us.
                let command = pci_read(bus, device, function, 0x04) & 0xffff;
                pci_write(
                    bus,
                    device,
                    function,
                    0x04,
                    (command | 1 | (1 << 1) | (1 << 10)) & !(1 << 2),
                );
                if kind == 2 {
                    let bar0 = pci_read(bus, device, function, 0x10);
                    if bar0 & 1 == 0 || bar0 & !3 == 0 || bar0 & !3 > 0xfff0 { continue; }
                    let io_base = (bar0 & !3) as u16;
                    svga_write(io_base, 0, SVGA_ID);
                    if svga_read(io_base, 0) != SVGA_ID {
                        serial::write(b"VMware SVGA without the version-2 id, skipped\n");
                        continue;
                    }
                    let vram = svga_read(io_base, 15) as u64;
                    let offset = svga_read(io_base, 14) as u64;
                    let Some((bar, bar_bytes)) = bar_memory(bus, device, function, 1) else { continue };
                    let Some(lfb) = bar.checked_add(offset) else { continue };
                    let end = lfb.checked_add(frame).unwrap_or(0);
                    if vram == 0 || frame > vram || offset.checked_add(frame).is_none_or(|e| e > bar_bytes) || lfb < 1024 * 1024 { continue; }
                    let gop_end = gop_base.checked_add(gop_bytes).unwrap_or(0);
                    let map_window = if lfb >= gop_base && end <= gop_end { None }
                        else if end <= gop_base || lfb >= gop_end { Some((lfb, frame.div_ceil(PAGE) * PAGE)) }
                        else { continue };
                    serial::write(b"PCI VMware SVGA II 15ad:0405 class=0300 at ");
                    serial::num(bus as u64); serial::write(b":"); serial::num(device as u64);
                    serial::write(b"."); serial::num(function as u64);
                    serial::write(b" io="); serial::num(io_base as u64);
                    serial::write(b" vram="); serial::num(vram);
                    serial::write(b" bar1="); serial::num(bar);
                    serial::write(b" barBytes="); serial::num(bar_bytes);
                    serial::write(b" fbOffset="); serial::num(offset);
                    serial::write(b" frame="); serial::num(frame); serial::write(b"\n");
                    return Some(VgaDevice { map_window, bus, device, function,
                        revision: class as u8, vbe_id: 2, vram, lfb, bar_bytes,
                        width, height, kind, io_base });
                }
                let vbe_id = dispi_read(REG_ID);
                // B0C2 brought 32 bpp and the LFB, B0C3 GETCAPS;
                // B0C5 is the last documented version.  Outside
                // that range the registers below are not trusted.
                if !(0xb0c3..=0xb0c5).contains(&vbe_id) {
                    serial::write(b"Bochs VGA with an undocumented VBE ID, skipped\n");
                    continue;
                }
                let vram = (dispi_read(REG_VIDEO_MEMORY_64K) as u64).checked_mul(64 * 1024)?;
                let Some((lfb, bar_bytes)) = bar_memory(bus, device, function, 0) else {
                    serial::write(b"Bochs VGA without a usable BAR0, skipped\n");
                    continue;
                };
                let end = lfb.checked_add(frame)?;
                if vram == 0 || frame > vram || frame > bar_bytes || lfb < 1024 * 1024 {
                    serial::write(b"Bochs VGA frame does not fit VRAM/BAR0, skipped\n");
                    continue;
                }
                let gop_end = gop_base.checked_add(gop_bytes)?;
                let map_window = if lfb >= gop_base && end <= gop_end {
                    None // already write-combining under the GOP mapping
                } else if end <= gop_base || lfb >= gop_end {
                    Some((lfb, frame.div_ceil(PAGE) * PAGE))
                } else {
                    serial::write(b"Bochs VGA LFB half-overlaps GOP, skipped\n");
                    continue;
                };
                serial::write(if kind == 1 { b"PCI QXL VBE 1b36:0100 class=0300 at " as &[u8] } else { b"PCI Bochs/QEMU std VGA 1234:1111 class=0300 at " });
                serial::num(bus as u64);
                serial::write(b":");
                serial::num(device as u64);
                serial::write(b".");
                serial::num(function as u64);
                serial::write(b" rev=");
                serial::num((class & 0xff) as u64);
                serial::write(b" vbeId=");
                serial::num(vbe_id as u64);
                serial::write(b" vram=");
                serial::num(vram);
                serial::write(b" bar0=");
                serial::num(lfb);
                serial::write(b" barBytes=");
                serial::num(bar_bytes);
                serial::write(b" frame=");
                serial::num(frame);
                serial::write(b" lfbMapping=");
                serial::write(if map_window.is_some() {
                    b"own-wc-pages\n"
                } else {
                    b"inside-gop-wc\n"
                });
                return Some(VgaDevice {
                    map_window,
                    bus,
                    device,
                    function,
                    revision: class as u8,
                    vbe_id,
                    vram,
                    lfb,
                    bar_bytes,
                    width,
                    height,
                    kind,
                    io_base: 0,
                });
            }
        }
    }
    None
}

/// Put a saved mode back exactly, for every refusal after the
/// registers were touched: GOP fallback must mean the screen GOP
/// handed over, not whatever a half-set mode left behind.
fn restore_vga(saved: [u16; 9]) {
    dispi_write(REG_ENABLE, 0);
    for (register, value) in (1..=9u16).zip(saved) {
        if register != REG_ENABLE {
            dispi_write(register, value);
        }
    }
    // NOCLEAR on the way back: the firmware frame is still in VRAM
    // and clearing it would be a visible lie about a fallback.
    let enable = saved[(REG_ENABLE - 1) as usize];
    dispi_write(
        REG_ENABLE,
        if enable & ENABLE_ON != 0 {
            enable | ENABLE_NOCLEAR
        } else {
            enable
        },
    );
}

/// Take the card over after paging, before the first desktop frame:
/// the device's own limits through GETCAPS, then the desktop's size
/// at 32 bpp with the LFB, then every register read back.  Any
/// disagreement restores the firmware mode and leaves GOP in charge.
/// SVGA II mode set: the device's own limits, the desktop size at
/// 32 bpp, enable, then width, height, bpp, stride, depth and the
/// colour masks read back.  Any disagreement disables SVGA again,
/// which hands the card back to its VGA/GOP mode.
fn init_svga(device: VgaDevice, frames: &mut Frames) {
    let b = device.io_base;
    let (max_width, max_height) = (svga_read(b, 4), svga_read(b, 5));
    if !(320..=16384).contains(&max_width) || !(200..=16384).contains(&max_height)
        || device.width > max_width || device.height > max_height {
        serial::write(b"VMware SVGA II limits refuse the desktop mode; GOP fallback\n");
        return;
    }
    svga_write(b, 1, 0);
    svga_write(b, 2, device.width);
    svga_write(b, 3, device.height);
    svga_write(b, 7, 32);
    svga_write(b, 1, 1);
    let back = [svga_read(b, 2), svga_read(b, 3), svga_read(b, 7),
        svga_read(b, 12), svga_read(b, 6), svga_read(b, 9),
        svga_read(b, 10), svga_read(b, 11), svga_read(b, 1), svga_read(b, 8)];
    if back != [device.width, device.height, 32, device.width * 4, 24,
        0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 1, 0] {
        serial::write(b"VMware SVGA II readback=");
        for (i, v) in back.iter().enumerate() {
            if i > 0 { serial::write(b","); }
            serial::num(*v as u64);
        }
        serial::write(b" disagreed; GOP fallback\n");
        svga_write(b, 1, 0);
        return;
    }
    let frame = device.width as u64 * device.height as u64 * 4;
    let shadow = frames.alloc(frame.div_ceil(PAGE)).unwrap_or(0);
    serial::write(b"VMware SVGA II ready: id=2 limits=");
    serial::num(max_width as u64); serial::write(b"x"); serial::num(max_height as u64);
    serial::write(b"x32 vram="); serial::num(device.vram);
    serial::write(b" mode="); serial::num(device.width as u64);
    serial::write(b"x"); serial::num(device.height as u64);
    serial::write(b"x32 strideBytes="); serial::num(back[3] as u64);
    serial::write(b" depth=24 masks=bgrx readback=ok cpuPixels=1 acceleration=0 fifo=0 shadowBytes=");
    serial::num(if shadow != 0 { frame } else { 0 }); serial::write(b"\n");
    unsafe { *ptr::addr_of_mut!(VGA) = Some(VgaStatus {
        present: true, kind: 2, bus: device.bus, device: device.device,
        function: device.function, revision: device.revision, vbe_id: 2,
        vram: device.vram, bar_bytes: device.bar_bytes, lfb: device.lfb,
        max_width, max_height, max_bpp: 32, width: device.width,
        height: device.height, shadow, ..NO_VGA }) };
}

fn init_vga(device: VgaDevice, frames: &mut Frames) {
    if device.kind == 2 { init_svga(device, frames); return; }
    let saved: [u16; 9] = core::array::from_fn(|i| dispi_read(i as u16 + 1));
    dispi_write(REG_ENABLE, ENABLE_GETCAPS);
    let (max_width, max_height, max_bpp) = (
        dispi_read(REG_XRES) as u32,
        dispi_read(REG_YRES) as u32,
        dispi_read(REG_BPP) as u32,
    );
    dispi_write(REG_ENABLE, 0);
    if !(320..=16384).contains(&max_width)
        || !(200..=16384).contains(&max_height)
        || device.width > max_width
        || device.height > max_height
        || max_bpp < 32
    {
        restore_vga(saved);
        serial::write(vga_name(device.kind).as_bytes()); serial::write(b" limits refuse the desktop mode; GOP fallback\n");
        return;
    }
    dispi_write(REG_XRES, device.width as u16);
    dispi_write(REG_YRES, device.height as u16);
    dispi_write(REG_BPP, 32);
    dispi_write(REG_BANK, 0);
    dispi_write(REG_VIRT_WIDTH, device.width as u16);
    // VIRT_HEIGHT is the device's own arithmetic (VRAM over the
    // virtual stride), read back below rather than dictated.
    dispi_write(REG_X_OFFSET, 0);
    dispi_write(REG_Y_OFFSET, 0);
    dispi_write(REG_ENABLE, ENABLE_ON | ENABLE_LFB);
    let readback = [
        dispi_read(REG_XRES),
        dispi_read(REG_YRES),
        dispi_read(REG_BPP),
        dispi_read(REG_VIRT_WIDTH),
        dispi_read(REG_VIRT_HEIGHT),
        dispi_read(REG_X_OFFSET),
        dispi_read(REG_Y_OFFSET),
    ];
    let enable = dispi_read(REG_ENABLE);
    if readback[..4]
        != [
            device.width as u16,
            device.height as u16,
            32,
            device.width as u16,
        ]
        || (readback[4] as u32) < device.height
        || readback[5..] != [0, 0]
        || enable & (ENABLE_ON | ENABLE_LFB) != ENABLE_ON | ENABLE_LFB
        || enable & ENABLE_GETCAPS != 0
        || dispi_read(REG_ID) != device.vbe_id
    {
        serial::write(vga_name(device.kind).as_bytes()); serial::write(b" readback x=");
        for (i, value) in readback.iter().enumerate() {
            if i > 0 {
                serial::write(b",");
            }
            serial::num(*value as u64);
        }
        serial::write(b" enable=");
        serial::num(enable as u64);
        serial::write(b"\n");
        restore_vga(saved);
        serial::write(vga_name(device.kind).as_bytes()); serial::write(b" mode readback disagreed; GOP fallback\n");
        return;
    }
    // One display-sized shadow in ordinary RAM, reserved now like
    // the VirtIO backings.  Not zeroed: it starts invalid, so the
    // first frame is full and fills every pixel before any diff.
    // A short allocator keeps the driver, just always full-copy.
    let frame = device.width as u64 * device.height as u64 * 4;
    let shadow = frames.alloc(frame.div_ceil(PAGE)).unwrap_or(0);
    serial::write(vga_name(device.kind).as_bytes()); serial::write(b" ready: vbeId=");
    serial::num(device.vbe_id as u64);
    serial::write(b" limits=");
    serial::num(max_width as u64);
    serial::write(b"x");
    serial::num(max_height as u64);
    serial::write(b"x");
    serial::num(max_bpp as u64);
    serial::write(b" vram=");
    serial::num(device.vram);
    serial::write(b" mode=");
    serial::num(device.width as u64);
    serial::write(b"x");
    serial::num(device.height as u64);
    serial::write(b"x32 lfb=");
    serial::num(device.lfb);
    serial::write(b" enable=");
    serial::num(enable as u64);
    serial::write(b" virtHeight=");
    serial::num(readback[4] as u64);
    serial::write(b" readback=ok cpuPixels=1 acceleration=0 shadowBytes=");
    serial::num(if shadow != 0 { frame } else { 0 });
    serial::write(b"\n");
    unsafe {
        *ptr::addr_of_mut!(VGA) = Some(VgaStatus {
            present: true,
            kind: device.kind,
            bus: device.bus,
            device: device.device,
            function: device.function,
            revision: device.revision,
            vbe_id: device.vbe_id,
            vram: device.vram,
            bar_bytes: device.bar_bytes,
            lfb: device.lfb,
            max_width,
            max_height,
            max_bpp,
            width: device.width,
            height: device.height,
            shadow,
            ..NO_VGA
        })
    };
}

/// One CPU-rendered frame into the LFB, interrupts on for the
/// diff and copy: only the desktop ever presents here, no program
/// can reach this card, so the shadow has one writer.  Full when
/// the shadow is missing or invalid (first frame) or the bands
/// would cover most of the screen; otherwise just the changed
/// bands go to the LFB and to the shadow, and an unchanged frame
/// writes nothing at all.  The LFB is write-combining and the
/// canvas is already its byte order (stride is the width, read
/// back at init), so bands copy straight, row by row.
fn present_vga(canvas: &Canvas) -> bool {
    let Some(status) = locked(|| unsafe { *ptr::addr_of!(VGA) }) else {
        return false;
    };
    if canvas.width != status.width as i32 || canvas.height != status.height as i32 {
        // Never diff or copy a frame the mode was not set for; the
        // caller's GOP path owns that (unreachable) case, and the
        // shadow can no longer be trusted against the LFB.
        locked(|| {
            if let Some(vga) = unsafe { (*ptr::addr_of_mut!(VGA)).as_mut() } {
                vga.shadow_valid = false;
            }
        });
        return false;
    }
    let (width, height) = (status.width, status.height);
    let full = Rect {
        x: 0,
        y: 0,
        width,
        height,
    };
    let (bands, count, partial) = if status.shadow != 0 && status.shadow_valid {
        match dirty_bands(canvas, status.shadow, width, height) {
            Some((bands, count)) => (bands, count, true),
            None => ([full; MAX_BANDS], 1, false),
        }
    } else {
        ([full; MAX_BANDS], 1, false)
    };
    for r in &bands[..count] {
        for y in r.y..r.y + r.height {
            let at = (y * width + r.x) as usize;
            unsafe {
                ptr::copy_nonoverlapping(
                    canvas.pixels.add(at),
                    (status.lfb as *mut u32).add(at),
                    r.width as usize,
                );
                if status.shadow != 0 {
                    ptr::copy_nonoverlapping(
                        canvas.pixels.add(at),
                        (status.shadow as *mut u32).add(at),
                        r.width as usize,
                    );
                }
            }
        }
    }
    fence(Ordering::SeqCst);
    locked(|| {
        if let Some(vga) = unsafe { (*ptr::addr_of_mut!(VGA)).as_mut() } {
            vga.presents += 1;
            vga.shadow_valid = vga.shadow != 0;
            let bytes: u64 = bands[..count]
                .iter()
                .map(|r| r.width as u64 * r.height as u64 * 4)
                .sum();
            vga.copied_bytes += bytes;
            vga.last_dirty_bytes = bytes;
            vga.last_bands = count as u32;
            if !partial {
                vga.full_presents += 1;
            } else if count == 0 {
                vga.unchanged_presents += 1;
            } else {
                vga.partial_presents += 1;
                if vga.partial_presents == 1 {
                    serial::write(vga_name(vga.kind).as_bytes()); serial::write(b" first partial present: bands=");
                    serial::num(count as u64);
                    serial::write(b" dirtyBytes=");
                    serial::num(bytes);
                    serial::write(b" fullBytes=");
                    serial::num(width as u64 * height as u64 * 4);
                    serial::write(b"\n");
                }
            }
            if vga.presents == 1 {
                serial::write(vga_name(vga.kind).as_bytes()); serial::write(b" first frame presented through the driver LFB\n");
            }
        }
    });
    true
}

// ---- every display card on PCI, named honestly --------------------------------
//
// Detection is not a driver.  This inventory exists so an Intel,
// AMD or NVIDIA card is reported as exactly what it is -- found,
// with its identity, and driven by nobody here yet -- instead of
// disappearing behind a GOP framebuffer or, worse, being implied
// supported.  Two cards have drivers above; the rest are names.

#[derive(Clone, Copy)]
pub struct DisplayCard {
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub vendor: u16,
    pub id: u16,
    pub class: u16,
    pub revision: u8,
}

const NO_CARD: DisplayCard = DisplayCard {
    bus: 0,
    device: 0,
    function: 0,
    vendor: 0,
    id: 0,
    class: 0,
    revision: 0,
};

static mut CARDS: ([DisplayCard; 4], usize) = ([NO_CARD; 4], 0);

pub fn vendor_name(vendor: u16) -> &'static str {
    match vendor {
        0x8086 => "Intel",
        0x1002 => "AMD",
        0x10de => "NVIDIA",
        0x1af4 => "VirtIO",
        0x1234 => "Bochs/QEMU",
        0x1b36 => "Red Hat/QEMU",
        0x15ad => "VMware",
        0x1013 => "Cirrus",
        _ => "unknown vendor",
    }
}

pub fn display_cards() -> ([DisplayCard; 4], usize) {
    locked(|| unsafe { *ptr::addr_of!(CARDS) })
}

/// One PCI walk before paging, display class 03 only, four cards
/// kept.  Read-only: no command register, BAR or device register
/// of an unclaimed card is ever touched.
pub fn scan_displays() {
    let mut cards = [NO_CARD; 4];
    let mut count = 0;
    for bus in 0..=255u16 {
        for device in 0..32u8 {
            if pci_read(bus as u8, device, 0, 0) & 0xffff == 0xffff {
                continue;
            }
            let header = (pci_read(bus as u8, device, 0, 0x0c) >> 16) as u8;
            let functions = if header & 0x80 != 0 { 8 } else { 1 };
            for function in 0..functions {
                let bus = bus as u8;
                let id = pci_read(bus, device, function, 0);
                let class = pci_read(bus, device, function, 0x08);
                if id & 0xffff == 0xffff || class >> 24 != 0x03 || count == cards.len() {
                    continue;
                }
                cards[count] = DisplayCard {
                    bus,
                    device,
                    function,
                    vendor: id as u16,
                    id: (id >> 16) as u16,
                    class: (class >> 16) as u16,
                    revision: class as u8,
                };
                count += 1;
                serial::write(b"display card ");
                serial::write(vendor_name(id as u16).as_bytes());
                serial::write(b" vendor=");
                serial::num((id & 0xffff) as u64);
                serial::write(b" id=");
                serial::num((id >> 16) as u64);
                serial::write(b" class=");
                serial::num((class >> 16) as u64);
                serial::write(b" at ");
                serial::num(bus as u64);
                serial::write(b":");
                serial::num(device as u64);
                serial::write(b".");
                serial::num(function as u64);
                serial::write(b"\n");
            }
        }
    }
    unsafe { *ptr::addr_of_mut!(CARDS) = (cards, count) };
}
