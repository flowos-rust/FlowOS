// Deferred ReadFile for a deliberately narrow FLOWDATA disk profile.
// Submission never reads the payload. The desktop services one chunk per
// tick, in the owning PE address space and under the same single-CPU lock
// as the synchronous storage APIs. The storage transport itself is polled.
const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
const MAX_OVERLAPPED_READ: usize = 64 * 1024;
// FAT read_at walks the chain up to the offset on each call. Bound that work
// as well as the transfer, particularly while interrupts are disabled.
const OVERLAPPED_READ_WINDOW: u64 = 1024 * 1024;
const IO_CHUNK: usize = 4096;
const IO_SLOTS: usize = 8;
const OVERLAPPED_BYTES: u64 = 32;
const ERROR_HANDLE_EOF: u32 = 38;
const ERROR_OPERATION_ABORTED: u32 = 995;
const ERROR_IO_INCOMPLETE: u32 = 996;
const ERROR_IO_PENDING: u32 = 997;
const ERROR_NOT_FOUND: u32 = 1168;
const IO_STATUS_PENDING: u64 = 0x103;
const FILE_SKIP_COMPLETION_PORT_ON_SUCCESS: u8 = 1;
const FILE_SKIP_SET_EVENT_ON_HANDLE: u8 = 2;

fn set_file_completion_modes(state: &mut State, handle: u64, flags: u8) -> u64 {
    let Some(slot) = find_file(state, handle) else {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    };
    if flags & !(FILE_SKIP_COMPLETION_PORT_ON_SUCCESS | FILE_SKIP_SET_EVENT_ON_HANDLE) != 0 {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    if !state.files[slot].overlapped || flags & FILE_SKIP_COMPLETION_PORT_ON_SUCCESS != 0 {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    // The accepted bit is sticky per open file, even after a call with 0.
    state.files[slot].io_skip_file_event |= flags & FILE_SKIP_SET_EVENT_ON_HANDLE != 0;
    1
}

#[derive(Clone, Copy)]
struct OverlappedRead {
    handle: u64, // zero is unused; otherwise the full generated file handle
    at: u64, // caller's OVERLAPPED address
    buffer: u64,
    offset: u64,
    wanted: usize,
    transferred: usize,
    error: u32, // ERROR_IO_PENDING or an actual terminal result
    event: Option<usize>, // pinned sync object until terminal completion
    issuer: usize,
    completion: u64, // nonzero for ReadFileEx; pinned APC capacity until completion
    order: u64,
}
const NO_OVERLAPPED_READ: OverlappedRead = OverlappedRead {
    handle: 0, at: 0, buffer: 0, offset: 0, wanted: 0, transferred: 0,
    error: 0, event: None, issuer: 0, completion: 0, order: 0,
};

fn io_ranges_overlap(a: u64, n: u64, b: u64, m: u64) -> bool {
    n != 0 && m != 0 && a < b.saturating_add(m) && b < a.saturating_add(n)
}

fn read_file_ex(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let callback = a[4];
    if !pe_executable(process, callback) { return fail(state, ERROR_INVALID_PARAMETER, 0); }
    let mut request = *a;
    request[4] = a[3]; // OVERLAPPED moves to the common ReadFile argument layout
    request[3] = 0; // ReadFileEx has no synchronous byte-count output
    submit_overlapped_read(process, state, &request, callback)
}

fn submit_overlapped_read(process: usize, state: &mut State, a: &[u64; 12], completion: u64) -> u64 {
    let Some(file) = find_file(state, a[0]) else {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    };
    if !state.files[file].overlapped {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    if a[4] == 0 {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let issuer = caller();
    if completion != 0 && state.apcs[issuer].full() {
        return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
    }
    let wanted = a[2] as u32 as usize;
    if wanted > MAX_OVERLAPPED_READ {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    let at = a[4];
    let mut raw = [0u8; OVERLAPPED_BYTES as usize];
    if !writable_ok(process, at, OVERLAPPED_BYTES)
        || !copy_from_user(process, at, &mut raw)
        || (wanted != 0 && !writable_ok(process, a[1], wanted as u64))
        || !dword_ok(process, a[3])
    {
        return fail(state, ERROR_NOACCESS, 0);
    }
    if io_ranges_overlap(at, OVERLAPPED_BYTES, a[1], wanted as u64)
        || (a[3] != 0 && io_ranges_overlap(at, OVERLAPPED_BYTES, a[3], 4))
        || pending_completion_overlap(state, at, OVERLAPPED_BYTES)
        || pending_completion_overlap(state, a[1], wanted as u64)
        || (a[3] != 0 && pending_completion_overlap(state, a[3], 4))
        || state.overlapped_reads.iter().any(|r| r.error == ERROR_IO_PENDING && (
            io_ranges_overlap(r.at, OVERLAPPED_BYTES, at, OVERLAPPED_BYTES)
                || io_ranges_overlap(r.at, OVERLAPPED_BYTES, a[1], wanted as u64)
                || io_ranges_overlap(r.buffer, r.wanted as u64, at, OVERLAPPED_BYTES)
                || io_ranges_overlap(r.buffer, r.wanted as u64, a[1], wanted as u64)
                || (a[3] != 0 && (io_ranges_overlap(r.at, OVERLAPPED_BYTES, a[3], 4)
                    || io_ranges_overlap(r.buffer, r.wanted as u64, a[3], 4)))
        ))
    {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let event_handle = u64::from_le_bytes(raw[24..32].try_into().unwrap());
    // ReadFileEx never interprets hEvent, even if nonzero or invalid.
    let event = if completion != 0 || event_handle == 0 {
        None
    } else {
        let Some(object) = sync_object_of(state, event_handle) else {
            return fail(state, ERROR_INVALID_HANDLE, 0);
        };
        let obj = sync_table()[object];
        if obj.kind != SYNC_EVENT || !obj.manual {
            return fail(state, ERROR_NOT_SUPPORTED, 0);
        }
        Some(object)
    };
    let Some(index) = state.overlapped_reads.iter().position(|r| r.at == at)
        .or_else(|| state.overlapped_reads.iter().position(|r| r.handle == 0))
        .or_else(|| state.overlapped_reads.iter().enumerate()
            .filter(|(_, r)| r.error != ERROR_IO_PENDING)
            .min_by_key(|(_, r)| r.order).map(|(i, _)| i))
    else {
        return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
    };
    raw[..8].copy_from_slice(&IO_STATUS_PENDING.to_le_bytes());
    raw[8..16].fill(0);
    if !put_dword(process, a[3], 0) || !copy_to_user(process, at, &raw[..16]) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    if let Some(object) = event {
        let obj = &mut sync_table()[object];
        obj.refs += 1;
        obj.signalled = false;
    }
    if completion != 0 {
        state.apcs[issuer].io_reserved += 1;
    } else {
        state.files[file].io_signalled = false;
    }
    state.next_io_order = state.next_io_order.saturating_add(1);
    state.overlapped_reads[index] = OverlappedRead {
        handle: a[0], at, buffer: a[1],
        offset: u64::from_le_bytes(raw[16..24].try_into().unwrap()),
        wanted, transferred: 0, error: ERROR_IO_PENDING, event,
        issuer, completion, order: state.next_io_order,
    };
    if completion == 0 { fail(state, ERROR_IO_PENDING, 0) } else { state.last_error = 0; 1 }
}

fn get_overlapped_result(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let Some(file) = find_file(state, a[0]) else {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    };
    if !writable_ok(process, a[2], 4) || !writable_ok(process, a[1], OVERLAPPED_BYTES) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    if io_ranges_overlap(a[1], OVERLAPPED_BYTES, a[2], 4) {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    // The supplied structure alone cannot establish completion: it may
    // have never been queued, or belong to another handle or process.
    let Some(r) = state.overlapped_reads.iter().find(|r| r.handle == a[0] && r.at == a[1]) else {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    };
    match r.error {
        ERROR_IO_PENDING if a[3] as u32 != 0 => {
            // With no explicit event, waiting requires the file event.
            // The caller opted out of that signal; refuse rather than hang.
            if r.completion != 0 || (r.event.is_none() && state.files[file].io_skip_file_event) {
                fail(state, ERROR_NOT_SUPPORTED, 0)
            } else {
                RING3_WAIT
            }
        },
        ERROR_IO_PENDING => fail(state, ERROR_IO_INCOMPLETE, 0),
        error => {
            let bytes = r.transferred as u32;
            if !put_dword(process, a[2], bytes) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            if error == 0 { 1 } else { fail(state, error, 0) }
        }
    }
}

fn release_io_event(event: Option<usize>, signal: bool) {
    if let Some(event) = event {
        let obj = &mut sync_table()[event];
        if signal { obj.signalled = true; }
        obj.refs -= 1;
        if obj.refs == 0 { *obj = NO_SYNC_OBJECT; }
    }
}

fn finish_overlapped_read(process: usize, state: &mut State, index: usize, error: u32) {
    let file = find_file(state, state.overlapped_reads[index].handle);
    let r = &mut state.overlapped_reads[index];
    let status: u64 = match error {
        0 => 0, // STATUS_SUCCESS
        ERROR_HANDLE_EOF => 0xc000_0011, // STATUS_END_OF_FILE
        ERROR_NOACCESS => 0xc000_0005, // STATUS_ACCESS_VIOLATION
        ERROR_OPERATION_ABORTED => 0xc000_0120, // STATUS_CANCELLED
        ERROR_LOCK_VIOLATION => 0xc000_0054, // STATUS_FILE_LOCK_CONFLICT
        ERROR_NOT_SUPPORTED => 0xc000_00bb, // STATUS_NOT_SUPPORTED
        _ => 0xc000_0185, // STATUS_IO_DEVICE_ERROR
    };
    let mut raw = [0u8; 16];
    raw[..8].copy_from_slice(&status.to_le_bytes());
    raw[8..].copy_from_slice(&(r.transferred as u64).to_le_bytes());
    r.error = if copy_to_user(process, r.at, &raw) { error } else { ERROR_NOACCESS };
    release_io_event(r.event.take(), true);
    let terminal = *r;
    if terminal.completion != 0 {
        queue_read_completion(state, terminal);
    } else if let Some(slot) = file {
        if !state.files[slot].io_skip_file_event { state.files[slot].io_signalled = true; }
    }
}

fn cancel_pending_reads(process: usize, state: &mut State, handle: u64, at: u64, issuer: Option<usize>) -> bool {
    let mut found = false;
    for index in 0..IO_SLOTS {
        let r = state.overlapped_reads[index];
        if r.handle == handle && r.error == ERROR_IO_PENDING
            && (at == 0 || at == r.at) && issuer.is_none_or(|thread| thread == r.issuer)
        {
            // The desktop worker and syscalls are serialized. No chunk
            // is still in flight. Preserve any bytes already delivered,
            // publish STATUS_CANCELLED, and use the selected completion path.
            finish_overlapped_read(process, state, index, ERROR_OPERATION_ABORTED);
            found = true;
        }
    }
    found
}

fn cancel_file_io(process: usize, state: &mut State, handle: u64, at: u64, issuer: Option<usize>) -> u64 {
    if find_file(state, handle).is_none() {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    }
    let found = cancel_pending_reads(process, state, handle, at, issuer);
    // CancelIo is a per-thread cancellation request even if that thread
    // has no pending I/O. CancelIoEx reports whether it found a request.
    if issuer.is_none() && !found { fail(state, ERROR_NOT_FOUND, 0) } else { 1 }
}

/// The request IOSB is an identity, not an input structure to dereference.
/// The separate output IOSB reports the cancellation, not the canceled read.
fn nt_cancel_io_file_ex(process: usize, state: &mut State, handle: u64, at: u64, out: u64) -> u64 {
    const STATUS_ACCESS_VIOLATION: u64 = 0xc000_0005;
    const STATUS_INVALID_HANDLE: u64 = 0xc000_0008;
    const STATUS_INVALID_PARAMETER: u64 = 0xc000_000d;
    const STATUS_NOT_FOUND: u64 = 0xc000_0225;
    const IOSB: u64 = 16;
    if !user_write_range(process, out, IOSB as usize) { return STATUS_ACCESS_VIOLATION; }
    if find_file(state, handle).is_none() && find_volume_handle(state, handle).is_none() {
        return STATUS_INVALID_HANDLE;
    }
    if (at != 0 && io_ranges_overlap(at, IOSB, out, IOSB))
        || pending_completion_overlap(state, out, IOSB)
        || state.overlapped_reads.iter().any(|r| r.error == ERROR_IO_PENDING
            && (io_ranges_overlap(r.at, OVERLAPPED_BYTES, out, IOSB)
                || io_ranges_overlap(r.buffer, r.wanted as u64, out, IOSB)))
    {
        return STATUS_INVALID_PARAMETER;
    }
    let status = if cancel_pending_reads(process, state, handle, at, None) { 0 } else { STATUS_NOT_FOUND };
    let mut result = [0u8; IOSB as usize];
    result[..8].copy_from_slice(&status.to_le_bytes());
    // The write range was checked before any cancellation. The requests
    // and all their guest ranges remain owned by this process in this call.
    let _ = copy_to_user(process, out, &result);
    status
}

fn close_overlapped_file(process: usize, state: &mut State, handle: u64) {
    for index in 0..IO_SLOTS {
        let r = state.overlapped_reads[index];
        if r.handle == handle {
            if r.error == ERROR_IO_PENDING {
                finish_overlapped_read(process, state, index, ERROR_OPERATION_ABORTED);
            }
            state.overlapped_reads[index] = NO_OVERLAPPED_READ;
        }
    }
}

fn cancel_overlapped_on_thread_exit(process: usize, state: &mut State, thread: usize) {
    for index in 0..IO_SLOTS {
        let r = state.overlapped_reads[index];
        if r.error == ERROR_IO_PENDING && r.issuer == thread {
            // thread_exited clears this thread's APC queue after marking
            // terminal I/O. No callback can survive in a reused thread slot.
            finish_overlapped_read(process, state, index, ERROR_OPERATION_ABORTED);
        }
    }
}

pub(super) fn poll_overlapped_reads(previous: usize) -> Option<usize> {
    // Called only on the desktop stack, with interrupts disabled. Rotate
    // across both processes and their requests; no PE can monopolize it.
    let states = unsafe { &mut *ptr::addr_of_mut!(STATES) };
    for distance in 1..=PE_SLOTS * IO_SLOTS {
        let turn = (previous + distance) % (PE_SLOTS * IO_SLOTS);
        let (slot, index) = (turn / IO_SLOTS, turn % IO_SLOTS);
        let state = &mut states[slot];
        if state.overlapped_reads[index].error != ERROR_IO_PENDING { continue; }
        with_pe_address_space(slot, |process| advance_overlapped_read(process, state, index));
        return Some(turn);
    }
    None
}

fn advance_overlapped_read(process: usize, state: &mut State, index: usize) {
    let handle = state.overlapped_reads[index].handle;
    let Some(file) = find_file(state, handle).map(|i| state.files[i]) else {
        finish_overlapped_read(process, state, index, ERROR_OPERATION_ABORTED);
        return;
    };
    let r = &mut state.overlapped_reads[index];
    let remaining = r.wanted - r.transferred;
    if remaining == 0 {
        finish_overlapped_read(process, state, index, 0);
        return;
    }
    let Some((false, size)) = drive_path_info(file.drive, &file.path[..file.path_len]) else {
        finish_overlapped_read(process, state, index, ERROR_GEN_FAILURE);
        return;
    };
    let start = r.offset.saturating_add(r.transferred as u64);
    if start >= size {
        let error = if r.transferred == 0 { ERROR_HANDLE_EOF } else { 0 };
        finish_overlapped_read(process, state, index, error);
        return;
    }
    if start.saturating_add((remaining as u64).min(size - start)) > OVERLAPPED_READ_WINDOW {
        finish_overlapped_read(process, state, index, ERROR_NOT_SUPPORTED);
        return;
    }
    let chunk = remaining.min(IO_CHUNK).min((size - start) as usize);
    let check_len = if r.transferred == 0 { (remaining as u64).min(size - start) } else { chunk as u64 };
    if file_range_conflict(process, r.handle, &file.path[..file.path_len], start, check_len, false) {
        finish_overlapped_read(process, state, index, ERROR_LOCK_VIOLATION);
        return;
    }
    let scratch = unsafe { &mut *ptr::addr_of_mut!(SCRATCH) };
    if storage::read_file_at(&file.path[..file.path_len], start as usize, &mut scratch[..chunk]) != Some(chunk) {
        finish_overlapped_read(process, state, index, ERROR_GEN_FAILURE);
        return;
    }
    if !copy_to_user(process, r.buffer + r.transferred as u64, &scratch[..chunk]) {
        finish_overlapped_read(process, state, index, ERROR_NOACCESS);
        return;
    }
    r.transferred += chunk;
    if r.transferred == r.wanted || start + chunk as u64 == size {
        finish_overlapped_read(process, state, index, 0);
    }
}
