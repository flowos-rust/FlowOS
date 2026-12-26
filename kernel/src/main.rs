//! Flow Kernel -- the experimental kernel boot entry for Flow OS.
//!
//! The desktop in `../../src` (v1) still runs on UEFI Boot Services and
//! is untouched by this crate. This binary does the thing v1 cannot:
//! it collects the framebuffer and the firmware memory map, switches to
//! a stack of its own, calls `ExitBootServices` for real, and then
//! never touches firmware again. Everything after that point is ours:
//!
//!   * our own GDT and IDT (firmware's tables live in memory we may no
//!     longer trust), with a proven breakpoint exception
//!   * a physical frame allocator built from the UEFI memory map
//!     (conventional memory only -- boot-services regions are left
//!     alone for now, on purpose)
//!   * a 1 MiB bump heap carved out of those frames, self-tested
//!   * the legacy PIC remapped, PIT timer interrupts at 100 Hz
//!   * a PS/2 keyboard on IRQ1: type and the letters appear
//!   * COM1 serial logging, and a status screen drawn with the same
//!     software renderer as the desktop, showing only real numbers
//!   * paging of our own: x86_64 tables built from the memory map and
//!     loaded into CR3, W^X for the kernel image (from its own PE
//!     sections), NX data, the null page and stack guards unmapped,
//!     and three deliberate page faults caught to prove it
//!   * preemptive kernel tasks: the PIT interrupt itself switches
//!     stacks round-robin between the UI, two counters and idle
//!   * ring-3 user processes with their own page tables, a real TSS,
//!     and `int 0x80` system calls; one deliberately touches kernel
//!     memory and is killed by the page-fault handler to prove it
//!
//!   * storage of our own (storage.rs, nvme.rs): PCI discovery, a
//!     polling NVMe driver (one controller, one namespace, one I/O
//!     queue pair) tried first for FLOWDATA, the polling AHCI/SATA
//!     driver as fallback, CRC-checked GPT, a FAT32 reader exposed to
//!     ring 3 as the read_file system call, and guarded FAT32 writing
//!     (storage_write.rs) on the FLOWDATA data disk only -- every FAT
//!     copy, FSInfo, and a transport flush before success.  Every
//!     AHCI disk is inventoried and FLOWDATA wins by label there too,
//!     and a QEMU-only installer (installer.rs) can copy a proved
//!     boot image sector for sector onto a different AHCI image that
//!     it has read whole and found all zero -- two exact Terminal
//!     phrases, a new GPT, a flush and a full read-back, and no
//!     force option anywhere
//!
//!   * a small PE32+ loader and original Win32 subset (pe.rs and
//!     win32.rs): one named console or GUI EXE at a time, read from
//!     FLOWDATA when requested into a fresh isolated ring-3 slot, with
//!     bounded kernel32 functions -- console, files, memory, five
//!     strict Unicode (W) functions and up to four extra threads in
//!     the EXE's own tables, preemptively
//!     scheduled with private guarded stacks and FPU state -- and one
//!     user32/gdi32 top-level window with BUTTON/EDIT/STATIC
//!     controls, WM_COMMAND, a modal MB_OK MessageBoxA, message queue
//!     and paint items.  Not general Windows application support; the
//!     README states the exact functions and limits
//!   * per-task x87/SSE state: FXSAVE64 in every interrupt stub before
//!     Rust runs and FXRSTOR64 for the task being resumed, with live
//!     distinct canaries in the counter tasks; AVX/XSAVE stays off
//!
//!   * a desktop on this kernel (desktop.rs): a PS/2 mouse on IRQ12,
//!     glass windows you can drag and focus, Files, a text editor
//!     that really saves, a calculator, settings persisted on the
//!     data disk, a Terminal, working menus and app/root-file
//!     search, scrolling long views, a plain-HTTP text browser
//!     (browser.rs), a CMOS RTC clock (rtc.rs),
//!     Arabic/English labels reusing v1's shaping and fonts, and a
//!     a HELLO.EXE button and `run <path.EXE> [args]`, with real
//!     ring-3 output and specific loader refusals
//!
//!   * a first real IPv4 network (net.rs): a polling Intel e1000
//!     driver, Ethernet/ARP/IPv4/ICMP/UDP, DHCP and DNS, one blocking
//!     TCP client connection and plain HTTP GET; no TLS
//!
//!   * first USB (usb.rs): our own polled xHCI driver, root-hub
//!     enumeration at boot, and boot-protocol HID keyboards and mice
//!     feeding the same input queues as PS/2, which stays live
//!
//!   * first power and sound (power.rs, audio.rs): the ACPI RSDP
//!     taken from the UEFI configuration tables before the exit,
//!     checksum-verified XSDT/RSDT/FADT/DSDT, real S5 shutdown and
//!     FADT reset behind a Terminal confirmation, and a polling
//!     Intel HD Audio driver -- codec widgets discovered, one output
//!     stream, a generated tone and small PCM16 WAV files
//!
//!   * one optional local account (account.rs): a Settings page,
//!     PBKDF2-HMAC-SHA256 over our own SHA-256, and a lock screen no
//!     window is drawn behind and no input crosses.  No camera driver,
//!     so no face unlock; FAT32, so no disk encryption either
//!
//!   * a local Store and Backup (vault.rs): six original packages
//!     under FLOWPKG hashed against a compiled-in catalogue, no
//!     server anywhere, and a bounded two-slot copy of user files
//!     on the same FLOWDATA disk with a checksummed manifest --
//!     not an external or encrypted backup, and said so
//!
//! What is NOT here yet, honestly: an ELF loader, DLLs, a CRT or TLS,
//! concurrent EXEs or general Windows programs, USB hot-plug/hubs/storage,
//! TLS or a graphical browser,
//! NTFS, directory deletion or LFN creation.

#![no_std]
#![no_main]

#[rustfmt::skip]
#[allow(dead_code)]
#[path = "../../src/font.rs"]
mod font;
#[allow(dead_code)] // v1 also uses its keyboard layout
#[path = "../../src/arabic.rs"]
mod arabic;
#[allow(dead_code)]
#[path = "../../src/gfx.rs"]
mod gfx;
#[rustfmt::skip]
#[allow(dead_code)]
#[path = "../../src/arabic_font.rs"]
mod arabic_font;
mod account;
mod archive;
mod lznt1;
mod screen_record;
mod audio;
mod browser;
mod desktop;
mod gpu;
mod https;
mod media;
mod net;
mod nvme;
mod pe;
mod pdf_preview;
mod power;
mod roots;
mod rtc;
mod shell;
mod shield;
mod storage;
mod tls;
mod usb;
mod vault;
mod video;
mod native_video;
mod x509;

use core::arch::{asm, global_asm};
use core::ffi::c_void;
use core::panic::PanicInfo;
use core::ptr;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};

use gfx::{Canvas, Color};

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    serial::write(b"\nFLOW KERNEL PANIC\n");
    loop {
        unsafe { asm!("cli; hlt", options(nomem, nostack)) };
    }
}

// ---- port I/O ---------------------------------------------------------------

mod io {
    use core::arch::asm;

    pub unsafe fn inb(port: u16) -> u8 {
        let value: u8;
        unsafe { asm!("in al, dx", in("dx") port, out("al") value, options(nomem, nostack)) };
        value
    }
    pub unsafe fn outb(port: u16, value: u8) {
        unsafe { asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack)) };
    }
    pub unsafe fn inw(port: u16) -> u16 {
        let value: u16;
        unsafe { asm!("in ax, dx", in("dx") port, out("ax") value, options(nomem, nostack)) };
        value
    }
    pub unsafe fn outw(port: u16, value: u16) {
        unsafe { asm!("out dx, ax", in("dx") port, in("ax") value, options(nomem, nostack)) };
    }
    pub unsafe fn inl(port: u16) -> u32 {
        let value: u32;
        unsafe { asm!("in eax, dx", in("dx") port, out("eax") value, options(nomem, nostack)) };
        value
    }
    pub unsafe fn outl(port: u16, value: u32) {
        unsafe { asm!("out dx, eax", in("dx") port, in("eax") value, options(nomem, nostack)) };
    }
    /// A short delay through an unused port, the classic PIC dance step.
    pub unsafe fn wait() {
        unsafe { outb(0x80, 0) };
    }
}

// ---- serial (COM1) ----------------------------------------------------------

mod serial {
    use crate::io::{inb, outb};

    const COM1: u16 = 0x3f8;

    pub fn init() {
        unsafe {
            outb(COM1 + 1, 0x00); // no interrupts
            outb(COM1 + 3, 0x80); // DLAB
            outb(COM1, 0x01); // 115200 baud
            outb(COM1 + 1, 0x00);
            outb(COM1 + 3, 0x03); // 8N1
            outb(COM1 + 2, 0xc7); // FIFO on, cleared
            outb(COM1 + 4, 0x0b); // DTR/RTS/OUT2
        }
    }

    pub fn write(bytes: &[u8]) {
        for &b in bytes {
            unsafe {
                while inb(COM1 + 5) & 0x20 == 0 {}
                outb(COM1, b);
            }
        }
    }

    pub fn num(mut n: u64) {
        let mut tmp = [0u8; 20];
        let mut i = 0;
        if n == 0 {
            write(b"0");
            return;
        }
        while n > 0 {
            tmp[i] = b'0' + (n % 10) as u8;
            n /= 10;
            i += 1;
        }
        while i > 0 {
            i -= 1;
            write(&tmp[i..=i]);
        }
    }
}

// ---- the slice of UEFI the loader stage needs --------------------------------
//
// Typed here, separately from the desktop's uefi.rs, because the kernel
// needs entries the desktop never calls (AllocatePages, GetMemoryMap,
// ExitBootServices) and the working v1 should not change for us.

type Status = usize;
type Handle = *mut c_void;
const SUCCESS: Status = 0;
const LOADER_DATA: u32 = 2;
const CONVENTIONAL: u32 = 7;

#[repr(C)]
struct TableHeader {
    signature: u64,
    revision: u32,
    header_size: u32,
    crc32: u32,
    reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const GRAPHICS_OUTPUT_GUID: Guid = Guid {
    data1: 0x9042_a9de,
    data2: 0x23dc,
    data3: 0x4a38,
    data4: [0x96, 0xfb, 0x7a, 0xde, 0xd0, 0x80, 0x51, 0x6a],
};

const LOADED_IMAGE_GUID: Guid = Guid {
    data1: 0x5b1b_31a1,
    data2: 0x9562,
    data3: 0x11d2,
    data4: [0x8e, 0x3f, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b],
};

/// ACPI 2.0+ table GUID, and the ACPI 1.0 one behind it.  The RSDP
/// address is the only thing the configuration tables are asked for,
/// and it is taken here because after ExitBootServices there is no
/// system table left to ask.  power.rs verifies everything it points
/// at before believing a byte of it.
const ACPI_20_GUID: Guid = Guid {
    data1: 0x8868_e871,
    data2: 0xe4f1,
    data3: 0x11d3,
    data4: [0xbc, 0x22, 0x00, 0x80, 0xc7, 0x3c, 0x88, 0x81],
};
const ACPI_10_GUID: Guid = Guid {
    data1: 0xeb9d_2d30,
    data2: 0x2d88,
    data3: 0x11d3,
    data4: [0x9a, 0x16, 0x00, 0x90, 0x27, 0x3f, 0xc1, 0x4d],
};

/// EFI_CONFIGURATION_TABLE.
#[repr(C)]
struct ConfigurationTable {
    vendor_guid: Guid,
    vendor_table: *mut c_void,
}

/// EFI_LOADED_IMAGE_PROTOCOL; we only read where firmware put us, so
/// paging can give the kernel image the permissions its PE asks for.
#[repr(C)]
struct LoadedImage {
    revision: u32,
    parent_handle: Handle,
    system_table: *mut c_void,
    device_handle: Handle,
    file_path: *mut c_void,
    reserved: *mut c_void,
    load_options_size: u32,
    load_options: *mut c_void,
    image_base: *mut c_void,
    image_size: u64,
    image_code_type: u32,
    image_data_type: u32,
    unload: *const c_void,
}

#[repr(C)]
struct SystemTable {
    header: TableHeader,
    firmware_vendor: *mut u16,
    firmware_revision: u32,
    console_in_handle: Handle,
    con_in: *mut c_void,
    console_out_handle: Handle,
    con_out: *mut c_void,
    standard_error_handle: Handle,
    std_err: *mut c_void,
    runtime_services: *mut c_void,
    boot_services: *mut BootServices,
    number_of_table_entries: usize,
    configuration_table: *mut c_void,
}

/// EFI_BOOT_SERVICES in specification order; only what we call is typed.
#[repr(C)]
struct BootServices {
    header: TableHeader,
    raise_tpl: *const c_void,
    restore_tpl: *const c_void,
    allocate_pages: unsafe extern "efiapi" fn(u32, u32, usize, *mut u64) -> Status,
    free_pages: *const c_void,
    get_memory_map:
        unsafe extern "efiapi" fn(*mut usize, *mut u8, *mut usize, *mut usize, *mut u32) -> Status,
    allocate_pool: *const c_void,
    free_pool: *const c_void,
    create_event: *const c_void,
    set_timer: *const c_void,
    wait_for_event: *const c_void,
    signal_event: *const c_void,
    close_event: *const c_void,
    check_event: *const c_void,
    install_protocol_interface: *const c_void,
    reinstall_protocol_interface: *const c_void,
    uninstall_protocol_interface: *const c_void,
    handle_protocol: unsafe extern "efiapi" fn(Handle, *const Guid, *mut *mut c_void) -> Status,
    reserved: *const c_void,
    register_protocol_notify: *const c_void,
    locate_handle: *const c_void,
    locate_device_path: *const c_void,
    install_configuration_table: *const c_void,
    load_image: *const c_void,
    start_image: *const c_void,
    exit: *const c_void,
    unload_image: *const c_void,
    exit_boot_services: unsafe extern "efiapi" fn(Handle, usize) -> Status,
    get_next_monotonic_count: *const c_void,
    stall: *const c_void,
    set_watchdog_timer: unsafe extern "efiapi" fn(usize, u64, usize, *mut u16) -> Status,
    connect_controller: *const c_void,
    disconnect_controller: *const c_void,
    open_protocol: *const c_void,
    close_protocol: *const c_void,
    open_protocol_information: *const c_void,
    protocols_per_handle: *const c_void,
    locate_handle_buffer: *const c_void,
    locate_protocol:
        unsafe extern "efiapi" fn(*const Guid, *mut c_void, *mut *mut c_void) -> Status,
}

#[repr(C)]
struct GraphicsModeInfo {
    version: u32,
    horizontal_resolution: u32,
    vertical_resolution: u32,
    pixel_format: u32,
    pixel_information: [u32; 4],
    pixels_per_scan_line: u32,
}

#[repr(C)]
struct GraphicsMode {
    max_mode: u32,
    mode: u32,
    info: *mut GraphicsModeInfo,
    size_of_info: usize,
    frame_buffer_base: u64,
    frame_buffer_size: usize,
}

#[repr(C)]
struct GraphicsOutput {
    query_mode: unsafe extern "efiapi" fn(
        *mut GraphicsOutput,
        u32,
        *mut usize,
        *mut *mut GraphicsModeInfo,
    ) -> Status,
    set_mode: unsafe extern "efiapi" fn(*mut GraphicsOutput, u32) -> Status,
    blt: *const c_void,
    mode: *mut GraphicsMode,
}

/// One EFI_MEMORY_DESCRIPTOR (version 1). Firmware may hand us larger
/// descriptors; we always step by the reported descriptor size.
#[repr(C)]
#[derive(Clone, Copy)]
struct MemoryDescriptor {
    kind: u32,
    _pad: u32,
    physical_start: u64,
    virtual_start: u64,
    pages: u64,
    attribute: u64,
}

// ---- boot handoff -------------------------------------------------------------

/// The kernel's own stack, in pages: 2 MiB, lowest page guard.
/// The PE loader now carries 512 named exports and wider image
/// tables by value; 512 KiB triple-faulted loading even HELLO.
/// One constant, because the allocation, the first RSP and the
/// scheduler's record of the top must never disagree.
const KERNEL_STACK_PAGES: u64 = 512;

#[derive(Clone, Copy)]
struct BootInfo {
    image: u64,
    boot: u64,
    frame_buffer: u64,
    frame_buffer_size: u64,
    image_base: u64,
    image_size: u64,
    stack_base: u64,
    width: i32,
    height: i32,
    stride: i32,
    bgr: bool,
    buffers: [u64; 5],
    map: u64,
    map_capacity: usize,
    map_size: usize,
    descriptor_size: usize,
    /// ACPI RSDP from the configuration tables, or 0.  Unverified
    /// until power.rs has checked it against the memory map.
    acpi_rsdp: u64,
}

static mut BOOT: BootInfo = BootInfo {
    image: 0,
    boot: 0,
    frame_buffer: 0,
    frame_buffer_size: 0,
    image_base: 0,
    image_size: 0,
    stack_base: 0,
    width: 0,
    height: 0,
    stride: 0,
    bgr: true,
    buffers: [0; 5],
    map: 0,
    map_capacity: 0,
    map_size: 0,
    descriptor_size: 0,
    acpi_rsdp: 0,
};

unsafe fn choose_mode(gop: *mut GraphicsOutput) {
    let max = unsafe { (*(*gop).mode).max_mode };
    let (mut best, mut best_score) = (None, i64::MAX);
    for n in 0..max {
        let mut size = 0usize;
        let mut info: *mut GraphicsModeInfo = ptr::null_mut();
        if unsafe { ((*gop).query_mode)(gop, n, &mut size, &mut info) } != SUCCESS || info.is_null()
        {
            continue;
        }
        let info = unsafe { &*info };
        if info.pixel_format > 1 {
            continue; // only direct RGB/BGR framebuffers
        }
        let dw = info.horizontal_resolution as i64 - 1280;
        let dh = info.vertical_resolution as i64 - 800;
        let penalty = if info.horizontal_resolution < 1024 || info.vertical_resolution < 700 {
            10_000_000
        } else {
            0
        };
        let score = dw * dw + dh * dh + penalty;
        if score < best_score {
            best_score = score;
            best = Some(n);
        }
    }
    if let Some(n) = best {
        unsafe { ((*gop).set_mode)(gop, n) };
    }
}

#[no_mangle]
extern "efiapi" fn efi_main(image: Handle, system: *mut SystemTable) -> Status {
    serial::init();
    serial::write(b"Flow Kernel loader stage\n");
    let system = unsafe { &*system };
    let boot = unsafe { &*system.boot_services };
    unsafe { (boot.set_watchdog_timer)(0, 0, 0, ptr::null_mut()) };

    let mut gop_ptr: *mut c_void = ptr::null_mut();
    let status =
        unsafe { (boot.locate_protocol)(&GRAPHICS_OUTPUT_GUID, ptr::null_mut(), &mut gop_ptr) };
    if status != SUCCESS || gop_ptr.is_null() {
        return status;
    }
    // Where firmware loaded us. The spec guarantees this protocol on
    // every image handle; without it paging could not protect the
    // kernel honestly, so failing here beats guessing later.
    let mut loaded_ptr: *mut c_void = ptr::null_mut();
    let status = unsafe { (boot.handle_protocol)(image, &LOADED_IMAGE_GUID, &mut loaded_ptr) };
    if status != SUCCESS || loaded_ptr.is_null() {
        return status;
    }
    let loaded = unsafe { &*(loaded_ptr as *const LoadedImage) };

    let gop = gop_ptr as *mut GraphicsOutput;
    unsafe { choose_mode(gop) };
    let mode = unsafe { &*(*gop).mode };
    let info = unsafe { &*mode.info };

    // Everything the kernel will ever need from firmware, allocated up
    // front as loader data pages: renderer buffers, the memory-map
    // buffer, and a stack of our own. After this, no allocation happens
    // between GetMemoryMap and ExitBootServices except the retry loop.
    let alloc_pages = |pages: usize| -> u64 {
        let mut addr = 0u64;
        let s = unsafe { (boot.allocate_pages)(0, LOADER_DATA, pages, &mut addr) };
        if s == SUCCESS {
            addr
        } else {
            0
        }
    };
    let bytes = info.horizontal_resolution as usize * info.vertical_resolution as usize * 4;
    let buffer_pages = bytes.div_ceil(4096);
    let mut buffers = [0u64; 5];
    for b in buffers.iter_mut() {
        *b = alloc_pages(buffer_pages);
        if *b == 0 {
            return 0x8000_0000_0000_0009; // EFI_OUT_OF_RESOURCES
        }
    }
    let map_pages = 16; // 64 KiB: far more descriptors than QEMU reports
    let map = alloc_pages(map_pages);
    // 512 KiB: kernel_main owns the desktop and its bounded file,
    // editor, Terminal, browser, shell-pipeline and multi-DLL
    // loader buffers (the
    // shell's big stages are inline(never), so they take turns
    // rather than one frame), and the lowest page still becomes
    // the unmapped guard.
    let stack = alloc_pages(KERNEL_STACK_PAGES as usize);
    if map == 0 || stack == 0 {
        return 0x8000_0000_0000_0009;
    }

    // The ACPI RSDP, ACPI 2.0+ preferred.  A firmware claiming an
    // absurd number of configuration tables is not walked past a
    // sane bound, and the address is only an address until power.rs
    // has verified the tables behind it.
    let mut acpi_rsdp = 0u64;
    if !system.configuration_table.is_null() && system.number_of_table_entries <= 1024 {
        let tables = system.configuration_table as *const ConfigurationTable;
        for i in 0..system.number_of_table_entries {
            let entry = unsafe { &*tables.add(i) };
            if entry.vendor_table.is_null() {
                continue;
            }
            if entry.vendor_guid == ACPI_20_GUID {
                acpi_rsdp = entry.vendor_table as u64;
                break;
            }
            if entry.vendor_guid == ACPI_10_GUID && acpi_rsdp == 0 {
                acpi_rsdp = entry.vendor_table as u64;
            }
        }
    }

    unsafe {
        BOOT = BootInfo {
            image: image as u64,
            boot: system.boot_services as u64,
            frame_buffer: mode.frame_buffer_base,
            frame_buffer_size: mode.frame_buffer_size as u64,
            image_base: loaded.image_base as u64,
            image_size: loaded.image_size,
            stack_base: stack,
            width: info.horizontal_resolution as i32,
            height: info.vertical_resolution as i32,
            stride: info.pixels_per_scan_line as i32,
            bgr: info.pixel_format == 1,
            buffers,
            map,
            map_capacity: map_pages * 4096,
            map_size: 0,
            descriptor_size: 0,
            acpi_rsdp,
        };
    }

    // Firmware's stack lives in boot-services memory, so leave it now,
    // before the exit. MS ABI: 16-byte aligned, 32 bytes of shadow space.
    let top = stack + KERNEL_STACK_PAGES * 4096;
    unsafe {
        asm!(
            "mov rsp, {top}",
            "sub rsp, 32",
            "call {stage}",
            "2: cli; hlt; jmp 2b",
            top = in(reg) top,
            stage = sym kernel_stage,
            options(noreturn)
        );
    }
}

/// Runs on our own stack. Exits boot services, then never looks back.
extern "C" fn kernel_stage() -> ! {
    let info = unsafe { BOOT };
    let boot = unsafe { &*(info.boot as *const BootServices) };

    // The map key changes whenever firmware allocates, so the only
    // correct pattern is: read the map, try the exit with that key,
    // and if it is stale, read the map again. Nothing allocates here.
    let mut map_size;
    let mut descriptor_size = 0usize;
    let mut attempts = 0;
    loop {
        attempts += 1;
        let mut size = info.map_capacity;
        let mut key = 0usize;
        let mut version = 0u32;
        let status = unsafe {
            (boot.get_memory_map)(
                &mut size,
                info.map as *mut u8,
                &mut key,
                &mut descriptor_size,
                &mut version,
            )
        };
        if status != SUCCESS {
            serial::write(b"GetMemoryMap failed\n");
            halt();
        }
        map_size = size;
        if unsafe { (boot.exit_boot_services)(info.image as Handle, key) } == SUCCESS {
            break;
        }
        if attempts > 8 {
            serial::write(b"ExitBootServices kept failing\n");
            halt();
        }
    }
    // ---- firmware is gone from here on -------------------------------------
    serial::write(b"ExitBootServices done, attempts=");
    serial::num(attempts);
    serial::write(b"\n");

    let mut info = info;
    info.map_size = map_size;
    info.descriptor_size = descriptor_size;
    kernel_main(info)
}

fn halt() -> ! {
    loop {
        unsafe { asm!("cli; hlt", options(nomem, nostack)) };
    }
}

// ---- physical memory ----------------------------------------------------------

const PAGE: u64 = 4096;

// The global frame allocator hands out its last boot allocations before
// the desktop starts. The two EXE pools are already reserved here;
// allocations inside those pools never touch this unreserved headroom.
static PHYSICAL_USABLE_BYTES: AtomicU64 = AtomicU64::new(0);
static PHYSICAL_AVAILABLE_BYTES: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy)]
struct Region {
    next: u64,
    end: u64,
}

/// A deliberately simple frame allocator: bump through each conventional
/// region, with a small free stack on top. Only EfiConventionalMemory is
/// handed out; boot-services and runtime regions are never touched, so
/// the framebuffer, our image, stack and buffers are safe by construction.
struct Frames {
    regions: [Region; 64],
    count: usize,
    usable_pages: u64,
    handed_out: u64,
    freed: [u64; 256],
    freed_count: usize,
}

impl Frames {
    fn from_map(info: &BootInfo) -> (Self, usize) {
        let mut f = Frames {
            regions: [Region { next: 0, end: 0 }; 64],
            count: 0,
            usable_pages: 0,
            handed_out: 0,
            freed: [0; 256],
            freed_count: 0,
        };
        let entries = info.map_size / info.descriptor_size.max(1);
        for i in 0..entries {
            let d = unsafe {
                &*((info.map as usize + i * info.descriptor_size) as *const MemoryDescriptor)
            };
            if d.kind != CONVENTIONAL || d.pages == 0 {
                continue;
            }
            // Keep the first megabyte out of it: real-mode leftovers and
            // the null page are not worth the surprises.
            let start = d.physical_start.max(0x10_0000);
            let end = d.physical_start + d.pages * PAGE;
            let start = start.div_ceil(PAGE) * PAGE;
            if end <= start || f.count >= f.regions.len() {
                continue;
            }
            f.regions[f.count] = Region { next: start, end };
            f.count += 1;
            f.usable_pages += (end - start) / PAGE;
        }
        (f, entries)
    }

    fn alloc(&mut self, pages: u64) -> Option<u64> {
        if pages == 1 && self.freed_count > 0 {
            self.freed_count -= 1;
            self.handed_out += 1;
            return Some(self.freed[self.freed_count]);
        }
        for r in self.regions[..self.count].iter_mut() {
            if r.next + pages * PAGE <= r.end {
                let addr = r.next;
                r.next += pages * PAGE;
                self.handed_out += pages;
                return Some(addr);
            }
        }
        None
    }

    /// A fixed contiguous pool, used for the one reusable EXE slot.
    fn pool(base: u64, pages: u64) -> Self {
        let mut frames = Frames {
            regions: [Region { next: 0, end: 0 }; 64],
            count: 1,
            usable_pages: pages,
            handed_out: 0,
            freed: [0; 256],
            freed_count: 0,
        };
        frames.regions[0] = Region {
            next: base,
            end: base + pages * PAGE,
        };
        frames
    }

    /// Reclaim a fixed pool wholesale.  Only called while the slot's
    /// process is dead and interrupts are off, so no live page table
    /// can still name these frames.
    fn reset_pool(&mut self, base: u64, pages: u64) {
        self.regions[0] = Region {
            next: base,
            end: base + pages * PAGE,
        };
        self.count = 1;
        self.usable_pages = pages;
        self.handed_out = 0;
        self.freed_count = 0;
    }

    fn free(&mut self, frame: u64) {
        if self.freed_count < self.freed.len() {
            self.freed[self.freed_count] = frame;
            self.freed_count += 1;
            self.handed_out = self.handed_out.saturating_sub(1);
        }
    }
}

/// Bump heap over frames we own. No free yet -- that arrives with tasks,
/// and pretending otherwise would be the kind of lie this project avoids.
struct Heap {
    base: u64,
    size: usize,
    used: usize,
}

impl Heap {
    fn alloc(&mut self, size: usize, align: usize) -> Option<*mut u8> {
        let start = self.used.div_ceil(align.max(1)) * align.max(1);
        if start + size > self.size {
            return None;
        }
        self.used = start + size;
        Some((self.base as usize + start) as *mut u8)
    }
}

// ---- CPU tables and interrupts -------------------------------------------------

static mut GDT: [u64; 7] = [
    0,
    0x00af_9a00_0000_ffff, // 0x08 64-bit code, ring 0
    0x00cf_9200_0000_ffff, // 0x10 data, ring 0
    0x00af_fa00_0000_ffff, // 0x18 64-bit code, ring 3
    0x00cf_f200_0000_ffff, // 0x20 data, ring 3
    0,                     // 0x28 TSS, low half (filled in load_tables)
    0,                     //      TSS, high half
];

/// The task state segment. Only RSP0 matters here: when an interrupt
/// or `int 0x80` leaves ring 3, the CPU lands on the current
/// process's kernel stack, which the scheduler writes here on every
/// switch. No IST stacks, no I/O bitmap (its base points past the
/// end, so ring 3 gets no port access at all).
static mut TSS: [u8; 104] = [0; 104];

fn set_tss_rsp0(top: u64) {
    unsafe {
        (ptr::addr_of_mut!(TSS) as *mut u8)
            .add(4)
            .cast::<u64>()
            .write_unaligned(top);
    }
}

#[repr(C, packed)]
struct TablePtr {
    limit: u16,
    base: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct IdtEntry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    flags: u8,
    offset_mid: u16,
    offset_high: u32,
    zero: u32,
}

impl IdtEntry {
    const fn missing() -> Self {
        IdtEntry {
            offset_low: 0,
            selector: 0,
            ist: 0,
            flags: 0,
            offset_mid: 0,
            offset_high: 0,
            zero: 0,
        }
    }
    /// Same gate, but callable from ring 3: only `int 0x80` gets one.
    fn user_interrupt(handler: u64) -> Self {
        let mut e = Self::interrupt(handler);
        e.flags = 0xee; // present, DPL 3, interrupt gate
        e
    }
    fn interrupt(handler: u64) -> Self {
        IdtEntry {
            offset_low: handler as u16,
            selector: 0x08,
            ist: 0,
            flags: 0x8e, // present, ring 0, interrupt gate
            offset_mid: (handler >> 16) as u16,
            offset_high: (handler >> 32) as u32,
            zero: 0,
        }
    }
}

static mut IDT: [IdtEntry; 256] = [IdtEntry::missing(); 256];

/// The current task's 16-byte-aligned FXSAVE64 area, or zero when the
/// CPU has no FXSR.  Interrupt stubs save through this pointer before
/// any Rust handler can use SSE and restore through it afterwards;
/// the scheduler only changes the pointer when it changes tasks.
/// That makes FPU state belong to the interrupted task even though
/// kernel handlers themselves are compiled with SSE2 available.
#[no_mangle]
static mut FLOW_FPU_CURRENT: u64 = 0;

extern "C" {
    fn flow_load_gdt(ptr: *const TablePtr);
    fn flow_isr_default();
    fn flow_isr_breakpoint();
    fn flow_isr_page_fault();
    fn flow_isr_timer();
    fn flow_isr_keyboard();
    fn flow_isr_mouse();
    fn flow_isr_syscall();
    fn flow_isr_exception_0();
    fn flow_isr_exception_5();
    fn flow_isr_exception_6();
    fn flow_isr_exception_7();
    fn flow_isr_exception_10();
    fn flow_isr_exception_11();
    fn flow_isr_exception_12();
    fn flow_isr_exception_13();
    fn flow_isr_exception_16();
    fn flow_isr_exception_17();
    fn flow_isr_exception_19();
}

// Stubs in assembly because stable Rust has no interrupt calling
// convention. Each saves every general register, re-aligns the stack
// for the MS ABI handler (16 bytes plus 32 of shadow space), and
// returns with iretq.
global_asm!(
    r#"
    .globl flow_load_gdt
    flow_load_gdt:
        lgdt [rcx]
        mov ax, 0x10
        mov ds, ax
        mov es, ax
        mov ss, ax
        mov fs, ax
        mov gs, ax
        pop rax
        push 0x08
        push rax
        retfq

    .macro FLOW_FPU_SAVE
        mov rax, [rip + FLOW_FPU_CURRENT]
        test rax, rax
        jz 8f
        fxsave64 [rax]
    8:
    .endm

    .macro FLOW_FPU_RESTORE
        mov rax, [rip + FLOW_FPU_CURRENT]
        test rax, rax
        jz 8f
        fxrstor64 [rax]
    8:
    .endm

    .macro FLOW_REGS_PUSH
        push rax; push rcx; push rdx; push rbx; push rbp; push rsi; push rdi
        push r8; push r9; push r10; push r11; push r12; push r13; push r14; push r15
        cld
        FLOW_FPU_SAVE
    .endm

    .macro FLOW_REGS_POP
        FLOW_FPU_RESTORE
        pop r15; pop r14; pop r13; pop r12; pop r11; pop r10; pop r9; pop r8
        pop rdi; pop rsi; pop rbp; pop rbx; pop rdx; pop rcx; pop rax
    .endm

    .macro FLOW_STUB name, handler
    .globl \name
    \name:
        FLOW_REGS_PUSH
        mov rbp, rsp
        and rsp, -16
        sub rsp, 32
        call \handler
        mov rsp, rbp
        FLOW_REGS_POP
        iretq
    .endm

    # Breakpoint takes the exception context shape (no error code
    # pushed by the CPU, so a dummy keeps offsets identical), so a
    # ring-3 int3 can be dispatched as SEH 0x80000003.
    .globl flow_isr_breakpoint
    flow_isr_breakpoint:
        push 0
        FLOW_REGS_PUSH
        mov rcx, rsp
        and rsp, -16
        sub rsp, 32
        call flow_on_breakpoint
        mov rsp, rax
        FLOW_REGS_POP
        add rsp, 8
        iretq
    FLOW_STUB flow_isr_keyboard, flow_on_keyboard
    FLOW_STUB flow_isr_mouse, flow_on_mouse

    # The timer is the scheduler: the handler takes the interrupted
    # task's context pointer and returns the one to resume, so this
    # stub simply pops registers from whichever stack it is handed.
    .globl flow_isr_timer
    flow_isr_timer:
        FLOW_REGS_PUSH
        mov rcx, rsp
        and rsp, -16
        sub rsp, 32
        call flow_on_timer
        mov rsp, rax
        FLOW_REGS_POP
        iretq

    # int 0x80 has the timer's shape on purpose: the handler takes
    # the caller's whole context and returns the context to resume,
    # which is how yield and exit switch tasks from inside a syscall.
    .globl flow_isr_syscall
    flow_isr_syscall:
        FLOW_REGS_PUSH
        mov rcx, rsp
        and rsp, -16
        sub rsp, 32
        call flow_on_syscall
        mov rsp, rax
        FLOW_REGS_POP
        iretq

    # Page faults carry an error code. The stub normalises the frame
    # to the scheduler's context layout (error code parked at +160),
    # so the handler can resume the faulting context, recover a
    # deliberate probe, or kill a user process and hand back another
    # task's context entirely.
    .globl flow_isr_page_fault
    flow_isr_page_fault:
        FLOW_REGS_PUSH
        mov r10, [rsp + 120]
        mov rax, [rsp + 128]; mov [rsp + 120], rax
        mov rax, [rsp + 136]; mov [rsp + 128], rax
        mov rax, [rsp + 144]; mov [rsp + 136], rax
        mov rax, [rsp + 152]; mov [rsp + 144], rax
        mov rax, [rsp + 160]; mov [rsp + 152], rax
        mov [rsp + 160], r10
        mov rcx, rsp
        and rsp, -16
        sub rsp, 32
        call flow_on_page_fault
        mov rsp, rax
        FLOW_REGS_POP
        iretq

    # CPU exceptions a ring-3 program can plausibly raise.  They use
    # the scheduler context shape, so the handler can kill just that
    # process and resume another task.  Kernel exceptions stay fatal.
    .macro FLOW_EXCEPTION name, vector
    .globl \name
    \name:
        FLOW_REGS_PUSH
        mov rcx, rsp
        mov edx, \vector
        and rsp, -16
        sub rsp, 32
        call flow_on_exception
        mov rsp, rax
        FLOW_REGS_POP
        iretq
    .endm

    # As with page faults, move the CPU error code to +160 and leave
    # RIP/CS/RFLAGS/RSP/SS at +120.
    .macro FLOW_EXCEPTION_ERROR name, vector
    .globl \name
    \name:
        FLOW_REGS_PUSH
        mov r10, [rsp + 120]
        mov rax, [rsp + 128]; mov [rsp + 120], rax
        mov rax, [rsp + 136]; mov [rsp + 128], rax
        mov rax, [rsp + 144]; mov [rsp + 136], rax
        mov rax, [rsp + 152]; mov [rsp + 144], rax
        mov rax, [rsp + 160]; mov [rsp + 152], rax
        mov [rsp + 160], r10
        mov rcx, rsp
        mov edx, \vector
        and rsp, -16
        sub rsp, 32
        call flow_on_exception
        mov rsp, rax
        FLOW_REGS_POP
        iretq
    .endm

    FLOW_EXCEPTION flow_isr_exception_0, 0
    FLOW_EXCEPTION flow_isr_exception_5, 5
    FLOW_EXCEPTION flow_isr_exception_6, 6
    FLOW_EXCEPTION flow_isr_exception_7, 7
    FLOW_EXCEPTION_ERROR flow_isr_exception_10, 10
    FLOW_EXCEPTION_ERROR flow_isr_exception_11, 11
    FLOW_EXCEPTION_ERROR flow_isr_exception_12, 12
    FLOW_EXCEPTION_ERROR flow_isr_exception_13, 13
    FLOW_EXCEPTION flow_isr_exception_16, 16
    FLOW_EXCEPTION_ERROR flow_isr_exception_17, 17
    FLOW_EXCEPTION flow_isr_exception_19, 19

    .globl flow_isr_default
    flow_isr_default:
        cli
    1:  hlt
        jmp 1b
    "#
);

static BREAKPOINTS: AtomicU64 = AtomicU64::new(0);
static TICKS: AtomicU64 = AtomicU64::new(0);
static mut SHIFT: bool = false;
static mut EXTENDED: bool = false;
static mut CTRL: bool = false;
static mut ALT: bool = false;
static mut WIN: bool = false;
/// A key was pressed while the Windows key was down, so releasing
/// it is the end of a shortcut (known or not), never also a tap.
static mut WIN_USED: bool = false;
/// Ctrl and Shift as each keyboard last reported them, so a mouse
/// event can carry the modifiers that were really down when it was
/// queued instead of whatever is down when the desktop gets to it.
/// Bit 0 is Ctrl, bit 1 is Shift; the two keyboards are kept apart
/// and combined only in the mouse event itself.
const MOD_CTRL: u8 = 1;
const MOD_SHIFT: u8 = 2;
static PS2_MODIFIERS: AtomicU8 = AtomicU8::new(0);
static USB_MODIFIERS: AtomicU8 = AtomicU8::new(0);

/// Shortcut events, above every ASCII and navigation byte the queues
/// already carry (0x81..=0x88, 0xf2).  The PS/2 handler below and
/// the USB HID report reader produce exactly these, so the desktop
/// has one shortcut path and cannot tell the keyboards apart.
const KEY_ALT_TAB: u8 = 0x90;
const KEY_ALT_SHIFT_TAB: u8 = 0x91;
const KEY_WIN: u8 = 0x92;
const KEY_WIN_D: u8 = 0x93;
const KEY_WIN_E: u8 = 0x94;
const KEY_WIN_L: u8 = 0x95;
const KEY_WIN_R: u8 = 0x96;
const KEY_WIN_S: u8 = 0x97;
const KEY_CTRL_SHIFT_ESC: u8 = 0x98;
const KEY_ALT_F4: u8 = 0x99;
const KEY_PRINT_SCREEN: u8 = 0x9a;
const KEY_WIN_SHIFT_S: u8 = 0x9b;
const KEY_SHIFT_DELETE: u8 = 0x9c;
const KEY_WIN_V: u8 = 0x9d;
const KEY_WIN_I: u8 = 0x9e;
const KEY_WIN_M: u8 = 0x9f;
const KEY_WIN_SHIFT_M: u8 = 0xa0;
/// Shift held over the navigation keys: text selection, in the same
/// order as 0x81..=0x86 (up/down/left/right/home/end).  One byte per
/// combination, from both keyboards, so an editor cannot tell PS/2
/// from USB and no modifier state has to be guessed later.
const KEY_SHIFT_UP: u8 = 0xa1;
const KEY_SHIFT_DOWN: u8 = 0xa2;
const KEY_SHIFT_LEFT: u8 = 0xa3;
const KEY_SHIFT_RIGHT: u8 = 0xa4;
const KEY_SHIFT_HOME: u8 = 0xa5;
const KEY_SHIFT_END: u8 = 0xa6;
/// Alt+Down, the ordinary way to ask a focused toolbar's chosen
/// drop-down button for its menu.  It is not a desktop shortcut:
/// the desktop hands it only to the focused program window, and
/// the Win32 layer answers only for a focused toolbar button that
/// really is a drop-down.
const KEY_ALT_DOWN: u8 = 0xa7;
/// Shift+Tab: focus to the previous tab stop.  Plain Tab stays
/// text inside a multiline edit, so this is the keyboard's way
/// back out of one to the controls before it.
const KEY_SHIFT_TAB: u8 = 0xa8;
/// Ctrl over the navigation keys and Space, and Shift over Page
/// Up/Down: a multi-selection list view moves its focus without
/// choosing (Ctrl+arrow), toggles the focused row (Ctrl+Space) and
/// grows a range by a page (Shift+Page).  One byte per combination
/// from both keyboards, like the Shift bytes above; anywhere that
/// is not a program window the desktop hands back the plain key.
const KEY_CTRL_UP: u8 = 0xa9;
const KEY_CTRL_DOWN: u8 = 0xaa;
const KEY_CTRL_HOME: u8 = 0xab;
const KEY_CTRL_END: u8 = 0xac;
const KEY_CTRL_SPACE: u8 = 0xad;
const KEY_SHIFT_PAGE_UP: u8 = 0xae;
const KEY_SHIFT_PAGE_DOWN: u8 = 0xaf;
/// Windows-key arrows, in Windows' own meanings: Left/Right snap
/// to a side (the opposite arrow undoes that snap), Up maximises
/// or steps a snapped window upward, Down steps it back down and
/// minimises a normal window, and Shift+Down restores a snapped
/// or maximised window to the rectangle it had before.  Shift or
/// Shift with Left/Right would mean another monitor; Flow drives
/// one display, so that combination is swallowed by the keyboard
/// paths, never reinterpreted.  Ctrl with Left/Right is the
/// virtual-desktop move below.
const KEY_WIN_LEFT: u8 = 0xb0;
const KEY_WIN_RIGHT: u8 = 0xb1;
const KEY_WIN_UP: u8 = 0xb2;
const KEY_WIN_DOWN: u8 = 0xb3;
const KEY_WIN_SHIFT_DOWN: u8 = 0xb4;
/// Win+Tab, Windows' Task View: the current virtual desktop's
/// open windows themselves, chosen by pointer or keyboard, with
/// the desktops themselves along the panel's bottom.
const KEY_WIN_TAB: u8 = 0xb5;
/// Shift+Win+Up stretches the active window to the work area's
/// top and bottom without changing its x or width, as on Windows.
const KEY_WIN_SHIFT_UP: u8 = 0xb6;
/// Virtual desktops, in Windows' own meanings: Win+Ctrl+D creates
/// one and moves to it, Win+Ctrl+Left/Right move between them
/// (no wrap at either end), Win+Ctrl+F4 closes the current one
/// and its windows move to the desktop on its left.
const KEY_WIN_CTRL_D: u8 = 0xb7;
const KEY_WIN_CTRL_LEFT: u8 = 0xb8;
const KEY_WIN_CTRL_RIGHT: u8 = 0xb9;
const KEY_WIN_CTRL_F4: u8 = 0xba;
/// Win+Z, Windows' Snap Layouts for the active window.  The
/// desktop also opens the same layouts from a hover on the
/// maximise button, as Windows does; choosing a zone is a real
/// placement, never a picture of one.
const KEY_WIN_Z: u8 = 0xbb;

/// Where one top-level window sits in Flow's one-display work
/// area.  The desktop's own windows and the two Windows programs
/// window share these states and transitions, so Win+arrows mean
/// the same thing on both.  A non-normal placement always keeps
/// the exact normal rectangle beside it for restore.
const PLACE_NORMAL: u8 = 0;
const PLACE_MAXIMISED: u8 = 1;
const PLACE_LEFT: u8 = 2;
const PLACE_RIGHT: u8 = 3;
const PLACE_TOP_LEFT: u8 = 4;
const PLACE_TOP_RIGHT: u8 = 5;
const PLACE_BOTTOM_LEFT: u8 = 6;
const PLACE_BOTTOM_RIGHT: u8 = 7;
/// Shift+Win+Up's full-height stretch at the window's own x/width.
const PLACE_VERTICAL: u8 = 8;

/// The placement a Windows-key arrow asks for.  `None` is the one
/// outcome that is not a placement: Win+Down on a normal (or
/// bottom-quarter) window minimises it.  Pressing toward a side
/// the window already fills is a no-op here because the next
/// step in Windows is another monitor, and Flow drives one
/// display; it is never wrapped to the opposite side.
fn placement_after(current: u8, key: u8) -> Option<u8> {
    Some(match (key, current) {
        (KEY_WIN_LEFT, PLACE_NORMAL | PLACE_MAXIMISED) => PLACE_LEFT,
        (KEY_WIN_LEFT, PLACE_RIGHT | PLACE_TOP_RIGHT | PLACE_BOTTOM_RIGHT) => PLACE_NORMAL,
        (KEY_WIN_LEFT, place) => place,
        (KEY_WIN_RIGHT, PLACE_NORMAL | PLACE_MAXIMISED) => PLACE_RIGHT,
        (KEY_WIN_RIGHT, PLACE_LEFT | PLACE_TOP_LEFT | PLACE_BOTTOM_LEFT) => PLACE_NORMAL,
        (KEY_WIN_RIGHT, place) => place,
        (KEY_WIN_UP, PLACE_NORMAL | PLACE_VERTICAL | PLACE_TOP_LEFT | PLACE_TOP_RIGHT) => PLACE_MAXIMISED,
        (KEY_WIN_UP, PLACE_LEFT) => PLACE_TOP_LEFT,
        (KEY_WIN_UP, PLACE_RIGHT) => PLACE_TOP_RIGHT,
        (KEY_WIN_UP, PLACE_BOTTOM_LEFT) => PLACE_LEFT,
        (KEY_WIN_UP, PLACE_BOTTOM_RIGHT) => PLACE_RIGHT,
        (KEY_WIN_UP, place) => place,
        (KEY_WIN_DOWN, PLACE_MAXIMISED | PLACE_VERTICAL) => PLACE_NORMAL,
        (KEY_WIN_DOWN, PLACE_TOP_LEFT) => PLACE_LEFT,
        (KEY_WIN_DOWN, PLACE_TOP_RIGHT) => PLACE_RIGHT,
        (KEY_WIN_DOWN, PLACE_LEFT) => PLACE_BOTTOM_LEFT,
        (KEY_WIN_DOWN, PLACE_RIGHT) => PLACE_BOTTOM_RIGHT,
        (KEY_WIN_DOWN, _) => return None,
        (KEY_WIN_SHIFT_DOWN, _) => PLACE_NORMAL,
        (KEY_WIN_SHIFT_UP, PLACE_NORMAL) => PLACE_VERTICAL,
        (KEY_WIN_SHIFT_UP, PLACE_TOP_LEFT | PLACE_BOTTOM_LEFT) => PLACE_LEFT,
        (KEY_WIN_SHIFT_UP, PLACE_TOP_RIGHT | PLACE_BOTTOM_RIGHT) => PLACE_RIGHT,
        (KEY_WIN_SHIFT_UP, place) => place,
        (_, place) => place,
    })
}

/// The rectangle for a placement in Flow's work area: below the
/// agreed top bar and above the Dock, the same area the frame's
/// maximise button has always used.  Halves and quarters split
/// that area exactly, with any odd pixel going to the right or
/// bottom piece so the pieces still meet.
fn placement_rect(place: u8, width: i32, height: i32) -> (i32, i32, i32, i32) {
    let (x, y) = (24, 52);
    let w = (width - 48).max(1);
    let h = (height - 164).max(1);
    let left_w = (w / 2).max(1);
    let top_h = (h / 2).max(1);
    match place {
        PLACE_LEFT => (x, y, left_w, h),
        PLACE_RIGHT => (x + left_w, y, w - left_w, h),
        PLACE_TOP_LEFT => (x, y, left_w, top_h),
        PLACE_TOP_RIGHT => (x + left_w, y, w - left_w, top_h),
        PLACE_BOTTOM_LEFT => (x, y + top_h, left_w, h - top_h),
        PLACE_BOTTOM_RIGHT => (x + left_w, y + top_h, w - left_w, h - top_h),
        _ => (x, y, w, h),
    }
}

/// The Windows-key letter shortcuts Flow really has, by the plain
/// (unshifted) letter.  Anything else is swallowed by the callers
/// rather than typed, so an unsupported Win combination can never
/// leak a letter into a document or a password field.
fn win_shortcut(letter: u8, shift: bool, ctrl: bool) -> Option<u8> {
    if ctrl {
        // The one Win+Ctrl letter Windows gives virtual desktops;
        // every other Win+Ctrl letter is swallowed by the callers.
        return (letter == b'd' && !shift).then_some(KEY_WIN_CTRL_D);
    }
    Some(match (letter, shift) {
        (b'd', false) => KEY_WIN_D,
        (b'e', false) => KEY_WIN_E,
        (b'i', false) => KEY_WIN_I,
        (b'l', false) => KEY_WIN_L,
        (b'm', false) => KEY_WIN_M,
        (b'm', true) => KEY_WIN_SHIFT_M,
        (b'r', false) => KEY_WIN_R,
        (b's', false) => KEY_WIN_S,
        (b's', true) => KEY_WIN_SHIFT_S,
        (b'v', false) => KEY_WIN_V,
        (b'z', false) => KEY_WIN_Z,
        _ => return None,
    })
}

/// Input queues between interrupt handlers (the only producers) and
/// the desktop task (the only consumer).  Single CPU, one writer and
/// one reader per queue, and the head is published after the entry is
/// written, so no lock is needed.  A full queue drops the newest
/// event rather than blocking an interrupt.
const KEY_QUEUE: usize = 128;
static mut KEY_EVENTS: [u8; KEY_QUEUE] = [0; KEY_QUEUE];
static KEY_HEAD: AtomicUsize = AtomicUsize::new(0);
static KEY_TAIL: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy)]
struct MouseEvent {
    dx: i32,
    dy: i32,
    buttons: u8,
    /// HID wheel steps, positive up.  Always 0 from the standard
    /// three-byte PS/2 packet; a USB mouse that sends the fourth
    /// report byte fills it.
    wheel: i32,
    /// MOD_CTRL / MOD_SHIFT as reported when this event was queued.
    modifiers: u8,
}
const MOUSE_QUEUE: usize = 128;
static mut MOUSE_EVENTS: [MouseEvent; MOUSE_QUEUE] = [MouseEvent {
    dx: 0,
    dy: 0,
    buttons: 0,
    wheel: 0,
    modifiers: 0,
}; MOUSE_QUEUE];
static MOUSE_HEAD: AtomicUsize = AtomicUsize::new(0);
static MOUSE_TAIL: AtomicUsize = AtomicUsize::new(0);
static MOUSE_PRESENT: AtomicBool = AtomicBool::new(false);
/// The i8042 answered at boot (false with QEMU i8042=off); the
/// Settings driver page says only what was actually found.
static I8042_PRESENT: AtomicBool = AtomicBool::new(false);
static MOUSE_PACKETS: AtomicU64 = AtomicU64::new(0);
static mut MOUSE_PACKET: [u8; 4] = [0; 4];
/// The PS/2 mouse answered the IntelliMouse knock with device id 3,
/// so its packets carry a fourth, wheel byte.  False keeps the plain
/// three-byte mouse exactly as it was.
static MOUSE_WHEEL: AtomicBool = AtomicBool::new(false);
static mut MOUSE_INDEX: usize = 0;

fn push_key_event(key: u8) {
    let head = KEY_HEAD.load(Ordering::SeqCst);
    if head.wrapping_sub(KEY_TAIL.load(Ordering::SeqCst)) >= KEY_QUEUE {
        return;
    }
    unsafe { (*ptr::addr_of_mut!(KEY_EVENTS))[head % KEY_QUEUE] = key };
    KEY_HEAD.store(head + 1, Ordering::SeqCst);
}

fn pop_key_event() -> Option<u8> {
    let tail = KEY_TAIL.load(Ordering::SeqCst);
    if tail == KEY_HEAD.load(Ordering::SeqCst) {
        return None;
    }
    let key = unsafe { (*ptr::addr_of!(KEY_EVENTS))[tail % KEY_QUEUE] };
    KEY_TAIL.store(tail + 1, Ordering::SeqCst);
    Some(key)
}

fn push_mouse_event(dx: i32, dy: i32, buttons: u8, wheel: i32) {
    let head = MOUSE_HEAD.load(Ordering::SeqCst);
    if head.wrapping_sub(MOUSE_TAIL.load(Ordering::SeqCst)) >= MOUSE_QUEUE {
        return;
    }
    unsafe {
        (*ptr::addr_of_mut!(MOUSE_EVENTS))[head % MOUSE_QUEUE] = MouseEvent {
            dx,
            dy,
            buttons,
            wheel,
            modifiers: PS2_MODIFIERS.load(Ordering::SeqCst)
                | USB_MODIFIERS.load(Ordering::SeqCst),
        }
    };
    MOUSE_HEAD.store(head + 1, Ordering::SeqCst);
}

fn pop_mouse_event() -> Option<MouseEvent> {
    let tail = MOUSE_TAIL.load(Ordering::SeqCst);
    if tail == MOUSE_HEAD.load(Ordering::SeqCst) {
        return None;
    }
    let event = unsafe { (*ptr::addr_of!(MOUSE_EVENTS))[tail % MOUSE_QUEUE] };
    MOUSE_TAIL.store(tail + 1, Ordering::SeqCst);
    Some(event)
}

#[no_mangle]
extern "C" fn flow_on_breakpoint(context: u64) -> u64 {
    BREAKPOINTS.fetch_add(1, Ordering::SeqCst);
    if let Some(next) = procs::on_user_exception(context, 3, 0) {
        return next;
    }
    context
}

/// Returns the context to resume: the same one until the scheduler
/// is switched on, then the next task's, every tick.
#[no_mangle]
extern "C" fn flow_on_timer(interrupted: u64) -> u64 {
    TICKS.fetch_add(1, Ordering::SeqCst);
    audio::preview_timer();
    usb::poll(); // xHCI event ring; a no-op until enumeration is done
    unsafe { io::outb(0x20, 0x20) }; // EOI, before switching away
    tasks::schedule(interrupted)
}

/// A CPU exception other than a page fault.  Ring 3 loses only its
/// own process; a kernel exception is reported and remains fatal.
#[no_mangle]
extern "C" fn flow_on_exception(context: u64, vector: u64) -> u64 {
    let error = if matches!(vector, 10..=13 | 17) {
        unsafe { *((context + 160) as *const u64) }
    } else {
        0
    };
    if let Some(next) = procs::on_user_exception(context, vector, error) {
        return next;
    }
    serial::write(b"\nFLOW KERNEL EXCEPTION vector=");
    serial::num(vector);
    serial::write(b" error=");
    serial::num(error);
    serial::write(b" rip=");
    serial::num(unsafe { *((context + 120) as *const u64) });
    serial::write(b"\n");
    halt();
}

#[no_mangle]
extern "C" fn flow_on_keyboard() {
    let status = unsafe { io::inb(0x64) };
    if status & 0x01 != 0 && status & 0x20 == 0 {
        let code = unsafe { io::inb(0x60) };
        keyboard_scancode(code);
    }
    unsafe { io::outb(0x20, 0x20) }; // EOI
}

/// IRQ12: assemble PS/2 packets -- three bytes, or four with the
/// wheel byte when the mouse answered the IntelliMouse knock.  Only bytes the
/// controller marks auxiliary are ours; a keyboard byte at the front
/// of the shared output buffer is left for IRQ1.
#[no_mangle]
extern "C" fn flow_on_mouse() {
    loop {
        let status = unsafe { io::inb(0x64) };
        if status & 0x21 != 0x21 {
            break;
        }
        let byte = unsafe { io::inb(0x60) };
        unsafe {
            if MOUSE_INDEX == 0 && byte & 0x08 == 0 {
                continue; // headers always set bit 3; resynchronise
            }
            (*ptr::addr_of_mut!(MOUSE_PACKET))[MOUSE_INDEX] = byte;
            MOUSE_INDEX += 1;
            if MOUSE_INDEX == if MOUSE_WHEEL.load(Ordering::SeqCst) { 4 } else { 3 } {
                MOUSE_INDEX = 0;
                let packet = *ptr::addr_of!(MOUSE_PACKET);
                let flags = packet[0];
                // Overflow packets carry no trustworthy movement.
                let (dx, dy) = if flags & 0xc0 != 0 {
                    (0, 0)
                } else {
                    (
                        packet[1] as i32 - (((flags as i32) << 4) & 0x100),
                        packet[2] as i32 - (((flags as i32) << 3) & 0x100),
                    )
                };
                MOUSE_PACKETS.fetch_add(1, Ordering::SeqCst);
                // PS/2 counts up, the screen counts down; the wheel
                // byte is positive away from the user, which is how
                // our events (and the HID report's) already count.
                let wheel = if MOUSE_WHEEL.load(Ordering::SeqCst) {
                    packet[3] as i8 as i32
                } else { 0 };
                push_mouse_event(dx, -dy, flags & 0x07, wheel);
            }
        }
    }
    unsafe {
        io::outb(0xa0, 0x20); // EOI slave, then master
        io::outb(0x20, 0x20);
    }
}

/// PS/2 set-1 scancodes (the controller translates for us), US layout.
/// Events are ASCII plus 8 (backspace), 9 (tab), 10 (enter), 27 (escape),
/// 127 (delete), control letters (Ctrl+S is 19), 0x81..0x88 for
/// up/down/left/right/home/end/page-up/page-down, 0xf2 (the F2
/// keyboard-layout key) and the KEY_* shortcut bytes above: left or
/// right Alt and Windows keys (the extended 0x5b/0x5c), PrintScreen
/// (extended 0x37, its fake-shift bytes ignored), Ctrl+Shift+Esc and
/// Shift+Delete.  The Windows key alone fires on release, only when
/// no key was pressed under it.  A key under Alt or Windows that is
/// not a shortcut Flow has is swallowed, never typed; Fn keys never
/// reach an i8042 at all (the embedded controller owns them), so no
/// Fn, fan or vendor shortcut is claimed here.
fn keyboard_scancode(code: u8) {
    keyboard_scancode_inner(code);
    // Published after every byte, releases included, so the next
    // mouse packet carries the state this keyboard really left.
    let held = unsafe {
        (if CTRL { MOD_CTRL } else { 0 }) | (if SHIFT { MOD_SHIFT } else { 0 })
    };
    PS2_MODIFIERS.store(held, Ordering::SeqCst);
}

fn keyboard_scancode_inner(code: u8) {
    const ROWS: &[&[u8]] = &[
        b"1234567890-=",
        b"qwertyuiop[]",
        b"asdfghjkl;'`",
        b"zxcvbnm,./",
    ];
    const SHIFTED: &[&[u8]] = &[
        b"!@#$%^&*()_+",
        b"QWERTYUIOP{}",
        b"ASDFGHJKL:\"~",
        b"ZXCVBNM<>?",
    ];
    const STARTS: [u8; 4] = [0x02, 0x10, 0x1e, 0x2c];
    unsafe {
        if code == 0xe0 {
            EXTENDED = true;
            return;
        }
        if EXTENDED {
            EXTENDED = false;
            match code {
                0x1d => CTRL = true,
                0x9d => CTRL = false,
                0x38 => ALT = true, // right Alt
                0xb8 => ALT = false,
                0x5b | 0x5c => {
                    WIN = true;
                    WIN_USED = false;
                }
                0xdb | 0xdc => {
                    if WIN && !WIN_USED {
                        push_key_event(KEY_WIN);
                    }
                    WIN = false;
                }
                // PrintScreen make is E0 2A E0 37; the fake shift
                // falls through below and changes nothing.
                0x37 if WIN || ALT => WIN_USED = true, // no Alt+PrintScreen window shot
                0x37 => push_key_event(KEY_PRINT_SCREEN),
                0x53 if WIN || ALT => WIN_USED = true,
                0x53 => push_key_event(if SHIFT { KEY_SHIFT_DELETE } else { 127 }),
                0x50 if ALT && !WIN && !SHIFT => push_key_event(KEY_ALT_DOWN),
                0x4b if WIN && !ALT && !SHIFT && CTRL => {
                    WIN_USED = true;
                    push_key_event(KEY_WIN_CTRL_LEFT);
                }
                0x4d if WIN && !ALT && !SHIFT && CTRL => {
                    WIN_USED = true;
                    push_key_event(KEY_WIN_CTRL_RIGHT);
                }
                0x4b if WIN && !ALT && !SHIFT && !CTRL => {
                    WIN_USED = true;
                    push_key_event(KEY_WIN_LEFT);
                }
                0x4d if WIN && !ALT && !SHIFT && !CTRL => {
                    WIN_USED = true;
                    push_key_event(KEY_WIN_RIGHT);
                }
                0x48 if WIN && !ALT && !CTRL => {
                    WIN_USED = true;
                    push_key_event(if SHIFT { KEY_WIN_SHIFT_UP } else { KEY_WIN_UP });
                }
                0x50 if WIN && !ALT && !CTRL => {
                    WIN_USED = true;
                    push_key_event(if SHIFT { KEY_WIN_SHIFT_DOWN } else { KEY_WIN_DOWN });
                }
                0x48 | 0x50 | 0x4b | 0x4d | 0x47 | 0x4f | 0x49 | 0x51 | 0x1c if WIN || ALT => {
                    // Win+Shift+Left/Right would mean another
                    // monitor, and Flow drives one display; other
                    // Alt+arrows are not Flow
                    // shortcuts either.  The combination ends here
                    // instead of moving a cursor the user did not
                    // ask to move.  Alt+Down above is the one
                    // exception, for a focused toolbar's drop-down.
                    WIN_USED = true;
                }
                0x48 => push_key_event(if SHIFT { KEY_SHIFT_UP } else if CTRL { KEY_CTRL_UP } else { 0x81 }),
                0x50 => push_key_event(if SHIFT { KEY_SHIFT_DOWN } else if CTRL { KEY_CTRL_DOWN } else { 0x82 }),
                0x4b => push_key_event(if SHIFT { KEY_SHIFT_LEFT } else { 0x83 }),
                0x4d => push_key_event(if SHIFT { KEY_SHIFT_RIGHT } else { 0x84 }),
                0x47 => push_key_event(if SHIFT { KEY_SHIFT_HOME } else if CTRL { KEY_CTRL_HOME } else { 0x85 }),
                0x4f => push_key_event(if SHIFT { KEY_SHIFT_END } else if CTRL { KEY_CTRL_END } else { 0x86 }),
                0x49 => push_key_event(if SHIFT { KEY_SHIFT_PAGE_UP } else { 0x87 }), // page up
                0x51 => push_key_event(if SHIFT { KEY_SHIFT_PAGE_DOWN } else { 0x88 }), // page down
                0x1c => push_key_event(10),   // keypad enter
                _ => {}
            }
            return;
        }
        match code {
            0x2a | 0x36 => SHIFT = true,
            0xaa | 0xb6 => SHIFT = false,
            0x1d => CTRL = true,
            0x9d => CTRL = false,
            0x38 => ALT = true, // left Alt
            0xb8 => ALT = false,
            0x0f if ALT => push_key_event(if SHIFT {
                KEY_ALT_SHIFT_TAB
            } else {
                KEY_ALT_TAB
            }),
            0x0f if WIN && !ALT && !SHIFT && !CTRL => {
                WIN_USED = true;
                push_key_event(KEY_WIN_TAB);
            }
            0x0f if SHIFT && !WIN => push_key_event(KEY_SHIFT_TAB),
            0x01 if CTRL && SHIFT => push_key_event(KEY_CTRL_SHIFT_ESC),
            0x3e if WIN && CTRL && !ALT && !SHIFT => {
                WIN_USED = true;
                push_key_event(KEY_WIN_CTRL_F4);
            }
            0x3e if ALT => push_key_event(KEY_ALT_F4), // F4
            _ if WIN || ALT => {
                WIN_USED = true;
                if WIN && !ALT && code < 0x80 {
                    // The plain letter decides, so Win+Shift+S is
                    // the screenshot and not a capital S anywhere.
                    for (row, start) in ROWS.iter().zip(STARTS) {
                        if code >= start && (code - start) < row.len() as u8 {
                            if let Some(event) = win_shortcut(row[(code - start) as usize], SHIFT, CTRL) {
                                push_key_event(event);
                            }
                        }
                    }
                }
            }
            0x0e => push_key_event(8),
            0x0f => push_key_event(9), // tab, between account fields
            0x39 => push_key_event(if CTRL { KEY_CTRL_SPACE } else { b' ' }),
            0x1c => push_key_event(10),
            0x01 => push_key_event(27),
            0x3c => push_key_event(0xf2),
            c if c < 0x80 => {
                let rows = if SHIFT { SHIFTED } else { ROWS };
                for (row, start) in rows.iter().zip(STARTS) {
                    if c >= start && (c - start) < row.len() as u8 {
                        let key = row[(c - start) as usize];
                        if CTRL && key.is_ascii_alphabetic() {
                            push_key_event(key.to_ascii_lowercase() & 0x1f);
                        } else {
                            push_key_event(key);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn load_tables() {
    unsafe {
        // TSS descriptor in GDT slots 5-6, I/O bitmap base past the end.
        let tss = ptr::addr_of!(TSS) as u64;
        (&mut *ptr::addr_of_mut!(TSS))[102..104].copy_from_slice(&104u16.to_le_bytes());
        let gdt_entries = &mut *ptr::addr_of_mut!(GDT);
        gdt_entries[5] = 103
            | ((tss & 0xffff) << 16)
            | (((tss >> 16) & 0xff) << 32)
            | (0x89u64 << 40) // present, available 64-bit TSS
            | (((tss >> 24) & 0xff) << 56);
        gdt_entries[6] = tss >> 32;
        let gdt = TablePtr {
            limit: (core::mem::size_of_val(&*ptr::addr_of!(GDT)) - 1) as u16,
            base: ptr::addr_of!(GDT) as u64,
        };
        flow_load_gdt(&gdt);
        asm!("ltr ax", in("ax") 0x28u16, options(nomem, nostack));
        let idt = &mut *ptr::addr_of_mut!(IDT);
        for e in idt.iter_mut() {
            *e = IdtEntry::interrupt(flow_isr_default as *const () as usize as u64);
        }
        idt[3] = IdtEntry::interrupt(flow_isr_breakpoint as *const () as usize as u64);
        idt[14] = IdtEntry::interrupt(flow_isr_page_fault as *const () as usize as u64);
        for (vector, handler) in [
            (0, flow_isr_exception_0 as *const () as usize as u64),
            (5, flow_isr_exception_5 as *const () as usize as u64),
            (6, flow_isr_exception_6 as *const () as usize as u64),
            (7, flow_isr_exception_7 as *const () as usize as u64),
            (10, flow_isr_exception_10 as *const () as usize as u64),
            (11, flow_isr_exception_11 as *const () as usize as u64),
            (12, flow_isr_exception_12 as *const () as usize as u64),
            (13, flow_isr_exception_13 as *const () as usize as u64),
            (16, flow_isr_exception_16 as *const () as usize as u64),
            (17, flow_isr_exception_17 as *const () as usize as u64),
            (19, flow_isr_exception_19 as *const () as usize as u64),
        ] {
            idt[vector] = IdtEntry::interrupt(handler);
        }
        idt[0x20] = IdtEntry::interrupt(flow_isr_timer as *const () as usize as u64);
        idt[0x21] = IdtEntry::interrupt(flow_isr_keyboard as *const () as usize as u64);
        idt[0x2c] = IdtEntry::interrupt(flow_isr_mouse as *const () as usize as u64);
        idt[0x80] = IdtEntry::user_interrupt(flow_isr_syscall as *const () as usize as u64);
        let ptr = TablePtr {
            limit: (core::mem::size_of_val(&*ptr::addr_of!(IDT)) - 1) as u16,
            base: ptr::addr_of!(IDT) as u64,
        };
        asm!("lidt [{}]", in(reg) &ptr, options(nostack));
    }
}

/// Remap the legacy PICs to 0x20/0x28 and unmask timer, keyboard and mouse.
fn init_pic_pit_keyboard() {
    unsafe {
        io::outb(0x20, 0x11);
        io::wait();
        io::outb(0xa0, 0x11);
        io::wait();
        io::outb(0x21, 0x20);
        io::wait();
        io::outb(0xa1, 0x28);
        io::wait();
        io::outb(0x21, 0x04);
        io::wait();
        io::outb(0xa1, 0x02);
        io::wait();
        io::outb(0x21, 0x01);
        io::wait();
        io::outb(0xa1, 0x01);
        io::wait();
        io::outb(0x21, 0xf8); // IRQ0 timer, IRQ1 keyboard, IRQ2 cascade
        io::outb(0xa1, 0xef); // IRQ12 PS/2 mouse only

        // PIT channel 0, square wave, 1193182 / 11932 = 100 Hz.
        io::outb(0x43, 0x36);
        io::outb(0x40, (11932 & 0xff) as u8);
        io::outb(0x40, (11932 >> 8) as u8);

        // No i8042 at all (QEMU i8042=off, or a modern machine that
        // dropped it): the status port floats high.  USB carries the
        // input then, and nothing below may spin on a missing chip.
        if io::inb(0x64) == 0xff {
            serial::write(b"PS/2: no i8042 controller\n");
            return;
        }
        I8042_PRESENT.store(true, Ordering::SeqCst);

        // PS/2: both ports on, IRQ1 + IRQ12 on, translation to set 1.
        let cmd = |c: u8| {
            for _ in 0..100_000 {
                if io::inb(0x64) & 0x02 == 0 {
                    break;
                }
            }
            io::outb(0x64, c);
        };
        let data = |c: u8| {
            for _ in 0..100_000 {
                if io::inb(0x64) & 0x02 == 0 {
                    break;
                }
            }
            io::outb(0x60, c);
        };
        let read = || {
            for _ in 0..100_000 {
                if io::inb(0x64) & 0x01 != 0 {
                    return Some(io::inb(0x60));
                }
            }
            None
        };
        for _ in 0..256 {
            if io::inb(0x64) & 0x01 == 0 {
                break;
            }
            let _ = io::inb(0x60); // flush whatever firmware left
        }
        cmd(0x20);
        let config = read().unwrap_or(0x47);
        cmd(0xa8); // enable auxiliary (mouse) port
        cmd(0xae); // enable keyboard port
        cmd(0x60);
        data((config | 0x43) & !0x30); // IRQ1+IRQ12+translation, clocks on
        data(0xf4); // keyboard: start scanning
        let _ = read(); // its acknowledgement, if it sent one
                        // Mouse commands go through the controller's 0xd4 prefix and
                        // must be acknowledged; no acknowledgement, no mouse claimed.
        let mouse_cmd = |c: u8| {
            cmd(0xd4);
            data(c);
            read() == Some(0xfa)
        };
        // Defaults, then the IntelliMouse knock every wheel mouse
        // since 1996 answers: sample rates 200, 100, 80, and the
        // device id comes back 3 instead of 0.  A plain mouse says
        // 0 and stays three bytes; nothing here is claimed from the
        // knock alone, only from the id the mouse itself returned.
        let mut present = mouse_cmd(0xf6);
        let mut wheel = false;
        if present {
            for rate in [200u8, 100, 80] {
                present &= mouse_cmd(0xf3) && mouse_cmd(rate);
            }
            if present && mouse_cmd(0xf2) {
                wheel = read() == Some(3);
            }
            let _ = mouse_cmd(0xf3) && mouse_cmd(100); // a sane rate either way
            present &= mouse_cmd(0xf4); // report
        }
        MOUSE_WHEEL.store(present && wheel, Ordering::SeqCst);
        MOUSE_PRESENT.store(present, Ordering::SeqCst);
        serial::write(if present && wheel {
            b"PS/2 mouse on IRQ12: IntelliMouse id 3, wheel byte on\n"
        } else if present {
            b"PS/2 mouse on IRQ12: defaults + reporting acknowledged, no wheel\n"
        } else {
            b"PS/2 mouse: no acknowledgement, desktop without a pointer\n"
        });
    }
}

// ---- paging --------------------------------------------------------------------
//
// Our own x86_64 tables, built before interrupts exist and loaded into
// CR3 with the CPU still quiet. The map is identity (virtual ==
// physical), which keeps every pointer the loader collected valid,
// but the permissions are real and deliberately narrow:
//
//   * only memory the kernel can name is mapped at all: loader code
//     and data, conventional RAM, ACPI tables (read-only), persistent
//     memory and the framebuffer. Boot-services, runtime, reserved
//     and MMIO regions we never touch stay unmapped, as does the
//     null page. Port I/O (PIC, PIT, PS/2, serial) needs no mapping.
//   * the kernel image gets W^X from its own PE sections: .text
//     read+execute, .rdata read-only, .data read/write+NX, headers
//     read-only, gaps between sections unmapped.
//   * everything else is NX data. The lowest page of the kernel
//     stack and of every task stack is an unmapped guard.
//   * the framebuffer is write-combining where PAT exists.
//
// Three deliberate faults after the switch -- reading a guard page,
// writing a read-only page, executing an NX page -- are caught by
// the #14 handler and reported, so "protected" is proven, not
// asserted. An unexpected fault prints CR2/error/RIP and halts.

mod paging {
    use super::*;
    use core::sync::atomic::AtomicBool;

    const PRESENT: u64 = 1;
    const WRITABLE: u64 = 1 << 1;
    const USER: u64 = 1 << 2;
    const WRITE_THROUGH: u64 = 1 << 3;
    const NO_CACHE: u64 = 1 << 4;
    const PAT: u64 = 1 << 7;
    const NX: u64 = 1 << 63;
    const ADDR: u64 = 0x000f_ffff_ffff_f000;

    pub struct Info {
        pub root: u64,
        pub mapped_pages: u64,
        pub tables: u64,
        pub nx: bool,
        pub write_combining: bool,
        pub wx: bool,
        pub faults_caught: u64,
    }

    struct Mapper {
        root: u64,
        five_level: bool,
        tables: u64,
        mapped: u64,
        nx: u64, // the NX bit, or 0 where the CPU has none
    }

    impl Mapper {
        fn table(&mut self, frames: &mut Frames) -> Option<u64> {
            let frame = frames.alloc(1)?;
            unsafe { ptr::write_bytes(frame as *mut u8, 0, PAGE as usize) };
            self.tables += 1;
            Some(frame)
        }

        /// The leaf entry for `virt`, creating tables on the way when
        /// asked. Intermediate entries stay writable and executable;
        /// permissions live in the leaf, where they can differ per page.
        fn leaf(
            &mut self,
            frames: &mut Frames,
            virt: u64,
            create: bool,
            user_path: bool,
        ) -> Option<*mut u64> {
            let shifts: &[u32] = if self.five_level {
                &[48, 39, 30, 21]
            } else {
                &[39, 30, 21]
            };
            let mut table = self.root;
            for shift in shifts {
                let index = ((virt >> shift) & 0x1ff) as usize;
                let entry = (table as *mut u64).wrapping_add(index);
                let value = unsafe { *entry };
                if value & PRESENT == 0 {
                    if !create {
                        return None;
                    }
                    let next = self.table(frames)?;
                    unsafe {
                        *entry =
                            (next & ADDR) | PRESENT | WRITABLE | if user_path { USER } else { 0 }
                    };
                    table = next;
                } else {
                    // The CPU wants USER at every level. Setting it on
                    // a shared intermediate exposes nothing by itself:
                    // kernel leaves below it stay supervisor-only.
                    if user_path {
                        unsafe { *entry |= USER };
                    }
                    table = value & ADDR;
                }
            }
            Some((table as *mut u64).wrapping_add(((virt >> 12) & 0x1ff) as usize))
        }

        fn map(&mut self, frames: &mut Frames, addr: u64, flags: u64) -> Option<()> {
            let addr = addr & !0xfff;
            let leaf = self.leaf(frames, addr, true, false)?;
            if unsafe { *leaf } & PRESENT == 0 {
                self.mapped += 1;
            }
            unsafe { *leaf = (addr & ADDR) | PRESENT | flags };
            Some(())
        }

        fn unmap(&mut self, frames: &mut Frames, addr: u64) {
            if let Some(leaf) = self.leaf(frames, addr & !0xfff, false, false) {
                if unsafe { *leaf } & PRESENT != 0 {
                    self.mapped -= 1;
                }
                unsafe { *leaf = 0 };
            }
        }

        fn range(&mut self, frames: &mut Frames, start: u64, end: u64, flags: u64) -> Option<()> {
            let mut addr = start & !0xfff;
            let end = end.div_ceil(PAGE) * PAGE;
            while addr < end {
                if addr != 0 {
                    self.map(frames, addr, flags)?;
                }
                addr += PAGE;
            }
            Some(())
        }
    }

    impl Mapper {
        fn map_to(&mut self, frames: &mut Frames, virt: u64, phys: u64, flags: u64) -> Option<()> {
            let leaf = self.leaf(frames, virt & !0xfff, true, flags & USER != 0)?;
            unsafe { *leaf = (phys & ADDR) | PRESENT | flags };
            Some(())
        }
    }

    /// One user process's address space: a private root table whose
    /// kernel half is copied from the kernel's own root (supervisor
    /// leaves, shared lower tables, the usual arrangement), plus
    /// private tables for the process's user pages. Two processes
    /// can hold different physical pages at the same user address,
    /// and neither can name a kernel page from ring 3.
    pub struct AddressSpace {
        m: Mapper,
    }

    impl AddressSpace {
        pub fn new(kernel_root: u64, frames: &mut Frames, nx: bool) -> Option<Self> {
            let mut m = Mapper {
                root: 0,
                five_level: cr4() & (1 << 12) != 0,
                tables: 0,
                mapped: 0,
                nx: if nx { NX } else { 0 },
            };
            m.root = m.table(frames)?;
            unsafe {
                ptr::copy_nonoverlapping(kernel_root as *const u8, m.root as *mut u8, PAGE as usize)
            };
            Some(AddressSpace { m })
        }

        pub fn root(&self) -> u64 {
            self.m.root
        }

        /// The same tables again, for mapping one more image
        /// (a runtime LoadLibrary DLL) into a running process.
        pub fn from_root(root: u64, nx: bool) -> Self {
            AddressSpace {
                m: Mapper {
                    root,
                    five_level: cr4() & (1 << 12) != 0,
                    tables: 0,
                    mapped: 0,
                    nx: if nx { NX } else { 0 },
                },
            }
        }

        pub fn map_user(
            &mut self,
            frames: &mut Frames,
            virt: u64,
            phys: u64,
            writable: bool,
            executable: bool,
        ) -> Option<()> {
            let flags =
                USER | if writable { WRITABLE } else { 0 } | if executable { 0 } else { self.m.nx };
            self.m.map_to(frames, virt, phys, flags)
        }
    }

    fn cr4() -> u64 {
        let value: u64;
        unsafe { asm!("mov {}, cr4", out(reg) value, options(nomem, nostack)) };
        value
    }

    /// W^X for the kernel image from its own PE sections. Returns
    /// false when the headers do not parse, in which case the whole
    /// image is mapped read/write/execute and the screen says so --
    /// a kernel that cannot read itself should not pretend.
    fn map_image(m: &mut Mapper, frames: &mut Frames, info: &BootInfo) -> Option<bool> {
        let base = info.image_base;
        let read16 = |at: u64| unsafe { (at as *const u16).read_unaligned() };
        let read32 = |at: u64| unsafe { (at as *const u32).read_unaligned() };
        let parsed = (|| -> Option<Sections> {
            if base == 0 || read16(base) != 0x5a4d {
                return None;
            }
            let pe = base + read32(base + 0x3c) as u64;
            if pe + 24 > base + info.image_size || read32(pe) != 0x0000_4550 {
                return None;
            }
            let count = read16(pe + 6) as usize;
            let optional = read16(pe + 20) as u64;
            if count == 0 || count > 16 {
                return None;
            }
            let mut sections = Sections {
                items: [(0, 0, 0); 16],
                count: 0,
            };
            for i in 0..count {
                let s = pe + 24 + optional + (i as u64) * 40;
                let size = read32(s + 8) as u64;
                let va = read32(s + 12) as u64;
                let characteristics = read32(s + 36);
                if size > 0 && va < info.image_size {
                    sections.items[sections.count] = (va, size, characteristics);
                    sections.count += 1;
                }
            }
            (sections.count > 0).then_some(sections)
        })();

        // Start from nothing, so gaps between sections stay unmapped.
        let mut addr = base & !0xfff;
        while addr < base + info.image_size {
            m.unmap(frames, addr);
            addr += PAGE;
        }
        match parsed {
            Some(sections) => {
                m.map(frames, base, m.nx)?; // headers: read-only
                let mut wx = true;
                for (va, size, characteristics) in sections.items[..sections.count].iter() {
                    let write = characteristics & 0x8000_0000 != 0;
                    let execute = characteristics & 0x2000_0000 != 0;
                    wx &= !(write && execute);
                    let flags =
                        (if write { WRITABLE } else { 0 }) | (if execute { 0 } else { m.nx });
                    m.range(frames, base + va, base + va + size, flags)?;
                }
                Some(wx)
            }
            None => {
                m.range(frames, base, base + info.image_size, WRITABLE)?;
                Some(false)
            }
        }
    }

    struct Sections {
        items: [(u64, u64, u32); 16],
        count: usize,
    }

    /// Build the tables, switch CR3, and prove the protections.
    /// `guards` are pages to leave unmapped; `ro_page` and `nx_page`
    /// are frames owned by the caller for the fault probes.
    pub fn activate(
        info: &BootInfo,
        frames: &mut Frames,
        guards: &[u64],
        ro_page: u64,
        nx_page: u64,
        mmio: &[(u64, u64)],
        framebuffers: &[(u64, u64)],
    ) -> Option<Info> {
        let nx_supported = core::arch::x86_64::__cpuid(0x8000_0000).eax >= 0x8000_0001
            && core::arch::x86_64::__cpuid(0x8000_0001).edx & (1 << 20) != 0;
        let pat = core::arch::x86_64::__cpuid(1).edx & (1 << 16) != 0;
        let mut m = Mapper {
            root: 0,
            five_level: cr4() & (1 << 12) != 0,
            tables: 0,
            mapped: 0,
            nx: if nx_supported { NX } else { 0 },
        };
        m.root = m.table(frames)?;
        let rw = WRITABLE | m.nx;

        let entries = info.map_size / info.descriptor_size.max(1);
        for i in 0..entries {
            let d = unsafe {
                &*((info.map as usize + i * info.descriptor_size) as *const MemoryDescriptor)
            };
            let flags = match d.kind {
                1 | 2 | 7 | 14 => rw, // loader code/data, conventional, persistent
                9 | 10 => m.nx,       // ACPI reclaim/NVS: readable, not writable
                _ => continue,        // firmware, reserved, MMIO: not ours, not mapped
            };
            if d.pages > 0 {
                m.range(
                    frames,
                    d.physical_start.max(PAGE),
                    d.physical_start + d.pages * PAGE,
                    flags,
                )?;
            }
        }

        let fb_bytes = info
            .frame_buffer_size
            .max(info.stride as u64 * info.height as u64 * 4);
        let fb_flags = rw | if pat { PAT } else { NO_CACHE | WRITE_THROUGH };
        m.range(
            frames,
            info.frame_buffer,
            info.frame_buffer + fb_bytes,
            fb_flags,
        )?;

        // A display driver's own framebuffer pages, when they are
        // not already inside the GOP mapping above, on exactly the
        // GOP framebuffer's terms: write-combining, supervisor-only,
        // the frame's pages and never all of VRAM.  Discovery has
        // already refused any partial overlap with GOP.
        for (base, bytes) in framebuffers {
            m.range(frames, *base, *base + *bytes, fb_flags)?;
        }

        // Exactly the device windows PCI discovery named (AHCI
        // ABARs, NVMe/e1000/xHCI/HDA BAR0s) plus any page a verified
        // ACPI register lives on, uncached and supervisor-only; all
        // other MMIO stays unmapped.
        for (base, bytes) in mmio {
            m.range(frames, *base, *base + *bytes, rw | NO_CACHE | WRITE_THROUGH)?;
        }

        let wx = map_image(&mut m, frames, info)?;
        for guard in guards {
            m.unmap(frames, *guard);
        }
        m.map(frames, ro_page, m.nx)?; // read-only probe page
        m.map(frames, nx_page, rw)?; // NX probe page (holds a RET)

        // The switch itself: interrupts are still off, WP on so
        // ring 0 honours read-only pages, NXE on before any NX bit
        // is read, PGE cleared so no firmware global entry survives.
        unsafe {
            asm!("cli", options(nomem, nostack));
            if nx_supported {
                let (low, high): (u32, u32);
                asm!("rdmsr", in("ecx") 0xc000_0080u32, out("eax") low, out("edx") high,
                     options(nomem, nostack));
                asm!("wrmsr", in("ecx") 0xc000_0080u32, in("eax") low | (1 << 11),
                     in("edx") high, options(nomem, nostack));
            }
            let cr0: u64;
            asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack));
            asm!("mov cr0, {}", in(reg) cr0 | (1 << 16), options(nostack));
            asm!("mov cr4, {}", in(reg) cr4() & !(1 << 7), options(nostack));
            asm!("mov cr3, {}", in(reg) m.root, options(nostack));
        }

        // Prove it, one deliberate fault at a time.
        let mut caught = 0;
        let probes: [(&[u8], u64, u8); 3] = [
            (
                b"guard read",
                guards.first().copied().unwrap_or(0) + 0x100,
                0,
            ),
            (b"read-only write", ro_page + 64, 1),
            (b"NX execute", nx_page, 2),
        ];
        for (name, addr, kind) in probes {
            if kind == 2 && !nx_supported {
                serial::write(b"paging probe NX execute skipped: CPU has no NX\n");
                continue;
            }
            match probe(addr, kind) {
                Some(error) => {
                    caught += 1;
                    serial::write(b"paging probe ");
                    serial::write(name);
                    serial::write(b" faulted as expected, error=");
                    serial::num(error);
                    serial::write(b"\n");
                }
                None => {
                    serial::write(b"paging probe ");
                    serial::write(name);
                    serial::write(b" DID NOT FAULT\n");
                }
            }
        }

        Some(Info {
            root: m.root,
            mapped_pages: m.mapped,
            tables: m.tables,
            nx: nx_supported,
            write_combining: pat,
            wx,
            faults_caught: caught,
        })
    }

    // ---- deliberate faults, caught ------------------------------------------

    static EXPECTED: AtomicBool = AtomicBool::new(false);
    static EXPECTED_ADDR: AtomicU64 = AtomicU64::new(0);
    static LAST_ERROR: AtomicU64 = AtomicU64::new(0);

    #[no_mangle]
    static mut FLOW_FAULT_RECOVERY: u64 = 0;

    extern "C" {
        fn flow_probe_read(addr: u64);
        fn flow_probe_write(addr: u64);
        fn flow_probe_call(addr: u64);
    }

    global_asm!(
        r#"
        .globl flow_probe_read
        flow_probe_read:
            lea rax, [rip + 2f]
            mov [rip + FLOW_FAULT_RECOVERY], rax
            mov rax, [rcx]
        2:  ret
        .globl flow_probe_write
        flow_probe_write:
            lea rax, [rip + 2f]
            mov [rip + FLOW_FAULT_RECOVERY], rax
            mov qword ptr [rcx], 1
        2:  ret
        .globl flow_probe_call
        flow_probe_call:
            lea rax, [rip + 2f]
            mov [rip + FLOW_FAULT_RECOVERY], rax
            call rcx
        2:  ret
        "#
    );

    fn probe(addr: u64, kind: u8) -> Option<u64> {
        EXPECTED_ADDR.store(addr, Ordering::SeqCst);
        EXPECTED.store(true, Ordering::SeqCst);
        unsafe {
            match kind {
                0 => flow_probe_read(addr),
                1 => flow_probe_write(addr),
                _ => flow_probe_call(addr),
            }
        }
        // The handler clears EXPECTED when it catches the fault.
        if EXPECTED.swap(false, Ordering::SeqCst) {
            None
        } else {
            Some(LAST_ERROR.load(Ordering::SeqCst))
        }
    }

    /// The stub hands over a scheduler context (saved registers,
    /// then RIP/CS/RFLAGS/RSP/SS at +120, error code at +160) and
    /// resumes whatever context comes back.
    #[no_mangle]
    extern "C" fn flow_on_page_fault(context: u64) -> u64 {
        let cr2: u64;
        unsafe { asm!("mov {}, cr2", out(reg) cr2, options(nomem, nostack)) };
        let error = unsafe { *((context + 160) as *const u64) };
        if EXPECTED.load(Ordering::SeqCst) && cr2 == EXPECTED_ADDR.load(Ordering::SeqCst) {
            LAST_ERROR.store(error, Ordering::SeqCst);
            EXPECTED.store(false, Ordering::SeqCst);
            unsafe { *((context + 120) as *mut u64) = FLOW_FAULT_RECOVERY };
            return context;
        }
        // A ring-3 fault kills that process, never the kernel.
        if let Some(next) = procs::on_user_fault(context, cr2, error) {
            return next;
        }
        serial::write(b"\nFLOW KERNEL PAGE FAULT cr2=");
        serial::num(cr2);
        serial::write(b" error=");
        serial::num(error);
        serial::write(b" rip=");
        serial::num(unsafe { *((context + 120) as *const u64) });
        serial::write(b"\n");
        halt();
    }
}

// ---- kernel tasks ----------------------------------------------------------------
//
// Four ring-0 tasks -- the UI loop, two counters and idle -- plus the
// user processes below and two EXEs' bounded extra threads,
// switched preemptively by the PIT interrupt itself, normally one tick
// each in round-robin order. Every entry carries its CR3 and kernel stack, so a
// switch is also an address-space switch and a TSS RSP0 update.
// Kernel tasks share the kernel tables; processes bring their own,
// and an EXE's threads share that EXE's CR3 while keeping private
// user stacks, kernel stacks, contexts and FPU state.

mod tasks {
    use super::*;
    use core::sync::atomic::AtomicBool;

    pub static A: AtomicU64 = AtomicU64::new(0);
    pub static B: AtomicU64 = AtomicU64::new(0);
    pub static IDLE: AtomicU64 = AtomicU64::new(0);
    pub static SWITCHES: AtomicU64 = AtomicU64::new(0);
    pub static FPU_ENABLED: AtomicBool = AtomicBool::new(false);
    pub static FPU_CHECKS: AtomicU64 = AtomicU64::new(0);
    pub static FPU_FAILURES: AtomicU64 = AtomicU64::new(0);

    /// One FXSAVE64 image: x87, MMX, XMM0-15, MXCSR and the x87
    /// pointers.  FXSAVE requires 16-byte alignment.
    #[repr(align(16))]
    #[derive(Clone, Copy)]
    struct FpuState(#[allow(dead_code)] [u8; 512]);

    /// 4 kernel tasks + 3 embedded processes + two EXEs, each with
    /// a main thread and 8 bounded extra threads.
    pub const MAX_ENTRIES: usize = 25;
    static mut FPU_STATES: [FpuState; MAX_ENTRIES] = [FpuState([0; 512]); MAX_ENTRIES];
    static mut FPU_CLEAN: FpuState = FpuState([0; 512]);
    static FPU_CANARIES_ENABLED: AtomicBool = AtomicBool::new(false);

    fn fpu_state_at(index: usize) -> u64 {
        unsafe { (ptr::addr_of_mut!(FPU_STATES) as *mut FpuState).add(index) as u64 }
    }

    /// Enable x87/SSE for tasks and capture one clean state for every
    /// slot.  CR0.EM/TS are cleared and MP/NE set; CR4.OSFXSR and
    /// OSXMMEXCPT are set.  CR4.OSXSAVE is deliberately cleared:
    /// FXSAVE64 does not preserve AVX/YMM or newer state, so those
    /// instructions fault instead of silently losing registers.
    /// Without CPUID FXSR the stub pointer stays zero and no FPU
    /// preservation is claimed.
    pub fn init_fpu() {
        let ecx: u32;
        let edx: u32;
        unsafe {
            asm!(
                "xchg rbx, {tmp}",
                "cpuid",
                "xchg rbx, {tmp}",
                tmp = inout(reg) 0u64 => _,
                inlateout("eax") 1u32 => _,
                lateout("ecx") ecx,
                lateout("edx") edx,
                options(nomem, nostack)
            );
        }
        let _ = ecx;
        if edx & (1 << 24) == 0 {
            serial::write(b"fpu: CPUID has no FXSR; per-task FPU state disabled\n");
            return;
        }
        unsafe {
            let cr0: u64;
            asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack));
            let cr0 = (cr0 & !((1 << 2) | (1 << 3))) | (1 << 1) | (1 << 5);
            asm!("mov cr0, {}", in(reg) cr0, options(nomem, nostack));
            let cr4: u64;
            asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack));
            let cr4 = (cr4 | (1 << 9) | (1 << 10)) & !(1 << 18);
            asm!("mov cr4, {}", in(reg) cr4, options(nomem, nostack));

            let mxcsr = 0x1f80u32; // every SSE exception masked
            asm!(
                "fninit",
                "ldmxcsr [{mxcsr}]",
                mxcsr = in(reg) &mxcsr,
                options(nostack)
            );
            asm!(
                "fxsave64 [{state}]",
                state = in(reg) ptr::addr_of_mut!(FPU_CLEAN) as u64,
                options(nostack)
            );
            let clean = *ptr::addr_of!(FPU_CLEAN);
            *ptr::addr_of_mut!(FPU_STATES) = [clean; MAX_ENTRIES];
            FLOW_FPU_CURRENT = fpu_state_at(0);
        }
        FPU_ENABLED.store(true, Ordering::SeqCst);
        // The counter canaries use XMM15 and SSE2 integer moves.
        FPU_CANARIES_ENABLED.store(edx & (1 << 26) != 0, Ordering::SeqCst);
        serial::write(
            b"fpu: FXSAVE64/FXRSTOR64 per task, x87/SSE enabled, clean state, AVX/XSAVE off\n",
        );
    }

    // Distinct live canaries for the two counter tasks.  They are not
    // a boot-only assertion: A and B keep different XMM0, XMM15 and
    // x87 values across timer switches and check them for as long as
    // the kernel runs.  A user FPU test can therefore prove that the
    // other tasks really were holding different state.
    #[repr(align(16))]
    #[derive(Clone, Copy)]
    struct FpuCanary([u64; 5]);

    static FPU_CANARIES: [FpuCanary; 2] = [
        FpuCanary([
            0xa0a0_a0a0_1111_2222,
            0xa1a1_a1a1_3333_4444,
            0xa2a2_a2a2_5555_6666,
            0xa3a3_a3a3_7777_8888,
            0x400c_0000_0000_0000, // x87 double 3.5
        ]),
        FpuCanary([
            0xb0b0_b0b0_9999_aaaa,
            0xb1b1_b1b1_bbbb_cccc,
            0xb2b2_b2b2_dddd_eeee,
            0xb3b3_b3b3_1234_5678,
            0xbff4_0000_0000_0000, // x87 double -1.25
        ]),
    ];
    static mut FPU_SCRATCH: [FpuCanary; 2] = [FpuCanary([0; 5]); 2];

    fn load_fpu_canary(index: usize) {
        if !FPU_CANARIES_ENABLED.load(Ordering::SeqCst) {
            return;
        }
        let values = unsafe { (ptr::addr_of!(FPU_CANARIES) as *const FpuCanary).add(index) as u64 };
        unsafe {
            asm!(
                "movdqa xmm0, [{values}]",
                "movdqa xmm15, [{values} + 16]",
                "fld qword ptr [{values} + 32]",
                values = in(reg) values,
                options(nostack)
            );
        }
    }

    fn check_fpu_canary(index: usize) {
        if !FPU_CANARIES_ENABLED.load(Ordering::SeqCst) {
            return;
        }
        let scratch =
            unsafe { (ptr::addr_of_mut!(FPU_SCRATCH) as *mut FpuCanary).add(index) as u64 };
        unsafe {
            asm!(
                "movdqa [{scratch}], xmm0",
                "movdqa [{scratch} + 16], xmm15",
                "fstp qword ptr [{scratch} + 32]",
                scratch = in(reg) scratch,
                options(nostack)
            );
        }
        let ok = unsafe { (*ptr::addr_of!(FPU_SCRATCH))[index].0 == FPU_CANARIES[index].0 };
        FPU_CHECKS.fetch_add(1, Ordering::SeqCst);
        if !ok {
            FPU_FAILURES.fetch_add(1, Ordering::SeqCst);
        }
        // The comparison itself is ordinary compiled code and may use
        // SSE, so establish the canary again only after it is done.
        load_fpu_canary(index);
    }

    /// One schedulable thing: a kernel task, a user process, or one
    /// extra thread of the EXE process. The context always lives on a
    /// kernel stack (for ring 3, its private one, where the CPU
    /// landed through TSS RSP0), so it stays mapped whichever CR3 is
    /// loaded. `thread` is the bounded Win32 thread slot; the EXE's
    /// main thread and every other entry leave it `None`, which is
    /// what keeps a fresh EXE load from ever landing in a thread slot.
    #[derive(Clone, Copy)]
    struct Entry {
        context: u64,
        cr3: u64,
        /// IA32_GS_BASE for this entry: the TEB of a PE thread, zero
        /// for kernel tasks and the embedded processes.  The kernel
        /// itself never reads GS (checked in the built binary), so a
        /// user TEB base surviving into an interrupt handler is inert;
        /// switch_to still rewrites it on every switch, so no task
        /// ever runs ring 3 with a sibling's TEB.
        gs_base: u64,
        kernel_stack_top: u64,
        alive: bool,
        user: Option<usize>,
        thread: Option<usize>,
        wake_boost: WakeBoost,
        /// PIT ticks charged while this entry was the interrupted
        /// one, and times the scheduler switched to it.  A tick is
        /// 10 ms of scheduled time, not a cycle counter: idle's hlt
        /// is charged too, and work with interrupts off is charged
        /// to whoever the next tick interrupts.
        ticks: u64,
        runs: u64,
    }

    /// A PE thread gets at most one extra PIT slice per round after
    /// a pending object wait is satisfied. Yielding gives it up.
    #[derive(Clone, Copy)]
    struct WakeBoost {
        disabled: bool,
        pending: bool,
        extra: bool,
    }
    const NORMAL_BOOST: WakeBoost = WakeBoost { disabled: false, pending: false, extra: false };

    /// One scheduler entry as the desktop may see it: no context,
    /// CR3 or stack address leaves this module.
    #[derive(Clone, Copy)]
    pub struct TaskInfo {
        pub alive: bool,
        pub user: Option<usize>,
        pub thread: Option<usize>,
        pub ticks: u64,
        pub runs: u64,
    }

    pub const NO_TASK: TaskInfo = TaskInfo {
        alive: false,
        user: None,
        thread: None,
        ticks: 0,
        runs: 0,
    };

    const EMPTY: Entry = Entry {
        context: 0,
        cr3: 0,
        gs_base: 0,
        kernel_stack_top: 0,
        alive: false,
        user: None,
        thread: None,
        wake_boost: NORMAL_BOOST,
        ticks: 0,
        runs: 0,
    };

    static ENABLED: AtomicBool = AtomicBool::new(false);
    static mut ENTRIES: [Entry; MAX_ENTRIES] = [EMPTY; MAX_ENTRIES];
    static mut COUNT: usize = 0;
    static mut CURRENT: usize = 0;

    fn switch_to(next: usize) -> u64 {
        unsafe {
            CURRENT = next;
            if FLOW_FPU_CURRENT != 0 {
                // The stub already FXSAVE64'd the old task before the
                // handler; it will FXRSTOR64 this one on the way out.
                FLOW_FPU_CURRENT = fpu_state_at(next);
            }
            ENTRIES[next].runs += 1;
            let e = ENTRIES[next];
            SWITCHES.fetch_add(1, Ordering::SeqCst);
            if e.kernel_stack_top != 0 {
                set_tss_rsp0(e.kernel_stack_top);
            }
            // Every address space maps the kernel the same way, so
            // this stack and this code survive the switch. No PCID
            // yet: a full TLB flush at 100 Hz is honestly cheap here.
            asm!("mov cr3, {}", in(reg) e.cr3, options(nostack));
            // The incoming entry's GS base: a PE thread's TEB, or
            // zero for everything else.  Written unconditionally --
            // one wrmsr per switch is cheaper than trusting that the
            // last ring-3 program left GS where it found it.
            asm!(
                "wrmsr",
                in("ecx") 0xc000_0101u32,
                in("eax") e.gs_base as u32,
                in("edx") (e.gs_base >> 32) as u32,
                options(nostack)
            );
            e.context
        }
    }

    fn pick_next() -> usize {
        unsafe {
            for step in 1..=COUNT {
                let i = (CURRENT + step) % COUNT;
                if ENTRIES[i].alive {
                    return i;
                }
            }
            CURRENT // unreachable while the kernel tasks live
        }
    }

    /// Find the already validated PE handle's scheduler entry. These
    /// operations run inside the Win32 interrupt gate on one CPU.
    pub fn thread_wake_boost(process: usize, thread: Option<usize>, disable: Option<bool>) -> Option<bool> {
        let entry = unsafe { (&mut ENTRIES[..COUNT]).iter_mut().find(|entry| {
            entry.user == Some(process) && entry.thread == thread
        }) }?;
        if let Some(value) = disable {
            entry.wake_boost.disabled = value;
            if value { entry.wake_boost.pending = false; }
        }
        Some(entry.wake_boost.disabled)
    }

    pub fn object_wait_completed() {
        let boost = unsafe { &mut (*ptr::addr_of_mut!(ENTRIES))[CURRENT].wake_boost };
        if !boost.disabled && !boost.extra {
            boost.pending = true;
        }
    }

    /// Called from the timer interrupt with interrupts off, which is
    /// the only lock a single CPU needs here.
    pub fn schedule(interrupted: u64) -> u64 {
        if !ENABLED.load(Ordering::SeqCst) {
            return interrupted;
        }
        unsafe {
            ENTRIES[CURRENT].context = interrupted;
            let entry = &mut (*ptr::addr_of_mut!(ENTRIES))[CURRENT];
            entry.ticks += 1;
            if entry.wake_boost.pending && !entry.wake_boost.extra {
                entry.wake_boost.pending = false;
                entry.wake_boost.extra = true;
                // Continue the same saved context and address space.
                return interrupted;
            }
            entry.wake_boost.extra = false;
        }
        switch_to(pick_next())
    }

    /// Copy every entry's public facts.  The caller holds
    /// interrupts off, so the table cannot change under the copy.
    pub fn snapshot(out: &mut [TaskInfo; MAX_ENTRIES]) -> usize {
        unsafe {
            for (dst, e) in out.iter_mut().zip(ENTRIES[..COUNT].iter()) {
                *dst = TaskInfo {
                    alive: e.alive,
                    user: e.user,
                    thread: e.thread,
                    ticks: e.ticks,
                    runs: e.runs,
                };
            }
            COUNT
        }
    }

    /// Stop another process's entries without switching: the task
    /// manager ending the EXE from the desktop.  Interrupts are off
    /// and the current entry is never the target, so no sibling can
    /// be observed half-stopped and no context is resumed.
    pub fn stop_process(process: usize) -> usize {
        unsafe {
            if ENTRIES[CURRENT].user == Some(process) {
                return 0;
            }
            let mut stopped = 0;
            for entry in (&mut ENTRIES[..COUNT]).iter_mut() {
                if entry.user == Some(process) && entry.alive {
                    entry.alive = false;
                    stopped += 1;
                }
            }
            stopped
        }
    }

    pub fn yield_current(context: u64) -> u64 {
        unsafe {
            let entry = &mut (*ptr::addr_of_mut!(ENTRIES))[CURRENT];
            entry.context = context;
            entry.wake_boost.pending = false;
            entry.wake_boost.extra = false;
        }
        switch_to(pick_next())
    }

    /// The current task never runs again; resume someone else.
    pub fn terminate_current() -> u64 {
        unsafe { ENTRIES[CURRENT].alive = false };
        switch_to(pick_next())
    }

    /// No entry of this process ever runs again: ExitProcess and a
    /// ring-3 crash take the main thread and every extra thread with
    /// them, whichever of them asked or faulted.  The caller holds
    /// interrupts off (a syscall or exception gate), so no sibling
    /// can be observed half-killed.
    pub fn terminate_process(process: usize) -> u64 {
        unsafe {
            for entry in (&mut ENTRIES[..COUNT]).iter_mut() {
                if entry.user == Some(process) {
                    entry.alive = false;
                }
            }
        }
        switch_to(pick_next())
    }

    pub fn current_user() -> Option<usize> {
        unsafe { ENTRIES[CURRENT].user }
    }

    /// The bounded Win32 thread slot running now, or `None` for the
    /// EXE's main thread (and for everything that is not the EXE).
    pub fn current_thread() -> Option<usize> {
        unsafe { ENTRIES[CURRENT].thread }
    }

    /// A stack that looks exactly like a task the timer interrupted:
    /// fifteen saved registers under a CPU frame, so the first switch
    /// to it needs no special case in the stub.
    fn context(stack: u64, size: u64, entry: extern "C" fn() -> !) -> u64 {
        // MS ABI entry: rsp % 16 == 8, return address and 32 bytes of
        // shadow space above it. The tasks never return, but the
        // compiler may still rely on the alignment.
        let entry_rsp = stack + size - 40;
        let mut sp = entry_rsp;
        let mut push = |value: u64| {
            sp -= 8;
            unsafe { (sp as *mut u64).write(value) };
        };
        push(0x10); // SS
        push(entry_rsp);
        push(0x202); // RFLAGS: interrupts on
        push(0x08); // CS
        push(entry as usize as u64);
        for _ in 0..15 {
            push(0); // rax..r15, popped in reverse by the stub
        }
        sp
    }

    extern "C" fn counter_a() -> ! {
        load_fpu_canary(0);
        let mut rounds = 0u32;
        loop {
            A.fetch_add(1, Ordering::SeqCst);
            for _ in 0..30_000 {
                core::hint::spin_loop();
            }
            rounds += 1;
            if rounds % 32 == 0 {
                check_fpu_canary(0);
            }
        }
    }

    extern "C" fn counter_b() -> ! {
        load_fpu_canary(1);
        let mut rounds = 0u32;
        loop {
            B.fetch_add(1, Ordering::SeqCst);
            for _ in 0..47_000 {
                core::hint::spin_loop();
            }
            rounds += 1;
            if rounds % 32 == 0 {
                check_fpu_canary(1);
            }
        }
    }

    extern "C" fn idle() -> ! {
        loop {
            IDLE.fetch_add(1, Ordering::SeqCst);
            unsafe { asm!("hlt", options(nomem, nostack)) };
        }
    }

    /// `stacks` are the usable stack bases for A, B and idle; task 0
    /// is the caller, whose context the first tick will save.
    pub fn init(stacks: [u64; 3], size: u64, kernel_cr3: u64, ui_stack_top: u64) {
        unsafe {
            ENTRIES[0] = Entry {
                context: 0,
                cr3: kernel_cr3,
                gs_base: 0,
                kernel_stack_top: ui_stack_top,
                alive: true,
                user: None,
                thread: None,
                wake_boost: NORMAL_BOOST,
                ticks: 0,
                runs: 0,
            };
            for (i, entry) in [counter_a as extern "C" fn() -> !, counter_b, idle]
                .iter()
                .enumerate()
            {
                ENTRIES[i + 1] = Entry {
                    context: context(stacks[i], size, *entry),
                    cr3: kernel_cr3,
                    gs_base: 0,
                    kernel_stack_top: stacks[i] + size,
                    alive: true,
                    user: None,
                    thread: None,
                    wake_boost: NORMAL_BOOST,
                    ticks: 0,
                    runs: 0,
                };
            }
            COUNT = 4;
        }
    }

    pub fn add_user(context: u64, cr3: u64, kernel_stack_top: u64, process: usize) {
        add_user_state(context, cr3, kernel_stack_top, process, None, true);
    }

    /// A reserved user slot the scheduler must not run until the
    /// desktop has loaded a program into it.
    pub fn add_user_dormant(context: u64, cr3: u64, kernel_stack_top: u64, process: usize) {
        add_user_state(context, cr3, kernel_stack_top, process, None, false);
    }

    /// One reserved extra-thread slot of the EXE process, dormant
    /// until CreateThread installs a context in it.  Reserved at
    /// boot, with its own guarded kernel stack, so creating a thread
    /// never has to grow the scheduler or find a stack.
    pub fn add_thread_dormant(cr3: u64, kernel_stack_top: u64, process: usize, slot: usize) {
        add_user_state(0, cr3, kernel_stack_top, process, Some(slot), false);
    }

    fn add_user_state(
        context: u64,
        cr3: u64,
        kernel_stack_top: u64,
        process: usize,
        thread: Option<usize>,
        alive: bool,
    ) {
        unsafe {
            ENTRIES[COUNT] = Entry {
                context,
                cr3,
                gs_base: 0,
                kernel_stack_top,
                alive,
                user: Some(process),
                thread,
                wake_boost: NORMAL_BOOST,
                ticks: 0,
                runs: 0,
            };
            COUNT += 1;
        }
    }

    /// Install a freshly built address space in a dead or dormant
    /// user slot and make it schedulable, with a clean FPU state.
    /// The caller holds interrupts off, so the timer cannot observe
    /// a half-updated entry or the previous program's tables.
    pub fn install_user(
        process: usize,
        context: u64,
        cr3: u64,
        kernel_stack_top: u64,
        gs_base: u64,
    ) -> bool {
        install(process, None, context, cr3, kernel_stack_top, gs_base)
    }

    /// The same, for one bounded extra thread of the running EXE: the
    /// process's own CR3, the slot's private kernel stack, and a
    /// clean FPU state, installed while the creating syscall holds
    /// interrupts off.
    pub fn install_thread(
        process: usize,
        slot: usize,
        context: u64,
        cr3: u64,
        kernel_stack_top: u64,
        gs_base: u64,
    ) -> bool {
        install(process, Some(slot), context, cr3, kernel_stack_top, gs_base)
    }

    fn install(
        process: usize,
        thread: Option<usize>,
        context: u64,
        cr3: u64,
        kernel_stack_top: u64,
        gs_base: u64,
    ) -> bool {
        unsafe {
            if thread.is_none() {
                // A fresh main thread is a fresh program: dormant
                // sibling slots must not show the last program's
                // ticks or runs under the new name.
                for entry in (&mut ENTRIES[..COUNT]).iter_mut() {
                    if entry.user == Some(process) {
                        entry.ticks = 0;
                        entry.runs = 0;
                    }
                }
            }
            for (index, entry) in (&mut ENTRIES[..COUNT]).iter_mut().enumerate() {
                if entry.user == Some(process) && entry.thread == thread {
                    if entry.alive {
                        return false;
                    }
                    entry.context = context;
                    entry.cr3 = cr3;
                    entry.gs_base = gs_base;
                    entry.kernel_stack_top = kernel_stack_top;
                    // A reused slot is a new program or thread: its
                    // accounting starts at zero, never inherited.
                    entry.ticks = 0;
                    entry.runs = 0;
                    entry.wake_boost = NORMAL_BOOST;
                    if FLOW_FPU_CURRENT != 0 {
                        (*ptr::addr_of_mut!(FPU_STATES))[index] = *ptr::addr_of!(FPU_CLEAN);
                    }
                    entry.alive = true;
                    return true;
                }
            }
            false
        }
    }

    pub fn start() {
        ENABLED.store(true, Ordering::SeqCst);
    }
}

// ---- user processes ----------------------------------------------------------------
//
// Three embedded ring-3 processes, each with private page tables,
// private code/data/stack frames at the *same* user addresses, and a
// private kernel stack behind a guard page, plus two reusable PE
// process slots loaded from FLOWDATA on demand. The embedded program
// is original assembly in this binary below; its data page tells each
// copy who it is. Process 1 first reads HELLO.TXT from the data disk
// through the read_file system call, then counts forever through
// syscalls. Process 3 exits cleanly at three. Process 2 counts to
// five, then deliberately reads the
// kernel image address it was handed: the page is supervisor-only in
// its own tables, so the CPU faults, the kernel kills just that
// process, and everything else keeps running. That fault is the
// isolation proof, on screen and on serial.
//
// System calls, `int 0x80` (chosen over SYSCALL/SYSRET for now: one
// gate, the CPU switches stacks through the TSS for us, and the stub
// is the scheduler's own context shape). Number in RAX, arguments in
// RDI/RSI, result in RAX, every other register preserved:
//   1 write(ptr, len)  -> bytes written, or u64::MAX; the buffer
//                         must lie inside the caller's own regions
//   2 ticks()          -> PIT ticks since boot (100 Hz)
//   3 yield()          -> 0, after everyone else has had a turn
//   4 exit(code)       -> never returns
//   5 report(counter)  -> 0; publishes the counter to the status screen
//   6 read_file(path, buf, len in RDX) -> bytes read, or u64::MAX;
//                         read-only FAT32, path NUL-terminated, the
//                         buffer must be in the caller's writable pages
//   7 win32(operation, twelve-word argument block) -> the Win32
//                         return value; PE processes only, see win32.rs
//   8 exit_thread(code) -> never returns; the EXE's ExitThread and
//                         a thread procedure's return both land here.
//                         The last thread out ends the process with
//                         its own code, as on Windows
//   9 gpu(operation, twelve-word argument block) -> a handle, zero,
//                         or a negative error; PE processes only.
//                         Flow's native VirtIO-GPU contexts and 2D
//                         resources (gpu.rs, tools/win32/flow_gpu.h):
//                         checked uploads from the caller's own
//                         pages and an exclusive fullscreen present,
//                         never DirectX and never 3D

mod procs {
    use super::*;

    pub const CODE: u64 = 0x0000_4000_0000_0000;
    const DATA: u64 = CODE + 0x1_0000;
    const STACK_TOP: u64 = CODE + 0x10_0000;
    const STACK_PAGES: u64 = 4;

    pub const PE_PROCESS: usize = 3;
    pub const PE_SLOTS: usize = 2;
    pub const PROCESSES: usize = 5;
    /// Fixed frames for one EXE and its up to four DLLs.  Boot asks
    /// for 256 MiB per slot and takes the largest tier the machine
    /// really holds (224/192/160/128/96/64/48/32/24/16/8/2 MiB), split
    /// honestly between the two programs; each slot remembers what
    /// it really got.  Mapped headers/sections (streamed from
    /// disk, no whole-file copy), page tables, a 1 MiB main stack,
    /// four 256 KiB thread stacks, command line, the two memory
    /// arenas below and PEB/TEB pages all come from it.  Images
    /// that together exhaust it are refused cleanly.  A slot's
    /// pool is reset wholesale before every load attempt in that
    /// slot, including after a refusal, exit or fault, so runs
    /// cannot leak frames and one program's load never reclaims
    /// the other's pages.
    pub const PE_POOL_PAGES: u64 = 65_536; // 256 MiB per slot

    /// One memory arena's pages, sized from what the pool really
    /// has left after this program's image and stacks: half the
    /// remainder each for VirtualAlloc and the heap, keeping a
    /// 16 MiB reserve for the PEB/TEBs, COM tables, the Map
    /// arena, TLS/loader pages, page tables and DLLs loaded at
    /// runtime, capped at the 72 MiB ceilings in pe.rs.  A small
    /// program on the 192 MiB pool gets about 72+72 MiB; a
    /// 64 MiB image still gets about 56+56 beside it; smaller
    /// machines keep running smaller programs instead of every
    /// load dying on arenas it cannot hold.
    pub fn arena_pages(remaining_pages: u64) -> u64 {
        (remaining_pages.saturating_sub(4096) / 2)
            .min(pe::VIRTUAL_PAGES)
            .min(pe::HEAP_PAGES)
    }

    pub fn pe_process(slot: usize) -> usize { PE_PROCESS + slot }
    pub fn pe_slot(process: usize) -> Option<usize> {
        (PE_PROCESS..PE_PROCESS + PE_SLOTS).contains(&process)
            .then_some(process - PE_PROCESS)
    }
    pub fn is_pe(process: usize) -> bool { pe_slot(process).is_some() }
    // Leave an unmapped gap after the largest supported image.
    const _: () = assert!(pe::MAX_EXE_IMAGE < 0x1000_0000 - PE_STACK_PAGES * PAGE);
    const PE_STACK_TOP: u64 = pe::BASE + 0x1000_0000;
    const PE_STACK_PAGES: u64 = 256; // 1 MiB
    /// Extra Win32 threads one EXE may hold at once, main thread not
    /// counted.  Eight is the whole promise: scheduler entries, FPU
    /// states, guarded kernel stacks and guarded user stacks are all
    /// reserved for exactly these slots, and a ninth CreateThread is
    /// refused rather than queued or faked.
    pub const PE_THREADS: usize = 8;
    /// Each PE slot's identity, as the TEB ClientId and
    /// GetCurrentProcessId report it: slot 0 is pid 400 with main
    /// thread 100, slot 1 is pid 404 with main thread 200, and
    /// extra threads step by four inside their own hundred, so
    /// two running programs never share a pid or a thread id.
    pub fn pe_pid(slot: usize) -> u32 { 400 + slot as u32 * 4 }
    pub fn pe_main_thread_id(slot: usize) -> u32 { 100 + slot as u32 * 100 }
    pub const PE_THREAD_STACK_BYTES: u64 = 256 * 1024;
    /// Thread stacks sit above the main stack, one 512 KiB stride
    /// apart: 256 KiB mapped read/write NX at the top of the stride,
    /// and the page under it -- the guard -- never mapped at all, so
    /// a stack that runs away faults in ring 3 instead of walking
    /// into a sibling's stack or the image.
    const PE_THREAD_STACKS: u64 = pe::BASE + 0x1010_0000;
    const PE_THREAD_STACK_STRIDE: u64 = 0x8_0000;

    /// (low, top) of one thread slot's user stack.
    fn thread_stack(slot: usize) -> (u64, u64) {
        let top = PE_THREAD_STACKS + (slot as u64 + 1) * PE_THREAD_STACK_STRIDE;
        (top - PE_THREAD_STACK_BYTES, top)
    }

    pub static COUNTERS: [AtomicU64; PROCESSES] = [const { AtomicU64::new(0) }; PROCESSES];
    /// 0 not started, 1 running, 2 exited, 3 killed by an
    /// exception, 4 ended by the user from the task manager.
    pub static STATES: [AtomicU64; PROCESSES] = [const { AtomicU64::new(0) }; PROCESSES];
    pub static FAULT_ERRORS: [AtomicU64; PROCESSES] = [const { AtomicU64::new(0) }; PROCESSES];
    pub static FAULT_VECTORS: [AtomicU64; PROCESSES] = [const { AtomicU64::new(0) }; PROCESSES];
    pub static EXIT_CODES: [AtomicU64; PROCESSES] = [const { AtomicU64::new(0) }; PROCESSES];
    pub static SYSCALLS: AtomicU64 = AtomicU64::new(0);
    /// What the current or last EXE printed, kept for the desktop.
    /// 4 KiB since the C runtime round: an ordinary C program's
    /// printf output is routinely longer than the old 256 bytes,
    /// and cutting it on screen while the serial log had it all
    /// was a real limit, not a detail.  Past 4 KiB the desktop
    /// keeps the start and the serial log still gets everything.
    pub const PE_OUTPUT_MAX: usize = 4096;
    pub static PE_OUTPUT_LENS: [AtomicUsize; PE_SLOTS] =
        [const { AtomicUsize::new(0) }; PE_SLOTS];
    pub static mut PE_OUTPUTS: [[u8; PE_OUTPUT_MAX]; PE_SLOTS] =
        [[0; PE_OUTPUT_MAX]; PE_SLOTS];
    pub static PE_RUNS: AtomicU64 = AtomicU64::new(0);
    pub static PE_POOL_USED: [AtomicU64; PE_SLOTS] =
        [const { AtomicU64::new(0) }; PE_SLOTS];
    pub static PE_POOL_GOT: [AtomicU64; PE_SLOTS] =
        [const { AtomicU64::new(0) }; PE_SLOTS];
    static mut PE_NAMES: [[u8; 64]; PE_SLOTS] = [[0; 64]; PE_SLOTS];
    static PE_NAME_LENS: [AtomicUsize; PE_SLOTS] =
        [const { AtomicUsize::new(0) }; PE_SLOTS];

    pub fn pe_name(slot: usize) -> ([u8; 64], usize) {
        (
            unsafe { (*ptr::addr_of!(PE_NAMES))[slot] },
            PE_NAME_LENS[slot].load(Ordering::SeqCst),
        )
    }

    /// Everything needed to rebuild one PE process from scratch.
    /// There are deliberately two slots, and a third EXE is refused
    /// while both run instead of sharing tables, handles or arenas.
    struct PeSlot {
        frames: Frames,
        pool_base: u64,
        pool_pages: u64,
        kernel_cr3: u64,
        nx: bool,
        kernel_stack: u64,
        /// One guarded kernel stack per extra-thread slot, allocated
        /// with the rest at boot so paging could leave their guards
        /// unmapped.  A thread in a syscall is on its own stack, so
        /// preempting it can never disturb a sibling's kernel frames.
        thread_kernel_stacks: [u64; PE_THREADS],
        kernel_stack_size: u64,
        /// The running EXE's own tables, for installing its threads
        /// into the very same address space.  Zero between programs.
        cr3: u64,
        /// The running program's compat pages, physical, so a
        /// runtime LoadLibrary can patch its pending-DllMain word.
        compat_frame: u64,
    }

    static mut PE_SLOTS_STATE: [Option<PeSlot>; PE_SLOTS] = [None, None];

    mod win32 {
        include!("win32.rs");
    }
    pub use win32::{
        gui_bitmap, gui_click, gui_close, gui_generation, gui_key, gui_move, gui_release,
        gui_snapshot, GUI_BITMAP_STRIDE,
        modal_buttons, GUI_BUTTON, GUI_EDIT, GUI_LIST, GUI_COMBO, GUI_PROGRESS, GUI_TRACK, GUI_STATUS, GUI_SPIN, GUI_TAB, GUI_TAB_H, GUI_LISTVIEW, GUI_TABLE_HEAD_H, GUI_ROW_H, gui_track_x, gui_tab_rect,
        gui_table_cols, gui_table_rows_count, gui_table_cell, gui_table_align,
        gui_table_visible, gui_table_thumb, gui_table_selected,
        gui_table_checked, gui_table_checkboxes, gui_table_text_x,
        gui_table_icon_x, gui_table_icon_size, gui_table_icon_pixel, GUI_TREE, GUI_SCROLLBAR, GUI_MONTHCAL, GUI_CAL_HEAD_H, gui_cal_view, gui_cal_selected, gui_cal_today, gui_cal_cell, GUI_TOOLBAR, GUI_DTP, gui_dtp_updown, gui_dtp_shownone, gui_dtp_none, gui_dtp_value, gui_dtp_today, gui_dtp_render, gui_dtp_drop, gui_dtp_view, gui_dtp_cell, gui_dtp_date_allowed, gui_dtp_editing, gui_toolbar_count, gui_toolbar_button, gui_toolbar_label, gui_toolbar_rect, gui_toolbar_arrow, gui_toolbar_icon_size, gui_toolbar_icon_pixel, gui_scroll_geometry, gui_scroll_most, GuiControl, gui_tree_visible,
        gui_tree_row_node, gui_tree_label_x, gui_tree_depth, gui_tree_indent,
        gui_tree_button, gui_tree_expanded, gui_tree_bold, gui_tree_thumb,
        gui_item, gui_item_count, gui_list_rows, gui_list_thumb,
        gui_combo_closed_h, gui_combo_drop, gui_wheel,
        gui_menu_bar_rect, gui_menu_item_h, gui_menu_popup_rect,
        gui_menu_sub_rect, GuiMenuItem, gui_dialog_rect,
        gui_dialog_parts, GUI_DIALOG_ROW, gui_color_rect, gui_color_swatch, gui_color_preview, gui_color_slider, gui_color_buttons, GUI_COLORS, gui_font_rect, gui_font_row, gui_font_chip, gui_font_check, gui_font_swatch, gui_font_preview_rect, gui_font_preview, gui_font_buttons, GUI_FONT_SIZES, GUI_FONT_COLORS, gui_find_rect, gui_find_field, gui_find_check, gui_find_buttons, gui_drag, gui_rect, gui_selection,
        gui_resize, gui_toggle_zoom, gui_minimize, gui_restore, gui_minimize_all,
        gui_minimize_all_marked, gui_restore_minimize_all, gui_window_shortcut,
        gui_dock, gui_task_info, gui_placement, gui_can_place, gui_place, gui_frame_info, gui_mouse_move, gui_button, gui_captured, gui_cursor, gui_context_active, gui_context_click, gui_context_hover,
        clipboard_set, clipboard_len, clipboard_read, clipboard_image_from_desktop,
        clipboard_history_count, clipboard_history_read, clipboard_history_restore, clipboard_history_remove,
        clipboard_history_pinned, clipboard_history_toggle_pin,
        clipboard_history_kind, clipboard_history_files,
        clipboard_history_image, clipboard_history_image_thumb,
        clipboard_history_image_blocked, gui_paste_message,
        CLIPBOARD_HISTORY_FILES, CLIPBOARD_HISTORY_IMAGE,
        gui_has_arabic,
        clipboard_files_from_desktop, clipboard_file_sequence, CLIPBOARD_FILE_MAX,
        clipboard_files_snapshot, clipboard_files_clear_if,
        gui_drop_rect, gui_drop_files,
        drag_registered, drag_client_rect, drag_is_active, drag_source,
        drag_draw_info, drag_begin_files, drag_desktop_pointer,
        drag_desktop_escape, drag_files_drop, drag_files_cancel,
        drag_files_result, drag_files_perform, drag_files_performed,
        drag_payload_snapshot, drag_target_slot,
    };

    /// The user regions the syscalls will accept, per process:
    /// (low, high, writable).  The three embedded processes share the
    /// same addresses, which is rather the point; the PE process gets
    /// the sections of the image just loaded, compat page, stack,
    /// command line and memory arenas.  Nothing outside a caller's
    /// own list is ever touched.
    // Headers+16 sections for five images + compat + stacks,
    // command line, arenas, PEB/TEBs and COM fits in 128.
    static mut REGIONS: [[(u64, u64, bool); 384]; PROCESSES] =
        [[(0, 0, false); 384]; PROCESSES];
    static mut REGION_COUNTS: [usize; PROCESSES] = [0; PROCESSES];

    fn regions(process: usize) -> &'static [(u64, u64, bool)] {
        unsafe {
            let count = (*ptr::addr_of!(REGION_COUNTS))[process];
            &(&(*ptr::addr_of!(REGIONS))[process])[..count]
        }
    }

    /// The running program's executable image sections, EXE and its
    /// DLLs, from the loader.  CreateThread starts a thread only
    /// inside one of these.
    static mut PE_EXECUTABLE: [[(u64, u64); 336]; PE_SLOTS] =
        [[(0, 0); 336]; PE_SLOTS];
    static mut PE_EXECUTABLE_COUNTS: [usize; PE_SLOTS] = [0; PE_SLOTS];

    fn pe_executable(process: usize, at: u64) -> bool {
        let Some(slot) = pe_slot(process) else { return false };
        let sections = unsafe { (*ptr::addr_of!(PE_EXECUTABLE))[slot] };
        let count = unsafe { (*ptr::addr_of!(PE_EXECUTABLE_COUNTS))[slot] };
        sections[..count]
            .iter()
            .any(|(lo, hi)| at >= *lo && at < *hi)
    }

    extern "C" {
        fn flow_user_program();
        fn flow_user_program_end();
    }

    // The whole user program. Position-dependent only on the fixed
    // user layout above (DATA is loaded as an immediate), no kernel
    // symbols, no relocations: the bytes mean the same thing copied
    // into any process's code page. Data page layout, written by the
    // kernel before first run: +0 counter, +8 mode (1 = rogue),
    // +16 kernel address for the rogue to touch, +24 message length,
    // +32 message, +96 last ticks seen.
    global_asm!(
        r#"
        .balign 16
        .globl flow_user_program
        flow_user_program:
            mov r12, 0x400000010000
            lea rdi, [r12 + 32]
            mov rsi, [r12 + 24]
            mov rax, 1
            int 0x80
            cmp qword ptr [r12 + 8], 0
            jne 5f
            lea rdi, [r12 + 256]
            lea rsi, [r12 + 128]
            mov rdx, 128
            mov rax, 6
            int 0x80
            mov rsi, rax
            lea rdi, [r12 + 128]
            mov rax, 1
            int 0x80
        5:
        2:  inc qword ptr [r12]
            mov rdi, [r12]
            mov rax, 5
            int 0x80
            cmp qword ptr [r12 + 8], 1
            je 4f
            cmp qword ptr [r12 + 8], 2
            jne 3f
            cmp qword ptr [r12], 3
            jb 3f
            mov rdi, 7
            mov rax, 4
            int 0x80
        4:  cmp qword ptr [r12], 5
            jb 3f
            mov rax, [r12 + 16]
            mov rax, [rax]
            mov rdi, 99
            mov rax, 4
            int 0x80
        3:  mov rax, 2
            int 0x80
            mov [r12 + 96], rax
            mov rax, 3
            int 0x80
            jmp 2b
        .globl flow_user_program_end
        flow_user_program_end:
        "#
    );

    fn zeroed(frames: &mut Frames) -> Option<u64> {
        let frame = frames.alloc(1)?;
        unsafe { ptr::write_bytes(frame as *mut u8, 0, PAGE as usize) };
        Some(frame)
    }

    /// A kernel stack that looks like a user process an interrupt
    /// just left: ring-3 CS/SS, interrupts on, at the given entry.
    fn user_context(kernel_stack: u64, size: u64, entry: u64, user_rsp: u64) -> u64 {
        let mut sp = kernel_stack + size;
        let mut push = |value: u64| {
            sp -= 8;
            unsafe { (sp as *mut u64).write(value) };
        };
        push(0x23); // SS: user data, RPL 3
        push(user_rsp);
        push(0x202); // RFLAGS: interrupts on, IOPL 0
        push(0x1b); // CS: user code, RPL 3
        push(entry);
        for _ in 0..15 {
            push(0);
        }
        sp
    }

    fn init_embedded(
        frames: &mut Frames,
        kernel_cr3: u64,
        nx: bool,
        kernel_stacks: [u64; 21],
        stack_size: u64,
        kernel_probe: u64,
    ) -> Option<()> {
        let program = flow_user_program as *const () as usize as u64;
        let program_len = (flow_user_program_end as *const () as usize as u64 - program) as usize;
        if program_len == 0 || program_len > PAGE as usize {
            return None;
        }
        let messages: [&[u8]; 3] = [
            b"user P1: hello from ring 3, counting through syscalls\n",
            b"user P2: hello from ring 3, will touch kernel memory at 5\n",
            b"user P3: hello from ring 3, will exit(7) at 3\n",
        ];
        for i in 0..3 {
            let mut space = paging::AddressSpace::new(kernel_cr3, frames, nx)?;
            let code = zeroed(frames)?;
            unsafe { ptr::copy_nonoverlapping(program as *const u8, code as *mut u8, program_len) };
            let data = zeroed(frames)?;
            unsafe {
                *((data + 8) as *mut u64) = i as u64; // P2 is the rogue
                *((data + 16) as *mut u64) = kernel_probe;
                *((data + 24) as *mut u64) = messages[i].len() as u64;
                ptr::copy_nonoverlapping(
                    messages[i].as_ptr(),
                    (data + 32) as *mut u8,
                    messages[i].len(),
                );
                ptr::copy_nonoverlapping(b"HELLO.TXT\0".as_ptr(), (data + 256) as *mut u8, 10);
            }
            space.map_user(frames, CODE, code, false, true)?; // read+execute
            space.map_user(frames, DATA, data, true, false)?; // read/write, NX
            for page in 0..STACK_PAGES {
                let frame = zeroed(frames)?;
                space.map_user(
                    frames,
                    STACK_TOP - (STACK_PAGES - page) * PAGE,
                    frame,
                    true,
                    false,
                )?;
            }
            unsafe {
                (&mut (*ptr::addr_of_mut!(REGIONS))[i])[..3].copy_from_slice(&[
                    (CODE, CODE + PAGE, false),
                    (DATA, DATA + PAGE, true),
                    (STACK_TOP - STACK_PAGES * PAGE, STACK_TOP, true),
                ]);
                (*ptr::addr_of_mut!(REGION_COUNTS))[i] = 3;
            }
            let context = user_context(kernel_stacks[i], stack_size, CODE, STACK_TOP);
            tasks::add_user(context, space.root(), kernel_stacks[i] + stack_size, i);
            STATES[i].store(1, Ordering::SeqCst);
            serial::write(b"user P");
            serial::num(i as u64 + 1);
            serial::write(b": private tables CR3=");
            serial::num(space.root());
            serial::write(b" code frame=");
            serial::num(code);
            serial::write(b" data frame=");
            serial::num(data);
            serial::write(b" at the same user addresses\n");
        }
        Some(())
    }

    /// The three embedded processes and two dormant PE slots.  No
    /// EXE is read at boot: each slot owns a fixed frame pool and
    /// kernel stacks, and `run_pe` builds a completely fresh
    /// address space in a free slot for each requested program.
    /// Stack layout: 0..3 embedded, then per PE slot its main
    /// thread stack and eight extra-thread stacks.
    pub fn init(
        frames: &mut Frames,
        kernel_cr3: u64,
        nx: bool,
        kernel_stacks: [u64; 21],
        stack_size: u64,
        kernel_probe: u64,
    ) {
        if init_embedded(
            frames,
            kernel_cr3,
            nx,
            kernel_stacks,
            stack_size,
            kernel_probe,
        )
        .is_none()
        {
            serial::write(b"user processes: out of frames, kernel tasks only\n");
            return;
        }
        // Window surfaces first, pools second: a machine that
        // cannot hold both keeps working windows with a smaller
        // program pool, never the reverse.  Surfaces come from
        // frames rather than kernel BSS (win32.rs says why): each
        // slot's double buffer, the shared four-surface GDI bitmap
        // reserve, and the shared blit snapshot.
        let one_surface = (win32::SURFACE_PIXELS * 4)
            .div_ceil(PAGE as usize) as u64;
        let alloc_zeroed = |frames: &mut Frames, pages: u64| {
            frames.alloc(pages).map(|base| {
                unsafe {
                    ptr::write_bytes(base as *mut u8, 0,
                                     (pages * PAGE) as usize)
                };
                base
            })
        };
        if let Some(blit) = alloc_zeroed(frames, one_surface) {
            win32::init_blit_snapshot(blit);
        }
        for slot in 0..PE_SLOTS {
            match alloc_zeroed(frames, one_surface * win32::SURFACES_PER_SLOT as u64) {
                Some(base) => win32::init_surfaces(slot, base),
                None => {
                    serial::write(b"pe: no frames for slot ");
                    serial::num(slot as u64);
                    serial::write(b" window surfaces; its StretchDIBits pixels will be lost\n");
                }
            }
        }
        // On a small machine the bitmap reserve halves so the
        // program pools keep a working size: two bitmaps between
        // the programs instead of four, stated in the log.
        let gdi_surfaces = if frames.usable_pages < 45_000 {
            2
        } else {
            win32::GDI_RESERVE_SURFACES
        };
        match alloc_zeroed(frames, one_surface * gdi_surfaces as u64) {
            Some(base) => win32::init_gdi_reserve(base, gdi_surfaces),
            None => serial::write(
                b"pe: no frames for the GDI bitmap reserve\n"),
        }
        // One contiguous block split in two, so both slots get the
        // same honest size: the largest tier this machine holds.
        let Some((pool_base, pool_pages)) =
            [PE_POOL_PAGES, 57344, 49152, 40960, 32768, 24576, 16384, 12288, 8192, 6144, 4096, 2048, 512]
            .into_iter()
            .find_map(|pages| {
                frames.alloc(pages * PE_SLOTS as u64).map(|base| (base, pages))
            })
        else {
            serial::write(b"pe: no contiguous pools for the reusable EXE slots\n");
            return;
        };
        for slot in 0..PE_SLOTS {
            let process = pe_process(slot);
            let main_stack = 3 + slot * (PE_THREADS + 1);
            // Context zero is never resumed: this entry is dormant
            // until install_user replaces context, CR3 and FPU
            // state together.
            tasks::add_user_dormant(
                0,
                kernel_cr3,
                kernel_stacks[main_stack] + stack_size,
                process,
            );
            let mut thread_kernel_stacks = [0u64; PE_THREADS];
            for thread in 0..PE_THREADS {
                let stack = main_stack + 1 + thread;
                thread_kernel_stacks[thread] = kernel_stacks[stack];
                tasks::add_thread_dormant(
                    kernel_cr3,
                    kernel_stacks[stack] + stack_size,
                    process,
                    thread,
                );
            }
            unsafe {
                (*ptr::addr_of_mut!(PE_SLOTS_STATE))[slot] = Some(PeSlot {
                    frames: Frames::pool(
                        pool_base + slot as u64 * pool_pages * PAGE,
                        pool_pages,
                    ),
                    pool_base: pool_base + slot as u64 * pool_pages * PAGE,
                    pool_pages,
                    kernel_cr3,
                    nx,
                    kernel_stack: kernel_stacks[main_stack],
                    thread_kernel_stacks,
                    kernel_stack_size: stack_size,
                    cr3: 0,
                    compat_frame: 0,
                });
            }
            PE_POOL_GOT[slot].store(pool_pages, Ordering::SeqCst);
        }
        serial::write(b"pe: two reusable ring-3 EXE slots, ");
        serial::num(pool_pages);
        serial::write(b"-page pool each, 8 dormant thread slots each; nothing loaded at boot\n");
    }

    fn named_error(prefix: &str, name: &[u8], suffix: &str) -> pe::Error {
        let mut error = pe::Error::new(prefix);
        error.add(name);
        error.add(suffix.as_bytes());
        error
    }

    /// A FLOWDATA-relative EXE path, and nothing else.  One leading
    /// slash means the FLOWDATA root; drive letters, colons, empty,
    /// `.` and `..` components, controls, non-ASCII and FAT-forbidden
    /// characters are refused before storage is touched.  Components
    /// fit the FAT reader's 40-byte names and the whole path 63 bytes.
    fn safe_exe_path(input: &[u8], out: &mut [u8; 64]) -> Result<usize, pe::Error> {
        let path = match input.first() {
            Some(b'/' | b'\\') => &input[1..],
            _ => input,
        };
        if path.is_empty() {
            return Err(pe::Error::new("usage: run <path.EXE> [args]"));
        }
        if path.len() > 63 {
            return Err(pe::Error::new("unsafe path: longer than 63 bytes"));
        }
        if path.contains(&b':') {
            return Err(pe::Error::new(
                "unsafe path: no drive letters or ':'; FLOWDATA paths only",
            ));
        }
        let mut last = path;
        for component in path.split(|&b| b == b'/' || b == b'\\') {
            last = component;
            if component.is_empty() || component == b"." || component == b".." {
                return Err(pe::Error::new(
                    "unsafe path: empty, '.' and '..' components are refused",
                ));
            }
            if component.len() > 40 {
                return Err(pe::Error::new(
                    "unsafe path: a name is longer than 40 bytes",
                ));
            }
            if matches!(component.last(), Some(b'.' | b' '))
                || component
                    .iter()
                    .any(|&b| b < 0x20 || b >= 0x7f || b"<>\"|?*".contains(&b))
            {
                return Err(pe::Error::new(
                    "unsafe path: characters FAT or Flow does not allow",
                ));
            }
        }
        if last.len() <= 4 || !last[last.len() - 4..].eq_ignore_ascii_case(b".EXE") {
            return Err(pe::Error::new("unsupported file: only .EXE can be run"));
        }
        for (dst, &byte) in out.iter_mut().zip(path) {
            *dst = if byte == b'\\' { b'/' } else { byte };
        }
        Ok(path.len())
    }

    fn finish_pe(process: usize) {
        let Some(slot) = pe_slot(process) else { return };
        // This program's GPU contexts and resources first, while
        // it is still the one the device knows: scanout back if it
        // held it, its resources unreferenced, whatever ended it
        // -- exit, crash, kill or the next load reclaiming its
        // slot.  The other program's contexts are untouched.
        gpu::close_process(process);
        audio::preview_close(process);
        native_video::exited(process);
        win32::reset(slot);
        unsafe {
            (*ptr::addr_of_mut!(REGION_COUNTS))[process] = 0;
            (*ptr::addr_of_mut!(PE_EXECUTABLE_COUNTS))[slot] = 0;
            if let Some(state) = (*ptr::addr_of_mut!(PE_SLOTS_STATE))[slot].as_mut() {
                state.cr3 = 0;
            }
        }
    }

    /// End one running EXE and every thread it holds, from the
    /// desktop.  This is the one kill Flow has: kernel tasks and
    /// the embedded processes are never targets, and the other
    /// EXE keeps running.  Interrupts are off for the whole
    /// operation; an EXE in a syscall holds them off itself, so
    /// the desktop can only ever observe it in ring 3, never
    /// half-way through a disk command.  Its window, handles and
    /// regions are reset here, and the next load in its slot
    /// reclaims its pool wholesale, exactly as after a crash.
    pub fn end_pe(slot: usize) -> Option<usize> {
        let process = pe_process(slot);
        unsafe { asm!("cli", options(nomem, nostack)) };
        let result = if STATES[process].load(Ordering::SeqCst) == 1 {
            let stopped = tasks::stop_process(process);
            win32::report_child_exit(process, 0xc000_010a, true);
            finish_pe(process);
            STATES[process].store(4, Ordering::SeqCst);
            serial::write(b"pe: slot ");
            serial::num(slot as u64);
            serial::write(b" ended by the user, scheduler entries stopped=");
            serial::num(stopped as u64);
            serial::write(b"\n");
            Some(stopped)
        } else {
            None
        };
        unsafe { asm!("sti", options(nomem, nostack)) };
        result
    }

    /// Install one validated extra thread in its scheduler slot:
    /// the EXE's own CR3, the slot's private kernel stack, and a
    /// user context that looks exactly like a Windows x64 call to
    /// the thread procedure -- parameter in RCX, 32 bytes of
    /// shadow space above the return address, rsp % 16 == 8, and
    /// a return address in the compatibility page that turns the
    /// procedure's DWORD return into ExitThread.  The caller
    /// (win32.rs) has checked the start address against the
    /// image's executable sections and zeroed the slot's user
    /// stack, and holds interrupts off, as every syscall does.
    fn launch_thread(process: usize, slot: usize, entry: u64, parameter: u64) -> bool {
        let Some(pe) = pe_slot(process) else { return false };
        let Some(state) = (unsafe { (*ptr::addr_of!(PE_SLOTS_STATE))[pe].as_ref() })
        else {
            return false;
        };
        let (cr3, kernel_stack, size) = (
            state.cr3,
            state.thread_kernel_stacks[slot],
            state.kernel_stack_size,
        );
        if cr3 == 0 {
            return false;
        }
        let (_, top) = thread_stack(slot);
        let rsp = top - 40; // return address + shadow space
        if !copy_to_user(process, rsp, &pe::thread_return_address().to_le_bytes()) {
            return false;
        }
        // The compat thread entry runs TLS/DllMain thread-attach
        // callbacks first, then the procedure win32.rs recorded;
        // `entry`/`parameter` stay in that state, not registers.
        let _ = (entry, parameter);
        let context = user_context(kernel_stack, size, pe::thread_entry_address(), rsp);
        tasks::install_thread(
            process,
            slot,
            context,
            cr3,
            kernel_stack + size,
            pe::teb_address(slot + 1),
        )
    }

    // ---- PEB / TEB: the CRT foundation -------------------------------------
    //
    // A real, bounded process/thread environment, built from the
    // public Windows structure layouts (offsets below) in the
    // process's own read/write NX pages: a PEB with image base,
    // loader module list, process parameters (command line, image
    // path, current directory, standard handles, no environment)
    // and process heap, and one TEB per thread slot with stack
    // bounds, ClientId, PEB pointer, last error and the TlsSlots
    // array TlsAlloc manages.  The scheduler points GS at the
    // running thread's TEB, so gs:[0x30] / gs:[0x60] mean what a
    // Windows program expects.  What is not there is named in the
    // README: no code-page tables, no API-set map, no loader lock
    // object, system modules are pseudo-modules with no PE image
    // behind their handles, and the OS version is 10.0 build 0 --
    // Flow's API level, not a Windows build claim.

    fn peb_put64(frame: u64, off: u64, value: u64) {
        unsafe { ((frame + off) as *mut u64).write_unaligned(value) }
    }
    fn peb_put32(frame: u64, off: u64, value: u32) {
        unsafe { ((frame + off) as *mut u32).write_unaligned(value) }
    }
    fn peb_put16(frame: u64, off: u64, value: u16) {
        unsafe { ((frame + off) as *mut u16).write_unaligned(value) }
    }
    /// One UNICODE_STRING at `off` naming `units` UTF-16 units at
    /// user address `text` (terminator already after them).
    fn peb_unicode(frame: u64, off: u64, text: u64, units: usize) {
        peb_put16(frame, off, (units * 2) as u16);
        peb_put16(frame, off + 2, (units * 2 + 2) as u16);
        peb_put64(frame, off + 8, text);
    }
    /// Write ASCII as UTF-16 at a physical frame offset; returns units.
    fn peb_wide(frame: u64, off: u64, text: &[u8]) -> usize {
        for (i, &b) in text.iter().enumerate() {
            peb_put16(frame, off + i as u64 * 2, b as u16);
        }
        peb_put16(frame, off + text.len() as u64 * 2, 0);
        text.len()
    }

    /// Fill the PEB frames (physical, not yet mapped) for one launch.
    /// Layout inside the four pages: PEB at 0, PEB_LDR_DATA at 0x800,
    /// process parameters at 0x900, module entries at 0xD00 (0x100
    /// each, twelve at most: EXE, four DLLs, seven system subsets),
    /// their name buffers at 0x1900 (0x100 each), parameter strings
    /// at 0x2500, the process-heaps array at 0x2F00.
    fn build_peb(frame: u64, path: &[u8], command_line: &[u8], cwd: &[u8], loaded: &pe::Loaded) {
        const LDR: u64 = pe::PEB_LDR_OFFSET;
        const PARAMS: u64 = pe::PEB_PARAMS_OFFSET;
        const ENTRIES: u64 = pe::PEB_ENTRIES_OFFSET;
        const NAMES: u64 = pe::PEB_NAMES_OFFSET;
        const STRINGS: u64 = pe::PEB_STRINGS_OFFSET;
        let peb = pe::PEB_ADDR;
        peb_put64(frame, 0x10, pe::BASE); // ImageBaseAddress
        peb_put64(frame, 0x18, peb + LDR); // Ldr
        peb_put64(frame, 0x20, peb + PARAMS); // ProcessParameters
        peb_put64(frame, 0x30, pe::HEAP_ARENA); // ProcessHeap
        peb_put32(frame, 0xb8, 1); // NumberOfProcessors: one CPU, honestly
        peb_put32(frame, 0xe8, 1); // NumberOfHeaps
        peb_put32(frame, 0xec, 1); // MaximumNumberOfHeaps
        peb_put64(frame, 0xf0, peb + pe::PEB_HEAPS_OFFSET); // ProcessHeaps
        peb_put64(frame, pe::PEB_HEAPS_OFFSET, pe::HEAP_ARENA);
        peb_put32(frame, 0x118, pe::WIN_MAJOR); // OSMajorVersion
        peb_put32(frame, 0x11c, pe::WIN_MINOR); // OSMinorVersion
        peb_put16(frame, 0x120, pe::WIN_BUILD); // OSBuildNumber: no Windows build claimed
        peb_put32(frame, 0x124, pe::WIN_PLATFORM); // OSPlatformId: VER_PLATFORM_WIN32_NT
        peb_put32(frame, 0x128, loaded.subsystem as u32); // ImageSubsystem
        peb_put64(frame, 0x138, 1); // ActiveProcessAffinityMask

        // Modules: the EXE, its DLLs in initialization order, and the
        // built-in system subsets.  Full names use Flow's C: mapping of
        // FLOWDATA (the same C: CreateFileA accepts); system modules
        // get their plain name, because there is no file behind them.
        struct Module {
            base: u64,
            entry: u64,
            size: u64,
            full: [u8; 100],
            full_len: usize,
            name_at: usize, // where the base name starts in full
        }
        let mut modules: [Module; pe::PEB_MAX_MODULES] = core::array::from_fn(|_| Module {
            base: 0,
            entry: 0,
            size: 0,
            full: [0; 100],
            full_len: 0,
            name_at: 0,
        });
        let mut count = 0;
        let add = |modules: &mut [Module; pe::PEB_MAX_MODULES],
                   count: &mut usize,
                   base: u64,
                   entry: u64,
                   size: u64,
                   flowdata_path: Option<&[u8]>,
                   plain: &[u8]| {
            let m = &mut modules[*count];
            m.base = base;
            m.entry = entry;
            m.size = size;
            match flowdata_path {
                Some(p) => {
                    m.full[..3].copy_from_slice(b"C:\\");
                    let mut n = 3;
                    for &b in p {
                        if n >= m.full.len() {
                            break;
                        }
                        m.full[n] = if b == b'/' { b'\\' } else { b };
                        n += 1;
                    }
                    m.full_len = n;
                    m.name_at = m.full[..n]
                        .iter()
                        .rposition(|&b| b == b'\\')
                        .map_or(0, |i| i + 1);
                }
                None => {
                    m.full[..plain.len()].copy_from_slice(plain);
                    m.full_len = plain.len();
                    m.name_at = 0;
                }
            }
            *count += 1;
        };
        add(
            &mut modules,
            &mut count,
            pe::BASE,
            loaded.exe_entry,
            loaded.image_size,
            Some(path),
            b"",
        );
        for dll in &loaded.dlls[..loaded.dll_count] {
            add(
                &mut modules,
                &mut count,
                dll.base,
                dll.entry,
                dll.image_size,
                Some(&dll.path[..dll.path_len]),
                b"",
            );
        }
        add(&mut modules, &mut count, pe::KERNEL32_BASE, 0, 0, None, b"KERNEL32.DLL");
        add(&mut modules, &mut count, pe::USER32_BASE, 0, 0, None, b"USER32.DLL");
        add(&mut modules, &mut count, pe::GDI32_BASE, 0, 0, None, b"GDI32.DLL");
        add(&mut modules, &mut count, pe::D3D11_BASE, 0, 0, None, b"D3D11.DLL");
        add(&mut modules, &mut count, pe::COMDLG32_BASE, 0, 0, None, b"COMDLG32.DLL");
        add(&mut modules, &mut count, pe::COMCTL32_BASE, 0, 0, None, b"COMCTL32.DLL");
        add(&mut modules, &mut count, pe::SHELL32_BASE, 0, 0, None, b"SHELL32.DLL");
        add(&mut modules, &mut count, pe::OLE32_BASE, 0, 0, None, b"OLE32.DLL");
        add(&mut modules, &mut count, pe::ADVAPI32_BASE, 0, 0, None, b"ADVAPI32.DLL");
        add(&mut modules, &mut count, pe::DXGI_BASE, 0, 0, None, b"DXGI.DLL");
        add(&mut modules, &mut count, pe::D2D1_BASE, 0, 0, None, b"D2D1.DLL");
        add(&mut modules, &mut count, pe::DWRITE_BASE, 0, 0, None, b"DWRITE.DLL");
        add(&mut modules, &mut count, pe::DWMAPI_BASE, 0, 0, None, b"DWMAPI.DLL");
        add(&mut modules, &mut count, pe::WINDOWSCODECS_BASE, 0, 0, None, b"WINDOWSCODECS.DLL");
        add(&mut modules, &mut count, pe::SHLWAPI_BASE, 0, 0, None, b"SHLWAPI.DLL");
        add(&mut modules, &mut count, pe::NTDLL_BASE, 0, 0, None, b"NTDLL.DLL");
        add(&mut modules, &mut count, pe::BCRYPTPRIMITIVES_BASE, 0, 0, None, b"BCRYPTPRIMITIVES.DLL");
        add(&mut modules, &mut count, pe::UXTHEME_BASE, 0, 0, None, b"UXTHEME.DLL");
        // PEB_LDR_DATA: length, initialized, three list heads.
        peb_put32(frame, LDR, 0x58);
        unsafe { ((frame + LDR + 4) as *mut u8).write(1) }; // Initialized
        for list in 0..3u64 {
            let head = peb + LDR + 0x10 + list * 0x10;
            // InLoadOrder / InMemoryOrder / InInitializationOrder,
            // each entry linked at the same offset within itself.
            let first = peb + ENTRIES + list * 0x10;
            let last = peb + ENTRIES + (count as u64 - 1) * 0x100 + list * 0x10;
            peb_put64(frame, LDR + 0x10 + list * 0x10, first);
            peb_put64(frame, LDR + 0x18 + list * 0x10, last);
            for i in 0..count {
                let at = ENTRIES + i as u64 * 0x100 + list * 0x10;
                let next = if i + 1 < count {
                    peb + ENTRIES + (i as u64 + 1) * 0x100 + list * 0x10
                } else {
                    head
                };
                let prev = if i > 0 {
                    peb + ENTRIES + (i as u64 - 1) * 0x100 + list * 0x10
                } else {
                    head
                };
                peb_put64(frame, at, next);
                peb_put64(frame, at + 8, prev);
            }
        }
        for (i, m) in modules[..count].iter().enumerate() {
            let at = ENTRIES + i as u64 * 0x100;
            peb_put64(frame, at + 0x30, m.base); // DllBase
            peb_put64(frame, at + 0x38, m.entry); // EntryPoint
            peb_put32(frame, at + 0x40, m.size as u32); // SizeOfImage
            let names = NAMES + i as u64 * 0x100;
            let units = peb_wide(frame, names, &m.full[..m.full_len]);
            peb_unicode(frame, at + 0x48, peb + names, units); // FullDllName
            // Point to the existing NUL-terminated suffix; the full
            // string and its basename need no overlapping second copy.
            peb_unicode(
                frame, at + 0x58, peb + names + 2 * m.name_at as u64,
                units - m.name_at,
            ); // BaseDllName
            peb_put16(frame, at + 0x6c, 0xffff); // LoadCount: pinned
        }

        // RTL_USER_PROCESS_PARAMETERS.
        peb_put32(frame, PARAMS, 0x400); // MaximumLength
        peb_put32(frame, PARAMS + 4, 0x400); // Length
        peb_put64(frame, PARAMS + 0x10, pe::STD_HANDLE); // ConsoleHandle
        peb_put64(frame, PARAMS + pe::PARAMS_STD_INPUT, 0); // no console input handle
        peb_put64(frame, PARAMS + pe::PARAMS_STD_OUTPUT, pe::STD_HANDLE);
        peb_put64(frame, PARAMS + pe::PARAMS_STD_ERROR, pe::STD_HANDLE);
        let mut directory = [0; 196];
        directory[..3].copy_from_slice(b"C:\\");
        for (dst, &b) in directory[3..].iter_mut().zip(cwd) {
            *dst = if b == b'/' { b'\\' } else { b };
        }
        let cwd_units = peb_wide(frame, STRINGS, &directory[..3 + cwd.len()]);
        peb_unicode(frame, PARAMS + 0x38, peb + STRINGS, cwd_units); // CurrentDirectory
        let dll_path = peb_wide(frame, STRINGS + 0x1f0, b"");
        peb_unicode(frame, PARAMS + 0x50, peb + STRINGS + 0x1f0, dll_path); // DllPath
                                                                           // ImagePathName: the EXE module's full name, already written.
        peb_unicode(frame, PARAMS + 0x60, peb + NAMES, modules[0].full_len);
        peb_unicode(frame, PARAMS + 0x70, pe::COMMAND_LINE_W, command_line.len());
        // CommandLine
        // Environment stays NULL: there is none, and
        // GetEnvironmentVariableA says so with 203.
    }

    /// Fill one TEB in its physical frames.  Index 0 is the main
    /// thread; extra slots start with thread id 0 and are refilled
    /// by reset_teb when CreateThread claims the slot.
    fn build_teb(frame: u64, index: usize, thread_id: u32, pid: u32) {
        let teb = pe::teb_address(index);
        let (low, top) = if index == 0 {
            (PE_STACK_TOP - PE_STACK_PAGES * PAGE, PE_STACK_TOP)
        } else {
            thread_stack(index - 1)
        };
        peb_put64(frame, 0x00, u64::MAX); // ExceptionList: none
        peb_put64(frame, 0x08, top); // StackBase
        peb_put64(frame, 0x10, low); // StackLimit
        peb_put64(frame, 0x30, teb); // Self
        peb_put64(frame, 0x40, pid as u64); // ClientId.UniqueProcess
        peb_put64(frame, 0x48, thread_id as u64); // ClientId.UniqueThread
        peb_put64(frame, 0x58, teb + 0x1800); // ThreadLocalStoragePointer: static TLS array
        peb_put64(frame, 0x60, pe::PEB_ADDR); // ProcessEnvironmentBlock
        peb_put32(frame, 0x180, 0x0409); // CurrentLocale: en-US
        peb_put64(frame, 0x1478, low); // DeallocationStack
    }

    /// CreateThread claimed an extra slot: its TEB starts clean --
    /// zeroed whole (TLS slots included), then refilled with the
    /// new thread's id -- exactly like its stack.  Runs in the
    /// creating thread's syscall, so the process's tables are the
    /// loaded ones and copy_to_user reaches the TEB.
    pub fn reset_teb(process: usize, slot: usize, thread_id: u32) {
        let teb = pe::teb_address(slot + 1);
        let zero = [0u8; 256];
        let mut at = 0;
        while at < pe::TEB_STRIDE {
            if !copy_to_user(process, teb + at, &zero) {
                return;
            }
            at += zero.len() as u64;
        }
        let (low, top) = thread_stack(slot);
        let put64 = |off: u64, value: u64| {
            copy_to_user(process, teb + off, &value.to_le_bytes());
        };
        put64(0x00, u64::MAX);
        put64(0x08, top);
        put64(0x10, low);
        put64(0x30, teb);
        put64(0x40, pe_pid(pe_slot(process).unwrap_or(0)) as u64);
        put64(0x48, thread_id as u64);
        put64(0x58, teb + 0x1800);
        put64(0x60, pe::PEB_ADDR);
        copy_to_user(process, teb + 0x180, &0x0409u32.to_le_bytes());
        put64(0x1478, low);
    }

    /// Load and launch one EXE by name, now.  The whole operation
    /// holds interrupts off: storage has one DMA buffer, and the dead
    /// slot's frames are being reclaimed and rebuilt as new page
    /// tables. It is bounded by the PE size checks and slot budget, and
    /// the desktop already does its disk commands the same way.
    /// The slot the program was loaded into, so the desktop can
    /// put its window on the right virtual desktop and report
    /// its finish under its own name.
    pub fn run_pe(requested: &[u8], command_line: &[u8]) -> Result<usize, pe::Error> {
        unsafe { asm!("cli", options(nomem, nostack)) };
        let result = run_pe_locked(requested, command_line, b"");
        if let Err(error) = &result {
            serial::write(b"pe: run refused: ");
            serial::write(error.as_bytes());
            serial::write(b"\n");
        }
        unsafe { asm!("sti", options(nomem, nostack)) };

        result
    }

    /// Launch only the fixed FLOWDATA helper for the native Video window.
    /// Bind the IPC while still under the process loader's scheduler lock.
    pub fn run_video(path: &[u8], info: video::Info) -> Result<(), pe::Error> {
        let exe = b"FLOWAVC.EXE";
        let prefix = b"FLOWAVC.EXE --flow-video ";
        if path.len() + prefix.len() > 128 || !path.is_ascii() || path.contains(&b'"') {
            return Err(pe::Error::new("H.264 preview needs an ASCII path without quotes"));
        }
        let mut command = [0u8; 128];
        command[..prefix.len()].copy_from_slice(prefix);
        command[prefix.len()..prefix.len()+path.len()].copy_from_slice(path);
        unsafe { asm!("cli", options(nomem, nostack)) };
        let result = run_pe_locked(exe, &command[..prefix.len()+path.len()], b"");
        if let Ok(slot) = result { native_video::bind(pe_process(slot), info); }
        unsafe { asm!("sti", options(nomem, nostack)) };
        result.map(|_| ())
    }

    // Desktop worker only: keep large PE parsing off the caller's syscall
    // stack and never let its address space become the loader's scratch.
    fn launch_win32_child(requested: &[u8], command_line: &[u8], cwd: &[u8]) -> Result<usize, u32> {
        if (0..PE_SLOTS).all(|slot| {
            STATES[pe_process(slot)].load(Ordering::SeqCst) == 1
                || unsafe { (*ptr::addr_of!(PE_SLOTS_STATE))[slot].is_none() }
        }) {
            return Err(8); // ERROR_NOT_ENOUGH_MEMORY: no PE slot
        }
        if !storage::flowdata_mounted() { return Err(3); } // ERROR_PATH_NOT_FOUND
        let mut checked = [0; 64];
        let len = safe_exe_path(requested, &mut checked).map_err(|_| 123u32)?;
        match storage::path_info(&checked[..len]) {
            None => return Err(2), // ERROR_FILE_NOT_FOUND
            Some((true, _)) => return Err(5), // ERROR_ACCESS_DENIED
            Some((false, 0)) => return Err(193), // ERROR_BAD_EXE_FORMAT
            _ => {}
        }
        run_pe_locked(&checked[..len], command_line, cwd).map_err(|error| {
            serial::write(b"pe child: launch refused: ");
            serial::write(error.as_bytes());
            serial::write(b"\n");
            193
        })
    }

    fn run_pe_locked(requested: &[u8], command_line: &[u8], cwd: &[u8]) -> Result<usize, pe::Error> {
        // A free slot, or an honest refusal naming both programs
        // that hold the two there are.
        let Some(pe) = (0..PE_SLOTS).find(|&slot| {
            STATES[pe_process(slot)].load(Ordering::SeqCst) != 1
                && unsafe { (*ptr::addr_of!(PE_SLOTS_STATE))[slot].is_some() }
        }) else {
            if (0..PE_SLOTS).any(|slot| {
                unsafe { (*ptr::addr_of!(PE_SLOTS_STATE))[slot].is_none() }
            }) {
                return Err(pe::Error::new(
                    "EXE slot unavailable: not enough memory at boot",
                ));
            }
            let (a, a_len) = pe_name(0);
            let (b, b_len) = pe_name(1);
            let mut error = pe::Error::new("two EXEs at a time: ");
            error.add(&a[..a_len]);
            error.add(b" and ");
            error.add(&b[..b_len]);
            error.add(b" are still running");
            return Err(error);
        };
        let process = pe_process(pe);
        if command_line.len() > 128 {
            return Err(pe::Error::new("command line too long: 128 bytes at most"));
        }
        if !command_line.is_ascii() {
            // The Terminal is Latin, so this cannot arrive from it;
            // refuse rather than build GetCommandLineW by guessing an
            // encoding for bytes nobody declared.
            return Err(pe::Error::new("command line must be ASCII"));
        }
        if !storage::flowdata_mounted() {
            return Err(pe::Error::new("FLOWDATA disk is not mounted"));
        }
        let mut path = [0u8; 64];
        let path_len = safe_exe_path(requested, &mut path)?;
        let path = &path[..path_len];
        let Some((directory, size)) = storage::path_info(path) else {
            return Err(named_error("not found on FLOWDATA: ", path, ""));
        };
        if directory {
            return Err(named_error("", path, " is a directory, not an EXE"));
        }
        if size == 0 {
            return Err(named_error("empty EXE: ", path, ""));
        }
        if size as usize > pe::MAX_EXE_FILE {
            let mut error = named_error("EXE too large: ", path, " is ");
            error.add_num(size as u64);
            error.add(b" bytes; limit is ");
            error.add_num(pe::MAX_EXE_FILE as u64);
            error.add(b" bytes (112 MiB)");
            return Err(error);
        }

        // The desktop's kernel CR3 is loaded, and this slot is dead.
        // Clear its old state before borrowing its allocator again.
        finish_pe(process);
        let Some(slot) = (unsafe { (*ptr::addr_of_mut!(PE_SLOTS_STATE))[pe].as_mut() })
        else {
            return Err(pe::Error::new(
                "EXE slot unavailable: not enough memory at boot",
            ));
        };
        let (kernel_cr3, nx, kernel_stack, kernel_stack_size) = (
            slot.kernel_cr3,
            slot.nx,
            slot.kernel_stack,
            slot.kernel_stack_size,
        );
        // Reclaim all old mappings wholesale. A refusal leaves the
        // slot dead so another attempt can reset the same pool again.
        slot.frames.reset_pool(slot.pool_base, slot.pool_pages);
        let exhausted = || pe::Error::new("process pool exhausted: images, memory and stacks together are too large");
        let mut space =
            paging::AddressSpace::new(kernel_cr3, &mut slot.frames, nx).ok_or_else(exhausted)?;
        let loaded = pe::load(&mut slot.frames, &mut space, path, size as usize)?;

        for page in 0..PE_STACK_PAGES {
            let frame = zeroed(&mut slot.frames).ok_or_else(exhausted)?;
            space
                .map_user(
                    &mut slot.frames,
                    PE_STACK_TOP - (PE_STACK_PAGES - page) * PAGE,
                    frame,
                    true,
                    false,
                )
                .ok_or_else(exhausted)?;
        }
        // Every thread stack mapped up front, guard page under each
        // one left unmapped.  CreateThread then only zeroes a slot
        // and installs a context; it never has to allocate frames or
        // edit page tables from inside a syscall, and a program that
        // makes no threads has simply spent pool pages that the next
        // load reclaims wholesale.
        for thread in 0..PE_THREADS {
            let (low, _) = thread_stack(thread);
            for page in 0..PE_THREAD_STACK_BYTES / PAGE {
                let frame = zeroed(&mut slot.frames).ok_or_else(exhausted)?;
                space
                    .map_user(&mut slot.frames, low + page * PAGE, frame, true, false)
                    .ok_or_else(exhausted)?;
            }
        }
        let command = zeroed(&mut slot.frames).ok_or_else(exhausted)?;
        unsafe {
            ptr::copy_nonoverlapping(
                command_line.as_ptr(),
                command as *mut u8,
                command_line.len(),
            );
            // GetCommandLineW's copy on the same zeroed page (so its
            // terminator is already there): the line was proved ASCII
            // above, so each byte is exactly its own UTF-16 unit.
            let wide = (command + (pe::COMMAND_LINE_W - pe::COMMAND_LINE)) as *mut u8;
            for (i, &b) in command_line.iter().enumerate() {
                ptr::copy_nonoverlapping((b as u16).to_le_bytes().as_ptr(), wide.add(i * 2), 2);
            }
        };
        space
            .map_user(&mut slot.frames, pe::COMMAND_LINE, command, true, false)
            .ok_or_else(exhausted)?;
        // The two arenas, sized from what this slot's pool has
        // left after the image and stacks, and zeroed whole:
        // they are mapped read/write from the start, so anything
        // less would hand the previous program's bytes to this
        // one.
        let remaining = slot
            .frames
            .usable_pages
            .saturating_sub(slot.frames.handed_out);
        let arena = arena_pages(remaining);
        let virtual_frames = slot.frames.alloc(arena).ok_or_else(exhausted)?;
        let heap_frames = slot.frames.alloc(arena).ok_or_else(exhausted)?;
        unsafe {
            ptr::write_bytes(virtual_frames as *mut u8, 0, (arena * PAGE) as usize);
            ptr::write_bytes(heap_frames as *mut u8, 0, (arena * PAGE) as usize);
        }
        for page in 0..arena {
            space
                .map_user(
                    &mut slot.frames,
                    pe::VIRTUAL_ARENA + page * PAGE,
                    virtual_frames + page * PAGE,
                    true,
                    false,
                )
                .ok_or_else(exhausted)?;
        }
        for page in 0..arena {
            space
                .map_user(
                    &mut slot.frames,
                    pe::HEAP_ARENA + page * PAGE,
                    heap_frames + page * PAGE,
                    true,
                    false,
                )
                .ok_or_else(exhausted)?;
        }
        // The PEB and one TEB per thread slot, filled in their
        // physical frames before mapping: the desktop's tables are
        // loaded here, not the process's, so these writes cannot go
        // through user addresses.  Extra-thread TEBs start with id 0;
        // CreateThread refills its slot's TEB with the real id.
        let peb_frames = slot.frames.alloc(pe::PEB_PAGES).ok_or_else(exhausted)?;
        let teb_frames = slot
            .frames
            .alloc(pe::TEB_STRIDE / PAGE * (PE_THREADS as u64 + 1))
            .ok_or_else(exhausted)?;
        unsafe {
            ptr::write_bytes(peb_frames as *mut u8, 0, (pe::PEB_PAGES * PAGE) as usize);
            ptr::write_bytes(
                teb_frames as *mut u8,
                0,
                (pe::TEB_STRIDE * (PE_THREADS as u64 + 1)) as usize,
            );
        }
        build_peb(peb_frames, path, command_line, cwd, &loaded);
        build_teb(teb_frames, 0, pe_main_thread_id(pe), pe_pid(pe));
        for thread in 0..PE_THREADS {
            build_teb(
                teb_frames + (thread as u64 + 1) * pe::TEB_STRIDE,
                thread + 1,
                0,
                pe_pid(pe),
            );
        }
        for page in 0..pe::PEB_PAGES {
            space
                .map_user(
                    &mut slot.frames,
                    pe::PEB_ADDR + page * PAGE,
                    peb_frames + page * PAGE,
                    true,
                    false,
                )
                .ok_or_else(exhausted)?;
        }
        for page in 0..pe::TEB_STRIDE / PAGE * (PE_THREADS as u64 + 1) {
            space
                .map_user(
                    &mut slot.frames,
                    pe::TEB_BASE + page * PAGE,
                    teb_frames + page * PAGE,
                    true,
                    false,
                )
                .ok_or_else(exhausted)?;
        }
        // COM: four read-only vtable pages the kernel builds now
        // (every entry a compatibility trampoline, unsupported
        // methods an E_NOTIMPL stub), and four read/write NX pages
        // for object headers.  No object exists until a call
        // creates one, and the kernel's state, not these pages,
        // is authoritative.
        let vtables = slot.frames.alloc(pe::COM_TABLE_PAGES).ok_or_else(exhausted)?;
        unsafe {
            ptr::write_bytes(vtables as *mut u8, 0,
                             (pe::COM_TABLE_PAGES * PAGE) as usize)
        };
        win32::build_com_vtables(vtables);
        for page in 0..pe::COM_TABLE_PAGES {
            space
                .map_user(&mut slot.frames, pe::COM_VTABLES + page * PAGE,
                          vtables + page * PAGE, false, false)
                .ok_or_else(exhausted)?;
        }
        let objects = slot.frames.alloc(pe::COM_TABLE_PAGES).ok_or_else(exhausted)?;
        unsafe {
            ptr::write_bytes(objects as *mut u8, 0,
                             (pe::COM_TABLE_PAGES * PAGE) as usize)
        };
        for page in 0..pe::COM_TABLE_PAGES {
            space
                .map_user(&mut slot.frames, pe::COM_OBJECTS + page * PAGE,
                          objects + page * PAGE, true, false)
                .ok_or_else(exhausted)?;
        }
        // The 2 MiB Direct3D Map arena (pe.rs): private zeroed
        // pages, read/write and NX, reset with the pool each run.
        let map_frames = slot.frames.alloc(pe::COM_MAP_PAGES).ok_or_else(exhausted)?;
        unsafe {
            ptr::write_bytes(
                map_frames as *mut u8,
                0,
                (pe::COM_MAP_PAGES * PAGE) as usize,
            )
        };
        for page in 0..pe::COM_MAP_PAGES {
            space
                .map_user(
                    &mut slot.frames,
                    pe::COM_MAP + page * PAGE,
                    map_frames + page * PAGE,
                    true,
                    false,
                )
                .ok_or_else(exhausted)?;
        }
        // Static TLS blocks (per-thread EXE and DLL templates)
        // and the per-thread loader/exception arena.
        let tls_frames = slot.frames.alloc(pe::TLS_ARENA_PAGES).ok_or_else(exhausted)?;
        let loader_frames = slot
            .frames
            .alloc(pe::LOADER_PAGES_PER_THREAD * (PE_THREADS as u64 + 1))
            .ok_or_else(exhausted)?;
        unsafe {
            ptr::write_bytes(
                tls_frames as *mut u8,
                0,
                (pe::TLS_ARENA_PAGES * PAGE) as usize,
            );
            ptr::write_bytes(
                loader_frames as *mut u8,
                0,
                (pe::LOADER_PAGES_PER_THREAD * (PE_THREADS as u64 + 1) * PAGE) as usize,
            );
        }
        for page in 0..pe::TLS_ARENA_PAGES {
            space
                .map_user(
                    &mut slot.frames,
                    pe::TLS_ARENA + page * PAGE,
                    tls_frames + page * PAGE,
                    true,
                    false,
                )
                .ok_or_else(exhausted)?;
        }
        for page in 0..pe::LOADER_PAGES_PER_THREAD * (PE_THREADS as u64 + 1) {
            space
                .map_user(
                    &mut slot.frames,
                    pe::LOADER_ARENA + page * PAGE,
                    loader_frames + page * PAGE,
                    true,
                    false,
                )
                .ok_or_else(exhausted)?;
        }
        unsafe {
            let list = &mut (*ptr::addr_of_mut!(REGIONS))[process];
            list[..loaded.region_count].copy_from_slice(&loaded.regions[..loaded.region_count]);
            let mut at = loaded.region_count;
            for region in [
                (PE_STACK_TOP - PE_STACK_PAGES * PAGE, PE_STACK_TOP, true),
                (pe::COMMAND_LINE, pe::COMMAND_LINE + PAGE, true),
                (pe::VIRTUAL_ARENA, pe::VIRTUAL_ARENA + arena * PAGE, true),
                (pe::HEAP_ARENA, pe::HEAP_ARENA + arena * PAGE, true),
                (pe::PEB_ADDR, pe::PEB_ADDR + pe::PEB_PAGES * PAGE, true),
                (
                    pe::TEB_BASE,
                    pe::TEB_BASE + pe::TEB_STRIDE * (PE_THREADS as u64 + 1),
                    true,
                ),
                (pe::COM_VTABLES, pe::COM_VTABLES + pe::COM_TABLE_PAGES * PAGE, false),
                (pe::COM_OBJECTS, pe::COM_OBJECTS + pe::COM_TABLE_PAGES * PAGE, true),
                (pe::COM_MAP, pe::COM_MAP + pe::COM_MAP_PAGES * PAGE, true),
                (pe::TLS_ARENA, pe::TLS_ARENA + pe::TLS_ARENA_PAGES * PAGE, true),
                (
                    pe::LOADER_ARENA,
                    pe::LOADER_ARENA
                        + pe::LOADER_PAGES_PER_THREAD * (PE_THREADS as u64 + 1) * PAGE,
                    true,
                ),
            ] {
                list[at] = region;
                at += 1;
            }
            for thread in 0..PE_THREADS {
                let (low, top) = thread_stack(thread);
                list[at] = (low, top, true);
                at += 1;
            }
            (*ptr::addr_of_mut!(REGION_COUNTS))[process] = at;
            (*ptr::addr_of_mut!(PE_EXECUTABLE))[pe] = loaded.executable;
            (*ptr::addr_of_mut!(PE_EXECUTABLE_COUNTS))[pe] = loaded.executable_count;
            (&mut (*ptr::addr_of_mut!(PE_NAMES))[pe])[..path_len].copy_from_slice(path);
        }
        PE_NAME_LENS[pe].store(path_len, Ordering::SeqCst);
        PE_OUTPUT_LENS[pe].store(0, Ordering::SeqCst);
        EXIT_CODES[process].store(0, Ordering::SeqCst);
        FAULT_ERRORS[process].store(0, Ordering::SeqCst);
        FAULT_VECTORS[process].store(0, Ordering::SeqCst);
        win32::reset(pe);
        win32::begin_process(pe, path, &loaded, arena);
        slot.cr3 = space.root();
        slot.compat_frame = loaded.compat_frame;

        // Windows x64 entry alignment: rsp % 16 == 8.
        let context = user_context(
            kernel_stack,
            kernel_stack_size,
            loaded.entry,
            PE_STACK_TOP - 8,
        );
        if !tasks::install_user(
            process,
            context,
            space.root(),
            kernel_stack + kernel_stack_size,
            pe::teb_address(0),
        ) {
            finish_pe(process);
            return Err(pe::Error::new("two EXEs at a time: the slot is busy"));
        }
        STATES[process].store(1, Ordering::SeqCst);
        PE_POOL_USED[pe].store(slot.frames.handed_out, Ordering::SeqCst);
        let run = PE_RUNS.fetch_add(1, Ordering::SeqCst) + 1;
        serial::write(b"pe: slot ");
        serial::num(pe as u64);
        serial::write(b" ");
        serial::write(path);
        serial::write(b" launched in ring 3, run ");
        serial::num(run);
        serial::write(b", fresh CR3=");
        serial::num(space.root());
        serial::write(b", pool ");
        serial::num(slot.frames.handed_out);
        serial::write(b"/");
        serial::num(slot.pool_pages);
        serial::write(b" pages, command line: ");
        serial::write(command_line);
        serial::write(b"\n");
        Ok(pe)
    }

    /// LoadLibrary's kernel half: map a fresh dependency graph
    /// into the caller's own address space from its own pool and
    /// register its regions and executable sections with the
    /// syscall doors.  The caller (win32.rs) owns the module and
    /// export tables, the loader lock, and patching the attach
    /// queue (patch_loader_queue) for the ring-3 stub to run.
    pub fn load_runtime_graph(
        process: usize,
        exe_path: &[u8],
        name: &[u8],
        first_slot: usize,
        loaded_dlls: &[pe::DllInfo],
        exports: &mut [pe::Export],
        export_count: &mut usize,
        next_tls_index: u32,
    ) -> Result<&'static pe::RuntimeGraph, (pe::Error, usize)> {
        let Some(pe) = pe_slot(process) else {
            return Err((pe::Error::new("not a PE process"), 0));
        };
        let Some(slot) = (unsafe {
            (*ptr::addr_of_mut!(PE_SLOTS_STATE))[pe].as_mut()
        }) else {
            return Err((pe::Error::new("EXE slot unavailable"), 0));
        };
        if slot.cr3 == 0 {
            return Err((pe::Error::new("no running program"), 0));
        }
        let mut space = paging::AddressSpace::from_root(slot.cr3, slot.nx);
        let graph = pe::load_runtime_graph(
            &mut slot.frames,
            &mut space,
            exe_path,
            name,
            first_slot,
            loaded_dlls,
            exports,
            export_count,
            next_tls_index,
        )?;
        unsafe {
            let count = &mut (*ptr::addr_of_mut!(REGION_COUNTS))[process];
            let list = &mut (*ptr::addr_of_mut!(REGIONS))[process];
            for region in &graph.regions[..graph.region_count] {
                if *count < list.len() {
                    list[*count] = *region;
                    *count += 1;
                }
            }
            let ecount = &mut (*ptr::addr_of_mut!(PE_EXECUTABLE_COUNTS))[pe];
            let elist = &mut (*ptr::addr_of_mut!(PE_EXECUTABLE))[pe];
            for section in &graph.executable[..graph.executable_count] {
                if *ecount < elist.len() {
                    elist[*ecount] = *section;
                    *ecount += 1;
                }
            }
        }
        PE_POOL_USED[pe].store(slot.frames.handed_out, Ordering::SeqCst);
        Ok(graph)
    }

    /// Write the loader callback queue into the calling thread's
    /// loader arena (second page; the compat pages stay read-only
    /// executable): header count/failed/done/start/parameter,
    /// then 32-byte (function, base, reason, flags) entries.
    pub fn patch_loader_queue(
        process: usize,
        entries: &[(u64, u64, u64, u64)],
        start: u64,
        parameter: u64,
    ) -> bool {
        if entries.len() > 192 {
            return false;
        }
        let thread = tasks::current_thread().map_or(0, |slot| slot + 1);
        let queue = pe::loader_page(thread) + 4096;
        let mut header = [0u8; 64];
        for (i, value) in [
            entries.len() as u64,
            0,
            0,
            start,
            parameter,
            0,
            0,
            0,
        ]
        .iter()
        .enumerate()
        {
            header[i * 8..i * 8 + 8].copy_from_slice(&value.to_le_bytes());
        }
        if !copy_to_user(process, queue, &header) {
            return false;
        }
        for (i, &(function, base, reason, flags)) in entries.iter().enumerate() {
            let mut raw = [0u8; 32];
            for (j, value) in [function, base, reason, flags].iter().enumerate() {
                raw[j * 8..j * 8 + 8].copy_from_slice(&value.to_le_bytes());
            }
            if !copy_to_user(process, queue + 64 + i as u64 * 32, &raw) {
                return false;
            }
        }
        true
    }

    /// Desktop-only deferred PE I/O. The caller holds IRQs off while
    /// selecting a live slot and keeps them off until its CR3 is restored.
    /// The desktop stack and kernel have the same mappings in every PE.
    fn with_pe_address_space(slot: usize, work: impl FnOnce(usize)) {
        let Some(cr3) = (unsafe { &*ptr::addr_of!(PE_SLOTS_STATE) })[slot]
            .as_ref().map(|s| s.cr3).filter(|&cr3| cr3 != 0) else { return; };
        let previous: u64;
        unsafe {
            asm!("mov {}, cr3", out(reg) previous, options(nostack));
            asm!("mov cr3, {}", in(reg) cr3, options(nostack));
        }
        work(pe_process(slot));
        unsafe { asm!("mov cr3, {}", in(reg) previous, options(nostack)) };
    }

    pub fn poll_pe_io(turn: &mut usize) -> Option<(usize, usize)> {
        // This entry point is called only from the desktop loop, whose
        // IRQs are enabled. Polling disk I/O shares the storage DMA state
        // with the synchronous paths, so do not preempt it with a syscall.
        unsafe { asm!("cli", options(nostack)) };
        if let Some(serviced) = win32::poll_overlapped_reads(*turn) { *turn = serviced; }
        let launched = win32::service_spawn();
        unsafe { asm!("sti", options(nostack)) };
        launched
    }

    /// A whole declared range inside one of the caller's own
    /// regions, checked before any of it is touched.  The GPU
    /// upload asks this first, so a rectangle can never be half
    /// copied before it walks off its buffer.
    fn user_range(process: usize, ptr: u64, len: u64) -> bool {
        len > 0
            && ptr.checked_add(len).is_some_and(|end| {
                regions(process)
                    .iter()
                    .any(|(lo, hi, _)| ptr >= *lo && end <= *hi)
            })
    }

    fn copy_from_user(process: usize, ptr: u64, out: &mut [u8]) -> bool {
        let len = out.len();
        let end = match ptr.checked_add(len as u64) {
            Some(e) => e,
            _ => return false,
        };
        if !regions(process)
            .iter()
            .any(|(lo, hi, _)| ptr >= *lo && end <= *hi)
        {
            return false;
        }
        // The caller's CR3 is still loaded, so its addresses are the
        // ones it meant. Honour SMAP if firmware left it on.
        let cr4: u64;
        unsafe { asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack)) };
        let smap = cr4 & (1 << 21) != 0;
        if smap {
            unsafe { asm!("stac", options(nomem, nostack)) };
        }
        unsafe { ptr::copy_nonoverlapping(ptr as *const u8, out.as_mut_ptr(), len) };
        if smap {
            unsafe { asm!("clac", options(nomem, nostack)) };
        }
        true
    }

    fn with_user_access<T>(f: impl FnOnce() -> T) -> T {
        let cr4: u64;
        unsafe { asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack)) };
        let smap = cr4 & (1 << 21) != 0;
        if smap {
            unsafe { asm!("stac", options(nomem, nostack)) };
        }
        let result = f();
        if smap {
            unsafe { asm!("clac", options(nomem, nostack)) };
        }
        result
    }

    fn user_write_range(process: usize, ptr: u64, len: usize) -> bool {
        // A syscall must not write around a read-only or executable page.
        ptr.checked_add(len as u64).is_some_and(|end| {
            regions(process).iter().any(|&(lo, hi, w)| w && ptr >= lo && end <= hi)
        })
    }

    fn copy_to_user(process: usize, ptr: u64, bytes: &[u8]) -> bool {
        if !user_write_range(process, ptr, bytes.len()) {
            return false;
        }
        with_user_access(|| unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len())
        });
        true
    }

    fn user_path(process: usize, ptr: u64, out: &mut [u8]) -> Option<usize> {
        let (lo, hi, _) = *regions(process)
            .iter()
            .find(|(lo, hi, _)| ptr >= *lo && ptr < *hi)?;
        let _ = lo;
        let available = ((hi - ptr) as usize).min(out.len());
        with_user_access(|| {
            for i in 0..available {
                let b = unsafe { *((ptr + i as u64) as *const u8) };
                if b == 0 {
                    return (i > 0).then_some(i);
                }
                out[i] = b;
            }
            None
        })
    }

    /// Console bytes from one process, validated as one range first
    /// and copied in small chunks.  PE output is also kept (bounded)
    /// for the desktop; the serial log gets all of it.
    fn write_console(process: usize, ptr: u64, len: usize) -> Option<usize> {
        if len > 64 * 1024 {
            return None;
        }
        let end = ptr.checked_add(len as u64)?;
        if len > 0
            && !regions(process)
                .iter()
                .any(|(lo, hi, _)| ptr >= *lo && end <= *hi)
        {
            return None;
        }
        let mut done = 0;
        while done < len {
            let n = (len - done).min(256);
            let mut buf = [0u8; 256];
            if !copy_from_user(process, ptr + done as u64, &mut buf[..n]) {
                return None;
            }
            emit_console(process, &buf[..n]);
            done += n;
        }
        Some(len)
    }

    /// Console bytes the kernel already holds (WriteConsoleW after
    /// its strict UTF-16 check, or one chunk of write_console): the
    /// desktop keeps the first 4 KiB of a run, the serial log
    /// gets all of it, exactly as for the ANSI call.
    fn emit_console(process: usize, bytes: &[u8]) {
        if let Some(slot) = pe_slot(process) {
            let kept = PE_OUTPUT_LENS[slot].load(Ordering::SeqCst);
            let take = bytes.len().min(PE_OUTPUT_MAX.saturating_sub(kept));
            unsafe {
                (&mut (*ptr::addr_of_mut!(PE_OUTPUTS))[slot])[kept..kept + take]
                    .copy_from_slice(&bytes[..take])
            };
            PE_OUTPUT_LENS[slot].store(kept + take, Ordering::SeqCst);
        }
        serial::write(bytes);
    }

    /// Context offsets from the stub: RDI +64, RSI +72, RDX +96, RAX +112,
    /// then RIP/CS/RFLAGS/RSP/SS from +120.
    #[no_mangle]
    extern "C" fn flow_on_syscall(context: u64) -> u64 {
        SYSCALLS.fetch_add(1, Ordering::SeqCst);
        let reg = |offset: u64| unsafe { *((context + offset) as *const u64) };
        let set_rax = |value: u64| unsafe { *((context + 112) as *mut u64) = value };
        let Some(process) = tasks::current_user() else {
            set_rax(u64::MAX);
            return context;
        };
        match reg(112) {
            1 => {
                let len = reg(72) as usize;
                if len <= 256 && write_console(process, reg(64), len).is_some() {
                    set_rax(len as u64);
                } else {
                    set_rax(u64::MAX);
                }
            }
            2 => set_rax(TICKS.load(Ordering::SeqCst)),
            3 => {
                set_rax(0);
                return tasks::yield_current(context);
            }
            4 => {
                if is_pe(process) {
                    win32::report_child_exit(process, reg(64) as u32, true);
                    finish_pe(process);
                }
                STATES[process].store(2, Ordering::SeqCst);
                EXIT_CODES[process].store(reg(64) as u32 as u64, Ordering::SeqCst);
                serial::write(b"user P");
                serial::num(process as u64 + 1);
                serial::write(b" exited, code=");
                serial::num(reg(64) as u32 as u64);
                serial::write(b"\n");
                // ExitProcess, from any thread: every thread of the
                // process dies with it, running or waiting.
                return tasks::terminate_process(process);
            }
            5 => {
                COUNTERS[process].store(reg(64), Ordering::SeqCst);
                set_rax(0);
            }
            6 => {
                let mut path = [0u8; 64];
                let len = (reg(96) as usize).min(512);
                let mut buf = [0u8; 512];
                let read = user_path(process, reg(64), &mut path)
                    .and_then(|n| storage::read_file(&path[..n], &mut buf[..len]));
                match read {
                    Some(n) if copy_to_user(process, reg(72), &buf[..n]) => {
                        serial::write(b"user P");
                        serial::num(process as u64 + 1);
                        serial::write(b" read_file syscall: ");
                        serial::num(n as u64);
                        serial::write(b" bytes off the data disk\n");
                        set_rax(n as u64);
                    }
                    _ => set_rax(u64::MAX),
                }
            }
            7 if is_pe(process) => {
                let result = win32::call(process, reg(64), reg(72));
                if result == win32::KILL_PROCESS {
                    win32::report_child_exit(process, win32::unhandled_exit_code(), true);
                    finish_pe(process);
                    STATES[process].store(3, Ordering::SeqCst);
                    serial::write(b"user P");
                    serial::num(process as u64 + 1);
                    serial::write(b" killed: unhandled exception\n");
                    return tasks::terminate_process(process);
                }
                set_rax(result);
            }
            8 if is_pe(process) => {
                // ExitThread, or a thread procedure's return.  One
                // thread ends; the process ends only when it was the
                // last one running, with that thread's code.
                if tasks::current_thread().is_none() {
                    win32::report_child_exit(process, reg(64) as u32, false);
                }
                match win32::thread_exited(process, reg(64) as u32) {
                    Some(code) => {
                        win32::report_child_exit(process, code, true);
                        finish_pe(process);
                        STATES[process].store(2, Ordering::SeqCst);
                        EXIT_CODES[process].store(code as u64, Ordering::SeqCst);
                        serial::write(b"user P");
                        serial::num(process as u64 + 1);
                        serial::write(b" exited, code=");
                        serial::num(code as u64);
                        serial::write(b" (its last thread)\n");
                        return tasks::terminate_process(process);
                    }
                    None => return tasks::terminate_current(),
                }
            }
            9 if is_pe(process) => {
                // Flow's native GPU ABI.  The argument block is
                // copied in whole, and gpu.rs gets three doors into
                // this process's pages and no pointer of its own.
                let mut raw = [0u8; 96];
                if !copy_from_user(process, reg(72), &mut raw) {
                    set_rax((-6i64) as u64); // ERR_BAD_POINTER
                } else {
                    let mut a = [0u64; 12];
                    for (i, value) in a.iter_mut().enumerate() {
                        *value = u64::from_le_bytes(raw[i * 8..i * 8 + 8].try_into().unwrap());
                    }
                    set_rax(gpu::user_call(
                        process,
                        reg(64),
                        &a,
                        &|at, out| copy_from_user(process, at, out),
                        &|at, bytes| copy_to_user(process, at, bytes),
                        &|at, len| user_range(process, at, len),
                    ) as u64);
                }
            }
            10 if is_pe(process) => {
                set_rax(audio::preview_call(process, reg(64), reg(72), reg(96),
                    &|at, out| copy_from_user(process, at, out)) as u64);
            }
            11 if is_pe(process) => {
                set_rax(native_video::call(process, reg(64), reg(72), reg(96),
                    &|at, out| copy_from_user(process, at, out)));
            }
            _ => set_rax(u64::MAX),
        }
        context
    }

    /// A page fault from ring 3: record it, kill that one process,
    /// and hand the stub somebody else's context. `None` means the
    /// fault was the kernel's own and stays fatal.
    pub fn on_user_fault(context: u64, cr2: u64, error: u64) -> Option<u64> {
        // SEH first: a handled access violation resumes the same
        // thread through the compat dispatch entry.
        if let Some(process) = tasks::current_user() {
            let cs = unsafe { *((context + 128) as *const u64) };
            if cs & 3 == 3
                && is_pe(process)
                && win32::dispatch_cpu_exception(process, context, 14, error, cr2)
            {
                return Some(context);
            }
        }
        let next = kill_user(context, 14, error)?;
        serial::write(b" cr2=");
        serial::num(cr2);
        serial::write(b"\n");
        Some(next)
    }

    /// Any other CPU exception from ring 3 (divide error, invalid
    /// opcode including AVX while XSAVE is off, general protection,
    /// x87/SSE and their neighbours): same one-process death.
    pub fn on_user_exception(context: u64, vector: u64, error: u64) -> Option<u64> {
        if let Some(process) = tasks::current_user() {
            let cs = unsafe { *((context + 128) as *const u64) };
            if cs & 3 == 3
                && is_pe(process)
                && win32::dispatch_cpu_exception(process, context, vector, error, 0)
            {
                return Some(context);
            }
        }
        let next = kill_user(context, vector, error)?;
        serial::write(b"\n");
        Some(next)
    }

    fn kill_user(context: u64, vector: u64, error: u64) -> Option<u64> {
        let cs = unsafe { *((context + 128) as *const u64) };
        if cs & 3 != 3 {
            return None;
        }
        let process = tasks::current_user()?;
        if is_pe(process) {
            // Handles and syscall regions die now; the frame pool
            // is reset wholesale by the next load in this slot.
            let status = match vector {
                0 => 0xc000_0094,
                3 => 0x8000_0003,
                6 => 0xc000_001d,
                12 => 0xc000_00fd,
                13 | 14 => 0xc000_0005,
                _ => 0xc000_0144,
            };
            win32::report_child_exit(process, status, true);
            finish_pe(process);
        }
        STATES[process].store(3, Ordering::SeqCst);
        FAULT_ERRORS[process].store(error, Ordering::SeqCst);
        FAULT_VECTORS[process].store(vector, Ordering::SeqCst);
        serial::write(b"user P");
        serial::num(process as u64 + 1);
        serial::write(b" killed: exception vector=");
        serial::num(vector);
        serial::write(b" error=");
        serial::num(error);
        serial::write(b" rip=");
        serial::num(unsafe { *((context + 120) as *const u64) });
        serial::write(b" counter=");
        serial::num(COUNTERS[process].load(Ordering::SeqCst));
        serial::write(b" -- kernel and the other tasks keep running;");
        // A crash is the process's, not one thread's: siblings that
        // share its tables and handles die with it.
        Some(tasks::terminate_process(process))
    }
}

// ---- screen --------------------------------------------------------------------

struct Facts {
    usable_mib: u64,
    regions: usize,
    heap_kib: usize,
    self_test: bool,
    mapped_mib: u64,
    tables: u64,
    faults_caught: u64,
    wx: bool,
    nx: bool,
    write_combining: bool,
    width: i32,
    height: i32,
    /// The UEFI GOP framebuffer as handed over: pixels per scan
    /// line, pixel order, and size in bytes.  No EDID was read and
    /// there is no GPU driver, so Settings can say exactly that.
    stride: i32,
    bgr: bool,
    frame_buffer_size: u64,
    storage: storage::Info,
}

struct Buf {
    bytes: [u8; 96],
    len: usize,
}

impl Buf {
    fn new() -> Self {
        Buf {
            bytes: [0; 96],
            len: 0,
        }
    }
    fn s(&mut self, s: &str) -> &mut Self {
        for b in s.bytes() {
            if self.len < self.bytes.len() {
                self.bytes[self.len] = b;
                self.len += 1;
            }
        }
        self
    }
    fn n(&mut self, mut n: u64) -> &mut Self {
        if n == 0 {
            return self.s("0");
        }
        let mut tmp = [0u8; 20];
        let mut i = 0;
        while n > 0 {
            tmp[i] = b'0' + (n % 10) as u8;
            n /= 10;
            i += 1;
        }
        while i > 0 {
            i -= 1;
            if self.len < self.bytes.len() {
                self.bytes[self.len] = tmp[i];
                self.len += 1;
            }
        }
        self
    }
    fn hex(&mut self, n: u64) -> &mut Self {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        self.s("0x");
        let mut shift = 60;
        while shift > 0 && (n >> shift) & 0xf == 0 {
            shift -= 4;
        }
        loop {
            if self.len < self.bytes.len() {
                self.bytes[self.len] = HEX[((n >> shift) & 0xf) as usize];
                self.len += 1;
            }
            if shift == 0 {
                break;
            }
            shift -= 4;
        }
        self
    }
    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

// ---- kernel ---------------------------------------------------------------------

fn kernel_main(info: BootInfo) -> ! {
    rtc::capture_boot();
    // The boot page the author chose on 2026-12-17 (mockup 3, the
    // night glass card) replaces the splash he had removed on
    // 2026-12-14.  Its orange bar shows these real stages and
    // nothing waits for it: each stage draws once, presents, and
    // boot continues at once; the first desktop/lock frame
    // replaces it.  The canvas buffers are the loader-data
    // addresses from before ExitBootServices; paging maps them
    // again for the desktop.
    let canvas = unsafe {
        Canvas::new(
            info.buffers[0] as *mut u32,
            info.buffers[1] as *mut u32,
            info.buffers[2] as *mut u32,
            info.buffers[3] as *mut u32,
            info.buffers[4] as *mut u32,
            info.width,
            info.height,
        )
    };
    let boot_stage = |permille: i32| {
        desktop::draw_boot_page(&canvas, permille);
        if !gpu::present(&canvas) {
            unsafe {
                canvas.present(info.frame_buffer, info.stride, info.bgr)
            };
        }
        serial::write(b"boot page stage ");
        serial::num(permille as u64);
        serial::write(b"/1000\n");
    };
    boot_stage(100);
    tasks::init_fpu();
    load_tables();
    serial::write(b"GDT+IDT loaded\n");
    // Prove the IDT before trusting it with hardware.
    unsafe { asm!("int3", options(nomem, nostack)) };
    serial::write(b"breakpoint caught\n");

    let (mut frames, map_entries) = Frames::from_map(&info);
    serial::write(b"memory map entries=");
    serial::num(map_entries as u64);
    serial::write(b" usable MiB=");
    serial::num(frames.usable_pages * 4 / 1024);
    serial::write(b"\n");
    boot_stage(300);

    // Self-test: a frame holds a pattern, free/realloc returns it, and
    // heap blocks are aligned, distinct and writable.
    let mut ok = true;
    if let Some(frame) = frames.alloc(1) {
        unsafe {
            (frame as *mut u64).write_volatile(0xf10f_05e5_1234_5678);
            ok &= (frame as *const u64).read_volatile() == 0xf10f_05e5_1234_5678;
        }
        frames.free(frame);
        ok &= frames.alloc(1) == Some(frame);
    } else {
        ok = false;
    }
    let heap_base = frames.alloc(256).unwrap_or(0);
    ok &= heap_base != 0;
    let mut heap = Heap {
        base: heap_base,
        size: 256 * 4096,
        used: 0,
    };
    if heap_base != 0 {
        let a = heap.alloc(64, 16);
        let b = heap.alloc(4096, 4096);
        match (a, b) {
            (Some(a), Some(b)) => unsafe {
                ptr::write_bytes(a, 0xa5, 64);
                ptr::write_bytes(b, 0x5a, 4096);
                ok &= *a == 0xa5 && *a.add(63) == 0xa5 && *b == 0x5a && *b.add(4095) == 0x5a;
                ok &= b as usize % 4096 == 0;
            },
            _ => ok = false,
        }
    }
    serial::write(if ok {
        b"memory self-test passed\n"
    } else {
        b"memory self-test FAILED\n"
    });

    // Task stacks and probe pages first, so paging can leave their
    // guards unmapped in the tables it is about to build. The lowest
    // page of the kernel's own stack becomes its guard too.
    let mut stacks = [0u64; 3];
    // 3 embedded processes + two EXEs, each with a main thread
    // and 8 extra threads, every one with a guarded kernel stack
    // of its own.
    let mut process_stacks = [0u64; 21];
    let mut guards = [0u64; 25];
    guards[0] = info.stack_base;
    for (i, stack) in stacks.iter_mut().enumerate() {
        let base = frames.alloc(9).unwrap_or(0); // guard + 32 KiB
        guards[i + 1] = base;
        *stack = base + PAGE;
    }
    // PE kernel stacks are 128 KiB: a runtime loader graph, delay
    // entries and TLS templates are tens of KiB of checked state
    // even with the big tables in static scratch.
    for (i, stack) in process_stacks.iter_mut().enumerate() {
        let base = frames.alloc(33).unwrap_or(0); // guard + 128 KiB
        guards[4 + i] = base;
        *stack = base + PAGE;
    }
    let ro_page = frames.alloc(1).unwrap_or(0);
    let nx_page = frames.alloc(1).unwrap_or(0);
    if stacks.contains(&PAGE) || process_stacks.contains(&PAGE) || ro_page == 0 || nx_page == 0 {
        serial::write(b"not enough frames for stacks/probes\n");
        halt();
    }
    unsafe { (nx_page as *mut u8).write(0xc3) }; // RET, if NX ever let it run

    // ACPI before paging too: the tables are verified once against
    // the memory map and only the registers kept, so paging needs to
    // map at most the pages those registers live on.
    power::init(&info);

    // PCI first, while port I/O is all it takes, so paging can map
    // the AHCI, NVMe, e1000, xHCI and HDA windows it finds and no
    // other MMIO.
    let controllers = storage::discover();
    let nvme_controller = nvme::discover();
    let network = net::discover();
    let usb_controller = usb::discover();
    let audio_controller = audio::discover();
    gpu::scan_displays();
    let gpu_device = gpu::discover();
    // VirtIO-GPU first; the Bochs/QEMU std VGA is only looked for
    // when there is none, so one card is ever claimed.  The GOP
    // range is the one paging is about to map write-combining.
    let vga_device = if gpu_device.is_none() {
        gpu::discover_vga(
            info.width,
            info.height,
            info.frame_buffer,
            info.frame_buffer_size
                .max(info.stride as u64 * info.height as u64 * 4),
        )
    } else {
        None
    };
    let mut mmio = [(0u64, 0u64); 20];
    for (i, c) in controllers.items[..controllers.count].iter().enumerate() {
        mmio[i] = (c.abar, 16 * 1024);
    }
    let mut mmio_count = controllers.count;
    if let Some(device) = nvme_controller {
        mmio[mmio_count] = (device.mmio, device.mmio_bytes);
        mmio_count += 1;
    }
    if let Some(device) = network {
        mmio[mmio_count] = (device.mmio, device.mmio_bytes);
        mmio_count += 1;
    }
    if let Some(device) = usb_controller {
        mmio[mmio_count] = (device.mmio, device.mmio_bytes);
        mmio_count += 1;
    }
    if let Some(device) = audio_controller {
        mmio[mmio_count] = (device.mmio, device.mmio_bytes);
        mmio_count += 1;
    }
    if let Some(device) = gpu_device {
        for window in &device.windows[..device.window_count] {
            mmio[mmio_count] = *window;
            mmio_count += 1;
        }
    }
    let (acpi_mmio, acpi_count) = power::mmio_windows();
    for window in &acpi_mmio[..acpi_count] {
        mmio[mmio_count] = *window;
        mmio_count += 1;
    }
    let vga_window = vga_device.and_then(|device| device.map_window);
    let framebuffers = [vga_window.unwrap_or((0, 0))];
    let Some(paging) = paging::activate(
        &info,
        &mut frames,
        &guards,
        ro_page,
        nx_page,
        &mmio[..mmio_count],
        &framebuffers[..usize::from(vga_window.is_some())],
    ) else {
        serial::write(b"paging: out of frames for tables\n");
        halt();
    };
    serial::write(b"paging: CR3=");
    serial::num(paging.root);
    serial::write(b" mapped MiB=");
    serial::num(paging.mapped_pages * 4 / 1024);
    serial::write(b" tables=");
    serial::num(paging.tables);
    serial::write(b" faults caught=");
    serial::num(paging.faults_caught);
    serial::write(b"\n");

    // The GPU before the first frame: a VirtIO-GPU is taken over
    // whole (resources, scanout, flip chain), anything else keeps
    // the Bochs VGA sets its VBE mode, anything else keeps the GOP
    // framebuffer.  Nothing is presented here either way.
    gpu::init(gpu_device, vga_device, &mut frames, info.width, info.height);
    boot_stage(500);

    // Storage before processes, so the read_file syscall has a disk
    // under it from the first tick. Polling, interrupts still off.
    let disk = storage::init(&controllers, nvme_controller, &mut frames);

    // The network is polling too, and DHCP runs here with bounded
    // spins while interrupts are still off. Absence or failure only
    // means no address; the desktop boots either way.
    net::init(network, &mut frames);
    boot_stage(700);

    tasks::init(
        stacks,
        32 * 1024,
        paging.root,
        info.stack_base + KERNEL_STACK_PAGES * PAGE,
    );
    // The rogue process is handed the kernel image base on purpose:
    // a present, supervisor-only page, so its fault proves isolation
    // rather than a missing mapping.
    procs::init(
        &mut frames,
        paging.root,
        paging.nx,
        process_stacks,
        128 * 1024,
        info.image_base,
    );
    tasks::start();
    init_pic_pit_keyboard();
    serial::write(
        b"interrupts on: PIT 100Hz scheduling desktop/A/B/idle/P1/P2/P3 + PS/2 keyboard IRQ1 + mouse IRQ12; two EXE slots dormant\n",
    );
    unsafe { asm!("sti", options(nomem, nostack)) };

    // USB after interrupts: port reset and recovery delays run on
    // the tick, and failure here only means PS/2, as before.
    usb::init(usb_controller, &mut frames);
    boot_stage(880);

    // Sound on the same terms: codec enumeration delays need the
    // tick, and failure only means a quiet machine.
    audio::init(audio_controller, &mut frames);
    PHYSICAL_USABLE_BYTES.store(frames.usable_pages * PAGE, Ordering::Relaxed);
    PHYSICAL_AVAILABLE_BYTES.store(
        frames.usable_pages.saturating_sub(frames.handed_out) * PAGE,
        Ordering::Relaxed,
    );

    let facts = Facts {
        usable_mib: frames.usable_pages * 4 / 1024,
        regions: frames.count,
        heap_kib: heap.size / 1024,
        self_test: ok,
        mapped_mib: paging.mapped_pages * 4 / 1024,
        tables: paging.tables,
        faults_caught: paging.faults_caught,
        wx: paging.wx,
        nx: paging.nx,
        write_combining: paging.write_combining,
        width: info.width,
        height: info.height,
        stride: info.stride,
        bgr: info.bgr,
        frame_buffer_size: info.frame_buffer_size,
        storage: disk,
    };
    // The desktop first: it reads FLOWOS.CFG off the data disk, so
    // the wallpaper and language are the saved ones from the start.
    boot_stage(1000);
    let mut desktop = desktop::Desktop::new(info.width, info.height);
    desktop::draw_wallpaper(&canvas, desktop.wallpaper());
    canvas.save_base(1);
    serial::write(
        b"desktop: System + Files open, editor/calculator/settings/terminal/browser in the Dock\n",
    );
    let mut shown_tick = u64::MAX;
    // Honest frame costs, TSC cycles for draw+present, so speed
    // claims come from the machine and not from how it felt.
    let (mut full_n, mut full_cycles, mut cursor_n, mut cursor_cycles) =
        (0u64, 0u64, 0u64, 0u64);
    let (mut gui_n, mut gui_cycles) = (0u64, 0u64);
    let mut record_repaint = false;
    let mut last_io_tick = u64::MAX;
    let mut io_turn = 0;
    loop {
        let now = TICKS.load(Ordering::SeqCst);
        if now != last_io_tick {
            last_io_tick = now;
            if let Some((parent, child)) = procs::poll_pe_io(&mut io_turn) {
                desktop.accept_child_launch(parent, child);
            }
        }
        let tick = now / 50; // live values 2x/s
        audio::preview_poll();
        let mut input = desktop.update();
        let recorder_due = desktop.screen_record_due() | core::mem::take(&mut record_repaint);
        input |= recorder_due;
        if desktop.take_wallpaper_dirty() {
            desktop::draw_wallpaper(&canvas, desktop.wallpaper());
            canvas.save_base(1);
            input = true;
        }
        let gui_only = desktop.take_gui_only();
        let cursor_only = desktop.take_cursor_only();
        // While a program window is up, the half-second live-values
        // repaint does not steal the frame; input still redraws all.
        let periodic = tick != shown_tick && !desktop.gui_visible_now();
        if periodic || input {
            shown_tick = tick;
            let t0 = unsafe { core::arch::x86_64::_rdtsc() };
            // The pointer wins over the half-second live-values
            // repaint too; those values catch up on the next slice
            // instead of making every mouse packet a full frame.
            let fast = cursor_only && !recorder_due && canvas.restore_cursor_patch();
            let mut program = false;
            if fast {
                desktop.redraw_cursor(&canvas);
            } else if !(gui_only && !periodic && !recorder_due && canvas.restore_backdrop(777)) {
                canvas.restore_base(1);
                desktop.draw(&canvas, &facts);
            } else {
                program = true;
                desktop.draw_gui_frame(&canvas);
            }
            if !gpu::present(&canvas) {
                unsafe { canvas.present(info.frame_buffer, info.stride, info.bgr) };
            }
            let spent = unsafe { core::arch::x86_64::_rdtsc() }.wrapping_sub(t0);
            if fast { cursor_n += 1; cursor_cycles += spent; }
            else if program { gui_n += 1; gui_cycles += spent; }
            else { full_n += 1; full_cycles += spent; }
            // A screenshot is the frame just presented, never the
            // toast that reports it; that toast repaints at once.
            if desktop.take_screen_record_frame(&canvas) {
                shown_tick = u64::MAX;
                record_repaint = true; // remove REC indicator even over a static Win32 frame
            }
            if desktop.take_screenshot(&canvas) {
                shown_tick = u64::MAX;
            }
            if tick % 2 == 0 {
                serial::write(b"ticks=");
                serial::num(TICKS.load(Ordering::SeqCst));
                serial::write(b" taskA=");
                serial::num(tasks::A.load(Ordering::SeqCst));
                serial::write(b" taskB=");
                serial::num(tasks::B.load(Ordering::SeqCst));
                serial::write(b" idle=");
                serial::num(tasks::IDLE.load(Ordering::SeqCst));
                serial::write(b" switches=");
                serial::num(tasks::SWITCHES.load(Ordering::SeqCst));
                serial::write(b" mousePackets=");
                serial::num(MOUSE_PACKETS.load(Ordering::SeqCst));
                serial::write(b" usbKeyReports=");
                serial::num(usb::status().key_reports);
                serial::write(b" usbMouseReports=");
                serial::num(usb::status().mouse_reports);
                serial::write(b" exeRuns=");
                serial::num(procs::PE_RUNS.load(Ordering::SeqCst));
                serial::write(b" exePool=");
                serial::num(
                    procs::PE_POOL_USED[0].load(Ordering::SeqCst)
                        + procs::PE_POOL_USED[1].load(Ordering::SeqCst),
                );
                serial::write(b"/");
                serial::num(
                    procs::PE_POOL_GOT[0].load(Ordering::SeqCst)
                        + procs::PE_POOL_GOT[1].load(Ordering::SeqCst),
                );
                serial::write(b" fpuChecks=");
                serial::num(tasks::FPU_CHECKS.load(Ordering::SeqCst));
                serial::write(b" fpuFailures=");
                serial::num(tasks::FPU_FAILURES.load(Ordering::SeqCst));
                serial::write(b" P1=");
                serial::num(procs::COUNTERS[0].load(Ordering::SeqCst));
                serial::write(b" P1state=");
                serial::num(procs::STATES[0].load(Ordering::SeqCst));
                serial::write(b" P2=");
                serial::num(procs::COUNTERS[1].load(Ordering::SeqCst));
                serial::write(b" P2state=");
                serial::num(procs::STATES[1].load(Ordering::SeqCst));
                serial::write(b" P3state=");
                serial::num(procs::STATES[2].load(Ordering::SeqCst));
                serial::write(b" P4state=");
                serial::num(procs::STATES[3].load(Ordering::SeqCst));
                serial::write(b" P4exit=");
                serial::num(procs::EXIT_CODES[3].load(Ordering::SeqCst));
                serial::write(b" P5state=");
                serial::num(procs::STATES[4].load(Ordering::SeqCst));
                serial::write(b" P5exit=");
                serial::num(procs::EXIT_CODES[4].load(Ordering::SeqCst));
                serial::write(b" gpuPresents=");
                serial::num(gpu::status().presents);
                serial::write(b" gpuFull=");
                serial::num(gpu::status().full_presents);
                serial::write(b" gpuPartial=");
                serial::num(gpu::status().partial_presents);
                serial::write(b" gpuUnchanged=");
                serial::num(gpu::status().unchanged_presents);
                serial::write(b" gpuSent=");
                serial::num(gpu::status().transferred_bytes);
                serial::write(b" gpuLastDirty=");
                serial::num(gpu::status().last_dirty_bytes);
                serial::write(b" gpuLastBands=");
                serial::num(gpu::status().last_bands as u64);
                serial::write(b" vgaPresents=");
                serial::num(gpu::vga_status().presents);
                serial::write(b" vgaFull=");
                serial::num(gpu::vga_status().full_presents);
                serial::write(b" vgaPartial=");
                serial::num(gpu::vga_status().partial_presents);
                serial::write(b" vgaUnchanged=");
                serial::num(gpu::vga_status().unchanged_presents);
                serial::write(b" vgaCopied=");
                serial::num(gpu::vga_status().copied_bytes);
                serial::write(b" vgaLastDirty=");
                serial::num(gpu::vga_status().last_dirty_bytes);
                serial::write(b" vgaLastBands=");
                serial::num(gpu::vga_status().last_bands as u64);
                serial::write(b" syscalls=");
                serial::num(procs::SYSCALLS.load(Ordering::SeqCst));
                serial::write(b" frameFull="); serial::num(full_n);
                serial::write(b"/"); serial::num(full_cycles);
                serial::write(b" frameGui="); serial::num(gui_n);
                serial::write(b"/"); serial::num(gui_cycles);
                serial::write(b" frameCursor="); serial::num(cursor_n);
                serial::write(b"/"); serial::num(cursor_cycles);
                serial::write(b"\n");
            }
        }
        unsafe { asm!("hlt", options(nomem, nostack)) };
    }
}
