// The fuller loader and basic SEH, in win32.rs's module: sixteen
// DLLs with transitive dependencies, runtime LoadLibrary of a
// whole graph, delay imports resolved at first call, PE TLS with
// per-thread blocks and callbacks, reference-counted FreeLibrary
// (functional unload: detach runs, exports and the PEB entry go,
// pages stay mapped and the slot address is never reused), FLS,
// vectored handlers, an unhandled filter, RaiseException, and
// table-based frame handlers through .pdata/.xdata with
// __C_specific_handler scope tables.  Bounds are stated where
// they bite; unsupported shapes are refused by name or kill only
// the faulting process, never the system.

pub const KILL_PROCESS: u64 = 0x464c_4f57_4b49_4c4c; // "FLOWKILL"

const EXCEPTION_NONCONTINUABLE: u32 = 1;
const EXCEPTION_UNWINDING: u32 = 2;
const EXCEPTION_TARGET_UNWIND: u32 = 0x20;

fn user_u64(process: usize, at: u64) -> Option<u64> {
    let mut bytes = [0u8; 8];
    copy_from_user(process, at, &mut bytes).then(|| u64::from_le_bytes(bytes))
}
fn user_u32(process: usize, at: u64) -> Option<u32> {
    let mut bytes = [0u8; 4];
    copy_from_user(process, at, &mut bytes).then(|| u32::from_le_bytes(bytes))
}
fn user_u16(process: usize, at: u64) -> Option<u16> {
    let mut bytes = [0u8; 2];
    copy_from_user(process, at, &mut bytes).then(|| u16::from_le_bytes(bytes))
}
fn user_u8(process: usize, at: u64) -> Option<u8> {
    let mut bytes = [0u8; 1];
    copy_from_user(process, at, &mut bytes).then(|| bytes[0])
}
fn put_u64(process: usize, at: u64, value: u64) -> bool {
    copy_to_user(process, at, &value.to_le_bytes())
}
fn put_u32(process: usize, at: u64, value: u32) -> bool {
    copy_to_user(process, at, &value.to_le_bytes())
}

// ---- TLS blocks -----------------------------------------------------------

/// Copy every image's TLS template into one thread's blocks and
/// point its TEB static-TLS array at them.  Runs in a syscall of
/// that process (its CR3 loaded), never from the desktop.
fn init_thread_tls(process: usize, state: &State, thread: usize) {
    for index in 0..pe::MAX_TLS_IMAGES {
        let is_exe = state.exe_tls_index as usize == index;
        let block = pe::tls_block(thread, index, is_exe);
        let len = state.tls_template_lens[index];
        if len > 0 {
            let template: &[u8] = if is_exe {
                &state.exe_tls_template
            } else {
                &state.tls_templates[index]
            };
            zero_user(process, block, template.len());
            copy_to_user(process, block, &template[..len]);
            put_u64(
                process,
                pe::teb_address(thread) + 0x1800 + index as u64 * 8,
                block,
            );
        } else {
            put_u64(process, pe::teb_address(thread) + 0x1800 + index as u64 * 8, 0);
        }
    }
}

fn tls_callbacks(process: usize, at: u64, out: &mut [u64; 8]) -> usize {
    let mut count = 0;
    if at == 0 {
        return 0;
    }
    for i in 0..8u64 {
        match user_u64(process, at + i * 8) {
            Some(cb) if cb != 0 => {
                out[count] = cb;
                count += 1;
            }
            _ => break,
        }
    }
    count
}

// ---- callback queues ------------------------------------------------------

type QueueEntry = (u64, u64, u64, u64);
const NO_QUEUE_ENTRY: QueueEntry = (0, 0, 0, 0);
// Queue scratch is static: 192 entries do not belong on a
// 32 KiB kernel stack next to the loader graph.  Queue building
// is serialised by the interrupt gate like every syscall.
static mut QUEUE_ENTRIES: [QueueEntry; 192] = [NO_QUEUE_ENTRY; 192];
fn queue_scratch() -> &'static mut [QueueEntry; 192] {
    let entries = unsafe { &mut *ptr::addr_of_mut!(QUEUE_ENTRIES) };
    *entries = [NO_QUEUE_ENTRY; 192];
    entries
}

fn queue_attach(process: usize, state: &State, dlls: &[pe::DllInfo]) -> (&'static [QueueEntry; 192], usize) {
    let entries = queue_scratch();
    let mut count = 0;
    for dll in dlls {
        let mut callbacks = [0u64; 8];
        let n = tls_callbacks(process, dll.tls_callbacks, &mut callbacks);
        for &cb in &callbacks[..n] {
            if count < 192 {
                entries[count] = (cb, dll.base, 1, 0);
                count += 1;
            }
        }
        if dll.entry != 0 && count < 192 {
            entries[count] = (dll.entry, dll.base, 1, 1);
            count += 1;
        }
    }
    let _ = state;
    (entries, count)
}

fn queue_thread_attach(process: usize, state: &State) -> (&'static [QueueEntry; 192], usize) {
    let entries = queue_scratch();
    let mut count = 0;
    for dll in &state.dlls[..state.dll_count] {
        if dll.flags & pe::DLL_LOADED == 0 {
            continue;
        }
        let mut callbacks = [0u64; 8];
        let n = tls_callbacks(process, dll.tls_callbacks, &mut callbacks);
        for &cb in &callbacks[..n] {
            if count < 192 {
                entries[count] = (cb, dll.base, 2, 0);
                count += 1;
            }
        }
        if dll.entry != 0 && dll.flags & pe::DLL_NO_THREAD_CALLS == 0 && count < 192 {
            entries[count] = (dll.entry, dll.base, 2, 0);
            count += 1;
        }
    }
    let mut callbacks = [0u64; 8];
    let n = tls_callbacks(process, state.exe_tls_callbacks, &mut callbacks);
    for &cb in &callbacks[..n] {
        if count < 192 {
            entries[count] = (cb, pe::BASE, 2, 0);
            count += 1;
        }
    }
    (entries, count)
}

fn queue_detach(
    process: usize,
    state: &State,
    thread: usize,
    reason: u64,
    only: Option<&[u64]>,
) -> (&'static [QueueEntry; 192], usize) {
    let entries = queue_scratch();
    let mut count = 0;
    let push = |entries: &mut [QueueEntry], count: &mut usize, e: QueueEntry| {
        if *count < 192 {
            entries[*count] = e;
            *count += 1;
        }
    };
    if reason == 3 {
        // Thread detach: FLS callbacks first, with each value.
        for index in 0..64usize {
            if state.fls_bitmap & (1u64 << index) != 0 && state.fls_callbacks[index] != 0 {
                let at = pe::teb_address(thread) + 0x1680 + index as u64 * 8;
                if let Some(value) = user_u64(process, at) {
                    if value != 0 {
                        push(entries, &mut count, (state.fls_callbacks[index], value, 0, 0));
                    }
                }
            }
        }
    }
    if only.is_none() {
        let mut callbacks = [0u64; 8];
        let n = tls_callbacks(process, state.exe_tls_callbacks, &mut callbacks);
        for &cb in callbacks[..n].iter().rev() {
            push(entries, &mut count, (cb, pe::BASE, reason, 0));
        }
    }
    for dll in state.dlls[..state.dll_count].iter().rev() {
        if dll.flags & pe::DLL_LOADED == 0 {
            continue;
        }
        if let Some(bases) = only {
            if !bases.contains(&dll.base) {
                continue;
            }
        }
        if dll.entry != 0
            && (reason == 0 || dll.flags & pe::DLL_NO_THREAD_CALLS == 0)
        {
            push(entries, &mut count, (dll.entry, dll.base, reason, 0));
        }
        let mut callbacks = [0u64; 8];
        let n = tls_callbacks(process, dll.tls_callbacks, &mut callbacks);
        for &cb in callbacks[..n].iter().rev() {
            push(entries, &mut count, (cb, dll.base, reason, 0));
        }
    }
    (entries, count)
}

// ---- PEB module list rebuild ----------------------------------------------

fn rebuild_peb(process: usize, state: &State) {
    // Modules: EXE, loaded DLLs in table order, fifteen system
    // subsets -- the same layout main.rs built at launch.
    struct Module {
        base: u64,
        entry: u64,
        size: u64,
        full: [u8; 100],
        full_len: usize,
        name_at: usize,
    }
    let mut modules: [Module; pe::PEB_MAX_MODULES] = core::array::from_fn(|_| Module {
        base: 0,
        entry: 0,
        size: 0,
        full: [0; 100],
        full_len: 0,
        name_at: 0,
    });
    let mut count = 0usize;
    let mut add = |modules: &mut [Module; pe::PEB_MAX_MODULES],
                   count: &mut usize,
                   base: u64,
                   entry: u64,
                   size: u64,
                   path: Option<&[u8]>,
                   plain: &[u8]| {
        if *count >= pe::PEB_MAX_MODULES {
            return;
        }
        let m = &mut modules[*count];
        m.base = base;
        m.entry = entry;
        m.size = size;
        match path {
            Some(p) => {
                m.full[..3].copy_from_slice(b"C:\\");
                let mut n = 3;
                for &b in p {
                    if n >= m.full.len() {
                        break;
                    }
                    m.full[n] = if b == b'/' { b'\\' } else { b };
                    n += 1;
                }
                m.full_len = n;
                m.name_at = m.full[..n]
                    .iter()
                    .rposition(|&b| b == b'\\')
                    .map_or(0, |i| i + 1);
            }
            None => {
                m.full[..plain.len()].copy_from_slice(plain);
                m.full_len = plain.len();
                m.name_at = 0;
            }
        }
        *count += 1;
    };
    add(
        &mut modules,
        &mut count,
        pe::BASE,
        state.exe_entry,
        state.exe_image_size,
        Some(&state.exe_path[..state.exe_path_len]),
        b"",
    );
    for dll in &state.dlls[..state.dll_count] {
        if dll.flags & pe::DLL_LOADED != 0 {
            add(
                &mut modules,
                &mut count,
                dll.base,
                dll.entry,
                dll.image_size,
                Some(&dll.path[..dll.path_len]),
                b"",
            );
        }
    }
    for (base, name) in [
        (pe::KERNEL32_BASE, b"KERNEL32.DLL".as_slice()),
        (pe::USER32_BASE, b"USER32.DLL"),
        (pe::GDI32_BASE, b"GDI32.DLL"),
        (pe::D3D11_BASE, b"D3D11.DLL"),
        (pe::COMDLG32_BASE, b"COMDLG32.DLL"),
        (pe::COMCTL32_BASE, b"COMCTL32.DLL"),
        (pe::SHELL32_BASE, b"SHELL32.DLL"),
        (pe::OLE32_BASE, b"OLE32.DLL"),
        (pe::ADVAPI32_BASE, b"ADVAPI32.DLL"),
        (pe::DXGI_BASE, b"DXGI.DLL"),
        (pe::D2D1_BASE, b"D2D1.DLL"),
        (pe::DWRITE_BASE, b"DWRITE.DLL"),
        (pe::DWMAPI_BASE, b"DWMAPI.DLL"),
        (pe::WINDOWSCODECS_BASE, b"WINDOWSCODECS.DLL"),
        (pe::SHLWAPI_BASE, b"SHLWAPI.DLL"),
        (pe::NTDLL_BASE, b"NTDLL.DLL"),
    ] {
        add(&mut modules, &mut count, base, 0, 0, None, name);
    }
    let peb = pe::PEB_ADDR;
    // Zero entries and names whole, then rewrite.
    zero_user(process, peb + pe::PEB_ENTRIES_OFFSET, 0x2800);
    zero_user(process, peb + pe::PEB_NAMES_OFFSET, 0x2800);
    for list in 0..3u64 {
        let head = peb + pe::PEB_LDR_OFFSET + 0x10 + list * 0x10;
        let first = peb + pe::PEB_ENTRIES_OFFSET + list * 0x10;
        let last = peb + pe::PEB_ENTRIES_OFFSET + (count as u64 - 1) * 0x100 + list * 0x10;
        put_u64(process, peb + pe::PEB_LDR_OFFSET + 0x10 + list * 0x10, first);
        put_u64(process, peb + pe::PEB_LDR_OFFSET + 0x18 + list * 0x10, last);
        for i in 0..count {
            let at = peb + pe::PEB_ENTRIES_OFFSET + i as u64 * 0x100 + list * 0x10;
            let next = if i + 1 < count {
                peb + pe::PEB_ENTRIES_OFFSET + (i as u64 + 1) * 0x100 + list * 0x10
            } else {
                head
            };
            let prev = if i > 0 {
                peb + pe::PEB_ENTRIES_OFFSET + (i as u64 - 1) * 0x100 + list * 0x10
            } else {
                head
            };
            put_u64(process, at, next);
            put_u64(process, at + 8, prev);
        }
    }
    for (i, m) in modules[..count].iter().enumerate() {
        let at = peb + pe::PEB_ENTRIES_OFFSET + i as u64 * 0x100;
        put_u64(process, at + 0x30, m.base);
        put_u64(process, at + 0x38, m.entry);
        put_u32(process, at + 0x40, m.size as u32);
        let names = peb + pe::PEB_NAMES_OFFSET + i as u64 * 0x100;
        let mut wide = [0u8; 202];
        for (j, &b) in m.full[..m.full_len].iter().enumerate() {
            wide[j * 2] = b;
        }
        copy_to_user(process, names, &wide[..(m.full_len + 1) * 2]);
        let unicode = |process: usize, at: u64, text: u64, units: usize| {
            copy_to_user(process, at, &((units * 2) as u16).to_le_bytes());
            copy_to_user(process, at + 2, &((units * 2 + 2) as u16).to_le_bytes());
            put_u64(process, at + 8, text);
        };
        unicode(process, at + 0x48, names, m.full_len);
        let base_name = &m.full[m.name_at..m.full_len];
        let mut wide = [0u8; 202];
        for (j, &b) in base_name.iter().enumerate() {
            wide[j * 2] = b;
        }
        copy_to_user(process, names + 0xc0, &wide[..(base_name.len() + 1) * 2]);
        unicode(process, at + 0x58, names + 0xc0, base_name.len());
        copy_to_user(process, at + 0x6c, &0xffffu16.to_le_bytes());
    }
}

// ---- LoadLibrary / FreeLibrary --------------------------------------------

fn next_dll_slot(state: &State) -> usize {
    state.dlls[..state.dll_count]
        .iter()
        .map(|d| ((d.base - pe::DLL_BASE) / pe::DLL_STRIDE) as usize + 1)
        .max()
        .unwrap_or(0)
}

fn dll_index(state: &State, base: u64) -> Option<usize> {
    state.dlls[..state.dll_count]
        .iter()
        .position(|d| d.base == base && d.flags & pe::DLL_LOADED != 0)
}

fn remove_exports(state: &mut State, base: u64) {
    let mut at = 0;
    for i in 0..state.export_count {
        if state.exports[i].module != base {
            state.exports[at] = state.exports[i];
            at += 1;
        }
    }
    state.export_count = at;
}

/// Load one DLL by plain name (graph and all), or raise the
/// reference count of one already loaded.  On a fresh load the
/// attach queue is patched for the compat stub to run in ring 3
/// before the call returns; `call_entry` false is
/// DONT_RESOLVE_DLL_REFERENCES (mapped and bound, no callbacks).
fn load_by_name(
    process: usize,
    state: &mut State,
    name: &[u8],
    call_entry: bool,
) -> u64 {
    if let Some(base) = module_by_name(state, name) {
        if let Some(i) = dll_index(state, base) {
            state.dlls[i].ref_count = state.dlls[i].ref_count.saturating_add(1);
        }
        patch_loader_queue(process, &[], 0, 0);
        state.last_error = 0;
        return base;
    }
    if state.pending_owner != 0 {
        if state.pending_owner == caller() + 1 {
            return fail(state, ERROR_MOD_NOT_FOUND, 0);
        }
        return RING3_WAIT;
    }
    let first_slot = next_dll_slot(state);
    if first_slot >= pe::MAX_DLLS || state.dll_count >= pe::MAX_DLLS {
        return fail(state, ERROR_MOD_NOT_FOUND, 0);
    }
    let plain = basename(name);
    if !plain_dll_name_check(plain) {
        return fail(state, ERROR_MOD_NOT_FOUND, 0);
    }
    let result = {
        let State {
            exe_path,
            exe_path_len,
            dlls,
            dll_count,
            exports,
            export_count,
            next_tls_index,
            ..
        } = state;
        load_runtime_graph(
            process,
            &exe_path[..*exe_path_len],
            plain,
            first_slot,
            &dlls[..*dll_count],
            exports,
            export_count,
            *next_tls_index,
        )
    };
    match result {
        Ok(graph) => {
            // Already-loaded dependencies gain one reference per
            // new importer.
            for &base in &graph.dep_bases[..graph.dep_count] {
                if let Some(i) = dll_index(state, base) {
                    state.dlls[i].ref_count =
                        state.dlls[i].ref_count.saturating_add(1);
                }
            }
            let start = state.dll_count;
            for n in 0..graph.count {
                let info = graph.infos[n];
                state.dlls[start + n] = info;
                state.dll_deps[start + n] = graph.dll_deps[n];
                state.dll_dep_counts[start + n] = graph.dll_dep_counts[n];
                if info.tls_index != pe::NO_TLS_INDEX {
                    state.tls_templates[info.tls_index as usize] =
                        graph.tls_templates[n];
                    state.tls_template_lens[info.tls_index as usize] =
                        graph.tls_template_lens[n];
                    state.next_tls_index =
                        state.next_tls_index.max(info.tls_index + 1);
                }
            }
            state.dll_count += graph.count;
            for entry in &graph.delay_entries[..graph.delay_count] {
                if state.delay_count < pe::MAX_DELAY_ENTRIES {
                    state.delay_entries[state.delay_count] = *entry;
                    state.delay_count += 1;
                }
            }
            // TLS blocks for every thread slot, so a running thread
            // sees the new image's variables too.
            for thread in 0..=PE_THREADS {
                init_thread_tls(process, state, thread);
            }
            rebuild_peb(process, state);
            if call_entry {
                let (entries, count) =
                    queue_attach(process, state, &graph.infos[..graph.count]);
                patch_loader_queue(process, &entries[..count], 0, 0);
                if count > 0 {
                    state.pending_owner = caller() + 1;
                    state.pending_root = graph.root_base;
                }
            } else {
                patch_loader_queue(process, &[], 0, 0);
            }
            state.last_error = 0;
            graph.root_base
        }
        Err((error, consumed)) => {
            for i in 0..consumed {
                if state.dll_count < pe::MAX_DLLS {
                    let mut spent = pe::NO_DLL;
                    spent.base = pe::dll_slot_base(first_slot + i);
                    spent.flags = pe::DLL_SPENT;
                    state.dlls[state.dll_count] = spent;
                    state.dll_dep_counts[state.dll_count] = 0;
                    state.dll_count += 1;
                }
            }
            patch_loader_queue(process, &[], 0, 0);
            serial::write(b"win32 LoadLibrary refused: ");
            serial::write(error.as_bytes());
            serial::write(b"\n");
            fail(state, ERROR_MOD_NOT_FOUND, 0)
        }
    }
}

fn plain_dll_name_check(name: &[u8]) -> bool {
    // The loader's own rule, repeated for the early refusal: one
    // plain 8.3 .DLL name, no path.
    let Some(dot) = name.iter().rposition(|&b| b == b'.') else {
        return false;
    };
    dot >= 1
        && dot <= 8
        && name[dot + 1..].eq_ignore_ascii_case(b"dll")
        && name[..dot]
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// FreeLibrary: reference count down; at zero (and not pinned)
/// the detach queue runs in ring 3, exports/PEB/TLS/delay state
/// go, dependencies cascade.  Pages stay mapped, the slot address
/// is spent.
fn free_library(process: usize, state: &mut State, base: u64) -> u64 {
    if base == pe::BASE || is_system_base(base) {
        patch_loader_queue(process, &[], 0, 0);
        state.last_error = 0;
        return 1;
    }
    let Some(index) = dll_index(state, base) else {
        patch_loader_queue(process, &[], 0, 0);
        return fail(state, ERROR_MOD_NOT_FOUND, 0);
    };
    if state.dlls[index].ref_count > 1 {
        state.dlls[index].ref_count -= 1;
        patch_loader_queue(process, &[], 0, 0);
        state.last_error = 0;
        return 1;
    }
    if state.dlls[index].flags & pe::DLL_LOAD_TIME != 0 {
        // Pinned load-time DLL: the count stays, the DLL stays.
        patch_loader_queue(process, &[], 0, 0);
        state.last_error = 0;
        return 1;
    }
    // Cascade: this DLL and every dependency whose count reaches
    // zero with it, collected before anything is marked.
    let mut unload = [0u64; pe::MAX_DLLS];
    let mut unload_count = 0usize;
    let mut stack = [0u64; pe::MAX_DLLS];
    let mut stack_count = 1usize;
    stack[0] = base;
    while stack_count > 0 {
        stack_count -= 1;
        let current = stack[stack_count];
        let Some(i) = dll_index(state, current) else {
            continue;
        };
        if unload[..unload_count].contains(&current) {
            continue;
        }
        state.dlls[i].ref_count = state.dlls[i].ref_count.saturating_sub(1);
        if state.dlls[i].ref_count > 0
            || state.dlls[i].flags & pe::DLL_LOAD_TIME != 0
        {
            continue;
        }
        unload[unload_count] = current;
        unload_count += 1;
        for &dep in &state.dll_deps[i][..state.dll_dep_counts[i]] {
            if stack_count < pe::MAX_DLLS {
                stack[stack_count] = dep;
                stack_count += 1;
            }
        }
    }
    let (entries, count) = queue_detach(
        process,
        state,
        caller(),
        0,
        Some(&unload[..unload_count]),
    );
    patch_loader_queue(process, &entries[..count], 0, 0);
    for &current in &unload[..unload_count] {
        if let Some(i) = dll_index(state, current) {
            let tls_index = state.dlls[i].tls_index;
            state.dlls[i].flags &= !pe::DLL_LOADED;
            state.dlls[i].flags |= pe::DLL_SPENT;
            state.dlls[i].ref_count = 0;
            remove_exports(state, current);
            if tls_index != pe::NO_TLS_INDEX {
                state.tls_template_lens[tls_index as usize] = 0;
                for thread in 0..=PE_THREADS {
                    put_u64(
                        process,
                        pe::teb_address(thread) + 0x1800 + tls_index as u64 * 8,
                        0,
                    );
                }
            }
            for entry in &mut state.delay_entries[..state.delay_count] {
                if entry.module == current {
                    entry.module = 0;
                    entry.resolved = 0;
                }
            }
        }
    }
    rebuild_peb(process, state);
    state.last_error = 0;
    1
}

fn is_system_base(base: u64) -> bool {
    [
        pe::KERNEL32_BASE,
        pe::USER32_BASE,
        pe::GDI32_BASE,
        pe::D3D11_BASE,
        pe::COMDLG32_BASE,
        pe::COMCTL32_BASE,
        pe::SHELL32_BASE,
        pe::OLE32_BASE,
        pe::ADVAPI32_BASE,
        pe::DXGI_BASE,
        pe::D2D1_BASE,
        pe::DWRITE_BASE,
        pe::DWMAPI_BASE,
        pe::WINDOWSCODECS_BASE,
        pe::SHLWAPI_BASE,
        pe::NTDLL_BASE,
    ]
    .contains(&base)
}

// ---- delay imports --------------------------------------------------------

/// __delayLoadHelper2(descriptor, IAT slot): first call loads the
/// graph and patches the slot; the compat stub runs the attach
/// queue, then finalizes.  Zero means the stub raises the
/// delay-load exception, as Windows does.
fn delay_helper(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let descriptor = a[0];
    let iat = a[1];
    let Some(index) = state.delay_entries[..state.delay_count]
        .iter()
        .position(|e| e.descriptor == descriptor && e.iat == iat)
    else {
        patch_loader_queue(process, &[], 0, 0);
        return 0;
    };
    let entry = state.delay_entries[index];
    if entry.resolved != 0 {
        patch_loader_queue(process, &[], 0, 0);
        return entry.resolved;
    }
    let base = load_by_name(process, state, &entry.dll[..entry.dll_len], true);
    if base == 0 || base == RING3_WAIT {
        if base == RING3_WAIT {
            return RING3_WAIT;
        }
        return 0;
    }
    // Resolve the function: system subset trampoline or a checked
    // export of the loaded DLL.  Ordinals are refused.
    let address = if entry.ordinal != 0 {
        None
    } else if is_system_base(base) {
        pe::compat_address(&entry.dll[..entry.dll_len], &entry.name[..entry.name_len])
    } else {
        state.exports[..state.export_count]
            .iter()
            .find(|e| e.module == base && &e.name[..e.name_len] == &entry.name[..entry.name_len])
            .map(|e| e.address)
    };
    let Some(address) = address else {
        // Loaded the DLL but not the function: drop the reference
        // again and let the stub raise.
        free_library(process, state, base);
        return 0;
    };
    // Patch the IAT slot and the descriptor's module handle.
    if !put_u64(process, iat, address) {
        return 0;
    }
    put_u64(process, descriptor + 8, base);
    state.delay_entries[index].resolved = address;
    state.delay_entries[index].module = base;
    serial::write(b"win32 delay load: ");
    serial::write(&entry.dll[..entry.dll_len]);
    serial::write(b"!");
    serial::write(&entry.name[..entry.name_len]);
    serial::write(b" at first call\n");
    address
}

/// __FUnloadDelayLoadedDLL2(descriptor): unload and restore the
/// original IAT thunks, so the next call loads again.
fn delay_unload(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let descriptor = a[0];
    let mut module = 0u64;
    for entry in &state.delay_entries[..state.delay_count] {
        if entry.descriptor == descriptor && entry.module != 0 {
            module = entry.module;
        }
    }
    if module == 0 {
        patch_loader_queue(process, &[], 0, 0);
        return 0;
    }
    for i in 0..state.delay_count {
        let entry = state.delay_entries[i];
        if entry.descriptor == descriptor {
            put_u64(process, entry.iat, entry.original);
            state.delay_entries[i].resolved = 0;
            state.delay_entries[i].module = 0;
        }
    }
    put_u64(process, descriptor + 8, 0);
    free_library(process, state, module);
    1
}

// ---- SEH ------------------------------------------------------------------
//
// One dispatch per thread, its record/context/dispatcher in that
// thread's loader arena page: block at +0 (handler/args/resume
// for the compat stub), EXCEPTION_RECORD at +256, CONTEXT at
// +512, original context copy at +1024, DISPATCHER_CONTEXT at
// +1536, EXCEPTION_POINTERS at +1792.  The compat dispatch loop
// calls the handler this file names, reports its disposition
// (op 373), and resumes, returns, or kills only this process.

fn loader_block(thread: usize) -> u64 {
    pe::loader_page(thread)
}
fn record_at(thread: usize) -> u64 {
    loader_block(thread) + 256
}
fn context_at(thread: usize) -> u64 {
    loader_block(thread) + 512
}
fn original_context_at(thread: usize) -> u64 {
    loader_block(thread) + 1024
}
fn dispatcher_at(thread: usize) -> u64 {
    loader_block(thread) + 1536
}

fn ctx_get(process: usize, context: u64, offset: u64) -> u64 {
    user_u64(process, context + offset).unwrap_or(0)
}
fn ctx_put(process: usize, context: u64, offset: u64, value: u64) {
    put_u64(process, context + offset, value);
}

/// Fill a CONTEXT from the kernel's saved-register frame
/// (offsets in main.rs: r15 0 .. rax 112, rip 120, cs 128,
/// rflags 136, rsp 144, ss 152).
fn context_from_frame(process: usize, context: u64, frame: u64) {
    zero_user(process, context, 512);
    let reg = |offset: u64| unsafe { *((frame + offset) as *const u64) };
    put_u32(process, context + 0x30, 0x0010_000f); // CONTEXT_ALL-ish
    put_u32(process, context + 0x44, reg(136) as u32);
    for (ctx_off, frame_off) in [
        (0x78, 112), // Rax
        (0x80, 104), // Rcx
        (0x88, 96),  // Rdx
        (0x90, 88),  // Rbx
        (0x98, 144), // Rsp
        (0xa0, 80),  // Rbp
        (0xa8, 72),  // Rsi
        (0xb0, 64),  // Rdi
        (0xb8, 56),  // R8
        (0xc0, 48),  // R9
        (0xc8, 40),  // R10
        (0xd0, 32),  // R11
        (0xd8, 24),  // R12
        (0xe0, 16),  // R13
        (0xe8, 8),   // R14
        (0xf0, 0),   // R15
        (0xf8, 120), // Rip
    ] {
        ctx_put(process, context, ctx_off, reg(frame_off));
    }
}

fn write_record(
    process: usize,
    thread: usize,
    code: u32,
    flags: u32,
    address: u64,
    params: &[u64],
) {
    let record = record_at(thread);
    zero_user(process, record, 152);
    put_u32(process, record, code);
    put_u32(process, record + 4, flags);
    put_u64(process, record + 16, address);
    put_u32(process, record + 24, params.len().min(15) as u32);
    for (i, &param) in params.iter().take(15).enumerate() {
        put_u64(process, record + 32 + i as u64 * 8, param);
    }
}

/// Name the next handler for the compat dispatch loop, or finish:
/// returns Some(handler) with the block filled, None when the
/// dispatch is over (state.handled_resume says resume or kill).
fn dispatch_next(process: usize, state: &mut State, thread: usize) -> Option<u64> {
    let block = loader_block(thread);
    loop {
        let d = state.dispatch[thread];
        match d.stage {
            0 => {
                // Vectored exception handlers, in registration order.
                if d.handler_index < state.vectored_exception_count {
                    let handler = state.vectored_exception[d.handler_index];
                    state.dispatch[thread].handler_index += 1;
                    put_u64(process, block + 128, handler);
                    put_u64(process, loader_block(thread) + 1792, record_at(thread));
                    put_u64(process, loader_block(thread) + 1800, context_at(thread));
                    put_u64(process, block + 136, loader_block(thread) + 1792);
                    put_u64(process, block + 144, 0);
                    put_u64(process, block + 152, 0);
                    put_u64(process, block + 160, 0);
                    return Some(handler);
                }
                state.dispatch[thread].stage = 1;
            }
            1 => {
                // Frame handlers, walking .pdata from the fault.
                match next_frame_handler(process, state, thread) {
                    Some(handler) => return Some(handler),
                    None => {
                        state.dispatch[thread].stage = 3;
                        state.dispatch[thread].handler_index = 0;
                    }
                }
            }
            2 => {
                // Vectored continue handlers, after a handler
                // claimed the exception; their answer is noted
                // and the resume proceeds either way.
                if d.handler_index < state.vectored_continue_count {
                    let handler = state.vectored_continue[d.handler_index];
                    state.dispatch[thread].handler_index += 1;
                    put_u64(process, block + 128, handler);
                    put_u64(process, loader_block(thread) + 1792, record_at(thread));
                    put_u64(process, loader_block(thread) + 1800, context_at(thread));
                    put_u64(process, block + 136, loader_block(thread) + 1792);
                    put_u64(process, block + 144, 0);
                    put_u64(process, block + 152, 0);
                    put_u64(process, block + 160, 0);
                    return Some(handler);
                }
                return None;
            }
            _ => {
                // The unhandled filter, last.
                if state.unhandled_filter != 0 && d.handler_index == 0 {
                    state.dispatch[thread].handler_index = 1;
                    let handler = state.unhandled_filter;
                    put_u64(process, block + 128, handler);
                    put_u64(process, loader_block(thread) + 1792, record_at(thread));
                    put_u64(process, loader_block(thread) + 1800, context_at(thread));
                    put_u64(process, block + 136, loader_block(thread) + 1792);
                    put_u64(process, block + 144, 0);
                    put_u64(process, block + 152, 0);
                    put_u64(process, block + 160, 0);
                    return Some(handler);
                }
                return None;
            }
        }
    }
}

/// Walk one frame: find the function containing walk_rip, unwind
/// it, and if it has a handler for this mode, name it.  Frames
/// without handlers are unwound through silently.  None when the
/// walk leaves known images or reaches the stack top.
fn next_frame_handler(process: usize, state: &mut State, thread: usize) -> Option<u64> {
    let block = loader_block(thread);
    for _ in 0..64 {
        let d = state.dispatch[thread];
        if d.walk_rip == 0 {
            return None;
        }
        let Some((base, _size, exc_rva, exc_size)) = image_of(state, d.walk_rip) else {
            return None;
        };
        let Some(entry) = lookup_function(process, base, exc_rva, exc_size, d.walk_rip)
        else {
            return None;
        };
        // Unwind this frame on a scratch copy of the context.
        let scratch = original_context_at(thread);
        let mut raw = [0u8; 512];
        if !copy_from_user(process, context_at(thread), &mut raw) {
            return None;
        }
        if !copy_to_user(process, scratch, &raw) {
            return None;
        }
        // The walking context: rip/rsp from the walk, registers
        // from the last unwind (kept in the scratch copy).
        ctx_put(process, scratch, 0xf8, d.walk_rip);
        ctx_put(process, scratch, 0x98, d.walk_rsp);
        let Some(unwound) = virtual_unwind(process, base, entry, d.walk_rip, scratch)
        else {
            return None;
        };
        let caller_rip = ctx_get(process, scratch, 0xf8);
        let caller_rsp = ctx_get(process, scratch, 0x98);
        // Advance the walk past this frame whatever happens next;
        // the handler, if any, sees the original context.
        state.dispatch[thread].walk_rip = caller_rip;
        state.dispatch[thread].walk_rsp = caller_rsp;
        state.dispatch[thread].establisher = unwound.establisher;
        let want = if d.mode == 1 { 2 } else { 1 }; // UHANDLER / EHANDLER
        if unwound.handler != 0 && unwound.flags & want != 0 {
            if d.mode == 1
                && d.target_frame != 0
                && unwound.establisher == d.target_frame
            {
                // Reached the target frame: stop unwinding here.
                state.dispatch[thread].walk_rip = 0;
                return None;
            }
            // DISPATCHER_CONTEXT for the handler.
            let dispatcher = dispatcher_at(thread);
            zero_user(process, dispatcher, 0x50);
            put_u64(process, dispatcher, d.walk_rip); // ControlPc
            put_u64(process, dispatcher + 8, base); // ImageBase
            put_u64(process, dispatcher + 0x10, entry); // FunctionEntry
            put_u64(process, dispatcher + 0x18, unwound.establisher);
            put_u64(process, dispatcher + 0x20, d.target_ip); // TargetIp
            put_u64(process, dispatcher + 0x28, context_at(thread));
            put_u64(process, dispatcher + 0x30, unwound.handler);
            put_u64(process, dispatcher + 0x38, unwound.handler_data);
            put_u64(process, block + 128, unwound.handler);
            put_u64(process, block + 136, record_at(thread));
            put_u64(process, block + 144, unwound.establisher);
            put_u64(process, block + 152, context_at(thread));
            put_u64(process, block + 160, dispatcher);
            // Keep the unwound registers for the next frame: copy
            // scratch back over the walking half of the context
            // only after a continue-search (dispatch_report does
            // it from the scratch copy).
            return Some(unwound.handler);
        }
        // No handler here: adopt the unwound registers and walk on.
        adopt_scratch(process, thread);
        if caller_rip == 0 || caller_rsp <= d.walk_rsp {
            return None;
        }
    }
    None
}

fn adopt_scratch(process: usize, thread: usize) {
    // Nonvolatile registers from the scratch context into the
    // live one; Rip/Rsp and volatiles stay the original fault's
    // until a handler claims it.
    for offset in [0x90u64, 0xa0, 0xa8, 0xb0, 0xd8, 0xe0, 0xe8, 0xf0] {
        let value = ctx_get(process, original_context_at(thread), offset);
        ctx_put(process, context_at(thread), offset, value);
    }
}

fn image_of(state: &State, pc: u64) -> Option<(u64, u64, u64, u64)> {
    if pc >= pe::BASE && pc < pe::BASE + state.exe_image_size {
        return Some((
            pe::BASE,
            state.exe_image_size,
            state.exe_exception_rva,
            state.exe_exception_size,
        ));
    }
    for dll in &state.dlls[..state.dll_count] {
        if dll.flags & pe::DLL_LOADED != 0
            && pc >= dll.base
            && pc < dll.base + dll.image_size
        {
            return Some((dll.base, dll.image_size, dll.exception_rva, dll.exception_size));
        }
    }
    None
}

/// RtlLookupFunctionEntry's search: binary search the image's
/// runtime-function table for the entry containing `pc`.
fn lookup_function(
    process: usize,
    base: u64,
    exc_rva: u64,
    exc_size: u64,
    pc: u64,
) -> Option<u64> {
    if exc_rva == 0 || exc_size < 12 {
        return None;
    }
    let rva = pc.checked_sub(base)? as u32;
    let count = (exc_size / 12) as usize;
    let mut lo = 0usize;
    let mut hi = count;
    while lo < hi {
        let mid = (lo + hi) / 2;
        let at = base + exc_rva + mid as u64 * 12;
        let begin = user_u32(process, at)?;
        let end = user_u32(process, at + 4)?;
        if rva < begin {
            hi = mid;
        } else if rva >= end {
            lo = mid + 1;
        } else {
            return Some(at);
        }
    }
    None
}

struct Unwound {
    handler: u64,
    handler_data: u64,
    establisher: u64,
    flags: u32,
}

/// RtlVirtualUnwind's work on a user CONTEXT in place: apply the
/// unwind codes, set Rip to the return address and Rsp to the
/// caller's, and report handler/data/establisher.
fn virtual_unwind(
    process: usize,
    base: u64,
    entry: u64,
    control_pc: u64,
    context: u64,
) -> Option<Unwound> {
    let begin = user_u32(process, entry)? as u64;
    let unwind_rva = user_u32(process, entry + 8)? as u64;
    let info = base + unwind_rva;
    let version_flags = user_u8(process, info)?;
    let flags = (version_flags >> 3) as u32;
    let prolog = user_u8(process, info + 1)? as u64;
    let code_count = user_u8(process, info + 2)? as usize;
    let frame = user_u8(process, info + 3)?;
    let frame_reg = (frame & 0xf) as usize;
    let frame_offset = ((frame >> 4) as u64) * 16;
    let rsp = ctx_get(process, context, 0x98);
    let in_prolog = control_pc < base + begin + prolog;
    let code_at = |i: usize| -> Option<(u8, u8, u8)> {
        let at = info + 4 + i as u64 * 2;
        Some((user_u8(process, at)?, user_u8(process, at + 1)? & 0xf, user_u8(process, at + 1)? >> 4))
    };
    // Establisher frame: the frame register's value less its
    // offset, or Rsp plus everything the prologue pushed/allocated.
    let reg_value = |process: usize, reg: usize| -> u64 {
        // Register numbering: 0 Rax 1 Rcx 2 Rdx 3 Rbx 4 Rsp 5 Rbp
        // 6 Rsi 7 Rdi 8..15 R8..R15; CONTEXT Rax at 0x78, each
        // following register 8 bytes on (Rsp 0x98, Rbp 0xa0...).
        ctx_get(process, context, 0x78 + reg as u64 * 8)
    };
    let mut establisher = if frame_reg != 0 {
        reg_value(process, frame_reg).wrapping_sub(frame_offset)
    } else {
        let mut total = rsp;
        let mut i = 0;
        while i < code_count {
            let (offset, op, opinfo) = code_at(i)?;
            if in_prolog && (offset as u64) > control_pc - (base + begin) {
                break;
            }
            match op {
                0 => total += 8,                     // PUSH_NONVOL
                1 => {
                    // ALLOC_LARGE
                    if opinfo == 0 {
                        total += user_u16(process, info + 4 + (i as u64 + 1) * 2)? as u64 * 8;
                        i += 1;
                    } else {
                        total += user_u32(process, info + 4 + (i as u64 + 1) * 2)? as u64;
                        i += 2;
                    }
                }
                2 => total += (opinfo as u64 + 1) * 8, // ALLOC_SMALL
                4 | 8 => i += 1,                       // SAVE_NONVOL / XMM128
                5 | 9 => i += 2,                       // SAVE_*_FAR
                _ => {}
            }
            i += 1;
        }
        total
    };
    if establisher == 0 {
        establisher = rsp;
    }
    // Apply the codes to the context.
    let mut new_rsp = rsp;
    let mut i = 0;
    while i < code_count {
        let (offset, op, opinfo) = code_at(i)?;
        if in_prolog && (offset as u64) > control_pc - (base + begin) {
            break;
        }
        match op {
            0 => {
                // PUSH_NONVOL
                let value = user_u64(process, new_rsp)?;
                ctx_put(process, context, 0x78 + opinfo as u64 * 8, value);
                new_rsp += 8;
            }
            1 => {
                if opinfo == 0 {
                    new_rsp += user_u16(process, info + 4 + (i as u64 + 1) * 2)? as u64 * 8;
                    i += 1;
                } else {
                    new_rsp += user_u32(process, info + 4 + (i as u64 + 1) * 2)? as u64;
                    i += 2;
                }
            }
            2 => new_rsp += (opinfo as u64 + 1) * 8,
            3 => {
                // SET_FPREG
                new_rsp = establisher;
            }
            4 | 5 => {
                // SAVE_NONVOL / SAVE_NONVOL_FAR
                let offset = if op == 4 {
                    let v = user_u16(process, info + 4 + (i as u64 + 1) * 2)? as u64 * 8;
                    i += 1;
                    v
                } else {
                    let v = user_u32(process, info + 4 + (i as u64 + 1) * 2)? as u64;
                    i += 2;
                    v
                };
                let value = user_u64(process, establisher + offset)?;
                ctx_put(process, context, 0x78 + opinfo as u64 * 8, value);
            }
            8 | 9 => {
                // SAVE_XMM128 / SAVE_XMM128_FAR
                let offset = if op == 8 {
                    let v = user_u16(process, info + 4 + (i as u64 + 1) * 2)? as u64 * 16;
                    i += 1;
                    v
                } else {
                    let v = user_u32(process, info + 4 + (i as u64 + 1) * 2)? as u64;
                    i += 2;
                    v
                };
                let mut raw = [0u8; 16];
                if copy_from_user(process, establisher + offset, &mut raw) {
                    copy_to_user(
                        process,
                        context + 0x1a0 + opinfo as u64 * 16,
                        &raw,
                    );
                }
            }
            10 => {
                // PUSH_MACHFRAME: error code present when opinfo.
                let at = new_rsp + if opinfo != 0 { 8 } else { 0 };
                let rip = user_u64(process, at)?;
                let caller_rsp = user_u64(process, at + 24)?;
                ctx_put(process, context, 0xf8, rip);
                ctx_put(process, context, 0x98, caller_rsp);
                return Some(Unwound {
                    handler: 0,
                    handler_data: 0,
                    establisher,
                    flags,
                });
            }
            _ => {}
        }
        i += 1;
    }
    // Return address at the top of the unwound frame.
    let rip = user_u64(process, new_rsp).unwrap_or(0);
    ctx_put(process, context, 0xf8, rip);
    ctx_put(process, context, 0x98, new_rsp + 8);
    // Handler and its data follow the codes, padded to even.
    let after = info + 4 + ((code_count as u64 + 1) & !1) * 2;
    let (handler, handler_data) = if flags & 3 != 0 {
        let handler_rva = user_u32(process, after)? as u64;
        (base + handler_rva, after + 4)
    } else if flags & 4 != 0 {
        // Chained unwind info: a runtime-function entry follows.
        return virtual_unwind(process, base, after, control_pc, context);
    } else {
        (0, 0)
    };
    Some(Unwound {
        handler,
        handler_data,
        establisher,
        flags,
    })
}

/// Begin a dispatch: record and context are already written.
/// Names the first handler in the block, or finishes at once
/// (handled_resume false: kill; the caller decides).
fn dispatch_begin(process: usize, state: &mut State, thread: usize) -> bool {
    let block = loader_block(thread);
    put_u64(process, block + 168, context_at(thread));
    put_u64(process, block + 176, state.dispatch[thread].code as u64);
    match dispatch_next(process, state, thread) {
        Some(_) => true,
        None => {
            state.dispatch[thread].active = false;
            false
        }
    }
}

/// Op 373: the compat loop reports a handler's disposition.
/// 0 = call the next handler, -1 = kill, -2 = resume context.
fn dispatch_report(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let thread = caller();
    if !state.dispatch[thread].active {
        return (-1i64) as u64;
    }
    let disposition = a[1] as i64;
    let d = state.dispatch[thread];
    match d.stage {
        0 => {
            // Vectored exception handler: -1 continue execution,
            // 0 continue search.
            if disposition == -1 {
                if d.flags & EXCEPTION_NONCONTINUABLE != 0 {
                    state.dispatch[thread].active = false;
                    return (-1i64) as u64;
                }
                state.dispatch[thread].stage = 2;
                state.dispatch[thread].handler_index = 0;
                state.dispatch[thread].handled_resume = true;
            } else if disposition != 0 {
                state.dispatch[thread].active = false;
                return (-1i64) as u64;
            }
        }
        1 => {
            // Frame handler: 0 continue search, 1 execute handler
            // (context already aimed at it), -1 continue execution.
            if disposition == 1 || disposition == -1 {
                if d.mode == 1 {
                    // Unwind: a handler that ran (finally) means
                    // keep unwinding to the next frame.
                    adopt_scratch(process, thread);
                } else {
                    state.dispatch[thread].stage = 2;
                    state.dispatch[thread].handler_index = 0;
                    state.dispatch[thread].handled_resume = true;
                }
            } else if disposition == 0 {
                adopt_scratch(process, thread);
            } else {
                state.dispatch[thread].active = false;
                return (-1i64) as u64;
            }
        }
        2 => {
            // Vectored continue handler: noted, resume proceeds.
        }
        _ => {
            // Unhandled filter: -1 continue execution, else kill.
            if disposition == -1 && d.flags & EXCEPTION_NONCONTINUABLE == 0 {
                state.dispatch[thread].handled_resume = true;
                state.dispatch[thread].active = false;
                return (-2i64) as u64;
            }
            state.dispatch[thread].active = false;
            return (-1i64) as u64;
        }
    }
    match dispatch_next(process, state, thread) {
        Some(_) => 0,
        None => {
            let resume = state.dispatch[thread].handled_resume;
            let mode = state.dispatch[thread].mode;
            if mode == 1 {
                // Unwind finished: aim the context at the target.
                let d = state.dispatch[thread];
                if d.target_ip != 0 {
                    ctx_put(process, context_at(thread), 0xf8, d.target_ip);
                }
                if d.target_frame != 0 {
                    ctx_put(process, context_at(thread), 0x98, d.target_frame);
                }
                ctx_put(process, context_at(thread), 0x78, d.return_value);
                state.dispatch[thread].active = false;
                return (-2i64) as u64;
            }
            state.dispatch[thread].active = false;
            if resume {
                (-2i64) as u64
            } else {
                (-1i64) as u64
            }
        }
    }
}

/// __C_specific_handler's scope table, op 352.  Returns the
/// disposition, or -100 with the block aimed at the filter (or
/// finally funclet) for the stub to call in ring 3.
fn c_specific(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let thread = caller();
    // Stub args: record, establisher, context, dispatcher, block.
    let block = a[4];
    let dispatcher = a[3];
    let control_pc = user_u64(process, dispatcher).unwrap_or(0);
    let image_base = user_u64(process, dispatcher + 8).unwrap_or(0);
    let establisher = user_u64(process, dispatcher + 0x18).unwrap_or(0);
    let handler_data = user_u64(process, dispatcher + 0x38).unwrap_or(0);
    let Some(count) = user_u32(process, handler_data) else {
        return 0;
    };
    if count > 64 {
        return 0;
    }
    let rva = control_pc.wrapping_sub(image_base) as u32;
    let unwinding = state.dispatch[thread].mode == 1;
    for i in 0..count as u64 {
        let at = handler_data + 4 + i * 16;
        let begin = user_u32(process, at).unwrap_or(0);
        let end = user_u32(process, at + 4).unwrap_or(0);
        let filter = user_u32(process, at + 8).unwrap_or(0);
        let jump = user_u32(process, at + 12).unwrap_or(0);
        if rva < begin || rva >= end {
            continue;
        }
        if unwinding {
            // __finally scope: filter 0, jump is the funclet.
            if filter == 0 && jump != 0 {
                state.dispatch[thread].pending_kind = 2;
                state.dispatch[thread].pending_jump = image_base + jump as u64;
                state.dispatch[thread].pending_establisher = establisher;
                put_u64(process, block + 128, image_base + jump as u64);
                put_u64(process, block + 136, 0);
                put_u64(process, block + 144, establisher);
                put_u64(process, block + 152, 0);
                put_u64(process, block + 160, 0);
                return (-100i64) as u64;
            }
            continue;
        }
        match filter {
            0 => continue,
            1 => {
                // EXCEPTION_EXECUTE_HANDLER, constant filter.
                ctx_put(process, context_at(thread), 0xf8, image_base + jump as u64);
                ctx_put(process, context_at(thread), 0x98, establisher);
                return 1;
            }
            _ => {
                // A filter function: call it with
                // EXCEPTION_POINTERS in ring 3.
                let pointers = loader_block(thread) + 1792;
                put_u64(process, pointers, record_at(thread));
                put_u64(process, pointers + 8, context_at(thread));
                state.dispatch[thread].pending_kind = 1;
                state.dispatch[thread].pending_jump = image_base + jump as u64;
                state.dispatch[thread].pending_establisher = establisher;
                put_u64(process, block + 128, image_base + filter as u64);
                put_u64(process, block + 136, pointers);
                put_u64(process, block + 144, establisher);
                put_u64(process, block + 152, 0);
                put_u64(process, block + 160, 0);
                return (-100i64) as u64;
            }
        }
    }
    0
}

/// Op 376: the filter/finally the stub called has answered.
fn c_specific_finalize(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let thread = caller();
    let d = state.dispatch[thread];
    if d.pending_kind == 2 {
        // Finally ran: keep unwinding.
        return 0;
    }
    match a[0] as i32 {
        1 => {
            ctx_put(process, context_at(thread), 0xf8, d.pending_jump);
            ctx_put(process, context_at(thread), 0x98, d.pending_establisher);
            1
        }
        -1 => (-1i64) as u64,
        _ => 0,
    }
}

/// RaiseException (op 347) and RtlUnwindEx (op 350) share the
/// compat stub's saved block: registers at +0, return at +184,
/// caller Rsp at +192, flags at +200, operation at +208.
fn raise_or_unwind(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let thread = caller();
    let block = a[0];
    if block != loader_block(thread) + 2048 {
        // The stub's block is on the caller's stack; copy the
        // saved registers from there into the CONTEXT.
    }
    if state.dispatch[thread].active {
        return KILL_PROCESS;
    }
    let saved = |offset: u64| user_u64(process, block + offset).unwrap_or(0);
    let context = context_at(thread);
    zero_user(process, context, 512);
    put_u32(process, context + 0x30, 0x0010_000f);
    put_u32(process, context + 0x44, saved(200) as u32);
    for (ctx_off, saved_off) in [
        (0x78, 0), (0x80, 8), (0x88, 16), (0x90, 24), (0xa0, 32),
        (0xa8, 40), (0xb0, 48), (0xb8, 56), (0xc0, 64), (0xc8, 72),
        (0xd0, 80), (0xd8, 88), (0xe0, 96), (0xe8, 104), (0xf0, 112),
    ] {
        ctx_put(process, context, ctx_off, saved(saved_off));
    }
    ctx_put(process, context, 0x98, saved(192));
    ctx_put(process, context, 0xf8, saved(184));
    let operation = saved(208);
    if operation == 347 {
        // RaiseException(code, flags, count, arguments)
        let code = saved(8) as u32;
        let flags = saved(16) as u32;
        let count = (saved(56) as u32).min(15) as usize;
        let arguments = saved(64);
        let mut params = [0u64; 15];
        for (i, param) in params.iter_mut().take(count).enumerate() {
            *param = user_u64(process, arguments + i as u64 * 8).unwrap_or(0);
        }
        write_record(process, thread, code, flags, saved(184), &params[..count]);
        state.dispatch[thread] = Dispatch {
            active: true,
            mode: 0,
            stage: 0,
            handler_index: 0,
            code,
            flags,
            walk_rip: saved(184),
            walk_rsp: saved(192),
            ..NO_DISPATCH
        };
        // The dispatch block the stub loop reads is the loader
        // block; the stub passes its own stack block to the loop,
        // so mirror handler/args there in dispatch_next via the
        // loader block and copy across here each report.  Simpler:
        // the stub loop reads the block it was given, so point
        // the whole dispatch at the stub block by copying the
        // loader block's handler fields after begin/report.
        if dispatch_begin(process, state, thread) {
            mirror_block(process, thread, block);
            0
        } else if state.dispatch[thread].handled_resume {
            mirror_block(process, thread, block);
            (-2i64) as u64
        } else {
            KILL_PROCESS
        }
    } else {
        // RtlUnwindEx(target frame, target ip, record, return
        // value, context, history)
        let target_frame = saved(8);
        let target_ip = saved(16);
        let return_value = saved(64);
        write_record(
            process,
            thread,
            0xc000_0027, // STATUS_UNWIND
            EXCEPTION_UNWINDING
                | if target_frame != 0 { EXCEPTION_TARGET_UNWIND } else { 0 },
            saved(184),
            &[],
        );
        state.dispatch[thread] = Dispatch {
            active: true,
            mode: 1,
            stage: 1,
            handler_index: 0,
            code: 0xc000_0027,
            flags: EXCEPTION_UNWINDING,
            walk_rip: saved(184),
            walk_rsp: saved(192),
            target_frame,
            target_ip,
            return_value,
            ..NO_DISPATCH
        };
        if dispatch_begin(process, state, thread) {
            mirror_block(process, thread, block);
            0
        } else {
            // Nothing to unwind through: resume at the target.
            if target_ip != 0 {
                ctx_put(process, context, 0xf8, target_ip);
            }
            if target_frame != 0 {
                ctx_put(process, context, 0x98, target_frame);
            }
            ctx_put(process, context, 0x78, return_value);
            mirror_block(process, thread, block);
            (-2i64) as u64
        }
    }
}

/// The compat dispatch loop reads handler/args/resume from the
/// block it was handed (the stub's stack block for Raise/Unwind,
/// the loader block for CPU exceptions); keep that block in step
/// with the loader block dispatch_next fills.
fn mirror_block(process: usize, thread: usize, block: u64) {
    if block == loader_block(thread) {
        return;
    }
    let mut raw = [0u8; 56]; // handler..code, never the saved return
    if copy_from_user(process, loader_block(thread) + 128, &mut raw) {
        copy_to_user(process, block + 128, &raw);
    }
}

/// A CPU exception from ring 3, called by main.rs with the
/// kernel's saved frame.  True when the frame now aims at the
/// compat dispatch entry; false kills only this process.
pub fn dispatch_cpu_exception(
    process: usize,
    frame: u64,
    vector: u64,
    error: u64,
    cr2: u64,
) -> bool {
    let Some(slot) = pe_slot(process) else {
        return false;
    };
    set_active(slot);
    let thread = caller();
    let state = state();
    if state.dispatch[thread].active {
        return false; // nested fault inside a handler: kill cleanly
    }
    let rip = unsafe { *((frame + 120) as *const u64) };
    let (code, params): (u32, [u64; 2]) = match vector {
        0 => (0xc000_0094, [0, 0]),        // divide error
        3 => (0x8000_0003, [0, 0]),        // breakpoint
        4 => (0xc000_0095, [0, 0]),        // overflow
        5 => (0xc000_008c, [0, 0]),        // bounds
        6 => (0xc000_001d, [0, 0]),        // illegal instruction
        12 => (0xc000_00fd, [0, 0]),       // stack overflow
        13 => (0xc000_0005, [0, rip]),     // general protection
        14 => {
            let access = if error & 0x10 != 0 {
                8 // execute
            } else if error & 2 != 0 {
                1 // write
            } else {
                0 // read
            };
            (0xc000_0005, [access, cr2])
        }
        16 => (0xc000_0090, [0, 0]),       // x87
        17 => (0xc000_02b4, [0, 0]),       // alignment
        19 => (0xc000_0090, [0, 0]),       // SSE
        _ => return false,
    };
    let param_count = if vector == 14 { 2 } else { 0 };
    context_from_frame(process, context_at(thread), frame);
    // Breakpoint Rip points past the int3; Windows reports the
    // int3 itself.
    let address = if vector == 3 { rip.wrapping_sub(1) } else { rip };
    write_record(process, thread, code, 0, address, &params[..param_count]);
    let rsp = unsafe { *((frame + 144) as *const u64) };
    state.dispatch[thread] = Dispatch {
        active: true,
        mode: 0,
        stage: 0,
        handler_index: 0,
        code,
        flags: 0,
        walk_rip: rip,
        walk_rsp: rsp,
        ..NO_DISPATCH
    };
    if !dispatch_begin(process, state, thread) {
        return false;
    }
    // Aim the saved frame at the compat dispatch entry with the
    // loader block in RCX and a fresh stack in the loader arena.
    let stack_top = pe::loader_page(thread) + 16384 - 40;
    put_u64(process, stack_top, 0);
    unsafe {
        *((frame + 104) as *mut u64) = loader_block(thread); // Rcx
        *((frame + 120) as *mut u64) = pe::exception_entry_address(); // Rip
        *((frame + 144) as *mut u64) = stack_top; // Rsp
        let rflags = *((frame + 136) as *const u64);
        *((frame + 136) as *mut u64) = rflags & !0x700; // DF/TF/IF clear
    }
    serial::write(b"win32 SEH: dispatching exception ");
    serial::num(code as u64);
    serial::write(b" at rip=");
    serial::num(rip);
    serial::write(b" cr2=");
    serial::num(cr2);
    serial::write(b" to ring-3 handlers\n");
    true
}

// ---- loader/SEH operations ------------------------------------------------

fn loader_call(process: usize, state: &mut State, operation: u64, a: &[u64; 12]) -> u64 {
    match operation {
        338 => delay_helper(process, state, a),
        339 => delay_unload(process, state, a),
        340 => {
            // LoadLibraryExA(name, file, flags)
            let flags = a[2] as u32;
            if flags & !0x0000_0309 != 0 || flags & 2 != 0 {
                patch_loader_queue(process, &[], 0, 0);
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let mut name = [0u8; 128];
            let Some(n) = user_path(process, a[0], &mut name) else {
                patch_loader_queue(process, &[], 0, 0);
                return fail(state, ERROR_NOACCESS, 0);
            };
            load_by_name(process, state, &name[..n], flags & 1 == 0)
        }
        359 | 360 => {
            // LoadLibraryW / LoadLibraryExW
            let flags = if operation == 360 { a[2] as u32 } else { 0 };
            if flags & !0x0000_0309 != 0 || flags & 2 != 0 {
                patch_loader_queue(process, &[], 0, 0);
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let mut name = [0u8; 64];
            match wide_path(process, a[0], &mut name) {
                Ok(n) => load_by_name(process, state, &name[..n], flags & 1 == 0),
                Err(e) => {
                    patch_loader_queue(process, &[], 0, 0);
                    fail(state, e, 0)
                }
            }
        }
        341 | 358 => {
            // GetModuleHandleExA/W(flags, name-or-address, out)
            let flags = a[0] as u32;
            if flags & !7 != 0 || a[2] == 0 || !dword_ok(process, a[2]) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let base = if flags & 4 != 0 {
                // FROM_ADDRESS
                match image_of(state, a[1]) {
                    Some((base, _, _, _)) => Some(base),
                    None => [pe::KERNEL32_BASE, pe::USER32_BASE, pe::GDI32_BASE]
                        .into_iter()
                        .find(|&b| a[1] >= b && a[1] < b + 0x1_0000),
                }
            } else if a[1] == 0 {
                Some(pe::BASE)
            } else if operation == 341 {
                let mut name = [0u8; 128];
                match user_path(process, a[1], &mut name) {
                    Some(n) => module_by_name(state, &name[..n]),
                    None => return fail(state, ERROR_NOACCESS, 0),
                }
            } else {
                let mut name = [0u8; 64];
                match wide_path(process, a[1], &mut name) {
                    Ok(n) => module_by_name(state, &name[..n]),
                    Err(e) => return fail(state, e, 0),
                }
            };
            let Some(base) = base else {
                return fail(state, ERROR_MOD_NOT_FOUND, 0);
            };
            if flags & 2 == 0 {
                if let Some(i) = dll_index(state, base) {
                    state.dlls[i].ref_count =
                        state.dlls[i].ref_count.saturating_add(1);
                    if flags & 1 != 0 {
                        state.dlls[i].flags |= pe::DLL_LOAD_TIME;
                    }
                }
            }
            if !put_u64(process, a[2], base) {
                return fail(state, ERROR_NOACCESS, 0);
            }
            state.last_error = 0;
            1
        }
        342 | 344 => {
            // AddVectoredExceptionHandler / ContinueHandler(first, handler)
            if a[1] == 0 || !pe_executable(process, a[1]) {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let (list, count) = if operation == 342 {
                (&mut state.vectored_exception, &mut state.vectored_exception_count)
            } else {
                (&mut state.vectored_continue, &mut state.vectored_continue_count)
            };
            if *count >= 16 {
                return fail(state, ERROR_NOT_ENOUGH_MEMORY, 0);
            }
            if a[0] != 0 {
                // First: shift the rest down.
                let mut i = *count;
                while i > 0 {
                    list[i] = list[i - 1];
                    i -= 1;
                }
                list[0] = a[1];
            } else {
                list[*count] = a[1];
            }
            *count += 1;
            state.last_error = 0;
            a[1]
        }
        343 | 345 => {
            let (list, count) = if operation == 343 {
                (&mut state.vectored_exception, &mut state.vectored_exception_count)
            } else {
                (&mut state.vectored_continue, &mut state.vectored_continue_count)
            };
            match list[..*count].iter().position(|&h| h == a[0]) {
                Some(at) => {
                    for i in at..*count - 1 {
                        list[i] = list[i + 1];
                    }
                    *count -= 1;
                    state.last_error = 0;
                    1
                }
                None => fail(state, ERROR_INVALID_PARAMETER, 0),
            }
        }
        346 => {
            // SetUnhandledExceptionFilter: the old one back.
            let old = state.unhandled_filter;
            state.unhandled_filter = a[0];
            state.last_error = 0;
            old
        }
        347 | 350 => raise_or_unwind(process, state, a),
        348 => {
            // RtlLookupFunctionEntry(pc, image base out, history)
            match image_of(state, a[0]) {
                Some((base, _, exc_rva, exc_size)) => {
                    match lookup_function(process, base, exc_rva, exc_size, a[0]) {
                        Some(entry) => {
                            if a[1] != 0 {
                                put_u64(process, a[1], base);
                            }
                            state.last_error = 0;
                            entry
                        }
                        None => fail(state, ERROR_NOT_SUPPORTED, 0),
                    }
                }
                None => fail(state, ERROR_NOT_SUPPORTED, 0),
            }
        }
        349 => {
            // RtlVirtualUnwind(type, image base, pc, entry,
            // context, handler data out, establisher out, pointers)
            let Some((base, _, _, _)) = image_of(state, a[2]) else {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            };
            if base != a[1] || a[4] == 0 {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            match virtual_unwind(process, base, a[3], a[2], a[4]) {
                Some(unwound) => {
                    if a[5] != 0 {
                        put_u64(process, a[5], unwound.handler_data);
                    }
                    if a[6] != 0 {
                        put_u64(process, a[6], unwound.establisher);
                    }
                    state.last_error = 0;
                    unwound.handler
                }
                None => fail(state, ERROR_NOT_SUPPORTED, 0),
            }
        }
        352 => c_specific(process, state, a),
        353 => {
            // FlsAlloc(callback)
            match (0..64).find(|i| state.fls_bitmap & (1u64 << i) == 0) {
                Some(index) => {
                    state.fls_bitmap |= 1u64 << index;
                    state.fls_callbacks[index] = a[0];
                    state.last_error = 0;
                    index as u64
                }
                None => fail(state, ERROR_NOT_ENOUGH_MEMORY, 0xffff_ffff),
            }
        }
        354 => {
            let index = a[0] as u32 as usize;
            if index >= 64 || state.fls_bitmap & (1u64 << index) == 0 {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let at = pe::teb_address(caller()) + 0x1680 + index as u64 * 8;
            match user_u64(process, at) {
                Some(value) => {
                    state.last_error = 0;
                    value
                }
                None => fail(state, ERROR_NOACCESS, 0),
            }
        }
        355 => {
            let index = a[0] as u32 as usize;
            if index >= 64 || state.fls_bitmap & (1u64 << index) == 0 {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            let at = pe::teb_address(caller()) + 0x1680 + index as u64 * 8;
            if put_u64(process, at, a[1]) {
                state.last_error = 0;
                1
            } else {
                fail(state, ERROR_NOACCESS, 0)
            }
        }
        356 => {
            let index = a[0] as u32 as usize;
            if index >= 64 || state.fls_bitmap & (1u64 << index) == 0 {
                return fail(state, ERROR_INVALID_PARAMETER, 0);
            }
            state.fls_bitmap &= !(1u64 << index);
            state.fls_callbacks[index] = 0;
            for thread in 0..=PE_THREADS {
                put_u64(process, pe::teb_address(thread) + 0x1680 + index as u64 * 8, 0);
            }
            state.last_error = 0;
            1
        }
        357 => {
            // DisableThreadLibraryCalls(module)
            match dll_index(state, a[0]) {
                Some(i) => {
                    state.dlls[i].flags |= pe::DLL_NO_THREAD_CALLS;
                    state.last_error = 0;
                    1
                }
                None => fail(state, ERROR_MOD_NOT_FOUND, 0),
            }
        }
        361 => {
            // FreeLibraryAndExitThread(module, code): detach queue
            // patched here, the stub runs it and exits the thread.
            free_library(process, state, a[0]);
            pe::loader_page(caller()) + 4096
        }
        362 => {
            // RtlPcToFileHeader(pc, base out)
            match image_of(state, a[0]) {
                Some((base, _, _, _)) => {
                    if a[1] != 0 {
                        put_u64(process, a[1], base);
                    }
                    state.last_error = 0;
                    base
                }
                None => fail(state, ERROR_NOT_SUPPORTED, 0),
            }
        }
        363 => {
            // IsProcessorFeaturePresent: answered from CPUID.
            let feature = a[0] as u32;
            let present = unsafe {
                let leaf1 = core::arch::x86_64::__cpuid(1);
                let leaf7 = core::arch::x86_64::__cpuid_count(7, 0);
                match feature {
                    3 => leaf1.edx & (1 << 23) != 0,  // MMX
                    6 => leaf1.edx & (1 << 25) != 0,  // SSE
                    8 => leaf1.edx & (1 << 4) != 0,   // RDTSC
                    10 => leaf1.edx & (1 << 26) != 0, // SSE2
                    13 => leaf1.ecx & 1 != 0,         // SSE3
                    14 => leaf1.ecx & (1 << 13) != 0, // CMPXCHG16B
                    17 => leaf1.ecx & (1 << 27) != 0, // XSAVE/OSXSAVE-ish
                    21 => leaf7.ebx & (1 << 5) != 0,  // AVX2 (not enabled here)
                    _ => false,
                }
            };
            // AVX is not enabled (no XSAVE state), so never claim it.
            let present = present && feature != 21;
            state.last_error = 0;
            present as u64
        }
        364 => {
            // GetExceptionInformation: the current dispatch's
            // EXCEPTION_POINTERS, for filter expressions.
            let pointers = loader_block(caller()) + 1792;
            put_u64(process, pointers, record_at(caller()));
            put_u64(process, pointers + 8, context_at(caller()));
            pointers
        }
        369 => {
            // Process start: main thread TLS blocks, then the
            // attach queue (DLL TLS callbacks + DllMain in
            // initialization order, then EXE TLS callbacks).
            init_thread_tls(process, state, 0);
            let dlls = state.dlls;
            let count = state.dll_count;
            let (entries, mut n) =
                queue_attach(process, state, &dlls[..count]);
            let mut callbacks = [0u64; 8];
            let m = tls_callbacks(process, state.exe_tls_callbacks, &mut callbacks);
            for &cb in &callbacks[..m] {
                if n < 192 {
                    unsafe { (*ptr::addr_of_mut!(QUEUE_ENTRIES))[n] = (cb, pe::BASE, 1, 0) };
                    n += 1;
                }
            }
            patch_loader_queue(process, &entries[..n], 0, 0);
            1
        }
        370 => {
            // Thread start: TLS blocks, attach queue, and the
            // procedure the queue header carries.
            let Some(slot) = tasks::current_thread() else {
                return 0;
            };
            init_thread_tls(process, state, slot + 1);
            let (entries, count) = queue_thread_attach(process, state);
            let thread = state.threads[slot];
            patch_loader_queue(process, &entries[..count], thread.start, thread.parameter);
            pe::loader_page(slot + 1) + 4096
        }
        371 => {
            // Thread detach queue for ExitThread/thread return.
            let thread = caller();
            let (entries, count) = queue_detach(process, state, thread, 3, None);
            patch_loader_queue(process, &entries[..count], 0, 0);
            pe::loader_page(thread) + 4096
        }
        372 => {
            // Process detach queue for ExitProcess, once.
            if state.process_detach_started {
                patch_loader_queue(process, &[], 0, 0);
                return pe::loader_page(caller()) + 4096;
            }
            state.process_detach_started = true;
            let (entries, count) =
                queue_detach(process, state, caller(), 0, None);
            patch_loader_queue(process, &entries[..count], 0, 0);
            pe::loader_page(caller()) + 4096
        }
        373 => {
            // Handler disposition report; mirror the next handler
            // into the stub block the loop is reading.
            let result = dispatch_report(process, state, a);
            mirror_block(process, caller(), a[0]);
            result
        }
        375 => KILL_PROCESS,
        376 => c_specific_finalize(process, state, a),
        378 => {
            // Loader queue finalize: (original op, return, failed)
            let failed = a[2] != 0;
            if state.pending_owner == caller() + 1 {
                state.pending_owner = 0;
                if failed && state.pending_root != 0 {
                    // DllMain said no: the graph stays mapped but
                    // unloaded, LoadLibrary returns NULL.
                    let root = state.pending_root;
                    if let Some(i) = dll_index(state, root) {
                        state.dlls[i].flags &= !pe::DLL_LOADED;
                        state.dlls[i].flags |= pe::DLL_SPENT;
                        state.dlls[i].ref_count = 0;
                        remove_exports(state, root);
                    }
                    rebuild_peb(process, state);
                }
                state.pending_root = 0;
            }
            if failed {
                fail(state, ERROR_MOD_NOT_FOUND, 0)
            } else {
                a[1]
            }
        }
        _ => fail(state, ERROR_NOT_SUPPORTED, 0),
    }
}
