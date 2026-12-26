// A bounded FIFO of user APCs per thread, for alertable waits.
// Targets are handles from this process or the current-thread pseudo-handle.
// The syscall only dequeues checked guest addresses. Only the ring-3
// trampoline invokes callbacks, on the waiting thread's own user stack.
const APC_SLOTS: usize = 8;
const WAIT_IO_COMPLETION: u64 = 0xc0;
const RING3_APC: u64 = 0x4150_4346; // internal, never exposed by the Win32 stub

#[derive(Clone, Copy)]
struct UserApc {
    callback: u64,
    args: [u64; 3],
    io: bool,
}

#[derive(Clone, Copy)]
struct ApcQueue {
    values: [UserApc; APC_SLOTS],
    head: usize,
    len: usize,
    // A pending ReadFileEx has pre-reserved its terminal callback slot.
    io_reserved: usize,
}
const NO_APCS: ApcQueue = ApcQueue {
    values: [UserApc { callback: 0, args: [0; 3], io: false }; APC_SLOTS],
    head: 0, len: 0, io_reserved: 0,
};

impl ApcQueue {
    pub(super) fn full(&self) -> bool { self.len + self.io_reserved == APC_SLOTS }

    fn push(&mut self, item: UserApc) {
        self.values[(self.head + self.len) % APC_SLOTS] = item;
        self.len += 1;
    }
}

fn pending_completion_overlap(state: &State, at: u64, size: u64) -> bool {
    state.apcs.iter().any(|q| (0..q.len).any(|i| {
        let apc = q.values[(q.head + i) % APC_SLOTS];
        apc.io && io_ranges_overlap(at, size, apc.args[2], OVERLAPPED_BYTES)
    }))
}

fn queue_read_completion(state: &mut State, r: OverlappedRead) {
    let q = &mut state.apcs[r.issuer];
    q.io_reserved -= 1;
    q.push(UserApc {
        callback: r.completion,
        args: [u64::from(r.error), if r.error == 0 { r.transferred as u64 } else { 0 }, r.at],
        io: true,
    });
}

fn queue_user_apc(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let thread = if a[1] == u64::MAX - 1 {
        caller()
    } else {
        let Some(slot) = find_thread(state, a[1]) else {
            return fail(state, ERROR_INVALID_HANDLE, 0);
        };
        if !state.threads[slot].running {
            return fail(state, ERROR_GEN_FAILURE, 0);
        }
        slot + 1
    };
    if !pe_executable(process, a[0]) {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let queue = &mut state.apcs[thread];
    if queue.full() {
        return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
    }
    queue.push(UserApc { callback: a[0], args: [a[2], 0, 0], io: false });
    1
}

/// Drain one callback in the shared ring-3 alertable-wait trampoline.
/// A callback clears the current wait before entering guest code, so a
/// nested wait uses its own deadline and cannot inherit its caller's.
fn deliver_apc(process: usize, state: &mut State, args_at: u64) -> Option<u64> {
    let me = caller();
    let queue = &mut state.apcs[me];
    if queue.len != 0 {
        let item = queue.values[queue.head];
        let mut raw = [0u8; 32];
        raw[..8].copy_from_slice(&item.callback.to_le_bytes());
        for (field, arg) in raw[8..].chunks_exact_mut(8).zip(item.args) {
            field.copy_from_slice(&arg.to_le_bytes());
        }
        // This is inside the already-checked 128-byte syscall argument
        // area. Prove it is also writable before removing the entry.
        if !copy_to_user(process, args_at + 32, &raw) {
            state.waits[me] = NO_WAIT;
            return Some(fail(state, ERROR_NOACCESS, WAIT_FAILED));
        }
        queue.head = (queue.head + 1) % APC_SLOTS;
        queue.len -= 1;
        state.waits[me] = NO_WAIT;
        return Some(RING3_APC);
    }
    None
}

fn wait_for_single_object_ex(process: usize, state: &mut State, args_at: u64, a: &[u64; 12]) -> u64 {
    if a[2] as u32 == 0 {
        return wait_for_single_object(state, a);
    }
    let draining = a[3] != 0; // set by the trampoline after a callback
    if !draining {
        if let Err(error) = wait_target(state, a[0]) {
            state.waits[caller()] = NO_WAIT;
            return fail(state, error, WAIT_FAILED);
        }
    }
    if let Some(result) = deliver_apc(process, state, args_at) { return result; }
    if draining { WAIT_IO_COMPLETION } else { wait_for_single_object(state, a) }
}

fn sleep_ex(process: usize, state: &mut State, args_at: u64, a: &[u64; 12]) -> u64 {
    if a[1] as u32 != 0 {
        if let Some(result) = deliver_apc(process, state, args_at) { return result; }
        if a[3] != 0 { return WAIT_IO_COMPLETION; }
    }
    // Same real PIT deadline, infinite wait and zero-time yield as Sleep.
    sleep(state, a)
}
