// The checked expansion is staged in kernel memory, so a failed stream
// cannot publish a partial result to the guest. These buffers are used
// only under the single-CPU syscall interrupt gate.
const LZNT1_MAX_BUFFER: usize = 64 * 1024;
const LZNT1_STORED_BOUND: usize = LZNT1_MAX_BUFFER + 2 * (LZNT1_MAX_BUFFER / crate::lznt1::CHUNK);
static mut LZNT1_INPUT: [u8; LZNT1_STORED_BOUND] = [0; LZNT1_STORED_BOUND];
static mut LZNT1_OUTPUT: [u8; LZNT1_STORED_BOUND] = [0; LZNT1_STORED_BOUND];
static mut LZNT1_TOKEN_CHUNK: [u8; crate::lznt1::CHUNK] = [0; crate::lznt1::CHUNK];
static mut LZNT1_WORK: [u8; crate::lznt1::STANDARD_WORKSPACE] = [0; crate::lznt1::STANDARD_WORKSPACE];

fn lznt1_standard(format_engine: u16) -> Result<(), u64> {
    match format_engine & 0xff {
        0 | 1 => Err(0xc000_000d), // STATUS_INVALID_PARAMETER
        2 if format_engine == 2 => Ok(()),
        2 => Err(0xc000_00bb),      // STATUS_NOT_SUPPORTED: no maximum engine
        _ => Err(0xc000_025f),      // STATUS_UNSUPPORTED_COMPRESSION
    }
}

fn rtl_compression_workspace_size(process: usize, a: &[u64; 12]) -> u64 {
    if let Err(status) = lznt1_standard(a[0] as u16) { return status; }
    let (compress, fragment) = (a[1], a[2]);
    if !user_write_range(process, compress, 4) || !user_write_range(process, fragment, 4) {
        return 0xc000_0005;
    }
    if io_ranges_overlap(compress, 4, fragment, 4) { return 0xc000_000d; }
    let _ = put_dword(process, compress, crate::lznt1::STANDARD_WORKSPACE as u32);
    let _ = put_dword(process, fragment, crate::lznt1::CHUNK as u32);
    0
}

fn rtl_compress_buffer(process: usize, a: &[u64; 12]) -> u64 {
    const ACCESS_VIOLATION: u64 = 0xc000_0005;
    const INVALID_PARAMETER: u64 = 0xc000_000d;
    const NOT_SUPPORTED: u64 = 0xc000_00bb;
    const BUFFER_TOO_SMALL: u64 = 0xc000_0023;
    const BUFFER_ALL_ZEROS: u64 = 0x0000_0117;
    if let Err(status) = lznt1_standard(a[0] as u16) { return status; }
    match a[5] as u32 as usize {
        crate::lznt1::CHUNK => {},
        512 | 1024 | 2048 => return NOT_SUPPORTED,
        _ => return INVALID_PARAMETER,
    }
    let (plain, capacity) = (a[2] as u32 as usize, a[4] as u32 as usize);
    if plain > LZNT1_MAX_BUFFER || capacity > LZNT1_STORED_BOUND { return NOT_SUPPORTED; }
    let (input, output, final_size, workspace) = (a[1], a[3], a[6], a[7]);
    let work_len = crate::lznt1::STANDARD_WORKSPACE;
    if input == 0 || output == 0 || !user_write_range(process, output, capacity)
        || !user_write_range(process, final_size, 4) || !user_write_range(process, workspace, work_len)
    {
        return ACCESS_VIOLATION;
    }
    let ranges = [(input, plain as u64), (output, capacity as u64), (final_size, 4), (workspace, work_len as u64)];
    for (i, &(ptr, len)) in ranges.iter().enumerate() {
        if ranges[i + 1..].iter().any(|&(other, size)| io_ranges_overlap(ptr, len, other, size)) {
            return INVALID_PARAMETER;
        }
    }
    let src = unsafe { &mut *ptr::addr_of_mut!(LZNT1_INPUT) };
    if !copy_from_user(process, input, &mut src[..plain]) { return ACCESS_VIOLATION; }
    let dst = unsafe { &mut *ptr::addr_of_mut!(LZNT1_OUTPUT) };
    let temporary = unsafe { &mut *ptr::addr_of_mut!(LZNT1_TOKEN_CHUNK) };
    // Stage the caller's actual scratch before using its match table. Do
    // not keep SMAP access enabled while running the codec, or ever copy
    // bytes left by another process into this caller's scratch buffer.
    let work = unsafe { &mut *ptr::addr_of_mut!(LZNT1_WORK) };
    if !copy_from_user(process, workspace, work) { return ACCESS_VIOLATION; }
    let written = crate::lznt1::compress(&src[..plain], &mut dst[..capacity], work, temporary);
    let _ = copy_to_user(process, workspace, work);
    let Some(written) = written else { return BUFFER_TOO_SMALL; };
    let _ = copy_to_user(process, output, &dst[..written]);
    let _ = put_dword(process, final_size, written as u32);
    if plain != 0 && src[..plain].iter().all(|&byte| byte == 0) { BUFFER_ALL_ZEROS } else { 0 }
}


fn rtl_decompress_buffer_ex(process: usize, a: &[u64; 12]) -> u64 {
    const STATUS_ACCESS_VIOLATION: u64 = 0xc000_0005;
    const STATUS_INVALID_PARAMETER: u64 = 0xc000_000d;
    const STATUS_NOT_SUPPORTED: u64 = 0xc000_00bb;
    const STATUS_BAD_COMPRESSION_BUFFER: u64 = 0xc000_0242;
    const STATUS_UNSUPPORTED_COMPRESSION: u64 = 0xc000_025f;
    match a[0] as u16 {
        0 | 1 => return STATUS_INVALID_PARAMETER,
        2 => {}, // COMPRESSION_FORMAT_LZNT1
        _ => return STATUS_UNSUPPORTED_COMPRESSION,
    }
    let (capacity, stored) = (a[2] as u32 as usize, a[4] as u32 as usize);
    if capacity > LZNT1_MAX_BUFFER || stored > LZNT1_STORED_BOUND { return STATUS_NOT_SUPPORTED; }
    if stored < 2 { return STATUS_BAD_COMPRESSION_BUFFER; }
    let (output, input, final_size, workspace) = (a[1], a[3], a[5], a[6]);
    // LZNT1 expands into a private work buffer rather than tracing any
    // backreference through user memory. Keep the documented workspace
    // contract; the caller's valid scratch need not be modified.
    if output == 0 || !user_write_range(process, output, capacity)
        || !user_write_range(process, final_size, 4)
        || !user_write_range(process, workspace, crate::lznt1::CHUNK)
    {
        return STATUS_ACCESS_VIOLATION;
    }
    if io_ranges_overlap(output, capacity as u64, final_size, 4)
        || io_ranges_overlap(output, capacity as u64, input, stored as u64)
        || io_ranges_overlap(final_size, 4, input, stored as u64)
    {
        return STATUS_INVALID_PARAMETER;
    }
    let src = unsafe { &mut *ptr::addr_of_mut!(LZNT1_INPUT) };
    if !copy_from_user(process, input, &mut src[..stored]) { return STATUS_ACCESS_VIOLATION; }
    let dst = unsafe { &mut *ptr::addr_of_mut!(LZNT1_OUTPUT) };
    let Some(written) = crate::lznt1::expand(&src[..stored], &mut dst[..capacity]) else {
        return STATUS_BAD_COMPRESSION_BUFFER;
    };
    let _ = copy_to_user(process, output, &dst[..written]);
    let _ = copy_to_user(process, final_size, &(written as u32).to_le_bytes());
    0
}
