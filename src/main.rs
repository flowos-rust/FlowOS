//! Flow OS v1 -- real apps and safe writing, Arabic and English.
//!
//! A small original operating system in Rust that boots straight from
//! UEFI firmware and draws a Mac-*inspired* desktop (menu bar, dock,
//! one window) entirely with its own code. It is not macOS, runs no
//! macOS programs, and uses no Apple logos or assets.
//!
//! What is real in this version:
//!   * UEFI boot (x86_64), Graphics Output Protocol framebuffer
//!   * Software renderer: real backdrop blur and frosted glass,
//!     anti-aliased shapes, gradients, soft shadows, text
//!   * Firmware clock in the menu bar, live clock/calendar widgets,
//!     actual display resolution
//!   * Keyboard: type into the window, arrow keys move the pointer
//!   * Mouse (PS/2 by hand, plus UEFI pointers): seven windows that
//!     focus, drag, close, minimise and zoom
//!   * Real files on the EFI/FAT boot volume with guarded writing
//!     (never EFI/, never a .efi): Files, a text editor, and a
//!     terminal with ls / cd / cat / mkdir / write
//!   * Settings that persist (language, wallpaper, accent), a real
//!     calculator, and an About window with only proven facts
//!   * Arabic and English: our own shaping and RTL layout, a language
//!     switch in the menu bar, and an Arabic keyboard layout
//!
//! What is not here yet: NTFS, a browser or network, and everything
//! after `ExitBootServices` -- the kernel is next.

#![no_std]
#![no_main]

mod apps;
mod arabic;
#[rustfmt::skip]
mod arabic_font;
#[rustfmt::skip]
mod font;
mod fs;
mod gfx;
mod mouse;
mod uefi;

use core::ffi::c_void;
use core::panic::PanicInfo;
use core::ptr;

use gfx::{Canvas, Color};

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    // No console of our own yet; stopping here beats running on corrupt.
    loop {
        core::hint::spin_loop();
    }
}

// ---- tiny string building (no allocator, no core::fmt) -------------------

struct TextBuf {
    bytes: [u8; 48],
    len: usize,
}

impl TextBuf {
    fn new() -> Self {
        TextBuf {
            bytes: [0; 48],
            len: 0,
        }
    }
    fn push(&mut self, s: &str) {
        for b in s.bytes() {
            if self.len < self.bytes.len() {
                self.bytes[self.len] = b;
                self.len += 1;
            }
        }
    }
    fn int(&mut self, mut n: i32) {
        if n == 0 {
            return self.push("0");
        }
        let mut tmp = [0u8; 12];
        let mut i = 0;
        while n > 0 && i < tmp.len() {
            tmp[i] = b'0' + (n % 10) as u8;
            n /= 10;
            i += 1;
        }
        while i > 0 {
            i -= 1;
            if self.len < self.bytes.len() {
                self.bytes[self.len] = tmp[i];
                self.len += 1;
            }
        }
    }
    fn num(&mut self, mut n: u64) {
        if n == 0 {
            return self.push("0");
        }
        let mut tmp = [0u8; 20];
        let mut i = 0;
        while n > 0 {
            tmp[i] = b'0' + (n % 10) as u8;
            n /= 10;
            i += 1;
        }
        while i > 0 {
            i -= 1;
            if self.len < self.bytes.len() {
                self.bytes[self.len] = tmp[i];
                self.len += 1;
            }
        }
    }
    fn two_digits(&mut self, n: i32) {
        if n < 10 {
            self.push("0");
        }
        self.int(n);
    }
    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

// ---- state ----------------------------------------------------------------

pub const WELCOME: usize = 0;
pub const FILES: usize = 1;
pub const TERMINAL: usize = 2;
pub const EDITOR: usize = 3;
pub const SETTINGS: usize = 4;
pub const CALC: usize = 5;
pub const ABOUT: usize = 6;
pub const APP_COUNT: usize = 7;

#[derive(Clone, Copy)]
struct Win {
    visible: bool,
    running: bool,
    zoomed: bool,
    offset: (i32, i32),
}

impl Win {
    fn closed() -> Self {
        Win {
            visible: false,
            running: false,
            zoomed: false,
            offset: (0, 0),
        }
    }
}

#[derive(Clone, Copy)]
struct TermLine {
    bytes: [u8; 92],
    len: usize,
    kind: u8, // 0 output, 1 command, 2 error, 3 muted, 4 folder
}

struct Terminal {
    lines: [TermLine; 56],
    count: usize,
    input: [u8; 88],
    input_len: usize,
    cursor: usize,
    history: [[u8; 88]; 12],
    history_lens: [usize; 12],
    history_count: usize,
    history_pos: i32,
    cwd: fs::Path,
}

struct FilesState {
    cwd: fs::Path,
    entries: [fs::Entry; fs::MAX_ENTRIES],
    count: usize,
    loaded: bool,
    preview_on: bool,
    preview_name: [u16; fs::MAX_NAME],
    preview_name_len: usize,
    preview_size: u64,
    preview: [u8; 4096],
    preview_len: usize,
    preview_binary: bool,
    /// 0 none, 1 naming a new file, 2 naming a new folder.
    prompt: u8,
    name: [u8; 40],
    name_len: usize,
    confirm_delete: bool,
    /// Last action's outcome, shown until the next navigation.
    notice: u8,
}

struct State {
    typed: [u16; 48],
    typed_len: usize,
    pointer: (i32, i32),
    caret_on: bool,
    clock: Option<uefi::Time>,
    mouse_present: bool,
    button_down: bool,
    /// (window, pointer relative to its corner) while dragging.
    dragging: Option<(usize, i32, i32)>,
    windows: [Win; APP_COUNT],
    /// Window indices, back to front.
    z: [usize; APP_COUNT],
    arabic: bool,
    /// Bumped by every visible change; the composed-desktop cache key.
    revision: u64,
    fs: Option<fs::Fs>,
    term: Terminal,
    files: FilesState,
    /// Wallpaper and accent choices, persisted in FLOWOS.CFG.
    theme: u8,
    accent_i: u8,
    editor: apps::Editor,
    calc: apps::Calc,
}

impl State {
    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
    fn front(&self) -> Option<usize> {
        self.z
            .iter()
            .rev()
            .copied()
            .find(|&a| self.windows[a].visible)
    }
    fn focus(&mut self, app: usize) {
        self.windows[app].visible = true;
        self.windows[app].running = true;
        let mut z = [0usize; APP_COUNT];
        let mut n = 0;
        for &a in &self.z {
            if a != app {
                z[n] = a;
                n += 1;
            }
        }
        z[n] = app;
        self.z = z;
        self.bump();
    }
}

// ---- colours ----------------------------------------------------------------
//
// A dark, contemporary palette: deep indigo glass over a vivid wallpaper,
// white type at a few opacities, and one warm accent that is ours.

const WHITE: Color = Color::hex(0xffffff);
const INK: Color = Color::hex(0xf5f5f7);
const MUTED: Color = Color::hex(0xb9b9c6);
const FAINT: Color = Color::hex(0x8b8b9c);
/// The accent colours Settings offers; the first is the original.
const ACCENTS: [u32; 4] = [0xff7a3c, 0x0a84ff, 0xff375f, 0x30d158];

fn accent(state: &State) -> Color {
    Color::hex(ACCENTS[(state.accent_i as usize).min(3)])
}
const GLASS_TINT: Color = Color::hex(0x17172a);

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const MONTHS_LONG: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const DAYS_LONG: [&str; 7] = [
    "SUNDAY",
    "MONDAY",
    "TUESDAY",
    "WEDNESDAY",
    "THURSDAY",
    "FRIDAY",
    "SATURDAY",
];

/// Day of week, 0 = Sunday (Sakamoto's algorithm). Real calendar math,
/// so the menu bar and widgets can show the actual day.
fn weekday(year: i32, month: i32, day: i32) -> usize {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let m = month.clamp(1, 12);
    let y = if m < 3 { year - 1 } else { year };
    ((y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + day) % 7).unsigned_abs() as usize % 7
}

fn days_in_month(year: i32, month: i32) -> i32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
    }
}

fn bytes_width(font: &font::Font, bytes: &[u8]) -> i32 {
    bytes
        .iter()
        .filter_map(|&b| font.glyph(b))
        .map(|g| g.advance as i32)
        .sum()
}

// ---- bilingual text -----------------------------------------------------------
//
// One drawing path for both languages: Latin glyphs from font.rs, Arabic
// presentation forms from arabic_font.rs, shaping and run order from
// arabic.rs. UI code asks for a style and a direction, never a font.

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

fn glyph_advance(style: Style, cp: u16) -> i32 {
    let (latin, arabic, _) = style_fonts(style);
    if cp < 128 {
        latin.glyph(cp as u8).map_or(0, |g| g.advance as i32)
    } else {
        arabic_glyph(arabic, cp).map_or(0, |g| g.advance as i32)
    }
}

fn unicode_width(style: Style, text: &[u16], rtl: bool) -> i32 {
    let mut visual = [0u16; 192];
    let n = arabic::visual_order(text, rtl, &mut visual);
    visual[..n].iter().map(|&cp| glyph_advance(style, cp)).sum()
}

/// Draw one line in visual order; returns the x after it.
fn draw_unicode(
    c: &Canvas,
    style: Style,
    mut x: i32,
    y: i32,
    text: &[u16],
    color: Color,
    rtl: bool,
) -> i32 {
    let (latin, arabic, dy) = style_fonts(style);
    let mut visual = [0u16; 192];
    let n = arabic::visual_order(text, rtl, &mut visual);
    for &cp in &visual[..n] {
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

fn str_wide(s: &str, out: &mut [u16; 160]) -> usize {
    let mut n = 0;
    for ch in s.chars() {
        if n >= out.len() {
            break;
        }
        out[n] = ch as u32 as u16;
        n += 1;
    }
    n
}

fn str_width(style: Style, s: &str, rtl: bool) -> i32 {
    let mut wide = [0u16; 160];
    let n = str_wide(s, &mut wide);
    unicode_width(style, &wide[..n], rtl)
}

fn draw_str(c: &Canvas, style: Style, x: i32, y: i32, s: &str, color: Color, rtl: bool) -> i32 {
    let mut wide = [0u16; 160];
    let n = str_wide(s, &mut wide);
    draw_unicode(c, style, x, y, &wide[..n], color, rtl)
}

/// A UI label in the current language, left edge at `x`.
fn label(
    c: &Canvas,
    state: &State,
    style: Style,
    x: i32,
    y: i32,
    en: &str,
    ar: &str,
    color: Color,
) -> i32 {
    if state.arabic {
        draw_str(c, style, x, y, ar, color, true)
    } else {
        draw_str(c, style, x, y, en, color, false)
    }
}

fn label_width(state: &State, style: Style, en: &str, ar: &str) -> i32 {
    if state.arabic {
        str_width(style, ar, true)
    } else {
        str_width(style, en, false)
    }
}

/// A UI label ending at `right` -- where Arabic titles and labels sit.
fn label_right(
    c: &Canvas,
    state: &State,
    style: Style,
    right: i32,
    y: i32,
    en: &str,
    ar: &str,
    color: Color,
) {
    label(
        c,
        state,
        style,
        right - label_width(state, style, en, ar),
        y,
        en,
        ar,
        color,
    );
}

/// English left-aligned, Arabic right-aligned in the same box: the
/// basic RTL mirroring for titles and content.
#[allow(clippy::too_many_arguments)]
fn label_box(
    c: &Canvas,
    state: &State,
    style: Style,
    x: i32,
    w: i32,
    y: i32,
    en: &str,
    ar: &str,
    color: Color,
) {
    if state.arabic {
        label_right(c, state, style, x + w, y, en, ar, color);
    } else {
        label(c, state, style, x, y, en, ar, color);
    }
}

struct WideBuf {
    buf: [u16; 96],
    len: usize,
}

impl WideBuf {
    fn new() -> Self {
        WideBuf {
            buf: [0; 96],
            len: 0,
        }
    }
    fn push(&mut self, s: &str) {
        for ch in s.chars() {
            if self.len < self.buf.len() {
                self.buf[self.len] = ch as u32 as u16;
                self.len += 1;
            }
        }
    }
    fn int(&mut self, n: i32) {
        let mut t = TextBuf::new();
        t.int(n);
        for &b in t.as_bytes() {
            if self.len < self.buf.len() {
                self.buf[self.len] = b as u16;
                self.len += 1;
            }
        }
    }
    fn two_digits(&mut self, n: i32) {
        if n < 10 {
            self.push("0");
        }
        self.int(n);
    }
    fn as_slice(&self) -> &[u16] {
        &self.buf[..self.len]
    }
}

const DAYS_AR: [&str; 7] = [
    "الأحد",
    "الاثنين",
    "الثلاثاء",
    "الأربعاء",
    "الخميس",
    "الجمعة",
    "السبت",
];
const MONTHS_AR: [&str; 12] = [
    "يناير",
    "فبراير",
    "مارس",
    "أبريل",
    "مايو",
    "يونيو",
    "يوليو",
    "أغسطس",
    "سبتمبر",
    "أكتوبر",
    "نوفمبر",
    "ديسمبر",
];

fn app_title(app: usize) -> (&'static str, &'static str) {
    match app {
        FILES => ("Files", "الملفات"),
        TERMINAL => ("Terminal", "الطرفية"),
        EDITOR => ("Text Editor", "محرر النصوص"),
        SETTINGS => ("Settings", "الإعدادات"),
        CALC => ("Calculator", "الحاسبة"),
        ABOUT => ("About", "حول النظام"),
        _ => ("Flow OS", "Flow OS"),
    }
}

// ---- layout -------------------------------------------------------------------

/// Where the window sits before the user moves or zooms it.
fn default_geometry(c: &Canvas) -> (i32, i32, i32, i32) {
    let (w, h) = (c.width, c.height);
    let wh = (h - 230).clamp(460, 528);
    let widget_w = 292;
    let (x, ww) = if w >= 1160 {
        (76, (w - widget_w - 190).min(790))
    } else {
        let ww = (w - 120).min(800);
        ((w - ww) / 2, ww)
    };
    (x, 88, ww, wh)
}

fn app_default(c: &Canvas, app: usize) -> (i32, i32, i32, i32) {
    match app {
        FILES => {
            let ww = 660.min(c.width - 60);
            let wh = 468.min(c.height - 130);
            ((c.width - ww) * 2 / 3, 78, ww, wh)
        }
        TERMINAL => {
            let ww = 724.min(c.width - 60);
            let wh = 436.min(c.height - 130);
            ((c.width - ww) / 3, c.height - wh - 116, ww, wh)
        }
        EDITOR => {
            let ww = 640.min(c.width - 60);
            let wh = 472.min(c.height - 130);
            ((c.width - ww) / 2 - 30, 72, ww, wh)
        }
        SETTINGS => {
            let ww = 560.min(c.width - 60);
            let wh = 452.min(c.height - 130);
            ((c.width - ww) * 2 / 3, 84, ww, wh)
        }
        CALC => {
            let ww = 316;
            let wh = 492.min(c.height - 120);
            (c.width - ww - 96, 78, ww, wh)
        }
        ABOUT => {
            let ww = 468.min(c.width - 60);
            let wh = 446.min(c.height - 130);
            ((c.width - ww) / 2, 86, ww, wh)
        }
        _ => default_geometry(c),
    }
}

/// A window's actual rectangle: default, dragged, or zoomed, always
/// clamped so it can never be lost off the edge of the screen.
fn window_geometry(c: &Canvas, state: &State, app: usize) -> (i32, i32, i32, i32) {
    if state.windows[app].zoomed {
        let ww = (c.width - 72).min(1060);
        let wh = (c.height - 132).clamp(460, 660);
        return ((c.width - ww) / 2, 50, ww, wh);
    }
    let (x, y, ww, wh) = app_default(c, app);
    let x = (x + state.windows[app].offset.0).clamp(6, (c.width - ww - 6).max(6));
    let y = (y + state.windows[app].offset.1).clamp(40, (c.height - wh - 6).max(40));
    (x, y, ww, wh)
}

/// Centre of the first traffic light; the others follow 22px apart.
fn lights_at(app: usize, x: i32, y: i32) -> (i32, i32) {
    if app == WELCOME {
        (x + 36, y + 36)
    } else {
        (x + 30, y + 28)
    }
}

/// The language pill in the middle of the menu bar: عربي / EN.
fn language_pill(c: &Canvas) -> (i32, i32, i32, i32) {
    (c.width / 2 - 42, 5, 84, 25)
}

const DOCK_ICONS: i32 = 7;
const DOCK_SIZE: i32 = 58;
const DOCK_GAP: i32 = 10;
const DOCK_PAD: i32 = 14;

fn dock_geometry(c: &Canvas) -> (i32, i32, i32, i32) {
    let dw = DOCK_PAD * 2 + DOCK_ICONS * DOCK_SIZE + (DOCK_ICONS - 1) * DOCK_GAP;
    let dh = DOCK_SIZE + DOCK_PAD * 2;
    ((c.width - dw) / 2, c.height - dh - 14, dw, dh)
}

// ---- wallpaper ----------------------------------------------------------------

/// Wallpaper palettes Settings can pick: base gradient, seven pools
/// of colour, two ribbons and their bright core. Same drawing, honest
/// different light -- still no image file anywhere.
const THEMES: [[u32; 12]; 4] = [
    // Flow: indigo, cyan and magenta (the original).
    [
        0x101735, 0x1c0b38, 0x0e7fa8, 0x2450c8, 0x6d28c9, 0xc22a7a, 0xe85d3d, 0x0b4f8a, 0x4b2fa0,
        0x36c5e8, 0xf06ac0, 0x9fe8ff,
    ],
    // Ocean: deep teal into green.
    [
        0x041e26, 0x062b33, 0x0a7d8c, 0x0b5f7a, 0x0e7a5f, 0x12a37a, 0x2bc48a, 0x073f5e, 0x0a5e52,
        0x3fe0c8, 0x59e6a8, 0xc8fff2,
    ],
    // Sunset: plum, coral and amber.
    [
        0x1d0b2e, 0x2e0f1e, 0x7a2a8c, 0xa8326e, 0xd94f3d, 0xf07a2e, 0xf5a623, 0x4a1450, 0x8c2a4a,
        0xffb35c, 0xff7a9e, 0xffe3b3,
    ],
    // Graphite: quiet slate and steel blue.
    [
        0x11141c, 0x171a24, 0x2a3a55, 0x22304a, 0x33415e, 0x3d4a66, 0x54627e, 0x1a2233, 0x28324a,
        0x7d94b8, 0x9db0cc, 0xdbe6f5,
    ],
];

fn wallpaper(c: &Canvas, theme: u8) {
    let p = THEMES[(theme as usize).min(3)];
    let (w, h) = (c.width, c.height);
    c.gradient_rect(0, 0, w, h, Color::hex(p[0]), Color::hex(p[1]));

    // Pools of colour, like a modern abstract wallpaper: cyan and blue
    // on the left, violet and magenta on the right, coral low down.
    // All of it is gradients computed here -- there is no image file.
    c.glow_ellipse(w / 8, h / 6, w * 3 / 5, h / 2, Color::hex(p[2]), 235);
    c.glow_ellipse(w / 3, h / 3, w / 2, h * 3 / 5, Color::hex(p[3]), 200);
    c.glow_ellipse(w * 7 / 8, h / 7, w * 3 / 5, h / 2, Color::hex(p[4]), 235);
    c.glow_ellipse(
        w * 5 / 6,
        h * 3 / 5,
        w / 2,
        h * 3 / 5,
        Color::hex(p[5]),
        215,
    );
    c.glow_ellipse(w * 2 / 3, h + 40, w * 3 / 5, h / 2, Color::hex(p[6]), 200);
    c.glow_ellipse(w / 6, h + 60, w / 2, h / 2, Color::hex(p[7]), 210);
    c.glow_ellipse(w / 2, h / 2, w / 3, h / 3, Color::hex(p[8]), 130);

    // Two luminous ribbons sweeping across, built from many soft
    // ellipses along a curve. This is what gives the glass something
    // interesting to blur.
    for i in 0..=48 {
        let x = w * i / 48;
        let t = i as i64 - 24;
        let y = h * 3 / 4 - (t * t / 6) as i32 - i * 4;
        c.glow_ellipse(x, y, 190, 56, Color::hex(p[9]), 26);
        let y2 = h / 5 + (t * t / 8) as i32 + i * 3;
        c.glow_ellipse(x, y2, 200, 50, Color::hex(p[10]), 20);
    }
    // Bright cores inside the ribbons.
    for i in 0..=48 {
        let x = w * i / 48;
        let t = i as i64 - 24;
        let y = h * 3 / 4 - (t * t / 6) as i32 - i * 4;
        c.glow_ellipse(x, y, 120, 20, Color::hex(p[11]), 16);
    }

    // Gentle vignette top and bottom, so white menu text and the dock
    // always sit on something calm.
    for i in 0..90 {
        c.rect_alpha(
            0,
            i,
            w,
            1,
            Color::hex(0x05050f),
            (90 - i) as u32 * 90 / 90 / 2,
        );
        c.rect_alpha(
            0,
            h - 1 - i,
            w,
            1,
            Color::hex(0x05050f),
            (90 - i) as u32 / 2,
        );
    }
}

fn flow_mark(c: &Canvas, x: i32, y: i32, s: i32) {
    c.flow_mark(x, y, s);
}

// ---- menu bar -----------------------------------------------------------------

/// Status glyphs, drawn as line icons. Decorative for now (no wifi or
/// ACPI driver yet) -- the clock next to them is the real thing.
fn status_icons(c: &Canvas, right: i32) {
    // Control-centre toggles: two pills, knobs at opposite ends.
    let x = right - 24;
    c.rounded_stroke(x, 8, 20, 8, 4, WHITE, 220);
    c.circle(x + 5, 12, 3, WHITE, 255);
    c.rounded_stroke(x, 19, 20, 8, 4, WHITE, 220);
    c.circle(x + 15, 23, 3, WHITE, 255);

    // Magnifier.
    let x = right - 52;
    c.ring(x, 15, 6, 2, WHITE, 240);
    c.line(x + 4, 20, x + 9, 25, 3, WHITE, 240);

    // Wifi fan.
    let x = right - 88;
    c.circle(x, 24, 2, WHITE, 255);
    c.arc_up(x, 24, 7, 2, WHITE, 245);
    c.arc_up(x, 24, 12, 2, WHITE, 245);

    // Battery.
    let x = right - 138;
    c.rounded_stroke(x, 11, 25, 12, 4, WHITE, 200);
    c.rounded_rect(x + 2, 13, 17, 8, 2, WHITE, 235);
    c.rounded_rect(x + 27, 15, 3, 5, 1, WHITE, 180);
}

fn clock_text(state: &State, t: uefi::Time) -> WideBuf {
    let mut s = WideBuf::new();
    let month = (t.month.saturating_sub(1) as usize).min(11);
    if state.arabic {
        s.push(DAYS_AR[weekday(t.year as i32, t.month as i32, t.day as i32)]);
        s.push(" ");
        s.int(t.day as i32);
        s.push(" ");
        s.push(MONTHS_AR[month]);
    } else {
        s.push(DAYS[weekday(t.year as i32, t.month as i32, t.day as i32)]);
        s.push(" ");
        s.int(t.day as i32);
        s.push(" ");
        s.push(MONTHS[month]);
    }
    s.push("   ");
    s.two_digits(t.hour as i32);
    s.push(":");
    s.two_digits(t.minute as i32);
    s
}

fn menu_bar(c: &Canvas, state: &State) {
    let w = c.width;
    // Nearly clear glass: the wallpaper shows through, blurred, the way
    // a current desktop menu bar behaves. No solid strip.
    c.frosted_rect(0, 0, w, 34, 0, Color::hex(0x0b0b1c), 62, 0);
    c.rect_alpha(0, 34, w, 1, WHITE, 26);

    let (app_en, app_ar) = app_title(state.front().unwrap_or(WELCOME));
    let menus = [
        ("File", "ملف"),
        ("Edit", "تحرير"),
        ("View", "عرض"),
        ("Window", "نافذة"),
        ("Help", "مساعدة"),
    ];
    if state.arabic {
        // Mirrored: logo, app and menus run right to left, clock left.
        flow_mark(c, w - 34, 7, 20);
        let mut right = w - 46;
        label_right(c, state, Style::UiBold, right, 7, app_en, app_ar, WHITE);
        right -= label_width(state, Style::UiBold, app_en, app_ar) + 22;
        for (en, ar) in menus {
            label_right(c, state, Style::Ui, right, 7, en, ar, WHITE);
            right -= label_width(state, Style::Ui, en, ar) + 20;
        }
        if let Some(t) = state.clock {
            let s = clock_text(state, t);
            let end = draw_unicode(c, Style::Ui, 18, 7, s.as_slice(), WHITE, true);
            status_icons(c, end + 158);
        }
    } else {
        flow_mark(c, 14, 7, 20);
        let mut x = label(c, state, Style::UiBold, 46, 7, app_en, app_ar, WHITE) + 22;
        for (en, ar) in menus {
            x = label(c, state, Style::Ui, x, 7, en, ar, WHITE) + 20;
        }
        if let Some(t) = state.clock {
            let s = clock_text(state, t);
            let clock_x = w - 18 - unicode_width(Style::Ui, s.as_slice(), false);
            draw_unicode(c, Style::Ui, clock_x, 7, s.as_slice(), WHITE, false);
            status_icons(c, clock_x - 18);
        }
    }

    // Language switch, real and clickable (F2 does the same).
    let (px, py, pw, ph) = language_pill(c);
    c.rounded_rect(px, py, pw, ph, 12, Color::hex(0x060612), 130);
    c.rounded_stroke(px, py, pw, ph, 12, WHITE, 90);
    let (en_color, ar_color) = if state.arabic {
        (FAINT, WHITE)
    } else {
        (WHITE, FAINT)
    };
    draw_str(c, Style::SmallBold, px + 12, py + 5, "EN", en_color, false);
    let ar_w = str_width(Style::SmallBold, "عربي", true);
    draw_str(
        c,
        Style::SmallBold,
        px + pw - 11 - ar_w,
        py + 4,
        "عربي",
        ar_color,
        true,
    );
}

// ---- widgets --------------------------------------------------------------------
//
// Both widgets show real firmware time and a real calendar. They are not
// clickable yet, but nothing in them is invented data.

fn widgets(c: &Canvas, state: &State, x: i32, y: i32, w: i32) {
    let Some(t) = state.clock else { return };
    let (year, month, day) = (t.year as i32, t.month as i32, t.day as i32);

    // Clock.
    c.shadow(x, y, w, 164, 26, 12, 330);
    c.frosted_rect(x, y, w, 164, 26, GLASS_TINT, 76, 180);
    label_box(
        c,
        state,
        Style::SmallBold,
        x + 24,
        w - 48,
        y + 20,
        DAYS_LONG[weekday(year, month, day)],
        DAYS_AR[weekday(year, month, day)],
        accent(state),
    );
    let mut time = TextBuf::new();
    time.two_digits(t.hour as i32);
    time.push(":");
    time.two_digits(t.minute as i32);
    c.text_bytes(&font::DISPLAY, x + 20, y + 38, time.as_bytes(), WHITE);
    let mut date = WideBuf::new();
    date.int(day);
    date.push(" ");
    date.push(if state.arabic {
        MONTHS_AR[((month - 1) as usize).min(11)]
    } else {
        MONTHS_LONG[((month - 1) as usize).min(11)]
    });
    date.push(" ");
    date.int(year);
    let date_w = unicode_width(Style::Ui, date.as_slice(), state.arabic);
    let date_x = if state.arabic {
        x + w - 24 - date_w
    } else {
        x + 24
    };
    draw_unicode(
        c,
        Style::Ui,
        date_x,
        y + 126,
        date.as_slice(),
        MUTED,
        state.arabic,
    );

    // Calendar for the actual month.
    let cy = y + 182;
    let ch = 238;
    c.shadow(x, cy, w, ch, 26, 12, 330);
    c.frosted_rect(x, cy, w, ch, 26, GLASS_TINT, 76, 180);
    label_box(
        c,
        state,
        Style::UiBold,
        x + 24,
        w - 48,
        cy + 18,
        MONTHS_LONG[((month - 1) as usize).min(11)],
        MONTHS_AR[((month - 1) as usize).min(11)],
        WHITE,
    );
    let mut yr = TextBuf::new();
    yr.int(year);
    c.text_bytes(
        &font::UI,
        if state.arabic {
            x + 24
        } else {
            x + w - 24 - bytes_width(&font::UI, yr.as_bytes())
        },
        cy + 18,
        yr.as_bytes(),
        FAINT,
    );

    let cell = (w - 32) / 7;
    let gx = x + 16;
    let day_letters: [&str; 7] = if state.arabic {
        ["ح", "ن", "ث", "ر", "خ", "ج", "س"]
    } else {
        ["S", "M", "T", "W", "T", "F", "S"]
    };
    for (i, letter) in day_letters.iter().enumerate() {
        let cx = gx + cell * i as i32 + cell / 2;
        let lw = str_width(Style::SmallBold, letter, state.arabic);
        draw_str(
            c,
            Style::SmallBold,
            cx - lw / 2,
            cy + 50,
            letter,
            FAINT,
            state.arabic,
        );
    }
    let first = weekday(year, month, 1) as i32;
    for d in 1..=days_in_month(year, month) {
        let slot = first + d - 1;
        let (col, row) = (slot % 7, slot / 7);
        let cx = gx + cell * col + cell / 2;
        let yy = cy + 76 + row * 27;
        if d == day {
            c.circle(cx, yy + 9, 13, accent(state), 255);
            c.ring(cx, yy + 9, 13, 1, WHITE, 90);
        }
        let mut n = TextBuf::new();
        n.int(d);
        let color = if d == day {
            WHITE
        } else if col == 0 || col == 6 {
            FAINT
        } else {
            INK
        };
        c.text_bytes(
            &font::SMALL,
            cx - bytes_width(&font::SMALL, n.as_bytes()) / 2,
            yy,
            n.as_bytes(),
            color,
        );
    }
}

// ---- window ---------------------------------------------------------------------

fn traffic_lights(c: &Canvas, x: i32, y: i32) {
    for (i, (top, bottom)) in [
        (0xff8a80u32, 0xf03a2eu32),
        (0xffd666, 0xf5a623),
        (0x6fe38b, 0x1faf4c),
    ]
    .iter()
    .enumerate()
    {
        let cx = x + i as i32 * 22;
        c.circle(cx, y + 1, 7, Color::hex(0x000000), 70);
        c.rounded_gradient(
            cx - 7,
            y - 7,
            14,
            14,
            7,
            Color::hex(*top),
            Color::hex(*bottom),
        );
        c.ring(cx, y, 7, 1, WHITE, 70);
        c.circle(cx - 2, y - 3, 2, WHITE, 120);
    }
}

/// A small gradient squircle with a simple white symbol -- sidebar icons
/// in the current style, not coloured dots. One size, one radius, and
/// every symbol centred on the same optical box, like the dock icons.
fn sidebar_glyph(c: &Canvas, kind: usize, x: i32, y: i32) {
    let (top, bottom) = [
        (0xffa04du32, 0xe84e1bu32),
        (0x5ac8fa, 0x0a63e8),
        (0xbf5af2, 0x6d28c9),
        (0x30d158, 0x0d8a4c),
    ][kind % 4];
    let s = 28;
    c.rounded_gradient(x, y, s, s, 8, Color::hex(top), Color::hex(bottom));
    let (cx, cy) = (x + s / 2, y + s / 2);
    match kind {
        0 => {
            // House: roof and body in one silhouette.
            c.triangle((cx - 8, cy), (cx + 8, cy), (cx, cy - 8), WHITE, 255);
            c.rounded_rect(cx - 6, cy - 1, 12, 9, 2, WHITE, 255);
            c.rounded_rect(cx - 2, cy + 3, 4, 5, 2, Color::hex(bottom), 255);
        }
        1 => {
            c.ring(cx, cy, 8, 2, WHITE, 255);
            c.circle(cx, cy - 4, 1, WHITE, 255);
            c.line(cx, cy - 1, cx, cy + 5, 3, WHITE, 255);
        }
        2 => {
            c.rounded_stroke(cx - 9, cy - 6, 18, 13, 3, WHITE, 245);
            for i in 0..3 {
                c.rounded_rect(cx - 6 + i * 5, cy - 3, 3, 2, 1, WHITE, 255);
            }
            c.rounded_rect(cx - 4, cy + 2, 9, 2, 1, WHITE, 255);
        }
        _ => {
            c.line(cx - 8, cy + 6, cx - 3, cy + 1, 3, WHITE, 255);
            c.line(cx - 3, cy + 1, cx + 1, cy + 4, 3, WHITE, 255);
            c.line(cx + 1, cy + 4, cx + 7, cy - 6, 3, WHITE, 255);
            c.circle(cx + 7, cy - 6, 2, WHITE, 255);
        }
    }
    c.rounded_stroke(x, y, s, s, 8, WHITE, 80);
}

#[allow(clippy::too_many_arguments)]
fn sidebar_item(
    c: &Canvas,
    state: &State,
    kind: usize,
    x: i32,
    y: i32,
    w: i32,
    en: &str,
    ar: &str,
    selected: bool,
) {
    if selected {
        // Translucent selection with a rim, not a solid blue slab.
        c.rounded_rect(x, y, w, 40, 12, WHITE, 42);
        c.rounded_stroke(x, y, w, 40, 12, WHITE, 70);
    }
    let style = if selected { Style::UiBold } else { Style::Ui };
    let color = if selected { WHITE } else { MUTED };
    if state.arabic {
        sidebar_glyph(c, kind, x + w - 36, y + 6);
        label_right(c, state, style, x + w - 46, y + 10, en, ar, color);
    } else {
        sidebar_glyph(c, kind, x + 8, y + 6);
        label(c, state, style, x + 46, y + 10, en, ar, color);
    }
}

fn chip(c: &Canvas, state: &State, x: i32, y: i32, en: &str, ar: &str) -> i32 {
    let w = label_width(state, Style::Small, en, ar) + 24;
    c.rounded_rect(x, y, w, 27, 13, WHITE, 30);
    c.rounded_stroke(x, y, w, 27, 13, WHITE, 62);
    label(
        c,
        state,
        Style::Small,
        x + 12,
        y + 5,
        en,
        ar,
        Color::hex(0xd8d8e4),
    );
    w
}

fn welcome_window(c: &Canvas, state: &State, x: i32, y: i32, ww: i32, wh: i32) {
    let sidebar_w = 198;

    c.shadow(x, y, ww, wh, 28, 18, 430);
    c.frosted_rect(x, y, ww, wh, 28, GLASS_TINT, 122, 200);

    // Floating glass sidebar, inset from the window edge.
    let (sx, sy) = (x + 12, y + 12);
    let sh = wh - 24;
    c.frosted_rect(sx, sy, sidebar_w, sh, 22, Color::hex(0x2a2a44), 66, 160);

    traffic_lights(c, sx + 24, sy + 24);

    // Search pill (shape only until there is something to search).
    c.rounded_rect(
        sx + 14,
        sy + 48,
        sidebar_w - 28,
        36,
        18,
        Color::hex(0x060612),
        80,
    );
    c.rounded_stroke(sx + 14, sy + 48, sidebar_w - 28, 36, 18, WHITE, 56);
    c.ring(sx + 34, sy + 65, 6, 2, FAINT, 230);
    c.line(sx + 38, sy + 70, sx + 43, sy + 75, 3, FAINT, 230);
    label_box(
        c,
        state,
        Style::Ui,
        sx + 50,
        sidebar_w - 78,
        sy + 57,
        "Search",
        "بحث",
        FAINT,
    );

    label_box(
        c,
        state,
        Style::SmallBold,
        sx + 18,
        sidebar_w - 36,
        sy + 106,
        "FLOW OS",
        "FLOW OS",
        FAINT,
    );
    for (i, (en, ar)) in [
        ("Welcome", "الترحيب"),
        ("About", "حول النظام"),
        ("Keyboard", "لوحة المفاتيح"),
        ("Roadmap", "الخطة"),
    ]
    .iter()
    .enumerate()
    {
        sidebar_item(
            c,
            state,
            i,
            sx + 10,
            sy + 130 + i as i32 * 46,
            sidebar_w - 20,
            en,
            ar,
            i == 0,
        );
    }

    // Where the project actually is, of the seven milestones in PLAN.md.
    let my = sy + sh - 152;
    c.rounded_rect(sx + 10, my, sidebar_w - 20, 76, 18, WHITE, 20);
    c.rounded_stroke(sx + 10, my, sidebar_w - 20, 76, 18, WHITE, 44);
    label_box(
        c,
        state,
        Style::SmallBold,
        sx + 24,
        sidebar_w - 48,
        my + 13,
        "FLOW OS V1",
        "Flow OS v1",
        accent(state),
    );
    label_box(
        c,
        state,
        Style::Small,
        sx + 24,
        sidebar_w - 48,
        my + 32,
        "Apps and safe writing",
        "برامج وكتابة آمنة",
        MUTED,
    );
    c.rounded_rect(sx + 24, my + 58, sidebar_w - 48, 5, 2, WHITE, 40);
    c.rounded_gradient(
        sx + 24,
        my + 58,
        (sidebar_w - 48) * 5 / 7,
        5,
        2,
        Color::hex(0xffa04d),
        Color::hex(0xe84e1b),
    );

    // Signed-in row at the foot of the sidebar.
    let py = sy + sh - 62;
    c.rounded_rect(sx + 10, py, sidebar_w - 20, 50, 16, WHITE, 24);
    c.rounded_stroke(sx + 10, py, sidebar_w - 20, 50, 16, WHITE, 48);
    c.rounded_gradient(
        sx + 20,
        py + 9,
        32,
        32,
        16,
        Color::hex(0x5ac8fa),
        Color::hex(0x6d28c9),
    );
    c.ring(sx + 36, py + 25, 16, 1, WHITE, 80);
    c.text_centered(&font::UI_BOLD, sx + 36, py + 15, "M", WHITE);
    label_box(
        c,
        state,
        Style::UiBold,
        sx + 62,
        sidebar_w - 84,
        py + 8,
        "the author",
        "المؤلف",
        WHITE,
    );
    label_box(
        c,
        state,
        Style::Small,
        sx + 62,
        sidebar_w - 84,
        py + 29,
        "Local session",
        "جلسة محلية",
        FAINT,
    );

    // Round glass toolbar buttons (shape only for now). They move to
    // the content's left in Arabic, where the mark is not.
    for i in 0..2 {
        let bx = if state.arabic {
            x + sidebar_w + 52 + i * 48
        } else {
            x + ww - 60 - i * 48
        };
        c.frosted_rect(bx, y + 22, 38, 38, 19, Color::hex(0x2a2a44), 60, 170);
        if i == 0 {
            for d in -1..=1 {
                c.circle(bx + 19 + d * 7, y + 41, 2, WHITE, 230);
            }
        } else {
            c.ring(bx + 17, y + 39, 7, 2, WHITE, 230);
            c.line(bx + 22, y + 45, bx + 28, y + 51, 3, WHITE, 230);
        }
    }

    // Content. In Arabic the titles and body sit on the right and read
    // right to left; the window frame itself is not mirrored yet.
    let cx = x + sidebar_w + 52;
    let cw = ww - sidebar_w - 88;
    let mark_x = if state.arabic { cx + cw - 62 } else { cx };
    c.shadow(mark_x, y + 36, 62, 62, 17, 6, 300);
    flow_mark(c, mark_x, y + 36, 62);

    label_box(
        c,
        state,
        Style::Title,
        cx - 2,
        cw + 2,
        y + 112,
        "Welcome to Flow OS",
        "مرحبا بك في Flow OS",
        WHITE,
    );
    label_box(
        c,
        state,
        Style::Ui,
        cx,
        cw,
        y + 166,
        "A small operating system written in Rust,",
        "نظام تشغيل صغير مكتوب بلغة Rust،",
        MUTED,
    );
    label_box(
        c,
        state,
        Style::Ui,
        cx,
        cw,
        y + 189,
        "booting straight from UEFI firmware.",
        "يقلع مباشرة من UEFI.",
        MUTED,
    );

    let chips = [
        ("Rust no_std", "Rust no_std"),
        ("UEFI x86_64", "UEFI x86_64"),
        ("Glass, drawn in code", "زجاج مرسوم بالكود"),
    ];
    if state.arabic {
        let mut right = cx + cw;
        for (en, ar) in chips {
            let w = label_width(state, Style::Small, en, ar) + 24;
            chip(c, state, right - w, y + 224, en, ar);
            right -= w + 9;
        }
    } else {
        let mut chip_x = cx;
        for (en, ar) in chips {
            chip_x += chip(c, state, chip_x, y + 224, en, ar) + 9;
        }
    }

    // Honest status, grouped in one glass card, real resolution included.
    let card_y = y + 272;
    c.rounded_rect(cx, card_y, cw, 112, 18, WHITE, 22);
    c.rounded_stroke(cx, card_y, cw, 112, 18, WHITE, 52);
    let mut display = WideBuf::new();
    display.int(c.width);
    display.push(" x ");
    display.int(c.height);
    display.push(" framebuffer");
    let (files_en, files_ar, files_dot) = if state.fs.is_some() {
        ("FAT disk, safe writing", "قرص FAT وكتابة آمنة", 0x30d158)
    } else {
        ("No FAT volume found", "لا توجد وحدة FAT", 0xff9f0a)
    };
    let (mouse_en, mouse_ar, mouse_dot) = if state.mouse_present {
        ("Ready - drag the windows", "جاهزة - اسحب النوافذ", 0x30d158)
    } else {
        ("No pointer from firmware", "لا توجد فأرة", 0xff9f0a)
    };
    // (name en, name ar, dynamic value, value en, value ar, dot)
    let rows: [(&str, &str, Option<&[u16]>, &str, &str, u32); 3] = [
        (
            "Display",
            "الشاشة",
            Some(display.as_slice()),
            "",
            "",
            0x30d158,
        ),
        ("Files", "الملفات", None, files_en, files_ar, files_dot),
        ("Mouse", "الفأرة", None, mouse_en, mouse_ar, mouse_dot),
    ];
    for (i, (en, ar, dynamic, value_en, value_ar, dot)) in rows.iter().enumerate() {
        let ry = card_y + 10 + i as i32 * 37;
        if i > 0 {
            c.rect_alpha(cx + 18, ry - 5, cw - 36, 1, WHITE, 26);
        }
        if state.arabic {
            c.circle(cx + cw - 22, ry + 11, 4, Color::hex(*dot), 255);
            label_right(c, state, Style::UiBold, cx + cw - 38, ry, en, ar, INK);
            match dynamic {
                Some(text) => {
                    draw_unicode(c, Style::Ui, cx + 20, ry, text, MUTED, false);
                }
                None => {
                    label(c, state, Style::Ui, cx + 20, ry, value_en, value_ar, MUTED);
                }
            }
        } else {
            c.circle(cx + 22, ry + 11, 4, Color::hex(*dot), 255);
            label(c, state, Style::UiBold, cx + 38, ry, en, ar, INK);
            match dynamic {
                Some(text) => {
                    draw_unicode(c, Style::Ui, cx + 176, ry, text, MUTED, false);
                }
                None => {
                    label(c, state, Style::Ui, cx + 176, ry, value_en, value_ar, MUTED);
                }
            }
        }
    }

    // A text field fed by the real keyboard, in the current layout.
    let fy = y + wh - 96;
    label_box(
        c,
        state,
        Style::UiBold,
        cx,
        cw,
        fy - 30,
        "Try the keyboard",
        "جرب لوحة المفاتيح",
        WHITE,
    );
    c.rounded_rect(cx, fy, cw, 44, 14, Color::hex(0x060612), 110);
    c.rounded_stroke(cx, fy, cw, 44, 14, WHITE, 66);
    c.rounded_stroke(cx - 2, fy - 2, cw + 4, 48, 16, accent(state), 150);
    label_box(
        c,
        state,
        Style::Small,
        cx + 2,
        cw - 4,
        fy + 54,
        "F2 switches language    Backspace deletes    Esc clears",
        "F2 يبدل اللغة    الأسهم تحرك المؤشر",
        FAINT,
    );
    if state.front() != Some(WELCOME) {
        text_field(c, state, x, y, ww, wh, false);
    }
}

/// The live part of the welcome window, drawn over the cached desktop
/// on every keystroke so typing stays instant despite all that glass.
/// Arabic is shaped as you type and grows from the right.
fn text_field(c: &Canvas, state: &State, x: i32, y: i32, ww: i32, wh: i32, caret: bool) {
    let cx = x + 198 + 52;
    let cw = ww - 198 - 88;
    let fy = y + wh - 96;
    let typed = &state.typed[..state.typed_len];
    let rtl = arabic::contains_arabic(typed) || (typed.is_empty() && state.arabic);
    let caret_x = if typed.is_empty() {
        label_box(
            c,
            state,
            Style::Ui,
            cx + 16,
            cw - 32,
            fy + 11,
            "Type something...",
            "اكتب شيئا...",
            FAINT,
        );
        if rtl {
            cx + cw - 16
        } else {
            cx + 16
        }
    } else if rtl {
        let w = unicode_width(Style::Ui, typed, true);
        draw_unicode(c, Style::Ui, cx + cw - 16 - w, fy + 11, typed, WHITE, true);
        cx + cw - 19 - w
    } else {
        draw_unicode(c, Style::Ui, cx + 16, fy + 11, typed, WHITE, false) + 3
    };
    if caret && state.caret_on {
        c.rounded_rect(caret_x, fy + 11, 2, 22, 1, accent(state), 255);
    }
}

// ---- Files and Terminal -------------------------------------------------------
//
// Real apps over the firmware's FAT driver (src/fs.rs): the boot
// volume's actual directories and files, read-only. The terminal and
// the file browser share the same filesystem and can both navigate it.

fn app_frame(c: &Canvas, state: &State, app: usize, x: i32, y: i32, ww: i32, wh: i32) {
    c.shadow(x, y, ww, wh, 24, 16, 430);
    c.frosted_rect(x, y, ww, wh, 24, GLASS_TINT, 132, 200);
    let (lx, ly) = lights_at(app, x, y);
    traffic_lights(c, lx, ly);
    let (en, ar) = app_title(app);
    let w = label_width(state, Style::UiBold, en, ar);
    label(
        c,
        state,
        Style::UiBold,
        x + (ww - w) / 2,
        y + 17,
        en,
        ar,
        WHITE,
    );
}

fn size_text(size: u64) -> TextBuf {
    let mut t = TextBuf::new();
    if size < 1024 {
        t.num(size);
        t.push(" B");
    } else if size < 1024 * 1024 {
        t.num(size / 1024);
        t.push(".");
        t.num((size % 1024) * 10 / 1024);
        t.push(" KB");
    } else {
        t.num(size / (1024 * 1024));
        t.push(".");
        t.num((size % (1024 * 1024)) * 10 / (1024 * 1024));
        t.push(" MB");
    }
    t
}

fn load_files(state: &mut State) {
    state.files.preview_on = false;
    state.files.prompt = 0;
    state.files.confirm_delete = false;
    state.files.notice = 0;
    state.files.count = match &state.fs {
        Some(f) => f
            .list(&state.files.cwd, &mut state.files.entries)
            .unwrap_or(0),
        None => 0,
    };
    state.files.loaded = true;
    state.bump();
}

fn files_back(state: &mut State) {
    if state.files.preview_on {
        state.files.preview_on = false;
        state.bump();
    } else if !state.files.cwd.is_root() {
        state.files.cwd.pop();
        load_files(state);
    }
}

fn files_open(state: &mut State, index: usize) {
    if index >= state.files.count {
        return;
    }
    let entry = state.files.entries[index];
    if entry.is_dir {
        if state.files.cwd.push(entry.name()) {
            load_files(state);
        }
        return;
    }
    let mut path = state.files.cwd;
    if !path.push(entry.name()) {
        return;
    }
    state.files.preview_len = match &state.fs {
        Some(f) => f.read(&path, &mut state.files.preview).unwrap_or(0),
        None => 0,
    };
    state.files.preview_name = entry.name;
    state.files.preview_name_len = entry.name_len;
    state.files.preview_size = entry.size;
    state.files.preview_binary = state.files.preview[..state.files.preview_len]
        .iter()
        .any(|&b| b == 0);
    state.files.preview_on = true;
    state.bump();
}

fn files_back_rect(x: i32, y: i32) -> (i32, i32, i32, i32) {
    (x + 18, y + 60, 38, 36)
}

fn files_list_rect(x: i32, y: i32, ww: i32, wh: i32) -> (i32, i32, i32, i32) {
    (x + 18, y + 108, ww - 36, wh - 144)
}

const FILE_ROW: i32 = 40;

fn folder_icon(c: &Canvas, x: i32, y: i32) {
    c.rounded_rect(x, y + 2, 13, 7, 3, Color::hex(0x8ec9f8), 255);
    c.rounded_gradient(
        x,
        y + 5,
        28,
        20,
        4,
        Color::hex(0xbfe3ff),
        Color::hex(0x5ea9ef),
    );
    c.rounded_gradient(
        x,
        y + 10,
        28,
        15,
        4,
        Color::hex(0xffffff),
        Color::hex(0xcfe8ff),
    );
}

fn document_icon(c: &Canvas, x: i32, y: i32) {
    c.rounded_rect(x + 4, y, 20, 26, 4, Color::hex(0xf2f2f7), 255);
    c.triangle(
        (x + 17, y),
        (x + 24, y + 7),
        (x + 17, y + 7),
        Color::hex(0xc7c7d4),
        255,
    );
    for i in 0..3 {
        c.rounded_rect(
            x + 8,
            y + 11 + i * 5,
            12 - i * 3,
            2,
            1,
            Color::hex(0x9a9ab0),
            255,
        );
    }
}

/// UTF-8 to UTF-16 for the preview, so an Arabic text file on the disk
/// reads as Arabic. Invalid bytes become `?` rather than a crash.
fn decode_utf8(bytes: &[u8], out: &mut [u16]) -> usize {
    let (mut i, mut n) = (0, 0);
    while i < bytes.len() && n < out.len() {
        let b = bytes[i];
        let (cp, len) = if b < 0x80 {
            (b as u32, 1)
        } else if b >> 5 == 0b110 && i + 1 < bytes.len() {
            (((b as u32 & 0x1F) << 6) | (bytes[i + 1] as u32 & 0x3F), 2)
        } else if b >> 4 == 0b1110 && i + 2 < bytes.len() {
            (
                ((b as u32 & 0x0F) << 12)
                    | ((bytes[i + 1] as u32 & 0x3F) << 6)
                    | (bytes[i + 2] as u32 & 0x3F),
                3,
            )
        } else {
            (b'?' as u32, 1)
        };
        if cp != 0xFEFF {
            out[n] = if cp == b'\t' as u32 {
                b' ' as u16
            } else {
                cp as u16
            };
            n += 1;
        }
        i += len;
    }
    n
}

fn files_window(c: &Canvas, state: &State, x: i32, y: i32, ww: i32, wh: i32) {
    app_frame(c, state, FILES, x, y, ww, wh);
    let files = &state.files;

    // Back button, the real path, and buttons that really act.
    let (bx, by, bw, bh) = files_back_rect(x, y);
    let can_back = files.preview_on || !files.cwd.is_root();
    c.rounded_rect(bx, by, bw, bh, 12, WHITE, if can_back { 36 } else { 14 });
    c.rounded_stroke(bx, by, bw, bh, 12, WHITE, 56);
    let chevron = if can_back { WHITE } else { FAINT };
    c.line(bx + 23, by + 10, bx + 15, by + 18, 3, chevron, 240);
    c.line(bx + 15, by + 18, bx + 23, by + 26, 3, chevron, 240);

    let pill_x = bx + bw + 10;
    let pill_w = ww - (pill_x - x) - apps::FILES_BUTTONS_W - 28;
    c.rounded_rect(pill_x, by, pill_w, bh, 12, Color::hex(0x060612), 90);
    c.rounded_stroke(pill_x, by, pill_w, bh, 12, WHITE, 50);
    let mut path = [0u16; 168];
    let mut path_len = files.cwd.display(&mut path);
    if files.preview_on {
        if path_len > 1 && path_len < path.len() {
            path[path_len] = b'/' as u16;
            path_len += 1;
        }
        for &ch in &files.preview_name[..files.preview_name_len] {
            if path_len < path.len() {
                path[path_len] = ch;
                path_len += 1;
            }
        }
    }
    draw_unicode(
        c,
        Style::Ui,
        pill_x + 14,
        by + 8,
        &path[..path_len],
        INK,
        false,
    );
    apps::files_buttons(c, state, x, y, ww);

    let (lx, ly, lw, lh) = files_list_rect(x, y, ww, wh);
    c.rounded_rect(lx, ly, lw, lh, 18, Color::hex(0x0a0a18), 120);
    c.rounded_stroke(lx, ly, lw, lh, 18, WHITE, 46);

    if state.fs.is_none() {
        label_box(
            c,
            state,
            Style::Ui,
            lx + 22,
            lw - 44,
            ly + 24,
            "No FAT volume was found to read.",
            "لم يتم العثور على وحدة FAT.",
            MUTED,
        );
    } else if files.preview_on {
        if files.preview_binary {
            label_box(
                c,
                state,
                Style::Ui,
                lx + 22,
                lw - 44,
                ly + 24,
                "Binary file - no text preview.",
                "ملف ثنائي، لا توجد معاينة نصية.",
                MUTED,
            );
        } else {
            let max_lines = ((lh - 28) / 23).max(1) as usize;
            let mut row = 0;
            for raw in files.preview[..files.preview_len].split(|&b| b == b'\n') {
                if row >= max_lines {
                    break;
                }
                let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
                let mut wide = [0u16; 160];
                let mut n = decode_utf8(raw, &mut wide);
                let rtl = arabic::contains_arabic(&wide[..n]);
                while n > 0 && unicode_width(Style::Ui, &wide[..n], rtl) > lw - 44 {
                    n -= 1;
                }
                let w = unicode_width(Style::Ui, &wide[..n], rtl);
                let tx = if rtl { lx + lw - 22 - w } else { lx + 22 };
                draw_unicode(
                    c,
                    Style::Ui,
                    tx,
                    ly + 16 + row as i32 * 23,
                    &wide[..n],
                    INK,
                    rtl,
                );
                row += 1;
            }
        }
    } else if files.count == 0 {
        label_box(
            c,
            state,
            Style::Ui,
            lx + 22,
            lw - 44,
            ly + 24,
            "This folder is empty.",
            "هذا المجلد فارغ.",
            MUTED,
        );
    } else {
        let visible = ((lh - 12) / FILE_ROW).max(1) as usize;
        for (i, entry) in files.entries[..files.count.min(visible)].iter().enumerate() {
            let ry = ly + 6 + i as i32 * FILE_ROW;
            if i % 2 == 0 {
                c.rounded_rect(lx + 6, ry, lw - 12, FILE_ROW, 10, WHITE, 14);
            }
            if entry.is_dir {
                folder_icon(c, lx + 18, ry + 7);
            } else {
                document_icon(c, lx + 18, ry + 7);
            }
            draw_unicode(c, Style::Ui, lx + 58, ry + 10, entry.name(), WHITE, false);
            if entry.is_dir {
                label_right(
                    c,
                    state,
                    Style::Small,
                    lx + lw - 40,
                    ry + 12,
                    "Folder",
                    "مجلد",
                    FAINT,
                );
                c.line(lx + lw - 28, ry + 14, lx + lw - 21, ry + 20, 3, FAINT, 220);
                c.line(lx + lw - 21, ry + 20, lx + lw - 28, ry + 26, 3, FAINT, 220);
            } else {
                let size = size_text(entry.size);
                c.text_bytes(
                    &font::SMALL,
                    lx + lw - 20 - bytes_width(&font::SMALL, size.as_bytes()),
                    ry + 12,
                    size.as_bytes(),
                    FAINT,
                );
            }
        }
    }

    // Footer: what this really is, so nobody expects NTFS yet.
    let mut footer = WideBuf::new();
    if files.preview_on {
        let size = size_text(files.preview_size);
        for &b in size.as_bytes() {
            footer.push(if b == b' ' { " " } else { "" });
            if footer.len < footer.buf.len() && b != b' ' {
                footer.buf[footer.len] = b as u16;
                footer.len += 1;
            }
        }
    } else {
        footer.int(files.count as i32);
        footer.push(if state.arabic { " عنصر" } else { " items" });
    }
    footer.push(if state.arabic {
        "  ·  وحدة إقلاع EFI/FAT"
    } else {
        "  -  EFI/FAT boot volume"
    });
    let fw = unicode_width(Style::Small, footer.as_slice(), state.arabic);
    draw_unicode(
        c,
        Style::Small,
        x + (ww - fw) / 2,
        y + wh - 28,
        footer.as_slice(),
        FAINT,
        state.arabic,
    );
    apps::files_overlay(c, state, x, y, ww, wh);
}

// ---- terminal -----------------------------------------------------------------

struct LineBuf {
    bytes: [u8; 92],
    len: usize,
}

impl LineBuf {
    fn new() -> Self {
        LineBuf {
            bytes: [0; 92],
            len: 0,
        }
    }
    fn push(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if self.len < self.bytes.len() {
                self.bytes[self.len] = b;
                self.len += 1;
            }
        }
    }
    fn str(&mut self, s: &str) {
        self.push(s.as_bytes());
    }
    fn pad_to(&mut self, n: usize) {
        while self.len < n.min(self.bytes.len()) {
            self.push(b" ");
        }
    }
}

fn term_push(t: &mut Terminal, kind: u8, bytes: &[u8]) {
    if t.count == t.lines.len() {
        t.lines.copy_within(1.., 0);
        t.count -= 1;
    }
    let mut line = TermLine {
        bytes: [0; 92],
        len: 0,
        kind,
    };
    line.len = bytes.len().min(92);
    line.bytes[..line.len].copy_from_slice(&bytes[..line.len]);
    t.lines[t.count] = line;
    t.count += 1;
}

fn term_prompt(t: &Terminal, out: &mut [u8; 112]) -> usize {
    let mut n = 0;
    for &b in b"flow:" {
        out[n] = b;
        n += 1;
    }
    let mut path = [0u8; 96];
    let path_len = t.cwd.display_ascii(&mut path);
    for &b in &path[..path_len] {
        if n < out.len() - 4 {
            out[n] = b;
            n += 1;
        }
    }
    for &b in b" $ " {
        out[n] = b;
        n += 1;
    }
    n
}

fn term_error(state: &mut State, message: &str, arg: &[u8]) {
    let mut line = LineBuf::new();
    line.str(message);
    line.push(arg);
    term_push(&mut state.term, 2, &line.bytes[..line.len]);
}

fn term_note(state: &mut State, message: &str, arg: &[u8]) {
    let mut line = LineBuf::new();
    line.str(message);
    line.push(arg);
    term_push(&mut state.term, 0, &line.bytes[..line.len]);
}

/// A new entry in `cwd` from a typed ASCII name: one segment only, so
/// a name can never smuggle in a path, and validated by the same rules
/// the write guard applies.
fn child_path(cwd: &fs::Path, name: &[u8]) -> Option<fs::Path> {
    if name.is_empty() || name.len() > fs::MAX_NAME {
        return None;
    }
    let mut wide = [0u16; fs::MAX_NAME];
    for (i, &b) in name.iter().enumerate() {
        wide[i] = b as u16;
    }
    if !fs::valid_name(&wide[..name.len()]) {
        return None;
    }
    let mut path = *cwd;
    path.push(&wide[..name.len()]).then_some(path)
}

fn term_list(state: &mut State, path: &fs::Path) {
    let mut entries = [fs::Entry::empty(); fs::MAX_ENTRIES];
    let count = match &state.fs {
        Some(f) => f.list(path, &mut entries),
        None => None,
    };
    let Some(count) = count else {
        term_push(&mut state.term, 2, b"ls: no FAT volume to read");
        return;
    };
    if count == 0 {
        term_push(&mut state.term, 3, b"(empty)");
        return;
    }
    for entry in &entries[..count] {
        let mut name = [0u8; fs::MAX_NAME];
        let name_len = entry.name_ascii(&mut name);
        let mut line = LineBuf::new();
        line.push(&name[..name_len]);
        if entry.is_dir {
            line.str("/");
            line.pad_to(30);
            line.str("folder");
            term_push(&mut state.term, 4, &line.bytes[..line.len]);
        } else {
            line.pad_to(30);
            line.push(size_text(entry.size).as_bytes());
            term_push(&mut state.term, 0, &line.bytes[..line.len]);
        }
    }
}

fn run_command(state: &mut State, input: &[u8]) {
    let input = input.trim_ascii();
    if input.is_empty() {
        return;
    }
    let (command, arg) = match input.iter().position(|&b| b == b' ') {
        Some(i) => (&input[..i], input[i + 1..].trim_ascii()),
        None => (input, &input[input.len()..]),
    };
    match command {
        b"help" => {
            for line in [
                "Commands:",
                "  ls [folder]     list real files on the FAT boot volume",
                "  cd <folder>     change folder   (cd .. goes up, cd / root)",
                "  cat <file>      print a text file",
                "  pwd             where you are",
                "  echo <text>     print text",
                "  time / date     firmware clock",
                "  lang ar|en      switch the interface language",
                "  mkdir <name>    make a folder here",
                "  write <f> <t>   save text to a file here",
                "  about  clear  exit",
                "Writing is guarded: EFI and .efi files are off limits.",
            ] {
                term_push(&mut state.term, 0, line.as_bytes());
            }
        }
        b"about" | b"ver" | b"uname" => {
            term_push(
                &mut state.term,
                0,
                b"Flow OS - a small original OS in Rust, booting from UEFI.",
            );
            term_push(
                &mut state.term,
                3,
                b"Mac-inspired desktop, Arabic and English, real FAT files.",
            );
            term_push(
                &mut state.term,
                3,
                b"Not macOS, not Windows. Kernel and Windows apps are later.",
            );
            if let Some(f) = &state.fs {
                let mut line = LineBuf::new();
                line.str("FAT volumes offered by firmware: ");
                let mut n = TextBuf::new();
                n.num(f.volumes as u64);
                line.push(n.as_bytes());
                line.str(" (boot volume mounted)");
                term_push(&mut state.term, 3, &line.bytes[..line.len]);
            }
        }
        b"clear" => state.term.count = 0,
        b"echo" => term_push(&mut state.term, 0, arg),
        b"whoami" => term_push(&mut state.term, 0, b"flow"),
        b"pwd" => {
            let mut path = [0u8; 96];
            let n = state.term.cwd.display_ascii(&mut path);
            term_push(&mut state.term, 0, &path[..n]);
        }
        b"time" | b"date" => match state.clock {
            Some(t) => {
                let mut line = LineBuf::new();
                if command == b"date" {
                    line.str(DAYS[weekday(t.year as i32, t.month as i32, t.day as i32)]);
                    line.str(" ");
                    let mut d = TextBuf::new();
                    d.int(t.day as i32);
                    line.push(d.as_bytes());
                    line.str(" ");
                    line.str(MONTHS_LONG[((t.month - 1) as usize).min(11)]);
                    line.str(" ");
                    let mut yr = TextBuf::new();
                    yr.int(t.year as i32);
                    line.push(yr.as_bytes());
                    line.str("  ");
                }
                let mut clock = TextBuf::new();
                clock.two_digits(t.hour as i32);
                clock.push(":");
                clock.two_digits(t.minute as i32);
                clock.push(":");
                clock.two_digits(t.second as i32);
                line.push(clock.as_bytes());
                term_push(&mut state.term, 0, &line.bytes[..line.len]);
            }
            None => term_push(&mut state.term, 2, b"no firmware clock"),
        },
        b"lang" => match arg {
            b"ar" | b"arabic" => {
                state.arabic = true;
                apps::save_settings(state);
                term_push(&mut state.term, 0, b"Interface language: Arabic");
            }
            b"en" | b"english" => {
                state.arabic = false;
                apps::save_settings(state);
                term_push(&mut state.term, 0, b"Interface language: English");
            }
            _ => term_push(&mut state.term, 2, b"usage: lang ar|en"),
        },
        b"exit" | b"close" => {
            state.windows[TERMINAL].visible = false;
            state.windows[TERMINAL].running = false;
        }
        b"ls" | b"dir" => {
            if arg.is_empty() {
                let cwd = state.term.cwd;
                term_list(state, &cwd);
            } else {
                let resolved = state
                    .fs
                    .as_ref()
                    .and_then(|f| f.resolve(&state.term.cwd, arg));
                match resolved {
                    Some((path, entry)) => match entry {
                        Some(e) if !e.is_dir => {
                            let mut line = LineBuf::new();
                            line.push(arg);
                            line.pad_to(30);
                            line.push(size_text(e.size).as_bytes());
                            term_push(&mut state.term, 0, &line.bytes[..line.len]);
                        }
                        _ => term_list(state, &path),
                    },
                    None => term_error(state, "ls: no such folder: ", arg),
                }
            }
        }
        b"cd" => {
            if arg.is_empty() {
                state.term.cwd = fs::Path::root();
                return;
            }
            let resolved = state
                .fs
                .as_ref()
                .and_then(|f| f.resolve(&state.term.cwd, arg));
            match resolved {
                Some((path, entry)) => {
                    if entry.map_or(true, |e| e.is_dir) {
                        state.term.cwd = path;
                    } else {
                        term_error(state, "cd: not a folder: ", arg);
                    }
                }
                None => term_error(state, "cd: no such folder: ", arg),
            }
        }
        b"cat" | b"type" => {
            if arg.is_empty() {
                term_push(&mut state.term, 2, b"usage: cat <file>");
                return;
            }
            let resolved = state
                .fs
                .as_ref()
                .and_then(|f| f.resolve(&state.term.cwd, arg));
            let Some((path, Some(entry))) = resolved else {
                term_error(state, "cat: no such file: ", arg);
                return;
            };
            if entry.is_dir {
                term_error(state, "cat: that is a folder: ", arg);
                return;
            }
            let mut data = [0u8; 4096];
            let n = state
                .fs
                .as_ref()
                .and_then(|f| f.read(&path, &mut data))
                .unwrap_or(0);
            if data[..n].iter().any(|&b| b == 0) {
                term_error(state, "cat: binary file: ", arg);
                return;
            }
            for raw in data[..n].split(|&b| b == b'\n') {
                let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
                let mut line = LineBuf::new();
                // The terminal is a Latin console; Arabic files read
                // properly in the Files preview.
                let mut wide = [0u16; 160];
                let count = decode_utf8(raw, &mut wide);
                for &ch in &wide[..count] {
                    line.push(&[if (0x20..=0x7e).contains(&ch) {
                        ch as u8
                    } else {
                        b'?'
                    }]);
                }
                term_push(&mut state.term, 0, &line.bytes[..line.len]);
            }
            if entry.size > n as u64 {
                term_push(&mut state.term, 3, b"... (first 4 KB shown)");
            }
        }
        b"mkdir" => {
            let done = child_path(&state.term.cwd, arg)
                .and_then(|path| state.fs.as_ref().map(|f| f.create_dir(&path)));
            match done {
                Some(true) => {
                    load_files(state);
                    term_note(state, "created folder ", arg);
                }
                _ => term_error(state, "mkdir: cannot create (exists or protected): ", arg),
            }
        }
        b"write" => {
            let (name, text) = match arg.iter().position(|&b| b == b' ') {
                Some(i) => (&arg[..i], arg[i + 1..].trim_ascii()),
                None => (arg, &arg[arg.len()..]),
            };
            let mut data = [0u8; 160];
            let n = text.len().min(158);
            data[..n].copy_from_slice(&text[..n]);
            data[n] = b'\n';
            let done = child_path(&state.term.cwd, name).and_then(|path| {
                state
                    .fs
                    .as_ref()
                    .map(|f| f.write_file(&path, &data[..n + 1]))
            });
            match done {
                Some(true) => {
                    load_files(state);
                    term_note(state, "saved ", name);
                }
                _ => term_error(state, "write: refused (protected or bad name): ", name),
            }
        }
        _ => {
            term_error(state, "flow: command not found: ", command);
            term_push(&mut state.term, 3, b"Type 'help' to see what works.");
        }
    }
}

fn term_submit(state: &mut State) {
    let input = state.term.input;
    let len = state.term.input_len;
    let mut prompt = [0u8; 112];
    let prompt_len = term_prompt(&state.term, &mut prompt);
    let mut line = LineBuf::new();
    line.push(&prompt[..prompt_len]);
    line.push(&input[..len]);
    term_push(&mut state.term, 1, &line.bytes[..line.len]);
    if !input[..len].trim_ascii().is_empty() {
        let t = &mut state.term;
        if t.history_count == t.history.len() {
            t.history.copy_within(1.., 0);
            t.history_lens.copy_within(1.., 0);
            t.history_count -= 1;
        }
        t.history[t.history_count] = input;
        t.history_lens[t.history_count] = len;
        t.history_count += 1;
    }
    state.term.input_len = 0;
    state.term.cursor = 0;
    state.term.history_pos = -1;
    run_command(state, &input[..len]);
    state.bump();
}

fn term_content(x: i32, y: i32, ww: i32, wh: i32) -> (i32, i32, i32, i32) {
    (x + 14, y + 56, ww - 28, wh - 70)
}

fn terminal_window(c: &Canvas, state: &State, x: i32, y: i32, ww: i32, wh: i32) {
    app_frame(c, state, TERMINAL, x, y, ww, wh);
    let (cx, cy, cw, ch) = term_content(x, y, ww, wh);
    // Opaque, so the live input row can repaint itself without
    // re-blurring the whole desktop on every keystroke.
    c.rounded_rect(cx, cy, cw, ch, 16, Color::hex(0x090911), 255);
    c.rounded_stroke(cx, cy, cw, ch, 16, WHITE, 46);

    let rows = ((ch - 20) / 20).max(2) as usize;
    let shown = state.term.count.min(rows - 1);
    let start = state.term.count - shown;
    let max_chars = ((cw - 32) / 8).max(10) as usize;
    for (i, line) in state.term.lines[start..state.term.count].iter().enumerate() {
        let color = match line.kind {
            1 => WHITE,
            2 => Color::hex(0xff8a80),
            3 => FAINT,
            4 => Color::hex(0x7dc4ff),
            _ => Color::hex(0xd6d6e2),
        };
        c.text_bytes(
            &font::MONO,
            cx + 16,
            cy + 12 + i as i32 * 20,
            &line.bytes[..line.len.min(max_chars)],
            color,
        );
    }
    if state.front() != Some(TERMINAL) {
        term_input(c, state, x, y, ww, wh, false);
    }
}

/// Prompt, input and caret -- repainted alone while typing.
fn term_input(c: &Canvas, state: &State, x: i32, y: i32, ww: i32, wh: i32, caret: bool) {
    let (cx, cy, cw, ch) = term_content(x, y, ww, wh);
    let rows = ((ch - 20) / 20).max(2) as usize;
    let shown = state.term.count.min(rows - 1);
    let ry = cy + 12 + shown as i32 * 20;
    c.fill_rect(cx + 3, ry - 2, cw - 6, 22, Color::hex(0x090911));

    let mut prompt = [0u8; 112];
    let prompt_len = term_prompt(&state.term, &mut prompt);
    let max_chars = ((cw - 32) / 8).max(10) as usize;
    let room = max_chars.saturating_sub(prompt_len).max(8);
    let offset = state.term.input_len.saturating_sub(room);
    let px = c.text_bytes(
        &font::MONO,
        cx + 16,
        ry,
        &prompt[..prompt_len.min(max_chars)],
        Color::hex(0x5ee07a),
    );
    c.text_bytes(
        &font::MONO,
        px,
        ry,
        &state.term.input[offset..state.term.input_len],
        WHITE,
    );
    if caret && state.caret_on {
        let at = state.term.cursor.saturating_sub(offset) as i32;
        c.rounded_rect(px + at * 8, ry + 1, 8, 18, 2, accent(state), 200);
    }
}

// ---- dock ---------------------------------------------------------------------
//
// Original squircle icons drawn from gradients and simple symbols.
// Every slot launches a real window; apps that do not exist yet
// (browser, music, photos, messages) are not drawn at all.

fn squircle(c: &Canvas, x: i32, y: i32, s: i32, top: u32, bottom: u32) {
    c.shadow(x, y, s, s, 15, 4, 260);
    c.rounded_gradient(x, y, s, s, 15, Color::hex(top), Color::hex(bottom));
}

/// Every dock icon follows one grid: the same squircle and radius, a
/// bold symbol centred in the same ~36px optical box, nothing drawn
/// past the tile's corners, and the same rim drawn last, on top.
/// Every icon here opens a real app -- the browser, music, photos and
/// messages drawings left the dock when v1 made honesty the layout.
fn dock_icon(c: &Canvas, index: usize, x: i32, y: i32, s: i32) {
    let (cx, cy) = (x + s / 2, y + s / 2);
    match index {
        0 => {
            c.shadow(x, y, s, s, 15, 4, 260);
            flow_mark(c, x, y, s);
            return;
        }
        1 => {
            // Files: a folder, tab at the back, front flap over it.
            squircle(c, x, y, s, 0x3fa9f5, 0x0a4fd6);
            c.rounded_rect(cx - 18, cy - 15, 17, 9, 4, Color::hex(0x8ec9f8), 255);
            c.rounded_gradient(
                cx - 18,
                cy - 11,
                36,
                26,
                5,
                Color::hex(0xbfe3ff),
                Color::hex(0x7dbcf5),
            );
            c.rounded_gradient(
                cx - 18,
                cy - 5,
                36,
                20,
                5,
                Color::hex(0xffffff),
                Color::hex(0xcfe8ff),
            );
        }
        2 => {
            // Editor: a page with lines and a pencil across it.
            squircle(c, x, y, s, 0xffc24d, 0xf07a1e);
            c.rounded_rect(cx - 15, cy - 18, 27, 36, 4, WHITE, 255);
            for i in 0..4 {
                c.rounded_rect(
                    cx - 10,
                    cy - 12 + i * 7,
                    17 - i * 2,
                    3,
                    1,
                    Color::hex(0xb9b9c6),
                    255,
                );
            }
            c.line(
                cx + 2,
                cy + 16,
                cx + 17,
                cy + 1,
                7,
                Color::hex(0x5b21b6),
                255,
            );
            c.line(
                cx + 17,
                cy + 1,
                cx + 19,
                cy - 2,
                7,
                Color::hex(0xffd6a0),
                255,
            );
            c.circle(cx + 2, cy + 16, 3, Color::hex(0x2a2a3a), 255);
        }
        3 => {
            // Terminal: just the prompt, large and centred.
            squircle(c, x, y, s, 0x3a3f4b, 0x101218);
            c.line(cx - 14, cy - 9, cx - 4, cy, 5, WHITE, 255);
            c.line(cx - 4, cy, cx - 14, cy + 9, 5, WHITE, 255);
            c.line(
                cx + 3,
                cy + 9,
                cx + 15,
                cy + 9,
                5,
                Color::hex(0x30d158),
                255,
            );
        }
        4 => {
            // Calculator: a display over a key grid.
            squircle(c, x, y, s, 0x2c2c38, 0x12121a);
            c.rounded_rect(cx - 16, cy - 18, 32, 11, 3, Color::hex(0xd8f3dc), 255);
            for row in 0..3 {
                for col in 0..4 {
                    let color = if col == 3 { 0xff7a3c } else { 0x4a4a5c };
                    c.circle(
                        cx - 12 + col * 8,
                        cy + 1 + row * 8,
                        3,
                        Color::hex(color),
                        255,
                    );
                }
            }
        }
        5 => {
            // Settings: a gear whose teeth actually read as teeth.
            squircle(c, x, y, s, 0x565664, 0x23232e);
            for (dx, dy) in [
                (0, -15),
                (0, 15),
                (-15, 0),
                (15, 0),
                (-11, -11),
                (11, 11),
                (-11, 11),
                (11, -11),
            ] {
                c.circle(cx + dx, cy + dy, 4, Color::hex(0xd2d2dc), 255);
            }
            c.circle(cx, cy, 14, Color::hex(0xd2d2dc), 255);
            c.circle(cx, cy, 6, Color::hex(0x33333f), 255);
            c.ring(cx, cy, 6, 1, WHITE, 70);
        }
        _ => {
            // About: an i in a ring.
            squircle(c, x, y, s, 0x5ac8fa, 0x2450c8);
            c.ring(cx, cy, 17, 3, WHITE, 255);
            c.circle(cx, cy - 8, 3, WHITE, 255);
            c.rounded_rect(cx - 2, cy - 2, 5, 13, 2, WHITE, 255);
        }
    }
    c.rounded_stroke(x, y, s, s, 15, WHITE, 90);
}

/// Dock slot to app. One table, so drawing and clicking never disagree.
const DOCK_APPS: [usize; 7] = [WELCOME, FILES, EDITOR, TERMINAL, CALC, SETTINGS, ABOUT];

fn dock(c: &Canvas, state: &State) {
    let (x, y, dw, dh) = dock_geometry(c);
    c.shadow(x, y, dw, dh, 30, 10, 400);
    c.frosted_rect(x, y, dw, dh, 30, GLASS_TINT, 66, 210);
    for (i, &app) in DOCK_APPS.iter().enumerate() {
        let ix = x + DOCK_PAD + i as i32 * (DOCK_SIZE + DOCK_GAP);
        dock_icon(c, i, ix, y + DOCK_PAD, DOCK_SIZE);
        if state.windows[app].running {
            c.circle(ix + DOCK_SIZE / 2, y + dh - 7, 2, WHITE, 230);
        }
    }
}

fn pointer(c: &Canvas, state: &State) {
    let (x, y) = state.pointer;
    c.triangle(
        (x - 1, y),
        (x - 1, y + 23),
        (x + 17, y + 16),
        Color::hex(0x000000),
        90,
    );
    c.triangle(
        (x - 1, y - 1),
        (x - 1, y + 22),
        (x + 16, y + 15),
        WHITE,
        255,
    );
    c.triangle(
        (x + 5, y + 14),
        (x + 10, y + 25),
        (x + 15, y + 22),
        WHITE,
        255,
    );
    c.triangle(
        (x + 1, y + 1),
        (x + 1, y + 19),
        (x + 13, y + 14),
        Color::hex(0x111114),
        255,
    );
    c.triangle(
        (x + 6, y + 13),
        (x + 10, y + 22),
        (x + 13, y + 20),
        Color::hex(0x111114),
        255,
    );
}

// ---- pointer input --------------------------------------------------------------

fn inside(px: i32, py: i32, x: i32, y: i32, w: i32, h: i32) -> bool {
    px >= x && px < x + w && py >= y && py < y + h
}

fn handle_press(c: &Canvas, state: &mut State) {
    let (px, py) = state.pointer;

    // Language pill first: it sits in the menu bar, above everything.
    let (lx, ly, lw, lh) = language_pill(c);
    if inside(px, py, lx, ly, lw, lh) {
        state.arabic = !state.arabic;
        apps::save_settings(state);
        state.bump();
        return;
    }

    // The dock is drawn on top, so it gets the next claim on a click.
    let (dx, dy, _, _) = dock_geometry(c);
    for (icon, &app) in DOCK_APPS.iter().enumerate() {
        let ix = dx + DOCK_PAD + icon as i32 * (DOCK_SIZE + DOCK_GAP);
        if inside(px, py, ix, dy + DOCK_PAD, DOCK_SIZE, DOCK_SIZE) {
            if app == FILES && !state.windows[FILES].running {
                load_files(state);
            }
            if app == EDITOR {
                apps::editor_ensure(state);
            }
            state.focus(app);
            return;
        }
    }

    // Windows, front to back. A click focuses before it does anything.
    let z = state.z;
    for app in z.iter().rev().copied() {
        if !state.windows[app].visible {
            continue;
        }
        let (x, y, ww, wh) = window_geometry(c, state, app);
        if !inside(px, py, x, y, ww, wh) {
            continue;
        }
        state.focus(app);

        // Traffic lights: close, minimise, zoom. All three are real,
        // on every window.
        let (gx, gy) = lights_at(app, x, y);
        for i in 0..3 {
            let bx = gx + i * 22;
            if (px - bx) * (px - bx) + (py - gy) * (py - gy) <= 12 * 12 {
                match i {
                    0 => {
                        state.windows[app].visible = false;
                        state.windows[app].running = false;
                    }
                    1 => state.windows[app].visible = false,
                    _ => state.windows[app].zoomed = !state.windows[app].zoomed,
                }
                state.bump();
                return;
            }
        }

        if apps::click(state, app, x, y, ww, wh, px, py) {
            return;
        }
        if app == FILES && state.files.prompt == 0 && !state.files.confirm_delete {
            let (bx, by, bw, bh) = files_back_rect(x, y);
            if inside(px, py, bx, by, bw, bh) {
                files_back(state);
                return;
            }
            if !state.files.preview_on {
                let (rx, ry, rw, rh) = files_list_rect(x, y, ww, wh);
                if inside(px, py, rx, ry + 6, rw, rh - 12) {
                    let index = ((py - ry - 6) / FILE_ROW) as usize;
                    if index < state.files.count {
                        files_open(state, index);
                        return;
                    }
                }
            }
        }

        // Drag by the top edge of the window.
        let header = if app == WELCOME { 58 } else { 54 };
        if !state.windows[app].zoomed && inside(px, py, x, y, ww, header) {
            state.dragging = Some((app, px - x, py - y));
        }
        return;
    }
}

fn pointer_moved(c: &Canvas, state: &mut State) {
    state.pointer.0 = state.pointer.0.clamp(0, c.width - 1);
    state.pointer.1 = state.pointer.1.clamp(0, c.height - 1);
    if let Some((app, grab_x, grab_y)) = state.dragging {
        let (dx, dy, _, _) = app_default(c, app);
        let offset = (state.pointer.0 - grab_x - dx, state.pointer.1 - grab_y - dy);
        if offset != state.windows[app].offset {
            state.windows[app].offset = offset;
            state.bump();
        }
    }
}

fn set_button(c: &Canvas, state: &mut State, down: bool) {
    if down && !state.button_down {
        state.button_down = true;
        handle_press(c, state);
    } else if !down && state.button_down {
        state.button_down = false;
        state.dragging = None;
    }
}

/// Keyboard goes to the focused window: the terminal edits a command
/// line (Latin, like every shell), the welcome field types in the
/// current language's layout, Files steps back. F2 switches language
/// from anywhere.
fn handle_key(c: &Canvas, state: &mut State, key: uefi::InputKey) {
    if key.scan_code == uefi::scan::F2 {
        state.arabic = !state.arabic;
        apps::save_settings(state);
        state.bump();
        return;
    }
    let move_pointer = |state: &mut State| match key.scan_code {
        uefi::scan::UP => state.pointer.1 = (state.pointer.1 - 24).max(0),
        uefi::scan::DOWN => state.pointer.1 = (state.pointer.1 + 24).min(c.height - 28),
        uefi::scan::LEFT => state.pointer.0 = (state.pointer.0 - 24).max(0),
        uefi::scan::RIGHT => state.pointer.0 = (state.pointer.0 + 24).min(c.width - 20),
        _ => {}
    };
    match state.front() {
        Some(TERMINAL) => {
            if key.unicode_char == 0x0d {
                term_submit(state);
                return;
            }
            let t = &mut state.term;
            match key.scan_code {
                uefi::scan::UP | uefi::scan::DOWN => {
                    if t.history_count > 0 {
                        let last = t.history_count as i32 - 1;
                        t.history_pos = if key.scan_code == uefi::scan::UP {
                            if t.history_pos < 0 {
                                last
                            } else {
                                (t.history_pos - 1).max(0)
                            }
                        } else if t.history_pos < 0 || t.history_pos >= last {
                            -1
                        } else {
                            t.history_pos + 1
                        };
                        if t.history_pos < 0 {
                            t.input_len = 0;
                        } else {
                            t.input = t.history[t.history_pos as usize];
                            t.input_len = t.history_lens[t.history_pos as usize];
                        }
                        t.cursor = t.input_len;
                    }
                }
                uefi::scan::LEFT => t.cursor = t.cursor.saturating_sub(1),
                uefi::scan::RIGHT => t.cursor = (t.cursor + 1).min(t.input_len),
                uefi::scan::HOME => t.cursor = 0,
                uefi::scan::END => t.cursor = t.input_len,
                uefi::scan::DELETE => {
                    if t.cursor < t.input_len {
                        t.input.copy_within(t.cursor + 1..t.input_len, t.cursor);
                        t.input_len -= 1;
                    }
                }
                uefi::scan::ESC => {
                    t.input_len = 0;
                    t.cursor = 0;
                }
                _ => match key.unicode_char {
                    0x08 => {
                        if t.cursor > 0 {
                            t.input.copy_within(t.cursor..t.input_len, t.cursor - 1);
                            t.input_len -= 1;
                            t.cursor -= 1;
                        }
                    }
                    ch if (0x20..=0x7e).contains(&ch) && t.input_len < t.input.len() => {
                        t.input.copy_within(t.cursor..t.input_len, t.cursor + 1);
                        t.input[t.cursor] = ch as u8;
                        t.input_len += 1;
                        t.cursor += 1;
                    }
                    _ => {}
                },
            }
        }
        Some(FILES) => {
            if state.files.prompt != 0 {
                apps::files_prompt_key(state, key);
            } else {
                move_pointer(state);
                if key.unicode_char == 0x08 || key.scan_code == uefi::scan::ESC {
                    state.files.confirm_delete = false;
                    files_back(state);
                }
            }
        }
        Some(EDITOR) => apps::editor_key(state, key),
        Some(CALC) => apps::calc_key(state, key),
        Some(SETTINGS) | Some(ABOUT) => move_pointer(state),
        _ => {
            move_pointer(state);
            if key.scan_code == uefi::scan::ESC {
                state.typed_len = 0;
                return;
            }
            match key.unicode_char {
                0x08 => state.typed_len = state.typed_len.saturating_sub(1),
                0x0d => {}
                ch if (0x20..=0x7e).contains(&ch) => {
                    // Firmware reports a US layout; in Arabic we map the
                    // keys to the standard Arabic layout ourselves.
                    let mapped = if state.arabic {
                        arabic::keyboard(ch as u8)
                    } else {
                        None
                    };
                    match mapped {
                        Some((a, b)) => {
                            for cp in [a, b] {
                                if cp != 0 && state.typed_len < state.typed.len() {
                                    state.typed[state.typed_len] = cp;
                                    state.typed_len += 1;
                                }
                            }
                        }
                        None if state.typed_len < state.typed.len() => {
                            state.typed[state.typed_len] = ch;
                            state.typed_len += 1;
                        }
                        None => {}
                    }
                }
                _ => {}
            }
        }
    }
}

fn render(c: &Canvas, state: &State) {
    let minute = state
        .clock
        .map(|t| t.day as i32 * 1440 + t.hour as i32 * 60 + t.minute as i32)
        .unwrap_or(0);
    // The composed desktop is cached per revision; the wallpaper and
    // widgets under it per minute and language, so a drag redraws only
    // the windows, dock and menu bar, and typing redraws one row.
    let key = ((minute as i64) << 32) ^ state.revision as i64;
    if !c.restore_backdrop(key) {
        let base_key = ((minute * 4 + state.theme as i32) * 4 + state.accent_i as i32) * 2
            + state.arabic as i32;
        if !c.restore_base(base_key) {
            wallpaper(c, state.theme);
            if c.width >= 1160 {
                widgets(c, state, c.width - 292 - 64, 92, 292);
            }
            c.save_base(base_key);
        }
        for &app in &state.z {
            if state.windows[app].visible {
                let (x, y, ww, wh) = window_geometry(c, state, app);
                match app {
                    FILES => files_window(c, state, x, y, ww, wh),
                    TERMINAL => terminal_window(c, state, x, y, ww, wh),
                    EDITOR => apps::editor_window(c, state, x, y, ww, wh),
                    SETTINGS => apps::settings_window(c, state, x, y, ww, wh),
                    CALC => apps::calc_window(c, state, x, y, ww, wh),
                    ABOUT => apps::about_window(c, state, x, y, ww, wh),
                    _ => welcome_window(c, state, x, y, ww, wh),
                }
            }
        }
        dock(c, state);
        menu_bar(c, state);
        c.save_backdrop(key);
    }
    // The focused window's live row, over the cache.
    match state.front() {
        Some(TERMINAL) => {
            let (x, y, ww, wh) = window_geometry(c, state, TERMINAL);
            term_input(c, state, x, y, ww, wh, true);
        }
        Some(WELCOME) => {
            let (x, y, ww, wh) = window_geometry(c, state, WELCOME);
            text_field(c, state, x, y, ww, wh, true);
        }
        Some(EDITOR) => {
            let (x, y, ww, wh) = window_geometry(c, state, EDITOR);
            apps::editor_live(c, state, x, y, ww, wh);
        }
        _ => {}
    }
    pointer(c, state);
}

// ---- boot ---------------------------------------------------------------------

/// Pick the graphics mode closest to 1280x800 that we can draw to
/// directly, and switch to it. Falls back to whatever firmware chose.
unsafe fn choose_mode(gop: *mut uefi::GraphicsOutput) {
    let max = unsafe { (*(*gop).mode).max_mode };
    let (mut best, mut best_score) = (None, i64::MAX);
    for n in 0..max {
        let mut size = 0usize;
        let mut info: *mut uefi::GraphicsModeInfo = ptr::null_mut();
        let status = unsafe { ((*gop).query_mode)(gop, n, &mut size, &mut info) };
        if status != uefi::SUCCESS || info.is_null() {
            continue;
        }
        let info = unsafe { &*info };
        if info.pixel_format != uefi::PIXEL_RGB && info.pixel_format != uefi::PIXEL_BGR {
            continue;
        }
        let dw = info.horizontal_resolution as i64 - 1280;
        let dh = info.vertical_resolution as i64 - 800;
        // Prefer modes at least big enough for the desktop layout.
        let penalty = if info.horizontal_resolution < 1024 || info.vertical_resolution < 700 {
            10_000_000
        } else {
            0
        };
        let score = dw * dw + dh * dh + penalty;
        if score < best_score {
            best_score = score;
            best = Some(n);
        }
        // The info block firmware allocated is intentionally not freed:
        // a handful of tiny blocks, once, at boot.
    }
    if let Some(n) = best {
        unsafe { ((*gop).set_mode)(gop, n) };
    }
}

/// Every instance of a protocol, not just the first LocateProtocol
/// hands back -- for pointers that first one is often the console
/// splitter, while the real mouse is another handle entirely.
fn locate_all(boot: &uefi::BootServices, guid: &uefi::Guid, out: &mut [*mut c_void]) -> usize {
    let mut count = 0usize;
    let mut handles: *mut uefi::Handle = ptr::null_mut();
    let status = unsafe {
        (boot.locate_handle_buffer)(
            uefi::BY_PROTOCOL,
            guid,
            ptr::null_mut(),
            &mut count,
            &mut handles,
        )
    };
    if status != uefi::SUCCESS || handles.is_null() {
        return 0;
    }
    let mut found = 0;
    for i in 0..count {
        if found >= out.len() {
            break;
        }
        let mut interface: *mut c_void = ptr::null_mut();
        let handle = unsafe { *handles.add(i) };
        if unsafe { (boot.handle_protocol)(handle, guid, &mut interface) } == uefi::SUCCESS
            && !interface.is_null()
        {
            out[found] = interface;
            found += 1;
        }
    }
    // The handle buffer firmware allocated is left alone, once, at boot.
    found
}

/// Firmware only connects the drivers it needed to boot, which usually
/// leaves the mouse unconnected. Connect every controller, the way
/// UEFI applications that want input devices are expected to.
fn connect_all(boot: &uefi::BootServices) {
    let mut count = 0usize;
    let mut handles: *mut uefi::Handle = ptr::null_mut();
    let status = unsafe {
        (boot.locate_handle_buffer)(
            uefi::ALL_HANDLES,
            ptr::null(),
            ptr::null_mut(),
            &mut count,
            &mut handles,
        )
    };
    if status != uefi::SUCCESS || handles.is_null() {
        return;
    }
    for i in 0..count {
        let handle = unsafe { *handles.add(i) };
        unsafe {
            (boot.connect_controller)(handle, ptr::null_mut(), ptr::null_mut(), true);
        }
    }
}

#[no_mangle]
pub extern "efiapi" fn efi_main(
    image: uefi::Handle,
    system: *mut uefi::SystemTable,
) -> uefi::Status {
    let system = unsafe { &*system };
    let boot = unsafe { &*system.boot_services };

    // Firmware arms a 5-minute watchdog for boot applications; an OS
    // that means to stay on screen has to switch it off.
    unsafe { (boot.set_watchdog_timer)(0, 0, 0, ptr::null_mut()) };

    connect_all(boot);

    let mut gop_ptr: *mut c_void = ptr::null_mut();
    let status = unsafe {
        (boot.locate_protocol)(&uefi::GRAPHICS_OUTPUT_GUID, ptr::null_mut(), &mut gop_ptr)
    };
    if status != uefi::SUCCESS || gop_ptr.is_null() {
        return status; // No display: hand control back rather than hang.
    }
    let gop = gop_ptr as *mut uefi::GraphicsOutput;
    unsafe { choose_mode(gop) };

    let mode = unsafe { &*(*gop).mode };
    let info = unsafe { &*mode.info };
    let (width, height) = (
        info.horizontal_resolution as i32,
        info.vertical_resolution as i32,
    );
    let stride = info.pixels_per_scan_line as i32;
    let bgr = info.pixel_format == uefi::PIXEL_BGR;
    let frame_buffer = mode.frame_buffer_base;

    // Back buffer, two blur scratch buffers and a cached wallpaper,
    // all in firmware pool memory.
    let bytes = (width as usize) * (height as usize) * 4;
    let mut buffers = [ptr::null_mut::<c_void>(); 5];
    for buffer in buffers.iter_mut() {
        let status = unsafe { (boot.allocate_pool)(uefi::LOADER_DATA, bytes, buffer) };
        if status != uefi::SUCCESS || buffer.is_null() {
            return status;
        }
    }
    let canvas = unsafe {
        Canvas::new(
            buffers[0] as *mut u32,
            buffers[1] as *mut u32,
            buffers[2] as *mut u32,
            buffers[3] as *mut u32,
            buffers[4] as *mut u32,
            width,
            height,
        )
    };

    let input = system.con_in;
    if !input.is_null() {
        unsafe { ((*input).reset)(input, false) };
    }

    // A mouse is Simple Pointer, a tablet or trackpad Absolute
    // Pointer; poll every device the firmware offers.
    let mut simple_ptrs = [ptr::null_mut::<c_void>(); 8];
    let simple_count = locate_all(boot, &uefi::SIMPLE_POINTER_GUID, &mut simple_ptrs);
    let mut absolute_ptrs = [ptr::null_mut::<c_void>(); 8];
    let absolute_count = locate_all(boot, &uefi::ABSOLUTE_POINTER_GUID, &mut absolute_ptrs);
    for ptr in &simple_ptrs[..simple_count] {
        let dev = *ptr as *mut uefi::SimplePointer;
        unsafe { ((*dev).reset)(dev, false) };
    }
    for ptr in &absolute_ptrs[..absolute_count] {
        let dev = *ptr as *mut uefi::AbsolutePointer;
        unsafe { ((*dev).reset)(dev, false) };
    }

    let mut ps2 = mouse::Ps2Mouse::init();

    let mut windows = [Win::closed(); APP_COUNT];
    windows[WELCOME].visible = true;
    windows[WELCOME].running = true;
    let mut state = State {
        typed: [0; 48],
        typed_len: 0,
        pointer: (width * 2 / 3, height / 2 + 60),
        caret_on: true,
        clock: None,
        mouse_present: ps2.present || simple_count + absolute_count > 0,
        button_down: false,
        dragging: None,
        windows,
        z: [ABOUT, CALC, SETTINGS, EDITOR, FILES, TERMINAL, WELCOME],
        arabic: false,
        revision: 1,
        fs: fs::Fs::open(boot, image),
        term: Terminal {
            lines: [TermLine {
                bytes: [0; 92],
                len: 0,
                kind: 0,
            }; 56],
            count: 0,
            input: [0; 88],
            input_len: 0,
            cursor: 0,
            history: [[0; 88]; 12],
            history_lens: [0; 12],
            history_count: 0,
            history_pos: -1,
            cwd: fs::Path::root(),
        },
        files: FilesState {
            cwd: fs::Path::root(),
            entries: [fs::Entry::empty(); fs::MAX_ENTRIES],
            count: 0,
            loaded: false,
            preview_on: false,
            preview_name: [0; fs::MAX_NAME],
            preview_name_len: 0,
            preview_size: 0,
            preview: [0; 4096],
            preview_len: 0,
            preview_binary: false,
            prompt: 0,
            name: [0; 40],
            name_len: 0,
            confirm_delete: false,
            notice: 0,
        },
        theme: 0,
        accent_i: 0,
        editor: apps::Editor::new(),
        calc: apps::Calc::new(),
    };
    // Language, wallpaper and accent from FLOWOS.CFG, if a previous
    // boot saved them.
    apps::load_settings(&mut state);
    term_push(
        &mut state.term,
        0,
        b"Flow OS terminal - real files, guarded writing.",
    );
    term_push(
        &mut state.term,
        3,
        b"Type 'help' to see commands, 'ls' to see the disk.",
    );
    term_push(&mut state.term, 0, b"");
    load_files(&mut state);

    let mut ticks: u32 = 0;
    loop {
        if !system.runtime_services.is_null() {
            let mut time = uefi::Time::default();
            let ok = unsafe { ((*system.runtime_services).get_time)(&mut time, ptr::null_mut()) };
            state.clock = if ok == uefi::SUCCESS {
                Some(time)
            } else {
                None
            };
        }
        render(&canvas, &state);
        unsafe { canvas.present(frame_buffer, stride, bgr) };

        // Poll the keyboard until something happens or the caret blinks.
        loop {
            let mut key = uefi::InputKey::default();
            let status = if input.is_null() {
                uefi::NOT_READY
            } else {
                unsafe { ((*input).read_key_stroke)(input, &mut key) }
            };
            if status == uefi::SUCCESS {
                handle_key(&canvas, &mut state, key);
                state.caret_on = true;
                ticks = 0;
                break; // redraw with the new state
            }
            // Drain every waiting pointer event, in order, so a
            // press-move-release is never collapsed into one state.
            let mut mouse_changed = false;
            while let Some((dx, dy, left)) = ps2.poll() {
                state.pointer.0 += dx;
                state.pointer.1 += dy;
                pointer_moved(&canvas, &mut state);
                set_button(&canvas, &mut state, left);
                mouse_changed = true;
            }
            for ptr in &simple_ptrs[..simple_count] {
                let dev = *ptr as *mut uefi::SimplePointer;
                loop {
                    let mut m = uefi::SimplePointerState::default();
                    if unsafe { ((*dev).get_state)(dev, &mut m) } != uefi::SUCCESS {
                        break;
                    }
                    state.pointer.0 += m.relative_x;
                    state.pointer.1 += m.relative_y;
                    pointer_moved(&canvas, &mut state);
                    set_button(&canvas, &mut state, m.left_button);
                    mouse_changed = true;
                }
            }
            for ptr in &absolute_ptrs[..absolute_count] {
                let dev = *ptr as *mut uefi::AbsolutePointer;
                loop {
                    let mut m = uefi::AbsolutePointerState::default();
                    if unsafe { ((*dev).get_state)(dev, &mut m) } != uefi::SUCCESS {
                        break;
                    }
                    let mode = unsafe { &*(*dev).mode };
                    let span_x = (mode.max_x - mode.min_x).max(1);
                    let span_y = (mode.max_y - mode.min_y).max(1);
                    state.pointer.0 =
                        ((m.current_x - mode.min_x) * (width - 1) as u64 / span_x) as i32;
                    state.pointer.1 =
                        ((m.current_y - mode.min_y) * (height - 1) as u64 / span_y) as i32;
                    pointer_moved(&canvas, &mut state);
                    set_button(
                        &canvas,
                        &mut state,
                        m.active_buttons & uefi::ABSP_TOUCH_ACTIVE != 0,
                    );
                    mouse_changed = true;
                }
            }
            if mouse_changed {
                ticks = 0;
                break; // redraw with the new pointer / window state
            }
            unsafe { (boot.stall)(5_000) }; // 5 ms
            ticks += 1;
            if ticks >= 100 {
                ticks = 0;
                state.caret_on = !state.caret_on;
                break; // blink + refresh the clock
            }
        }
    }
}
