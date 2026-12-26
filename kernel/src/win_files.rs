// Drives, huge folders, change watching and shell icons for
// Windows programs (included into win32.rs, same module).
//
// C: is FLOWDATA exactly as before.  D: is the read-only NTFS
// volume (storage_ntfs.rs) when this machine has one: a program
// can list it, open and read its files -- Arabic and long names
// included, through both the A (UTF-8) and W (UTF-16) doors --
// and every write door refuses it with ERROR_WRITE_PROTECT
// before anything is touched.  There is no NTFS write path in
// the kernel at all, so this guard is a second lock, not the
// only one.
//
// FindFirstFile/FindNextFile stream: the search holds its folder
// and pattern and rescans in pages, so a folder with thousands
// of rows enumerates whole instead of stopping at 128.  The old
// snapshot semantics changed with it, stated plainly: entries
// are the folder as it is when each page is read, which is also
// all Windows itself promises.
//
// FindFirstChangeNotification watches a FLOWDATA folder through
// the storage change generation: creating, deleting, renaming
// or writing at or under it signals the handle, WaitForSingle
// Object and WaitForMultipleObjects included, and
// FindNextChangeNotification re-arms it.
//
// Shell icons are Flow's own drawings by file type:
// SHGetFileInfoA/W and ExtractIconA hand out an HICON and a type
// index and name, DrawIcon paints it, DestroyIcon frees it.  No
// Microsoft icon, code or SDK anywhere.

const DRIVE_C: u8 = 0;
const DRIVE_D: u8 = 1;
const PATH_MAX: usize = 192;
// Add room for the seven-unit verbatim absolute DOS drive prefix.
const PATH_INPUT_MAX: usize = PATH_MAX + 7;

#[derive(Clone, Copy)]
struct ChangeWatch {
    used: bool,
    generation: u32,
    path: [u8; 96],
    path_len: usize,
    seen: u64,
    subtree: bool,
}

const NO_WATCH: ChangeWatch = ChangeWatch {
    used: false,
    generation: 0,
    path: [0; 96],
    path_len: 0,
    seen: 0,
    subtree: false,
};

#[derive(Clone, Copy)]
struct IconSlot {
    used: bool,
    generation: u32,
    kind: u8,
}

const NO_ICON: IconSlot = IconSlot {
    used: false,
    generation: 0,
    kind: 0,
};

fn watch_handle(slot: usize, generation: u32) -> u64 {
    0x6000_0000 + ((generation as u64 & 0xffff) << 8) + (slot as u64 + 1) * 4
}

fn icon_handle(slot: usize, generation: u32) -> u64 {
    0x6100_0000 + ((generation as u64 & 0xffff) << 8) + (slot as u64 + 1) * 4
}

fn find_watch(state: &State, handle: u64) -> Option<usize> {
    state
        .watches
        .iter()
        .enumerate()
        .position(|(i, w)| w.used && watch_handle(i, w.generation) == handle)
}

/// A path with its drive: `C:\x` and `\x` are FLOWDATA from the
/// root, `D:\x` is the NTFS volume, a plain relative name joins
/// the current folder on C:.  UTF-8 bytes pass (Arabic NTFS
/// names); control and Windows-forbidden characters do not.
fn normalize_drive(
    input: &[u8],
    cwd: &[u8],
    out: &mut [u8; PATH_MAX],
    allow_root: bool,
) -> Result<(u8, usize), u32> {
    // The final-path API returns the Win32 verbatim DOS drive prefix.
    // Accept only our existing absolute C:/D: namespace after that
    // prefix; UNC, device and drive-relative extended paths remain
    // unsupported. The usual component and storage guards still apply.
    let mut path = input;
    if let Some(rest) = path.strip_prefix(b"\\\\?\\") {
        if rest.len() < 3 || rest[1] != b':' || rest[2] != b'\\' {
            return Err(ERROR_INVALID_NAME);
        }
        path = rest;
    }
    let mut drive = DRIVE_C;
    let mut absolute = false;
    if path.len() >= 2 && path[1] == b':' {
        drive = match path[0].to_ascii_uppercase() {
            b'C' => DRIVE_C,
            b'D' => DRIVE_D,
            _ => return Err(ERROR_PATH_NOT_FOUND),
        };
        path = &path[2..];
        absolute = matches!(path.first(), Some(b'/' | b'\\'));
        if drive == DRIVE_D && !absolute && !path.is_empty() {
            // D:foo is drive-relative on Windows; Flow has no
            // per-drive current folder, so it is refused rather
            // than guessed at the root.
            return Err(ERROR_PATH_NOT_FOUND);
        }
        if drive == DRIVE_D {
            absolute = true;
        }
    } else if matches!(path.first(), Some(b'/' | b'\\')) {
        absolute = true;
    }
    while matches!(path.first(), Some(b'/' | b'\\')) {
        path = &path[1..];
    }
    if drive == DRIVE_D && storage::ntfs_volume().is_none() {
        return Err(ERROR_PATH_NOT_FOUND);
    }
    if path.is_empty() {
        if !allow_root {
            return Err(ERROR_INVALID_NAME);
        }
        let base = if absolute { &[][..] } else { cwd };
        out[..base.len()].copy_from_slice(base);
        return Ok((drive, base.len()));
    }
    for component in path.split(|&b| b == b'/' || b == b'\\') {
        if component.is_empty()
            || component == b"."
            || component == b".."
            || component
                .iter()
                .any(|&b| b < 0x20 || b == 0x7f || b"<>:\\\"|?*".contains(&b))
        {
            return Err(ERROR_INVALID_NAME);
        }
    }
    let base = if absolute { &[][..] } else { cwd };
    let total = base.len() + usize::from(!base.is_empty()) + path.len();
    if total >= out.len() {
        return Err(ERROR_INVALID_NAME);
    }
    out[..base.len()].copy_from_slice(base);
    let mut at = base.len();
    if at > 0 {
        out[at] = b'/';
        at += 1;
    }
    for &b in path {
        out[at] = if b == b'\\' { b'/' } else { b };
        at += 1;
    }
    Ok((drive, at))
}

/// A W path as UTF-8: real UTF-16, Arabic included, proved whole
/// before anything is touched.  An unpaired surrogate is 1113.
fn wide_path_utf8(process: usize, at: u64, out: &mut [u8]) -> Result<usize, u32> {
    let (_, hi, _) = *regions(process)
        .iter()
        .find(|(lo, hi, _)| at >= *lo && at < *hi)
        .ok_or(ERROR_NOACCESS)?;
    let available = ((hi - at) / 2) as usize;
    let limit = out.len().min(PATH_INPUT_MAX);
    let scan = available.min(limit);
    let mut bytes = [0u8; PATH_INPUT_MAX * 2];
    if scan == 0 || !copy_from_user(process, at, &mut bytes[..scan * 2]) {
        return Err(ERROR_NOACCESS);
    }
    let Some(count) = (0..scan).find(|&i| unit_at(&bytes, i) == 0) else {
        return Err(if scan == limit {
            ERROR_INVALID_NAME
        } else {
            ERROR_NOACCESS
        });
    };
    if count == 0 {
        return Err(ERROR_INVALID_NAME);
    }
    let (mut i, mut n) = (0, 0);
    while i < count {
        let scalar =
            decode_utf16(&bytes, count, &mut i).ok_or(ERROR_NO_UNICODE_TRANSLATION)?;
        let mut tmp = [0u8; 4];
        let encoded = encode_utf8_scalar(scalar, &mut tmp);
        if n + encoded >= limit {
            return Err(ERROR_INVALID_NAME);
        }
        out[n..n + encoded].copy_from_slice(&tmp[..encoded]);
        n += encoded;
    }
    Ok(n)
}

fn encode_utf8_scalar(scalar: u32, out: &mut [u8; 4]) -> usize {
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

/// One path argument with its drive, A or W.
fn drive_path_argument(
    process: usize,
    state: &State,
    at: u64,
    wide: bool,
    allow_root: bool,
    out: &mut [u8; PATH_MAX],
) -> Result<(u8, usize), u32> {
    let mut raw = [0u8; PATH_INPUT_MAX];
    let n = if wide {
        wide_path_utf8(process, at, &mut raw)?
    } else {
        user_path(process, at, &mut raw).ok_or(ERROR_NOACCESS)?
    };
    normalize_drive(&raw[..n], &state.cwd[..state.cwd_len], out, allow_root)
}

/// Lexical DOS paths do not consult the disk or expand 8.3 aliases.
/// Absolute drive letters are valid syntax even when the drive is absent.
/// Flow has only a C: working directory, and no UNC/device namespace here.
fn get_full_path_name_w(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let mut raw = [0u8; PATH_INPUT_MAX];
    let n = match wide_path_utf8(process, a[0], &mut raw) {
        Ok(n) => n,
        Err(error) => return fail(state, error, 0),
    };
    let raw = &raw[..n];
    let sep = |b: u8| matches!(b, b'/' | b'\\');
    if raw.get(..2).is_some_and(|pair| pair.iter().copied().all(sep))
        || raw.starts_with(br"\??\")
    {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    let (drive, tail) = if raw.get(1) == Some(&b':') {
        if !raw[0].is_ascii_alphabetic() { return fail(state, ERROR_INVALID_NAME, 0); }
        (raw[0], &raw[2..])
    } else { (b'C', raw) };
    let absolute = tail.first().copied().is_some_and(sep);
    if !absolute && !drive.eq_ignore_ascii_case(&b'C') {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    // CWD plus the bounded input, DOS prefix and possible trailing separator.
    let mut name = [0u8; PATH_MAX + PATH_INPUT_MAX + 4];
    name[..3].copy_from_slice(&[if absolute { drive } else { b'C' }, b':', b'\\']);
    let mut len = 3;
    if !absolute {
        for &byte in &state.cwd[..state.cwd_len] {
            name[len] = if byte == b'/' { b'\\' } else { byte };
            len += 1;
        }
    }
    let mut parts = tail.split(|&b| sep(b)).filter(|p| !p.is_empty()).peekable();
    let mut trailing = tail.last().copied().is_some_and(sep);
    while let Some(mut component) = parts.next() {
        if component == b"." { continue; }
        if component == b".." {
            if len > 3 {
                len = name[..len].iter().rposition(|&b| b == b'\\').unwrap().max(3);
            }
            continue;
        }
        if component.iter().any(|&b| b < 0x20 || b == b':') {
            return fail(state, ERROR_NOT_SUPPORTED, 0);
        }
        if parts.peek().is_none() && !trailing {
            while matches!(component.last(), Some(b'.' | b' ')) {
                component = &component[..component.len() - 1];
            }
            if component.is_empty() {
                trailing = true;
                continue;
            }
        } else if matches!(component.last(), Some(b'.' | b' ')) {
            // Do not guess the version-dependent DOS normalization of
            // intermediate names that end in a dot or a space.
            return fail(state, ERROR_NOT_SUPPORTED, 0);
        }
        let base = component.split(|&b| b == b'.').next().unwrap().trim_ascii_end();
        if [b"CON".as_slice(), b"AUX", b"PRN", b"NUL", b"CONIN$", b"CONOUT$"]
            .iter().any(|name| base.eq_ignore_ascii_case(name))
            || (base.len() == 4 && (base[..3].eq_ignore_ascii_case(b"COM")
                || base[..3].eq_ignore_ascii_case(b"LPT")) && matches!(base[3], b'1'..=b'9'))
        {
            return fail(state, ERROR_NOT_SUPPORTED, 0);
        }
        if len > 3 { name[len] = b'\\'; len += 1; }
        name[len..len + component.len()].copy_from_slice(component);
        len += component.len();
    }
    if trailing && len > 3 { name[len] = b'\\'; len += 1; }
    let Ok(text) = core::str::from_utf8(&name[..len]) else {
        return fail(state, ERROR_NO_UNICODE_TRANSLATION, 0);
    };
    let mut wide = [0u8; (PATH_MAX + PATH_INPUT_MAX + 5) * 2];
    let (mut units, mut part) = (0usize, 0usize);
    for unit in text.encode_utf16() {
        wide[2 * units..2 * units + 2].copy_from_slice(&unit.to_le_bytes());
        units += 1;
        if unit == u16::from(b'\\') { part = units; }
    }
    if a[1] as u32 as usize <= units { return (units + 1) as u64; }
    let bytes = 2 * (units + 1);
    if !user_write_range(process, a[2], bytes)
        || (a[3] != 0 && !user_write_range(process, a[3], 8))
    {
        return fail(state, ERROR_NOACCESS, 0);
    }
    if a[3] != 0 && io_ranges_overlap(a[2], bytes as u64, a[3], 8) {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    if !copy_to_user(process, a[2], &wide[..bytes]) { return fail(state, ERROR_NOACCESS, 0); }
    if a[3] != 0 {
        let pointer = if part == units { 0 } else { a[2] + 2 * part as u64 };
        if !copy_to_user(process, a[3], &pointer.to_le_bytes()) { return fail(state, ERROR_NOACCESS, 0); }
    }
    units as u64
}

/// Expand the real FAT names without changing the input's path form:
/// relative paths stay relative, and DOS-root and verbatim prefixes stay
/// as supplied. Components with no long spelling keep their input case.
fn get_long_path_name_w(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    const ERROR_FILENAME_EXCED_RANGE: u32 = 206;
    let mut raw = [0u8; PATH_INPUT_MAX];
    let n = match wide_path_utf8(process, a[0], &mut raw) {
        Ok(n) => n,
        Err(error) => return fail(state, error, 0),
    };
    let raw = &raw[..n];
    let sep = |b: u8| matches!(b, b'/' | b'\\');
    let verbatim = raw.starts_with(b"\\\\?\\");
    if !verbatim && raw.get(..2).is_some_and(|p| p.iter().copied().all(sep)) {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    let mut prefix = if verbatim { 4 } else { 0 };
    if raw.get(prefix + 1) == Some(&b':') { prefix += 2; }
    let absolute = raw.get(prefix).copied().is_some_and(sep);
    if absolute { prefix += 1; }
    // Flow's normalized path grammar rejects double separators, dot
    // components, UNC/devices and non-DOS verbatim forms. A single trailing
    // separator denotes a directory; a bare root keeps its prefix.
    let trailing = n > prefix && sep(raw[n - 1]);
    let end = n - usize::from(trailing);
    if n > prefix && sep(raw[prefix]) { return fail(state, ERROR_INVALID_NAME, 0); }
    let mut path = [0u8; PATH_MAX];
    let cwd = &state.cwd[..state.cwd_len];
    let (drive, len) = match normalize_drive(&raw[..end], cwd, &mut path, true) {
        Ok(path) => path,
        Err(error) => return fail(state, error, 0),
    };
    if drive != DRIVE_C || !storage::flowdata_mounted() {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }

    let mut name = [0u8; PATH_INPUT_MAX];
    name[..prefix].copy_from_slice(&raw[..prefix]);
    let mut written = prefix;
    if end > prefix {
        let mut at = if absolute || cwd.is_empty() { 0 } else { cwd.len() + 1 };
        let mut input_at = prefix;
        let path = &path[..len];
        let mut components = raw[prefix..end].split(|&b| sep(b)).peekable();
        while let Some(component) = components.next() {
            at += component.len();
            input_at += component.len();
            let last = components.peek().is_none();
            let Some(entry) = storage::path_entry_info(&path[..at]) else {
                return fail(state, if last { ERROR_FILE_NOT_FOUND } else { ERROR_PATH_NOT_FOUND }, 0);
            };
            if (!last || trailing) && !entry.directory {
                return fail(state, ERROR_PATH_NOT_FOUND, 0);
            }
            let long = &entry.name[..entry.name_len];
            let short = &entry.short_name[..entry.short_len];
            let spelling = if long == short { component } else { long };
            let separator = !last || trailing;
            if written + spelling.len() + usize::from(separator) >= name.len() {
                return fail(state, ERROR_FILENAME_EXCED_RANGE, 0);
            }
            name[written..written + spelling.len()].copy_from_slice(spelling);
            written += spelling.len();
            if separator {
                name[written] = raw[input_at];
                written += 1;
                input_at += 1;
                at += 1;
            }
        }
    } else if len != 0 && !storage::path_entry_info(&path[..len]).is_some_and(|entry| entry.directory) {
        return fail(state, ERROR_PATH_NOT_FOUND, 0);
    }
    let Ok(text) = core::str::from_utf8(&name[..written]) else {
        return fail(state, ERROR_NO_UNICODE_TRANSLATION, 0);
    };
    let mut wide = [0u8; PATH_INPUT_MAX * 2];
    let mut units = 0;
    for unit in text.encode_utf16() {
        wide[2 * units..2 * units + 2].copy_from_slice(&unit.to_le_bytes());
        units += 1;
    }
    if a[2] as u32 as usize <= units { return (units + 1) as u64; }
    if !copy_to_user(process, a[1], &wide[..2 * (units + 1)]) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    units as u64
}

/// Existence, folder-ness and size on either drive.
fn drive_path_info(drive: u8, path: &[u8]) -> Option<(bool, u64)> {
    if drive == DRIVE_D {
        if path.is_empty() {
            return Some((true, 0));
        }
        let entry = storage::ntfs_path_info(path)?;
        Some((entry.directory, entry.size))
    } else if path.is_empty() {
        Some((true, 0))
    } else {
        storage::path_info(path).map(|(directory, size)| (directory, size as u64))
    }
}

/// FAT32 bits shared with Win32. VOLUME_ID is never a file entry and
/// reserved FAT bits are not Win32 flags. NORMAL means no other flag.
fn windows_fat_attributes(bits: u8) -> u32 {
    let flags = u32::from(bits & 0x37);
    if flags == 0 { 0x80 } else { flags }
}

fn get_file_attributes(process: usize, state: &mut State, at: u64, wide: bool) -> u64 {
    let mut path = [0; PATH_MAX];
    let (drive, n) = match drive_path_argument(process, state, at, wide, true, &mut path) {
        Ok(v) => v,
        Err(e) => return fail(state, e, 0xffff_ffff),
    };
    let attributes = if n == 0 {
        Some(0x10)
    } else if drive == DRIVE_D {
        // Unchanged: NTFS currently exposes type, not raw attributes.
        drive_path_info(drive, &path[..n]).map(|(directory, _)| if directory { 0x10 } else { 0x80 })
    } else {
        storage::path_entry_info(&path[..n]).map(|entry| windows_fat_attributes(entry.attributes))
    };
    match attributes {
        Some(attributes) => { state.last_error = 0; u64::from(attributes) }
        None => fail(state, ERROR_FILE_NOT_FOUND, 0xffff_ffff),
    }
}

/// Three independent FAT timestamps in Win32 order. FAT has no
/// independent change time; callers must not substitute last write.
fn fat_entry_filetimes(info: &storage::FileInfo) -> [u64; 3] {
    let base = fat_filetime(info.created_date, info.created_time);
    let created = if base != 0 && info.created_fraction < 200 {
        base + u64::from(info.created_fraction) * 100_000
    } else { 0 };
    [created, fat_filetime(info.accessed_date, 0), fat_filetime(info.modified_date, info.modified_time)]
}

/// FileBasicInfo and FileStandardInfo for live FLOWDATA regular files.
/// FAT has no separate metadata change timestamp or hard links. Flow
/// does not accept deletion of open entries, so DeletePending is false.
fn get_file_information_by_handle_ex(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let Some(slot) = find_file(state, a[0]) else {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    };
    let class = a[1] as u32;
    let len = match class {
        0 => 40, // FILE_BASIC_INFO with x64 padding
        1 => 24, // FILE_STANDARD_INFO with x64 padding
        _ => return fail(state, ERROR_NOT_SUPPORTED, 0),
    };
    if state.files[slot].drive != DRIVE_C || !storage::flowdata_mounted() {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    let mut result = [0u8; 40];
    if (a[3] as u32) < len as u32 {
        return fail(state, ERROR_INSUFFICIENT_BUFFER, 0);
    }
    if !user_write_range(process, a[2], len) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let file = &state.files[slot];
    let path = &file.path[..file.path_len];
    if class == 0 {
        let Some(info) = storage::path_entry_info(path).filter(|e| !e.directory) else {
            return fail(state, ERROR_ACCESS_DENIED, 0);
        };
        for (chunk, time) in result[..24].chunks_exact_mut(8).zip(fat_entry_filetimes(&info)) {
            chunk.copy_from_slice(&time.to_le_bytes());
        }
        result[32..36].copy_from_slice(&windows_fat_attributes(info.attributes).to_le_bytes());
    } else {
        let (allocation, eof) = match storage::flowdata_regular_file_sizes(path) {
            Ok(sizes) => sizes,
            Err("not a regular file") => return fail(state, ERROR_ACCESS_DENIED, 0),
            Err("FAT query bound") => return fail(state, ERROR_NOT_SUPPORTED, 0),
            Err("invalid FAT chain") => return fail(state, 1392, 0), // ERROR_FILE_CORRUPT
            Err(_) => return fail(state, ERROR_GEN_FAILURE, 0),
        };
        result[..8].copy_from_slice(&allocation.to_le_bytes());
        result[8..16].copy_from_slice(&eof.to_le_bytes());
        result[16..20].copy_from_slice(&1u32.to_le_bytes());
    }
    if !copy_to_user(process, a[2], &result[..len]) { return fail(state, ERROR_NOACCESS, 0); }
    state.last_error = 0;
    1
}

/// The Win32 BY_HANDLE_FILE_INFORMATION layout is 52 bytes. Its file
/// index is an opaque ID within the volume, not the data's position.
fn get_file_information_by_handle(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let Some(slot) = find_file(state, a[0]) else {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    };
    let file = &state.files[slot];
    if file.drive != DRIVE_C || !storage::flowdata_mounted() {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    let mut result = [0u8; 52];
    if !user_write_range(process, a[1], result.len()) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let Some((info, serial, id)) = storage::flowdata_regular_file_identity(&file.path[..file.path_len]) else {
        return fail(state, ERROR_ACCESS_DENIED, 0);
    };
    result[..4].copy_from_slice(&windows_fat_attributes(info.attributes).to_le_bytes());
    for (chunk, time) in result[4..28].chunks_exact_mut(8).zip(fat_entry_filetimes(&info)) {
        chunk.copy_from_slice(&time.to_le_bytes());
    }
    result[28..32].copy_from_slice(&serial.to_le_bytes());
    // The upper DWORD of the logical size is zero on FAT32.
    result[36..40].copy_from_slice(&info.size.to_le_bytes());
    result[40..44].copy_from_slice(&1u32.to_le_bytes()); // FAT has no hard links
    result[44..48].copy_from_slice(&((id >> 32) as u32).to_le_bytes());
    result[48..52].copy_from_slice(&(id as u32).to_le_bytes());
    if !copy_to_user(process, a[1], &result) { return fail(state, ERROR_NOACCESS, 0); }
    state.last_error = 0;
    1
}

/// GetFileExInfoStandard: a 36-byte WIN32_FILE_ATTRIBUTE_DATA.
/// Read the timestamps stored in the same FAT entry as the size, not
/// clock guesses or a copy of the last write time in every field.
fn get_file_attributes_ex(process: usize, state: &mut State, a: &[u64; 12], wide: bool) -> u64 {
    if a[1] as u32 != 0 { return fail(state, ERROR_INVALID_PARAMETER, 0); }
    let mut result = [0u8; 36];
    if !user_write_range(process, a[2], result.len()) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let mut raw = [0u8; PATH_INPUT_MAX];
    let n = match if wide { wide_path_utf8(process, a[0], &mut raw) }
        else { user_path(process, a[0], &mut raw).ok_or(ERROR_NOACCESS) }
    {
        Ok(n) => n,
        Err(error) => return fail(state, error, 0),
    };
    let raw = &raw[..n];
    if raw.get(..2).is_some_and(|prefix| prefix.iter().all(|b| matches!(b, b'/' | b'\\')))
        && !raw.starts_with(br"\\?\")
    {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    let mut path = [0u8; PATH_MAX];
    let (drive, len) = match normalize_drive(raw, &state.cwd[..state.cwd_len], &mut path, true) {
        Ok(value) => value,
        Err(error) => return fail(state, error, 0),
    };
    // NTFS doesn't currently expose the metadata needed for this result.
    if drive != DRIVE_C || !storage::flowdata_mounted() {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    if len == 0 {
        // The FAT root has no short directory entry of its own.
        result[..4].copy_from_slice(&0x10u32.to_le_bytes());
    } else {
        let Some(info) = storage::path_entry_info(&path[..len]) else {
            if let Some(split) = path[..len].iter().rposition(|&b| b == b'/') {
                if !storage::path_info(&path[..split]).is_some_and(|(dir, _)| dir) {
                    return fail(state, ERROR_PATH_NOT_FOUND, 0);
                }
            }
            return fail(state, ERROR_FILE_NOT_FOUND, 0);
        };
        result[..4].copy_from_slice(&windows_fat_attributes(info.attributes).to_le_bytes());
        for (chunk, time) in result[4..28].chunks_exact_mut(8).zip(fat_entry_filetimes(&info)) {
            chunk.copy_from_slice(&time.to_le_bytes());
        }
        if !info.directory { result[32..].copy_from_slice(&info.size.to_le_bytes()); }
    }
    if !copy_to_user(process, a[2], &result) { return fail(state, ERROR_NOACCESS, 0); }
    state.last_error = 0;
    1
}

/// Win32 specifies logical size on a filesystem with neither compression
/// nor sparse files. The physical allocation belongs to FileStandardInfo.
fn get_compressed_file_size_w(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    const INVALID_FILE_SIZE: u64 = u32::MAX as u64;
    let mut raw = [0u8; PATH_INPUT_MAX];
    let n = match wide_path_utf8(process, a[0], &mut raw) {
        Ok(n) => n,
        Err(error) => return fail(state, error, INVALID_FILE_SIZE),
    };
    let raw = &raw[..n];
    if raw.get(..2).is_some_and(|prefix| prefix.iter().all(|b| matches!(b, b'/' | b'\\')))
        && !raw.starts_with(br"\\?\")
    {
        return fail(state, ERROR_NOT_SUPPORTED, INVALID_FILE_SIZE);
    }
    let mut path = [0u8; PATH_MAX];
    let (drive, len) = match normalize_drive(raw, &state.cwd[..state.cwd_len], &mut path, true) {
        Ok(result) => result,
        Err(error) => return fail(state, error, INVALID_FILE_SIZE),
    };
    if drive != DRIVE_C || !storage::flowdata_mounted() {
        return fail(state, ERROR_NOT_SUPPORTED, INVALID_FILE_SIZE);
    }
    if len == 0 { return fail(state, ERROR_ACCESS_DENIED, INVALID_FILE_SIZE); }
    let Some(info) = storage::path_entry_info(&path[..len]) else {
        let error = if let Some(i) = path[..len].iter().rposition(|&b| b == b'/') {
            if storage::path_info(&path[..i]).is_some_and(|(dir, _)| dir) {
                ERROR_FILE_NOT_FOUND
            } else { ERROR_PATH_NOT_FOUND }
        } else { ERROR_FILE_NOT_FOUND };
        return fail(state, error, INVALID_FILE_SIZE);
    };
    if info.directory { return fail(state, ERROR_ACCESS_DENIED, INVALID_FILE_SIZE); }
    if !put_dword(process, a[1], 0) { return fail(state, ERROR_NOACCESS, INVALID_FILE_SIZE); }
    state.last_error = 0; // 0xFFFF_FFFF can also be a valid size
    u64::from(info.size)
}

/// Set FAT creation/access/write metadata through a live handle that was
/// granted FILE_WRITE_ATTRIBUTES. Convert the whole request before writing.
fn set_file_time(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let Some(slot) = find_file(state, a[0]) else {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    };
    let file = &state.files[slot];
    if !file.write_attributes { return fail(state, ERROR_ACCESS_DENIED, 0); }
    if file.drive != DRIVE_C || !storage::flowdata_mounted() || file.overlapped {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    let mut changes = [None; 3];
    for (slot, &pointer) in changes.iter_mut().zip(&a[1..4]) {
        if pointer == 0 { continue; }
        let mut raw = [0; 8];
        if !copy_from_user(process, pointer, &mut raw) {
            return fail(state, ERROR_NOACCESS, 0);
        }
        let value = u64::from_le_bytes(raw);
        if value == 0 { continue; } // FILETIME zero also means leave it alone
        // No per-handle override for future automatic timestamp updates.
        if value == u64::MAX { return fail(state, ERROR_NOT_SUPPORTED, 0); }
        let Some(time) = decode_filetime(value) else {
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        };
        let word = |at: usize| u16::from_le_bytes([time[at], time[at + 1]]);
        let (year, month, day) = (word(0), word(2), word(6));
        let (hour, minute, second, millis) = (word(8), word(10), word(12), word(14));
        if !(1980..=2107).contains(&year) { return fail(state, ERROR_INVALID_PARAMETER, 0); }
        *slot = Some(storage::FatTimestamp {
            date: ((year - 1980) << 9) | (month << 5) | day,
            time: (hour << 11) | (minute << 5) | (second / 2),
            ten_milliseconds: ((second % 2) * 100 + millis / 10) as u8,
        });
    }
    match storage::set_file_times(&file.path[..file.path_len], changes) {
        Ok(()) => { state.last_error = 0; 1 }
        Err("disk flush failed") => fail(state, ERROR_GEN_FAILURE, 0),
        Err(why) => fail(state, storage_error(why), 0),
    }
}

fn set_file_attributes(process: usize, state: &mut State, at: u64, attributes: u32, wide: bool) -> u64 {
    let mut raw = [0; PATH_INPUT_MAX];
    let n = match if wide {
        wide_path_utf8(process, at, &mut raw)
    } else {
        user_path(process, at, &mut raw).ok_or(ERROR_NOACCESS)
    } {
        Ok(n) => n,
        Err(e) => return fail(state, e, 0),
    };
    let raw = &raw[..n];
    if raw.get(..2).is_some_and(|prefix| prefix.iter().all(|b| matches!(b, b'/' | b'\\')))
        && !raw.starts_with(br"\\?\")
    {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    let mut path = [0; PATH_MAX];
    let (drive, n) = match normalize_drive(raw, &state.cwd[..state.cwd_len], &mut path, true) {
        Ok(v) => v,
        Err(e) => return fail(state, e, 0),
    };
    if drive == DRIVE_D { return fail(state, ERROR_WRITE_PROTECT, 0); }
    if n == 0 { return fail(state, ERROR_ACCESS_DENIED, 0); }
    let mask = u32::from(storage::SETTABLE_FILE_ATTRIBUTES);
    let bits = match attributes {
        0 => return fail(state, ERROR_INVALID_PARAMETER, 0),
        0x80 => 0,
        n if n & !mask == 0 => n as u8,
        _ => return fail(state, ERROR_NOT_SUPPORTED, 0),
    };
    match storage::set_file_attributes(&path[..n], bits) {
        Ok(()) => { state.last_error = 0; 1 }
        Err(why) => fail(state, storage_error(why), 0),
    }
}

// ---- streaming FindFirstFile / FindNextFile -----------------------------------

#[derive(Clone, Copy)]
struct FindEntry {
    name: [u8; 128],
    name_len: usize,
    short: [u8; 12],
    short_len: usize,
    size: u64,
    attributes: u32,
    times: [u64; 3], // Win32 FILETIMEs; unknown fields remain zero
}

/// The next raw entry of the search's folder at or after `skip`
/// that matches the pattern, with the raw index just past it.
/// Pages through storage in chunks; the folder is never held.
fn find_scan(find: &Find, skip: usize) -> Option<(FindEntry, usize)> {
    let mut at = skip;
    let batch = if find.large_fetch { 64 } else { 32 };
    let pattern = &find.pattern[..find.pattern_len];
    loop {
        if find.drive == DRIVE_D {
            let mut page = [storage::NO_NTFS_ENTRY; 64];
            let (written, total) =
                storage::ntfs_list_dir(&find.dir[..find.dir_len], at, &mut page[..batch]);
            if written == 0 {
                return None;
            }
            for (i, entry) in page[..written].iter().enumerate() {
                if (!find.directories || entry.directory)
                    && wildcard(pattern, &entry.name[..entry.name_len])
                {
                    return Some((
                        FindEntry {
                            name: entry.name,
                            name_len: entry.name_len,
                            short: [0; 12],
                            short_len: 0,
                            size: entry.size,
                            attributes: if entry.directory { 0x10 } else { 0x80 },
                            times: [0, 0, entry.modified],
                        },
                        at + i + 1,
                    ));
                }
            }
            at += written;
            if at >= total {
                return None;
            }
        } else {
            let mut page = [storage::NO_FILE; 64];
            let (written, total) =
                storage::list_dir_page(&find.dir[..find.dir_len], at, &mut page[..batch]);
            if written == 0 {
                return None;
            }
            for (i, entry) in page[..written].iter().enumerate() {
                if (!find.directories || entry.directory)
                    && (wildcard(pattern, &entry.name[..entry.name_len])
                        || (entry.short_len != 0 && wildcard(pattern, &entry.short_name[..entry.short_len])))
                {
                    let mut name = [0u8; 128];
                    name[..entry.name_len].copy_from_slice(&entry.name[..entry.name_len]);
                    return Some((
                        FindEntry {
                            name,
                            name_len: entry.name_len,
                            short: entry.short_name,
                            short_len: if find.basic { 0 } else { entry.short_len },
                            size: if entry.directory { 0 } else { entry.size as u64 },
                            attributes: windows_fat_attributes(entry.attributes),
                            times: fat_entry_filetimes(entry),
                        },
                        at + i + 1,
                    ));
                }
            }
            at += written;
            if at >= total {
                return None;
            }
        }
    }
}

/// WIN32_FIND_DATAA (320 bytes) or WIN32_FIND_DATAW (592 bytes:
/// the same head, then 260 UTF-16 name units and 14 alternate).
fn put_find_data(process: usize, at: u64, entry: &FindEntry, wide: bool) -> bool {
    let attributes = entry.attributes;
    if !wide {
        let mut out = [0u8; 320];
        out[..4].copy_from_slice(&attributes.to_le_bytes());
        for (field, time) in out[4..28].chunks_exact_mut(8).zip(entry.times) {
            field.copy_from_slice(&time.to_le_bytes());
        }
        out[28..32].copy_from_slice(&((entry.size >> 32) as u32).to_le_bytes());
        out[32..36].copy_from_slice(&(entry.size as u32).to_le_bytes());
        let take = entry.name_len.min(259);
        out[44..44 + take].copy_from_slice(&entry.name[..take]);
        // The 8.3 alias, when it differs from the long name.
        if entry.short_len > 0
            && entry.short[..entry.short_len] != entry.name[..entry.name_len]
        {
            let take = entry.short_len.min(13);
            out[304..304 + take].copy_from_slice(&entry.short[..take]);
        }
        copy_to_user(process, at, &out)
    } else {
        let mut out = [0u8; 592];
        out[..4].copy_from_slice(&attributes.to_le_bytes());
        for (field, time) in out[4..28].chunks_exact_mut(8).zip(entry.times) {
            field.copy_from_slice(&time.to_le_bytes());
        }
        out[28..32].copy_from_slice(&((entry.size >> 32) as u32).to_le_bytes());
        out[32..36].copy_from_slice(&(entry.size as u32).to_le_bytes());
        // UTF-8 name back to UTF-16 units.
        let name = &entry.name[..entry.name_len];
        let mut units = 0usize;
        let mut i = 0usize;
        while i < name.len() && units < 259 {
            let (scalar, used) = decode_utf8_scalar(&name[i..]);
            i += used;
            if scalar >= 0x10000 {
                if units + 2 > 259 {
                    break;
                }
                let v = scalar - 0x10000;
                out[44 + units * 2..46 + units * 2]
                    .copy_from_slice(&(0xd800 + (v >> 10) as u16).to_le_bytes());
                units += 1;
                out[44 + units * 2..46 + units * 2]
                    .copy_from_slice(&(0xdc00 + (v & 0x3ff) as u16).to_le_bytes());
                units += 1;
            } else {
                out[44 + units * 2..46 + units * 2]
                    .copy_from_slice(&(scalar as u16).to_le_bytes());
                units += 1;
            }
        }
        if entry.short_len > 0
            && entry.short[..entry.short_len] != entry.name[..entry.name_len]
        {
            for i in 0..entry.short_len.min(13) {
                out[564 + i * 2..566 + i * 2]
                    .copy_from_slice(&(entry.short[i] as u16).to_le_bytes());
            }
        }
        copy_to_user(process, at, &out)
    }
}

fn decode_utf8_scalar(bytes: &[u8]) -> (u32, usize) {
    let b = bytes[0];
    if b < 0x80 {
        return (b as u32, 1);
    }
    let (mut scalar, len) = if b >= 0xf0 {
        ((b & 0x07) as u32, 4)
    } else if b >= 0xe0 {
        ((b & 0x0f) as u32, 3)
    } else if b >= 0xc0 {
        ((b & 0x1f) as u32, 2)
    } else {
        return (0xfffd, 1);
    };
    if bytes.len() < len {
        return (0xfffd, 1);
    }
    for &next in &bytes[1..len] {
        if next & 0xc0 != 0x80 {
            return (0xfffd, 1);
        }
        scalar = (scalar << 6) | (next & 0x3f) as u32;
    }
    (scalar, len)
}

fn find_first(process: usize, state: &mut State, a: &[u64; 12], wide: bool) -> u64 {
    find_first_with_options(process, state, a[0], a[1], wide, false, false, false)
}

fn find_first_ex_w(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let level = a[1] as u32;
    let search = a[3] as u32;
    let flags = a[5] as u32;
    if level > 1 || search > 1 || a[4] != 0 || (flags & !2) != 0 {
        return fail(state, ERROR_INVALID_PARAMETER, INVALID);
    }
    find_first_with_options(process, state, a[0], a[2], true, level == 1, search == 1, flags == 2)
}

fn find_first_with_options(process: usize, state: &mut State, input: u64, output: u64,
                           wide: bool, basic: bool, directories: bool, large_fetch: bool) -> u64 {
    let data_size = if wide { 592 } else { 320 };
    if !writable_ok(process, output, data_size) {
        return fail(state, ERROR_NOACCESS, INVALID);
    }
    let mut raw = [0u8; PATH_MAX];
    let n = if wide {
        match wide_path_utf8(process, input, &mut raw) {
            Ok(n) => n,
            Err(e) => return fail(state, e, INVALID),
        }
    } else {
        match user_path(process, input, &mut raw) {
            Some(n) => n,
            None => return fail(state, ERROR_NOACCESS, INVALID),
        }
    };
    let raw = &raw[..n];
    // The only supported extended spelling is an absolute DOS drive.
    // Do not turn a UNC or device request into a search of local files.
    let raw = if let Some(rest) = raw.strip_prefix(br"\\?\") {
        if rest.len() < 3 || rest[1] != b':' || rest[2] != b'\\' {
            return fail(state, ERROR_NOT_SUPPORTED, INVALID);
        }
        rest
    } else if raw.get(..2).is_some_and(|prefix| prefix.iter().all(|b| matches!(b, b'/' | b'\\'))) {
        return fail(state, ERROR_NOT_SUPPORTED, INVALID);
    } else { raw };
    let n = raw.len();
    let last = raw
        .iter()
        .rposition(|&b| b == b'/' || b == b'\\')
        .map_or(0, |i| i + 1);
    let pattern_at = if last == 0 && raw.len() >= 2 && raw[1] == b':' {
        2
    } else {
        last
    };
    if pattern_at >= raw.len()
        || raw[..pattern_at].iter().any(|&b| b == b'*' || b == b'?')
        || raw.len() - pattern_at > 128
    {
        return fail(state, ERROR_INVALID_NAME, INVALID);
    }
    let mut pattern = [0u8; 128];
    let pattern_len = raw.len() - pattern_at;
    pattern[..pattern_len].copy_from_slice(&raw[pattern_at..]);
    let mut stood = [0u8; PATH_MAX];
    stood[..n].copy_from_slice(raw);
    for b in &mut stood[pattern_at..n] {
        if *b == b'*' || *b == b'?' {
            *b = b'A';
        }
    }
    let cwd = state.cwd;
    let cwd_len = state.cwd_len;
    let mut path = [0u8; PATH_MAX];
    let (drive, path_len) =
        match normalize_drive(&stood[..n], &cwd[..cwd_len], &mut path, false) {
            Ok(v) => v,
            Err(e) => return fail(state, e, INVALID),
        };
    let dir_len = path[..path_len]
        .iter()
        .rposition(|&b| b == b'/')
        .unwrap_or(0);
    if dir_len > 0
        && !matches!(drive_path_info(drive, &path[..dir_len]), Some((true, _)))
    {
        return fail(state, ERROR_PATH_NOT_FOUND, INVALID);
    }
    let Some(slot) = state.finds.iter().position(|f| !f.used) else {
        return fail(state, ERROR_NOT_ENOUGH_MEMORY, INVALID);
    };
    let generation = state.next_generation;
    state.next_generation = state.next_generation.wrapping_add(1).max(1);
    {
        let find = &mut state.finds[slot];
        find.used = true;
        find.generation = generation;
        find.drive = drive;
        find.dir = [0; PATH_MAX];
        find.dir[..dir_len].copy_from_slice(&path[..dir_len]);
        find.dir_len = dir_len;
        find.pattern = pattern;
        find.pattern_len = pattern_len;
        find.next = 0;
        find.basic = basic;
        find.directories = directories;
        find.large_fetch = large_fetch;
    }
    let find = state.finds[slot];
    let Some((entry, next)) = find_scan(&find, 0) else {
        state.finds[slot].used = false;
        return fail(state, ERROR_FILE_NOT_FOUND, INVALID);
    };
    if !put_find_data(process, output, &entry, wide) {
        state.finds[slot].used = false;
        return fail(state, ERROR_NOACCESS, INVALID);
    }
    state.finds[slot].next = next;
    serial::write(b"win32 files: FindFirstFile ");
    serial::write(if drive == DRIVE_D { b"D:/" } else { b"C:/" });
    serial::write(&path[..dir_len]);
    serial::write(b" pattern=");
    serial::write(&pattern[..pattern_len]);
    serial::write(b"\n");
    state.last_error = 0;
    find_handle(slot, generation)
}

fn find_next(process: usize, state: &mut State, a: &[u64; 12], wide: bool) -> u64 {
    let Some(slot) = state
        .finds
        .iter()
        .enumerate()
        .position(|(i, f)| f.used && find_handle(i, f.generation) == a[0])
    else {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    };
    if !writable_ok(process, a[1], if wide { 592 } else { 320 }) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    let find = state.finds[slot];
    let Some((entry, next)) = find_scan(&find, find.next) else {
        return fail(state, ERROR_NO_MORE_FILES, 0);
    };
    if !put_find_data(process, a[1], &entry, wide) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    state.finds[slot].next = next;
    state.last_error = 0;
    1
}

// ---- shell icons -----------------------------------------------------------------

/// Icon kinds, also the SHGetFileInfo system index.
const ICON_GENERIC: u8 = 0;
const ICON_FOLDER: u8 = 1;
const ICON_IMAGE: u8 = 2;
const ICON_VIDEO: u8 = 3;
const ICON_AUDIO: u8 = 4;
const ICON_TEXT: u8 = 5;
const ICON_PROGRAM: u8 = 6;
const ICON_ARCHIVE: u8 = 7;
const ICON_PDF: u8 = 8;
const ICON_DRIVE: u8 = 9;

fn icon_kind(name: &[u8], directory: bool) -> u8 {
    if directory {
        return ICON_FOLDER;
    }
    let ext = match name.iter().rposition(|&b| b == b'.') {
        Some(i) => &name[i + 1..],
        None => return ICON_GENERIC,
    };
    let is = |list: &[&[u8]]| list.iter().any(|e| ext.eq_ignore_ascii_case(e));
    if is(&[b"png", b"jpg", b"jpeg", b"gif", b"bmp", b"webp", b"ico"]) {
        ICON_IMAGE
    } else if is(&[b"mp4", b"mkv", b"avi", b"mov", b"webm", b"wmv"]) {
        ICON_VIDEO
    } else if is(&[b"mp3", b"wav", b"flac", b"ogg", b"m4a"]) {
        ICON_AUDIO
    } else if is(&[b"txt", b"md", b"log", b"ini", b"cfg", b"json", b"xml", b"csv"]) {
        ICON_TEXT
    } else if is(&[b"exe", b"dll", b"com", b"bat", b"msi"]) {
        ICON_PROGRAM
    } else if is(&[b"zip", b"rar", b"7z", b"tar", b"gz", b"xz"]) {
        ICON_ARCHIVE
    } else if is(&[b"pdf"]) {
        ICON_PDF
    } else {
        ICON_GENERIC
    }
}

fn icon_type_name(kind: u8, arabic: bool) -> &'static [u8] {
    match (kind, arabic) {
        (ICON_FOLDER, false) => b"Folder",
        (ICON_FOLDER, true) => "مجلد".as_bytes(),
        (ICON_IMAGE, false) => b"Image",
        (ICON_IMAGE, true) => "صورة".as_bytes(),
        (ICON_VIDEO, false) => b"Video",
        (ICON_VIDEO, true) => "فيديو".as_bytes(),
        (ICON_AUDIO, false) => b"Audio",
        (ICON_AUDIO, true) => "صوت".as_bytes(),
        (ICON_TEXT, false) => b"Text document",
        (ICON_TEXT, true) => "مستند نصي".as_bytes(),
        (ICON_PROGRAM, false) => b"Application",
        (ICON_PROGRAM, true) => "برنامج".as_bytes(),
        (ICON_ARCHIVE, false) => b"Archive",
        (ICON_ARCHIVE, true) => "أرشيف".as_bytes(),
        (ICON_PDF, false) => b"PDF document",
        (ICON_PDF, true) => "مستند PDF".as_bytes(),
        (ICON_DRIVE, false) => b"Drive",
        (ICON_DRIVE, true) => "قرص".as_bytes(),
        (_, false) => b"File",
        (_, true) => "ملف".as_bytes(),
    }
}

/// One pixel of Flow's own 32x32 icon for a kind, ARGB; None is
/// transparent.  Drawn shapes, no copied artwork.
fn icon_pixel(kind: u8, x: i32, y: i32) -> Option<u32> {
    let blue = 0xff2e_7fd9;
    let deep = 0xff1b_4f8a;
    let paper = 0xfff4_f7fb;
    let edge = 0xff8a_9bb0;
    let orange = 0xfff2_8c28;
    let in_rect = |x0: i32, y0: i32, x1: i32, y1: i32| {
        (x0..x1).contains(&x) && (y0..y1).contains(&y)
    };
    match kind {
        ICON_FOLDER => {
            if in_rect(2, 6, 14, 11) || in_rect(2, 10, 30, 27) {
                Some(if y < 12 { orange } else { 0xfff6_b84c })
            } else {
                None
            }
        }
        ICON_DRIVE => {
            if in_rect(3, 9, 29, 24) {
                Some(if y >= 20 { deep } else { blue })
            } else if in_rect(23, 16, 27, 19) {
                Some(0xff7d_e08a)
            } else {
                None
            }
        }
        _ => {
            // A page with a folded corner, then a kind mark.
            let page = in_rect(7, 2, 25, 30) && !(x >= 20 && y < 7 && x - 20 >= 6 - y);
            if !page {
                return None;
            }
            if x == 7 || x == 24 || y == 2 || y == 29 {
                return Some(edge);
            }
            let mark = match kind {
                ICON_IMAGE => {
                    // Sun and hills.
                    (x - 12) * (x - 12) + (y - 10) * (y - 10) <= 9
                        || (y >= 24 - (x - 9).abs() / 2 && y <= 25 && x >= 9 && x <= 23)
                }
                ICON_VIDEO => {
                    // Play triangle.
                    x >= 12 && x <= 21 && (y - 16).abs() <= (21 - x) / 2 + 1
                }
                ICON_AUDIO => {
                    // Note: stem, flag and head.
                    in_rect(17, 7, 19, 22)
                        || in_rect(17, 7, 23, 11)
                        || (x - 14) * (x - 14) + (y - 23) * (y - 23) <= 12
                }
                ICON_TEXT => {
                    (10..22).contains(&x) && [9, 13, 17, 21].contains(&y)
                }
                ICON_PROGRAM => {
                    // Window with a title bar.
                    in_rect(10, 9, 23, 24) && (y <= 12 || x == 10 || x == 22 || y == 23)
                }
                ICON_ARCHIVE => {
                    // Zipper teeth down the middle.
                    (15..18).contains(&x) && y % 4 < 2
                }
                ICON_PDF => in_rect(10, 12, 23, 20),
                _ => false,
            };
            if mark {
                Some(match kind {
                    ICON_IMAGE => 0xff3f_ae5a,
                    ICON_VIDEO => orange,
                    ICON_AUDIO => 0xff8a_5fd6,
                    ICON_PROGRAM => blue,
                    ICON_ARCHIVE => 0xffb0_7a3f,
                    ICON_PDF => 0xffd9_3b3b,
                    _ => deep,
                })
            } else {
                Some(paper)
            }
        }
    }
}

fn make_icon(state: &mut State, kind: u8) -> u64 {
    let Some(slot) = state.icons.iter().position(|i| !i.used) else {
        return 0;
    };
    let generation = state.next_generation;
    state.next_generation = state.next_generation.wrapping_add(1).max(1);
    state.icons[slot] = IconSlot {
        used: true,
        generation,
        kind,
    };
    icon_handle(slot, generation)
}

fn draw_icon(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    // DrawIcon(hdc, x, y, hicon): 32x32 at the point.
    let Some(slot) = state
        .icons
        .iter()
        .enumerate()
        .position(|(i, icon)| icon.used && icon_handle(i, icon.generation) == a[3])
    else {
        return fail(state, ERROR_INVALID_HANDLE, 0);
    };
    let kind = state.icons[slot].kind;
    let (x0, y0) = (a[1] as u32 as i32, a[2] as u32 as i32);
    let _ = process;
    let drawn = with_dc(state, a[0], |state| {
        let (cw, ch) = (state.gui.dc_w, state.gui.dc_h);
        let pixels = dc_pixels(&state.gui);
        for y in 0..32 {
            for x in 0..32 {
                if let Some(color) = icon_pixel(kind, x, y) {
                    gdi_put(pixels, cw, ch, x0 + x, y0 + y, color);
                }
            }
        }
        1
    });
    match drawn {
        Some(_) => {
            state.last_error = 0;
            1
        }
        None => fail(state, ERROR_INVALID_HANDLE, 0),
    }
}

// ---- the new operations ------------------------------------------------------------

fn files_call(process: usize, state: &mut State, operation: u64, a: &[u64; 12]) -> u64 {
    match operation {
        439 => {
            // GetLogicalDrives: C: always, D: when NTFS mounted.
            state.last_error = 0;
            (1u64 << 2) | if storage::ntfs_volume().is_some() { 1 << 3 } else { 0 }
        }
        440 | 441 => {
            // GetDriveTypeA/W(root): 3 fixed, 1 no root directory.
            let mut raw = [0u8; PATH_MAX];
            let n = if operation == 441 {
                match wide_path_utf8(process, a[0], &mut raw) {
                    Ok(n) => n,
                    Err(e) => return fail(state, e, 1),
                }
            } else {
                match user_path(process, a[0], &mut raw) {
                    Some(n) => n,
                    None => return fail(state, ERROR_NOACCESS, 1),
                }
            };
            let drive = if n >= 2 && raw[1] == b':' {
                raw[0].to_ascii_uppercase()
            } else {
                b'C'
            };
            state.last_error = 0;
            match drive {
                b'C' => 3,
                b'D' if storage::ntfs_volume().is_some() => 3,
                _ => 1,
            }
        }
        442 => volume_information(process, state, a, false),
        443 => volume_information(process, state, a, true),
        444 | 445 => {
            // FindFirstChangeNotificationA/W(path, subtree, filter)
            let mut path = [0u8; PATH_MAX];
            let (drive, len) = match drive_path_argument(
                process,
                state,
                a[0],
                operation == 445,
                true,
                &mut path,
            ) {
                Ok(v) => v,
                Err(e) => return fail(state, e, INVALID),
            };
            if drive == DRIVE_D {
                // NTFS is read-only here; nothing inside Flow can
                // change it, and a watcher that never fires would
                // be a lie by omission.  Refused by name.
                return fail(state, ERROR_NOT_SUPPORTED, INVALID);
            }
            if !matches!(drive_path_info(drive, &path[..len]), Some((true, _))) {
                return fail(state, ERROR_PATH_NOT_FOUND, INVALID);
            }
            if len > 96 {
                return fail(state, ERROR_INVALID_NAME, INVALID);
            }
            let Some(slot) = state.watches.iter().position(|w| !w.used) else {
                return fail(state, ERROR_NOT_ENOUGH_MEMORY, INVALID);
            };
            let generation = state.next_generation;
            state.next_generation = state.next_generation.wrapping_add(1).max(1);
            let watch = &mut state.watches[slot];
            watch.used = true;
            watch.generation = generation;
            watch.path = [0; 96];
            watch.path[..len].copy_from_slice(&path[..len]);
            watch.path_len = len;
            watch.seen = storage::change_generation();
            watch.subtree = a[1] as u32 != 0;
            state.last_error = 0;
            watch_handle(slot, generation)
        }
        446 => {
            // FindNextChangeNotification(handle): re-arm.
            match find_watch(state, a[0]) {
                Some(slot) => {
                    state.watches[slot].seen = storage::change_generation();
                    state.last_error = 0;
                    1
                }
                None => fail(state, ERROR_INVALID_HANDLE, 0),
            }
        }
        447 | 448 => sh_get_file_info(process, state, a, operation == 448),
        449 => {
            // ExtractIconA(instance, path, index): the type icon
            // for the named file; index -1 asks the count (1).
            if a[2] as u32 as i32 == -1 {
                state.last_error = 0;
                return 1;
            }
            let mut path = [0u8; PATH_MAX];
            let (drive, len) =
                match drive_path_argument(process, state, a[1], false, true, &mut path) {
                    Ok(v) => v,
                    Err(e) => return fail(state, e, 0),
                };
            let directory = drive_path_info(drive, &path[..len])
                .map(|(d, _)| d)
                .unwrap_or(false);
            let name = &path[..len];
            let base = match name.iter().rposition(|&b| b == b'/') {
                Some(i) => &name[i + 1..],
                None => name,
            };
            let kind = if len == 0 { ICON_DRIVE } else { icon_kind(base, directory) };
            let icon = make_icon(state, kind);
            if icon == 0 {
                return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
            }
            state.last_error = 0;
            icon
        }
        450 => draw_icon(process, state, a),
        451 => {
            // DestroyIcon
            match state
                .icons
                .iter()
                .enumerate()
                .position(|(i, icon)| icon.used && icon_handle(i, icon.generation) == a[0])
            {
                Some(slot) => {
                    state.icons[slot].used = false;
                    state.last_error = 0;
                    1
                }
                None => fail(state, ERROR_INVALID_HANDLE, 0),
            }
        }
        452 => {
            // GetDiskFreeSpaceExA(root, free_to_caller, total, free)
            let mut raw = [0u8; PATH_MAX];
            let n = match user_path(process, a[0], &mut raw) {
                Some(n) => n,
                None => return fail(state, ERROR_NOACCESS, 0),
            };
            let drive = if n >= 2 && raw[1] == b':' {
                raw[0].to_ascii_uppercase()
            } else {
                b'C'
            };
            let (total, free) = match drive {
                b'C' => match storage::free_space() {
                    Ok((free_clusters, cluster_bytes)) => {
                        let total = storage::mounted()
                            .map_or(0, |i| i.partition_sectors * 512);
                        (total, free_clusters as u64 * cluster_bytes as u64)
                    }
                    Err(_) => (0, 0),
                },
                b'D' => match storage::ntfs_volume() {
                    Some(volume) => (volume.sectors * 512, 0),
                    None => return fail(state, ERROR_PATH_NOT_FOUND, 0),
                },
                _ => return fail(state, ERROR_PATH_NOT_FOUND, 0),
            };
            for (at, value) in [(a[1], free), (a[2], total), (a[3], free)] {
                if at != 0 && !copy_to_user(process, at, &value.to_le_bytes()) {
                    return fail(state, ERROR_NOACCESS, 0);
                }
            }
            state.last_error = 0;
            1
        }
        453 => fail(state, ERROR_NOT_SUPPORTED, 0), // ReadDirectoryChangesW
        464 | 465 => disk_space_w(process, state, a, operation == 464),
        _ => fail(state, ERROR_NOT_SUPPORTED, 0),
    }
}

// These two Unicode APIs expose real, allocatable geometry for C: only.
// Flow does not guess at free space on NTFS, removable media or UNC paths.
fn disk_space_w(process: usize, state: &mut State, a: &[u64; 12], extended: bool) -> u64 {
    const ERROR_NOT_READY: u32 = 21;
    const ERROR_READ_FAULT: u32 = 30;
    let mut path = [0u8; PATH_MAX];
    let (drive, len) = if a[0] == 0 {
        // The process has a working directory on C: only.
        (DRIVE_C, 0)
    } else {
        let mut raw = [0u8; PATH_MAX];
        let n = match wide_path_utf8(process, a[0], &mut raw) {
            Ok(n) => n,
            Err(e) => return fail(state, e, 0),
        };
        let slash = |b| matches!(b, b'/' | b'\\');
        if n >= 2 && slash(raw[0]) && slash(raw[1]) {
            return fail(state, ERROR_NOT_SUPPORTED, 0);
        }
        let explicit_root = n == 3 && raw[1] == b':' && slash(raw[2]);
        if !extended && !explicit_root {
            return fail(state, ERROR_INVALID_NAME, 0);
        }
        let mut end = n;
        while end > 0 && slash(raw[end - 1]) && !(end == 3 && raw[1] == b':') && end != 1 {
            end -= 1;
        }
        match normalize_drive(&raw[..end], &state.cwd[..state.cwd_len], &mut path, true) {
            Ok(v) => v,
            Err(e) => return fail(state, e, 0),
        }
    };
    if drive != DRIVE_C {
        return fail(state, ERROR_NOT_SUPPORTED, 0);
    }
    if !storage::writable() {
        return fail(state, ERROR_NOT_READY, 0);
    }
    if len != 0 && !matches!(drive_path_info(drive, &path[..len]), Some((true, _))) {
        return fail(state, ERROR_PATH_NOT_FOUND, 0);
    }
    let outputs = &a[1..if extended { 4 } else { 5 }];
    let width = if extended { 8 } else { 4 };
    for &at in outputs {
        if at == 0 {
            if extended { continue; }
            return fail(state, ERROR_INVALID_PARAMETER, 0);
        }
        if !at.checked_add(width).is_some_and(|end| {
            regions(process).iter().any(|(lo, hi, writable)| *writable && at >= *lo && end <= *hi)
        }) {
            return fail(state, ERROR_NOACCESS, 0);
        }
    }
    let (free, total, spc) = match storage::flowdata_space_geometry() {
        Ok(stats) => stats,
        Err(_) => return fail(state, ERROR_READ_FAULT, 0),
    };
    let cluster_bytes = u64::from(spc) * 512;
    let values = if extended {
        // No per-user quota: the available and free counts agree.
        [u64::from(free) * cluster_bytes, u64::from(total) * cluster_bytes,
            u64::from(free) * cluster_bytes, 0]
    } else {
        [u64::from(spc), 512, u64::from(free), u64::from(total)]
    };
    for (&at, value) in outputs.iter().zip(values) {
        if at != 0 && !copy_to_user(process, at, &value.to_le_bytes()[..width as usize]) {
            return fail(state, ERROR_NOACCESS, 0);
        }
    }
    // As with most Win32 BOOL functions, LastError is defined on failure.
    1
}

fn volume_information(process: usize, state: &mut State, a: &[u64; 12], wide: bool) -> u64 {
    // GetVolumeInformationA/W(root, label, label_size, serial,
    // max_component, flags, fs_name, fs_size)
    let mut raw = [0u8; PATH_MAX];
    let n = if wide {
        match wide_path_utf8(process, a[0], &mut raw) {
            Ok(n) => n,
            Err(e) => return fail(state, e, 0),
        }
    } else {
        match user_path(process, a[0], &mut raw) {
            Some(n) => n,
            None => return fail(state, ERROR_NOACCESS, 0),
        }
    };
    let drive = if n >= 2 && raw[1] == b':' {
        raw[0].to_ascii_uppercase()
    } else {
        b'C'
    };
    let (label, fs_name, max_component, flags): (&[u8], &[u8], u32, u32) = match drive {
        b'C' => (b"FLOWDATA", b"FAT32", 255, 0x0000_0002),
        b'D' => match storage::ntfs_volume() {
            Some(volume) => {
                // Leak-free label copy through a static: the
                // volume struct is Copy and this call is serial.
                static mut LABEL: [u8; 64] = [0; 64];
                static mut LABEL_LEN: usize = 0;
                unsafe {
                    (*ptr::addr_of_mut!(LABEL)) = volume.label;
                    *ptr::addr_of_mut!(LABEL_LEN) = volume.label_len;
                    (
                        &(&*ptr::addr_of!(LABEL))[..*ptr::addr_of!(LABEL_LEN)],
                        b"NTFS",
                        255,
                        // FILE_CASE_PRESERVED_NAMES |
                        // FILE_UNICODE_ON_DISK | FILE_READ_ONLY_VOLUME
                        0x0000_0002 | 0x0000_0004 | 0x0008_0000,
                    )
                }
            }
            None => return fail(state, ERROR_PATH_NOT_FOUND, 0),
        },
        _ => return fail(state, ERROR_PATH_NOT_FOUND, 0),
    };
    let put_text = |at: u64, size: u64, text: &[u8]| -> bool {
        if at == 0 {
            return true;
        }
        if wide {
            let units = size as usize;
            if units == 0 {
                return false;
            }
            let mut out = [0u8; 512];
            let mut written = 0usize;
            let mut i = 0usize;
            while i < text.len() && written + 1 < units.min(256) {
                let (scalar, used) = decode_utf8_scalar(&text[i..]);
                i += used;
                if scalar >= 0x10000 {
                    continue;
                }
                out[written * 2..written * 2 + 2]
                    .copy_from_slice(&(scalar as u16).to_le_bytes());
                written += 1;
            }
            copy_to_user(process, at, &out[..(written + 1) * 2])
        } else {
            let size = size as usize;
            if size == 0 {
                return false;
            }
            let take = text.len().min(size - 1);
            copy_to_user(process, at, &text[..take])
                && copy_to_user(process, at + take as u64, &[0])
        }
    };
    let serial = if drive == b'C' && a[3] != 0 {
        let Some(serial) = storage::flowdata_volume_serial() else {
            return fail(state, ERROR_NOT_SUPPORTED, 0);
        };
        serial
    } else {
        0x464c_4f57 // Existing D: behavior; this FAT change does not implement NTFS serials.
    };
    if !put_text(a[1], a[2], label) || !put_text(a[6], a[7], fs_name) {
        return fail(state, ERROR_NOACCESS, 0);
    }
    if !put_dword(process, a[3], serial)
        || !put_dword(process, a[4], max_component)
        || !put_dword(process, a[5], flags)
    {
        return fail(state, ERROR_NOACCESS, 0);
    }
    state.last_error = 0;
    1
}

fn sh_get_file_info(process: usize, state: &mut State, a: &[u64; 12], wide: bool) -> u64 {
    // SHGetFileInfoA/W(path, attributes, info, info_size, flags)
    const SHGFI_ICON: u32 = 0x100;
    const SHGFI_DISPLAYNAME: u32 = 0x200;
    const SHGFI_TYPENAME: u32 = 0x400;
    const SHGFI_SYSICONINDEX: u32 = 0x4000;
    const SHGFI_USEFILEATTRIBUTES: u32 = 0x10;
    let flags = a[4] as u32;
    let info_size = if wide { 688 } else { 356 };
    if a[2] == 0 || (a[3] as usize) < info_size || !writable_ok(process, a[2], info_size as u64)
    {
        return fail(state, ERROR_INVALID_PARAMETER, 0);
    }
    let mut path = [0u8; PATH_MAX];
    let (drive, len) =
        match drive_path_argument(process, state, a[0], wide, true, &mut path) {
            Ok(v) => v,
            Err(e) => return fail(state, e, 0),
        };
    let (directory, exists) = if flags & SHGFI_USEFILEATTRIBUTES != 0 {
        (a[1] as u32 & 0x10 != 0, true)
    } else {
        match drive_path_info(drive, &path[..len]) {
            Some((directory, _)) => (directory, true),
            None => (false, false),
        }
    };
    if !exists {
        return fail(state, ERROR_FILE_NOT_FOUND, 0);
    }
    let name = &path[..len];
    let base = match name.iter().rposition(|&b| b == b'/') {
        Some(i) => &name[i + 1..],
        None => name,
    };
    let kind = if len == 0 {
        ICON_DRIVE
    } else {
        icon_kind(base, directory)
    };
    let icon = if flags & SHGFI_ICON != 0 {
        make_icon(state, kind)
    } else {
        0
    };
    if flags & SHGFI_ICON != 0 && icon == 0 {
        return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
    }
    // SHFILEINFO: hIcon, iIcon, dwAttributes, szDisplayName[260],
    // szTypeName[80] (units when wide).
    let mut out = [0u8; 688];
    out[..8].copy_from_slice(&icon.to_le_bytes());
    out[8..12].copy_from_slice(&(kind as i32).to_le_bytes());
    out[12..16].copy_from_slice(&(if directory { 0x10u32 } else { 0x80 }).to_le_bytes());
    let display: &[u8] = if flags & SHGFI_DISPLAYNAME != 0 {
        if len == 0 {
            if drive == DRIVE_D { b"D:\\" } else { b"C:\\" }
        } else {
            base
        }
    } else {
        &[]
    };
    let type_name: &[u8] = if flags & SHGFI_TYPENAME != 0 {
        icon_type_name(kind, false)
    } else {
        &[]
    };
    if wide {
        let put_wide = |out: &mut [u8], at: usize, text: &[u8], cap: usize| {
            let mut units = 0usize;
            let mut i = 0usize;
            while i < text.len() && units + 1 < cap {
                let (scalar, used) = decode_utf8_scalar(&text[i..]);
                i += used;
                if scalar >= 0x10000 {
                    continue;
                }
                out[at + units * 2..at + units * 2 + 2]
                    .copy_from_slice(&(scalar as u16).to_le_bytes());
                units += 1;
            }
        };
        put_wide(&mut out, 16, display, 260);
        put_wide(&mut out, 16 + 520, type_name, 80);
    } else {
        let take = display.len().min(259);
        out[16..16 + take].copy_from_slice(&display[..take]);
        let take = type_name.len().min(79);
        out[276..276 + take].copy_from_slice(&type_name[..take]);
    }
    if !copy_to_user(process, a[2], &out[..info_size]) {
        if icon != 0 {
            if let Some(slot) = state
                .icons
                .iter()
                .enumerate()
                .position(|(i, s)| s.used && icon_handle(i, s.generation) == icon)
            {
                state.icons[slot].used = false;
            }
        }
        return fail(state, ERROR_NOACCESS, 0);
    }
    state.last_error = 0;
    if flags & SHGFI_SYSICONINDEX != 0 {
        // The system image list handle a program may draw from;
        // here it names Flow's type icons, index = kind.
        0x6200_0000
    } else {
        1
    }
}

// Regular FLOWDATA file requests in the synchronous, non-alertable subset.
// Validate counted x64 structures before any disk mutation or output.
fn nt_regular_file(process: usize, state: &mut State, a: &[u64; 12], create: bool) -> u64 {
    const ACCESS_VIOLATION: u64 = 0xc000_0005;
    const INVALID_PARAMETER: u64 = 0xc000_000d;
    const ACCESS_DENIED: u64 = 0xc000_0022;
    const OBJECT_NAME_INVALID: u64 = 0xc000_0033;
    const OBJECT_NAME_NOT_FOUND: u64 = 0xc000_0034;
    const OBJECT_NAME_COLLISION: u64 = 0xc000_0035;
    const OBJECT_PATH_NOT_FOUND: u64 = 0xc000_003a;
    const SHARING_VIOLATION: u64 = 0xc000_0043;
    const FILE_LOCK_CONFLICT: u64 = 0xc000_0054;
    const INSUFFICIENT_RESOURCES: u64 = 0xc000_009a;
    const MEDIA_WRITE_PROTECTED: u64 = 0xc000_00a2;
    const FILE_IS_A_DIRECTORY: u64 = 0xc000_00ba;
    const NOT_SUPPORTED: u64 = 0xc000_00bb;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const GENERIC_READ_WRITE: u32 = 0xc000_0000;
    const FILE_RIGHTS: u32 = 0x0000_0007 | FILE_WRITE_ATTRIBUTES;
    const ORDINARY_WRITE: u32 = 0x4000_0002;
    const FILE_SUPERSEDE: u32 = 0;
    const FILE_OPEN: u32 = 1;
    const FILE_CREATE: u32 = 2;
    const FILE_OPEN_IF: u32 = 3;
    const FILE_OVERWRITE: u32 = 4;
    const FILE_OVERWRITE_IF: u32 = 5;
    const FILE_OPENED: u64 = 1;
    const FILE_CREATED: u64 = 2;
    const FILE_OVERWRITTEN: u64 = 3;

    let (out, iosb) = (a[0], a[3]);
    if !user_write_range(process, out, 8) || !user_write_range(process, iosb, 16) {
        return ACCESS_VIOLATION;
    }
    if io_ranges_overlap(out, 8, iosb, 16) { return INVALID_PARAMETER; }
    let desired = a[1] as u32;
    let (share, disposition, options) = if create {
        (a[6] as u32, a[7] as u32, a[8] as u32)
    } else {
        (a[4] as u32, FILE_OPEN, a[5] as u32)
    };
    let win_disposition = match disposition {
        FILE_OPEN => 3,         // OPEN_EXISTING
        FILE_CREATE => 1,       // CREATE_NEW
        FILE_OPEN_IF => 4,      // OPEN_ALWAYS
        FILE_OVERWRITE => 5,   // TRUNCATE_EXISTING
        FILE_OVERWRITE_IF => 2, // CREATE_ALWAYS
        FILE_SUPERSEDE => return NOT_SUPPORTED, // requires DELETE and a new identity
        _ => return INVALID_PARAMETER,
    };
    if desired & (SYNCHRONIZE | GENERIC_READ_WRITE) == 0
        || share & !u32::from(storage::FLOW_SHARE_ALL) != 0
    {
        return INVALID_PARAMETER;
    }
    if desired & !(SYNCHRONIZE | GENERIC_READ_WRITE | FILE_RIGHTS) != 0
        || desired & (GENERIC_READ_WRITE | FILE_RIGHTS) == 0
        || !matches!(options, 0x20 | 0x60)
        || !storage::flowdata_mounted()
    {
        return NOT_SUPPORTED;
    }
    if create {
        // Allow only default attributes and no EAs or preallocation.
        if !matches!(a[5] as u32, 0 | 0x80) || a[9] != 0 || a[10] as u32 != 0 {
            return NOT_SUPPORTED;
        }
        if a[4] != 0 {
            let mut raw = [0; 8];
            if !copy_from_user(process, a[4], &mut raw) { return ACCESS_VIOLATION; }
            match i64::from_le_bytes(raw) {
                0 => {},
                negative if negative < 0 => return INVALID_PARAMETER,
                _ => return NOT_SUPPORTED,
            }
        }
    }
    let u32_at = |b: &[u8], at| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let u64_at = |b: &[u8], at| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
    let mut attrs = [0u8; 48];
    if !copy_from_user(process, a[2], &mut attrs) { return ACCESS_VIOLATION; }
    if u32_at(&attrs, 0) != 48 { return INVALID_PARAMETER; }
    // C: uses case-insensitive FAT lookup; no inheritance, root handle,
    // alternate namespaces, or security descriptor/SQOS is implemented.
    if u64_at(&attrs, 8) != 0 || u32_at(&attrs, 24) != 0x40
        || u64_at(&attrs, 32) != 0 || u64_at(&attrs, 40) != 0
    {
        return NOT_SUPPORTED;
    }
    let mut name = [0u8; 16];
    if !copy_from_user(process, u64_at(&attrs, 16), &mut name) { return ACCESS_VIOLATION; }
    let bytes = u16::from_le_bytes([name[0], name[1]]) as usize;
    let capacity = u16::from_le_bytes([name[2], name[3]]) as usize;
    let mut utf16 = [0u8; PATH_INPUT_MAX * 2];
    if bytes == 0 || bytes > utf16.len() || bytes > capacity || (bytes | capacity) & 1 != 0 {
        return OBJECT_NAME_INVALID;
    }
    if !copy_from_user(process, u64_at(&name, 8), &mut utf16[..bytes]) {
        return ACCESS_VIOLATION;
    }
    let mut raw = [0u8; PATH_INPUT_MAX];
    let (mut i, mut n) = (0, 0);
    while i < bytes / 2 {
        let Some(scalar) = decode_utf16(&utf16, bytes / 2, &mut i) else {
            return OBJECT_NAME_INVALID;
        };
        if scalar == 0 { return OBJECT_NAME_INVALID; }
        let mut tmp = [0; 4];
        let len = encode_utf8_scalar(scalar, &mut tmp);
        if n + len >= raw.len() { return OBJECT_NAME_INVALID; }
        raw[n..n + len].copy_from_slice(&tmp[..len]);
        n += len;
    }
    let Some(dos) = raw[..n].strip_prefix(br"\??\") else { return OBJECT_NAME_INVALID; };
    if dos.len() < 3 || !dos[..3].eq_ignore_ascii_case(br"C:\") { return NOT_SUPPORTED; }
    if dos.len() == 3 { return FILE_IS_A_DIRECTORY; }
    if dos.get(3) == Some(&b'\\') || dos.contains(&b'/') { return OBJECT_NAME_INVALID; }
    let mut path = [0; PATH_MAX];
    let Ok((DRIVE_C, len)) = normalize_drive(dos, &[], &mut path, false) else {
        return OBJECT_NAME_INVALID;
    };
    let existing = storage::path_entry_info(&path[..len]);
    let overwrites = matches!(disposition, FILE_OVERWRITE | FILE_OVERWRITE_IF);
    match existing {
        Some(info) if info.directory => return FILE_IS_A_DIRECTORY,
        Some(_) if disposition == FILE_CREATE => return OBJECT_NAME_COLLISION,
        Some(info) if info.attributes & 1 != 0 && desired & (ORDINARY_WRITE | 4) != 0 => {
            return ACCESS_DENIED;
        }
        None => {
            if let Some(split) = path[..len].iter().rposition(|&b| b == b'/') {
                if !storage::path_info(&path[..split]).is_some_and(|(dir, _)| dir) {
                    return OBJECT_PATH_NOT_FOUND;
                }
            }
            if matches!(disposition, FILE_OPEN | FILE_OVERWRITE) {
                return OBJECT_NAME_NOT_FOUND;
            }
        }
        _ => {}
    }
    if overwrites && desired & ORDINARY_WRITE == 0 { return ACCESS_DENIED; }
    let mut open_args = [0u64; 12];
    let mut data_access = desired & (GENERIC_READ_WRITE | FILE_RIGHTS);
    // FILE_APPEND_DATA only forces append when no ordinary write right
    // is granted. Do not let a combined native mask become append-only.
    if data_access & ORDINARY_WRITE != 0 { data_access &= !4; }
    open_args[1] = u64::from(data_access);
    open_args[2] = u64::from(share);
    open_args[4] = win_disposition;
    let saved_error = state.last_error;
    let handle = open_regular_file(process, state, &open_args, DRIVE_C, path, len);
    let error = state.last_error;
    state.last_error = saved_error;
    if handle == INVALID {
        return match error {
            ERROR_SHARING_VIOLATION => SHARING_VIOLATION,
            ERROR_FILE_NOT_FOUND => OBJECT_NAME_NOT_FOUND,
            ERROR_FILE_EXISTS | ERROR_ALREADY_EXISTS => OBJECT_NAME_COLLISION,
            ERROR_PATH_NOT_FOUND => OBJECT_PATH_NOT_FOUND,
            ERROR_INVALID_NAME => OBJECT_NAME_INVALID,
            ERROR_LOCK_VIOLATION => FILE_LOCK_CONFLICT,
            ERROR_WRITE_PROTECT => MEDIA_WRITE_PROTECTED,
            ERROR_NOT_ENOUGH_MEMORY => INSUFFICIENT_RESOURCES,
            ERROR_NOT_SUPPORTED => NOT_SUPPORTED,
            _ => ACCESS_DENIED,
        };
    }
    let mut status = [0u8; 16];
    let information = match (existing.is_some(), overwrites) {
        (false, _) => FILE_CREATED,
        (true, true) => FILE_OVERWRITTEN,
        (true, false) => FILE_OPENED,
    };
    status[8..].copy_from_slice(&information.to_le_bytes());
    let _ = copy_to_user(process, out, &handle.to_le_bytes());
    let _ = copy_to_user(process, iosb, &status);
    0
}

const NT_USE_FILE_POINTER: i64 = -2;
const NT_WRITE_TO_END: i64 = -1;

fn nt_io_offset(process: usize, pointer: u64) -> Option<i64> {
    if pointer == 0 { return Some(NT_USE_FILE_POINTER); }
    let mut bytes = [0u8; 8];
    copy_from_user(process, pointer, &mut bytes).then_some(i64::from_le_bytes(bytes))
}

/// Synchronous buffered reads on ordinary FLOWDATA files. Native event,
/// APC, and asynchronous modes are not routed through a synchronous read.
fn nt_read_file(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    const STATUS_ACCESS_VIOLATION: u64 = 0xc000_0005;
    const STATUS_INVALID_HANDLE: u64 = 0xc000_0008;
    const STATUS_INVALID_PARAMETER: u64 = 0xc000_000d;
    const STATUS_END_OF_FILE: u64 = 0xc000_0011;
    const STATUS_ACCESS_DENIED: u64 = 0xc000_0022;
    const STATUS_FILE_LOCK_CONFLICT: u64 = 0xc000_0054;
    const STATUS_NOT_SUPPORTED: u64 = 0xc000_00bb;
    const STATUS_IO_DEVICE_ERROR: u64 = 0xc000_0185;
    let Some(slot) = find_file(state, a[0]) else {
        if find_volume_handle(state, a[0]).is_some() { return STATUS_ACCESS_DENIED; }
        if find_named_pipe(process, a[0]).is_some() { return STATUS_NOT_SUPPORTED; }
        return STATUS_INVALID_HANDLE;
    };
    let file = state.files[slot];
    if !file.readable { return STATUS_ACCESS_DENIED; }
    if file.overlapped || file.drive != DRIVE_C || !storage::mounted().is_some_and(|d| d.flowdata)
        || a[1] != 0 || a[2] != 0 || a[3] != 0 || a[8] != 0
    {
        return STATUS_NOT_SUPPORTED;
    }
    let (iosb, buffer, wanted) = (a[4], a[5], a[6] as u32 as usize);
    if wanted > FILE_CHUNK { return STATUS_NOT_SUPPORTED; }
    if !user_write_range(process, iosb, 16)
        || (wanted != 0 && !user_write_range(process, buffer, wanted))
    {
        return STATUS_ACCESS_VIOLATION;
    }
    if io_ranges_overlap(iosb, 16, buffer, wanted as u64) { return STATUS_INVALID_PARAMETER; }
    let start = match nt_io_offset(process, a[7]) {
        None => return STATUS_ACCESS_VIOLATION,
        Some(NT_USE_FILE_POINTER) => file.position,
        Some(explicit) if explicit >= 0 => explicit as usize,
        _ => return STATUS_INVALID_PARAMETER,
    };
    if !refresh_file(state, slot) { return STATUS_ACCESS_DENIED; }
    let n = wanted.min(state.files[slot].size.saturating_sub(start));
    let path = &file.path[..file.path_len];
    let status = if wanted != 0 && n == 0 {
        STATUS_END_OF_FILE
    } else {
        if n != 0 {
            // Bound the FAT chain traversal as well as the transfer, as
            // with the deferred read path. Nothing is copied on I/O error.
            if (start + n) as u64 > OVERLAPPED_READ_WINDOW { return STATUS_NOT_SUPPORTED; }
            if file_range_conflict(process, a[0], path, start as u64, n as u64, false) {
                return STATUS_FILE_LOCK_CONFLICT;
            }
            let scratch = unsafe { &mut *ptr::addr_of_mut!(SCRATCH) };
            if storage::read_file_at(path, start, &mut scratch[..n]) != Some(n) {
                return STATUS_IO_DEVICE_ERROR;
            }
            let _ = copy_to_user(process, buffer, &scratch[..n]);
            state.files[slot].position = start + n;
        }
        0
    };
    let mut result = [0u8; 16];
    result[..8].copy_from_slice(&status.to_le_bytes());
    result[8..].copy_from_slice(&(n as u64).to_le_bytes());
    let _ = copy_to_user(process, iosb, &result);
    status
}

/// A single guarded on-disk write on an already-open synchronous file.
/// Native arguments cannot create a new handle or widen its write rights.
fn nt_write_file(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    const STATUS_ACCESS_VIOLATION: u64 = 0xc000_0005;
    const STATUS_INVALID_HANDLE: u64 = 0xc000_0008;
    const STATUS_INVALID_PARAMETER: u64 = 0xc000_000d;
    const STATUS_ACCESS_DENIED: u64 = 0xc000_0022;
    const STATUS_OBJECT_NAME_NOT_FOUND: u64 = 0xc000_0034;
    const STATUS_FILE_LOCK_CONFLICT: u64 = 0xc000_0054;
    const STATUS_DISK_FULL: u64 = 0xc000_007f;
    const STATUS_MEDIA_WRITE_PROTECTED: u64 = 0xc000_00a2;
    const STATUS_NOT_SUPPORTED: u64 = 0xc000_00bb;
    const STATUS_IO_DEVICE_ERROR: u64 = 0xc000_0185;
    let Some(slot) = find_file(state, a[0]) else {
        if find_volume_handle(state, a[0]).is_some() { return STATUS_ACCESS_DENIED; }
        if find_named_pipe(process, a[0]).is_some() { return STATUS_NOT_SUPPORTED; }
        return STATUS_INVALID_HANDLE;
    };
    let file = state.files[slot];
    if !file.writable { return STATUS_ACCESS_DENIED; }
    if file.overlapped || file.drive != DRIVE_C || a[1] != 0 || a[2] != 0 || a[3] != 0 || a[8] != 0 {
        return STATUS_NOT_SUPPORTED;
    }
    if !storage::writable() { return STATUS_MEDIA_WRITE_PROTECTED; }
    let (iosb, buffer, wanted) = (a[4], a[5], a[6] as u32 as usize);
    if wanted > FILE_CHUNK { return STATUS_NOT_SUPPORTED; }
    if !user_write_range(process, iosb, 16) || (wanted != 0 && !user_range(process, buffer, wanted as u64)) {
        return STATUS_ACCESS_VIOLATION;
    }
    if io_ranges_overlap(iosb, 16, buffer, wanted as u64) { return STATUS_INVALID_PARAMETER; }
    let offset = if file.append { Some(NT_WRITE_TO_END) } else { nt_io_offset(process, a[7]) };
    if !refresh_file(state, slot) { return STATUS_OBJECT_NAME_NOT_FOUND; }
    let size = state.files[slot].size;
    let start = match offset {
        None => return STATUS_ACCESS_VIOLATION,
        Some(NT_USE_FILE_POINTER) => file.position,
        Some(NT_WRITE_TO_END) => size,
        Some(explicit) if explicit >= 0 => explicit as usize,
        _ => return STATUS_INVALID_PARAMETER,
    };
    if wanted != 0 {
        // The FAT writer validates the entire old chain. Limit file size
        // as well as transfer length, and don't stretch a gap at all.
        let Some(end) = start.checked_add(wanted).filter(|&end| end as u64 <= OVERLAPPED_READ_WINDOW) else {
            return STATUS_NOT_SUPPORTED;
        };
        if start > size || size as u64 > OVERLAPPED_READ_WINDOW { return STATUS_NOT_SUPPORTED; }
        let path = &file.path[..file.path_len];
        if file_range_conflict(process, a[0], path, start as u64, wanted as u64, true) {
            return STATUS_FILE_LOCK_CONFLICT;
        }
        let scratch = unsafe { &mut *ptr::addr_of_mut!(SCRATCH) };
        if !copy_from_user(process, buffer, &mut scratch[..wanted]) { return STATUS_ACCESS_VIOLATION; }
        match storage::write_at(path, start, &scratch[..wanted]) {
            Ok(n) if n == wanted => {},
            Err(why) if why.starts_with("protected:") => return STATUS_ACCESS_DENIED,
            Err("that file does not exist") => return STATUS_OBJECT_NAME_NOT_FOUND,
            Err("the disk is full") => return STATUS_DISK_FULL,
            _ => return STATUS_IO_DEVICE_ERROR,
        }
        state.files[slot].position = end;
        state.files[slot].size = size.max(end);
    }
    let mut result = [0u8; 16];
    result[8..].copy_from_slice(&(wanted as u64).to_le_bytes());
    let _ = copy_to_user(process, iosb, &result);
    0
}
