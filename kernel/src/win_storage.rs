// ---- IStorage tree ---------------------------------------------------------
//
// One storage file at a time over an original Flow container on
// FLOWDATA ("FLOWSTG2": entry table, then stream bytes; the older
// "FLOWSTG1" root-only files still open and are upgraded on the
// next commit).  It is not Microsoft compound-file format and does
// not claim to be; a file Flow did not write is refused.  The tree
// is real: substorages inside substorages, streams inside them,
// enumeration per storage, rename/destroy/copy/move of elements,
// and the whole tree written back on Commit or last release, so
// it survives a reboot.  Bounds, stated: 32 elements in the whole
// tree, depth 8, 31-byte ASCII names (case-insensitive, as OLE
// names are), 16 KiB per stream, eight IStorage objects and four
// enumerators open at once.  Direct mode only: transacted storage
// is refused by name.

const STG_E_FILEALREADYEXISTS: u64 = 0x8003_0050;
const OLE_STORAGE_ENTRIES: usize = 32;
const OLE_STORAGE_STREAM_MAX: usize = 16 * 1024;
const OLE_STORAGE_DEPTH_MAX: usize = 8;
const OLE_ENTRY_STREAM: u8 = 0;
const OLE_ENTRY_STORAGE: u8 = 1;

#[derive(Clone, Copy)]
struct OleStorageEntry {
    used: bool,
    kind: u8,
    /// Parent substorage entry, or -1 for a child of the root.
    parent: i32,
    generation: u32,
    name: [u8; 32],
    name_len: usize,
    len: usize,
    clsid: [u8; 16],
    state_bits: u32,
}
const NO_OLE_STORAGE_ENTRY: OleStorageEntry = OleStorageEntry {
    used: false, kind: OLE_ENTRY_STREAM, parent: -1, generation: 0,
    name: [0; 32], name_len: 0, len: 0, clsid: [0; 16], state_bits: 0,
};

#[derive(Clone, Copy)]
struct OleStorage {
    open: bool,
    writable: bool,
    dirty: bool,
    epoch: u32,
    next_generation: u32,
    path: [u8; 64],
    path_len: usize,
    clsid: [u8; 16],
    state_bits: u32,
    entries: [OleStorageEntry; OLE_STORAGE_ENTRIES],
}
const NO_OLE_STORAGE: OleStorage = OleStorage {
    open: false, writable: false, dirty: false, epoch: 0,
    next_generation: 1, path: [0; 64], path_len: 0, clsid: [0; 16],
    state_bits: 0,
    entries: [NO_OLE_STORAGE_ENTRY; OLE_STORAGE_ENTRIES],
};

/// One open IStorage object: the root (node -1) or a substorage
/// entry.  The epoch ties it to the loaded tree; a Revert makes
/// every other object stale rather than letting it point into a
/// tree that was reloaded under it.
#[derive(Clone, Copy)]
struct OleStorageObject {
    used: bool,
    node: i32,
    epoch: u32,
}
const NO_OLE_STORAGE_OBJECT: OleStorageObject =
    OleStorageObject { used: false, node: -1, epoch: 0 };

#[derive(Clone, Copy)]
struct OleEnumStat {
    used: bool,
    node: i32,
    epoch: u32,
    at: usize,
}
const NO_OLE_ENUM_STAT: OleEnumStat =
    OleEnumStat { used: false, node: -1, epoch: 0, at: 0 };

static mut OLE_STORAGE_STATE: OleStorage = NO_OLE_STORAGE;
static mut OLE_STORAGE_DATA: [[u8; OLE_STORAGE_STREAM_MAX];
    OLE_STORAGE_ENTRIES] = [[0; OLE_STORAGE_STREAM_MAX];
    OLE_STORAGE_ENTRIES];
static mut OLE_STORAGE_OBJECTS: [OleStorageObject; 8] =
    [NO_OLE_STORAGE_OBJECT; 8];
static mut OLE_ENUM_STATS_STATE: [OleEnumStat; 4] =
    [NO_OLE_ENUM_STAT; 4];
/// Serialised container bounce (header + table + all data).
static mut OLE_STORAGE_FILE: [u8; 4096
    + OLE_STORAGE_ENTRIES * OLE_STORAGE_STREAM_MAX] =
    [0; 4096 + OLE_STORAGE_ENTRIES * OLE_STORAGE_STREAM_MAX];

fn ole_storage() -> &'static mut OleStorage {
    unsafe { &mut *ptr::addr_of_mut!(OLE_STORAGE_STATE) }
}

fn ole_storage_write_entry(entry: usize, generation: u32,
                           bytes: &[u8]) -> bool {
    if entry >= OLE_STORAGE_ENTRIES
        || bytes.len() > OLE_STORAGE_STREAM_MAX
        || !ole_storage().open
        || !ole_storage().entries[entry].used
        || ole_storage().entries[entry].kind != OLE_ENTRY_STREAM
        || ole_storage().entries[entry].generation != generation
    {
        serial::write(b"ole: storage stream write refused (gone or over 16 KiB)\n");
        return false;
    }
    unsafe {
        (&mut (*ptr::addr_of_mut!(OLE_STORAGE_DATA))[entry])
            [..bytes.len()].copy_from_slice(bytes);
    }
    ole_storage().entries[entry].len = bytes.len();
    ole_storage().dirty = true;
    true
}

/// Serialise and write the container file (always FLOWSTG2).
fn ole_storage_commit() -> bool {
    let storage = *ole_storage();
    if !storage.open {
        return false;
    }
    let file = unsafe { &mut *ptr::addr_of_mut!(OLE_STORAGE_FILE) };
    file[..8].copy_from_slice(b"FLOWSTG2");
    file[8..24].copy_from_slice(&storage.clsid);
    file[24..28].copy_from_slice(&storage.state_bits.to_le_bytes());
    file[28..32].copy_from_slice(
        &(OLE_STORAGE_ENTRIES as u32).to_le_bytes());
    let mut at = 32usize;
    for entry in &storage.entries {
        file[at] = entry.used as u8;
        file[at + 1] = entry.kind;
        file[at + 2] = entry.name_len as u8;
        file[at + 3] = entry.parent as i8 as u8;
        file[at + 4..at + 36].copy_from_slice(&entry.name);
        file[at + 36..at + 40]
            .copy_from_slice(&(entry.len as u32).to_le_bytes());
        file[at + 40..at + 56].copy_from_slice(&entry.clsid);
        file[at + 56..at + 60]
            .copy_from_slice(&entry.state_bits.to_le_bytes());
        file[at + 60..at + 64]
            .copy_from_slice(&entry.generation.to_le_bytes());
        at += 64;
    }
    for (i, entry) in storage.entries.iter().enumerate() {
        if entry.used && entry.kind == OLE_ENTRY_STREAM
            && entry.len > 0
        {
            let data = unsafe {
                &(*ptr::addr_of!(OLE_STORAGE_DATA))[i]
            };
            file[at..at + entry.len]
                .copy_from_slice(&data[..entry.len]);
            at += entry.len;
        }
    }
    let ok = storage::write_file(&storage.path[..storage.path_len],
                                 &file[..at]).is_ok();
    if ok {
        ole_storage().dirty = false;
    }
    ok
}

/// Load a FLOWSTG2 tree, or a legacy FLOWSTG1 root, into state.
/// The whole file is checked before any of it is believed: entry
/// kinds, parents forming a tree of bounded depth, name lengths
/// and stream lengths inside the file.
fn ole_storage_load(path: &[u8]) -> bool {
    let Some((false, size)) = storage::path_info(path) else {
        return false;
    };
    let file = unsafe { &mut *ptr::addr_of_mut!(OLE_STORAGE_FILE) };
    if size as usize > file.len() || (size as usize) < 32 {
        return false;
    }
    let mut read = 0usize;
    while read < size as usize {
        let want = (size as usize - read).min(64 * 1024);
        match storage::read_file_at(path, read,
                                    &mut file[read..read + want]) {
            Some(n) if n > 0 => read += n,
            _ => return false,
        }
    }
    let version = if &file[..8] == b"FLOWSTG2" {
        2
    } else if &file[..8] == b"FLOWSTG1" {
        1
    } else {
        return false;
    };
    let epoch = ole_storage().epoch.wrapping_add(1).max(1);
    let mut storage = NO_OLE_STORAGE;
    storage.open = true;
    storage.epoch = epoch;
    storage.path[..path.len()].copy_from_slice(path);
    storage.path_len = path.len();
    storage.clsid.copy_from_slice(&file[8..24]);
    storage.state_bits =
        u32::from_le_bytes(file[24..28].try_into().unwrap());
    let mut at = 32usize;
    if version == 1 {
        for entry in storage.entries[..16].iter_mut() {
            if at + 40 > read {
                return false;
            }
            entry.used = file[at] != 0;
            entry.kind = OLE_ENTRY_STREAM;
            entry.parent = -1;
            entry.name_len = (file[at + 1] as usize).min(31);
            entry.name.copy_from_slice(&file[at + 2..at + 34]);
            entry.len = u32::from_le_bytes(
                file[at + 34..at + 38].try_into().unwrap()) as usize;
            entry.generation = 1;
            if entry.len > OLE_STORAGE_STREAM_MAX {
                return false;
            }
            at += 40;
        }
    } else {
        if u32::from_le_bytes(file[28..32].try_into().unwrap())
            as usize != OLE_STORAGE_ENTRIES
        {
            return false;
        }
        for entry in storage.entries.iter_mut() {
            if at + 64 > read {
                return false;
            }
            entry.used = file[at] != 0;
            entry.kind = file[at + 1];
            entry.name_len = file[at + 2] as usize;
            entry.parent = file[at + 3] as i8 as i32;
            entry.name.copy_from_slice(&file[at + 4..at + 36]);
            entry.len = u32::from_le_bytes(
                file[at + 36..at + 40].try_into().unwrap()) as usize;
            entry.clsid.copy_from_slice(&file[at + 40..at + 56]);
            entry.state_bits = u32::from_le_bytes(
                file[at + 56..at + 60].try_into().unwrap());
            entry.generation = u32::from_le_bytes(
                file[at + 60..at + 64].try_into().unwrap()).max(1);
            if entry.used {
                if entry.kind > OLE_ENTRY_STORAGE
                    || entry.name_len == 0 || entry.name_len > 31
                    || entry.len > OLE_STORAGE_STREAM_MAX
                    || (entry.kind == OLE_ENTRY_STORAGE
                        && entry.len != 0)
                    || entry.parent < -1
                    || (entry.parent >= 0
                        && entry.parent as usize
                            >= OLE_STORAGE_ENTRIES)
                {
                    return false;
                }
            }
            at += 64;
        }
        // Parents must be used storages, and the tree bounded.
        for i in 0..OLE_STORAGE_ENTRIES {
            if !storage.entries[i].used {
                continue;
            }
            let mut parent = storage.entries[i].parent;
            let mut depth = 0usize;
            while parent >= 0 {
                depth += 1;
                if depth > OLE_STORAGE_DEPTH_MAX
                    || parent as usize == i
                {
                    return false;
                }
                let p = storage.entries[parent as usize];
                if !p.used || p.kind != OLE_ENTRY_STORAGE {
                    return false;
                }
                parent = p.parent;
            }
        }
        storage.next_generation = storage.entries.iter()
            .map(|e| e.generation).max().unwrap_or(0) + 1;
    }
    for (i, entry) in storage.entries.iter().enumerate() {
        if entry.used && entry.kind == OLE_ENTRY_STREAM
            && entry.len > 0
        {
            if at + entry.len > read {
                return false;
            }
            unsafe {
                (&mut (*ptr::addr_of_mut!(OLE_STORAGE_DATA))[i])
                    [..entry.len]
                    .copy_from_slice(&file[at..at + entry.len]);
            }
            at += entry.len;
        }
    }
    *ole_storage() = storage;
    true
}

fn ole_storage_name(process: usize, at: u64)
    -> Option<([u8; 32], usize)>
{
    let mut wide = [0u16; 32];
    let len = user_wide_string(process, at, &mut wide)?;
    if len == 0 || len > 31
        || wide[..len].iter().any(|&c| !(0x21..=0x7e).contains(&c))
        || wide[..len].contains(&(b'/' as u16))
        || wide[..len].contains(&(b'\\' as u16))
    {
        return None;
    }
    let mut name = [0u8; 32];
    for i in 0..len {
        name[i] = wide[i] as u8;
    }
    Some((name, len))
}

fn ole_storage_find(node: i32, name: &[u8]) -> Option<usize> {
    ole_storage().entries.iter().position(|entry| {
        entry.used && entry.parent == node
            && entry.name[..entry.name_len]
                .eq_ignore_ascii_case(name)
    })
}

fn ole_storage_depth(node: i32) -> usize {
    let mut depth = 0usize;
    let mut at = node;
    while at >= 0 && depth <= OLE_STORAGE_DEPTH_MAX {
        depth += 1;
        at = ole_storage().entries[at as usize].parent;
    }
    depth
}

fn ole_storage_is_descendant(entry: usize, ancestor: i32) -> bool {
    let mut at = ole_storage().entries[entry].parent;
    loop {
        if at == ancestor {
            return true;
        }
        if at < 0 {
            return false;
        }
        at = ole_storage().entries[at as usize].parent;
    }
}

fn ole_storage_destroy(entry: usize) {
    // Children first, then the element itself.
    for i in 0..OLE_STORAGE_ENTRIES {
        if ole_storage().entries[i].used
            && ole_storage().entries[i].parent == entry as i32
        {
            ole_storage_destroy(i);
        }
    }
    ole_storage().entries[entry] = NO_OLE_STORAGE_ENTRY;
    ole_storage().dirty = true;
}

fn ole_storage_new_entry(node: i32, kind: u8, name: [u8; 32],
                         name_len: usize) -> Option<usize> {
    let free = ole_storage().entries.iter().position(|e| !e.used)?;
    let generation = ole_storage().next_generation;
    ole_storage().next_generation =
        generation.wrapping_add(1).max(1);
    ole_storage().entries[free] = OleStorageEntry {
        used: true, kind, parent: node, generation, name, name_len,
        len: 0, clsid: [0; 16], state_bits: 0,
    };
    ole_storage().dirty = true;
    Some(free)
}

fn ole_storage_object(slot: usize) -> Option<OleStorageObject> {
    if !(OLE_STORAGES..OLE_ENUM_STATS).contains(&slot) {
        return None;
    }
    let object = unsafe {
        (*ptr::addr_of!(OLE_STORAGE_OBJECTS))[slot - OLE_STORAGES]
    };
    if !object.used || !ole_storage().open
        || object.epoch != ole_storage().epoch
    {
        return None;
    }
    if object.node >= 0 {
        let entry = ole_storage().entries[object.node as usize];
        if !entry.used || entry.kind != OLE_ENTRY_STORAGE {
            return None;
        }
    }
    Some(object)
}

fn ole_make_storage_object(process: usize, node: i32, out: u64)
    -> u64
{
    let Some(free) = gfx_free_slot(OLE_STORAGES..OLE_ENUM_STATS)
    else {
        serial::write(b"ole: storage refused, eight IStorage objects open\n");
        return E_OUTOFMEMORY;
    };
    unsafe {
        (*ptr::addr_of_mut!(OLE_STORAGE_OBJECTS))[free - OLE_STORAGES] =
            OleStorageObject {
                used: true, node, epoch: ole_storage().epoch,
            };
    }
    let address = gfx_make(process, free, DX_NONE);
    if gfx_out(process, out, address) { S_OK } else { E_POINTER }
}

fn ole_storage_release(slot: usize) {
    if (OLE_STORAGES..OLE_ENUM_STATS).contains(&slot) {
        unsafe {
            (*ptr::addr_of_mut!(OLE_STORAGE_OBJECTS))
                [slot - OLE_STORAGES] = NO_OLE_STORAGE_OBJECT;
        }
        // The last storage object going away commits a dirty
        // writable tree and closes the file, as a file stream's
        // last release writes it back.
        let any = unsafe {
            (*ptr::addr_of!(OLE_STORAGE_OBJECTS))
                .iter().any(|o| o.used)
        };
        if !any && ole_storage().open {
            if ole_storage().dirty && ole_storage().writable {
                ole_storage_commit();
            }
            *ole_storage() = NO_OLE_STORAGE;
            serial::write(b"ole: storage closed, last object released\n");
        }
    } else if (OLE_ENUM_STATS..OLE_DRAG_DATA).contains(&slot) {
        unsafe {
            (*ptr::addr_of_mut!(OLE_ENUM_STATS_STATE))
                [slot - OLE_ENUM_STATS] = NO_OLE_ENUM_STAT;
        }
    }
}

/// One STATSTG for an entry; the name goes through the task
/// allocator when asked for, as STATSTG expects.
fn ole_write_statstg(process: usize, at: u64, entry: usize,
                     name: bool) -> bool {
    let e = ole_storage().entries[entry];
    let mut raw = [0u8; 80];
    let kind = if e.kind == OLE_ENTRY_STORAGE { 1u32 } else { 2u32 };
    raw[8..12].copy_from_slice(&kind.to_le_bytes());
    let size = if e.kind == OLE_ENTRY_STORAGE {
        ole_storage_subtree_bytes(entry as i32)
    } else {
        e.len
    };
    raw[16..24].copy_from_slice(&(size as u64).to_le_bytes());
    raw[48..52].copy_from_slice(&2u32.to_le_bytes()); // read/write
    raw[56..72].copy_from_slice(&e.clsid);
    raw[72..76].copy_from_slice(&e.state_bits.to_le_bytes());
    if name {
        let state = state();
        let Some(block) = global_alloc(process, state,
                                       (e.name_len + 1) * 2, 0)
        else {
            return false;
        };
        let address = global_address(&state.globals[block]);
        let mut wide = [0u8; 64];
        for i in 0..e.name_len {
            wide[i * 2] = e.name[i];
        }
        copy_to_user(process, address, &wide[..(e.name_len + 1) * 2]);
        raw[..8].copy_from_slice(&address.to_le_bytes());
    }
    copy_to_user(process, at, &raw)
}

fn ole_storage_subtree_bytes(node: i32) -> usize {
    let mut total = 0usize;
    for (i, entry) in ole_storage().entries.iter().enumerate() {
        if entry.used && entry.kind == OLE_ENTRY_STREAM
            && (entry.parent == node
                || ole_storage_is_descendant(i, node))
        {
            total += entry.len;
        }
    }
    total
}

fn ole_storage_subtree_count(entry: usize) -> usize {
    let mut count = 1;
    for i in 0..OLE_STORAGE_ENTRIES {
        let child = ole_storage().entries[i];
        if child.used && child.parent == entry as i32 {
            count += ole_storage_subtree_count(i);
        }
    }
    count
}

fn ole_storage_subtree_height(entry: usize) -> usize {
    let mut height = 0usize;
    for i in 0..OLE_STORAGE_ENTRIES {
        let child = ole_storage().entries[i];
        if child.used && child.parent == entry as i32 {
            height = height
                .max(ole_storage_subtree_height(i) + 1);
        }
    }
    height
}

/// The whole copy proved before the first entry is made: no
/// name collision at the destination, room for the subtree,
/// and depth to spare.  A refused copy changes nothing.
fn ole_storage_copy_check(entry: usize, dest_node: i32,
                          name: &[u8]) -> Result<(), u64> {
    if ole_storage_find(dest_node, name).is_some() {
        return Err(STG_E_FILEALREADYEXISTS);
    }
    let free = ole_storage().entries.iter()
        .filter(|e| !e.used).count();
    if ole_storage_subtree_count(entry) > free {
        return Err(E_OUTOFMEMORY);
    }
    if ole_storage_depth(dest_node)
        + ole_storage_subtree_height(entry)
        + (ole_storage().entries[entry].kind
            == OLE_ENTRY_STORAGE) as usize
        > OLE_STORAGE_DEPTH_MAX
    {
        return Err(E_OUTOFMEMORY);
    }
    Ok(())
}

fn ole_storage_copy_element(entry: usize, dest_node: i32,
                            name: [u8; 32], name_len: usize)
    -> Result<(), u64>
{
    let source = ole_storage().entries[entry];
    ole_storage_copy_check(entry, dest_node,
                           &name[..name_len])?;
    // The children as they are now, before the copy exists:
    // copying a storage into its own substorage then stays
    // finite and copies the tree that was there.
    let mut children = [usize::MAX; OLE_STORAGE_ENTRIES];
    let mut child_count = 0usize;
    if source.kind == OLE_ENTRY_STORAGE {
        for i in 0..OLE_STORAGE_ENTRIES {
            let child = ole_storage().entries[i];
            if child.used && child.parent == entry as i32 {
                children[child_count] = i;
                child_count += 1;
            }
        }
    }
    let Some(free) =
        ole_storage_new_entry(dest_node, source.kind, name, name_len)
    else {
        return Err(E_OUTOFMEMORY);
    };
    ole_storage().entries[free].clsid = source.clsid;
    ole_storage().entries[free].state_bits = source.state_bits;
    if source.kind == OLE_ENTRY_STREAM {
        unsafe {
            let data = &(*ptr::addr_of!(OLE_STORAGE_DATA))[entry];
            let mut bytes = [0u8; OLE_STORAGE_STREAM_MAX];
            bytes[..source.len].copy_from_slice(&data[..source.len]);
            (&mut (*ptr::addr_of_mut!(OLE_STORAGE_DATA))[free])
                [..source.len].copy_from_slice(&bytes[..source.len]);
        }
        ole_storage().entries[free].len = source.len;
    } else {
        for &i in &children[..child_count] {
            let child = ole_storage().entries[i];
            ole_storage_copy_element(
                i, free as i32, child.name, child.name_len)?;
        }
    }
    ole_storage().dirty = true;
    Ok(())
}

fn ole_storage_call(process: usize, _state: &mut State,
                    operation: u64, slot: usize,
                    a: &[u64; 12]) -> u64 {
    if (OLE_ENUM_STATS..OLE_DRAG_DATA).contains(&slot) {
        let at_slot = slot - OLE_ENUM_STATS;
        let enumerator = unsafe {
            (*ptr::addr_of!(OLE_ENUM_STATS_STATE))[at_slot]
        };
        if !enumerator.used || !ole_storage().open
            || enumerator.epoch != ole_storage().epoch
        {
            return E_FAIL;
        }
        let mut children = [usize::MAX; OLE_STORAGE_ENTRIES];
        let mut count = 0usize;
        for i in 0..OLE_STORAGE_ENTRIES {
            let entry = ole_storage().entries[i];
            if entry.used && entry.parent == enumerator.node {
                children[count] = i;
                count += 1;
            }
        }
        return match operation {
            843 => { // Next(celt, rgelt, fetched*)
                let wanted = a[1] as u32 as usize;
                if wanted == 0 || a[2] == 0 {
                    return E_INVALIDARG;
                }
                let mut done = 0usize;
                while done < wanted
                    && enumerator.at + done < count
                {
                    if !ole_write_statstg(
                        process, a[2] + (done * 80) as u64,
                        children[enumerator.at + done], true)
                    {
                        return E_POINTER;
                    }
                    done += 1;
                }
                unsafe {
                    (*ptr::addr_of_mut!(OLE_ENUM_STATS_STATE))[at_slot]
                        .at = enumerator.at + done;
                }
                if a[3] != 0 && !gfx_put32(process, a[3], done as u32)
                {
                    return E_POINTER;
                }
                if done == wanted { S_OK } else { 1 }
            }
            844 => {
                let next = enumerator.at + a[1] as u32 as usize;
                unsafe {
                    (*ptr::addr_of_mut!(OLE_ENUM_STATS_STATE))[at_slot]
                        .at = next.min(count);
                }
                if next <= count { S_OK } else { 1 }
            }
            845 => {
                unsafe {
                    (*ptr::addr_of_mut!(OLE_ENUM_STATS_STATE))[at_slot]
                        .at = 0;
                }
                S_OK
            }
            846 => {
                if a[1] == 0 {
                    return E_POINTER;
                }
                let Some(free) =
                    gfx_free_slot(OLE_ENUM_STATS..OLE_DRAG_DATA)
                else {
                    return E_OUTOFMEMORY;
                };
                unsafe {
                    (*ptr::addr_of_mut!(OLE_ENUM_STATS_STATE))
                        [free - OLE_ENUM_STATS] = enumerator;
                }
                let address = gfx_make(process, free, DX_NONE);
                if gfx_out(process, a[1], address) {
                    S_OK
                } else {
                    E_POINTER
                }
            }
            _ => E_NOTIMPL,
        };
    }
    let Some(object) = ole_storage_object(slot) else {
        return E_FAIL;
    };
    let node = object.node;
    match operation {
        828 | 829 => { // CreateStream / OpenStream
            let out = a[5];
            if out == 0 {
                return E_POINTER;
            }
            gfx_out(process, out, 0);
            let Some((name, name_len)) =
                ole_storage_name(process, a[1])
            else {
                return E_INVALIDARG;
            };
            let mode = if operation == 828 {
                a[2] as u32
            } else {
                a[3] as u32
            };
            let existing = ole_storage_find(node, &name[..name_len]);
            let entry = match (operation, existing) {
                (829, None) => return STG_E_FILENOTFOUND,
                (828, Some(i)) if mode & 0x1000 == 0 => {
                    return STG_E_FILEALREADYEXISTS;
                }
                (_, Some(i)) => {
                    if ole_storage().entries[i].kind
                        != OLE_ENTRY_STREAM
                    {
                        return STG_E_FILEALREADYEXISTS;
                    }
                    i
                }
                (828, None) => {
                    if !ole_storage().writable {
                        return STG_E_ACCESSDENIED;
                    }
                    let Some(free) = ole_storage_new_entry(
                        node, OLE_ENTRY_STREAM, name, name_len)
                    else {
                        serial::write(b"ole: storage refused, 32 elements in the tree\n");
                        return E_OUTOFMEMORY;
                    };
                    free
                }
                _ => unreachable!(),
            };
            if operation == 828 && mode & 0x1000 != 0 {
                if !ole_storage().writable {
                    return STG_E_ACCESSDENIED;
                }
                ole_storage().entries[entry].len = 0;
                ole_storage().dirty = true;
            }
            let len = ole_storage().entries[entry].len;
            let generation = ole_storage().entries[entry].generation;
            let bytes = unsafe {
                &(&(*ptr::addr_of!(OLE_STORAGE_DATA))[entry])[..len]
            };
            let mut stream = NO_OLE_STREAM;
            stream.kind = 3;
            stream.writable = ole_storage().writable
                && mode & 0x3 != 0;
            stream.storage_entry = entry as i32;
            stream.storage_generation = generation;
            ole_make_stream(process, false, stream, bytes, out)
        }
        830 | 831 => { // CreateStorage / OpenStorage
            // OpenStorage carries one more argument (the
            // priority storage) before its out pointer.
            let out = if operation == 830 { a[5] } else { a[6] };
            if out == 0 {
                return E_POINTER;
            }
            gfx_out(process, out, 0);
            let Some((name, name_len)) =
                ole_storage_name(process, a[1])
            else {
                return E_INVALIDARG;
            };
            let mode = if operation == 830 {
                a[2] as u32
            } else {
                a[3] as u32
            };
            if mode & 0x0001_0000 != 0 {
                serial::write(b"ole: transacted substorage refused, direct only\n");
                return E_NOTIMPL;
            }
            let existing = ole_storage_find(node, &name[..name_len]);
            let entry = match (operation, existing) {
                (831, None) => return STG_E_FILENOTFOUND,
                (_, Some(i)) => {
                    if ole_storage().entries[i].kind
                        != OLE_ENTRY_STORAGE
                    {
                        return STG_E_FILEALREADYEXISTS;
                    }
                    if operation == 830 && mode & 0x2000 != 0
                        && mode & 0x1000 == 0
                    {
                        return STG_E_FILEALREADYEXISTS;
                    }
                    if operation == 830 && mode & 0x1000 != 0 {
                        // STGM_CREATE replaces the substorage.
                        if !ole_storage().writable {
                            return STG_E_ACCESSDENIED;
                        }
                        ole_storage_destroy(i);
                        let Some(free) = ole_storage_new_entry(
                            node, OLE_ENTRY_STORAGE, name, name_len)
                        else {
                            return E_OUTOFMEMORY;
                        };
                        free
                    } else {
                        i
                    }
                }
                (830, None) => {
                    if !ole_storage().writable {
                        return STG_E_ACCESSDENIED;
                    }
                    if ole_storage_depth(node)
                        >= OLE_STORAGE_DEPTH_MAX
                    {
                        serial::write(b"ole: substorage refused, depth 8\n");
                        return E_OUTOFMEMORY;
                    }
                    let Some(free) = ole_storage_new_entry(
                        node, OLE_ENTRY_STORAGE, name, name_len)
                    else {
                        serial::write(b"ole: storage refused, 32 elements in the tree\n");
                        return E_OUTOFMEMORY;
                    };
                    free
                }
                _ => unreachable!(),
            };
            ole_make_storage_object(process, entry as i32, out)
        }
        832 => { // CopyTo(ciid, rgiid, snbExclude, dest)
            if a[1] as u32 != 0 || a[3] != 0 {
                serial::write(b"ole: CopyTo exclusions refused\n");
                return E_NOTIMPL;
            }
            let Some(dest_slot) = dx_object(process, a[4]) else {
                return E_INVALIDARG;
            };
            let Some(dest) = ole_storage_object(dest_slot) else {
                return E_INVALIDARG;
            };
            if dest.node == node {
                return S_OK; // copying onto itself changes nothing
            }
            if node >= 0 && dest.node >= 0
                && ole_storage_is_descendant(
                    dest.node as usize, node)
            {
                return E_INVALIDARG;
            }
            if !ole_storage().writable {
                return STG_E_ACCESSDENIED;
            }
            // Every child proved first, so a refused CopyTo
            // leaves no copied prefix behind.
            let mut children = [usize::MAX; OLE_STORAGE_ENTRIES];
            let mut child_count = 0usize;
            let mut needed = 0usize;
            for i in 0..OLE_STORAGE_ENTRIES {
                let child = ole_storage().entries[i];
                if child.used && child.parent == node {
                    if let Err(error) = ole_storage_copy_check(
                        i, dest.node,
                        &child.name[..child.name_len])
                    {
                        return error;
                    }
                    needed += ole_storage_subtree_count(i);
                    children[child_count] = i;
                    child_count += 1;
                }
            }
            let free = ole_storage().entries.iter()
                .filter(|e| !e.used).count();
            if needed > free {
                return E_OUTOFMEMORY;
            }
            for &i in &children[..child_count] {
                let child = ole_storage().entries[i];
                if let Err(error) = ole_storage_copy_element(
                    i, dest.node, child.name, child.name_len)
                {
                    return error;
                }
            }
            S_OK
        }
        833 => { // MoveElementTo(name, dest, new name, flags)
            if !ole_storage().writable {
                return STG_E_ACCESSDENIED;
            }
            let (Some((name, name_len)), Some((new, new_len))) = (
                ole_storage_name(process, a[1]),
                ole_storage_name(process, a[3]),
            ) else {
                return E_INVALIDARG;
            };
            let Some(entry) = ole_storage_find(node, &name[..name_len])
            else {
                return STG_E_FILENOTFOUND;
            };
            let Some(dest_slot) = dx_object(process, a[2]) else {
                return E_INVALIDARG;
            };
            let Some(dest) = ole_storage_object(dest_slot) else {
                return E_INVALIDARG;
            };
            if ole_storage_find(dest.node, &new[..new_len])
                .is_some_and(|found| found != entry)
            {
                return STG_E_FILEALREADYEXISTS;
            }
            if a[4] as u32 == 0
                && ole_storage_depth(dest.node)
                    + ole_storage_subtree_height(entry)
                    + (ole_storage().entries[entry].kind
                        == OLE_ENTRY_STORAGE) as usize
                    > OLE_STORAGE_DEPTH_MAX
            {
                return E_OUTOFMEMORY;
            }
            if ole_storage().entries[entry].kind == OLE_ENTRY_STORAGE
                && dest.node >= 0
                && (dest.node as usize == entry
                    || ole_storage_is_descendant(
                        dest.node as usize, entry as i32))
            {
                return E_INVALIDARG;
            }
            match a[4] as u32 {
                0 => { // STGMOVE_MOVE: reparent in the tree
                    ole_storage().entries[entry].parent = dest.node;
                    ole_storage().entries[entry].name = new;
                    ole_storage().entries[entry].name_len = new_len;
                    ole_storage().dirty = true;
                    S_OK
                }
                1 => match ole_storage_copy_element(
                    entry, dest.node, new, new_len)
                {
                    Ok(()) => S_OK,
                    Err(error) => error,
                },
                _ => E_INVALIDARG,
            }
        }
        834 => { // Commit(flags): the whole tree, from any node
            if !ole_storage().writable {
                return STG_E_ACCESSDENIED;
            }
            if ole_storage_commit() { S_OK } else { E_FAIL }
        }
        835 => { // Revert: reload the tree from the file
            let path = ole_storage().path;
            let path_len = ole_storage().path_len;
            let writable = ole_storage().writable;
            if ole_storage_load(&path[..path_len]) {
                ole_storage().writable = writable;
                // This object stays valid; every other storage
                // and enumerator object is now stale by epoch.
                unsafe {
                    (*ptr::addr_of_mut!(OLE_STORAGE_OBJECTS))
                        [slot - OLE_STORAGES].epoch =
                        ole_storage().epoch;
                }
                S_OK
            } else {
                E_FAIL
            }
        }
        836 => { // EnumElements(reserved x3, out)
            if a[4] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[4], 0);
            let Some(free) =
                gfx_free_slot(OLE_ENUM_STATS..OLE_DRAG_DATA)
            else {
                return E_OUTOFMEMORY;
            };
            unsafe {
                (*ptr::addr_of_mut!(OLE_ENUM_STATS_STATE))
                    [free - OLE_ENUM_STATS] = OleEnumStat {
                        used: true, node,
                        epoch: ole_storage().epoch, at: 0,
                    };
            }
            let address = gfx_make(process, free, DX_NONE);
            if gfx_out(process, a[4], address) {
                S_OK
            } else {
                E_POINTER
            }
        }
        837 => { // DestroyElement(name)
            if !ole_storage().writable {
                return STG_E_ACCESSDENIED;
            }
            let Some((name, name_len)) =
                ole_storage_name(process, a[1])
            else {
                return E_INVALIDARG;
            };
            let Some(entry) = ole_storage_find(node, &name[..name_len])
            else {
                return STG_E_FILENOTFOUND;
            };
            ole_storage_destroy(entry);
            S_OK
        }
        838 => { // RenameElement(old, new)
            if !ole_storage().writable {
                return STG_E_ACCESSDENIED;
            }
            let (Some((old, old_len)), Some((new, new_len))) = (
                ole_storage_name(process, a[1]),
                ole_storage_name(process, a[2]),
            ) else {
                return E_INVALIDARG;
            };
            let Some(entry) = ole_storage_find(node, &old[..old_len])
            else {
                return STG_E_FILENOTFOUND;
            };
            if ole_storage_find(node, &new[..new_len])
                .is_some_and(|i| i != entry)
            {
                return STG_E_FILEALREADYEXISTS;
            }
            ole_storage().entries[entry].name = new;
            ole_storage().entries[entry].name_len = new_len;
            ole_storage().dirty = true;
            S_OK
        }
        839 => S_OK, // SetElementTimes: times are not stored
        840 => { // SetClass(clsid*)
            let mut raw = [0u8; 16];
            if !copy_from_user(process, a[1], &mut raw) {
                return E_POINTER;
            }
            if node < 0 {
                ole_storage().clsid = raw;
            } else {
                ole_storage().entries[node as usize].clsid = raw;
            }
            ole_storage().dirty = true;
            S_OK
        }
        841 => { // SetStateBits(bits, mask)
            let bits = a[1] as u32;
            let mask = a[2] as u32;
            let current = if node < 0 {
                ole_storage().state_bits
            } else {
                ole_storage().entries[node as usize].state_bits
            };
            let next = (current & !mask) | (bits & mask);
            if node < 0 {
                ole_storage().state_bits = next;
            } else {
                ole_storage().entries[node as usize].state_bits = next;
            }
            ole_storage().dirty = true;
            S_OK
        }
        842 => { // Stat(out, flag)
            if a[1] == 0 {
                return E_POINTER;
            }
            if node >= 0 {
                return if ole_write_statstg(
                    process, a[1], node as usize, a[2] as u32 == 0)
                {
                    S_OK
                } else {
                    E_POINTER
                };
            }
            let mut raw = [0u8; 80];
            raw[8..12].copy_from_slice(&1u32.to_le_bytes());
            raw[16..24].copy_from_slice(
                &(ole_storage_subtree_bytes(-1) as u64)
                    .to_le_bytes());
            raw[48..52].copy_from_slice(&2u32.to_le_bytes());
            raw[56..72].copy_from_slice(&ole_storage().clsid);
            raw[72..76].copy_from_slice(
                &ole_storage().state_bits.to_le_bytes());
            if copy_to_user(process, a[1], &raw) {
                S_OK
            } else {
                E_POINTER
            }
        }
        _ => E_NOTIMPL,
    }
}

/// StgCreateDocfile / StgOpenStorage / StgIsStorageFile.
fn ole_storage_plain(process: usize, state: &mut State,
                     operation: u64, a: &[u64; 12]) -> u64 {
    let mut wide = [0u16; 64];
    let Some(len) = user_wide_string(process, a[0], &mut wide)
    else {
        return E_INVALIDARG;
    };
    let mut path = [0u8; 64];
    if len > 63 || wide[..len].iter().any(|&c| c > 0x7f) {
        return E_INVALIDARG;
    }
    for i in 0..len {
        path[i] = wide[i] as u8;
    }
    let mut normalized = [0u8; 64];
    let cwd = state.cwd;
    let cwd_len = state.cwd_len;
    let Ok(path_len) = normalize(&path[..len], &cwd[..cwd_len],
                                 &mut normalized)
    else {
        return STG_E_FILENOTFOUND;
    };
    if !hdrop_path_ok(&normalized[..path_len]) {
        return STG_E_ACCESSDENIED;
    }
    if operation == 827 {
        // StgIsStorageFile: S_OK only for a Flow container.
        return match storage::path_info(&normalized[..path_len]) {
            Some((false, size)) if size >= 8 => {
                let mut magic = [0u8; 8];
                match storage::read_file_at(&normalized[..path_len],
                                            0, &mut magic) {
                    Some(8) if &magic == b"FLOWSTG1"
                        || &magic == b"FLOWSTG2" => S_OK,
                    _ => 1, // S_FALSE
                }
            }
            _ => STG_E_FILENOTFOUND,
        };
    }
    let (mode, out) = if operation == 825 {
        (a[1] as u32, a[3])
    } else {
        (a[2] as u32, a[5])
    };
    if out == 0 {
        return E_POINTER;
    }
    gfx_out(process, out, 0);
    if !gfx_claim(process) {
        return gfx_refused(b"StgCreateDocfile/StgOpenStorage");
    }
    if ole_storage().open {
        serial::write(b"ole: storage refused, one storage file at a time\n");
        return E_OUTOFMEMORY;
    }
    if mode & 0x0001_0000 != 0 {
        serial::write(b"ole: transacted storage refused, direct only\n");
        return E_NOTIMPL;
    }
    let writable = mode & 0x3 != 0;
    let exists = storage::path_info(&normalized[..path_len]).is_some();
    if operation == 825 {
        // Create: a fresh container (STGM_CREATE overwrites,
        // STGM_FAILIFTHERE refuses an existing file).
        if exists && mode & 0x1000 == 0 && mode & 0x2000 != 0 {
            return STG_E_FILEALREADYEXISTS;
        }
        let epoch = ole_storage().epoch.wrapping_add(1).max(1);
        *ole_storage() = NO_OLE_STORAGE;
        ole_storage().open = true;
        ole_storage().epoch = epoch;
        ole_storage().writable = true;
        ole_storage().path = normalized;
        ole_storage().path_len = path_len;
        ole_storage().dirty = true;
        if !ole_storage_commit() {
            *ole_storage() = NO_OLE_STORAGE;
            return STG_E_ACCESSDENIED;
        }
    } else {
        if !exists {
            return STG_E_FILENOTFOUND;
        }
        if !ole_storage_load(&normalized[..path_len]) {
            serial::write(b"ole: StgOpenStorage refused, not a Flow storage file\n");
            return E_INVALIDARG;
        }
        ole_storage().writable = writable;
    }
    ole_make_storage_object(process, -1, out)
}
