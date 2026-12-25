// ---- OLE drag and drop -----------------------------------------------------
//
// The real modal loop, bounded and stated.  A program registers
// an IDropTarget with RegisterDragDrop and starts a drag with
// DoDragDrop; both interfaces are the program's own COM objects
// and Flow really calls them back in ring 3 -- IDropSource::
// QueryContinueDrag and GiveFeedback from the DoDragDrop stub,
// IDropTarget::DragEnter/DragOver/DragLeave/Drop from the
// target's GetMessage stub, the way a Windows STA thread receives
// them.  The IDataObject a source hands over is asked for its
// data by that same stub (CF_UNICODETEXT, CF_TEXT, CF_HDROP and
// Preferred DropEffect, HGLOBAL mediums), so a program-supplied
// object, the clipboard object and an SHCreateDataObject object
// all travel the same honest path; the target receives a Flow
// IDataObject over exactly the bytes that were extracted, never
// a promise of formats that are not there.
//
// Targets are the other program's registered window and Flow's
// own Files (files copy/move into the folder under the pointer;
// text lands as a new text file there), and Files itself is a
// source onto a registered program, with the move effect really
// removing the sources after a successful Drop.  Escape or the
// source answering DRAGDROP_S_CANCEL cancels with DragLeave and
// nothing changed; letting go asks QueryContinueDrag, and only
// DRAGDROP_S_DROP drops.  Bounds: text 4096 UTF-16 units, sixteen
// file paths, one drag at a time, the top-level window only.

const DRAGDROP_S_DROP: u64 = 0x0004_0100;
const DRAGDROP_S_CANCEL: u64 = 0x0004_0101;
const DRAGDROP_E_NOTREGISTERED: u64 = 0x8004_0100;
const DRAGDROP_E_ALREADYREGISTERED: u64 = 0x8004_0101;
const DROPEFFECT_NONE: u32 = 0;
const DROPEFFECT_COPY: u32 = 1;
const DROPEFFECT_MOVE: u32 = 2;
const DROPEFFECT_LINK: u32 = 4;
const DRAG_TEXT_MAX: usize = 4096;
/// The target-side IDataObject proxy and its enumerator live in
/// the target's command-line page, past the NMHDR scratch.
const DRAG_PROXY: u64 = pe::COMMAND_LINE + 0xc00;
const DRAG_PROXY_ENUM: u64 = pe::COMMAND_LINE + 0xc40;

#[derive(Clone, Copy)]
pub struct DragPayload {
    pub has_text: bool,
    pub text: [u16; DRAG_TEXT_MAX],
    pub text_len: usize,
    pub paths: [[u8; 64]; CLIPBOARD_FILE_MAX],
    pub lens: [usize; CLIPBOARD_FILE_MAX],
    pub file_count: usize,
    pub preferred: u32, // 0 none stated
}
const NO_DRAG_PAYLOAD: DragPayload = DragPayload {
    has_text: false, text: [0; DRAG_TEXT_MAX], text_len: 0,
    paths: [[0; 64]; CLIPBOARD_FILE_MAX],
    lens: [0; CLIPBOARD_FILE_MAX], file_count: 0, preferred: 0,
};

#[derive(Clone, Copy, PartialEq)]
enum DragTarget {
    None,
    Program(usize),
    Files,
}

#[derive(Clone, Copy)]
struct DragSession {
    active: bool,
    /// Source program slot, or -1 for Flow's Files.
    source: i32,
    allowed: u32,
    effect: u32,
    target: DragTarget,
    x: i32,
    y: i32,
    key_state: u32,
    escape: bool,
    button_up: bool,
    /// The source stub has been asked QueryContinueDrag for the
    /// current escape/button/key state and answered continue.
    continue_asked: u32,
    feedback_effect: u32,
    feedback_sent: bool,
    /// Pending IDropTarget event: 0 none, 1 enter, 2 over,
    /// 3 leave, 4 drop.  One at a time; a newer over replaces an
    /// undelivered over, never an enter/leave/drop.
    pending_event: u8,
    pending_slot: i32,
    pending_x: i32,
    pending_y: i32,
    pending_key: u32,
    pending_effect: u32,
    callback_busy: bool,
    /// 0 dragging, 1 drop asked of a program target, 2 drop
    /// asked of Files (the desktop performs it), 3 finished.
    phase: u8,
    result_code: u64,
    result_effect: u32,
    /// Files-source result waiting for the desktop to collect.
    files_result: bool,
}
const NO_DRAG_SESSION: DragSession = DragSession {
    active: false, source: -1, allowed: 0, effect: 0,
    target: DragTarget::None, x: 0, y: 0, key_state: 0,
    escape: false, button_up: false, continue_asked: u32::MAX,
    feedback_effect: 0, feedback_sent: false, pending_event: 0,
    pending_slot: -1, pending_x: 0, pending_y: 0, pending_key: 0,
    pending_effect: 0, callback_busy: false, phase: 0,
    result_code: DRAGDROP_S_CANCEL, result_effect: 0,
    files_result: false,
};

static mut DRAG_SESSION: DragSession = NO_DRAG_SESSION;
static mut DRAG_PAYLOAD: DragPayload = NO_DRAG_PAYLOAD;
/// SHCreateDataObject payloads, one per drag data slot.
static mut DRAG_CREATED: [DragPayload; 2] =
    [NO_DRAG_PAYLOAD; 2];
static mut DRAG_CREATED_ENUM_AT: [usize; 2] = [0; 2];

fn drag_session() -> &'static mut DragSession {
    unsafe { &mut *ptr::addr_of_mut!(DRAG_SESSION) }
}
fn drag_payload() -> &'static mut DragPayload {
    unsafe { &mut *ptr::addr_of_mut!(DRAG_PAYLOAD) }
}

fn drag_write_descriptor(process: usize, at: u64,
                         descriptor: &[u64]) -> bool {
    let mut raw = [0u8; 80];
    for (i, value) in descriptor.iter().enumerate() {
        raw[i * 8..i * 8 + 8].copy_from_slice(&value.to_le_bytes());
    }
    copy_to_user(process, at, &raw[..descriptor.len() * 8])
}

fn drag_finish(code: u64, effect: u32) {
    let session = drag_session();
    session.phase = 3;
    session.result_code = code;
    session.result_effect = effect;
    session.effect = effect;
    if session.source < 0 {
        session.files_result = true;
    }
    serial::write(b"ole drag: finished code=");
    serial::num(code);
    serial::write(b" effect=");
    serial::num(effect as u64);
    serial::write(b"\n");
}

fn drag_queue_event(event: u8, slot: usize) {
    let session = drag_session();
    // An undelivered DragOver is replaced by anything newer; an
    // undelivered enter/leave/drop is never silently dropped --
    // the pointer simply waits for the target's message loop.
    if session.pending_event != 0 && session.pending_event != 2
        && event == 2
    {
        return;
    }
    session.pending_event = event;
    session.pending_slot = slot as i32;
    session.pending_x = session.x;
    session.pending_y = session.y;
    session.pending_key = session.key_state;
    session.pending_effect = session.allowed;
}

/// A program ended: a drag it sourced or was targeted by is
/// cancelled whole, and its registration dies with it.
fn drag_reset_process(slot: usize) {
    let session = drag_session();
    if session.active
        && (session.source == slot as i32
            || session.target == DragTarget::Program(slot)
            || session.pending_slot == slot as i32)
    {
        serial::write(b"ole drag: cancelled, a program ended\n");
        *session = NO_DRAG_SESSION;
        *drag_payload() = NO_DRAG_PAYLOAD;
    }
    let state = state();
    state.drop_target = 0;
    state.drag_enum_at = 0;
}

/// Is this COM object pointer believable: a vtable in the
/// caller's memory whose named methods are executable code?
fn drag_com_object_ok(process: usize, object: u64,
                      methods: &[u64]) -> bool {
    if object == 0 {
        return false;
    }
    let mut raw = [0u8; 8];
    if !copy_from_user(process, object, &mut raw) {
        return false;
    }
    let vtable = u64::from_le_bytes(raw);
    if vtable == 0 {
        return false;
    }
    methods.iter().all(|&index| {
        let mut entry = [0u8; 8];
        copy_from_user(process, vtable + index * 8, &mut entry)
            && pe_executable(process, u64::from_le_bytes(entry))
    })
}

fn drag_method_address(process: usize, object: u64, index: u64)
    -> u64
{
    let mut raw = [0u8; 8];
    if !copy_from_user(process, object, &mut raw) {
        return 0;
    }
    let vtable = u64::from_le_bytes(raw);
    let mut entry = [0u8; 8];
    if !copy_from_user(process, vtable + index * 8, &mut entry) {
        return 0;
    }
    u64::from_le_bytes(entry)
}

// ---- the payload as an IDataObject -----------------------------------------

fn drag_payload_formats(payload: &DragPayload)
    -> ([OleFormat; 4], usize)
{
    let mut formats = [OleFormat { cf: 0, tymed: 0 }; 4];
    let mut count = 0;
    if payload.has_text {
        formats[count] =
            OleFormat { cf: CF_UNICODETEXT, tymed: TYMED_HGLOBAL };
        count += 1;
        if payload.text[..payload.text_len]
            .iter().all(|&u| u < 0x80)
        {
            formats[count] =
                OleFormat { cf: CF_TEXT, tymed: TYMED_HGLOBAL };
            count += 1;
        }
    }
    if payload.file_count > 0 {
        formats[count] =
            OleFormat { cf: CF_HDROP, tymed: TYMED_HGLOBAL };
        count += 1;
        if payload.preferred != 0 {
            formats[count] = OleFormat {
                cf: CF_PREFERRED_DROP_EFFECT, tymed: TYMED_HGLOBAL,
            };
            count += 1;
        }
    }
    (formats, count)
}

fn drag_payload_block(process: usize, state: &mut State,
                      payload: &DragPayload, cf: u32) -> u64 {
    match cf {
        CF_UNICODETEXT if payload.has_text => {
            let Some(block) = global_alloc(
                process, state, (payload.text_len + 1) * 2, 0)
            else {
                return 0;
            };
            let address = global_address(&state.globals[block]);
            let mut raw = [0u8; 1024];
            let mut done = 0usize;
            while done <= payload.text_len {
                let n = (payload.text_len + 1 - done).min(512);
                for i in 0..n {
                    let unit = if done + i < payload.text_len {
                        payload.text[done + i]
                    } else {
                        0
                    };
                    raw[i * 2..i * 2 + 2]
                        .copy_from_slice(&unit.to_le_bytes());
                }
                copy_to_user(process, address + (done * 2) as u64,
                             &raw[..n * 2]);
                done += n;
            }
            address
        }
        CF_TEXT if payload.has_text => {
            let Some(block) = global_alloc(
                process, state, payload.text_len + 1, 0)
            else {
                return 0;
            };
            let address = global_address(&state.globals[block]);
            let mut raw = [0u8; 512];
            let mut done = 0usize;
            while done <= payload.text_len {
                let n = (payload.text_len + 1 - done).min(512);
                for i in 0..n {
                    raw[i] = if done + i < payload.text_len {
                        payload.text[done + i] as u8
                    } else {
                        0
                    };
                }
                copy_to_user(process, address + done as u64,
                             &raw[..n]);
                done += n;
            }
            address
        }
        CF_HDROP if payload.file_count > 0 => {
            let chars: usize = (0..payload.file_count)
                .map(|i| payload.lens[i] + 4).sum::<usize>() + 1;
            let Some(block) =
                global_alloc(process, state, 20 + chars * 2, 0)
            else {
                return 0;
            };
            let address = global_address(&state.globals[block]);
            let mut head = [0u8; 20];
            head[0..4].copy_from_slice(&20u32.to_le_bytes());
            head[16..20].copy_from_slice(&1u32.to_le_bytes());
            copy_to_user(process, address, &head);
            let mut at = address + 20;
            for i in 0..payload.file_count {
                let mut name = [0u8; 64];
                name[..3].copy_from_slice(b"C:\\");
                for (j, &b) in payload.paths[i][..payload.lens[i]]
                    .iter().enumerate()
                {
                    name[3 + j] = if b == b'/' { b'\\' } else { b };
                }
                let n = 3 + payload.lens[i];
                let mut out = [0u8; 130];
                for (j, &b) in name[..n].iter().enumerate() {
                    out[j * 2] = b;
                }
                copy_to_user(process, at, &out[..(n + 1) * 2]);
                at += ((n + 1) * 2) as u64;
            }
            address
        }
        CF_PREFERRED_DROP_EFFECT if payload.preferred != 0 => {
            let Some(block) = global_alloc(process, state, 4, 0)
            else {
                return 0;
            };
            let address = global_address(&state.globals[block]);
            copy_to_user(process, address,
                         &payload.preferred.to_le_bytes());
            address
        }
        _ => 0,
    }
}

/// IDataObject / IEnumFORMATETC over one payload.  `enum_at` is
/// the enumerator position for the proxy or created object.
fn drag_data_method(process: usize, state: &mut State,
                    operation: u64, payload: &DragPayload,
                    enum_at: &mut usize, a: &[u64; 12]) -> u64 {
    let (formats, count) = drag_payload_formats(payload);
    match operation {
        744 => { // GetData(formatetc, stgmedium)
            let Some((cf, aspect, lindex, tymed)) =
                ole_read_formatetc(process, a[1])
            else {
                return E_POINTER;
            };
            if aspect != 1 {
                return DV_E_DVASPECT;
            }
            if lindex != -1
                || !formats[..count].iter().any(|f| f.cf == cf)
            {
                return DV_E_FORMATETC;
            }
            if tymed & TYMED_HGLOBAL == 0 {
                return DV_E_TYMED;
            }
            if a[2] == 0 {
                return E_POINTER;
            }
            let address = drag_payload_block(process, state, payload, cf);
            if address == 0 {
                return E_OUTOFMEMORY;
            }
            let mut medium = [0u8; 24];
            medium[0..4]
                .copy_from_slice(&TYMED_HGLOBAL.to_le_bytes());
            medium[8..16].copy_from_slice(&address.to_le_bytes());
            if copy_to_user(process, a[2], &medium) {
                S_OK
            } else {
                E_POINTER
            }
        }
        745 => E_NOTIMPL, // GetDataHere
        746 => { // QueryGetData
            let Some((cf, aspect, lindex, tymed)) =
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
            match formats[..count].iter().find(|f| f.cf == cf) {
                Some(format) if tymed & format.tymed != 0 => S_OK,
                Some(_) => DV_E_TYMED,
                None => DV_E_FORMATETC,
            }
        }
        747 => DATA_S_SAMEFORMATETC, // GetCanonicalFormatEtc
        748 => E_NOTIMPL, // SetData: the payload is what it is
        749 => { // EnumFormatEtc(direction, out)
            if a[1] as u32 != 1 {
                return E_NOTIMPL;
            }
            if a[2] == 0 {
                return E_POINTER;
            }
            *enum_at = 0;
            // The proxy enumerator in the caller's own page.
            let vtable = pe::COM_VTABLES + VT_OLE_ENUM_FORMATS;
            if copy_to_user(process, DRAG_PROXY_ENUM,
                            &vtable.to_le_bytes())
                && gfx_out(process, a[2], DRAG_PROXY_ENUM)
            {
                S_OK
            } else {
                E_POINTER
            }
        }
        750 => OLE_E_ADVISENOTSUPPORTED,
        751 | 752 => E_NOTIMPL,
        753 => { // IEnumFORMATETC::Next(celt, rgelt, fetched)
            let wanted = a[1] as u32 as usize;
            if wanted == 0 || a[2] == 0 {
                return E_INVALIDARG;
            }
            let mut done = 0usize;
            while done < wanted && *enum_at + done < count {
                if !ole_write_formatetc(
                    process, a[2] + (done * 32) as u64,
                    formats[*enum_at + done])
                {
                    return E_POINTER;
                }
                done += 1;
            }
            *enum_at += done;
            if a[3] != 0 && !gfx_put32(process, a[3], done as u32) {
                return E_POINTER;
            }
            if done == wanted { S_OK } else { 1 }
        }
        754 => {
            let next = *enum_at + a[1] as u32 as usize;
            *enum_at = next.min(count);
            if next <= count { S_OK } else { 1 }
        }
        755 => {
            *enum_at = 0;
            S_OK
        }
        756 => { // Clone: the same proxy enumerator position
            if a[1] == 0 {
                return E_POINTER;
            }
            let vtable = pe::COM_VTABLES + VT_OLE_ENUM_FORMATS;
            if copy_to_user(process, DRAG_PROXY_ENUM,
                            &vtable.to_le_bytes())
                && gfx_out(process, a[1], DRAG_PROXY_ENUM)
            {
                S_OK
            } else {
                E_POINTER
            }
        }
        _ => E_NOTIMPL,
    }
}

/// The target-side proxy object: QueryInterface/AddRef/Release
/// and the IDataObject methods, served from the live payload.
/// Called from call_inner before the shared COM surface, because
/// the source may hold that surface while the target is asked.
fn drag_proxy_call(process: usize, state: &mut State,
                   operation: u64, a: &[u64; 12]) -> Option<u64> {
    if a[0] != DRAG_PROXY && a[0] != DRAG_PROXY_ENUM {
        return None;
    }
    if !drag_session().active {
        return Some(E_FAIL);
    }
    Some(match operation {
        100 => { // QueryInterface
            let mut iid = [0u8; 16];
            if a[1] == 0 || a[2] == 0
                || !copy_from_user(process, a[1], &mut iid)
            {
                E_POINTER
            } else if iid == IID_IUNKNOWN
                || (a[0] == DRAG_PROXY && iid == IID_DATA_OBJECT)
                || (a[0] == DRAG_PROXY_ENUM
                    && iid == IID_ENUM_FORMAT_ETC)
            {
                if gfx_out(process, a[2], a[0]) {
                    S_OK
                } else {
                    E_POINTER
                }
            } else {
                gfx_out(process, a[2], 0);
                E_NOINTERFACE
            }
        }
        101 => 2, // AddRef: the session owns the proxy
        102 => 1, // Release
        _ => {
            // Copy the payload facts the method needs without
            // holding a reference across global_alloc.
            let payload = *drag_payload();
            let mut at = state.drag_enum_at;
            let result = drag_data_method(
                process, state, operation, &payload, &mut at, a);
            state.drag_enum_at = at;
            result
        }
    })
}

/// SHCreateDataObject objects and their enumerators, on the
/// shared COM surface like every other Flow COM object.
fn drag_data_call(process: usize, state: &mut State,
                  operation: u64, slot: usize,
                  a: &[u64; 12]) -> u64 {
    if (OLE_DRAG_DATA..OLE_DRAG_ENUMS).contains(&slot) {
        let payload = unsafe {
            (*ptr::addr_of!(DRAG_CREATED))[slot - OLE_DRAG_DATA]
        };
        let mut at = 0usize;
        return drag_data_method(process, state, operation,
                                &payload, &mut at, a);
    }
    // Enumerator slots are not used by created objects (their
    // EnumFormatEtc answers with the proxy enumerator above);
    // anything landing here is refused by name.
    serial::write(b"ole drag: enumerator slot refused\n");
    E_NOTIMPL
}

fn drag_data_release(slot: usize) {
    if (OLE_DRAG_DATA..OLE_DRAG_ENUMS).contains(&slot) {
        unsafe {
            (*ptr::addr_of_mut!(DRAG_CREATED))[slot - OLE_DRAG_DATA] =
                NO_DRAG_PAYLOAD;
            (*ptr::addr_of_mut!(DRAG_CREATED_ENUM_AT))
                [slot - OLE_DRAG_DATA] = 0;
        }
    }
}

// ---- extracting a source payload ---------------------------------------------

fn drag_read_medium(process: usize, medium_at: u64)
    -> Option<u64>
{
    if medium_at == 0 {
        return None;
    }
    let mut medium = [0u8; 24];
    if !copy_from_user(process, medium_at, &mut medium) {
        return None;
    }
    if dword(&medium, 0) != TYMED_HGLOBAL {
        return None;
    }
    let address = word(&medium, 8);
    (address != 0).then_some(address)
}

fn drag_extract_text(process: usize, address: u64,
                     payload: &mut DragPayload) -> bool {
    let mut units = [0u16; DRAG_TEXT_MAX];
    let mut count = 0usize;
    while count < DRAG_TEXT_MAX {
        let mut raw = [0u8; 512];
        let want = (DRAG_TEXT_MAX - count).min(256);
        if !copy_from_user(process, address + (count * 2) as u64,
                           &mut raw[..want * 2])
        {
            return false;
        }
        let mut done = false;
        for i in 0..want {
            let unit = u16::from_le_bytes([raw[i * 2], raw[i * 2 + 1]]);
            if unit == 0 {
                done = true;
                break;
            }
            units[count] = unit;
            count += 1;
        }
        if done {
            payload.has_text = true;
            payload.text = units;
            payload.text_len = count;
            return true;
        }
    }
    serial::write(b"ole drag: text refused, over 4096 units\n");
    false
}

fn drag_extract_ansi(process: usize, address: u64,
                     payload: &mut DragPayload) -> bool {
    let mut count = 0usize;
    while count < DRAG_TEXT_MAX {
        let mut raw = [0u8; 256];
        let want = (DRAG_TEXT_MAX - count).min(256);
        if !copy_from_user(process, address + count as u64,
                           &mut raw[..want])
        {
            return false;
        }
        for &b in &raw[..want] {
            if b == 0 {
                payload.has_text = true;
                payload.text_len = count;
                return true;
            }
            if !(0x09..=0x0d).contains(&b) && !(0x20..0x7f).contains(&b)
            {
                return false;
            }
            payload.text[count] = b as u16;
            count += 1;
        }
    }
    false
}

fn drag_extract_files(process: usize, address: u64,
                      payload: &mut DragPayload) -> bool {
    static mut RAW: [u8; 8192] = [0; 8192];
    let raw = unsafe { &mut *ptr::addr_of_mut!(RAW) };
    // Read in chunks until the double NUL or the bound; a block
    // that runs past its region fails the copy and the format.
    let mut read = 0usize;
    let mut complete = false;
    while read < raw.len() {
        let want = (raw.len() - read).min(1024);
        if !copy_from_user(process, address + read as u64,
                           &mut raw[read..read + want])
        {
            break;
        }
        read += want;
        if read >= 22 {
            let wide = dword(raw, 16) != 0;
            let end = if wide {
                // Aligned to the path start: an unaligned search
                // finds the last character's high byte plus the
                // two NULs and cuts the block one byte short.
                (0..read.saturating_sub(23) / 2)
                    .find(|&i| raw[20 + i * 2..24 + i * 2]
                        == [0, 0, 0, 0])
                    .map(|i| 24 + i * 2)
            } else {
                raw[20..read].windows(2)
                    .position(|w| w == [0, 0])
                    .map(|i| 20 + i + 2)
            };
            if let Some(end) = end {
                read = end;
                complete = true;
                break;
            }
        }
    }
    if !complete {
        serial::write(b"ole drag: hdrop refused, no end in bound\n");
        return false;
    }
    match parse_hdrop(&raw[..read]) {
        Some((paths, lens, count, _)) => {
            payload.paths = paths;
            payload.lens = lens;
            payload.file_count = count;
            true
        }
        None => {
            serial::write(b"ole drag: hdrop refused, paths not accepted\n");
            false
        }
    }
}

// ---- plain and internal operations -------------------------------------------

fn drag_call(process: usize, state: &mut State, operation: u64,
             a: &[u64; 12]) -> u64 {
    match operation {
        429 => { // RegisterDragDrop(hwnd, IDropTarget*)
            if a[0] != HWND || !state.gui.exists {
                return E_INVALIDARG;
            }
            if state.drop_target != 0 {
                return DRAGDROP_E_ALREADYREGISTERED;
            }
            if !drag_com_object_ok(process, a[1], &[3, 4, 5, 6]) {
                serial::write(b"ole drag: RegisterDragDrop refused, not a drop target object\n");
                return E_INVALIDARG;
            }
            state.drop_target = a[1];
            serial::write(b"ole drag: drop target registered\n");
            S_OK
        }
        430 => { // RevokeDragDrop(hwnd)
            if a[0] != HWND || !state.gui.exists {
                return E_INVALIDARG;
            }
            if state.drop_target == 0 {
                return DRAGDROP_E_NOTREGISTERED;
            }
            state.drop_target = 0;
            S_OK
        }
        432 => {
            // Internal: the DoDragDrop stub extracted the data
            // object's formats into STGMEDIUMs on its stack and
            // hands their addresses here, with the IDropSource,
            // allowed effects and the effect out-pointer.
            // a: unicode medium, ansi medium, hdrop medium,
            //    preferred medium, source, allowed, effect ptr
            let allowed = a[5] as u32
                & (DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK);
            if allowed == 0 || a[6] == 0
                || !dword_ok(process, a[6])
            {
                return E_INVALIDARG;
            }
            if drag_session().active {
                serial::write(b"ole drag: DoDragDrop refused, a drag is already running\n");
                return E_FAIL;
            }
            if !drag_com_object_ok(process, a[4], &[3, 4]) {
                serial::write(b"ole drag: DoDragDrop refused, not a drop source object\n");
                return E_INVALIDARG;
            }
            let mut payload = NO_DRAG_PAYLOAD;
            if let Some(address) = drag_read_medium(process, a[0]) {
                drag_extract_text(process, address, &mut payload);
            }
            if !payload.has_text {
                if let Some(address) = drag_read_medium(process, a[1])
                {
                    drag_extract_ansi(process, address, &mut payload);
                }
            }
            if let Some(address) = drag_read_medium(process, a[2]) {
                drag_extract_files(process, address, &mut payload);
            }
            if let Some(address) = drag_read_medium(process, a[3]) {
                let mut raw = [0u8; 4];
                if copy_from_user(process, address, &mut raw) {
                    payload.preferred =
                        u32::from_le_bytes(raw) & allowed;
                }
            }
            if !payload.has_text && payload.file_count == 0 {
                serial::write(b"ole drag: DoDragDrop refused, no text or files in the data object\n");
                return DV_E_FORMATETC;
            }
            *drag_payload() = payload;
            let mut session = NO_DRAG_SESSION;
            session.active = true;
            session.source = active_slot() as i32;
            session.allowed = allowed;
            session.key_state = 1; // MK_LBUTTON
            *drag_session() = session;
            serial::write(b"ole drag: started text=");
            serial::num(payload.has_text as u64);
            serial::write(b" files=");
            serial::num(payload.file_count as u64);
            serial::write(b" allowed=");
            serial::num(allowed as u64);
            serial::write(b"\n");
            S_OK
        }
        433 => {
            // Internal: source stub poll.  Writes the action
            // descriptor: action, arg1, arg2, result, effect.
            // 0 yield, 1 GiveFeedback(effect), 2 QueryContinueDrag
            // (escape, key state), 3 finished (result, effect).
            let session = drag_session();
            if !session.active
                || session.source != active_slot() as i32
            {
                return E_FAIL;
            }
            let mut descriptor = [0u64; 5];
            if session.phase == 3 {
                descriptor[0] = 3;
                descriptor[3] = session.result_code;
                descriptor[4] = session.result_effect as u64;
                let code = session.result_code;
                *session = NO_DRAG_SESSION;
                *drag_payload() = NO_DRAG_PAYLOAD;
                drag_write_descriptor(process, a[0], &descriptor);
                return code;
            }
            if session.phase == 0 {
                let ask_key = (session.escape as u32)
                    | (session.button_up as u32) << 1
                    | session.key_state << 2;
                if (session.escape || session.button_up)
                    && session.pending_event == 0
                    && session.continue_asked != ask_key
                {
                    // A DragEnter/DragOver still travelling to
                    // the target is answered first: the drop
                    // decision needs its effect, as the Windows
                    // modal loop pumps it before asking.
                    session.continue_asked = ask_key;
                    descriptor[0] = 2;
                    descriptor[1] = session.escape as u64;
                    descriptor[2] = session.key_state as u64;
                } else if !session.feedback_sent
                    || session.feedback_effect != session.effect
                {
                    session.feedback_sent = true;
                    session.feedback_effect = session.effect;
                    descriptor[0] = 1;
                    descriptor[1] = session.effect as u64;
                }
            }
            drag_write_descriptor(process, a[0], &descriptor);
            S_OK
        }
        434 => {
            // Internal: source stub report.  a: kind (1 feedback,
            // 2 continue), result, effect.
            let session = drag_session();
            if !session.active
                || session.source != active_slot() as i32
            {
                return E_FAIL;
            }
            if a[0] == 2 {
                match a[1] {
                    DRAGDROP_S_CANCEL => {
                        if let DragTarget::Program(slot) =
                            session.target
                        {
                            drag_queue_event(3, slot);
                            // The leave is delivered, then the
                            // session ends: phase 1 with a cancel
                            // result the target report completes.
                            session.phase = 1;
                            session.result_code = DRAGDROP_S_CANCEL;
                            session.result_effect = 0;
                        } else {
                            drag_finish(DRAGDROP_S_CANCEL, 0);
                        }
                    }
                    DRAGDROP_S_DROP => {
                        match session.target {
                            DragTarget::Program(slot)
                                if session.effect != 0 =>
                            {
                                session.phase = 1;
                                drag_queue_event(4, slot);
                            }
                            DragTarget::Files
                                if session.effect != 0 =>
                            {
                                session.phase = 2;
                            }
                            _ => drag_finish(DRAGDROP_S_CANCEL, 0),
                        }
                    }
                    S_OK => {
                        // Continue: if the button is up and the
                        // source still says continue, Windows
                        // keeps dragging until it lets go of the
                        // decision; the next state change asks
                        // again.
                        if session.escape {
                            // Escape with continue is the
                            // source's right; clear it so one
                            // press asks once.
                            session.escape = false;
                        }
                    }
                    _ => drag_finish(DRAGDROP_S_CANCEL, 0),
                }
            }
            S_OK
        }
        435 => {
            // Internal: target stub poll from GetMessage.  Writes
            // event, function, this, data, key state, point and
            // the effect in/out at descriptor+64.  Returns 1 when
            // a callback is ready, 0 when there is none.
            let session = drag_session();
            if !session.active || session.pending_event == 0
                || session.pending_slot != active_slot() as i32
                || session.callback_busy
                || state.drop_target == 0
            {
                return 0;
            }
            let event = session.pending_event;
            let method = match event {
                1 => 3, // DragEnter
                2 => 4, // DragOver
                3 => 5, // DragLeave
                _ => 6, // Drop
            };
            let function =
                drag_method_address(process, state.drop_target, method);
            if function == 0
                || !pe_executable(process, function)
            {
                session.pending_event = 0;
                if session.phase == 1 {
                    drag_finish(DRAGDROP_S_CANCEL, 0);
                }
                return 0;
            }
            // The proxy data object header in this process.
            let vtable = pe::COM_VTABLES + VT_OLE_DATA;
            copy_to_user(process, DRAG_PROXY, &vtable.to_le_bytes());
            let mut descriptor = [0u64; 10];
            descriptor[0] = event as u64;
            descriptor[1] = function;
            descriptor[2] = state.drop_target;
            descriptor[3] = DRAG_PROXY;
            descriptor[4] = session.pending_key as u64;
            descriptor[5] = (session.pending_x as u32 as u64)
                | ((session.pending_y as u32 as u64) << 32);
            descriptor[8] = session.pending_effect as u64;
            if !drag_write_descriptor(process, a[0], &descriptor)
            {
                return 0;
            }
            session.callback_busy = true;
            1
        }
        436 => {
            // Internal: target stub report.  a: result, effect.
            let session = drag_session();
            if !session.active
                || session.pending_slot != active_slot() as i32
            {
                return E_FAIL;
            }
            let event = session.pending_event;
            session.pending_event = 0;
            session.callback_busy = false;
            let effect = (a[1] as u32) & session.allowed;
            match event {
                1 | 2 => {
                    if a[0] == S_OK
                        && session.target
                            == DragTarget::Program(active_slot())
                    {
                        session.effect = effect;
                    } else if session.target
                        == DragTarget::Program(active_slot())
                    {
                        session.effect = DROPEFFECT_NONE;
                    }
                }
                3 => {
                    if session.phase == 1 {
                        // A cancel's DragLeave has landed.
                        drag_finish(DRAGDROP_S_CANCEL, 0);
                    }
                }
                4 => {
                    if a[0] == S_OK && effect != DROPEFFECT_NONE {
                        drag_finish(DRAGDROP_S_DROP, effect);
                    } else {
                        drag_finish(DRAGDROP_S_CANCEL, 0);
                    }
                }
                _ => {}
            }
            S_OK
        }
        437 => {
            // SHCreateDataObject(pidl folder, count, FORMATETC*,
            // STGMEDIUM*, riid, out): a Flow data object over
            // the mediums handed in, text and files only.
            if a[0] != 0 {
                serial::write(b"ole drag: SHCreateDataObject folder refused\n");
                return E_NOTIMPL;
            }
            let count = a[1] as u32 as usize;
            if count == 0 || count > 8 || a[5] == 0 {
                return E_INVALIDARG;
            }
            let mut iid = [0u8; 16];
            if a[4] == 0 || !copy_from_user(process, a[4], &mut iid)
                || (iid != IID_DATA_OBJECT && iid != IID_IUNKNOWN)
            {
                return E_NOINTERFACE;
            }
            gfx_out(process, a[5], 0);
            if !gfx_claim(process) {
                return gfx_refused(b"SHCreateDataObject");
            }
            let mut payload = NO_DRAG_PAYLOAD;
            for i in 0..count {
                let Some((cf, _, _, _)) = ole_read_formatetc(
                    process, a[2] + (i * 32) as u64)
                else {
                    return E_POINTER;
                };
                let medium = a[3] + (i * 24) as u64;
                let Some(address) = drag_read_medium(process, medium)
                else {
                    continue;
                };
                match cf {
                    CF_UNICODETEXT => {
                        drag_extract_text(process, address, &mut payload);
                    }
                    CF_TEXT if !payload.has_text => {
                        drag_extract_ansi(process, address, &mut payload);
                    }
                    CF_HDROP => {
                        drag_extract_files(process, address, &mut payload);
                    }
                    CF_PREFERRED_DROP_EFFECT => {
                        let mut raw = [0u8; 4];
                        if copy_from_user(process, address, &mut raw) {
                            payload.preferred = u32::from_le_bytes(raw);
                        }
                    }
                    _ => {
                        serial::write(b"ole drag: SHCreateDataObject format refused\n");
                        return DV_E_FORMATETC;
                    }
                }
            }
            if !payload.has_text && payload.file_count == 0 {
                return DV_E_FORMATETC;
            }
            let Some(free) =
                gfx_free_slot(OLE_DRAG_DATA..OLE_DRAG_ENUMS)
            else {
                return E_OUTOFMEMORY;
            };
            unsafe {
                (*ptr::addr_of_mut!(DRAG_CREATED))
                    [free - OLE_DRAG_DATA] = payload;
            }
            let address = gfx_make(process, free, DX_NONE);
            if gfx_out(process, a[5], address) {
                S_OK
            } else {
                E_POINTER
            }
        }
        438 => {
            // Internal: the DoDragDrop stub asks before it calls
            // the program's own objects, so a bad pointer is a
            // refusal, not a crash.
            if drag_com_object_ok(process, a[0], &[3])
                && drag_com_object_ok(process, a[1], &[3, 4])
            {
                S_OK
            } else {
                E_INVALIDARG
            }
        }
        _ => E_NOTIMPL,
    }
}

// ---- the desktop's side -------------------------------------------------------

pub fn drag_registered(slot: usize) -> bool {
    set_active(slot);
    state().drop_target != 0
}

/// The registered program window's client rectangle, or None
/// when it cannot take a drop right now.
pub fn drag_client_rect(slot: usize) -> Option<(i32, i32, i32, i32)> {
    set_active(slot);
    let g = &state().gui;
    (state().drop_target != 0 && g.exists && g.visible
        && !g.minimized && !g.modal.active && !g.dialog.active
        && !g.color.active && !g.font.active
        && g.context_menu == 0)
        .then_some((g.x, g.y + TITLE_H + menu_h(g),
                    client_w_of(g), client_h_of(g)))
}

/// The program slot currently targeted, or -1.
pub fn drag_target_slot() -> i32 {
    match drag_session().target {
        DragTarget::Program(slot) => slot as i32,
        _ => -1,
    }
}

pub fn drag_is_active() -> bool {
    drag_session().active
}

/// Source slot, or -1 for Files, or -2 when no drag runs.
pub fn drag_source() -> i32 {
    let session = drag_session();
    if session.active { session.source } else { -2 }
}

/// What the chip by the pointer should say: effect, text?,
/// file count and the first file's name.
pub fn drag_draw_info()
    -> Option<(u32, bool, usize, [u8; 64], usize)>
{
    let session = drag_session();
    if !session.active {
        return None;
    }
    let payload = drag_payload();
    Some((session.effect, payload.has_text, payload.file_count,
          payload.paths[0], payload.lens[0]))
}

/// Files starts a drag onto a registered program.
pub fn drag_begin_files(slot: usize, paths: &[[u8; 64]],
                        lens: &[usize], x: i32, y: i32,
                        key_state: u32) -> bool {
    if drag_session().active || paths.is_empty()
        || paths.len() > CLIPBOARD_FILE_MAX
    {
        return false;
    }
    let mut payload = NO_DRAG_PAYLOAD;
    payload.paths[..paths.len()].copy_from_slice(paths);
    payload.lens[..lens.len()].copy_from_slice(lens);
    payload.file_count = paths.len();
    *drag_payload() = payload;
    let mut session = NO_DRAG_SESSION;
    session.active = true;
    session.source = -1;
    session.allowed = DROPEFFECT_COPY | DROPEFFECT_MOVE;
    session.target = DragTarget::Program(slot);
    session.x = x;
    session.y = y;
    session.key_state = key_state;
    *drag_session() = session;
    drag_queue_event(1, slot);
    serial::write(b"ole drag: Files drag entered a program files=");
    serial::num(paths.len() as u64);
    serial::write(b"\n");
    true
}

/// The desktop reports the pointer every move while a drag
/// runs: where it is, the key state, and what is under it
/// (0 nothing, 1 program slot, 2 Files with its effect).
/// Enter/leave/over events are queued from the transitions.
pub fn drag_desktop_pointer(x: i32, y: i32, key_state: u32,
                            button_down: bool, target_kind: u8,
                            target_slot: usize,
                            files_effect: u32) {
    let session = drag_session();
    if !session.active || session.phase != 0 {
        return;
    }
    session.x = x;
    session.y = y;
    session.key_state = key_state;
    if !button_down && session.source >= 0 {
        session.button_up = true;
    }
    let new_target = match target_kind {
        1 => DragTarget::Program(target_slot),
        2 => DragTarget::Files,
        _ => DragTarget::None,
    };
    if new_target != session.target {
        if let DragTarget::Program(old) = session.target {
            drag_queue_event(3, old);
        }
        session.target = new_target;
        session.effect = DROPEFFECT_NONE;
        if let DragTarget::Program(slot) = new_target {
            drag_queue_event(1, slot);
        }
    } else if let DragTarget::Program(slot) = new_target {
        drag_queue_event(2, slot);
    }
    if new_target == DragTarget::Files {
        session.effect = files_effect & session.allowed;
    } else if new_target == DragTarget::None {
        session.effect = DROPEFFECT_NONE;
    }
}

pub fn drag_desktop_escape() {
    let session = drag_session();
    if session.active && session.phase == 0 {
        session.escape = true;
        serial::write(b"ole drag: Escape pressed\n");
    }
}

/// Files let go over the program: queue the Drop.  The result
/// comes back through drag_files_result.
pub fn drag_files_drop(x: i32, y: i32, key_state: u32) -> bool {
    let session = drag_session();
    if !session.active || session.source != -1 {
        return false;
    }
    let DragTarget::Program(slot) = session.target else {
        return false;
    };
    session.x = x;
    session.y = y;
    session.key_state = key_state;
    session.phase = 1;
    drag_queue_event(4, slot);
    true
}

/// Files dragged away or let go elsewhere: DragLeave, cancelled.
pub fn drag_files_cancel() {
    let session = drag_session();
    if !session.active || session.source != -1 {
        return;
    }
    if let DragTarget::Program(slot) = session.target {
        session.phase = 1;
        session.result_code = DRAGDROP_S_CANCEL;
        drag_queue_event(3, slot);
    } else {
        drag_finish(DRAGDROP_S_CANCEL, 0);
    }
}

/// The Files-source result, once: (dropped?, effect).
pub fn drag_files_result() -> Option<(bool, u32)> {
    let session = drag_session();
    if session.active && session.source < 0 && session.files_result
    {
        let result = (session.result_code == DRAGDROP_S_DROP,
                      session.result_effect);
        *session = NO_DRAG_SESSION;
        *drag_payload() = NO_DRAG_PAYLOAD;
        Some(result)
    } else {
        None
    }
}

/// A program dropped on Files: the desktop performs it and
/// reports back.  Returns the effect asked for.
pub fn drag_files_perform() -> Option<u32> {
    let session = drag_session();
    if session.active && session.phase == 2 {
        Some(session.effect)
    } else {
        None
    }
}

pub fn drag_files_performed(success: bool, effect: u32) {
    let session = drag_session();
    if session.active && session.phase == 2 {
        if success {
            drag_finish(DRAGDROP_S_DROP, effect);
        } else {
            drag_finish(DRAGDROP_S_CANCEL, 0);
        }
    }
}

/// The payload, for the desktop to land in Files.
pub fn drag_payload_snapshot() -> DragPayload {
    *drag_payload()
}
