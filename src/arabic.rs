//! Arabic text, done properly enough to be honest: real letter shaping
//! (isolated/final/initial/medial forms, lam-alef ligatures) and a
//! practical bidirectional layout for UI strings.
//!
//! What this is: the Unicode joining rules for the Arabic letters,
//! plus run-level BiDi -- Arabic runs are shaped and laid out
//! right-to-left, Latin words and numbers keep their own left-to-right
//! order inside the line, and the paragraph direction decides the run
//! order. That covers titles, menus, labels, file names and typed text.
//!
//! What this is not yet, plainly: the full Unicode Bidirectional
//! Algorithm (embeddings, bracket pairs, weak types in odd corners),
//! diacritics (tashkeel are dropped rather than misplaced), or fonts
//! beyond the presentation forms baked into `arabic_font.rs`.

/// (letter, isolated, final, initial, medial, dual-joining)
/// Presentation Forms-B. A zero means the letter has no such form:
/// right-joining letters (alef, dal, waw...) never connect onwards.
const LETTERS: &[(u16, u16, u16, u16, u16, bool)] = &[
    (0x0621, 0xFE80, 0, 0, 0, false),               // ء
    (0x0622, 0xFE81, 0xFE82, 0, 0, false),          // آ
    (0x0623, 0xFE83, 0xFE84, 0, 0, false),          // أ
    (0x0624, 0xFE85, 0xFE86, 0, 0, false),          // ؤ
    (0x0625, 0xFE87, 0xFE88, 0, 0, false),          // إ
    (0x0626, 0xFE89, 0xFE8A, 0xFE8B, 0xFE8C, true), // ئ
    (0x0627, 0xFE8D, 0xFE8E, 0, 0, false),          // ا
    (0x0628, 0xFE8F, 0xFE90, 0xFE91, 0xFE92, true), // ب
    (0x0629, 0xFE93, 0xFE94, 0, 0, false),          // ة
    (0x062A, 0xFE95, 0xFE96, 0xFE97, 0xFE98, true), // ت
    (0x062B, 0xFE99, 0xFE9A, 0xFE9B, 0xFE9C, true), // ث
    (0x062C, 0xFE9D, 0xFE9E, 0xFE9F, 0xFEA0, true), // ج
    (0x062D, 0xFEA1, 0xFEA2, 0xFEA3, 0xFEA4, true), // ح
    (0x062E, 0xFEA5, 0xFEA6, 0xFEA7, 0xFEA8, true), // خ
    (0x062F, 0xFEA9, 0xFEAA, 0, 0, false),          // د
    (0x0630, 0xFEAB, 0xFEAC, 0, 0, false),          // ذ
    (0x0631, 0xFEAD, 0xFEAE, 0, 0, false),          // ر
    (0x0632, 0xFEAF, 0xFEB0, 0, 0, false),          // ز
    (0x0633, 0xFEB1, 0xFEB2, 0xFEB3, 0xFEB4, true), // س
    (0x0634, 0xFEB5, 0xFEB6, 0xFEB7, 0xFEB8, true), // ش
    (0x0635, 0xFEB9, 0xFEBA, 0xFEBB, 0xFEBC, true), // ص
    (0x0636, 0xFEBD, 0xFEBE, 0xFEBF, 0xFEC0, true), // ض
    (0x0637, 0xFEC1, 0xFEC2, 0xFEC3, 0xFEC4, true), // ط
    (0x0638, 0xFEC5, 0xFEC6, 0xFEC7, 0xFEC8, true), // ظ
    (0x0639, 0xFEC9, 0xFECA, 0xFECB, 0xFECC, true), // ع
    (0x063A, 0xFECD, 0xFECE, 0xFECF, 0xFED0, true), // غ
    (0x0641, 0xFED1, 0xFED2, 0xFED3, 0xFED4, true), // ف
    (0x0642, 0xFED5, 0xFED6, 0xFED7, 0xFED8, true), // ق
    (0x0643, 0xFED9, 0xFEDA, 0xFEDB, 0xFEDC, true), // ك
    (0x0644, 0xFEDD, 0xFEDE, 0xFEDF, 0xFEE0, true), // ل
    (0x0645, 0xFEE1, 0xFEE2, 0xFEE3, 0xFEE4, true), // م
    (0x0646, 0xFEE5, 0xFEE6, 0xFEE7, 0xFEE8, true), // ن
    (0x0647, 0xFEE9, 0xFEEA, 0xFEEB, 0xFEEC, true), // ه
    (0x0648, 0xFEED, 0xFEEE, 0, 0, false),          // و
    (0x0649, 0xFEEF, 0xFEF0, 0, 0, false),          // ى
    (0x064A, 0xFEF1, 0xFEF2, 0xFEF3, 0xFEF4, true), // ي
];

const LAM: u16 = 0x0644;
const TATWEEL: u16 = 0x0640;

pub fn is_arabic(ch: u16) -> bool {
    (0x0600..=0x06FF).contains(&ch) || (0xFE70..=0xFEFF).contains(&ch)
}

pub fn contains_arabic(text: &[u16]) -> bool {
    text.iter().any(|&c| is_arabic(c))
}

#[derive(Clone, Copy)]
struct Unit {
    forms: [u16; 4],
    /// Connects to the letter after it (dual-joining).
    onward: bool,
    /// Accepts a connection from the letter before it.
    accepts: bool,
}

fn unit_for(ch: u16) -> Unit {
    if ch == TATWEEL {
        return Unit {
            forms: [TATWEEL; 4],
            onward: true,
            accepts: true,
        };
    }
    for &(letter, iso, fin, ini, med, dual) in LETTERS {
        if letter == ch {
            return Unit {
                forms: [iso, fin, ini, med],
                onward: dual,
                accepts: fin != 0,
            };
        }
    }
    // Spaces, Arabic punctuation, anything else: stands alone.
    Unit {
        forms: [ch, 0, 0, 0],
        onward: false,
        accepts: false,
    }
}

/// Shape one Arabic run (logical order) into presentation forms,
/// still in logical order. Lam-alef becomes its mandatory ligature.
fn shape_run(text: &[u16], out: &mut [u16]) -> usize {
    let mut units = [Unit {
        forms: [0; 4],
        onward: false,
        accepts: false,
    }; 160];
    let mut n = 0;
    let mut i = 0;
    while i < text.len() && n < units.len() {
        let ch = text[i];
        // Tashkeel: dropped until we can place them correctly.
        if (0x064B..=0x0652).contains(&ch) || ch == 0x0670 {
            i += 1;
            continue;
        }
        if ch == LAM && i + 1 < text.len() {
            let ligature = match text[i + 1] {
                0x0622 => Some((0xFEF5, 0xFEF6)),
                0x0623 => Some((0xFEF7, 0xFEF8)),
                0x0625 => Some((0xFEF9, 0xFEFA)),
                0x0627 => Some((0xFEFB, 0xFEFC)),
                _ => None,
            };
            if let Some((iso, fin)) = ligature {
                units[n] = Unit {
                    forms: [iso, fin, 0, 0],
                    onward: false,
                    accepts: true,
                };
                n += 1;
                i += 2;
                continue;
            }
        }
        units[n] = unit_for(ch);
        n += 1;
        i += 1;
    }
    let mut m = 0;
    for j in 0..n {
        let joins_prev = j > 0 && units[j - 1].onward && units[j].accepts;
        let joins_next = units[j].onward && j + 1 < n && units[j + 1].accepts;
        let form = match (joins_prev, joins_next) {
            (false, false) => 0,
            (true, false) => 1,
            (false, true) => 2,
            (true, true) => 3,
        };
        let glyph = units[j].forms[form];
        if m < out.len() {
            out[m] = if glyph != 0 { glyph } else { units[j].forms[0] };
            m += 1;
        }
    }
    m
}

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Arabic,
    Latin,
    Neutral,
}

fn class_of(ch: u16) -> Class {
    if is_arabic(ch) && !(0x0660..=0x0669).contains(&ch) {
        Class::Arabic
    } else if (ch < 128 && (ch as u8).is_ascii_alphanumeric()) || (0x0660..=0x0669).contains(&ch) {
        Class::Latin
    } else {
        Class::Neutral
    }
}

/// Lay a line out in visual (drawing) order. `rtl` is the paragraph
/// direction: true for Arabic UI, false for file names in an English
/// window and the like. Returns the number of glyphs written.
pub fn visual_order(text: &[u16], rtl: bool, out: &mut [u16; 192]) -> usize {
    let n = text.len().min(160);
    let text = &text[..n];
    // Resolve neutrals: between two of a kind they join it, otherwise
    // they take the paragraph direction. That is the rule that matters
    // for spaces and punctuation in UI strings.
    let mut classes = [Class::Neutral; 160];
    for i in 0..n {
        classes[i] = class_of(text[i]);
    }
    for i in 0..n {
        if classes[i] != Class::Neutral {
            continue;
        }
        let before = (0..i)
            .rev()
            .map(|j| classes[j])
            .find(|c| *c != Class::Neutral);
        let after = (i + 1..n)
            .map(|j| classes[j])
            .find(|c| *c != Class::Neutral);
        classes[i] = match (before, after) {
            (Some(a), Some(b)) if a == b => a,
            _ if rtl => Class::Arabic,
            _ => Class::Latin,
        };
    }
    // Runs in logical order.
    let mut runs = [(0usize, 0usize, Class::Latin); 32];
    let mut run_count = 0;
    let mut i = 0;
    while i < n && run_count < runs.len() {
        let start = i;
        while i < n && classes[i] == classes[start] {
            i += 1;
        }
        runs[run_count] = (start, i, classes[start]);
        run_count += 1;
    }
    let mut m = 0;
    let mut emit = |m: &mut usize, glyph: u16| {
        if *m < out.len() {
            out[*m] = glyph;
            *m += 1;
        }
    };
    for r in 0..run_count {
        let (start, end, class) = runs[if rtl { run_count - 1 - r } else { r }];
        if class == Class::Arabic {
            let mut shaped = [0u16; 160];
            let count = shape_run(&text[start..end], &mut shaped);
            for j in (0..count).rev() {
                emit(&mut m, shaped[j]);
            }
        } else {
            for &ch in &text[start..end] {
                emit(&mut m, ch);
            }
        }
    }
    m
}

/// The standard Arabic keyboard layout, for firmware that only ever
/// reports a US layout. Maps the reported character to what an Arabic
/// keyboard has on that key. Returns up to two code units (`لا`).
pub fn keyboard(ch: u8) -> Option<(u16, u16)> {
    let one = |c: u16| Some((c, 0));
    match ch {
        b'q' => one(0x0636),            // ض
        b'w' => one(0x0635),            // ص
        b'e' => one(0x062B),            // ث
        b'r' => one(0x0642),            // ق
        b't' => one(0x0641),            // ف
        b'y' => one(0x063A),            // غ
        b'u' => one(0x0639),            // ع
        b'i' => one(0x0647),            // ه
        b'o' => one(0x062E),            // خ
        b'p' => one(0x062D),            // ح
        b'[' => one(0x062C),            // ج
        b']' => one(0x062F),            // د
        b'a' => one(0x0634),            // ش
        b's' => one(0x0633),            // س
        b'd' => one(0x064A),            // ي
        b'f' => one(0x0628),            // ب
        b'g' => one(0x0644),            // ل
        b'h' => one(0x0627),            // ا
        b'j' => one(0x062A),            // ت
        b'k' => one(0x0646),            // ن
        b'l' => one(0x0645),            // م
        b';' => one(0x0643),            // ك
        b'\'' => one(0x0637),           // ط
        b'z' => one(0x0626),            // ئ
        b'x' => one(0x0621),            // ء
        b'c' => one(0x0624),            // ؤ
        b'v' => one(0x0631),            // ر
        b'b' => Some((0x0644, 0x0627)), // لا
        b'n' => one(0x0649),            // ى
        b'm' => one(0x0629),            // ة
        b',' => one(0x0648),            // و
        b'.' => one(0x0632),            // ز
        b'/' => one(0x0638),            // ظ
        b'`' => one(0x0630),            // ذ
        b'H' => one(0x0623),            // أ
        b'Y' => one(0x0625),            // إ
        b'N' => one(0x0622),            // آ
        _ => None,
    }
}
