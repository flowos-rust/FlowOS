// The kernel side of Flow's small, original Win32 subset.
//
// This is deliberately a bounded console/file/memory/threads/Unicode/one-window-with-controls
// layer per program (two programs at once, each with its own
// state below) plus a CRT foundation (PEB/TEB in main.rs; module handles,
// GetProcAddress, TlsAlloc slots, identity and clocks here), not a
// claim of general Windows compatibility.  Every pointer
// is checked against the calling ring-3 process's own regions before
// it is touched, files live only on the guarded FLOWDATA disk and
// stream in 64 KiB chunks up to 32 MiB a handle (no whole-file
// snapshot), process memory is two read/write NX arenas sized from
// the slot's pool (32 MiB each at most), and an EXE may hold eight
// extra threads in its own
// address space.  The README lists the exact functions and limits.
//
// Threads and shared state, stated once: a system call runs through
// an interrupt gate on one CPU, so every call below is serialised
// against the process's other threads and the desktop's locked GUI
// access -- handles, arenas and the window cannot tear.  File and
// thread handles and the heap are the process's, as on Windows; the
// last error is each thread's own (swapped in and out in `call`).
// The one window and its one message queue are the process's too:
// there is no per-thread queue, so a program that pumps messages
// from two threads shares one queue and should not.

use super::*;

const STD_HANDLE: u64 = pe::STD_HANDLE;
const HEAP_HANDLE: u64 = 0xf1ea;
const INVALID: u64 = u64::MAX;
const CURRENT_PROCESS_HANDLE: u64 = u64::MAX;
const MAX_FILE: usize = storage::MAX_STREAM_FILE; // 32 MiB, streamed
const FILE_CHUNK: usize = 64 * 1024;
const HANDLES: usize = 4;
const _: () = assert!(HANDLES * PE_SLOTS == storage::FLOW_OPEN_SLOTS);
const ERROR_SHARING_VIOLATION: u32 = 32;
// Derive every allocator bitmap from the loader's actual arena cap;
// an increase in its pool budget must not outgrow the backing map.
const VIRTUAL_BITMAP_WORDS: usize = (pe::VIRTUAL_PAGES as usize).div_ceil(64);
const HEAP_BITMAP_WORDS: usize = (pe::HEAP_PAGES as usize * (PAGE as usize / 256)).div_ceil(64);

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_WRITE_PROTECT: u32 = 19;
const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
const ERROR_GEN_FAILURE: u32 = 31;
const ERROR_NEGATIVE_SEEK: u32 = 131;
const ERROR_NOT_SUPPORTED: u32 = 50;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_FILE_EXISTS: u32 = 80;
const ERROR_INVALID_NAME: u32 = 123;
const ERROR_FILE_TOO_LARGE: u32 = 223;
const ERROR_INVALID_ADDRESS: u32 = 487;
const ERROR_NOACCESS: u32 = 998;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_INVALID_FLAGS: u32 = 1004;
const ERROR_NO_UNICODE_TRANSLATION: u32 = 1113;
const ERROR_MOD_NOT_FOUND: u32 = 126;
const ERROR_PROC_NOT_FOUND: u32 = 127;
const ERROR_ENVVAR_NOT_FOUND: u32 = 203;
const ERROR_NO_MORE_FILES: u32 = 18;
const ERROR_ALREADY_EXISTS: u32 = 183;
/// Internal would-block value for the compatibility trampolines only
/// ("FLOW").  It is never a Win32 return: the stub yields in ring 3
/// and asks again, so a modal box, a wait or a sleep can never block
/// the kernel, the desktop or a sibling thread with interrupts off.
const RING3_WAIT: u64 = 0x464c_4f57;

#[derive(Clone, Copy)]
struct File {
    used: bool,
    generation: u32,
    readable: bool,
    writable: bool,
    write_attributes: bool,
    append: bool,
    overlapped: bool,
    io_signalled: bool,
    io_skip_file_event: bool,
    position: usize,
    size: usize,
    /// 0 = C: (FLOWDATA), 1 = D: (read-only NTFS).  win_files.rs.
    drive: u8,
    path: [u8; 192],
    path_len: usize,
}

const NO_FILE: File = File {
    used: false,
    generation: 0,
    readable: false,
    writable: false,
    write_attributes: false,
    append: false,
    overlapped: false,
    io_signalled: false,
    io_skip_file_event: false,
    position: 0,
    size: 0,
    drive: 0,
    path: [0; 192],
    path_len: 0,
};

#[derive(Clone, Copy)]
struct Allocation {
    used: bool,
    at: usize, // pages for VirtualAlloc, 256-byte units for the heap
    units: usize,
    requested_bytes: usize, // logical allocation size, not arena padding
}

const NO_ALLOCATION: Allocation = Allocation {
    used: false,
    at: 0,
    units: 0,
    requested_bytes: 0,
};

/// One bounded extra thread.  The object lives until the thread has
/// exited *and* its handle has been closed, as on Windows, so a
/// finished thread still answers WaitForSingleObject and
/// GetExitCodeThread -- and still counts against the eight slots
/// until the program closes it.
#[derive(Clone, Copy)]
struct Thread {
    used: bool,
    running: bool,
    handle_open: bool,
    generation: u32,
    id: u32,
    exit_code: u32,
    start: u64,
    parameter: u64,
}

const NO_THREAD: Thread = Thread {
    used: false,
    running: false,
    handle_open: false,
    generation: 0,
    id: 0,
    exit_code: 0,
    start: 0,
    parameter: 0,
};

/// One caller's blocking call in progress.  The trampoline yields in
/// ring 3 and repeats the very same system call, so the deadline has
/// to live here, keyed by what is being waited for; a finished or
/// failed call clears it, and the next call starts fresh.
#[derive(Clone, Copy)]
struct WaitState {
    active: bool,
    kind: u8, // 2 Sleep, 3 wait on handles, 4 WaitOnAddress
    handle: u64,
    handles: [u64; 16],
    handle_count: usize,
    wait_all: bool,
    timeout: u32,
    deadline: u64, // PIT ticks
    infinite: bool,
    address_signaled: bool,
    address_wait_order: u64,
}

const NO_WAIT: WaitState = WaitState {
    active: false,
    kind: 0,
    handle: 0,
    handles: [0; 16],
    handle_count: 0,
    wait_all: false,
    timeout: 0,
    deadline: 0,
    infinite: false,
    address_signaled: false,
    address_wait_order: 0,
};


/// One FindFirstFile search, streaming (win_files.rs): the
/// folder and pattern are held, entries are rescanned in pages,
/// so a folder of any size enumerates whole.  `next` is the raw
/// index just past the last entry handed out.
#[derive(Clone, Copy)]
struct Find {
    used: bool,
    generation: u32,
    drive: u8,
    dir: [u8; 192],
    dir_len: usize,
    pattern: [u8; 128],
    pattern_len: usize,
    next: usize,
    basic: bool,
    directories: bool,
    large_fetch: bool,
}

const NO_FIND: Find = Find {
    used: false,
    generation: 0,
    drive: 0,
    dir: [0; 192],
    dir_len: 0,
    pattern: [0; 128],
    pattern_len: 0,
    next: 0,
    basic: false,
    directories: false,
    large_fetch: false,
};

/// One exception dispatch in progress on one thread (win_loader.rs).
#[derive(Clone, Copy)]
struct Dispatch {
    active: bool,
    mode: u8, // 0 exception, 1 RtlUnwindEx
    stage: u8, // 0 vectored, 1 frame, 2 vectored-continue, 3 filter
    handler_index: usize,
    code: u32,
    flags: u32,
    walk_rip: u64,
    walk_rsp: u64,
    establisher: u64,
    pending_jump: u64,
    pending_establisher: u64,
    pending_kind: u8, // 1 filter, 2 finally
    target_frame: u64,
    target_ip: u64,
    return_value: u64,
    handled_resume: bool,
}
const NO_DISPATCH: Dispatch = Dispatch {
    active: false, mode: 0, stage: 0, handler_index: 0, code: 0,
    flags: 0, walk_rip: 0, walk_rsp: 0, establisher: 0,
    pending_jump: 0, pending_establisher: 0, pending_kind: 0,
    target_frame: 0, target_ip: 0, return_value: 0,
    handled_resume: false,
};

#[derive(Clone, Copy)]
struct ThemeSlot {
    token: u64,
    dpi: u32,
}
const NO_THEME: ThemeSlot = ThemeSlot { token: 0, dpi: 0 };

struct State {
    /// The calling thread's last error while a call runs; `call`
    /// swaps it with that thread's own slot in `last_errors`, so the
    /// body of every function can stay as simple as it was when an
    /// EXE had one thread.
    last_error: u32,
    next_generation: u32,
    themes: [ThemeSlot; 8],
    theme_generation: u64,
    files: [File; HANDLES],
    volume_handles: [u64; 4],
    overlapped_reads: [OverlappedRead; IO_SLOTS],
    next_io_order: u64,
    /// This program's arena size in pages (main.rs arena_pages),
    /// bounded by both bitmap capacities.
    arena_pages: usize,
    virtual_bitmap: [u64; VIRTUAL_BITMAP_WORDS],
    virtual_allocations: [Allocation; 128],
    heap_bitmap: [u64; HEAP_BITMAP_WORDS],
    heap_allocations: [Allocation; 256],
    local_allocations: [Allocation; 64],
    gui: Gui,
    main_running: bool,
    next_thread_id: u32,
    threads: [Thread; PE_THREADS],
    children: [Child; CHILD_RECORDS],
    spawns: [Spawn; PE_THREADS + 1],
    /// Index 0 is the main thread, 1.. the extra-thread slots.
    last_errors: [u32; PE_THREADS + 1],
    waits: [WaitState; PE_THREADS + 1],
    pipe_waits: [PipeNameWait; PE_THREADS + 1],
    pipe_requests: [Option<PipeRequest>; PE_THREADS + 1],
    apcs: [ApcQueue; PE_THREADS + 1],
    next_address_wait_order: u64,
    /// The loaded images, for module handles and GetProcAddress:
    /// FLOWDATA paths as loaded, every DLL the loader mapped (in
    /// initialization order, pinned), and the named exports it
    /// checked whole.
    exe_path: [u8; 64],
    exe_path_len: usize,
    dlls: [pe::DllInfo; pe::MAX_DLLS],
    dll_count: usize,
    /// The loader lock for a runtime LoadLibrary: while a new
    /// DLL's DllMain is still to run in ring 3, `pending_owner`
    /// is the calling thread's index + 1.  Another thread's
    /// LoadLibrary yields and retries; the owner re-entering from
    /// inside DllMain is refused, and the stub frees the lock
    /// with the internal -1 argument when DllMain returns.
    pending_owner: usize,
    exports: [pe::Export; pe::MAX_EXPORTS],
    export_count: usize,
    /// Which of the 64 TlsAlloc slots are claimed.  The values live
    /// in each thread's own TEB TlsSlots, where a program reading
    /// gs: directly sees the same thing TlsGetValue returns.
    tls_bitmap: u64,
    /// The process's current folder on FLOWDATA, empty for the
    /// root.  Relative paths in every file call join it, exactly
    /// as a Windows program expects after SetCurrentDirectoryA.
    cwd: [u8; PATH_MAX],
    cwd_len: usize,
    finds: [Find; 2],
    globals: [Global; 16],
    clipboard_open: bool,
    reg_names: [[u8; 32]; 8],
    reg_lens: [usize; 8],
    reg_count: usize,
    /// CoInitializeEx count for this process's apartment.
    com_count: u32,
    // Loader / TLS / delay / SEH (win_loader.rs).
    exe_image_size: u64,
    exe_entry: u64,
    exe_tls_index: u32,
    exe_tls_template: [u8; pe::EXE_TLS_TEMPLATE_MAX as usize],
    exe_tls_callbacks: u64,
    exe_exception_rva: u64,
    exe_exception_size: u64,
    dll_deps: [[u64; 8]; pe::MAX_DLLS],
    dll_dep_counts: [usize; pe::MAX_DLLS],
    delay_entries: [pe::DelayEntry; pe::MAX_DELAY_ENTRIES],
    delay_count: usize,
    tls_templates: [[u8; pe::TLS_TEMPLATE_MAX as usize]; pe::MAX_TLS_IMAGES],
    tls_template_lens: [usize; pe::MAX_TLS_IMAGES],
    next_tls_index: u32,
    pending_root: u64,
    vectored_exception: [u64; 16],
    vectored_exception_count: usize,
    vectored_continue: [u64; 16],
    vectored_continue_count: usize,
    unhandled_filter: u64,
    fls_bitmap: u64,
    fls_callbacks: [u64; 64],
    dispatch: [Dispatch; PE_THREADS + 1],
    process_detach_started: bool,
    sync_handles: [SyncHandle; SYNC_HANDLES],
    criticals: [CriticalSection; CRITICAL_SECTIONS],
    /// The registered IDropTarget object, or 0 (win_drag.rs).
    drop_target: u64,
    drag_enum_at: usize,
    /// Change-notification watches and shell icons (win_files.rs).
    watches: [ChangeWatch; 4],
    icons: [IconSlot; 8],
}

const EMPTY: State = State {
    last_error: 0,
    next_generation: 1,
    themes: [NO_THEME; 8],
    theme_generation: 1,
    files: [NO_FILE; HANDLES],
    volume_handles: [0; 4],
    overlapped_reads: [NO_OVERLAPPED_READ; IO_SLOTS],
    next_io_order: 0,
    arena_pages: 0,
    virtual_bitmap: [0; VIRTUAL_BITMAP_WORDS],
    virtual_allocations: [NO_ALLOCATION; 128],
    heap_bitmap: [0; HEAP_BITMAP_WORDS],
    heap_allocations: [NO_ALLOCATION; 256],
    local_allocations: [NO_ALLOCATION; 64],
    gui: NO_GUI,
    main_running: false,
    next_thread_id: 104,
    threads: [NO_THREAD; PE_THREADS],
    children: [NO_CHILD; CHILD_RECORDS],
    spawns: [NO_SPAWN; PE_THREADS + 1],
    last_errors: [0; PE_THREADS + 1],
    waits: [NO_WAIT; PE_THREADS + 1],
    pipe_waits: [NO_PIPE_NAME_WAIT; PE_THREADS + 1],
    pipe_requests: [None; PE_THREADS + 1],
    apcs: [NO_APCS; PE_THREADS + 1],
    next_address_wait_order: 0,
    exe_path: [0; 64],
    exe_path_len: 0,
    dlls: [pe::NO_DLL; pe::MAX_DLLS],
    dll_count: 0,
    pending_owner: 0,
    exports: [pe::NO_EXPORT; pe::MAX_EXPORTS],
    export_count: 0,
    tls_bitmap: 0,
    cwd: [0; PATH_MAX],
    cwd_len: 0,
    finds: [NO_FIND; 2],
    globals: [NO_GLOBAL; 16],
    clipboard_open: false,
    reg_names: [[0; 32]; 8], reg_lens: [0; 8], reg_count: 0, com_count: 0,
    exe_image_size: 0, exe_entry: 0, exe_tls_index: pe::NO_TLS_INDEX,
    exe_tls_template: [0; pe::EXE_TLS_TEMPLATE_MAX as usize],
    exe_tls_callbacks: 0, exe_exception_rva: 0, exe_exception_size: 0,
    dll_deps: [[0; 8]; pe::MAX_DLLS], dll_dep_counts: [0; pe::MAX_DLLS],
    delay_entries: [pe::NO_DELAY; pe::MAX_DELAY_ENTRIES], delay_count: 0,
    tls_templates: [[0; pe::TLS_TEMPLATE_MAX as usize]; pe::MAX_TLS_IMAGES],
    tls_template_lens: [0; pe::MAX_TLS_IMAGES], next_tls_index: 0,
    pending_root: 0,
    vectored_exception: [0; 16], vectored_exception_count: 0,
    vectored_continue: [0; 16], vectored_continue_count: 0,
    unhandled_filter: 0, fls_bitmap: 0, fls_callbacks: [0; 64],
    dispatch: [NO_DISPATCH; PE_THREADS + 1],
    process_detach_started: false,
    sync_handles: [NO_SYNC_HANDLE; SYNC_HANDLES],
    criticals: [NO_CRITICAL; CRITICAL_SECTIONS],
    drop_target: 0,
    drag_enum_at: 0,
    watches: [NO_WATCH; 4],
    icons: [NO_ICON; 8],
};

// Two PE processes at once, each with its own handles and
// arenas.  Static on purpose: a system call runs on a 16 KiB
// kernel stack.  Reset on every load, exit and fault in that
// slot, so handles never cross programs -- and resetting one
// program never touches the other's state.  `ACTIVE_PE` names
// the slot the call in progress belongs to: a syscall sets it
// from its caller, the desktop sets it from the window it is
// touching, and every entry point below takes the slot
// explicitly so a forgotten one cannot compile.  Calls are
// serialised by the interrupt gate and the desktop's lock, so
// the active slot cannot change under a call in progress.
static mut STATES: [State; PE_SLOTS] = [EMPTY, EMPTY];
static mut ACTIVE_PE: usize = 0;
static mut SCRATCH: [u8; FILE_CHUNK] = [0; FILE_CHUNK];

fn set_active(slot: usize) {
    unsafe { *ptr::addr_of_mut!(ACTIVE_PE) = slot.min(PE_SLOTS - 1) };
}
fn active_slot() -> usize {
    unsafe { *ptr::addr_of!(ACTIVE_PE) }
}
fn active_process() -> usize { pe_process(active_slot()) }
fn main_thread_id() -> u32 { pe_main_thread_id(active_slot()) }

pub fn reset(slot: usize) {
    set_active(slot);
    for i in 0..HANDLES { storage::release_flow_open(slot * HANDLES + i); }
    // COM objects die with the process too.  The GPU contexts and
    // resources under them were already closed by finish_pe,
    // before this reset, whatever ended the program.  The other
    // program's DirectX device, if it holds one, stays.
    dx_reset(active_process());
    for r in &mut state().overlapped_reads {
        release_io_event(r.event.take(), false);
        *r = NO_OVERLAPPED_READ;
    }
    state().next_io_order = 0;
    release_file_locks(pe_process(slot), None);
    reset_named_pipes(pe_process(slot));
    sync_reset_process(slot);
    drag_reset_process(slot);
    // In place, never by copying EMPTY: the control text alone
    // would make every launch pay for bytes no live handle or
    // control can reach.
    let s = state();
    s.last_error = 0;
    s.next_generation = 1;
    s.themes = [NO_THEME; 8];
    for f in &mut s.files { f.used = false; f.size = 0; f.position = 0; f.path_len = 0; }
    s.volume_handles = [0; 4];
    s.arena_pages = 0;
    s.virtual_bitmap = [0; VIRTUAL_BITMAP_WORDS];
    s.virtual_allocations = [NO_ALLOCATION; 128];
    s.heap_bitmap = [0; HEAP_BITMAP_WORDS];
    s.heap_allocations = [NO_ALLOCATION; 256];
    s.local_allocations = [NO_ALLOCATION; 64];
    for i in 0..MAX_BITMAPS { release_gdi_surface(i); }
    let cursor = s.gui.cursor; s.gui = NO_GUI; s.gui.cursor = cursor;
    image_lists_clear(); // pictures never cross programs either
    edit_histories_clear(); // typed text never outlives its program
    s.main_running = false;
    s.next_thread_id = main_thread_id() + 4;
    s.threads = [NO_THREAD; PE_THREADS];
    s.children = [NO_CHILD; CHILD_RECORDS];
    s.spawns = [NO_SPAWN; PE_THREADS + 1];
    s.last_errors = [0; PE_THREADS + 1];
    s.waits = [NO_WAIT; PE_THREADS + 1];
    s.pipe_waits = [NO_PIPE_NAME_WAIT; PE_THREADS + 1];
    s.pipe_requests = [None; PE_THREADS + 1];
    s.apcs = [NO_APCS; PE_THREADS + 1];
    s.next_address_wait_order = 0;
    s.exe_path_len = 0;
    s.dlls = [pe::NO_DLL; pe::MAX_DLLS];
    s.dll_count = 0;
    s.pending_owner = 0;
    s.export_count = 0;
    s.tls_bitmap = 0;
    s.cwd_len = 0;
    for f in &mut s.finds { f.used = false; f.next = 0; }
    for w in &mut s.watches { w.used = false; }
    for i in &mut s.icons { i.used = false; }
    s.globals = [NO_GLOBAL; 16];
    s.clipboard_open = false; // the clipboard itself is the system's and stays
    s.reg_count = 0; s.reg_lens = [0; 8]; s.com_count = 0;
    s.exe_image_size = 0; s.exe_entry = 0;
    s.exe_tls_index = pe::NO_TLS_INDEX; s.exe_tls_callbacks = 0;
    s.exe_exception_rva = 0; s.exe_exception_size = 0;
    s.dll_dep_counts = [0; pe::MAX_DLLS];
    s.delay_count = 0;
    s.tls_template_lens = [0; pe::MAX_TLS_IMAGES];
    s.next_tls_index = 0; s.pending_root = 0;
    s.vectored_exception_count = 0; s.vectored_continue_count = 0;
    s.unhandled_filter = 0; s.fls_bitmap = 0; s.fls_callbacks = [0; 64];
    s.dispatch = [NO_DISPATCH; PE_THREADS + 1];
    s.process_detach_started = false;
}

/// A fresh EXE's main thread is about to be installed, with the
/// loader's checked facts about its images.
pub fn begin_process(slot: usize, path: &[u8], loaded: &pe::Loaded, arena_pages: u64) {
    set_active(slot);
    let state = state();
    state.arena_pages = arena_pages as usize;
    state.main_running = true;
    state.exe_path[..path.len()].copy_from_slice(path);
    state.exe_path_len = path.len();
    state.dlls = loaded.dlls;
    state.dll_count = loaded.dll_count;
    state.exports = loaded.exports;
    state.export_count = loaded.export_count;
    state.exe_image_size = loaded.image_size;
    state.exe_entry = loaded.exe_entry;
    state.exe_tls_index = loaded.exe_tls_index;
    state.exe_tls_template = loaded.exe_tls_template;
    state.exe_tls_callbacks = loaded.exe_tls_callbacks;
    state.exe_exception_rva = loaded.exe_exception_rva;
    state.exe_exception_size = loaded.exe_exception_size;
    state.dll_deps = loaded.dll_deps;
    state.dll_dep_counts = loaded.dll_dep_counts;
    state.delay_entries = loaded.delay_entries;
    state.delay_count = loaded.delay_count;
    state.tls_templates = loaded.tls_templates;
    state.tls_template_lens = loaded.tls_template_lens;
    state.next_tls_index = loaded
        .tls_template_lens
        .iter()
        .rposition(|&len| len > 0)
        .map_or(0, |i| i as u32 + 1);
    // TLS indices with an empty template still count: the loader
    // assigned them in order, so the next index is one past the
    // highest assigned among EXE and DLLs.
    for dll in &loaded.dlls[..loaded.dll_count] {
        if dll.tls_index != pe::NO_TLS_INDEX {
            state.next_tls_index = state.next_tls_index.max(dll.tls_index + 1);
        }
    }
    if loaded.exe_tls_index != pe::NO_TLS_INDEX {
        state.next_tls_index = state.next_tls_index.max(loaded.exe_tls_index + 1);
    }
}

/// Which thread is calling, as an index into the per-thread arrays:
/// 0 for the main thread, 1.. for an extra-thread slot.
fn caller() -> usize {
    tasks::current_thread().map_or(0, |slot| slot + 1)
}

fn state() -> &'static mut State {
    unsafe { &mut (*ptr::addr_of_mut!(STATES))[active_slot()] }
}

fn fail<T>(state: &mut State, error: u32, value: T) -> T {
    state.last_error = error;
    value
}

fn put_dword(process: usize, at: u64, value: u32) -> bool {
    at == 0 || copy_to_user(process, at, &value.to_le_bytes())
}

/// Check an output DWORD before a call has side effects, so a bad
/// pointer cannot leave the disk or console changed and still fail.
fn dword_ok(process: usize, at: u64) -> bool {
    at == 0
        || at.checked_add(4).is_some_and(|end| {
            regions(process)
                .iter()
                .any(|(lo, hi, writable)| *writable && at >= *lo && end <= *hi)
        })
}

fn normalize(input: &[u8], cwd: &[u8], out: &mut [u8]) -> Result<usize, u32> {
    normalize_inner(input, cwd, out, false)
}

/// One Windows path to a FLOWDATA path.  `C:\x` and `\x` are from
/// the root, a plain relative name joins the process's current
/// folder, and `allow_root` lets `C:\` itself through (the current
/// folder and GetFileAttributesA may name it; a file may not).
/// `.` and `..` stay refused, as they always were here: a program
/// gets ERROR_INVALID_NAME, never a guessed folder.
fn normalize_inner(
    input: &[u8],
    cwd: &[u8],
    out: &mut [u8],
    allow_root: bool,
) -> Result<usize, u32> {
    let mut path = input;
    let mut absolute = false;
    if path.len() >= 2 && path[1] == b':' {
        if !path[0].eq_ignore_ascii_case(&b'C') {
            return Err(ERROR_PATH_NOT_FOUND);
        }
        path = &path[2..];
        absolute = matches!(path.first(), Some(b'/' | b'\\'));
    } else if matches!(path.first(), Some(b'/' | b'\\')) {
        absolute = true;
    }
    while matches!(path.first(), Some(b'/' | b'\\')) {
        path = &path[1..];
    }
    if path.is_empty() {
        if !allow_root {
            return Err(ERROR_INVALID_NAME);
        }
        let base = if absolute { &[][..] } else { cwd };
        out[..base.len()].copy_from_slice(base);
        return Ok(base.len());
    }
    for component in path.split(|&b| b == b'/' || b == b'\\') {
        if component.is_empty()
            || component == b"."
            || component == b".."
            || component
                .iter()
                .any(|&b| b < 0x20 || b == 0x7f || b"<>:\\\"|?*".contains(&b))
        {
            return Err(ERROR_INVALID_NAME);
        }
    }
    let base = if absolute { &[][..] } else { cwd };
    let total = base.len() + usize::from(!base.is_empty()) + path.len();
    if total >= out.len() {
        return Err(ERROR_INVALID_NAME);
    }
    out[..base.len()].copy_from_slice(base);
    let mut at = base.len();
    if at > 0 {
        out[at] = b'/';
        at += 1;
    }
    for &b in path {
        out[at] = if b == b'\\' { b'/' } else { b };
        at += 1;
    }
    Ok(at)
}

fn storage_error(why: &str) -> u32 {
    match why {
        storage::FLOW_SHARING_VIOLATION => ERROR_SHARING_VIOLATION,
        "that name is longer than 128 bytes; nothing written"
        | "that name is not well-formed UTF-8; nothing written"
        | "that is a DOS device name, not a file name"
        | "no free short alias for that long name; nothing written"
        | "that name has characters FAT forbids"
        | "'.' and '..' are not allowed"
        | "the root folder is not a file"
        | "path is too deep" => ERROR_INVALID_NAME,
        "this disk is read-only (not FLOWDATA)" => ERROR_WRITE_PROTECT,
        "file is larger than 32 MiB" | "source is larger than 32 MiB" => {
            ERROR_FILE_TOO_LARGE
        }
        "that name already exists" | "that name already exists; nothing replaced" => {
            ERROR_ALREADY_EXISTS
        }
        "a folder in that path does not exist" | "a folder in that path is a file" => ERROR_PATH_NOT_FOUND,
        "unsupported file attributes" | "unsupported existing file attributes" => ERROR_NOT_SUPPORTED,
        "that file does not exist" | "that source does not exist" | "source not found" => {
            ERROR_FILE_NOT_FOUND
        }
        _ => ERROR_ACCESS_DENIED,
    }
}

fn standard_handle_address(selector: u32) -> Option<u64> {
    let offset = match selector as i32 {
        -10 => pe::PARAMS_STD_INPUT,
        -11 => pe::PARAMS_STD_OUTPUT,
        -12 => pe::PARAMS_STD_ERROR,
        _ => return None,
    };
    // Use the loader's own process-local storage, not a kernel copy
    // that can diverge from what the caller reads in its PEB. Do not
    // follow a guest-writable pointer for a kernel-initiated write.
    Some(pe::PEB_ADDR + pe::PEB_PARAMS_OFFSET + offset)
}

fn get_std_handle(process: usize, state: &mut State, selector: u32) -> u64 {
    let Some(at) = standard_handle_address(selector) else {
        return fail(state, ERROR_INVALID_PARAMETER, INVALID);
    };
    let mut raw = [0u8; 8];
    if !copy_from_user(process, at, &mut raw) {
        return fail(state, ERROR_NOACCESS, INVALID);
    }
    u64::from_le_bytes(raw)
}

fn set_std_handle(process: usize, state: &mut State, selector: u32, handle: u64) -> u64 {
    let Some(at) = standard_handle_address(selector) else {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    };
    // A standard handle slot does not own or validate the value. The
    // actual I/O call still checks access, liveness and handle type.
    if !copy_to_user(process, at, &handle.to_le_bytes()) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    1
}

fn handle_value(slot: usize, generation: u32) -> u64 {
    0x1000 + ((generation as u64 & 0xffff) << 8) + (slot as u64 + 1) * 4
}

fn find_file(state: &State, handle: u64) -> Option<usize> {
    state
        .files
        .iter()
        .enumerate()
        .position(|(i, f)| f.used && handle_value(i, f.generation) == handle)
}

fn create_file(process: usize, state: &mut State, a: &[u64; 12], wide: bool) -> u64 {
    // Proof and normalization are separate: local named pipes are
    // not FLOWDATA files and must never reach the FAT path resolver.
    let mut raw = [0u8; PATH_INPUT_MAX];
    let n = match if wide {
        wide_path_utf8(process, a[0], &mut raw)
    } else {
        user_path(process, a[0], &mut raw).ok_or(ERROR_NOACCESS)
    } {
        Ok(n) => n,
        Err(e) => return fail(state, e, INVALID),
    };
    if raw[..n].eq_ignore_ascii_case(br"\\.\C:") {
        return open_query_volume(state, a);
    }
    if local_pipe_path(&raw[..n]) {
        return open_named_pipe(process, state, a, &raw[..n]);
    }
    let mut path = [0u8; PATH_MAX];
    let (drive, path_len) = match normalize_drive(&raw[..n], &state.cwd[..state.cwd_len], &mut path, false) {
        Ok(v) => v,
        Err(e) => return fail(state, e, INVALID),
    };
    open_regular_file(process, state, a, drive, path, path_len)
}

// The Win32 and native entry points use the same open transaction,
// including on-disk identity, access/sharing checks and handle lifetime.
fn open_regular_file(
    process: usize, state: &mut State, a: &[u64; 12],
    drive: u8, path: [u8; PATH_MAX], path_len: usize,
) -> u64 {
    let access = a[1] as u32;
    let readable = access & 0x8000_0001 != 0;
    let append = access & 4 != 0;
    let writable = access & 0x4000_0002 != 0 || append;
    let write_attributes = access & (0x4000_0000 | FILE_WRITE_ATTRIBUTES) != 0;
    let disposition = a[4] as u32;
    let overlapped = a[5] as u32 & FILE_FLAG_OVERLAPPED != 0;
    if (!readable && !writable && !write_attributes) || !(1..=5).contains(&disposition) || a[6] != 0 {
        return fail(state, ERROR_INVALID_PARAMETER, INVALID);
    }
    // Security attributes, directories/reparse points, POSIX names,
    // delete-on-close and no-buffering are outside this subset.
    // Only read-only OPEN_EXISTING on FLOWDATA supports overlapped reads.
    const UNSUPPORTED: u32 = 0x0000_0010
        | 0x0020_0000
        | 0x0100_0000
        | 0x0200_0000
        | 0x0400_0000
        | 0x2000_0000;
    if a[3] != 0 || a[5] as u32 & UNSUPPORTED != 0
        || (overlapped && (drive == DRIVE_D || !readable || writable || disposition != 3))
    {
        return fail(state, ERROR_NOT_SUPPORTED, INVALID);
    }
    let share_flags = a[2] as u32;
    if share_flags & !u32::from(storage::FLOW_SHARE_ALL) != 0 {
        return fail(state, ERROR_INVALID_PARAMETER, INVALID);
    }
    // Open handles are path-backed. DELETE access and moves of open
    // entries cannot be honored, even when FILE_SHARE_DELETE is set.
    if access & 0x0001_0000 != 0 { return fail(state, ERROR_NOT_SUPPORTED, INVALID); }
    let tracked = drive == DRIVE_C && storage::flowdata_mounted();
    let path_bytes = &path[..path_len];
    if tracked && path_bytes.split(|&b| b == b'/').count() > 8 {
        return fail(state, ERROR_NOT_SUPPORTED, INVALID);
    }
    let requested = (if readable { storage::FLOW_SHARE_READ } else { 0 })
        | (if writable { storage::FLOW_SHARE_WRITE } else { 0 });
    let shared = share_flags as u8;
    let existing = drive_path_info(drive, path_bytes);
    if let Some((directory, _)) = existing {
        if directory {
            return fail(state, ERROR_ACCESS_DENIED, INVALID);
        }
        if disposition == 1 {
            return fail(state, ERROR_FILE_EXISTS, INVALID);
        }
    } else if disposition == 3 || disposition == 5 {
        return fail(state, ERROR_FILE_NOT_FOUND, INVALID);
    }
    if tracked && existing.is_some() && storage::flow_sharing_conflict(path_bytes, requested, shared) {
        return fail(state, ERROR_SHARING_VIOLATION, INVALID);
    }
    let truncate = disposition == 2 || disposition == 5;
    // Reading streams any size the disk holds; writing is bounded
    // at MAX_FILE, so a larger existing file opens read-only or
    // truncated, never silently half-writable.
    if writable
        && !truncate
        && existing.is_some_and(|(_, size)| size > MAX_FILE as u64)
    {
        return fail(state, ERROR_FILE_TOO_LARGE, INVALID);
    }
    if (existing.is_none() || truncate) && !writable {
        // In this subset creating or truncating requires write access;
        // never invent a private file that is not on the disk.
        return fail(state, ERROR_ACCESS_DENIED, INVALID);
    }
    if writable {
        let upper = &path[..path_len];
        if upper.len() >= 4
            && (upper[upper.len() - 4..].eq_ignore_ascii_case(b".EXE")
                || upper[upper.len() - 4..].eq_ignore_ascii_case(b".EFI")
                || upper[upper.len() - 4..].eq_ignore_ascii_case(b".DLL"))
        {
            return fail(state, ERROR_ACCESS_DENIED, INVALID);
        }
        if drive == DRIVE_D {
            // NTFS is read-only in Flow, whole and always.
            return fail(state, ERROR_WRITE_PROTECT, INVALID);
        }
        if !storage::writable() {
            return fail(state, ERROR_WRITE_PROTECT, INVALID);
        }
    }
    let Some(slot) = state.files.iter().position(|f| !f.used) else {
        return fail(state, ERROR_NOT_ENOUGH_MEMORY, INVALID);
    };
    if truncate && existing.is_some() && drive == DRIVE_C
        && file_range_conflict(process, 0, &path[..path_len], 0, u64::MAX, true)
    {
        return fail(state, ERROR_LOCK_VIOLATION, INVALID);
    }
    if writable && (existing.is_none() || truncate) {
        // Create/truncate on the disk now, through the same guard as
        // the editor, rather than promising a file that may not exist.
        if let Err(why) = storage::write_file(&path[..path_len], &[]) {
            return fail(state, storage_error(why), INVALID);
        }
    }
    let generation = state.next_generation;
    state.next_generation = state.next_generation.wrapping_add(1).max(1);
    if tracked && !storage::track_flow_open(active_slot() * HANDLES + slot, path_bytes, requested, shared) {
        return fail(state, ERROR_ACCESS_DENIED, INVALID);
    }
    let file = &mut state.files[slot];
    file.used = true;
    file.generation = generation;
    file.readable = readable;
    file.writable = writable;
    file.write_attributes = write_attributes;
    file.append = append;
    file.overlapped = overlapped;
    file.io_signalled = false;
    file.io_skip_file_event = false;
    file.drive = drive;
    file.path = path;
    file.path_len = path_len;
    file.size = if truncate {
        0
    } else {
        existing.map_or(0, |(_, size)| size as usize)
    };
    let _ = drive;
    file.position = if append { file.size } else { 0 };
    let value = handle_value(slot, file.generation);
    state.last_error = if disposition == 4 && existing.is_some() {
        183 // ERROR_ALREADY_EXISTS, with a valid handle
    } else {
        0
    };
    value
}

/// A handle's size is the disk's size, refreshed on every use:
/// another handle (or Files) may have grown or truncated the
/// file since this one opened, and a streamed handle must not
/// answer from memory.  False when the file is gone or became a
/// folder, which the caller reports as access denied.
fn refresh_file(state: &mut State, slot: usize) -> bool {
    let path = state.files[slot].path;
    let path_len = state.files[slot].path_len;
    let drive = state.files[slot].drive;
    match drive_path_info(drive, &path[..path_len]) {
        Some((false, size)) => {
            state.files[slot].size = size as usize;
            true
        }
        _ => false,
    }
}

/// GetFinalPathNameByHandleW: the real visible path of a live process-local
/// file slot. Flow's handles are path-backed (no stable inode handle after a
/// move/delete), so missing paths fail just like the other file-handle APIs.
/// On FAT, normalized names are read back from the directory entries rather
/// than echoing input case or a short alias. NTFS opened names are supported,
/// but its normalized hardlink identity and NT/GUID namespaces are not.
fn get_final_path_name_by_handle_w(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    const FILE_NAME_OPENED: u32 = 8;
    const VOLUME_NAME_NONE: u32 = 4;
    const ERROR_FILENAME_EXCED_RANGE: u32 = 206;
    let Some(slot) = find_file(state, a[0]) else {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    };
    let flags = a[3] as u32;
    let volume = flags & !FILE_NAME_OPENED;
    match volume {
        0 | VOLUME_NAME_NONE => {}
        1 | 2 => return fail(state, ERROR_NOT_SUPPORTED, 0), // GUID / NT device
        _ => return fail(state, ERROR_INVALID_PARAMETER, 0),
    }
    if !refresh_file(state, slot) {
        return fail(state, ERROR_ACCESS_DENIED, 0);
    }
    let file = &state.files[slot];
    let opened = &file.path[..file.path_len];
    let mut canonical = [0u8; PATH_MAX];
    let path = if flags & FILE_NAME_OPENED != 0 {
        opened
    } else {
        if file.drive != DRIVE_C {
            return fail(state, ERROR_NOT_SUPPORTED, 0);
        }
        let (mut end, mut total) = (0usize, 0usize);
        for component in opened.split(|&b| b == b'/') {
            end += component.len();
            let Some(entry) = storage::path_entry_info(&opened[..end]) else {
                return fail(state, ERROR_ACCESS_DENIED, 0);
            };
            if entry.name_len == 0 || total + entry.name_len + usize::from(total != 0) >= PATH_MAX {
                return fail(state, ERROR_FILENAME_EXCED_RANGE, 0);
            }
            if total != 0 {
                canonical[total] = b'/';
                total += 1;
            }
            canonical[total..total + entry.name_len].copy_from_slice(&entry.name[..entry.name_len]);
            total += entry.name_len;
            end += 1; // skip the separator before the next component
        }
        &canonical[..total]
    };

    let Ok(text) = core::str::from_utf8(path) else {
        return fail(state, ERROR_NO_UNICODE_TRANSLATION, 0);
    };
    // Capacity and return values are WCHAR counts, NOT bytes. In the
    // insufficient-buffer case return the required count including the
    // terminating NUL without touching the caller's output.
    let prefix = if volume == VOLUME_NAME_NONE {
        &b"\\"[..]
    } else if file.drive == DRIVE_C {
        &b"\\\\?\\C:\\"[..]
    } else {
        &b"\\\\?\\D:\\"[..]
    };
    let mut wide = [0u8; (PATH_INPUT_MAX + 1) * 2];
    let mut units = prefix.len();
    for (i, &ch) in prefix.iter().enumerate() {
        wide[2 * i] = ch;
    }
    for unit in text.encode_utf16() {
        let unit = if unit == b'/' as u16 { b'\\' as u16 } else { unit };
        wide[2 * units..2 * units + 2].copy_from_slice(&unit.to_le_bytes());
        units += 1;
    }
    if (a[2] as u32 as usize) <= units {
        return (units + 1) as u64;
    }
    if !copy_to_user(process, a[1], &wide[..2 * (units + 1)]) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    units as u64
}

/// A cursor move does not allocate, extend, or otherwise modify the file.
/// Flow accepts nonnegative signed 64-bit positions on its seekable disks.
fn set_file_pointer_ex(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let Some(slot) = find_file(state, a[0]) else {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    };
    let distance = a[1] as i64;
    let candidate = match a[3] as u32 {
        0 => i64::try_from(a[1]).ok(), // FILE_BEGIN takes an unsigned distance.
        1 => (state.files[slot].position as i64).checked_add(distance),
        2 => {
            if !refresh_file(state, slot) {
                return fail(state, ERROR_ACCESS_DENIED, 0);
            }
            (state.files[slot].size as i64).checked_add(distance)
        }
        _ => return fail(state, ERROR_INVALID_PARAMETER, 0),
    };
    let Some(position) = candidate else {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    };
    if position < 0 {
        return fail(state, ERROR_NEGATIVE_SEEK, 0);
    }
    if a[2] != 0 && !copy_to_user(process, a[2], &position.to_le_bytes()) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    state.files[slot].position = position as usize;
    1
}

fn read_file(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    if find_volume_handle(state, a[0]).is_some() { return fail(state, ERROR_ACCESS_DENIED, 0); }
    if let Some(result) = named_pipe_io(process, state, a, false) {
        return result;
    }
    if a[4] != 0 {
        return submit_overlapped_read(process, state, a, 0);
    }
    let Some(slot) = find_file(state, a[0]) else {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    };
    if state.files[slot].overlapped {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    if !state.files[slot].readable {
        return fail(state, ERROR_ACCESS_DENIED, 0);
    }
    if !dword_ok(process, a[3]) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    if !refresh_file(state, slot) {
        return fail(state, ERROR_ACCESS_DENIED, 0);
    }
    let file = &state.files[slot];
    let wanted = a[2] as u32 as usize;
    let n = wanted.min(file.size.saturating_sub(file.position));
    if file.drive == DRIVE_C && file_range_conflict(process, a[0], &file.path[..file.path_len],
        file.position as u64, n as u64, false)
    {
        return fail(state, ERROR_LOCK_VIOLATION, 0);
    }
    if n > 0 && !writable_ok(process, a[1], n as u64) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    // Streamed in bounded chunks straight off the disk; the
    // caller's buffer may be larger than any kernel buffer here.
    let path = file.path;
    let path_len = file.path_len;
    let drive = file.drive;
    let start = file.position;
    let scratch = unsafe { &mut *ptr::addr_of_mut!(SCRATCH) };
    let mut done = 0usize;
    while done < n {
        let want = (n - done).min(FILE_CHUNK);
        let read = if drive == DRIVE_D {
            storage::ntfs_read_at(
                &path[..path_len],
                (start + done) as u64,
                &mut scratch[..want],
            )
        } else {
            storage::read_file_at(&path[..path_len], start + done, &mut scratch[..want])
        };
        if read != Some(want) {
            return fail(state, ERROR_ACCESS_DENIED, 0);
        }
        if !copy_to_user(process, a[1] + done as u64, &scratch[..want]) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        done += want;
    }
    if !put_dword(process, a[3], n as u32) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    state.files[slot].position = start + n;
    state.last_error = 0;
    1
}

fn write_file(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    if find_volume_handle(state, a[0]).is_some() { return fail(state, ERROR_ACCESS_DENIED, 0); }
    if let Some(result) = named_pipe_io(process, state, a, true) {
        return result;
    }
    if a[4] != 0 {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    if !dword_ok(process, a[3]) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let wanted = a[2] as u32 as usize;
    if a[0] == STD_HANDLE {
        return match write_console(process, a[1], wanted) {
            Some(n) if put_dword(process, a[3], n as u32) => {
                state.last_error = 0;
                1
            }
            _ => fail(state, ERROR_NOACCESS, 0),
        };
    }
    let Some(slot) = find_file(state, a[0]) else {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    };
    if !state.files[slot].writable {
        return fail(state, ERROR_ACCESS_DENIED, 0);
    }
    if !refresh_file(state, slot) {
        return fail(state, ERROR_ACCESS_DENIED, 0);
    }
    let file = &state.files[slot];
    let at = if file.append { file.size } else { file.position };
    let Some(end) = at.checked_add(wanted).filter(|e| *e <= MAX_FILE) else {
        return fail(state, ERROR_FILE_TOO_LARGE, 0);
    };
    if file_range_conflict(process, a[0], &file.path[..file.path_len], at as u64, wanted as u64, true) {
        return fail(state, ERROR_LOCK_VIOLATION, 0);
    }
    // The whole source range proved before the first chunk moves,
    // so a bad pointer cannot leave half a write behind.
    if wanted > 0
        && !regions(process).iter().any(|(lo, hi, _)| {
            a[1] >= *lo && a[1].checked_add(wanted as u64).is_some_and(|e| e <= *hi)
        })
    {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let path = file.path;
    let path_len = file.path_len;
    let scratch = unsafe { &mut *ptr::addr_of_mut!(SCRATCH) };
    let mut done = 0usize;
    while done < wanted {
        let want = (wanted - done).min(FILE_CHUNK);
        if !copy_from_user(process, a[1] + done as u64, &mut scratch[..want]) {
            state.files[slot].position = at + done;
            return fail(state, ERROR_NOACCESS, 0);
        }
        if let Err(why) = storage::write_at(&path[..path_len], at + done, &scratch[..want]) {
            state.files[slot].position = at + done;
            refresh_file(state, slot);
            return fail(state, storage_error(why), 0);
        }
        done += want;
    }
    if !put_dword(process, a[3], wanted as u32) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let file = &mut state.files[slot];
    file.size = file.size.max(end);
    file.position = end;
    state.last_error = 0;
    1
}

/// First-fit run in a bitmap, word at a time: at the 32 MiB
/// ceilings a unit-at-a-time scan of a fragmented heap would be
/// billions of checks inside one syscall, while skipping past
/// each used unit a word finds keeps it near the bitmap's size.
fn alloc_units(bitmap: &mut [u64], total: usize, units: usize) -> Option<usize> {
    if units == 0 || units > total {
        return None;
    }
    let mut at = 0usize;
    while at + units <= total {
        // First used unit inside [at, at+units), if any.
        let mut used = None;
        let mut word = at / 64;
        while word * 64 < at + units {
            let mut bits = bitmap[word];
            if word == at / 64 && at % 64 != 0 {
                bits &= u64::MAX << (at % 64);
            }
            let end = at + units;
            if end % 64 != 0 && word == end / 64 {
                bits &= (1u64 << (end % 64)) - 1;
            }
            if bits != 0 {
                used = Some(word * 64 + bits.trailing_zeros() as usize);
                break;
            }
            word += 1;
        }
        match used {
            None => {
                for i in at..at + units {
                    bitmap[i / 64] |= 1u64 << (i % 64);
                }
                return Some(at);
            }
            Some(blocker) => at = blocker + 1,
        }
    }
    None
}

fn free_units(bitmap: &mut [u64], at: usize, units: usize) {
    for i in at..at + units {
        bitmap[i / 64] &= !(1u64 << (i % 64));
    }
}

// Fixed local blocks take real units from the process heap, but have a
// separate ownership ledger: LocalFree cannot release HeapAlloc or
// GlobalAlloc memory, nor can those APIs free a live LocalAlloc block.
fn local_alloc(process: usize, state: &mut State, flags: u32, size: usize) -> u64 {
    const LMEM_ZEROINIT: u32 = 0x40;
    if flags & !LMEM_ZEROINIT != 0 {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    let Some(record) = state.local_allocations.iter().position(|r| !r.used) else {
        return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
    };
    let units = size.div_ceil(256).max(1);
    let Some(at) = alloc_units(&mut state.heap_bitmap, state.arena_pages * 16, units) else {
        return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
    };
    let address = pe::HEAP_ARENA + (at * 256) as u64;
    if flags & LMEM_ZEROINIT != 0 && !zero_user(process, address, units * 256) {
        free_units(&mut state.heap_bitmap, at, units);
        return fail(state, ERROR_NOACCESS, 0);
    }
    state.local_allocations[record] = Allocation { used: true, at, units, requested_bytes: size };
    address
}

fn local_free(state: &mut State, address: u64) -> u64 {
    if address == 0 { return 0; }
    let Some(record) = state.local_allocations.iter().position(|r| {
        r.used && pe::HEAP_ARENA + (r.at * 256) as u64 == address
    }) else { return fail(state, ERROR_INVALID_HANDLE, address); };
    let r = state.local_allocations[record];
    free_units(&mut state.heap_bitmap, r.at, r.units);
    state.local_allocations[record] = NO_ALLOCATION;
    0
}

/// MEMORYSTATUSEX reports physical frame accounting and the caller's
/// fixed, RAM-backed commit budget. Flow has no paging file or general
/// reservable x64 address space; VirtualAlloc uses its own arena.
fn global_memory_status_ex(process: usize, state: &mut State, at: u64) -> u64 {
    let mut length = [0; 4];
    if !copy_from_user(process, at, &mut length) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    if u32::from_le_bytes(length) != 64 {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let physical = PHYSICAL_USABLE_BYTES.load(Ordering::Relaxed);
    let available = PHYSICAL_AVAILABLE_BYTES.load(Ordering::Relaxed);
    let memory_load = ((physical - available) * 100).checked_div(physical).unwrap_or(0);
    let used_units = |bitmap: &[u64]| -> u64 {
        bitmap.iter().map(|word| word.count_ones() as u64).sum()
    };
    let virtual_total = state.arena_pages as u64 * PAGE;
    let virtual_free = virtual_total - used_units(&state.virtual_bitmap) * PAGE;
    let heap_free = virtual_total - used_units(&state.heap_bitmap) * 256;
    let mut result = [0; 64];
    result[..4].copy_from_slice(&length);
    result[4..8].copy_from_slice(&(memory_load as u32).to_le_bytes());
    for (field, value) in [physical, available, virtual_total * 2,
         virtual_free + heap_free, virtual_total, virtual_free, 0].into_iter().enumerate()
    {
        let start = 8 + field * 8;
        result[start..start + 8].copy_from_slice(&value.to_le_bytes());
    }
    if !copy_to_user(process, at, &result) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    1
}

fn zero_user(process: usize, at: u64, len: usize) -> bool {
    let zeros = [0u8; 256];
    let mut done = 0;
    while done < len {
        let n = (len - done).min(zeros.len());
        if !copy_to_user(process, at + done as u64, &zeros[..n]) {
            return false;
        }
        done += n;
    }
    true
}

// ---- bounded Unicode (W), strict on purpose ----------------------------------
//
// Five functions, and the bounds are the design: GetCommandLineW,
// WriteConsoleW, CreateFileW, MultiByteToWideChar and
// WideCharToMultiByte.  UTF-16 in the program is real -- Arabic
// letters and surrogate pairs convert to and from UTF-8 exactly --
// but nothing here pretends to be full Windows Unicode.  The code
// pages are UTF-8 and ASCII (Flow's ANSI and OEM profile). No legacy
// 1252, 1256 or OEM translation tables are installed.  Malformed input -- overlong or
// truncated UTF-8, a UTF-8 surrogate, anything past U+10FFFF, an
// unpaired UTF-16 surrogate, a non-ASCII ACP byte -- is always
// refused with 1113, with or without the ERR_INVALID_CHARS flag:
// Windows would substitute U+FFFD for some of it, and this subset
// would rather fail loudly than hand back text that is not what was
// asked for.  One conversion or console call holds at most 4096
// bytes or units, a query (zero destination capacity) returns the
// exact size, a short destination is 122 with nothing written, and
// every source, destination and output pointer is checked whole
// against the caller's own regions before it is touched.
//
// The console stays Latin, and says so in the output: WriteConsoleW
// prints ASCII and CR/LF/TAB as themselves and one '?' for every
// other scalar, a surrogate pair included -- never Arabic glyphs it
// does not have, and never a silent drop.  CreateFileW is the same
// guarded FLOWDATA file as CreateFileA after its path is proved
// UTF-16 for plain ASCII: a valid non-ASCII name is 123, because
// this FAT subset writes 8.3 ASCII names and will not invent a
// different file than the one named, and there is no \\?\ or long
// path.  No Unicode window, no locale, no normalisation, no case
// folding beyond the ASCII the disk already did.

const CP_ACP: u32 = 0;
const CP_OEMCP: u32 = 1;
const CP_ASCII: u32 = 20127;
const CP_UTF8: u32 = 65001;

/// Flow's default ANSI and OEM encodings are ASCII. Numeric page
/// identifiers work the same as selectors in conversion and CPINFO.
fn installed_code_page(page: u32) -> Option<u32> {
    match page {
        CP_ACP | CP_OEMCP | CP_ASCII => Some(CP_ASCII),
        CP_UTF8 => Some(CP_UTF8),
        _ => None,
    }
}

fn get_cp_info(process: usize, state: &mut State, page: u32, output: u64) -> u64 {
    let Some(page) = installed_code_page(page) else {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    };
    let width: u32 = if page == CP_UTF8 { 4 } else { 1 };
    // x64 CPINFO: UINT, BYTE[2], BYTE[12], and two alignment bytes.
    // Neither of these encodings supplies a DBCS lead-byte table.
    let mut info = [0; 20];
    info[..4].copy_from_slice(&width.to_le_bytes());
    info[4] = b'?';
    if !copy_to_user(process, output, &info) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    1
}
const MAX_CONVERT: usize = 4096; // bytes or UTF-16 units, one call

fn decode_utf8(bytes: &[u8], at: &mut usize) -> Option<u32> {
    let first = *bytes.get(*at)?;
    let (len, min, mut scalar) = match first {
        0x00..=0x7f => (1, 0, first as u32),
        0xc2..=0xdf => (2, 0x80, (first & 0x1f) as u32),
        0xe0..=0xef => (3, 0x800, (first & 0x0f) as u32),
        0xf0..=0xf4 => (4, 0x10000, (first & 0x07) as u32),
        _ => return None, // continuation, C0/C1 overlong lead, F5..FF
    };
    if *at + len > bytes.len() {
        return None;
    }
    for &b in &bytes[*at + 1..*at + len] {
        if b & 0xc0 != 0x80 {
            return None;
        }
        scalar = (scalar << 6) | (b & 0x3f) as u32;
    }
    if scalar < min || scalar > 0x10_ffff || (0xd800..=0xdfff).contains(&scalar) {
        return None; // overlong, past Unicode, or a surrogate in UTF-8
    }
    *at += len;
    Some(scalar)
}

fn unit_at(bytes: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]])
}

/// One scalar from UTF-16LE bytes, or None for an unpaired surrogate.
fn decode_utf16(bytes: &[u8], count: usize, at: &mut usize) -> Option<u32> {
    let unit = unit_at(bytes, *at) as u32;
    if (0xd800..=0xdbff).contains(&unit) {
        if *at + 1 >= count {
            return None;
        }
        let low = unit_at(bytes, *at + 1) as u32;
        if !(0xdc00..=0xdfff).contains(&low) {
            return None;
        }
        *at += 2;
        Some(0x10000 + ((unit - 0xd800) << 10) + (low - 0xdc00))
    } else if (0xdc00..=0xdfff).contains(&unit) {
        None
    } else {
        *at += 1;
        Some(unit)
    }
}

fn push_unit(out: &mut [u8], units: &mut usize, unit: u16) {
    out[*units * 2..*units * 2 + 2].copy_from_slice(&unit.to_le_bytes());
    *units += 1;
}

fn push_utf16(out: &mut [u8], units: &mut usize, scalar: u32) {
    if scalar < 0x10000 {
        push_unit(out, units, scalar as u16);
    } else {
        let v = scalar - 0x10000;
        push_unit(out, units, 0xd800 + (v >> 10) as u16);
        push_unit(out, units, 0xdc00 + (v & 0x3ff) as u16);
    }
}

fn range_ok(process: usize, at: u64, len: u64, writable_only: bool) -> bool {
    at.checked_add(len).is_some_and(|end| {
        regions(process)
            .iter()
            .any(|(lo, hi, w)| (!writable_only || *w) && at >= *lo && end <= *hi)
    })
}

/// A conversion destination: zero capacity is the size query (the
/// pointer is not touched), anything else must be one whole writable
/// range of the caller's, claimed size included, not just the part
/// this call happens to fill.
fn destination(process: usize, at: u64, capacity: i32, item: u64) -> Result<usize, u32> {
    if capacity < 0 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    if capacity == 0 {
        return Ok(0);
    }
    if at == 0 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    if !range_ok(process, at, capacity as u64 * item, true) {
        return Err(ERROR_NOACCESS);
    }
    Ok(capacity as usize)
}

/// Stage a multibyte source: an explicit length, or -1 for
/// null-terminated with the terminator counted, as Windows counts it.
/// No terminator inside the caller's region is 998; one past this
/// subset's 4096 bound is 87, and the README says which is which.
fn stage_bytes(process: usize, at: u64, len: i32, out: &mut [u8]) -> Result<usize, u32> {
    if at == 0 || len == 0 || len < -1 || len as i64 > MAX_CONVERT as i64 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    if len > 0 {
        let n = len as usize;
        return if copy_from_user(process, at, &mut out[..n]) {
            Ok(n)
        } else {
            Err(ERROR_NOACCESS)
        };
    }
    let (_, hi, _) = *regions(process)
        .iter()
        .find(|(lo, hi, _)| at >= *lo && at < *hi)
        .ok_or(ERROR_NOACCESS)?;
    let available = (hi - at) as usize;
    let scan = available.min(MAX_CONVERT);
    if !copy_from_user(process, at, &mut out[..scan]) {
        return Err(ERROR_NOACCESS);
    }
    match out[..scan].iter().position(|&b| b == 0) {
        Some(i) => Ok(i + 1),
        None if available > MAX_CONVERT => Err(ERROR_INVALID_PARAMETER),
        None => Err(ERROR_NOACCESS),
    }
}

/// The same for UTF-16, counted in units; `out` holds the LE bytes.
fn stage_wide(process: usize, at: u64, len: i32, out: &mut [u8]) -> Result<usize, u32> {
    if at == 0 || len == 0 || len < -1 || len as i64 > MAX_CONVERT as i64 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    if len > 0 {
        let n = len as usize;
        return if copy_from_user(process, at, &mut out[..n * 2]) {
            Ok(n)
        } else {
            Err(ERROR_NOACCESS)
        };
    }
    let (_, hi, _) = *regions(process)
        .iter()
        .find(|(lo, hi, _)| at >= *lo && at < *hi)
        .ok_or(ERROR_NOACCESS)?;
    let available = ((hi - at) / 2) as usize;
    let scan = available.min(MAX_CONVERT);
    if scan == 0 || !copy_from_user(process, at, &mut out[..scan * 2]) {
        return Err(ERROR_NOACCESS);
    }
    match (0..scan).find(|&i| unit_at(out, i) == 0) {
        Some(i) => Ok(i + 1),
        None if available > MAX_CONVERT => Err(ERROR_INVALID_PARAMETER),
        None => Err(ERROR_NOACCESS),
    }
}

/// CreateFileW's path, proved before create_file sees it: real
/// UTF-16 (an unpaired surrogate is 1113) for plain ASCII inside
/// the same 63 characters as CreateFileA.  A valid Arabic or other
/// non-ASCII name is 123 rather than a transliteration, a '?', or
/// some other file than the one the program named.
fn wide_path(process: usize, at: u64, out: &mut [u8; 64]) -> Result<usize, u32> {
    let (_, hi, _) = *regions(process)
        .iter()
        .find(|(lo, hi, _)| at >= *lo && at < *hi)
        .ok_or(ERROR_NOACCESS)?;
    let available = ((hi - at) / 2) as usize;
    let scan = available.min(64); // 63 characters and their terminator
    let mut bytes = [0u8; 128];
    if scan == 0 || !copy_from_user(process, at, &mut bytes[..scan * 2]) {
        return Err(ERROR_NOACCESS);
    }
    let Some(count) = (0..scan).find(|&i| unit_at(&bytes, i) == 0) else {
        return Err(if scan == 64 {
            ERROR_INVALID_NAME // longer than this subset's path
        } else {
            ERROR_NOACCESS // no terminator in the caller's region
        });
    };
    if count == 0 {
        return Err(ERROR_INVALID_NAME);
    }
    let (mut i, mut n) = (0, 0);
    while i < count {
        let scalar = decode_utf16(&bytes, count, &mut i).ok_or(ERROR_NO_UNICODE_TRANSLATION)?;
        if scalar >= 0x80 {
            return Err(ERROR_INVALID_NAME);
        }
        out[n] = scalar as u8;
        n += 1;
    }
    Ok(n)
}

fn write_console_w(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    // WriteConsoleW(handle, text, units, written, reserved)
    if a[0] != STD_HANDLE {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    }
    if a[4] != 0 || a[2] as u32 as usize > MAX_CONVERT {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    if !dword_ok(process, a[3]) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let count = a[2] as u32 as usize;
    // Stage and prove the whole string first: malformed UTF-16
    // prints nothing at all, not the half before the bad surrogate.
    let scratch = unsafe { &mut *ptr::addr_of_mut!(SCRATCH) };
    let (input, output) = scratch.split_at_mut(MAX_CONVERT * 2);
    if count > 0 && !copy_from_user(process, a[1], &mut input[..count * 2]) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let (mut i, mut n) = (0, 0);
    while i < count {
        let Some(scalar) = decode_utf16(input, count, &mut i) else {
            return fail(state, ERROR_NO_UNICODE_TRANSLATION, 0);
        };
        output[n] = match scalar {
            0x09 | 0x0a | 0x0d | 0x20..=0x7e => scalar as u8,
            _ => b'?', // the Latin console, one '?' per scalar
        };
        n += 1;
    }
    emit_console(process, &output[..n]);
    put_dword(process, a[3], count as u32);
    state.last_error = 0;
    1
}

fn multi_byte_to_wide_char(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    // MultiByteToWideChar(code page, flags, source, bytes, dest, units)
    let flags = a[1] as u32;
    let Some(page) = installed_code_page(a[0] as u32) else {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    };
    if flags & !8 != 0 {
        // MB_ERR_INVALID_CHARS is the only flag, and this subset is
        // strict with or without it; composition flags are refused
        // by name rather than ignored.
        return fail(state, ERROR_INVALID_FLAGS, 0);
    }
    let capacity = match destination(process, a[4], a[5] as u32 as i32, 2) {
        Ok(n) => n,
        Err(e) => return fail(state, e, 0),
    };
    let scratch = unsafe { &mut *ptr::addr_of_mut!(SCRATCH) };
    let (input, output) = scratch.split_at_mut(MAX_CONVERT * 2);
    let bytes = match stage_bytes(process, a[2], a[3] as u32 as i32, input) {
        Ok(n) => n,
        Err(e) => return fail(state, e, 0),
    };
    let (mut i, mut units) = (0, 0);
    while i < bytes {
        let scalar = if page == CP_UTF8 {
            match decode_utf8(&input[..bytes], &mut i) {
                Some(s) => s,
                None => return fail(state, ERROR_NO_UNICODE_TRANSLATION, 0),
            }
        } else {
            let b = input[i];
            i += 1;
            if b >= 0x80 {
                return fail(state, ERROR_NO_UNICODE_TRANSLATION, 0);
            }
            b as u32
        };
        push_utf16(output, &mut units, scalar);
    }
    if capacity > 0 {
        if units > capacity {
            return fail(state, ERROR_INSUFFICIENT_BUFFER, 0);
        }
        if !copy_to_user(process, a[4], &output[..units * 2]) {
            return fail(state, ERROR_NOACCESS, 0);
        }
    }
    state.last_error = 0;
    units as u64
}

fn wide_char_to_multi_byte(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    // WideCharToMultiByte(page, flags, source, units, dest, bytes,
    //                     default char, used default)
    let flags = a[1] as u32;
    let Some(page) = installed_code_page(a[0] as u32) else {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    };
    if flags & !0x80 != 0 {
        // WC_ERR_INVALID_CHARS only, strict either way; there is no
        // best-fit here to switch off, ASCII is exact or the default.
        return fail(state, ERROR_INVALID_FLAGS, 0);
    }
    if page == CP_UTF8 && (a[6] != 0 || a[7] != 0) {
        return fail(state, ERROR_INVALID_PARAMETER, 0); // as Windows requires
    }
    if !dword_ok(process, a[7]) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let mut default = [b'?'];
    if a[6] != 0 && !copy_from_user(process, a[6], &mut default) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let capacity = match destination(process, a[4], a[5] as u32 as i32, 1) {
        Ok(n) => n,
        Err(e) => return fail(state, e, 0),
    };
    let scratch = unsafe { &mut *ptr::addr_of_mut!(SCRATCH) };
    let (input, output) = scratch.split_at_mut(MAX_CONVERT * 2);
    let count = match stage_wide(process, a[2], a[3] as u32 as i32, input) {
        Ok(n) => n,
        Err(e) => return fail(state, e, 0),
    };
    let (mut i, mut n, mut used_default) = (0, 0, false);
    while i < count {
        let Some(scalar) = decode_utf16(input, count, &mut i) else {
            return fail(state, ERROR_NO_UNICODE_TRANSLATION, 0);
        };
        if page == CP_ASCII {
            output[n] = if scalar < 0x80 {
                scalar as u8
            } else {
                used_default = true;
                default[0]
            };
            n += 1;
        } else {
            let Some(ch) = char::from_u32(scalar) else {
                return fail(state, ERROR_NO_UNICODE_TRANSLATION, 0);
            };
            let mut buf = [0u8; 4];
            let text = ch.encode_utf8(&mut buf);
            output[n..n + text.len()].copy_from_slice(text.as_bytes());
            n += text.len();
        }
    }
    if capacity > 0 {
        if n > capacity {
            return fail(state, ERROR_INSUFFICIENT_BUFFER, 0);
        }
        if !copy_to_user(process, a[4], &output[..n]) {
            return fail(state, ERROR_NOACCESS, 0);
        }
    }
    put_dword(process, a[7], used_default as u32);
    state.last_error = 0;
    n as u64
}

// ---- bounded real threads ----------------------------------------------------
//
// Up to eight extra threads in the EXE's own address space, scheduled
// preemptively by the same PIT interrupt as everything else: the
// process's CR3, a private guarded 256 KiB user stack, a private
// guarded kernel stack, a private context and FPU state each, and
// the CreateThread parameter in RCX.  A thread ends by returning
// from its procedure or by ExitThread; the process ends when its
// last thread does, and ExitProcess or a crash in any thread takes
// them all (main.rs).  Waiting and sleeping yield in ring 3 through
// the trampoline, never in the kernel with interrupts off.
//
// The bounds are the design, not an apology after it: eight thread
// objects at once, no security attributes, no creation flags at all
// (CREATE_SUSPENDED included), a requested stack over 256 KiB refused
// and any smaller one given the whole 256 KiB, a start address only
// inside the image's own executable sections, and no base-priority
// changes, suspension or forced termination.  Mutexes, events, semaphores,
// critical sections and WaitForMultipleObjects are real
// (win_sync.rs), as are the interlocked words.

const WAIT_TIMEOUT: u64 = 0x102;
const WAIT_FAILED: u64 = 0xffff_ffff;
const INFINITE: u32 = 0xffff_ffff;
const STILL_ACTIVE: u32 = 259;

fn thread_handle(slot: usize, generation: u32) -> u64 {
    // A range of its own, so a thread handle can never be read as a
    // file or control handle, and a generation in it, so a closed
    // handle stays refused after its slot is reused.
    0x4000_0000 + ((generation as u64 & 0xffff) << 8) + (slot as u64 + 1) * 4
}

fn find_thread(state: &State, handle: u64) -> Option<usize> {
    state.threads.iter().enumerate().position(|(i, t)| {
        t.used && t.handle_open && thread_handle(i, t.generation) == handle
    })
}

fn thread_priority_boost(process: usize, state: &mut State, a: &[u64; 12], set: bool) -> u64 {
    let thread = if a[0] == u64::MAX - 1 {
        tasks::current_thread()
    } else {
        let Some(slot) = find_thread(state, a[0]) else {
            return fail(state, ERROR_INVALID_HANDLE, 0);
        };
        Some(slot)
    };
    let Some(disabled) = tasks::thread_wake_boost(process, thread, set.then_some(a[1] as u32 != 0)) else {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    };
    if !set && !copy_to_user(process, a[1], &u32::from(disabled).to_le_bytes()) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    1
}

fn create_thread(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    // CreateThread(security, stack size, start, parameter, flags, id)
    if a[0] != 0 || a[4] as u32 != 0 {
        // No security attributes, and no flags this subset could
        // only pretend to honour: CREATE_SUSPENDED,
        // STACK_SIZE_PARAM_IS_A_RESERVATION and the rest are refused
        // by name rather than ignored.
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    if a[1] > PE_THREAD_STACK_BYTES {
        return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
    }
    if !pe_executable(process, a[2]) {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    if !dword_ok(process, a[5]) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let Some(slot) = state.threads.iter().position(|t| !t.used) else {
        return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
    };
    let id = state.next_thread_id;
    state.next_thread_id = state.next_thread_id.wrapping_add(4).max(main_thread_id() + 4);
    let generation = state.next_generation;
    state.next_generation = state.next_generation.wrapping_add(1).max(1);
    // A reused slot starts clean: zeroed stack, no inherited last
    // error or half-finished wait, and install_thread gives it a
    // clean FPU state.
    let (low, top) = thread_stack(slot);
    zero_user(process, low, (top - low) as usize);
    reset_teb(process, slot, id);
    state.last_errors[slot + 1] = 0;
    state.waits[slot + 1] = NO_WAIT;
    state.pipe_waits[slot + 1] = NO_PIPE_NAME_WAIT;
    state.pipe_requests[slot + 1] = None;
    state.apcs[slot + 1] = NO_APCS;
    state.threads[slot] = Thread {
        used: true,
        running: true,
        handle_open: true,
        generation,
        id,
        exit_code: STILL_ACTIVE,
        start: a[2],
        parameter: a[3],
    };
    if !launch_thread(process, slot, a[2], a[3]) {
        state.threads[slot] = NO_THREAD;
        return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
    }
    put_dword(process, a[5], id);
    serial::write(b"win32 thread: CreateThread slot=");
    serial::num(slot as u64);
    serial::write(b" id=");
    serial::num(id as u64);
    serial::write(b" in the EXE's own tables, guarded 256 KiB stack\n");
    state.last_error = 0;
    thread_handle(slot, generation)
}

/// Ticks to wait for `ms`, rounded up: the PIT is 100 Hz, so a
/// 1 ms wait is one tick and a 40 ms wait is never over in 30.
fn ticks_for(ms: u32) -> u64 {
    (ms as u64 + 9) / 10
}

fn wait_for_single_object(state: &mut State, a: &[u64; 12]) -> u64 {
    // Thread, sync object, change watch and overlapped file handles
    // all wait here (win_sync.rs).
    wait_for_objects(state, &[a[0]], false, a[1] as u32)
}

fn sleep(state: &mut State, a: &[u64; 12]) -> u64 {
    let me = caller();
    let ms = a[0] as u32;
    let now = TICKS.load(Ordering::SeqCst);
    let wait = state.waits[me];
    if !(wait.active && wait.kind == 2 && wait.timeout == ms) {
        // Sleep(0) lands here too, with its deadline already met:
        // one yield in ring 3, then the repeat call returns.
        state.waits[me] = WaitState {
            active: true,
            kind: 2,
            handle: 0,
            handles: [0; 16],
            handle_count: 0,
            wait_all: false,
            timeout: ms,
            deadline: now + ticks_for(ms),
            infinite: ms == INFINITE,
            ..NO_WAIT
        };
        return RING3_WAIT;
    }
    if !wait.infinite && now >= wait.deadline {
        state.waits[me] = NO_WAIT;
        return 0;
    }
    RING3_WAIT
}

fn get_exit_code_thread(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    if a[1] == 0 {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let code = if let Some(slot) = find_thread(state, a[0]) {
        let thread = state.threads[slot];
        if thread.running { STILL_ACTIVE } else { thread.exit_code }
    } else if let Some(record) = find_child(state, a[0], true) {
        state.children[record].thread_exit.unwrap_or(STILL_ACTIVE)
    } else {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    };
    if !copy_to_user(process, a[1], &code.to_le_bytes()) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    state.last_error = 0;
    1
}

/// One interlocked LONG in the caller's own writable pages.  Windows
/// wants the word aligned and faults on a bad pointer; this subset
/// refuses an unaligned or foreign word with 998 and a zero instead
/// of killing the process for it, and says so in the README.
fn interlocked(
    process: usize,
    state: &mut State,
    at: u64,
    change: impl FnOnce(i32) -> (i32, i32),
) -> u64 {
    let writable = at % 4 == 0
        && at.checked_add(4).is_some_and(|end| {
            regions(process)
                .iter()
                .any(|(lo, hi, writable)| *writable && at >= *lo && end <= *hi)
        });
    let mut bytes = [0u8; 4];
    if !writable || !copy_from_user(process, at, &mut bytes) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let (value, result) = change(i32::from_le_bytes(bytes));
    if !copy_to_user(process, at, &value.to_le_bytes()) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    result as u32 as u64
}

/// ExitThread, or a thread procedure's return, from main.rs.
/// `Some(code)` when that was the process's last running thread and
/// the process must end with this thread's code.
pub fn thread_exited(process: usize, code: u32) -> Option<u32> {
    if let Some(slot) = pe_slot(process) { set_active(slot) };
    let state = state();
    sync_thread_exited(caller());
    cancel_overlapped_on_thread_exit(process, state, caller());
    state.apcs[caller()] = NO_APCS;
    discard_spawn(state, caller());
    match tasks::current_thread() {
        Some(slot) => {
            let id = state.threads[slot].id;
            state.threads[slot].running = false;
            state.threads[slot].exit_code = code;
            if !state.threads[slot].handle_open {
                state.threads[slot] = NO_THREAD;
            }
            state.waits[slot + 1] = NO_WAIT;
            serial::write(b"win32 thread: id=");
            serial::num(id as u64);
            serial::write(b" exited, code=");
            serial::num(code as u64);
            serial::write(b"\n");
        }
        None => {
            state.main_running = false;
            state.waits[0] = NO_WAIT;
            serial::write(b"win32 thread: main thread exited, code=");
            serial::num(code as u64);
            serial::write(b"\n");
        }
    }
    (!state.main_running && state.threads.iter().all(|t| !t.running)).then_some(code)
}

// ---- one real top-level window, bounded controls, modal boxes ----------------
//
// The process owns this state through user32/gdi32 imports: it
// registers its WndProc, creates and shows the window and any child
// BUTTON/EDIT/STATIC controls, receives a bounded message queue, and
// paints the TextOutA/Rectangle/StretchDIBits items recorded between
// BeginPaint and EndPaint.  The desktop is just the compositor and
// input source; it never invents the program's window, controls or
// text.  Control behaviour below is Flow's own small user32: a button
// sends WM_COMMAND/BN_CLICKED only when the mouse is released inside
// it, an edit takes focus and WM_CHAR and notifies EN_CHANGE --
// single-line to 63 bytes, or ES_MULTILINE to 2047 bytes with a real
// caret (arrows, Home/End, Delete, Enter, Tab as spaces, lines kept
// with \n and CRLF normalised on the way in) -- and a static is text
// the program can replace.  MessageBoxA is MB_OK or MB_YESNO
// (MB_DEFBUTTON2 honoured).  BUTTON also means the ordinary check
// box, auto check box, radio button, auto radio button and group
// box, with enabled/disabled state, WS_GROUP radio groups, Tab
// order over WS_TABSTOP controls, Space on a focused button, and
// the bounded SendMessageA/PostMessageA/dialog-helper calls below.
// LISTBOX (single selection) and COMBOBOX (CBS_DROPDOWNLIST only)
// are real controls too: up to 64 items of 63 printable-ASCII bytes
// (2,047 bytes together), item data, sorting when the style asks,
// mouse and keyboard selection with the ordinary notifications,
// scrolling, type-ahead and a dropdown drawn over the client area.
// Window menus are real too (below).  One ANSI top-level
// window and 32 controls, no dialog
// templates, multiple selection, editable combo, owner-drawn or
// multicolumn lists, fonts, timer callbacks or Unicode in a
// control; an EDIT selects text, the system clipboard is real and
// undo/redo remember 32 steps per control (below); bitmaps are
// uncompressed 24/32-bit StretchDIBits during paint only.

pub const WM_DESTROY: u32 = 0x0002;
pub const WM_MOVE: u32 = 0x0003;
pub const WM_SIZE: u32 = 0x0005;
pub const WM_PAINT: u32 = 0x000f;
pub const WM_CLOSE: u32 = 0x0010;
pub const WM_QUIT: u32 = 0x0012;
pub const WM_KEYDOWN: u32 = 0x0100;
pub const WM_CHAR: u32 = 0x0102;
pub const WM_COMMAND: u32 = 0x0111;
pub const WM_TIMER: u32 = 0x0113;
pub const WM_LBUTTONDOWN: u32 = 0x0201;
pub const WM_LBUTTONUP: u32 = 0x0202;
pub const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDBLCLK: u32 = 0x0203;
const WM_MOUSEWHEEL: u32 = 0x020a;
const WM_RBUTTONDOWN: u32 = 0x0204;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_RBUTTONDBLCLK: u32 = 0x0206;
const WM_MBUTTONDOWN: u32 = 0x0207;
const WM_MBUTTONUP: u32 = 0x0208;
const WM_MBUTTONDBLCLK: u32 = 0x0209;
const WM_CAPTURECHANGED: u32 = 0x0215;
const WM_CONTEXTMENU: u32 = 0x007b;
const WM_DROPFILES: u32 = 0x0233;
const WS_EX_ACCEPTFILES: u32 = 0x0000_0010;
const CS_DBLCLKS: u32 = 0x0008;
const BN_CLICKED: u32 = 0;
const EN_CHANGE: u32 = 0x0300;
/// The shared ring-3 would-block sentinel, for the modal box.
const MESSAGE_BOX_WAIT: u64 = RING3_WAIT;
pub const GUI_BUTTON: u8 = 1;
pub const GUI_EDIT: u8 = 2;
pub const GUI_STATIC: u8 = 3;
pub const GUI_LIST: u8 = 4;
pub const GUI_COMBO: u8 = 5;
pub const GUI_PROGRESS: u8 = 6;
pub const GUI_TRACK: u8 = 7;
pub const GUI_STATUS: u8 = 8;
pub const GUI_SPIN: u8 = 9;
pub const GUI_TAB: u8 = 10;
pub const GUI_LISTVIEW: u8 = 11;
pub const GUI_TREE: u8 = 12;
pub const GUI_SCROLLBAR: u8 = 13;
pub const GUI_MONTHCAL: u8 = 14;
pub const GUI_TOOLBAR: u8 = 15;
pub const GUI_DTP: u8 = 16;
pub const GUI_TOOLBAR_MAX: usize = 16;
const WM_NOTIFY: u32 = 0x004e;
const WM_HSCROLL: u32 = 0x0114;
const WM_VSCROLL: u32 = 0x0115;
/// One list/dropdown row, shared by the compositor and hit-testing
/// so the row drawn is the row clicked.
pub const GUI_ROW_H: i32 = 28;
pub const GUI_MAX_ITEMS: usize = 64;
/// 32, not 8: an ordinary small program (a calculator is 18
/// controls) must not hit the kernel's table before it starts.
const MAX_CONTROLS: usize = 32;
const TITLE_H: i32 = 46; // the desktop frame's title bar; client starts below it
const HWND: u64 = 0xf10a;
const HDC: u64 = 0xf10d;
pub const GUI_BITMAP_STRIDE: usize = 1600;
const GUI_BITMAP_H: usize = 854; // 900 window - 46 title
/// The one top-level window's honest geometry bounds.  A resize or
/// a maximise never asks for more client pixels than the double
/// buffer above really holds.
const GUI_MIN_W: i32 = 240;
const GUI_MIN_H: i32 = 160;
const GUI_MAX_W: i32 = 1600;
const GUI_MAX_H: i32 = 900;
const WS_MAXIMIZEBOX: u32 = 0x0001_0000;
const WS_MINIMIZEBOX: u32 = 0x0002_0000;
const WS_THICKFRAME: u32 = 0x0004_0000;
const WS_HSCROLL: u32 = 0x0010_0000;
const WS_VSCROLL: u32 = 0x0020_0000;
/// A window's own scroll bar, the same 24 pixels
/// GetSystemMetrics(SM_CXVSCROLL/SM_CYHSCROLL) answers.
pub const GUI_SCROLL_W: i32 = 24;
// Double-buffered client pixels from StretchDIBits (0 = transparent,
// otherwise 0xffRRGGBB).  Paint writes the back buffer and EndPaint
// flips, so the compositor never reads a half-painted image.
// The surfaces themselves are NOT kernel BSS: six full client-sized
// surfaces per program in the image would add some 65 MiB to the
// UEFI allocation and starve the frame allocator the program pools
// come from (measured: usable memory fell to 25 MiB and no EXE slot
// could be built).  Boot allocates each slot's surfaces from frames
// instead (procs::init, after the pools) and hands the addresses
// here; they are supervisor-only, never mapped into ring 3, and
// GetDIBits/SetDIBits are the checked doors.
pub const SURFACE_PIXELS: usize = GUI_BITMAP_STRIDE * GUI_BITMAP_H;
pub const SURFACES_PER_SLOT: usize = 2; // the window double buffer
/// GDI bitmap surfaces are a shared reserve of four, claimed by
/// whichever program creates a bitmap and returned on delete or
/// exit: two programs each holding four full-client bitmaps at
/// once is refused honestly instead of reserving eight surfaces
/// (43 MiB) for a case ordinary programs never reach.
pub const GDI_RESERVE_SURFACES: usize = 4;
const MAX_MEM_DCS: usize = 4;
const MAX_BITMAPS: usize = 4;
static mut GUI_SURFACES: [[usize; 2]; PE_SLOTS] = [[0; 2]; PE_SLOTS];
static mut GDI_SURFACES: [[usize; MAX_BITMAPS]; PE_SLOTS] =
    [[0; MAX_BITMAPS]; PE_SLOTS];
static mut GDI_DEFAULTS: [[[u32; GUI_BITMAP_STRIDE]; MAX_MEM_DCS]; PE_SLOTS] =
    [[[0; GUI_BITMAP_STRIDE]; MAX_MEM_DCS]; PE_SLOTS];
static mut BLIT_SNAPSHOT: usize = 0;
static mut GDI_RESERVE: [usize; GDI_RESERVE_SURFACES] =
    [0; GDI_RESERVE_SURFACES];
static mut GDI_RESERVE_USED: [bool; GDI_RESERVE_SURFACES] =
    [false; GDI_RESERVE_SURFACES];

/// Boot hands one slot its window double buffer (contiguous
/// frames, already zeroed by the caller), the shared GDI bitmap
/// reserve, and the shared blit snapshot.
pub fn init_surfaces(slot: usize, base: u64) {
    let bytes = SURFACE_PIXELS * 4;
    unsafe {
        for i in 0..2 {
            (*ptr::addr_of_mut!(GUI_SURFACES))[slot][i] =
                base as usize + i * bytes;
        }
    }
}
pub fn init_gdi_reserve(base: u64, count: usize) {
    let bytes = SURFACE_PIXELS * 4;
    unsafe {
        for i in 0..count.min(GDI_RESERVE_SURFACES) {
            (*ptr::addr_of_mut!(GDI_RESERVE))[i] =
                base as usize + i * bytes;
        }
    }
}
fn claim_gdi_surface(bitmap_slot: usize) -> bool {
    unsafe {
        let reserve = &*ptr::addr_of!(GDI_RESERVE);
        let used = &mut *ptr::addr_of_mut!(GDI_RESERVE_USED);
        let Some(i) = (0..GDI_RESERVE_SURFACES)
            .find(|&i| reserve[i] != 0 && !used[i])
        else { return false };
        used[i] = true;
        (*ptr::addr_of_mut!(GDI_SURFACES))[active_slot()][bitmap_slot] =
            reserve[i];
        true
    }
}
fn release_gdi_surface(bitmap_slot: usize) {
    unsafe {
        let at = (*ptr::addr_of_mut!(GDI_SURFACES))[active_slot()]
            [bitmap_slot];
        (*ptr::addr_of_mut!(GDI_SURFACES))[active_slot()][bitmap_slot] = 0;
        if at == 0 { return; }
        let reserve = &*ptr::addr_of!(GDI_RESERVE);
        let used = &mut *ptr::addr_of_mut!(GDI_RESERVE_USED);
        if let Some(i) = (0..GDI_RESERVE_SURFACES)
            .find(|&i| reserve[i] == at)
        {
            used[i] = false;
        }
    }
}
pub fn init_blit_snapshot(base: u64) {
    unsafe { *ptr::addr_of_mut!(BLIT_SNAPSHOT) = base as usize };
}
fn surface_slice(at: usize) -> &'static mut [u32] {
    if at == 0 {
        // No surfaces on this machine (boot said so): a shared
        // empty slice would panic the painters, so answer the
        // blit snapshot as scratch.  The window still draws its
        // controls; only its StretchDIBits pixels are lost.
        let blit = unsafe { *ptr::addr_of!(BLIT_SNAPSHOT) };
        if blit == 0 {
            return &mut [];
        }
        return unsafe {
            core::slice::from_raw_parts_mut(blit as *mut u32, SURFACE_PIXELS)
        };
    }
    unsafe { core::slice::from_raw_parts_mut(at as *mut u32, SURFACE_PIXELS) }
}
pub fn gui_bitmap(slot: usize, front: usize) -> &'static [u32] {
    let at = unsafe {
        (*ptr::addr_of!(GUI_SURFACES))[slot.min(PE_SLOTS - 1)][front.min(1)]
    };
    surface_slice(at)
}
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;
const ERROR_CLASS_ALREADY_EXISTS: u32 = 1410;
const ERROR_CLASS_DOES_NOT_EXIST: u32 = 1411;

#[derive(Clone, Copy)]
struct Message {
    hwnd: u64,
    message: u32,
    w: u64,
    l: u64,
    /// Up to two UTF-16 units TranslateMessage owes this key
    /// (the Arabic lam-alef key types two), low unit first.
    ch: u32,
    /// WM_NOTIFY payload past NMHDR (NMLISTVIEW fields), kept with
    /// the queued message so notifications cannot overwrite each
    /// other before GetMessage lays them in the process's page.
    aux: [i32; 7],
    aux_l: u64,
    aux_b: u64,
}
const NO_MESSAGE: Message = Message { hwnd: 0, message: 0, w: 0, l: 0, ch: 0,
    aux: [0; 7], aux_l: 0, aux_b: 0 };

#[derive(Clone, Copy)]
pub struct GuiText {
    pub x: i32,
    pub y: i32,
    pub len: usize,
    pub bytes: [u8; 80],
    /// The DC's colours when the program drew it, as 0xrrggbb.
    pub color: u32,
    pub bk: u32,
    pub opaque: bool,
}
const NO_TEXT: GuiText = GuiText {
    x: 0, y: 0, len: 0, bytes: [0; 80], color: 0xe2ebfc, bk: 0xffffff,
    opaque: false,
};

#[derive(Clone, Copy)]
pub struct GuiControl {
    used: bool,
    generation: u32,
    pub kind: u8,
    pub id: i32,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub text: [u8; 2048],
    pub text_len: usize,
    pub multiline: bool,
    pub caret: usize,
    /// The other end of an EDIT selection; equal to the caret
    /// when nothing is selected.
    pub anchor: usize,
    pub visible: bool,
    pub centered: bool,
    /// Filled in by gui_snapshot from the one focus/pressed handle.
    pub focused: bool,
    pub pressed: bool,
    pub default: bool,
    /// The BUTTON type from the style's low word (0 push, 1 default
    /// push, 2 check, 3 auto check, 4 radio, 7 group box, 9 auto
    /// radio); 0 for every other kind.
    pub button: u8,
    pub checked: bool,
    pub enabled: bool,
    group: bool,
    tabstop: bool,
    /// LISTBOX/COMBOBOX: items joined by \n in `text`, the chosen
    /// index (-1 for none), first row shown, dropdown open, and one
    /// item-data value per item.
    pub sel: i32,
    pub top: usize,
    pub open: bool,
    sorted: bool,
    notify: bool,
    /// Created through a W door: Arabic text and WM_CHAR units.
    pub unicode: bool,
    /// ES_RIGHT / SS_RIGHT: the program asked for right alignment.
    pub rtl: bool,
    item_data: [u64; GUI_MAX_ITEMS],
    /// PROGRESS/TRACKBAR: `sel` is the value; range and steps.
    pub lo: i32,
    pub hi: i32,
    pub line: i32,
    pub page: i32,
    /// STATUS: right edge of each part (client pixels from its own
    /// left), texts joined by \n in `text`.  SPIN: its buddy EDIT
    /// handle (0 for none) and the style flags it really honours.
    pub parts: [i32; 8],
    pub part_count: u8,
    buddy: u64,
    pub spin_flags: u32,
    /// TREEVIEW, one packed record a node in depth-first order:
    /// stable id, parent id, depth, expanded/bold/children-hint.
    /// Labels are the newline-joined `text`, lParams `item_data`.
    tree_meta: [u64; GUI_MAX_ITEMS],
}
const NO_CONTROL: GuiControl = GuiControl {
    used: false, generation: 0, kind: 0, id: 0, x: 0, y: 0, w: 0, h: 0,
    text: [0; 2048], text_len: 0, multiline: false, caret: 0, anchor: 0,
    visible: false, centered: false,
    focused: false, pressed: false, default: false,
    button: 0, checked: false, enabled: true, group: false, tabstop: false,
    sel: -1, top: 0, open: false, sorted: false, notify: false,
    unicode: false, rtl: false,
    item_data: [0; GUI_MAX_ITEMS], lo: 0, hi: 100, line: 1, page: 10,
    parts: [0; 8], part_count: 0, buddy: 0, spin_flags: 0,
    tree_meta: [0; GUI_MAX_ITEMS],
};

#[derive(Clone, Copy)]
pub struct GuiMessageBox {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub caption: [u8; 96],
    pub caption_len: usize,
    pub text: [u8; 192],
    pub text_len: usize,
    pub yesno: bool,
    pub default_no: bool,
    pub pressed: u8, // 0 none, 1 first button, 2 second
}

#[derive(Clone, Copy)]
struct Modal {
    active: bool,
    result: u64,
    pressed: u8,
    yesno: bool,
    default_no: bool,
    caption: [u8; 96],
    caption_len: usize,
    text: [u8; 192],
    text_len: usize,
}
const NO_MODAL: Modal = Modal {
    active: false, result: 0, pressed: 0, yesno: false, default_no: false,
    caption: [0; 96],
    caption_len: 0, text: [0; 192], text_len: 0,
};


// ---- window menus -----------------------------------------------------------
// Flow's own small user32 menus: one menu bar on the one window, a
// popup under a bar item and one submenu beside that popup -- the
// shape ordinary small programs build with CreateMenu,
// CreatePopupMenu and AppendMenuA.  String items, separators,
// checked and radio-checked items, disabled items, a bold default,
// mnemonics after '&' and a shortcut after a tab are real; bitmap,
// owner-drawn, help and break items are refused by name.  The bar
// takes its height out of the client area, as on Windows, so
// GetClientRect, control bounds, painting and clicks all agree.
// A chosen command arrives as WM_COMMAND with no control handle,
// WM_INITMENUPOPUP lets the program set state before the user
// chooses, and an open menu answers arrows, Enter, Esc and its
// mnemonic letters.  Alt/F10 menu activation,
// accelerators and menu resources do not exist yet and are not
// claimed.  Bounds, plainly: 10 menus, 8 bar items, 12 items in a
// popup, 47 printable-ASCII bytes a label.

pub const GUI_MENU_H: i32 = 36;
pub const GUI_MENU_W: i32 = 302;
const MAX_MENUS: usize = 10;
const MAX_MENU_ITEMS: usize = 12;
const MF_GRAYED: u32 = 0x0001;
const MF_DISABLED: u32 = 0x0002;
const MF_CHECKED: u32 = 0x0008;
const MF_POPUP: u32 = 0x0010;
const MF_RADIOCHECK: u32 = 0x0200;
const MF_BYPOSITION: u32 = 0x0400;
const MF_SEPARATOR: u32 = 0x0800;
const MF_DEFAULT: u32 = 0x1000;
const WM_INITMENUPOPUP: u32 = 0x0117;
const ERROR_INVALID_MENU_HANDLE: u32 = 1401;
const ERROR_MENU_ITEM_NOT_FOUND: u32 = 1456;

#[derive(Clone, Copy)]
pub struct GuiMenuItem {
    pub flags: u32,
    pub id: u32,
    pub text: [u8; 96],
    pub len: usize,
    submenu: u64,
    mnemonic: u8,
}
const NO_MENU_ITEM: GuiMenuItem = GuiMenuItem {
    flags: 0, id: 0, text: [0; 96], len: 0, submenu: 0, mnemonic: 0,
};

#[derive(Clone, Copy)]
struct GuiMenu {
    used: bool,
    generation: u32,
    popup: bool,
    items: [GuiMenuItem; MAX_MENU_ITEMS],
    count: usize,
}
const NO_MENU: GuiMenu = GuiMenu {
    used: false, generation: 0, popup: false,
    items: [NO_MENU_ITEM; MAX_MENU_ITEMS], count: 0,
};

fn menu_handle(slot: usize, generation: u32) -> u64 {
    0x000f_4000 + ((generation as u64 & 0xffff) << 8) + (slot as u64 + 1) * 4
}
fn find_menu(gui: &Gui, handle: u64) -> Option<usize> {
    gui.menus.iter().enumerate().position(|(i, m)| {
        m.used && menu_handle(i, m.generation) == handle
    })
}
fn menu_h(gui: &Gui) -> i32 {
    if gui.menu != 0 && find_menu(gui, gui.menu).is_some() { GUI_MENU_H } else { 0 }
}
fn client_w_of(gui: &Gui) -> i32 {
    (gui.w - if window_bar_shown(gui, 1) { GUI_SCROLL_W } else { 0 }).max(0)
}
fn client_h_of(gui: &Gui) -> i32 {
    (gui.h - TITLE_H - menu_h(gui)
        - if window_bar_shown(gui, 0) { GUI_SCROLL_W } else { 0 }).max(0)
}
fn item_enabled(item: &GuiMenuItem) -> bool {
    item.flags & (MF_GRAYED | MF_DISABLED | MF_SEPARATOR) == 0
}
pub fn gui_menu_item_h(item: &GuiMenuItem) -> i32 {
    if item.flags & MF_SEPARATOR != 0 { 13 } else { 32 }
}
fn menu_items_h(items: &[GuiMenuItem]) -> i32 {
    items.iter().map(gui_menu_item_h).sum::<i32>() + 12
}
/// One bar item's rectangle, shared by drawing and hit-testing.
pub fn gui_menu_bar_rect(items: &[GuiMenuItem], at: usize) -> (i32, i32, i32, i32) {
    let mut x = 14;
    for (i, item) in items.iter().enumerate() {
        let label = item.text[..item.len].iter().position(|&b| b == b'\t')
            .unwrap_or(item.len);
        let w = 34 + gui_ui_width(&item.text[..label]);
        if i == at { return (x, 3, w, GUI_MENU_H - 6); }
        x += w + 4;
    }
    (x, 3, 0, GUI_MENU_H - 6)
}
fn popup_rect_for(w: i32, h: i32, bar: &[GuiMenuItem], open: usize,
                  items: &[GuiMenuItem]) -> (i32, i32, i32, i32) {
    let (bx, _, _, _) = gui_menu_bar_rect(bar, open);
    let ph = menu_items_h(items);
    let x = bx.clamp(6, (w - GUI_MENU_W - 6).max(6));
    let y = (GUI_MENU_H + 2).min((h - TITLE_H - ph - 4).max(GUI_MENU_H));
    (x, y, GUI_MENU_W.min(w - 12), ph)
}
fn sub_rect_for(w: i32, h: i32, popup: (i32, i32, i32, i32),
                items: &[GuiMenuItem], at: usize,
                sub: &[GuiMenuItem]) -> (i32, i32, i32, i32) {
    let ph = menu_items_h(sub);
    let mut x = popup.0 + popup.2 - 8;
    if x + GUI_MENU_W > w - 6 { x = (popup.0 - GUI_MENU_W + 8).max(6); }
    let offset: i32 = items[..at.min(items.len())].iter()
        .map(gui_menu_item_h).sum();
    let y = (popup.1 + offset).min((h - TITLE_H - ph - 4).max(GUI_MENU_H));
    (x, y.max(GUI_MENU_H), GUI_MENU_W.min(w - 12), ph)
}
pub fn gui_menu_popup_rect(g: &GuiSnapshot) -> (i32, i32, i32, i32) {
    popup_rect_for(g.w, g.h, &g.menu_bar[..g.menu_bar_count],
                   g.menu_open.max(0) as usize,
                   &g.menu_popup[..g.menu_popup_count])
}
pub fn gui_menu_sub_rect(g: &GuiSnapshot) -> (i32, i32, i32, i32) {
    sub_rect_for(g.w, g.h, gui_menu_popup_rect(g),
                 &g.menu_popup[..g.menu_popup_count],
                 g.menu_sub_open.max(0) as usize,
                 &g.menu_sub[..g.menu_sub_count])
}
fn menu_hit(items: &[GuiMenuItem], rect: (i32, i32, i32, i32),
            x: i32, y: i32) -> Option<usize> {
    if !inside(x, y, rect.0, rect.1, rect.2, rect.3) { return None; }
    let mut top = rect.1 + 6;
    for (i, item) in items.iter().enumerate() {
        let h = gui_menu_item_h(item);
        if y >= top && y < top + h { return Some(i); }
        top += h;
    }
    None
}
fn menu_copy(gui: &Gui, handle: u64) -> ([GuiMenuItem; MAX_MENU_ITEMS], usize) {
    match find_menu(gui, handle) {
        Some(slot) => (gui.menus[slot].items, gui.menus[slot].count),
        None => ([NO_MENU_ITEM; MAX_MENU_ITEMS], 0),
    }
}
fn first_live(items: &[GuiMenuItem]) -> i32 {
    items.iter().position(item_enabled).map(|i| i as i32).unwrap_or(-1)
}
fn close_menus(gui: &mut Gui) {
    if gui.menu_open >= 0 {
        gui.menu_open = -1;
        gui.menu_sub_open = -1;
        gui.menu_hot = -1;
        gui.menu_sub_hot = -1;
        gui.generation += 1;
    }
}
fn menu_command(gui: &mut Gui, id: u32) {
    close_menus(gui);
    enqueue(gui, HWND, WM_COMMAND, (id & 0xffff) as u64, 0, 0);
    serial::write(b"win32 gui: menu command id=");
    serial::num(id as u64);
    serial::write(b", WM_COMMAND queued\n");
}
fn open_bar(gui: &mut Gui, at: usize) {
    let (bar, count) = menu_copy(gui, gui.menu);
    if at >= count { return; }
    let item = bar[at];
    if !item_enabled(&item) { return; }
    if item.flags & MF_POPUP == 0 {
        menu_command(gui, item.id);
        return;
    }
    gui.menu_open = at as i32;
    gui.menu_sub_open = -1;
    gui.menu_sub_hot = -1;
    let (items, n) = menu_copy(gui, item.submenu);
    gui.menu_hot = first_live(&items[..n]);
    gui.generation += 1;
    enqueue(gui, HWND, WM_INITMENUPOPUP, item.submenu, at as u64, 0);
    serial::write(b"win32 gui: menu '");
    serial::write(&item.text[..item.len]);
    serial::write(b"' open\n");
}
/// True when the click belonged to the menu bar or an open menu.
/// Coordinates are below the title bar, before the client offset.
fn menu_click(gui: &mut Gui, x: i32, y: i32) -> bool {
    if menu_h(gui) == 0 { return false; }
    let (bar, bar_count) = menu_copy(gui, gui.menu);
    if y < GUI_MENU_H {
        for i in 0..bar_count {
            let (rx, ry, rw, rh) = gui_menu_bar_rect(&bar[..bar_count], i);
            if inside(x, y, rx, ry, rw, rh) {
                if gui.menu_open == i as i32 { close_menus(gui); }
                else { open_bar(gui, i); }
                return true;
            }
        }
        close_menus(gui);
        return true;
    }
    if gui.menu_open < 0 { return false; }
    let open = gui.menu_open as usize;
    if open >= bar_count { close_menus(gui); return true; }
    let (items, n) = menu_copy(gui, bar[open].submenu);
    let rect = popup_rect_for(gui.w, gui.h, &bar[..bar_count], open, &items[..n]);
    if gui.menu_sub_open >= 0 {
        let at = gui.menu_sub_open as usize;
        if at < n {
            let (sub, sn) = menu_copy(gui, items[at].submenu);
            let srect = sub_rect_for(gui.w, gui.h, rect, &items[..n], at, &sub[..sn]);
            if let Some(i) = menu_hit(&sub[..sn], srect, x, y) {
                if item_enabled(&sub[i]) { menu_command(gui, sub[i].id); }
                return true;
            }
            if inside(x, y, srect.0, srect.1, srect.2, srect.3) { return true; }
        }
    }
    if let Some(i) = menu_hit(&items[..n], rect, x, y) {
        let item = items[i];
        if item_enabled(&item) {
            gui.menu_hot = i as i32;
            if item.flags & MF_POPUP != 0 {
                gui.menu_sub_open = i as i32;
                let (sub, sn) = menu_copy(gui, item.submenu);
                gui.menu_sub_hot = first_live(&sub[..sn]);
                gui.generation += 1;
                enqueue(gui, HWND, WM_INITMENUPOPUP, item.submenu, i as u64, 0);
                serial::write(b"win32 gui: submenu '");
                serial::write(&item.text[..item.len]);
                serial::write(b"' open\n");
            } else {
                menu_command(gui, item.id);
            }
        }
        return true;
    }
    if inside(x, y, rect.0, rect.1, rect.2, rect.3) { return true; }
    close_menus(gui); // a click elsewhere only closes, as menus do
    true
}
fn menu_step(items: &[GuiMenuItem], hot: i32, by: i32) -> i32 {
    if items.is_empty() { return -1; }
    let mut at = hot;
    for _ in 0..items.len() {
        at = (at + by).rem_euclid(items.len() as i32);
        if item_enabled(&items[at as usize]) { return at; }
    }
    hot
}
/// Keys while a menu is open: arrows, Enter, Esc and mnemonics.
fn menu_key(gui: &mut Gui, key: u8) -> bool {
    if gui.menu_open < 0 { return false; }
    let (bar, bar_count) = menu_copy(gui, gui.menu);
    let open = gui.menu_open as usize;
    if open >= bar_count { close_menus(gui); return true; }
    let (items, n) = menu_copy(gui, bar[open].submenu);
    let sub_at = gui.menu_sub_open;
    let (sub, sn) = if sub_at >= 0 && (sub_at as usize) < n {
        menu_copy(gui, items[sub_at as usize].submenu)
    } else { ([NO_MENU_ITEM; MAX_MENU_ITEMS], 0) };
    match key {
        27 => {
            if sub_at >= 0 {
                gui.menu_sub_open = -1;
                gui.menu_sub_hot = -1;
                gui.generation += 1;
            } else { close_menus(gui); }
        }
        0x81 | 0x82 => { // up / down
            let by = if key == 0x81 { -1 } else { 1 };
            if sub_at >= 0 { gui.menu_sub_hot = menu_step(&sub[..sn], gui.menu_sub_hot, by); }
            else { gui.menu_hot = menu_step(&items[..n], gui.menu_hot, by); }
            gui.generation += 1;
        }
        0x83 => { // left: out of a submenu, else the bar item before
            if sub_at >= 0 {
                gui.menu_sub_open = -1;
                gui.menu_sub_hot = -1;
                gui.generation += 1;
            } else if bar_count > 0 {
                let mut at = open;
                for _ in 0..bar_count {
                    at = (at + bar_count - 1) % bar_count;
                    if item_enabled(&bar[at]) && bar[at].flags & MF_POPUP != 0 { break; }
                }
                open_bar(gui, at);
            }
        }
        0x84 => { // right: into a submenu, else the next bar item
            let hot = gui.menu_hot;
            if sub_at < 0 && hot >= 0 && (hot as usize) < n
                && items[hot as usize].flags & MF_POPUP != 0
            {
                gui.menu_sub_open = hot;
                let (s, c) = menu_copy(gui, items[hot as usize].submenu);
                gui.menu_sub_hot = first_live(&s[..c]);
                gui.generation += 1;
                enqueue(gui, HWND, WM_INITMENUPOPUP,
                        items[hot as usize].submenu, hot as u64, 0);
            } else if bar_count > 0 {
                let mut at = open;
                for _ in 0..bar_count {
                    at = (at + 1) % bar_count;
                    if item_enabled(&bar[at]) && bar[at].flags & MF_POPUP != 0 { break; }
                }
                open_bar(gui, at);
            }
        }
        10 => { // Enter chooses the lit item
            if sub_at >= 0 {
                let hot = gui.menu_sub_hot;
                if hot >= 0 && (hot as usize) < sn && item_enabled(&sub[hot as usize]) {
                    menu_command(gui, sub[hot as usize].id);
                }
            } else {
                let hot = gui.menu_hot;
                if hot >= 0 && (hot as usize) < n && item_enabled(&items[hot as usize]) {
                    let item = items[hot as usize];
                    if item.flags & MF_POPUP != 0 {
                        gui.menu_sub_open = hot;
                        let (s, c) = menu_copy(gui, item.submenu);
                        gui.menu_sub_hot = first_live(&s[..c]);
                        gui.generation += 1;
                        enqueue(gui, HWND, WM_INITMENUPOPUP, item.submenu,
                                hot as u64, 0);
                    } else { menu_command(gui, item.id); }
                }
            }
        }
        _ if key.is_ascii_alphanumeric() => {
            let want = key.to_ascii_lowercase();
            if sub_at >= 0 {
                if let Some(item) = sub[..sn].iter()
                    .find(|i| i.mnemonic == want && item_enabled(i))
                {
                    let id = item.id;
                    menu_command(gui, id);
                }
            } else if let Some((i, item)) = items[..n].iter().enumerate()
                .find(|(_, i)| i.mnemonic == want && item_enabled(i))
            {
                let item = *item;
                if item.flags & MF_POPUP != 0 {
                    gui.menu_hot = i as i32;
                    gui.menu_sub_open = i as i32;
                    let (s, c) = menu_copy(gui, item.submenu);
                    gui.menu_sub_hot = first_live(&s[..c]);
                    gui.generation += 1;
                    enqueue(gui, HWND, WM_INITMENUPOPUP, item.submenu,
                            i as u64, 0);
                } else { menu_command(gui, item.id); }
            }
        }
        _ => {}
    }
    true
}


/// A TrackPopupMenu context menu: one flat popup of the program's
/// own, in screen coordinates, clamped on screen.  It blocks the
/// way MessageBoxA does -- the trampoline yields in ring 3 -- so
/// the desktop keeps collecting the click or key that answers it.
/// Submenus in a tracked popup are refused by name for now.
fn context_rect_for(gui: &Gui, items: &[GuiMenuItem]) -> (i32, i32, i32, i32) {
    (gui.context_at.0, gui.context_at.1, GUI_MENU_W, menu_items_h(items))
}
fn finish_context(gui: &mut Gui, id: u32) {
    drop_clear(gui);
    gui.context_done = true;
    gui.context_result = id;
    gui.generation += 1;
    serial::write(b"win32 gui: context menu ");
    if id == 0 { serial::write(b"dismissed\n"); }
    else { serial::write(b"chose id="); serial::num(id as u64); serial::write(b"\n"); }
}
pub fn gui_context_active(slot: usize) -> bool { set_active(slot);
    let g = &state().gui;
    g.exists && g.visible && g.context_menu != 0 && !g.context_done
}
/// Screen point: a live row chooses, a disabled row or the box
/// itself does nothing, anywhere else dismisses and is swallowed.
pub fn gui_context_click(slot: usize, x: i32, y: i32) { set_active(slot);
    let g = &mut state().gui;
    if g.context_menu == 0 || g.context_done { return; }
    let (items, n) = menu_copy(g, g.context_menu);
    let rect = context_rect_for(g, &items[..n]);
    match menu_hit(&items[..n], rect, x, y) {
        Some(i) if item_enabled(&items[i]) => finish_context(g, items[i].id),
        _ if inside(x, y, rect.0, rect.1, rect.2, rect.3) => {}
        _ => finish_context(g, 0),
    }
}
pub fn gui_context_hover(slot: usize, x: i32, y: i32) { set_active(slot);
    let g = &mut state().gui;
    if g.context_menu == 0 || g.context_done { return; }
    let (items, n) = menu_copy(g, g.context_menu);
    let rect = context_rect_for(g, &items[..n]);
    let hot = menu_hit(&items[..n], rect, x, y)
        .filter(|&i| item_enabled(&items[i])).map_or(-1, |i| i as i32);
    if hot != g.context_hot { g.context_hot = hot; g.generation += 1; }
}
fn context_key(gui: &mut Gui, key: u8) -> bool {
    if gui.context_menu == 0 || gui.context_done { return false; }
    let (items, n) = menu_copy(gui, gui.context_menu);
    match key {
        27 => finish_context(gui, 0),
        0x81 | 0x82 => {
            let by = if key == 0x81 { -1 } else { 1 };
            gui.context_hot = if gui.context_hot < 0 {
                if by > 0 { first_live(&items[..n]) }
                else { items[..n].iter().rposition(item_enabled).map_or(-1, |i| i as i32) }
            } else { menu_step(&items[..n], gui.context_hot, by) };
            gui.generation += 1;
        }
        10 => {
            let hot = gui.context_hot;
            if hot >= 0 && (hot as usize) < n && item_enabled(&items[hot as usize]) {
                finish_context(gui, items[hot as usize].id);
            }
        }
        _ if key.is_ascii_alphanumeric() => {
            if let Some(item) = items[..n].iter()
                .find(|i| i.mnemonic == key.to_ascii_lowercase() && item_enabled(i))
            { let id = item.id; finish_context(gui, id); }
        }
        _ => {}
    }
    true
}

fn menu_item_at(menu: &GuiMenu, ident: u32, by_position: bool) -> Option<usize> {
    if by_position {
        ((ident as usize) < menu.count).then_some(ident as usize)
    } else {
        menu.items[..menu.count].iter().position(|i| {
            i.flags & (MF_POPUP | MF_SEPARATOR) == 0 && i.id == ident
        })
    }
}
fn submenu_used(gui: &Gui, handle: u64) -> bool {
    gui.menus.iter().any(|m| m.used
        && m.items[..m.count].iter().any(|i| i.submenu == handle))
}
fn destroy_menu_tree(gui: &mut Gui, slot: usize) {
    let menu = gui.menus[slot];
    gui.menus[slot] = NO_MENU;
    for item in &menu.items[..menu.count] {
        if item.submenu != 0 {
            if let Some(child) = find_menu(gui, item.submenu) {
                destroy_menu_tree(gui, child);
            }
        }
    }
}
/// One checked menu item from the caller's flags, id and label.
/// The label is stored as shown: the mnemonic '&' is taken out
/// (a doubled one stays one ampersand), one tab may separate a
/// shortcut, and everything else is printable ASCII.
fn make_menu_item(process: usize, gui: &Gui, parent: usize, flags: u32,
                  ident: u64, text_at: u64, wide: bool)
    -> Result<GuiMenuItem, u32> {
    const ALLOWED: u32 = MF_GRAYED | MF_DISABLED | MF_CHECKED | MF_POPUP
        | MF_RADIOCHECK | MF_SEPARATOR | MF_DEFAULT;
    if flags & !ALLOWED != 0 { return Err(ERROR_NOT_SUPPORTED); }
    if flags & MF_SEPARATOR != 0 {
        if flags & (MF_POPUP | MF_CHECKED | MF_RADIOCHECK) != 0 || !gui.menus[parent].popup {
            return Err(ERROR_INVALID_PARAMETER);
        }
        return Ok(GuiMenuItem { flags: MF_SEPARATOR, ..NO_MENU_ITEM });
    }
    let mut raw = [0u8; 112];
    let n = if wide {
        user_wide_utf8(process, text_at, &mut raw, false, true)?
    } else {
        user_string(process, text_at, &mut raw[..56]).ok_or(ERROR_NOACCESS)?
    };
    let (mut text, mut len, mut mnemonic, mut tabs) = ([0u8; 96], 0, 0u8, 0);
    let mut i = 0;
    while i < n {
        let b = raw[i];
        i += 1;
        if b == b'&' && i < n {
            if raw[i] == b'&' { i += 1; }
            else if raw[i].is_ascii_alphanumeric() && mnemonic == 0 {
                mnemonic = raw[i].to_ascii_lowercase();
                continue;
            } else { return Err(ERROR_INVALID_PARAMETER); }
            if len >= 95 { return Err(ERROR_INVALID_PARAMETER); }
            text[len] = b'&';
            len += 1;
            continue;
        }
        if b == b'\t' { tabs += 1; }
        else if !wide && !(0x20..0x7f).contains(&b) { return Err(ERROR_INVALID_PARAMETER); }
        if len >= 95 { return Err(ERROR_INVALID_PARAMETER); }
        text[len] = b;
        len += 1;
    }
    if len == 0 || tabs > 1 || text[0] == b'\t' || text[len - 1] == b'\t' {
        return Err(ERROR_INVALID_PARAMETER);
    }
    if flags & MF_POPUP != 0 {
        // A popup of the program's own, not already hung anywhere,
        // and never deeper than bar, popup, submenu: a popup that
        // itself holds popups may only hang on the bar.
        let child = find_menu(gui, ident).ok_or(ERROR_INVALID_MENU_HANDLE)?;
        let child_menu = gui.menus[child];
        if !child_menu.popup || child == parent || submenu_used(gui, ident)
            || (gui.menus[parent].popup && child_menu.items[..child_menu.count]
                .iter().any(|i| i.flags & MF_POPUP != 0))
            || flags & (MF_CHECKED | MF_RADIOCHECK) != 0
        {
            return Err(ERROR_INVALID_PARAMETER);
        }
        Ok(GuiMenuItem { flags, id: 0, text, len, submenu: ident, mnemonic })
    } else {
        let id = ident as u32;
        if ident != id as u64 || !(1..=65535).contains(&id) {
            return Err(ERROR_INVALID_PARAMETER);
        }
        Ok(GuiMenuItem { flags, id, text, len, submenu: 0, mnemonic })
    }
}

fn menu_call(process: usize, state: &mut State, operation: u64,
             a: &[u64; 16]) -> u64 {
    let gui = &mut state.gui;
    match operation {
        182 | 183 => { // CreateMenu / CreatePopupMenu
            let Some(slot) = gui.menus.iter().position(|m| !m.used) else {
                return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
            };
            let generation = gui.next_menu_generation;
            gui.next_menu_generation = gui.next_menu_generation.wrapping_add(1).max(1);
            gui.menus[slot] = GuiMenu {
                used: true, generation, popup: operation == 183,
                items: [NO_MENU_ITEM; MAX_MENU_ITEMS], count: 0,
            };
            state.last_error = 0;
            menu_handle(slot, generation)
        }
        200 => { // IsMenu
            let yes = find_menu(gui, a[0]).is_some();
            state.last_error = 0;
            yes as u64
        }
        279 => { // TrackPopupMenu(menu, flags, x, y, 0, hwnd, NULL)
            if gui.context_done {
                let (id, flags) = (gui.context_result, gui.context_flags);
                gui.context_menu = 0; gui.context_done = false;
                gui.context_result = 0; gui.context_hot = -1;
                if id != 0 && flags & 0x0180 == 0 { // neither RETURNCMD nor NONOTIFY
                    enqueue(gui, HWND, WM_COMMAND, (id & 0xffff) as u64, 0, 0);
                }
                state.last_error = 0;
                return if flags & 0x0100 != 0 { id as u64 } else { 1 };
            }
            if gui.context_menu != 0 { return MESSAGE_BOX_WAIT; }
            let Some(slot) = find_menu(gui, a[0]) else {
                return fail(state, ERROR_INVALID_MENU_HANDLE, 0);
            };
            let menu = gui.menus[slot];
            let flags = a[1] as u32;
            // Buttons, both alignments, NONOTIFY and RETURNCMD are
            // real; animation, recursion and layout flags are not.
            if flags & !0x01be != 0 || a[6] != 0 {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            if !gui.exists || !gui.visible || gui.minimized || a[5] != HWND
                || a[4] != 0 || !menu.popup || menu.count == 0
                || gui.modal.active || gui.dialog.active || gui.color.active || gui.font.active
                || (flags & 0x000c) == 0x000c || (flags & 0x0030) == 0x0030
            {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            if menu.items[..menu.count].iter().any(|i| i.flags & MF_POPUP != 0) {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            close_menus(gui);
            let (sw, sh) = gpu::screen_size();
            let (w, h) = (GUI_MENU_W, menu_items_h(&menu.items[..menu.count]));
            let (px, py) = (a[2] as u32 as i32, a[3] as u32 as i32);
            let x = if flags & 0x0008 != 0 { px - w }
                else if flags & 0x0004 != 0 { px - w / 2 } else { px };
            let y = if flags & 0x0020 != 0 { py - h }
                else if flags & 0x0010 != 0 { py - h / 2 } else { py };
            gui.context_at = (x.clamp(4, (sw as i32 - w - 4).max(4)),
                              y.clamp(4, (sh as i32 - h - 4).max(4)));
            gui.context_menu = a[0];
            gui.context_flags = flags;
            gui.context_hot = -1;
            gui.capture = false; gui.buttons_down = 0; gui.pressed = 0;
            gui.generation += 1;
            serial::write(b"win32 gui: context menu up items=");
            serial::num(menu.count as u64); serial::write(b"\n");
            MESSAGE_BOX_WAIT
        }
        184 | 185 | 262 | 263 => { // AppendMenu/InsertMenu, A or W
            let Some(slot) = find_menu(gui, a[0]) else {
                return fail(state, ERROR_INVALID_MENU_HANDLE, 0);
            };
            let append = matches!(operation, 184 | 262);
            let (flags, ident, text_at) = if append {
                (a[1] as u32, a[2], a[3])
            } else { (a[2] as u32, a[3], a[4]) };
            let menu = gui.menus[slot];
            let limit = if menu.popup { MAX_MENU_ITEMS } else { 8 };
            if menu.count >= limit {
                return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
            }
            let at = if append { menu.count } else {
                let want = a[1] as u32;
                if flags & MF_BYPOSITION != 0 {
                    if want as usize > menu.count && want != u32::MAX {
                        return fail(state, ERROR_INVALID_PARAMETER, 0);
                    }
                    (want as usize).min(menu.count)
                } else {
                    match menu_item_at(&menu, want, false) {
                        Some(i) => i,
                        None => return fail(state, ERROR_MENU_ITEM_NOT_FOUND, 0),
                    }
                }
            };
            let item = match make_menu_item(process, gui, slot,
                                            flags & !MF_BYPOSITION, ident, text_at,
                                            operation >= 262) {
                Ok(item) => item,
                Err(why) => return fail(state, why, 0),
            };
            let menu = &mut gui.menus[slot];
            menu.items.copy_within(at..menu.count, at + 1);
            menu.items[at] = item;
            menu.count += 1;
            gui.generation += 1;
            state.last_error = 0; 1
        }
        198 | 265 => { // ModifyMenuA/W(menu, ident, flags, new id, text)
            let Some(slot) = find_menu(gui, a[0]) else {
                return fail(state, ERROR_INVALID_MENU_HANDLE, 0);
            };
            let flags = a[2] as u32;
            let Some(at) = menu_item_at(&gui.menus[slot], a[1] as u32,
                                        flags & MF_BYPOSITION != 0) else {
                return fail(state, ERROR_MENU_ITEM_NOT_FOUND, 0);
            };
            // The old submenu, if any, is unhung first so the new
            // item may hang it again; a refusal puts it back whole.
            let old = gui.menus[slot].items[at];
            gui.menus[slot].items[at] = NO_MENU_ITEM;
            match make_menu_item(process, gui, slot, flags & !MF_BYPOSITION,
                                 a[3], a[4], operation == 265) {
                Ok(item) => {
                    gui.menus[slot].items[at] = item;
                    gui.generation += 1;
                    state.last_error = 0; 1
                }
                Err(why) => {
                    gui.menus[slot].items[at] = old;
                    fail(state, why, 0)
                }
            }
        }
        186 | 201 => { // DeleteMenu destroys a submenu, RemoveMenu keeps it
            let Some(slot) = find_menu(gui, a[0]) else {
                return fail(state, ERROR_INVALID_MENU_HANDLE, 0);
            };
            let Some(at) = menu_item_at(&gui.menus[slot], a[1] as u32,
                                        a[2] as u32 & MF_BYPOSITION != 0) else {
                return fail(state, ERROR_MENU_ITEM_NOT_FOUND, 0);
            };
            let item = gui.menus[slot].items[at];
            let menu = &mut gui.menus[slot];
            menu.items.copy_within(at + 1..menu.count, at);
            menu.count -= 1;
            menu.items[menu.count] = NO_MENU_ITEM;
            if operation == 186 && item.submenu != 0 {
                if let Some(child) = find_menu(gui, item.submenu) {
                    destroy_menu_tree(gui, child);
                }
            }
            close_menus(gui);
            gui.generation += 1;
            state.last_error = 0; 1
        }
        187 => { // DestroyMenu: not the bar in use, not hung anywhere
            let Some(slot) = find_menu(gui, a[0]) else {
                return fail(state, ERROR_INVALID_MENU_HANDLE, 0);
            };
            if gui.menu == a[0] || submenu_used(gui, a[0]) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            destroy_menu_tree(gui, slot);
            state.last_error = 0; 1
        }
        188 => { // SetMenu(hwnd, menu or NULL)
            if !gui.exists || a[0] != HWND {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            if a[1] != 0 {
                let Some(slot) = find_menu(gui, a[1]) else {
                    return fail(state, ERROR_INVALID_MENU_HANDLE, 0);
                };
                let menu = gui.menus[slot];
                let (last, _, last_w, _) = if menu.count > 0 {
                    gui_menu_bar_rect(&menu.items[..menu.count], menu.count - 1)
                } else { (0, 0, 0, 0) };
                if menu.popup || last + last_w > gui.w - 8 {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                }
                // The bar takes client height; a control that would
                // fall out of the window refuses the whole change.
                let room = gui.h - TITLE_H - GUI_MENU_H
                    - if window_bar_shown(gui, 0) { GUI_SCROLL_W } else { 0 };
                if gui.controls.iter().any(|c| c.used && c.y + c.h > room) {
                    return fail(state, ERROR_NOT_SUPPORTED, 0);
                }
            }
            close_menus(gui);
            gui.menu = a[1];
            gui.bitmap_h = client_h_of(gui);
            gui.generation += 1;
            if gui.visible { enqueue(gui, HWND, WM_PAINT, 0, 0, 0); }
            serial::write(b"win32 gui: SetMenu ");
            serial::write(if a[1] == 0 { b"none\n".as_slice() } else { b"bar up\n" });
            state.last_error = 0; 1
        }
        189 => { // GetMenu
            if !gui.exists || a[0] != HWND {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            state.last_error = 0; gui.menu
        }
        199 => { // DrawMenuBar
            if !gui.exists || a[0] != HWND {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            gui.generation += 1;
            state.last_error = 0; 1
        }
        190 => { // GetSubMenu(menu, position)
            let Some(slot) = find_menu(gui, a[0]) else {
                return fail(state, ERROR_INVALID_MENU_HANDLE, 0);
            };
            let menu = gui.menus[slot];
            match menu.items.get(a[1] as u32 as usize)
                .filter(|_| (a[1] as u32 as usize) < menu.count)
            {
                Some(item) if item.submenu != 0 => {
                    state.last_error = 0; item.submenu
                }
                _ => fail(state, ERROR_MENU_ITEM_NOT_FOUND, 0),
            }
        }
        191 => { // GetMenuItemCount
            match find_menu(gui, a[0]) {
                Some(slot) => { state.last_error = 0; gui.menus[slot].count as u64 }
                None => fail(state, ERROR_INVALID_MENU_HANDLE, u64::MAX),
            }
        }
        192 => { // GetMenuItemID(menu, position): -1 popup, 0 separator
            let Some(slot) = find_menu(gui, a[0]) else {
                return fail(state, ERROR_INVALID_MENU_HANDLE, u64::MAX);
            };
            let menu = gui.menus[slot];
            let at = a[1] as u32 as usize;
            if at >= menu.count {
                return fail(state, ERROR_MENU_ITEM_NOT_FOUND, u64::MAX);
            }
            state.last_error = 0;
            let item = menu.items[at];
            if item.flags & MF_POPUP != 0 { u64::MAX } else { item.id as u64 }
        }
        193 | 264 => { // GetMenuStringA/W(menu, ident, buffer, max, flags)
            let Some(slot) = find_menu(gui, a[0]) else {
                return fail(state, ERROR_INVALID_MENU_HANDLE, 0);
            };
            let Some(at) = menu_item_at(&gui.menus[slot], a[1] as u32,
                                        a[4] as u32 & MF_BYPOSITION != 0) else {
                return fail(state, ERROR_MENU_ITEM_NOT_FOUND, 0);
            };
            let item = gui.menus[slot].items[at];
            let max = a[3] as u32 as i32;
            if max <= 0 { return fail(state, ERROR_INVALID_PARAMETER, 0); }
            if operation == 264 {
                let Some(n) = put_wide(process, a[2], &item.text[..item.len],
                                       max as usize) else {
                    return fail(state, ERROR_NOACCESS, 0);
                };
                state.last_error = 0;
                return n as u64;
            }
            if gui_has_arabic(&item.text[..item.len]) {
                return fail(state, ERROR_NO_UNICODE_TRANSLATION, 0);
            }
            let copied = item.len.min(max as usize - 1);
            let mut out = [0u8; 97];
            out[..copied].copy_from_slice(&item.text[..copied]);
            if !copy_to_user(process, a[2], &out[..copied + 1]) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            state.last_error = 0; copied as u64
        }
        194 => { // GetMenuState(menu, ident, flags)
            let Some(slot) = find_menu(gui, a[0]) else {
                return fail(state, ERROR_INVALID_MENU_HANDLE, u64::MAX);
            };
            let Some(at) = menu_item_at(&gui.menus[slot], a[1] as u32,
                                        a[2] as u32 & MF_BYPOSITION != 0) else {
                return fail(state, ERROR_MENU_ITEM_NOT_FOUND, u64::MAX);
            };
            let item = gui.menus[slot].items[at];
            state.last_error = 0;
            if item.flags & MF_POPUP != 0 {
                // As Windows: flags low, the popup's count above.
                let (_, n) = menu_copy(gui, item.submenu);
                (item.flags & 0xff) as u64 | (n as u64) << 8
            } else { item.flags as u64 }
        }
        195 | 196 => { // EnableMenuItem / CheckMenuItem -> previous
            let Some(slot) = find_menu(gui, a[0]) else {
                return fail(state, ERROR_INVALID_MENU_HANDLE, u64::MAX);
            };
            let flags = a[2] as u32;
            let Some(at) = menu_item_at(&gui.menus[slot], a[1] as u32,
                                        flags & MF_BYPOSITION != 0) else {
                return fail(state, ERROR_MENU_ITEM_NOT_FOUND, u64::MAX);
            };
            let item = &mut gui.menus[slot].items[at];
            if item.flags & MF_SEPARATOR != 0 {
                return fail(state, ERROR_INVALID_PARAMETER, u64::MAX);
            }
            let was = if operation == 195 {
                let was = item.flags & (MF_GRAYED | MF_DISABLED);
                item.flags = item.flags & !(MF_GRAYED | MF_DISABLED)
                    | flags & (MF_GRAYED | MF_DISABLED);
                was
            } else {
                let was = item.flags & MF_CHECKED;
                item.flags = item.flags & !MF_CHECKED | flags & MF_CHECKED;
                was
            };
            gui.generation += 1;
            state.last_error = 0; was as u64
        }
        197 => { // CheckMenuRadioItem(menu, first, last, check, flags)
            let Some(slot) = find_menu(gui, a[0]) else {
                return fail(state, ERROR_INVALID_MENU_HANDLE, 0);
            };
            let by_position = a[4] as u32 & MF_BYPOSITION != 0;
            let menu = gui.menus[slot];
            let (Some(first), Some(last), Some(check)) = (
                menu_item_at(&menu, a[1] as u32, by_position),
                menu_item_at(&menu, a[2] as u32, by_position),
                menu_item_at(&menu, a[3] as u32, by_position),
            ) else {
                return fail(state, ERROR_MENU_ITEM_NOT_FOUND, 0);
            };
            if !(first <= check && check <= last) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            for i in first..=last {
                let item = &mut gui.menus[slot].items[i];
                if item.flags & (MF_POPUP | MF_SEPARATOR) == 0 {
                    item.flags |= MF_RADIOCHECK;
                    if i == check { item.flags |= MF_CHECKED; }
                    else { item.flags &= !MF_CHECKED; }
                }
            }
            gui.generation += 1;
            state.last_error = 0; 1
        }
        _ => fail(state, ERROR_NOT_SUPPORTED, 0),
    }
}


// ---- the common file dialog -------------------------------------------------
// GetOpenFileNameA and GetSaveFileNameA, Flow's own: one modal
// dialog over the program's window, listing the real FLOWDATA
// folder it is in -- folders first, then the files the chosen
// filter really matches -- with folder navigation, an Up button,
// filter choice, a typed name, keyboard and wheel, and an
// overwrite prompt when the program asked for one.  The answer is
// the ordinary C:\ path in the program's own OPENFILENAMEA buffer,
// with the filter index and file/extension offsets set.  Cancel is
// cancel: nothing is written.  Plain bounds: one file, no
// multi-select, hooks, templates, places bar, search or Unicode,
// at most 64 shown entries and four filters, paths inside
// FLOWDATA, and the account verifier and Mozilla roots folder are
// never offered.  Modal the MessageBoxA way: the trampoline yields
// in ring 3, the kernel never blocks.

#[derive(Clone, Copy)]
pub struct GuiDialogEntry {
    pub name: [u8; 128],
    pub len: usize,
    pub size: u32,
    pub directory: bool,
}
const NO_DIALOG_ENTRY: GuiDialogEntry = GuiDialogEntry {
    name: [0; 128], len: 0, size: 0, directory: false,
};
#[derive(Clone, Copy)]
pub struct GuiDialogFilter {
    pub label: [u8; 32],
    pub label_len: usize,
    pattern: [u8; 40],
    pattern_len: usize,
}
const NO_DIALOG_FILTER: GuiDialogFilter = GuiDialogFilter {
    label: [0; 32], label_len: 0, pattern: [0; 40], pattern_len: 0,
};
#[derive(Clone, Copy)]
pub struct GuiFileDialog {
    pub save: bool,
    pub title: [u8; 96],
    pub title_len: usize,
    pub path: [u8; PATH_MAX],
    pub path_len: usize,
    pub entries: [GuiDialogEntry; 64],
    pub count: usize,
    pub sel: i32,
    pub top: usize,
    pub name: [u8; 128],
    pub name_len: usize,
    pub filters: [GuiDialogFilter; 4],
    pub filter_count: usize,
    pub filter: usize,
    pub error: [u8; 56],
    pub error_len: usize,
    pub overwrite: bool,
    pub truncated: bool,
    active: bool,
    result: u8, // 0 waiting, 1 chosen, 2 cancelled
    flags: u32,
    defext: [u8; 8],
    defext_len: usize,
    ofn: u64,
}
const NO_DIALOG: GuiFileDialog = GuiFileDialog {
    save: false, title: [0; 96], title_len: 0, path: [0; PATH_MAX], path_len: 0,
    entries: [NO_DIALOG_ENTRY; 64], count: 0, sel: -1, top: 0,
    name: [0; 128], name_len: 0, filters: [NO_DIALOG_FILTER; 4],
    filter_count: 0, filter: 0, error: [0; 56], error_len: 0,
    overwrite: false, truncated: false, active: false, result: 0,
    flags: 0, defext: [0; 8], defext_len: 0, ofn: 0,
};

fn dialog_rect_for(w: i32, client_h: i32) -> (i32, i32, i32, i32) {
    let dw = (w - 32).clamp(280, 560);
    let dh = (client_h - 24).clamp(260, 440);
    ((w - dw) / 2, (client_h - dh) / 2, dw, dh)
}
pub fn gui_dialog_rect(g: &GuiSnapshot) -> (i32, i32, i32, i32) {
    dialog_rect_for(g.client_w, g.client_h)
}
/// List, name field, filter, cancel and confirm, one geometry for
/// drawing and hit-testing.
pub fn gui_dialog_parts(r: (i32, i32, i32, i32))
    -> [(i32, i32, i32, i32); 6]
{
    let (x, y, w, h) = r;
    [
        (x + 18, y + 88, w - 36, h - 216),          // list
        (x + 18, y + h - 96, w - 36, 38),           // name
        (x + 18, y + h - 50, 210, 36),              // filter
        (x + w - 250, y + h - 50, 108, 36),         // cancel
        (x + w - 130, y + h - 50, 112, 36),         // confirm
        (x + w - 104, y + 46, 86, 34),              // up
    ]
}
pub const GUI_DIALOG_ROW: i32 = 30;
fn dialog_rows(r: (i32, i32, i32, i32)) -> usize {
    ((gui_dialog_parts(r)[0].3 - 8) / GUI_DIALOG_ROW).max(1) as usize
}
fn dialog_error(d: &mut GuiFileDialog, why: &[u8]) {
    d.error = [0; 56];
    d.error_len = why.len().min(55);
    d.error[..d.error_len].copy_from_slice(&why[..d.error_len]);
}
fn dialog_relist(d: &mut GuiFileDialog) {
    // Static scratch, not stack: a syscall kernel stack is 32 KiB
    // and 128 directory entries would go straight through its
    // guard.  One CPU and serialised calls make this safe.
    static mut LISTED: [storage::FileInfo; storage::MAX_LISTED] =
        [storage::NO_FILE; storage::MAX_LISTED];
    let listed = unsafe { &mut *ptr::addr_of_mut!(LISTED) };
    let (n, cut) = storage::list_dir_limited(&d.path[..d.path_len], listed);
    let pattern = if d.filter_count > 0 {
        let f = d.filters[d.filter.min(d.filter_count - 1)];
        (f.pattern, f.pattern_len)
    } else { ([0; 40], 0) };
    d.count = 0;
    d.truncated = cut;
    d.sel = -1;
    d.top = 0;
    // Folders first, then files, each by name: the order a person
    // scans, not the order FAT happened to store.
    for pass in 0..2 {
        let mut at = [0usize; storage::MAX_LISTED];
        let mut m = 0;
        for i in 0..n {
            let e = &listed[i];
            let name = &e.name[..e.name_len];
            if d.path_len == 0 && name.eq_ignore_ascii_case(b"FLOWCA") { continue; }
            if e.directory != (pass == 0) { continue; }
            if !e.directory && pattern.1 > 0
                && !pattern.0[..pattern.1].split(|&b| b == b';')
                    .any(|p| wildcard(p, name))
            {
                continue;
            }
            at[m] = i;
            m += 1;
        }
        for i in 1..m {
            let mut j = i;
            while j > 0 {
                let (a, b) = (&listed[at[j]], &listed[at[j - 1]]);
                let mut x = [0u8; 128];
                let mut y = [0u8; 128];
                x[..a.name_len].copy_from_slice(&a.name[..a.name_len]);
                y[..b.name_len].copy_from_slice(&b.name[..b.name_len]);
                x.make_ascii_lowercase();
                y.make_ascii_lowercase();
                if x >= y { break; }
                at.swap(j, j - 1);
                j -= 1;
            }
        }
        for &i in &at[..m] {
            if d.count >= d.entries.len() { d.truncated = true; break; }
            let e = listed[i];
            d.entries[d.count] = GuiDialogEntry {
                name: e.name, len: e.name_len, size: e.size,
                directory: e.directory,
            };
            d.count += 1;
        }
    }
}
fn dialog_join(d: &GuiFileDialog, name: &[u8], out: &mut [u8; PATH_MAX]) -> Option<usize> {
    let total = d.path_len + usize::from(d.path_len > 0) + name.len();
    if total >= out.len() { return None; }
    out[..d.path_len].copy_from_slice(&d.path[..d.path_len]);
    let mut at = d.path_len;
    if at > 0 { out[at] = b'/'; at += 1; }
    out[at..at + name.len()].copy_from_slice(name);
    Some(total)
}
fn dialog_confirm(gui: &mut Gui) {
    let d = &mut gui.dialog;
    if d.overwrite {
        d.result = 1;
        gui.generation += 1;
        return;
    }
    // The default extension, when the typed name has none.
    if d.save && d.defext_len > 0
        && !d.name[..d.name_len].contains(&b'.')
        && d.name_len + 1 + d.defext_len < d.name.len()
    {
        d.name[d.name_len] = b'.';
        d.name_len += 1;
        let ext = d.defext;
        let n = d.defext_len;
        d.name[d.name_len..d.name_len + n].copy_from_slice(&ext[..n]);
        d.name_len += n;
    }
    let name = d.name;
    let name_len = d.name_len;
    if name_len == 0 || name[..name_len].iter().any(|&b| {
        b < 0x20 || b == 0x7f || b"<>:\\\"|?*/".contains(&b)
    }) || &name[..name_len] == b"." || &name[..name_len] == b".." {
        dialog_error(d, b"Type a file name, long or Arabic included");
        gui.generation += 1;
        return;
    }
    let mut path = [0u8; PATH_MAX];
    let Some(n) = dialog_join(d, &name[..name_len], &mut path) else {
        dialog_error(d, b"That path is too long here.");
        gui.generation += 1;
        return;
    };
    match storage::path_info(&path[..n]) {
        Some((true, _)) => {
            dialog_error(d, b"That is a folder, not a file.");
        }
        Some((false, _)) if d.save && d.flags & 0x0002 != 0 => {
            d.overwrite = true; // OFN_OVERWRITEPROMPT, really asked
            dialog_error(d, b"That file exists. Replace it?");
        }
        None if !d.save => {
            dialog_error(d, b"That file does not exist here.");
        }
        _ => {
            d.error_len = 0;
            d.result = 1;
        }
    }
    gui.generation += 1;
}
fn dialog_choose(gui: &mut Gui, at: usize) {
    let d = &mut gui.dialog;
    if at >= d.count { return; }
    let e = d.entries[at];
    d.overwrite = false;
    d.error_len = 0;
    if e.directory {
        let mut path = [0u8; PATH_MAX];
        if let Some(n) = dialog_join(d, &e.name[..e.len], &mut path) {
            d.path = path;
            d.path_len = n;
            dialog_relist(d);
            serial::write(b"win32 dialog: folder /");
            serial::write(&d.path[..d.path_len]);
            serial::write(b"\n");
        }
    } else {
        d.sel = at as i32;
        d.name = [0; 128];
        d.name[..e.len].copy_from_slice(&e.name[..e.len]);
        d.name_len = e.len;
    }
    gui.generation += 1;
}
fn dialog_click(gui: &mut Gui, x: i32, y: i32) {
    let r = dialog_rect_for(client_w_of(gui), client_h_of(gui));
    let parts = gui_dialog_parts(r);
    let hit = |i: usize| inside(x, y, parts[i].0, parts[i].1, parts[i].2, parts[i].3);
    if hit(4) {
        dialog_confirm(gui);
    } else if hit(3) {
        if gui.dialog.overwrite {
            gui.dialog.overwrite = false;
            gui.dialog.error_len = 0;
            gui.generation += 1;
        } else {
            gui.dialog.result = 2;
            gui.generation += 1;
        }
    } else if hit(5) && gui.dialog.path_len > 0 {
        let d = &mut gui.dialog;
        d.path_len = d.path[..d.path_len].iter()
            .rposition(|&b| b == b'/').unwrap_or(0);
        d.overwrite = false;
        dialog_relist(d);
        gui.generation += 1;
    } else if hit(2) && gui.dialog.filter_count > 1 {
        let d = &mut gui.dialog;
        d.filter = (d.filter + 1) % d.filter_count;
        d.overwrite = false;
        dialog_relist(d);
        serial::write(b"win32 dialog: filter ");
        serial::num(d.filter as u64 + 1);
        serial::write(b" entries=");
        serial::num(d.count as u64);
        serial::write(b"\n");
        gui.generation += 1;
    } else if hit(0) {
        let row = (y - parts[0].1 - 4) / GUI_DIALOG_ROW;
        if row >= 0 && (row as usize) < dialog_rows(r) {
            dialog_choose(gui, gui.dialog.top + row as usize);
        }
    }
}
fn dialog_key(gui: &mut Gui, key: u8) {
    let rows = dialog_rows(dialog_rect_for(client_w_of(gui), client_h_of(gui)));
    match key {
        27 => {
            if gui.dialog.overwrite {
                gui.dialog.overwrite = false;
                gui.dialog.error_len = 0;
            } else { gui.dialog.result = 2; }
            gui.generation += 1;
        }
        10 => dialog_confirm(gui),
        0x81 | 0x82 => {
            let d = &mut gui.dialog;
            if d.count == 0 { return; }
            let at = if d.sel < 0 { 0 }
                else { (d.sel + if key == 0x81 { -1 } else { 1 })
                    .clamp(0, d.count as i32 - 1) };
            if (at as usize) < d.top { d.top = at as usize; }
            if (at as usize) >= d.top + rows { d.top = at as usize + 1 - rows; }
            dialog_choose(gui, at as usize);
        }
        8 => {
            let d = &mut gui.dialog;
            d.name_len = d.name_len.saturating_sub(1);
            d.overwrite = false;
            gui.generation += 1;
        }
        _ if (0x20..0x7f).contains(&key) => {
            let d = &mut gui.dialog;
            if d.name_len < 127 {
                d.name[d.name_len] = key;
                d.name_len += 1;
                d.overwrite = false;
                gui.generation += 1;
            }
        }
        _ => {}
    }
}

/// GetOpenFileNameA / GetSaveFileNameA over OPENFILENAMEA in the
/// public x64 layout (152 bytes).  Every pointer is proved against
/// the caller's regions before the dialog goes up, and again the
/// buffers are written whole or not at all.
fn file_dialog(process: usize, state: &mut State, save: bool, at: u64) -> u64 {
    if state.gui.dialog.active && state.gui.dialog.result != 0 {
        let d = state.gui.dialog;
        state.gui.dialog = NO_DIALOG;
        state.gui.generation += 1;
        if d.result == 2 {
            serial::write(b"win32 dialog: cancelled, nothing written\n");
            state.last_error = 0;
            return 0;
        }
        let mut ofn = [0u8; 152];
        if !copy_from_user(process, d.ofn, &mut ofn) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        let mut joined = [0u8; PATH_MAX];
        let Some(n) = dialog_join(&d, &d.name[..d.name_len], &mut joined) else {
            return fail(state, ERROR_INVALID_NAME, 0);
        };
        let mut full = [0u8; PATH_MAX + 4];
        full[..3].copy_from_slice(b"C:\\");
        for (i, &b) in joined[..n].iter().enumerate() {
            full[3 + i] = if b == b'/' { b'\\' } else { b };
        }
        let total = 3 + n;
        if total + 1 > dword(&ofn, 56) as usize {
            return fail(state, ERROR_INSUFFICIENT_BUFFER, 0);
        }
        if !copy_to_user(process, word(&ofn, 48), &full[..total + 1]) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        if word(&ofn, 64) != 0 && dword(&ofn, 72) as usize > d.name_len {
            let mut title = [0u8; 129];
            title[..d.name_len].copy_from_slice(&d.name[..d.name_len]);
            if !copy_to_user(process, word(&ofn, 64), &title[..d.name_len + 1]) {
                return fail(state, ERROR_NOACCESS, 0);
            }
        }
        ofn[44..48].copy_from_slice(&((d.filter + 1) as u32).to_le_bytes());
        let offset = total - d.name_len;
        ofn[100..102].copy_from_slice(&(offset as u16).to_le_bytes());
        let ext = d.name[..d.name_len].iter().rposition(|&b| b == b'.')
            .map_or(total, |i| offset + i + 1);
        ofn[102..104].copy_from_slice(&(ext as u16).to_le_bytes());
        if !copy_to_user(process, d.ofn, &ofn) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        serial::write(b"win32 dialog: chosen ");
        serial::write(&full[..total]);
        serial::write(b"\n");
        state.last_error = 0;
        return 1;
    }
    if state.gui.dialog.active { return RING3_WAIT; }
    let gui = &mut state.gui;
    if !gui.exists || !gui.visible || gui.modal.active || gui.color.active || gui.font.active {
        return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
    }
    let mut ofn = [0u8; 152];
    if !copy_from_user(process, at, &mut ofn) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    if dword(&ofn, 0) != 152 || (word(&ofn, 8) != 0 && word(&ofn, 8) != HWND) {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    // Hooks, templates, multi-select and the rest are refused by
    // name; the flags this dialog really honours or that mean
    // nothing to contradict here pass.
    let flags = dword(&ofn, 96);
    const ALLOWED: u32 = 0x0002 | 0x0004 | 0x0008 | 0x0800 | 0x1000
        | 0x0008_0000 | 0x0020_0000 | 0x0000_4000;
    if flags & !ALLOWED != 0 || word(&ofn, 120) != 0 || word(&ofn, 128) != 0
        || word(&ofn, 32) != 0 || dword(&ofn, 148) != 0
    {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    if word(&ofn, 48) == 0 || dword(&ofn, 56) < 16
        || !writable_ok(process, word(&ofn, 48), dword(&ofn, 56) as u64)
        || !writable_ok(process, at, 152)
    {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let mut d = NO_DIALOG;
    d.active = true;
    d.save = save;
    d.flags = flags;
    d.ofn = at;
    let fallback: &[u8] = if save { b"Save As" } else { b"Open" };
    if word(&ofn, 88) != 0 {
        let Some(n) = user_string(process, word(&ofn, 88), &mut d.title) else {
            return fail(state, ERROR_NOACCESS, 0);
        };
        if n == 0 || !ascii(&d.title[..n]) {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        }
        d.title_len = n;
    } else {
        d.title[..fallback.len()].copy_from_slice(fallback);
        d.title_len = fallback.len();
    }
    // Filters: label/pattern pairs, double-NUL ended, four at most.
    if word(&ofn, 24) != 0 {
        let base = word(&ofn, 24);
        let mut raw = [0u8; 512];
        let mut got = 0;
        while got < raw.len() {
            let mut byte = [0u8; 1];
            if !copy_from_user(process, base + got as u64, &mut byte) { break; }
            raw[got] = byte[0];
            got += 1;
            if got >= 2 && raw[got - 1] == 0 && raw[got - 2] == 0 { break; }
        }
        let mut parts = [[0u8; 40]; 8];
        let mut lens = [0usize; 8];
        let mut count = 0;
        for piece in raw[..got].split(|&b| b == 0) {
            if piece.is_empty() { break; }
            if count >= 8 || piece.len() > 39 || !ascii(piece) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            parts[count][..piece.len()].copy_from_slice(piece);
            lens[count] = piece.len();
            count += 1;
        }
        if count == 0 || count % 2 != 0 {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        }
        for i in 0..count / 2 {
            let mut f = NO_DIALOG_FILTER;
            f.label_len = lens[i * 2].min(31);
            f.label[..f.label_len].copy_from_slice(&parts[i * 2][..f.label_len]);
            f.pattern = parts[i * 2 + 1];
            f.pattern_len = lens[i * 2 + 1];
            d.filters[i] = f;
        }
        d.filter_count = count / 2;
        d.filter = (dword(&ofn, 44) as usize).saturating_sub(1)
            .min(d.filter_count - 1);
    }
    if word(&ofn, 104) != 0 {
        let Some(n) = user_string(process, word(&ofn, 104), &mut d.defext) else {
            return fail(state, ERROR_NOACCESS, 0);
        };
        if !d.defext[..n].iter().all(|b| b.is_ascii_alphanumeric()) {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        }
        d.defext_len = n;
    }
    // The starting folder: the program's, or its current folder.
    if word(&ofn, 80) != 0 {
        let mut raw = [0u8; 64];
        let Some(n) = user_path(process, word(&ofn, 80), &mut raw) else {
            return fail(state, ERROR_NOACCESS, 0);
        };
        let cwd = state.cwd;
        let cwd_len = state.cwd_len;
        match normalize_inner(&raw[..n], &cwd[..cwd_len], &mut d.path, true) {
            Ok(v) => d.path_len = v,
            Err(e) => return fail(state, e, 0),
        }
        if d.path_len > 0
            && !matches!(storage::path_info(&d.path[..d.path_len]), Some((true, _)))
        {
            return fail(state, ERROR_PATH_NOT_FOUND, 0);
        }
    } else {
        d.path = state.cwd;
        d.path_len = state.cwd_len;
    }
    // A name already in the buffer starts in the name field, its
    // folder part left to the starting folder above.
    let mut initial = [0u8; 64];
    if let Some(n) = user_string(process, word(&ofn, 48), &mut initial) {
        let name = &initial[..n];
        let at = name.iter().rposition(|&b| b == b'/' || b == b'\\')
            .map_or(0, |i| i + 1);
        if ascii(&name[at..]) {
            d.name[..n - at].copy_from_slice(&name[at..]);
            d.name_len = n - at;
        }
    }
    dialog_relist(&mut d);
    serial::write(b"win32 dialog: ");
    serial::write(if save { b"save".as_slice() } else { b"open" });
    serial::write(b" /");
    serial::write(&d.path[..d.path_len]);
    serial::write(b" entries=");
    serial::num(d.count as u64);
    serial::write(b"\n");
    gui.dialog = d;
    gui.generation += 1;
    RING3_WAIT
}

// ChooseColorA, Flow's own: one modal colour dialog over the
// program's window -- 32 basic colours, the program's own 16 custom
// colours, a live preview with its RGB and hex, and (unless the
// program asked CC_PREVENTFULLOPEN) red/green/blue sliders a person
// can click or drag and an Add-custom button.  OK writes rgbResult
// and the whole custom array back into the program's own memory;
// Cancel writes nothing at all.  Colours are kept here as 0xRRGGBB
// and converted at the door, where a COLORREF is 0x00BBGGRR.  Plain
// bounds: no hook, template, help button, palette-index colours,
// eyedropper, HSL wheel or Unicode door, and nothing is remembered
// between calls beyond what the program itself keeps.  Modal the
// MessageBoxA way: the trampoline yields in ring 3.
pub const GUI_COLORS: [u32; 32] = [
    0x000000, 0x404040, 0x808080, 0xc0c0c0, 0xffffff, 0x7f0000, 0xff0000, 0xff7f7f,
    0x7f3f00, 0xff7f00, 0xffbf7f, 0x7f7f00, 0xffff00, 0xffff9f, 0x007f00, 0x00c000,
    0x7fff7f, 0x007f7f, 0x00ffff, 0x9fffff, 0x00007f, 0x0040ff, 0x46beff, 0x9fcfff,
    0x3f007f, 0x7f00ff, 0xbf7fff, 0x7f007f, 0xff00ff, 0xff9fff, 0xff407f, 0x8b5a2b,
];
#[derive(Clone, Copy)]
pub struct GuiColorDialog {
    pub color: u32,
    pub custom: [u32; 16],
    pub slot: usize,
    pub full: bool,
    active: bool,
    result: u8, // 0 waiting, 1 chosen, 2 cancelled
    dragging: u8, // 0 none, 1..=3 the RGB slider held
    at: u64,
    cust: u64,
}
const NO_COLOR: GuiColorDialog = GuiColorDialog {
    color: 0, custom: [0xffffff; 16], slot: 0, full: true,
    active: false, result: 0, dragging: 0, at: 0, cust: 0,
};
fn color_rect_for(w: i32, client_h: i32, full: bool) -> (i32, i32, i32, i32) {
    let dw = (w - 24).clamp(420, 540);
    let dh = if full { (client_h - 24).clamp(460, 480) }
             else { (client_h - 24).clamp(330, 350) };
    ((w - dw) / 2, (client_h - dh) / 2, dw, dh)
}
pub fn gui_color_rect(g: &GuiSnapshot) -> (i32, i32, i32, i32) {
    color_rect_for(g.client_w, g.client_h,
                   g.color.is_some_and(|d| d.full))
}
fn color_cell(r: (i32, i32, i32, i32)) -> i32 { ((r.2 - 220) / 8).max(20) }
/// Swatch, preview, slider and button geometry, one set for drawing
/// and hit-testing so the colour shown is the colour clicked.
pub fn gui_color_swatch(r: (i32, i32, i32, i32), i: usize, custom: bool)
    -> (i32, i32, i32, i32)
{
    let cell = color_cell(r);
    let (top, h) = if custom { (r.1 + 228, 24) } else { (r.1 + 62, 28) };
    (r.0 + 20 + (i % 8) as i32 * cell, top + (i / 8) as i32 * (h + 4),
     cell - 5, h)
}
pub fn gui_color_preview(r: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    let x = r.0 + 30 + 8 * color_cell(r);
    (x, r.1 + 62, (r.0 + r.2 - 20 - x).max(60), 84)
}
pub fn gui_color_slider(r: (i32, i32, i32, i32), i: usize) -> (i32, i32, i32, i32) {
    (r.0 + 64, r.1 + 312 + i as i32 * 32, (r.2 - 150).max(80), 20)
}
pub fn gui_color_buttons(r: (i32, i32, i32, i32)) -> [(i32, i32, i32, i32); 3] {
    [(r.0 + 20, r.1 + r.3 - 54, 150, 38),          // add custom
     (r.0 + r.2 - 242, r.1 + r.3 - 54, 110, 38),   // cancel
     (r.0 + r.2 - 120, r.1 + r.3 - 54, 100, 38)]   // OK
}
fn color_from_ref(v: u32) -> u32 {
    ((v & 0xff) << 16) | (v & 0xff00) | ((v >> 16) & 0xff)
}
fn color_set_channel(gui: &mut Gui, channel: usize, x: i32) {
    let r = color_rect_for(client_w_of(gui), client_h_of(gui), gui.color.full);
    let t = gui_color_slider(r, channel);
    let v = ((x - t.0).clamp(0, t.2) * 255 / t.2) as u32;
    let shift = 16 - channel as u32 * 8;
    gui.color.color = (gui.color.color & !(0xff << shift)) | (v << shift);
    gui.generation += 1;
}
fn color_click(gui: &mut Gui, x: i32, y: i32) {
    let r = color_rect_for(client_w_of(gui), client_h_of(gui), gui.color.full);
    let hit = |b: (i32, i32, i32, i32)| inside(x, y, b.0, b.1, b.2, b.3);
    let buttons = gui_color_buttons(r);
    if hit(buttons[2]) { gui.color.result = 1; gui.generation += 1; return; }
    if hit(buttons[1]) { gui.color.result = 2; gui.generation += 1; return; }
    if gui.color.full && hit(buttons[0]) {
        let slot = gui.color.slot;
        gui.color.custom[slot] = gui.color.color;
        gui.color.slot = (slot + 1) % 16;
        serial::write(b"win32 color: custom slot=");
        serial::num(slot as u64); serial::write(b" rgb=");
        serial::num(gui.color.color as u64); serial::write(b"\n");
        gui.generation += 1; return;
    }
    for i in 0..32 {
        if hit(gui_color_swatch(r, i, false)) {
            gui.color.color = GUI_COLORS[i]; gui.generation += 1; return;
        }
    }
    for i in 0..16 {
        if hit(gui_color_swatch(r, i, true)) {
            gui.color.slot = i;
            gui.color.color = gui.color.custom[i];
            gui.generation += 1; return;
        }
    }
    if gui.color.full {
        for i in 0..3 {
            let t = gui_color_slider(r, i);
            if inside(x, y, t.0 - 6, t.1 - 4, t.2 + 12, t.3 + 8) {
                gui.color.dragging = i as u8 + 1;
                color_set_channel(gui, i, x);
                return;
            }
        }
    }
}
/// ChooseColorA over CHOOSECOLORA in the public x64 layout (72
/// bytes).  The struct and the 16-colour custom array are proved
/// against the caller's regions before the dialog goes up, and
/// proved again before either is written.
fn color_dialog(process: usize, state: &mut State, at: u64) -> u64 {
    if state.gui.color.active && state.gui.color.result != 0 {
        let d = state.gui.color;
        state.gui.color = NO_COLOR;
        state.gui.generation += 1;
        if d.result == 2 {
            serial::write(b"win32 color: cancelled, nothing written\n");
            state.last_error = 0;
            return 0;
        }
        if !writable_ok(process, d.at, 72) || !writable_ok(process, d.cust, 64) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        let mut cust = [0u8; 64];
        for (i, c) in d.custom.iter().enumerate() {
            cust[i * 4..i * 4 + 4].copy_from_slice(&color_from_ref(*c).to_le_bytes());
        }
        if !copy_to_user(process, d.cust, &cust)
            || !copy_to_user(process, d.at + 24,
                             &color_from_ref(d.color).to_le_bytes())
        {
            return fail(state, ERROR_NOACCESS, 0);
        }
        serial::write(b"win32 color: chosen rgb=");
        serial::num(d.color as u64); serial::write(b"\n");
        state.last_error = 0;
        return 1;
    }
    if state.gui.color.active { return RING3_WAIT; }
    let gui = &mut state.gui;
    if !gui.exists || !gui.visible || gui.minimized || gui.modal.active
        || gui.dialog.active || gui.font.active || gui.context_menu != 0 {
        return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
    }
    let mut cc = [0u8; 72];
    if !copy_from_user(process, at, &mut cc) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    if dword(&cc, 0) != 72 || (word(&cc, 8) != 0 && word(&cc, 8) != HWND) {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    // Help, hooks and templates are refused by name; RGBINIT, the
    // full/compact choice and solid/any (every colour here is a
    // plain RGB one) are what this dialog really honours.
    let flags = dword(&cc, 40);
    if flags & !0x0187 != 0 || word(&cc, 16) != 0 || word(&cc, 56) != 0
        || word(&cc, 64) != 0 {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    if word(&cc, 32) == 0 || !writable_ok(process, at, 72)
        || !writable_ok(process, word(&cc, 32), 64) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let mut raw = [0u8; 64];
    if !copy_from_user(process, word(&cc, 32), &mut raw) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let mut d = NO_COLOR;
    for i in 0..16 {
        let v = dword(&raw, i * 4);
        if v >> 24 != 0 { return fail(state, ERROR_INVALID_PARAMETER, 0); }
        d.custom[i] = color_from_ref(v);
    }
    if flags & 1 != 0 { // CC_RGBINIT
        if dword(&cc, 24) >> 24 != 0 {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        }
        d.color = color_from_ref(dword(&cc, 24));
    }
    d.full = flags & 4 == 0; // CC_PREVENTFULLOPEN
    d.active = true;
    d.at = at;
    d.cust = word(&cc, 32);
    serial::write(b"win32 color: up rgb=");
    serial::num(d.color as u64);
    serial::write(if d.full { b" full\n".as_slice() } else { b" compact\n" });
    gui.color = d;
    gui.generation += 1;
    RING3_WAIT
}

// ChooseFontA, Flow's own: one modal font dialog over the program's
// window, offering only the two faces Flow really draws (its baked
// Noto Sans and Noto Sans Mono, SIL OFL -- never a Microsoft font),
// regular/bold/italic/bold-italic, sixteen point sizes, and, when
// the program asked CF_EFFECTS, underline, strike-out and a text
// colour.  The preview is drawn by the same GDI font engine the
// program will paint with, so what is shown is what it gets.  OK
// writes the whole LOGFONTA, iPointSize and nFontType (and rgbColors
// under CF_EFFECTS, the style name under CF_USESTYLE) into the
// program's own memory; Cancel writes nothing at all.  Plain bounds:
// screen fonts only (no printer), ANSI faces only, no hook, template,
// help or Apply button, no TrueType loading, rotation or Unicode
// door, and nothing remembered between calls beyond what the program
// itself keeps.  Modal the MessageBoxA way: ring 3 yields.
pub const GUI_FONT_SIZES: [i32; 16] =
    [8, 10, 12, 14, 16, 18, 20, 24, 28, 32, 36, 40, 48, 54, 60, 72];
pub const GUI_FONT_COLORS: [u32; 8] = [
    0xffffff, 0x000000, 0xff4040, 0xffd23f,
    0x40d080, 0x46beff, 0xbf7fff, 0xff7fbf,
];
#[derive(Clone, Copy)]
pub struct GuiFontDialog {
    pub face: usize,  // 0 Noto Sans, 1 Noto Sans Mono
    pub style: usize, // 0 regular, 1 bold, 2 italic, 3 bold italic
    pub point: i32,
    pub underline: bool,
    pub strike: bool,
    pub effects: bool,
    pub fixed: bool,
    pub color: u32, // 0xRRGGBB
    pub min: i32,
    pub max: i32,
    active: bool,
    result: u8, // 0 waiting, 1 chosen, 2 cancelled
    at: u64,
    logfont: u64,
    style_at: u64,
}
const NO_FONT: GuiFontDialog = GuiFontDialog {
    face: 0, style: 0, point: 12, underline: false, strike: false,
    effects: false, fixed: false, color: 0xffffff, min: 8, max: 72,
    active: false, result: 0, at: 0, logfont: 0, style_at: 0,
};
fn font_rect_for(w: i32, client_h: i32) -> (i32, i32, i32, i32) {
    let dw = (w - 24).clamp(520, 600);
    let dh = (client_h - 20).clamp(460, 492);
    ((w - dw) / 2, (client_h - dh) / 2, dw, dh)
}
pub fn gui_font_rect(g: &GuiSnapshot) -> (i32, i32, i32, i32) {
    font_rect_for(g.client_w, g.client_h)
}
/// Row, chip, effect, preview and button geometry, one set for
/// drawing and hit-testing so the font shown is the font clicked.
pub fn gui_font_row(r: (i32, i32, i32, i32), style: bool, i: usize)
    -> (i32, i32, i32, i32)
{
    let col = (r.2 - 56) / 2;
    (r.0 + 20 + if style { col + 16 } else { 0 },
     r.1 + 64 + i as i32 * 36, col, 32)
}
pub fn gui_font_chip(r: (i32, i32, i32, i32), i: usize) -> (i32, i32, i32, i32) {
    let w = (r.2 - 40 - 42) / 8;
    (r.0 + 20 + (i % 8) as i32 * (w + 6), r.1 + 234 + (i / 8) as i32 * 38, w, 32)
}
pub fn gui_font_check(r: (i32, i32, i32, i32), i: usize) -> (i32, i32, i32, i32) {
    (r.0 + 20 + i as i32 * 140, r.1 + 314, 132, 34)
}
pub fn gui_font_swatch(r: (i32, i32, i32, i32), i: usize) -> (i32, i32, i32, i32) {
    (r.0 + r.2 - 20 - 236 + i as i32 * 30, r.1 + 318, 26, 26)
}
pub fn gui_font_preview_rect(r: (i32, i32, i32, i32), effects: bool)
    -> (i32, i32, i32, i32)
{
    if effects { (r.0 + 20, r.1 + 356, r.2 - 40, 78) }
    else { (r.0 + 20, r.1 + 314, r.2 - 40, 120) }
}
pub fn gui_font_buttons(r: (i32, i32, i32, i32)) -> [(i32, i32, i32, i32); 2] {
    [(r.0 + r.2 - 242, r.1 + r.3 - 50, 110, 38),   // cancel
     (r.0 + r.2 - 120, r.1 + r.3 - 50, 100, 38)]   // OK
}
fn font_click(gui: &mut Gui, x: i32, y: i32) {
    let r = font_rect_for(client_w_of(gui), client_h_of(gui));
    let hit = |b: (i32, i32, i32, i32)| inside(x, y, b.0, b.1, b.2, b.3);
    let buttons = gui_font_buttons(r);
    if hit(buttons[1]) { gui.font.result = 1; gui.generation += 1; return; }
    if hit(buttons[0]) { gui.font.result = 2; gui.generation += 1; return; }
    for i in 0..2 {
        if hit(gui_font_row(r, false, i)) && !(gui.font.fixed && i == 0) {
            gui.font.face = i; gui.generation += 1; return;
        }
    }
    for i in 0..4 {
        if hit(gui_font_row(r, true, i)) {
            gui.font.style = i; gui.generation += 1; return;
        }
    }
    for (i, &size) in GUI_FONT_SIZES.iter().enumerate() {
        if hit(gui_font_chip(r, i)) && (gui.font.min..=gui.font.max).contains(&size) {
            gui.font.point = size; gui.generation += 1; return;
        }
    }
    if gui.font.effects {
        if hit(gui_font_check(r, 0)) {
            gui.font.underline = !gui.font.underline; gui.generation += 1; return;
        }
        if hit(gui_font_check(r, 1)) {
            gui.font.strike = !gui.font.strike; gui.generation += 1; return;
        }
        for i in 0..8 {
            if hit(gui_font_swatch(r, i)) {
                gui.font.color = GUI_FONT_COLORS[i]; gui.generation += 1; return;
            }
        }
    }
}
/// The preview sample, drawn once per choice by the GDI font engine
/// itself into its own strip (GUI_BITMAP_STRIDE across, 128 down) on
/// the dialog's preview ground, and handed to the desktop to blit.
pub fn gui_font_preview(d: &GuiFontDialog, w: i32, h: i32) -> &'static [u32] {
    static mut STRIP: [u32; GUI_BITMAP_STRIDE * 128] = [0; GUI_BITMAP_STRIDE * 128];
    static mut KEY: (usize, usize, i32, bool, bool, u32, i32, i32) =
        (9, 9, 0, false, false, 0, 0, 0);
    let strip = unsafe { &mut *ptr::addr_of_mut!(STRIP) };
    let key = unsafe { &mut *ptr::addr_of_mut!(KEY) };
    let now = (d.face, d.style, d.point, d.underline, d.strike, d.color, w, h);
    if *key != now {
        *key = now;
        for p in strip.iter_mut() { *p = 0xff0b_1730; }
        // The same arithmetic make_font will apply to the LOGFONT
        // this dialog writes: -point*4/3 at 96 dpi, cell around it.
        let cell = (d.point * 4 / 3) * 5 / 4;
        let flags = if d.style & 1 != 0 { FONT_BOLD } else { 0 }
            | if d.style & 2 != 0 { FONT_ITALIC } else { 0 }
            | if d.underline { FONT_UNDERLINE } else { 0 }
            | if d.strike { FONT_STRIKE } else { 0 }
            | if d.face == 1 { FONT_MONO } else { 0 };
        let o = font_object(cell, flags);
        let sample = b"Flow OS 123";
        let tw = font_width(o, sample);
        let x = ((w - tw) / 2).max(8);
        let y = ((h - cell) / 2).max(0);
        font_draw(strip, w, h.min(128), o, x, y, sample,
                  color_from_ref(d.color), 0, false, (0, 0, w, h.min(128)));
    }
    strip
}
/// ChooseFontA over CHOOSEFONTA in the public x64 layout (104
/// bytes) and LOGFONTA (60).  Both are proved against the caller's
/// regions before the dialog goes up, and proved again before
/// either is written.
fn font_dialog(process: usize, state: &mut State, at: u64) -> u64 {
    if state.gui.font.active && state.gui.font.result != 0 {
        let d = state.gui.font;
        state.gui.font = NO_FONT;
        state.gui.generation += 1;
        if d.result == 2 {
            serial::write(b"win32 font: cancelled, nothing written\n");
            state.last_error = 0;
            return 0;
        }
        if !writable_ok(process, d.at, 104) || !writable_ok(process, d.logfont, 60)
            || (d.style_at != 0 && !writable_ok(process, d.style_at, 32))
        {
            return fail(state, ERROR_NOACCESS, 0);
        }
        let mut lf = [0u8; 60];
        lf[0..4].copy_from_slice(&(-(d.point * 4 / 3)).to_le_bytes());
        lf[16..20].copy_from_slice(
            &(if d.style & 1 != 0 { 700i32 } else { 400 }).to_le_bytes());
        lf[20] = (d.style & 2 != 0) as u8;
        lf[21] = d.underline as u8;
        lf[22] = d.strike as u8;
        // lfCharSet/out/clip/quality stay 0; pitch and family name
        // the face really drawn (fixed+modern, or variable+swiss).
        lf[27] = if d.face == 1 { 49 } else { 34 };
        let name: &[u8] = if d.face == 1 { b"Noto Sans Mono" } else { b"Noto Sans" };
        lf[28..28 + name.len()].copy_from_slice(name);
        let kind: u16 = 0x2000 // SCREEN_FONTTYPE
            | if d.style & 1 != 0 { 0x0100 } else { 0 }
            | if d.style & 2 != 0 { 0x0200 } else { 0 }
            | if d.style == 0 { 0x0400 } else { 0 };
        let mut ok = copy_to_user(process, d.logfont, &lf)
            && copy_to_user(process, d.at + 32, &(d.point * 10).to_le_bytes())
            && copy_to_user(process, d.at + 88, &kind.to_le_bytes());
        if d.effects {
            ok = ok && copy_to_user(process, d.at + 40,
                                    &color_from_ref(d.color).to_le_bytes());
        }
        if d.style_at != 0 {
            let word_: &[u8] = [b"Regular".as_slice(), b"Bold", b"Italic",
                                b"Bold Italic"][d.style];
            let mut out = [0u8; 32];
            out[..word_.len()].copy_from_slice(word_);
            ok = ok && copy_to_user(process, d.style_at, &out);
        }
        if !ok { return fail(state, ERROR_NOACCESS, 0); }
        serial::write(b"win32 font: chosen face=");
        serial::num(d.face as u64); serial::write(b" style=");
        serial::num(d.style as u64); serial::write(b" point=");
        serial::num(d.point as u64); serial::write(b"\n");
        state.last_error = 0;
        return 1;
    }
    if state.gui.font.active { return RING3_WAIT; }
    let gui = &mut state.gui;
    if !gui.exists || !gui.visible || gui.minimized || gui.modal.active
        || gui.dialog.active || gui.color.active || gui.font.active || gui.context_menu != 0 {
        return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
    }
    let mut cf = [0u8; 104];
    if !copy_from_user(process, at, &mut cf) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    if dword(&cf, 0) != 104 || (word(&cf, 8) != 0 && word(&cf, 8) != HWND) {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    // Printer fonts, help, hooks, templates, Apply and the rest are
    // refused by name; screen, init-from-LOGFONT, style name,
    // effects, ANSI only, a size limit, fixed pitch only, the face
    // must exist, no script choice and no vertical faces are what
    // this dialog really honours.
    let flags = dword(&cf, 36);
    const ALLOWED: u32 = 0x0001 | 0x0040 | 0x0080 | 0x0100 | 0x0400
        | 0x2000 | 0x4000 | 0x0001_0000 | 0x0080_0000 | 0x0100_0000;
    if flags & !ALLOWED != 0 || word(&cf, 16) != 0 || word(&cf, 56) != 0
        || word(&cf, 64) != 0 {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    if word(&cf, 24) == 0 || !writable_ok(process, at, 104)
        || !writable_ok(process, word(&cf, 24), 60)
        || (flags & 0x80 != 0
            && (word(&cf, 80) == 0 || !writable_ok(process, word(&cf, 80), 32)))
    {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let mut d = NO_FONT;
    d.effects = flags & 0x0100 != 0;
    d.fixed = flags & 0x4000 != 0;
    if flags & 0x2000 != 0 { // CF_LIMITSIZE, in points
        d.min = dword(&cf, 92) as i32;
        d.max = dword(&cf, 96) as i32;
        if d.min < 1 || d.max < d.min || d.max > 72
            || !GUI_FONT_SIZES.iter().any(|&s| (d.min..=d.max).contains(&s))
        {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        }
    }
    if d.effects {
        if dword(&cf, 40) >> 24 != 0 {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        }
        d.color = color_from_ref(dword(&cf, 40));
    }
    if flags & 0x40 != 0 { // CF_INITTOLOGFONTSTRUCT
        let mut lf = [0u8; 60];
        if !copy_from_user(process, word(&cf, 24), &mut lf) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        if !matches!(lf[23], 0 | 1) {
            return fail(state, ERROR_NOT_SUPPORTED, 0); // a foreign charset
        }
        let height = dword(&lf, 0) as i32;
        d.point = match height {
            0 => 12,
            h if h < 0 => ((-h) * 3 + 2) / 4, // character height at 96 dpi
            h => (h * 3 + 2) / 5,             // the cell around it
        };
        d.style = (dword(&lf, 16) as i32 >= 600) as usize
            | if lf[20] != 0 { 2 } else { 0 };
        d.underline = d.effects && lf[21] != 0;
        d.strike = d.effects && lf[22] != 0;
        let mut lower = [0u8; 32];
        for (i, &b) in lf[28..].iter().enumerate() {
            if b == 0 { break; }
            lower[i] = b.to_ascii_lowercase();
        }
        d.face = (lf[27] & 3 == 1
            || [b"courier".as_slice(), b"consolas", b"mono"].iter()
                .any(|n| lower.windows(n.len()).any(|w| w == *n))) as usize;
    }
    if d.fixed { d.face = 1; }
    d.point = d.point.clamp(d.min.max(8), d.max);
    d.active = true;
    d.at = at;
    d.logfont = word(&cf, 24);
    d.style_at = if flags & 0x80 != 0 { word(&cf, 80) } else { 0 };
    serial::write(b"win32 font: up face=");
    serial::num(d.face as u64); serial::write(b" point=");
    serial::num(d.point as u64);
    serial::write(if d.effects { b" effects\n".as_slice() } else { b"\n" });
    gui.font = d;
    gui.generation += 1;
    RING3_WAIT
}

// FindTextA and ReplaceTextA, Flow's own: the one common dialog
// that is modeless on Windows, and modeless here too.  It sits over
// the lower corner of its owner's client area, the owner keeps
// working wherever the dialog is not, and every button writes the
// program's own FINDREPLACEA buffers and Flags whole, then posts the
// registered commdlg_FindReplace message with that structure as
// lParam -- FR_FINDNEXT, FR_REPLACE, FR_REPLACEALL or FR_DIALOGTERM,
// with FR_DOWN/FR_MATCHCASE/FR_WHOLEWORD as chosen.  The program
// does the searching, exactly as on Windows; typed text is never
// logged.  Plain bounds: one dialog, printable ASCII to 63 bytes a
// field (and never past the caller's buffer), no hook, template,
// help button or Unicode door, and no IsDialogMessage: Flow routes
// the dialog's keys itself while it has the keyboard.
pub const GUI_FIND_HWND: u64 = 0xf10d;
#[derive(Clone, Copy)]
pub struct GuiFindDialog {
    pub replace: bool,
    pub find: [u8; 64],
    pub find_len: usize,
    pub with: [u8; 64],
    pub with_len: usize,
    pub field: usize,
    pub focused: bool,
    pub down: bool,
    pub match_case: bool,
    pub whole: bool,
    pub hidden: u32,   // 1 direction, 2 match case, 4 whole word
    pub disabled: u32,
    active: bool,
    at: u64,
    find_at: u64,
    with_at: u64,
    find_cap: usize,
    with_cap: usize,
    message: u32,
}
const NO_FIND_DIALOG: GuiFindDialog = GuiFindDialog {
    replace: false, find: [0; 64], find_len: 0, with: [0; 64], with_len: 0,
    field: 0, focused: false, down: true, match_case: false, whole: false,
    hidden: 0, disabled: 0, active: false, at: 0, find_at: 0, with_at: 0,
    find_cap: 0, with_cap: 0, message: 0,
};
fn find_rect_for(w: i32, client_h: i32, replace: bool) -> (i32, i32, i32, i32) {
    let dw = (w - 24).clamp(420, 520);
    let dh = if replace { 304 } else { 238 };
    ((w - dw - 14).max(8), (client_h - dh - 12).max(8), dw, dh)
}
pub fn gui_find_rect(g: &GuiSnapshot, d: &GuiFindDialog) -> (i32, i32, i32, i32) {
    find_rect_for(g.client_w, g.client_h, d.replace)
}
pub fn gui_find_field(r: (i32, i32, i32, i32), i: usize) -> (i32, i32, i32, i32) {
    (r.0 + 20, r.1 + 62 + i as i32 * 70, r.2 - 40, 40)
}
pub fn gui_find_check(r: (i32, i32, i32, i32), replace: bool, i: usize)
    -> (i32, i32, i32, i32)
{
    (r.0 + 20 + i as i32 * ((r.2 - 40) / 3),
     r.1 + if replace { 192 } else { 122 }, (r.2 - 40) / 3 - 8, 34)
}
pub fn gui_find_buttons(r: (i32, i32, i32, i32), replace: bool)
    -> [(i32, i32, i32, i32); 4]
{
    let y = r.1 + r.3 - 54;
    if replace {
        let w = (r.2 - 40 - 24) / 4;
        let mut out = [(0, 0, 0, 0); 4];
        for i in 0..4 { out[i] = (r.0 + 20 + i as i32 * (w + 8), y, w, 38); }
        out
    } else {
        [(r.0 + r.2 - 252, y, 118, 38), (r.0 + r.2 - 122, y, 102, 38),
         (0, 0, 0, 0), (0, 0, 0, 0)]
    }
}
fn registered_message(state: &mut State, name: &[u8]) -> Option<u32> {
    for i in 0..state.reg_count {
        if &state.reg_names[i][..state.reg_lens[i]] == name {
            return Some(0xc000 + i as u32);
        }
    }
    if state.reg_count >= 8 || name.is_empty() || name.len() > 31 { return None; }
    let i = state.reg_count;
    state.reg_names[i] = [0; 32];
    state.reg_names[i][..name.len()].copy_from_slice(name);
    state.reg_lens[i] = name.len();
    state.reg_count += 1;
    Some(0xc000 + i as u32)
}
fn find_notify(gui: &mut Gui, action: u32) {
    let d = gui.find;
    let mut flags = action
        | if d.down { 1 } else { 0 }
        | if d.whole { 2 } else { 0 }
        | if d.match_case { 4 } else { 0 };
    if d.hidden & 1 != 0 { flags |= 0x4000; }
    if d.hidden & 2 != 0 { flags |= 0x8000; }
    if d.hidden & 4 != 0 { flags |= 0x1_0000; }
    if gui.find_pending_len >= gui.find_pending.len() { return; }
    // The desktop runs under its own CR3, so it must never touch the
    // program's addresses here: the answer is kept whole and written
    // by GetMessage, in the caller's own address space, just before
    // this very message is handed over.
    gui.find_pending[gui.find_pending_len] = (d, flags);
    gui.find_pending_len += 1;
    if action == 64 { gui.find = NO_FIND_DIALOG; } // FR_DIALOGTERM
    gui.generation += 1;
    enqueue(gui, HWND, d.message, 0, d.at, 0);
    serial::write(b"win32 find: message action=");
    serial::num(action as u64); serial::write(b" flags=");
    serial::num(flags as u64); serial::write(b"\n");
}
fn find_deliver(process: usize, gui: &mut Gui, message: u32) -> bool {
    if gui.find_pending_len == 0 || gui.find_pending[0].0.message != message {
        return true;
    }
    let (d, flags) = gui.find_pending[0];
    gui.find_pending.copy_within(1..gui.find_pending_len, 0);
    gui.find_pending_len -= 1;
    let mut out = [0u8; 65];
    out[..d.find_len].copy_from_slice(&d.find[..d.find_len]);
    let mut ok = copy_to_user(process, d.find_at, &out[..d.find_len + 1]);
    if d.replace {
        let mut out = [0u8; 65];
        out[..d.with_len].copy_from_slice(&d.with[..d.with_len]);
        ok = ok && copy_to_user(process, d.with_at, &out[..d.with_len + 1]);
    }
    ok && copy_to_user(process, d.at + 24, &flags.to_le_bytes())
}
fn find_click(gui: &mut Gui, x: i32, y: i32) -> bool {
    let r = find_rect_for(client_w_of(gui), client_h_of(gui), gui.find.replace);
    if !inside(x, y, r.0, r.1, r.2, r.3) {
        gui.find.focused = false;
        return false; // modeless: the owner takes this click
    }
    gui.find.focused = true;
    gui.generation += 1;
    for i in 0..if gui.find.replace { 2 } else { 1 } {
        let b = gui_find_field(r, i);
        if inside(x, y, b.0, b.1, b.2, b.3) { gui.find.field = i; return true; }
    }
    for i in 0..3 {
        let b = gui_find_check(r, gui.find.replace, i);
        if inside(x, y, b.0, b.1, b.2, b.3)
            && gui.find.hidden & (1 << i) == 0
            && gui.find.disabled & (1 << i) == 0
        {
            match i {
                0 => gui.find.down = !gui.find.down,
                1 => gui.find.match_case = !gui.find.match_case,
                _ => gui.find.whole = !gui.find.whole,
            }
            return true;
        }
    }
    let buttons = gui_find_buttons(r, gui.find.replace);
    for (i, b) in buttons.iter().enumerate() {
        if b.2 > 0 && inside(x, y, b.0, b.1, b.2, b.3) {
            let action = if gui.find.replace {
                [8, 16, 32, 64][i]
            } else if i == 0 { 8 } else { 64 };
            if action == 64 || gui.find.find_len > 0 { find_notify(gui, action); }
            return true;
        }
    }
    true
}
fn find_key(gui: &mut Gui, key: u8) {
    match key {
        27 => find_notify(gui, 64),
        10 => if gui.find.find_len > 0 { find_notify(gui, 8) },
        9 => {
            if gui.find.replace { gui.find.field = 1 - gui.find.field; }
            gui.generation += 1;
        }
        8 => {
            if gui.find.field == 0 {
                gui.find.find_len = gui.find.find_len.saturating_sub(1);
            } else {
                gui.find.with_len = gui.find.with_len.saturating_sub(1);
            }
            gui.generation += 1;
        }
        _ if (0x20..0x7f).contains(&key) => {
            let d = &mut gui.find;
            if d.field == 0 && d.find_len + 1 < d.find_cap.min(64) {
                d.find[d.find_len] = key; d.find_len += 1;
            } else if d.field == 1 && d.with_len + 1 < d.with_cap.min(64) {
                d.with[d.with_len] = key; d.with_len += 1;
            } else { return; }
            gui.generation += 1;
        }
        _ => {}
    }
}
/// FindTextA / ReplaceTextA over FINDREPLACEA in the public x64
/// layout (80 bytes), proved whole before anything goes up.
fn find_dialog(process: usize, state: &mut State, replace: bool, at: u64) -> u64 {
    if !state.gui.exists || !state.gui.visible || state.gui.minimized
        || state.gui.modal.active || state.gui.dialog.active
        || state.gui.color.active || state.gui.font.active
        || state.gui.find.active || state.gui.context_menu != 0
    {
        return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
    }
    let mut fr = [0u8; 80];
    if !copy_from_user(process, at, &mut fr) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    if dword(&fr, 0) != 80 || word(&fr, 8) != HWND {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let flags = dword(&fr, 24);
    // Direction, whole word and match case, and hiding or disabling
    // those three, are what this dialog honours; help, hooks and
    // templates are refused, and action bits are answers, never a
    // request.
    const ALLOWED: u32 = 0x0007 | 0x0400 | 0x0800 | 0x1000
        | 0x4000 | 0x8000 | 0x1_0000;
    if flags & !ALLOWED != 0 || word(&fr, 64) != 0 || word(&fr, 72) != 0 {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    let find_cap = u16::from_le_bytes(fr[48..50].try_into().unwrap()) as usize;
    let with_cap = u16::from_le_bytes(fr[50..52].try_into().unwrap()) as usize;
    if !(2..=256).contains(&find_cap) || (replace && !(2..=256).contains(&with_cap)) {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    if !writable_ok(process, at, 80)
        || !writable_ok(process, word(&fr, 32), find_cap as u64)
        || (replace && !writable_ok(process, word(&fr, 40), with_cap as u64))
    {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let mut d = NO_FIND_DIALOG;
    d.replace = replace;
    let Some(n) = user_string(process, word(&fr, 32), &mut d.find) else {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    };
    d.find_len = n;
    if replace {
        let Some(n) = user_string(process, word(&fr, 40), &mut d.with) else {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        };
        d.with_len = n;
    }
    if !ascii(&d.find[..d.find_len]) || !ascii(&d.with[..d.with_len])
        || d.find_len + 1 > find_cap || (replace && d.with_len + 1 > with_cap)
    {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    d.down = flags & 1 != 0;
    d.whole = flags & 2 != 0;
    d.match_case = flags & 4 != 0;
    d.disabled = (flags & 0x0400 != 0) as u32
        | if flags & 0x0800 != 0 { 2 } else { 0 }
        | if flags & 0x1000 != 0 { 4 } else { 0 };
    d.hidden = (flags & 0x4000 != 0) as u32
        | if flags & 0x8000 != 0 { 2 } else { 0 }
        | if flags & 0x1_0000 != 0 { 4 } else { 0 };
    d.active = true; d.focused = true; d.at = at;
    d.find_at = word(&fr, 32); d.with_at = word(&fr, 40);
    d.find_cap = find_cap; d.with_cap = with_cap;
    let Some(message) = registered_message(state, b"commdlg_FindReplace") else {
        return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
    };
    d.message = message;
    serial::write(if replace { b"win32 find: replace dialog up\n".as_slice() }
                  else { b"win32 find: find dialog up\n" });
    state.gui.find = d;
    state.gui.generation += 1;
    state.last_error = 0;
    GUI_FIND_HWND
}

/// A toolbar tooltip really showing: the button's client
/// rectangle and the text the program supplied for it (or its
/// label, when the program supplied none).
#[derive(Clone, Copy)]
pub struct GuiTooltip {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub text: [u8; 160],
    pub len: usize,
}

#[derive(Clone, Copy)]
pub struct GuiSnapshot {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub title: [u8; 96],
    pub title_len: usize,
    pub texts: [GuiText; 64],
    pub text_count: usize,
    pub rects: [(i32, i32, i32, i32); 64],
    pub rect_count: usize,
    pub controls: [GuiControl; MAX_CONTROLS],
    pub control_count: usize,
    pub message_box: Option<GuiMessageBox>,
    pub bitmap_front: usize,
    pub bitmap_w: i32,
    pub bitmap_h: i32,
    pub menu_h: i32,
    pub menu_bar: [GuiMenuItem; MAX_MENU_ITEMS],
    pub menu_bar_count: usize,
    pub menu_open: i32,
    pub menu_popup: [GuiMenuItem; MAX_MENU_ITEMS],
    pub menu_popup_count: usize,
    pub menu_sub_open: i32,
    pub menu_sub: [GuiMenuItem; MAX_MENU_ITEMS],
    pub menu_sub_count: usize,
    pub menu_hot: i32,
    pub menu_sub_hot: i32,
    pub dialog: Option<GuiFileDialog>,
    pub color: Option<GuiColorDialog>,
    pub font: Option<GuiFontDialog>,
    pub find: Option<GuiFindDialog>,
    pub sizable: bool,
    pub maximizable: bool,
    pub minimizable: bool,
    pub zoomed: bool,
    pub context: [GuiMenuItem; MAX_MENU_ITEMS],
    pub context_count: usize,
    pub context_rect: (i32, i32, i32, i32),
    pub context_hot: i32,
    pub client_w: i32,
    pub client_h: i32,
    /// The window's own bars, horizontal then vertical, with the
    /// geometry the client area really gave them.
    pub window_bars: [GuiControl; 2],
    pub window_bar_present: [bool; 2],
    pub tooltip: Option<GuiTooltip>,
    pub dwm_caption: u32,
    pub dwm_text: u32,
    pub dwm_border: u32,
    pub dwm_colors: u32,
    pub dwm_corner: u32,
    pub dwm_blur: bool,
    pub dwm_dark: bool,
}

/// One WM_DROPFILES waiting for GetMessage: the desktop task
/// cannot write the program's address space (its CR3 is not
/// loaded there), so the block is reserved whole at the drop
/// and laid in the program's own memory when the program
/// itself takes the message, as find_deliver does.
#[derive(Clone, Copy)]
struct PendingDrop {
    used: bool,
    address: u64,
    bytes: usize,
    x: i32,
    y: i32,
    count: usize,
    paths: [[u8; 64]; CLIPBOARD_FILE_MAX],
    lens: [usize; CLIPBOARD_FILE_MAX],
}
const NO_DROP: PendingDrop = PendingDrop {
    used: false, address: 0, bytes: 0, x: 0, y: 0, count: 0,
    paths: [[0; 64]; CLIPBOARD_FILE_MAX], lens: [0; CLIPBOARD_FILE_MAX],
};

#[derive(Clone, Copy)]
struct Gui {
    class_name: [u8; 32],
    class_len: usize,
    class_unicode: bool,
    unicode: bool,
    wndproc: u64,
    exists: bool,
    visible: bool,
    painting: bool,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    title: [u8; 96],
    title_len: usize,
    queue: [Message; 128],
    queue_len: usize,
    last_char: u32,
    mouse_x: i32,
    mouse_y: i32,
    texts: [GuiText; 64],
    text_count: usize,
    rects: [(i32, i32, i32, i32); 64],
    rect_count: usize,
    controls: [GuiControl; MAX_CONTROLS],
    next_control_generation: u32,
    focus: u64,
    pressed: u64,
    client_down: bool,
    modal: Modal,
    /// Bumped whenever the program changes what is on screen.
    generation: u64,
    paints: u64,
    /// Up to four window timers: (id, interval ticks, next tick).
    timers: [(u64, u64, u64); 4],
    bitmap_front: usize,
    bitmap_w: i32,
    bitmap_h: i32,
    /// Last list row clicked (handle, index, tick), for LBN_DBLCLK.
    last_row: (u64, i32, u64),
    menus: [GuiMenu; MAX_MENUS],
    next_menu_generation: u32,
    menu: u64,
    menu_open: i32,
    menu_sub_open: i32,
    menu_hot: i32,
    menu_sub_hot: i32,
    dialog: GuiFileDialog,
    color: GuiColorDialog,
    font: GuiFontDialog,
    find: GuiFindDialog,
    find_pending: [(GuiFindDialog, u32); 8],
    find_pending_len: usize,
    /// The EDIT a mouse drag is selecting in, or 0.
    selecting: u64,
    /// The TRACKBAR whose thumb a drag is moving, or 0.
    dragging: u64,
    style: u32,
    restore: (i32, i32, i32, i32),
    zoomed: bool,
    /// PLACE_* from main.rs: normal, maximised, a snapped half or
    /// quarter.  `zoomed` stays the maximised case of it, for
    /// IsZoomed, WM_SIZE and the frame button.
    placement: u8,
    /// In the Dock: still visible and running (timers and paints
    /// go on), simply not on the desktop until restored.
    minimized: bool,
    /// This minimised state is Win+M's own work, so Shift+Win+M
    /// may undo exactly it.  Any restore clears it; a manual
    /// minimise never sets it.
    minimized_by_win_m: bool,
    gdi: [GdiObject; MAX_GDI],
    next_gdi_generation: u32,
    dc: Dc,
    dc_saved: [Dc; 4],
    dc_saved_count: usize,
    mem_dcs: [MemDc; MAX_MEM_DCS],
    next_mem_generation: u32,
    bitmaps: [BitmapObject; MAX_BITMAPS],
    next_bitmap_generation: u32,
    window_dc: Dc,
    window_saved: [Dc; 4],
    window_saved_count: usize,
    window_dc_open: bool,
    /// The surface the running GDI call draws on (-1 none, 0 paint
    /// back, 1 window front, 2.. a bitmap, 10.. a default bitmap),
    /// its size, its memory-DC slot, and whether text and rectangles
    /// go straight into pixels instead of the paint record.
    dc_surface: i32,
    dc_w: i32,
    dc_h: i32,
    dc_mem: i32,
    dc_direct: bool,
    class_style: u32,
    /// The top-level window holds the mouse (SetCapture).
    capture: bool,
    /// Client buttons held: 1 left, 2 right, 4 middle.
    buttons_down: u8,
    /// Last client press (button, x, y, tick), for double clicks.
    last_press: (u8, i32, i32, u64),
    /// Pointer in screen coordinates, wherever it is.
    cursor: (i32, i32),
    gdi_ops: u64,
    paint_tsc: u64,
    context_menu: u64,
    context_at: (i32, i32),
    context_hot: i32,
    context_flags: u32,
    context_done: bool,
    context_result: u32,
    /// WS_HSCROLL then WS_VSCROLL, in the SCROLLBAR control's own
    /// record shape so one range, thumb and message path serves both.
    win_bars: [GuiControl; 2],
    /// DragAcceptFiles, or WS_EX_ACCEPTFILES at creation: the
    /// top-level window asked for WM_DROPFILES.  Never assumed.
    accept_files: bool,
    drops: [PendingDrop; 4],
    /// The one toolbar tooltip: which toolbar and button it
    /// belongs to, whether its TBN_GETINFOTIP is still with the
    /// program, whether it was already asked for this hover (so
    /// an empty answer or the auto-hide is not re-asked until
    /// the pointer moves to another button), and its text.
    tip_handle: u64,
    tip_index: i32,
    tip_id: i32,
    tip_pending: bool,
    tip_delivered: bool,
    tip_asked: bool,
    tip_shown: bool,
    tip_wide: bool,
    tip_text: [u8; 160],
    tip_len: usize,
    /// The toolbar drop-down button whose TBN_DROPDOWN is with
    /// the program (its menu may be up): it stays pressed until
    /// the menu finishes or the program takes its next message.
    drop_handle: u64,
    drop_index: i32,
    drop_delivered: bool,
    /// The one DTS_APPCANPARSE string with the program:
    /// DTN_USERSTRING is delivered, the program fills the
    /// NMDATETIMESTRING in its own page, and the answer is
    /// harvested at its next GetMessage, like a tooltip's.
    dtp_parse_handle: u64,
    dtp_parse_delivered: bool,
    /// DWM window attributes a program set (win_graphics.rs):
    /// caption/text/border colours as COLORREF with a present
    /// flag each, corner preference, extended-frame margins and
    /// blur-behind.  The compositor reads them from the snapshot
    /// and really draws the frame that way.
    dwm_caption: u32,
    dwm_text: u32,
    dwm_border: u32,
    dwm_colors: u32,
    dwm_corner: u32,
    dwm_margins: [i32; 4],
    dwm_blur: bool,
    dwm_dark: bool,
    dwm_attrs: [u32; 24],
}
const NO_GUI: Gui = Gui {
    class_name: [0; 32], class_len: 0, class_unicode: false,
    unicode: false, wndproc: 0, exists: false,
    visible: false, painting: false, x: 0, y: 0, w: 0, h: 0,
    title: [0; 96], title_len: 0, queue: [NO_MESSAGE; 128], queue_len: 0,
    last_char: 0, mouse_x: 0, mouse_y: 0, texts: [NO_TEXT; 64],
    text_count: 0, rects: [(0, 0, 0, 0); 64], rect_count: 0,
    controls: [NO_CONTROL; MAX_CONTROLS], next_control_generation: 1,
    focus: 0, pressed: 0, client_down: false, modal: NO_MODAL,
    generation: 0, paints: 0, timers: [(0, 0, 0); 4],
    bitmap_front: 0, bitmap_w: 0, bitmap_h: 0, last_row: (0, -1, 0),
    menus: [NO_MENU; MAX_MENUS], next_menu_generation: 1, menu: 0,
    menu_open: -1, menu_sub_open: -1, menu_hot: -1, menu_sub_hot: -1,
    dialog: NO_DIALOG, color: NO_COLOR, font: NO_FONT, find: NO_FIND_DIALOG, find_pending: [(NO_FIND_DIALOG, 0); 8], find_pending_len: 0, selecting: 0, dragging: 0, style: 0,
    restore: (0, 0, 0, 0), zoomed: false, placement: PLACE_NORMAL,
    minimized: false, minimized_by_win_m: false,
    gdi: [NO_GDI; MAX_GDI], next_gdi_generation: 1, dc: DEFAULT_DC,
    dc_saved: [DEFAULT_DC; 4], dc_saved_count: 0,
    mem_dcs: [NO_MEM_DC; MAX_MEM_DCS], next_mem_generation: 1,
    bitmaps: [NO_BITMAP; MAX_BITMAPS], next_bitmap_generation: 1,
    window_dc: DEFAULT_DC, window_saved: [DEFAULT_DC; 4],
    window_saved_count: 0, window_dc_open: false,
    dc_surface: -1, dc_w: 0, dc_h: 0, dc_mem: -1, dc_direct: false,
    class_style: 0, capture: false, buttons_down: 0, last_press: (0, 0, 0, 0),
    cursor: (0, 0), gdi_ops: 0, paint_tsc: 0,
    context_menu: 0, context_at: (0, 0), context_hot: -1,
    context_flags: 0, context_done: false, context_result: 0, win_bars: [NO_CONTROL; 2], accept_files: false, drops: [NO_DROP; 4],
    tip_handle: 0, tip_index: -1, tip_id: 0, tip_pending: false,
    tip_delivered: false,
    tip_asked: false, tip_shown: false, tip_wide: false,
    tip_text: [0; 160], tip_len: 0,
    drop_handle: 0, drop_index: -1, drop_delivered: false,
    dtp_parse_handle: 0, dtp_parse_delivered: false,
    dwm_caption: 0, dwm_text: 0, dwm_border: 0, dwm_colors: 0,
    dwm_corner: 0, dwm_margins: [0; 4], dwm_blur: true,
    dwm_dark: true, dwm_attrs: [0; 24],
};

fn control_handle(slot: usize, generation: u32) -> u64 {
    0x000f_2000 + ((generation as u64 & 0xffff) << 8) + (slot as u64 + 1) * 4
}

fn find_control(gui: &Gui, handle: u64) -> Option<usize> {
    gui.controls.iter().enumerate().position(|(i, c)| {
        c.used && control_handle(i, c.generation) == handle
    })
}

fn inside(x: i32, y: i32, rx: i32, ry: i32, rw: i32, rh: i32) -> bool {
    x >= rx && y >= ry && x < rx + rw && y < ry + rh
}

/// The one modal geometry, in client coordinates, shared by the
/// compositor and by hit-testing so the OK button drawn is the OK
/// button clicked.
fn modal_rect(gui: &Gui) -> (i32, i32, i32, i32) {
    let w = (client_w_of(gui) - 32).clamp(208, 380);
    let h = 158;
    let client_h = client_h_of(gui).max(h);
    ((client_w_of(gui) - w) / 2, (client_h - h) / 2, w, h)
}

/// The modal's buttons: one OK, or Yes and No side by side.  One
/// geometry for drawing and hit-testing, so the button drawn is the
/// button clicked.
pub fn modal_buttons(x: i32, y: i32, w: i32, h: i32, yesno: bool)
    -> [(i32, i32, i32, i32); 2]
{
    if yesno {
        let first = x + (w - 224) / 2;
        [(first, y + h - 54, 104, 38), (first + 120, y + h - 54, 104, 38)]
    } else {
        [(x + (w - 104) / 2, y + h - 54, 104, 38), (0, 0, 0, 0)]
    }
}

fn modal_button_rects(gui: &Gui) -> [(i32, i32, i32, i32); 2] {
    let (x, y, w, h) = modal_rect(gui);
    modal_buttons(x, y, w, h, gui.modal.yesno)
}

/// Printable ASCII, plus lines for a multiline edit: CRLF and CR
/// become \n in place, anything else is refused whole.
fn control_text(text: &mut [u8], len: usize, multiline: bool) -> Option<usize> {
    let (mut read, mut write) = (0, 0);
    while read < len {
        let b = text[read];
        read += 1;
        if multiline && (b == b'\n' || b == b'\r') {
            if b == b'\r' && read < len && text[read] == b'\n' { read += 1; }
            text[write] = b'\n';
        } else if (0x20..0x7f).contains(&b) {
            text[write] = b;
        } else {
            return None;
        }
        write += 1;
    }
    Some(write)
}


// ---- Unicode windows and controls -------------------------------------------
// The W doors an ordinary modern program actually uses --
// RegisterClassW, CreateWindowExW, GetMessageW/DispatchMessageW/
// DefWindowProcW, window text, MessageBoxW, SendMessageW and its
// dialog/post forms, the menu string calls and IsWindowUnicode --
// over the same one window and controls as the A doors.  Inside,
// text is UTF-8 (printable ASCII plus the Arabic Flow carries,
// wide_supported); a W call converts checked UTF-16 whole or
// refuses it whole (another script, a surrogate, a control), and
// an A read of Arabic text is refused rather than handed UTF-8
// dressed as a code page Flow does not have.  A window or control
// made through a W door is Unicode: the Arabic keyboard layout
// types real WM_CHAR units into it (lam-alef is two), its EDIT
// moves and deletes whole characters, and selection indices in W
// messages are characters.  Honest bounds: no other script, no
// tashkeel placement, no CF_UNICODETEXT clipboard format yet (the
// system clipboard itself already carries Arabic between Flow's
// editor and a Unicode EDIT), no IME, and the common file dialog
// stays ANSI.

pub fn gui_has_arabic(bytes: &[u8]) -> bool {
    core::str::from_utf8(bytes)
        .map(|s| s.chars().any(|c| (c as u32) >= 0x600))
        .unwrap_or(false)
}

fn utf8_supported(bytes: &[u8], multiline: bool) -> bool {
    core::str::from_utf8(bytes).map(|s| s.chars().all(|c| {
        (multiline && c == '\n')
            || ((c as u32) < 0x10000 && wide_supported(c as u32 as u16))
    })).unwrap_or(false)
}

/// One NUL-terminated UTF-16 string as checked UTF-8 in `out`
/// (room for the text, not a terminator: callers size their bounds
/// so the stored length stays inside).  CRLF/CR become \n in a
/// multiline control; a tab is kept only where `tab` says so.
fn user_wide_utf8(process: usize, at: u64, out: &mut [u8],
                  multiline: bool, tab: bool) -> Result<usize, u32> {
    static mut UNITS: [u16; 2048] = [0; 2048];
    let units = unsafe { &mut *ptr::addr_of_mut!(UNITS) };
    let bound = out.len().min(units.len());
    let n = user_wide_string(process, at, &mut units[..bound])
        .ok_or(ERROR_NOACCESS)?;
    let (mut read, mut len) = (0, 0);
    while read < n {
        let c = units[read];
        read += 1;
        let ch = if multiline && (c == 0x0d || c == 0x0a) {
            if c == 0x0d && read < n && units[read] == 0x0a { read += 1; }
            '\n'
        } else if tab && c == 0x09 {
            '\t'
        } else if wide_supported(c) {
            char::from_u32(c as u32).ok_or(ERROR_INVALID_PARAMETER)?
        } else {
            return Err(ERROR_INVALID_PARAMETER);
        };
        let mut buf = [0u8; 4];
        let piece = ch.encode_utf8(&mut buf).as_bytes();
        if len + piece.len() > out.len() {
            return Err(ERROR_INVALID_PARAMETER);
        }
        out[len..len + piece.len()].copy_from_slice(piece);
        len += piece.len();
    }
    Ok(len)
}

/// Characters in stored text (every stored character is one UTF-16
/// unit: the supported set is all in the BMP).
fn char_count(bytes: &[u8]) -> usize {
    core::str::from_utf8(bytes).map(|s| s.chars().count()).unwrap_or(0)
}

fn byte_at_char(bytes: &[u8], at: usize) -> usize {
    let Ok(s) = core::str::from_utf8(bytes) else { return 0 };
    s.char_indices().nth(at).map(|(i, _)| i).unwrap_or(bytes.len())
}

fn snap_boundary(bytes: &[u8], mut at: usize) -> usize {
    at = at.min(bytes.len());
    while at > 0 && bytes.get(at).is_some_and(|b| b & 0xc0 == 0x80) {
        at -= 1;
    }
    at
}

fn prev_boundary(bytes: &[u8], at: usize) -> usize {
    snap_boundary(bytes, at.min(bytes.len()).saturating_sub(1))
}

fn next_boundary(bytes: &[u8], at: usize) -> usize {
    let at = snap_boundary(bytes, at);
    core::str::from_utf8(&bytes[at..]).ok()
        .and_then(|s| s.chars().next())
        .map(|c| at + c.len_utf8())
        .unwrap_or(bytes.len())
}

/// Stored text out as UTF-16 with its terminator, at most `max`
/// units whole; the units copied, terminator not counted.
fn put_wide(process: usize, at: u64, bytes: &[u8], max: usize)
    -> Option<usize>
{
    if max == 0 { return None; }
    static mut OUT: [u8; 4096] = [0; 4096];
    let out = unsafe { &mut *ptr::addr_of_mut!(OUT) };
    let s = core::str::from_utf8(bytes).ok()?;
    let mut n = 0;
    for c in s.chars() {
        if n + 1 >= max || (n + 1) * 2 > out.len() { break; }
        out[n * 2..n * 2 + 2]
            .copy_from_slice(&(c as u32 as u16).to_le_bytes());
        n += 1;
    }
    out[n * 2..n * 2 + 2].copy_from_slice(&0u16.to_le_bytes());
    copy_to_user(process, at, &out[..(n + 1) * 2]).then_some(n)
}

/// The shaped width of stored text in Flow's UI font, the same
/// measure the compositor draws with, so a menu bar, a click and a
/// caret can never disagree about Arabic.
pub fn gui_ui_width(bytes: &[u8]) -> i32 {
    let Ok(s) = core::str::from_utf8(bytes) else { return 0 };
    let mut wide = [0u16; 160];
    let mut n = 0;
    for c in s.chars() {
        if n >= wide.len() { break; }
        wide[n] = c as u32 as u16;
        n += 1;
    }
    let mut visual = [0u16; 192];
    let m = arabic::visual_order(&wide[..n], gui_has_arabic(bytes), &mut visual);
    visual[..m].iter().map(|&cp| {
        if cp < 128 {
            font::UI.glyph(cp as u8).map_or(0, |g| g.advance as i32)
        } else {
            arabic_font::CODEPOINTS.iter().position(|&c| c == cp)
                .and_then(|i| arabic_font::AR_UI.glyphs.get(i))
                .map_or(0, |g| g.advance as i32)
        }
    }).sum()
}



// ---- the system clipboard, and text selection in an EDIT -------------------
//
// One clipboard for the whole system, in RAM only: Flow's own text
// editor and a Windows program's EDIT copy and paste through the
// same bytes, and it survives a program closing, never a reboot,
// and is never written to disk or logged (lengths only).  Inside it
// is UTF-8 with \n lines, to 8 KiB, so the editor's Arabic travels
// whole; the Win32 door is CF_TEXT, so text a Windows ANSI control
// cannot spell is simply not available there rather than mangled,
// and CRLF is what CF_TEXT hands a program.  Beside the text sits
// one CF_BITMAP picture (32-bit, to a full client 1600x854, kernel
// BSS never mapped into ring 3): SetClipboardData takes a deselected
// program bitmap whole, GetClipboardData hands the caller a
// system-owned snapshot it may select and read but never delete or
// write through SetDIBits, and the picture survives the program that
// copied it closing, never a reboot.  The same picture answers as
// CF_DIB too, as on Windows: a program may hand over a packed DIB
// (a 40-byte BITMAPINFOHEADER and uncompressed 24/32-bit BI_RGB
// rows, top-down or bottom-up, inside the same 1600x854 bound) in a
// global block the system takes, and whichever door put the picture
// there the other door reads it back -- CF_DIB as a system-owned
// 24-bit bottom-up block, so a program that only speaks DIBs and one
// that only speaks bitmaps really exchange a picture.  Palette,
// compressed, 16-bit, V4/V5 and CF_DIBV5 are refused, never
// approximated, and a DIB block that does not fit the caller's 4 MiB
// heap arena is an honest out-of-memory.  An ordinary user copy
// replaces the whole clipboard, as on Windows; the API formats
// coexist after one EmptyClipboard until the next.  Files sit
// beside them as CF_HDROP paths (below), and Flow's Files keeps
// its text when files are copied.  No HTML, delayed rendering or
// clipboard history (Win+V): the last eight copies, text, file
// lists and pictures together, RAM only, deduplicated to the
// front, with pinned entries exempt from eviction.  A file entry
// is the same bounded CF_HDROP list (sixteen FLOWDATA paths and
// its copy/cut effect), never the files' bytes.  Picture entries
// hold their real pixels in one bounded 16 MiB pool shared by
// the whole history (four full 1280x800 screenshots, or more
// smaller pictures), compacted as entries leave; when pinned
// pictures fill the pool a new picture still lands on the
// clipboard itself, the history is left whole, and the panel
// says why it was not kept instead of dropping a pinned one.
//
// An EDIT selection is an anchor and the caret: Shift with the
// arrows/Home/End, a mouse press and drag at the glyphs actually
// drawn, Ctrl+A, and typing, Backspace or Delete replacing what is
// selected, as an ordinary edit does.  Paste is whole or nothing:
// text that does not fit, carries lines into a single-line edit, or
// is not printable ASCII changes nothing.

pub const CLIPBOARD_MAX: usize = 8192;
pub const CLIPBOARD_HISTORY_MAX: usize = 8;
pub const CLIPBOARD_HISTORY_TEXT: u8 = 0;
pub const CLIPBOARD_HISTORY_FILES: u8 = 1;
pub const CLIPBOARD_HISTORY_IMAGE: u8 = 2;
/// Pixels, not bytes: 4,194,304 u32s are the 16 MiB pool above.
pub const CLIPBOARD_HISTORY_IMAGE_POOL: usize = 2_097_152; // 8 MiB
static mut CLIPBOARD: [u8; CLIPBOARD_MAX] = [0; CLIPBOARD_MAX];
static mut CLIPBOARD_HISTORY: [[u8; CLIPBOARD_MAX]; CLIPBOARD_HISTORY_MAX] =
    [[0; CLIPBOARD_MAX]; CLIPBOARD_HISTORY_MAX];
static mut CLIPBOARD_HISTORY_LENS: [usize; CLIPBOARD_HISTORY_MAX] =
    [0; CLIPBOARD_HISTORY_MAX];
static mut CLIPBOARD_HISTORY_PINNED: [bool; CLIPBOARD_HISTORY_MAX] =
    [false; CLIPBOARD_HISTORY_MAX];
static mut CLIPBOARD_HISTORY_KINDS: [u8; CLIPBOARD_HISTORY_MAX] =
    [CLIPBOARD_HISTORY_TEXT; CLIPBOARD_HISTORY_MAX];
// The file side of each entry; CLIPBOARD_FILE_MAX is declared
// with the live file clipboard just below, and is sixteen.
static mut CLIPBOARD_HISTORY_PATHS:
    [[[u8; 64]; 16]; CLIPBOARD_HISTORY_MAX] =
    [[[0; 64]; 16]; CLIPBOARD_HISTORY_MAX];
static mut CLIPBOARD_HISTORY_PATH_LENS: [[usize; 16]; CLIPBOARD_HISTORY_MAX] =
    [[0; 16]; CLIPBOARD_HISTORY_MAX];
static mut CLIPBOARD_HISTORY_FILE_COUNTS: [usize; CLIPBOARD_HISTORY_MAX] =
    [0; CLIPBOARD_HISTORY_MAX];
static mut CLIPBOARD_HISTORY_FILE_CUT: [bool; CLIPBOARD_HISTORY_MAX] =
    [false; CLIPBOARD_HISTORY_MAX];
static mut CLIPBOARD_HISTORY_FILE_WIDE: [bool; CLIPBOARD_HISTORY_MAX] =
    [false; CLIPBOARD_HISTORY_MAX];
static mut CLIPBOARD_HISTORY_IMAGE_W: [usize; CLIPBOARD_HISTORY_MAX] =
    [0; CLIPBOARD_HISTORY_MAX];
static mut CLIPBOARD_HISTORY_IMAGE_H: [usize; CLIPBOARD_HISTORY_MAX] =
    [0; CLIPBOARD_HISTORY_MAX];
static mut CLIPBOARD_HISTORY_IMAGE_OFF: [usize; CLIPBOARD_HISTORY_MAX] =
    [0; CLIPBOARD_HISTORY_MAX];
static mut CLIPBOARD_HISTORY_IMAGE_PIXELS:
    [u32; CLIPBOARD_HISTORY_IMAGE_POOL] =
    [0; CLIPBOARD_HISTORY_IMAGE_POOL];
static mut CLIPBOARD_HISTORY_IMAGE_BLOCKED: bool = false;
static mut CLIPBOARD_HISTORY_COUNT: usize = 0;
static mut CLIPBOARD_HISTORY_TMP: [u8; CLIPBOARD_MAX] = [0; CLIPBOARD_MAX];
static mut CLIPBOARD_LEN: usize = 0;
static mut CLIPBOARD_HAS: bool = false;
static mut CLIPBOARD_SEQ: u32 = 0;
static mut CLIPBOARD_PIXELS: [u32; GUI_BITMAP_STRIDE * GUI_BITMAP_H] =
    [0; GUI_BITMAP_STRIDE * GUI_BITMAP_H];
static mut CLIPBOARD_IMAGE: Option<(i32, i32)> = None;
// CF_HDROP: at most sixteen absolute FLOWDATA paths, RAM only.
// Paths are stored normalised (no drive, `/` separators); the
// Win32 door spells them `C:\...` again, ANSI or UTF-16 as they
// were handed over.  The one registered format is Preferred
// DropEffect, so a cut is a move and never silently a copy.
pub const CLIPBOARD_FILE_MAX: usize = 16;
static mut CLIPBOARD_FILES: [[u8; 64]; CLIPBOARD_FILE_MAX] =
    [[0; 64]; CLIPBOARD_FILE_MAX];
static mut CLIPBOARD_FILE_LENS: [usize; CLIPBOARD_FILE_MAX] = [0; CLIPBOARD_FILE_MAX];
static mut CLIPBOARD_FILE_COUNT: usize = 0;
static mut CLIPBOARD_FILES_WIDE: bool = false;
static mut CLIPBOARD_DROP_EFFECT: Option<u32> = None;
static mut CLIPBOARD_FILE_SEQ: u32 = 0;

pub fn clipboard_file_sequence() -> u32 {
    unsafe { *ptr::addr_of!(CLIPBOARD_FILE_SEQ) }
}

fn clipboard_files_changed() {
    unsafe {
        *ptr::addr_of_mut!(CLIPBOARD_FILE_SEQ) =
            (*ptr::addr_of!(CLIPBOARD_FILE_SEQ)).wrapping_add(1);
        *ptr::addr_of_mut!(CLIPBOARD_SEQ) =
            (*ptr::addr_of!(CLIPBOARD_SEQ)).wrapping_add(1);
    }
}

fn hdrop_path_ok(path: &[u8]) -> bool {
    // The account verifier, Mozilla's roots and the trash never
    // travel as clipboard paths, here or through Files.
    let first = path.split(|&b| b == b'/').next().unwrap_or(&[]);
    !path.eq_ignore_ascii_case(b"FLOWACCT.DAT")
        && !first.eq_ignore_ascii_case(b"FLOWCA")
        && !first.eq_ignore_ascii_case(b"FLOWTRSH")
}

fn clipboard_files_store(paths: &[[u8; 64]], lens: &[usize], wide: bool) {
    unsafe {
        let out = &mut *ptr::addr_of_mut!(CLIPBOARD_FILES);
        let out_lens = &mut *ptr::addr_of_mut!(CLIPBOARD_FILE_LENS);
        for i in 0..CLIPBOARD_FILE_MAX {
            if i < paths.len() {
                out[i] = paths[i];
                out_lens[i] = lens[i];
            } else {
                out[i] = [0; 64];
                out_lens[i] = 0;
            }
        }
        *ptr::addr_of_mut!(CLIPBOARD_FILE_COUNT) = paths.len();
        *ptr::addr_of_mut!(CLIPBOARD_FILES_WIDE) = wide;
    }
    clipboard_files_changed();
}

/// Flow's Files copied or cut rows: expose the same rows to a
/// Windows program as CF_HDROP when they fit its bounds, and
/// clear any older file list when they do not, so a program can
/// never paste yesterday's selection.  Text and pictures stay,
/// as Files has always promised.  Returns the file sequence the
/// desktop should remember.
pub fn clipboard_files_from_desktop(
    paths: &[[u8; 64]],
    lens: &[usize],
    cut: bool,
) -> u32 {
    let fits = !paths.is_empty()
        && paths.len() <= CLIPBOARD_FILE_MAX
        && lens.len() == paths.len()
        && paths.iter().zip(lens).all(|(p, &n)| {
            (1..=60).contains(&n) && hdrop_path_ok(&p[..n])
        });
    unsafe {
        *ptr::addr_of_mut!(CLIPBOARD_DROP_EFFECT) =
            fits.then_some(if cut { 2 } else { 1 });
    }
    if fits {
        clipboard_files_store(paths, lens, true);
        // The same copy or cut in the Win+V history, so an older
        // file list can be pasted again after newer copies.
        clipboard_history_push_files(paths, lens, cut, true);
    } else {
        clipboard_files_store(&[], &[], false);
    }
    clipboard_file_sequence()
}

/// The file list a Windows program (or Files itself) left, for
/// Flow's Files to paste: the normalised FLOWDATA paths, whether
/// Preferred DropEffect says move (2; no effect is a copy, as on
/// Windows), and the sequence they were read at, so a finished cut
/// can clear this list and never a newer one.  The caller takes
/// the desktop's short lock, as for the text clipboard.
pub fn clipboard_files_snapshot()
    -> ([[u8; 64]; CLIPBOARD_FILE_MAX], [usize; CLIPBOARD_FILE_MAX], usize, bool, u32)
{
    unsafe {
        (
            *ptr::addr_of!(CLIPBOARD_FILES),
            *ptr::addr_of!(CLIPBOARD_FILE_LENS),
            *ptr::addr_of!(CLIPBOARD_FILE_COUNT),
            *ptr::addr_of!(CLIPBOARD_DROP_EFFECT) == Some(2),
            *ptr::addr_of!(CLIPBOARD_FILE_SEQ),
        )
    }
}

/// A cut Files really finished leaves the clipboard, but only
/// the list it pasted: if a program put a newer list there while
/// the disk was moving, that list is not Files' to erase.  Text
/// and pictures stay.
pub fn clipboard_files_clear_if(sequence: u32) {
    unsafe {
        if *ptr::addr_of!(CLIPBOARD_FILE_SEQ) != sequence {
            return;
        }
        *ptr::addr_of_mut!(CLIPBOARD_FILES) = [[0; 64]; CLIPBOARD_FILE_MAX];
        *ptr::addr_of_mut!(CLIPBOARD_FILE_LENS) = [0; CLIPBOARD_FILE_MAX];
        *ptr::addr_of_mut!(CLIPBOARD_FILE_COUNT) = 0;
        *ptr::addr_of_mut!(CLIPBOARD_FILES_WIDE) = false;
        *ptr::addr_of_mut!(CLIPBOARD_DROP_EFFECT) = None;
    }
    clipboard_files_changed();
}


/// Shift every history field of entries `0..victim` down one,
/// so a new entry can take the front and the victim (the oldest
/// unpinned entry, or the first free slot) leaves.  Entries
/// below the victim stay where they are, pinned or not.
unsafe fn clipboard_history_shift_down(victim: usize) {
    if victim == 0 {
        return;
    }
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY)).copy_within(0..victim, 1);
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_LENS)).copy_within(0..victim, 1);
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_PINNED)).copy_within(0..victim, 1);
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_KINDS)).copy_within(0..victim, 1);
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_PATHS)).copy_within(0..victim, 1);
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_PATH_LENS))
        .copy_within(0..victim, 1);
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_FILE_COUNTS))
        .copy_within(0..victim, 1);
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_FILE_CUT))
        .copy_within(0..victim, 1);
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_FILE_WIDE))
        .copy_within(0..victim, 1);
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_W))
        .copy_within(0..victim, 1);
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_H))
        .copy_within(0..victim, 1);
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_OFF))
        .copy_within(0..victim, 1);
}

unsafe fn clipboard_history_clear_entry(at: usize) {
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY))[at] = [0; CLIPBOARD_MAX];
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_LENS))[at] = 0;
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_PINNED))[at] = false;
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_KINDS))[at] =
        CLIPBOARD_HISTORY_TEXT;
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_PATHS))[at] = [[0; 64]; 16];
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_PATH_LENS))[at] = [0; 16];
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_FILE_COUNTS))[at] = 0;
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_FILE_CUT))[at] = false;
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_FILE_WIDE))[at] = false;
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_W))[at] = 0;
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_H))[at] = 0;
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_OFF))[at] = 0;
}

/// Make room at the front for one new entry.  False when all
/// eight are pinned: the clipboard itself still changes, but
/// the history is left exactly as it was rather than dropping
/// a pinned entry in silence.
unsafe fn clipboard_history_make_room() -> bool {
    let count = *ptr::addr_of!(CLIPBOARD_HISTORY_COUNT);
    let victim = if count < CLIPBOARD_HISTORY_MAX {
        count
    } else {
        match (0..count)
            .rev()
            .find(|&i| !(*ptr::addr_of!(CLIPBOARD_HISTORY_PINNED))[i])
        {
            Some(at) => at,
            None => return false,
        }
    };
    clipboard_history_shift_down(victim);
    clipboard_history_clear_entry(0);
    *ptr::addr_of_mut!(CLIPBOARD_HISTORY_COUNT) =
        (count + 1).min(CLIPBOARD_HISTORY_MAX);
    true
}

/// The same copy again only moves to the front, keeping its pin.
unsafe fn clipboard_history_move_to_front(at: usize) {
    if at == 0 {
        return;
    }
    let len = (*ptr::addr_of!(CLIPBOARD_HISTORY_LENS))[at];
    let tmp = &mut *ptr::addr_of_mut!(CLIPBOARD_HISTORY_TMP);
    tmp[..len].copy_from_slice(
        &(&*ptr::addr_of!(CLIPBOARD_HISTORY))[at][..len],
    );
    let pinned = (*ptr::addr_of!(CLIPBOARD_HISTORY_PINNED))[at];
    let kind = (*ptr::addr_of!(CLIPBOARD_HISTORY_KINDS))[at];
    let paths = (*ptr::addr_of!(CLIPBOARD_HISTORY_PATHS))[at];
    let path_lens = (*ptr::addr_of!(CLIPBOARD_HISTORY_PATH_LENS))[at];
    let file_count = (*ptr::addr_of!(CLIPBOARD_HISTORY_FILE_COUNTS))[at];
    let cut = (*ptr::addr_of!(CLIPBOARD_HISTORY_FILE_CUT))[at];
    let wide = (*ptr::addr_of!(CLIPBOARD_HISTORY_FILE_WIDE))[at];
    let image_w = (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_W))[at];
    let image_h = (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_H))[at];
    let image_off = (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_OFF))[at];
    clipboard_history_shift_down(at);
    clipboard_history_clear_entry(0);
    let tmp = &*ptr::addr_of!(CLIPBOARD_HISTORY_TMP);
    (&mut (&mut *ptr::addr_of_mut!(CLIPBOARD_HISTORY))[0])[..len]
        .copy_from_slice(&tmp[..len]);
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_LENS))[0] = len;
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_PINNED))[0] = pinned;
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_KINDS))[0] = kind;
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_PATHS))[0] = paths;
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_PATH_LENS))[0] = path_lens;
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_FILE_COUNTS))[0] = file_count;
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_FILE_CUT))[0] = cut;
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_FILE_WIDE))[0] = wide;
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_W))[0] = image_w;
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_H))[0] = image_h;
    (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_OFF))[0] = image_off;
}

/// Remember one text copy at the front of the Win+V history.
/// RAM only, never logged.
fn clipboard_history_push(bytes: &[u8]) {
    if bytes.is_empty() || bytes.len() > CLIPBOARD_MAX {
        return;
    }
    unsafe {
        let count = *ptr::addr_of!(CLIPBOARD_HISTORY_COUNT);
        let existing = (0..count).find(|&i| {
            (*ptr::addr_of!(CLIPBOARD_HISTORY_KINDS))[i]
                == CLIPBOARD_HISTORY_TEXT
                && (*ptr::addr_of!(CLIPBOARD_HISTORY_LENS))[i] == bytes.len()
                && &(&*ptr::addr_of!(CLIPBOARD_HISTORY))[i][..bytes.len()]
                    == bytes
        });
        if let Some(at) = existing {
            clipboard_history_move_to_front(at);
            return;
        }
        if !clipboard_history_make_room() {
            return;
        }
        (&mut (&mut *ptr::addr_of_mut!(CLIPBOARD_HISTORY))[0])[..bytes.len()]
            .copy_from_slice(bytes);
        (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_LENS))[0] = bytes.len();
        (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_KINDS))[0] =
            CLIPBOARD_HISTORY_TEXT;
    }
}

/// Remember one file copy or cut at the front of the history:
/// the bounded path list and its effect, never file bytes.
/// The same paths with the same effect only move to the front;
/// a copy and a cut of the same rows are different entries,
/// because pasting them does different things.
fn clipboard_history_push_files(
    paths: &[[u8; 64]],
    lens: &[usize],
    cut: bool,
    wide: bool,
) {
    if paths.is_empty() || paths.len() > CLIPBOARD_FILE_MAX
        || lens.len() != paths.len()
    {
        return;
    }
    unsafe {
        let count = *ptr::addr_of!(CLIPBOARD_HISTORY_COUNT);
        let existing = (0..count).find(|&i| {
            (*ptr::addr_of!(CLIPBOARD_HISTORY_KINDS))[i]
                == CLIPBOARD_HISTORY_FILES
                && (*ptr::addr_of!(CLIPBOARD_HISTORY_FILE_COUNTS))[i]
                    == paths.len()
                && (*ptr::addr_of!(CLIPBOARD_HISTORY_FILE_CUT))[i] == cut
                && (0..paths.len()).all(|j| {
                    let n = lens[j];
                    (*ptr::addr_of!(CLIPBOARD_HISTORY_PATH_LENS))[i][j] == n
                        && (&(&*ptr::addr_of!(CLIPBOARD_HISTORY_PATHS))[i][j][..n])
                            .eq_ignore_ascii_case(&paths[j][..n])
                })
        });
        if let Some(at) = existing {
            clipboard_history_move_to_front(at);
            return;
        }
        if !clipboard_history_make_room() {
            return;
        }
        for j in 0..paths.len() {
            (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_PATHS))[0][j] = paths[j];
            (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_PATH_LENS))[0][j] = lens[j];
        }
        (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_FILE_COUNTS))[0] = paths.len();
        (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_FILE_CUT))[0] = cut;
        (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_FILE_WIDE))[0] = wide;
        (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_KINDS))[0] =
            CLIPBOARD_HISTORY_FILES;
    }
}


/// Pixels the picture entries hold right now.
unsafe fn clipboard_history_image_used() -> usize {
    let count = *ptr::addr_of!(CLIPBOARD_HISTORY_COUNT);
    (0..count)
        .filter(|&i| {
            (*ptr::addr_of!(CLIPBOARD_HISTORY_KINDS))[i]
                == CLIPBOARD_HISTORY_IMAGE
        })
        .map(|i| {
            (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_W))[i]
                * (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_H))[i]
        })
        .sum()
}

/// Slide the picture pool shut over the holes forgotten and
/// evicted entries left.  Entries are visited in pool order, so
/// the write cursor never passes a picture not yet moved.
unsafe fn clipboard_history_image_compact() {
    let count = *ptr::addr_of!(CLIPBOARD_HISTORY_COUNT);
    let mut order = [0usize; CLIPBOARD_HISTORY_MAX];
    let mut n = 0;
    for i in 0..count {
        if (*ptr::addr_of!(CLIPBOARD_HISTORY_KINDS))[i]
            == CLIPBOARD_HISTORY_IMAGE
        {
            order[n] = i;
            n += 1;
        }
    }
    for i in 1..n {
        let mut j = i;
        while j > 0
            && (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_OFF))[order[j]]
                < (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_OFF))[order[j - 1]]
        {
            order.swap(j, j - 1);
            j -= 1;
        }
    }
    let mut cursor = 0;
    for &i in &order[..n] {
        let len = (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_W))[i]
            * (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_H))[i];
        let off = (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_OFF))[i];
        if off != cursor {
            (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_PIXELS))
                .copy_within(off..off + len, cursor);
            (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_OFF))[i] = cursor;
        }
        cursor += len;
    }
}

/// Remember the picture now on the clipboard itself at the front
/// of the history, pixels and all.  The same picture again only
/// moves to the front.  Room comes from the oldest unpinned
/// entries, pictures first when the pool is what is full; when
/// pinned entries leave no room the history is left exactly as
/// it was and the panel is told, never a pinned picture dropped
/// in silence.  The clipboard itself is never touched here.
fn clipboard_history_push_image() -> bool {
    unsafe {
        let Some((w, h)) = *ptr::addr_of!(CLIPBOARD_IMAGE) else {
            return false;
        };
        let (w, h) = (w as usize, h as usize);
        let need = w * h;
        if need == 0 || need > CLIPBOARD_HISTORY_IMAGE_POOL {
            *ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_BLOCKED) = true;
            return false;
        }
        let count = *ptr::addr_of!(CLIPBOARD_HISTORY_COUNT);
        let existing = (0..count).find(|&i| {
            if (*ptr::addr_of!(CLIPBOARD_HISTORY_KINDS))[i]
                != CLIPBOARD_HISTORY_IMAGE
                || (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_W))[i] != w
                || (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_H))[i] != h
            {
                return false;
            }
            let off = (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_OFF))[i];
            let pool = &*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_PIXELS);
            let live = &*ptr::addr_of!(CLIPBOARD_PIXELS);
            (0..h).all(|y| {
                pool[off + y * w..off + y * w + w]
                    == live[y * GUI_BITMAP_STRIDE..y * GUI_BITMAP_STRIDE + w]
            })
        });
        if let Some(at) = existing {
            clipboard_history_move_to_front(at);
            *ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_BLOCKED) = false;
            return true;
        }
        // A slot must be reachable before anything is evicted for
        // pool room, so a refused picture changes nothing.
        if count >= CLIPBOARD_HISTORY_MAX
            && (0..count).all(|i| {
                (*ptr::addr_of!(CLIPBOARD_HISTORY_PINNED))[i]
            })
        {
            *ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_BLOCKED) = true;
            return false;
        }
        while clipboard_history_image_used() + need
            > CLIPBOARD_HISTORY_IMAGE_POOL
        {
            let count = *ptr::addr_of!(CLIPBOARD_HISTORY_COUNT);
            let victim = (0..count).rev().find(|&i| {
                (*ptr::addr_of!(CLIPBOARD_HISTORY_KINDS))[i]
                    == CLIPBOARD_HISTORY_IMAGE
                    && !(*ptr::addr_of!(CLIPBOARD_HISTORY_PINNED))[i]
            });
            match victim {
                Some(at) => {
                    clipboard_history_remove(at);
                }
                None => {
                    *ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_BLOCKED) =
                        true;
                    return false;
                }
            }
        }
        if !clipboard_history_make_room() {
            *ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_BLOCKED) = true;
            return false;
        }
        clipboard_history_image_compact();
        let off = clipboard_history_image_used();
        {
            let pool = &mut *ptr::addr_of_mut!(
                CLIPBOARD_HISTORY_IMAGE_PIXELS
            );
            let live = &*ptr::addr_of!(CLIPBOARD_PIXELS);
            for y in 0..h {
                pool[off + y * w..off + y * w + w].copy_from_slice(
                    &live[y * GUI_BITMAP_STRIDE
                        ..y * GUI_BITMAP_STRIDE + w],
                );
            }
        }
        (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_KINDS))[0] =
            CLIPBOARD_HISTORY_IMAGE;
        (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_W))[0] = w;
        (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_H))[0] = h;
        (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_OFF))[0] = off;
        *ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_BLOCKED) = false;
        true
    }
}

/// The newest picture copy could not be kept because pinned
/// entries fill the history or its picture pool.
pub fn clipboard_history_image_blocked() -> bool {
    unsafe { *ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_BLOCKED) }
}

/// A picture entry's real size, or None for text, files or no
/// such entry.
pub fn clipboard_history_image(index: usize) -> Option<(usize, usize)> {
    unsafe {
        if index >= *ptr::addr_of!(CLIPBOARD_HISTORY_COUNT)
            || (*ptr::addr_of!(CLIPBOARD_HISTORY_KINDS))[index]
                != CLIPBOARD_HISTORY_IMAGE
        {
            return None;
        }
        Some((
            (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_W))[index],
            (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_H))[index],
        ))
    }
}

/// One picture entry sampled nearest-neighbour into `out`, row
/// by row at `tw` by `th` pixels, for the panel's thumbnail.
/// The entry's own pixels are never scaled or touched.
pub fn clipboard_history_image_thumb(
    index: usize,
    tw: usize,
    th: usize,
    out: &mut [u32],
) -> bool {
    let Some((w, h)) = clipboard_history_image(index) else {
        return false;
    };
    if tw == 0 || th == 0 || out.len() < tw * th {
        return false;
    }
    unsafe {
        let off = (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_OFF))[index];
        let pool = &*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_PIXELS);
        for y in 0..th {
            let sy = y * h / th;
            for x in 0..tw {
                out[y * tw + x] = pool[off + sy * w + x * w / tw];
            }
        }
    }
    true
}

/// A Preferred DropEffect that arrives after its CF_HDROP, as
/// ordinary programs send them: the front file entry is that
/// same list, so its effect is corrected in place instead of
/// the history gaining a copy entry and a cut entry for one
/// user action.  An older duplicate of the corrected entry
/// goes, so the list still appears once.
fn clipboard_history_correct_effect(cut: bool) {
    unsafe {
        let count = *ptr::addr_of!(CLIPBOARD_HISTORY_COUNT);
        if count == 0
            || (*ptr::addr_of!(CLIPBOARD_HISTORY_KINDS))[0]
                != CLIPBOARD_HISTORY_FILES
            || (*ptr::addr_of!(CLIPBOARD_HISTORY_FILE_CUT))[0] == cut
        {
            return;
        }
        let paths = (*ptr::addr_of!(CLIPBOARD_HISTORY_PATHS))[0];
        let lens = (*ptr::addr_of!(CLIPBOARD_HISTORY_PATH_LENS))[0];
        let files = (*ptr::addr_of!(CLIPBOARD_HISTORY_FILE_COUNTS))[0];
        // Only when the live clipboard still holds this list.
        if *ptr::addr_of!(CLIPBOARD_FILE_COUNT) != files
            || !(0..files).all(|j| {
                (*ptr::addr_of!(CLIPBOARD_FILE_LENS))[j] == lens[j]
                    && (&(&*ptr::addr_of!(CLIPBOARD_FILES))[j][..lens[j]])
                        .eq_ignore_ascii_case(&paths[j][..lens[j]])
            })
        {
            return;
        }
        (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_FILE_CUT))[0] = cut;
        let duplicate = (1..count).find(|&i| {
            (*ptr::addr_of!(CLIPBOARD_HISTORY_KINDS))[i]
                == CLIPBOARD_HISTORY_FILES
                && (*ptr::addr_of!(CLIPBOARD_HISTORY_FILE_COUNTS))[i] == files
                && (*ptr::addr_of!(CLIPBOARD_HISTORY_FILE_CUT))[i] == cut
                && (0..files).all(|j| {
                    (*ptr::addr_of!(CLIPBOARD_HISTORY_PATH_LENS))[i][j]
                        == lens[j]
                        && (&(&*ptr::addr_of!(CLIPBOARD_HISTORY_PATHS))[i][j]
                            [..lens[j]])
                            .eq_ignore_ascii_case(&paths[j][..lens[j]])
                })
        });
        if let Some(at) = duplicate {
            clipboard_history_remove(at);
        }
    }
}

pub fn clipboard_history_count() -> usize {
    unsafe { *ptr::addr_of!(CLIPBOARD_HISTORY_COUNT) }
}

/// What entry `index` is: CLIPBOARD_HISTORY_TEXT,
/// CLIPBOARD_HISTORY_FILES or CLIPBOARD_HISTORY_IMAGE, or 255
/// when there is no such entry.
pub fn clipboard_history_kind(index: usize) -> u8 {
    unsafe {
        if index >= *ptr::addr_of!(CLIPBOARD_HISTORY_COUNT) {
            return 255;
        }
        (*ptr::addr_of!(CLIPBOARD_HISTORY_KINDS))[index]
    }
}

/// The file list of entry `index`: its paths, their lengths,
/// how many, and whether pasting it moves (a cut) or copies.
/// Count is zero for a text entry or no entry.
pub fn clipboard_history_files(
    index: usize,
) -> ([[u8; 64]; CLIPBOARD_FILE_MAX], [usize; CLIPBOARD_FILE_MAX], usize, bool)
{
    unsafe {
        if index >= *ptr::addr_of!(CLIPBOARD_HISTORY_COUNT)
            || (*ptr::addr_of!(CLIPBOARD_HISTORY_KINDS))[index]
                != CLIPBOARD_HISTORY_FILES
        {
            return ([[0; 64]; CLIPBOARD_FILE_MAX],
                    [0; CLIPBOARD_FILE_MAX], 0, false);
        }
        (
            (*ptr::addr_of!(CLIPBOARD_HISTORY_PATHS))[index],
            (*ptr::addr_of!(CLIPBOARD_HISTORY_PATH_LENS))[index],
            (*ptr::addr_of!(CLIPBOARD_HISTORY_FILE_COUNTS))[index],
            (*ptr::addr_of!(CLIPBOARD_HISTORY_FILE_CUT))[index],
        )
    }
}

pub fn clipboard_history_pinned(index: usize) -> bool {
    unsafe {
        index < *ptr::addr_of!(CLIPBOARD_HISTORY_COUNT)
            && (*ptr::addr_of!(CLIPBOARD_HISTORY_PINNED))[index]
    }
}

/// Pin or unpin one history entry.  Returns the new state, or
/// None when there is no such entry.  Pinning never reorders the
/// history; it only exempts the entry from eviction.
pub fn clipboard_history_toggle_pin(index: usize) -> Option<bool> {
    unsafe {
        if index >= *ptr::addr_of!(CLIPBOARD_HISTORY_COUNT) {
            return None;
        }
        let pinned = &mut *ptr::addr_of_mut!(CLIPBOARD_HISTORY_PINNED);
        pinned[index] = !pinned[index];
        Some(pinned[index])
    }
}

/// Copy text entry `index` (0 newest) into `out`; returns its
/// whole length, or 0 for a file entry or no such entry.
pub fn clipboard_history_read(index: usize, out: &mut [u8]) -> usize {
    unsafe {
        if index >= *ptr::addr_of!(CLIPBOARD_HISTORY_COUNT)
            || (*ptr::addr_of!(CLIPBOARD_HISTORY_KINDS))[index]
                != CLIPBOARD_HISTORY_TEXT
        {
            return 0;
        }
        let len = (*ptr::addr_of!(CLIPBOARD_HISTORY_LENS))[index];
        let n = len.min(out.len());
        out[..n].copy_from_slice(
            &(&*ptr::addr_of!(CLIPBOARD_HISTORY))[index][..n],
        );
        len
    }
}

/// Put a history entry back on the clipboard itself (it moves to
/// the front, as copying it again would) and say what it is, so
/// the caller pastes it in the right place.  A file entry goes
/// back as the same CF_HDROP list with its copy/cut effect;
/// whether its sources still exist is the paste's own check,
/// against the disk as it is then.
pub fn clipboard_history_restore(index: usize) -> Option<u8> {
    unsafe {
        if index >= *ptr::addr_of!(CLIPBOARD_HISTORY_COUNT) {
            return None;
        }
        let kind = (*ptr::addr_of!(CLIPBOARD_HISTORY_KINDS))[index];
        if kind == CLIPBOARD_HISTORY_FILES {
            let paths = (*ptr::addr_of!(CLIPBOARD_HISTORY_PATHS))[index];
            let lens = (*ptr::addr_of!(CLIPBOARD_HISTORY_PATH_LENS))[index];
            let count =
                (*ptr::addr_of!(CLIPBOARD_HISTORY_FILE_COUNTS))[index];
            let cut = (*ptr::addr_of!(CLIPBOARD_HISTORY_FILE_CUT))[index];
            let wide = (*ptr::addr_of!(CLIPBOARD_HISTORY_FILE_WIDE))[index];
            *ptr::addr_of_mut!(CLIPBOARD_DROP_EFFECT) =
                Some(if cut { 2 } else { 1 });
            clipboard_files_store(&paths[..count], &lens[..count], wide);
            clipboard_history_push_files(
                &paths[..count], &lens[..count], cut, wide);
            return Some(kind);
        }
        if kind == CLIPBOARD_HISTORY_IMAGE {
            let w = (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_W))[index];
            let h = (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_H))[index];
            let off = (*ptr::addr_of!(CLIPBOARD_HISTORY_IMAGE_OFF))[index];
            {
                let pool = &*ptr::addr_of!(
                    CLIPBOARD_HISTORY_IMAGE_PIXELS
                );
                let out = &mut *ptr::addr_of_mut!(CLIPBOARD_PIXELS);
                for y in 0..h {
                    out[y * GUI_BITMAP_STRIDE..y * GUI_BITMAP_STRIDE + w]
                        .copy_from_slice(
                            &pool[off + y * w..off + y * w + w],
                        );
                }
            }
            *ptr::addr_of_mut!(CLIPBOARD_IMAGE) =
                Some((w as i32, h as i32));
            *ptr::addr_of_mut!(CLIPBOARD_LEN) = 0;
            *ptr::addr_of_mut!(CLIPBOARD_HAS) = false;
            *ptr::addr_of_mut!(CLIPBOARD_FILE_COUNT) = 0;
            *ptr::addr_of_mut!(CLIPBOARD_DROP_EFFECT) = None;
            *ptr::addr_of_mut!(CLIPBOARD_FILE_SEQ) =
                (*ptr::addr_of!(CLIPBOARD_FILE_SEQ)).wrapping_add(1);
            *ptr::addr_of_mut!(CLIPBOARD_SEQ) =
                (*ptr::addr_of!(CLIPBOARD_SEQ)).wrapping_add(1);
            // The same picture again: this only moves it to the
            // front, keeping its pin.
            clipboard_history_push_image();
            return Some(kind);
        }
        let len = (*ptr::addr_of!(CLIPBOARD_HISTORY_LENS))[index];
        let tmp = &mut *ptr::addr_of_mut!(CLIPBOARD_HISTORY_TMP);
        tmp[..len].copy_from_slice(
            &(&*ptr::addr_of!(CLIPBOARD_HISTORY))[index][..len],
        );
        let bytes = &*ptr::addr_of!(CLIPBOARD_HISTORY_TMP);
        clipboard_set(&bytes[..len]).then_some(kind)
    }
}


/// Forget one history entry (Delete in the Win+V panel).  The
/// clipboard itself is not touched.
pub fn clipboard_history_remove(index: usize) -> bool {
    unsafe {
        let count = *ptr::addr_of!(CLIPBOARD_HISTORY_COUNT);
        if index >= count {
            return false;
        }
        if index + 1 < count {
            (*ptr::addr_of_mut!(CLIPBOARD_HISTORY))
                .copy_within(index + 1..count, index);
            (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_LENS))
                .copy_within(index + 1..count, index);
            (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_PINNED))
                .copy_within(index + 1..count, index);
            (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_KINDS))
                .copy_within(index + 1..count, index);
            (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_PATHS))
                .copy_within(index + 1..count, index);
            (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_PATH_LENS))
                .copy_within(index + 1..count, index);
            (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_FILE_COUNTS))
                .copy_within(index + 1..count, index);
            (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_FILE_CUT))
                .copy_within(index + 1..count, index);
            (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_FILE_WIDE))
                .copy_within(index + 1..count, index);
            (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_W))
                .copy_within(index + 1..count, index);
            (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_H))
                .copy_within(index + 1..count, index);
            (*ptr::addr_of_mut!(CLIPBOARD_HISTORY_IMAGE_OFF))
                .copy_within(index + 1..count, index);
        }
        clipboard_history_clear_entry(count - 1);
        *ptr::addr_of_mut!(CLIPBOARD_HISTORY_COUNT) = count - 1;
        true
    }
}

pub fn clipboard_set(bytes: &[u8]) -> bool {
    if bytes.len() > CLIPBOARD_MAX {
        return false;
    }
    unsafe {
        (&mut *ptr::addr_of_mut!(CLIPBOARD))[..bytes.len()].copy_from_slice(bytes);
        *ptr::addr_of_mut!(CLIPBOARD_LEN) = bytes.len();
        *ptr::addr_of_mut!(CLIPBOARD_HAS) = true;
        *ptr::addr_of_mut!(CLIPBOARD_IMAGE) = None; // a user copy replaces it all
        *ptr::addr_of_mut!(CLIPBOARD_SEQ) =
            (*ptr::addr_of!(CLIPBOARD_SEQ)).wrapping_add(1);
    }
    clipboard_history_push(bytes);
    true
}

pub fn clipboard_len() -> Option<usize> {
    unsafe {
        (*ptr::addr_of!(CLIPBOARD_HAS)).then(|| *ptr::addr_of!(CLIPBOARD_LEN))
    }
}

pub fn clipboard_read(out: &mut [u8]) -> usize {
    let Some(len) = clipboard_len() else { return 0 };
    let n = len.min(out.len());
    out[..n].copy_from_slice(unsafe { &(&*ptr::addr_of!(CLIPBOARD))[..n] });
    n
}

/// A screenshot the user just took (PrintScreen, or the region
/// Win+Shift+S snipped): the same picture a Windows program pastes
/// as CF_BITMAP or CF_DIB, copied from the desktop's own frame
/// (0x00RRGGBB rows, `stride` pixels apart).  A user copy replaces
/// the whole clipboard, as on Windows, so the text and file list
/// go.  Refused whole, changing nothing, when the region does not
/// fit the picture bound every other door keeps.
pub fn clipboard_image_from_desktop(
    pixels: &[u32],
    stride: usize,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
) -> bool {
    if w == 0 || h == 0 || w > GUI_BITMAP_STRIDE || h > GUI_BITMAP_H
        || stride == 0 || x.checked_add(w).is_none_or(|r| r > stride)
        || y.checked_add(h).is_none_or(|b| b > pixels.len() / stride)
    {
        return false;
    }
    unsafe {
        let out = &mut *ptr::addr_of_mut!(CLIPBOARD_PIXELS);
        for row in 0..h {
            let src = &pixels[(y + row) * stride + x..(y + row) * stride + x + w];
            for (dst, &px) in out[row * GUI_BITMAP_STRIDE..row * GUI_BITMAP_STRIDE + w]
                .iter_mut().zip(src)
            {
                *dst = 0xff00_0000 | (px & 0x00ff_ffff);
            }
        }
        *ptr::addr_of_mut!(CLIPBOARD_IMAGE) = Some((w as i32, h as i32));
        *ptr::addr_of_mut!(CLIPBOARD_LEN) = 0;
        *ptr::addr_of_mut!(CLIPBOARD_HAS) = false;
        *ptr::addr_of_mut!(CLIPBOARD_FILE_COUNT) = 0;
        *ptr::addr_of_mut!(CLIPBOARD_DROP_EFFECT) = None;
        *ptr::addr_of_mut!(CLIPBOARD_FILE_SEQ) =
            (*ptr::addr_of!(CLIPBOARD_FILE_SEQ)).wrapping_add(1);
        *ptr::addr_of_mut!(CLIPBOARD_SEQ) =
            (*ptr::addr_of!(CLIPBOARD_SEQ)).wrapping_add(1);
    }
    // And in the Win+V history, so a later text copy does not
    // bury the shot for good.
    clipboard_history_push_image();
    true
}

fn clipboard_clear() {
    unsafe {
        *ptr::addr_of_mut!(CLIPBOARD_LEN) = 0;
        *ptr::addr_of_mut!(CLIPBOARD_HAS) = false;
        *ptr::addr_of_mut!(CLIPBOARD_IMAGE) = None;
        *ptr::addr_of_mut!(CLIPBOARD_FILE_COUNT) = 0;
        *ptr::addr_of_mut!(CLIPBOARD_DROP_EFFECT) = None;
        *ptr::addr_of_mut!(CLIPBOARD_FILE_SEQ) =
            (*ptr::addr_of!(CLIPBOARD_FILE_SEQ)).wrapping_add(1);
        *ptr::addr_of_mut!(CLIPBOARD_SEQ) =
            (*ptr::addr_of!(CLIPBOARD_SEQ)).wrapping_add(1);
    }
}

/// CF_TEXT can spell it: printable ASCII and lines, nothing else.
fn clipboard_ascii() -> bool {
    clipboard_len().is_some_and(|len| {
        unsafe { &(&*ptr::addr_of!(CLIPBOARD))[..len] }
            .iter()
            .all(|&b| b == b'\n' || (0x20..0x7f).contains(&b))
    })
}

pub fn gui_selection(c: &GuiControl) -> (usize, usize) {
    let a = c.anchor.min(c.text_len);
    let b = c.caret.min(c.text_len);
    (a.min(b), a.max(b))
}

fn edit_limit(c: &GuiControl) -> usize {
    if c.multiline { 2047 } else if c.unicode { 127 } else { 63 }
}

fn edit_delete_selection(c: &mut GuiControl) -> bool {
    let (start, end) = gui_selection(c);
    if start == end {
        c.caret = c.caret.min(c.text_len);
        c.anchor = c.caret;
        return false;
    }
    c.text.copy_within(end..c.text_len, start);
    c.text_len -= end - start;
    c.caret = start;
    c.anchor = start;
    true
}

/// Replace the selection with `bytes`, whole or nothing.
fn edit_insert(c: &mut GuiControl, bytes: &[u8]) -> bool {
    let (start, end) = gui_selection(c);
    if c.text_len - (end - start) + bytes.len() > edit_limit(c) {
        return false;
    }
    edit_delete_selection(c);
    c.text.copy_within(c.caret..c.text_len, c.caret + bytes.len());
    c.text[c.caret..c.caret + bytes.len()].copy_from_slice(bytes);
    c.text_len += bytes.len();
    c.caret += bytes.len();
    c.anchor = c.caret;
    true
}

fn edit_copy(c: &GuiControl) -> bool {
    let (start, end) = gui_selection(c);
    if start == end {
        return false;
    }
    let mut bytes = [0u8; 2048];
    bytes[..end - start].copy_from_slice(&c.text[start..end]);
    clipboard_set(&bytes[..end - start])
}

fn edit_paste(c: &mut GuiControl) -> bool {
    let Some(len) = clipboard_len() else { return false };
    if len == 0 || !(clipboard_ascii() || c.unicode) {
        return false;
    }
    let mut bytes = [0u8; 2048];
    if len > bytes.len() {
        return false;
    }
    clipboard_read(&mut bytes[..len]);
    if !utf8_supported(&bytes[..len], true) {
        return false;
    }
    if !c.multiline && bytes[..len].contains(&b'\n') {
        return false;
    }
    edit_insert(c, &bytes[..len])
}

// ---- undo and redo in an EDIT ----------------------------------------------
// Thirty-two real steps per control, in RAM only and wiped with the
// program: a timeline of whole states (text, caret, selection), so
// undoing a cut brings back the selection that was cut, not just
// the bytes.  Whole states cost at most 2 KiB a step here and can
// never disagree with the control the way a replayed delta could;
// the histories live beside the controls, never in GuiControl, so
// the compositor's snapshot stays the size it was and typing does
// not slow down to carry them.  A run of typed letters is one step
// (its trailing space rides with it), a run of Backspaces or
// Deletes is one step, each run at most 32 characters; a paste,
// cut, clear, replacement, Enter or Tab is always its own step.
// A new edit after an undo drops the redo side, the oldest step
// goes when the thirty-two are full, SetWindowTextA and
// EM_EMPTYUNDOBUFFER clear the lot, and EM_REPLACESEL with its
// can-undo flag false clears it too, as the ordinary calls mean.
// Ctrl+Z and Ctrl+Y in the control, EM_UNDO/WM_UNDO/EM_CANUNDO for
// a program's menu, and the redo pair EM_REDO/EM_CANREDO answered
// by Flow's EDIT so a menu can say the truth about both directions.
// Nothing is written to disk and only lengths are ever logged.

const EDIT_UNDO_STEPS: usize = 32;
const EDIT_GROUP_TYPING: u8 = 1;
const EDIT_GROUP_BACKSPACE: u8 = 2;
const EDIT_GROUP_DELETE: u8 = 3;

#[derive(Clone, Copy)]
struct EditState {
    text: [u8; 2048],
    len: usize,
    caret: usize,
    anchor: usize,
}
const NO_EDIT_STATE: EditState =
    EditState { text: [0; 2048], len: 0, caret: 0, anchor: 0 };

#[derive(Clone, Copy)]
struct EditHistory {
    generation: u32,
    states: [EditState; EDIT_UNDO_STEPS + 1],
    count: usize,
    pos: usize,
    group_kind: u8,
    group_caret: usize,
    group_chars: usize,
}
const NO_EDIT_HISTORY: EditHistory = EditHistory {
    generation: 0, states: [NO_EDIT_STATE; EDIT_UNDO_STEPS + 1],
    count: 0, pos: 0, group_kind: 0, group_caret: 0, group_chars: 0,
};
static mut EDIT_HISTORIES: [[EditHistory; MAX_CONTROLS]; PE_SLOTS] =
    [[NO_EDIT_HISTORY; MAX_CONTROLS]; PE_SLOTS];

fn edit_histories_clear() {
    unsafe {
        (*ptr::addr_of_mut!(EDIT_HISTORIES))[active_slot()] =
            [NO_EDIT_HISTORY; MAX_CONTROLS]
    }
}

fn edit_history_clear(slot: usize) {
    unsafe {
        (&mut *ptr::addr_of_mut!(EDIT_HISTORIES))[active_slot()][slot] =
            NO_EDIT_HISTORY
    }
}

/// The slot's history, fresh whenever the control in the slot is a
/// new one: a reused slot never inherits another control's text.
fn edit_history(slot: usize, generation: u32) -> &'static mut EditHistory {
    let h = unsafe { &mut (&mut *ptr::addr_of_mut!(EDIT_HISTORIES))[active_slot()][slot] };
    if h.generation != generation {
        *h = NO_EDIT_HISTORY;
        h.generation = generation;
    }
    h
}

fn edit_state(c: &GuiControl) -> EditState {
    EditState {
        text: c.text, len: c.text_len,
        caret: c.caret.min(c.text_len), anchor: c.anchor.min(c.text_len),
    }
}

fn edit_same_text(a: &EditState, b: &EditState) -> bool {
    a.len == b.len && a.text[..a.len] == b.text[..b.len]
}

/// One undoable change: the state before, the work, the state
/// after.  Work that changed no text (a refused paste, a
/// replacement by the same bytes) records nothing, and a selection
/// being replaced is never folded into a typing run.
fn edit_change(slot: usize, c: &mut GuiControl, kind: u8, close: bool,
               work: impl FnOnce(&mut GuiControl) -> bool) -> bool {
    let before = edit_state(c);
    let kind = if before.caret == before.anchor { kind } else { 0 };
    if !work(c) {
        return false;
    }
    let after = edit_state(c);
    let h = edit_history(slot, c.generation);
    if edit_same_text(&before, &after) {
        h.group_kind = 0;
        return true;
    }
    let grouped = kind != 0 && h.group_kind == kind && h.pos > 0
        && h.pos + 1 == h.count && h.group_chars < 32
        && before.caret == h.group_caret
        && edit_same_text(&h.states[h.pos], &before);
    if grouped {
        h.states[h.pos] = after;
        h.group_chars += 1;
    } else {
        if h.count == 0 || !edit_same_text(&h.states[h.pos], &before) {
            h.states[0] = before;
            h.count = 1;
            h.pos = 0;
        } else {
            // The selection the user had at the moment of the edit
            // is what undo gives back; the redo side goes.
            h.states[h.pos] = before;
            h.count = h.pos + 1;
        }
        if h.count == EDIT_UNDO_STEPS + 1 {
            h.states.copy_within(1..EDIT_UNDO_STEPS + 1, 0);
            h.count -= 1;
            h.pos -= 1;
        }
        h.pos += 1;
        h.states[h.pos] = after;
        h.count = h.pos + 1;
        h.group_chars = 1;
    }
    h.group_kind = if close { 0 } else { kind };
    h.group_caret = after.caret;
    true
}

fn edit_can_travel(slot: usize, c: &GuiControl, redo: bool) -> bool {
    let h = edit_history(slot, c.generation);
    h.count > 0 && edit_same_text(&h.states[h.pos], &edit_state(c))
        && if redo { h.pos + 1 < h.count } else { h.pos > 0 }
}

fn edit_travel(slot: usize, c: &mut GuiControl, redo: bool) -> bool {
    if !edit_can_travel(slot, c, redo) {
        return false;
    }
    let h = edit_history(slot, c.generation);
    if redo { h.pos += 1 } else { h.pos -= 1 }
    let state = h.states[h.pos];
    h.group_kind = 0;
    c.text = state.text;
    c.text_len = state.len;
    c.caret = state.caret;
    c.anchor = state.anchor;
    serial::write(if redo { b"win32 gui: EDIT redo, length=".as_slice() }
                  else { b"win32 gui: EDIT undo, length=" });
    serial::num(state.len as u64);
    serial::write(b"\n");
    true
}

fn edit_line_start(c: &GuiControl, at: usize) -> usize {
    c.text[..at.min(c.text_len)]
        .iter()
        .rposition(|&b| b == b'\n')
        .map(|i| i + 1)
        .unwrap_or(0)
}

fn edit_line_end(c: &GuiControl, at: usize) -> usize {
    let at = at.min(c.text_len);
    c.text[at..c.text_len]
        .iter()
        .position(|&b| b == b'\n')
        .map(|i| at + i)
        .unwrap_or(c.text_len)
}

/// One navigation key.  With Shift the anchor stays and the
/// selection grows; without it a left or right first collapses a
/// selection to its near end, as an ordinary edit does.
fn edit_move(c: &mut GuiControl, vk: u64, shift: bool) {
    c.caret = c.caret.min(c.text_len);
    c.anchor = c.anchor.min(c.text_len);
    let (start, end) = gui_selection(c);
    if !shift && start != end && matches!(vk, 0x25 | 0x27) {
        c.caret = if vk == 0x25 { start } else { end };
        c.anchor = c.caret;
        return;
    }
    match vk {
        // Logical movement, whole characters: Left is the previous
        // character even in Arabic, as a plain edit's caret is.
        0x25 => c.caret = prev_boundary(&c.text[..c.text_len], c.caret),
        0x27 => c.caret = next_boundary(&c.text[..c.text_len], c.caret),
        0x24 => c.caret = edit_line_start(c, c.caret),
        0x23 => c.caret = edit_line_end(c, c.caret),
        0x26 | 0x28 if c.multiline => {
            let line = edit_line_start(c, c.caret);
            let column = c.caret - line;
            if vk == 0x26 && line > 0 {
                let above = edit_line_start(c, line - 1);
                c.caret = (above + column).min(line - 1);
            } else if vk == 0x28 {
                let end = edit_line_end(c, c.caret);
                if end < c.text_len {
                    c.caret = (end + 1 + column).min(edit_line_end(c, end + 1));
                }
            }
        }
        _ => return,
    }
    if !shift {
        c.anchor = c.caret;
    }
}

/// The wrapped visual lines the compositor draws, scanned the same
/// way (desktop.rs, GUI_EDIT): (count, the caret's line, the line
/// asked for).  No table is kept, so a click costs two scans of at
/// most 2,047 bytes and can never disagree with a stale layout.
fn edit_visual(c: &GuiControl, wanted: usize) -> (usize, usize, (usize, usize)) {
    let (mut count, mut caret_line, mut found) = (0, 0, (0, 0));
    let caret = c.caret.min(c.text_len);
    let mut at = 0;
    loop {
        let end = c.text[at..c.text_len]
            .iter()
            .position(|&b| b == b'\n')
            .map(|i| at + i)
            .unwrap_or(c.text_len);
        let mut start = at;
        loop {
            let (mut stop, mut width) = (start, 0);
            while stop < end {
                let next = next_boundary(&c.text[..end], stop);
                let w = gui_ui_width(&c.text[stop..next]);
                if stop > start && width + w > c.w - 30 {
                    break;
                }
                width += w;
                stop = next;
            }
            if count == wanted {
                found = (start, stop);
            }
            if start <= caret && caret <= stop {
                caret_line = count;
            }
            count += 1;
            if stop >= end {
                break;
            }
            start = stop;
        }
        if end >= c.text_len {
            break;
        }
        at = end + 1;
    }
    (count, caret_line, found)
}

/// The text position under a point in the control, at the nearest
/// character boundary of the line actually drawn there.  An Arabic
/// line is drawn from the right, so its boundaries are measured
/// from the right too: the glyph clicked is the glyph chosen.
fn edit_position(c: &GuiControl, x: i32, y: i32) -> usize {
    let nearest = |start: usize, end: usize, left: i32| {
        let rtl = c.rtl || gui_has_arabic(&c.text[start..end]);
        let width = gui_ui_width(&c.text[start..end]);
        let x0 = if rtl { c.x + c.w - 13 - width } else { left };
        let (mut at, mut best, mut best_d) = (start, start, i32::MAX);
        loop {
            let prefix = gui_ui_width(&c.text[start..at]);
            let cx = if rtl { x0 + width - prefix } else { x0 + prefix };
            if (cx - x).abs() < best_d {
                best_d = (cx - x).abs();
                best = at;
            }
            if at >= end { break; }
            at = next_boundary(&c.text[..end], at);
        }
        best
    };
    if c.multiline {
        let (count, caret_line, _) = edit_visual(c, usize::MAX);
        let visible = ((c.h - 14) / 24).max(1) as usize;
        let first = (caret_line + 1)
            .saturating_sub(visible)
            .min(count.saturating_sub(visible));
        let row = ((y - c.y - 9) / 24).max(0) as usize;
        let line = (first + row).min(count - 1);
        let (_, _, (start, end)) = edit_visual(c, line);
        nearest(start, end, c.x + 13)
    } else {
        // The same horizontal scroll and fit the compositor uses.
        let caret = c.caret.min(c.text_len);
        let mut start = 0;
        while start < caret
            && gui_ui_width(&c.text[start..caret]) > c.w - 34
        {
            start = next_boundary(&c.text[..c.text_len], start);
        }
        let mut end = c.text_len;
        while end > start && gui_ui_width(&c.text[start..end]) > c.w - 26 {
            end = prev_boundary(&c.text[..c.text_len], end);
        }
        nearest(start, end, c.x + 13)
    }
}

// The Win32 clipboard calls and the global memory under them.
// GlobalAlloc is the process heap arena with a record (the handle
// is the address, so a fixed block and a locked movable one are the
// same honest pointer); 16 blocks inside that heap arena, so a
// whole packed DIB fits one block as ordinary programs expect.  OpenClipboard
// holds the one clipboard for this process until CloseClipboard,
// EmptyClipboard and SetClipboardData need it open as on Windows,
// and SetClipboardData takes the block, as on Windows too.

#[derive(Clone, Copy)]
struct Global {
    used: bool,
    at: usize,
    units: usize,
    size: usize,
    locks: u32,
    clipboard: bool,
    clip_format: u32, // which clipboard view this block is, if any
}
const NO_GLOBAL: Global = Global {
    used: false, at: 0, units: 0, size: 0, locks: 0, clipboard: false,
    clip_format: 0,
};
const CF_TEXT: u32 = 1;
const CF_BITMAP: u32 = 2;
const CF_DIB: u32 = 8;
const CF_HDROP: u32 = 15;
const CF_PREFERRED_DROP_EFFECT: u32 = 0xc000;
const ERROR_CLIPBOARD_NOT_OPEN: u32 = 1418;

fn global_address(g: &Global) -> u64 {
    pe::HEAP_ARENA + (g.at * 256) as u64
}

fn global_alloc(process: usize, state: &mut State, size: usize,
                clip_format: u32) -> Option<usize> {
    let units = size.div_ceil(256).max(1);
    let slot = state.globals.iter().position(|g| !g.used)?;
    let at = alloc_units(&mut state.heap_bitmap, state.arena_pages * 16, units)?;
    state.globals[slot] = Global {
        used: true, at, units, size, locks: 0,
        clipboard: clip_format != 0, clip_format,
    };
    zero_user(process, global_address(&state.globals[slot]), units * 256);
    Some(slot)
}

fn global_free_record(state: &mut State, slot: usize) {
    let g = state.globals[slot];
    free_units(&mut state.heap_bitmap, g.at, g.units);
    state.globals[slot] = NO_GLOBAL;
}


/// Parse one DROPFILES block whole.  Absolute `C:\` (or rooted)
/// paths only, one to sixteen, ANSI or UTF-16, double-NUL ended,
/// no duplicates and no protected places; anything else is None
/// and the clipboard has not moved.
fn parse_hdrop(raw: &[u8]) -> Option<([[u8; 64]; CLIPBOARD_FILE_MAX],
                                     [usize; CLIPBOARD_FILE_MAX], usize, bool)> {
    if raw.len() < 22 || raw.len() > 8192 {
        return None;
    }
    let at = dword(raw, 0) as usize;
    let wide = dword(raw, 16) != 0;
    if at < 20 || at >= raw.len() {
        return None;
    }
    let unit = |i: usize| -> Option<u16> {
        if wide {
            let p = at + i * 2;
            (p + 2 <= raw.len()).then(|| u16::from_le_bytes([raw[p], raw[p + 1]]))
        } else {
            raw.get(at + i).map(|&b| b as u16)
        }
    };
    let mut paths = [[0u8; 64]; CLIPBOARD_FILE_MAX];
    let mut lens = [0usize; CLIPBOARD_FILE_MAX];
    let (mut count, mut i) = (0usize, 0usize);
    loop {
        if unit(i)? == 0 {
            break; // the empty name that ends the list
        }
        if count >= CLIPBOARD_FILE_MAX {
            return None;
        }
        let mut text = [0u8; 64];
        let mut n = 0;
        while unit(i)? != 0 {
            let c = unit(i)?;
            if !(0x20..0x7f).contains(&c) || n >= text.len() {
                return None;
            }
            text[n] = c as u8;
            n += 1;
            i += 1;
        }
        i += 1; // this name's NUL
        let text = &text[..n];
        let absolute = (n >= 3 && text[0].eq_ignore_ascii_case(&b'C')
                        && text[1] == b':' && matches!(text[2], b'\\' | b'/'))
            || matches!(text.first(), Some(b'\\' | b'/'));
        if !absolute {
            return None;
        }
        let mut path = [0u8; 64];
        let m = normalize(text, &[], &mut path).ok()?;
        if m > 60 || !hdrop_path_ok(&path[..m])
            || paths[..count].iter().zip(&lens[..count])
                .any(|(p, &l)| p[..l].eq_ignore_ascii_case(&path[..m]))
        {
            return None;
        }
        paths[count] = path;
        lens[count] = m;
        count += 1;
    }
    (count > 0).then_some((paths, lens, count, wide))
}

fn hdrop_block(process: usize, state: &State, handle: u64)
    -> Option<([[u8; 64]; CLIPBOARD_FILE_MAX], [usize; CLIPBOARD_FILE_MAX], usize, bool)>
{
    let g = state.globals.iter()
        .find(|g| g.used && global_address(g) == handle)?;
    if g.size > 8192 {
        return None;
    }
    static mut RAW: [u8; 8192] = [0; 8192];
    let raw = unsafe { &mut *ptr::addr_of_mut!(RAW) };
    copy_from_user(process, handle, &mut raw[..g.size])
        .then(|| parse_hdrop(&raw[..g.size]))?
}

fn clipboard_call(process: usize, state: &mut State, operation: u64,
                  a: &[u64; 16]) -> u64 {
    match operation {
        204 => { // OpenClipboard(hwnd or NULL)
            if a[0] != 0 && !(state.gui.exists && a[0] == HWND) {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            if state.clipboard_open {
                return fail(state, 5, 0); // ERROR_ACCESS_DENIED
            }
            state.clipboard_open = true;
            state.last_error = 0; 1
        }
        205 => { // CloseClipboard
            if !state.clipboard_open {
                return fail(state, ERROR_CLIPBOARD_NOT_OPEN, 0);
            }
            state.clipboard_open = false;
            state.last_error = 0; 1
        }
        206 => { // EmptyClipboard
            if !state.clipboard_open {
                return fail(state, ERROR_CLIPBOARD_NOT_OPEN, 0);
            }
            clipboard_clear();
            for i in 0..MAX_BITMAPS {
                let handle = bitmap_handle(i, state.gui.bitmaps[i].generation);
                if state.gui.bitmaps[i].used && state.gui.bitmaps[i].clipboard
                    && !state.gui.mem_dcs.iter().any(|d| d.used && d.dc.bitmap == handle)
                {
                    state.gui.bitmaps[i] = NO_BITMAP;
                    release_gdi_surface(i);
                }
            }
            state.last_error = 0; 1
        }
        207 => { // SetClipboardData(CF_TEXT/CF_DIB block, or CF_BITMAP)
            if !state.clipboard_open {
                return fail(state, ERROR_CLIPBOARD_NOT_OPEN, 0);
            }
            if a[0] as u32 == CF_BITMAP {
                // A real deselected bitmap of the caller's own; the
                // system takes it, rows and all, as on Windows.
                let Some(slot) = find_bitmap(&state.gui, a[1]) else {
                    return fail(state, ERROR_INVALID_HANDLE, 0);
                };
                if state.gui.bitmaps[slot].clipboard
                    || state.gui.mem_dcs.iter().any(|d| d.used && d.dc.bitmap == a[1])
                {
                    return fail(state, ERROR_INVALID_HANDLE, 0);
                }
                let (w, h) = (state.gui.bitmaps[slot].w, state.gui.bitmaps[slot].h);
                let pixels = surface_pixels(2 + slot as i32, state.gui.bitmap_front);
                unsafe {
                    let out = &mut *ptr::addr_of_mut!(CLIPBOARD_PIXELS);
                    for y in 0..h as usize {
                        let row = y * GUI_BITMAP_STRIDE;
                        out[row..row + w as usize]
                            .copy_from_slice(&pixels[row..row + w as usize]);
                    }
                    *ptr::addr_of_mut!(CLIPBOARD_IMAGE) = Some((w, h));
                    *ptr::addr_of_mut!(CLIPBOARD_SEQ) =
                        (*ptr::addr_of!(CLIPBOARD_SEQ)).wrapping_add(1);
                }
                clipboard_history_push_image();
                state.gui.bitmaps[slot] = NO_BITMAP; // the system owns it now
                release_gdi_surface(slot);
                serial::write(b"win32 clipboard: CF_BITMAP set ");
                serial::num(w as u64); serial::write(b"x");
                serial::num(h as u64); serial::write(b"\n");
                state.last_error = 0;
                return a[1];
            }
            if a[0] as u32 == CF_DIB {
                // A packed DIB in the caller's own unlocked global
                // block: 40-byte header, uncompressed 24/32-bit
                // BI_RGB, top-down or bottom-up, checked whole
                // before a clipboard pixel moves.  The system takes
                // the block, as on Windows.
                let Some(slot) = state.globals.iter().position(|g| {
                    g.used && !g.clipboard && global_address(g) == a[1]
                }) else {
                    return fail(state, ERROR_INVALID_HANDLE, 0);
                };
                let g = state.globals[slot];
                if g.locks > 0 || g.size < 40 {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                }
                let mut info = [0u8; 40];
                if !copy_from_user(process, a[1], &mut info) {
                    return fail(state, ERROR_NOACCESS, 0);
                }
                let (w, height) = (dword(&info, 4) as i32, dword(&info, 8) as i32);
                let planes = u16::from_le_bytes(info[12..14].try_into().unwrap());
                let bpp = u16::from_le_bytes(info[14..16].try_into().unwrap()) as i32;
                let h = height.checked_abs().unwrap_or(0);
                if dword(&info, 0) != 40 || planes != 1
                    || !matches!(bpp, 24 | 32) || dword(&info, 16) != 0
                    || dword(&info, 32) != 0
                    || !(1..=GUI_BITMAP_STRIDE as i32).contains(&w)
                    || !(1..=GUI_BITMAP_H as i32).contains(&h)
                {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                }
                let stride = ((w * bpp + 31) / 32 * 4) as usize;
                let rows = stride * h as usize;
                if (dword(&info, 20) != 0 && dword(&info, 20) as usize != rows)
                    || g.size < 40 + rows
                {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                }
                if !user_range(process, a[1], (40 + rows) as u64) {
                    return fail(state, ERROR_NOACCESS, 0);
                }
                static mut DIB_ROW: [u8; GUI_BITMAP_STRIDE * 4] =
                    [0; GUI_BITMAP_STRIDE * 4];
                let row = unsafe { &mut *ptr::addr_of_mut!(DIB_ROW) };
                for i in 0..h {
                    if !copy_from_user(process,
                                       a[1] + 40 + (i as usize * stride) as u64,
                                       &mut row[..stride]) {
                        return fail(state, ERROR_NOACCESS, 0);
                    }
                    let y = if height < 0 { i } else { h - 1 - i } as usize;
                    let out = unsafe { &mut *ptr::addr_of_mut!(CLIPBOARD_PIXELS) };
                    for x in 0..w as usize {
                        let at = x * (bpp as usize / 8);
                        out[y * GUI_BITMAP_STRIDE + x] = 0xff00_0000
                            | (row[at + 2] as u32) << 16
                            | (row[at + 1] as u32) << 8 | row[at] as u32;
                    }
                }
                unsafe {
                    *ptr::addr_of_mut!(CLIPBOARD_IMAGE) = Some((w, h));
                    *ptr::addr_of_mut!(CLIPBOARD_SEQ) =
                        (*ptr::addr_of!(CLIPBOARD_SEQ)).wrapping_add(1);
                }
                clipboard_history_push_image();
                global_free_record(state, slot); // the system owns it now
                serial::write(b"win32 clipboard: CF_DIB set ");
                serial::num(w as u64); serial::write(b"x");
                serial::num(h as u64); serial::write(b" bpp=");
                serial::num(bpp as u64); serial::write(b"\n");
                state.last_error = 0;
                return a[1];
            }
            if matches!(a[0] as u32, CF_HDROP | CF_PREFERRED_DROP_EFFECT) {
                let Some(slot) = state.globals.iter().position(|g| {
                    g.used && !g.clipboard && global_address(g) == a[1]
                }) else {
                    return fail(state, ERROR_INVALID_HANDLE, 0);
                };
                if state.globals[slot].locks > 0 {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                }
                if a[0] as u32 == CF_PREFERRED_DROP_EFFECT {
                    // One DWORD: copy (1, or Explorer's 5) or move (2).
                    let mut b = [0u8; 4];
                    if state.globals[slot].size < 4
                        || !copy_from_user(process, a[1], &mut b)
                        || !matches!(u32::from_le_bytes(b), 1 | 2 | 5)
                    {
                        return fail(state, ERROR_INVALID_PARAMETER, 0);
                    }
                    unsafe {
                        *ptr::addr_of_mut!(CLIPBOARD_DROP_EFFECT) =
                            Some(u32::from_le_bytes(b));
                    }
                    clipboard_files_changed();
                    // The effect usually follows its CF_HDROP:
                    // correct that history entry in place.
                    clipboard_history_correct_effect(
                        u32::from_le_bytes(b) == 2);
                    global_free_record(state, slot);
                    state.last_error = 0;
                    return a[1];
                }
                let Some((paths, lens, count, wide)) =
                    hdrop_block(process, state, a[1])
                else {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                };
                clipboard_files_store(&paths[..count], &lens[..count], wide);
                // In the Win+V history too; an effect set before
                // the list already says copy or cut, and one set
                // after corrects this entry in place.
                let cut = unsafe {
                    *ptr::addr_of!(CLIPBOARD_DROP_EFFECT) == Some(2)
                };
                clipboard_history_push_files(
                    &paths[..count], &lens[..count], cut, wide);
                global_free_record(state, slot); // the system owns it now
                serial::write(b"win32 clipboard: CF_HDROP set files=");
                serial::num(count as u64);
                serial::write(if wide { b" wide\n" } else { b" ansi\n" });
                state.last_error = 0;
                return a[1];
            }
            if a[0] as u32 != CF_TEXT {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            let Some(slot) = state.globals.iter().position(|g| {
                g.used && !g.clipboard && global_address(g) == a[1]
            }) else {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            };
            let g = state.globals[slot];
            if g.locks > 0 {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            // Checked whole before the clipboard changes: a NUL
            // inside the block, printable ASCII, CRLF/CR lines and
            // tabs widened to four spaces, inside the 8 KiB bound.
            let mut raw = [0u8; 512];
            let (mut read, mut len, mut ended, mut previous) = (0, 0, false, 0u8);
            while read < g.size && !ended {
                let n = (g.size - read).min(raw.len());
                if !copy_from_user(process, a[1] + read as u64, &mut raw[..n]) {
                    return fail(state, ERROR_NOACCESS, 0);
                }
                for &b in &raw[..n] {
                    if b == 0 { ended = true; break; }
                    len += match b {
                        b'\t' => 4,
                        b'\n' if previous == b'\r' => 0,
                        b'\r' | b'\n' => 1,
                        0x20..0x7f => 1,
                        _ => return fail(state, ERROR_INVALID_PARAMETER, 0),
                    };
                    previous = b;
                }
                read += n;
            }
            if !ended || len > CLIPBOARD_MAX {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            unsafe { *ptr::addr_of_mut!(CLIPBOARD_LEN) = 0; }
            let mut out = [0u8; 1024];
            let (mut read, mut written, mut previous) = (0, 0, 0u8);
            'outer: while read < g.size {
                let n = (g.size - read).min(raw.len());
                copy_from_user(process, a[1] + read as u64, &mut raw[..n]);
                for &b in &raw[..n] {
                    if b == 0 { break 'outer; }
                    let piece: &[u8] = match b {
                        b'\t' => b"    ",
                        b'\n' if previous == b'\r' => b"",
                        b'\r' | b'\n' => b"\n",
                        _ => core::slice::from_ref(&b),
                    };
                    if written + piece.len() > out.len() {
                        // Past one chunk: land what is ready in the
                        // clipboard itself and keep going.
                        unsafe {
                            let at = *ptr::addr_of!(CLIPBOARD_LEN);
                            (&mut *ptr::addr_of_mut!(CLIPBOARD))[at..at + written]
                                .copy_from_slice(&out[..written]);
                            *ptr::addr_of_mut!(CLIPBOARD_LEN) = at + written;
                        }
                        written = 0;
                    }
                    out[written..written + piece.len()].copy_from_slice(piece);
                    written += piece.len();
                    previous = b;
                }
                read += n;
            }
            unsafe {
                let at = *ptr::addr_of!(CLIPBOARD_LEN);
                (&mut *ptr::addr_of_mut!(CLIPBOARD))[at..at + written]
                    .copy_from_slice(&out[..written]);
                *ptr::addr_of_mut!(CLIPBOARD_LEN) = at + written;
                *ptr::addr_of_mut!(CLIPBOARD_HAS) = true;
                *ptr::addr_of_mut!(CLIPBOARD_SEQ) =
                    (*ptr::addr_of!(CLIPBOARD_SEQ)).wrapping_add(1);
            }
            clipboard_history_push(unsafe {
                &(&*ptr::addr_of!(CLIPBOARD))[..len]
            });
            // The system owns the block now, as on Windows.
            global_free_record(state, slot);
            serial::write(b"win32 clipboard: CF_TEXT set, bytes=");
            serial::num(len as u64);
            serial::write(b"\n");
            state.last_error = 0; a[1]
        }
        208 => { // GetClipboardData(CF_TEXT, CF_BITMAP or CF_DIB)
            if !state.clipboard_open {
                return fail(state, ERROR_CLIPBOARD_NOT_OPEN, 0);
            }
            if a[0] as u32 == CF_BITMAP {
                let Some((w, h)) = (unsafe { *ptr::addr_of!(CLIPBOARD_IMAGE) })
                else {
                    return fail(state, ERROR_NOT_SUPPORTED, 0);
                };
                for i in 0..MAX_BITMAPS {
                    let handle = bitmap_handle(i, state.gui.bitmaps[i].generation);
                    if state.gui.bitmaps[i].used && state.gui.bitmaps[i].clipboard
                        && !state.gui.mem_dcs.iter().any(|d| d.used && d.dc.bitmap == handle)
                    {
                        state.gui.bitmaps[i] = NO_BITMAP;
                        release_gdi_surface(i);
                    }
                }
                let Some((slot, handle)) = make_bitmap(state, w, h) else {
                    return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
                };
                state.gui.bitmaps[slot].clipboard = true;
                let pixels = surface_pixels(2 + slot as i32, state.gui.bitmap_front);
                unsafe {
                    let src = &*ptr::addr_of!(CLIPBOARD_PIXELS);
                    for y in 0..h as usize {
                        let row = y * GUI_BITMAP_STRIDE;
                        pixels[row..row + w as usize]
                            .copy_from_slice(&src[row..row + w as usize]);
                    }
                }
                serial::write(b"win32 clipboard: CF_BITMAP got ");
                serial::num(w as u64); serial::write(b"x");
                serial::num(h as u64); serial::write(b"\n");
                state.last_error = 0;
                return handle;
            }
            if a[0] as u32 == CF_DIB {
                // The picture, whichever door put it there, as one
                // system-owned packed DIB: 24-bit BI_RGB, bottom-up,
                // the shape ordinary programs read.  One DIB view
                // block per process, replaced whole; the text view
                // beside it is left standing.
                let Some((w, h)) = (unsafe { *ptr::addr_of!(CLIPBOARD_IMAGE) })
                else {
                    return fail(state, ERROR_NOT_SUPPORTED, 0);
                };
                if let Some(old) = state.globals.iter()
                    .position(|g| g.used && g.clip_format == CF_DIB)
                {
                    global_free_record(state, old);
                }
                let stride = ((w * 24 + 31) / 32 * 4) as usize;
                let rows = stride * h as usize;
                let Some(slot) = global_alloc(process, state, 40 + rows, CF_DIB)
                else {
                    return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
                };
                let address = global_address(&state.globals[slot]);
                let mut info = [0u8; 40];
                info[0..4].copy_from_slice(&40u32.to_le_bytes());
                info[4..8].copy_from_slice(&w.to_le_bytes());
                info[8..12].copy_from_slice(&h.to_le_bytes());
                info[12..14].copy_from_slice(&1u16.to_le_bytes());
                info[14..16].copy_from_slice(&24u16.to_le_bytes());
                info[20..24].copy_from_slice(&(rows as u32).to_le_bytes());
                copy_to_user(process, address, &info);
                static mut DIB_OUT: [u8; GUI_BITMAP_STRIDE * 4] =
                    [0; GUI_BITMAP_STRIDE * 4];
                let row = unsafe { &mut *ptr::addr_of_mut!(DIB_OUT) };
                for i in 0..h {
                    let y = (h - 1 - i) as usize; // bottom-up
                    row[..stride].fill(0);
                    let src = unsafe { &*ptr::addr_of!(CLIPBOARD_PIXELS) };
                    for x in 0..w as usize {
                        let px = src[y * GUI_BITMAP_STRIDE + x];
                        row[x * 3] = px as u8;
                        row[x * 3 + 1] = (px >> 8) as u8;
                        row[x * 3 + 2] = (px >> 16) as u8;
                    }
                    copy_to_user(process,
                                 address + 40 + (i as usize * stride) as u64,
                                 &row[..stride]);
                }
                serial::write(b"win32 clipboard: CF_DIB got ");
                serial::num(w as u64); serial::write(b"x");
                serial::num(h as u64); serial::write(b" bytes=");
                serial::num((40 + rows) as u64); serial::write(b"\n");
                state.last_error = 0;
                return address;
            }
            if a[0] as u32 == CF_PREFERRED_DROP_EFFECT {
                let Some(effect) = (unsafe { *ptr::addr_of!(CLIPBOARD_DROP_EFFECT) })
                else {
                    return fail(state, ERROR_NOT_SUPPORTED, 0);
                };
                if let Some(old) = state.globals.iter()
                    .position(|g| g.used && g.clip_format == CF_PREFERRED_DROP_EFFECT)
                {
                    global_free_record(state, old);
                }
                let Some(slot) =
                    global_alloc(process, state, 4, CF_PREFERRED_DROP_EFFECT)
                else {
                    return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
                };
                let address = global_address(&state.globals[slot]);
                copy_to_user(process, address, &effect.to_le_bytes());
                state.last_error = 0;
                return address;
            }
            if a[0] as u32 == CF_HDROP {
                let count = unsafe { *ptr::addr_of!(CLIPBOARD_FILE_COUNT) };
                if count == 0 {
                    return fail(state, ERROR_NOT_SUPPORTED, 0);
                }
                let wide = unsafe { *ptr::addr_of!(CLIPBOARD_FILES_WIDE) };
                let paths = unsafe { *ptr::addr_of!(CLIPBOARD_FILES) };
                let lens = unsafe { *ptr::addr_of!(CLIPBOARD_FILE_LENS) };
                let chars: usize = lens[..count].iter().map(|n| n + 4).sum::<usize>() + 1;
                let size = 20 + chars * if wide { 2 } else { 1 };
                if let Some(old) = state.globals.iter()
                    .position(|g| g.used && g.clip_format == CF_HDROP)
                {
                    global_free_record(state, old);
                }
                let Some(slot) = global_alloc(process, state, size, CF_HDROP) else {
                    return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
                };
                let address = global_address(&state.globals[slot]);
                let mut head = [0u8; 20];
                head[0..4].copy_from_slice(&20u32.to_le_bytes());
                head[16..20].copy_from_slice(&(wide as u32).to_le_bytes());
                copy_to_user(process, address, &head);
                let mut at = address + 20;
                for i in 0..count {
                    let mut name = [0u8; 64];
                    name[..3].copy_from_slice(b"C:\\");
                    for (j, &b) in paths[i][..lens[i]].iter().enumerate() {
                        name[3 + j] = if b == b'/' { b'\\' } else { b };
                    }
                    let n = 3 + lens[i];
                    if wide {
                        let mut out = [0u8; 130];
                        for (j, &b) in name[..n].iter().enumerate() {
                            out[j * 2] = b;
                        }
                        copy_to_user(process, at, &out[..(n + 1) * 2]);
                        at += ((n + 1) * 2) as u64;
                    } else {
                        copy_to_user(process, at, &name[..n + 1]);
                        at += (n + 1) as u64;
                    }
                }
                serial::write(b"win32 clipboard: CF_HDROP got files=");
                serial::num(count as u64);
                serial::write(b"\n");
                state.last_error = 0;
                return address;
            }
            if a[0] as u32 != CF_TEXT || !clipboard_ascii() {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            let len = clipboard_len().unwrap_or(0);
            let lines = unsafe { &(&*ptr::addr_of!(CLIPBOARD))[..len] }
                .iter().filter(|&&b| b == b'\n').count();
            // One view block per process, replaced whole: CRLF
            // lines and the NUL, exactly what CF_TEXT promises.
            if let Some(old) = state.globals.iter().position(|g| g.used && g.clip_format == CF_TEXT) {
                global_free_record(state, old);
            }
            let Some(slot) = global_alloc(process, state, len + lines + 1, CF_TEXT) else {
                return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
            };
            let address = global_address(&state.globals[slot]);
            let (mut at, mut out, mut n) = (0, [0u8; 512], 0);
            for i in 0..len {
                let b = unsafe { (*ptr::addr_of!(CLIPBOARD))[i] };
                if b == b'\n' { out[n] = b'\r'; n += 1; }
                out[n] = b; n += 1;
                if n > out.len() - 2 {
                    copy_to_user(process, address + at as u64, &out[..n]);
                    at += n; n = 0;
                }
            }
            out[n] = 0; n += 1;
            copy_to_user(process, address + at as u64, &out[..n]);
            state.last_error = 0; address
        }
        209 => { // IsClipboardFormatAvailable
            state.last_error = 0;
            ((a[0] as u32 == CF_TEXT && clipboard_ascii())
                || (a[0] as u32 == CF_HDROP
                    && unsafe { *ptr::addr_of!(CLIPBOARD_FILE_COUNT) } > 0)
                || (a[0] as u32 == CF_PREFERRED_DROP_EFFECT
                    && unsafe { (*ptr::addr_of!(CLIPBOARD_DROP_EFFECT)).is_some() })
                || (matches!(a[0] as u32, CF_BITMAP | CF_DIB)
                    && unsafe { (*ptr::addr_of!(CLIPBOARD_IMAGE)).is_some() })) as u64
        }
        210 => { // CountClipboardFormats
            state.last_error = 0;
            // A picture is two formats, CF_BITMAP and the CF_DIB
            // made from it, as on Windows.
            clipboard_ascii() as u64
                + (unsafe { *ptr::addr_of!(CLIPBOARD_FILE_COUNT) } > 0) as u64
                + unsafe { (*ptr::addr_of!(CLIPBOARD_DROP_EFFECT)).is_some() } as u64
                + 2 * unsafe { (*ptr::addr_of!(CLIPBOARD_IMAGE)).is_some() } as u64
        }
        211 => { // GetClipboardSequenceNumber
            state.last_error = 0;
            unsafe { *ptr::addr_of!(CLIPBOARD_SEQ) as u64 }
        }
        212 => { // GlobalAlloc(flags, bytes)
            // Fixed or movable, zero-initialised or not: the block
            // is always zeroed and never moves, and share/discard
            // flags this layer cannot mean are refused.
            if a[0] as u32 & !0x42 != 0 || a[1] == 0 || a[1] > 4 * 1024 * 1024 {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            match global_alloc(process, state, a[1] as usize, 0) {
                Some(slot) => {
                    state.last_error = 0;
                    global_address(&state.globals[slot])
                }
                None => fail(state, ERROR_NOT_ENOUGH_MEMORY, 0),
            }
        }
        213 | 214 | 215 | 216 => {
            let Some(slot) = state.globals.iter().position(|g| {
                g.used && global_address(g) == a[0]
            }) else {
                return fail(state, ERROR_INVALID_HANDLE,
                            if operation == 215 { a[0] } else { 0 });
            };
            match operation {
                213 => { // GlobalLock
                    state.globals[slot].locks += 1;
                    state.last_error = 0; a[0]
                }
                214 => { // GlobalUnlock: nonzero while still locked
                    let locks = &mut state.globals[slot].locks;
                    if *locks == 0 {
                        return fail(state, 158, 0); // ERROR_NOT_LOCKED
                    }
                    *locks -= 1;
                    state.last_error = 0;
                    (*locks > 0) as u64
                }
                215 => { // GlobalFree: NULL on success
                    if state.globals[slot].clipboard
                        || state.globals[slot].locks > 0
                    {
                        return fail(state, ERROR_INVALID_PARAMETER, a[0]);
                    }
                    global_free_record(state, slot);
                    state.last_error = 0; 0
                }
                _ => { // GlobalSize
                    state.last_error = 0;
                    state.globals[slot].size as u64
                }
            }
        }
        310 => { // RegisterClipboardFormatA: the one format Flow stores
            let mut name = [0u8; 32];
            match user_string(process, a[0], &mut name) {
                Some(n) if &name[..n] == b"Preferred DropEffect" => {
                    state.last_error = 0;
                    CF_PREFERRED_DROP_EFFECT as u64
                }
                Some(_) => fail(state, ERROR_NOT_SUPPORTED, 0),
                None => fail(state, ERROR_INVALID_PARAMETER, 0),
            }
        }
        311 | 312 => { // DragQueryFileA / DragQueryFileW
            let Some((paths, lens, count, _)) = hdrop_block(process, state, a[0])
            else {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            };
            if a[1] as u32 == 0xffff_ffff {
                state.last_error = 0;
                return count as u64;
            }
            let Some(i) = ((a[1] as u32 as usize) < count)
                .then_some(a[1] as u32 as usize)
            else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            let mut name = [0u8; 64];
            name[..3].copy_from_slice(b"C:\\");
            for (j, &b) in paths[i][..lens[i]].iter().enumerate() {
                name[3 + j] = if b == b'/' { b'\\' } else { b };
            }
            let n = 3 + lens[i];
            state.last_error = 0;
            if a[2] == 0 {
                return n as u64; // characters, without the NUL
            }
            let room = a[3] as u32 as usize;
            if room == 0 {
                return fail(state, ERROR_INSUFFICIENT_BUFFER, 0);
            }
            let copied = n.min(room - 1);
            let ok = if operation == 312 {
                let mut out = [0u8; 130];
                for (j, &b) in name[..copied].iter().enumerate() {
                    out[j * 2] = b;
                }
                copy_to_user(process, a[2], &out[..(copied + 1) * 2])
            } else {
                copy_to_user(process, a[2], &name[..copied + 1])
            };
            if !ok {
                return fail(state, ERROR_NOACCESS, 0);
            }
            copied as u64
        }
        313 => { // DragFinish: an own block goes; the clipboard's stays
            if let Some(slot) = state.globals.iter().position(|g| {
                g.used && !g.clipboard && global_address(g) == a[0]
            }) {
                global_free_record(state, slot);
            }
            state.last_error = 0;
            0
        }
        314 => { // DragAcceptFiles: the one top-level window only
            if !state.gui.exists || a[0] != HWND {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            state.gui.accept_files = a[1] as u32 != 0;
            state.gui.generation += 1;
            serial::write(if state.gui.accept_files {
                b"win32 gui: DragAcceptFiles on\n".as_slice()
            } else {
                b"win32 gui: DragAcceptFiles off\n"
            });
            state.last_error = 0;
            0 // void
        }
        315 => { // DragQueryPoint(HDROP, POINT*)
            if hdrop_block(process, state, a[0]).is_none() {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            }
            let mut head = [0u8; 20];
            if !copy_from_user(process, a[0], &mut head)
                || !copy_to_user(process, a[1], &head[4..12])
            {
                return fail(state, ERROR_NOACCESS, 0);
            }
            state.last_error = 0;
            (dword(&head, 12) == 0) as u64 // nonzero: the client area
        }
        _ => fail(state, ERROR_NOT_SUPPORTED, 0),
    }
}

/// The accepting program window's client rectangle on screen, or
/// None when there is no honest drop target: no window, it never
/// asked (DragAcceptFiles / WS_EX_ACCEPTFILES), it is minimised,
/// or a modal box, common dialog or context menu owns it.  The
/// desktop lights exactly this rectangle and nothing else.
pub fn gui_drop_rect(slot: usize) -> Option<(i32, i32, i32, i32)> { set_active(slot);
    let g = &state().gui;
    (g.exists && g.visible && !g.minimized && g.accept_files
        && !g.modal.active && !g.dialog.active && !g.color.active
        && !g.font.active && g.context_menu == 0)
        .then_some((g.x, g.y + TITLE_H + menu_h(g),
                    client_w_of(g), client_h_of(g)))
}

/// Flow's Files let go over the accepting window.  One real
/// HDROP is built in the program's own memory -- a DROPFILES
/// header with the client drop point and wide absolute `C:\\`
/// paths, at most sixteen normalised FLOWDATA paths, printable
/// ASCII, no protected place and no `.`/`..` segment -- and
/// WM_DROPFILES is queued with it.  Checked whole before the
/// block exists; a full queue or no room refuses whole rather
/// than dropping a message nobody can read.  The block is the
/// program's until its DragFinish, as on Windows, and no file
/// moves here: what a drop means is the program's to decide.
pub fn gui_drop_files(slot: usize, paths: &[[u8; 64]], lens: &[usize],
                      screen_x: i32, screen_y: i32) -> bool { set_active(slot);
    let Some((cx, cy, cw, ch)) = gui_drop_rect(slot) else { return false };
    if paths.is_empty() || paths.len() > CLIPBOARD_FILE_MAX
        || lens.len() != paths.len()
        || !inside(screen_x, screen_y, cx, cy, cw, ch)
        || !paths.iter().zip(lens).all(|(p, &n)| {
            (1..=60).contains(&n) && hdrop_path_ok(&p[..n])
                && p[..n].iter().all(|b| (0x20..0x7f).contains(b)
                    && !matches!(b, b'\\' | b':'))
                && p[..n].split(|&b| b == b'/')
                    .all(|s| !s.is_empty() && s != b"." && s != b"..")
        })
        || paths.iter().zip(lens).enumerate().any(|(i, (p, &n))| {
            paths[..i].iter().zip(&lens[..i])
                .any(|(q, &m)| q[..m].eq_ignore_ascii_case(&p[..n]))
        })
    {
        return false;
    }
    let state = state();
    if state.gui.queue_len >= state.gui.queue.len() {
        return false;
    }
    let Some(pending) = state.gui.drops.iter().position(|d| !d.used)
    else { return false };
    let chars: usize = lens.iter().map(|n| n + 4).sum::<usize>() + 1;
    let size = 20 + chars * 2;
    // Reserved whole now, written at GetMessage: this task's CR3
    // is the desktop's, never the program's.
    let Some(slot) = state.globals.iter().position(|g| !g.used)
    else { return false };
    let units = size.div_ceil(256).max(1);
    let Some(at) = alloc_units(&mut state.heap_bitmap, state.arena_pages * 16, units)
    else { return false };
    state.globals[slot] = Global {
        used: true, at, units, size, locks: 0,
        clipboard: false, clip_format: 0,
    };
    let address = global_address(&state.globals[slot]);
    let mut drop = PendingDrop {
        used: true, address, bytes: units * 256,
        x: screen_x - cx, y: screen_y - cy, count: paths.len(),
        paths: [[0; 64]; CLIPBOARD_FILE_MAX],
        lens: [0; CLIPBOARD_FILE_MAX],
    };
    drop.paths[..paths.len()].copy_from_slice(paths);
    drop.lens[..lens.len()].copy_from_slice(lens);
    state.gui.drops[pending] = drop;
    enqueue(&mut state.gui, HWND, WM_DROPFILES, address, 0, 0);
    state.gui.generation += 1;
    serial::write(b"win32 gui: WM_DROPFILES queued files=");
    serial::num(paths.len() as u64);
    serial::write(b" point=");
    serial::num((screen_x - cx) as u64); serial::write(b",");
    serial::num((screen_y - cy) as u64); serial::write(b"\n");
    true
}


/// Lay one reserved HDROP in the program's memory, in the
/// program's own syscall where its CR3 is loaded.
fn drop_deliver(process: usize, gui: &mut Gui, address: u64) -> bool {
    let Some(at) = gui.drops.iter().position(|d| d.used && d.address == address)
    else { return true };
    let drop = gui.drops[at];
    gui.drops[at] = NO_DROP;
    let mut head = [0u8; 20];
    head[0..4].copy_from_slice(&20u32.to_le_bytes());
    head[4..8].copy_from_slice(&drop.x.to_le_bytes());
    head[8..12].copy_from_slice(&drop.y.to_le_bytes());
    head[16..20].copy_from_slice(&1u32.to_le_bytes()); // fWide
    let mut ok = zero_user(process, address, drop.bytes)
        && copy_to_user(process, address, &head);
    let mut out_at = address + 20;
    for i in 0..drop.count {
        let mut name = [0u8; 64];
        name[..3].copy_from_slice(b"C:\\");
        for (j, &b) in drop.paths[i][..drop.lens[i]].iter().enumerate() {
            name[3 + j] = if b == b'/' { b'\\' } else { b };
        }
        let n = 3 + drop.lens[i];
        let mut out = [0u8; 130];
        for (j, &b) in name[..n].iter().enumerate() { out[j * 2] = b; }
        ok &= copy_to_user(process, out_at, &out[..(n + 1) * 2]);
        out_at += ((n + 1) * 2) as u64;
    }
    ok
}

// ---- LISTBOX / COMBOBOX items ------------------------------------------------
// Items live joined by \n in the control's own text buffer, so a
// list costs no allocation and the bound is plain: 64 items, 63
// ASCII or 127 UTF-8 bytes each, 2,047 bytes together.  Every mutation
// is checked whole before a byte moves.

pub fn gui_item_count(c: &GuiControl) -> usize {
    if c.text_len == 0 { 0 }
    else { c.text[..c.text_len].iter().filter(|&&b| b == b'\n').count() + 1 }
}

pub fn gui_item(c: &GuiControl, index: usize) -> &[u8] {
    let mut start = 0;
    for _ in 0..index {
        match c.text[start..c.text_len].iter().position(|&b| b == b'\n') {
            Some(i) => start += i + 1,
            None => return &[],
        }
    }
    if start >= c.text_len { return &[]; }
    let end = c.text[start..c.text_len].iter().position(|&b| b == b'\n')
        .map(|i| start + i).unwrap_or(c.text_len);
    &c.text[start..end]
}

fn item_offset(c: &GuiControl, index: usize) -> usize {
    if index >= gui_item_count(c) { return c.text_len; }
    let mut start = 0;
    for _ in 0..index {
        start += c.text[start..c.text_len].iter().position(|&b| b == b'\n')
            .unwrap_or(0) + 1;
    }
    start
}

/// Insert one checked item; None when the item table or the byte
/// bound is full (the caller's LB_ERRSPACE / CB_ERRSPACE).
fn item_insert(c: &mut GuiControl, index: usize, item: &[u8]) -> Option<usize> {
    let count = gui_item_count(c);
    let index = index.min(count);
    let extra = item.len() + usize::from(count > 0);
    if count >= GUI_MAX_ITEMS || c.text_len + extra > 2047 { return None; }
    if count == 0 {
        c.text[..item.len()].copy_from_slice(item);
        c.text_len = item.len();
    } else if index == count {
        c.text[c.text_len] = b'\n';
        c.text[c.text_len + 1..c.text_len + 1 + item.len()].copy_from_slice(item);
        c.text_len += extra;
    } else {
        let at = item_offset(c, index);
        c.text.copy_within(at..c.text_len, at + item.len() + 1);
        c.text[at..at + item.len()].copy_from_slice(item);
        c.text[at + item.len()] = b'\n';
        c.text_len += extra;
    }
    c.item_data.copy_within(index..count, index + 1);
    c.item_data[index] = 0;
    c.tree_meta.copy_within(index..count, index + 1);
    c.tree_meta[index] = 0;
    if c.sel >= index as i32 { c.sel += 1; }
    Some(index)
}

fn item_delete(c: &mut GuiControl, index: usize) -> bool {
    let count = gui_item_count(c);
    if index >= count { return false; }
    let at = item_offset(c, index);
    let len = gui_item(c, index).len();
    if count == 1 {
        c.text_len = 0;
    } else if index + 1 == count {
        c.text_len = at - 1;
    } else {
        c.text.copy_within(at + len + 1..c.text_len, at);
        c.text_len -= len + 1;
    }
    c.item_data.copy_within(index + 1..count, index);
    c.item_data[count - 1] = 0;
    c.tree_meta.copy_within(index + 1..count, index);
    c.tree_meta[count - 1] = 0;
    if c.sel == index as i32 { c.sel = -1; }
    else if c.sel > index as i32 { c.sel -= 1; }
    c.top = c.top.min(gui_item_count(c).saturating_sub(1));
    true
}

fn fold(b: u8) -> u8 { b.to_ascii_lowercase() }

fn item_find(c: &GuiControl, start: i32, wanted: &[u8], exact: bool) -> i32 {
    let count = gui_item_count(c) as i32;
    if count == 0 || wanted.is_empty() { return -1; }
    // Windows searches after `start`, wrapping once; -1 from the top.
    for step in 1..=count {
        let i = (start + step).rem_euclid(count);
        let item = gui_item(c, i as usize);
        let hit = if exact {
            item.len() == wanted.len()
                && item.iter().zip(wanted).all(|(&a, &b)| fold(a) == fold(b))
        } else {
            item.len() >= wanted.len()
                && item[..wanted.len()].iter().zip(wanted)
                    .all(|(&a, &b)| fold(a) == fold(b))
        };
        if hit { return i; }
    }
    -1
}

pub fn gui_list_rows(c: &GuiControl) -> usize {
    ((c.h - 8) / GUI_ROW_H).max(1) as usize
}

/// Scrollbar thumb (y offset, height) inside a list, when it overflows.
pub fn gui_list_thumb(c: &GuiControl) -> Option<(i32, i32)> {
    let (count, rows) = (gui_item_count(c), gui_list_rows(c));
    if count <= rows { return None; }
    let track = c.h - 12;
    let thumb = (track * rows as i32 / count as i32).max(24);
    let y = 6 + (track - thumb) * c.top.min(count - rows) as i32
        / (count - rows) as i32;
    Some((y, thumb))
}

pub fn gui_combo_closed_h(c: &GuiControl) -> i32 { c.h.min(38) }

/// The open dropdown: (y in client coordinates, rows shown).  Below
/// the box, or above it when the client area has no room below.
pub fn gui_combo_drop(c: &GuiControl, client_h: i32) -> (i32, usize) {
    let rows = gui_item_count(c).clamp(1, 8);
    let h = rows as i32 * GUI_ROW_H + 8;
    let below = c.y + gui_combo_closed_h(c) + 4;
    if below + h <= client_h { (below, rows) }
    else { ((c.y - h - 4).max(0), rows) }
}

/// Keep the chosen row on screen.
fn item_reveal(c: &mut GuiControl, rows: usize) {
    let count = gui_item_count(c);
    if c.sel >= 0 {
        let sel = c.sel as usize;
        if sel < c.top { c.top = sel; }
        if sel >= c.top + rows { c.top = sel + 1 - rows; }
    }
    c.top = c.top.min(count.saturating_sub(rows.min(count.max(1))));
}

/// One user selection, however it arrived: the parent hears the
/// ordinary notification (a list without LBS_NOTIFY stays silent,
/// as on Windows).  Programmatic SETCURSEL never comes through here.
fn item_choose(gui: &mut Gui, slot: usize, index: i32, double: bool) {
    let rows = if gui.controls[slot].kind == GUI_LIST {
        gui_list_rows(&gui.controls[slot])
    } else { 8 };
    let c = &mut gui.controls[slot];
    if index < 0 || index as usize >= gui_item_count(c) { return; }
    c.sel = index;
    item_reveal(c, rows);
    let (kind, id, notify, generation) = (c.kind, c.id, c.notify, c.generation);
    gui.generation += 1;
    let handle = control_handle(slot, generation);
    serial::write(if kind == GUI_LIST {
        b"win32 gui: LISTBOX id=".as_slice()
    } else { b"win32 gui: COMBOBOX id=" });
    serial::num(id as u64);
    serial::write(b" sel=");
    serial::num(index as u64);
    serial::write(if double { b" double\n".as_slice() } else { b"\n" });
    if kind == GUI_COMBO || notify {
        // LBN_SELCHANGE / CBN_SELCHANGE are both 1; LBN_DBLCLK is 2.
        enqueue_command(gui, id, if double { 2 } else { 1 }, handle);
    }
}

fn enqueue_command(gui: &mut Gui, id: i32, code: u32, control: u64) {
    let w = ((code & 0xffff) << 16 | (id as u32 & 0xffff)) as u64;
    enqueue(gui, HWND, WM_COMMAND, w, control, 0);
}


/// Trackbar geometry shared by drawing and hit-testing: the thumb
/// centre for the control's real value.
pub fn gui_track_x(c: &GuiControl) -> i32 {
    let span = (c.hi as i64 - c.lo as i64).max(1);
    c.x + 14 + ((c.w - 28) as i64 * (c.sel.clamp(c.lo,c.hi) as i64 - c.lo as i64) / span) as i32
}
fn range_set(g: &mut Gui, slot: usize, value: i64) -> i32 {
    let c = &mut g.controls[slot];
    let was = c.sel;
    c.sel = value.clamp(c.lo as i64, c.hi as i64) as i32;
    if c.sel != was { g.generation += 1; }
    was
}
fn track_notify(g: &mut Gui, slot: usize, code: u32) {
    let c = g.controls[slot];
    let handle = control_handle(slot, c.generation);
    let w = (((c.sel as u32) & 0xffff) << 16 | code) as u64;
    enqueue(g, HWND, WM_HSCROLL, w, handle, 0);
    serial::write(b"win32 gui: TRACKBAR id="); serial::num(c.id as u64);
    serial::write(b" value=");
    if c.sel < 0 { serial::write(b"-"); }
    serial::num(c.sel.unsigned_abs() as u64); serial::write(b"\n");
}
fn track_from_x(g: &mut Gui, slot: usize, x: i32, code: u32) {
    let c = g.controls[slot];
    let at = (x - c.x - 14).clamp(0, (c.w - 28).max(1)) as i64;
    let span = c.hi as i64 - c.lo as i64;
    let value = c.lo as i64 + (at * span + (c.w - 28).max(1) as i64 / 2) / (c.w - 28).max(1) as i64;
    let was = range_set(g, slot, value);
    if g.controls[slot].sel != was || code == 4 { track_notify(g, slot, code); }
}


// ---- standard scroll bar ---------------------------------------------------
// The predefined SCROLLBAR control, Flow's own: horizontal or
// vertical, a real range, page size and position, arrows that can
// be disabled one at a time, a proportional thumb, and the ordinary
// WM_HSCROLL/WM_VSCROLL codes (line, page, thumb track and
// position, top and bottom, end scroll).  As on Windows the control
// never moves its own position for the user: it tells the parent,
// the parent decides, and SetScrollInfo/SetScrollPos (or the SBM_
// messages) put the thumb where the program says.  nTrackPos is
// the thumb's proposed place while it is dragged.  A top-level
// window's own WS_HSCROLL/WS_VSCROLL bars are the same records and
// the same path, 24 pixels taken out of the client area as on
// Windows (GetClientRect, WM_SIZE, painting, controls and clicks
// all agree), the corner left empty when both are there, and their
// messages carry no control handle, as Windows sends them.  Size
// ShowScrollBar really shows and hides a bar the style asked for
// (or a SCROLLBAR control): the record, range and position stay,
// a hidden bar is drawn nowhere and takes no press, the client
// area grows or shrinks by its 24 pixels, the bar left standing
// stretches over the corner, and the program hears WM_SIZE with
// the new client and a repaint so it lays itself out again.
// A bar the style never asked for is refused rather than invented.
// Size grips, alignment styles, ScrollWindow and held-button
// auto-repeat are refused or not claimed, never imitated.  In the control
// record `button` is 1 for vertical, `sel` the position, `page`
// nPage, and parts[0..3] the track position, disabled arrows and
// the grab offset inside the thumb.
fn window_bar_present(g: &Gui, which: usize) -> bool {
    g.style & if which == 1 { WS_VSCROLL } else { WS_HSCROLL } != 0
}
/// Asked for by the style and not hidden by ShowScrollBar: the
/// only state that takes client room, paints or hears a press.
fn window_bar_shown(g: &Gui, which: usize) -> bool {
    window_bar_present(g, which) && g.win_bars[which].visible
}
fn window_bar_of(g: &Gui, which: usize) -> GuiControl {
    let mut c = g.win_bars[which];
    let (cw, ch) = (client_w_of(g), client_h_of(g));
    if which == 1 { (c.x, c.y, c.w, c.h) = (cw, 0, GUI_SCROLL_W, ch); }
    else { (c.x, c.y, c.w, c.h) = (0, ch, cw, GUI_SCROLL_W); }
    c
}
fn sync_window_bars(g: &mut Gui) {
    for i in 0..2 { let c = window_bar_of(g, i); g.win_bars[i] = c; }
}
/// A scroll record by slot: a control, or MAX_CONTROLS+0/1 for the
/// window's horizontal/vertical bar.
fn scroll_record(g: &Gui, slot: usize) -> GuiControl {
    if slot >= MAX_CONTROLS { window_bar_of(g, slot - MAX_CONTROLS) }
    else { g.controls[slot] }
}
fn scroll_record_mut(g: &mut Gui, slot: usize) -> &mut GuiControl {
    if slot >= MAX_CONTROLS { sync_window_bars(g); &mut g.win_bars[slot - MAX_CONTROLS] }
    else { &mut g.controls[slot] }
}
const WIN_BAR_HANDLE: u64 = 0x000f_5000; // a drag only, never a program's handle
pub fn gui_scroll_most(c: &GuiControl) -> i32 {
    if c.page > 0 {
        (c.hi as i64 - c.page as i64 + 1).max(c.lo as i64) as i32
    } else { c.hi }
}
fn scroll_normalize(c: &mut GuiControl) {
    c.sel = c.sel.clamp(c.lo, gui_scroll_most(c));
    c.parts[0] = c.parts[0].clamp(c.lo, gui_scroll_most(c));
}
/// Arrow size and thumb (start, length) along the bar, shared by
/// the compositor and hit-testing so the thumb drawn is the thumb
/// dragged.
pub fn gui_scroll_geometry(c: &GuiControl) -> (i32, i32, i32) {
    let (length, thick) = if c.button == 1 { (c.h, c.w) } else { (c.w, c.h) };
    let arrow = thick.min(length / 3).max(1);
    let track = (length - 2 * arrow).max(1);
    let most = gui_scroll_most(c);
    if most <= c.lo { return (arrow, arrow, track); }
    let span = c.hi as i64 - c.lo as i64 + 1;
    let thumb = if c.page > 0 {
        (track as i64 * c.page as i64 / span) as i32
    } else { 28 }.clamp(18.min(track), track);
    let start = arrow + ((track - thumb) as i64
        * (c.sel.clamp(c.lo, most) as i64 - c.lo as i64)
        / (most as i64 - c.lo as i64)) as i32;
    (arrow, start, thumb)
}
fn scroll_notify(g: &mut Gui, slot: usize, code: u32, pos: i32) {
    let c = scroll_record(g, slot);
    // A window bar's message carries no control handle, as on Windows.
    let handle = if slot >= MAX_CONTROLS { 0 } else { control_handle(slot, c.generation) };
    enqueue(g, HWND, if c.button == 1 { WM_VSCROLL } else { WM_HSCROLL },
            (((pos as u32) & 0xffff) << 16 | code) as u64, handle, 0);
    serial::write(if slot >= MAX_CONTROLS { b"win32 gui: window scroll bar ".as_slice() }
                  else { b"win32 gui: SCROLLBAR id=" });
    serial::num(if slot >= MAX_CONTROLS { (slot - MAX_CONTROLS) as u64 } else { c.id as u64 });
    serial::write(b" code="); serial::num(code as u64);
    serial::write(b" pos=");
    if pos < 0 { serial::write(b"-"); }
    serial::num(pos.unsigned_abs() as u64); serial::write(b"\n");
}
fn scroll_click(g: &mut Gui, slot: usize, x: i32, y: i32, handle: u64) {
    let c = scroll_record(g, slot);
    if gui_scroll_most(&c) <= c.lo { return; }
    let at = if c.button == 1 { y - c.y } else { x - c.x };
    let length = if c.button == 1 { c.h } else { c.w };
    let (arrow, start, thumb) = gui_scroll_geometry(&c);
    let code = if at < arrow {
        if c.parts[1] & 1 != 0 { return; } Some(0)          // SB_LINEUP/LEFT
    } else if at >= length - arrow {
        if c.parts[1] & 2 != 0 { return; } Some(1)          // SB_LINEDOWN/RIGHT
    } else if at < start { Some(2) }                        // SB_PAGEUP/LEFT
    else if at >= start + thumb { Some(3) }                 // SB_PAGEDOWN/RIGHT
    else { None };
    match code {
        Some(code) => {
            scroll_notify(g, slot, code, c.sel);
            scroll_notify(g, slot, 8, c.sel);              // SB_ENDSCROLL
        }
        None => {
            scroll_record_mut(g, slot).parts[0] = c.sel;
            scroll_record_mut(g, slot).parts[2] = at - start;
            g.dragging = handle;
        }
    }
    g.generation += 1;
}
fn scroll_drag(g: &mut Gui, slot: usize, x: i32, y: i32, code: u32) {
    let c = scroll_record(g, slot);
    let most = gui_scroll_most(&c);
    if most <= c.lo { return; }
    let at = if c.button == 1 { y - c.y } else { x - c.x };
    let length = if c.button == 1 { c.h } else { c.w };
    let (arrow, _, thumb) = gui_scroll_geometry(&c);
    let room = (length - 2 * arrow - thumb).max(1) as i64;
    let start = (at - c.parts[2]).clamp(arrow, arrow + room as i32) as i64;
    let value = c.lo as i64 + ((start - arrow as i64)
        * (most as i64 - c.lo as i64) + room / 2) / room;
    let value = value.clamp(c.lo as i64, most as i64) as i32;
    if value == c.parts[0] && code == 5 { return; }
    scroll_record_mut(g, slot).parts[0] = value;
    g.generation += 1;
    scroll_notify(g, slot, code, value);
}

// ---- status bar and up-down (spin) --------------------------------------
// The two ordinary common controls a settings or converter program
// stops on next.  A status bar holds up to eight real parts with
// their own texts and right edges (no size grip, tooltips, icons,
// owner-drawn or simple mode claimed).  An up-down is vertical,
// decimal, one step a click, optionally wrapping, and really drives
// its buddy EDIT: UDS_SETBUDDYINT writes the number in, a number the
// user typed is read back before stepping, UDS_ARROWKEYS lets Up and
// Down in the buddy step it, and the parent hears WM_VSCROLL with
// SB_THUMBPOSITION, as on Windows.  No acceleration table, hex base,
// horizontal or auto-buddy alignment is claimed.
fn parse_int(bytes: &[u8]) -> Option<i32> {
    let mut s = bytes;
    while s.first() == Some(&b' ') { s = &s[1..]; }
    while s.last() == Some(&b' ') { s = &s[..s.len()-1]; }
    let (sign, digits) = match s.first() {
        Some(b'-') => (-1i64, &s[1..]),
        Some(b'+') => (1, &s[1..]),
        _ => (1, s),
    };
    if digits.is_empty() || digits.len() > 10
        || !digits.iter().all(|b| b.is_ascii_digit()) { return None; }
    let mut v = 0i64;
    for b in digits { v = v * 10 + (b - b'0') as i64; }
    i32::try_from(sign * v).ok()
}
fn spin_buddy(g: &Gui, slot: usize) -> Option<usize> {
    let h = g.controls[slot].buddy;
    (h != 0).then(|| find_control(g, h)).flatten()
        .filter(|&i| g.controls[i].kind == GUI_EDIT)
}
fn spin_sync(g: &mut Gui, slot: usize, notify: bool) {
    if g.controls[slot].spin_flags & 0x0002 == 0 { return; }
    let Some(edit) = spin_buddy(g, slot) else { return };
    let value = g.controls[slot].sel;
    let mut buf = [0u8; 12]; let mut n = 0;
    if value < 0 { buf[n] = b'-'; n += 1; }
    let mut d = [0u8; 10]; let mut m = 0; let mut v = value.unsigned_abs();
    loop { d[m] = b'0' + (v % 10) as u8; m += 1; v /= 10; if v == 0 { break; } }
    while m > 0 { m -= 1; buf[n] = d[m]; n += 1; }
    let c = &mut g.controls[edit];
    if c.text[..c.text_len] == buf[..n] { return; }
    c.text[..n].copy_from_slice(&buf[..n]);
    c.text_len = n; c.caret = n; c.anchor = n;
    edit_history_clear(edit);
    g.generation += 1;
    if notify {
        let (id, h) = (g.controls[edit].id,
                       control_handle(edit, g.controls[edit].generation));
        enqueue_command(g, id, EN_CHANGE, h);
    }
}
fn spin_from_buddy(g: &mut Gui, slot: usize) -> bool {
    // A number the user typed wins over the remembered one.
    if g.controls[slot].spin_flags & 0x0002 == 0 { return true; }
    let Some(edit) = spin_buddy(g, slot) else { return true };
    let c = g.controls[edit];
    match parse_int(&c.text[..c.text_len]) {
        Some(v) => { range_set(g, slot, v as i64); true }
        None => false,
    }
}
fn spin_step(g: &mut Gui, slot: usize, delta: i64) {
    spin_from_buddy(g, slot);
    let c = g.controls[slot];
    let mut v = c.sel as i64 + delta;
    if c.spin_flags & 0x0001 != 0 { // UDS_WRAP
        if v > c.hi as i64 { v = c.lo as i64; }
        if v < c.lo as i64 { v = c.hi as i64; }
    }
    range_set(g, slot, v);
    spin_sync(g, slot, true);
    let c = g.controls[slot];
    let handle = control_handle(slot, c.generation);
    // SB_THUMBPOSITION with the new position, the one notification
    // an up-down really sends its parent.
    enqueue(g, HWND, WM_VSCROLL,
            (((c.sel as u32) & 0xffff) << 16 | 4) as u64, handle, 0);
    serial::write(b"win32 gui: UPDOWN id="); serial::num(c.id as u64);
    serial::write(b" value=");
    if c.sel < 0 { serial::write(b"-"); }
    serial::num(c.sel.unsigned_abs() as u64); serial::write(b"\n");
    g.generation += 1;
}
fn spin_key(g: &mut Gui, slot: usize, message: u32, vk: u64) -> bool {
    if message != WM_KEYDOWN || !matches!(vk, 0x26 | 0x28) { return false; }
    let spin = if g.controls[slot].kind == GUI_SPIN { Some(slot) }
    else if g.controls[slot].kind == GUI_EDIT {
        let h = control_handle(slot, g.controls[slot].generation);
        g.controls.iter().position(|c| c.used && c.kind == GUI_SPIN
            && c.buddy == h && c.spin_flags & 0x0020 != 0)
    } else { None };
    let Some(spin) = spin else { return false };
    if !operable(&g.controls[spin]) { return false; }
    spin_step(g, spin, if vk == 0x26 { 1 } else { -1 });
    true
}
fn status_texts(c: &GuiControl) -> [[u8; 128]; 8] {
    let mut out = [[0u8; 128]; 8];
    for i in 0..(c.part_count as usize).min(8) {
        let t = gui_item(c, i);
        out[i][..t.len().min(127)].copy_from_slice(&t[..t.len().min(127)]);
        out[i][127] = t.len().min(127) as u8;
    }
    out
}
fn status_store(c: &mut GuiControl, texts: &[[u8; 128]; 8]) {
    c.text = [0; 2048]; c.text_len = 0;
    for i in 0..(c.part_count as usize).min(8) {
        if i > 0 { c.text[c.text_len] = b'\n'; c.text_len += 1; }
        let n = texts[i][127] as usize;
        c.text[c.text_len..c.text_len+n].copy_from_slice(&texts[i][..n]);
        c.text_len += n;
    }
}


// ---- tab control -----------------------------------------------------------
// SysTabControl32, one honest row: up to eight text tabs that really
// fit the control, each with its lParam, mouse and Left/Right/Home/End
// selection, and WM_NOTIFY/TCN_SELCHANGE with a real NMHDR in the
// process's own page.  Programmatic TCM_SETCURSEL is silent, as on
// Windows.  No images, owner drawing, buttons, vertical or multiline
// rows, tooltips, scrolling overflow or TCN_SELCHANGING veto (the
// queue is asynchronous) is claimed; unsupported styles and masks are
// refused whole.
pub const GUI_TAB_H: i32 = 42;
fn gui_tab_width(text: &[u8]) -> i32 { (gui_ui_width(text) + 38).clamp(88, 196) }
pub fn gui_tab_rect(c: &GuiControl, index: usize) -> (i32, i32, i32, i32) {
    let mut x = 4;
    for i in 0..index.min(gui_item_count(c)) { x += gui_tab_width(gui_item(c, i)) + 4; }
    (x, 0, if index < gui_item_count(c) { gui_tab_width(gui_item(c, index)) } else { 0 }, GUI_TAB_H)
}
fn tabs_fit(c: &GuiControl, extra: i32) -> bool {
    let used: i32 = (0..gui_item_count(c)).map(|i| gui_tab_width(gui_item(c, i)) + 4).sum();
    used + extra + 4 <= c.w
}
fn tab_choose(g: &mut Gui, slot: usize, index: i32) {
    let c = g.controls[slot];
    if index < 0 || index as usize >= gui_item_count(&c) || c.sel == index { return; }
    g.controls[slot].sel = index;
    g.generation += 1;
    let handle = control_handle(slot, c.generation);
    // l carries the control and ch the code until GetMessage lays a
    // real NMHDR in user memory, so queued notifications cannot
    // overwrite one another before the program receives them.
    enqueue(g, HWND, WM_NOTIFY, c.id as u64, handle, (-551i32) as u32);
    serial::write(b"win32 gui: TAB id="); serial::num(c.id as u64);
    serial::write(b" sel="); serial::num(index as u64); serial::write(b"\n");
}

// ---- month calendar ----------------------------------------------------------
// SysMonthCal32, one honest month: the real RTC day at creation, the
// trailing and leading days of the months either side, one selection,
// month arrows, arrows and Page Up/Down on the keyboard, a first day
// of the week, a month delta, an optional min/max range, and
// WM_NOTIFY MCN_SELCHANGE / MCN_SELECT with a real NMSELCHANGE in the
// process's own page.  Programmatic MCM_SETCURSEL is silent, as on
// Windows.  No multiple selection, day states, week numbers, colours,
// hit-testing, date-time picker, year/decade views or locale beyond
// Flow's Arabic and English month names is claimed; unsupported
// styles and messages are refused whole.  Dates are 1601..9999, the
// civil arithmetic is exact (leap years included), and the clock is
// whatever the firmware RTC says, with no timezone pretended.
// State, in the control's own fields: parts is the selection, the
// month shown and today; lo/hi are packed range ends (0 for none),
// line the first weekday (0 = Sunday), page the month delta.
pub const GUI_CAL_HEAD_H: i32 = 46;
pub const GUI_CAL_GRID_Y: i32 = 78;
fn cal_leap(y: i32) -> bool { y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) }
pub fn gui_cal_days(y: i32, m: i32) -> i32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if cal_leap(y) => 29,
        2 => 28,
        _ => 0,
    }
}
fn cal_valid(d: (i32, i32, i32)) -> bool {
    (1601..=9999).contains(&d.0) && (1..=12).contains(&d.1)
        && d.2 >= 1 && d.2 <= gui_cal_days(d.0, d.1)
}
fn cal_pack(d: (i32, i32, i32)) -> i32 { d.0 * 10_000 + d.1 * 100 + d.2 }
fn cal_unpack(v: i32) -> (i32, i32, i32) { (v / 10_000, v / 100 % 100, v % 100) }
pub fn gui_cal_weekday(d: (i32, i32, i32)) -> i32 {
    // 1601-01-01 was a Monday; 0 here is Sunday.
    (filetime_days(d.0 as i64, d.1 as i64, d.2 as i64) + 1).rem_euclid(7) as i32
}
fn cal_from_days(days: i64) -> (i32, i32, i32) {
    // Civil from days since 1601-01-01, the standard era arithmetic
    // filetime_days runs the other way.
    let z = days - 134_774 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    ((y + i64::from(m <= 2)) as i32, m as i32, d as i32)
}
fn cal_add_days(d: (i32, i32, i32), delta: i64) -> (i32, i32, i32) {
    cal_from_days(filetime_days(d.0 as i64, d.1 as i64, d.2 as i64) + delta)
}
fn cal_add_months(d: (i32, i32, i32), delta: i32) -> (i32, i32, i32) {
    let at = d.0 * 12 + (d.1 - 1) + delta;
    let (y, m) = (at.div_euclid(12), at.rem_euclid(12) + 1);
    (y, m, d.2.min(gui_cal_days(y, m).max(1)))
}
pub fn gui_cal_selected(c: &GuiControl) -> (i32, i32, i32) {
    (c.parts[0], c.parts[1], c.parts[2])
}
pub fn gui_cal_view(c: &GuiControl) -> (i32, i32) { (c.parts[3], c.parts[4]) }
pub fn gui_cal_today(c: &GuiControl) -> (i32, i32, i32) {
    (c.parts[5], c.parts[6], c.parts[7])
}
/// One of the 42 cells drawn, and the date really in it: the same
/// geometry for the compositor and the click, so the day drawn is
/// the day chosen.
pub fn gui_cal_cell(c: &GuiControl, index: usize)
    -> (i32, i32, i32, i32, (i32, i32, i32))
{
    let (vy, vm) = gui_cal_view(c);
    let first = (vy, vm, 1);
    let back = (gui_cal_weekday(first) - c.line).rem_euclid(7);
    let date = cal_add_days(first, index as i64 - back as i64);
    let cw = (c.w - 20) / 7;
    let ch = (c.h - GUI_CAL_GRID_Y - 34) / 6;
    (10 + (index % 7) as i32 * cw, GUI_CAL_GRID_Y + (index / 7) as i32 * ch,
     cw, ch, date)
}
fn cal_in_range(c: &GuiControl, d: (i32, i32, i32)) -> bool {
    cal_valid(d) && (c.lo == 0 || cal_pack(d) >= c.lo)
        && (c.hi == 0 || cal_pack(d) <= c.hi)
}
fn cal_store(c: &mut GuiControl, d: (i32, i32, i32)) {
    c.parts[0] = d.0; c.parts[1] = d.1; c.parts[2] = d.2;
    c.parts[3] = d.0; c.parts[4] = d.1;
}
fn cal_choose(g: &mut Gui, slot: usize, d: (i32, i32, i32), explicit: bool) {
    let c = g.controls[slot];
    if !cal_in_range(&c, d) { return; }
    let changed = gui_cal_selected(&c) != d;
    cal_store(&mut g.controls[slot], d);
    g.generation += 1;
    if changed {
        enqueue_notify(g, slot, -749, [d.0, d.1, d.2, 0, 0, 0, 0], 0);
    }
    if explicit {
        enqueue_notify(g, slot, -746, [d.0, d.1, d.2, 0, 0, 0, 0], 0);
    }
    serial::write(b"win32 gui: MONTHCAL id="); serial::num(c.id as u64);
    serial::write(b" sel="); serial::num(d.0 as u64); serial::write(b"-");
    serial::num(d.1 as u64); serial::write(b"-"); serial::num(d.2 as u64);
    serial::write(b"\n");
}
fn cal_today() -> (i32, i32, i32) {
    match crate::rtc::now() {
        Some(t) if cal_valid((t.year as i32, t.month as i32, t.day as i32)) =>
            (t.year as i32, t.month as i32, t.day as i32),
        _ => (2026, 1, 1),
    }
}

// ---- date-time picker --------------------------------------------------------
// SysDateTimePick32, one honest field box: the real RTC date and
// time at creation, short/long/century date or time styles, an
// up-down or a drop-down month (the same exact civil arithmetic as
// the month calendar above), a DTS_SHOWNONE check box with a real
// GDT_NONE state, an optional min/max range, a checked custom
// format (yyyy yy MMMM MMM MM M dddd ddd dd d HH H hh h mm m ss s
// tt t and quoted literals), segmented keyboard editing (arrows,
// typing digits, A/P), DTS_APPCANPARSE free-text editing (typing
// starts a plain string of up to 48 ASCII bytes, Enter sends
// DTN_USERSTRING with a real NMDATETIMESTRING and the program's
// own parse decides, Escape cancels, an answer the program marks
// GDT_ERROR or leaves unanswered keeps the old value whole), and
// WM_NOTIFY DTN_DATETIMECHANGE / DTN_DROPDOWN / DTN_CLOSEUP with
// a real NMDATETIMECHANGE in the process's own page.
// Programmatic DTM_SETSYSTEMTIME is silent, as on Windows.  No
// separate month-calendar window (DTM_GETMONTHCAL answers NULL),
// no colours,
// fonts or month-calendar style messages are claimed; unsupported
// styles, formats and messages are refused whole.
// State, in the control's own fields: parts is year, month, day,
// hour, minute, second, the none flag and a spare; sel the active
// field; top the drop-down's view month packed year*100+month;
// text the custom format (empty for the style's own); item_data[0]
// and [1] the range ends as total seconds + 1 (0 for none), [2]
// and [3] the digits being typed and how many, [4..12] the
// free-text bytes packed eight to a word; parts[7] the free-text
// length + 1 while editing (0 when not), caret its caret, line
// the last parse was refused; spin_flags the style's low word.
pub const GUI_DTP_DROP_H: i32 = 308;
const DTP_MONTHS_EN: [&str; 12] = ["January", "February", "March", "April",
    "May", "June", "July", "August", "September", "October", "November",
    "December"];
const DTP_MONTHS_AR: [&str; 12] = ["كانون الثاني", "شباط", "آذار", "نيسان",
    "أيار", "حزيران", "تموز", "آب", "أيلول", "تشرين الأول", "تشرين الثاني",
    "كانون الأول"];
const DTP_DAYS_EN: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday",
    "Thursday", "Friday", "Saturday"];
const DTP_DAYS_AR: [&str; 7] = ["الأحد", "الاثنين", "الثلاثاء", "الأربعاء",
    "الخميس", "الجمعة", "السبت"];
pub fn gui_dtp_updown(c: &GuiControl) -> bool { c.spin_flags & 1 != 0 }
pub fn gui_dtp_shownone(c: &GuiControl) -> bool { c.spin_flags & 2 != 0 }
pub fn gui_dtp_none(c: &GuiControl) -> bool { c.parts[6] != 0 }
pub fn gui_dtp_value(c: &GuiControl) -> [i32; 6] {
    [c.parts[0], c.parts[1], c.parts[2], c.parts[3], c.parts[4], c.parts[5]]
}
pub fn gui_dtp_today() -> (i32, i32, i32) { cal_today() }
pub fn gui_dtp_appcanparse(c: &GuiControl) -> bool { c.spin_flags & 0x10 != 0 }
pub fn gui_dtp_editing(c: &GuiControl) -> bool { c.parts[7] > 0 }
pub fn gui_dtp_free_len(c: &GuiControl) -> usize {
    if c.parts[7] > 0 { (c.parts[7] - 1).clamp(0, 48) as usize } else { 0 }
}
pub fn gui_dtp_free_text(c: &GuiControl, out: &mut [u8; 48]) -> usize {
    let n = gui_dtp_free_len(c);
    for i in 0..n {
        out[i] = (c.item_data[4 + i / 8] >> (8 * (i % 8))) as u8;
    }
    n
}
fn dtp_free_store(c: &mut GuiControl, text: &[u8], caret: usize) {
    let n = text.len().min(48);
    for word in &mut c.item_data[4..12] { *word = 0; }
    for i in 0..n {
        c.item_data[4 + i / 8] |= (text[i] as u64) << (8 * (i % 8));
    }
    c.parts[7] = n as i32 + 1;
    c.caret = caret.min(n);
}
fn dtp_free_clear(c: &mut GuiControl) {
    c.parts[7] = 0;
    c.caret = 0;
}
fn dtp_is_time(c: &GuiControl) -> bool { c.spin_flags & 0x0d == 9 }
fn dtp_format(c: &GuiControl) -> &[u8] {
    if c.text_len > 0 { return &c.text[..c.text_len]; }
    if dtp_is_time(c) { b"h:mm:ss tt" }
    else if c.spin_flags & 0x0c == 4 { b"dddd, MMMM dd, yyyy" }
    else if c.spin_flags & 0x0c == 0x0c { b"MM/dd/yyyy" }
    else { b"M/d/yy" }
}
/// One format token at `at`: (field, width, bytes eaten); field -1
/// is a literal run, -2 a quoted literal.  Fields: 0 year, 1 month,
/// 2 day, 3 hour, 4 minute, 5 second, 6 AM/PM.
fn dtp_token(fmt: &[u8], at: usize) -> Option<(i32, usize, usize)> {
    let rest = &fmt[at..];
    for (word, field, width) in [
        (&b"yyyy"[..], 0, 4), (b"MMMM", 1, 9), (b"dddd", 2, 9),
        (b"MMM", 1, 3), (b"ddd", 2, 3), (b"yy", 0, 2), (b"MM", 1, 2),
        (b"dd", 2, 2), (b"HH", 3, 2), (b"hh", 3, 2), (b"mm", 4, 2),
        (b"ss", 5, 2), (b"tt", 6, 2),
    ] {
        if rest.starts_with(word) { return Some((field, width, word.len())); }
    }
    match rest[0] {
        b'M' => Some((1, 1, 1)), b'd' => Some((2, 1, 1)),
        b'H' | b'h' => Some((3, 1, 1)), b'm' => Some((4, 1, 1)),
        b's' => Some((5, 1, 1)), b't' => Some((6, 1, 1)),
        b'\'' => {
            let end = rest[1..].iter().position(|&b| b == b'\'')?;
            if end == 0 || end > 16 { return None; }
            Some((-2, 0, end + 2))
        }
        b if b.is_ascii_alphabetic() => None,
        _ => {
            let mut n = 1;
            while n < rest.len() && !rest[n].is_ascii_alphabetic()
                && rest[n] != b'\'' { n += 1; }
            Some((-1, 0, n))
        }
    }
}
fn dtp_format_ok(fmt: &[u8]) -> bool {
    if fmt.is_empty() || fmt.len() > 63 { return false; }
    let (mut at, mut fields) = (0, 0);
    while at < fmt.len() {
        let Some((field, _, eaten)) = dtp_token(fmt, at) else { return false };
        if field >= 0 { fields += 1; }
        at += eaten;
    }
    (1..=8).contains(&fields)
}
pub fn gui_dtp_field_count(c: &GuiControl) -> usize {
    let fmt = dtp_format(c);
    let (mut at, mut fields) = (0, 0);
    while at < fmt.len() {
        let Some((field, _, eaten)) = dtp_token(fmt, at) else { break };
        if field >= 0 { fields += 1; }
        at += eaten;
    }
    fields
}
fn dtp_field_at(c: &GuiControl, index: usize) -> Option<(i32, usize)> {
    let fmt = dtp_format(c);
    let (mut at, mut seen) = (0, 0);
    while at < fmt.len() {
        let (field, width, eaten) = dtp_token(fmt, at)?;
        if field >= 0 {
            if seen == index { return Some((field, width)); }
            seen += 1;
        }
        at += eaten;
    }
    None
}
fn dtp_push(out: &mut [u8; 160], len: &mut usize, bytes: &[u8]) {
    let n = bytes.len().min(out.len() - *len);
    out[*len..*len + n].copy_from_slice(&bytes[..n]);
    *len += n;
}
fn dtp_num(out: &mut [u8; 160], len: &mut usize, value: i32, width: usize) {
    let mut digits = [0u8; 8];
    let mut n = 0;
    let mut v = value.max(0);
    loop {
        digits[n] = b'0' + (v % 10) as u8;
        n += 1;
        v /= 10;
        if v == 0 { break; }
    }
    for _ in n..width { dtp_push(out, len, b"0"); }
    while n > 0 { n -= 1; dtp_push(out, len, &digits[n..n + 1]); }
}
/// The box's whole text and each field's byte span in it, so the
/// compositor, the click and GetWindowText can never disagree.
/// Arabic month and weekday names when the system is Arabic; the
/// digits stay the digits the program reads back.
pub fn gui_dtp_render(c: &GuiControl, arabic: bool, out: &mut [u8; 160])
    -> (usize, [(usize, usize); 8], usize)
{
    if gui_dtp_editing(c) {
        // The string being typed is the box's text, whole: the
        // compositor, the click and GetWindowText all read it.
        let mut free = [0u8; 48];
        let n = gui_dtp_free_text(c, &mut free);
        out[..n].copy_from_slice(&free[..n]);
        return (n, [(0, n), (0, 0), (0, 0), (0, 0),
                     (0, 0), (0, 0), (0, 0), (0, 0)], 1);
    }
    let v = gui_dtp_value(c);
    let fmt = dtp_format(c);
    let (mut len, mut spans, mut fields, mut at) = (0, [(0, 0); 8], 0, 0);
    while at < fmt.len() {
        let Some((field, width, eaten)) = dtp_token(fmt, at) else { break };
        let start = len;
        match field {
            -2 => dtp_push(out, &mut len, &fmt[at + 1..at + eaten - 1]),
            -1 => dtp_push(out, &mut len, &fmt[at..at + eaten]),
            0 => dtp_num(out, &mut len,
                         if width == 2 { v[0] % 100 } else { v[0] }, width),
            1 if width == 9 => dtp_push(out, &mut len,
                (if arabic { DTP_MONTHS_AR } else { DTP_MONTHS_EN })
                    [(v[1].clamp(1, 12) - 1) as usize].as_bytes()),
            1 if width == 3 => dtp_push(out, &mut len,
                &DTP_MONTHS_EN[(v[1].clamp(1, 12) - 1) as usize].as_bytes()[..3]),
            1 => dtp_num(out, &mut len, v[1], width),
            2 if width == 9 => dtp_push(out, &mut len,
                (if arabic { DTP_DAYS_AR } else { DTP_DAYS_EN })
                    [gui_cal_weekday((v[0], v[1], v[2])) as usize].as_bytes()),
            2 if width == 3 => dtp_push(out, &mut len,
                &DTP_DAYS_EN[gui_cal_weekday((v[0], v[1], v[2])) as usize]
                    .as_bytes()[..3]),
            2 => dtp_num(out, &mut len, v[2], width),
            3 => {
                // hh/h in the format means the 12-hour clock; the
                // token's own letter is the only witness left here.
                let twelve = fmt[at] == b'h';
                let shown = if twelve { (v[3] + 11) % 12 + 1 } else { v[3] };
                dtp_num(out, &mut len, shown, width);
            }
            4 => dtp_num(out, &mut len, v[4], width),
            5 => dtp_num(out, &mut len, v[5], width),
            _ => {
                let ap: &[u8] = if v[3] < 12 { b"AM" } else { b"PM" };
                dtp_push(out, &mut len, &ap[..if width == 1 { 1 } else { 2 }]);
            }
        }
        if field >= 0 && fields < 8 {
            spans[fields] = (start, len);
            fields += 1;
        }
        at += eaten;
    }
    (len, spans, fields)
}
fn dtp_total(v: [i32; 6]) -> i64 {
    filetime_days(v[0] as i64, v[1] as i64, v[2] as i64) * 86_400
        + v[3] as i64 * 3600 + v[4] as i64 * 60 + v[5] as i64
}
fn dtp_from_total(total: i64) -> [i32; 6] {
    let (days, secs) = (total.div_euclid(86_400), total.rem_euclid(86_400));
    let d = cal_from_days(days);
    [d.0, d.1, d.2, (secs / 3600) as i32, (secs / 60 % 60) as i32,
     (secs % 60) as i32]
}
fn dtp_valid(v: [i32; 6]) -> bool {
    cal_valid((v[0], v[1], v[2])) && (0..=23).contains(&v[3])
        && (0..=59).contains(&v[4]) && (0..=59).contains(&v[5])
}
fn dtp_in_range(c: &GuiControl, v: [i32; 6]) -> bool {
    let total = dtp_total(v);
    (c.item_data[0] == 0 || total + 1 >= c.item_data[0] as i64)
        && (c.item_data[1] == 0 || total + 1 <= c.item_data[1] as i64)
}
pub fn gui_dtp_date_allowed(c: &GuiControl, d: (i32, i32, i32)) -> bool {
    let v = gui_dtp_value(c);
    dtp_in_range(c, [d.0, d.1, d.2, v[3], v[4], v[5]])
}
fn dtp_clamped(c: &GuiControl, v: [i32; 6]) -> [i32; 6] {
    let mut total = dtp_total(v);
    if c.item_data[0] != 0 { total = total.max(c.item_data[0] as i64 - 1); }
    if c.item_data[1] != 0 { total = total.min(c.item_data[1] as i64 - 1); }
    dtp_from_total(total)
}
fn dtp_store(c: &mut GuiControl, v: [i32; 6]) {
    c.parts[..6].copy_from_slice(&v);
    c.top = (v[0] * 100 + v[1]).max(0) as usize;
}
fn dtp_notify(g: &mut Gui, slot: usize) {
    let c = g.controls[slot];
    let v = gui_dtp_value(&c);
    enqueue_notify(g, slot, -759,
                   [c.parts[6], v[0], v[1], v[2], v[3], v[4], v[5]], 0);
    serial::write(b"win32 gui: DTP id="); serial::num(c.id as u64);
    serial::write(b" value="); serial::num(v[0] as u64); serial::write(b"-");
    serial::num(v[1] as u64); serial::write(b"-"); serial::num(v[2] as u64);
    serial::write(b" "); serial::num(v[3] as u64); serial::write(b":");
    serial::num(v[4] as u64); serial::write(b":"); serial::num(v[5] as u64);
    if c.parts[6] != 0 { serial::write(b" none"); }
    serial::write(b"\n");
}
/// One user change, however it arrived: clamped to the range the
/// program set, and the parent hears DTN_DATETIMECHANGE.  The
/// programmatic door never comes through here.
fn dtp_choose(g: &mut Gui, slot: usize, v: [i32; 6]) {
    let c = g.controls[slot];
    if !dtp_valid(v) { return; }
    let v = dtp_clamped(&c, v);
    let changed = gui_dtp_value(&c) != v || c.parts[6] != 0;
    dtp_store(&mut g.controls[slot], v);
    g.controls[slot].parts[6] = 0;
    g.generation += 1;
    if changed { dtp_notify(g, slot); }
}
fn dtp_step(g: &mut Gui, slot: usize, delta: i32) {
    let c = g.controls[slot];
    if c.parts[6] != 0 {
        // Stepping a none box checks it again, value untouched.
        g.controls[slot].parts[6] = 0;
        g.generation += 1;
        dtp_notify(g, slot);
        return;
    }
    let Some((field, _)) = dtp_field_at(&c, c.sel.max(0) as usize) else {
        return;
    };
    let mut v = gui_dtp_value(&c);
    match field {
        0 => {
            let d = cal_add_months((v[0], v[1], v[2]), delta * 12);
            v[0] = d.0; v[1] = d.1; v[2] = d.2;
        }
        1 => {
            let d = cal_add_months((v[0], v[1], v[2]), delta);
            v[0] = d.0; v[1] = d.1; v[2] = d.2;
        }
        2 => {
            let d = cal_add_days((v[0], v[1], v[2]), delta as i64);
            v[0] = d.0; v[1] = d.1; v[2] = d.2;
        }
        3 => v[3] = (v[3] + delta).rem_euclid(24),
        4 => v[4] = (v[4] + delta).rem_euclid(60),
        5 => v[5] = (v[5] + delta).rem_euclid(60),
        _ => v[3] = (v[3] + 12) % 24,
    }
    if dtp_valid(v) { dtp_choose(g, slot, v); }
}
fn dtp_type_digit(g: &mut Gui, slot: usize, digit: i32) {
    let c = g.controls[slot];
    let Some((field, width)) = dtp_field_at(&c, c.sel.max(0) as usize) else {
        return;
    };
    if field == 6 { return; }
    let (min, max) = match field {
        0 => (1601, 9999),
        1 => (1, 12),
        2 => (1, gui_cal_days(c.parts[0], c.parts[1])),
        3 => (0, 23),
        _ => (0, 59),
    };
    let typed = c.item_data[2] as i32;
    let digits = c.item_data[3] as usize;
    let mut value = typed * 10 + digit;
    let mut count = digits + 1;
    if value > max { value = digit; count = 1; }
    let control = &mut g.controls[slot];
    control.item_data[2] = value as u64;
    control.item_data[3] = count as u64;
    if value >= min && value <= max {
        let mut v = gui_dtp_value(&c);
        match field {
            0 => {
                v[0] = if width == 2 {
                    (v[0] / 100) * 100 + value
                } else { value };
                v[2] = v[2].min(gui_cal_days(v[0], v[1]));
            }
            1 => {
                v[1] = value;
                v[2] = v[2].min(gui_cal_days(v[0], v[1]));
            }
            2 => v[2] = value,
            3 => {
                // An h field types on the 12-hour clock it shows.
                let twelve = dtp_format(&c).windows(1)
                    .any(|w| w == b"h");
                v[3] = if twelve && (1..=12).contains(&value) {
                    value % 12 + if v[3] >= 12 { 12 } else { 0 }
                } else { value };
            }
            4 => v[4] = value,
            _ => v[5] = value,
        }
        dtp_choose(g, slot, v);
    }
    let full = count >= width.max(2) || value * 10 > max;
    if full {
        let control = &mut g.controls[slot];
        control.item_data[2] = 0;
        control.item_data[3] = 0;
        let fields = gui_dtp_field_count(control) as i32;
        if control.sel + 1 < fields { control.sel += 1; }
        g.generation += 1;
    }
}
/// The drop-down month: (x, y, w, h) in client coordinates, below
/// the box or above it when the client area has no room below, and
/// right-aligned when the style asked.  The compositor and the
/// click share this, so the day drawn is the day chosen.
pub fn gui_dtp_drop(c: &GuiControl, client_w: i32, client_h: i32)
    -> (i32, i32, i32, i32)
{
    let w = c.w.max(308).min((client_w - 8).max(280));
    let x = if c.spin_flags & 0x20 != 0 { c.x + c.w - w } else { c.x };
    let x = x.clamp(4, (client_w - w - 4).max(4));
    let below = c.y + c.h + 4;
    let y = if below + GUI_DTP_DROP_H <= client_h { below }
        else { (c.y - GUI_DTP_DROP_H - 4).max(0) };
    (x, y, w, GUI_DTP_DROP_H)
}
pub fn gui_dtp_view(c: &GuiControl) -> (i32, i32) {
    ((c.top / 100) as i32, (c.top % 100).clamp(1, 12) as i32)
}
/// One of the drop-down's 42 cells, relative to the drop-down.
pub fn gui_dtp_cell(c: &GuiControl, drop_w: i32, index: usize)
    -> (i32, i32, i32, i32, (i32, i32, i32))
{
    let (vy, vm) = gui_dtp_view(c);
    let first = (vy, vm, 1);
    let back = gui_cal_weekday(first);
    let date = cal_add_days(first, index as i64 - back as i64);
    let cw = (drop_w - 20) / 7;
    let ch = (GUI_DTP_DROP_H - 82) / 6;
    (10 + (index % 7) as i32 * cw, 72 + (index / 7) as i32 * ch, cw, ch, date)
}
fn dtp_open(g: &mut Gui, slot: usize, open: bool) {
    let c = g.controls[slot];
    if c.open == open || gui_dtp_updown(&c) || dtp_is_time(&c) { return; }
    let control = &mut g.controls[slot];
    control.open = open;
    if open { control.top = (control.parts[0] * 100 + control.parts[1]).max(0) as usize; }
    g.generation += 1;
    enqueue_notify(g, slot, if open { -754 } else { -753 },
                   [0; 7], 0);
    serial::write(b"win32 gui: DTP id="); serial::num(c.id as u64);
    serial::write(if open { b" dropdown open\n".as_slice() }
                  else { b" dropdown closed\n" });
}
/// Enter on a free-text box: the string goes to the program in
/// DTN_USERSTRING and only its answer can move the value.  The
/// text stays up until the answer is harvested, so what the user
/// typed never silently becomes a different day.
fn dtp_commit_free(g: &mut Gui, slot: usize) {
    let c = g.controls[slot];
    if !gui_dtp_editing(&c) || g.dtp_parse_handle != 0 { return; }
    let v = gui_dtp_value(&c);
    g.dtp_parse_handle = control_handle(slot, c.generation);
    g.dtp_parse_delivered = false;
    enqueue_notify(g, slot, -758,
                   [v[0], v[1], v[2], v[3], v[4], v[5], c.parts[6]], 0);
    serial::write(b"win32 gui: DTP id=");
    serial::num(c.id as u64);
    serial::write(b" userstring asked len=");
    serial::num(gui_dtp_free_len(&c) as u64);
    serial::write(b"\n");
}
/// The program's DTN_USERSTRING answer, read at its next
/// GetMessage before the page is reused: GDT_VALID with a real
/// in-range SYSTEMTIME chooses it (and the parent then hears
/// DTN_DATETIMECHANGE, as after any user change), GDT_NONE on a
/// shownone box clears it, and anything else -- GDT_ERROR, an
/// impossible day, outside the program's own range, or no answer
/// at all -- keeps the old value and marks the box refused.
fn dtp_parse_harvest(process: usize, g: &mut Gui) {
    if g.dtp_parse_handle == 0 || !g.dtp_parse_delivered { return; }
    let handle = g.dtp_parse_handle;
    g.dtp_parse_handle = 0;
    g.dtp_parse_delivered = false;
    let Some(slot) = find_control(g, handle) else { return };
    if g.controls[slot].kind != GUI_DTP { return; }
    let at = pe::COMMAND_LINE + 0x800;
    let mut hdr = [0u8; 56];
    let mut answered = false;
    if copy_from_user(process, at, &mut hdr) {
        let flags = i32::from_le_bytes([hdr[48], hdr[49], hdr[50], hdr[51]]);
        let word16 = |i: usize| u16::from_le_bytes([hdr[i], hdr[i + 1]]) as i32;
        let v = [word16(32), word16(34), word16(38), word16(40),
                 word16(42), word16(44)];
        let c = g.controls[slot];
        if flags == 0 && dtp_valid(v) && word16(46) <= 999
            && dtp_in_range(&c, v)
        {
            dtp_free_clear(&mut g.controls[slot]);
            g.controls[slot].line = 0;
            answered = true;
            serial::write(b"win32 gui: DTP userstring accepted\n");
            dtp_choose(g, slot, v);
        } else if flags == 1 && gui_dtp_shownone(&c) {
            dtp_free_clear(&mut g.controls[slot]);
            g.controls[slot].line = 0;
            g.controls[slot].parts[6] = 1;
            g.generation += 1;
            answered = true;
            serial::write(b"win32 gui: DTP userstring none\n");
            dtp_notify(g, slot);
        }
    }
    if !answered {
        dtp_free_clear(&mut g.controls[slot]);
        g.controls[slot].line = 1;
        g.generation += 1;
        serial::write(b"win32 gui: DTP userstring refused, value kept\n");
    }
}
fn dtp_now() -> [i32; 6] {
    match crate::rtc::now() {
        Some(t) => {
            let v = [t.year as i32, t.month as i32, t.day as i32,
                     t.hour as i32, t.minute as i32, t.second as i32];
            if dtp_valid(v) { v } else { [2026, 1, 1, 0, 0, 0] }
        }
        None => [2026, 1, 1, 0, 0, 0],
    }
}

// ---- image lists -------------------------------------------------------------
// HIMAGELIST, the pictures ordinary toolbars put on their buttons:
// up to four lists of sixteen images, each 8..32 pixels square-ish,
// copied whole out of the program's own GDI bitmaps (a strip adds
// every image in it), with a mask bitmap or a transparent colour
// making real transparent pixels.  Kernel BSS, never mapped into
// ring 3; a toolbar names its normal, hot and disabled lists in
// parts[5..8] as (generation << 3 | slot + 1), the normal list's
// top bit marking a list the toolbar itself owns (CreateToolbarEx's
// bitmap strip, TB_SETBITMAPSIZE's empty list).  No icons (.ico),
// overlay images, drag images, ILD_ROP or DPI scaling is claimed;
// those are refused, never drawn as a pretend picture.
pub const GUI_IMAGE_MAX: usize = 16;
const MAX_IMAGE_LISTS: usize = 4;
const IMAGE_INTERNAL: i32 = 1 << 30;
#[derive(Clone, Copy)]
struct ImageList {
    used: bool,
    generation: u32,
    cx: i32,
    cy: i32,
    count: usize,
    flags: u32,
}
const NO_IMAGE_LIST: ImageList = ImageList {
    used: false, generation: 0, cx: 0, cy: 0, count: 0, flags: 0,
};
static mut IMAGE_LISTS: [[ImageList; MAX_IMAGE_LISTS]; PE_SLOTS] =
    [[NO_IMAGE_LIST; MAX_IMAGE_LISTS]; PE_SLOTS];
static mut IMAGE_PIXELS: [[[u32; GUI_IMAGE_MAX * 32 * 32]; MAX_IMAGE_LISTS]; PE_SLOTS] =
    [[[0; GUI_IMAGE_MAX * 32 * 32]; MAX_IMAGE_LISTS]; PE_SLOTS];
static mut IMAGE_NEXT_GENERATION: [u32; PE_SLOTS] = [1; PE_SLOTS];

fn image_lists_clear() {
    unsafe {
        (*ptr::addr_of_mut!(IMAGE_LISTS))[active_slot()] =
            [NO_IMAGE_LIST; MAX_IMAGE_LISTS];
    }
}
fn image_list_handle(slot: usize, generation: u32) -> u64 {
    0x0400_0000 + ((generation as u64 & 0xffff) << 8) + (slot as u64 + 1) * 4
}
fn find_image_list(handle: u64) -> Option<usize> {
    let lists = unsafe { &(*ptr::addr_of!(IMAGE_LISTS))[active_slot()] };
    lists.iter().enumerate()
        .position(|(i, l)| l.used && image_list_handle(i, l.generation) == handle)
}
fn image_list_code(slot: usize) -> i32 {
    let list = unsafe { (*ptr::addr_of!(IMAGE_LISTS))[active_slot()][slot] };
    ((list.generation as i32) << 3) | (slot as i32 + 1)
}
fn image_list_from_code(code: i32) -> Option<usize> {
    let code = code & !IMAGE_INTERNAL;
    if code <= 0 { return None; }
    let slot = ((code & 7) - 1) as usize;
    if slot >= MAX_IMAGE_LISTS { return None; }
    let list = unsafe { (*ptr::addr_of!(IMAGE_LISTS))[active_slot()][slot] };
    (list.used && list.generation == (code >> 3) as u32).then_some(slot)
}
fn image_list_of_code(code: i32) -> Option<ImageList> {
    image_list_from_code(code)
        .map(|slot| unsafe { (*ptr::addr_of!(IMAGE_LISTS))[active_slot()][slot] })
}
/// Free a toolbar-owned list (its strip or empty bitmap-size list)
/// when the toolbar goes or another list takes its place.  A list
/// the program made is the program's to destroy.
fn toolbar_release_internal(c: &GuiControl) {
    if c.kind == GUI_TOOLBAR && c.parts[5] & IMAGE_INTERNAL != 0 {
        if let Some(slot) = image_list_from_code(c.parts[5]) {
            unsafe {
                (*ptr::addr_of_mut!(IMAGE_LISTS))[active_slot()][slot] = NO_IMAGE_LIST;
            }
        }
    }
}
fn gui_release_internal_lists(gui: &Gui) {
    for c in &gui.controls {
        if c.used { toolbar_release_internal(c); }
    }
}
/// Copy a whole bitmap strip (or one image, when replacing) into a
/// list, proved before a pixel moves: the bitmap's height is the
/// image height, its width a whole number of images, the mask (if
/// any) the same size, and the room is really there.  A mask pixel
/// nearer white than black is transparent, as is a pixel of the
/// transparent colour; everything else is opaque, because Flow's
/// GDI bitmaps carry no alpha of their own.
fn image_list_copy(state: &State, slot: usize, bitmap: u64,
                   mask: u64, transparent: Option<u32>,
                   replace: Option<usize>) -> Option<i32> {
    let list = unsafe { (*ptr::addr_of!(IMAGE_LISTS))[active_slot()][slot] };
    if !list.used { return None; }
    let source = find_bitmap(&state.gui, bitmap)?;
    let (w, h) = (state.gui.bitmaps[source].w, state.gui.bitmaps[source].h);
    if h != list.cy || w <= 0 || w % list.cx != 0 { return None; }
    let images = (w / list.cx) as usize;
    let first = match replace {
        Some(index) => {
            if images != 1 || index >= list.count { return None; }
            index
        }
        None => {
            if list.count + images > GUI_IMAGE_MAX { return None; }
            list.count
        }
    };
    if mask != 0 && list.flags & 1 == 0 { return None; } // no ILC_MASK
    let mask_slot = if mask == 0 { None } else {
        let m = find_bitmap(&state.gui, mask)?;
        if state.gui.bitmaps[m].w != w || state.gui.bitmaps[m].h != h {
            return None;
        }
        Some(m)
    };
    let front = state.gui.bitmap_front;
    let pixels = surface_pixels(2 + source as i32, front);
    // Every bound is proved above, so the copy itself cannot fail
    // halfway; it writes kernel pixels, never the source surface.
    unsafe {
        let out = &mut (*ptr::addr_of_mut!(IMAGE_PIXELS))[active_slot()][slot];
        for image in 0..images {
            for y in 0..32usize {
                for x in 0..32usize {
                    let dst = ((first + image) * 32 + y) * 32 + x;
                    if y >= list.cy as usize || x >= list.cx as usize {
                        out[dst] = 0;
                        continue;
                    }
                    let at = y * GUI_BITMAP_STRIDE
                        + image * list.cx as usize + x;
                    let pixel = pixels[at];
                    let alpha = if let Some(m) = mask_slot {
                        let mp = surface_pixels(2 + m as i32, front)[at];
                        let sum = ((mp >> 16) & 0xff) + ((mp >> 8) & 0xff)
                            + (mp & 0xff);
                        if sum > 382 { 0 } else { 0xff }
                    } else if transparent
                        .is_some_and(|t| pixel & 0xff_ffff == t & 0xff_ffff)
                    {
                        0
                    } else {
                        0xff
                    };
                    out[dst] = (alpha << 24) | (pixel & 0xff_ffff);
                }
            }
        }
        if replace.is_none() {
            (*ptr::addr_of_mut!(IMAGE_LISTS))[active_slot()][slot].count += images;
        }
    }
    Some(first as i32)
}
fn image_list_create(cx: i32, cy: i32, flags: u32, initial: i32)
    -> Option<i32>
{
    if !(8..=32).contains(&cx) || !(8..=32).contains(&cy)
        || !(0..=GUI_IMAGE_MAX as i32).contains(&initial)
        || flags & !0x00ff != 0
    {
        return None;
    }
    unsafe {
        let lists = &mut (*ptr::addr_of_mut!(IMAGE_LISTS))[active_slot()];
        let slot = lists.iter().position(|l| !l.used)?;
        let generation = (*ptr::addr_of!(IMAGE_NEXT_GENERATION))[active_slot()];
        (*ptr::addr_of_mut!(IMAGE_NEXT_GENERATION))[active_slot()] =
            generation.wrapping_add(1).max(1);
        lists[slot] = ImageList {
            used: true, generation, cx, cy, count: 0, flags,
        };
        Some(image_list_code(slot))
    }
}
/// The comctl32 image-list calls an ordinary program makes.
/// Flags: ILC_MASK and a colour depth (ILC_COLOR..ILC_COLOR32,
/// ILC_COLORDDB) are honoured by storing 32-bit pixels with real
/// transparency; ILC_PALETTE and anything unknown is refused.
fn image_list_call(process: usize, state: &mut State, operation: u64,
                   a: &[u64; 16]) -> u64 {
    let arg = |i: usize| a[i] as u32 as i32;
    match operation {
        317 => { // ImageList_Create(cx, cy, flags, cInitial, cGrow)
            let flags = a[2] as u32;
            if flags & !0x00ff != 0 || flags & 0x0800 != 0
                || !(0..=GUI_IMAGE_MAX as i32).contains(&arg(4))
            {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            match image_list_create(arg(0), arg(1), flags, arg(3)) {
                Some(code) => {
                    let slot = image_list_from_code(code).unwrap();
                    let list = unsafe { (*ptr::addr_of!(IMAGE_LISTS))[active_slot()][slot] };
                    state.last_error = 0;
                    serial::write(b"win32 imagelist: created ");
                    serial::num(list.cx as u64); serial::write(b"x");
                    serial::num(list.cy as u64); serial::write(b"\n");
                    image_list_handle(slot, list.generation)
                }
                None => fail(state, ERROR_NOT_ENOUGH_MEMORY, 0),
            }
        }
        318 | 319 => { // ImageList_Add / AddMasked(himl, hbm, mask|colour)
            let Some(slot) = find_image_list(a[0]) else {
                return fail(state, ERROR_INVALID_HANDLE, u64::MAX);
            };
            let (mask, transparent) = if operation == 318 {
                (a[2], None)
            } else {
                // COLORREF is 0x00BBGGRR; pixels are 0xRRGGBB.
                let c = a[2] as u32;
                (0, Some(((c & 0xff) << 16) | (c & 0xff00)
                         | ((c >> 16) & 0xff)))
            };
            match image_list_copy(state, slot, a[1], mask, transparent, None) {
                Some(first) => {
                    state.gui.generation += 1;
                    state.last_error = 0;
                    serial::write(b"win32 imagelist: added first=");
                    serial::num(first as u64); serial::write(b"\n");
                    first as u64
                }
                None => fail(state, ERROR_INVALID_PARAMETER, u64::MAX),
            }
        }
        320 => { // ImageList_GetImageCount
            match find_image_list(a[0]) {
                Some(slot) => {
                    state.last_error = 0;
                    unsafe { (*ptr::addr_of!(IMAGE_LISTS))[active_slot()][slot].count as u64 }
                }
                None => fail(state, ERROR_INVALID_HANDLE, 0),
            }
        }
        321 => { // ImageList_Destroy: not under a toolbar using it
            let Some(slot) = find_image_list(a[0]) else {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            };
            let code = image_list_code(slot);
            let attached = state.gui.controls.iter().any(|c| {
                c.used && ((c.kind == GUI_TOOLBAR
                    && [5, 6, 7].iter()
                        .any(|&i| c.parts[i] & !IMAGE_INTERNAL == code))
                    || (c.kind == GUI_LISTVIEW && c.parts[7] == code))
            });
            if attached {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            unsafe {
                (*ptr::addr_of_mut!(IMAGE_LISTS))[active_slot()][slot] = NO_IMAGE_LIST;
            }
            state.last_error = 0; 1
        }
        322 => { // ImageList_Remove(himl, i or -1 for all)
            let Some(slot) = find_image_list(a[0]) else {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            };
            let count = unsafe { (*ptr::addr_of!(IMAGE_LISTS))[active_slot()][slot].count };
            if arg(1) == -1 {
                unsafe {
                    (*ptr::addr_of_mut!(IMAGE_LISTS))[active_slot()][slot].count = 0;
                }
            } else if arg(1) >= 0 && (arg(1) as usize) < count {
                let index = arg(1) as usize;
                unsafe {
                    let pixels = &mut (*ptr::addr_of_mut!(IMAGE_PIXELS))[active_slot()][slot];
                    pixels.copy_within((index + 1) * 1024..count * 1024,
                                       index * 1024);
                    (*ptr::addr_of_mut!(IMAGE_LISTS))[active_slot()][slot].count -= 1;
                }
            } else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            // Rows naming a picture from this list keep naming
            // the same picture: later indices step down, the
            // removed one becomes no picture, never a wrong one.
            let code = image_list_code(slot);
            for c in state.gui.controls.iter_mut() {
                if c.used && c.kind == GUI_LISTVIEW && c.parts[7] == code {
                    for row in 0..gui_table_rows_count(c) {
                        let image = gui_table_row_image(c, row);
                        if arg(1) == -1 || image == arg(1) {
                            table_set_row_image(c, row, -1);
                        } else if image > arg(1) {
                            table_set_row_image(c, row, image - 1);
                        }
                    }
                }
            }
            state.gui.generation += 1;
            state.last_error = 0; 1
        }
        323 => { // ImageList_Replace(himl, i, hbm, mask)
            let Some(slot) = find_image_list(a[0]) else {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            };
            if arg(1) < 0 {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            match image_list_copy(state, slot, a[2], a[3], None,
                                  Some(arg(1) as usize)) {
                Some(_) => {
                    state.gui.generation += 1;
                    state.last_error = 0; 1
                }
                None => fail(state, ERROR_INVALID_PARAMETER, 0),
            }
        }
        324 => { // ImageList_GetIconSize(himl, &cx, &cy)
            let Some(slot) = find_image_list(a[0]) else {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            };
            let list = unsafe { (*ptr::addr_of!(IMAGE_LISTS))[active_slot()][slot] };
            if (a[1] != 0 && !put_dword(process, a[1], list.cx as u32))
                || (a[2] != 0 && !put_dword(process, a[2], list.cy as u32))
            {
                return fail(state, ERROR_NOACCESS, 0);
            }
            state.last_error = 0; 1
        }
        325 => { // ImageList_Draw(himl, i, hdc, x, y, style)
            let Some(slot) = find_image_list(a[0]) else {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            };
            let list = unsafe { (*ptr::addr_of!(IMAGE_LISTS))[active_slot()][slot] };
            let style = a[5] as u32;
            // ILD_NORMAL/TRANSPARENT, BLEND25/50 with the highlight,
            // PRESERVEALPHA and IMAGE; mask-only, ROP and scaling
            // are refused rather than approximated.
            if style & !0x1027 != 0 || arg(1) < 0
                || arg(1) as usize >= list.count
                || !gdi_coord(arg(3)) || !gdi_coord(arg(4))
            {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            let Some(dest) = dc_info(&state.gui, a[2]) else {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            };
            let pixels = surface_pixels(dest.0, state.gui.bitmap_front);
            let blend = if style & 2 != 0 { 64 }
                else if style & 4 != 0 { 128 } else { 0 };
            unsafe {
                let all = &(*ptr::addr_of!(IMAGE_PIXELS))[active_slot()][slot];
                let at = arg(1) as usize * 1024;
                for y in 0..list.cy {
                    for x in 0..list.cx {
                        let (dx, dy) = (arg(3) + x, arg(4) + y);
                        if !(0..dest.1).contains(&dx)
                            || !(0..dest.2).contains(&dy)
                        {
                            continue;
                        }
                        let source = all[at + y as usize * 32 + x as usize];
                        let alpha = source >> 24;
                        if alpha == 0 { continue; }
                        let mut rgb = source & 0xff_ffff;
                        if blend > 0 {
                            let mix = |v: u32, t: u32| {
                                (v * (255 - blend) + t * blend) / 255
                            };
                            rgb = mix((rgb >> 16) & 0xff, 0x2f) << 16
                                | mix((rgb >> 8) & 0xff, 0x7f) << 8
                                | mix(rgb & 0xff, 0xe0);
                        }
                        let cell = &mut pixels[dy as usize
                            * GUI_BITMAP_STRIDE + dx as usize];
                        if alpha == 0xff {
                            *cell = 0xff00_0000 | rgb;
                        } else {
                            let under = *cell & 0xff_ffff;
                            let mix = |v: u32, u: u32| {
                                (v * alpha + u * (255 - alpha)) / 255
                            };
                            *cell = 0xff00_0000
                                | mix((rgb >> 16) & 0xff,
                                      (under >> 16) & 0xff) << 16
                                | mix((rgb >> 8) & 0xff,
                                      (under >> 8) & 0xff) << 8
                                | mix(rgb & 0xff, under & 0xff);
                        }
                    }
                }
            }
            if dest.0 == 1 { state.gui.generation += 1; }
            state.last_error = 0; 1
        }
        _ => fail(state, ERROR_INVALID_PARAMETER, 0),
    }
}
/// The picture one toolbar button really shows: the disabled list
/// for a disabled button, the hot list under the pointer or while
/// pressed, the normal list otherwise, falling back to the normal
/// list when the chosen one has no such image.  Size and pixels are
/// read in place, never copied whole: the compositor's stack is
/// not a place for a 4 KiB picture per button per frame.
fn toolbar_icon_list(c: &GuiControl, index: usize)
    -> Option<(usize, ImageList, usize, bool)>
{
    let (_, state, style, bitmap, _, _) = gui_toolbar_button(c, index);
    if style == 1 || bitmap < 0 || bitmap >= GUI_IMAGE_MAX as i32 {
        return None;
    }
    let hot = c.parts[3] == index as i32 + 1 || state & 2 != 0;
    let chosen = if state & 4 == 0 && c.parts[7] != 0 {
        c.parts[7]
    } else if hot && c.parts[6] != 0 {
        c.parts[6]
    } else {
        c.parts[5]
    };
    for code in [chosen, c.parts[5]] {
        let Some(slot) = image_list_from_code(code) else { continue };
        let list = unsafe { (*ptr::addr_of!(IMAGE_LISTS))[active_slot()][slot] };
        if bitmap as usize >= list.count { continue; }
        return Some((slot, list, bitmap as usize,
                     code == c.parts[7] && state & 4 == 0));
    }
    None
}
pub fn gui_toolbar_icon_size(slot: usize, c: &GuiControl, index: usize)
    -> Option<(i32, i32, bool)>
{ set_active(slot);
    toolbar_icon_list(c, index).map(|(_, list, _, off)| (list.cx, list.cy, off))
}
/// One icon pixel, 0xAARRGGBB, transparent where the mask said so.
pub fn gui_toolbar_icon_pixel(slot: usize, c: &GuiControl, index: usize,
                              x: i32, y: i32) -> u32
{ set_active(slot);
    let Some((slot, list, bitmap, _)) = toolbar_icon_list(c, index)
    else { return 0 };
    if !(0..list.cx).contains(&x) || !(0..list.cy).contains(&y) {
        return 0;
    }
    unsafe {
        (*ptr::addr_of!(IMAGE_PIXELS))[active_slot()][slot]
            [(bitmap * 32 + y as usize) * 32 + x as usize]
    }
}

// ---- toolbar -----------------------------------------------------------------
// ToolbarWindow32: up to sixteen push, check, check-group,
// drop-down and separator buttons with real labels and/or real
// pictures from an
// image list (above), command ids, dwData, enabled/hidden/pressed/
// checked/indeterminate/marked/wrap state, mouse press-and-release,
// hover, keyboard movement and activation, wrapping, button size
// and width bounds, indent and padding, and WM_COMMAND to the
// parent.  TBSTYLE_TOOLTIPS is real (below): after a half-second
// hover the parent is asked for the text with TBN_GETINFOTIPA/W
// and the answer (or the button's label) floats under the button
// for five seconds.  Drop-down buttons are real too: with
// TBSTYLE_EX_DRAWDDARROWS the button is split -- its body sends
// WM_COMMAND, its arrow strip asks the parent with
// WM_NOTIFY/TBN_DROPDOWN and a real NMTOOLBAR, and the program
// shows its own menu (TrackPopupMenu) under rcButton, as on
// Windows; a whole-drop-down button, or one on a bar without the
// arrows style, asks with its whole body instead.  The answer's
// TBDDRET return code is not honoured (the notification travels
// the message queue, as every Flow notification does), and there
// is no customization, drag rearrangement, vertical bar, rebar
// band or string-table
// label in Flow yet; styles, button styles and messages asking
// for those are refused whole, never drawn as a pretend toolbar.
// The arrows extended style rides in `open`, which no other
// toolbar state uses.
// Labels are newline-joined in the control's text, dwData is
// item_data, and tree_meta packs each button's id, state, style,
// image index (-2 none, 0..15 into the image list), text marker
// and per-button width.  part_count is the button count, sel the
// keyboard button, lo/hi the fixed button width/height, line/page
// the width bounds, top the text-row bound, spin_flags the window
// style, buddy the declared TBBUTTON size, and parts the indent,
// padding, hot button, mouse-pressed button (negative while the
// press is on a drop-down arrow) and the three image lists
// (normal, hot, disabled).
pub fn gui_toolbar_count(c: &GuiControl) -> usize {
    (c.part_count as usize).min(GUI_TOOLBAR_MAX)
}
fn toolbar_pack(id: i32, state: u8, style: u8, bitmap: i32,
                has_text: bool, cx: i32) -> u64 {
    (id as u32 as u64)
        | (state as u64) << 32
        | (style as u64) << 40
        | (((bitmap + 2).clamp(0, 17) as u64) << 48)
        | ((has_text as u64) << 53)
        | ((cx.clamp(0, 1023) as u64) << 54)
}
pub fn gui_toolbar_button(c: &GuiControl, index: usize)
    -> (i32, u8, u8, i32, bool, i32)
{
    if index >= gui_toolbar_count(c) { return (0, 0, 0, -2, false, 0); }
    let v = c.tree_meta[index];
    (v as u32 as i32, (v >> 32) as u8, (v >> 40) as u8,
     ((v >> 48) & 31) as i32 - 2, (v >> 53) & 1 != 0,
     ((v >> 54) & 0x3ff) as i32)
}
fn toolbar_store(c: &mut GuiControl, index: usize, id: i32, state: u8,
                 style: u8, bitmap: i32, has_text: bool, cx: i32) {
    c.tree_meta[index] = toolbar_pack(id, state, style, bitmap, has_text, cx);
}
pub fn gui_toolbar_label(c: &GuiControl, index: usize) -> &[u8] {
    if index >= gui_toolbar_count(c) { &[] } else { gui_item(c, index) }
}
fn toolbar_style_ok(style: u8) -> bool {
    // BTNS_BUTTON, SEP, CHECK and CHECKGROUP, optionally AUTOSIZE,
    // NOPREFIX, DROPDOWN and WHOLEDROPDOWN.  A drop-down is a push
    // or check button with an arrow, never a separator or a check
    // group; BTNS_SHOWTEXT still needs machinery Flow lacks.
    style & !0x00bf == 0 && matches!(style & 0x0007, 0 | 1 | 2 | 6)
        && !(style & 1 != 0 && style != 1)
        && (style & 0x88 == 0 || matches!(style & 0x0007, 0 | 2))
}
/// BTNS_DROPDOWN or BTNS_WHOLEDROPDOWN: the button asks its
/// parent for a menu instead of (or beside) commanding.
fn toolbar_is_dropdown(style: u8) -> bool { style & 0x88 != 0 }
/// The arrow strip's width on a split drop-down button, the one
/// geometry the compositor, the press and the release all use.
/// No strip is drawn without TBSTYLE_EX_DRAWDDARROWS, and a
/// whole-drop-down button's arrow is decoration on a body that
/// asks as a whole, so it still gets its strip drawn.
pub fn gui_toolbar_arrow(c: &GuiControl, index: usize) -> i32 {
    if c.open && toolbar_is_dropdown(gui_toolbar_button(c, index).2) {
        18
    } else { 0 }
}
/// Is this toolbar-local x on the part of the button that asks
/// for the menu, rather than the part that commands?
fn toolbar_part_drop(c: &GuiControl, index: usize, lx: i32) -> bool {
    let style = gui_toolbar_button(c, index).2;
    if !toolbar_is_dropdown(style) { return false; }
    if style & 0x80 != 0 || !c.open { return true; }
    let r = gui_toolbar_rect(c, index);
    lx >= r.0 + r.2 - 18
}
fn toolbar_state_ok(style: u8, state: u8) -> bool {
    // Ellipses is something the control reports, not a state a
    // program sets; checked belongs to check buttons only.
    state & 0x40 == 0
        && (state & 1 == 0 || style & 2 != 0)
        && (style != 1 || state & !0x2c == 0)
        && (state & 0x20 == 0 || state & 4 != 0)
}
fn toolbar_by_id(c: &GuiControl, id: i32) -> Option<usize> {
    (0..gui_toolbar_count(c)).find(|&i| {
        let (button_id, _, style, _, _, _) = gui_toolbar_button(c, i);
        style != 1 && button_id == id
    })
}
fn toolbar_operable(c: &GuiControl, index: usize) -> bool {
    if index >= gui_toolbar_count(c) || !c.enabled { return false; }
    let (_, state, style, _, _, _) = gui_toolbar_button(c, index);
    style != 1 && state & 4 != 0 && state & 0x18 == 0
}
fn toolbar_width(c: &GuiControl, index: usize) -> i32 {
    let (_, _, style, bitmap, has_text, cx) = gui_toolbar_button(c, index);
    if style == 1 { return 14; }
    // A picture takes its real room: beside the label, or alone
    // when the button has no text (or text rows are switched off).
    let icon = if bitmap >= 0 {
        image_list_of_code(c.parts[5]).map_or(24, |l| l.cx)
    } else { 0 };
    let label = gui_toolbar_label(c, index);
    let show_text = has_text && !label.is_empty()
        && (c.top > 0 || bitmap < 0);
    let mut w = if cx > 0 { cx }
        else if c.lo > 0 && style & 0x10 == 0 { c.lo }
        else if show_text && icon > 0 {
            (gui_ui_width(label) + icon + 40).clamp(72, 220)
        } else if show_text {
            (gui_ui_width(label) + 28).clamp(64, 180)
        } else if icon > 0 {
            (icon + 24).clamp(44, 80)
        } else {
            (gui_ui_width(label) + 28).clamp(64, 180)
        };
    // A split drop-down button is wider by its arrow strip,
    // unless the program fixed this button's own width.
    if cx == 0 && c.open && toolbar_is_dropdown(style) { w += 18; }
    if c.line > 0 { w = w.max(c.line); }
    if c.page > 0 { w = w.min(c.page.max(c.line)); }
    w.clamp(24, 400)
}
/// One button's rectangle inside the toolbar, the same geometry for
/// the compositor, the click, TB_GETITEMRECT and TB_HITTEST.  A
/// hidden button has no rectangle and takes no room.
pub fn gui_toolbar_rect(c: &GuiControl, index: usize)
    -> (i32, i32, i32, i32)
{
    if index >= gui_toolbar_count(c) { return (0, 0, 0, 0); }
    let start = 6 + c.parts[0].clamp(0, 200);
    let gap = c.parts[1].clamp(0, 32);
    let height = c.hi.clamp(24, 80);
    let (mut x, mut row, mut wrap_next) = (start, 0, false);
    for i in 0..=index {
        let (_, state, _, _, _, _) = gui_toolbar_button(c, i);
        if state & 8 != 0 {
            if i == index { return (0, 0, 0, 0); }
            continue;
        }
        let w = toolbar_width(c, i);
        if x > start && (wrap_next
            || (c.spin_flags & 0x0200 != 0 && x + w > c.w - 6))
        {
            x = start;
            row += 1;
        }
        if i == index {
            return (x, 6 + row * (height + c.parts[2].clamp(0, 32) + 2),
                    w, height);
        }
        x += w + gap;
        wrap_next = state & 0x20 != 0;
    }
    (0, 0, 0, 0)
}
fn toolbar_rows(c: &GuiControl) -> i32 {
    let height = c.hi.clamp(24, 80);
    let step = height + c.parts[2].clamp(0, 32) + 2;
    (0..gui_toolbar_count(c))
        .map(|i| gui_toolbar_rect(c, i))
        .filter(|r| r.2 > 0)
        .map(|r| (r.1 - 6) / step + 1)
        .max().unwrap_or(0)
}
fn toolbar_rebuild(c: &mut GuiControl, count: usize,
                   labels: &[[u8; 128]; GUI_TOOLBAR_MAX],
                   lens: &[usize; GUI_TOOLBAR_MAX]) -> bool {
    let total: usize = lens[..count].iter().sum::<usize>()
        + count.saturating_sub(1);
    if count > GUI_TOOLBAR_MAX || total > 2047 { return false; }
    let mut text = [0u8; 2048];
    let mut at = 0;
    for i in 0..count {
        if i > 0 { text[at] = b'\n'; at += 1; }
        text[at..at + lens[i]].copy_from_slice(&labels[i][..lens[i]]);
        at += lens[i];
    }
    c.text = text;
    c.text_len = at;
    c.part_count = count as u8;
    true
}
fn toolbar_snapshot(c: &GuiControl)
    -> ([[u8; 128]; GUI_TOOLBAR_MAX], [usize; GUI_TOOLBAR_MAX])
{
    let mut labels = [[0u8; 128]; GUI_TOOLBAR_MAX];
    let mut lens = [0usize; GUI_TOOLBAR_MAX];
    for i in 0..gui_toolbar_count(c) {
        let label = gui_toolbar_label(c, i);
        lens[i] = label.len().min(127);
        labels[i][..lens[i]].copy_from_slice(&label[..lens[i]]);
    }
    (labels, lens)
}
fn toolbar_insert(c: &mut GuiControl, index: usize, label: &[u8],
                  meta: u64, data: u64) -> bool {
    let count = gui_toolbar_count(c);
    if count >= GUI_TOOLBAR_MAX || index > count || label.len() > 127 {
        return false;
    }
    let (mut labels, mut lens) = toolbar_snapshot(c);
    labels.copy_within(index..count, index + 1);
    lens.copy_within(index..count, index + 1);
    labels[index] = [0; 128];
    labels[index][..label.len()].copy_from_slice(label);
    lens[index] = label.len();
    let mut metas = c.tree_meta;
    let mut datas = c.item_data;
    metas.copy_within(index..count, index + 1);
    datas.copy_within(index..count, index + 1);
    metas[index] = meta;
    datas[index] = data;
    if !toolbar_rebuild(c, count + 1, &labels, &lens) { return false; }
    c.tree_meta = metas;
    c.item_data = datas;
    if c.sel >= index as i32 { c.sel += 1; }
    if c.parts[3] > index as i32 { c.parts[3] += 1; }
    if c.parts[4] > index as i32 { c.parts[4] += 1; }
    else if c.parts[4] < -(index as i32) { c.parts[4] -= 1; }
    true
}
fn toolbar_delete(c: &mut GuiControl, index: usize) -> bool {
    let count = gui_toolbar_count(c);
    if index >= count { return false; }
    let (mut labels, mut lens) = toolbar_snapshot(c);
    labels.copy_within(index + 1..count, index);
    lens.copy_within(index + 1..count, index);
    let mut metas = c.tree_meta;
    let mut datas = c.item_data;
    metas.copy_within(index + 1..count, index);
    datas.copy_within(index + 1..count, index);
    if !toolbar_rebuild(c, count - 1, &labels, &lens) { return false; }
    c.tree_meta = metas;
    c.item_data = datas;
    if c.sel == index as i32 { c.sel = -1; }
    else if c.sel > index as i32 { c.sel -= 1; }
    if c.parts[3] == index as i32 + 1 { c.parts[3] = 0; }
    else if c.parts[3] > index as i32 + 1 { c.parts[3] -= 1; }
    if c.parts[4].abs() == index as i32 + 1 { c.parts[4] = 0; }
    else if c.parts[4] > index as i32 + 1 { c.parts[4] -= 1; }
    else if c.parts[4] < -(index as i32 + 1) { c.parts[4] += 1; }
    true
}
fn toolbar_replace_label(c: &mut GuiControl, index: usize,
                         label: &[u8]) -> bool {
    if index >= gui_toolbar_count(c) || label.len() > 127 { return false; }
    let (mut labels, mut lens) = toolbar_snapshot(c);
    labels[index] = [0; 128];
    labels[index][..label.len()].copy_from_slice(label);
    lens[index] = label.len();
    toolbar_rebuild(c, gui_toolbar_count(c), &labels, &lens)
}
fn toolbar_set_state(c: &mut GuiControl, index: usize, state: u8) -> bool {
    let (id, _, style, bitmap, has_text, cx) = gui_toolbar_button(c, index);
    if index >= gui_toolbar_count(c) || !toolbar_state_ok(style, state) {
        return false;
    }
    toolbar_store(c, index, id, state, style, bitmap, has_text, cx);
    true
}
/// Release a drop-down button held pressed for its menu.
fn drop_clear(g: &mut Gui) {
    if g.drop_handle == 0 { return; }
    let (handle, index) = (g.drop_handle, g.drop_index);
    g.drop_handle = 0;
    g.drop_index = -1;
    g.drop_delivered = false;
    if let Some(slot) = find_control(g, handle) {
        let c = g.controls[slot];
        if index >= 0 && (index as usize) < gui_toolbar_count(&c) {
            let (id, state, style, bitmap, has_text, cx) =
                gui_toolbar_button(&c, index as usize);
            if toolbar_is_dropdown(style) && state & 2 != 0 {
                toolbar_store(&mut g.controls[slot], index as usize,
                              id, state & !2, style, bitmap, has_text, cx);
                g.generation += 1;
            }
        }
    }
}
/// The arrow (or the whole button) was chosen: the parent is
/// asked with WM_NOTIFY/TBN_DROPDOWN and a real NMTOOLBAR --
/// iItem, the TBBUTTON itself and rcButton in toolbar
/// coordinates -- and shows its own menu, as on Windows.  The
/// button stays pressed while that menu is up.
fn toolbar_dropdown(g: &mut Gui, slot: usize, index: usize) {
    let c = g.controls[slot];
    if !toolbar_operable(&c, index) { return; }
    drop_clear(g);
    let (id, state, style, bitmap, has_text, cx) =
        gui_toolbar_button(&c, index);
    toolbar_store(&mut g.controls[slot], index, id, state | 2,
                  style, bitmap, has_text, cx);
    g.controls[slot].sel = index as i32;
    g.controls[slot].parts[3] = index as i32 + 1;
    g.drop_handle = control_handle(slot, c.generation);
    g.drop_index = index as i32;
    g.drop_delivered = false;
    g.generation += 1;
    let r = gui_toolbar_rect(&g.controls[slot], index);
    let packed = style as i32 | (state as i32) << 8
        | ((bitmap + 2) & 31) << 16;
    enqueue_notify(g, slot, -710,
                   [id, index as i32, r.0, r.1, r.0 + r.2, r.1 + r.3,
                    packed],
                   c.item_data[index]);
    serial::write(b"win32 gui: TOOLBAR id="); serial::num(c.id as u64);
    serial::write(b" dropdown command="); serial::num(id as u64);
    serial::write(b" index="); serial::num(index as u64);
    serial::write(b", TBN_DROPDOWN queued\n");
}
fn toolbar_activate(g: &mut Gui, slot: usize, index: usize) {
    let c = g.controls[slot];
    if !toolbar_operable(&c, index) { return; }
    // A whole-drop-down button, or a drop-down on a bar without
    // the arrows style, has no commanding body: choosing it
    // asks for the menu, by mouse or keyboard alike.
    let style0 = gui_toolbar_button(&c, index).2;
    if toolbar_is_dropdown(style0) && (style0 & 0x80 != 0 || !c.open) {
        toolbar_dropdown(g, slot, index);
        return;
    }
    let (id, state, style, bitmap, has_text, cx) =
        gui_toolbar_button(&c, index);
    if style & 6 == 6 {
        // A check group is the contiguous run of group buttons.
        let mut first = index;
        while first > 0
            && gui_toolbar_button(&c, first - 1).2 & 6 == 6 { first -= 1; }
        let mut last = index;
        while last + 1 < gui_toolbar_count(&c)
            && gui_toolbar_button(&c, last + 1).2 & 6 == 6 { last += 1; }
        for i in first..=last {
            let (oid, ostate, ostyle, obitmap, otext, ocx) =
                gui_toolbar_button(&g.controls[slot], i);
            toolbar_store(&mut g.controls[slot], i, oid,
                          ostate & !1, ostyle, obitmap, otext, ocx);
        }
        toolbar_store(&mut g.controls[slot], index, id, state | 1,
                      style, bitmap, has_text, cx);
    } else if style & 2 != 0 {
        toolbar_store(&mut g.controls[slot], index, id, state ^ 1,
                      style, bitmap, has_text, cx);
    }
    g.controls[slot].sel = index as i32;
    g.controls[slot].parts[3] = index as i32 + 1;
    g.generation += 1;
    let handle = control_handle(slot, c.generation);
    enqueue_command(g, id, 0, handle);
    serial::write(b"win32 gui: TOOLBAR id="); serial::num(c.id as u64);
    serial::write(b" command="); serial::num(id as u64);
    serial::write(b" index="); serial::num(index as u64);
    serial::write(b" checked=");
    serial::num((gui_toolbar_button(&g.controls[slot], index).1 & 1) as u64);
    serial::write(b", WM_COMMAND queued\n");
}

/// Forget any tooltip, shown or still being asked for.
fn tip_clear(g: &mut Gui) {
    if g.tip_shown || g.tip_pending {
        g.generation += 1;
    }
    g.tip_handle = 0;
    g.tip_index = -1;
    g.tip_id = 0;
    g.tip_pending = false;
    g.tip_delivered = false;
    g.tip_asked = false;
    g.tip_shown = false;
    g.tip_len = 0;
}

/// A press ends the tooltip and keeps it ended for this hover:
/// it is asked again only when the pointer reaches another
/// button, as on Windows.
fn tip_suppress(g: &mut Gui) {
    tip_clear(g);
    for slot in 0..MAX_CONTROLS {
        let c = g.controls[slot];
        if c.used && c.kind == GUI_TOOLBAR && c.parts[3] > 0 {
            let index = (c.parts[3] - 1) as usize;
            g.tip_handle = control_handle(slot, c.generation);
            g.tip_index = index as i32;
            g.tip_id = gui_toolbar_button(&c, index).0;
            g.tip_asked = true;
            return;
        }
    }
}

/// Is the tooltip's button still the hot, operable button of a
/// visible TBSTYLE_TOOLTIPS toolbar, with nothing modal or open
/// over it and no button held?  Anything else ends the tooltip,
/// as moving off or clicking does on Windows.
fn tip_still_valid(g: &Gui) -> bool {
    if g.tip_handle == 0 || g.buttons_down != 0 || g.pressed != 0
        || g.modal.active || g.dialog.active || g.color.active
        || g.font.active || g.menu_open >= 0 || g.context_menu != 0
        || g.minimized || !g.visible
    {
        return false;
    }
    let Some(slot) = find_control(g, g.tip_handle) else {
        return false;
    };
    let c = &g.controls[slot];
    c.kind == GUI_TOOLBAR && c.visible && c.enabled
        && c.spin_flags & 0x0100 != 0
        && c.parts[3] == g.tip_index + 1
        && toolbar_operable(c, g.tip_index.max(0) as usize)
        && gui_toolbar_button(c, g.tip_index.max(0) as usize).0
            == g.tip_id
}

/// The dwell and the auto-hide, checked on the desktop loop's
/// own turn (gui_generation) so a still pointer still gets its
/// tooltip and a shown one still goes away.  Asking is a real
/// WM_NOTIFY/TBN_GETINFOTIP to the parent; the text is read
/// back when the program next takes a message (tip_harvest),
/// because only then is its address space the loaded one.
fn tip_tick(g: &mut Gui) {
    if !(g.exists && g.visible) {
        return;
    }
    let now = TICKS.load(Ordering::SeqCst);
    if g.tip_handle != 0 && !tip_still_valid(g) {
        tip_clear(g);
        return;
    }
    if g.tip_shown {
        // Five seconds, then gone until another hover.  The
        // shown tick rides in the toolbar's anchor, which no
        // toolbar message uses.
        if let Some(slot) = find_control(g, g.tip_handle) {
            if now.saturating_sub(g.controls[slot].anchor as u64) >= 500 {
                g.tip_shown = false;
                g.tip_len = 0;
                g.generation += 1;
                serial::write(b"win32 gui: TOOLBAR tooltip hidden\n");
            }
        }
        return;
    }
    if g.tip_asked || g.buttons_down != 0 || g.pressed != 0
        || g.modal.active || g.dialog.active || g.color.active
        || g.font.active || g.menu_open >= 0 || g.context_menu != 0
        || g.queue_len >= g.queue.len()
    {
        return;
    }
    for slot in 0..MAX_CONTROLS {
        let c = g.controls[slot];
        if !c.used || c.kind != GUI_TOOLBAR || !c.visible
            || !c.enabled || c.spin_flags & 0x0100 == 0
            || c.parts[3] <= 0
        {
            continue;
        }
        let index = (c.parts[3] - 1) as usize;
        if !toolbar_operable(&c, index)
            || now.saturating_sub(c.caret as u64) < 50
        {
            continue;
        }
        let (id, _, _, _, _, _) = gui_toolbar_button(&c, index);
        g.tip_handle = control_handle(slot, c.generation);
        g.tip_index = index as i32;
        g.tip_id = id;
        g.tip_pending = true;
        g.tip_delivered = false;
        g.tip_asked = true;
        g.tip_wide = c.unicode;
        g.tip_len = 0;
        let code = if c.unicode { -721 } else { -720 };
        enqueue_notify(g, slot, code,
                       [id, index as i32, 0, 0, 0, 0, 0],
                       c.item_data[index]);
        serial::write(b"win32 gui: TOOLBAR tooltip asked id=");
        serial::num(id as u64);
        serial::write(b"\n");
        return;
    }
}

/// Read the program's TBN_GETINFOTIP answer back, at its next
/// GetMessage: pszText may still point at the buffer Flow laid
/// in its page or at the program's own string; either is read
/// checked and whole, and an empty or unreadable answer falls
/// back to the button's label, never to invented text.
fn tip_harvest(process: usize, g: &mut Gui) {
    // Only after the notification was actually delivered: the
    // GetMessage that delivers it must not harvest the answer
    // before the program has even seen the question.
    if !g.tip_pending || !g.tip_delivered {
        return;
    }
    g.tip_pending = false;
    g.tip_delivered = false;
    if !tip_still_valid(g) {
        tip_clear(g);
        return;
    }
    let at = pe::COMMAND_LINE + 0x800;
    let mut hdr = [0u8; 48];
    let mut text = [0u8; 160];
    let mut len = 0usize;
    if copy_from_user(process, at, &mut hdr) {
        let psz = word(&hdr, 24);
        if psz != 0 {
            if g.tip_wide {
                if let Ok(n) = user_wide_utf8(
                    process, psz, &mut text[..159], false, false)
                {
                    len = n;
                }
            } else {
                let mut raw = [0u8; 128];
                if let Some(n) = user_string(process, psz, &mut raw) {
                    let mut checked = raw;
                    if control_text(&mut checked, n, false)
                        .is_some_and(|m| m == n)
                    {
                        text[..n].copy_from_slice(&raw[..n]);
                        len = n;
                    }
                }
            }
        }
    }
    if len == 0 {
        if let Some(slot) = find_control(g, g.tip_handle) {
            let label = gui_toolbar_label(
                &g.controls[slot], g.tip_index.max(0) as usize);
            len = label.len().min(159);
            text[..len].copy_from_slice(&label[..len]);
        }
    }
    if len == 0 {
        // Asked, answered with nothing, no label either: no
        // tooltip this hover, and no re-asking.
        return;
    }
    g.tip_text = text;
    g.tip_len = len;
    g.tip_shown = true;
    if let Some(slot) = find_control(g, g.tip_handle) {
        g.controls[slot].anchor =
            TICKS.load(Ordering::SeqCst) as usize;
    }
    g.generation += 1;
    serial::write(b"win32 gui: TOOLBAR tooltip shown id=");
    serial::num(g.tip_id as u64);
    serial::write(b" len=");
    serial::num(len as u64);
    serial::write(b"\n");
}

// ---- report list view --------------------------------------------------------
// SysListView32 in report view only: up to six columns whose widths
// really fit, 48 rows, text and subitems, lParam, alignment, a
// clickable header, keyboard, wheel and scrollbar, and WM_NOTIFY
// LVN_ITEMCHANGED / LVN_COLUMNCLICK with a real NMLISTVIEW in the
// process's own page.  Selection is the ordinary kind: without
// LVS_SINGLESEL a plain click chooses one row, Ctrl+click toggles,
// Shift+click and Shift+arrows take the range from the anchor,
// Ctrl+arrows move only the focus, Ctrl+Space toggles the focused
// row and Ctrl+A chooses all; LVS_SINGLESEL keeps exactly the one
// row it always had.  LVS_EX_CHECKBOXES draws a real box on every
// row: clicking the box or pressing Space on the focused row
// toggles it, and the state-image bits (0x1000/0x2000) are read and
// written through the ordinary messages.  Cells live tab-joined in
// the control's own 2,047-byte text (header line first), so the
// bound is plain and every mutation is rebuilt whole or refused
// whole.  The focused row is `sel`, the chosen and ticked rows are
// the two masks in `tree_meta`, the Shift anchor is `anchor`,
// LVS_SINGLESEL rides in `sorted` and LVS_SHOWSELALWAYS in `open`.
// Row pictures are real too: one small image list (LVSIL_SMALL
// through LVM_SETIMAGELIST/LVM_GETIMAGELIST, its code in
// `parts[7]`, 8..24 pixels so it fits the 28-pixel row) and one
// LVIF_IMAGE index a row (-1 for none, packed five bits a row in
// `tree_meta[2..6]`), drawn beside the check box and before the
// first column's text, with the text column keeping the space
// even for a row with no picture.  An index with no list, past
// the list, or a list that would orphan a row's index is refused
// whole.  No LVSIL_NORMAL/STATE/GROUPHEADER list, subitem or
// column images, groups, owner data/drawing, label editing,
// horizontal scrolling, drag columns, rubber-band selection or
// callback sort is claimed; unsupported styles and masks are
// refused whole, never half-applied.
pub const GUI_TABLE_HEAD_H: i32 = 38;
pub fn gui_table_cols(c: &GuiControl) -> usize { (c.part_count as usize).min(6) }
pub fn gui_table_rows_count(c: &GuiControl) -> usize {
    if gui_table_cols(c) == 0 || c.text_len == 0 { 0 }
    else { gui_item_count(c).saturating_sub(1) }
}
pub fn gui_table_cell(c: &GuiControl, row: i32, col: usize) -> &[u8] {
    if col >= gui_table_cols(c) { return &[]; }
    let line = gui_item(c, (row + 1).max(0) as usize);
    let mut start = 0;
    for _ in 0..col {
        match line[start..].iter().position(|&b| b == b'\t') {
            Some(i) => start += i + 1,
            None => return &[],
        }
    }
    let end = line[start..].iter().position(|&b| b == b'\t')
        .map(|i| start + i).unwrap_or(line.len());
    &line[start..end]
}
pub fn gui_table_align(c: &GuiControl, col: usize) -> u32 {
    if col == 0 { 0 } else { (c.spin_flags >> (col * 2)) & 3 }
}
pub fn gui_table_visible(c: &GuiControl) -> usize {
    ((c.h - GUI_TABLE_HEAD_H - 6) / GUI_ROW_H).max(1) as usize
}
pub fn gui_table_thumb(c: &GuiControl) -> Option<(i32, i32)> {
    let (count, rows) = (gui_table_rows_count(c), gui_table_visible(c));
    if count <= rows { return None; }
    let track = c.h - GUI_TABLE_HEAD_H - 12;
    let thumb = (track * rows as i32 / count as i32).max(24);
    let y = GUI_TABLE_HEAD_H + 6
        + (track - thumb) * c.top.min(count - rows) as i32 / (count - rows) as i32;
    Some((y, thumb))
}
fn table_rebuild<'a>(c: &mut GuiControl, cols: usize, rows: usize,
                     cell: &dyn Fn(i32, usize) -> &'a [u8]) -> bool {
    let mut out = [0u8; 2048];
    let mut n = 0;
    for line in -1..rows as i32 {
        if line >= 0 {
            if n >= 2047 { return false; }
            out[n] = b'\n'; n += 1;
        }
        for col in 0..cols {
            if col > 0 {
                if n >= 2047 { return false; }
                out[n] = b'\t'; n += 1;
            }
            let t = cell(line, col);
            if n + t.len() > 2047 { return false; }
            out[n..n + t.len()].copy_from_slice(t); n += t.len();
        }
    }
    c.text = out; c.text_len = n; c.part_count = cols as u8;
    true
}
fn table_reveal(c: &mut GuiControl) {
    let (count, rows) = (gui_table_rows_count(c), gui_table_visible(c));
    if c.sel >= 0 {
        let sel = c.sel as usize;
        if sel < c.top { c.top = sel; }
        if sel >= c.top + rows { c.top = sel + 1 - rows; }
    }
    c.top = c.top.min(count.saturating_sub(rows.min(count.max(1))));
}
fn enqueue_notify(g: &mut Gui, slot: usize, code: i32, aux: [i32; 7], aux_l: u64) {
    if g.queue_len >= g.queue.len() { return; }
    let c = g.controls[slot];
    g.queue[g.queue_len] = Message { hwnd: HWND, message: WM_NOTIFY,
        w: c.id as u64, l: control_handle(slot, c.generation),
        ch: code as u32, aux, aux_l, aux_b: 0 };
    g.queue_len += 1;
}
/// The chosen rows and the ticked rows, one bit a row (48 rows).
pub fn gui_table_selected(c: &GuiControl, i: usize) -> bool {
    i < 48 && c.tree_meta[0] >> i & 1 != 0
}
pub fn gui_table_checked(c: &GuiControl, i: usize) -> bool {
    i < 48 && c.tree_meta[1] >> i & 1 != 0
}
pub fn gui_table_checkboxes(c: &GuiControl) -> bool { c.hi as u32 & 0x4 != 0 }
/// One row's picture index, -1 for none.
pub fn gui_table_row_image(c: &GuiControl, row: usize) -> i32 {
    if row >= 48 { return -1; }
    let bit = row * 5;
    let (word, shift) = (2 + bit / 64, bit % 64);
    let mut value = (c.tree_meta[word] >> shift) & 31;
    if shift > 59 {
        value |= (c.tree_meta[word + 1]
            & ((1u64 << (shift + 5 - 64)) - 1)) << (64 - shift);
    }
    value as i32 - 1
}
fn table_set_row_image(c: &mut GuiControl, row: usize, image: i32) {
    if row >= 48 { return; }
    let bit = row * 5;
    let (word, shift) = (2 + bit / 64, bit % 64);
    c.tree_meta[word] = (c.tree_meta[word] & !(31u64 << shift))
        | (((image + 1) as u64 & 31) << shift);
    // Five bits can straddle a word boundary (rows 12, 25, 38).
    if shift > 59 {
        let spill = shift + 5 - 64;
        let mask = (1u64 << spill) - 1;
        c.tree_meta[word + 1] = (c.tree_meta[word + 1] & !mask)
            | ((((image + 1) as u64) >> (64 - shift)) & mask);
    }
}
fn table_shift_images(c: &mut GuiControl, at: usize, insert: bool,
                      rows: usize) {
    let mut images = [-1i32; 48];
    for (row, image) in images.iter_mut().enumerate().take(rows) {
        *image = gui_table_row_image(c, row);
    }
    for row in 0..48 {
        let image = if insert {
            if row < at { images[row] }
            else if row == at { -1 }
            else if row - 1 < rows { images[row - 1] } else { -1 }
        } else if row < at { images[row] }
        else if row + 1 < rows { images[row + 1] } else { -1 };
        table_set_row_image(c, row, image);
    }
}
/// The small list a table really draws from, if one is attached
/// and still alive.
fn table_image_list(c: &GuiControl) -> Option<(usize, ImageList)> {
    let slot = image_list_from_code(c.parts[7])?;
    Some((slot, unsafe { (*ptr::addr_of!(IMAGE_LISTS))[active_slot()][slot] }))
}
pub fn gui_table_icon_size(slot: usize, c: &GuiControl, row: usize)
    -> Option<(i32, i32)>
{ set_active(slot);
    let image = gui_table_row_image(c, row);
    let (_, list) = table_image_list(c)?;
    (image >= 0 && (image as usize) < list.count)
        .then_some((list.cx, list.cy))
}
/// Where the first column's text starts: past the check box and
/// past the picture space a small list reserves on every row.
pub fn gui_table_text_x(slot: usize, c: &GuiControl) -> i32 { set_active(slot);
    let base = if gui_table_checkboxes(c) { 38 } else { 12 };
    match table_image_list(c) {
        Some((_, list)) => base + list.cx + 6,
        None => base,
    }
}
pub fn gui_table_icon_x(c: &GuiControl) -> i32 {
    if gui_table_checkboxes(c) { 34 } else { 8 }
}
/// One row-picture pixel, 0xAARRGGBB, transparent where the
/// program's own mask or transparent colour said so.
pub fn gui_table_icon_pixel(slot: usize, c: &GuiControl, row: usize,
                            x: i32, y: i32) -> u32 { set_active(slot);
    let image = gui_table_row_image(c, row);
    let Some((slot, list)) = table_image_list(c) else { return 0 };
    if image < 0 || image as usize >= list.count
        || !(0..list.cx).contains(&x) || !(0..list.cy).contains(&y) {
        return 0;
    }
    unsafe {
        (*ptr::addr_of!(IMAGE_PIXELS))[active_slot()][slot]
            [(image as usize * 32 + y as usize) * 32 + x as usize]
    }
}
/// An LVIF_IMAGE value this table can honour whole: -1 for no
/// picture, or a real picture in the attached small list.
fn table_image_ok(c: &GuiControl, image: i32) -> bool {
    image == -1 || (image >= 0 && table_image_list(c)
        .is_some_and(|(_, list)| (image as usize) < list.count))
}
pub fn gui_table_selected_count(c: &GuiControl) -> usize {
    (c.tree_meta[0] & ((1u64 << gui_table_rows_count(c)) - 1)).count_ones() as usize
}
/// One row's LVIS state: focused, selected, and the state image a
/// check box really shows (0x1000 empty, 0x2000 ticked).  With the
/// check-box style off there is no state image to report, though
/// the ticks themselves are kept for when it comes back.
fn table_state(c: &GuiControl, i: usize) -> u32 {
    (if c.sel == i as i32 { 1 } else { 0 })
        | if gui_table_selected(c, i) { 2 } else { 0 }
        | if gui_table_checkboxes(c) {
            if gui_table_checked(c, i) { 0x2000 } else { 0x1000 }
        } else { 0 }
}
fn table_log(c: &GuiControl) {
    serial::write(b"win32 gui: LISTVIEW id="); serial::num(c.id as u64);
    serial::write(b" focus=");
    if c.sel < 0 { serial::write(b"none"); } else { serial::num(c.sel as u64); }
    serial::write(b" selected=");
    serial::num(gui_table_selected_count(c) as u64);
    serial::write(b" checked=");
    serial::num((c.tree_meta[1]
        & ((1u64 << gui_table_rows_count(c)) - 1)).count_ones() as u64);
    serial::write(b"\n");
}
/// Apply new masks/focus/anchor whole, then tell the program about
/// every row whose state really changed, in row order, with the old
/// and new LVIS bits and LVIF_STATE -- the LVN_ITEMCHANGED a
/// program reads its selection and ticks from.
fn table_apply(g: &mut Gui, slot: usize, selected: u64, checked: u64,
               focus: i32, anchor: usize) {
    let c = g.controls[slot];
    let rows = gui_table_rows_count(&c);
    let keep = if rows == 0 { 0 } else { (1u64 << rows) - 1 };
    let (selected, checked) = (selected & keep, checked & keep);
    let focus = if focus >= 0 && (focus as usize) < rows { focus } else { -1 };
    let anchor = anchor.min(rows.saturating_sub(1));
    if c.tree_meta[0] == selected && c.tree_meta[1] == checked
        && c.sel == focus && c.anchor == anchor {
        return;
    }
    let mut old = [0u32; 48];
    for (i, o) in old.iter_mut().enumerate().take(rows) { *o = table_state(&c, i); }
    {
        let control = &mut g.controls[slot];
        control.tree_meta[0] = selected;
        control.tree_meta[1] = checked;
        control.sel = focus;
        control.anchor = anchor;
    }
    table_reveal(&mut g.controls[slot]);
    g.generation += 1;
    let now = g.controls[slot];
    for i in 0..rows {
        let new = table_state(&now, i);
        if new != old[i] {
            enqueue_notify(g, slot, -101,
                           [i as i32, 0, new as i32, old[i] as i32, 8, 0, 0],
                           c.item_data[i]);
        }
    }
    table_log(&now);
}
/// A plain choice: this row focused and the only one chosen, and
/// the anchor a later Shift range grows from.
fn table_choose(g: &mut Gui, slot: usize, index: i32) {
    let c = g.controls[slot];
    if index < 0 || index as usize >= gui_table_rows_count(&c) { return; }
    table_apply(g, slot, 1u64 << index, c.tree_meta[1], index, index as usize);
    table_reveal(&mut g.controls[slot]);
}
/// A state mask this list view really honours: focused, selected
/// and the check-box state image (empty or ticked, nothing else).
/// Focus is one row and LVS_SINGLESEL selection is one row, so
/// asking every row for either is refused whole, not approximated.
fn table_state_ok(want: u32, mask: u32, rows: usize, single: bool,
                  index: i32) -> bool {
    mask & !0xf003 == 0
        && (mask & 0xf000 == 0 || matches!(want & 0xf000, 0x1000 | 0x2000))
        && !(index < 0 && rows > 1 && mask & 1 != 0 && want & 1 != 0)
        && !(index < 0 && rows > 1 && single && mask & 2 != 0 && want & 2 != 0)
}
/// LVM_SETITEMSTATE / LVIF_STATE, already validated by the caller:
/// the masked bits of one row, or of every row for index -1.
/// Focus and single selection stay single because the caller
/// refused the combinations that would break them.
fn table_set_states(g: &mut Gui, slot: usize, index: i32, want: u32, mask: u32) {
    let c = g.controls[slot];
    let rows = gui_table_rows_count(&c);
    let (mut selected, mut checked, mut focus) =
        (c.tree_meta[0], c.tree_meta[1], c.sel);
    let apply = |i: usize, selected: &mut u64, checked: &mut u64,
                     focus: &mut i32| {
        if mask & 2 != 0 {
            if want & 2 != 0 { *selected |= 1u64 << i; }
            else { *selected &= !(1u64 << i); }
        }
        if mask & 0xf000 != 0 {
            if want & 0xf000 == 0x2000 { *checked |= 1u64 << i; }
            else { *checked &= !(1u64 << i); }
        }
        if mask & 1 != 0 {
            if want & 1 != 0 { *focus = i as i32; }
            else if *focus == i as i32 { *focus = -1; }
        }
    };
    if index < 0 {
        for i in 0..rows { apply(i, &mut selected, &mut checked, &mut focus); }
    } else {
        apply(index as usize, &mut selected, &mut checked, &mut focus);
        if c.sorted && mask & 2 != 0 && want & 2 != 0 {
            selected = 1u64 << index; // LVS_SINGLESEL: one row, as promised
        }
    }
    let anchor = if index >= 0 && mask & 3 != 0 && want & mask & 3 != 0 {
        index as usize
    } else { c.anchor };
    table_apply(g, slot, selected, checked, focus, anchor);
}
/// A real click on a row.  `modifiers` is the keyboard as it was
/// when the mouse event was queued (bit 0 Ctrl, bit 1 Shift).  A
/// click on the check box itself ticks or unticks that row and
/// moves the focus there, leaving the chosen rows alone; anywhere
/// else the ordinary plain/Ctrl/Shift choice happens.
fn table_click(g: &mut Gui, slot: usize, index: i32, modifiers: u8,
               on_box: bool) {
    let c = g.controls[slot];
    let rows = gui_table_rows_count(&c);
    if index < 0 || index as usize >= rows { return; }
    let i = index as usize;
    if on_box && gui_table_checkboxes(&c) {
        table_apply(g, slot, c.tree_meta[0], c.tree_meta[1] ^ (1u64 << i),
                    index, i);
        return;
    }
    if c.sorted {
        table_choose(g, slot, index);
        return;
    }
    let (ctrl, shift) = (modifiers & 1 != 0, modifiers & 2 != 0);
    let anchor = c.anchor.min(rows - 1);
    if shift {
        let (lo, hi) = (anchor.min(i), anchor.max(i));
        let range = ((1u64 << (hi - lo + 1)) - 1) << lo;
        let selected = if ctrl { c.tree_meta[0] | range } else { range };
        table_apply(g, slot, selected, c.tree_meta[1], index, anchor);
    } else if ctrl {
        table_apply(g, slot, c.tree_meta[0] ^ (1u64 << i), c.tree_meta[1],
                    index, i);
    } else {
        table_choose(g, slot, index);
    }
}
/// The keyboard on a focused list view: arrows/Home/End/Page move
/// the focus and choose that row alone, Shift grows the range from
/// the anchor, Ctrl moves the focus only, Ctrl+Space toggles the
/// focused row, Ctrl+A chooses all (multi-selection only), and
/// Space ticks the focused row's box when boxes are shown -- or
/// chooses the focused row alone when they are not.  A typed
/// letter goes to the next row starting with it, as in a list box.
fn table_key(g: &mut Gui, slot: usize, message: u32, w: u64, l: u64) {
    let c = g.controls[slot];
    let count = gui_table_rows_count(&c) as i32;
    if count == 0 { return; }
    if message == WM_CHAR {
        if w == 1 && !c.sorted { // Ctrl+A
            let all = (1u64 << count) - 1;
            table_apply(g, slot, all, c.tree_meta[1], c.sel, c.anchor);
        } else if (0x21..=0x7e).contains(&w) {
            let want = (w as u8).to_ascii_lowercase();
            let start = if c.sel >= 0 { c.sel as usize } else { count as usize - 1 };
            for step in 1..=count as usize {
                let i = (start + step) % count as usize;
                if gui_table_cell(&c, i as i32, 0).first()
                    .is_some_and(|b| b.to_ascii_lowercase() == want)
                {
                    table_choose(g, slot, i as i32);
                    break;
                }
            }
        }
        return;
    }
    if message != WM_KEYDOWN { return; }
    let (shift, ctrl) = (l >> 30 & 1 != 0, l >> 31 & 1 != 0);
    let page = gui_table_visible(&c) as i32;
    let focus = if c.sel >= 0 { c.sel } else { 0 };
    let next = match w {
        0x26 => Some((focus - 1).max(0)),
        0x28 => Some((focus + 1).min(count - 1)),
        0x21 => Some((focus - page).max(0)),
        0x22 => Some((focus + page).min(count - 1)),
        0x24 => Some(0),
        0x23 => Some(count - 1),
        _ => None,
    };
    if let Some(i) = next {
        if c.sorted || (!shift && !ctrl) {
            table_choose(g, slot, i);
        } else if ctrl && !shift {
            table_apply(g, slot, c.tree_meta[0], c.tree_meta[1], i, c.anchor);
        } else {
            let anchor = c.anchor.min(count as usize - 1);
            let (lo, hi) = (anchor.min(i as usize), anchor.max(i as usize));
            let range = ((1u64 << (hi - lo + 1)) - 1) << lo;
            let selected = if ctrl { c.tree_meta[0] | range } else { range };
            table_apply(g, slot, selected, c.tree_meta[1], i, anchor);
        }
        return;
    }
    if w == 0x20 && c.sel >= 0 { // Space / Ctrl+Space
        let i = c.sel as usize;
        if ctrl && !c.sorted {
            table_apply(g, slot, c.tree_meta[0] ^ (1u64 << i),
                        c.tree_meta[1], c.sel, i);
        } else if gui_table_checkboxes(&c) {
            table_apply(g, slot, c.tree_meta[0],
                        c.tree_meta[1] ^ (1u64 << i), c.sel, i);
        } else if !ctrl {
            table_choose(g, slot, c.sel);
        }
    }
}

// ---- tree view ---------------------------------------------------------------
// SysTreeView32, text only: 48 nodes in depth-first order, eight
// levels, stable HTREEITEMs, roots and children inserted first, last
// or after a sibling, expand/collapse by button, keyboard or message,
// one selection, lParams, hit-testing and WM_NOTIFY TVN_SELCHANGED /
// TVN_ITEMEXPANDED with a real NMTREEVIEW in the process's own page.
// Labels share the control's plain 2,047-byte bound.  No icons or
// image lists, check boxes, label editing, drag and drop, tooltips,
// callback children or text, owner drawing, sorting callbacks,
// multiple selection or horizontal scrolling is claimed; unsupported
// styles and masks are refused whole.
const TVI_ROOT: u64 = (-65536i64) as u64;
const TVI_FIRST: u64 = (-65535i64) as u64;
const TVI_LAST: u64 = (-65534i64) as u64;
fn tree_id(c: &GuiControl, i: usize) -> u32 { (c.tree_meta[i] & 0xffff) as u32 }
fn tree_parent_id(c: &GuiControl, i: usize) -> u32 {
    ((c.tree_meta[i] >> 16) & 0xffff) as u32
}
pub fn gui_tree_depth(c: &GuiControl, i: usize) -> usize {
    ((c.tree_meta[i] >> 32) & 0xff) as usize
}
pub fn gui_tree_expanded(c: &GuiControl, i: usize) -> bool {
    c.tree_meta[i] >> 40 & 1 != 0
}
pub fn gui_tree_bold(c: &GuiControl, i: usize) -> bool {
    c.tree_meta[i] >> 41 & 1 != 0
}
pub fn gui_tree_has_children(c: &GuiControl, i: usize) -> bool {
    i + 1 < gui_item_count(c) && gui_tree_depth(c, i + 1) > gui_tree_depth(c, i)
}
pub fn gui_tree_button(c: &GuiControl, i: usize) -> bool {
    c.spin_flags & 1 != 0
        && (gui_tree_has_children(c, i) || c.tree_meta[i] >> 42 & 1 != 0)
}
fn tree_state(c: &GuiControl, i: usize) -> u32 {
    (if c.sel == i as i32 { 3 } else { 0 })
        | if gui_tree_bold(c, i) { 16 } else { 0 }
        | if gui_tree_expanded(c, i) { 32 } else { 0 }
}
fn tree_handle(c: &GuiControl, i: usize) -> u64 {
    0x5452u64 << 48 | (c.generation as u64) << 16 | tree_id(c, i) as u64
}
fn tree_find(c: &GuiControl, handle: u64) -> Option<usize> {
    (0..gui_item_count(c)).find(|&i| tree_handle(c, i) == handle)
}
fn tree_by_id(c: &GuiControl, id: u32) -> Option<usize> {
    (0..gui_item_count(c)).find(|&i| tree_id(c, i) == id)
}
fn tree_subtree_end(c: &GuiControl, i: usize) -> usize {
    let depth = gui_tree_depth(c, i);
    (i + 1..gui_item_count(c)).find(|&j| gui_tree_depth(c, j) <= depth)
        .unwrap_or_else(|| gui_item_count(c))
}
fn tree_rows(c: &GuiControl) -> ([usize; GUI_MAX_ITEMS], usize) {
    let (mut out, mut n, mut skip) = ([0; GUI_MAX_ITEMS], 0, None);
    for i in 0..gui_item_count(c) {
        let depth = gui_tree_depth(c, i);
        if skip.is_some_and(|d| depth > d) { continue; }
        skip = None;
        out[n] = i; n += 1;
        if gui_tree_has_children(c, i) && !gui_tree_expanded(c, i) {
            skip = Some(depth);
        }
    }
    (out, n)
}
pub fn gui_tree_visible(c: &GuiControl) -> usize {
    ((c.h - 8) / GUI_ROW_H).max(1) as usize
}
pub fn gui_tree_row_count(c: &GuiControl) -> usize { tree_rows(c).1 }
pub fn gui_tree_row_node(c: &GuiControl, row: usize) -> Option<usize> {
    let (rows, n) = tree_rows(c);
    (row < n).then_some(rows[row])
}
pub fn gui_tree_indent(c: &GuiControl) -> i32 { c.line.clamp(12, 64) }
pub fn gui_tree_label_x(c: &GuiControl, i: usize) -> i32 {
    10 + gui_tree_depth(c, i) as i32 * gui_tree_indent(c) + 24
}
pub fn gui_tree_thumb(c: &GuiControl) -> Option<(i32, i32)> {
    let (count, rows) = (gui_tree_row_count(c), gui_tree_visible(c));
    if count <= rows { return None; }
    let track = c.h - 12;
    let thumb = (track * rows as i32 / count as i32).max(24);
    let y = 6 + (track - thumb) * c.top.min(count - rows) as i32
        / (count - rows) as i32;
    Some((y, thumb))
}
fn tree_reveal(c: &mut GuiControl) {
    let (rows, n) = tree_rows(c);
    let page = gui_tree_visible(c);
    if c.sel >= 0 {
        if let Some(row) = rows[..n].iter().position(|&i| i == c.sel as usize) {
            if row < c.top { c.top = row; }
            if row >= c.top + page { c.top = row + 1 - page; }
        }
    }
    c.top = c.top.min(n.saturating_sub(page.min(n.max(1))));
}
fn tree_make_visible(c: &mut GuiControl, mut i: usize) {
    while tree_parent_id(c, i) != 0 {
        let Some(parent) = tree_by_id(c, tree_parent_id(c, i)) else { break };
        c.tree_meta[parent] |= 1 << 40;
        i = parent;
    }
}
fn tree_pack(c: &GuiControl, at: Option<usize>) -> (i32, i32, i32, u64) {
    at.map_or((0, 0, 0, 0), |i| (tree_id(c, i) as i32,
        tree_state(c, i) as i32, gui_tree_has_children(c, i) as i32,
        c.item_data[i]))
}
#[inline(never)]
fn tree_notify(g: &mut Gui, slot: usize, expanded: bool, action: i32,
               old: (i32, i32, i32, u64), new: Option<usize>) {
    if g.queue_len >= g.queue.len() { return; }
    let c = &g.controls[slot];
    let (new_id, new_state, new_kids, new_l) = tree_pack(c, new);
    let code = match (expanded, c.unicode) {
        (true, true) => -456, (true, false) => -406,
        (false, true) => -452, (false, false) => -402,
    };
    let (id, generation) = (c.id, c.generation);
    g.queue[g.queue_len] = Message { hwnd: HWND, message: WM_NOTIFY,
        w: id as u64, l: control_handle(slot, generation),
        ch: code as u32,
        aux: [action, old.0, new_id, old.1, new_state, old.2, new_kids],
        aux_l: new_l, aux_b: old.3 };
    g.queue_len += 1;
}
#[inline(never)]
fn tree_choose(g: &mut Gui, slot: usize, index: Option<usize>, action: i32) {
    // No whole-control copies here: a syscall kernel stack is 32 KiB.
    let (id, count, old) = {
        let c = &g.controls[slot];
        (c.id, gui_item_count(c), (c.sel >= 0).then_some(c.sel as usize))
    };
    if index.is_some_and(|i| i >= count) { return; }
    if let Some(i) = index { tree_make_visible(&mut g.controls[slot], i); }
    if old == index {
        tree_reveal(&mut g.controls[slot]);
        return;
    }
    let old_pack = tree_pack(&g.controls[slot], old);
    g.controls[slot].sel = index.map_or(-1, |i| i as i32);
    tree_reveal(&mut g.controls[slot]);
    g.generation += 1;
    tree_notify(g, slot, false, action, old_pack, index);
    serial::write(b"win32 gui: TREEVIEW id=");
    serial::num(id as u64); serial::write(b" sel=");
    if let Some(i) = index { serial::num(i as u64); } else { serial::write(b"none"); }
    serial::write(b"\n");
}
#[inline(never)]
fn tree_expand(g: &mut Gui, slot: usize, i: usize, action: u32,
               notify: bool) -> bool {
    let (id, ok, was, sel, end) = {
        let c = &g.controls[slot];
        (c.id, i < gui_item_count(c)
            && (gui_tree_has_children(c, i) || c.tree_meta[i] >> 42 & 1 != 0),
         i < gui_item_count(c) && gui_tree_expanded(c, i), c.sel,
         if i < gui_item_count(c) { tree_subtree_end(c, i) } else { 0 })
    };
    if !ok { return false; }
    let want = match action { 1 => false, 2 => true,
        3 => !was, _ => return false };
    if want == was { return true; }
    if !want && sel > i as i32 && (sel as usize) < end {
        tree_choose(g, slot, Some(i), 0);
    }
    if want { g.controls[slot].tree_meta[i] |= 1 << 40; }
    else { g.controls[slot].tree_meta[i] &= !(1 << 40); }
    tree_reveal(&mut g.controls[slot]);
    g.generation += 1;
    if notify {
        tree_notify(g, slot, true, if want { 2 } else { 1 },
                    (0, 0, 0, 0), Some(i));
    }
    serial::write(b"win32 gui: TREEVIEW id="); serial::num(id as u64);
    serial::write(if want { b" expanded ".as_slice() } else { b" collapsed " });
    serial::num(i as u64); serial::write(b"\n");
    true
}

/// A control the user can actually operate: shown, enabled, and
/// not a label or a group frame.
fn operable(c: &GuiControl) -> bool {
    c.used && c.visible && c.enabled && c.kind != GUI_STATIC && c.kind != GUI_PROGRESS
        && c.kind != GUI_STATUS
        && !(c.kind == GUI_BUTTON && c.button == 7)
}

fn checkable(c: &GuiControl) -> bool {
    c.kind == GUI_BUTTON && matches!(c.button, 2 | 3 | 4 | 9)
}

/// Check or clear one button.  Plain BM_SETCHECK/CheckDlgButton
/// semantics: only this button moves.  Clearing a radio group is
/// the auto radio button's own click or CheckRadioButton, below.
fn set_checked(gui: &mut Gui, slot: usize, checked: bool) {
    gui.controls[slot].checked = checked;
    gui.generation += 1;
}

/// One real button click, however it arrived (mouse release inside,
/// Space on the focused button, or BM_CLICK): an auto check box
/// toggles itself, a radio button checks itself, an auto radio
/// button also clears the other radios in its WS_GROUP group, a
/// plain check box leaves its state to the program, exactly as the
/// styles mean on Windows.  Then the parent hears BN_CLICKED.
fn button_click(gui: &mut Gui, slot: usize) {
    let c = gui.controls[slot];
    match c.button {
        3 => set_checked(gui, slot, !c.checked),
        4 => set_checked(gui, slot, true),
        9 => {
            // The group is the run of controls, in creation order,
            // from the last WS_GROUP at or before this one to the
            // next WS_GROUP after it.
            let start = gui.controls.iter().filter(|o| o.used && o.group
                    && o.generation <= c.generation)
                .map(|o| o.generation).max().unwrap_or(0);
            let end = gui.controls.iter().filter(|o| o.used && o.group
                    && o.generation > c.generation)
                .map(|o| o.generation).min().unwrap_or(u32::MAX);
            for o in gui.controls.iter_mut() {
                if o.used && o.kind == GUI_BUTTON && matches!(o.button, 4 | 9)
                    && o.generation >= start && o.generation < end
                {
                    o.checked = false;
                }
            }
            set_checked(gui, slot, true);
        }
        _ => {}
    }
    let handle = control_handle(slot, c.generation);
    enqueue_command(gui, c.id, BN_CLICKED, handle);
    serial::write(b"win32 gui: BUTTON id=");
    serial::num(c.id as u64);
    serial::write(b" type=");
    serial::num(c.button as u64);
    serial::write(b" checked=");
    serial::num(gui.controls[slot].checked as u64);
    serial::write(b", WM_COMMAND BN_CLICKED queued\n");
}

fn enqueue(gui: &mut Gui, hwnd: u64, message: u32, w: u64, l: u64, ch: u32) {
    if matches!(message, WM_PAINT | WM_TIMER)
        && gui.queue[..gui.queue_len].iter().any(|m| m.message == message && m.w == w) {
        return; // paint and timer requests coalesce, as they should
    }
    if message == WM_MOUSEMOVE && gui.queue_len > 0
        && gui.queue[gui.queue_len - 1].message == WM_MOUSEMOVE {
        // Only a move still at the tail coalesces: replacing an
        // older one in place would move it before the button press
        // that came after it, and a drag would lose its motion.
        gui.queue[gui.queue_len - 1] = Message { hwnd, message, w, l, ch, aux: [0; 7], aux_l: 0, aux_b: 0 };
        return;
    }
    if matches!(message, WM_SIZE | WM_MOVE) {
        // A live edge drag makes many geometries; only the newest
        // one the program has not taken yet means anything.
        if let Some(m) = gui.queue[..gui.queue_len].iter_mut()
            .find(|m| m.message == message && m.hwnd == hwnd)
        {
            *m = Message { hwnd, message, w, l, ch, aux: [0; 7], aux_l: 0, aux_b: 0 };
            return;
        }
    }
    if gui.queue_len < gui.queue.len() {
        gui.queue[gui.queue_len] = Message { hwnd, message, w, l, ch, aux: [0; 7], aux_l: 0, aux_b: 0 };
        gui.queue_len += 1;
    }
}

/// Desktop-side access.  Callers hold interrupts off briefly, the
/// same lock the syscall path has, so a snapshot cannot tear.
pub fn gui_snapshot(slot: usize) -> Option<GuiSnapshot> { set_active(slot);
    let g = &state().gui;
    if !(g.exists && g.visible && !g.minimized) {
        return None;
    }
    let mut controls = [NO_CONTROL; MAX_CONTROLS];
    let mut control_count = 0;
    for (i, c) in g.controls.iter().enumerate() {
        if c.used {
            let handle = control_handle(i, c.generation);
            controls[control_count] = GuiControl {
                focused: g.focus == handle,
                pressed: g.pressed == handle,
                ..*c
            };
            control_count += 1;
        }
    }
    let message_box = (g.modal.active && g.modal.result == 0).then(|| {
        let (x, y, w, h) = modal_rect(g);
        GuiMessageBox {
            x, y, w, h, caption: g.modal.caption,
            caption_len: g.modal.caption_len, text: g.modal.text,
            text_len: g.modal.text_len, yesno: g.modal.yesno, default_no: g.modal.default_no,
            pressed: g.modal.pressed,
        }
    });
    let (menu_bar, menu_bar_count) = menu_copy(g, g.menu);
    let (mut menu_popup, mut menu_popup_count) = ([NO_MENU_ITEM; MAX_MENU_ITEMS], 0);
    let (mut menu_sub, mut menu_sub_count) = ([NO_MENU_ITEM; MAX_MENU_ITEMS], 0);
    if g.menu_open >= 0 && (g.menu_open as usize) < menu_bar_count {
        (menu_popup, menu_popup_count) =
            menu_copy(g, menu_bar[g.menu_open as usize].submenu);
        if g.menu_sub_open >= 0 && (g.menu_sub_open as usize) < menu_popup_count {
            (menu_sub, menu_sub_count) =
                menu_copy(g, menu_popup[g.menu_sub_open as usize].submenu);
        }
    }
    let (context, context_count) = if g.context_menu != 0 && !g.context_done {
        menu_copy(g, g.context_menu)
    } else { ([NO_MENU_ITEM; MAX_MENU_ITEMS], 0) };
    let context_rect = context_rect_for(g, &context[..context_count]);
    Some(GuiSnapshot {
        x: g.x, y: g.y, w: g.w, h: g.h, title: g.title,
        title_len: g.title_len, texts: g.texts, text_count: g.text_count,
        rects: g.rects, rect_count: g.rect_count,
        controls, control_count, message_box,
        bitmap_front: g.bitmap_front, bitmap_w: g.bitmap_w, bitmap_h: g.bitmap_h,
        menu_h: menu_h(g), menu_bar, menu_bar_count,
        menu_open: g.menu_open, menu_popup, menu_popup_count,
        menu_sub_open: g.menu_sub_open, menu_sub, menu_sub_count,
        menu_hot: g.menu_hot, menu_sub_hot: g.menu_sub_hot,
        dialog: (g.dialog.active && g.dialog.result == 0).then_some(g.dialog),
        color: (g.color.active && g.color.result == 0).then_some(g.color),
        font: (g.font.active && g.font.result == 0).then_some(g.font),
        find: g.find.active.then_some(g.find),
        sizable: g.style & WS_THICKFRAME != 0,
        maximizable: g.style & WS_MAXIMIZEBOX != 0,
        minimizable: g.style & WS_MINIMIZEBOX != 0,
        zoomed: g.zoomed, context, context_count, context_rect,
        context_hot: g.context_hot,
        client_w: client_w_of(g), client_h: client_h_of(g),
        window_bars: [window_bar_of(g, 0), window_bar_of(g, 1)],
        window_bar_present: [window_bar_present(g, 0), window_bar_present(g, 1)],
        tooltip: (g.tip_shown && g.tip_len > 0 && tip_still_valid(g))
            .then(|| {
                let slot = find_control(g, g.tip_handle)?;
                let c = &g.controls[slot];
                let r = gui_toolbar_rect(c, g.tip_index.max(0) as usize);
                (r.2 > 0).then_some(GuiTooltip {
                    x: c.x + r.0, y: c.y + r.1, w: r.2, h: r.3,
                    text: g.tip_text, len: g.tip_len,
                })
            })
            .flatten(),
        dwm_caption: g.dwm_caption, dwm_text: g.dwm_text,
        dwm_border: g.dwm_border, dwm_colors: g.dwm_colors,
        dwm_corner: g.dwm_corner, dwm_blur: g.dwm_blur,
        dwm_dark: g.dwm_dark,
    })
}

/// Visible, and at what generation -- without copying the whole
/// snapshot (32 controls of text) on every turn of the desktop loop.
pub fn gui_generation(slot: usize) -> Option<u64> { set_active(slot);
    let g = &mut state().gui;
    tip_tick(g);
    (g.exists && g.visible && !g.minimized).then_some(g.generation)
}

pub fn gui_move(slot: usize, x: i32, y: i32) { set_active(slot);
    let g = &mut state().gui;
    if g.exists && !g.modal.active && !g.zoomed {
        // Dragging a snapped window by its title takes it out of
        // the snap; the rectangle it is dragged at is its normal
        // rectangle from then on, never a stale pre-snap one.
        g.placement = PLACE_NORMAL;
        g.restore = (x, y, g.w, g.h);
        apply_geometry(g, x, y, g.w, g.h, true);
    }
}

// ---- window geometry --------------------------------------------------------
// A sizable top-level window (WS_THICKFRAME) really resizes from
// every edge and corner, a WS_MAXIMIZEBOX one maximises to the
// desktop's work area and restores the exact rectangle it had, and
// the program hears WM_MOVE/WM_SIZE with its real client size and a
// repaint, so it can lay its own controls out again through
// MoveWindow/SetWindowPos -- the ordinary way, never Flow guessing
// a layout for it.  Honest bounds: one window, 240x160 to
// 1600x900 (the client double buffer).  A WS_MINIMIZEBOX window
// minimises into the Dock's running-program icon and restores from
// there, Alt+Tab or Win+D, running (timers included) the whole
// time; a modal box or file dialog refuses, so nothing is stranded
// behind a question nobody can see.  Win+arrows snap, maximise,
// restore and minimise this same window through the shared
// placement states in main.rs, honouring WS_THICKFRAME,
// WS_MAXIMIZEBOX and WS_MINIMIZEBOX.  No WM_GETMINMAXINFO/
// WM_SIZING (a queued message cannot answer before the drag), no
// other screen, and a program that ignores WM_SIZE keeps its
// controls where it put them, clipped to the client area by the
// compositor.

fn apply_geometry(g: &mut Gui, x: i32, y: i32, w: i32, h: i32, redraw: bool) {
    let (moved, sized) = ((g.x, g.y) != (x, y), (g.w, g.h) != (w, h));
    (g.x, g.y, g.w, g.h) = (x, y, w, h);
    if sized {
        // An open menu or dropdown was laid out for the old client.
        g.menu_open = -1; g.menu_sub_open = -1;
        for c in g.controls.iter_mut() { c.open = false; }
        g.pressed = 0; g.selecting = 0; g.client_down = false;
    }
    if moved {
        let l = ((y as u32 & 0xffff) << 16 | (x as u32 & 0xffff)) as u64;
        enqueue(g, HWND, WM_MOVE, 0, l, 0);
    }
    if sized {
        let client_h = client_h_of(g);
        let l = ((client_h as u32 & 0xffff) << 16
                 | (client_w_of(g) as u32 & 0xffff)) as u64;
        enqueue(g, HWND, WM_SIZE, if g.zoomed { 2 } else { 0 }, l, 0);
        serial::write(b"win32 gui: window ");
        serial::num(w as u64); serial::write(b"x"); serial::num(h as u64);
        serial::write(b" client ");
        serial::num(client_w_of(g) as u64); serial::write(b"x"); serial::num(client_h as u64);
        serial::write(if g.zoomed { b" maximised, WM_SIZE queued\n".as_slice() }
                      else { b", WM_SIZE queued\n" });
    }
    if redraw && (moved || sized) && g.visible {
        if sized { enqueue(g, HWND, WM_PAINT, 0, 0, 0); }
        g.generation += 1;
    }
}

/// One live edge-drag step from the desktop, already clamped there
/// to the screen; the bounds are held here too, where the buffer is.
pub fn gui_resize(slot: usize, x: i32, y: i32, w: i32, h: i32) { set_active(slot);
    let g = &mut state().gui;
    if g.exists && g.visible && !g.modal.active && !g.dialog.active && !g.color.active && !g.font.active
        && !g.zoomed && g.style & WS_THICKFRAME != 0
    {
        // A hand resize leaves any snap behind, like a drag does.
        let (w, h) = (w.clamp(GUI_MIN_W, GUI_MAX_W), h.clamp(GUI_MIN_H, GUI_MAX_H));
        g.placement = PLACE_NORMAL;
        g.restore = (x, y, w, h);
        apply_geometry(g, x, y, w, h, true);
    }
}

fn modal_up(g: &Gui) -> bool {
    g.modal.active || g.dialog.active || g.color.active || g.font.active
        || g.context_menu != 0
}

/// Put the window in one placement, keeping the exact normal
/// rectangle it had before the first snap or maximise.  Style
/// bits decide honestly: snapping and quarters resize, so they
/// need WS_THICKFRAME; maximising needs WS_MAXIMIZEBOX; restoring
/// to normal needs neither, because it only undoes a placement
/// this layer itself made.
fn place_geometry(g: &mut Gui, place: u8) -> bool {
    if modal_up(g) {
        return false;
    }
    if place == g.placement {
        return true;
    }
    if place == PLACE_MAXIMISED && g.style & WS_MAXIMIZEBOX == 0 {
        return false;
    }
    if place != PLACE_NORMAL && place != PLACE_MAXIMISED
        && g.style & WS_THICKFRAME == 0
    {
        return false;
    }
    if g.placement == PLACE_NORMAL {
        g.restore = (g.x, g.y, g.w, g.h);
    }
    g.placement = place;
    g.zoomed = place == PLACE_MAXIMISED;
    let (x, y, w, h) = if place == PLACE_NORMAL {
        g.restore
    } else if place == PLACE_VERTICAL {
        // Shift+Win+Up: this window's own x and width, stretched
        // between the top bar and the Dock.
        let (_, height) = gpu::screen_size();
        (g.x, 52, g.w, (height as i32 - 164).clamp(GUI_MIN_H, GUI_MAX_H))
    } else {
        let (width, height) = gpu::screen_size();
        let (x, y, w, h) = placement_rect(place, width as i32, height as i32);
        (x, y, w.clamp(GUI_MIN_W, GUI_MAX_W), h.clamp(GUI_MIN_H, GUI_MAX_H))
    };
    apply_geometry(g, x, y, w, h, true);
    true
}

fn zoom_geometry(g: &mut Gui, maximise: bool) -> bool {
    if maximise {
        place_geometry(g, PLACE_MAXIMISED)
    } else {
        place_geometry(g, PLACE_NORMAL)
    }
}

/// The green frame button: maximise, or restore the exact
/// rectangle from maximised or any snapped placement.
pub fn gui_toggle_zoom(slot: usize) { set_active(slot);
    let g = &mut state().gui;
    if g.exists && g.visible && !g.minimized {
        let to = g.placement == PLACE_NORMAL;
        zoom_geometry(g, to);
    }
}

/// Minimise or restore, the one path the yellow button, the Dock,
/// Alt+Tab, Win+D, Win+M and ShowWindow all take.  The rectangle
/// and placement are never touched, so restore is exact; the
/// program hears WM_SIZE SIZE_MINIMIZED with a 0x0 client, then
/// its real client and a repaint on the way back, as on Windows.
/// Every restore clears Win+M's mark, whoever asked for it.
fn set_minimized(g: &mut Gui, to: bool) -> bool {
    if to == g.minimized {
        return true;
    }
    if to && (g.style & WS_MINIMIZEBOX == 0 || g.modal.active || g.dialog.active || g.color.active || g.font.active
        || g.context_menu != 0) {
        return false;
    }
    g.minimized = to;
    if !to {
        g.minimized_by_win_m = false;
    }
    // Nothing half-open travels into the Dock.
    g.menu_open = -1; g.menu_sub_open = -1;
    for c in g.controls.iter_mut() { c.open = false; }
    g.pressed = 0; g.selecting = 0; g.client_down = false;
    g.capture = false; g.buttons_down = 0;
    if to {
        enqueue(g, HWND, WM_SIZE, 1, 0, 0); // SIZE_MINIMIZED, 0x0
        serial::write(b"win32 gui: minimised to the Dock, still running\n");
    } else {
        let l = ((client_h_of(g) as u32 & 0xffff) << 16
                 | (client_w_of(g) as u32 & 0xffff)) as u64;
        enqueue(g, HWND, WM_SIZE, if g.zoomed { 2 } else { 0 }, l, 0);
        enqueue(g, HWND, WM_PAINT, 0, 0, 0);
        serial::write(b"win32 gui: restored from the Dock, exact rectangle\n");
    }
    g.generation += 1;
    true
}

/// The yellow frame button.  True when it really minimised.
pub fn gui_minimize(slot: usize) -> bool { set_active(slot);
    let g = &mut state().gui;
    g.exists && g.visible && set_minimized(g, true)
}

/// Back from the Dock.  True when a window is on the desktop now.
pub fn gui_restore(slot: usize) -> bool { set_active(slot);
    let g = &mut state().gui;
    g.exists && g.visible && set_minimized(g, false)
}

/// Win+M on the program window.  True only when this call really
/// minimised it; a window already minimised by hand is left
/// unmarked, so Shift+Win+M will not claim it.
pub fn gui_minimize_all(slot: usize) -> bool { set_active(slot);
    let g = &mut state().gui;
    if g.exists && g.visible && !g.minimized && set_minimized(g, true) {
        g.minimized_by_win_m = true;
        true
    } else {
        false
    }
}

/// Whether Shift+Win+M still owes this window a restore.
pub fn gui_minimize_all_marked(slot: usize) -> bool { set_active(slot);
    let g = &state().gui;
    g.exists && g.visible && g.minimized && g.minimized_by_win_m
}

/// Shift+Win+M: undo only a minimisation Win+M itself made.
pub fn gui_restore_minimize_all(slot: usize) -> bool { set_active(slot);
    let g = &mut state().gui;
    if g.exists && g.visible && g.minimized && g.minimized_by_win_m {
        set_minimized(g, false)
    } else {
        g.minimized_by_win_m = false;
        false
    }
}

/// One Win+arrow on the active program window.  The first value
/// is the new PLACE_* (0..=8), 16 for minimised, 17 for refused
/// (style bits or a modal question), or 18 for already there;
/// the rest is the window rectangle afterwards.
pub fn gui_window_shortcut(slot: usize, key: u8) -> (u8, i32, i32, i32, i32) { set_active(slot);
    let g = &mut state().gui;
    if !g.exists || !g.visible || g.minimized {
        return (17, g.x, g.y, g.w, g.h);
    }
    match placement_after(g.placement, key) {
        None => {
            if set_minimized(g, true) {
                (16, g.x, g.y, g.w, g.h)
            } else {
                (17, g.x, g.y, g.w, g.h)
            }
        }
        Some(place) if place == g.placement => (18, g.x, g.y, g.w, g.h),
        Some(place) => {
            if place_geometry(g, place) {
                (place, g.x, g.y, g.w, g.h)
            } else {
                (17, g.x, g.y, g.w, g.h)
            }
        }
    }
}

/// The program window's placement, for Snap Assist: another
/// window already filling the empty zone means there is no
/// empty zone left to offer.
pub fn gui_placement(slot: usize) -> Option<u8> { set_active(slot);
    let g = &state().gui;
    (g.exists && g.visible).then_some(g.placement)
}

/// Whether Snap Layouts may really put this window in `place`:
/// the same style-bit and modal rules place_geometry enforces,
/// asked before a zone is offered as choosable.
pub fn gui_can_place(slot: usize, place: u8) -> bool { set_active(slot);
    let g = &state().gui;
    g.exists && g.visible && !modal_up(g)
        && (place == PLACE_NORMAL
            || (place == PLACE_MAXIMISED && g.style & WS_MAXIMIZEBOX != 0)
            || (place != PLACE_MAXIMISED && g.style & WS_THICKFRAME != 0))
}

/// Snap Layouts / Snap Assist putting the program window in one
/// zone.  Outcome is the PLACE_* reached, 17 for refused (style
/// bits or a modal question, nothing changed), or 18 when it was
/// already there; a minimised window chosen from Snap Assist is
/// restored into the zone, as on Windows.
pub fn gui_place(slot: usize, place: u8) -> (u8, i32, i32, i32, i32) { set_active(slot);
    let g = &mut state().gui;
    if !g.exists || !g.visible || modal_up(g) {
        return (17, g.x, g.y, g.w, g.h);
    }
    if place == g.placement {
        if g.minimized && !set_minimized(g, false) {
            return (17, g.x, g.y, g.w, g.h);
        }
        return (18, g.x, g.y, g.w, g.h);
    }
    if !place_geometry(g, place) {
        return (17, g.x, g.y, g.w, g.h);
    }
    if g.minimized {
        set_minimized(g, false);
    }
    (place, g.x, g.y, g.w, g.h)
}

/// The frame facts the desktop's maximise-button hover needs,
/// without copying the whole snapshot on every pointer move:
/// rectangle, whether the green button may maximise, placement.
pub fn gui_frame_info(slot: usize) -> Option<(i32, i32, i32, i32, bool, u8)> { set_active(slot);
    let g = &state().gui;
    (g.exists && g.visible && !g.minimized).then_some((
        g.x, g.y, g.w, g.h,
        g.style & WS_MAXIMIZEBOX != 0 && !modal_up(g),
        g.placement,
    ))
}

/// The running program for the Dock: minimised or not, and its own
/// title, whenever its window exists and is shown.
pub fn gui_dock(slot: usize) -> Option<(bool, [u8; 96], usize)> { set_active(slot);
    let g = &state().gui;
    (g.exists && g.visible).then_some((g.minimized, g.title, g.title_len))
}

/// The running program for Win+Tab: minimised or not, its own
/// title, and its real rectangle for the card's miniature.
pub fn gui_task_info(slot: usize) -> Option<(bool, [u8; 96], usize, i32, i32, i32, i32)> { set_active(slot);
    let g = &state().gui;
    (g.exists && g.visible).then_some((
        g.minimized, g.title, g.title_len, g.x, g.y, g.w, g.h,
    ))
}

fn mouse_l(x: i32, y: i32) -> u64 {
    ((y as u32 & 0xffff) << 16 | (x as u32 & 0xffff)) as u64
}
fn mouse_keys(g: &Gui) -> u64 {
    (g.buttons_down & 1) as u64 | (g.buttons_down & 2) as u64
        | if g.buttons_down & 4 != 0 { 0x10 } else { 0 }
}
/// Is this client point the parent's own -- inside, below any menu,
/// and not on an operable control (a STATIC label is transparent)?
fn parent_client(g: &Gui, x: i32, y: i32) -> bool {
    y >= 0 && inside(x, y, 0, 0, client_w_of(g), client_h_of(g))
        && !g.controls.iter().any(|c| c.used && c.visible && c.kind != GUI_STATIC
            && !(c.kind == GUI_BUTTON && c.button == 7)
            && inside(x, y, c.x, c.y, c.w,
                      if c.kind == GUI_COMBO { gui_combo_closed_h(c) } else { c.h }))
}
fn press_message(g: &mut Gui, button: u8, x: i32, y: i32) -> u32 {
    let now = TICKS.load(Ordering::SeqCst);
    let (b, px, py, at) = g.last_press;
    let double = g.class_style & CS_DBLCLKS != 0 && b == button
        && (x - px).abs() <= 8 && (y - py).abs() <= 8
        && now.saturating_sub(at) <= 50; // 500 ms at 100 Hz
    g.last_press = if double { (0, 0, 0, 0) } else { (button, x, y, now) };
    match (button, double) {
        (1, true) => WM_LBUTTONDBLCLK, (1, _) => WM_LBUTTONDOWN,
        (2, true) => WM_RBUTTONDBLCLK, (2, _) => WM_RBUTTONDOWN,
        (_, true) => WM_MBUTTONDBLCLK, _ => WM_MBUTTONDOWN,
    }
}
pub fn gui_captured(slot: usize) -> bool { set_active(slot); let g = &state().gui; g.exists && g.visible && g.capture }
/// The pointer's screen place, for GetCursorPos and MSG.pt.
pub fn gui_cursor(slot: usize, x: i32, y: i32) { set_active(slot); state().gui.cursor = (x, y); }
/// WM_MOUSEMOVE: over the parent's client area, or anywhere while
/// the window holds capture or a client button is down.  Coalesced
/// in the queue to the newest place, so a slow program is never
/// buried under moves it has already missed.
pub fn gui_mouse_move(slot: usize, x: i32, y: i32) { set_active(slot);
    let g = &mut state().gui;
    if !(g.exists && g.visible) || g.modal.active || g.dialog.active || g.color.active || g.font.active
        || g.menu_open >= 0 || g.context_menu != 0 || g.selecting != 0 || g.dragging != 0 || g.pressed != 0 {
        return;
    }
    let y = y - menu_h(g);
    // A flat toolbar's hot button follows the pointer; leaving the
    // bar clears it.  This is the control's own state, not a parent
    // mouse move.
    for slot in 0..MAX_CONTROLS {
        let c = g.controls[slot];
        if !c.used || c.kind != GUI_TOOLBAR { continue; }
        let hot = if c.visible && c.enabled
            && inside(x, y, c.x, c.y, c.w, c.h) {
            (0..gui_toolbar_count(&c)).find(|&i| {
                let r = gui_toolbar_rect(&c, i);
                r.2 > 0 && inside(x - c.x, y - c.y, r.0, r.1, r.2, r.3)
                    && toolbar_operable(&c, i)
            }).map(|i| i as i32 + 1).unwrap_or(0)
        } else { 0 };
        if g.controls[slot].parts[3] != hot {
            g.controls[slot].parts[3] = hot;
            // The hover dwell starts at this move; a tooltip for
            // any other button (or none) ends here.  The tick
            // rides in caret, which no toolbar message uses.
            g.controls[slot].caret =
                TICKS.load(Ordering::SeqCst) as usize;
            if g.tip_handle != control_handle(slot, c.generation)
                || g.tip_index != hot - 1
            {
                tip_clear(g);
            }
            g.generation += 1;
        }
    }
    if g.capture || g.buttons_down != 0 || parent_client(g, x, y) {
        let keys = mouse_keys(g);
        enqueue(g, HWND, WM_MOUSEMOVE, keys, mouse_l(x, y), 0);
    }
}
/// Right or middle button (2 or 4), down on the parent's client
/// area or under capture, and its release wherever it ends.
pub fn gui_button(slot: usize, button: u8, down: bool, x: i32, y: i32) { set_active(slot);
    let g = &mut state().gui;
    if !(g.exists && g.visible) || g.modal.active || g.dialog.active || g.color.active || g.font.active || g.menu_open >= 0
        || g.context_menu != 0 {
        return;
    }
    let y = y - menu_h(g);
    if down {
        tip_suppress(g);
        if !(g.capture || parent_client(g, x, y)) { return; }
        g.focus = HWND;
        g.buttons_down |= button;
        let message = press_message(g, button, x, y);
        let keys = mouse_keys(g);
        enqueue(g, HWND, message, keys, mouse_l(x, y), 0);
        serial::write(b"win32 gui: client button="); serial::num(button as u64);
        serial::write(b" msg="); serial::num(message as u64);
        serial::write(b" at="); serial::num(x as u64); serial::write(b",");
        serial::num(y as u64); serial::write(b"\n");
    } else if g.buttons_down & button != 0 {
        g.buttons_down &= !button;
        let keys = mouse_keys(g);
        enqueue(g, HWND, if button == 2 { WM_RBUTTONUP } else { WM_MBUTTONUP },
                keys, mouse_l(x, y), 0);
        if button == 2 && parent_client(g, x, y) {
            // DefWindowProc's context-menu message, screen point,
            // after the release the program already heard.
            let (sx, sy) = (g.x + x, g.y + TITLE_H + menu_h(g) + y);
            enqueue(g, HWND, WM_CONTEXTMENU, HWND, mouse_l(sx, sy), 0);
            serial::write(b"win32 gui: WM_CONTEXTMENU queued\n");
        }
    }
}

pub fn gui_close(slot: usize) { set_active(slot);
    let g = &mut state().gui;
    // A modal MessageBoxA owns the window until OK, as on Windows.
    if g.exists && g.visible && !g.modal.active && !g.dialog.active && !g.color.active && !g.font.active
        && g.context_menu == 0 {
        enqueue(g, HWND, WM_CLOSE, 0, 0, 0);
        serial::write(b"win32 gui: desktop close button queued WM_CLOSE\n");
    }
}

/// Mouse button down in client coordinates.  The topmost visible
/// BUTTON/EDIT takes it (a STATIC without SS_NOTIFY is transparent,
/// so its click reaches the parent); anything else is the parent's
/// WM_LBUTTONDOWN, exactly as before controls existed.  `modifiers`
/// is Ctrl/Shift as they were when the mouse event was queued
/// (bit 0 Ctrl, bit 1 Shift): a list view's Ctrl/Shift choice and
/// the parent's MK_CONTROL/MK_SHIFT both read it.
pub fn gui_click(slot: usize, x: i32, y: i32, modifiers: u8) { set_active(slot);
    let g = &mut state().gui;
    if !(g.exists && g.visible) {
        return;
    }
    tip_suppress(g);
    g.mouse_x = x; g.mouse_y = y;
    if g.dialog.active {
        dialog_click(g, x, y - menu_h(g));
        return;
    }
    if g.color.active {
        color_click(g, x, y - menu_h(g));
        return;
    }
    if g.font.active {
        font_click(g, x, y - menu_h(g));
        return;
    }
    if g.find.active && !g.modal.active && g.context_menu == 0
        && y >= menu_h(g) && find_click(g, x, y - menu_h(g))
    {
        return;
    }
    if g.modal.active {
        let y = y - menu_h(g);
        g.modal.pressed = modal_button_rects(g).iter().enumerate()
            .find(|(_, &(bx, by, bw, bh))| bw > 0 && inside(x, y, bx, by, bw, bh))
            .map(|(i, _)| i as u8 + 1).unwrap_or(0);
        g.generation += 1;
        return;
    }
    if g.capture {
        let y = y - menu_h(g);
        g.focus = HWND; g.client_down = true; g.buttons_down |= 1;
        let message = press_message(g, 1, x, y);
        let keys = mouse_keys(g)
            | if modifiers & 2 != 0 { 0x04 } else { 0 }
            | if modifiers & 1 != 0 { 0x08 } else { 0 };
        enqueue(g, HWND, message, keys, mouse_l(x, y), 0);
        return;
    }
    if menu_click(g, x, y) {
        g.client_down = false;
        return;
    }
    let y = y - menu_h(g);
    // An open date-time drop-down owns the click the same way: a
    // day chooses and closes, the month arrows turn the page and
    // stay open, anywhere else only closes.
    if let Some(slot) = g.controls.iter().position(|c| {
        c.used && c.visible && c.kind == GUI_DTP && c.open
    }) {
        let c = g.controls[slot];
        let (dx, dy, dw, dh) = gui_dtp_drop(&c, client_w_of(g), client_h_of(g));
        g.client_down = false;
        g.focus = control_handle(slot, c.generation);
        if inside(x, y, dx, dy, dw, dh) {
            let (lx, ly) = (x - dx, y - dy);
            if ly < 44 && (lx < 52 || lx >= dw - 52) {
                let (vy, vm) = gui_dtp_view(&c);
                let d = cal_add_months((vy, vm, 1), if lx < 52 { -1 } else { 1 });
                g.controls[slot].top = (d.0 * 100 + d.1).max(0) as usize;
                g.generation += 1;
                return;
            }
            for i in 0..42 {
                let (cx, cy, cw, ch, d) = gui_dtp_cell(&c, dw, i);
                if inside(lx, ly, cx, cy, cw, ch) {
                    let v = gui_dtp_value(&c);
                    dtp_choose(g, slot, [d.0, d.1, d.2, v[3], v[4], v[5]]);
                    break;
                }
            }
        }
        dtp_open(g, slot, false);
        return;
    }
    // An open dropdown owns the click: a row chooses and closes,
    // the box itself closes, anywhere else only closes.
    if let Some(slot) = g.controls.iter().position(|c| {
        c.used && c.visible && c.kind == GUI_COMBO && c.open
    }) {
        let c = g.controls[slot];
        let (dy, rows) = gui_combo_drop(&c, client_h_of(g));
        g.controls[slot].open = false;
        g.generation += 1;
        g.client_down = false;
        if inside(x, y, c.x, dy, c.w, rows as i32 * GUI_ROW_H + 8) && y >= dy + 4 {
            let row = ((y - dy - 4) / GUI_ROW_H) as usize;
            if row < rows && c.top + row < gui_item_count(&c) {
                g.focus = control_handle(slot, c.generation);
                item_choose(g, slot, (c.top + row) as i32, false);
            }
        }
        let handle = control_handle(slot, c.generation);
        enqueue_command(g, c.id, 8, handle); // CBN_CLOSEUP
        return;
    }
    // The window's own bars, outside the client area they shrank:
    // a press there is theirs, never the parent's client click.
    for which in 0..2 {
        if window_bar_shown(g, which) {
            let c = window_bar_of(g, which);
            if inside(x, y, c.x, c.y, c.w, c.h) {
                g.focus = HWND; g.client_down = false;
                scroll_click(g, MAX_CONTROLS + which, x, y,
                             WIN_BAR_HANDLE + which as u64);
                return;
            }
        }
    }
    if !inside(x, y, 0, 0, client_w_of(g), client_h_of(g)) {
        g.client_down = false; return; // the bars' corner is nobody's
    }
    let hit = g.controls.iter().enumerate().rev().find(|(_, c)| {
        c.used && c.visible && c.kind != GUI_STATIC
            && !(c.kind == GUI_BUTTON && c.button == 7)
            && inside(x, y, c.x, c.y, c.w,
                      if c.kind == GUI_COMBO { gui_combo_closed_h(c) } else { c.h })
    }).map(|(i, c)| (i, *c));
    if let Some((slot, c)) = hit {
        if !c.enabled {
            // A disabled control swallows the press: no focus, no
            // command, and the parent does not get it either.
            g.client_down = false;
            return;
        }
        let handle = control_handle(slot, c.generation);
        g.client_down = false;
        if matches!(c.kind, GUI_PROGRESS | GUI_STATUS) {
            return; // they report; they take no focus or input
        }
        g.focus = handle;
        if c.kind == GUI_SPIN {
            // Upper half steps up, lower half down; focus goes to
            // the buddy the number lives in, when there is one.
            if let Some(edit) = spin_buddy(g, slot) {
                g.focus = control_handle(edit, g.controls[edit].generation);
            }
            spin_step(g, slot, if y < c.y + c.h / 2 { 1 } else { -1 });
            return;
        }
        if c.kind == GUI_TREE {
            if x >= c.x + c.w - 16 && gui_tree_thumb(&c).is_some() {
                let (ty, th) = gui_tree_thumb(&c).unwrap();
                let (rows, count) = (gui_tree_visible(&c), gui_tree_row_count(&c));
                let top = &mut g.controls[slot].top;
                if y - c.y < ty { *top = top.saturating_sub(rows); }
                else if y - c.y >= ty + th {
                    *top = (*top + rows).min(count.saturating_sub(rows));
                }
            } else if y >= c.y + 4 {
                let row = ((y - c.y - 4) / GUI_ROW_H) as usize;
                if row < gui_tree_visible(&c) {
                    if let Some(i) = gui_tree_row_node(&c, c.top + row) {
                        let label = gui_tree_label_x(&c, i);
                        if gui_tree_button(&c, i)
                            && x - c.x >= label - 24 && x - c.x < label - 4 {
                            tree_expand(g, slot, i, 3, true);
                        } else {
                            tree_choose(g, slot, Some(i), 1);
                        }
                    }
                }
            }
            g.generation += 1;
        } else if c.kind == GUI_LISTVIEW {
            if y < c.y + GUI_TABLE_HEAD_H {
                // A header click names its column to the program;
                // sorting is the program's own work, as on Windows.
                if c.notify {
                    let mut left = c.x;
                    for col in 0..gui_table_cols(&c) {
                        if x >= left && x < left + c.parts[col] {
                            enqueue_notify(g, slot, -108,
                                           [-1, col as i32, 0, 0, 0, 0, 0], 0);
                            serial::write(b"win32 gui: LISTVIEW header col=");
                            serial::num(col as u64); serial::write(b"\n");
                            break;
                        }
                        left += c.parts[col];
                    }
                }
            } else if x >= c.x + c.w - 16 && gui_table_thumb(&c).is_some() {
                let (ty, th) = gui_table_thumb(&c).unwrap();
                let (rows, count) = (gui_table_visible(&c), gui_table_rows_count(&c));
                let top = &mut g.controls[slot].top;
                if y - c.y < ty { *top = top.saturating_sub(rows); }
                else if y - c.y >= ty + th {
                    *top = (*top + rows).min(count.saturating_sub(rows));
                }
            } else {
                let row = ((y - c.y - GUI_TABLE_HEAD_H - 3) / GUI_ROW_H) as usize;
                if y >= c.y + GUI_TABLE_HEAD_H + 3 && row < gui_table_visible(&c)
                    && c.top + row < gui_table_rows_count(&c) {
                    // The box is the first 34 pixels of the row,
                    // where the compositor draws it; without full
                    // row select only the first column chooses.
                    let on_box = gui_table_checkboxes(&c) && x - c.x < 34;
                    if on_box || c.hi as u32 & 0x20 != 0
                        || x - c.x < c.parts[0].max(34) {
                        table_click(g, slot, (c.top + row) as i32,
                                    modifiers, on_box);
                    }
                }
            }
            g.generation += 1;
        } else if c.kind == GUI_TOOLBAR {
            let (lx, ly) = (x - c.x, y - c.y);
            for i in 0..gui_toolbar_count(&c) {
                let r = gui_toolbar_rect(&c, i);
                if r.2 > 0 && inside(lx, ly, r.0, r.1, r.2, r.3) {
                    if toolbar_operable(&c, i) {
                        let (id, state, style, bitmap, has_text, cx) =
                            gui_toolbar_button(&c, i);
                        toolbar_store(&mut g.controls[slot], i, id,
                                      state | 2, style, bitmap, has_text, cx);
                        g.controls[slot].sel = i as i32;
                        g.controls[slot].parts[3] = i as i32 + 1;
                        // Negative while the press is on the
                        // drop-down arrow, positive on the body.
                        let drop = toolbar_part_drop(&c, i, lx);
                        g.controls[slot].parts[4] =
                            if drop { -(i as i32 + 1) } else { i as i32 + 1 };
                        g.pressed = handle;
                        serial::write(b"win32 gui: TOOLBAR id=");
                        serial::num(c.id as u64);
                        serial::write(b" command=");
                        serial::num(id as u64);
                        serial::write(if drop {
                            b" arrow pressed\n".as_slice()
                        } else { b" pressed\n" });
                    }
                    break;
                }
            }
            g.generation += 1;
        } else if c.kind == GUI_DTP {
            let (lx, ly) = (x - c.x, y - c.y);
            let button_w = if gui_dtp_updown(&c) || !dtp_is_time(&c) {
                34
            } else { 0 };
            if gui_dtp_shownone(&c) && lx < 34 {
                let control = &mut g.controls[slot];
                control.parts[6] = i32::from(control.parts[6] == 0);
                g.generation += 1;
                dtp_notify(g, slot);
            } else if button_w > 0 && lx >= c.w - button_w {
                if gui_dtp_updown(&c) {
                    dtp_step(g, slot, if ly < c.h / 2 { 1 } else { -1 });
                } else {
                    dtp_open(g, slot, true);
                }
            } else if c.parts[6] == 0 {
                // The field under the pointer, by the same spans
                // and shaped widths the compositor drew.
                let mut text = [0u8; 160];
                let (len, spans, fields) = gui_dtp_render(&c, false, &mut text);
                let start = if gui_dtp_shownone(&c) { 38 } else { 13 };
                let mut chosen = fields.saturating_sub(1);
                for i in 0..fields {
                    let end_x = start + gui_ui_width(&text[..spans[i].1.min(len)]);
                    if lx < end_x + 4 { chosen = i; break; }
                }
                let control = &mut g.controls[slot];
                control.sel = chosen as i32;
                control.item_data[2] = 0;
                control.item_data[3] = 0;
                g.generation += 1;
                serial::write(b"win32 gui: DTP id="); serial::num(c.id as u64);
                serial::write(b" field="); serial::num(chosen as u64);
                serial::write(b"\n");
            }
            g.generation += 1;
        } else if c.kind == GUI_MONTHCAL {
            let (lx, ly) = (x - c.x, y - c.y);
            if ly < GUI_CAL_HEAD_H && (lx < 52 || lx >= c.w - 52) {
                // The month arrows: the same day, clamped, in the
                // month the delta names; a range end refuses whole.
                let delta = c.page.max(1) * if lx < 52 { -1 } else { 1 };
                let d = cal_add_months(gui_cal_selected(&c), delta);
                cal_choose(g, slot, d, false);
            } else {
                for i in 0..42 {
                    let (cx, cy, cw, ch, d) = gui_cal_cell(&c, i);
                    if inside(lx, ly, cx, cy, cw, ch) {
                        cal_choose(g, slot, d, true);
                        break;
                    }
                }
            }
            g.generation += 1;
        } else if c.kind == GUI_TAB {
            if y < c.y + GUI_TAB_H {
                for i in 0..gui_item_count(&c) {
                    let (tx, _, tw, _) = gui_tab_rect(&c, i);
                    if x >= c.x + tx && x < c.x + tx + tw {
                        tab_choose(g, slot, i as i32);
                        break;
                    }
                }
            }
            g.generation += 1;
        } else if c.kind == GUI_SCROLLBAR {
            scroll_click(g, slot, x, y, handle);
        } else if c.kind == GUI_TRACK {
            let thumb = gui_track_x(&c);
            if (x - thumb).abs() <= 11 {
                g.dragging = handle;
            } else {
                // The channel pages toward the click, as on Windows.
                let down = x < thumb;
                range_set(g, slot, c.sel as i64 + if down { -c.page as i64 } else { c.page as i64 });
                track_notify(g, slot, if down { 2 } else { 3 });
                track_notify(g, slot, 8); // SB_ENDSCROLL
            }
            g.generation += 1;
        } else if c.kind == GUI_LIST {
            if x >= c.x + c.w - 16 && gui_list_thumb(&c).is_some() {
                // The scrollbar: above the thumb a page up, below it
                // a page down, on it nothing (no drag is claimed).
                let (ty, th) = gui_list_thumb(&c).unwrap();
                let rows = gui_list_rows(&c);
                let count = gui_item_count(&c);
                let top = &mut g.controls[slot].top;
                if y - c.y < ty { *top = top.saturating_sub(rows); }
                else if y - c.y >= ty + th {
                    *top = (*top + rows).min(count.saturating_sub(rows));
                }
                g.generation += 1;
            } else if y >= c.y + 4 {
                let row = ((y - c.y - 4) / GUI_ROW_H) as usize;
                if row < gui_list_rows(&c) && c.top + row < gui_item_count(&c) {
                    let index = (c.top + row) as i32;
                    let now = TICKS.load(Ordering::SeqCst);
                    let double = g.last_row.0 == handle && g.last_row.1 == index
                        && now.saturating_sub(g.last_row.2) <= 50;
                    g.last_row = if double { (0, -1, 0) } else { (handle, index, now) };
                    item_choose(g, slot, index, double);
                }
            }
        } else if c.kind == GUI_COMBO {
            if gui_item_count(&c) > 0 {
                let control = &mut g.controls[slot];
                control.open = true;
                item_reveal(control, 8);
                g.generation += 1;
                enqueue_command(g, c.id, 7, handle); // CBN_DROPDOWN
                serial::write(b"win32 gui: COMBOBOX id=");
                serial::num(c.id as u64);
                serial::write(b" dropdown open\n");
            }
        } else if c.kind == GUI_BUTTON {
            g.pressed = handle;
            serial::write(b"win32 gui: BUTTON id=");
            serial::num(c.id as u64);
            serial::write(b" pressed\n");
        } else {
            // The caret lands on the glyph clicked and a drag from
            // here selects; a plain click selects nothing.
            let at = edit_position(&g.controls[slot], x, y);
            g.controls[slot].caret = at;
            g.controls[slot].anchor = at;
            g.selecting = handle;
            g.generation += 1;
            serial::write(b"win32 gui: EDIT id=");
            serial::num(c.id as u64);
            serial::write(b" caret by click at=");
            serial::num(at as u64);
            serial::write(b"\n");
        }
        return;
    }
    g.focus = HWND;
    g.client_down = true;
    g.buttons_down |= 1;
    let message = press_message(g, 1, x, y);
    let keys = mouse_keys(g)
        | if modifiers & 2 != 0 { 0x04 } else { 0 }  // MK_SHIFT
        | if modifiers & 1 != 0 { 0x08 } else { 0 }; // MK_CONTROL
    enqueue(g, HWND, message, keys, mouse_l(x, y), 0);
    serial::write(b"win32 gui: client click queued WM_LBUTTONDOWN\n");
}

/// Mouse button up, wherever it happens.  A button fires
/// WM_COMMAND/BN_CLICKED only on release inside itself; releasing
/// outside cancels it.  A parent client press gets its WM_LBUTTONUP.
pub fn gui_release(slot: usize, x: i32, y: i32) { set_active(slot);
    let g = &mut state().gui;
    if !(g.exists && g.visible) {
        return;
    }
    g.mouse_x = x; g.mouse_y = y;
    if g.dragging != 0 {
        let handle = core::mem::take(&mut g.dragging);
        if (WIN_BAR_HANDLE..WIN_BAR_HANDLE + 2).contains(&handle) {
            let slot = MAX_CONTROLS + (handle - WIN_BAR_HANDLE) as usize;
            scroll_drag(g, slot, x, y - menu_h(g), 4);
            let pos = scroll_record(g, slot).parts[0];
            scroll_notify(g, slot, 8, pos);
        } else if let Some(slot) = find_control(g, handle) {
            if g.controls[slot].kind == GUI_SCROLLBAR {
                scroll_drag(g, slot, x, y - menu_h(g), 4);
                let pos = g.controls[slot].parts[0];
                scroll_notify(g, slot, 8, pos);
            } else {
                track_from_x(g, slot, x, 4); // SB_THUMBPOSITION
                track_notify(g, slot, 8);    // SB_ENDSCROLL
            }
        }
        return;
    }
    if core::mem::take(&mut g.selecting) != 0 {
        g.generation += 1;
        return; // the drag was the selection; its release is nobody's
    }
    if g.dialog.active { return; }
    if g.color.active { g.color.dragging = 0; return; }
    if g.font.active { return; }
    if !g.modal.active && !g.capture && g.buttons_down & 1 == 0 && (g.menu_open >= 0 || y < menu_h(g)) {
        return; // the menu took the press; its release is nobody's
    }
    let y = y - menu_h(g);
    if g.modal.active {
        let pressed = core::mem::take(&mut g.modal.pressed);
        if pressed > 0 {
            let (bx, by, bw, bh) = modal_button_rects(g)[pressed as usize - 1];
            if inside(x, y, bx, by, bw, bh) {
                g.modal.result = if !g.modal.yesno { 1 } // IDOK
                    else if pressed == 1 { 6 } else { 7 }; // IDYES / IDNO
                serial::write(b"win32 gui: MessageBoxA button clicked, result=");
                serial::num(g.modal.result); serial::write(b"\n");
            }
        }
        g.generation += 1;
        return;
    }
    if g.pressed != 0 {
        let handle = core::mem::take(&mut g.pressed);
        if let Some(slot) = find_control(g, handle) {
            let c = g.controls[slot];
            if c.kind == GUI_TOOLBAR {
                let was_drop = c.parts[4] < 0;
                let index = (c.parts[4].abs() - 1).max(0) as usize;
                g.controls[slot].parts[4] = 0;
                if index < gui_toolbar_count(&c) {
                    let (id, state, style, bitmap, has_text, cx) =
                        gui_toolbar_button(&c, index);
                    toolbar_store(&mut g.controls[slot], index, id,
                                  state & !2, style, bitmap, has_text, cx);
                    let r = gui_toolbar_rect(&g.controls[slot], index);
                    // The release must land on the same part the
                    // press took: sliding from body to arrow (or
                    // back) cancels, as releasing outside does.
                    if c.visible && toolbar_operable(&g.controls[slot], index)
                        && inside(x - c.x, y - c.y, r.0, r.1, r.2, r.3)
                        && toolbar_part_drop(&g.controls[slot], index, x - c.x)
                            == was_drop
                    {
                        if was_drop {
                            toolbar_dropdown(g, slot, index);
                        } else {
                            toolbar_activate(g, slot, index);
                        }
                    } else {
                        serial::write(b"win32 gui: TOOLBAR release outside, no WM_COMMAND\n");
                        g.generation += 1;
                    }
                }
            } else if c.visible && c.enabled && inside(x, y, c.x, c.y, c.w, c.h) {
                button_click(g, slot);
            } else {
                serial::write(b"win32 gui: BUTTON release outside, no WM_COMMAND\n");
            }
        }
        return;
    }
    if core::mem::take(&mut g.client_down) {
        g.buttons_down &= !1;
        let keys = mouse_keys(g);
        enqueue(g, HWND, WM_LBUTTONUP, keys, mouse_l(x, y), 0);
    }
}

/// A mouse drag with the button held, in client coordinates: only
/// an EDIT selection in progress answers, wherever the pointer has
/// got to, and the caret follows the glyphs drawn.
pub fn gui_drag(slot: usize, x: i32, y: i32) { set_active(slot);
    let g = &mut state().gui;
    if g.exists && g.visible && g.color.active && g.color.dragging != 0 {
        let channel = (g.color.dragging - 1) as usize;
        color_set_channel(g, channel, x);
        return;
    }
    if !(g.exists && g.visible)
        || g.modal.active || g.dialog.active || g.color.active || g.font.active || g.menu_open >= 0
    {
        return;
    }
    if g.dragging != 0 {
        if (WIN_BAR_HANDLE..WIN_BAR_HANDLE + 2).contains(&g.dragging) {
            let slot = MAX_CONTROLS + (g.dragging - WIN_BAR_HANDLE) as usize;
            scroll_drag(g, slot, x, y - menu_h(g), 5);
        } else if let Some(slot) = find_control(g, g.dragging) {
            if g.controls[slot].kind == GUI_SCROLLBAR {
                scroll_drag(g, slot, x, y - menu_h(g), 5);
            } else {
                track_from_x(g, slot, x, 5); // SB_THUMBTRACK
            }
        }
        return;
    }
    if g.selecting == 0 {
        gui_mouse_move(slot, x, y);
        return;
    }
    let y = y - menu_h(g);
    if let Some(slot) = find_control(g, g.selecting) {
        let at = edit_position(&g.controls[slot], x, y);
        if at != g.controls[slot].caret {
            g.controls[slot].caret = at;
            g.generation += 1;
        }
    }
}

/// Where the program window is, without copying its whole snapshot.
pub fn gui_rect(slot: usize) -> Option<(i32, i32, i32, i32)> { set_active(slot);
    let g = &state().gui;
    (g.exists && g.visible && !g.minimized).then_some((g.x, g.y, g.w, g.h))
}


/// Win+V chose a picture while a program holds the keyboard:
/// WM_PASTE to its top-level window, the message a picture
/// program answers by reading the clipboard itself, even when
/// one of its text fields has focus.  False when no program
/// window can take it (none, hidden, or a modal/dialog up), so
/// the desktop can say the picture is waiting instead.
pub fn gui_paste_message(slot: usize) -> bool { set_active(slot);
    let g = &mut state().gui;
    if !(g.exists && g.visible) || g.minimized
        || g.modal.active || g.dialog.active || g.color.active
        || g.font.active
    {
        return false;
    }
    enqueue(g, HWND, 0x0302, 0, 0, 0); // WM_PASTE
    true
}

/// `arabic` is the Arabic layout's up-to-two UTF-16 units for this
/// key, low first, or 0 in the Latin layout.  Only a Unicode window
/// or control receives them; an ANSI one gets the key and no
/// invented code-page character.
pub fn gui_key(slot: usize, key: u8, arabic: u32) { set_active(slot);
    let g = &mut state().gui;
    if !(g.exists && g.visible) {
        return;
    }
    if g.modal.active {
        g.modal.result = if !g.modal.yesno {
            if key == 10 || key == 27 { 1 } else { 0 } // Enter/Esc: IDOK
        } else {
            match key {
                b'y' | b'Y' => 6,
                b'n' | b'N' | 27 => 7,
                10 => if g.modal.default_no { 7 } else { 6 },
                _ => 0,
            }
        };
        if g.modal.result != 0 {
            serial::write(b"win32 gui: MessageBoxA answered by key, result=");
            serial::num(g.modal.result); serial::write(b"\n");
            g.generation += 1;
        }
        return;
    }
    if g.dialog.active {
        dialog_key(g, key);
        return;
    }
    if g.color.active {
        match key {
            10 => { g.color.result = 1; g.generation += 1; }
            27 => { g.color.result = 2; g.generation += 1; }
            _ => {}
        }
        return;
    }
    if g.font.active {
        match key {
            10 => { g.font.result = 1; g.generation += 1; }
            27 => { g.font.result = 2; g.generation += 1; }
            _ => {}
        }
        return;
    }
    if g.find.active && g.find.focused {
        find_key(g, key);
        return;
    }
    if context_key(g, key) {
        return;
    }
    if arabic == 0 && menu_key(g, key) {
        return;
    }
    if key == KEY_ALT_DOWN {
        // Alt+Down asks the focused toolbar's chosen button for
        // its menu, exactly as clicking its arrow does: the same
        // TBN_DROPDOWN notification, the program's own menu, and
        // the button held pressed while it is up.  A plain button,
        // a disabled or hidden one, no chosen button, or focus
        // anywhere else is a plain no-op -- never the button's
        // command and never a guessed menu.
        if let Some(slot) = find_control(g, g.focus)
            .filter(|&i| g.controls[i].kind == GUI_TOOLBAR
                && operable(&g.controls[i]))
        {
            let c = g.controls[slot];
            if c.sel >= 0 && (c.sel as usize) < gui_toolbar_count(&c) {
                let index = c.sel as usize;
                if toolbar_operable(&c, index)
                    && toolbar_is_dropdown(gui_toolbar_button(&c, index).2)
                {
                    toolbar_dropdown(g, slot, index);
                    return;
                }
            }
            serial::write(b"win32 gui: TOOLBAR Alt+Down, no drop-down chosen\n");
        }
        return;
    }
    if key == 27 {
        // Esc on a free-text box travels in the message queue
        // behind the characters already typed, so a fast typist's
        // Escape cancels the string those characters made instead
        // of arriving before them; the box's own procedure then
        // cancels the edit or closes its drop-down.  Anywhere
        // else Esc closes an open dropdown and goes no further.
        if find_control(g, g.focus).is_some_and(|i| {
            g.controls[i].kind == GUI_DTP
                && gui_dtp_appcanparse(&g.controls[i])
                && operable(&g.controls[i])
        }) {
            enqueue(g, g.focus, WM_CHAR, 27, 1, 0);
            return;
        }
        if let Some(slot) = g.controls.iter().position(|c| {
            c.used && c.kind == GUI_DTP && c.open
        }) {
            dtp_open(g, slot, false);
        } else if let Some(slot) = g.controls.iter().position(|c| {
            c.used && c.kind == GUI_COMBO && c.open
        }) {
            g.controls[slot].open = false;
            g.generation += 1;
            let c = g.controls[slot];
            let handle = control_handle(slot, c.generation);
            enqueue_command(g, c.id, 8, handle); // CBN_CLOSEUP
        }
        return;
    }
    // Tab walks the WS_TABSTOP controls in creation order, wrapping
    // round, unless a multiline edit has the keyboard -- there Tab
    // is text, as it always was here.  Shift+Tab walks the same
    // order backwards and does leave a multiline edit: it is the
    // keyboard's way back to the controls before the note.
    if (key == 9 && !find_control(g, g.focus)
        .is_some_and(|i| g.controls[i].multiline))
        || key == KEY_SHIFT_TAB
    {
        let mut order = [0usize; MAX_CONTROLS];
        let mut n = 0;
        for (i, c) in g.controls.iter().enumerate() {
            if operable(c) && c.tabstop { order[n] = i; n += 1; }
        }
        for i in 1..n {
            let mut j = i;
            while j > 0 && g.controls[order[j]].generation
                < g.controls[order[j - 1]].generation
            {
                order.swap(j, j - 1);
                j -= 1;
            }
        }
        if n > 0 {
            let here = (0..n).find(|&i| {
                control_handle(order[i], g.controls[order[i]].generation) == g.focus
            });
            let slot = order[here.map_or(
                if key == KEY_SHIFT_TAB { n - 1 } else { 0 },
                |i| if key == KEY_SHIFT_TAB {
                    (i + n - 1) % n
                } else {
                    (i + 1) % n
                },
            )];
            g.focus = control_handle(slot, g.controls[slot].generation);
            g.generation += 1;
            serial::write(if key == KEY_SHIFT_TAB {
                b"win32 gui: Shift+Tab to control id=".as_slice()
            } else {
                b"win32 gui: Tab to control id="
            });
            serial::num(g.controls[slot].id as u64);
            serial::write(b"\n");
        }
        return;
    }
    // Navigation reaches the focused window as WM_KEYDOWN with the
    // real virtual-key code and no character behind it.
    let nav = match key {
        0x81 | KEY_SHIFT_UP | KEY_CTRL_UP => 0x26,
        0x82 | KEY_SHIFT_DOWN | KEY_CTRL_DOWN => 0x28,
        0x83 | KEY_SHIFT_LEFT => 0x25, 0x84 | KEY_SHIFT_RIGHT => 0x27,
        0x85 | KEY_SHIFT_HOME | KEY_CTRL_HOME => 0x24,
        0x86 | KEY_SHIFT_END | KEY_CTRL_END => 0x23,
        0x87 | KEY_SHIFT_PAGE_UP => 0x21,
        0x88 | KEY_SHIFT_PAGE_DOWN => 0x22,
        127 => 0x2e, _ => 0,
    };
    let shift = (KEY_SHIFT_UP..=KEY_SHIFT_END).contains(&key)
        || matches!(key, KEY_SHIFT_PAGE_UP | KEY_SHIFT_PAGE_DOWN);
    let ctrl = matches!(key, KEY_CTRL_UP | KEY_CTRL_DOWN
                        | KEY_CTRL_HOME | KEY_CTRL_END);
    // Ctrl+A/C/V/X/Z/Y travel as the control characters they are, so an
    // EDIT answers them in its own procedure and a program with the
    // keyboard sees the same WM_CHAR Windows would send.
    if nav != 0 || key == KEY_CTRL_SPACE
        || matches!(key, 1 | 3 | 8 | 9 | 10 | 22 | 24 | 25 | 26)
        || (0x20..=0x7e).contains(&key)
    {
        // Keyboard goes to the focused window: the EDIT when it has
        // focus, otherwise the top-level WndProc.  SetFocus(NULL)
        // means nowhere.
        let target = if g.focus == HWND {
            HWND
        } else if find_control(g, g.focus)
            .is_some_and(|i| operable(&g.controls[i]))
        {
            g.focus
        } else {
            return;
        };
        if nav != 0 {
            // Shift is not in a WM_KEYDOWN's lParam on Windows
            // either; the edit that owns the selection is Flow's
            // own procedure, so a shifted key selects here, at the
            // moment it was pressed, and every other window still
            // gets the plain virtual key.
            if shift {
                if let Some(slot) = find_control(g, target)
                    .filter(|&i| g.controls[i].kind == GUI_EDIT)
                {
                    edit_move(&mut g.controls[slot], nav, true);
                    g.generation += 1;
                    let (a, b) = gui_selection(&g.controls[slot]);
                    serial::write(b"win32 gui: EDIT selection bytes=");
                    serial::num((b - a) as u64);
                    serial::write(b"\n");
                    return;
                }
            }
            // A list view's own procedure reads Shift/Ctrl from
            // the top of lParam, where no program ever sees them:
            // the message is the control's, not the parent's.
            let l = if find_control(g, target)
                .is_some_and(|i| g.controls[i].kind == GUI_LISTVIEW) {
                1 | (shift as u64) << 30 | (ctrl as u64) << 31
            } else { 1 };
            enqueue(g, target, WM_KEYDOWN, nav, l, 0);
            return;
        }
        if key == KEY_CTRL_SPACE {
            // Ctrl+Space: no character, the space virtual key, and
            // the Ctrl bit for a list view's own procedure.
            let l = if find_control(g, target)
                .is_some_and(|i| g.controls[i].kind == GUI_LISTVIEW) {
                1 | 1u64 << 31
            } else { 1 };
            enqueue(g, target, WM_KEYDOWN, 0x20, l, 0);
            return;
        }
        let latin = if key == 10 { 13 } else { key };
        let vk = if latin.is_ascii_lowercase() { latin - 32 }
            else if matches!(latin, 1 | 3 | 22 | 24 | 25 | 26) { latin + 64 }
            else { latin };
        let unicode = if target == HWND { g.unicode }
            else { find_control(g, target)
                .is_some_and(|i| g.controls[i].unicode) };
        let ch = if arabic != 0 {
            if unicode { arabic } else { 0 }
        } else { latin as u32 };
        enqueue(g, target, WM_KEYDOWN, vk as u64, 1, ch);
    }
}

/// The wheel over the program.  A list box or an open dropdown
/// scrolls its own rows and the file dialog its own list, a modal
/// box or an open menu swallows it, and everywhere else in the
/// client area the program itself hears WM_MOUSEWHEEL the ordinary
/// way: 120 a notch in wParam's high word (positive away from the
/// user), the buttons and MK_SHIFT/MK_CONTROL below it, and screen
/// coordinates in lParam.  True whenever the point was the
/// program's, so the desktop behind it never scrolls instead.
pub fn gui_wheel(slot: usize, x: i32, y: i32, delta: i32, steps: i32, modifiers: u8) -> bool { set_active(slot);
    let g = &mut state().gui;
    if !(g.exists && g.visible) { return false; }
    if g.modal.active || g.color.active || g.font.active || g.context_menu != 0 { return true; }
    if g.dialog.active {
        let rows = dialog_rows(dialog_rect_for(client_w_of(g), client_h_of(g)));
        let most = g.dialog.count.saturating_sub(rows);
        g.dialog.top = (g.dialog.top as i32 + delta).clamp(0, most as i32) as usize;
        g.generation += 1;
        return true;
    }
    if g.menu_open >= 0 { return true; }
    let y = y - menu_h(g);
    if g.find.active {
        let r = find_rect_for(client_w_of(g), client_h_of(g), g.find.replace);
        if inside(x, y, r.0, r.1, r.2, r.3) { return true; }
    }
    let slot = g.controls.iter().enumerate().rev().find(|(_, c)| {
        c.used && c.visible && c.enabled
            && ((matches!(c.kind, GUI_LIST | GUI_LISTVIEW | GUI_TREE)
                    && inside(x, y, c.x, c.y, c.w, c.h))
                || (c.kind == GUI_COMBO && c.open
                    && inside(x, y, c.x, c.y, c.w, gui_combo_closed_h(c) + 8 * GUI_ROW_H)))
    }).map(|(i, _)| i);
    if let Some(slot) = slot {
        let c = &mut g.controls[slot];
        let (rows, count) = if c.kind == GUI_TREE {
            (gui_tree_visible(c), gui_tree_row_count(c))
        } else if c.kind == GUI_LISTVIEW {
            (gui_table_visible(c), gui_table_rows_count(c))
        } else if c.kind == GUI_LIST { (gui_list_rows(c), gui_item_count(c)) }
        else { (8, gui_item_count(c)) };
        let most = count.saturating_sub(rows);
        c.top = (c.top as i32 + delta).clamp(0, most as i32) as usize;
        g.generation += 1;
        return true;
    }
    if steps != 0 && inside(x, y, 0, 0, client_w_of(g), client_h_of(g)) {
        let keys = mouse_keys(g)
            | if modifiers & 2 != 0 { 0x04 } else { 0 }  // MK_SHIFT
            | if modifiers & 1 != 0 { 0x08 } else { 0 }; // MK_CONTROL
        let notches = ((steps.clamp(-16, 16) * 120) as i16 as u16 as u64) << 16;
        let (sx, sy) = g.cursor;
        enqueue(g, HWND, WM_MOUSEWHEEL, notches | keys, mouse_l(sx, sy), 0);
        serial::write(b"win32 gui: WM_MOUSEWHEEL steps=");
        serial::num(steps.unsigned_abs() as u64);
        serial::write(if steps < 0 { b" down\n" } else { b" up\n" });
    }
    true
}

fn ascii(bytes: &[u8]) -> bool { bytes.iter().all(|b| (0x20..0x7f).contains(b)) }
fn word(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}
fn dword(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn destroy(gui: &mut Gui) {
    if gui.exists {
        gui.exists = false;
        gui.visible = false;
        gui.minimized = false;
        gui.minimized_by_win_m = false;
        gui.placement = PLACE_NORMAL;
        gui.zoomed = false;
        gui.painting = false;
        gui_release_internal_lists(gui);
        gui.controls = [NO_CONTROL; MAX_CONTROLS];
        gui.focus = 0;
        gui.pressed = 0;
        gui.client_down = false;
        gui.capture = false; gui.buttons_down = 0; gui.last_press = (0, 0, 0, 0);
        gui.selecting = 0; gui.dragging = 0;
        tip_clear(gui);
        edit_histories_clear();
        gui.modal = NO_MODAL;
        gui.timers = [(0, 0, 0); 4];
        gui.menu = 0;
        gui.dialog = NO_DIALOG;
        gui.find = NO_FIND_DIALOG; gui.find_pending_len = 0;
        gui.menu_open = -1;
        gui.menu_sub_open = -1;
        gui.generation += 1;
        enqueue(gui, HWND, WM_DESTROY, 0, 0, 0);
        serial::write(b"win32 gui: window destroyed, WM_DESTROY queued\n");
    }
}

/// One NUL-terminated string from the caller's own regions, empty
/// allowed, at most `out.len() - 1` bytes.  The terminator must be
/// inside the same region and inside the bound: a pointer with no
/// NUL in reach is refused, never walked.
fn user_string(process: usize, at: u64, out: &mut [u8]) -> Option<usize> {
    let (_, hi, _) = *regions(process).iter().find(|(lo, hi, _)| at >= *lo && at < *hi)?;
    let available = ((hi - at) as usize).min(out.len());
    for i in 0..available {
        let mut byte = [0u8; 1];
        if !copy_from_user(process, at + i as u64, &mut byte) {
            return None;
        }
        if byte[0] == 0 {
            return Some(i);
        }
        out[i] = byte[0];
    }
    None
}

/// CreateWindowExA for a predefined BUTTON/EDIT/STATIC child of the
/// one top-level window.  Strict on purpose: WS_CHILD, a style this
/// subset really implements, an id in the hMenu argument, a rectangle
/// wholly inside the client area, printable ASCII text, eight
/// controls at most.  Anything else is a named refusal, not a
/// half-working control.
fn create_control(process: usize, state: &mut State, a: &[u64], kind: u8,
                  wide: bool) -> u64 {
    let gui = &mut state.gui;
    if !gui.exists || a[8] != HWND {
        return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
    }
    if a[0] as u32 & !0x0040_3200 != 0 || a[11] != 0 {
        // WS_EX_CLIENTEDGE (the edit's sunken edge, drawn by Flow
        // anyway) and the right-to-left extended styles, honoured
        // as right alignment; no creation parameter, no WM_CREATE.
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    let style = a[3] as u32;
    const WS_CHILD: u32 = 0x4000_0000;
    const WS_VISIBLE: u32 = 0x1000_0000;
    // WS_CLIPSIBLINGS | WS_DISABLED | WS_BORDER | WS_TABSTOP |
    // WS_GROUP, accepted and (where they mean something) honoured.
    const COMMON: u32 = WS_CHILD | WS_VISIBLE | 0x0400_0000 | 0x0800_0000 | 0x0080_0000 | 0x0001_0000 | 0x0002_0000;
    let low = style & 0xffff;
    // WS_VSCROLL means something only on a list or a combo box.
    let common = COMMON | if matches!(kind, GUI_LIST | GUI_COMBO | GUI_LISTVIEW | GUI_TREE) { 0x0020_0000 } else { 0 };
    let style_ok = style & WS_CHILD != 0 && style & !0xffff & !common == 0 && match kind {
        // BS_PUSHBUTTON, BS_DEFPUSHBUTTON, BS_CHECKBOX,
        // BS_AUTOCHECKBOX, BS_RADIOBUTTON, BS_GROUPBOX and
        // BS_AUTORADIOBUTTON, spelled plainly: no three-state, no
        // owner-drawn, no alignment or bitmap flags are claimed.
        GUI_BUTTON => matches!(low, 0 | 1 | 2 | 3 | 4 | 7 | 9),
        GUI_EDIT => low & !0x11c6 == 0, // ES_LEFT|RIGHT|MULTILINE|AUTOVSCROLL|AUTOHSCROLL|NOHIDESEL|WANTRETURN
        // LBS_NOTIFY|SORT|HASSTRINGS|NOINTEGRALHEIGHT|DISABLENOSCROLL:
        // multiple/extended selection, owner-drawn, multicolumn,
        // no-data and no-selection lists are refused, never imitated.
        GUI_LIST => low & !0x1143 == 0,
        // CBS_DROPDOWNLIST with SORT|HASSTRINGS|NOINTEGRALHEIGHT|
        // DISABLENOSCROLL: the editable CBS_DROPDOWN and the always
        // open CBS_SIMPLE are refused by name.
        GUI_COMBO => low & 0x0003 == 3 && low & !0x0f03 == 0,
        // PBS_SMOOTH only: no vertical, marquee or themed states.
        GUI_PROGRESS => low & !0x0001 == 0,
        // Horizontal trackbar, ticks or none; no vertical,
        // selection range, fixed length or tooltips claimed.
        GUI_TRACK => low & !0x001d == 0 && low & 0x0002 == 0,
        // CCS_NORESIZE|CCS_NOPARENTALIGN only: no size grip,
        // tooltips or vertical bar claimed.
        GUI_STATUS => low & !0x000c == 0,
        // UDS_WRAP|SETBUDDYINT|ARROWKEYS|NOTHOUSANDS (Flow never
        // writes separators): no horizontal, auto-buddy or align.
        GUI_SPIN => low & !0x00a3 == 0,
        // One top row of plain tabs only: no buttons, vertical,
        // multiline, fixed width, owner-drawn or tooltip tabs.
        GUI_TAB => low == 0,
        // LVS_REPORT, optionally SINGLESEL, SHOWSELALWAYS or
        // NOSORTHEADER: icons, owner data, label editing and
        // no-header tables are refused by name.  Without
        // SINGLESEL the ordinary Ctrl/Shift multi-selection is
        // real, and check boxes arrive by extended style.
        GUI_LISTVIEW => low & 3 == 1 && low & !0x800d == 0,
        // Buttons, lines, lines at the root, no drag or tooltips,
        // show-selection-always and full-row select: label editing,
        // check boxes, track select, single expand and no-scroll
        // trees are refused by name.
        GUI_TREE => low & !0x10b7 == 0,
        // SBS_HORZ or SBS_VERT only: alignment and size-grip
        // styles are refused, never imitated.
        GUI_SCROLLBAR => low <= 1,
        // MCS_NOTODAYCIRCLE|MCS_NOTODAY only: multiple selection,
        // day states and week numbers are refused, never imitated.
        GUI_MONTHCAL => low & !0x0018 == 0,
        // CCS_TOP/BOTTOM, NORESIZE, NOPARENTALIGN and NODIVIDER,
        // with TBSTYLE_TOOLTIPS, WRAPABLE, FLAT, LIST and
        // TRANSPARENT.  No adjustable/customize, alt-drag,
        // custom erase, drop registration or vertical bar is
        // claimed.
        GUI_TOOLBAR => low & !0x9b4f == 0,
        // DTS_UPDOWN|SHOWNONE|APPCANPARSE, short/long/century
        // date or time, RIGHTALIGN.
        GUI_DTP => low & !0x003f == 0
            && matches!(low & 0x000f, 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7
                        | 9 | 11 | 12 | 13 | 14 | 15),
        _ => low <= 2,                            // SS_LEFT / CENTER / RIGHT
    };
    if !style_ok {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    // hMenu carries the control id for a child.  It must be the
    // sign-extension of one i32: 1..=65535, or -1 for a static.
    let id = a[9] as u32 as i32;
    if a[9] != id as i64 as u64
        || !((1..=65535).contains(&id)
            || ((kind == GUI_STATIC || (kind == GUI_BUTTON && low == 7)) && id == -1))
        || (id > 0 && gui.controls.iter().any(|c| c.used && c.id == id))
    {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let arg = |i: usize| a[i] as u32 as i32;
    let (mut x, mut y, mut w, mut h) = (arg(4), arg(5), arg(6), arg(7));
    let client_h = client_h_of(gui);
    if kind == GUI_TOOLBAR {
        // The ordinary toolbar creation: no rectangle, or CCS_TOP /
        // CCS_BOTTOM, docks it across the parent.  CCS_NOPARENTALIGN
        // keeps the rectangle the program really gave.
        if h == 0 { h = 52; }
        if w == 0 { w = client_w_of(gui); }
        if low & 0x0008 == 0 {
            x = 0;
            w = client_w_of(gui);
            y = if low & 3 == 3 { client_h - h } else { 0 };
        }
    }
    if x < 0 || y < 0 || w < 24 || h < 20
        || x.checked_add(w).is_none_or(|r| r > client_w_of(gui))
        || y.checked_add(h).is_none_or(|b| b > client_h)
    {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    if kind == GUI_TOOLBAR && (w < 80 || h < 36) {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    if kind == GUI_SCROLLBAR && (if low == 1 { h } else { w }) < 60 {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    if kind == GUI_DTP && (w < 120 || h < 32) {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    if kind == GUI_MONTHCAL && (w < 280 || h < 260) {
        // A month that cannot really be drawn is refused, not shrunk.
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let multiline = kind == GUI_EDIT && low & 0x0004 != 0;
    let mut text = [0u8; 2048];
    let text_len = if a[2] == 0 { 0 } else if wide {
        let bound = if multiline { 2047 } else { 127 };
        match user_wide_utf8(process, a[2], &mut text[..bound], multiline, false) {
            Ok(n) => n,
            Err(why) => return fail(state, why, 0),
        }
    } else {
        let bound = if multiline { 2048 } else { 64 };
        let Some(n) = user_string(process, a[2], &mut text[..bound]) else {
            return fail(state, ERROR_NOACCESS, 0);
        };
        let Some(n) = control_text(&mut text, n, multiline) else {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        };
        n
    };
    if matches!(kind, GUI_LIST | GUI_COMBO | GUI_PROGRESS | GUI_TRACK | GUI_SPIN | GUI_TAB | GUI_LISTVIEW | GUI_TREE | GUI_SCROLLBAR | GUI_MONTHCAL | GUI_TOOLBAR | GUI_DTP) && text_len != 0 {
        // Items arrive by message; window text is not an item.
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let Some(slot) = gui.controls.iter().position(|c| !c.used) else {
        return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
    };
    let generation = gui.next_control_generation;
    gui.next_control_generation = gui.next_control_generation.wrapping_add(1).max(1);
    edit_history_clear(slot);
    gui.controls[slot] = GuiControl {
        used: true, generation, kind, id, x, y, w, h, text, text_len,
        multiline, caret: text_len, anchor: text_len,
        visible: style & WS_VISIBLE != 0,
        centered: kind == GUI_STATIC && low == 1,
        focused: false, pressed: false,
        default: kind == GUI_BUTTON && low == 1,
        button: if matches!(kind, GUI_BUTTON | GUI_SCROLLBAR) { low as u8 } else { 0 },
        checked: false,
        enabled: style & 0x0800_0000 == 0,
        group: style & 0x0002_0000 != 0,
        tabstop: style & 0x0001_0000 != 0,
        sel: if matches!(kind, GUI_PROGRESS | GUI_TRACK | GUI_SPIN | GUI_SCROLLBAR) { 0 } else { -1 }, top: 0,
        open: kind == GUI_LISTVIEW && low & 0x0008 != 0,
        sorted: (kind == GUI_LIST && low & 0x0002 != 0)
            || (kind == GUI_COMBO && low & 0x0100 != 0)
            || (kind == GUI_LISTVIEW && low & 0x0004 != 0),
        notify: (kind == GUI_LIST && low & 0x0001 != 0)
            || (kind == GUI_LISTVIEW && low & 0x8000 == 0),
        unicode: wide,
        rtl: a[0] as u32 & 0x0040_3000 != 0
            || (kind == GUI_EDIT && low & 0x0002 != 0)
            || (kind == GUI_STATIC && low == 2),
        item_data: [0; GUI_MAX_ITEMS], lo: 0,
        hi: if kind == GUI_LISTVIEW { 0 } else if kind == GUI_TREE { 1 } else { 100 },
        line: if kind == GUI_TREE { 24 } else { 1 },
        page: if kind == GUI_SCROLLBAR { 0 } else { 10 },
        parts: if kind == GUI_STATUS { [w,0,0,0,0,0,0,0] } else { [0; 8] },
        part_count: u8::from(kind == GUI_STATUS),
        buddy: 0,
        spin_flags: if matches!(kind, GUI_SPIN | GUI_TREE) { low } else { 0 },
        tree_meta: [0; GUI_MAX_ITEMS],
    };
    if kind == GUI_MONTHCAL {
        let today = cal_today();
        let c = &mut gui.controls[slot];
        c.parts = [today.0, today.1, today.2, today.0, today.1,
                   today.0, today.1, today.2];
        c.lo = 0; c.hi = 0; c.line = 0; c.page = 1; c.spin_flags = low;
    }
    if kind == GUI_DTP {
        let now = dtp_now();
        let c = &mut gui.controls[slot];
        c.sel = 0; c.open = false;
        c.lo = 0; c.hi = 0; c.line = 0; c.page = 0;
        c.part_count = 0; c.buddy = 0; c.spin_flags = low;
        c.item_data = [0; GUI_MAX_ITEMS];
        dtp_store(c, now);
        c.parts[6] = 0; c.parts[7] = 0;
    }
    if kind == GUI_TOOLBAR {
        let c = &mut gui.controls[slot];
        c.sel = -1; c.top = 1;
        c.lo = 0; c.hi = (h - 12).clamp(28, 64);
        c.line = 0; c.page = 0;
        c.parts = [0, 4, 2, 0, 0, 0, 0, 0];
        c.part_count = 0; c.buddy = 0; c.spin_flags = low;
    }
    serial::write(b"win32 gui: CreateWindowExA ");
    serial::write(match kind { GUI_BUTTON => b"BUTTON".as_slice(), GUI_EDIT => b"EDIT",
        GUI_LIST => b"LISTBOX", GUI_COMBO => b"COMBOBOX",
        GUI_PROGRESS => b"msctls_progress32", GUI_TRACK => b"msctls_trackbar32",
        GUI_STATUS => b"msctls_statusbar32", GUI_SPIN => b"msctls_updown32",
        GUI_TAB => b"SysTabControl32", GUI_LISTVIEW => b"SysListView32",
        GUI_TREE => b"SysTreeView32", GUI_SCROLLBAR => b"SCROLLBAR",
        GUI_MONTHCAL => b"SysMonthCal32", GUI_TOOLBAR => b"ToolbarWindow32",
        GUI_DTP => b"SysDateTimePick32",
        _ => b"STATIC" });
    serial::write(b" id=");
    if id < 0 { serial::write(b"-1"); } else { serial::num(id as u64); }
    serial::write(b" '");
    if !wide { serial::write(&text[..text_len.min(63)]); }
    serial::write(b"' ");
    serial::num(w as u64); serial::write(b"x"); serial::num(h as u64);
    serial::write(b" at ");
    serial::num(x as u64); serial::write(b","); serial::num(y as u64);
    serial::write(b"\n");
    state.last_error = 0;
    control_handle(slot, generation)
}

// ---- GDI drawing, the ordinary way -------------------------------------------
// Flow's own small gdi32 over the same double-buffered client pixels
// StretchDIBits uses: solid brushes, solid/dashed/dotted/null pens,
// the stock brushes and pens, SelectObject/DeleteObject with the
// previous object handed back, MoveToEx/LineTo (the end point is not
// drawn, as on Windows), Polyline, Polygon, Ellipse, RoundRect,
// Rectangle with the selected pen and brush, FillRect/FrameRect,
// SetPixel/GetPixel, text and background colour and mode, and
// SaveDC/RestoreDC four deep.  The same code draws the paint DC,
// GetDC's window DC and a memory DC's bitmap (below), clipped to
// that surface; right and bottom
// edges are exclusive.  32 created objects a process, pen width to
// 32, polygons to 64 points, coordinates bounded so a wild program
// cannot make the kernel loop for ever.  The DC a paint starts with
// keeps Flow's glass readable (light text, transparent background,
// white brush, black pen); a Rectangle before anything is selected
// keeps the Flow accent style earlier programs were drawn with, and
// the moment a program selects its own pen or brush every shape is
// its own colours exactly.  Bitmaps and memory DCs are the section
// after the drawing calls; regions, clipping paths, arcs,
// hatch/pattern brushes, transforms and pattern ROPs do not exist
// (fonts are the section below) and are refused, never imitated.

const MAX_GDI: usize = 32;
const PS_NULL: u32 = 5;
const CLR_INVALID: u64 = 0xffff_ffff;
#[derive(Clone, Copy)]
struct GdiObject {
    used: bool,
    generation: u32,
    pen: bool,
    font: bool,
    style: u32, // pen style; brush 0/PS_NULL; a font's FONT_* flags
    width: i32, // pen width, or a font's cell height
    color: u32, // COLORREF 0x00bbggrr
}
const NO_GDI: GdiObject = GdiObject {
    used: false, generation: 0, pen: false, font: false, style: 0, width: 0, color: 0,
};
#[derive(Clone, Copy)]
struct Dc {
    pen: u64,
    brush: u64,
    font: u64, // 0: no font selected, Flow's own text
    custom: bool,
    x: i32,
    y: i32,
    text: u32,
    bk: u32,
    bk_mode: u32, // 1 transparent, 2 opaque
    bitmap: u64, // a memory DC's selected bitmap, 0 its 1x1 default
}
const fn stock_handle(id: u64) -> u64 { 0x0046_4400 + id * 4 }
const DEFAULT_DC: Dc = Dc {
    pen: stock_handle(7), brush: stock_handle(0), font: 0, custom: false,
    x: 0, y: 0, text: 0x00fc_ebe2, bk: 0x00ff_ffff, bk_mode: 1, bitmap: 0,
};
#[derive(Clone, Copy)]
struct MemDc { used: bool, generation: u32, dc: Dc, saved: [Dc; 4], saved_count: usize }
const NO_MEM_DC: MemDc = MemDc { used: false, generation: 0, dc: DEFAULT_DC,
    saved: [DEFAULT_DC; 4], saved_count: 0 };
#[derive(Clone, Copy)]
struct BitmapObject { used: bool, generation: u32, w: i32, h: i32, clipboard: bool }
const NO_BITMAP: BitmapObject = BitmapObject { used: false, generation: 0, w: 0, h: 0, clipboard: false };
const WINDOW_HDC: u64 = 0xf10e;
const DEFAULT_BITMAP: u64 = 0x0200_0f00;
fn mem_dc_handle(slot: usize, generation: u32) -> u64 {
    0x0300_0000 + ((generation as u64 & 0xffff) << 8) + (slot as u64 + 1) * 4
}
fn bitmap_handle(slot: usize, generation: u32) -> u64 {
    0x0200_0000 + ((generation as u64 & 0xffff) << 8) + (slot as u64 + 1) * 4
}
fn find_mem_dc(gui: &Gui, handle: u64) -> Option<usize> {
    gui.mem_dcs.iter().enumerate()
        .position(|(i, d)| d.used && mem_dc_handle(i, d.generation) == handle)
}
fn find_bitmap(gui: &Gui, handle: u64) -> Option<usize> {
    gui.bitmaps.iter().enumerate()
        .position(|(i, b)| b.used && bitmap_handle(i, b.generation) == handle)
}
/// (surface, width, height, memory slot, direct) for a live DC.
/// The paint DC lives only inside a paint, GetDC's DC draws the
/// window itself (the back buffer while a paint is open, so
/// EndPaint cannot flip it away, the front otherwise), and a
/// memory DC draws its selected bitmap or its 1x1 default.
fn dc_info(gui: &Gui, handle: u64) -> Option<(i32, i32, i32, i32, bool)> {
    if handle == HDC && gui.exists && gui.painting {
        Some((0, client_w_of(gui), client_h_of(gui), -1, false))
    } else if handle == WINDOW_HDC && gui.exists && gui.window_dc_open {
        Some((i32::from(!gui.painting), client_w_of(gui), client_h_of(gui), -1, true))
    } else if let Some(slot) = find_mem_dc(gui, handle) {
        let chosen = gui.mem_dcs[slot].dc.bitmap;
        if chosen == 0 {
            Some((10 + slot as i32, 1, 1, slot as i32, true))
        } else {
            let b = find_bitmap(gui, chosen)?;
            Some((2 + b as i32, gui.bitmaps[b].w, gui.bitmaps[b].h, slot as i32, true))
        }
    } else { None }
}
fn surface_pixels(surface: i32, front: usize) -> &'static mut [u32] {
    unsafe {
        match surface {
            0 => surface_slice(
                (*ptr::addr_of!(GUI_SURFACES))[active_slot()][1 - front]),
            1 => surface_slice(
                (*ptr::addr_of!(GUI_SURFACES))[active_slot()][front]),
            2..=5 => surface_slice(
                (*ptr::addr_of!(GDI_SURFACES))[active_slot()]
                    [(surface - 2) as usize]),
            _ => &mut (*ptr::addr_of_mut!(GDI_DEFAULTS))[active_slot()][(surface - 10) as usize],
        }
    }
}
fn dc_pixels(gui: &Gui) -> &'static mut [u32] {
    surface_pixels(gui.dc_surface, gui.bitmap_front)
}
/// Put one DC's own pen, brush, font, colours and SaveDC stack in
/// front of the shared drawing code for one call, then put the
/// paint DC back.  A system call runs serialised with interrupts
/// off, so no other thread can see the swap.
fn activate_dc(gui: &mut Gui, handle: u64) -> Option<i32> {
    let (surface, w, h, mem, direct) = dc_info(gui, handle)?;
    gui.dc_surface = surface; gui.dc_w = w; gui.dc_h = h;
    gui.dc_mem = mem; gui.dc_direct = direct;
    if handle == WINDOW_HDC {
        core::mem::swap(&mut gui.dc, &mut gui.window_dc);
        core::mem::swap(&mut gui.dc_saved, &mut gui.window_saved);
        core::mem::swap(&mut gui.dc_saved_count, &mut gui.window_saved_count);
        Some(-2)
    } else if mem >= 0 {
        let slot = mem as usize;
        core::mem::swap(&mut gui.dc, &mut gui.mem_dcs[slot].dc);
        core::mem::swap(&mut gui.dc_saved, &mut gui.mem_dcs[slot].saved);
        core::mem::swap(&mut gui.dc_saved_count, &mut gui.mem_dcs[slot].saved_count);
        Some(mem)
    } else { Some(-1) }
}
fn deactivate_dc(gui: &mut Gui, context: i32) {
    if gui.dc_surface == 1 { gui.generation += 1; } // the window itself changed
    if context == -2 {
        core::mem::swap(&mut gui.dc, &mut gui.window_dc);
        core::mem::swap(&mut gui.dc_saved, &mut gui.window_saved);
        core::mem::swap(&mut gui.dc_saved_count, &mut gui.window_saved_count);
    } else if context >= 0 {
        let slot = context as usize;
        core::mem::swap(&mut gui.dc, &mut gui.mem_dcs[slot].dc);
        core::mem::swap(&mut gui.dc_saved, &mut gui.mem_dcs[slot].saved);
        core::mem::swap(&mut gui.dc_saved_count, &mut gui.mem_dcs[slot].saved_count);
    }
    gui.dc_surface = -1; gui.dc_mem = -1; gui.dc_direct = false;
}
fn with_dc(state: &mut State, handle: u64, f: impl FnOnce(&mut State) -> u64)
    -> Option<u64>
{
    let context = activate_dc(&mut state.gui, handle)?;
    let result = f(state);
    deactivate_dc(&mut state.gui, context);
    Some(result)
}

fn gdi_handle(slot: usize, generation: u32) -> u64 {
    0x0046_5000 + ((generation as u64 & 0xffff) << 8) + (slot as u64 + 1) * 4
}
fn gdi_object(gui: &Gui, handle: u64) -> Option<GdiObject> {
    // Stock: WHITE/LTGRAY/GRAY/DKGRAY/BLACK/NULL brush, WHITE/BLACK/
    // NULL pen, and the stock fonts below; no palette.
    const STOCK: [(bool, u32, u32); 9] = [
        (false, 0, 0xff_ffff), (false, 0, 0xc0_c0c0), (false, 0, 0x80_8080),
        (false, 0, 0x40_4040), (false, 0, 0), (false, PS_NULL, 0),
        (true, 0, 0xff_ffff), (true, 0, 0), (true, PS_NULL, 0),
    ];
    if (stock_handle(0)..=stock_handle(8)).contains(&handle)
        && (handle - stock_handle(0)) % 4 == 0
    {
        let (pen, style, color) = STOCK[((handle - stock_handle(0)) / 4) as usize];
        return Some(GdiObject { used: true, generation: 0, pen, font: false, style, width: 1, color });
    }
    // Stock fonts: OEM/ANSI fixed, ANSI variable, system and the
    // default GUI font, in Flow's baked Noto at honest sizes.
    for (id, cell, flags) in [(10, 20, FONT_MONO), (11, 20, FONT_MONO),
                              (12, 18, 0), (13, 22, 0), (17, 18, 0)] {
        if handle == stock_handle(id) { return Some(font_object(cell, flags)); }
    }
    gui.gdi.iter().enumerate()
        .find(|(i, o)| o.used && gdi_handle(*i, o.generation) == handle)
        .map(|(_, o)| *o)
}
fn colorref_pixel(c: u32) -> u32 {
    0xff00_0000 | (c & 0xff) << 16 | (c & 0xff00) | (c >> 16 & 0xff)
}
fn pixel_colorref(p: u32) -> u64 {
    (((p >> 16) & 0xff) | (p & 0xff00) | (p & 0xff) << 16) as u64
}
fn gdi_coord(v: i32) -> bool { (-4096..=8192).contains(&v) }
fn gdi_put(pixels: &mut [u32], cw: i32, ch: i32, x: i32, y: i32, color: u32) {
    if (0..cw).contains(&x) && (0..ch).contains(&y) {
        pixels[y as usize * GUI_BITMAP_STRIDE + x as usize] = color;
    }
}
fn gdi_dash(style: u32, step: i32) -> bool {
    match style {
        0 => true,
        1 => step % 8 < 5,                       // dash
        2 => step % 4 == 0,                      // dot
        3 => step % 11 < 5 || step % 11 == 8,    // dash-dot
        4 => step % 14 < 5 || matches!(step % 14, 8 | 11),
        _ => false,
    }
}
fn gdi_stamp(pixels: &mut [u32], cw: i32, ch: i32, x: i32, y: i32, pen: GdiObject) {
    let w = pen.width.max(1);
    for dy in -(w / 2)..w - w / 2 {
        for dx in -(w / 2)..w - w / 2 {
            gdi_put(pixels, cw, ch, x + dx, y + dy, colorref_pixel(pen.color));
        }
    }
}
/// Bresenham, the kernel's own.  `end` false is LineTo's rule.
#[allow(clippy::too_many_arguments)]
fn gdi_line(pixels: &mut [u32], cw: i32, ch: i32, mut x: i32, mut y: i32,
            x1: i32, y1: i32, pen: GdiObject, end: bool) {
    if pen.style == PS_NULL { return; }
    let (dx, sx) = ((x1 - x).abs(), if x < x1 { 1 } else { -1 });
    let (dy, sy) = (-(y1 - y).abs(), if y < y1 { 1 } else { -1 });
    let mut err = dx + dy;
    let mut step = 0;
    loop {
        if (end || (x, y) != (x1, y1)) && gdi_dash(pen.style, step) {
            gdi_stamp(pixels, cw, ch, x, y, pen);
        }
        if (x, y) == (x1, y1) { break; }
        let e2 = 2 * err;
        if e2 >= dy { err += dy; x += sx; }
        if e2 <= dx { err += dx; y += sy; }
        step += 1;
    }
}
fn gdi_fill(pixels: &mut [u32], cw: i32, ch: i32, l: i32, t: i32, r: i32, b: i32,
            brush: GdiObject) {
    if brush.style == PS_NULL { return; }
    let color = colorref_pixel(brush.color);
    for y in t.max(0)..b.min(ch) {
        for x in l.max(0)..r.min(cw) {
            pixels[y as usize * GUI_BITMAP_STRIDE + x as usize] = color;
        }
    }
}
/// A filled, outlined shape from an inside test: the brush fills,
/// then every inside pixel with an outside neighbour takes the pen.
#[allow(clippy::too_many_arguments)]
fn gdi_shape(pixels: &mut [u32], cw: i32, ch: i32, l: i32, t: i32, r: i32, b: i32,
             pen: GdiObject, brush: GdiObject, inside: impl Fn(i32, i32) -> bool) {
    if brush.style != PS_NULL {
        for y in t.max(0)..b.min(ch) {
            for x in l.max(0)..r.min(cw) {
                if inside(x, y) {
                    pixels[y as usize * GUI_BITMAP_STRIDE + x as usize] =
                        colorref_pixel(brush.color);
                }
            }
        }
    }
    if pen.style == PS_NULL { return; }
    for y in t.max(0)..b.min(ch) {
        for x in l.max(0)..r.min(cw) {
            if inside(x, y)
                && (!inside(x - 1, y) || !inside(x + 1, y)
                    || !inside(x, y - 1) || !inside(x, y + 1))
            {
                gdi_stamp(pixels, cw, ch, x, y, pen);
            }
        }
    }
}

// ---- GDI fonts ----------------------------------------------------------
// A program's own fonts, the way ordinary GDI programs ask for
// them: CreateFontA/CreateFontIndirectA and the stock fonts,
// selected into the DC with SelectObject, measured with
// GetTextExtentPoint32A/GetTextMetricsA, and drawn by TextOutA and
// DrawTextA (alignment, word break, single line, calculate-rect).
// The glyphs are Flow's own baked Noto Sans (SIL OFL) -- never a
// Microsoft font -- scaled to the cell height asked for with
// bilinear sampling, semibold at weight 600 and up, monospace for
// a fixed pitch or a mono face name, and real italic shear,
// underline and strike-out.  A face name Flow does not carry maps
// to that same Noto Sans, the way a font mapper substitutes; it
// is never pretended to be the named font.  Honest bounds: ASCII
// only (no Arabic in a Windows program's paint yet), cell 6..128
// pixels, no escapement/rotation, no requested average width, no
// charset beyond ANSI/default, no TrueType loading, kerning,
// ligatures or hinting, and the DC exists during a paint only.
// A program that selects no font keeps the Flow text it always had.

const FONT_BOLD: u32 = 1;
const FONT_ITALIC: u32 = 2;
const FONT_UNDERLINE: u32 = 4;
const FONT_STRIKE: u32 = 8;
const FONT_MONO: u32 = 16;

fn font_object(cell: i32, flags: u32) -> GdiObject {
    GdiObject { used: true, generation: 0, pen: false, font: true,
                style: flags, width: cell, color: 0 }
}

/// The DC's font, or Flow's default text as a font for measuring
/// and for DrawTextA before anything is selected.
fn dc_font(gui: &Gui) -> GdiObject {
    gdi_object(gui, gui.dc.font).filter(|o| o.font)
        .unwrap_or_else(|| font_object(22, 0))
}

fn font_base(o: GdiObject) -> &'static font::Font {
    if o.style & FONT_MONO != 0 {
        &font::MONO
    } else if o.style & FONT_BOLD != 0 {
        if o.width >= 34 { &font::TITLE } else { &font::UI_BOLD }
    } else if o.width >= 40 {
        &font::DISPLAY
    } else {
        &font::UI
    }
}

fn font_scaled(o: GdiObject, v: i32) -> i32 {
    let base = font_base(o).height as i32;
    ((v * o.width + base / 2) / base).max(1)
}

fn font_width(o: GdiObject, bytes: &[u8]) -> i32 {
    let base = font_base(o);
    bytes.iter()
        .map(|&b| base.glyph(b).map_or(0, |g| font_scaled(o, g.advance as i32)))
        .sum()
}

fn font_blend(pixels: &mut [u32], cw: i32, ch: i32, clip: (i32, i32, i32, i32),
              x: i32, y: i32, color: u32, alpha: u32) {
    if alpha == 0 || !(0..cw).contains(&x) || !(0..ch).contains(&y)
        || !(clip.0..clip.2).contains(&x) || !(clip.1..clip.3).contains(&y)
    {
        return;
    }
    let at = y as usize * GUI_BITMAP_STRIDE + x as usize;
    let dst = pixels[at];
    if dst == 0 {
        // Undrawn glass has no colour to blend toward; a solid
        // enough glyph pixel is the text colour, the rest is glass.
        if alpha >= 128 { pixels[at] = color; }
        return;
    }
    let mix = |shift: u32| {
        let (s, d) = ((color >> shift) & 0xff, (dst >> shift) & 0xff);
        (d as i32 + (s as i32 - d as i32) * alpha as i32 / 255) as u32
    };
    pixels[at] = 0xff00_0000 | mix(16) << 16 | mix(8) << 8 | mix(0);
}

/// One line of the selected font into the paint bitmap, clipped to
/// `clip` and the client area.  Returns the width it measured.
#[allow(clippy::too_many_arguments)]
fn font_draw(pixels: &mut [u32], cw: i32, ch: i32, o: GdiObject,
             x: i32, y: i32, bytes: &[u8], text: u32, bk: u32, opaque: bool,
             clip: (i32, i32, i32, i32)) -> i32 {
    let cell = o.width;
    let width = font_width(o, bytes);
    if y + cell <= 0 || y >= ch || x + width <= 0 || x >= cw {
        return width; // a scrolled-away line costs its measure only
    }
    if opaque {
        for py in y..y + cell {
            for px in x..x + width {
                font_blend(pixels, cw, ch, clip, px, py, colorref_pixel(bk), 255);
            }
        }
    }
    let base = font_base(o);
    let color = colorref_pixel(text);
    let mut pen = x;
    for &b in bytes {
        let Some(g) = base.glyph(b) else { continue };
        let (gw, gh) = (g.width as i32, base.height as i32);
        let dw = font_scaled(o, gw);
        for dy in 0..cell {
            let fy = (((dy * 2 + 1) * gh * 128) / cell - 128).clamp(0, (gh - 1) * 256);
            let (y0, ty) = (fy / 256, (fy % 256) as u32);
            let shear = if o.style & FONT_ITALIC != 0 { (cell - 1 - dy) / 5 } else { 0 };
            for dx in 0..dw {
                let fx = (((dx * 2 + 1) * gw * 128) / dw - 128).clamp(0, (gw - 1) * 256);
                let (x0, tx) = (fx / 256, (fx % 256) as u32);
                let at = |gx: i32, gy: i32| {
                    base.data[g.offset as usize
                        + (gy.min(gh - 1) * gw + gx.min(gw - 1)) as usize] as u32
                };
                let top = at(x0, y0) * (256 - tx) + at(x0 + 1, y0) * tx;
                let low = at(x0, y0 + 1) * (256 - tx) + at(x0 + 1, y0 + 1) * tx;
                let alpha = (top * (256 - ty) + low * ty) / 65536;
                // Bitmaps carry 1px of left padding at their own size.
                font_blend(pixels, cw, ch, clip,
                           pen + dx - font_scaled(o, 1).min(2) + shear,
                           y + dy, color, alpha);
            }
        }
        pen += font_scaled(o, g.advance as i32);
    }
    for (flag, ly) in [(FONT_UNDERLINE, y + cell - 2), (FONT_STRIKE, y + cell / 2)] {
        if o.style & flag != 0 {
            for px in x..x + width {
                font_blend(pixels, cw, ch, clip, px, ly, color, 255);
                if cell >= 28 {
                    font_blend(pixels, cw, ch, clip, px, ly + 1, color, 255);
                }
            }
        }
    }
    if o.style & FONT_MONO != 0 && o.style & FONT_BOLD != 0 {
        // The mono face is baked in one weight, so bold is the same
        // glyphs again a pixel or two over, the way GDI simulates it.
        let mut plain = o;
        plain.style &= !FONT_BOLD;
        font_draw(pixels, cw, ch, plain, x + (cell / 32).max(1), y, bytes,
                  text, bk, false, clip);
    }
    width
}

/// CreateFontA's fourteen arguments, or LOGFONTA's same fields,
/// checked once: rotation, a requested width and a foreign charset
/// are named refusals, never silently dropped.
#[allow(clippy::too_many_arguments)]
fn make_font(state: &mut State, height: i32, width: i32, escapement: i32,
             orientation: i32, weight: i32, italic: bool, underline: bool,
             strike: bool, charset: u32, pitch_family: u32, face: &[u8]) -> u64 {
    if escapement != 0 || orientation != 0 || width != 0 || !matches!(charset, 0 | 1) {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    // Zero is the default cell; negative is the character height
    // Windows means, so the cell around it is taller.
    let cell = match height {
        0 => 22,
        h if h < 0 => (-h).saturating_mul(5) / 4,
        h => h,
    };
    if !(6..=128).contains(&cell) || !(0..=1000).contains(&weight) || !ascii(face) {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let mut lower = [0u8; 32];
    for (i, &b) in face.iter().take(32).enumerate() {
        lower[i] = b.to_ascii_lowercase();
    }
    let lower = &lower[..face.len().min(32)];
    let mono = pitch_family & 3 == 1 // FIXED_PITCH
        || [b"courier".as_slice(), b"consolas", b"mono"].iter()
            .any(|n| lower.windows(n.len()).any(|w| w == *n));
    let flags = if weight >= 600 { FONT_BOLD } else { 0 }
        | if italic { FONT_ITALIC } else { 0 }
        | if underline { FONT_UNDERLINE } else { 0 }
        | if strike { FONT_STRIKE } else { 0 }
        | if mono { FONT_MONO } else { 0 };
    let gui = &mut state.gui;
    let Some(slot) = gui.gdi.iter().position(|o| !o.used) else {
        return fail(state, 1816, 0); // quota: 32 objects
    };
    let generation = gui.next_gdi_generation;
    gui.next_gdi_generation = generation.wrapping_add(1).max(1);
    gui.gdi[slot] = GdiObject { generation, ..font_object(cell, flags) };
    state.last_error = 0;
    gdi_handle(slot, generation)
}

/// DrawTextA: the selected font in a rectangle, with the alignment
/// and wrapping ordinary programs use.  Unsupported flags are
/// refused by name; `&` before a character is a mnemonic marker
/// and is removed (its underline is not drawn), `&&` is one `&`.
fn draw_text_call(process: usize, state: &mut State, a: &[u64; 16]) -> u64 {
    let gui = &mut state.gui;
    if gui.dc_surface < 0 {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    }
    let format = a[4] as u32;
    const ALLOWED: u32 = 0x0001 | 0x0002 | 0x0004 | 0x0008 | 0x0010 | 0x0020
        | 0x0100 | 0x0200 | 0x0400 | 0x0800;
    if format & !ALLOWED != 0 || format & 3 == 3 {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    // Static, like the disk buffers: a system call runs with
    // interrupts off in one task, and no process kernel stack
    // should hold a whole page of text twice.
    static mut RAW: [u8; 16384] = [0; 16384];
    static mut TEXT: [u8; 16384] = [0; 16384];
    static mut LINES: [(usize, usize); 1024] = [(0, 0); 1024];
    let raw = unsafe { &mut *ptr::addr_of_mut!(RAW) };
    let count = a[2] as u32 as i32;
    let n = if count == -1 {
        let Some(n) = user_string(process, a[1], raw) else {
            return fail(state, ERROR_NOACCESS, 0);
        };
        n
    } else if (0..=16384).contains(&count) {
        if !copy_from_user(process, a[1], &mut raw[..count as usize]) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        count as usize
    } else {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    };
    let mut rect_raw = [0u8; 16];
    if !copy_from_user(process, a[3], &mut rect_raw) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let (l, t, r, b) = (dword(&rect_raw, 0) as i32, dword(&rect_raw, 4) as i32,
                        dword(&rect_raw, 8) as i32, dword(&rect_raw, 12) as i32);
    if ![l, t, r, b].iter().all(|&v| gdi_coord(v)) || r <= l {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    // Normalise once: CRLF/CR lines, tabs as one space, mnemonic
    // markers out; anything not printable ASCII refuses the whole.
    let text = unsafe { &mut *ptr::addr_of_mut!(TEXT) };
    let (mut read, mut len) = (0, 0);
    while read < n {
        let c = raw[read];
        read += 1;
        match c {
            b'\r' => { if read < n && raw[read] == b'\n' { read += 1; } text[len] = b'\n'; }
            b'\n' => text[len] = b'\n',
            b'\t' => text[len] = b' ',
            b'&' if format & 0x0800 == 0 => {
                if read < n && raw[read] == b'&' { read += 1; text[len] = b'&'; }
                else { continue; }
            }
            0x20..=0x7e => text[len] = c,
            _ => return fail(state, ERROR_INVALID_PARAMETER, 0),
        }
        len += 1;
    }
    let o = dc_font(gui);
    let single = format & 0x0020 != 0;
    if single {
        for c in &mut text[..len] { if *c == b'\n' { *c = b' '; } }
    }
    let lines = unsafe { &mut *ptr::addr_of_mut!(LINES) };
    let mut count_lines = 0;
    let push = |lines: &mut [(usize, usize); 1024], n: &mut usize, s: usize, e: usize| {
        if *n < lines.len() { lines[*n] = (s, e); } *n += 1;
    };
    let mut p = 0;
    loop {
        let end = text[p..len].iter().position(|&c| c == b'\n').map_or(len, |i| p + i);
        if single || format & 0x0010 == 0 || end == p {
            push(lines, &mut count_lines, p, end);
        } else {
            let mut s = p;
            while s < end {
                if s > p { while s < end && text[s] == b' ' { s += 1; } }
                if s >= end { break; }
                let mut e = s;
                while e < end && font_width(o, &text[s..=e]) <= r - l { e += 1; }
                if e == s { e = s + 1; }
                if e < end && text[e] != b' ' {
                    if let Some(sp) = text[s..e].iter().rposition(|&c| c == b' ') {
                        if sp > 0 { e = s + sp; }
                    }
                }
                push(lines, &mut count_lines, s, e);
                s = e;
            }
        }
        if end >= len { break; }
        p = end + 1;
        if p > len { break; }
        if p == len { push(lines, &mut count_lines, p, p); break; }
    }
    if count_lines > lines.len() {
        return fail(state, ERROR_INVALID_PARAMETER, 0); // over 1024 lines
    }
    let height = count_lines as i32 * o.width;
    if format & 0x0400 != 0 { // DT_CALCRECT: measure, draw nothing
        let right = if format & 0x0010 != 0 && !single { r } else {
            l + lines[..count_lines].iter()
                .map(|&(s, e)| font_width(o, &text[s..e])).max().unwrap_or(0)
        };
        let mut out = [0u8; 16];
        out[0..4].copy_from_slice(&l.to_le_bytes());
        out[4..8].copy_from_slice(&t.to_le_bytes());
        out[8..12].copy_from_slice(&right.to_le_bytes());
        out[12..16].copy_from_slice(&(t + height).to_le_bytes());
        if !copy_to_user(process, a[3], &out) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        state.last_error = 0;
        return height as u64;
    }
    gui.gdi_ops += 1;
    let (cw, ch) = (gui.dc_w, gui.dc_h);
    let (text_c, bk_c, opaque) = (gui.dc.text, gui.dc.bk, gui.dc.bk_mode == 2);
    let pixels = dc_pixels(gui);
    let clip = if format & 0x0100 != 0 { (0, 0, cw, ch) } else { (l, t, r, b) };
    let mut y = t + if format & 0x0004 != 0 { ((b - t) - height) / 2 }
        else if format & 0x0008 != 0 { (b - t) - height } else { 0 };
    for &(s, e) in &lines[..count_lines] {
        let w = font_width(o, &text[s..e]);
        let x = l + match format & 3 {
            1 => ((r - l) - w) / 2,
            2 => (r - l) - w,
            _ => 0,
        };
        font_draw(pixels, cw, ch, o, x, y, &text[s..e], text_c, bk_c, opaque, clip);
        y += o.width;
    }
    state.last_error = 0;
    height as u64
}

// ---- Arabic (and Latin) text a Windows program paints itself -----
// TextOutW, DrawTextW, GetTextExtentPoint32W and CreateFontW: the
// Unicode doors ordinary programs use, over Flow's own shaping
// (arabic.rs: connected forms, lam-alef, run-level BiDi) and its
// baked Noto Sans Arabic (SIL OFL), never a Microsoft font or table.
// A line is shaped and laid out in visual order before it is
// measured, so the width a program is told is the width drawn, and
// DT_RTLREADING makes the paragraph right-to-left.  Honest bounds:
// printable ASCII plus the Arabic letters, digits and punctuation
// Flow carries (tashkeel are dropped by the shaper rather than
// misplaced); any other script, a surrogate or a control refuses
// the whole call instead of drawing boxes.  One shaped line holds
// 160 code units (word break keeps lines inside that; a longer
// unwrapped Arabic line is refused), one DrawTextW 8,192 units and
// 1,024 lines, and Arabic lines get half a cell of extra leading
// because the script is taller than the Latin cell asked for.  The
// window, its controls and its menus stay ANSI: this is the text a
// program paints, not yet Arabic buttons or titles.

fn wide_supported(c: u16) -> bool {
    (0x20..=0x7e).contains(&c)
        || matches!(c, 0x060c | 0x061b | 0x061f | 0x0640 | 0x0670)
        || (0x0621..=0x063a).contains(&c)
        || (0x0641..=0x0652).contains(&c)
        || (0x0660..=0x0669).contains(&c)
}

fn user_wide(process: usize, at: u64, out: &mut [u16]) -> bool {
    let mut done = 0;
    while done < out.len() {
        let n = (out.len() - done).min(256);
        let mut bytes = [0u8; 512];
        if !copy_from_user(process, at + (done * 2) as u64, &mut bytes[..n * 2]) {
            return false;
        }
        for i in 0..n {
            out[done + i] = u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]);
        }
        done += n;
    }
    true
}

/// One NUL-terminated UTF-16 string, the terminator inside the same
/// region and inside the bound, never walked past either.
fn user_wide_string(process: usize, at: u64, out: &mut [u16]) -> Option<usize> {
    let (_, hi, _) = *regions(process).iter().find(|(lo, hi, _)| at >= *lo && at < *hi)?;
    let available = (((hi - at) / 2) as usize).min(out.len());
    for i in 0..available {
        let mut unit = [0u16; 1];
        if !user_wide(process, at + (i * 2) as u64, &mut unit) {
            return None;
        }
        if unit[0] == 0 {
            return Some(i);
        }
        out[i] = unit[0];
    }
    None
}

/// The Arabic face paired with this font, the Latin cell it was baked
/// beside and its baseline drop at that cell.
fn arabic_base(o: GdiObject) -> (&'static font::Font, i32, i32) {
    if o.style & FONT_BOLD != 0 && o.width >= 34 {
        (&arabic_font::AR_TITLE, 46, arabic_font::AR_TITLE_DY)
    } else if o.style & FONT_BOLD != 0 {
        (&arabic_font::AR_UI_BOLD, 22, arabic_font::AR_UI_BOLD_DY)
    } else {
        (&arabic_font::AR_UI, 22, arabic_font::AR_UI_DY)
    }
}

fn wide_glyph(o: GdiObject, cp: u16)
    -> Option<(&'static font::Font, &'static font::Glyph, i32, i32)>
{
    if cp < 128 {
        let base = font_base(o);
        base.glyph(cp as u8).map(|g| (base, g, base.height as i32, 0))
    } else {
        let (base, reference, dy) = arabic_base(o);
        arabic_font::CODEPOINTS.iter().position(|&c| c == cp)
            .and_then(|i| base.glyphs.get(i))
            .map(|g| (base, g, reference, dy))
    }
}

fn wide_scaled(o: GdiObject, reference: i32, v: i32) -> i32 {
    ((v * o.width + reference / 2) / reference).max(1)
}

/// The shaped visual glyphs of one line; plain ASCII is itself.
fn wide_width(o: GdiObject, units: &[u16], rtl: bool) -> i32 {
    let mut visual = [0u16; 192];
    let glyphs: &[u16] = if units.iter().all(|&c| c < 128) {
        units
    } else {
        let n = arabic::visual_order(units, rtl, &mut visual);
        &visual[..n]
    };
    glyphs.iter()
        .map(|&cp| wide_glyph(o, cp)
            .map_or(0, |(_, g, r, _)| wide_scaled(o, r, g.advance as i32)))
        .sum()
}


/// The glyph atlas: scaled coverage for the glyphs text drawing
/// actually uses, cached whole so a repeated letter at a repeated
/// size is a blit instead of a fresh bilinear resample.  Bounded
/// and stated: 48 entries, each at most 128x128 coverage bytes,
/// least-recently-used eviction, keyed by codepoint, cell and
/// the bold/mono face bits (italic shear and underline are
/// applied at blit time, as before).  A glyph past the bound is
/// resampled directly every time, never truncated.  The coverage
/// bytes are exactly the bilinear values the uncached path
/// computed, so cached and uncached text are pixel-identical.
#[derive(Clone, Copy)]
struct GlyphCacheEntry {
    cp: u16,
    cell: i32,
    face: u32,
    dw: i32,
    dh: i32,
    used: u64,
    cover: [u8; 128 * 128],
}
const NO_GLYPH_CACHE: GlyphCacheEntry = GlyphCacheEntry {
    cp: 0, cell: 0, face: 0, dw: 0, dh: 0, used: 0,
    cover: [0; 128 * 128],
};
static mut GLYPH_ATLAS: [GlyphCacheEntry; 48] = [NO_GLYPH_CACHE; 48];
static mut GLYPH_ATLAS_TICK: u64 = 0;
static mut GLYPH_ATLAS_HITS: u64 = 0;
static mut GLYPH_ATLAS_FILLS: u64 = 0;

fn glyph_alpha(base: &font::Font, g: &font::Glyph,
               dw: i32, dh: i32, dx: i32, ddy: i32) -> u32 {
    let (gw, gh) = (g.width as i32, base.height as i32);
    let fy = (((ddy * 2 + 1) * gh * 128) / dh - 128)
        .clamp(0, (gh - 1) * 256);
    let (y0, ty) = (fy / 256, (fy % 256) as u32);
    let fx = (((dx * 2 + 1) * gw * 128) / dw - 128)
        .clamp(0, (gw - 1) * 256);
    let (x0, tx) = (fx / 256, (fx % 256) as u32);
    let at = |gx: i32, gy: i32| {
        base.data[g.offset as usize
            + (gy.min(gh - 1) * gw + gx.min(gw - 1)) as usize] as u32
    };
    let up = at(x0, y0) * (256 - tx) + at(x0 + 1, y0) * tx;
    let low = at(x0, y0 + 1) * (256 - tx) + at(x0 + 1, y0 + 1) * tx;
    (up * (256 - ty) + low * ty) / 65536
}

/// Coverage for one glyph at this cell, from the atlas when it
/// fits the bound: (bytes row-major dw wide, dw, dh).  None past
/// the bound; the caller resamples directly then.
fn glyph_coverage(o: GdiObject, cp: u16, base: &font::Font,
                  g: &font::Glyph, reference: i32)
    -> Option<(&'static [u8], i32, i32)>
{
    let dw = wide_scaled(o, reference, g.width as i32);
    let dh = wide_scaled(o, reference, base.height as i32);
    if dw <= 0 || dh <= 0 || dw > 128 || dh > 128 {
        return None;
    }
    let face = o.style & (FONT_BOLD | FONT_MONO);
    let atlas = unsafe { &mut *ptr::addr_of_mut!(GLYPH_ATLAS) };
    let tick = unsafe { &mut *ptr::addr_of_mut!(GLYPH_ATLAS_TICK) };
    *tick += 1;
    let now = *tick;
    if let Some(entry) = atlas.iter_mut().find(|e| {
        e.cp == cp && e.cell == o.width && e.face == face
            && e.dw == dw && e.dh == dh
    }) {
        entry.used = now;
        let hits = unsafe { &mut *ptr::addr_of_mut!(GLYPH_ATLAS_HITS) };
        *hits += 1;
        if *hits == 100 {
            serial::write(b"text: glyph atlas serving repeats, hits=100 fills=");
            serial::num(unsafe { *ptr::addr_of!(GLYPH_ATLAS_FILLS) });
            serial::write(b"\n");
        }
        let cover: &'static [u8] = unsafe {
            core::slice::from_raw_parts(
                entry.cover.as_ptr(), (dw * dh) as usize)
        };
        return Some((cover, dw, dh));
    }
    // Fill the least recently used entry whole.
    let slot = atlas.iter().enumerate()
        .min_by_key(|(_, e)| e.used).map(|(i, _)| i).unwrap_or(0);
    let entry = &mut atlas[slot];
    entry.cp = cp;
    entry.cell = o.width;
    entry.face = face;
    entry.dw = dw;
    entry.dh = dh;
    entry.used = now;
    for ddy in 0..dh {
        for dx in 0..dw {
            entry.cover[(ddy * dw + dx) as usize] =
                glyph_alpha(base, g, dw, dh, dx, ddy).min(255) as u8;
        }
    }
    let fills = unsafe { &mut *ptr::addr_of_mut!(GLYPH_ATLAS_FILLS) };
    *fills += 1;
    if *fills == 1 {
        serial::write(b"text: glyph atlas first fill, 48 entries of at most 128x128\n");
    }
    let cover: &'static [u8] = unsafe {
        core::slice::from_raw_parts(
            entry.cover.as_ptr(), (dw * dh) as usize)
    };
    Some((cover, dw, dh))
}

#[allow(clippy::too_many_arguments)]
fn wide_draw(pixels: &mut [u32], cw: i32, ch: i32, o: GdiObject,
             x: i32, y: i32, units: &[u16], rtl: bool, text: u32, bk: u32,
             opaque: bool, clip: (i32, i32, i32, i32)) -> i32 {
    let cell = o.width;
    let width = wide_width(o, units, rtl);
    if y + 2 * cell <= 0 || y - cell >= ch || x + width <= 0 || x >= cw {
        return width; // a scrolled-away line costs its measure only
    }
    if opaque {
        for py in y..y + cell {
            for px in x..x + width {
                font_blend(pixels, cw, ch, clip, px, py, colorref_pixel(bk), 255);
            }
        }
    }
    let mut visual = [0u16; 192];
    let glyphs: &[u16] = if units.iter().all(|&c| c < 128) {
        units
    } else {
        let n = arabic::visual_order(units, rtl, &mut visual);
        &visual[..n]
    };
    let color = colorref_pixel(text);
    let mut pen = x;
    for &cp in glyphs {
        let Some((base, g, reference, dy)) = wide_glyph(o, cp) else { continue };
        let dw = wide_scaled(o, reference, g.width as i32);
        let dh = wide_scaled(o, reference, base.height as i32);
        let top = y + dy * cell / reference;
        let cached = glyph_coverage(o, cp, base, g, reference);
        for ddy in 0..dh {
            let shear = if o.style & FONT_ITALIC != 0 { (dh - 1 - ddy) / 5 } else { 0 };
            for dx in 0..dw {
                let alpha = match cached {
                    Some((cover, cdw, _)) =>
                        cover[(ddy * cdw + dx) as usize] as u32,
                    None => glyph_alpha(base, g, dw, dh, dx, ddy),
                };
                if alpha == 0 {
                    continue;
                }
                font_blend(pixels, cw, ch, clip,
                           pen + dx - wide_scaled(o, reference, 1).min(2) + shear,
                           top + ddy, color, alpha);
            }
        }
        pen += wide_scaled(o, reference, g.advance as i32);
    }
    for (flag, ly) in [(FONT_UNDERLINE, y + cell - 2), (FONT_STRIKE, y + cell / 2)] {
        if o.style & flag != 0 {
            for px in x..x + width {
                font_blend(pixels, cw, ch, clip, px, ly, color, 255);
                if cell >= 28 {
                    font_blend(pixels, cw, ch, clip, px, ly + 1, color, 255);
                }
            }
        }
    }
    width
}

/// DrawTextW: DrawTextA's alignment and wrapping over shaped text,
/// plus DT_RTLREADING.  Unsupported flags and scripts are refused
/// whole; nothing is drawn half way.
fn draw_text_wide_call(process: usize, state: &mut State, a: &[u64; 16]) -> u64 {
    let gui = &mut state.gui;
    if gui.dc_surface < 0 {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    }
    let format = a[4] as u32;
    const ALLOWED: u32 = 0x0001 | 0x0002 | 0x0004 | 0x0008 | 0x0010 | 0x0020
        | 0x0100 | 0x0200 | 0x0400 | 0x0800 | 0x0002_0000;
    if format & !ALLOWED != 0 || format & 3 == 3 {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    let rtl = format & 0x0002_0000 != 0;
    static mut RAW: [u16; 8192] = [0; 8192];
    static mut TEXT: [u16; 8192] = [0; 8192];
    static mut LINES: [(usize, usize); 1024] = [(0, 0); 1024];
    let raw = unsafe { &mut *ptr::addr_of_mut!(RAW) };
    let count = a[2] as u32 as i32;
    let n = if count == -1 {
        let Some(n) = user_wide_string(process, a[1], raw) else {
            return fail(state, ERROR_NOACCESS, 0);
        };
        n
    } else if (0..=8192).contains(&count) {
        if !user_wide(process, a[1], &mut raw[..count as usize]) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        count as usize
    } else {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    };
    let mut rect_raw = [0u8; 16];
    if !copy_from_user(process, a[3], &mut rect_raw) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let (l, t, r, b) = (dword(&rect_raw, 0) as i32, dword(&rect_raw, 4) as i32,
                        dword(&rect_raw, 8) as i32, dword(&rect_raw, 12) as i32);
    if ![l, t, r, b].iter().all(|&v| gdi_coord(v)) || r <= l {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let text = unsafe { &mut *ptr::addr_of_mut!(TEXT) };
    let (mut read, mut len) = (0, 0);
    while read < n {
        let c = raw[read];
        read += 1;
        match c {
            0x0d => { if read < n && raw[read] == 0x0a { read += 1; } text[len] = 0x0a; }
            0x0a => text[len] = 0x0a,
            0x09 => text[len] = 0x20,
            0x26 if format & 0x0800 == 0 => {
                if read < n && raw[read] == 0x26 { read += 1; text[len] = 0x26; }
                else { continue; }
            }
            c if wide_supported(c) => text[len] = c,
            _ => return fail(state, ERROR_INVALID_PARAMETER, 0),
        }
        len += 1;
    }
    let o = dc_font(gui);
    let single = format & 0x0020 != 0;
    if single {
        for c in &mut text[..len] { if *c == 0x0a { *c = 0x20; } }
    }
    let lines = unsafe { &mut *ptr::addr_of_mut!(LINES) };
    let mut count_lines = 0;
    let push = |lines: &mut [(usize, usize); 1024], n: &mut usize, s: usize, e: usize| {
        if *n < lines.len() { lines[*n] = (s, e); } *n += 1;
    };
    let mut p = 0;
    loop {
        let end = text[p..len].iter().position(|&c| c == 0x0a).map_or(len, |i| p + i);
        if single || format & 0x0010 == 0 || end == p {
            push(lines, &mut count_lines, p, end);
        } else {
            let mut s = p;
            while s < end {
                if s > p { while s < end && text[s] == 0x20 { s += 1; } }
                if s >= end { break; }
                let mut e = s;
                while e < end && e - s < 160
                    && wide_width(o, &text[s..=e], rtl) <= r - l { e += 1; }
                if e == s { e = s + 1; }
                if e < end && text[e] != 0x20 {
                    if let Some(sp) = text[s..e].iter().rposition(|&c| c == 0x20) {
                        if sp > 0 { e = s + sp; }
                    }
                }
                push(lines, &mut count_lines, s, e);
                s = e;
            }
        }
        if end >= len { break; }
        p = end + 1;
        if p > len { break; }
        if p == len { push(lines, &mut count_lines, p, p); break; }
    }
    if count_lines > lines.len()
        || lines[..count_lines.min(lines.len())].iter().any(|&(s, e)| {
            e - s > 160 && text[s..e].iter().any(|&c| c >= 128)
        })
    {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let line_h = if text[..len].iter().any(|&c| c >= 128) {
        o.width + o.width / 2
    } else {
        o.width
    };
    let height = count_lines as i32 * line_h;
    if format & 0x0400 != 0 {
        let right = if format & 0x0010 != 0 && !single { r } else {
            l + lines[..count_lines].iter()
                .map(|&(s, e)| wide_width(o, &text[s..e], rtl)).max().unwrap_or(0)
        };
        let mut out = [0u8; 16];
        out[0..4].copy_from_slice(&l.to_le_bytes());
        out[4..8].copy_from_slice(&t.to_le_bytes());
        out[8..12].copy_from_slice(&right.to_le_bytes());
        out[12..16].copy_from_slice(&(t + height).to_le_bytes());
        if !copy_to_user(process, a[3], &out) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        state.last_error = 0;
        return height as u64;
    }
    gui.gdi_ops += 1;
    let (cw, ch) = (gui.dc_w, gui.dc_h);
    let (text_c, bk_c, opaque) = (gui.dc.text, gui.dc.bk, gui.dc.bk_mode == 2);
    let pixels = dc_pixels(gui);
    let clip = if format & 0x0100 != 0 { (0, 0, cw, ch) } else { (l, t, r, b) };
    let mut y = t + (line_h - o.width) / 2
        + if format & 0x0004 != 0 { ((b - t) - height) / 2 }
          else if format & 0x0008 != 0 { (b - t) - height } else { 0 };
    for &(s, e) in &lines[..count_lines] {
        let w = wide_width(o, &text[s..e], rtl);
        let x = l + match format & 3 {
            1 => ((r - l) - w) / 2,
            2 => (r - l) - w,
            _ => 0,
        };
        wide_draw(pixels, cw, ch, o, x, y, &text[s..e], rtl, text_c, bk_c, opaque, clip);
        y += line_h;
    }
    state.last_error = 0;
    height as u64
}

fn gdi_call_inner(process: usize, state: &mut State, operation: u64, a: &[u64; 16]) -> u64 {
    let gui = &mut state.gui;
    let arg = |i: usize| a[i] as u32 as i32;
    // Object creation and stock objects need no DC, as on Windows.
    match operation {
        217 | 218 => { // CreateSolidBrush / CreatePen
            let (pen, style, width, color) = if operation == 217 {
                (false, 0, 1, a[0] as u32)
            } else {
                (true, a[0] as u32, arg(1), a[2] as u32)
            };
            if color > 0xff_ffff || style > PS_NULL || !(0..=32).contains(&width) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let Some(slot) = gui.gdi.iter().position(|o| !o.used) else {
                return fail(state, 1816, 0); // quota: 32 objects
            };
            let generation = gui.next_gdi_generation;
            gui.next_gdi_generation = generation.wrapping_add(1).max(1);
            gui.gdi[slot] = GdiObject {
                used: true, generation, pen, font: false, style,
                width: if width == 0 { 1 } else { width }, color,
            };
            state.last_error = 0;
            return gdi_handle(slot, generation);
        }
        240 => { // CreateFontA, fourteen arguments
            let mut face = [0u8; 32];
            let n = if a[13] == 0 { 0 } else {
                let Some(n) = user_string(process, a[13], &mut face) else {
                    return fail(state, ERROR_NOACCESS, 0);
                };
                n
            };
            return make_font(state, arg(0), arg(1), arg(2), arg(3), arg(4),
                             a[5] as u32 != 0, a[6] as u32 != 0, a[7] as u32 != 0,
                             a[8] as u32, a[12] as u32, &face[..n]);
        }
        241 => { // CreateFontIndirectA(LOGFONTA), 60 checked bytes
            let mut raw = [0u8; 60];
            if !copy_from_user(process, a[0], &mut raw) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            let face_len = raw[28..60].iter().position(|&c| c == 0).unwrap_or(32);
            let mut face = [0u8; 32];
            face[..face_len].copy_from_slice(&raw[28..28 + face_len]);
            return make_font(state, dword(&raw, 0) as i32, dword(&raw, 4) as i32,
                             dword(&raw, 8) as i32, dword(&raw, 12) as i32,
                             dword(&raw, 16) as i32, raw[20] != 0, raw[21] != 0,
                             raw[22] != 0, raw[23] as u32, raw[27] as u32,
                             &face[..face_len]);
        }
        245 => return draw_text_call(process, state, a), // DrawTextA
        249 => return draw_text_wide_call(process, state, a), // DrawTextW
        246 => { // CreateFontW: same fourteen, UTF-16 face, Arabic charset
            let mut units = [0u16; 32];
            let n = if a[13] == 0 { 0 } else {
                let Some(n) = user_wide_string(process, a[13], &mut units) else {
                    return fail(state, ERROR_NOACCESS, 0);
                };
                n
            };
            if units[..n].iter().any(|&c| c >= 128) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let mut face = [0u8; 32];
            for i in 0..n { face[i] = units[i] as u8; }
            // 178 is the Arabic charset this text really draws.
            let charset = if a[8] as u32 == 178 { 0 } else { a[8] as u32 };
            return make_font(state, arg(0), arg(1), arg(2), arg(3), arg(4),
                             a[5] as u32 != 0, a[6] as u32 != 0, a[7] as u32 != 0,
                             charset, a[12] as u32, &face[..n]);
        }
        220 => { // DeleteObject: never stock, never a selected one
            if let Some(slot) = find_bitmap(gui, a[0]) {
                if gui.bitmaps[slot].clipboard
                    || gui.mem_dcs.iter().any(|d| d.used && d.dc.bitmap == a[0]) {
                    return fail(state, ERROR_INVALID_HANDLE, 0);
                }
                gui.bitmaps[slot] = NO_BITMAP;
                release_gdi_surface(slot);
                state.last_error = 0;
                return 1;
            }
            let held = |d: &Dc| [d.pen, d.brush, d.font].contains(&a[0]);
            let selected = (gui.painting && held(&gui.dc))
                || (gui.window_dc_open && held(&gui.window_dc))
                || gui.mem_dcs.iter().any(|d| d.used && held(&d.dc));
            if gdi_object(gui, a[0]).is_none() || a[0] < 0x0046_5000
                || a[0] >= 0x0200_0000 || selected
            {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            }
            let Some(slot) = gui.gdi.iter().enumerate()
                .position(|(i, o)| o.used && gdi_handle(i, o.generation) == a[0])
            else { return fail(state, ERROR_INVALID_HANDLE, 0); };
            gui.gdi[slot] = NO_GDI;
            state.last_error = 0;
            return 1;
        }
        221 => { // GetStockObject: brushes, pens and stock fonts
            return if a[0] <= 8 || matches!(a[0], 10 | 11 | 12 | 13 | 17) {
                state.last_error = 0;
                stock_handle(a[0])
            } else {
                fail(state, ERROR_INVALID_PARAMETER, 0)
            };
        }
        _ => {}
    }
    if gui.dc_surface < 0 {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    }
    gui.gdi_ops += 1;
    let (cw, ch) = (gui.dc_w, gui.dc_h);
    let pen = gdi_object(gui, gui.dc.pen).unwrap_or(NO_GDI);
    let brush = gdi_object(gui, gui.dc.brush).unwrap_or(NO_GDI);
    let pixels = dc_pixels(gui);
    let bad = |state: &mut State| fail(state, ERROR_INVALID_PARAMETER, 0);
    match operation {
        219 => { // SelectObject -> the previous object of that kind
            if a[1] == DEFAULT_BITMAP || find_bitmap(gui, a[1]).is_some() {
                // A bitmap goes into a memory DC only, into one DC
                // at a time, as on Windows.
                if gui.dc_mem < 0
                    || gui.mem_dcs.iter().enumerate().any(|(i, d)| {
                        d.used && i as i32 != gui.dc_mem && d.dc.bitmap == a[1]
                    })
                {
                    return fail(state, ERROR_INVALID_HANDLE, 0);
                }
                let was = core::mem::replace(&mut gui.dc.bitmap,
                    if a[1] == DEFAULT_BITMAP { 0 } else { a[1] });
                state.last_error = 0;
                return if was == 0 { DEFAULT_BITMAP } else { was };
            }
            let Some(object) = gdi_object(gui, a[1]) else { return bad(state); };
            if object.font {
                // A font never makes the shapes custom: a Rectangle
                // after only a font keeps the Flow accent it had.
                let was = core::mem::replace(&mut gui.dc.font, a[1]);
                state.last_error = 0;
                return if was == 0 { stock_handle(13) } else { was };
            }
            let previous = if object.pen {
                core::mem::replace(&mut gui.dc.pen, a[1])
            } else {
                core::mem::replace(&mut gui.dc.brush, a[1])
            };
            gui.dc.custom = true;
            state.last_error = 0; previous
        }
        222 => { // MoveToEx(dc, x, y, POINT* old)
            if !gdi_coord(arg(1)) || !gdi_coord(arg(2)) { return bad(state); }
            if a[3] != 0 {
                let mut out = [0u8; 8];
                out[0..4].copy_from_slice(&gui.dc.x.to_le_bytes());
                out[4..8].copy_from_slice(&gui.dc.y.to_le_bytes());
                if !copy_to_user(process, a[3], &out) {
                    return fail(state, ERROR_NOACCESS, 0);
                }
            }
            gui.dc.x = arg(1); gui.dc.y = arg(2);
            state.last_error = 0; 1
        }
        223 => { // LineTo, end point excluded, current position moves
            if !gdi_coord(arg(1)) || !gdi_coord(arg(2)) { return bad(state); }
            gdi_line(pixels, cw, ch, gui.dc.x, gui.dc.y, arg(1), arg(2), pen, false);
            gui.dc.x = arg(1); gui.dc.y = arg(2);
            state.last_error = 0; 1
        }
        224 | 225 => { // Ellipse / RoundRect
            let (l, t, r, b) = (arg(1), arg(2), arg(3), arg(4));
            if ![l, t, r, b].iter().all(|&v| gdi_coord(v)) || r <= l || b <= t
                || (operation == 225 && (arg(5) < 0 || arg(6) < 0
                    || arg(5) > 8192 || arg(6) > 8192))
            {
                return bad(state);
            }
            let ellipse = |x: i32, y: i32, l: i32, t: i32, r: i32, b: i32| {
                let (w, h) = ((r - l) as i64, (b - t) as i64);
                let dx = 2 * x as i64 + 1 - (l + r) as i64;
                let dy = 2 * y as i64 + 1 - (t + b) as i64;
                dx * dx * h * h + dy * dy * w * w <= w * w * h * h
            };
            if operation == 224 {
                gdi_shape(pixels, cw, ch, l, t, r, b, pen, brush,
                          |x, y| ellipse(x, y, l, t, r, b));
            } else {
                let rx = (arg(5) / 2).min((r - l) / 2);
                let ry = (arg(6) / 2).min((b - t) / 2);
                gdi_shape(pixels, cw, ch, l, t, r, b, pen, brush, |x, y| {
                    if !(l..r).contains(&x) || !(t..b).contains(&y) { return false; }
                    let cx = if x < l + rx { Some(l) } else if x >= r - rx { Some(r - 2 * rx) } else { None };
                    let cy = if y < t + ry { Some(t) } else if y >= b - ry { Some(b - 2 * ry) } else { None };
                    match (cx, cy) {
                        (Some(cl), Some(ct)) if rx > 0 && ry > 0 =>
                            ellipse(x, y, cl, ct, cl + 2 * rx, ct + 2 * ry),
                        _ => true,
                    }
                });
            }
            state.last_error = 0; 1
        }
        226 | 227 => { // Polygon / Polyline, to 64 checked points
            let n = arg(2);
            if !(2..=64).contains(&n) || (operation == 226 && n < 3) { return bad(state); }
            let mut raw = [0u8; 64 * 8];
            if !copy_from_user(process, a[1], &mut raw[..n as usize * 8]) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            let mut pts = [(0i32, 0i32); 64];
            for i in 0..n as usize {
                pts[i] = (dword(&raw, i * 8) as i32, dword(&raw, i * 8 + 4) as i32);
                if !gdi_coord(pts[i].0) || !gdi_coord(pts[i].1) { return bad(state); }
            }
            let pts = &pts[..n as usize];
            if operation == 226 && brush.style != PS_NULL {
                // Even-odd, the Windows default fill rule.
                let l = pts.iter().map(|p| p.0).min().unwrap().max(0);
                let r = pts.iter().map(|p| p.0).max().unwrap().min(cw - 1);
                let t = pts.iter().map(|p| p.1).min().unwrap().max(0);
                let b = pts.iter().map(|p| p.1).max().unwrap().min(ch - 1);
                for y in t..=b {
                    for x in l..=r {
                        let mut inside = false;
                        for i in 0..pts.len() {
                            let (x0, y0) = pts[i];
                            let (x1, y1) = pts[(i + 1) % pts.len()];
                            if (y0 > y) != (y1 > y) {
                                let dy = (y1 - y0) as i64;
                                let lhs = (x - x0) as i64 * dy;
                                let rhs = (y - y0) as i64 * (x1 - x0) as i64;
                                if if dy > 0 { lhs < rhs } else { lhs > rhs } {
                                    inside = !inside;
                                }
                            }
                        }
                        if inside {
                            gdi_put(pixels, cw, ch, x, y, colorref_pixel(brush.color));
                        }
                    }
                }
            }
            let edges = if operation == 226 { pts.len() } else { pts.len() - 1 };
            for i in 0..edges {
                let (x0, y0) = pts[i];
                let (x1, y1) = pts[(i + 1) % pts.len()];
                gdi_line(pixels, cw, ch, x0, y0, x1, y1, pen, true);
            }
            state.last_error = 0; 1
        }
        228 => { // SetPixel -> previous colour, CLR_INVALID outside
            let (x, y, color) = (arg(1), arg(2), a[3] as u32);
            if color > 0xff_ffff { return bad(state); }
            if !(0..cw).contains(&x) || !(0..ch).contains(&y) { return CLR_INVALID; }
            let at = y as usize * GUI_BITMAP_STRIDE + x as usize;
            let was = pixels[at];
            pixels[at] = colorref_pixel(color);
            state.last_error = 0;
            if was == 0 { CLR_INVALID } else { pixel_colorref(was) }
        }
        229 => { // GetPixel; an undrawn glass pixel has no GDI colour
            let (x, y) = (arg(1), arg(2));
            if !(0..cw).contains(&x) || !(0..ch).contains(&y) { return CLR_INVALID; }
            let p = pixels[y as usize * GUI_BITMAP_STRIDE + x as usize];
            state.last_error = 0;
            if p == 0 { CLR_INVALID } else { pixel_colorref(p) }
        }
        230 | 232 => { // SetTextColor / SetBkColor -> the old colour
            if a[1] as u32 > 0xff_ffff { return CLR_INVALID; }
            let was = if operation == 230 {
                core::mem::replace(&mut gui.dc.text, a[1] as u32)
            } else {
                core::mem::replace(&mut gui.dc.bk, a[1] as u32)
            };
            state.last_error = 0; was as u64
        }
        231 => { state.last_error = 0; gui.dc.text as u64 }
        233 => { state.last_error = 0; gui.dc.bk as u64 }
        234 => { // SetBkMode(1 transparent, 2 opaque) -> the old mode
            if !matches!(a[1] as u32, 1 | 2) { return bad(state); }
            state.last_error = 0;
            core::mem::replace(&mut gui.dc.bk_mode, a[1] as u32) as u64
        }
        235 | 236 => { // FillRect / FrameRect (user32), a checked RECT
            let mut raw = [0u8; 16];
            if !copy_from_user(process, a[1], &mut raw) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            let (l, t, r, b) = (dword(&raw, 0) as i32, dword(&raw, 4) as i32,
                                dword(&raw, 8) as i32, dword(&raw, 12) as i32);
            let Some(object) = gdi_object(gui, a[2]).filter(|o| !o.pen && !o.font)
            else { return bad(state); };
            if ![l, t, r, b].iter().all(|&v| gdi_coord(v)) { return bad(state); }
            if operation == 235 {
                gdi_fill(pixels, cw, ch, l, t, r, b, object);
            } else if r > l && b > t && object.style != PS_NULL {
                let c = colorref_pixel(object.color);
                for x in l..r { gdi_put(pixels, cw, ch, x, t, c); gdi_put(pixels, cw, ch, x, b - 1, c); }
                for y in t..b { gdi_put(pixels, cw, ch, l, y, c); gdi_put(pixels, cw, ch, r - 1, y, c); }
            }
            state.last_error = 0; 1
        }
        237 => { // GetCurrentPositionEx
            let mut out = [0u8; 8];
            out[0..4].copy_from_slice(&gui.dc.x.to_le_bytes());
            out[4..8].copy_from_slice(&gui.dc.y.to_le_bytes());
            if !copy_to_user(process, a[1], &out) { return fail(state, ERROR_NOACCESS, 0); }
            state.last_error = 0; 1
        }
        238 => { // SaveDC, four deep
            if gui.dc_saved_count >= 4 { return bad(state); }
            gui.dc_saved[gui.dc_saved_count] = gui.dc;
            gui.dc_saved_count += 1;
            state.last_error = 0; gui.dc_saved_count as u64
        }
        239 => { // RestoreDC(-1 or the level SaveDC handed back)
            let level = if arg(1) == -1 { gui.dc_saved_count as i32 } else { arg(1) };
            if level < 1 || level as usize > gui.dc_saved_count { return bad(state); }
            gui.dc = gui.dc_saved[level as usize - 1];
            gui.dc_saved_count = level as usize - 1;
            state.last_error = 0; 1
        }
        242 => { // GetTextExtentPoint32A(dc, text, count, SIZE*)
            let n = arg(2);
            if !(0..=512).contains(&n) { return bad(state); }
            let mut bytes = [0u8; 512];
            if !copy_from_user(process, a[1], &mut bytes[..n as usize])
                || !ascii(&bytes[..n as usize])
            {
                return fail(state, ERROR_NOACCESS, 0);
            }
            let o = dc_font(gui);
            let mut out = [0u8; 8];
            out[0..4].copy_from_slice(&font_width(o, &bytes[..n as usize]).to_le_bytes());
            out[4..8].copy_from_slice(&o.width.to_le_bytes());
            if !copy_to_user(process, a[3], &out) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            state.last_error = 0; 1
        }
        243 => { // GetTextMetricsA, TEXTMETRICA from the real glyphs
            let o = dc_font(gui);
            let base = font_base(o);
            let widths: [i32; 95] = core::array::from_fn(|i| {
                base.glyph(32 + i as u8).map_or(0, |g| font_scaled(o, g.advance as i32))
            });
            let mut out = [0u8; 53];
            let ascent = o.width * 4 / 5;
            let longs = [o.width, ascent, o.width - ascent, o.width / 5, 0,
                         font_width(o, b"x"), *widths.iter().max().unwrap_or(&0),
                         if o.style & FONT_BOLD != 0 { 700 } else { 400 },
                         0, 96, 96];
            for (i, v) in longs.iter().enumerate() {
                out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
            out[44..48].copy_from_slice(&[32, 126, b'?', b' ']);
            out[48] = (o.style & FONT_ITALIC != 0) as u8;
            out[49] = (o.style & FONT_UNDERLINE != 0) as u8;
            out[50] = (o.style & FONT_STRIKE != 0) as u8;
            out[51] = if o.style & FONT_MONO != 0 { 1 } else { 2 };
            out[52] = 0; // ANSI_CHARSET, the only one drawn
            if !copy_to_user(process, a[1], &out) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            state.last_error = 0; 1
        }
        244 => { // GetTextFaceA: the font really drawn, named honestly
            let name: &[u8] = if dc_font(gui).style & FONT_MONO != 0 {
                b"Noto Sans Mono"
            } else {
                b"Noto Sans"
            };
            let room = arg(1);
            if room < 0 { return bad(state); }
            if a[2] != 0 && room > 0 {
                let n = name.len().min(room as usize - 1);
                let mut out = [0u8; 32];
                out[..n].copy_from_slice(&name[..n]);
                if !copy_to_user(process, a[2], &out[..n + 1]) {
                    return fail(state, ERROR_NOACCESS, 0);
                }
                state.last_error = 0;
                return (n + 1) as u64;
            }
            state.last_error = 0; (name.len() + 1) as u64
        }
        247 => { // TextOutW: one shaped line, Latin paragraph order
            let (x, y, n) = (arg(1), arg(2), arg(4));
            if !(0..=160).contains(&n) || !gdi_coord(x) || !gdi_coord(y) {
                return bad(state);
            }
            let mut units = [0u16; 160];
            if !user_wide(process, a[3], &mut units[..n as usize]) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            if units[..n as usize].iter().any(|&c| !wide_supported(c)) {
                return bad(state);
            }
            let o = dc_font(gui);
            let (text_c, bk_c, opaque) = (gui.dc.text, gui.dc.bk, gui.dc.bk_mode == 2);
            wide_draw(pixels, cw, ch, o, x, y, &units[..n as usize], false,
                      text_c, bk_c, opaque, (0, 0, cw, ch));
            state.last_error = 0; 1
        }
        248 => { // GetTextExtentPoint32W(dc, text, count, SIZE*)
            let n = arg(2);
            if !(0..=160).contains(&n) { return bad(state); }
            let mut units = [0u16; 160];
            if !user_wide(process, a[1], &mut units[..n as usize]) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            if units[..n as usize].iter().any(|&c| !wide_supported(c)) {
                return bad(state);
            }
            let o = dc_font(gui);
            let mut out = [0u8; 8];
            out[0..4].copy_from_slice(
                &wide_width(o, &units[..n as usize], false).to_le_bytes());
            out[4..8].copy_from_slice(&o.width.to_le_bytes());
            if !copy_to_user(process, a[3], &out) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            state.last_error = 0; 1
        }
        _ => bad(state),
    }
}

// ---- bitmaps and memory DCs --------------------------------------------------
// The off-screen half of ordinary GDI, Flow's own: GetDC for the
// window itself, CreateCompatibleDC (four, each with its own pen,
// brush, font, colours, SaveDC stack and real 1x1 default bitmap),
// CreateCompatibleBitmap and 32-bit CreateBitmap (four 32-bit
// surfaces to a full client area, cleared black), SelectObject of
// a bitmap into one memory DC at a time, DeleteDC/DeleteObject,
// BitBlt and StretchBlt (nearest) and PatBlt with the source and
// destination raster operations named below, GetObjectA,
// GetObjectType, GetCurrentObject, GetDeviceCaps, and checked
// GetDIBits/SetDIBits for uncompressed 24/32-bit DIBs, so a canvas
// can be saved as a BMP and read back.  A paint is then one row
// copy of a picture already drawn, not the drawing done again.
// Honest bounds: no DIB sections (kernel pixels are never mapped
// into ring 3), palettes, monochrome or compressed bitmaps,
// pattern brushes or pattern raster operations beyond PatBlt's
// solid brush, icons, regions or a screen DC, and a bitmap being
// read or written as a DIB must be deselected, as on Windows.

const ROP_BLACKNESS: u32 = 0x0000_0042;
const ROP_NOTSRCCOPY: u32 = 0x0033_0008;
const ROP_SRCAND: u32 = 0x0088_00c6;
const ROP_SRCINVERT: u32 = 0x0066_0046;
const ROP_SRCPAINT: u32 = 0x00ee_0086;
const ROP_SRCCOPY: u32 = 0x00cc_0020;
const ROP_DSTINVERT: u32 = 0x0055_0009;
const ROP_WHITENESS: u32 = 0x00ff_0062;
const ROP_PATCOPY: u32 = 0x00f0_0021;
const ROP_PATINVERT: u32 = 0x005a_0049;

fn rop_pixel(rop: u32, src: u32, dst: u32) -> Option<u32> {
    let src = if src == 0 { 0xff00_0000 } else { src };
    let dst = if dst == 0 { 0xff00_0000 } else { dst };
    Some(0xff00_0000 | match rop {
        ROP_SRCCOPY | ROP_PATCOPY => src & 0xff_ffff,
        ROP_SRCAND => src & dst & 0xff_ffff,
        ROP_SRCPAINT => (src | dst) & 0xff_ffff,
        ROP_SRCINVERT | ROP_PATINVERT => (src ^ dst) & 0xff_ffff,
        ROP_NOTSRCCOPY => !src & 0xff_ffff,
        ROP_DSTINVERT => !dst & 0xff_ffff,
        ROP_BLACKNESS => 0,
        ROP_WHITENESS => 0xff_ffff,
        _ => return None,
    })
}

fn make_bitmap(state: &mut State, w: i32, h: i32) -> Option<(usize, u64)> {
    if !(1..=GUI_BITMAP_STRIDE as i32).contains(&w)
        || !(1..=GUI_BITMAP_H as i32).contains(&h) { return None; }
    let gui = &mut state.gui;
    let slot = gui.bitmaps.iter().position(|b| !b.used)?;
    if !claim_gdi_surface(slot) { return None; }
    let generation = gui.next_bitmap_generation;
    gui.next_bitmap_generation = generation.wrapping_add(1).max(1);
    gui.bitmaps[slot] = BitmapObject { used: true, generation, w, h, clipboard: false };
    let pixels = surface_pixels(2 + slot as i32, gui.bitmap_front);
    for y in 0..h as usize {
        pixels[y * GUI_BITMAP_STRIDE..y * GUI_BITMAP_STRIDE + w as usize]
            .fill(0xff00_0000);
    }
    Some((slot, bitmap_handle(slot, generation)))
}

/// BitBlt/StretchBlt over a snapshot of the source rectangle, so a
/// canvas blitted onto itself reads the picture as it was.  A plain
/// copy moves whole rows at once.
#[allow(clippy::too_many_arguments)]
fn blit(state: &mut State, dest: (i32, i32, i32), dx: i32, dy: i32,
        dw: i32, dh: i32, source: (i32, i32, i32), sx: i32, sy: i32,
        sw: i32, sh: i32, rop: u32, stretch: bool) -> u64 {
    if rop_pixel(rop, 0, 0).is_none()
        || matches!(rop, ROP_PATCOPY | ROP_PATINVERT)
        || ![dx, dy, sx, sy].iter().all(|&v| gdi_coord(v))
        || dw == 0 || dh == 0 || sw <= 0 || sh <= 0
        || dw.abs() > 8192 || dh.abs() > 8192 || sw > 8192 || sh > 8192
        || (!stretch && (dw < 0 || dh < 0))
    {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let front = state.gui.bitmap_front;
    let snapshot = surface_slice(unsafe { *ptr::addr_of!(BLIT_SNAPSHOT) });
    if !matches!(rop, ROP_BLACKNESS | ROP_WHITENESS | ROP_DSTINVERT) {
        let from = surface_pixels(source.0, front);
        for y in sy.max(0)..(sy + sh).min(source.2) {
            let (l, r) = (sx.max(0), (sx + sw).min(source.1));
            if l >= r { continue; }
            let row = y as usize * GUI_BITMAP_STRIDE;
            snapshot[row + l as usize..row + r as usize]
                .copy_from_slice(&from[row + l as usize..row + r as usize]);
            for p in &mut snapshot[row + l as usize..row + r as usize] {
                if *p == 0 { *p = 0xff00_0000; }
            }
        }
    }
    let pixels = surface_pixels(dest.0, front);
    let (x0, y0) = (if dw < 0 { dx + dw } else { dx }, if dh < 0 { dy + dh } else { dy });
    let (aw, ah) = (dw.abs(), dh.abs());
    if !stretch && rop == ROP_SRCCOPY {
        for y in y0.max(0)..(y0 + ah).min(dest.2) {
            let v = sy + (y - y0);
            if !(0..source.2).contains(&v) { continue; }
            let l = x0.max(0).max(x0 + (0 - sx));
            let r = (x0 + aw).min(dest.1).min(x0 + (source.1 - sx));
            if l >= r { continue; }
            let (drow, srow) = (y as usize * GUI_BITMAP_STRIDE,
                                v as usize * GUI_BITMAP_STRIDE);
            let at = (sx + (l - x0)) as usize;
            pixels[drow + l as usize..drow + r as usize]
                .copy_from_slice(&snapshot[srow + at..srow + at + (r - l) as usize]);
        }
    } else {
        for y in y0.max(0)..(y0 + ah).min(dest.2) {
            let mut v = y - y0;
            if dh < 0 { v = ah - 1 - v; }
            let sv = sy + (v as i64 * sh as i64 / ah as i64) as i32;
            for x in x0.max(0)..(x0 + aw).min(dest.1) {
                let mut u = x - x0;
                if dw < 0 { u = aw - 1 - u; }
                let su = sx + (u as i64 * sw as i64 / aw as i64) as i32;
                if !matches!(rop, ROP_BLACKNESS | ROP_WHITENESS | ROP_DSTINVERT)
                    && (!(0..source.1).contains(&su) || !(0..source.2).contains(&sv))
                { continue; }
                let src = if (0..source.1).contains(&su) && (0..source.2).contains(&sv) {
                    snapshot[sv as usize * GUI_BITMAP_STRIDE + su as usize]
                } else { 0 };
                let at = y as usize * GUI_BITMAP_STRIDE + x as usize;
                pixels[at] = rop_pixel(rop, src, pixels[at]).unwrap();
            }
        }
    }
    if dest.0 == 1 { state.gui.generation += 1; }
    state.last_error = 0;
    1
}

fn bitmap_call(process: usize, state: &mut State, operation: u64, a: &[u64; 16]) -> u64 {
    let arg = |i: usize| a[i] as u32 as i32;
    match operation {
        282 => { // GetDC(the one window); a screen DC does not exist
            let gui = &mut state.gui;
            if a[0] != HWND || !gui.exists {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            if !gui.window_dc_open {
                gui.window_dc = DEFAULT_DC; gui.window_saved_count = 0;
                gui.window_dc_open = true;
            }
            state.last_error = 0; WINDOW_HDC
        }
        283 => { // ReleaseDC(hwnd, dc)
            let gui = &mut state.gui;
            if a[0] != HWND || a[1] != WINDOW_HDC || !gui.window_dc_open {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            }
            gui.window_dc_open = false;
            state.last_error = 0; 1
        }
        284 => { // CreateCompatibleDC(dc or NULL)
            if a[0] != 0 && dc_info(&state.gui, a[0]).is_none() {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            }
            let gui = &mut state.gui;
            let Some(slot) = gui.mem_dcs.iter().position(|d| !d.used) else {
                return fail(state, 1816, 0); // quota: four memory DCs
            };
            let generation = gui.next_mem_generation;
            gui.next_mem_generation = generation.wrapping_add(1).max(1);
            gui.mem_dcs[slot] = MemDc { used: true, generation, ..NO_MEM_DC };
            surface_pixels(10 + slot as i32, gui.bitmap_front)[0] = 0xff00_0000;
            state.last_error = 0; mem_dc_handle(slot, generation)
        }
        285 => { // DeleteDC: a memory DC only
            let Some(slot) = find_mem_dc(&state.gui, a[0]) else {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            };
            state.gui.mem_dcs[slot] = NO_MEM_DC;
            state.last_error = 0; 1
        }
        286 => { // CreateCompatibleBitmap(dc, w, h), 32-bit, black
            if dc_info(&state.gui, a[0]).is_none() {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            }
            match make_bitmap(state, arg(1), arg(2)) {
                Some((_, handle)) => { state.last_error = 0; handle }
                None => fail(state, ERROR_INVALID_PARAMETER, 0),
            }
        }
        287 | 288 => { // BitBlt / StretchBlt
            let (Some(d), Some(s)) = (dc_info(&state.gui, a[0]),
                dc_info(&state.gui, if operation == 287 { a[5] } else { a[5] }))
            else { return fail(state, ERROR_INVALID_HANDLE, 0); };
            if operation == 287 {
                blit(state, (d.0, d.1, d.2), arg(1), arg(2), arg(3), arg(4),
                     (s.0, s.1, s.2), arg(6), arg(7), arg(3), arg(4),
                     a[8] as u32, false)
            } else {
                blit(state, (d.0, d.1, d.2), arg(1), arg(2), arg(3), arg(4),
                     (s.0, s.1, s.2), arg(6), arg(7), arg(8), arg(9),
                     a[10] as u32, true)
            }
        }
        289 => { // PatBlt(dc, x, y, w, h, rop), the solid brush
            let Some(d) = dc_info(&state.gui, a[0]) else {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            };
            let rop = a[5] as u32;
            if !matches!(rop, ROP_PATCOPY | ROP_PATINVERT | ROP_BLACKNESS
                              | ROP_WHITENESS | ROP_DSTINVERT)
                || arg(3) <= 0 || arg(4) <= 0 || arg(3) > 8192 || arg(4) > 8192
                || !gdi_coord(arg(1)) || !gdi_coord(arg(2))
            {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            with_dc(state, a[0], |state| {
                let brush = gdi_object(&state.gui, state.gui.dc.brush).unwrap_or(NO_GDI);
                if brush.style == PS_NULL && matches!(rop, ROP_PATCOPY | ROP_PATINVERT) {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                }
                let color = colorref_pixel(brush.color);
                let pixels = surface_pixels(d.0, state.gui.bitmap_front);
                for y in arg(2).max(0)..(arg(2) + arg(4)).min(d.2) {
                    for x in arg(1).max(0)..(arg(1) + arg(3)).min(d.1) {
                        let at = y as usize * GUI_BITMAP_STRIDE + x as usize;
                        pixels[at] = rop_pixel(rop, color, pixels[at]).unwrap();
                    }
                }
                state.last_error = 0; 1
            }).unwrap_or(0)
        }
        290 => { // GetObjectA(bitmap, size, BITMAP*)
            let (w, h) = if a[0] == DEFAULT_BITMAP { (1, 1) }
                else if let Some(slot) = find_bitmap(&state.gui, a[0]) {
                    (state.gui.bitmaps[slot].w, state.gui.bitmaps[slot].h)
                } else { return fail(state, ERROR_INVALID_HANDLE, 0); };
            if a[2] == 0 { state.last_error = 0; return 32; }
            let n = (arg(1).max(0) as usize).min(32);
            if n == 0 { return fail(state, ERROR_INVALID_PARAMETER, 0); }
            let mut out = [0u8; 32];
            for (i, v) in [0, w, h, w * 4].iter().enumerate() {
                out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
            out[16..18].copy_from_slice(&1u16.to_le_bytes());
            out[18..20].copy_from_slice(&32u16.to_le_bytes());
            if !copy_to_user(process, a[2], &out[..n]) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            state.last_error = 0; n as u64
        }
        291 => { // GetObjectType
            let gui = &state.gui;
            let kind = if a[0] == DEFAULT_BITMAP || find_bitmap(gui, a[0]).is_some() { 7 }
                else if find_mem_dc(gui, a[0]).is_some() { 10 }
                else if matches!(a[0], HDC | WINDOW_HDC) { 3 }
                else if let Some(o) = gdi_object(gui, a[0]) {
                    if o.font { 6 } else if o.pen { 1 } else { 2 }
                } else { 0 };
            if kind == 0 { fail(state, ERROR_INVALID_HANDLE, 0) }
            else { state.last_error = 0; kind }
        }
        292 | 293 => dibits(process, state, operation == 292, a),
        294 => { // GetCurrentObject(dc, OBJ_PEN/BRUSH/FONT/BITMAP)
            match with_dc(state, a[0], |state| {
                let gui = &state.gui;
                let handle = match a[1] as u32 {
                    1 => gui.dc.pen,
                    2 => gui.dc.brush,
                    6 => if gui.dc.font == 0 { stock_handle(13) } else { gui.dc.font },
                    7 if gui.dc_mem >= 0 => {
                        if gui.dc.bitmap == 0 { DEFAULT_BITMAP } else { gui.dc.bitmap }
                    }
                    _ => 0,
                };
                if handle == 0 { fail(state, ERROR_INVALID_PARAMETER, 0) }
                else { state.last_error = 0; handle }
            }) {
                Some(v) => v,
                None => fail(state, ERROR_INVALID_HANDLE, 0),
            }
        }
        295 => { // CreateBitmap(w, h, 1, 32, bits or NULL)
            if arg(2) != 1 || arg(3) != 32 {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            let (w, h) = (arg(0), arg(1));
            let total = (w.max(0) as usize).saturating_mul(h.max(0) as usize) * 4;
            if a[4] != 0 && !user_range(process, a[4], total as u64) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            let Some((slot, handle)) = make_bitmap(state, w, h) else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            if a[4] != 0 {
                let pixels = surface_pixels(2 + slot as i32, state.gui.bitmap_front);
                with_user_access(|| {
                    let bits = unsafe {
                        core::slice::from_raw_parts(a[4] as *const u8, total) };
                    for y in 0..h as usize {
                        for x in 0..w as usize {
                            let at = (y * w as usize + x) * 4;
                            pixels[y * GUI_BITMAP_STRIDE + x] = 0xff00_0000
                                | (bits[at + 2] as u32) << 16
                                | (bits[at + 1] as u32) << 8 | bits[at] as u32;
                        }
                    }
                });
            }
            state.last_error = 0; handle
        }
        296 => { // GetDeviceCaps, the surface's own facts
            let Some(d) = dc_info(&state.gui, a[0]) else {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            };
            let v = match arg(1) {
                8 => d.1, 10 => d.2, 12 => 32, 14 => 1, 24 => -1,
                38 => 2177, 88 | 90 => 96, 2 => 2, _ => return fail(state, ERROR_NOT_SUPPORTED, 0),
            };
            state.last_error = 0; v as u32 as u64
        }
        _ => fail(state, ERROR_INVALID_PARAMETER, 0),
    }
}

/// GetDIBits/SetDIBits: uncompressed 24/32-bit BI_RGB, top-down or
/// bottom-up, whole ranges proved in the caller's memory first.
fn dibits(process: usize, state: &mut State, get: bool, a: &[u64; 16]) -> u64 {
    let arg = |i: usize| a[i] as u32 as i32;
    if dc_info(&state.gui, a[0]).is_none() || a[6] as u32 != 0 {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    }
    let Some(slot) = find_bitmap(&state.gui, a[1]) else {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    };
    if state.gui.mem_dcs.iter().any(|d| d.used && d.dc.bitmap == a[1])
        || (!get && state.gui.bitmaps[slot].clipboard)
    {
        return fail(state, ERROR_INVALID_HANDLE, 0); // deselect; never write the clipboard
    }
    let (bw, bh) = (state.gui.bitmaps[slot].w, state.gui.bitmaps[slot].h);
    let mut info = [0u8; 40];
    if !copy_from_user(process, a[5], &mut info) || dword(&info, 0) != 40 {
        return fail(state, ERROR_NOACCESS, 0);
    }
    if get && a[4] == 0 { // describe the bitmap, as Windows does
        let bpp = u16::from_le_bytes(info[14..16].try_into().unwrap());
        let bpp = if bpp == 0 { 32 } else { bpp };
        if !matches!(bpp, 24 | 32) { return fail(state, ERROR_NOT_SUPPORTED, 0); }
        info = [0; 40];
        info[0..4].copy_from_slice(&40u32.to_le_bytes());
        info[4..8].copy_from_slice(&bw.to_le_bytes());
        info[8..12].copy_from_slice(&bh.to_le_bytes());
        info[12..14].copy_from_slice(&1u16.to_le_bytes());
        info[14..16].copy_from_slice(&bpp.to_le_bytes());
        let stride = ((bw * bpp as i32 + 31) / 32 * 4) as u32;
        info[20..24].copy_from_slice(&(stride * bh as u32).to_le_bytes());
        if !copy_to_user(process, a[5], &info) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        state.last_error = 0;
        return bh as u64;
    }
    let (width, height) = (dword(&info, 4) as i32, dword(&info, 8) as i32);
    let planes = u16::from_le_bytes(info[12..14].try_into().unwrap());
    let bpp = u16::from_le_bytes(info[14..16].try_into().unwrap()) as i32;
    let (start, lines) = (arg(2), arg(3));
    if width != bw || height.abs() != bh || planes != 1
        || !matches!(bpp, 24 | 32) || dword(&info, 16) != 0
        || start < 0 || lines <= 0 || start + lines > bh || a[4] == 0
    {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let stride = ((bw * bpp + 31) / 32 * 4) as usize;
    if !user_range(process, a[4], (stride * lines as usize) as u64) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    static mut ROW: [u8; GUI_BITMAP_STRIDE * 4] = [0; GUI_BITMAP_STRIDE * 4];
    let row = unsafe { &mut *ptr::addr_of_mut!(ROW) };
    let pixels = surface_pixels(2 + slot as i32, state.gui.bitmap_front);
    for i in 0..lines {
        // Scan line 0 is the bottom of a bottom-up DIB, the top of
        // a top-down one; the buffer holds the lines in that order.
        let y = if height < 0 { start + i } else { bh - 1 - (start + i) };
        if get {
            row[..stride].fill(0);
            for x in 0..bw as usize {
                let p = pixels[y as usize * GUI_BITMAP_STRIDE + x];
                let at = x * (bpp as usize / 8);
                row[at] = p as u8; row[at + 1] = (p >> 8) as u8;
                row[at + 2] = (p >> 16) as u8;
            }
            if !copy_to_user(process, a[4] + (i as usize * stride) as u64, &row[..stride]) {
                return fail(state, ERROR_NOACCESS, 0);
            }
        } else {
            if !copy_from_user(process, a[4] + (i as usize * stride) as u64,
                               &mut row[..stride]) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            for x in 0..bw as usize {
                let at = x * (bpp as usize / 8);
                pixels[y as usize * GUI_BITMAP_STRIDE + x] = 0xff00_0000
                    | (row[at + 2] as u32) << 16 | (row[at + 1] as u32) << 8
                    | row[at] as u32;
            }
        }
    }
    state.last_error = 0;
    lines as u64
}

fn gdi_call(process: usize, state: &mut State, operation: u64, a: &[u64; 16]) -> u64 {
    if (282..=296).contains(&operation) {
        return bitmap_call(process, state, operation, a);
    }
    if matches!(operation, 217 | 218 | 220 | 221 | 240 | 241 | 246) {
        return gdi_call_inner(process, state, operation, a);
    }
    match with_dc(state, a[0], |state| gdi_call_inner(process, state, operation, a)) {
        Some(v) => v,
        None => fail(state, ERROR_INVALID_HANDLE, 0),
    }
}

/// StretchDIBits, the bitmap door ordinary GDI programs use:
/// uncompressed 24/32-bit BI_RGB, DIB_RGB_COLORS and SRCCOPY only,
/// top-down or bottom-up, nearest-neighbour stretch/flip, clipped to
/// the client area, during BeginPaint/EndPaint.  Palette, compressed,
/// 16-bit and other raster operations are refused, never approximated.
/// The whole DIB range is proved inside one of the caller's regions
/// before a pixel is read, then read directly: a checked copy per
/// pixel would make a photograph slower than the desktop.
fn stretch_dibits(process: usize, state: &mut State, a: &[u64; 16]) -> u64 {
    let gui = &state.gui;
    if gui.dc_surface < 0 {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    if a[11] as u32 != 0 || a[12] as u32 != 0x00cc_0020 {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    let arg = |i: usize| a[i] as u32 as i32;
    let (dx, dy, dw, dh) = (arg(1), arg(2), arg(3), arg(4));
    let (sx, sy, sw, sh) = (arg(5), arg(6), arg(7), arg(8));
    let mut info = [0u8; 40];
    if !copy_from_user(process, a[10], &mut info) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let header = dword(&info, 0);
    let width = dword(&info, 4) as i32;
    let height = dword(&info, 8) as i32;
    let planes = u16::from_le_bytes(info[12..14].try_into().unwrap());
    let bpp = u16::from_le_bytes(info[14..16].try_into().unwrap()) as i32;
    let compression = dword(&info, 16);
    let rows = height.checked_abs().unwrap_or(0);
    if !(40..=124).contains(&header) || !(1..=4096).contains(&width)
        || !(1..=4096).contains(&rows) || planes != 1
        || (bpp != 24 && bpp != 32) || compression != 0
        || dw == 0 || dh == 0 || sw <= 0 || sh <= 0
        || sx < 0 || sy < 0 || sx.checked_add(sw).is_none_or(|r| r > width)
        || sy.checked_add(sh).is_none_or(|b| b > rows)
    {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let stride = (((width * bpp + 31) / 32) * 4) as usize;
    let total = stride * rows as usize;
    if total > 16 * 1024 * 1024 || !user_range(process, a[9], total as u64) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let (client_w, client_h) = (gui.dc_w, gui.dc_h);
    let (x0, y0) = (if dw < 0 { dx + dw } else { dx }, if dh < 0 { dy + dh } else { dy });
    let (aw, ah) = (dw.abs(), dh.abs());
    if aw > 8192 || ah > 8192 {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let pixels = dc_pixels(gui);
    with_user_access(|| {
        let bits = unsafe { core::slice::from_raw_parts(a[9] as *const u8, total) };
        for y in y0.max(0)..(y0 + ah).min(client_h) {
            let mut v = y - y0;
            if dh < 0 { v = ah - 1 - v; }
            let source_v = v as i64 * sh as i64 / ah as i64;
            // Displayed row from the top.  A bottom-up DIB measures
            // YSrc from its bottom; its stored rows run bottom-first.
            let shown = if height < 0 {
                sy as i64 + source_v
            } else {
                rows as i64 - (sy as i64 + sh as i64) + source_v
            };
            let stored = if height < 0 { shown } else { rows as i64 - 1 - shown };
            for x in x0.max(0)..(x0 + aw).min(client_w) {
                let mut u = x - x0;
                if dw < 0 { u = aw - 1 - u; }
                let px = sx as i64 + u as i64 * sw as i64 / aw as i64;
                let at = stored as usize * stride + px as usize * (bpp as usize / 8);
                pixels[y as usize * GUI_BITMAP_STRIDE + x as usize] =
                    0xff00_0000 | (bits[at + 2] as u32) << 16
                        | (bits[at + 1] as u32) << 8 | bits[at] as u32;
            }
        }
    });
    state.last_error = 0;
    sh as u64
}

fn gui_call(process: usize, state: &mut State, operation: u64, a: &[u64; 16]) -> u64 {
    let gui = &mut state.gui;
    match operation {
        18 | 250 => { // RegisterClassA/W -- x64, 72 bytes either way
            let mut class = [0u8; 72];
            if !copy_from_user(process, a[0], &mut class) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            if gui.class_len != 0 {
                return fail(state, ERROR_CLASS_ALREADY_EXISTS, 0);
            }
            let wndproc = word(&class, 8);
            // Real executable image code, wherever in a 64 MiB image
            // or its DLLs it lives -- never data or Flow's compat page.
            if !pe_executable(process, wndproc)
                || dword(&class, 16) != 0 || dword(&class, 20) != 0 || word(&class, 56) != 0 {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let mut name = [0u8; 32];
            let n = if operation == 250 {
                match user_wide_utf8(process, word(&class, 64), &mut name[..31],
                                     false, false) {
                    Ok(n) if n > 0 => n,
                    Ok(_) => return fail(state, ERROR_INVALID_PARAMETER, 0),
                    Err(why) => return fail(state, why, 0),
                }
            } else {
                let Some(n) = user_path(process, word(&class, 64), &mut name) else {
                    return fail(state, ERROR_NOACCESS, 0);
                };
                if !ascii(&name[..n]) {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                }
                n
            };
            gui.class_name = name; gui.class_len = n; gui.wndproc = wndproc;
            gui.class_unicode = operation == 250;
            gui.class_style = dword(&class, 0);
            serial::write(b"win32 gui: RegisterClassA ");
            serial::write(&name[..n]); serial::write(b"\n");
            state.last_error = 0; 0xc001
        }
        19 | 251 => { // CreateWindowExA/W, all twelve Windows arguments
            let wide = operation == 251;
            let mut class = [0u8; 32];
            let n = if wide {
                match user_wide_utf8(process, a[1], &mut class[..31], false, false) {
                    Ok(n) => n,
                    Err(why) => return fail(state, why, 0),
                }
            } else {
                let Some(n) = user_string(process, a[1], &mut class) else {
                    return fail(state, ERROR_NOACCESS, 0);
                };
                n
            };
            // The predefined control classes, case-insensitive as on
            // Windows.  They are children of the top-level window;
            // create_control holds every bound.
            let kind = if class[..n].eq_ignore_ascii_case(b"BUTTON") {
                GUI_BUTTON
            } else if class[..n].eq_ignore_ascii_case(b"EDIT") {
                GUI_EDIT
            } else if class[..n].eq_ignore_ascii_case(b"LISTBOX") {
                GUI_LIST
            } else if class[..n].eq_ignore_ascii_case(b"COMBOBOX") {
                GUI_COMBO
            } else if class[..n].eq_ignore_ascii_case(b"msctls_progress32") {
                GUI_PROGRESS
            } else if class[..n].eq_ignore_ascii_case(b"msctls_trackbar32") {
                GUI_TRACK
            } else if class[..n].eq_ignore_ascii_case(b"msctls_statusbar32") {
                GUI_STATUS
            } else if class[..n].eq_ignore_ascii_case(b"msctls_updown32") {
                GUI_SPIN
            } else if class[..n].eq_ignore_ascii_case(b"SysTabControl32") {
                GUI_TAB
            } else if class[..n].eq_ignore_ascii_case(b"SysListView32") {
                GUI_LISTVIEW
            } else if class[..n].eq_ignore_ascii_case(b"SysTreeView32") {
                GUI_TREE
            } else if class[..n].eq_ignore_ascii_case(b"SCROLLBAR") {
                GUI_SCROLLBAR
            } else if class[..n].eq_ignore_ascii_case(b"SysMonthCal32") {
                GUI_MONTHCAL
            } else if class[..n].eq_ignore_ascii_case(b"ToolbarWindow32") {
                GUI_TOOLBAR
            } else if class[..n].eq_ignore_ascii_case(b"SysDateTimePick32") {
                GUI_DTP
            } else if class[..n].eq_ignore_ascii_case(b"STATIC") {
                GUI_STATIC
            } else { 0 };
            if kind != 0 { return create_control(process, state, a, kind, wide); }
            if gui.class_len == 0 { return fail(state, ERROR_CLASS_DOES_NOT_EXIST, 0); }
            if gui.exists { return fail(state, ERROR_NOT_SUPPORTED, 0); }
            if class[..n] != gui.class_name[..gui.class_len] {
                return fail(state, ERROR_CLASS_DOES_NOT_EXIST, 0);
            }
            if a[8] != 0 { // no parent in this subset
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            if a[9] != 0 {
                // hMenu: a bar of the program's own, made with
                // CreateMenu before the window, as programs do.
                match find_menu(gui, a[9]) {
                    Some(slot) if !gui.menus[slot].popup => {}
                    _ => return fail(state, ERROR_INVALID_MENU_HANDLE, 0),
                }
            }
            let mut title = [0u8; 96];
            let title_len = if a[2] == 0 { 0 } else if wide {
                match user_wide_utf8(process, a[2], &mut title[..95], false, false) {
                    Ok(n) => n,
                    Err(why) => return fail(state, why, 0),
                }
            } else {
                let Some(n) = user_string(process, a[2], &mut title[..48]) else {
                    return fail(state, ERROR_NOACCESS, 0);
                };
                if !ascii(&title[..n]) { return fail(state, ERROR_INVALID_PARAMETER, 0); }
                n
            };
            const DEFAULT: i32 = i32::MIN; // CW_USEDEFAULT
            let arg = |i: usize| a[i] as u32 as i32;
            let w = if arg(6) == DEFAULT { 520 } else { arg(6) };
            let h = if arg(7) == DEFAULT { 340 } else { arg(7) };
            if !(GUI_MIN_W..=GUI_MAX_W).contains(&w) || !(GUI_MIN_H..=GUI_MAX_H).contains(&h) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            gui.x = if arg(4) == DEFAULT { 350 } else { arg(4).clamp(0, 1100) };
            gui.y = if arg(5) == DEFAULT { 150 } else { arg(5).clamp(36, 700) };
            gui.w = w; gui.h = h; gui.title = title; gui.title_len = title_len;
            gui.exists = true; gui.visible = false;
            gui.style = a[3] as u32; gui.zoomed = false; gui.placement = PLACE_NORMAL;
            gui.minimized = false; gui.minimized_by_win_m = false;
            gui.restore = (gui.x, gui.y, w, h);
            gui.unicode = wide || gui.class_unicode;
            gui.accept_files = a[0] as u32 & WS_EX_ACCEPTFILES != 0;
            gui.text_count = 0; gui.rect_count = 0;
            gui_release_internal_lists(gui);
            gui.controls = [NO_CONTROL; MAX_CONTROLS];
            for which in 0..2 {
                gui.win_bars[which] = GuiControl {
                    used: true, kind: GUI_SCROLLBAR, button: which as u8,
                    visible: true, enabled: true, sel: 0, page: 0, lo: 0, hi: 100,
                    ..NO_CONTROL
                };
            }
            sync_window_bars(gui);
            gui.focus = HWND; gui.pressed = 0; gui.modal = NO_MODAL;
            gui.menu = a[9]; gui.menu_open = -1; gui.menu_sub_open = -1;
            serial::write(b"win32 gui: CreateWindowEx '");
            if !wide { serial::write(&title[..title_len]); }
            serial::write(b"' ");
            serial::num(w as u64); serial::write(b"x"); serial::num(h as u64);
            serial::write(b"\n");
            state.last_error = 0; HWND
        }
        20 => { // ShowWindow, top-level or one control
            if !gui.exists { return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0); }
            let show = a[1] as u32 != 0; // SW_HIDE hides, other show commands show
            if let Some(slot) = find_control(gui, a[0]) {
                let was = gui.controls[slot].visible;
                gui.controls[slot].visible = show;
                if !show && gui.focus == a[0] { gui.focus = HWND; }
                if !show && gui.pressed == a[0] { gui.pressed = 0; }
                state.last_error = 0; return was as u64;
            }
            if a[0] != HWND { return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0); }
            let command = a[1] as u32 as i32;
            if !(0..=11).contains(&command) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            if matches!(command, 2 | 6 | 7 | 11)
                && (gui.style & WS_MINIMIZEBOX == 0 || gui.modal.active || gui.dialog.active || gui.color.active || gui.font.active)
            {
                // SW_MINIMIZE and friends need the box the program
                // asked for, and no modal question in the way.
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            if command == 3
                && (gui.style & WS_MAXIMIZEBOX == 0 || gui.modal.active || gui.dialog.active || gui.color.active || gui.font.active)
            {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            if command == 9 && gui.placement != PLACE_NORMAL
                && (gui.modal.active || gui.dialog.active || gui.color.active || gui.font.active)
            {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            let was = gui.visible;
            gui.visible = show;
            if !show { gui.minimized = false; gui.minimized_by_win_m = false; }
            if matches!(command, 2 | 6 | 7 | 11) { set_minimized(gui, true); }
            if matches!(command, 1 | 3 | 9) { set_minimized(gui, false); }
            if command == 3 { zoom_geometry(gui, true); }
            if command == 9 && gui.placement != PLACE_NORMAL {
                zoom_geometry(gui, false);
            }
            gui.generation += 1;
            if gui.visible && !gui.minimized { enqueue(gui, HWND, WM_PAINT, 0, 0, 0); }
            state.last_error = 0; was as u64
        }
        21 | 29 => { // UpdateWindow / InvalidateRect (whole client)
            if !gui.exists || (a[0] != HWND && find_control(gui, a[0]).is_none()) {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            if gui.visible { enqueue(gui, HWND, WM_PAINT, 0, 0, 0); }
            state.last_error = 0; 1
        }
        22 | 252 => { // GetMessageA/W; 2 is the trampoline's would-block
            // A tooltip answer the program just wrote is read
            // before the next message overwrites its page.
            tip_harvest(process, gui);
            dtp_parse_harvest(process, gui);
            // The drop-down handler has run and no menu of its
            // is up any more: the button lets go.
            if gui.drop_delivered && gui.context_menu == 0 {
                drop_clear(gui);
            }
            if (a[1] != 0 && a[1] != HWND) || a[2] as u32 != 0 || a[3] as u32 != 0 {
                return fail(state, ERROR_INVALID_PARAMETER, u64::MAX);
            }
            // Due window timers become WM_TIMER here, coalesced:
            // a slow program gets one, not a backlog, as on Windows.
            if gui.exists && gui.visible && !gui.modal.active {
                let now = TICKS.load(Ordering::SeqCst);
                for i in 0..gui.timers.len() {
                    let (id, every, next) = gui.timers[i];
                    if id != 0 && now >= next {
                        gui.timers[i].2 = now + every;
                        enqueue(gui, HWND, WM_TIMER, id, 0, 0);
                    }
                }
            }
            if gui.queue_len == 0 { return 2; }
            let mut m = gui.queue[0];
            gui.queue.copy_within(1..gui.queue_len, 0);
            gui.queue_len -= 1;
            if !find_deliver(process, gui, m.message)
                || (m.message == WM_DROPFILES && !drop_deliver(process, gui, m.w))
            {
                return fail(state, ERROR_NOACCESS, u64::MAX);
            }
            gui.last_char = if m.message == WM_NOTIFY { 0 } else { m.ch };
            if m.message == WM_NOTIFY {
                // NMHDR in the command-line page past both command
                // lines: hwndFrom, idFrom, code (x64, 24 bytes).
                let at = pe::COMMAND_LINE + 0x800;
                // NMHDR, then NMLISTVIEW when the message carries
                // one: iItem, iSubItem, uNewState, uOldState,
                // uChanged, ptAction, lParam (x64 offsets).
                let mut hdr = [0u8; 160];
                hdr[0..8].copy_from_slice(&m.l.to_le_bytes());
                hdr[8..16].copy_from_slice(&m.w.to_le_bytes());
                hdr[16..20].copy_from_slice(&m.ch.to_le_bytes());
                if matches!(m.ch as i32, -720 | -721) {
                    // NMTBGETINFOTIP: pszText points at a zeroed
                    // 128-character buffer past the header in the
                    // program's own page, cchTextMax, iItem (the
                    // command id) and lParam (the button's dwData)
                    // at their x64 offsets.  The program writes
                    // the text or points pszText at its own.
                    let buf = at + 0x100;
                    hdr[24..32].copy_from_slice(&buf.to_le_bytes());
                    hdr[32..36].copy_from_slice(&128i32.to_le_bytes());
                    hdr[36..40].copy_from_slice(&m.aux[0].to_le_bytes());
                    hdr[40..48].copy_from_slice(&m.aux_l.to_le_bytes());
                    if !copy_to_user(process, buf, &[0u8; 256]) {
                        return fail(state, ERROR_NOACCESS, u64::MAX);
                    }
                    gui.tip_delivered = true;
                } else if m.ch as i32 == -710 {
                    // NMTOOLBAR: iItem, the TBBUTTON (image, id,
                    // state, style, dwData; iString -1, no string
                    // table is claimed), cchText/pszText empty,
                    // and rcButton, all at their x64 offsets.
                    let packed = m.aux[6];
                    hdr[24..28].copy_from_slice(&m.aux[0].to_le_bytes());
                    let bitmap = ((packed >> 16) & 31) - 2;
                    hdr[32..36].copy_from_slice(&bitmap.to_le_bytes());
                    hdr[36..40].copy_from_slice(&m.aux[0].to_le_bytes());
                    hdr[40] = (packed >> 8) as u8 | 2; // pressed
                    hdr[41] = packed as u8;
                    hdr[48..56].copy_from_slice(&m.aux_l.to_le_bytes());
                    hdr[56..64].copy_from_slice(&(-1i64).to_le_bytes());
                    for i in 0..4 {
                        hdr[80 + i * 4..84 + i * 4]
                            .copy_from_slice(&m.aux[2 + i].to_le_bytes());
                    }
                    gui.drop_delivered = true;
                } else if m.ch as i32 == -758 {
                    // NMDATETIMESTRING: pszUserString at its x64
                    // offset pointing at the typed string in the
                    // program's own page (wide for a W control),
                    // SYSTEMTIME holding the current value, and
                    // dwFlags GDT_ERROR until the program answers
                    // -- silence keeps the old day, never invents.
                    let buf = at + 0x100;
                    hdr[24..32].copy_from_slice(&buf.to_le_bytes());
                    let v = [m.aux[0], m.aux[1],
                             gui_cal_weekday((m.aux[0], m.aux[1], m.aux[2])),
                             m.aux[2], m.aux[3], m.aux[4], m.aux[5], 0];
                    for (i, value) in v.iter().enumerate() {
                        hdr[32 + i * 2..34 + i * 2]
                            .copy_from_slice(&(*value as u16).to_le_bytes());
                    }
                    hdr[48..52].copy_from_slice(&(-1i32).to_le_bytes());
                    let mut free = [0u8; 48];
                    let (mut raw, mut raw_len) = ([0u8; 128], 0usize);
                    if let Some(slot) = find_control(gui, m.l) {
                        let c = gui.controls[slot];
                        let n = gui_dtp_free_text(&c, &mut free);
                        if c.unicode {
                            for i in 0..n {
                                raw[raw_len] = free[i];
                                raw_len += 2;
                            }
                        } else {
                            raw[..n].copy_from_slice(&free[..n]);
                            raw_len = n;
                        }
                    }
                    if !copy_to_user(process, buf, &raw[..raw_len + 2]) {
                        return fail(state, ERROR_NOACCESS, u64::MAX);
                    }
                    gui.dtp_parse_delivered = true;
                } else if m.ch as i32 == -759 {
                    // NMDATETIMECHANGE: dwFlags (GDT_VALID/GDT_NONE)
                    // then SYSTEMTIME at its x64 offset, weekday exact.
                    hdr[24..28].copy_from_slice(&m.aux[0].to_le_bytes());
                    let v = [m.aux[1], m.aux[2],
                             gui_cal_weekday((m.aux[1], m.aux[2], m.aux[3])),
                             m.aux[3], m.aux[4], m.aux[5], m.aux[6], 0];
                    for (i, value) in v.iter().enumerate() {
                        hdr[28 + i * 2..30 + i * 2]
                            .copy_from_slice(&(*value as u16).to_le_bytes());
                    }
                } else if matches!(m.ch as i32, -749 | -746) {
                    // NMSELCHANGE: the one selected day as both ends,
                    // SYSTEMTIME at its x64 offsets, weekday exact.
                    let d = (m.aux[0], m.aux[1], m.aux[2]);
                    for at in [24usize, 40] {
                        for (i, v) in [d.0, d.1, gui_cal_weekday(d), d.2,
                                       0, 0, 0, 0].iter().enumerate() {
                            hdr[at + i * 2..at + i * 2 + 2]
                                .copy_from_slice(&(*v as u16).to_le_bytes());
                        }
                    }
                } else if matches!(m.ch as i32, -402 | -406 | -452 | -456) {
                    // NMTREEVIEW: action, then TVITEM old and new at
                    // their x64 offsets, handles rebuilt from the
                    // control generation the message was queued for.
                    hdr[24..28].copy_from_slice(&m.aux[0].to_le_bytes());
                    let generation = find_control(gui, m.l)
                        .map_or(0, |i| gui.controls[i].generation);
                    for (at, id, state, kids, lparam) in [
                        (32, m.aux[1], m.aux[3], m.aux[5], m.aux_b),
                        (88, m.aux[2], m.aux[4], m.aux[6], m.aux_l)] {
                        if id == 0 { continue; }
                        hdr[at..at + 4].copy_from_slice(&93u32.to_le_bytes());
                        let handle = 0x5452u64 << 48
                            | (generation as u64) << 16 | id as u64;
                        hdr[at + 8..at + 16].copy_from_slice(&handle.to_le_bytes());
                        hdr[at + 16..at + 20].copy_from_slice(&state.to_le_bytes());
                        hdr[at + 20..at + 24].copy_from_slice(&0xffffu32.to_le_bytes());
                        hdr[at + 44..at + 48].copy_from_slice(&kids.to_le_bytes());
                        hdr[at + 48..at + 56].copy_from_slice(&lparam.to_le_bytes());
                    }
                } else {
                    for i in 0..7 {
                        hdr[24 + i * 4..28 + i * 4]
                            .copy_from_slice(&m.aux[i].to_le_bytes());
                    }
                    hdr[56..64].copy_from_slice(&m.aux_l.to_le_bytes());
                }
                if !copy_to_user(process, at, &hdr) {
                    return fail(state, ERROR_NOACCESS, u64::MAX);
                }
                m.l = at;
            }
            let mut out = [0u8; 48]; // MSG, x64
            out[0..8].copy_from_slice(&m.hwnd.to_le_bytes());
            out[8..12].copy_from_slice(&m.message.to_le_bytes());
            out[16..24].copy_from_slice(&m.w.to_le_bytes());
            out[24..32].copy_from_slice(&m.l.to_le_bytes());
            out[32..36].copy_from_slice(&((TICKS.load(Ordering::SeqCst) * 10) as u32).to_le_bytes());
            out[36..40].copy_from_slice(&gui.cursor.0.to_le_bytes());
            out[40..44].copy_from_slice(&gui.cursor.1.to_le_bytes());
            if !copy_to_user(process, a[0], &out) {
                return fail(state, ERROR_NOACCESS, u64::MAX);
            }
            state.last_error = 0;
            (m.message != WM_QUIT) as u64
        }
        23 => { // TranslateMessage
            let mut m = [0u8; 48];
            if !copy_from_user(process, a[0], &mut m) { return fail(state, ERROR_NOACCESS, 0); }
            let target = word(&m, 0);
            if dword(&m, 8) == WM_KEYDOWN && gui.last_char != 0
                && (target == HWND || find_control(gui, target).is_some())
            {
                let ch = core::mem::take(&mut gui.last_char);
                // To the focused window the key was addressed to --
                // the EDIT when it has focus.  The character itself
                // is not logged; typed text is the user's.
                // At the front: the character belongs to the key
                // just translated, so a queued arrow behind it must
                // move the caret after it lands, never before.
                let units = [ch & 0xffff, ch >> 16];
                let n = if units[1] != 0 { 2 } else { 1 };
                if gui.queue_len + n <= gui.queue.len() {
                    gui.queue.copy_within(0..gui.queue_len, n);
                    for i in 0..n {
                        gui.queue[i] = Message { hwnd: target,
                            message: WM_CHAR, w: units[i] as u64, l: 1, ch: 0, aux: [0; 7], aux_l: 0, aux_b: 0 };
                    }
                    gui.queue_len += n;
                }
                serial::write(b"win32 gui: TranslateMessage queued WM_CHAR\n");
                return 1;
            }
            0
        }
        24 | 253 => { // DispatchMessageA/W: ring-3 WndProc, or a control
            let mut m = [0u8; 48];
            if !copy_from_user(process, a[0], &mut m) { return 0; }
            let target = word(&m, 0);
            if target == HWND {
                return gui.wndproc; // the stub calls it in ring 3
            }
            // A control's window procedure is Flow's user32, as a
            // predefined class's is the system's on Windows.  An
            // EDIT edits at its caret: printable ASCII, Backspace,
            // Delete and the arrows/Home/End, and a multiline one
            // also Enter and Tab (four spaces; no tab stops are
            // claimed).  A real change notifies the parent with
            // WM_COMMAND/EN_CHANGE.  A selection is real: Shift
            // and the mouse make it, typing replaces it, and
            // Ctrl+A/C/V/X use the system clipboard, and Ctrl+Z/Y
            // walk the control's own thirty-two undo steps.
            if let Some(slot) = find_control(gui, target) {
                if spin_key(gui, slot, dword(&m, 8), word(&m, 16)) {
                    // Up/Down stepped the up-down (or its buddy).
                } else if gui.controls[slot].kind == GUI_BUTTON {
                    // Space works a focused button, as on Windows.
                    if dword(&m, 8) == WM_CHAR && word(&m, 16) == 0x20
                        && operable(&gui.controls[slot])
                    {
                        button_click(gui, slot);
                    }
                } else if matches!(gui.controls[slot].kind, GUI_LIST | GUI_COMBO) {
                    // Arrows, Home/End and type-ahead choose a row;
                    // Enter or Space opens and closes a dropdown.
                    // The notification is the user's, so it is sent.
                    if operable(&gui.controls[slot]) {
                        let (message, w) = (dword(&m, 8), word(&m, 16));
                        let c = gui.controls[slot];
                        let count = gui_item_count(&c) as i32;
                        if message == WM_KEYDOWN && count > 0 {
                            let next = match w {
                                0x26 => Some((c.sel - 1).max(0)),
                                0x28 => Some((c.sel + 1).min(count - 1)),
                                0x24 => Some(0),
                                0x23 => Some(count - 1),
                                _ => None,
                            };
                            if let Some(index) = next {
                                if index != c.sel { item_choose(gui, slot, index, false); }
                            }
                        } else if message == WM_CHAR {
                            if c.kind == GUI_COMBO && matches!(w, 13 | 0x20) {
                                if count > 0 {
                                    let control = &mut gui.controls[slot];
                                    control.open = !control.open;
                                    if control.open { item_reveal(control, 8); }
                                    gui.generation += 1;
                                    let handle = control_handle(slot, c.generation);
                                    enqueue_command(gui, c.id,
                                        if gui.controls[slot].open { 7 } else { 8 }, handle);
                                }
                            } else if (0x21..=0x7e).contains(&w)
                                || (w < 0x10000 && wide_supported(w as u16) && w >= 0x600)
                            {
                                let mut buf = [0u8; 4];
                                let piece = char::from_u32(w as u32)
                                    .map(|ch| ch.encode_utf8(&mut buf).len())
                                    .unwrap_or(0);
                                let found = item_find(&c, c.sel, &buf[..piece], false);
                                if found >= 0 && found != c.sel {
                                    item_choose(gui, slot, found, false);
                                }
                            }
                        }
                    }
                } else if gui.controls[slot].kind == GUI_TRACK {
                    if operable(&gui.controls[slot]) && dword(&m, 8) == WM_KEYDOWN {
                        let c = gui.controls[slot];
                        let moved = match word(&m, 16) {
                            0x25 | 0x28 => Some((c.sel as i64 - c.line as i64, 0)),
                            0x27 | 0x26 => Some((c.sel as i64 + c.line as i64, 1)),
                            0x24 => Some((c.lo as i64, 6)),
                            0x23 => Some((c.hi as i64, 7)),
                            _ => None,
                        };
                        if let Some((value, code)) = moved {
                            let was = range_set(gui, slot, value);
                            if gui.controls[slot].sel != was {
                                track_notify(gui, slot, code);
                                track_notify(gui, slot, 8);
                            }
                        }
                    }
                } else if gui.controls[slot].kind == GUI_SCROLLBAR {
                    if operable(&gui.controls[slot]) && dword(&m, 8) == WM_KEYDOWN {
                        let c = gui.controls[slot];
                        let code = match word(&m, 16) {
                            0x25 | 0x26 => Some(0), 0x27 | 0x28 => Some(1),
                            0x21 => Some(2), 0x22 => Some(3),
                            0x24 => Some(6), 0x23 => Some(7),
                            _ => None,
                        };
                        if let Some(code) = code.filter(|_| gui_scroll_most(&c) > c.lo) {
                            scroll_notify(gui, slot, code, c.sel);
                            scroll_notify(gui, slot, 8, c.sel);
                        }
                    }
                } else if gui.controls[slot].kind == GUI_TREE {
                    if operable(&gui.controls[slot]) && dword(&m, 8) == WM_KEYDOWN {
                        let c = gui.controls[slot];
                        let (rows, n) = tree_rows(&c);
                        if n > 0 {
                            let row = rows[..n].iter()
                                .position(|&i| i as i32 == c.sel).unwrap_or(0);
                            let page = gui_tree_visible(&c);
                            match word(&m, 16) {
                                0x26 => tree_choose(gui, slot,
                                    Some(rows[row.saturating_sub(1)]), 2),
                                0x28 => tree_choose(gui, slot,
                                    Some(rows[(row + 1).min(n - 1)]), 2),
                                0x21 => tree_choose(gui, slot,
                                    Some(rows[row.saturating_sub(page)]), 2),
                                0x22 => tree_choose(gui, slot,
                                    Some(rows[(row + page).min(n - 1)]), 2),
                                0x24 => tree_choose(gui, slot, Some(rows[0]), 2),
                                0x23 => tree_choose(gui, slot, Some(rows[n - 1]), 2),
                                0x27 if c.sel >= 0 => {
                                    let i = c.sel as usize;
                                    if gui_tree_has_children(&c, i)
                                        && !gui_tree_expanded(&c, i) {
                                        tree_expand(gui, slot, i, 2, true);
                                    } else if gui_tree_has_children(&c, i) {
                                        tree_choose(gui, slot, Some(i + 1), 2);
                                    }
                                }
                                0x25 if c.sel >= 0 => {
                                    let i = c.sel as usize;
                                    if gui_tree_has_children(&c, i)
                                        && gui_tree_expanded(&c, i) {
                                        tree_expand(gui, slot, i, 1, true);
                                    } else if let Some(parent) =
                                        tree_by_id(&c, tree_parent_id(&c, i)) {
                                        tree_choose(gui, slot, Some(parent), 2);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                } else if gui.controls[slot].kind == GUI_LISTVIEW {
                    if operable(&gui.controls[slot]) {
                        table_key(gui, slot, dword(&m, 8),
                                  word(&m, 16), word(&m, 24));
                    }
                } else if gui.controls[slot].kind == GUI_DTP {
                    if operable(&gui.controls[slot]) {
                        let (message, w) = (dword(&m, 8), word(&m, 16));
                        let c = gui.controls[slot];
                        let fields = gui_dtp_field_count(&c) as i32;
                        if gui_dtp_editing(&c) {
                            // Free text being typed: the caret is
                            // real, Enter asks the program to parse
                            // it, Escape puts the old day back.
                            let mut free = [0u8; 48];
                            let n = gui_dtp_free_text(&c, &mut free);
                            let caret = c.caret.min(n);
                            if message == WM_KEYDOWN {
                                match w {
                                    0x25 => gui.controls[slot].caret =
                                        caret.saturating_sub(1),
                                    0x27 => gui.controls[slot].caret =
                                        (caret + 1).min(n),
                                    0x24 => gui.controls[slot].caret = 0,
                                    0x23 => gui.controls[slot].caret = n,
                                    0x2e if caret < n => {
                                        free.copy_within(caret + 1..n, caret);
                                        dtp_free_store(
                                            &mut gui.controls[slot],
                                            &free[..n - 1], caret);
                                    }
                                    _ => {}
                                }
                                gui.generation += 1;
                            } else if message == WM_CHAR {
                                match w {
                                    13 => dtp_commit_free(gui, slot),
                                    27 => {
                                        dtp_free_clear(
                                            &mut gui.controls[slot]);
                                        gui.controls[slot].line = 0;
                                        gui.generation += 1;
                                        serial::write(
                                            b"win32 gui: DTP userstring cancelled\n");
                                    }
                                    8 if caret > 0 => {
                                        free.copy_within(caret..n, caret - 1);
                                        dtp_free_store(
                                            &mut gui.controls[slot],
                                            &free[..n - 1], caret - 1);
                                        gui.generation += 1;
                                    }
                                    0x20..=0x7e if n < 48
                                        && gui_ui_width(&free[..n])
                                            + gui_ui_width(&[w as u8])
                                            <= c.w - 52 => {
                                        free.copy_within(caret..n, caret + 1);
                                        free[caret] = w as u8;
                                        dtp_free_store(
                                            &mut gui.controls[slot],
                                            &free[..n + 1], caret + 1);
                                        gui.controls[slot].line = 0;
                                        gui.generation += 1;
                                    }
                                    _ => {}
                                }
                            }
                        } else if message == WM_KEYDOWN {
                            match w {
                                0x25 if c.open => {
                                    let v = gui_dtp_value(&c);
                                    let d = cal_add_days(
                                        (v[0], v[1], v[2]), -1);
                                    dtp_choose(gui, slot,
                                        [d.0, d.1, d.2, v[3], v[4], v[5]]);
                                }
                                0x27 if c.open => {
                                    let v = gui_dtp_value(&c);
                                    let d = cal_add_days(
                                        (v[0], v[1], v[2]), 1);
                                    dtp_choose(gui, slot,
                                        [d.0, d.1, d.2, v[3], v[4], v[5]]);
                                }
                                0x26 if c.open => {
                                    let v = gui_dtp_value(&c);
                                    let d = cal_add_days(
                                        (v[0], v[1], v[2]), -7);
                                    dtp_choose(gui, slot,
                                        [d.0, d.1, d.2, v[3], v[4], v[5]]);
                                }
                                0x28 if c.open => {
                                    let v = gui_dtp_value(&c);
                                    let d = cal_add_days(
                                        (v[0], v[1], v[2]), 7);
                                    dtp_choose(gui, slot,
                                        [d.0, d.1, d.2, v[3], v[4], v[5]]);
                                }
                                0x25 => {
                                    let control = &mut gui.controls[slot];
                                    control.sel = (control.sel - 1).max(0);
                                    control.item_data[2] = 0;
                                    control.item_data[3] = 0;
                                    gui.generation += 1;
                                }
                                0x27 => {
                                    let control = &mut gui.controls[slot];
                                    control.sel = (control.sel + 1)
                                        .min(fields - 1).max(0);
                                    control.item_data[2] = 0;
                                    control.item_data[3] = 0;
                                    gui.generation += 1;
                                }
                                0x26 => dtp_step(gui, slot, 1),
                                0x28 => dtp_step(gui, slot, -1),
                                0x24 => {
                                    gui.controls[slot].sel = 0;
                                    gui.generation += 1;
                                }
                                0x23 => {
                                    gui.controls[slot].sel = (fields - 1).max(0);
                                    gui.generation += 1;
                                }
                                _ => {}
                            }
                        } else if message == WM_CHAR
                            && gui_dtp_appcanparse(&c)
                            && (0x21..=0x7e).contains(&w)
                        {
                            // Typing on an appcanparse box starts
                            // the free string the program will
                            // parse; the drop-down and the arrows
                            // still work exactly as before.
                            dtp_free_store(&mut gui.controls[slot],
                                           &[w as u8], 1);
                            gui.controls[slot].line = 0;
                            gui.generation += 1;
                        } else if message == WM_CHAR {
                            match w {
                                0x30..=0x39 => dtp_type_digit(
                                    gui, slot, (w - 0x30) as i32),
                                0x61 | 0x41 | 0x70 | 0x50 => {
                                    // A/P on the AM/PM field, or any
                                    // field of a time box.
                                    let pm = matches!(w, 0x70 | 0x50);
                                    let v = gui_dtp_value(&c);
                                    if (v[3] >= 12) != pm {
                                        let mut v = v;
                                        v[3] = (v[3] + 12) % 24;
                                        dtp_choose(gui, slot, v);
                                    }
                                }
                                0x2b => dtp_step(gui, slot, 1),
                                0x2d => dtp_step(gui, slot, -1),
                                13 | 0x20 if !gui_dtp_updown(&c)
                                    && !dtp_is_time(&c) => {
                                    let open = gui.controls[slot].open;
                                    dtp_open(gui, slot, !open);
                                }
                                27 => dtp_open(gui, slot, false),
                                _ => {}
                            }
                        }
                    }
                } else if gui.controls[slot].kind == GUI_MONTHCAL {
                    if operable(&gui.controls[slot]) && dword(&m, 8) == WM_KEYDOWN {
                        let c = gui.controls[slot];
                        let d = gui_cal_selected(&c);
                        let next = match word(&m, 16) {
                            0x25 => Some(cal_add_days(d, -1)),
                            0x27 => Some(cal_add_days(d, 1)),
                            0x26 => Some(cal_add_days(d, -7)),
                            0x28 => Some(cal_add_days(d, 7)),
                            0x21 => Some(cal_add_months(d, -c.page.max(1))),
                            0x22 => Some(cal_add_months(d, c.page.max(1))),
                            _ => None,
                        };
                        if let Some(d) = next { cal_choose(gui, slot, d, false); }
                    }
                } else if gui.controls[slot].kind == GUI_TOOLBAR {
                    if operable(&gui.controls[slot]) {
                        let (message, w) = (dword(&m, 8), word(&m, 16));
                        let c = gui.controls[slot];
                        let choices: [usize; GUI_TOOLBAR_MAX] = {
                            let mut out = [0; GUI_TOOLBAR_MAX];
                            let mut n = 0;
                            for i in 0..gui_toolbar_count(&c) {
                                if toolbar_operable(&c, i) {
                                    out[n] = i;
                                    n += 1;
                                }
                            }
                            out
                        };
                        let count = (0..gui_toolbar_count(&c))
                            .filter(|&i| toolbar_operable(&c, i)).count();
                        if count > 0 && message == WM_KEYDOWN {
                            let here = (0..count)
                                .find(|&i| choices[i] as i32 == c.sel)
                                .unwrap_or(0);
                            let next = match w {
                                0x25 | 0x26 => Some(choices[here.saturating_sub(1)]),
                                0x27 | 0x28 => {
                                    Some(choices[(here + 1).min(count - 1)])
                                }
                                0x24 => Some(choices[0]),
                                0x23 => Some(choices[count - 1]),
                                _ => None,
                            };
                            if let Some(index) = next {
                                gui.controls[slot].sel = index as i32;
                                gui.controls[slot].parts[3] = index as i32 + 1;
                                gui.generation += 1;
                            }
                        } else if count > 0 && message == WM_CHAR
                            && matches!(w, 13 | 0x20)
                        {
                            let index = if c.sel >= 0
                                && toolbar_operable(&c, c.sel as usize) {
                                c.sel as usize
                            } else { choices[0] };
                            toolbar_activate(gui, slot, index);
                        }
                    }
                } else if gui.controls[slot].kind == GUI_TAB {
                    if operable(&gui.controls[slot]) && dword(&m, 8) == WM_KEYDOWN {
                        let c = gui.controls[slot];
                        let count = gui_item_count(&c) as i32;
                        if count > 0 {
                            let next = match word(&m, 16) {
                                0x25 => Some((c.sel - 1).max(0)),
                                0x27 => Some((c.sel + 1).min(count - 1)),
                                0x24 => Some(0),
                                0x23 => Some(count - 1),
                                _ => None,
                            };
                            if let Some(i) = next { tab_choose(gui, slot, i); }
                        }
                    }
                } else if gui.controls[slot].kind == GUI_EDIT {
                    let c = &mut gui.controls[slot];
                    c.caret = c.caret.min(c.text_len);
                    c.anchor = c.anchor.min(c.text_len);
                    let (message, w) = (dword(&m, 8), word(&m, 16));
                    let changed = if message == WM_CHAR {
                        match w {
                            1 => { // Ctrl+A
                                c.anchor = 0;
                                c.caret = c.text_len;
                                false
                            }
                            3 => { // Ctrl+C: lengths only are ever logged
                                if edit_copy(c) {
                                    serial::write(b"win32 clipboard: copied bytes=");
                                    serial::num(clipboard_len().unwrap_or(0) as u64);
                                    serial::write(b"\n");
                                }
                                false
                            }
                            24 => edit_change(slot, c, 0, false,
                                |c| edit_copy(c) && edit_delete_selection(c)), // Ctrl+X
                            26 => edit_travel(slot, c, false), // Ctrl+Z
                            25 => edit_travel(slot, c, true), // Ctrl+Y
                            22 => { // Ctrl+V, whole or nothing
                                let done = edit_change(slot, c, 0, false, edit_paste);
                                serial::write(if done {
                                    b"win32 clipboard: pasted\n".as_slice()
                                } else {
                                    b"win32 clipboard: paste refused whole\n"
                                });
                                done
                            }
                            8 => edit_change(slot, c, EDIT_GROUP_BACKSPACE, false, |c| {
                                if edit_delete_selection(c) { true }
                                else if c.caret > 0 {
                                    let was = c.caret;
                                    c.caret = prev_boundary(&c.text[..c.text_len], was);
                                    c.text.copy_within(was..c.text_len, c.caret);
                                    c.text_len -= was - c.caret;
                                    c.anchor = c.caret;
                                    true
                                } else { false }
                            }),
                            13 if c.multiline =>
                                edit_change(slot, c, 0, false, |c| edit_insert(c, b"\n")),
                            9 if c.multiline =>
                                edit_change(slot, c, 0, false, |c| edit_insert(c, b"    ")),
                            ch if ch < 0x10000 && wide_supported(ch as u16)
                                && (ch < 0x600 || c.unicode) => {
                                let mut buf = [0u8; 4];
                                let n = char::from_u32(ch as u32)
                                    .map(|v| v.encode_utf8(&mut buf).len())
                                    .unwrap_or(0);
                                edit_change(slot, c, EDIT_GROUP_TYPING, ch == 0x20,
                                            |c| edit_insert(c, &buf[..n]))
                            }
                            _ => false,
                        }
                    } else if message == WM_KEYDOWN {
                        match w {
                            0x23..=0x28 => { edit_move(c, w, false); false }
                            0x2e => edit_change(slot, c, EDIT_GROUP_DELETE, false, |c| {
                                if edit_delete_selection(c) { true }
                                else if c.caret < c.text_len {
                                    let next = next_boundary(&c.text[..c.text_len], c.caret);
                                    c.text.copy_within(next..c.text_len, c.caret);
                                    c.text_len -= next - c.caret;
                                    true
                                } else { false }
                            }),
                            _ => false,
                        }
                    } else { false };
                    gui.generation += 1; // caret or text: show it now
                    if changed {
                        let (id, len) = (gui.controls[slot].id, gui.controls[slot].text_len);
                        enqueue_command(gui, id, EN_CHANGE, target);
                        serial::write(b"win32 gui: EDIT id=");
                        serial::num(id as u64);
                        serial::write(b" edited, length=");
                        serial::num(len as u64);
                        serial::write(b", WM_COMMAND EN_CHANGE queued\n");
                    }
                }
            }
            0
        }
        25 | 254 => { // DefWindowProcA/W
            if a[0] != HWND {
                return if find_control(gui, a[0]).is_some() { 0 }
                    else { fail(state, ERROR_INVALID_WINDOW_HANDLE, 0) };
            }
            if a[1] as u32 == WM_CLOSE { destroy(gui); }
            0
        }
        26 => { // BeginPaint
            if a[0] != HWND || !gui.exists || gui.painting {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            let mut out = [0u8; 72]; // PAINTSTRUCT, x64
            out[0..8].copy_from_slice(&HDC.to_le_bytes());
            out[8..12].copy_from_slice(&1u32.to_le_bytes());
            out[20..24].copy_from_slice(&client_w_of(gui).to_le_bytes());
            out[24..28].copy_from_slice(&client_h_of(gui).to_le_bytes());
            if !copy_to_user(process, a[1], &out) { return fail(state, ERROR_NOACCESS, 0); }
            gui.painting = true; gui.text_count = 0; gui.rect_count = 0;
            gui.dc = DEFAULT_DC; gui.dc_saved_count = 0; gui.gdi_ops = 0;
            gui.paint_tsc = unsafe { core::arch::x86_64::_rdtsc() };
            let back = 1 - gui.bitmap_front;
            let pixels = surface_slice(unsafe {
                (*ptr::addr_of!(GUI_SURFACES))[active_slot()][back]
            });
            for y in 0..client_h_of(gui) as usize {
                pixels[y * GUI_BITMAP_STRIDE..y * GUI_BITMAP_STRIDE + client_w_of(gui).max(0) as usize].fill(0);
            }
            state.last_error = 0; HDC
        }
        27 => { // EndPaint
            if a[0] != HWND || !gui.painting { return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0); }
            gui.painting = false;
            gui.bitmap_front = 1 - gui.bitmap_front;
            gui.bitmap_w = client_w_of(gui);
            gui.bitmap_h = client_h_of(gui);
            gui.paints += 1;
            gui.generation += 1;
            // Serial is slow: log the first paints and then rarely,
            // never one line per animated frame.
            if gui.paints > 8 && gui.paints % 300 != 0 {
                state.last_error = 0; return 1;
            }
            serial::write(b"win32 gui: EXE painted ");
            serial::num(gui.text_count as u64); serial::write(b" TextOutA, ");
            serial::num(gui.rect_count as u64); serial::write(b" Rectangle, ");
            serial::num(gui.gdi_ops); serial::write(b" GDI ops, paint TSC ");
            serial::num(unsafe { core::arch::x86_64::_rdtsc() }
                .wrapping_sub(gui.paint_tsc));
            serial::write(b"\n");
            state.last_error = 0; 1
        }
        28 => { enqueue(gui, 0, WM_QUIT, a[0] as u32 as u64, 0, 0); 0 }
        30 => { // DestroyWindow, one control or the whole window
            if !gui.exists { return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0); }
            if let Some(slot) = find_control(gui, a[0]) {
                toolbar_release_internal(&gui.controls[slot]);
                gui.controls[slot] = NO_CONTROL;
                edit_history_clear(slot);
                if gui.focus == a[0] { gui.focus = HWND; }
                if gui.pressed == a[0] { gui.pressed = 0; }
                state.last_error = 0; return 1;
            }
            if a[0] == GUI_FIND_HWND && gui.find.active {
                find_notify(gui, 64);
                state.last_error = 0; return 1;
            }
            if a[0] != HWND { return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0); }
            destroy(gui); state.last_error = 0; 1
        }
        31 => { // TextOutA (gdi32)
            let (x, y, len) = (a[1] as u32 as i32, a[2] as u32 as i32, a[4] as u32 as usize);
            if gui.dc.font != 0 || gui.dc_direct {
                // The program's own font, into the paint bitmap in
                // call order, clipped to the client area.
                if gui.dc_surface < 0 || len > 512
                    || !gdi_coord(x) || !gdi_coord(y)
                {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                }
                let mut bytes = [0u8; 512];
                if !copy_from_user(process, a[3], &mut bytes[..len]) || !ascii(&bytes[..len]) {
                    return fail(state, ERROR_NOACCESS, 0);
                }
                gui.gdi_ops += 1;
                let (cw, ch) = (gui.dc_w, gui.dc_h);
                let o = dc_font(gui);
                let (text_c, bk_c, opaque) = (gui.dc.text, gui.dc.bk, gui.dc.bk_mode == 2);
                let pixels = dc_pixels(gui);
                font_draw(pixels, cw, ch, o, x, y, &bytes[..len],
                          text_c, bk_c, opaque, (0, 0, cw, ch));
                state.last_error = 0;
                return 1;
            }
            if a[0] != HDC || !gui.painting || len > 80 || gui.text_count >= 64
                || !(0..client_w_of(gui)).contains(&x) || !(0..client_h_of(gui)).contains(&y) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let mut bytes = [0u8; 80];
            if !copy_from_user(process, a[3], &mut bytes[..len]) || !ascii(&bytes[..len]) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            gui.texts[gui.text_count] = GuiText {
                x, y, len, bytes,
                color: colorref_pixel(gui.dc.text) & 0xff_ffff,
                bk: colorref_pixel(gui.dc.bk) & 0xff_ffff,
                opaque: gui.dc.bk_mode == 2,
            };
            gui.text_count += 1; state.last_error = 0; 1
        }
        32 => { // Rectangle: the selected pen/brush, or Flow accent
            let (l, t, r, b) = (a[1] as u32 as i32, a[2] as u32 as i32,
                                a[3] as u32 as i32, a[4] as u32 as i32);
            if gui.dc_surface < 0 || r <= l || b <= t
                || ![l, t, r, b].iter().all(|&v| gdi_coord(v))
                || (!gui.dc.custom && !gui.dc_direct && (gui.rect_count >= 64
                    || l < 0 || t < 0 || r > client_w_of(gui) || b > client_h_of(gui))) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            if gui.dc.custom || gui.dc_direct {
                gui.gdi_ops += 1;
                let (cw, ch) = (gui.dc_w, gui.dc_h);
                let pen = gdi_object(gui, gui.dc.pen).unwrap_or(NO_GDI);
                let brush = gdi_object(gui, gui.dc.brush).unwrap_or(NO_GDI);
                let pixels = dc_pixels(gui);
                gdi_fill(pixels, cw, ch, l, t, r, b, brush);
                if pen.style != PS_NULL {
                    for i in 0..pen.width.max(1) {
                        if l + i >= r - i || t + i >= b - i { break; }
                        let c = colorref_pixel(pen.color);
                        for x in l + i..r - i {
                            if gdi_dash(pen.style, x - l) {
                                gdi_put(pixels, cw, ch, x, t + i, c);
                                gdi_put(pixels, cw, ch, x, b - 1 - i, c);
                            }
                        }
                        for y in t + i..b - i {
                            if gdi_dash(pen.style, y - t) {
                                gdi_put(pixels, cw, ch, l + i, y, c);
                                gdi_put(pixels, cw, ch, r - 1 - i, y, c);
                            }
                        }
                    }
                }
            } else {
                gui.rects[gui.rect_count] = (l, t, r, b);
                gui.rect_count += 1;
            }
            state.last_error = 0; 1
        }
        33 | 255 => { // GetWindowTextA/W(hwnd, buffer, maxCount)
            let max = a[2] as u32 as i32;
            if !gui.exists || max <= 0 { return fail(state, ERROR_INVALID_PARAMETER, 0); }
            let mut text = [0u8; 2048];
            let len = if a[0] == HWND {
                text[..gui.title_len].copy_from_slice(&gui.title[..gui.title_len]);
                gui.title_len
            } else if let Some(slot) = find_control(gui, a[0]) {
                let c = &gui.controls[slot];
                // A dropdown list's text is its chosen item; a list
                // box has no window text, its items are not text.
                let mut dtp_text = [0u8; 160];
                let dtp_len = if c.kind == GUI_DTP {
                    gui_dtp_render(c, false, &mut dtp_text).0
                } else { 0 };
                let shown: &[u8] = match c.kind {
                    GUI_DTP => &dtp_text[..dtp_len],
                    GUI_LIST | GUI_STATUS | GUI_SPIN | GUI_TAB | GUI_LISTVIEW | GUI_TREE | GUI_SCROLLBAR | GUI_MONTHCAL | GUI_TOOLBAR => &[],
                    GUI_COMBO if c.sel >= 0 => gui_item(c, c.sel as usize),
                    GUI_COMBO => &[],
                    _ => &c.text[..c.text_len],
                };
                text[..shown.len()].copy_from_slice(shown);
                shown.len()
            } else {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            };
            if operation == 255 {
                let Some(n) = put_wide(process, a[1], &text[..len], max as usize)
                else { return fail(state, ERROR_NOACCESS, 0); };
                state.last_error = 0;
                return n as u64;
            }
            if gui_has_arabic(&text[..len]) {
                return fail(state, ERROR_NO_UNICODE_TRANSLATION, 0);
            }
            let copied = len.min(max as usize - 1);
            text[copied] = 0;
            // Whole output range checked by copy_to_user against the
            // caller's writable regions before a byte is written.
            if !copy_to_user(process, a[1], &text[..copied + 1]) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            state.last_error = 0; copied as u64
        }
        34 | 256 => { // SetWindowTextA/W(hwnd, string)
            if !gui.exists { return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0); }
            let slot = find_control(gui, a[0]);
            if a[0] != HWND && slot.is_none() {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            if slot.is_some_and(|i| matches!(gui.controls[i].kind, GUI_LIST | GUI_COMBO | GUI_STATUS | GUI_SPIN | GUI_TAB | GUI_LISTVIEW | GUI_TREE | GUI_SCROLLBAR | GUI_MONTHCAL | GUI_TOOLBAR | GUI_DTP)) {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            let multiline = slot.is_some_and(|i| gui.controls[i].multiline);
            let mut text = [0u8; 2048];
            let len = if a[1] == 0 { 0 } else if operation == 256 {
                let bound = if multiline { 2047 }
                    else if slot.is_some() { 127 } else { 95 };
                match user_wide_utf8(process, a[1], &mut text[..bound],
                                     multiline, false) {
                    Ok(n) => n,
                    Err(why) => return fail(state, why, 0),
                }
            } else {
                let bound = if multiline { 2048 }
                    else if slot.is_some() { 64 } else { 48 };
                let Some(n) = user_string(process, a[1], &mut text[..bound]) else {
                    return fail(state, ERROR_NOACCESS, 0);
                };
                let Some(n) = control_text(&mut text, n, multiline) else {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                };
                n
            };
            // Arabic belongs in a Unicode window; an ANSI one has no
            // code page here to hold it, so say so instead of lying.
            let unicode = slot.map_or(gui.unicode, |i| gui.controls[i].unicode);
            if gui_has_arabic(&text[..len]) && !unicode {
                return fail(state, ERROR_NO_UNICODE_TRANSLATION, 0);
            }
            match slot {
                Some(slot) => {
                    gui.controls[slot].text = text;
                    gui.controls[slot].text_len = len;
                    gui.controls[slot].caret = len;
                    gui.controls[slot].anchor = len;
                    // Text the program set whole is a fresh start:
                    // undo never reaches across it into a note the
                    // user already closed.
                    edit_history_clear(slot);
                    serial::write(b"win32 gui: SetWindowTextA control id=");
                    let id = gui.controls[slot].id;
                    if id < 0 { serial::write(b"-1"); } else { serial::num(id as u64); }
                    serial::write(b" length=");
                    serial::num(len as u64);
                    serial::write(b"\n");
                }
                None => {
                    gui.title = [0; 96];
                    gui.title[..len].copy_from_slice(&text[..len]);
                    gui.title_len = len;
                }
            }
            gui.generation += 1;
            state.last_error = 0; 1
        }
        35 => { // GetDlgItem(parent, id)
            let id = a[1] as u32 as i32;
            if !gui.exists || a[0] != HWND {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            match gui.controls.iter().enumerate().find(|(_, c)| c.used && c.id == id && id > 0) {
                Some((slot, c)) => { state.last_error = 0; control_handle(slot, c.generation) }
                None => fail(state, 1421, 0), // ERROR_CONTROL_ID_NOT_FOUND
            }
        }
        36 => { // SetFocus(hwnd or NULL) -> the previous focus
            if !gui.exists { return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0); }
            let ok = a[0] == 0 || a[0] == HWND || find_control(gui, a[0])
                .is_some_and(|i| operable(&gui.controls[i]));
            if !ok { return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0); }
            let previous = gui.focus;
            gui.focus = a[0];
            if let Some(slot) = find_control(gui, a[0]) {
                serial::write(b"win32 gui: SetFocus control id=");
                serial::num(gui.controls[slot].id as u64);
                serial::write(b"\n");
            }
            state.last_error = 0; previous
        }
        37 => gui.focus, // GetFocus
        38 | 257 => { // MessageBoxA/W(owner, text, caption)
            // Modal without blocking the kernel: the first call puts
            // the box up and the trampoline yields in ring 3 and asks
            // again until the desktop records IDOK.  The EXE sees one
            // ordinary blocking MessageBoxA.
            if gui.modal.result != 0 {
                let result = gui.modal.result;
                gui.modal = NO_MODAL;
                state.last_error = 0;
                return result;
            }
            if gui.modal.active { return MESSAGE_BOX_WAIT; }
            if !gui.exists || !gui.visible || a[0] != HWND {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            // MB_OK, or MB_YESNO with either default button; icons
            // and every other button set are refused by name.
            let kind = a[3] as u32;
            if !matches!(kind, 0 | 4 | 0x104) {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            let mut text = [0u8; 192];
            let mut caption = [0u8; 96];
            let (text_len, caption_len) = if operation == 257 {
                match (user_wide_utf8(process, a[1], &mut text[..191], false, false),
                       user_wide_utf8(process, a[2], &mut caption[..95], false, false)) {
                    (Ok(t), Ok(c)) => (t, c),
                    (Err(why), _) | (_, Err(why)) => return fail(state, why, 0),
                }
            } else {
                let (Some(t), Some(c)) = (
                    user_string(process, a[1], &mut text[..64]),
                    user_string(process, a[2], &mut caption[..48]),
                ) else {
                    return fail(state, ERROR_NOACCESS, 0);
                };
                if !ascii(&text[..t]) || !ascii(&caption[..c]) {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                }
                (t, c)
            };
            if text_len == 0 || caption_len == 0 {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            gui.modal = Modal {
                active: true, result: 0, pressed: 0,
                yesno: kind != 0, default_no: kind == 0x104,
                caption, caption_len, text, text_len,
            };
            gui.generation += 1;
            serial::write(if kind == 0 { b"win32 gui: MessageBoxA MB_OK '".as_slice() } else { b"win32 gui: MessageBoxA MB_YESNO '" });
            if operation == 38 { serial::write(&caption[..caption_len]); }
            serial::write(b"' up, owner modal\n");
            MESSAGE_BOX_WAIT
        }
        72 => { // SetTimer(hwnd, id, elapse ms, NULL callback)
            // Window timers only, no callback: WM_TIMER to the
            // WndProc, at the 100 Hz tick (10 ms granularity, so a
            // 16 ms request is 20 ms; named, not hidden).  Setting
            // an existing id resets it, as on Windows.
            if !gui.exists || a[0] != HWND {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            if a[1] == 0 || a[3] != 0 || !(1..=60_000).contains(&(a[2] as u32)) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let every = ((a[2] as u64) + 9) / 10;
            let slot = gui.timers.iter().position(|t| t.0 == a[1])
                .or_else(|| gui.timers.iter().position(|t| t.0 == 0));
            let Some(slot) = slot else {
                return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
            };
            gui.timers[slot] = (a[1], every, TICKS.load(Ordering::SeqCst) + every);
            serial::write(b"win32 gui: SetTimer id=");
            serial::num(a[1]); serial::write(b" ms=");
            serial::num(a[2] as u32 as u64); serial::write(b"\n");
            state.last_error = 0; a[1]
        }
        73 => { // KillTimer(hwnd, id)
            if !gui.exists || a[0] != HWND {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            match gui.timers.iter().position(|t| t.0 == a[1] && a[1] != 0) {
                Some(slot) => { gui.timers[slot] = (0, 0, 0); state.last_error = 0; 1 }
                None => fail(state, ERROR_INVALID_PARAMETER, 0),
            }
        }
        74 | 258 => { // GetWindowTextLengthA/W(hwnd)
            if !gui.exists { return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0); }
            let len = if a[0] == HWND { gui.title_len }
                else if let Some(slot) = find_control(gui, a[0]) {
                    let c = &gui.controls[slot];
                    match c.kind {
                        GUI_DTP => gui_dtp_render(c, false, &mut [0u8; 160]).0,
                        GUI_LIST | GUI_TAB | GUI_LISTVIEW | GUI_TREE | GUI_MONTHCAL | GUI_TOOLBAR => 0,
                        GUI_COMBO if c.sel >= 0 => gui_item(c, c.sel as usize).len(),
                        GUI_COMBO => 0,
                        _ => c.text_len,
                    }
                }
                else { return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0); };
            {
                // Characters for W, from the same text the length named.
                let bytes: &[u8] = if a[0] == HWND { &gui.title[..gui.title_len] }
                    else if let Some(slot) = find_control(gui, a[0]) {
                        let c = &gui.controls[slot];
                        match c.kind {
                            GUI_DTP => &[],
                            GUI_LIST | GUI_TAB | GUI_LISTVIEW | GUI_TREE | GUI_MONTHCAL | GUI_TOOLBAR => &[],
                            GUI_COMBO if c.sel >= 0 => gui_item(c, c.sel as usize),
                            GUI_COMBO => &[],
                            _ => &c.text[..c.text_len],
                        }
                    } else { &[] };
                if operation == 74 && gui_has_arabic(bytes) {
                    return fail(state, ERROR_NO_UNICODE_TRANSLATION, 0);
                }
                state.last_error = 0;
                return if operation == 258 && !bytes.is_empty() {
                    char_count(bytes) as u64
                }
                       else { len as u64 };
            }
        }
        76 => { // GetClientRect(hwnd, RECT*)
            if !gui.exists { return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0); }
            let (w, h) = if a[0] == HWND { (client_w_of(gui), client_h_of(gui)) }
                else if let Some(slot) = find_control(gui, a[0]) {
                    (gui.controls[slot].w, gui.controls[slot].h)
                } else { return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0); };
            let mut rect = [0u8; 16];
            rect[8..12].copy_from_slice(&w.to_le_bytes());
            rect[12..16].copy_from_slice(&h.to_le_bytes());
            if !copy_to_user(process, a[1], &rect) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            state.last_error = 0; 1
        }
        89 | 259 => send_message(process, state, a[0], a[1] as u32, a[2], a[3],
                                 operation == 259),
        90 | 260 => { // PostMessageA/W(hwnd, message, wParam, lParam)
            // To the program's own top-level window, for the messages
            // a program may really post itself here: WM_COMMAND,
            // WM_CLOSE, WM_PAINT and its own WM_USER/WM_APP range.
            // Input, quit and system messages are not forgeable.
            let message = a[1] as u32;
            if !gui.exists || a[0] != HWND {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            if !(matches!(message, WM_COMMAND | WM_CLOSE | WM_PAINT)
                || (0x0400..=0xbfff).contains(&message))
            {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            if gui.queue_len >= gui.queue.len() {
                return fail(state, 1816, 0); // ERROR_NOT_ENOUGH_QUOTA
            }
            enqueue(gui, HWND, message, a[2], a[3], 0);
            state.last_error = 0; 1
        }
        91 => { // EnableWindow(control, enable) -> was disabled
            // Controls only, plainly: disabling the one top-level
            // window would strand the user in front of a live-looking
            // window nothing can close, so it is refused by name.
            let Some(slot) = find_control(gui, a[0]) else {
                let why = if a[0] == HWND && gui.exists {
                    ERROR_NOT_SUPPORTED
                } else { ERROR_INVALID_WINDOW_HANDLE };
                return fail(state, why, 0);
            };
            let was = !gui.controls[slot].enabled;
            gui.controls[slot].enabled = a[1] as u32 != 0;
            if !gui.controls[slot].enabled {
                if gui.focus == a[0] { gui.focus = HWND; }
                if gui.pressed == a[0] { gui.pressed = 0; }
            }
            gui.generation += 1;
            state.last_error = 0; was as u64
        }
        92 => { // IsWindowEnabled
            if gui.exists && a[0] == HWND { state.last_error = 0; return 1; }
            match find_control(gui, a[0]) {
                Some(slot) => { state.last_error = 0; gui.controls[slot].enabled as u64 }
                None => fail(state, ERROR_INVALID_WINDOW_HANDLE, 0),
            }
        }
        93 | 94 => { // CheckDlgButton / IsDlgButtonChecked
            if !gui.exists || a[0] != HWND {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            let id = a[1] as u32 as i32;
            let Some(slot) = gui.controls.iter().position(|c| c.used && c.id == id && id > 0)
            else { return fail(state, 1421, 0); };
            if !checkable(&gui.controls[slot]) {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            if operation == 94 {
                state.last_error = 0;
                return gui.controls[slot].checked as u64;
            }
            if a[2] as u32 > 1 { // no three-state buttons exist here
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            set_checked(gui, slot, a[2] as u32 == 1);
            state.last_error = 0; 1
        }
        95 => { // CheckRadioButton(hwnd, first, last, check)
            if !gui.exists || a[0] != HWND {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            let (first, last, check) = (a[1] as u32 as i32, a[2] as u32 as i32,
                                        a[3] as u32 as i32);
            let target = gui.controls.iter().position(|c| {
                c.used && c.id == check && c.kind == GUI_BUTTON
                    && matches!(c.button, 4 | 9)
            });
            if !(first <= check && check <= last) || target.is_none() {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            for c in gui.controls.iter_mut() {
                if c.used && c.kind == GUI_BUTTON && matches!(c.button, 4 | 9)
                    && (first..=last).contains(&c.id)
                {
                    c.checked = c.id == check;
                }
            }
            gui.generation += 1;
            state.last_error = 0; 1
        }
        96 | 261 => { // SendDlgItemMessageA/W(hwnd, id, message, w, l)
            if !gui.exists || a[0] != HWND {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            let id = a[1] as u32 as i32;
            let Some((slot, c)) = gui.controls.iter().enumerate()
                .find(|(_, c)| c.used && c.id == id && id > 0)
            else { return fail(state, 1421, 0); };
            let handle = control_handle(slot, c.generation);
            send_message(process, state, handle, a[2] as u32, a[3], a[4],
                         operation == 261)
        }
        97 => { // IsWindowVisible
            if gui.exists && a[0] == HWND {
                state.last_error = 0; return gui.visible as u64;
            }
            match find_control(gui, a[0]) {
                Some(slot) => {
                    state.last_error = 0;
                    (gui.visible && gui.controls[slot].visible) as u64
                }
                None => fail(state, ERROR_INVALID_WINDOW_HANDLE, 0),
            }
        }
        98 => { // GetDlgCtrlID
            match find_control(gui, a[0]) {
                Some(slot) => {
                    state.last_error = 0;
                    gui.controls[slot].id as i64 as u64
                }
                None => fail(state, ERROR_INVALID_WINDOW_HANDLE, 0),
            }
        }
        266 => { // IsWindowUnicode
            if gui.exists && a[0] == HWND {
                state.last_error = 0; return gui.unicode as u64;
            }
            match find_control(gui, a[0]) {
                Some(slot) => {
                    state.last_error = 0;
                    gui.controls[slot].unicode as u64
                }
                None => fail(state, ERROR_INVALID_WINDOW_HANDLE, 0),
            }
        }
        267 | 268 => { // MoveWindow / SetWindowPos
            if !gui.exists { return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0); }
            let arg = |i: usize| a[i] as u32 as i32;
            let (mut x, mut y, mut w, mut h, redraw, show, hide) = if operation == 267 {
                (arg(1), arg(2), arg(3), arg(4), a[5] as u32 != 0, false, false)
            } else {
                let flags = a[6] as u32;
                // NOSIZE/NOMOVE/NOZORDER/NOREDRAW/FRAMECHANGED/
                // SHOWWINDOW/HIDEWINDOW.  Z order, activation and
                // async positioning do not exist for one window and
                // are refused, never silently dropped.
                if flags & !0x00ef != 0 || flags & 0x40 != 0 && flags & 0x80 != 0
                    || (a[1] != 0 && flags & 0x0004 == 0)
                {
                    return fail(state, ERROR_NOT_SUPPORTED, 0);
                }
                (arg(2), arg(3), arg(4), arg(5), flags & 0x0008 == 0,
                 flags & 0x0040 != 0, flags & 0x0080 != 0)
            };
            let flags = if operation == 268 { a[6] as u32 } else { 0 };
            if let Some(slot) = find_control(gui, a[0]) {
                let c = gui.controls[slot];
                if flags & 0x0002 != 0 { (x, y) = (c.x, c.y); }
                if flags & 0x0001 != 0 { (w, h) = (c.w, c.h); }
                // A control may sit partly outside its parent, as
                // on Windows; the compositor clips it there.  Wild
                // geometry is refused whole.
                if !(-GUI_MAX_W..=GUI_MAX_W).contains(&x)
                    || !(-GUI_MAX_H..=GUI_MAX_H).contains(&y)
                    || !(1..=GUI_MAX_W).contains(&w) || !(1..=GUI_MAX_H).contains(&h)
                {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                }
                let c = &mut gui.controls[slot];
                (c.x, c.y, c.w, c.h) = (x, y, w, h);
                c.open = false;
                if show { c.visible = true; }
                if hide { c.visible = false; }
                if redraw { gui.generation += 1; }
                state.last_error = 0; return 1;
            }
            if a[0] != HWND { return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0); }
            if gui.modal.active || gui.dialog.active || gui.color.active || gui.font.active {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            if flags & 0x0002 != 0 { (x, y) = (gui.x, gui.y); }
            if flags & 0x0001 != 0 { (w, h) = (gui.w, gui.h); }
            if !(-GUI_MAX_W..=GUI_MAX_W).contains(&x) || !(0..=GUI_MAX_H).contains(&y)
                || !(GUI_MIN_W..=GUI_MAX_W).contains(&w)
                || !(GUI_MIN_H..=GUI_MAX_H).contains(&h)
            {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            // Positioning it by hand is no longer a maximised or
            // snapped rectangle, whatever rectangle was asked for;
            // that rectangle is the normal one from then on.
            gui.zoomed = false;
            gui.placement = PLACE_NORMAL;
            gui.restore = (x, y, w, h);
            if show { gui.visible = true; }
            if hide { gui.visible = false; gui.minimized_by_win_m = false; }
            apply_geometry(gui, x, y, w, h, redraw);
            if redraw { gui.generation += 1; }
            state.last_error = 0; 1
        }
        269 => { // GetWindowRect(hwnd, RECT*), screen coordinates
            if !gui.exists { return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0); }
            let (x, y, w, h) = if a[0] == HWND { (gui.x, gui.y, gui.w, gui.h) }
                else if let Some(slot) = find_control(gui, a[0]) {
                    let c = &gui.controls[slot];
                    (gui.x + c.x, gui.y + TITLE_H + menu_h(gui) + c.y, c.w, c.h)
                } else { return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0); };
            let mut rect = [0u8; 16];
            for (i, v) in [x, y, x + w, y + h].iter().enumerate() {
                rect[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
            if !copy_to_user(process, a[1], &rect) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            state.last_error = 0; 1
        }
        270 => { // IsZoomed
            if !gui.exists || a[0] != HWND {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            state.last_error = 0; gui.zoomed as u64
        }
        271 => { // SetCapture: the one top-level window only
            if !gui.exists || a[0] != HWND {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            if gui.modal.active || gui.dialog.active || gui.color.active || gui.font.active {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            let was = if gui.capture { HWND } else { 0 };
            gui.capture = true;
            state.last_error = 0; was
        }
        272 => { // ReleaseCapture
            if !gui.capture { return fail(state, ERROR_INVALID_PARAMETER, 0); }
            gui.capture = false;
            enqueue(gui, HWND, WM_CAPTURECHANGED, 0, 0, 0);
            state.last_error = 0; 1
        }
        273 => { state.last_error = 0; if gui.capture { HWND } else { 0 } }
        274 => { // GetCursorPos(POINT*), screen coordinates
            let mut point = [0u8; 8];
            point[..4].copy_from_slice(&gui.cursor.0.to_le_bytes());
            point[4..].copy_from_slice(&gui.cursor.1.to_le_bytes());
            if !copy_to_user(process, a[0], &point) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            state.last_error = 0; 1
        }
        275 | 276 => { // ScreenToClient / ClientToScreen
            // The top window, or any control: a toolbar program
            // turns rcButton into screen place for its menu.
            let origin = if gui.exists && a[0] == HWND {
                Some((0, 0))
            } else if gui.exists {
                find_control(gui, a[0])
                    .map(|slot| (gui.controls[slot].x, gui.controls[slot].y))
            } else { None };
            let Some((cx, cy)) = origin else {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            };
            let mut point = [0u8; 8];
            if !copy_from_user(process, a[1], &mut point) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            let (x, y) = (dword(&point, 0) as i32, dword(&point, 4) as i32);
            let (ox, oy) = (gui.x + cx, gui.y + TITLE_H + menu_h(gui) + cy);
            let (x, y) = if operation == 275 { (x - ox, y - oy) } else { (x + ox, y + oy) };
            point[..4].copy_from_slice(&x.to_le_bytes());
            point[4..].copy_from_slice(&y.to_le_bytes());
            if !copy_to_user(process, a[1], &point) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            state.last_error = 0; 1
        }
        277 => { state.last_error = 0; 500 } // GetDoubleClickTime
        278 => { // IsIconic
            if !gui.exists || a[0] != HWND {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            state.last_error = 0; gui.minimized as u64
        }
        _ => fail(state, ERROR_NOT_SUPPORTED, 0),
    }
}

/// The EDIT messages an ordinary program's Edit menu sends:
/// EM_GETSEL/EM_SETSEL, EM_REPLACESEL, WM_CUT/WM_COPY/WM_PASTE/
/// WM_CLEAR over the system clipboard, and the undo set
/// (EM_CANUNDO/EM_UNDO/WM_UNDO/EM_EMPTYUNDOBUFFER, with Flow's EDIT
/// also answering EM_REDO/EM_CANREDO so a menu can offer both
/// directions truthfully).  A real change notifies the
/// parent with EN_CHANGE, as the user's own typing does, so a menu
/// paste is unsaved work and not a silent one.
fn edit_message(process: usize, state: &mut State, slot: usize,
                message: u32, w: u64, l: u64, wide: bool) -> u64 {
    // A replacement string is read and checked whole first.
    let mut text = [0u8; 2048];
    let text_len = if message == 0x00c2 {
        if l == 0 { 0 } else if wide {
            match user_wide_utf8(process, l, &mut text[..2047],
                                 state.gui.controls[slot].multiline, false) {
                Ok(n) => n,
                Err(why) => return fail(state, why, 0),
            }
        } else {
            let Some(n) = user_string(process, l, &mut text) else {
                return fail(state, ERROR_NOACCESS, 0);
            };
            let Some(n) = control_text(&mut text, n, state.gui.controls[slot].multiline)
            else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            n
        }
    } else { 0 };
    if message == 0x00b0 {
        // EM_GETSEL: either pointer may be NULL, and both are
        // checked before either is written.
        if !dword_ok(process, w) || !dword_ok(process, l) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        let c = &state.gui.controls[slot];
        let (start, end) = gui_selection(c);
        let (start, end) = if wide {
            (char_count(&c.text[..start]), char_count(&c.text[..end]))
        } else { (start, end) };
        put_dword(process, w, start as u32);
        put_dword(process, l, end as u32);
        state.last_error = 0;
        return start as u64 | (end as u64) << 16;
    }
    let gui = &mut state.gui;
    let c = &mut gui.controls[slot];
    let (changed, answer) = match message {
        0x00b1 => { // EM_SETSEL: -1, 0 clears, 0, -1 selects all
            let (start, end) = (w as u32 as i32, l as u32 as i32);
            if start < 0 {
                c.anchor = c.caret.min(c.text_len);
                c.caret = c.anchor;
            } else if wide {
                c.anchor = byte_at_char(&c.text[..c.text_len], start as usize);
                c.caret = if end < 0 { c.text_len }
                    else { byte_at_char(&c.text[..c.text_len], end as usize) };
            } else {
                c.anchor = snap_boundary(&c.text[..c.text_len],
                                         (start as usize).min(c.text_len));
                c.caret = if end < 0 { c.text_len }
                    else { snap_boundary(&c.text[..c.text_len],
                                         (end as usize).min(c.text_len)) };
            }
            (false, 0)
        }
        0x00c2 => { // EM_REPLACESEL; its flag says whether undo may keep it
            let done = if w == 0 {
                let done = edit_insert(c, &text[..text_len]);
                if done { edit_history_clear(slot); }
                done
            } else {
                edit_change(slot, c, 0, false, |c| edit_insert(c, &text[..text_len]))
            };
            (done, 0)
        }
        0x00c6 => (false, edit_can_travel(slot, c, false) as u64), // EM_CANUNDO
        0x00c7 | 0x0304 => { // EM_UNDO / WM_UNDO
            let done = edit_travel(slot, c, false);
            (done, done as u64)
        }
        0x00cd => { edit_history_clear(slot); (false, 0) } // EM_EMPTYUNDOBUFFER
        0x0454 => { // EM_REDO
            let done = edit_travel(slot, c, true);
            (done, done as u64)
        }
        0x0455 => (false, edit_can_travel(slot, c, true) as u64), // EM_CANREDO
        0x0300 => (edit_change(slot, c, 0, false,
                       |c| edit_copy(c) && edit_delete_selection(c)), 0), // WM_CUT
        0x0301 => { edit_copy(c); (false, 0) } // WM_COPY
        0x0302 => (edit_change(slot, c, 0, false, edit_paste), 0), // WM_PASTE
        0x0303 => (edit_change(slot, c, 0, false, edit_delete_selection), 0), // WM_CLEAR
        _ => return fail(state, ERROR_NOT_SUPPORTED, 0),
    };
    gui.generation += 1;
    if changed {
        let (id, handle) = (gui.controls[slot].id,
                            control_handle(slot, gui.controls[slot].generation));
        enqueue_command(gui, id, EN_CHANGE, handle);
    }
    state.last_error = 0;
    answer
}

/// SendMessageA, bounded to what Flow's own window procedures really
/// answer: a control's text (WM_SETTEXT/WM_GETTEXT/
/// WM_GETTEXTLENGTH, the top-level title too) and a button's
/// BM_GETCHECK/BM_SETCHECK/BM_CLICK, and a list or combo box's own
/// item messages (list_message).  Sending an arbitrary message
/// into the program's own WndProc would need a ring-3 callback stub
/// this layer does not have, so that is refused, never faked;
/// PostMessageA is the door for the program's own messages.
fn send_message(process: usize, state: &mut State, hwnd: u64,
                message: u32, w: u64, l: u64, wide: bool) -> u64 {
    let mut args = [0u64; 16];
    match message {
        0x000c => { args[0] = hwnd; args[1] = l; // WM_SETTEXT
                    return gui_call(process, state, if wide { 256 } else { 34 }, &args); }
        0x000d => { args[0] = hwnd; args[1] = l; args[2] = w; // WM_GETTEXT
                    return gui_call(process, state, if wide { 255 } else { 33 }, &args); }
        0x000e => { args[0] = hwnd; // WM_GETTEXTLENGTH
                    return gui_call(process, state, if wide { 258 } else { 74 }, &args); }
        _ => {}
    }
    let gui = &mut state.gui;
    let Some(slot) = find_control(gui, hwnd) else {
        let why = if hwnd == HWND && gui.exists {
            ERROR_NOT_SUPPORTED
        } else { ERROR_INVALID_WINDOW_HANDLE };
        return fail(state, why, 0);
    };
    if matches!(gui.controls[slot].kind, GUI_LIST | GUI_COMBO) {
        return list_message(process, state, slot, message, w, l, wide);
    }
    if matches!(gui.controls[slot].kind, GUI_PROGRESS | GUI_TRACK) {
        return range_message(process, state, slot, message, w, l);
    }
    if matches!(gui.controls[slot].kind, GUI_STATUS | GUI_SPIN) {
        return status_spin_message(process, state, slot, message, w, l);
    }
    if gui.controls[slot].kind == GUI_TAB {
        return tab_message(process, state, slot, message, w, l);
    }
    if gui.controls[slot].kind == GUI_LISTVIEW {
        return listview_message(process, state, slot, message, w, l);
    }
    if gui.controls[slot].kind == GUI_TREE {
        return tree_message(process, state, slot, message, w, l);
    }
    if gui.controls[slot].kind == GUI_SCROLLBAR {
        return scroll_message(process, state, slot, message, w, l);
    }
    if gui.controls[slot].kind == GUI_MONTHCAL {
        return monthcal_message(process, state, slot, message, w, l);
    }
    if gui.controls[slot].kind == GUI_TOOLBAR {
        return toolbar_message(process, state, slot, message, w, l);
    }
    if gui.controls[slot].kind == GUI_DTP {
        return dtp_message(process, state, slot, message, w, l, wide);
    }
    if gui.controls[slot].kind == GUI_EDIT {
        return edit_message(process, state, slot, message, w, l, wide);
    }
    if gui.controls[slot].kind != GUI_BUTTON {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    match message {
        0x00f0 => { // BM_GETCHECK
            state.last_error = 0;
            gui.controls[slot].checked as u64
        }
        0x00f1 => { // BM_SETCHECK, BST_UNCHECKED or BST_CHECKED
            if !checkable(&gui.controls[slot]) {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            if w as u32 > 1 {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            set_checked(gui, slot, w as u32 == 1);
            state.last_error = 0; 0
        }
        0x00f5 => { // BM_CLICK
            if !gui.controls[slot].enabled || gui.controls[slot].button == 7 {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            button_click(gui, slot);
            state.last_error = 0; 0
        }
        _ => fail(state, ERROR_NOT_SUPPORTED, 0),
    }
}







/// Report list-view messages an ordinary program sends.  LVCOLUMN
/// and LVITEM are read whole at their x64 offsets and checked before
/// a byte moves; group, indent and callback masks are refused
/// rather than stored and ignored, and an LVIF_IMAGE index is
/// honoured only against the attached small list.
fn table_text_in(process: usize, at: u64, wide: bool, unicode: bool,
                 out: &mut [u8; 128]) -> Result<usize, u32> {
    if at == 0 { return Ok(0); }
    let n = if wide {
        user_wide_utf8(process, at, &mut out[..127], false, false)?
    } else {
        let n = user_string(process, at, &mut out[..64]).ok_or(ERROR_NOACCESS)?;
        if !ascii(&out[..n]) { return Err(ERROR_INVALID_PARAMETER); }
        n
    };
    if gui_has_arabic(&out[..n]) && !unicode { return Err(ERROR_INVALID_PARAMETER); }
    Ok(n)
}
fn table_text_out(process: usize, at: u64, max: i32, wide: bool,
                  text: &[u8]) -> Result<usize, u32> {
    if at == 0 || max <= 0 { return Err(ERROR_INVALID_PARAMETER); }
    if wide {
        return put_wide(process, at, text, max as usize).ok_or(ERROR_NOACCESS);
    }
    if gui_has_arabic(text) { return Err(ERROR_NO_UNICODE_TRANSLATION); }
    let n = text.len().min(max as usize - 1);
    let mut out = [0u8; 128];
    out[..n].copy_from_slice(&text[..n]);
    if !copy_to_user(process, at, &out[..n + 1]) { return Err(ERROR_NOACCESS); }
    Ok(n)
}
fn listview_message(process: usize, state: &mut State, slot: usize,
                    message: u32, w: u64, l: u64) -> u64 {
    let signed = |v: i32| v as i64 as u64;
    let index = w as u32 as i32;
    // Columns: LVCOLUMN mask/fmt/cx/pszText/cchTextMax/iSubItem.
    if matches!(message, 0x1019 | 0x101a | 0x101b | 0x105f | 0x1060 | 0x1061) {
        let wide = message >= 0x105f;
        let op = if wide { message - 0x105f } else { message - 0x1019 };
        let mut raw = [0u8; 40];
        if l == 0 || !copy_from_user(process, l, &mut raw) {
            return fail(state, ERROR_NOACCESS, if op == 2 { signed(-1) } else { 0 });
        }
        let mask = dword(&raw, 0);
        if mask == 0 || mask & !0x000f != 0 {
            return fail(state, ERROR_NOT_SUPPORTED, if op == 2 { signed(-1) } else { 0 });
        }
        let c = state.gui.controls[slot];
        let cols = gui_table_cols(&c);
        if op == 0 {
            if index < 0 || index as usize >= cols {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let col = index as usize;
            if mask & 4 != 0 {
                let mut t = [0u8; 128];
                let cell = gui_table_cell(&c, -1, col);
                t[..cell.len()].copy_from_slice(cell);
                if let Err(why) = table_text_out(process, word(&raw, 16),
                        dword(&raw, 24) as i32, wide, &t[..cell.len()]) {
                    return fail(state, why, 0);
                }
            }
            if mask & 1 != 0 { raw[4..8].copy_from_slice(&gui_table_align(&c, col).to_le_bytes()); }
            if mask & 2 != 0 { raw[8..12].copy_from_slice(&c.parts[col].to_le_bytes()); }
            if mask & 8 != 0 { raw[28..32].copy_from_slice(&(col as i32).to_le_bytes()); }
            if !copy_to_user(process, l, &raw) { return fail(state, ERROR_NOACCESS, 0); }
            state.last_error = 0; return 1;
        }
        let mut text = [0u8; 128];
        let text_len = if mask & 4 != 0 {
            match table_text_in(process, word(&raw, 16), wide, c.unicode, &mut text) {
                Ok(n) => n,
                Err(why) => return fail(state, why, if op == 2 { signed(-1) } else { 0 }),
            }
        } else { 0 };
        let fmt = dword(&raw, 4);
        if mask & 1 != 0 && fmt > 2 {
            return fail(state, ERROR_NOT_SUPPORTED, if op == 2 { signed(-1) } else { 0 });
        }
        if op == 2 {
            if index < 0 || index as usize > cols || cols >= 6 {
                return fail(state, ERROR_INVALID_PARAMETER, signed(-1));
            }
            let col = index as usize;
            let width = if mask & 2 != 0 { dword(&raw, 8) as i32 } else { 120 };
            let used: i32 = c.parts[..cols].iter().sum();
            if !(40..=c.w).contains(&width) || used + width > c.w {
                return fail(state, ERROR_INVALID_PARAMETER, signed(-1));
            }
            let rows = gui_table_rows_count(&c);
            let g = &mut state.gui;
            let control = &mut g.controls[slot];
            let ok = table_rebuild(control, cols + 1, rows, &|row, at| {
                if at == col { if row < 0 { &text[..text_len] } else { &[] } }
                else { gui_table_cell(&c, row, if at < col { at } else { at - 1 }) }
            });
            if !ok { return fail(state, ERROR_NOT_ENOUGH_MEMORY, signed(-1)); }
            control.parts.copy_within(col..cols, col + 1);
            control.parts[col] = width;
            let low = c.spin_flags & ((1u32 << (col * 2)) - 1);
            control.spin_flags = low | ((c.spin_flags & !((1u32 << (col * 2)) - 1)) << 2)
                | (if mask & 1 != 0 { fmt } else { 0 } << (col * 2));
            g.generation += 1; state.last_error = 0; return col as u64;
        }
        if index < 0 || index as usize >= cols {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        }
        let col = index as usize;
        if mask & 2 != 0 {
            let width = dword(&raw, 8) as i32;
            let used: i32 = c.parts[..cols].iter().sum();
            if !(40..=c.w).contains(&width) || used - c.parts[col] + width > c.w {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            state.gui.controls[slot].parts[col] = width;
        }
        if mask & 4 != 0 {
            let rows = gui_table_rows_count(&c);
            let control = &mut state.gui.controls[slot];
            if !table_rebuild(control, cols, rows, &|row, at| {
                if row < 0 && at == col { &text[..text_len] }
                else { gui_table_cell(&c, row, at) }
            }) { return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0); }
        }
        if mask & 1 != 0 {
            let f = &mut state.gui.controls[slot].spin_flags;
            *f = (*f & !(3 << (col * 2))) | (fmt << (col * 2));
        }
        state.gui.generation += 1; state.last_error = 0; return 1;
    }
    // Items and item text: LVITEM mask/iItem/iSubItem/state/
    // stateMask/pszText/cchTextMax/iImage/lParam.
    if matches!(message, 0x1005 | 0x1006 | 0x1007 | 0x104b | 0x104c | 0x104d
                | 0x102d | 0x102e | 0x1073 | 0x1074 | 0x102b) {
        let wide = matches!(message, 0x104b | 0x104c | 0x104d | 0x1073 | 0x1074);
        let insert = matches!(message, 0x1007 | 0x104d);
        let mut raw = [0u8; 48];
        if l == 0 || !copy_from_user(process, l, &mut raw) {
            return fail(state, ERROR_NOACCESS, if insert { signed(-1) } else { 0 });
        }
        let c = state.gui.controls[slot];
        let (cols, rows) = (gui_table_cols(&c), gui_table_rows_count(&c));
        if message == 0x102b { // LVM_SETITEMSTATE, -1 for every row
            let (want, mask) = (dword(&raw, 12), dword(&raw, 16));
            if index < -1 || (index >= 0 && index as usize >= rows)
                || !table_state_ok(want, mask, rows, c.sorted, index) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            if mask != 0 {
                table_set_states(&mut state.gui, slot, index, want, mask);
            }
            state.last_error = 0; return 1;
        }
        let text_only = matches!(message, 0x102d | 0x102e | 0x1073 | 0x1074);
        let mask = if text_only { 1 } else { dword(&raw, 0) };
        if mask == 0 || mask & !0x000f != 0 {
            return fail(state, ERROR_NOT_SUPPORTED, if insert { signed(-1) } else { 0 });
        }
        let item = if text_only { index } else { dword(&raw, 4) as i32 };
        let sub = dword(&raw, 8) as i32;
        let get = matches!(message, 0x1005 | 0x104b | 0x102d | 0x1073);
        if get {
            if item < 0 || item as usize >= rows || sub < 0 || sub as usize >= cols
                || (sub > 0 && mask & 2 != 0) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let mut copied = 0;
            if mask & 1 != 0 {
                let mut t = [0u8; 128];
                let cell = gui_table_cell(&c, item, sub as usize);
                t[..cell.len()].copy_from_slice(cell);
                match table_text_out(process, word(&raw, 24),
                        dword(&raw, 32) as i32, wide, &t[..cell.len()]) {
                    Ok(n) => copied = n,
                    Err(why) => return fail(state, why, 0),
                }
            }
            if text_only { state.last_error = 0; return copied as u64; }
            if mask & 8 != 0 {
                let st = table_state(&c, item as usize) & dword(&raw, 16);
                raw[12..16].copy_from_slice(&st.to_le_bytes());
            }
            if mask & 2 != 0 {
                let image = gui_table_row_image(&c, item as usize);
                raw[36..40].copy_from_slice(&image.to_le_bytes());
            }
            if mask & 4 != 0 {
                raw[40..48].copy_from_slice(&c.item_data[item as usize].to_le_bytes());
            }
            if !copy_to_user(process, l, &raw) { return fail(state, ERROR_NOACCESS, 0); }
            state.last_error = 0; return 1;
        }
        let mut text = [0u8; 128];
        let text_len = if mask & 1 != 0 {
            match table_text_in(process, word(&raw, 24), wide, c.unicode, &mut text) {
                Ok(n) => n,
                Err(why) => return fail(state, why, if insert { signed(-1) } else { 0 }),
            }
        } else { 0 };
        if mask & 8 != 0 && !table_state_ok(dword(&raw, 12), dword(&raw, 16),
                                            rows, c.sorted, item) {
            return fail(state, ERROR_INVALID_PARAMETER,
                        if insert { signed(-1) } else { 0 });
        }
        if mask & 2 != 0 && (sub != 0
            || !table_image_ok(&c, dword(&raw, 36) as i32)) {
            return fail(state, ERROR_INVALID_PARAMETER,
                        if insert { signed(-1) } else { 0 });
        }
        if insert {
            if cols == 0 || rows >= 48 || item < 0 || sub != 0 {
                return fail(state, ERROR_INVALID_PARAMETER, signed(-1));
            }
            let at = (item as usize).min(rows); // INT_MAX appends, as programs do
            let g = &mut state.gui;
            let control = &mut g.controls[slot];
            if !table_rebuild(control, cols, rows + 1, &|row, col| {
                if row == at as i32 { if col == 0 { &text[..text_len] } else { &[] } }
                else { gui_table_cell(&c, if row < at as i32 { row } else { row - 1 }, col) }
            }) { return fail(state, ERROR_NOT_ENOUGH_MEMORY, signed(-1)); }
            control.item_data.copy_within(at..rows, at + 1);
            control.item_data[at] = if mask & 4 != 0 { word(&raw, 40) } else { 0 };
            table_shift_images(control, at, true, rows);
            if mask & 2 != 0 {
                table_set_row_image(control, at, dword(&raw, 36) as i32);
            }
            // Chosen and ticked rows keep their state, shifted;
            // the new row's own LVIF_STATE is applied as it is
            // born, with no change notification for a row that
            // did not exist a moment ago.
            for m in 0..2 {
                let bits = control.tree_meta[m];
                control.tree_meta[m] = (bits & ((1u64 << at) - 1))
                    | ((bits >> at) << (at + 1));
            }
            if control.sel >= at as i32 { control.sel += 1; }
            if control.anchor >= at { control.anchor += 1; }
            if mask & 8 != 0 {
                let (want, smask) = (dword(&raw, 12), dword(&raw, 16));
                if smask & 2 != 0 && want & 2 != 0 {
                    if control.sorted { control.tree_meta[0] = 0; }
                    control.tree_meta[0] |= 1u64 << at;
                    control.anchor = at;
                }
                if smask & 0xf000 != 0 && want & 0xf000 == 0x2000 {
                    control.tree_meta[1] |= 1u64 << at;
                }
                if smask & 1 != 0 && want & 1 != 0 {
                    control.sel = at as i32;
                    control.anchor = at;
                }
            }
            table_reveal(control);
            g.generation += 1;
            state.last_error = 0; return at as u64;
        }
        if item < 0 || item as usize >= rows || sub < 0 || sub as usize >= cols
            || (sub > 0 && mask & !1 != 0) {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        }
        if mask & 1 != 0 {
            let control = &mut state.gui.controls[slot];
            if !table_rebuild(control, cols, rows, &|row, col| {
                if row == item && col == sub as usize { &text[..text_len] }
                else { gui_table_cell(&c, row, col) }
            }) { return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0); }
        }
        if mask & 4 != 0 {
            state.gui.controls[slot].item_data[item as usize] = word(&raw, 40);
        }
        let image_changed = mask & 2 != 0
            && gui_table_row_image(&c, item as usize)
                != dword(&raw, 36) as i32;
        if mask & 2 != 0 {
            table_set_row_image(&mut state.gui.controls[slot],
                                item as usize, dword(&raw, 36) as i32);
        }
        state.gui.generation += 1;
        if image_changed {
            let st = table_state(&state.gui.controls[slot], item as usize);
            let lparam = state.gui.controls[slot].item_data[item as usize];
            enqueue_notify(&mut state.gui, slot, -101,
                           [item, 0, st as i32, st as i32, 2, 0, 0],
                           lparam);
        }
        if mask & 8 != 0 && dword(&raw, 16) != 0 {
            table_set_states(&mut state.gui, slot, item,
                             dword(&raw, 12), dword(&raw, 16));
        }
        state.last_error = 0; return 1;
    }
    let c = state.gui.controls[slot];
    let (cols, rows) = (gui_table_cols(&c), gui_table_rows_count(&c));
    state.last_error = 0;
    match message {
        0x1002 => { // GETIMAGELIST: LVSIL_SMALL only
            if index != 1 {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            match table_image_list(&c) {
                Some((slot, list)) => image_list_handle(slot, list.generation),
                None => 0,
            }
        }
        0x1003 => { // SETIMAGELIST: LVSIL_SMALL only, previous back
            if index != 1 {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            let previous = table_image_list(&c)
                .map_or(0, |(slot, list)| {
                    image_list_handle(slot, list.generation)
                });
            if l == 0 {
                state.gui.controls[slot].parts[7] = 0;
                state.gui.generation += 1;
                serial::write(b"win32 gui: LISTVIEW imagelist cleared\n");
                return previous;
            }
            let Some(list_slot) = find_image_list(l) else {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            };
            let list = unsafe { (*ptr::addr_of!(IMAGE_LISTS))[active_slot()][list_slot] };
            // A picture taller or wider than the row, or a list
            // too short for a row's index, is refused whole: the
            // old list stays and no row loses its picture.
            if list.cx > 24 || list.cy > 24
                || (0..rows).any(|row| {
                    let image = gui_table_row_image(&c, row);
                    image >= 0 && image as usize >= list.count
                }) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            state.gui.controls[slot].parts[7] = image_list_code(list_slot);
            state.gui.generation += 1;
            serial::write(b"win32 gui: LISTVIEW imagelist small ");
            serial::num(list.cx as u64); serial::write(b"x");
            serial::num(list.cy as u64); serial::write(b" count=");
            serial::num(list.count as u64); serial::write(b"\n");
            previous
        }
        0x1004 => rows as u64,
        0x1008 => { // DELETEITEM
            if index < 0 || index as usize >= rows {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let g = &mut state.gui;
            let control = &mut g.controls[slot];
            table_rebuild(control, cols, rows - 1, &|row, col| {
                gui_table_cell(&c, if row < index { row } else { row + 1 }, col)
            });
            control.item_data.copy_within(index as usize + 1..rows, index as usize);
            control.item_data[rows - 1] = 0;
            table_shift_images(control, index as usize, false, rows);
            // The surviving rows keep their chosen/ticked state;
            // the focus lands on the row that took the deleted
            // row's place, or the new last row.
            for m in 0..2 {
                let bits = control.tree_meta[m];
                control.tree_meta[m] = (bits & ((1u64 << index) - 1))
                    | ((bits >> (index + 1)) << index);
            }
            if control.sel == index {
                control.sel = if rows > 1 {
                    index.min(rows as i32 - 2)
                } else { -1 };
            } else if control.sel > index { control.sel -= 1; }
            if control.anchor > index as usize { control.anchor -= 1; }
            if rows > 1 && control.anchor >= rows - 1 {
                control.anchor = rows - 2;
            }
            table_reveal(control);
            g.generation += 1; 1
        }
        0x1009 => { // DELETEALLITEMS keeps the columns
            let g = &mut state.gui;
            let control = &mut g.controls[slot];
            table_rebuild(control, cols, 0, &|row, col| gui_table_cell(&c, row, col));
            control.sel = -1; control.top = 0; control.anchor = 0;
            control.tree_meta = [0; GUI_MAX_ITEMS];
            control.item_data = [0; GUI_MAX_ITEMS];
            g.generation += 1; 1
        }
        0x100c => { // GETNEXTITEM: all, focused, selected, or both
            let flags = l as u32;
            if flags & !3 != 0 || index < -1 {
                return fail(state, ERROR_NOT_SUPPORTED, signed(-1));
            }
            let next = (index + 1..rows as i32).find(|&i| {
                (flags & 1 == 0 || c.sel == i)
                    && (flags & 2 == 0 || gui_table_selected(&c, i as usize))
            }).unwrap_or(-1);
            signed(next)
        }
        0x100e | 0x1038 => { // GETITEMRECT / GETSUBITEMRECT
            let mut raw = [0u8; 16];
            if index < 0 || index as usize >= rows || l == 0
                || !copy_from_user(process, l, &mut raw) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let sub = if message == 0x1038 { dword(&raw, 4) as i32 } else { 0 };
            if sub < 0 || sub as usize >= cols.max(1) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let left: i32 = c.parts[..sub as usize].iter().sum();
            let width = if message == 0x1038 { c.parts[sub as usize] }
                else { c.parts[..cols].iter().sum() };
            let top = GUI_TABLE_HEAD_H + 3
                + (index - c.top as i32) * GUI_ROW_H;
            let rect = [left, top, left + width, top + GUI_ROW_H];
            for i in 0..4 { raw[i*4..i*4+4].copy_from_slice(&rect[i].to_le_bytes()); }
            if !copy_to_user(process, l, &raw) { return fail(state, ERROR_NOACCESS, 0); }
            1
        }
        0x1012 | 0x1039 => { // HITTEST / SUBITEMHITTEST
            let mut raw = [0u8; 20];
            if l == 0 || !copy_from_user(process, l, &mut raw) {
                return fail(state, ERROR_NOACCESS, signed(-1));
            }
            let (x, y) = (dword(&raw, 0) as i32, dword(&raw, 4) as i32);
            let mut found = -1i32;
            let mut sub = -1i32;
            if y >= GUI_TABLE_HEAD_H + 3 && x >= 0 {
                let row = ((y - GUI_TABLE_HEAD_H - 3) / GUI_ROW_H) as usize;
                if row < gui_table_visible(&c) && c.top + row < rows {
                    let mut left = 0;
                    for col in 0..cols {
                        if x >= left && x < left + c.parts[col] {
                            found = (c.top + row) as i32; sub = col as i32; break;
                        }
                        left += c.parts[col];
                    }
                }
            }
            // LVHT_ONITEMSTATEICON on the box, LVHT_ONITEMICON
            // on the row's picture, LVHT_ONITEMLABEL on the rest
            // of the row, LVHT_NOWHERE off it.
            let icon = table_image_list(&c).map(|(_, list)| list.cx);
            let flags = if found < 0 { 1u32 }
                else if gui_table_checkboxes(&c) && x < 34 { 8 }
                else if sub == 0 && icon.is_some_and(|cx| {
                    let at = gui_table_icon_x(&c);
                    x >= at && x < at + cx
                        && gui_table_row_image(&c, found as usize) >= 0
                }) { 2 }
                else { 4 };
            raw[8..12].copy_from_slice(&flags.to_le_bytes());
            raw[12..16].copy_from_slice(&found.to_le_bytes());
            raw[16..20].copy_from_slice(&sub.to_le_bytes());
            if !copy_to_user(process, l, &raw) { return fail(state, ERROR_NOACCESS, signed(-1)); }
            signed(found)
        }
        0x1013 => { // ENSUREVISIBLE
            if index < 0 || index as usize >= rows {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let control = &mut state.gui.controls[slot];
            let visible = gui_table_visible(control);
            if (index as usize) < control.top { control.top = index as usize; }
            if index as usize >= control.top + visible {
                control.top = index as usize + 1 - visible;
            }
            state.gui.generation += 1; 1
        }
        0x101c => { // DELETECOLUMN
            if index < 0 || index as usize >= cols {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let col = index as usize;
            let g = &mut state.gui;
            let control = &mut g.controls[slot];
            if cols == 1 {
                control.text_len = 0; control.part_count = 0; control.sel = -1;
                control.top = 0; control.anchor = 0;
                control.tree_meta = [0; GUI_MAX_ITEMS];
                control.item_data = [0; GUI_MAX_ITEMS];
            } else {
                table_rebuild(control, cols - 1, rows, &|row, at| {
                    gui_table_cell(&c, row, if at < col { at } else { at + 1 })
                });
            }
            control.parts.copy_within(col + 1..cols, col);
            control.parts[cols - 1] = 0;
            let low = c.spin_flags & ((1u32 << (col * 2)) - 1);
            control.spin_flags = low | ((c.spin_flags >> (col * 2 + 2)) << (col * 2));
            g.generation += 1; 1
        }
        0x101d => {
            if index < 0 || index as usize >= cols {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            c.parts[index as usize] as u64
        }
        0x101e => { // SETCOLUMNWIDTH, a real width only
            let width = l as u32 as i16 as i32;
            if index < 0 || index as usize >= cols || !(40..=c.w).contains(&width)
                || c.parts[..cols].iter().sum::<i32>() - c.parts[index as usize] + width > c.w {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            state.gui.controls[slot].parts[index as usize] = width;
            state.gui.generation += 1; 1
        }
        0x1027 => c.top as u64,
        0x1028 => gui_table_visible(&c) as u64,
        0x102c => { // GETITEMSTATE: focused/selected/state image
            if index < 0 || index as usize >= rows {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            (table_state(&c, index as usize) & l as u32) as u64
        }
        0x1032 => gui_table_selected_count(&c) as u64,
        0x1036 => { // SETEXTENDEDLISTVIEWSTYLE: gridlines, check
                    // boxes, full row select and double buffering
                    // are the real drawing; anything else is
                    // refused whole.
            let (mask, want) = (w as u32, l as u32);
            if mask & !0x0001_0025 != 0 || want & !0x0001_0025 != 0 {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            let was = c.hi as u32;
            let mask = if mask == 0 { 0x0001_0025 } else { mask };
            state.gui.controls[slot].hi = ((was & !mask) | (want & mask)) as i32;
            state.gui.generation += 1; was as u64
        }
        0x1037 => c.hi as u32 as u64,
        0x2006 => c.unicode as u64,
        0x2005 if (w as u32 != 0) == c.unicode => c.unicode as u64,
        _ => fail(state, ERROR_NOT_SUPPORTED, 0),
    }
}


/// Tree-view messages an ordinary program sends.  TVINSERTSTRUCT
/// and TVITEM are read whole at their x64 offsets and checked before
/// a byte moves; image, selected-image and callback masks are
/// refused rather than stored and ignored.
#[inline(never)]
fn tree_message(process: usize, state: &mut State, slot: usize,
                message: u32, w: u64, l: u64) -> u64 {
    // Static scratch, not stack: a syscall kernel stack is 32 KiB
    // and one control is over three of them.  Interrupts are off
    // for the whole call, as with the other syscall scratch.
    static mut C: GuiControl = NO_CONTROL;
    let c = unsafe { &mut *ptr::addr_of_mut!(C) };
    *c = state.gui.controls[slot];
    let c = &*c;
    let count = gui_item_count(c);
    if matches!(message, 0x1100 | 0x1132) { // INSERTITEMA/W
        let wide = message == 0x1132;
        let mut raw = [0u8; 72];
        if l == 0 || !copy_from_user(process, l, &mut raw) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        let mask = dword(&raw, 16);
        if mask & 1 == 0 || mask & !0x004d != 0 {
            return fail(state, ERROR_NOT_SUPPORTED, 0);
        }
        let mut text = [0u8; 128];
        let text_len = match table_text_in(process, word(&raw, 40), wide,
                                           c.unicode, &mut text) {
            Ok(n) if n > 0 => n,
            Ok(_) => return fail(state, ERROR_INVALID_PARAMETER, 0),
            Err(why) => return fail(state, why, 0),
        };
        let (want, state_mask) = (dword(&raw, 32), dword(&raw, 36));
        let kids = dword(&raw, 60) as i32;
        if (mask & 8 != 0 && (state_mask & !50 != 0 || want & !50 != 0))
            || (mask & 64 != 0 && !(0..=1).contains(&kids))
            || count >= 48 || c.hi > 65535 {
            return fail(state, if count >= 48 { ERROR_NOT_ENOUGH_MEMORY }
                        else { ERROR_INVALID_PARAMETER }, 0);
        }
        let parent = if matches!(word(&raw, 0), 0 | TVI_ROOT) { None }
            else { match tree_find(c, word(&raw, 0)) {
                Some(i) => Some(i),
                None => return fail(state, ERROR_INVALID_PARAMETER, 0),
            } };
        let depth = parent.map_or(0, |i| gui_tree_depth(c, i) + 1);
        if depth >= 8 || 10 + depth as i32 * gui_tree_indent(c) + 64 > c.w {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        }
        let at = match word(&raw, 8) {
            TVI_FIRST => parent.map_or(0, |i| i + 1),
            0 | TVI_LAST => parent.map_or(count, |i| tree_subtree_end(c, i)),
            handle => {
                let Some(sibling) = tree_find(c, handle) else {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                };
                if gui_tree_depth(c, sibling) != depth
                    || tree_parent_id(c, sibling)
                        != parent.map_or(0, |i| tree_id(c, i)) {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                }
                tree_subtree_end(c, sibling)
            }
        };
        let g = &mut state.gui;
        let control = &mut g.controls[slot];
        if item_insert(control, at, &text[..text_len]).is_none() {
            return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
        }
        let id = control.hi as u64;
        control.hi += 1;
        control.tree_meta[at] = id
            | (parent.map_or(0, |i| tree_id(c, i)) as u64) << 16
            | (depth as u64) << 32
            | if mask & 8 != 0 && state_mask & want & 32 != 0 { 1 << 40 } else { 0 }
            | if mask & 8 != 0 && state_mask & want & 16 != 0 { 1 << 41 } else { 0 }
            | if mask & 64 != 0 && kids == 1 { 1 << 42 } else { 0 };
        if mask & 4 != 0 { control.item_data[at] = word(&raw, 64); }
        let handle = tree_handle(control, at);
        g.generation += 1;
        if mask & 8 != 0 && state_mask & want & 2 != 0 {
            tree_choose(g, slot, Some(at), 0);
        }
        state.last_error = 0;
        return handle;
    }
    if matches!(message, 0x110c | 0x110d | 0x113e | 0x113f) {
        let wide = message >= 0x113e;
        let get = matches!(message, 0x110c | 0x113e);
        let mut raw = [0u8; 56];
        if l == 0 || !copy_from_user(process, l, &mut raw) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        let mask = dword(&raw, 0);
        if mask == 0 || mask & !0x005d != 0 {
            return fail(state, ERROR_NOT_SUPPORTED, 0);
        }
        let Some(i) = tree_find(c, word(&raw, 8)) else {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        };
        if get {
            if mask & 1 != 0 {
                let mut text = [0u8; 128];
                let t = gui_item(c, i);
                text[..t.len()].copy_from_slice(t);
                if let Err(why) = table_text_out(process, word(&raw, 24),
                        dword(&raw, 32) as i32, wide, &text[..t.len()]) {
                    return fail(state, why, 0);
                }
            }
            if mask & 8 != 0 {
                let m = dword(&raw, 20);
                raw[16..20].copy_from_slice(
                    &(tree_state(c, i) & if m == 0 { 0xffff } else { m })
                        .to_le_bytes());
            }
            if mask & 64 != 0 {
                raw[44..48].copy_from_slice(
                    &(gui_tree_has_children(c, i) as i32).to_le_bytes());
            }
            if mask & 4 != 0 {
                raw[48..56].copy_from_slice(&c.item_data[i].to_le_bytes());
            }
            if !copy_to_user(process, l, &raw) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            state.last_error = 0;
            return 1;
        }
        let mut text = [0u8; 128];
        let text_len = if mask & 1 != 0 {
            match table_text_in(process, word(&raw, 24), wide, c.unicode,
                                &mut text) {
                Ok(n) if n > 0 => n,
                Ok(_) => return fail(state, ERROR_INVALID_PARAMETER, 0),
                Err(why) => return fail(state, why, 0),
            }
        } else { 0 };
        let (want, state_mask) = (dword(&raw, 16), dword(&raw, 20));
        let kids = dword(&raw, 44) as i32;
        if (mask & 8 != 0 && (state_mask & !50 != 0 || want & !50 != 0))
            || (mask & 64 != 0 && !(0..=1).contains(&kids)) {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        }
        if mask & 1 != 0 {
            // Rebuilt whole or refused whole, records untouched.
            static mut OUT: [u8; 2048] = [0; 2048];
            let out = unsafe { &mut *ptr::addr_of_mut!(OUT) };
            let mut n = 0;
            for j in 0..count {
                if j > 0 { out[n] = b'\n'; n += 1; }
                let t = if j == i { &text[..text_len] } else { gui_item(c, j) };
                if n + t.len() > 2047 {
                    return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
                }
                out[n..n + t.len()].copy_from_slice(t); n += t.len();
            }
            let control = &mut state.gui.controls[slot];
            control.text = *out; control.text_len = n;
        }
        let control = &mut state.gui.controls[slot];
        if mask & 4 != 0 { control.item_data[i] = word(&raw, 48); }
        if mask & 64 != 0 {
            if kids == 1 { control.tree_meta[i] |= 1 << 42; }
            else { control.tree_meta[i] &= !(1 << 42); }
        }
        if mask & 8 != 0 && state_mask & 16 != 0 {
            if want & 16 != 0 { control.tree_meta[i] |= 1 << 41; }
            else { control.tree_meta[i] &= !(1 << 41); }
        }
        state.gui.generation += 1;
        if mask & 8 != 0 && state_mask & 32 != 0 {
            tree_expand(&mut state.gui, slot, i,
                        if want & 32 != 0 { 2 } else { 1 }, false);
        }
        if mask & 8 != 0 && state_mask & 2 != 0 {
            if want & 2 != 0 { tree_choose(&mut state.gui, slot, Some(i), 0); }
            else if state.gui.controls[slot].sel == i as i32 {
                tree_choose(&mut state.gui, slot, None, 0);
            }
        }
        state.last_error = 0;
        return 1;
    }
    state.last_error = 0;
    match message {
        0x1105 => count as u64,                    // GETCOUNT
        0x1110 => gui_tree_visible(c) as u64,     // GETVISIBLECOUNT
        0x1106 => gui_tree_indent(c) as u64,      // GETINDENT
        0x1107 => {                                // SETINDENT
            if !(12..=64).contains(&(w as u32 as i32)) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            state.gui.controls[slot].line = w as u32 as i32;
            state.gui.generation += 1; 1
        }
        0x111c => GUI_ROW_H as u64,                // GETITEMHEIGHT
        0x111b if matches!(w as u32 as i32, -1 | GUI_ROW_H) => GUI_ROW_H as u64,
        0x1108 => 0,                               // GETIMAGELIST: none
        0x1109 if l == 0 => 0,                     // SETIMAGELIST NULL
        0x1101 => {                                // DELETEITEM
            if l == TVI_ROOT {
                let control = &mut state.gui.controls[slot];
                control.text_len = 0; control.sel = -1; control.top = 0;
                control.item_data = [0; GUI_MAX_ITEMS];
                control.tree_meta = [0; GUI_MAX_ITEMS];
                state.gui.generation += 1;
                return 1;
            }
            let Some(i) = tree_find(c, l) else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            let end = tree_subtree_end(c, i);
            let kept = (c.sel >= 0 && !((i as i32)..end as i32).contains(&c.sel))
                .then(|| tree_id(c, c.sel as usize));
            let parent = tree_parent_id(c, i);
            let control = &mut state.gui.controls[slot];
            for _ in i..end { item_delete(control, i); }
            control.sel = kept.and_then(|id| tree_by_id(control, id))
                .or_else(|| tree_by_id(control, parent))
                .map_or(-1, |j| j as i32);
            tree_reveal(control);
            state.gui.generation += 1; 1
        }
        0x1102 => {                                // EXPAND
            let Some(i) = tree_find(c, l) else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            tree_expand(&mut state.gui, slot, i, w as u32 & 3, true) as u64
        }
        0x110a => {                                // GETNEXTITEM
            let (rows, n) = tree_rows(c);
            let at = tree_find(c, l);
            let found = match w as u32 {
                0 => (count > 0).then_some(0),
                1 => at.and_then(|i| {
                    let j = tree_subtree_end(c, i);
                    (j < count && gui_tree_depth(c, j) == gui_tree_depth(c, i))
                        .then_some(j)
                }),
                2 => at.and_then(|i| (0..i).rev().find(|&j|
                    gui_tree_depth(c, j) == gui_tree_depth(c, i)
                    && tree_parent_id(c, j) == tree_parent_id(c, i))),
                3 => at.and_then(|i| tree_by_id(c, tree_parent_id(c, i))),
                4 => at.filter(|&i| gui_tree_has_children(c, i)).map(|i| i + 1),
                5 => rows.get(c.top).copied().filter(|_| c.top < n),
                6 | 7 => at.and_then(|i| {
                    let row = rows[..n].iter().position(|&j| j == i)?;
                    if w as u32 == 6 { rows.get(row + 1).copied().filter(|_| row + 1 < n) }
                    else { row.checked_sub(1).map(|r| rows[r]) }
                }),
                9 => (c.sel >= 0).then_some(c.sel as usize),
                10 => (n > 0).then(|| rows[(c.top + gui_tree_visible(c)).min(n) - 1]),
                _ => return fail(state, ERROR_INVALID_PARAMETER, 0),
            };
            found.map_or(0, |i| tree_handle(c, i))
        }
        0x110b => {                                // SELECTITEM, caret
            if w as u32 != 9 { return fail(state, ERROR_NOT_SUPPORTED, 0); }
            let at = if l == 0 { None } else {
                match tree_find(c, l) {
                    Some(i) => Some(i),
                    None => return fail(state, ERROR_INVALID_PARAMETER, 0),
                }
            };
            tree_choose(&mut state.gui, slot, at, 0); 1
        }
        0x1114 => {                                // ENSUREVISIBLE
            let Some(i) = tree_find(c, l) else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            let control = &mut state.gui.controls[slot];
            tree_make_visible(control, i);
            let kept = control.sel;
            control.sel = i as i32; tree_reveal(control); control.sel = kept;
            state.gui.generation += 1; 1
        }
        0x1104 => {                                // GETITEMRECT
            let mut raw = [0u8; 16];
            if l == 0 || !copy_from_user(process, l, &mut raw) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            let Some(i) = tree_find(c, word(&raw, 0)) else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            let (rows, n) = tree_rows(c);
            let Some(row) = rows[..n].iter().position(|&j| j == i) else {
                return 0;
            };
            if row < c.top || row >= c.top + gui_tree_visible(c) { return 0; }
            let y = 4 + (row - c.top) as i32 * GUI_ROW_H;
            let (left, right) = if w != 0 {
                let x = gui_tree_label_x(c, i);
                (x, (x + gui_ui_width(gui_item(c, i)) + 8).min(c.w))
            } else { (0, c.w) };
            for (at, v) in [(0, left), (4, y), (8, right), (12, y + GUI_ROW_H)] {
                raw[at..at + 4].copy_from_slice(&v.to_le_bytes());
            }
            if !copy_to_user(process, l, &raw) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            1
        }
        0x1111 => {                                // HITTEST
            let mut raw = [0u8; 24];
            if l == 0 || !copy_from_user(process, l, &mut raw) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            let (x, y) = (dword(&raw, 0) as i32, dword(&raw, 4) as i32);
            let mut flags = 1u32;
            let mut hit = 0u64;
            if x < 0 { flags = 2048; } else if x >= c.w { flags = 1024; }
            else if y < 0 { flags = 256; } else if y >= c.h { flags = 512; }
            else if y >= 4 {
                let row = ((y - 4) / GUI_ROW_H) as usize;
                if row < gui_tree_visible(c) {
                    if let Some(i) = gui_tree_row_node(c, c.top + row) {
                        let label = gui_tree_label_x(c, i);
                        flags = if gui_tree_button(c, i)
                            && x >= label - 24 && x < label - 4 { 16 }
                            else if x < label { 8 }
                            else if x <= label + gui_ui_width(gui_item(c, i)) + 8 { 4 }
                            else { 32 };
                        hit = tree_handle(c, i);
                    }
                }
            }
            raw[8..12].copy_from_slice(&flags.to_le_bytes());
            raw[16..24].copy_from_slice(&hit.to_le_bytes());
            if !copy_to_user(process, l, &raw) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            hit
        }
        0x2006 => c.unicode as u64,
        0x2005 if (w as u32 != 0) == c.unicode => c.unicode as u64,
        _ => fail(state, ERROR_NOT_SUPPORTED, 0),
    }
}

/// Toolbar messages an ordinary program sends.  TBBUTTON and
/// TBBUTTONINFO are read whole at their x64 offsets and every button
/// in an add is proved before one is stored; customization,
/// string-table indices, standard bitmaps and
/// callback images are refused rather than stored and ignored.
fn toolbar_label_in(process: usize, at: u64, wide: bool, style: u8)
    -> Result<([u8; 128], usize, bool), u32>
{
    if at == 0 || at == u64::MAX { return Ok(([0; 128], 0, false)); }
    if at < 0x1_0000 {
        // A small iString is a string-table index.  Flow has no
        // toolbar string table yet, so it is refused by name.
        return Err(ERROR_NOT_SUPPORTED);
    }
    let mut raw = [0u8; 128];
    let n = if wide {
        user_wide_utf8(process, at, &mut raw[..127], false, false)?
    } else {
        let n = user_string(process, at, &mut raw[..64])
            .ok_or(ERROR_NOACCESS)?;
        if !ascii(&raw[..n]) { return Err(ERROR_INVALID_PARAMETER); }
        n
    };
    if raw[..n].contains(&b'\n') { return Err(ERROR_INVALID_PARAMETER); }
    let mut label = [0u8; 128];
    let mut len = 0;
    let mut i = 0;
    while i < n {
        if raw[i] == b'&' && style & 0x20 == 0 {
            // &X is a mnemonic and && a literal ampersand; the
            // label drawn is the text without the marker.
            if i + 1 < n && raw[i + 1] == b'&' {
                label[len] = b'&';
                len += 1;
                i += 2;
            } else {
                i += 1;
            }
        } else {
            label[len] = raw[i];
            len += 1;
            i += 1;
        }
    }
    Ok((label, len, true))
}
fn toolbar_parse(process: usize, at: u64, wide: bool)
    -> Result<([u8; 128], usize, u64, u64), u32>
{
    let mut raw = [0u8; 32]; // TBBUTTON, x64
    if at == 0 || !copy_from_user(process, at, &mut raw) {
        return Err(ERROR_NOACCESS);
    }
    let bitmap = dword(&raw, 0) as i32;
    let id = dword(&raw, 4) as i32;
    let (state, style) = (raw[8], raw[9]);
    if raw[10..16].iter().any(|&b| b != 0)
        || !toolbar_style_ok(style) || !toolbar_state_ok(style, state)
    {
        return Err(ERROR_INVALID_PARAMETER);
    }
    // -2 is I_IMAGENONE, 0..15 an image-list index; -1 asks for a
    // callback image (NM_GETDISPINFO), which Flow does not claim.
    // A separator's image field is ignored on Windows, so it is
    // normalised rather than refusing the whole add.
    let bitmap = if style == 1 { -2 } else { bitmap };
    if bitmap == -1 || bitmap < -2 || bitmap >= GUI_IMAGE_MAX as i32 {
        return Err(ERROR_NOT_SUPPORTED);
    }
    if (style == 1 && id != 0) || (style != 1 && !(1..=65535).contains(&id)) {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let (label, len, has_text) =
        toolbar_label_in(process, word(&raw, 24), wide, style)?;
    if style == 1 && has_text { return Err(ERROR_INVALID_PARAMETER); }
    Ok((label, len,
        toolbar_pack(id, state, style, bitmap, has_text, 0),
        word(&raw, 16)))
}
fn toolbar_text_out(process: usize, at: u64, max: i32, wide: bool,
                    text: &[u8]) -> Result<usize, u32>
{
    if wide {
        if at == 0 { return Ok(char_count(text)); }
        if max <= 0 { return Err(ERROR_INVALID_PARAMETER); }
        return put_wide(process, at, text, max as usize)
            .ok_or(ERROR_NOACCESS);
    }
    if gui_has_arabic(text) { return Err(ERROR_NO_UNICODE_TRANSLATION); }
    if at == 0 { return Ok(text.len()); }
    if max <= 0 { return Err(ERROR_INVALID_PARAMETER); }
    let n = text.len().min(max as usize - 1);
    let mut out = [0u8; 128];
    out[..n].copy_from_slice(&text[..n]);
    if !copy_to_user(process, at, &out[..n + 1]) {
        return Err(ERROR_NOACCESS);
    }
    Ok(n)
}
fn toolbar_message(process: usize, state: &mut State, slot: usize,
                   message: u32, w: u64, l: u64) -> u64 {
    let signed = |v: i32| v as i64 as u64;
    let c = state.gui.controls[slot];
    let count = gui_toolbar_count(&c);
    state.last_error = 0;
    match message {
        0x2006 => c.unicode as u64, // CCM_GETUNICODEFORMAT
        0x2005 if (w as u32 != 0) == c.unicode => c.unicode as u64,
        0x041e => { // TB_BUTTONSTRUCTSIZE
            if w != 32 { return fail(state, ERROR_INVALID_PARAMETER, 0); }
            state.gui.controls[slot].buddy = 32;
            0
        }
        0x0414 | 0x0444 | 0x0415 | 0x0443 => {
            // TB_ADDBUTTONS(A/W) and TB_INSERTBUTTON(A/W), whole or
            // nothing: every structure, label, id and bound first.
            let wide = matches!(message, 0x0443 | 0x0444);
            let insert = matches!(message, 0x0415 | 0x0443);
            if c.buddy != 32 {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let n = if insert { 1 } else { w as u32 as usize };
            let at = if insert { w as u32 as usize } else { count };
            if n == 0 || n > GUI_TOOLBAR_MAX || count + n > GUI_TOOLBAR_MAX
                || at > count
            {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let mut labels = [[0u8; 128]; GUI_TOOLBAR_MAX];
            let mut lens = [0usize; GUI_TOOLBAR_MAX];
            let mut metas = [0u64; GUI_TOOLBAR_MAX];
            let mut datas = [0u64; GUI_TOOLBAR_MAX];
            let mut total = c.text_len;
            for i in 0..n {
                match toolbar_parse(process, l + (i * 32) as u64, wide) {
                    Ok((label, len, meta, data)) => {
                        labels[i] = label;
                        lens[i] = len;
                        metas[i] = meta;
                        datas[i] = data;
                        total += len + usize::from(count + i > 0);
                    }
                    Err(why) => return fail(state, why, 0),
                }
            }
            if total > 2047 {
                return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
            }
            for i in 0..n {
                let id = metas[i] as u32 as i32;
                let style = (metas[i] >> 40) as u8;
                if style != 1 && (toolbar_by_id(&c, id).is_some()
                    || (0..i).any(|j| metas[j] as u32 as i32 == id
                        && (metas[j] >> 40) as u8 != 1))
                {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                }
            }
            for i in 0..n {
                if !toolbar_insert(&mut state.gui.controls[slot], at + i,
                                   &labels[i][..lens[i]], metas[i], datas[i])
                {
                    return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
                }
            }
            state.gui.generation += 1;
            serial::write(b"win32 gui: TOOLBAR id="); serial::num(c.id as u64);
            serial::write(b" buttons=");
            serial::num(gui_toolbar_count(&state.gui.controls[slot]) as u64);
            serial::write(b"\n");
            1
        }
        0x0416 => { // TB_DELETEBUTTON, by index
            let index = w as u32 as usize;
            if !toolbar_delete(&mut state.gui.controls[slot], index) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            state.gui.generation += 1;
            1
        }
        0x0417 => { // TB_GETBUTTON, by index
            let index = w as u32 as usize;
            if index >= count { return fail(state, ERROR_INVALID_PARAMETER, 0); }
            let (id, button_state, style, bitmap, has_text, _) =
                gui_toolbar_button(&c, index);
            let mut raw = [0u8; 32];
            raw[0..4].copy_from_slice(&bitmap.to_le_bytes());
            raw[4..8].copy_from_slice(&id.to_le_bytes());
            raw[8] = button_state;
            raw[9] = style;
            raw[16..24].copy_from_slice(&c.item_data[index].to_le_bytes());
            let string = if has_text { index as i64 } else { -1 };
            raw[24..32].copy_from_slice(&string.to_le_bytes());
            if l == 0 || !copy_to_user(process, l, &raw) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            1
        }
        0x0418 => count as u64, // TB_BUTTONCOUNT
        0x0419 => toolbar_by_id(&c, w as u32 as i32) // TB_COMMANDTOINDEX
            .map_or(signed(-1), |i| i as u64),
        0x0401..=0x0406 => {
            // TB_ENABLE/CHECK/PRESS/HIDE/INDETERMINATE/MARKBUTTON.
            if l > 1 { return fail(state, ERROR_INVALID_PARAMETER, 0); }
            let Some(index) = toolbar_by_id(&c, w as u32 as i32) else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            let (_, button_state, style, _, _, _) =
                gui_toolbar_button(&c, index);
            let bit = [4, 1, 2, 8, 16, 128][(message - 0x0401) as usize];
            if bit == 1 && style & 2 == 0 {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            let next = if l == 1 { button_state | bit }
                else { button_state & !bit };
            if !toolbar_set_state(&mut state.gui.controls[slot], index, next) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            state.gui.generation += 1;
            1
        }
        0x0409..=0x040e => {
            // TB_ISBUTTONENABLED/CHECKED/PRESSED/HIDDEN/
            // INDETERMINATE/HIGHLIGHTED.
            let Some(index) = toolbar_by_id(&c, w as u32 as i32) else {
                return 0;
            };
            let bit = [4, 1, 2, 8, 16, 128][(message - 0x0409) as usize];
            (gui_toolbar_button(&c, index).1 & bit != 0) as u64
        }
        0x0411 => { // TB_SETSTATE, by command id
            let Some(index) = toolbar_by_id(&c, w as u32 as i32) else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            if l > 255 || !toolbar_set_state(
                &mut state.gui.controls[slot], index, l as u8)
            {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            state.gui.generation += 1;
            1
        }
        0x0412 => toolbar_by_id(&c, w as u32 as i32) // TB_GETSTATE
            .map_or(signed(-1), |i| gui_toolbar_button(&c, i).1 as u64),
        0x041d | 0x0433 => { // TB_GETITEMRECT / TB_GETRECT
            let index = if message == 0x041d {
                let i = w as u32 as usize;
                (i < count).then_some(i)
            } else {
                toolbar_by_id(&c, w as u32 as i32)
            };
            let Some(index) = index else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            let r = gui_toolbar_rect(&c, index);
            let mut raw = [0u8; 16];
            for (i, v) in [r.0, r.1, r.0 + r.2, r.1 + r.3].iter().enumerate() {
                raw[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
            if l == 0 || !copy_to_user(process, l, &raw) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            1
        }
        0x041f => { // TB_SETBUTTONSIZE
            let (cx, cy) = ((l & 0xffff) as i32, ((l >> 16) & 0xffff) as i32);
            if w != 0 || !(cx == 0 || (24..=400).contains(&cx))
                || !(cy == 0 || (24..=80).contains(&cy))
            {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let control = &mut state.gui.controls[slot];
            control.lo = cx;
            control.hi = if cy == 0 { (control.h - 12).clamp(28, 64) }
                else { cy };
            state.gui.generation += 1;
            1
        }
        0x0429 => { // TB_GETBUTTONSIZE
            let width = if c.lo > 0 { c.lo }
                else if count > 0 { toolbar_width(&c, 0) } else { 64 };
            (width as u64) | ((c.hi.clamp(24, 80) as u64) << 16)
        }
        0x043b => { // TB_SETBUTTONWIDTH: minimum and maximum
            let (min, max) = ((l & 0xffff) as i32, ((l >> 16) & 0xffff) as i32);
            if w != 0 || min > 400 || max > 400 || (max > 0 && max < min) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let control = &mut state.gui.controls[slot];
            control.line = min;
            control.page = max;
            state.gui.generation += 1;
            1
        }
        0x0421 => { // TB_AUTOSIZE
            let rows = toolbar_rows(&c).max(1);
            let height = 12 + rows * c.hi.clamp(24, 80)
                + (rows - 1) * (c.parts[2].clamp(0, 32) + 2);
            let (client_w, client_h) =
                (client_w_of(&state.gui), client_h_of(&state.gui));
            let control = &mut state.gui.controls[slot];
            if control.spin_flags & 4 == 0 {
                control.h = height.clamp(36, client_h);
                if control.spin_flags & 8 == 0 {
                    control.x = 0;
                    control.w = client_w;
                    control.y = if control.spin_flags & 3 == 3 {
                        (client_h - control.h).max(0)
                    } else { 0 };
                }
            }
            state.gui.generation += 1;
            0
        }
        0x0425 => { // TB_SETPARENT: the one parent there is
            if w != HWND { return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0); }
            HWND
        }
        0x0428 => toolbar_rows(&c) as u64, // TB_GETROWS
        0x042a => { // TB_SETCMDID, by index
            let index = w as u32 as usize;
            let id = l as u32 as i32;
            if index >= count { return fail(state, ERROR_INVALID_PARAMETER, 0); }
            let (_, button_state, style, bitmap, has_text, cx) =
                gui_toolbar_button(&c, index);
            if (style == 1 && id != 0)
                || (style != 1 && (!(1..=65535).contains(&id)
                    || toolbar_by_id(&c, id).is_some_and(|i| i != index)))
            {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            toolbar_store(&mut state.gui.controls[slot], index, id,
                          button_state, style, bitmap, has_text, cx);
            state.gui.generation += 1;
            1
        }
        0x042d | 0x044b => { // TB_GETBUTTONTEXTA/W, by command id
            let Some(index) = toolbar_by_id(&c, w as u32 as i32) else {
                return signed(-1);
            };
            let label = gui_toolbar_label(&c, index);
            let mut text = [0u8; 128];
            text[..label.len()].copy_from_slice(label);
            match toolbar_text_out(process, l, i32::MAX, message == 0x044b,
                                   &text[..label.len()]) {
                Ok(n) => n as u64,
                Err(why) => fail(state, why, signed(-1)),
            }
        }
        0x042f => { // TB_SETINDENT
            if !(0..=200).contains(&(w as u32 as i32)) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            state.gui.controls[slot].parts[0] = w as u32 as i32;
            state.gui.generation += 1;
            1
        }
        0x0439 => c.spin_flags as u64, // TB_GETSTYLE
        0x0438 => { // TB_SETSTYLE
            let style = l as u32;
            if style & !0x9b4f != 0 {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            state.gui.controls[slot].spin_flags = style;
            if style & 0x0100 == 0 {
                tip_clear(&mut state.gui);
            }
            state.gui.generation += 1;
            1
        }
        0x0423 => 0, // TB_GETTOOLTIPS: Flow's tooltip is the
        // system's own, with no separate window handle or TTM
        // messages claimed; 0 says so instead of a pretend HWND.
        0x0424 => { // TB_SETTOOLTIPS: only clearing is honoured
            if l != 0 {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            tip_clear(&mut state.gui);
            1
        }
        0x043c => { // TB_SETMAXTEXTROWS: labels are one line here
            if w > 1 { return fail(state, ERROR_NOT_SUPPORTED, 0); }
            state.gui.controls[slot].top = w as usize;
            state.gui.generation += 1;
            1
        }
        0x043d => c.top as u64, // TB_GETTEXTROWS
        0x043f..=0x0442 => {
            // TB_GET/SETBUTTONINFOA/W.  The structure is read whole
            // and every requested field proved before one changes.
            let wide = message >= 0x0441;
            let set = matches!(message, 0x0440 | 0x0442);
            let mut raw = [0u8; 48]; // TBBUTTONINFO, x64
            if l == 0 || !copy_from_user(process, l, &mut raw) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            let mask = dword(&raw, 4);
            if dword(&raw, 0) != 48 || mask == 0
                || mask & !0x8000_007f != 0
            {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let index = if mask & 0x8000_0000 != 0 {
                let i = w as u32 as usize;
                (i < count).then_some(i)
            } else {
                toolbar_by_id(&c, w as u32 as i32)
            };
            let Some(index) = index else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            let (id, button_state, style, bitmap, has_text, cx) =
                gui_toolbar_button(&c, index);
            if !set {
                if mask & 0x20 != 0 {
                    raw[8..12].copy_from_slice(&id.to_le_bytes());
                }
                if mask & 1 != 0 {
                    raw[12..16].copy_from_slice(&bitmap.to_le_bytes());
                }
                if mask & 4 != 0 { raw[16] = button_state; }
                if mask & 8 != 0 { raw[17] = style; }
                if mask & 0x40 != 0 {
                    let width = if cx > 0 { cx } else { toolbar_width(&c, index) };
                    raw[20..22].copy_from_slice(&(width as u16).to_le_bytes());
                }
                if mask & 0x10 != 0 {
                    raw[24..32].copy_from_slice(
                        &c.item_data[index].to_le_bytes());
                }
                if mask & 2 != 0 {
                    let label = gui_toolbar_label(&c, index);
                    let mut text = [0u8; 128];
                    text[..label.len()].copy_from_slice(label);
                    let at = word(&raw, 32);
                    let max = dword(&raw, 40) as i32;
                    if at == 0 {
                        raw[40..44].copy_from_slice(
                            &((label.len() + 1) as i32).to_le_bytes());
                    } else if let Err(why) = toolbar_text_out(
                        process, at, max, wide, &text[..label.len()])
                    {
                        return fail(state, why, 0);
                    }
                }
                if !copy_to_user(process, l, &raw) {
                    return fail(state, ERROR_NOACCESS, 0);
                }
                return 1;
            }
            let next_id = if mask & 0x20 != 0 { dword(&raw, 8) as i32 }
                else { id };
            let next_bitmap = if mask & 1 != 0 { dword(&raw, 12) as i32 }
                else { bitmap };
            let next_state = if mask & 4 != 0 { raw[16] } else { button_state };
            let next_style = if mask & 8 != 0 { raw[17] } else { style };
            let next_cx = if mask & 0x40 != 0 {
                u16::from_le_bytes([raw[20], raw[21]]) as i32
            } else { cx };
            if !toolbar_style_ok(next_style)
                || !toolbar_state_ok(next_style, next_state)
                || next_cx > 400
            {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let next_bitmap = if next_style == 1 { -2 } else { next_bitmap };
            if next_bitmap == -1 || next_bitmap < -2
                || next_bitmap >= GUI_IMAGE_MAX as i32
            {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            if (next_style == 1 && next_id != 0)
                || (next_style != 1 && (!(1..=65535).contains(&next_id)
                    || toolbar_by_id(&c, next_id).is_some_and(|i| i != index)))
            {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let (label, len, next_text) = if mask & 2 != 0 {
                match toolbar_label_in(process, word(&raw, 32), wide,
                                       next_style) {
                    Ok(v) => v,
                    Err(why) => return fail(state, why, 0),
                }
            } else {
                let old = gui_toolbar_label(&c, index);
                let mut label = [0u8; 128];
                label[..old.len()].copy_from_slice(old);
                (label, old.len(), has_text)
            };
            if next_style == 1 && next_text {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            if mask & 2 != 0 && !toolbar_replace_label(
                &mut state.gui.controls[slot], index, &label[..len])
            {
                return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
            }
            toolbar_store(&mut state.gui.controls[slot], index, next_id,
                          next_state, next_style, next_bitmap, next_text,
                          next_cx);
            if mask & 0x10 != 0 {
                state.gui.controls[slot].item_data[index] = word(&raw, 24);
            }
            state.gui.generation += 1;
            1
        }
        0x0445 => { // TB_HITTEST: a POINT in toolbar coordinates
            let mut raw = [0u8; 8];
            if l == 0 || !copy_from_user(process, l, &mut raw) {
                return fail(state, ERROR_NOACCESS, signed(-1));
            }
            let (x, y) = (dword(&raw, 0) as i32, dword(&raw, 4) as i32);
            (0..count).find(|&i| {
                let r = gui_toolbar_rect(&c, i);
                r.2 > 0 && inside(x, y, r.0, r.1, r.2, r.3)
            }).map_or(signed(-1), |i| i as u64)
        }
        0x0447 => (c.parts[3] - 1) as i64 as u64, // TB_GETHOTITEM
        0x0448 => { // TB_SETHOTITEM
            let index = w as u32 as i32;
            if index != -1 && !(0..count as i32).contains(&index) {
                return fail(state, ERROR_INVALID_PARAMETER, signed(-1));
            }
            let was = c.parts[3] - 1;
            state.gui.controls[slot].parts[3] = index + 1;
            state.gui.controls[slot].caret =
                TICKS.load(Ordering::SeqCst) as usize;
            if state.gui.tip_index != index {
                tip_clear(&mut state.gui);
            }
            state.gui.generation += 1;
            signed(was)
        }
        0x044e | 0x045a => { // TB_MAPACCELERATORA/W
            let wanted = w as u32;
            let found = (0..count).find(|&i| {
                let label = gui_toolbar_label(&c, i);
                core::str::from_utf8(label).ok()
                    .and_then(|s| s.chars().next())
                    .is_some_and(|ch| {
                        char::from_u32(wanted).is_some_and(|want| {
                            ch.eq_ignore_ascii_case(&want)
                        }) || ch as u32 == wanted
                    })
            });
            match found {
                Some(index) if copy_to_user(
                    process, l, &(index as i32).to_le_bytes()) => 1,
                Some(_) => fail(state, ERROR_NOACCESS, 0),
                None => 0,
            }
        }
        0x0452 => { // TB_MOVEBUTTON, by index
            let (from, to) = (w as u32 as usize, l as u32 as usize);
            if from >= count || to >= count {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            if from != to {
                let (mut labels, mut lens) = toolbar_snapshot(&c);
                let (label, len) = (labels[from], lens[from]);
                let mut metas = c.tree_meta;
                let mut datas = c.item_data;
                let (meta, data) = (metas[from], datas[from]);
                if from < to {
                    labels.copy_within(from + 1..=to, from);
                    lens.copy_within(from + 1..=to, from);
                    metas.copy_within(from + 1..=to, from);
                    datas.copy_within(from + 1..=to, from);
                } else {
                    labels.copy_within(to..from, to + 1);
                    lens.copy_within(to..from, to + 1);
                    metas.copy_within(to..from, to + 1);
                    datas.copy_within(to..from, to + 1);
                }
                labels[to] = label;
                lens[to] = len;
                metas[to] = meta;
                datas[to] = data;
                let control = &mut state.gui.controls[slot];
                if !toolbar_rebuild(control, count, &labels, &lens) {
                    return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
                }
                control.tree_meta = metas;
                control.item_data = datas;
                control.sel = -1;
                control.parts[3] = 0;
                control.parts[4] = 0;
                state.gui.generation += 1;
            }
            1
        }
        0x0453 => { // TB_GETMAXSIZE: one row's real extent
            let width = (0..count)
                .map(|i| gui_toolbar_rect(&c, i))
                .filter(|r| r.2 > 0)
                .map(|r| r.0 + r.2 + 6)
                .max().unwrap_or(12);
            let height = 12 + toolbar_rows(&c).max(1) * c.hi.clamp(24, 80);
            let mut raw = [0u8; 8];
            raw[0..4].copy_from_slice(&width.to_le_bytes());
            raw[4..8].copy_from_slice(&height.to_le_bytes());
            if l == 0 || !copy_to_user(process, l, &raw) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            1
        }
        0x0454 => { // TB_SETEXTENDEDSTYLE(mask, style)
            // TBSTYLE_EX_DRAWDDARROWS is the one extended style
            // Flow really draws; mixed buttons, clipped-button
            // hiding and double buffering are refused whole.  A
            // zero mask takes the style as the whole set, the
            // spelling older programs use.
            if (w as u32 | l as u32) & !1 != 0 {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            let was = c.open as u64;
            let next = if w == 0 { l & 1 }
                else { (was & !(w & 1)) | (l & w & 1) };
            state.gui.controls[slot].open = next != 0;
            state.gui.generation += 1;
            serial::write(b"win32 gui: TOOLBAR extended style=");
            serial::num(next); serial::write(b"\n");
            was
        }
        0x0455 => c.open as u64, // TB_GETEXTENDEDSTYLE
        0x0456 => (c.parts[1].clamp(0, 32) as u64) // TB_GETPADDING
            | ((c.parts[2].clamp(0, 32) as u64) << 16),
        0x0457 => { // TB_SETPADDING
            let (cx, cy) = ((l & 0xffff) as i32, ((l >> 16) & 0xffff) as i32);
            if !(0..=32).contains(&cx) || !(0..=32).contains(&cy) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let control = &mut state.gui.controls[slot];
            control.parts[1] = cx;
            control.parts[2] = cy;
            state.gui.generation += 1;
            1
        }
        0x0430 | 0x0434 | 0x0436 => {
            // TB_SETIMAGELIST / TB_SETHOTIMAGELIST /
            // TB_SETDISABLEDIMAGELIST: the previous list comes back,
            // as on Windows; a toolbar-owned list being replaced is
            // freed instead and 0 comes back, so no dangling handle
            // is ever handed out.
            let which = match message { 0x0430 => 5, 0x0434 => 6, _ => 7 };
            let code = if l == 0 { 0 } else {
                let Some(list_slot) = find_image_list(l) else {
                    return fail(state, ERROR_INVALID_HANDLE, 0);
                };
                image_list_code(list_slot)
            };
            let was = c.parts[which];
            let previous = image_list_from_code(was)
                .map(|list_slot| {
                    let list = unsafe { (*ptr::addr_of!(IMAGE_LISTS))[active_slot()][list_slot] };
                    image_list_handle(list_slot, list.generation)
                })
                .unwrap_or(0);
            state.gui.controls[slot].parts[which] = code;
            if which == 5 && was & IMAGE_INTERNAL != 0 {
                toolbar_release_internal(&c);
                state.gui.generation += 1;
                serial::write(b"win32 gui: TOOLBAR imagelist set\n");
                return 0;
            }
            state.gui.generation += 1;
            serial::write(b"win32 gui: TOOLBAR imagelist set\n");
            previous
        }
        0x0431 | 0x0435 | 0x0437 => {
            // TB_GETIMAGELIST / TB_GETHOTIMAGELIST /
            // TB_GETDISABLEDIMAGELIST.
            let which = match message { 0x0431 => 5, 0x0435 => 6, _ => 7 };
            image_list_from_code(c.parts[which])
                .map(|list_slot| {
                    let list = unsafe { (*ptr::addr_of!(IMAGE_LISTS))[active_slot()][list_slot] };
                    image_list_handle(list_slot, list.generation)
                })
                .unwrap_or(0)
        }
        0x0413 => { // TB_ADDBITMAP(count, TBADDBITMAP*)
            // hInst NULL and nID a bitmap handle adds that strip to
            // the attached list and answers its first index.  A
            // resource or HINST_COMMCTRL standard bitmap is refused:
            // Flow ships no Microsoft pictures to pretend with.
            let mut raw = [0u8; 16];
            if l == 0 || !copy_from_user(process, l, &mut raw) {
                return fail(state, ERROR_NOACCESS, signed(-1));
            }
            if word(&raw, 0) != 0 {
                return fail(state, ERROR_NOT_SUPPORTED, signed(-1));
            }
            let Some(list_slot) = image_list_from_code(c.parts[5]) else {
                return fail(state, ERROR_INVALID_PARAMETER, signed(-1));
            };
            let list = unsafe { (*ptr::addr_of!(IMAGE_LISTS))[active_slot()][list_slot] };
            let Some(source) = find_bitmap(&state.gui, word(&raw, 8)) else {
                return fail(state, ERROR_INVALID_HANDLE, signed(-1));
            };
            let (bw, bh) = (state.gui.bitmaps[source].w,
                            state.gui.bitmaps[source].h);
            if bh != list.cy || bw <= 0 || bw % list.cx != 0
                || w as u32 as i32 != bw / list.cx
            {
                return fail(state, ERROR_INVALID_PARAMETER, signed(-1));
            }
            match image_list_copy(state, list_slot, word(&raw, 8), 0,
                                  None, None) {
                Some(first) => {
                    state.gui.generation += 1;
                    serial::write(b"win32 gui: TOOLBAR addbitmap first=");
                    serial::num(first as u64); serial::write(b"\n");
                    first as u64
                }
                None => fail(state, ERROR_NOT_ENOUGH_MEMORY, signed(-1)),
            }
        }
        0x0420 => { // TB_SETBITMAPSIZE(0, MAKELONG(cx, cy))
            let (cx, cy) = ((l & 0xffff) as i32, ((l >> 16) & 0xffff) as i32);
            if w != 0 || !(8..=32).contains(&cx) || !(8..=32).contains(&cy) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            if let Some(list) = image_list_of_code(c.parts[5]) {
                if list.count > 0 {
                    // Pictures already there keep their size.
                    if list.cx != cx || list.cy != cy {
                        return fail(state, ERROR_INVALID_PARAMETER, 0);
                    }
                    return 1;
                }
                if c.parts[5] & IMAGE_INTERNAL == 0 {
                    if list.cx != cx || list.cy != cy {
                        return fail(state, ERROR_INVALID_PARAMETER, 0);
                    }
                    return 1;
                }
                let list_slot = image_list_from_code(c.parts[5]).unwrap();
                unsafe {
                    let entry = &mut (*ptr::addr_of_mut!(IMAGE_LISTS))[active_slot()][list_slot];
                    entry.cx = cx;
                    entry.cy = cy;
                }
                state.gui.generation += 1;
                return 1;
            }
            // No list yet: an empty toolbar-owned one of this size,
            // ready for TB_ADDBITMAP, as the ordinary order goes.
            match image_list_create(cx, cy, 0x21, 0) {
                Some(code) => {
                    state.gui.controls[slot].parts[5] =
                        code | IMAGE_INTERNAL;
                    state.gui.generation += 1;
                    1
                }
                None => fail(state, ERROR_NOT_ENOUGH_MEMORY, 0),
            }
        }
        0x042b => { // TB_CHANGEBITMAP(id, iBitmap)
            let bitmap = l as u32 as i32;
            if bitmap == -1 || bitmap < -2
                || bitmap >= GUI_IMAGE_MAX as i32
            {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            let Some(index) = toolbar_by_id(&c, w as u32 as i32) else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            let (id, button_state, style, _, has_text, cx) =
                gui_toolbar_button(&c, index);
            toolbar_store(&mut state.gui.controls[slot], index, id,
                          button_state, style, bitmap, has_text, cx);
            state.gui.generation += 1;
            1
        }
        0x042c => { // TB_GETBITMAP(id)
            toolbar_by_id(&c, w as u32 as i32)
                .map_or(signed(-1),
                        |i| signed(gui_toolbar_button(&c, i).3))
        }
        _ => fail(state, ERROR_NOT_SUPPORTED, 0),
    }
}

/// Month-calendar messages an ordinary program sends.  Every
/// SYSTEMTIME is read whole and its date proved before a byte moves;
/// a range of more than the one selected day, day states, colours
/// and hit-testing are refused rather than stored and ignored.
fn cal_read(process: usize, at: u64) -> Option<(i32, i32, i32)> {
    let mut raw = [0u8; 16];
    if at == 0 || !copy_from_user(process, at, &mut raw) { return None; }
    let word16 = |i: usize| u16::from_le_bytes([raw[i], raw[i + 1]]) as i32;
    let d = (word16(0), word16(2), word16(6));
    // The time half is checked, then honestly not kept: a calendar
    // day has no hour here, and GETCURSEL answers midnight.
    (cal_valid(d) && word16(8) <= 23 && word16(10) <= 59
        && word16(12) <= 60 && word16(14) <= 999).then_some(d)
}
fn cal_write(process: usize, at: u64, d: (i32, i32, i32)) -> bool {
    let mut raw = [0u8; 16];
    for (i, v) in [d.0, d.1, gui_cal_weekday(d), d.2, 0, 0, 0, 0]
        .iter().enumerate() {
        raw[i * 2..i * 2 + 2].copy_from_slice(&(*v as u16).to_le_bytes());
    }
    at != 0 && copy_to_user(process, at, &raw)
}
/// Date-time picker messages an ordinary program sends.  Every
/// SYSTEMTIME is read whole and proved before a byte moves; a value
/// outside the range the program itself set, a format Flow cannot
/// really segment, colours, fonts and month-calendar styles are
/// refused rather than stored and ignored.
fn dtp_read(process: usize, at: u64) -> Option<[i32; 6]> {
    let mut raw = [0u8; 16];
    if at == 0 || !copy_from_user(process, at, &mut raw) { return None; }
    let word16 = |i: usize| u16::from_le_bytes([raw[i], raw[i + 1]]) as i32;
    let v = [word16(0), word16(2), word16(6), word16(8), word16(10),
             word16(12)];
    (dtp_valid(v) && word16(14) <= 999).then_some(v)
}
fn dtp_write(process: usize, at: u64, v: [i32; 6]) -> bool {
    let mut raw = [0u8; 16];
    for (i, value) in [v[0], v[1], gui_cal_weekday((v[0], v[1], v[2])),
                       v[2], v[3], v[4], v[5], 0].iter().enumerate() {
        raw[i * 2..i * 2 + 2]
            .copy_from_slice(&(*value as u16).to_le_bytes());
    }
    at != 0 && copy_to_user(process, at, &raw)
}
fn dtp_message(process: usize, state: &mut State, slot: usize,
               message: u32, w: u64, l: u64, _wide: bool) -> u64 {
    let c = state.gui.controls[slot];
    state.last_error = 0;
    match message {
        0x1001 => { // DTM_GETSYSTEMTIME: GDT_VALID or GDT_NONE
            if !dtp_write(process, l, gui_dtp_value(&c)) {
                return fail(state, ERROR_NOACCESS, u64::MAX);
            }
            c.parts[6] as u64
        }
        0x1002 => { // DTM_SETSYSTEMTIME, silent
            match w as u32 {
                0 => {
                    let Some(v) = dtp_read(process, l) else {
                        return fail(state, ERROR_INVALID_PARAMETER, 0);
                    };
                    if !dtp_in_range(&c, v) {
                        return fail(state, ERROR_INVALID_PARAMETER, 0);
                    }
                    let control = &mut state.gui.controls[slot];
                    dtp_store(control, v);
                    control.parts[6] = 0;
                    control.item_data[2] = 0;
                    control.item_data[3] = 0;
                    state.gui.generation += 1; 1
                }
                1 if gui_dtp_shownone(&c) => {
                    state.gui.controls[slot].parts[6] = 1;
                    state.gui.generation += 1; 1
                }
                _ => fail(state, ERROR_INVALID_PARAMETER, 0),
            }
        }
        0x1003 => { // DTM_GETRANGE
            let mut flags = 0u64;
            if c.item_data[0] != 0 {
                if !dtp_write(process, l,
                              dtp_from_total(c.item_data[0] as i64 - 1)) {
                    return fail(state, ERROR_NOACCESS, 0);
                }
                flags |= 1;
            }
            if c.item_data[1] != 0 {
                if !dtp_write(process, l + 16,
                              dtp_from_total(c.item_data[1] as i64 - 1)) {
                    return fail(state, ERROR_NOACCESS, 0);
                }
                flags |= 2;
            }
            flags
        }
        0x1004 => { // DTM_SETRANGE, whole or nothing
            let flags = w as u32;
            if flags & !3 != 0 { return fail(state, ERROR_INVALID_PARAMETER, 0); }
            let lo = if flags & 1 != 0 {
                let Some(v) = dtp_read(process, l) else {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                };
                dtp_total(v) + 1
            } else { 0 };
            let hi = if flags & 2 != 0 {
                let Some(v) = dtp_read(process, l + 16) else {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                };
                dtp_total(v) + 1
            } else { 0 };
            if lo != 0 && hi != 0 && lo > hi {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let control = &mut state.gui.controls[slot];
            control.item_data[0] = lo as u64;
            control.item_data[1] = hi as u64;
            // A value the new range leaves out moves to its end,
            // silently, rather than pointing outside it.
            let clamped = dtp_clamped(control, gui_dtp_value(control));
            dtp_store(control, clamped);
            state.gui.generation += 1; 1
        }
        0x1005 | 0x1050 => { // DTM_SETFORMAT A/W, NULL for the style's own
            if l == 0 {
                let control = &mut state.gui.controls[slot];
                control.text = [0; 2048];
                control.text_len = 0;
                control.sel = 0;
                state.gui.generation += 1;
                return 1;
            }
            let mut text = [0u8; 64];
            let n = if message == 0x1050 {
                match user_wide_utf8(process, l, &mut text[..63], false, false) {
                    Ok(n) => n,
                    Err(why) => return fail(state, why, 0),
                }
            } else {
                let Some(n) = user_string(process, l, &mut text) else {
                    return fail(state, ERROR_NOACCESS, 0);
                };
                n
            };
            if !dtp_format_ok(&text[..n]) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let control = &mut state.gui.controls[slot];
            control.text = [0; 2048];
            control.text[..n].copy_from_slice(&text[..n]);
            control.text_len = n;
            control.sel = 0;
            control.item_data[2] = 0;
            control.item_data[3] = 0;
            state.gui.generation += 1; 1
        }
        0x1008 => 0, // DTM_GETMONTHCAL: no separate window exists
        0x100d => { // DTM_CLOSEMONTHCAL
            let was = c.open;
            if was { dtp_open(&mut state.gui, slot, false); }
            was as u64
        }
        0x100f => { // DTM_GETIDEALSIZE
            let mut out = [0u8; 160];
            let (len, _, _) = gui_dtp_render(&c, false, &mut out);
            let width = gui_ui_width(&out[..len])
                + if gui_dtp_shownone(&c) { 36 } else { 12 }
                + if gui_dtp_updown(&c) || !dtp_is_time(&c) { 46 } else { 12 };
            let mut rect = [0u8; 16];
            rect[8..12].copy_from_slice(&width.to_le_bytes());
            rect[12..16].copy_from_slice(&38i32.to_le_bytes());
            if l == 0 || !copy_to_user(process, l, &rect) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            1
        }
        0x2006 => c.unicode as u64, // CCM_GETUNICODEFORMAT
        0x2005 if (w as u32 != 0) == c.unicode => c.unicode as u64,
        _ => fail(state, ERROR_NOT_SUPPORTED, 0),
    }
}

fn monthcal_message(process: usize, state: &mut State, slot: usize,
                    message: u32, w: u64, l: u64) -> u64 {
    let c = state.gui.controls[slot];
    state.last_error = 0;
    match message {
        0x1001 => { // MCM_GETCURSEL
            if !cal_write(process, l, gui_cal_selected(&c)) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            1
        }
        0x1002 => { // MCM_SETCURSEL, silent
            let Some(d) = cal_read(process, l) else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            if !cal_in_range(&c, d) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            cal_store(&mut state.gui.controls[slot], d);
            state.gui.generation += 1; 1
        }
        0x1003 => 1, // MCM_GETMAXSELCOUNT: the one day there is
        0x1004 if w as u32 == 1 => 1,
        0x1005 => { // MCM_GETSELRANGE, the day as both ends
            let d = gui_cal_selected(&c);
            if !cal_write(process, l, d) || !cal_write(process, l + 16, d) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            1
        }
        0x1006 => { // MCM_SETSELRANGE, one day only
            let (Some(a), Some(b)) = (cal_read(process, l), cal_read(process, l + 16))
            else { return fail(state, ERROR_INVALID_PARAMETER, 0); };
            if a != b { return fail(state, ERROR_NOT_SUPPORTED, 0); }
            if !cal_in_range(&c, a) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            cal_store(&mut state.gui.controls[slot], a);
            state.gui.generation += 1; 1
        }
        0x1007 => { // MCM_GETMONTHRANGE, visible or with the partials
            let (vy, vm) = gui_cal_view(&c);
            let (a, b) = if w as u32 == 0 {
                ((vy, vm, 1), (vy, vm, gui_cal_days(vy, vm)))
            } else if w as u32 == 1 {
                (gui_cal_cell(&c, 0).4, gui_cal_cell(&c, 41).4)
            } else { return fail(state, ERROR_INVALID_PARAMETER, 0); };
            if !cal_write(process, l, a) || !cal_write(process, l + 16, b) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            (b.0 * 12 + b.1 - (a.0 * 12 + a.1) + 1) as u64
        }
        0x1009 => { // MCM_GETMINREQRECT
            let mut out = [0u8; 16];
            out[8..12].copy_from_slice(&280i32.to_le_bytes());
            out[12..16].copy_from_slice(&260i32.to_le_bytes());
            if l == 0 || !copy_to_user(process, l, &out) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            1
        }
        0x100c => { // MCM_SETTODAY, or the RTC again for NULL
            let d = if l == 0 { cal_today() }
                else if let Some(d) = cal_read(process, l) { d }
                else { return fail(state, ERROR_INVALID_PARAMETER, 0); };
            let c = &mut state.gui.controls[slot];
            c.parts[5] = d.0; c.parts[6] = d.1; c.parts[7] = d.2;
            state.gui.generation += 1; 0
        }
        0x100d => { // MCM_GETTODAY
            if !cal_write(process, l, gui_cal_today(&c)) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            1
        }
        0x100f => { // MCM_SETFIRSTDAYOFWEEK
            let day = l as u32 as i32;
            if !(0..=6).contains(&day) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let was = c.line;
            state.gui.controls[slot].line = day;
            state.gui.generation += 1; was as u64
        }
        0x1010 => c.line as u64,
        0x1011 => { // MCM_GETRANGE
            let mut flags = 0u64;
            if c.lo != 0 {
                if !cal_write(process, l, cal_unpack(c.lo)) {
                    return fail(state, ERROR_NOACCESS, 0);
                }
                flags |= 1;
            }
            if c.hi != 0 {
                if !cal_write(process, l + 16, cal_unpack(c.hi)) {
                    return fail(state, ERROR_NOACCESS, 0);
                }
                flags |= 2;
            }
            flags
        }
        0x1012 => { // MCM_SETRANGE, whole or nothing
            let flags = w as u32;
            if flags & !3 != 0 { return fail(state, ERROR_INVALID_PARAMETER, 0); }
            let lo = if flags & 1 != 0 {
                let Some(d) = cal_read(process, l) else {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                };
                cal_pack(d)
            } else { 0 };
            let hi = if flags & 2 != 0 {
                let Some(d) = cal_read(process, l + 16) else {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                };
                cal_pack(d)
            } else { 0 };
            if lo != 0 && hi != 0 && lo > hi {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let c = &mut state.gui.controls[slot];
            c.lo = lo; c.hi = hi;
            // A selection the new range leaves out moves to its end,
            // silently, rather than pointing at a day it forbids.
            let d = gui_cal_selected(c);
            if lo != 0 && cal_pack(d) < lo { cal_store(c, cal_unpack(lo)); }
            if hi != 0 && cal_pack(gui_cal_selected(c)) > hi {
                cal_store(c, cal_unpack(hi));
            }
            state.gui.generation += 1; 1
        }
        0x1013 => c.page.max(1) as u64,
        0x1014 => { // MCM_SETMONTHDELTA, 0 for the default month
            let delta = w as u32 as i32;
            if !(0..=24).contains(&delta) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let was = c.page.max(1);
            state.gui.controls[slot].page = if delta == 0 { 1 } else { delta };
            was as u64
        }
        0x2006 => c.unicode as u64, // CCM_GETUNICODEFORMAT
        0x2005 if (w as u32 != 0) == c.unicode => c.unicode as u64,
        _ => fail(state, ERROR_NOT_SUPPORTED, 0),
    }
}

/// Tab-control messages an ordinary program sends.  TCITEMA/W is
/// read whole (mask, text pointer and bound, lParam at the x64
/// offsets) and checked before a byte moves; image and state masks
/// are refused rather than stored and ignored.
fn tab_message(process: usize, state: &mut State, slot: usize,
               message: u32, w: u64, l: u64) -> u64 {
    let signed = |v: i32| v as i64 as u64;
    let index = w as u32 as i32;
    // Item structures first, while no state borrow is held.
    if matches!(message, 0x1305 | 0x1306 | 0x1307 | 0x133c | 0x133d | 0x133e) {
        let wide = message >= 0x133c;
        let op = if wide { message - 0x133c } else { message - 0x1305 }; // 0 get 1 set 2 insert
        let mut raw = [0u8; 40];
        if l == 0 || !copy_from_user(process, l, &mut raw) {
            return fail(state, ERROR_NOACCESS, if op == 2 { signed(-1) } else { 0 });
        }
        let mask = dword(&raw, 0);
        if mask == 0 || mask & !0x0009 != 0 || (op == 2 && mask & 1 == 0) {
            return fail(state, ERROR_NOT_SUPPORTED, if op == 2 { signed(-1) } else { 0 });
        }
        let c = state.gui.controls[slot];
        let count = gui_item_count(&c);
        if op == 0 {
            if index < 0 || index as usize >= count {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            if mask & 1 != 0 {
                let at = word(&raw, 16);
                let max = dword(&raw, 24) as i32;
                if at == 0 || max <= 0 { return fail(state, ERROR_INVALID_PARAMETER, 0); }
                let mut text = [0u8; 128];
                let t = gui_item(&c, index as usize);
                text[..t.len()].copy_from_slice(t);
                if wide {
                    if put_wide(process, at, &text[..t.len()], max as usize).is_none() {
                        return fail(state, ERROR_NOACCESS, 0);
                    }
                } else {
                    if gui_has_arabic(&text[..t.len()]) {
                        return fail(state, ERROR_NO_UNICODE_TRANSLATION, 0);
                    }
                    let n = t.len().min(max as usize - 1);
                    text[n] = 0;
                    if !copy_to_user(process, at, &text[..n + 1]) {
                        return fail(state, ERROR_NOACCESS, 0);
                    }
                }
            }
            if mask & 8 != 0 {
                raw[32..40].copy_from_slice(&c.item_data[index as usize].to_le_bytes());
                if !copy_to_user(process, l, &raw) { return fail(state, ERROR_NOACCESS, 0); }
            }
            state.last_error = 0; return 1;
        }
        let mut text = [0u8; 128];
        let text_len = if mask & 1 != 0 {
            let n = if wide {
                match user_wide_utf8(process, word(&raw, 16), &mut text[..127], false, false) {
                    Ok(n) => n, Err(why) => return fail(state, why, if op == 2 { signed(-1) } else { 0 }),
                }
            } else {
                let Some(n) = user_string(process, word(&raw, 16), &mut text[..64]) else {
                    return fail(state, ERROR_NOACCESS, if op == 2 { signed(-1) } else { 0 });
                };
                if !ascii(&text[..n]) {
                    return fail(state, ERROR_INVALID_PARAMETER, if op == 2 { signed(-1) } else { 0 });
                }
                n
            };
            if n == 0 || (gui_has_arabic(&text[..n]) && !c.unicode) {
                return fail(state, ERROR_INVALID_PARAMETER, if op == 2 { signed(-1) } else { 0 });
            }
            n
        } else { 0 };
        let g = &mut state.gui;
        if op == 2 {
            if index < 0 || index as usize > count || count >= 8
                || !tabs_fit(&c, gui_tab_width(&text[..text_len]) + 4) {
                return fail(state, ERROR_INVALID_PARAMETER, signed(-1));
            }
            let control = &mut g.controls[slot];
            let Some(at) = item_insert(control, index as usize, &text[..text_len]) else {
                return fail(state, ERROR_NOT_ENOUGH_MEMORY, signed(-1));
            };
            if mask & 8 != 0 { control.item_data[at] = word(&raw, 32); }
            if control.sel < 0 { control.sel = 0; }
            g.generation += 1; state.last_error = 0; return at as u64;
        }
        if index < 0 || index as usize >= count {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        }
        if mask & 1 != 0 {
            let old = gui_tab_width(gui_item(&c, index as usize));
            if !tabs_fit(&c, gui_tab_width(&text[..text_len]) - old) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let control = &mut g.controls[slot];
            let (sel, data) = (control.sel, control.item_data);
            item_delete(control, index as usize);
            if item_insert(control, index as usize, &text[..text_len]).is_none() {
                return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
            }
            control.sel = sel; control.item_data = data;
        }
        if mask & 8 != 0 { g.controls[slot].item_data[index as usize] = word(&raw, 32); }
        g.generation += 1; state.last_error = 0; return 1;
    }
    let c = state.gui.controls[slot];
    let count = gui_item_count(&c);
    state.last_error = 0;
    match message {
        0x1304 => count as u64,                 // TCM_GETITEMCOUNT
        0x1308 => {                             // TCM_DELETEITEM
            if index < 0 || index as usize >= count {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let g = &mut state.gui;
            let was = g.controls[slot].sel;
            item_delete(&mut g.controls[slot], index as usize);
            let control = &mut g.controls[slot];
            let left = gui_item_count(control) as i32;
            control.sel = if left == 0 { -1 }
                else if was == index { index.min(left - 1) }
                else { control.sel.clamp(0, left - 1) };
            g.generation += 1; 1
        }
        0x1309 => {                             // TCM_DELETEALLITEMS
            let g = &mut state.gui;
            g.controls[slot].text_len = 0;
            g.controls[slot].sel = -1;
            g.controls[slot].item_data = [0; GUI_MAX_ITEMS];
            g.generation += 1; 1
        }
        0x130a => {                             // TCM_GETITEMRECT
            if index < 0 || index as usize >= count || l == 0 {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let (x, y, tw, th) = gui_tab_rect(&c, index as usize);
            let rect = [x, y, x + tw, y + th];
            let mut out = [0u8; 16];
            for i in 0..4 { out[i*4..i*4+4].copy_from_slice(&rect[i].to_le_bytes()); }
            if !copy_to_user(process, l, &out) { return fail(state, ERROR_NOACCESS, 0); }
            1
        }
        0x130b | 0x132f => signed(c.sel),       // GETCURSEL / GETCURFOCUS
        0x130c => {                             // TCM_SETCURSEL, silent
            if index < -1 || (index >= 0 && index as usize >= count) {
                return fail(state, ERROR_INVALID_PARAMETER, signed(-1));
            }
            let was = c.sel;
            state.gui.controls[slot].sel = index;
            state.gui.generation += 1;
            signed(was)
        }
        0x130d => {                             // TCM_HITTEST
            let mut raw = [0u8; 12];
            if l == 0 || !copy_from_user(process, l, &mut raw) {
                return fail(state, ERROR_NOACCESS, signed(-1));
            }
            let (x, y) = (dword(&raw, 0) as i32, dword(&raw, 4) as i32);
            let mut found = -1i32;
            if (0..GUI_TAB_H).contains(&y) {
                for i in 0..count {
                    let (tx, _, tw, _) = gui_tab_rect(&c, i);
                    if x >= tx && x < tx + tw { found = i as i32; break; }
                }
            }
            raw[8..12].copy_from_slice(&(if found >= 0 { 6u32 } else { 1 }).to_le_bytes());
            if !copy_to_user(process, l, &raw) { return fail(state, ERROR_NOACCESS, signed(-1)); }
            signed(found)
        }
        0x1328 => {                             // TCM_ADJUSTRECT
            let mut raw = [0u8; 16];
            if l == 0 || !copy_from_user(process, l, &mut raw) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            let mut r = [0i32; 4];
            for i in 0..4 { r[i] = dword(&raw, i * 4) as i32; }
            if w as u32 != 0 { r = [r[0] + 8, r[1] + GUI_TAB_H + 6, r[2] - 8, r[3] - 8]; }
            else { r = [r[0] - 8, r[1] - GUI_TAB_H - 6, r[2] + 8, r[3] + 8]; }
            for i in 0..4 { raw[i*4..i*4+4].copy_from_slice(&r[i].to_le_bytes()); }
            if !copy_to_user(process, l, &raw) { return fail(state, ERROR_NOACCESS, 0); }
            1
        }
        0x132c => u64::from(count > 0),         // TCM_GETROWCOUNT
        0x2006 => c.unicode as u64,             // CCM_GETUNICODEFORMAT
        0x2005 if (w as u32 != 0) == c.unicode => c.unicode as u64,
        _ => fail(state, ERROR_NOT_SUPPORTED, 0),
    }
}

/// SetScrollInfo/GetScrollInfo and the older position, range and
/// arrow calls, for a SCROLLBAR control (SB_CTL) and for the
/// window's own SB_HORZ/SB_VERT bars when its style really asked
/// for them.  SCROLLINFO is read whole at its 28 bytes and checked
/// before a byte moves; a bar the style never asked for, SB_BOTH
/// and a control asked as a window bar are refused by name.
fn scroll_info_set(process: usize, state: &mut State, slot: usize, at: u64) -> u64 {
    let mut raw = [0u8; 28];
    if at == 0 || !copy_from_user(process, at, &mut raw) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let mask = dword(&raw, 4);
    if dword(&raw, 0) != 28 || mask & !0x1f != 0 {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let c = scroll_record(&state.gui, slot);
    let (lo, hi) = if mask & 1 != 0 {
        (dword(&raw, 8) as i32, dword(&raw, 12) as i32)
    } else { (c.lo, c.hi) };
    let page = if mask & 2 != 0 { dword(&raw, 16) } else { c.page as u32 };
    if hi < lo || hi as i64 - lo as i64 > 100_000_000 || page > 100_000_001 {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let g = &mut state.gui;
    let c = scroll_record_mut(g, slot);
    c.lo = lo; c.hi = hi; c.page = page as i32;
    if mask & 4 != 0 { c.sel = dword(&raw, 20) as i32; }
    scroll_normalize(c);
    let pos = c.sel;
    g.generation += 1;
    state.last_error = 0;
    pos as i64 as u64
}
fn scroll_info_get(process: usize, state: &mut State, slot: usize,
                   at: u64, mask_in: Option<u32>) -> u64 {
    let mut raw = [0u8; 28];
    if at == 0 || !copy_from_user(process, at, &mut raw) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let mask = mask_in.unwrap_or_else(|| dword(&raw, 4));
    if dword(&raw, 0) != 28 || mask == 0 || mask & !0x1f != 0 {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let c = scroll_record(&state.gui, slot);
    raw[4..8].copy_from_slice(&mask.to_le_bytes());
    if mask & 1 != 0 {
        raw[8..12].copy_from_slice(&c.lo.to_le_bytes());
        raw[12..16].copy_from_slice(&c.hi.to_le_bytes());
    }
    if mask & 2 != 0 { raw[16..20].copy_from_slice(&(c.page as u32).to_le_bytes()); }
    if mask & 4 != 0 { raw[20..24].copy_from_slice(&c.sel.to_le_bytes()); }
    if mask & 16 != 0 { raw[24..28].copy_from_slice(&c.parts[0].to_le_bytes()); }
    if !copy_to_user(process, at, &raw) { return fail(state, ERROR_NOACCESS, 0); }
    state.last_error = 0; 1
}
fn scroll_range_set(state: &mut State, slot: usize, lo: i32, hi: i32) -> bool {
    if hi < lo || hi as i64 - lo as i64 > 100_000_000 { return false; }
    let g = &mut state.gui;
    let c = scroll_record_mut(g, slot); c.lo = lo; c.hi = hi;
    scroll_normalize(c);
    g.generation += 1; true
}
fn scroll_pos_set(state: &mut State, slot: usize, pos: i32) -> i32 {
    let g = &mut state.gui;
    let c = scroll_record_mut(g, slot);
    let was = c.sel; c.sel = pos; scroll_normalize(c);
    if c.sel != was { g.generation += 1; }
    was
}
fn scroll_message(process: usize, state: &mut State, slot: usize,
                  message: u32, w: u64, l: u64) -> u64 {
    let i32of = |v: u64| v as u32 as i32;
    state.last_error = 0;
    match message {
        0x00e0 => scroll_pos_set(state, slot, i32of(w)) as i64 as u64, // SBM_SETPOS
        0x00e1 => scroll_record(&state.gui, slot).sel as i64 as u64,          // SBM_GETPOS
        0x00e2 | 0x00e6 => {                                            // SETRANGE[/REDRAW]
            if !scroll_range_set(state, slot, i32of(w), i32of(l)) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            1
        }
        0x00e3 => {                                                     // SBM_GETRANGE
            let c = scroll_record(&state.gui, slot);
            if (w != 0 && !copy_to_user(process, w, &c.lo.to_le_bytes()))
                || (l != 0 && !copy_to_user(process, l, &c.hi.to_le_bytes())) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            1
        }
        0x00e4 => {                                                     // SBM_ENABLE_ARROWS
            if w as u32 > 3 { return fail(state, ERROR_INVALID_PARAMETER, 0); }
            scroll_record_mut(&mut state.gui, slot).parts[1] = w as u32 as i32;
            state.gui.generation += 1; 1
        }
        0x00e9 => scroll_info_set(process, state, slot, l),
        0x00ea => scroll_info_get(process, state, slot, l, Some(w as u32)),
        _ => fail(state, ERROR_NOT_SUPPORTED, 0),
    }
}
/// ShowScrollBar(hwnd, SB_HORZ/SB_VERT/SB_BOTH/SB_CTL, show).
/// Hiding never destroys: range, page, position and disabled
/// arrows are exactly where the program left them when the bar
/// comes back, and SetScrollInfo still reaches a hidden bar.
/// Showing what is already shown changes nothing and sends no
/// WM_SIZE.  SB_BOTH is refused whole when the style asked for
/// only one bar, so half a call never happens.
fn show_scroll_bar(state: &mut State, a: &[u64]) -> u64 {
    let bar = a[1] as u32 as i32;
    let show = a[2] as u32 != 0;
    if !(0..=3).contains(&bar) {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    if bar == 2 { // SB_CTL: one SCROLLBAR control of the program's
        let Some(slot) = find_control(&state.gui, a[0]) else {
            return fail(state, if a[0] == HWND && state.gui.exists {
                ERROR_NOT_SUPPORTED } else { ERROR_INVALID_WINDOW_HANDLE }, 0);
        };
        if state.gui.controls[slot].kind != GUI_SCROLLBAR {
            return fail(state, ERROR_NOT_SUPPORTED, 0);
        }
        let g = &mut state.gui;
        if g.controls[slot].visible != show {
            g.controls[slot].visible = show;
            if !show {
                if g.focus == a[0] { g.focus = HWND; }
                if g.pressed == a[0] { g.pressed = 0; }
                if g.dragging == a[0] { g.dragging = 0; }
            }
            g.generation += 1;
        }
        state.last_error = 0;
        return 1;
    }
    if a[0] != HWND || !state.gui.exists {
        return fail(state, if find_control(&state.gui, a[0]).is_some() {
            ERROR_NOT_SUPPORTED } else { ERROR_INVALID_WINDOW_HANDLE }, 0);
    }
    let bars: &[usize] = match bar { 0 => &[0], 1 => &[1], _ => &[0, 1] };
    if bars.iter().any(|&i| !window_bar_present(&state.gui, i)) {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    let g = &mut state.gui;
    if bars.iter().all(|&i| g.win_bars[i].visible == show) {
        state.last_error = 0;
        return 1; // already so: no geometry moved, no WM_SIZE owed
    }
    for &i in bars {
        g.win_bars[i].visible = show;
        if !show && g.dragging == WIN_BAR_HANDLE + i as u64 { g.dragging = 0; }
    }
    // The client area really changed size, as in a resize: an open
    // menu or dropdown was laid out for the old one.
    g.menu_open = -1; g.menu_sub_open = -1;
    for c in g.controls.iter_mut() { c.open = false; }
    g.pressed = 0; g.selecting = 0; g.client_down = false;
    sync_window_bars(g);
    g.generation += 1;
    serial::write(b"win32 gui: ShowScrollBar bar=");
    serial::num(bar as u64);
    serial::write(if show { b" shown, client ".as_slice() } else { b" hidden, client " });
    serial::num(client_w_of(g) as u64); serial::write(b"x");
    serial::num(client_h_of(g) as u64); serial::write(b"\n");
    if g.visible && !g.minimized {
        let l = ((client_h_of(g) as u32 & 0xffff) << 16
                 | (client_w_of(g) as u32 & 0xffff)) as u64;
        enqueue(g, HWND, WM_SIZE, if g.zoomed { 2 } else { 0 }, l, 0);
        enqueue(g, HWND, WM_PAINT, 0, 0, 0);
    }
    state.last_error = 0;
    1
}
fn scroll_call(process: usize, state: &mut State, operation: u64, a: &[u64]) -> u64 {
    if operation == 309 { return show_scroll_bar(state, a); }
    let control = find_control(&state.gui, a[0])
        .filter(|&i| state.gui.controls[i].kind == GUI_SCROLLBAR);
    let slot = match a[1] as u32 as i32 {
        2 => control, // SB_CTL
        which @ (0 | 1) if a[0] == HWND && state.gui.exists
            && window_bar_present(&state.gui, which as usize) =>
            Some(MAX_CONTROLS + which as usize), // SB_HORZ / SB_VERT
        _ => return fail(state, if a[0] == HWND || control.is_some() {
            ERROR_NOT_SUPPORTED } else { ERROR_INVALID_WINDOW_HANDLE }, 0),
    };
    let Some(slot) = slot else {
        return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
    };
    let i32of = |v: u64| v as u32 as i32;
    state.last_error = 0;
    match operation {
        302 => scroll_info_set(process, state, slot, a[2]),
        303 => scroll_info_get(process, state, slot, a[2], None),
        304 => scroll_pos_set(state, slot, i32of(a[2])) as i64 as u64,
        305 => scroll_record(&state.gui, slot).sel as i64 as u64,
        306 => {
            if !scroll_range_set(state, slot, i32of(a[2]), i32of(a[3])) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            1
        }
        307 => {
            let c = scroll_record(&state.gui, slot);
            if (a[2] != 0 && !copy_to_user(process, a[2], &c.lo.to_le_bytes()))
                || (a[3] != 0 && !copy_to_user(process, a[3], &c.hi.to_le_bytes())) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            1
        }
        _ => { // 308 EnableScrollBar
            if a[2] as u32 > 3 { return fail(state, ERROR_INVALID_PARAMETER, 0); }
            scroll_record_mut(&mut state.gui, slot).parts[1] = a[2] as u32 as i32;
            state.gui.generation += 1; 1
        }
    }
}

/// Status-bar and up-down messages an ordinary program sends.
/// Parts, texts and ranges are checked whole before a byte moves;
/// simple mode, icons, owner-drawn parts, acceleration tables and a
/// hex base are refused, never imitated.
fn status_spin_message(process: usize, state: &mut State, slot: usize,
                       message: u32, w: u64, l: u64) -> u64 {
    let signed = |v: i32| v as i64 as u64;
    let i32of = |v: u64| v as u32 as i32;
    if state.gui.controls[slot].kind == GUI_STATUS {
        let c = state.gui.controls[slot];
        let part = (w as u32 & 0xff) as usize;
        state.last_error = 0;
        return match message {
            0x0401 | 0x040b => { // SB_SETTEXTA / W
                if part >= c.part_count as usize || w as u32 & !0x0cff != 0 {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                }
                let mut text = [0u8; 128];
                let n = if l == 0 { 0 } else if message == 0x040b {
                    match user_wide_utf8(process, l, &mut text[..127], false, false) {
                        Ok(n) => n, Err(why) => return fail(state, why, 0),
                    }
                } else {
                    let Some(n) = user_string(process, l, &mut text[..64]) else {
                        return fail(state, ERROR_NOACCESS, 0);
                    };
                    let Some(n) = control_text(&mut text, n, false) else {
                        return fail(state, ERROR_INVALID_PARAMETER, 0);
                    };
                    n
                };
                if gui_has_arabic(&text[..n]) && !c.unicode {
                    return fail(state, ERROR_NO_UNICODE_TRANSLATION, 0);
                }
                let g = &mut state.gui;
                let mut texts = status_texts(&g.controls[slot]);
                texts[part] = [0; 128];
                texts[part][..n].copy_from_slice(&text[..n]);
                texts[part][127] = n as u8;
                status_store(&mut g.controls[slot], &texts);
                g.generation += 1; 1
            }
            0x0402 | 0x040d => { // SB_GETTEXTA / W
                if part >= c.part_count as usize || l == 0 {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                }
                let t = gui_item(&c, part);
                if message == 0x040d {
                    return match put_wide(process, l, t, 128) {
                        Some(n) => n as u64,
                        None => fail(state, ERROR_NOACCESS, 0),
                    };
                }
                if gui_has_arabic(t) {
                    return fail(state, ERROR_NO_UNICODE_TRANSLATION, 0);
                }
                let mut out = [0u8; 128];
                out[..t.len()].copy_from_slice(t);
                if !copy_to_user(process, l, &out[..t.len()+1]) {
                    return fail(state, ERROR_NOACCESS, 0);
                }
                t.len() as u64
            }
            0x0403 | 0x040c => { // SB_GETTEXTLENGTHA / W
                if part >= c.part_count as usize {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                }
                let t = gui_item(&c, part);
                if message == 0x0403 && gui_has_arabic(t) {
                    return fail(state, ERROR_NO_UNICODE_TRANSLATION, 0);
                }
                (if message == 0x040c { char_count(t) } else { t.len() }) as u64
            }
            0x0404 => { // SB_SETPARTS(count, right edges; -1 = the rest)
                let count = w as u32 as usize;
                if !(1..=8).contains(&count) || l == 0 {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                }
                let mut raw = [0u8; 32];
                if !copy_from_user(process, l, &mut raw[..count*4]) {
                    return fail(state, ERROR_NOACCESS, 0);
                }
                let mut parts = [0i32; 8]; let mut previous = 0;
                for i in 0..count {
                    let mut edge = i32::from_le_bytes(
                        raw[i*4..i*4+4].try_into().unwrap());
                    if edge == -1 && i + 1 == count { edge = c.w; }
                    if edge <= previous || edge > c.w {
                        return fail(state, ERROR_INVALID_PARAMETER, 0);
                    }
                    parts[i] = edge; previous = edge;
                }
                let g = &mut state.gui;
                let texts = status_texts(&g.controls[slot]);
                g.controls[slot].parts = parts;
                g.controls[slot].part_count = count as u8;
                status_store(&mut g.controls[slot], &texts);
                g.generation += 1; 1
            }
            0x0406 => { // SB_GETPARTS(max, edges or NULL)
                if l != 0 {
                    let n = (w as u32 as usize).min(c.part_count as usize);
                    let mut raw = [0u8; 32];
                    for i in 0..n {
                        raw[i*4..i*4+4].copy_from_slice(&c.parts[i].to_le_bytes());
                    }
                    if !copy_to_user(process, l, &raw[..n*4]) {
                        return fail(state, ERROR_NOACCESS, 0);
                    }
                }
                c.part_count as u64
            }
            0x0405 => { // SB_GETBORDERS
                let raw = [2i32, 2, 4];
                let mut out = [0u8; 12];
                for i in 0..3 { out[i*4..i*4+4].copy_from_slice(&raw[i].to_le_bytes()); }
                if l == 0 || !copy_to_user(process, l, &out) {
                    return fail(state, ERROR_NOACCESS, 0);
                }
                1
            }
            0x040a => { // SB_GETRECT(part, RECT*)
                if part >= c.part_count as usize || l == 0 {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                }
                let left = if part == 0 { 0 } else { c.parts[part-1] };
                let rect = [left, 0, c.parts[part], c.h];
                let mut out = [0u8; 16];
                for i in 0..4 { out[i*4..i*4+4].copy_from_slice(&rect[i].to_le_bytes()); }
                if !copy_to_user(process, l, &out) {
                    return fail(state, ERROR_NOACCESS, 0);
                }
                1
            }
            0x040e => 0, // SB_ISSIMPLE: never, and SB_SIMPLE says so
            0x0409 if w as u32 == 0 => 1,
            _ => fail(state, ERROR_NOT_SUPPORTED, 0),
        };
    }
    // The up-down.  Programmatic changes sync the buddy but send no
    // WM_VSCROLL; only the user's mouse and keyboard do.
    let g = &mut state.gui;
    let c = g.controls[slot];
    let set_range = |g: &mut Gui, lo: i32, hi: i32| -> bool {
        if hi <= lo || hi as i64 - lo as i64 > 100_000_000 { return false; }
        g.controls[slot].lo = lo; g.controls[slot].hi = hi;
        let v = g.controls[slot].sel;
        range_set(g, slot, v as i64);
        spin_sync(g, slot, false);
        g.generation += 1; true
    };
    state.last_error = 0;
    match message {
        0x0465 => { // UDM_SETRANGE: low word upper, high word lower
            let hi = (l & 0xffff) as u16 as i16 as i32;
            let lo = ((l >> 16) & 0xffff) as u16 as i16 as i32;
            if !set_range(g, lo, hi) { return fail(state, ERROR_INVALID_PARAMETER, 0); }
            0
        }
        0x0466 => (((c.lo as u32 & 0xffff) << 16) | (c.hi as u32 & 0xffff)) as u64,
        0x046f => { // UDM_SETRANGE32(lower, upper)
            if !set_range(g, i32of(w), i32of(l)) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            0
        }
        0x0470 => { // UDM_GETRANGE32(lower*, upper*)
            if (w != 0 && !copy_to_user(process, w, &c.lo.to_le_bytes()))
                || (l != 0 && !copy_to_user(process, l, &c.hi.to_le_bytes())) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            0
        }
        0x0467 | 0x0471 => { // UDM_SETPOS / SETPOS32 -> the old value
            let was = range_set(g, slot, i32of(l) as i64);
            spin_sync(g, slot, false);
            signed(was)
        }
        0x0468 => { // UDM_GETPOS: high word set when the buddy is no number
            let ok = spin_from_buddy(g, slot);
            let v = g.controls[slot].sel as u32 & 0xffff;
            (if ok { v } else { v | 0x0001_0000 }) as u64
        }
        0x0472 => { // UDM_GETPOS32(0, error* or NULL)
            let ok = spin_from_buddy(g, slot);
            if l != 0 && !copy_to_user(process, l,
                    &(if ok { 0u32 } else { 1 }).to_le_bytes()) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            signed(g.controls[slot].sel)
        }
        0x0469 => { // UDM_SETBUDDY(EDIT or NULL) -> the old buddy
            if w != 0 && find_control(g, w)
                    .is_none_or(|i| g.controls[i].kind != GUI_EDIT) {
                return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
            }
            let was = g.controls[slot].buddy;
            g.controls[slot].buddy = w;
            spin_sync(g, slot, false);
            g.generation += 1; was
        }
        0x046a => c.buddy,
        0x046d => if w as u32 == 10 { 10 } // UDM_SETBASE: decimal only
                  else { fail(state, ERROR_NOT_SUPPORTED, 0) },
        0x046e => 10,
        _ => fail(state, ERROR_NOT_SUPPORTED, 0),
    }
}

/// Progress-bar and trackbar messages an ordinary program sends.
/// Values clamp to the real range; programmatic changes send no
/// WM_HSCROLL (only the user's mouse and keyboard do), as on
/// Windows.  Unsupported messages are refused, never imitated.
fn range_message(process: usize, state: &mut State, slot: usize,
                 message: u32, w: u64, l: u64) -> u64 {
    let signed = |v: i32| v as i64 as u64;
    let i32of = |v: u64| v as u32 as i32;
    let kind = state.gui.controls[slot].kind;
    // PBM_GETRANGE may write a PBRANGE; check it before changing.
    if kind == GUI_PROGRESS && message == 0x0407 && l != 0 {
        let c = state.gui.controls[slot];
        let mut out = [0u8; 8];
        out[..4].copy_from_slice(&c.lo.to_le_bytes());
        out[4..].copy_from_slice(&c.hi.to_le_bytes());
        if !copy_to_user(process, l, &out) { return fail(state, ERROR_NOACCESS, 0); }
        state.last_error = 0;
        return signed(if w as u32 != 0 { c.lo } else { c.hi });
    }
    let g = &mut state.gui;
    let c = g.controls[slot];
    let set_range = |g: &mut Gui, lo: i32, hi: i32| -> bool {
        if hi <= lo || hi as i64 - lo as i64 > 100_000_000 { return false; }
        let c = &mut g.controls[slot];
        c.lo = lo; c.hi = hi; c.sel = c.sel.clamp(lo, hi);
        c.line = c.line.clamp(1, hi - lo); c.page = c.page.clamp(1, hi - lo);
        g.generation += 1; true
    };
    state.last_error = 0;
    if kind == GUI_PROGRESS {
        return match message {
            0x0401 => { // PBM_SETRANGE, two 16-bit values
                let (lo, hi) = ((l & 0xffff) as u16 as i16 as i32,
                                ((l >> 16) & 0xffff) as u16 as i16 as i32);
                if !set_range(g, lo, hi) { return fail(state, ERROR_INVALID_PARAMETER, 0); }
                ((c.hi as u32 & 0xffff) << 16 | (c.lo as u32 & 0xffff)) as u64
            }
            0x0406 => { // PBM_SETRANGE32
                if !set_range(g, i32of(w), i32of(l)) { return fail(state, ERROR_INVALID_PARAMETER, 0); }
                1
            }
            0x0407 => signed(if w as u32 != 0 { c.lo } else { c.hi }),
            0x0408 => signed(c.sel), // PBM_GETPOS
            0x0402 => signed(range_set(g, slot, i32of(w) as i64)), // SETPOS
            0x0403 => signed(range_set(g, slot, c.sel as i64 + i32of(w) as i64)), // DELTAPOS
            0x0404 => { // PBM_SETSTEP
                let step = i32of(w);
                if step == 0 || step.unsigned_abs() > 100_000_000 {
                    return fail(state, ERROR_INVALID_PARAMETER, 0);
                }
                g.controls[slot].line = step; signed(c.line)
            }
            0x0405 => signed(range_set(g, slot, c.sel as i64 + c.line as i64)), // STEPIT
            _ => fail(state, ERROR_NOT_SUPPORTED, 0),
        };
    }
    match message {
        0x0400 => signed(c.sel),       // TBM_GETPOS
        0x0401 => signed(c.lo),
        0x0402 => signed(c.hi),
        0x0405 => { if w as u32 != 0 { range_set(g, slot, i32of(l) as i64); } 0 } // SETPOS
        0x0406 => { // TBM_SETRANGE
            let (lo, hi) = ((l & 0xffff) as u16 as i16 as i32,
                            ((l >> 16) & 0xffff) as u16 as i16 as i32);
            if !set_range(g, lo, hi) { return fail(state, ERROR_INVALID_PARAMETER, 0); }
            0
        }
        0x0407 => { if !set_range(g, i32of(l), c.hi) { return fail(state, ERROR_INVALID_PARAMETER, 0); } 0 }
        0x0408 => { if !set_range(g, c.lo, i32of(l)) { return fail(state, ERROR_INVALID_PARAMETER, 0); } 0 }
        0x0415 => { // TBM_SETPAGESIZE
            let v = i32of(l); if v < 1 { return fail(state, ERROR_INVALID_PARAMETER, 0); }
            g.controls[slot].page = v.min(c.hi - c.lo); signed(c.page)
        }
        0x0416 => signed(c.page),
        0x0417 => { // TBM_SETLINESIZE
            let v = i32of(l); if v < 1 { return fail(state, ERROR_INVALID_PARAMETER, 0); }
            g.controls[slot].line = v.min(c.hi - c.lo); signed(c.line)
        }
        0x0418 => signed(c.line),
        _ => fail(state, ERROR_NOT_SUPPORTED, 0),
    }
}

/// The LISTBOX and COMBOBOX messages an ordinary program sends,
/// with the ordinary answers: an index, a count, LB_ERR/CB_ERR (-1)
/// for a bad index and LB_ERRSPACE/CB_ERRSPACE (-2) when the bounded
/// table is full.  Programmatic selection sends no notification, as
/// on Windows; only the user's mouse and keyboard do.
fn list_message(process: usize, state: &mut State, slot: usize,
                message: u32, w: u64, l: u64, wide: bool) -> u64 {
    let list = state.gui.controls[slot].kind == GUI_LIST;
    // One body for both classes: their message numbers differ, the
    // control underneath is the same bounded item table.
    let op = if list {
        match message {
            0x0180 => 1, 0x0181 => 2, 0x0182 => 3, 0x0184 => 4,
            0x0186 => 5, 0x0187 => 6, 0x0188 => 7, 0x0189 => 8,
            0x018a => 9, 0x018b => 10, 0x018c => 11, 0x018e => 12,
            0x018f => 13, 0x0197 => 14, 0x0199 => 15, 0x019a => 16,
            0x01a2 => 17, _ => 0,
        }
    } else {
        match message {
            0x0143 => 1, 0x014a => 2, 0x0144 => 3, 0x014b => 4,
            0x014e => 5, 0x0147 => 7, 0x0148 => 8, 0x0149 => 9,
            0x0146 => 10, 0x014d => 11, 0x014c => 13, 0x0150 => 15,
            0x0151 => 16, 0x0158 => 17, 0x014f => 18, 0x0157 => 19,
            _ => 0,
        }
    };
    if op == 0 { return fail(state, ERROR_NOT_SUPPORTED, 0); }
    let signed = |v: i32| v as i64 as u64;
    // String arguments are read whole and checked before any change.
    let mut item = [0u8; 128];
    let item_len = if matches!(op, 1 | 2 | 11 | 13 | 17) {
        let n = if wide {
            match user_wide_utf8(process, l, &mut item[..127], false, false) {
                Ok(n) => n,
                Err(why) => return fail(state, why, signed(-1)),
            }
        } else {
            let Some(n) = user_string(process, l, &mut item[..64]) else {
                return fail(state, ERROR_NOACCESS, signed(-1));
            };
            if !ascii(&item[..n]) {
                return fail(state, ERROR_INVALID_PARAMETER, signed(-1));
            }
            n
        };
        if n == 0 || (gui_has_arabic(&item[..n])
                      && !state.gui.controls[slot].unicode) {
            return fail(state, ERROR_INVALID_PARAMETER, signed(-1));
        }
        n
    } else { 0 };
    let gui = &mut state.gui;
    let c = &mut gui.controls[slot];
    let count = gui_item_count(c);
    let index = w as u32 as i32;
    state.last_error = 0;
    match op {
        1 | 2 => { // ADDSTRING (sorted when the style says) / INSERTSTRING
            let at = if op == 2 {
                if index == -1 { count }
                else if index < 0 || index as usize > count { return signed(-1); }
                else { index as usize }
            } else if c.sorted {
                (0..count).find(|&i| {
                    let other = gui_item(c, i);
                    other.iter().map(|&b| fold(b)).gt(item[..item_len].iter().map(|&b| fold(b)))
                }).unwrap_or(count)
            } else { count };
            match item_insert(c, at, &item[..item_len]) {
                Some(i) => { gui.generation += 1; i as u64 }
                None => signed(-2),
            }
        }
        3 => { // DELETESTRING -> items left
            if index < 0 || !item_delete(c, index as usize) { return signed(-1); }
            gui.generation += 1;
            gui_item_count(&gui.controls[slot]) as u64
        }
        4 => { // RESETCONTENT
            c.text_len = 0; c.sel = -1; c.top = 0; c.open = false;
            c.item_data = [0; GUI_MAX_ITEMS];
            gui.generation += 1; 0
        }
        5 => { // SETCURSEL, -1 clears; no notification
            if index < -1 || index as usize >= count && index >= 0 {
                return signed(-1);
            }
            c.sel = index;
            let rows = if list { gui_list_rows(c) } else { 8 };
            item_reveal(c, rows);
            gui.generation += 1;
            signed(index)
        }
        6 => (index >= 0 && c.sel == index) as u64, // LB_GETSEL
        7 => signed(c.sel),                        // GETCURSEL
        8 => { // GETTEXT / CB_GETLBTEXT: the caller's buffer, checked whole
            if index < 0 || index as usize >= count { return signed(-1); }
            let mut out = [0u8; 128];
            let bytes = gui_item(c, index as usize);
            out[..bytes.len()].copy_from_slice(bytes);
            let n = bytes.len();
            if wide {
                return match put_wide(process, l, &out[..n], n + 1) {
                    Some(units) => units as u64,
                    None => fail(state, ERROR_NOACCESS, signed(-1)),
                };
            }
            if gui_has_arabic(&out[..n]) {
                return fail(state, ERROR_NO_UNICODE_TRANSLATION, signed(-1));
            }
            if !copy_to_user(process, l, &out[..n + 1]) {
                return fail(state, ERROR_NOACCESS, signed(-1));
            }
            n as u64
        }
        9 => if index < 0 || index as usize >= count { signed(-1) }
             else if wide { char_count(gui_item(c, index as usize)) as u64 }
             else { gui_item(c, index as usize).len() as u64 },
        10 => count as u64,
        11 => { // SELECTSTRING: find by prefix and choose, silently
            let found = item_find(c, index, &item[..item_len], false);
            if found >= 0 {
                c.sel = found;
                let rows = if list { gui_list_rows(c) } else { 8 };
                item_reveal(c, rows);
                gui.generation += 1;
            }
            signed(found)
        }
        12 => c.top as u64, // LB_GETTOPINDEX
        13 => signed(item_find(c, index, &item[..item_len], false)),
        14 => { // LB_SETTOPINDEX
            if index < 0 || index as usize >= count.max(1) { return signed(-1); }
            c.top = (index as usize).min(count.saturating_sub(gui_list_rows(c)));
            gui.generation += 1; 0
        }
        15 => if index < 0 || index as usize >= count { signed(-1) }
              else { c.item_data[index as usize] },
        16 => { // SETITEMDATA
            if index < 0 || index as usize >= count { return signed(-1); }
            c.item_data[index as usize] = l; 0
        }
        17 => signed(item_find(c, index, &item[..item_len], true)),
        18 => { // CB_SHOWDROPDOWN
            c.open = w as u32 != 0 && count > 0;
            if c.open { item_reveal(c, 8); }
            gui.generation += 1; 1
        }
        _ => c.open as u64, // CB_GETDROPPEDSTATE
    }
}

// ---- CRT foundation: modules, dynamic lookup, TLS slots, clocks ------------
//
// What a CRT startup asks for before main: who am I, where is my
// image, resolve a function by name, a TLS slot, a clock.  The PEB
// and TEBs themselves are built in main.rs; here are the calls.
// Bounds, stated: module handles exist for the EXE, its DLLs and
// the system subsets (pseudo-modules, no PE image behind the
// user32/gdi32 tokens); LoadLibraryA maps a new DLL mid-run at the
// next of the four DLL slots (dependencies must already be loaded,
// DllMain runs in ring 3 before it returns, FreeLibrary never
// unmaps) and refuses with 126 what it cannot map;
// GetProcAddress resolves named exports only, ordinals are 127;
// there is no environment, so GetEnvironmentVariableA is always
// 203; TLS is 64 TlsAlloc slots whose values live in each TEB, not
// the PE TLS directory (still refused at load).

fn basename(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|&b| b == b'/' || b == b'\\') {
        Some(i) => &path[i + 1..],
        None => path,
    }
}

/// A module name as programs spell it: any path prefix is dropped,
/// case does not matter, and the extension may be left off
/// ("kernel32" finds kernel32.dll), as on Windows.
fn module_by_name(state: &State, name: &[u8]) -> Option<u64> {
    let wanted = basename(name);
    let matches = |candidate: &[u8]| {
        wanted.eq_ignore_ascii_case(candidate)
            || (candidate.len() > 4
                && wanted.eq_ignore_ascii_case(&candidate[..candidate.len() - 4]))
    };
    if matches(basename(&state.exe_path[..state.exe_path_len])) {
        return Some(pe::BASE);
    }
    for dll in &state.dlls[..state.dll_count] {
        if dll.flags & pe::DLL_LOADED != 0
            && matches(basename(&dll.path[..dll.path_len]))
        {
            return Some(dll.base);
        }
    }
    for (dll, base) in [
        (b"kernel32.dll".as_slice(), pe::KERNEL32_BASE),
        (b"user32.dll", pe::USER32_BASE),
        (b"gdi32.dll", pe::GDI32_BASE),
        (b"d3d11.dll", pe::D3D11_BASE),
        (b"comdlg32.dll", pe::COMDLG32_BASE),
        (b"comctl32.dll", pe::COMCTL32_BASE),
        (b"shell32.dll", pe::SHELL32_BASE),
        (b"ole32.dll", pe::OLE32_BASE),
        (b"advapi32.dll", pe::ADVAPI32_BASE),
        (b"dxgi.dll", pe::DXGI_BASE),
        (b"d2d1.dll", pe::D2D1_BASE),
        (b"dwrite.dll", pe::DWRITE_BASE),
        (b"dwmapi.dll", pe::DWMAPI_BASE),
        (b"windowscodecs.dll", pe::WINDOWSCODECS_BASE),
        (b"shlwapi.dll", pe::SHLWAPI_BASE),
        (b"ntdll.dll", pe::NTDLL_BASE),
        (b"bcryptprimitives.dll", pe::BCRYPTPRIMITIVES_BASE),
        (b"uxtheme.dll", pe::UXTHEME_BASE),
    ] {
        if matches(dll) {
            return Some(base);
        }
    }
    None
}

fn known_module(state: &State, module: u64) -> bool {
    module == pe::BASE
        || state.dlls[..state.dll_count]
            .iter()
            .any(|d| d.base == module && d.flags & pe::DLL_LOADED != 0)
        || [pe::KERNEL32_BASE, pe::USER32_BASE, pe::GDI32_BASE, pe::D3D11_BASE, pe::COMDLG32_BASE, pe::COMCTL32_BASE, pe::SHELL32_BASE, pe::OLE32_BASE, pe::ADVAPI32_BASE, pe::DXGI_BASE, pe::D2D1_BASE, pe::DWRITE_BASE, pe::DWMAPI_BASE, pe::WINDOWSCODECS_BASE, pe::SHLWAPI_BASE, pe::NTDLL_BASE, pe::BCRYPTPRIMITIVES_BASE, pe::UXTHEME_BASE].contains(&module)
}

/// The full name the Win32 path queries report: Flow's C: mapping of
/// FLOWDATA for real files, the plain name for system subsets.
fn module_full_name(state: &State, module: u64, out: &mut [u8; 100]) -> Option<usize> {
    let path: &[u8] = if module == pe::BASE {
        &state.exe_path[..state.exe_path_len]
    } else if let Some(dll) = state.dlls[..state.dll_count]
        .iter()
        .find(|d| d.base == module && d.flags & pe::DLL_LOADED != 0)
    {
        &dll.path[..dll.path_len]
    } else {
        let plain: &[u8] = match module {
            pe::KERNEL32_BASE => b"KERNEL32.DLL",
            pe::USER32_BASE => b"USER32.DLL",
            pe::GDI32_BASE => b"GDI32.DLL",
            pe::D3D11_BASE => b"D3D11.DLL",
            pe::COMDLG32_BASE => b"COMDLG32.DLL",
            pe::COMCTL32_BASE => b"COMCTL32.DLL",
            pe::SHELL32_BASE => b"SHELL32.DLL",
            pe::OLE32_BASE => b"OLE32.DLL",
            pe::ADVAPI32_BASE => b"ADVAPI32.DLL",
            pe::DXGI_BASE => b"DXGI.DLL",
            pe::D2D1_BASE => b"D2D1.DLL",
            pe::DWRITE_BASE => b"DWRITE.DLL",
            pe::DWMAPI_BASE => b"DWMAPI.DLL",
            pe::WINDOWSCODECS_BASE => b"WINDOWSCODECS.DLL",
            pe::SHLWAPI_BASE => b"SHLWAPI.DLL",
            pe::NTDLL_BASE => b"NTDLL.DLL",
            pe::BCRYPTPRIMITIVES_BASE => b"BCRYPTPRIMITIVES.DLL",
            pe::UXTHEME_BASE => b"UXTHEME.DLL",
            _ => return None,
        };
        out[..plain.len()].copy_from_slice(plain);
        return Some(plain.len());
    };
    out[..3].copy_from_slice(b"C:\\");
    let mut n = 3;
    for &b in path {
        if n >= out.len() {
            break;
        }
        out[n] = if b == b'/' { b'\\' } else { b };
        n += 1;
    }
    Some(n)
}

fn module_handle_a(process: usize, state: &mut State, at: u64, load: bool) -> u64 {
    // GetModuleHandleA(NULL) is the EXE itself; LoadLibraryA(NULL)
    // is not a thing and is refused as an invalid parameter.
    if at == 0 {
        if load {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        }
        state.last_error = 0;
        return pe::BASE;
    }
    // The compat stub freeing the loader lock after DllMain.
    if load && at == u64::MAX {
        if state.pending_owner == caller() + 1 {
            state.pending_owner = 0;
        }
        state.last_error = 0;
        return 1;
    }
    let mut name = [0u8; 128];
    let Some(n) = user_path(process, at, &mut name) else {
        return fail(state, ERROR_NOACCESS, 0);
    };
    if let Some(base) = module_by_name(state, &name[..n]) {
        if load {
            if let Some(i) = dll_index(state, base) {
                state.dlls[i].ref_count =
                    state.dlls[i].ref_count.saturating_add(1);
            }
            patch_loader_queue(process, &[], 0, 0);
        }
        state.last_error = 0;
        return base;
    }
    if !load {
        return fail(state, ERROR_MOD_NOT_FOUND, 0);
    }
    // LoadLibrary of a DLL that is not loaded yet: the whole
    // dependency graph, mapped and bound now, attach queue run
    // by the compat stub in ring 3 before the call returns
    // (win_loader.rs states the bounds).
    load_by_name(process, state, &name[..n], true)
}

/// RtlGetVersion returns NTSTATUS, and does not make a Win32 last-error call.
/// Only the two documented layouts are accepted; commit the whole checked
/// output at once. The profile is kernel-owned, not copied from the user PEB.
fn rtl_get_version(process: usize, output: u64) -> u64 {
    const STATUS_ACCESS_VIOLATION: u64 = 0xc000_0005;
    const STATUS_INVALID_PARAMETER: u64 = 0xc000_000d;
    const BASIC_SIZE: u32 = 276;
    const EXTENDED_SIZE: u32 = 284;
    let mut raw_size = [0u8; 4];
    if !copy_from_user(process, output, &mut raw_size) {
        return STATUS_ACCESS_VIOLATION;
    }
    let size = u32::from_le_bytes(raw_size);
    if !matches!(size, BASIC_SIZE | EXTENDED_SIZE) {
        return STATUS_INVALID_PARAMETER;
    }
    let mut raw = [0u8; EXTENDED_SIZE as usize];
    for (i, field) in [size, pe::WIN_MAJOR, pe::WIN_MINOR, pe::WIN_BUILD as u32, pe::WIN_PLATFORM]
        .into_iter().enumerate()
    {
        raw[i * 4..i * 4 + 4].copy_from_slice(&field.to_le_bytes());
    }
    // No service pack or server roles are advertised.
    raw[282] = 1; // VER_NT_WORKSTATION in RTL_OSVERSIONINFOEXW
    if copy_to_user(process, output, &raw[..size as usize]) {
        0 // STATUS_SUCCESS
    } else {
        STATUS_ACCESS_VIOLATION
    }
}

/// The current-process pseudohandle only. Flow does not implement cross-process
/// handles, a Windows parent process, or WOW64. No kernel addresses are exported.
fn nt_query_information_process(process: usize, a: &[u64; 12]) -> u64 {
    const STATUS_INVALID_INFO_CLASS: u64 = 0xc000_0003;
    const STATUS_INFO_LENGTH_MISMATCH: u64 = 0xc000_0004;
    const STATUS_ACCESS_VIOLATION: u64 = 0xc000_0005;
    const STATUS_INVALID_HANDLE: u64 = 0xc000_0008;
    let class = a[1] as u32;
    let mut info = [0u8; 48];
    let size: u32 = match class {
        0 => { // x64 PROCESS_BASIC_INFORMATION
            info[..4].copy_from_slice(&STILL_ACTIVE.to_le_bytes());
            info[8..16].copy_from_slice(&pe::PEB_ADDR.to_le_bytes());
            info[16..24].copy_from_slice(&1u64.to_le_bytes()); // one CPU, as in PEB
            info[24..28].copy_from_slice(&8u32.to_le_bytes()); // normal Win32 base priority profile
            info[32..40].copy_from_slice(&(pe_pid(active_slot()) as u64).to_le_bytes());
            // InheritedFromUniqueProcessId = 0: the Flow desktop started the guest.
            48
        }
        26 => 8, // ProcessWow64Information: native x64, no 32-bit PEB
        _ => return STATUS_INVALID_INFO_CLASS,
    };
    if a[0] != CURRENT_PROCESS_HANDLE {
        return STATUS_INVALID_HANDLE;
    }
    let output = a[2];
    let output_size = a[3] as u32;
    let returned = a[4];
    if returned != 0 && !user_write_range(process, returned, 4) {
        return STATUS_ACCESS_VIOLATION;
    }
    if output_size != size {
        if returned != 0 {
            copy_to_user(process, returned, &size.to_le_bytes());
        }
        return STATUS_INFO_LENGTH_MISMATCH;
    }
    if !copy_to_user(process, output, &info[..size as usize]) {
        return STATUS_ACCESS_VIOLATION;
    }
    if returned != 0 {
        copy_to_user(process, returned, &size.to_le_bytes());
    }
    0 // STATUS_SUCCESS; Win32 last error untouched
}

/// The public type name of a live object owned by this caller. This doesn't
/// advertise ObjectBasicInformation, global tables, or undocumented counts.
fn nt_query_object(process: usize, state: &State, a: &[u64; 12]) -> u64 {
    const STATUS_INVALID_INFO_CLASS: u64 = 0xc000_0003;
    const STATUS_INFO_LENGTH_MISMATCH: u64 = 0xc000_0004;
    const STATUS_ACCESS_VIOLATION: u64 = 0xc000_0005;
    const STATUS_INVALID_HANDLE: u64 = 0xc000_0008;
    const STATUS_INVALID_PARAMETER: u64 = 0xc000_000d;
    const HEADER: usize = 104; // x64 UNICODE_STRING + public reserved ULONG[22]
    if a[1] as u32 != 2 { return STATUS_INVALID_INFO_CLASS; }
    let handle = a[0];
    let name: &[u8] = if let Some(slot) = sync_object_of(state, handle) {
        match sync_table()[slot].kind {
            SYNC_MUTEX => b"Mutant",
            SYNC_EVENT => b"Event",
            SYNC_SEMAPHORE => b"Semaphore",
            _ => return STATUS_INVALID_HANDLE,
        }
    } else if find_file(state, handle).is_some() || find_volume_handle(state, handle).is_some()
        || is_named_pipe_handle(process, handle)
    {
        b"File"
    } else if find_thread(state, handle).is_some() || find_child(state, handle, true).is_some() {
        b"Thread"
    } else if find_child(state, handle, false).is_some() {
        b"Process"
    } else {
        return STATUS_INVALID_HANDLE;
    };

    let name_bytes = name.len() * 2;
    let string_bytes = name_bytes + 2; // including the terminator
    let total = HEADER + string_bytes;
    let length = (total as u32).to_le_bytes();
    let (output, capacity, returned) = (a[2], a[3] as u32 as usize, a[4]);
    if returned != 0 && !user_write_range(process, returned, 4) { return STATUS_ACCESS_VIOLATION; }
    if returned != 0 && io_ranges_overlap(output, capacity.min(total) as u64, returned, 4) {
        return STATUS_INVALID_PARAMETER;
    }
    if capacity < total {
        if returned != 0 { let _ = copy_to_user(process, returned, &length); }
        return STATUS_INFO_LENGTH_MISMATCH;
    }
    if !user_write_range(process, output, total) { return STATUS_ACCESS_VIOLATION; }
    let mut buffer = [0u8; HEADER + 20]; // longest handled name: Semaphore + NUL
    buffer[..2].copy_from_slice(&(name_bytes as u16).to_le_bytes());
    buffer[2..4].copy_from_slice(&(string_bytes as u16).to_le_bytes());
    buffer[8..16].copy_from_slice(&(output + HEADER as u64).to_le_bytes());
    for (i, &ch) in name.iter().enumerate() { buffer[HEADER + i * 2] = ch; }
    let _ = copy_to_user(process, output, &buffer[..total]);
    if returned != 0 { let _ = copy_to_user(process, returned, &length); }
    0
}

/// The RTC-backed SystemTimeOfDayInformation class only. These are clock
/// readings, not a source of randomness. No process or kernel tables are exposed.
fn nt_query_system_information(process: usize, a: &[u64; 12]) -> u64 {
    const STATUS_INVALID_INFO_CLASS: u64 = 0xc000_0003;
    const STATUS_INFO_LENGTH_MISMATCH: u64 = 0xc000_0004;
    const STATUS_ACCESS_VIOLATION: u64 = 0xc000_0005;
    const STATUS_INVALID_PARAMETER: u64 = 0xc000_000d;
    const STATUS_DEVICE_NOT_READY: u64 = 0xc000_00a3;
    const SIZE: usize = 48;
    if a[0] as u32 != 3 { return STATUS_INVALID_INFO_CLASS; }
    let (output, len, returned) = (a[1], a[2] as u32 as usize, a[3]);
    if returned != 0 && !user_write_range(process, returned, 4) { return STATUS_ACCESS_VIOLATION; }
    if len > SIZE {
        if returned != 0 { let _ = copy_to_user(process, returned, &0u32.to_le_bytes()); }
        return STATUS_INFO_LENGTH_MISMATCH;
    }
    if len != 0 {
        if !user_write_range(process, output, len) { return STATUS_ACCESS_VIOLATION; }
        if returned != 0 && io_ranges_overlap(output, len as u64, returned, 4) {
            return STATUS_INVALID_PARAMETER;
        }
        let Some(boot) = crate::rtc::boot_time().and_then(rtc_date_filetime) else {
            return STATUS_DEVICE_NOT_READY;
        };
        let Some(current) = crate::rtc::now().and_then(rtc_date_filetime) else {
            return STATUS_DEVICE_NOT_READY;
        };
        let mut raw = [0u8; SIZE];
        raw[..8].copy_from_slice(&boot.to_le_bytes());
        raw[8..16].copy_from_slice(&current.to_le_bytes());
        // The same no-DST UTC profile as GetSystemTime/GetLocalTime. No
        // discontinuity offsets are added: Flow has no suspend/resume or
        // kernel time-setting path. The RTC is read as supplied by firmware.
        let _ = copy_to_user(process, output, &raw[..len]);
    }
    if returned != 0 { let _ = copy_to_user(process, returned, &(len as u32).to_le_bytes()); }
    0
}

/// Convert the NTSTATUS values Flow emits and common native file/status
/// codes. Unknown table entries have the documented Windows fallback;
/// no HRESULT, errno or arbitrary low word is guessed to be an error.
fn rtl_nt_status_to_dos_error(process: usize, original: u32) -> u64 {
    // LastStatusValue belongs to this thread and is separate from the
    // Win32 LastErrorValue. Store the original before normalization.
    copy_to_user(process, pe::teb_address(caller()) + pe::TEB_LAST_STATUS, &original.to_le_bytes());
    if original == 0 || original & 0x2000_0000 != 0 { return original as u64; }
    let status = if original & 0xf000_0000 == 0xd000_0000 { original & !0x1000_0000 } else { original };
    if matches!(status >> 16, 0x8007 | 0xc007 | 0xc001) { return u64::from(status & 0xffff); }
    u64::from(match status {
        0x0000_0102 => 1460, // STATUS_TIMEOUT -> ERROR_TIMEOUT
        0x0000_0103 => ERROR_IO_PENDING,
        0x8000_0005 => 234, // STATUS_BUFFER_OVERFLOW -> ERROR_MORE_DATA
        0x8000_0006 => ERROR_NO_MORE_FILES,
        0xc000_0001 => ERROR_GEN_FAILURE,
        0xc000_0002 => 1, // STATUS_NOT_IMPLEMENTED -> ERROR_INVALID_FUNCTION
        0xc000_0003 | 0xc000_000d => ERROR_INVALID_PARAMETER,
        0xc000_0004 => 24, // STATUS_INFO_LENGTH_MISMATCH -> ERROR_BAD_LENGTH
        0xc000_0005 => ERROR_NOACCESS,
        0xc000_0008 | 0xc000_0024 => ERROR_INVALID_HANDLE,
        0xc000_000f | 0xc000_0034 => ERROR_FILE_NOT_FOUND,
        0xc000_0011 => ERROR_HANDLE_EOF,
        0xc000_0017 => ERROR_NOT_ENOUGH_MEMORY,
        0xc000_0022 | 0xc000_00ba | 0xc000_0121 => ERROR_ACCESS_DENIED,
        0xc000_0023 => ERROR_INSUFFICIENT_BUFFER,
        0xc000_0033 => ERROR_INVALID_NAME,
        0xc000_0035 => ERROR_ALREADY_EXISTS,
        0xc000_003a => ERROR_PATH_NOT_FOUND,
        0xc000_0043 => 32, // STATUS_SHARING_VIOLATION -> ERROR_SHARING_VIOLATION
        0xc000_0054 | 0xc000_0055 => ERROR_LOCK_VIOLATION,
        0xc000_007f => 112, // STATUS_DISK_FULL -> ERROR_DISK_FULL
        0xc000_009a => 1450, // STATUS_INSUFFICIENT_RESOURCES -> ERROR_NO_SYSTEM_RESOURCES
        0xc000_00a2 => ERROR_WRITE_PROTECT,
        0xc000_00a3 => 21, // STATUS_DEVICE_NOT_READY -> ERROR_NOT_READY
        0xc000_00b0 => 233, // STATUS_PIPE_DISCONNECTED -> ERROR_PIPE_NOT_CONNECTED
        0xc000_00b1 => 232, // STATUS_PIPE_CLOSING -> ERROR_NO_DATA
        0xc000_00bb => ERROR_NOT_SUPPORTED,
        0xc000_0101 => 145, // STATUS_DIRECTORY_NOT_EMPTY -> ERROR_DIR_NOT_EMPTY
        0xc000_0103 => 267, // STATUS_NOT_A_DIRECTORY -> ERROR_DIRECTORY
        0xc000_0120 => ERROR_OPERATION_ABORTED,
        0xc000_014b => 109, // STATUS_PIPE_BROKEN -> ERROR_BROKEN_PIPE
        0xc000_0185 => 1117, // STATUS_IO_DEVICE_ERROR -> ERROR_IO_DEVICE
        _ => 317, // ERROR_MR_MID_NOT_FOUND
    })
}

/// BCryptPrimitives!ProcessPrng(PBYTE, SIZE_T) -> BOOL.
/// Microsoft documents success for a valid request. Flow has no
/// Windows per-processor generator: it supports requests up to 4096
/// bytes using only the existing CPUID-gated RDRAND source. If that
/// source fails, explicitly fail closed rather than return predictable
/// bytes or false success. Validate the whole destination before
/// requesting entropy, and commit a completed scratch buffer only.
#[inline(never)]
fn process_prng(process: usize, state: &mut State, at: u64, count: u64) -> u64 {
    const MAX_REQUEST: u64 = 4096;
    if count == 0 {
        return 1; // No bytes requested, no pointer access.
    }
    if count > MAX_REQUEST {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    if !writable_ok(process, at, count) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    // Fail closed if this CPU cannot supply hardware randomness.
    // No account-salt fallback, time, disk, or process identity input.
    if core::arch::x86_64::__cpuid(1).ecx & (1 << 30) == 0 {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    let mut scratch = [0u8; MAX_REQUEST as usize];
    let out = &mut scratch[..count as usize];
    if !account::rdrand_bytes(out) {
        // rdrand_bytes wipes its output on failure as well.
        account::wipe(out);
        return fail(state, ERROR_GEN_FAILURE, 0);
    }
    let ok = copy_to_user(process, at, out);
    account::wipe(out);
    if !ok {
        return fail(state, ERROR_NOACCESS, 0);
    }
    1 // Keep the caller's LastError unchanged on success.
}

// ---- bounded native window theme geometry ------------------------------
//
// No .msstyles loader or Windows theme assets. The built-in WINDOW
// caption has Flow's rectangular input area, including its real
// eight-pixel window sizing edges (desktop.rs). Unsupported classes,
// parts, styles and regions fail explicitly, never as an empty success.

const THEME_E_HANDLE: u64 = 0x8007_0006;
const THEME_E_INVALIDARG: u64 = 0x8007_0057;
const THEME_E_POINTER: u64 = 0x8000_4003;
const THEME_E_NOTIMPL: u64 = 0x8000_4001;

fn open_theme_data(process: usize, state: &mut State, hwnd: u64,
                   classes: u64, dpi: u32) -> u64 {
    // Flow's one native coordinate/DPI profile is 96 DPI; it does not
    // synthesize assets for unsupported monitor DPIs. NULL HWND obtains
    // unattached class data, as needed for a custom frame.
    if dpi != 96 {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    if hwnd != 0 && (!state.gui.exists
        || (hwnd != HWND && find_control(&state.gui, hwnd).is_none())) {
        return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
    }
    let mut list = [0u16; 128];
    let Some(n) = user_wide_string(process, classes, &mut list) else {
        return fail(state, ERROR_NOACCESS, 0);
    };
    // Match the first available class in the preference list. The
    // sole available class is WINDOW, ASCII case-insensitive.
    if !list[..n].split(|&c| c == b';' as u16).any(|name| {
        name.len() == 6 && name.iter().zip(b"WINDOW").all(|(&c, &b)| {
            c < 128 && (c as u8).eq_ignore_ascii_case(&b)
        })
    }) {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    let Some(slot) = state.themes.iter().position(|t| t.token == 0) else {
        return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
    };
    if state.theme_generation >= (1u64 << 40) {
        return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0); // never reuse stale token
    }
    // Opaque process-local resource, never a ring-0 pointer.
    let token = 0x5448_0000_0000_0000 | ((active_slot() as u64) << 44)
        | (state.theme_generation << 4) | ((slot + 1) as u64);
    state.theme_generation += 1;
    state.themes[slot] = ThemeSlot { token, dpi };
    token
}

fn theme_slot(state: &State, token: u64) -> Option<usize> {
    (token != 0).then(|| state.themes.iter().position(|t| t.token == token)).flatten()
}

fn close_theme_data(state: &mut State, token: u64) -> u64 {
    let Some(slot) = theme_slot(state, token) else { return THEME_E_HANDLE; };
    state.themes[slot] = NO_THEME;
    0 // S_OK
}

fn hit_test_theme_background(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let Some(slot) = theme_slot(state, a[0]) else { return THEME_E_HANDLE; };
    if state.themes[slot].dpi != 96 { return THEME_E_NOTIMPL; }

    // WINDOW::WP_CAPTION (part 1), in active/inactive/disabled states.
    // Flow draws those in the same frame geometry; no unrelated parts
    // are claimed. The HDC can be null, otherwise it must be live.
    if a[2] as u32 != 1 || !(1..=3).contains(&(a[3] as u32)) {
        return THEME_E_NOTIMPL;
    }
    if a[1] != 0 && dc_info(&state.gui, a[1]).is_none() {
        return THEME_E_HANDLE;
    }
    // No supplied HRGN clipping or sizing-template parsing in this
    // subset. System sizing margins are Flow's own resize interaction
    // width, shared with the native desktop's mouse hit testing.
    const FIXED: u32 = 0x2;
    const CAPTION: u32 = 0x4;
    const LEFT: u32 = 0x10;
    const TOP: u32 = 0x20;
    const RIGHT: u32 = 0x40;
    const BOTTOM: u32 = 0x80;
    const RESIZE: u32 = LEFT | TOP | RIGHT | BOTTOM;
    const SYSTEM_MARGINS: u32 = 0x200;
    let options = a[4] as u32;
    if a[6] != 0 || options & !(FIXED | CAPTION | RESIZE | SYSTEM_MARGINS) != 0 {
        return THEME_E_NOTIMPL;
    }
    if options & (FIXED | CAPTION) == FIXED | CAPTION
        || options & SYSTEM_MARGINS != 0 && options & RESIZE == 0 {
        return THEME_E_INVALIDARG;
    }
    let mut raw = [0u8; 16];
    if !copy_from_user(process, a[5], &mut raw)
        || !user_write_range(process, a[8], 2) {
        return THEME_E_POINTER;
    }
    let [l, t, r, b] = core::array::from_fn(|i| dword(&raw, i*4) as i32 as i64);
    // POINT is an 8-byte Win64 by-value aggregate, not a pointer.
    let x = (a[7] as u32 as i32) as i64;
    let y = ((a[7] >> 32) as u32 as i32) as i64;
    if r <= l || b <= t {
        return THEME_E_INVALIDARG;
    }
    // Work in i64 so a RECT spanning i32::MIN..i32::MAX never wraps.
    let hit: u16 = if x < l || x >= r || y < t || y >= b {
        0 // HTNOWHERE; right and bottom edges are exclusive
    } else {
        let w = crate::desktop::WIN32_RESIZE_EDGE.min((r-l)/2);
        let h = crate::desktop::WIN32_RESIZE_EDGE.min((b-t)/2);
        let left = x < l+w;
        let top = y < t+h;
        let right = x >= r-w;
        let bottom = y >= b-h;
        let segment = (if left { LEFT } else if right { RIGHT } else { 0 })
            | (if top { TOP } else if bottom { BOTTOM } else { 0 });
        let code = |edges: u32| -> u16 {
            match edges {
                LEFT => 10, RIGHT => 11, TOP => 12,
                0x30 => 13, 0x60 => 14, BOTTOM => 15,
                0x90 => 16, 0xc0 => 17, _ => 1, // HTCLIENT
            }
        };
        let sizing = segment & options & RESIZE;
        if sizing != 0 { code(sizing) }
        else if options & CAPTION != 0 && top { 2 } // HTCAPTION
        else if segment == 0 { 1 } // HTCLIENT
        else if options & (FIXED | RESIZE) != 0 { 18 } // HTBORDER
        else { code(segment) }
    };
    if !copy_to_user(process, a[8], &hit.to_le_bytes()) {
        return THEME_E_POINTER;
    }
    0 // S_OK; the WORD is written only after all arguments are checked
}

fn get_proc_address(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    if !known_module(state, a[0]) {
        return fail(state, ERROR_MOD_NOT_FOUND, 0);
    }
    if a[1] < 0x1_0000 {
        // An ordinal: this subset resolves names only, everywhere.
        return fail(state, ERROR_PROC_NOT_FOUND, 0);
    }
    let mut name = [0u8; 64];
    let Some(n) = user_path(process, a[1], &mut name) else {
        return fail(state, ERROR_NOACCESS, 0);
    };
    let name = &name[..n];
    let system: Option<&[u8]> = match a[0] {
        pe::KERNEL32_BASE => Some(b"kernel32.dll"),
        pe::USER32_BASE => Some(b"user32.dll"),
        pe::GDI32_BASE => Some(b"gdi32.dll"),
        pe::D3D11_BASE => Some(b"d3d11.dll"),
        pe::COMDLG32_BASE => Some(b"comdlg32.dll"),
        pe::COMCTL32_BASE => Some(b"comctl32.dll"),
        pe::SHELL32_BASE => Some(b"shell32.dll"),
        pe::OLE32_BASE => Some(b"ole32.dll"),
        pe::ADVAPI32_BASE => Some(b"advapi32.dll"),
        pe::DXGI_BASE => Some(b"dxgi.dll"),
        pe::D2D1_BASE => Some(b"d2d1.dll"),
        pe::DWRITE_BASE => Some(b"dwrite.dll"),
        pe::DWMAPI_BASE => Some(b"dwmapi.dll"),
        pe::WINDOWSCODECS_BASE => Some(b"windowscodecs.dll"),
        pe::SHLWAPI_BASE => Some(b"shlwapi.dll"),
        pe::NTDLL_BASE => Some(b"ntdll.dll"),
        pe::BCRYPTPRIMITIVES_BASE => Some(b"bcryptprimitives.dll"),
        pe::UXTHEME_BASE => Some(b"uxtheme.dll"),
        _ => None,
    };
    let found = match system {
        Some(dll) => pe::compat_address(dll, name),
        None => state.exports[..state.export_count]
            .iter()
            .find(|e| e.module == a[0] && &e.name[..e.name_len] == name)
            .map(|e| e.address),
    };
    match found {
        Some(address) => {
            state.last_error = 0;
            address
        }
        None => fail(state, ERROR_PROC_NOT_FOUND, 0),
    }
}

fn get_module_file_name_a(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let module = if a[0] == 0 { pe::BASE } else { a[0] };
    let mut full = [0u8; 100];
    let Some(n) = module_full_name(state, module, &mut full) else {
        return fail(state, ERROR_MOD_NOT_FOUND, 0);
    };
    let size = a[2] as u32 as usize;
    if size == 0 {
        return fail(state, ERROR_INSUFFICIENT_BUFFER, 0);
    }
    if !range_ok(process, a[1], size as u64, true) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    if n < size {
        let mut out = [0u8; 101];
        out[..n].copy_from_slice(&full[..n]);
        if !copy_to_user(process, a[1], &out[..n + 1]) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        state.last_error = 0;
        n as u64
    } else {
        // Truncated, but always terminated in this subset, and the
        // return is the buffer size with 122, as Windows signals it.
        let mut out = [0u8; 100];
        out[..size - 1].copy_from_slice(&full[..size - 1]);
        if !copy_to_user(process, a[1], &out[..size]) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        fail(state, ERROR_INSUFFICIENT_BUFFER, size as u64)
    }
}

// The loader's path representation is UTF-8. Encode the module name once
// without changing which module or path the ANSI query already reports.
fn wide_module_name(state: &State, module: u64) -> Result<([u8; 202], usize), u32> {
    let mut name = [0u8; 100];
    let bytes = module_full_name(state, module, &mut name).ok_or(ERROR_MOD_NOT_FOUND)?;
    let text = core::str::from_utf8(&name[..bytes]).map_err(|_| ERROR_NO_UNICODE_TRANSLATION)?;
    let mut wide = [0u8; 202];
    let mut units = 0;
    for unit in text.encode_utf16() {
        wide[units * 2..units * 2 + 2].copy_from_slice(&unit.to_le_bytes());
        units += 1;
    }
    Ok((wide, units))
}

fn get_module_file_name_w(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let module = if a[0] == 0 { pe::BASE } else { a[0] };
    let (mut name, units) = match wide_module_name(state, module) {
        Ok(value) => value,
        Err(error) => return fail(state, error, 0),
    };
    let capacity = a[2] as u32 as usize;
    if capacity == 0 { return fail(state, ERROR_INSUFFICIENT_BUFFER, 0); }
    let truncated = units >= capacity;
    let copied = units.min(capacity - 1);
    name[copied * 2..copied * 2 + 2].fill(0);
    if !copy_to_user(process, a[1], &name[..copied * 2 + 2]) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    if truncated { fail(state, ERROR_INSUFFICIENT_BUFFER, capacity as u64) }
    else { state.last_error = 0; copied as u64 }
}

fn query_full_process_image_name_w(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    if a[0] != CURRENT_PROCESS_HANDLE { return fail(state, ERROR_INVALID_HANDLE, 0); }
    match a[1] as u32 {
        0 => {}, // Win32 C: path
        1 => return fail(state, ERROR_NOT_SUPPORTED, 0), // no NT native device namespace
        _ => return fail(state, ERROR_INVALID_PARAMETER, 0),
    }
    let mut size = [0u8; 4];
    if !user_write_range(process, a[3], size.len()) || !copy_from_user(process, a[3], &mut size) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let capacity = u32::from_le_bytes(size) as usize;
    let (name, units) = match wide_module_name(state, pe::BASE) {
        Ok(value) => value,
        Err(error) => return fail(state, error, 0),
    };
    if capacity <= units { return fail(state, ERROR_INSUFFICIENT_BUFFER, 0); }
    let bytes = units * 2 + 2;
    let Some(end) = a[2].checked_add(bytes as u64) else { return fail(state, ERROR_NOACCESS, 0); };
    if a[2] < a[3] + 4 && a[3] < end { return fail(state, ERROR_INVALID_PARAMETER, 0); }
    if !copy_to_user(process, a[2], &name[..bytes]) { return fail(state, ERROR_NOACCESS, 0); }
    copy_to_user(process, a[3], &(units as u32).to_le_bytes());
    state.last_error = 0;
    1
}

/// Days from 1601-01-01 to a civil date (the FILETIME epoch), by
/// the standard days-from-civil arithmetic.  RTC dates here are
/// 2000..2099, well inside its range.
fn filetime_days(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    // Days since 1970-01-01, then back to 1601-01-01 (134774 days).
    era * 146_097 + doe - 719_468 + 134_774
}

const MAX_SYSTEMTIME_YEAR: i32 = 30_827;
const FILETIME_TICKS_PER_MILLISECOND: u64 = 10_000;
const FILETIME_TICKS_PER_SECOND: u64 = 1_000 * FILETIME_TICKS_PER_MILLISECOND;

fn encode_systemtime(raw: [u8; 16]) -> Option<u64> {
    let word = |i: usize| u16::from_le_bytes([raw[i], raw[i + 1]]) as i32;
    let (year, month, day) = (word(0), word(2), word(6)); // weekday input ignored
    let (hour, minute, second, millis) = (word(8), word(10), word(12), word(14));
    if !(1601..=MAX_SYSTEMTIME_YEAR).contains(&year)
        || !(1..=gui_cal_days(year, month)).contains(&day)
        || hour > 23 || minute > 59 || second > 59 || millis > 999
    {
        return None;
    }
    let days = filetime_days(year as i64, month as i64, day as i64) as u64;
    let seconds = days * 86_400 + (hour * 3600 + minute * 60 + second) as u64;
    Some(seconds * FILETIME_TICKS_PER_SECOND + millis as u64 * FILETIME_TICKS_PER_MILLISECOND)
}

fn decode_filetime(ticks: u64) -> Option<[u8; 16]> {
    if ticks >= (1u64 << 63) {
        return None;
    }
    let seconds = ticks / FILETIME_TICKS_PER_SECOND;
    let days = (seconds / 86_400) as i64;
    let (year, month, day) = cal_from_days(days);
    if year > MAX_SYSTEMTIME_YEAR {
        return None;
    }
    let weekday = (days + 1) % 7; // 1601-01-01 was Monday
    let second_of_day = seconds % 86_400;
    let mut raw = [0; 16];
    let words = [year as u16, month as u16, weekday as u16, day as u16,
        (second_of_day / 3600) as u16, (second_of_day / 60 % 60) as u16,
        (second_of_day % 60) as u16, (ticks / FILETIME_TICKS_PER_MILLISECOND % 1_000) as u16];
    for (field, word) in raw.chunks_exact_mut(2).zip(words) {
        field.copy_from_slice(&word.to_le_bytes());
    }
    Some(raw)
}

fn filetime_convert(process: usize, state: &mut State, operation: u64, input: u64, output: u64) -> u64 {
    // Read the whole input before writing the result, even if buffers overlap.
    if input == 0 || output == 0 {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let written = if operation == 466 {
        let mut raw = [0; 16];
        if !copy_from_user(process, input, &mut raw) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        let Some(ticks) = encode_systemtime(raw) else {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        };
        copy_to_user(process, output, &ticks.to_le_bytes())
    } else {
        let mut raw = [0; 8];
        if !copy_from_user(process, input, &mut raw) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        let Some(time) = decode_filetime(u64::from_le_bytes(raw)) else {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        };
        copy_to_user(process, output, &time)
    };
    if !written { return fail(state, ERROR_NOACCESS, 0); }
    1
}

fn rtc_date_filetime(t: crate::rtc::DateTime) -> Option<u64> {
    let mut raw = [0u8; 16];
    for (index, value) in [t.year, t.month as u16, 0, t.day as u16, t.hour as u16,
        t.minute as u16, t.second as u16, 0].into_iter().enumerate()
    {
        raw[index * 2..index * 2 + 2].copy_from_slice(&value.to_le_bytes());
    }
    encode_systemtime(raw)
}

/// Both SYSTEM_INFO calls describe the native x64 process. Flow has
/// no WOW64 layer and the scheduler brings up only the boot CPU.
fn get_system_info(process: usize, state: &mut State, at: u64) -> u64 {
    let mut out = [0u8; 48];
    if !user_write_range(process, at, out.len()) { return fail(state, ERROR_NOACCESS, 0); }
    let (minimum, end) = regions(process).iter().fold((u64::MAX, 0), |(lo, hi), &(base, end, _)| {
        (lo.min(base), hi.max(end))
    });
    if minimum >= end { return fail(state, ERROR_INVALID_ADDRESS, 0); }
    let signature = core::arch::x86_64::__cpuid(1).eax;
    let base_family = (signature >> 8) & 0x0f;
    let family = base_family + if base_family == 0x0f { (signature >> 20) & 0xff } else { 0 };
    let model = ((signature >> 4) & 0x0f)
        | if matches!(base_family, 0x06 | 0x0f) { (signature >> 12) & 0xf0 } else { 0 };
    let revision = (model << 8) | (signature & 0x0f);
    out[..2].copy_from_slice(&9u16.to_le_bytes()); // PROCESSOR_ARCHITECTURE_AMD64
    out[4..8].copy_from_slice(&(PAGE as u32).to_le_bytes());
    out[8..16].copy_from_slice(&minimum.to_le_bytes());
    out[16..24].copy_from_slice(&(end - 1).to_le_bytes());
    out[24..32].copy_from_slice(&1u64.to_le_bytes()); // CPU 0 is the only active CPU
    out[32..36].copy_from_slice(&1u32.to_le_bytes());
    out[36..40].copy_from_slice(&8664u32.to_le_bytes()); // PROCESSOR_AMD_X8664
    // VirtualAlloc places blocks at page boundaries in its private arena.
    out[40..44].copy_from_slice(&(PAGE as u32).to_le_bytes());
    out[44..46].copy_from_slice(&(family as u16).to_le_bytes());
    out[46..48].copy_from_slice(&(revision as u16).to_le_bytes());
    if !copy_to_user(process, at, &out) { return fail(state, ERROR_NOACCESS, 0); }
    state.last_error = 0;
    0 // Both APIs return void.
}

fn system_time_as_filetime() -> u64 {
    // The existing Win32 void clock has a fallback; the native status-returning
    // query can report this case without inventing a boot or wall timestamp.
    crate::rtc::now().and_then(rtc_date_filetime).unwrap_or_else(|| {
        let seconds = filetime_days(2026, 1, 1) as u64 * 86_400 + TICKS.load(Ordering::SeqCst) / 100;
        seconds * FILETIME_TICKS_PER_SECOND
    })
}



// ---- listing and managing files, the way ordinary programs do ---------------
//
// FindFirstFileA/FindNextFileA/FindClose, GetFileAttributesA, the
// current folder, CreateDirectoryA, DeleteFileA, MoveFileA and
// CopyFileA: what a small real Windows utility needs before it can
// see a disk at all.  Every write still goes through the guarded
// FLOWDATA writer, so EXE/EFI/DLL code, the account verifier and
// the Mozilla roots are refused here exactly as everywhere else,
// new names are 8.3 or long/Arabic LFN, a copy streams up to 32 MiB, and nothing replaces
// a taken name unless CopyFileA was told it may.  A search is a
// snapshot of one folder (at most 128 entries) taken when it
// opened; `.` and `..` are not invented, and the only date handed
// out is the FAT write time the disk really holds.

fn writable_ok(process: usize, at: u64, len: u64) -> bool {
    at != 0
        && at.checked_add(len).is_some_and(|end| {
            regions(process)
                .iter()
                .any(|(lo, hi, writable)| *writable && at >= *lo && end <= *hi)
        })
}

/// One path argument, proved and joined to the current folder.
fn path_argument(
    process: usize,
    state: &State,
    at: u64,
    allow_root: bool,
    out: &mut [u8; PATH_MAX],
) -> Result<usize, u32> {
    path_argument_wide(process, state, at, allow_root, false, out)
}

/// One path argument, A (UTF-8) or W (UTF-16): long and Arabic
/// names whole, joined to the current folder.
fn path_argument_wide(
    process: usize,
    state: &State,
    at: u64,
    allow_root: bool,
    wide: bool,
    out: &mut [u8; PATH_MAX],
) -> Result<usize, u32> {
    let mut raw = [0u8; PATH_MAX];
    let n = if wide {
        wide_path_utf8(process, at, &mut raw)?
    } else {
        user_path(process, at, &mut raw).ok_or(ERROR_NOACCESS)?
    };
    normalize_inner(&raw[..n], &state.cwd[..state.cwd_len], out, allow_root)
}

/// `*` and `?`, case-insensitive, the whole name.  Iterative with
/// one remembered star, so a hostile pattern cannot recurse.
fn wildcard(pattern: &[u8], name: &[u8]) -> bool {
    // Windows also reads *.* as every name, extension or not.
    if pattern == b"*.*" {
        return true;
    }
    let (mut p, mut n) = (0, 0);
    let (mut star, mut retry) = (usize::MAX, 0);
    while n < name.len() {
        if p < pattern.len() && pattern[p] == b'*' {
            star = p;
            retry = n;
            p += 1;
        } else if p < pattern.len()
            && (pattern[p] == b'?' || pattern[p].eq_ignore_ascii_case(&name[n]))
        {
            p += 1;
            n += 1;
        } else if star != usize::MAX {
            p = star + 1;
            retry += 1;
            n = retry;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == b'*' {
        p += 1;
    }
    p == pattern.len()
}

fn fat_filetime(date: u16, time: u16) -> u64 {
    let (year, month, day) = (
        1980 + (date >> 9) as i64,
        ((date >> 5) & 15) as i64,
        (date & 31) as i64,
    );
    let (hour, minute, second) = (
        (time >> 11) as i64,
        ((time >> 5) & 63) as i64,
        (time & 31) as i64 * 2,
    );
    if !(1..=12).contains(&month)
        || !(1..=i64::from(gui_cal_days(year as i32, month as i32))).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return 0; // the disk said nothing valid; invent nothing
    }
    let seconds =
        filetime_days(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second;
    (seconds.max(0) as u64) * 10_000_000
}

fn find_handle(slot: usize, generation: u32) -> u64 {
    0x8000 + ((generation as u64 & 0xffff) << 8) + (slot as u64 + 1) * 4
}

fn file_call(process: usize, state: &mut State, operation: u64, a: &[u64; 12]) -> u64 {
    match operation {
        79 => find_first(process, state, a, false),
        80 => find_next(process, state, a, false),
        454 => find_first(process, state, a, true),
        455 => find_next(process, state, a, true),
        81 => {
            // FindClose
            match state
                .finds
                .iter()
                .enumerate()
                .position(|(i, f)| f.used && find_handle(i, f.generation) == a[0])
            {
                Some(slot) => {
                    state.finds[slot].used = false;
                    state.last_error = 0;
                    1
                }
                None => fail(state, ERROR_INVALID_HANDLE, 0),
            }
        }
        82 | 456 => get_file_attributes(process, state, a[0], operation == 456),
        890 | 891 => set_file_attributes(process, state, a[0], a[1] as u32, operation == 890),
        83 | 457 => {
            // GetCurrentDirectoryA/W(length, buffer): C:\ plus the
            // folder, or the size it needs when the buffer is short.
            let mut out = [0u8; PATH_MAX + 4];
            out[..3].copy_from_slice(b"C:\\");
            let mut n = 3;
            for &b in &state.cwd[..state.cwd_len] {
                out[n] = if b == b'/' { b'\\' } else { b };
                n += 1;
            }
            if operation == 457 {
                // UTF-16 units, surrogate pairs included.
                let mut units = [0u16; PATH_MAX + 4];
                let mut count = 0usize;
                let mut i = 0usize;
                while i < n {
                    let (scalar, used) = decode_utf8_scalar(&out[i..n]);
                    i += used;
                    if scalar >= 0x1_0000 {
                        let v = scalar - 0x1_0000;
                        units[count] = 0xd800 + (v >> 10) as u16;
                        units[count + 1] = 0xdc00 + (v & 0x3ff) as u16;
                        count += 2;
                    } else {
                        units[count] = scalar as u16;
                        count += 1;
                    }
                }
                if (a[0] as u32 as usize) < count + 1 || a[1] == 0 {
                    return fail(state, ERROR_INSUFFICIENT_BUFFER, (count + 1) as u64);
                }
                let mut bytes = [0u8; (PATH_MAX + 4) * 2];
                for (i, unit) in units[..count].iter().enumerate() {
                    bytes[i * 2..i * 2 + 2].copy_from_slice(&unit.to_le_bytes());
                }
                if !copy_to_user(process, a[1], &bytes[..count * 2 + 2]) {
                    return fail(state, ERROR_NOACCESS, 0);
                }
                state.last_error = 0;
                return count as u64;
            }
            if (a[0] as u32 as usize) < n + 1 || a[1] == 0 {
                return fail(state, ERROR_INSUFFICIENT_BUFFER, (n + 1) as u64);
            }
            if !copy_to_user(process, a[1], &out[..n + 1]) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            state.last_error = 0;
            n as u64
        }
        84 | 458 => {
            // SetCurrentDirectoryA/W: a folder that is really there.
            let mut path = [0u8; PATH_MAX];
            let n = match path_argument_wide(process, state, a[0], true, operation >= 457, &mut path) {
                Ok(v) => v,
                Err(e) => return fail(state, e, 0),
            };
            if n > 0 && !matches!(storage::path_info(&path[..n]), Some((true, _))) {
                return fail(state, ERROR_PATH_NOT_FOUND, 0);
            }
            state.cwd = path;
            state.cwd_len = n;
            serial::write(b"win32 files: current folder /");
            serial::write(&path[..n]);
            serial::write(b"\n");
            state.last_error = 0;
            1
        }
        85 | 459 => {
            // CreateDirectoryA/W(path, security): no security here.
            if a[1] != 0 {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            let mut path = [0u8; PATH_MAX];
            let n = match path_argument_wide(process, state, a[0], false, operation >= 457, &mut path) {
                Ok(v) => v,
                Err(e) => return fail(state, e, 0),
            };
            match storage::create_dir(&path[..n]) {
                Ok(()) => {
                    state.last_error = 0;
                    1
                }
                Err(why) => fail(state, storage_error(why), 0),
            }
        }
        86 | 460 => {
            // DeleteFileA/W: the guarded writer refuses code, the
            // account, the roots and folders, by its own rules.
            let mut path = [0u8; PATH_MAX];
            let n = match path_argument_wide(process, state, a[0], false, operation >= 457, &mut path) {
                Ok(v) => v,
                Err(e) => return fail(state, e, 0),
            };
            if storage::path_info(&path[..n]).is_none() {
                return fail(state, ERROR_FILE_NOT_FOUND, 0);
            }
            if file_range_conflict(process, 0, &path[..n], 0, u64::MAX, true) {
                return fail(state, ERROR_LOCK_VIOLATION, 0);
            }
            match storage::delete_file(&path[..n]) {
                Ok(()) => {
                    state.last_error = 0;
                    1
                }
                Err(why) => fail(state, storage_error(why), 0),
            }
        }
        87 | 461 => {
            // MoveFileA/W: metadata only, never over a taken name.
            let (mut from, mut to) = ([0u8; PATH_MAX], [0u8; PATH_MAX]);
            let n = match path_argument_wide(process, state, a[0], false, operation >= 457, &mut from) {
                Ok(v) => v,
                Err(e) => return fail(state, e, 0),
            };
            let m = match path_argument_wide(process, state, a[1], false, operation >= 457, &mut to) {
                Ok(v) => v,
                Err(e) => return fail(state, e, 0),
            };
            if storage::path_info(&from[..n]).is_none() {
                return fail(state, ERROR_FILE_NOT_FOUND, 0);
            }
            if file_range_conflict(process, 0, &from[..n], 0, u64::MAX, true) {
                return fail(state, ERROR_LOCK_VIOLATION, 0);
            }
            match storage::rename(&from[..n], &to[..m]) {
                Ok(()) => {
                    state.last_error = 0;
                    1
                }
                Err(why) => fail(state, storage_error(why), 0),
            }
        }
        _ => {
            // CopyFileA/W(from, to, fail_if_exists), streamed in
            // chunks through the guarded writer, 32 MiB at most.
            let (mut from, mut to) = ([0u8; PATH_MAX], [0u8; PATH_MAX]);
            let n = match path_argument_wide(process, state, a[0], false, operation >= 457, &mut from) {
                Ok(v) => v,
                Err(e) => return fail(state, e, 0),
            };
            let m = match path_argument_wide(process, state, a[1], false, operation >= 457, &mut to) {
                Ok(v) => v,
                Err(e) => return fail(state, e, 0),
            };
            match storage::path_info(&from[..n]) {
                None => return fail(state, ERROR_FILE_NOT_FOUND, 0),
                Some((true, _)) => return fail(state, ERROR_ACCESS_DENIED, 0),
                Some((false, _)) => {}
            }
            if a[2] as u32 != 0 && storage::path_info(&to[..m]).is_some() {
                return fail(state, ERROR_FILE_EXISTS, 0);
            }
            if from[..n].eq_ignore_ascii_case(&to[..m]) {
                return fail(state, ERROR_ACCESS_DENIED, 0);
            }
            if file_range_conflict(process, 0, &from[..n], 0, u64::MAX, false)
                || file_range_conflict(process, 0, &to[..m], 0, u64::MAX, true)
            {
                return fail(state, ERROR_LOCK_VIOLATION, 0);
            }
            match storage::copy_file(&from[..n], &to[..m]) {
                Ok(_) => {
                    state.last_error = 0;
                    1
                }
                Err(why) => fail(state, storage_error(why), 0),
            }
        }
    }
}

fn tls_slot(state: &State, index: u64) -> Option<usize> {
    let index = index as u32 as usize;
    (index < 64 && state.tls_bitmap & (1u64 << index) != 0).then_some(index)
}

pub fn call(process: usize, operation: u64, args_at: u64) -> u64 {
    if let Some(slot) = pe_slot(process) { set_active(slot) };
    // The last error is the calling thread's own: swap it in, run
    // the call, swap it back.  Everything else in the state is the
    // process's and serialised by the interrupt gate.  The TEB is
    // the same value seen from ring 3: a program that wrote
    // gs:[0x68] directly is believed on the way in, and the result
    // is written back on the way out, so the API and the TEB can
    // never disagree about a thread's last error.
    let me = caller();
    let teb_error = pe::teb_address(me) + 0x68;
    let mut bytes = [0u8; 4];
    if copy_from_user(process, teb_error, &mut bytes) {
        state().last_errors[me] = u32::from_le_bytes(bytes);
    }
    state().last_error = state().last_errors[me];
    let result = call_inner(process, operation, args_at);
    state().last_errors[me] = state().last_error;
    copy_to_user(process, teb_error, &state().last_error.to_le_bytes());
    result
}

// ---- COM apartment + registry (ole32 / advapi32) ---------------------------
//
// The next Windows surface in front of a real program: a program may
// initialise COM on its thread and use the registry.  The class
// factories CoCreateInstance can really make are Direct2D's and
// DirectWrite's (win_graphics.rs); every other class is refused
// by name (REGDB_E_CLASSNOTREG).  The registry is one bounded
// hive for the whole system (32 keys, 64 values, names and data
// bounded), seeded with Flow's own key, persisted whole to
// FLOWREG.DAT on FLOWDATA through the guarded writer on every
// change, and loaded back on first use after a reboot.  Handles
// are checked against the hive on every call; a stale or invented
// handle is ERROR_INVALID_HANDLE.

const REG_KEYS: usize = 32;
const REG_VALUES: usize = 64;
const REG_HANDLE_BASE: u64 = 0xf200;

#[derive(Clone, Copy)]
struct RegKey { used: bool, path: [u8; 96], len: usize }
#[derive(Clone, Copy)]
struct RegValue {
    used: bool, key: usize, name: [u8; 32], name_len: usize,
    kind: u32, data: [u8; 128], data_len: usize,
}
const NO_REG_KEY: RegKey = RegKey { used: false, path: [0; 96], len: 0 };
const NO_REG_VALUE: RegValue = RegValue {
    used: false, key: 0, name: [0; 32], name_len: 0, kind: 0,
    data: [0; 128], data_len: 0,
};
static mut REG_KEYS_HIVE: [RegKey; REG_KEYS] = [NO_REG_KEY; REG_KEYS];
static mut REG_VALUES_HIVE: [RegValue; REG_VALUES] = [NO_REG_VALUE; REG_VALUES];
static mut REG_LOADED: bool = false;

fn reg_hive() -> (&'static mut [RegKey; REG_KEYS], &'static mut [RegValue; REG_VALUES]) {
    unsafe {
        (&mut *ptr::addr_of_mut!(REG_KEYS_HIVE),
         &mut *ptr::addr_of_mut!(REG_VALUES_HIVE))
    }
}

fn reg_normalize(root: u64, sub: &[u8], out: &mut [u8; 96]) -> Option<usize> {
    let root_name: &[u8] = match root as u32 {
        0x8000_0000 => b"HKCR",
        0x8000_0001 => b"HKCU",
        0x8000_0002 => b"HKLM",
        0x8000_0003 => b"HKU",
        _ => {
            // An open key handle: its path is the root.
            let idx = root.checked_sub(REG_HANDLE_BASE)? as usize;
            let (keys, _) = reg_hive();
            if idx >= REG_KEYS || !keys[idx].used { return None; }
            let n = keys[idx].len;
            out[..n].copy_from_slice(&keys[idx].path[..n]);
            if sub.is_empty() { return Some(n); }
            if n + 1 + sub.len() > 95 { return None; }
            out[n] = b'\\';
            for (i, &b) in sub.iter().enumerate() {
                out[n + 1 + i] = b.to_ascii_uppercase();
            }
            return Some(n + 1 + sub.len());
        }
    };
    if root_name.len() + 1 + sub.len() > 95 { return None; }
    out[..root_name.len()].copy_from_slice(root_name);
    if sub.is_empty() { return Some(root_name.len()); }
    out[root_name.len()] = b'\\';
    for (i, &b) in sub.iter().enumerate() {
        out[root_name.len() + 1 + i] = b.to_ascii_uppercase();
    }
    Some(root_name.len() + 1 + sub.len())
}

fn reg_find_key(path: &[u8]) -> Option<usize> {
    let (keys, _) = reg_hive();
    (0..REG_KEYS).find(|&i| keys[i].used && &keys[i].path[..keys[i].len] == path)
}

fn reg_ensure_key(path: &[u8]) -> Option<usize> {
    if let Some(i) = reg_find_key(path) { return Some(i); }
    // Parents first, as RegCreateKeyEx creates the whole chain.
    if let Some(at) = path.iter().rposition(|&b| b == b'\\') {
        reg_ensure_key(&path[..at])?;
    }
    let (keys, _) = reg_hive();
    let i = (0..REG_KEYS).find(|&i| !keys[i].used)?;
    keys[i].used = true;
    keys[i].path = [0; 96];
    keys[i].path[..path.len()].copy_from_slice(path);
    keys[i].len = path.len();
    Some(i)
}

fn reg_set_value(key: usize, name: &[u8], kind: u32, data: &[u8]) -> bool {
    if name.len() > 31 || data.len() > 128 { return false; }
    let (_, values) = reg_hive();
    let at = (0..REG_VALUES).find(|&i| {
        values[i].used && values[i].key == key
            && values[i].name[..values[i].name_len].eq_ignore_ascii_case(name)
    }).or_else(|| (0..REG_VALUES).find(|&i| !values[i].used));
    let Some(i) = at else { return false };
    values[i].used = true;
    values[i].key = key;
    values[i].name = [0; 32];
    values[i].name[..name.len()].copy_from_slice(name);
    values[i].name_len = name.len();
    values[i].kind = kind;
    values[i].data = [0; 128];
    values[i].data[..data.len()].copy_from_slice(data);
    values[i].data_len = data.len();
    true
}

fn reg_save() {
    // KEY|NAME|KIND|HEXDATA per line; keys with no values get a
    // KEY|| line so empty keys survive a reboot too.
    let (keys, values) = reg_hive();
    let mut out = [0u8; 8192];
    let mut n = 0usize;
    let mut push = |out: &mut [u8; 8192], n: &mut usize, bytes: &[u8]| {
        if *n + bytes.len() <= out.len() {
            out[*n..*n + bytes.len()].copy_from_slice(bytes);
            *n += bytes.len();
        }
    };
    for k in 0..REG_KEYS {
        if !keys[k].used { continue; }
        let mut any = false;
        for v in 0..REG_VALUES {
            if !values[v].used || values[v].key != k { continue; }
            any = true;
            push(&mut out, &mut n, &keys[k].path[..keys[k].len]);
            push(&mut out, &mut n, b"|");
            push(&mut out, &mut n, &values[v].name[..values[v].name_len]);
            push(&mut out, &mut n, b"|");
            let mut num = [0u8; 10];
            let mut kind = values[v].kind;
            let mut at = 10;
            if kind == 0 { at = 9; num[9] = b'0'; }
            while kind > 0 { at -= 1; num[at] = b'0' + (kind % 10) as u8; kind /= 10; }
            push(&mut out, &mut n, &num[at..]);
            push(&mut out, &mut n, b"|");
            for &b in &values[v].data[..values[v].data_len] {
                push(&mut out, &mut n, &[b"0123456789abcdef"[(b >> 4) as usize],
                                         b"0123456789abcdef"[(b & 15) as usize]]);
            }
            push(&mut out, &mut n, b"\n");
        }
        if !any {
            push(&mut out, &mut n, &keys[k].path[..keys[k].len]);
            push(&mut out, &mut n, b"||\n");
        }
    }
    let _ = storage::write_file(b"FLOWREG.DAT", &out[..n]);
}

fn reg_load() {
    if unsafe { *ptr::addr_of!(REG_LOADED) } { return; }
    unsafe { *ptr::addr_of_mut!(REG_LOADED) = true; }
    let mut buf = [0u8; 8192];
    if let Some(n) = storage::read_file(b"FLOWREG.DAT", &mut buf) {
        for line in buf[..n].split(|&b| b == b'\n') {
            let mut parts = line.split(|&b| b == b'|');
            let (Some(path), Some(name), Some(kind_s), Some(hex)) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else { continue };
            if path.is_empty() || path.len() > 95 { continue; }
            let Some(key) = reg_ensure_key(path) else { continue };
            if name.is_empty() && kind_s.is_empty() { continue; }
            let kind: u32 = kind_s.iter().fold(0u32, |a, &b| {
                if b.is_ascii_digit() { a * 10 + (b - b'0') as u32 } else { a }
            });
            let mut data = [0u8; 128];
            let mut dn = 0;
            let mut i = 0;
            while i + 1 < hex.len() && dn < 128 {
                let val = |b: u8| -> Option<u8> {
                    match b {
                        b'0'..=b'9' => Some(b - b'0'),
                        b'a'..=b'f' => Some(b - b'a' + 10),
                        _ => None,
                    }
                };
                let (Some(hi), Some(lo)) = (val(hex[i]), val(hex[i + 1])) else { break };
                data[dn] = hi << 4 | lo;
                dn += 1;
                i += 2;
            }
            reg_set_value(key, name, kind, &data[..dn]);
        }
    }
    // Flow's own key, seeded once so a program can read something
    // true about the system it is running on.
    if reg_find_key(b"HKCU\\SOFTWARE\\FLOW").is_none() {
        if let Some(key) = reg_ensure_key(b"HKCU\\SOFTWARE\\FLOW") {
            reg_set_value(key, b"Version", 1, b"Flow OS\0");
            reg_set_value(key, b"Video", 1, b"Motion JPEG\0");
            reg_save();
        }
    }
    serial::write(b"win32 registry: hive loaded\n");
}

fn registry_call(process: usize, state: &mut State, operation: u64, a: &[u64]) -> u64 {
    match operation {
        326 => { // CoInitializeEx(reserved, model)
            if a[0] != 0 || !matches!(a[1] as u32, 0 | 2) {
                return 0x8007_0057; // E_INVALIDARG
            }
            state.com_count += 1;
            if state.com_count > 1 { 1 } else { 0 } // S_FALSE / S_OK
        }
        327 => { // CoUninitialize
            state.com_count = state.com_count.saturating_sub(1);
            0
        }
        328 => { // CoCreateInstance: the real class factories
            // are Direct2D's and DirectWrite's (win_graphics.rs);
            // every other class is refused by name there.
            let mut args = [0u64; 12];
            args[..5].copy_from_slice(&a[..5]);
            gfx_co_create(process, state, &args)
        }
        331 | 332 => { // RegOpenKeyExA / RegCreateKeyExA
            reg_load();
            let mut sub = [0u8; 96];
            let Some(sn) = user_string(process, a[1], &mut sub) else {
                return ERROR_INVALID_PARAMETER as u64;
            };
            let out_at = if operation == 331 { a[4] } else { a[7] };
            let mut path = [0u8; 96];
            let Some(pn) = reg_normalize(a[0], &sub[..sn], &mut path) else {
                return ERROR_INVALID_HANDLE as u64;
            };
            let existing = reg_find_key(&path[..pn]);
            let key = match (operation, existing) {
                (331, None) => return ERROR_FILE_NOT_FOUND as u64,
                (_, Some(k)) => k,
                _ => match reg_ensure_key(&path[..pn]) {
                    Some(k) => { reg_save(); k }
                    None => return ERROR_NOT_ENOUGH_MEMORY as u64,
                },
            };
            if operation == 332 && a[8] != 0 {
                // disposition: 1 created, 2 opened existing
                put_dword(process, a[8], if existing.is_some() { 2 } else { 1 });
            }
            if out_at == 0
                || !copy_to_user(process, out_at, &(REG_HANDLE_BASE + key as u64).to_le_bytes())
            {
                return ERROR_NOACCESS as u64;
            }
            state.last_error = 0;
            0
        }
        333 => { // RegQueryValueExA(key, name, reserved, type, data, size)
            reg_load();
            let mut path = [0u8; 96];
            let Some(pn) = reg_normalize(a[0], b"", &mut path) else {
                return ERROR_INVALID_HANDLE as u64;
            };
            let Some(key) = reg_find_key(&path[..pn]) else {
                return ERROR_INVALID_HANDLE as u64;
            };
            let mut name = [0u8; 32];
            let nn = if a[1] == 0 { 0 } else {
                match user_string(process, a[1], &mut name) {
                    Some(n) => n,
                    None => return ERROR_INVALID_PARAMETER as u64,
                }
            };
            let (_, values) = reg_hive();
            let Some(v) = (0..REG_VALUES).find(|&i| {
                values[i].used && values[i].key == key
                    && values[i].name[..values[i].name_len]
                        .eq_ignore_ascii_case(&name[..nn])
            }) else { return ERROR_FILE_NOT_FOUND as u64 };
            let (kind, dn) = (values[v].kind, values[v].data_len);
            let mut data = [0u8; 128];
            data[..dn].copy_from_slice(&values[v].data[..dn]);
            if a[3] != 0 { put_dword(process, a[3], kind); }
            if a[5] != 0 {
                let mut cap = [0u8; 4];
                if !copy_from_user(process, a[5], &mut cap) {
                    return ERROR_NOACCESS as u64;
                }
                let cap = u32::from_le_bytes(cap) as usize;
                put_dword(process, a[5], dn as u32);
                if a[4] != 0 {
                    if cap < dn { return ERROR_INSUFFICIENT_BUFFER as u64; }
                    if !copy_to_user(process, a[4], &data[..dn]) {
                        return ERROR_NOACCESS as u64;
                    }
                }
            }
            state.last_error = 0;
            0
        }
        334 => { // RegSetValueExA(key, name, reserved, type, data, size)
            reg_load();
            let mut path = [0u8; 96];
            let Some(pn) = reg_normalize(a[0], b"", &mut path) else {
                return ERROR_INVALID_HANDLE as u64;
            };
            let Some(key) = reg_find_key(&path[..pn]) else {
                return ERROR_INVALID_HANDLE as u64;
            };
            let mut name = [0u8; 32];
            let nn = if a[1] == 0 { 0 } else {
                match user_string(process, a[1], &mut name) {
                    Some(n) => n,
                    None => return ERROR_INVALID_PARAMETER as u64,
                }
            };
            let dn = a[5] as usize;
            if dn > 128 { return ERROR_INSUFFICIENT_BUFFER as u64; }
            let mut data = [0u8; 128];
            if dn > 0 && !copy_from_user(process, a[4], &mut data[..dn]) {
                return ERROR_NOACCESS as u64;
            }
            if !reg_set_value(key, &name[..nn], a[3] as u32, &data[..dn]) {
                return ERROR_NOT_ENOUGH_MEMORY as u64;
            }
            reg_save();
            state.last_error = 0;
            0
        }
        335 => { // RegCloseKey: predefined and live handles close
            if matches!(a[0] as u32, 0x8000_0000..=0x8000_0003) {
                return 0;
            }
            let mut path = [0u8; 96];
            match reg_normalize(a[0], b"", &mut path) {
                Some(pn) if reg_find_key(&path[..pn]).is_some() => 0,
                _ => ERROR_INVALID_HANDLE as u64,
            }
        }
        336 => { // RegDeleteValueA(key, name)
            reg_load();
            let mut path = [0u8; 96];
            let Some(pn) = reg_normalize(a[0], b"", &mut path) else {
                return ERROR_INVALID_HANDLE as u64;
            };
            let Some(key) = reg_find_key(&path[..pn]) else {
                return ERROR_INVALID_HANDLE as u64;
            };
            let mut name = [0u8; 32];
            let nn = if a[1] == 0 { 0 } else {
                match user_string(process, a[1], &mut name) {
                    Some(n) => n,
                    None => return ERROR_INVALID_PARAMETER as u64,
                }
            };
            let (_, values) = reg_hive();
            let Some(v) = (0..REG_VALUES).find(|&i| {
                values[i].used && values[i].key == key
                    && values[i].name[..values[i].name_len]
                        .eq_ignore_ascii_case(&name[..nn])
            }) else { return ERROR_FILE_NOT_FOUND as u64 };
            values[v].used = false;
            reg_save();
            0
        }
        337 => { // RegDeleteKeyA(root, sub): the key and its values
            reg_load();
            let mut sub = [0u8; 96];
            let Some(sn) = user_string(process, a[1], &mut sub) else {
                return ERROR_INVALID_PARAMETER as u64;
            };
            let mut path = [0u8; 96];
            let Some(pn) = reg_normalize(a[0], &sub[..sn], &mut path) else {
                return ERROR_INVALID_HANDLE as u64;
            };
            let Some(key) = reg_find_key(&path[..pn]) else {
                return ERROR_FILE_NOT_FOUND as u64;
            };
            let (keys, values) = reg_hive();
            // A key with subkeys stays, as on Windows.
            let prefix = &path[..pn];
            let has_sub = (0..REG_KEYS).any(|i| {
                keys[i].used && i != key && keys[i].len > pn
                    && &keys[i].path[..pn] == prefix && keys[i].path[pn] == b'\\'
            });
            if has_sub { return ERROR_ACCESS_DENIED as u64; }
            for v in 0..REG_VALUES {
                if values[v].used && values[v].key == key {
                    values[v].used = false;
                }
            }
            keys[key].used = false;
            reg_save();
            0
        }
        _ => ERROR_NOT_SUPPORTED as u64,
    }
}

fn call_inner(process: usize, operation: u64, args_at: u64) -> u64 {
    let mut raw = [0u8; 128];
    if !copy_from_user(process, args_at, &mut raw) {
        return 0;
    }
    let mut wide = [0u64; 16];
    for (i, value) in wide.iter_mut().enumerate() {
        *value = u64::from_le_bytes(raw[i * 8..i * 8 + 8].try_into().unwrap());
    }
    let mut a = [0u64; 12];
    a.copy_from_slice(&wide[..12]);
    let state = state();
    if (429..=438).contains(&operation) {
        return drag_call(process, state, operation, &a);
    }
    if matches!(operation, 439..=453 | 464..=465) {
        return files_call(process, state, operation, &a);
    }
    if matches!(operation, 100..=102 | 744..=756) {
        if let Some(result) = drag_proxy_call(process, state, operation, &a) {
            return result;
        }
    }
    if (326..=337).contains(&operation) {
        return registry_call(process, state, operation, &wide);
    }
    if operation == 75 {
        return match with_dc(state, wide[0],
                             |state| stretch_dibits(process, state, &wide)) {
            Some(v) => v,
            None => fail(state, ERROR_INVALID_PARAMETER, 0),
        };
    }
    if operation == 31 || operation == 32 { // TextOutA / Rectangle on any DC
        return match with_dc(state, wide[0],
                             |state| gui_call(process, state, operation, &wide)) {
            Some(v) => v,
            None => fail(state, ERROR_INVALID_PARAMETER, 0),
        };
    }
    if (18..=38).contains(&operation) || (72..=74).contains(&operation)
        || operation == 76 || (89..=98).contains(&operation)
    {
        return gui_call(process, state, operation, &wide);
    }
    if operation == 202 || operation == 203 {
        return file_dialog(process, state, operation == 203, wide[0]);
    }
    if operation == 297 {
        return color_dialog(process, state, wide[0]);
    }
    if operation == 298 {
        return font_dialog(process, state, wide[0]);
    }
    if operation == 299 || operation == 300 {
        return find_dialog(process, state, operation == 300, wide[0]);
    }
    if operation == 301 { // RegisterWindowMessageA
        let mut name = [0u8; 32];
        let Some(n) = user_string(process, wide[0], &mut name) else {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        };
        if n == 0 || !ascii(&name[..n]) {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        }
        return match registered_message(state, &name[..n]) {
            Some(m) => { state.last_error = 0; m as u64 }
            None => fail(state, ERROR_NOT_ENOUGH_MEMORY, 0),
        };
    }
    if (302..=309).contains(&operation) {
        return scroll_call(process, state, operation, &wide);
    }
    if (182..=201).contains(&operation) || (262..=265).contains(&operation)
        || operation == 279 {
        return menu_call(process, state, operation, &wide);
    }
    if (250..=261).contains(&operation) || (266..=278).contains(&operation) {
        return gui_call(process, state, operation, &wide);
    }
    if (204..=216).contains(&operation) || (310..=315).contains(&operation) {
        return clipboard_call(process, state, operation, &wide);
    }
    if (217..=249).contains(&operation) || (282..=296).contains(&operation) {
        return gdi_call(process, state, operation, &wide);
    }
    if operation == 884 { return create_named_pipe(process, state, &a); }
    if operation == 885 { return connect_named_pipe(process, state, &a); }
    if operation == 886 { return open_process(state, &a); }
    if operation == 887 { return local_alloc(process, state, a[0] as u32, a[1] as usize); }
    if operation == 888 { return local_free(state, a[0]); }
    if operation == 889 { return device_io_control(process, state, &a); }
    if (890..=891).contains(&operation) { return file_call(process, state, operation, &a); }
    if operation == 892 { return read_file_ex(process, state, &a); }
    if operation == 893 { return sleep_ex(process, state, args_at, &a); }
    if operation == 894 { return rtl_nt_status_to_dos_error(process, a[0] as u32); }
    if operation == 895 { return nt_query_volume_information_file(process, state, &a); }
    if operation == 896 { return nt_cancel_io_file_ex(process, state, a[0], a[1], a[2]); }
    if operation == 897 { return nt_read_file(process, state, &a); }
    if operation == 898 { return nt_device_io_control_file(process, state, &a); }
    if operation == 899 { return rtl_decompress_buffer_ex(process, &a); }
    if operation == 900 { return nt_write_file(process, state, &a); }
    if operation == 901 { return nt_query_object(process, state, &a); }
    if operation == 902 { return nt_query_system_information(process, &a); }
    if operation == 903 { return wait_named_pipe_w(process, state, a[0], a[1] as u32); }
    if operation == 904 { return nt_create_named_pipe_file(process, &wide); }
    if operation == 905 { return peek_named_pipe(process, state, &a); }
    if operation == 906 { return named_pipe_server_process_id(process, state, a[0], a[1]); }
    if operation == 907 { return disconnect_named_pipe(process, state, a[0]); }
    if operation == 908 { return rtl_compression_workspace_size(process, &a); }
    if operation == 909 { return rtl_compress_buffer(process, &a); }
    if (910..=911).contains(&operation) { return nt_regular_file(process, state, &a, operation == 911); }
    if (912..=913).contains(&operation) { return get_file_attributes_ex(process, state, &a, operation == 913); }
    if operation == 914 { return get_file_information_by_handle_ex(process, state, &a); }
    if operation == 915 { return get_long_path_name_w(process, state, &a); }
    if operation == 916 { return get_full_path_name_w(process, state, &a); }
    if operation == 917 { return set_file_time(process, state, &a); }
    if operation == 918 { return get_file_information_by_handle(process, state, &a); }
    if operation == 919 { return find_first_ex_w(process, state, &a); }
    if operation == 920 { return get_compressed_file_size_w(process, state, &a); }
    if matches!(operation, 921 | 922) { return get_system_info(process, state, a[0]); }
    if (882..=883).contains(&operation) {
        return file_byte_lock(process, state, &a, operation == 883);
    }
    if (379..=395).contains(&operation) || (879..=881).contains(&operation) {
        return sync_call(process, state, operation, &a);
    }
    if (338..=364).contains(&operation) || (369..=378).contains(&operation) {
        return loader_call(process, state, operation, &a);
    }
    if operation == 70 || operation == 99 || (100..=181).contains(&operation)
        || (400..=428).contains(&operation) || operation >= 500
    {
        return dx_call(process, state, operation, &a);
    }
    if (317..=325).contains(&operation) {
        return image_list_call(process, state, operation, &wide);
    }
    if operation == 316 { // CreateToolbarEx, text or bitmap strip
        // parent, style, id, bitmaps, instance, bitmap id, buttons,
        // button count, button width/height, bitmap width/height,
        // TBBUTTON size.  The buttons go through the same checked
        // TB_ADDBUTTONS path a CreateWindowEx toolbar uses.  A
        // bitmap strip is the program's own bitmap (instance NULL,
        // bitmap id its handle), copied opaque into a list the
        // toolbar owns; a resource or standard bitmap is refused,
        // because Flow has no Microsoft pictures to pretend with.
        let n_bitmaps = wide[3] as u32 as i32;
        let (mut dx_bitmap, mut dy_bitmap) =
            (wide[10] as u32 as i32, wide[11] as u32 as i32);
        if wide[12] != 32 || wide[4] != 0
            || !(0..=GUI_IMAGE_MAX as i32).contains(&n_bitmaps)
            || (n_bitmaps == 0) != (wide[5] == 0)
            || (n_bitmaps == 0 && (dx_bitmap != 0 || dy_bitmap != 0))
        {
            return fail(state, ERROR_NOT_SUPPORTED, 0);
        }
        if n_bitmaps > 0 {
            let Some(source) = find_bitmap(&state.gui, wide[5]) else {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            };
            let (bw, bh) = (state.gui.bitmaps[source].w,
                            state.gui.bitmaps[source].h);
            if dx_bitmap == 0 { dx_bitmap = bw / n_bitmaps; }
            if dy_bitmap == 0 { dy_bitmap = bh; }
            if !(8..=32).contains(&dx_bitmap)
                || !(8..=32).contains(&dy_bitmap)
                || bw != dx_bitmap * n_bitmaps || bh != dy_bitmap
            {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
        }
        let mut args = [0u64; 16];
        args[1] = 0; // class is named by the operation itself
        args[3] = wide[1] | 0x4000_0000; // WS_CHILD, as it implies
        args[8] = wide[0];
        args[9] = wide[2];
        let handle = create_control(process, state, &args, GUI_TOOLBAR, false);
        if handle == 0 { return 0; }
        let Some(slot) = find_control(&state.gui, handle) else {
            return fail(state, ERROR_INVALID_WINDOW_HANDLE, 0);
        };
        state.gui.controls[slot].buddy = 32;
        if n_bitmaps > 0 {
            let made = image_list_create(dx_bitmap, dy_bitmap, 0x20, 0)
                .and_then(|code| {
                    let list_slot = image_list_from_code(code)?;
                    image_list_copy(state, list_slot, wide[5], 0, None, None)
                        .map(|_| code)
                        .or_else(|| {
                            unsafe {
                                (*ptr::addr_of_mut!(IMAGE_LISTS))[active_slot()][list_slot] =
                                    NO_IMAGE_LIST;
                            }
                            None
                        })
                });
            match made {
                Some(code) => {
                    state.gui.controls[slot].parts[5] =
                        code | IMAGE_INTERNAL;
                }
                None => {
                    state.gui.controls[slot] = NO_CONTROL;
                    state.gui.generation += 1;
                    return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
                }
            }
        }
        let (cx, cy) = (wide[8] as u32 as i32, wide[9] as u32 as i32);
        if !(cx == 0 || (24..=400).contains(&cx))
            || !(cy == 0 || (24..=80).contains(&cy))
            || (wide[7] != 0 && toolbar_message(
                process, state, slot, 0x0414, wide[7], wide[6]) != 1)
        {
            toolbar_release_internal(&state.gui.controls[slot]);
            state.gui.controls[slot] = NO_CONTROL;
            state.gui.generation += 1;
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        }
        let control = &mut state.gui.controls[slot];
        if cx > 0 { control.lo = cx; }
        if cy > 0 { control.hi = cy; }
        state.last_error = 0;
        return handle;
    }
    if operation == 280 || operation == 281 {
        // InitCommonControlsEx / InitCommonControls: only the
        // classes Flow really has (progress, the bar classes'
        // toolbar, trackbar and status bar, the up-down, tabs, list
        // view, tree, month calendar and date-time picker,
        // toolbar tooltips included).
        if operation == 281 { state.last_error = 0; return 0; }
        let mut icc = [0u8; 8];
        if !copy_from_user(process, wide[0], &mut icc) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        let classes = dword(&icc, 4);
        if dword(&icc, 0) != 8 || classes == 0 || classes & !0x013f != 0 {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        }
        state.last_error = 0; return 1;
    }
    match operation {
        1 => get_std_handle(process, state, a[0] as u32),
        2 => {
            // WriteConsoleA(handle, text, chars, written, reserved)
            if a[0] != STD_HANDLE {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            }
            if a[4] != 0 {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            if !dword_ok(process, a[3]) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            match write_console(process, a[1], a[2] as u32 as usize) {
                Some(n) if put_dword(process, a[3], n as u32) => {
                    state.last_error = 0;
                    1
                }
                _ => fail(state, ERROR_NOACCESS, 0),
            }
        }
        3 => create_file(process, state, &a, false),
        4 => read_file(process, state, &a),
        5 => write_file(process, state, &a),
        6 => {
            // CloseHandle: a thread handle closes the handle, not the
            // thread -- a running thread runs on, and its slot frees
            // when it exits; a finished one frees now.
            if let Some(slot) = find_thread(state, a[0]) {
                state.threads[slot].handle_open = false;
                if !state.threads[slot].running {
                    state.threads[slot] = NO_THREAD;
                }
                state.last_error = 0;
                return 1;
            }
            if close_child(state, a[0]) || sync_close_handle(state, a[0]) || close_named_pipe(process, a[0]) {
                state.last_error = 0;
                return 1;
            }
            if let Some(slot) = find_watch(state, a[0]) {
                state.watches[slot].used = false;
                state.last_error = 0;
                return 1;
            }
            if let Some(slot) = find_volume_handle(state, a[0]) {
                state.volume_handles[slot] = 0;
                return 1;
            }
            match find_file(state, a[0]) {
                Some(slot) => {
                    // Closing a written handle flushes: FSInfo
                    // recomputed and the transport flushed, so a
                    // streamed file is whole on disk when its
                    // program says it is done with it.
                    if state.files[slot].writable {
                        if let Err(why) = storage::flush_writes() {
                            return fail(state, storage_error(why), 0);
                        }
                    }
                    close_overlapped_file(process, state, a[0]);
                    release_file_locks(process, Some(a[0]));
                    storage::release_flow_open(active_slot() * HANDLES + slot);
                    state.files[slot].used = false;
                    state.files[slot].size = 0;
                    state.last_error = 0;
                    1
                }
                None => fail(state, ERROR_INVALID_HANDLE, 0),
            }
        }
        7 => match find_file(state, a[0]) {
            Some(slot) if refresh_file(state, slot) && put_dword(process, a[1], 0) => {
                state.last_error = 0;
                state.files[slot].size as u64
            }
            Some(_) => fail(state, ERROR_NOACCESS, 0xffff_ffff),
            None => fail(state, ERROR_INVALID_HANDLE, 0xffff_ffff),
        },
        8 => {
            let Some(slot) = find_file(state, a[0]) else {
                return fail(state, ERROR_INVALID_HANDLE, 0xffff_ffff);
            };
            if a[2] != 0 {
                let mut high = [0u8; 4];
                if !copy_from_user(process, a[2], &mut high) || high != [0; 4] {
                    return fail(state, ERROR_INVALID_PARAMETER, 0xffff_ffff);
                }
            }
            if !refresh_file(state, slot) {
                return fail(state, ERROR_ACCESS_DENIED, 0xffff_ffff);
            }
            let file = &mut state.files[slot];
            let base = match a[3] as u32 {
                0 => 0i64,
                1 => file.position as i64,
                2 => file.size as i64,
                _ => return fail(state, ERROR_INVALID_PARAMETER, 0xffff_ffff),
            };
            let Some(at) = base.checked_add(a[1] as u32 as i32 as i64) else {
                return fail(state, ERROR_INVALID_PARAMETER, 0xffff_ffff);
            };
            let limit = if file.drive == DRIVE_D {
                file.size as i64
            } else {
                MAX_FILE as i64
            };
            if !(0..=limit).contains(&at) {
                return fail(state, ERROR_INVALID_PARAMETER, 0xffff_ffff);
            }
            file.position = at as usize;
            state.last_error = 0;
            at as u64
        }
        9 => pe::COMMAND_LINE,
        10 => (TICKS.load(Ordering::SeqCst) * 10) as u32 as u64,
        11 => state.last_error as u64,
        12 => {
            state.last_error = a[0] as u32;
            0
        }
        13 => {
            // VirtualAlloc: NULL address, committed read/write NX
            // pages from this program's arena.
            // No other protection or reservation semantics.
            let pages = (a[1] as usize).div_ceil(PAGE as usize);
            if a[0] != 0 || a[1] == 0 || a[2] as u32 & !0x3000 != 0 || a[2] as u32 & 0x1000 == 0 || a[3] as u32 != 4 {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let Some(record) = state.virtual_allocations.iter().position(|x| !x.used) else {
                return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
            };
            let Some(at) = alloc_units(&mut state.virtual_bitmap, state.arena_pages, pages) else {
                return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
            };
            state.virtual_allocations[record] = Allocation { used: true, at, units: pages, requested_bytes: a[1] as usize };
            let address = pe::VIRTUAL_ARENA + at as u64 * PAGE;
            zero_user(process, address, pages * PAGE as usize);
            state.last_error = 0;
            address
        }
        14 => {
            if a[1] != 0 || a[2] as u32 != 0x8000 {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let Some(record) = state.virtual_allocations.iter().position(|x| {
                x.used && pe::VIRTUAL_ARENA + x.at as u64 * PAGE == a[0]
            }) else {
                return fail(state, ERROR_INVALID_ADDRESS, 0);
            };
            let allocation = state.virtual_allocations[record];
            free_units(&mut state.virtual_bitmap, allocation.at, allocation.units);
            state.virtual_allocations[record] = NO_ALLOCATION;
            state.last_error = 0;
            1
        }
        // The process heap is its arena: PEB.ProcessHeap, this
        // return and the handle HeapAlloc accepts are one address.
        // The old token is still accepted, so nothing that kept it
        // breaks.
        15 => pe::HEAP_ARENA,
        16 => {
            if (a[0] != HEAP_HANDLE && a[0] != pe::HEAP_ARENA) || a[2] == 0 || a[1] as u32 & !8 != 0 {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let units = (a[2] as usize).div_ceil(256);
            let Some(at) = alloc_units(&mut state.heap_bitmap, state.arena_pages * 16, units) else {
                return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
            };
            let Some(record) = state.heap_allocations.iter().position(|x| !x.used) else {
                free_units(&mut state.heap_bitmap, at, units);
                return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
            };
            state.heap_allocations[record] = Allocation { used: true, at, units, requested_bytes: a[2] as usize };
            let address = pe::HEAP_ARENA + (at * 256) as u64;
            zero_user(process, address, units * 256);
            state.last_error = 0;
            address
        }
        17 => {
            if (a[0] != HEAP_HANDLE && a[0] != pe::HEAP_ARENA) || a[1] != 0 {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let Some(record) = state.heap_allocations.iter().position(|x| {
                x.used && pe::HEAP_ARENA + (x.at * 256) as u64 == a[2]
            }) else {
                return fail(state, ERROR_INVALID_ADDRESS, 0);
            };
            let allocation = state.heap_allocations[record];
            free_units(&mut state.heap_bitmap, allocation.at, allocation.units);
            state.heap_allocations[record] = NO_ALLOCATION;
            state.last_error = 0;
            1
        }
        463 => { // HeapSize(hHeap, flags, lpMem)
            // https://learn.microsoft.com/windows/win32/api/heapapi/nf-heapapi-heapsize
            // Return the original request, not the 256-byte arena rounding.
            // Do not dereference lpMem or change LastError, even on failure.
            // This syscall is serialized; HEAP_NO_SERIALIZE is accepted but
            // does not weaken kernel synchronization. The active State belongs
            // to the calling process, never another EXE slot.
            if (a[0] != HEAP_HANDLE && a[0] != pe::HEAP_ARENA) || a[1] as u32 & !1 != 0 {
                u64::MAX
            } else {
                state.heap_allocations.iter()
                    .find(|x| x.used && pe::HEAP_ARENA + (x.at * 256) as u64 == a[2])
                    .map_or(u64::MAX, |x| x.requested_bytes as u64)
            }
        }
        39 => create_thread(process, state, &a),
        40 => wait_for_single_object(state, &a),
        41 => get_exit_code_thread(process, state, &a),
        42 => match tasks::current_thread() {
            Some(slot) => state.threads[slot].id as u64,
            None => main_thread_id() as u64,
        },
        43 => sleep(state, &a),
        44 => interlocked(process, state, a[0], |value| {
            let next = value.wrapping_add(1);
            (next, next)
        }),
        45 => interlocked(process, state, a[0], |value| {
            let next = value.wrapping_sub(1);
            (next, next)
        }),
        46 => interlocked(process, state, a[0], |value| {
            // InterlockedCompareExchange(word, exchange, comparand)
            // returns the word as it was, changed or not.
            if value == a[2] as u32 as i32 {
                (a[1] as u32 as i32, value)
            } else {
                (value, value)
            }
        }),
        47 => pe::COMMAND_LINE_W,
        48 => write_console_w(process, state, &a),
        49 => create_file(process, state, &a, true),
        50 => multi_byte_to_wide_char(process, state, &a),
        51 => wide_char_to_multi_byte(process, state, &a),
        52 => module_handle_a(process, state, a[0], false),
        53 => {
            // GetModuleHandleW: the same names, proved UTF-16 ASCII
            // by wide_path; a name this subset cannot spell is 126.
            if a[0] == 0 {
                state.last_error = 0;
                pe::BASE
            } else {
                let mut name = [0u8; 64];
                match wide_path(process, a[0], &mut name) {
                    Ok(n) => match module_by_name(state, &name[..n]) {
                        Some(base) => {
                            state.last_error = 0;
                            base
                        }
                        None => fail(state, ERROR_MOD_NOT_FOUND, 0),
                    },
                    Err(ERROR_NOACCESS) => fail(state, ERROR_NOACCESS, 0),
                    Err(_) => fail(state, ERROR_MOD_NOT_FOUND, 0),
                }
            }
        }
        54 => get_proc_address(process, state, &a),
        55 => module_handle_a(process, state, a[0], true),
        56 => free_library(process, state, a[0]),
        57 => pe_pid(active_slot()) as u64,
        58 => CURRENT_PROCESS_HANDLE, // GetCurrentProcess: the -1 pseudo-handle
        475 => query_process_id(state, a[0]),
        476 => query_process_exit(process, state, a[0], a[1]),
        59 => u64::MAX - 1, // GetCurrentThread: the -2 pseudo-handle
        60 => 0, // IsDebuggerPresent: PEB.BeingDebugged is 0, and so is this
        61 => get_module_file_name_a(process, state, &a),
        62 | 63 => {
            // QueryPerformanceCounter/Frequency: the 100 Hz PIT at
            // the conventional 10 MHz scale, monotonic by ticks.
            let value = if operation == 62 {
                TICKS.load(Ordering::SeqCst) * 100_000
            } else {
                10_000_000
            };
            if copy_to_user(process, a[0], &value.to_le_bytes()) {
                state.last_error = 0;
                1
            } else {
                fail(state, ERROR_NOACCESS, 0)
            }
        }
        64 => {
            // GetSystemTimeAsFileTime: void, writes the FILETIME.
            let value = system_time_as_filetime();
            copy_to_user(process, a[0], &value.to_le_bytes());
            state.last_error = 0;
            0
        }
        466 | 467 => filetime_convert(process, state, operation, a[0], a[1]),
        473 | 474 => { // GetSystemTime / GetLocalTime (void)
            // Flow's compatibility clock has no timezone or daylight rules.
            // Both views use the existing firmware-RTC baseline as UTC.
            let Some(time) = decode_filetime(system_time_as_filetime()) else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            if !copy_to_user(process, a[0], &time) { return fail(state, ERROR_NOACCESS, 0); }
            0
        }
        65 => {
            // GetEnvironmentVariableA: there is no environment.
            // A missing name is 203 whatever the buffer, as Windows
            // answers for a variable that does not exist.
            if a[0] == 0 {
                fail(state, ERROR_INVALID_PARAMETER, 0)
            } else {
                fail(state, ERROR_ENVVAR_NOT_FOUND, 0)
            }
        }
        66 => {
            // TlsAlloc: the first free of 64 slots, or
            // TLS_OUT_OF_INDEXES (-1) when all are claimed.
            match (0..64).find(|i| state.tls_bitmap & (1u64 << i) == 0) {
                Some(index) => {
                    state.tls_bitmap |= 1u64 << index;
                    state.last_error = 0;
                    index as u64
                }
                None => fail(state, ERROR_NOT_ENOUGH_MEMORY, 0xffff_ffff),
            }
        }
        67 => {
            // TlsGetValue: the calling thread's own TEB slot.  A
            // stored NULL is a value, so success clears the error.
            let Some(index) = tls_slot(state, a[0]) else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            let at = pe::teb_address(caller()) + 0x1480 + index as u64 * 8;
            let mut bytes = [0u8; 8];
            if copy_from_user(process, at, &mut bytes) {
                state.last_error = 0;
                u64::from_le_bytes(bytes)
            } else {
                fail(state, ERROR_NOACCESS, 0)
            }
        }
        68 => {
            let Some(index) = tls_slot(state, a[0]) else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            let at = pe::teb_address(caller()) + 0x1480 + index as u64 * 8;
            if copy_to_user(process, at, &a[1].to_le_bytes()) {
                state.last_error = 0;
                1
            } else {
                fail(state, ERROR_NOACCESS, 0)
            }
        }
        69 => {
            // TlsFree: unclaim the slot and clear it in every
            // thread's TEB, so a later TlsAlloc of the same index
            // starts at NULL everywhere.
            let Some(index) = tls_slot(state, a[0]) else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            state.tls_bitmap &= !(1u64 << index);
            for thread in 0..=PE_THREADS {
                let at = pe::teb_address(thread) + 0x1480 + index as u64 * 8;
                copy_to_user(process, at, &0u64.to_le_bytes());
            }
            state.last_error = 0;
            1
        }
        71 => {
            // GetSystemMetrics: the boot display's real size, and
            // nothing else invented -- an unknown index is 0 with
            // ERROR_INVALID_PARAMETER, as Windows answers.
            let (width, height) = gpu::screen_size();
            match a[0] as u32 as i32 {
                0 => { state.last_error = 0; width as u64 } // SM_CXSCREEN
                1 => { state.last_error = 0; height as u64 } // SM_CYSCREEN
                2 | 3 => { state.last_error = 0; GUI_SCROLL_W as u64 } // SM_CXVSCROLL/CYHSCROLL
                _ => fail(state, ERROR_INVALID_PARAMETER, 0),
            }
        }
        468 => { // GetFileType(handle)
            if a[0] == STD_HANDLE {
                2 // FILE_TYPE_CHAR: Flow's stdout/stderr console
            } else if is_named_pipe_handle(process, a[0]) {
                3 // FILE_TYPE_PIPE: local byte stream
            } else if find_file(state, a[0]).is_some() || find_volume_handle(state, a[0]).is_some() {
                1 // FILE_TYPE_DISK: a live file or volume owned by this process
            } else {
                fail(state, ERROR_INVALID_HANDLE, 0) // FILE_TYPE_UNKNOWN
            }
        }
        469 => rtl_get_version(process, a[0]),
        470 => nt_query_information_process(process, &a),
        471 => get_module_file_name_w(process, state, &a),
        472 => query_full_process_image_name_w(process, state, &a),
        477 => get_final_path_name_by_handle_w(process, state, &a),
        478 => process_prng(process, state, a[0], a[1]),
        479 => open_theme_data(process, state, a[0], a[1], a[2] as u32),
        480 => close_theme_data(state, a[0]),
        481 => hit_test_theme_background(process, state, &a),
        482 => open_theme_data(process, state, a[0], a[1], 96),
        483 => set_file_pointer_ex(process, state, &a),
        484 | 485 => CP_ASCII as u64, // GetACP / GetOEMCP
        486 => u64::from(matches!(a[0] as u32, CP_ASCII | CP_UTF8)), // IsValidCodePage
        487 => get_cp_info(process, state, a[0] as u32, a[1]),
        488 => get_overlapped_result(process, state, &a),
        489 => set_std_handle(process, state, a[0] as u32, a[1]),
        490 => set_file_completion_modes(state, a[0], a[1] as u8),
        491 => wait_for_single_object_ex(process, state, args_at, &a),
        492 => queue_user_apc(process, state, &a),
        493 => cancel_file_io(process, state, a[0], 0, Some(caller())),
        494 => cancel_file_io(process, state, a[0], a[1], None),
        495 => global_memory_status_ex(process, state, a[0]),
        496 => thread_priority_boost(process, state, &a, true),
        497 => thread_priority_boost(process, state, &a, false),
        498 => create_process_w(process, state, &a),
        77 => { // GetFileSizeEx(handle, LARGE_INTEGER*)
            let Some(slot) = find_file(state, a[0]) else {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            };
            if !refresh_file(state, slot) {
                return fail(state, ERROR_ACCESS_DENIED, 0);
            }
            let size = state.files[slot].size as i64;
            if !copy_to_user(process, a[1], &size.to_le_bytes()) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            state.last_error = 0; 1
        }
        78 => { // FlushFileBuffers: streamed writes land sector by
            // sector; this recomputes FSInfo and flushes the disk.
            if a[0] == STD_HANDLE {
                state.last_error = 0; 1
            } else if let Some(slot) = find_file(state, a[0]) {
                if state.files[slot].writable {
                    match storage::flush_writes() {
                        Ok(()) => { state.last_error = 0; 1 }
                        Err(why) => fail(state, storage_error(why), 0),
                    }
                } else {
                    state.last_error = 0; 1
                }
            } else { fail(state, ERROR_INVALID_HANDLE, 0) }
        }
        79..=88 | 454..=462 => file_call(process, state, operation, &a),
        _ => fail(state, ERROR_NOT_SUPPORTED, 0),
    }
}

// COM and the narrow DirectX subset, in their own file but this
// module: they share the process state, the window and every
// checked door into ring 3.
include!("directx.rs");
include!("win_graphics.rs");
include!("win_wic.rs");
include!("win_ole.rs");
include!("win_storage.rs");
include!("win_geometry.rs");
include!("win_loader.rs");
include!("win_sync.rs");
include!("win_process.rs");
include!("win_overlapped.rs");
include!("win_file_locks.rs");
include!("win_named_pipe.rs");
include!("win_volume_query.rs");
include!("win_compression.rs");
include!("win_apc.rs");
include!("win_drag.rs");
include!("win_files.rs");

