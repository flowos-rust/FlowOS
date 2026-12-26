// A bounded parent-side reference to a separate PE address space.
// Handle lifetime is independent of the reusable PE slot: exit codes
// survive another launch until both handles are closed.
const CHILD_RECORDS: usize = 8;
const ERROR_TOO_MANY_OPEN_FILES: u32 = 4;
const STARTUPINFO_W_SIZE: usize = 104;
const PROCESS_INFO_SIZE: usize = 24;
const PROCESS_SYNCHRONIZE: u32 = 0x0010_0000;
const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const PROCESS_QUERY_RIGHTS: u32 = PROCESS_QUERY_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION;
const PROCESS_SUPPORTED_RIGHTS: u32 = PROCESS_QUERY_RIGHTS | PROCESS_SYNCHRONIZE;

#[derive(Clone, Copy)]
struct Child {
    generation: u32,
    process_handle: bool,
    process_access: u32,
    thread_handle: bool,
    published: bool,
    slot: usize,
    process_exit: Option<u32>,
    thread_exit: Option<u32>,
}
const NO_CHILD: Child = Child {
    generation: 0, process_handle: false, process_access: 0, thread_handle: false, published: false,
    slot: PE_SLOTS, process_exit: None, thread_exit: None,
};

#[derive(Clone, Copy)]
enum SpawnPhase { Idle, Queued, Finished(u32) }
#[derive(Clone, Copy)]
struct Spawn {
    phase: SpawnPhase,
    record: usize,
    info: u64,
    path: [u8; PATH_MAX],
    path_len: usize,
    command: [u8; 128],
    command_len: usize,
    cwd: [u8; PATH_MAX],
    cwd_len: usize,
}
const NO_SPAWN: Spawn = Spawn {
    phase: SpawnPhase::Idle, record: 0, info: 0,
    path: [0; PATH_MAX], path_len: 0, command: [0; 128], command_len: 0,
    cwd: [0; PATH_MAX], cwd_len: 0,
};

fn child_handle(record: usize, generation: u32, thread: bool) -> u64 {
    0x2f00_0000_0000 + ((generation as u64) << 8) + (record as u64 + 1) * 8 + u64::from(thread) * 4
}

fn find_child(state: &State, handle: u64, thread: bool) -> Option<usize> {
    state.children.iter().enumerate().position(|(record, child)| {
        child.published && (if thread { child.thread_handle } else { child.process_handle })
            && child_handle(record, child.generation, thread) == handle
    })
}

fn close_child(state: &mut State, handle: u64) -> bool {
    let (record, thread) = if let Some(record) = find_child(state, handle, false) {
        (record, false)
    } else if let Some(record) = find_child(state, handle, true) {
        (record, true)
    } else {
        return false;
    };
    let child = &mut state.children[record];
    if thread { child.thread_handle = false; } else { child.process_handle = false; }
    if !child.process_handle && !child.thread_handle { *child = NO_CHILD; }
    true
}

// Read only the declaring caller's region. The underlying PE loader
// currently builds both ANSI and Unicode lines from the same ASCII bytes.
fn spawn_string(process: usize, at: u64, out: &mut [u8]) -> Result<usize, u32> {
    if at == 0 { return Ok(0); }
    for i in 0..=out.len() {
        let mut unit = [0; 2];
        let address = at.checked_add((i * 2) as u64).ok_or(ERROR_NOACCESS)?;
        if !copy_from_user(process, address, &mut unit) { return Err(ERROR_NOACCESS); }
        match u16::from_le_bytes(unit) {
            0 => return Ok(i),
            b @ (9 | 32..=126) if i < out.len() => out[i] = b as u8,
            9 | 32..=126 => return Err(ERROR_INSUFFICIENT_BUFFER),
            _ => return Err(ERROR_NOT_SUPPORTED),
        }
    }
    Err(ERROR_INSUFFICIENT_BUFFER)
}

fn first_spawn_arg(command: &[u8]) -> Option<&[u8]> {
    let line = command.trim_ascii_start();
    if let Some(quoted) = line.strip_prefix(b"\"") {
        let end = quoted.iter().position(|&b| b == b'"')?;
        if quoted.get(end + 1).is_some_and(|b| !b.is_ascii_whitespace()) { return None; }
        (end != 0).then_some(&quoted[..end])
    } else {
        let end = line.iter().position(u8::is_ascii_whitespace).unwrap_or(line.len());
        (end != 0).then_some(&line[..end])
    }
}

fn create_process_w(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let thread = caller();
    let pending = state.spawns[thread];
    match pending.phase {
        SpawnPhase::Queued => return RING3_WAIT,
        SpawnPhase::Finished(error) => {
            state.spawns[thread] = NO_SPAWN;
            let child = &mut state.children[pending.record];
            if error != 0 {
                *child = NO_CHILD;
                return fail(state, error, 0);
            }
            let mut info = [0; PROCESS_INFO_SIZE];
            info[..8].copy_from_slice(&child_handle(pending.record, child.generation, false).to_le_bytes());
            info[8..16].copy_from_slice(&child_handle(pending.record, child.generation, true).to_le_bytes());
            info[16..20].copy_from_slice(&pe_pid(child.slot).to_le_bytes());
            info[20..24].copy_from_slice(&pe_main_thread_id(child.slot).to_le_bytes());
            if a[9] != pending.info || !copy_to_user(process, pending.info, &info) {
                *child = NO_CHILD;
                return fail(state, ERROR_NOACCESS, 0);
            }
            child.published = true;
            return 1;
        }
        SpawnPhase::Idle => {}
    }
    // Default security, isolated handles, inherited Flow current directory,
    // and the ordinary STARTUPINFOW only. Refuse flags or fields that this
    // loader could not actually honor.
    if a[2] != 0 || a[3] != 0 || a[4] as u32 != 0 || a[5] as u32 != 0 || a[6] != 0 || a[7] != 0 {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    let mut startup = [0; STARTUPINFO_W_SIZE];
    if !copy_from_user(process, a[8], &mut startup) || !user_write_range(process, a[9], PROCESS_INFO_SIZE) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    if dword(&startup, 0) as usize != STARTUPINFO_W_SIZE {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    if startup[8..32].iter().any(|&b| b != 0) || dword(&startup, 60) != 0
        || startup[66..68].iter().chain(&startup[72..80]).any(|&b| b != 0)
    {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }

    let mut request = NO_SPAWN;
    request.command_len = match spawn_string(process, a[1], &mut request.command) {
        Ok(n) => n,
        Err(e) => return fail(state, e, 0),
    };
    let mut app = [0; 128];
    let app_len = if a[0] == 0 {
        let Some(name) = first_spawn_arg(&request.command[..request.command_len]) else {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        };
        app[..name.len()].copy_from_slice(name);
        name.len()
    } else {
        match spawn_string(process, a[0], &mut app) {
            Ok(n) => n,
            Err(e) => return fail(state, e, 0),
        }
    };
    let name = &app[..app_len];
    if name.len() >= 2 && name[..2].iter().all(|b| matches!(b, b'/' | b'\\')) {
        return fail(state, ERROR_NOT_SUPPORTED, 0); // no UNC or device namespace
    }
    if !state.cwd[..state.cwd_len].is_ascii() {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    request.path_len = match normalize(name, &state.cwd[..state.cwd_len], &mut request.path) {
        Ok(n) => n,
        Err(e) => return fail(state, e, 0),
    };
    if request.command_len == 0 {
        let quoted = name.iter().any(u8::is_ascii_whitespace);
        let start = usize::from(quoted);
        if name.len() + start * 2 > request.command.len() {
            return fail(state, ERROR_INSUFFICIENT_BUFFER, 0);
        }
        request.command[start..start + name.len()].copy_from_slice(name);
        if quoted {
            request.command[0] = b'"';
            request.command[start + name.len()] = b'"';
        }
        request.command_len = name.len() + start * 2;
    }
    let Some(record) = state.children.iter().position(|child| child.generation == 0) else {
        return fail(state, ERROR_TOO_MANY_OPEN_FILES, 0);
    };
    let generation = state.next_generation;
    state.next_generation = generation.wrapping_add(1).max(1);
    state.children[record] = Child { generation, ..NO_CHILD };
    request.record = record;
    request.info = a[9];
    request.cwd = state.cwd;
    request.cwd_len = state.cwd_len;
    request.phase = SpawnPhase::Queued;
    state.spawns[thread] = request;
    RING3_WAIT
}

fn discard_spawn(state: &mut State, thread: usize) {
    let request = core::mem::replace(&mut state.spawns[thread], NO_SPAWN);
    if !matches!(request.phase, SpawnPhase::Idle) {
        state.children[request.record] = NO_CHILD;
    }
}

// On the desktop stack in the kernel address space, with interrupts off.
// Requests contain no guest pointers for the worker to read or write.
// Only the resuming Win32 call copies PROCESS_INFORMATION to ring 3.
pub fn service_spawn() -> Option<(usize, usize)> {
    let pending = unsafe {
        (&*ptr::addr_of!(STATES)).iter().enumerate().find_map(|(parent, state)| {
            state.spawns.iter().enumerate().find_map(|(thread, &request)| {
                matches!(request.phase, SpawnPhase::Queued).then_some((parent, thread, request))
            })
        })
    };
    let (parent, thread, request) = pending?;
    let loaded = launch_win32_child(&request.path[..request.path_len],
        &request.command[..request.command_len], &request.cwd[..request.cwd_len]);
    let states = unsafe { &mut *ptr::addr_of_mut!(STATES) };
    match loaded {
        Ok(slot) => {
            states[slot].cwd = request.cwd;
            states[slot].cwd_len = request.cwd_len;
            let owner = &mut states[parent];
            let child = &mut owner.children[request.record];
            child.slot = slot;
            child.process_handle = true;
            child.process_access = PROCESS_SUPPORTED_RIGHTS;
            child.thread_handle = true;
            owner.spawns[thread].phase = SpawnPhase::Finished(0);
            Some((parent, slot))
        }
        Err(error) => {
            states[parent].spawns[thread].phase = SpawnPhase::Finished(error);
            None
        }
    }
}

pub fn report_child_exit(process: usize, code: u32, whole_process: bool) {
    let Some(slot) = pe_slot(process) else { return; };
    let states = unsafe { &mut *ptr::addr_of_mut!(STATES) };
    for (owner, state) in states.iter_mut().enumerate() {
        if owner == slot { continue; }
        for child in &mut state.children {
            if child.slot == slot && child.process_exit.is_none() {
                if child.thread_exit.is_none() { child.thread_exit = Some(code); }
                if whole_process { child.process_exit = Some(code); }
            }
        }
    }
}

// Open only live guest incarnations, never a kernel task or a dead slot.
// Store rights on the returned handle, not on the slot or caller.
fn open_process(state: &mut State, a: &[u64; 12]) -> u64 {
    let access = a[0] as u32;
    let pid = a[2] as u32;
    let Some(slot) = (0..PE_SLOTS).find(|&slot| {
        pe_pid(slot) == pid && super::STATES[pe_process(slot)].load(Ordering::SeqCst) == 1
    }) else { return fail(state, ERROR_INVALID_PARAMETER, 0); };
    if a[1] as u32 != 0 { return fail(state, ERROR_NOT_SUPPORTED, 0); }
    if access & !PROCESS_SUPPORTED_RIGHTS != 0 { return fail(state, ERROR_ACCESS_DENIED, 0); }
    let Some(record) = state.children.iter().position(|child| child.generation == 0) else {
        return fail(state, ERROR_TOO_MANY_OPEN_FILES, 0);
    };
    let generation = state.next_generation;
    state.next_generation = generation.wrapping_add(1).max(1);
    state.children[record] = Child {
        generation, process_handle: true, process_access: access,
        published: true, slot, ..NO_CHILD
    };
    child_handle(record, generation, false)
}

fn can_query_process(state: &State, record: usize) -> bool {
    state.children[record].process_access & PROCESS_QUERY_RIGHTS != 0
}

fn query_process_id(state: &mut State, handle: u64) -> u64 {
    if handle == CURRENT_PROCESS_HANDLE { return pe_pid(active_slot()) as u64; }
    let Some(record) = find_child(state, handle, false) else { return fail(state, ERROR_INVALID_HANDLE, 0); };
    if !can_query_process(state, record) { return fail(state, ERROR_ACCESS_DENIED, 0); }
    pe_pid(state.children[record].slot) as u64
}

fn query_process_exit(process: usize, state: &mut State, handle: u64, output: u64) -> u64 {
    let code = if handle == CURRENT_PROCESS_HANDLE {
        STILL_ACTIVE
    } else {
        let Some(record) = find_child(state, handle, false) else { return fail(state, ERROR_INVALID_HANDLE, 0); };
        if !can_query_process(state, record) { return fail(state, ERROR_ACCESS_DENIED, 0); }
        state.children[record].process_exit.unwrap_or(STILL_ACTIVE)
    };
    if !copy_to_user(process, output, &code.to_le_bytes()) { return fail(state, ERROR_NOACCESS, 0); }
    1
}

// Use the dispatcher-recorded exception code if it has one. Raw
// firmware faults which never entered Win32 dispatch use the kernel's
// vector-to-status mapping instead.
pub fn unhandled_exit_code() -> u32 {
    let code = state().dispatch[caller()].code;
    if code != 0 { code } else { 0xc000_0144 }
}
