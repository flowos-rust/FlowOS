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
    waiter: Option<usize>,
}
const NO_PIPE: NamedPipe = NamedPipe {
    name: [0; 64], len: 0, default_timeout_ms: PIPE_DEFAULT_TIMEOUT_MS, ends: [None; 2],
    read_buf: [const { PipeBuffer { bytes: [0; PIPE_BYTES], len: 0 } }; 2],
    joined: false, waiter: None,
};
static mut PIPES: [NamedPipe; 8] = [const { NO_PIPE }; 8];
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
fn close_named_pipe(process: usize, handle: u64) -> bool {
    let Some((i, side)) = find_named_pipe(process, handle) else { return false; };
    close_pipe_end(&mut pipes()[i], side);
    true
}
fn reset_named_pipes(process: usize) {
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
    let table = pipes();
    if table.iter().any(|p| p.ends[0].is_some() && p.name[..p.len].eq_ignore_ascii_case(&name[..len])) {
        return fail(state, if mode & 0x0008_0000 != 0 { ERROR_ACCESS_DENIED } else { PIPE_BUSY }, INVALID);
    }
    let Some(pipe) = table.iter_mut().find(|p| p.ends.iter().all(Option::is_none)) else {
        return fail(state, ERROR_NOT_ENOUGH_MEMORY, INVALID);
    };
    let end = pipe_end(process, access);
    pipe.name = name;
    pipe.len = len;
    pipe.default_timeout_ms = match a[6] as u32 { 0 => PIPE_DEFAULT_TIMEOUT_MS, ms => ms };
    pipe.ends = [Some(end), None];
    state.last_error = 0;
    end.handle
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
    let Some(pipe) = pipes().iter_mut().find(|p| p.ends[0].is_some() && p.name[..p.len].eq_ignore_ascii_case(name)) else {
        return fail(state, ERROR_FILE_NOT_FOUND, INVALID);
    };
    let server_access = pipe.ends[0].unwrap().access;
    if access & ((server_access >> 1) | ((server_access & 1) << 1)) != access {
        return fail(state, ERROR_ACCESS_DENIED, INVALID);
    }
    if pipe.joined { return fail(state, PIPE_BUSY, INVALID); }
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

fn connect_named_pipe(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let Some((i, 0)) = find_named_pipe(process, a[0]) else { return fail(state, ERROR_INVALID_HANDLE, 0); };
    if a[1] != 0 { return fail(state, ERROR_NOT_SUPPORTED, 0); }
    let pipe = &mut pipes()[i];
    if pipe.ends[1].is_some() {
        if pipe.waiter == Some(caller()) {
            pipe.waiter = None;
            state.last_error = 0;
            return 1;
        }
        return fail(state, PIPE_CONNECTED, 0);
    }
    if pipe.joined { return fail(state, PIPE_NO_DATA, 0); }
    if pipe.waiter.is_some_and(|waiter| waiter != caller()) { return fail(state, PIPE_BUSY, 0); }
    pipe.waiter = Some(caller());
    RING3_WAIT
}
fn named_pipe_io(process: usize, state: &mut State, a: &[u64; 12], which: (usize, usize), write: bool) -> u64 {
    let (i, side) = which;
    let pipe = &mut pipes()[i];
    let end = pipe.ends[side].unwrap();
    if end.access & (if write { 2 } else { 1 }) == 0 { return fail(state, ERROR_ACCESS_DENIED, 0); }
    if a[4] != 0 { return fail(state, ERROR_NOT_SUPPORTED, 0); }
    if !dword_ok(process, a[3]) { return fail(state, ERROR_NOACCESS, 0); }
    if !pipe.joined { return fail(state, PIPE_NOT_CONNECTED, 0); }
    let wanted = a[2] as u32 as usize;
    let peer = pipe.ends[1 - side].is_some();
    let buf = &mut pipe.read_buf[if write { 1 - side } else { side }];
    if !peer && (write || buf.len == 0) { return fail(state, PIPE_BROKEN, 0); }
    let done = if wanted == 0 {
        0
    } else if write {
        if wanted > PIPE_BYTES { return fail(state, ERROR_NOT_SUPPORTED, 0); }
        if buf.len + wanted > PIPE_BYTES { return RING3_WAIT; }
        if !copy_from_user(process, a[1], &mut buf.bytes[buf.len..buf.len + wanted]) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        buf.len += wanted;
        wanted
    } else {
        if buf.len == 0 { return RING3_WAIT; }
        let n = wanted.min(buf.len);
        if !copy_to_user(process, a[1], &buf.bytes[..n]) { return fail(state, ERROR_NOACCESS, 0); }
        buf.bytes.copy_within(n..buf.len, 0);
        buf.len -= n;
        n
    };
    let _ = put_dword(process, a[3], done as u32);
    state.last_error = 0;
    1
}
