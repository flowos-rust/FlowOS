// A metadata-only handle for the mounted FLOWDATA volume. It never
// grants raw disk I/O, a volume lock/dismount, or access to any device
// beyond the partition the kernel already mounted as C:.
const IOCTL_DISK_GET_LENGTH_INFO: u32 = 0x0007_405c;
const ERROR_INVALID_FUNCTION: u32 = 1;

fn find_volume_handle(state: &State, handle: u64) -> Option<usize> {
    if handle == 0 { return None; }
    state.volume_handles.iter().position(|&owned| owned == handle)
}

fn query_volume_length() -> Option<u64> {
    let info = storage::mounted()?;
    if !info.flowdata || info.partition_sectors == 0 { return None; }
    info.partition_sectors.checked_mul(512)
}

fn open_query_volume(state: &mut State, a: &[u64; 12]) -> u64 {
    if a[1] as u32 != 0x8000_0000 { // GENERIC_READ: required for this control code
        return fail(state, ERROR_ACCESS_DENIED, INVALID);
    }
    let share = a[2] as u32;
    if !matches!(share, 2 | 3) || a[3] != 0 || a[4] as u32 != 3
        || !matches!(a[5] as u32, 0 | 0x80) || a[6] != 0
    {
        return fail(state, ERROR_NOT_SUPPORTED, INVALID);
    }
    if query_volume_length().is_none() {
        return fail(state, ERROR_FILE_NOT_FOUND, INVALID);
    }
    let Some(slot) = state.volume_handles.iter().position(|&h| h == 0) else {
        return fail(state, ERROR_TOO_MANY_OPEN_FILES, INVALID);
    };
    let generation = state.next_generation;
    state.next_generation = generation.wrapping_add(1).max(1);
    let handle = 0x564f_4c00_0000_0000 + (u64::from(generation) << 8) + (slot as u64 + 1) * 4;
    state.volume_handles[slot] = handle;
    handle
}

fn device_io_control(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    if find_volume_handle(state, a[0]).is_none() {
        let error = if find_file(state, a[0]).is_some() || find_named_pipe(process, a[0]).is_some() {
            ERROR_INVALID_FUNCTION
        } else {
            ERROR_INVALID_HANDLE
        };
        return fail(state, error, 0);
    }
    if a[7] != 0 { return fail(state, ERROR_NOT_SUPPORTED, 0); }
    if a[1] as u32 != IOCTL_DISK_GET_LENGTH_INFO {
        return fail(state, ERROR_INVALID_FUNCTION, 0);
    }
    if a[2] != 0 || a[3] as u32 != 0 { return fail(state, ERROR_INVALID_PARAMETER, 0); }
    if (a[5] as u32) < 8 { return fail(state, ERROR_INSUFFICIENT_BUFFER, 0); }
    if a[6] == 0 || !dword_ok(process, a[6]) || !user_write_range(process, a[4], 8) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let Some(length) = query_volume_length() else { return fail(state, ERROR_FILE_NOT_FOUND, 0); };
    // All arguments are proved before any copy; interrupts are off.
    let _ = copy_to_user(process, a[4], &length.to_le_bytes());
    let _ = put_dword(process, a[6], 8);
    state.last_error = 0;
    1
}
