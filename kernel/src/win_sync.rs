// ---- synchronisation objects ----------------------------------------------
//
// Real, bounded Win32 synchronisation for the two running programs:
// mutexes (recursive, with abandoned-owner reporting), manual- and
// auto-reset events, counting semaphores, critical sections and
// WaitForMultipleObjects over thread and synchronisation handles.
// Named objects live in one system table, so the same name in the
// other program is the same object; unnamed objects are reachable
// only through the creating program's handles.  Bounds are stated,
// never faked: 32 objects system-wide, 32 open sync handles and 16
// critical sections per program, names at most 63 ASCII characters,
// no security attributes.  Waiting never blocks in the kernel: the
// compatibility stub yields in ring 3 and repeats the call, exactly
// as Sleep and the old thread wait already did, so a waiting thread
// cannot stall the desktop or its siblings.  Acquisition itself is
// atomic here because a system call runs through an interrupt gate
// on one CPU.

const SYNC_OBJECTS: usize = 32;
const SYNC_HANDLES: usize = 32;
const CRITICAL_SECTIONS: usize = 16;
const SYNC_MUTEX: u8 = 1;
const SYNC_EVENT: u8 = 2;
const SYNC_SEMAPHORE: u8 = 3;
const WAIT_ABANDONED: u64 = 0x80;

#[derive(Clone, Copy)]
struct SyncObject {
    used: bool,
    kind: u8,
    refs: u32,
    name: [u8; 64],
    name_len: usize,
    // Mutex: owner identity (slot * 16 + caller + 1), recursion,
    // abandoned flag.  Event: signalled/manual.  Semaphore:
    // count/maximum.
    owner: u32,
    recursion: u32,
    abandoned: bool,
    signalled: bool,
    manual: bool,
    count: i32,
    maximum: i32,
}
const NO_SYNC_OBJECT: SyncObject = SyncObject {
    used: false, kind: 0, refs: 0, name: [0; 64], name_len: 0,
    owner: 0, recursion: 0, abandoned: false, signalled: false,
    manual: false, count: 0, maximum: 0,
};
static mut SYNC_TABLE: [SyncObject; SYNC_OBJECTS] =
    [NO_SYNC_OBJECT; SYNC_OBJECTS];

#[derive(Clone, Copy)]
struct SyncHandle {
    used: bool,
    generation: u32,
    object: usize,
}
const NO_SYNC_HANDLE: SyncHandle =
    SyncHandle { used: false, generation: 0, object: 0 };

#[derive(Clone, Copy)]
struct CriticalSection {
    used: bool,
    address: u64,
    owner: u32,
    recursion: u32,
    spin: u32,
}
const NO_CRITICAL: CriticalSection = CriticalSection {
    used: false, address: 0, owner: 0, recursion: 0, spin: 0,
};

fn sync_table() -> &'static mut [SyncObject; SYNC_OBJECTS] {
    unsafe { &mut *ptr::addr_of_mut!(SYNC_TABLE) }
}

fn sync_identity() -> u32 {
    (active_slot() as u32) * 16 + caller() as u32 + 1
}

fn sync_handle_value(slot: usize, generation: u32) -> u64 {
    0x5000_0000 + ((generation as u64 & 0xffff) << 8) + (slot as u64 + 1) * 4
}

fn find_sync_handle(state: &State, handle: u64) -> Option<usize> {
    state.sync_handles.iter().enumerate().position(|(i, h)| {
        h.used && sync_handle_value(i, h.generation) == handle
    })
}

fn sync_object_of(state: &State, handle: u64) -> Option<usize> {
    let slot = find_sync_handle(state, handle)?;
    let object = state.sync_handles[slot].object;
    sync_table()[object].used.then_some(object)
}

fn sync_name(process: usize, at: u64, wide: bool)
    -> Result<Option<([u8; 64], usize)>, u32>
{
    if at == 0 {
        return Ok(None);
    }
    let mut out = [0u8; 64];
    let n = if wide {
        wide_path(process, at, &mut out)?
    } else {
        // One bounded ASCII string from the caller's own region.
        let (_, hi, _) = *regions(process)
            .iter()
            .find(|(lo, hi, _)| at >= *lo && at < *hi)
            .ok_or(ERROR_NOACCESS)?;
        let scan = ((hi - at) as usize).min(64);
        let mut bytes = [0u8; 64];
        if scan == 0 || !copy_from_user(process, at, &mut bytes[..scan]) {
            return Err(ERROR_NOACCESS);
        }
        let Some(n) = bytes[..scan].iter().position(|&b| b == 0) else {
            return Err(if scan == 64 {
                ERROR_INVALID_NAME
            } else {
                ERROR_NOACCESS
            });
        };
        if n == 0 || bytes[..n].iter().any(|&b| !(0x20..0x7f).contains(&b)) {
            return Err(ERROR_INVALID_NAME);
        }
        out[..n].copy_from_slice(&bytes[..n]);
        n
    };
    for b in &mut out[..n] {
        *b = b.to_ascii_uppercase();
    }
    Ok(Some((out, n)))
}

fn sync_create(
    process: usize,
    state: &mut State,
    kind: u8,
    name_at: u64,
    wide: bool,
    initial_owner: bool,
    manual: bool,
    signalled: bool,
    count: i32,
    maximum: i32,
) -> u64 {
    let name = match sync_name(process, name_at, wide) {
        Ok(name) => name,
        Err(error) => return fail(state, error, 0),
    };
    let Some(handle_slot) =
        state.sync_handles.iter().position(|h| !h.used)
    else {
        return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
    };
    let table = sync_table();
    let existing = name.as_ref().and_then(|(bytes, n)| {
        table.iter().position(|o| {
            o.used && o.name_len == *n && &o.name[..*n] == &bytes[..*n]
        })
    });
    let (object, existed) = match existing {
        Some(object) => {
            if table[object].kind != kind {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            }
            table[object].refs += 1;
            (object, true)
        }
        None => {
            let Some(object) = table.iter().position(|o| !o.used)
            else {
                return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
            };
            let mut fresh = NO_SYNC_OBJECT;
            fresh.used = true;
            fresh.kind = kind;
            fresh.refs = 1;
            if let Some((bytes, n)) = name {
                fresh.name = bytes;
                fresh.name_len = n;
            }
            fresh.manual = manual;
            fresh.signalled = signalled;
            fresh.count = count;
            fresh.maximum = maximum;
            if kind == SYNC_MUTEX && initial_owner {
                fresh.owner = sync_identity();
                fresh.recursion = 1;
            }
            table[object] = fresh;
            (object, false)
        }
    };
    let generation = state.next_generation;
    state.next_generation =
        state.next_generation.wrapping_add(1).max(1);
    state.sync_handles[handle_slot] =
        SyncHandle { used: true, generation, object };
    state.last_error = if existed { ERROR_ALREADY_EXISTS } else { 0 };
    sync_handle_value(handle_slot, generation)
}

fn sync_close_handle(state: &mut State, handle: u64) -> bool {
    let Some(slot) = find_sync_handle(state, handle) else {
        return false;
    };
    let object = state.sync_handles[slot].object;
    state.sync_handles[slot] = NO_SYNC_HANDLE;
    let table = sync_table();
    if table[object].used {
        table[object].refs = table[object].refs.saturating_sub(1);
        if table[object].refs == 0 {
            table[object] = NO_SYNC_OBJECT;
        }
    }
    true
}

/// A program ended: its sync handles close, and any mutex one of
/// its threads still owned becomes abandoned for the next waiter,
/// exactly the state Windows reports as WAIT_ABANDONED.
fn sync_reset_process(slot: usize) {
    // The state being reset is the active one (reset sets it).
    let state = state();
    for i in 0..SYNC_HANDLES {
        if state.sync_handles[i].used {
            let handle =
                sync_handle_value(i, state.sync_handles[i].generation);
            sync_close_handle(state, handle);
        }
    }
    state.criticals = [NO_CRITICAL; CRITICAL_SECTIONS];
    for object in sync_table().iter_mut() {
        if object.used && object.kind == SYNC_MUTEX
            && object.owner != 0
            && (object.owner - 1) / 16 == slot as u32
        {
            object.owner = 0;
            object.recursion = 0;
            object.abandoned = true;
        }
    }
}

/// One thread of this program exited while holding mutexes: they
/// are abandoned, not silently released as if it had let go.
fn sync_thread_exited(caller_index: usize) {
    let identity = (active_slot() as u32) * 16 + caller_index as u32 + 1;
    for object in sync_table().iter_mut() {
        if object.used && object.kind == SYNC_MUTEX
            && object.owner == identity
        {
            object.owner = 0;
            object.recursion = 0;
            object.abandoned = true;
        }
    }
    let state = state();
    for section in state.criticals.iter_mut() {
        if section.used && section.owner == identity {
            // A critical section has no abandoned state to report;
            // freeing it is the only way the program's survivors
            // can ever enter, and the README says so.
            section.owner = 0;
            section.recursion = 0;
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum WaitTarget {
    Thread(usize),
    Child(usize, bool),
    File(usize),
    Sync(usize),
    /// A change-notification watch (win_files.rs).
    Change(usize),
}

fn wait_target(state: &State, handle: u64) -> Result<WaitTarget, u32> {
    if let Some(slot) = find_thread(state, handle) {
        return Ok(WaitTarget::Thread(slot));
    }
    for thread in [false, true] {
        if let Some(record) = find_child(state, handle, thread) {
            if !thread && state.children[record].process_access & PROCESS_SYNCHRONIZE == 0 {
                return Err(ERROR_ACCESS_DENIED);
            }
            return Ok(WaitTarget::Child(record, thread));
        }
    }
    if let Some(slot) = find_watch(state, handle) {
        return Ok(WaitTarget::Change(slot));
    }
    if let Some(slot) = find_file(state, handle).filter(|&slot| state.files[slot].overlapped) {
        return Ok(WaitTarget::File(slot));
    }
    sync_object_of(state, handle).map(WaitTarget::Sync).ok_or(ERROR_INVALID_HANDLE)
}

/// Would acquiring this target succeed right now, given the
/// simulated consumption of earlier duplicates in a wait-all?
fn wait_ready(
    state: &State,
    target: WaitTarget,
    simulated: &[(usize, i32, bool)],
) -> bool {
    match target {
        WaitTarget::Thread(slot) => !state.threads[slot].running,
        WaitTarget::Child(record, thread) => {
            let child = state.children[record];
            (if thread { child.thread_exit } else { child.process_exit }).is_some()
        }

        WaitTarget::File(slot) => state.files[slot].io_signalled,
        WaitTarget::Change(slot) => {
            let watch = &state.watches[slot];
            watch.used
                && storage::changed_since(
                    watch.seen,
                    &watch.path[..watch.path_len],
                )
        }
        WaitTarget::Sync(object) => {
            let o = sync_table()[object];
            match o.kind {
                SYNC_MUTEX => {
                    o.owner == 0 || o.owner == sync_identity()
                }
                SYNC_EVENT => {
                    let consumed = simulated.iter().any(|&(at, _, used)| {
                        at == object && used
                    });
                    o.signalled && (o.manual || !consumed)
                }
                SYNC_SEMAPHORE => {
                    let taken: i32 = simulated
                        .iter()
                        .filter(|&&(at, _, _)| at == object)
                        .map(|&(_, n, _)| n)
                        .sum();
                    o.count - taken > 0
                }
                _ => false,
            }
        }
    }
}

/// Acquire one ready target.  Returns true when a mutex was
/// abandoned by its previous owner.
fn wait_acquire(target: WaitTarget) -> bool {
    if let WaitTarget::Change(slot) = target {
        // Consumed: the next change needs a new generation.
        // FindNextChangeNotification re-arms the same way.
        state().watches[slot].seen = storage::change_generation();
        return false;
    }
    let WaitTarget::Sync(object) = target else {
        return false;
    };
    let table = sync_table();
    let o = &mut table[object];
    match o.kind {
        SYNC_MUTEX => {
            let abandoned = o.abandoned && o.owner == 0;
            o.owner = sync_identity();
            o.recursion += 1;
            o.abandoned = false;
            abandoned
        }
        SYNC_EVENT => {
            if !o.manual {
                o.signalled = false;
            }
            false
        }
        SYNC_SEMAPHORE => {
            o.count -= 1;
            false
        }
        _ => false,
    }
}

fn same_object_wait(wait: WaitState, kind: u8, handles: &[u64], wait_all: bool, timeout: u32) -> bool {
    wait.active && wait.kind == kind && wait.timeout == timeout && wait.wait_all == wait_all
        && wait.handle_count == handles.len() && &wait.handles[..handles.len()] == handles
}

fn wait_deadline(
    state: &mut State,
    kind: u8,
    handles: &[u64],
    wait_all: bool,
    timeout: u32,
) -> Option<u64> {
    // None: keep waiting (the stub yields and repeats).  Some:
    // the final answer -- WAIT_TIMEOUT.
    let me = caller();
    if timeout == 0 {
        state.waits[me] = NO_WAIT;
        state.last_error = 0;
        return Some(WAIT_TIMEOUT);
    }
    let now = TICKS.load(Ordering::SeqCst);
    let wait = state.waits[me];
    let same = same_object_wait(wait, kind, handles, wait_all, timeout);
    if !same {
        let mut stored = [0u64; 16];
        stored[..handles.len()].copy_from_slice(handles);
        state.waits[me] = WaitState {
            active: true,
            kind,
            handle: handles.first().copied().unwrap_or(0),
            handles: stored,
            handle_count: handles.len(),
            wait_all,
            timeout,
            deadline: now + ticks_for(timeout).max(1),
            infinite: timeout == INFINITE,
            ..NO_WAIT
        };
        return None;
    }
    if !wait.infinite && now >= wait.deadline {
        state.waits[me] = NO_WAIT;
        state.last_error = 0;
        return Some(WAIT_TIMEOUT);
    }
    None
}

fn wait_for_objects(
    state: &mut State,
    handles: &[u64],
    wait_all: bool,
    timeout: u32,
) -> u64 {
    let me = caller();
    let mut targets = [WaitTarget::Thread(0); 16];
    for (i, &handle) in handles.iter().enumerate() {
        match wait_target(state, handle) {
            Ok(target) => targets[i] = target,
            Err(error) => {
                state.waits[me] = NO_WAIT;
                return fail(state, error, WAIT_FAILED);
            }
        }
    }
    let targets = &targets[..handles.len()];
    let was_waiting = same_object_wait(state.waits[me], 3, handles, wait_all, timeout);
    if wait_all {
        let mut simulated = [(usize::MAX, 0i32, false); 16];
        let mut ready = true;
        for (i, &target) in targets.iter().enumerate() {
            if !wait_ready(state, target, &simulated[..i]) {
                ready = false;
                break;
            }
            simulated[i] = match target {
                WaitTarget::Sync(object) => (object, 1, true),
                WaitTarget::Thread(_) | WaitTarget::Child(..) | WaitTarget::Change(_) | WaitTarget::File(_) => {
                    (usize::MAX, 0, false)
                }
            };
        }
        if ready {
            let mut abandoned = false;
            for &target in targets {
                abandoned |= wait_acquire(target);
            }
            if was_waiting { tasks::object_wait_completed(); }
            state.waits[me] = NO_WAIT;
            state.last_error = 0;
            return if abandoned { WAIT_ABANDONED } else { 0 };
        }
    } else {
        for (i, &target) in targets.iter().enumerate() {
            if wait_ready(state, target, &[]) {
                let abandoned = wait_acquire(target);
                if was_waiting { tasks::object_wait_completed(); }
                state.waits[me] = NO_WAIT;
                state.last_error = 0;
                return i as u64
                    + if abandoned { WAIT_ABANDONED } else { 0 };
            }
        }
    }
    match wait_deadline(state, 3, handles, wait_all, timeout) {
        Some(answer) => answer,
        None => RING3_WAIT,
    }
}

const WAIT_ADDRESS: u8 = 4;
const ERROR_TIMEOUT: u32 = 1460;

fn wait_on_address(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let me = caller();
    let wait = state.waits[me];
    let timeout = a[3] as u32;
    let now = TICKS.load(Ordering::SeqCst);
    if wait.active && wait.kind == WAIT_ADDRESS && wait.timeout == timeout
        && wait.handles[..3] == a[..3]
    {
        if wait.address_signaled {
            state.waits[me] = NO_WAIT;
            return 1;
        }
        if !wait.infinite && now >= wait.deadline {
            state.waits[me] = NO_WAIT;
            return fail(state, ERROR_TIMEOUT, 0);
        }
        return RING3_WAIT;
    }

    state.waits[me] = NO_WAIT;
    if !matches!(a[2], 1 | 2 | 4 | 8) {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let size = a[2] as usize;
    let mut actual = [0u8; 8];
    let mut expected = [0u8; 8];
    if !copy_from_user(process, a[0], &mut actual[..size])
        || !copy_from_user(process, a[1], &mut expected[..size])
    {
        return fail(state, ERROR_NOACCESS, 0);
    }
    if actual != expected {
        return 1;
    }
    if timeout == 0 {
        return fail(state, ERROR_TIMEOUT, 0);
    }
    let order = state.next_address_wait_order;
    state.next_address_wait_order = order.wrapping_add(1);
    let mut args = [0u64; 16];
    args[..3].copy_from_slice(&a[..3]);
    state.waits[me] = WaitState {
        active: true,
        kind: WAIT_ADDRESS,
        handles: args,
        timeout,
        deadline: now.saturating_add(ticks_for(timeout)),
        infinite: timeout == INFINITE,
        address_wait_order: order,
        ..NO_WAIT
    };
    RING3_WAIT
}

fn wake_by_address(state: &mut State, address: u64, all: bool) {
    // This state belongs to one process. A numeric address in another
    // process is unrelated; do not dereference the wake argument.
    let now = TICKS.load(Ordering::SeqCst);
    let eligible = |w: &WaitState| w.active && w.kind == WAIT_ADDRESS
        && w.handles[0] == address && !w.address_signaled
        && (w.infinite || now < w.deadline);
    if all {
        for wait in &mut state.waits {
            if eligible(wait) { wait.address_signaled = true; }
        }
    } else {
        let next = state.next_address_wait_order;
        if let Some(wait) = state.waits.iter_mut().filter(|w| eligible(w))
            .max_by_key(|w| next.wrapping_sub(w.address_wait_order))
        {
            wait.address_signaled = true;
        }
    }
}

fn sync_call(process: usize, state: &mut State, operation: u64,
             a: &[u64; 12]) -> u64 {
    match operation {
        879 => wait_on_address(process, state, a),
        880 | 881 => {
            wake_by_address(state, a[0], operation == 881);
            0 // Win32 void
        }
        379 | 380 => {
            // CreateMutexA/W(security, initial owner, name)
            if a[0] != 0 {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            sync_create(process, state, SYNC_MUTEX, a[2],
                        operation == 380, a[1] as u32 != 0,
                        false, false, 0, 0)
        }
        381 => {
            // ReleaseMutex
            let Some(object) = sync_object_of(state, a[0]) else {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            };
            let table = sync_table();
            let o = &mut table[object];
            if o.kind != SYNC_MUTEX || o.owner != sync_identity() {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            }
            o.recursion -= 1;
            if o.recursion == 0 {
                o.owner = 0;
            }
            state.last_error = 0;
            1
        }
        382 | 383 => {
            // CreateEventA/W(security, manual, initial, name)
            if a[0] != 0 {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            sync_create(process, state, SYNC_EVENT, a[3],
                        operation == 383, false,
                        a[1] as u32 != 0, a[2] as u32 != 0, 0, 0)
        }
        384 | 385 => {
            // SetEvent / ResetEvent
            let Some(object) = sync_object_of(state, a[0]) else {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            };
            let table = sync_table();
            if table[object].kind != SYNC_EVENT {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            }
            table[object].signalled = operation == 384;
            state.last_error = 0;
            1
        }
        386 | 387 => {
            // CreateSemaphoreA/W(security, initial, maximum, name)
            if a[0] != 0 {
                return fail(state, ERROR_NOT_SUPPORTED, 0);
            }
            let initial = a[1] as u32 as i32;
            let maximum = a[2] as u32 as i32;
            if maximum <= 0 || initial < 0 || initial > maximum {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            sync_create(process, state, SYNC_SEMAPHORE, a[3],
                        operation == 387, false, false, false,
                        initial, maximum)
        }
        388 => {
            // ReleaseSemaphore(handle, count, previous)
            let Some(object) = sync_object_of(state, a[0]) else {
                return fail(state, ERROR_INVALID_HANDLE, 0);
            };
            let release = a[1] as u32 as i32;
            if release <= 0 || !dword_ok(process, a[2]) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let table = sync_table();
            let o = &mut table[object];
            if o.kind != SYNC_SEMAPHORE
                || o.count.checked_add(release)
                    .is_none_or(|n| n > o.maximum)
            {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let previous = o.count;
            o.count += release;
            put_dword(process, a[2], previous as u32);
            state.last_error = 0;
            1
        }
        389 => {
            // WaitForMultipleObjects(count, handles, wait all,
            // timeout): at most sixteen, as documented.
            let count = a[0] as u32 as usize;
            if count == 0 || count > 16 {
                return fail(state, ERROR_INVALID_PARAMETER, WAIT_FAILED);
            }
            let mut raw = [0u8; 16 * 8];
            if !copy_from_user(process, a[1], &mut raw[..count * 8]) {
                return fail(state, ERROR_NOACCESS, WAIT_FAILED);
            }
            let mut handles = [0u64; 16];
            for i in 0..count {
                handles[i] = u64::from_le_bytes(
                    raw[i * 8..i * 8 + 8].try_into().unwrap());
            }
            wait_for_objects(state, &handles[..count],
                             a[2] as u32 != 0, a[3] as u32)
        }
        390 | 395 => {
            // InitializeCriticalSection / ...AndSpinCount.  The
            // section object is the program's own 40-byte struct;
            // Flow keeps the real state in its table keyed by that
            // address and zeroes the struct, so nothing stale in
            // it can be mistaken for state.
            let address = a[0];
            let writable = address % 8 == 0
                && address.checked_add(40).is_some_and(|end| {
                    regions(process).iter().any(|(lo, hi, w)| {
                        *w && address >= *lo && end <= *hi
                    })
                });
            if !writable {
                if operation == 395 {
                    return fail(state, ERROR_NOACCESS, 0);
                }
                state.last_error = ERROR_NOACCESS;
                return 0;
            }
            if let Some(section) = state.criticals.iter_mut()
                .find(|s| s.used && s.address == address)
            {
                section.owner = 0;
                section.recursion = 0;
                section.spin = a[1] as u32;
            } else if let Some(section) = state.criticals.iter_mut()
                .find(|s| !s.used)
            {
                *section = CriticalSection {
                    used: true, address, owner: 0, recursion: 0,
                    spin: a[1] as u32,
                };
            } else {
                return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
            }
            copy_to_user(process, address, &[0u8; 40]);
            state.last_error = 0;
            1
        }
        391 | 392 | 393 | 394 => {
            // Enter / Leave / TryEnter / Delete critical section.
            let address = a[0];
            let Some(at) = state.criticals.iter().position(|s| {
                s.used && s.address == address
            }) else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            let identity = sync_identity();
            match operation {
                391 => {
                    let section = &mut state.criticals[at];
                    if section.owner == 0 || section.owner == identity {
                        section.owner = identity;
                        section.recursion += 1;
                        state.last_error = 0;
                        0
                    } else {
                        // Yield in ring 3 and repeat, like a wait.
                        RING3_WAIT
                    }
                }
                392 => {
                    let section = &mut state.criticals[at];
                    if section.owner != identity
                        || section.recursion == 0
                    {
                        return fail(state, ERROR_INVALID_PARAMETER, 0);
                    }
                    section.recursion -= 1;
                    if section.recursion == 0 {
                        section.owner = 0;
                    }
                    state.last_error = 0;
                    0
                }
                393 => {
                    let section = &mut state.criticals[at];
                    if section.owner == 0 || section.owner == identity {
                        section.owner = identity;
                        section.recursion += 1;
                        state.last_error = 0;
                        1
                    } else {
                        0
                    }
                }
                _ => {
                    state.criticals[at] = NO_CRITICAL;
                    state.last_error = 0;
                    0
                }
            }
        }
        _ => fail(state, ERROR_NOT_SUPPORTED, 0),
    }
}
