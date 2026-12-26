// The checked expansion is staged in kernel memory, so a failed stream
// cannot publish a partial result to the guest. These buffers are used
// only under the single-CPU syscall interrupt gate.
const LZNT1_MAX_BUFFER: usize = 64 * 1024;
static mut LZNT1_INPUT: [u8; LZNT1_MAX_BUFFER] = [0; LZNT1_MAX_BUFFER];
static mut LZNT1_OUTPUT: [u8; LZNT1_MAX_BUFFER] = [0; LZNT1_MAX_BUFFER];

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
    if capacity > LZNT1_MAX_BUFFER || stored > LZNT1_MAX_BUFFER { return STATUS_NOT_SUPPORTED; }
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
