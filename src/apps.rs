//! The v1 apps: text editor, settings, calculator, about, and the
//! writing controls inside Files (new file/folder, delete with
//! confirmation). Everything here acts on real state or the real disk
//! through the guarded writer in fs.rs -- no app is a drawing.
//!
//! Apps that do not exist yet (browser, music, photos, messages) are
//! not in the dock and not faked here; they need a network stack and
//! drivers that come after the kernel.

use crate::*;

// ---- shared controls ------------------------------------------------------

pub fn button(
    c: &Canvas,
    state: &State,
    (x, y, w, h): (i32, i32, i32, i32),
    en: &str,
    ar: &str,
    primary: bool,
) {
    if primary {
        c.rounded_rect(x, y, w, h, 12, accent(state), 235);
    } else {
        c.rounded_rect(x, y, w, h, 12, WHITE, 30);
        c.rounded_stroke(x, y, w, h, 12, WHITE, 64);
    }
    let tw = label_width(state, Style::UiBold, en, ar);
    label(
        c,
        state,
        Style::UiBold,
        x + (w - tw) / 2,
        y + h / 2 - 11,
        en,
        ar,
        WHITE,
    );
}

// ---- settings on disk -------------------------------------------------------

fn settings_path() -> fs::Path {
    let mut path = fs::Path::root();
    let name: [u16; 10] = [70, 76, 79, 87, 79, 83, 46, 67, 70, 71]; // FLOWOS.CFG
    path.push(&name);
    path
}

/// Language, wallpaper and accent, as plain text a person can read in
/// the editor. Saved on every change; a missing disk just means the
/// choice lasts for this boot.
pub fn save_settings(state: &State) {
    let Some(f) = &state.fs else { return };
    let mut data = [0u8; 64];
    let mut n = 0;
    let mut put = |bytes: &[u8], n: &mut usize| {
        for &b in bytes {
            data[*n] = b;
            *n += 1;
        }
    };
    put(b"lang=", &mut n);
    put(if state.arabic { b"ar\n" } else { b"en\n" }, &mut n);
    put(b"wallpaper=", &mut n);
    put(&[b'0' + state.theme.min(3), b'\n'], &mut n);
    put(b"accent=", &mut n);
    put(&[b'0' + state.accent_i.min(3), b'\n'], &mut n);
    f.write_file(&settings_path(), &data[..n]);
}

pub fn load_settings(state: &mut State) {
    let mut data = [0u8; 256];
    let n = match &state.fs {
        Some(f) => f.read(&settings_path(), &mut data).unwrap_or(0),
        None => 0,
    };
    // Defensive parse: anything unrecognised is ignored, so a hand-
    // edited or damaged config can never break the boot.
    for line in data[..n].split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line == b"lang=ar" {
            state.arabic = true;
        } else if line == b"lang=en" {
            state.arabic = false;
        } else if let Some(v) = line.strip_prefix(b"wallpaper=") {
            if let Some(&d) = v.first() {
                if (b'0'..=b'3').contains(&d) {
                    state.theme = d - b'0';
                }
            }
        } else if let Some(v) = line.strip_prefix(b"accent=") {
            if let Some(&d) = v.first() {
                if (b'0'..=b'3').contains(&d) {
                    state.accent_i = d - b'0';
                }
            }
        }
    }
}

// ---- Files: writing controls ------------------------------------------------

pub const FILES_BUTTONS_W: i32 = 252;

fn files_button_rects(x: i32, y: i32, ww: i32) -> [(i32, i32, i32, i32); 2] {
    let second = x + ww - 18 - 122;
    [(second - 130, y + 60, 122, 36), (second, y + 60, 122, 36)]
}

fn preview_path(state: &State) -> Option<fs::Path> {
    let mut path = state.files.cwd;
    path.push(&state.files.preview_name[..state.files.preview_name_len])
        .then_some(path)
}

fn can_write_here(state: &State) -> bool {
    // Ask the guard itself, with a probe name, so the UI can never
    // offer what the writer would refuse (the EFI folder, above all).
    let mut path = state.files.cwd;
    path.push(&[b'x' as u16]) && fs::Fs::is_writable(&path)
}

fn preview_writable(state: &State) -> bool {
    preview_path(state).map_or(false, |p| fs::Fs::is_writable(&p))
}

fn preview_editable(state: &State) -> bool {
    preview_writable(state) && !state.files.preview_binary && state.files.preview_size <= 8192
}

pub fn files_buttons(c: &Canvas, state: &State, x: i32, y: i32, ww: i32) {
    let [first, second] = files_button_rects(x, y, ww);
    if state.fs.is_none() {
        return;
    }
    if state.files.preview_on {
        if preview_writable(state) {
            if preview_editable(state) {
                button(c, state, first, "Edit", "تحرير", true);
            }
            button(c, state, second, "Delete", "حذف", false);
        } else {
            label_box(
                c,
                state,
                Style::SmallBold,
                first.0,
                FILES_BUTTONS_W,
                y + 69,
                "Protected - boot file",
                "محمي - ملف إقلاع",
                Color::hex(0xffb35c),
            );
        }
    } else if can_write_here(state) {
        button(c, state, first, "New file", "ملف جديد", true);
        button(c, state, second, "New folder", "مجلد جديد", false);
    } else {
        label_box(
            c,
            state,
            Style::SmallBold,
            first.0,
            FILES_BUTTONS_W,
            y + 69,
            "Protected - boot folder",
            "محمي - مجلد الإقلاع",
            Color::hex(0xffb35c),
        );
    }
}

fn bar_rect(x: i32, y: i32, ww: i32, wh: i32) -> (i32, i32, i32, i32) {
    (x + 18, y + wh - 96, ww - 36, 58)
}

fn confirm_rects(x: i32, y: i32, ww: i32, wh: i32) -> [(i32, i32, i32, i32); 2] {
    let (bx, by, bw, _) = bar_rect(x, y, ww, wh);
    [
        (bx + bw - 236, by + 11, 110, 36),
        (bx + bw - 118, by + 11, 110, 36),
    ]
}

pub fn files_overlay(c: &Canvas, state: &State, x: i32, y: i32, ww: i32, wh: i32) {
    let files = &state.files;
    if files.prompt == 0 && !files.confirm_delete {
        if files.notice != 0 {
            let (en, ar, color) = match files.notice {
                1 => ("Created.", "تم الإنشاء.", Color::hex(0x5ee07a)),
                2 => ("Deleted.", "تم الحذف.", Color::hex(0x5ee07a)),
                _ => (
                    "Could not do that - it exists, is protected, or the name is bad.",
                    "لم ينجح ذلك - موجود أو محمي أو الاسم غير صالح.",
                    Color::hex(0xff8a80),
                ),
            };
            let w = label_width(state, Style::SmallBold, en, ar);
            label(
                c,
                state,
                Style::SmallBold,
                x + (ww - w) / 2,
                y + wh - 52,
                en,
                ar,
                color,
            );
        }
        return;
    }
    let (bx, by, bw, bh) = bar_rect(x, y, ww, wh);
    c.shadow(bx, by, bw, bh, 16, 6, 320);
    c.rounded_rect(bx, by, bw, bh, 16, Color::hex(0x14142a), 252);
    c.rounded_stroke(bx, by, bw, bh, 16, WHITE, 80);
    if files.confirm_delete {
        let mut text = WideBuf::new();
        text.push(if state.arabic { "حذف " } else { "Delete " });
        for &ch in &files.preview_name[..files.preview_name_len] {
            if text.len < text.buf.len() {
                text.buf[text.len] = ch;
                text.len += 1;
            }
        }
        text.push("?");
        draw_unicode(
            c,
            Style::UiBold,
            bx + 18,
            by + 18,
            text.as_slice(),
            WHITE,
            state.arabic,
        );
        let [cancel, delete] = confirm_rects(x, y, ww, wh);
        button(c, state, cancel, "Cancel", "إلغاء", false);
        c.rounded_rect(
            delete.0,
            delete.1,
            delete.2,
            delete.3,
            12,
            Color::hex(0xd92b20),
            240,
        );
        let tw = label_width(state, Style::UiBold, "Delete", "حذف");
        label(
            c,
            state,
            Style::UiBold,
            delete.0 + (delete.2 - tw) / 2,
            delete.1 + 7,
            "Delete",
            "حذف",
            WHITE,
        );
        return;
    }
    let (en, ar) = if files.prompt == 1 {
        ("New file name:", "اسم الملف الجديد:")
    } else {
        ("New folder name:", "اسم المجلد الجديد:")
    };
    label(c, state, Style::UiBold, bx + 18, by + 18, en, ar, WHITE);
    let fx = bx + 18 + label_width(state, Style::UiBold, en, ar) + 14;
    let fw = bx + bw - 18 - fx;
    c.rounded_rect(fx, by + 10, fw, 38, 11, Color::hex(0x060612), 220);
    c.rounded_stroke(fx, by + 10, fw, 38, 11, accent(state), 200);
    let end = c.text_bytes(
        &font::UI,
        fx + 12,
        by + 18,
        &files.name[..files.name_len],
        WHITE,
    );
    c.rounded_rect(end + 2, by + 18, 2, 22, 1, accent(state), 255);
    if files.name_len == 0 {
        label(
            c,
            state,
            Style::Small,
            fx + 22,
            by + 21,
            "type a name, Enter creates, Esc cancels",
            "اكتب اسما، Enter ينشئ، Esc يلغي",
            FAINT,
        );
    }
}

pub fn files_prompt_key(state: &mut State, key: uefi::InputKey) {
    match key.unicode_char {
        0x0d => {
            let kind = state.files.prompt;
            let mut name = [0u8; 44];
            let mut n = state.files.name_len;
            name[..n].copy_from_slice(&state.files.name[..n]);
            if kind == 1 && !name[..n].contains(&b'.') && n > 0 {
                name[n..n + 4].copy_from_slice(b".txt");
                n += 4;
            }
            state.files.prompt = 0;
            let path = child_path(&state.files.cwd, &name[..n]);
            let done = match (&state.fs, path) {
                (Some(f), Some(p)) if !f.exists(&p) => {
                    if kind == 1 {
                        f.write_file(&p, &[])
                    } else {
                        f.create_dir(&p)
                    }
                }
                _ => false,
            };
            if done && kind == 1 {
                if let Some(p) = path {
                    load_files(state);
                    editor_open(state, p);
                    state.focus(EDITOR);
                    return;
                }
            }
            load_files(state);
            state.files.notice = if done { 1 } else { 3 };
        }
        0x08 => state.files.name_len = state.files.name_len.saturating_sub(1),
        ch if (0x20..=0x7e).contains(&ch) && state.files.name_len < 36 => {
            // Names are typed in Latin letters for now; the disk itself
            // keeps UTF-16 names, and Arabic names on it display fine.
            state.files.name[state.files.name_len] = ch as u8;
            state.files.name_len += 1;
        }
        _ => {
            if key.scan_code == uefi::scan::ESC {
                state.files.prompt = 0;
            }
        }
    }
    state.bump();
}

fn files_click(state: &mut State, x: i32, y: i32, ww: i32, wh: i32, px: i32, py: i32) -> bool {
    if py < y + 54 {
        return false; // the header still drags
    }
    if state.files.confirm_delete {
        let [cancel, delete] = confirm_rects(x, y, ww, wh);
        if inside(px, py, cancel.0, cancel.1, cancel.2, cancel.3) {
            state.files.confirm_delete = false;
            state.bump();
        } else if inside(px, py, delete.0, delete.1, delete.2, delete.3) {
            let done = match (&state.fs, preview_path(state)) {
                (Some(f), Some(p)) => f.delete_file(&p),
                _ => false,
            };
            load_files(state);
            state.files.notice = if done { 2 } else { 3 };
            state.bump();
        }
        return true;
    }
    if state.files.prompt != 0 {
        return true; // finish or cancel the name first
    }
    let [first, second] = files_button_rects(x, y, ww);
    if state.files.preview_on {
        if preview_editable(state) && inside(px, py, first.0, first.1, first.2, first.3) {
            if let Some(p) = preview_path(state) {
                editor_open(state, p);
                state.focus(EDITOR);
            }
            return true;
        }
        if preview_writable(state) && inside(px, py, second.0, second.1, second.2, second.3) {
            state.files.confirm_delete = true;
            state.bump();
            return true;
        }
    } else if can_write_here(state) && state.fs.is_some() {
        for (rect, kind) in [(first, 1u8), (second, 2)] {
            if inside(px, py, rect.0, rect.1, rect.2, rect.3) {
                state.files.prompt = kind;
                state.files.name_len = 0;
                state.files.notice = 0;
                state.bump();
                return true;
            }
        }
    }
    false
}

// ---- text editor --------------------------------------------------------------

pub struct Editor {
    path: Option<fs::Path>,
    /// Logical-order UTF-16, so Arabic is stored the way it was typed
    /// and shaped only for the screen.
    text: [u16; 4096],
    len: usize,
    cursor: usize,
    dirty: bool,
    save_failed: bool,
}

impl Editor {
    pub fn new() -> Self {
        Editor {
            path: None,
            text: [0; 4096],
            len: 0,
            cursor: 0,
            dirty: false,
            save_failed: false,
        }
    }
}

pub fn editor_open(state: &mut State, path: fs::Path) {
    let mut data = [0u8; 8192];
    let n = match &state.fs {
        Some(f) => f.read(&path, &mut data).unwrap_or(0),
        None => 0,
    };
    let data = &data[..n];
    // Normalise CRLF on the way in; we save plain LF UTF-8.
    let mut clean = [0u8; 8192];
    let mut m = 0;
    for &b in data {
        if b != b'\r' {
            clean[m] = b;
            m += 1;
        }
    }
    state.editor.len = decode_utf8(&clean[..m], &mut state.editor.text);
    state.editor.path = Some(path);
    state.editor.cursor = state.editor.len;
    state.editor.dirty = false;
    state.editor.save_failed = false;
    state.bump();
}

/// From the dock, the editor opens Documents/notes.txt (created on the
/// first save), so there is always a real file behind the window.
pub fn editor_ensure(state: &mut State) {
    if state.editor.path.is_some() {
        return;
    }
    let mut docs = fs::Path::root();
    let wide: [u16; 9] = [68, 111, 99, 117, 109, 101, 110, 116, 115];
    docs.push(&wide);
    let mut path = if state.fs.as_ref().map_or(false, |f| f.exists(&docs)) {
        docs
    } else {
        fs::Path::root()
    };
    let name: [u16; 9] = [110, 111, 116, 101, 115, 46, 116, 120, 116];
    path.push(&name);
    editor_open(state, path);
}

fn editor_save(state: &mut State) {
    let Some(path) = state.editor.path else {
        return;
    };
    let mut data = [0u8; 12288];
    let mut n = 0;
    for &cp in &state.editor.text[..state.editor.len] {
        let cp = cp as u32;
        if cp < 0x80 {
            data[n] = cp as u8;
            n += 1;
        } else if cp < 0x800 {
            data[n] = 0xC0 | (cp >> 6) as u8;
            data[n + 1] = 0x80 | (cp & 0x3F) as u8;
            n += 2;
        } else {
            data[n] = 0xE0 | (cp >> 12) as u8;
            data[n + 1] = 0x80 | ((cp >> 6) & 0x3F) as u8;
            data[n + 2] = 0x80 | (cp & 0x3F) as u8;
            n += 3;
        }
    }
    let done = state
        .fs
        .as_ref()
        .map_or(false, |f| f.write_file(&path, &data[..n]));
    state.editor.dirty = !done;
    state.editor.save_failed = !done;
    if done {
        load_files(state); // sizes in Files are true again
    }
    state.bump();
}

fn editor_insert(state: &mut State, cp: u16) {
    let e = &mut state.editor;
    if e.len < e.text.len() {
        e.text.copy_within(e.cursor..e.len, e.cursor + 1);
        e.text[e.cursor] = cp;
        e.len += 1;
        e.cursor += 1;
        e.dirty = true;
        e.save_failed = false;
    }
}

fn line_bounds(e: &Editor, at: usize) -> (usize, usize) {
    let mut start = at.min(e.len);
    while start > 0 && e.text[start - 1] != b'\n' as u16 {
        start -= 1;
    }
    let mut end = at.min(e.len);
    while end < e.len && e.text[end] != b'\n' as u16 {
        end += 1;
    }
    (start, end)
}

pub fn editor_key(state: &mut State, key: uefi::InputKey) {
    if key.unicode_char == 0x13 {
        editor_save(state); // Ctrl+S
        return;
    }
    match key.scan_code {
        uefi::scan::LEFT => state.editor.cursor = state.editor.cursor.saturating_sub(1),
        uefi::scan::RIGHT => state.editor.cursor = (state.editor.cursor + 1).min(state.editor.len),
        uefi::scan::UP | uefi::scan::DOWN => {
            let e = &state.editor;
            let (start, end) = line_bounds(e, e.cursor);
            let column = e.cursor - start;
            let target = if key.scan_code == uefi::scan::UP {
                if start == 0 {
                    None
                } else {
                    Some(line_bounds(e, start - 1))
                }
            } else if end >= e.len {
                None
            } else {
                Some(line_bounds(e, end + 1))
            };
            if let Some((s, e2)) = target {
                state.editor.cursor = (s + column).min(e2);
            }
        }
        uefi::scan::HOME => state.editor.cursor = line_bounds(&state.editor, state.editor.cursor).0,
        uefi::scan::END => state.editor.cursor = line_bounds(&state.editor, state.editor.cursor).1,
        uefi::scan::DELETE => {
            let e = &mut state.editor;
            if e.cursor < e.len {
                e.text.copy_within(e.cursor + 1..e.len, e.cursor);
                e.len -= 1;
                e.dirty = true;
            }
        }
        _ => match key.unicode_char {
            0x0d => editor_insert(state, b'\n' as u16),
            0x09 => {
                editor_insert(state, b' ' as u16);
                editor_insert(state, b' ' as u16);
            }
            0x08 => {
                let e = &mut state.editor;
                if e.cursor > 0 {
                    e.text.copy_within(e.cursor..e.len, e.cursor - 1);
                    e.len -= 1;
                    e.cursor -= 1;
                    e.dirty = true;
                }
            }
            ch if (0x20..=0x7e).contains(&ch) => {
                let mapped = if state.arabic {
                    arabic::keyboard(ch as u8)
                } else {
                    None
                };
                match mapped {
                    Some((a, b)) => {
                        for cp in [a, b] {
                            if cp != 0 {
                                editor_insert(state, cp);
                            }
                        }
                    }
                    None => editor_insert(state, ch),
                }
            }
            _ => {}
        },
    }
    // No revision bump: the editor repaints live over the cache.
}

fn save_rect(x: i32, y: i32, ww: i32) -> (i32, i32, i32, i32) {
    (x + ww - 18 - 112, y + 60, 112, 36)
}

pub fn editor_window(c: &Canvas, state: &State, x: i32, y: i32, ww: i32, wh: i32) {
    app_frame(c, state, EDITOR, x, y, ww, wh);
    if state.front() != Some(EDITOR) {
        editor_live(c, state, x, y, ww, wh);
    }
}

/// Everything below the editor's header, repainted over the cached
/// desktop on every keystroke -- typing must never wait for glass.
pub fn editor_live(c: &Canvas, state: &State, x: i32, y: i32, ww: i32, wh: i32) {
    let e = &state.editor;
    let save = save_rect(x, y, ww);
    let pill_w = save.0 - (x + 18) - 10;
    c.rounded_rect(x + 18, y + 60, pill_w, 36, 12, Color::hex(0x060612), 90);
    c.rounded_stroke(x + 18, y + 60, pill_w, 36, 12, WHITE, 50);
    if let Some(path) = &e.path {
        let mut shown = [0u16; 168];
        let n = path.display(&mut shown);
        draw_unicode(c, Style::Ui, x + 32, y + 68, &shown[..n], INK, false);
        if e.dirty {
            c.circle(save.0 - 16, y + 78, 4, accent(state), 255);
        }
    }
    button(c, state, save, "Save", "حفظ", true);

    let (lx, ly, lw, lh) = (x + 18, y + 108, ww - 36, wh - 144);
    c.rounded_rect(lx, ly, lw, lh, 18, Color::hex(0x0a0a18), 175);
    c.rounded_stroke(lx, ly, lw, lh, 18, WHITE, 46);

    // Lines, scrolled so the cursor's line is always on screen. Long
    // lines are clipped for display only; the text itself is intact.
    let max_lines = ((lh - 24) / 24).max(1) as usize;
    let cursor_line = e.text[..e.cursor]
        .iter()
        .filter(|&&ch| ch == b'\n' as u16)
        .count();
    let scroll = (cursor_line + 1).saturating_sub(max_lines);
    let mut at = 0;
    let mut row = 0;
    let mut index = 0;
    loop {
        let (start, end) = line_bounds(e, at);
        if index >= scroll && row < max_lines {
            let line = &e.text[start..end];
            let rtl = arabic::contains_arabic(line);
            let mut n = line.len().min(160);
            while n > 0 && unicode_width(Style::Ui, &line[..n], rtl) > lw - 44 {
                n -= 1;
            }
            let ty = ly + 14 + row as i32 * 24;
            let w = unicode_width(Style::Ui, &line[..n], rtl);
            let tx = if rtl { lx + lw - 22 - w } else { lx + 22 };
            draw_unicode(c, Style::Ui, tx, ty, &line[..n], INK, rtl);
            if index == cursor_line && state.front() == Some(EDITOR) && state.caret_on {
                // Caret from the logical prefix. In a mixed-direction
                // line this is approximate -- honest limit, in the README.
                let prefix = (e.cursor - start).min(n);
                let pw = unicode_width(Style::Ui, &line[..prefix], rtl);
                let caret = if rtl { lx + lw - 22 - pw } else { lx + 22 + pw };
                c.rounded_rect(caret, ty, 2, 22, 1, accent(state), 255);
            }
            row += 1;
        }
        if end >= e.len {
            break;
        }
        at = end + 1;
        index += 1;
    }
    if e.len == 0 {
        label_box(
            c,
            state,
            Style::Ui,
            lx + 22,
            lw - 44,
            ly + 14,
            "Start typing...",
            "ابدأ الكتابة...",
            FAINT,
        );
    }

    let (en, ar, color) = if e.save_failed {
        (
            "Save failed - protected, or no disk.",
            "فشل الحفظ - محمي أو لا قرص.",
            Color::hex(0xff8a80),
        )
    } else if e.dirty {
        (
            "Unsaved changes  -  Save or Ctrl+S",
            "تغييرات غير محفوظة - حفظ أو Ctrl+S",
            FAINT,
        )
    } else {
        (
            "Saved on the FAT disk  -  F2 for Arabic typing",
            "محفوظ على القرص - F2 للعربية",
            FAINT,
        )
    };
    let w = label_width(state, Style::Small, en, ar);
    label(
        c,
        state,
        Style::Small,
        x + (ww - w) / 2,
        y + wh - 28,
        en,
        ar,
        color,
    );
}

// ---- settings -------------------------------------------------------------------

fn lang_rects(x: i32, y: i32) -> [(i32, i32, i32, i32); 2] {
    [(x + 24, y + 102, 160, 42), (x + 196, y + 102, 160, 42)]
}

fn swatch_rect(x: i32, y: i32, i: i32) -> (i32, i32, i32, i32) {
    (x + 24 + i * 130, y + 196, 118, 70)
}

fn accent_centre(x: i32, y: i32, i: i32) -> (i32, i32) {
    (x + 48 + i * 68, y + 336)
}

pub fn settings_window(c: &Canvas, state: &State, x: i32, y: i32, ww: i32, wh: i32) {
    app_frame(c, state, SETTINGS, x, y, ww, wh);
    label_box(
        c,
        state,
        Style::UiBold,
        x + 24,
        ww - 48,
        y + 72,
        "Language",
        "اللغة",
        WHITE,
    );
    let [en_rect, ar_rect] = lang_rects(x, y);
    for (rect, text, rtl, chosen) in [
        (en_rect, "English", false, !state.arabic),
        (ar_rect, "العربية", true, state.arabic),
    ] {
        if chosen {
            c.rounded_rect(rect.0, rect.1, rect.2, rect.3, 13, accent(state), 235);
        } else {
            c.rounded_rect(rect.0, rect.1, rect.2, rect.3, 13, WHITE, 28);
            c.rounded_stroke(rect.0, rect.1, rect.2, rect.3, 13, WHITE, 64);
        }
        let w = str_width(Style::UiBold, text, rtl);
        draw_str(
            c,
            Style::UiBold,
            rect.0 + (rect.2 - w) / 2,
            rect.1 + 10,
            text,
            WHITE,
            rtl,
        );
    }

    label_box(
        c,
        state,
        Style::UiBold,
        x + 24,
        ww - 48,
        y + 168,
        "Wallpaper",
        "الخلفية",
        WHITE,
    );
    let names = [
        ("Flow", "فلو"),
        ("Ocean", "محيط"),
        ("Sunset", "غروب"),
        ("Graphite", "غرافيت"),
    ];
    for i in 0..4 {
        let (sx, sy, sw, sh) = swatch_rect(x, y, i);
        let p = THEMES[i as usize];
        c.rounded_gradient(sx, sy, sw, sh, 14, Color::hex(p[3]), Color::hex(p[1]));
        c.line(
            sx + 8,
            sy + sh - 16,
            sx + sw / 2,
            sy + 22,
            6,
            Color::hex(p[9]),
            200,
        );
        c.line(
            sx + sw / 2,
            sy + 22,
            sx + sw - 8,
            sy + 34,
            6,
            Color::hex(p[10]),
            200,
        );
        if state.theme == i as u8 {
            c.rounded_stroke(sx - 3, sy - 3, sw + 6, sh + 6, 16, WHITE, 255);
            c.rounded_stroke(sx - 5, sy - 5, sw + 10, sh + 10, 17, accent(state), 255);
        } else {
            c.rounded_stroke(sx, sy, sw, sh, 14, WHITE, 70);
        }
        let (en, ar) = names[i as usize];
        let w = label_width(state, Style::Small, en, ar);
        label(
            c,
            state,
            Style::Small,
            sx + (sw - w) / 2,
            sy + sh + 6,
            en,
            ar,
            MUTED,
        );
    }

    label_box(
        c,
        state,
        Style::UiBold,
        x + 24,
        ww - 48,
        y + 300,
        "Accent",
        "لون التمييز",
        WHITE,
    );
    for i in 0..4 {
        let (cx, cy) = accent_centre(x, y, i);
        c.circle(cx, cy + 14, 17, Color::hex(ACCENTS[i as usize]), 255);
        if state.accent_i == i as u8 {
            c.ring(cx, cy + 14, 22, 3, WHITE, 255);
        }
    }

    let (en, ar) = if state.fs.is_some() {
        (
            "Saved to FLOWOS.CFG - still here after a reboot.",
            "محفوظة في FLOWOS.CFG - تبقى بعد إعادة التشغيل.",
        )
    } else {
        (
            "No disk found - choices last for this boot only.",
            "لا قرص - الاختيارات لهذا الإقلاع فقط.",
        )
    };
    let w = label_width(state, Style::Small, en, ar);
    label(
        c,
        state,
        Style::Small,
        x + (ww - w) / 2,
        y + wh - 30,
        en,
        ar,
        FAINT,
    );
}

// ---- calculator -----------------------------------------------------------------

pub struct Calc {
    display: [u8; 24],
    len: usize,
    acc: f64,
    op: u8,
    fresh: bool,
    expr: [u8; 44],
    expr_len: usize,
    error: bool,
}

impl Calc {
    pub fn new() -> Self {
        let mut display = [0; 24];
        display[0] = b'0';
        Calc {
            display,
            len: 1,
            acc: 0.0,
            op: 0,
            fresh: true,
            expr: [0; 44],
            expr_len: 0,
            error: false,
        }
    }
    fn value(&self) -> f64 {
        let (mut v, mut scale, mut neg) = (0.0f64, 0.0f64, false);
        for &b in &self.display[..self.len] {
            match b {
                b'-' => neg = true,
                b'.' => scale = 0.1,
                b'0'..=b'9' => {
                    if scale == 0.0 {
                        v = v * 10.0 + (b - b'0') as f64;
                    } else {
                        v += (b - b'0') as f64 * scale;
                        scale /= 10.0;
                    }
                }
                _ => {}
            }
        }
        if neg {
            -v
        } else {
            v
        }
    }
    fn set(&mut self, v: f64) {
        if !v.is_finite() || v.abs() >= 9.0e12 {
            self.error = true;
            self.display[..5].copy_from_slice(b"Error");
            self.len = 5;
            return;
        }
        // Round to six decimals by hand (core has no f64::round), then
        // print the integer of millionths, trimming trailing zeros.
        let scaled = v * 1.0e6;
        let micro = if scaled >= 0.0 {
            (scaled + 0.5) as i64
        } else {
            (scaled - 0.5) as i64
        };
        let mut out = [0u8; 24];
        let mut n = 0;
        if micro < 0 {
            out[n] = b'-';
            n += 1;
        }
        let whole = (micro / 1_000_000).unsigned_abs();
        let frac = (micro % 1_000_000).unsigned_abs();
        let mut t = TextBuf::new();
        t.num(whole);
        out[n..n + t.len].copy_from_slice(t.as_bytes());
        n += t.len;
        if frac > 0 {
            out[n] = b'.';
            n += 1;
            let mut digits = [0u8; 6];
            let mut f = frac;
            for i in (0..6).rev() {
                digits[i] = b'0' + (f % 10) as u8;
                f /= 10;
            }
            let mut last = 6;
            while last > 0 && digits[last - 1] == b'0' {
                last -= 1;
            }
            out[n..n + last].copy_from_slice(&digits[..last]);
            n += last;
        }
        self.display = out;
        self.len = n;
    }
    fn apply(&mut self) {
        let v = self.value();
        let r = match self.op {
            b'+' => self.acc + v,
            b'-' => self.acc - v,
            b'x' => self.acc * v,
            b'/' => {
                if v == 0.0 {
                    f64::NAN
                } else {
                    self.acc / v
                }
            }
            _ => v,
        };
        self.acc = r;
        self.set(r);
    }
    fn note(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if self.expr_len < self.expr.len() {
                self.expr[self.expr_len] = b;
                self.expr_len += 1;
            }
        }
    }
}

fn calc_press(state: &mut State, key: &[u8]) {
    let k = &mut state.calc;
    match key {
        b"C" => *k = Calc::new(),
        b"+/-" => {
            if !k.error {
                let v = -k.value();
                k.set(v);
            }
        }
        b"%" => {
            if !k.error {
                let v = k.value() / 100.0;
                k.set(v);
            }
        }
        b"Del" => {
            if !k.error && !k.fresh {
                k.len = k.len.saturating_sub(1).max(1);
                if k.len == 1 && k.display[0] == b'-' {
                    k.display[0] = b'0';
                }
            }
        }
        b"=" => {
            if k.op != 0 && !k.error {
                let shown = k.display;
                let n = k.len;
                k.note(&shown[..n]);
                k.note(b" =");
                k.apply();
                k.op = 0;
                k.fresh = true;
            }
        }
        b"+" | b"-" | b"x" | b"/" => {
            if k.error {
                return;
            }
            if k.op != 0 && !k.fresh {
                k.apply();
            } else {
                k.acc = k.value();
            }
            k.op = key[0];
            k.fresh = true;
            k.expr_len = 0;
            let shown = k.display;
            let n = k.len;
            k.note(&shown[..n]);
            k.note(b" ");
            k.note(key);
            k.note(b" ");
        }
        _ => {
            // A digit or the decimal point.
            if k.error {
                *k = Calc::new();
            }
            if k.fresh {
                if k.op == 0 {
                    k.expr_len = 0;
                }
                k.len = 0;
                k.fresh = false;
            }
            if key == b"." && k.display[..k.len].contains(&b'.') {
                return;
            }
            if k.len == 0 && key == b"." {
                k.display[0] = b'0';
                k.len = 1;
            }
            if k.len == 1 && k.display[0] == b'0' && key != b"." {
                k.len = 0;
            }
            if k.len < 16 {
                k.display[k.len] = key[0];
                k.len += 1;
            }
        }
    }
    state.bump();
}

pub fn calc_key(state: &mut State, key: uefi::InputKey) {
    match key.unicode_char {
        0x0d => calc_press(state, b"="),
        0x08 => calc_press(state, b"Del"),
        ch if ch < 128 => match ch as u8 {
            b'0'..=b'9' | b'.' | b'+' | b'-' | b'/' | b'%' | b'=' => calc_press(state, &[ch as u8]),
            b'*' | b'x' => calc_press(state, b"x"),
            b'c' | b'C' => calc_press(state, b"C"),
            _ => {}
        },
        _ => {}
    }
}

const CALC_KEYS: [[&[u8]; 4]; 5] = [
    [b"C", b"+/-", b"%", b"/"],
    [b"7", b"8", b"9", b"x"],
    [b"4", b"5", b"6", b"-"],
    [b"1", b"2", b"3", b"+"],
    [b"0", b".", b"Del", b"="],
];

fn calc_rect(x: i32, y: i32, ww: i32, row: i32, col: i32) -> (i32, i32, i32, i32) {
    let w = (ww - 36 - 24) / 4;
    (x + 18 + col * (w + 8), y + 170 + row * 60, w, 52)
}

pub fn calc_window(c: &Canvas, state: &State, x: i32, y: i32, ww: i32, wh: i32) {
    app_frame(c, state, CALC, x, y, ww, wh);
    let k = &state.calc;
    c.rounded_rect(x + 18, y + 60, ww - 36, 94, 18, Color::hex(0x0a0a18), 190);
    c.rounded_stroke(x + 18, y + 60, ww - 36, 94, 18, WHITE, 50);
    let expr = &k.expr[..k.expr_len];
    c.text_bytes(
        &font::UI,
        x + ww - 38 - bytes_width(&font::UI, expr),
        y + 72,
        expr,
        FAINT,
    );
    let shown = &k.display[..k.len];
    let font = if bytes_width(&font::TITLE, shown) <= ww - 70 {
        &font::TITLE
    } else {
        &font::UI_BOLD
    };
    c.text_bytes(
        font,
        x + ww - 38 - bytes_width(font, shown),
        y + 98,
        shown,
        if k.error { Color::hex(0xff8a80) } else { WHITE },
    );
    for (row, keys) in CALC_KEYS.iter().enumerate() {
        for (col, key) in keys.iter().enumerate() {
            let (bx, by, bw, bh) = calc_rect(x, y, ww, row as i32, col as i32);
            let is_op = col == 3;
            let is_fn = row == 0 && col < 3;
            if is_op {
                c.rounded_rect(
                    bx,
                    by,
                    bw,
                    bh,
                    26,
                    accent(state),
                    if *key == b"=" { 255 } else { 205 },
                );
            } else if is_fn {
                c.rounded_rect(bx, by, bw, bh, 26, Color::hex(0x9a9ab0), 200);
            } else {
                c.rounded_rect(bx, by, bw, bh, 26, WHITE, 34);
                c.rounded_stroke(bx, by, bw, bh, 26, WHITE, 46);
            }
            let color = if is_fn { Color::hex(0x14141f) } else { WHITE };
            let w = bytes_width(&font::UI_BOLD, key);
            c.text_bytes(&font::UI_BOLD, bx + (bw - w) / 2, by + 15, key, color);
        }
    }
}

// ---- about ------------------------------------------------------------------------

pub fn about_window(c: &Canvas, state: &State, x: i32, y: i32, ww: i32, wh: i32) {
    app_frame(c, state, ABOUT, x, y, ww, wh);
    c.shadow(x + ww / 2 - 38, y + 62, 76, 76, 21, 7, 300);
    flow_mark(c, x + ww / 2 - 38, y + 62, 76);
    let name = "Flow OS";
    let w = str_width(Style::Title, name, false);
    draw_str(
        c,
        Style::Title,
        x + (ww - w) / 2,
        y + 150,
        name,
        WHITE,
        false,
    );
    let mut version = WideBuf::new();
    version.push(if state.arabic {
        "الإصدار "
    } else {
        "Version "
    });
    version.push(env!("CARGO_PKG_VERSION"));
    version.push("  -  Rust, UEFI x86_64");
    let w = unicode_width(Style::Ui, version.as_slice(), state.arabic);
    draw_unicode(
        c,
        Style::Ui,
        x + (ww - w) / 2,
        y + 202,
        version.as_slice(),
        MUTED,
        state.arabic,
    );

    // Only facts this boot can actually prove.
    let mut display = WideBuf::new();
    display.int(c.width);
    display.push(" x ");
    display.int(c.height);
    let mut clock = WideBuf::new();
    if let Some(t) = state.clock {
        clock.two_digits(t.hour as i32);
        clock.push(":");
        clock.two_digits(t.minute as i32);
        clock.push("   ");
        clock.int(t.day as i32);
        clock.push("/");
        clock.int(t.month as i32);
        clock.push("/");
        clock.int(t.year as i32);
    }
    let mut disk = WideBuf::new();
    match &state.fs {
        Some(f) => {
            disk.push("FAT  -  ");
            disk.int(f.volumes as i32);
            disk.push(if state.arabic {
                " وحدة"
            } else {
                " volume(s)"
            });
        }
        None => disk.push(if state.arabic {
            "لا قرص"
        } else {
            "no disk"
        }),
    }
    let card = (x + 28, y + 242, ww - 56, 148);
    c.rounded_rect(card.0, card.1, card.2, card.3, 18, WHITE, 22);
    c.rounded_stroke(card.0, card.1, card.2, card.3, 18, WHITE, 52);
    let rows: [(&str, &str, Option<&[u16]>, &str, &str); 4] = [
        ("Display", "الشاشة", Some(display.as_slice()), "", ""),
        ("Clock", "الساعة", Some(clock.as_slice()), "", ""),
        ("Disk", "القرص", Some(disk.as_slice()), "", ""),
        (
            "Kernel",
            "النواة",
            None,
            "UEFI for now - next milestone",
            "UEFI حاليا - المرحلة القادمة",
        ),
    ];
    for (i, (en, ar, dynamic, ven, var)) in rows.iter().enumerate() {
        let ry = card.1 + 14 + i as i32 * 36;
        if i > 0 {
            c.rect_alpha(card.0 + 18, ry - 8, card.2 - 36, 1, WHITE, 26);
        }
        label_box(
            c,
            state,
            Style::UiBold,
            card.0 + 20,
            card.2 - 40,
            ry,
            en,
            ar,
            INK,
        );
        match dynamic {
            Some(text) => {
                let w = unicode_width(Style::Ui, text, false);
                let tx = if state.arabic {
                    card.0 + 20
                } else {
                    card.0 + card.2 - 20 - w
                };
                draw_unicode(c, Style::Ui, tx, ry, text, MUTED, false);
            }
            None => {
                if state.arabic {
                    label(c, state, Style::Ui, card.0 + 20, ry, ven, var, MUTED);
                } else {
                    label_right(
                        c,
                        state,
                        Style::Ui,
                        card.0 + card.2 - 20,
                        ry,
                        ven,
                        var,
                        MUTED,
                    );
                }
            }
        }
    }
    let (en, ar) = (
        "Original Rust OS. Windows apps are a later, staged milestone.",
        "نظام Rust أصلي. تطبيقات Windows مرحلة لاحقة.",
    );
    let w = label_width(state, Style::Small, en, ar);
    label(
        c,
        state,
        Style::Small,
        x + (ww - w) / 2,
        y + wh - 32,
        en,
        ar,
        FAINT,
    );
}

// ---- click dispatch -----------------------------------------------------------------

/// True when the app used the click. Headers fall through, so every
/// window still drags, closes, minimises and zooms the same way.
pub fn click(
    state: &mut State,
    app: usize,
    x: i32,
    y: i32,
    ww: i32,
    wh: i32,
    px: i32,
    py: i32,
) -> bool {
    match app {
        FILES => files_click(state, x, y, ww, wh, px, py),
        EDITOR => {
            let r = save_rect(x, y, ww);
            if inside(px, py, r.0, r.1, r.2, r.3) {
                editor_save(state);
                return true;
            }
            py >= y + 54
        }
        SETTINGS => {
            let [en_rect, ar_rect] = lang_rects(x, y);
            if inside(px, py, en_rect.0, en_rect.1, en_rect.2, en_rect.3) {
                state.arabic = false;
            } else if inside(px, py, ar_rect.0, ar_rect.1, ar_rect.2, ar_rect.3) {
                state.arabic = true;
            } else if let Some(i) = (0..4).find(|&i| {
                let r = swatch_rect(x, y, i);
                inside(px, py, r.0, r.1, r.2, r.3)
            }) {
                state.theme = i as u8;
            } else if let Some(i) = (0..4).find(|&i| {
                let (cx, cy) = accent_centre(x, y, i);
                (px - cx) * (px - cx) + (py - cy - 14) * (py - cy - 14) <= 26 * 26
            }) {
                state.accent_i = i as u8;
            } else {
                return py >= y + 54;
            }
            save_settings(state);
            state.bump();
            true
        }
        CALC => {
            for (row, keys) in CALC_KEYS.iter().enumerate() {
                for (col, key) in keys.iter().enumerate() {
                    let r = calc_rect(x, y, ww, row as i32, col as i32);
                    if inside(px, py, r.0, r.1, r.2, r.3) {
                        calc_press(state, key);
                        return true;
                    }
                }
            }
            py >= y + 54
        }
        ABOUT => py >= y + 54,
        _ => false,
    }
}
