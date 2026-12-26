//! The first Flow desktop on our own kernel.
//!
//! A menu bar with a real CMOS RTC clock, working drop-down menus
//! and app/root-file search, a Dock whose every icon does something,
//! and fourteen glass windows (System, Files, Terminal, text editor,
//! calculator, settings, a text browser, a task
//! manager over the scheduler's own tick accounting, a bounded
//! BMP/PNG/JPEG photo viewer, a Motion JPEG video player (AVI and
//! MP4 containers, PCM sound beside the picture; H.264 MP4 is
//! inspected and refused, not decoded yet), a WAV player over the HD Audio
//! driver, and a Gregorian calendar on the CMOS RTC with one small
//! local events file, a local Store & Backup over FLOWPKG and
//! FLOWBAK with no server anywhere, and an About window of this
//! boot's real facts) that can be
//! focused, dragged, closed and maximised with the IRQ12 PS/2 or USB
//! mouse.  Files, the editor, the settings and the Terminal act on
//! the NVMe-or-AHCI FAT32 data
//! disk through the kernel driver on every action -- guarded writing
//! included -- and one named console EXE at a time is read from
//! FLOWDATA when requested and run in ring 3 (HELLO by button or
//! Terminal, any supported path by `run`), with real console output
//! and specific loader refusals shown.  The Terminal also holds the
//! QEMU-only installer: `install` names the source and a blank AHCI
//! target and writes nothing, asks the installed system's language
//! (`lang ar` or `lang en`; no other language exists), and only two
//! exact phrases naming that target let storage.rs write it
//! (installer.rs has the rules).
//!
//! Reused from the UEFI desktop: the software renderer, the Latin and
//! Arabic fonts, and the Arabic shaping/BiDi code.  System language
//! and keyboard layout are separate facts, both saved in
//! FLOWOS.CFG: the system language (Settings, `lang ar|en`, or the
//! installer) is the whole interface, while F2, the menu pill and
//! the quick menu change only the keyboard layout -- and the Arabic
//! layout really types shaped Arabic in the text editor, logical
//! UTF-8 on disk.  The Terminal, browser, search and file paths
//! stay Latin, and say so.  Settings has real pages (general,
//! display, network, drivers, wireless, updates) whose every number
//! comes from the drivers' own state; what does not exist yet -- a
//! GPU driver, EDID, Wi-Fi, Bluetooth, airplane mode, an update
//! server -- is named as missing, never drawn as a switch.  An
//! optional local account (account.rs) is made on Settings' account
//! page and locks the boot when one exists: while locked, no window
//! is drawn and no key or click reaches the desktop or a GUI EXE.
//! Face unlock is named there as what it is -- no camera driver yet,
//! so the password is the only way in, never a pretend button.
//! The Terminal also speaks a small original PowerShell-style
//! shell (shell.rs): session variables, integer expressions and
//! pipelines of file records and text lines, with every old
//! command kept exact when typed alone and refused inside a
//! pipeline.  Photos opens BMP, PNG and baseline JPEG off the disk
//! through browser.rs's one checked decoder pair, Music blocks
//! this task while a WAV plays because the polling audio driver
//! has no stream to stop from the side, and the calendar has no
//! timezone database, holidays or sync (media.rs has the bounds).
//! About reads this boot's real facts, and the calendar opens from
//! the Dock and menus.  Still only in
//! v1, plainly: a mirrored Arabic window frame.

use super::*;

#[path = "desktop_files.rs"]
mod files;

/// The actual Win32 frame resizing interaction width, in native 96 DPI pixels.
pub const WIN32_RESIZE_EDGE: i64 = 8;

const WHITE: Color = Color::hex(0xffffff);
const INK: Color = Color::hex(0xe2ebfc);
const MUTED: Color = Color::hex(0x9db1d4);
/// the author's colours (2026-12-15, colour only, no layout change):
/// the system itself is blue again -- wallpaper, glass, focus rims,
/// selections, scrollbars, ordinary buttons, the wave and the lock --
/// and only confirm buttons and the loading/progress bar are orange.
/// Success green,
/// warning amber, the window traffic lights and the two alternate
/// wallpapers keep their own meanings.
const ACCENT: Color = Color::hex(0x2ea8ff);
const BUTTON: Color = ACCENT;
const CONFIRM: Color = Color::hex(0xff792e);
/// The one progress-style bar the system draws today (Task
/// Manager's share bar; there is no loading screen or download bar).
const PROGRESS: Color = CONFIRM;
const CYAN: Color = Color::hex(0x5fd9f5);
const GREEN: Color = Color::hex(0x35d97a);
/// Warnings stay warm, so the accent never has to mean two things.
const WARN: Color = Color::hex(0xffb03a);
/// Deep blue glass.  Windows are nearly opaque on purpose: the old
/// translucency let the text of the window underneath show through
/// and fight the text on top, which read as dirt, not glass.  The
/// menu bar and the Dock keep the renderer's real backdrop blur,
/// where what is underneath is the wallpaper.
const GLASS: Color = Color::hex(0x0c1a36);
const GLASS_TOP: Color = Color::hex(0x1b3160);
const GLASS_BOTTOM: Color = Color::hex(0x091630);

/// One glass panel: a soft offset shadow, a top-lit gradient body,
/// one rim (cyan and brighter when the panel has the keyboard) and a
/// hairline of light along the top edge.  Exactly the passes the old
/// flat rectangle took plus one shadow pass, because this runs on
/// every frame in QEMU's TCG and a real blurred shadow per window
/// would cost more than the window.
/// One scroll bar, control or the window's own: the same range,
/// page, thumb and arrows win32.rs hit-tests.
fn draw_gui_scrollbar(c: &Canvas, control: &procs::GuiControl, x: i32, y: i32) {
    // The program's real range, page and position:
    // Flow blue thumb, arrows it can disable, muted
    // whole when there is nowhere to scroll.
    let (arrow, start, thumb) = procs::gui_scroll_geometry(control);
    let live = control.enabled && procs::gui_scroll_most(control) > control.lo;
    c.rounded_rect(x, y, control.w, control.h, 10,
                   Color::hex(0x05050f), 235);
    c.rounded_stroke(x, y, control.w, control.h, 10,
                     if control.focused { ACCENT } else { WHITE },
                     if control.focused { 235 } else { 80 });
    let ink = |off: bool| if live && !off { ACCENT } else { MUTED };
    if control.button == 1 {
        c.rounded_rect(x + 4, y + start, control.w - 8, thumb, 7,
                       if live { ACCENT } else { Color::hex(0x2b3d5c) }, 255);
        let cx = x + control.w / 2;
        let (a, b) = (y + arrow / 2, y + control.h - arrow / 2);
        c.line(cx - 6, a + 3, cx, a - 4, 3, ink(control.parts[1] & 1 != 0), 255);
        c.line(cx, a - 4, cx + 6, a + 3, 3, ink(control.parts[1] & 1 != 0), 255);
        c.line(cx - 6, b - 3, cx, b + 4, 3, ink(control.parts[1] & 2 != 0), 255);
        c.line(cx, b + 4, cx + 6, b - 3, 3, ink(control.parts[1] & 2 != 0), 255);
    } else {
        c.rounded_rect(x + start, y + 4, thumb, control.h - 8, 7,
                       if live { ACCENT } else { Color::hex(0x2b3d5c) }, 255);
        let cy = y + control.h / 2;
        let (a, b) = (x + arrow / 2, x + control.w - arrow / 2);
        c.line(a + 3, cy - 6, a - 4, cy, 3, ink(control.parts[1] & 1 != 0), 255);
        c.line(a - 4, cy, a + 3, cy + 6, 3, ink(control.parts[1] & 1 != 0), 255);
        c.line(b - 3, cy - 6, b + 4, cy, 3, ink(control.parts[1] & 2 != 0), 255);
        c.line(b + 4, cy, b - 3, cy + 6, 3, ink(control.parts[1] & 2 != 0), 255);
    }
}

fn glass_panel(c: &Canvas, x: i32, y: i32, w: i32, h: i32, radius: i32, alpha: u32, focused: bool) {
    c.rounded_rect(x + 3, y + 16, w, h, radius, Color::hex(0x02061a), 52);
    c.rounded_rect(x + 2, y + 8, w, h, radius, Color::hex(0x02061a), 62);
    c.rounded_gradient_alpha(x, y, w, h, radius, GLASS_TOP, GLASS_BOTTOM, alpha);
    c.rounded_stroke(
        x,
        y,
        w,
        h,
        radius,
        if focused { CYAN } else { WHITE },
        if focused { 150 } else { 78 },
    );
    c.rect_alpha(x + radius, y + 1, (w - radius * 2).max(0), 1, WHITE, 66);
}

const SYSTEM: usize = 0;
const FILES: usize = 1;
const TERMINAL: usize = 2;
const EDITOR: usize = 3;
const CALC: usize = 4;
const SETTINGS: usize = 5;
const BROWSER: usize = 6;
const TASKS_APP: usize = 7;
const PHOTOS: usize = 8;
const MUSIC: usize = 9;
const CALENDAR: usize = 10;
const STORE: usize = 11;
const ABOUT: usize = 12;
const VIDEO: usize = 13;
const APPS: usize = 14;
const KEY_PAGE_UP: u8 = 0x87;
const KEY_PAGE_DOWN: u8 = 0x88;
const TITLE_H: i32 = 46;

// ---- bilingual labels -----------------------------------------------------------
// Same one-path approach as v1: Latin glyphs from font.rs, Arabic
// presentation forms from arabic_font.rs, shaping and run order from
// arabic.rs.

#[derive(Clone, Copy)]
enum Style {
    Ui,
    UiBold,
    Small,
    SmallBold,
    Title,
}

fn style_fonts(style: Style) -> (&'static font::Font, &'static font::Font, i32) {
    match style {
        Style::Ui => (&font::UI, &arabic_font::AR_UI, arabic_font::AR_UI_DY),
        Style::UiBold => (
            &font::UI_BOLD,
            &arabic_font::AR_UI_BOLD,
            arabic_font::AR_UI_BOLD_DY,
        ),
        Style::Small => (
            &font::SMALL,
            &arabic_font::AR_SMALL,
            arabic_font::AR_SMALL_DY,
        ),
        Style::SmallBold => (
            &font::SMALL_BOLD,
            &arabic_font::AR_SMALL_BOLD,
            arabic_font::AR_SMALL_BOLD_DY,
        ),
        Style::Title => (
            &font::TITLE,
            &arabic_font::AR_TITLE,
            arabic_font::AR_TITLE_DY,
        ),
    }
}

fn arabic_glyph(font: &'static font::Font, cp: u16) -> Option<&'static font::Glyph> {
    arabic_font::CODEPOINTS
        .iter()
        .position(|&c| c == cp)
        .and_then(|i| font.glyphs.get(i))
}

fn visual(s: &str, rtl: bool, out: &mut [u16; 192]) -> usize {
    let mut wide = [0u16; 160];
    let mut n = 0;
    for ch in s.chars() {
        if n >= wide.len() {
            break;
        }
        wide[n] = ch as u32 as u16;
        n += 1;
    }
    arabic::visual_order(&wide[..n], rtl, out)
}

fn text_width(style: Style, s: &str, rtl: bool) -> i32 {
    let (latin, arabic, _) = style_fonts(style);
    let mut out = [0u16; 192];
    let n = visual(s, rtl, &mut out);
    out[..n]
        .iter()
        .map(|&cp| {
            if cp < 128 {
                latin.glyph(cp as u8).map_or(0, |g| g.advance as i32)
            } else {
                arabic_glyph(arabic, cp).map_or(0, |g| g.advance as i32)
            }
        })
        .sum()
}

/// Arabic in a Windows program's own text: shaped and laid out
/// right-to-left by the same code as Flow's interface.
fn rtl_text(s: &str) -> bool { procs::gui_has_arabic(s.as_bytes()) }

/// Longest prefix that fits `width` pixels, whole characters only,
/// for Win32 control text the program sized its own rectangle for.
fn fit_ascii(text: &str, width: i32, bold: bool) -> &str {
    let style = if bold { Style::UiBold } else { Style::Ui };
    let mut s = text;
    while text_width(style, s, rtl_text(s)) > width && !s.is_empty() {
        s = &s[..s.char_indices().last().map(|(i, _)| i).unwrap_or(0)];
    }
    s
}

/// The selected part of one drawn EDIT line, in Flow blue with
/// dark glyphs like a chosen list row; orange stays confirm and
/// progress only.  A selected line ending shows as a short tail, so
/// a whole-line selection does not look like a shorter one.
fn draw_edit_selection(c: &Canvas, text: &str, start: usize, end: usize,
                       sel: (usize, usize), x: i32, y: i32, h: i32, rtl: bool) {
    let (a, b) = (sel.0.max(start), sel.1.min(end));
    if a > b || (a == b && sel.1 <= end) {
        return;
    }
    let mut w = text_width(Style::Ui, &text[a..b], rtl);
    if sel.1 > end {
        w += 7;
    }
    if w <= 0 {
        return;
    }
    // From the line's own edge: an Arabic selection sits where its
    // glyphs are, measured off the right.
    let sx = if rtl {
        x + text_width(Style::Ui, &text[start..end], true)
            - text_width(Style::Ui, &text[start..b], true)
    } else {
        x + text_width(Style::Ui, &text[start..a], false)
    };
    c.rounded_rect(sx - 2, y, w + 4, h, 5, ACCENT, 255);
    draw_text(c, Style::Ui, sx, y + 1, &text[a..b], Color::hex(0x041630), rtl);
}

/// One Win32 menu popup, in win32.rs's own geometry so the row
/// drawn is the row clicked: checked and radio marks, separators,
/// disabled items muted whole, a shortcut after the label's tab
/// on the right, and an arrow on a submenu.  Flow blue throughout;
/// orange stays confirm and progress only.
fn draw_gui_menu_popup(c: &Canvas, ox: i32, oy: i32,
                       rect: (i32, i32, i32, i32),
                       items: &[procs::GuiMenuItem], hot: i32) {
    let (x, y, w, h) = (ox + rect.0, oy + rect.1, rect.2, rect.3);
    c.rounded_rect(x + 4, y + 8, w, h, 14, Color::hex(0x04030e), 150);
    c.rounded_rect(x, y, w, h, 14, Color::hex(0x101c38), 252);
    c.rounded_stroke(x, y, w, h, 14, ACCENT, 200);
    let mut top = y + 6;
    for (i, item) in items.iter().enumerate() {
        let ih = procs::gui_menu_item_h(item);
        if item.flags & 0x0800 != 0 { // MF_SEPARATOR
            c.rect_alpha(x + 16, top + ih / 2, w - 32, 1, WHITE, 60);
            top += ih;
            continue;
        }
        let enabled = item.flags & 0x0003 == 0;
        let lit = hot == i as i32 && enabled;
        if lit {
            c.rounded_rect(x + 5, top, w - 10, ih, 8, ACCENT, 245);
        }
        let ink = if !enabled { MUTED }
            else if lit { Color::hex(0x041630) } else { WHITE };
        if item.flags & 0x0008 != 0 { // MF_CHECKED
            if item.flags & 0x0200 != 0 { // MF_RADIOCHECK
                c.circle(x + 20, top + ih / 2, 5, ink, 255);
            } else {
                c.line(x + 13, top + ih / 2, x + 18, top + ih / 2 + 5, 3, ink, 255);
                c.line(x + 18, top + ih / 2 + 5, x + 27, top + ih / 2 - 6, 3, ink, 255);
            }
        }
        let text = core::str::from_utf8(&item.text[..item.len]).unwrap_or("");
        let (label, shortcut) = match text.split_once('\t') {
            Some((a, b)) => (a, b),
            None => (text, ""),
        };
        let style = if item.flags & 0x1000 != 0 { Style::UiBold } else { Style::Ui };
        let room = w - 76 - text_width(Style::Small, shortcut, false);
        let shown = fit_ascii(label, room, item.flags & 0x1000 != 0);
        let at = if rtl_text(shown) && shortcut.is_empty() {
            x + w - 38 - text_width(style, shown, true)
        } else { x + 38 };
        draw_text(c, style, at, top + 6, shown, ink, rtl_text(shown));
        if !shortcut.is_empty() {
            let sw = text_width(Style::Small, shortcut, false);
            draw_text(c, Style::Small, x + w - 34 - sw, top + 9, shortcut,
                      if lit { ink } else { MUTED }, false);
        }
        if item.flags & 0x0010 != 0 { // MF_POPUP
            let (cx, cy) = (x + w - 18, top + ih / 2);
            c.line(cx - 4, cy - 7, cx + 3, cy, 3, ink, 255);
            c.line(cx + 3, cy, cx - 4, cy + 7, 3, ink, 255);
        }
        top += ih;
    }
}

fn draw_text(
    c: &Canvas,
    style: Style,
    mut x: i32,
    y: i32,
    s: &str,
    color: Color,
    rtl: bool,
) -> i32 {
    let (latin, arabic, dy) = style_fonts(style);
    let mut out = [0u16; 192];
    let n = visual(s, rtl, &mut out);
    for &cp in &out[..n] {
        if cp < 128 {
            if let Some(g) = latin.glyph(cp as u8) {
                x = c.glyph_at(latin, g, x, y, color, 255);
            }
        } else if let Some(g) = arabic_glyph(arabic, cp) {
            x = c.glyph_at(arabic, g, x, y + dy, color, 255);
        }
    }
    x
}

fn label(
    c: &Canvas,
    arabic: bool,
    style: Style,
    x: i32,
    y: i32,
    en: &str,
    ar: &str,
    color: Color,
) -> i32 {
    draw_text(c, style, x, y, if arabic { ar } else { en }, color, arabic)
}

fn label_width(arabic: bool, style: Style, en: &str, ar: &str) -> i32 {
    text_width(style, if arabic { ar } else { en }, arabic)
}

fn app_title(app: usize) -> (&'static str, &'static str) {
    match app {
        SYSTEM => ("Flow Kernel", "نواة Flow"),
        FILES => ("Files", "الملفات"),
        TERMINAL => ("Terminal", "الطرفية"),
        EDITOR => ("Text Editor", "محرر النصوص"),
        CALC => ("Calculator", "الحاسبة"),
        BROWSER => ("Browser", "المتصفح"),
        TASKS_APP => ("Task Manager", "مدير المهام"),
        PHOTOS => ("Photos", "الصور"),
        MUSIC => ("Music", "الموسيقى"),
        CALENDAR => ("Calendar", "التقويم"),
        STORE => ("Store & Backup", "المتجر والنسخ الاحتياطي"),
        ABOUT => ("About Flow OS", "حول Flow OS"),
        VIDEO => ("Video", "الفيديو"),
        _ => ("Settings", "الإعدادات"),
    }
}

fn inside(x: i32, y: i32, rx: i32, ry: i32, rw: i32, rh: i32) -> bool {
    x >= rx && x < rx + rw && y >= ry && y < ry + rh
}

// ---- shared scrolling -----------------------------------------------------------
// One scrollbar shape and one pixel-aware text wrapper for Browser,
// Files, Terminal and the editor, so a long view behaves the same
// everywhere: arrows and PageUp/PageDown, the visible bar's end
// buttons and track, and a USB wheel report when the mouse sends one
// (the PS/2 driver is the standard three-byte packet and has none).

fn max_scroll(total: usize, visible: usize) -> usize {
    total.saturating_sub(visible.max(1))
}

fn scroll_by(scroll: &mut usize, delta: i32, total: usize, visible: usize) {
    *scroll = (*scroll as i64 + delta as i64).clamp(0, max_scroll(total, visible) as i64) as usize;
}

fn scrollbar_thumb(y: i32, h: i32, total: usize, visible: usize, offset: usize) -> (i32, i32) {
    let track = (h - 36).max(12);
    if total <= visible || total == 0 {
        return (y + 18, track);
    }
    let thumb = (track * visible as i32 / total as i32).clamp(18, track);
    let at = offset.min(max_scroll(total, visible)) as i32;
    (
        y + 18 + (track - thumb) * at / max_scroll(total, visible).max(1) as i32,
        thumb,
    )
}

fn draw_scrollbar(c: &Canvas, x: i32, y: i32, h: i32, total: usize, visible: usize, offset: usize) {
    if h < 54 {
        return;
    }
    c.rounded_rect(x, y, 18, h, 9, WHITE, 18);
    // End buttons first, then the thumb over the track between them.
    c.triangle((x + 9, y + 5), (x + 4, y + 13), (x + 14, y + 13), BUTTON, 230);
    c.triangle(
        (x + 9, y + h - 5),
        (x + 4, y + h - 13),
        (x + 14, y + h - 13),
        BUTTON,
        230,
    );
    let (ty, th) = scrollbar_thumb(y, h, total, visible, offset);
    c.rounded_rect(
        x + 4,
        ty,
        10,
        th,
        5,
        if total > visible { ACCENT } else { MUTED },
        220,
    );
}

/// True when the click was on this bar.  The ends step one line or
/// entry; the track pages toward the click.  Dragging the thumb is
/// not claimed: window dragging keeps the one pointer drag state.
fn scrollbar_click(
    x: i32,
    y: i32,
    rx: i32,
    ry: i32,
    h: i32,
    total: usize,
    visible: usize,
    scroll: &mut usize,
) -> bool {
    if !inside(x, y, rx, ry, 18, h) {
        return false;
    }
    let (ty, th) = scrollbar_thumb(ry, h, total, visible, *scroll);
    let page = visible.saturating_sub(1).max(1) as i32;
    if y < ry + 18 {
        scroll_by(scroll, -1, total, visible);
    } else if y >= ry + h - 18 {
        scroll_by(scroll, 1, total, visible);
    } else if y < ty {
        scroll_by(scroll, -page, total, visible);
    } else if y >= ty + th {
        scroll_by(scroll, page, total, visible);
    }
    true
}

fn small_width(bytes: &[u8]) -> i32 {
    if bytes.iter().any(|&b| b >= 0x80) {
        // Arabic page text: shaped width from the same code that
        // draws it.  Invalid UTF-8 never reaches a page buffer.
        return core::str::from_utf8(bytes).map_or(0, |s| text_width(Style::Small, s, true));
    }
    bytes
        .iter()
        .filter_map(|&b| font::SMALL.glyph(b))
        .map(|g| g.advance as i32)
        .sum()
}

/// (start, end, next) for one wrapped line.  Breaks at a space when
/// one fits, inside an over-long word when none does, and keeps the
/// text's own newlines and blank lines.
fn next_wrapped(text: &[u8], start: usize, max_width: i32) -> Option<(usize, usize, usize)> {
    if start >= text.len() {
        return None;
    }
    if text[start] == b'\n' {
        return Some((start, start, start + 1));
    }
    let hard = text[start..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(text.len(), |i| start + i);
    let (mut width, mut last_space, mut i) = (0, None, start);
    while i < hard {
        if text[i] == b' ' {
            last_space = Some(i);
        }
        let step = browser::decode_utf8(&text[i..hard]).map_or(1, |(_, n)| n);
        let w = small_width(&text[i..i + step]).max(1);
        if width + w > max_width && i > start {
            break;
        }
        width += w;
        i += step;
    }
    if i >= hard {
        return Some((start, hard, hard + usize::from(hard < text.len())));
    }
    match last_space.filter(|&s| s > start) {
        Some(s) => {
            let mut next = s + 1;
            while next < hard && text[next] == b' ' {
                next += 1;
            }
            Some((start, s, next))
        }
        None => Some((start, i, i)),
    }
}

fn wrapped_count(text: &[u8], max_width: i32) -> usize {
    let (mut count, mut at) = (0, 0);
    while let Some((_, _, next)) = next_wrapped(text, at, max_width) {
        count += 1;
        at = next;
    }
    count
}

fn wrapped_at(text: &[u8], index: usize, max_width: i32) -> Option<(usize, usize)> {
    let mut at = 0;
    for i in 0..=index {
        let (start, end, next) = next_wrapped(text, at, max_width)?;
        if i == index {
            return Some((start, end));
        }
        at = next;
    }
    None
}

// ---- the browser page's own layout ---------------------------------------------
// browser.rs hands over honest text with its structure marked
// (`# `, `## `, `- `, `> `, `---`); a browser does not show the
// marks.  One line iterator, shared by the drawing and the click,
// gives headings their size, lists their bullet and paragraphs
// their air, within the same bounded text and no CSS anywhere.
// Kinds: 0 body, 1/2/3 headings, 4 list, 5 quote, 6 blank, 7 rule.

fn styled_width(style: Style, bytes: &[u8]) -> i32 {
    if bytes.iter().any(|&b| b >= 0x80) {
        return core::str::from_utf8(bytes).map_or(0, |t| text_width(style, t, true));
    }
    bytes.iter().filter_map(|&b| style_fonts(style).0.glyph(b))
        .map(|g| g.advance as i32).sum()
}

fn browser_line_style(kind: u8) -> Style {
    match kind { 1 => Style::Title, 2 | 3 => Style::UiBold, _ => Style::Ui }
}

fn browser_line_height(kind: u8) -> i32 {
    match kind {
        1 => 60, 2 => 40, 3 => 34, 6 => 12, 7 => 26,
        // A drawn picture's block, in the 32-pixel bucket its
        // marker carries; a skipped picture takes no room at all.
        8..=17 => 32 + (kind as i32 - 8) * 32,
        18 => 0,
        _ => 29,
    }
}

fn css_paint(v: u32) -> Option<Color> {
    (v != 0).then(|| Color((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

/// The innermost styled element covering a byte (the smallest
/// range; inheritance was already settled in browser.rs).
fn style_at(styles: &[browser::StyleSpan], at: usize) -> Option<browser::StyleSpan> {
    styles.iter().filter(|sp| at >= sp.start && at < sp.end)
        .min_by_key(|sp| sp.end - sp.start).copied()
}

/// (start, end, next, kind) for one laid-out browser line; `start`
/// is past any structure mark, so links keep their byte ranges.
fn next_browser_line(text: &[u8], pos: usize, width: i32) -> Option<(usize, usize, usize, u8)> {
    if pos >= text.len() { return None; }
    if text[pos] == b'\n' { return Some((pos, pos, pos + 1, 6)); }
    let ls = text[..pos].iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let hard = text[ls..].iter().position(|&b| b == b'\n').map_or(text.len(), |i| ls + i);
    let logical = &text[ls..hard];
    let (marker, kind) = if logical.starts_with(b"### ") { (4, 3) }
        else if logical.starts_with(b"## ") { (3, 2) }
        else if logical.starts_with(b"# ") { (2, 1) }
        else if logical.starts_with(b"- ") { (2, 4) }
        else if logical.starts_with(b"> ") { (2, 5) }
        else if logical == b"---" { (0, 7) }
        else { (0, 0) };
    if kind == 7 {
        return Some((ls, hard, hard + usize::from(hard < text.len()), 7));
    }
    if logical.len() == 4 && logical[0] == 1 && logical[1] == b'I' {
        let kind = match logical[3] { b'0'..=b'9' => 8 + logical[3] - b'0', _ => 18 };
        return Some((ls, hard, hard + usize::from(hard < text.len()), kind));
    }
    let start = pos.max(ls + marker).min(hard);
    let style = browser_line_style(kind);
    let room = (width - if matches!(kind, 4 | 5) { 30 } else { 0 }).max(60);
    let (mut w, mut last_space, mut i) = (0, None, start);
    while i < hard {
        if text[i] == b' ' { last_space = Some(i); }
        let step = browser::decode_utf8(&text[i..hard]).map_or(1, |(_, n)| n);
        let cw = styled_width(style, &text[i..i + step]).max(1);
        if w + cw > room && i > start { break; }
        w += cw; i += step;
    }
    if i >= hard {
        return Some((start, hard, hard + usize::from(hard < text.len()), kind));
    }
    match last_space.filter(|&x| x > start) {
        Some(x) => {
            let mut next = x + 1;
            while next < hard && text[next] == b' ' { next += 1; }
            Some((start, x, next, kind))
        }
        None => Some((start, i, i, kind)),
    }
}

/// One printable key in the layout in force, as UTF-8: the Arabic
/// letter (or pair) that key carries, or the ASCII byte itself.
fn typed_key(kb_arabic: bool, key: u8) -> ([u8; 8], usize) {
    let mut bytes = [0u8; 8];
    let mut n = 0;
    match kb_arabic.then(|| arabic::keyboard(key)).flatten() {
        Some((first, second)) => {
            for cp in [first, second] {
                if let Some(ch) = (cp != 0).then(|| char::from_u32(cp as u32)).flatten() {
                    n += ch.encode_utf8(&mut bytes[n..]).len();
                }
            }
        }
        None => {
            bytes[0] = key;
            n = 1;
        }
    }
    (bytes, n)
}

fn contains_ignore_case(text: &[u8], needle: &[u8]) -> bool {
    needle.is_empty()
        || text
            .windows(needle.len())
            .any(|w| w.eq_ignore_ascii_case(needle))
}

fn append_bytes(out: &mut [u8], len: &mut usize, bytes: &[u8]) {
    for &b in bytes {
        if *len < out.len() {
            out[*len] = b;
            *len += 1;
        }
    }
}

fn append_num(out: &mut [u8], len: &mut usize, value: u64) {
    let mut b = Buf::new();
    b.n(value);
    append_bytes(out, len, b.as_str().as_bytes());
}

/// Storage has one DMA buffer and the read_file syscall runs
/// with interrupts off, so desktop disk work does the same: a short,
/// bounded poll that the scheduler cannot interleave with another
/// disk command.  Only called after interrupts are on.
fn disk<T>(f: impl FnOnce() -> T) -> T {
    locked(f)
}

/// The Win32 window state is written by a syscall with interrupts
/// off; desktop snapshots and input take the same short lock.
fn locked<T>(f: impl FnOnce() -> T) -> T {
    unsafe { asm!("cli", options(nomem, nostack)) };
    let result = f();
    unsafe { asm!("sti", options(nomem, nostack)) };
    result
}

// ---- the Flow shell's disk doors ----------------------------------------------
// shell.rs knows no storage types; these four are the whole of its
// reach, each under the same disk lock as the rest of the desktop,
// so a pipeline reads through the doors that hide the account
// verifier and writes only through the guarded FLOWDATA writer.

fn shell_list(path: &[u8], out: &mut [shell::FileEntry; 32]) -> (usize, bool) {
    let mut entries = [NO_FILE; 32];
    let (count, truncated) = disk(|| storage::list_dir_limited(path, &mut entries));
    for (slot, entry) in out.iter_mut().zip(&entries[..count]) {
        *slot = shell::FileEntry {
            name: entry.name,
            name_len: entry.name_len,
            size: entry.size,
            directory: entry.directory,
        };
    }
    (count, truncated)
}

fn shell_info(path: &[u8]) -> Option<(bool, u32)> {
    disk(|| storage::path_info(path))
}

fn shell_read(path: &[u8], out: &mut [u8]) -> Option<usize> {
    disk(|| storage::read_file(path, out))
}

fn shell_write(path: &[u8], data: &[u8]) -> Result<(), &'static str> {
    disk(|| storage::write_file(path, data))
}

const SHELL_IO: shell::Io = shell::Io {
    list: shell_list,
    info: shell_info,
    read: shell_read,
    write: shell_write,
};

fn push_ip(b: &mut Buf, ip: [u8; 4]) {
    for (i, octet) in ip.iter().enumerate() {
        if i > 0 {
            b.s(".");
        }
        b.n(*octet as u64);
    }
}

fn push_mac(b: &mut Buf, mac: [u8; 6]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for (i, octet) in mac.iter().enumerate() {
        if i > 0 {
            b.s(":");
        }
        let pair = [HEX[(*octet >> 4) as usize], HEX[(*octet & 15) as usize]];
        b.s(core::str::from_utf8(&pair).unwrap_or("??"));
    }
}

fn parse_ip(text: &[u8]) -> Option<[u8; 4]> {
    let mut ip = [0u8; 4];
    let mut parts = text.split(|&b| b == b'.');
    for octet in &mut ip {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 3 {
            return None;
        }
        let mut value = 0u16;
        for &digit in part {
            if !digit.is_ascii_digit() {
                return None;
            }
            value = value * 10 + (digit - b'0') as u16;
        }
        *octet = u8::try_from(value).ok()?;
    }
    parts.next().is_none().then_some(ip)
}

#[derive(Clone, Copy)]
struct Window {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    open: bool,
    /// The exact normal rectangle while `placement` is maximised
    /// or snapped; `None` in the normal placement itself.
    saved: Option<(i32, i32, i32, i32)>,
    /// PLACE_* from main.rs, shared with the program window.
    placement: u8,
    /// Closed by Win+M and not touched since, so Shift+Win+M
    /// restores exactly this set and no manually closed window.
    minimized_by_win_m: bool,
    /// Minimised, not closed: still an open window for Win+Tab
    /// and the Dock.  `open` alone used to carry both meanings.
    minimized: bool,
    /// The virtual desktop this window belongs to (0-based, at
    /// most VDESK_MAX of them).  Hidden by its desktop is not
    /// minimised: `open`/`minimized` keep their own meanings and
    /// only the current desktop's windows are drawn or touched.
    desktop: u8,
}

/// Virtual desktops, Windows' own shape: at most four, one at
/// boot, Win+Ctrl+D creates and moves, Win+Ctrl+Left/Right move
/// without wrapping, Win+Ctrl+F4 closes the current one into
/// the desktop on its left.
const VDESK_MAX: u8 = 4;

/// One bounded desktop notification, in memory only.  The text is
/// Latin, like the Terminal that can raise one; nothing is saved to
/// disk, and the oldest of eight is dropped, never queued forever.
#[derive(Clone, Copy)]
struct Notification {
    text: [u8; 96],
    len: usize,
    tick: u64,
    /// 0 information, 1 done, 2 warning.
    kind: u8,
}

const NO_NOTIFICATION: Notification = Notification {
    text: [0; 96],
    len: 0,
    tick: 0,
    kind: 0,
};

const LINES: usize = 64;
const COLS: usize = 92;

/// One Files pane as a tab remembers it: its folder, its search and
/// its sorting.  The listing itself is read off the disk whenever a
/// tab is shown, so no tab can present a folder as it used to be.
#[derive(Clone, Copy)]
struct PaneMeta {
    /// 0 = C: (FLOWDATA), 1 = D: (NTFS, read-only), 2 = USB FAT (read-only).
    drive: u8,
    /// Folder under the drive root, no drive letter: empty is the
    /// root.  192 bytes hold a real NTFS path of Arabic folders;
    /// a deeper one is refused in words, never silently cut.
    path: [u8; 192],
    path_len: usize,
    query: [u8; 24],
    query_len: usize,
    /// 0 name, 1 size, 2 type; folders first either way.
    sort: u8,
    desc: bool,
    /// First row of the shown page (pages hold 128 rows) and the
    /// folder's exact matching total, so a huge folder pages
    /// without ever being held whole.  Selection and marks are
    /// page-local and clear when the page changes.
    page_start: usize,
    total: usize,
    /// FLOWDATA change generation this pane last read (C: only;
    /// NTFS cannot change inside Flow, so D: needs no watcher).
    seen_change: u64,
}

/// One Files row as shown, wider than storage::FileInfo on
/// purpose: an NTFS name is up to 128 UTF-8 bytes and its size is
/// a u64, and neither may be cut down to FAT's 40/u32 shape and
/// then presented as openable.  `truncated` marks a name the
/// NTFS reader itself had to cut; such a row is listed and
/// named, but never opened, copied or previewed by that name.
#[derive(Clone, Copy)]
struct FxEntry {
    name: [u8; 128],
    name_len: usize,
    size: u64,
    directory: bool,
    truncated: bool,
}

const NO_FX_ENTRY: FxEntry = FxEntry {
    name: [0; 128],
    name_len: 0,
    size: 0,
    directory: false,
    truncated: false,
};

#[derive(Clone, Copy)]
struct FilesTab {
    panes: [PaneMeta; 2],
    active: usize,
}

const FX_TABS: usize = 4;
const ROOT_PANE: PaneMeta = PaneMeta {
    drive: 0,
    path: [0; 192],
    path_len: 0,
    query: [0; 24],
    query_len: 0,
    sort: 0,
    desc: false,
    page_start: 0,
    total: 0,
    seen_change: 0,
};

const fn documents_pane() -> PaneMeta {
    let mut pane = ROOT_PANE;
    let name = b"DOCUMENTS";
    let mut i = 0;
    while i < name.len() {
        pane.path[i] = name[i];
        i += 1;
    }
    pane.path_len = name.len();
    pane
}

/// One browser tab, whole: its address and cursor, the page on it
/// (text, links, title, form and typed query), its own ten-page
/// history, scroll, status and RAM receipt.  Switching tabs only
/// changes an index, so nothing is refetched or lost; four fixed
/// tabs are the announced light limit, and the session cookie jar
/// and extensions are the browser's, shared as a browser's are.
#[derive(Clone, Copy)]
struct BrowserTab {
    url: [u8; browser::MAX_URL],
    url_len: usize,
    cursor: usize,
    title: [u8; 96],
    title_len: usize,
    status: [u8; 192],
    status_len: usize,
    text: [u8; browser::TEXT_LIMIT],
    text_len: usize,
    links: [browser::Link; browser::MAX_LINKS],
    link_count: usize,
    /// Canonical addresses actually loaded, oldest first, at most
    /// ten; `history_at` is the page on screen.  Memory only:
    /// nothing about where the browser has been is written to disk.
    history: [[u8; browser::MAX_URL]; 10],
    history_lens: [usize; 10],
    history_count: usize,
    history_at: usize,
    scroll: usize,
    receipt_reply: usize,
    receipt_before: usize,
    receipt: browser::ExtensionStats,
    /// The page's one usable GET search form and its typed query
    /// (logical UTF-8, Arabic included).
    form: Option<browser::Form>,
    query: [u8; 96],
    query_len: usize,
    form_focus: bool,
    /// The tab is showing Flow's own start page (drawn, not a
    /// fetched page and not text pretending to be one), and
    /// whether its central address field holds the keyboard
    /// rather than the toolbar's.  Both share the one address
    /// buffer, so nothing typed is ever in two places.
    home: bool,
    home_focus: bool,
    /// Candidate -> kept picture slot (255 = skipped), and the
    /// kept pictures' drawn sizes.  Pixels live in BR_PIXELS.
    img_slot: [u8; browser::MAX_IMAGE_CANDIDATES],
    img_w: [u16; browser::MAX_IMAGES],
    img_h: [u16; browser::MAX_IMAGES],
    find_open: bool,
    find: [u8; 64],
    find_len: usize,
    find_at: usize,
    find_count: usize,
    find_index: usize,
    /// The page's bounded CSS: styled ranges, its own background
    /// and how many simple rules were really read.
    styles: [browser::StyleSpan; browser::MAX_STYLE_SPANS],
    style_count: usize,
    page_bg: u32,
    css_rules: usize,
}

const BR_TABS: usize = 4;
const NO_TAB: BrowserTab = BrowserTab {
    url: [0; browser::MAX_URL], url_len: 0, cursor: 0,
    title: [0; 96], title_len: 0,
    status: [0; 192], status_len: 0,
    text: [0; browser::TEXT_LIMIT], text_len: 0,
    links: [browser::NO_LINK; browser::MAX_LINKS], link_count: 0,
    history: [[0; browser::MAX_URL]; 10], history_lens: [0; 10],
    history_count: 0, history_at: 0, scroll: 0,
    receipt_reply: 0, receipt_before: 0,
    receipt: browser::ExtensionStats { active: 0, removed_bytes: 0, removed_lines: 0, removed_links: 0 },
    form: None, query: [0; 96], query_len: 0, form_focus: false,
    home: false, home_focus: false,
    img_slot: [255; browser::MAX_IMAGE_CANDIDATES],
    img_w: [0; browser::MAX_IMAGES], img_h: [0; browser::MAX_IMAGES],
    find_open: false, find: [0; 64], find_len: 0, find_at: usize::MAX,
    find_count: 0, find_index: 0,
    styles: [browser::NO_STYLE; browser::MAX_STYLE_SPANS],
    style_count: 0, page_bg: 0, css_rules: 0,
};

/// The browser's large fixed buffers, static because the desktop
/// lives on the kernel stack: one fetch reply and its gzip output,
/// one PNG's scanlines, and two drawn pictures for each of the four
/// tabs.  Only the desktop task touches them, one fetch at a time.
static mut BR_RAW: [u8; browser::RESPONSE_LIMIT] = [0; browser::RESPONSE_LIMIT];
static mut BR_DECODED: [u8; browser::DECODED_LIMIT] = [0; browser::DECODED_LIMIT];
static mut BR_PNG: [u8; browser::PNG_SCRATCH] = [0; browser::PNG_SCRATCH];
static mut BR_PIXELS: [[[u8; browser::IMAGE_WIDTH * browser::IMAGE_HEIGHT * 3];
    browser::MAX_IMAGES]; 4] =
    [[[0; browser::IMAGE_WIDTH * browser::IMAGE_HEIGHT * 3]; browser::MAX_IMAGES]; 4];
fn br_pixels() -> &'static mut [[[u8; browser::IMAGE_WIDTH * browser::IMAGE_HEIGHT * 3];
    browser::MAX_IMAGES]; 4] { unsafe { &mut *ptr::addr_of_mut!(BR_PIXELS) } }

/// The text editor's undo timeline, static for the same reason as
/// the browser buffers: thirty-two steps of whole 8 KiB states
/// (text, cursor, selection, and the revision that says whether
/// that exact text is the one on disk) must not live on the kernel
/// stack inside Desktop.  RAM only, wiped whenever another file
/// opens, and only the desktop task touches it.  The rules are the
/// Windows EDIT's (win32.rs): a run of letters is one step with its
/// trailing space, a run of Backspaces or Deletes is one, a paste,
/// cut or Enter is always its own, a new edit after an undo drops
/// the redo side, and saving breaks a run so undo can land exactly
/// on the saved text and know it.
const EDITOR_UNDO_STEPS: usize = 32;
#[derive(Clone, Copy)]
struct EditorState {
    text: [u8; 8192],
    len: usize,
    cursor: usize,
    anchor: usize,
    revision: u64,
}
const NO_EDITOR_STATE: EditorState =
    EditorState { text: [0; 8192], len: 0, cursor: 0, anchor: 0, revision: 0 };
#[derive(Clone, Copy)]
struct EditorHistory {
    states: [EditorState; EDITOR_UNDO_STEPS + 1],
    count: usize,
    pos: usize,
    group_kind: u8,
    group_cursor: usize,
    group_keys: usize,
    /// Revisions only ever grow, across files too, so a state can
    /// never be mistaken for the saved one by a reused number.
    next_revision: u64,
}
static mut EDITOR_HISTORY: EditorHistory = EditorHistory {
    states: [NO_EDITOR_STATE; EDITOR_UNDO_STEPS + 1],
    count: 0, pos: 0, group_kind: 0, group_cursor: 0, group_keys: 0,
    next_revision: 1,
};
fn editor_history() -> &'static mut EditorHistory {
    unsafe { &mut *ptr::addr_of_mut!(EDITOR_HISTORY) }
}

pub struct Desktop {
    width: i32,
    height: i32,
    cursor_x: i32,
    cursor_y: i32,
    buttons: u8,
    /// Ctrl/Shift carried by the mouse event being handled now.
    click_modifiers: u8,
    /// The system language: the whole interface.  Settings, the
    /// `lang` command and the installer change it; F2 never does.
    arabic: bool,
    /// The keyboard layout only: F2, the menu pill and the quick
    /// menu.  Arabic here types Arabic in the editor and leaves
    /// every label exactly as the system language left it.
    kb_arabic: bool,
    /// 0 general, 1 display, 2 network, 3 drivers, 4 wireless,
    /// 5 updates, 6 account.
    settings_page: u8,
    windows: [Window; APPS],
    /// Back to front; the last open one has the keyboard.
    order: [usize; APPS],
    drag: Option<(usize, i32, i32)>,
    /// How many virtual desktops exist and which one is showing.
    vdesk_count: u8,
    vdesk_current: u8,
    /// The virtual desktop each running Windows program was
    /// launched on; it keeps running, hidden, on the others.
    /// Two programs at once, one slot each (procs::PE_SLOTS).
    gui_desktop: [u8; procs::PE_SLOTS],
    /// Which program had the keyboard on each desktop, so
    /// coming back hands it to the same window.
    vdesk_gui_focus: [Option<usize>; VDESK_MAX as usize],
    /// The program with the keyboard, when one has it.  Program
    /// windows draw above Flow windows (the backdrop cache under
    /// them is what keeps typing fast), in `gui_order` back to
    /// front; the focused one is frontmost of the two.
    gui_focus: Option<usize>,
    gui_order: [usize; procs::PE_SLOTS],
    gui_was_visible: [bool; procs::PE_SLOTS],
    gui_generation: [u64; procs::PE_SLOTS],
    gui_only: bool,
    /// The key just handled went to the program window alone.
    key_was_gui: bool,
    cursor_only: bool,
    gui_drag: Option<(usize, i32, i32)>,
    /// A live program-window edge drag: the program, edge mask
    /// (1 left, 2 right, 4 top, 8 bottom), where the pointer
    /// went down, and the rectangle it went down on.
    gui_resize: Option<(usize, u8, i32, i32, i32, i32, i32, i32)>,
    /// The program the pointer is hovering, the one a left
    /// press landed in, and the one holding a right/middle
    /// press: each event goes to the program it started in,
    /// never to the other one by accident.
    gui_hover_slot: Option<usize>,
    gui_press_slot: Option<usize>,
    gui_button_slot: Option<usize>,
    // Files (desktop_files.rs): up to four tabs of two panes, the
    // shown tab's listings read off the disk, and one Space preview.
    fx_tabs: [FilesTab; FX_TABS],
    fx_tab_count: usize,
    fx_tab: usize,
    fx_entries: [[FxEntry; storage::MAX_LISTED]; 2],
    fx_counts: [usize; 2],
    fx_selected_at: [Option<usize>; 2],
    /// Every marked row of each pane, one bit per listing index
    /// (a listing holds at most 128), and the row a Shift range
    /// grows from.  The primary selection above is the last row
    /// touched and is marked whenever anything is.
    fx_marked: [u128; 2],
    fx_anchor: [Option<usize>; 2],
    fx_scroll: [usize; 2],
    fx_search_focus: bool,
    fx_preview_open: bool,
    fx_preview_name: [u8; 128],
    fx_preview_name_len: usize,
    fx_preview_size: u64,
    fx_preview_dir: bool,
    /// Drive the previewed row lives on (0 C:, 1 D:, 2 USB; D:/USB read-only).
    fx_preview_drive: u8,
    fx_preview_note: &'static str,
    /// Verified PDF page count; zero means the preview is not navigable.
    fx_pdf_count: usize,
    fx_pdf_at: usize,
    fx_pdf_image_dims: (usize, usize),
    fx_pdf_fit_width: bool,
    /// (pane, entry, tick) of the last row click, for a real
    /// double click; a single click only selects.
    fx_last_click: Option<(usize, usize, u64)>,
    preview: [u8; 4096],
    preview_len: usize,
    preview_scroll: usize,
    /// The trash as last read off the disk (desktop_files.rs), so
    /// drawing the button's count never touches the disk, and the
    /// one open question inside it: 0 none, 1 delete the chosen
    /// item for good, 2 empty everything.
    fx_trash_open: bool,
    fx_trash: [storage::TrashItem; storage::MAX_TRASH],
    fx_trash_count: usize,
    fx_trash_at: usize,
    fx_trash_scroll: usize,
    fx_trash_confirm: u8,
    fx_trash_status: &'static str,
    /// The file clipboard (desktop_files.rs): one folder's marked
    /// rows as they were listed, copy or cut, memory only and gone
    /// at reboot.  It is deliberately not the text clipboard a
    /// Windows program and the editor share, so copying files
    /// never loses copied text, or the other way round; the rows
    /// are proved against the disk again before a paste writes.
    fx_clip_source: [u8; 192],
    fx_clip_source_len: usize,
    /// Drive the clipboard rows live on; a cut from D: is refused
    /// at Ctrl+X, so a D: clipboard is always a copy.
    fx_clip_drive: u8,
    fx_clip: [FxEntry; storage::MAX_LISTED],
    fx_clip_count: usize,
    fx_clip_cut: bool,
    fx_clip_file_seq: u32,
    /// A row press that may become a drag (desktop_files.rs):
    /// pane, entry, where the button went down, whether it really
    /// moved, the modifiers at the press, and whether the row was
    /// already marked.  The click a plain or Ctrl press means is
    /// settled on release, so the whole selection can be dragged.
    fx_drag: Option<(usize, usize, i32, i32, bool, u8, bool)>,
    /// OLE drag and drop (desktop_files.rs): the Files folder a
    /// program drag is over, the Files sources waiting on a
    /// program's Drop answer, and whether beginning that drag
    /// already failed once for this press.
    ole_dest: Option<([u8; 384], usize)>,
    ole_pending: Option<([[u8; 64]; 16], [usize; 16], usize)>,
    ole_begin_failed: bool,
    // Terminal
    lines: [[u8; COLS]; LINES],
    line_lens: [usize; LINES],
    line_count: usize,
    /// 128 bytes, so a real pipeline fits on one line; the prompt
    /// shows the tail when the window is narrower than the line.
    input: [u8; 128],
    input_len: usize,
    /// The Flow shell's variables: one Terminal session, memory
    /// only, gone at reboot (shell.rs).
    shell: shell::Session,
    /// Lines back from the newest Terminal line; new output is 0.
    term_back: usize,
    menu_open: Option<u8>,
    /// Win+V clipboard history panel: text, files and pictures,
    /// RAM only
    /// (win32.rs keeps the entries); `clip_at` is the chosen row.
    clip_open: bool,
    /// Row chosen among the rows the search shows, not the
    /// history itself; `clip_matches` maps it back.
    clip_at: usize,
    clip_query: [u8; 64],
    clip_query_len: usize,
    clip_matches: [usize; 8],
    clip_match_count: usize,
    search_open: bool,
    /// Win+Tab Task View: the current desktop's open windows,
    /// the desktops along the bottom, and the card chosen.
    task_open: bool,
    task_at: usize,
    /// Snap Assist / Snap Layouts, Windows' own two panels:
    /// mode 0 offers another window for the empty zone a snap
    /// just left, mode 1 offers zones for the active window
    /// (Win+Z, or a hover on its maximise button).  The source
    /// is -1/-2 for a running program slot or a Flow app index; the
    /// panel anchor is fixed when it opens so the card drawn is
    /// the card clicked even if a window moves behind it.
    snap_open: bool,
    snap_mode: u8,
    snap_at: usize,
    snap_source: i8,
    snap_target: u8,
    snap_x: i32,
    snap_y: i32,
    snap_from_hover: bool,
    snap_refused: bool,
    /// Maximise-button hover: which window (-3 none, -1/-2 a
    /// program slot, else a Flow app) and since which tick, so the
    /// layouts open after a real hover, never on a pass over.
    snap_hover: i8,
    snap_hover_since: u64,
    search_query: [u8; 64],
    search_query_len: usize,
    search_entries: [storage::FileInfo; storage::MAX_LISTED],
    search_entry_count: usize,
    // Browser: four whole tabs (BrowserTab), the shared session
    // cookie jar and extensions, and one fetch at a time.
    br_tabs: [BrowserTab; BR_TABS],
    br_tab_count: usize,
    br_tab: usize,
    /// Set by Enter/Go, a link or a history button and fetched at
    /// the next update, after the loading state has had its one
    /// frame on screen.  `br_nav` says what a loaded page does to
    /// the history: 0 a new page, 1 back, 2 forward, 3 reload.
    br_pending: bool,
    br_nav: u8,
    br_post: [u8; 768],
    br_post_len: usize,
    /// Flow extensions (browser.rs): at most four fixed slots read
    /// once at boot from FLOWEXT, and the refusals named.  No
    /// extension allocates, runs code or grows any of this; the
    /// slots are the whole of its memory.
    br_exts: [browser::Extension; browser::MAX_EXTENSIONS],
    br_ext_count: usize,
    br_ext_refusals: [[u8; 112]; 4],
    br_ext_refusal_lens: [usize; 4],
    br_ext_refusal_count: usize,
    br_ext_open: bool,
    /// The toolbar menu (the three lines at its end): real actions
    /// only, drawn over the page and closed by any click elsewhere.
    br_menu_open: bool,
    /// Session cookies: memory only, gone at reboot, values never
    /// logged, shared by the tabs as one browser's jar.
    br_cookies: [browser::Cookie; browser::MAX_COOKIES],
    br_cookie_count: usize,
    exe_pending: [bool; procs::PE_SLOTS],
    /// 0 none, 1 shutdown, 2 reboot: asked, never yet done.  Only a
    /// following `yes` runs it; `cancel` or any other command drops it.
    pending_power: u8,
    /// A proved installer plan, what it is waiting for (0 the
    /// language choice, then exact phrase 1 or 2), and the chosen
    /// installed-system language.  Any other line drops it unwritten.
    pending_install: Option<(storage::InstallPlan, u8, bool)>,
    wallpaper_i: u8,
    wallpaper_dirty: bool,
    confirm_delete: bool,
    rename_open: bool,
    rename_name: [u8; 128],
    rename_len: usize,
    files_status: &'static str,
    settings_status: &'static str,
    // Editor
    ed_path: [u8; 64],
    ed_path_len: usize,
    ed: [u8; 8192],
    ed_len: usize,
    ed_cursor: usize,
    /// The other end of the editor selection, a character
    /// boundary like the cursor.
    ed_anchor: usize,
    ed_scroll: usize,
    ed_dirty: bool,
    /// Which exact text this is, and which one the disk has:
    /// dirty is the two differing, so undoing back onto the saved
    /// text is clean and undoing past a save is not.
    ed_revision: u64,
    ed_saved_revision: u64,
    ed_blocked: bool,
    ed_name_edit: bool,
    ed_status: &'static str,
    // Calculator
    calc_display: [u8; 24],
    calc_len: usize,
    calc_acc: Option<i64>,
    calc_op: Option<u8>,
    calc_fresh: bool,
    calc_error: bool,
    // The optional local account and the lock screen.  Password
    // buffers hold Latin ASCII only, are drawn as dots, and are
    // wiped after every use; the verifier on disk is account.rs's.
    account: Option<account::Account>,
    /// A FLOWACCT.DAT exists but did not parse: fail closed.
    account_invalid: bool,
    crypto_ok: bool,
    locked_screen: bool,
    /// Files and the editor are first read only once unlocked.
    session_started: bool,
    /// No account: username, password, confirm.  With one: current,
    /// new, confirm.
    acct_fields: [[u8; account::MAX_PASSWORD]; 3],
    acct_lens: [usize; 3],
    acct_focus: usize,
    /// 0 none, 1 created, 2 mismatch, 3 too short, 4 bad username,
    /// 5 wrong current, 6 changed, 7 removed, 8 disk error,
    /// 9 invalid file, 10 confirm removal, 11 self-test failed.
    acct_status: u8,
    acct_disk_error: &'static str,
    remove_armed: bool,
    lock_password: [u8; account::MAX_PASSWORD],
    lock_len: usize,
    lock_attempts: u32,
    /// PIT tick the next guess may be typed at; attempts are in
    /// memory only, so a reboot resets the delay (the KDF does not).
    lock_until: u64,
    /// 0 none, 1 wrong password, 2 password accepted (the green
    /// check is showing on the profile before the desktop appears).
    lock_status: u8,
    /// Tick the accepted check finishes and the desktop really opens.
    lock_success_until: u64,
    /// Last animation slice drawn, so the lock clock and countdown
    /// without repainting on every PIT tick.
    lock_frame: u64,
    // Photos: FLOWDATA root BMPs, one whole file in a static
    // buffer (never this stack), checked by media.rs before a
    // pixel is drawn.  Music: root WAVs through audio::play_file
    // itself.  Calendar: the RTC's month and FLOWCAL.TXT.
    photo_entries: [storage::FileInfo; 16],
    photo_count: usize,
    photo_at: usize,
    /// 0 nothing, 1 BMP (pixels stay in the file buffer), 2 PNG and
    /// 3 JPEG (decoded whole into PHOTO_PIXELS by browser.rs).
    photo_kind: u8,
    photo: Option<media::Bmp>,
    /// The picture's own size, whichever format it is.
    photo_dims: (u32, u32),
    /// 10 ms ticks the read and decode really took, shown plainly.
    photo_ms: u64,
    /// Thumbnails of the pictures opened this session (36x24 at
    /// most, in PHOTO_THUMBS): made when a picture is opened, so
    /// opening Photos never decodes sixteen files to show a list.
    thumb_valid: [bool; 16],
    thumb_dims: [(u8, u8); 16],
    photo_len: usize,
    /// 0 fit the window, then 100, 200 and 400 percent.
    photo_zoom: u8,
    photo_pan: (i32, i32),
    photo_status: &'static str,
    music_entries: [storage::FileInfo; 16],
    music_count: usize,
    music_at: usize,
    /// Set by Play and run at the next update, after the playing
    /// state has had its one frame: the polling driver blocks this
    /// task for the sound's whole length, so there is no Stop.
    music_pending: bool,
    music_status: &'static str,
    /// Frames, rate, channels and ticks of the last sound that
    /// really played, from the driver's own report.
    music_played: Option<(u64, u32, u16, u64)>,
    // Video: root AVI/MP4 list plus the one open file (from the list,
    // Files, search or the Terminal), parsed whole by video.rs into
    // the static index below.  Position is a clock, not a frame
    // counter: anchor tick + anchor position, so a slow frame skips
    // ahead instead of slowing the film down.
    video_entries: [storage::FileInfo; 16],
    video_count: usize,
    video_at: usize,
    video_path: [u8; 96],
    video_path_len: usize,
    video_info: Option<video::Info>,
    video_len: usize,
    video_playing: bool,
    video_pos_ms: u64,
    video_anchor_tick: u64,
    video_anchor_ms: u64,
    video_frame: usize,
    video_decoded: Option<usize>,
    video_avc: bool,
    video_worker: bool,
    video_worker_tick: u64,
    video_dims: (u32, u32),
    video_full: bool,
    video_audio_on: bool,
    video_status: &'static str,
    video_note: [u8; 192],
    video_note_len: usize,
    video_last_drawn_ms: u64,
    /// 0 until the calendar is first opened and the RTC read.
    cal_year: u16,
    cal_month: u8,
    cal_day: u8,
    cal_events: [media::Event; media::MAX_EVENTS],
    cal_count: usize,
    cal_input: [u8; media::MAX_EVENT_TEXT],
    cal_input_len: usize,
    /// FLOWCAL.TXT exists but did not parse: shown, never replaced.
    cal_blocked: bool,
    cal_status: &'static str,
    // The local Store and Backup (vault.rs): catalogue states read
    // off the disk, and the newest parseable backup manifest.
    // 0 the Store tab, 1 Backup.
    store_tab: u8,
    /// Per package: 0 installed, 1 available, 2 conflict,
    /// 3 package missing, 4 package damaged.
    store_states: [u8; 6],
    store_remove_armed: Option<usize>,
    /// (slot, manifest) of the newest backup, when one parses.
    bak: Option<(u8, vault::Manifest)>,
    bak_skipped: usize,
    restore_armed: bool,
    restore_changed: usize,
    /// One technical status line for both tabs, Latin like the
    /// other disk statuses; the labels around it are bilingual.
    vault_status: [u8; 176],
    vault_status_len: usize,
    /// Win+D's hidden set per virtual desktop, so the second
    /// press on that desktop brings back exactly what the first
    /// one hid there and nothing it did not.
    show_desktop_saved: [Option<[bool; APPS]>; VDESK_MAX as usize],
    /// Win+D also minimised these program windows, so its
    /// second press restores those too -- and only those.
    show_desktop_gui: [[bool; procs::PE_SLOTS]; VDESK_MAX as usize],
    /// Who had the keyboard when Win+M minimised everything, so
    /// Shift+Win+M hands it back to the same window.  The marks
    /// themselves live on each Window (and in win32.rs for the
    /// program), so a window restored or closed by hand drops
    /// out of the set on its own.
    minimize_all_front: [Option<usize>; VDESK_MAX as usize],
    minimize_all_gui_focus: [Option<usize>; VDESK_MAX as usize],
    /// PrintScreen or Win+Shift+S, by name, waiting for the frame
    /// it was pressed on to be drawn and presented.
    screenshot_pending: Option<&'static [u8]>,
    /// Win+Shift+S region snip: armed, and the drag's first corner
    /// once the button is down.  The region itself is only queued
    /// on release, after the overlay is gone, so the captured
    /// frame is the clean desktop and never the selection chrome.
    snip_active: bool,
    snip_start: Option<(i32, i32)>,
    screenshot_region: Option<(i32, i32, i32, i32)>,
    /// Bounded, explicit desktop-only recording. Pixels live in one
    /// supervisor-owned static buffer, never on the desktop stack.
    record_active: bool,
    record_started_tick: u64,
    record_next_tick: u64,
    record_frames: usize,
    record_limit: usize,
    /// The open delete confirmation is Shift+Delete's permanent
    /// one, and says so in as many words.
    permanent_delete: bool,
    notifications: [Notification; 8],
    notification_count: usize,
    /// PIT tick the newest toast stops being drawn at; a click on
    /// it dismisses it sooner.  The list itself stays.
    toast_until: u64,
}

const NO_FILE: storage::FileInfo = storage::NO_FILE;

// Only the desktop task can access this buffer. Captured data is
// cleared after saving or cancelling, including a privacy cancellation.
// Neither a Win32 syscall nor any media playback worker can reach it.
static mut RECORD_BUFFER: [u8; screen_record::CAPACITY] = [0; screen_record::CAPACITY];

impl Desktop {
    pub fn new(width: i32, height: i32) -> Self {
        let mut d = Desktop {
            width,
            height,
            cursor_x: width / 2,
            cursor_y: height / 2,
            buttons: 0,
            click_modifiers: 0,
            arabic: false,
            kb_arabic: false,
            settings_page: 0,
            windows: [
                Window {
                    x: 48,
                    y: 72,
                    w: 540,
                    h: 526,
                    open: true,
                    saved: None,
                    placement: PLACE_NORMAL,
                    minimized_by_win_m: false,
                    minimized: false,
                    desktop: 0,
                },
                Window {
                    // Files: tabs and two real panes need the width.
                    x: width - 880.min(width - 48) - 28,
                    y: 52,
                    w: 880.min(width - 48),
                    h: 630.min(height - 150),
                    open: true,
                    saved: None,
                    placement: PLACE_NORMAL,
                    minimized_by_win_m: false,
                    minimized: false,
                    desktop: 0,
                },
                Window {
                    x: (width - 700) / 2,
                    y: height - 470,
                    w: 700,
                    h: 356,
                    open: false,
                    saved: None,
                    placement: PLACE_NORMAL,
                    minimized_by_win_m: false,
                    minimized: false,
                    desktop: 0,
                },
                Window {
                    x: 150,
                    y: 84,
                    w: 640,
                    h: 510,
                    open: false,
                    saved: None,
                    placement: PLACE_NORMAL,
                    minimized_by_win_m: false,
                    minimized: false,
                    desktop: 0,
                },
                Window {
                    x: width - 400,
                    y: 110,
                    w: 340,
                    h: 500,
                    open: false,
                    saved: None,
                    placement: PLACE_NORMAL,
                    minimized_by_win_m: false,
                    minimized: false,
                    desktop: 0,
                },
                Window {
                    // Settings: a sidebar and seven real pages, sized
                    // for 1280x800 and clamped to a smaller screen.
                    x: (width - 880.min(width - 48)) / 2,
                    y: 58,
                    w: 880.min(width - 48),
                    h: 620.min(height - 180),
                    open: false,
                    saved: None,
                    placement: PLACE_NORMAL,
                    minimized_by_win_m: false,
                    minimized: false,
                    desktop: 0,
                },
                Window {
                    // The browser: a tab strip, a toolbar and a page
                    // with room to read, clamped to a smaller screen.
                    x: (width - 1040.min(width - 48)) / 2,
                    y: 52,
                    w: 1040.min(width - 48),
                    h: 640.min(height - 150),
                    open: false,
                    saved: None,
                    placement: PLACE_NORMAL,
                    minimized_by_win_m: false,
                    minimized: false,
                    desktop: 0,
                },
                Window {
                    x: (width - 780.min(width - 48)) / 2,
                    y: 52,
                    w: 780.min(width - 48),
                    h: 620.min(height - 150),
                    open: false,
                    saved: None,
                    placement: PLACE_NORMAL,
                    minimized_by_win_m: false,
                    minimized: false,
                    desktop: 0,
                },
                Window {
                    // Photos: a list and the picture itself.
                    x: (width - 860.min(width - 48)) / 2,
                    y: 52,
                    w: 860.min(width - 48),
                    h: 620.min(height - 150),
                    open: false,
                    saved: None,
                    placement: PLACE_NORMAL,
                    minimized_by_win_m: false,
                    minimized: false,
                    desktop: 0,
                },
                Window {
                    x: (width - 720.min(width - 48)) / 2,
                    y: 70,
                    w: 720.min(width - 48),
                    h: 540.min(height - 170),
                    open: false,
                    saved: None,
                    placement: PLACE_NORMAL,
                    minimized_by_win_m: false,
                    minimized: false,
                    desktop: 0,
                },
                Window {
                    // Calendar: six rows of days and one event line.
                    x: (width - 780.min(width - 48)) / 2,
                    y: 52,
                    w: 780.min(width - 48),
                    h: 620.min(height - 150),
                    open: false,
                    saved: None,
                    placement: PLACE_NORMAL,
                    minimized_by_win_m: false,
                    minimized: false,
                    desktop: 0,
                },
                Window {
                    // Store & Backup: six package rows, or one backup.
                    x: (width - 880.min(width - 48)) / 2,
                    y: 52,
                    w: 880.min(width - 48),
                    h: 620.min(height - 150),
                    open: false,
                    saved: None,
                    placement: PLACE_NORMAL,
                    minimized_by_win_m: false,
                    minimized: false,
                    desktop: 0,
                },
                Window {
                    // About: this boot's real facts, from the Flow menu.
                    x: (width - 580.min(width - 48)) / 2,
                    y: 64,
                    w: 580.min(width - 48),
                    h: 560.min(height - 170),
                    open: false,
                    saved: None,
                    placement: PLACE_NORMAL,
                    minimized_by_win_m: false,
                    minimized: false,
                    desktop: 0,
                },
                Window {
                    // Video: a file list and the picture itself, with
                    // room for the progress bar and controls under it.
                    x: (width - 920.min(width - 48)) / 2,
                    y: 52,
                    w: 920.min(width - 48),
                    h: 620.min(height - 150),
                    open: false,
                    saved: None,
                    placement: PLACE_NORMAL,
                    minimized_by_win_m: false,
                    minimized: false,
                    desktop: 0,
                },
            ],
            order: [
                ABOUT, TERMINAL, EDITOR, CALC, SETTINGS, BROWSER, TASKS_APP, PHOTOS, MUSIC,
                CALENDAR, STORE, VIDEO, SYSTEM, FILES,
            ],
            drag: None,
            vdesk_count: 1,
            vdesk_current: 0,
            gui_desktop: [0; procs::PE_SLOTS],
            vdesk_gui_focus: [None; VDESK_MAX as usize],
            gui_focus: None,
            gui_order: [0, 1],
            gui_was_visible: [false; procs::PE_SLOTS],
            gui_generation: [0; procs::PE_SLOTS],
            gui_only: false,
            key_was_gui: false,
            cursor_only: false,
            gui_drag: None,
            gui_resize: None,
            gui_hover_slot: None,
            gui_press_slot: None,
            gui_button_slot: None,
            fx_tabs: [FilesTab {
                panes: [ROOT_PANE, documents_pane()],
                active: 0,
            }; FX_TABS],
            fx_tab_count: 1,
            fx_tab: 0,
            fx_entries: [[NO_FX_ENTRY; storage::MAX_LISTED]; 2],
            fx_counts: [0; 2],
            fx_selected_at: [None; 2],
            fx_marked: [0; 2],
            fx_anchor: [None; 2],
            fx_scroll: [0; 2],
            fx_search_focus: false,
            fx_preview_open: false,
            fx_preview_name: [0; 128],
            fx_preview_name_len: 0,
            fx_preview_size: 0,
            fx_preview_dir: false,
            fx_preview_drive: 0,
            fx_preview_note: "",
            fx_pdf_count: 0,
            fx_pdf_at: 0,
            fx_pdf_image_dims: (0, 0),
            fx_pdf_fit_width: false,
            fx_last_click: None,
            preview: [0; 4096],
            preview_len: 0,
            preview_scroll: 0,
            fx_trash_open: false,
            fx_trash: [storage::NO_TRASH_ITEM; storage::MAX_TRASH],
            fx_trash_count: 0,
            fx_trash_at: 0,
            fx_trash_scroll: 0,
            fx_trash_confirm: 0,
            fx_trash_status: "",
            fx_clip_source: [0; 192],
            fx_clip_source_len: 0,
            fx_clip_drive: 0,
            fx_clip: [NO_FX_ENTRY; storage::MAX_LISTED],
            fx_clip_count: 0,
            fx_clip_cut: false,
            fx_clip_file_seq: 0,
            fx_drag: None,
            ole_dest: None,
            ole_pending: None,
            ole_begin_failed: false,
            lines: [[0; COLS]; LINES],
            line_lens: [0; LINES],
            line_count: 0,
            input: [0; 128],
            input_len: 0,
            shell: shell::Session::new(),
            term_back: 0,
            menu_open: None,
            clip_open: false,
            clip_at: 0,
            clip_query: [0; 64],
            clip_query_len: 0,
            clip_matches: [0; 8],
            clip_match_count: 0,
            search_open: false,
            task_open: false,
            task_at: 0,
            snap_open: false,
            snap_mode: 0,
            snap_at: 0,
            snap_source: -2,
            snap_target: PLACE_NORMAL,
            snap_x: 0,
            snap_y: 0,
            snap_from_hover: false,
            snap_refused: false,
            snap_hover: -3,
            snap_hover_since: 0,
            search_query: [0; 64],
            search_query_len: 0,
            search_entries: [NO_FILE; storage::MAX_LISTED],
            search_entry_count: 0,
            br_tabs: [NO_TAB; BR_TABS],
            br_tab_count: 1,
            br_tab: 0,
            br_pending: false,
            br_nav: 0,
            br_post: [0; 768],
            br_post_len: 0,
            br_exts: [browser::NO_EXTENSION; browser::MAX_EXTENSIONS],
            br_ext_count: 0,
            br_ext_refusals: [[0; 112]; 4],
            br_ext_refusal_lens: [0; 4],
            br_ext_refusal_count: 0,
            br_ext_open: false,
            br_menu_open: false,
            br_cookies: [browser::NO_COOKIE; browser::MAX_COOKIES],
            br_cookie_count: 0,
            exe_pending: [false; procs::PE_SLOTS],
            pending_power: 0,
            pending_install: None,
            wallpaper_i: 0,
            wallpaper_dirty: false,
            confirm_delete: false,
            rename_open: false,
            rename_name: [0; 128],
            rename_len: 0,
            files_status: "",
            settings_status: "Saved in FLOWOS.CFG on the data disk.",
            ed_path: [0; 64],
            ed_path_len: 0,
            ed: [0; 8192],
            ed_len: 0,
            ed_cursor: 0,
            ed_anchor: 0,
            ed_scroll: 0,
            ed_dirty: false,
            ed_revision: 0,
            ed_saved_revision: 0,
            ed_blocked: false,
            ed_name_edit: false,
            ed_status: "",
            calc_display: *b"0                       ",
            calc_len: 1,
            calc_acc: None,
            calc_op: None,
            calc_fresh: true,
            calc_error: false,
            account: None,
            account_invalid: false,
            crypto_ok: false,
            locked_screen: false,
            session_started: false,
            acct_fields: [[0; account::MAX_PASSWORD]; 3],
            acct_lens: [0; 3],
            acct_focus: 0,
            acct_status: 0,
            acct_disk_error: "",
            remove_armed: false,
            lock_password: [0; account::MAX_PASSWORD],
            lock_len: 0,
            lock_attempts: 0,
            lock_until: 0,
            lock_status: 0,
            lock_success_until: 0,
            lock_frame: 0,
            photo_entries: [NO_FILE; 16],
            photo_count: 0,
            photo_at: 0,
            photo_kind: 0,
            photo: None,
            photo_dims: (0, 0),
            photo_ms: 0,
            thumb_valid: [false; 16],
            thumb_dims: [(0, 0); 16],
            photo_len: 0,
            photo_zoom: 0,
            photo_pan: (0, 0),
            photo_status: "",
            music_entries: [NO_FILE; 16],
            music_count: 0,
            music_at: 0,
            music_pending: false,
            music_status: "",
            music_played: None,
            video_entries: [NO_FILE; 16],
            video_count: 0,
            video_at: 0,
            video_path: [0; 96],
            video_path_len: 0,
            video_info: None,
            video_len: 0,
            video_playing: false,
            video_pos_ms: 0,
            video_anchor_tick: 0,
            video_anchor_ms: 0,
            video_frame: 0,
            video_decoded: None,
            video_avc: false,
            video_worker: false,
            video_worker_tick: 0,
            video_dims: (0, 0),
            video_full: false,
            video_audio_on: false,
            video_status: "",
            video_note: [0; 192],
            video_note_len: 0,
            video_last_drawn_ms: 0,
            cal_year: 0,
            cal_month: 1,
            cal_day: 1,
            cal_events: [media::NO_EVENT; media::MAX_EVENTS],
            cal_count: 0,
            cal_input: [0; media::MAX_EVENT_TEXT],
            cal_input_len: 0,
            cal_blocked: false,
            cal_status: "",
            store_tab: 0,
            store_states: [3; 6],
            store_remove_armed: None,
            bak: None,
            bak_skipped: 0,
            restore_armed: false,
            restore_changed: 0,
            vault_status: [0; 176],
            vault_status_len: 0,
            show_desktop_saved: [None; VDESK_MAX as usize],
            show_desktop_gui: [[false; procs::PE_SLOTS]; VDESK_MAX as usize],
            minimize_all_front: [None; VDESK_MAX as usize],
            minimize_all_gui_focus: [None; VDESK_MAX as usize],
            screenshot_pending: None,
            snip_active: false,
            snip_start: None,
            screenshot_region: None,
            record_active: false,
            record_started_tick: 0,
            record_next_tick: 0,
            record_frames: 0,
            record_limit: screen_record::QUICK_FRAMES,
            permanent_delete: false,
            notifications: [NO_NOTIFICATION; 8],
            notification_count: 0,
            toast_until: 0,
        };
        d.load_settings();
        d.load_browser_extensions();
        d.load_account();
        if !d.locked_screen {
            d.start_session();
        }
        d.push_line(b"Flow Terminal - our kernel, our drivers. Type 'help'.");
        d.browser_start_page(0);
        d
    }

    /// The front window of the desktop showing: a window on
    /// another virtual desktop is never the keyboard's, however
    /// recently it was focused over there.
    fn front(&self) -> Option<usize> {
        self.order
            .iter()
            .rev()
            .copied()
            .find(|&app| self.windows[app].open
                && self.windows[app].desktop == self.vdesk_current)
    }

    /// A running program is on the desktop showing (whether or
    /// not it is minimised there).  Every draw, click, wheel and
    /// shortcut door for it checks this, so a program left on
    /// another desktop keeps running and is never touched here.
    fn gui_here_slot(&self, slot: usize) -> bool {
        self.gui_desktop[slot] == self.vdesk_current
    }

    /// Program slots on this desktop, front to back.
    fn gui_slots_front(&self) -> [Option<usize>; procs::PE_SLOTS] {
        let mut out = [None; procs::PE_SLOTS];
        let mut n = 0;
        for slot in self.gui_order.iter().rev().copied() {
            if self.gui_here_slot(slot) {
                out[n] = Some(slot);
                n += 1;
            }
        }
        out
    }

    /// The frontmost program window under a point on this
    /// desktop, if any: the one a click or a drop there means.
    fn gui_under_pointer(&self, x: i32, y: i32) -> Option<usize> {
        self.gui_slots_front().into_iter().flatten().find(|&slot| {
            locked(|| procs::gui_rect(slot)).is_some_and(
                |(gx, gy, gw, gh)| inside(x, y, gx, gy, gw, gh))
        })
    }

    /// Bring one program to the front of the two and give it
    /// the keyboard.
    fn raise_gui(&mut self, slot: usize) {
        let other = 1 - slot;
        self.gui_order = [other, slot];
        self.gui_focus = Some(slot);
    }

    /// The program with the keyboard, if its window is really
    /// showing on this desktop.
    fn focused_gui(&self) -> Option<usize> {
        self.gui_focus.filter(|&slot| {
            self.gui_here_slot(slot)
                && locked(|| procs::gui_generation(slot)).is_some()
        })
    }

    /// Task View / Snap item code for a program slot: -1, -2.
    fn gui_item(slot: usize) -> i8 { -1 - slot as i8 }

    fn gui_slot_of_item(item: i8) -> Option<usize> {
        match item {
            -1 => Some(0),
            -2 => Some(1),
            _ => None,
        }
    }

    /// "the running program NAME" for the serial log, so two
    /// programs are never confused in it.
    fn gui_log_name(slot: usize, out: &mut [u8; 64]) -> usize {
        let mut n = 0;
        append_bytes(out, &mut n, b"the running program ");
        let (name, len) = procs::pe_name(slot);
        if len == 0 {
            append_bytes(out, &mut n, b"EXE");
        } else {
            append_bytes(out, &mut n, &name[..len.min(32)]);
        }
        n
    }

    fn log_vdesk(&self, name: &[u8], what: &[u8]) {
        locked(|| {
        serial::write(b"shortcut: ");
        serial::write(name);
        serial::write(b" -> ");
        serial::write(what);
        serial::write(b" virtual desktop ");
        serial::num(self.vdesk_current as u64 + 1);
        serial::write(b" of ");
        serial::num(self.vdesk_count as u64);
        serial::write(b"\n");
        });
    }

    /// Move to another virtual desktop: panels close, drags end,
    /// and the keyboard goes back to whoever had it there.  The
    /// windows left behind keep their open/minimised state
    /// exactly; hidden by a desktop is not minimised.
    fn switch_vdesk(&mut self, to: u8) {
        if to == self.vdesk_current || to >= self.vdesk_count {
            return;
        }
        self.vdesk_gui_focus[self.vdesk_current as usize] =
            self.gui_focus.filter(|&slot| self.gui_here_slot(slot));
        self.vdesk_current = to;
        self.gui_focus = self.vdesk_gui_focus[to as usize].filter(|&slot| {
            self.gui_here_slot(slot)
                && locked(|| procs::gui_generation(slot)).is_some()
        });
        // Returning to a desktop is not a program appearing:
        // update() must not hand it the keyboard over whoever
        // had it here when the user left.
        for slot in 0..procs::PE_SLOTS {
            self.gui_was_visible[slot] = self.gui_here_slot(slot)
                && locked(|| procs::gui_generation(slot)).is_some();
        }
        self.menu_open = None;
        self.search_open = false;
        self.clip_open = false;
        self.task_open = false;
        self.snap_open = false;
        self.snap_hover = -3;
        self.drag = None;
        self.gui_drag = None;
        self.gui_resize = None;
        self.gui_hover_slot = None;
        self.gui_press_slot = None;
        self.gui_button_slot = None;
        self.fx_drag = None;
    }

    /// Win+Ctrl+D (and Task View's +): a new desktop at the end,
    /// showing at once, until the announced four.  At the limit
    /// nothing is created and nobody moves, and it says so.
    fn create_vdesk(&mut self, name: &[u8]) {
        if self.vdesk_count >= VDESK_MAX {
            locked(|| {
            serial::write(b"shortcut: ");
            serial::write(name);
            serial::write(b" -> refused, already ");
            serial::num(VDESK_MAX as u64);
            serial::write(b" virtual desktops, still on ");
            serial::num(self.vdesk_current as u64 + 1);
            serial::write(b"\n");
            });
            return;
        }
        self.vdesk_count += 1;
        let to = self.vdesk_count - 1;
        self.switch_vdesk(to);
        self.log_vdesk(name, b"created and moved to");
    }

    /// Win+Ctrl+Left/Right: the previous/next desktop, no wrap
    /// at either end, refused out loud there.
    fn step_vdesk(&mut self, name: &[u8], forward: bool) {
        if forward && self.vdesk_current + 1 >= self.vdesk_count {
            locked(|| {
            serial::write(b"shortcut: ");
            serial::write(name);
            serial::write(b" -> refused, already on the last");
            serial::write(b" virtual desktop ");
            serial::num(self.vdesk_current as u64 + 1);
            serial::write(b" of ");
            serial::num(self.vdesk_count as u64);
            serial::write(b"\n");
            });
            return;
        }
        if !forward && self.vdesk_current == 0 {
            locked(|| {
            serial::write(b"shortcut: ");
            serial::write(name);
            serial::write(b" -> refused, already on the first");
            serial::write(b" virtual desktop 1 of ");
            serial::num(self.vdesk_count as u64);
            serial::write(b"\n");
            });
            return;
        }
        let to = if forward {
            self.vdesk_current + 1
        } else {
            self.vdesk_current - 1
        };
        self.switch_vdesk(to);
        self.log_vdesk(name, b"moved to");
    }

    /// Win+Ctrl+F4: close the current desktop.  Its windows (and
    /// the running program, if it lives there) move to the
    /// desktop on its left -- the first desktop's windows join
    /// the one that becomes first -- and the user lands there.
    /// One desktop only: nothing closes, and it says so.
    fn close_vdesk(&mut self, name: &[u8]) {
        if self.vdesk_count <= 1 {
            serial::write(b"shortcut: ");
            serial::write(name);
            serial::write(b" -> refused, only one virtual desktop\n");
            return;
        }
        let closed = self.vdesk_current;
        let target = closed.saturating_sub(1);
        let mut moved = 0usize;
        for win in self.windows.iter_mut() {
            if win.desktop == closed {
                if win.open || win.minimized {
                    moved += 1;
                }
                win.desktop = target;
            } else if win.desktop > closed {
                win.desktop -= 1;
            }
        }
        for slot in 0..procs::PE_SLOTS {
            if locked(|| procs::gui_dock(slot)).is_some() {
                if self.gui_desktop[slot] == closed {
                    self.gui_desktop[slot] = target;
                    moved += 1;
                } else if self.gui_desktop[slot] > closed {
                    self.gui_desktop[slot] -= 1;
                }
            }
        }
        // The per-desktop Win+D/Win+M memory shifts with its
        // desktop; the closed one's merges into the target's,
        // because its windows live there now.
        let closed_saved = self.show_desktop_saved[closed as usize];
        let closed_saved_gui = self.show_desktop_gui[closed as usize];
        let closed_front = self.minimize_all_front[closed as usize];
        let closed_gui_focus = self.vdesk_gui_focus[closed as usize];
        for at in (closed as usize)..(VDESK_MAX as usize - 1) {
            self.show_desktop_saved[at] = self.show_desktop_saved[at + 1];
            self.show_desktop_gui[at] = self.show_desktop_gui[at + 1];
            self.minimize_all_front[at] = self.minimize_all_front[at + 1];
            self.minimize_all_gui_focus[at] =
                self.minimize_all_gui_focus[at + 1];
            self.vdesk_gui_focus[at] = self.vdesk_gui_focus[at + 1];
        }
        let last = VDESK_MAX as usize - 1;
        self.show_desktop_saved[last] = None;
        self.show_desktop_gui[last] = [false; procs::PE_SLOTS];
        self.minimize_all_front[last] = None;
        self.minimize_all_gui_focus[last] = None;
        self.vdesk_gui_focus[last] = None;
        {
            if let Some(saved) = closed_saved {
                let slot = &mut self.show_desktop_saved[target as usize];
                match slot {
                    Some(existing) => {
                        for (a, b) in existing.iter_mut().zip(saved) {
                            *a |= b;
                        }
                    }
                    None => *slot = Some(saved),
                }
                for slot in 0..procs::PE_SLOTS {
                    self.show_desktop_gui[target as usize][slot] |=
                        closed_saved_gui[slot];
                }
            }
            if self.minimize_all_front[target as usize].is_none() {
                self.minimize_all_front[target as usize] = closed_front;
            }
            if self.vdesk_gui_focus[target as usize].is_none() {
                self.vdesk_gui_focus[target as usize] = closed_gui_focus;
            }
        }
        self.vdesk_count -= 1;
        // Land on the target without switch_vdesk's save: the
        // closed desktop's keyboard memory went with it, and the
        // target's own is what should answer.
        self.vdesk_current = target;
        self.gui_focus = self.vdesk_gui_focus[target as usize].filter(|&slot| {
            self.gui_here_slot(slot)
                && locked(|| procs::gui_generation(slot)).is_some()
        });
        for slot in 0..procs::PE_SLOTS {
            self.gui_was_visible[slot] = self.gui_here_slot(slot)
                && locked(|| procs::gui_generation(slot)).is_some();
        }
        self.menu_open = None;
        self.search_open = false;
        self.clip_open = false;
        self.task_open = false;
        self.drag = None;
        self.gui_drag = None;
        self.gui_resize = None;
        self.fx_drag = None;
        locked(|| {
        serial::write(b"shortcut: ");
        serial::write(name);
        serial::write(b" -> closed virtual desktop ");
        serial::num(closed as u64 + 1);
        serial::write(b", moved ");
        serial::num(moved as u64);
        serial::write(b" window(s) to virtual desktop ");
        serial::num(target as u64 + 1);
        serial::write(b" of ");
        serial::num(self.vdesk_count as u64);
        serial::write(b"\n");
        });
    }

    fn focus(&mut self, app: usize) {
        // Opening a window that already lives on another virtual
        // desktop goes to that desktop and shows it there, never
        // a second copy here; a window opened fresh belongs to
        // the desktop showing.  Every opening door (Dock, search,
        // menus, Win+E/I/R, a button in another window) comes
        // through here, so they all mean the same thing.
        let win = self.windows[app];
        if win.open || win.minimized {
            if win.desktop != self.vdesk_current {
                let from = self.vdesk_current;
                self.switch_vdesk(win.desktop);
                locked(|| {
                serial::write(b"desktop: moved from virtual desktop ");
                serial::num(from as u64 + 1);
                serial::write(b" to ");
                serial::num(self.vdesk_current as u64 + 1);
                serial::write(b" of ");
                serial::num(self.vdesk_count as u64);
                serial::write(b" for ");
                serial::write(app_title(app).0.as_bytes());
                serial::write(b"\n");
                });
            }
        } else {
            self.windows[app].desktop = self.vdesk_current;
        }
        self.gui_focus = None;
        if app != SETTINGS {
            self.wipe_account_fields();
        }
        let mut next = [0; APPS];
        let mut n = 0;
        for &a in &self.order {
            if a != app {
                next[n] = a;
                n += 1;
            }
        }
        next[n] = app;
        self.order = next;
        let was_open = self.windows[app].open;
        self.windows[app].open = true;
        self.windows[app].minimized = false;
        // Opened or raised by hand: no longer Win+M's to restore,
        // even if it is closed again before Shift+Win+M.
        self.windows[app].minimized_by_win_m = false;
        if !was_open {
            // The media windows read the disk when they are opened,
            // not at boot and never behind the lock screen: a click
            // or a command here is already an unlocked desktop.
            match app {
                PHOTOS => self.refresh_photos(),
                MUSIC => self.refresh_music(),
                VIDEO => self.refresh_video(),
                CALENDAR => self.open_calendar(),
                STORE => self.refresh_store(),
                _ => {}
            }
        }
    }

    // ---- terminal --------------------------------------------------------------

    fn push_line(&mut self, bytes: &[u8]) {
        self.term_back = 0; // new output is what the Terminal shows
                            // Wrap long output instead of truncating it silently.
        let mut rest = bytes;
        loop {
            if self.line_count == LINES {
                self.lines.copy_within(1.., 0);
                self.line_lens.copy_within(1.., 0);
                self.line_count -= 1;
            }
            let take = rest.len().min(COLS);
            self.lines[self.line_count][..take].copy_from_slice(&rest[..take]);
            self.line_lens[self.line_count] = take;
            self.line_count += 1;
            if take >= rest.len() {
                break;
            }
            rest = &rest[take..];
        }
    }

    fn push_text(&mut self, bytes: &[u8]) {
        for line in bytes.split(|&b| b == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if !line.is_empty() {
                // The console is Latin: say so with '?' rather than
                // drawing the wrong glyphs.
                // A long line is cleaned and wrapped in pieces,
                // never cut at a buffer: a C program printing a
                // paragraph should see the paragraph.
                let mut rest = line;
                while !rest.is_empty() {
                    let mut clean = [0u8; 256];
                    let n = rest.len().min(clean.len());
                    for i in 0..n {
                        clean[i] = if (0x20..0x7f).contains(&rest[i]) {
                            rest[i]
                        } else {
                            b'?'
                        };
                    }
                    self.push_line(&clean[..n]);
                    rest = &rest[n..];
                }
            }
        }
    }

    fn launch_exe(&mut self) {
        self.launch_pe(b"HELLO.EXE", b"");
    }

    fn launch_selected_hello(&mut self) {
        let mut path = [0u8; 96];
        let Some(n) = self.fx_selected_path(&mut path) else {
            return;
        };
        self.launch_pe(&path[..n], b"");
    }

    /// Every EXE button and Terminal command comes through here and
    /// then through the same on-demand FLOWDATA loader.  The kernel
    /// owns the two-at-a-time rule and the exact refusal text.
    fn launch_pe(&mut self, name: &[u8], args: &[u8]) {
        // The program belongs to the desktop it was launched
        // from and stays there, running hidden, when the user
        // moves away.  The Terminal is only raised when it is
        // already on this desktop (or closed, so it opens here):
        // launching from the Dock or search on another desktop
        // must not drag the user to the Terminal's desktop and
        // strand the new program behind them.
        let launch_desktop = self.vdesk_current;
        let term = self.windows[TERMINAL];
        if !(term.open || term.minimized)
            || term.desktop == self.vdesk_current
        {
            self.focus(TERMINAL);
        }
        self.finish_exe_if_done();
        let needed = name.len() + if args.is_empty() { 0 } else { args.len() + 1 };
        if needed > 128 {
            self.push_line(b"run: command line too long: 128 bytes at most");
            return;
        }
        let mut command = [0u8; 128];
        command[..name.len()].copy_from_slice(name);
        let mut n = name.len();
        if !args.is_empty() {
            command[n] = b' ';
            n += 1;
            command[n..n + args.len()].copy_from_slice(args);
            n += args.len();
        }
        match procs::run_pe(name, &command[..n]) {
            Ok(slot) => {
                self.exe_pending[slot] = true;
                self.gui_desktop[slot] = launch_desktop;
                // Front of the two when its window appears;
                // update() hands it the keyboard then, and a
                // console program never takes it at all.
                self.gui_order = [1 - slot, slot];
                locked(|| {
                serial::write(b"desktop: ");
                serial::write(name);
                serial::write(b" launched in slot ");
                serial::num(slot as u64 + 1);
                serial::write(b" on virtual desktop ");
                serial::num(launch_desktop as u64 + 1);
                serial::write(b" of ");
                serial::num(self.vdesk_count as u64);
                serial::write(b"\n");
                });
                let mut line = [0u8; 160];
                let suffix = b": loaded from FLOWDATA, running in ring 3...";
                line[..name.len()].copy_from_slice(name);
                line[name.len()..name.len() + suffix.len()].copy_from_slice(suffix);
                self.push_line(&line[..name.len() + suffix.len()]);
            }
            Err(error) => {
                let mut line = [0u8; 180];
                line[..5].copy_from_slice(b"run: ");
                line[5..5 + error.as_bytes().len()].copy_from_slice(error.as_bytes());
                self.push_line(&line[..5 + error.as_bytes().len()]);
            }
        }
    }

    pub fn accept_child_launch(&mut self, parent: usize, child: usize) {
        self.exe_pending[child] = true;
        self.gui_desktop[child] = self.gui_desktop[parent];
        self.gui_order = [parent, child];
    }

    fn finish_exe_if_done(&mut self) -> bool {
        let mut any = false;
        for slot in 0..procs::PE_SLOTS {
            let process = procs::pe_process(slot);
            if !self.exe_pending[slot]
                || procs::STATES[process].load(Ordering::SeqCst) == 1
            {
                continue;
            }
            self.exe_pending[slot] = false;
            any = true;
            let n = procs::PE_OUTPUT_LENS[slot].load(Ordering::SeqCst);
            let output = unsafe { (*ptr::addr_of!(procs::PE_OUTPUTS))[slot] };
            if n > 0 {
                self.push_text(&output[..n]);
            }
            let (name, name_len) = procs::pe_name(slot);
            let mut b = Buf::new();
            b.s(core::str::from_utf8(&name[..name_len]).unwrap_or("EXE"));
            let state = procs::STATES[process].load(Ordering::SeqCst);
            if state == 4 {
                b.s(" ended by the user (slot reusable)");
            } else if state == 3 {
                b.s(" killed, exception ")
                    .n(procs::FAULT_VECTORS[process].load(Ordering::SeqCst))
                    .s(" error ")
                    .n(procs::FAULT_ERRORS[process].load(Ordering::SeqCst))
                    .s(" (slot reusable)");
            } else {
                b.s(" exited, code ")
                    .n(procs::EXIT_CODES[process].load(Ordering::SeqCst))
                    .s("  (run ")
                    .n(procs::PE_RUNS.load(Ordering::SeqCst))
                    .s(")");
            }
            self.push_line(b.as_str().as_bytes());
            self.notify(if state == 2 { 1 } else { 2 }, b.as_str().as_bytes());
            if self.gui_focus == Some(slot) {
                self.gui_focus = None;
            }
        }
        if any {
            self.refresh_files();
        }
        any
    }

    // ---- notifications and the task manager --------------------------------
    // Notifications are raised by real desktop events (an EXE
    // finishing or being ended, a Shield scan completing) or by the
    // `notify` command, kept eight deep in memory, shown as one
    // toast and listed in the task manager.  No app can raise one
    // yet: there is no such system call, and that is said in the
    // docs rather than drawn around.

    fn notify(&mut self, kind: u8, bytes: &[u8]) {
        if self.notification_count == self.notifications.len() {
            self.notifications.copy_within(1.., 0);
            self.notification_count -= 1;
        }
        let mut n = NO_NOTIFICATION;
        n.len = bytes.len().min(n.text.len());
        for i in 0..n.len {
            n.text[i] = if (0x20..0x7f).contains(&bytes[i]) {
                bytes[i]
            } else {
                b'?'
            };
        }
        n.tick = TICKS.load(Ordering::SeqCst);
        n.kind = kind;
        self.notifications[self.notification_count] = n;
        self.notification_count += 1;
        self.toast_until = n.tick + 600; // six seconds at 100 Hz
        serial::write(b"desktop: notification kind=");
        serial::num(kind as u64);
        serial::write(b" count=");
        serial::num(self.notification_count as u64);
        serial::write(b": ");
        serial::write(&n.text[..n.len]);
        serial::write(b"\n");
    }

    fn task_name(index: usize, info: tasks::TaskInfo, out: &mut [u8; 64]) -> usize {
        let mut n = 0;
        let fixed: &[u8] = match (index, info.user, info.thread) {
            (0, None, _) => b"Desktop (kernel)",
            (1, None, _) => b"Counter A (kernel)",
            (2, None, _) => b"Counter B (kernel)",
            (3, None, _) => b"Idle (kernel)",
            (_, Some(0), _) => b"P1 embedded ring 3",
            (_, Some(1), _) => b"P2 embedded ring 3",
            (_, Some(2), _) => b"P3 embedded ring 3",
            _ => b"",
        };
        if !fixed.is_empty() {
            append_bytes(out, &mut n, fixed);
            return n;
        }
        let slot = info.user.and_then(procs::pe_slot).unwrap_or(0);
        let (name, len) = procs::pe_name(slot);
        if len == 0 {
            append_bytes(out, &mut n, b"EXE slot");
        } else {
            append_bytes(out, &mut n, &name[..len.min(32)]);
        }
        match info.thread {
            Some(slot) => {
                append_bytes(out, &mut n, b" thread ");
                append_num(out, &mut n, slot as u64 + 1);
            }
            None => append_bytes(out, &mut n, b" main"),
        }
        n
    }

    fn task_state(info: tasks::TaskInfo) -> &'static str {
        if info.alive {
            return "alive";
        }
        if info.runs == 0 {
            return "dormant"; // a slot this program never used
        }
        match info.user {
            None => "stopped",
            Some(process) => match procs::STATES[process].load(Ordering::SeqCst) {
                1 => "dormant",
                2 => "exited",
                3 => "killed",
                4 => "ended",
                _ => "dormant",
            },
        }
    }

    /// `tasks`: the scheduler table itself, to the Terminal and the
    /// serial log alike.  Ticks are 10 ms PIT ticks charged to the
    /// interrupted entry, idle included -- scheduled time, never a
    /// cycle-accurate CPU percentage.
    fn tasks_lines(&mut self) {
        let mut infos = [tasks::NO_TASK; tasks::MAX_ENTRIES];
        let count = locked(|| tasks::snapshot(&mut infos));
        let total: u64 = infos[..count].iter().map(|i| i.ticks).sum();
        let alive = infos[..count].iter().filter(|i| i.alive).count();
        let mut head = Buf::new();
        head.s("tasks: ")
            .n(count as u64)
            .s(" scheduler entries, ")
            .n(alive as u64)
            .s(" alive, ")
            .n(total)
            .s(" ticks charged, switches ")
            .n(tasks::SWITCHES.load(Ordering::SeqCst));
        serial::write(head.as_str().as_bytes());
        serial::write(b"\n");
        self.push_line(head.as_str().as_bytes());
        for (index, info) in infos[..count].iter().enumerate() {
            let mut name = [0u8; 64];
            let len = Self::task_name(index, *info, &mut name);
            let share = if total == 0 {
                0
            } else {
                info.ticks * 1000 / total
            };
            let mut b = Buf::new();
            b.s("task ").n(index as u64).s(" ");
            b.s(core::str::from_utf8(&name[..len]).unwrap_or("?"));
            b.s("  ").s(Self::task_state(*info));
            b.s("  ticks=").n(info.ticks);
            b.s(" share=").n(share / 10).s(".").n(share % 10).s("%");
            b.s(" runs=").n(info.runs);
            serial::write(b.as_str().as_bytes());
            serial::write(b"\n");
            self.push_line(b.as_str().as_bytes());
        }
        self.push_line(b"10 ms ticks, idle included; only a running EXE can be ended");
    }

    fn end_exe(&mut self) {
        // The focused program, else the most recent one still
        // running; the other one is never touched.
        let slot = self.gui_focus
            .filter(|&slot| {
                procs::STATES[procs::pe_process(slot)]
                    .load(Ordering::SeqCst) == 1
            })
            .or_else(|| {
                self.gui_order.iter().rev().copied().find(|&slot| {
                    procs::STATES[procs::pe_process(slot)]
                        .load(Ordering::SeqCst) == 1
                })
            });
        let Some(slot) = slot else {
            self.push_line(b"no EXE is running; kernel tasks cannot be ended");
            return;
        };
        let (name, name_len) = procs::pe_name(slot);
        match procs::end_pe(slot) {
            Some(stopped) => {
                let mut b = Buf::new();
                b.s("EXE ended: ")
                    .s(core::str::from_utf8(&name[..name_len]).unwrap_or("EXE"))
                    .s(", ")
                    .n(stopped as u64)
                    .s(" scheduler entries stopped");
                self.push_line(b.as_str().as_bytes());
                // The finish path prints its output, raises the
                // notification and frees the pending state, once.
                self.finish_exe_if_done();
            }
            None => self.push_line(b"no EXE is running; kernel tasks cannot be ended"),
        }
    }

    /// `power`: only what the verified ACPI tables said.  There is
    /// no battery line with a percentage in it because no AML
    /// battery is read.
    fn power_lines(&mut self) {
        let p = power::info();
        if !p.present {
            self.push_line(b"power: no verified ACPI tables; shutdown unavailable,");
            self.push_line(b"reboot would use the 8042 fallback. battery: not read");
            return;
        }
        let mut oem = [b'?'; 6];
        for (dst, &src) in oem.iter_mut().zip(p.oem.iter()) {
            if (0x20..0x7f).contains(&src) {
                *dst = src;
            }
        }
        let mut b = Buf::new();
        b.s("ACPI RSDP rev ")
            .n(p.rsdp_revision as u64)
            .s(if p.xsdt {
                ", XSDT, OEM "
            } else {
                ", RSDT, OEM "
            })
            .s(core::str::from_utf8(&oem).unwrap_or("?").trim_end())
            .s(", FADT rev ")
            .n(p.fadt_revision as u64)
            .s(", DSDT ")
            .n(p.dsdt_bytes as u64)
            .s(" B");
        self.push_line(b.as_str().as_bytes());
        let mut b = Buf::new();
        if p.hw_reduced {
            b.s("hardware-reduced ACPI: no PM1 registers, S5 not driven");
        } else {
            match (p.s5, p.pm1a) {
                (Some((a, typ_b)), Some((space, addr))) => {
                    b.s("S5 shutdown ready: PM1a ")
                        .s(if space == 1 { "IO " } else { "MEM " })
                        .hex(addr)
                        .s(if p.pm1b { " + PM1b" } else { ", no PM1b" })
                        .s(", typA ")
                        .n(a as u64)
                        .s(" typB ")
                        .n(typ_b as u64);
                }
                _ => {
                    b.s("S5 shutdown unavailable (no verified _S5_ or PM1a)");
                }
            }
        }
        self.push_line(b.as_str().as_bytes());
        let mut b = Buf::new();
        match p.reset {
            Some((space, addr, value)) => {
                b.s("reboot: FADT reset ")
                    .s(if space == 1 { "IO " } else { "MEM " })
                    .hex(addr)
                    .s(" = ")
                    .n(value as u64)
                    .s("  (8042 only if that fails)");
            }
            None => {
                b.s("reboot: no FADT reset register, 8042 fallback");
            }
        }
        self.push_line(b.as_str().as_bytes());
        self.push_line(b"battery: not read (no AML battery driver)");
    }

    fn sound_lines(&mut self) {
        let s = audio::status();
        if !s.present {
            self.push_line(b"sound: no HD Audio controller");
            return;
        }
        let mut b = Buf::new();
        b.s("HD Audio ")
            .hex(s.vendor as u64)
            .s(":")
            .hex(s.device_id as u64)
            .s(" PCI ")
            .n(s.bus as u64)
            .s(":")
            .n(s.device as u64)
            .s(".")
            .n(s.function as u64)
            .s(", polling");
        self.push_line(b.as_str().as_bytes());
        if !s.ready {
            self.push_line(b"no usable codec output path");
            return;
        }
        let mut b = Buf::new();
        b.s("codec ")
            .n(s.codec as u64)
            .s(" vendor ")
            .hex(s.codec_vendor as u64)
            .s(", DAC nid ")
            .n(s.dac as u64)
            .s(", pin nid ")
            .n(s.pin as u64)
            .s(", plays ")
            .n(s.plays);
        self.push_line(b.as_str().as_bytes());
        self.push_line(b"beep [Hz] [ms]   play <file.WAV/MP3>");
    }

    fn played_line(&mut self, what: &str, result: Result<audio::Played, &'static str>) {
        match result {
            Ok(p) => {
                let mut b = Buf::new();
                b.s(what)
                    .s(": ")
                    .n(p.frames)
                    .s(" frames at ")
                    .n(p.rate as u64)
                    .s(" Hz, ")
                    .n(p.channels as u64)
                    .s(" ch, ")
                    .n(p.ticks)
                    .s(" ticks");
                self.push_line(b.as_str().as_bytes());
            }
            Err(e) => self.push_line(e.as_bytes()),
        }
    }

    fn disk_line(&mut self, prefix: &str, d: storage::AhciSummary) {
        let mut b = Buf::new();
        b.s(prefix)
            .s("AHCI ahci")
            .n(d.index as u64)
            .s(" PCI ")
            .n(d.bus as u64)
            .s(":")
            .n(d.device as u64)
            .s(".")
            .n(d.function as u64)
            .s(" port ")
            .n(d.port as u64)
            .s(", ")
            .n(d.sectors)
            .s(" sectors, ")
            .s(core::str::from_utf8(&d.model[..d.model_len]).unwrap_or("?"));
        if d.mounted {
            b.s(" [mounted]");
        }
        self.push_line(b.as_str().as_bytes());
    }

    fn refusal_line(&mut self, r: storage::InstallRefusal) {
        let mut b = Buf::new();
        b.s("install refused: ").s(r.reason);
        if let Some(lba) = r.lba {
            b.s(" (LBA ").n(lba).s(")");
        }
        // Buf is 96 bytes and a refusal can be longer, so a long one
        // is shown in two pieces rather than cut off in silence.
        if b.as_str().len() < 96 {
            self.push_line(b.as_str().as_bytes());
        } else {
            self.push_line(b"install refused:");
            let mut b = Buf::new();
            b.s(r.reason);
            self.push_line(b.as_str().as_bytes());
            if let Some(lba) = r.lba {
                let mut b = Buf::new();
                b.s("(LBA ").n(lba).s(")");
                self.push_line(b.as_str().as_bytes());
            }
        }
    }

    /// The two phrases, each naming the target and the first also
    /// its exact size, so neither can be typed from habit and a
    /// phrase for one disk can never confirm another.
    fn install_phrase(plan: storage::InstallPlan, stage: u8) -> Buf {
        let mut b = Buf::new();
        if stage == 1 {
            b.s("install-to ahci")
                .n(plan.target.index as u64)
                .s(" ")
                .n(plan.target.sectors);
        } else {
            b.s("write-flow-os ahci").n(plan.target.index as u64);
        }
        b
    }

    /// `install` / `install ahci<N>`: the plan, and nothing written.
    /// The proof itself (source GPT/BPBs, the target read whole and
    /// all zero, the size limits, no force option) is storage's;
    /// this only names the disks and holds the two phrases.
    fn install_command(&mut self, arg: &[u8]) {
        self.finish_exe_if_done();
        if self.exe_pending.iter().any(|&pending| pending) {
            self.push_line(b"install: an EXE is running; let it finish first");
            return;
        }
        let selected = if arg.is_empty() {
            None
        } else {
            let number = arg
                .strip_prefix(b"ahci")
                .or_else(|| arg.strip_prefix(b"AHCI"))
                .unwrap_or(arg);
            match core::str::from_utf8(number)
                .ok()
                .and_then(|t| t.parse::<usize>().ok())
            {
                Some(index) => Some(index),
                None => {
                    self.push_line(b"install [ahciN]   ('disks' lists the AHCI inventory)");
                    return;
                }
            }
        };
        let preview = disk(|| storage::install_preview(selected));
        self.push_line(b"Flow OS installer - QEMU test only, never a real disk");
        if let Some(source) = preview.source {
            self.disk_line("source ", source);
        }
        if let Some(target) = preview.target {
            self.disk_line("target ", target);
        }
        if let Some(r) = preview.refusal {
            if let Some(minimum) = preview.minimum_sectors {
                let mut b = Buf::new();
                b.s("the layout needs at least ")
                    .n(minimum)
                    .s(" sectors; nothing was written");
                self.push_line(b.as_str().as_bytes());
            }
            self.refusal_line(r);
            return;
        }
        let Some(plan) = preview.plan else { return };
        let mut b = Buf::new();
        b.s("ESP LBA ")
            .n(plan.esp_start)
            .s(" (")
            .n(plan.esp_sectors)
            .s(") + FLOWDATA LBA ")
            .n(plan.data_start)
            .s(" (")
            .n(plan.data_sectors)
            .s("), sector for sector");
        self.push_line(b.as_str().as_bytes());
        self.push_line(b"target read whole: every byte zero. New GPT and GUIDs, no resizing.");
        self.push_line(
            b"Nothing written yet. Installed system language: type 'lang ar' or 'lang en'.",
        );
        self.push_line(b"Only Arabic and English exist - no Chinese or other languages yet.");
        self.push_line(b"Any other line cancels, unwritten. The two exact phrases still follow.");
        self.pending_install = Some((plan, 0, self.arabic));
    }

    /// A waiting install is answered first: the language choice,
    /// then only its exact phrases, unchanged.  `cancel`, a wrong
    /// language, a wrong phrase, a plain `yes`, or any other
    /// command drops the plan unwritten and is not run.  The choice
    /// is memory only until the second phrase; installer.rs writes
    /// it to the target's FLOWOS.CFG after the verified copy.
    fn answer_install(&mut self, text: &[u8]) {
        let Some((plan, stage, chosen)) = self.pending_install.take() else {
            return;
        };
        if stage == 0 {
            let chosen = if text.eq_ignore_ascii_case(b"lang ar") {
                true
            } else if text.eq_ignore_ascii_case(b"lang en") {
                false
            } else {
                serial::write(b"desktop: pending install cancelled, nothing written\n");
                self.push_line(b"install cancelled; nothing was written");
                return;
            };
            serial::write(b"desktop: install language chosen lang=");
            serial::write(if chosen { b"ar" } else { b"en" });
            serial::write(b"; nothing written yet\n");
            self.push_line(if chosen {
                b"Installed system language: Arabic. Nothing written yet."
            } else {
                b"Installed system language: English. Nothing written yet."
            });
            self.push_line(b"Step 1 of 2, type exactly:");
            self.push_line(Self::install_phrase(plan, 1).as_str().as_bytes());
            self.pending_install = Some((plan, 1, chosen));
            return;
        }
        if text != Self::install_phrase(plan, stage).as_str().as_bytes() {
            serial::write(b"desktop: pending install cancelled, nothing written\n");
            self.push_line(b"install cancelled; nothing was written");
            return;
        }
        if stage == 1 {
            serial::write(b"desktop: install phrase 1 of 2 accepted\n");
            let mut b = Buf::new();
            b.s("Step 2 of 2: this writes ahci")
                .n(plan.target.index as u64)
                .s(" and nothing else. The screen freezes while it copies.");
            self.push_line(b.as_str().as_bytes());
            self.push_line(b"Type exactly:");
            self.push_line(Self::install_phrase(plan, 2).as_str().as_bytes());
            self.pending_install = Some((plan, 2, chosen));
            return;
        }
        serial::write(b"desktop: install phrase 2 of 2 accepted\n");
        let wallpaper = self.wallpaper_i;
        match disk(|| storage::install_execute(plan, chosen, wallpaper)) {
            Ok(report) => {
                let mut b = Buf::new();
                b.s("installed and verified on ahci")
                    .n(plan.target.index as u64)
                    .s(": new GPT, flushed, read back whole");
                self.push_line(b.as_str().as_bytes());
                let mut b = Buf::new();
                b.s("ESP check ")
                    .hex(report.esp_check)
                    .s("  FLOWDATA check ")
                    .hex(report.data_check);
                self.push_line(b.as_str().as_bytes());
                self.push_line(if chosen {
                    b"Target FLOWOS.CFG: lang=ar keyboard=ar. Source not written."
                } else {
                    b"Target FLOWOS.CFG: lang=en keyboard=en. Source not written."
                });
                self.push_line(b"Boot that image alone in QEMU to try it.");
            }
            Err(r) => self.refusal_line(r),
        }
    }

    fn command(&mut self, raw: &[u8]) {
        let text = raw.trim_ascii();
        if text.is_empty() {
            return;
        }
        let split = text.iter().position(|&b| b == b' ').unwrap_or(text.len());
        let (word, arg) = (&text[..split], text[split..].trim_ascii());
        let is = |name: &[u8]| word.eq_ignore_ascii_case(name);
        if self.pending_install.is_some() {
            self.answer_install(text);
            return;
        }
        // A pending power action is answered first, and only an
        // exact `yes` runs it.  Anything else cancels it, so a
        // shutdown can never be completed by accident later.
        if self.pending_power != 0 {
            let action = self.pending_power;
            self.pending_power = 0;
            if is(b"yes") && arg.is_empty() {
                let result = if action == 1 {
                    serial::write(b"desktop: shutdown confirmed\n");
                    power::shutdown()
                } else {
                    serial::write(b"desktop: reboot confirmed\n");
                    power::reboot()
                };
                if let Err(e) = result {
                    self.push_line(e.as_bytes());
                }
                return;
            }
            serial::write(b"desktop: pending power action cancelled\n");
            self.push_line(b"power action cancelled");
            if is(b"cancel") || is(b"no") {
                return;
            }
        } else if is(b"yes") || is(b"cancel") {
            self.push_line(b"nothing is waiting for confirmation");
            return;
        }
        // Confirmations are answered above, exactly as before;
        // only then may the shell look at the line.  A plain old
        // command comes back untouched, one old command with
        // variables or quotes comes back expanded as one line,
        // and everything the shell ran or refused was said out
        // loud, to the serial log as well as the screen, like a
        // Shield report.
        let mut session = core::mem::replace(&mut self.shell, shell::Session::new());
        let outcome = shell::run(text, &mut session, &SHELL_IO, &mut |line| {
            serial::write(b"shell-out: ");
            serial::write(line);
            serial::write(b"\n");
            self.push_line(line);
        });
        self.shell = session;
        match outcome {
            shell::Outcome::NotShell => self.command_legacy(text),
            shell::Outcome::Legacy { bytes, len } => self.command_legacy(&bytes[..len]),
            shell::Outcome::Done { wrote } => {
                if wrote {
                    self.refresh_files();
                }
            }
        }
    }

    /// The certificate checker's only kernel caller, and a diagnostic
    /// only: DER files the user names, against an anchor file the user
    /// names, at the RTC's UTC time, touching no network.  The
    /// browser's own roots are Mozilla's, on disk (roots.rs); this
    /// diagnostic deliberately trusts only the anchor file named.
    #[inline(never)]
    fn certcheck(&mut self, arg: &[u8]) {
        let mut words: [&[u8]; 4] = [&[]; 4];
        let mut count = 0;
        for word in arg.split(|&b| b == b' ').filter(|w| !w.is_empty()) {
            if count == 4 { count = 5; break; }
            words[count] = word;
            count += 1;
        }
        if !(3..=4).contains(&count) {
            self.push_line(b"usage: certcheck <host> <leaf.DER> <anchor.DER> [inter.DER]");
            self.push_line(b"diagnostic only: no network, and only the anchor you name");
            return;
        }
        let mut data = [[0u8; x509::MAX_CERTIFICATE]; 3];
        let mut lens = [0usize; 3];
        for (slot, name) in [words[1], words[2], words[3]].iter().enumerate() {
            if slot == 2 && count == 3 { break; }
            let read = disk(|| storage::path_info(name)).and_then(|(dir, size)| {
                (!dir && size as usize <= x509::MAX_CERTIFICATE).then_some(size as usize)
            }).and_then(|size| {
                disk(|| storage::read_file(name, &mut data[slot][..size]))
                    .filter(|&n| n == size)
            });
            let Some(n) = read else {
                self.push_line(b"certcheck refused: a named DER file is missing or over 8192 B");
                serial::write(b"desktop: certcheck refused file\n");
                return;
            };
            lens[slot] = n;
        }
        let Some(now) = rtc::now().and_then(|t| {
            x509::unix_time(t.year, t.month, t.day, t.hour, t.minute, t.second)
        }) else {
            self.push_line(b"certcheck refused: the RTC gives no usable UTC time");
            return;
        };
        let leaf = &data[0][..lens[0]];
        let anchor = &data[1][..lens[1]];
        let inter = &data[2][..lens[2]];
        let chain: &[&[u8]] = if count == 4 { &[leaf, inter] } else { &[leaf] };
        match x509::verify_chain(chain, &[anchor], words[0], now) {
            Ok(cert) => {
                let mut b = Buf::new();
                b.s("certcheck OK: chain, signatures, host, dates, usage (")
                    .s(match cert.key { x509::PublicKey::EcP256(_) => "ECDSA P-256", x509::PublicKey::Rsa { .. } => "RSA" })
                    .s(")");
                self.push_line(b.as_str().as_bytes());
                self.push_line(b"your named anchor only; the browser uses Mozilla roots on disk");
                serial::write(b"desktop: certcheck ok certs=");
                serial::num(chain.len() as u64);
                serial::write(b"\n");
            }
            Err(e) => {
                let mut b = Buf::new();
                b.s("certcheck refused: ").s(e.name());
                self.push_line(b.as_str().as_bytes());
                serial::write(b"desktop: certcheck refused ");
                serial::write(e.name().as_bytes());
                serial::write(b"\n");
            }
        }
    }

    /// Every command the Terminal had before the shell, unchanged:
    /// typed alone, or expanded by the shell into one line.
    #[inline(never)]
    fn command_legacy(&mut self, text: &[u8]) {
        let split = text.iter().position(|&b| b == b' ').unwrap_or(text.len());
        let (word, arg) = (&text[..split], text[split..].trim_ascii());
        let is = |name: &[u8]| word.eq_ignore_ascii_case(name);
        if is(b"help") {
            self.push_line(b"help  ls [dir]  cat <file>  hello  run <EXE> [args]");
            self.push_line(b"run <path.EXE> [args]  (FLOWDATA, two at a time)");
            self.push_line(b"echo <text> [> file]  mkdir <name>  cp <a> <b>");
            self.push_line(b"mv <old> <new>  (move a file; rename a folder in place)");
            self.push_line(b"trash [list|<file>|restore <n>|delete <n> confirm|empty confirm]");
            self.push_line(b"net  ping <ip>  dns <name>  http <host> [port] [path]  tls");
            self.push_line(b"certcheck <host> <leaf.DER> <anchor.DER> [inter.DER]  (offline)");
            self.push_line(b"disks  usb  gpu  date  ticks  about  clear");
            self.push_line(b"usb ls  |  usb cat DIR/NAME.TXT   (read-only USB)");
            self.push_line(b"lang ar|en  (system)   kbd ar|en  (keyboard only, like F2)");
            self.push_line(b"power  sound  beep [Hz] [ms]  play <WAV/MP3>  shutdown  reboot");
            self.push_line(b"install [ahciN]  (QEMU only: blank AHCI, language, two phrases)");
            self.push_line(b"lock  (the account lock screen; make the account in Settings)");
            self.push_line(b"scan [file]  (Flow Shield: bounded EICAR + structure check)");
            self.push_line(b"tasks  taskmgr  kill exe  (scheduler table; EXE only)");
            self.push_line(b"notify <text>  notifications [clear]");
            self.push_line(b"photos  music  video [file]  calendar  (picture viewer, WAV/MP3, Motion JPEG video, RTC)");
            self.push_line(b"store [list|install X|remove X confirm]  (local FLOWPKG, SHA-256)");
            self.push_line(b"backup [status|create|verify|restore [confirm]]  (same disk)");
            self.push_line(b"keys: Alt+Tab  Win  Win+D/E/I/L/R/S/V  Win+Tab  Ctrl+Shift+Esc  Alt+F4");
            self.push_line(b"Win+M minimises all, Shift+Win+M restores those; Win+arrows snap/maximise/restore/minimise");
            self.push_line(b"Win+Z snap layouts; snapping to a half/quarter offers Snap Assist for the empty side");
            self.push_line(b"Shift+Win+Up stretches vertically; Shift+Win+Down restores");
            self.push_line(b"Win+Ctrl+D new virtual desktop; Win+Ctrl+Left/Right move; Win+Ctrl+F4 close it");
            self.push_line(
                b"PrintScreen / Win+Shift+S: BMP saved + picture copied, paste it anywhere",
            );
            self.push_line(b"record [start|long|stop|cancel|status]: silent 320x200 AVI, 5s or 20s");
            self.push_line(
                b"shell: $n = 42  Get-ChildItem | Where-Object Size -gt 1000  (help shell)",
            );
        } else if is(b"record") {
            self.record_command(arg);
        } else if is(b"clear") {
            self.line_count = 0;
            self.term_back = 0;
        } else if is(b"echo") {
            match arg.windows(3).position(|w| w == b" > ") {
                Some(i) => {
                    let mut data = [0u8; 160];
                    let n = i.min(159);
                    data[..n].copy_from_slice(&arg[..n]);
                    data[n] = b'\n';
                    let target = arg[i + 3..].trim_ascii();
                    match disk(|| storage::write_file(target, &data[..n + 1])) {
                        Ok(()) => {
                            self.push_line(b"written and flushed");
                            self.refresh_files();
                        }
                        Err(e) => self.push_line(e.as_bytes()),
                    }
                }
                None => self.push_line(arg),
            }
        } else if is(b"mkdir") {
            match disk(|| storage::create_dir(arg)) {
                Ok(()) => {
                    self.push_line(b"folder created");
                    self.refresh_files();
                }
                Err(e) => self.push_line(e.as_bytes()),
            }
        } else if is(b"cp") {
            match arg.iter().position(|&b| b == b' ') {
                Some(i) => {
                    let (a, b) = (&arg[..i], arg[i..].trim_ascii());
                    let copied = disk(|| {
                        if storage::path_info(a).is_some_and(|(dir, _)| dir) {
                            storage::copy_folder(a, b).map(|stats| stats.bytes as usize)
                        } else {
                            storage::copy_file(a, b)
                        }
                    });
                    match copied {
                        Ok(n) => {
                            let mut line = Buf::new();
                            line.s("copied ").n(n as u64).s(" bytes");
                            self.push_line(line.as_str().as_bytes());
                            self.refresh_files();
                        }
                        Err(e) => self.push_line(e.as_bytes()),
                    }
                }
                None => self.push_line(b"cp <source> <target>"),
            }
        } else if is(b"mv") || is(b"rename") {
            match arg.iter().position(|&b| b == b' ') {
                Some(i) if !arg[i..].trim_ascii().is_empty() => {
                    let (a, b) = (&arg[..i], arg[i..].trim_ascii());
                    match disk(|| storage::rename(a, b)) {
                        Ok(()) => {
                            self.push_line(b"renamed and flushed; data was not copied");
                            self.refresh_files();
                        }
                        Err(e) => self.push_line(e.as_bytes()),
                    }
                }
                _ => self.push_line(b"mv <old> <new>   (new name may be long/Arabic, no replacement)"),
            }
        } else if is(b"trash") {
            self.trash_command(arg);
        } else if is(b"date") || is(b"time") {
            match clock_buf() {
                Some(clock) => self.push_line(clock.as_str().as_bytes()),
                None => self.push_line(b"no RTC reading"),
            }
        } else if is(b"ticks") {
            let mut b = Buf::new();
            b.s("uptime ")
                .n(TICKS.load(Ordering::SeqCst) / 100)
                .s(" s, ticks ")
                .n(TICKS.load(Ordering::SeqCst))
                .s(", switches ")
                .n(tasks::SWITCHES.load(Ordering::SeqCst));
            self.push_line(b.as_str().as_bytes());
        } else if is(b"about") {
            self.push_line(b"Flow OS on our own Rust kernel: no firmware since");
            self.push_line(b"ExitBootServices. NVMe/AHCI writing, ring 3, PE proof, RTC.");
        } else if is(b"ls") {
            let mut entries = [NO_FILE; storage::MAX_LISTED];
            let count = disk(|| storage::list_dir(arg, &mut entries));
            if count == 0 {
                self.push_line(b"ls: nothing there (or no disk)");
            }
            for e in &entries[..count] {
                let mut b = Buf::new();
                b.s(core::str::from_utf8(&e.name[..e.name_len]).unwrap_or("?"));
                if e.directory {
                    b.s("/   folder");
                } else {
                    b.s("   ").n(e.size as u64).s(" B");
                }
                self.push_line(b.as_str().as_bytes());
            }
        } else if is(b"cat") {
            if arg.is_empty() || arg.eq_ignore_ascii_case(b"HELLO.EXE") {
                self.push_line(b"cat: name a text file; 'hello' runs the EXE");
                return;
            }
            let mut buf = [0u8; 512];
            match disk(|| storage::read_file(arg, &mut buf)) {
                Some(n) if n > 0 => self.push_text(&buf[..n]),
                _ => self.push_line(b"cat: not found on the data disk"),
            }
        } else if is(b"disks") || is(b"nvme") {
            match storage::mounted() {
                None => self.push_line(b"disks: no NVMe or AHCI disk mounted"),
                Some(d) => {
                    let mut b = Buf::new();
                    b.s(if d.nvme { "NVMe " } else { "AHCI " })
                        .s(core::str::from_utf8(&d.model[..d.model_len]).unwrap_or("?"))
                        .s("  PCI ")
                        .n(d.bus as u64)
                        .s(":")
                        .n(d.device as u64)
                        .s(".")
                        .n(d.function as u64);
                    self.push_line(b.as_str().as_bytes());
                    let mut b = Buf::new();
                    if d.nvme {
                        b.s("namespace ").n(d.namespace as u64);
                    } else {
                        b.s("SATA port ").n(d.port as u64);
                    }
                    b.s(", ").n(d.sectors).s(" sectors of 512 B, polling");
                    self.push_line(b.as_str().as_bytes());
                    let mut b = Buf::new();
                    b.s(if d.flowdata { "FLOWDATA" } else { "FAT32" })
                        .s(" at LBA ")
                        .n(d.partition_start)
                        .s(", ")
                        .n(d.partition_sectors)
                        .s(" sectors, ")
                        .s(if d.writable {
                            "guarded writing"
                        } else {
                            "read-only"
                        });
                    self.push_line(b.as_str().as_bytes());
                }
            }
            let mut inventory = [storage::NO_AHCI; 16];
            let count = storage::ahci_disks(&mut inventory);
            if count > 0 {
                self.push_line(b"AHCI inventory:");
                for d in &inventory[..count] {
                    self.disk_line("", *d);
                }
            }
        } else if is(b"install") {
            self.install_command(arg);
        } else if is(b"usb") {
            if arg.eq_ignore_ascii_case(b"ls") || (arg.len()>3 && arg[..3].eq_ignore_ascii_case(b"ls ")) {
                let path = if arg.len()==2 { &[][..] } else { arg[3..].trim_ascii() };
                match usb::list_storage_path(path) {
                    Ok(listing) => {
                        self.push_line(match listing.kind {
                            usb::fat::Kind::Fat16 => b"USB FAT16 directory (read only):",
                            usb::fat::Kind::Fat32 => b"USB FAT32 directory (read only):",
                        });
                        for item in &listing.entries[..listing.count] {
                            let mut b = Buf::new();
                            b.s(core::str::from_utf8(&item.name[..item.name_len]).unwrap_or("?"));
                            if item.directory {
                                b.s("/");
                            } else {
                                b.s("  ").n(u64::from(item.size)).s(" bytes");
                            }
                            self.push_line(b.as_str().as_bytes());
                        }
                        if listing.count == 0 { self.push_line(b"(no supported entries)"); }
                        if listing.truncated { self.push_line(b"(listing limit reached)"); }
                    }
                    Err(why) => self.push_line(why.as_bytes()),
                }
                return;
            }
            if arg.len() > 4 && arg[..4].eq_ignore_ascii_case(b"cat ") {
                match usb::preview_storage(arg[4..].trim_ascii()) {
                    Ok(data) => {
                        let mut b = Buf::new();
                        b.s("USB read only; ").n(data.count as u64).s(" bytes (ASCII preview):");
                        self.push_line(b.as_str().as_bytes());
                        self.push_text(&data.bytes[..data.count]);
                    }
                    Err(why) => self.push_line(why.as_bytes()),
                }
                return;
            }
            if !arg.is_empty() {
                self.push_line(b"Use: usb, usb ls [DIR], usb cat DIR/NAME.TXT");
                return;
            }
            let u = usb::status();
            if !u.present {
                self.push_line(b"usb: no xHCI controller, PS/2 only");
            } else {
                let mut b = Buf::new();
                b.s("xHCI keyboards ")
                    .n(u.keyboards as u64)
                    .s("  mice ")
                    .n(u.mice as u64)
                    .s("  key reports ")
                    .n(u.key_reports)
                    .s("  mouse reports ")
                    .n(u.mouse_reports);
                self.push_line(b.as_str().as_bytes());
                let mut b = Buf::new();
                b.s("USB BOT storage: ")
                    .n(u.storage_detected as u64)
                    .s(" detected; ")
                    .n(u.storage_readable as u64)
                    .s(" read probe passed (not mounted)");
                self.push_line(b.as_str().as_bytes());
                if u.storage_available {
                    self.push_line(b"Read only: usb ls [DIR] | usb cat DIR/NAME.TXT");
                } else {
                    self.push_line(b"No readable USB disk available; reconnect and reboot.");
                }
                return;
            }
        } else if is(b"gpu") {
            let g = gpu::status();
            let v = gpu::vga_status();
            if v.present {
                let mut b = Buf::new();
                b.s(match v.kind { 1 => "QXL VBE 1b36:0100 PCI ", 2 => "VMware SVGA II 15ad:0405 PCI ", _ => "Bochs/QEMU std VGA 1234:1111 PCI " })
                    .n(v.bus as u64)
                    .s(":")
                    .n(v.device as u64)
                    .s(".")
                    .n(v.function as u64)
                    .s(" rev ")
                    .n(v.revision as u64)
                    .s("  VBE ")
                    .hex(v.vbe_id as u64);
                self.push_line(b.as_str().as_bytes());
                let mut b = Buf::new();
                b.s("VRAM ")
                    .n(v.vram / 1048576)
                    .s(" MiB  BAR0 ")
                    .n(v.bar_bytes / 1048576)
                    .s(" MiB at ")
                    .hex(v.lfb)
                    .s("  limits ")
                    .n(v.max_width as u64)
                    .s("x")
                    .n(v.max_height as u64)
                    .s("x")
                    .n(v.max_bpp as u64);
                self.push_line(b.as_str().as_bytes());
                let mut b = Buf::new();
                b.s("mode ")
                    .n(v.width as u64)
                    .s("x")
                    .n(v.height as u64)
                    .s("x32 LFB, read back  presents ")
                    .n(v.presents);
                self.push_line(b.as_str().as_bytes());
                let mut b = Buf::new();
                b.s("dirty: full ")
                    .n(v.full_presents)
                    .s(" partial ")
                    .n(v.partial_presents)
                    .s(" unchanged ")
                    .n(v.unchanged_presents)
                    .s(" last ")
                    .n(v.last_dirty_bytes)
                    .s("B/")
                    .n(v.last_bands as u64)
                    .s(" bands LFB ")
                    .n(v.copied_bytes)
                    .s(if v.shadow != 0 {
                        "B shadow"
                    } else {
                        "B no shadow"
                    });
                self.push_line(b.as_str().as_bytes());
                self.push_line(b"CPU pixels, no acceleration/3D; DirectX unsupported here");
            } else if !g.present {
                self.push_line(b"gpu: no supported card; UEFI GOP framebuffer, CPU rendering");
            } else {
                let mut b = Buf::new();
                b.s("VirtIO-GPU PCI ")
                    .n(g.bus as u64)
                    .s(":")
                    .n(g.device as u64)
                    .s(".")
                    .n(g.function as u64)
                    .s("  scanouts ")
                    .n(g.scanouts as u64)
                    .s("  preferred ")
                    .n(g.preferred_width as u64)
                    .s("x")
                    .n(g.preferred_height as u64);
                self.push_line(b.as_str().as_bytes());
                let mut b = Buf::new();
                b.s("2 B8G8R8X8 resources ")
                    .n(g.width as u64)
                    .s("x")
                    .n(g.height as u64)
                    .s("  EDID ")
                    .n(g.edid_bytes as u64)
                    .s(" B  capsets ")
                    .n(g.capsets as u64)
                    .s(if g.virgl_offered {
                        "  VirGL offered, not used"
                    } else {
                        "  no VirGL"
                    });
                self.push_line(b.as_str().as_bytes());
                let mut b = Buf::new();
                b.s("presents ")
                    .n(g.presents)
                    .s("  commands ")
                    .n(g.commands)
                    .s("  errors ")
                    .n(g.errors)
                    .s("  transfer+scanout+flush");
                self.push_line(b.as_str().as_bytes());
                let mut b = Buf::new();
                b.s("program pool ")
                    .n(g.pool_resources as u64)
                    .s(" resources, 2 contexts  live ")
                    .n(g.program_contexts as u64)
                    .s("/")
                    .n(g.program_resources as u64)
                    .s("  uploads ")
                    .n(g.program_uploads)
                    .s("  presents ")
                    .n(g.program_presents)
                    .s(if g.program_scanout {
                        "  program on scanout"
                    } else {
                        ""
                    });
                self.push_line(b.as_str().as_bytes());
                let mut b = Buf::new();
                b.s("dirty bands: full ")
                    .n(g.full_presents)
                    .s("  partial ")
                    .n(g.partial_presents)
                    .s("  unchanged ")
                    .n(g.unchanged_presents)
                    .s("  last ")
                    .n(g.last_dirty_bytes)
                    .s(" B in ")
                    .n(g.last_bands as u64)
                    .s(" bands  sent ")
                    .n(g.transferred_bytes)
                    .s(" B");
                self.push_line(b.as_str().as_bytes());
                self.push_line(b"CPU pixels; bounded COM/DirectX, no VirGL/3D/shaders");
            }
            let (cards, count) = gpu::display_cards();
            for card in &cards[..count] {
                let mut b = Buf::new();
                b.s("PCI ")
                    .n(card.bus as u64)
                    .s(":")
                    .n(card.device as u64)
                    .s(".")
                    .n(card.function as u64)
                    .s(" ")
                    .s(gpu::vendor_name(card.vendor))
                    .s(" ")
                    .hex(card.vendor as u64)
                    .s(":")
                    .hex(card.id as u64)
                    .s(" class ")
                    .hex(card.class as u64)
                    .s(" rev ")
                    .n(card.revision as u64);
                self.push_line(b.as_str().as_bytes());
            }
        } else if is(b"net") || is(b"ip") {
            let n = net::status();
            if !n.present {
                self.push_line(b"net: no e1000 found");
            } else {
                let mut b = Buf::new();
                b.s("e1000 ");
                push_mac(&mut b, n.mac);
                b.s(if n.link { "  link up" } else { "  link down" });
                self.push_line(b.as_str().as_bytes());
                if !n.link {
                    self.push_line(b"no IPv4 address (Ethernet disconnected)");
                } else if n.ip == [0; 4] {
                    self.push_line(b"no IPv4 address yet (waiting for DHCP)");
                } else {
                    let mut b = Buf::new();
                    b.s("ip ");
                    push_ip(&mut b, n.ip);
                    b.s("  mask ");
                    push_ip(&mut b, n.mask);
                    b.s(if n.dhcp { "  DHCP" } else { "" });
                    self.push_line(b.as_str().as_bytes());
                    let mut b = Buf::new();
                    b.s("gateway ");
                    push_ip(&mut b, n.gateway);
                    b.s("  dns ");
                    push_ip(&mut b, n.dns);
                    self.push_line(b.as_str().as_bytes());
                }
                let mut b = Buf::new();
                b.s("rx ").n(n.rx).s(" packets  tx ").n(n.tx).s(" packets");
                self.push_line(b.as_str().as_bytes());
            }
        } else if is(b"ping") {
            match parse_ip(arg) {
                Some(target) => match net::ping(target) {
                    Ok(ticks) => {
                        let mut b = Buf::new();
                        b.s("reply from ");
                        push_ip(&mut b, target);
                        b.s(" in ").n(ticks * 10).s(" ms (100 Hz ticks)");
                        self.push_line(b.as_str().as_bytes());
                    }
                    Err(e) => {
                        let mut b = Buf::new();
                        b.s("ping: ").s(e);
                        self.push_line(b.as_str().as_bytes());
                    }
                },
                None => self.push_line(b"ping <IPv4 address>, for example ping 10.0.2.2"),
            }
        } else if is(b"dns") {
            if arg.is_empty() {
                self.push_line(b"dns <name>, for example dns example.com");
            } else {
                match net::dns_lookup(arg) {
                    Ok(ip) => {
                        let mut b = Buf::new();
                        b.s(core::str::from_utf8(arg).unwrap_or("?")).s(" = ");
                        push_ip(&mut b, ip);
                        self.push_line(b.as_str().as_bytes());
                    }
                    Err(e) => {
                        let mut b = Buf::new();
                        b.s("dns: ").s(e);
                        self.push_line(b.as_str().as_bytes());
                    }
                }
            }
        } else if is(b"http") || is(b"get") {
            let mut parts: [&[u8]; 3] = [b"", b"", b""];
            let mut count = 0;
            for part in arg.split(|&b| b == b' ').filter(|p| !p.is_empty()) {
                if count < 3 {
                    parts[count] = part;
                }
                count += 1;
            }
            let (mut port, mut path): (u16, &[u8]) = (80, b"/");
            let mut valid = (1..=3).contains(&count);
            if count >= 2 {
                if parts[1].first() == Some(&b'/') {
                    path = parts[1];
                    valid = count == 2;
                } else {
                    match core::str::from_utf8(parts[1])
                        .ok()
                        .and_then(|t| t.parse::<u16>().ok())
                    {
                        Some(parsed) => port = parsed,
                        None => valid = false,
                    }
                    if count == 3 {
                        path = parts[2];
                    }
                }
            }
            if !valid {
                self.push_line(b"http <host> [port] [path]  (plain; HTTPS is the browser, Mozilla roots)");
            } else {
                let mut buf = [0u8; 4096];
                match net::http_get(parts[0], port, path, false, 0, b"", b"", &mut buf) {
                    Ok(reply) => {
                        let text = &buf[..reply.bytes];
                        let status_end =
                            text.iter().position(|&b| b == b'\n').unwrap_or(text.len());
                        self.push_text(&text[..status_end]);
                        let mut b = Buf::new();
                        b.s("TCP: ").n(reply.bytes as u64).s(" bytes");
                        if reply.truncated {
                            b.s(" (truncated at 4096)");
                        }
                        self.push_line(b.as_str().as_bytes());
                        let body = text
                            .windows(4)
                            .position(|w| w == b"\r\n\r\n")
                            .map(|i| &text[i + 4..])
                            .or_else(|| {
                                text.windows(2)
                                    .position(|w| w == b"\n\n")
                                    .map(|i| &text[i + 2..])
                            })
                            .unwrap_or(b"");
                        let mut shown = 0;
                        for line in body.split(|&b| b == b'\n') {
                            if shown >= 5 {
                                self.push_line(b"... (more body not shown)");
                                break;
                            }
                            if !line.trim_ascii().is_empty() {
                                self.push_text(line);
                                shown += 1;
                            }
                        }
                    }
                    Err(e) => {
                        let mut b = Buf::new();
                        b.s("http: ").s(e);
                        self.push_line(b.as_str().as_bytes());
                    }
                }
            }
        } else if is(b"tls") {
            // The diagnostic is the foundation's only kernel caller:
            // it runs the published vectors and the refusals and says
            // plainly where the roots live.  Nothing here touches
            // the network, on purpose (tls.rs header).
            let ok = tls::self_test();
            let passed = ok.iter().filter(|x| **x).count();
            self.push_line(b"TLS 1.3 - verified HTTPS with Mozilla roots on disk");
            for (i, name) in tls::SELF_TEST_NAMES.iter().enumerate() {
                let mut b = Buf::new();
                b.s(if ok[i] { "ok   " } else { "FAIL " }).s(name);
                self.push_line(b.as_str().as_bytes());
            }
            let mut b = Buf::new();
            b.s("self-test ")
                .n(passed as u64)
                .s("/")
                .n(ok.len() as u64)
                .s("  one suite: ChaCha20-Poly1305 + X25519");
            self.push_line(b.as_str().as_bytes());
            let mut b = Buf::new();
            b.s("named TLS state: keys ")
                .n(core::mem::size_of::<tls::TrafficKeys>() as u64)
                .s(" B a direction, handshake secrets ")
                .n(core::mem::size_of::<tls::HandshakeSecrets>() as u64)
                .s(" B; HTTPS workspace ")
                .n(core::mem::size_of::<https::Workspace>() as u64)
                .s(" B, TCP stream ")
                .n(core::mem::size_of::<net::TcpStream>() as u64)
                .s(" B");
            self.push_line(b.as_str().as_bytes());
            self.push_line(b"X.509 chain, host, dates, ECDSA/RSA and Finished MACs");
            let mut b = Buf::new();
            b.s("check whole before any request. Mozilla NSS ")
                .s(roots::NSS_VERSION)
                .s(": ")
                .n(roots::ROOT_COUNT as u64)
                .s(" website");
            self.push_line(b.as_str().as_bytes());
            self.push_line(b"roots on disk, one loaded a chain, no revocation yet.");
            serial::write(b"desktop: tls self-test passed=");
            serial::num(passed as u64);
            serial::write(b"/");
            serial::num(ok.len() as u64);
            serial::write(b" keys=");
            serial::num(core::mem::size_of::<tls::TrafficKeys>() as u64);
            serial::write(b" secrets=");
            serial::num(core::mem::size_of::<tls::HandshakeSecrets>() as u64);
            serial::write(b" workspace=");
            serial::num(core::mem::size_of::<https::Workspace>() as u64);
            serial::write(b" stream=");
            serial::num(core::mem::size_of::<net::TcpStream>() as u64);
            serial::write(b" roots=mozilla-nss-");
            serial::write(roots::NSS_VERSION.as_bytes());
            serial::write(b" count=");
            serial::num(roots::ROOT_COUNT as u64);
            serial::write(b" store=");
            serial::num(roots::STORE_BYTES as u64);
            serial::write(b"\n");
        } else if is(b"certcheck") {
            self.certcheck(arg);
        } else if is(b"hello") || is(b"hello.exe") {
            self.launch_pe(b"HELLO.EXE", arg);
        } else if is(b"filetest") || is(b"filetest.exe") {
            self.launch_pe(b"FILETEST.EXE", arg);
        } else if is(b"run") {
            let split = arg.iter().position(|&b| b == b' ').unwrap_or(arg.len());
            let (name, args) = (&arg[..split], arg[split..].trim_ascii());
            if name.is_empty() {
                self.push_line(b"usage: run <path.EXE> [args]");
            } else {
                self.launch_pe(name, args);
            }
        } else if is(b"power") || is(b"acpi") {
            self.power_lines();
        } else if is(b"sound") || is(b"audio") {
            self.sound_lines();
        } else if is(b"beep") {
            let mut numbers = [880u32, 600];
            let mut valid = true;
            for (i, part) in arg
                .split(|&b| b == b' ')
                .filter(|p| !p.is_empty())
                .enumerate()
            {
                match (i < 2)
                    .then(|| core::str::from_utf8(part).ok()?.parse::<u32>().ok())
                    .flatten()
                {
                    Some(value) => numbers[i] = value,
                    None => valid = false,
                }
            }
            if valid {
                let result = audio::beep(numbers[0], numbers[1]);
                self.played_line("beep", result);
            } else {
                self.push_line(b"beep [100-4000 Hz] [50-1200 ms]");
            }
        } else if is(b"play") {
            if arg.is_empty() {
                self.push_line(b"play <file.WAV/MP3>  (try TONE.WAV)");
            } else {
                let result = audio::play_file(arg);
                self.played_line("played", result);
            }
        } else if is(b"shutdown") || is(b"poweroff") {
            if !arg.is_empty() {
                self.push_line(b"shutdown takes no arguments; it asks first");
            } else if power::info().s5.is_none() {
                self.push_line(b"shutdown: no verified ACPI S5 on this machine");
            } else {
                self.pending_power = 1;
                serial::write(b"desktop: shutdown asked, waiting for yes/cancel\n");
                self.push_line(b"Shut down Flow OS? Type 'yes' to confirm, 'cancel' to stay.");
            }
        } else if is(b"reboot") || is(b"restart") {
            if !arg.is_empty() {
                self.push_line(b"reboot takes no arguments; it asks first");
            } else {
                self.pending_power = 2;
                serial::write(b"desktop: reboot asked, waiting for yes/cancel\n");
                self.push_line(b"Reboot Flow OS? Type 'yes' to confirm, 'cancel' to stay.");
            }
        } else if is(b"lock") {
            if self.account.is_some() {
                self.lock_screen(b"terminal");
            } else {
                self.push_line(b"no account yet: Settings, Account, makes one");
            }
        } else if is(b"scan") {
            // Flow Shield (shield.rs): the whole bounded walk under
            // the one disk lock, like the installer, and every line
            // to the Terminal and the serial log alike so the
            // report can be checked after the screen has scrolled.
            disk(|| {
                shield::scan(arg, &mut |line| {
                    serial::write(b"shield: ");
                    serial::write(line);
                    serial::write(b"\n");
                    self.push_line(line);
                })
            });
            self.notify(1, b"Flow Shield scan finished");
        } else if is(b"tasks") || is(b"ps") {
            self.tasks_lines();
        } else if is(b"photos") {
            self.focus(PHOTOS);
        } else if is(b"music") {
            self.focus(MUSIC);
        } else if is(b"video") {
            if arg.is_empty() {
                self.focus(VIDEO);
            } else {
                self.open_video_path(arg);
                self.focus(VIDEO);
            }
        } else if is(b"calendar") {
            self.focus(CALENDAR);
        } else if is(b"store") {
            self.store_command(arg);
        } else if is(b"backup") {
            self.backup_command(arg);
        } else if is(b"taskmgr") {
            self.focus(TASKS_APP);
        } else if is(b"kill") || is(b"end") {
            if arg.eq_ignore_ascii_case(b"exe") {
                self.end_exe();
            } else {
                self.push_line(b"kill exe   (the one kill Flow has; kernel tasks stay)");
            }
        } else if is(b"notify") {
            if arg.is_empty() {
                self.push_line(b"notify <text>");
            } else {
                let mut text = [0u8; 96];
                let n = arg.len().min(text.len());
                text[..n].copy_from_slice(&arg[..n]);
                self.notify(0, &text[..n]);
                self.push_line(b"notification raised");
            }
        } else if is(b"notifications") {
            if arg.eq_ignore_ascii_case(b"clear") {
                self.notification_count = 0;
                self.toast_until = 0;
                serial::write(b"desktop: notifications cleared\n");
                self.push_line(b"notifications cleared");
            } else if self.notification_count == 0 {
                self.push_line(b"no notifications");
            } else {
                let now = TICKS.load(Ordering::SeqCst);
                for i in (0..self.notification_count).rev() {
                    let n = self.notifications[i];
                    let mut b = Buf::new();
                    b.s("notification ").n((now - n.tick) / 100).s("s ago: ");
                    b.s(core::str::from_utf8(&n.text[..n.len.min(58)]).unwrap_or("?"));
                    serial::write(b.as_str().as_bytes());
                    serial::write(b"\n");
                    self.push_line(b.as_str().as_bytes());
                }
            }
        } else if is(b"lang") || is(b"kbd") || is(b"keyboard") {
            // Two facts, two commands, and an unknown value changes
            // neither: Arabic and English are all Flow has.
            let wanted = if arg.eq_ignore_ascii_case(b"ar") {
                Some(true)
            } else if arg.eq_ignore_ascii_case(b"en") {
                Some(false)
            } else {
                None
            };
            match wanted {
                Some(arabic) if is(b"lang") => {
                    self.set_system_language(arabic, b"terminal");
                    self.push_line(if arabic {
                        b"system language: Arabic (whole interface, saved)"
                    } else {
                        b"system language: English (whole interface, saved)"
                    });
                }
                Some(arabic) => {
                    self.set_keyboard(arabic, b"terminal");
                    self.push_line(if arabic {
                        b"keyboard: Arabic (editor types Arabic; this console stays Latin)"
                    } else {
                        b"keyboard: English (interface language unchanged)"
                    });
                }
                None => self.push_line(
                    b"lang ar|en  or  kbd ar|en   (only Arabic/English exist; no Chinese yet)",
                ),
            }
        } else {
            let mut b = Buf::new();
            b.s("unknown command: ")
                .s(core::str::from_utf8(word).unwrap_or("?"))
                .s("  (try help)");
            self.push_line(b.as_str().as_bytes());
        }
    }

    // ---- browser ---------------------------------------------------------------
    // One address, one bounded reply, readable text, clickable
    // links and a memory-only history.  Every fetch is
    // net::http_get itself -- e1000, ARP, IPv4, DNS for a name, TCP,
    // HTTP/1.1 GET -- never a local imitation of a page, and a
    // redirect or a link is another real fetch of the address
    // browser.rs resolved.  It blocks the desktop task while it
    // runs, exactly as the Terminal's http command does; the
    // scheduler and interrupts keep running.

    fn set_browser_status(&mut self, bytes: &[u8]) {
        self.br_tabs[self.br_tab].status_len = bytes.len().min(self.br_tabs[self.br_tab].status.len());
        self.br_tabs[self.br_tab].status[..self.br_tabs[self.br_tab].status_len].copy_from_slice(&bytes[..self.br_tabs[self.br_tab].status_len]);
    }

    fn set_browser_text(&mut self, bytes: &[u8]) {
        self.br_tabs[self.br_tab].text_len = bytes.len().min(self.br_tabs[self.br_tab].text.len());
        self.br_tabs[self.br_tab].text[..self.br_tabs[self.br_tab].text_len].copy_from_slice(&bytes[..self.br_tabs[self.br_tab].text_len]);
        self.br_tabs[self.br_tab].scroll = 0;
    }

    /// Flow's start page, for a fresh tab or the menu's Start
    /// page: a real drawn page (draw_browser_home), not fetched
    /// text and not a pretend site.  The tab's own history is
    /// kept, so the page can offer the addresses this session
    /// really visited and Back can return to the page that was
    /// on screen; the start page itself is never a history
    /// entry, and nothing about it is written to disk.
    fn browser_start_page(&mut self, at: usize) {
        let old = self.br_tabs[at];
        self.br_tabs[at] = NO_TAB;
        let tab = &mut self.br_tabs[at];
        tab.history = old.history;
        tab.history_lens = old.history_lens;
        tab.history_count = old.history_count;
        tab.history_at = old.history_at;
        tab.home = true;
        tab.home_focus = true;
        let status = b"HTTP/HTTPS (Mozilla roots), site colours, PNG/JPEG/GIF; no JavaScript yet.";
        tab.status[..status.len()].copy_from_slice(status);
        tab.status_len = status.len();
    }

    /// The addresses the start page may offer: pages this session
    /// really loaded, newest first in this tab and then the other
    /// tabs', each once, at most four.  Memory only, read from the
    /// tabs' own histories; no site is invented, and a fresh
    /// session honestly offers none.
    fn browser_recent(&self) -> ([[u8; browser::MAX_URL]; 4], [usize; 4], usize) {
        let mut out = [[0u8; browser::MAX_URL]; 4];
        let mut lens = [0usize; 4];
        let mut count = 0;
        for pass in 0..self.br_tab_count {
            let at = if pass == 0 {
                self.br_tab
            } else if pass <= self.br_tab {
                pass - 1
            } else {
                pass
            };
            let tab = &self.br_tabs[at];
            for i in (0..tab.history_count).rev() {
                let address = &tab.history[i][..tab.history_lens[i]];
                if count < 4
                    && !address.is_empty()
                    && !(0..count).any(|j| &out[j][..lens[j]] == address)
                {
                    out[count][..address.len()].copy_from_slice(address);
                    lens[count] = address.len();
                    count += 1;
                }
            }
        }
        (out, lens, count)
    }

    /// Drop the memory-only session cookies: the toolbar menu's
    /// row and the start page's card are this one action.
    fn browser_clear_cookies(&mut self) {
        let had = self.br_cookie_count;
        self.br_cookies = [browser::NO_COOKIE; browser::MAX_COOKIES];
        self.br_cookie_count = 0;
        self.set_browser_status(if had > 0 {
            b"Session cookies cleared; they were only ever in memory." as &[u8]
        } else {
            b"No session cookies held; nothing to clear."
        });
        serial::write(b"desktop: browser cookies cleared had=");
        serial::num(had as u64);
        serial::write(b"\n");
    }

    /// Whether Reload has anything real to do: a page on screen,
    /// or an address typed.  The start page with nothing typed
    /// has neither, so its Reload is dim rather than a pretend
    /// refetch of a page that was never fetched.
    fn browser_can_reload(&self) -> bool {
        let tab = &self.br_tabs[self.br_tab];
        (!tab.home && tab.history_count > 0) || tab.url_len > 0
    }

    fn browser_tab_log(&self, what: &[u8]) {
        serial::write(b"desktop: browser tab ");
        serial::write(what);
        serial::write(b" at=");
        serial::num(self.br_tab as u64);
        serial::write(b" count=");
        serial::num(self.br_tab_count as u64);
        serial::write(b" url=");
        let tab = &self.br_tabs[self.br_tab];
        serial::write(&tab.url[..tab.url_len]);
        serial::write(b" text=");
        serial::num(tab.text_len as u64);
        serial::write(b" history=");
        serial::num(tab.history_count as u64);
        serial::write(b"\n");
    }

    fn browser_tab_new(&mut self) {
        if self.br_tab_count >= BR_TABS {
            self.set_browser_status(b"4 tabs is Flow's light limit; close one to open another.");
            self.browser_tab_log(b"limit");
            return;
        }
        let at = self.br_tab_count;
        self.br_tab_count += 1;
        self.browser_start_page(at);
        self.br_tab = at;
        self.br_ext_open = false;
        self.br_menu_open = false;
        self.browser_tab_log(b"new");
    }

    fn browser_tab_switch(&mut self, at: usize) {
        if at >= self.br_tab_count || at == self.br_tab { return; }
        self.br_tab = at;
        self.br_ext_open = false;
        self.br_menu_open = false;
        self.browser_tab_log(b"switch");
    }

    fn browser_tab_close(&mut self, at: usize) {
        if at >= self.br_tab_count { return; }
        if self.br_tab_count == 1 {
            // The last tab closes the window, as a browser's does;
            // the tab itself is still there when it reopens.
            self.windows[BROWSER].open = false;
            self.windows[BROWSER].minimized = false;
            self.browser_tab_log(b"close-window");
            return;
        }
        self.br_tabs.copy_within(at + 1..self.br_tab_count, at);
        br_pixels().copy_within(at + 1..self.br_tab_count, at);
        self.br_tab_count -= 1;
        self.br_tabs[self.br_tab_count] = NO_TAB;
        if at < self.br_tab { self.br_tab -= 1; }
        if self.br_tab >= self.br_tab_count { self.br_tab = self.br_tab_count - 1; }
        self.br_ext_open = false;
        self.br_menu_open = false;
        self.browser_tab_log(b"close");
    }

    /// One toolbar-menu action.  Every item is a thing the browser
    /// already really does -- a new tab, a refetch, the start page,
    /// the extensions panel, dropping the memory-only session
    /// cookies, closing the tab -- and nothing is drawn that the
    /// kernel cannot do (no bookmarks, downloads or settings page
    /// is pretended here).
    fn browser_menu_action(&mut self, item: usize) {
        self.br_menu_open = false;
        serial::write(b"desktop: browser menu item=");
        serial::num(item as u64);
        serial::write(b"\n");
        match item {
            0 => self.browser_tab_new(),
            1 => self.browser_history_step(3),
            2 => {
                let at = self.br_tab;
                self.browser_start_page(at);
                self.br_ext_open = false;
                self.browser_tab_log(b"start-page");
            }
            3 => self.br_ext_open = true,
            4 => self.browser_clear_cookies(),
            _ => {
                let at = self.br_tab;
                self.browser_tab_close(at);
            }
        }
    }

    fn browser_error(&mut self, error: &str) {
        self.br_tabs[self.br_tab].home = false;
        self.br_tabs[self.br_tab].home_focus = false;
        self.br_tabs[self.br_tab].title_len = 0;
        self.br_tabs[self.br_tab].link_count = 0;
        self.br_tabs[self.br_tab].form = None;
        self.br_tabs[self.br_tab].img_slot = [255; browser::MAX_IMAGE_CANDIDATES];
        self.br_tabs[self.br_tab].style_count = 0;
        self.br_tabs[self.br_tab].page_bg = 0;
        self.br_tabs[self.br_tab].css_rules = 0;
        self.br_tabs[self.br_tab].form_focus = false;
        let mut status = [0u8; 192];
        let mut n = 0;
        append_bytes(&mut status, &mut n, b"Error: ");
        append_bytes(&mut status, &mut n, error.as_bytes());
        self.set_browser_status(&status[..n]);
        let mut text = [0u8; 512];
        let mut n = 0;
        append_bytes(&mut text, &mut n, b"Could not load this address.\n\n");
        append_bytes(&mut text, &mut n, error.as_bytes());
        append_bytes(
            &mut text,
            &mut n,
            b"\n\nFlow speaks HTTP/1.1, and verified TLS 1.3 with Mozilla roots on disk, to one IPv4 address or DNS name at a time. Check the host, port and path, then press Enter again. The history was not changed, so Back still works.",
        );
        self.set_browser_text(&text[..n]);
        serial::write(b"desktop: browser error: ");
        serial::write(error.as_bytes());
        serial::write(b"\n");
    }

    fn queue_browser(&mut self) {
        if self.br_tabs[self.br_tab].url_len == 0 {
            self.set_browser_status(b"Type an address first, then confirm it.");
            serial::write(b"desktop: browser confirm with no address\n");
            return;
        }
        self.br_nav = 0;
        self.br_post_len = 0;
        self.set_browser_status(b"Loading over e1000, DNS/TCP/HTTP...");
        self.br_pending = true;
    }

    /// Fetch one named address next update, with what a loaded page
    /// should do to the history (see `br_nav`).  The address bar
    /// shows the target at once, so an error names what was tried.
    fn queue_browser_to(&mut self, address: &[u8], nav: u8) {
        self.br_tabs[self.br_tab].url_len = address.len().min(self.br_tabs[self.br_tab].url.len());
        self.br_tabs[self.br_tab].url[..self.br_tabs[self.br_tab].url_len].copy_from_slice(&address[..self.br_tabs[self.br_tab].url_len]);
        self.br_tabs[self.br_tab].cursor = self.br_tabs[self.br_tab].url_len;
        self.br_nav = nav;
        self.br_post_len = 0;
        self.set_browser_status(b"Loading over e1000, DNS/TCP/HTTP...");
        self.br_pending = true;
    }

    fn browser_history_step(&mut self, nav: u8) {
        if self.br_tabs[self.br_tab].home {
            // The start page is not a history entry: Back refetches
            // the page that was on screen, a typed address is what
            // Reload confirms, and Forward has nothing to step to.
            match nav {
                1 if self.br_tabs[self.br_tab].history_count > 0 => {
                    let at = self.br_tabs[self.br_tab].history_at;
                    let address = self.br_tabs[self.br_tab].history[at];
                    self.queue_browser_to(&address[..self.br_tabs[self.br_tab].history_lens[at]], 3);
                }
                3 if self.br_tabs[self.br_tab].url_len > 0 => self.queue_browser(),
                _ => {}
            }
            return;
        }
        let at = match nav {
            1 if self.br_tabs[self.br_tab].history_count > 0 && self.br_tabs[self.br_tab].history_at > 0 => self.br_tabs[self.br_tab].history_at - 1,
            2 if self.br_tabs[self.br_tab].history_at + 1 < self.br_tabs[self.br_tab].history_count => self.br_tabs[self.br_tab].history_at + 1,
            3 if self.br_tabs[self.br_tab].history_count > 0 => self.br_tabs[self.br_tab].history_at,
            3 if self.br_tabs[self.br_tab].url_len > 0 => return self.queue_browser(),
            _ => return,
        };
        let address = self.br_tabs[self.br_tab].history[at];
        self.queue_browser_to(&address[..self.br_tabs[self.br_tab].history_lens[at]], nav);
    }

    /// Record a page that really loaded -- an HTTP error page
    /// included, a network or parse failure never -- and put its
    /// final address in the bar.  A new page drops any forward
    /// entries and, past ten, the oldest; loading the page already
    /// on screen again is not a second entry.  Back, forward and
    /// reload move only now, so a failed step changes nothing, and
    /// the entry takes the address the redirects really ended at.
    fn browser_loaded(&mut self, address: &[u8]) {
        match self.br_nav {
            1 => self.br_tabs[self.br_tab].history_at = self.br_tabs[self.br_tab].history_at.saturating_sub(1),
            2 => self.br_tabs[self.br_tab].history_at = (self.br_tabs[self.br_tab].history_at + 1).min(self.br_tabs[self.br_tab].history_count - 1),
            3 if self.br_tabs[self.br_tab].history_count > 0 => {}
            _ => {
                if self.br_tabs[self.br_tab].history_count > 0
                    && self.br_tabs[self.br_tab].history[self.br_tabs[self.br_tab].history_at]
                        [..self.br_tabs[self.br_tab].history_lens[self.br_tabs[self.br_tab].history_at]]
                        == *address
                {
                    self.br_tabs[self.br_tab].url_len = address.len();
                    self.br_tabs[self.br_tab].url[..address.len()].copy_from_slice(address);
                    self.br_tabs[self.br_tab].cursor = self.br_tabs[self.br_tab].url_len;
                    return;
                }
                if self.br_tabs[self.br_tab].history_count > 0 {
                    self.br_tabs[self.br_tab].history_count = self.br_tabs[self.br_tab].history_at + 1;
                }
                if self.br_tabs[self.br_tab].history_count == self.br_tabs[self.br_tab].history.len() {
                    self.br_tabs[self.br_tab].history.copy_within(1.., 0);
                    self.br_tabs[self.br_tab].history_lens.copy_within(1.., 0);
                    self.br_tabs[self.br_tab].history_count -= 1;
                }
                self.br_tabs[self.br_tab].history_at = self.br_tabs[self.br_tab].history_count;
                self.br_tabs[self.br_tab].history_count += 1;
            }
        }
        self.br_tabs[self.br_tab].history[self.br_tabs[self.br_tab].history_at][..address.len()].copy_from_slice(address);
        self.br_tabs[self.br_tab].history_lens[self.br_tabs[self.br_tab].history_at] = address.len();
        self.br_tabs[self.br_tab].url_len = address.len();
        self.br_tabs[self.br_tab].url[..address.len()].copy_from_slice(address);
        self.br_tabs[self.br_tab].cursor = self.br_tabs[self.br_tab].url_len;
    }

    /// One named extension refusal, kept for the panel and serial.
    fn browser_ext_refuse(&mut self, file: &[u8], why: &str) {
        serial::write(b"desktop: browser extension refused ");
        serial::write(file);
        serial::write(b": ");
        serial::write(why.as_bytes());
        serial::write(b"\n");
        if self.br_ext_refusal_count < self.br_ext_refusals.len() {
            let at = self.br_ext_refusal_count;
            let mut n = 0;
            append_bytes(&mut self.br_ext_refusals[at], &mut n, file);
            append_bytes(&mut self.br_ext_refusals[at], &mut n, b": ");
            append_bytes(&mut self.br_ext_refusals[at], &mut n, why.as_bytes());
            self.br_ext_refusal_lens[at] = n;
            self.br_ext_refusal_count += 1;
        }
    }

    /// Read FLOWEXT once at boot: `.FEX` files only, four valid
    /// extensions at most, each at most 1024 bytes and parsed whole
    /// by browser.rs before it takes a slot.  A damaged, oversized
    /// or over-privileged file is refused by name and never
    /// half-applies.  `STATE.TXT` there names the disabled files,
    /// one per line; nothing about pages or history is stored.
    fn load_browser_extensions(&mut self) {
        let mut entries = [NO_FILE; 32];
        let count = disk(|| storage::list_dir(b"FLOWEXT", &mut entries));
        let mut state = [0u8; 256];
        let state_len = disk(|| storage::read_file(b"FLOWEXT/STATE.TXT", &mut state)).unwrap_or(0);
        for entry in &entries[..count] {
            let name = &entry.name[..entry.name_len];
            if entry.directory
                || name.len() < 5
                || !name[name.len() - 4..].eq_ignore_ascii_case(b".FEX")
            {
                continue;
            }
            if self.br_ext_count == browser::MAX_EXTENSIONS {
                self.browser_ext_refuse(name, "more than 4 extensions");
                continue;
            }
            if entry.size as usize > browser::MAX_EXTENSION_FILE {
                self.browser_ext_refuse(name, "larger than the 1024-byte extension limit");
                continue;
            }
            let mut path = [0u8; 32];
            let mut n = 0;
            append_bytes(&mut path, &mut n, b"FLOWEXT/");
            append_bytes(&mut path, &mut n, name);
            let mut bytes = [0u8; browser::MAX_EXTENSION_FILE];
            let Some(read) = disk(|| storage::read_file(&path[..n], &mut bytes)) else {
                self.browser_ext_refuse(name, "could not be read");
                continue;
            };
            if read != entry.size as usize {
                self.browser_ext_refuse(name, "changed size while reading");
                continue;
            }
            match browser::parse_extension(name, &bytes[..read]) {
                Ok(mut ext) => {
                    ext.enabled = !state[..state_len].split(|&b| b == b'\n').any(|line| {
                        line.strip_suffix(b"\r").unwrap_or(line).eq_ignore_ascii_case(name)
                    });
                    serial::write(b"desktop: browser extension ");
                    serial::write(name);
                    serial::write(b" '");
                    serial::write(&ext.name[..ext.name_len]);
                    serial::write(b"' rules=");
                    serial::num(ext.rule_count as u64);
                    serial::write(b" file=");
                    serial::num(ext.file_bytes as u64);
                    serial::write(b" slot=");
                    serial::num(core::mem::size_of::<browser::Extension>() as u64);
                    serial::write(if ext.enabled { b" enabled\n" } else { b" disabled\n" });
                    self.br_exts[self.br_ext_count] = ext;
                    self.br_ext_count += 1;
                }
                Err(why) => self.browser_ext_refuse(name, why),
            }
        }
        let (reserved, transient, slots) = self.browser_ram();
        serial::write(b"desktop: browser RAM named buffers reserved=");
        serial::num(reserved as u64);
        serial::write(b" fetch-transient=");
        serial::num(transient as u64);
        serial::write(b" extension-slots=");
        serial::num(slots as u64);
        serial::write(b" extensions=");
        serial::num(self.br_ext_count as u64);
        serial::write(b" refusals=");
        serial::num(self.br_ext_refusal_count as u64);
        serial::write(b"\n");
    }

    /// The RAM receipt's fixed numbers, from `size_of_val` on the
    /// browser's own named fields -- not an estimate and not the
    /// whole kernel: the framebuffer, network driver, stacks and
    /// code are shared system memory and are not claimed here.
    /// Returns (reserved named buffers, the fetch's transient reply
    /// and redirect buffers, the extension slots inside reserved).
    fn browser_ram(&self) -> (usize, usize, usize) {
        use core::mem::size_of_val;
        let slots = size_of_val(&self.br_exts) + size_of_val(&self.br_ext_refusals);
        // The four whole tabs (the announced limit, open or not),
        // the shared cookie jar and the extension slots.
        let reserved = size_of_val(&self.br_tabs)
            + size_of_val(&self.br_cookies)
            + 4 * browser::MAX_IMAGES * browser::IMAGE_WIDTH * browser::IMAGE_HEIGHT * 3
            + slots;
        // The reply, the gzip decoder's fixed output and measured
        // workspace, the redirect chain's addresses, and the worst
        // fetch's connection: the TCP stream and request, the TLS
        // workspace (one record, the flight, and the one Mozilla
        // root loaded for the chain), entropy, and the root index
        // lookup's header and single entry.  Hashing the store whole
        // before a connection reuses the reply buffer counted above;
        // the other roots never leave the disk.
        let transient = browser::RESPONSE_LIMIT
            + browser::DECODED_LIMIT
            + browser::INFLATE_SCRATCH_BYTES
            + browser::PNG_SCRATCH
            + 6 * browser::MAX_URL
            + 512 // the Cookie header buffer
            + 6 * size_of_val(&0usize)
            + core::mem::size_of::<net::TcpStream>()
            + 2816 // the request buffer
            + core::mem::size_of::<https::Workspace>()
            + 96 // RDRAND entropy, wiped after the handshake
            + roots::LOOKUP_SCRATCH_BYTES;
        (reserved, transient, slots)
    }

    /// Flip one extension, save the disabled list, and refetch the
    /// page on screen so the change is real at once, not next boot.
    fn browser_ext_toggle(&mut self, at: usize) {
        if at >= self.br_ext_count {
            return;
        }
        self.br_exts[at].enabled = !self.br_exts[at].enabled;
        let mut state = [0u8; 256];
        let mut n = 0;
        for ext in &self.br_exts[..self.br_ext_count] {
            if !ext.enabled {
                append_bytes(&mut state, &mut n, &ext.file[..ext.file_len]);
                append_bytes(&mut state, &mut n, b"\n");
            }
        }
        let saved = disk(|| storage::write_file(b"FLOWEXT/STATE.TXT", &state[..n])).is_ok();
        serial::write(b"desktop: browser extension ");
        serial::write(&self.br_exts[at].file[..self.br_exts[at].file_len]);
        serial::write(if self.br_exts[at].enabled { b" enabled" } else { b" disabled" });
        serial::write(if saved { b", state saved\n" } else { b", state NOT saved\n" });
        if !self.br_tabs[self.br_tab].home && self.br_tabs[self.br_tab].history_count > 0 {
            self.browser_history_step(3);
        }
    }

    /// Mozilla's root store, hashed whole through the caller's
    /// scratch (the fetch's reply buffer, before it holds a reply)
    /// against the kernel's compiled-in hash.  The roots themselves
    /// stay on disk; roots::find loads the one matching certificate
    /// during the handshake.
    fn verify_mozilla_roots(&self, scratch: &mut [u8]) -> Result<(), &'static str> {
        let size = disk(|| storage::path_info(b"FLOWCA/ROOTS.BIN"))
            .and_then(|(directory, size)| (!directory).then_some(size as usize))
            .unwrap_or(0);
        roots::verify_store(size, scratch, &mut |at, out| {
            disk(|| storage::read_file_at(b"FLOWCA/ROOTS.BIN", at, out))
        })?;
        serial::write(b"desktop: Mozilla root store verified NSS ");
        serial::write(roots::NSS_VERSION.as_bytes());
        serial::write(b" CKBI ");
        serial::write(roots::CKBI_VERSION.as_bytes());
        serial::write(b" released ");
        serial::write(roots::NSS_RELEASED.as_bytes());
        serial::write(b" roots=");
        serial::num(roots::ROOT_COUNT as u64);
        serial::write(b" store=");
        serial::num(roots::STORE_BYTES as u64);
        serial::write(b" bytes on disk\n");
        Ok(())
    }

    /// One real GET, page or picture: Mozilla's store hashed whole
    /// before the first HTTPS packet, this host's session cookies,
    /// and the verified TLS path for https://.
    fn browser_get(&mut self, url: &browser::Url, kind: u8, body: &[u8], raw: &mut [u8], roots_checked: &mut bool)
        -> Result<net::HttpReply, &'static str> {
        if url.https && !*roots_checked {
            self.verify_mozilla_roots(raw)?;
            *roots_checked = true;
        }
        let mut cookie = [0u8; 512];
        let cookie_len = browser::cookie_header(
            &self.br_cookies[..self.br_cookie_count], url.https,
            &url.host[..url.host_len], &url.path[..url.path_len], &mut cookie);
        if url.https {
            let mut trust = |issuer: &[u8], out: &mut [u8]| {
                roots::find(issuer, out, &mut |at, buf| {
                    disk(|| storage::read_file_at(b"FLOWCA/ROOTS.BIN", at, buf))
                }).map(|found| found.map(|root| https::Root {
                    len: root.len, distrust_after: root.distrust_after }))
            };
            net::https_get(&url.host[..url.host_len], url.port, &url.path[..url.path_len],
                kind == 0, kind, &cookie[..cookie_len], body, &mut trust, raw)
        } else {
            net::http_get(&url.host[..url.host_len], url.port, &url.path[..url.path_len],
                kind == 0, kind, &cookie[..cookie_len], body, raw)
        }
    }

    /// The page's PNG pictures, fetched one at a time through the
    /// same checked path and drawn where the page put them.  A
    /// picture that fails for any named reason leaves its alt text
    /// and never takes the page down with it.
    fn fetch_browser_images(&mut self, images: &[browser::ImageRef], raw: &mut [u8], roots_checked: &mut bool)
        -> (usize, usize) {
        let tab = self.br_tab;
        self.br_tabs[tab].img_slot = [255; browser::MAX_IMAGE_CANDIDATES];
        let (mut kept, mut skipped) = (0usize, 0usize);
        for (at, image) in images.iter().enumerate() {
            let mut patch = b'x';
            if kept < browser::MAX_IMAGES {
                let result = (|| -> Result<(usize, usize, usize, usize), &'static str> {
                    let mut url = browser::parse_url(&image.url[..image.url_len])?;
                    for hop in 0..4 {
                        let reply = self.browser_get(&url, 1, b"", raw, roots_checked)?;
                        let body = browser::response_body(&mut raw[..reply.bytes], &url, reply.truncated)?;
                        browser::store_cookies(&mut self.br_cookies, &mut self.br_cookie_count,
                            &body.cookies[..body.cookie_count]);
                        if body.redirect_len == 0 {
                            let scratch = unsafe { &mut *ptr::addr_of_mut!(BR_PNG) };
                            return browser::decode_picture(
                                &mut raw[body.start..body.start + body.len], scratch,
                                &mut br_pixels()[tab][kept]);
                        }
                        if hop == 3 { return Err("the picture redirected too many times"); }
                        url = browser::parse_url(&body.redirect[..body.redirect_len])?;
                    }
                    Err("the picture redirected too many times")
                })();
                match result {
                    Ok((sw, sh, dw, dh)) => {
                        self.br_tabs[tab].img_slot[at] = kept as u8;
                        self.br_tabs[tab].img_w[kept] = dw as u16;
                        self.br_tabs[tab].img_h[kept] = dh as u16;
                        patch = b'0' + (((dh + 8).div_ceil(32)).clamp(1, 10) - 1) as u8;
                        serial::write(b"desktop: browser picture ");
                        serial::write(&image.url[..image.url_len]);
                        serial::write(b" source="); serial::num(sw as u64);
                        serial::write(b"x"); serial::num(sh as u64);
                        serial::write(b" drawn="); serial::num(dw as u64);
                        serial::write(b"x"); serial::num(dh as u64);
                        serial::write(b"\n");
                        kept += 1;
                    }
                    Err(e) => {
                        skipped += 1;
                        serial::write(b"desktop: browser picture skipped: ");
                        serial::write(e.as_bytes()); serial::write(b" ");
                        serial::write(&image.url[..image.url_len]); serial::write(b"\n");
                    }
                }
            } else { skipped += 1; }
            if image.marker + 3 < self.br_tabs[tab].text_len {
                self.br_tabs[tab].text[image.marker + 3] = patch;
            }
        }
        (kept, skipped)
    }

    fn fetch_browser(&mut self) {
        let typed = self.br_tabs[self.br_tab].url;
        let mut url = match browser::parse_url(&typed[..self.br_tabs[self.br_tab].url_len]) {
            Ok(url) => url,
            Err(e) => return self.browser_error(e),
        };
        // Up to five redirects, each a real fetch, and an address
        // already fetched in this chain is a loop, named as one.
        let mut visited = [[0u8; browser::MAX_URL]; 6];
        let mut visited_lens = [0usize; 6];
        let mut redirects = 0usize;
        let raw = unsafe { &mut *ptr::addr_of_mut!(BR_RAW) };
        let decoded = unsafe { &mut *ptr::addr_of_mut!(BR_DECODED) };
        // The Mozilla store is hashed whole once, only when an
        // https:// address (or a redirect to one) really needs it,
        // and before any packet.  No root is loaded yet.
        let mut roots_checked = false;
        let started = TICKS.load(Ordering::SeqCst);
        let post = self.br_post;
        let mut post_len = self.br_post_len;
        self.br_post_len = 0;
        let (page, reply) = loop {
            let (address, address_len) = browser::canonical(&url);
            if (0..redirects + 1).any(|i| {
                visited_lens[i] > 0 && visited[i][..visited_lens[i]] == address[..address_len]
            }) {
                return self
                    .browser_error("the redirects looped back to an address already fetched");
            }
            visited[redirects] = address;
            visited_lens[redirects] = address_len;
            serial::write(b"desktop: browser GET ");
            serial::write(&address[..address_len]);
            serial::write(b"\n");
            let fetched = self.browser_get(&url, 0, &post[..post_len], raw, &mut roots_checked);
            let reply = match fetched {
                Ok(reply) => reply,
                Err(e) => return self.browser_error(e),
            };
            let page = match browser::render_response(
                &mut raw[..reply.bytes],
                &url,
                reply.truncated,
                decoded,
                &mut self.br_tabs[self.br_tab].text,
                &mut self.br_tabs[self.br_tab].links,
            ) {
                Ok(page) => page,
                Err(e) => return self.browser_error(e),
            };
            // Cookies of a redirect count before it is followed.
            browser::store_cookies(
                &mut self.br_cookies,
                &mut self.br_cookie_count,
                &page.cookies[..page.cookie_count],
            );
            if page.redirect_len == 0 {
                // Linked stylesheets, at most two and 64 KiB
                // together, through the same checked path (an
                // HTTPS page never takes a plain sheet; browser.rs
                // already refused that).  The reply is kept whole
                // in the picture scratch while sheets are fetched,
                // then the page is rendered once more with them.
                // A sheet that fails leaves the page as it was.
                let mut page = page;
                if page.sheet_count > 0 {
                    let scratch = unsafe { &mut *ptr::addr_of_mut!(BR_PNG) };
                    scratch[..reply.bytes].copy_from_slice(&raw[..reply.bytes]);
                    let css_at = browser::RESPONSE_LIMIT;
                    let mut css_len = 0usize;
                    for at in 0..page.sheet_count {
                        let sheet = page.sheets[at];
                        let sheet_len = page.sheet_lens[at];
                        let fetched = (|| -> Result<usize, &'static str> {
                            let mut u = browser::parse_url(&sheet[..sheet_len])?;
                            for hop in 0..4 {
                                let r = self.browser_get(&u, 2, b"", raw, &mut roots_checked)?;
                                let b = browser::response_body(&mut raw[..r.bytes], &u, r.truncated)?;
                                browser::store_cookies(&mut self.br_cookies,
                                    &mut self.br_cookie_count, &b.cookies[..b.cookie_count]);
                                if b.redirect_len == 0 {
                                    let take = b.len.min(65536 - css_len);
                                    let scratch = unsafe { &mut *ptr::addr_of_mut!(BR_PNG) };
                                    scratch[css_at+css_len..css_at+css_len+take]
                                        .copy_from_slice(&raw[b.start..b.start+take]);
                                    return Ok(take);
                                }
                                if hop == 3 { return Err("the stylesheet redirected too many times"); }
                                u = browser::parse_url(&b.redirect[..b.redirect_len])?;
                            }
                            Err("the stylesheet redirected too many times")
                        })();
                        match fetched {
                            Ok(n) => {
                                css_len += n;
                                serial::write(b"desktop: browser stylesheet ");
                                serial::write(&sheet[..sheet_len]);
                                serial::write(b" bytes="); serial::num(n as u64);
                                serial::write(b"\n");
                            }
                            Err(e) => {
                                serial::write(b"desktop: browser stylesheet skipped: ");
                                serial::write(e.as_bytes()); serial::write(b"\n");
                            }
                        }
                    }
                    if css_len > 0 {
                        let scratch = unsafe { &mut *ptr::addr_of_mut!(BR_PNG) };
                        raw[..reply.bytes].copy_from_slice(&scratch[..reply.bytes]);
                        // SAFETY of the split: css sits past the reply
                        // copy in the same scratch, read-only here.
                        let css = unsafe { &*ptr::addr_of!(BR_PNG) };
                        if let Ok(again) = browser::render_response_css(
                            &mut raw[..reply.bytes], &url, reply.truncated, decoded,
                            &mut self.br_tabs[self.br_tab].text,
                            &mut self.br_tabs[self.br_tab].links,
                            &css[css_at..css_at+css_len]) {
                            page = again;
                        }
                    }
                }
                break (page, reply);
            }
            if redirects == 5 {
                return self
                    .browser_error("more than 5 redirects; the chain was not followed further");
            }
            serial::write(b"desktop: browser redirect code=");
            serial::num(page.code as u64);
            serial::write(b" to ");
            serial::write(&page.redirect[..page.redirect_len]);
            serial::write(b"\n");
            if matches!(page.code, 301 | 302 | 303) { post_len = 0; } // 307/308 keep the body
            url = match browser::parse_url(&page.redirect[..page.redirect_len]) {
                Ok(url) => url,
                Err(e) => return self.browser_error(e),
            };
            redirects += 1;
        };
        let (address, address_len) = browser::canonical(&url);
        self.browser_loaded(&address[..address_len]);
        self.br_tabs[self.br_tab].text_len = page.text_len;
        self.br_tabs[self.br_tab].title = page.title;
        self.br_tabs[self.br_tab].title_len = page.title_len;
        self.br_tabs[self.br_tab].link_count = page.link_count;
        self.br_tabs[self.br_tab].styles = page.styles;
        self.br_tabs[self.br_tab].style_count = page.style_count;
        self.br_tabs[self.br_tab].page_bg = page.page_bg;
        self.br_tabs[self.br_tab].css_rules = page.css_rules;
        self.br_tabs[self.br_tab].receipt_reply = reply.bytes;
        self.br_tabs[self.br_tab].receipt_before = page.text_len;
        let (pictures, pictures_skipped) = self.fetch_browser_images(
            &page.images[..page.image_count], raw, &mut roots_checked);
        self.br_tabs[self.br_tab].receipt = browser::apply_extensions(
            &self.br_exts[..self.br_ext_count],
            &url.host[..url.host_len],
            &mut self.br_tabs[self.br_tab].text,
            &mut self.br_tabs[self.br_tab].text_len,
            &mut self.br_tabs[self.br_tab].links,
            &mut self.br_tabs[self.br_tab].link_count,
            &mut self.br_tabs[self.br_tab].styles,
            &mut self.br_tabs[self.br_tab].style_count,
        );
        self.br_tabs[self.br_tab].scroll = 0;
        self.br_tabs[self.br_tab].find_open = false;
        self.br_tabs[self.br_tab].find_at = usize::MAX;
        self.br_tabs[self.br_tab].home = false;
        self.br_tabs[self.br_tab].home_focus = false;
        self.br_tabs[self.br_tab].form = page.form;
        self.br_tabs[self.br_tab].form_focus = false;
        self.br_tabs[self.br_tab].query_len = 0;
        if let Some(form) = &self.br_tabs[self.br_tab].form {
            self.br_tabs[self.br_tab].query[..form.initial_len].copy_from_slice(&form.initial[..form.initial_len]);
            self.br_tabs[self.br_tab].query_len = form.initial_len;
        }
        let mut status = [0u8; 192];
        let mut n = 0;
        append_bytes(&mut status, &mut n, &page.status[..page.status_len.min(38)]);
        append_bytes(&mut status, &mut n, b"  -  ");
        append_num(&mut status, &mut n, reply.bytes as u64);
        append_bytes(&mut status, &mut n, b" bytes");
        if reply.truncated {
            append_bytes(&mut status, &mut n, b", truncated at 131072");
        }
        if self.br_tabs[self.br_tab].link_count > 0 {
            append_bytes(&mut status, &mut n, b"  -  ");
            append_num(&mut status, &mut n, self.br_tabs[self.br_tab].link_count as u64);
            append_bytes(&mut status, &mut n, b" links");
            if page.links_omitted {
                append_bytes(&mut status, &mut n, b" (more plain)");
            }
        }
        if page.scripts.count > 0 {
            append_bytes(&mut status, &mut n, b"  -  Scripts not run");
        }
        if page.css_rules > 0 {
            append_bytes(&mut status, &mut n, b"  -  CSS ");
            append_num(&mut status, &mut n, page.css_rules as u64);
            append_bytes(&mut status, &mut n, b" rules");
        }
        if pictures > 0 {
            append_bytes(&mut status, &mut n, b"  -  ");
            append_num(&mut status, &mut n, pictures as u64);
            append_bytes(&mut status, &mut n, b" pictures");
        }
        if reply.certificates > 0 {
            append_bytes(&mut status, &mut n, b"  -  HTTPS verified (Mozilla root), ");
            append_num(&mut status, &mut n, reply.certificates as u64);
            append_bytes(&mut status, &mut n, b" certificates");
        }
        if redirects > 0 {
            append_bytes(&mut status, &mut n, b"  -  ");
            append_num(&mut status, &mut n, redirects as u64);
            append_bytes(&mut status, &mut n, b" redirects");
        }
        if page.incomplete {
            append_bytes(
                &mut status,
                &mut n,
                b"  -  reply closed short of Content-Length",
            );
        }
        if page.text_truncated {
            append_bytes(&mut status, &mut n, b"  -  text truncated");
        }
        if self.br_tabs[self.br_tab].receipt.active > 0 {
            append_bytes(&mut status, &mut n, b"  -  ext -");
            append_num(&mut status, &mut n, self.br_tabs[self.br_tab].receipt.removed_bytes as u64);
            append_bytes(&mut status, &mut n, b"B");
        }
        if !page.note.is_empty() {
            append_bytes(&mut status, &mut n, b"  -  ");
            append_bytes(&mut status, &mut n, page.note.as_bytes());
        }
        self.set_browser_status(&status[..n]);
        serial::write(if reply.certificates > 0 {
            b"desktop: browser HTTPS certificates="
        } else {
            b"desktop: browser HTTP certificates="
        });
        serial::num(reply.certificates as u64);
        serial::write(b" root-bytes=");
        serial::num(reply.root_bytes as u64);
        serial::write(b" code=");
        serial::num(page.code as u64);
        serial::write(b" bytes=");
        serial::num(reply.bytes as u64);
        serial::write(b" text=");
        serial::num(page.text_len as u64);
        serial::write(b" links=");
        serial::num(page.link_count as u64);
        serial::write(b" redirects=");
        serial::num(redirects as u64);
        serial::write(b" chunked=");
        serial::num(u64::from(page.chunked));
        serial::write(b" gzip=");
        serial::num(u64::from(page.gzip));
        serial::write(b" encoded=");
        serial::num(page.encoded_bytes as u64);
        serial::write(b" decoded=");
        serial::num(page.decoded_bytes as u64);
        serial::write(b" history=");
        serial::num((self.br_tabs[self.br_tab].history_at + 1) as u64);
        serial::write(b"/");
        serial::num(self.br_tabs[self.br_tab].history_count as u64);
        serial::write(if reply.truncated { b" truncated" } else { b"" });
        serial::write(b" pictures=");
        serial::num(pictures as u64);
        serial::write(b" pictures-skipped=");
        serial::num(pictures_skipped as u64);
        serial::write(b" css-rules=");
        serial::num(page.css_rules as u64);
        serial::write(b" scripts-skipped=");
        serial::num(page.scripts.count as u64);
        if page.scripts.count > 0 {
            serial::write(b" scripts-with-src=");
            serial::num(page.scripts.with_src as u64);
            serial::write(b" scripts-with-type=");
            serial::num(page.scripts.with_type as u64);
            serial::write(b" script-body-bytes=");
            serial::num(page.scripts.body_bytes as u64);
            serial::write(b" scripts-unclosed=");
            serial::num(page.scripts.unclosed as u64);
            serial::write(b" scripts-classic=");
            serial::num(page.scripts.classic as u64);
            serial::write(b" scripts-module=");
            serial::num(page.scripts.module as u64);
            serial::write(b" scripts-import-map=");
            serial::num(page.scripts.import_map as u64);
            serial::write(b" scripts-speculation-rules=");
            serial::num(page.scripts.speculation_rules as u64);
            serial::write(b" scripts-data-or-unknown=");
            serial::num(page.scripts.data_or_unknown as u64);
        }
        serial::write(b" css-spans=");
        serial::num(self.br_tabs[self.br_tab].style_count as u64);
        serial::write(b" sheets=");
        serial::num(page.sheet_count as u64);
        serial::write(b" elapsed-ms=");
        serial::num((TICKS.load(Ordering::SeqCst) - started) * 10);
        serial::write(b" url=");
        serial::write(&address[..address_len]);
        serial::write(b"\n");
        let (reserved, transient, slots) = self.browser_ram();
        serial::write(b"desktop: browser RAM receipt reply=");
        serial::num(self.br_tabs[self.br_tab].receipt_reply as u64);
        serial::write(b" text-before=");
        serial::num(self.br_tabs[self.br_tab].receipt_before as u64);
        serial::write(b" text-after=");
        serial::num(self.br_tabs[self.br_tab].text_len as u64);
        serial::write(b" links=");
        serial::num(self.br_tabs[self.br_tab].link_count as u64);
        serial::write(b" ext-active=");
        serial::num(self.br_tabs[self.br_tab].receipt.active as u64);
        serial::write(b" removed-bytes=");
        serial::num(self.br_tabs[self.br_tab].receipt.removed_bytes as u64);
        serial::write(b" removed-lines=");
        serial::num(self.br_tabs[self.br_tab].receipt.removed_lines as u64);
        serial::write(b" removed-links=");
        serial::num(self.br_tabs[self.br_tab].receipt.removed_links as u64);
        serial::write(b" reserved=");
        serial::num(reserved as u64);
        serial::write(b" fetch-transient=");
        serial::num(transient as u64);
        serial::write(b" extension-slots=");
        serial::num(slots as u64);
        serial::write(b" form=");
        serial::num(u64::from(self.br_tabs[self.br_tab].form.is_some()));
        serial::write(b" cookies=");
        serial::num(self.br_cookie_count as u64);
        serial::write(b" cookies-dropped=");
        serial::num(page.cookies_dropped as u64);
        serial::write(b" arabic-bytes=");
        serial::num(self.br_tabs[self.br_tab].text[..self.br_tabs[self.br_tab].text_len].iter().filter(|&&b| b >= 0x80).count() as u64);
        serial::write(b"\n");
    }

    /// Submit the page's GET search form as another real fetch.
    fn browser_submit_form(&mut self) {
        let Some(form) = self.br_tabs[self.br_tab].form else { return };
        let query = self.br_tabs[self.br_tab].query;
        let query = &query[..self.br_tabs[self.br_tab].query_len];
        self.br_ext_open = false;
        if form.post {
            match browser::form_body(&form, query) {
                Ok((body, n)) => {
                    serial::write(b"desktop: browser form POST ");
                    serial::write(&form.action[..form.action_len]);
                    serial::write(b" body-bytes="); serial::num(n as u64);
                    serial::write(b"\n");
                    self.queue_browser_to(&form.action[..form.action_len], 0);
                    self.br_post = body; self.br_post_len = n;
                }
                Err(e) => self.set_browser_status(e.as_bytes()),
            }
            return;
        }
        match browser::form_url(&form, query) {
            Ok((url, n)) => {
                serial::write(b"desktop: browser form submit ");
                serial::write(&url[..n]); serial::write(b"\n");
                self.queue_browser_to(&url[..n], 0);
            }
            Err(e) => self.set_browser_status(e.as_bytes()),
        }
    }

    fn browser_form_offset(&self) -> i32 {
        if self.br_tabs[self.br_tab].form.is_some() && !self.br_ext_open { 58 } else { 0 }
    }

    /// The search field and its confirm button, one spelling for
    /// the drawing and the click: inside the page, as a site's own
    /// search box sits.
    fn browser_form_rects(w: Window) -> [(i32, i32, i32, i32); 2] {
        let (cx, cw) = Self::browser_content(w);
        let (_, ty, _, _) = Self::browser_page(w);
        [
            (cx, ty + 16, cw - 128, 40),
            (cx + cw - 116, ty + 16, 116, 40),
        ]
    }

    /// The page rectangle under the toolbar, and the reading column
    /// inside it.
    fn browser_page(w: Window) -> (i32, i32, i32, i32) {
        // Under the 46-pixel tab strip and the 52-pixel toolbar,
        // the whole width of the window, over a slim status line.
        (w.x + 1, w.y + 98, w.w - 2, w.h - 122)
    }

    fn browser_content(w: Window) -> (i32, i32) {
        let margin = (w.w / 14).clamp(28, 76);
        (w.x + margin, w.w - margin - 88)
    }

    /// One tab, the new-tab button, and a tab's close box: one
    /// spelling for the drawing and the click.
    fn browser_tab_rect(&self, w: Window, at: usize) -> (i32, i32, i32, i32) {
        // In the title strip itself, after the window buttons, the
        // way a modern browser spends its top row on tabs instead
        // of repeating its own name.
        let tw = ((w.w - 150) / self.br_tab_count.max(1) as i32 - 4).min(224);
        (w.x + 104 + at as i32 * (tw + 4), w.y + 6, tw, 34)
    }

    fn browser_plus_rect(&self, w: Window) -> (i32, i32, i32, i32) {
        let (x, _, tw, _) = self.browser_tab_rect(w, self.br_tab_count - 1);
        (x + tw + 6, w.y + 7, 32, 32)
    }

    /// The toolbar's rectangles, one spelling for the drawing and
    /// the click: Back, Forward, Reload, the wide address field,
    /// Extensions, the confirm arrow inside the address field's end,
    /// and the menu.
    fn browser_bar(w: Window) -> [(i32, i32, i32, i32); 7] {
        [
            (w.x + 12, w.y + 54, 36, 36),
            (w.x + 52, w.y + 54, 36, 36),
            (w.x + 92, w.y + 54, 36, 36),
            (w.x + 136, w.y + 54, w.w - 236, 36),
            (w.x + w.w - 92, w.y + 54, 38, 36),
            (w.x + w.w - 138, w.y + 54, 36, 36),
            (w.x + w.w - 48, w.y + 54, 38, 36),
        ]
    }

    /// The toolbar menu's card and its six real rows, one spelling
    /// for the drawing and the click.
    fn browser_menu_rect(w: Window) -> (i32, i32, i32, i32) {
        (w.x + w.w - 290, w.y + 102, 278, 6 * 38 + 46)
    }

    fn browser_menu_item(w: Window, at: usize) -> (i32, i32, i32, i32) {
        let (mx, my, mw, _) = Self::browser_menu_rect(w);
        (mx + 6, my + 6 + at as i32 * 38, mw - 12, 38)
    }

    /// One extension row's On/Off button, one spelling for the
    /// drawing and the click.
    fn browser_ext_button(w: Window, at: usize) -> (i32, i32, i32, i32) {
        let (_, ty, _, _) = Self::browser_page(w);
        (w.x + w.w - 150, ty + 128 + at as i32 * 64, 92, 40)
    }

    /// The start page's column and its vertical scale: one centred
    /// column, squeezed by the same factor on a shorter window so
    /// the drawing and the click never disagree.
    fn browser_home_col(w: Window) -> (i32, i32, i32, i32) {
        let (_, ty, _, ph) = Self::browser_page(w);
        let cw = (w.w - 96).clamp(420, 700);
        (w.x + (w.w - cw) / 2, ty, cw, (ph * 100 / 518).clamp(66, 100))
    }

    fn home_at(ty: i32, f: i32, v: i32) -> i32 {
        ty + v * f / 100
    }

    /// The start page's rectangles, one spelling for the drawing
    /// and the click: the Flow mark, the central address field and
    /// its confirm button, the three real shortcut cards, and up to
    /// four visited-address chips.
    fn browser_home_logo(w: Window) -> (i32, i32, i32, i32) {
        let (x, ty, cw, f) = Self::browser_home_col(w);
        (x + cw / 2 - 115, Self::home_at(ty, f, 24), 230, 68 * f / 100)
    }

    fn browser_home_field(w: Window) -> (i32, i32, i32, i32) {
        let (x, ty, cw, f) = Self::browser_home_col(w);
        (x, Self::home_at(ty, f, 128), cw, (54 * f / 100).max(44))
    }

    fn browser_home_go(w: Window) -> (i32, i32, i32, i32) {
        let (x, y, cw, h) = Self::browser_home_field(w);
        (x + cw - h - 4, y + 4, h - 8, h - 8)
    }

    fn browser_home_card(w: Window, at: usize) -> (i32, i32, i32, i32) {
        let (x, ty, cw, f) = Self::browser_home_col(w);
        let card = (cw - 28) / 3;
        (x + at as i32 * (card + 14), Self::home_at(ty, f, 220), card, (92 * f / 100).max(72))
    }

    fn browser_home_recent(w: Window, at: usize) -> (i32, i32, i32, i32) {
        let (x, ty, cw, f) = Self::browser_home_col(w);
        let chip = (cw - 14) / 2;
        (
            x + (at % 2) as i32 * (chip + 14),
            Self::home_at(ty, f, 362) + (at / 2) as i32 * ((44 * f / 100).max(36) + 10),
            chip,
            (44 * f / 100).max(36),
        )
    }

    /// A click on the start page.  Everything drawn there is here:
    /// the mark and the field take the keyboard, the orange button
    /// confirms the one shared address (or says to type one), the
    /// cards open the extensions, a tab, or drop the session
    /// cookies, and a chip refetches an address really visited.
    fn browser_home_click(&mut self, w: Window, x: i32, y: i32) {
        let (gx, gy, gw, gh) = Self::browser_home_go(w);
        if inside(x, y, gx, gy, gw, gh) {
            serial::write(b"desktop: browser home confirm\n");
            self.queue_browser();
            return;
        }
        let (fx, fy, fw, fh) = Self::browser_home_field(w);
        let (lx, ly, lw, lh) = Self::browser_home_logo(w);
        if inside(x, y, fx, fy, fw, fh) || inside(x, y, lx, ly, lw, lh) {
            self.br_tabs[self.br_tab].home_focus = true;
            self.br_tabs[self.br_tab].form_focus = false;
            serial::write(b"desktop: browser home field focused\n");
            return;
        }
        for at in 0..3 {
            let (cx, cy, cw, ch) = Self::browser_home_card(w, at);
            if inside(x, y, cx, cy, cw, ch) {
                serial::write(b"desktop: browser home card=");
                serial::num(at as u64);
                serial::write(b"\n");
                match at {
                    0 => self.br_ext_open = true,
                    1 => self.browser_tab_new(),
                    _ => self.browser_clear_cookies(),
                }
                return;
            }
        }
        let (recent, lens, count) = self.browser_recent();
        for at in 0..count {
            let (cx, cy, cw, ch) = Self::browser_home_recent(w, at);
            if inside(x, y, cx, cy, cw, ch) {
                serial::write(b"desktop: browser home recent ");
                serial::write(&recent[at][..lens[at]]);
                serial::write(b"\n");
                self.queue_browser_to(&recent[at][..lens[at]], 0);
                return;
            }
        }
    }

    /// A click in the page: the byte under the pointer, by the same
    /// layout and glyph widths the drawing used, and the link
    /// holding it if one does.
    fn browser_page_click(&mut self, w: Window, x: i32, y: i32) {
        let (total, visible, width) = self.browser_lines();
        let first = self.br_tabs[self.br_tab].scroll.min(max_scroll(total, visible));
        let (_, py, _, ph) = Self::browser_page(w);
        let (cx, _) = Self::browser_content(w);
        let text = self.br_tabs[self.br_tab].text;
        let text = &text[..self.br_tabs[self.br_tab].text_len];
        let (mut pos, mut row_y) = (0, py + 18 + self.browser_form_offset());
        let mut found = None;
        for row in 0.. {
            let Some((start, end, next, kind)) = next_browser_line(text, pos, width) else { break };
            pos = next;
            if row < first { continue; }
            let h = browser_line_height(kind);
            if row_y + h > py + ph - 8 { break; }
            if y >= row_y && y < row_y + h { found = Some((start, end, kind)); break; }
            row_y += h;
        }
        let Some((start, end, kind)) = found else { return };
        if (8..=17).contains(&kind) {
            // A linked picture is a link, whole.
            if let Some(link) = self.br_tabs[self.br_tab].links[..self.br_tabs[self.br_tab].link_count]
                .iter().find(|l| start >= l.start && start < l.end).copied() {
                self.queue_browser_to(&link.url[..link.url_len], 0);
            }
            return;
        }
        let indent = if matches!(kind, 4 | 5) { 30 } else { 0 };
        let rtl = text[start..end].iter().any(|&b| b >= 0x80);
        // Logical distance from the line's start: from the left
        // for Latin, from the right edge for a right-aligned
        // Arabic line.  Mixed-direction corners are approximate,
        // as in the editor.
        let distance = if rtl { cx + width - indent - x } else { x - (cx + indent) };
        let style = browser_line_style(kind);
        let (mut at, mut byte, mut i) = (0, None, start);
        while i < end {
            let step = browser::decode_utf8(&text[i..end]).map_or(1, |(_, n)| n);
            let advance = styled_width(style, &text[i..i + step]).max(1);
            if distance >= at && distance < at + advance { byte = Some(i); break; }
            at += advance;
            i += step;
        }
        let Some(byte) = byte else { return };
        let Some(link) = self.br_tabs[self.br_tab].links[..self.br_tabs[self.br_tab].link_count]
            .iter()
            .find(|link| byte >= link.start && byte < link.end)
            .copied()
        else {
            return;
        };
        serial::write(b"desktop: browser link click ");
        serial::write(&link.url[..link.url_len]);
        serial::write(b"\n");
        self.queue_browser_to(&link.url[..link.url_len], 0);
    }

    fn browser_lines(&self) -> (usize, usize, i32) {
        let w = self.windows[BROWSER];
        let (_, _, _, ph) = Self::browser_page(w);
        let visible = (((ph - self.browser_form_offset() - 26) / 29).max(1)) as usize;
        let (_, width) = Self::browser_content(w);
        let text = &self.br_tabs[self.br_tab].text[..self.br_tabs[self.br_tab].text_len];
        let (mut total, mut pos) = (0, 0);
        while let Some((_, _, next, _)) = next_browser_line(text, pos, width) {
            total += 1;
            pos = next;
        }
        (total, visible, width)
    }


    /// Find in the page on screen (Ctrl+F): Arabic exact, Latin
    /// without case, Enter steps to the next match and wraps, and
    /// the line holding it is scrolled into view and tinted.
    fn browser_find(&mut self) {
        let tab = self.br_tab;
        let (text_len, find_len, after) = {
            let t = &self.br_tabs[tab];
            (t.text_len, t.find_len, t.find_at)
        };
        if find_len == 0 || find_len > text_len {
            self.br_tabs[tab].find_count = 0;
            self.br_tabs[tab].find_at = usize::MAX;
            return;
        }
        let mut matches = [0usize; 512];
        let mut count = 0usize;
        {
            let t = &self.br_tabs[tab];
            let needle = &t.find[..find_len];
            let mut i = 0;
            while i + find_len <= text_len {
                if t.text[i..i+find_len].eq_ignore_ascii_case(needle) {
                    if count < matches.len() { matches[count] = i; }
                    count += 1;
                    i += find_len;
                } else { i += 1; }
            }
        }
        self.br_tabs[tab].find_count = count;
        if count == 0 { self.br_tabs[tab].find_at = usize::MAX; return; }
        let kept = count.min(matches.len());
        let index = matches[..kept].iter().position(|&m| after == usize::MAX || m > after).unwrap_or(0);
        self.br_tabs[tab].find_index = index + 1;
        self.br_tabs[tab].find_at = matches[index];
        let (_, _, width) = self.browser_lines();
        let text = self.br_tabs[tab].text;
        let (mut pos, mut row) = (0usize, 0usize);
        while let Some((_, _, next, _)) = next_browser_line(&text[..text_len], pos, width) {
            if matches[index] < next { break; }
            pos = next; row += 1;
        }
        self.br_tabs[tab].scroll = row.saturating_sub(2);
        serial::write(b"desktop: browser find matches=");
        serial::num(count as u64);
        serial::write(b" at="); serial::num((index+1) as u64);
        serial::write(b" byte="); serial::num(matches[index] as u64);
        serial::write(b"\n");
    }

    fn browser_key(&mut self, key: u8) {
        if self.br_menu_open {
            self.br_menu_open = false;
            if key == 27 {
                return;
            }
        }
        if key == 6 { // Ctrl+F
            let tab = &mut self.br_tabs[self.br_tab];
            tab.find_open = !tab.find_open && !tab.home;
            tab.find_at = usize::MAX;
            return;
        }
        if self.br_tabs[self.br_tab].find_open {
            match key {
                27 => self.br_tabs[self.br_tab].find_open = false,
                10 => self.browser_find(),
                8 => {
                    let t = &mut self.br_tabs[self.br_tab];
                    t.find_len = prev_boundary(&t.find[..t.find_len], t.find_len);
                    t.find_at = usize::MAX; t.find_count = 0;
                }
                0x20..=0x7e => {
                    let (bytes, n) = typed_key(self.kb_arabic, key);
                    let t = &mut self.br_tabs[self.br_tab];
                    if t.find_len + n <= t.find.len() {
                        t.find[t.find_len..t.find_len+n].copy_from_slice(&bytes[..n]);
                        t.find_len += n; t.find_at = usize::MAX;
                    }
                }
                _ => {}
            }
            return;
        }
        if key == 9 && self.br_tabs[self.br_tab].form.is_some() {
            self.br_tabs[self.br_tab].form_focus = !self.br_tabs[self.br_tab].form_focus;
            return;
        }
        if self.br_tabs[self.br_tab].form_focus && self.br_tabs[self.br_tab].form.is_some() {
            match key {
                10 => self.browser_submit_form(),
                27 => self.br_tabs[self.br_tab].form_focus = false,
                8 => {
                    self.br_tabs[self.br_tab].query_len =
                        prev_boundary(&self.br_tabs[self.br_tab].query[..self.br_tabs[self.br_tab].query_len], self.br_tabs[self.br_tab].query_len);
                }
                0x20..=0x7e => {
                    // The keyboard layout in force: an Arabic query
                    // is typed Arabic and submitted as UTF-8.
                    let (bytes, n) = typed_key(self.kb_arabic, key);
                    if self.br_tabs[self.br_tab].query_len + n <= self.br_tabs[self.br_tab].query.len() {
                        self.br_tabs[self.br_tab].query[self.br_tabs[self.br_tab].query_len..self.br_tabs[self.br_tab].query_len + n]
                            .copy_from_slice(&bytes[..n]);
                        self.br_tabs[self.br_tab].query_len += n;
                    }
                }
                _ => {}
            }
            if !matches!(key, 0x81 | 0x82 | KEY_PAGE_UP | KEY_PAGE_DOWN) {
                return;
            }
        }
        let (total, visible, _) = self.browser_lines();
        let page = visible.saturating_sub(1).max(1) as i32;
        match key {
            10 => self.queue_browser(),
            27 => {
                self.br_tabs[self.br_tab].url_len = 0;
                self.br_tabs[self.br_tab].cursor = 0;
            }
            8 if self.br_tabs[self.br_tab].cursor > 0 => {
                self.br_tabs[self.br_tab].url
                    .copy_within(self.br_tabs[self.br_tab].cursor..self.br_tabs[self.br_tab].url_len, self.br_tabs[self.br_tab].cursor - 1);
                self.br_tabs[self.br_tab].cursor -= 1;
                self.br_tabs[self.br_tab].url_len -= 1;
            }
            127 if self.br_tabs[self.br_tab].cursor < self.br_tabs[self.br_tab].url_len => {
                self.br_tabs[self.br_tab].url
                    .copy_within(self.br_tabs[self.br_tab].cursor + 1..self.br_tabs[self.br_tab].url_len, self.br_tabs[self.br_tab].cursor);
                self.br_tabs[self.br_tab].url_len -= 1;
            }
            0x81 => scroll_by(&mut self.br_tabs[self.br_tab].scroll, -1, total, visible),
            0x82 => scroll_by(&mut self.br_tabs[self.br_tab].scroll, 1, total, visible),
            KEY_PAGE_UP => scroll_by(&mut self.br_tabs[self.br_tab].scroll, -page, total, visible),
            KEY_PAGE_DOWN => scroll_by(&mut self.br_tabs[self.br_tab].scroll, page, total, visible),
            0x83 => self.br_tabs[self.br_tab].cursor = self.br_tabs[self.br_tab].cursor.saturating_sub(1),
            0x84 => self.br_tabs[self.br_tab].cursor = (self.br_tabs[self.br_tab].cursor + 1).min(self.br_tabs[self.br_tab].url_len),
            0x85 => self.br_tabs[self.br_tab].cursor = 0,
            0x86 => self.br_tabs[self.br_tab].cursor = self.br_tabs[self.br_tab].url_len,
            0x21..=0x7e if self.br_tabs[self.br_tab].url_len < self.br_tabs[self.br_tab].url.len() => {
                self.br_tabs[self.br_tab].url
                    .copy_within(self.br_tabs[self.br_tab].cursor..self.br_tabs[self.br_tab].url_len, self.br_tabs[self.br_tab].cursor + 1);
                self.br_tabs[self.br_tab].url[self.br_tabs[self.br_tab].cursor] = key;
                self.br_tabs[self.br_tab].cursor += 1;
                self.br_tabs[self.br_tab].url_len += 1;
            }
            _ => {}
        }
    }

    // ---- scrolling one window ----------------------------------------------------

    fn terminal_visible(&self) -> usize {
        let w = self.windows[TERMINAL];
        (((w.h - 150) / 20).max(2) as usize).saturating_sub(1)
    }

    fn scroll_app(&mut self, app: usize, delta: i32) {
        match app {
            BROWSER => {
                let (total, visible, _) = self.browser_lines();
                scroll_by(&mut self.br_tabs[self.br_tab].scroll, delta, total, visible);
            }
            FILES => self.files_wheel(delta),
            TERMINAL => {
                let visible = self.terminal_visible();
                let most = max_scroll(self.line_count, visible);
                let mut offset = most.saturating_sub(self.term_back);
                scroll_by(&mut offset, delta, self.line_count, visible);
                self.term_back = most - offset;
            }
            EDITOR => {
                let (total, visible) = self.editor_lines();
                scroll_by(&mut self.ed_scroll, delta, total, visible);
            }
            _ => {}
        }
    }

    fn wheel(&mut self, lines: i32, steps: i32) {
        if self.search_open || self.menu_open.is_some() || self.task_open || self.snap_open {
            return;
        }
        // The frontmost program window under the pointer gets
        // the wheel; the one behind it never does, and nothing
        // scrolls behind a program window.
        for slot in self.gui_slots_front().into_iter().flatten() {
            if let Some(g) = locked(|| procs::gui_snapshot(slot)) {
                if inside(self.cursor_x, self.cursor_y, g.x, g.y, g.w, g.h) {
                    locked(|| procs::gui_wheel(
                        slot,
                        self.cursor_x - g.x,
                        self.cursor_y - g.y - TITLE_H,
                        lines,
                        steps,
                        self.click_modifiers,
                    ));
                    return;
                }
            }
        }
        let order = self.order;
        let app = order
            .iter()
            .rev()
            .copied()
            .find(|&app| {
                let w = self.windows[app];
                w.open && w.desktop == self.vdesk_current
                    && inside(self.cursor_x, self.cursor_y, w.x, w.y, w.w, w.h)
            })
            .or_else(|| self.front());
        if let Some(app) = app {
            self.scroll_app(app, lines);
        }
    }

    // ---- menus and search ----------------------------------------------------------
    // Every label in the bar opens something real.  Power items go
    // through the Terminal's existing exact-yes confirmation rather
    // than a second, weaker one here.

    fn menu_rect(menu: u8) -> (i32, i32, i32, i32) {
        match menu {
            0 => (8, 0, 98, 35),
            1 => (108, 0, 78, 35),
            2 => (188, 0, 92, 35),
            _ => (282, 0, 82, 35),
        }
    }

    fn menu_items(menu: u8) -> &'static [(&'static str, &'static str)] {
        match menu {
            0 => &[
                ("About Flow OS", "حول Flow OS"),
                ("Flow Kernel", "نواة Flow"),
                ("Settings", "الإعدادات"),
                ("Switch Keyboard", "تبديل الكيبورد"),
                ("Reboot...", "إعادة التشغيل..."),
                ("Shut Down...", "الإطفاء..."),
                ("Lock Screen", "قفل الشاشة"),
            ],
            1 => &[
                ("Flow Kernel", "نواة Flow"),
                ("Files", "الملفات"),
                ("Terminal", "الطرفية"),
                ("Text Editor", "محرر النصوص"),
                ("Calculator", "الحاسبة"),
                ("Settings", "الإعدادات"),
                ("Browser", "المتصفح"),
                ("Task Manager", "مدير المهام"),
                ("Photos", "الصور"),
                ("Music", "الموسيقى"),
                ("Video", "الفيديو"),
                ("Calendar", "التقويم"),
                ("Store & Backup", "المتجر والنسخ الاحتياطي"),
                ("About Flow OS", "حول Flow OS"),
                ("Run HELLO.EXE", "تشغيل HELLO.EXE"),
            ],
            _ => &[
                ("Close Window", "إغلاق النافذة"),
                ("Zoom / Restore", "تكبير / استعادة"),
                ("Next Window", "النافذة التالية"),
            ],
        }
    }

    /// Put one Flow window in a placement, keeping the exact
    /// normal rectangle from before its first snap or maximise.
    fn place_window(&mut self, app: usize, place: u8) {
        let (width, height) = (self.width, self.height);
        let win = &mut self.windows[app];
        if place == win.placement {
            return;
        }
        if win.placement == PLACE_NORMAL {
            win.saved = Some((win.x, win.y, win.w, win.h));
        }
        win.placement = place;
        if place == PLACE_NORMAL {
            if let Some((sx, sy, sw, sh)) = win.saved.take() {
                (win.x, win.y, win.w, win.h) = (sx, sy, sw, sh);
            }
        } else if place == PLACE_VERTICAL {
            // Shift+Win+Up keeps this window's x and width exactly.
            win.y = 52;
            win.h = (height - 164).max(1);
        } else {
            (win.x, win.y, win.w, win.h) = placement_rect(place, width, height);
        }
    }

    fn toggle_zoom(&mut self, app: usize) {
        let to = if self.windows[app].placement == PLACE_NORMAL {
            PLACE_MAXIMISED
        } else {
            PLACE_NORMAL
        };
        self.place_window(app, to);
    }

    fn menu_action(&mut self, menu: u8, item: usize) {
        serial::write(b"desktop: menu ");
        serial::num(menu as u64);
        serial::write(b" item ");
        serial::num(item as u64);
        serial::write(b"\n");
        match (menu, item) {
            (0, 0) => self.focus(ABOUT),
            (0, 1) => self.focus(SYSTEM),
            (0, 2) => self.focus(SETTINGS),
            (0, 3) => self.set_keyboard(!self.kb_arabic, b"quick-menu"),
            (0, 4) => {
                self.focus(TERMINAL);
                self.command(b"reboot");
            }
            (0, 5) => {
                self.focus(TERMINAL);
                self.command(b"shutdown");
            }
            (0, _) => {
                if self.account.is_some() {
                    self.lock_screen(b"menu");
                } else {
                    // No account to lock with: the page that makes
                    // one, not a lock screen anyone can walk past.
                    self.settings_page = 6;
                    self.focus(SETTINGS);
                }
            }
            (1, 14) => self.launch_exe(),
            (1, 10) => self.focus(VIDEO),
            (1, 11) => self.focus(CALENDAR),
            (1, 12) => self.focus(STORE),
            (1, 13) => self.focus(ABOUT),
            (1, app) => self.focus(app),
            (2, 0) => {
                if let Some(app) = self.front() {
                    self.windows[app].open = false;
                    self.windows[app].minimized = false;
                    self.windows[app].minimized_by_win_m = false;
                }
            }
            (2, 1) => {
                if let Some(app) = self.front() {
                    self.toggle_zoom(app);
                }
            }
            _ => {
                if let Some(front) = self.front() {
                    let order = self.order;
                    if let Some(app) = order
                        .iter()
                        .copied()
                        .find(|&a| a != front && self.windows[a].open
                            && self.windows[a].desktop == self.vdesk_current)
                    {
                        self.focus(app);
                    }
                }
            }
        }
    }

    fn open_search(&mut self) {
        self.menu_open = None;
        self.snap_open = false;
        self.search_open = true;
        self.search_query_len = 0;
        self.search_entry_count = disk(|| storage::list_dir(b"", &mut self.search_entries));
        serial::write(b"desktop: search opened, root entries=");
        serial::num(self.search_entry_count as u64);
        serial::write(b"\n");
    }

    /// (0 = app, 1 = FLOWDATA root entry), apps first.  An empty
    /// query lists the apps; file names join once there is a query,
    /// so the panel never pretends to search subdirectories.
    fn search_results(&self, out: &mut [(u8, usize); 14]) -> usize {
        let query = &self.search_query[..self.search_query_len];
        let mut n = 0;
        for app in 0..APPS {
            let (en, ar) = app_title(app);
            if n < out.len()
                && (contains_ignore_case(en.as_bytes(), query)
                    || contains_ignore_case(ar.as_bytes(), query))
            {
                out[n] = (0, app);
                n += 1;
            }
        }
        if !query.is_empty() {
            for (i, e) in self.search_entries[..self.search_entry_count]
                .iter()
                .enumerate()
            {
                if n < out.len() && contains_ignore_case(&e.name[..e.name_len], query) {
                    out[n] = (1, i);
                    n += 1;
                }
            }
        }
        n
    }

    fn activate_search(&mut self, kind: u8, index: usize) {
        self.search_open = false;
        if kind == 0 {
            self.focus(index);
            serial::write(b"desktop: search opened an app\n");
            return;
        }
        let wanted = self.search_entries[index];
        if !wanted.directory
            && [b".AVI".as_slice(), b".MP4", b".MOV", b".M4V", b".MKV", b".WEBM"]
                .iter()
                .any(|x| has_extension(&wanted.name[..wanted.name_len], x))
        {
            let name = wanted.name;
            self.open_video_path(&name[..wanted.name_len]);
            self.focus(VIDEO);
            return;
        }
        if !wanted.directory && has_extension(&wanted.name[..wanted.name_len], b"EXE") {
            // Search runs a program, as a person expects; the same
            // checked on-demand loader decides if it is supported.
            let name = wanted.name;
            self.launch_pe(&name[..wanted.name_len], b"");
            return;
        }
        self.fx_search_root(wanted);
        self.focus(FILES);
    }

    fn search_key(&mut self, key: u8) {
        match key {
            27 => self.search_open = false,
            8 if self.search_query_len > 0 => {
                self.search_query_len = prev_boundary(
                    &self.search_query[..self.search_query_len],
                    self.search_query_len,
                );
            }
            10 => {
                let mut results = [(0, 0); 14];
                if self.search_results(&mut results) > 0 {
                    let (kind, index) = results[0];
                    self.activate_search(kind, index);
                }
            }
            0x20..=0x7e => {
                // The keyboard layout decides, as in the editor: an
                // Arabic layout searches the Arabic app names and the
                // interface language is left alone.
                let (bytes, n) = typed_key(self.kb_arabic, key);
                if self.search_query_len + n <= self.search_query.len() {
                    self.search_query[self.search_query_len..self.search_query_len + n]
                        .copy_from_slice(&bytes[..n]);
                    self.search_query_len += n;
                }
            }
            _ => {}
        }
    }

    fn search_rect(&self) -> (i32, i32, i32, i32) {
        let mut results = [(0, 0); 14];
        let n = self.search_results(&mut results).max(1);
        ((self.width - 620) / 2, 64, 620, 126 + n as i32 * 42)
    }

    // ---- Windows-style shortcuts -------------------------------------------
    // the author asked for the Windows keyboard shortcuts, a screenshot
    // key and a fast answer to everything (2026-12-14).  What is
    // real here, on the PS/2 and USB paths alike and only on an
    // unlocked desktop (update_locked never calls this): Alt+Tab and
    // Alt+Shift+Tab between the open desktop windows, the Windows
    // key alone and Win+S for the app/root-file search Flow already
    // has (there is no Start menu to pretend at), Win+D show desktop
    // and back, Win+E Files, Win+L the agreed lock screen, Win+R the
    // Terminal with `run ` typed (the run prompt Flow really has),
    // Win+I Settings, Win+M minimise every window and Shift+Win+M
    // restore exactly the ones it minimised, Win+Left/Right/Up/Down
    // snap, maximise, restore and minimise the active window (the
    // running program included, within its own style bits), and
    // Shift+Win+Down restore a snapped or maximised window,
    // Win+Tab Task View over the current desktop's open and
    // minimised windows, with the virtual desktops along its
    // bottom, Win+Ctrl+D/Left/Right/F4 creating, moving between
    // and closing virtual desktops (at most four, no wrap),
    // Shift+Win+Up stretch vertically, Ctrl+Shift+Esc the task
    // manager, Alt+F4 close, PrintScreen
    // for a whole-screen BMP and Win+Shift+S to snip a region; both
    // also copy the picture to the system clipboard, so it pastes
    // straight into a program.  Win+Z and a maximise-button hover
    // open Snap Layouts, and a snap to a half or quarter offers
    // Snap Assist for the empty side.  No
    // second monitor for a repeated snap to move to,
    // and no Fn, fan or vendor key: those never reach an i8042 or a HID
    // boot report, so they wait for hardware that names them, device
    // by device, instead of one layout claimed for all.  Nothing here
    // waits or animates: a shortcut is answered in the same update
    // that read it, and the next frame is the answer.

    fn log_shortcut(&self, name: &[u8], what: &[u8]) {
        locked(|| {
        serial::write(b"shortcut: ");
        serial::write(name);
        serial::write(b" -> ");
        serial::write(what);
        serial::write(b"\n");
        });
    }

    fn shortcut_focus(&mut self, name: &[u8], app: usize) {
        self.menu_open = None;
        self.clip_open = false;
        self.search_open = false;
        self.task_open = false;
        self.snap_open = false;
        self.gui_focus = None;
        self.focus(app);
        self.log_shortcut(name, app_title(app).0.as_bytes());
    }

    fn placement_name(place: u8) -> &'static [u8] {
        match place {
            PLACE_MAXIMISED => b"maximised",
            PLACE_LEFT => b"left half",
            PLACE_RIGHT => b"right half",
            PLACE_TOP_LEFT => b"top-left quarter",
            PLACE_TOP_RIGHT => b"top-right quarter",
            PLACE_BOTTOM_LEFT => b"bottom-left quarter",
            PLACE_BOTTOM_RIGHT => b"bottom-right quarter",
            PLACE_VERTICAL => b"stretched vertically",
            _ => b"restored",
        }
    }

    fn log_placement(&self, name: &[u8], who: &[u8], place: u8,
                     rect: (i32, i32, i32, i32)) {
        locked(|| {
        serial::write(b"shortcut: ");
        serial::write(name);
        serial::write(b" -> ");
        serial::write(who);
        serial::write(b" ");
        serial::write(Self::placement_name(place));
        serial::write(b" x=");
        serial::num(rect.0.max(0) as u64);
        serial::write(b" y=");
        serial::num(rect.1.max(0) as u64);
        serial::write(b" w=");
        serial::num(rect.2.max(0) as u64);
        serial::write(b" h=");
        serial::num(rect.3.max(0) as u64);
        serial::write(b"\n");
        });
    }

    /// Win+M: minimise every open Flow window and both running
    /// programs on this desktop, marking exactly the ones this
    /// press minimised.  A modal program window refuses and
    /// stays, as on Windows; windows already closed by hand
    /// are not claimed.
    fn minimize_all(&mut self) {
        self.menu_open = None;
        self.search_open = false;
        // This desktop only: another desktop's windows keep the
        // state they were left in, minimised or not.
        let here = self.vdesk_current;
        let already = self.windows.iter()
            .any(|w| w.desktop == here && w.minimized_by_win_m)
            || (0..procs::PE_SLOTS).any(|slot| {
                self.gui_here_slot(slot)
                    && locked(|| procs::gui_minimize_all_marked(slot))
            });
        if !already {
            self.minimize_all_front[here as usize] = self.front();
            self.minimize_all_gui_focus[here as usize] = self.focused_gui();
        }
        let mut count = 0usize;
        for win in self.windows.iter_mut() {
            if win.open && win.desktop == here {
                win.open = false;
                win.minimized = true;
                win.minimized_by_win_m = true;
                count += 1;
            }
        }
        let mut refused = false;
        for slot in 0..procs::PE_SLOTS {
            if !self.gui_here_slot(slot) {
                continue;
            }
            if locked(|| procs::gui_minimize_all(slot)) {
                count += 1;
                if self.gui_focus == Some(slot) {
                    self.gui_focus = None;
                }
            } else if locked(|| procs::gui_rect(slot)).is_some() {
                refused = true;
            }
        }
        self.drag = None;
        self.gui_drag = None;
        self.gui_resize = None;
        locked(|| {
        serial::write(b"shortcut: Win+M -> minimised ");
        serial::num(count as u64);
        serial::write(b" window(s) on virtual desktop ");
        serial::num(here as u64 + 1);
        if refused {
            serial::write(b", a program window refused and stayed");
        }
        serial::write(b"\n");
        });
    }

    /// Shift+Win+M: restore only what Win+M minimised and nobody
    /// has touched since, handing the keyboard back to whoever
    /// had it then when that window is among them.
    fn restore_minimize_all(&mut self) {
        self.menu_open = None;
        self.search_open = false;
        let here = self.vdesk_current;
        let mut restored: [bool; APPS] = [false; APPS];
        let mut count = 0usize;
        for (app, win) in self.windows.iter_mut().enumerate() {
            if win.desktop != here {
                continue;
            }
            if win.minimized_by_win_m && !win.open {
                win.open = true;
                win.minimized = false;
                win.minimized_by_win_m = false;
                restored[app] = true;
                count += 1;
            } else if win.minimized_by_win_m {
                // Open again by hand already; not ours to claim.
                win.minimized_by_win_m = false;
            }
        }
        let mut gui_restored = [false; procs::PE_SLOTS];
        for slot in 0..procs::PE_SLOTS {
            if self.gui_here_slot(slot)
                && locked(|| procs::gui_restore_minimize_all(slot))
            {
                gui_restored[slot] = true;
                count += 1;
            }
        }
        if count == 0 {
            self.minimize_all_front[here as usize] = None;
            self.minimize_all_gui_focus[here as usize] = None;
            self.log_shortcut(b"Shift+Win+M", b"nothing Win+M minimised");
            return;
        }
        let saved_focus = self.minimize_all_gui_focus[here as usize];
        if let Some(slot) = saved_focus.filter(|&slot| gui_restored[slot]) {
            self.raise_gui(slot);
        } else if let Some(app) = self.minimize_all_front[here as usize]
            .filter(|&a| restored[a]) {
            self.gui_focus = None;
            self.focus(app);
        } else if let Some(app) = self.order.iter().rev().copied()
            .find(|&a| restored[a])
        {
            self.gui_focus = None;
            self.focus(app);
        } else if let Some(slot) = self.gui_order.iter().rev().copied()
            .find(|&slot| gui_restored[slot])
        {
            self.raise_gui(slot);
        }
        self.minimize_all_front[here as usize] = None;
        self.minimize_all_gui_focus[here as usize] = None;
        locked(|| {
        serial::write(b"shortcut: Shift+Win+M -> restored ");
        serial::num(count as u64);
        serial::write(b" window(s) Win+M minimised\n");
        });
    }

    /// Win+Tab's windows on the desktop showing, most recent
    /// first: -1/-2 are the running Windows programs when they
    /// live here, 0..APPS are Flow windows.  Open windows come
    /// before minimised ones, a closed window is not listed at
    /// all, and another desktop's windows are that desktop's
    /// business.  Recomputed whenever it is asked, so the panel
    /// can never offer a window that has since gone.
    fn task_items(&self) -> ([i8; APPS + 2], usize) {
        let mut items = [0i8; APPS + 2];
        let mut n = 0;
        let mut gui = [None; procs::PE_SLOTS];
        for slot in 0..procs::PE_SLOTS {
            if self.gui_here_slot(slot) {
                gui[slot] = locked(|| procs::gui_dock(slot));
            }
        }
        if let Some(slot) = self.gui_focus {
            if matches!(gui[slot], Some((false, _, _))) {
                items[n] = Self::gui_item(slot);
                n += 1;
            }
        }
        for app in self.order.iter().rev().copied() {
            let win = self.windows[app];
            if win.open && win.desktop == self.vdesk_current {
                items[n] = app as i8;
                n += 1;
            }
        }
        // The other visible program, then minimised programs,
        // each front to back.
        for minimized in [false, true] {
            for slot in self.gui_order.iter().rev().copied() {
                if matches!(gui[slot], Some((m, _, _)) if m == minimized)
                    && !items[..n].contains(&Self::gui_item(slot))
                {
                    items[n] = Self::gui_item(slot);
                    n += 1;
                }
            }
            if !minimized {
                continue;
            }
            for app in self.order.iter().rev().copied() {
                let win = self.windows[app];
                if !win.open && win.minimized
                    && win.desktop == self.vdesk_current {
                    items[n] = app as i8;
                    n += 1;
                }
            }
        }
        (items, n)
    }

    fn task_cols(&self) -> usize {
        if self.width >= 1120 {
            4
        } else if self.width >= 840 {
            3
        } else {
            2
        }
    }

    /// Panel and card geometry in one place, so the card drawn is
    /// the card clicked at every screen size.
    fn task_layout_cols(&self, count: usize) -> usize {
        self.task_cols().min(count.max(1))
    }

    fn task_rect(&self, count: usize) -> (i32, i32, i32, i32) {
        let cols = self.task_layout_cols(count) as i32;
        let rows = ((count.max(1) as i32) + cols - 1) / cols;
        let card_w = ((self.width - 96) / self.task_cols() as i32 - 14).clamp(170, 250);
        // Wide enough for the honest subtitle even with one card;
        // the cards themselves stay one size and centre inside.
        let w = (cols * (card_w + 14) + 28).max(700.min(self.width - 32));
        // Cards, then the virtual-desktop strip along the bottom.
        let h = 164 + rows * 126;
        let x = ((self.width - w) / 2).max(8);
        let y = ((self.height - h) / 2 - 18).clamp(44, (self.height - h - 104).max(44));
        (x, y, w, h)
    }

    fn task_card_rect(&self, count: usize, at: usize) -> (i32, i32, i32, i32) {
        let (x, y, w, _) = self.task_rect(count);
        let cols = self.task_layout_cols(count);
        let card_w = ((self.width - 96) / self.task_cols() as i32 - 14).clamp(170, 250);
        let total = cols as i32 * (card_w + 14) - 14;
        let start = x + (w - total) / 2;
        let col = (at % cols) as i32;
        let row = (at / cols) as i32;
        (start + col * (card_w + 14), y + 104 + row * 126, card_w, 112)
    }

    /// One strip item under the cards: a virtual desktop, or
    /// the + that creates one (only while under the limit).
    /// `at` counts desktops first, then the +.
    fn task_strip_rect(&self, count: usize, at: usize) -> (i32, i32, i32, i32) {
        let (x, y, w, h) = self.task_rect(count);
        let items = self.vdesk_count as i32
            + if self.vdesk_count < VDESK_MAX { 1 } else { 0 };
        let gap = 10;
        let item_w = (w - 48 - gap * (items - 1)) / items.max(1);
        (x + 24 + at as i32 * (item_w + gap), y + h - 60, item_w, 44)
    }

    fn task_strip_items(&self) -> usize {
        self.vdesk_count as usize
            + if self.vdesk_count < VDESK_MAX { 1 } else { 0 }
    }

    fn open_task_view(&mut self) {
        self.menu_open = None;
        self.search_open = false;
        self.clip_open = false;
        self.snap_open = false;
        self.drag = None;
        self.gui_drag = None;
        self.gui_resize = None;
        self.fx_drag = None;
        self.task_open = true;
        self.task_at = 0;
        let (_, count) = self.task_items();
        locked(|| {
        serial::write(b"shortcut: Win+Tab -> Task View windows=");
        serial::num(count as u64);
        serial::write(b" desktop=");
        serial::num(self.vdesk_current as u64 + 1);
        serial::write(b"/");
        serial::num(self.vdesk_count as u64);
        serial::write(b"\n");
        });
    }

    fn close_task_view(&mut self, how: &[u8]) {
        if self.task_open {
            self.task_open = false;
            serial::write(b"desktop: Task View closed ");
            serial::write(how);
            serial::write(b"\n");
        }
    }

    fn choose_task(&mut self, at: usize) {
        let (items, count) = self.task_items();
        if at >= count {
            self.close_task_view(b"with nothing to choose");
            return;
        }
        self.task_open = false;
        // Choosing one window out of a Win+D set leaves the rest
        // minimised in Task View, not owed a surprise restore.
        let here = self.vdesk_current as usize;
        self.show_desktop_saved[here] = None;
        self.show_desktop_gui[here] = [false; procs::PE_SLOTS];
        if let Some(slot) = Self::gui_slot_of_item(items[at]) {
            if locked(|| procs::gui_restore(slot)) {
                self.raise_gui(slot);
            } else {
                self.gui_focus = None;
            }
            let mut name = [0u8; 64];
            let len = Self::gui_log_name(slot, &mut name);
            self.log_shortcut(b"Win+Tab", &name[..len]);
        } else {
            let app = items[at] as usize;
            self.gui_focus = None;
            self.focus(app);
            self.log_shortcut(b"Win+Tab", app_title(app).0.as_bytes());
        }
    }

    fn task_key(&mut self, key: u8) {
        let (_, count) = self.task_items();
        if count == 0 {
            if matches!(key, 27 | 10) {
                self.close_task_view(b"with Esc");
            }
            return;
        }
        let cols = self.task_layout_cols(count);
        self.task_at = self.task_at.min(count - 1);
        match key {
            27 => self.close_task_view(b"with Esc"),
            10 => self.choose_task(self.task_at),
            9 | 0x84 => self.task_at = (self.task_at + 1) % count,
            KEY_SHIFT_TAB | 0x83 => {
                self.task_at = (self.task_at + count - 1) % count;
            }
            0x82 => {
                self.task_at = (self.task_at + cols).min(count - 1);
            }
            0x81 => self.task_at = self.task_at.saturating_sub(cols),
            0x85 => self.task_at = 0,
            0x86 => self.task_at = count - 1,
            KEY_PAGE_DOWN => {
                self.task_at = (self.task_at + cols * 2).min(count - 1);
            }
            KEY_PAGE_UP => {
                self.task_at = self.task_at.saturating_sub(cols * 2);
            }
            _ => {}
        }
    }

    // ---- Snap Assist and Snap Layouts ------------------------------------
    // Windows' own meanings, on the placements Flow really has:
    // snapping a window to a half or quarter offers the other
    // windows of this desktop for the empty side (Snap Assist),
    // and Win+Z or a hover on the maximise button offers the
    // zones themselves (Snap Layouts).  Choosing really places
    // the window; Esc, a click outside, or any other shortcut
    // cancels and changes nothing.  Zones are the halves,
    // quarters, maximised and restore -- no thirds or other
    // Windows 11 templates are claimed, and a program whose
    // style refuses a zone says so instead of moving.

    fn snap_zone(at: usize) -> u8 {
        [PLACE_LEFT, PLACE_RIGHT, PLACE_TOP_LEFT, PLACE_TOP_RIGHT,
         PLACE_BOTTOM_LEFT, PLACE_BOTTOM_RIGHT, PLACE_MAXIMISED,
         PLACE_NORMAL][at.min(7)]
    }

    fn snap_complement(place: u8) -> Option<u8> {
        Some(match place {
            PLACE_LEFT => PLACE_RIGHT,
            PLACE_RIGHT => PLACE_LEFT,
            PLACE_TOP_LEFT => PLACE_TOP_RIGHT,
            PLACE_TOP_RIGHT => PLACE_TOP_LEFT,
            PLACE_BOTTOM_LEFT => PLACE_BOTTOM_RIGHT,
            PLACE_BOTTOM_RIGHT => PLACE_BOTTOM_LEFT,
            _ => return None,
        })
    }

    /// A window already filling `place` on this desktop, so the
    /// zone is not empty and Snap Assist has nothing to offer.
    fn snap_zone_occupied(&self, place: u8) -> bool {
        self.windows.iter().any(|w| {
            w.open && w.desktop == self.vdesk_current && w.placement == place
        }) || (0..procs::PE_SLOTS).any(|slot| {
            self.gui_here_slot(slot)
                && locked(|| procs::gui_frame_info(slot))
                    .is_some_and(|(_, _, _, _, _, p)| p == place)
        })
    }

    /// Snap Assist's windows: this desktop's open windows most
    /// recent first, then its minimised ones, the running
    /// programs among them -- never the window just snapped,
    /// never one already filling the empty zone, and never a
    /// program whose style refuses that zone.
    fn snap_candidates(&self, source: i8, target: u8) -> ([i8; APPS + 2], usize) {
        let mut items = [0i8; APPS + 2];
        let mut n = 0;
        let mut gui_ok = [false; procs::PE_SLOTS];
        for slot in 0..procs::PE_SLOTS {
            gui_ok[slot] = source != Self::gui_item(slot)
                && self.gui_here_slot(slot)
                && locked(|| procs::gui_dock(slot)).is_some()
                && locked(|| procs::gui_placement(slot)) != Some(target)
                && locked(|| procs::gui_can_place(slot, target));
        }
        if let Some(slot) = self.gui_focus {
            if gui_ok[slot] {
                items[n] = Self::gui_item(slot);
                n += 1;
            }
        }
        for app in self.order.iter().rev().copied() {
            let win = self.windows[app];
            if app as i8 != source && win.open
                && win.desktop == self.vdesk_current
                && win.placement != target {
                items[n] = app as i8;
                n += 1;
            }
        }
        for slot in self.gui_order.iter().rev().copied() {
            if gui_ok[slot] && !items[..n].contains(&Self::gui_item(slot)) {
                items[n] = Self::gui_item(slot);
                n += 1;
            }
        }
        for app in self.order.iter().rev().copied() {
            let win = self.windows[app];
            if app as i8 != source && !win.open && win.minimized
                && win.desktop == self.vdesk_current
                && win.placement != target {
                items[n] = app as i8;
                n += 1;
            }
        }
        (items, n)
    }

    fn snap_count(&self) -> usize {
        if self.snap_mode == 1 {
            8
        } else {
            self.snap_candidates(self.snap_source, self.snap_target).1
        }
    }

    fn snap_cols(&self, panel_w: i32, count: usize) -> usize {
        if self.snap_mode == 1 {
            4
        } else if panel_w >= 540 {
            3.min(count.max(1))
        } else {
            2.min(count.max(1))
        }
    }

    /// Panel geometry in one place, so the card drawn is the
    /// card clicked.  Assist sits inside the empty zone itself,
    /// as on Windows; layouts sit where they opened.
    fn snap_panel_rect(&self) -> (i32, i32, i32, i32) {
        let count = self.snap_count().max(1);
        if self.snap_mode == 1 {
            return (self.snap_x, self.snap_y, 620.min(self.width - 16), 372);
        }
        let (tx, ty, tw, th) = placement_rect(self.snap_target, self.width, self.height);
        let w = (tw - 24).clamp(320, 640).min(self.width - 16);
        let cols = self.snap_cols(w, count);
        let rows = (count + cols - 1) / cols;
        let h = 126 + rows as i32 * 104;
        let x = (tx + (tw - w) / 2).clamp(8, (self.width - w - 8).max(8));
        let y = (ty + (th - h) / 2).clamp(44, (self.height - h - 104).max(44));
        (x, y, w, h)
    }

    fn snap_card_rect(&self, at: usize) -> (i32, i32, i32, i32) {
        let (x, y, w, _) = self.snap_panel_rect();
        if self.snap_mode == 1 {
            let col = (at % 4) as i32;
            let row = (at / 4) as i32;
            return (x + 24 + col * 146, y + 118 + row * 112, 132, 100);
        }
        let count = self.snap_count().max(1);
        let cols = self.snap_cols(w, count);
        let card_w = (w - 48 - (cols as i32 - 1) * 12) / cols as i32;
        let col = (at % cols) as i32;
        let row = (at / cols) as i32;
        (x + 24 + col * (card_w + 12), y + 112 + row * 104, card_w, 92)
    }

    fn close_snap(&mut self, how: &[u8]) {
        if self.snap_open {
            self.snap_open = false;
            self.snap_from_hover = false;
            serial::write(b"desktop: Snap ");
            serial::write(if self.snap_mode == 1 { b"Layouts" } else { b"Assist" });
            serial::write(b" closed ");
            serial::write(how);
            serial::write(b"\n");
        }
    }

    /// After a real snap to a half or quarter: offer the empty
    /// side, unless it is already filled or nobody is left to
    /// fill it -- then nothing opens and the log says why.
    fn open_snap_assist(&mut self, source: i8, placed: u8) {
        let Some(target) = Self::snap_complement(placed) else { return };
        if self.snap_zone_occupied(target) {
            serial::write(b"desktop: Snap Assist not offered, the empty side is already filled\n");
            return;
        }
        let (_, count) = self.snap_candidates(source, target);
        if count == 0 {
            serial::write(b"desktop: Snap Assist not offered, no other window on this desktop\n");
            return;
        }
        self.menu_open = None;
        self.search_open = false;
        self.clip_open = false;
        self.task_open = false;
        self.snap_open = true;
        self.snap_mode = 0;
        self.snap_at = 0;
        self.snap_source = source;
        self.snap_target = target;
        self.snap_from_hover = false;
        self.snap_refused = false;
        locked(|| {
        serial::write(b"desktop: Snap Assist open for the ");
        serial::write(Self::placement_name(target));
        serial::write(b", windows=");
        serial::num(count as u64);
        serial::write(b"\n");
        });
    }

    fn snap_source_button(&self, source: i8) -> Option<(i32, i32, i32, i32)> {
        if let Some(slot) = Self::gui_slot_of_item(source) {
            if !self.gui_here_slot(slot) {
                return None;
            }
            let (x, y, _, _, _, _) = locked(|| procs::gui_frame_info(slot))?;
            Some((x + 66, y + 13, 22, 22))
        } else if source >= 0 {
            let win = self.windows[source as usize];
            (win.open && win.desktop == self.vdesk_current)
                .then_some((win.x + 66, win.y + 13, 22, 22))
        } else {
            None
        }
    }

    fn open_snap_layouts(&mut self, source: i8, via: &[u8],
                         anchor: Option<(i32, i32)>) {
        self.menu_open = None;
        self.search_open = false;
        self.clip_open = false;
        self.task_open = false;
        self.snap_open = true;
        self.snap_mode = 1;
        self.snap_at = 0;
        self.snap_source = source;
        self.snap_target = PLACE_NORMAL;
        self.snap_from_hover = false;
        self.snap_refused = false;
        let w = 620.min(self.width - 16);
        let (x, y) = anchor.unwrap_or(((self.width - w) / 2, 92));
        self.snap_x = x.clamp(8, (self.width - w - 8).max(8));
        self.snap_y = y.clamp(44, (self.height - 372 - 104).max(44));
        locked(|| {
        serial::write(b"shortcut: ");
        serial::write(via);
        serial::write(b" -> Snap Layouts for ");
        if let Some(slot) = Self::gui_slot_of_item(source) {
            let mut name = [0u8; 64];
            let len = Self::gui_log_name(slot, &mut name);
            serial::write(&name[..len]);
        } else {
            serial::write(app_title(source as usize).0.as_bytes());
        }
        serial::write(b"\n");
        });
    }

    fn open_snap_layouts_active(&mut self) {
        if let Some(slot) = self.focused_gui() {
            self.open_snap_layouts(Self::gui_item(slot), b"Win+Z", None);
        } else if let Some(app) = self.front() {
            self.gui_focus = None;
            self.open_snap_layouts(app as i8, b"Win+Z", None);
        } else {
            self.log_shortcut(b"Win+Z", b"no active window");
        }
    }

    /// Put one window (the layouts source, or an assist
    /// candidate) in one zone.  False is a real refusal by the
    /// program's own style or modal question, nothing changed.
    fn snap_place(&mut self, who: i8, place: u8, via: &[u8]) -> bool {
        if let Some(slot) = Self::gui_slot_of_item(who) {
            let (outcome, x, y, w, h) =
                locked(|| procs::gui_place(slot, place));
            let mut name = [0u8; 64];
            let len = Self::gui_log_name(slot, &mut name);
            if outcome == 17 {
                let mut refused = [0u8; 96];
                let mut rn = 0;
                append_bytes(&mut refused, &mut rn, &name[..len]);
                append_bytes(&mut refused, &mut rn,
                             b" refused (its style or a modal question)");
                self.log_shortcut(via, &refused[..rn]);
                return false;
            }
            self.raise_gui(slot);
            self.log_placement(via, &name[..len], place, (x, y, w, h));
            true
        } else {
            let app = who as usize;
            self.gui_focus = None;
            self.focus(app);
            self.place_window(app, place);
            let win = self.windows[app];
            self.log_placement(
                via,
                app_title(app).0.as_bytes(),
                place,
                (win.x, win.y, win.w, win.h),
            );
            true
        }
    }

    fn choose_snap(&mut self, at: usize) {
        if self.snap_mode == 1 {
            if at >= 8 {
                return;
            }
            let place = Self::snap_zone(at);
            let source = self.snap_source;
            if !self.snap_place(source, place, b"Snap Layouts") {
                // Stay open and say so on the panel; the window
                // did not move and no zone is claimed.
                self.snap_refused = true;
                return;
            }
            self.snap_open = false;
            self.snap_from_hover = false;
            self.open_snap_assist(source, place);
            return;
        }
        let (items, count) = self.snap_candidates(self.snap_source, self.snap_target);
        if at >= count {
            self.close_snap(b"with nothing to choose");
            return;
        }
        let who = items[at];
        let target = self.snap_target;
        if !self.snap_place(who, target, b"Snap Assist") {
            self.snap_refused = true;
            return;
        }
        self.snap_open = false;
        self.snap_from_hover = false;
        // A quarter filled beside a quarter can leave another
        // empty quarter; offer that too, until the side is full
        // or Esc says enough.
        self.open_snap_assist(who, target);
    }

    fn snap_key(&mut self, key: u8) {
        let count = self.snap_count();
        if count == 0 {
            if matches!(key, 27 | 10) {
                self.close_snap(b"with Esc");
            }
            return;
        }
        let (x, _, w, _) = self.snap_panel_rect();
        let cols = self.snap_cols(w, count);
        let _ = x;
        self.snap_at = self.snap_at.min(count - 1);
        match key {
            27 => self.close_snap(b"with Esc"),
            10 | b' ' => self.choose_snap(self.snap_at),
            9 | 0x84 => self.snap_at = (self.snap_at + 1) % count,
            KEY_SHIFT_TAB | 0x83 => {
                self.snap_at = (self.snap_at + count - 1) % count;
            }
            0x82 => self.snap_at = (self.snap_at + cols).min(count - 1),
            0x81 => self.snap_at = self.snap_at.saturating_sub(cols),
            0x85 => self.snap_at = 0,
            0x86 => self.snap_at = count - 1,
            KEY_PAGE_DOWN => {
                self.snap_at = (self.snap_at + cols * 2).min(count - 1);
            }
            KEY_PAGE_UP => {
                self.snap_at = self.snap_at.saturating_sub(cols * 2);
            }
            b'1'..=b'8' if (key - b'1') as usize <= count => {
                let at = (key - b'1') as usize;
                if at < count {
                    self.snap_at = at;
                    self.choose_snap(at);
                }
            }
            _ => {}
        }
    }

    /// The maximise button under the pointer, if any: the
    /// frontmost program's when its window is on top there,
    /// else the front Flow window's.  -3 is none, and a window
    /// under the pointer that is not on its green button
    /// blocks the ones behind it, as a click there would.
    fn snap_hover_candidate(&self) -> i8 {
        if self.buttons != 0 || self.menu_open.is_some() || self.search_open
            || self.clip_open || self.task_open || self.snip_active
            || self.drag.is_some() || self.gui_drag.is_some()
            || self.gui_resize.is_some() {
            return -3;
        }
        for slot in self.gui_slots_front().into_iter().flatten() {
            if let Some((gx, gy, gw, gh, maximizable, _)) =
                locked(|| procs::gui_frame_info(slot)) {
                if inside(self.cursor_x, self.cursor_y, gx, gy, gw, gh) {
                    return if maximizable
                        && inside(self.cursor_x, self.cursor_y,
                                  gx + 66, gy + 13, 22, 22) {
                        Self::gui_item(slot)
                    } else {
                        -3
                    };
                }
            }
        }
        for app in self.order.iter().rev().copied() {
            let win = self.windows[app];
            if win.open && win.desktop == self.vdesk_current
                && inside(self.cursor_x, self.cursor_y, win.x, win.y, win.w, win.h) {
                return if inside(self.cursor_x, self.cursor_y,
                                 win.x + 66, win.y + 13, 22, 22) {
                    app as i8
                } else {
                    -3
                };
            }
        }
        -3
    }

    /// A real hover on the maximise button opens Snap Layouts
    /// after 450 ms, as on Windows; moving off the button and
    /// the panel closes it again.  True when the scene changed.
    fn update_snap_hover(&mut self) -> bool {
        if self.snap_open {
            if self.snap_mode == 1 && self.snap_from_hover {
                let (x, y, w, h) = self.snap_panel_rect();
                let on_panel = inside(self.cursor_x, self.cursor_y, x, y, w, h);
                let on_button = self.snap_source_button(self.snap_source)
                    .is_some_and(|(bx, by, bw, bh)| {
                        inside(self.cursor_x, self.cursor_y, bx, by, bw, bh)
                    });
                if !on_panel && !on_button {
                    self.close_snap(b"by moving away");
                    self.snap_hover = -3;
                    return true;
                }
            }
            return false;
        }
        let candidate = self.snap_hover_candidate();
        let now = TICKS.load(Ordering::SeqCst);
        if candidate != self.snap_hover {
            self.snap_hover = candidate;
            self.snap_hover_since = now;
            return false;
        }
        if candidate != -3 && now.saturating_sub(self.snap_hover_since) >= 45 {
            if let Some((bx, by, _, _)) = self.snap_source_button(candidate) {
                self.open_snap_layouts(
                    candidate,
                    b"maximise hover",
                    Some((bx - 70, by + 30)),
                );
                self.snap_from_hover = true;
                return true;
            }
        }
        false
    }

    /// One Win+arrow on the active window: the running program
    /// when it has the keyboard, else the front Flow window.
    /// With neither, it does nothing and says so.
    fn window_arrow(&mut self, key: u8) {
        let name: &[u8] = match key {
            KEY_WIN_LEFT => b"Win+Left",
            KEY_WIN_RIGHT => b"Win+Right",
            KEY_WIN_UP => b"Win+Up",
            KEY_WIN_SHIFT_DOWN => b"Shift+Win+Down",
            KEY_WIN_SHIFT_UP => b"Shift+Win+Up",
            _ => b"Win+Down",
        };
        self.menu_open = None;
        self.search_open = false;
        if let Some(slot) = self.focused_gui() {
            let (outcome, x, y, w, h) =
                locked(|| procs::gui_window_shortcut(slot, key));
            let mut prog = [0u8; 64];
            let plen = Self::gui_log_name(slot, &mut prog);
            match outcome {
                16 => {
                    // The other program, if it is showing here,
                    // takes the keyboard; else the front Flow
                    // window has it by default.
                    let other = 1 - slot;
                    self.gui_focus = (self.gui_here_slot(other)
                        && locked(|| procs::gui_generation(other)).is_some())
                        .then_some(other);
                    if let Some(other) = self.gui_focus {
                        self.gui_order = [slot, other];
                    }
                    let mut line = [0u8; 80];
                    let mut ln = 0;
                    append_bytes(&mut line, &mut ln, &prog[..plen]);
                    append_bytes(&mut line, &mut ln, b" minimised");
                    self.log_shortcut(name, &line[..ln]);
                }
                17 => {
                    let mut line = [0u8; 112];
                    let mut ln = 0;
                    append_bytes(&mut line, &mut ln, &prog[..plen]);
                    append_bytes(&mut line, &mut ln,
                                 b" refused (its style or a modal question)");
                    self.log_shortcut(name, &line[..ln]);
                }
                18 => {
                    let mut line = [0u8; 96];
                    let mut ln = 0;
                    append_bytes(&mut line, &mut ln, &prog[..plen]);
                    append_bytes(&mut line, &mut ln,
                                 b" already there, one display only");
                    self.log_shortcut(name, &line[..ln]);
                }
                place => {
                    self.log_placement(name, &prog[..plen], place, (x, y, w, h));
                    self.open_snap_assist(Self::gui_item(slot), place);
                }
            }
            return;
        }
        let Some(app) = self.front() else {
            self.log_shortcut(name, b"no active window");
            return;
        };
        self.gui_focus = None;
        match placement_after(self.windows[app].placement, key) {
            None => {
                self.windows[app].open = false;
                self.windows[app].minimized = true;
                self.windows[app].minimized_by_win_m = false;
                self.drag = None;
                serial::write(b"shortcut: ");
                serial::write(name);
                serial::write(b" -> ");
                serial::write(app_title(app).0.as_bytes());
                serial::write(b" minimised\n");
            }
            Some(place) if place == self.windows[app].placement => {
                serial::write(b"shortcut: ");
                serial::write(name);
                serial::write(b" -> ");
                serial::write(app_title(app).0.as_bytes());
                serial::write(b" already there, one display only\n");
            }
            Some(place) => {
                self.place_window(app, place);
                let win = self.windows[app];
                self.log_placement(
                    name,
                    app_title(app).0.as_bytes(),
                    place,
                    (win.x, win.y, win.w, win.h),
                );
                self.open_snap_assist(app as i8, place);
            }
        }
    }

    /// True when the key was a shortcut and goes no further.
    fn shortcut(&mut self, key: u8) -> bool {
        if !matches!(
            key,
            KEY_ALT_TAB
                | KEY_ALT_SHIFT_TAB
                | KEY_WIN
                | KEY_WIN_D
                | KEY_WIN_E
                | KEY_WIN_L
                | KEY_WIN_R
                | KEY_WIN_S
                | KEY_CTRL_SHIFT_ESC
                | KEY_ALT_F4
                | KEY_PRINT_SCREEN
                | KEY_WIN_SHIFT_S
                | KEY_WIN_V
                | KEY_WIN_I
                | KEY_WIN_M
                | KEY_WIN_SHIFT_M
                | KEY_WIN_LEFT
                | KEY_WIN_RIGHT
                | KEY_WIN_UP
                | KEY_WIN_DOWN
                | KEY_WIN_SHIFT_DOWN
                | KEY_WIN_SHIFT_UP
                | KEY_WIN_TAB
                | KEY_WIN_CTRL_D
                | KEY_WIN_CTRL_LEFT
                | KEY_WIN_CTRL_RIGHT
                | KEY_WIN_CTRL_F4
                | KEY_WIN_Z
        ) {
            return false;
        }
        if matches!(key, KEY_PRINT_SCREEN | KEY_WIN_SHIFT_S) {
            self.task_open = false;
            self.snap_open = false;
            let via: &'static [u8] = if key == KEY_PRINT_SCREEN {
                b"PrintScreen"
            } else {
                b"Win+Shift+S"
            };
            if gpu::program_owns_scanout() {
                // The canvas behind a program's frame is not the
                // screen; saving it under a screenshot's name would
                // be a lie with a file name.
                self.log_shortcut(via, b"refused, a program frame owns the screen");
                self.notify(
                    2,
                    b"Screenshot refused: a program owns the screen (Esc first)",
                );
            } else if key == KEY_WIN_SHIFT_S {
                // A real region snip, not a whole screen under a
                // snipping name: dim, drag, release to save exactly
                // that rectangle, Esc or a right click to walk away.
                self.menu_open = None;
                self.search_open = false;
                self.snip_active = true;
                self.snip_start = None;
                self.log_shortcut(via, b"region snip armed, drag to select");
            } else {
                self.screenshot_region = None;
                self.screenshot_pending = Some(via);
                self.log_shortcut(via, b"screenshot of this frame queued");
            }
            return true;
        }
        // Any other shortcut is the user taking the desktop back,
        // and a half-asked delete question does not travel with it.
        gpu::reclaim_scanout_via(b"a shortcut");
        // Alt+F4 closes a panel before any window, so remember the
        // panel before the generic shortcut path closes it below.
        let panel_open = self.search_open || self.menu_open.is_some()
            || self.clip_open || self.task_open || self.snap_open;
        if key != KEY_WIN_V {
            self.clip_open = false;
        }
        if key != KEY_WIN_TAB {
            self.task_open = false;
        }
        if key != KEY_WIN_Z {
            self.snap_open = false;
            self.snap_from_hover = false;
        }
        if self.confirm_delete {
            self.confirm_delete = false;
            self.permanent_delete = false;
            serial::write(b"files: delete cancelled by a shortcut, nothing deleted\n");
        }
        match key {
            KEY_ALT_TAB | KEY_ALT_SHIFT_TAB => {
                let name: &[u8] = if key == KEY_ALT_TAB {
                    b"Alt+Tab"
                } else {
                    b"Alt+Shift+Tab"
                };
                self.menu_open = None;
                self.search_open = false;
                // The cycle, most recent first: whoever has the
                // keyboard, the other running program (out of
                // the Dock if that is where it was), the open
                // Flow windows, then the minimised ones.  Two
                // programs toggle between themselves first, as
                // two windows do on Windows.
                let here = self.vdesk_current;
                let mut items = [0i8; APPS + 2];
                let mut n = 0;
                let current = match self.focused_gui() {
                    Some(slot) => Some(Self::gui_item(slot)),
                    None => self.front().map(|app| app as i8),
                };
                if let Some(item) = current {
                    items[n] = item;
                    n += 1;
                }
                for slot in self.gui_order.iter().rev().copied() {
                    if self.gui_here_slot(slot)
                        && locked(|| procs::gui_dock(slot)).is_some()
                        && !items[..n].contains(&Self::gui_item(slot))
                    {
                        items[n] = Self::gui_item(slot);
                        n += 1;
                    }
                }
                for app in self.order.iter().rev().copied() {
                    let win = self.windows[app];
                    if win.open && win.desktop == here
                        && !items[..n].contains(&(app as i8))
                    {
                        items[n] = app as i8;
                        n += 1;
                    }
                }
                for app in self.order.iter().copied() {
                    let win = self.windows[app];
                    if !win.open && win.minimized && win.desktop == here
                        && !items[..n].contains(&(app as i8))
                    {
                        items[n] = app as i8;
                        n += 1;
                    }
                }
                // Alt+Tab is the most recent other window, so a
                // second press goes straight back; with Shift it
                // is the least recent one.
                let target = if n < 2 {
                    None
                } else if key == KEY_ALT_TAB {
                    Some(items[1])
                } else {
                    Some(items[n - 1])
                };
                match target {
                    Some(item) => {
                        if let Some(slot) = Self::gui_slot_of_item(item) {
                            locked(|| procs::gui_restore(slot));
                            self.raise_gui(slot);
                            let mut prog = [0u8; 64];
                            let plen = Self::gui_log_name(slot, &mut prog);
                            self.log_shortcut(name, &prog[..plen]);
                        } else {
                            self.shortcut_focus(
                                name,
                                item as usize,
                            );
                        }
                    }
                    None => self.log_shortcut(name, b"no other open window"),
                }
            }
            KEY_WIN | KEY_WIN_S => {
                let name: &[u8] = if key == KEY_WIN { b"Win" } else { b"Win+S" };
                if self.search_open {
                    self.search_open = false;
                    self.log_shortcut(name, b"search closed");
                } else {
                    self.open_search();
                    self.log_shortcut(name, b"search");
                }
            }
            KEY_WIN_V => {
                self.menu_open = None;
                self.search_open = false;
                self.clip_open = !self.clip_open;
                self.clip_at = 0;
                self.clip_query_len = 0;
                if self.clip_open {
                    self.clip_refresh();
                }
                serial::write(b"shortcut: Win+V -> clipboard history ");
                serial::write(if self.clip_open { b"open, entries=" } else { b"closed, entries=" });
                serial::num(locked(procs::clipboard_history_count) as u64);
                serial::write(b"\n");
            }
            KEY_WIN_D => {
                self.menu_open = None;
                self.search_open = false;
                // This desktop only, like Win+M: the others keep
                // their windows exactly as they were left.
                let here = self.vdesk_current;
                let any_gui = (0..procs::PE_SLOTS).any(|slot| {
                    self.gui_here_slot(slot)
                        && locked(|| procs::gui_rect(slot)).is_some()
                });
                if self.windows.iter()
                    .any(|w| w.open && w.desktop == here)
                    || any_gui
                {
                    let mut saved = [false; APPS];
                    for (i, w) in self.windows.iter_mut().enumerate() {
                        if w.desktop != here {
                            continue;
                        }
                        saved[i] = w.open;
                        if w.open {
                            w.minimized = true;
                        }
                        w.open = false;
                    }
                    self.show_desktop_saved[here as usize] = Some(saved);
                    // A program that refuses (a modal question,
                    // no minimise box) stays, and is not claimed
                    // hidden.
                    for slot in 0..procs::PE_SLOTS {
                        self.show_desktop_gui[here as usize][slot] =
                            self.gui_here_slot(slot)
                                && locked(|| procs::gui_rect(slot)).is_some()
                                && locked(|| procs::gui_minimize(slot));
                    }
                    if let Some(slot) = self.gui_focus {
                        if self.show_desktop_gui[here as usize][slot] {
                            // The other program, if it refused
                            // and is still showing, keeps the
                            // keyboard.
                            let other = 1 - slot;
                            self.gui_focus = (self.gui_here_slot(other)
                                && locked(|| procs::gui_generation(other))
                                    .is_some())
                                .then_some(other);
                        }
                    }
                    self.drag = None;
                    self.log_shortcut(b"Win+D", b"desktop, every window hidden");
                } else if let Some(saved) =
                    self.show_desktop_saved[here as usize].take()
                {
                    for (w, open) in self.windows.iter_mut().zip(saved) {
                        if w.desktop != here {
                            continue;
                        }
                        w.open = open;
                        if open {
                            w.minimized = false;
                            w.minimized_by_win_m = false;
                        }
                    }
                    let hidden = core::mem::take(
                        &mut self.show_desktop_gui[here as usize]);
                    let mut restored = [false; procs::PE_SLOTS];
                    for slot in 0..procs::PE_SLOTS {
                        if hidden[slot] && self.gui_here_slot(slot) {
                            restored[slot] =
                                locked(|| procs::gui_restore(slot));
                        }
                    }
                    if let Some(slot) = self.gui_order.iter().rev().copied()
                        .find(|&slot| restored[slot])
                    {
                        self.raise_gui(slot);
                    }
                    self.log_shortcut(b"Win+D", b"the hidden windows back");
                } else {
                    self.log_shortcut(b"Win+D", b"nothing open, nothing hidden");
                }
            }
            KEY_WIN_TAB => {
                if self.task_open {
                    self.close_task_view(b"with Win+Tab");
                } else {
                    self.open_task_view();
                }
            }
            KEY_WIN_CTRL_D => self.create_vdesk(b"Win+Ctrl+D"),
            KEY_WIN_CTRL_LEFT => self.step_vdesk(b"Win+Ctrl+Left", false),
            KEY_WIN_CTRL_RIGHT => self.step_vdesk(b"Win+Ctrl+Right", true),
            KEY_WIN_CTRL_F4 => self.close_vdesk(b"Win+Ctrl+F4"),
            KEY_WIN_Z => {
                if self.snap_open && self.snap_mode == 1 {
                    self.close_snap(b"with Win+Z");
                } else {
                    self.open_snap_layouts_active();
                }
            }
            KEY_WIN_I => self.shortcut_focus(b"Win+I", SETTINGS),
            KEY_WIN_M => self.minimize_all(),
            KEY_WIN_SHIFT_M => self.restore_minimize_all(),
            KEY_WIN_LEFT | KEY_WIN_RIGHT | KEY_WIN_UP | KEY_WIN_DOWN
            | KEY_WIN_SHIFT_DOWN | KEY_WIN_SHIFT_UP => self.window_arrow(key),
            KEY_WIN_E => self.shortcut_focus(b"Win+E", FILES),
            KEY_CTRL_SHIFT_ESC => self.shortcut_focus(b"Ctrl+Shift+Esc", TASKS_APP),
            KEY_WIN_R => {
                self.shortcut_focus(b"Win+R", TERMINAL);
                self.input[..4].copy_from_slice(b"run ");
                self.input_len = 4;
                self.term_back = 0;
                serial::write(b"shortcut: Win+R typed 'run ' in the Terminal\n");
            }
            KEY_WIN_L => {
                if self.account.is_some() || self.account_invalid {
                    self.log_shortcut(b"Win+L", b"lock screen");
                    self.lock_screen(b"Win+L");
                } else {
                    // As the menu does: no account, so the page that
                    // makes one, not a lock anyone can walk past.
                    self.settings_page = 6;
                    self.shortcut_focus(b"Win+L", SETTINGS);
                    serial::write(b"shortcut: Win+L has no account to lock with\n");
                }
            }
            _ => {
                // Alt+F4.  A panel first, then the GUI EXE when it has
                // the keyboard (WM_CLOSE, the program decides), then
                // the front desktop window.
                if panel_open {
                    self.search_open = false;
                    self.clip_open = false;
                    self.snap_open = false;
                    self.menu_open = None;
                    self.log_shortcut(b"Alt+F4", b"panel closed");
                } else if let Some(slot) = self.focused_gui() {
                    locked(|| procs::gui_close(slot));
                    let mut prog = [0u8; 64];
                    let plen = Self::gui_log_name(slot, &mut prog);
                    let mut line = [0u8; 96];
                    let mut ln = 0;
                    append_bytes(&mut line, &mut ln, b"WM_CLOSE to ");
                    append_bytes(&mut line, &mut ln, &prog[..plen]);
                    self.log_shortcut(b"Alt+F4", &line[..ln]);
                } else if let Some(app) = self.front() {
                    self.windows[app].open = false;
                    self.windows[app].minimized = false;
                    self.windows[app].minimized_by_win_m = false;
                    self.drag = None;
                    serial::write(b"shortcut: Alt+F4 closed ");
                    serial::write(app_title(app).0.as_bytes());
                    serial::write(b"\n");
                } else {
                    self.log_shortcut(b"Alt+F4", b"nothing open");
                }
            }
        }
        true
    }

    /// Save the frame that was just presented, when PrintScreen or
    /// Win+Shift+S asked for it.  The caller draws and presents
    /// first, so the picture is the screen the user saw, cursor and
    /// all, and the toast about it belongs to the next frame.  True
    /// when a screenshot ran and the desktop should repaint at once.
    pub fn take_screenshot(&mut self, c: &Canvas) -> bool {
        let Some(via) = self.screenshot_pending.take() else {
            return false;
        };
        if self.locked_screen {
            return false; // locked input never queues one; belt and braces
        }
        let (sw, sh) = (c.width.max(0), c.height.max(0));
        // The canvas contract: width*height 0x00RRGGBB pixels.
        let pixels = unsafe {
            core::slice::from_raw_parts(c.pixels, (sw as usize) * (sh as usize))
        };
        let (x, y, w, h) = match self.screenshot_region.take() {
            Some((x, y, w, h)) => (x.clamp(0, sw), y.clamp(0, sh),
                w.clamp(0, sw - x.clamp(0, sw)), h.clamp(0, sh - y.clamp(0, sh))),
            None => (0, 0, sw, sh),
        };
        let (w, h) = (w as u32, h as u32);
        match disk(|| storage::write_screenshot(w, h, x as u32, y as u32, sw as u32, pixels)) {
            Ok((name, total)) => {
                // The file, and the same picture on the system
                // clipboard: paste it into a program without
                // opening the BMP first.  A frame wider or taller
                // than the clipboard's picture bound still saves,
                // and says so instead of pretending it copied.
                let copied = locked(|| {
                    procs::clipboard_image_from_desktop(
                        pixels, sw as usize, x as usize, y as usize,
                        w as usize, h as usize,
                    )
                });
                serial::write(b"screenshot: ");
                serial::write(via);
                serial::write(b" saved ");
                serial::write(&name);
                serial::write(b" ");
                serial::num(w as u64);
                serial::write(b"x");
                serial::num(h as u64);
                serial::write(b" ");
                serial::num(total as u64);
                serial::write(b" bytes on FLOWDATA, clipboard ");
                serial::write(if copied { b"copied\n" } else { b"refused, too big\n" });
                let mut line = [0u8; 96];
                let mut n = 0;
                let head: &[u8] = if copied {
                    b"Screenshot saved + copied: "
                } else {
                    b"Screenshot saved: "
                };
                for part in [head, &name] {
                    line[n..n + part.len()].copy_from_slice(part);
                    n += part.len();
                }
                self.refresh_files();
                self.notify(1, &line[..n]);
            }
            Err(why) => {
                serial::write(b"screenshot: ");
                serial::write(via);
                serial::write(b" refused: ");
                serial::write(why.as_bytes());
                serial::write(b"\n");
                self.notify(2, why.as_bytes());
            }
        }
        true
    }

    /// Account setup/change must not be captured either, even though
    /// its password fields are masked. The lock also clears all prior
    /// unsaved frames immediately; no partial private recording escapes.
    fn screen_record_forbidden(&self) -> bool {
        let settings = self.windows[SETTINGS];
        self.locked_screen
            || (self.settings_page == 6 && settings.open && !settings.minimized
                && settings.desktop == self.vdesk_current)
            || gpu::program_owns_scanout()
    }

    fn record_command(&mut self, arg: &[u8]) {
        if arg.eq_ignore_ascii_case(b"status") {
            let mut b = Buf::new();
            b.s(if self.record_active { "record: active, captured " } else { "record: idle, captured " })
                .n(self.record_frames as u64).s("/").n(self.record_limit as u64).s(" frames");
            self.push_line(b.as_str().as_bytes());
        } else if arg.eq_ignore_ascii_case(b"cancel") {
            if self.record_active {
                self.cancel_screen_record(b"user cancelled");
            } else {
                self.push_line(b"record: idle");
            }
        } else if arg.eq_ignore_ascii_case(b"stop") {
            if self.record_active {
                if self.screen_record_forbidden() {
                    self.cancel_screen_record(b"protected or unavailable screen");
                } else {
                    self.finish_screen_record();
                }
            } else {
                self.push_line(b"record: idle");
            }
        } else if arg.is_empty() || arg.eq_ignore_ascii_case(b"start") || arg.eq_ignore_ascii_case(b"long") {
            if self.record_active {
                self.push_line(b"record: already active; record stop or record cancel");
            } else if self.screen_record_forbidden() {
                self.push_line(b"record refused: locked, account settings or exclusive scanout");
            } else if !disk(storage::writable) {
                self.push_line(b"record refused: FLOWDATA is not writable");
            } else {
                let now = TICKS.load(Ordering::SeqCst);
                self.record_active = true;
                self.record_started_tick = now;
                self.record_next_tick = now;
                self.record_frames = 0;
                let long = arg.eq_ignore_ascii_case(b"long");
                self.record_limit = if long { screen_record::MAX_FRAMES } else { screen_record::QUICK_FRAMES };
                if long {
                    self.push_line(b"Recording desktop only, silent AVI; up to 40 frames (20s)");
                    self.notify(0, b"Recording: silent 320x200 AVI, up to 20s playback");
                } else {
                    self.push_line(b"Recording desktop only, silent AVI; up to 10 frames (5s)");
                    self.notify(0, b"Recording: silent 320x200 AVI, up to 5s playback");
                }
                serial::write(b"record: started desktop-only video, nominal 2 fps, frame limit=");
                serial::num(self.record_limit as u64);
                serial::write(b"\n");
            }
        } else {
            self.push_line(b"usage: record [start|long|stop|cancel|status]");
        }
    }

    fn cancel_screen_record(&mut self, why: &[u8]) {
        if !self.record_active {
            return;
        }
        self.record_active = false;
        self.record_frames = 0;
        unsafe { (&mut *ptr::addr_of_mut!(RECORD_BUFFER)).fill(0) };
        let mut line = [0u8; 96];
        let mut n = 0;
        append_bytes(&mut line, &mut n, b"record: discarded, ");
        append_bytes(&mut line, &mut n, why);
        serial::write(&line[..n]);
        serial::write(b"\n");
        self.push_line(&line[..n]);
    }

    fn finish_screen_record(&mut self) {
        self.record_active = false;
        let frames = core::mem::take(&mut self.record_frames);
        // One desktop task owns this static. The disk door copies bytes
        // synchronously and never modifies the buffer; no other caller
        // can interleave or retain a reference after the write.
        let buffer = unsafe { &mut *ptr::addr_of_mut!(RECORD_BUFFER) };
        let result = screen_record::finish(buffer, frames).ok_or("record: no valid frames")
            .and_then(|length| {
                disk(|| storage::write_recording(&buffer[..length]).map(|name| (name, length)))
            });
        buffer.fill(0);
        match result {
            Ok((name, length)) => {
                serial::write(b"record: saved ");
                serial::write(&name);
                serial::write(b" frames=");
                serial::num(frames as u64);
                serial::write(b" bytes=");
                serial::num(length as u64);
                serial::write(b"\n");
                let mut line = [0u8; 96];
                let mut n = 0;
                append_bytes(&mut line, &mut n, b"Saved silent AVI: ");
                append_bytes(&mut line, &mut n, &name);
                append_bytes(&mut line, &mut n, b" (");
                append_num(&mut line, &mut n, frames as u64);
                append_bytes(&mut line, &mut n, b" frames)");
                self.push_line(&line[..n]);
                self.refresh_files();
                self.notify(1, &line[..n]);
            }
            Err(why) => {
                self.push_line(why.as_bytes());
                self.notify(2, why.as_bytes());
                serial::write(b"record: save refused: ");
                serial::write(why.as_bytes());
                serial::write(b"\n");
            }
        }
    }

    /// Requests repaint on the native main loop even if nothing
    /// moved. Slow drawing may miss nominal 2-fps intervals; do not
    /// fabricate frames, and stop after twice the requested playback duration.
    pub fn screen_record_due(&mut self) -> bool {
        if !self.record_active {
            return false;
        }
        if self.screen_record_forbidden() {
            self.cancel_screen_record(b"protected or unavailable screen");
            return true;
        }
        let now = TICKS.load(Ordering::SeqCst);
        if now.wrapping_sub(self.record_started_tick) >= screen_record::SAMPLE_TICKS * self.record_limit as u64 * 2 {
            self.finish_screen_record();
            return true;
        }
        now >= self.record_next_tick
    }

    /// Called immediately after the frame is presented, never from a
    /// host screenshot or synthetic mock desktop. At most one sample
    /// per interval and only while the native canvas owns the display.
    pub fn take_screen_record_frame(&mut self, canvas: &Canvas) -> bool {
        if !self.record_active {
            return false;
        }
        if self.screen_record_forbidden() {
            self.cancel_screen_record(b"protected or unavailable screen");
            return true;
        }
        let now = TICKS.load(Ordering::SeqCst);
        if now < self.record_next_tick {
            return false;
        }
        let (w, h) = (canvas.width.max(0) as usize, canvas.height.max(0) as usize);
        if w == 0 || h == 0 || w > 8192 || h > 8192 {
            self.cancel_screen_record(b"screen geometry refused");
            return true;
        }
        let pixels = unsafe { core::slice::from_raw_parts(canvas.pixels, w * h) };
        let buffer = unsafe { &mut *ptr::addr_of_mut!(RECORD_BUFFER) };
        if !screen_record::capture(buffer, self.record_frames, w, h, pixels) {
            self.cancel_screen_record(b"frame geometry or buffer refused");
            return true;
        }
        self.record_frames += 1;
        self.record_next_tick = now.saturating_add(screen_record::SAMPLE_TICKS);
        serial::write(b"record: captured presented frame ");
        serial::num(self.record_frames as u64);
        serial::write(b"\n");
        if self.record_frames == self.record_limit {
            self.finish_screen_record();
            return true;
        }
        false
    }

    fn clip_rect(&self) -> (i32, i32, i32, i32) {
        let n = self.clip_match_count.max(1);
        (self.width - 444, 52, 420, 122 + n as i32 * 54)
    }

    /// Does one history entry answer the search?  Text is
    /// searched whole, file entries by every path they hold,
    /// pictures by their kind words and size, and any entry
    /// by pinned; Arabic words match as typed.  The query is
    /// never logged: it is the user's own copied words.
    fn clip_entry_matches(&self, i: usize) -> bool {
        let query = &self.clip_query[..self.clip_query_len];
        if query.is_empty() {
            return true;
        }
        if locked(|| procs::clipboard_history_pinned(i))
            && (contains_ignore_case(b"pinned", query)
                || contains_ignore_case("مثبت".as_bytes(), query)
                || contains_ignore_case("مثبّت".as_bytes(), query))
        {
            return true;
        }
        match locked(|| procs::clipboard_history_kind(i)) {
            procs::CLIPBOARD_HISTORY_IMAGE => {
                let Some((w, h)) =
                    locked(|| procs::clipboard_history_image(i))
                else {
                    return false;
                };
                let mut size = Buf::new();
                size.n(w as u64).s("x").n(h as u64);
                contains_ignore_case(b"picture", query)
                    || contains_ignore_case(b"image", query)
                    || contains_ignore_case("صورة".as_bytes(), query)
                    || contains_ignore_case(size.as_str().as_bytes(), query)
            }
            procs::CLIPBOARD_HISTORY_FILES => {
                let (paths, lens, count, cut) =
                    locked(|| procs::clipboard_history_files(i));
                let words: &[&[u8]] = if cut {
                    &[b"files", b"cut", "ملفات".as_bytes(), "قص".as_bytes()]
                } else {
                    &[b"files", b"copy", "ملفات".as_bytes(), "نسخ".as_bytes()]
                };
                words.iter().any(|w| contains_ignore_case(w, query))
                    || (0..count).any(|j| {
                        contains_ignore_case(&paths[j][..lens[j]], query)
                    })
            }
            _ => {
                let mut bytes = [0u8; 8192];
                let whole =
                    locked(|| procs::clipboard_history_read(i, &mut bytes));
                contains_ignore_case(&bytes[..whole.min(bytes.len())], query)
            }
        }
    }

    /// Rebuild the rows the search shows and keep the chosen
    /// row inside them.  Runs when the panel opens, the query
    /// changes or a row is forgotten -- never per frame, so
    /// typing stays one small scan of eight entries.
    fn clip_refresh(&mut self) {
        let count = locked(procs::clipboard_history_count);
        self.clip_match_count = 0;
        for i in 0..count {
            if self.clip_entry_matches(i) {
                self.clip_matches[self.clip_match_count] = i;
                self.clip_match_count += 1;
            }
        }
        if self.clip_at >= self.clip_match_count {
            self.clip_at = self.clip_match_count.saturating_sub(1);
        }
        serial::write(b"desktop: clipboard history search matches=");
        serial::num(self.clip_match_count as u64);
        serial::write(b" of ");
        serial::num(count as u64);
        serial::write(b"\n");
    }

    fn clip_key(&mut self, key: u8) {
        let count = self.clip_match_count;
        match key {
            27 if self.clip_query_len > 0 => {
                self.clip_query_len = 0;
                self.clip_at = 0;
                self.clip_refresh();
            }
            27 => {
                self.clip_open = false;
                serial::write(b"desktop: clipboard history closed with Esc\n");
            }
            0x81 if count > 0 => {
                self.clip_at = self.clip_at.saturating_sub(1);
            }
            0x82 if count > 0 => {
                self.clip_at = (self.clip_at + 1).min(count - 1);
            }
            8 if self.clip_query_len > 0 => {
                self.clip_query_len = prev_boundary(
                    &self.clip_query[..self.clip_query_len],
                    self.clip_query_len,
                );
                self.clip_at = 0;
                self.clip_refresh();
            }
            127 if count > 0 => {
                let at = self.clip_matches[self.clip_at];
                if locked(|| procs::clipboard_history_remove(at)) {
                    serial::write(b"desktop: clipboard history entry forgotten, entries=");
                    serial::num(locked(procs::clipboard_history_count) as u64);
                    serial::write(b"\n");
                    self.clip_refresh();
                }
            }
            // Ctrl+P pins: plain letters type into the search,
            // so a search for "poster" cannot pin by accident.
            16 if count > 0 => {
                let at = self.clip_matches[self.clip_at];
                self.clip_toggle_pin(at);
            }
            10 if count > 0 => self.clip_choose(),
            0x20..=0x7e => {
                let (bytes, n) = typed_key(self.kb_arabic, key);
                if self.clip_query_len + n <= self.clip_query.len() {
                    self.clip_query
                        [self.clip_query_len..self.clip_query_len + n]
                        .copy_from_slice(&bytes[..n]);
                    self.clip_query_len += n;
                    self.clip_at = 0;
                    self.clip_refresh();
                }
            }
            _ => {}
        }
    }

    fn clip_toggle_pin(&mut self, at: usize) {
        if let Some(pinned) = locked(|| procs::clipboard_history_toggle_pin(at)) {
            serial::write(b"desktop: clipboard history entry=");
            serial::num(at as u64);
            serial::write(if pinned { b" pinned=1\n" } else { b" pinned=0\n" });
        }
    }

    /// Enter or a click on a history row: the entry goes back on
    /// the clipboard and pastes where the keyboard already was --
    /// text into the running program or Flow's editor, files
    /// into the focused Files folder or a program that takes
    /// them, a picture to the program as WM_PASTE -- else it
    /// simply waits on the clipboard and says so.
    fn clip_choose(&mut self) {
        let Some(&at) = self.clip_matches.get(self.clip_at) else {
            return;
        };
        if self.clip_at >= self.clip_match_count {
            return;
        }
        self.clip_open = false;
        let Some(kind) = locked(|| procs::clipboard_history_restore(at))
        else {
            return;
        };
        if kind == procs::CLIPBOARD_HISTORY_IMAGE {
            let (w, h) = locked(|| procs::clipboard_history_image(0))
                .unwrap_or((0, 0));
            serial::write(b"desktop: clipboard history pasted entry=");
            serial::num(at as u64);
            serial::write(b" picture=");
            serial::num(w as u64);
            serial::write(b"x");
            serial::num(h as u64);
            serial::write(b"\n");
            if let Some(slot) = self.focused_gui().filter(|&slot| {
                locked(|| procs::gui_paste_message(slot))
            }) {
                let _ = slot;
                self.key_was_gui = true;
            } else {
                self.notify(1,
                    b"Clipboard picture ready - paste in a picture program");
            }
            return;
        }
        if kind == procs::CLIPBOARD_HISTORY_FILES {
            let (_, _, count, cut) =
                locked(|| procs::clipboard_history_files(0));
            serial::write(b"desktop: clipboard history pasted entry=");
            serial::num(at as u64);
            serial::write(b" files=");
            serial::num(count as u64);
            serial::write(if cut { b" cut\n" } else { b" copy\n" });
            if let Some(slot) = self.focused_gui() {
                locked(|| procs::gui_key(slot, 22, 0)); // Ctrl+V in the program
                self.key_was_gui = true;
            } else if self.front() == Some(FILES) {
                self.fx_paste();
            } else {
                self.notify(1,
                    b"Clipboard files ready - paste in Files or a program");
            }
            return;
        }
        let len = locked(procs::clipboard_len).unwrap_or(0);
        serial::write(b"desktop: clipboard history pasted entry=");
        serial::num(at as u64);
        serial::write(b" bytes=");
        serial::num(len as u64);
        serial::write(b"\n");
        if let Some(slot) = self.focused_gui() {
            locked(|| procs::gui_key(slot, 22, 0)); // Ctrl+V in the program
            self.key_was_gui = true;
        } else if self.front() == Some(EDITOR) && !self.ed_blocked {
            self.editor_paste();
        } else {
            self.notify(1, b"Clipboard text ready - Ctrl+V pastes it");
        }
    }

    fn key(&mut self, key: u8) {
        self.key_was_gui = false;
        if self.snip_active {
            if key == 27 {
                self.snip_active = false;
                self.snip_start = None;
                serial::write(b"snip: cancelled with Esc, nothing saved\n");
            }
            return; // the snip owns the keyboard until it ends
        }
        if key == 27 && locked(|| procs::drag_is_active()) {
            // Escape is the drag's, as on Windows: the source
            // decides, and a Files drag ends here.
            if locked(|| procs::drag_source()) < 0 {
                locked(|| procs::drag_files_cancel());
                self.fx_drag = None;
                self.files_status = "Drop cancelled; nothing changed.";
            } else {
                locked(|| procs::drag_desktop_escape());
            }
            return;
        }
        if key == 27 && gpu::reclaim_scanout() {
            // A program frame was the whole screen; Escape is the
            // way back, and the key goes no further than that.
            return;
        }
        if self.snap_open
            && !matches!(
                key,
                KEY_ALT_TAB
                    | KEY_ALT_SHIFT_TAB
                    | KEY_WIN
                    | KEY_WIN_D
                    | KEY_WIN_E
                    | KEY_WIN_L
                    | KEY_WIN_R
                    | KEY_WIN_S
                    | KEY_CTRL_SHIFT_ESC
                    | KEY_ALT_F4
                    | KEY_PRINT_SCREEN
                    | KEY_WIN_SHIFT_S
                    | KEY_WIN_V
                    | KEY_WIN_I
                    | KEY_WIN_M
                    | KEY_WIN_SHIFT_M
                    | KEY_WIN_LEFT
                    | KEY_WIN_RIGHT
                    | KEY_WIN_UP
                    | KEY_WIN_DOWN
                    | KEY_WIN_SHIFT_DOWN
                    | KEY_WIN_SHIFT_UP
                    | KEY_WIN_TAB
                    | KEY_WIN_CTRL_D
                    | KEY_WIN_CTRL_LEFT
                    | KEY_WIN_CTRL_RIGHT
                    | KEY_WIN_CTRL_F4
                    | KEY_WIN_Z
            )
        {
            // Snap Assist/Layouts own the keyboard: navigation
            // chooses, Esc cancels, nothing is typed behind it.
            self.snap_key(key);
            return;
        }
        if self.task_open
            && !matches!(
                key,
                KEY_ALT_TAB
                    | KEY_ALT_SHIFT_TAB
                    | KEY_WIN
                    | KEY_WIN_D
                    | KEY_WIN_E
                    | KEY_WIN_L
                    | KEY_WIN_R
                    | KEY_WIN_S
                    | KEY_CTRL_SHIFT_ESC
                    | KEY_ALT_F4
                    | KEY_PRINT_SCREEN
                    | KEY_WIN_SHIFT_S
                    | KEY_WIN_V
                    | KEY_WIN_I
                    | KEY_WIN_M
                    | KEY_WIN_SHIFT_M
                    | KEY_WIN_LEFT
                    | KEY_WIN_RIGHT
                    | KEY_WIN_UP
                    | KEY_WIN_DOWN
                    | KEY_WIN_SHIFT_DOWN
                    | KEY_WIN_SHIFT_UP
                    | KEY_WIN_TAB
                    | KEY_WIN_CTRL_D
                    | KEY_WIN_CTRL_LEFT
                    | KEY_WIN_CTRL_RIGHT
                    | KEY_WIN_CTRL_F4
                    | KEY_WIN_Z
            )
        {
            // Task View owns the keyboard: navigation chooses,
            // everything else is swallowed rather than typed into
            // the window behind it.
            self.task_key(key);
            return;
        }
        if self.video_full && key == 27 {
            self.video_full = false;
            serial::write(b"video: fullscreen off\n");
            return;
        }
        if self.shortcut(key) {
            return;
        }
        if key == 0xf2 {
            // The keyboard layout only, by design: the interface
            // language lives in Settings and never flips from here.
            self.set_keyboard(!self.kb_arabic, b"F2");
            return;
        }
        // Ctrl+arrow/Space and Shift+Page are a program window's
        // multi-selection keys; everywhere else they are the plain
        // key they always were here.
        let key = if self.gui_focus.is_some() && !self.clip_open && !self.search_open
            && self.menu_open.is_none() {
            key
        } else {
            match key {
                KEY_CTRL_UP => 0x81, KEY_CTRL_DOWN => 0x82,
                KEY_CTRL_HOME => 0x85, KEY_CTRL_END => 0x86,
                KEY_CTRL_SPACE => b' ',
                KEY_SHIFT_PAGE_UP => KEY_PAGE_UP,
                KEY_SHIFT_PAGE_DOWN => KEY_PAGE_DOWN,
                k => k,
            }
        };
        if self.clip_open {
            return self.clip_key(key);
        }
        if self.search_open {
            return self.search_key(key);
        }
        if self.menu_open.is_some() {
            if key == 27 {
                self.menu_open = None;
            }
            return;
        }
        // Generation, not a snapshot: asking whether a program is
        // up used to copy every control's text on every keystroke.
        if let Some(slot) = self.focused_gui() {
            // The layout in force decides, as in the editor: an
            // Arabic layout types Arabic into a Unicode program.
            let typed = if self.kb_arabic {
                arabic::keyboard(key)
                    .map(|(a, b)| a as u32 | (b as u32) << 16)
                    .unwrap_or(0)
            } else { 0 };
            locked(|| procs::gui_key(slot, key, typed));
            self.key_was_gui = true;
            return;
        }
        match self.front() {
            Some(EDITOR) => return self.editor_key(key),
            Some(CALC) => {
                return self.calc_press(match key {
                    b'x' | b'X' => b'*',
                    b'c' => b'C',
                    k => k,
                })
            }
            Some(BROWSER) => return self.browser_key(key),
            Some(FILES) => return self.files_key(key),
            Some(PHOTOS) => return self.photos_key(key),
            Some(MUSIC) => return self.music_key(key),
            Some(VIDEO) => return self.video_key(key),
            Some(CALENDAR) => return self.calendar_key(key),
            Some(SETTINGS) if self.settings_page == 6 => return self.account_key(key),
            Some(TERMINAL) => {}
            _ => return,
        }
        match key {
            8 => self.input_len = self.input_len.saturating_sub(1),
            27 => self.input_len = 0,
            10 => {
                let mut line = [0u8; 140];
                line[..7].copy_from_slice(b"flow:/ ");
                line[7..7 + self.input_len].copy_from_slice(&self.input[..self.input_len]);
                self.push_line(&line[..7 + self.input_len]);
                let input = self.input;
                let len = self.input_len;
                self.input_len = 0;
                self.command(&input[..len]);
            }
            0x81 => self.scroll_app(TERMINAL, -1),
            0x82 => self.scroll_app(TERMINAL, 1),
            KEY_PAGE_UP | KEY_PAGE_DOWN => {
                let page = self.terminal_visible().saturating_sub(1).max(1) as i32;
                self.scroll_app(TERMINAL, if key == KEY_PAGE_UP { -page } else { page });
            }
            0x20..=0x7e if self.input_len < self.input.len() => {
                self.term_back = 0;
                self.input[self.input_len] = key;
                self.input_len += 1;
            }
            _ => {}
        }
    }

    // ---- pointer ---------------------------------------------------------------

    fn dock_rect(&self) -> (i32, i32, i32, i32) {
        let w = 15 * 68 + 28;
        ((self.width - w) / 2, self.height - 96, w, 82)
    }

    /// The keyboard-layout pill: EN / عربي is what the keys type,
    /// never the interface language.  the author asked for the old
    /// one back (2026-12-13): centred in the bar, exactly as it
    /// was before the notch -- which he then asked to remove.
    fn language_pill(&self) -> (i32, i32, i32, i32) {
        ((self.width - 104) / 2, 5, 104, 25)
    }

    /// That old pill, shared by the desktop and the lock screen:
    /// one dark pill, the layout the keys are in in white, the
    /// other muted -- no lit blue half.
    fn draw_language_pill(&self, c: &Canvas, py: i32) {
        let (px, _, pw, ph) = self.language_pill();
        c.rounded_rect(px, py, pw, ph, 12, Color::hex(0x04102a), 175);
        c.rounded_stroke(px, py, pw, ph, 12, WHITE, 84);
        draw_text(
            c,
            Style::SmallBold,
            px + 14,
            py + 5,
            "EN",
            if self.kb_arabic { MUTED } else { WHITE },
            false,
        );
        let ar_w = text_width(Style::SmallBold, "عربي", true);
        draw_text(
            c,
            Style::SmallBold,
            px + pw - 13 - ar_w,
            py + 4,
            "عربي",
            if self.kb_arabic { WHITE } else { MUTED },
            true,
        );
    }

    fn click(&mut self, x: i32, y: i32) {
        if self.snap_open {
            // The maximise button itself still maximises or
            // restores, even with its layouts open over it.
            if self.snap_mode == 1 {
                if let Some((bx, by, bw, bh)) =
                    self.snap_source_button(self.snap_source) {
                    if inside(x, y, bx, by, bw, bh) {
                        let source = self.snap_source;
                        self.close_snap(b"by the maximise button");
                        if let Some(slot) = Self::gui_slot_of_item(source) {
                            locked(|| procs::gui_toggle_zoom(slot));
                            self.raise_gui(slot);
                        } else {
                            self.gui_focus = None;
                            self.focus(source as usize);
                            self.toggle_zoom(source as usize);
                        }
                        return;
                    }
                }
            }
            let count = self.snap_count();
            for at in 0..count {
                let (cx, cy, cw, ch) = self.snap_card_rect(at);
                if inside(x, y, cx, cy, cw, ch) {
                    self.snap_at = at;
                    self.choose_snap(at);
                    return;
                }
            }
            self.close_snap(b"by click");
            return;
        }
        if self.task_open {
            let (_, count) = self.task_items();
            // The desktop strip first: a desktop moves to it, the
            // + creates one and moves to it, both closing the
            // panel like choosing a card does.
            for at in 0..self.task_strip_items() {
                let (cx, cy, cw, ch) = self.task_strip_rect(count, at);
                if inside(x, y, cx, cy, cw, ch) {
                    if at < self.vdesk_count as usize {
                        self.task_open = false;
                        if at as u8 == self.vdesk_current {
                            self.log_vdesk(
                                b"Win+Tab", b"stayed on");
                        } else {
                            self.switch_vdesk(at as u8);
                            self.log_vdesk(
                                b"Win+Tab", b"moved to");
                        }
                    } else {
                        self.task_open = false;
                        self.create_vdesk(b"Win+Tab +");
                    }
                    return;
                }
            }
            for at in 0..count {
                let (cx, cy, cw, ch) = self.task_card_rect(count, at);
                if inside(x, y, cx, cy, cw, ch) {
                    self.choose_task(at);
                    return;
                }
            }
            self.close_task_view(b"by click");
            return;
        }
        for slot in self.gui_slots_front().into_iter().flatten() {
            if locked(|| procs::gui_context_active(slot)) {
                // That program's context menu owns this click
                // whole: a row chooses, anywhere else only
                // dismisses it.
                locked(|| procs::gui_context_click(slot, x, y));
                return;
            }
        }
        if self.clip_open {
            let (rx, ry, rw, rh) = self.clip_rect();
            if inside(x, y, rx, ry, rw, rh) {
                if y >= ry + 116 {
                    let row = ((y - ry - 116) / 54) as usize;
                    if row < self.clip_match_count {
                        self.clip_at = row;
                        // The pin chip at the row's right end
                        // toggles the pin and keeps the panel
                        // open; the rest of the row pastes.
                        if x >= rx + rw - 62 {
                            let at = self.clip_matches[row];
                            self.clip_toggle_pin(at);
                        } else {
                            self.clip_choose();
                        }
                    }
                }
                // The title and search box keep the panel open.
            } else {
                self.clip_open = false;
                serial::write(b"desktop: clipboard history closed by click\n");
            }
            return;
        }
        if self.search_open {
            let (rx, ry, rw, rh) = self.search_rect();
            if inside(x, y, rx, ry, rw, rh) {
                let mut results = [(0, 0); 14];
                let n = self.search_results(&mut results);
                if y >= ry + 116 {
                    let i = ((y - ry - 116) / 42) as usize;
                    if i < n {
                        let (kind, index) = results[i];
                        self.activate_search(kind, index);
                    }
                }
            } else {
                self.search_open = false;
            }
            return;
        }
        if self.video_full {
            self.video_click(x, y, true);
            return;
        }
        if self.toast_visible() && inside(x, y, self.width - 384, 44, 360, 76) {
            self.toast_until = 0;
            serial::write(b"desktop: toast dismissed\n");
            return;
        }
        if y < 35 {
            let (px, py, pw, ph) = self.language_pill();
            if inside(x, y, px, py, pw, ph) {
                self.menu_open = None;
                self.set_keyboard(!self.kb_arabic, b"menu-pill");
                return;
            }
            for menu in 0..4u8 {
                let (rx, ry, rw, rh) = Self::menu_rect(menu);
                if inside(x, y, rx, ry, rw, rh) {
                    if menu == 3 {
                        self.open_search();
                    } else {
                        self.menu_open = if self.menu_open == Some(menu) {
                            None
                        } else {
                            Some(menu)
                        };
                    }
                    return;
                }
            }
            self.menu_open = None;
            return;
        }
        if let Some(menu) = self.menu_open {
            self.menu_open = None;
            let (rx, _, _, _) = Self::menu_rect(menu);
            let items = Self::menu_items(menu);
            if inside(x, y, rx, 38, 250, 12 + items.len() as i32 * 36) && y >= 44 {
                let i = ((y - 44) / 36) as usize;
                if i < items.len() {
                    self.menu_action(menu, i);
                }
            }
            return; // a click elsewhere only closes the menu
        }
        let (dx, dy, dw, dh) = self.dock_rect();
        if inside(x, y, dx, dy, dw, dh) {
            let index = ((x - dx - 14) / 68).clamp(0, 14) as usize;
            if index < APPS {
                self.focus(index);
            } else if (0..procs::PE_SLOTS).any(|slot| {
                procs::STATES[procs::pe_process(slot)]
                    .load(Ordering::SeqCst) == 1
            }) {
                // The running programs' own icon: the most
                // recent one with a window, or the other one
                // when the focused program is already in front
                // -- so the icon switches between the two.  To
                // its desktop first if it lives on another one,
                // then out of the Dock, or simply given the
                // keyboard again.
                let with_window = |slot: usize| {
                    locked(|| procs::gui_dock(slot)).is_some()
                };
                let chosen = self.gui_order.iter().rev().copied()
                    .filter(|&slot| with_window(slot))
                    .find(|&slot| Some(slot) != self.gui_focus)
                    .or_else(|| {
                        self.gui_order.iter().rev().copied()
                            .find(|&slot| with_window(slot))
                    });
                match chosen {
                    Some(slot) => {
                        if !self.gui_here_slot(slot) {
                            let from = self.vdesk_current;
                            self.switch_vdesk(self.gui_desktop[slot]);
                            locked(|| {
                            serial::write(b"desktop: moved from virtual desktop ");
                            serial::num(from as u64 + 1);
                            serial::write(b" to ");
                            serial::num(self.vdesk_current as u64 + 1);
                            serial::write(b" of ");
                            serial::num(self.vdesk_count as u64);
                            serial::write(b" for the running program\n");
                            });
                        }
                        if locked(|| procs::gui_restore(slot)) {
                            self.raise_gui(slot);
                        }
                        let mut prog = [0u8; 64];
                        let plen = Self::gui_log_name(slot, &mut prog);
                        locked(|| {
                        serial::write(b"desktop: Dock icon, ");
                        serial::write(&prog[..plen]);
                        serial::write(b" in front\n");
                        });
                    }
                    None => {
                        // Console programs only: their output
                        // lives in the Terminal.
                        self.focus(TERMINAL);
                        serial::write(b"desktop: Dock icon, console program output in the Terminal\n");
                    }
                }
            } else {
                self.launch_exe();
            }
            return;
        }
        for slot in self.gui_slots_front().into_iter().flatten() {
            if let Some(g) = locked(|| procs::gui_snapshot(slot)) {
            if inside(x, y, g.x, g.y, g.w, g.h) {
                self.raise_gui(slot);
                self.gui_press_slot = Some(slot);
                if g.message_box.is_some() || g.dialog.is_some() || g.color.is_some() || g.font.is_some() {
                    // Modal: no close, no drag; only the box itself.
                    if y >= g.y + TITLE_H {
                        locked(|| procs::gui_click(slot, x - g.x, y - g.y - TITLE_H, self.click_modifiers));
                    }
                } else if g.sizable && !g.zoomed && {
                    let edge = WIN32_RESIZE_EDGE as i32;
                    let edges = (x < g.x + edge) as u8
                        | ((x >= g.x + g.w - edge) as u8) << 1
                        | ((y < g.y + edge) as u8) << 2
                        | ((y >= g.y + g.h - edge) as u8) << 3;
                    if edges != 0 {
                        self.gui_resize = Some((slot, edges, x, y, g.x, g.y, g.w, g.h));
                    }
                    edges != 0
                } {
                    // The frame's own eight pixels, every edge and
                    // corner, before the title or the client sees it.
                } else if y < g.y + TITLE_H {
                    if inside(x, y, g.x + 14, g.y + 13, 22, 22) {
                        locked(|| procs::gui_close(slot)); // WM_CLOSE, not a local hide
                    } else if g.minimizable && inside(x, y, g.x + 40, g.y + 13, 22, 22) {
                        if locked(|| procs::gui_minimize(slot)) {
                            // The other program, if showing here,
                            // takes the keyboard.
                            let other = 1 - slot;
                            self.gui_focus = (self.gui_here_slot(other)
                                && locked(|| procs::gui_generation(other))
                                    .is_some())
                                .then_some(other);
                            if let Some(other) = self.gui_focus {
                                self.gui_order = [slot, other];
                            }
                        }
                    } else if g.maximizable && inside(x, y, g.x + 66, g.y + 13, 22, 22) {
                        locked(|| procs::gui_toggle_zoom(slot));
                    } else if !g.zoomed {
                        self.gui_drag = Some((slot, x - g.x, y - g.y));
                    }
                } else {
                    locked(|| procs::gui_click(slot, x - g.x, y - g.y - TITLE_H, self.click_modifiers));
                }
                return;
            }
            }
        }
        self.gui_focus = None;
        self.gui_press_slot = None;
        let order = self.order;
        for app in order.iter().rev().copied() {
            let w = self.windows[app];
            if !w.open || w.desktop != self.vdesk_current
                || !inside(x, y, w.x, w.y, w.w, w.h) {
                continue;
            }
            self.focus(app);
            // Traffic lights: close, minimise (still open, in the
            // Dock and Win+Tab), zoom.
            if y < w.y + TITLE_H {
                if inside(x, y, w.x + 14, w.y + 13, 22, 22) {
                    self.windows[app].open = false;
                    self.windows[app].minimized = false;
                    self.windows[app].minimized_by_win_m = false;
                    return;
                }
                if inside(x, y, w.x + 40, w.y + 13, 22, 22) {
                    self.windows[app].open = false;
                    self.windows[app].minimized = true;
                    self.windows[app].minimized_by_win_m = false;
                    return;
                }
                if inside(x, y, w.x + 66, w.y + 13, 22, 22) {
                    self.toggle_zoom(app);
                    return;
                }
                // The browser's tabs live in this strip; its empty
                // stretch still drags the window, as every other
                // window's title does.
                if app == BROWSER
                    && ((0..self.br_tab_count).any(|at| {
                        let (tx, ty, tw, th) = self.browser_tab_rect(w, at);
                        inside(x, y, tx, ty, tw, th)
                    }) || {
                        let (px, py, pw, ph) = self.browser_plus_rect(w);
                        inside(x, y, px, py, pw, ph)
                    })
                {
                    self.content_click(app, x, y);
                    return;
                }
                self.drag = Some((app, x - w.x, y - w.y));
                return;
            }
            self.content_click(app, x, y);
            return;
        }
    }

    fn content_click(&mut self, app: usize, x: i32, y: i32) {
        let w = self.windows[app];
        match app {
            SYSTEM => {
                if inside(x, y, w.x + 28, w.y + w.h - 66, 210, 40) {
                    self.launch_exe();
                }
            }
            FILES => self.files_click(x, y),
            TERMINAL => {
                let visible = self.terminal_visible();
                let most = max_scroll(self.line_count, visible);
                let mut offset = most.saturating_sub(self.term_back);
                if scrollbar_click(
                    x,
                    y,
                    w.x + w.w - 30,
                    w.y + 110,
                    w.h - 138,
                    self.line_count,
                    visible,
                    &mut offset,
                ) {
                    self.term_back = most - offset;
                } else if inside(x, y, w.x + w.w - 196, w.y + 56, 168, 36) {
                    self.launch_exe();
                }
            }
            BROWSER => {
                if self.br_menu_open {
                    for at in 0..6 {
                        let (ix, iy, iw, ih) = Self::browser_menu_item(w, at);
                        if inside(x, y, ix, iy, iw, ih) {
                            // A dim row is a step this tab cannot take
                            // (nothing to reload, no cookies held); it
                            // does nothing rather than pretend.
                            let dim = (at == 1 && !self.browser_can_reload())
                                || (at == 4 && self.br_cookie_count == 0);
                            if !dim {
                                self.browser_menu_action(at);
                            }
                            return;
                        }
                    }
                    self.br_menu_open = false; // a click elsewhere only closes it
                    return;
                }
                for at in 0..self.br_tab_count {
                    let (tx, ty, tw, th) = self.browser_tab_rect(w, at);
                    if inside(x, y, tx + tw - 30, ty + 5, 26, 24) {
                        self.browser_tab_close(at);
                        return;
                    }
                    if inside(x, y, tx, ty, tw, th) {
                        self.browser_tab_switch(at);
                        return;
                    }
                }
                let (px, py, pw, ph) = self.browser_plus_rect(w);
                if inside(x, y, px, py, pw, ph) {
                    self.browser_tab_new();
                    return;
                }
                let bar = Self::browser_bar(w);
                for (i, (rx, ry, rw, rh)) in bar.iter().enumerate() {
                    if i != 3 && inside(x, y, *rx, *ry, *rw, *rh) {
                        match i {
                            0 => self.browser_history_step(1),
                            1 => self.browser_history_step(2),
                            2 => self.browser_history_step(3),
                            4 => self.br_ext_open = !self.br_ext_open,
                            6 => self.br_menu_open = true,
                            _ if self.br_tabs[self.br_tab].url_len > 0 => {
                                self.br_ext_open = false;
                                self.queue_browser();
                            }
                            _ => self.br_tabs[self.br_tab].form_focus = false,
                        }
                        return;
                    }
                }
                if self.br_ext_open {
                    for at in 0..self.br_ext_count {
                        let (bx, by, bw, bh) = Self::browser_ext_button(w, at);
                        if inside(x, y, bx, by, bw, bh) {
                            self.browser_ext_toggle(at);
                            return;
                        }
                    }
                    return;
                }
                if inside(x, y, bar[3].0, bar[3].1, bar[3].2, bar[3].3) {
                    self.br_tabs[self.br_tab].form_focus = false;
                    self.br_tabs[self.br_tab].home_focus = false;
                    return;
                }
                if self.br_tabs[self.br_tab].home {
                    self.browser_home_click(w, x, y);
                    return;
                }
                if self.br_tabs[self.br_tab].form.is_some() {
                    let rects = Self::browser_form_rects(w);
                    if inside(x, y, rects[0].0, rects[0].1, rects[0].2, rects[0].3) {
                        self.br_tabs[self.br_tab].form_focus = true;
                        return;
                    }
                    if inside(x, y, rects[1].0, rects[1].1, rects[1].2, rects[1].3) {
                        self.browser_submit_form();
                        return;
                    }
                }
                let (total, visible, _) = self.browser_lines();
                let (_, py, _, ph) = Self::browser_page(w);
                if total <= visible
                    || !scrollbar_click(
                        x,
                        y,
                        w.x + w.w - 19,
                        py + 8,
                        ph - 16,
                        total,
                        visible,
                        &mut self.br_tabs[self.br_tab].scroll,
                    )
                {
                    self.browser_page_click(w, x, y);
                }
            }
            EDITOR => {
                let (total, visible) = self.editor_lines();
                if scrollbar_click(
                    x,
                    y,
                    w.x + w.w - 38,
                    w.y + 120,
                    w.h - 182,
                    total,
                    visible,
                    &mut self.ed_scroll,
                ) {
                    return;
                }
                if inside(x, y, w.x + w.w - 132, w.y + 58, 108, 38) {
                    self.save_editor();
                } else if inside(x, y, w.x + w.w - 300, w.y + 58, 76, 38) {
                    self.ed_name_edit = false;
                    self.editor_travel(false);
                } else if inside(x, y, w.x + w.w - 216, w.y + 58, 76, 38) {
                    self.ed_name_edit = false;
                    self.editor_travel(true);
                } else {
                    self.ed_name_edit = inside(x, y, w.x + 20, w.y + 58, w.w - 332, 38);
                }
            }
            CALC => self.calc_click(x, y),
            TASKS_APP => {
                if inside(x, y, w.x + 28, w.y + w.h - 58, 190, 38)
                    && (0..procs::PE_SLOTS).any(|slot| {
                        procs::STATES[procs::pe_process(slot)]
                            .load(Ordering::SeqCst) == 1
                    })
                {
                    self.end_exe();
                } else if inside(x, y, w.x + w.w - 218, w.y + w.h - 58, 190, 38) {
                    self.notification_count = 0;
                    self.toast_until = 0;
                    serial::write(b"desktop: notifications cleared\n");
                }
            }
            PHOTOS => self.photos_click(x, y),
            MUSIC => self.music_click(x, y),
            VIDEO => self.video_click(x, y, false),
            CALENDAR => self.calendar_click(x, y),
            STORE => self.store_click(x, y),
            ABOUT => {
                if inside(x, y, w.x + 28, w.y + w.h - 66, 190, 40) {
                    self.focus(SETTINGS);
                } else if inside(x, y, w.x + 232, w.y + w.h - 66, 210, 40) {
                    self.focus(SYSTEM);
                }
            }
            _ => self.settings_click(x, y),
        }
    }

    /// Drain interrupt queues; true when anything visible changed.
    pub fn update(&mut self) -> bool {
        if self.locked_screen {
            self.cursor_only = false;
            return self.update_locked();
        }
        let mut dirty = net::poll();
        if self.br_pending {
            // Enter/Go set this after the previous update began, so
            // the loading state has been drawn before this blocks.
            self.br_pending = false;
            self.fetch_browser();
            dirty = true;
        }
        if self.update_video() {
            dirty = true;
        }
        if self.music_pending {
            // Play set this after the previous update began, so
            // "playing, the desktop pauses" has been drawn before
            // the polling driver blocks this task for the sound.
            self.music_pending = false;
            self.play_music();
            dirty = true;
        }
        // Generation only here: this loop turns constantly, and a
        // full snapshot copies every control's text each turn.
        // Visible here: a program on another virtual desktop
        // keeps running (its timers too) but paints nothing on
        // this one and costs this desktop no repaint at all.
        // The real smoothness fix: a program that just painted is
        // shown now, not on the desktop clock's next half second.
        let mut gui_changed = false;
        let mut gui_visible = false;
        for slot in 0..procs::PE_SLOTS {
            let gui_now = locked(|| procs::gui_generation(slot));
            let visible = gui_now.is_some() && self.gui_here_slot(slot);
            gui_visible |= visible;
            if let Some(generation) = gui_now {
                if generation != self.gui_generation[slot] {
                    self.gui_generation[slot] = generation;
                    gui_changed |= self.gui_here_slot(slot);
                }
            }
            if visible && !self.gui_was_visible[slot] {
                // A window just appeared here: it takes the
                // keyboard and the front of the two.
                self.raise_gui(slot);
                dirty = true;
            } else if !visible && self.gui_was_visible[slot] {
                if self.gui_focus == Some(slot) {
                    // Closed or minimised itself: the other
                    // program, if showing here, takes the
                    // keyboard; else the front Flow window.
                    let other = 1 - slot;
                    self.gui_focus = (self.gui_here_slot(other)
                        && locked(|| procs::gui_generation(other)).is_some())
                        .then_some(other);
                    if let Some(other) = self.gui_focus {
                        self.gui_order = [slot, other];
                    }
                }
                if matches!(self.gui_drag, Some((s, _, _)) if s == slot) {
                    self.gui_drag = None;
                }
                if matches!(self.gui_resize,
                            Some((s, _, _, _, _, _, _, _)) if s == slot) {
                    self.gui_resize = None;
                }
                if self.gui_hover_slot == Some(slot) {
                    self.gui_hover_slot = None;
                }
                if self.gui_press_slot == Some(slot) {
                    self.gui_press_slot = None;
                }
                if self.gui_button_slot == Some(slot) {
                    self.gui_button_slot = None;
                }
                dirty = true;
            }
            self.gui_was_visible[slot] = visible;
        }
        let dirty_before_keys = dirty;
        let (mut any_key, mut keys_gui) = (false, true);
        while let Some(key) = pop_key_event() {
            self.key(key);
            any_key = true;
            keys_gui &= self.key_was_gui;
            dirty = true;
        }
        let dirty_before_mouse = dirty;
        let cursor_was_y = self.cursor_y;
        let (mut plain_move, mut mouse_other) = (false, false);
        while let Some(event) = pop_mouse_event() {
            dirty = true;
            // A bare move (no button, no wheel, none held) changes
            // only the pointer; anything else may change the scene.
            if event.wheel == 0 && event.buttons == 0 && self.buttons == 0 {
                plain_move = true;
            } else {
                mouse_other = true;
            }
            self.cursor_x = (self.cursor_x + event.dx).clamp(0, self.width - 1);
            self.cursor_y = (self.cursor_y + event.dy).clamp(0, self.height - 1);
            let was = self.buttons & 1 != 0;
            let now = event.buttons & 1 != 0;
            let buttons_was = self.buttons;
            self.buttons = event.buttons;
            for slot in 0..procs::PE_SLOTS {
                locked(|| procs::gui_cursor(slot, self.cursor_x, self.cursor_y));
            }
            self.click_modifiers = event.modifiers;
            if locked(|| procs::drag_is_active())
                && locked(|| procs::drag_source()) >= 0
            {
                // A program's DoDragDrop is modal: the pointer
                // moves the drag, nothing under it is clicked,
                // hovered or released into.
                mouse_other = true;
                self.ole_pointer_update();
                continue;
            }
            if self.snip_active {
                mouse_other = true; // the overlay moves: a full frame
                if event.buttons & 2 != 0 && buttons_was & 2 == 0 {
                    self.snip_active = false;
                    self.snip_start = None;
                    serial::write(b"snip: cancelled with a right click, nothing saved\n");
                } else if now && !was {
                    self.snip_start = Some((self.cursor_x, self.cursor_y));
                } else if was && !now {
                    if let Some((sx, sy)) = self.snip_start.take() {
                        self.snip_active = false;
                        let (x, y) = (sx.min(self.cursor_x), sy.min(self.cursor_y));
                        let (w, h) = ((sx - self.cursor_x).abs() + 1,
                                      (sy - self.cursor_y).abs() + 1);
                        if w < 8 || h < 8 {
                            serial::write(b"snip: too small, nothing saved\n");
                        } else {
                            // Overlay already gone: the frame drawn
                            // next is clean, and take_screenshot
                            // crops exactly this rectangle from it.
                            self.screenshot_region = Some((x, y, w, h));
                            self.screenshot_pending = Some(b"Win+Shift+S");
                            serial::write(b"snip: region ");
                            serial::num(x as u64); serial::write(b",");
                            serial::num(y as u64); serial::write(b" ");
                            serial::num(w as u64); serial::write(b"x");
                            serial::num(h as u64);
                            serial::write(b" queued from the clean frame\n");
                        }
                    }
                }
                continue;
            }
            if !self.task_open && !self.snap_open {
                for slot in self.gui_slots_front().into_iter().flatten() {
                    if locked(|| procs::gui_context_active(slot)) {
                        mouse_other = true; // hover lights a row
                        locked(|| procs::gui_context_hover(
                            slot, self.cursor_x, self.cursor_y));
                        if event.buttons & 2 != 0 && buttons_was & 2 == 0 {
                            locked(|| procs::gui_context_click(
                                slot, self.cursor_x, self.cursor_y));
                        }
                        break;
                    }
                }
            }
            if event.wheel != 0 {
                // HID wheel counts up; the page counts down.
                self.wheel(-event.wheel * 3, event.wheel);
            }
            // A program's mouse: right and middle buttons, and
            // moves with no left button (hover, or a right drag).
            // The frontmost window under the pointer decides;
            // a press held from one program keeps going to that
            // program, and capture beats both.  The other
            // program hears nothing of it.
            if self.menu_open.is_none() && !self.search_open && !self.task_open
                && !self.snap_open && !locked(|| procs::drag_is_active()) {
                let captured = self.gui_slots_front().into_iter().flatten()
                    .find(|&slot| locked(|| procs::gui_captured(slot)));
                let under = self.gui_slots_front().into_iter().flatten()
                    .find(|&slot| {
                        locked(|| procs::gui_rect(slot)).is_some_and(
                            |(gx, gy, gw, gh)| inside(
                                self.cursor_x, self.cursor_y, gx, gy, gw, gh))
                    });
                let target = captured.or(self.gui_button_slot).or(under);
                if let Some(slot) = target {
                    if let Some((gx, gy, gw, gh)) =
                        locked(|| procs::gui_rect(slot)) {
                        let (cx, cy) = (self.cursor_x - gx,
                                        self.cursor_y - gy - TITLE_H);
                        for button in [2u8, 4] {
                            if buttons_was & button != event.buttons & button {
                                if event.buttons & button != 0
                                    && inside(self.cursor_x, self.cursor_y,
                                              gx, gy, gw, gh) {
                                    self.raise_gui(slot);
                                    self.gui_button_slot = Some(slot);
                                }
                                locked(|| procs::gui_button(
                                    slot, button,
                                    event.buttons & button != 0, cx, cy));
                            }
                        }
                        if event.buttons & 6 == 0 {
                            self.gui_button_slot = None;
                        }
                        if !now && !was {
                            if self.gui_hover_slot != Some(slot)
                                && captured.is_none()
                            {
                                if let Some(old) = self.gui_hover_slot {
                                    if let Some((ox, oy, _, _)) =
                                        locked(|| procs::gui_rect(old)) {
                                        locked(|| procs::gui_mouse_move(
                                            old,
                                            self.cursor_x - ox,
                                            self.cursor_y - oy - TITLE_H));
                                    }
                                }
                            }
                            locked(|| procs::gui_mouse_move(slot, cx, cy));
                            self.gui_hover_slot = Some(slot);
                        }
                    }
                } else if !now && !was {
                    if let Some(old) = self.gui_hover_slot.take() {
                        if let Some((ox, oy, _, _)) =
                            locked(|| procs::gui_rect(old)) {
                            locked(|| procs::gui_mouse_move(
                                old,
                                self.cursor_x - ox,
                                self.cursor_y - oy - TITLE_H));
                        }
                    }
                }
            }
            let captured_click = if now && !was && !self.task_open
                && !self.snap_open {
                self.gui_slots_front().into_iter().flatten()
                    .find(|&slot| locked(|| procs::gui_captured(slot)))
            } else {
                None
            };
            if let Some(slot) = captured_click {
                let (gx, gy, _, _) =
                    locked(|| procs::gui_rect(slot)).unwrap();
                self.gui_press_slot = Some(slot);
                locked(|| procs::gui_click(slot, self.cursor_x - gx,
                                           self.cursor_y - gy - TITLE_H,
                                           self.click_modifiers));
            } else if now && !was {
                self.click(self.cursor_x, self.cursor_y);
            } else if now {
                if self.fx_drag.is_some() {
                    // A Files row is held: it is a drag in the
                    // making, never a window or program drag.
                    self.fx_drag_move(self.cursor_x, self.cursor_y);
                } else if let Some((slot, edges, sx, sy, ox, oy, ow, oh)) = self.gui_resize {
                    let (dx, dy) = (self.cursor_x - sx, self.cursor_y - sy);
                    let (mut x, mut y, mut w, mut h) = (ox, oy, ow, oh);
                    if edges & 2 != 0 { w = ow + dx; }
                    if edges & 8 != 0 { h = oh + dy; }
                    if edges & 1 != 0 { x = ox + dx; w = ow - dx; }
                    if edges & 4 != 0 { y = oy + dy; h = oh - dy; }
                    // The opposite edge stays put when a bound bites,
                    // and the frame stays reachable on this screen.
                    w = w.clamp(240, 1600.min(self.width));
                    h = h.clamp(160, 900.min(self.height - 36));
                    if edges & 1 != 0 { x = ox + ow - w; }
                    if edges & 4 != 0 { y = oy + oh - h; }
                    x = x.clamp(-w + 90, self.width - 90);
                    y = y.clamp(36, self.height - 110);
                    locked(|| procs::gui_resize(slot, x, y, w, h));
                } else if let Some((slot, ox, oy)) = self.gui_drag {
                    if let Some((_, _, gw, _)) =
                        locked(|| procs::gui_rect(slot)) {
                        let x = (self.cursor_x - ox).clamp(-gw + 90, self.width - 90);
                        let y = (self.cursor_y - oy).clamp(36, self.height - 110);
                        locked(|| procs::gui_move(slot, x, y));
                    }
                } else if self.drag.is_none()
                    && self.gui_press_slot.is_some_and(|slot| {
                        self.gui_here_slot(slot)
                            && locked(|| procs::gui_rect(slot)).is_some()
                    })
                {
                    // A held button that is not dragging a window may
                    // be selecting text in the program it pressed
                    // in; the program itself says whether a
                    // selection is in progress.
                    let slot = self.gui_press_slot.unwrap();
                    let (gx, gy, _, _) =
                        locked(|| procs::gui_rect(slot)).unwrap();
                    locked(|| procs::gui_drag(slot, self.cursor_x - gx,
                                              self.cursor_y - gy - TITLE_H));
                } else if let Some((app, ox, oy)) = self.drag {
                    let win = &mut self.windows[app];
                    win.x = (self.cursor_x - ox).clamp(-win.w + 90, self.width - 90);
                    win.y = (self.cursor_y - oy).clamp(36, self.height - 110);
                    // Dragging out of a snap or maximise makes the
                    // dragged rectangle the normal one.
                    win.saved = None;
                    win.placement = PLACE_NORMAL;
                }
            } else {
                if was && self.fx_drag.is_some() {
                    self.fx_drag_release(self.cursor_x, self.cursor_y);
                } else if was && self.gui_resize.is_none() {
                    // A Win32 button fires on release inside itself,
                    // so the release goes to the program the press
                    // landed in, wherever the pointer ended up
                    // (client coordinates, possibly outside).
                    if let Some(slot) = self.gui_press_slot {
                        if self.gui_here_slot(slot) {
                            if let Some((gx, gy, _, _)) =
                                locked(|| procs::gui_rect(slot)) {
                                locked(|| {
                                    procs::gui_release(
                                        slot,
                                        self.cursor_x - gx,
                                        self.cursor_y - gy - TITLE_H)
                                });
                            }
                        }
                    }
                }
                self.drag = None;
                self.gui_drag = None;
                self.gui_resize = None;
                self.gui_press_slot = None;
            }
        }
        if locked(|| procs::drag_is_active())
            && locked(|| procs::drag_source()) >= 0
        {
            // The drag may have begun with the pointer already
            // still: the target under it is owed its DragEnter.
            self.ole_pointer_update();
            dirty = true;
        }
        self.ole_files_result_poll();
        if self.update_snap_hover() {
            dirty = true;
        }
        let exe_done = self.finish_exe_if_done();
        dirty |= exe_done;
        // Files follows FLOWDATA changes made under it (a program,
        // the Terminal, another pane): one generation compare a
        // turn, a re-read only when a shown C: folder changed.
        if self.fx_watch_changes() {
            dirty = true;
        }
        // Typing in a program repaints the program, not the whole
        // glass desktop behind it: keys that all went to the window,
        // with nothing else changed and no mouse in the same turn,
        // take the cached-backdrop frame an animated EXE already
        // took.  A window closing is a visibility change next turn,
        // which is a full frame again.
        self.gui_only = (gui_changed && !dirty)
            || (any_key && keys_gui && !dirty_before_keys && !exe_done
                && !plain_move && !mouse_other && gui_visible);
        // Pointer-only frame, only where hover cannot change: no
        // menu or search open, and both ends of the move clear of
        // the top bar and the Dock (the two hover zones).
        let clear = |y: i32| y >= 40 && y < self.height - 100;
        self.cursor_only = plain_move && !mouse_other && !dirty_before_mouse
            && !exe_done && !gui_changed && self.menu_open.is_none()
            && !self.search_open && !self.task_open && !self.snap_open
            && clear(cursor_was_y) && clear(self.cursor_y);
        dirty || gui_changed
    }

    pub fn take_gui_only(&mut self) -> bool { core::mem::take(&mut self.gui_only) }
    pub fn take_cursor_only(&mut self) -> bool { core::mem::take(&mut self.cursor_only) }
    pub fn redraw_cursor(&self, c: &Canvas) { self.draw_cursor(c); }
    pub fn gui_visible_now(&self) -> bool {
        self.gui_was_visible.iter().any(|&v| v) && !self.locked_screen
    }

    // ---- drawing ---------------------------------------------------------------

    pub fn draw(&self, c: &Canvas, f: &Facts) {
        if self.locked_screen {
            // The wallpaper the caller restored, the lock panel and
            // the pointer: no window, Dock, menu or GUI EXE is drawn
            // at all, so nothing behind the lock can be read.
            self.draw_lock(c);
            self.draw_cursor(c);
            return;
        }
        if self.video_full
            && self.windows[VIDEO].open
            && !self.windows[VIDEO].minimized
            && self.windows[VIDEO].desktop == self.vdesk_current
        {
            // Fullscreen is the whole screen: no top bar, no Dock,
            // only the picture, its controls and whatever panel or
            // program the user raises over it.
            self.draw_video(c, (0, 0, self.width, self.height), true);
            self.draw_gui_frame(c);
            return;
        }
        for app in self.order {
            let win = self.windows[app];
            if win.open && win.desktop == self.vdesk_current {
                self.draw_window(c, f, app);
            }
        }
        self.draw_dock(c);
        self.draw_menu(c);
        // Cache everything under the program window: an animated
        // EXE then costs its own window, not a whole glass desktop
        // re-blurred per frame (seconds per frame in QEMU TCG).
        c.save_backdrop(777);
        self.draw_gui_frame(c);
    }

    pub fn draw_gui_frame(&self, c: &Canvas) {
        // Both program windows, back to front, above the Flow
        // windows and the cached backdrop under them.
        for slot in self.gui_order {
            self.draw_gui(c, slot);
        }
        self.draw_fx_program_drag(c);
        self.draw_ole_drag(c);
        self.draw_dropdown(c);
        self.draw_search(c);
        self.draw_clip_history(c);
        self.draw_task_view(c);
        self.draw_snap(c);
        self.draw_toast(c);
        self.draw_snip(c);
        // The recording indicator is intentionally above every native
        // panel and the cached backdrop; it also works in native Video
        // fullscreen. Foreign exclusive scanout is never recorded.
        if self.record_active {
            let x = (self.width - 152).max(0);
            c.rounded_rect(x, 42, 140, 30, 10, Color::hex(0x7e1728), 255);
            c.circle(x + 14, 57, 6, Color::hex(0xff6767), 255);
            let mut progress = Buf::new();
            progress.s("REC  ").n(self.record_frames as u64).s("/").n(self.record_limit as u64).s(" frames");
            draw_text(c, Style::SmallBold, x + 27, 49, progress.as_str(), WHITE, false);
        }
        // A queued region is captured from this very frame, so the
        // pointer does not ride into the picture's corner.
        if self.screenshot_region.is_none() {
            self.draw_cursor(c);
        }
    }

    /// Win+Shift+S: everything outside the drag dimmed, the region
    /// itself untouched under a blue rim with its live size, and a
    /// plain hint before the button goes down.  Blue only: nothing
    /// here confirms or loads, so no orange.
    fn draw_snip(&self, c: &Canvas) {
        if !self.snip_active {
            return;
        }
        let dim = Color::hex(0x04102a);
        let Some((sx, sy)) = self.snip_start else {
            c.rect_alpha(0, 0, self.width, self.height, dim, 128);
            let (en, ar) = ("Drag to snip a region  -  Esc cancels",
                            "اسحب لقصّ منطقة  -  Esc للإلغاء");
            let w = label_width(self.arabic, Style::UiBold, en, ar) + 44;
            let x = (self.width - w) / 2;
            glass_panel(c, x, 54, w, 46, 23, 246, true);
            label(c, self.arabic, Style::UiBold, x + 22, 66, en, ar, INK);
            return;
        };
        let (x, y) = (sx.min(self.cursor_x), sy.min(self.cursor_y));
        let (w, h) = ((sx - self.cursor_x).abs() + 1, (sy - self.cursor_y).abs() + 1);
        c.rect_alpha(0, 0, self.width, y, dim, 140);
        c.rect_alpha(0, y + h, self.width, self.height - y - h, dim, 140);
        c.rect_alpha(0, y, x, h, dim, 140);
        c.rect_alpha(x + w, y, self.width - x - w, h, dim, 140);
        for i in 0..2 {
            c.rect_alpha(x - i, y - i, w + i * 2, 1, ACCENT, 255);
            c.rect_alpha(x - i, y + h - 1 + i, w + i * 2, 1, ACCENT, 255);
            c.rect_alpha(x - i, y, 1, h, ACCENT, 255);
            c.rect_alpha(x + w - 1 + i, y, 1, h, ACCENT, 255);
        }
        let mut line = [0u8; 24];
        let mut n = 0;
        append_num(&mut line, &mut n, w as u64);
        line[n] = b'x'; n += 1;
        append_num(&mut line, &mut n, h as u64);
        let tw = text_width(Style::SmallBold, core::str::from_utf8(&line[..n]).unwrap_or(""), false);
        let lx = x.clamp(4, (self.width - tw - 24).max(4));
        let ly = if y >= 40 { y - 34 } else { (y + h + 8).min(self.height - 32) };
        c.rounded_rect(lx, ly, tw + 20, 28, 14, GLASS, 240);
        c.rounded_stroke(lx, ly, tw + 20, 28, 14, ACCENT, 200);
        c.text_bytes(style_fonts(Style::SmallBold).0, lx + 10, ly + 6, &line[..n], INK);
    }

    fn draw_cursor(&self, c: &Canvas) {
        // Pointer last, with a dark edge so it reads on any glass.
        let (x, y) = (self.cursor_x, self.cursor_y);
        c.save_cursor_patch(x - 2, y - 2);
        c.triangle(
            (x - 1, y - 1),
            (x - 1, y + 22),
            (x + 16, y + 15),
            Color::hex(0x050a10),
            255,
        );
        c.triangle(
            (x + 1, y + 2),
            (x + 1, y + 19),
            (x + 13, y + 14),
            WHITE,
            255,
        );
    }

    /// One ring-3 program's window.  Title, every client item, every
    /// BUTTON/EDIT/STATIC control and any MessageBoxA came from its
    /// own user32/gdi32 calls; the frame, close button, control
    /// styling and compositing are Flow's.  Close and, when the
    /// program asked for them, minimise (into the Dock) and
    /// maximise/restore are drawn in the native windows' slots.
    fn draw_gui(&self, c: &Canvas, slot: usize) {
        if !self.gui_here_slot(slot) {
            return;
        }
        let Some(g) = locked(|| procs::gui_snapshot(slot)) else {
            return;
        };
        // DWM attributes the program set are composited, not
        // merely remembered: corner preference picks the frame
        // radius, blur-behind off makes the glass opaque, and
        // caption/border colours are drawn below.
        let radius = match g.dwm_corner {
            1 => 0,  // DWMWCP_DONOTROUND
            3 => 10, // DWMWCP_ROUNDSMALL
            _ => 24, // default / DWMWCP_ROUND
        };
        glass_panel(c, g.x, g.y, g.w, g.h, radius,
                    if g.dwm_blur { 246 } else { 255 },
                    self.gui_focus == Some(slot));
        if g.dwm_colors & 1 != 0 {
            c.rect_alpha(g.x + radius, g.y + 1,
                         (g.w - radius * 2).max(0), TITLE_H - 2,
                         Color::hex(g.dwm_caption & 0xff_ffff), 235);
        } else if !g.dwm_dark {
            c.rect_alpha(g.x + radius, g.y + 1,
                         (g.w - radius * 2).max(0), TITLE_H - 2,
                         Color::hex(0xe8eef8), 245);
        }
        if g.dwm_colors & 4 != 0 {
            c.rounded_stroke(g.x, g.y, g.w, g.h, radius,
                             Color::hex(g.dwm_border & 0xff_ffff), 255);
        }
        c.circle(g.x + 25, g.y + 24, 7, Color::hex(0xff5f57), 255);
        if g.minimizable {
            c.circle(g.x + 51, g.y + 25, 7, Color::hex(0x02061a), 110);
            c.circle(g.x + 51, g.y + 24, 7, Color::hex(0xfebc2e), 255);
            c.circle(g.x + 49, g.y + 21, 2, WHITE, 150);
        }
        if g.maximizable {
            // Maximise/restore, in the native windows' own slot.
            c.circle(g.x + 77, g.y + 25, 7, Color::hex(0x02061a), 110);
            c.circle(g.x + 77, g.y + 24, 7, Color::hex(0x28c840), 255);
            c.circle(g.x + 75, g.y + 21, 2, WHITE, 150);
        }
        let title = core::str::from_utf8(&g.title[..g.title_len]).unwrap_or("");
        let tw = text_width(Style::UiBold, title, rtl_text(title));
        draw_text(
            c,
            Style::UiBold,
            g.x + (g.w - tw) / 2,
            g.y + 13,
            title,
            if g.dwm_colors & 2 != 0 {
                Color::hex(g.dwm_text & 0xff_ffff)
            } else if !g.dwm_dark && g.dwm_colors & 1 == 0 {
                Color::hex(0x10203c)
            } else { WHITE },
            rtl_text(title),
        );
        c.rect_alpha(g.x + 18, g.y + TITLE_H, g.w - 36, 1, WHITE, 24);
        let top = g.y + TITLE_H + g.menu_h;
        // Everything the program owns is cut at its own frame: a
        // control a resize left outside never paints the desktop.
        c.set_clip(Some((g.x, g.y + TITLE_H, g.x + g.w, g.y + g.h)));
        // The program's own StretchDIBits pixels, under its text,
        // rectangles and controls.  Transparent pixels keep Flow glass.
        let bitmap = procs::gui_bitmap(slot, g.bitmap_front);
        for y in 0..g.bitmap_h.max(0) {
            let row = y as usize * procs::GUI_BITMAP_STRIDE;
            for x in 0..g.bitmap_w.max(0) {
                let pixel = bitmap[row + x as usize];
                if pixel != 0 {
                    c.pixel(g.x + x, top + y, Color::hex(pixel & 0xff_ffff));
                }
            }
        }
        for &(l, t, r, b) in &g.rects[..g.rect_count] {
            c.rounded_rect(g.x + l, top + t, r - l, b - t, 14, ACCENT, 42);
            c.rounded_stroke(g.x + l, top + t, r - l, b - t, 14, ACCENT, 220);
        }
        for text in &g.texts[..g.text_count] {
            let s = core::str::from_utf8(&text.bytes[..text.len]).unwrap_or("");
            if text.opaque {
                c.rect_alpha(g.x + text.x, top + text.y,
                             text_width(Style::Ui, s, false), 24,
                             Color::hex(text.bk), 255);
            }
            draw_text(c, Style::Ui, g.x + text.x, top + text.y, s,
                      Color::hex(text.color), false);
        }
        // Child controls above the parent's client paint, in the
        // order the program created them.
        for control in &g.controls[..g.control_count] {
            if !control.visible {
                continue;
            }
            let (x, y) = (g.x + control.x, top + control.y);
            let text = core::str::from_utf8(&control.text[..control.text_len]).unwrap_or("");
            let text_y = y + (control.h - 22) / 2 + 1;
            match control.kind {
                procs::GUI_BUTTON if control.button == 7 => {
                    // A group box is a frame and its label, nothing
                    // to press: the controls inside it are the
                    // program's own, drawn after it.
                    c.rounded_stroke(x, y, control.w, control.h, 14, WHITE, 90);
                    let s = fit_ascii(text, control.w - 28, true);
                    let at = if rtl_text(s) {
                        x + control.w - 16 - text_width(Style::UiBold, s, true)
                    } else { x + 16 };
                    draw_text(c, Style::UiBold, at, y + 8, s,
                              if control.enabled { INK } else { MUTED },
                              rtl_text(s));
                }
                procs::GUI_BUTTON if matches!(control.button, 2 | 3 | 4 | 9) => {
                    // Check box or radio button: Flow's blue for the
                    // chosen state (orange stays confirm/progress
                    // only), muted whole when disabled.
                    if control.focused {
                        c.rounded_stroke(x - 4, y - 2, control.w + 8,
                                         control.h + 4, 12, WHITE, 170);
                    }
                    let cy = y + control.h / 2;
                    let ink = if control.enabled { INK } else { MUTED };
                    if matches!(control.button, 4 | 9) {
                        c.circle(x + 12, cy, 11, Color::hex(0x05050f), 220);
                        c.ring(x + 12, cy, 11, 2,
                               if control.enabled { ACCENT } else { MUTED },
                               if control.enabled { 235 } else { 130 });
                        if control.checked {
                            c.circle(x + 12, cy, 6,
                                     if control.enabled { ACCENT } else { MUTED }, 255);
                        }
                    } else {
                        c.rounded_rect(x + 1, cy - 11, 22, 22, 6,
                                       if control.checked && control.enabled {
                                           ACCENT
                                       } else { Color::hex(0x05050f) }, 235);
                        c.rounded_stroke(x + 1, cy - 11, 22, 22, 6,
                                         if control.enabled { ACCENT } else { MUTED },
                                         if control.enabled { 235 } else { 130 });
                        if control.checked {
                            let mark = if control.enabled { WHITE } else { MUTED };
                            c.line(x + 6, cy, x + 10, cy + 5, 3, mark, 255);
                            c.line(x + 10, cy + 5, x + 18, cy - 6, 3, mark, 255);
                        }
                    }
                    let s = fit_ascii(text, control.w - 38, false);
                    draw_text(c, Style::Ui, x + 36, text_y, s, ink, rtl_text(s));
                }
                procs::GUI_BUTTON => {
                    c.rounded_rect(
                        x,
                        y,
                        control.w,
                        control.h,
                        11,
                        if !control.enabled {
                            Color::hex(0x2b3d5c)
                        } else if control.default {
                            if control.pressed { Color::hex(0xc85914) } else { CONFIRM }
                        } else if control.pressed {
                            Color::hex(0x146cc8)
                        } else {
                            BUTTON
                        },
                        240,
                    );
                    if control.focused {
                        c.rounded_stroke(
                            x - 2,
                            y - 2,
                            control.w + 4,
                            control.h + 4,
                            13,
                            WHITE,
                            200,
                        );
                    }
                    let s = fit_ascii(text, control.w - 16, true);
                    let tw = text_width(Style::UiBold, s, rtl_text(s));
                    draw_text(
                        c,
                        Style::UiBold,
                        x + (control.w - tw) / 2,
                        text_y + i32::from(control.pressed),
                        s,
                        if control.enabled { Color::hex(0x041630) } else { MUTED },
                        rtl_text(s),
                    );
                }
                procs::GUI_EDIT => {
                    c.rounded_rect(x, y, control.w, control.h, 10, Color::hex(0x05050f), 235);
                    c.rounded_stroke(
                        x,
                        y,
                        control.w,
                        control.h,
                        10,
                        if control.focused { ACCENT } else { WHITE },
                        if control.focused { 235 } else { 80 },
                    );
                    if control.multiline {
                        // Wrapped visual lines, scrolled so the caret
                        // line is on screen; the text itself is the
                        // program's, lines and all.
                        let bytes = text.as_bytes();
                        let mut lines = [(0usize, 0usize); 2048];
                        let mut count = 0;
                        let mut at = 0;
                        loop {
                            let end = bytes[at..].iter().position(|&b| b == b'\n')
                                .map(|i| at + i).unwrap_or(bytes.len());
                            let mut start = at;
                            loop {
                                let (mut stop, mut width) = (start, 0);
                                while stop < end {
                                    let next = text[stop..end].chars().next()
                                        .map(|ch| stop + ch.len_utf8()).unwrap_or(end);
                                    let w = text_width(Style::Ui, &text[stop..next],
                                                       rtl_text(&text[stop..next]));
                                    if stop > start && width + w > control.w - 30 { break; }
                                    width += w; stop = next;
                                }
                                lines[count] = (start, stop); count += 1;
                                if stop >= end { break; }
                                start = stop;
                            }
                            if end >= bytes.len() { break; }
                            at = end + 1;
                        }
                        let caret = control.caret.min(bytes.len());
                        let caret_line = (0..count).rev()
                            .find(|&i| lines[i].0 <= caret && caret <= lines[i].1)
                            .unwrap_or(0);
                        let visible = ((control.h - 14) / 24).max(1) as usize;
                        let first = (caret_line + 1).saturating_sub(visible)
                            .min(count.saturating_sub(visible));
                        for (row, &(start, end)) in
                            lines[first..(first + visible).min(count)].iter().enumerate()
                        {
                            let ly = y + 9 + row as i32 * 24;
                            let rtl = control.rtl || rtl_text(&text[start..end]);
                            let lw = text_width(Style::Ui, &text[start..end], rtl);
                            let x0 = if rtl { x + control.w - 13 - lw } else { x + 13 };
                            draw_text(c, Style::Ui, x0, ly, &text[start..end], WHITE, rtl);
                            draw_edit_selection(c, text, start, end,
                                                procs::gui_selection(control),
                                                x0, ly - 1, 23, rtl);
                            if control.focused && self.gui_focus == Some(slot) && first + row == caret_line {
                                let prefix = text_width(Style::Ui,
                                                        &text[start..caret], rtl);
                                let cx = if rtl { x0 + lw - prefix } else { x0 + prefix };
                                let sel = procs::gui_selection(control);
                                c.rect_alpha(cx - 1, ly + 1, 2, 20,
                                             if sel.0 != sel.1 { WHITE } else { ACCENT }, 255);
                            }
                        }
                    } else {
                        // The caret stays visible while typing past the edge.
                        let caret = control.caret.min(text.len());
                        let mut start = 0;
                        while start < caret
                            && text_width(Style::Ui, &text[start..caret],
                                          rtl_text(&text[start..caret]))
                                > control.w - 34
                        {
                            start += text[start..].chars().next()
                                .map(|ch| ch.len_utf8()).unwrap_or(1);
                        }
                        let s = fit_ascii(&text[start..], control.w - 26, false);
                        let rtl = control.rtl || rtl_text(s);
                        let lw = text_width(Style::Ui, s, rtl);
                        let x0 = if rtl { x + control.w - 13 - lw } else { x + 13 };
                        draw_text(c, Style::Ui, x0, text_y, s, WHITE, rtl);
                        draw_edit_selection(c, text, start, start + s.len(),
                                            procs::gui_selection(control),
                                            x0, text_y - 1, 23, rtl);
                        if control.focused && self.gui_focus == Some(slot) {
                            let prefix = text_width(Style::Ui,
                                                    &text[start..caret], rtl);
                            let cx = if rtl { x0 + lw - prefix } else { x0 + prefix };
                            let sel = procs::gui_selection(control);
                            c.rect_alpha(cx - 1, y + 8, 2, control.h - 16,
                                         if sel.0 != sel.1 { WHITE } else { ACCENT }, 255);
                        }
                    }
                }
                procs::GUI_LIST => {
                    // The program's own items, its chosen row in Flow
                    // blue, and a scrollbar only when rows overflow.
                    c.rounded_rect(x, y, control.w, control.h, 12,
                                   Color::hex(0x05050f), 235);
                    c.rounded_stroke(x, y, control.w, control.h, 12,
                                     if control.focused { ACCENT } else { WHITE },
                                     if control.focused { 235 } else { 80 });
                    let rows = procs::gui_list_rows(control);
                    let count = procs::gui_item_count(control);
                    let bar = if procs::gui_list_thumb(control).is_some() { 18 } else { 6 };
                    for row in 0..rows {
                        let index = control.top + row;
                        if index >= count { break; }
                        let ry = y + 4 + row as i32 * procs::GUI_ROW_H;
                        if control.sel == index as i32 {
                            c.rounded_rect(x + 5, ry, control.w - 10 - bar + 6,
                                           procs::GUI_ROW_H, 8,
                                           if control.enabled { ACCENT }
                                           else { Color::hex(0x2b3d5c) }, 245);
                        }
                        let item = core::str::from_utf8(procs::gui_item(control, index))
                            .unwrap_or("");
                        let s = fit_ascii(item, control.w - 30 - bar, false);
                        let at = if rtl_text(s) {
                            x + control.w - 16 - bar - text_width(Style::Ui, s, true)
                        } else { x + 16 };
                        draw_text(c, Style::Ui, at, ry + 4, s,
                                  if control.sel == index as i32 && control.enabled {
                                      Color::hex(0x041630)
                                  } else if control.enabled { WHITE } else { MUTED },
                                  rtl_text(s));
                    }
                    if count == 0 {
                        draw_text(c, Style::Ui, x + 16, y + 8, "-", MUTED, false);
                    }
                    if let Some((ty, th)) = procs::gui_list_thumb(control) {
                        c.rounded_rect(x + control.w - 13, y + 6, 6, control.h - 12,
                                       3, WHITE, 36);
                        c.rounded_rect(x + control.w - 13, y + ty, 6, th, 3, ACCENT, 220);
                    }
                }
                procs::GUI_COMBO => {
                    // Closed box: the chosen item and a chevron.  The
                    // open dropdown is drawn over everything below.
                    let h = procs::gui_combo_closed_h(control);
                    c.rounded_rect(x, y, control.w, h, 11, Color::hex(0x05050f), 235);
                    c.rounded_stroke(x, y, control.w, h, 11,
                                     if control.focused || control.open { ACCENT }
                                     else { WHITE },
                                     if control.focused || control.open { 235 } else { 90 });
                    let shown = if control.sel >= 0 {
                        core::str::from_utf8(procs::gui_item(control, control.sel as usize))
                            .unwrap_or("")
                    } else { "" };
                    let s = fit_ascii(shown, control.w - 58, false);
                    let at = if rtl_text(s) {
                        x + control.w - 48 - text_width(Style::Ui, s, true)
                    } else { x + 15 };
                    draw_text(c, Style::Ui, at, y + (h - 22) / 2 + 1, s,
                              if control.enabled { WHITE } else { MUTED },
                              rtl_text(s));
                    let (cx, cy) = (x + control.w - 22, y + h / 2);
                    let ink = if control.enabled { ACCENT } else { MUTED };
                    if control.open {
                        c.line(cx - 7, cy + 3, cx, cy - 4, 3, ink, 255);
                        c.line(cx, cy - 4, cx + 7, cy + 3, 3, ink, 255);
                    } else {
                        c.line(cx - 7, cy - 3, cx, cy + 4, 3, ink, 255);
                        c.line(cx, cy + 4, cx + 7, cy - 3, 3, ink, 255);
                    }
                }
                procs::GUI_PROGRESS => {
                    // The program's real value in its real range;
                    // orange is Flow's progress colour and nothing else.
                    c.rounded_rect(x, y, control.w, control.h, control.h/2, Color::hex(0x05050f), 235);
                    c.rounded_stroke(x, y, control.w, control.h, control.h/2, WHITE, 80);
                    let span=(control.hi as i64-control.lo as i64).max(1);
                    let fill=((control.w-6) as i64*(control.sel.clamp(control.lo,control.hi) as i64-control.lo as i64)/span) as i32;
                    if fill>0 { c.rounded_rect(x+3,y+3,fill.max(8).min(control.w-6),control.h-6,(control.h-6)/2,
                        if control.enabled {PROGRESS} else {MUTED},255); }
                }
                procs::GUI_TRACK => {
                    let cy=y+control.h/2;
                    if control.focused { c.rounded_stroke(x,y+2,control.w,control.h-4,12,ACCENT,150); }
                    c.rounded_rect(x+14,cy-3,control.w-28,6,3,WHITE,55);
                    let thumb=procs::gui_track_x(control)-control.x+x;
                    if thumb>x+14 { c.rounded_rect(x+14,cy-3,thumb-x-14,6,3,ACCENT,255); }
                    for i in 0..=10 { let tx=x+14+(control.w-28)*i/10;
                        c.rect_alpha(tx,cy+9,2,6,WHITE,90); }
                    c.circle(thumb,cy,11,if control.enabled {ACCENT} else {MUTED},255);
                    c.circle(thumb,cy,5,WHITE,255);
                }
                procs::GUI_STATUS => {
                    // The program's own parts and texts, Flow blue
                    // glass, a divider at each real right edge.
                    c.rounded_rect(x, y, control.w, control.h, 9,
                                   Color::hex(0x0b1730), 240);
                    c.rounded_stroke(x, y, control.w, control.h, 9, WHITE, 80);
                    let mut left = 0;
                    for i in 0..(control.part_count as usize).min(8) {
                        let right = control.parts[i].clamp(left, control.w);
                        if i > 0 {
                            c.rect_alpha(x + left, y + 5, 1, control.h - 10, WHITE, 90);
                        }
                        let t = core::str::from_utf8(procs::gui_item(control, i))
                            .unwrap_or("");
                        let s = fit_ascii(t, right - left - 20, false);
                        let rtl = rtl_text(s);
                        let at = if rtl {
                            x + right - 10 - text_width(Style::Ui, s, true)
                        } else { x + left + 10 };
                        draw_text(c, Style::Ui, at, y + (control.h - 22) / 2 + 1,
                                  s, if control.enabled { INK } else { MUTED }, rtl);
                        left = right;
                    }
                }
                procs::GUI_SPIN => {
                    // Two real arrow halves; the upper steps up.
                    let ink = if control.enabled { ACCENT } else { MUTED };
                    c.rounded_rect(x, y, control.w, control.h, 9,
                                   Color::hex(0x05050f), 235);
                    c.rounded_stroke(x, y, control.w, control.h, 9,
                                     if control.focused { ACCENT } else { WHITE },
                                     if control.focused { 235 } else { 90 });
                    c.rect_alpha(x + 4, y + control.h / 2, control.w - 8, 1, WHITE, 80);
                    let cx = x + control.w / 2;
                    let up = y + control.h / 4;
                    let down = y + control.h * 3 / 4;
                    c.line(cx - 6, up + 3, cx, up - 4, 3, ink, 255);
                    c.line(cx, up - 4, cx + 6, up + 3, 3, ink, 255);
                    c.line(cx - 6, down - 3, cx, down + 4, 3, ink, 255);
                    c.line(cx, down + 4, cx + 6, down - 3, 3, ink, 255);
                }
                procs::GUI_TAB => {
                    // One real row over its panel; the chosen tab is
                    // Flow blue and joined to the page below it.
                    c.rounded_rect(x, y + procs::GUI_TAB_H - 6, control.w,
                                   control.h - procs::GUI_TAB_H + 6, 14,
                                   Color::hex(0x0b1730), 238);
                    c.rounded_stroke(x, y + procs::GUI_TAB_H - 6, control.w,
                                     control.h - procs::GUI_TAB_H + 6, 14,
                                     WHITE, 80);
                    for i in 0..procs::gui_item_count(control) {
                        let (tx, _, tw, th) = procs::gui_tab_rect(control, i);
                        let chosen = control.sel == i as i32;
                        c.rounded_rect(x + tx, y + if chosen { 0 } else { 6 }, tw,
                                       th - if chosen { 0 } else { 6 }, 11,
                                       if chosen && control.enabled { ACCENT }
                                       else { Color::hex(0x16264a) }, 248);
                        if control.focused && chosen {
                            c.rounded_stroke(x + tx + 3, y + 3, tw - 6, th - 8,
                                             8, WHITE, 220);
                        }
                        let t = core::str::from_utf8(procs::gui_item(control, i))
                            .unwrap_or("");
                        let s = fit_ascii(t, tw - 22, false);
                        let rtl = rtl_text(s);
                        draw_text(c, Style::Ui,
                                  x + tx + (tw - text_width(Style::Ui, s, rtl)) / 2,
                                  y + if chosen { 10 } else { 14 }, s,
                                  if chosen && control.enabled { Color::hex(0x041630) }
                                  else if control.enabled { WHITE } else { MUTED }, rtl);
                    }
                }
                procs::GUI_LISTVIEW => {
                    // The program's real columns and rows: a blue
                    // header it can click, aligned cells, every
                    // chosen row whole (or its first column without
                    // full-row select), a real check box on each
                    // row when the program asked for them, the
                    // row's own small picture beside the box,
                    // focused row outlined, and a scrollbar only
                    // on overflow.  Blue throughout; orange is
                    // confirm/progress only and never appears here.
                    let boxes = procs::gui_table_checkboxes(control);
                    let bright = control.enabled
                        && (control.focused || control.open);
                    c.rounded_rect(x, y, control.w, control.h, 12,
                                   Color::hex(0x05050f), 238);
                    c.rounded_rect(x + 3, y + 3, control.w - 6,
                                   procs::GUI_TABLE_HEAD_H - 3, 9,
                                   Color::hex(0x16264a), 250);
                    let cols = procs::gui_table_cols(control);
                    let mut left = 0;
                    for col in 0..cols {
                        let w = control.parts[col];
                        if col > 0 {
                            c.rect_alpha(x + left, y + 7, 1,
                                         control.h - 14, WHITE, 55);
                        }
                        let t = core::str::from_utf8(
                            procs::gui_table_cell(control, -1, col)).unwrap_or("");
                        let head_x = if col == 0 {
                            procs::gui_table_text_x(slot, control)
                        } else { 12 };
                        let t = fit_ascii(t, w - head_x - 8, false);
                        let rtl = rtl_text(t);
                        let tw = text_width(Style::Ui, t, rtl);
                        let at = match procs::gui_table_align(control, col) {
                            1 => x + left + w - 12 - tw,
                            2 => x + left + (w - tw) / 2,
                            _ if rtl => x + left + w - 12 - tw,
                            _ => x + left + head_x,
                        };
                        draw_text(c, Style::Ui, at, y + 9, t,
                                  if control.enabled { ACCENT } else { MUTED }, rtl);
                        left += w;
                    }
                    let rows = procs::gui_table_visible(control);
                    let count = procs::gui_table_rows_count(control);
                    for row in 0..rows {
                        let index = control.top + row;
                        if index >= count { break; }
                        let ry = y + procs::GUI_TABLE_HEAD_H + 3
                            + row as i32 * procs::GUI_ROW_H;
                        let chosen = procs::gui_table_selected(control, index);
                        let hl_w = if control.hi as u32 & 0x20 != 0 || cols == 0 {
                            control.w - 10
                        } else { control.parts[0] - 5 };
                        if chosen {
                            c.rounded_rect(x + 5, ry, hl_w,
                                           procs::GUI_ROW_H, 8,
                                           if bright { ACCENT }
                                           else { Color::hex(0x2b3d5c) }, 245);
                        } else if index % 2 == 1 {
                            c.rounded_rect(x + 5, ry, control.w - 10,
                                           procs::GUI_ROW_H, 8, WHITE, 18);
                        }
                        if control.sel == index as i32 && control.focused {
                            c.rounded_stroke(x + 5, ry, hl_w,
                                             procs::GUI_ROW_H, 8, WHITE, 190);
                        }
                        if boxes {
                            let ticked = procs::gui_table_checked(control, index);
                            let on_bright = chosen && bright;
                            c.rounded_rect(x + 9, ry + 4, 20, 20, 6,
                                           if on_bright { WHITE }
                                           else if ticked && control.enabled {
                                               ACCENT
                                           } else { Color::hex(0x05050f) },
                                           245);
                            c.rounded_stroke(x + 9, ry + 4, 20, 20, 6,
                                             if on_bright {
                                                 Color::hex(0x041630)
                                             } else if control.enabled {
                                                 ACCENT
                                             } else { MUTED },
                                             235);
                            if ticked {
                                let mark = if on_bright {
                                    Color::hex(0x041630)
                                } else if control.enabled { WHITE }
                                else { MUTED };
                                let cy = ry + procs::GUI_ROW_H / 2;
                                c.line(x + 14, cy, x + 18, cy + 5, 3, mark, 255);
                                c.line(x + 18, cy + 5, x + 25, cy - 6, 3, mark, 255);
                            }
                        }
                        if let Some((iw, ih)) =
                            procs::gui_table_icon_size(slot, control, index)
                        {
                            let ix = x + procs::gui_table_icon_x(control);
                            let iy = ry + (procs::GUI_ROW_H - ih) / 2;
                            for py in 0..ih {
                                for px in 0..iw {
                                    let pixel = procs::gui_table_icon_pixel(
                                        slot, control, index, px, py);
                                    let mut alpha = pixel >> 24;
                                    if alpha == 0 { continue; }
                                    if !control.enabled {
                                        alpha = alpha * 110 / 255;
                                    }
                                    c.blend(ix + px, iy + py,
                                            Color::hex(pixel & 0xff_ffff),
                                            alpha);
                                }
                            }
                        }
                        let mut left = 0;
                        for col in 0..cols {
                            let w = control.parts[col];
                            let t = core::str::from_utf8(procs::gui_table_cell(
                                control, index as i32, col)).unwrap_or("");
                            let cell_x = if col == 0 {
                                procs::gui_table_text_x(slot, control)
                            } else { 12 };
                            let t = fit_ascii(t, w - cell_x - 8, false);
                            let rtl = rtl_text(t);
                            let tw = text_width(Style::Ui, t, rtl);
                            let at = match procs::gui_table_align(control, col) {
                                1 => x + left + w - 12 - tw,
                                2 => x + left + (w - tw) / 2,
                                _ if rtl => x + left + w - 12 - tw,
                                _ => x + left + cell_x,
                            };
                            draw_text(c, Style::Ui, at, ry + 4, t,
                                      if chosen && bright
                                          && (control.hi as u32 & 0x20 != 0
                                              || col == 0) {
                                          Color::hex(0x041630)
                                      } else if control.enabled { WHITE }
                                      else { MUTED }, rtl);
                            left += w;
                        }
                    }
                    if count == 0 {
                        draw_text(c, Style::Ui, x + 16,
                                  y + procs::GUI_TABLE_HEAD_H + 10, "-",
                                  MUTED, false);
                    }
                    if let Some((ty, th)) = procs::gui_table_thumb(control) {
                        c.rounded_rect(x + control.w - 13,
                                       y + procs::GUI_TABLE_HEAD_H + 6, 6,
                                       control.h - procs::GUI_TABLE_HEAD_H - 12,
                                       3, WHITE, 36);
                        c.rounded_rect(x + control.w - 13, y + ty, 6, th,
                                       3, ACCENT, 220);
                    }
                    c.rounded_stroke(x, y, control.w, control.h, 12,
                                     if control.focused { ACCENT } else { WHITE },
                                     if control.focused { 235 } else { 80 });
                }
                procs::GUI_TREE => {
                    // The program's real nodes: indent, lines and
                    // expand buttons only where children really are,
                    // one blue selection, a scrollbar on overflow.
                    c.rounded_rect(x, y, control.w, control.h, 12,
                                   Color::hex(0x05050f), 238);
                    let rows = procs::gui_tree_visible(control);
                    for row in 0..rows {
                        let Some(i) = procs::gui_tree_row_node(
                            control, control.top + row) else { break };
                        let ry = y + 4 + row as i32 * procs::GUI_ROW_H;
                        let label = procs::gui_tree_label_x(control, i);
                        let chosen = control.sel == i as i32;
                        if chosen {
                            let full = control.spin_flags & 0x1000 != 0;
                            c.rounded_rect(
                                if full { x + 5 } else { x + label - 6 }, ry,
                                if full { control.w - 10 }
                                else { control.w - label - 4 },
                                procs::GUI_ROW_H, 8,
                                if control.enabled
                                    && (control.focused
                                        || control.spin_flags & 32 != 0) { ACCENT }
                                else { Color::hex(0x2b3d5c) }, 245);
                        }
                        if control.spin_flags & 6 != 0 {
                            for d in 0..=procs::gui_tree_depth(control, i) {
                                let lx = x + 10
                                    + d as i32 * procs::gui_tree_indent(control) + 9;
                                c.rect_alpha(lx, ry, 1, procs::GUI_ROW_H,
                                             WHITE, 55);
                            }
                            c.rect_alpha(x + label - 15, ry + procs::GUI_ROW_H / 2,
                                         12, 1, WHITE, 55);
                        }
                        if procs::gui_tree_button(control, i) {
                            let (bx, by) = (x + label - 15,
                                            ry + procs::GUI_ROW_H / 2);
                            c.circle(bx, by, 9, Color::hex(0x16264a), 255);
                            c.rounded_stroke(bx - 9, by - 9, 18, 18, 9,
                                             ACCENT, 220);
                            let ink = if control.enabled { ACCENT } else { MUTED };
                            if procs::gui_tree_expanded(control, i) {
                                c.line(bx - 5, by - 2, bx, by + 4, 3, ink, 255);
                                c.line(bx, by + 4, bx + 5, by - 2, 3, ink, 255);
                            } else {
                                c.line(bx - 2, by - 5, bx + 4, by, 3, ink, 255);
                                c.line(bx + 4, by, bx - 2, by + 5, 3, ink, 255);
                            }
                        }
                        let t = core::str::from_utf8(procs::gui_item(control, i))
                            .unwrap_or("");
                        let t = fit_ascii(t, control.w - label - 18, false);
                        let rtl = rtl_text(t);
                        draw_text(c, Style::Ui, x + label, ry + 4, t,
                                  if chosen && control.enabled
                                      && (control.focused
                                          || control.spin_flags & 32 != 0) {
                                      Color::hex(0x041630)
                                  } else if control.enabled { WHITE }
                                  else { MUTED }, rtl);
                        if procs::gui_tree_bold(control, i) {
                            draw_text(c, Style::Ui, x + label + 1, ry + 4, t,
                                      if chosen && control.enabled {
                                          Color::hex(0x041630)
                                      } else if control.enabled { WHITE }
                                      else { MUTED }, rtl);
                        }
                    }
                    if procs::gui_item_count(control) == 0 {
                        draw_text(c, Style::Ui, x + 16, y + 10, "-",
                                  MUTED, false);
                    }
                    if let Some((ty, th)) = procs::gui_tree_thumb(control) {
                        c.rounded_rect(x + control.w - 13, y + 6, 6,
                                       control.h - 12, 3, WHITE, 36);
                        c.rounded_rect(x + control.w - 13, y + ty, 6, th,
                                       3, ACCENT, 220);
                    }
                    c.rounded_stroke(x, y, control.w, control.h, 12,
                                     if control.focused { ACCENT } else { WHITE },
                                     if control.focused { 235 } else { 80 });
                }
                procs::GUI_DTP => {
                    // The program's real date/time in segments:
                    // Flow blue glass, the active field filled, a
                    // check box when DTS_SHOWNONE asked for one, and
                    // up-down arrows or a drop-down chevron.  No
                    // orange: picking a day confirms nothing.
                    c.rounded_rect(x, y, control.w, control.h, 11,
                                   Color::hex(0x05050f), 238);
                    c.rounded_stroke(x, y, control.w, control.h, 11,
                                     if control.line != 0 {
                                         Color::hex(0xff5a5a)
                                     } else if control.focused
                                         || control.open {
                                         ACCENT
                                     } else { WHITE },
                                     if control.focused || control.open
                                         || control.line != 0 {
                                         235
                                     } else { 90 });
                    let none = procs::gui_dtp_none(control);
                    let shownone = procs::gui_dtp_shownone(control);
                    if shownone {
                        let (bx, by) = (x + 8, y + (control.h - 20) / 2);
                        c.rounded_rect(bx, by, 20, 20, 6,
                                       if none { Color::hex(0x16264a) }
                                       else { ACCENT }, 250);
                        if !none {
                            c.line(bx + 4, by + 10, bx + 8, by + 15, 3,
                                   Color::hex(0x041630), 255);
                            c.line(bx + 8, by + 15, bx + 16, by + 5, 3,
                                   Color::hex(0x041630), 255);
                        }
                    }
                    let mut buf = [0u8; 160];
                    let (len, spans, fields) =
                        procs::gui_dtp_render(control, self.arabic, &mut buf);
                    let text = core::str::from_utf8(&buf[..len]).unwrap_or("");
                    let rtl = rtl_text(text);
                    let start = x + if shownone { 38 } else { 13 };
                    let ty = y + (control.h - 22) / 2 + 1;
                    if control.focused && !none
                        && control.sel >= 0
                        && (control.sel as usize) < fields
                    {
                        let (a, b) = spans[control.sel as usize];
                        let fx = start + text_width(
                            Style::Ui, &text[..a.min(len)], rtl);
                        let fw = text_width(
                            Style::Ui, &text[a.min(len)..b.min(len)], rtl);
                        c.rounded_rect(fx - 3, y + 5, fw + 6, control.h - 10,
                                       7, ACCENT, 245);
                    }
                    draw_text(c, Style::Ui, start, ty, text,
                              if !control.enabled || none { MUTED }
                              else { WHITE }, rtl);
                    if procs::gui_dtp_editing(control)
                        && control.focused
                    {
                        // The free-text caret, where typing lands.
                        let at = control.caret.min(len);
                        let cx = start + text_width(
                            Style::Ui, &text[..at], false);
                        c.line(cx + 1, y + 7, cx + 1,
                               y + control.h - 8, 2,
                               Color::hex(0x041630), 255);
                    }
                    if control.focused && !none && control.sel >= 0
                        && (control.sel as usize) < fields
                    {
                        let (a, b) = spans[control.sel as usize];
                        let fx = start + text_width(
                            Style::Ui, &text[..a.min(len)], rtl);
                        draw_text(c, Style::Ui, fx, ty,
                                  &text[a.min(len)..b.min(len)],
                                  Color::hex(0x041630), rtl);
                    }
                    let ink = if control.enabled { ACCENT } else { MUTED };
                    if procs::gui_dtp_updown(control) {
                        let cx = x + control.w - 17;
                        let mid = y + control.h / 2;
                        c.line(cx - 6, mid - 4, cx, mid - 10, 3, ink, 255);
                        c.line(cx, mid - 10, cx + 6, mid - 4, 3, ink, 255);
                        c.line(cx - 6, mid + 4, cx, mid + 10, 3, ink, 255);
                        c.line(cx, mid + 10, cx + 6, mid + 4, 3, ink, 255);
                    } else if control.spin_flags & 0x0d != 9 {
                        let (cx, cy) = (x + control.w - 17, y + control.h / 2);
                        if control.open {
                            c.line(cx - 7, cy + 3, cx, cy - 4, 3, ink, 255);
                            c.line(cx, cy - 4, cx + 7, cy + 3, 3, ink, 255);
                        } else {
                            c.line(cx - 7, cy - 3, cx, cy + 4, 3, ink, 255);
                            c.line(cx, cy + 4, cx + 7, cy - 3, 3, ink, 255);
                        }
                    }
                }
                procs::GUI_MONTHCAL => {
                    // The program's real month: Flow blue glass, the
                    // months either side dimmed, today ringed, the one
                    // selection filled, and arrows that really move it.
                    c.rounded_rect(x, y, control.w, control.h, 14,
                                   Color::hex(0x05050f), 240);
                    c.rounded_rect(x + 3, y + 3, control.w - 6,
                                   procs::GUI_CAL_HEAD_H - 3, 11,
                                   Color::hex(0x16264a), 250);
                    let ink = if control.enabled { ACCENT } else { MUTED };
                    for (bx, left) in [(x + 26, true), (x + control.w - 26, false)] {
                        let by = y + procs::GUI_CAL_HEAD_H / 2;
                        let tip = if left { bx - 6 } else { bx + 6 };
                        let back = if left { bx + 5 } else { bx - 5 };
                        c.line(back, by - 8, tip, by, 3, ink, 255);
                        c.line(tip, by, back, by + 8, 3, ink, 255);
                    }
                    let (vy, vm) = procs::gui_cal_view(control);
                    let (en, ar) = MONTHS[(vm.clamp(1, 12) - 1) as usize];
                    let mut title = Buf::new();
                    title.s(if self.arabic { ar } else { en })
                        .s("  ").n(vy.max(0) as u64);
                    let tw = text_width(Style::UiBold, title.as_str(), self.arabic);
                    draw_text(c, Style::UiBold, x + (control.w - tw) / 2,
                              y + 12, title.as_str(), WHITE, self.arabic);
                    let cw = (control.w - 20) / 7;
                    for i in 0..7 {
                        let (en, ar) = WEEKDAYS[((control.line + i).rem_euclid(7)) as usize];
                        let tw = label_width(self.arabic, Style::SmallBold, en, ar);
                        label(c, self.arabic, Style::SmallBold,
                              x + 10 + i * cw + (cw - tw) / 2,
                              y + procs::GUI_CAL_HEAD_H + 6, en, ar, MUTED);
                    }
                    let chosen = procs::gui_cal_selected(control);
                    let today = procs::gui_cal_today(control);
                    for i in 0..42 {
                        let (cx, cy, cw, ch, d) = procs::gui_cal_cell(control, i);
                        let packed = d.0 * 10_000 + d.1 * 100 + d.2;
                        let allowed = (control.lo == 0 || packed >= control.lo)
                            && (control.hi == 0 || packed <= control.hi);
                        if d == chosen {
                            c.rounded_rect(x + cx + 3, y + cy + 3, cw - 6, ch - 6,
                                           10,
                                           if control.enabled { ACCENT }
                                           else { Color::hex(0x2b3d5c) }, 250);
                        } else if d.1 == vm && d.0 == vy {
                            c.rounded_rect(x + cx + 3, y + cy + 3, cw - 6, ch - 6,
                                           10, WHITE, 14);
                        }
                        if d == today && control.spin_flags & 8 == 0 {
                            c.rounded_stroke(x + cx + 3, y + cy + 3, cw - 6,
                                             ch - 6, 10, ACCENT, 255);
                        }
                        let mut b = Buf::new();
                        b.n(d.2.max(0) as u64);
                        let tw = text_width(Style::UiBold, b.as_str(), false);
                        draw_text(c, Style::UiBold, x + cx + (cw - tw) / 2,
                                  y + cy + (ch - 22) / 2 + 1, b.as_str(),
                                  if d == chosen && control.enabled {
                                      Color::hex(0x041630)
                                  } else if !control.enabled || !allowed
                                      || d.1 != vm || d.0 != vy { MUTED }
                                  else { WHITE }, false);
                    }
                    if control.spin_flags & 0x10 == 0 {
                        let mut b = Buf::new();
                        b.s(if self.arabic { "اليوم  " } else { "Today  " })
                            .n(today.0.max(0) as u64).s("-");
                        two(&mut b, today.1.clamp(0, 99) as u8);
                        b.s("-");
                        two(&mut b, today.2.clamp(0, 99) as u8);
                        let tw = text_width(Style::Small, b.as_str(), self.arabic);
                        draw_text(c, Style::Small, x + (control.w - tw) / 2,
                                  y + control.h - 26, b.as_str(), INK,
                                  self.arabic);
                    }
                    c.rounded_stroke(x, y, control.w, control.h, 14,
                                     if control.focused { ACCENT } else { WHITE },
                                     if control.focused { 235 } else { 80 });
                }
                procs::GUI_TOOLBAR => {
                    // The program's real buttons, text and/or its
                    // own image-list pictures: Flow blue glass, the
                    // checked or pressed button filled, the hot or
                    // keyboard button ringed, separators as real
                    // gaps, and no orange anywhere here -- a toolbar
                    // command is not a confirmation.
                    c.rounded_rect(x, y, control.w, control.h, 12,
                                   Color::hex(0x0b1730), 242);
                    for i in 0..procs::gui_toolbar_count(control) {
                        let (_, state, style, _, _, _) =
                            procs::gui_toolbar_button(control, i);
                        let r = procs::gui_toolbar_rect(control, i);
                        if r.2 == 0 { continue; }
                        let (bx, by, bw, bh) = (x + r.0, y + r.1, r.2, r.3);
                        if style == 1 {
                            c.rect_alpha(bx + bw / 2, by + 6, 1, bh - 12,
                                         WHITE, 90);
                            continue;
                        }
                        let usable = control.enabled && state & 4 != 0
                            && state & 0x10 == 0;
                        let filled = state & 3 != 0;
                        let hot = control.parts[3] == i as i32 + 1
                            || (control.focused && control.sel == i as i32);
                        c.rounded_rect(bx, by, bw, bh, 10,
                                       if filled && usable { ACCENT }
                                       else if hot && usable {
                                           Color::hex(0x1d3560)
                                       } else { Color::hex(0x16264a) },
                                       250);
                        if hot || state & 0x80 != 0 {
                            c.rounded_stroke(bx + 2, by + 2, bw - 4, bh - 4,
                                             8,
                                             if state & 0x80 != 0 { WHITE }
                                             else { ACCENT },
                                             if usable { 230 } else { 90 });
                        }
                        // A split drop-down button keeps its
                        // arrow strip at the right: a divider and
                        // a chevron, filled while its menu is up.
                        // The picture and label centre in what is
                        // left, the same split the press uses.
                        let arrow_w = procs::gui_toolbar_arrow(control, i);
                        let body_w = bw - arrow_w;
                        if arrow_w > 0 {
                            if state & 2 != 0 && usable {
                                c.rounded_rect(bx + body_w, by, arrow_w,
                                               bh, 10, ACCENT, 250);
                            }
                            c.rect_alpha(bx + body_w, by + 7, 1,
                                         bh - 14, WHITE,
                                         if usable { 110 } else { 50 });
                            let cx = bx + body_w + arrow_w / 2;
                            let cy = by + bh / 2;
                            c.triangle((cx - 5, cy - 3), (cx + 5, cy - 3),
                                       (cx, cy + 4),
                                       if usable { WHITE } else { MUTED },
                                       240);
                        }
                        let icon = procs::gui_toolbar_icon_size(slot, control, i);
                        let label = core::str::from_utf8(
                            procs::gui_toolbar_label(control, i)).unwrap_or("");
                        // Text rows off means pictures only, as on
                        // Windows; a button with no picture keeps
                        // its label so it never goes blank.
                        let show_text = !label.is_empty()
                            && (control.top > 0 || icon.is_none());
                        let icon_w = icon.as_ref().map_or(0, |v| v.0);
                        let t = if show_text {
                            fit_ascii(label, body_w - 18 - icon_w
                                      - if icon_w > 0 { 8 } else { 0 }, false)
                        } else { "" };
                        let rtl = rtl_text(t);
                        let text_w = if t.is_empty() { 0 }
                            else { text_width(Style::UiBold, t, rtl) };
                        let content_w = icon_w + text_w
                            + if icon_w > 0 && text_w > 0 { 8 } else { 0 };
                        let content_x = bx + (body_w - content_w) / 2;
                        if let Some((iw, ih, from_disabled)) = &icon {
                            let iy = by + (bh - ih) / 2;
                            for py in 0..*ih {
                                if iy + py < by + 2 || iy + py >= by + bh - 2 {
                                    continue;
                                }
                                for px in 0..*iw {
                                    let pixel = procs::gui_toolbar_icon_pixel(
                                        slot, control, i, px, py);
                                    let mut alpha = pixel >> 24;
                                    if alpha == 0 { continue; }
                                    if !usable && !from_disabled {
                                        alpha = alpha * 110 / 255;
                                    }
                                    c.blend(content_x + px, iy + py,
                                            Color::hex(pixel & 0xff_ffff),
                                            alpha);
                                }
                            }
                        }
                        if !t.is_empty() {
                            draw_text(c, Style::UiBold,
                                      content_x + icon_w
                                          + if icon_w > 0 { 8 } else { 0 },
                                      by + (bh - 22) / 2 + 1, t,
                                      if filled && usable {
                                          Color::hex(0x041630)
                                      } else if usable { WHITE } else { MUTED },
                                      rtl);
                        }
                    }
                    if procs::gui_toolbar_count(control) == 0 {
                        draw_text(c, Style::Ui, x + 16,
                                  y + (control.h - 22) / 2 + 1, "-",
                                  MUTED, false);
                    }
                    if control.spin_flags & 0x40 == 0 {
                        c.rect_alpha(x + 8, y + control.h - 3,
                                     control.w - 16, 1, WHITE, 70);
                    }
                    c.rounded_stroke(x, y, control.w, control.h, 12,
                                     if control.focused { ACCENT } else { WHITE },
                                     if control.focused { 235 } else { 80 });
                }
                procs::GUI_SCROLLBAR => draw_gui_scrollbar(c, control, x, y),
                _ => {
                    // STATIC: the program's text, no box of our own
                    let s = fit_ascii(text, control.w, false);
                    let rtl = control.rtl || rtl_text(s);
                    let at = if control.centered {
                        x + (control.w - text_width(Style::Ui, s, rtl)) / 2
                    } else if rtl {
                        x + control.w - text_width(Style::Ui, s, true)
                    } else {
                        x
                    };
                    draw_text(c, Style::Ui, at, text_y, s, INK, rtl);
                }
            }
        }
        // The window's own WS_HSCROLL/WS_VSCROLL bars, in the room
        // they took out of the client area.
        for which in 0..2 {
            if g.window_bar_present[which] && g.window_bars[which].visible {
                let bar = &g.window_bars[which];
                draw_gui_scrollbar(c, bar, g.x + bar.x, top + bar.y);
            }
        }
        // An open dropdown floats over the client area, as a combo
        // box's list does; its geometry is win32.rs's own, so the
        // row drawn is the row clicked.
        if let Some(control) = g.controls[..g.control_count].iter()
            .find(|c| c.visible && c.kind == procs::GUI_COMBO && c.open)
        {
            let (dy, rows) = procs::gui_combo_drop(control, g.client_h);
            let (x, y) = (g.x + control.x, top + dy);
            let h = rows as i32 * procs::GUI_ROW_H + 8;
            c.rounded_rect(x + 4, y + 8, control.w, h, 14, Color::hex(0x04030e), 150);
            c.rounded_rect(x, y, control.w, h, 14, Color::hex(0x101c38), 252);
            c.rounded_stroke(x, y, control.w, h, 14, ACCENT, 200);
            for row in 0..rows {
                let index = control.top + row;
                if index >= procs::gui_item_count(control) { break; }
                let ry = y + 4 + row as i32 * procs::GUI_ROW_H;
                if control.sel == index as i32 {
                    c.rounded_rect(x + 5, ry, control.w - 10, procs::GUI_ROW_H,
                                   8, ACCENT, 245);
                }
                let item = core::str::from_utf8(procs::gui_item(control, index))
                    .unwrap_or("");
                let s = fit_ascii(item, control.w - 32, false);
                let at = if rtl_text(s) {
                    x + control.w - 16 - text_width(Style::Ui, s, true)
                } else { x + 16 };
                draw_text(c, Style::Ui, at, ry + 4, s,
                          if control.sel == index as i32 {
                              Color::hex(0x041630)
                          } else { WHITE }, rtl_text(s));
            }
        }

        // An open date-time drop-down floats the same way: one real
        // month, geometry from win32.rs, today ringed, the chosen
        // day filled, days outside the program's range dimmed.
        if let Some(control) = g.controls[..g.control_count].iter()
            .find(|c| c.visible && c.kind == procs::GUI_DTP && c.open)
        {
            let (dx, dy, dw, dh) =
                procs::gui_dtp_drop(control, g.client_w, g.client_h);
            let (x, y) = (g.x + dx, top + dy);
            c.rounded_rect(x + 4, y + 8, dw, dh, 14, Color::hex(0x04030e), 150);
            c.rounded_rect(x, y, dw, dh, 14, Color::hex(0x101c38), 252);
            c.rounded_stroke(x, y, dw, dh, 14, ACCENT, 200);
            c.rounded_rect(x + 3, y + 3, dw - 6, 41, 11,
                           Color::hex(0x16264a), 250);
            for (bx, left) in [(x + 26, true), (x + dw - 26, false)] {
                let by = y + 22;
                let tip = if left { bx - 6 } else { bx + 6 };
                let back = if left { bx + 5 } else { bx - 5 };
                c.line(back, by - 8, tip, by, 3, ACCENT, 255);
                c.line(tip, by, back, by + 8, 3, ACCENT, 255);
            }
            let (vy, vm) = procs::gui_dtp_view(control);
            let (en, ar) = MONTHS[(vm.clamp(1, 12) - 1) as usize];
            let mut title = Buf::new();
            title.s(if self.arabic { ar } else { en })
                .s("  ").n(vy.max(0) as u64);
            let tw = text_width(Style::UiBold, title.as_str(), self.arabic);
            draw_text(c, Style::UiBold, x + (dw - tw) / 2, y + 10,
                      title.as_str(), WHITE, self.arabic);
            let cw = (dw - 20) / 7;
            for i in 0..7 {
                let (en, _) = WEEKDAYS[i as usize];
                // The drop-down's cells are narrower than the
                // calendar's: short Arabic weekday names there.
                let ar = ["أحد", "اثن", "ثلا", "أرب", "خمي", "جمع",
                          "سبت"][i as usize];
                let tw = label_width(self.arabic, Style::SmallBold, en, ar);
                label(c, self.arabic, Style::SmallBold,
                      x + 10 + i * cw + (cw - tw) / 2, y + 50, en, ar, MUTED);
            }
            let v = procs::gui_dtp_value(control);
            let chosen = (v[0], v[1], v[2]);
            let today = procs::gui_dtp_today();
            for i in 0..42 {
                let (cx, cy, cw, ch, d) = procs::gui_dtp_cell(control, dw, i);
                let allowed = procs::gui_dtp_date_allowed(control, d);
                if d == chosen && !procs::gui_dtp_none(control) {
                    c.rounded_rect(x + cx + 3, y + cy + 3, cw - 6, ch - 6,
                                   10, ACCENT, 250);
                } else if d.1 == vm && d.0 == vy {
                    c.rounded_rect(x + cx + 3, y + cy + 3, cw - 6, ch - 6,
                                   10, WHITE, 14);
                }
                if d == today {
                    c.rounded_stroke(x + cx + 3, y + cy + 3, cw - 6,
                                     ch - 6, 10, ACCENT, 255);
                }
                let mut b = Buf::new();
                b.n(d.2.max(0) as u64);
                let tw = text_width(Style::UiBold, b.as_str(), false);
                draw_text(c, Style::UiBold, x + cx + (cw - tw) / 2,
                          y + cy + (ch - 22) / 2 + 1, b.as_str(),
                          if d == chosen && !procs::gui_dtp_none(control) {
                              Color::hex(0x041630)
                          } else if !allowed || d.1 != vm || d.0 != vy {
                              MUTED
                          } else { WHITE }, false);
            }
        }

        // The program's own menu bar, when it made one: it took its
        // height out of the client area in win32.rs, and an open
        // popup (and submenu) floats over the client area here.
        if g.menu_h > 0 {
            let oy = g.y + TITLE_H;
            c.rounded_rect(g.x + 8, oy + 2, g.w - 16, g.menu_h - 4, 10,
                           Color::hex(0x0b1730), 235);
            for i in 0..g.menu_bar_count {
                let item = &g.menu_bar[i];
                let (rx, ry, rw, rh) =
                    procs::gui_menu_bar_rect(&g.menu_bar[..g.menu_bar_count], i);
                let enabled = item.flags & 0x0003 == 0;
                let lit = g.menu_open == i as i32;
                if lit {
                    c.rounded_rect(g.x + rx, oy + ry, rw, rh, 8, ACCENT, 245);
                }
                let text = core::str::from_utf8(&item.text[..item.len]).unwrap_or("");
                let label = text.split('\t').next().unwrap_or(text);
                let tw = text_width(Style::Ui, label, rtl_text(label));
                draw_text(c, Style::Ui, g.x + rx + (rw - tw) / 2, oy + ry + 5,
                          label,
                          if !enabled { MUTED }
                          else if lit { Color::hex(0x041630) } else { INK },
                          rtl_text(label));
            }
            if g.menu_open >= 0 && g.menu_popup_count > 0 {
                draw_gui_menu_popup(c, g.x, oy, procs::gui_menu_popup_rect(&g),
                                    &g.menu_popup[..g.menu_popup_count], g.menu_hot);
                if g.menu_sub_open >= 0 && g.menu_sub_count > 0 {
                    draw_gui_menu_popup(c, g.x, oy, procs::gui_menu_sub_rect(&g),
                                        &g.menu_sub[..g.menu_sub_count],
                                        g.menu_sub_hot);
                }
            }
        }

        if g.context_count > 0 {
            // Screen coordinates of its own, over the window and
            // whatever it was clamped against.
            draw_gui_menu_popup(c, 0, 0, g.context_rect,
                                &g.context[..g.context_count], g.context_hot);
        }
        if let Some(tip) = g.tooltip {
            // The toolbar tooltip the program's own text made:
            // Flow blue glass under its button, above it when
            // the bar sits at the window's bottom, clamped
            // inside the frame.  No orange: a tip confirms
            // nothing.
            let text = core::str::from_utf8(&tip.text[..tip.len])
                .unwrap_or("");
            let rtl = rtl_text(text);
            let tw = text_width(Style::Ui, text, rtl);
            let w = (tw + 28).clamp(60, g.w - 16);
            let h = 36;
            let tx = (g.x + tip.x + (tip.w - w) / 2)
                .clamp(g.x + 8, g.x + g.w - w - 8);
            let below = top + tip.y + tip.h + 8;
            let ty = if below + h <= g.y + g.h - 6 { below }
                else { top + tip.y - h - 8 };
            c.rounded_rect(tx + 4, ty + 6, w, h, 10,
                           Color::hex(0x04030e), 140);
            c.rounded_rect(tx, ty, w, h, 10, Color::hex(0x14234a), 252);
            c.rounded_stroke(tx, ty, w, h, 10, ACCENT, 220);
            let at = if rtl { tx + w - 14 - tw } else { tx + 14 };
            draw_text(c, Style::Ui, at, ty + 7, text, WHITE, rtl);
        }
        if let Some(d) = g.dialog {
            // The common file dialog, modal over its window: the
            // real folder, its folders and filtered files, a name
            // field, filter choice and Cancel beside the orange
            // confirm.  Geometry is win32.rs's own.
            c.rounded_rect(g.x + 2, top, g.w - 4, g.h - TITLE_H - g.menu_h - 2,
                           20, Color::hex(0x04030e), 150);
            let r = procs::gui_dialog_rect(&g);
            let (x, y, w, h) = (g.x + r.0, top + r.1, r.2, r.3);
            let parts = procs::gui_dialog_parts((x, y, w, h));
            c.rounded_rect(x + 5, y + 10, w, h, 18, Color::hex(0x04030e), 140);
            c.rounded_rect(x, y, w, h, 18, Color::hex(0x14234a), 252);
            c.rounded_stroke(x, y, w, h, 18, ACCENT, 190);
            let title = core::str::from_utf8(&d.title[..d.title_len]).unwrap_or("");
            draw_text(c, Style::UiBold, x + 20, y + 14, title, WHITE, false);
            let mut where_ = [0u8; 72];
            where_[..3].copy_from_slice(b"C:\\");
            for (i, &b) in d.path[..d.path_len].iter().enumerate() {
                where_[3 + i] = if b == b'/' { b'\\' } else { b };
            }
            let where_ = core::str::from_utf8(&where_[..3 + d.path_len]).unwrap_or("C:");
            c.rounded_rect(x + 18, y + 46, w - 130, 34, 9, Color::hex(0x05050f), 225);
            draw_text(c, Style::Ui, x + 30, y + 53,
                      fit_ascii(where_, w - 154, false), INK, false);
            let up = parts[5];
            c.rounded_rect(up.0, up.1, up.2, up.3, 9,
                           if d.path_len > 0 { BUTTON } else { Color::hex(0x2b3d5c) },
                           240);
            draw_text(c, Style::UiBold, up.0 + 30, up.1 + 7, "Up",
                      if d.path_len > 0 { Color::hex(0x041630) } else { MUTED }, false);
            let list = parts[0];
            c.rounded_rect(list.0, list.1, list.2, list.3, 12,
                           Color::hex(0x05050f), 235);
            c.rounded_stroke(list.0, list.1, list.2, list.3, 12, WHITE, 70);
            let rows = ((list.3 - 8) / procs::GUI_DIALOG_ROW).max(1) as usize;
            for row in 0..rows {
                let at = d.top + row;
                if at >= d.count { break; }
                let e = &d.entries[at];
                let ry = list.1 + 4 + row as i32 * procs::GUI_DIALOG_ROW;
                let lit = d.sel == at as i32;
                if lit {
                    c.rounded_rect(list.0 + 5, ry, list.2 - 10,
                                   procs::GUI_DIALOG_ROW, 8, ACCENT, 245);
                }
                let ink = if lit { Color::hex(0x041630) } else { WHITE };
                if e.directory {
                    c.rounded_rect(list.0 + 14, ry + 8, 24, 16, 4,
                                   if lit { ink } else { ACCENT }, 255);
                    c.rounded_rect(list.0 + 14, ry + 5, 11, 6, 3,
                                   if lit { ink } else { ACCENT }, 255);
                } else {
                    c.rounded_rect(list.0 + 18, ry + 5, 16, 20, 3,
                                   if lit { ink } else { INK }, 230);
                }
                let name = core::str::from_utf8(&e.name[..e.len]).unwrap_or("");
                draw_text(c, Style::Ui, list.0 + 50, ry + 5,
                          fit_ascii(name, list.2 - 170, false), ink, false);
                if !e.directory {
                    let mut size = [0u8; 24];
                    let mut n = 0;
                    let mut v = e.size;
                    let mut digits = [0u8; 12];
                    let mut m = 0;
                    if v == 0 { digits[m] = b'0'; m += 1; }
                    while v > 0 { digits[m] = b'0' + (v % 10) as u8; m += 1; v /= 10; }
                    while m > 0 { m -= 1; size[n] = digits[m]; n += 1; }
                    size[n] = b' '; size[n + 1] = b'B';
                    let size = core::str::from_utf8(&size[..n + 2]).unwrap_or("");
                    let sw = text_width(Style::Small, size, false);
                    draw_text(c, Style::Small, list.0 + list.2 - 18 - sw, ry + 8,
                              size, if lit { ink } else { MUTED }, false);
                }
            }
            if d.count == 0 {
                draw_text(c, Style::Ui, list.0 + 18, list.1 + 14,
                          "Nothing here matches.", MUTED, false);
            }
            if d.error_len > 0 {
                let why = core::str::from_utf8(&d.error[..d.error_len]).unwrap_or("");
                draw_text(c, Style::Ui, x + 20, y + h - 124, why,
                          Color::hex(0xffb59d), false);
            } else if d.truncated {
                draw_text(c, Style::Small, x + 20, y + h - 122,
                          "First 64 entries shown.", MUTED, false);
            }
            let field = parts[1];
            c.rounded_rect(field.0, field.1, field.2, field.3, 10,
                           Color::hex(0x05050f), 240);
            c.rounded_stroke(field.0, field.1, field.2, field.3, 10, ACCENT, 210);
            let name = core::str::from_utf8(&d.name[..d.name_len]).unwrap_or("");
            let shown = fit_ascii(name, field.2 - 36, false);
            draw_text(c, Style::Ui, field.0 + 14, field.1 + 9, shown, WHITE, false);
            let caret = field.0 + 16 + text_width(Style::Ui, shown, false);
            c.rect_alpha(caret, field.1 + 8, 2, 22, ACCENT, 255);
            let labels: [&str; 3] = [
                if d.filter_count > 0 {
                    core::str::from_utf8(
                        &d.filters[d.filter].label[..d.filters[d.filter].label_len])
                        .unwrap_or("Files")
                } else { "All files" },
                "Cancel",
                if d.overwrite { "Replace" } else if d.save { "Save" } else { "Open" },
            ];
            for (i, label) in labels.iter().enumerate() {
                let b = parts[i + 2];
                c.rounded_rect(b.0, b.1, b.2, b.3, 10,
                               if i == 2 { CONFIRM }
                               else if i == 0 { Color::hex(0x0b1730) }
                               else { BUTTON }, 242);
                if i == 0 {
                    c.rounded_stroke(b.0, b.1, b.2, b.3, 10, ACCENT, 170);
                }
                let shown = fit_ascii(label, b.2 - 20, true);
                let tw = text_width(Style::UiBold, shown, false);
                draw_text(c, Style::UiBold, b.0 + (b.2 - tw) / 2, b.1 + 8, shown,
                          if i == 0 { INK } else { Color::hex(0x041630) }, false);
            }
        }
        if let Some(d) = g.color {
            // The common colour dialog, modal over its window: the
            // swatches are the person's own colours, the chrome
            // stays Flow blue and only OK is the orange confirm.
            // Geometry is win32.rs's own.
            c.rounded_rect(g.x + 2, top, g.w - 4, g.h - TITLE_H - g.menu_h - 2,
                           20, Color::hex(0x04030e), 150);
            let r = procs::gui_color_rect(&g);
            let r = (g.x + r.0, top + r.1, r.2, r.3);
            let (x, y, w, h) = r;
            c.rounded_rect(x + 5, y + 10, w, h, 18, Color::hex(0x04030e), 140);
            c.rounded_rect(x, y, w, h, 18, Color::hex(0x14234a), 252);
            c.rounded_stroke(x, y, w, h, 18, ACCENT, 190);
            draw_text(c, Style::UiBold, x + 20, y + 13, "Color", WHITE, false);
            draw_text(c, Style::Small, x + 20, y + 40, "Basic colors", MUTED, false);
            draw_text(c, Style::Small, x + 20, y + 206, "Custom colors", MUTED, false);
            for i in 0..32 {
                let b = procs::gui_color_swatch(r, i, false);
                c.rounded_rect(b.0, b.1, b.2, b.3, 6,
                               Color::hex(procs::GUI_COLORS[i]), 255);
                c.rounded_stroke(b.0, b.1, b.2, b.3, 6,
                                 if procs::GUI_COLORS[i] == d.color { WHITE }
                                 else { Color::hex(0x0b1730) }, 230);
            }
            for i in 0..16 {
                let b = procs::gui_color_swatch(r, i, true);
                c.rounded_rect(b.0, b.1, b.2, b.3, 6,
                               Color::hex(d.custom[i]), 255);
                c.rounded_stroke(b.0, b.1, b.2, b.3, 6,
                                 if i == d.slot { ACCENT }
                                 else { Color::hex(0x0b1730) }, 230);
            }
            let pv = procs::gui_color_preview(r);
            c.rounded_rect(pv.0, pv.1, pv.2, pv.3, 12, Color::hex(d.color), 255);
            c.rounded_stroke(pv.0, pv.1, pv.2, pv.3, 12, WHITE, 180);
            let mut line = [0u8; 40];
            let mut n = 0;
            append_bytes(&mut line, &mut n, b"RGB ");
            for (i, shift) in [16, 8, 0].iter().enumerate() {
                if i > 0 { append_bytes(&mut line, &mut n, b", "); }
                append_num(&mut line, &mut n, ((d.color >> shift) & 0xff) as u64);
            }
            let shown = core::str::from_utf8(&line[..n]).unwrap_or("");
            draw_text(c, Style::Ui, pv.0, pv.1 + pv.3 + 10, shown, INK, false);
            let mut hex = [0u8; 8];
            hex[0] = b'#';
            for i in 0..6 {
                let v = ((d.color >> (20 - i * 4)) & 15) as u8;
                hex[1 + i] = if v < 10 { b'0' + v } else { b'A' + v - 10 };
            }
            let shown = core::str::from_utf8(&hex[..7]).unwrap_or("");
            draw_text(c, Style::UiBold, pv.0, pv.1 + pv.3 + 36, shown, WHITE, false);
            if d.full {
                for (i, (label, shift)) in
                    [("R", 16), ("G", 8), ("B", 0)].iter().enumerate()
                {
                    let t = procs::gui_color_slider(r, i);
                    let v = ((d.color >> shift) & 0xff) as i32;
                    draw_text(c, Style::UiBold, x + 24, t.1, label, INK, false);
                    c.rounded_rect(t.0, t.1 + 7, t.2, 6, 3,
                                   Color::hex(0x05050f), 235);
                    c.rounded_rect(t.0, t.1 + 7, t.2 * v / 255, 6, 3, ACCENT, 255);
                    c.circle(t.0 + t.2 * v / 255, t.1 + 10, 9, ACCENT, 255);
                    c.circle(t.0 + t.2 * v / 255, t.1 + 10, 5, WHITE, 255);
                    let mut num = [0u8; 8];
                    let mut m = 0;
                    append_num(&mut num, &mut m, v as u64);
                    let shown = core::str::from_utf8(&num[..m]).unwrap_or("");
                    draw_text(c, Style::Ui, t.0 + t.2 + 16, t.1, shown, INK, false);
                }
            }
            let buttons = procs::gui_color_buttons(r);
            for (i, label) in ["Add custom", "Cancel", "OK"].iter().enumerate() {
                if i == 0 && !d.full { continue; }
                let b = buttons[i];
                c.rounded_rect(b.0, b.1, b.2, b.3, 10,
                               if i == 2 { CONFIRM } else { BUTTON }, 242);
                let tw = text_width(Style::UiBold, label, false);
                draw_text(c, Style::UiBold, b.0 + (b.2 - tw) / 2, b.1 + 9, label,
                          Color::hex(0x041630), false);
            }
            let _ = h;
        }
        if let Some(d) = g.font {
            // The common font dialog, modal over its window: the two
            // faces Flow really draws, four styles, sixteen sizes,
            // effects when the program asked, and a preview drawn by
            // the GDI font engine itself.  The chrome stays Flow blue
            // and only OK is the orange confirm.  Geometry is
            // win32.rs's own.
            c.rounded_rect(g.x + 2, top, g.w - 4, g.h - TITLE_H - g.menu_h - 2,
                           20, Color::hex(0x04030e), 150);
            let r = procs::gui_font_rect(&g);
            let r = (g.x + r.0, top + r.1, r.2, r.3);
            let (x, y, w, h) = r;
            c.rounded_rect(x + 5, y + 10, w, h, 18, Color::hex(0x04030e), 140);
            c.rounded_rect(x, y, w, h, 18, Color::hex(0x14234a), 252);
            c.rounded_stroke(x, y, w, h, 18, ACCENT, 190);
            draw_text(c, Style::UiBold, x + 20, y + 13, "Font", WHITE, false);
            draw_text(c, Style::Small, x + 20, y + 42, "Font", MUTED, false);
            let style_x = procs::gui_font_row(r, true, 0).0;
            draw_text(c, Style::Small, style_x, y + 42, "Style", MUTED, false);
            draw_text(c, Style::Small, x + 20, y + 212, "Size", MUTED, false);
            let row = |b: (i32, i32, i32, i32), label: &str, lit: bool, dead: bool| {
                c.rounded_rect(b.0, b.1, b.2, b.3, 9,
                               if lit { ACCENT } else { Color::hex(0x0b1730) }, 245);
                if !lit {
                    c.rounded_stroke(b.0, b.1, b.2, b.3, 9, ACCENT, 90);
                }
                draw_text(c, Style::Ui, b.0 + 14, b.1 + 6, label,
                          if dead { Color::hex(0x54678a) }
                          else if lit { Color::hex(0x041630) } else { INK }, false);
            };
            for (i, label) in ["Noto Sans", "Noto Sans Mono"].iter().enumerate() {
                row(procs::gui_font_row(r, false, i), label, d.face == i,
                    d.fixed && i == 0);
            }
            for (i, label) in ["Regular", "Bold", "Italic", "Bold Italic"]
                .iter().enumerate()
            {
                row(procs::gui_font_row(r, true, i), label, d.style == i, false);
            }
            for (i, &size) in procs::GUI_FONT_SIZES.iter().enumerate() {
                let b = procs::gui_font_chip(r, i);
                let lit = d.point == size;
                let dead = !(d.min..=d.max).contains(&size);
                c.rounded_rect(b.0, b.1, b.2, b.3, 9,
                               if lit { ACCENT } else { Color::hex(0x0b1730) }, 245);
                if !lit { c.rounded_stroke(b.0, b.1, b.2, b.3, 9, ACCENT, 90); }
                let mut num = [0u8; 8];
                let mut m = 0;
                append_num(&mut num, &mut m, size as u64);
                let shown = core::str::from_utf8(&num[..m]).unwrap_or("");
                let tw = text_width(Style::Ui, shown, false);
                draw_text(c, Style::Ui, b.0 + (b.2 - tw) / 2, b.1 + 6, shown,
                          if dead { Color::hex(0x54678a) }
                          else if lit { Color::hex(0x041630) } else { INK }, false);
            }
            if d.effects {
                for (i, (label, on)) in
                    [("Underline", d.underline), ("Strike-out", d.strike)]
                        .iter().enumerate()
                {
                    let b = procs::gui_font_check(r, i);
                    c.rounded_rect(b.0, b.1 + 6, 22, 22, 6,
                                   if *on { ACCENT } else { Color::hex(0x0b1730) }, 255);
                    c.rounded_stroke(b.0, b.1 + 6, 22, 22, 6, ACCENT, 160);
                    if *on {
                        c.line(b.0 + 5, b.1 + 17, b.0 + 10, b.1 + 22, 3,
                               Color::hex(0x041630), 255);
                        c.line(b.0 + 10, b.1 + 22, b.0 + 18, b.1 + 11, 3,
                               Color::hex(0x041630), 255);
                    }
                    draw_text(c, Style::Ui, b.0 + 32, b.1 + 7, label, INK, false);
                }
                for i in 0..8 {
                    let b = procs::gui_font_swatch(r, i);
                    c.rounded_rect(b.0, b.1, b.2, b.3, 6,
                                   Color::hex(procs::GUI_FONT_COLORS[i]), 255);
                    c.rounded_stroke(b.0, b.1, b.2, b.3, 6,
                                     if procs::GUI_FONT_COLORS[i] == d.color { WHITE }
                                     else { Color::hex(0x0b1730) }, 230);
                }
            }
            let pv = procs::gui_font_preview_rect(r, d.effects);
            let strip = procs::gui_font_preview(&d, pv.2, pv.3);
            for py in 0..pv.3 {
                let at = py as usize * procs::GUI_BITMAP_STRIDE;
                for px in 0..pv.2 {
                    c.pixel(pv.0 + px, pv.1 + py,
                            Color::hex(strip[at + px as usize] & 0xff_ffff));
                }
            }
            c.rounded_stroke(pv.0, pv.1, pv.2, pv.3, 12, ACCENT, 140);
            let buttons = procs::gui_font_buttons(r);
            for (i, label) in ["Cancel", "OK"].iter().enumerate() {
                let b = buttons[i];
                c.rounded_rect(b.0, b.1, b.2, b.3, 10,
                               if i == 1 { CONFIRM } else { BUTTON }, 242);
                let tw = text_width(Style::UiBold, label, false);
                draw_text(c, Style::UiBold, b.0 + (b.2 - tw) / 2, b.1 + 9, label,
                          Color::hex(0x041630), false);
            }
            let _ = h;
        }
        if let Some(d) = g.find {
            // The modeless common find/replace dialog over the lower
            // corner of its owner, which stays alive around it: no
            // dimming, because nothing here is modal.  Flow blue,
            // and only Find next, the confirm, is orange.  Geometry
            // is win32.rs's own, so what is drawn is what is clicked.
            let r = procs::gui_find_rect(&g, &d);
            let r = (g.x + r.0, top + r.1, r.2, r.3);
            let (x, y, w, h) = r;
            c.rounded_rect(x + 5, y + 10, w, h, 18, Color::hex(0x04030e), 140);
            c.rounded_rect(x, y, w, h, 18, Color::hex(0x14234a), 252);
            c.rounded_stroke(x, y, w, h, 18,
                             if d.focused { ACCENT } else { Color::hex(0x35507e) },
                             210);
            draw_text(c, Style::UiBold, x + 20, y + 13,
                      if d.replace { "Replace" } else { "Find" }, WHITE, false);
            for i in 0..if d.replace { 2 } else { 1 } {
                let b = procs::gui_find_field(r, i);
                draw_text(c, Style::Small, b.0, b.1 - 20,
                          if i == 0 { "Find what" } else { "Replace with" },
                          MUTED, false);
                c.rounded_rect(b.0, b.1, b.2, b.3, 10, Color::hex(0x0b1730), 250);
                c.rounded_stroke(b.0, b.1, b.2, b.3, 10,
                                 if d.focused && d.field == i { ACCENT }
                                 else { Color::hex(0x35507e) }, 200);
                let shown = if i == 0 {
                    core::str::from_utf8(&d.find[..d.find_len]).unwrap_or("")
                } else {
                    core::str::from_utf8(&d.with[..d.with_len]).unwrap_or("")
                };
                let shown = fit_ascii(shown, b.2 - 34, false);
                draw_text(c, Style::Ui, b.0 + 14, b.1 + 9, shown, INK, false);
                if d.focused && d.field == i {
                    let cx = b.0 + 16 + text_width(Style::Ui, shown, false);
                    c.rect_alpha(cx, b.1 + 8, 2, b.3 - 16, ACCENT, 255);
                }
            }
            for (i, (label, on)) in
                [("Down", d.down), ("Match case", d.match_case),
                 ("Whole word", d.whole)].iter().enumerate()
            {
                if d.hidden & (1 << i) != 0 { continue; }
                let dead = d.disabled & (1 << i) != 0;
                let b = procs::gui_find_check(r, d.replace, i);
                c.rounded_rect(b.0, b.1 + 6, 22, 22, 6,
                               if *on && !dead { ACCENT }
                               else { Color::hex(0x0b1730) }, 255);
                c.rounded_stroke(b.0, b.1 + 6, 22, 22, 6, ACCENT, 160);
                if *on {
                    c.line(b.0 + 5, b.1 + 17, b.0 + 10, b.1 + 22, 3,
                           Color::hex(0x041630), 255);
                    c.line(b.0 + 10, b.1 + 22, b.0 + 18, b.1 + 11, 3,
                           Color::hex(0x041630), 255);
                }
                draw_text(c, Style::Ui, b.0 + 30, b.1 + 7, label,
                          if dead { Color::hex(0x54678a) } else { INK }, false);
            }
            let labels: [&str; 4] = if d.replace {
                ["Find next", "Replace", "Replace all", "Close"]
            } else { ["Find next", "Close", "", ""] };
            for (i, label) in labels.iter().enumerate() {
                let b = procs::gui_find_buttons(r, d.replace)[i];
                if b.2 == 0 { continue; }
                c.rounded_rect(b.0, b.1, b.2, b.3, 10,
                               if i == 0 { CONFIRM } else { BUTTON }, 242);
                let tw = text_width(Style::UiBold, label, false);
                draw_text(c, Style::UiBold, b.0 + (b.2 - tw) / 2, b.1 + 9, label,
                          Color::hex(0x041630), false);
            }
            let _ = h;
        }
        if let Some(m) = g.message_box {
            // The owner is modal and dimmed; caption, text and the one
            // OK button are the program's MessageBoxA(MB_OK).
            c.rounded_rect(
                g.x + 2,
                top,
                g.w - 4,
                g.h - TITLE_H - g.menu_h - 2,
                20,
                Color::hex(0x04030e),
                150,
            );
            let (x, y) = (g.x + m.x, top + m.y);
            c.rounded_rect(x + 5, y + 10, m.w, m.h, 18, Color::hex(0x04030e), 140);
            c.rounded_rect(x, y, m.w, m.h, 18, Color::hex(0x1d1d3d), 252);
            c.rounded_stroke(x, y, m.w, m.h, 18, WHITE, 130);
            let caption = core::str::from_utf8(&m.caption[..m.caption_len]).unwrap_or("");
            let caption = fit_ascii(caption, m.w - 40, true);
            let tw = text_width(Style::UiBold, caption, rtl_text(caption));
            draw_text(
                c,
                Style::UiBold,
                x + (m.w - tw) / 2,
                y + 16,
                caption,
                WHITE,
                rtl_text(caption),
            );
            c.rect_alpha(x + 18, y + 48, m.w - 36, 1, WHITE, 36);
            let text = core::str::from_utf8(&m.text[..m.text_len]).unwrap_or("");
            let text = fit_ascii(text, m.w - 40, false);
            let tw = text_width(Style::Ui, text, rtl_text(text));
            draw_text(c, Style::Ui, x + (m.w - tw) / 2, y + 64, text, INK,
                      rtl_text(text));
            // An Arabic box answers in Arabic, as a localized one does.
            let labels: [&str; 2] = if rtl_text(text) || rtl_text(caption) {
                if m.yesno { ["نعم", "لا"] } else { ["حسنا", ""] }
            } else if m.yesno { ["Yes", "No"] } else { ["OK", ""] };
            for (i, (bx, by, bw, bh)) in
                procs::modal_buttons(x, y, m.w, m.h, m.yesno).into_iter().enumerate()
            {
                if bw == 0 { continue; }
                let pressed = m.pressed == i as u8 + 1;
                let confirm = (i == 1) == m.default_no;
                c.rounded_rect(bx, by, bw, bh, 11,
                    if confirm {
                        if pressed { Color::hex(0xc85914) } else { CONFIRM }
                    } else if pressed { Color::hex(0x146cc8) } else { BUTTON }, 240);
                let tw = text_width(Style::UiBold, labels[i], rtl_text(labels[i]));
                draw_text(c, Style::UiBold, bx + (bw - tw) / 2,
                    by + 9 + i32::from(pressed), labels[i], Color::hex(0x041630),
                    rtl_text(labels[i]));
            }
        }
        c.set_clip(None);
    }

    /// The glass bar itself, shared by the desktop and the lock
    /// screen.  No notch: the author asked for it, saw it, and asked
    /// for it gone (2026-12-13), with the old centred keyboard
    /// pill back in its place.
    fn draw_bar_glass(&self, c: &Canvas, locked: bool) {
        if locked {
            // The lock sky is pale, so its glass is too: a whisper
            // of white over the blur, not the desktop's navy.  A
            // little taller than the desktop bar, because the lock
            // edges carry weather, date, network, battery and time.
            c.frosted_rect(0, 0, self.width, 44, 0, Color::hex(0xdff2f8), 72, 0);
            // Lit top edge, bright seam, then a shadow that
            // feathers into the sky instead of ending in a line.
            c.rect_alpha(0, 0, self.width, 1, WHITE, 150);
            c.rect_alpha(0, 44, self.width, 1, WHITE, 140);
            for dy in 0..14 {
                c.rect_alpha(
                    0,
                    45 + dy,
                    self.width,
                    1,
                    Color::hex(0x1a538e),
                    (34 - dy * 2).max(0) as u32,
                );
            }
        } else {
            c.frosted_rect(0, 0, self.width, 34, 0, Color::hex(0x081630), 96, 0);
            c.rect_alpha(0, 34, self.width, 1, CYAN, 46);
        }
    }

    /// The network mark, from the e1000 driver's own state: cyan
    /// nodes only with a link and an address, quiet grey when the
    /// card is there without one, and nothing at all without a card.
    /// Nodes, not radio arcs -- this is a wired card.  This is the
    /// lock bar's agreed mark (and the narrow desktop fallback).
    fn draw_network_mark(&self, c: &Canvas, cx: i32, cy: i32) {
        let n = net::status();
        if !n.present {
            return;
        }
        let ink = if n.link && n.ip != [0; 4] {
            CYAN
        } else {
            MUTED
        };
        for (dx, dy) in [(0, -8), (-8, 6), (8, 6)] {
            c.line(cx, cy, cx + dx, cy + dy, 2, ink, 200);
            c.circle(cx + dx, cy + dy, 3, ink, 255);
        }
        c.circle(cx, cy, 3, WHITE, 255);
    }

    /// The desktop bar's right-hand status icons, in the order and
    /// shape of the picture the author sent on 2026-12-14: network
    /// arcs, speaker, battery, a hairline, then the date and time.
    /// The arcs are lit only by the e1000 driver's own link and
    /// address (there is no Wi-Fi driver yet), the speaker only by
    /// a ready HD Audio output, and the battery is an empty outline
    /// with a dash because no AML battery is read -- no level or
    /// percentage is invented.  Desktop only: the lock bar keeps
    /// its agreed wired mark untouched.
    fn draw_desktop_status_icons(&self, c: &Canvas, clock_x: i32) {
        let n = net::status();
        let net_ink = if n.present && n.link && n.ip != [0; 4] {
            WHITE
        } else {
            MUTED
        };
        let cx = clock_x - 118;
        for r in [6i32, 10, 14] {
            for dy in -r..=0 {
                for dx in -r..=r {
                    let d2 = dx * dx + dy * dy;
                    if d2 >= (r - 1) * (r - 1)
                        && d2 <= (r + 1) * (r + 1)
                        && dx.abs() * 2 <= -dy * 3 + 2
                    {
                        c.blend(cx + dx, 25 + dy, net_ink, 255);
                    }
                }
            }
        }
        c.circle(cx, 25, 2, net_ink, 255);

        let sound_ink = if audio::status().ready { WHITE } else { MUTED };
        let sx = clock_x - 92;
        c.rounded_rect(sx, 14, 5, 7, 1, sound_ink, 255);
        for dy in -8i32..=8 {
            let reach = 8 - dy.abs() / 2;
            for dx in 0..=reach {
                if dx * 2 >= dy.abs() - 2 {
                    c.blend(sx + 4 + dx, 17 + dy, sound_ink, 255);
                }
            }
        }
        for r in [6i32, 10] {
            for dy in -r..=r {
                for dx in 0..=r {
                    let d2 = dx * dx + dy * dy;
                    if d2 >= (r - 1) * (r - 1) && d2 <= (r + 1) * (r + 1) && dy.abs() <= dx + 2 {
                        c.blend(sx + 10 + dx, 17 + dy, sound_ink, 255);
                    }
                }
            }
        }

        let bx = clock_x - 48;
        c.rounded_stroke(bx, 10, 27, 15, 4, WHITE, 240);
        c.rounded_rect(bx + 29, 14, 3, 7, 1, WHITE, 220);
        c.line(bx + 9, 17, bx + 18, 17, 2, Color::hex(0xd6ecf7), 230);
        c.rect_alpha(clock_x - 9, 8, 1, 19, WHITE, 70);
    }

    fn draw_menu(&self, c: &Canvas) {
        self.draw_bar_glass(c, false);
        flow_mark(c, 14, 7, 20);
        // Fixed slots, because these are buttons now: the same
        // rectangles click() tests, in either language.
        for (menu, (en, ar)) in [
            ("Flow", "Flow"),
            ("Apps", "البرامج"),
            ("Window", "النافذة"),
            ("Search", "بحث"),
        ]
        .iter()
        .enumerate()
        {
            let (rx, ry, rw, rh) = Self::menu_rect(menu as u8);
            if self.menu_open == Some(menu as u8) || (menu == 3 && self.search_open) {
                c.rounded_rect(rx + 2, 4, rw - 4, 27, 9, ACCENT, 120);
                c.rounded_stroke(rx + 2, 4, rw - 4, 27, 9, CYAN, 130);
            } else if inside(self.cursor_x, self.cursor_y, rx, ry, rw, rh) {
                c.rounded_rect(rx + 2, 4, rw - 4, 27, 9, WHITE, 30);
            }
            label(
                c,
                self.arabic,
                if menu == 0 { Style::UiBold } else { Style::Ui },
                if menu == 0 { 44 } else { rx + 12 },
                7,
                en,
                ar,
                if menu == 0 { WHITE } else { INK },
            );
        }
        // The old centred keyboard pill, in the same rectangle
        // click() tests.
        self.draw_language_pill(c, 5);
        // The divider inside the desktop pill in the author's
        // picture, drawn here so the shared lock pill is untouched.
        c.rect_alpha(self.width / 2, 9, 1, 17, WHITE, 64);
        let clock = bar_clock(self.arabic, self.width >= 960);
        let w = text_width(Style::Ui, clock.as_str(), self.arabic);
        let clock_x = self.width - 18 - w;
        if clock_x - 136 > self.width / 2 + 60 {
            self.draw_desktop_status_icons(c, clock_x);
        } else {
            self.draw_network_mark(c, clock_x - 24, 17);
        }
        draw_text(c, Style::Ui, clock_x, 7, clock.as_str(), WHITE, self.arabic);
    }

    fn draw_dropdown(&self, c: &Canvas) {
        let Some(menu) = self.menu_open else { return };
        let items = Self::menu_items(menu);
        let (x, _, _, _) = Self::menu_rect(menu);
        let (y, w, h) = (38, 250, 12 + items.len() as i32 * 36);
        glass_panel(c, x, y, w, h, 18, 250, false);
        for (i, (en, ar)) in items.iter().enumerate() {
            let iy = y + 6 + i as i32 * 36;
            if inside(self.cursor_x, self.cursor_y, x + 6, iy, w - 12, 36) {
                c.rounded_gradient(
                    x + 6,
                    iy,
                    w - 12,
                    36,
                    11,
                    Color::hex(0x2b88e8),
                    Color::hex(0x176ec8),
                );
            }
            label(c, self.arabic, Style::Ui, x + 20, iy + 8, en, ar, WHITE);
        }
    }

    fn draw_search(&self, c: &Canvas) {
        if !self.search_open {
            return;
        }
        let (x, y, w, h) = self.search_rect();
        glass_panel(c, x, y, w, h, 24, 250, true);
        label(
            c,
            self.arabic,
            Style::UiBold,
            x + 24,
            y + 18,
            "Search",
            "بحث",
            WHITE,
        );
        c.rounded_rect(x + 20, y + 48, w - 40, 40, 12, Color::hex(0x03030c), 220);
        c.rounded_stroke(x + 20, y + 48, w - 40, 40, 12, WHITE, 70);
        if self.search_query_len == 0 {
            label(
                c,
                self.arabic,
                Style::Ui,
                x + 38,
                y + 58,
                "Type an app or a FLOWDATA root file name",
                "اكتب اسم برنامج أو ملف في جذر FLOWDATA",
                MUTED,
            );
        } else {
            let query =
                core::str::from_utf8(&self.search_query[..self.search_query_len]).unwrap_or("");
            let rtl = query.chars().any(|ch| !ch.is_ascii());
            let tw = text_width(Style::Ui, query, rtl);
            draw_text(
                c,
                Style::Ui,
                if rtl { x + w - 38 - tw } else { x + 38 },
                y + 58,
                query,
                WHITE,
                rtl,
            );
        }
        let mut results = [(0, 0); 14];
        let n = self.search_results(&mut results);
        if n == 0 {
            label(
                c,
                self.arabic,
                Style::Ui,
                x + 24,
                y + 126,
                "No app or root file matches. Subdirectories are not searched.",
                "لا نتيجة. المجلدات الفرعية لا تُبحث.",
                MUTED,
            );
        }
        for (i, &(kind, index)) in results[..n].iter().enumerate() {
            let ry = y + 116 + i as i32 * 42;
            if inside(self.cursor_x, self.cursor_y, x + 12, ry, w - 24, 42) || i == 0 {
                c.rounded_rect(
                    x + 12,
                    ry,
                    w - 24,
                    42,
                    12,
                    WHITE,
                    if i == 0 { 30 } else { 18 },
                );
            }
            if kind == 0 {
                c.circle(x + 38, ry + 21, 12, ACCENT, 235);
                let (en, ar) = app_title(index);
                label(
                    c,
                    self.arabic,
                    Style::UiBold,
                    x + 64,
                    ry + 11,
                    en,
                    ar,
                    WHITE,
                );
                label(
                    c,
                    self.arabic,
                    Style::Small,
                    x + w - 90,
                    ry + 14,
                    "app",
                    "برنامج",
                    MUTED,
                );
            } else {
                let e = self.search_entries[index];
                if e.directory {
                    c.rounded_rect(x + 24, ry + 12, 28, 19, 5, Color::hex(0x4da3ff), 255);
                } else {
                    c.rounded_rect(x + 29, ry + 9, 18, 24, 4, Color::hex(0xe8edff), 235);
                }
                c.text_bytes(&font::UI, x + 64, ry + 11, &e.name[..e.name_len], WHITE);
                let mut b = Buf::new();
                if e.directory {
                    b.s("folder");
                } else {
                    b.n(e.size as u64).s(" B");
                }
                draw_text(
                    c,
                    Style::Small,
                    x + w - 110,
                    ry + 14,
                    b.as_str(),
                    MUTED,
                    false,
                );
            }
        }
    }


    /// Win+V: the last copies, text, file lists and pictures
    /// together, newest first, over the blue desktop, pinned
    /// entries marked and exempt from eviction, picture rows
    /// with a real thumbnail sampled from their own pixels.
    /// Blue selection only -- nothing here confirms or loads,
    /// so no orange.
    fn draw_clip_history(&self, c: &Canvas) {
        if !self.clip_open {
            return;
        }
        let (x, y, w, h) = self.clip_rect();
        glass_panel(c, x, y, w, h, 24, 250, true);
        label(c, self.arabic, Style::UiBold, x + 24, y + 16,
              "Clipboard", "الحافظة", WHITE);
        let count = locked(procs::clipboard_history_count);
        let all_pinned = count == 8
            && (0..count).all(|i| locked(|| procs::clipboard_history_pinned(i)));
        if all_pinned {
            label(c, self.arabic, Style::Small, x + 24, y + 44,
                  "All pinned - unpin (Ctrl+P) or Delete to keep new copies",
                  "الكل مثبّت - فك التثبيت (Ctrl+P) أو Delete لنسخ جديدة", MUTED);
        } else if locked(procs::clipboard_history_image_blocked) {
            label(c, self.arabic, Style::Small, x + 24, y + 44,
                  "Pinned pictures fill the history - unpin or Delete one",
                  "الصور المثبّتة ملأت التاريخ - فك تثبيت وحدة أو احذفها", MUTED);
        } else {
            label(c, self.arabic, Style::Small, x + 24, y + 44,
                  "Type to search - Enter paste, Ctrl+P pin, Delete forget",
                  "اكتب للبحث - Enter لصق، Ctrl+P تثبيت، Delete نسيان", MUTED);
        }
        // The search box: what was typed, in the layout it was
        // typed in, over the same dark field search uses.
        c.rounded_rect(x + 20, y + 68, w - 40, 36, 12,
                       Color::hex(0x03030c), 220);
        c.rounded_stroke(x + 20, y + 68, w - 40, 36, 12, WHITE, 70);
        if self.clip_query_len == 0 {
            label(c, self.arabic, Style::Ui, x + 36, y + 77,
                  "Search text, files, pictures",
                  "ابحث بنص أو ملفات أو صور", MUTED);
        } else {
            let query = core::str::from_utf8(
                &self.clip_query[..self.clip_query_len]).unwrap_or("");
            let rtl = query.chars().any(|ch| !ch.is_ascii());
            let tw = text_width(Style::Ui, query, rtl);
            draw_text(c, Style::Ui,
                      if rtl { x + w - 36 - tw } else { x + 36 },
                      y + 77, query, WHITE, rtl);
        }
        if count == 0 {
            label(c, self.arabic, Style::Ui, x + 24, y + 124,
                  "Nothing copied yet. Copy text, files or a picture.",
                  "ما اننسخ شي بعد. انسخ نصاً أو ملفات أو صورة.", MUTED);
            return;
        }
        if self.clip_match_count == 0 {
            label(c, self.arabic, Style::Ui, x + 24, y + 124,
                  "No copy matches. Backspace widens the search.",
                  "لا نسخة مطابقة. Backspace بيوسّع البحث.", MUTED);
            return;
        }
        for row in 0..self.clip_match_count {
            let i = self.clip_matches[row];
            let ry = y + 116 + row as i32 * 54;
            if row == self.clip_at {
                c.rounded_gradient(x + 12, ry, w - 24, 48, 12,
                                   Color::hex(0x2b88e8), Color::hex(0x176ec8));
            } else if inside(self.cursor_x, self.cursor_y, x + 12, ry, w - 24, 48) {
                c.rounded_rect(x + 12, ry, w - 24, 48, 12, WHITE, 18);
            }
            let kind = locked(|| procs::clipboard_history_kind(i));
            let image = if kind == procs::CLIPBOARD_HISTORY_IMAGE {
                locked(|| procs::clipboard_history_image(i))
            } else {
                None
            };
            if let Some((iw, ih)) = image {
                // A real thumbnail, sampled from this entry's own
                // pixels into a 64x36 box at its true aspect.
                let (tw, th) = if iw * 36 >= ih * 64 {
                    (64usize, (ih * 64 / iw).max(1))
                } else {
                    ((iw * 36 / ih).max(1), 36usize)
                };
                let mut thumb = [0u32; 64 * 36];
                if locked(|| {
                    procs::clipboard_history_image_thumb(
                        i, tw, th, &mut thumb)
                }) {
                    let tx = x + 28 + (64 - tw as i32) / 2;
                    let ty = ry + 6 + (36 - th as i32) / 2;
                    for yy in 0..th {
                        for xx in 0..tw {
                            c.pixel(tx + xx as i32, ty + yy as i32,
                                    Color::hex(thumb[yy * tw + xx]));
                        }
                    }
                    c.rounded_stroke(x + 28, ry + 6, 64, 36, 6,
                                     WHITE, 70);
                }
            }
            let mut bytes = [0u8; 512];
            let whole = if let Some((iw, ih)) = image {
                let mut title = Buf::new();
                title.s(if self.arabic { "صورة " } else { "Picture " })
                    .n(iw as u64).s("x").n(ih as u64);
                let text = title.as_str();
                bytes[..text.len()].copy_from_slice(text.as_bytes());
                text.len()
            } else if kind == procs::CLIPBOARD_HISTORY_FILES {
                // Preview is the first file's name; the count and
                // copy/cut ride on the second line below.
                let (paths, lens, _, _) =
                    locked(|| procs::clipboard_history_files(i));
                let path = &paths[0][..lens[0]];
                let name = match path.iter().rposition(|&b| b == b'/') {
                    Some(at) => &path[at + 1..],
                    None => path,
                };
                bytes[..name.len()].copy_from_slice(name);
                name.len()
            } else {
                locked(|| procs::clipboard_history_read(i, &mut bytes))
            };
            let got = whole.min(bytes.len());
            let mut end = bytes[..got].iter().position(|&b| b == b'\n').unwrap_or(got);
            while end > 0 && core::str::from_utf8(&bytes[..end]).is_err() {
                end -= 1;
            }
            let mut preview = [0u8; 128];
            let mut plen = 0;
            for &b in &bytes[..end] {
                if plen >= 110 { break; }
                preview[plen] = if b == b'\t' { b' ' } else { b };
                plen += 1;
            }
            while plen > 0 && core::str::from_utf8(&preview[..plen]).is_err() {
                plen -= 1;
            }
            let text = core::str::from_utf8(&preview[..plen]).unwrap_or("");
            let rtl = text.chars().any(|ch| !ch.is_ascii());
            let tw = text_width(Style::Ui, text, rtl);
            let text_x = if image.is_some() { x + 104 } else { x + 28 };
            draw_text(c, Style::Ui,
                      if rtl && image.is_none() {
                          x + w - 28 - tw
                      } else {
                          text_x
                      },
                      ry + 8, text, WHITE, rtl);
            let mut b = Buf::new();
            if image.is_some() {
                b.s(if self.arabic {
                    "صورة بالذاكرة"
                } else {
                    "picture, in memory"
                });
            } else if kind == procs::CLIPBOARD_HISTORY_FILES {
                let (_, _, count, cut) =
                    locked(|| procs::clipboard_history_files(i));
                b.n(count as u64).s(if self.arabic {
                    if count == 1 { " ملف" } else { " ملفات" }
                } else if count == 1 { " file" } else { " files" });
                b.s(if cut {
                    if self.arabic { " - قص" } else { " - cut" }
                } else if self.arabic { " - نسخ" } else { " - copy" });
            } else {
                b.n(whole as u64)
                    .s(if self.arabic { " بايت" } else { " bytes" });
                if whole > end {
                    b.s(if self.arabic { "، أسطر أكثر" } else { ", more lines" });
                }
            }
            let pinned = locked(|| procs::clipboard_history_pinned(i));
            if pinned {
                b.s(if self.arabic { " - مثبّت" } else { " - pinned" });
            }
            draw_text(c, Style::Small, text_x, ry + 30, b.as_str(),
                      MUTED, false);
            // Pin chip, in the same rectangle click() tests: a
            // filled blue pin when pinned, a quiet outline when
            // not.  Blue only -- pinning confirms and loads
            // nothing, so no orange.
            let px = x + w - 62;
            c.rounded_rect(px, ry + 9, 38, 30, 10,
                           if pinned { Color::hex(0x2b88e8) } else { WHITE },
                           if pinned { 235 } else { 22 });
            c.circle(px + 19, ry + 20, 6, WHITE, if pinned { 255 } else { 150 });
            c.rect_alpha(px + 18, ry + 24, 2, 9, WHITE, if pinned { 255 } else { 150 });
        }
    }

    /// Win+Tab Task View: the current desktop's open and
    /// minimised windows themselves as cards, most recent first,
    /// the running Windows program among them under its own
    /// title when it lives here, and the virtual desktops along
    /// the bottom -- the current one in Flow blue, a click moves
    /// to one, + creates one while under the four.  Blue only:
    /// choosing confirms and loads nothing, so no orange.
    fn draw_task_view(&self, c: &Canvas) {
        if !self.task_open {
            return;
        }
        c.rect_alpha(0, 0, self.width, self.height, Color::hex(0x04102a), 132);
        let (items, count) = self.task_items();
        let (x, y, w, h) = self.task_rect(count);
        glass_panel(c, x, y, w, h, 24, 250, true);
        label(c, self.arabic, Style::Title, x + 24, y + 16,
              "Task View", "عرض المهام", WHITE);
        label(c, self.arabic, Style::Small, x + 24, y + 66,
              "Windows on this desktop  ·  Enter chooses, Esc cancels",
              "نوافذ سطح المكتب الحالي  ·  Enter للاختيار، Esc للإلغاء",
              MUTED);
        if count == 0 {
            label(c, self.arabic, Style::Ui, x + 24, y + 104,
                  "No open windows on this desktop.",
                  "ما في نوافذ مفتوحة على هالسطح.", MUTED);
        }
        let selected = self.task_at.min(count.saturating_sub(1));
        for at in 0..count {
            let (cx, cy, cw, ch) = self.task_card_rect(count, at);
            if at == selected {
                c.rounded_gradient(cx, cy, cw, ch, 16,
                                   Color::hex(0x2b88e8), Color::hex(0x176ec8));
            } else if inside(self.cursor_x, self.cursor_y, cx, cy, cw, ch) {
                c.rounded_rect(cx, cy, cw, ch, 16, WHITE, 24);
            } else {
                c.rounded_rect(cx, cy, cw, ch, 16, WHITE, 12);
            }
            c.rounded_stroke(cx, cy, cw, ch, 16,
                             if at == selected { CYAN } else { WHITE },
                             if at == selected { 230 } else { 70 });
            let item = items[at];
            let (icon, minimized, active, rect) =
                if let Some(slot) = Self::gui_slot_of_item(item) {
                let (minimized, _, _, gx, gy, gw, gh) =
                    locked(|| procs::gui_task_info(slot))
                        .unwrap_or((false, [0; 96], 0, 0, 0, 1, 1));
                (APPS, minimized,
                 self.gui_focus == Some(slot) && !minimized,
                 (gx, gy, gw, gh))
            } else {
                let app = item as usize;
                let win = self.windows[app];
                (app, !win.open && win.minimized,
                 self.front() == Some(app) && self.gui_focus.is_none(),
                 (win.x, win.y, win.w, win.h))
            };
            dock_icon(c, icon, cx + 14, cy + 14, 58);
            let tx = cx + 84;
            let room = (cw - 100).max(40);
            if let Some(slot) = Self::gui_slot_of_item(item) {
                let (_, title, len, _, _, _, _) =
                    locked(|| procs::gui_task_info(slot))
                        .unwrap_or((false, [0; 96], 0, 0, 0, 1, 1));
                let title = core::str::from_utf8(&title[..len]).unwrap_or("");
                let shown = fit_ascii(title, room, true);
                draw_text(c, Style::UiBold, tx, cy + 18, shown, WHITE, rtl_text(shown));
            } else {
                let (en, ar) = app_title(item as usize);
                let shown = if self.arabic { ar } else { en };
                let shown = fit_ascii(shown, room, true);
                draw_text(c, Style::UiBold, tx, cy + 18, shown, WHITE, self.arabic);
            }
            let (en, ar) = if active {
                ("Active", "نشطة")
            } else if minimized {
                ("Minimised", "مصغّرة")
            } else if item < 0 {
                ("Running program", "برنامج شغال")
            } else {
                ("Open", "مفتوحة")
            };
            label(c, self.arabic, Style::Small, tx, cy + 48, en, ar,
                  if at == selected { WHITE } else { MUTED });
            // A miniature of the window's real place and shape on
            // this screen, not invented content.
            let (bx, by, bw, bh) = (cx + 16, cy + 80, cw - 32, 22);
            c.rounded_rect(bx, by, bw, bh, 6, Color::hex(0x041630), 150);
            let mw = (rect.2 * bw / self.width.max(1)).clamp(10, bw);
            let mh = (rect.3 * bh / self.height.max(1)).clamp(5, bh);
            let mx = bx + (rect.0 * bw / self.width.max(1)).clamp(0, bw - mw);
            let my = by + (rect.1 * bh / self.height.max(1)).clamp(0, bh - mh);
            c.rounded_rect(mx, my, mw, mh, 3,
                           if at == selected { WHITE } else { ACCENT }, 220);
        }
        // The virtual desktops themselves, along the bottom.
        for at in 0..self.task_strip_items() {
            let (sx, sy, sw, sh) = self.task_strip_rect(count, at);
            let is_plus = at >= self.vdesk_count as usize;
            let current = !is_plus && at as u8 == self.vdesk_current;
            if current {
                c.rounded_gradient(sx, sy, sw, sh, 14,
                                   Color::hex(0x2b88e8),
                                   Color::hex(0x176ec8));
            } else if inside(self.cursor_x, self.cursor_y, sx, sy, sw, sh) {
                c.rounded_rect(sx, sy, sw, sh, 14, WHITE, 28);
            } else {
                c.rounded_rect(sx, sy, sw, sh, 14, WHITE, 12);
            }
            c.rounded_stroke(sx, sy, sw, sh, 14,
                             if current { CYAN } else { WHITE },
                             if current { 230 } else { 70 });
            // A small screen glyph, then the desktop's own name;
            // the + is a plain plus and the word for new.
            c.rounded_stroke(sx + 14, sy + 13, 26, 18, 4,
                             if current { WHITE } else { ACCENT }, 235);
            c.rect_alpha(sx + 24, sy + 33, 6, 2,
                         if current { WHITE } else { ACCENT }, 235);
            let mut en = Buf::new();
            let mut ar = Buf::new();
            if is_plus {
                en.s("+ New desktop");
                ar.s("+ سطح جديد");
            } else {
                en.s("Desktop ").n(at as u64 + 1);
                ar.s("سطح المكتب ").n(at as u64 + 1);
            }
            label(c, self.arabic, Style::SmallBold, sx + 50, sy + 13,
                  en.as_str(), ar.as_str(),
                  if current { WHITE } else { INK });
        }
    }

    /// Snap Assist and Snap Layouts: real windows and real
    /// zones as cards, the chosen one in Flow blue.  Blue only:
    /// choosing confirms and loads nothing, so no orange.  A
    /// zone the program's style refuses is dimmed before it is
    /// clicked, and a refused choice says so on the panel.
    fn draw_snap(&self, c: &Canvas) {
        if !self.snap_open {
            return;
        }
        let layouts = self.snap_mode == 1;
        if layouts {
            c.rect_alpha(0, 0, self.width, self.height, Color::hex(0x04102a), 96);
        } else {
            // Dim everything but the empty zone the choice fills.
            let (tx, ty, tw, th) = placement_rect(self.snap_target, self.width, self.height);
            let dim = Color::hex(0x04102a);
            c.rect_alpha(0, 0, self.width, ty, dim, 110);
            c.rect_alpha(0, ty + th, self.width, self.height - ty - th, dim, 110);
            c.rect_alpha(0, ty, tx, th, dim, 110);
            c.rect_alpha(tx + tw, ty, self.width - tx - tw, th, dim, 110);
            c.rounded_stroke(tx, ty, tw, th, 18, CYAN, 170);
        }
        let count = self.snap_count();
        let (x, y, w, h) = self.snap_panel_rect();
        glass_panel(c, x, y, w, h, 24, 250, true);
        if layouts {
            label(c, self.arabic, Style::Title, x + 24, y + 16,
                  "Snap Layouts", "تخطيطات الترتيب", WHITE);
            label(c, self.arabic, Style::Small, x + 24, y + 66,
                  "Choose where this window goes  ·  Enter chooses, Esc cancels",
                  "اختر وين تروح هالنافذة  ·  Enter للاختيار، Esc للإلغاء",
                  MUTED);
        } else {
            label(c, self.arabic, Style::Title, x + 24, y + 16,
                  "Snap Assist", "مساعد الترتيب", WHITE);
            label(c, self.arabic, Style::Small, x + 24, y + 66,
                  "Choose a window for the empty side  ·  Enter chooses, Esc cancels",
                  "اختر نافذة للمكان الفاضي  ·  Enter للاختيار، Esc للإلغاء",
                  MUTED);
        }
        if self.snap_refused {
            label(c, self.arabic, Style::SmallBold, x + 24, y + 88,
                  "This window cannot use that layout.",
                  "هالنافذة ما بتقدر تستعمل هالتخطيط.",
                  Color::hex(0xffc46b));
        }
        let selected = self.snap_at.min(count.saturating_sub(1));
        let (items, _) = self.snap_candidates(self.snap_source, self.snap_target);
        for at in 0..count {
            let (cx, cy, cw, ch) = self.snap_card_rect(at);
            let hovered = inside(self.cursor_x, self.cursor_y, cx, cy, cw, ch);
            let dimmed = layouts
                && Self::gui_slot_of_item(self.snap_source).is_some_and(|slot| {
                    !locked(|| procs::gui_can_place(slot, Self::snap_zone(at)))
                });
            if at == selected && !dimmed {
                c.rounded_gradient(cx, cy, cw, ch, 16,
                                   Color::hex(0x2b88e8), Color::hex(0x176ec8));
            } else if hovered && !dimmed {
                c.rounded_rect(cx, cy, cw, ch, 16, WHITE, 24);
            } else {
                c.rounded_rect(cx, cy, cw, ch, 16, WHITE, if dimmed { 6 } else { 12 });
            }
            c.rounded_stroke(cx, cy, cw, ch, 16,
                             if at == selected && !dimmed { CYAN } else { WHITE },
                             if at == selected && !dimmed { 230 } else { 70 });
            if layouts {
                let place = Self::snap_zone(at);
                // A miniature screen with the real zone filled.
                let (bx, by, bw, bh) = (cx + 16, cy + 12, cw - 32, 48);
                c.rounded_rect(bx, by, bw, bh, 6, Color::hex(0x041630), 170);
                let (zx, zy, zw, zh) = if place == PLACE_NORMAL {
                    (bx + bw / 4, by + bh / 4, bw / 2, bh / 2)
                } else {
                    let (rx, ry, rw, rh) =
                        placement_rect(place, self.width, self.height);
                    (bx + rx * bw / self.width.max(1),
                     by + ry * bh / self.height.max(1),
                     (rw * bw / self.width.max(1)).max(8),
                     (rh * bh / self.height.max(1)).max(6))
                };
                c.rounded_rect(zx, zy, zw, zh, 3,
                               if dimmed { MUTED } else if at == selected { WHITE } else { ACCENT },
                               if dimmed { 120 } else { 230 });
                let (en, ar) = match place {
                    PLACE_LEFT => ("Left half", "النصف الأيسر"),
                    PLACE_RIGHT => ("Right half", "النصف الأيمن"),
                    PLACE_TOP_LEFT => ("Top-left", "أعلى اليسار"),
                    PLACE_TOP_RIGHT => ("Top-right", "أعلى اليمين"),
                    PLACE_BOTTOM_LEFT => ("Bottom-left", "أسفل اليسار"),
                    PLACE_BOTTOM_RIGHT => ("Bottom-right", "أسفل اليمين"),
                    PLACE_MAXIMISED => ("Maximised", "تكبير كامل"),
                    _ => ("Restore", "استعادة"),
                };
                label(c, self.arabic, Style::SmallBold, cx + 16, cy + 68,
                      en, ar, if dimmed { MUTED } else { WHITE });
            } else {
                let item = items[at];
                let (icon, minimized) =
                    if let Some(slot) = Self::gui_slot_of_item(item) {
                    (APPS, locked(|| procs::gui_dock(slot))
                        .is_some_and(|(m, _, _)| m))
                } else {
                    let win = self.windows[item as usize];
                    (item as usize, !win.open && win.minimized)
                };
                dock_icon(c, icon, cx + 12, cy + 12, 52);
                let tx = cx + 76;
                let room = (cw - 92).max(40);
                if let Some(slot) = Self::gui_slot_of_item(item) {
                    let (_, title, len, _, _, _, _) =
                        locked(|| procs::gui_task_info(slot))
                            .unwrap_or((false, [0; 96], 0, 0, 0, 1, 1));
                    let title = core::str::from_utf8(&title[..len]).unwrap_or("");
                    let shown = fit_ascii(title, room, true);
                    draw_text(c, Style::UiBold, tx, cy + 14, shown, WHITE,
                              rtl_text(shown));
                } else {
                    let (en, ar) = app_title(item as usize);
                    let shown = if self.arabic { ar } else { en };
                    let shown = fit_ascii(shown, room, true);
                    draw_text(c, Style::UiBold, tx, cy + 14, shown, WHITE,
                              self.arabic);
                }
                let (en, ar) = if minimized {
                    ("Minimised", "مصغّرة")
                } else if item < 0 {
                    ("Running program", "برنامج شغال")
                } else {
                    ("Open", "مفتوحة")
                };
                label(c, self.arabic, Style::Small, tx, cy + 42, en, ar,
                      if at == selected { WHITE } else { MUTED });
                // Where it will land: the empty zone, miniature.
                let (bx, by, bw, bh) = (cx + 16, cy + 66, cw - 32, 18);
                c.rounded_rect(bx, by, bw, bh, 5, Color::hex(0x041630), 150);
                let (rx, ry, rw, rh) =
                    placement_rect(self.snap_target, self.width, self.height);
                let mw = (rw * bw / self.width.max(1)).max(10);
                let mh = (rh * bh / self.height.max(1)).max(5);
                let mx = bx + (rx * bw / self.width.max(1)).clamp(0, bw - mw);
                let my = by + (ry * bh / self.height.max(1)).clamp(0, bh - mh);
                c.rounded_rect(mx, my, mw, mh, 3,
                               if at == selected { WHITE } else { ACCENT }, 220);
            }
        }
    }

    fn draw_dock(&self, c: &Canvas) {
        let (x, y, w, h) = self.dock_rect();
        c.shadow(x, y, w, h, 30, 10, 360);
        c.frosted_rect(x, y, w, h, 30, GLASS, 104, 220);
        // A hairline before the one icon that is not a window.
        c.rect_alpha(x + 14 + 14 * 68 - 5, y + 14, 1, h - 28, WHITE, 60);
        let hovered = inside(self.cursor_x, self.cursor_y, x, y, w, h)
            .then(|| ((self.cursor_x - x - 14) / 68).clamp(0, 14) as usize);
        for i in 0..15 {
            let ix = x + 16 + i as i32 * 68;
            // The icon under the pointer lifts a little, in the same
            // slot click() tests: a breath of motion that costs one
            // offset, not a second render or a new hit rectangle.
            let lift = if hovered == Some(i) { 6 } else { 0 };
            if lift > 0 {
                c.glow_ellipse(ix + 29, y + 40, 42, 34, ACCENT, 150);
            }
            dock_icon(c, i, ix, y + 10 - lift, 58);
            let running = if i < APPS {
                self.windows[i].open || self.windows[i].minimized
            } else {
                (0..procs::PE_SLOTS).any(|slot| {
                    procs::STATES[procs::pe_process(slot)]
                        .load(Ordering::SeqCst) == 1
                })
            };
            if running {
                c.circle(ix + 29, y + h - 7, 3, CYAN, 255);
            }
        }
        // And its name, above the Dock, so fifteen icons need no
        // memorising.  Drawn last and clamped to the screen.
        if let Some(i) = hovered {
            if i >= APPS {
                // Both running programs are named, front first;
                // a console program by its file name.
                let mut text = [0u8; 160];
                let mut tn = 0;
                let mut any = false;
                let mut all_minimized = true;
                for slot in self.gui_order.iter().rev().copied() {
                    if procs::STATES[procs::pe_process(slot)]
                        .load(Ordering::SeqCst) != 1
                    {
                        continue;
                    }
                    if any {
                        append_bytes(&mut text, &mut tn, b" + ");
                    }
                    any = true;
                    match locked(|| procs::gui_dock(slot)) {
                        Some((minimized, title, len)) => {
                            all_minimized &= minimized;
                            append_bytes(&mut text, &mut tn,
                                         &title[..len.min(60)]);
                        }
                        None => {
                            all_minimized = false;
                            let (name, len) = procs::pe_name(slot);
                            append_bytes(&mut text, &mut tn,
                                         &name[..len.min(32)]);
                        }
                    }
                }
                if any {
                    let title = core::str::from_utf8(&text[..tn]).unwrap_or("");
                    let shown = fit_ascii(title, 300, true);
                    let tw = text_width(Style::SmallBold, shown, rtl_text(shown));
                    let pw = tw + 28;
                    let px = (x + 16 + i as i32 * 68 + 29 - pw / 2)
                        .clamp(8, (self.width - pw - 8).max(8));
                    glass_panel(c, px, y - 44, pw, 32, 16,
                                if all_minimized { 220 } else { 248 }, false);
                    draw_text(c, Style::SmallBold, px + 14, y - 36, shown,
                              WHITE, rtl_text(shown));
                    return;
                }
            }
            let (en, ar) = if i < APPS {
                app_title(i)
            } else {
                ("Run HELLO.EXE", "تشغيل HELLO.EXE")
            };
            let tw = label_width(self.arabic, Style::SmallBold, en, ar);
            let pw = tw + 28;
            let px = (x + 16 + i as i32 * 68 + 29 - pw / 2).clamp(8, (self.width - pw - 8).max(8));
            glass_panel(c, px, y - 44, pw, 32, 16, 248, false);
            label(
                c,
                self.arabic,
                Style::SmallBold,
                px + 14,
                y - 36,
                en,
                ar,
                WHITE,
            );
        }
    }

    fn traffic_lights(c: &Canvas, w: Window, focused: bool) {
        for (i, color) in [0xff5f57, 0xfebc2e, 0x28c840].iter().enumerate() {
            let ink = if focused {
                Color::hex(*color)
            } else {
                Color::hex(*color).lerp(Color::hex(0x33415e), 170)
            };
            let (cx, cy) = (w.x + 25 + i as i32 * 26, w.y + 24);
            c.circle(cx, cy + 1, 7, Color::hex(0x02061a), 110);
            c.circle(cx, cy, 7, ink, 255);
            c.circle(cx - 2, cy - 3, 2, WHITE, if focused { 150 } else { 60 });
        }
    }

    fn draw_window(&self, c: &Canvas, f: &Facts, app: usize) {
        let w = self.windows[app];
        let focused = self.front() == Some(app);
        // Blue glass, nearly opaque, rather than a fresh backdrop
        // blur per window: the desktop task shares one QEMU CPU with
        // the counters and ring 3, typing must stay responsive, and
        // the window underneath must not ghost through the text.
        // The menu bar and Dock keep the renderer's real frosted
        // glass.  The window with the keyboard carries the cyan rim
        // and the lit title; the rest sit back a little.
        glass_panel(c, w.x, w.y, w.w, w.h, 24, 252, focused);
        if app == BROWSER {
            // The browser spends its top row on its tabs, not on
            // repeating its name; the same three window buttons, in
            // the same places, sit on its tab strip.
            self.draw_browser(c, w);
            Self::traffic_lights(c, w, focused);
            return;
        }
        Self::traffic_lights(c, w, focused);
        let (en, ar) = app_title(app);
        let tw = label_width(self.arabic, Style::UiBold, en, ar);
        label(
            c,
            self.arabic,
            Style::UiBold,
            w.x + (w.w - tw) / 2,
            w.y + 13,
            en,
            ar,
            if focused { WHITE } else { MUTED },
        );
        c.rect_alpha(w.x + 18, w.y + TITLE_H, w.w - 36, 1, WHITE, 26);
        if focused {
            c.rounded_rect(w.x + (w.w - 36) / 2, w.y + TITLE_H - 1, 36, 3, 1, CYAN, 200);
        }
        match app {
            SYSTEM => self.draw_system(c, f, w),
            FILES => self.draw_files(c, f, w),
            TERMINAL => self.draw_terminal(c, w),
            EDITOR => self.draw_editor(c, w),
            CALC => self.draw_calc(c, w),
            BROWSER => self.draw_browser(c, w),
            TASKS_APP => self.draw_tasks(c, w),
            PHOTOS => self.draw_photos(c, w),
            MUSIC => self.draw_music(c, w),
            VIDEO => self.draw_video(c, (w.x, w.y, w.w, w.h), false),
            CALENDAR => self.draw_calendar(c, w),
            STORE => self.draw_store(c, w),
            ABOUT => self.draw_about(c, f, w),
            _ => self.draw_settings(c, f, w),
        }
    }

    fn button(&self, c: &Canvas, x: i32, y: i32, w: i32, text: &str) {
        c.rounded_rect(x + 1, y + 4, w, 38, 13, Color::hex(0x02061a), 80);
        c.rounded_gradient(x, y, w, 38, 13, Color::hex(0x45c0ff), Color::hex(0x1a7fe0));
        c.rect_alpha(x + 13, y + 1, (w - 26).max(0), 1, WHITE, 130);
        let rtl = !text.is_ascii();
        let tw = text_width(Style::UiBold, text, rtl);
        draw_text(
            c,
            Style::UiBold,
            x + (w - tw) / 2,
            y + 9,
            text,
            Color::hex(0x041630),
            rtl,
        );
    }

    /// About Flow OS: this boot's facts and nothing else -- the
    /// version this kernel was built as, the memory map and heap
    /// the boot proved, the disk and FLOWDATA partition actually
    /// mounted, the e1000's own address, the RTC and the uptime.
    /// A missing disk, card or clock is named missing, in the
    /// system language, never filled in with a plausible number.
    fn draw_about(&self, c: &Canvas, f: &Facts, w: Window) {
        c.rounded_gradient_alpha(
            w.x + 16,
            w.y + 56,
            w.w - 32,
            96,
            18,
            Color::hex(0x1d5086),
            Color::hex(0x103256),
            235,
        );
        c.rounded_stroke(w.x + 16, w.y + 56, w.w - 32, 96, 18, CYAN, 80);
        flow_mark(c, w.x + 32, w.y + 68, 72);
        label(
            c,
            self.arabic,
            Style::Title,
            w.x + 122,
            w.y + 70,
            "Flow OS",
            "Flow OS",
            WHITE,
        );
        let mut version = Buf::new();
        version.s("v1  -  kernel ").s(env!("CARGO_PKG_VERSION"));
        draw_text(
            c,
            Style::UiBold,
            w.x + 124,
            w.y + 112,
            version.as_str(),
            CYAN,
            false,
        );
        label(
            c,
            self.arabic,
            Style::Small,
            w.x + 124,
            w.y + 134,
            "Our own Rust kernel, no firmware underneath",
            "نواتنا بـ Rust، بلا firmware تحتها",
            MUTED,
        );
        let mut rows: [(&str, &str, Buf); 8] = [
            ("Display", "الشاشة", Buf::new()),
            ("Memory", "الذاكرة", Buf::new()),
            ("Disk", "القرص", Buf::new()),
            ("FLOWDATA", "FLOWDATA", Buf::new()),
            ("Network", "الشبكة", Buf::new()),
            ("Clock", "الساعة", Buf::new()),
            ("Uptime", "وقت التشغيل", Buf::new()),
            ("Language", "اللغة", Buf::new()),
        ];
        rows[0]
            .2
            .n(f.width as u64)
            .s(" x ")
            .n(f.height as u64)
            .s(if gpu::status().present {
                ", VirtIO-GPU"
            } else if gpu::vga_status().present {
                match gpu::vga_status().kind { 1 => ", QXL VBE", 2 => ", VMware SVGA II", _ => ", Bochs/QEMU std VGA" }
            } else {
                ", UEFI GOP"
            });
        rows[1]
            .2
            .n(f.usable_mib)
            .s(" MiB usable, ")
            .n(f.regions as u64)
            .s(" regions, heap ")
            .n(f.heap_kib as u64)
            .s(" KiB ")
            .s(if f.self_test { "tested" } else { "FAILED" });
        if f.storage.found {
            if f.storage.nvme {
                rows[2].2.s("NVMe namespace ").n(f.storage.namespace as u64);
            } else {
                rows[2].2.s("AHCI/SATA");
            }
            let model = core::str::from_utf8(&f.storage.model[..f.storage.model_len.min(24)])
                .unwrap_or("")
                .trim();
            if !model.is_empty() {
                rows[2].2.s(", ").s(model);
            }
            rows[2]
                .2
                .s(", ")
                .n(f.storage.sectors * 512 / 1_048_576)
                .s(" MiB");
            if f.storage.flowdata {
                rows[3]
                    .2
                    .n(f.storage.partition_sectors * 512 / 1_048_576)
                    .s(" MiB FAT32, ")
                    .s(if f.storage.writable {
                        "writing"
                    } else {
                        "read-only"
                    });
            } else {
                rows[3].2.s("not mounted");
            }
        } else {
            rows[2].2.s("no NVMe/AHCI disk found");
            rows[3].2.s("not mounted");
        }
        let n = net::status();
        if !n.present {
            rows[4].2.s("no e1000 card");
        } else if n.ip == [0; 4] {
            rows[4].2.s("e1000, no DHCP address yet");
        } else {
            rows[4].2.s("e1000 ");
            push_ip(&mut rows[4].2, n.ip);
            rows[4]
                .2
                .s(if n.link { ", link up" } else { ", link down" });
        }
        match clock_buf() {
            Some(clock) => rows[5].2.s(clock.as_str()).s(" (RTC)"),
            None => rows[5].2.s("RTC unavailable"),
        };
        let up = TICKS.load(Ordering::SeqCst) / 100;
        rows[6]
            .2
            .n(up / 3600)
            .s(" h ")
            .n(up % 3600 / 60)
            .s(" m ")
            .n(up % 60)
            .s(" s");
        rows[7].2.s(match (self.arabic, self.kb_arabic) {
            (true, true) => "system Arabic, keyboard Arabic",
            (true, false) => "system Arabic, keyboard English",
            (false, true) => "system English, keyboard Arabic",
            (false, false) => "system English, keyboard English",
        });
        let top = w.y + 168;
        c.rounded_rect(
            w.x + 16,
            top,
            w.w - 32,
            8 * 30 + 12,
            18,
            Color::hex(0x051526),
            150,
        );
        for (i, (en, ar, value)) in rows.iter().enumerate() {
            let y = top + 8 + i as i32 * 30;
            label(c, self.arabic, Style::UiBold, w.x + 36, y, en, ar, WHITE);
            draw_text(c, Style::Ui, w.x + 170, y, value.as_str(), INK, false);
            if i < 7 {
                c.rect_alpha(w.x + 28, y + 23, w.w - 56, 1, WHITE, 20);
            }
        }
        label(
            c,
            self.arabic,
            Style::Small,
            w.x + 28,
            w.y + w.h - 104,
            "QEMU-tested only. No Wi-Fi, camera or face unlock yet.",
            "مجرّب بـ QEMU بس. لا Wi-Fi ولا كاميرا ولا بصمة وجه بعد.",
            MUTED,
        );
        self.button(
            c,
            w.x + 28,
            w.y + w.h - 66,
            190,
            if self.arabic {
                "الإعدادات"
            } else {
                "Settings"
            },
        );
        self.button(
            c,
            w.x + 232,
            w.y + w.h - 66,
            210,
            if self.arabic {
                "نواة Flow"
            } else {
                "Flow Kernel"
            },
        );
    }

    fn draw_system(&self, c: &Canvas, f: &Facts, w: Window) {
        // A lit hero band and one quiet panel for the facts, behind
        // exactly the rows and button that were always there.
        c.rounded_gradient_alpha(
            w.x + 16,
            w.y + 56,
            w.w - 32,
            84,
            18,
            Color::hex(0x1d5086),
            Color::hex(0x103256),
            235,
        );
        c.rounded_stroke(w.x + 16, w.y + 56, w.w - 32, 84, 18, CYAN, 80);
        c.rounded_rect(
            w.x + 16,
            w.y + 140,
            w.w - 32,
            w.h - 222,
            18,
            Color::hex(0x051526),
            150,
        );
        flow_mark(c, w.x + 28, w.y + 66, 62);
        label(
            c,
            self.arabic,
            Style::Title,
            w.x + 110,
            w.y + 66,
            "Flow OS",
            "Flow OS",
            WHITE,
        );
        label(
            c,
            self.arabic,
            Style::Ui,
            w.x + 112,
            w.y + 116,
            "Desktop on our own kernel",
            "سطح مكتب فوق نواتنا",
            MUTED,
        );
        let mut rows: [(&str, &str, Buf); 12] = [
            ("Kernel", "النواة", Buf::new()),
            ("Memory", "الذاكرة", Buf::new()),
            ("Paging", "الترقيم", Buf::new()),
            ("Tasks", "المهام", Buf::new()),
            ("Ring 3", "العمليات", Buf::new()),
            ("Disk", "القرص", Buf::new()),
            ("Mouse", "الفأرة", Buf::new()),
            ("Network", "الشبكة", Buf::new()),
            ("USB", "USB", Buf::new()),
            ("EXE", "برنامج EXE", Buf::new()),
            ("Power", "الطاقة", Buf::new()),
            ("Sound", "الصوت", Buf::new()),
        ];
        rows[0]
            .2
            .n(f.width as u64)
            .s(" x ")
            .n(f.height as u64)
            .s(", no firmware, up ")
            .n(TICKS.load(Ordering::SeqCst) / 100)
            .s(" s");
        rows[1]
            .2
            .n(f.usable_mib)
            .s(" MiB, ")
            .n(f.regions as u64)
            .s(" regions, heap ")
            .n(f.heap_kib as u64)
            .s(" KiB ")
            .s(if f.self_test { "tested" } else { "FAILED" });
        rows[2]
            .2
            .n(f.mapped_mib)
            .s(" MiB, ")
            .n(f.tables)
            .s(if f.wx && f.nx {
                " tables, W^X+NX, "
            } else {
                " tables, "
            })
            .n(f.faults_caught)
            .s(" faults")
            .s(if f.write_combining { ", WC fb" } else { "" });
        rows[3]
            .2
            .s("A ")
            .n(tasks::A.load(Ordering::SeqCst))
            .s("  B ")
            .n(tasks::B.load(Ordering::SeqCst))
            .s("  switches ")
            .n(tasks::SWITCHES.load(Ordering::SeqCst));
        rows[4]
            .2
            .s("P1 count ")
            .n(procs::COUNTERS[0].load(Ordering::SeqCst))
            .s(", syscalls ")
            .n(procs::SYSCALLS.load(Ordering::SeqCst));
        if f.storage.found {
            if f.storage.nvme {
                rows[5].2.s("NVMe ns ").n(f.storage.namespace as u64).s(" ");
            } else {
                rows[5].2.s("AHCI ");
            }
            rows[5]
                .2
                .s(if f.storage.writable {
                    "FAT32 writing, "
                } else {
                    "FAT32 read-only, "
                })
                .n(f.storage.sectors)
                .s(" sectors");
        } else {
            rows[5].2.s("no NVMe/AHCI disk");
        }
        rows[6]
            .2
            .s(if MOUSE_PRESENT.load(Ordering::SeqCst) {
                "PS/2 IRQ12, "
            } else {
                "not present, "
            })
            .n(MOUSE_PACKETS.load(Ordering::SeqCst))
            .s(" packets");
        let n = net::status();
        if !n.present {
            rows[7].2.s("no e1000");
        } else if n.ip == [0; 4] {
            rows[7].2.s("e1000, no DHCP address");
        } else {
            rows[7].2.s("e1000 ");
            push_ip(&mut rows[7].2, n.ip);
            rows[7].2.s(", rx ").n(n.rx).s(" tx ").n(n.tx);
        }
        let u = usb::status();
        if !u.present {
            rows[8].2.s("no xHCI, PS/2 only");
        } else {
            rows[8]
                .2
                .s("xHCI kbd ")
                .n(u.keyboards as u64)
                .s(" mouse ")
                .n(u.mice as u64)
                .s(", reports ")
                .n(u.key_reports + u.mouse_reports);
        }
        // Both programs when both run; else the most recent
        // one's state, as before.
        let running: [bool; procs::PE_SLOTS] = [0, 1].map(|slot| {
            procs::STATES[procs::pe_process(slot)]
                .load(Ordering::SeqCst) == 1
        });
        if running == [true, true] {
            rows[9].2.s("2 running in ring 3: ");
            for (at, slot) in self.gui_order.iter().rev().copied().enumerate() {
                if at > 0 {
                    rows[9].2.s(" + ");
                }
                let (name, len) = procs::pe_name(slot);
                rows[9].2.s(core::str::from_utf8(&name[..len.min(18)])
                    .unwrap_or("EXE"));
            }
        } else {
            let slot = if running[0] || running[1] {
                if running[0] { 0 } else { 1 }
            } else {
                self.gui_order[1]
            };
            let process = procs::pe_process(slot);
            let (exe_name, exe_name_len) = procs::pe_name(slot);
            let exe_name = core::str::from_utf8(
                &exe_name[..exe_name_len.min(22)]).unwrap_or("EXE");
            match procs::STATES[process].load(Ordering::SeqCst) {
                1 => rows[9].2.s("running in ring 3: ").s(exe_name),
                2 => rows[9]
                    .2
                    .s(exe_name)
                    .s(" exited, code ")
                    .n(procs::EXIT_CODES[process].load(Ordering::SeqCst)),
                3 => rows[9]
                    .2
                    .s(exe_name)
                    .s(" killed, exception ")
                    .n(procs::FAULT_VECTORS[process].load(Ordering::SeqCst)),
                4 => rows[9].2.s(exe_name).s(" ended by the user"),
                _ => rows[9].2.s("two at a time, loaded on demand"),
            };
        }
        let p = power::info();
        if !p.present {
            rows[10].2.s("no verified ACPI");
        } else {
            rows[10].2.s("ACPI, ");
            rows[10].2.s(if p.s5.is_some() {
                "S5 ready, "
            } else {
                "no S5, "
            });
            rows[10].2.s(if p.reset.is_some() {
                "FADT reset"
            } else {
                "8042 reboot"
            });
        }
        let s = audio::status();
        if s.ready {
            rows[11]
                .2
                .s("HD Audio, DAC ")
                .n(s.dac as u64)
                .s(" pin ")
                .n(s.pin as u64)
                .s(", plays ")
                .n(s.plays);
        } else if s.present {
            rows[11].2.s("HD Audio, no output path");
        } else {
            rows[11].2.s("no HD Audio");
        }
        for (i, (en, ar, value)) in rows.iter().enumerate() {
            let y = w.y + 146 + i as i32 * 25;
            c.circle(w.x + 36, y + 10, 5, GREEN, 255);
            label(c, self.arabic, Style::UiBold, w.x + 54, y, en, ar, WHITE);
            draw_text(c, Style::Ui, w.x + 178, y, value.as_str(), INK, false);
            if i < 11 {
                c.rect_alpha(w.x + 28, y + 20, w.w - 56, 1, WHITE, 20);
            }
        }
        self.button(c, w.x + 28, w.y + w.h - 66, 210, "Run HELLO.EXE");
        let out_slot = self.gui_order[1];
        let n = procs::PE_OUTPUT_LENS[out_slot].load(Ordering::SeqCst);
        if n > 0 {
            let output = unsafe {
                &(&*ptr::addr_of!(procs::PE_OUTPUTS))[out_slot][..n]
            };
            let line = output.iter().position(|&b| b == b'\n').unwrap_or(n);
            c.text_bytes(
                &font::SMALL,
                w.x + 254,
                w.y + w.h - 56,
                &output[..line.min(42)],
                MUTED,
            );
        }
    }

    fn toast_visible(&self) -> bool {
        self.notification_count > 0 && TICKS.load(Ordering::SeqCst) < self.toast_until
    }

    fn draw_toast(&self, c: &Canvas) {
        if !self.toast_visible() {
            return;
        }
        let n = self.notifications[self.notification_count - 1];
        let (x, y, w, h) = (self.width - 384, 44, 360, 76);
        glass_panel(c, x, y, w, h, 20, 250, false);
        c.circle(
            x + 28,
            y + 38,
            11,
            match n.kind {
                1 => GREEN,
                2 => WARN,
                _ => Color::hex(0x4da3ff),
            },
            255,
        );
        label(
            c,
            self.arabic,
            Style::SmallBold,
            x + 52,
            y + 12,
            "Flow OS",
            "Flow OS",
            MUTED,
        );
        c.text_bytes(&font::UI, x + 52, y + 36, &n.text[..n.len.min(42)], WHITE);
    }

    fn draw_tasks(&self, c: &Canvas, w: Window) {
        let mut infos = [tasks::NO_TASK; tasks::MAX_ENTRIES];
        let count = locked(|| tasks::snapshot(&mut infos));
        let total: u64 = infos[..count].iter().map(|i| i.ticks).sum();
        let alive = infos[..count].iter().filter(|i| i.alive).count();
        let mut b = Buf::new();
        b.n(count as u64)
            .s(" entries, ")
            .n(alive as u64)
            .s(" alive, up ")
            .n(TICKS.load(Ordering::SeqCst) / 100)
            .s(" s, switches ")
            .n(tasks::SWITCHES.load(Ordering::SeqCst));
        draw_text(c, Style::Ui, w.x + 28, w.y + 62, b.as_str(), INK, false);
        label(
            c,
            self.arabic,
            Style::Small,
            w.x + 28,
            w.y + 88,
            "10 ms scheduler ticks, idle included - not cycle CPU",
            "نبضات مجدول 10ms، مع الخمول - مش دورات معالج",
            MUTED,
        );
        for (x, en, ar) in [
            (28, "Task", "المهمة"),
            (330, "State", "الحالة"),
            (430, "Ticks", "النبضات"),
            (540, "Share", "الحصة"),
            (650, "Runs", "التشغيلات"),
        ] {
            label(
                c,
                self.arabic,
                Style::SmallBold,
                w.x + x,
                w.y + 116,
                en,
                ar,
                MUTED,
            );
        }
        // Seventeen entries now (two programs and their
        // threads): compact rows, so the notifications and the
        // buttons below still fit the same window.
        for (index, info) in infos[..count].iter().enumerate() {
            let y = w.y + 140 + index as i32 * 19;
            if index % 2 == 0 {
                c.rounded_rect(w.x + 18, y - 3, w.w - 36, 19, 8, WHITE, 14);
            }
            c.circle(
                w.x + 34,
                y + 9,
                5,
                if info.alive { GREEN } else { MUTED },
                255,
            );
            let mut name = [0u8; 64];
            let len = Self::task_name(index, *info, &mut name);
            c.text_bytes(&font::UI, w.x + 52, y, &name[..len.min(34)], WHITE);
            draw_text(
                c,
                Style::Ui,
                w.x + 330,
                y,
                Self::task_state(*info),
                INK,
                false,
            );
            let share = if total == 0 {
                0
            } else {
                info.ticks * 1000 / total
            };
            let mut ticks = Buf::new();
            ticks.n(info.ticks);
            draw_text(c, Style::Ui, w.x + 430, y, ticks.as_str(), INK, false);
            // The bar is the same share the number says.
            c.rounded_rect(w.x + 540, y + 4, 62, 10, 5, WHITE, 28);
            c.rounded_rect(
                w.x + 540,
                y + 4,
                (62 * share as i32 / 1000).max(if info.ticks > 0 { 3 } else { 0 }),
                10,
                5,
                PROGRESS,
                235,
            );
            let mut pct = Buf::new();
            pct.n(share / 10).s(".").n(share % 10).s("%");
            draw_text(
                c,
                Style::Small,
                w.x + 608,
                y + 1,
                pct.as_str(),
                MUTED,
                false,
            );
            let mut runs = Buf::new();
            runs.n(info.runs);
            draw_text(c, Style::Ui, w.x + 680, y, runs.as_str(), INK, false);
        }
        let ny = w.y + 140 + count as i32 * 19 + 10;
        label(
            c,
            self.arabic,
            Style::UiBold,
            w.x + 28,
            ny,
            "Notifications",
            "الإشعارات",
            WHITE,
        );
        if self.notification_count == 0 {
            label(
                c,
                self.arabic,
                Style::Ui,
                w.x + 28,
                ny + 28,
                "None yet. EXE finishes and Shield scans land here.",
                "لا شيء بعد. انتهاء EXE وفحص Shield بيوصلوا هون.",
                MUTED,
            );
        }
        let now = TICKS.load(Ordering::SeqCst);
        for (row, i) in (0..self.notification_count).rev().take(3).enumerate() {
            let n = self.notifications[i];
            let y = ny + 28 + row as i32 * 24;
            c.circle(
                w.x + 36,
                y + 9,
                6,
                match n.kind {
                    1 => GREEN,
                    2 => WARN,
                    _ => Color::hex(0x4da3ff),
                },
                255,
            );
            c.text_bytes(&font::UI, w.x + 54, y, &n.text[..n.len.min(62)], INK);
            let mut age = Buf::new();
            age.n((now - n.tick) / 100).s("s");
            draw_text(
                c,
                Style::Small,
                w.x + w.w - 70,
                y + 2,
                age.as_str(),
                MUTED,
                false,
            );
        }
        if (0..procs::PE_SLOTS).any(|slot| {
            procs::STATES[procs::pe_process(slot)]
                .load(Ordering::SeqCst) == 1
        }) {
            self.button(
                c,
                w.x + 28,
                w.y + w.h - 58,
                190,
                if self.arabic {
                    "إنهاء EXE"
                } else {
                    "End EXE"
                },
            );
        } else {
            label(
                c,
                self.arabic,
                Style::Small,
                w.x + 28,
                w.y + w.h - 48,
                "Only a running EXE can be ended",
                "بس EXE شغال بينتهي",
                MUTED,
            );
        }
        self.button(
            c,
            w.x + w.w - 218,
            w.y + w.h - 58,
            190,
            if self.arabic {
                "مسح الإشعارات"
            } else {
                "Clear notifications"
            },
        );
    }

    /// The extensions panel, in the page's own rectangle: Flow's
    /// distinctive piece is the RAM receipt -- every extension is
    /// zero-code declarative rules in a fixed slot, and the panel
    /// shows the measured bytes, never a marketing claim.  Refused
    /// files are named with their reason.
    fn draw_browser_extensions(&self, c: &Canvas, w: Window) {
        let (tx, ty, tw, th) = Self::browser_page(w);
        let ink = Color::hex(0x182a42);
        let muted = Color::hex(0x5b6f8a);
        c.fill_rect(tx, ty, tw, th, Color::hex(0xfbfdff));
        label(c, self.arabic, Style::UiBold, tx + 36, ty + 26,
            "Flow extensions - zero code, RAM receipt",
            "إضافات Flow - بلا كود، وإيصال ذاكرة", ink);
        let (reserved, transient, slots) = self.browser_ram();
        let mut line = [0u8; 224];
        let mut n = 0;
        append_bytes(&mut line, &mut n, b"Browser: ");
        append_num(&mut line, &mut n, reserved as u64);
        append_bytes(&mut line, &mut n, b" B reserved (4 tabs, ");
        append_num(&mut line, &mut n, core::mem::size_of::<BrowserTab>() as u64);
        append_bytes(&mut line, &mut n, b" B a tab) + ");
        append_num(&mut line, &mut n, transient as u64);
        append_bytes(&mut line, &mut n, b" B while fetching; extension slots ");
        append_num(&mut line, &mut n, slots as u64);
        append_bytes(&mut line, &mut n, b" B.");
        c.text_bytes(&font::SMALL, tx + 36, ty + 64, &line[..n], Color::hex(0x0b66c3));
        let tab = &self.br_tabs[self.br_tab];
        let mut line = [0u8; 192];
        let mut n = 0;
        if tab.receipt_reply > 0 {
            append_bytes(&mut line, &mut n, b"This tab's page: reply ");
            append_num(&mut line, &mut n, tab.receipt_reply as u64);
            append_bytes(&mut line, &mut n, b" B, text ");
            append_num(&mut line, &mut n, tab.receipt_before as u64);
            append_bytes(&mut line, &mut n, b" -> ");
            append_num(&mut line, &mut n, tab.text_len as u64);
            append_bytes(&mut line, &mut n, b" B (");
            append_num(&mut line, &mut n, tab.receipt.removed_lines as u64);
            append_bytes(&mut line, &mut n, b" lines, ");
            append_num(&mut line, &mut n, tab.receipt.removed_links as u64);
            append_bytes(&mut line, &mut n, b" links removed).");
        } else {
            append_bytes(&mut line, &mut n,
                b"No page fetched in this tab yet; the receipt fills in on the first page.");
        }
        c.text_bytes(&font::SMALL, tx + 36, ty + 90, &line[..n], muted);
        if self.br_ext_count == 0 {
            c.text_bytes(&font::SMALL, tx + 36, ty + 140,
                b"No valid .FEX files in FLOWEXT.", muted);
        }
        for (at, ext) in self.br_exts[..self.br_ext_count].iter().enumerate() {
            let (bx, by, bw, _) = Self::browser_ext_button(w, at);
            c.rounded_rect(tx + 28, by - 8, tw - 56, 56, 10, Color::hex(0xeaf2fd), 255);
            c.circle(tx + 56, by + 20, 7, if ext.enabled { GREEN } else { muted }, 255);
            c.text_bytes(&font::UI_BOLD, tx + 76, by + 1, &ext.name[..ext.name_len], ink);
            let mut line = [0u8; 160];
            let mut n = 0;
            append_bytes(&mut line, &mut n, &ext.file[..ext.file_len]);
            append_bytes(&mut line, &mut n, b"  -  ");
            append_num(&mut line, &mut n, ext.rule_count as u64);
            append_bytes(&mut line, &mut n, b" rules, ");
            append_num(&mut line, &mut n, ext.file_bytes as u64);
            append_bytes(&mut line, &mut n, b" B file, page-text only.  ");
            append_bytes(&mut line, &mut n, &ext.description[..ext.description_len]);
            c.text_bytes(&font::SMALL, tx + 76, by + 27, &line[..n], muted);
            self.button(c, bx, by, bw, if ext.enabled { "On" } else { "Off" });
        }
        let mut y = ty + 128 + self.br_ext_count.max(1) as i32 * 64 + 16;
        for at in 0..self.br_ext_refusal_count {
            let mut line = [0u8; 128];
            let mut n = 0;
            append_bytes(&mut line, &mut n, b"Refused ");
            append_bytes(&mut line, &mut n,
                &self.br_ext_refusals[at][..self.br_ext_refusal_lens[at]]);
            c.text_bytes(&font::SMALL, tx + 36, y, &line[..n], Color::hex(0xc23b2a));
            y += 20;
        }
        c.text_bytes(&font::SMALL, tx + 36, ty + th - 50,
            b"Flow .FEX rules only - not Chrome/WebExtension: no JavaScript or DOM yet.",
            muted);
        c.text_bytes(&font::SMALL, tx + 36, ty + th - 28,
            b"Limits: 4 tabs, 4 extensions, 1024 B each, 8 rules. No code, network or file access.",
            muted);
    }

    /// The toolbar menu: six real actions over the page, and the
    /// measured memory line under them.  A row this tab cannot take
    /// is dim and its click does nothing.
    fn draw_browser_menu(&self, c: &Canvas, w: Window) {
        let (mx, my, mw, mh) = Self::browser_menu_rect(w);
        let ink = Color::hex(0x182a42);
        let muted = Color::hex(0x5b6f8a);
        c.rounded_rect(mx + 2, my + 6, mw, mh, 12, Color::hex(0x02061a), 70);
        c.rounded_rect(mx, my, mw, mh, 12, WHITE, 255);
        c.rounded_stroke(mx, my, mw, mh, 12, Color::hex(0xc4d3e8), 255);
        let items = [
            ("New tab", "تبويب جديد"),
            ("Reload page", "إعادة تحميل الصفحة"),
            ("Start page", "صفحة البداية"),
            ("Extensions", "الإضافات"),
            ("Clear session cookies", "مسح كوكيز الجلسة"),
            ("Close tab", "إغلاق التبويب"),
        ];
        for (at, (en, ar)) in items.iter().enumerate() {
            let (ix, iy, iw, _) = Self::browser_menu_item(w, at);
            if at == 4 || at == 5 {
                c.rect_alpha(ix + 10, iy - 1, iw - 20, 1, Color::hex(0xdbe6f4), 255);
            }
            let dim = (at == 1 && !self.browser_can_reload())
                || (at == 4 && self.br_cookie_count == 0);
            let mark = if dim { Color::hex(0xa9bcd4) } else { Color::hex(0x33506f) };
            let (cx, cy) = (ix + 22, iy + 19);
            match at {
                0 => {
                    c.line(cx - 7, cy, cx + 7, cy, 3, mark, 255);
                    c.line(cx, cy - 7, cx, cy + 7, 3, mark, 255);
                }
                1 => {
                    c.ring(cx, cy, 8, 3, mark, 255);
                    c.fill_rect(cx + 2, cy - 11, 10, 8, WHITE);
                    c.triangle((cx + 11, cy - 10), (cx + 11, cy - 1), (cx + 3, cy - 6), mark, 255);
                }
                2 => {
                    c.line(cx - 8, cy - 1, cx, cy - 9, 3, mark, 255);
                    c.line(cx, cy - 9, cx + 8, cy - 1, 3, mark, 255);
                    c.line(cx - 6, cy - 2, cx - 6, cy + 8, 3, mark, 255);
                    c.line(cx + 6, cy - 2, cx + 6, cy + 8, 3, mark, 255);
                    c.line(cx - 6, cy + 8, cx + 6, cy + 8, 3, mark, 255);
                }
                3 => Self::puzzle(c, cx, cy, mark, WHITE),
                4 => {
                    c.line(cx - 7, cy - 7, cx + 7, cy - 7, 3, mark, 255);
                    c.line(cx - 5, cy - 7, cx - 4, cy + 8, 3, mark, 255);
                    c.line(cx + 5, cy - 7, cx + 4, cy + 8, 3, mark, 255);
                    c.line(cx - 4, cy + 8, cx + 4, cy + 8, 3, mark, 255);
                }
                _ => {
                    c.line(cx - 6, cy - 6, cx + 6, cy + 6, 3, mark, 255);
                    c.line(cx - 6, cy + 6, cx + 6, cy - 6, 3, mark, 255);
                }
            }
            label(c, self.arabic, Style::Ui, ix + 48, iy + 9, en, ar,
                if dim { Color::hex(0xa9bcd4) } else { ink });
        }
        c.rect_alpha(mx + 16, my + mh - 38, mw - 32, 1, Color::hex(0xdbe6f4), 255);
        let (reserved, _, _) = self.browser_ram();
        let mut line = [0u8; 80];
        let mut n = 0;
        append_bytes(&mut line, &mut n, b"Flow Browser - ");
        append_num(&mut line, &mut n, reserved as u64);
        append_bytes(&mut line, &mut n, b" B reserved, 4 tabs");
        c.text_bytes(&font::SMALL, mx + 18, my + mh - 27, &line[..n], muted);
    }

    /// One original puzzle piece, drawn in code: the extensions
    /// button here and in the menu.  No asset from any other browser.
    fn puzzle(c: &Canvas, cx: i32, cy: i32, ink: Color, behind: Color) {
        c.circle(cx, cy - 8, 5, ink, 255);
        c.circle(cx + 9, cy + 1, 5, ink, 255);
        c.rounded_rect(cx - 9, cy - 7, 18, 18, 4, ink, 255);
        c.circle(cx - 9, cy + 2, 4, behind, 255);
        c.circle(cx, cy + 11, 4, behind, 255);
    }

    /// Flow's start page: the mark and name, one central address
    /// field, three shortcut cards and the addresses this session
    /// really visited, over the measured RAM receipt.  Distinctive
    /// the way the author asked -- the receipt is on the page itself,
    /// in plain bytes -- and honest the same way: no invented
    /// sites, news, weather or clock, no external search engine
    /// pretended (the field takes an explicit address and says
    /// so), and nothing drawn that a click does not really do.
    /// Blue throughout, orange only on the confirm button; every
    /// mark is drawn here in code, with no other browser's name,
    /// logo, icon or asset.
    fn draw_browser_home(&self, c: &Canvas, w: Window) {
        let (tx, ty, tw, th) = Self::browser_page(w);
        let ink = Color::hex(0x182a42);
        let muted = Color::hex(0x5b6f8a);
        let deep = Color::hex(0x0b66c3);
        c.gradient_rect(tx, ty, tw, th, Color::hex(0xdcebfb), Color::hex(0xf4f9ff));
        let (x, _, cw, f) = Self::browser_home_col(w);
        let tab = &self.br_tabs[self.br_tab];
        let centred = |c: &Canvas, style: Style, y: i32, en: &str, ar: &str, color: Color| {
            let width = label_width(self.arabic, style, en, ar);
            label(c, self.arabic, style, x + (cw - width) / 2, y, en, ar, color);
        };

        // The mark and the name, one click that takes the keyboard.
        let (lx, ly, lw, lh) = Self::browser_home_logo(w);
        let mark = lh.min(64);
        let name_w = text_width(Style::Title, "Flow", false);
        let start = lx + (lw - mark - 16 - name_w) / 2;
        flow_mark(c, start, ly + (lh - mark) / 2, mark);
        draw_text(c, Style::Title, start + mark + 16, ly + lh / 2 - 24, "Flow",
            Color::hex(0x0a2c54), false);
        centred(c, Style::Ui, Self::home_at(ty, f, 100),
            "A light browser with a RAM receipt",
            "متصفح خفيف بإيصال ذاكرة", muted);

        // The central field: the toolbar's one address buffer, big.
        let (fx, fy, fw, fh) = Self::browser_home_field(w);
        c.rounded_rect(fx + 2, fy + 5, fw, fh, fh / 2, Color::hex(0x7e97b8), 80);
        c.rounded_rect(fx, fy, fw, fh, fh / 2, WHITE, 255);
        c.rounded_stroke(fx, fy, fw, fh, fh / 2,
            if tab.home_focus { ACCENT } else { Color::hex(0xb9cde6) }, 255);
        if tab.home_focus {
            c.rounded_stroke(fx - 2, fy - 2, fw + 4, fh + 4, fh / 2 + 2,
                Color::hex(0x7fb6e8), 160);
        }
        // A plain globe of ours at the field's start, as on a tab.
        let (gx, gy) = (fx + 28, fy + fh / 2);
        c.ring(gx, gy, 9, 2, deep, 255);
        c.line(gx - 9, gy, gx + 9, gy, 2, deep, 255);
        c.line(gx, gy - 9, gx, gy + 9, 2, deep, 255);
        if tab.url_len == 0 {
            label(c, self.arabic, Style::Ui, fx + 52, fy + fh / 2 - 9,
                "Type an address", "اكتب عنوان الموقع", muted);
            if tab.home_focus && TICKS.load(Ordering::SeqCst) / 50 % 2 == 0 {
                c.rounded_rect(fx + 48, fy + fh / 2 - 11, 2, 22, 1, ACCENT, 255);
            }
        } else {
            let inner = fw - 52 - fh - 16;
            let mut first = 0;
            while styled_width(Style::Ui, &tab.url[first..tab.cursor]) > inner { first += 1; }
            let mut end = first;
            while end < tab.url_len
                && styled_width(Style::Ui, &tab.url[first..end + 1]) <= inner { end += 1; }
            c.text_bytes(&font::UI, fx + 52, fy + fh / 2 - 9, &tab.url[first..end], ink);
            if tab.home_focus && TICKS.load(Ordering::SeqCst) / 50 % 2 == 0 {
                let before = styled_width(Style::Ui, &tab.url[first..tab.cursor.min(end)]);
                c.rounded_rect(fx + 53 + before, fy + fh / 2 - 11, 2, 22, 1, ACCENT, 255);
            }
        }
        // Confirm, and only confirm, in orange.
        let (bx, by, bw, bh) = Self::browser_home_go(w);
        let (cx, cy) = (bx + bw / 2, by + bh / 2);
        c.circle(cx, cy, bw / 2, CONFIRM, 255);
        let arrow = Color::hex(0x2a1200);
        c.line(cx - 9, cy, cx + 9, cy, 3, arrow, 255);
        c.line(cx + 9, cy, cx + 2, cy - 7, 3, arrow, 255);
        c.line(cx + 9, cy, cx + 2, cy + 7, 3, arrow, 255);
        let hint = b"An explicit address:  10.0.2.2:18080/   or   https://host/path";
        c.text_bytes(&font::SMALL, x + (cw - small_width(hint)) / 2,
            Self::home_at(ty, f, 194), hint, muted);

        // Three cards, three things the browser really does, each
        // with its real count under it.
        let enabled = self.br_exts[..self.br_ext_count].iter().filter(|e| e.enabled).count();
        let cards = [
            ("Extensions", "الإضافات"),
            ("New tab", "تبويب جديد"),
            ("Clear cookies", "مسح الكوكيز"),
        ];
        for (at, (en, ar)) in cards.iter().enumerate() {
            let (cx, cy, cw2, ch) = Self::browser_home_card(w, at);
            c.rounded_rect(cx + 2, cy + 4, cw2, ch, 16, Color::hex(0x7e97b8), 60);
            c.rounded_rect(cx, cy, cw2, ch, 16, WHITE, 255);
            c.rounded_stroke(cx, cy, cw2, ch, 16, Color::hex(0xc4d7ef), 255);
            let (ix, iy) = (cx + cw2 / 2, cy + ch * 30 / 100);
            let disc = if at == 2 && self.br_cookie_count == 0 {
                Color::hex(0x9db8d8)
            } else {
                deep
            };
            c.circle(ix, iy, 19, disc, 255);
            match at {
                0 => Self::puzzle(c, ix, iy, WHITE, disc),
                1 => {
                    c.line(ix - 8, iy, ix + 8, iy, 3, WHITE, 255);
                    c.line(ix, iy - 8, ix, iy + 8, 3, WHITE, 255);
                }
                _ => {
                    c.line(ix - 8, iy - 8, ix + 8, iy - 8, 3, WHITE, 255);
                    c.line(ix - 6, iy - 8, ix - 5, iy + 9, 3, WHITE, 255);
                    c.line(ix + 6, iy - 8, ix + 5, iy + 9, 3, WHITE, 255);
                    c.line(ix - 5, iy + 9, ix + 5, iy + 9, 3, WHITE, 255);
                }
            }
            let width = label_width(self.arabic, Style::UiBold, en, ar);
            label(c, self.arabic, Style::UiBold, cx + (cw2 - width) / 2,
                cy + ch * 58 / 100, en, ar, ink);
            let mut sub = [0u8; 32];
            let mut n = 0;
            match at {
                0 => {
                    append_num(&mut sub, &mut n, enabled as u64);
                    append_bytes(&mut sub, &mut n, b" / ");
                    append_num(&mut sub, &mut n, self.br_ext_count as u64);
                }
                1 => {
                    append_num(&mut sub, &mut n, self.br_tab_count as u64);
                    append_bytes(&mut sub, &mut n, b" / 4");
                }
                _ => {
                    append_num(&mut sub, &mut n, self.br_cookie_count as u64);
                }
            }
            c.text_bytes(&font::SMALL, cx + (cw2 - small_width(&sub[..n])) / 2,
                cy + ch * 80 / 100, &sub[..n], muted);
        }

        // What was really visited this session, or that plainly.
        let head_y = Self::home_at(ty, f, 334);
        let head_w = label_width(self.arabic, Style::UiBold, "Recently visited", "زرتها مؤخراً");
        label(c, self.arabic, Style::UiBold,
            if self.arabic { x + cw - head_w } else { x }, head_y,
            "Recently visited", "زرتها مؤخراً", Color::hex(0x0a2c54));
        let (recent, lens, count) = self.browser_recent();
        if count == 0 {
            centred(c, Style::Ui, Self::home_at(ty, f, 378),
                "Pages you really visit this session will appear here.",
                "الصفحات اللي بتزورها فعلياً بهالجلسة بتظهر هون", muted);
        }
        for at in 0..count {
            let (cx, cy, cw2, ch) = Self::browser_home_recent(w, at);
            c.rounded_rect(cx, cy, cw2, ch, 12, WHITE, 255);
            c.rounded_stroke(cx, cy, cw2, ch, 12, Color::hex(0xc4d7ef), 255);
            let (gx, gy) = (cx + 24, cy + ch / 2);
            c.circle(gx, gy, 14, Color::hex(0xe3eefc), 255);
            c.ring(gx, gy, 7, 2, deep, 255);
            c.line(gx - 7, gy, gx + 7, gy, 2, deep, 255);
            c.line(gx, gy - 7, gx, gy + 7, 2, deep, 255);
            let address = &recent[at][..lens[at]];
            let address = address.strip_prefix(b"http://").unwrap_or(address);
            let mut shown = address.len();
            while shown > 0 && styled_width(Style::Ui, &address[..shown]) > cw2 - 64 {
                shown -= 1;
            }
            c.text_bytes(&font::UI, cx + 50, cy + ch / 2 - 9, &address[..shown], ink);
        }

        // The receipt itself, measured from the named buffers.
        let (reserved, transient, slots) = self.browser_ram();
        let mut line = [0u8; 160];
        let mut n = 0;
        append_bytes(&mut line, &mut n, b"RAM receipt: ");
        append_num(&mut line, &mut n, reserved as u64);
        append_bytes(&mut line, &mut n, b" B reserved - ");
        append_num(&mut line, &mut n, transient as u64);
        append_bytes(&mut line, &mut n, b" B while fetching - extension slots ");
        append_num(&mut line, &mut n, slots as u64);
        append_bytes(&mut line, &mut n, b" B");
        c.text_bytes(&font::SMALL, x + (cw - small_width(&line[..n])) / 2,
            Self::home_at(ty, f, 482), &line[..n], deep);
    }

    fn draw_browser(&self, c: &Canvas, w: Window) {
        // The general shape the author asked for, in Flow's own blue
        // and code: clean tabs in the top strip, one clear toolbar
        // under them (back, forward, reload, a wide address field,
        // extensions, menu), then the page at the window's whole
        // width.  No name, logo, icon or asset from any other
        // browser, and orange only where the author put it -- the
        // confirm arrow, a site's search button and the real
        // loading state.  Every control here is wired in
        // content_click; a step the history does not hold is dim.
        let strip = Color::hex(0xc3d3ea);
        let chrome = Color::hex(0xf1f5fb);
        let ink = Color::hex(0x182a42);
        let muted = Color::hex(0x5b6f8a);
        let tab = &self.br_tabs[self.br_tab];
        c.rounded_rect(w.x + 1, w.y + 1, w.w - 2, 72, 23, strip, 255);
        c.fill_rect(w.x + 1, w.y + 46, w.w - 2, 52, chrome);
        c.rect_alpha(w.x + 1, w.y + 97, w.w - 2, 1, Color::hex(0xc9d7ec), 255);
        for at in 0..self.br_tab_count {
            let (tx, ty, tw, th) = self.browser_tab_rect(w, at);
            let active = at == self.br_tab;
            if active {
                c.rounded_rect(tx, ty + 2, tw, th, 9, Color::hex(0x7e97b8), 90);
                c.rounded_rect(tx, ty, tw, th, 9, chrome, 255);
            } else if at + 1 < self.br_tab_count && at + 1 != self.br_tab {
                c.rect_alpha(tx + tw + 1, ty + 7, 1, th - 14, Color::hex(0x9db2d0), 255);
            }
            // A plain globe of ours, not a site's icon: Flow fetches
            // no images, so no tab pretends to carry one.
            let (gx, gy) = (tx + 18, ty + th / 2);
            let globe = if active { Color::hex(0x0b66c3) } else { Color::hex(0x5f789a) };
            c.ring(gx, gy, 7, 2, globe, 255);
            c.line(gx - 7, gy, gx + 7, gy, 2, globe, 255);
            c.line(gx, gy - 7, gx, gy + 7, 2, globe, 255);
            let t = &self.br_tabs[at];
            let mut host = [0u8; 96];
            let name: &[u8] = if t.home {
                if self.arabic { "صفحة البداية".as_bytes() } else { b"Start page" }
            } else if t.title_len > 0 {
                &t.title[..t.title_len]
            } else if t.url_len > 0 {
                let url = &t.url[..t.url_len];
                let url = url.strip_prefix(b"http://").unwrap_or(url);
                let n = url.iter().position(|&b| b == b'/').unwrap_or(url.len()).min(96);
                host[..n].copy_from_slice(&url[..n]);
                &host[..n]
            } else if self.arabic { "تبويب جديد".as_bytes() } else { b"New Tab" };
            let style = if active { Style::UiBold } else { Style::Ui };
            let mut n = name.len();
            while n > 0 && styled_width(style, &name[..n]) > tw - 72 {
                n = prev_boundary(name, n);
            }
            let text = core::str::from_utf8(&name[..n]).unwrap_or("");
            let rtl = name[..n].iter().any(|&b| b >= 0x80);
            draw_text(c, style, tx + 34, ty + 8, text,
                if active { ink } else { Color::hex(0x33475f) }, rtl);
            let (cx, cy) = (tx + tw - 17, ty + th / 2);
            let cross = if active { muted } else { Color::hex(0x5f789a) };
            c.line(cx - 5, cy - 5, cx + 5, cy + 5, 3, cross, 255);
            c.line(cx - 5, cy + 5, cx + 5, cy - 5, 3, cross, 255);
        }
        let (px, py, pw, ph) = self.browser_plus_rect(w);
        let full = self.br_tab_count >= BR_TABS;
        let plus = if full { Color::hex(0x8ba2c0) } else { Color::hex(0x33475f) };
        c.line(px + pw / 2 - 7, py + ph / 2, px + pw / 2 + 7, py + ph / 2, 3, plus, 255);
        c.line(px + pw / 2, py + ph / 2 - 7, px + pw / 2, py + ph / 2 + 7, 3, plus, 255);

        let bar = Self::browser_bar(w);
        let enabled = [
            if tab.home {
                tab.history_count > 0
            } else {
                tab.history_count > 0 && tab.history_at > 0
            },
            !tab.home && tab.history_at + 1 < tab.history_count,
            self.browser_can_reload(),
        ];
        for i in 0..3 {
            let (x, y, bw, bh) = bar[i];
            let (cx, cy) = (x + bw / 2, y + bh / 2);
            let mark = if enabled[i] { Color::hex(0x243b57) } else { Color::hex(0xb3c3d9) };
            match i {
                0 => {
                    c.line(cx - 9, cy, cx + 9, cy, 3, mark, 255);
                    c.line(cx - 9, cy, cx - 2, cy - 7, 3, mark, 255);
                    c.line(cx - 9, cy, cx - 2, cy + 7, 3, mark, 255);
                }
                1 => {
                    c.line(cx - 9, cy, cx + 9, cy, 3, mark, 255);
                    c.line(cx + 9, cy, cx + 2, cy - 7, 3, mark, 255);
                    c.line(cx + 9, cy, cx + 2, cy + 7, 3, mark, 255);
                }
                _ => {
                    c.ring(cx, cy, 9, 3, mark, 255);
                    c.fill_rect(cx + 2, cy - 13, 12, 9, chrome);
                    c.triangle((cx + 13, cy - 12), (cx + 13, cy - 2), (cx + 4, cy - 7), mark, 255);
                }
            }
        }
        let (ax, ay, aw, _) = bar[3];
        c.rounded_rect(ax, ay, aw, 36, 9, WHITE, 255);
        c.rounded_stroke(ax, ay, aw, 36, 9,
            if tab.form_focus || tab.home_focus { Color::hex(0xb9cde6) } else { Color::hex(0x7fb6e8) }, 255);
        if tab.url_len == 0 {
            draw_text(c, Style::Ui, ax + 16, ay + 9,
                if self.arabic { "اكتب عنواناً:  10.0.2.2:18080/" }
                else { "Enter address:  10.0.2.2:18080/  or  http://host/path" },
                muted, self.arabic);
        } else {
            // A long address shows what fits around its cursor, by
            // pixel width, never a guessed character count.
            let inner = aw - 64;
            let mut start = 0;
            while styled_width(Style::Ui, &tab.url[start..tab.cursor]) > inner { start += 1; }
            let mut end = start;
            while end < tab.url_len
                && styled_width(Style::Ui, &tab.url[start..end + 1]) <= inner { end += 1; }
            c.text_bytes(&font::UI, ax + 16, ay + 9, &tab.url[start..end], ink);
            if !tab.form_focus && !tab.home_focus && TICKS.load(Ordering::SeqCst) / 50 % 2 == 0 {
                let before = styled_width(Style::Ui, &tab.url[start..tab.cursor.min(end)]);
                c.rounded_rect(ax + 17 + before, ay + 8, 2, 20, 1, ACCENT, 255);
            }
            // The confirm arrow, inside the field's end and only
            // while there is an address to confirm: orange, as asked.
            let (gx, gy, gw, gh) = bar[5];
            let (cx, cy) = (gx + gw / 2, gy + gh / 2);
            c.circle(cx, cy, 13, CONFIRM, 255);
            let arrow = Color::hex(0x2a1200);
            c.line(cx - 7, cy, cx + 7, cy, 3, arrow, 255);
            c.line(cx + 7, cy, cx + 1, cy - 6, 3, arrow, 255);
            c.line(cx + 7, cy, cx + 1, cy + 6, 3, arrow, 255);
        }
        let (ex, ey, ew, eh) = bar[4];
        if self.br_ext_open {
            c.rounded_rect(ex, ey, ew, eh, 9, Color::hex(0xd9e7f8), 255);
        }
        Self::puzzle(c, ex + ew / 2, ey + eh / 2, Color::hex(0x243b57),
            if self.br_ext_open { Color::hex(0xd9e7f8) } else { chrome });
        let (mx, my, mw, mh) = bar[6];
        if self.br_menu_open {
            c.rounded_rect(mx, my, mw, mh, 9, Color::hex(0xd9e7f8), 255);
        }
        for i in 0..3 {
            let y = my + mh / 2 - 7 + i * 7;
            c.line(mx + mw / 2 - 9, y, mx + mw / 2 + 9, y, 3, Color::hex(0x243b57), 255);
        }
        if self.br_pending {
            // The one loading bar, tied to the fetch really queued:
            // a state, never an invented percentage.
            c.fill_rect(w.x + 1, w.y + 95, w.w - 2, 3, CONFIRM);
        }

        if self.br_ext_open {
            self.draw_browser_extensions(c, w);
        } else if tab.home {
            self.draw_browser_home(c, w);
        } else {
            let (tx, ty, tw, th) = Self::browser_page(w);
            c.fill_rect(tx, ty, tw, th,
                css_paint(tab.page_bg).unwrap_or(Color::hex(0xfbfdff)));
            if let Some(form) = &tab.form {
                let [(fx, fy, fw, fh), (bx, by, bw, bh)] = Self::browser_form_rects(w);
                c.rounded_rect(fx, fy, fw, fh, 9, WHITE, 255);
                c.rounded_stroke(fx, fy, fw, fh, 9,
                    if tab.form_focus { ACCENT } else { Color::hex(0xb9cde6) }, 255);
                let shown = if tab.query_len > 0 {
                    &tab.query[..tab.query_len]
                } else {
                    &form.placeholder[..form.placeholder_len]
                };
                let text = core::str::from_utf8(shown).unwrap_or("");
                let rtl = shown.iter().any(|&b| b >= 0x80);
                if text.is_empty() {
                    draw_text(c, Style::Ui, fx + 18, fy + 11,
                        if self.arabic { "ابحث بالموقع" } else { "Search this site" },
                        muted, self.arabic);
                } else {
                    let t = text_width(Style::Ui, text, rtl);
                    draw_text(c, Style::Ui, if rtl { fx + fw - 18 - t } else { fx + 18 },
                        fy + 11, text, if tab.query_len > 0 { ink } else { muted }, rtl);
                }
                // Submitting is the confirm action: orange, like Go.
                c.rounded_rect(bx, by, bw, bh, 9, CONFIRM, 255);
                let name = core::str::from_utf8(&form.label[..form.label_len]).unwrap_or("");
                let name = if name.is_empty() {
                    if self.arabic { "ابحث" } else { "Search" }
                } else { name };
                let rtl = !name.is_ascii();
                let t = text_width(Style::UiBold, name, rtl);
                draw_text(c, Style::UiBold, bx + (bw - t) / 2, by + 11, name,
                    Color::hex(0x2a1200), rtl);
            }
            let (total, visible, width) = self.browser_lines();
            let first = tab.scroll.min(max_scroll(total, visible));
            let (cx, _) = Self::browser_content(w);
            let text = &tab.text[..tab.text_len];
            let (mut pos, mut y) = (0, ty + 18 + self.browser_form_offset());
            for row in 0.. {
                let Some((start, end, next, kind)) = next_browser_line(text, pos, width)
                else { break };
                pos = next;
                if row < first { continue; }
                let h = browser_line_height(kind);
                if y + h > ty + th - 8 { break; }
                // A block's own CSS background, behind its line.
                if kind != 6 && kind != 18 {
                    if let Some(bg) = tab.styles[..tab.style_count].iter()
                        .filter(|sp| sp.block && sp.bg != 0 && start >= sp.start && start < sp.end)
                        .min_by_key(|sp| sp.end - sp.start)
                        .and_then(|sp| css_paint(sp.bg)) {
                        c.rounded_rect(cx - 10, y, width + 20, h, 7, bg, 255);
                    }
                }
                if tab.find_open && tab.find_at != usize::MAX
                    && tab.find_at < end && tab.find_at + tab.find_len > start {
                    c.rounded_rect(cx - 6, y, width + 12, h, 7, Color::hex(0xd6e9ff), 255);
                }
                if kind == 7 {
                    c.rect_alpha(cx, y + 12, width, 2, Color::hex(0xc9d9ee), 255);
                } else if (8..=17).contains(&kind) {
                    // The page's own PNG, decoded at fetch and drawn
                    // in place, centred and never enlarged.
                    let at = (text[start + 2] - b'0') as usize;
                    let slot = tab.img_slot.get(at).copied().unwrap_or(255) as usize;
                    if slot < browser::MAX_IMAGES && tab.img_w[slot] > 0 {
                        let (sw, sh) = (tab.img_w[slot] as i32, tab.img_h[slot] as i32);
                        let mut dw = sw.min(width);
                        let mut dh = (sh * dw / sw).max(1);
                        if dh > h - 8 { dh = h - 8; dw = (sw * dh / sh).max(1); }
                        let x0 = cx + (width - dw) / 2;
                        let pixels = &br_pixels()[self.br_tab][slot];
                        for yy in 0..dh {
                            for xx in 0..dw {
                                let i = ((yy * sh / dh) * sw + xx * sw / dw) as usize * 3;
                                c.pixel(x0 + xx, y + 4 + yy,
                                    Color(pixels[i], pixels[i + 1], pixels[i + 2]));
                            }
                        }
                        c.rounded_stroke(x0, y + 4, dw, dh, 8, Color::hex(0xc9d9ee), 255);
                    }
                } else if kind != 6 && kind != 18 && end > start {
                    let style = browser_line_style(kind);
                    let indent = if matches!(kind, 4 | 5) { 30 } else { 0 };
                    let rtl = text[start..end].iter().any(|&b| b >= 0x80);
                    let line_style = style_at(&tab.styles[..tab.style_count], start);
                    let color = line_style.and_then(|sp| css_paint(sp.fg))
                        .unwrap_or(if matches!(kind, 1 | 2 | 3) {
                            Color::hex(0x0a2c54)
                        } else if kind == 5 { muted } else { ink });
                    let align = line_style.map_or(0, |sp| sp.align);
                    let first_of_item = kind == 4 && start >= 2
                        && &text[start - 2..start] == b"- "
                        && (start == 2 || text[start - 3] == b'\n');
                    if first_of_item {
                        c.circle(if rtl { cx + width - 10 } else { cx + 10 }, y + 14, 4,
                            ACCENT, 255);
                    }
                    if kind == 5 {
                        c.rounded_rect(if rtl { cx + width - 4 } else { cx }, y + 3, 4, h - 6, 2,
                            ACCENT, 255);
                    }
                    let link_ink = Color::hex(0x0b66c3);
                    let under = y + if kind == 1 { 52 } else { 26 };
                    if rtl {
                        // Arabic, shaped by the kernel's own code and
                        // right-aligned; a link inside it is overdrawn
                        // blue at its logical place and underlined.
                        let line = core::str::from_utf8(&text[start..end]).unwrap_or("");
                        let lw = text_width(style, line, true);
                        let right = if align == 2 { cx + (width + lw) / 2 }
                            else if align == 1 { cx + indent + lw }
                            else { cx + width - indent };
                        draw_text(c, style, right - lw, y + 3, line, color, true);
                        if line_style.is_some_and(|sp| sp.bold) && kind == 0 {
                            draw_text(c, style, right - lw + 1, y + 3, line, color, true);
                        }
                        for link in &tab.links[..tab.link_count] {
                            let (ls, le) = (link.start.max(start), link.end.min(end));
                            if ls < le {
                                let before = core::str::from_utf8(&text[start..ls]).unwrap_or("");
                                let word = core::str::from_utf8(&text[ls..le]).unwrap_or("");
                                let x = right - text_width(style, before, true)
                                    - text_width(style, word, true);
                                let nx = draw_text(c, style, x, y + 3, word, link_ink, true);
                                if nx > x {
                                    c.rounded_rect(x, under, nx - x, 2, 1, link_ink, 255);
                                }
                            }
                        }
                    } else {
                        // One line in runs, split at every link and
                        // CSS boundary: the site's colour, weight,
                        // underline and inline background, a link
                        // still blue so it stays findable.
                        let lw = styled_width(style, &text[start..end]);
                        let x0 = if align == 2 { cx + (width - lw).max(0) / 2 }
                            else if align == 3 { cx + width - lw }
                            else { cx + indent };
                        let (mut x, mut i) = (x0, start);
                        while i < end {
                            let link = tab.links[..tab.link_count]
                                .iter()
                                .find(|link| i >= link.start && i < link.end);
                            let mut run_end = end;
                            for at in tab.links[..tab.link_count].iter()
                                .flat_map(|l| [l.start, l.end])
                                .chain(tab.styles[..tab.style_count].iter()
                                    .flat_map(|sp| [sp.start, sp.end])) {
                                if at > i && at < run_end { run_end = at; }
                            }
                            let sp = style_at(&tab.styles[..tab.style_count], i);
                            let run_color = if link.is_some() { link_ink }
                                else { sp.and_then(|sp| css_paint(sp.fg)).unwrap_or(color) };
                            if let Some(bg) = sp.filter(|sp| !sp.block)
                                .and_then(|sp| css_paint(sp.bg)) {
                                c.rounded_rect(x - 2, y + 2,
                                    styled_width(style, &text[i..run_end]) + 4, h - 4, 5, bg, 255);
                            }
                            let next_x = c.text_bytes(style_fonts(style).0, x, y + 3,
                                &text[i..run_end], run_color);
                            if sp.is_some_and(|sp| sp.bold) && kind == 0 {
                                c.text_bytes(style_fonts(style).0, x + 1, y + 3,
                                    &text[i..run_end], run_color);
                            }
                            if (link.is_some() || sp.is_some_and(|sp| sp.underline))
                                && next_x > x {
                                c.rounded_rect(x, under, next_x - x, 2, 1, run_color, 255);
                            }
                            x = next_x;
                            i = run_end;
                        }
                    }
                }
                y += h;
            }
            if total > visible {
                // A slim bar at the page's own edge, only when the
                // page really runs past the window; its click is
                // the same track content_click reads.
                let (thumb_y, thumb_h) = scrollbar_thumb(ty + 8, th - 16, total, visible, first);
                c.rounded_rect(w.x + w.w - 13, thumb_y, 7, thumb_h, 3,
                    Color::hex(0x9db8d8), 255);
            }
        }
        if tab.find_open {
            let (fx, fy, fw, fh) = (w.x + w.w - 380, w.y + 106, 360, 46);
            c.rounded_rect(fx, fy + 3, fw, fh, 12, Color::hex(0x7e97b8), 90);
            c.rounded_rect(fx, fy, fw, fh, 12, WHITE, 255);
            c.rounded_stroke(fx, fy, fw, fh, 12, Color::hex(0x7fb6e8), 255);
            let shown = &tab.find[..tab.find_len];
            if shown.is_empty() {
                draw_text(c, Style::Ui, fx + 16, fy + 13,
                    if self.arabic { "ابحث بالصفحة، وبعدها Enter" } else { "Find in page, then Enter" },
                    muted, self.arabic);
            } else {
                let text = core::str::from_utf8(shown).unwrap_or("");
                let rtl = shown.iter().any(|&b| b >= 0x80);
                draw_text(c, Style::Ui, fx + 16, fy + 13, text, ink, rtl);
            }
            let mut count = [0u8; 24]; let mut n = 0;
            append_num(&mut count, &mut n, tab.find_index.min(tab.find_count) as u64);
            append_bytes(&mut count, &mut n, b"/");
            append_num(&mut count, &mut n, tab.find_count as u64);
            c.text_bytes(&font::UI, fx + fw - 16 - styled_width(Style::Ui, &count[..n]), fy + 13, &count[..n], muted);
        }
        // The status bar: what the page really was, and the tab limit.
        let mut status_len = tab.status_len;
        while status_len > 0 && small_width(&tab.status[..status_len]) > w.w - 150 {
            status_len -= 1;
        }
        c.text_bytes(&font::SMALL, w.x + 16, w.y + w.h - 19, &tab.status[..status_len],
            if tab.status[..tab.status_len].starts_with(b"Error") {
                Color::hex(0xff8a7a)
            } else { MUTED });
        let mut count = [0u8; 24];
        let mut n = 0;
        append_num(&mut count, &mut n, self.br_tab_count as u64);
        append_bytes(&mut count, &mut n, b"/4 tabs");
        c.text_bytes(&font::SMALL, w.x + w.w - 16 - small_width(&count[..n]),
            w.y + w.h - 19, &count[..n], MUTED);
        if self.br_menu_open {
            self.draw_browser_menu(c, w);
        }
    }

    fn draw_terminal(&self, c: &Canvas, w: Window) {
        self.button(c, w.x + w.w - 196, w.y + 56, 168, "Run HELLO.EXE");
        label(
            c,
            self.arabic,
            Style::Small,
            w.x + 24,
            w.y + 66,
            "Real disk, real ring 3",
            "قرص حقيقي وعمليات حقيقية",
            MUTED,
        );
        c.rounded_rect(
            w.x + 16,
            w.y + 102,
            w.w - 32,
            w.h - 122,
            16,
            Color::hex(0x03030c),
            205,
        );
        let visible = self.terminal_visible();
        let most = max_scroll(self.line_count, visible);
        let start = most.saturating_sub(self.term_back);
        let mut y = w.y + 114;
        for i in start..(start + visible).min(self.line_count) {
            c.text_bytes(
                &font::SMALL,
                w.x + 30,
                y,
                &self.lines[i][..self.line_lens[i]],
                INK,
            );
            y += 20;
        }
        // A 128-byte line in a narrower window: the tail is what
        // is being typed, so the tail is what is shown.
        let capacity = (((w.w - 70) / 7).max(20) as usize).saturating_sub(7);
        let shown = self.input_len.min(capacity);
        let mut prompt = [0u8; 140];
        prompt[..7].copy_from_slice(b"flow:/ ");
        prompt[7..7 + shown].copy_from_slice(&self.input[self.input_len - shown..self.input_len]);
        c.text_bytes(&font::SMALL, w.x + 30, y, &prompt[..7 + shown], GREEN);
        if TICKS.load(Ordering::SeqCst) / 50 % 2 == 0 {
            let cx = w.x + 30 + (7 + shown) as i32 * 7;
            c.rounded_rect(cx + 2, y + 1, 7, 15, 2, ACCENT, 230);
        }
        draw_scrollbar(
            c,
            w.x + w.w - 30,
            w.y + 110,
            w.h - 138,
            self.line_count,
            visible,
            start,
        );
    }
}

// ---- the wave wallpaper -------------------------------------------------------
// Our own clean blue wave, computed, never a picture: a deep navy
// sky, four soft pools of light, silky translucent ribbons rising
// to the right with a lit crest each, and four ocean layers below
// whose foam edges catch the light.  Integer arithmetic only, one
// sine table, and every curve is a function of x alone, so a column
// is priced once.  The caller caches the result as the desktop base
// (main.rs), so this whole picture is drawn at boot and when the
// setting changes -- never on a frame, a key or a drag.

/// sin of a turn in 1024ths, scaled by 1024, linearly interpolated
/// between 64 table points: smooth enough that no step is visible
/// in a curve a screen wide.

/// A sun behind a cloud, for the lock bar's weather place.  No
/// weather service is read, so beside it stands "--" and a degree
/// ring, never an invented temperature.
fn draw_weather_glyph(c: &Canvas, cx: i32, cy: i32) {
    let sun = Color::hex(0xffc83d);
    for (dx, dy) in [(0, -10), (7, -7), (10, 0), (-7, -7), (-10, 0)] {
        c.line(
            cx - 6 + dx * 2 / 3,
            cy - 4 + dy * 2 / 3,
            cx - 6 + dx,
            cy - 4 + dy,
            2,
            sun,
            255,
        );
    }
    c.circle(cx - 6, cy - 4, 6, sun, 255);
    let cloud = WHITE;
    c.circle(cx - 2, cy + 3, 7, cloud, 255);
    c.circle(cx + 6, cy + 1, 8, cloud, 255);
    c.circle(cx + 13, cy + 4, 6, cloud, 255);
    c.rounded_rect(cx - 8, cy + 2, 27, 8, 4, cloud, 255);
    c.rounded_rect(cx - 8, cy + 8, 27, 2, 1, Color::hex(0xbcd9ea), 200);
}

/// The battery place in the lock bar: a clear battery outline with
/// no fill and no percentage, because no AML battery is read yet.
/// The shape the author asked for, with nothing invented inside it.
fn draw_battery_glyph(c: &Canvas, x: i32, cy: i32) {
    c.rounded_stroke(x, cy - 8, 32, 16, 5, WHITE, 240);
    c.rounded_rect(x + 34, cy - 4, 4, 8, 2, WHITE, 220);
    // A quiet dash where a level would go: not read, not faked.
    c.line(x + 11, cy, x + 21, cy, 3, Color::hex(0xd6ecf7), 230);
}

/// the author's circular profile, drawn in code at the agreed size:
/// a pale sky and the blue wave inside the disc, and a person in
/// front of it -- hair, face and shoulders, flat and shaded, not a
/// bare initial.  No photo of anyone exists in this system, so
/// this is an avatar illustration, and it says so by looking like
/// one.  Per pixel inside the circle, so nothing spills out.
fn draw_lock_avatar(c: &Canvas, cx: i32, cy: i32, r: i32) {
    // A real soft shadow: wide and faint, then tighter and
    // deeper, all dropped below the disc.
    c.circle(cx, cy + r / 5, r + 10, Color::hex(0x021a44), 42);
    c.circle(cx, cy + r / 7, r + 5, Color::hex(0x021a44), 58);
    c.circle(cx + 1, cy + 6, r, Color::hex(0x042a5e), 105);
    // Features were drawn for r=52; k scales them with the disc,
    // so a bigger profile is a bigger face, not a small face in
    // a big circle.
    let k = |v: i32| v * r / 52;
    let in_ellipse = |dx: i32, dy: i32, ex: i32, ey: i32, rx: i32, ry: i32| {
        let (x, y) = ((dx - ex) as i64, (dy - ey) as i64);
        x * x * (ry as i64) * (ry as i64) + y * y * (rx as i64) * (rx as i64)
            <= (rx as i64) * (rx as i64) * (ry as i64) * (ry as i64)
    };
    for dy in -r..=r {
        for dx in -r..=r {
            if dx * dx + dy * dy > r * r {
                continue;
            }
            // Sky warming to cream, then the wave.
            let t = ((dy + r) * 255 / (2 * r).max(1)) as u32;
            let mut ink = Color::hex(0x7ec3e8).lerp(Color::hex(0xf2e3c2), t);
            let crest = r / 5 + 7 * wave_sin(dx * 1024 / 90) / 1024;
            if dy > crest {
                ink = Color::hex(0x1a6bc0).lerp(
                    Color::hex(0x0a3a75),
                    (((dy - crest) * 255) / r.max(1)).clamp(0, 255) as u32,
                );
            }
            if (dy - crest).abs() <= 1 {
                ink = WHITE;
            }
            // Shoulders: a navy top with a lighter collar.
            if in_ellipse(dx, dy, 0, r + 4, r * 7 / 8, r * 3 / 4) {
                ink = Color::hex(0x123355).lerp(
                    Color::hex(0x27588c),
                    ((dx + r) * 255 / (2 * r).max(1)).clamp(0, 255) as u32,
                );
            }
            if in_ellipse(dx, dy, 0, r * 3 / 5, k(13), k(10)) {
                ink = Color::hex(0xe8f2f8);
            }
            // Neck, then the face.
            if dx.abs() <= k(9) && (r / 4..=r * 3 / 5).contains(&dy) {
                ink = Color::hex(0xd99a72);
            }
            if in_ellipse(dx, dy, 0, k(-4), k(25), k(30)) {
                ink = Color::hex(0xdfa075).lerp(
                    Color::hex(0xf5c79c),
                    ((dx + k(25)) * 255 / k(50).max(1)).clamp(0, 255) as u32,
                );
            }
            // Ears.
            if in_ellipse(dx, dy, k(-25), 0, k(5), k(8)) || in_ellipse(dx, dy, k(25), 0, k(5), k(8))
            {
                ink = Color::hex(0xe8ad82);
            }
            // Hair: a dark cap sweeping over the top of the face.
            if in_ellipse(dx, dy, 0, k(-14), k(27), k(24)) && dy < k(-10) + dx / 6 {
                ink = Color::hex(0x1d130e).lerp(
                    Color::hex(0x4a3423),
                    ((dx + k(27)) * 255 / k(54).max(1)).clamp(0, 255) as u32,
                );
            }
            // Beard along the jaw, mouth left clear.
            if in_ellipse(dx, dy, 0, k(6), k(24), k(21))
                && dy > k(11)
                && !in_ellipse(dx, dy, 0, k(15), k(10), k(6))
            {
                ink = Color::hex(0x2e2018);
            }
            c.blend(cx + dx, cy + dy, ink, 255);
        }
    }
    // Brows, eyes, nose and a smile, over the flat shapes.
    let dark = Color::hex(0x241a14);
    c.line(
        cx - k(16),
        cy - k(8),
        cx - k(5),
        cy - k(9),
        k(3).max(2),
        dark,
        255,
    );
    c.line(
        cx + k(5),
        cy - k(9),
        cx + k(16),
        cy - k(8),
        k(3).max(2),
        dark,
        255,
    );
    c.circle(cx - k(10), cy - k(2), k(3).max(2), dark, 255);
    c.circle(cx + k(10), cy - k(2), k(3).max(2), dark, 255);
    c.circle(cx - k(9), cy - k(3), 1, WHITE, 220);
    c.circle(cx + k(11), cy - k(3), 1, WHITE, 220);
    c.line(cx, cy, cx - 1, cy + k(9), 2, Color::hex(0xc98a5e), 255);
    for dx in -6..=6 {
        let y = cy + k(14) + k((36 - dx * dx) / 14);
        c.circle(cx + k(dx), y, k(1).max(1), Color::hex(0x8a4a38), 255);
    }
    // Glass over the portrait: a breath of light high on the
    // disc, a bright rim, and a cyan hairline just inside it.
    c.glow_ellipse(cx - r / 3, cy - r * 2 / 3, r * 2 / 3, r / 3, WHITE, 52);
    c.ring(cx, cy, r + 2, 1, Color::hex(0xbfdeff), 120);
    c.ring(cx, cy, r, 3, WHITE, 250);
    c.ring(cx, cy, r - 4, 1, Color::hex(0x9fd4f5), 170);
}

fn wave_sin(phase: i32) -> i32 {
    const TABLE: [i32; 64] = [
        0, 100, 200, 297, 392, 483, 569, 650, 724, 792, 851, 903, 946, 980, 1004, 1019, 1024, 1019,
        1004, 980, 946, 903, 851, 792, 724, 650, 569, 483, 392, 297, 200, 100, 0, -100, -200, -297,
        -392, -483, -569, -650, -724, -792, -851, -903, -946, -980, -1004, -1019, -1024, -1019,
        -1004, -980, -946, -903, -851, -792, -724, -650, -569, -483, -392, -297, -200, -100,
    ];
    let phase = phase.rem_euclid(1024);
    let i = (phase / 16) as usize;
    let f = phase % 16;
    TABLE[i] + (TABLE[(i + 1) % 64] - TABLE[i]) * f / 16
}

struct WavePalette {
    sky: (Color, Color),
    glows: [Color; 4],
    ribbons: [Color; 4],
    layers: [(Color, Color); 4],
    foam: Color,
}

fn wallpaper_palette(variant: u8) -> WavePalette {
    let c = Color::hex;
    match variant {
        // Ocean: the same wave in teal.
        1 => WavePalette {
            sky: (c(0x03161e), c(0x06404e)),
            glows: [c(0x0a7a8a), c(0x07506a), c(0x0a8a7a), c(0x0a4a7a)],
            ribbons: [c(0x128a9a), c(0x1ec2c8), c(0x0a5a7a), c(0x1a9ab8)],
            layers: [
                (c(0x0a5f74), c(0x06384a)),
                (c(0x0c7488), c(0x07465a)),
                (c(0x0f8c9e), c(0x095a6e)),
                (c(0x14a8b4), c(0x0c7084)),
            ],
            foam: c(0xd8fbff),
        },
        // Sunset: indigo water under a coral sky, still our wave.
        2 => WavePalette {
            sky: (c(0x140a2e), c(0x3d1650)),
            glows: [c(0x8a2a6a), c(0x4a1a7a), c(0xb04a4a), c(0x5b2a8a)],
            ribbons: [c(0x7a2a8a), c(0xd86a6a), c(0x3d2a8a), c(0xb04a7a)],
            layers: [
                (c(0x2a2a7a), c(0x171244)),
                (c(0x35358c), c(0x1d1854)),
                (c(0x27448c), c(0x16245c)),
                (c(0x1d5a9e), c(0x12366e)),
            ],
            foam: c(0xffe0d8),
        },
        // Flow, the default the author asked for: a clean blue wave (2026-12-15: blue again, with only confirm buttons and the progress bar orange; colour only).
        _ => WavePalette {
            sky: (c(0x051424), c(0x0a3562)),
            glows: [c(0x1163b8), c(0x0b437d), c(0x0a57a8), c(0x2766a8)],
            ribbons: [c(0x1b74d0), c(0x2f8ae8), c(0x145da8), c(0x3d9cff)],
            layers: [
                (c(0x0d4d8f), c(0x08335f)),
                (c(0x115fb0), c(0x0a3d72)),
                (c(0x176ec8), c(0x0c4886)),
                (c(0x1d79d8), c(0x0f549c)),
            ],
            foam: c(0xd8f4ff),
        },
    }
}

/// One curve of the wave at column `x`: base, slope and amplitude in
/// thousandths of the height, frequency in hundredths of a turn
/// across the screen, phase in 1024ths of a turn.
fn wave_curve16(
    x: i32,
    w: i32,
    h: i32,
    base: i32,
    slope: i32,
    amp: i32,
    freq: i32,
    phase: i32,
) -> i32 {
    let u = x * 1000 / w.max(1);
    let sin = wave_sin(phase + u * freq * 1024 / 100_000);
    // Thousandths of the height, kept in 1024ths until the end, out
    // in sixteenths of a pixel: a crest rounded to whole pixels
    // first stair-steps across a wide screen.
    let m = base as i64 * 1024 + slope as i64 * u as i64 * 1024 / 1000 + amp as i64 * sin as i64;
    (m * h as i64 * 16 / (1000 * 1024)) as i32
}

fn wave_curve(
    x: i32,
    w: i32,
    h: i32,
    base: i32,
    slope: i32,
    amp: i32,
    freq: i32,
    phase: i32,
) -> i32 {
    wave_curve16(x, w, h, base, slope, amp, freq, phase) / 16
}

/// One lit crest at a sixteenth-pixel height: the light is spread
/// over the rows it truly crosses, so the line glides instead of
/// scratching from row to row.
fn wave_crest(c: &Canvas, x: i32, y16: i32, ink: Color, peak: u32) {
    for y in y16 / 16 - 3..=y16 / 16 + 3 {
        let d = (y * 16 + 8 - y16).abs();
        let f = (44 - d).max(0) as u32;
        c.blend(x, y, ink, peak * f * f / (44 * 44));
    }
}

pub fn draw_wallpaper(c: &Canvas, variant: u8) {
    let (w, h) = (c.width, c.height);
    let p = wallpaper_palette(variant);
    // Sky: navy deepening up and to the left, lit toward the right.
    for y in 0..h {
        let row = y * 820 / h.max(1);
        for x in 0..w {
            let t = (row + x * 260 / w.max(1)).min(1000);
            c.pixel(x, y, p.sky.0.lerp(p.sky.1, (t * 255 / 1000) as u32));
        }
    }
    c.glow_ellipse(w * 4 / 5, h / 10, w * 11 / 20, h * 2 / 5, p.glows[0], 200);
    c.glow_ellipse(w / 8, h / 5, w * 2 / 5, h / 3, p.glows[1], 190);
    c.glow_ellipse(w * 3 / 5, h * 2 / 5, w / 2, h * 3 / 10, p.glows[2], 110);
    c.glow_ellipse(w * 19 / 20, h * 3 / 5, w / 3, h * 2 / 5, p.glows[3], 130);
    // Silky ribbons: a translucent band with a squared falloff, and
    // one thin lit crest near its top edge.  Only the band's own
    // rows are touched, per column.
    let ribbons = [
        (580, -340, 55, 115, 410, 128u32, 75),
        (500, -300, 45, 115, 922, 96, 45),
        (660, -280, 70, 90, 205, 140, 100),
        (360, -180, 35, 140, 819, 56, 30),
    ];
    for (i, &(base, slope, amp, freq, phase, alpha, thick)) in ribbons.iter().enumerate() {
        let thick = (thick * h / 1000).max(4);
        for x in 0..w {
            let cy = wave_curve(x, w, h, base, slope, amp, freq, phase);
            for y in (cy - thick).max(0)..=(cy + thick).min(h - 1) {
                let d = (y - cy) * 256 / thick;
                let f = (256 - d * d / 256).max(0) as u32;
                c.blend(x, y, p.ribbons[i], alpha * f * f / 65536);
            }
            let crest = wave_curve16(x, w, h, base, slope, amp, freq, phase) - thick * 12;
            wave_crest(c, x, crest, p.foam, 86);
        }
    }
    // The ocean: four filled layers, each lit at its crest and
    // deepening below it, with a foam edge that breaks up a little
    // along its length instead of ruling a line.
    let layers = [
        (700, -45, 35, 120, 33),
        (780, -45, 40, 100, 391),
        (860, -45, 32, 150, 652),
        (930, -45, 26, 125, 195),
    ];
    for (i, &(base, slope, amp, freq, phase)) in layers.iter().enumerate() {
        let (top, bottom) = p.layers[i];
        for x in 0..w {
            let y16 = wave_curve16(x, w, h, base, slope, amp, freq, phase)
                + 12 * h * 16 / 1000 * wave_sin(phase * 2 + x * 143 * 1024 / w.max(1) / 100) / 1024;
            let cy = y16 / 16;
            for y in cy.max(0)..h {
                let depth = ((y - cy) * 4 * 255 / h.max(1)).min(255) as u32;
                c.pixel(x, y, top.lerp(bottom, depth));
            }
            // A breath of light just under the crest, then the foam.
            for dy in 2..18 {
                c.blend(x, cy + dy, p.ribbons[1], (34 - dy * 2).max(0) as u32);
            }
            let broken = 200 + wave_sin(x * 1024 / 190 + phase) * 42 / 1024;
            wave_crest(c, x, y16, p.foam, broken as u32);
        }
    }
    // A few quiet stars in the upper sky, the same ones every boot:
    // a fixed linear congruential walk, not a clock.
    let mut seed = 0x2545_f491u32;
    for _ in 0..120 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let x = (seed >> 8) as i32 % w.max(1);
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let y = (seed >> 8) as i32 % (h * 3 / 5).max(1);
        c.blend(x, y, p.foam, 40 + (seed >> 24) % 110);
    }
}

/// The boot page the author chose on 2026-12-17 (mockup 3, the
/// night glass card): deep blue, the EN/عربي pill up top, a glass
/// card in the middle with the current wave icon, the Flow OS
/// name, جاري بدء التشغيل / Starting up…, and the orange loading
/// bar.  `permille` is real boot progress from kernel_main's
/// stages; nothing here waits, animates or delays the boot, and
/// the first desktop/lock frame replaces it the moment it exists.
pub fn draw_boot_page(c: &Canvas, permille: i32) {
    let (w, h) = (c.width, c.height);
    let x = |v: i32| v * w / 1280;
    let y = |v: i32| v * h / 800;
    let hex = Color::hex;
    c.gradient_rect(0, 0, w, h, hex(0x0e3066), hex(0x051430));
    c.glow_ellipse(w / 2, y(330), x(340), y(300), hex(0x146edc), 150);
    // Quiet wave lines along the bottom, as in the mockup.
    for k in 0..4 {
        let base = y(620 + k * 26);
        let alpha = (70 - k * 14).max(10) as u32;
        for px in 0..w {
            let phase = px * 1024 / w.max(1) * 9 / 4 + k * 90;
            let py = base + wave_sin(phase) * y(18) / 1024;
            c.blend(px, py, hex(0x5ab4ff), alpha);
            c.blend(px, py + 1, hex(0x5ab4ff), alpha / 2);
        }
    }
    // The EN/عربي pill, like the top bar's.
    c.rounded_rect(x(565), y(56), x(150), y(44), y(22), hex(0x0a1a36), 215);
    c.rounded_stroke(x(565), y(56), x(150), y(44), y(22), hex(0x8cb8f5), 110);
    let en_w = text_width(Style::UiBold, "EN", false);
    draw_text(c, Style::UiBold, x(605) - en_w / 2, y(67), "EN", WHITE, false);
    let ar_w = text_width(Style::UiBold, "عربي", true);
    draw_text(c, Style::UiBold, x(675) - ar_w / 2, y(67), "عربي",
              hex(0xaad2fa), true);
    // The glass card.
    c.shadow(x(330), y(210), x(620), y(350), x(36), y(10), 200);
    c.rounded_rect(x(330), y(210), x(620), y(350), x(36), hex(0x103468), 175);
    c.rounded_stroke(x(330), y(210), x(620), y(350), x(36), hex(0xa0cdff), 105);
    // The current wave icon, not a redesign.
    flow_mark(c, x(390), y(268), x(190));
    // Name and the two starting lines.
    draw_display_scaled(c, x(630), y(292), "Flow OS", WHITE, 820);
    draw_display_scaled(c, x(631), y(292), "Flow OS", WHITE, 820);
    draw_text(c, Style::Title, x(634), y(378), "جاري بدء التشغيل",
              hex(0xc3e1ff), true);
    draw_text(c, Style::Ui, x(634), y(432), "Starting up...",
              hex(0xa0c8f0), false);
    // The orange loading bar: track, then the real fraction.
    let (bx, by, bw) = (x(390), y(500), x(500));
    c.rounded_rect(bx, by, bw, y(6).max(4), 3, WHITE, 60);
    let filled = bw * permille.clamp(0, 1000) / 1000;
    if filled > 0 {
        c.rounded_rect(bx, by, filled, y(6).max(4), 3, hex(0xff8c1a), 255);
    }
}

/// A colour along a few stops, `t` in thousandths.
fn lock_stops(t: i32, stops: &[(i32, Color)]) -> Color {
    for pair in stops.windows(2) {
        let ((a, ca), (b, cb)) = (pair[0], pair[1]);
        if t <= b {
            return ca.lerp(cb, ((t - a).max(0) * 255 / (b - a).max(1)) as u32);
        }
    }
    stops[stops.len() - 1].1
}

/// The lock screen's own wallpaper, the picture the author settled
/// on: a pale morning sky warming to cream at the horizon and one
/// clean glass wave under it -- a single lit crest, a translucent
/// sheet to the right, and soft folds of light in deep blue below.
/// No stars, no ruled lines, no second ocean.  Computed like the
/// desktop wave, never a picture, and cached by draw_lock in the
/// renderer's backdrop buffer so it is drawn once, not per frame.
fn draw_lock_wallpaper(c: &Canvas) {
    let (w, h) = (c.width, c.height);
    let hex = Color::hex;
    for y in 0..h {
        let row = lock_stops(
            y * 1000 / h.max(1),
            &[
                (0, hex(0x357fcc)),
                (120, hex(0x6daed6)),
                (220, hex(0xa8c6d4)),
                (310, hex(0xd9d5c2)),
                (400, hex(0xe7dcbe)),
                (1000, hex(0xb8c8d8)),
            ],
        );
        for x in 0..w {
            c.pixel(x, y, row);
        }
    }
    c.glow_ellipse(w / 2, h * 5 / 16, w / 2, h / 5, hex(0xf3e3bd), 110);
    c.glow_ellipse(w / 14, 0, w * 2 / 5, h / 4, hex(0x2f8fc6), 95);
    c.glow_ellipse(w * 19 / 20, h / 32, w * 3 / 8, h / 5, hex(0x63b6dc), 75);
    // One crest: a mound to the left, a quiet dip in the middle
    // where the cream sky shows, and the wave rising again to the
    // right edge.  A cosine of a little under one turn, in
    // sixteenths of a pixel so the lit edge glides.
    let crest16 = |x: i32| -> i32 {
        let u = x * 1000 / w.max(1);
        let mid = (355 - u * 15 / 1000) * h * 16 / 1000;
        let cos = wave_sin(256 + (u - 140) * 1024 / 860);
        mid - 53 * h * 16 / 1000 * cos / 1024
    };
    for x in 0..w {
        let u = x * 1000 / w.max(1);
        let cy = crest16(x) / 16;
        let top = lock_stops(
            u,
            &[
                (0, hex(0x176dc6)),
                (350, hex(0x0b55bd)),
                (680, hex(0x1673c9)),
                (1000, hex(0x639fdd)),
            ],
        );
        let bottom = lock_stops(
            u,
            &[
                (0, hex(0x07519e)),
                (450, hex(0x063d9c)),
                (1000, hex(0x0d5bad)),
            ],
        );
        for y in cy.max(0)..h {
            let depth = ((y - cy) * 255 / (h - cy).max(1)).min(255) as u32;
            c.pixel(x, y, top.lerp(bottom, depth));
        }
        // The pale glass sheet the crest turns into on the right,
        // and the teal face of the mound on the left: both feather
        // out downward instead of ending in an edge.
        let sheet = ((u - 340) * 255 / 250).clamp(0, 255) as u32;
        let thick = (16 + (u - 380).max(0) * 190 / 620) * h / 1000;
        for dy in 0..thick.max(1) {
            let f = (255 - dy * 255 / thick.max(1)) as u32;
            c.blend(
                x,
                cy + dy,
                hex(0xbfd7ef),
                sheet * f * f / 255 / 255 * 160 / 255,
            );
        }
        let teal = (255 - (u - 100).abs() * 255 / 300).clamp(0, 255) as u32;
        let thick = h * 7 / 25;
        for dy in 0..thick {
            let f = (255 - dy * 255 / thick) as u32;
            c.blend(
                x,
                cy + dy,
                hex(0x3578bd),
                teal * f * f / 255 / 255 * 100 / 255,
            );
        }
    }
    // Soft pools: light in the lower corners, deep royal in the
    // middle, so the water has somewhere for the eye to rest.
    c.glow_ellipse(w / 7, h * 3 / 5, w / 3, h / 4, hex(0x1d8fc0), 100);
    c.glow_ellipse(w / 2, h * 4 / 5, w * 2 / 5, h * 7 / 20, hex(0x0646b8), 125);
    c.glow_ellipse(
        w * 7 / 8,
        h * 19 / 20,
        w * 3 / 8,
        h * 3 / 8,
        hex(0x9fc6c2),
        145,
    );
    c.glow_ellipse(w / 14, h, w / 3, h / 3, hex(0x7fa8b4), 115);
    c.glow_ellipse(w / 3, h, w * 7 / 25, h * 7 / 25, hex(0x06367e), 105);
    c.glow_ellipse(w * 7 / 10, h * 3 / 5, w / 3, h / 5, hex(0x2d8fca), 70);
    // Broad folds following the crest, light and shadow in turn,
    // each a squared falloff with no line anywhere in it.
    for &(off, amp, phase, width, ink, alpha) in &[
        (70, 35, 80, 42, hex(0x3db2d4), 90u32),
        (130, 48, 360, 60, hex(0x063f9e), 75),
        (205, 38, 650, 52, hex(0x2d8fc8), 65),
        (295, 52, 195, 75, hex(0x073a8c), 60),
        (400, 42, 555, 68, hex(0x4d9fc0), 45),
        (510, 50, 850, 85, hex(0x062f78), 42),
    ] {
        let (off, amp, width) = (off * h / 1000, amp * h / 1000, (width * h / 1000).max(4));
        for x in 0..w {
            let u = x * 1000 / w.max(1);
            let cy = crest16(x) / 16;
            let yy =
                cy + off + amp * wave_sin(phase + u * 720 / 1000) / 1024 + (u - 500) * h / 8000;
            for y in (yy - width).max(cy + 8)..=(yy + width).min(h - 1) {
                let d = (y - yy) * 255 / width;
                let f = (255 - d * d / 255).max(0) as u32;
                c.blend(x, y, ink, alpha * f * f / 65536);
            }
        }
    }
    // Lighting, baked in once with the cached wallpaper: the
    // sun blooming in the dip of the horizon, a quiet halo where
    // the profile will sit, deep corners, and sparse glints on
    // the water.  Rich, but nothing new to read -- no clutter.
    c.glow_ellipse(w / 2, h * 3 / 8, w / 4, h / 7, hex(0xf7e3b0), 150);
    c.glow_ellipse(w / 2, h * 3 / 8, w / 9, h / 14, hex(0xfff3d0), 130);
    let py = if h >= 700 { h / 2 + 70 } else { h - 210 };
    c.glow_ellipse(w / 2, py, 270, 200, hex(0x35b6e8), 82);
    c.glow_ellipse(w / 2, py - 20, 150, 115, hex(0xbfdeff), 46);
    c.glow_ellipse(0, h, w / 3, h / 3, hex(0x031e52), 105);
    c.glow_ellipse(w, h, w / 4, h / 4, hex(0x042a66), 72);
    c.glow_ellipse(w / 2, h + h / 8, w * 3 / 5, h / 4, hex(0x031a4a), 92);
    for i in 0..150u32 {
        // Deterministic scatter: same glints every boot.
        let a = i.wrapping_mul(2654435761) >> 9;
        let b = i.wrapping_mul(2246822519) >> 7;
        let x = (a % (w.max(1) as u32)) as i32;
        let cy = crest16(x) / 16;
        let y = cy + 26 + (b % ((h - cy - 50).max(1) as u32)) as i32;
        // Brighter near the crest and the middle, gone at the
        // bottom; a short horizontal fleck, not a star.
        let near = (255 - (y - cy) * 255 / (h / 2).max(1)).clamp(0, 255) as u32;
        let len = 4 + (a >> 5) % 15;
        for dx in 0..len as i32 {
            let f = 255 - (dx * 2 - len as i32).abs() * 255 / len.max(1) as i32;
            c.blend(x + dx, y, hex(0xd8f4ff), near * f as u32 / 255 * 72 / 255);
        }
    }
    // The lit crest itself, and a breath of light just under it.
    for x in 0..w {
        let y16 = crest16(x);
        for dy in 2..20 {
            c.blend(x, y16 / 16 + dy, hex(0xcdf1ff), (52 - dy * 3).max(0) as u32);
        }
        wave_crest(c, x, y16, hex(0xf4fbff), 245);
        // One fainter glass edge echoing the crest below it.
        wave_crest(
            c,
            x,
            y16 + 26 * 16 + 6 * wave_sin(x * 1024 / w.max(1) + 180) / 64,
            hex(0x9fd4f5),
            58,
        );
    }
}

/// The baked display font, scaled up with bilinear sampling: the
/// lock clock is the one big thing on its screen, and the bitmaps
/// were rasterised at half the size it wants to be.  `scale` is in
/// thousandths; ASCII only, which is all a clock is.
fn draw_display_scaled(c: &Canvas, mut x: i32, y: i32, text: &str, color: Color, scale: i32) {
    let font = &font::DISPLAY;
    for byte in text.bytes() {
        let Some(g) = font.glyph(byte) else { continue };
        let (gw, gh) = (g.width as i32, font.height as i32);
        let sample = |sx: i32, sy: i32| -> i32 {
            // sx, sy in 1024ths of a source pixel.
            let (x0, y0) = (sx.div_euclid(1024), sy.div_euclid(1024));
            let (fx, fy) = (sx.rem_euclid(1024), sy.rem_euclid(1024));
            let at = |px: i32, py: i32| -> i32 {
                if px < 0 || py < 0 || px >= gw || py >= gh {
                    0
                } else {
                    font.data[g.offset as usize + (py * gw + px) as usize] as i32
                }
            };
            let top = at(x0, y0) + (at(x0 + 1, y0) - at(x0, y0)) * fx / 1024;
            let low = at(x0, y0 + 1) + (at(x0 + 1, y0 + 1) - at(x0, y0 + 1)) * fx / 1024;
            top + (low - top) * fy / 1024
        };
        for dy in 0..gh * scale / 1000 {
            for dx in 0..gw * scale / 1000 {
                let a = sample(dx * 1024 * 1000 / scale, dy * 1024 * 1000 / scale);
                if a > 0 {
                    c.blend(x + dx - scale / 1000, y + dy, color, a as u32);
                }
            }
        }
        x += g.advance as i32 * scale / 1000;
    }
}

/// The same wave, small, for the Settings choices: sky, one ribbon
/// and two layers in the palette's own colours, clipped by simply
/// never drawing outside the swatch.
fn draw_wave_swatch(c: &Canvas, x: i32, y: i32, w: i32, h: i32, variant: u8) {
    let p = wallpaper_palette(variant);
    c.rounded_gradient(x, y, w, h, 14, p.sky.1, p.sky.0);
    for (i, &(base, amp, freq, phase)) in
        [(560, 90, 120, 33), (720, 80, 100, 391), (870, 60, 150, 652)]
            .iter()
            .enumerate()
    {
        for dx in 4..w - 4 {
            let cy = y + wave_curve(dx, w, h, base, -60, amp, freq, phase);
            for yy in cy.max(y + 3)..y + h - 3 {
                let depth = ((yy - cy) * 4 * 255 / h.max(1)).min(255) as u32;
                c.pixel(x + dx, yy, p.layers[i + 1].0.lerp(p.layers[i + 1].1, depth));
            }
            c.blend(x + dx, cy, p.foam, 210);
            c.blend(x + dx, cy + 1, p.foam, 90);
        }
    }
    c.rounded_stroke(x, y, w, h, 14, WHITE, 90);
}

fn flow_mark(c: &Canvas, x: i32, y: i32, s: i32) {
    c.flow_mark(x, y, s);
}

fn dock_icon(c: &Canvas, index: usize, x: i32, y: i32, s: i32) {
    c.shadow(x, y, s, s, 15, 4, 260);
    match index {
        0 => flow_mark(c, x, y, s),
        1 => {
            c.rounded_gradient(x, y, s, s, 15, Color::hex(0x3d9cff), Color::hex(0x2474c8));
            c.rounded_rect(x + 10, y + 22, 38, 25, 6, Color::hex(0xbfdeff), 255);
            c.rounded_rect(x + 10, y + 16, 18, 9, 4, Color::hex(0x8fc2ff), 255);
        }
        2 => {
            c.rounded_gradient(x, y, s, s, 15, Color::hex(0x2a3138), Color::hex(0x0c1116));
            draw_text(c, Style::UiBold, x + 12, y + 18, ">_", GREEN, false);
        }
        3 => {
            c.rounded_gradient(x, y, s, s, 15, Color::hex(0xf2f4ff), Color::hex(0xc8dcf0));
            for i in 0..4 {
                c.rounded_rect(
                    x + 13,
                    y + 15 + i * 8,
                    32 - (i % 2) * 8,
                    4,
                    2,
                    Color::hex(0x5a799a),
                    255,
                );
            }
            c.triangle(
                (x + 36, y + 46),
                (x + 48, y + 34),
                (x + 42, y + 50),
                Color::hex(0xff433a),
                255,
            );
        }
        4 => {
            c.rounded_gradient(x, y, s, s, 15, Color::hex(0x2a3138), Color::hex(0x10161c));
            c.rounded_rect(x + 11, y + 9, 36, 12, 4, Color::hex(0x9fe4ff), 255);
            for r in 0..3 {
                for col in 0..4 {
                    c.circle(
                        x + 16 + col * 9,
                        y + 30 + r * 9,
                        3,
                        if col == 3 { ACCENT } else { WHITE },
                        235,
                    );
                }
            }
        }
        5 => {
            c.rounded_gradient(x, y, s, s, 15, Color::hex(0x6a7988), Color::hex(0x3c4256));
            c.circle(x + s / 2, y + s / 2, 16, Color::hex(0xdbe3fa), 255);
            for i in 0..8 {
                let (dx, dy) = [
                    (19, 0),
                    (13, 13),
                    (0, 19),
                    (-13, 13),
                    (-19, 0),
                    (-13, -13),
                    (0, -19),
                    (13, -13),
                ][i];
                c.circle(x + s / 2 + dx, y + s / 2 + dy, 5, Color::hex(0xdbe3fa), 255);
            }
            c.circle(x + s / 2, y + s / 2, 7, Color::hex(0x3c4256), 255);
        }
        6 => {
            // Our own globe: a teal sea, pale meridians, one orange
            // shore.  No browser's artwork is being imitated.
            c.rounded_gradient(x, y, s, s, 15, Color::hex(0x0e437a), Color::hex(0x0a2e54));
            let (cx, cy) = (x + s / 2, y + s / 2);
            c.circle(cx, cy, 20, Color::hex(0x1593b8), 255);
            c.ellipse(cx - 7, cy - 5, 9, 6, Color::hex(0x35d97a), 235);
            c.ellipse(cx + 8, cy + 7, 8, 5, ACCENT, 235);
            c.ring(cx, cy, 20, 2, Color::hex(0xd8f4ff), 245);
            c.ellipse_ring(cx, cy, 9, 20, 2, Color::hex(0xd8f4ff), 210);
            c.line(cx - 20, cy, cx + 20, cy, 2, Color::hex(0xd8f4ff), 210);
            c.line(
                cx - 17,
                cy - 11,
                cx + 17,
                cy - 11,
                2,
                Color::hex(0xd8f4ff),
                160,
            );
            c.line(
                cx - 17,
                cy + 11,
                cx + 17,
                cy + 11,
                2,
                Color::hex(0xd8f4ff),
                160,
            );
        }
        7 => {
            // Task Manager: a dark monitor with live bars.
            c.rounded_gradient(x, y, s, s, 15, Color::hex(0x142e4a), Color::hex(0x0a1d30));
            for (i, h) in [26, 14, 32, 20].iter().enumerate() {
                c.rounded_rect(
                    x + 11 + i as i32 * 10,
                    y + 46 - h,
                    7,
                    *h,
                    3,
                    if i == 2 { ACCENT } else { GREEN },
                    255,
                );
            }
            c.rect_alpha(x + 8, y + 47, 42, 2, WHITE, 200);
        }
        8 => {
            // Photos: our own little landscape in a frame.
            c.rounded_gradient(x, y, s, s, 15, Color::hex(0x2a77c8), Color::hex(0x143e6a));
            c.rounded_rect(x + 8, y + 10, 42, 38, 6, Color::hex(0xf2f4ff), 255);
            c.rect_alpha(x + 12, y + 14, 34, 22, Color::hex(0x7ec8f0), 255);
            c.circle(x + 38, y + 21, 5, Color::hex(0xffc84a), 255);
            c.triangle(
                (x + 12, y + 36),
                (x + 26, y + 20),
                (x + 36, y + 36),
                Color::hex(0x2a7a5a),
                255,
            );
            c.triangle(
                (x + 28, y + 36),
                (x + 38, y + 25),
                (x + 46, y + 36),
                Color::hex(0x1a5a44),
                255,
            );
        }
        9 => {
            // Music: a dark disc and an orange note of our drawing.
            c.rounded_gradient(x, y, s, s, 15, Color::hex(0x5a2a7a), Color::hex(0x241038));
            c.circle(x + s / 2, y + s / 2, 20, Color::hex(0x12121e), 255);
            c.ring(x + s / 2, y + s / 2, 15, 2, Color::hex(0x3a3a52), 255);
            c.circle(x + s / 2, y + s / 2, 6, ACCENT, 255);
            c.line(x + 38, y + 14, x + 38, y + 36, 3, WHITE, 255);
            c.line(x + 38, y + 14, x + 47, y + 18, 4, WHITE, 255);
            c.ellipse(x + 33, y + 38, 6, 4, WHITE, 255);
        }
        10 => {
            // Calendar: a page, a red head and day dots.
            c.rounded_gradient(x, y, s, s, 15, Color::hex(0xf2f4ff), Color::hex(0xc8dcf0));
            c.rounded_rect(x + 8, y + 9, 42, 13, 5, Color::hex(0xe04a4a), 255);
            for r in 0..3 {
                for col in 0..4 {
                    c.circle(
                        x + 16 + col * 9,
                        y + 30 + r * 8,
                        3,
                        if r == 1 && col == 2 {
                            ACCENT
                        } else {
                            Color::hex(0x5a799a)
                        },
                        255,
                    );
                }
            }
        }
        11 => {
            // Store & Backup: our own bag with a wave on it.
            c.rounded_gradient(x, y, s, s, 15, Color::hex(0x147a6a), Color::hex(0x0a3d44));
            c.ring(x + s / 2, y + 17, 8, 3, Color::hex(0xd8f4ff), 255);
            c.rounded_rect(x + 12, y + 18, 34, 30, 6, Color::hex(0xf2f4ff), 255);
            c.ellipse(x + 23, y + 36, 8, 5, Color::hex(0x1593b8), 255);
            c.ellipse(x + 36, y + 33, 7, 5, Color::hex(0x35d97a), 255);
            c.circle(x + 31, y + 29, 3, WHITE, 255);
        }
        13 => {
            // Video: our own film strip with a play triangle.
            c.rounded_gradient(x, y, s, s, 15, Color::hex(0x123a6e), Color::hex(0x081c3a));
            c.rounded_rect(x + 13, y + 8, 32, 42, 5, Color::hex(0x0a1428), 255);
            for i in 0..5 {
                c.rounded_rect(x + 6, y + 11 + i * 9, 5, 5, 2, WHITE, 220);
                c.rounded_rect(x + s - 11, y + 11 + i * 9, 5, 5, 2, WHITE, 220);
            }
            c.triangle(
                (x + 23, y + 19),
                (x + 23, y + 39),
                (x + 41, y + 29),
                CYAN,
                255,
            );
        }
        12 => {
            // About: the wave itself, with a plain i over it.
            flow_mark(c, x, y, s);
            c.circle(x + s - 14, y + 14, 10, WHITE, 235);
            draw_text(
                c,
                Style::UiBold,
                x + s - 17,
                y + 4,
                "i",
                Color::hex(0x0a396a),
                false,
            );
        }
        _ => {
            c.rounded_gradient(x, y, s, s, 15, Color::hex(0x2f8ae8), Color::hex(0x146cc8));
            c.triangle(
                (x + 21, y + 15),
                (x + 21, y + 44),
                (x + 45, y + 29),
                WHITE,
                255,
            );
        }
    }
    // One material over every icon: a top sheen and a bright rim, so
    // fifteen drawings read as one set of glass tiles.
    c.rounded_rect(x + 3, y + 3, s - 6, 13, 12, WHITE, 15);
    c.rounded_stroke(x, y, s, s, 15, WHITE, 96);
}

// ---- editor, calculator, settings, clock -------------------------------------
// The v1 applications, rebuilt on the kernel: the editor and the
// settings act on the real data disk through the guarded writer, the
// calculator does fixed-point arithmetic (exact decimal behaviour;
// the kernel does save per-task FPU state), and the clock is the
// CMOS RTC.

fn two(b: &mut Buf, value: u8) {
    if value < 10 {
        b.s("0");
    }
    b.n(value as u64);
}

/// "2026-12-13  10:49:32" from the RTC, or None without a clock.
fn clock_buf() -> Option<Buf> {
    let t = rtc::now()?;
    let mut b = Buf::new();
    b.n(t.year as u64).s("-");
    two(&mut b, t.month);
    b.s("-");
    two(&mut b, t.day);
    b.s("  ");
    two(&mut b, t.hour);
    b.s(":");
    two(&mut b, t.minute);
    b.s(":");
    two(&mut b, t.second);
    Some(b)
}

/// The bar's date and time, from the RTC and nothing else:
/// "Sun 13 Dec  12:00", or the weekday and day/month in Arabic.
/// A narrow screen keeps the time and drops the date; no clock at
/// all says the uptime, as before.  Seconds live in `date` and the
/// Settings page, where a number that changes every second belongs.
fn bar_clock(arabic: bool, room: bool) -> Buf {
    let mut b = Buf::new();
    let Some(t) = rtc::now() else {
        b.s("up ").n(TICKS.load(Ordering::SeqCst) / 100).s(" s");
        return b;
    };
    if room {
        let day = media::weekday(t.year, t.month, t.day).unwrap_or(0) as usize;
        if arabic {
            b.s(WEEKDAYS[day].1)
                .s(" ")
                .n(t.day as u64)
                .s("/")
                .n(t.month as u64)
                .s("  ");
        } else {
            b.s(WEEKDAYS[day].0)
                .s(" ")
                .n(t.day as u64)
                .s(" ")
                .s(&MONTHS[(t.month - 1) as usize].0[..3])
                .s("  ");
        }
    }
    two(&mut b, t.hour);
    b.s(":");
    two(&mut b, t.minute);
    b
}

/// "Sunday, 13 December 2026" / its Arabic, for the lock screen.
fn long_date(arabic: bool) -> Option<Buf> {
    let t = rtc::now()?;
    let day = media::weekday(t.year, t.month, t.day).unwrap_or(0) as usize;
    let mut b = Buf::new();
    if arabic {
        b.s(WEEKDAYS[day].1)
            .s("، ")
            .n(t.day as u64)
            .s(" ")
            .s(MONTHS[(t.month - 1) as usize].1)
            .s(" ")
            .n(t.year as u64);
    } else {
        const DAYS: [&str; 7] = [
            "Sunday",
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
        ];
        b.s(DAYS[day])
            .s(", ")
            .n(t.day as u64)
            .s(" ")
            .s(MONTHS[(t.month - 1) as usize].0)
            .s(" ")
            .n(t.year as u64);
    }
    Some(b)
}

/// What the editor holds, exactly: printable ASCII, newline, and
/// the Arabic letters, tatweel, Arabic-Indic digits and punctuation
/// the shaper and baked font really have.  Tashkeel are refused
/// with the rest, because the shaper drops them and a save must
/// never silently lose bytes.
fn editor_char_ok(ch: char) -> bool {
    matches!(ch, '\n' | ' '..='~')
        || matches!(ch as u32, 0x060c | 0x061b | 0x061f | 0x0621..=0x063a | 0x0640..=0x064a | 0x0660..=0x0669)
}

/// Character boundaries in the editor's UTF-8 buffer.  The buffer is
/// valid by construction (validated on open, whole characters
/// inserted), so a continuation byte is the only thing to step over.
fn prev_boundary(text: &[u8], at: usize) -> usize {
    let mut at = at.saturating_sub(1);
    while at > 0 && (0x80..0xc0).contains(&text[at]) {
        at -= 1;
    }
    at
}

fn next_boundary(text: &[u8], at: usize) -> usize {
    let mut at = (at + 1).min(text.len());
    while at < text.len() && (0x80..0xc0).contains(&text[at]) {
        at += 1;
    }
    at
}

impl Desktop {
    pub fn wallpaper(&self) -> u8 {
        self.wallpaper_i
    }

    pub fn take_wallpaper_dirty(&mut self) -> bool {
        core::mem::take(&mut self.wallpaper_dirty)
    }

    // ---- settings on disk ------------------------------------------------------

    fn load_settings(&mut self) {
        let mut data = [0u8; 128];
        let Some(n) = disk(|| storage::read_file(b"FLOWOS.CFG", &mut data)) else {
            return;
        };
        let mut keyboard_seen = false;
        for line in data[..n].split(|&b| b == b'\n') {
            let line = line.trim_ascii();
            if line == b"lang=ar" {
                self.arabic = true;
            } else if line == b"lang=en" {
                self.arabic = false;
            } else if line == b"keyboard=ar" {
                self.kb_arabic = true;
                keyboard_seen = true;
            } else if line == b"keyboard=en" {
                self.kb_arabic = false;
                keyboard_seen = true;
            } else if let Some(v) = line.strip_prefix(b"wallpaper=") {
                if let Some(&d) = v.first() {
                    if d.is_ascii_digit() {
                        self.wallpaper_i = (d - b'0').min(2);
                    }
                }
            }
        }
        if !keyboard_seen {
            // A FLOWOS.CFG from before the split: the keyboard starts
            // in the system language, and is its own fact from the
            // first save on.
            self.kb_arabic = self.arabic;
        }
        serial::write(b"desktop: FLOWOS.CFG loaded, lang=");
        serial::write(if self.arabic { b"ar" } else { b"en" });
        serial::write(b" keyboard=");
        serial::write(if self.kb_arabic { b"ar" } else { b"en" });
        serial::write(b" wallpaper=");
        serial::num(self.wallpaper_i as u64);
        serial::write(b"\n");
    }

    fn save_settings(&mut self) {
        let mut data = [0u8; 48];
        let mut n = 0;
        let mut put = |bytes: &[u8], n: &mut usize| {
            data[*n..*n + bytes.len()].copy_from_slice(bytes);
            *n += bytes.len();
        };
        put(
            if self.arabic {
                b"lang=ar\n"
            } else {
                b"lang=en\n"
            },
            &mut n,
        );
        put(
            if self.kb_arabic {
                b"keyboard=ar\n"
            } else {
                b"keyboard=en\n"
            },
            &mut n,
        );
        put(b"wallpaper=", &mut n);
        put(&[b'0' + self.wallpaper_i, b'\n'], &mut n);
        self.settings_status = match disk(|| storage::write_file(b"FLOWOS.CFG", &data[..n])) {
            Ok(()) => "Saved to FLOWOS.CFG on the data disk.",
            Err(e) => e,
        };
    }

    /// The keyboard layout, and nothing else.  F2, the menu pill,
    /// the quick menu, Settings' keyboard row and `kbd` land here;
    /// the log names the system language too, so a test can prove
    /// the interface did not flip with it.
    fn set_keyboard(&mut self, arabic: bool, via: &[u8]) {
        self.kb_arabic = arabic;
        self.save_settings();
        serial::write(b"desktop: keyboard=");
        serial::write(if self.kb_arabic { b"ar" } else { b"en" });
        serial::write(b" system=");
        serial::write(if self.arabic { b"ar" } else { b"en" });
        serial::write(b" via ");
        serial::write(via);
        serial::write(b"\n");
    }

    /// The system language, whole interface.  Settings and the
    /// `lang` command land here (the installer writes the target's
    /// FLOWOS.CFG itself); the keyboard layout is not touched.
    fn set_system_language(&mut self, arabic: bool, via: &[u8]) {
        self.arabic = arabic;
        self.save_settings();
        serial::write(b"desktop: system=");
        serial::write(if self.arabic { b"ar" } else { b"en" });
        serial::write(b" keyboard=");
        serial::write(if self.kb_arabic { b"ar" } else { b"en" });
        serial::write(b" via ");
        serial::write(via);
        serial::write(b"\n");
    }

    // ---- settings pages ----------------------------------------------------------
    // Seven pages, every number from the drivers' own state at draw
    // time.  What Flow does not have is said in words on the page it
    // belongs to -- no EDID, no GPU driver, no radio driver, no
    // update server -- and is never drawn as a switch or a check.

    fn settings_pages() -> [(&'static str, &'static str); 7] {
        [
            ("General", "عام"),
            ("Display", "الشاشة"),
            ("Network", "الشبكة"),
            ("Drivers", "التعريفات"),
            ("Wireless", "اللاسلكي"),
            ("Updates", "التحديثات"),
            ("Account", "الحساب"),
        ]
    }

    fn set_note(&self, c: &Canvas, x: i32, y: i32, en: &str, ar: &str) {
        label(c, self.arabic, Style::Small, x, y, en, ar, MUTED);
    }

    fn set_fact(&self, c: &Canvas, x: i32, y: i32, en: &str, ar: &str, value: &str) {
        label(c, self.arabic, Style::Ui, x, y, en, ar, MUTED);
        draw_text(c, Style::Ui, x + 238, y, value, WHITE, false);
    }

    fn set_fact_bi(
        &self,
        c: &Canvas,
        x: i32,
        y: i32,
        en: &str,
        ar: &str,
        value_en: &str,
        value_ar: &str,
    ) {
        label(c, self.arabic, Style::Ui, x, y, en, ar, MUTED);
        label(
            c,
            self.arabic,
            Style::Ui,
            x + 238,
            y,
            value_en,
            value_ar,
            WHITE,
        );
    }

    fn set_choice(&self, c: &Canvas, x: i32, y: i32, active: bool) {
        for (i, (text, rtl)) in [("English", false), ("عربي", true)].iter().enumerate() {
            let x = x + i as i32 * 176;
            let on = active == (i == 1);
            c.rounded_rect(
                x,
                y,
                160,
                38,
                12,
                if on { BUTTON } else { Color::hex(0x0d4a8a) },
                235,
            );
            let tw = text_width(Style::UiBold, text, *rtl);
            draw_text(
                c,
                Style::UiBold,
                x + (160 - tw) / 2,
                y + 9,
                text,
                if on { Color::hex(0x041630) } else { WHITE },
                *rtl,
            );
        }
    }

    fn draw_settings(&self, c: &Canvas, f: &Facts, w: Window) {
        c.rounded_rect(
            w.x + 10,
            w.y + 54,
            180,
            w.h - 72,
            18,
            Color::hex(0x051526),
            165,
        );
        c.rounded_stroke(w.x + 10, w.y + 54, 180, w.h - 72, 18, WHITE, 44);
        // Sidebar: the same rectangles settings_click tests.
        for (i, (en, ar)) in Self::settings_pages().iter().enumerate() {
            let y = w.y + 64 + i as i32 * 48;
            if self.settings_page == i as u8 {
                c.rounded_rect(w.x + 16, y, 168, 40, 12, ACCENT, 225);
            } else {
                c.rounded_rect(w.x + 16, y, 168, 40, 12, WHITE, 22);
            }
            label(
                c,
                self.arabic,
                Style::UiBold,
                w.x + 34,
                y + 10,
                en,
                ar,
                if self.settings_page == i as u8 {
                    Color::hex(0x041630)
                } else {
                    INK
                },
            );
        }
        let x = w.x + 208;
        let (en, ar) = Self::settings_pages()[self.settings_page.min(6) as usize];
        label(c, self.arabic, Style::Title, x, w.y + 58, en, ar, WHITE);
        match self.settings_page {
            1 => self.draw_settings_display(c, f, w, x),
            2 => self.draw_settings_network(c, w, x),
            3 => self.draw_settings_drivers(c, w, x),
            4 => self.draw_settings_wireless(c, w, x),
            5 => self.draw_settings_updates(c, w, x),
            6 => self.draw_settings_account(c, w, x),
            _ => self.draw_settings_general(c, w, x),
        }
        draw_text(
            c,
            Style::Small,
            x,
            w.y + w.h - 36,
            self.settings_status,
            MUTED,
            false,
        );
    }

    fn draw_settings_general(&self, c: &Canvas, w: Window, x: i32) {
        label(
            c,
            self.arabic,
            Style::UiBold,
            x,
            w.y + 110,
            "System language",
            "لغة النظام",
            WHITE,
        );
        self.set_choice(c, x, w.y + 136, self.arabic);
        self.set_note(
            c,
            x,
            w.y + 184,
            "The whole interface. Saved in FLOWOS.CFG; the installer asks it too.",
            "الواجهة كلها. محفوظة في FLOWOS.CFG، والمثبّت بيسأل عنها كمان.",
        );
        self.set_note(
            c,
            x,
            w.y + 205,
            "Only Arabic and English exist. No Chinese or other languages yet.",
            "الموجود عربي وإنجليزي بس. ما في صيني ولا لغات تانية بعد.",
        );
        label(
            c,
            self.arabic,
            Style::UiBold,
            x,
            w.y + 238,
            "Keyboard layout",
            "تخطيط الكيبورد",
            WHITE,
        );
        self.set_choice(c, x, w.y + 264, self.kb_arabic);
        self.set_note(
            c,
            x,
            w.y + 312,
            "F2, the menu pill and the quick menu change only this, never the interface.",
            "F2 وحبة الشريط والقائمة السريعة بيغيّروا هاد بس، مش الواجهة أبداً.",
        );
        self.set_note(
            c,
            x,
            w.y + 333,
            "Arabic types in the text editor. Terminal, browser and paths stay Latin.",
            "العربي بينكتب بمحرر النصوص. الطرفية والمتصفح والمسارات لاتينية.",
        );
        label(
            c,
            self.arabic,
            Style::UiBold,
            x,
            w.y + 366,
            "Wallpaper",
            "الخلفية",
            WHITE,
        );
        for i in 0..3i32 {
            let sx = x + i * 216;
            draw_wave_swatch(c, sx, w.y + 392, 200, 68, i as u8);
            if self.wallpaper_i == i as u8 {
                c.rounded_stroke(sx - 4, w.y + 388, 208, 76, 16, ACCENT, 255);
            }
            let (en, ar) = [("Flow", "فلو"), ("Ocean", "محيط"), ("Sunset", "غروب")][i as usize];
            label(
                c,
                self.arabic,
                Style::SmallBold,
                sx + 4,
                w.y + 468,
                en,
                ar,
                INK,
            );
        }
        let mut line = Buf::new();
        match clock_buf() {
            Some(clock) => {
                line.s("RTC ");
                line.s(clock.as_str());
            }
            None => {
                line.s("no RTC reading");
            }
        }
        line.s(if storage::writable() {
            "   -   FLOWDATA disk, guarded writing"
        } else {
            "   -   disk read-only"
        });
        draw_text(c, Style::Small, x, w.y + 506, line.as_str(), MUTED, false);
    }

    fn draw_settings_display(&self, c: &Canvas, f: &Facts, w: Window, x: i32) {
        let mut y = w.y + 116;
        let mut b = Buf::new();
        b.n(f.width as u64).s(" x ").n(f.height as u64);
        self.set_fact(c, x, y, "Resolution", "الدقة", b.as_str());
        y += 36;
        let mut b = Buf::new();
        if gpu::status().present {
            b.s("VirtIO-GPU resource, B8G8R8X8");
        } else if gpu::vga_status().present {
            b.s(match gpu::vga_status().kind { 1 => "QXL VBE LFB, 32-bit BGRX", 2 => "SVGA II LFB, 32-bit BGRX", _ => "Bochs VGA LFB, 32-bit BGRX" });
        } else {
            b.s("UEFI GOP, 32-bit ")
                .s(if f.bgr { "BGRX" } else { "RGBX" });
        }
        self.set_fact(c, x, y, "Framebuffer", "ذاكرة الشاشة", b.as_str());
        y += 36;
        let mut b = Buf::new();
        b.n(if gpu::vga_status().present {
            gpu::vga_status().width as u64
        } else {
            f.stride as u64
        })
        .s(" pixels");
        self.set_fact(c, x, y, "Stride", "عرض السطر", b.as_str());
        y += 36;
        let mut b = Buf::new();
        b.n(if gpu::vga_status().present {
            gpu::vga_status().vram
        } else {
            f.frame_buffer_size
        })
        .s(if gpu::vga_status().present {
            " bytes VRAM"
        } else {
            " bytes"
        });
        self.set_fact(c, x, y, "Framebuffer size", "حجم ذاكرة الشاشة", b.as_str());
        y += 36;
        self.set_fact_bi(
            c,
            x,
            y,
            "Physical size",
            "الحجم الفيزيائي",
            if gpu::status().edid_bytes > 0 {
                "EDID read and checksummed"
            } else {
                "unknown - no EDID read"
            },
            if gpu::status().edid_bytes > 0 {
                "انقرأ EDID وانفحص مجموعه"
            } else {
                "غير معروف - ما انقرأ EDID"
            },
        );
        y += 36;
        self.set_fact_bi(
            c,
            x,
            y,
            "Refresh rate",
            "معدل التحديث",
            "not reported to the kernel",
            "مش واصل للنواة",
        );
        y += 36;
        self.set_fact_bi(
            c,
            x,
            y,
            "Renderer",
            "محرك الرسم",
            "software, on the CPU",
            "برمجي، على المعالج",
        );
        y += 36;
        self.set_fact_bi(
            c,
            x,
            y,
            "GPU driver",
            "تعريف كرت الشاشة",
            if gpu::status().present {
                "VirtIO-GPU 2D, flip chain"
            } else if gpu::vga_status().present {
                match gpu::vga_status().kind { 1 => "QXL VBE compat, CPU pixels", 2 => "VMware SVGA II, CPU pixels", _ => "Bochs/QEMU std VGA VBE, CPU pixels" }
            } else {
                "none for this card"
            },
            if gpu::status().present {
                "VirtIO-GPU ثنائي، سلسلة قلب"
            } else if gpu::vga_status().present {
                match gpu::vga_status().kind { 1 => "QXL VBE، بكسلات معالج", 2 => "VMware SVGA II، بكسلات معالج", _ => "Bochs/QEMU std VGA، بكسلات معالج" }
            } else {
                "ما في لهالكرت"
            },
        );
        self.set_note(
            c,
            x,
            y + 58,
            if gpu::vga_status().present {
                "Flow's display driver set this mode at boot, at the size GOP handed over."
            } else {
                "The mode was chosen through UEFI GOP at boot, before ExitBootServices."
            },
            if gpu::vga_status().present {
                "تعريف الشاشة تبع Flow ضبط هالوضع عند الإقلاع، بنفس حجم GOP."
            } else {
                "الوضع انختار عبر UEFI GOP عند الإقلاع، قبل ExitBootServices."
            },
        );
        self.set_note(
            c,
            x,
            y + 80,
            "Changing the resolution after boot is not offered yet.",
            "تغيير الدقة بعد الإقلاع مش معروض بعد.",
        );
        self.set_note(
            c,
            x,
            y + 102,
            "No brightness, scaling, second screen or acceleration yet either.",
            "ولا سطوع ولا تحجيم ولا شاشة تانية ولا تسريع بعد.",
        );
    }

    fn draw_settings_network(&self, c: &Canvas, w: Window, x: i32) {
        let n = net::status();
        if !n.present {
            self.set_fact_bi(
                c,
                x,
                w.y + 116,
                "Ethernet",
                "الإيثرنت",
                "no e1000 found",
                "ما انلاقى e1000",
            );
            self.set_note(
                c,
                x,
                w.y + 170,
                "Flow drives the Intel e1000 family only; no other card is claimed.",
                "Flow بيشغّل عيلة Intel e1000 بس؛ ما في بطاقة تانية مدّعاة.",
            );
            return;
        }
        let mut y = w.y + 116;
        let mut b = Buf::new();
        b.s("Intel e1000 ")
            .hex(n.device_id as u64)
            .s("  PCI ")
            .n(n.bus as u64)
            .s(":")
            .n(n.device as u64)
            .s(".")
            .n(n.function as u64);
        self.set_fact(c, x, y, "Device", "الجهاز", b.as_str());
        y += 34;
        self.set_fact_bi(
            c,
            x,
            y,
            "Link",
            "الرابط",
            if n.link { "up" } else { "down" },
            if n.link { "شغال" } else { "مقطوع" },
        );
        y += 34;
        let mut b = Buf::new();
        push_mac(&mut b, n.mac);
        self.set_fact(c, x, y, "MAC", "MAC", b.as_str());
        // A zero address is no address, and is shown as one.
        let ip = |value: [u8; 4]| {
            let mut b = Buf::new();
            if value == [0; 4] {
                b.s("-");
            } else {
                push_ip(&mut b, value);
            }
            b
        };
        for (en, ar, value) in [
            ("IPv4", "IPv4", ip(n.ip)),
            ("Mask", "القناع", ip(n.mask)),
            ("Gateway", "البوابة", ip(n.gateway)),
            ("DNS", "DNS", ip(n.dns)),
            ("DHCP server", "خادم DHCP", ip(n.dhcp_server)),
        ] {
            y += 34;
            self.set_fact(c, x, y, en, ar, value.as_str());
        }
        y += 34;
        let mut b = Buf::new();
        b.n(n.rx).s(" packets");
        self.set_fact(c, x, y, "Received", "المستلم", b.as_str());
        y += 34;
        let mut b = Buf::new();
        b.n(n.tx).s(" packets");
        self.set_fact(c, x, y, "Sent", "المرسل", b.as_str());
        // The one real action on this page, at the rectangle
        // settings_click tests.
        self.button(
            c,
            x,
            w.y + 472,
            200,
            if self.arabic {
                "تجديد DHCP"
            } else {
                "Renew DHCP"
            },
        );
        self.set_note(
            c,
            x,
            w.y + 528,
            "DHCP restarts when Ethernet reconnects. No IPv6 or timed lease renewal yet.",
            "DHCP بيشتغل من جديد وقت يرجع الإيثرنت. ما في IPv6 ولا تجديد عقد تلقائي بعد.",
        );
    }

    fn draw_settings_drivers(&self, c: &Canvas, w: Window, x: i32) {
        let mut y = w.y + 112;
        let row = |this: &Self, en: &str, ar: &str, value: &str, y: &mut i32| {
            this.set_fact(c, x, *y, en, ar, value);
            *y += 33;
        };
        match storage::mounted() {
            None => row(
                self,
                "Storage",
                "التخزين",
                "no NVMe or AHCI disk mounted",
                &mut y,
            ),
            Some(d) => {
                let mut b = Buf::new();
                b.s(if d.nvme { "NVMe " } else { "AHCI " })
                    .s(core::str::from_utf8(&d.model[..d.model_len]).unwrap_or("?"))
                    .s("  PCI ")
                    .n(d.bus as u64)
                    .s(":")
                    .n(d.device as u64)
                    .s(".")
                    .n(d.function as u64);
                row(self, "Storage", "التخزين", b.as_str(), &mut y);
                let mut b = Buf::new();
                if d.nvme {
                    b.s("namespace ").n(d.namespace as u64);
                } else {
                    b.s("SATA port ").n(d.port as u64);
                }
                b.s(", ").n(d.sectors).s(" sectors of 512 B");
                row(self, "Disk", "القرص", b.as_str(), &mut y);
                let mut b = Buf::new();
                b.s(if d.flowdata { "FLOWDATA" } else { "FAT32" })
                    .s(" LBA ")
                    .n(d.partition_start)
                    .s(", ")
                    .n(d.partition_sectors)
                    .s(" sectors, ")
                    .s(if d.writable { "writing" } else { "read-only" });
                row(self, "Volume", "الوحدة", b.as_str(), &mut y);
            }
        }
        let mut inventory = [storage::NO_AHCI; 16];
        let count = storage::ahci_disks(&mut inventory);
        let mut b = Buf::new();
        b.n(count as u64).s(" inventoried at boot");
        row(self, "AHCI disks", "أقراص AHCI", b.as_str(), &mut y);

        let u = usb::status();
        if u.present {
            let mut b = Buf::new();
            b.s("xHCI PCI ")
                .n(u.bus as u64)
                .s(":")
                .n(u.device as u64)
                .s(".")
                .n(u.function as u64)
                .s(", ")
                .n(u.ports as u64)
                .s(" ports, boot HID");
            row(self, "USB", "USB", b.as_str(), &mut y);
            let mut b = Buf::new();
            b.n(u.keyboards as u64)
                .s(" keyboards, ")
                .n(u.mice as u64)
                .s(" mice");
            row(self, "USB HID", "أجهزة USB HID", b.as_str(), &mut y);
            let mut b = Buf::new();
            b.n(u.storage_detected as u64)
                .s(" BOT detected; ")
                .n(u.storage_readable as u64)
                .s(" passed; ")
                .s(if u.storage_available { "Files/Terminal RO" } else { "unavailable" });
            row(self, "USB storage", "تخزين USB", b.as_str(), &mut y);
        } else {
            row(self, "USB", "USB", "no xHCI controller found", &mut y);
        }

        let n = net::status();
        if n.present {
            let mut b = Buf::new();
            b.s("e1000 ")
                .hex(n.device_id as u64)
                .s(" PCI ")
                .n(n.bus as u64)
                .s(":")
                .n(n.device as u64)
                .s(".")
                .n(n.function as u64)
                .s(if n.link { ", link up" } else { ", link down" });
            row(self, "Network", "الشبكة", b.as_str(), &mut y);
        } else {
            row(self, "Network", "الشبكة", "no e1000 found", &mut y);
        }

        let s = audio::status();
        if !s.present {
            row(self, "Audio", "الصوت", "no HD Audio controller", &mut y);
        } else if s.ready {
            let mut b = Buf::new();
            b.s("HD Audio PCI ")
                .n(s.bus as u64)
                .s(":")
                .n(s.device as u64)
                .s(".")
                .n(s.function as u64)
                .s(", codec ")
                .n(s.codec as u64)
                .s(", plays ")
                .n(s.plays);
            row(self, "Audio", "الصوت", b.as_str(), &mut y);
        } else {
            row(
                self,
                "Audio",
                "الصوت",
                "HD Audio, no usable codec path",
                &mut y,
            );
        }

        row(
            self,
            "PS/2",
            "PS/2",
            if !I8042_PRESENT.load(Ordering::SeqCst) {
                "no i8042 controller"
            } else if MOUSE_PRESENT.load(Ordering::SeqCst) {
                "i8042, keyboard IRQ1, mouse IRQ12"
            } else {
                "i8042 keyboard, no mouse acknowledgement"
            },
            &mut y,
        );
        match clock_buf() {
            Some(clock) => row(self, "RTC", "الساعة", clock.as_str(), &mut y),
            None => row(self, "RTC", "الساعة", "no reading", &mut y),
        }
        let p = power::info();
        if p.present {
            let mut b = Buf::new();
            b.s("FADT rev ")
                .n(p.fadt_revision as u64)
                .s(", DSDT ")
                .n(p.dsdt_bytes as u64)
                .s(" B, ")
                .s(if p.s5.is_some() {
                    "S5 shutdown ready"
                } else {
                    "no verified S5"
                });
            row(self, "ACPI", "ACPI", b.as_str(), &mut y);
        } else {
            row(self, "ACPI", "ACPI", "no verified tables", &mut y);
        }
        row(
            self,
            "Display",
            "الشاشة",
            if gpu::status().present {
                "VirtIO-GPU 2D resources + scanout"
            } else if gpu::vga_status().present {
                match gpu::vga_status().kind { 1 => "QXL VBE + LFB, CPU pixels", 2 => "SVGA II + LFB, CPU pixels", _ => "Bochs/QEMU std VGA VBE + LFB, CPU pixels" }
            } else {
                "UEFI GOP framebuffer, no driver for this card"
            },
            &mut y,
        );
        self.set_note(
            c,
            x,
            y + 16,
            "Found at boot and driven by polling, mostly. No hot-plug, Wi-Fi or Bluetooth.",
            "انلاقت عند الإقلاع وبتشتغل بالفحص الدوري غالباً. ما في توصيل ساخن ولا لاسلكي.",
        );
    }

    fn draw_settings_wireless(&self, c: &Canvas, w: Window, x: i32) {
        let mut y = w.y + 116;
        for (en, ar) in [
            ("Wi-Fi", "Wi-Fi"),
            ("Bluetooth", "البلوتوث"),
            ("Airplane mode", "وضع الطيران"),
        ] {
            self.set_fact_bi(
                c,
                x,
                y,
                en,
                ar,
                "not available - no driver yet",
                "مش متاح - ما في تعريف بعد",
            );
            y += 40;
        }
        self.set_note(
            c,
            x,
            y + 24,
            "Flow drives no radio, so there are no switches here to pretend with.",
            "Flow ما بيشغّل أي راديو، فما في مفاتيح هون للتمثيل.",
        );
        self.set_note(
            c,
            x,
            y + 46,
            "Airplane mode arrives with a real radio driver, not before it.",
            "وضع الطيران بييجي مع تعريف راديو حقيقي، مش قبله.",
        );
        let n = net::status();
        self.set_note(
            c,
            x,
            y + 68,
            if n.present {
                "The only network is the wired Intel e1000 on the Network page."
            } else {
                "No wired e1000 was found either; see the Network page."
            },
            if n.present {
                "الشبكة الوحيدة هي Intel e1000 السلكية بصفحة الشبكة."
            } else {
                "وما انلاقت e1000 سلكية كمان؛ شوف صفحة الشبكة."
            },
        );
    }

    fn draw_settings_updates(&self, c: &Canvas, w: Window, x: i32) {
        let mut b = Buf::new();
        b.s("Flow OS kernel ").s(env!("CARGO_PKG_VERSION"));
        self.set_fact(c, x, w.y + 116, "This build", "هالبناء", b.as_str());
        self.set_fact_bi(
            c,
            x,
            w.y + 156,
            "Update server",
            "خادم التحديثات",
            "none exists yet",
            "ما في بعد",
        );
        self.set_fact_bi(
            c,
            x,
            w.y + 196,
            "Signed channel",
            "قناة موقعة",
            "none exists yet",
            "ما في بعد",
        );
        self.set_note(
            c,
            x,
            w.y + 262,
            "Flow does not check, download or install updates, and this page",
            "Flow ما بيفحص ولا بينزّل ولا بيثبّت تحديثات، وهالصفحة",
        );
        self.set_note(
            c,
            x,
            w.y + 284,
            "will not pretend to. There is no check button because there is",
            "مش رح تمثّل إنها بتفحص. ما في زر فحص لأنه ما في",
        );
        self.set_note(
            c,
            x,
            w.y + 306,
            "nothing honest for it to ask yet.",
            "شي صادق يسأله بعد.",
        );
        self.set_note(
            c,
            x,
            w.y + 350,
            "New builds are made locally, then booted or installed as an image.",
            "البناءات الجديدة بتنعمل محلياً، وبعدين بتقلع أو بتتثبّت كصورة.",
        );
    }

    fn settings_click(&mut self, x: i32, y: i32) {
        let w = self.windows[SETTINGS];
        for i in 0..7i32 {
            if inside(x, y, w.x + 16, w.y + 64 + i * 48, 168, 40) {
                if self.settings_page == 6 && i != 6 {
                    self.wipe_account_fields();
                }
                self.settings_page = i as u8;
                serial::write(b"desktop: settings page ");
                serial::num(i as u64);
                serial::write(b"\n");
                return;
            }
        }
        let cx = w.x + 208;
        match self.settings_page {
            0 => {
                for i in 0..2i32 {
                    if inside(x, y, cx + i * 176, w.y + 136, 160, 38) {
                        self.set_system_language(i == 1, b"settings");
                        return;
                    }
                    if inside(x, y, cx + i * 176, w.y + 264, 160, 38) {
                        self.set_keyboard(i == 1, b"settings");
                        return;
                    }
                }
                for i in 0..3i32 {
                    if inside(x, y, cx + i * 216, w.y + 392, 200, 68) {
                        self.wallpaper_i = i as u8;
                        self.wallpaper_dirty = true;
                        self.save_settings();
                        return;
                    }
                }
            }
            2 if inside(x, y, cx, w.y + 472, 200, 38) && net::status().present => {
                self.settings_status = match net::dhcp_renew() {
                    Ok(()) => "DHCP renewed: new ack, address above.",
                    Err(e) => e,
                };
            }
            6 => self.account_click(x, y),
            _ => {}
        }
    }

    // ---- the local account and the lock screen --------------------------------
    // One optional account, made here in the interface, never by a
    // hidden command.  account.rs holds the cryptography and the
    // strict file; storage.rs keeps FLOWACCT.DAT away from Files, the
    // Terminal and EXEs.  While locked, update() and draw() take the
    // locked paths only: no window is drawn, and no key, click, wheel
    // or button release reaches the desktop or a GUI program.  Tasks
    // and a running EXE are not suspended -- this is a lock screen,
    // and FAT32 underneath it has neither permissions nor encryption.

    fn start_session(&mut self) {
        if self.session_started {
            return;
        }
        self.session_started = true;
        self.refresh_files();
        self.open_editor(b"NOTE.TXT");
    }

    fn load_account(&mut self) {
        self.crypto_ok = account::self_test();
        serial::write(if self.crypto_ok {
            b"account: SHA-256 self-test passed (3 known vectors)\n"
        } else {
            b"account: SHA-256 SELF-TEST FAILED, accounts refused\n"
        });
        let mut data = [0u8; account::FILE_LEN];
        match disk(|| storage::read_account(&mut data)) {
            None => serial::write(b"account: none on FLOWDATA, boot unlocked\n"),
            Some(n) => {
                let parsed = (n == account::FILE_LEN && self.crypto_ok)
                    .then(|| account::Account::decode(&data))
                    .flatten();
                match parsed {
                    Some(acct) => {
                        serial::write(b"account: loaded, PBKDF2-HMAC-SHA256 iterations=");
                        serial::num(acct.iterations as u64);
                        serial::write(b" salt=");
                        serial::write(if acct.salt_source == account::SALT_RDRAND {
                            b"rdrand"
                        } else {
                            b"fallback"
                        });
                        serial::write(b", boot locked\n");
                        self.account = Some(acct);
                    }
                    None => {
                        // Present but damaged, truncated, padded or
                        // weakened: fail closed.  Recovery is deleting
                        // FLOWACCT.DAT from another system, which FAT32
                        // always allows and the lock screen says.
                        self.account_invalid = true;
                        serial::write(b"account: FLOWACCT.DAT invalid, boot locked\n");
                    }
                }
                self.locked_screen = true;
                gpu::set_screen_locked(true);
            }
        }
    }

    fn wipe_account_fields(&mut self) {
        for field in &mut self.acct_fields {
            account::wipe(field);
        }
        self.acct_lens = [0; 3];
        self.acct_focus = 0;
        self.remove_armed = false;
    }

    fn wipe_lock_password(&mut self) {
        account::wipe(&mut self.lock_password);
        self.lock_len = 0;
    }

    fn account_clock() -> u64 {
        rtc::now().map_or(0, |t| {
            ((t.year as u64) << 40)
                | ((t.month as u64) << 32)
                | ((t.day as u64) << 24)
                | ((t.hour as u64) << 16)
                | ((t.minute as u64) << 8)
                | t.second as u64
        })
    }

    fn store_account(&mut self, acct: account::Account) -> bool {
        let data = acct.encode();
        match disk(|| storage::write_account(&data)) {
            Ok(()) => {
                self.account = Some(acct);
                true
            }
            Err(e) => {
                self.acct_status = 8;
                self.acct_disk_error = e;
                false
            }
        }
    }

    fn create_account(&mut self) {
        if !self.crypto_ok {
            self.acct_status = 11;
            self.wipe_account_fields();
            return;
        }
        let username = self.acct_fields[0];
        let username_len = self.acct_lens[0];
        let refusal = if !account::valid_username(&username[..username_len]) {
            Some((4, &b"account: create refused (username)\n"[..]))
        } else if !account::valid_password(&self.acct_fields[1][..self.acct_lens[1]]) {
            Some((3, &b"account: create refused (password length)\n"[..]))
        } else if self.acct_fields[1][..self.acct_lens[1]]
            != self.acct_fields[2][..self.acct_lens[2]]
        {
            Some((2, &b"account: create refused (confirmation differs)\n"[..]))
        } else {
            None
        };
        if let Some((status, log)) = refusal {
            self.acct_status = status;
            serial::write(log);
            // The username may stay for another try; passwords may not.
            account::wipe(&mut self.acct_fields[1]);
            account::wipe(&mut self.acct_fields[2]);
            self.acct_lens[1] = 0;
            self.acct_lens[2] = 0;
            self.acct_focus = 1;
            return;
        }
        let acct = account::Account::create(
            &username[..username_len],
            &self.acct_fields[1][..self.acct_lens[1]],
            TICKS.load(Ordering::SeqCst),
            Self::account_clock(),
        );
        self.wipe_account_fields();
        if self.store_account(acct) {
            self.acct_status = 1;
            serial::write(b"account: created, PBKDF2-HMAC-SHA256 iterations=");
            serial::num(acct.iterations as u64);
            serial::write(b" salt=");
            serial::write(if acct.salt_source == account::SALT_RDRAND {
                b"rdrand\n"
            } else {
                b"fallback (no RDRAND; TSC/ticks/RTC, weak)\n"
            });
        }
    }

    fn change_password(&mut self) {
        let Some(acct) = self.account else { return };
        let refusal = if !account::valid_password(&self.acct_fields[1][..self.acct_lens[1]]) {
            Some(3)
        } else if self.acct_fields[1][..self.acct_lens[1]]
            != self.acct_fields[2][..self.acct_lens[2]]
        {
            Some(2)
        } else if !acct.verify(&self.acct_fields[0][..self.acct_lens[0]]) {
            Some(5)
        } else {
            None
        };
        if let Some(status) = refusal {
            self.acct_status = status;
            serial::write(b"account: password change refused\n");
            self.wipe_account_fields();
            return;
        }
        let fresh = account::Account::create(
            &acct.username[..acct.username_len],
            &self.acct_fields[1][..self.acct_lens[1]],
            TICKS.load(Ordering::SeqCst),
            Self::account_clock(),
        );
        self.wipe_account_fields();
        if self.store_account(fresh) {
            self.acct_status = 6;
            serial::write(b"account: password changed, fresh salt\n");
        }
    }

    fn remove_account(&mut self) {
        let Some(acct) = self.account else { return };
        if !self.remove_armed {
            // The current password first, then a second, named click:
            // removal is never one stray press with a field filled in.
            let ok = acct.verify(&self.acct_fields[0][..self.acct_lens[0]]);
            self.wipe_account_fields();
            if ok {
                self.remove_armed = true;
                self.acct_status = 10;
                serial::write(b"account: removal armed after current password\n");
            } else {
                self.acct_status = 5;
                serial::write(b"account: removal refused (current password)\n");
            }
            return;
        }
        self.wipe_account_fields();
        match disk(storage::delete_account) {
            Ok(()) => {
                self.account = None;
                self.acct_status = 7;
                serial::write(b"account: removed, boot unlocked from now on\n");
            }
            Err(e) => {
                self.acct_status = 8;
                self.acct_disk_error = e;
            }
        }
    }

    fn account_key(&mut self, key: u8) {
        if self.account_invalid {
            return;
        }
        match key {
            9 => self.acct_focus = (self.acct_focus + 1) % 3,
            27 => {
                self.wipe_account_fields();
                self.acct_status = 0;
            }
            8 => {
                let at = self.acct_focus;
                if self.acct_lens[at] > 0 {
                    self.acct_lens[at] -= 1;
                    let len = self.acct_lens[at];
                    account::wipe(&mut self.acct_fields[at][len..len + 1]);
                }
                self.remove_armed = false;
            }
            10 if self.acct_focus < 2 => self.acct_focus += 1,
            10 => {
                if self.account.is_some() {
                    self.change_password();
                } else {
                    self.create_account();
                }
            }
            key => {
                let at = self.acct_focus;
                let username_field = self.account.is_none() && at == 0;
                let (allowed, cap) = if username_field {
                    (
                        key.is_ascii_alphanumeric() || b".-_".contains(&key),
                        account::MAX_USERNAME,
                    )
                } else {
                    (account::password_char(key), account::MAX_PASSWORD)
                };
                if allowed && self.acct_lens[at] < cap {
                    let len = self.acct_lens[at];
                    self.acct_fields[at][len] = key;
                    self.acct_lens[at] += 1;
                    self.remove_armed = false;
                }
            }
        }
    }

    fn account_field_rect(w: Window, x: i32, i: i32) -> (i32, i32, i32, i32) {
        (x, w.y + 162 + i * 64, 430, 38)
    }

    fn account_click(&mut self, x: i32, y: i32) {
        if self.account_invalid {
            return;
        }
        let w = self.windows[SETTINGS];
        let cx = w.x + 208;
        for i in 0..3i32 {
            let (rx, ry, rw, rh) = Self::account_field_rect(w, cx, i);
            if inside(x, y, rx, ry, rw, rh) {
                self.acct_focus = i as usize;
                self.remove_armed = false;
                return;
            }
        }
        if self.account.is_none() {
            if inside(x, y, cx, w.y + 346, 220, 38) {
                self.create_account();
            }
            return;
        }
        if inside(x, y, cx, w.y + 346, 210, 38) {
            self.change_password();
        } else if inside(x, y, cx + 226, w.y + 346, 140, 38) {
            self.lock_screen(b"settings");
        } else if inside(x, y, cx + 382, w.y + 346, 190, 38) {
            self.remove_account();
        }
    }

    fn draw_secret_field(
        &self,
        c: &Canvas,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        len: usize,
        focus: bool,
    ) {
        c.rounded_gradient_alpha(
            x,
            y,
            w,
            h,
            13,
            Color::hex(0x0a223a),
            Color::hex(0x051526),
            240,
        );
        c.rounded_stroke(
            x,
            y,
            w,
            h,
            13,
            if focus { CYAN } else { WHITE },
            if focus { 210 } else { 70 },
        );
        for i in 0..len {
            c.circle(x + 18 + i as i32 * 8, y + h / 2, 3, WHITE, 255);
        }
        if focus {
            c.rect_alpha(x + 14 + len as i32 * 8, y + 8, 2, h - 16, ACCENT, 255);
        }
    }

    fn draw_settings_account(&self, c: &Canvas, w: Window, x: i32) {
        if self.account_invalid {
            self.set_note(
                c,
                x,
                w.y + 120,
                "FLOWACCT.DAT exists but is damaged or not a Flow account.",
                "ملف FLOWACCT.DAT موجود بس تالف أو مش حساب Flow.",
            );
            self.set_note(
                c,
                x,
                w.y + 146,
                "Flow will not guess past it. Delete it from another system to recover.",
                "Flow مش رح يتجاوزه بالتخمين. احذفه من نظام تاني للاسترجاع.",
            );
            return;
        }
        match self.account {
            None => self.set_note(
                c,
                x,
                w.y + 108,
                "One optional local account. The boot locks once it exists.",
                "حساب محلي اختياري واحد. الإقلاع بيقفل بس ينوجد.",
            ),
            Some(acct) => {
                label(
                    c,
                    self.arabic,
                    Style::Ui,
                    x,
                    w.y + 104,
                    "Account",
                    "الحساب",
                    MUTED,
                );
                c.text_bytes(
                    &font::UI_BOLD,
                    x + 150,
                    w.y + 104,
                    &acct.username[..acct.username_len],
                    WHITE,
                );
            }
        }
        let labels: [(&str, &str); 3] = if self.account.is_none() {
            [
                ("Username (Latin)", "اسم المستخدم (لاتيني)"),
                ("Password", "كلمة السر"),
                ("Confirm password", "تأكيد كلمة السر"),
            ]
        } else {
            [
                ("Current password", "كلمة السر الحالية"),
                ("New password", "كلمة السر الجديدة"),
                ("Confirm new password", "تأكيد الجديدة"),
            ]
        };
        for (i, (en, ar)) in labels.iter().enumerate() {
            label(
                c,
                self.arabic,
                Style::UiBold,
                x,
                w.y + 140 + i as i32 * 64,
                en,
                ar,
                WHITE,
            );
            let (rx, ry, rw, rh) = Self::account_field_rect(w, x, i as i32);
            if self.account.is_none() && i == 0 {
                c.rounded_rect(rx, ry, rw, rh, 11, Color::hex(0x03030c), 230);
                c.rounded_stroke(
                    rx,
                    ry,
                    rw,
                    rh,
                    11,
                    if self.acct_focus == 0 { ACCENT } else { WHITE },
                    if self.acct_focus == 0 { 210 } else { 70 },
                );
                c.text_bytes(
                    &font::UI,
                    rx + 14,
                    ry + 9,
                    &self.acct_fields[0][..self.acct_lens[0]],
                    WHITE,
                );
            } else {
                self.draw_secret_field(c, rx, ry, rw, rh, self.acct_lens[i], self.acct_focus == i);
            }
        }
        if self.account.is_none() {
            self.button(
                c,
                x,
                w.y + 346,
                220,
                if self.arabic {
                    "إنشاء الحساب"
                } else {
                    "Create account"
                },
            );
        } else {
            self.button(
                c,
                x,
                w.y + 346,
                210,
                if self.arabic {
                    "تغيير كلمة السر"
                } else {
                    "Change password"
                },
            );
            self.button(
                c,
                x + 226,
                w.y + 346,
                140,
                if self.arabic {
                    "اقفل الآن"
                } else {
                    "Lock now"
                },
            );
            self.button(
                c,
                x + 382,
                w.y + 346,
                190,
                if self.remove_armed {
                    if self.arabic {
                        "تأكيد الإزالة"
                    } else {
                        "Confirm removal"
                    }
                } else if self.arabic {
                    "إزالة الحساب"
                } else {
                    "Remove account"
                },
            );
        }
        let (en, ar) = match self.acct_status {
            1 => (
                "Account created. The next boot, and Lock now, ask for it.",
                "انعمل الحساب. الإقلاع الجاي و«اقفل الآن» بيطلبوه.",
            ),
            2 => (
                "The confirmation differs. Nothing was written.",
                "التأكيد مختلف. ما انكتب شي.",
            ),
            3 => (
                "Password must be 8-48 Latin ASCII characters, no spaces.",
                "كلمة السر 8-48 حرفاً لاتينياً ASCII، بلا فراغات.",
            ),
            4 => (
                "Username: Latin letters, digits, . - _ , up to 24.",
                "الاسم: حروف لاتينية وأرقام و . - _ ، لحد 24.",
            ),
            5 => (
                "The current password is wrong. Nothing changed.",
                "كلمة السر الحالية غلط. ما تغيّر شي.",
            ),
            6 => (
                "Password changed, with a fresh salt.",
                "اتغيّرت كلمة السر، بملح جديد.",
            ),
            7 => (
                "Account removed. Flow boots unlocked again.",
                "انشال الحساب. Flow بيقلع بلا قفل من جديد.",
            ),
            9 => ("The account file is damaged.", "ملف الحساب تالف."),
            10 => (
                "Current password accepted. Press Confirm removal to remove it.",
                "انقبلت الحالية. اكبس تأكيد الإزالة لتشيله.",
            ),
            11 => (
                "SHA-256 self-test failed; no account will be made.",
                "فحص SHA-256 فشل؛ ما رح ينعمل حساب.",
            ),
            _ => ("", ""),
        };
        if self.acct_status == 8 {
            draw_text(
                c,
                Style::Small,
                x,
                w.y + 396,
                self.acct_disk_error,
                Color::hex(0xff9a8a),
                false,
            );
        } else if !en.is_empty() {
            label(
                c,
                self.arabic,
                Style::Small,
                x,
                w.y + 396,
                en,
                ar,
                if matches!(self.acct_status, 1 | 6 | 7) {
                    GREEN
                } else {
                    Color::hex(0xff8f8a)
                },
            );
        }
        let mut tech = Buf::new();
        tech.s("PBKDF2-HMAC-SHA256, ")
            .n(self.account.map_or(account::ITERATIONS, |a| a.iterations) as u64)
            .s(" iterations, 128-bit salt");
        if let Some(acct) = self.account {
            tech.s(if acct.salt_source == account::SALT_RDRAND {
                " (RDRAND)"
            } else {
                " (no RDRAND: weak fallback)"
            });
        }
        tech.s(". Not Argon2.");
        draw_text(c, Style::Small, x, w.y + 422, tech.as_str(), MUTED, false);
        label(
            c,
            self.arabic,
            Style::UiBold,
            x,
            w.y + 450,
            "Face unlock",
            "بصمة الوجه",
            WHITE,
        );
        self.set_note(
            c,
            x,
            w.y + 478,
            "Not available: Flow has no camera driver yet, so there is no face",
            "مش متاحة: ما في تعريف كاميرا بعد، فما في تعرّف على الوجه",
        );
        self.set_note(
            c,
            x,
            w.y + 499,
            "recognition and no pretend button. The password is the only way in.",
            "ولا زر وهمي. كلمة السر هي الطريقة الوحيدة للدخول هلق.",
        );
        self.set_note(
            c,
            x,
            w.y + 526,
            "Latin ASCII only; F2 still changes only the keyboard. A lock, not",
            "لاتيني ASCII بس؛ F2 بيغيّر الكيبورد بس. هاد قفل، مش",
        );
        self.set_note(
            c,
            x,
            w.y + 547,
            "disk encryption: FAT32 has no permissions. The README is plain.",
            "تشفير قرص: FAT32 بلا صلاحيات. الـ README صريح بهالشي.",
        );
    }

    fn lock_screen(&mut self, via: &[u8]) {
        if self.account.is_none() && !self.account_invalid {
            return;
        }
        self.cancel_screen_record(b"screen locked");
        self.wipe_account_fields();
        self.wipe_lock_password();
        self.menu_open = None;
        self.clip_open = false;
        self.search_open = false;
        self.task_open = false;
        self.snap_open = false;
        self.snap_hover = -3;
        self.drag = None;
        self.gui_drag = None;
        self.gui_resize = None;
        self.gui_hover_slot = None;
        self.gui_press_slot = None;
        self.gui_button_slot = None;
        // A sound queued in the same breath as the lock does not
        // play behind it, or surprise whoever unlocks later.
        self.music_pending = false;
        self.pause_video(b"lock");
        self.video_full = false;
        self.lock_status = 0;
        self.lock_success_until = 0;
        self.locked_screen = true;
        gpu::set_screen_locked(true);
        serial::write(b"account: locked via ");
        serial::write(via);
        serial::write(b"\n");
    }

    fn try_unlock(&mut self) {
        let Some(acct) = self.account else { return };
        if TICKS.load(Ordering::SeqCst) < self.lock_until || self.lock_len == 0 {
            return;
        }
        let ok = acct.verify(&self.lock_password[..self.lock_len]);
        self.wipe_lock_password();
        if ok {
            // The check the author asked for: a green check on the
            // profile for a moment, then the
            // desktop opens (update_locked finishes it).  The
            // password did this; no camera is claimed anywhere.
            self.lock_attempts = 0;
            self.lock_until = 0;
            self.lock_status = 2;
            self.lock_success_until = TICKS.load(Ordering::SeqCst) + 220;
            serial::write(b"account: password accepted, check shown\n");
            return;
        }
        self.lock_attempts += 1;
        // 1, 2, 4, 8, 16, then 30 seconds, never a permanent lock:
        // the owner is slowed with everyone else, not shut out.
        let delay = (1u64 << (self.lock_attempts - 1).min(5)).min(30);
        self.lock_until = TICKS.load(Ordering::SeqCst) + delay * 100;
        self.lock_status = 1;
        serial::write(b"account: unlock refused, attempts=");
        serial::num(self.lock_attempts as u64);
        serial::write(b" delay=");
        serial::num(delay);
        serial::write(b"s\n");
    }

    fn lock_key(&mut self, key: u8) {
        if self.account_invalid
            || self.lock_status == 2
            || TICKS.load(Ordering::SeqCst) < self.lock_until
        {
            return;
        }
        match key {
            8 => {
                if self.lock_len > 0 {
                    self.lock_len -= 1;
                    let len = self.lock_len;
                    account::wipe(&mut self.lock_password[len..len + 1]);
                }
            }
            27 => self.wipe_lock_password(),
            10 => self.try_unlock(),
            key if account::password_char(key) && self.lock_len < account::MAX_PASSWORD => {
                let len = self.lock_len;
                self.lock_password[len] = key;
                self.lock_len += 1;
            }
            _ => {}
        }
    }

    /// The lock screen's one column, top to bottom: date, the big
    /// clock, the profile, and the password field derived from
    /// them -- everything on one wide computer screen with no card
    /// and no scrolling, and a shorter screen compresses the same
    /// column rather than losing the field off the bottom.
    /// (date y, clock y, profile centre y, profile radius)
    fn lock_layout(&self) -> (i32, i32, i32, i32) {
        // Date and the big clock up in the sky, and the profile
        // big in the middle of the screen -- the author asked for
        // the face bigger there (2026-12-13), 156 px across on a
        // tall screen instead of 104.
        if self.height >= 700 {
            (66, 88, self.height / 2 + 70, 78)
        } else {
            (52, 70, self.height - 210, 56)
        }
    }

    fn lock_field(&self) -> (i32, i32, i32, i32) {
        let (_, _, cy, r) = self.lock_layout();
        // Under the profile, and a little bigger, as the author
        // asked (2026-12-13): 312x44 instead of 264x38.
        let w = 312.min(self.width - 64).max(210);
        ((self.width - w) / 2, cy + r + 64, w, 44)
    }

    /// The whole input path while locked.  The pointer still moves
    /// and the Unlock button still works; keys go to the password
    /// field alone (F2 included in the refusal: it is the keyboard
    /// layout, and this field is Latin whatever that says), and
    /// wheels, drags and releases are dropped, so a GUI EXE behind
    /// the lock hears nothing.
    fn update_locked(&mut self) -> bool {
        // The clock and any wrong-password countdown move, so the
        // lock repaints on a slow slice as well as on input.
        let frame = TICKS.load(Ordering::SeqCst) / 8;
        let mut dirty = frame != self.lock_frame;
        self.lock_frame = frame;
        if self.lock_status == 2 && TICKS.load(Ordering::SeqCst) >= self.lock_success_until {
            self.locked_screen = false;
            gpu::set_screen_locked(false);
            self.lock_status = 0;
            self.lock_success_until = 0;
            serial::write(b"account: unlocked\n");
            self.start_session();
            while pop_key_event().is_some() {}
            while pop_mouse_event().is_some() {}
            self.buttons = 0;
            return true;
        }
        while let Some(key) = pop_key_event() {
            self.lock_key(key);
            dirty = true;
            if !self.locked_screen {
                break;
            }
        }
        while let Some(event) = pop_mouse_event() {
            dirty = true;
            self.cursor_x = (self.cursor_x + event.dx).clamp(0, self.width - 1);
            self.cursor_y = (self.cursor_y + event.dy).clamp(0, self.height - 1);
            let was = self.buttons & 1 != 0;
            let now = event.buttons & 1 != 0;
            self.buttons = event.buttons;
            if self.locked_screen && now && !was {
                let (x, y, w, h) = self.lock_field();
                // The round arrow at the field's right end, the same
                // rectangle draw_lock draws it in.
                if inside(self.cursor_x, self.cursor_y, x + w - 44, y + 2, 40, h - 4) {
                    self.try_unlock();
                }
            }
        }
        if !self.locked_screen {
            // Anything queued behind the unlocking key or click was
            // typed at a lock screen; it is not the desktop's.
            while pop_key_event().is_some() {}
            while pop_mouse_event().is_some() {}
            self.buttons = 0;
        }
        dirty
    }

    fn centered(
        &self,
        c: &Canvas,
        style: Style,
        cx: i32,
        y: i32,
        en: &str,
        ar: &str,
        color: Color,
    ) {
        let tw = label_width(self.arabic, style, en, ar);
        label(c, self.arabic, style, cx - tw / 2, y, en, ar, color);
    }

    /// the author's lock screen, the one he settled on from the
    /// picture he sent: a pale sky and one clean glass wave, the
    /// frosted bar with the old centred keyboard pill and no
    /// notch, the date and a big clock up in the sky, and a big
    /// profile in the middle of the screen,
    /// the name, "welcome back" and one neat password pill.  No
    /// card, no scrolling, no extra lines: the edges carry only
    /// what is real (our mark, the keyboard layout, the wired
    /// card's own state, weather and battery as dashed glyphs),
    /// and face unlock is named in Settings
    /// alone, because no camera driver exists: the green check
    /// on the profile only says the password was right, never a
    /// claim that anything was scanned.
    fn draw_lock(&self, c: &Canvas) {
        // The wave is drawn once and cached in the renderer's
        // backdrop buffer, which the kernel desktop otherwise
        // never uses; a frame here is a blit and a few labels.
        const LOCK_BACKDROP: i64 = 0x464c_4f57_4c4f_434b;
        if !c.restore_backdrop(LOCK_BACKDROP) {
            draw_lock_wallpaper(c);
            c.save_backdrop(LOCK_BACKDROP);
        }
        self.draw_bar_glass(c, true);
        // The edges the author settled on: weather and the real date
        // on one side, keyboard, network, battery and the real time
        // on the other.  Date, time and the wired card are read for
        // real; weather and battery are their clear glyphs with a
        // dash, because no weather service and no AML battery are
        // read yet and no number here is invented.
        flow_mark(c, 14, 11, 22);
        draw_weather_glyph(c, 62, 22);
        draw_text(c, Style::UiBold, 88, 12, "--", WHITE, false);
        c.ring(112, 15, 3, 2, WHITE, 255);
        if let Some(date) = long_date(self.arabic) {
            draw_text(
                c,
                Style::SmallBold,
                130,
                15,
                date.as_str(),
                WHITE,
                self.arabic,
            );
        }
        let mut bar_time = Buf::new();
        match rtc::now() {
            Some(t) => {
                two(&mut bar_time, t.hour);
                bar_time.s(":");
                two(&mut bar_time, t.minute);
            }
            None => {
                bar_time.s("--:--");
            }
        }
        let tw = text_width(Style::UiBold, bar_time.as_str(), false);
        let time_x = self.width - 18 - tw;
        draw_text(
            c,
            Style::UiBold,
            time_x,
            12,
            bar_time.as_str(),
            WHITE,
            false,
        );
        draw_battery_glyph(c, time_x - 56, 22);
        self.draw_network_mark(c, time_x - 86, 22);
        // The same old centred pill as the desktop, centred in
        // this taller bar too.
        self.draw_language_pill(c, 9);
        let cx = self.width / 2;
        let (date_y, clock_y, profile_y, r) = self.lock_layout();
        if let Some(date) = long_date(self.arabic) {
            let tw = text_width(Style::UiBold, date.as_str(), self.arabic);
            draw_text(
                c,
                Style::UiBold,
                cx - tw / 2 + 1,
                date_y + 1,
                date.as_str(),
                Color::hex(0x2c6096),
                self.arabic,
            );
            draw_text(
                c,
                Style::UiBold,
                cx - tw / 2,
                date_y,
                date.as_str(),
                WHITE,
                self.arabic,
            );
        }
        let mut time = Buf::new();
        match rtc::now() {
            Some(t) => {
                two(&mut time, t.hour);
                time.s(":");
                two(&mut time, t.minute);
            }
            None => {
                time.s("--:--");
            }
        }
        // Big, as in the picture: the display bitmaps at 1.8x,
        // drawn twice a pixel apart so the light face carries.
        let scale = if self.height >= 700 { 1800 } else { 1400 };
        let tw = font::DISPLAY.text_width(time.as_str()) * scale / 1000;
        draw_display_scaled(
            c,
            cx - tw / 2 + 3,
            clock_y + 5,
            time.as_str(),
            Color::hex(0x5d87b2),
            scale,
        );
        draw_display_scaled(c, cx - tw / 2, clock_y, time.as_str(), WHITE, scale);
        draw_display_scaled(c, cx - tw / 2 + 1, clock_y, time.as_str(), WHITE, scale);
        draw_display_scaled(c, cx - tw / 2 + 2, clock_y, time.as_str(), WHITE, scale);
        if self.account_invalid {
            // The one panel this screen ever shows, because the
            // recovery has to be readable.
            let w = 680.min(self.width - 48).max(300);
            let (x, y) = (cx - w / 2, self.height / 2 - 70);
            glass_panel(c, x, y, w, 196, 24, 248, false);
            c.circle(cx, y + 38, 17, WARN, 255);
            draw_text(
                c,
                Style::UiBold,
                cx - 2,
                y + 27,
                "!",
                Color::hex(0x02162a),
                false,
            );
            self.centered(
                c,
                Style::Title,
                cx,
                y + 64,
                "Account file damaged",
                "ملف الحساب تالف",
                WHITE,
            );
            self.centered(
                c,
                Style::Small,
                cx,
                y + 122,
                "FLOWACCT.DAT is not a valid Flow account, so Flow stays locked.",
                "ملف FLOWACCT.DAT مش حساب Flow صالح، فبيضل Flow مقفلاً.",
                INK,
            );
            self.centered(
                c,
                Style::Small,
                cx,
                y + 148,
                "Recovery: delete FLOWACCT.DAT from FLOWDATA in another system.",
                "الاسترجاع: احذف FLOWACCT.DAT من FLOWDATA بنظام تاني.",
                MUTED,
            );
            self.centered(
                c,
                Style::Small,
                cx,
                y + 170,
                "FAT32 has no permissions, so that always works. Files stay.",
                "FAT32 بلا صلاحيات، فهاد دايماً بيشتغل. الملفات بتضل.",
                MUTED,
            );
            return;
        }
        let Some(acct) = self.account else { return };
        let name = core::str::from_utf8(&acct.username[..acct.username_len]).unwrap_or("");
        // The profile at the agreed size: the drawn circular
        // avatar, not a bare initial.
        draw_lock_avatar(c, cx, profile_y, r);
        if self.lock_status == 2 {
            // Accepted: the green check, on the profile now that
            // there is no notch.  The password did this; no camera
            // is claimed anywhere.
            let (bx, by) = (cx + r * 3 / 4, profile_y + r * 3 / 4);
            c.circle(bx, by, 20, Color::hex(0x0b5c34), 255);
            c.ring(bx, by, 20, 3, Color::hex(0x2fe07a), 255);
            c.line(
                bx - 10,
                by + 1,
                bx - 3,
                by + 8,
                5,
                Color::hex(0x3dff8c),
                255,
            );
            c.line(
                bx - 3,
                by + 8,
                bx + 11,
                by - 8,
                5,
                Color::hex(0x3dff8c),
                255,
            );
        }
        let tw = text_width(Style::UiBold, name, false);
        draw_text(
            c,
            Style::UiBold,
            cx - tw / 2 + 1,
            profile_y + r + 9,
            name,
            Color::hex(0x042a5e),
            false,
        );
        draw_text(
            c,
            Style::UiBold,
            cx - tw / 2,
            profile_y + r + 8,
            name,
            WHITE,
            false,
        );
        self.centered(
            c,
            Style::Small,
            cx,
            profile_y + r + 34,
            "Welcome back",
            "أهلاً بعودتك",
            Color::hex(0xd6ecf7),
        );
        // The password under the profile, in one frosted pill a
        // little bigger than before, with the unlock
        // arrow in it.  Latin, as the account is, so the dots run
        // from the left in either language; a long password draws
        // its dots closer rather than out of the pill.
        let (x, y, w, h) = self.lock_field();
        let now = TICKS.load(Ordering::SeqCst);
        let wrong = now < self.lock_until || self.lock_status == 1;
        // Soft shadow in three falls, then real frosted glass
        // with a lit top edge inside the rim.
        c.rounded_rect(x, y + 13, w, h, 22, Color::hex(0x021a44), 40);
        c.rounded_rect(x, y + 8, w, h, 22, Color::hex(0x021a44), 58);
        c.rounded_rect(x + 1, y + 4, w, h, 22, Color::hex(0x042a5e), 92);
        c.frosted_rect(x, y, w, h, 22, Color::hex(0x0a3a75), 138, 0);
        c.rect_alpha(x + 24, y + 2, w - 48, 1, WHITE, 105);
        c.rounded_stroke(
            x,
            y,
            w,
            h,
            22,
            if wrong { Color::hex(0xff8a7a) } else { WHITE },
            175,
        );
        if self.lock_len == 0 {
            let tw = label_width(self.arabic, Style::Ui, "Password", "كلمة السر");
            label(
                c,
                self.arabic,
                Style::Ui,
                cx - tw / 2 - 12,
                y + 12,
                "Password",
                "كلمة السر",
                Color::hex(0xc4d9ef),
            );
        }
        let step = if self.lock_len > 28 { 5 } else { 8 };
        for i in 0..self.lock_len {
            c.circle(x + 26 + i as i32 * step, y + h / 2, 3, WHITE, 255);
        }
        if self.lock_len > 0 {
            c.rect_alpha(
                x + 18 + self.lock_len as i32 * step,
                y + 10,
                2,
                h - 20,
                WHITE,
                220,
            );
        }
        let (bx, by) = (x + w - 24, y + h / 2);
        let hover = inside(self.cursor_x, self.cursor_y, x + w - 44, y + 2, 40, h - 4);
        c.circle(bx, by + 3, 16, Color::hex(0x021a44), 90);
        c.circle(
            bx,
            by,
            16,
            if hover { Color::hex(0xff8445) } else { CONFIRM },
            255,
        );
        c.glow_ellipse(bx - 4, by - 7, 10, 6, WHITE, 95);
        c.ring(bx, by, 16, 1, Color::hex(0xbfdeff), 180);
        c.line(bx - 5, by, bx + 5, by, 3, Color::hex(0x041630), 255);
        c.line(bx + 1, by - 5, bx + 6, by, 3, Color::hex(0x041630), 255);
        c.line(bx + 1, by + 5, bx + 6, by, 3, Color::hex(0x041630), 255);
        if now < self.lock_until {
            let secs = (self.lock_until - now).div_ceil(100);
            let mut en = Buf::new();
            en.s("Wrong password. Wait ")
                .n(secs)
                .s(" s before the next try.");
            let mut ar = Buf::new();
            ar.s("كلمة السر غلط. استنى ").n(secs).s(" ثانية.");
            self.centered(
                c,
                Style::Small,
                cx,
                y + h + 12,
                en.as_str(),
                ar.as_str(),
                Color::hex(0xffb8b8),
            );
        } else if self.lock_status == 1 {
            self.centered(
                c,
                Style::Small,
                cx,
                y + h + 12,
                "Wrong password.",
                "كلمة السر غلط.",
                Color::hex(0xffb8b8),
            );
        }
    }

    // ---- text editor -------------------------------------------------------------
    // Logical UTF-8, ASCII and Arabic letters only: the Arabic
    // keyboard layout (arabic::keyboard, the same map v1 uses) types
    // real codepoints, the display shapes them, and the cursor,
    // Backspace and Delete move by whole characters, never bytes.
    // A file with anything else -- another script, tashkeel the
    // shaper would drop, controls, broken UTF-8 -- is refused
    // untouched rather than mangled.  Paths stay Latin.

    fn open_editor(&mut self, path: &[u8]) {
        self.ed_path_len = path.len().min(self.ed_path.len());
        self.ed_path[..self.ed_path_len].copy_from_slice(&path[..self.ed_path_len]);
        self.ed_len = 0;
        self.ed_cursor = 0;
        self.ed_anchor = 0;
        self.ed_scroll = 0;
        self.ed_dirty = false;
        self.ed_blocked = false;
        self.ed_name_edit = false;
        // Another file is another story: undo never reaches into
        // the note that was open before it.
        let h = editor_history();
        h.states = [NO_EDITOR_STATE; EDITOR_UNDO_STEPS + 1];
        h.count = 0;
        h.pos = 0;
        h.group_kind = 0;
        self.ed_revision = h.next_revision;
        h.next_revision += 1;
        self.ed_saved_revision = self.ed_revision;
        let stored = self.ed_path;
        let len = self.ed_path_len;
        match disk(|| storage::file_size(&stored[..len])) {
            None => self.ed_status = "New file - type, then Save (Ctrl+S).",
            Some(size) if size as usize > self.ed.len() => {
                self.ed_blocked = true;
                self.ed_status = "Larger than 8 KiB: not opened, not truncated.";
            }
            Some(_) => {
                let n = disk(|| storage::read_file(&stored[..len], &mut self.ed)).unwrap_or(0);
                if !core::str::from_utf8(&self.ed[..n]).is_ok_and(|text| {
                    text.chars()
                        .all(|ch| matches!(ch, '\r' | '\t') || editor_char_ok(ch))
                }) {
                    self.ed_blocked = true;
                    self.ed_status = "Only ASCII/Arabic UTF-8 text: left untouched.";
                    serial::write(b"desktop: editor refused a non-ASCII/Arabic file untouched\n");
                    return;
                }
                // Normalise line endings and tabs for the one buffer.
                let mut out = 0;
                for i in 0..n {
                    match self.ed[i] {
                        b'\r' => {}
                        b'\t' => {
                            self.ed[out] = b' ';
                            out += 1;
                        }
                        b => {
                            self.ed[out] = b;
                            out += 1;
                        }
                    }
                }
                self.ed_len = out;
                self.ed_cursor = out;
                self.ed_anchor = out;
                self.editor_follow();
                self.ed_status = "Loaded from the data disk.";
            }
        }
    }

    fn save_editor(&mut self) {
        if self.ed_blocked {
            self.ed_status = "This file was not opened for editing.";
            return;
        }
        let path = self.ed_path;
        let (plen, len) = (self.ed_path_len, self.ed_len);
        let data = self.ed;
        match disk(|| storage::write_file(&path[..plen], &data[..len])) {
            Ok(()) => {
                self.ed_saved_revision = self.ed_revision;
                self.ed_dirty = false;
                editor_history().group_kind = 0; // a run ends at a save
                self.ed_status = "Saved to the data disk and flushed.";
                self.refresh_files();
            }
            Err(e) => self.ed_status = e,
        }
    }

    fn editor_lines(&self) -> (usize, usize) {
        let w = self.windows[EDITOR];
        let visible = (((w.h - 166) - 24) / 20).max(1) as usize;
        let total = self.ed[..self.ed_len]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
            + 1;
        (total, visible)
    }

    fn editor_follow(&mut self) {
        let (_, visible) = self.editor_lines();
        let line = self.ed[..self.ed_cursor]
            .iter()
            .filter(|&&b| b == b'\n')
            .count();
        if line < self.ed_scroll {
            self.ed_scroll = line;
        } else if line >= self.ed_scroll + visible {
            self.ed_scroll = line + 1 - visible;
        }
    }

    /// Whole characters or nothing: a لا that does not fit in the
    /// 8 KiB buffer is not half-inserted.
    fn editor_selection(&self) -> (usize, usize) {
        let a = self.ed_anchor.min(self.ed_len);
        let b = self.ed_cursor.min(self.ed_len);
        (a.min(b), a.max(b))
    }

    fn editor_delete_selection(&mut self) -> bool {
        let (start, end) = self.editor_selection();
        if start == end {
            return false;
        }
        self.ed.copy_within(end..self.ed_len, start);
        self.ed_len -= end - start;
        self.ed_cursor = start;
        self.ed_anchor = start;
        self.ed_dirty = true;
        true
    }

    fn editor_state(&self) -> EditorState {
        EditorState {
            text: self.ed, len: self.ed_len,
            cursor: self.ed_cursor.min(self.ed_len),
            anchor: self.ed_anchor.min(self.ed_len),
            revision: self.ed_revision,
        }
    }

    /// One undoable change, the Windows EDIT's rules over whole
    /// characters: kind 1 a typing run, 2 Backspaces, 3 Deletes,
    /// 0 its own step.  Work that changed no text records nothing.
    fn editor_change(&mut self, kind: u8, close: bool,
                     work: impl FnOnce(&mut Self) -> bool) -> bool {
        let before = self.editor_state();
        let kind = if before.cursor == before.anchor { kind } else { 0 };
        if !work(self) {
            self.ed_dirty = self.ed_revision != self.ed_saved_revision;
            return false;
        }
        let h = editor_history();
        if before.len == self.ed_len && before.text[..before.len] == self.ed[..self.ed_len] {
            h.group_kind = 0;
            self.ed_dirty = self.ed_revision != self.ed_saved_revision;
            return true;
        }
        self.ed_revision = h.next_revision;
        h.next_revision += 1;
        let after = self.editor_state();
        let same = |a: &EditorState, b: &EditorState| {
            a.len == b.len && a.text[..a.len] == b.text[..b.len]
        };
        let grouped = kind != 0 && h.group_kind == kind && h.pos > 0
            && h.pos + 1 == h.count && h.group_keys < 32
            && before.cursor == h.group_cursor
            && same(&h.states[h.pos], &before);
        if grouped {
            h.states[h.pos] = after;
            h.group_keys += 1;
        } else {
            if h.count == 0 || !same(&h.states[h.pos], &before) {
                h.states[0] = before;
                h.count = 1;
                h.pos = 0;
            } else {
                h.states[h.pos] = before;
                h.count = h.pos + 1;
            }
            if h.count == EDITOR_UNDO_STEPS + 1 {
                h.states.copy_within(1..EDITOR_UNDO_STEPS + 1, 0);
                h.count -= 1;
                h.pos -= 1;
            }
            h.pos += 1;
            h.states[h.pos] = after;
            h.count = h.pos + 1;
            h.group_keys = 1;
        }
        h.group_kind = if close { 0 } else { kind };
        h.group_cursor = after.cursor;
        self.ed_dirty = self.ed_revision != self.ed_saved_revision;
        true
    }

    fn editor_can_travel(&self, redo: bool) -> bool {
        let h = editor_history();
        !self.ed_blocked && h.count > 0
            && h.states[h.pos].len == self.ed_len
            && h.states[h.pos].text[..self.ed_len] == self.ed[..self.ed_len]
            && if redo { h.pos + 1 < h.count } else { h.pos > 0 }
    }

    fn editor_travel(&mut self, redo: bool) -> bool {
        if !self.editor_can_travel(redo) {
            self.ed_status = if redo { "Nothing to redo." } else { "Nothing to undo." };
            return false;
        }
        let h = editor_history();
        if redo { h.pos += 1 } else { h.pos -= 1 }
        let state = h.states[h.pos];
        h.group_kind = 0;
        self.ed = state.text;
        self.ed_len = state.len;
        self.ed_cursor = state.cursor;
        self.ed_anchor = state.anchor;
        self.ed_revision = state.revision;
        self.ed_dirty = self.ed_revision != self.ed_saved_revision;
        self.ed_status = if redo { "Redone - Ctrl+Z undoes it." }
                         else { "Undone - Ctrl+Y brings it back." };
        self.editor_follow();
        serial::write(if redo { b"desktop: editor redo, length=".as_slice() }
                      else { b"desktop: editor undo, length=" });
        serial::num(state.len as u64);
        serial::write(b"\n");
        true
    }

    /// The system clipboard, the same bytes a Windows program
    /// copies and pastes: Arabic travels whole here, and anything
    /// this editor cannot spell is refused whole, never mangled.
    fn editor_paste(&mut self) {
        static mut CLIP: [u8; 8192] = [0; 8192];
        let Some(len) = locked(procs::clipboard_len) else {
            self.ed_status = "Clipboard is empty.";
            return;
        };
        let bytes = unsafe { &mut *ptr::addr_of_mut!(CLIP) };
        locked(|| procs::clipboard_read(&mut bytes[..len]));
        if !core::str::from_utf8(&bytes[..len])
            .is_ok_and(|text| text.chars().all(editor_char_ok))
        {
            self.ed_status = "Clipboard is not ASCII/Arabic text: nothing pasted.";
            return;
        }
        let text: &[u8] = &bytes[..len];
        self.editor_change(0, false, |d| d.editor_insert(text));
    }

    fn editor_insert(&mut self, bytes: &[u8]) -> bool {
        let (start, end) = self.editor_selection();
        if bytes.is_empty()
            || self.ed_len - (end - start) + bytes.len() > self.ed.len()
        {
            if !bytes.is_empty() {
                self.ed_status = "8 KiB buffer full: nothing inserted.";
            }
            return false;
        }
        self.editor_delete_selection();
        self.ed
            .copy_within(self.ed_cursor..self.ed_len, self.ed_cursor + bytes.len());
        self.ed[self.ed_cursor..self.ed_cursor + bytes.len()].copy_from_slice(bytes);
        self.ed_cursor += bytes.len();
        self.ed_anchor = self.ed_cursor;
        self.ed_len += bytes.len();
        self.ed_dirty = true;
        true
    }

    fn editor_key(&mut self, key: u8) {
        if self.ed_name_edit {
            match key {
                8 => self.ed_path_len = self.ed_path_len.saturating_sub(1),
                27 => self.ed_name_edit = false,
                10 => {
                    let path = self.ed_path;
                    let len = self.ed_path_len;
                    if len > 0 {
                        self.open_editor(&path[..len]);
                    }
                }
                0x20..=0x7e if self.ed_path_len < self.ed_path.len() => {
                    self.ed_path[self.ed_path_len] = key;
                    self.ed_path_len += 1;
                }
                _ => {}
            }
            return;
        }
        let line_start = |d: &Self, at: usize| {
            d.ed[..at]
                .iter()
                .rposition(|&b| b == b'\n')
                .map_or(0, |i| i + 1)
        };
        if matches!(key, KEY_PAGE_UP | KEY_PAGE_DOWN) {
            // Page keys move the view, not the cursor; the next edit
            // or cursor key brings the view back to the cursor.
            let (total, visible) = self.editor_lines();
            let page = visible.saturating_sub(1).max(1) as i32;
            scroll_by(
                &mut self.ed_scroll,
                if key == KEY_PAGE_UP { -page } else { page },
                total,
                visible,
            );
            return;
        }
        // Shift selects: the same movement, with the anchor left
        // where it was.  A plain left or right first collapses a
        // selection to its near end.
        let shift = (KEY_SHIFT_UP..=KEY_SHIFT_END).contains(&key);
        let key = match key {
            KEY_SHIFT_UP => 0x81, KEY_SHIFT_DOWN => 0x82,
            KEY_SHIFT_LEFT => 0x83, KEY_SHIFT_RIGHT => 0x84,
            KEY_SHIFT_HOME => 0x85, KEY_SHIFT_END => 0x86,
            k => k,
        };
        let (sel_a, sel_b) = self.editor_selection();
        if !shift && sel_a != sel_b && matches!(key, 0x83 | 0x84) {
            self.ed_cursor = if key == 0x83 { sel_a } else { sel_b };
            self.ed_anchor = self.ed_cursor;
            self.editor_follow();
            return;
        }
        match key {
            19 => self.save_editor(), // Ctrl+S
            1 => { self.ed_anchor = 0; self.ed_cursor = self.ed_len; } // Ctrl+A
            3 | 24 if sel_a != sel_b => { // Ctrl+C / Ctrl+X
                let bytes = self.ed;
                locked(|| procs::clipboard_set(&bytes[sel_a..sel_b]));
                serial::write(b"desktop: editor copied bytes=");
                serial::num((sel_b - sel_a) as u64);
                serial::write(b"\n");
                if key == 24 && !self.ed_blocked {
                    self.editor_change(0, false, |d| d.editor_delete_selection());
                }
            }
            22 if !self.ed_blocked => self.editor_paste(), // Ctrl+V
            26 if !self.ed_blocked => { self.editor_travel(false); } // Ctrl+Z
            25 if !self.ed_blocked => { self.editor_travel(true); } // Ctrl+Y
            8 if !self.ed_blocked && (sel_a != sel_b || self.ed_cursor > 0) => {
                self.editor_change(2, false, |d| {
                    if !d.editor_delete_selection() {
                        // One whole character, however many bytes it is.
                        let at = prev_boundary(&d.ed[..d.ed_len], d.ed_cursor);
                        d.ed.copy_within(d.ed_cursor..d.ed_len, at);
                        d.ed_len -= d.ed_cursor - at;
                        d.ed_cursor = at;
                        d.ed_anchor = at;
                        d.ed_dirty = true;
                    }
                    true
                });
            }
            127 if !self.ed_blocked && (sel_a != sel_b || self.ed_cursor < self.ed_len) => {
                self.editor_change(3, false, |d| {
                    if !d.editor_delete_selection() {
                        let at = next_boundary(&d.ed[..d.ed_len], d.ed_cursor);
                        d.ed.copy_within(at..d.ed_len, d.ed_cursor);
                        d.ed_len -= at - d.ed_cursor;
                        d.ed_anchor = d.ed_cursor;
                        d.ed_dirty = true;
                    }
                    true
                });
            }
            // Logical order, like v1: left is the previous character
            // even on a right-to-left line.
            0x83 if self.ed_cursor > 0 => {
                self.ed_cursor = prev_boundary(&self.ed[..self.ed_len], self.ed_cursor)
            }
            0x84 if self.ed_cursor < self.ed_len => {
                self.ed_cursor = next_boundary(&self.ed[..self.ed_len], self.ed_cursor)
            }
            0x85 => self.ed_cursor = line_start(self, self.ed_cursor),
            0x86 => {
                let rest = &self.ed[self.ed_cursor..self.ed_len];
                self.ed_cursor += rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
            }
            0x81 | 0x82 => {
                let start = line_start(self, self.ed_cursor);
                // The column is characters, so an Arabic line and a
                // Latin line line up by letter, not by byte.
                let column = core::str::from_utf8(&self.ed[start..self.ed_cursor])
                    .map_or(0, |text| text.chars().count());
                let target = if key == 0x81 {
                    if start == 0 {
                        return;
                    }
                    line_start(self, start - 1)
                } else {
                    let rest = &self.ed[start..self.ed_len];
                    match rest.iter().position(|&b| b == b'\n') {
                        Some(i) => start + i + 1,
                        None => return,
                    }
                };
                let rest = &self.ed[target..self.ed_len];
                let line_len = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
                let line = core::str::from_utf8(&rest[..line_len]).unwrap_or("");
                self.ed_cursor = target
                    + line
                        .char_indices()
                        .nth(column)
                        .map_or(line_len, |(at, _)| at);
            }
            10 if !self.ed_blocked => {
                self.editor_change(0, false, |d| d.editor_insert(b"\n"));
            }
            0x20..=0x7e if !self.ed_blocked => {
                // The keyboard layout decides, never the interface
                // language.  Unmapped keys (digits, space, most
                // punctuation) stay what they are, as in v1.
                match self.kb_arabic.then(|| arabic::keyboard(key)).flatten() {
                    Some((first, second)) => {
                        let mut bytes = [0u8; 8];
                        let mut n = 0;
                        for cp in [first, second] {
                            if let Some(ch) = (cp != 0).then(|| char::from_u32(cp as u32)).flatten()
                            {
                                n += ch.encode_utf8(&mut bytes[n..]).len();
                            }
                        }
                        self.editor_change(1, key == b' ', |d| d.editor_insert(&bytes[..n]));
                    }
                    None => {
                        self.editor_change(1, key == b' ', |d| d.editor_insert(&[key]));
                    }
                }
            }
            _ => {}
        }
        if !shift && matches!(key, 0x81..=0x86) {
            self.ed_anchor = self.ed_cursor;
        }
        self.editor_follow();
    }

    fn draw_editor(&self, c: &Canvas, w: Window) {
        c.rounded_rect(
            w.x + 20,
            w.y + 58,
            w.w - 332,
            38,
            11,
            Color::hex(0x03030c),
            190,
        );
        if self.ed_name_edit {
            c.rounded_stroke(w.x + 20, w.y + 58, w.w - 332, 38, 11, ACCENT, 220);
        }
        let end = c.text_bytes(
            &font::UI,
            w.x + 36,
            w.y + 67,
            &self.ed_path[..self.ed_path_len],
            WHITE,
        );
        if self.ed_dirty {
            c.circle(end + 14, w.y + 77, 4, ACCENT, 255);
        }
        if self.ed_name_edit {
            label(
                c,
                self.arabic,
                Style::Small,
                w.x + 36,
                w.y + 100,
                "Enter opens or creates this path",
                "Enter يفتح أو ينشئ هذا المسار",
                MUTED,
            );
        }
        // Undo and Redo beside Save, quiet Flow blue and honestly
        // dim when that direction has nothing: the buttons say the
        // same thing Ctrl+Z and Ctrl+Y would do.
        for (x, redo, en, ar) in [
            (w.x + w.w - 300, false, "Undo", "تراجع"),
            (w.x + w.w - 216, true, "Redo", "إعادة"),
        ] {
            let live = self.editor_can_travel(redo);
            c.rounded_rect(x, w.y + 58, 76, 38, 13,
                           Color::hex(if live { 0x1d5086 } else { 0x10203c }), 235);
            c.rounded_stroke(x, w.y + 58, 76, 38, 13, CYAN, if live { 110 } else { 36 });
            let text = if self.arabic { ar } else { en };
            let rtl = !text.is_ascii();
            let tw = text_width(Style::UiBold, text, rtl);
            draw_text(c, Style::UiBold, x + (76 - tw) / 2, w.y + 67, text,
                      if live { WHITE } else { MUTED }, rtl);
        }
        self.button(
            c,
            w.x + w.w - 132,
            w.y + 58,
            108,
            if self.arabic { "حفظ" } else { "Save" },
        );
        let (tx, ty, th) = (w.x + 16, w.y + 112, w.h - 166);
        c.rounded_rect(tx, ty, w.w - 32, th, 16, Color::hex(0x03030c), 205);
        let (total, visible) = self.editor_lines();
        let cursor_line = self.ed[..self.ed_cursor]
            .iter()
            .filter(|&&b| b == b'\n')
            .count();
        let first = self.ed_scroll.min(max_scroll(total, visible));
        let mut at = 0usize;
        let mut line_no = 0usize;
        while line_no < first && at < self.ed_len {
            match self.ed[at..self.ed_len].iter().position(|&b| b == b'\n') {
                Some(i) => {
                    at += i + 1;
                    line_no += 1;
                }
                None => break,
            }
        }
        for row in 0..visible {
            let y = ty + 14 + row as i32 * 20;
            let rest = &self.ed[at..self.ed_len];
            let len = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
            // Shaped display of the logical line: an Arabic line is
            // right-aligned and shaped by the same code as every
            // label, a Latin line stays left.  Long lines are clipped
            // for display only, at a character boundary; the buffer
            // and the file keep every byte.
            let line = core::str::from_utf8(&rest[..len]).unwrap_or("");
            let rtl = line.chars().any(|ch| !ch.is_ascii());
            let (left, right) = (tx + 16, w.x + w.w - 46);
            // visual() lays out at most 160 characters; clip there
            // first so width and caret describe what is drawn.
            let mut shown = &line[..line.char_indices().nth(160).map_or(len, |(at, _)| at)];
            while !shown.is_empty() && text_width(Style::Small, shown, rtl) > right - left {
                shown = &shown[..prev_boundary(shown.as_bytes(), shown.len())];
            }
            let width = text_width(Style::Small, shown, rtl);
            // The selection under the glyphs, Flow blue; in a
            // right-to-left line the logical prefix widths are the
            // same approximation the caret below already uses.
            let (sel_a, sel_b) = self.editor_selection();
            let (a, b) = (sel_a.max(at).min(at + shown.len()),
                          sel_b.min(at + shown.len()).max(at));
            if sel_a <= at + len && sel_b >= at
                && (a < b || (a == b && sel_a < sel_b && sel_b > at + len && a == at + shown.len()))
            {
                let before = |to: usize| {
                    let to = (to - at).min(shown.len());
                    let to = if shown.is_char_boundary(to) { to } else { shown.len() };
                    text_width(Style::Small, &shown[..to], rtl)
                };
                let (x1, x2) = if rtl {
                    (right - before(b), right - before(a))
                } else {
                    (left + before(a), left + before(b))
                };
                let tail = if sel_b > at + len { 6 } else { 0 };
                c.rounded_rect(x1.min(x2) - 2, y - 1,
                               (x2 - x1).abs() + 4 + tail, 19, 5,
                               Color::hex(0x146cc8), 255);
            }
            draw_text(
                c,
                Style::Small,
                if rtl { right - width } else { left },
                y,
                shown,
                INK,
                rtl,
            );
            if line_no == cursor_line && TICKS.load(Ordering::SeqCst) / 50 % 2 == 0 {
                // Caret from the logical prefix; in a mixed-direction
                // line this is approximate, as in v1.
                let before = (self.ed_cursor - at).min(shown.len());
                let before = if shown.is_char_boundary(before) {
                    before
                } else {
                    shown.len()
                };
                let prefix = text_width(Style::Small, &shown[..before], rtl);
                let caret = if rtl { right - prefix } else { left + prefix };
                c.rounded_rect(caret, y, 2, 16, 1, ACCENT, 255);
            }
            if at + len >= self.ed_len {
                break;
            }
            at += len + 1;
            line_no += 1;
        }
        draw_scrollbar(
            c,
            w.x + w.w - 38,
            w.y + 120,
            w.h - 182,
            total,
            visible,
            first,
        );
        let mut status = Buf::new();
        status
            .n(self.ed_len as u64)
            .s(" B  KB ")
            .s(if self.kb_arabic { "ar" } else { "en" })
            .s("   ");
        draw_text(
            c,
            Style::Small,
            w.x + 24,
            w.y + w.h - 40,
            status.as_str(),
            MUTED,
            false,
        );
        draw_text(
            c,
            Style::Small,
            w.x + 150,
            w.y + w.h - 40,
            self.ed_status,
            MUTED,
            false,
        );
    }

    // ---- calculator ----------------------------------------------------------------
    // Fixed point, six decimal places, i128 intermediates.

    fn calc_set(&mut self, text: &[u8]) {
        self.calc_len = text.len().min(self.calc_display.len());
        self.calc_display[..self.calc_len].copy_from_slice(&text[..self.calc_len]);
    }

    fn calc_value(&self) -> i64 {
        parse_fixed(&self.calc_display[..self.calc_len])
    }

    fn calc_show(&mut self, value: Option<i64>) {
        match value {
            Some(v) => {
                let mut out = [0u8; 24];
                let n = format_fixed(v, &mut out);
                self.calc_set(&out[..n]);
                self.calc_error = false;
            }
            None => {
                self.calc_set(b"Error");
                self.calc_error = true;
                self.calc_acc = None;
                self.calc_op = None;
            }
        }
        self.calc_fresh = true;
    }

    fn calc_press(&mut self, key: u8) {
        const SCALE: i128 = 1_000_000;
        if key == b'C' || key == 27 {
            self.calc_set(b"0");
            self.calc_acc = None;
            self.calc_op = None;
            self.calc_error = false;
            self.calc_fresh = true;
            return;
        }
        if self.calc_error && !key.is_ascii_digit() {
            return;
        }
        match key {
            b'0'..=b'9' => {
                if self.calc_fresh || self.calc_error || &self.calc_display[..self.calc_len] == b"0"
                {
                    self.calc_set(&[key]);
                } else if self.calc_len < 18 {
                    self.calc_display[self.calc_len] = key;
                    self.calc_len += 1;
                }
                self.calc_fresh = false;
                self.calc_error = false;
            }
            b'.' => {
                if self.calc_fresh {
                    self.calc_set(b"0.");
                } else if !self.calc_display[..self.calc_len].contains(&b'.') && self.calc_len < 18
                {
                    self.calc_display[self.calc_len] = b'.';
                    self.calc_len += 1;
                }
                self.calc_fresh = false;
            }
            8 => {
                if !self.calc_fresh && self.calc_len > 1 {
                    self.calc_len -= 1;
                } else if !self.calc_fresh {
                    self.calc_set(b"0");
                    self.calc_fresh = true;
                }
            }
            b'N' => {
                let v = self.calc_value();
                self.calc_show(Some(-v));
                self.calc_fresh = false;
            }
            b'%' => {
                let v = self.calc_value() as i128 / 100;
                self.calc_show(i64::try_from(v).ok());
            }
            b'+' | b'-' | b'*' | b'/' => {
                if let (Some(acc), Some(op)) = (self.calc_acc, self.calc_op) {
                    if !self.calc_fresh {
                        let v = compute(acc, op, self.calc_value(), SCALE);
                        self.calc_show(v);
                        if self.calc_error {
                            return;
                        }
                    }
                }
                self.calc_acc = Some(self.calc_value());
                self.calc_op = Some(key);
                self.calc_fresh = true;
            }
            b'=' | 10 => {
                if let (Some(acc), Some(op)) = (self.calc_acc, self.calc_op) {
                    let v = compute(acc, op, self.calc_value(), SCALE);
                    self.calc_acc = None;
                    self.calc_op = None;
                    self.calc_show(v);
                }
            }
            _ => {}
        }
    }

    fn draw_calc(&self, c: &Canvas, w: Window) {
        c.rounded_rect(
            w.x + 20,
            w.y + 62,
            w.w - 40,
            68,
            16,
            Color::hex(0x03030c),
            210,
        );
        let text = &self.calc_display[..self.calc_len];
        let width: i32 = text
            .iter()
            .filter_map(|&b| font::TITLE.glyph(b))
            .map(|g| g.advance as i32)
            .sum();
        c.text_bytes(
            &font::TITLE,
            w.x + w.w - 40 - width,
            w.y + 80,
            text,
            if self.calc_error {
                Color::hex(0xff6a5a)
            } else {
                WHITE
            },
        );
        if let Some(op) = self.calc_op {
            c.text_bytes(&font::UI_BOLD, w.x + 36, w.y + 84, &[op], ACCENT);
        }
        for (row, keys) in CALC_ROWS.iter().enumerate() {
            for (col, &(label_text, _)) in keys.iter().enumerate() {
                if row == 4 && col == 1 {
                    continue; // under the wide zero
                }
                let (x, y, bw, bh) = calc_rect(w, row as i32, col as i32);
                let operator = col == 3 || row == 0;
                c.rounded_rect(
                    x,
                    y,
                    bw,
                    bh,
                    14,
                    if operator {
                        BUTTON
                    } else {
                        Color::hex(0x0f4e8f)
                    },
                    235,
                );
                let tw = text_width(Style::UiBold, label_text, false);
                draw_text(
                    c,
                    Style::UiBold,
                    x + (bw - tw) / 2,
                    y + bh / 2 - 11,
                    label_text,
                    if operator {
                        Color::hex(0x041630)
                    } else {
                        WHITE
                    },
                    false,
                );
            }
        }
    }

    fn calc_click(&mut self, x: i32, y: i32) {
        let w = self.windows[CALC];
        for (row, keys) in CALC_ROWS.iter().enumerate() {
            for (col, &(_, key)) in keys.iter().enumerate() {
                let (bx, by, bw, bh) = calc_rect(w, row as i32, col as i32);
                if inside(x, y, bx, by, bw, bh) {
                    self.calc_press(key);
                    return;
                }
            }
        }
    }
}

const CALC_ROWS: [[(&str, u8); 4]; 5] = [
    [("C", b'C'), ("+/-", b'N'), ("%", b'%'), ("/", b'/')],
    [("7", b'7'), ("8", b'8'), ("9", b'9'), ("x", b'*')],
    [("4", b'4'), ("5", b'5'), ("6", b'6'), ("-", b'-')],
    [("1", b'1'), ("2", b'2'), ("3", b'3'), ("+", b'+')],
    [("0", b'0'), ("0", b'0'), (".", b'.'), ("=", b'=')],
];

fn calc_rect(w: Window, row: i32, col: i32) -> (i32, i32, i32, i32) {
    let bw = (w.w - 40 - 30) / 4;
    let x = w.x + 20 + col * (bw + 10);
    let y = w.y + 150 + row * 64;
    if row == 4 && col == 0 {
        (x, y, bw * 2 + 10, 54) // wide zero; col 1 is the same key
    } else {
        (x, y, bw, 54)
    }
}

fn compute(a: i64, op: u8, b: i64, scale: i128) -> Option<i64> {
    let (a, b) = (a as i128, b as i128);
    let v = match op {
        b'+' => a + b,
        b'-' => a - b,
        b'*' => a * b / scale,
        b'/' => {
            if b == 0 {
                return None;
            }
            a * scale / b
        }
        _ => return None,
    };
    i64::try_from(v).ok()
}

fn parse_fixed(text: &[u8]) -> i64 {
    let (sign, rest) = match text.strip_prefix(b"-") {
        Some(r) => (-1i128, r),
        None => (1, text),
    };
    let (mut whole, mut frac, mut place) = (0i128, 0i128, 0i128);
    for &b in rest {
        match b {
            b'.' => place = 100_000,
            b'0'..=b'9' if place == 0 => whole = whole * 10 + (b - b'0') as i128,
            b'0'..=b'9' => {
                frac += (b - b'0') as i128 * place;
                place /= 10;
            }
            _ => {}
        }
    }
    (sign * (whole * 1_000_000 + frac)).clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

fn format_fixed(value: i64, out: &mut [u8; 24]) -> usize {
    let mut n = 0;
    let mut v = value as i128;
    if v < 0 {
        out[n] = b'-';
        n += 1;
        v = -v;
    }
    let whole = v / 1_000_000;
    let mut digits = [0u8; 20];
    let mut d = 0;
    let mut x = whole;
    loop {
        digits[d] = b'0' + (x % 10) as u8;
        d += 1;
        x /= 10;
        if x == 0 {
            break;
        }
    }
    while d > 0 {
        d -= 1;
        out[n] = digits[d];
        n += 1;
    }
    let mut frac = v % 1_000_000;
    if frac != 0 {
        out[n] = b'.';
        n += 1;
        let mut place = 100_000;
        while frac != 0 {
            out[n] = b'0' + (frac / place) as u8;
            n += 1;
            frac %= place;
            place /= 10;
        }
    }
    n
}

// ---- Photos, Music, Calendar ---------------------------------------------------
// Three bounded applications on drivers that already exist, with
// the pure halves in media.rs.  Photos and Music list the FLOWDATA
// root only -- a listing holds 128 entries and each window
// shows the first 16 of its kind, said on screen -- through the
// same doors that hide the account verifier.  A picture is read
// whole into one static buffer and checked -- BMP in media.rs, PNG
// and baseline JPEG in browser.rs's one decoder pair, whole at
// their source bounds -- before a pixel is drawn; a
// WAV goes through audio::play_file itself, which blocks this task
// for the sound's length, so Music draws that fact first and has
// no Stop button to pretend with.  The calendar is the RTC's own
// month plus FLOWCAL.TXT through the guarded writer; a damaged
// events file is shown as refused and never overwritten.

/// One whole picture file (4 MiB, so Flow's own whole-screen BMP
/// screenshot opens too).  Static because the desktop lives on the
/// kernel stack; only the desktop task touches it, and the disk
/// read runs under the usual disk lock.
static mut PHOTO_BYTES: [u8; media::MAX_BMP] = [0; media::MAX_BMP];

fn photo_bytes() -> &'static mut [u8; media::MAX_BMP] {
    unsafe { &mut *ptr::addr_of_mut!(PHOTO_BYTES) }
}

/// One PNG or JPEG decoded whole: RGB rows at the decoders' own
/// source bounds (PNG 1600x1200 is the larger), so a picture on the
/// disk is never shrunk to the browser's 640x300 page size.  The
/// decode scratch is the browser's BR_PNG -- one desktop task, one
/// decode at a time, and a page picture's pixels live elsewhere.
static mut PHOTO_PIXELS: [u8; 1600 * 1200 * 3] = [0; 1600 * 1200 * 3];

fn photo_pixels() -> &'static mut [u8; 1600 * 1200 * 3] {
    unsafe { &mut *ptr::addr_of_mut!(PHOTO_PIXELS) }
}

/// Session thumbnails, 36x24 RGB at most, one per list row.
static mut PHOTO_THUMBS: [[u8; 36 * 24 * 3]; 16] = [[0; 36 * 24 * 3]; 16];

fn photo_thumbs() -> &'static mut [[u8; 36 * 24 * 3]; 16] {
    unsafe { &mut *ptr::addr_of_mut!(PHOTO_THUMBS) }
}


/// One whole video file (16 MiB) and its frame index, static for the
/// same reason as the photo buffers: the desktop lives on the kernel
/// stack and only the desktop task touches these.
static mut VIDEO_BYTES: [u8; video::MAX_FILE] = [0; video::MAX_FILE];

fn video_bytes() -> &'static mut [u8; video::MAX_FILE] {
    unsafe { &mut *ptr::addr_of_mut!(VIDEO_BYTES) }
}

/// One decoded video frame, RGB at the player's own 640x480 bound.
static mut VIDEO_PIXELS: [u8; 640 * 480 * 3] = [0; 640 * 480 * 3];

fn video_pixels() -> &'static mut [u8; 640 * 480 * 3] {
    unsafe { &mut *ptr::addr_of_mut!(VIDEO_PIXELS) }
}

static mut VIDEO_INDEX: video::Index = video::Index::new();

fn video_index() -> &'static mut video::Index {
    unsafe { &mut *ptr::addr_of_mut!(VIDEO_INDEX) }
}

/// "1:05" into a Buf, for the player's time readout.
fn write_mmss(b: &mut Buf, ms: u64) {
    let secs = ms / 1000;
    b.n(secs / 60).s(":");
    if secs % 60 < 10 {
        b.s("0");
    }
    b.n(secs % 60);
}

/// Fill one stereo PCM16 segment of the audio ring from the open
/// file's indexed audio chunks.  The chunks concatenated are the
/// timeline; mono is duplicated, MP4 `twos` bytes are swapped, and
/// past the end is silence, never a wrap into the beginning.
fn fill_video_audio(info: &video::Info, segment: &mut [u8], start_frame: u64) {
    segment.fill(0);
    if info.audio_kind != 1 || info.audio_channels == 0 {
        return;
    }
    let channels = info.audio_channels as usize;
    let frame_bytes = channels * 2;
    let out_frames = segment.len() / 4;
    let want_start = start_frame * frame_bytes as u64;
    let want_end = want_start + (out_frames * frame_bytes) as u64;
    let bytes = video_bytes();
    let index = video_index();
    let mut logical = 0u64;
    for chunk in &index.audio[..info.audio_chunks] {
        let chunk_start = logical;
        let chunk_end = logical + chunk.len as u64;
        logical = chunk_end;
        if chunk_end <= want_start {
            continue;
        }
        if chunk_start >= want_end {
            break;
        }
        let from = want_start.max(chunk_start);
        let to = want_end.min(chunk_end);
        // Whole source frames inside the overlap.
        let first = from.div_ceil(frame_bytes as u64);
        let last = to / frame_bytes as u64;
        for frame in first..last {
            let src_logical = frame * frame_bytes as u64;
            let src_at = chunk.offset as usize + (src_logical - chunk_start) as usize;
            let out_at = ((src_logical - want_start) / frame_bytes as u64) as usize * 4;
            let sample = |ch: usize| -> [u8; 2] {
                let at = src_at + ch * 2;
                if info.audio_big_endian {
                    [bytes[at + 1], bytes[at]]
                } else {
                    [bytes[at], bytes[at + 1]]
                }
            };
            segment[out_at..out_at + 2].copy_from_slice(&sample(0));
            let right = if channels == 2 { sample(1) } else { sample(0) };
            segment[out_at + 2..out_at + 4].copy_from_slice(&right);
        }
    }
}

fn has_extension(name: &[u8], extension: &[u8]) -> bool {
    name.len() > extension.len()
        && name[name.len() - extension.len()..].eq_ignore_ascii_case(extension)
}

/// The FLOWDATA root's files of one kind, straight off the disk.
/// The second value says something was left out -- a root past the
/// listing's 128 entries, or a seventeenth file of this kind --
/// so the window can say its list is the first of them, not all.
fn media_root_any(extensions: &[&[u8]], out: &mut [storage::FileInfo; 16]) -> (usize, bool) {
    let mut entries = [NO_FILE; storage::MAX_LISTED];
    let (count, mut more) = disk(|| storage::list_dir_limited(b"", &mut entries));
    let mut n = 0;
    for e in &entries[..count] {
        if e.directory || !extensions.iter().any(|x| has_extension(&e.name[..e.name_len], x)) {
            continue;
        }
        if n < out.len() {
            out[n] = *e;
            n += 1;
        } else {
            more = true;
        }
    }
    (n, more)
}

const MONTHS: [(&str, &str); 12] = [
    ("January", "كانون الثاني"),
    ("February", "شباط"),
    ("March", "آذار"),
    ("April", "نيسان"),
    ("May", "أيار"),
    ("June", "حزيران"),
    ("July", "تموز"),
    ("August", "آب"),
    ("September", "أيلول"),
    ("October", "تشرين الأول"),
    ("November", "تشرين الثاني"),
    ("December", "كانون الأول"),
];

const WEEKDAYS: [(&str, &str); 7] = [
    ("Sun", "الأحد"),
    ("Mon", "الاثنين"),
    ("Tue", "الثلاثاء"),
    ("Wed", "الأربعاء"),
    ("Thu", "الخميس"),
    ("Fri", "الجمعة"),
    ("Sat", "السبت"),
];

impl Desktop {
    /// A small button that can also be the quiet one: the zoom the
    /// picture is not at, a month arrow, Refresh.
    fn chip(&self, c: &Canvas, x: i32, y: i32, w: i32, en: &str, ar: &str, active: bool) {
        if active {
            self.button(c, x, y, w, if self.arabic { ar } else { en });
            return;
        }
        c.rounded_gradient_alpha(
            x,
            y,
            w,
            38,
            13,
            Color::hex(0x1663b4),
            Color::hex(0x0d4a8a),
            235,
        );
        c.rounded_stroke(x, y, w, 38, 13, WHITE, 74);
        c.rect_alpha(x + 13, y + 1, (w - 26).max(0), 1, WHITE, 60);
        let tw = label_width(self.arabic, Style::UiBold, en, ar);
        label(
            c,
            self.arabic,
            Style::UiBold,
            x + (w - tw) / 2,
            y + 9,
            en,
            ar,
            WHITE,
        );
    }

    // ---- Photos ---------------------------------------------------------------

    fn refresh_photos(&mut self) {
        let (count, more) =
            media_root_any(&[b".BMP", b".PNG", b".JPG", b".JPEG", b".GIF"], &mut self.photo_entries);
        self.photo_count = count;
        self.photo_at = self.photo_at.min(count.saturating_sub(1));
        // The list may name different files now; a thumbnail must
        // never outlive the row it was made from.
        self.thumb_valid = [false; 16];
        self.photo_status = if count == 0 {
            "No BMP, PNG, JPEG or GIF in the FLOWDATA root."
        } else if more {
            "First 16, root only."
        } else {
            ""
        };
        serial::write(b"photos: pictures in the FLOWDATA root=");
        serial::num(count as u64);
        serial::write(b"
");
        self.load_photo();
    }

    /// One pixel of the open picture, whichever format it is: a BMP
    /// reads its checked file bytes, a PNG or JPEG the RGB rows the
    /// decoder left whole.  `None` outside, never a guess.
    fn photo_pixel(&self, x: u32, y: u32) -> Option<(u8, u8, u8)> {
        let (w, h) = self.photo_dims;
        if x >= w || y >= h {
            return None;
        }
        match self.photo_kind {
            1 => media::bmp_pixel(self.photo?, &photo_bytes()[..self.photo_len], x, y),
            2 | 3 | 4 => {
                let at = (y as usize * w as usize + x as usize) * 3;
                let px = photo_pixels().get(at..at + 3)?;
                Some((px[0], px[1], px[2]))
            }
            _ => None,
        }
    }

    /// The open picture's thumbnail for its list row, box-averaged
    /// down to 36x24 at most.  Made on open, not on listing: opening
    /// Photos stays fast even with sixteen large files in the root.
    fn make_thumb(&mut self) {
        let (w, h) = (self.photo_dims.0 as usize, self.photo_dims.1 as usize);
        if w == 0 || h == 0 || self.photo_at >= 16 {
            return;
        }
        let mut tw = w.min(36);
        let mut th = (h * tw / w).max(1);
        if th > 24 {
            th = 24;
            tw = (w * th / h).max(1);
        }
        for y in 0..th {
            for x in 0..tw {
                let (x0, x1) = (x * w / tw, ((x + 1) * w / tw).max(x * w / tw + 1));
                let (y0, y1) = (y * h / th, ((y + 1) * h / th).max(y * h / th + 1));
                let (mut sum, mut n) = ([0u32; 3], 0u32);
                // Sample at most 8x8 of the box: a thumbnail does not
                // earn a second full pass over a large photograph.
                let sx = ((x1 - x0) / 8).max(1);
                let sy = ((y1 - y0) / 8).max(1);
                let mut yy = y0;
                while yy < y1.min(h) {
                    let mut xx = x0;
                    while xx < x1.min(w) {
                        if let Some((r, g, b)) = self.photo_pixel(xx as u32, yy as u32) {
                            sum[0] += r as u32;
                            sum[1] += g as u32;
                            sum[2] += b as u32;
                            n += 1;
                        }
                        xx += sx;
                    }
                    yy += sy;
                }
                let thumb = &mut photo_thumbs()[self.photo_at];
                for i in 0..3 {
                    thumb[(y * tw + x) * 3 + i] = (sum[i] / n.max(1)) as u8;
                }
            }
        }
        self.thumb_dims[self.photo_at] = (tw as u8, th as u8);
        self.thumb_valid[self.photo_at] = true;
    }

    fn load_photo(&mut self) {
        self.photo = None;
        self.photo_kind = 0;
        self.photo_dims = (0, 0);
        self.photo_ms = 0;
        self.photo_len = 0;
        self.photo_zoom = 0;
        self.photo_pan = (0, 0);
        if self.photo_count == 0 {
            return;
        }
        let entry = self.photo_entries[self.photo_at.min(self.photo_count - 1)];
        let name = entry.name;
        let name_len = entry.name_len;
        let refuse = |me: &mut Self, why: &'static str| {
            me.photo_status = why;
            serial::write(b"photos: refused ");
            serial::write(&name[..name_len]);
            serial::write(b": ");
            serial::write(why.as_bytes());
            serial::write(b"
");
        };
        if entry.size as usize > media::MAX_BMP {
            return refuse(self, "picture over 4 MiB; no streaming yet");
        }
        let started = TICKS.load(Ordering::SeqCst);
        let size = entry.size as usize;
        let buffer = photo_bytes();
        let read = disk(|| storage::read_file(&name[..name_len], &mut buffer[..size]));
        if read != Some(size) {
            return refuse(self, "The disk read failed or came up short.");
        }
        // By the file's own bytes, never its name: a renamed picture
        // opens as what it is, and anything else is refused whole.
        let kind = if buffer[..size].starts_with(&[137, 80, 78, 71]) {
            2
        } else if buffer[..size].starts_with(&[0xff, 0xd8]) {
            3
        } else if buffer[..size].starts_with(b"GIF8") {
            4
        } else if buffer[..size].starts_with(b"BM") {
            1
        } else {
            return refuse(self, "not a BMP, PNG, JPEG or GIF picture, by its own bytes");
        };
        let result = if kind == 1 {
            media::parse_bmp(&buffer[..size]).map(|bmp| {
                self.photo = Some(bmp);
                (bmp.width, bmp.height)
            })
        } else {
            let scratch = unsafe { &mut *ptr::addr_of_mut!(BR_PNG) };
            browser::decode_picture_fit(
                &mut buffer[..size],
                scratch,
                photo_pixels(),
                1600,
                1200,
                1,
            )
            .map(|(w, h, dw, dh)| {
                debug_assert_eq!((w, h), (dw, dh));
                (dw as u32, dh as u32)
            })
        };
        match result {
            Ok(dims) => {
                self.photo_kind = kind;
                self.photo_dims = dims;
                self.photo_len = size;
                self.photo_ms = (TICKS.load(Ordering::SeqCst) - started) * 10;
                if !self.photo_status.starts_with("First") {
                    self.photo_status = "";
                }
                self.make_thumb();
                serial::write(b"photos: ");
                serial::write(&name[..name_len]);
                serial::write(match kind { 1 => b" BMP ".as_slice(), 2 => b" PNG ", 4 => b" GIF ", _ => b" JPEG " });
                serial::num(dims.0 as u64);
                serial::write(b"x");
                serial::num(dims.1 as u64);
                serial::write(b" bytes=");
                serial::num(size as u64);
                serial::write(b" ms=");
                serial::num(self.photo_ms);
                serial::write(b"
");
            }
            Err(why) => {
                self.photo = None;
                refuse(self, why);
            }
        }
    }

    fn step_photo(&mut self, delta: i32) {
        if self.photo_count == 0 {
            return;
        }
        let at = (self.photo_at as i32 + delta).clamp(0, self.photo_count as i32 - 1);
        if at as usize != self.photo_at {
            self.photo_at = at as usize;
            self.photo_status = "";
            self.load_photo();
        }
    }

    fn photos_key(&mut self, key: u8) {
        match key {
            b'n' | b'N' | KEY_PAGE_DOWN => self.step_photo(1),
            b'p' | b'P' | KEY_PAGE_UP => self.step_photo(-1),
            b'f' | b'F' => {
                self.photo_zoom = 0;
                self.photo_pan = (0, 0);
            }
            b'1'..=b'3' => {
                self.photo_zoom = key - b'0';
                self.photo_pan = (0, 0);
            }
            // Arrows move the picture under the window, bounded so
            // it can always be brought back with Fit.
            0x83 => self.photo_pan.0 = (self.photo_pan.0 + 32).min(2048),
            0x84 => self.photo_pan.0 = (self.photo_pan.0 - 32).max(-2048),
            0x81 => self.photo_pan.1 = (self.photo_pan.1 + 32).min(2048),
            0x82 => self.photo_pan.1 = (self.photo_pan.1 - 32).max(-2048),
            _ => {}
        }
    }

    /// Prev, Next, Fit, 100, 200, 400, Refresh -- one list the
    /// drawing and the click both read, so they cannot drift.
    fn photos_bar(w: Window) -> [(i32, i32, i32); 7] {
        let y = w.y + w.h - 88;
        [
            (w.x + 20, y, 88),
            (w.x + 118, y, 88),
            (w.x + 226, y, 88),
            (w.x + 324, y, 82),
            (w.x + 416, y, 82),
            (w.x + 508, y, 82),
            (w.x + w.w - 150, y, 130),
        ]
    }

    fn photos_click(&mut self, x: i32, y: i32) {
        let w = self.windows[PHOTOS];
        for (i, (bx, by, bw)) in Self::photos_bar(w).iter().enumerate() {
            if inside(x, y, *bx, *by, *bw, 38) {
                match i {
                    0 => self.step_photo(-1),
                    1 => self.step_photo(1),
                    6 => self.refresh_photos(),
                    _ => {
                        self.photo_zoom = (i - 2) as u8;
                        self.photo_pan = (0, 0);
                        serial::write(b"photos: zoom=");
                        serial::num(self.photo_zoom as u64);
                        serial::write(b"\n");
                    }
                }
                return;
            }
        }
        let (lx, ly) = (w.x + 20, w.y + 64);
        if inside(x, y, lx, ly, 190, w.h - 164) && y >= ly + 6 {
            let i = ((y - ly - 6) / 28) as usize;
            if i < self.photo_count && i != self.photo_at {
                self.photo_at = i;
                self.photo_status = "";
                self.load_photo();
            }
        }
    }

    fn draw_photos(&self, c: &Canvas, w: Window) {
        let (lx, ly, lh) = (w.x + 20, w.y + 64, w.h - 164);
        c.rounded_rect(lx, ly, 190, lh, 16, Color::hex(0x03030c), 190);
        if self.photo_count == 0 {
            label(
                c,
                self.arabic,
                Style::Small,
                lx + 14,
                ly + 16,
                "No pictures",
                "لا صور",
                MUTED,
            );
        }
        for (i, e) in self.photo_entries[..self.photo_count].iter().enumerate() {
            let y = ly + 6 + i as i32 * 28;
            if i == self.photo_at {
                c.rounded_rect(lx + 6, y, 178, 28, 9, ACCENT, 210);
            }
            // A picture opened this session keeps its real
            // thumbnail here; one not opened yet shows its format,
            // because listing never decodes sixteen files.
            if self.thumb_valid[i] {
                let (tw, th) = self.thumb_dims[i];
                let (ox, oy) = (lx + 10 + (36 - tw as i32) / 2, y + 2 + (24 - th as i32) / 2);
                for ty in 0..th as usize {
                    for tx in 0..tw as usize {
                        let at = (ty * tw as usize + tx) * 3;
                        let px = &photo_thumbs()[i][at..at + 3];
                        c.pixel(ox + tx as i32, oy + ty as i32, Color(px[0], px[1], px[2]));
                    }
                }
            } else {
                c.rounded_rect(lx + 10, y + 3, 36, 22, 6, Color::hex(0x1663b4), 220);
                let name = &e.name[..e.name_len];
                let tag: &[u8] = if has_extension(name, b".PNG") {
                    b"PNG"
                } else if has_extension(name, b".GIF") {
                    b"GIF"
                } else if has_extension(name, b".BMP") {
                    b"BMP"
                } else {
                    b"JPG"
                };
                c.text_bytes(&font::SMALL, lx + 16, y + 7, tag, WHITE);
            }
            c.text_bytes(
                &font::SMALL,
                lx + 52,
                y + 6,
                &e.name[..e.name_len.min(18)],
                if i == self.photo_at {
                    Color::hex(0x041630)
                } else {
                    WHITE
                },
            );
        }
        let (vx, vy, vw, vh) = (w.x + 226, w.y + 64, w.w - 246, w.h - 164);
        c.rounded_rect(vx, vy, vw, vh, 16, Color::hex(0x03030c), 235);
        match self.photo_kind {
            1..=4 => {
                let (pw, ph) = self.photo_dims;
                // Nearest neighbour, named as such: the pixels on
                // screen are the file's own, never smoothed into
                // colours it does not hold.
                let percent = match self.photo_zoom {
                    1 => 100,
                    2 => 200,
                    3 => 400,
                    _ => ((vw * 100 / pw as i32).min(vh * 100 / ph as i32)).max(1),
                };
                let dw = (pw as i32 * percent / 100).max(1);
                let dh = (ph as i32 * percent / 100).max(1);
                let ox = vx + (vw - dw) / 2 + self.photo_pan.0;
                let oy = vy + (vh - dh) / 2 + self.photo_pan.1;
                for sy in oy.max(vy)..(oy + dh).min(vy + vh) {
                    let py = ((sy - oy) as i64 * ph as i64 / dh as i64) as u32;
                    for sx in ox.max(vx)..(ox + dw).min(vx + vw) {
                        let px = ((sx - ox) as i64 * pw as i64 / dw as i64) as u32;
                        if let Some((r, g, b)) = self.photo_pixel(px, py) {
                            c.pixel(sx, sy, Color(r, g, b));
                        }
                    }
                }
                let e = self.photo_entries[self.photo_at];
                let mut b = Buf::new();
                b.s(core::str::from_utf8(&e.name[..e.name_len]).unwrap_or("?"))
                    .s(match self.photo_kind { 1 => "  BMP ", 2 => "  PNG ", 4 => "  GIF (first frame) ", _ => "  JPEG " })
                    .n(pw as u64)
                    .s("x")
                    .n(ph as u64)
                    .s("  ")
                    .n(e.size as u64)
                    .s(" B  ")
                    .n(percent as u64)
                    .s("%  ")
                    .n(self.photo_at as u64 + 1)
                    .s("/")
                    .n(self.photo_count as u64)
                    .s("  ")
                    .n(self.photo_ms)
                    .s(" ms");
                draw_text(
                    c,
                    Style::Small,
                    vx + 4,
                    w.y + w.h - 40,
                    b.as_str(),
                    INK,
                    false,
                );
            }
            _ => {
                label(
                    c,
                    self.arabic,
                    Style::Ui,
                    vx + 24,
                    vy + 28,
                    "Nothing to show here.",
                    "ما في صورة للعرض هون.",
                    MUTED,
                );
                label(
                    c,
                    self.arabic,
                    Style::Small,
                    vx + 24,
                    vy + 60,
                    "BMP, PNG, JPEG or GIF (first frame) in the root, 4 MiB.",
                    "BMP أو PNG أو JPEG أو GIF (أول إطار) بالجذر، لحد 4MiB.",
                    MUTED,
                );
                label(
                    c,
                    self.arabic,
                    Style::Small,
                    vx + 24,
                    vy + 84,
                    "No WebP or progressive JPEG; GIF animation not played.",
                    "ما في WebP ولا JPEG تدريجية، وحركة GIF لسا.",
                    MUTED,
                );
            }
        }
        let bar = Self::photos_bar(w);
        let labels = [
            ("< Prev", "السابق"),
            ("Next >", "التالي"),
            ("Fit", "ملاءمة"),
            ("100%", "100%"),
            ("200%", "200%"),
            ("400%", "400%"),
            ("Refresh", "تحديث"),
        ];
        for (i, ((bx, by, bw), (en, ar))) in bar.iter().zip(labels).enumerate() {
            let active = (2..=5).contains(&i) && self.photo_zoom == (i - 2) as u8;
            self.chip(c, *bx, *by, *bw, en, ar, active);
        }
        if !self.photo_status.is_empty() {
            draw_text(
                c,
                Style::Small,
                w.x + 20,
                w.y + w.h - 40,
                self.photo_status,
                ACCENT,
                false,
            );
        } else if self.photo_kind != 0 {
            label(
                c,
                self.arabic,
                Style::Small,
                w.x + 20,
                w.y + w.h - 40,
                "Arrows pan",
                "الأسهم بتحرّك",
                MUTED,
            );
        }
    }

    // ---- Music ----------------------------------------------------------------

    fn refresh_music(&mut self) {
        let (count, more) = media_root_any(&[b".WAV", b".MP3"], &mut self.music_entries);
        self.music_count = count;
        self.music_at = self.music_at.min(count.saturating_sub(1));
        self.music_status = if count == 0 {
            "No WAV/MP3 in the FLOWDATA root."
        } else if more {
            "First 16 audio files of the FLOWDATA root; folders are not searched."
        } else {
            ""
        };
        serial::write(b"music: WAV/MP3 files in the FLOWDATA root=");
        serial::num(count as u64);
        serial::write(b"\n");
    }

    fn queue_music(&mut self) {
        self.pause_video(b"music");
        if self.music_count == 0 || self.music_pending {
            return;
        }
        let e = self.music_entries[self.music_at.min(self.music_count - 1)];
        self.music_played = None;
        self.music_status = "Playing: the desktop pauses until the sound ends; no Stop yet.";
        self.music_pending = true;
        serial::write(b"music: queued ");
        serial::write(&e.name[..e.name_len]);
        serial::write(b"\n");
    }

    fn play_music(&mut self) {
        if self.music_count == 0 {
            return;
        }
        let e = self.music_entries[self.music_at.min(self.music_count - 1)];
        let (name, name_len) = (e.name, e.name_len);
        // Not under the disk lock: play_file takes it for the read
        // itself, then needs the tick while DMA runs.
        match audio::play_file(&name[..name_len]) {
            Ok(p) => {
                self.music_status = "Played through HD Audio.";
                self.music_played = Some((p.frames, p.rate, p.channels, p.ticks));
                serial::write(b"music: played ");
                serial::write(&name[..name_len]);
                serial::write(b" frames=");
                serial::num(p.frames);
                serial::write(b" rate=");
                serial::num(p.rate as u64);
                serial::write(b" channels=");
                serial::num(p.channels as u64);
                serial::write(b"\n");
            }
            Err(why) => {
                self.music_status = why;
                self.music_played = None;
                serial::write(b"music: refused ");
                serial::write(&name[..name_len]);
                serial::write(b": ");
                serial::write(why.as_bytes());
                serial::write(b"\n");
            }
        }
    }

    fn music_key(&mut self, key: u8) {
        match key {
            0x81 => self.music_at = self.music_at.saturating_sub(1),
            0x82 if self.music_count > 0 => {
                self.music_at = (self.music_at + 1).min(self.music_count - 1)
            }
            10 | b' ' => self.queue_music(),
            _ => {}
        }
    }

    fn music_click(&mut self, x: i32, y: i32) {
        let w = self.windows[MUSIC];
        if inside(x, y, w.x + 20, w.y + w.h - 88, 170, 38) {
            self.queue_music();
            return;
        }
        if inside(x, y, w.x + 202, w.y + w.h - 88, 130, 38) {
            self.refresh_music();
            return;
        }
        let (lx, ly) = (w.x + 20, w.y + 64);
        if inside(x, y, lx, ly, w.w - 40, w.h - 164) && y >= ly + 6 {
            let i = ((y - ly - 6) / 23) as usize;
            if i < self.music_count {
                self.music_at = i;
            }
        }
    }

    fn draw_music(&self, c: &Canvas, w: Window) {
        let (lx, ly, lh) = (w.x + 20, w.y + 64, w.h - 164);
        c.rounded_rect(lx, ly, w.w - 40, lh, 16, Color::hex(0x03030c), 190);
        if self.music_count == 0 {
            label(
                c,
                self.arabic,
                Style::Ui,
                lx + 18,
                ly + 20,
                "No WAV or MP3 files in the FLOWDATA root.",
                "ما في ملفات WAV أو MP3 في جذر FLOWDATA.",
                MUTED,
            );
        }
        for (i, e) in self.music_entries[..self.music_count].iter().enumerate() {
            let y = ly + 6 + i as i32 * 23;
            if y + 23 > ly + lh {
                break;
            }
            if i == self.music_at {
                c.rounded_rect(lx + 6, y, w.w - 52, 23, 8, ACCENT, 210);
            }
            let ink = if i == self.music_at {
                Color::hex(0x041630)
            } else {
                WHITE
            };
            c.triangle(
                (lx + 18, y + 6),
                (lx + 18, y + 18),
                (lx + 28, y + 12),
                ink,
                255,
            );
            c.text_bytes(
                &font::SMALL,
                lx + 40,
                y + 4,
                &e.name[..e.name_len.min(32)],
                ink,
            );
            let mut b = Buf::new();
            b.n(e.size as u64).s(" B");
            draw_text(
                c,
                Style::Small,
                w.x + w.w - 130,
                y + 4,
                b.as_str(),
                if i == self.music_at { ink } else { MUTED },
                false,
            );
        }
        self.chip(c, w.x + 20, w.y + w.h - 88, 170, "Play", "تشغيل", true);
        self.chip(c, w.x + 202, w.y + w.h - 88, 130, "Refresh", "تحديث", false);
        let s = audio::status();
        let mut b = Buf::new();
        if s.ready {
            b.s("HD Audio ready, plays=").n(s.plays);
        } else if s.present {
            b.s("HD Audio found, no usable output");
        } else {
            b.s("no HD Audio controller");
        }
        draw_text(
            c,
            Style::Small,
            w.x + 356,
            w.y + w.h - 78,
            b.as_str(),
            MUTED,
            false,
        );
        label(
            c,
            self.arabic,
            Style::Small,
            w.x + 356,
            w.y + w.h - 58,
            "WAV 256 KiB; bounded MP3 PCM",
            "WAV لحد 256KiB؛ MP3 بذاكرة محدودة",
            MUTED,
        );
        if let Some((frames, rate, channels, ticks)) = self.music_played {
            let mut b = Buf::new();
            b.n(frames)
                .s(" frames at ")
                .n(rate as u64)
                .s(" Hz, ")
                .n(channels as u64)
                .s(" ch, ")
                .n(ticks)
                .s(" ticks");
            draw_text(
                c,
                Style::Small,
                w.x + 20,
                w.y + w.h - 40,
                b.as_str(),
                INK,
                false,
            );
        } else if !self.music_status.is_empty() {
            draw_text(
                c,
                Style::Small,
                w.x + 20,
                w.y + w.h - 40,
                self.music_status,
                ACCENT,
                false,
            );
        } else {
            label(
                c,
                self.arabic,
                Style::Small,
                w.x + 20,
                w.y + w.h - 40,
                "Playing pauses the desktop; there is no Stop yet.",
                "التشغيل بيوقّف سطح المكتب لحد ما يخلص؛ ما في إيقاف بعد.",
                MUTED,
            );
        }
    }

    // ---- Video ----------------------------------------------------------------
    // the author asked for photos, music and video in the original Flow
    // OS agreement; the video viewer was delayed behind other
    // blockers and he called that out (2026-12-17).  This is the
    // built-in window: Motion JPEG in
    // AVI or MP4, decoded frame by frame through the same checked
    // JPEG decoder as Photos, with PCM sound streamed beside the
    // picture through audio.rs's ring. The optional ring-3 FLOWAVC.EXE
    // worker supplies RGB frames and plays AAC for supported AVC MP4.

    fn refresh_video(&mut self) {
        let (count, more) = media_root_any(
            &[b".AVI", b".MP4", b".MOV", b".M4V", b".MKV", b".WEBM"],
            &mut self.video_entries,
        );
        self.video_count = count;
        self.video_at = self.video_at.min(count.saturating_sub(1));
        // The highlighted row is the open file, wherever it sits.
        for i in 0..count {
            let e = self.video_entries[i];
            if self.video_path_len == e.name_len
                && self.video_path[..e.name_len] == e.name[..e.name_len]
            {
                self.video_at = i;
            }
        }
        serial::write(b"video: files in the FLOWDATA root=");
        serial::num(count as u64);
        serial::write(b"\n");
        if self.video_path_len == 0 && count > 0 {
            self.load_video_entry(self.video_at);
        } else if count == 0 && self.video_path_len == 0 {
            self.video_status = "No AVI or MP4 in the FLOWDATA root.";
        } else if more && self.video_status.is_empty() {
            self.video_status = "First 16, root only; Files opens any folder.";
        }
    }

    fn load_video_entry(&mut self, at: usize) {
        if at >= self.video_count {
            return;
        }
        self.video_at = at;
        let e = self.video_entries[at];
        let name = e.name;
        self.open_video_path(&name[..e.name_len]);
    }

    /// Open one file by path, from the list, Files, search or the
    /// Terminal.  The bytes decide the format, never the name.
    pub(super) fn open_video_path(&mut self, path: &[u8]) {
        self.pause_video(b"open");
        self.stop_avc_worker();
        self.video_avc = false;
        self.video_full = false;
        let n = path.len().min(self.video_path.len());
        self.video_path = [0; 96];
        self.video_path[..n].copy_from_slice(&path[..n]);
        self.video_path_len = n;
        self.video_info = None;
        self.video_len = 0;
        self.video_pos_ms = 0;
        self.video_frame = 0;
        self.video_decoded = None;
        self.video_dims = (0, 0);
        self.video_status = "";
        self.video_note_len = 0;
        let path = self.video_path;
        let info = disk(|| storage::path_info(&path[..n]));
        let size = match info {
            None => {
                self.video_status = "That file is not on the data disk.";
                self.set_video_note();
                return;
            }
            Some((true, _)) => {
                self.video_status = "That is a folder, not a video.";
                self.set_video_note();
                return;
            }
            Some((false, size)) => size as usize,
        };
        if size > video::MAX_FILE {
            self.video_status = "Video over 16 MiB; no streaming yet.";
            self.set_video_note();
            serial::write(b"video: refused ");
            serial::write(&path[..n]);
            serial::write(b" bytes=");
            serial::num(size as u64);
            serial::write(b" over 16 MiB\n");
            return;
        }
        let buffer = video_bytes();
        let read = disk(|| storage::read_file(&path[..n], &mut buffer[..size]));
        if read != Some(size) {
            self.video_status = "The disk read failed or came up short.";
            self.set_video_note();
            return;
        }
        let parsed = video::parse(&video_bytes()[..size], video_index());
        self.video_avc = &parsed.codec == b"avc1" && video_index().avc_config.len != 0
            && video_index().avc_simple_timing && parsed.h264_profile == 66
            && parsed.h264_idr != 0 && parsed.width == parsed.h264_width
            && parsed.height == parsed.h264_height && (16..=640).contains(&parsed.width)
            && (16..=480).contains(&parsed.height) && parsed.width % 2 == 0
            && parsed.height % 2 == 0 && parsed.fps_num as u64 <= parsed.fps_den as u64 * 30;
        if self.video_avc {
            self.video_status = "H.264 preview. Play uses the Flow AVC helper.";
        }
        self.video_len = size;
        self.video_info = Some(parsed);
        self.set_video_note();
        serial::write(b"video: opened ");
        serial::write(&path[..n]);
        serial::write(b" kind=");
        serial::num(parsed.kind as u64);
        serial::write(b" codec=");
        serial::write(&parsed.codec);
        serial::write(b" ");
        serial::num(parsed.width as u64);
        serial::write(b"x");
        serial::num(parsed.height as u64);
        serial::write(b" fps=");
        serial::num(parsed.fps_num as u64);
        serial::write(b"/");
        serial::num(parsed.fps_den as u64);
        serial::write(b" frames=");
        serial::num(parsed.frame_count as u64);
        serial::write(b" duration_ms=");
        serial::num(parsed.duration_ms);
        serial::write(b" audio_kind=");
        serial::num(parsed.audio_kind as u64);
        serial::write(b" rate=");
        serial::num(parsed.audio_rate as u64);
        serial::write(b" playable=");
        serial::num((parsed.playable || self.video_avc) as u64);
        if !self.video_avc && !parsed.refusal.is_empty() {
            serial::write(b" refusal=");
            serial::write(parsed.refusal.as_bytes());
        }
        if parsed.h264_nals > 0 {
            serial::write(b" h264_profile=");
            serial::num(parsed.h264_profile as u64);
            serial::write(b" level=");
            serial::num(parsed.h264_level as u64);
            serial::write(b" sps=");
            serial::num(parsed.h264_width as u64);
            serial::write(b"x");
            serial::num(parsed.h264_height as u64);
            serial::write(b" nals=");
            serial::num(parsed.h264_nals as u64);
            serial::write(b" idr=");
            serial::num(parsed.h264_idr as u64);
        }
        serial::write(b"\n");
        if parsed.playable {
            self.decode_video_frame(0);
        }
    }

    /// One Latin technical line naming what the file really is, for
    /// the window and the refusal alike.
    fn set_video_note(&mut self) {
        let mut note = [0u8; 192];
        let mut len = 0usize;
        if self.video_path_len > 0 {
            append_bytes(&mut note, &mut len, &self.video_path[..self.video_path_len]);
            append_bytes(&mut note, &mut len, b"  ");
        }
        match self.video_info {
            None => {
                append_bytes(&mut note, &mut len, self.video_status.as_bytes());
            }
            Some(info) => {
                append_bytes(
                    &mut note,
                    &mut len,
                    match info.kind {
                        1 => b"AVI ".as_slice(),
                        2 => b"MP4 ",
                        _ => b"video ",
                    },
                );
                append_bytes(&mut note, &mut len, &info.codec);
                append_bytes(&mut note, &mut len, b" ");
                append_num(&mut note, &mut len, info.width as u64);
                append_bytes(&mut note, &mut len, b"x");
                append_num(&mut note, &mut len, info.height as u64);
                append_bytes(&mut note, &mut len, b" ");
                append_num(&mut note, &mut len, info.fps_whole() as u64);
                append_bytes(&mut note, &mut len, b"fps ");
                append_num(&mut note, &mut len, info.frame_count as u64);
                append_bytes(&mut note, &mut len, b" frames ");
                append_num(&mut note, &mut len, info.duration_ms / 1000);
                append_bytes(&mut note, &mut len, b"s");
                match info.audio_kind {
                    1 => {
                        append_bytes(&mut note, &mut len, b"  PCM ");
                        append_num(&mut note, &mut len, info.audio_rate as u64);
                        append_bytes(&mut note, &mut len, b"Hz ");
                        append_bytes(
                            &mut note,
                            &mut len,
                            if info.audio_channels == 2 {
                                b"stereo".as_slice()
                            } else {
                                b"mono"
                            },
                        );
                    }
                    2 => {
                        append_bytes(&mut note, &mut len, b"  audio ");
                        append_bytes(&mut note, &mut len, &info.audio_codec);
                        if self.video_avc && video_index().aac.is_some() {
                            append_bytes(&mut note, &mut len, b" AAC preview");
                        } else {
                            append_bytes(&mut note, &mut len, b" unsupported, silent");
                        }
                    }
                    _ => append_bytes(&mut note, &mut len, b"  no audio"),
                }
                if info.h264_nals > 0 {
                    append_bytes(&mut note, &mut len, b"  H.264 profile ");
                    append_num(&mut note, &mut len, info.h264_profile as u64);
                    append_bytes(&mut note, &mut len, b" level ");
                    append_num(&mut note, &mut len, info.h264_level as u64);
                    append_bytes(&mut note, &mut len, b" SPS ");
                    append_num(&mut note, &mut len, info.h264_width as u64);
                    append_bytes(&mut note, &mut len, b"x");
                    append_num(&mut note, &mut len, info.h264_height as u64);
                    append_bytes(&mut note, &mut len, b" ");
                    append_num(&mut note, &mut len, info.h264_nals as u64);
                    append_bytes(&mut note, &mut len, b" NALs");
                }
                if !self.video_avc && !info.playable && !info.refusal.is_empty() {
                    append_bytes(&mut note, &mut len, b"  -- ");
                    append_bytes(&mut note, &mut len, info.refusal.as_bytes());
                }
            }
        }
        self.video_note = note;
        self.video_note_len = len;
    }

    fn decode_video_frame(&mut self, frame: usize) -> bool {
        let Some(info) = self.video_info else { return false };
        if frame >= info.frame_count {
            return false;
        }
        if self.video_decoded == Some(frame) {
            self.video_frame = frame;
            return true;
        }
        let span = video_index().frames[frame];
        let bytes = video_bytes();
        let body = &mut bytes[span.offset as usize..(span.offset + span.len) as usize];
        let decoded = if info.kind == 1 && &info.codec == b"DIB " {
            video::decode_dib24(body, video_pixels(), info.width, info.height)
        } else {
            let scratch = unsafe { &mut *ptr::addr_of_mut!(BR_PNG) };
            browser::decode_picture_fit(body, scratch, video_pixels(), 640, 480, 1)
        };
        match decoded {
            Ok((w, h, dw, dh)) => {
                debug_assert_eq!((w, h), (dw, dh));
                self.video_dims = (dw as u32, dh as u32);
                self.video_frame = frame;
                self.video_decoded = Some(frame);
                true
            }
            Err(why) => {
                self.video_playing = false;
                self.video_audio_on = false;
                audio::stream_stop();
                self.video_status = why;
                serial::write(b"video: frame ");
                serial::num(frame as u64);
                serial::write(b" refused: ");
                serial::write(why.as_bytes());
                serial::write(b"\n");
                false
            }
        }
    }

    fn video_position_ms(&self) -> u64 {
        let Some(info) = self.video_info else { return 0 };
        if self.video_avc { return self.video_pos_ms.min(info.duration_ms); }
        if self.video_playing {
            // Sound is the master clock when it is on: the picture
            // follows the frame actually sounding, so the two
            // cannot drift apart however fast the machine runs.
            if self.video_audio_on && info.audio_rate > 0 {
                if let Some(frame) = audio::stream_position() {
                    return (frame * 1000 / info.audio_rate as u64).min(info.duration_ms);
                }
            }
            let elapsed = TICKS
                .load(Ordering::SeqCst)
                .saturating_sub(self.video_anchor_tick)
                * 10;
            (self.video_anchor_ms + elapsed).min(info.duration_ms)
        } else {
            self.video_pos_ms.min(info.duration_ms)
        }
    }

    fn start_video_audio(&mut self) {
        self.video_audio_on = false;
        let Some(info) = self.video_info else { return };
        if info.audio_kind != 1 {
            return;
        }
        let start_frame = self.video_pos_ms * info.audio_rate as u64 / 1000;
        let mut fill = |segment: &mut [u8], frame: u64| {
            fill_video_audio(&info, segment, frame);
        };
        match audio::stream_start(info.audio_rate, start_frame, &mut fill) {
            Ok(()) => {
                self.video_audio_on = true;
                serial::write(b"video: audio on frame=");
                serial::num(start_frame);
                serial::write(b" rate=");
                serial::num(info.audio_rate as u64);
                serial::write(b"\n");
            }
            Err(why) => {
                self.video_status = why;
                serial::write(b"video: audio refused: ");
                serial::write(why.as_bytes());
                serial::write(b"\n");
            }
        }
    }

    fn pause_video(&mut self, why: &[u8]) {
        if self.video_avc {
            locked(|| super::native_video::play(false));
            self.video_playing = false;
            return;
        }
        if !self.video_playing {
            if self.video_audio_on {
                audio::stream_stop();
                self.video_audio_on = false;
            }
            return;
        }
        self.video_pos_ms = self.video_position_ms();
        self.video_playing = false;
        self.video_audio_on = false;
        audio::stream_stop();
        serial::write(b"video: paused ");
        serial::write(why);
        serial::write(b" pos_ms=");
        serial::num(self.video_pos_ms);
        serial::write(b" frame=");
        serial::num(self.video_frame as u64);
        serial::write(b"\n");
    }

    fn toggle_video(&mut self) {
        let Some(info) = self.video_info else { return };
        if self.video_avc {
            if self.video_worker {
                self.video_playing = !self.video_playing;
                if self.video_playing {
                    self.video_worker_tick = TICKS.load(Ordering::SeqCst);
                }
                locked(|| super::native_video::play(self.video_playing));
            } else {
                self.finish_exe_if_done(); // drain prior slot's notices
                self.video_pos_ms = 0;
                self.video_frame = 0;
                self.video_decoded = None;
                let path = self.video_path;
                match procs::run_video(&path[..self.video_path_len], info) {
                    Ok(()) => {
                        self.video_worker = true;
                        self.video_playing = true;
                        self.video_status = "Starting the Flow AVC helper...";
                        self.video_worker_tick = TICKS.load(Ordering::SeqCst);
                        serial::write(b"video: started native AVC worker\n");
                    }
                    Err(_) => self.video_status = "Could not start FLOWAVC.EXE from FLOWDATA (file or slot unavailable).",
                }
            }
            return;
        }
        if !info.playable {
            self.video_status = info.refusal;
            return;
        }
        if self.video_playing {
            self.pause_video(b"toggle");
            return;
        }
        if self.video_pos_ms >= info.duration_ms {
            self.video_pos_ms = 0;
            self.decode_video_frame(0);
        }
        self.video_playing = true;
        self.video_anchor_ms = self.video_pos_ms;
        self.video_anchor_tick = TICKS.load(Ordering::SeqCst);
        self.video_status = "";
        self.start_video_audio();
        serial::write(b"video: playing pos_ms=");
        serial::num(self.video_pos_ms);
        serial::write(b" frame=");
        serial::num(self.video_frame as u64);
        serial::write(b"\n");
    }

    fn seek_video_ms(&mut self, target: u64) {
        let Some(info) = self.video_info else { return };
        if !info.playable {
            return;
        }
        let was_playing = self.video_playing;
        if was_playing {
            audio::stream_stop();
            self.video_audio_on = false;
        }
        self.video_pos_ms = target.min(info.duration_ms);
        let frame = info.frame_at(self.video_pos_ms);
        self.decode_video_frame(frame);
        if was_playing && self.video_playing {
            self.video_anchor_ms = self.video_pos_ms;
            self.video_anchor_tick = TICKS.load(Ordering::SeqCst);
            self.start_video_audio();
        }
        serial::write(b"video: seek pos_ms=");
        serial::num(self.video_pos_ms);
        serial::write(b" frame=");
        serial::num(self.video_frame as u64);
        serial::write(b"\n");
    }

    fn seek_video_delta(&mut self, delta_ms: i64) {
        let pos = self.video_position_ms() as i64;
        self.seek_video_ms((pos + delta_ms).max(0) as u64);
    }

    /// Advance the film on the desktop clock.  True when the screen
    /// must repaint: a new frame, the progress bar moving, or the
    /// end.  A hidden, minimised or other-desktop player pauses --
    /// sound never plays from a window nobody can see.
    fn stop_avc_worker(&mut self) {
        if !self.video_worker { return; }
        let owner = locked(super::native_video::detach);
        if let Some(slot) = owner.and_then(procs::pe_slot) { procs::end_pe(slot); }
        self.video_worker = false;
        self.video_playing = false;
    }

    fn update_avc_worker(&mut self) -> bool {
        if !self.video_worker { return false; }
        let win = self.windows[VIDEO];
        if !win.open && !win.minimized {
            self.stop_avc_worker();
            self.video_full = false;
            return true;
        }
        if self.video_playing && (win.minimized || win.desktop != self.vdesk_current) {
            self.pause_video(b"hidden");
            self.video_full = false;
            return true;
        }
        let Some(info) = self.video_info else { self.stop_avc_worker(); return true; };
        let Some(state) = locked(|| super::native_video::snapshot(video_pixels())) else {
            self.stop_avc_worker(); return true;
        };
        let now = TICKS.load(Ordering::SeqCst);
        let updated = state.frame.is_some();
        if let Some(frame) = state.frame {
            self.video_dims = (info.width, info.height);
            self.video_frame = frame;
            self.video_decoded = Some(frame);
            self.video_pos_ms = frame as u64 * 1000 * info.fps_den as u64 / info.fps_num as u64;
            self.video_worker_tick = now;
            if frame == 0 { serial::write(b"video: displaying native AVC frame 0\n"); }
        }
        if state.result != 0 || (self.video_playing && now.saturating_sub(self.video_worker_tick) > 1000) {
            self.stop_avc_worker();
            if state.result == 1 {
                self.video_pos_ms = info.duration_ms;
                self.video_status = "Ended. Play starts it again.";
                serial::write(b"video: native AVC ended\n");
            } else {
                self.video_status = "H.264 playback stopped. Use the matching FLOWAVC.EXE and a supported clip.";
                serial::write(b"video: native AVC worker failed or timed out\n");
            }
            return true;
        }
        if state.silent {
            self.video_status = "Audio unavailable. Playing the picture only.";
        } else if self.video_decoded.is_some() {
            self.video_status = "H.264 preview. Seeking is not available.";
        }
        updated
    }

    fn update_video(&mut self) -> bool {
        if self.video_avc { return self.update_avc_worker(); }
        if !self.video_playing {
            return false;
        }
        let win = self.windows[VIDEO];
        if !win.open || win.minimized || win.desktop != self.vdesk_current {
            self.pause_video(b"hidden");
            self.video_full = false;
            return true;
        }
        let Some(info) = self.video_info else {
            self.video_playing = false;
            return true;
        };
        let pos = self.video_position_ms();
        if pos >= info.duration_ms {
            self.video_pos_ms = info.duration_ms;
            let last = info.frame_count - 1;
            if self.video_frame != last {
                self.decode_video_frame(last);
            }
            self.video_playing = false;
            self.video_audio_on = false;
            audio::stream_stop();
            self.video_status = "Ended. Play starts it again.";
            serial::write(b"video: ended frames=");
            serial::num(info.frame_count as u64);
            serial::write(b"\n");
            return true;
        }
        let mut dirty = false;
        let frame = info.frame_at(pos);
        if frame != self.video_frame {
            dirty = self.decode_video_frame(frame);
            if !self.video_playing {
                return true; // a damaged frame paused it, named
            }
        }
        if pos / 100 != self.video_last_drawn_ms / 100 {
            self.video_last_drawn_ms = pos;
            dirty = true;
        }
        if self.video_audio_on {
            // Sound is the master clock, so all that is left is
            // keeping the ring fed ahead of it.
            let mut fill = |segment: &mut [u8], at: u64| {
                fill_video_audio(&info, segment, at);
            };
            let _ = audio::stream_refill(&mut fill);
        }
        dirty
    }

    fn video_key(&mut self, key: u8) {
        match key {
            b' ' | b'k' | b'K' | 10 => self.toggle_video(),
            0x83 | b'j' | b'J' => self.seek_video_delta(-5_000),
            0x84 | b'l' | b'L' => self.seek_video_delta(5_000),
            KEY_PAGE_DOWN => self.seek_video_delta(10_000),
            KEY_PAGE_UP => self.seek_video_delta(-10_000),
            b'f' | b'F' => {
                self.video_full = !self.video_full;
                serial::write(if self.video_full {
                    b"video: fullscreen on\n".as_slice()
                } else {
                    b"video: fullscreen off\n"
                });
            }
            0x85 => self.seek_video_ms(0),
            0x86 => {
                if let Some(info) = self.video_info {
                    self.seek_video_ms(info.duration_ms.saturating_sub(1));
                }
            }
            b'n' | b'N' => {
                if self.video_at + 1 < self.video_count {
                    self.load_video_entry(self.video_at + 1);
                }
            }
            b'p' | b'P' => {
                if self.video_at > 0 {
                    self.load_video_entry(self.video_at - 1);
                }
            }
            b'r' | b'R' => self.refresh_video(),
            _ => {}
        }
    }

    /// Progress bar and control row, one geometry for window and
    /// fullscreen so the drawn button is the clicked button.
    fn video_controls(rect: (i32, i32, i32, i32)) -> ((i32, i32, i32, i32), [(i32, i32, i32); 5]) {
        let (x, y, w, h) = rect;
        let progress = (x + 24, y + h - 132, w - 48, 18);
        let labels_w = 5 * 118 + 4 * 10;
        let bx = x + (w - labels_w) / 2;
        let by = y + h - 96;
        let mut buttons = [(0, 0, 0); 5];
        for i in 0..5 {
            buttons[i] = (bx + i as i32 * 128, by, 118);
        }
        (progress, buttons)
    }

    fn video_click(&mut self, x: i32, y: i32, full: bool) {
        let rect = if full {
            (0, 0, self.width, self.height)
        } else {
            let w = self.windows[VIDEO];
            (w.x, w.y, w.w, w.h)
        };
        let (progress, buttons) = Self::video_controls(rect);
        if inside(x, y, progress.0, progress.1 - 6, progress.2, progress.3 + 12) {
            if let Some(info) = self.video_info {
                if info.playable && progress.2 > 0 {
                    let at = (x - progress.0).clamp(0, progress.2) as u64;
                    self.seek_video_ms(info.duration_ms * at / progress.2 as u64);
                }
            }
            return;
        }
        for (i, (bx, by, bw)) in buttons.iter().enumerate() {
            if inside(x, y, *bx, *by, *bw, 38) {
                match i {
                    0 => self.seek_video_delta(-10_000),
                    1 => self.toggle_video(),
                    2 => self.seek_video_delta(10_000),
                    3 => {
                        self.video_full = !self.video_full;
                        serial::write(if self.video_full {
                            b"video: fullscreen on\n".as_slice()
                        } else {
                            b"video: fullscreen off\n"
                        });
                    }
                    _ => self.refresh_video(),
                }
                return;
            }
        }
        if !full {
            let w = self.windows[VIDEO];
            let (lx, ly) = (w.x + 20, w.y + 64);
            if inside(x, y, lx, ly, 190, w.h - 214) && y >= ly + 6 {
                let i = ((y - ly - 6) / 28) as usize;
                if i < self.video_count && i != self.video_at {
                    self.load_video_entry(i);
                }
                return;
            }
        }
        // The picture itself is the play/pause button, as people
        // expect from a video player.
        let stage = Self::video_stage(rect, full);
        if inside(x, y, stage.0, stage.1, stage.2, stage.3) {
            self.toggle_video();
        }
    }

    fn video_stage(rect: (i32, i32, i32, i32), full: bool) -> (i32, i32, i32, i32) {
        let (x, y, w, h) = rect;
        if full {
            (0, 0, w, h - 150)
        } else {
            (x + 226, y + 64, w - 246, h - 214)
        }
    }

    fn draw_video(&self, c: &Canvas, rect: (i32, i32, i32, i32), full: bool) {
        let (x, y, w, h) = rect;
        if full {
            c.rect_alpha(0, 0, w, h, Color::hex(0x020814), 255);
        }
        if !full {
            // The root list, like Photos and Music.
            let (lx, ly, lh) = (x + 20, y + 64, h - 214);
            c.rounded_rect(lx, ly, 190, lh, 16, Color::hex(0x03030c), 190);
            if self.video_count == 0 {
                label(
                    c,
                    self.arabic,
                    Style::Small,
                    lx + 14,
                    ly + 16,
                    "No videos",
                    "لا فيديوهات",
                    MUTED,
                );
            }
            for (i, e) in self.video_entries[..self.video_count].iter().enumerate() {
                let row_y = ly + 6 + i as i32 * 28;
                if row_y + 28 > ly + lh {
                    break;
                }
                let current = self.video_path_len == e.name_len
                    && self.video_path[..e.name_len] == e.name[..e.name_len];
                if current {
                    c.rounded_rect(lx + 6, row_y, 178, 28, 9, ACCENT, 210);
                }
                let name = &e.name[..e.name_len];
                let tag: &[u8] = if has_extension(name, b".AVI") {
                    b"AVI"
                } else if has_extension(name, b".MP4") {
                    b"MP4"
                } else if has_extension(name, b".MOV") {
                    b"MOV"
                } else if has_extension(name, b".MKV") {
                    b"MKV"
                } else {
                    b"VID"
                };
                c.rounded_rect(lx + 10, row_y + 3, 36, 22, 6, Color::hex(0x1663b4), 220);
                c.text_bytes(&font::SMALL, lx + 16, row_y + 7, tag, WHITE);
                c.text_bytes(
                    &font::SMALL,
                    lx + 52,
                    row_y + 6,
                    &e.name[..e.name_len.min(18)],
                    if current { Color::hex(0x041630) } else { WHITE },
                );
            }
        }
        let (vx, vy, vw, vh) = Self::video_stage(rect, full);
        c.rounded_rect(vx, vy, vw, vh, if full { 0 } else { 16 }, Color::hex(0x03030c), 235);
        let info = self.video_info;
        match (info, self.video_decoded) {
            (Some(info), Some(_)) if (info.playable || self.video_avc) && self.video_dims.0 > 0 => {
                let (pw, ph) = self.video_dims;
                let percent = ((vw * 100 / pw as i32).min(vh * 100 / ph as i32)).max(1);
                let dw = (pw as i32 * percent / 100).max(1);
                let dh = (ph as i32 * percent / 100).max(1);
                let ox = vx + (vw - dw) / 2;
                let oy = vy + (vh - dh) / 2;
                let pixels = video_pixels();
                for sy in oy.max(vy)..(oy + dh).min(vy + vh) {
                    let py = ((sy - oy) as i64 * ph as i64 / dh as i64) as usize;
                    for sx in ox.max(vx)..(ox + dw).min(vx + vw) {
                        let px = ((sx - ox) as i64 * pw as i64 / dw as i64) as usize;
                        let at = (py * pw as usize + px) * 3;
                        c.pixel(
                            sx,
                            sy,
                            Color(pixels[at], pixels[at + 1], pixels[at + 2]),
                        );
                    }
                }
                if !self.video_playing {
                    // A paused film says so on the picture itself.
                    let (cx, cy) = (vx + vw / 2, vy + vh / 2);
                    c.circle(cx, cy, 34, Color::hex(0x04102a), 170);
                    c.ring(cx, cy, 34, 2, WHITE, 200);
                    c.triangle((cx - 10, cy - 16), (cx - 10, cy + 16), (cx + 18, cy), WHITE, 255);
                }
            }
            _ => {
                label(
                    c,
                    self.arabic,
                    Style::Ui,
                    vx + 24,
                    vy + 28,
                    "Nothing playing here.",
                    "ما في شي عم يشتغل هون.",
                    MUTED,
                );
                label(
                    c,
                    self.arabic,
                    Style::Small,
                    vx + 24,
                    vy + 60,
                    "Motion JPEG AVI/MP4 and raw DIB AVI, up to 640x480 and 30 fps.",
                    "بيشتغل Motion JPEG وAVI DIB، لحد 640x480 و30 إطار.",
                    MUTED,
                );
                label(
                    c,
                    self.arabic,
                    Style::Small,
                    vx + 24,
                    vy + 84,
                    "Baseline H.264 MP4 uses the Flow AVC helper.",
                    "يمكن تشغيل H.264 Baseline بمساعد Flow AVC.",
                    MUTED,
                );
                if self.video_note_len > 0 {
                    let note =
                        core::str::from_utf8(&self.video_note[..self.video_note_len])
                            .unwrap_or("");
                    // Two plain lines; the note is Latin technical
                    // text, like the other disk statuses.
                    let split = note.len().min(86);
                    draw_text(c, Style::Small, vx + 24, vy + 120, &note[..split], ACCENT, false);
                    if note.len() > split {
                        draw_text(
                            c,
                            Style::Small,
                            vx + 24,
                            vy + 142,
                            &note[split..note.len().min(split + 86)],
                            ACCENT,
                            false,
                        );
                    }
                }
            }
        }
        // Progress: orange, because the author's rule is orange for
        // confirm and loading/progress only, and this is progress.
        let (progress, buttons) = Self::video_controls(rect);
        let (px, py, pw, _ph) = progress;
        c.rounded_rect(px, py + 5, pw, 8, 4, WHITE, 36);
        let (pos, duration) = match info {
            Some(info) => (self.video_position_ms(), info.duration_ms.max(1)),
            None => (0, 1),
        };
        let filled = (pw as u64 * pos / duration) as i32;
        if filled > 0 {
            c.rounded_rect(px, py + 5, filled.max(8), 8, 4, PROGRESS, 255);
        }
        c.circle(px + filled.clamp(0, pw), py + 9, 8, WHITE, 255);
        c.circle(px + filled.clamp(0, pw), py + 9, 5, PROGRESS, 255);
        let mut time = Buf::new();
        write_mmss(&mut time, pos);
        time.s(" / ");
        write_mmss(&mut time, duration);
        draw_text(c, Style::SmallBold, px, py - 24, time.as_str(), INK, false);
        if let Some(info) = info {
            let mut frame_line = Buf::new();
            frame_line
                .s("frame ")
                .n(self.video_frame as u64 + 1)
                .s("/")
                .n(info.frame_count as u64);
            let tw = text_width(Style::Small, frame_line.as_str(), false);
            draw_text(
                c,
                Style::Small,
                px + pw - tw,
                py - 24,
                frame_line.as_str(),
                MUTED,
                false,
            );
        }
        let labels = [
            ("-10s", "-10s"),
            if self.video_playing {
                ("Pause", "إيقاف")
            } else {
                ("Play", "تشغيل")
            },
            ("+10s", "+10s"),
            if full {
                ("Exit full", "خروج")
            } else {
                ("Fullscreen", "ملء الشاشة")
            },
            ("Refresh", "تحديث"),
        ];
        for (i, ((bx, by, bw), (en, ar))) in buttons.iter().zip(labels).enumerate() {
            if self.video_avc && matches!(i, 0 | 2) { continue; }
            self.chip(c, *bx, *by, *bw, en, ar, i == 1);
        }
        if full {
            if self.video_note_len > 0 {
                let note =
                    core::str::from_utf8(&self.video_note[..self.video_note_len]).unwrap_or("");
                draw_text(c, Style::Small, 24, 18, note, INK, false);
            }
        } else {
            if self.video_note_len > 0 {
                let note =
                    core::str::from_utf8(&self.video_note[..self.video_note_len]).unwrap_or("");
                draw_text(c, Style::Small, x + 20, y + h - 40, note, INK, false);
            }
            if !self.video_status.is_empty() {
                draw_text(
                    c,
                    Style::Small,
                    x + 20,
                    y + h - 20,
                    self.video_status,
                    ACCENT,
                    false,
                );
            } else {
                label(
                    c,
                    self.arabic,
                    Style::Small,
                    x + 20,
                    y + h - 20,
                    "Space play/pause, arrows seek 5s, F fullscreen",
                    "مسافة تشغيل/إيقاف، الأسهم تقديم 5 ثواني، F ملء الشاشة",
                    MUTED,
                );
            }
        }
    }

    // ---- Calendar -------------------------------------------------------------

    fn cal_event_at(&self, year: u16, month: u8, day: u8) -> Option<usize> {
        self.cal_events[..self.cal_count]
            .iter()
            .position(|e| (e.year, e.month, e.day) == (year, month, day))
    }

    fn cal_sync_input(&mut self) {
        self.cal_input = [0; media::MAX_EVENT_TEXT];
        self.cal_input_len = 0;
        if let Some(i) = self.cal_event_at(self.cal_year, self.cal_month, self.cal_day) {
            let e = self.cal_events[i];
            self.cal_input[..e.len].copy_from_slice(&e.text[..e.len]);
            self.cal_input_len = e.len;
        }
    }

    fn open_calendar(&mut self) {
        if self.cal_year == 0 {
            match rtc::now().filter(|t| media::valid_date(t.year, t.month, t.day)) {
                Some(t) => (self.cal_year, self.cal_month, self.cal_day) = (t.year, t.month, t.day),
                None => {
                    // No clock, or a clock naming a day that does
                    // not exist: a real month, and the reason said.
                    (self.cal_year, self.cal_month, self.cal_day) = (2026, 1, 1);
                    self.cal_status = "No valid RTC date; showing 2026-01.";
                }
            }
        }
        self.cal_count = 0;
        self.cal_blocked = false;
        match disk(|| storage::path_info(b"FLOWCAL.TXT")) {
            None => {}
            Some((true, _)) => {
                self.cal_blocked = true;
                self.cal_status = "FLOWCAL.TXT is a folder; left untouched";
            }
            Some((false, size)) if size as usize > media::MAX_EVENTS_FILE => {
                self.cal_blocked = true;
                self.cal_status = "FLOWCAL.TXT is over 4096 bytes; left untouched";
            }
            Some((false, size)) => {
                let mut bytes = [0u8; media::MAX_EVENTS_FILE];
                let read = disk(|| storage::read_file(b"FLOWCAL.TXT", &mut bytes[..size as usize]));
                if read != Some(size as usize) {
                    self.cal_blocked = true;
                    self.cal_status = "FLOWCAL.TXT could not be read whole; left untouched";
                } else {
                    match media::parse_events(&bytes[..size as usize], &mut self.cal_events) {
                        Ok(n) => self.cal_count = n,
                        Err(why) => {
                            self.cal_blocked = true;
                            self.cal_status = why;
                        }
                    }
                }
            }
        }
        self.cal_day = self
            .cal_day
            .clamp(1, media::days_in_month(self.cal_year, self.cal_month));
        self.cal_sync_input();
        serial::write(b"calendar: ");
        serial::num(self.cal_year as u64);
        serial::write(b"-");
        serial::num(self.cal_month as u64);
        serial::write(b" day=");
        serial::num(self.cal_day as u64);
        serial::write(b" events=");
        serial::num(self.cal_count as u64);
        serial::write(if self.cal_blocked {
            b" blocked\n"
        } else {
            b"\n"
        });
    }

    fn cal_go(&mut self, year: u16, month: u8, day: u8) {
        self.cal_year = year;
        self.cal_month = month;
        self.cal_day = day.clamp(1, media::days_in_month(year, month));
        if !self.cal_blocked {
            self.cal_status = "";
        }
        self.cal_sync_input();
        serial::write(b"calendar: ");
        serial::num(year as u64);
        serial::write(b"-");
        serial::num(month as u64);
        serial::write(b" day=");
        serial::num(self.cal_day as u64);
        serial::write(b"\n");
    }

    /// Write the whole events file through the guarded writer and
    /// only then believe it: a failed write changes nothing here.
    fn cal_store(&mut self, events: [media::Event; media::MAX_EVENTS], count: usize) -> bool {
        let mut bytes = [0u8; media::MAX_EVENTS_FILE];
        let n = media::write_events(&events[..count], &mut bytes);
        match disk(|| storage::write_file(b"FLOWCAL.TXT", &bytes[..n])) {
            Ok(()) => {
                self.cal_events = events;
                self.cal_count = count;
                self.cal_events[..count].sort_unstable_by_key(|e| (e.year, e.month, e.day));
                true
            }
            Err(why) => {
                self.cal_status = why;
                false
            }
        }
    }

    fn cal_save(&mut self) {
        if self.cal_blocked {
            return; // the refusal is already on screen
        }
        let text = self.cal_input[..self.cal_input_len].trim_ascii();
        if text.is_empty() {
            self.cal_status = "Type the event first, or Delete the day's event.";
            return;
        }
        if !media::event_text_ok(text) {
            self.cal_status = "Event text Flow cannot draw; nothing written.";
            return;
        }
        let mut events = self.cal_events;
        let mut count = self.cal_count;
        let mut event = media::Event {
            year: self.cal_year,
            month: self.cal_month,
            day: self.cal_day,
            text: [0; media::MAX_EVENT_TEXT],
            len: text.len(),
        };
        event.text[..text.len()].copy_from_slice(text);
        match self.cal_event_at(self.cal_year, self.cal_month, self.cal_day) {
            Some(i) => events[i] = event,
            None if count >= media::MAX_EVENTS => {
                self.cal_status = "32 events already; delete one first.";
                return;
            }
            None => {
                events[count] = event;
                count += 1;
            }
        }
        if self.cal_store(events, count) {
            self.cal_status = "Saved in FLOWCAL.TXT on FLOWDATA.";
            self.cal_sync_input();
            serial::write(b"calendar: saved ");
            serial::num(self.cal_year as u64);
            serial::write(b"-");
            serial::num(self.cal_month as u64);
            serial::write(b"-");
            serial::num(self.cal_day as u64);
            serial::write(b" events=");
            serial::num(self.cal_count as u64);
            serial::write(b"\n");
        }
    }

    fn cal_delete(&mut self) {
        if self.cal_blocked {
            return;
        }
        let Some(i) = self.cal_event_at(self.cal_year, self.cal_month, self.cal_day) else {
            self.cal_status = "No event on this day.";
            return;
        };
        let mut events = self.cal_events;
        events.copy_within(i + 1..self.cal_count, i);
        if self.cal_store(events, self.cal_count - 1) {
            self.cal_status = "Event deleted and FLOWCAL.TXT rewritten.";
            self.cal_sync_input();
            serial::write(b"calendar: deleted an event, events=");
            serial::num(self.cal_count as u64);
            serial::write(b"\n");
        }
    }

    fn calendar_key(&mut self, key: u8) {
        match key {
            10 => self.cal_save(),
            KEY_PAGE_UP | KEY_PAGE_DOWN => {
                let (y, m) = media::shift_month(
                    self.cal_year,
                    self.cal_month,
                    if key == KEY_PAGE_UP { -1 } else { 1 },
                );
                self.cal_go(y, m, self.cal_day);
            }
            0x81..=0x84 => {
                // Arrows walk the grid, over month ends included.
                let delta = match key {
                    0x81 => -7,
                    0x82 => 7,
                    0x83 => -1,
                    _ => 1,
                };
                let mut day = self.cal_day as i32 + delta;
                let (mut y, mut m) = (self.cal_year, self.cal_month);
                if day < 1 {
                    let (py, pm) = media::shift_month(y, m, -1);
                    if (py, pm) != (y, m) {
                        day += media::days_in_month(py, pm) as i32;
                        (y, m) = (py, pm);
                    }
                } else if day > media::days_in_month(y, m) as i32 {
                    let (ny, nm) = media::shift_month(y, m, 1);
                    if (ny, nm) != (y, m) {
                        day -= media::days_in_month(y, m) as i32;
                        (y, m) = (ny, nm);
                    }
                }
                self.cal_go(y, m, day.clamp(1, 31) as u8);
            }
            8 if self.cal_input_len > 0 => {
                self.cal_input_len =
                    prev_boundary(&self.cal_input[..self.cal_input_len], self.cal_input_len);
            }
            0x20..=0x7e => {
                // The editor's rule: the keyboard layout decides,
                // so an Arabic layout types an Arabic event and the
                // interface language is left alone.
                let (bytes, n) = typed_key(self.kb_arabic, key);
                if self.cal_input_len + n <= self.cal_input.len()
                    && core::str::from_utf8(&bytes[..n])
                        .is_ok_and(|s| s.chars().all(media::event_char_ok))
                {
                    self.cal_input[self.cal_input_len..self.cal_input_len + n]
                        .copy_from_slice(&bytes[..n]);
                    self.cal_input_len += n;
                }
            }
            _ => {}
        }
    }

    /// The grid both the drawing and the click read.
    fn cal_grid(w: Window) -> (i32, i32, i32, i32) {
        (w.x + 24, w.y + 140, (w.w - 48) / 7, 54)
    }

    fn calendar_click(&mut self, x: i32, y: i32) {
        let w = self.windows[CALENDAR];
        if inside(x, y, w.x + 24, w.y + 60, 52, 38) {
            let (yy, m) = media::shift_month(self.cal_year, self.cal_month, -1);
            self.cal_go(yy, m, self.cal_day);
            return;
        }
        if inside(x, y, w.x + w.w - 76, w.y + 60, 52, 38) {
            let (yy, m) = media::shift_month(self.cal_year, self.cal_month, 1);
            self.cal_go(yy, m, self.cal_day);
            return;
        }
        if inside(x, y, w.x + w.w - 196, w.y + 60, 108, 38) {
            if let Some(t) = rtc::now().filter(|t| media::valid_date(t.year, t.month, t.day)) {
                self.cal_go(t.year, t.month, t.day);
            } else {
                self.cal_status = "No valid RTC date.";
            }
            return;
        }
        if inside(x, y, w.x + 476, w.y + w.h - 120, 110, 38) {
            self.cal_save();
            return;
        }
        if inside(x, y, w.x + w.w - 182, w.y + w.h - 120, 158, 38) {
            self.cal_delete();
            return;
        }
        let (gx, gy, cw, ch) = Self::cal_grid(w);
        if inside(x, y, gx, gy, cw * 7, ch * 6) {
            let cell = ((y - gy) / ch) * 7 + (x - gx) / cw;
            let first = media::weekday(self.cal_year, self.cal_month, 1).unwrap_or(0) as i32;
            let day = cell - first + 1;
            if day >= 1 && day <= media::days_in_month(self.cal_year, self.cal_month) as i32 {
                self.cal_go(self.cal_year, self.cal_month, day as u8);
            }
        }
    }

    /// Event text in its own direction, clipped at a character
    /// boundary for display only; the file keeps every byte.
    fn draw_event_text(&self, c: &Canvas, x: i32, y: i32, width: i32, bytes: &[u8], ink: Color) {
        let text = core::str::from_utf8(bytes).unwrap_or("");
        let rtl = text.chars().any(|ch| !ch.is_ascii());
        let mut shown = text;
        while !shown.is_empty() && text_width(Style::Small, shown, rtl) > width {
            shown = &shown[..prev_boundary(shown.as_bytes(), shown.len())];
        }
        let tw = text_width(Style::Small, shown, rtl);
        draw_text(
            c,
            Style::Small,
            if rtl { x + width - tw } else { x },
            y,
            shown,
            ink,
            rtl,
        );
    }

    fn draw_calendar(&self, c: &Canvas, w: Window) {
        self.chip(c, w.x + 24, w.y + 60, 52, "<", "<", false);
        self.chip(c, w.x + w.w - 196, w.y + 60, 108, "Today", "اليوم", false);
        self.chip(c, w.x + w.w - 76, w.y + 60, 52, ">", ">", false);
        let (en, ar) = MONTHS[(self.cal_month.clamp(1, 12) - 1) as usize];
        let mut title = Buf::new();
        title
            .s(if self.arabic { ar } else { en })
            .s("  ")
            .n(self.cal_year as u64);
        let tw = text_width(Style::Title, title.as_str(), self.arabic);
        draw_text(
            c,
            Style::Title,
            w.x + (w.w - tw) / 2,
            w.y + 62,
            title.as_str(),
            WHITE,
            self.arabic,
        );
        let (gx, gy, cw, ch) = Self::cal_grid(w);
        for (i, (en, ar)) in WEEKDAYS.iter().enumerate() {
            let tw = label_width(self.arabic, Style::SmallBold, en, ar);
            label(
                c,
                self.arabic,
                Style::SmallBold,
                gx + i as i32 * cw + (cw - tw) / 2,
                gy - 26,
                en,
                ar,
                MUTED,
            );
        }
        let today = rtc::now().filter(|t| media::valid_date(t.year, t.month, t.day));
        let first = media::weekday(self.cal_year, self.cal_month, 1).unwrap_or(0) as i32;
        let days = media::days_in_month(self.cal_year, self.cal_month);
        for day in 1..=days {
            let cell = first + day as i32 - 1;
            let (x, y) = (gx + (cell % 7) * cw, gy + (cell / 7) * ch);
            let is_today = today
                .is_some_and(|t| (t.year, t.month, t.day) == (self.cal_year, self.cal_month, day));
            c.rounded_rect(
                x + 3,
                y + 3,
                cw - 6,
                ch - 6,
                12,
                WHITE,
                if is_today { 44 } else { 14 },
            );
            if day == self.cal_day {
                c.rounded_stroke(x + 3, y + 3, cw - 6, ch - 6, 12, ACCENT, 255);
            }
            if is_today {
                c.circle(x + 20, y + 19, 13, ACCENT, 255);
            }
            let mut b = Buf::new();
            b.n(day as u64);
            let tw = text_width(Style::UiBold, b.as_str(), false);
            draw_text(
                c,
                Style::UiBold,
                x + 20 - tw / 2,
                y + 10,
                b.as_str(),
                if is_today {
                    Color::hex(0x041630)
                } else {
                    WHITE
                },
                false,
            );
            if let Some(i) = self.cal_event_at(self.cal_year, self.cal_month, day) {
                let e = self.cal_events[i];
                c.circle(x + cw - 14, y + 14, 4, GREEN, 255);
                self.draw_event_text(c, x + 10, y + 32, cw - 20, &e.text[..e.len], INK);
            }
        }
        let mut b = Buf::new();
        b.n(self.cal_year as u64).s("-");
        two(&mut b, self.cal_month);
        b.s("-");
        two(&mut b, self.cal_day);
        b.s("   ");
        if let Some(t) = today {
            b.s("RTC ");
            two(&mut b, t.hour);
            b.s(":");
            two(&mut b, t.minute);
        }
        draw_text(
            c,
            Style::Small,
            w.x + 24,
            w.y + w.h - 146,
            b.as_str(),
            INK,
            false,
        );
        label(
            c,
            self.arabic,
            Style::Small,
            w.x + 220,
            w.y + w.h - 146,
            "one local event per day, 32 at most; no sync or holidays",
            "حدث محلي واحد باليوم، لحد 32؛ بلا مزامنة ولا عطل",
            MUTED,
        );
        c.rounded_rect(
            w.x + 24,
            w.y + w.h - 120,
            440,
            38,
            11,
            Color::hex(0x03030c),
            210,
        );
        c.rounded_stroke(w.x + 24, w.y + w.h - 120, 440, 38, 11, ACCENT, 170);
        if self.cal_input_len == 0 {
            label(
                c,
                self.arabic,
                Style::Small,
                w.x + 40,
                w.y + w.h - 109,
                "Type an event for this day, then Enter",
                "اكتب حدثاً لهاليوم، وبعدين Enter",
                MUTED,
            );
        } else {
            self.draw_event_text(
                c,
                w.x + 40,
                w.y + w.h - 109,
                408,
                &self.cal_input[..self.cal_input_len],
                WHITE,
            );
        }
        self.chip(c, w.x + 476, w.y + w.h - 120, 110, "Save", "حفظ", true);
        self.chip(
            c,
            w.x + w.w - 182,
            w.y + w.h - 120,
            158,
            "Delete event",
            "حذف الحدث",
            false,
        );
        if !self.cal_status.is_empty() {
            draw_text(
                c,
                Style::Small,
                w.x + 24,
                w.y + w.h - 64,
                self.cal_status,
                ACCENT,
                false,
            );
        }
        label(
            c,
            self.arabic,
            Style::Small,
            w.x + 24,
            w.y + w.h - 38,
            "Gregorian, the RTC's own time; no timezone database. Events: FLOWCAL.TXT",
            "ميلادي، بوقت ساعة الجهاز؛ بلا مناطق زمنية. الأحداث: FLOWCAL.TXT",
            MUTED,
        );
    }
}

// ---- Store & Backup --------------------------------------------------------------
// Local, in the plain sense (vault.rs has the catalogue, the bounds
// and the manifest).  Packages ride on the image under FLOWPKG/ and
// are hashed against the compiled-in catalogue before the guarded
// writer's fixed-name store door is asked for anything; an install
// refuses a taken name inside the writer, a removal needs both the
// installed bytes and the package to still hash true (so it can
// always be put back), and nothing runs automatically.  A backup
// is two slots under FLOWBAK/ on the same FLOWDATA disk: a new one
// is written whole into the other slot, read back file by file,
// and only then gets its manifest, so a failure midway leaves the
// previous backup the newest valid one.  Restore verifies every
// hash first, says how many files would change, and waits for a
// second, explicit confirmation; the files themselves go through
// the ordinary guarded writer, which is also why no .EXE, the
// account verifier or FLOWOS.CFG can ever come back this way.

/// One whole file at the writer's own bound.  Static for the same
/// reason as the photo buffer; only the desktop task touches it.
static mut VAULT_BYTES: [u8; vault::MAX_BACKUP_FILE] = [0; vault::MAX_BACKUP_FILE];

fn vault_bytes() -> &'static mut [u8; vault::MAX_BACKUP_FILE] {
    unsafe { &mut *ptr::addr_of_mut!(VAULT_BYTES) }
}

/// A regular file whole into the static buffer, or None: a folder,
/// a file past 64 KiB, or a short read is never half a file.
fn read_whole(path: &[u8]) -> Option<usize> {
    let (directory, size) = disk(|| storage::path_info(path))?;
    if directory || size as usize > vault::MAX_BACKUP_FILE {
        return None;
    }
    let buffer = vault_bytes();
    let n = disk(|| storage::read_file(path, &mut buffer[..size as usize]))?;
    (n == size as usize).then_some(n)
}

fn hash_matches(path: &[u8], size: usize, hash: &[u8; 32]) -> bool {
    read_whole(path).is_some_and(|n| n == size && account::sha256(&vault_bytes()[..n]) == *hash)
}

fn join_path(dir: &[u8], name: &[u8], out: &mut [u8]) -> usize {
    let mut n = 0;
    if !dir.is_empty() {
        append_bytes(out, &mut n, dir);
        append_bytes(out, &mut n, b"/");
    }
    append_bytes(out, &mut n, name);
    n
}

fn package_path(index: usize, out: &mut [u8; 32]) -> usize {
    join_path(b"FLOWPKG", vault::PACKAGES[index].file, out)
}

/// FLOWBAK/SLOT0/DATA0003.BAK, or the slot's MANIFEST.TXT.
fn backup_path(slot: u8, index: Option<usize>, out: &mut [u8; 32]) -> usize {
    let mut n = 0;
    append_bytes(out, &mut n, b"FLOWBAK/SLOT");
    append_bytes(out, &mut n, &[b'0' + slot]);
    match index {
        None => append_bytes(out, &mut n, b"/MANIFEST.TXT"),
        Some(i) => {
            append_bytes(out, &mut n, b"/DATA00");
            append_bytes(out, &mut n, &[b'0' + (i / 10) as u8, b'0' + (i % 10) as u8]);
            append_bytes(out, &mut n, b".BAK");
        }
    }
    n
}

fn exe_running() -> bool {
    (0..procs::PE_SLOTS).any(|slot| {
        procs::STATES[procs::pe_process(slot)].load(Ordering::SeqCst) == 1
    })
}

fn backup_skipped(path: &[u8], why: &[u8]) {
    serial::write(b"backup: skipped ");
    serial::write(path);
    serial::write(b" (");
    serial::write(why);
    serial::write(b")\n");
}

/// Walk FLOWDATA within the declared bounds, hashing every file
/// that enters.  Executables, FLOWOS.CFG, FLOWPKG and FLOWBAK are
/// excluded by design; anything else left out is named on the
/// serial log and counted, never silently dropped.
fn backup_walk(
    dir: &[u8],
    depth: usize,
    entries: &mut [vault::Entry; vault::MAX_BACKUP_FILES],
    count: &mut usize,
    total: &mut usize,
    skipped: &mut usize,
) {
    let mut listed = [NO_FILE; storage::MAX_LISTED];
    let (n, truncated) = disk(|| storage::list_dir_limited(dir, &mut listed));
    if truncated {
        *skipped += 1;
        backup_skipped(
            if dir.is_empty() { b"/" } else { dir },
            b"folder past 128 entries",
        );
    }
    for e in &listed[..n] {
        let name = &e.name[..e.name_len];
        let mut path = [0u8; 96];
        let len = join_path(dir, name, &mut path);
        let path = &path[..len];
        if e.directory {
            if dir.is_empty() && (name == b"FLOWBAK" || name == b"FLOWPKG") {
                continue;
            }
            let plain = name.len() <= 12
                && name.iter().all(|&b| {
                    b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_' || b == b'-'
                });
            if depth < vault::MAX_BACKUP_DEPTH && plain {
                let mut owned = [0u8; 96];
                owned[..len].copy_from_slice(path);
                backup_walk(&owned[..len], depth + 1, entries, count, total, skipped);
            } else {
                *skipped += 1;
                backup_skipped(path, b"folder past the depth or name bound");
            }
            continue;
        }
        if has_extension(name, b".EXE")
            || has_extension(name, b".EFI")
            || has_extension(name, b".DLL")
            || path == b"FLOWOS.CFG"
        {
            continue; // excluded by design, and said on screen
        }
        if !vault::eligible_path(path) {
            *skipped += 1;
            backup_skipped(path, b"not a plain 8.3 name Flow can restore");
            continue;
        }
        if e.size as usize > vault::MAX_BACKUP_FILE {
            *skipped += 1;
            backup_skipped(path, b"over 64 KiB");
            continue;
        }
        if *count >= vault::MAX_BACKUP_FILES || *total + e.size as usize > vault::MAX_BACKUP_TOTAL {
            *skipped += 1;
            backup_skipped(path, b"past 16 files or 256 KiB");
            continue;
        }
        let Some(read) = read_whole(path) else {
            *skipped += 1;
            backup_skipped(path, b"could not be read whole");
            continue;
        };
        if vault_bytes()[..read].starts_with(b"MZ") {
            *skipped += 1;
            backup_skipped(path, b"an MZ executable under another name");
            continue;
        }
        let mut entry = vault::NO_ENTRY;
        entry.path[..len].copy_from_slice(path);
        entry.path_len = len;
        entry.size = read as u32;
        entry.sha256 = account::sha256(&vault_bytes()[..read]);
        entries[*count] = entry;
        *count += 1;
        *total += read;
    }
}

impl Desktop {
    fn set_vault_status(&mut self, bytes: &[u8]) {
        self.vault_status_len = bytes.len().min(self.vault_status.len());
        self.vault_status[..self.vault_status_len].copy_from_slice(&bytes[..self.vault_status_len]);
    }

    fn vault_serial(&self) {
        serial::write(b"vault: ");
        serial::write(&self.vault_status[..self.vault_status_len]);
        serial::write(b"\n");
    }

    fn package_state(&self, index: usize) -> u8 {
        let p = &vault::PACKAGES[index];
        if disk(|| storage::path_info(p.file)).is_some() {
            return if hash_matches(p.file, p.size, &p.sha256) {
                0
            } else {
                2
            };
        }
        let mut path = [0u8; 32];
        let len = package_path(index, &mut path);
        if disk(|| storage::path_info(&path[..len])).is_none() {
            3
        } else if hash_matches(&path[..len], p.size, &p.sha256) {
            1
        } else {
            4
        }
    }

    fn refresh_store(&mut self) {
        for i in 0..vault::PACKAGES.len() {
            self.store_states[i] = self.package_state(i);
            serial::write(b"store: ");
            serial::write(vault::PACKAGES[i].file);
            serial::write(b" ");
            serial::write(
                [
                    b"installed".as_slice(),
                    b"available",
                    b"conflict",
                    b"missing",
                    b"damaged",
                ][self.store_states[i] as usize],
            );
            serial::write(b" bytes=");
            serial::num(vault::PACKAGES[i].size as u64);
            serial::write(b"\n");
        }
        self.load_backup();
        if self.vault_status_len == 0 {
            self.set_vault_status(b"SHA-256 checked against the catalogue in the kernel.");
        }
    }

    fn install_package(&mut self, index: usize) -> Result<(), &'static str> {
        if exe_running() {
            return Err("an EXE is running; end it first");
        }
        let p = &vault::PACKAGES[index];
        match self.package_state(index) {
            0 => return Err("already installed, bytes and all"),
            2 => return Err("conflict: that name holds other bytes; nothing installed"),
            3 => return Err("the FLOWPKG package is not on this disk"),
            4 => {
                return Err("package damaged: SHA-256 does not match; nothing installed");
            }
            _ => {}
        }
        let mut path = [0u8; 32];
        let len = package_path(index, &mut path);
        let n = read_whole(&path[..len]).ok_or("the package could not be read whole")?;
        if n != p.size || account::sha256(&vault_bytes()[..n]) != p.sha256 {
            return Err("package damaged: SHA-256 does not match; nothing installed");
        }
        disk(|| storage::store_install(index, &vault_bytes()[..n]))?;
        if !hash_matches(p.file, p.size, &p.sha256) {
            let _ = disk(|| storage::store_remove(index));
            return Err("installed bytes failed the read-back; removed again");
        }
        let mut b = Buf::new();
        b.s("installed ")
            .s(core::str::from_utf8(p.file).unwrap_or("?"))
            .s(" (")
            .n(p.size as u64)
            .s(" bytes, SHA-256 true, not run)");
        self.set_vault_status(b.as_str().as_bytes());
        self.store_states[index] = 0;
        self.refresh_files();
        Ok(())
    }

    fn remove_package(&mut self, index: usize) -> Result<(), &'static str> {
        if exe_running() {
            return Err("an EXE is running; end it first");
        }
        let p = &vault::PACKAGES[index];
        if !hash_matches(p.file, p.size, &p.sha256) {
            return Err("not the catalogue bytes; the Store will not delete it");
        }
        let mut path = [0u8; 32];
        let len = package_path(index, &mut path);
        if !hash_matches(&path[..len], p.size, &p.sha256) {
            return Err("the FLOWPKG package is missing or damaged; keeping the app");
        }
        disk(|| storage::store_remove(index))?;
        let mut b = Buf::new();
        b.s("removed ")
            .s(core::str::from_utf8(p.file).unwrap_or("?"))
            .s("; the checked package stays in FLOWPKG");
        self.set_vault_status(b.as_str().as_bytes());
        self.store_states[index] = 1;
        self.refresh_files();
        Ok(())
    }

    fn load_backup(&mut self) {
        self.bak = None;
        for slot in 0..2u8 {
            let mut path = [0u8; 32];
            let len = backup_path(slot, None, &mut path);
            let Some(n) = read_whole(&path[..len]) else {
                continue;
            };
            if let Ok(m) = vault::parse_manifest(&vault_bytes()[..n], account::sha256) {
                if self.bak.is_none_or(|(_, old)| m.seq > old.seq) {
                    self.bak = Some((slot, m));
                }
            }
        }
        self.restore_armed = false;
    }

    fn backup_create(&mut self) -> Result<(), &'static str> {
        if exe_running() {
            return Err("an EXE is running; end it first");
        }
        if !disk(storage::writable) {
            return Err("this disk is read-only (not FLOWDATA)");
        }
        self.load_backup();
        let (slot, seq) = match self.bak {
            Some((old, m)) => (1 - old, m.seq + 1),
            None => (0, 1),
        };
        let mut manifest = vault::NO_MANIFEST;
        let (mut count, mut total, mut skipped) = (0, 0, 0);
        backup_walk(
            b"",
            0,
            &mut manifest.entries,
            &mut count,
            &mut total,
            &mut skipped,
        );
        if count == 0 {
            return Err("no eligible user files to back up");
        }
        for dir in [
            b"FLOWBAK".as_slice(),
            if slot == 0 {
                b"FLOWBAK/SLOT0"
            } else {
                b"FLOWBAK/SLOT1"
            },
        ] {
            match disk(|| storage::path_info(dir)) {
                Some((true, _)) => {}
                Some(_) => return Err("FLOWBAK holds a file, not the backup folder"),
                None => disk(|| storage::create_dir(dir))?,
            }
        }
        for (i, e) in manifest.entries[..count].iter().enumerate() {
            let n = read_whole(&e.path[..e.path_len]).ok_or("a file changed while backing up")?;
            if n != e.size as usize || account::sha256(&vault_bytes()[..n]) != e.sha256 {
                return Err("a file changed while backing up; no manifest written");
            }
            let mut path = [0u8; 32];
            let len = backup_path(slot, Some(i), &mut path);
            disk(|| storage::write_file(&path[..len], &vault_bytes()[..n]))?;
            if !hash_matches(&path[..len], n, &e.sha256) {
                return Err("backup data failed the read-back; no manifest written");
            }
        }
        manifest.seq = seq;
        manifest.count = count;
        manifest.total = total as u32;
        let created = clock_buf();
        let text = created.as_ref().map_or("no-clock", |c| c.as_str());
        let mut stamp = [0u8; 24];
        let mut at = 0;
        for &b in text.as_bytes() {
            if b == b' ' && (at == 0 || stamp[at - 1] == b'_') {
                continue; // the clock's two spaces become one '_'
            }
            if at < stamp.len() {
                stamp[at] = if b == b' ' { b'_' } else { b };
                at += 1;
            }
        }
        manifest.created = stamp;
        manifest.created_len = at;
        let mut out = [0u8; 4096];
        let n = vault::write_manifest(&manifest, account::sha256, &mut out)
            .ok_or("the manifest did not fit its bounds")?;
        let mut path = [0u8; 32];
        let len = backup_path(slot, None, &mut path);
        disk(|| storage::write_file(&path[..len], &out[..n]))?;
        self.bak_skipped = skipped;
        self.load_backup();
        let mut b = Buf::new();
        b.s("backup created seq=")
            .n(seq as u64)
            .s(" slot=")
            .n(slot as u64)
            .s(" files=")
            .n(count as u64)
            .s(" total=")
            .n(total as u64)
            .s(" skipped=")
            .n(skipped as u64);
        self.set_vault_status(b.as_str().as_bytes());
        self.refresh_files();
        Ok(())
    }

    /// Every data file whole, hashed, and not an executable in
    /// disguise -- before a restore is even offered.
    fn backup_verify(&self, slot: u8, m: &vault::Manifest) -> Result<(), &'static str> {
        for (i, e) in m.entries[..m.count].iter().enumerate() {
            let mut path = [0u8; 32];
            let len = backup_path(slot, Some(i), &mut path);
            let n = read_whole(&path[..len])
                .ok_or("backup data is missing or unreadable; nothing restored")?;
            if vault_bytes()[..n].starts_with(b"MZ") {
                return Err("backup data is an executable; nothing restored");
            }
            if n != e.size as usize || account::sha256(&vault_bytes()[..n]) != e.sha256 {
                return Err("backup data damaged: SHA-256 does not match; nothing restored");
            }
        }
        Ok(())
    }

    fn backup_changes(&self, m: &vault::Manifest) -> Result<usize, &'static str> {
        let mut changed = 0;
        for e in &m.entries[..m.count] {
            let path = &e.path[..e.path_len];
            if let Some(at) = path.iter().rposition(|&b| b == b'/') {
                if !disk(|| storage::path_info(&path[..at])).is_some_and(|(dir, _)| dir) {
                    return Err("a folder the backup needs is gone; nothing restored");
                }
            }
            match disk(|| storage::path_info(path)) {
                Some((true, _)) => return Err("a folder holds a backed-up name; nothing restored"),
                Some(_) if hash_matches(path, e.size as usize, &e.sha256) => {}
                _ => changed += 1,
            }
        }
        Ok(changed)
    }

    fn backup_restore(&mut self) -> Result<(), &'static str> {
        if exe_running() {
            return Err("an EXE is running; end it first");
        }
        let (slot, m) = self.bak.ok_or("no backup on this disk yet")?;
        self.backup_verify(slot, &m)?;
        let mut restored = 0;
        for (i, e) in m.entries[..m.count].iter().enumerate() {
            let path = &e.path[..e.path_len];
            if hash_matches(path, e.size as usize, &e.sha256) {
                continue;
            }
            let mut data = [0u8; 32];
            let len = backup_path(slot, Some(i), &mut data);
            let n = read_whole(&data[..len]).ok_or("backup data vanished mid-restore")?;
            // The ordinary guarded writer: FLOWDATA only, and an
            // .EXE or the account file could not pass it anyway.
            disk(|| storage::write_file(path, &vault_bytes()[..n]))?;
            if !hash_matches(path, e.size as usize, &e.sha256) {
                return Err("a restored file failed its read-back");
            }
            restored += 1;
        }
        self.restore_armed = false;
        let mut b = Buf::new();
        b.s("restored files=")
            .n(restored as u64)
            .s(" of ")
            .n(m.count as u64)
            .s(" (seq=")
            .n(m.seq as u64)
            .s(", every SHA-256 true)");
        self.set_vault_status(b.as_str().as_bytes());
        self.refresh_files();
        Ok(())
    }

    fn vault_report(&mut self, result: Result<(), &'static str>, terminal: bool) {
        if let Err(e) = result {
            self.set_vault_status(e.as_bytes());
        }
        self.vault_serial();
        if terminal {
            let status = self.vault_status;
            let len = self.vault_status_len;
            self.push_line(&status[..len]);
        }
    }

    fn store_command(&mut self, arg: &[u8]) {
        if arg.is_empty() {
            self.store_tab = 0;
            self.focus(STORE);
            return;
        }
        if arg.eq_ignore_ascii_case(b"list") {
            self.refresh_store();
            self.push_line(b"Local store: FLOWPKG on this disk, no server or download.");
            self.push_line(b"Built in (kernel, not installable): Files Terminal Browser");
            self.push_line(b"Photos Music Calendar Settings Tasks Editor Calculator");
            for (i, p) in vault::PACKAGES.iter().enumerate() {
                let mut b = Buf::new();
                b.s(core::str::from_utf8(p.file).unwrap_or("?"))
                    .s("  ")
                    .n(p.size as u64)
                    .s(" B  ")
                    .s(["installed", "available", "conflict", "missing", "damaged"]
                        [self.store_states[i] as usize]);
                serial::write(b"store-out: ");
                serial::write(b.as_str().as_bytes());
                serial::write(b"\n");
                self.push_line(b.as_str().as_bytes());
            }
            return;
        }
        let mut fields = arg.split(|&b| b == b' ').filter(|f| !f.is_empty());
        let (verb, name, extra) = (fields.next(), fields.next(), fields.next());
        let Some(index) = name.and_then(vault::package_index) else {
            self.push_line(b"store install FLOWGUI|CONTROLS|FILETEST|THREADS|UNICODE|FPUTEST");
            return;
        };
        let result = if verb.is_some_and(|v| v.eq_ignore_ascii_case(b"install")) && extra.is_none()
        {
            self.install_package(index)
        } else if verb.is_some_and(|v| v.eq_ignore_ascii_case(b"remove"))
            && extra.is_some_and(|e| e.eq_ignore_ascii_case(b"confirm"))
        {
            self.remove_package(index)
        } else {
            self.push_line(b"store install <X>   or   store remove <X> confirm");
            return;
        };
        self.vault_report(result, true);
    }

    fn backup_command(&mut self, arg: &[u8]) {
        if arg.is_empty() {
            self.store_tab = 1;
            self.focus(STORE);
            return;
        }
        self.load_backup();
        if arg.eq_ignore_ascii_case(b"status") {
            match self.bak {
                None => {
                    self.set_vault_status(b"no backup on this disk yet (same disk, not external)")
                }
                Some((slot, m)) => {
                    let mut b = Buf::new();
                    b.s("backup seq=")
                        .n(m.seq as u64)
                        .s(" slot=")
                        .n(slot as u64)
                        .s(" files=")
                        .n(m.count as u64)
                        .s(" total=")
                        .n(m.total as u64)
                        .s(" created=")
                        .s(core::str::from_utf8(&m.created[..m.created_len]).unwrap_or("?"));
                    self.set_vault_status(b.as_str().as_bytes());
                    self.vault_serial();
                    let status = self.vault_status;
                    let len = self.vault_status_len;
                    self.push_line(&status[..len]);
                    for e in &m.entries[..m.count] {
                        let mut b = Buf::new();
                        b.s("  ")
                            .s(core::str::from_utf8(&e.path[..e.path_len]).unwrap_or("?"))
                            .s("  ")
                            .n(e.size as u64)
                            .s(" B");
                        serial::write(b"backup-out: ");
                        serial::write(b.as_str().as_bytes());
                        serial::write(b"\n");
                        self.push_line(b.as_str().as_bytes());
                    }
                    return;
                }
            }
            self.vault_report(Ok(()), true);
        } else if arg.eq_ignore_ascii_case(b"create") {
            let result = self.backup_create();
            self.vault_report(result, true);
        } else if arg.eq_ignore_ascii_case(b"verify") {
            let result = match self.bak {
                None => Err("no backup on this disk yet"),
                Some((slot, m)) => self.backup_verify(slot, &m).map(|()| {
                    let mut b = Buf::new();
                    b.s("backup verified seq=")
                        .n(m.seq as u64)
                        .s(" files=")
                        .n(m.count as u64)
                        .s(" total=")
                        .n(m.total as u64);
                    self.set_vault_status(b.as_str().as_bytes());
                }),
            };
            self.vault_report(result, true);
        } else if arg.eq_ignore_ascii_case(b"restore") {
            let result = match self.bak {
                None => Err("no backup on this disk yet"),
                Some((slot, m)) => self
                    .backup_verify(slot, &m)
                    .and_then(|()| self.backup_changes(&m))
                    .map(|changed| {
                        self.restore_changed = changed;
                        self.restore_armed = true;
                        let mut b = Buf::new();
                        b.s("restore would change files=")
                            .n(changed as u64)
                            .s(" of ")
                            .n(m.count as u64)
                            .s("; type: backup restore confirm");
                        self.set_vault_status(b.as_str().as_bytes());
                    }),
            };
            self.vault_report(result, true);
        } else if arg.eq_ignore_ascii_case(b"restore confirm") {
            // The plan above is not a token: restore re-verifies
            // every hash itself, so confirm alone is still safe,
            // and it is the explicit second word either way.
            let result = self.backup_restore();
            self.vault_report(result, true);
        } else {
            self.push_line(b"backup status|create|verify|restore [confirm]");
        }
    }

    fn store_click(&mut self, x: i32, y: i32) {
        let w = self.windows[STORE];
        if inside(x, y, w.x + 28, w.y + 58, 180, 38) {
            self.store_tab = 0;
            return;
        }
        if inside(x, y, w.x + 220, w.y + 58, 180, 38) {
            self.store_tab = 1;
            return;
        }
        if inside(x, y, w.x + w.w - 168, w.y + 58, 140, 38) {
            self.refresh_store();
            return;
        }
        if self.store_tab == 0 {
            for i in 0..vault::PACKAGES.len() {
                let ry = w.y + 176 + i as i32 * 58;
                if inside(x, y, w.x + w.w - 176, ry + 8, 148, 38) {
                    let result = match self.store_states[i] {
                        1 => Some(self.install_package(i)),
                        0 if self.store_remove_armed == Some(i) => {
                            self.store_remove_armed = None;
                            Some(self.remove_package(i))
                        }
                        0 => {
                            self.store_remove_armed = Some(i);
                            self.set_vault_status(
                                b"click Confirm to remove; the package stays in FLOWPKG",
                            );
                            Some(Ok(()))
                        }
                        _ => None,
                    };
                    if let Some(result) = result {
                        self.vault_report(result, false);
                    }
                    return;
                }
            }
            return;
        }
        if inside(x, y, w.x + 28, w.y + 252, 200, 38) {
            let result = self.backup_create();
            self.vault_report(result, false);
        } else if inside(x, y, w.x + 244, w.y + 252, 160, 38) {
            self.load_backup();
            let result = match self.bak {
                None => Err("no backup on this disk yet"),
                Some((slot, m)) => self.backup_verify(slot, &m).map(|()| {
                    let mut b = Buf::new();
                    b.s("backup verified seq=")
                        .n(m.seq as u64)
                        .s(" files=")
                        .n(m.count as u64)
                        .s(" total=")
                        .n(m.total as u64);
                    self.set_vault_status(b.as_str().as_bytes());
                }),
            };
            self.vault_report(result, false);
        } else if inside(x, y, w.x + 420, w.y + 252, 230, 38) {
            let result = if self.restore_armed {
                self.backup_restore()
            } else {
                self.load_backup();
                match self.bak {
                    None => Err("no backup on this disk yet"),
                    Some((slot, m)) => self
                        .backup_verify(slot, &m)
                        .and_then(|()| self.backup_changes(&m))
                        .map(|changed| {
                            self.restore_changed = changed;
                            self.restore_armed = true;
                            let mut b = Buf::new();
                            b.s("restore would change files=")
                                .n(changed as u64)
                                .s(" of ")
                                .n(m.count as u64)
                                .s("; click Confirm restore");
                            self.set_vault_status(b.as_str().as_bytes());
                        }),
                }
            };
            self.vault_report(result, false);
        }
    }

    fn draw_store(&self, c: &Canvas, w: Window) {
        self.chip(
            c,
            w.x + 28,
            w.y + 58,
            180,
            "Store",
            "المتجر",
            self.store_tab == 0,
        );
        self.chip(
            c,
            w.x + 220,
            w.y + 58,
            180,
            "Backup",
            "النسخ الاحتياطي",
            self.store_tab == 1,
        );
        self.chip(c, w.x + w.w - 168, w.y + 58, 140, "Refresh", "تحديث", false);
        if self.store_tab == 0 {
            label(
                c, self.arabic, Style::Small, w.x + 28, w.y + 112,
                "Local only: no server, account, payment or download. Packages in FLOWPKG, SHA-256 checked, never run for you.",
                "محلي بس: بلا خادم أو حساب أو دفع أو تنزيل. الحزم بـ FLOWPKG ومفحوصة SHA-256 وما بتشتغل لحالها.",
                MUTED,
            );
            label(
                c, self.arabic, Style::Small, w.x + 28, w.y + 138,
                "Built into the kernel (not installable): Files, Terminal, Browser, Photos, Music, Calendar, Settings, Tasks.",
                "مدمجة بالنواة (ما بتنثبت): الملفات والطرفية والمتصفح والصور والموسيقى والتقويم والإعدادات والمهام.",
                MUTED,
            );
            for (i, p) in vault::PACKAGES.iter().enumerate() {
                let ry = w.y + 176 + i as i32 * 58;
                c.rounded_rect(w.x + 28, ry, w.w - 56, 52, 12, WHITE, 16);
                let mut b = Buf::new();
                b.s(p.title)
                    .s("   ")
                    .s(core::str::from_utf8(p.file).unwrap_or("?"));
                draw_text(c, Style::UiBold, w.x + 44, ry + 5, b.as_str(), WHITE, false);
                label(
                    c,
                    self.arabic,
                    Style::Small,
                    w.x + 44,
                    ry + 29,
                    p.desc_en,
                    p.desc_ar,
                    MUTED,
                );
                let mut b = Buf::new();
                b.n(p.size as u64).s(" B");
                draw_text(c, Style::Small, w.x + 576, ry + 5, b.as_str(), MUTED, false);
                let (en, ar, ink) = [
                    ("Installed", "مثبّت", GREEN),
                    ("Available", "متاح", INK),
                    ("Conflict", "تعارض", WARN),
                    ("Missing", "مفقود", WARN),
                    ("Damaged", "تالف", WARN),
                ][self.store_states[i] as usize];
                label(
                    c,
                    self.arabic,
                    Style::SmallBold,
                    w.x + 576,
                    ry + 27,
                    en,
                    ar,
                    ink,
                );
                match self.store_states[i] {
                    1 => self.chip(c, w.x + w.w - 176, ry + 8, 148, "Install", "تثبيت", true),
                    0 if self.store_remove_armed == Some(i) => {
                        self.chip(c, w.x + w.w - 176, ry + 8, 148, "Confirm", "تأكيد", true)
                    }
                    0 => self.chip(c, w.x + w.w - 176, ry + 8, 148, "Remove", "إزالة", false),
                    _ => {}
                }
            }
        } else {
            label(
                c, self.arabic, Style::Small, w.x + 28, w.y + 112,
                "A copy on the same FLOWDATA disk, in FLOWBAK: it saves a deleted file, not a lost disk. Not external, not encrypted.",
                "نسخة على نفس قرص FLOWDATA بـ FLOWBAK: بتنقذ ملفاً محذوفاً، مش قرصاً ضايعاً. مش خارجية ومش مشفرة.",
                ACCENT,
            );
            label(
                c, self.arabic, Style::Small, w.x + 28, w.y + 138,
                "Up to 16 user files, 64 KiB each, 256 KiB in all, 2 folder levels. No EXE, account file, FLOWOS.CFG or LFN names.",
                "لحد 16 ملف مستخدم، 64KiB للملف و256KiB كلها ومستويين مجلدات. بلا EXE أو ملف حساب أو FLOWOS.CFG أو أسماء طويلة.",
                MUTED,
            );
            match self.bak {
                None => {
                    label(
                        c,
                        self.arabic,
                        Style::UiBold,
                        w.x + 28,
                        w.y + 182,
                        "No backup on this disk yet.",
                        "ما في نسخة على هالقرص بعد.",
                        WHITE,
                    );
                }
                Some((slot, m)) => {
                    let mut b = Buf::new();
                    b.s("Backup #")
                        .n(m.seq as u64)
                        .s("   ")
                        .n(m.count as u64)
                        .s(" files   ")
                        .n(m.total as u64)
                        .s(" bytes   slot ")
                        .n(slot as u64);
                    draw_text(
                        c,
                        Style::UiBold,
                        w.x + 28,
                        w.y + 178,
                        b.as_str(),
                        WHITE,
                        false,
                    );
                    let mut b = Buf::new();
                    b.s("Created ")
                        .s(core::str::from_utf8(&m.created[..m.created_len]).unwrap_or("?"))
                        .s("   manifest + SHA-256 per file");
                    draw_text(
                        c,
                        Style::Small,
                        w.x + 28,
                        w.y + 208,
                        b.as_str(),
                        MUTED,
                        false,
                    );
                    for (i, e) in m.entries[..m.count].iter().enumerate() {
                        let mut b = Buf::new();
                        b.s(core::str::from_utf8(&e.path[..e.path_len]).unwrap_or("?"))
                            .s("  ")
                            .n(e.size as u64)
                            .s(" B");
                        draw_text(
                            c,
                            Style::Small,
                            w.x + 36 + (i / 8) as i32 * 420,
                            w.y + 356 + (i % 8) as i32 * 23,
                            b.as_str(),
                            INK,
                            false,
                        );
                    }
                }
            }
            self.chip(
                c,
                w.x + 28,
                w.y + 252,
                200,
                "Create backup",
                "إنشاء نسخة",
                true,
            );
            self.chip(c, w.x + 244, w.y + 252, 160, "Verify", "فحص", false);
            if self.restore_armed {
                self.chip(
                    c,
                    w.x + 420,
                    w.y + 252,
                    230,
                    "Confirm restore",
                    "تأكيد الاستعادة",
                    true,
                );
            } else {
                self.chip(
                    c,
                    w.x + 420,
                    w.y + 252,
                    230,
                    "Restore...",
                    "استعادة...",
                    false,
                );
            }
            label(
                c, self.arabic, Style::Small, w.x + 28, w.y + 316,
                "Restore verifies every hash, says what would change, and waits for your confirmation.",
                "الاستعادة بتفحص كل هاش وبتحكي شو رح يتغير وبتستنى تأكيدك.",
                MUTED,
            );
        }
        if self.vault_status_len > 0 {
            draw_text(
                c,
                Style::Small,
                w.x + 28,
                w.y + w.h - 34,
                core::str::from_utf8(&self.vault_status[..self.vault_status_len]).unwrap_or(""),
                ACCENT,
                false,
            );
        }
    }
}
