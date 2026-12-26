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

/// Synchronous GET_LENGTH_INFORMATION through the same metadata-only
/// capability as Win32 DeviceIoControl. No raw device dispatch is granted.
fn nt_device_io_control_file(process: usize, state: &State, a: &[u64; 12]) -> u64 {
    const STATUS_ACCESS_VIOLATION: u64 = 0xc000_0005;
    const STATUS_INVALID_HANDLE: u64 = 0xc000_0008;
    const STATUS_INVALID_PARAMETER: u64 = 0xc000_000d;
    const STATUS_INVALID_DEVICE_REQUEST: u64 = 0xc000_0010;
    const STATUS_BUFFER_TOO_SMALL: u64 = 0xc000_0023;
    const STATUS_DEVICE_NOT_READY: u64 = 0xc000_00a3;
    const STATUS_NOT_SUPPORTED: u64 = 0xc000_00bb;
    if find_volume_handle(state, a[0]).is_none() {
        return if find_file(state, a[0]).is_some() || find_named_pipe(process, a[0]).is_some() {
            STATUS_INVALID_DEVICE_REQUEST
        } else {
            STATUS_INVALID_HANDLE
        };
    }
    if a[1] != 0 || a[2] != 0 || a[3] != 0 { return STATUS_NOT_SUPPORTED; }
    if a[5] as u32 != IOCTL_DISK_GET_LENGTH_INFO { return STATUS_INVALID_DEVICE_REQUEST; }
    if a[6] != 0 || a[7] as u32 != 0 { return STATUS_INVALID_PARAMETER; }
    let (iosb, output, output_size) = (a[4], a[8], a[9] as u32 as usize);
    if output_size < 8 { return STATUS_BUFFER_TOO_SMALL; }
    if !user_write_range(process, iosb, 16) || !user_write_range(process, output, output_size) {
        return STATUS_ACCESS_VIOLATION;
    }
    if io_ranges_overlap(iosb, 16, output, 8) { return STATUS_INVALID_PARAMETER; }
    let Some(length) = query_volume_length() else { return STATUS_DEVICE_NOT_READY; };
    // Synchronous errors do not complete through the caller's status block.
    let mut result = [0u8; 16];
    result[8..].copy_from_slice(&8u64.to_le_bytes());
    let _ = copy_to_user(process, output, &length.to_le_bytes());
    let _ = copy_to_user(process, iosb, &result);
    0
}

/// The real FAT32 allocation geometry, reachable through a live C: disk
/// file or metadata-only volume handle. No new raw or writable access.
fn nt_query_volume_information_file(process: usize, state: &State, a: &[u64; 12]) -> u64 {
    const STATUS_INVALID_INFO_CLASS: u64 = 0xc000_0003;
    const STATUS_INFO_LENGTH_MISMATCH: u64 = 0xc000_0004;
    const STATUS_ACCESS_VIOLATION: u64 = 0xc000_0005;
    const STATUS_INVALID_HANDLE: u64 = 0xc000_0008;
    const STATUS_INVALID_PARAMETER: u64 = 0xc000_000d;
    const STATUS_NOT_SUPPORTED: u64 = 0xc000_00bb;
    const STATUS_IO_DEVICE_ERROR: u64 = 0xc000_0185;
    const MAX_QUERY_CLUSTERS: u32 = 262_144;
    let size = match a[4] as u32 {
        3 => 24u64, // FileFsSizeInformation
        7 => 32u64, // FileFsFullSizeInformation
        _ => return STATUS_INVALID_INFO_CLASS,
    };
    if find_volume_handle(state, a[0]).is_none() {
        match find_file(state, a[0]) {
            Some(slot) if state.files[slot].drive == DRIVE_C => {},
            Some(_) => return STATUS_NOT_SUPPORTED,
            None => return STATUS_INVALID_HANDLE,
        }
    }
    if u64::from(a[3] as u32) < size { return STATUS_INFO_LENGTH_MISMATCH; }
    let (iosb, output) = (a[1], a[2]);
    if !user_write_range(process, iosb, 16) || !user_write_range(process, output, size as usize) {
        return STATUS_ACCESS_VIOLATION;
    }
    if io_ranges_overlap(iosb, 16, output, size) { return STATUS_INVALID_PARAMETER; }
    let (free, total, spc) = match storage::bounded_flowdata_space_geometry(MAX_QUERY_CLUSTERS) {
        Ok(Some(geometry)) => geometry,
        Ok(None) => return STATUS_NOT_SUPPORTED,
        Err(_) => return STATUS_IO_DEVICE_ERROR,
    };
    let mut info = [0u8; 32];
    info[..8].copy_from_slice(&u64::from(total).to_le_bytes());
    info[8..16].copy_from_slice(&u64::from(free).to_le_bytes());
    if size == 32 {
        // No quotas: real free units also equal the caller-available units.
        info[16..24].copy_from_slice(&u64::from(free).to_le_bytes());
    }
    let end = size as usize;
    info[end - 8..end - 4].copy_from_slice(&spc.to_le_bytes());
    info[end - 4..end].copy_from_slice(&512u32.to_le_bytes());
    let mut result = [0u8; 16]; // x64 IO_STATUS_BLOCK: STATUS_SUCCESS, then ULONG_PTR
    result[8..].copy_from_slice(&size.to_le_bytes());
    // Arguments were checked together; the syscall cannot switch address
    // spaces between the copies. Rejected calls leave both outputs alone.
    let _ = copy_to_user(process, output, &info[..end]);
    let _ = copy_to_user(process, iosb, &result);
    0
}
