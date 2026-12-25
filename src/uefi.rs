//! The smallest slice of UEFI this OS actually uses, written by hand.
//!
//! No external crates: the firmware hands us a `SystemTable`, and every
//! struct below mirrors the UEFI 2.x specification layout exactly
//! (`#[repr(C)]`). Function pointers we do not call yet are kept as
//! opaque `*const c_void` slots so the offsets of the ones we *do* call
//! stay correct. When a later milestone needs one, give it a real type.

use core::ffi::c_void;

pub type Status = usize;
pub type Handle = *mut c_void;

pub const SUCCESS: Status = 0;
/// Returned by `ReadKeyStroke` when no key is waiting.
pub const NOT_READY: Status = 0x8000_0000_0000_0006;

#[repr(C)]
pub struct TableHeader {
    pub signature: u64,
    pub revision: u32,
    pub header_size: u32,
    pub crc32: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Guid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

/// EFI_GRAPHICS_OUTPUT_PROTOCOL_GUID
pub const GRAPHICS_OUTPUT_GUID: Guid = Guid {
    data1: 0x9042_a9de,
    data2: 0x23dc,
    data3: 0x4a38,
    data4: [0x96, 0xfb, 0x7a, 0xde, 0xd0, 0x80, 0x51, 0x6a],
};

#[repr(C)]
pub struct SystemTable {
    pub header: TableHeader,
    pub firmware_vendor: *mut u16,
    pub firmware_revision: u32,
    pub console_in_handle: Handle,
    pub con_in: *mut SimpleTextInput,
    pub console_out_handle: Handle,
    pub con_out: *mut c_void,
    pub standard_error_handle: Handle,
    pub std_err: *mut c_void,
    pub runtime_services: *mut RuntimeServices,
    pub boot_services: *mut BootServices,
    pub number_of_table_entries: usize,
    pub configuration_table: *mut c_void,
}

pub type LocateProtocol = unsafe extern "efiapi" fn(
    protocol: *const Guid,
    registration: *mut c_void,
    interface: *mut *mut c_void,
) -> Status;
pub type HandleProtocol = unsafe extern "efiapi" fn(
    handle: Handle,
    protocol: *const Guid,
    interface: *mut *mut c_void,
) -> Status;
pub type LocateHandleBuffer = unsafe extern "efiapi" fn(
    search_type: u32,
    protocol: *const Guid,
    search_key: *mut c_void,
    number_of_handles: *mut usize,
    buffer: *mut *mut Handle,
) -> Status;
/// ByProtocol, for LocateHandleBuffer.
pub const BY_PROTOCOL: u32 = 2;
pub const ALL_HANDLES: u32 = 0;
pub type ConnectController = unsafe extern "efiapi" fn(
    controller: Handle,
    driver_image: *mut Handle,
    remaining_device_path: *mut c_void,
    recursive: bool,
) -> Status;
pub type AllocatePool =
    unsafe extern "efiapi" fn(pool_type: u32, size: usize, buffer: *mut *mut c_void) -> Status;
pub type Stall = unsafe extern "efiapi" fn(microseconds: usize) -> Status;
pub type SetWatchdogTimer = unsafe extern "efiapi" fn(
    timeout: usize,
    watchdog_code: u64,
    data_size: usize,
    watchdog_data: *mut u16,
) -> Status;

/// EFI_BOOT_SERVICES, in specification order. Only the entries we call
/// are typed; the rest are placeholders that keep the layout honest.
#[repr(C)]
pub struct BootServices {
    pub header: TableHeader,
    pub raise_tpl: *const c_void,
    pub restore_tpl: *const c_void,
    pub allocate_pages: *const c_void,
    pub free_pages: *const c_void,
    pub get_memory_map: *const c_void,
    pub allocate_pool: AllocatePool,
    pub free_pool: *const c_void,
    pub create_event: *const c_void,
    pub set_timer: *const c_void,
    pub wait_for_event: *const c_void,
    pub signal_event: *const c_void,
    pub close_event: *const c_void,
    pub check_event: *const c_void,
    pub install_protocol_interface: *const c_void,
    pub reinstall_protocol_interface: *const c_void,
    pub uninstall_protocol_interface: *const c_void,
    pub handle_protocol: HandleProtocol,
    pub reserved: *const c_void,
    pub register_protocol_notify: *const c_void,
    pub locate_handle: *const c_void,
    pub locate_device_path: *const c_void,
    pub install_configuration_table: *const c_void,
    pub load_image: *const c_void,
    pub start_image: *const c_void,
    pub exit: *const c_void,
    pub unload_image: *const c_void,
    pub exit_boot_services: *const c_void,
    pub get_next_monotonic_count: *const c_void,
    pub stall: Stall,
    pub set_watchdog_timer: SetWatchdogTimer,
    pub connect_controller: ConnectController,
    pub disconnect_controller: *const c_void,
    pub open_protocol: *const c_void,
    pub close_protocol: *const c_void,
    pub open_protocol_information: *const c_void,
    pub protocols_per_handle: *const c_void,
    pub locate_handle_buffer: LocateHandleBuffer,
    pub locate_protocol: LocateProtocol,
    // Later entries exist in firmware; we never read past this point.
}

/// EfiLoaderData
pub const LOADER_DATA: u32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Time {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub pad1: u8,
    pub nanosecond: u32,
    pub time_zone: i16,
    pub daylight: u8,
    pub pad2: u8,
}

#[repr(C)]
pub struct RuntimeServices {
    pub header: TableHeader,
    pub get_time: unsafe extern "efiapi" fn(time: *mut Time, capabilities: *mut c_void) -> Status,
    // Rest unused for now.
}

// ---- Graphics Output Protocol -------------------------------------------

pub const PIXEL_RGB: u32 = 0; // RedGreenBlueReserved 8-bit per channel
pub const PIXEL_BGR: u32 = 1; // BlueGreenRedReserved 8-bit per channel

#[repr(C)]
pub struct GraphicsModeInfo {
    pub version: u32,
    pub horizontal_resolution: u32,
    pub vertical_resolution: u32,
    pub pixel_format: u32,
    pub pixel_information: [u32; 4],
    pub pixels_per_scan_line: u32,
}

#[repr(C)]
pub struct GraphicsMode {
    pub max_mode: u32,
    pub mode: u32,
    pub info: *mut GraphicsModeInfo,
    pub size_of_info: usize,
    pub frame_buffer_base: u64,
    pub frame_buffer_size: usize,
}

#[repr(C)]
pub struct GraphicsOutput {
    pub query_mode: unsafe extern "efiapi" fn(
        this: *mut GraphicsOutput,
        mode_number: u32,
        size_of_info: *mut usize,
        info: *mut *mut GraphicsModeInfo,
    ) -> Status,
    pub set_mode: unsafe extern "efiapi" fn(this: *mut GraphicsOutput, mode_number: u32) -> Status,
    pub blt: *const c_void,
    pub mode: *mut GraphicsMode,
}

// ---- Simple Text Input ---------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct InputKey {
    pub scan_code: u16,
    pub unicode_char: u16,
}

pub mod scan {
    pub const UP: u16 = 0x01;
    pub const DOWN: u16 = 0x02;
    pub const RIGHT: u16 = 0x03;
    pub const LEFT: u16 = 0x04;
    pub const HOME: u16 = 0x05;
    pub const END: u16 = 0x06;
    pub const DELETE: u16 = 0x08;
    pub const F2: u16 = 0x0C;
    pub const ESC: u16 = 0x17;
}

#[repr(C)]
pub struct SimpleTextInput {
    pub reset: unsafe extern "efiapi" fn(this: *mut SimpleTextInput, extended: bool) -> Status,
    pub read_key_stroke:
        unsafe extern "efiapi" fn(this: *mut SimpleTextInput, key: *mut InputKey) -> Status,
    pub wait_for_key: *mut c_void,
}

// ---- Pointer protocols ----------------------------------------------------
//
// A PS/2 or USB mouse shows up as Simple Pointer (relative movement);
// a tablet or trackpad is usually Absolute Pointer. Flow OS polls
// whichever the firmware offers, or both.

/// EFI_SIMPLE_POINTER_PROTOCOL_GUID
pub const SIMPLE_POINTER_GUID: Guid = Guid {
    data1: 0x3187_8c87,
    data2: 0x0b75,
    data3: 0x11d5,
    data4: [0x9a, 0x4f, 0x00, 0x90, 0x27, 0x3f, 0xc1, 0x4d],
};

/// EFI_ABSOLUTE_POINTER_PROTOCOL_GUID
pub const ABSOLUTE_POINTER_GUID: Guid = Guid {
    data1: 0x8d69_d32b,
    data2: 0xc655,
    data3: 0x4ae9,
    data4: [0x9b, 0x15, 0xf2, 0x59, 0x04, 0xa4, 0xe9, 0xc8],
};

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SimplePointerState {
    pub relative_x: i32,
    pub relative_y: i32,
    pub relative_z: i32,
    pub left_button: bool,
    pub right_button: bool,
}

#[repr(C)]
pub struct SimplePointer {
    pub reset: unsafe extern "efiapi" fn(this: *mut SimplePointer, extended: bool) -> Status,
    pub get_state: unsafe extern "efiapi" fn(
        this: *mut SimplePointer,
        state: *mut SimplePointerState,
    ) -> Status,
    pub wait_for_input: *mut c_void,
    pub mode: *mut c_void,
}

#[repr(C)]
pub struct AbsolutePointerMode {
    pub min_x: u64,
    pub min_y: u64,
    pub min_z: u64,
    pub max_x: u64,
    pub max_y: u64,
    pub max_z: u64,
    pub attributes: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct AbsolutePointerState {
    pub current_x: u64,
    pub current_y: u64,
    pub current_z: u64,
    pub active_buttons: u32,
}

/// EFI_ABSP_TouchActive -- the primary button / touch.
pub const ABSP_TOUCH_ACTIVE: u32 = 0x01;

#[repr(C)]
pub struct AbsolutePointer {
    pub reset: unsafe extern "efiapi" fn(this: *mut AbsolutePointer, extended: bool) -> Status,
    pub get_state: unsafe extern "efiapi" fn(
        this: *mut AbsolutePointer,
        state: *mut AbsolutePointerState,
    ) -> Status,
    pub wait_for_input: *mut c_void,
    pub mode: *mut AbsolutePointerMode,
}

// ---- Loaded Image + Simple File System ----------------------------------
//
// How Flow OS finds real files: the Loaded Image protocol on our own
// image handle names the device we booted from, and that device offers
// Simple File System -- the firmware's FAT driver. That means EFI/FAT
// volumes only; NTFS and friends need drivers of our own, later.

/// EFI_LOADED_IMAGE_PROTOCOL_GUID
pub const LOADED_IMAGE_GUID: Guid = Guid {
    data1: 0x5b1b_31a1,
    data2: 0x9562,
    data3: 0x11d2,
    data4: [0x8e, 0x3f, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b],
};

/// EFI_SIMPLE_FILE_SYSTEM_PROTOCOL_GUID
pub const SIMPLE_FILE_SYSTEM_GUID: Guid = Guid {
    data1: 0x964e_5b22,
    data2: 0x6459,
    data3: 0x11d2,
    data4: [0x8e, 0x39, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b],
};

#[repr(C)]
pub struct LoadedImage {
    pub revision: u32,
    pub parent_handle: Handle,
    pub system_table: *mut SystemTable,
    pub device_handle: Handle,
    // FilePath, load options and image bounds follow; unused for now.
}

#[repr(C)]
pub struct SimpleFileSystem {
    pub revision: u64,
    pub open_volume: unsafe extern "efiapi" fn(
        this: *mut SimpleFileSystem,
        root: *mut *mut FileProtocol,
    ) -> Status,
}

pub const FILE_MODE_READ: u64 = 0x1;
pub const FILE_MODE_WRITE: u64 = 0x2;
pub const FILE_MODE_CREATE: u64 = 0x8000_0000_0000_0000;

/// EFI_FILE_INFO_ID, for GetInfo/SetInfo (used to truncate a file we
/// have just rewritten, so old bytes never survive a shorter save).
pub const FILE_INFO_GUID: Guid = Guid {
    data1: 0x0957_6e92,
    data2: 0x6d3f,
    data3: 0x11d2,
    data4: [0x8e, 0x39, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b],
};
/// EFI_FILE_DIRECTORY
pub const FILE_DIRECTORY: u64 = 0x10;

/// EFI_FILE_PROTOCOL, in specification order. The write side is typed
/// now, but only src/fs.rs may call it, and only behind its path guard.
#[repr(C)]
pub struct FileProtocol {
    pub revision: u64,
    pub open: unsafe extern "efiapi" fn(
        this: *mut FileProtocol,
        new_handle: *mut *mut FileProtocol,
        file_name: *const u16,
        open_mode: u64,
        attributes: u64,
    ) -> Status,
    pub close: unsafe extern "efiapi" fn(this: *mut FileProtocol) -> Status,
    /// Delete closes the handle whether it succeeds or not (spec).
    pub delete: unsafe extern "efiapi" fn(this: *mut FileProtocol) -> Status,
    pub read: unsafe extern "efiapi" fn(
        this: *mut FileProtocol,
        buffer_size: *mut usize,
        buffer: *mut c_void,
    ) -> Status,
    pub write: unsafe extern "efiapi" fn(
        this: *mut FileProtocol,
        buffer_size: *mut usize,
        buffer: *mut c_void,
    ) -> Status,
    pub get_position: *const c_void,
    pub set_position: unsafe extern "efiapi" fn(this: *mut FileProtocol, position: u64) -> Status,
    pub get_info: unsafe extern "efiapi" fn(
        this: *mut FileProtocol,
        information_type: *const Guid,
        buffer_size: *mut usize,
        buffer: *mut c_void,
    ) -> Status,
    pub set_info: unsafe extern "efiapi" fn(
        this: *mut FileProtocol,
        information_type: *const Guid,
        buffer_size: usize,
        buffer: *mut c_void,
    ) -> Status,
    pub flush: unsafe extern "efiapi" fn(this: *mut FileProtocol) -> Status,
    // OpenEx and friends follow in newer revisions; unused.
}

/// EFI_FILE_INFO as returned by reading a directory: one entry per Read,
/// with the UTF-16 name inline. Our buffer carries names up to 255
/// code units, which is the FAT long-name limit anyway.
#[repr(C)]
pub struct FileInfo {
    pub size: u64,
    pub file_size: u64,
    pub physical_size: u64,
    pub create_time: Time,
    pub last_access_time: Time,
    pub modification_time: Time,
    pub attribute: u64,
    pub file_name: [u16; 256],
}
