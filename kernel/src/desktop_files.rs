//! Files: tabs, two panes, instant search and a Space preview.
//!
//! USB is a separate, bounded read-only FAT browser with small text previews
//! and an explicit single-file copy to C: (2 MiB, binary safe).
//! Each other pane sits on C: (FLOWDATA, writable) or D: (NTFS,
//! read-only, C:/D: chips in the pane header when an NTFS
//! volume mounted; the D: title shows D:/... and the volume
//! label at its root).  Nothing writes to D: -- edit, new,
//! rename, delete, trash, paste-into, move-off and run refuse
//! in the system language -- and the one write a D: row can
//! cause is Copy into C:: files and whole folders, whole
//! 128-byte names (a longer name is listed as cut and never
//! opened by its prefix), long/Arabic LFN names written on C:,
//! at most 32 MiB a file, no taken name replaced, streamed
//! from ntfs_read_at through the guarded writer and read back
//! chunk by chunk.  A folder tree is planned and checked whole
//! (at most 256 entries, depth 8, 64 MiB together) before the
//! first byte lands on C:.
//! Folders of any size page 128 rows at a time on either drive
//! (storage's sorted, searched pages, exact totals, prev/next
//! buttons, arrows, PageUp/PageDown, Home/End and the wheel
//! all walk pages; selection and marks are page-local and say
//! so).  A C: pane whose folder changed under it re-reads its
//! page in place, keeping page, scroll and marks by name.
//! Rows and the preview carry native kind icons (folder,
//! picture, video, sound, text, program, archive, PDF, disk).
//!
//! the author pointed at rustyfiles as the shape he wants Flow's file
//! manager to grow toward.  This is that shape, in spirit only: an
//! original `no_std` implementation inside Flow's own kernel, with
//! no rustyfiles, GPUI or Windows code in it, and it is not
//! rustyfiles running.  What is real here, on the mounted FLOWDATA
//! disk and nowhere else: up to four tabs, each remembering two
//! pane folders, their searches and their sorting; two panes with
//! one plainly focused; a name search inside the focused pane's
//! folder that filters on every keystroke (folders under it are not
//! searched, and the field says so); sorting by name, size or type,
//! either way, folders first; a Space preview for text, folder and
//! ZIP and POSIX ustar TAR/TAR.GZ contents, with honest refusal otherwise;
//! and Copy and Move between the panes through the same guarded
//! writer as the rest of the system.  Delete moves a file to the
//! trash (storage_write.rs: numbered, metadata only, its old path
//! recorded), the Trash button shows the real count and opens the
//! one panel that restores an item to its exact place or, behind a
//! question, deletes it for good or empties everything, and
//! Shift+Delete stays the permanent door that skips it.  Several
//! rows can be marked at once -- Ctrl+click one by one, Shift+click
//! or Shift+arrows for a range, Ctrl+A for everything the search
//! shows -- and Copy, Move, the trash and Shift+Delete then take
//! the whole selection, checked whole before the first byte moves
//! so a taken name or protected code changes nothing.  A folder
//! copies and moves whole through the writer's bounded checked
//! tree plan, renames here like a file, and Shift+Delete deletes it
//! and everything inside it behind the question that says so; the
//! trash takes a folder whole too, metadata only, and
//! gives it back to its exact place or deletes the whole tree
//! behind the same question.  Ctrl+C and Ctrl+X put the marked
//! rows on a file clipboard of their own -- memory only, one
//! folder's rows, never the text clipboard the editor and Windows
//! programs share -- and Ctrl+V or the Paste button, which says
//! how many rows are waiting and whether they are a copy or a
//! cut, pastes them into the focused pane's folder through the
//! very same checked transfer as Copy and Move between the panes.
//! A copy stays on the clipboard for another folder; a cut leaves
//! it only once the move really finished.  The same Ctrl+V also
//! pastes a CF_HDROP list a Windows program left (win32.rs: at
//! most sixteen FLOWDATA paths, copy or Preferred DropEffect
//! move, RAM only), even when its rows came from different
//! folders: every path is proved against the disk again and the
//! whole list goes through that same checked transfer, so a gone
//! source, protected code, a taken name or two rows with one name
//! changes nothing, and an older Files selection is never pasted
//! in its place.  The marked rows also
//! drag with the pointer -- onto a folder in either pane, the
//! other pane itself, or the Trash button, moved plainly and
//! copied while Ctrl is held, Esc cancelling -- through that same
//! checked transfer and trash, with the target lit and one chip
//! saying what letting go would do.  Letting go over the running
//! program's window instead sends the marked paths to it as one
//! real WM_DROPFILES when it asked with DragAcceptFiles (at most
//! sixteen, sources proved again, protected places never), and
//! moves no file; a program that never asked cancels in words.
//! Create ZIP takes up to 16 file/folder records and writes one checked
//! archive in the other pane; Preview, Edit, Rename, Run and Extract
//! stay one-file doors and
//! say so instead of quietly using the last row touched.
//!
//! The guards did not move for the new shape.  Writing is FLOWDATA
//! only, inside its GPT partition, bounded by the guarded writer, new names
//! plain 8.3 or long/Arabic LFN up to 128 bytes, no `.` or
//! `..`, and EXE/EFI/DLL code and the
//! account verifier are never copied, moved, renamed, deleted or
//! extracted over.  Copy and Move refuse a taken name instead of
//! replacing it, a folder tree holds at most 128 entries with no
//! protected code inside (16 MiB copied), and a folder listing
//! holds at most 128 entries.  The one
//! archive shape is archive.rs's: UTF-8 nested paths, stored and DEFLATE ZIP, now also
//! created with bounded fixed-Huffman DEFLATE and stored fallback; every
//! entry decompressed and CRC-checked whole before anything is
//! written; unsafe paths, symlinks, passwords and ZIP64 are refused.
//! External POSIX ustar .tar/.tar.gz/.tgz can also be previewed and
//! extracted with the same path plan and guarded writer. The entire
//! gzip member (if any) is checked into a separate bounded snapshot.

use super::*;

const ROW: i32 = 26;

// A PDF read into the desktop's fixed snapshot is reused during navigation.
// Only the single desktop task reads or mutates these buffers, and only
// while opening/turning a preview. The buffer is never sent to a program.
static mut PDF_PREVIEW_BYTES: [u8; pdf_preview::MAX_PDF] = [0; pdf_preview::MAX_PDF];
static mut PDF_PREVIEW_CONTENT: [u8; pdf_preview::MAX_CONTENT] = [0; pdf_preview::MAX_CONTENT];
// Fitted document pixels owned by the desktop task. Decoder scratch is
// reused from the browser only while decoding; displayed RGB is separate.
static mut PDF_PREVIEW_PIXELS: [u8; 1024 * 1024 * 3] = [0; 1024 * 1024 * 3];


/// Rows one page holds, for C: and D: alike.  A folder of any
/// size is read one sorted, searched page at a time
/// (storage::list_dir_sorted_page / ntfs_list_dir_sorted_page);
/// the exact total rides in PaneMeta, and selection/marks are
/// page-local: changing page clears them, in words on the pane.
const FX_PAGE: usize = storage::MAX_LISTED;

/// The D: refusals, English in files_status and Arabic beside
/// it, so a read-only drive refuses in the system language
/// instead of failing silently or pretending.  Blue system,
/// orange only confirm/loading: nothing here recolors that.
const FX_RO: &str =
    "D: is read-only (NTFS): nothing is written, renamed, moved or deleted there.";
const FX_RO_MOVE: &str =
    "Moving off D: would delete the source, and D: is read-only; Copy to C: instead.";
const FX_RO_PASTE: &str =
    "Nothing pastes into D: it is read-only (NTFS). Paste into a C: folder.";
const FX_TRUNCATED: &str =
    "That name is longer than 128 bytes and is shown cut; it cannot be opened or copied by a cut name.";
const FX_PATH_LONG: &str =
    "That folder path is too long for Files (192 bytes on either drive); nothing was cut silently.";
const FX_COPY_FOLDER_D: &str =
    "That D: folder is past the copy bound (256 entries, depth 8, 64 MiB together); nothing copied.";
const FX_COPY_BIG: &str =
    "Copying off D: holds at most 32 MiB a file; that one is larger, nothing copied.";
const FX_COPY_NAME: &str =
    "That name cannot be written on C: (long/Arabic up to 128 bytes is fine); nothing copied, nothing replaced.";
const USB_DRIVE: u8 = 2;
const FX_USB_RO: &str = "USB read-only: browse folders and preview small text files.";
const FX_USB_PARTIAL: &str = "USB listing limited to 32 entries; more may exist.";
const FX_USB_ERROR: &str = "USB folder could not be read; go Back or retry USB.";
const FX_USB_DIR: &str = "Press Enter or double-click to browse this USB folder.";
const FX_USB_PREVIEW: &str = "USB preview supports text files up to 2048 bytes.";
const FX_USB_COPY: &str = "USB Copy > supports one file up to 2 MiB, into C: only.";
const FX_USB_COPY_READ_ERROR: &str = "USB file read failed; nothing copied. Refresh USB or retry.";
const FX_USB_COPIED: &str = "USB file copied to C: and verified; USB unchanged.";
const FX_USB_COLLISION: &str = "USB copy destination exists or is protected; nothing replaced.";
fn drive_name(drive: u8) -> &'static str {
    match drive { 0 => "C:", 1 => "D:", _ => "USB" }
}
fn drive_visible(drive:u8) -> bool {
    match drive { 0=>true, 1=>storage::ntfs_volume().is_some(), USB_DRIVE=>usb::status().storage_readable>0, _=>false }
}
fn drive_slots() -> usize {
    usize::from(drive_visible(1)) + usize::from(drive_visible(USB_DRIVE)) + 1
}
fn drive_prefix(drive:u8) -> &'static [u8] {
    match drive { 0=>b"C:/",1=>b"D:/",_=>b"USB:/" }
}
const FX_NO_NTFS: &str = "No NTFS volume is mounted, so there is no D: to show.";

fn fx_status_ar(en: &str) -> Option<&'static str> {
    Some(match en {
        FX_USB_RO => "USB للقراءة فقط: تصفح المجلدات ومعاينة النصوص الصغيرة.",
        FX_USB_PARTIAL => "عرض USB محدود بـ 32 عنصراً؛ قد توجد عناصر أخرى.",
        FX_USB_ERROR => "تعذرت قراءة مجلد USB؛ ارجع للخلف أو أعد المحاولة.",
        FX_USB_DIR => "اضغط Enter أو انقر مرتين لتصفح مجلد USB.",
        FX_USB_PREVIEW => "معاينة نصوص USB حتى 2048 بايت.",
        FX_USB_COPY => "انسخ ملفاً واحداً حتى 2 ميجابايت من USB إلى C: فقط.",
        FX_USB_COPY_READ_ERROR => "تعذرت قراءة ملف USB؛ لم يُنسخ شيء. حدّث USB أو أعد المحاولة.",
        FX_USB_COPIED => "تم النسخ إلى C: والتحقق منه، دون تغيير USB.",
        FX_USB_COLLISION => "وجهة النسخ موجودة أو محمية؛ لم يُستبدل شيء.",
        FX_RO => "القرص D: للقراءة فقط (NTFS): ما بينكتب ولا بيتنقل ولا بينحذف منه شي.",
        FX_RO_MOVE => "النقل من D: بيحذف المصدر وD: للقراءة فقط؛ انسخ إلى C: بدلاً من هيك.",
        FX_RO_PASTE => "ما في لصق داخل D: لأنه للقراءة فقط (NTFS). الصق بمجلد على C:.",
        FX_TRUNCATED => "هالاسم أطول من 128 بايت ومعروض مقطوع؛ ما بينفتح ولا بيننسخ باسم مقطوع.",
        FX_PATH_LONG => "مسار هالمجلد أطول مما تتحمله الملفات (192 بايت على أي قرص)؛ ما انقطع شي بصمت.",
        FX_COPY_FOLDER_D => "هالمجلد على D: أكبر من حد النسخ (256 عنصر، عمق 8، 64 MiB معاً)؛ ما اننسخ شي.",
        FX_COPY_BIG => "النسخ من D: حدّه 32 MiB للملف؛ هاد أكبر، وما اننسخ شي.",
        FX_COPY_NAME => "هالاسم ما بينكتب على C: (الطويل والعربي حتى 128 بايت تمام)؛ ما اننسخ ولا استُبدل شي.",
        FX_NO_NTFS => "ما في قرص NTFS مركّب، فما في D: ينعرض.",
        "Select files or folders first; Create ZIP writes to the other pane." => "حدد ملفات أو مجلدات أولاً؛ الأرشيف يُحفظ في اللوحة الثانية.",
        "ZIP refused: 1 to 16 records only" | "ZIP refused: folder exceeds the archive record limit" => "ZIP: الحد 16 ملفاً ومجلداً داخل الأرشيف.",
        "ZIP refused: protected code, account files and folders are not archived" | "ZIP refused: protected entry or cut name" => "ZIP: كود النظام وملف الحساب والأسماء المقطوعة لا تُضاف.",
        "ZIP refused: entry larger than 2 MiB" => "ZIP: أكبر ملف مسموح به حجمه 2 ميجابايت.",
        "ZIP refused: unsafe, invalid or overlong UTF-8 path" => "ZIP: مسار غير آمن أو غير صالح أو طويل جداً.",
        "ZIP refused: non-ASCII name is not marked UTF-8" => "ZIP: ترميز الاسم غير محدد UTF-8.",
        "ZIP refused: duplicate or conflicting paths" | "ZIP refused: file and folder paths conflict" => "ZIP: مسارات الملفات مكررة أو متضاربة.",
        "ZIP refused: more than 32 extraction paths" => "ZIP: الحد 32 مساراً لفك الضغط.",
        "ZIP refused: links and special files are not supported" => "ZIP: الروابط والملفات الخاصة غير مدعومة.",
        "ZIP refused: directory name, attributes or size disagree" => "ZIP: بيانات المجلد غير متطابقة.",
        "ZIP refused: destination is protected; nothing written" => "ZIP: المجلد الهدف محمي، لم يُكتب شيء.",
        "ZIP refused: a name already exists in the other pane; nothing written" => "ZIP: الاسم موجود مسبقاً، لم يُستبدل شيء.",
        "ZIP refused: destination folder path is too long" => "ZIP: مسار المجلد الهدف طويل جداً.",
        "Extraction stopped partway; the earlier entries are on the disk." => "توقف فك الضغط جزئياً؛ العناصر السابقة محفوظة على القرص.",
        "ZIP refused: over 8 MiB decompressed together" => "ZIP: الحجم الإجمالي قبل الضغط أكثر من 8 ميجابايت.",
        "ZIP refused: archive exceeds 512 KiB" => "ZIP: حجم الأرشيف أكثر من 512 كيلوبايت.",
        "ZIP refused: archive names ARCHIVE through ARCHIVE9 are all taken" => "ZIP: أسماء الأرشيفات المتاحة مستخدمة، اختر مجلداً آخر.",
        "ZIP refused: input file not found" => "ZIP: ملف المصدر غير موجود.",
        "ZIP refused: input size changed or is out of bounds" => "ZIP: حجم ملف المصدر تغيّر أو تجاوز الحد.",
        "ZIP refused: corrupt input cluster chain" => "ZIP: بيانات ملف المصدر تالفة.",
        "ZIP refused: disk read failed" | "ZIP refused: short read, nothing used" => "ZIP: تعذرت قراءة ملف المصدر بالكامل.",
        "ZIP written, but disk read-back failed; not verified" => "ZIP: تمت الكتابة لكن لم ينجح التحقق من القراءة.",
        "ZIP created and verified in the other pane. Rename it if desired." => "تم إنشاء ZIP والتحقق منه في اللوحة الثانية. يمكنك إعادة تسميته.",
        "ZIP extracted to the other pane and flushed." => "تم فك ضغط ZIP في اللوحة الثانية وحفظ الملفات.",
        "Select a file first; Extract ZIP works on one file." => "حدد ملف ZIP واحداً أولاً لفك ضغطه.",
        "Select one ZIP, TAR or TAR.GZ archive first." => "حدد أرشيف ZIP أو TAR أو TAR.GZ واحداً أولاً.",
        "Archive refused: input larger than 512 KiB" => "الأرشيف: أكبر من 512 كيلوبايت.",
        "Archive refused: disk read failed" | "Archive refused: short read, nothing used" => "تعذرت قراءة الأرشيف بالكامل.",
        "Archive refused: destination is protected; nothing written" => "المجلد الهدف محمي، لم يُكتب شيء.",
        "Archive refused: code and the account file are never extracted; nothing written" => "كود النظام وملف الحساب محميان، لم يُكتب شيء.",
        "Archive refused: a name already exists in the other pane; nothing written" => "الاسم موجود مسبقاً، لم يُستبدل شيء.",
        "Archive refused: more than 32 extraction paths" => "الحد 32 مساراً لفك الضغط.",
        "Archive refused: file and folder paths conflict" => "مسارات الملفات والمجلدات متضاربة.",
        "Archive refused: destination folder path is too long" => "مسار المجلد الهدف طويل جداً.",
        "Archive refused: unsafe, invalid or overlong UTF-8 path" | "TAR refused: unsafe, invalid or overlong UTF-8 path" => "مسار غير آمن أو غير صالح أو طويل جداً.",
        "TAR refused: malformed header, checksum, padding or end blocks" => "أرشيف TAR تالف أو غير صالح.",
        "TAR refused: POSIX ustar only; extended formats unsupported" => "TAR: صيغة ustar فقط، الصيغ الممتدة غير مدعومة.",
        "TAR refused: links, special files and extended records unsupported" => "TAR: الروابط والملفات الخاصة والصيغ الممتدة غير مدعومة.",
        "TAR refused: duplicate or conflicting paths" => "TAR: مسارات الملفات مكررة أو متضاربة.",
        "TAR refused: entry larger than 2 MiB" => "TAR: حد الملف 2 ميجابايت.",
        "TAR refused: at most 16 header records" => "TAR: الحد 16 سجلاً.",
        "TAR refused: expanded archive exceeds 2 MiB plus 32 KiB" | "TAR.GZ refused: damaged gzip or expanded archive exceeds 2 MiB plus 32 KiB" => "الأرشيف تالف أو يتجاوز حجم فك الضغط المسموح.",
        "TAR extracted to the other pane and flushed." => "تم استخراج TAR وحفظ الملفات في اللوحة الثانية.",
        "TAR.GZ extracted to the other pane and flushed." => "تم فك ضغط TAR.GZ وحفظ الملفات في اللوحة الثانية.",
        _ => return None,
    })
}

fn fx_from_file(e: storage::FileInfo) -> FxEntry {
    let mut out = NO_FX_ENTRY;
    out.name[..e.name_len].copy_from_slice(&e.name[..e.name_len]);
    out.name_len = e.name_len;
    out.size = e.size as u64;
    out.directory = e.directory;
    out
}

fn fx_from_ntfs(e: storage::NtfsEntry) -> FxEntry {
    FxEntry {
        name: e.name,
        name_len: e.name_len,
        size: e.size,
        directory: e.directory,
        truncated: e.name_truncated,
    }
}

/// Back to FAT's shape, only when it fits whole: a C: row always
/// does; a D: row with a long name or a huge size never gets
/// squeezed into a transfer that would act on a cut name.
fn fx_to_file(e: &FxEntry) -> Option<storage::FileInfo> {
    if e.truncated || e.name_len > storage::MAX_NAME || e.size > u32::MAX as u64 {
        return None;
    }
    let mut out = NO_FILE;
    out.name[..e.name_len].copy_from_slice(&e.name[..e.name_len]);
    out.name_len = e.name_len;
    out.size = e.size as u32;
    out.directory = e.directory;
    Some(out)
}

/// Human size for a row: exact bytes stay in the selection line,
/// the row itself stays readable for a 4 GiB NTFS file.
fn fx_size_text(size: u64, out: &mut Buf) {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = size;
    let mut unit = 0;
    while value >= 1024 && unit < 4 {
        value /= 1024;
        unit += 1;
    }
    if unit == 0 {
        out.n(size).s(" B");
    } else {
        // One decimal, from the exact size, never rounded up
        // into the next unit's clothes.
        let whole = size >> (10 * unit);
        let tenth = ((size >> (10 * unit - 4)) & 0xf) * 10 / 16;
        out.n(whole).s(".").n(tenth).s(" ").s(UNITS[unit]);
    }
}

/// What a row is, for its icon: folder, picture, video, sound,
/// text, program, archive, PDF, disk image, or a plain file.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FxKind {
    Folder,
    Image,
    Video,
    Audio,
    Text,
    Program,
    Archive,
    Pdf,
    Disk,
    File,
}

fn fx_kind(name: &[u8], directory: bool) -> FxKind {
    if directory {
        return FxKind::Folder;
    }
    let ext = extension(name);
    let is = |list: &[&[u8]]| list.iter().any(|x| ext.eq_ignore_ascii_case(x));
    if is(&[b"BMP", b"PNG", b"JPG", b"JPEG", b"GIF", b"WEBP", b"ICO", b"SVG"]) {
        FxKind::Image
    } else if is(&[b"AVI", b"MP4", b"MOV", b"M4V", b"MKV", b"WEBM", b"MPG", b"MPEG"]) {
        FxKind::Video
    } else if is(&[b"WAV", b"MP3", b"OGG", b"FLAC", b"M4A", b"AAC"]) {
        FxKind::Audio
    } else if is(&[b"TXT", b"MD", b"LOG", b"INI", b"CFG", b"RS", b"C", b"H", b"PY", b"JS", b"HTML", b"CSS", b"JSON", b"CSV"]) {
        FxKind::Text
    } else if is(&[b"EXE", b"DLL", b"EFI", b"BAT", b"CMD", b"MSI", b"COM"]) {
        FxKind::Program
    } else if is(&[b"ZIP", b"RAR", b"7Z", b"TAR", b"GZ", b"TGZ", b"BZ2", b"XZ"]) {
        FxKind::Archive
    } else if is(&[b"PDF"]) {
        FxKind::Pdf
    } else if is(&[b"ISO", b"IMG", b"VHD", b"VHDX", b"VMDK"]) {
        FxKind::Disk
    } else {
        FxKind::File
    }
}

/// One clean native icon, drawn from shapes (no test squares, no
/// borrowed artwork): a folder, a page with its kind's mark, a
/// drive.  `s` is 1 in a row, 2 in the preview.  The palette is
/// Flow blue and paper white; orange stays confirm/loading, so
/// even the archive and PDF marks keep to blue/red paper tones
/// the rows already used, never the confirm orange.
fn draw_fx_icon(c: &Canvas, x: i32, y: i32, kind: FxKind, s: i32) {
    let blue = Color::hex(0x4da3ff);
    let pale = Color::hex(0x7dbdff);
    let paper = Color::hex(0xe8edff);
    let ink = Color::hex(0x33415e);
    match kind {
        FxKind::Folder => {
            c.rounded_rect(x, y + 5 * s, 26 * s, 16 * s, 5 * s, blue, 255);
            c.rounded_rect(x, y + 2 * s, 13 * s, 6 * s, 3 * s, pale, 255);
            c.rect_alpha(x + 2 * s, y + 9 * s, 22 * s, s, WHITE, 70);
        }
        FxKind::Disk => {
            c.rounded_rect(x, y + 4 * s, 26 * s, 17 * s, 5 * s, Color::hex(0x2a5582), 255);
            c.rounded_stroke(x, y + 4 * s, 26 * s, 17 * s, 5 * s, pale, 220);
            c.circle(x + 8 * s, y + 12 * s, 3 * s, pale, 255);
            c.rect_alpha(x + 14 * s, y + 10 * s, 8 * s, s, WHITE, 150);
            c.rect_alpha(x + 14 * s, y + 14 * s, 8 * s, s, WHITE, 100);
        }
        _ => {
            // The page every file kind shares, folded corner and
            // all, with the kind drawn on it.
            let px = x + 4 * s;
            c.rounded_rect(px, y + s, 18 * s, 22 * s, 4 * s, paper, 240);
            c.triangle(
                (px + 12 * s, y + s),
                (px + 18 * s, y + 7 * s),
                (px + 12 * s, y + 7 * s),
                pale,
                255,
            );
            match kind {
                FxKind::Image => {
                    c.circle(px + 6 * s, y + 8 * s, 2 * s, Color::hex(0xffc94d), 255);
                    c.triangle(
                        (px + 3 * s, y + 19 * s),
                        (px + 9 * s, y + 11 * s),
                        (px + 13 * s, y + 19 * s),
                        Color::hex(0x3fae6a),
                        255,
                    );
                    c.triangle(
                        (px + 9 * s, y + 19 * s),
                        (px + 13 * s, y + 13 * s),
                        (px + 16 * s, y + 19 * s),
                        Color::hex(0x2c7a4b),
                        255,
                    );
                }
                FxKind::Video => {
                    c.rounded_rect(px + 2 * s, y + 6 * s, 14 * s, 12 * s, 3 * s,
                                   Color::hex(0x16314e), 255);
                    c.triangle(
                        (px + 7 * s, y + 9 * s),
                        (px + 7 * s, y + 15 * s),
                        (px + 12 * s, y + 12 * s),
                        WHITE,
                        255,
                    );
                }
                FxKind::Audio => {
                    c.circle(px + 6 * s, y + 17 * s, 3 * s, blue, 255);
                    c.circle(px + 13 * s, y + 15 * s, 3 * s, blue, 255);
                    c.rect_alpha(px + 8 * s, y + 6 * s, 2 * s, 11 * s, blue, 255);
                    c.rect_alpha(px + 15 * s, y + 4 * s, 2 * s, 11 * s, blue, 255);
                    c.line(px + 8 * s, y + 6 * s, px + 17 * s, y + 4 * s,
                           2 * s, blue, 255);
                }
                FxKind::Text => {
                    for i in 0..4 {
                        c.rect_alpha(px + 4 * s, y + (9 + i * 3) * s,
                                     (10 - (i % 2) * 3) * s, s, ink, 170);
                    }
                }
                FxKind::Program => {
                    c.rounded_rect(px + 2 * s, y + 6 * s, 14 * s, 12 * s, 3 * s,
                                   Color::hex(0x16314e), 255);
                    c.line(px + 5 * s, y + 9 * s, px + 8 * s, y + 12 * s, 2 * s,
                           Color::hex(0x5fd9f5), 255);
                    c.line(px + 8 * s, y + 12 * s, px + 5 * s, y + 15 * s, 2 * s,
                           Color::hex(0x5fd9f5), 255);
                    c.rect_alpha(px + 10 * s, y + 15 * s, 4 * s, s,
                                 Color::hex(0x5fd9f5), 255);
                }
                FxKind::Archive => {
                    c.rect_alpha(px + 7 * s, y + s, 4 * s, 22 * s,
                                 Color::hex(0xff695c), 255);
                    for i in 0..4 {
                        c.rect_alpha(px + 8 * s, y + (3 + i * 5) * s, 2 * s, 2 * s,
                                     WHITE, 220);
                    }
                }
                FxKind::Pdf => {
                    c.rounded_rect(px + 2 * s, y + 12 * s, 14 * s, 7 * s, 2 * s,
                                   Color::hex(0xd64541), 255);
                    c.rect_alpha(px + 5 * s, y + 14 * s, 2 * s, 3 * s, WHITE, 255);
                    c.rect_alpha(px + 9 * s, y + 14 * s, 2 * s, 3 * s, WHITE, 255);
                    c.rect_alpha(px + 13 * s, y + 14 * s, 2 * s, 3 * s, WHITE, 255);
                }
                _ => {
                    c.rect_alpha(px + 4 * s, y + 10 * s, 10 * s, s, ink, 140);
                    c.rect_alpha(px + 4 * s, y + 14 * s, 7 * s, s, ink, 100);
                }
            }
        }
    }
}

/// A name or path as drawn: shaped Arabic included (text_bytes
/// alone would drop every Arabic byte), cut to the room whole
/// characters at a time.
fn draw_fx_name(c: &Canvas, x: i32, y: i32, bytes: &[u8], width: i32,
                bold: bool, color: Color) {
    let text = core::str::from_utf8(bytes).unwrap_or("?");
    let shown = fit_ascii(text, width, bold);
    draw_text(
        c,
        if bold { Style::UiBold } else { Style::Ui },
        x,
        y,
        shown,
        color,
        rtl_text(shown),
    );
}

fn pane_rect(w: Window, pane: usize) -> (i32, i32, i32, i32) {
    let pw = (w.w - 44) / 2;
    (
        w.x + 16 + pane as i32 * (pw + 12),
        w.y + 138,
        pw,
        (w.h - 104 - 138).max(120),
    )
}

fn files_visible(w: Window) -> usize {
    let (_, _, _, ph) = pane_rect(w, 0);
    // 28px at the pane's foot is the page bar (prev/next, page
    // x/y, rows a-b of the exact total); rows never run under it.
    (((ph - 46 - 28) / ROW).max(1) as usize).min(storage::MAX_LISTED)
}

/// C:/D: chips in each pane's header; both show only when an
/// NTFS volume really mounted, and clicking one puts that pane
/// on that drive's root.
fn drive_rect(w: Window, pane: usize, i: usize) -> (i32, i32, i32, i32) {
    let (px, py, pw, _) = pane_rect(w, pane);
    let slot = (0..i).filter(|&d| drive_visible(d as u8)).count() as i32;
    (px + pw - (drive_slots() as i32 * 40 + 8) + slot * 40, py + 9, 36, 22)
}

/// Page bar buttons inside a pane's foot: 0 prev, 1 next.
fn page_rect(w: Window, pane: usize, i: usize) -> (i32, i32, i32, i32) {
    let (px, py, pw, ph) = pane_rect(w, pane);
    if i == 0 {
        (px + 10, py + ph - 25, 64, 20)
    } else {
        (px + pw - 74, py + ph - 25, 64, 20)
    }
}

fn tab_rect(w: Window, tab: usize) -> (i32, i32, i32, i32) {
    (w.x + 16 + tab as i32 * 166, w.y + 54, 158, 32)
}

fn search_rect(w: Window) -> (i32, i32, i32, i32) {
    (w.x + 16, w.y + 94, 256, 36)
}

fn sort_rect(w: Window, i: usize) -> (i32, i32, i32, i32) {
    (w.x + 284 + i as i32 * 84, w.y + 93, 78, 38)
}

/// Paste, between the sorting and the trash: the button and the
/// file clipboard's own indicator in one place, so what Ctrl+V
/// would do is never a guess.
fn paste_rect(w: Window) -> (i32, i32, i32, i32) {
    (w.x + 548, w.y + 93, (w.w - 692).clamp(84, 188), 38)
}

/// Preview, Edit, New Folder, Rename, Delete, Copy, Move, then the
/// one conditional place: Run program, Extract ZIP or Create ZIP.
fn action_rect(w: Window, i: usize) -> (i32, i32, i32, i32) {
    const PLACES: [(i32, i32); 8] = [
        (16, 92),
        (116, 66),
        (190, 112),
        (310, 92),
        (410, 80),
        (498, 96),
        (602, 96),
        (706, 158),
    ];
    let (x, bw) = PLACES[i];
    // A narrower window keeps the conditional button on screen by
    // letting it sit against the right edge instead.
    let x = if i == 7 { (w.w - 16 - bw).min(x) } else { x };
    (w.x + x, w.y + w.h - 62, bw, 38)
}

fn preview_rect(w: Window) -> (i32, i32, i32, i32) {
    let pw = (w.w - 170).clamp(360, 680);
    let ph = (w.h - 150).clamp(260, 460);
    (w.x + (w.w - pw) / 2, w.y + 78, pw, ph)
}

fn preview_lines(w: Window, pdf_navigation: bool) -> usize {
    let (_, _, _, ph) = preview_rect(w);
    let footer = if pdf_navigation { 174 } else { 128 };
    (((ph - footer) / 20).max(1) as usize).min(24)
}

/// The longest byte prefix that fits, without slicing a `str` a
/// long FAT name never promised to be.
fn fit_bytes(bytes: &[u8], width: i32) -> &[u8] {
    let mut used = 0;
    let mut n = 0;
    for &b in bytes {
        let advance = font::UI.glyph(b).map_or(0, |g| g.advance as i32);
        if used + advance > width {
            break;
        }
        used += advance;
        n += 1;
    }
    &bytes[..n]
}

fn extension(name: &[u8]) -> &[u8] {
    match name.iter().rposition(|&b| b == b'.') {
        Some(i) if i + 1 < name.len() => &name[i + 1..],
        _ => &[],
    }
}

fn has_extension(name: &[u8], ext: &[u8]) -> bool {
    extension(name).eq_ignore_ascii_case(ext)
}

/// The one decompression scratch, shared by checking and writing:
/// disk work runs with interrupts off in one task.
fn archive_scratch() -> &'static mut [u8] {
    static mut SCRATCH: [u8; archive::MAX_ENTRY] = [0; archive::MAX_ENTRY];
    unsafe { &mut *ptr::addr_of_mut!(SCRATCH) }
}

/// Extraction plans live off the UI stack. Like archive_scratch,
/// callers hold the desktop's disk lock and never retain this across
/// another archive operation.
fn archive_plan_scratch() -> &'static mut [archive::PlanStep; archive::MAX_PLAN] {
    static mut PLAN: [archive::PlanStep; archive::MAX_PLAN] = [archive::NO_STEP; archive::MAX_PLAN];
    unsafe { &mut *ptr::addr_of_mut!(PLAN) }
}

/// Read and check one supported archive whole.  The buffers are static for the
/// same reason the writer's copy buffer is: disk work runs with
/// interrupts off in one task, and no UI stack should hold them.
fn read_archive(
    path: &[u8],
) -> Result<(&'static [u8], [archive::Entry; archive::MAX_ENTRIES], usize), &'static str> {
    static mut BUFFER: [u8; archive::MAX_ARCHIVE] = [0; archive::MAX_ARCHIVE];
    static mut TAR: [u8; archive::MAX_TAR_IMAGE] = [0; archive::MAX_TAR_IMAGE];
    let kind = archive::Kind::from_name(path).ok_or("Archive refused: unsupported extension")?;
    let size = storage::file_size(path).ok_or("Archive refused: not a readable file")? as usize;
    if size > archive::MAX_ARCHIVE {
        return Err("Archive refused: input larger than 512 KiB");
    }
    let buffer = unsafe { &mut *ptr::addr_of_mut!(BUFFER) };
    let read = storage::read_file(path, buffer).ok_or("Archive refused: disk read failed")?;
    if read != size {
        return Err("Archive refused: short read, nothing used");
    }
    let input: &'static [u8] = unsafe { &(&*ptr::addr_of!(BUFFER))[..read] };
    let bytes: &'static [u8] = if kind == archive::Kind::TarGzip {
        let expanded = unsafe { &mut *ptr::addr_of_mut!(TAR) };
        let len = browser::decode_gzip(input, expanded)
            .map_err(|_| "TAR.GZ refused: damaged gzip or expanded archive exceeds 2 MiB plus 32 KiB")?;
        &expanded[..len]
    } else { input };
    let mut entries = [archive::NO_ENTRY; archive::MAX_ENTRIES];
    let count = if kind == archive::Kind::Zip {
        archive::parse(bytes, &mut entries, archive_scratch())?
    } else {
        archive::parse_tar(bytes, &mut entries)?
    };
    archive::plan(&entries[..count], archive_plan_scratch())
        .map_err(|msg| archive_error(kind, msg))?;
    Ok((bytes, entries, count))
}

/// The common extraction plan and guarded writer originally served ZIP.
/// Preserve old ZIP diagnostics and accurately label shared refusals for TAR.
fn archive_error(kind: archive::Kind, msg: &'static str) -> &'static str {
    if kind == archive::Kind::Zip { return msg; }
    match msg {
        "ZIP refused: destination is protected; nothing written" => "Archive refused: destination is protected; nothing written",
        "ZIP refused: code and the account file are never extracted; nothing written" =>
            "Archive refused: code and the account file are never extracted; nothing written",
        "ZIP refused: a name already exists in the other pane; nothing written" =>
            "Archive refused: a name already exists in the other pane; nothing written",
        "ZIP refused: more than 32 extraction paths" => "Archive refused: more than 32 extraction paths",
        "ZIP refused: file and folder paths conflict" => "Archive refused: file and folder paths conflict",
        "ZIP refused: destination folder path is too long" => "Archive refused: destination folder path is too long",
        _ => msg,
    }
}

impl Desktop {
    fn fx_active(&self) -> usize {
        self.fx_tabs[self.fx_tab].active.min(1)
    }

    fn fx_meta(&self, pane: usize) -> PaneMeta {
        self.fx_tabs[self.fx_tab].panes[pane]
    }

    fn fx_selected(&self, pane: usize) -> Option<FxEntry> {
        self.fx_selected_at[pane]
            .filter(|&i| i < self.fx_counts[pane])
            .map(|i| self.fx_entries[pane][i])
    }

    /// How many rows of a pane are marked.  One bit per listing
    /// index, and a listing holds at most 128, so the whole
    /// selection is one word and marking a range is arithmetic,
    /// not a second list to keep in step with the disk.
    fn fx_marked_count(&self, pane: usize) -> usize {
        self.fx_marked[pane].count_ones() as usize
    }

    /// The marked rows in the order they are shown, so a batch
    /// copies and reports in the order on screen.  A row the
    /// search hid was already unmarked when it hid, so nothing
    /// here can act from behind the filter.
    fn fx_marked_rows(
        &self,
        pane: usize,
        out: &mut [usize; storage::MAX_LISTED],
    ) -> usize {
        let mut view = [0; storage::MAX_LISTED];
        let n = self.fx_view(pane, &mut view);
        let mut count = 0;
        for &i in &view[..n] {
            if self.fx_marked[pane] & (1u128 << i) != 0 {
                out[count] = i;
                count += 1;
            }
        }
        count
    }

    fn fx_marked_bytes(&self, pane: usize) -> u64 {
        (0..self.fx_counts[pane])
            .filter(|&i| self.fx_marked[pane] & (1u128 << i) != 0)
            .map(|i| self.fx_entries[pane][i].size)
            .sum()
    }

    /// One row, or none: the plain click, the arrows and every
    /// refresh go through here so the marks, the primary row and
    /// the range anchor can never disagree.
    fn fx_set_single(&mut self, pane: usize, at: Option<usize>) {
        self.fx_selected_at[pane] = at;
        self.fx_anchor[pane] = at;
        self.fx_marked[pane] = at.map_or(0, |i| 1u128 << i);
    }

    fn fx_log_selection(&self, pane: usize) {
        serial::write(b"files: selection pane=");
        serial::num(pane as u64);
        serial::write(b" count=");
        serial::num(self.fx_marked_count(pane) as u64);
        serial::write(b" bytes=");
        serial::num(self.fx_marked_bytes(pane));
        serial::write(b"\n");
    }

    /// The one-file doors, refused in words while several rows are
    /// marked rather than silently acting on the last one touched.
    fn fx_many_refused(&mut self) -> bool {
        if self.fx_marked_count(self.fx_active()) > 1 {
            self.files_status =
                "That works on one file; click one row plainly first. Copy, Move and Delete take them all.";
            serial::write(b"files: one-file action refused, several rows marked\n");
            true
        } else {
            false
        }
    }

    fn fx_protected(entry: &FxEntry) -> bool {
        let name = &entry.name[..entry.name_len];
        [b"EXE".as_slice(), b"EFI", b"DLL"]
            .iter()
            .any(|ext| extension(name).eq_ignore_ascii_case(ext))
            || name.eq_ignore_ascii_case(b"FLOWACCT.DAT")
    }

    /// The pane as shown: the page storage already searched and
    /// sorted (list_dir_sorted_page / ntfs_list_dir_sorted_page),
    /// in that order.  Indices are page-local, like the marks.
    fn fx_view(&self, pane: usize, out: &mut [usize; storage::MAX_LISTED]) -> usize {
        for (i, slot) in out.iter_mut().enumerate().take(self.fx_counts[pane]) {
            *slot = i;
        }
        self.fx_counts[pane]
    }

    fn fx_drive(&self, pane: usize) -> u8 {
        self.fx_meta(pane).drive
    }

    /// Refuse a write-shaped action on D: in the system language.
    /// True when refused; callers stop there, nothing half-done.
    fn fx_readonly_refused(&mut self, pane: usize) -> bool {
        if self.fx_drive(pane) == USB_DRIVE {
            self.files_status = FX_USB_RO;
            serial::write(b"files: USB read-only refusal\n");
            true
        } else if self.fx_drive(pane) != 0 {
            self.files_status = FX_RO;
            serial::write(b"files: D: read-only refusal\n");
            true
        } else {
            false
        }
    }

    fn fx_path(&self, pane: usize, name: &[u8], out: &mut [u8; 384]) -> usize {
        let meta = self.fx_meta(pane);
        Self::fx_join(&meta.path[..meta.path_len], name, out)
    }

    /// One folder and one name under it.  A D: folder holds 192
    /// bytes and a name 128, so 384 fits every real join; a join
    /// that somehow does not fit returns usize::MAX instead of a
    /// silently cut path, and callers that could meet it check.
    fn fx_join(base: &[u8], name: &[u8], out: &mut [u8; 384]) -> usize {
        let need = base.len() + usize::from(!base.is_empty()) + name.len();
        if need > out.len() {
            return usize::MAX;
        }
        let mut n = 0;
        for &b in base {
            out[n] = b;
            n += 1;
        }
        if n > 0 {
            out[n] = b'/';
            n += 1;
        }
        for &b in name {
            out[n] = b;
            n += 1;
        }
        n
    }

    /// The places the file clipboard never touches, either way:
    /// Mozilla's trust roots and the trash's own folder.  The
    /// account verifier is never even listed, and the writer
    /// refuses all three again underneath.
    fn fx_clip_protected_place(path: &[u8]) -> bool {
        let first = path
            .split(|&b| b == b'/' || b == b'\\')
            .find(|part| !part.is_empty())
            .unwrap_or(&[]);
        first.eq_ignore_ascii_case(b"FLOWCA") || first.eq_ignore_ascii_case(b"FLOWTRSH")
    }

    /// Read one pane's current page off its drive.  `keep` is
    /// the automatic-refresh shape: page, scroll and the marked
    /// rows (by name) survive a change under the pane, so a
    /// program writing a file never throws the user's place
    /// away.  Without it, selection clears as it always did.
    fn fx_refresh_pane_keep(&mut self, pane: usize, keep: bool) {
        // Marked names before the re-read, static because 128
        // names of 128 bytes have no business on the UI stack.
        static mut KEPT: [[u8; 128]; storage::MAX_LISTED] =
            [[0; 128]; storage::MAX_LISTED];
        static mut KEPT_LENS: [usize; storage::MAX_LISTED] =
            [0; storage::MAX_LISTED];
        let mut kept = 0usize;
        let mut primary = [0u8; 128];
        let mut primary_len = 0usize;
        if keep {
            for i in 0..self.fx_counts[pane] {
                if self.fx_marked[pane] & (1u128 << i) != 0 {
                    let e = self.fx_entries[pane][i];
                    unsafe {
                        (*ptr::addr_of_mut!(KEPT))[kept] = e.name;
                        (*ptr::addr_of_mut!(KEPT_LENS))[kept] = e.name_len;
                    }
                    kept += 1;
                }
            }
            if let Some(e) = self.fx_selected(pane) {
                primary = e.name;
                primary_len = e.name_len;
            }
        }
        let scroll = self.fx_scroll[pane];
        // Fetch, and if the folder shrank past this page, land
        // on its real last page instead of an empty lie.
        loop {
            let meta = self.fx_meta(pane);
            let (written, total) = if meta.drive == USB_DRIVE {
                match usb::list_storage_path(&meta.path[..meta.path_len]) {
                    Ok(list) => {
                        self.files_status = if list.truncated { FX_USB_PARTIAL } else { FX_USB_RO };
                        let mut n = 0;
                        let needle = &meta.query[..meta.query_len];
                        for e in &list.entries[..list.count] {
                            let name = &e.name[..e.name_len];
                            if !needle.is_empty() && !name.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle)) { continue; }
                            let mut row = NO_FX_ENTRY;
                            row.name[..name.len()].copy_from_slice(name);
                            row.name_len = name.len();
                            row.size = e.size as u64;
                            row.directory = e.directory;
                            self.fx_entries[pane][n] = row;
                            n += 1;
                        }
                        self.fx_entries[pane][..n].sort_unstable_by(|a,b| {
                            let an = &a.name[..a.name_len]; let bn = &b.name[..b.name_len];
                            let order = match meta.sort {
                                1 => a.size.cmp(&b.size),
                                2 => extension(an).cmp(extension(bn)),
                                _ => an.cmp(bn),
                            }.then_with(|| an.cmp(bn));
                            b.directory.cmp(&a.directory).then(if meta.desc { order.reverse() } else { order })
                        });
                        (n,n)
                    }
                    Err(_) => { self.files_status = FX_USB_ERROR; (0,0) }
                }
            } else if meta.drive == 1 {
                let mut page = [storage::NO_NTFS_ENTRY; FX_PAGE];
                let got = disk(|| {
                    storage::ntfs_list_dir_sorted_page(
                        &meta.path[..meta.path_len],
                        &meta.query[..meta.query_len],
                        meta.sort,
                        meta.desc,
                        meta.page_start,
                        &mut page,
                    )
                });
                for i in 0..got.0 {
                    self.fx_entries[pane][i] = fx_from_ntfs(page[i]);
                }
                got
            } else {
                let mut page = [NO_FILE; FX_PAGE];
                let got = disk(|| {
                    storage::list_dir_sorted_page(
                        &meta.path[..meta.path_len],
                        &meta.query[..meta.query_len],
                        meta.sort,
                        meta.desc,
                        meta.page_start,
                        &mut page,
                    )
                });
                for i in 0..got.0 {
                    self.fx_entries[pane][i] = fx_from_file(page[i]);
                }
                got
            };
            self.fx_counts[pane] = written;
            let meta = &mut self.fx_tabs[self.fx_tab].panes[pane];
            meta.total = total;
            meta.seen_change = storage::change_generation();
            if written == 0 && total > 0 && meta.page_start >= total {
                meta.page_start = (total - 1) / FX_PAGE * FX_PAGE;
                continue;
            }
            break;
        }
        self.fx_set_single(pane, None);
        self.fx_scroll[pane] = if keep { scroll } else { 0 };
        if keep && kept > 0 {
            let mut marks = 0u128;
            let mut primary_at = None;
            for i in 0..self.fx_counts[pane] {
                let e = self.fx_entries[pane][i];
                let name = &e.name[..e.name_len];
                for k in 0..kept {
                    let (kept_name, kept_len) = unsafe {
                        (
                            (*ptr::addr_of!(KEPT))[k],
                            (*ptr::addr_of!(KEPT_LENS))[k],
                        )
                    };
                    if name.eq_ignore_ascii_case(&kept_name[..kept_len]) {
                        marks |= 1u128 << i;
                    }
                }
                if primary_len > 0
                    && name.eq_ignore_ascii_case(&primary[..primary_len])
                {
                    primary_at = Some(i);
                }
            }
            self.fx_marked[pane] = marks;
            self.fx_selected_at[pane] =
                primary_at.filter(|&i| marks & (1u128 << i) != 0);
            self.fx_anchor[pane] = self.fx_selected_at[pane];
        }
        let visible = files_visible(self.windows[FILES]);
        self.fx_scroll[pane] = self.fx_scroll[pane]
            .min(max_scroll(self.fx_counts[pane], visible));
    }

    fn fx_refresh_pane(&mut self, pane: usize) {
        self.fx_refresh_pane_keep(pane, false);
    }

    /// Automatic refresh: a C: pane whose folder changed since
    /// it was read (a program, the Terminal, the other pane)
    /// re-reads its page in place.  One generation compare when
    /// nothing changed, so no frame pays for a disk read; D:
    /// never changes inside Flow and is never re-read here.
    /// Half-asked questions, a drag, the trash and the preview
    /// own the screen first: the refresh waits, it does not
    /// yank a name out from under a question.
    pub(super) fn fx_watch_changes(&mut self) -> bool {
        let w = self.windows[FILES];
        if !w.open || w.minimized || w.desktop != self.vdesk_current
            || self.fx_drag.is_some() || self.fx_trash_open
            || self.fx_preview_open || self.confirm_delete
            || self.rename_open
        {
            return false;
        }
        let generation = storage::change_generation();
        let mut changed = false;
        for pane in 0..2 {
            let meta = self.fx_meta(pane);
            if meta.drive == 0
                && meta.seen_change != generation
                && storage::changed_since(
                    meta.seen_change,
                    &meta.path[..meta.path_len],
                )
            {
                self.fx_refresh_pane_keep(pane, true);
                serial::write(b"files: auto-refresh pane=");
                serial::num(pane as u64);
                serial::write(b" total=");
                serial::num(self.fx_meta(pane).total as u64);
                serial::write(b"\n");
                changed = true;
            } else if meta.drive == 0 && meta.seen_change != generation {
                // Changed elsewhere on C:: remember the generation
                // so this pane is not re-asked every turn.
                self.fx_tabs[self.fx_tab].panes[pane].seen_change =
                    generation;
            }
        }
        changed
    }

    /// Move a pane by whole pages.  Selection and marks are
    /// page-local and clear here, said on the pane itself, so
    /// nothing acts on a row from a page no longer shown.
    fn fx_page_move(&mut self, pane: usize, delta: i32) {
        let meta = self.fx_meta(pane);
        let pages = meta.total.div_ceil(FX_PAGE).max(1);
        let here = meta.page_start / FX_PAGE;
        let next = (here as i64 + delta as i64).clamp(0, pages as i64 - 1)
            as usize;
        if next == here {
            return;
        }
        self.fx_tabs[self.fx_tab].panes[pane].page_start = next * FX_PAGE;
        self.fx_refresh_pane(pane);
        serial::write(b"files: page pane=");
        serial::num(pane as u64);
        serial::write(b" drive=");
        serial::write(match meta.drive { 0 => b"C", 1 => b"D", _ => b"USB" });
        serial::write(b" page=");
        serial::num((next + 1) as u64);
        serial::write(b"/");
        serial::num(pages as u64);
        serial::write(b" total=");
        serial::num(self.fx_meta(pane).total as u64);
        serial::write(b"\n");
    }

    /// Switch the focused pane to a drive's root: C: FLOWDATA or
    /// D: NTFS (read-only, volume label in the pane title).
    fn fx_go_drive(&mut self, pane: usize, drive: u8) {
        if !drive_visible(drive) {
            self.files_status = if drive == USB_DRIVE { FX_USB_ERROR } else { FX_NO_NTFS };
            return;
        }
        let meta = &mut self.fx_tabs[self.fx_tab].panes[pane];
        meta.drive = drive;
        meta.path = [0; 192];
        meta.path_len = 0;
        meta.query_len = 0;
        meta.page_start = 0;
        self.fx_search_focus = false;
        self.fx_refresh_pane(pane);
        self.confirm_delete = false;
        self.rename_open = false;
        self.fx_preview_open = false;
        self.fx_last_click = None;
        if drive != USB_DRIVE {
            self.files_status = if drive == 1 { FX_RO } else { "" };
        }
        self.fx_log_panes(b"drive switched;");
    }

    /// Both panes off the disk again.  The tabs, folders, searches
    /// and sorting stay; selections and half-asked questions do not,
    /// because the disk under them may just have changed.
    pub(super) fn refresh_files(&mut self) {
        self.fx_refresh_pane(0);
        self.fx_refresh_pane(1);
        self.fx_preview_open = false;
        self.preview_len = 0;
        self.preview_scroll = 0;
        self.confirm_delete = false;
        self.rename_open = false;
        self.rename_len = 0;
        self.fx_last_click = None;
        self.fx_refresh_trash();
    }

    fn fx_log_panes(&self, what: &[u8]) {
        serial::write(b"files: ");
        serial::write(what);
        serial::write(b" tab=");
        serial::num((self.fx_tab + 1) as u64);
        serial::write(b"/");
        serial::num(self.fx_tab_count as u64);
        for pane in 0..2 {
            let meta = self.fx_meta(pane);
            serial::write(if pane == 0 { b" left=" } else { b" right=" });
            serial::write(drive_prefix(meta.drive));
            serial::write(&meta.path[..meta.path_len]);
            serial::write(b" (");
            serial::num(self.fx_counts[pane] as u64);
            serial::write(b"/");
            serial::num(meta.total as u64);
            serial::write(b")");
        }
        serial::write(b" active=");
        serial::num(self.fx_active() as u64);
        serial::write(b"\n");
    }

    fn fx_go(&mut self, pane: usize, path: &[u8]) {
        let limit = 192;
        if path.len() > limit {
            self.files_status = FX_PATH_LONG;
            return;
        }
        let meta = &mut self.fx_tabs[self.fx_tab].panes[pane];
        meta.path = [0; 192];
        meta.path[..path.len()].copy_from_slice(path);
        meta.path_len = path.len();
        meta.query_len = 0;
        meta.page_start = 0;
        self.fx_refresh_pane(pane);
        self.confirm_delete = false;
        self.rename_open = false;
        self.fx_preview_open = false;
        self.fx_last_click = None;
        self.fx_log_panes(b"opened a folder;");
    }

    fn fx_back(&mut self, pane: usize) {
        let meta = self.fx_meta(pane);
        if meta.path_len == 0 {
            return;
        }
        let n = meta.path[..meta.path_len]
            .iter()
            .rposition(|&b| b == b'/')
            .unwrap_or(0);
        let path = meta.path;
        self.fx_go(pane, &path[..n]);
    }

    fn fx_open_selected(&mut self, pane: usize) {
        if self.fx_marked_count(pane) > 1 {
            self.files_status =
                "That works on one file; click one row plainly first. Copy, Move and Delete take them all.";
            return;
        }
        let Some(entry) = self.fx_selected(pane) else {
            return;
        };
        if entry.truncated {
            self.files_status = FX_TRUNCATED;
            return;
        }
        if entry.directory {
            let mut out = [0u8; 384];
            let n = self.fx_path(pane, &entry.name[..entry.name_len], &mut out);
            let limit = 192;
            if n > limit {
                self.files_status = FX_PATH_LONG;
                return;
            }
            self.fx_go(pane, &out[..n]);
        } else if self.fx_drive(pane) == USB_DRIVE {
            self.fx_open_preview();
        } else if self.fx_drive(pane) == 1 {
            // D: files open as a preview (text/picture information
            // read off NTFS); programs never run off D:, and
            // Photos/Video read FLOWDATA, so they are not claimed.
            if has_extension(&entry.name[..entry.name_len], b"EXE") {
                self.files_status = FX_RO;
                serial::write(b"files: run off D: refused, read-only\n");
            } else {
                self.fx_open_preview();
            }
        } else if has_extension(&entry.name[..entry.name_len], b"EXE") {
            // Double-click / Enter runs a program through the same
            // checked loader; unsupported ones get its exact refusal.
            let mut out = [0u8; 384];
            let n = self.fx_path(pane, &entry.name[..entry.name_len], &mut out);
            self.launch_pe(&out[..n], b"");
        } else if ["BMP", "PNG", "JPG", "JPEG", "GIF"]
            .iter()
            .any(|x| has_extension(&entry.name[..entry.name_len], x.as_bytes()))
            && self.fx_meta(pane).path_len == 0
        {
            // A root picture opens in Photos, on that picture: the
            // same checked BMP/PNG/JPEG doors, never a second decoder
            // in Files.  A picture in a folder keeps its preview,
            // which says plainly that Photos reads the root.
            self.refresh_photos();
            match self.photo_entries[..self.photo_count]
                .iter()
                .position(|e| e.name[..e.name_len] == entry.name[..entry.name_len])
            {
                Some(i) => {
                    if i != self.photo_at {
                        self.photo_at = i;
                        self.photo_status = "";
                        self.load_photo();
                    }
                    self.windows[PHOTOS].open = true;
                    self.focus(PHOTOS);
                    serial::write(b"files: opened picture in Photos ");
                    serial::write(&entry.name[..entry.name_len]);
                    serial::write(b"\n");
                }
                None => {
                    self.files_status =
                        "Photos shows the first 16 root pictures; this one is past them.";
                }
            }
        } else if ["AVI", "MP4", "MOV", "M4V", "MKV", "WEBM"]
            .iter()
            .any(|x| has_extension(&entry.name[..entry.name_len], x.as_bytes()))
        {
            // A video opens in the Video player from any folder; the
            // player parses the bytes and names any refusal itself
            // (H.264 MP4 is inspected there, not decoded yet).
            let mut out = [0u8; 384];
            let n = self.fx_path(pane, &entry.name[..entry.name_len], &mut out);
            self.open_video_path(&out[..n]);
            self.focus(VIDEO);
            serial::write(b"files: opened video in Video ");
            serial::write(&out[..n]);
            serial::write(b"\n");
        } else {
            self.fx_open_preview();
        }
    }

    fn fx_new_tab(&mut self) {
        if self.fx_tab_count >= FX_TABS {
            self.files_status = "Four tabs is the limit; close one first.";
            return;
        }
        // A new tab starts where this one is, without its searches:
        // the folders are the place, the filter was a moment.
        let mut tab = self.fx_tabs[self.fx_tab];
        tab.panes[0].query_len = 0;
        tab.panes[1].query_len = 0;
        self.fx_tabs[self.fx_tab_count] = tab;
        self.fx_tab = self.fx_tab_count;
        self.fx_tab_count += 1;
        self.fx_search_focus = false;
        self.refresh_files();
        self.fx_log_panes(b"new tab;");
    }

    fn fx_close_tab(&mut self, tab: usize) {
        if self.fx_tab_count <= 1 || tab >= self.fx_tab_count {
            return;
        }
        for i in tab..self.fx_tab_count - 1 {
            self.fx_tabs[i] = self.fx_tabs[i + 1];
        }
        self.fx_tab_count -= 1;
        self.fx_tab = self.fx_tab.min(self.fx_tab_count - 1);
        self.fx_search_focus = false;
        self.refresh_files();
        self.fx_log_panes(b"tab closed;");
    }

    fn fx_switch_tab(&mut self, tab: usize) {
        if tab >= self.fx_tab_count || tab == self.fx_tab {
            return;
        }
        self.fx_tab = tab;
        self.fx_search_focus = false;
        // Read the disk again rather than trusting a listing from
        // before whatever the other tab, or the Terminal, did.
        self.refresh_files();
        self.fx_log_panes(b"tab switched;");
    }

    fn fx_selected_is_exe(&self) -> bool {
        self.fx_drive(self.fx_active()) == 0
            && self.fx_marked_count(self.fx_active()) <= 1
            && self.fx_selected(self.fx_active())
            .is_some_and(|e| !e.directory && has_extension(&e.name[..e.name_len], b"EXE"))
    }

    fn fx_selected_is_archive(&self) -> bool {
        self.fx_drive(self.fx_active()) == 0
            && self.fx_marked_count(self.fx_active()) == 1
            && self.fx_selected(self.fx_active())
            .is_some_and(|e| !e.directory && archive::Kind::from_name(&e.name[..e.name_len]).is_some())
    }

    /// The focused selection as a FLOWDATA path, for the EXE
    /// loader.  A D: row never reaches the loader.
    pub(super) fn fx_selected_path(&self, out: &mut [u8; 96]) -> Option<usize> {
        let pane = self.fx_active();
        if self.fx_drive(pane) != 0 {
            return None;
        }
        let entry = self.fx_selected(pane)?;
        let mut full = [0u8; 384];
        let n = self.fx_path(pane, &entry.name[..entry.name_len], &mut full);
        if n > out.len() {
            return None;
        }
        out[..n].copy_from_slice(&full[..n]);
        Some(n)
    }
}

impl Desktop {
    // ---- the Space preview ---------------------------------------------------

    fn fx_preview_text(&mut self, bytes: &[u8]) {
        self.preview_len = 0;
        let mut len = 0;
        append_bytes(&mut self.preview, &mut len, bytes);
        self.preview_len = len;
    }

    /// Render a requested page from the snapshot, not a changing disk.
    /// The document tree and count are independently validated each time.
    fn fx_pdf_render(&mut self, page:usize) {
        self.preview_scroll = 0;
        self.preview_len = 0;
        self.fx_pdf_image_dims = (0, 0);
        self.fx_preview_note = "Text only; general PDF rendering and editing unavailable.";
        let data = unsafe { &*core::ptr::addr_of!(PDF_PREVIEW_BYTES) };
        let content = unsafe { &mut *core::ptr::addr_of_mut!(PDF_PREVIEW_CONTENT) };
        let Some(data) = data.get(..self.fx_preview_size as usize) else {
            self.fx_pdf_count = 0;
            self.fx_preview_text(b"PDF preview: file size invalid.\n");
            return;
        };
        // Strict scanned-page path: only a validated, single full-page
        // JPEG with no competing drawing or annotations. Never display
        // partly decoded or mismatched pixels on decoder refusal.
        if let Ok(result) = pdf_preview::page_jpeg(data, page, content) {
            if let Ok(image) = result.image {
                self.fx_pdf_count = result.count;
                self.fx_pdf_at = page;
                let scratch = unsafe { &mut *core::ptr::addr_of_mut!(BR_PNG) };
                let pixels = unsafe { &mut *core::ptr::addr_of_mut!(PDF_PREVIEW_PIXELS) };
                match browser::decode_document_jpeg(image.bytes, scratch, pixels, 1024, 1024) {
                    Ok((sw, sh, dw, dh)) if (sw, sh) == (image.width, image.height) => {
                        self.fx_pdf_image_dims = (dw, dh);
                        self.fx_preview_note = "JPEG page (read-only). F: fit page / width; scroll to read.";
                        serial::write(b"files: PDF JPEG page ");
                        serial::num((page + 1) as u64);
                        serial::write(b"/");
                        serial::num(result.count as u64);
                        serial::write(b" source="); serial::num(sw as u64);
                        serial::write(b"x"); serial::num(sh as u64);
                        serial::write(b" fitted="); serial::num(dw as u64);
                        serial::write(b"x"); serial::num(dh as u64);
                        serial::write(b"\n");
                    }
                    Ok(_) => self.fx_preview_text(b"PDF JPEG dimensions did not match. Image refused.\n"),
                    Err(why) => self.fx_preview_text(why.as_bytes()),
                }
                return;
            }
        }
        // Strict vector-only rendering. All content operators must be
        // understood before presenting pixels; unsupported pages fall back
        // to the existing labelled text extraction mode.
        let pixels = unsafe { &mut *core::ptr::addr_of_mut!(PDF_PREVIEW_PIXELS) };
        if let Ok(result) = pdf_preview::page_vector(data,page,content,pixels) {
            if let Ok((dw,dh)) = result.dimensions {
                self.fx_pdf_image_dims=(dw,dh);
                self.fx_pdf_count=result.count;
                self.fx_pdf_at=page;
                self.fx_preview_note="Vector page (filled and stroked paths, read-only). F: fit page / width.";
                serial::write(b"files: PDF vector page ");
                serial::num((page+1) as u64); serial::write(b"/");
                serial::num(result.count as u64); serial::write(b" fitted=");
                serial::num(dw as u64);serial::write(b"x"); serial::num(dh as u64);
                serial::write(b"\n");
                return;
            }
        }
        let heading = b"PDF text operators (ASCII only)\n\n";
        self.preview[..heading.len()].copy_from_slice(heading);
        match pdf_preview::page_text(data,page,content,&mut self.preview[heading.len()..]) {
            Ok(result) => {
                self.fx_pdf_count = result.count;
                self.fx_pdf_at = page;
                match result.text_len {
                    Ok(0) => self.fx_preview_text(b"No supported text operators on this page.\nScanned or non-ASCII PDFs need a full PDF renderer.\n"),
                    Ok(len) => self.preview_len = heading.len() + len,
                    Err(why) => self.fx_preview_text(why.as_bytes()),
                }
                serial::write(b"files: PDF page ");
                serial::num((page+1) as u64);
                serial::write(b"/");
                serial::num(result.count as u64);
                serial::write(b" shown=");
                serial::num(self.preview_len as u64);
                serial::write(b"\n");
            }
            Err(why) => {
                self.fx_pdf_count = 0;
                self.fx_pdf_at = 0;
                self.fx_preview_text(why.as_bytes());
            }
        }
    }

    fn fx_pdf_image_layout(&self, w: Window) -> Option<(i32,i32,i32,i32,i32,i32)> {
        let (sw,sh) = self.fx_pdf_image_dims;
        if sw == 0 || sh == 0 { return None; }
        let (x,y,pw,ph) = preview_rect(w);
        let (vw,vh) = ((pw-76).max(1),(ph-174).max(1));
        let mut dw = (sw as i32).min(vw).max(1);
        let mut dh = ((sh * dw as usize / sw).max(1)) as i32;
        if !self.fx_pdf_fit_width && dh > vh {
            dh = vh; dw = (sw * dh as usize / sh).max(1) as i32;
        }
        Some((x+24,y+92,vw,vh,dw,dh))
    }

    fn fx_pdf_image_toggle(&mut self) {
        if self.fx_pdf_image_dims.0 > 0 {
            self.fx_pdf_fit_width = !self.fx_pdf_fit_width;
            self.preview_scroll = 0;
        }
    }

    fn fx_pdf_step(&mut self, direction: i32) {
        if self.fx_pdf_count == 0 { return }
        let next = if direction < 0 {
            self.fx_pdf_at.saturating_sub(1)
        } else {
            self.fx_pdf_at.saturating_add(1).min(self.fx_pdf_count - 1)
        };
        if next != self.fx_pdf_at {
            self.fx_pdf_render(next);
        }
    }

    /// One preview, read off the disk at the moment Space is pressed:
    /// a folder's real contents, a stored ZIP's checked contents,
    /// the first 4 KiB of a text file, or plain information for code
    /// and binary files.  Nothing is decoded on a guess: a picture
    /// is Photos' job, a WAV is Music's, and both say so here.
    fn fx_open_preview(&mut self) {
        if self.fx_many_refused() {
            return;
        }
        let pane = self.fx_active();
        let Some(entry) = self.fx_selected(pane) else {
            self.files_status = "Select a file or folder first, then Space previews it.";
            return;
        };
        if entry.truncated {
            self.files_status = FX_TRUNCATED;
            return;
        }
        self.fx_preview_name = entry.name;
        self.fx_preview_name_len = entry.name_len;
        self.fx_preview_size = entry.size;
        self.fx_preview_dir = entry.directory;
        self.fx_preview_drive = self.fx_drive(pane);
        self.fx_preview_note = "";
        self.fx_pdf_at = 0;
        self.fx_pdf_count = 0;
        self.fx_pdf_image_dims = (0, 0);
        self.fx_pdf_fit_width = false;
        self.preview_scroll = 0;
        self.preview_len = 0;
        let mut out = [0u8; 384];
        let n = self.fx_path(pane, &entry.name[..entry.name_len], &mut out);
        let name = &entry.name[..entry.name_len];

        if self.fx_preview_drive == USB_DRIVE {
            self.fx_preview_note = FX_USB_PREVIEW;
            if entry.directory {
                self.fx_preview_text(FX_USB_DIR.as_bytes());
            } else if matches!(fx_kind(name, false), FxKind::Text) && entry.size <= 2048 {
                match usb::preview_storage(&out[..n]) {
                    Ok(data) if data.count as u64 == entry.size => {
                        // USB contents are untrusted: never execute or parse rich formats.
                        // Keep only printable ASCII, tabs and line endings.
                        for &b in &data.bytes[..data.count] {
                            self.preview[self.preview_len] = match b {
                                0x20..=0x7e | b'\n' | b'\r' | b'\t' => b,
                                _ => b'.',
                            };
                            self.preview_len += 1;
                        }
                        if self.preview_len == 0 { self.fx_preview_text(b"(empty file)"); }
                        serial::write(b"files: USB preview passed\n");
                    }
                    _ => self.fx_preview_text(FX_USB_ERROR.as_bytes()),
                }
            } else { self.fx_preview_text(FX_USB_PREVIEW.as_bytes()); }
            self.fx_preview_open = true;
            return;
        }
        if entry.directory {
            // One page of the folder, either drive, with the
            // exact total named when the page is not the whole.
            let mut page = [NO_FX_ENTRY; FX_PAGE];
            let (count, total) = if self.fx_preview_drive == 1 {
                let mut ntfs_page = [storage::NO_NTFS_ENTRY; FX_PAGE];
                let got = disk(|| {
                    storage::ntfs_list_dir(&out[..n], 0, &mut ntfs_page)
                });
                for i in 0..got.0 {
                    page[i] = fx_from_ntfs(ntfs_page[i]);
                }
                got
            } else {
                let mut fat_page = [NO_FILE; FX_PAGE];
                let got = disk(|| {
                    storage::list_dir_sorted_page(
                        &out[..n], b"", 0, false, 0, &mut fat_page)
                });
                for i in 0..got.0 {
                    page[i] = fx_from_file(fat_page[i]);
                }
                got
            };
            let entries = &page;
            let mut text = [0u8; 4096];
            let mut len = 0;
            append_num(&mut text, &mut len, total as u64);
            append_bytes(&mut text, &mut len, b" entries in this folder");
            if total > count {
                append_bytes(&mut text, &mut len, b" (first ");
                append_num(&mut text, &mut len, count as u64);
                append_bytes(&mut text, &mut len, b" shown)");
            }
            append_bytes(&mut text, &mut len, b"\n\n");
            for e in &entries[..count] {
                append_bytes(
                    &mut text,
                    &mut len,
                    if e.directory {
                        b"[folder] "
                    } else {
                        b"         "
                    },
                );
                append_bytes(&mut text, &mut len, &e.name[..e.name_len]);
                if !e.directory {
                    append_bytes(&mut text, &mut len, b"  ");
                    append_num(&mut text, &mut len, e.size);
                    append_bytes(&mut text, &mut len, b" B");
                }
                append_bytes(&mut text, &mut len, b"\n");
            }
            if count == 0 {
                append_bytes(&mut text, &mut len, b"(empty)\n");
            }
            self.fx_preview_text(&text[..len]);
            self.fx_preview_note = "Enter or a double click opens it.";
        } else if archive::Kind::from_name(name).is_some() && self.fx_preview_drive == 1 {
            self.fx_preview_text(
                b"An archive on D:. Copy it to C: first to preview or extract.\nNo archive data was read.\n",
            );
            self.fx_preview_note = "D: is read-only; Copy goes to the other pane.";
        } else if let Some(kind) = archive::Kind::from_name(name) {
            match disk(|| read_archive(&out[..n])) {
                Ok((_, entries, count)) => {
                    let mut text = [0u8; 4096];
                    let mut len = 0;
                    append_bytes(&mut text, &mut len, kind.label());
                    append_bytes(&mut text, &mut len, b", checked whole: ");
                    append_num(&mut text, &mut len, count as u64);
                    append_bytes(&mut text, &mut len, match kind {
                        archive::Kind::Zip => b" records, every CRC-32 matching\n\n".as_slice(),
                        archive::Kind::Tar => b" records, header checksums match (no data CRC)\n\n".as_slice(),
                        archive::Kind::TarGzip => b" records, gzip CRC and TAR headers match\n\n".as_slice(),
                    });
                    for (i, e) in entries[..count].iter().enumerate() {
                        // Never cut a UTF-8 name or silently omit a row.
                        if len + e.name_len + 80 > text.len() {
                            append_bytes(&mut text, &mut len, b"... remaining records: ");
                            append_num(&mut text, &mut len, (count - i) as u64);
                            append_bytes(&mut text, &mut len, b"\n");
                            break;
                        }
                        if e.directory { append_bytes(&mut text, &mut len, b"[folder] "); }
                        append_bytes(&mut text, &mut len, &e.name[..e.name_len]);
                        if e.directory { append_bytes(&mut text, &mut len, b"\n"); continue; }
                        append_bytes(&mut text, &mut len, b"  ");
                        append_num(&mut text, &mut len, e.size as u64);
                        append_bytes(&mut text, &mut len,
                            if e.method == 8 { b" B, DEFLATE from " } else { b" B, stored\n" });
                        if e.method == 8 {
                            append_num(&mut text, &mut len, e.stored as u64);
                            append_bytes(&mut text, &mut len, b" B\n");
                        }
                    }
                    self.fx_preview_text(&text[..len]);
                    self.fx_preview_note =
                        if kind == archive::Kind::Zip { "Extract ZIP writes these to the other pane, never over a name." }
                        else { "Extract TAR writes these to the other pane, never over a name." };
                }
                Err(why) => {
                    self.fx_preview_text(why.as_bytes());
                    self.fx_preview_note = "Nothing was extracted.";
                }
            }
        } else if has_extension(name, b"PDF") {
            // Snapshot exactly the named bounded file; navigation never
            // reads a different row or silently follows changes on disk.
            if entry.size > pdf_preview::MAX_PDF as u64 {
                self.fx_preview_text(b"PDF preview: files up to 2 MiB only.\n");
            } else {
                let file = unsafe { &mut *core::ptr::addr_of_mut!(PDF_PREVIEW_BYTES) };
                let data = &mut file[..entry.size as usize];
                let got = if self.fx_preview_drive == 1 {
                    disk(|| storage::ntfs_read_at(&out[..n], 0, data))
                } else {
                    disk(|| storage::read_file(&out[..n], data))
                };
                if got != Some(data.len()) {
                    self.fx_preview_text(b"PDF preview: disk read incomplete; no text claimed.\n");
                } else {
                    self.fx_pdf_render(0);
                }
            }
            if self.fx_pdf_image_dims.0 == 0 { self.fx_preview_note = "Text only; general PDF rendering and editing unavailable."; }
        } else if has_extension(name, b"EXE")
            || has_extension(name, b"EFI")
            || has_extension(name, b"DLL")
        {
            self.fx_preview_text(
                b"Program code. Files never copies, moves, renames or deletes\nEXE, EFI or DLL files; the loader reads and checks them itself.\n",
            );
            self.fx_preview_note = if self.fx_preview_drive == 1 {
                "Programs never run off D:; it is read-only."
            } else if has_extension(name, b"EXE") {
                "Run program, Enter or a double click starts a supported EXE; the loader names any refusal."
            } else {
                "A library or firmware file, not something Files starts."
            };
        } else if ["BMP", "PNG", "JPG", "JPEG", "GIF"]
            .iter()
            .any(|x| has_extension(name, x.as_bytes()))
        {
            self.fx_preview_text(if self.fx_preview_drive == 1 {
                b"A picture on D:. Files does not decode it here and Photos\nreads the FLOWDATA root, so no picture is claimed. Copy it\nto C: (long/Arabic name, up to 32 MiB) to view it there.\n".as_slice()
            } else {
                b"A picture. Photos draws BMP, PNG and JPEG from the FLOWDATA root;\nEnter or a double click opens a root picture there.\n"
            });
        } else if ["AVI", "MP4", "MOV", "M4V", "MKV", "WEBM"]
            .iter()
            .any(|x| has_extension(name, x.as_bytes()))
        {
            self.fx_preview_text(if self.fx_preview_drive == 1 {
                b"A video on D:. Video reads FLOWDATA, so playback from D:\nis not claimed; copy it to C: first if it fits the copy rules.\n".as_slice()
            } else {
                b"A video. Enter or a double click opens it in Video:\nMotion JPEG AVI/MP4 plays; H.264 MP4 is inspected, not decoded yet.\n"
            });
        } else if has_extension(name, b"WAV") {
            self.fx_preview_text(if self.fx_preview_drive == 1 {
                b"Sound on D:. Music plays FLOWDATA root WAVs; playback\nfrom D: is not claimed.\n".as_slice()
            } else {
                b"Sound. Music plays the FLOWDATA root WAVs.\n"
            });
        } else {
            let read = if self.fx_preview_drive == 1 {
                match disk(|| {
                    storage::ntfs_read_at(&out[..n], 0, &mut self.preview)
                }) {
                    Some(read) => read,
                    None => {
                        self.fx_preview_text(
                            b"This D: file could not be read (compressed, encrypted\nor an extension-record file is refused whole by the NTFS\nreader). No preview is claimed for it.\n",
                        );
                        self.fx_preview_open = true;
                        serial::write(b"files: preview refused off D: ");
                        serial::write(&out[..n]);
                        serial::write(b"\n");
                        return;
                    }
                }
            } else {
                disk(|| storage::read_file(&out[..n], &mut self.preview))
                    .unwrap_or(0)
            };
            if self.preview[..read].contains(&0) {
                self.fx_preview_text(b"Binary file: no text preview is claimed for it.\n");
            } else {
                // The text view, bounded at 4 KiB: keep its lines,
                // turn tabs into spaces, and keep valid UTF-8 whole
                // so Arabic text previews as Arabic, shaped by the
                // same draw path as Arabic names.  Invalid bytes and
                // controls become one '?' or nothing, never raw.
                let (mut i, mut len) = (0, 0);
                while i < read {
                    let b = self.preview[i];
                    match b {
                        b'\r' => i += 1,
                        b'\t' => {
                            self.preview[len] = b' ';
                            len += 1;
                            i += 1;
                        }
                        b'\n' | 0x20..=0x7e => {
                            self.preview[len] = b;
                            len += 1;
                            i += 1;
                        }
                        0x80..=0xff => {
                            match browser::decode_utf8(&self.preview[i..read]) {
                                Some((scalar, used))
                                    if scalar >= 0x80
                                        && !(0x202a..=0x202e).contains(&scalar)
                                        && !(0x2066..=0x2069).contains(&scalar) =>
                                {
                                    // In place: len never passes i.
                                    for k in 0..used {
                                        self.preview[len + k] =
                                            self.preview[i + k];
                                    }
                                    len += used;
                                    i += used;
                                }
                                _ => {
                                    self.preview[len] = b'?';
                                    len += 1;
                                    i += 1;
                                    while i < read
                                        && (0x80..0xc0)
                                            .contains(&self.preview[i])
                                    {
                                        i += 1;
                                    }
                                }
                            }
                        }
                        _ => i += 1,
                    }
                }
                self.preview_len = len;
                if entry.size > read as u64 {
                    self.fx_preview_note = if self.fx_preview_drive == 1 {
                        "The first 4 KiB, read off D:; D: stays read-only."
                    } else {
                        "The first 4 KiB; the editor holds 8 KiB."
                    };
                }
                if read == 0 {
                    self.fx_preview_text(b"(empty file)\n");
                }
            }
        }
        self.fx_preview_open = true;
        serial::write(b"files: preview ");
        serial::write(&out[..n]);
        serial::write(b" bytes=");
        serial::num(entry.size);
        serial::write(b" shown=");
        serial::num(self.preview_len as u64);
        serial::write(b"\n");
    }

    // ---- copy, move and the file clipboard -------------------------------------
    //
    // One checked transfer behind three doors: Copy and Move to
    // the other pane, and pasting the file clipboard into the
    // focused folder.  The clipboard is paths, not data -- one
    // folder's marked rows, memory only -- so a paste proves every
    // source against the disk again first, and then the same
    // whole-selection check and the same guarded writer decide.
    // There is no second, weaker write path for Ctrl+V to take.

    /// Why one row may not be copied or moved at all, before any
    /// destination is even named: protected code and the account
    /// file, a name that is not plain 8.3, or a copied file over
    /// the writer's 2 MiB.  A move is metadata, so its size is the
    /// disk's business, not the copy buffer's.
    fn fx_item_refusal(entry: &FxEntry, moving: bool) -> Option<&'static str> {
        let name = &entry.name[..entry.name_len];
        // The writer's own name rule, proved here too, so a name
        // it would refuse mid-transfer (forbidden character,
        // trailing dot, DOS device) refuses the whole selection
        // before the first byte.  Long and Arabic names pass:
        // C: writes them as LFN entries now.
        if entry.truncated {
            Some(FX_TRUNCATED)
        } else if Self::fx_protected(entry) {
            Some("Protected code and the account file are never copied or moved; nothing changed.")
        } else if storage::validate_new_name(name).is_err() {
            Some(FX_COPY_NAME)
        } else if !entry.directory && !moving && entry.size > 2 * 1024 * 1024 {
            Some("A selected file is larger than 2 MiB; nothing changed.")
        } else {
            None
        }
    }

    /// Copy or move the marked rows to the other pane's folder,
    /// under their own names.  Into D: never (read-only), off D:
    /// copy only, through the NTFS copy below; C: to C: keeps
    /// the checked transfer it always had.
    fn fx_transfer(&mut self, moving: bool) {
        let pane = self.fx_active();
        let other = 1 - pane;
        let mut rows = [0; storage::MAX_LISTED];
        let count = self.fx_marked_rows(pane, &mut rows);
        if count == 0 {
            self.files_status = "Select a file first; Copy and Move go to the other pane.";
            return;
        }
        let (a, b) = (self.fx_meta(pane), self.fx_meta(other));
        if a.drive == USB_DRIVE && b.drive == 0 && !moving && count == 1 {
            let entry=self.fx_entries[pane][rows[0]];
            self.fx_copy_usb(a,b,entry);
            return;
        }
        if a.drive == USB_DRIVE || b.drive == USB_DRIVE {
            self.files_status = FX_USB_COPY;
            serial::write(b"files: USB transfer refused\n");
            return;
        }
        if b.drive == 1 {
            self.files_status = FX_RO_PASTE;
            serial::write(b"files: transfer into D: refused, read-only\n");
            return;
        }
        if a.drive == 1 && moving {
            self.files_status = FX_RO_MOVE;
            serial::write(b"files: move off D: refused, read-only\n");
            return;
        }
        if a.drive == b.drive
            && a.path[..a.path_len] == b.path[..b.path_len]
        {
            self.files_status = "Both panes show the same folder; open another one first.";
            return;
        }
        let mut wide = [NO_FX_ENTRY; storage::MAX_LISTED];
        for (at, &i) in rows[..count].iter().enumerate() {
            wide[at] = self.fx_entries[pane][i];
        }
        if a.drive == 1 {
            self.fx_copy_from_ntfs(
                &a.path[..a.path_len],
                &b.path[..b.path_len],
                &wide[..count],
            );
            return;
        }
        let mut items = [NO_FILE; storage::MAX_LISTED];
        for at in 0..count {
            match fx_to_file(&wide[at]) {
                Some(item) => items[at] = item,
                None => {
                    self.files_status = FX_COPY_NAME;
                    return;
                }
            }
        }
        self.fx_transfer_items(
            &a.path[..a.path_len],
            &b.path[..b.path_len],
            &items[..count],
            moving,
            0,
        );
    }

    /// Explicit Copy > only, one file up to 2 MiB. Re-resolve the
    /// source path on USB with IRQs enabled, fully read before the
    /// guarded FLOWDATA writer is entered. Never pass the USB path
    /// to the C: writer. Its NewFile door rejects aliases and any
    /// existing filename under the same lock as the write.
    fn fx_copy_usb(&mut self, source:PaneMeta, dest:PaneMeta, entry:FxEntry) {
        if source.drive!=USB_DRIVE || dest.drive!=0 || entry.directory || entry.truncated
            || entry.size>usb::fat::MAX_COPY as u64 || Self::fx_protected(&entry) {
            self.files_status=FX_USB_COPY;
            serial::write(b"files: USB copy limited to one unprotected file up to 2 MiB\n");
            return;
        }
        let name=&entry.name[..entry.name_len];
        let mut src=[0u8;384]; let mut dst=[0u8;384];
        let ns=Self::fx_join(&source.path[..source.path_len],name,&mut src);
        let nd=Self::fx_join(&dest.path[..dest.path_len],name,&mut dst);
        if ns==usize::MAX || nd==usize::MAX {self.files_status=FX_PATH_LONG; return;}
        if disk(||storage::archive_destination(&dest.path[..dest.path_len])
            .and_then(|()|storage::archive_target_free(&dst[..nd]))).is_err() {
            self.files_status=FX_USB_COLLISION;
            serial::write(b"files: USB copy destination refused\n");
            return;
        }
        // Only the desktop task owns these buffers. Fully validate the
        // source with interrupts enabled before entering the disk lock.
        static mut DATA:[u8;usb::fat::MAX_COPY]=[0;usb::fat::MAX_COPY];
        static mut CHECK:[u8;64*1024]=[0;64*1024];
        let data=unsafe{&mut *ptr::addr_of_mut!(DATA)};
        let count=match usb::copy_storage(&src[..ns],entry.size as usize,data) {
            Ok(n) if n as u64==entry.size=>n,
            _=>{self.files_status=FX_USB_COPY_READ_ERROR;serial::write(b"files: USB copy read refused\n");return;}
        };
        let result=disk(||->Result<(),&'static str>{
            storage::archive_destination(&dest.path[..dest.path_len])?;
            storage::archive_target_free(&dst[..nd])?;
            storage::write_new_file(&dst[..nd],&data[..count])?;
            let check=unsafe{&mut *ptr::addr_of_mut!(CHECK)};
            // Zero-length files still need an existing entry.
            if storage::path_info(&dst[..nd])!=Some((false,count as u32)) {
                return Err("USB copy written but read-back was not verified.");
            }
            // Keep the whole source snapshot for the guarded new-file
            // writer, but verify the destination in bounded 64 KiB
            // windows rather than allocating a second 2 MiB buffer.
            let mut at=0usize;
            while at<count {
                let n=(count-at).min(check.len());
                if storage::read_file_at(&dst[..nd],at,&mut check[..n])!=Some(n)
                    || check[..n]!=data[at..at+n] {
                    return Err("USB copy written but read-back was not verified.");
                }
                at+=n;
            }
            Ok(())
        });
        self.refresh_files();
        self.files_status=match result{
            Ok(())=>{serial::write(b"files: USB copied to C and verified, bytes=");serial::num(count as u64);serial::write(b"\n");FX_USB_COPIED}
            Err(why)=>why,
        };
    }

    /// Copy files and whole folders off D: (NTFS, read-only)
    /// into a C: folder: the one write a D: row can cause, and
    /// it writes only on FLOWDATA through the guarded writer.
    /// The whole selection is planned and checked before the
    /// first byte -- every folder walked on D: (at most 256
    /// entries together, depth 8, 64 MiB together, 32 MiB a
    /// file), whole long/Arabic names the C: writer accepts,
    /// protected code never, no taken name replaced, room
    /// counted -- then folders are created on C: with their
    /// real names and each file streams in 64 KiB chunks from
    /// ntfs_read_at, read back off C: and compared chunk by
    /// chunk.  A disk failure mid-file removes the partial
    /// target and says so; earlier items stay, and that is said
    /// too.  D: itself is only ever read.  True only when
    /// everything finished.
    fn fx_copy_from_ntfs(
        &mut self,
        source: &[u8],
        dest: &[u8],
        items: &[FxEntry],
    ) -> bool {
        #[derive(Clone, Copy)]
        struct Plan {
            rel: [u8; 320],
            rel_len: usize,
            depth: u8,
            directory: bool,
            size: u64,
        }
        const NO_PLAN: Plan = Plan {
            rel: [0; 320],
            rel_len: 0,
            depth: 0,
            directory: false,
            size: 0,
        };
        // 256 paths of 320 bytes have no business on the UI stack.
        static mut PLAN: [Plan; 256] = [NO_PLAN; 256];
        let plan = unsafe { &mut *ptr::addr_of_mut!(PLAN) };
        let mut count = 0usize;
        let mut data = 0u64;
        let refuse = |this: &mut Self, why: &'static str, name: &[u8]| {
            this.files_status = why;
            serial::write(b"files: copy off D: refused whole, ");
            serial::write(name);
            serial::write(b"\n");
        };
        // The selected rows first, proved against D: again.
        for entry in items {
            let name = &entry.name[..entry.name_len];
            if plan[..count].iter().any(|e| {
                e.depth == 1
                    && e.rel[..e.rel_len].eq_ignore_ascii_case(name)
            }) {
                refuse(self, "Two of those have the same name; nothing changed.", name);
                return false;
            }
            if let Some(why) = Self::fx_item_refusal(entry, true) {
                refuse(self, why, name);
                return false;
            }
            if !entry.directory && entry.size > 32 * 1024 * 1024 {
                refuse(self, FX_COPY_BIG, name);
                return false;
            }
            let mut from = [0u8; 384];
            let from_len = Self::fx_join(source, name, &mut from);
            if from_len == usize::MAX {
                refuse(self, FX_PATH_LONG, name);
                return false;
            }
            match disk(|| storage::ntfs_path_info(&from[..from_len])) {
                Some(now) if now.directory == entry.directory
                    && (now.directory || now.size <= 32 * 1024 * 1024) =>
                {
                    if count >= plan.len() {
                        refuse(self, FX_COPY_FOLDER_D, name);
                        return false;
                    }
                    let mut item = NO_PLAN;
                    item.rel[..name.len()].copy_from_slice(name);
                    item.rel_len = name.len();
                    item.depth = 1;
                    item.directory = now.directory;
                    item.size = if now.directory { 0 } else { now.size };
                    plan[count] = item;
                    count += 1;
                    data += item.size;
                }
                _ => {
                    refuse(self,
                        "A D: source is gone, changed kind or grew too large; nothing copied.",
                        name);
                    return false;
                }
            }
            let mut target = [0u8; 384];
            let target_len = Self::fx_join(dest, name, &mut target);
            if target_len == usize::MAX {
                refuse(self, FX_PATH_LONG, name);
                return false;
            }
            if disk(|| storage::path_info(&target[..target_len])).is_some() {
                refuse(self,
                    "That name already exists on C:; nothing replaced, nothing copied.",
                    name);
                return false;
            }
        }
        // Walk every planned folder; children append after their
        // parent, so creating in plan order always has the
        // parent folder ready.  Nothing has been written yet.
        let mut at = 0usize;
        while at < count {
            let parent = plan[at];
            at += 1;
            if !parent.directory {
                continue;
            }
            if parent.depth >= 8 {
                // A folder at the depth bound may still be empty;
                // only children past it refuse, checked below by
                // listing it like any other.
            }
            let mut from = [0u8; 384];
            let from_len = Self::fx_join(
                source, &parent.rel[..parent.rel_len], &mut from);
            if from_len == usize::MAX {
                refuse(self, FX_PATH_LONG, &parent.rel[..parent.rel_len]);
                return false;
            }
            let mut skip = 0usize;
            loop {
                let mut page = [storage::NO_NTFS_ENTRY; 32];
                let (written, total) = disk(|| {
                    storage::ntfs_list_dir(&from[..from_len], skip, &mut page)
                });
                if written == 0 {
                    if skip < total {
                        refuse(self,
                            "Reading a D: folder failed; nothing copied.",
                            &parent.rel[..parent.rel_len]);
                        return false;
                    }
                    break;
                }
                for child in &page[..written] {
                    let name = &child.name[..child.name_len];
                    let why = if child.name_truncated {
                        Some(FX_TRUNCATED)
                    } else if parent.depth >= 8 {
                        Some(FX_COPY_FOLDER_D)
                    } else if Self::fx_protected(&fx_from_ntfs(*child)) {
                        Some("Protected code inside that folder is never copied; nothing changed.")
                    } else if storage::validate_new_name(name).is_err() {
                        Some(FX_COPY_NAME)
                    } else if !child.directory
                        && child.size > 32 * 1024 * 1024
                    {
                        Some(FX_COPY_BIG)
                    } else if count >= plan.len()
                        || data + child.size > 64 * 1024 * 1024
                    {
                        Some(FX_COPY_FOLDER_D)
                    } else {
                        None
                    };
                    if let Some(why) = why {
                        refuse(self, why, name);
                        return false;
                    }
                    // The child's path relative to the selection,
                    // and no two children of one folder sharing a
                    // name the C: writer would fold together.
                    let mut rel = [0u8; 384];
                    let rel_len = Self::fx_join(
                        &parent.rel[..parent.rel_len], name, &mut rel);
                    if rel_len == usize::MAX || rel_len > 320 {
                        refuse(self, FX_PATH_LONG, name);
                        return false;
                    }
                    let parent_len = parent.rel_len;
                    if plan[..count].iter().any(|e| {
                        e.depth == parent.depth + 1
                            && e.rel_len > parent_len + 1
                            && e.rel[..parent_len]
                                == parent.rel[..parent_len]
                            && e.rel[parent_len] == b'/'
                            && e.rel[parent_len + 1..e.rel_len]
                                .eq_ignore_ascii_case(name)
                    }) {
                        refuse(self,
                            "Two names inside that folder fold to one on C:; nothing copied.",
                            name);
                        return false;
                    }
                    let mut item = NO_PLAN;
                    item.rel[..rel_len].copy_from_slice(&rel[..rel_len]);
                    item.rel_len = rel_len;
                    item.depth = parent.depth + 1;
                    item.directory = child.directory;
                    item.size = if child.directory { 0 } else { child.size };
                    plan[count] = item;
                    count += 1;
                    data += item.size;
                }
                skip += written;
                if skip >= total {
                    break;
                }
            }
        }
        match disk(storage::free_space) {
            Ok((free, cluster))
                if (data as usize).div_ceil(cluster) + count * 2 + 4
                    <= free => {}
            Ok(_) => {
                self.files_status =
                    "The disk has no room for everything together; nothing copied.";
                return false;
            }
            Err(why) => {
                self.files_status = why;
                return false;
            }
        }
        serial::write(b"files: copy off D: plan entries=");
        serial::num(count as u64);
        serial::write(b" bytes=");
        serial::num(data);
        serial::write(b"\n");
        static mut CHUNK: [u8; 64 * 1024] = [0; 64 * 1024];
        static mut BACK: [u8; 64 * 1024] = [0; 64 * 1024];
        let mut done = 0usize;
        for index in 0..count {
            let item = plan[index];
            let rel = &item.rel[..item.rel_len];
            let mut target = [0u8; 384];
            let target_len = Self::fx_join(dest, rel, &mut target);
            let mut failed: Option<&'static str> = None;
            if target_len == usize::MAX {
                failed = Some(FX_PATH_LONG);
            } else if item.directory {
                if let Err(why) =
                    disk(|| storage::create_dir(&target[..target_len]))
                {
                    failed = Some(why);
                }
            } else {
                let mut from = [0u8; 384];
                let from_len = Self::fx_join(source, rel, &mut from);
                if from_len == usize::MAX {
                    failed = Some(FX_PATH_LONG);
                } else if let Err(why) = disk(|| {
                    storage::write_file(&target[..target_len], &[])
                }) {
                    failed = Some(why);
                } else {
                    let mut offset = 0u64;
                    while failed.is_none() && offset < item.size {
                        let want =
                            ((item.size - offset).min(64 * 1024)) as usize;
                        let chunk =
                            unsafe { &mut *ptr::addr_of_mut!(CHUNK) };
                        let read = disk(|| {
                            storage::ntfs_read_at(
                                &from[..from_len], offset,
                                &mut chunk[..want])
                        });
                        match read {
                            Some(n) if n == want => {
                                if let Err(why) = disk(|| {
                                    storage::write_at(
                                        &target[..target_len],
                                        offset as usize,
                                        &chunk[..want],
                                    )
                                }) {
                                    failed = Some(why);
                                } else {
                                    // Read the chunk back off C:
                                    // and compare it whole, so a
                                    // short or torn write is named
                                    // instead of worn as success.
                                    let back = unsafe {
                                        &mut *ptr::addr_of_mut!(BACK)
                                    };
                                    let got = disk(|| {
                                        storage::read_file_at(
                                            &target[..target_len],
                                            offset as usize,
                                            &mut back[..want],
                                        )
                                    });
                                    if got != Some(want)
                                        || back[..want] != chunk[..want]
                                    {
                                        failed = Some(
                                            "The copy on C: did not read back the same; the partial copy was removed.");
                                    }
                                }
                            }
                            _ => {
                                failed = Some(
                                    "Reading D: failed partway; the partial copy was removed.");
                            }
                        }
                        offset += want as u64;
                    }
                }
            }
            if let Some(why) = failed {
                // No partial file left wearing the real name;
                // folders and earlier files already copied stay
                // and the status says so.
                let removed = item.directory
                    || target_len == usize::MAX
                    || disk(|| storage::delete_file(&target[..target_len]))
                        .is_ok();
                serial::write(b"files: copy off D: stopped ");
                serial::write(rel);
                serial::write(b": ");
                serial::write(why.as_bytes());
                serial::write(b"\n");
                self.refresh_files();
                self.files_status = if done > 0 {
                    "It stopped partway; earlier items are on C:, the partial file was removed."
                } else if removed {
                    why
                } else {
                    "It stopped partway and the partial copy could not be removed."
                };
                return false;
            }
            done += 1;
            serial::write(b"files: copied D:/");
            serial::write(rel);
            serial::write(b" -> C:/");
            serial::write(&target[..target_len]);
            serial::write(b" bytes=");
            serial::num(item.size);
            serial::write(b", flushed\n");
        }
        self.refresh_files();
        self.files_status =
            "Copied from D: to C:, folders whole with their long/Arabic names, and flushed; D: was only read.";
        serial::write(b"files: copied off D: entries=");
        serial::num(count as u64);
        serial::write(b" bytes=");
        serial::num(data);
        serial::write(b"\n");
        true
    }

    /// The whole selection checked before the first byte moves,
    /// the way ZIP extraction already was: a taken name, protected
    /// code, a name that is not 8.3, a copy over the writer's
    /// 2 MiB, a folder whose whole tree the writer refuses (code
    /// inside, a long name copied, its own inside as the
    /// destination, too deep), or not room for everything copied
    /// together, counted off the FAT once -- each changes nothing
    /// at all.  There is no journal under FAT32, so a disk failure
    /// inside the writes themselves can still leave the earlier
    /// files, and that status says so below instead of claiming
    /// more.  True only when everything really finished.
    fn fx_transfer_items(
        &mut self,
        source: &[u8],
        dest: &[u8],
        items: &[storage::FileInfo],
        moving: bool,
        mode: u8, // 0 panes, 1 paste, 2 dropped
    ) -> bool {
        // One folder's rows, spelled for the shared core below.
        // A pane or clipboard folder holds at most 192 bytes.
        let mut sources = [[0u8; 192]; storage::MAX_LISTED];
        let mut lens = [0usize; storage::MAX_LISTED];
        for i in 0..items.len().min(storage::MAX_LISTED) {
            let n = source.len().min(192);
            sources[i][..n].copy_from_slice(&source[..n]);
            lens[i] = n;
        }
        self.fx_transfer_from(&sources, &lens, dest, items, moving, mode)
    }

    /// The checked transfer itself, one source folder a row: a
    /// Windows program's clipboard list may gather rows from
    /// different folders, and it gets no second, weaker path.
    fn fx_transfer_from(
        &mut self,
        sources: &[[u8; 192]],
        source_lens: &[usize],
        dest: &[u8],
        items: &[storage::FileInfo],
        moving: bool,
        mode: u8, // 0 panes, 1 paste, 2 dropped
    ) -> bool {
        let refused: &[u8] = match mode {
            1 => b"files: paste refused whole, ",
            2 => b"files: drop refused whole, ",
            _ => b"files: transfer refused whole, ",
        };
        // Room for a copy, gathered while the trees are checked:
        // data rounded up, a cluster a file and a folder besides,
        // and directory growth.  The writer still allocates for
        // itself; this only answers no-room before the first byte.
        let (mut data, mut slack) = (0u64, 2usize);
        for (at, entry) in items.iter().enumerate() {
            let name = &entry.name[..entry.name_len];
            if items[..at].iter().any(|e| {
                e.name[..e.name_len].eq_ignore_ascii_case(name)
            }) {
                // Two folders can hold one name; landing both here
                // would replace the first with the second.
                self.files_status =
                    "Two of those files have the same name; nothing changed.";
                serial::write(refused);
                serial::write(b"duplicate name ");
                serial::write(name);
                serial::write(b"\n");
                return false;
            }
            if let Some(why) = Self::fx_item_refusal(&fx_from_file(*entry), moving) {
                self.files_status = why;
                serial::write(refused);
                serial::write(name);
                serial::write(b": ");
                serial::write(why.as_bytes());
                serial::write(b"\n");
                return false;
            }
            let mut target = [0u8; 384];
            let target_len = Self::fx_join(dest, name, &mut target);
            if disk(|| storage::path_info(&target[..target_len])).is_some() {
                self.files_status = if mode == 0 {
                    "that name already exists in the other pane; nothing replaced, nothing changed"
                } else {
                    "That name already exists there; nothing replaced, nothing changed."
                };
                serial::write(match mode {
                    1 => b"files: paste refused, target exists: ".as_slice(),
                    2 => b"files: drop refused, target exists: ",
                    _ => b"files: transfer refused, target exists: ",
                });
                serial::write(&target[..target_len]);
                serial::write(b"\n");
                return false;
            }
            if entry.directory {
                let mut from = [0u8; 384];
                let from_len = Self::fx_join(
                    &sources[at][..source_lens[at]], name, &mut from);
                let checked = disk(|| {
                    if moving {
                        storage::folder_move_check(&from[..from_len], &target[..target_len])
                    } else {
                        storage::folder_copy_check(&from[..from_len], &target[..target_len])
                    }
                });
                match checked {
                    Ok(stats) => {
                        data += stats.bytes;
                        slack += stats.files + stats.folders + 1;
                    }
                    Err(why) => {
                        self.files_status = why;
                        serial::write(refused);
                        serial::write(name);
                        serial::write(b": ");
                        serial::write(why.as_bytes());
                        serial::write(b"\n");
                        return false;
                    }
                }
            } else {
                data += entry.size as u64;
                slack += 1;
            }
        }
        if !moving {
            match disk(storage::free_space) {
                Ok((free, cluster)) if (data as usize).div_ceil(cluster) + slack <= free => {}
                Ok(_) => {
                    self.files_status =
                        "The disk has no room for everything together; nothing copied.";
                    serial::write(refused);
                    serial::write(b"no room for everything together\n");
                    return false;
                }
                Err(why) => {
                    self.files_status = why;
                    serial::write(refused);
                    serial::write(why.as_bytes());
                    serial::write(b"\n");
                    return false;
                }
            }
        }
        let t0 = unsafe { core::arch::x86_64::_rdtsc() };
        let mut total = 0usize;
        for (done, entry) in items.iter().enumerate() {
            let mut from = [0u8; 384];
            let from_len = Self::fx_join(
                &sources[done][..source_lens[done]],
                &entry.name[..entry.name_len], &mut from);
            let mut target = [0u8; 384];
            let target_len = Self::fx_join(dest, &entry.name[..entry.name_len], &mut target);
            let result = if moving {
                disk(|| storage::rename(&from[..from_len], &target[..target_len]))
                    .map(|()| entry.size as usize)
            } else if entry.directory {
                disk(|| storage::copy_folder(&from[..from_len], &target[..target_len]))
                    .map(|stats| stats.bytes as usize)
            } else {
                disk(|| storage::copy_file(&from[..from_len], &target[..target_len]))
            };
            match result {
                Ok(bytes) => {
                    total += bytes;
                    serial::write(if moving { b"files: moved " } else { b"files: copied " });
                    serial::write(&from[..from_len]);
                    serial::write(b" -> ");
                    serial::write(&target[..target_len]);
                    serial::write(b" bytes=");
                    serial::num(bytes as u64);
                    serial::write(b", flushed\n");
                }
                Err(why) => {
                    serial::write(b"files: transfer stopped: ");
                    serial::write(why.as_bytes());
                    serial::write(b"\n");
                    self.refresh_files();
                    self.files_status = if done == 0 {
                        why
                    } else {
                        "It stopped partway on a disk error; the earlier files are on the disk."
                    };
                    return false;
                }
            }
        }
        let cycles = unsafe { core::arch::x86_64::_rdtsc() }.wrapping_sub(t0);
        serial::write(match (mode, moving) {
            (1, true) => b"files: pasted cut count=".as_slice(),
            (1, false) => b"files: pasted copy count=",
            (2, true) => b"files: dropped move count=",
            (2, false) => b"files: dropped copy count=",
            (_, true) => b"files: moved selection count=",
            (_, false) => b"files: copied selection count=",
        });
        serial::num(items.len() as u64);
        serial::write(b" bytes=");
        serial::num(total as u64);
        serial::write(b" tsc=");
        serial::num(cycles);
        serial::write(b"\n");
        self.refresh_files();
        self.files_status = match mode {
            1 if moving => "Pasted here and flushed; the cut is done.",
            1 => "Pasted here and flushed; the copy can paste again elsewhere.",
            2 if moving => "Moved there and flushed; the data was not copied.",
            2 => "Copied there, folders whole, and flushed.",
            _ => match (moving, items.len()) {
                (true, 1) => "Moved to the other pane and flushed; the data was not copied.",
                (false, 1) => "Copied to the other pane and flushed.",
                (true, _) => "Moved everything selected and flushed; the data was not copied.",
                (false, _) => "Copied everything selected, folders whole, and flushed.",
            },
        };
        true
    }

    /// Ctrl+C or Ctrl+X: the marked rows onto the file clipboard,
    /// whole or not at all.  Protected code, the account file,
    /// Mozilla's roots, the trash's folder, a long name and a
    /// copied file over 2 MiB are refused here in words, and a
    /// refusal leaves whatever was already waiting exactly as it
    /// was.  What is inside a folder is the tree check's to prove
    /// at the paste, against the folder as it is then.  The text
    /// clipboard is not touched.
    fn fx_clip_set(&mut self, cut: bool) {
        let pane = self.fx_active();
        let mut rows = [0; storage::MAX_LISTED];
        let count = self.fx_marked_rows(pane, &mut rows);
        if count == 0 {
            self.files_status = "Select a file first; Ctrl+C copies it, Ctrl+X cuts it.";
            return;
        }
        let meta = self.fx_meta(pane);
        if meta.drive == USB_DRIVE { self.files_status = FX_USB_RO; serial::write(b"files: USB clipboard refused\n"); return; }
        if meta.drive == 1 && cut {
            self.files_status = FX_RO_MOVE;
            serial::write(b"files: cut off D: refused, read-only\n");
            return;
        }
        let mut items = [NO_FX_ENTRY; storage::MAX_LISTED];
        for (at, &i) in rows[..count].iter().enumerate() {
            let entry = self.fx_entries[pane][i];
            let name = &entry.name[..entry.name_len];
            let why = if meta.drive == 1 && !entry.directory
                && entry.size > 32 * 1024 * 1024 {
                Some(FX_COPY_BIG)
            } else if meta.drive == 0
                && (Self::fx_clip_protected_place(&meta.path[..meta.path_len])
                    || (meta.path_len == 0
                        && Self::fx_clip_protected_place(name)))
            {
                Some("The trust roots and the trash are never copied or cut; nothing changed.")
            } else if meta.drive == 1 {
                Self::fx_item_refusal(&entry, true).map(|why| {
                    if why == FX_TRUNCATED
                        || Self::fx_protected(&entry)
                    {
                        why
                    } else {
                        FX_COPY_NAME
                    }
                })
            } else {
                Self::fx_item_refusal(&entry, cut)
            };
            if let Some(why) = why {
                self.files_status = why;
                serial::write(b"files: clipboard refused whole, ");
                serial::write(name);
                serial::write(b": ");
                serial::write(why.as_bytes());
                serial::write(b"\n");
                return;
            }
            items[at] = entry;
        }
        self.fx_clip_source = meta.path;
        self.fx_clip_source_len = meta.path_len;
        self.fx_clip_drive = meta.drive;
        self.fx_clip = items;
        self.fx_clip_count = count;
        self.fx_clip_cut = cut;
        // The same rows for a Windows program, as CF_HDROP, when
        // they fit its sixteen-path bound (win32.rs clears any
        // older list when they do not).  Text stays, as promised.
        {
            let mut paths = [[0u8; 64]; procs::CLIPBOARD_FILE_MAX];
            let mut lens = [0usize; procs::CLIPBOARD_FILE_MAX];
            let mut shown = count.min(procs::CLIPBOARD_FILE_MAX);
            for i in 0..shown {
                let mut full = [0u8; 384];
                let n = Self::fx_join(
                    &meta.path[..meta.path_len],
                    &items[i].name[..items[i].name_len],
                    &mut full,
                );
                if n > 60 {
                    shown = 0;
                    break;
                }
                paths[i][..n].copy_from_slice(&full[..n]);
                lens[i] = n;
            }
            if count > procs::CLIPBOARD_FILE_MAX || meta.drive == 1 {
                // A program drop names FLOWDATA paths; D: rows
                // are Files' own clipboard only, never CF_HDROP.
                shown = 0;
            }
            self.fx_clip_file_seq = procs::clipboard_files_from_desktop(
                &paths[..shown], &lens[..shown], cut);
        }
        self.files_status = if cut {
            "Cut. Open any folder and Ctrl+V pastes it there."
        } else {
            "Copied. Open any folder and Ctrl+V pastes it there."
        };
        serial::write(if cut {
            b"files: clipboard cut count="
        } else {
            b"files: clipboard copy count="
        });
        serial::num(count as u64);
        serial::write(if meta.drive == 1 { b" from=D:/" } else { b" from=C:/" });
        serial::write(&meta.path[..meta.path_len]);
        serial::write(b"\n");
    }

    /// Ctrl+V or the Paste button: the waiting rows into the
    /// focused pane's folder.  Every source is read off the disk
    /// again first -- a row that is gone, or is a folder where a
    /// file was cut or the other way round, refuses the whole
    /// paste with nothing written, and the rows that do paste are
    /// the disk's current ones, checked whole by the same transfer
    /// as Copy and Move.  A cut leaves the clipboard only once the
    /// move finished; a copy stays for another folder.  When no
    /// Files rows are waiting -- or a Windows program replaced
    /// the file clipboard since they were copied -- the program's
    /// own CF_HDROP list is what pastes, below.
    pub(super) fn fx_paste(&mut self) {
        if self.fx_drive(self.fx_active()) == USB_DRIVE { self.files_status = FX_USB_RO; serial::write(b"files: USB paste refused\n"); return; }
        if self.fx_drive(self.fx_active()) == 1 {
            self.files_status = FX_RO_PASTE;
            serial::write(b"files: paste into D: refused, read-only\n");
            return;
        }
        if self.fx_clip_count > 0
            && self.fx_clip_file_seq != procs::clipboard_file_sequence()
        {
            // A Windows program replaced the file clipboard since;
            // never paste the older selection by surprise.
            self.fx_clip_count = 0;
            self.fx_clip_cut = false;
            serial::write(b"files: older selection dropped, a program changed the file clipboard\n");
        }
        if self.fx_clip_count == 0 && self.fx_paste_program() {
            return;
        }
        if self.fx_clip_count == 0 {
            self.files_status = "The file clipboard is empty; Ctrl+C copies, Ctrl+X cuts.";
            serial::write(b"files: paste refused, the file clipboard is empty\n");
            return;
        }
        let meta = self.fx_meta(self.fx_active());
        if Self::fx_clip_protected_place(&meta.path[..meta.path_len]) {
            self.files_status =
                "The trust roots and the trash are never pasted into; nothing changed.";
            serial::write(b"files: paste refused whole, a protected place\n");
            return;
        }
        let source = self.fx_clip_source;
        let source_len = self.fx_clip_source_len;
        let waiting = self.fx_clip;
        let count = self.fx_clip_count;
        let cut = self.fx_clip_cut;
        if self.fx_clip_drive == USB_DRIVE { self.files_status=FX_USB_RO; return; }
        if self.fx_clip_drive == 1 {
            // A D: copy pastes into this C: folder through the
            // same checked NTFS copy as the Copy button; it
            // stays on the clipboard for another folder.
            self.fx_copy_from_ntfs(
                &source[..source_len],
                &meta.path[..meta.path_len],
                &waiting[..count],
            );
            return;
        }
        // Proved by path, not by listing: a clipboard row from
        // a huge folder is not "gone" for living past row 128.
        let mut items = [NO_FILE; storage::MAX_LISTED];
        for (at, wanted) in waiting[..count].iter().enumerate() {
            let name = &wanted.name[..wanted.name_len];
            let mut full = [0u8; 384];
            let full_len = Self::fx_join(&source[..source_len], name, &mut full);
            match disk(|| storage::path_info(&full[..full_len])) {
                Some((directory, size)) if directory == wanted.directory => {
                    items[at] = fx_to_file(wanted).unwrap_or(NO_FILE);
                    items[at].size = size;
                }
                _ => {
                    self.files_status =
                        "A clipboard source is gone or changed kind; nothing pasted.";
                    serial::write(b"files: paste refused whole, source gone or changed: ");
                    serial::write(name);
                    serial::write(b"\n");
                    return;
                }
            }
        }
        if self.fx_transfer_items(
            &source[..source_len],
            &meta.path[..meta.path_len],
            &items[..count],
            cut,
            1,
        ) && cut
        {
            self.fx_clip_count = 0;
            self.fx_clip_cut = false;
            // The same rows stood on the system clipboard too;
            // a finished cut leaves both, unless a program has
            // put a newer list there since.
            let sequence = self.fx_clip_file_seq;
            locked(|| procs::clipboard_files_clear_if(sequence));
        }
    }

    /// A Windows program's CF_HDROP list into the focused
    /// folder, or false when no such list is waiting.  The paths
    /// were proved whole when the program handed them over
    /// (win32.rs: sixteen at most, absolute FLOWDATA paths, no
    /// account, roots or trash), and they are proved against the
    /// disk again here -- a source gone since refuses the whole
    /// paste -- before the same checked transfer as every other
    /// paste decides protected code, names, room and folders
    /// whole.  Rows may come from different folders.  Preferred
    /// DropEffect move is a real move and leaves the clipboard
    /// only once it finished; no effect is a copy, and a copy
    /// stays for another folder.  RAM only, like the clipboard
    /// itself.
    fn fx_paste_program(&mut self) -> bool {
        let (paths, lens, count, cut, sequence) =
            locked(procs::clipboard_files_snapshot);
        if count == 0 {
            return false;
        }
        let meta = self.fx_meta(self.fx_active());
        if meta.drive == USB_DRIVE { self.files_status = FX_USB_RO; return true; }
        if meta.drive == 1 {
            self.files_status = FX_RO_PASTE;
            return true;
        }
        if Self::fx_clip_protected_place(&meta.path[..meta.path_len]) {
            self.files_status =
                "The trust roots and the trash are never pasted into; nothing changed.";
            serial::write(b"files: paste refused whole, a protected place\n");
            return true;
        }
        let mut sources = [[0u8; 192]; procs::CLIPBOARD_FILE_MAX];
        let mut source_lens = [0usize; procs::CLIPBOARD_FILE_MAX];
        let mut items = [NO_FILE; procs::CLIPBOARD_FILE_MAX];
        for at in 0..count {
            let path = &paths[at][..lens[at]];
            let split = path.iter().rposition(|&b| b == b'/');
            let (parent, name) = match split {
                Some(i) => (&path[..i], &path[i + 1..]),
                None => (&[][..], path),
            };
            if Self::fx_clip_protected_place(path)
                || path.eq_ignore_ascii_case(b"FLOWACCT.DAT")
            {
                self.files_status =
                    "The trust roots, the trash and the account file are never pasted; nothing changed.";
                serial::write(b"files: paste refused whole, a protected place: ");
                serial::write(path);
                serial::write(b"\n");
                return true;
            }
            if name.is_empty() || name.len() > storage::MAX_NAME {
                self.files_status =
                    "A name on the file clipboard cannot be written yet; nothing changed.";
                serial::write(b"files: paste refused whole, unwritable name: ");
                serial::write(path);
                serial::write(b"\n");
                return true;
            }
            let Some((directory, size)) = disk(|| storage::path_info(path)) else {
                self.files_status =
                    "A clipboard source is gone; nothing pasted.";
                serial::write(b"files: paste refused whole, source gone or changed: ");
                serial::write(path);
                serial::write(b"\n");
                return true;
            };
            sources[at][..parent.len()].copy_from_slice(parent);
            source_lens[at] = parent.len();
            items[at].name[..name.len()].copy_from_slice(name);
            items[at].name_len = name.len();
            items[at].size = size;
            items[at].directory = directory;
        }
        serial::write(b"files: program clipboard paste count=");
        serial::num(count as u64);
        serial::write(if cut { b" cut\n" } else { b" copy\n" });
        if self.fx_transfer_from(
            &sources,
            &source_lens,
            &meta.path[..meta.path_len],
            &items[..count],
            cut,
            1,
        ) && cut
        {
            locked(|| procs::clipboard_files_clear_if(sequence));
        }
        true
    }

    /// Where a dragged selection would land at this pointer: the
    /// Trash button, a folder row in either pane (inside that
    /// folder), or a pane itself (its folder).  The scrollbar is
    /// the pane, never the folder beside it.  Nothing else is a
    /// target, so letting go anywhere else changes nothing.
    fn fx_drop_target(
        &self,
        x: i32,
        y: i32,
    ) -> Option<(bool, usize, Option<usize>, [u8; 384], usize)> {
        let w = self.windows[FILES];
        let (tx, ty, tw, th) = trash_button_rect(w);
        if inside(x, y, tx, ty, tw, th) {
            return Some((true, self.fx_active(), None, [0; 384], 0));
        }
        for pane in 0..2 {
            let (px, py, pw, ph) = pane_rect(w, pane);
            if !inside(x, y, px, py, pw, ph) {
                continue;
            }
            let meta = self.fx_meta(pane);
            let mut dest = [0u8; 384];
            let mut view = [0; storage::MAX_LISTED];
            let n = self.fx_view(pane, &mut view);
            let visible = files_visible(w);
            let top = py + 42;
            if x < px + pw - 26 && y >= top && y < top + visible as i32 * ROW {
                let first = self.fx_scroll[pane].min(max_scroll(n, visible));
                let row = first + ((y - top) / ROW) as usize;
                if row < n {
                    let entry = view[row];
                    let e = self.fx_entries[pane][entry];
                    if e.directory {
                        let len = Self::fx_join(
                            &meta.path[..meta.path_len],
                            &e.name[..e.name_len],
                            &mut dest,
                        );
                        return Some((false, pane, Some(entry), dest, len));
                    }
                }
            }
            dest[..meta.path_len].copy_from_slice(&meta.path[..meta.path_len]);
            return Some((false, pane, None, dest, meta.path_len));
        }
        None
    }

    /// The held button moved.  Six pixels make it a drag, so an
    /// ordinary click with a shaky hand is still a click; once it
    /// is a drag it can never become half a double click.
    pub(super) fn fx_drag_move(&mut self, x: i32, y: i32) {
        let Some((pane, entry, sx, sy, active, held, marked)) = self.fx_drag else {
            return;
        };
        if self.fx_drive(pane) == USB_DRIVE && ((x-sx).abs()>=6 || (y-sy).abs()>=6) {
            self.fx_drag=None;
            self.fx_last_click=None;
            self.files_status=FX_USB_RO;
            return;
        }
        if !active && ((x - sx).abs() >= 6 || (y - sy).abs() >= 6) {
            self.fx_drag = Some((pane, entry, sx, sy, true, held, marked));
            self.ole_begin_failed = false;
            self.fx_last_click = None;
            self.files_status = "";
            serial::write(b"files: drag started pane=");
            serial::num(pane as u64);
            serial::write(b" count=");
            serial::num(self.fx_marked_count(pane) as u64);
            serial::write(b"\n");
        }
        if self.fx_drag.is_some_and(|drag| drag.4) {
            self.ole_files_drag_move(pane, x, y);
        }
    }

    fn ole_key_state(&self, button: bool) -> u32 {
        (button as u32)
            | if self.click_modifiers & MOD_SHIFT != 0 { 4 } else { 0 }
            | if self.click_modifiers & MOD_CTRL != 0 { 8 } else { 0 }
    }

    /// The marked rows as program-drop paths, proved against the
    /// disk again: gone or changed kind, a protected place, over
    /// sixteen rows or a long/non-ASCII path refuse whole, in
    /// words.  Shared by WM_DROPFILES and the OLE drag, so the
    /// newer path is never the weaker one.
    fn fx_program_paths(
        &mut self,
        pane: usize,
        rows: &[usize],
    ) -> Option<([[u8; 64]; 16], [usize; 16])> {
        if rows.len() > procs::CLIPBOARD_FILE_MAX {
            self.files_status =
                "A program drop holds at most 16 rows; nothing was sent.";
            serial::write(b"files: program drop refused whole, over 16\n");
            return None;
        }
        let meta = self.fx_meta(pane);
        if meta.drive == USB_DRIVE { self.files_status=FX_USB_RO; return None; }
        if meta.drive == 1 {
            self.files_status =
                "A program drop names FLOWDATA paths; D: rows copy to C: first, nothing was sent.";
            serial::write(b"files: program drop off D: refused\n");
            return None;
        }
        let mut paths = [[0u8; 64]; procs::CLIPBOARD_FILE_MAX];
        let mut lens = [0usize; procs::CLIPBOARD_FILE_MAX];
        for (at, &i) in rows.iter().enumerate() {
            let wanted = self.fx_entries[pane][i];
            let name = &wanted.name[..wanted.name_len];
            let mut full = [0u8; 384];
            let full_len =
                Self::fx_join(&meta.path[..meta.path_len], name, &mut full);
            if !matches!(
                disk(|| storage::path_info(&full[..full_len])),
                Some((directory, _)) if directory == wanted.directory
            ) {
                self.files_status =
                    "A dragged source is gone or changed kind; nothing was sent.";
                serial::write(b"files: program drop refused whole, source gone: ");
                serial::write(name); serial::write(b"\n");
                return None;
            }
            let mut joined = [0u8; 384];
            let len = Self::fx_join(&meta.path[..meta.path_len], name, &mut joined);
            if Self::fx_clip_protected_place(&joined[..len])
                || joined[..len].eq_ignore_ascii_case(b"FLOWACCT.DAT")
            {
                self.files_status =
                    "The trust roots, trash and account are never dropped; nothing was sent.";
                serial::write(b"files: program drop refused whole, a protected place\n");
                return None;
            }
            if len > 60 || !joined[..len].iter().all(|b| (0x20..0x7f).contains(b)) {
                self.files_status =
                    "A program drop needs short plain-ASCII paths; nothing was sent.";
                serial::write(b"files: program drop refused whole, path bounds\n");
                return None;
            }
            paths[at][..len].copy_from_slice(&joined[..len]);
            lens[at] = len;
        }
        Some((paths, lens))
    }

    /// A Files drag over a program that registered an OLE drop
    /// target becomes a real OLE drag: DragEnter/DragOver/
    /// DragLeave reach the program while the button is held.
    fn ole_files_drag_move(&mut self, pane: usize, x: i32, y: i32) {
        if locked(|| procs::drag_is_active()) {
            self.ole_pointer_update();
            return;
        }
        if self.ole_begin_failed {
            return;
        }
        let Some(slot) = self.gui_under_pointer(x, y) else { return };
        let Some((cx, cy, cw, ch)) =
            locked(|| procs::drag_client_rect(slot)) else { return };
        if !inside(x, y, cx, cy, cw, ch) {
            return;
        }
        let mut rows = [0; storage::MAX_LISTED];
        let count = self.fx_marked_rows(pane, &mut rows);
        if count == 0 {
            return;
        }
        let Some((paths, lens)) =
            self.fx_program_paths(pane, &rows[..count]) else {
            self.ole_begin_failed = true;
            return;
        };
        let key = self.ole_key_state(true);
        if locked(|| procs::drag_begin_files(
            slot, &paths[..count], &lens[..count], x, y, key))
        {
            self.ole_pending = Some((paths, lens, count));
            self.files_status =
                "Dragging into the program; Ctrl copies, letting go drops.";
        } else {
            self.ole_begin_failed = true;
        }
    }

    /// The pointer during any OLE drag: what is under it decides
    /// the target -- a registered program window, a Files folder
    /// (never the trash), or nothing -- and the kernel queues
    /// DragEnter/DragOver/DragLeave from the transitions.  A
    /// program drop on Files is performed here when the source
    /// has answered DRAGDROP_S_DROP.
    pub(super) fn ole_pointer_update(&mut self) {
        if !locked(|| procs::drag_is_active()) {
            return;
        }
        let (x, y) = (self.cursor_x, self.cursor_y);
        let source = locked(|| procs::drag_source());
        let button = self.buttons & 1 != 0;
        let key = self.ole_key_state(button);
        let mut kind = 0u8;
        let mut slot = 0usize;
        let mut files_effect = 0u32;
        if let Some(under) = self.gui_under_pointer(x, y) {
            if under as i32 != source {
                if let Some((cx, cy, cw, ch)) =
                    locked(|| procs::drag_client_rect(under))
                {
                    if inside(x, y, cx, cy, cw, ch) {
                        kind = 1;
                        slot = under;
                    }
                }
            }
        }
        if kind == 0 && source >= 0
            && self.windows[FILES].open
            && !self.windows[FILES].minimized
            && self.windows[FILES].desktop == self.vdesk_current
        {
            if let Some((trash, dest_pane, _, dest, dest_len)) =
                self.fx_drop_target(x, y)
            {
                if !trash && self.fx_drive(dest_pane) == 0 {
                    kind = 2;
                    self.ole_dest = Some((dest, dest_len));
                    let payload =
                        locked(|| procs::drag_payload_snapshot());
                    files_effect =
                        if self.click_modifiers & MOD_CTRL != 0 {
                            1 // copy
                        } else if self.click_modifiers & MOD_SHIFT != 0 {
                            2 // move
                        } else if payload.preferred != 0 {
                            payload.preferred
                        } else if payload.file_count > 0 {
                            2
                        } else {
                            1
                        };
                }
            }
        }
        if kind != 2 {
            self.ole_dest = None;
        }
        locked(|| procs::drag_desktop_pointer(
            x, y, key, button, kind, slot, files_effect));
        if let Some(effect) = locked(|| procs::drag_files_perform()) {
            let success = self.ole_perform_in_files(effect);
            locked(|| procs::drag_files_performed(success, effect));
        }
    }

    /// A program dropped on Files: files copy/move through the
    /// same checked transfer as every other Files arrival, and
    /// text lands as a new text file with a name nothing else
    /// holds.  Nothing is replaced; a refusal changes nothing.
    fn ole_perform_in_files(&mut self, effect: u32) -> bool {
        let Some((dest, dest_len)) = self.ole_dest.take() else {
            self.files_status =
                "That drop had no folder under it; nothing changed.";
            return false;
        };
        let payload = locked(|| procs::drag_payload_snapshot());
        if payload.file_count > 0 {
            let mut sources = [[0u8; 192]; 16];
            let mut source_lens = [0usize; 16];
            let mut items = [NO_FILE; 16];
            for i in 0..payload.file_count {
                let path = &payload.paths[i][..payload.lens[i]];
                let Some(info) = disk(|| storage::path_info(path))
                else {
                    self.files_status =
                        "A dropped source is gone; nothing changed.";
                    serial::write(b"files: ole drop refused, source gone\n");
                    return false;
                };
                let split = path.iter().rposition(|&b| b == b'/');
                let (folder, name) = match split {
                    Some(at) => (&path[..at], &path[at + 1..]),
                    None => (&path[..0], path),
                };
                if Self::fx_clip_protected_place(path)
                    || path.eq_ignore_ascii_case(b"FLOWACCT.DAT")
                    || Self::fx_clip_protected_place(&dest[..dest_len])
                {
                    self.files_status =
                        "The trust roots, trash and account never take a drop; nothing changed.";
                    return false;
                }
                sources[i][..folder.len()].copy_from_slice(folder);
                source_lens[i] = folder.len();
                items[i].name[..name.len()].copy_from_slice(name);
                items[i].name_len = name.len();
                items[i].directory = info.0;
                items[i].size = info.1;
            }
            if !self.fx_transfer_from(
                &sources, &source_lens, &dest[..dest_len],
                &items[..payload.file_count], effect == 2, 2)
            {
                return false;
            }
        }
        if payload.has_text {
            // UTF-16 to UTF-8, surrogates paired, anything lone
            // shown as ? rather than dropped silently.
            let mut data = [0u8; 12288];
            let mut n = 0usize;
            let mut i = 0usize;
            while i < payload.text_len {
                let unit = payload.text[i] as u32;
                let code = if (0xd800..0xdc00).contains(&unit)
                    && i + 1 < payload.text_len
                    && (0xdc00..0xe000)
                        .contains(&(payload.text[i + 1] as u32))
                {
                    i += 1;
                    0x10000 + ((unit - 0xd800) << 10)
                        + (payload.text[i] as u32 - 0xdc00)
                } else if (0xd800..0xe000).contains(&unit) {
                    b'?' as u32
                } else {
                    unit
                };
                i += 1;
                if code < 0x80 {
                    data[n] = code as u8;
                    n += 1;
                } else if code < 0x800 {
                    data[n] = 0xc0 | (code >> 6) as u8;
                    data[n + 1] = 0x80 | (code & 0x3f) as u8;
                    n += 2;
                } else if code < 0x10000 {
                    data[n] = 0xe0 | (code >> 12) as u8;
                    data[n + 1] = 0x80 | ((code >> 6) & 0x3f) as u8;
                    data[n + 2] = 0x80 | (code & 0x3f) as u8;
                    n += 3;
                } else {
                    data[n] = 0xf0 | (code >> 18) as u8;
                    data[n + 1] = 0x80 | ((code >> 12) & 0x3f) as u8;
                    data[n + 2] = 0x80 | ((code >> 6) & 0x3f) as u8;
                    data[n + 3] = 0x80 | (code & 0x3f) as u8;
                    n += 4;
                }
            }
            let mut landed = false;
            for attempt in 1..=99u32 {
                let mut name = [0u8; 16];
                let name_len = if attempt == 1 {
                    name[..11].copy_from_slice(b"DROPPED.TXT");
                    11
                } else {
                    let mut at = 0;
                    for &b in b"DROPPED" { name[at] = b; at += 1; }
                    if attempt >= 10 {
                        name[at] = b'0' + (attempt / 10) as u8;
                        at += 1;
                    }
                    name[at] = b'0' + (attempt % 10) as u8;
                    at += 1;
                    for &b in b".TXT" { name[at] = b; at += 1; }
                    at
                };
                let mut target = [0u8; 384];
                let target_len = Self::fx_join(
                    &dest[..dest_len], &name[..name_len], &mut target);
                if disk(|| storage::path_info(&target[..target_len]))
                    .is_some()
                {
                    continue;
                }
                match disk(|| storage::write_file(
                    &target[..target_len], &data[..n]))
                {
                    Ok(()) => {
                        serial::write(b"files: ole text dropped as ");
                        serial::write(&target[..target_len]);
                        serial::write(b" bytes=");
                        serial::num(n as u64);
                        serial::write(b"\n");
                        landed = true;
                    }
                    Err(why) => {
                        self.files_status = why;
                    }
                }
                break;
            }
            if !landed {
                if self.files_status.is_empty() {
                    self.files_status =
                        "No free name for the dropped text; nothing changed.";
                }
                return false;
            }
            self.refresh_files();
            self.files_status =
                "Dropped text saved as a new text file here.";
        }
        true
    }

    /// A Files OLE drop has been answered: a move effect really
    /// removes the sources now that the program took them, and
    /// anything else leaves every file exactly where it was.
    pub(super) fn ole_files_result_poll(&mut self) {
        let Some((dropped, effect)) =
            locked(|| procs::drag_files_result()) else { return };
        let pending = self.ole_pending.take();
        if dropped && effect == 2 {
            if let Some((paths, lens, count)) = pending {
                let mut removed = 0usize;
                for i in 0..count {
                    let path = &paths[i][..lens[i]];
                    let gone = match disk(|| storage::path_info(path)) {
                        Some((true, _)) => disk(|| {
                            storage::delete_folder(path)
                        }).is_ok(),
                        Some((false, _)) => disk(|| {
                            storage::delete_file(path)
                        }).is_ok(),
                        None => false,
                    };
                    if gone {
                        removed += 1;
                    }
                }
                self.refresh_files();
                self.files_status = if removed == count {
                    "Moved into the program; the originals are gone."
                } else {
                    "The program took them, but a source could not be removed."
                };
                serial::write(b"files: ole move removed=");
                serial::num(removed as u64);
                serial::write(b"\n");
                return;
            }
        }
        self.files_status = if dropped {
            "Copied into the program; the originals stayed."
        } else {
            "Drop cancelled; nothing changed."
        };
    }

    /// The chip for a program's own drag: what is being carried
    /// and what letting go would do, blue only.
    pub(super) fn draw_ole_drag(&self, c: &Canvas) {
        if !locked(|| procs::drag_is_active())
            || locked(|| procs::drag_source()) < 0
        {
            return;
        }
        let Some((effect, has_text, files, first, first_len)) =
            locked(|| procs::drag_draw_info()) else { return };
        let (x, y) = (self.cursor_x, self.cursor_y);
        if let Some(slot) = self.gui_under_pointer(x, y) {
            if let Some((cx, cy, cw, ch)) =
                locked(|| procs::drag_client_rect(slot))
            {
                if inside(x, y, cx, cy, cw, ch) {
                    c.rounded_stroke(cx + 3, cy + 3, cw - 6, ch - 6,
                                     18, CYAN, 255);
                }
            }
        }
        let mut en = Buf::new();
        let mut ar = Buf::new();
        let (en_word, ar_word) = match effect {
            1 => ("Copy", "نسخ"),
            2 => ("Move", "نقل"),
            4 => ("Link", "رابط"),
            _ => ("No drop here", "ما بيقبل إفلات"),
        };
        en.s(en_word);
        ar.s(ar_word);
        if files > 0 {
            en.s("  ").n(files as u64).s("  ").s(
                core::str::from_utf8(&first[..first_len])
                    .unwrap_or("?"));
            ar.s("  ").n(files as u64).s("  ").s(
                core::str::from_utf8(&first[..first_len])
                    .unwrap_or("?"));
        } else if has_text {
            en.s("  text");
            ar.s("  نص");
        }
        let bw = 220;
        let bx = (x + 18).clamp(8, (self.width - bw - 8).max(8));
        let by = (y + 18).clamp(40, (self.height - 52).max(40));
        c.rounded_rect(bx, by, bw, 40, 12, Color::hex(0x102f4e), 248);
        c.rounded_stroke(bx, by, bw, 40, 12, CYAN, 230);
        c.rounded_rect(bx + 12, by + 11, 22, 15, 5,
                       Color::hex(0x4da3ff), 255);
        c.rounded_rect(bx + 12, by + 8, 11, 5, 2,
                       Color::hex(0x7dbdff), 255);
        label(c, self.arabic, Style::SmallBold, bx + 44, by + 13,
              en.as_str(), ar.as_str(), WHITE);
    }


    /// Letting go over the running program's window, which is drawn
    /// over Files and so wins over the pane underneath.  True when
    /// the pointer was on that window at all: a program that asked
    /// with DragAcceptFiles (or WS_EX_ACCEPTFILES) gets one real
    /// WM_DROPFILES with the marked paths, and one that never
    /// asked, its title bar, or a modal question cancels in words
    /// instead of dropping through onto a hidden folder.  Sources
    /// are proved against the disk again first, the trust roots
    /// and trash never travel, and at most sixteen printable-ASCII
    /// FLOWDATA paths fit the HDROP -- refused whole past that.
    /// No file moves: opening, copying or refusing is the
    /// program's own decision, as on Windows.
    fn fx_drop_on_program(&mut self, pane: usize, rows: &[usize],
                          x: i32, y: i32) -> bool {
        // The frontmost program window under the pointer, on
        // this desktop: a program on another virtual desktop
        // is not under the pointer here, whatever its
        // rectangle says, and the one behind never gets a drop
        // meant for the one in front.
        let Some(slot) = self.gui_under_pointer(x, y) else {
            return false;
        };
        self.fx_tabs[self.fx_tab].active = pane;
        // A live OLE drag: letting go here is the Drop, and the
        // program's answer (copy, move, refuse) comes back
        // through ole_files_result_poll.  Letting go anywhere
        // the drag no longer targets cancels it whole.
        if locked(|| procs::drag_is_active())
            && locked(|| procs::drag_source()) < 0
        {
            if locked(|| procs::drag_target_slot()) == slot as i32 {
                let key = self.ole_key_state(false);
                if locked(|| procs::drag_files_drop(x, y, key)) {
                    self.raise_gui(slot);
                    self.files_status =
                        "Dropped on the program; waiting for its answer.";
                    serial::write(b"files: ole drop sent to program\n");
                } else {
                    locked(|| procs::drag_files_cancel());
                    self.files_status =
                        "Drop cancelled; nothing changed.";
                }
            } else {
                locked(|| procs::drag_files_cancel());
                self.files_status =
                    "Drop cancelled; nothing changed.";
            }
            return true;
        }
        if locked(|| procs::drag_registered(slot)) {
            // It takes OLE drops, but this drag never became one
            // (the refusal was already said while dragging).
            self.files_status = if self.files_status.is_empty() {
                "That program takes OLE drops; this drag could not start, nothing changed."
            } else {
                self.files_status
            };
            return true;
        }
        let Some((cx, cy, cw, ch)) =
            locked(|| procs::gui_drop_rect(slot)) else {
            self.files_status =
                "That program does not accept dropped files; nothing changed.";
            serial::write(b"files: drop cancelled, program does not accept files\n");
            return true;
        };
        if !inside(x, y, cx, cy, cw, ch) {
            self.files_status =
                "Drop inside the program window, not on its title; nothing changed.";
            serial::write(b"files: drop cancelled, program title\n");
            return true;
        }
        let Some((paths, lens)) = self.fx_program_paths(pane, rows)
        else {
            return true;
        };
        if locked(|| procs::gui_drop_files(slot, &paths[..rows.len()],
                                           &lens[..rows.len()], x, y)) {
            self.raise_gui(slot);
            self.files_status = "Sent to the program; no file moved.";
            serial::write(b"files: dropped on program count=");
            serial::num(rows.len() as u64); serial::write(b"\n");
        } else {
            self.files_status =
                "The program could not take the drop just now; nothing changed.";
            serial::write(b"files: program drop refused whole, no room\n");
        }
        true
    }

    /// The drag chip over the program window itself, drawn after
    /// that window so it is never hidden under it: the accepting
    /// client lit in Flow blue and a chip saying the rows go to
    /// the program (never "move" -- no file moves), or plainly
    /// that this program takes no drop.  Blue only.
    pub(super) fn draw_fx_program_drag(&self, c: &Canvas) {
        let Some((pane, _, _, _, true, _, _)) = self.fx_drag else { return };
        let (x, y) = (self.cursor_x, self.cursor_y);
        let Some(slot) = self.gui_under_pointer(x, y) else { return };
        let target = locked(|| procs::gui_drop_rect(slot))
            .or_else(|| locked(|| procs::drag_client_rect(slot)))
            .filter(|&(cx, cy, cw, ch)| inside(x, y, cx, cy, cw, ch));
        if let Some((cx, cy, cw, ch)) = target {
            c.rounded_stroke(cx + 3, cy + 3, cw - 6, ch - 6, 18, CYAN, 255);
            c.rounded_stroke(cx + 6, cy + 6, cw - 12, ch - 12, 15, CYAN, 130);
        }
        let mut rows = [0; storage::MAX_LISTED];
        let count = self.fx_marked_rows(pane, &mut rows);
        if count == 0 { return; }
        let first = self.fx_entries[pane][rows[0]];
        let mut en = Buf::new();
        let mut ar = Buf::new();
        if target.is_some() {
            en.s("To program ").n(count as u64).s("  ")
                .s(core::str::from_utf8(&first.name[..first.name_len]).unwrap_or("?"));
            ar.s("للبرنامج ").n(count as u64).s("  ")
                .s(core::str::from_utf8(&first.name[..first.name_len]).unwrap_or("?"));
        } else {
            en.s("No drop here");
            ar.s("ما بيقبل إفلات");
        }
        let bw = 196;
        let bx = (x + 18).clamp(8, (self.width - bw - 8).max(8));
        let by = (y + 18).clamp(40, (self.height - 52).max(40));
        c.rounded_rect(bx, by, bw, 40, 12, Color::hex(0x102f4e), 248);
        c.rounded_stroke(bx, by, bw, 40, 12, CYAN, 230);
        c.rounded_rect(bx + 12, by + 11, 22, 15, 5, Color::hex(0x4da3ff), 255);
        c.rounded_rect(bx + 12, by + 8, 11, 5, 2, Color::hex(0x7dbdff), 255);
        label(c, self.arabic, Style::SmallBold, bx + 44, by + 13,
              en.as_str(), ar.as_str(), WHITE);
    }

    /// The button came up.  Without a drag this is the click it
    /// always was: a plain press on one of several marked rows
    /// keeps only that row, and Ctrl on a marked row takes its
    /// mark off (both waited, so the whole selection could be
    /// dragged instead).  With a drag, the marked rows go where
    /// they were dropped -- a folder, the other pane, or the
    /// trash -- moved plainly and copied while Ctrl is held,
    /// through the very same checked transfer and trash as the
    /// buttons: sources proved against the disk again first, the
    /// whole selection checked before the first byte, no taken
    /// name replaced, no folder inside itself, and the trust
    /// roots and protected code refused in words.
    pub(super) fn fx_drag_release(&mut self, x: i32, y: i32) {
        let Some((pane, entry, _, _, active, held, marked)) = self.fx_drag.take() else {
            return;
        };
        if !active {
            if held & MOD_CTRL != 0 {
                if marked {
                    self.fx_marked[pane] &= !(1u128 << entry);
                    let mut view = [0; storage::MAX_LISTED];
                    let n = self.fx_view(pane, &mut view);
                    self.fx_selected_at[pane] = view[..n]
                        .iter()
                        .copied()
                        .rfind(|&i| self.fx_marked[pane] & (1u128 << i) != 0);
                    self.fx_anchor[pane] = self.fx_selected_at[pane];
                    self.fx_log_selection(pane);
                }
            } else {
                self.fx_set_single(pane, Some(entry));
            }
            return;
        }
        let mut rows = [0; storage::MAX_LISTED];
        let count = self.fx_marked_rows(pane, &mut rows);
        if count == 0 {
            return;
        }
        if self.fx_drive(pane)==USB_DRIVE { self.files_status=FX_USB_RO; return; }
        if self.fx_drop_on_program(pane, &rows[..count], x, y) {
            return;
        }
        if locked(|| procs::drag_is_active())
            && locked(|| procs::drag_source()) < 0
        {
            locked(|| procs::drag_files_cancel());
            self.files_status = "Drop cancelled; nothing changed.";
            return;
        }
        let Some((trash, dest_pane, _, dest, dest_len)) =
            self.fx_drop_target(x, y) else {
            self.files_status =
                "Drop cancelled; a folder, the other pane, Trash or an accepting program are the targets.";
            serial::write(b"files: drop cancelled, no target\n");
            return;
        };
        self.fx_tabs[self.fx_tab].active = pane;
        if trash && self.fx_drive(pane) == 1 {
            self.files_status = FX_RO;
            serial::write(b"files: drop D: rows on trash refused, read-only\n");
            return;
        }
        if !trash && self.fx_drive(dest_pane) == USB_DRIVE { self.files_status=FX_USB_RO; return; }
        if !trash && self.fx_drive(dest_pane) == 1 {
            self.files_status = FX_RO_PASTE;
            serial::write(b"files: drop into D: refused, read-only\n");
            return;
        }
        if trash {
            serial::write(b"files: dropped on trash count=");
            serial::num(count as u64);
            serial::write(b"\n");
            self.fx_trash_selected();
            return;
        }
        let meta = self.fx_meta(pane);
        if meta.drive == self.fx_drive(dest_pane)
            && dest[..dest_len] == meta.path[..meta.path_len] {
            self.files_status = "That is the folder they are already in; nothing changed.";
            serial::write(b"files: drop cancelled, same folder\n");
            return;
        }
        let mut waiting = [NO_FX_ENTRY; storage::MAX_LISTED];
        for (at, &i) in rows[..count].iter().enumerate() {
            waiting[at] = self.fx_entries[pane][i];
        }
        if meta.drive == 1 {
            // Off D: a drag copies with Ctrl and refuses plain,
            // because plain would move, and moving deletes.
            if self.click_modifiers & MOD_CTRL == 0 {
                self.files_status = FX_RO_MOVE;
                serial::write(b"files: plain drag off D: refused, read-only\n");
                return;
            }
            self.fx_copy_from_ntfs(
                &meta.path[..meta.path_len],
                &dest[..dest_len],
                &waiting[..count],
            );
            return;
        }
        if Self::fx_clip_protected_place(&meta.path[..meta.path_len])
            || Self::fx_clip_protected_place(&dest[..dest_len])
            || (meta.path_len == 0
                && waiting[..count]
                    .iter()
                    .any(|e| Self::fx_clip_protected_place(&e.name[..e.name_len])))
        {
            self.files_status =
                "The trust roots and the trash are never dragged or dropped into; nothing changed.";
            serial::write(b"files: drop refused whole, a protected place\n");
            return;
        }
        // The disk again, not the listing the drag started from: a
        // row gone or changed kind refuses the whole drop.  By
        // path, so a huge folder's later pages drag honestly.
        let mut items = [NO_FILE; storage::MAX_LISTED];
        for (at, wanted) in waiting[..count].iter().enumerate() {
            let name = &wanted.name[..wanted.name_len];
            let mut full = [0u8; 384];
            let full_len =
                Self::fx_join(&meta.path[..meta.path_len], name, &mut full);
            match disk(|| storage::path_info(&full[..full_len])) {
                Some((directory, size)) if directory == wanted.directory => {
                    items[at] = fx_to_file(wanted).unwrap_or(NO_FILE);
                    items[at].size = size;
                }
                _ => {
                    self.files_status =
                        "A dragged source is gone or changed kind; nothing dropped.";
                    serial::write(b"files: drop refused whole, source gone or changed: ");
                    serial::write(name);
                    serial::write(b"\n");
                    return;
                }
            }
        }
        let moving = self.click_modifiers & MOD_CTRL == 0;
        self.fx_transfer_items(
            &meta.path[..meta.path_len],
            &dest[..dest_len],
            &items[..count],
            moving,
            2,
        );
    }

    /// The drag itself, over the panes: the target it would land
    /// on lit in Flow blue, and one chip by the pointer saying
    /// what letting go would really do -- move, copy while Ctrl
    /// is held, or the trash -- with the real count and the first
    /// name.  Blue only; orange stays confirm and progress.
    fn draw_fx_drag(&self, c: &Canvas, w: Window) {
        let Some((pane, _, _, _, true, _, _)) = self.fx_drag else {
            return;
        };
        let (x, y) = (self.cursor_x, self.cursor_y);
        if self.gui_under_pointer(x, y).is_some() {
            return; // draw_fx_program_drag, over that window
        }
        let target = self.fx_drop_target(x, y);
        let mut trash = false;
        if let Some((is_trash, at, folder, _, _)) = target {
            trash = is_trash;
            if is_trash {
                let (tx, ty, tw, th) = trash_button_rect(w);
                c.rounded_stroke(tx - 2, ty - 2, tw + 4, th + 4, 13, CYAN, 255);
            } else {
                let (px, py, pw, ph) = pane_rect(w, at);
                match folder {
                    Some(entry) => {
                        let mut view = [0; storage::MAX_LISTED];
                        let n = self.fx_view(at, &mut view);
                        let visible = files_visible(w);
                        let first = self.fx_scroll[at].min(max_scroll(n, visible));
                        if let Some(row) =
                            view[..n].iter().position(|&i| i == entry).and_then(|r| {
                                (r >= first && r < first + visible).then_some(r - first)
                            })
                        {
                            let ry = py + 42 + row as i32 * ROW;
                            c.rounded_rect(px + 6, ry + 1, pw - 38, ROW - 2, 8, CYAN, 70);
                            c.rounded_stroke(px + 6, ry + 1, pw - 38, ROW - 2, 8, CYAN, 255);
                        }
                    }
                    None => c.rounded_stroke(px - 2, py - 2, pw + 4, ph + 4, 17, CYAN, 255),
                }
            }
        }
        let mut rows = [0; storage::MAX_LISTED];
        let count = self.fx_marked_rows(pane, &mut rows);
        if count == 0 {
            return;
        }
        let first = self.fx_entries[pane][rows[0]];
        let copy = self.click_modifiers & MOD_CTRL != 0;
        let from_d = self.fx_drive(pane) == 1;
        let mut en = Buf::new();
        en.s(if trash {
            "Trash "
        } else if copy {
            "Copy "
        } else if from_d {
            "Copy with Ctrl "
        } else {
            "Move "
        })
        .n(count as u64)
        .s("  ")
        .s(core::str::from_utf8(&first.name[..first.name_len]).unwrap_or("?"));
        let mut ar = Buf::new();
        ar.s(if trash {
            "للسلة "
        } else if copy {
            "نسخ "
        } else if from_d {
            "انسخ بـ Ctrl "
        } else {
            "نقل "
        })
        .n(count as u64)
        .s("  ")
        .s(core::str::from_utf8(&first.name[..first.name_len]).unwrap_or("?"));
        let bw = 196;
        let bx = (x + 18).clamp(w.x + 8, w.x + w.w - bw - 8);
        let by = (y + 18).clamp(w.y + 8, w.y + w.h - 48);
        c.rounded_rect(bx, by, bw, 40, 12, Color::hex(0x102f4e), 248);
        c.rounded_stroke(bx, by, bw, 40, 12, CYAN, 230);
        c.rounded_rect(bx + 12, by + 11, 22, 15, 5, Color::hex(0x4da3ff), 255);
        c.rounded_rect(bx + 12, by + 8, 11, 5, 2, Color::hex(0x7dbdff), 255);
        label(
            c,
            self.arabic,
            Style::SmallBold,
            bx + 44,
            by + 13,
            en.as_str(),
            ar.as_str(),
            WHITE,
        );
    }

    /// Build one interoperable ZIP in RAM, validate it with our own
    /// reader (including every CRC), then create a fresh file in the
    /// other pane. No disk name is touched until all input is read and
    /// checked. The entire disk operation holds the existing lock, so
    /// the UI listing, scratch buffers and no-replacement door cannot
    /// interleave with other file operations.
    fn fx_create_archive(&mut self) {
        let pane = self.fx_active();
        let other = 1 - pane;
        if self.fx_drive(pane) == USB_DRIVE || self.fx_drive(other) == USB_DRIVE {
            self.files_status=FX_USB_RO;
            serial::write(b"files: USB archive refused\n");
            return;
        }
        if self.fx_drive(pane) == 1 || self.fx_drive(other) == 1 {
            self.files_status = FX_RO;
            return;
        }
        let mut rows = [0; storage::MAX_LISTED];
        let count = self.fx_marked_rows(pane, &mut rows);
        if count == 0 {
            self.files_status = "Select files or folders first; Create ZIP writes to the other pane.";
            return;
        }
        if count > archive::MAX_ENTRIES {
            self.files_status = "ZIP refused: 1 to 16 records only";
            return;
        }
        let result = disk(|| -> Result<(), &'static str> {
            static mut ZIP: [u8; archive::MAX_ARCHIVE] = [0; archive::MAX_ARCHIVE];
            static mut HASH: [u32; archive::ZIP_HASH_SLOTS] = [0; archive::ZIP_HASH_SLOTS];
            let zip = unsafe { &mut *ptr::addr_of_mut!(ZIP) };
            let hash = unsafe { &mut *ptr::addr_of_mut!(HASH) };
            let input = archive_scratch();
            let base = self.fx_meta(other);
            storage::archive_destination(&base.path[..base.path_len])?;
            let mut target = [0u8; 384];
            let mut target_len = 0;
            // The output can live in the input folder too. Never
            // replace even an existing folder or another ZIP; choose
            // the first free name and check again inside the writer.
            for i in 0..=9 {
                let mut name = *b"ARCHIVE0.ZIP";
                let name = if i == 0 { b"ARCHIVE.ZIP".as_slice() } else {
                    name[7] = b'0' + i;
                    &name[..]
                };
                let n = self.fx_path(other, name, &mut target);
                if n == usize::MAX { return Err("ZIP refused: destination folder path is too long"); }
                match storage::archive_target_free(&target[..n]) {
                    Ok(()) => { target_len = n; break; }
                    Err("ZIP refused: a name already exists in the other pane; nothing written") => {}
                    Err(why) => return Err(why),
                }
            }
            if target_len == 0 {
                return Err("ZIP refused: archive names ARCHIVE through ARCHIVE9 are all taken");
            }
            let target = &target[..target_len];
            let mut builder = archive::ZipBuilder::new(zip);
            let mut record_count = 0;
            for &row in &rows[..count] {
                let entry = self.fx_entries[pane][row];
                if entry.truncated || Self::fx_protected(&entry) {
                    return Err("ZIP refused: protected entry or cut name");
                }
                let name = &entry.name[..entry.name_len];
                let mut path = [0u8; 384];
                let n = self.fx_path(pane, name, &mut path);
                if n == usize::MAX { return Err("ZIP refused: unsafe, invalid or overlong UTF-8 path"); }
                if entry.directory {
                    // Whole checked tree (no symlinks, protected code,
                    // cycles or silent truncation). Its root is an empty
                    // relative path; add explicit slash-terminated
                    // directory records so even empty folders survive.
                    let mut children = [storage::NO_ARCHIVE_SOURCE; archive::MAX_ENTRIES];
                    let num = storage::archive_folder_entries(&path[..n],
                        &mut children[..archive::MAX_ENTRIES - record_count])?;
                    for child in &children[..num] {
                        let rel = &child.rel[..child.rel_len];
                        let mut zip_name = [0u8; 384];
                        let zn = if rel.is_empty() {
                            zip_name[..name.len()].copy_from_slice(name);
                            name.len()
                        } else { Self::fx_join(name, rel, &mut zip_name) };
                        if zn == usize::MAX { return Err("ZIP refused: unsafe, invalid or overlong UTF-8 path"); }
                        if child.directory {
                            if zn == zip_name.len() { return Err("ZIP refused: unsafe, invalid or overlong UTF-8 path"); }
                            zip_name[zn] = b'/';
                            builder.add_directory(&zip_name[..zn + 1], hash)?;
                        } else {
                            let mut source = [0u8; 384];
                            let sl = Self::fx_join(&path[..n], rel, &mut source);
                            if sl == usize::MAX { return Err("ZIP refused: unsafe, invalid or overlong UTF-8 path"); }
                            let read = storage::read_archive_source(&source[..sl], child.size as usize, input)?;
                            builder.add_file(&zip_name[..zn], &input[..read], hash)?;
                        }
                        record_count += 1;
                    }
                } else {
                    if entry.size > archive::MAX_ENTRY as u64 {
                        return Err("ZIP refused: entry larger than 2 MiB");
                    }
                    let read = storage::read_archive_source(&path[..n], entry.size as usize, input)?;
                    builder.add_file(name, &input[..read], hash)?;
                    record_count += 1;
                }
            }
            let zip_len = builder.finish()?;
            let bytes = &zip[..zip_len];
            let mut checked = [archive::NO_ENTRY; archive::MAX_ENTRIES];
            if archive::parse(bytes, &mut checked, input)? != record_count {
                return Err("ZIP refused: generated file count did not match");
            }
            archive::plan(&checked[..record_count], archive_plan_scratch())?;
            // write_new_file refuses collisions itself; the original
            // source files remain untouched (even if output fails).
            storage::write_new_file(target, bytes)?;
            if storage::file_size(target) != Some(zip_len as u32)
                || storage::read_file(target, &mut input[..zip_len]) != Some(zip_len)
                || &input[..zip_len] != bytes
            {
                return Err("ZIP written, but disk read-back failed; not verified");
            }
            serial::write(b"files: created ZIP ");
            serial::write(target);
            serial::write(b" records=");
            serial::num(record_count as u64);
            serial::write(b" bytes=");
            serial::num(zip_len as u64);
            serial::write(b", parsed and read back\n");
            Ok(())
        });
        self.files_status = match result {
            Ok(()) => "ZIP created and verified in the other pane. Rename it if desired.",
            Err(why) => {
                serial::write(b"files: ");
                serial::write(why.as_bytes());
                serial::write(b"\n");
                why
            }
        };
        self.refresh_files();
    }

    /// A checked tree extraction. Every real directory and file
    /// (including implicit parents) is checked free before writing.
    /// All work stays under the existing disk lock. The guarded
    /// writer rechecks aliases/protected paths at execution. FAT has
    /// no transaction journal: I/O or an alias collision among newly
    /// created names can leave earlier entries, explicitly reported.
    fn fx_extract(&mut self) {
        if !self.fx_selected_is_archive() {
            self.files_status = "Select one ZIP, TAR or TAR.GZ archive first.";
            return;
        }
        let pane = self.fx_active();
        let other = 1 - pane;
        if self.fx_drive(pane) == USB_DRIVE || self.fx_drive(other) == USB_DRIVE {
            self.files_status=FX_USB_RO;
            serial::write(b"files: USB archive refused\n");
            return;
        }
        if self.fx_drive(pane) == 1 || self.fx_drive(other) == 1 {
            self.files_status = FX_RO;
            serial::write(b"files: extract with D: refused, read-only\n");
            return;
        }
        let Some(entry) = self.fx_selected(pane) else { return; };
        let Some(kind) = archive::Kind::from_name(&entry.name[..entry.name_len]) else { return; };
        let mut out = [0u8; 384];
        let n = self.fx_path(pane, &entry.name[..entry.name_len], &mut out);
        if n == usize::MAX {
            self.files_status = "Archive refused: unsafe, invalid or overlong UTF-8 path";
            return;
        }
        let result = disk(|| -> Result<(), &'static str> {
            let base = self.fx_meta(other);
            storage::archive_destination(&base.path[..base.path_len])?;
            let (bytes, entries, count) = read_archive(&out[..n])?;
            let plan = archive_plan_scratch();
            let planned = archive::plan(&entries[..count], plan).map_err(|msg| archive_error(kind, msg))?;
            // Full preflight: no path alias may already exist, no
            // existing folders are merged, and no path is cut.
            for step in &plan[..planned] {
                let mut target = [0u8; 384];
                let t = self.fx_path(other, &step.name[..step.name_len], &mut target);
                if t == usize::MAX || (step.entry.is_none() && t > 192) {
                    return Err(archive_error(kind, "ZIP refused: destination folder path is too long"));
                }
                if let Err(why) = storage::archive_target_free(&target[..t]) {
                    serial::write(b"files: ");
                    serial::write(kind.label());
                    serial::write(b" preflight refused target ");
                    serial::write(&target[..t]);
                    serial::write(b"\n");
                    return Err(archive_error(kind, why));
                }
            }
            let mut file_count = 0;
            let mut folder_count = 0;
            let mut total = 0u64;
            for (i, step) in plan[..planned].iter().enumerate() {
                let mut target = [0u8; 384];
                let t = self.fx_path(other, &step.name[..step.name_len], &mut target);
                let done = if let Some(index) = step.entry {
                    let e = &entries[index];
                    let scratch = archive_scratch();
                    archive::extract(bytes, e, scratch).and_then(|n| {
                        storage::write_new_file(&target[..t], &scratch[..n])?;
                        file_count += 1;
                        total += n as u64;
                        Ok(())
                    })
                } else {
                    storage::create_dir(&target[..t]).map(|()| { folder_count += 1; })
                };
                if let Err(why) = done {
                    serial::write(b"files: ");
                    serial::write(kind.label());
                    serial::write(b" extraction stopped: ");
                    serial::write(why.as_bytes());
                    serial::write(b"\n");
                    return Err(if i == 0 { why } else {
                        "Extraction stopped partway; the earlier entries are on the disk."
                    });
                }
            }
            serial::write(b"files: extracted ");
            serial::num(file_count);
            serial::write(b" ");
            serial::write(kind.label());
            serial::write(b" files, folders=");
            serial::num(folder_count);
            serial::write(b" from ");
            serial::write(&out[..n]);
            serial::write(b" to the other pane, bytes=");
            serial::num(total);
            serial::write(b", flushed\n");
            Ok(())
        });
        self.files_status = match result {
            Ok(()) => match kind {
                archive::Kind::Zip => "ZIP extracted to the other pane and flushed.",
                archive::Kind::Tar => "TAR extracted to the other pane and flushed.",
                archive::Kind::TarGzip => "TAR.GZ extracted to the other pane and flushed.",
            },
            Err(why) => {
                serial::write(b"files: ");
                serial::write(why.as_bytes());
                serial::write(b"\n");
                why
            }
        };
        self.refresh_files();
    }

    fn edit_selected(&mut self) {
        if self.fx_many_refused() {
            return;
        }
        let pane = self.fx_active();
        if self.fx_readonly_refused(pane) {
            return;
        }
        let Some(entry) = self.fx_selected(pane) else {
            self.files_status = "Select a file first.";
            return;
        };
        if entry.directory {
            self.files_status = "A folder is opened, not edited.";
            return;
        }
        let mut out = [0u8; 384];
        let n = self.fx_path(pane, &entry.name[..entry.name_len], &mut out);
        self.open_editor(&out[..n]);
        self.focus(EDITOR);
    }

    fn new_folder(&mut self) {
        let pane = self.fx_active();
        if self.fx_readonly_refused(pane) {
            return;
        }
        for i in 1..=9u8 {
            let name = [b'N', b'E', b'W', b'D', b'I', b'R', b'0' + i];
            let mut out = [0u8; 384];
            let n = self.fx_path(pane, &name, &mut out);
            match disk(|| storage::create_dir(&out[..n])) {
                Ok(()) => {
                    self.files_status = "Folder created on the data disk.";
                    self.refresh_files();
                    return;
                }
                Err("that name already exists") => continue,
                Err(e) => {
                    self.files_status = e;
                    return;
                }
            }
        }
        self.files_status = "NEWDIR1 to NEWDIR9 all exist.";
    }

    /// Shift+Delete, as the author asked: permanent, skipping the
    /// trash, with the confirmation saying so before anything
    /// moves.  Plain Delete and the Delete button move a file to
    /// the trash instead; this door opens the guarded writer, whose
    /// own rules decide again underneath: FLOWDATA only, inside the
    /// partition, a folder only whole and checked, no EXE/EFI/DLL code, never the account
    /// verifier (which Files never even lists).  The checks here
    /// only refuse sooner and in plainer words; they are not the
    /// guard, and nothing is deleted until Enter or the button.
    fn fx_permanent_delete(&mut self) {
        let pane = self.fx_active();
        if self.fx_readonly_refused(pane) {
            return;
        }
        let mut rows = [0; storage::MAX_LISTED];
        let count = self.fx_marked_rows(pane, &mut rows);
        if count == 0 {
            self.files_status = "Select a file first; Shift+Delete deletes it permanently.";
            serial::write(b"files: Shift+Delete refused, nothing selected\n");
            return;
        }
        // Every row first: one protected file, or a folder whose
        // whole tree the writer refuses, and the question is never
        // even asked.
        for &i in &rows[..count] {
            let entry = self.fx_entries[pane][i];
            let folder_why = if entry.directory {
                let mut out = [0u8; 384];
                let n = self.fx_path(pane, &entry.name[..entry.name_len], &mut out);
                disk(|| storage::folder_delete_check(&out[..n])).err()
            } else {
                None
            };
            if let Some(why) = Self::fx_delete_refusal(&entry, true).or(folder_why) {
                self.files_status = why;
                serial::write(b"files: Shift+Delete refused ");
                serial::write(&entry.name[..entry.name_len]);
                serial::write(b": ");
                serial::write(why.as_bytes());
                serial::write(b"\n");
                return;
            }
        }
        self.confirm_delete = true;
        self.permanent_delete = true;
        self.files_status = "";
        serial::write(b"files: Shift+Delete asks first about ");
        if count == 1 {
            let entry = self.fx_entries[pane][rows[0]];
            serial::write(&entry.name[..entry.name_len]);
        } else {
            serial::num(count as u64);
            serial::write(b" selected items");
        }
        serial::write(b" (permanent, skipping the trash, no undo)\n");
    }

    fn delete_selected(&mut self) {
        let pane = self.fx_active();
        if self.fx_readonly_refused(pane) {
            self.confirm_delete = false;
            self.permanent_delete = false;
            return;
        }
        let mut rows = [0; storage::MAX_LISTED];
        let count = self.fx_marked_rows(pane, &mut rows);
        if count == 0 {
            return;
        }
        self.confirm_delete = false;
        let permanent = self.permanent_delete;
        self.permanent_delete = false;
        for (done, &i) in rows[..count].iter().enumerate() {
            let entry = self.fx_entries[pane][i];
            let mut out = [0u8; 384];
            let n = self.fx_path(pane, &entry.name[..entry.name_len], &mut out);
            let gone = if entry.directory {
                disk(|| storage::delete_folder(&out[..n])).map(|_| ())
            } else {
                disk(|| storage::delete_file(&out[..n]))
            };
            if let Err(e) = gone {
                serial::write(b"files: delete refused: ");
                serial::write(e.as_bytes());
                serial::write(b"\n");
                self.refresh_files();
                self.files_status = if done == 0 {
                    e
                } else {
                    "It stopped partway on a disk error; the earlier files are gone."
                };
                return;
            }
            if permanent {
                serial::write(b"files: permanently deleted ");
                serial::write(&out[..n]);
                serial::write(b"\n");
            }
        }
        serial::write(b"files: deleted selection count=");
        serial::num(count as u64);
        serial::write(b"\n");
        self.refresh_files();
        self.files_status = if permanent {
            "Permanently deleted, skipping the trash. No undo; clusters freed, flushed."
        } else {
            "Deleted, clusters freed, flushed."
        };
    }

    fn start_rename(&mut self) {
        if self.fx_many_refused() {
            return;
        }
        if self.fx_readonly_refused(self.fx_active()) {
            return;
        }
        let Some(entry) = self.fx_selected(self.fx_active()) else {
            self.files_status = "Select a file first.";
            return;
        };
        self.confirm_delete = false;
        self.files_status = "";
        self.rename_name = [0; 128];
        self.rename_len = entry.name_len.min(self.rename_name.len());
        self.rename_name[..self.rename_len].copy_from_slice(&entry.name[..self.rename_len]);
        self.rename_open = true;
        serial::write(b"desktop: Files rename opened\n");
    }

    fn apply_rename(&mut self) {
        let pane = self.fx_active();
        if self.fx_readonly_refused(pane) {
            self.rename_open = false;
            return;
        }
        let Some(entry) = self.fx_selected(pane) else {
            self.rename_open = false;
            return;
        };
        if self.rename_len == 0 {
            self.files_status = "Type a free name, long or Arabic included, like NOTE.TXT.";
            return;
        }
        let mut source = [0u8; 384];
        let source_len = self.fx_path(pane, &entry.name[..entry.name_len], &mut source);
        let name = self.rename_name;
        let name_len = self.rename_len;
        let mut target = [0u8; 384];
        let target_len = self.fx_path(pane, &name[..name_len], &mut target);
        match disk(|| storage::rename(&source[..source_len], &target[..target_len])) {
            Ok(()) => {
                self.files_status = "Renamed and flushed; data was not copied.";
                self.refresh_files();
            }
            // Keep the field open with the exact refusal, so the name
            // can be corrected instead of silently doing nothing.
            Err(e) => self.files_status = e,
        }
    }
}

impl Desktop {
    // ---- keyboard and pointer --------------------------------------------------

    fn fx_select_row(&mut self, pane: usize, row: usize) {
        let mut view = [0; storage::MAX_LISTED];
        let n = self.fx_view(pane, &mut view);
        if n == 0 {
            self.fx_set_single(pane, None);
            return;
        }
        let row = row.min(n - 1);
        self.fx_set_single(pane, Some(view[row]));
        let visible = files_visible(self.windows[FILES]);
        if row < self.fx_scroll[pane] {
            self.fx_scroll[pane] = row;
        } else if row >= self.fx_scroll[pane] + visible {
            self.fx_scroll[pane] = row + 1 - visible;
        }
        self.fx_scroll[pane] = self.fx_scroll[pane].min(max_scroll(n, visible));
    }

    fn fx_move_selection(&mut self, pane: usize, delta: i32) {
        let n = self.fx_counts[pane];
        if n == 0 {
            return;
        }
        let here = self.fx_selected_at[pane].filter(|&i| i < n);
        // One step past a page edge is the next page's first
        // row (or the previous page's last): arrows walk the
        // whole huge folder, page by page, marks page-local.
        let meta = self.fx_meta(pane);
        if delta == 1 && here == Some(n - 1)
            && meta.page_start + n < meta.total
        {
            self.fx_page_move(pane, 1);
            self.fx_select_row(pane, 0);
            return;
        }
        if delta == -1 && here == Some(0) && meta.page_start > 0 {
            self.fx_page_move(pane, -1);
            self.fx_select_row(pane, usize::MAX);
            return;
        }
        let row = here.map_or(0, |r| {
            (r as i32 + delta).clamp(0, n as i32 - 1) as usize
        });
        self.fx_select_row(pane, row);
    }

    /// PageUp/PageDown: a screenful inside the page, then the
    /// next or previous page itself at the edge.
    fn fx_page_key(&mut self, pane: usize, dir: i32) {
        let visible = files_visible(self.windows[FILES]);
        let n = self.fx_counts[pane];
        let meta = self.fx_meta(pane);
        if dir > 0 {
            if self.fx_scroll[pane] + visible < n {
                self.fx_move_selection(pane, visible as i32);
            } else if meta.page_start + n < meta.total {
                self.fx_page_move(pane, 1);
                self.fx_select_row(pane, 0);
            } else {
                self.fx_select_row(pane, usize::MAX);
            }
        } else if self.fx_scroll[pane] > 0 {
            self.fx_move_selection(pane, -(visible as i32));
        } else if meta.page_start > 0 {
            self.fx_page_move(pane, -1);
            self.fx_select_row(pane, usize::MAX);
        } else {
            self.fx_select_row(pane, 0);
        }
    }

    /// Home/End: the folder's real first/last row, across pages.
    fn fx_home_end(&mut self, pane: usize, end: bool) {
        let meta = self.fx_meta(pane);
        let pages = meta.total.div_ceil(FX_PAGE).max(1);
        let want = if end { pages - 1 } else { 0 };
        if meta.page_start / FX_PAGE != want {
            self.fx_tabs[self.fx_tab].panes[pane].page_start =
                want * FX_PAGE;
            self.fx_refresh_pane(pane);
        }
        self.fx_select_row(pane, if end { usize::MAX } else { 0 });
    }

    /// Shift+arrow: the range from the anchor to the row the
    /// arrow reached, in shown order, replacing the old range the
    /// way Shift+click does.  The anchor itself never moves, so
    /// arrowing back shrinks the same range it grew.
    fn fx_extend_selection(&mut self, pane: usize, delta: i32) {
        let mut view = [0; storage::MAX_LISTED];
        let n = self.fx_view(pane, &mut view);
        if n == 0 {
            return;
        }
        let here = self.fx_selected_at[pane]
            .and_then(|i| view[..n].iter().position(|&v| v == i));
        let Some(here) = here else {
            self.fx_select_row(pane, 0);
            return;
        };
        let anchor = self.fx_anchor[pane]
            .and_then(|i| view[..n].iter().position(|&v| v == i))
            .unwrap_or(here);
        let row = (here as i32 + delta).clamp(0, n as i32 - 1) as usize;
        self.fx_marked[pane] = view[anchor.min(row)..=anchor.max(row)]
            .iter()
            .fold(0, |marks, &i| marks | (1u128 << i));
        self.fx_selected_at[pane] = Some(view[row]);
        self.fx_anchor[pane] = Some(view[anchor]);
        let visible = files_visible(self.windows[FILES]);
        if row < self.fx_scroll[pane] {
            self.fx_scroll[pane] = row;
        } else if row >= self.fx_scroll[pane] + visible {
            self.fx_scroll[pane] = row + 1 - visible;
        }
        self.files_status = "";
        self.fx_log_selection(pane);
    }

    /// Ctrl+A: everything this page shows, and only that
    /// (selection is page-local in a huge folder).
    fn fx_select_all(&mut self, pane: usize) {
        let mut view = [0; storage::MAX_LISTED];
        let n = self.fx_view(pane, &mut view);
        if n == 0 {
            return;
        }
        self.fx_marked[pane] = view[..n].iter().fold(0, |m, &i| m | (1u128 << i));
        self.fx_selected_at[pane] = Some(view[n - 1]);
        self.fx_anchor[pane] = Some(view[0]);
        self.files_status = "";
        self.fx_log_selection(pane);
    }

    fn fx_search_changed(&mut self, pane: usize) {
        // Instant means instant, on either drive: the search is
        // storage's sorted page now, so a huge folder filters
        // without being held whole.  Searching returns to the
        // first page; marks that still show survive by name.
        self.fx_tabs[self.fx_tab].panes[pane].page_start = 0;
        self.fx_refresh_pane_keep(pane, true);
        self.fx_scroll[pane] = 0;
        let meta = self.fx_meta(pane);
        serial::write(b"files: search '");
        serial::write(&meta.query[..meta.query_len]);
        serial::write(b"' in ");
        serial::write(drive_prefix(meta.drive));
        serial::write(&meta.path[..meta.path_len]);
        serial::write(b" matches=");
        serial::num(meta.total as u64);
        serial::write(b"\n");
    }

    pub(super) fn files_key(&mut self, key: u8) {
        if self.fx_drag.is_some() {
            // The held button owns Files: Esc cancels the drag
            // (the release then does nothing), and no other key
            // moves a selection out from under the pointer.
            if key == 27 {
                self.fx_drag = None;
                self.fx_last_click = None;
                self.files_status = "Drag cancelled; nothing changed.";
                serial::write(b"files: drag cancelled by Esc\n");
            }
            return;
        }
        if self.fx_trash_open {
            self.fx_trash_key(key);
            return;
        }
        if self.confirm_delete {
            // The question owns the keyboard until it is answered:
            // Enter deletes, Esc keeps the file, nothing else moves
            // a selection out from under the name on the panel.
            match key {
                10 => self.delete_selected(),
                27 => {
                    self.confirm_delete = false;
                    let permanent = self.permanent_delete;
                    self.permanent_delete = false;
                    self.files_status = "Delete cancelled; the file is still there.";
                    serial::write(if permanent {
                        b"files: permanent delete cancelled, nothing deleted\n"
                    } else {
                        b"files: delete cancelled, nothing deleted\n"
                    });
                }
                _ => {}
            }
            return;
        }
        if self.rename_open {
            match key {
                27 => {
                    self.rename_open = false;
                    self.rename_len = 0;
                    self.files_status = "";
                }
                8 => {
                    // Backspace takes the whole character, so an
                    // Arabic letter never leaves half its bytes.
                    while self.rename_len > 0 {
                        self.rename_len -= 1;
                        if self.rename_name[self.rename_len] & 0xc0 != 0x80 {
                            break;
                        }
                    }
                }
                10 => self.apply_rename(),
                0x20..=0x7e if key != b'/' && key != b'\\' => {
                    // The keyboard layout decides the letter:
                    // Arabic layout types Arabic, whole UTF-8.
                    let (bytes, n) = typed_key(self.kb_arabic, key);
                    if self.rename_len + n <= self.rename_name.len()
                        && !bytes[..n].contains(&b'/')
                    {
                        self.rename_name[self.rename_len..self.rename_len + n]
                            .copy_from_slice(&bytes[..n]);
                        self.rename_len += n;
                    }
                }
                _ => {}
            }
            return;
        }
        let w = self.windows[FILES];
        if self.fx_preview_open {
            if let Some((_,_,_,vh,_,dh)) = self.fx_pdf_image_layout(w) {
                match key {
                    b' ' | 27 => self.fx_preview_open = false,
                    b'f' | b'F' => self.fx_pdf_image_toggle(),
                    0x83 => self.fx_pdf_step(-1),
                    0x84 => self.fx_pdf_step(1),
                    0x81 => scroll_by(&mut self.preview_scroll,-36,dh as usize,vh as usize),
                    0x82 => scroll_by(&mut self.preview_scroll,36,dh as usize,vh as usize),
                    KEY_PAGE_UP => scroll_by(&mut self.preview_scroll,-vh,dh as usize,vh as usize),
                    KEY_PAGE_DOWN => scroll_by(&mut self.preview_scroll,vh,dh as usize,vh as usize),
                    _ => {}
                }
                return;
            }
            let (_, _, pw, _) = preview_rect(w);
            let total = wrapped_count(&self.preview[..self.preview_len], pw - 76);
            let visible = preview_lines(w, self.fx_pdf_count > 0);
            match key {
                b' ' | 27 => self.fx_preview_open = false,
                0x83 if self.fx_pdf_count > 0 => self.fx_pdf_step(-1),
                0x84 if self.fx_pdf_count > 0 => self.fx_pdf_step(1),
                0x81 => scroll_by(&mut self.preview_scroll, -1, total, visible),
                0x82 => scroll_by(&mut self.preview_scroll, 1, total, visible),
                KEY_PAGE_UP => {
                    scroll_by(&mut self.preview_scroll, -(visible as i32), total, visible)
                }
                KEY_PAGE_DOWN => {
                    scroll_by(&mut self.preview_scroll, visible as i32, total, visible)
                }
                _ => {}
            }
            return;
        }
        let pane = self.fx_active();
        if self.fx_search_focus {
            match key {
                27 | 10 => self.fx_search_focus = false,
                9 => {
                    self.fx_tabs[self.fx_tab].active = 1 - pane;
                    self.fx_log_panes(b"pane focused;");
                }
                8 => {
                    let meta = &mut self.fx_tabs[self.fx_tab].panes[pane];
                    // One whole character back, Arabic included.
                    while meta.query_len > 0 {
                        meta.query_len -= 1;
                        if meta.query[meta.query_len] & 0xc0 != 0x80 {
                            break;
                        }
                    }
                    self.fx_search_changed(pane);
                }
                0x81 => self.fx_move_selection(pane, -1),
                0x82 => self.fx_move_selection(pane, 1),
                KEY_PAGE_UP => self.fx_page_key(pane, -1),
                KEY_PAGE_DOWN => self.fx_page_key(pane, 1),
                // Latin and Arabic both: NTFS names are Arabic
                // too.  The layout in force decides the letter,
                // as in the editor; the needle is UTF-8 either way.
                0x20..=0x7e => {
                    let (bytes, n) = typed_key(self.kb_arabic, key);
                    let meta = &mut self.fx_tabs[self.fx_tab].panes[pane];
                    if meta.query_len + n <= meta.query.len() {
                        meta.query[meta.query_len..meta.query_len + n]
                            .copy_from_slice(&bytes[..n]);
                        meta.query_len += n;
                        self.fx_search_changed(pane);
                    }
                }
                _ => {}
            }
            return;
        }
        match key {
            9 => {
                self.fx_tabs[self.fx_tab].active = 1 - pane;
                self.fx_log_panes(b"pane focused;");
            }
            0x83 => {
                self.fx_tabs[self.fx_tab].active = 0;
                self.fx_log_panes(b"pane focused;");
            }
            0x84 => {
                self.fx_tabs[self.fx_tab].active = 1;
                self.fx_log_panes(b"pane focused;");
            }
            b' ' => self.fx_open_preview(),
            10 => self.fx_open_selected(pane),
            8 => self.fx_back(pane),
            b'/' => self.fx_search_focus = true,
            20 => self.fx_new_tab(),              // Ctrl+T
            23 => self.fx_close_tab(self.fx_tab), // Ctrl+W
            1 => self.fx_select_all(pane), // Ctrl+A, what the search shows
            3 => self.fx_clip_set(false), // Ctrl+C, the file clipboard
            24 => self.fx_clip_set(true), // Ctrl+X
            22 => self.fx_paste(),        // Ctrl+V, into this folder
            0x81 => self.fx_move_selection(pane, -1),
            0x82 => self.fx_move_selection(pane, 1),
            KEY_SHIFT_UP => self.fx_extend_selection(pane, -1),
            KEY_SHIFT_DOWN => self.fx_extend_selection(pane, 1),
            KEY_PAGE_UP => self.fx_page_key(pane, -1),
            KEY_PAGE_DOWN => self.fx_page_key(pane, 1),
            0x85 => self.fx_home_end(pane, false),
            // The real last row of the whole folder, across pages.
            0x86 => self.fx_home_end(pane, true),
            KEY_SHIFT_DELETE => self.fx_permanent_delete(),
            127 => self.fx_trash_selected(),
            27 => {
                self.confirm_delete = false;
                self.permanent_delete = false;
                self.fx_set_single(pane, None);
                self.files_status = "";
            }
            _ => {}
        }
    }

    pub(super) fn files_wheel(&mut self, delta: i32) {
        let w = self.windows[FILES];
        if self.fx_trash_open {
            scroll_by(&mut self.fx_trash_scroll, delta, self.fx_trash_count, trash_visible(w));
            return;
        }
        if self.fx_preview_open {
            if let Some((_,_,_,vh,_,dh)) = self.fx_pdf_image_layout(w) {
                scroll_by(&mut self.preview_scroll,delta.saturating_mul(36),dh as usize,vh as usize);
                return;
            }
            let (_, _, pw, _) = preview_rect(w);
            let total = wrapped_count(&self.preview[..self.preview_len], pw - 76);
            scroll_by(&mut self.preview_scroll, delta, total, preview_lines(w, self.fx_pdf_count > 0));
            return;
        }
        for pane in 0..2 {
            let (x, y, pw, ph) = pane_rect(w, pane);
            if inside(self.cursor_x, self.cursor_y, x, y, pw, ph) {
                let n = self.fx_counts[pane];
                let visible = files_visible(w);
                let meta = self.fx_meta(pane);
                // Wheeling past a page edge turns the page, so
                // the wheel alone walks a huge folder whole.
                if delta > 0
                    && self.fx_scroll[pane] >= max_scroll(n, visible)
                    && meta.page_start + n < meta.total
                {
                    self.fx_page_move(pane, 1);
                } else if delta < 0
                    && self.fx_scroll[pane] == 0
                    && meta.page_start > 0
                {
                    self.fx_page_move(pane, -1);
                    self.fx_scroll[pane] =
                        max_scroll(self.fx_counts[pane], visible);
                } else {
                    scroll_by(&mut self.fx_scroll[pane], delta, n, visible);
                }
                return;
            }
        }
    }

    pub(super) fn files_click(&mut self, x: i32, y: i32) {
        let w = self.windows[FILES];
        if self.fx_trash_open {
            self.fx_trash_click(x, y);
            return;
        }
        if self.fx_preview_open {
            let (px, py, pw, ph) = preview_rect(w);
            if inside(x, y, px + pw - 112, py + 16, 92, 36) || !inside(x, y, px, py, pw, ph) {
                self.fx_preview_open = false;
            } else if self.fx_pdf_count > 0
                && self.fx_pdf_at > 0
                && inside(x, y, px + 24, py + ph - 81, 92, 38)
            {
                self.fx_pdf_step(-1);
            } else if self.fx_pdf_count > 0
                && self.fx_pdf_at + 1 < self.fx_pdf_count
                && inside(x, y, px + pw - 116, py + ph - 81, 92, 38)
            {
                self.fx_pdf_step(1);
            } else if self.fx_pdf_image_dims.0 > 0 && pw >= 540
                && inside(x,y,px+126,py+ph-81,104,38) {
                self.fx_pdf_image_toggle();
            } else if let Some((_,vy,_,vh,_,dh)) = self.fx_pdf_image_layout(w) {
                scrollbar_click(x,y,px+pw-34,vy,vh,dh as usize,vh as usize,&mut self.preview_scroll);
            } else {
                let total = wrapped_count(&self.preview[..self.preview_len], pw - 76);
                scrollbar_click(
                    x,
                    y,
                    px + pw - 34,
                    py + 92,
                    preview_lines(w, self.fx_pdf_count > 0) as i32 * 20,
                    total,
                    preview_lines(w, self.fx_pdf_count > 0),
                    &mut self.preview_scroll,
                );
            }
            return;
        }
        if self.rename_open {
            if inside(x, y, w.x + w.w - 164, w.y + w.h - 176, 140, 38) {
                self.apply_rename();
            }
            return;
        }
        if self.confirm_delete {
            if inside(x, y, w.x + w.w - 236, w.y + w.h - 164, 108, 38) {
                self.delete_selected();
            } else if inside(x, y, w.x + w.w - 116, w.y + w.h - 164, 92, 38) {
                self.confirm_delete = false;
                self.permanent_delete = false;
                self.files_status = "Delete cancelled; the file is still there.";
                serial::write(b"files: delete cancelled, nothing deleted\n");
            }
            return;
        }
        for tab in 0..self.fx_tab_count {
            let (tx, ty, tw, th) = tab_rect(w, tab);
            if inside(x, y, tx, ty, tw, th) {
                self.fx_search_focus = false;
                if self.fx_tab_count > 1 && x >= tx + tw - 30 {
                    self.fx_close_tab(tab);
                } else {
                    self.fx_switch_tab(tab);
                }
                return;
            }
        }
        if self.fx_tab_count < FX_TABS {
            let (tx, ty, _, th) = tab_rect(w, self.fx_tab_count);
            if inside(x, y, tx, ty, 42, th) {
                self.fx_new_tab();
                return;
            }
        }
        let (sx, sy, sw, sh) = search_rect(w);
        if inside(x, y, sx, sy, sw, sh) {
            self.fx_search_focus = true;
            return;
        }
        for i in 0..3 {
            let (bx, by, bw, bh) = sort_rect(w, i);
            if inside(x, y, bx, by, bw, bh) {
                self.fx_search_focus = false;
                let pane = self.fx_active();
                let meta = &mut self.fx_tabs[self.fx_tab].panes[pane];
                if meta.sort == i as u8 {
                    meta.desc = !meta.desc;
                } else {
                    meta.sort = i as u8;
                    meta.desc = false;
                }
                // Sorting returns to the first page, marks kept
                // by name where they still show.
                meta.page_start = 0;
                self.fx_refresh_pane_keep(pane, true);
                self.fx_scroll[pane] = 0;
                let meta = self.fx_meta(pane);
                serial::write(b"files: sort pane=");
                serial::num(pane as u64);
                serial::write(b" by=");
                serial::write(match meta.sort {
                    1 => b"size",
                    2 => b"type",
                    _ => b"name",
                });
                serial::write(if meta.desc {
                    b" descending\n"
                } else {
                    b" ascending\n"
                });
                return;
            }
        }
        let (tx, ty, tw, th) = trash_button_rect(w);
        if inside(x, y, tx, ty, tw, th) {
            self.fx_open_trash();
            return;
        }
        let (bx, by, bw, bh) = paste_rect(w);
        if inside(x, y, bx, by, bw, bh) {
            self.fx_search_focus = false;
            self.fx_paste();
            return;
        }
        for pane in 0..2 {
            let (px, py, pw, ph) = pane_rect(w, pane);
            if !inside(x, y, px, py, pw, ph) {
                continue;
            }
            self.fx_search_focus = false;
            if self.fx_active() != pane {
                self.fx_tabs[self.fx_tab].active = pane;
                self.fx_log_panes(b"pane focused;");
            }
            let meta = self.fx_meta(pane);
            if drive_slots() > 1 {
                for drive in 0..=USB_DRIVE {
                    if !drive_visible(drive) { continue; }
                    let (cx, cy, cw, ch) = drive_rect(w, pane, drive as usize);
                    if inside(x, y, cx, cy, cw, ch) {
                        if meta.drive != drive || drive == USB_DRIVE {
                            self.fx_go_drive(pane, drive);
                        }
                        return;
                    }
                }
            }
            for i in 0..2 {
                let (bx, by, bw, bh) = page_rect(w, pane, i);
                if inside(x, y, bx, by, bw, bh) {
                    self.fx_page_move(pane, if i == 0 { -1 } else { 1 });
                    return;
                }
            }
            if meta.path_len > 0 && inside(x, y, px + 8, py + 6, 58, 28) {
                self.fx_back(pane);
                return;
            }
            let mut view = [0; storage::MAX_LISTED];
            let n = self.fx_view(pane, &mut view);
            let visible = files_visible(w);
            if scrollbar_click(
                x,
                y,
                px + pw - 26,
                py + 42,
                visible as i32 * ROW,
                n,
                visible,
                &mut self.fx_scroll[pane],
            ) {
                return;
            }
            let top = py + 42;
            if y >= top && y < top + visible as i32 * ROW {
                let first = self.fx_scroll[pane].min(max_scroll(n, visible));
                let row = first + ((y - top) / ROW) as usize;
                if row < n {
                    let entry = view[row];
                    let now = TICKS.load(Ordering::SeqCst);
                    let held = self.click_modifiers;
                    if held & MOD_SHIFT != 0 {
                        // A range in shown order from the anchor;
                        // Ctrl+Shift adds it to what was marked.
                        // A modified click is never half a double
                        // click, so it can never open a file.
                        let anchor = self.fx_anchor[pane]
                            .and_then(|i| view[..n].iter().position(|&v| v == i))
                            .unwrap_or(row);
                        let range = view[anchor.min(row)..=anchor.max(row)]
                            .iter()
                            .fold(0, |m, &i| m | (1u128 << i));
                        self.fx_marked[pane] = if held & MOD_CTRL != 0 {
                            self.fx_marked[pane] | range
                        } else {
                            range
                        };
                        self.fx_selected_at[pane] = Some(entry);
                        self.fx_anchor[pane] = Some(view[anchor]);
                        self.fx_last_click = None;
                        self.files_status = "";
                        self.fx_log_selection(pane);
                        return;
                    }
                    if held & MOD_CTRL != 0 {
                        // One row on, or a marked row held: taking
                        // its mark off waits for the release, so
                        // Ctrl+drag copies the whole selection and
                        // a Ctrl click still toggles exactly as it
                        // did.  Never half a double click.
                        let marked = self.fx_marked[pane] & (1u128 << entry) != 0;
                        if !marked {
                            self.fx_marked[pane] |= 1u128 << entry;
                            self.fx_anchor[pane] = Some(entry);
                            self.fx_log_selection(pane);
                        }
                        self.fx_selected_at[pane] = Some(entry);
                        self.fx_last_click = None;
                        self.files_status = "";
                        self.fx_drag = Some((pane, entry, x, y, false, held, marked));
                        return;
                    }
                    let again = self.fx_last_click.is_some_and(|(p, e, t)| {
                        p == pane && e == entry && now.saturating_sub(t) <= 70
                    });
                    let marked = self.fx_marked[pane] & (1u128 << entry) != 0;
                    if again || !marked {
                        self.fx_set_single(pane, Some(entry));
                    } else {
                        // One of several marked rows, held: the
                        // selection stays whole for a drag, and a
                        // release without one keeps only this row.
                        self.fx_selected_at[pane] = Some(entry);
                    }
                    self.files_status = "";
                    if again {
                        self.fx_last_click = None;
                        self.fx_open_selected(pane);
                    } else {
                        self.fx_drag = Some((pane, entry, x, y, false, held, marked));
                        self.fx_last_click = Some((pane, entry, now));
                        let e = self.fx_entries[pane][entry];
                        serial::write(b"files: selected ");
                        if self.fx_drive(pane) == USB_DRIVE { serial::write(b"USB entry"); }
                        else { serial::write(&e.name[..e.name_len]); }
                        serial::write(b" pane=");
                        serial::num(pane as u64);
                        serial::write(b"\n");
                    }
                }
            }
            return;
        }
        self.fx_search_focus = false;
        for i in 0..8 {
            let (bx, by, bw, bh) = action_rect(w, i);
            if !inside(x, y, bx, by, bw, bh) {
                continue;
            }
            match i {
                0 => self.fx_open_preview(),
                1 => self.edit_selected(),
                2 => self.new_folder(),
                3 => self.start_rename(),
                4 => self.fx_trash_selected(),
                5 => self.fx_transfer(false),
                6 => self.fx_transfer(true),
                _ => {
                    if self.fx_selected_is_exe() {
                        self.launch_selected_hello();
                    } else if self.fx_selected_is_archive() {
                        self.fx_extract();
                    } else if self.fx_marked_count(self.fx_active()) > 0 {
                        self.fx_create_archive();
                    }
                }
            }
            return;
        }
    }
}

impl Desktop {
    // ---- drawing -----------------------------------------------------------------

    fn fx_tab_name(&self, tab: usize, out: &mut [u8; 160]) -> usize {
        let t = self.fx_tabs[tab];
        let meta = t.panes[t.active.min(1)];
        let mut n = 0;
        let prefix: &[u8] = match meta.drive { 1=>b"D: ", USB_DRIVE=>b"USB: ", _=>b"C: " };
        out[..prefix.len()].copy_from_slice(prefix);
        n += prefix.len();
        if meta.path_len == 0 {
            let root: &[u8] = if meta.drive == USB_DRIVE { b"FAT" } else if meta.drive == 1 {
                match storage::ntfs_volume() {
                    Some(volume) if volume.label_len > 0 => {
                        let take = volume.label_len.min(out.len() - n);
                        out[n..n + take]
                            .copy_from_slice(&volume.label[..take]);
                        return n + take;
                    }
                    _ => b"NTFS",
                }
            } else {
                b"FLOWDATA"
            };
            out[n..n + root.len()].copy_from_slice(root);
            return n + root.len();
        }
        let start = meta.path[..meta.path_len]
            .iter()
            .rposition(|&b| b == b'/')
            .map_or(0, |i| i + 1);
        let take = (meta.path_len - start).min(out.len() - n);
        out[n..n + take]
            .copy_from_slice(&meta.path[start..start + take]);
        n + take
    }

    fn draw_pane(&self, c: &Canvas, w: Window, pane: usize) {
        let (x, y, pw, ph) = pane_rect(w, pane);
        let active = self.fx_active() == pane;
        let meta = self.fx_meta(pane);
        c.rounded_gradient_alpha(
            x,
            y,
            pw,
            ph,
            16,
            if active {
                Color::hex(0x16314e)
            } else {
                Color::hex(0x0d2136)
            },
            Color::hex(0x081726),
            238,
        );
        c.rounded_stroke(
            x,
            y,
            pw,
            ph,
            16,
            if active { CYAN } else { WHITE },
            if active { 210 } else { 52 },
        );
        if active {
            c.rounded_rect(x + pw / 2 - 22, y - 1, 44, 3, 1, CYAN, 230);
        }
        let mut text_x = x + 14;
        if meta.path_len > 0 {
            c.rounded_rect(x + 8, y + 6, 58, 28, 9, WHITE, if active { 36 } else { 20 });
            let tw = label_width(self.arabic, Style::SmallBold, "Back", "رجوع");
            label(
                c,
                self.arabic,
                Style::SmallBold,
                x + 8 + (58 - tw) / 2,
                y + 12,
                "Back",
                "رجوع",
                WHITE,
            );
            text_x = x + 74;
        }
        draw_fx_icon(
            c,
            text_x,
            y + 9,
            if meta.path_len == 0 {
                FxKind::Disk
            } else {
                FxKind::Folder
            },
            1,
        );
        // The title is the drive and the folder, whole: C:/... or
        // D:/... with the volume label at the D: root, and the
        // read-only fact in words, not a colour alone.
        let mut path = [0u8; 320];
        let mut path_len = 0;
        let head = drive_prefix(meta.drive);
        path[..head.len()].copy_from_slice(head);
        path_len += head.len();
        path[path_len..path_len + meta.path_len]
            .copy_from_slice(&meta.path[..meta.path_len]);
        path_len += meta.path_len;
        if meta.drive == 1 && meta.path_len == 0 {
            if let Some(volume) = storage::ntfs_volume() {
                if volume.label_len > 0 {
                    path[path_len] = b' ';
                    path_len += 1;
                    let take = volume.label_len.min(path.len() - path_len);
                    path[path_len..path_len + take]
                        .copy_from_slice(&volume.label[..take]);
                    path_len += take;
                }
            }
        }
        let has_drives = drive_slots()>1;
        let extra = if has_drives { (drive_slots() as i32-2)*40 } else { 0 };
        let title_room = pw - (text_x - x) - if has_drives { 196+extra } else { 104 };
        draw_fx_name(
            c,
            text_x + 32,
            y + 11,
            &path[..path_len],
            title_room.max(40),
            true,
            if active { WHITE } else { INK },
        );
        // Exact matching total, then the C:/D: chips.
        let mut count = Buf::new();
        count.n(meta.total as u64);
        let count_x = x + pw - if has_drives { 96+extra } else { 16 }
            - text_width(Style::Small, count.as_str(), false);
        draw_text(c, Style::Small, count_x, y + 14, count.as_str(), MUTED, false);
        if has_drives {
            for drive in 0..=USB_DRIVE {
                if !drive_visible(drive) { continue; }
                let (cx, cy, cw, ch) = drive_rect(w, pane, drive as usize);
                let here = meta.drive == drive;
                c.rounded_rect(
                    cx, cy, cw, ch, 8,
                    if here { ACCENT } else { WHITE },
                    if here { 235 } else { 26 },
                );
                if here {
                    c.rounded_stroke(cx, cy, cw, ch, 8, CYAN, 220);
                }
                draw_text(
                    c,
                    Style::SmallBold,
                    cx + 9,
                    cy + 5,
                    drive_name(drive),
                    if here { Color::hex(0x041630) } else { MUTED },
                    false,
                );
            }
        }
        c.rect_alpha(x + 12, y + 38, pw - 24, 1, WHITE, 26);

        let n = self.fx_counts[pane];
        if n == 0 {
            label(
                c,
                self.arabic,
                Style::Small,
                x + 16,
                y + 58,
                if meta.query_len > 0 {
                    "Nothing in this folder matches."
                } else {
                    "This folder is empty."
                },
                if meta.query_len > 0 {
                    "ما في شي بهالمجلد بيطابق."
                } else {
                    "هالمجلد فاضي."
                },
                MUTED,
            );
        }
        let visible = files_visible(w);
        let first = self.fx_scroll[pane].min(max_scroll(n, visible));
        for row in 0..visible.min(n.saturating_sub(first)) {
            let i = first + row;
            let e = &self.fx_entries[pane][i];
            let ry = y + 42 + row as i32 * ROW;
            if self.fx_marked[pane] & (1u128 << i) != 0 {
                // Every marked row carries the blue; the last one
                // touched keeps the rim.  Blue only: orange stays
                // confirm and progress.
                c.rounded_rect(
                    x + 6,
                    ry + 1,
                    pw - 38,
                    ROW - 2,
                    8,
                    if active { ACCENT } else { WHITE },
                    if active { 92 } else { 30 },
                );
                if active && self.fx_selected_at[pane] == Some(i) {
                    c.rounded_stroke(x + 6, ry + 1, pw - 38, ROW - 2, 8, CYAN, 190);
                }
            }
            draw_fx_icon(
                c,
                x + 14,
                ry + 2,
                fx_kind(&e.name[..e.name_len], e.directory),
                1,
            );
            draw_fx_name(
                c,
                x + 50,
                ry + 5,
                &e.name[..e.name_len],
                pw - 168,
                false,
                if active { WHITE } else { INK },
            );
            if e.truncated {
                // Named as cut, never dressed as openable.
                label(
                    c,
                    self.arabic,
                    Style::Small,
                    x + pw - 42
                        - label_width(self.arabic, Style::Small, "cut name", "اسم مقطوع"),
                    ry + 8,
                    "cut name",
                    "اسم مقطوع",
                    Color::hex(0xff9a8a),
                );
            } else if e.directory {
                label(
                    c,
                    self.arabic,
                    Style::Small,
                    x + pw - 42
                        - label_width(self.arabic, Style::Small, "folder", "مجلد"),
                    ry + 8,
                    "folder",
                    "مجلد",
                    MUTED,
                );
            } else {
                let mut b = Buf::new();
                fx_size_text(e.size, &mut b);
                draw_text(
                    c,
                    Style::Small,
                    x + pw - 42 - text_width(Style::Small, b.as_str(), false),
                    ry + 8,
                    b.as_str(),
                    MUTED,
                    false,
                );
            }
        }
        draw_scrollbar(
            c,
            x + pw - 26,
            y + 42,
            visible as i32 * ROW,
            n,
            visible,
            first,
        );
        // The page bar: prev/next, page x/y, rows a-b of the
        // exact total, and the page-local selection said plainly
        // whenever there is more than one page.  D: says
        // read-only here too, in the system language.
        let pages = meta.total.div_ceil(FX_PAGE).max(1);
        let here = meta.page_start / FX_PAGE;
        for i in 0..2 {
            let (bx, by, bw, bh) = page_rect(w, pane, i);
            let enabled = if i == 0 { here > 0 } else { here + 1 < pages };
            c.rounded_rect(bx, by, bw, bh, 7, WHITE, if enabled { 40 } else { 14 });
            if enabled {
                c.rounded_stroke(bx, by, bw, bh, 7, CYAN, 150);
            }
            let (en, ar) = if i == 0 {
                ("< Prev", "السابق")
            } else {
                ("Next >", "التالي")
            };
            let tw = label_width(self.arabic, Style::SmallBold, en, ar);
            label(
                c,
                self.arabic,
                Style::SmallBold,
                bx + (bw - tw) / 2,
                by + 4,
                en,
                ar,
                if enabled { WHITE } else { MUTED },
            );
        }
        let mut en = Buf::new();
        let mut ar = Buf::new();
        if meta.total == 0 {
            en.s("0 rows");
            ar.s("0 صف");
        } else {
            en.s("Page ").n((here + 1) as u64).s("/").n(pages as u64)
                .s("  ").n((meta.page_start + 1) as u64).s("-")
                .n((meta.page_start + n) as u64).s(" of ")
                .n(meta.total as u64);
            ar.s("صفحة ").n((here + 1) as u64).s("/").n(pages as u64)
                .s("  ").n((meta.page_start + 1) as u64).s("-")
                .n((meta.page_start + n) as u64).s(" من ")
                .n(meta.total as u64);
        }
        if pages > 1 {
            en.s(" - selection: page");
            ar.s(" - الاختيار: الصفحة");
        }
        if meta.drive == USB_DRIVE {
            en.s(" - USB read-only (max 32)");
            ar.s(" - USB قراءة فقط (32)");
        } else if meta.drive == 1 {
            en.s(" - D: read-only");
            ar.s(" - D: قراءة فقط");
        }
        let mut short = Buf::new();
        short.s(if self.arabic { "صفحة " } else { "Page " })
            .n((here + 1) as u64).s("/").n(pages as u64);
        let shown = if self.arabic { ar.as_str() } else { en.as_str() };
        let shown = if text_width(Style::Small, shown, self.arabic)
            > pw - 156
        {
            short.as_str()
        } else {
            shown
        };
        let tw = text_width(Style::Small, shown, self.arabic);
        draw_text(
            c,
            Style::Small,
            x + (pw - tw) / 2,
            y + ph - 21,
            shown,
            MUTED,
            self.arabic,
        );
    }

    fn draw_preview(&self, c: &Canvas, w: Window) {
        let (x, y, pw, ph) = preview_rect(w);
        // The panes step back; the preview is the one lit thing.
        c.rounded_rect(
            w.x + 8,
            w.y + 50,
            w.w - 16,
            w.h - 58,
            20,
            Color::hex(0x02061a),
            150,
        );
        glass_panel(c, x, y, pw, ph, 20, 252, true);
        draw_fx_icon(
            c,
            x + 20,
            y + 14,
            fx_kind(
                &self.fx_preview_name[..self.fx_preview_name_len],
                self.fx_preview_dir,
            ),
            2,
        );
        draw_fx_name(
            c,
            x + 82,
            y + 18,
            &self.fx_preview_name[..self.fx_preview_name_len],
            pw - 218,
            true,
            WHITE,
        );
        let mut meta = Buf::new();
        let drive = if self.fx_preview_drive == USB_DRIVE { "USB (FAT, read-only)" } else if self.fx_preview_drive == 1 {
            "D: (NTFS, read-only)"
        } else {
            "C: (FLOWDATA)"
        };
        if self.fx_preview_dir {
            meta.s("folder on ").s(drive);
        } else {
            meta.n(self.fx_preview_size).s(" bytes on ").s(drive);
        }
        draw_text(c, Style::Small, x + 82, y + 44, meta.as_str(), MUTED, false);
        self.chip(c, x + pw - 112, y + 16, 92, "Close", "إغلاق", false);
        c.rect_alpha(x + 20, y + 74, pw - 40, 1, WHITE, 30);
        if let Some((vx,vy,vw,vh,dw,dh)) = self.fx_pdf_image_layout(w) {
            let (sw,sh)=self.fx_pdf_image_dims;
            let pixels=unsafe { &*core::ptr::addr_of!(PDF_PREVIEW_PIXELS) };
            let scroll=self.preview_scroll.min(max_scroll(dh as usize,vh as usize)) as i32;
            let ox=vx+(vw-dw)/2; let oy=vy+((vh-dh).max(0))/2-scroll;
            for yy in oy.max(vy)..(oy+dh).min(vy+vh) {
                let sy=((yy-oy) as usize*sh/dh as usize).min(sh-1);
                for xx in ox.max(vx)..(ox+dw).min(vx+vw) {
                    let sx=((xx-ox) as usize*sw/dw as usize).min(sw-1);
                    let at=(sy*sw+sx)*3;
                    c.pixel(xx,yy,Color(pixels[at],pixels[at+1],pixels[at+2]));
                }
            }
            draw_scrollbar(c,x+pw-34,vy,vh,dh as usize,vh as usize,scroll as usize);
        } else {
        let total = wrapped_count(&self.preview[..self.preview_len], pw - 76);
        let visible = preview_lines(w, self.fx_pdf_count > 0);
        let first = self.preview_scroll.min(max_scroll(total, visible));
        for row in 0..visible {
            let Some((start, end)) =
                wrapped_at(&self.preview[..self.preview_len], first + row, pw - 76)
            else {
                break;
            };
            let line =
                core::str::from_utf8(&self.preview[start..end]).unwrap_or("");
            draw_text(
                c,
                Style::Small,
                x + 24,
                y + 92 + row as i32 * 20,
                line,
                INK,
                rtl_text(line),
            );
        }
        draw_scrollbar(
            c,
            x + pw - 34,
            y + 92,
            visible as i32 * 20,
            total,
            visible,
            first,
        );
        }
        if self.fx_pdf_count > 0 {
            let by = y + ph - 81;
            if self.fx_pdf_image_dims.0 > 0 && pw >= 540 {
                self.chip(c,x+126,by,104,if self.fx_pdf_fit_width {"Fit page"} else {"Fit width"},if self.fx_pdf_fit_width {"صفحة"} else {"العرض"},false);
            }
            if self.fx_pdf_at > 0 {
                self.chip(c, x + 24, by, 92, "< Prev", "السابق", true);
            }
            if self.fx_pdf_at + 1 < self.fx_pdf_count {
                self.chip(c, x + pw - 116, by, 92, "Next >", "التالي", true);
            }
            let mut page = Buf::new();
            page.n((self.fx_pdf_at + 1) as u64).s(" / ").n(self.fx_pdf_count as u64);
            draw_text(c, Style::UiBold, x + pw / 2 - 38, by + 10, page.as_str(), WHITE, false);
        }
        let note_y = y + ph - 34;
        if !self.fx_preview_note.is_empty() {
            draw_text(
                c,
                Style::Small,
                x + 24,
                note_y,
                if self.arabic && self.fx_preview_drive == USB_DRIVE { fx_status_ar(self.fx_preview_note).unwrap_or(self.fx_preview_note) } else { self.fx_preview_note },
                ACCENT,
                self.arabic && self.fx_preview_drive == USB_DRIVE && fx_status_ar(self.fx_preview_note).is_some(),
            );
        } else {
            label(
                c,
                self.arabic,
                Style::Small,
                x + 24,
                note_y,
                "Space or Esc closes.",
                "مسافة أو Esc للإغلاق.",
                MUTED,
            );
        }
    }

    pub(super) fn draw_files(&self, c: &Canvas, f: &Facts, w: Window) {
        if !f.storage.found && storage::ntfs_volume().is_none() {
            draw_text(
                c,
                Style::Ui,
                w.x + 24,
                w.y + 110,
                "No NVMe/AHCI GPT FAT32 or NTFS disk found.",
                MUTED,
                false,
            );
            return;
        }
        // Tabs: the focused folder of each, a close mark when there
        // is more than one, and one honest plus.
        for tab in 0..self.fx_tab_count {
            let (x, y, tw, th) = tab_rect(w, tab);
            let active = tab == self.fx_tab;
            c.rounded_gradient_alpha(
                x,
                y,
                tw,
                th,
                11,
                if active {
                    Color::hex(0x2a5582)
                } else {
                    Color::hex(0x142e4a)
                },
                Color::hex(0x0d2136),
                240,
            );
            c.rounded_stroke(
                x,
                y,
                tw,
                th,
                11,
                if active { CYAN } else { WHITE },
                if active { 200 } else { 56 },
            );
            c.rounded_rect(x + 12, y + 10, 20, 13, 4, Color::hex(0x4da3ff), 255);
            c.rounded_rect(x + 12, y + 7, 10, 5, 2, Color::hex(0x7dbdff), 255);
            let mut name = [0u8; 160];
            let n = self.fx_tab_name(tab, &mut name);
            draw_fx_name(
                c,
                x + 40,
                y + 10,
                &name[..n],
                tw - 76,
                true,
                if active { WHITE } else { MUTED },
            );
            if self.fx_tab_count > 1 {
                draw_text(c, Style::Ui, x + tw - 24, y + 6, "x", MUTED, false);
            }
        }
        if self.fx_tab_count < FX_TABS {
            let (x, y, _, th) = tab_rect(w, self.fx_tab_count);
            c.rounded_rect(x, y, 42, th, 11, BUTTON, 230);
            c.rounded_stroke(x, y, 42, th, 11, WHITE, 70);
            draw_text(c, Style::UiBold, x + 15, y + 6, "+", Color::hex(0x041a30), false);
        }
        label(
            c,
            self.arabic,
            Style::Small,
            w.x + w.w - 168,
            w.y + 64,
            match (f.storage.nvme, f.storage.writable) {
                (true, true) => "NVMe, writing",
                (true, false) => "NVMe, read-only",
                (false, true) => "AHCI, writing",
                (false, false) => "AHCI, read-only",
            },
            if f.storage.writable {
                "كتابة محروسة"
            } else {
                "قراءة فقط"
            },
            MUTED,
        );

        // The focused pane's search, then its sorting.  Both name
        // their scope: one folder, one pane.
        let pane = self.fx_active();
        let meta = self.fx_meta(pane);
        let (sx, sy, sw, sh) = search_rect(w);
        c.rounded_rect(sx, sy, sw, sh, 12, Color::hex(0x03030c), 225);
        c.rounded_stroke(
            sx,
            sy,
            sw,
            sh,
            12,
            if self.fx_search_focus { CYAN } else { WHITE },
            if self.fx_search_focus { 220 } else { 70 },
        );
        c.circle(sx + 18, sy + 17, 7, MUTED, 0);
        c.rounded_stroke(sx + 11, sy + 10, 14, 14, 7, MUTED, 220);
        c.rect_alpha(sx + 23, sy + 23, 7, 2, MUTED, 220);
        if meta.query_len == 0 {
            label(
                c,
                self.arabic,
                Style::Small,
                sx + 38,
                sy + 11,
                "Search this folder",
                "ابحث بهالمجلد",
                MUTED,
            );
        } else {
            draw_fx_name(
                c,
                sx + 38,
                sy + 9,
                &meta.query[..meta.query_len],
                sw - 48,
                false,
                WHITE,
            );
        }
        if self.fx_search_focus && TICKS.load(Ordering::SeqCst) / 50 % 2 == 0 {
            let query =
                core::str::from_utf8(&meta.query[..meta.query_len])
                    .unwrap_or("");
            let used = text_width(Style::Ui, query, rtl_text(query));
            c.rect_alpha(sx + 40 + used, sy + 9, 2, 18, CYAN, 255);
        }
        for (i, (en, ar)) in [("Name", "الاسم"), ("Size", "الحجم"), ("Type", "النوع")]
            .iter()
            .enumerate()
        {
            let (x, y, bw, _) = sort_rect(w, i);
            self.chip(c, x, y, bw, en, ar, meta.sort == i as u8);
            if meta.sort == i as u8 {
                draw_text(
                    c,
                    Style::SmallBold,
                    x + bw - 15,
                    y + 12,
                    if meta.desc { "v" } else { "^" },
                    Color::hex(0x041630),
                    false,
                );
            }
        }
        // Paste, saying what is waiting: how many rows, and a copy
        // or a cut, or the plain shortcut while nothing is.
        {
            let (x, y, bw, _) = paste_rect(w);
            let mut en = Buf::new();
            let mut ar = Buf::new();
            // Files' own rows while they are still the clipboard,
            // else a Windows program's list: the button says what
            // Ctrl+V would really paste, either way.
            let (waiting, cut) = if self.fx_clip_count > 0
                && self.fx_clip_file_seq == procs::clipboard_file_sequence()
            {
                (self.fx_clip_count, self.fx_clip_cut)
            } else {
                let (_, _, count, cut, _) = locked(procs::clipboard_files_snapshot);
                (count, cut)
            };
            if waiting == 0 {
                en.s("Paste  Ctrl+V");
                ar.s("لصق Ctrl+V");
            } else {
                en.s("Paste ").n(waiting as u64).s(if cut { " cut" } else { " copy" });
                ar.s("لصق ").n(waiting as u64).s(if cut { " قص" } else { " نسخ" });
            }
            self.chip(c, x, y, bw, en.as_str(), ar.as_str(), waiting > 0);
        }

        // The trash, with its real count: read whenever Files
        // refreshes, never from the disk while drawing.
        {
            let (x, y, bw, _) = trash_button_rect(w);
            let mut en = Buf::new();
            en.s("Trash");
            let mut ar = Buf::new();
            ar.s("السلة");
            if self.fx_trash_count > 0 {
                en.s(" ").n(self.fx_trash_count as u64);
                ar.s(" ").n(self.fx_trash_count as u64);
            }
            self.chip(c, x, y, bw, en.as_str(), ar.as_str(), false);
        }

        self.draw_pane(c, w, 0);
        self.draw_pane(c, w, 1);

        if self.rename_open {
            c.rounded_rect(
                w.x + 16,
                w.y + w.h - 190,
                w.w - 32,
                72,
                14,
                Color::hex(0x102133),
                246,
            );
            c.rounded_stroke(w.x + 16, w.y + w.h - 190, w.w - 32, 72, 14, CYAN, 120);
            label(
                c,
                self.arabic,
                Style::UiBold,
                w.x + 32,
                w.y + w.h - 167,
                "New name",
                "الاسم الجديد",
                WHITE,
            );
            c.rounded_rect(
                w.x + 180,
                w.y + w.h - 176,
                w.w - 356,
                38,
                11,
                Color::hex(0x03030c),
                230,
            );
            c.rounded_stroke(w.x + 180, w.y + w.h - 176, w.w - 356, 38, 11, ACCENT, 180);
            c.text_bytes(
                &font::UI,
                w.x + 194,
                w.y + w.h - 167,
                &self.rename_name[..self.rename_len],
                WHITE,
            );
            self.button(
                c,
                w.x + w.w - 164,
                w.y + w.h - 176,
                140,
                if self.arabic { "تطبيق" } else { "Apply" },
            );
            if self.files_status.is_empty() {
                label(
                    c,
                    self.arabic,
                    Style::Small,
                    w.x + 32,
                    w.y + w.h - 130,
                    "Enter applies, Esc cancels. An existing name is never replaced.",
                    "Enter للتطبيق وEsc للإلغاء. ما منستبدل اسمًا موجودًا.",
                    MUTED,
                );
            } else {
                draw_text(
                    c,
                    Style::Small,
                    w.x + 32,
                    w.y + w.h - 130,
                    self.files_status,
                    Color::hex(0xff9a8a),
                    false,
                );
            }
        } else if self.confirm_delete {
            if let Some(e) = self.fx_selected(pane) {
                c.rounded_rect(
                    w.x + 16,
                    w.y + w.h - 176,
                    w.w - 32,
                    58,
                    14,
                    Color::hex(0x4a1420),
                    242,
                );
                let mut line = Buf::new();
                line.s(if self.permanent_delete {
                    "Permanently delete "
                } else {
                    "Delete "
                });
                if self.fx_marked_count(pane) > 1 {
                    line.n(self.fx_marked_count(pane) as u64)
                        .s(" selected items, folders whole");
                } else {
                    line.s(core::str::from_utf8(&e.name[..e.name_len]).unwrap_or("?"));
                    if e.directory {
                        line.s(" and everything inside it");
                    }
                }
                line.s(if self.permanent_delete {
                    "? No undo (Enter/Esc)"
                } else {
                    "?"
                });
                draw_text(
                    c,
                    Style::UiBold,
                    w.x + 32,
                    w.y + w.h - 157,
                    line.as_str(),
                    WHITE,
                    false,
                );
                self.button(
                    c,
                    w.x + w.w - 236,
                    w.y + w.h - 164,
                    108,
                    if self.arabic { "حذف" } else { "Delete" },
                );
                self.chip(
                    c,
                    w.x + w.w - 116,
                    w.y + w.h - 164,
                    92,
                    "Cancel",
                    "إلغاء",
                    false,
                );
            }
        } else if !self.files_status.is_empty() {
            // D: refusals speak the system language too.
            let ar = if self.arabic {
                fx_status_ar(self.files_status)
            } else {
                None
            };
            draw_text(
                c,
                Style::Small,
                w.x + 18,
                w.y + w.h - 94,
                ar.unwrap_or(self.files_status),
                INK,
                ar.is_some(),
            );
        } else if self.fx_marked_count(pane) > 0 {
            // The selection itself, counted off the listing: how
            // many rows and how many bytes Copy or Delete would take.
            let mut en = Buf::new();
            en.n(self.fx_marked_count(pane) as u64)
                .s(" selected, ")
                .n(self.fx_marked_bytes(pane))
                .s(" B.  Ctrl+click adds one, Shift+click a range, Ctrl+A all shown.");
            let mut ar = Buf::new();
            ar.n(self.fx_marked_count(pane) as u64)
                .s(" مختارة، ")
                .n(self.fx_marked_bytes(pane))
                .s(" B");
            label(c, self.arabic, Style::Small, w.x + 18, w.y + w.h - 94,
                  en.as_str(), ar.as_str(), INK);
        } else {
            if meta.drive == USB_DRIVE {
                label(c, self.arabic, Style::Small, w.x+18,w.y+w.h-94,
                    FX_USB_RO, "USB للقراءة فقط: تصفح المجلدات ومعاينة النصوص.", MUTED);
            } else if meta.drive == 1 {
                label(
                    c,
                    self.arabic,
                    Style::Small,
                    w.x + 18,
                    w.y + w.h - 94,
                    "D: is read-only. Copy files to C: (long/Arabic name, up to 32 MiB); Ctrl+drag copies too.",
                    "القرص D: للقراءة فقط. انسخ الملفات إلى C: (اسم 8.3، حتى 32 MiB)؛ وCtrl مع السحب بينسخ كمان.",
                    MUTED,
                );
            } else {
                label(
                    c,
                    self.arabic,
                    Style::Small,
                    w.x + 18,
                    w.y + w.h - 94,
                    "Drag rows to a folder, the other pane or Trash; Ctrl+drag copies. Nothing is replaced.",
                    "اسحب لمجلد أو للوحة الثانية أو السلة؛ Ctrl مع السحب بينسخ.",
                    MUTED,
                );
            }
        }

        let labels: [(&str, &str); 7] = [
            ("Preview", "معاينة"),
            ("Edit", "تحرير"),
            ("New Folder", "مجلد جديد"),
            ("Rename", "إعادة تسمية"),
            ("Delete", "حذف"),
            (if pane == 0 { "Copy >" } else { "< Copy" }, "نسخ"),
            (if pane == 0 { "Move >" } else { "< Move" }, "نقل"),
        ];
        for (i, (en, ar)) in labels.iter().enumerate() {
            let (x, y, bw, _) = action_rect(w, i);
            // Copy and Move are the point of two panes, so they carry
            // the accent; the rest stay quiet glass.
            self.chip(c, x, y, bw, en, ar, i >= 5);
        }
        let (x, y, bw, _) = action_rect(w, 7);
        if self.fx_selected_is_exe() {
            self.chip(c, x, y, bw, "Run program", "تشغيل البرنامج", true);
        } else if self.fx_selected_is_archive() {
            let kind = self.fx_selected(pane).and_then(|entry|
                archive::Kind::from_name(&entry.name[..entry.name_len]));
            if kind == Some(archive::Kind::Zip) {
                self.chip(c, x, y, bw, "Extract ZIP", "استخراج ZIP", true);
            } else {
                self.chip(c, x, y, bw, "Extract TAR", "استخراج TAR", true);
            }
        } else if self.fx_marked_count(pane) > 0 {
            self.chip(c, x, y, bw, "Create ZIP", "إنشاء ZIP", true);
        }
        self.draw_fx_drag(c, w);
        if self.fx_preview_open {
            self.draw_preview(c, w);
        }
        if self.fx_trash_open {
            self.draw_trash(c, w);
        }
    }
}

impl Desktop {
    /// The menu bar search found a FLOWDATA root entry: the left
    /// pane goes to the root and opens it there, in the open, rather
    /// than a second hidden file view appearing from nowhere.
    pub(super) fn fx_search_root(&mut self, wanted: storage::FileInfo) {
        self.fx_tabs[self.fx_tab].active = 0;
        let meta = &mut self.fx_tabs[self.fx_tab].panes[0];
        meta.drive = 0;
        meta.path_len = 0;
        meta.query_len = 0;
        meta.page_start = 0;
        self.fx_search_focus = false;
        self.refresh_files();
        if let Some(i) = self.fx_entries[0][..self.fx_counts[0]]
            .iter()
            .position(|e| e.name[..e.name_len] == wanted.name[..wanted.name_len])
        {
            self.fx_set_single(0, Some(i));
            self.fx_select_row(0, i);
            self.fx_open_selected(0);
            serial::write(b"desktop: search opened a root file\n");
        } else if self.fx_meta(0).total > FX_PAGE {
            // Past the first page of a huge root: search its
            // name rather than pretending it is not there.
            let name = &wanted.name[..wanted.name_len.min(24)];
            let meta = &mut self.fx_tabs[self.fx_tab].panes[0];
            meta.query[..name.len()].copy_from_slice(name);
            meta.query_len = name.len();
            self.fx_search_changed(0);
            if let Some(i) = self.fx_entries[0][..self.fx_counts[0]]
                .iter()
                .position(|e| {
                    e.name[..e.name_len] == wanted.name[..wanted.name_len]
                })
            {
                self.fx_set_single(0, Some(i));
                self.fx_select_row(0, i);
                self.fx_open_selected(0);
                serial::write(b"desktop: search opened a root file\n");
            }
        }
    }
}

impl Desktop {
    // ---- the trash ---------------------------------------------------------------
    //
    // Plain Delete and the Delete button move a file here; the
    // trash button (with the real count, read off the disk whenever
    // Files refreshes, never while drawing) opens this one panel:
    // every item with the path it came from, its size and when it
    // was trashed, restore to that exact place, and permanent
    // deletion or emptying only behind a question that says so.
    // Shift+Delete in the panes is still the author's permanent door,
    // and a Windows program's DeleteFileA still deletes for good,
    // the way that call means it; the trash is Files' own safety,
    // said plainly rather than pretended to be system-wide.

    fn fx_refresh_trash(&mut self) {
        let mut items = [storage::NO_TRASH_ITEM; storage::MAX_TRASH];
        match disk(|| storage::trash_list(&mut items)) {
            Ok(count) => {
                self.fx_trash = items;
                self.fx_trash_count = count;
                self.fx_trash_status = "";
            }
            Err(why) => {
                self.fx_trash_count = 0;
                self.fx_trash_status = why;
            }
        }
        self.fx_trash_at = self.fx_trash_at.min(self.fx_trash_count.saturating_sub(1));
        self.fx_trash_scroll = self
            .fx_trash_scroll
            .min(max_scroll(self.fx_trash_count, trash_visible(self.windows[FILES])));
        self.fx_trash_confirm = 0;
    }

    fn fx_open_trash(&mut self) {
        self.fx_refresh_trash();
        self.fx_trash_open = true;
        self.fx_search_focus = false;
        serial::write(b"files: trash open items=");
        serial::num(self.fx_trash_count as u64);
        serial::write(b"\n");
    }

    /// Why a row may not be deleted either way, in plain words.
    /// The writer underneath decides again; this only refuses
    /// sooner, and it is one place so the trash and Shift+Delete
    /// can never drift apart.
    fn fx_delete_refusal(entry: &FxEntry, permanent: bool) -> Option<&'static str> {
        let name = &entry.name[..entry.name_len];
        let code = [b"EXE".as_slice(), b"EFI", b"DLL"]
            .iter()
            .any(|ext| extension(name).eq_ignore_ascii_case(ext));
        let _ = permanent; // both doors take folders now
        if code {
            Some("Protected: EXE/EFI/DLL code is never deleted here.")
        } else if name.eq_ignore_ascii_case(b"FLOWACCT.DAT") {
            Some("Protected: the account file is never deleted here.")
        } else {
            None
        }
    }

    fn fx_trash_selected(&mut self) {
        let pane = self.fx_active();
        if self.fx_readonly_refused(pane) {
            return;
        }
        let mut rows = [0; storage::MAX_LISTED];
        let count = self.fx_marked_rows(pane, &mut rows);
        if count == 0 {
            self.files_status = "Select a file or folder first; Delete moves it to the trash.";
            return;
        }
        // Whole selection first, room included: one folder with
        // protected code inside, one protected file or a trash
        // without space for them all and nothing moves, instead of
        // half a selection in the trash.
        for &i in &rows[..count] {
            let entry = self.fx_entries[pane][i];
            if let Some(why) = Self::fx_delete_refusal(&entry, false) {
                self.files_status = why;
                serial::write(b"files: trash refused ");
                serial::write(&entry.name[..entry.name_len]);
                serial::write(b": ");
                serial::write(why.as_bytes());
                serial::write(b"\n");
                return;
            }
            let mut out = [0u8; 384];
            let n = self.fx_path(pane, &entry.name[..entry.name_len], &mut out);
            if let Err(why) = disk(|| storage::trash_check(&out[..n])) {
                self.files_status = why;
                serial::write(b"files: trash refused whole ");
                serial::write(&out[..n]);
                serial::write(b": ");
                serial::write(why.as_bytes());
                serial::write(b"\n");
                return;
            }
        }
        if self.fx_trash_count + count > storage::MAX_TRASH {
            self.files_status =
                "The trash has no room for them all; restore or empty some first. Nothing moved.";
            serial::write(b"files: trash refused whole, no room for the selection\n");
            return;
        }
        // TSC, because disk work runs with interrupts off and the
        // tick clock honestly stands still through it.
        let t0 = unsafe { core::arch::x86_64::_rdtsc() };
        for (done, &i) in rows[..count].iter().enumerate() {
            let entry = self.fx_entries[pane][i];
            let mut out = [0u8; 384];
            let n = self.fx_path(pane, &entry.name[..entry.name_len], &mut out);
            if let Err(why) = disk(|| storage::trash_file(&out[..n])) {
                serial::write(b"files: trash refused ");
                serial::write(&out[..n]);
                serial::write(b": ");
                serial::write(why.as_bytes());
                serial::write(b"\n");
                self.refresh_files();
                self.files_status = if done == 0 {
                    why
                } else {
                    "It stopped partway on a disk error; the earlier items are in the trash."
                };
                return;
            }
        }
        let cycles = unsafe { core::arch::x86_64::_rdtsc() }.wrapping_sub(t0);
        serial::write(b"files: trash move count=");
        serial::num(count as u64);
        serial::write(b" tsc=");
        serial::num(cycles);
        serial::write(b"\n");
        self.refresh_files();
        self.files_status = if count == 1 {
            "Moved to the trash, nothing copied. The Trash button restores it."
        } else {
            "Moved everything selected to the trash, nothing copied. The Trash button restores it."
        };
    }

    fn fx_trash_chosen(&self) -> Option<storage::TrashItem> {
        self.fx_trash.get(self.fx_trash_at).copied().filter(|_| {
            self.fx_trash_at < self.fx_trash_count
        })
    }

    fn fx_trash_restore(&mut self) {
        let Some(item) = self.fx_trash_chosen() else { return };
        let t0 = unsafe { core::arch::x86_64::_rdtsc() };
        let result = disk(|| storage::trash_restore(item.id));
        let cycles = unsafe { core::arch::x86_64::_rdtsc() }.wrapping_sub(t0);
        match result {
            Ok(()) => {
                serial::write(b"files: trash restore tsc=");
                serial::num(cycles);
                serial::write(b"\n");
                self.refresh_files();
                self.fx_trash_status = "Restored to its original place.";
            }
            Err(why) => {
                self.fx_trash_status = why;
                serial::write(b"files: trash restore refused: ");
                serial::write(why.as_bytes());
                serial::write(b"\n");
            }
        }
    }

    fn fx_trash_confirmed(&mut self) {
        let confirm = self.fx_trash_confirm;
        self.fx_trash_confirm = 0;
        let result = match confirm {
            1 => match self.fx_trash_chosen() {
                Some(item) => disk(|| storage::trash_delete(item.id)).map(|()| 1),
                None => return,
            },
            2 => disk(storage::trash_empty),
            _ => return,
        };
        match result {
            Ok(_) => {
                self.refresh_files();
                self.fx_trash_status = if confirm == 2 {
                    "The trash is empty. Everything in it is gone for good."
                } else {
                    "Deleted for good, clusters freed and flushed."
                };
            }
            Err(why) => {
                self.fx_trash_status = why;
                serial::write(b"files: trash permanent refused: ");
                serial::write(why.as_bytes());
                serial::write(b"\n");
            }
        }
    }

    fn fx_trash_move(&mut self, delta: i32) {
        if self.fx_trash_count == 0 {
            return;
        }
        self.fx_trash_at = (self.fx_trash_at as i32 + delta)
            .clamp(0, self.fx_trash_count as i32 - 1) as usize;
        let visible = trash_visible(self.windows[FILES]);
        if self.fx_trash_at < self.fx_trash_scroll {
            self.fx_trash_scroll = self.fx_trash_at;
        } else if self.fx_trash_at >= self.fx_trash_scroll + visible {
            self.fx_trash_scroll = self.fx_trash_at + 1 - visible;
        }
    }

    fn fx_trash_key(&mut self, key: u8) {
        if self.fx_trash_confirm != 0 {
            // The question owns the keyboard, like Shift+Delete's.
            match key {
                10 => self.fx_trash_confirmed(),
                27 => {
                    self.fx_trash_confirm = 0;
                    self.fx_trash_status = "Cancelled; everything is still in the trash.";
                    serial::write(b"files: trash permanent cancelled, nothing deleted\n");
                }
                _ => {}
            }
            return;
        }
        let visible = trash_visible(self.windows[FILES]) as i32;
        match key {
            27 => self.fx_trash_open = false,
            0x81 => self.fx_trash_move(-1),
            0x82 => self.fx_trash_move(1),
            KEY_PAGE_UP => self.fx_trash_move(-visible),
            KEY_PAGE_DOWN => self.fx_trash_move(visible),
            0x85 => self.fx_trash_move(i32::MIN / 2),
            0x86 => self.fx_trash_move(i32::MAX / 2),
            10 => self.fx_trash_restore(),
            127 | KEY_SHIFT_DELETE if self.fx_trash_count > 0 => self.fx_trash_confirm = 1,
            _ => {}
        }
    }

    fn fx_trash_click(&mut self, x: i32, y: i32) {
        let w = self.windows[FILES];
        let (px, py, pw, ph) = trash_rect(w);
        if self.fx_trash_confirm != 0 {
            if inside(x, y, px + pw - 268, py + ph - 116, 148, 38) {
                self.fx_trash_confirmed();
            } else if inside(x, y, px + pw - 108, py + ph - 116, 84, 38) {
                self.fx_trash_confirm = 0;
                self.fx_trash_status = "Cancelled; everything is still in the trash.";
                serial::write(b"files: trash permanent cancelled, nothing deleted\n");
            }
            return;
        }
        if !inside(x, y, px, py, pw, ph) {
            self.fx_trash_open = false;
            return;
        }
        let visible = trash_visible(w);
        if scrollbar_click(
            x,
            y,
            px + pw - 34,
            py + 88,
            visible as i32 * TRASH_ROW,
            self.fx_trash_count,
            visible,
            &mut self.fx_trash_scroll,
        ) {
            return;
        }
        let top = py + 88;
        if y >= top && y < top + visible as i32 * TRASH_ROW && x < px + pw - 40 {
            let first = self
                .fx_trash_scroll
                .min(max_scroll(self.fx_trash_count, visible));
            let row = first + ((y - top) / TRASH_ROW) as usize;
            if row < self.fx_trash_count {
                self.fx_trash_at = row;
                self.fx_trash_status = "";
                let item = self.fx_trash[row];
                serial::write(b"files: trash selected ");
                serial::write(&item.original[..item.original_len]);
                serial::write(b"\n");
            }
            return;
        }
        for i in 0..4 {
            let (bx, by, bw, bh) = trash_action_rect(w, i);
            if !inside(x, y, bx, by, bw, bh) {
                continue;
            }
            match i {
                0 if self.fx_trash_count > 0 => self.fx_trash_restore(),
                1 if self.fx_trash_count > 0 => self.fx_trash_confirm = 1,
                2 if self.fx_trash_count > 0 => self.fx_trash_confirm = 2,
                3 => self.fx_trash_open = false,
                _ => {}
            }
            return;
        }
    }

    /// The orange one, and only ever a confirm: restore, and the
    /// yes under a permanent question.
    fn confirm_button(&self, c: &Canvas, x: i32, y: i32, w: i32, en: &str, ar: &str) {
        c.rounded_rect(x + 1, y + 4, w, 38, 13, Color::hex(0x02061a), 80);
        c.rounded_rect(x, y, w, 38, 13, CONFIRM, 255);
        c.rect_alpha(x + 13, y + 1, (w - 26).max(0), 1, WHITE, 130);
        let tw = label_width(self.arabic, Style::UiBold, en, ar);
        label(
            c,
            self.arabic,
            Style::UiBold,
            x + (w - tw) / 2,
            y + 9,
            en,
            ar,
            Color::hex(0x2a1200),
        );
    }

    fn draw_trash(&self, c: &Canvas, w: Window) {
        let (x, y, pw, ph) = trash_rect(w);
        c.rounded_rect(w.x + 8, w.y + 50, w.w - 16, w.h - 58, 20, Color::hex(0x02061a), 150);
        glass_panel(c, x, y, pw, ph, 20, 252, true);
        trash_icon(c, x + 24, y + 18, CYAN);
        label(c, self.arabic, Style::Title, x + 66, y + 16, "Trash", "السلة", WHITE);
        let mut count = Buf::new();
        count.n(self.fx_trash_count as u64);
        if self.arabic {
            label(
                c, true, Style::Small, x + 66, y + 52, "",
                "الملفات والمجلدات هون ما راحت: بترجع لمكانها الأصلي، أو بتنحذف نهائياً بس بعد سؤال.",
                MUTED,
            );
        } else {
            let mut line = Buf::new();
            line.s(count.as_str())
                .s(" items, still whole. Restore puts one back where it lived.");
            draw_text(c, Style::Small, x + 66, y + 52, line.as_str(), MUTED, false);
        }
        c.rect_alpha(x + 20, y + 78, pw - 40, 1, WHITE, 30);
        let visible = trash_visible(w);
        if self.fx_trash_count == 0 && self.fx_trash_status.is_empty() {
            label(
                c, self.arabic, Style::Ui, x + 28, y + 120,
                "The trash is empty.", "السلة فاضية.", MUTED,
            );
            label(
                c, self.arabic, Style::Small, x + 28, y + 152,
                "Delete in Files moves a file or folder here. Shift+Delete still deletes for good.",
                "الحذف بالملفات بينقل الملف أو المجلد لهون. وShift+Delete بيضل حذفاً نهائياً.",
                MUTED,
            );
        }
        let first = self.fx_trash_scroll.min(max_scroll(self.fx_trash_count, visible));
        for (row, item) in self.fx_trash[first..(first + visible).min(self.fx_trash_count)]
            .iter()
            .enumerate()
        {
            let ry = y + 88 + row as i32 * TRASH_ROW;
            if first + row == self.fx_trash_at {
                c.rounded_rect(x + 16, ry + 2, pw - 58, TRASH_ROW - 4, 10, ACCENT, 92);
                c.rounded_stroke(x + 16, ry + 2, pw - 58, TRASH_ROW - 4, 10, CYAN, 150);
            }
            let original = &item.original[..item.original_len];
            let name_at = original
                .iter()
                .rposition(|&b| b == b'/' || b == b'\\')
                .map_or(0, |i| i + 1);
            draw_fx_icon(
                c,
                x + 24,
                ry + 8,
                fx_kind(&original[name_at..], item.directory),
                1,
            );
            c.text_bytes(
                &font::UI_BOLD,
                x + 58,
                ry + 5,
                fit_bytes(&original[name_at..], pw - 240),
                WHITE,
            );
            let mut under = Buf::new();
            under.s(core::str::from_utf8(original).unwrap_or("?"));
            if item.directory {
                under.s(" - folder, ").n(item.files as u64).s(" files");
            }
            trash_when(item, &mut under);
            draw_text(c, Style::Small, x + 58, ry + 24, under.as_str(), MUTED, false);
            let mut size = Buf::new();
            trash_size(item.size, &mut size);
            draw_text(
                c,
                Style::Small,
                x + pw - 56 - text_width(Style::Small, size.as_str(), false),
                ry + 13,
                size.as_str(),
                INK,
                false,
            );
        }
        draw_scrollbar(
            c, x + pw - 34, y + 88, visible as i32 * TRASH_ROW,
            self.fx_trash_count, visible, first,
        );
        if self.fx_trash_confirm != 0 {
            c.rounded_rect(x + 16, y + ph - 124, pw - 32, 54, 14, Color::hex(0x102133), 246);
            c.rounded_stroke(x + 16, y + ph - 124, pw - 32, 54, 14, WARN, 170);
            let mut line = Buf::new();
            if self.fx_trash_confirm == 2 {
                line.s("Empty the trash? All ")
                    .n(self.fx_trash_count as u64)
                    .s(" items gone for good.");
            } else if let Some(item) = self.fx_trash_chosen() {
                line.s("Delete ")
                    .s(core::str::from_utf8(&item.original[..item.original_len]).unwrap_or("?"))
                    .s(if item.directory {
                        " and everything inside it for good? No undo."
                    } else {
                        " for good? No undo."
                    });
            }
            draw_text(c, Style::UiBold, x + 32, y + ph - 107, line.as_str(), WHITE, false);
            self.confirm_button(c, x + pw - 268, y + ph - 116, 148, "Delete for good", "حذف نهائي");
            self.chip(c, x + pw - 108, y + ph - 116, 84, "Cancel", "إلغاء", false);
        } else if !self.fx_trash_status.is_empty() {
            draw_text(c, Style::Small, x + 24, y + ph - 104, self.fx_trash_status, INK, false);
        } else if self.fx_trash_count > 0 {
            label(
                c, self.arabic, Style::Small, x + 24, y + ph - 104,
                "Enter restores. Permanent deletion always asks first.",
                "Enter بيسترجع. والحذف النهائي بيسأل دايماً قبل.",
                MUTED,
            );
        }
        if self.fx_trash_count > 0 {
            let (bx, by, bw, _) = trash_action_rect(w, 0);
            self.confirm_button(c, bx, by, bw, "Restore", "استرجاع");
            let (bx, by, bw, _) = trash_action_rect(w, 1);
            self.chip(c, bx, by, bw, "Delete for good", "حذف نهائي", false);
            let (bx, by, bw, _) = trash_action_rect(w, 2);
            self.chip(c, bx, by, bw, "Empty trash", "إفراغ السلة", false);
        }
        let (bx, by, bw, _) = trash_action_rect(w, 3);
        self.chip(c, bx, by, bw, "Close", "إغلاق", false);
    }
}

const TRASH_ROW: i32 = 40;

fn trash_button_rect(w: Window) -> (i32, i32, i32, i32) {
    (w.x + w.w - 132, w.y + 93, 116, 38)
}

fn trash_rect(w: Window) -> (i32, i32, i32, i32) {
    let pw = (w.w - 120).clamp(420, 760);
    let ph = (w.h - 140).clamp(320, 500);
    (w.x + (w.w - pw) / 2, w.y + 72, pw, ph)
}

fn trash_visible(w: Window) -> usize {
    let (_, _, _, ph) = trash_rect(w);
    (((ph - 222) / TRASH_ROW).max(3) as usize).min(storage::MAX_TRASH)
}

/// Restore, Delete for good, Empty, then Close against the edge.
fn trash_action_rect(w: Window, i: usize) -> (i32, i32, i32, i32) {
    let (x, y, pw, ph) = trash_rect(w);
    const PLACES: [(i32, i32); 3] = [(24, 150), (186, 180), (378, 150)];
    if i == 3 {
        return (x + pw - 134, y + ph - 62, 110, 38);
    }
    let (at, bw) = PLACES[i];
    (x + at, y + ph - 62, bw, 38)
}

/// A bin of our own drawing: lid, handle and three quiet lines.
fn trash_icon(c: &Canvas, x: i32, y: i32, ink: Color) {
    c.rounded_rect(x + 8, y, 14, 4, 2, ink, 255);
    c.rounded_rect(x, y + 6, 30, 4, 2, ink, 255);
    c.rounded_stroke(x + 3, y + 12, 24, 26, 5, ink, 230);
    for at in [10, 15, 20] {
        c.rect_alpha(x + at, y + 18, 2, 14, ink, 190);
    }
}

fn trash_size(bytes: u64, out: &mut Buf) {
    if bytes >= 1024 * 1024 {
        out.n(bytes / (1024 * 1024))
            .s(".")
            .n((bytes % (1024 * 1024)) * 10 / (1024 * 1024))
            .s(" MiB");
    } else if bytes >= 1024 {
        out.n(bytes / 1024).s(" KiB");
    } else {
        out.n(bytes).s(" B");
    }
}

/// ` - 2026-12-16 17:30` from the record's FAT words, or nothing
/// when the disk stored no real date: no invented day.
fn trash_when(item: &storage::TrashItem, out: &mut Buf) {
    let (date, time) = (item.trashed_date, item.trashed_time);
    let (month, day) = ((date >> 5) & 15, date & 31);
    let (hour, minute) = (time >> 11, (time >> 5) & 63);
    if date == 0 || !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return;
    }
    let two = |out: &mut Buf, n: u16| {
        if n < 10 {
            out.s("0");
        }
        out.n(n as u64);
    };
    out.s(" - ").n(1980 + (date >> 9) as u64).s("-");
    two(out, month);
    out.s("-");
    two(out, day);
    out.s(" ");
    two(out, hour);
    out.s(":");
    two(out, minute);
}

impl Desktop {
    /// The Terminal's door to the same trash, nothing wider:
    /// `trash` lists, `trash <file>` moves one file in,
    /// `trash restore <n>` gives it back, and permanent deletion
    /// needs the word `confirm` typed, like the Store and Backup.
    pub(super) fn trash_command(&mut self, arg: &[u8]) {
        let number = |bytes: &[u8]| -> Option<u32> {
            if bytes.is_empty() || bytes.len() > 7 || !bytes.iter().all(u8::is_ascii_digit) {
                return None;
            }
            bytes.iter().fold(Some(0u32), |n, &b| {
                n?.checked_mul(10)?.checked_add((b - b'0') as u32)
            })
        };
        let mut words = arg.split(|&b| b == b' ').filter(|w| !w.is_empty());
        let first = words.next().unwrap_or(b"");
        let second = words.next().unwrap_or(b"");
        let third = words.next().unwrap_or(b"");
        if arg.is_empty() || (first.eq_ignore_ascii_case(b"list") && second.is_empty()) {
            let mut items = [storage::NO_TRASH_ITEM; storage::MAX_TRASH];
            match disk(|| storage::trash_list(&mut items)) {
                Ok(0) => self.push_line(b"trash: empty"),
                Ok(count) => {
                    for item in &items[..count] {
                        let mut line = Buf::new();
                        line.n(item.id as u64)
                            .s("  ")
                            .s(core::str::from_utf8(&item.original[..item.original_len]).unwrap_or("?"))
                            .s("   ")
                            .n(item.size)
                            .s(if item.directory { " B  folder" } else { " B" });
                        self.push_line(line.as_str().as_bytes());
                    }
                    serial::write(b"terminal: trash listed items=");
                    serial::num(count as u64);
                    serial::write(b"\n");
                }
                Err(why) => self.push_line(why.as_bytes()),
            }
        } else if first.eq_ignore_ascii_case(b"restore") {
            match number(second) {
                Some(id) if third.is_empty() => match disk(|| storage::trash_restore(id)) {
                    Ok(()) => {
                        self.push_line(b"restored to its original place");
                        self.refresh_files();
                    }
                    Err(why) => self.push_line(why.as_bytes()),
                },
                _ => self.push_line(b"trash restore <number>   (numbers come from 'trash')"),
            }
        } else if first.eq_ignore_ascii_case(b"delete") {
            match number(second) {
                Some(id) if third.eq_ignore_ascii_case(b"confirm") => {
                    match disk(|| storage::trash_delete(id)) {
                        Ok(()) => {
                            self.push_line(b"deleted for good");
                            self.refresh_files();
                        }
                        Err(why) => self.push_line(why.as_bytes()),
                    }
                }
                Some(_) => self.push_line(b"permanent: type 'trash delete <number> confirm'"),
                None => self.push_line(b"trash delete <number> confirm"),
            }
        } else if first.eq_ignore_ascii_case(b"empty") {
            if second.eq_ignore_ascii_case(b"confirm") && third.is_empty() {
                match disk(storage::trash_empty) {
                    Ok(count) => {
                        let mut line = Buf::new();
                        line.s("trash emptied, ").n(count as u64).s(" items gone for good");
                        self.push_line(line.as_str().as_bytes());
                        self.refresh_files();
                    }
                    Err(why) => self.push_line(why.as_bytes()),
                }
            } else {
                self.push_line(b"permanent: type 'trash empty confirm'");
            }
        } else if second.is_empty() {
            match disk(|| storage::trash_file(first)) {
                Ok(()) => {
                    self.push_line(b"moved to the trash, nothing copied");
                    self.refresh_files();
                }
                Err(why) => self.push_line(why.as_bytes()),
            }
        } else {
            self.push_line(b"trash [list|<file>|restore <n>|delete <n> confirm|empty confirm]");
        }
    }
}
