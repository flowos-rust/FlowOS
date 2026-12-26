// File byte locks for synchronous FLOWDATA handles. The table is shared
// across both PE processes, but owners include the process and generated
// handle, not just the file slot. All access is under the single-CPU lock.
const FILE_LOCK_SLOTS: usize = 32;
const ERROR_LOCK_VIOLATION: u32 = 33;
const ERROR_NOT_LOCKED: u32 = 158;
const LOCKFILE_FAIL_IMMEDIATELY: u32 = 1;
const LOCKFILE_EXCLUSIVE_LOCK: u32 = 2;

#[derive(Clone, Copy)]
struct ByteLock {
    key: storage::FileRangeId,
    process: usize,
    handle: u64,
    start: u64,
    end: u64,
    exclusive: bool,
}
static mut FILE_LOCKS: [Option<ByteLock>; FILE_LOCK_SLOTS] = [None; FILE_LOCK_SLOTS];
fn file_locks() -> &'static mut [Option<ByteLock>; FILE_LOCK_SLOTS] {
    unsafe { &mut *ptr::addr_of_mut!(FILE_LOCKS) }
}

fn release_file_locks(process: usize, handle: Option<u64>) {
    for entry in file_locks() {
        if entry.is_some_and(|lock| lock.process == process && handle.is_none_or(|h| h == lock.handle)) {
            *entry = None;
        }
    }
}

fn file_range_conflict(process: usize, handle: u64, path: &[u8], start: u64, length: u64, write: bool) -> bool {
    if length == 0 || file_locks().iter().all(Option::is_none) { return false; }
    let Some(key) = storage::file_range_id(path) else { return false; };
    let end = start.saturating_add(length);
    file_locks().iter().flatten().any(|lock| {
        lock.key == key && start < lock.end && lock.start < end
            && if lock.exclusive {
                lock.process != process || lock.handle != handle
            } else {
                write
            }
    })
}

fn file_byte_lock(process: usize, state: &mut State, a: &[u64; 12], unlock: bool) -> u64 {
    let Some(slot) = find_file(state, a[0]) else { return fail(state, ERROR_INVALID_HANDLE, 0); };
    let file = &state.files[slot];
    if file.drive != DRIVE_C || file.overlapped {
        // Asynchronous locking needs a real queued request type, not
        // a synchronous return pretending to have notified an event.
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    let (flags, reserved, low, high, ptr) = if unlock {
        (0, a[1] as u32, a[2] as u32, a[3] as u32, a[4])
    } else {
        (a[1] as u32, a[2] as u32, a[3] as u32, a[4] as u32, a[5])
    };
    let length = (u64::from(high) << 32) | u64::from(low);
    if reserved != 0 || flags & !(LOCKFILE_FAIL_IMMEDIATELY | LOCKFILE_EXCLUSIVE_LOCK) != 0 || length == 0 {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let mut raw = [0; OVERLAPPED_BYTES as usize];
    if !copy_from_user(process, ptr, &mut raw) || !user_write_range(process, ptr, raw.len()) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let start = u64::from_le_bytes(raw[16..24].try_into().unwrap());
    let Some(end) = start.checked_add(length) else { return fail(state, ERROR_INVALID_PARAMETER, 0); };
    let Some(key) = storage::file_range_id(&file.path[..file.path_len]) else {
        return fail(state, ERROR_ACCESS_DENIED, 0);
    };
    let h_event = u64::from_le_bytes(raw[24..32].try_into().unwrap());
    let event = if h_event == 0 { None } else {
        let Some(index) = sync_object_of(state, h_event) else { return fail(state, ERROR_INVALID_HANDLE, 0); };
        if sync_table()[index].kind != SYNC_EVENT { return fail(state, ERROR_INVALID_HANDLE, 0); }
        Some(index)
    };
    let table = file_locks();
    let own = |lock: &ByteLock| lock.process == process && lock.handle == a[0];
    if unlock {
        // Unlock requires the exact originally granted range. If an
        // exclusive and shared lock coexist on it, release exclusive first.
        let Some(index) = table.iter().enumerate().filter_map(|(i, item)| {
            let lock = item.as_ref()?;
            (lock.key == key && own(lock) && lock.start == start && lock.end == end).then_some((i, lock.exclusive))
        }).max_by_key(|&(_, exclusive)| exclusive).map(|(i, _)| i) else {
            return fail(state, ERROR_NOT_LOCKED, 0);
        };
        table[index] = None;
    } else {
        let exclusive = flags & LOCKFILE_EXCLUSIVE_LOCK != 0;
        if table.iter().flatten().any(|lock| {
            lock.key == key && start < lock.end && lock.start < end
                && (exclusive || (lock.exclusive && !own(lock)))
        }) {
            return if flags & LOCKFILE_FAIL_IMMEDIATELY != 0 {
                fail(state, ERROR_LOCK_VIOLATION, 0)
            } else {
                RING3_WAIT
            };
        }
        let Some(entry) = table.iter_mut().find(|item| item.is_none()) else {
            return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
        };
        *entry = Some(ByteLock { key, process, handle: a[0], start, end, exclusive });
    }
    // The result and event are for the real, already-applied operation.
    let _ = copy_to_user(process, ptr, &[0; 16]);
    if let Some(index) = event { sync_table()[index].signalled = true; }
    1
}
