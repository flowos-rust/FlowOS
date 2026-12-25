//! Flow Shield: a bounded, report-only file check for FLOWDATA.
//!
//! The scope is deliberately small and is said out loud in every
//! report, because calling this an antivirus without the limits
//! would be a lie.  There is exactly one signature -- the harmless,
//! standard 68-byte EICAR antivirus test string, kept here only as
//! its SHA-256 so the kernel itself never contains the string --
//! plus three structural warnings: an `.EXE` that Flow's own PE
//! header/section validation refuses, an `MZ` executable header in
//! a file that is not an `.EXE`/`.EFI`, and a document-like double
//! extension in front of `.EXE` (`photo.jpg.exe`).  A warning means
//! "suspicious, look at it", never "this is a virus": a 32-bit or
//! TLS-using EXE is refused by Flow's loader for reasons that have
//! nothing to do with malware, and the report names that reason.
//!
//! There is no virus database, no updates, no real-time protection,
//! no scanning of memory, downloads or the ESP, and nothing is
//! deleted or quarantined.  "Clean" in a report means only that
//! these checks found nothing in the bytes actually read.
//! PE imports and relocations are not checked here either; that is
//! the loader's job at run time, and a file passing the header
//! checks is not thereby safe or even runnable.
//!
//! Every bound is fixed and announced rather than silently applied:
//! at most [`MAX_FILES`] files attempted, [`MAX_FOLDERS`] folders
//! including the root, [`MAX_DEPTH`] folder levels below the root,
//! 128 entries per folder (storage's listing cap), paths of at
//! most [`MAX_PATH`] bytes, and files of at most [`MAX_FILE`] bytes
//! read whole.  Anything past a bound, and any file that cannot be
//! read whole, is named as skipped with its reason.  The account
//! verifier is hidden by storage, so it is never scanned, and the
//! full report says so.  The caller holds the desktop's disk lock
//! (interrupts off, one polling command at a time) for the whole
//! scan, exactly as the installer does, which is also what makes
//! the one static file buffer below safe: the Terminal command is
//! the only caller and nothing can interleave with it.

use crate::*;

/// Files attempted in one full scan; later files are named skipped.
pub const MAX_FILES: usize = 128;
/// Folders in one full scan, the root included.
pub const MAX_FOLDERS: usize = 32;
/// Folder levels below the root whose files are checked.
pub const MAX_DEPTH: usize = 4;
/// Longest path built while walking; longer ones are named skipped.
pub const MAX_PATH: usize = 192;
/// Largest file read whole and checked: the same 64 KiB the PE
/// loader and the guarded writer already use.  Bigger files are
/// named skipped with their size, never partly checked and called
/// clean.
pub const MAX_FILE: usize = 64 * 1024;
/// Storage's listing cap (`storage::list_dir` fills at most this
/// many entries), named here so the report can state it.
const ENTRIES_PER_FOLDER: usize = storage::MAX_LISTED;

/// SHA-256 of the standard 68-byte EICAR test string.  Only the
/// hash lives in the kernel.  Candidates are found by the plain
/// word inside the string, 28 bytes in, and a candidate counts
/// only when all 68 bytes hash to this, so a file merely mentioning
/// EICAR is not flagged and the exact string is found wherever in
/// the file it sits.
const EICAR_SHA256: [u8; 32] = [
    0x27, 0x5a, 0x02, 0x1b, 0xbf, 0xb6, 0x48, 0x9e, 0x54, 0xd4, 0x71, 0x89, 0x9f, 0x7d, 0xb9, 0xd1,
    0x66, 0x3f, 0xc6, 0x95, 0xec, 0x2f, 0xe2, 0xa2, 0xc4, 0x53, 0x8a, 0xab, 0xf6, 0x51, 0xfd, 0x0f,
];
const EICAR_LEN: usize = 68;
const EICAR_WORD: &[u8] = b"EICAR-STANDARD";
const EICAR_WORD_AT: usize = 28;

fn contains_eicar(bytes: &[u8]) -> bool {
    bytes.len() >= EICAR_LEN
        && bytes.windows(EICAR_WORD.len()).enumerate().any(|(at, w)| {
            w == EICAR_WORD
                && at >= EICAR_WORD_AT
                && bytes
                    .get(at - EICAR_WORD_AT..at - EICAR_WORD_AT + EICAR_LEN)
                    .is_some_and(|candidate| account::sha256(candidate) == EICAR_SHA256)
        })
}

/// One report line.  Wider than the Terminal on purpose: the
/// Terminal wraps, and the serial log keeps the whole path and
/// reason.  Path bytes that are not printable ASCII become `?`,
/// the same honesty the Terminal applies to file text.
struct Line {
    bytes: [u8; 384],
    len: usize,
}

impl Line {
    fn new() -> Self {
        Line {
            bytes: [0; 384],
            len: 0,
        }
    }
    fn s(&mut self, text: &str) -> &mut Self {
        self.b(text.as_bytes())
    }
    fn b(&mut self, bytes: &[u8]) -> &mut Self {
        for &byte in bytes {
            if self.len < self.bytes.len() {
                self.bytes[self.len] = if (0x20..0x7f).contains(&byte) {
                    byte
                } else {
                    b'?'
                };
                self.len += 1;
            }
        }
        self
    }
    fn n(&mut self, mut value: u64) -> &mut Self {
        if value == 0 {
            return self.s("0");
        }
        let mut digits = [0u8; 20];
        let mut count = 0;
        while value > 0 {
            digits[count] = b'0' + (value % 10) as u8;
            count += 1;
            value /= 10;
        }
        while count > 0 {
            count -= 1;
            self.b(&digits[count..count + 1]);
        }
        self
    }
    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

#[derive(Default)]
struct Report {
    /// Files read whole and checked.
    scanned: usize,
    /// Scanned files these checks found nothing in.
    clean: usize,
    /// Scanned files with at least one finding.
    flagged: usize,
    /// Files holding the exact EICAR test string.
    eicar: usize,
    /// Structural warnings, counted as findings, not files.
    warnings: usize,
    /// Named skips: past a limit, too big, or not read whole.
    skipped: usize,
    /// Folders actually listed, the root included.
    folders: usize,
}

type Emit<'a> = &'a mut dyn FnMut(&[u8]);

fn skip(report: &mut Report, emit: Emit, path: &[u8], why: &str) {
    report.skipped += 1;
    let mut line = Line::new();
    line.s("SKIP ").b(path).s(": ").s(why);
    emit(line.as_bytes());
}

fn file_name(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|&b| b == b'/' || b == b'\\') {
        Some(at) => &path[at + 1..],
        None => path,
    }
}

fn ends_with(name: &[u8], suffix: &[u8]) -> bool {
    name.len() > suffix.len() && name[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// A document-like extension hiding in front of `.EXE`, the oldest
/// disguise there is.  Only long names can carry one; plain 8.3
/// names have a single dot by construction.
fn double_extension(name: &[u8]) -> bool {
    const DOCUMENTS: &[&[u8]] = &[
        b".TXT", b".JPG", b".JPEG", b".PNG", b".GIF", b".PDF", b".DOC", b".DOCX", b".WAV", b".MP3",
        b".ZIP",
    ];
    ends_with(name, b".EXE")
        && DOCUMENTS
            .iter()
            .any(|ext| ends_with(&name[..name.len() - 4], ext))
}

/// Check one listed file.  `size` is what the directory said; a
/// file counts as scanned only when that many bytes really came
/// off the disk.
fn check_file(path: &[u8], size: u32, report: &mut Report, emit: Emit) {
    if size as usize > MAX_FILE {
        report.skipped += 1;
        let mut line = Line::new();
        line.s("SKIP ")
            .b(path)
            .s(": ")
            .n(size as u64)
            .s(" bytes, over the 65536-byte file limit; not checked");
        emit(line.as_bytes());
        return;
    }
    // One buffer for the one caller, under the disk lock (see the
    // module note); 64 KiB has no business on the desktop stack.
    static mut BUFFER: [u8; MAX_FILE] = [0; MAX_FILE];
    let buffer = unsafe { &mut *ptr::addr_of_mut!(BUFFER) };
    let read = storage::read_file(path, buffer);
    if read != Some(size as usize) {
        return skip(
            report,
            emit,
            path,
            "could not be read whole from the disk; not checked",
        );
    }
    let bytes = &buffer[..size as usize];
    report.scanned += 1;
    let mut findings = 0;

    if contains_eicar(bytes) {
        report.eicar += 1;
        findings += 1;
        let mut line = Line::new();
        line.s("EICAR ")
            .b(path)
            .s(": harmless standard antivirus test string (SHA-256 match)");
        emit(line.as_bytes());
    }

    let name = file_name(path);
    if double_extension(name) {
        report.warnings += 1;
        findings += 1;
        let mut line = Line::new();
        line.s("WARN ")
            .b(path)
            .s(": document-like double extension in front of .EXE");
        emit(line.as_bytes());
    }

    if ends_with(name, b".EXE") {
        if let Err(why) = pe::validate_headers(bytes) {
            report.warnings += 1;
            findings += 1;
            let mut line = Line::new();
            line.s("WARN ")
                .b(path)
                .s(": EXE refused by Flow PE header/section checks: ")
                .s(why);
            emit(line.as_bytes());
        }
    } else if ends_with(name, b".DLL") {
        if let Err(why) = pe::validate_dll_headers(bytes) {
            report.warnings += 1;
            findings += 1;
            let mut line = Line::new();
            line.s("WARN ")
                .b(path)
                .s(": DLL refused by Flow PE header/section checks: ")
                .s(why);
            emit(line.as_bytes());
        }
    } else if !ends_with(name, b".EFI") && bytes.starts_with(b"MZ") {
        report.warnings += 1;
        findings += 1;
        let mut line = Line::new();
        line.s("WARN ").b(path);
        match pe::validate_headers(bytes) {
            Ok(()) => line.s(": PE executable headers in a non-EXE file (disguised executable?)"),
            Err(why) => line
                .s(": MZ header in a non-EXE file; PE checks refuse it: ")
                .s(why),
        };
        emit(line.as_bytes());
    }

    if findings == 0 {
        report.clean += 1;
    } else {
        report.flagged += 1;
    }
}

#[derive(Clone, Copy)]
struct Folder {
    path: [u8; MAX_PATH],
    len: usize,
    depth: usize,
}

const NO_FOLDER: Folder = Folder {
    path: [0; MAX_PATH],
    len: 0,
    depth: 0,
};

fn scan_all(report: &mut Report, emit: Emit) {
    // Breadth first with a fixed queue, so the folder limit is a
    // real bound on the walk and not on the stack.  The root is
    // folder one, at depth 0.
    let mut queue = [NO_FOLDER; MAX_FOLDERS];
    let (mut head, mut tail) = (0, 1);
    let mut attempted = 0;
    while head < tail {
        let folder = queue[head];
        head += 1;
        report.folders += 1;
        let parent = &folder.path[..folder.len];
        let mut entries = [storage::NO_FILE; ENTRIES_PER_FOLDER];
        let (count, truncated) = storage::list_dir_limited(parent, &mut entries);
        if truncated {
            // Storage saw a real entry past its cap; exactly full
            // is not flagged, and the hidden verifier cannot mask it.
            skip(
                report,
                emit,
                if parent.is_empty() { b"/" } else { parent },
                "past the 128-entry listing limit; later entries were not seen",
            );
        }
        for entry in &entries[..count] {
            let name = &entry.name[..entry.name_len];
            let joined = folder.len + usize::from(folder.len > 0) + name.len();
            if joined > MAX_PATH {
                let mut shown = Line::new();
                if folder.len > 0 {
                    shown.b(parent).s("/");
                }
                shown.b(name);
                let shown = shown;
                skip(
                    report,
                    emit,
                    shown.as_bytes(),
                    "path over the 192-byte limit; not checked",
                );
                continue;
            }
            let mut path = [0u8; MAX_PATH];
            path[..folder.len].copy_from_slice(parent);
            let mut at = folder.len;
            if at > 0 {
                path[at] = b'/';
                at += 1;
            }
            path[at..at + name.len()].copy_from_slice(name);
            let path = &path[..joined];
            if entry.directory {
                if folder.depth + 1 > MAX_DEPTH {
                    skip(
                        report,
                        emit,
                        path,
                        "folder deeper than the depth-4 limit; not entered",
                    );
                } else if tail == MAX_FOLDERS {
                    skip(report, emit, path, "past the 32-folder limit; not entered");
                } else {
                    let mut next = NO_FOLDER;
                    next.path[..joined].copy_from_slice(path);
                    next.len = joined;
                    next.depth = folder.depth + 1;
                    queue[tail] = next;
                    tail += 1;
                }
            } else if attempted == MAX_FILES {
                skip(report, emit, path, "past the 128-file limit; not checked");
            } else {
                attempted += 1;
                check_file(path, entry.size, report, emit);
            }
        }
    }
    emit(b"FLOWACCT.DAT, if present, is hidden by storage and was not scanned");
}

fn summary(report: &Report, emit: Emit) {
    let mut line = Line::new();
    line.s("Shield: scanned=")
        .n(report.scanned as u64)
        .s(" clean=")
        .n(report.clean as u64)
        .s(" flagged=")
        .n(report.flagged as u64)
        .s(" eicar=")
        .n(report.eicar as u64)
        .s(" warnings=")
        .n(report.warnings as u64)
        .s(" skipped=")
        .n(report.skipped as u64)
        .s(" folders=")
        .n(report.folders as u64);
    emit(line.as_bytes());
    emit(b"report only: nothing deleted or quarantined; clean means only these checks");
}

/// The Terminal's `scan [file]`: no argument walks FLOWDATA within
/// the stated limits, one argument checks that one file.  Every
/// line goes to `emit`, which the desktop sends to both the
/// Terminal and the serial log.
pub fn scan(arg: &[u8], emit: Emit) {
    emit(b"Flow Shield: bounded FLOWDATA file check, report only");
    emit(b"limits: 128 files, 32 folders, depth 4, 128 entries/folder, 65536 B/file");
    emit(b"one EICAR test signature + structure checks; no database, no real-time");
    if !storage::flowdata_mounted() {
        emit(b"scan: no FLOWDATA volume mounted; nothing was scanned");
        return;
    }
    let mut report = Report::default();
    if arg.is_empty() {
        scan_all(&mut report, emit);
    } else {
        match storage::path_info(arg) {
            None => {
                let mut line = Line::new();
                line.s("scan: not found on FLOWDATA: ").b(arg);
                emit(line.as_bytes());
                return;
            }
            Some((true, _)) => {
                let mut line = Line::new();
                line.s("scan: ")
                    .b(arg)
                    .s(" is a folder; 'scan' alone walks FLOWDATA within the limits");
                emit(line.as_bytes());
                return;
            }
            Some((false, size)) => check_file(arg, size, &mut report, emit),
        }
    }
    summary(&report, emit);
}
