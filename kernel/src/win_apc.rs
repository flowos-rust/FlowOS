// A bounded FIFO of user APCs per thread, for WaitForSingleObjectEx.
// Targets are handles from this process or the current-thread pseudo-handle.
// The syscall only dequeues checked guest addresses. Only the ring-3
// trampoline invokes callbacks, on the waiting thread's own user stack.
const APC_SLOTS: usize = 8;
const WAIT_IO_COMPLETION: u64 = 0xc0;
const RING3_APC: u64 = 0x4150_4346; // internal, never exposed by the Win32 stub

#[derive(Clone, Copy)]
struct UserApc {
    callback: u64,
    param: u64,
}

#[derive(Clone, Copy)]
struct ApcQueue {
    values: [UserApc; APC_SLOTS],
    head: usize,
    len: usize,
}
const NO_APCS: ApcQueue = ApcQueue {
    values: [UserApc { callback: 0, param: 0 }; APC_SLOTS], head: 0, len: 0,
};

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
    if queue.len == APC_SLOTS {
        return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
    }
    queue.values[(queue.head + queue.len) % APC_SLOTS] = UserApc { callback: a[0], param: a[2] };
    queue.len += 1;
    1
}

fn wait_for_single_object_ex(process: usize, state: &mut State, args_at: u64, a: &[u64; 12]) -> u64 {
    if a[2] as u32 == 0 {
        return wait_for_single_object(state, a);
    }
    let me = caller();
    let draining = a[3] != 0; // set only by this API's trampoline after a callback
    if !draining {
        if let Err(error) = wait_target(state, a[0]) {
            state.waits[me] = NO_WAIT;
            return fail(state, error, WAIT_FAILED);
        }
    }
    let queue = &mut state.apcs[me];
    if queue.len != 0 {
        let item = queue.values[queue.head];
        let mut raw = [0u8; 16];
        raw[..8].copy_from_slice(&item.callback.to_le_bytes());
        raw[8..].copy_from_slice(&item.param.to_le_bytes());
        // This is inside the already-checked 128-byte syscall argument
        // area. Prove it is also writable before removing the entry.
        if !copy_to_user(process, args_at + 32, &raw) {
            state.waits[me] = NO_WAIT;
            return fail(state, ERROR_NOACCESS, WAIT_FAILED);
        }
        queue.head = (queue.head + 1) % APC_SLOTS;
        queue.len -= 1;
        state.waits[me] = NO_WAIT;
        return RING3_APC;
    }
    if draining { return WAIT_IO_COMPLETION; }
    wait_for_single_object(state, a)
}
