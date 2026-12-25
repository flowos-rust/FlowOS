// ---- OLE: clipboard data object, streams, task allocator -------------------
//
// The basic OLE surface a real program reaches for, over the
// stores Flow already keeps: IDataObject over the one system
// clipboard (CF_UNICODETEXT, CF_TEXT, CF_DIB, CF_BITMAP,
// CF_HDROP and Preferred DropEffect, exactly the formats the
// Win32 clipboard door serves), IEnumFORMATETC over what is
// really there, and IStream over memory, a guarded FLOWDATA
// file, or an HGLOBAL.  Storage (IStorage/Stg*) and the modal
// drag-drop loop do not exist and are not exported, so the
// loader refuses those imports by name.  A program-supplied
// IDataObject is refused by name too: the kernel cannot call
// back into ring 3 to ask it for data, and will not pretend.
// The IStorage tree is real in win_storage.rs
// (StgCreateDocfile/StgOpenStorage over an original Flow
// container file, substorages, streams, enumeration,
// destroy/rename/stat/commit/revert), and the modal drag-drop
// loop in win_drag.rs.
//
// Streams are bounded: 512 KiB of pool each, six at a time
// (four OLE, two WIC).  A file stream loads its file whole at
// open and writes it back whole on Commit, release or close,
// through the same guarded storage door as CreateFile; a file
// over the bound is refused, never truncated.

const IID_DATA_OBJECT: [u8; 16] = dx_guid(
    0x0000_010e, 0x0000, 0x0000,
    [0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
);
const IID_ENUM_FORMAT_ETC: [u8; 16] = dx_guid(
    0x0000_0103, 0x0000, 0x0000,
    [0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
);
const IID_STREAM: [u8; 16] = dx_guid(
    0x0000_000c, 0x0000, 0x0000,
    [0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
);
const IID_STORAGE: [u8; 16] = dx_guid(
    0x0000_000b, 0x0000, 0x0000,
    [0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
);
const IID_ENUM_STATSTG: [u8; 16] = dx_guid(
    0x0000_000d, 0x0000, 0x0000,
    [0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
);
const IID_SEQUENTIAL_STREAM: [u8; 16] = dx_guid(
    0x0c73_3a30, 0x2a1c, 0x11ce,
    [0xad, 0xe5, 0x00, 0xaa, 0x00, 0x44, 0x77, 0x3d],
);

const DV_E_FORMATETC: u64 = 0x8004_0064;
const DV_E_TYMED: u64 = 0x8004_0069;
const DV_E_DVASPECT: u64 = 0x8004_006b;
const OLE_E_ADVISENOTSUPPORTED: u64 = 0x8004_0003;
const DATA_S_SAMEFORMATETC: u64 = 0x0004_0130;
const STG_E_INVALIDFUNCTION: u64 = 0x8003_0001;
const STG_E_FILENOTFOUND: u64 = 0x8003_0002;
const STG_E_ACCESSDENIED: u64 = 0x8003_0005;
const CF_UNICODETEXT: u32 = 13;

const TYMED_HGLOBAL: u32 = 1;
const TYMED_ISTREAM: u32 = 4;
const TYMED_GDI: u32 = 16;

fn build_ole_vtables<F: Fn(u64, u64, &[(u64, usize)])>(table: &F) {
    // IDataObject: GetData 3 through EnumDAdvise 11.
    table(VT_OLE_DATA, 12, &[
        (3, M_OLE_GET_DATA), (4, M_OLE_GET_DATA_HERE),
        (5, M_OLE_QUERY_DATA), (6, M_OLE_CANONICAL),
        (7, M_OLE_SET_DATA), (8, M_OLE_ENUM_FORMATS),
        (9, M_OLE_DADVISE), (10, M_OLE_DUNADVISE),
        (11, M_OLE_ENUM_DADVISE),
    ]);
    // IEnumFORMATETC: Next 3, Skip 4, Reset 5, Clone 6.
    table(VT_OLE_ENUM_FORMATS, 7, &[
        (3, M_OLE_ENUM_NEXT), (4, M_OLE_ENUM_SKIP),
        (5, M_OLE_ENUM_RESET), (6, M_OLE_ENUM_CLONE),
    ]);
    // IStorage: CreateStream 3 through Stat 17.
    table(VT_OLE_STORAGE, 18, &[
        (3, M_OLE_STORAGE_CREATE_STREAM),
        (4, M_OLE_STORAGE_OPEN_STREAM),
        (5, M_OLE_STORAGE_CREATE_STORAGE),
        (6, M_OLE_STORAGE_OPEN_STORAGE),
        (7, M_OLE_STORAGE_COPY_TO),
        (8, M_OLE_STORAGE_MOVE_ELEMENT),
        (9, M_OLE_STORAGE_COMMIT), (10, M_OLE_STORAGE_REVERT),
        (11, M_OLE_STORAGE_ENUM), (12, M_OLE_STORAGE_DESTROY),
        (13, M_OLE_STORAGE_RENAME), (14, M_OLE_STORAGE_SET_TIMES),
        (15, M_OLE_STORAGE_SET_CLASS),
        (16, M_OLE_STORAGE_SET_STATE_BITS),
        (17, M_OLE_STORAGE_STAT),
    ]);
    // IEnumSTATSTG: Next 3, Skip 4, Reset 5, Clone 6.
    table(VT_OLE_ENUM_STAT, 7, &[
        (3, M_OLE_ENUM_STAT_NEXT), (4, M_OLE_ENUM_STAT_SKIP),
        (5, M_OLE_ENUM_STAT_RESET), (6, M_OLE_ENUM_STAT_CLONE),
    ]);
    // IStream: Read 3 through Clone 13.
    table(VT_OLE_STREAM, 14, &[
        (3, M_OLE_STREAM_READ), (4, M_OLE_STREAM_WRITE),
        (5, M_OLE_STREAM_SEEK), (6, M_OLE_STREAM_SET_SIZE),
        (7, M_OLE_STREAM_COPY_TO), (8, M_OLE_STREAM_COMMIT),
        (9, M_OLE_STREAM_REVERT), (10, M_OLE_STREAM_LOCK_REGION),
        (11, M_OLE_STREAM_UNLOCK_REGION), (12, M_OLE_STREAM_STAT),
        (13, M_OLE_STREAM_CLONE),
    ]);
}

fn ole_supports(slot: usize) -> &'static [[u8; 16]] {
    match slot {
        OLE_DATA => &[IID_IUNKNOWN, IID_DATA_OBJECT],
        OLE_ENUM_FORMATS => &[IID_IUNKNOWN, IID_ENUM_FORMAT_ETC],
        _ => &[IID_IUNKNOWN, IID_SEQUENTIAL_STREAM, IID_STREAM],
    }
}

// ---- streams ---------------------------------------------------------------

const OLE_STREAM_MAX: usize = 512 * 1024;
const OLE_STREAM_COUNT: usize = 6;

#[derive(Clone, Copy)]
struct OleStream {
    /// 0 memory, 1 file, 2 HGLOBAL-backed.
    kind: u32,
    len: usize,
    pos: usize,
    writable: bool,
    dirty: bool,
    path: [u8; 64],
    path_len: usize,
    /// HGLOBAL block record for kind 2, or -1.
    block: i32,
    delete_on_release: bool,
    /// IStorage entry this stream writes back to, or -1, and
    /// that entry's generation, so a destroyed-and-reused entry
    /// never receives a stale stream's bytes.
    storage_entry: i32,
    storage_generation: u32,
}
const NO_OLE_STREAM: OleStream = OleStream {
    kind: 0, len: 0, pos: 0, writable: true, dirty: false,
    path: [0; 64], path_len: 0, block: -1, delete_on_release: false,
    storage_entry: -1, storage_generation: 0,
};

static mut OLE_STREAMS_STATE: [OleStream; OLE_STREAM_COUNT] =
    [NO_OLE_STREAM; OLE_STREAM_COUNT];
static mut OLE_STREAM_POOL: [[u8; OLE_STREAM_MAX]; OLE_STREAM_COUNT] =
    [[0; OLE_STREAM_MAX]; OLE_STREAM_COUNT];
static mut OLE_ENUM_AT: usize = 0;

fn ole_stream_index(slot: usize) -> Option<usize> {
    if (OLE_STREAMS..CLASS_FACTORY_WIC).contains(&slot) {
        Some(slot - OLE_STREAMS)
    } else if (WIC_STREAMS..OLE_DATA).contains(&slot) {
        Some(4 + slot - WIC_STREAMS)
    } else {
        None
    }
}

fn ole_stream_slot(index: usize) -> usize {
    if index < 4 { OLE_STREAMS + index } else { WIC_STREAMS + index - 4 }
}

fn ole_stream_state(index: usize) -> OleStream {
    unsafe { (*ptr::addr_of!(OLE_STREAMS_STATE))[index] }
}

fn ole_stream_pool(index: usize) -> &'static mut [u8; OLE_STREAM_MAX] {
    unsafe { &mut (*ptr::addr_of_mut!(OLE_STREAM_POOL))[index] }
}

/// Write a file/HGLOBAL stream's pool back where it came from.
fn ole_stream_flush(process: usize, state: &mut State, index: usize)
    -> bool
{
    let stream = ole_stream_state(index);
    if !stream.dirty {
        return true;
    }
    let ok = match stream.kind {
        1 => storage::write_file(&stream.path[..stream.path_len],
                                 &ole_stream_pool(index)[..stream.len])
            .is_ok(),
        2 if stream.block >= 0 => {
            let block = stream.block as usize;
            if block < state.globals.len() && state.globals[block].used {
                let address = global_address(&state.globals[block]);
                copy_to_user(process, address,
                             &ole_stream_pool(index)[..stream.len])
            } else {
                false
            }
        }
        3 if stream.storage_entry >= 0 => {
            ole_storage_write_entry(stream.storage_entry as usize,
                                    stream.storage_generation,
                                    &ole_stream_pool(index)[..stream.len])
        }
        _ => true,
    };
    if ok {
        unsafe {
            (*ptr::addr_of_mut!(OLE_STREAMS_STATE))[index].dirty = false;
        }
    }
    ok
}

fn ole_release(process: usize, slot: usize) {
    if let Some(index) = ole_stream_index(slot) {
        let stream = ole_stream_state(index);
        // The last release writes a dirty file stream back; the
        // state is at hand through the process's own record.
        let state = state();
        ole_stream_flush(process, state, index);
        if stream.kind == 2 && stream.delete_on_release
            && stream.block >= 0
        {
            let block = stream.block as usize;
            if block < state.globals.len() && state.globals[block].used {
                global_free_record(state, block);
            }
        }
        unsafe {
            (*ptr::addr_of_mut!(OLE_STREAMS_STATE))[index] =
                NO_OLE_STREAM;
        }
    }
    if slot == OLE_ENUM_FORMATS {
        unsafe { *ptr::addr_of_mut!(OLE_ENUM_AT) = 0; }
    }
}

/// Claim a stream slot (OLE range or WIC range) with this state.
fn ole_make_stream(process: usize, wic: bool, stream: OleStream,
                   bytes: &[u8], out: u64) -> u64 {
    if out == 0 {
        return E_POINTER;
    }
    gfx_out(process, out, 0);
    let range = if wic {
        WIC_STREAMS..OLE_DATA
    } else {
        OLE_STREAMS..CLASS_FACTORY_WIC
    };
    let Some(free) = gfx_free_slot(range) else {
        serial::write(b"ole: stream refused, every stream slot is held\n");
        return E_OUTOFMEMORY;
    };
    let index = ole_stream_index(free).unwrap();
    let mut stream = stream;
    stream.len = bytes.len().min(OLE_STREAM_MAX);
    ole_stream_pool(index)[..stream.len].copy_from_slice(
        &bytes[..stream.len]);
    unsafe {
        (*ptr::addr_of_mut!(OLE_STREAMS_STATE))[index] = stream;
    }
    let address = gfx_make(process, free, DX_NONE);
    if gfx_out(process, out, address) { S_OK } else { E_POINTER }
}

/// Open a guarded FLOWDATA file as a stream state + its bytes in
/// the pool of a claimed slot.  `mode` is STGM_*.
fn ole_open_file_stream(process: usize, state: &mut State, wic: bool,
                        path: &[u8], mode: u32, create: bool,
                        out: u64) -> u64 {
    if out == 0 {
        return E_POINTER;
    }
    gfx_out(process, out, 0);
    let writable = mode & 0x3 != 0;
    if mode & 0x0001_0000 != 0 {
        serial::write(b"ole: transacted stream refused, direct only\n");
        return E_NOTIMPL;
    }
    let mut normalized = [0u8; 64];
    let cwd = state.cwd;
    let cwd_len = state.cwd_len;
    let Ok(path_len) = normalize(path, &cwd[..cwd_len], &mut normalized)
    else {
        return STG_E_FILENOTFOUND;
    };
    if !hdrop_path_ok(&normalized[..path_len]) {
        return STG_E_ACCESSDENIED;
    }
    let existing = storage::path_info(&normalized[..path_len]);
    match existing {
        Some((true, _)) => return STG_E_ACCESSDENIED,
        Some((false, size)) if size as usize > OLE_STREAM_MAX => {
            serial::write(b"ole: file stream refused, file over 512 KiB\n");
            return E_OUTOFMEMORY;
        }
        None if !create => return STG_E_FILENOTFOUND,
        None if !writable => return STG_E_ACCESSDENIED,
        _ => {}
    }
    let range = if wic {
        WIC_STREAMS..OLE_DATA
    } else {
        OLE_STREAMS..CLASS_FACTORY_WIC
    };
    let Some(free) = gfx_free_slot(range) else {
        serial::write(b"ole: stream refused, every stream slot is held\n");
        return E_OUTOFMEMORY;
    };
    let index = ole_stream_index(free).unwrap();
    let size = existing.map_or(0, |(_, s)| s as usize);
    let mut read = 0usize;
    while read < size {
        let want = (size - read).min(64 * 1024);
        let pool = ole_stream_pool(index);
        match storage::read_file_at(&normalized[..path_len], read,
                                    &mut pool[read..read + want]) {
            Some(n) if n > 0 => read += n,
            _ => return STG_E_ACCESSDENIED,
        }
    }
    let mut stream = NO_OLE_STREAM;
    stream.kind = 1;
    stream.len = read;
    stream.writable = writable;
    stream.path = normalized;
    stream.path_len = path_len;
    if existing.is_none() {
        // Create it now, as CreateFile does, or say why not.
        if storage::write_file(&normalized[..path_len], &[]).is_err() {
            return STG_E_ACCESSDENIED;
        }
    }
    if mode & 0x1000 != 0 && writable {
        // STGM_CREATE: truncate what was there.
        stream.len = 0;
        stream.dirty = true;
    }
    unsafe {
        (*ptr::addr_of_mut!(OLE_STREAMS_STATE))[index] = stream;
    }
    let address = gfx_make(process, free, DX_NONE);
    if gfx_out(process, out, address) { S_OK } else { E_POINTER }
}

fn ole_stream_call(process: usize, state: &mut State, operation: u64,
                   slot: usize, a: &[u64; 12]) -> u64 {
    let Some(index) = ole_stream_index(slot) else {
        return E_FAIL;
    };
    let stream = ole_stream_state(index);
    match operation {
        729 => { // Read(buffer, cb, read*)
            let wanted = a[2] as u32 as usize;
            let n = wanted.min(stream.len.saturating_sub(stream.pos));
            if n > 0 && !copy_to_user(process, a[1],
                                      &ole_stream_pool(index)
                                          [stream.pos..stream.pos + n]) {
                return E_POINTER;
            }
            unsafe {
                (*ptr::addr_of_mut!(OLE_STREAMS_STATE))[index].pos += n;
            }
            if a[3] != 0 && !gfx_put32(process, a[3], n as u32) {
                return E_POINTER;
            }
            S_OK
        }
        730 => { // Write(buffer, cb, written*)
            if !stream.writable {
                return STG_E_ACCESSDENIED;
            }
            let wanted = a[2] as u32 as usize;
            if stream.pos + wanted > OLE_STREAM_MAX {
                serial::write(b"ole: stream write refused, over 512 KiB\n");
                return E_OUTOFMEMORY;
            }
            if wanted > 0 {
                let pool = ole_stream_pool(index);
                if !copy_from_user(process, a[1],
                                   &mut pool[stream.pos
                                       ..stream.pos + wanted]) {
                    return E_POINTER;
                }
            }
            unsafe {
                let held = &mut (*ptr::addr_of_mut!(OLE_STREAMS_STATE))[index];
                held.pos += wanted;
                held.len = held.len.max(held.pos);
                held.dirty = true;
            }
            if a[3] != 0 && !gfx_put32(process, a[3], wanted as u32) {
                return E_POINTER;
            }
            S_OK
        }
        731 => { // Seek(move i64, origin, new position*)
            let base = match a[2] as u32 {
                0 => 0i64,
                1 => stream.pos as i64,
                2 => stream.len as i64,
                _ => return E_INVALIDARG,
            };
            let next = base + a[1] as i64;
            if next < 0 || next as usize > OLE_STREAM_MAX {
                return E_INVALIDARG;
            }
            unsafe {
                (*ptr::addr_of_mut!(OLE_STREAMS_STATE))[index].pos =
                    next as usize;
            }
            if a[3] != 0 && !gfx_out(process, a[3], next as u64) {
                return E_POINTER;
            }
            S_OK
        }
        732 => { // SetSize(new size)
            if !stream.writable {
                return STG_E_ACCESSDENIED;
            }
            let size = a[1] as usize;
            if size > OLE_STREAM_MAX {
                return E_OUTOFMEMORY;
            }
            if size > stream.len {
                ole_stream_pool(index)[stream.len..size].fill(0);
            }
            unsafe {
                let held = &mut (*ptr::addr_of_mut!(OLE_STREAMS_STATE))[index];
                held.len = size;
                held.dirty = true;
            }
            S_OK
        }
        733 => { // CopyTo(stream, cb, read*, written*)
            let Some(other) = dx_object(process, a[1])
                .and_then(ole_stream_index)
            else {
                serial::write(b"ole: CopyTo refused, not a Flow stream\n");
                return E_INVALIDARG;
            };
            let wanted = (a[2] as usize)
                .min(stream.len.saturating_sub(stream.pos));
            let target = ole_stream_state(other);
            if !target.writable {
                return STG_E_ACCESSDENIED;
            }
            if target.pos + wanted > OLE_STREAM_MAX {
                return E_OUTOFMEMORY;
            }
            // Copy through a bounded bounce: source and target
            // may be the same pool.
            let mut bounce = [0u8; 8192];
            let mut done = 0usize;
            while done < wanted {
                let n = (wanted - done).min(bounce.len());
                bounce[..n].copy_from_slice(
                    &ole_stream_pool(index)
                        [stream.pos + done..stream.pos + done + n]);
                ole_stream_pool(other)
                    [target.pos + done..target.pos + done + n]
                    .copy_from_slice(&bounce[..n]);
                done += n;
            }
            unsafe {
                let states = &mut *ptr::addr_of_mut!(OLE_STREAMS_STATE);
                states[index].pos += wanted;
                states[other].pos += wanted;
                states[other].len = states[other].len
                    .max(states[other].pos);
                states[other].dirty = true;
            }
            if a[3] != 0 && !gfx_out(process, a[3], wanted as u64) {
                return E_POINTER;
            }
            if a[4] != 0 && !gfx_out(process, a[4], wanted as u64) {
                return E_POINTER;
            }
            S_OK
        }
        734 => { // Commit(flags)
            if ole_stream_flush(process, state, index) {
                S_OK
            } else {
                STG_E_ACCESSDENIED
            }
        }
        735 => {
            serial::write(b"ole: IStream::Revert refused, direct streams only\n");
            E_NOTIMPL
        }
        736 | 737 => {
            serial::write(b"ole: stream region locking refused\n");
            STG_E_INVALIDFUNCTION
        }
        738 => { // Stat(stat*, flag): STATSTG, 120 bytes
            if a[1] == 0 || !range_ok(process, a[1], 120, true) {
                return E_POINTER;
            }
            let mut raw = [0u8; 120];
            // pwcsName stays NULL unless the caller wants it and
            // this is a file stream; then it is a CoTaskMem name
            // the caller frees with CoTaskMemFree.
            if a[2] as u32 == 0 && stream.kind == 1 {
                let name = &stream.path[..stream.path_len];
                if let Some(block) =
                    global_alloc(process, state, (name.len() + 4) * 2, 0)
                {
                    let address = global_address(&state.globals[block]);
                    let mut wide = [0u8; 136];
                    wide[0] = b'C';
                    wide[2] = b':';
                    wide[4] = b'\\';
                    for (i, &b) in name.iter().enumerate() {
                        wide[6 + i * 2] = if b == b'/' { b'\\' } else { b };
                    }
                    copy_to_user(process, address,
                                 &wide[..(name.len() + 4) * 2]);
                    raw[0..8].copy_from_slice(&address.to_le_bytes());
                }
            }
            raw[8..12].copy_from_slice(&2u32.to_le_bytes()); // stream
            raw[16..24].copy_from_slice(
                &(stream.len as u64).to_le_bytes());
            let mode = if stream.writable { 2u32 } else { 0 };
            raw[72..76].copy_from_slice(&mode.to_le_bytes());
            if copy_to_user(process, a[1], &raw) { S_OK } else { E_POINTER }
        }
        739 => { // Clone(out)
            let wic = slot >= WIC_STREAMS && slot < OLE_DATA;
            let mut copy = stream;
            copy.block = -1;
            copy.delete_on_release = false;
            if copy.kind == 2 {
                copy.kind = 0;
            }
            // The clone shares the file, not the pool: its own
            // position over the same bytes, written back whole.
            let bytes_len = stream.len;
            let mut bounce = [0u8; 8192];
            let range = if wic {
                WIC_STREAMS..OLE_DATA
            } else {
                OLE_STREAMS..CLASS_FACTORY_WIC
            };
            if a[1] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[1], 0);
            let Some(free) = gfx_free_slot(range) else {
                return E_OUTOFMEMORY;
            };
            let other = ole_stream_index(free).unwrap();
            let mut done = 0usize;
            while done < bytes_len {
                let n = (bytes_len - done).min(bounce.len());
                bounce[..n].copy_from_slice(
                    &ole_stream_pool(index)[done..done + n]);
                ole_stream_pool(other)[done..done + n]
                    .copy_from_slice(&bounce[..n]);
                done += n;
            }
            unsafe {
                (*ptr::addr_of_mut!(OLE_STREAMS_STATE))[other] = copy;
            }
            let address = gfx_make(process, free, DX_NONE);
            if gfx_out(process, a[1], address) { S_OK } else { E_POINTER }
        }
        _ => E_NOTIMPL,
    }
}

// ---- the clipboard as an IDataObject ---------------------------------------

/// One FORMATETC the clipboard really offers right now.
#[derive(Clone, Copy)]
struct OleFormat {
    cf: u32,
    tymed: u32,
}

fn ole_clipboard_formats() -> ([OleFormat; 6], usize) {
    let mut formats = [OleFormat { cf: 0, tymed: 0 }; 6];
    let mut count = 0;
    let mut push = |cf: u32, tymed: u32| {
        formats[count] = OleFormat { cf, tymed };
        count += 1;
    };
    if clipboard_len().is_some() {
        push(CF_UNICODETEXT, TYMED_HGLOBAL | TYMED_ISTREAM);
        if clipboard_ascii() {
            push(CF_TEXT, TYMED_HGLOBAL | TYMED_ISTREAM);
        }
    }
    if unsafe { (*ptr::addr_of!(CLIPBOARD_IMAGE)).is_some() } {
        push(CF_DIB, TYMED_HGLOBAL | TYMED_ISTREAM);
        push(CF_BITMAP, TYMED_GDI);
    }
    if unsafe { *ptr::addr_of!(CLIPBOARD_FILE_COUNT) } > 0 {
        push(CF_HDROP, TYMED_HGLOBAL | TYMED_ISTREAM);
        if unsafe { (*ptr::addr_of!(CLIPBOARD_DROP_EFFECT)).is_some() } {
            push(CF_PREFERRED_DROP_EFFECT,
                 TYMED_HGLOBAL | TYMED_ISTREAM);
        }
    }
    (formats, count)
}

fn ole_read_formatetc(process: usize, at: u64) -> Option<(u32, u32, i32, u32)> {
    // cfFormat u16, ptd*, dwAspect, lindex, tymed (x64 layout).
    let cf = gfx_get32(process, at)? as u16 as u32;
    let aspect = gfx_get32(process, at + 16)?;
    let lindex = gfx_get32(process, at + 20)? as i32;
    let tymed = gfx_get32(process, at + 24)?;
    Some((cf, aspect, lindex, tymed))
}

fn ole_write_formatetc(process: usize, at: u64, format: OleFormat) -> bool {
    let mut raw = [0u8; 32];
    raw[0..2].copy_from_slice(&(format.cf as u16).to_le_bytes());
    raw[16..20].copy_from_slice(&1u32.to_le_bytes()); // content
    raw[20..24].copy_from_slice(&(-1i32).to_le_bytes());
    raw[24..28].copy_from_slice(&format.tymed.to_le_bytes());
    copy_to_user(process, at, &raw)
}

fn ole_query_format(cf: u32, aspect: u32, lindex: i32, tymed: u32) -> u64 {
    if aspect != 1 {
        return DV_E_DVASPECT;
    }
    if lindex != -1 {
        return DV_E_FORMATETC;
    }
    let (formats, count) = ole_clipboard_formats();
    for format in &formats[..count] {
        if format.cf == cf {
            return if tymed & format.tymed != 0 {
                S_OK
            } else {
                DV_E_TYMED
            };
        }
    }
    DV_E_FORMATETC
}

/// Build one clipboard format's bytes into a fresh HGLOBAL block
/// the caller owns (ReleaseStgMedium frees it).  Returns its
/// address, or 0 with the reason already named.
fn ole_format_block(process: usize, state: &mut State, cf: u32) -> u64 {
    match cf {
        CF_UNICODETEXT => {
            let len = clipboard_len().unwrap_or(0);
            // Static bounces, never tens of kilobytes of stack.
            static mut OLE_TEXT: [u8; CLIPBOARD_MAX] =
                [0; CLIPBOARD_MAX];
            static mut OLE_UNITS: [u16; CLIPBOARD_MAX + 2] =
                [0; CLIPBOARD_MAX + 2];
            let text = unsafe { &mut *ptr::addr_of_mut!(OLE_TEXT) };
            clipboard_read(&mut text[..len]);
            // UTF-8 -> UTF-16, CRLF lines, NUL ended.
            let units = unsafe { &mut *ptr::addr_of_mut!(OLE_UNITS) };
            let mut count = 0usize;
            let mut at = 0usize;
            while at < len {
                let start = at;
                let Some(scalar) = decode_utf8(&text[..len], &mut at)
                else {
                    return 0;
                };
                if scalar == 0x0a {
                    units[count] = 0x0d;
                    count += 1;
                }
                if scalar < 0x10000 {
                    units[count] = scalar as u16;
                    count += 1;
                } else {
                    let v = scalar - 0x10000;
                    units[count] = 0xd800 + (v >> 10) as u16;
                    units[count + 1] = 0xdc00 + (v & 0x3ff) as u16;
                    count += 2;
                }
                let _ = start;
            }
            units[count] = 0;
            count += 1;
            let Some(block) = global_alloc(process, state, count * 2, 0)
            else {
                return 0;
            };
            let address = global_address(&state.globals[block]);
            let mut raw = [0u8; 1024];
            let mut done = 0usize;
            while done < count {
                let n = (count - done).min(512);
                for i in 0..n {
                    raw[i * 2..i * 2 + 2]
                        .copy_from_slice(&units[done + i].to_le_bytes());
                }
                copy_to_user(process, address + (done * 2) as u64,
                             &raw[..n * 2]);
                done += n;
            }
            address
        }
        CF_TEXT => {
            let len = clipboard_len().unwrap_or(0);
            let lines = unsafe { &(&*ptr::addr_of!(CLIPBOARD))[..len] }
                .iter().filter(|&&b| b == b'\n').count();
            let Some(block) =
                global_alloc(process, state, len + lines + 1, 0)
            else {
                return 0;
            };
            let address = global_address(&state.globals[block]);
            let (mut at, mut out, mut n) = (0usize, [0u8; 512], 0usize);
            for i in 0..len {
                let b = unsafe { (*ptr::addr_of!(CLIPBOARD))[i] };
                if b == b'\n' {
                    out[n] = b'\r';
                    n += 1;
                }
                out[n] = b;
                n += 1;
                if n > out.len() - 2 {
                    copy_to_user(process, address + at as u64, &out[..n]);
                    at += n;
                    n = 0;
                }
            }
            out[n] = 0;
            n += 1;
            copy_to_user(process, address + at as u64, &out[..n]);
            address
        }
        CF_DIB => {
            let Some((w, h)) =
                (unsafe { *ptr::addr_of!(CLIPBOARD_IMAGE) })
            else {
                return 0;
            };
            let stride = ((w * 24 + 31) / 32 * 4) as usize;
            let rows = stride * h as usize;
            let Some(block) = global_alloc(process, state, 40 + rows, 0)
            else {
                return 0;
            };
            let address = global_address(&state.globals[block]);
            let mut info = [0u8; 40];
            info[0..4].copy_from_slice(&40u32.to_le_bytes());
            info[4..8].copy_from_slice(&w.to_le_bytes());
            info[8..12].copy_from_slice(&h.to_le_bytes());
            info[12..14].copy_from_slice(&1u16.to_le_bytes());
            info[14..16].copy_from_slice(&24u16.to_le_bytes());
            info[20..24].copy_from_slice(&(rows as u32).to_le_bytes());
            copy_to_user(process, address, &info);
            let mut row = [0u8; GUI_BITMAP_STRIDE * 4];
            for i in 0..h {
                let y = (h - 1 - i) as usize;
                row[..stride].fill(0);
                let src = unsafe { &*ptr::addr_of!(CLIPBOARD_PIXELS) };
                for x in 0..w as usize {
                    let px = src[y * GUI_BITMAP_STRIDE + x];
                    row[x * 3] = px as u8;
                    row[x * 3 + 1] = (px >> 8) as u8;
                    row[x * 3 + 2] = (px >> 16) as u8;
                }
                copy_to_user(process,
                             address + 40 + (i as usize * stride) as u64,
                             &row[..stride]);
            }
            address
        }
        CF_HDROP => {
            let count = unsafe { *ptr::addr_of!(CLIPBOARD_FILE_COUNT) };
            let wide = unsafe { *ptr::addr_of!(CLIPBOARD_FILES_WIDE) };
            let paths = unsafe { *ptr::addr_of!(CLIPBOARD_FILES) };
            let lens = unsafe { *ptr::addr_of!(CLIPBOARD_FILE_LENS) };
            let chars: usize =
                lens[..count].iter().map(|n| n + 4).sum::<usize>() + 1;
            let size = 20 + chars * if wide { 2 } else { 1 };
            let Some(block) = global_alloc(process, state, size, 0)
            else {
                return 0;
            };
            let address = global_address(&state.globals[block]);
            let mut head = [0u8; 20];
            head[0..4].copy_from_slice(&20u32.to_le_bytes());
            head[16..20].copy_from_slice(&(wide as u32).to_le_bytes());
            copy_to_user(process, address, &head);
            let mut at = address + 20;
            for i in 0..count {
                let mut name = [0u8; 64];
                name[..3].copy_from_slice(b"C:\\");
                for (j, &b) in paths[i][..lens[i]].iter().enumerate() {
                    name[3 + j] = if b == b'/' { b'\\' } else { b };
                }
                let n = 3 + lens[i];
                if wide {
                    let mut out = [0u8; 130];
                    for (j, &b) in name[..n].iter().enumerate() {
                        out[j * 2] = b;
                    }
                    copy_to_user(process, at, &out[..(n + 1) * 2]);
                    at += ((n + 1) * 2) as u64;
                } else {
                    copy_to_user(process, at, &name[..n + 1]);
                    at += (n + 1) as u64;
                }
            }
            address
        }
        CF_PREFERRED_DROP_EFFECT => {
            let Some(effect) =
                (unsafe { *ptr::addr_of!(CLIPBOARD_DROP_EFFECT) })
            else {
                return 0;
            };
            let Some(block) = global_alloc(process, state, 4, 0) else {
                return 0;
            };
            let address = global_address(&state.globals[block]);
            copy_to_user(process, address, &effect.to_le_bytes());
            address
        }
        _ => 0,
    }
}

/// The same bytes as a memory stream, for TYMED_ISTREAM.
fn ole_format_stream(process: usize, state: &mut State, cf: u32) -> u64 {
    // Build through the HGLOBAL shape, then move it into a
    // stream pool: one spelling of each format, never two.
    let address = ole_format_block(process, state, cf);
    if address == 0 {
        return 0;
    }
    let Some(block) = state.globals.iter().position(|g| {
        g.used && global_address(g) == address
    }) else {
        return 0;
    };
    let size = state.globals[block].size;
    if size > OLE_STREAM_MAX {
        global_free_record(state, block);
        serial::write(b"ole: format stream refused, over 512 KiB\n");
        return 0;
    }
    let mut bounce = [0u8; 8192];
    let mut out = 0u64;
    // Claim the stream first, then fill its pool in chunks.
    let Some(free) = gfx_free_slot(OLE_STREAMS..CLASS_FACTORY_WIC)
    else {
        global_free_record(state, block);
        return 0;
    };
    let index = ole_stream_index(free).unwrap();
    let mut done = 0usize;
    while done < size {
        let n = (size - done).min(bounce.len());
        if !copy_from_user(process, address + done as u64,
                           &mut bounce[..n]) {
            break;
        }
        ole_stream_pool(index)[done..done + n]
            .copy_from_slice(&bounce[..n]);
        done += n;
    }
    global_free_record(state, block);
    let mut stream = NO_OLE_STREAM;
    stream.len = done;
    stream.writable = false;
    unsafe {
        (*ptr::addr_of_mut!(OLE_STREAMS_STATE))[index] = stream;
    }
    out = gfx_make(process, free, DX_NONE);
    out
}

fn ole_write_medium(process: usize, at: u64, tymed: u32, handle: u64)
    -> bool
{
    let mut raw = [0u8; 24];
    raw[0..4].copy_from_slice(&tymed.to_le_bytes());
    raw[8..16].copy_from_slice(&handle.to_le_bytes());
    copy_to_user(process, at, &raw)
}

fn ole_data_call(process: usize, state: &mut State, operation: u64,
                 a: &[u64; 12]) -> u64 {
    match operation {
        744 => { // GetData(formatetc*, medium*)
            let Some((cf, aspect, lindex, tymed)) =
                ole_read_formatetc(process, a[1])
            else {
                return E_POINTER;
            };
            if a[2] == 0 {
                return E_POINTER;
            }
            let verdict = ole_query_format(cf, aspect, lindex, tymed);
            if verdict != S_OK {
                return verdict;
            }
            if cf == CF_BITMAP {
                // TYMED_GDI: a real bitmap handle, as the Win32
                // door hands out.
                let Some((w, h)) =
                    (unsafe { *ptr::addr_of!(CLIPBOARD_IMAGE) })
                else {
                    return DV_E_FORMATETC;
                };
                let Some((slot, handle)) = make_bitmap(state, w, h)
                else {
                    return E_OUTOFMEMORY;
                };
                state.gui.bitmaps[slot].clipboard = true;
                let pixels = surface_pixels(2 + slot as i32,
                                            state.gui.bitmap_front);
                unsafe {
                    let src = &*ptr::addr_of!(CLIPBOARD_PIXELS);
                    for y in 0..h as usize {
                        let row = y * GUI_BITMAP_STRIDE;
                        pixels[row..row + w as usize]
                            .copy_from_slice(&src[row..row + w as usize]);
                    }
                }
                if ole_write_medium(process, a[2], TYMED_GDI, handle) {
                    S_OK
                } else {
                    E_POINTER
                }
            } else if tymed & TYMED_HGLOBAL != 0 {
                let address = ole_format_block(process, state, cf);
                if address == 0 {
                    return E_OUTOFMEMORY;
                }
                if ole_write_medium(process, a[2], TYMED_HGLOBAL,
                                    address) {
                    S_OK
                } else {
                    E_POINTER
                }
            } else {
                let address = ole_format_stream(process, state, cf);
                if address == 0 {
                    return E_OUTOFMEMORY;
                }
                if ole_write_medium(process, a[2], TYMED_ISTREAM,
                                    address) {
                    S_OK
                } else {
                    E_POINTER
                }
            }
        }
        745 => { // GetDataHere(formatetc*, medium*)
            let Some((cf, aspect, lindex, tymed)) =
                ole_read_formatetc(process, a[1])
            else {
                return E_POINTER;
            };
            if a[2] == 0 {
                return E_POINTER;
            }
            let verdict = ole_query_format(cf, aspect, lindex, tymed);
            if verdict != S_OK {
                return verdict;
            }
            let medium_tymed = gfx_get32(process, a[2]).unwrap_or(0);
            let handle = gfx_get64(process, a[2] + 8).unwrap_or(0);
            if medium_tymed == TYMED_ISTREAM {
                let Some(index) = dx_object(process, handle)
                    .and_then(ole_stream_index)
                else {
                    return E_INVALIDARG;
                };
                let address = ole_format_block(process, state, cf);
                if address == 0 {
                    return E_OUTOFMEMORY;
                }
                let block = state.globals.iter().position(|g| {
                    g.used && global_address(g) == address
                }).unwrap();
                let size = state.globals[block].size;
                let target = ole_stream_state(index);
                if !target.writable
                    || target.pos + size > OLE_STREAM_MAX
                {
                    global_free_record(state, block);
                    return E_OUTOFMEMORY;
                }
                let mut bounce = [0u8; 8192];
                let mut done = 0usize;
                while done < size {
                    let n = (size - done).min(bounce.len());
                    copy_from_user(process, address + done as u64,
                                   &mut bounce[..n]);
                    ole_stream_pool(index)
                        [target.pos + done..target.pos + done + n]
                        .copy_from_slice(&bounce[..n]);
                    done += n;
                }
                global_free_record(state, block);
                unsafe {
                    let held =
                        &mut (*ptr::addr_of_mut!(OLE_STREAMS_STATE))[index];
                    held.pos += size;
                    held.len = held.len.max(held.pos);
                    held.dirty = true;
                }
                S_OK
            } else if medium_tymed == TYMED_HGLOBAL {
                // The caller's block, filled whole or refused:
                // it must be one of Flow's global blocks, big
                // enough for the format's bytes.
                let Some(block) = state.globals.iter().position(|g| {
                    g.used && global_address(g) == handle
                }) else {
                    return E_INVALIDARG;
                };
                let address = ole_format_block(process, state, cf);
                if address == 0 {
                    return E_OUTOFMEMORY;
                }
                let source = state.globals.iter().position(|g| {
                    g.used && global_address(g) == address
                }).unwrap();
                let size = state.globals[source].size;
                if size > state.globals[block].size {
                    global_free_record(state, source);
                    return E_OUTOFMEMORY;
                }
                let mut bounce = [0u8; 8192];
                let mut done = 0usize;
                while done < size {
                    let n = (size - done).min(bounce.len());
                    copy_from_user(process, address + done as u64,
                                   &mut bounce[..n]);
                    copy_to_user(process, handle + done as u64,
                                 &bounce[..n]);
                    done += n;
                }
                global_free_record(state, source);
                S_OK
            } else {
                DV_E_TYMED
            }
        }
        746 => { // QueryGetData(formatetc*)
            let Some((cf, aspect, lindex, tymed)) =
                ole_read_formatetc(process, a[1])
            else {
                return E_POINTER;
            };
            ole_query_format(cf, aspect, lindex, tymed)
        }
        747 => { // GetCanonicalFormatEtc(in, out)
            let Some((cf, aspect, lindex, tymed)) =
                ole_read_formatetc(process, a[1])
            else {
                return E_POINTER;
            };
            if a[2] == 0 {
                return E_POINTER;
            }
            let format = OleFormat { cf, tymed };
            if !ole_write_formatetc(process, a[2], format) {
                return E_POINTER;
            }
            let _ = (aspect, lindex);
            DATA_S_SAMEFORMATETC
        }
        748 => ole_set_data(process, state, a),
        749 => { // EnumFormatEtc(direction, out)
            if a[2] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[2], 0);
            if a[1] as u32 != 1 {
                serial::write(b"ole: EnumFormatEtc DATADIR_SET refused, the clipboard object serves what it holds\n");
                return E_NOTIMPL;
            }
            if dx().objects[OLE_ENUM_FORMATS].used {
                dx_addref(OLE_ENUM_FORMATS);
                if gfx_out(process, a[2], dx_address(OLE_ENUM_FORMATS)) {
                    return S_OK;
                }
                return E_POINTER;
            }
            unsafe { *ptr::addr_of_mut!(OLE_ENUM_AT) = 0; }
            let address = gfx_make(process, OLE_ENUM_FORMATS, OLE_DATA);
            if gfx_out(process, a[2], address) { S_OK } else { E_POINTER }
        }
        750 | 752 => {
            serial::write(b"ole: data advise refused, no advise sink is called back\n");
            OLE_E_ADVISENOTSUPPORTED
        }
        751 => OLE_E_ADVISENOTSUPPORTED,
        _ => E_NOTIMPL,
    }
}

/// IDataObject::SetData: the program hands the clipboard one
/// format, through the same stores and checks as
/// SetClipboardData.  With release set, the medium is freed
/// after the copy, as the contract says.
fn ole_set_data(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let Some((cf, aspect, lindex, _tymed)) =
        ole_read_formatetc(process, a[1])
    else {
        return E_POINTER;
    };
    if aspect != 1 {
        return DV_E_DVASPECT;
    }
    if lindex != -1 {
        return DV_E_FORMATETC;
    }
    if a[2] == 0 {
        return E_POINTER;
    }
    let medium_tymed = gfx_get32(process, a[2]).unwrap_or(0);
    let handle = gfx_get64(process, a[2] + 8).unwrap_or(0);
    let release = a[3] != 0;
    // Gather the bytes first, whole, before anything changes.
    // A static bounce, never half a megabyte of kernel stack.
    static mut OLE_SET_BOUNCE: [u8; OLE_STREAM_MAX] =
        [0; OLE_STREAM_MAX];
    let bytes = unsafe { &mut *ptr::addr_of_mut!(OLE_SET_BOUNCE) };
    let size = if medium_tymed == TYMED_HGLOBAL {
        let Some(block) = state.globals.iter().position(|g| {
            g.used && !g.clipboard && global_address(g) == handle
        }) else {
            return E_INVALIDARG;
        };
        let size = state.globals[block].size;
        if size > bytes.len()
            || !copy_from_user(process, handle, &mut bytes[..size])
        {
            return E_POINTER;
        }
        if release {
            global_free_record(state, block);
        }
        size
    } else if medium_tymed == TYMED_ISTREAM {
        let Some(index) = dx_object(process, handle)
            .and_then(ole_stream_index)
        else {
            return E_INVALIDARG;
        };
        let stream = ole_stream_state(index);
        let size = stream.len.saturating_sub(stream.pos);
        bytes[..size].copy_from_slice(
            &ole_stream_pool(index)[stream.pos..stream.pos + size]);
        if release {
            if let Some(slot) = dx_object(process, handle) {
                dx_release(process, slot);
            }
        }
        size
    } else {
        return DV_E_TYMED;
    };
    let bytes = &bytes[..size];
    match cf {
        CF_UNICODETEXT => {
            // UTF-16 -> UTF-8 into the one clipboard.
            let mut text = [0u8; CLIPBOARD_MAX];
            let mut len = 0usize;
            let mut at = 0usize;
            let units = size / 2;
            while at < units {
                let unit = u16::from_le_bytes(
                    [bytes[at * 2], bytes[at * 2 + 1]]) as u32;
                if unit == 0 {
                    break;
                }
                let scalar = if (0xd800..0xdc00).contains(&unit) {
                    if at + 1 >= units {
                        return E_INVALIDARG;
                    }
                    let low = u16::from_le_bytes(
                        [bytes[(at + 1) * 2], bytes[(at + 1) * 2 + 1]])
                        as u32;
                    if !(0xdc00..0xe000).contains(&low) {
                        return E_INVALIDARG;
                    }
                    at += 1;
                    0x10000 + ((unit - 0xd800) << 10) + (low - 0xdc00)
                } else {
                    unit
                };
                at += 1;
                if scalar == 0x0d {
                    continue; // CRLF becomes the clipboard's LF
                }
                let mut encoded = [0u8; 4];
                let n = encode_utf8(scalar, &mut encoded);
                if len + n > CLIPBOARD_MAX {
                    return E_OUTOFMEMORY;
                }
                text[len..len + n].copy_from_slice(&encoded[..n]);
                len += n;
            }
            if clipboard_set(&text[..len]) { S_OK } else { E_OUTOFMEMORY }
        }
        CF_TEXT => {
            let mut text = [0u8; CLIPBOARD_MAX];
            let mut len = 0usize;
            for &b in bytes {
                if b == 0 {
                    break;
                }
                if b == b'\r' {
                    continue;
                }
                if !(b == b'\n' || b == b'\t' || (0x20..0x7f).contains(&b))
                {
                    return E_INVALIDARG;
                }
                if b == b'\t' {
                    if len + 4 > CLIPBOARD_MAX {
                        return E_OUTOFMEMORY;
                    }
                    text[len..len + 4].copy_from_slice(b"    ");
                    len += 4;
                } else {
                    if len >= CLIPBOARD_MAX {
                        return E_OUTOFMEMORY;
                    }
                    text[len] = b;
                    len += 1;
                }
            }
            if clipboard_set(&text[..len]) { S_OK } else { E_OUTOFMEMORY }
        }
        CF_DIB => {
            if size < 40 {
                return E_INVALIDARG;
            }
            let (w, height) = (dword(bytes, 4) as i32,
                               dword(bytes, 8) as i32);
            let planes = u16::from_le_bytes(bytes[12..14].try_into().unwrap());
            let bpp = u16::from_le_bytes(bytes[14..16].try_into().unwrap())
                as i32;
            let h = height.checked_abs().unwrap_or(0);
            if dword(bytes, 0) != 40 || planes != 1
                || !matches!(bpp, 24 | 32) || dword(bytes, 16) != 0
                || !(1..=GUI_BITMAP_STRIDE as i32).contains(&w)
                || !(1..=GUI_BITMAP_H as i32).contains(&h)
            {
                return E_INVALIDARG;
            }
            let stride = ((w * bpp + 31) / 32 * 4) as usize;
            if size < 40 + stride * h as usize {
                return E_INVALIDARG;
            }
            for i in 0..h {
                let y = if height < 0 { i } else { h - 1 - i } as usize;
                let row = &bytes[40 + i as usize * stride..];
                let out = unsafe { &mut *ptr::addr_of_mut!(CLIPBOARD_PIXELS) };
                for x in 0..w as usize {
                    let at = x * (bpp as usize / 8);
                    out[y * GUI_BITMAP_STRIDE + x] = 0xff00_0000
                        | (row[at + 2] as u32) << 16
                        | (row[at + 1] as u32) << 8 | row[at] as u32;
                }
            }
            unsafe {
                *ptr::addr_of_mut!(CLIPBOARD_IMAGE) = Some((w, h));
                *ptr::addr_of_mut!(CLIPBOARD_SEQ) =
                    (*ptr::addr_of!(CLIPBOARD_SEQ)).wrapping_add(1);
            }
            clipboard_history_push_image();
            S_OK
        }
        CF_HDROP => {
            // parse_hdrop wants the block in user memory shape;
            // the bytes are already gathered, so parse them here
            // by the same rules through a bounce block.
            let Some(block) = global_alloc(process, state, size, 0)
            else {
                return E_OUTOFMEMORY;
            };
            let address = global_address(&state.globals[block]);
            copy_to_user(process, address, bytes);
            let parsed = hdrop_block(process, state, address);
            global_free_record(state, block);
            let Some((paths, lens, count, wide)) = parsed else {
                return E_INVALIDARG;
            };
            clipboard_files_store(&paths[..count], &lens[..count], wide);
            let cut = unsafe {
                *ptr::addr_of!(CLIPBOARD_DROP_EFFECT) == Some(2)
            };
            clipboard_history_push_files(&paths[..count],
                                         &lens[..count], cut, wide);
            S_OK
        }
        CF_PREFERRED_DROP_EFFECT => {
            if size < 4
                || !matches!(u32::from_le_bytes(bytes[..4].try_into().unwrap()),
                             1 | 2 | 5)
            {
                return E_INVALIDARG;
            }
            unsafe {
                *ptr::addr_of_mut!(CLIPBOARD_DROP_EFFECT) =
                    Some(u32::from_le_bytes(bytes[..4].try_into().unwrap()));
            }
            clipboard_files_changed();
            S_OK
        }
        _ => DV_E_FORMATETC,
    }
}

fn encode_utf8(scalar: u32, out: &mut [u8; 4]) -> usize {
    if scalar < 0x80 {
        out[0] = scalar as u8;
        1
    } else if scalar < 0x800 {
        out[0] = 0xc0 | (scalar >> 6) as u8;
        out[1] = 0x80 | (scalar & 0x3f) as u8;
        2
    } else if scalar < 0x10000 {
        out[0] = 0xe0 | (scalar >> 12) as u8;
        out[1] = 0x80 | ((scalar >> 6) & 0x3f) as u8;
        out[2] = 0x80 | (scalar & 0x3f) as u8;
        3
    } else {
        out[0] = 0xf0 | (scalar >> 18) as u8;
        out[1] = 0x80 | ((scalar >> 12) & 0x3f) as u8;
        out[2] = 0x80 | ((scalar >> 6) & 0x3f) as u8;
        out[3] = 0x80 | (scalar & 0x3f) as u8;
        4
    }
}

fn ole_enum_call(process: usize, operation: u64, a: &[u64; 12]) -> u64 {
    let (formats, count) = ole_clipboard_formats();
    match operation {
        753 => { // Next(celt, formats, fetched*)
            let wanted = a[1] as u32 as usize;
            if wanted == 0 || a[2] == 0 {
                return E_INVALIDARG;
            }
            let at = unsafe { *ptr::addr_of!(OLE_ENUM_AT) };
            let mut done = 0usize;
            while done < wanted && at + done < count {
                if !ole_write_formatetc(process,
                                        a[2] + (done * 32) as u64,
                                        formats[at + done]) {
                    return E_POINTER;
                }
                done += 1;
            }
            unsafe {
                *ptr::addr_of_mut!(OLE_ENUM_AT) = at + done;
            }
            if a[3] != 0 && !gfx_put32(process, a[3], done as u32) {
                return E_POINTER;
            }
            if done == wanted { S_OK } else { 1 } // S_FALSE
        }
        754 => { // Skip(celt)
            let at = unsafe { *ptr::addr_of!(OLE_ENUM_AT) };
            let next = at + a[1] as u32 as usize;
            unsafe {
                *ptr::addr_of_mut!(OLE_ENUM_AT) = next.min(count);
            }
            if next <= count { S_OK } else { 1 }
        }
        755 => {
            unsafe { *ptr::addr_of_mut!(OLE_ENUM_AT) = 0; }
            S_OK
        }
        756 => { // Clone(out): the one enumerator, reset shared
            if a[1] == 0 {
                return E_POINTER;
            }
            dx_addref(OLE_ENUM_FORMATS);
            if gfx_out(process, a[1], dx_address(OLE_ENUM_FORMATS)) {
                S_OK
            } else {
                E_POINTER
            }
        }
        _ => E_NOTIMPL,
    }
}

fn ole_call(process: usize, state: &mut State, operation: u64,
            slot: usize, a: &[u64; 12]) -> u64 {
    if slot == OLE_DATA {
        ole_data_call(process, state, operation, a)
    } else if slot == OLE_ENUM_FORMATS {
        ole_enum_call(process, operation, a)
    } else {
        ole_stream_call(process, state, operation, slot, a)
    }
}

// ---- plain OLE functions ----------------------------------------------------

fn ole_plain(process: usize, state: &mut State, operation: u64,
             a: &[u64; 12]) -> u64 {
    match operation {
        414 => { // OleInitialize(reserved)
            if a[0] != 0 {
                return E_INVALIDARG;
            }
            state.com_count += 1;
            if state.com_count > 1 { 1 } else { S_OK }
        }
        415 => { // OleUninitialize
            state.com_count = state.com_count.saturating_sub(1);
            S_OK
        }
        416 => { // OleGetClipboard(out)
            if a[0] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[0], 0);
            if !gfx_claim(process) {
                return gfx_refused(b"OleGetClipboard");
            }
            let address = gfx_make(process, OLE_DATA, DX_NONE);
            if gfx_out(process, a[0], address) { S_OK } else { E_POINTER }
        }
        417 => { // OleSetClipboard(data object)
            if a[0] == 0 {
                // Clearing through OLE: the whole clipboard goes.
                clipboard_clear();
                return S_OK;
            }
            if dx_object(process, a[0]) == Some(OLE_DATA) {
                // Flow's own object: what it serves is already
                // the clipboard, materialised.
                return S_OK;
            }
            serial::write(b"ole: OleSetClipboard refused, a program-supplied data object cannot be called back\n");
            E_NOTIMPL
        }
        418 => { // OleIsCurrentClipboard(data object)
            if dx_object(process, a[0]) == Some(OLE_DATA)
                && dx().objects[OLE_DATA].used
            {
                S_OK
            } else {
                1 // S_FALSE
            }
        }
        419 => S_OK, // OleFlushClipboard: already materialised
        420 => { // ReleaseStgMedium(medium*)
            if a[0] == 0 {
                return E_POINTER;
            }
            let tymed = gfx_get32(process, a[0]).unwrap_or(0);
            let handle = gfx_get64(process, a[0] + 8).unwrap_or(0);
            let unk = gfx_get64(process, a[0] + 16).unwrap_or(0);
            if unk != 0 {
                if let Some(slot) = dx_object(process, unk) {
                    dx_release(process, slot);
                }
            } else {
                match tymed {
                    TYMED_HGLOBAL => {
                        if let Some(block) = state.globals.iter()
                            .position(|g| {
                                g.used && global_address(g) == handle
                            })
                        {
                            global_free_record(state, block);
                        }
                    }
                    TYMED_ISTREAM => {
                        if let Some(slot) = dx_object(process, handle) {
                            dx_release(process, slot);
                        }
                    }
                    TYMED_GDI => {
                        if let Some(slot) =
                            find_bitmap(&state.gui, handle)
                        {
                            state.gui.bitmaps[slot] = NO_BITMAP;
                            release_gdi_surface(slot);
                        }
                    }
                    _ => {}
                }
            }
            // The medium is spent, as the contract leaves it.
            ole_write_medium(process, a[0], 0, 0);
            S_OK
        }
        421 => { // CoTaskMemAlloc(cb)
            let size = a[0] as usize;
            if size == 0 || size > OLE_STREAM_MAX {
                return 0;
            }
            if !gfx_claim(process) {
                return 0;
            }
            match global_alloc(process, state, size, 0) {
                Some(block) => global_address(&state.globals[block]),
                None => 0,
            }
        }
        422 => { // CoTaskMemFree(pv)
            if a[0] != 0 {
                if let Some(block) = state.globals.iter().position(|g| {
                    g.used && global_address(g) == a[0]
                }) {
                    global_free_record(state, block);
                }
            }
            S_OK
        }
        423 => { // CoTaskMemRealloc(pv, cb)
            let size = a[1] as usize;
            if size == 0 {
                if a[0] != 0 {
                    if let Some(block) = state.globals.iter()
                        .position(|g| {
                            g.used && global_address(g) == a[0]
                        })
                    {
                        global_free_record(state, block);
                    }
                }
                return 0;
            }
            if size > OLE_STREAM_MAX {
                return 0;
            }
            let Some(block) = global_alloc(process, state, size, 0)
            else {
                return 0;
            };
            let address = global_address(&state.globals[block]);
            if a[0] != 0 {
                if let Some(old) = state.globals.iter().position(|g| {
                    g.used && global_address(g) == a[0]
                }) {
                    let copy = state.globals[old].size.min(size);
                    let mut bounce = [0u8; 8192];
                    let mut done = 0usize;
                    while done < copy {
                        let n = (copy - done).min(bounce.len());
                        copy_from_user(process, a[0] + done as u64,
                                       &mut bounce[..n]);
                        copy_to_user(process, address + done as u64,
                                     &bounce[..n]);
                        done += n;
                    }
                    global_free_record(state, old);
                }
            }
            address
        }
        424 => { // CreateStreamOnHGlobal(hglobal, deleteOnRelease, out)
            if a[2] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[2], 0);
            if !gfx_claim(process) {
                return gfx_refused(b"CreateStreamOnHGlobal");
            }
            let (mut stream, bytes) = (NO_OLE_STREAM, 0usize);
            stream.kind = 2;
            stream.delete_on_release = a[1] != 0;
            if a[0] == 0 {
                // A fresh growable block, bounded like the pool.
                let Some(block) =
                    global_alloc(process, state, OLE_STREAM_MAX, 0)
                else {
                    return E_OUTOFMEMORY;
                };
                stream.block = block as i32;
                return ole_make_stream(process, false, stream, &[], a[2]);
            }
            let Some(block) = state.globals.iter().position(|g| {
                g.used && global_address(g) == a[0]
            }) else {
                return E_INVALIDARG;
            };
            let size = state.globals[block].size;
            if size > OLE_STREAM_MAX {
                serial::write(b"ole: CreateStreamOnHGlobal refused, block over 512 KiB\n");
                return E_OUTOFMEMORY;
            }
            stream.block = block as i32;
            let mut bounce = [0u8; 8192];
            let result = ole_make_stream(process, false, stream, &[],
                                         a[2]);
            if result != S_OK {
                return result;
            }
            // Fill the pool from the block, whole.
            let slot = dx_object(process,
                                 gfx_get64(process, a[2]).unwrap_or(0))
                .unwrap_or(OLE_STREAMS);
            let index = ole_stream_index(slot).unwrap_or(0);
            let mut done = 0usize;
            while done < size {
                let n = (size - done).min(bounce.len());
                copy_from_user(process, a[0] + done as u64,
                               &mut bounce[..n]);
                ole_stream_pool(index)[done..done + n]
                    .copy_from_slice(&bounce[..n]);
                done += n;
            }
            unsafe {
                (*ptr::addr_of_mut!(OLE_STREAMS_STATE))[index].len = size;
            }
            let _ = bytes;
            S_OK
        }
        425 => { // GetHGlobalFromStream(stream, out)
            if a[1] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[1], 0);
            let Some(index) = dx_object(process, a[0])
                .and_then(ole_stream_index)
            else {
                return E_INVALIDARG;
            };
            let stream = ole_stream_state(index);
            if stream.kind != 2 || stream.block < 0 {
                serial::write(b"ole: GetHGlobalFromStream refused, not an HGLOBAL stream\n");
                return E_INVALIDARG;
            }
            ole_stream_flush(process, state, index);
            let block = stream.block as usize;
            if block >= state.globals.len() || !state.globals[block].used {
                return E_INVALIDARG;
            }
            let address = global_address(&state.globals[block]);
            if gfx_out(process, a[1], address) { S_OK } else { E_POINTER }
        }
        426 => { // SHCreateMemStream(init, size) -> IStream*
            if !gfx_claim(process) {
                return 0;
            }
            let size = a[1] as u32 as usize;
            if size > OLE_STREAM_MAX || (size > 0 && a[0] == 0) {
                return 0;
            }
            let Some(free) = gfx_free_slot(OLE_STREAMS..CLASS_FACTORY_WIC)
            else {
                return 0;
            };
            let index = ole_stream_index(free).unwrap();
            if size > 0 {
                let mut bounce = [0u8; 8192];
                let mut done = 0usize;
                while done < size {
                    let n = (size - done).min(bounce.len());
                    if !copy_from_user(process, a[0] + done as u64,
                                       &mut bounce[..n]) {
                        return 0;
                    }
                    ole_stream_pool(index)[done..done + n]
                        .copy_from_slice(&bounce[..n]);
                    done += n;
                }
            }
            let mut stream = NO_OLE_STREAM;
            stream.len = size;
            unsafe {
                (*ptr::addr_of_mut!(OLE_STREAMS_STATE))[index] = stream;
            }
            gfx_make(process, free, DX_NONE)
        }
        427 => { // SHCreateStreamOnFileW(name, mode, out)
            let mut raw = [0u8; 64];
            let Ok(n) = wide_path(process, a[0], &mut raw) else {
                return STG_E_FILENOTFOUND;
            };
            if !gfx_claim(process) {
                return gfx_refused(b"SHCreateStreamOnFileW");
            }
            ole_open_file_stream(process, state, false, &raw[..n],
                                 a[1] as u32, a[1] as u32 & 0x1000 != 0,
                                 a[2])
        }
        428 => { // SHCreateStreamOnFileEx(name, mode, attrs, create,
            // template, out)
            if a[4] != 0 {
                serial::write(b"ole: SHCreateStreamOnFileEx template refused\n");
                return E_NOTIMPL;
            }
            let mut raw = [0u8; 64];
            let Ok(n) = wide_path(process, a[0], &mut raw) else {
                return STG_E_FILENOTFOUND;
            };
            if !gfx_claim(process) {
                return gfx_refused(b"SHCreateStreamOnFileEx");
            }
            ole_open_file_stream(process, state, false, &raw[..n],
                                 a[1] as u32, a[3] != 0, a[5])
        }
        825..=827 => ole_storage_plain(process, state, operation, a),
        _ => E_NOTIMPL,
    }
}

