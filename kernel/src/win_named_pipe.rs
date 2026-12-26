// Local byte-stream pipes. The single-CPU syscall path serializes all access.
const PIPE_BYTES: usize = 4096;
const PIPE_PREFIX: &[u8] = b"\\\\.\\pipe\\";
const PIPE_BUSY: u32 = 231;
const PIPE_NO_DATA: u32 = 232;
const PIPE_NOT_CONNECTED: u32 = 233;
const PIPE_BROKEN: u32 = 109;
const PIPE_CONNECTED: u32 = 535;
const PIPE_SEM_TIMEOUT: u32 = 121;
const PIPE_DEFAULT_TIMEOUT_MS: u32 = 50;
const PIPE_CLIENT_HANDLES: usize = 16;

#[derive(Clone, Copy)]
struct PipeEnd { process: usize, handle: u64, access: u32 }
struct PipeBuffer { bytes: [u8; PIPE_BYTES], len: usize }
struct NamedPipe {
    name: [u8; 64],
    len: usize,
    default_timeout_ms: u32,
    ends: [Option<PipeEnd>; 2],
    read_buf: [PipeBuffer; 2],
    joined: bool,
    epoch: u64,
    waiter: Option<usize>,
}
const NO_PIPE: NamedPipe = NamedPipe {
    name: [0; 64], len: 0, default_timeout_ms: PIPE_DEFAULT_TIMEOUT_MS, ends: [None; 2],
    read_buf: [const { PipeBuffer { bytes: [0; PIPE_BYTES], len: 0 } }; 2],
    joined: false, epoch: 0, waiter: None,
};
static mut PIPES: [NamedPipe; 8] = [const { NO_PIPE }; 8];
// Detached client handles stay owned and closeable, but never point into a
// future connection. The admission ceiling reserves their slots up front.
static mut DETACHED_CLIENTS: [Option<PipeEnd>; PIPE_CLIENT_HANDLES] = [None; PIPE_CLIENT_HANDLES];
static mut NEXT_PIPE: u64 = 0x5049_5045_0000_0000;

fn pipes() -> &'static mut [NamedPipe; 8] {
    unsafe { &mut *ptr::addr_of_mut!(PIPES) }
}
fn pipe_end(process: usize, access: u32) -> PipeEnd {
    let counter = unsafe { &mut *ptr::addr_of_mut!(NEXT_PIPE) };
    *counter += 4;
    PipeEnd { process, handle: *counter, access }
}
fn find_named_pipe(process: usize, handle: u64) -> Option<(usize, usize)> {
    pipes().iter().enumerate().find_map(|(i, pipe)| {
        pipe.ends.iter().position(|e| e.is_some_and(|e| e.process == process && e.handle == handle))
            .map(|side| (i, side))
    })
}
fn close_pipe_end(pipe: &mut NamedPipe, side: usize) {
    pipe.ends[side] = None;
    pipe.read_buf[side].len = 0;
    if pipe.ends.iter().all(Option::is_none) {
        pipe.len = 0;
        pipe.joined = false;
        pipe.waiter = None;
    }
}
fn detached_clients() -> &'static mut [Option<PipeEnd>; PIPE_CLIENT_HANDLES] {
    unsafe { &mut *ptr::addr_of_mut!(DETACHED_CLIENTS) }
}
fn find_detached_client(process: usize, handle: u64) -> Option<usize> {
    detached_clients().iter().position(|end| end.is_some_and(|e| e.process == process && e.handle == handle))
}
fn is_named_pipe_handle(process: usize, handle: u64) -> bool {
    find_named_pipe(process, handle).is_some() || find_detached_client(process, handle).is_some()
}
fn close_named_pipe(process: usize, handle: u64) -> bool {
    if let Some((i, side)) = find_named_pipe(process, handle) {
        close_pipe_end(&mut pipes()[i], side);
        true
    } else if let Some(i) = find_detached_client(process, handle) {
        detached_clients()[i] = None;
        true
    } else {
        false
    }
}
fn reset_named_pipes(process: usize) {
    for end in detached_clients() {
        if end.is_some_and(|e| e.process == process) { *end = None; }
    }
    for pipe in pipes() {
        for side in 0..2 {
            if pipe.ends[side].is_some_and(|e| e.process == process) { close_pipe_end(pipe, side); }
        }
    }
}
fn local_pipe_path(raw: &[u8]) -> bool {
    raw.get(..PIPE_PREFIX.len()).is_some_and(|p| p.eq_ignore_ascii_case(PIPE_PREFIX))
}
fn valid_pipe_path(raw: &[u8]) -> bool {
    local_pipe_path(raw) && raw.len() > PIPE_PREFIX.len() && raw.len() < 64
        && raw[PIPE_PREFIX.len()..].iter().all(|&c| (0x20..=0x7e).contains(&c) && c != b'\\' && c != b'/')
}
enum PipeCreateError { Exists, Limit }

fn install_named_pipe(process: usize, name: [u8; 64], len: usize, access: u32, default_ms: u32)
    -> Result<u64, PipeCreateError>
{
    let table = pipes();
    if table.iter().any(|p| p.ends[0].is_some() && p.name[..p.len].eq_ignore_ascii_case(&name[..len])) {
        return Err(PipeCreateError::Exists);
    }
    let pipe = table.iter_mut().find(|p| p.ends.iter().all(Option::is_none))
        .ok_or(PipeCreateError::Limit)?;
    let end = pipe_end(process, access);
    pipe.name = name;
    pipe.len = len;
    pipe.default_timeout_ms = if default_ms == 0 { PIPE_DEFAULT_TIMEOUT_MS } else { default_ms };
    pipe.ends = [Some(end), None];
    pipe.epoch = 0;
    Ok(end.handle)
}

fn create_named_pipe(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let mut name = [0; 64];
    let len = match wide_path(process, a[0], &mut name) {
        Ok(n) if valid_pipe_path(&name[..n]) => n,
        Ok(_) => return fail(state, ERROR_INVALID_NAME, INVALID),
        Err(e) => return fail(state, e, INVALID),
    };
    let mode = a[1] as u32;
    let access = mode & 3; // inbound, outbound or duplex
    if access == 0 { return fail(state, ERROR_INVALID_PARAMETER, INVALID); }
    // One instance/name, local-only, byte mode, synchronous blocking.
    if mode & !(3 | 0x0008_0000) != 0 || a[2] as u32 & !8 != 0
        || a[3] as u32 != 1 || a[4] as u32 > PIPE_BYTES as u32
        || a[5] as u32 > PIPE_BYTES as u32 || a[7] != 0
    {
        return fail(state, ERROR_NOT_SUPPORTED, INVALID);
    }
    match install_named_pipe(process, name, len, access, a[6] as u32) {
        Ok(handle) => { state.last_error = 0; handle }
        Err(PipeCreateError::Exists) => fail(state,
            if mode & 0x0008_0000 != 0 { ERROR_ACCESS_DENIED } else { PIPE_BUSY }, INVALID),
        Err(PipeCreateError::Limit) => fail(state, ERROR_NOT_ENOUGH_MEMORY, INVALID),
    }
}

fn open_named_pipe(process: usize, state: &mut State, a: &[u64; 12], name: &[u8]) -> u64 {
    if !valid_pipe_path(name) { return fail(state, ERROR_INVALID_NAME, INVALID); }
    let flags = a[1] as u32;
    let access = (flags >> 31) | ((flags >> 29) & 2);
    if flags & !0xc000_0000 != 0 || access == 0 || a[3] != 0
        || a[4] as u32 != 3 || !matches!(a[5] as u32, 0 | 0x80) || a[6] != 0
    {
        return fail(state, ERROR_NOT_SUPPORTED, INVALID);
    }
    let active = pipes().iter().filter(|p| p.ends[1].is_some()).count();
    let detached = detached_clients().iter().filter(|p| p.is_some()).count();
    let Some(pipe) = pipes().iter_mut().find(|p| p.ends[0].is_some() && p.name[..p.len].eq_ignore_ascii_case(name)) else {
        return fail(state, ERROR_FILE_NOT_FOUND, INVALID);
    };
    let server_access = pipe.ends[0].unwrap().access;
    if access & ((server_access >> 1) | ((server_access & 1) << 1)) != access {
        return fail(state, ERROR_ACCESS_DENIED, INVALID);
    }
    if pipe.joined { return fail(state, PIPE_BUSY, INVALID); }
    if active + detached >= PIPE_CLIENT_HANDLES { return fail(state, ERROR_NOT_ENOUGH_MEMORY, INVALID); }
    let end = pipe_end(process, access);
    pipe.ends[1] = Some(end);
    pipe.joined = true;
    state.last_error = 0;
    end.handle
}
#[derive(Clone, Copy)]
struct PipeNameWait {
    input: u64,
    timeout: u32,
    name: [u8; 64],
    len: usize,
    deadline: Option<u64>,
}
const NO_PIPE_NAME_WAIT: PipeNameWait = PipeNameWait {
    input: 0, timeout: 0, name: [0; 64], len: 0, deadline: None,
};

// Wait for admission, not data. This never claims or reserves an end:
// a later CreateFile still races any other opener for the same instance.
fn wait_named_pipe_w(process: usize, state: &mut State, input: u64, timeout: u32) -> u64 {
    let me = caller();
    let previous = state.pipe_waits[me];
    let mut wait = if previous.len != 0 && previous.input == input && previous.timeout == timeout {
        previous
    } else {
        state.pipe_waits[me] = NO_PIPE_NAME_WAIT;
        let mut name = [0; 64];
        let len = match wide_path(process, input, &mut name) {
            Ok(len) if valid_pipe_path(&name[..len]) => len,
            Ok(_) => return fail(state, ERROR_INVALID_NAME, 0),
            Err(e) => return fail(state, e, 0),
        };
        PipeNameWait { input, timeout, name, len, deadline: None }
    };
    let Some(pipe) = pipes().iter().find(|p| p.ends[0].is_some()
        && p.name[..p.len].eq_ignore_ascii_case(&wait.name[..wait.len]))
    else {
        state.pipe_waits[me] = NO_PIPE_NAME_WAIT;
        return fail(state, ERROR_FILE_NOT_FOUND, 0);
    };
    if !pipe.joined {
        state.pipe_waits[me] = NO_PIPE_NAME_WAIT;
        state.last_error = 0;
        return 1;
    }
    let now = TICKS.load(Ordering::SeqCst);
    if wait.deadline.is_some_and(|deadline| now >= deadline) {
        state.pipe_waits[me] = NO_PIPE_NAME_WAIT;
        return fail(state, PIPE_SEM_TIMEOUT, 0);
    }
    if wait.deadline.is_none() && timeout != INFINITE {
        let ms = if timeout == 0 { pipe.default_timeout_ms } else { timeout };
        // Round up and include the partial tick on arrival.
        wait.deadline = Some(now.saturating_add(ticks_for(ms) + 1));
    }
    state.pipe_waits[me] = wait;
    RING3_WAIT
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PipeOperation { Connect, Read, Write }
#[derive(Clone, Copy)]
struct PipeRequest { handle: u64, epoch: u64, operation: PipeOperation }

fn pipe_request_is_stale(req: Option<PipeRequest>, handle: u64, operation: PipeOperation, epoch: u64) -> bool {
    req.is_some_and(|req| req.handle == handle && req.operation == operation && req.epoch != epoch)
}

fn disconnect_named_pipe(process: usize, state: &mut State, handle: u64) -> u64 {
    const ERROR_INVALID_FUNCTION: u32 = 1;
    let Some((i, side)) = find_named_pipe(process, handle) else {
        let error = if find_detached_client(process, handle).is_some() { PIPE_NOT_CONNECTED } else { ERROR_INVALID_HANDLE };
        return fail(state, error, 0);
    };
    if side != 0 { return fail(state, ERROR_INVALID_FUNCTION, 0); }
    let pipe = &mut pipes()[i];
    if !pipe.joined && pipe.waiter.is_none() { return fail(state, PIPE_NOT_CONNECTED, 0); }
    if let Some(client) = pipe.ends[1] {
        // Admission reserved capacity for this live handle before it joined.
        let Some(slot) = detached_clients().iter_mut().find(|end| end.is_none()) else {
            return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
        };
        *slot = Some(client);
        pipe.ends[1] = None;
    }
    pipe.joined = false;
    pipe.waiter = None;
    pipe.epoch = pipe.epoch.wrapping_add(1);
    for buf in &mut pipe.read_buf { buf.len = 0; }
    1
}

fn connect_named_pipe(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let me = caller();
    let old = state.pipe_requests[me].take();
    let handle = a[0];
    let operation = PipeOperation::Connect;
    let Some((i, 0)) = find_named_pipe(process, handle) else { return fail(state, ERROR_INVALID_HANDLE, 0); };
    if a[1] != 0 { return fail(state, ERROR_NOT_SUPPORTED, 0); }
    let pipe = &mut pipes()[i];
    if pipe_request_is_stale(old, handle, operation, pipe.epoch) { return fail(state, PIPE_NOT_CONNECTED, 0); }
    if pipe.ends[1].is_some() {
        if pipe.waiter == Some(me) {
            pipe.waiter = None;
            state.last_error = 0;
            return 1;
        }
        return fail(state, PIPE_CONNECTED, 0);
    }
    if pipe.joined {
        if pipe.waiter == Some(me) { pipe.waiter = None; }
        return fail(state, PIPE_NO_DATA, 0);
    }
    if pipe.waiter.is_some_and(|waiter| waiter != me) { return fail(state, PIPE_BUSY, 0); }
    pipe.waiter = Some(me);
    state.pipe_requests[me] = Some(PipeRequest { handle, epoch: pipe.epoch, operation });
    RING3_WAIT
}

fn named_pipe_io(process: usize, state: &mut State, a: &[u64; 12], write: bool) -> Option<u64> {
    let me = caller();
    let old = state.pipe_requests[me].take();
    let handle = a[0];
    let operation = if write { PipeOperation::Write } else { PipeOperation::Read };
    let Some((i, side)) = find_named_pipe(process, handle) else {
        return find_detached_client(process, handle).map(|_| fail(state, PIPE_NOT_CONNECTED, 0));
    };
    let pipe = &mut pipes()[i];
    // The ring-3 thunk can retry after Disconnect and a new CreateFile.
    // Never complete an old server request against a different connection.
    if pipe_request_is_stale(old, handle, operation, pipe.epoch) { return Some(fail(state, PIPE_NOT_CONNECTED, 0)); }
    let end = pipe.ends[side].unwrap();
    if end.access & (if write { 2 } else { 1 }) == 0 { return Some(fail(state, ERROR_ACCESS_DENIED, 0)); }
    if a[4] != 0 { return Some(fail(state, ERROR_NOT_SUPPORTED, 0)); }
    if !dword_ok(process, a[3]) { return Some(fail(state, ERROR_NOACCESS, 0)); }
    if !pipe.joined { return Some(fail(state, PIPE_NOT_CONNECTED, 0)); }
    let wanted = a[2] as u32 as usize;
    let peer = pipe.ends[1 - side].is_some();
    let buf = &mut pipe.read_buf[if write { 1 - side } else { side }];
    if !peer && (write || buf.len == 0) { return Some(fail(state, PIPE_BROKEN, 0)); }
    let mut wait = || {
        state.pipe_requests[me] = Some(PipeRequest { handle, epoch: pipe.epoch, operation });
        Some(RING3_WAIT)
    };
    let done = if wanted == 0 {
        0
    } else if write {
        if wanted > PIPE_BYTES { return Some(fail(state, ERROR_NOT_SUPPORTED, 0)); }
        if buf.len + wanted > PIPE_BYTES { return wait(); }
        if !copy_from_user(process, a[1], &mut buf.bytes[buf.len..buf.len + wanted]) {
            return Some(fail(state, ERROR_NOACCESS, 0));
        }
        buf.len += wanted;
        wanted
    } else {
        if buf.len == 0 { return wait(); }
        let n = wanted.min(buf.len);
        if !copy_to_user(process, a[1], &buf.bytes[..n]) { return Some(fail(state, ERROR_NOACCESS, 0)); }
        buf.bytes.copy_within(n..buf.len, 0);
        buf.len -= n;
        n
    };
    let _ = put_dword(process, a[3], done as u32);
    state.last_error = 0;
    Some(1)
}

// The live server end is the source of the guest PID, even from the client.
// Do not infer identity from the caller, pipe name, or a recycled process slot.
fn named_pipe_server_process_id(process: usize, state: &mut State, handle: u64, out: u64) -> u64 {
    let Some((i, _)) = find_named_pipe(process, handle) else {
        let error = if find_detached_client(process, handle).is_some() { PIPE_NOT_CONNECTED } else { ERROR_INVALID_HANDLE };
        return fail(state, error, 0);
    };
    let Some(server) = pipes()[i].ends[0] else { return fail(state, PIPE_BROKEN, 0); };
    let Some(slot) = pe_slot(server.process) else { return fail(state, ERROR_NOT_SUPPORTED, 0); };
    if !copy_to_user(process, out, &pe_pid(slot).to_le_bytes()) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    1
}

// Byte-mode peek snapshots the real receive buffer without consuming it.
fn peek_named_pipe(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    const ERROR_BAD_PIPE: u32 = 230;
    let Some((i, side)) = find_named_pipe(process, a[0]) else {
        let error = if find_detached_client(process, a[0]).is_some() { PIPE_NOT_CONNECTED } else { ERROR_INVALID_HANDLE };
        return fail(state, error, 0);
    };
    let pipe = &pipes()[i];
    if pipe.ends[side].unwrap().access & 1 == 0 { return fail(state, ERROR_ACCESS_DENIED, 0); }
    if !pipe.joined { return fail(state, ERROR_BAD_PIPE, 0); }
    let buf = &pipe.read_buf[side];
    if buf.len == 0 && pipe.ends[1 - side].is_none() { return fail(state, PIPE_BROKEN, 0); }
    let n = if a[1] == 0 { 0 } else { (a[2] as u32 as usize).min(buf.len) };
    if !a[3..6].iter().all(|&out| dword_ok(process, out))
        || (n != 0 && !user_write_range(process, a[1], n))
    {
        return fail(state, ERROR_NOACCESS, 0);
    }
    if n != 0 && !copy_to_user(process, a[1], &buf.bytes[..n]) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let _ = put_dword(process, a[3], n as u32);
    let _ = put_dword(process, a[4], buf.len as u32);
    let _ = put_dword(process, a[5], 0); // there are no message boundaries in byte mode
    1
}

// Native creation for one synchronous local byte-stream server instance.
// Parse the actual x64 counted-name ABI and keep it out of the FAT namespace.
fn nt_create_named_pipe_file(process: usize, a: &[u64; 16]) -> u64 {
    const ACCESS_VIOLATION: u64 = 0xc000_0005;
    const INVALID_PARAMETER: u64 = 0xc000_000d;
    const OBJECT_NAME_INVALID: u64 = 0xc000_0033;
    const OBJECT_NAME_COLLISION: u64 = 0xc000_0035;
    const INSUFFICIENT_RESOURCES: u64 = 0xc000_009a;
    const INSTANCE_NOT_AVAILABLE: u64 = 0xc000_00ab;
    const NOT_SUPPORTED: u64 = 0xc000_00bb;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_CREATE: u32 = 2;
    const FILE_OPEN_IF: u32 = 3;
    const FILE_CREATED: u64 = 2;
    let (out, iosb) = (a[0], a[3]);
    if !user_write_range(process, out, 8) || !user_write_range(process, iosb, 16) {
        return ACCESS_VIOLATION;
    }
    if io_ranges_overlap(out, 8, iosb, 16) { return INVALID_PARAMETER; }
    let desired = a[1] as u32;
    let access = u32::from(desired & (GENERIC_READ | 1) != 0)
        | (u32::from(desired & (GENERIC_WRITE | 2) != 0) << 1);
    if access == 0 || desired & SYNCHRONIZE == 0 { return INVALID_PARAMETER; }
    if desired & !(SYNCHRONIZE | GENERIC_READ | GENERIC_WRITE | 3) != 0 { return NOT_SUPPORTED; }
    let share = ((access & 1) << 1) | ((access & 2) >> 1);
    let disposition = a[5] as u32;
    // Reserve the real 4 KiB buffer for supported advisory quotas, never
    // promise a larger reservation. Only synchronous queued byte mode.
    if a[4] as u32 != share || !matches!(disposition, FILE_CREATE | FILE_OPEN_IF)
        || !matches!(a[6] as u32, 0x20 | 0x60) || a[7] as u32 != 0
        || a[8] as u32 != 0 || a[9] as u32 != 0 || a[10] as u32 != 1
        || a[11] as u32 as usize > PIPE_BYTES || a[12] as u32 as usize > PIPE_BYTES
    {
        return NOT_SUPPORTED;
    }
    let read_u32 = |bytes: &[u8], offset| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
    let read_u64 = |bytes: &[u8], offset| u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap());
    let mut attr = [0u8; 48];
    if !copy_from_user(process, a[2], &mut attr) { return ACCESS_VIOLATION; }
    if read_u32(&attr, 0) != 48 { return INVALID_PARAMETER; }
    // This local namespace is case insensitive and non-inheritable. It
    // supports neither a relative directory handle nor custom ACLs/SQOS.
    if read_u64(&attr, 8) != 0 || read_u32(&attr, 24) != 0x40
        || read_u64(&attr, 32) != 0 || read_u64(&attr, 40) != 0
    {
        return NOT_SUPPORTED;
    }
    let mut desc = [0u8; 16];
    if !copy_from_user(process, read_u64(&attr, 16), &mut desc) { return ACCESS_VIOLATION; }
    let bytes = u16::from_le_bytes([desc[0], desc[1]]) as usize;
    let capacity = u16::from_le_bytes([desc[2], desc[3]]) as usize;
    let mut raw = [0u8; 160];
    if bytes == 0 || bytes > raw.len() || bytes > capacity || (bytes | capacity) & 1 != 0 {
        return OBJECT_NAME_INVALID;
    }
    if !copy_from_user(process, read_u64(&desc, 8), &mut raw[..bytes]) { return ACCESS_VIOLATION; }
    let mut chars = [0u8; 80];
    for (i, unit) in raw[..bytes].chunks_exact(2).enumerate() {
        if unit[1] != 0 || !(0x20..=0x7e).contains(&unit[0]) { return OBJECT_NAME_INVALID; }
        chars[i] = unit[0];
    }
    let chars = &chars[..bytes / 2];
    let mut tail = None;
    for prefix in [&br"\Device\NamedPipe\"[..], &br"\??\pipe\"[..]] {
        if chars.get(..prefix.len()).is_some_and(|head| head.eq_ignore_ascii_case(prefix)) {
            tail = Some(&chars[prefix.len()..]);
            break;
        }
    }
    let Some(tail) = tail else { return OBJECT_NAME_INVALID; };
    let mut name = [0u8; 64];
    let len = PIPE_PREFIX.len() + tail.len();
    if len >= name.len() { return OBJECT_NAME_INVALID; }
    name[..PIPE_PREFIX.len()].copy_from_slice(PIPE_PREFIX);
    name[PIPE_PREFIX.len()..len].copy_from_slice(tail);
    if !valid_pipe_path(&name[..len]) { return OBJECT_NAME_INVALID; }

    let default_ms = if a[13] == 0 { 0 } else {
        let mut raw_timeout = [0; 8];
        if !copy_from_user(process, a[13], &mut raw_timeout) { return ACCESS_VIOLATION; }
        let timeout = i64::from_le_bytes(raw_timeout);
        if timeout > 0 { return NOT_SUPPORTED; } // no absolute timeout conversion
        let Ok(ms) = u32::try_from(timeout.unsigned_abs().div_ceil(10_000)) else {
            return NOT_SUPPORTED;
        };
        ms
    };
    let handle = match install_named_pipe(process, name, len, access, default_ms) {
        Ok(handle) => handle,
        Err(PipeCreateError::Exists) if disposition == FILE_CREATE => return OBJECT_NAME_COLLISION,
        Err(PipeCreateError::Exists) => return INSTANCE_NOT_AVAILABLE,
        Err(PipeCreateError::Limit) => return INSUFFICIENT_RESOURCES,
    };
    let mut info = [0u8; 16];
    info[8..].copy_from_slice(&FILE_CREATED.to_le_bytes());
    let _ = copy_to_user(process, out, &handle.to_le_bytes());
    let _ = copy_to_user(process, iosb, &info);
    0
}
