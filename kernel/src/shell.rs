//! The Flow shell: a small, original, PowerShell-*style* shell for
//! the Terminal, written from scratch for Flow OS.  It is not
//! PowerShell and does not claim to be: no Microsoft code, no
//! `.ps1` scripts, no functions, loops, modules, classes, regex,
//! .NET objects or script compatibility of any kind.  What it
//! borrows is the shape the author asked for -- `$variables`,
//! Verb-Noun command names, and pipelines that carry records
//! between stages instead of only text.
//!
//! The data model is said plainly because it is smaller than the
//! real thing.  A pipeline carries at most [`MAX_ROWS`] rows of
//! four kinds: a file record read from the disk (`Name`, `Size`,
//! `Type`, `Extension`), a line of text (`Text`, `Length`), an
//! integer (`Value`), and a measurement (`Count`, plus `Sum`,
//! `Average`, `Min` and `Max` when a numeric property was
//! measured).  Those properties are real -- `Where-Object` and
//! `Sort-Object` read the size the FAT32 driver reported, not a
//! number parsed back out of printed text -- but there are no
//! methods, no nested objects and no type system behind them.
//!
//! Variables live in one Terminal session, in memory only, and
//! hold one scalar each: text, a 64-bit integer, a boolean or
//! null.  A pipeline can be assigned only when it produces exactly
//! one text line or number, which is said rather than papered over
//! with a pretend array.  Arithmetic is integer-only and checked:
//! division by zero and overflow are errors, never wraps or
//! panics.  Comparisons are the `-eq` family plus `-like`
//! wildcards (`*` and `?`, case-insensitive); there is no regex,
//! so `-match` does not exist here.
//!
//! Safety is by refusal, not by hope.  The old Terminal commands
//! keep their exact behaviour when typed alone -- this module
//! hands a plain line back untouched, and a lone old command with
//! variables or quotes in it is expanded and handed back as one
//! line, so expansion can never splice in a second statement.
//! But no old command may enter a pipeline or a `;` sequence:
//! `install`, `run`, `scan`, `shutdown`, `lock`, `kill`, `mv`
//! and the rest run alone, with their own confirmations, or not
//! at all.  Reading goes through the same storage doors as the
//! rest of the desktop (the account verifier stays hidden), and
//! `>` / `Out-File` write through the one guarded FLOWDATA
//! writer, protected names included.  Nothing here reads or
//! stores a password; variables are whatever the user types into
//! the Terminal, and they die with the boot.
//!
//! Every bound is fixed and named in its error: [`MAX_VARIABLES`]
//! variables, [`MAX_TEXT`] bytes of text, [`MAX_ROWS`] rows,
//! [`MAX_STAGES`] pipeline stages, [`MAX_STATEMENTS`] statements,
//! and files of at most [`MAX_FILE`] bytes read whole.  The module
//! talks to the disk only through the function table the desktop
//! hands it, which keeps the desktop's disk lock in one place and
//! lets the parser be tested on the host against a fake disk.

use core::cmp::Ordering;

/// Variables one Terminal session may hold.
pub const MAX_VARIABLES: usize = 16;
/// Longest variable name, in bytes.
pub const MAX_NAME: usize = 16;
/// Longest text value, token or pipeline text line, in bytes.
pub const MAX_TEXT: usize = 96;
/// Rows one pipeline may carry.
pub const MAX_ROWS: usize = 48;
/// Stages one pipeline may have.
pub const MAX_STAGES: usize = 6;
/// Statements one typed line may join with `;`.
pub const MAX_STATEMENTS: usize = 4;
/// Arguments one command may take.
pub const MAX_TOKENS: usize = 12;
/// Largest file `Get-Content` reads whole.  Bigger files are an
/// error naming the size, never a silent truncation; the old
/// plain `cat` keeps its own first-512-bytes behaviour.
pub const MAX_FILE: usize = 4096;
/// Parentheses and unary minus may nest this deep, so a typed
/// line cannot walk the kernel stack down.
const MAX_DEPTH: usize = 16;

/// One directory entry, as the desktop copies it out of storage.
#[derive(Clone, Copy)]
pub struct FileEntry {
    pub name: [u8; 128],
    pub name_len: usize,
    pub size: u32,
    pub directory: bool,
}

impl FileEntry {
    pub const EMPTY: Self = FileEntry {
        name: [0; 128],
        name_len: 0,
        size: 0,
        directory: false,
    };
}

/// The disk, as four doors.  The desktop supplies the real ones
/// under its disk lock; the host tests supply a fake.  `list`
/// also says whether the folder held more than the listing cap,
/// so the shell can warn instead of presenting a part as a whole.
pub struct Io {
    pub list: fn(&[u8], &mut [FileEntry; 32]) -> (usize, bool),
    pub info: fn(&[u8]) -> Option<(bool, u32)>,
    pub read: fn(&[u8], &mut [u8]) -> Option<usize>,
    pub write: fn(&[u8], &[u8]) -> core::result::Result<(), &'static str>,
}

/// What the desktop should do with a typed line.
pub enum Outcome {
    /// A plain old command: run it exactly as before.
    NotShell,
    /// One old command after variable and quote expansion.  Still
    /// one line, however the variables expanded.
    Legacy { bytes: [u8; 192], len: usize },
    /// The shell ran it (or refused it, out loud).  `wrote` says a
    /// file changed, so Files can be refreshed.
    Done { wrote: bool },
}

// ---- small buffers and errors -----------------------------------------------

#[derive(Clone, Copy)]
struct Buf<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> Buf<N> {
    fn new() -> Self {
        Buf {
            bytes: [0; N],
            len: 0,
        }
    }
    fn push(&mut self, bytes: &[u8]) -> bool {
        if self.len + bytes.len() > N {
            return false;
        }
        self.bytes[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        true
    }
    fn s(&mut self, text: &str) -> &mut Self {
        self.push(text.as_bytes());
        self
    }
    fn b(&mut self, bytes: &[u8]) -> &mut Self {
        // The console is Latin: anything unprintable is '?', the
        // same honesty the Terminal applies to file text.
        for &byte in bytes {
            self.push(&[if (0x20..0x7f).contains(&byte) {
                byte
            } else {
                b'?'
            }]);
        }
        self
    }
    fn uint(&mut self, mut value: u64) -> &mut Self {
        if value == 0 {
            return self.s("0");
        }
        let mut tmp = [0u8; 20];
        let mut i = 0;
        while value > 0 {
            tmp[i] = b'0' + (value % 10) as u8;
            value /= 10;
            i += 1;
        }
        while i > 0 {
            i -= 1;
            self.push(&tmp[i..i + 1]);
        }
        self
    }
    fn int(&mut self, value: i64) -> &mut Self {
        if value < 0 {
            self.s("-");
        }
        self.uint(value.unsigned_abs())
    }
    fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

/// One refusal, whole: what is wrong and what the bound is.
#[derive(Clone, Copy)]
struct Error {
    buf: Buf<176>,
}

type Result<T> = core::result::Result<T, Error>;

fn err(message: &str) -> Error {
    let mut buf = Buf::new();
    buf.s("shell: ").s(message);
    Error { buf }
}

fn err_with(before: &str, middle: &[u8], after: &str) -> Error {
    let mut buf = Buf::new();
    buf.s("shell: ").s(before).b(middle).s(after);
    Error { buf }
}

// ---- values and the session ---------------------------------------------------

#[derive(Clone, Copy)]
enum Value {
    Text { bytes: [u8; MAX_TEXT], len: usize },
    Int(i64),
    Bool(bool),
    Null,
}

fn text_value(bytes: &[u8]) -> Result<Value> {
    if bytes.len() > MAX_TEXT {
        return Err(err("text is longer than 96 bytes"));
    }
    let mut stored = [0u8; MAX_TEXT];
    stored[..bytes.len()].copy_from_slice(bytes);
    Ok(Value::Text {
        bytes: stored,
        len: bytes.len(),
    })
}

impl Value {
    fn kind(&self) -> &'static str {
        match self {
            Value::Text { .. } => "text",
            Value::Int(_) => "number",
            Value::Bool(_) => "boolean",
            Value::Null => "null",
        }
    }
    /// `null_word` is the difference between printing a value
    /// (`null`, said) and splicing it into text (nothing, as
    /// PowerShell-style expansion expects).
    fn write_to<const N: usize>(&self, out: &mut Buf<N>, null_word: bool) -> bool {
        match self {
            Value::Text { bytes, len } => out.push(&bytes[..*len]),
            Value::Int(n) => {
                let mut tmp = Buf::<24>::new();
                tmp.int(*n);
                out.push(tmp.as_slice())
            }
            Value::Bool(true) => out.push(b"True"),
            Value::Bool(false) => out.push(b"False"),
            Value::Null => !null_word || out.push(b"null"),
        }
    }
}

#[derive(Clone, Copy)]
struct Variable {
    name: [u8; MAX_NAME],
    name_len: usize,
    value: Value,
}

/// One Terminal session's variables.  Memory only; a reboot, and
/// the lock screen never sees them.
pub struct Session {
    variables: [Variable; MAX_VARIABLES],
    count: usize,
}

impl Session {
    pub const fn new() -> Self {
        Session {
            variables: [Variable {
                name: [0; MAX_NAME],
                name_len: 0,
                value: Value::Null,
            }; MAX_VARIABLES],
            count: 0,
        }
    }

    fn lookup(&self, name: &[u8]) -> Option<Value> {
        if name.eq_ignore_ascii_case(b"true") {
            return Some(Value::Bool(true));
        }
        if name.eq_ignore_ascii_case(b"false") {
            return Some(Value::Bool(false));
        }
        if name.eq_ignore_ascii_case(b"null") {
            return Some(Value::Null);
        }
        self.variables[..self.count]
            .iter()
            .find(|v| v.name[..v.name_len].eq_ignore_ascii_case(name))
            .map(|v| v.value)
    }

    fn set(&mut self, name: &[u8], value: Value) -> Result<()> {
        if let Some(v) = self.variables[..self.count]
            .iter_mut()
            .find(|v| v.name[..v.name_len].eq_ignore_ascii_case(name))
        {
            v.value = value;
            return Ok(());
        }
        if self.count == MAX_VARIABLES {
            return Err(err("16 variables already; Remove-Variable frees one"));
        }
        let v = &mut self.variables[self.count];
        v.name = [0; MAX_NAME];
        v.name[..name.len()].copy_from_slice(name);
        v.name_len = name.len();
        v.value = value;
        self.count += 1;
        Ok(())
    }
}

fn reserved(name: &[u8]) -> bool {
    [b"true".as_slice(), b"false", b"null"]
        .iter()
        .any(|r| name.eq_ignore_ascii_case(r))
}

fn undefined(name: &[u8]) -> Error {
    err_with(
        "undefined variable $",
        name,
        " (variables are per boot; set it first)",
    )
}

// ---- rows ---------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    File,
    Text,
    Number,
    Measure,
}

#[derive(Clone, Copy)]
struct Row {
    kind: Kind,
    text: [u8; MAX_TEXT],
    len: usize,
    size: u32,
    directory: bool,
    number: i64,
    count: usize,
    stats: bool,
    sum: i64,
    average: i64,
    min: i64,
    max: i64,
}

const NO_ROW: Row = Row {
    kind: Kind::Text,
    text: [0; MAX_TEXT],
    len: 0,
    size: 0,
    directory: false,
    number: 0,
    count: 0,
    stats: false,
    sum: 0,
    average: 0,
    min: 0,
    max: 0,
};

impl Row {
    fn text(bytes: &[u8]) -> Result<Row> {
        if bytes.len() > MAX_TEXT {
            return Err(err("a text line is longer than 96 bytes"));
        }
        let mut row = NO_ROW;
        row.text[..bytes.len()].copy_from_slice(bytes);
        row.len = bytes.len();
        Ok(row)
    }
    fn number(n: i64) -> Row {
        Row {
            kind: Kind::Number,
            number: n,
            ..NO_ROW
        }
    }
    fn of_value(value: Value) -> Result<Row> {
        match value {
            Value::Int(n) => Ok(Row::number(n)),
            other => {
                let mut buf = Buf::<MAX_TEXT>::new();
                if !other.write_to(&mut buf, true) {
                    return Err(err("text is longer than 96 bytes"));
                }
                Row::text(buf.as_slice())
            }
        }
    }
    fn name(&self) -> &[u8] {
        &self.text[..self.len]
    }
    fn display(&self, out: &mut Buf<160>) {
        match self.kind {
            Kind::File => {
                out.b(self.name());
                while out.len < 26 {
                    out.s(" ");
                }
                if self.directory {
                    out.s("       -  Folder");
                } else {
                    // Right-aligned size, so a listing reads as a
                    // table without pretending to be one.
                    let mut size = Buf::<16>::new();
                    size.uint(self.size as u64);
                    for _ in size.len..8 {
                        out.s(" ");
                    }
                    out.b(size.as_slice()).s("  File");
                }
            }
            Kind::Text => {
                out.b(self.name());
            }
            Kind::Number => {
                out.int(self.number);
            }
            Kind::Measure => {
                out.s("Count ").uint(self.count as u64);
                if self.stats {
                    out.s("  Sum ").int(self.sum);
                    out.s("  Average ").int(self.average);
                    out.s("  Min ").int(self.min);
                    out.s("  Max ").int(self.max);
                }
            }
        }
    }
}

/// One pipeline's rows, passed by reference through every stage:
/// 48 records returned by value from each stage would give the
/// pipeline frame a slot for every arm of its match, on a kernel
/// stack that also holds the desktop.
struct Rows {
    items: [Row; MAX_ROWS],
    len: usize,
}

impl Rows {
    fn new() -> Self {
        Rows {
            items: [NO_ROW; MAX_ROWS],
            len: 0,
        }
    }
    fn push(&mut self, row: Row) -> Result<()> {
        if self.len == MAX_ROWS {
            return Err(err(
                "more than 48 rows; filter or Select-Object -First sooner",
            ));
        }
        self.items[self.len] = row;
        self.len += 1;
        Ok(())
    }
    fn as_slice(&self) -> &[Row] {
        &self.items[..self.len]
    }
}

const PROPERTIES: &[&[u8]] = &[
    b"Name",
    b"Size",
    b"Length",
    b"Type",
    b"Extension",
    b"Text",
    b"Value",
    b"Count",
    b"Sum",
    b"Average",
    b"Min",
    b"Max",
];

fn property(row: &Row, name: &[u8]) -> Result<Value> {
    let is = |p: &[u8]| name.eq_ignore_ascii_case(p);
    if !PROPERTIES.iter().any(|p| is(p)) {
        return Err(err_with(
            "no property ",
            name,
            " (Name Size Type Extension Text Length Value Count Sum Average Min Max)",
        ));
    }
    let missing = |what: &str| {
        let mut buf = Buf::new();
        buf.s("shell: ").b(name).s(" is not a property of ").s(what);
        Error { buf }
    };
    match row.kind {
        Kind::File => {
            if is(b"Name") {
                text_value(row.name())
            } else if is(b"Size") || is(b"Length") {
                Ok(Value::Int(row.size as i64))
            } else if is(b"Type") {
                text_value(if row.directory { b"Folder" } else { b"File" })
            } else if is(b"Extension") {
                // The dot included, as the name on disk spells it;
                // a folder or a dotless name has an empty one.
                let name = row.name();
                match name.iter().rposition(|&c| c == b'.') {
                    Some(at) if at > 0 => text_value(&name[at..]),
                    _ => text_value(b""),
                }
            } else {
                Err(missing("a file record"))
            }
        }
        Kind::Text => {
            if is(b"Text") {
                text_value(row.name())
            } else if is(b"Length") {
                Ok(Value::Int(row.len as i64))
            } else {
                Err(missing("a text line"))
            }
        }
        Kind::Number => {
            if is(b"Value") {
                Ok(Value::Int(row.number))
            } else {
                Err(missing("a number"))
            }
        }
        Kind::Measure => {
            if is(b"Count") {
                Ok(Value::Int(row.count as i64))
            } else if !row.stats {
                Err(err(
                    "that measure has only Count (give Measure-Object a property)",
                ))
            } else if is(b"Sum") {
                Ok(Value::Int(row.sum))
            } else if is(b"Average") {
                Ok(Value::Int(row.average))
            } else if is(b"Min") {
                Ok(Value::Int(row.min))
            } else if is(b"Max") {
                Ok(Value::Int(row.max))
            } else {
                Err(missing("a measure"))
            }
        }
    }
}

/// `$_` with no property: the line or the number itself.  A file
/// record or a measure must name a property, because guessing
/// which field was meant is how shells lie.
fn row_scalar(row: &Row) -> Result<Value> {
    match row.kind {
        Kind::Text => text_value(row.name()),
        Kind::Number => Ok(Value::Int(row.number)),
        Kind::File => Err(err(
            "$_ is a file record here; name a property, like $_.Name",
        )),
        Kind::Measure => Err(err("$_ is a measure here; name a property, like $_.Count")),
    }
}

// ---- comparison -----------------------------------------------------------------

fn lower(byte: u8) -> u8 {
    byte.to_ascii_lowercase()
}

fn compare_text(a: &[u8], b: &[u8]) -> Ordering {
    for i in 0..a.len().min(b.len()) {
        match lower(a[i]).cmp(&lower(b[i])) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    a.len().cmp(&b.len())
}

fn contains_ci(text: &[u8], needle: &[u8]) -> bool {
    needle.is_empty()
        || (needle.len() <= text.len()
            && text
                .windows(needle.len())
                .any(|w| w.eq_ignore_ascii_case(needle)))
}

/// `-like`: `*` for any run, `?` for one byte, case-insensitive.
/// The classic two-pointer walk with one remembered star, so a
/// pattern full of stars cannot blow up the stack or the clock.
fn like(text: &[u8], pattern: &[u8]) -> bool {
    let (mut t, mut p) = (0usize, 0usize);
    let (mut star, mut retry) = (usize::MAX, 0usize);
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == b'?' || lower(pattern[p]) == lower(text[t])) {
            t += 1;
            p += 1;
        } else if p < pattern.len() && pattern[p] == b'*' {
            star = p;
            retry = t;
            p += 1;
        } else if star != usize::MAX {
            retry += 1;
            t = retry;
            p = star + 1;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == b'*' {
        p += 1;
    }
    p == pattern.len()
}

fn type_error(left: &Value, right: &Value, what: &str) -> Error {
    let mut buf = Buf::new();
    buf.s("shell: cannot ")
        .s(what)
        .s(" ")
        .s(left.kind())
        .s(" and ")
        .s(right.kind())
        .s(" (no silent conversion)");
    Error { buf }
}

fn compare_values(left: &Value, right: &Value) -> Result<Ordering> {
    match (left, right) {
        (Value::Int(a), Value::Int(b)) => Ok(a.cmp(b)),
        (Value::Text { bytes: a, len: la }, Value::Text { bytes: b, len: lb }) => {
            Ok(compare_text(&a[..*la], &b[..*lb]))
        }
        (Value::Bool(a), Value::Bool(b)) => Ok(a.cmp(b)),
        (Value::Null, Value::Null) => Ok(Ordering::Equal),
        _ => Err(type_error(left, right, "compare")),
    }
}

const OPERATORS: &[&[u8]] = &[
    b"-notlike",
    b"-like",
    b"-eq",
    b"-ne",
    b"-ge",
    b"-le",
    b"-gt",
    b"-lt",
];

fn apply_comparison(op: &[u8], left: &Value, right: &Value) -> Result<bool> {
    if op.eq_ignore_ascii_case(b"-like") || op.eq_ignore_ascii_case(b"-notlike") {
        let (Value::Text { bytes: a, len: la }, Value::Text { bytes: b, len: lb }) = (left, right)
        else {
            return Err(err("-like needs text on both sides"));
        };
        let matched = like(&a[..*la], &b[..*lb]);
        return Ok(matched == op.eq_ignore_ascii_case(b"-like"));
    }
    // Null compares equal only to null; ordering it is an error
    // through compare_values, as it should be.
    if matches!(left, Value::Null) || matches!(right, Value::Null) {
        let equal = matches!(left, Value::Null) && matches!(right, Value::Null);
        if op.eq_ignore_ascii_case(b"-eq") {
            return Ok(equal);
        }
        if op.eq_ignore_ascii_case(b"-ne") {
            return Ok(!equal);
        }
    }
    let order = compare_values(left, right)?;
    Ok(if op.eq_ignore_ascii_case(b"-eq") {
        order == Ordering::Equal
    } else if op.eq_ignore_ascii_case(b"-ne") {
        order != Ordering::Equal
    } else if op.eq_ignore_ascii_case(b"-gt") {
        order == Ordering::Greater
    } else if op.eq_ignore_ascii_case(b"-ge") {
        order != Ordering::Less
    } else if op.eq_ignore_ascii_case(b"-lt") {
        order == Ordering::Less
    } else {
        order != Ordering::Greater
    })
}

// ---- lexing -----------------------------------------------------------------------

fn trim(text: &[u8]) -> &[u8] {
    text.trim_ascii()
}

/// The first word and the rest.  A word ends at a space or at an
/// operator, so `ls|Count` and `ls | Count` are the same line.
fn first_word(text: &[u8]) -> (&[u8], &[u8]) {
    let text = trim(text);
    let end = text
        .iter()
        .position(|&c| c == b' ' || c == b'|' || c == b';' || c == b'>')
        .unwrap_or(text.len());
    (&text[..end], trim(&text[end..]))
}

/// Split on a top-level byte: outside quotes and outside a
/// `{ script block }`.  An unterminated quote or brace is an
/// error here, once, instead of a surprise in every stage.
fn split_top<'a, const N: usize>(
    text: &'a [u8],
    sep: u8,
    out: &mut [&'a [u8]; N],
    too_many: &str,
) -> Result<usize> {
    let mut count = 0;
    let mut start = 0;
    let mut quote = 0u8;
    let mut braces = 0i32;
    for i in 0..text.len() {
        let c = text[i];
        if quote != 0 {
            if c == quote {
                quote = 0;
            }
        } else if c == b'"' || c == b'\'' {
            quote = c;
        } else if c == b'{' {
            braces += 1;
        } else if c == b'}' {
            braces -= 1;
            if braces < 0 {
                return Err(err("a } with no { before it"));
            }
        } else if c == sep && braces == 0 {
            if count == N {
                return Err(err(too_many));
            }
            out[count] = &text[start..i];
            count += 1;
            start = i + 1;
        }
    }
    if quote != 0 {
        return Err(err(
            "unterminated quote (there are no escapes; use the other quote)",
        ));
    }
    if braces != 0 {
        return Err(err("unclosed { script block"));
    }
    if count == N {
        return Err(err(too_many));
    }
    out[count] = &text[start..];
    Ok(count + 1)
}

/// Where a top-level `>` sits, if any.  `>>` and a second `>` are
/// errors: appending does not exist here and must not look like
/// it might.
fn split_redirect(text: &[u8]) -> Result<(&[u8], Option<&[u8]>)> {
    let mut parts: [&[u8]; 3] = [b"", b"", b""];
    let n = split_top(text, b'>', &mut parts, "one > per statement at most")?;
    match n {
        1 => Ok((text, None)),
        2 => Ok((parts[0], Some(parts[1]))),
        _ if parts[1].is_empty() => Err(err(">> does not exist here; > replaces the file")),
        _ => Err(err("one > per statement at most")),
    }
}

fn name_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

fn name_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// A variable name after a `$`, checked whole.
fn scan_name<'a>(text: &'a [u8], pos: &mut usize) -> Result<&'a [u8]> {
    let start = *pos;
    if start >= text.len() || !name_start(text[start]) {
        return Err(err("a $ must name a variable, like $name"));
    }
    while *pos < text.len() && name_byte(text[*pos]) {
        *pos += 1;
    }
    let name = &text[start..*pos];
    if name.len() > MAX_NAME {
        return Err(err("variable names are 16 bytes at most"));
    }
    Ok(name)
}

/// Expand `$variables` in one unquoted or double-quoted run.
fn expand_run<const N: usize>(text: &[u8], session: &Session, out: &mut Buf<N>) -> Result<()> {
    let mut i = 0;
    while i < text.len() {
        if text[i] != b'$' {
            if !out.push(&text[i..i + 1]) {
                return Err(err("the expanded text is too long"));
            }
            i += 1;
            continue;
        }
        i += 1;
        let name = scan_name(text, &mut i)?;
        if name == b"_" {
            return Err(err("$_ exists only inside a Where-Object { } block"));
        }
        let value = session.lookup(name).ok_or_else(|| undefined(name))?;
        if !value.write_to(out, false) {
            return Err(err("the expanded text is too long"));
        }
    }
    Ok(())
}

/// One quoted string at `pos`: double quotes expand variables,
/// single quotes are literal, and there are no escapes at all.
fn read_quoted<const N: usize>(
    text: &[u8],
    pos: &mut usize,
    session: &Session,
    out: &mut Buf<N>,
) -> Result<()> {
    let quote = text[*pos];
    let rest = &text[*pos + 1..];
    let end = rest
        .iter()
        .position(|&c| c == quote)
        .ok_or_else(|| err("unterminated quote"))?;
    let inside = &rest[..end];
    *pos += end + 2;
    if quote == b'\'' {
        if out.push(inside) {
            Ok(())
        } else {
            Err(err("the expanded text is too long"))
        }
    } else {
        expand_run(inside, session, out)
    }
}

/// A lone old command with variables or quotes: expand, remove
/// the quotes, and hand back one line.  Whatever a variable held
/// stays an argument -- it is never re-read as statements.
fn expand_legacy(text: &[u8], session: &Session) -> Result<Buf<192>> {
    let mut out = Buf::new();
    let mut i = 0;
    while i < text.len() {
        if text[i] == b'"' || text[i] == b'\'' {
            read_quoted(text, &mut i, session, &mut out)?;
        } else {
            let end = text[i..]
                .iter()
                .position(|&c| c == b'"' || c == b'\'')
                .map_or(text.len(), |at| i + at);
            expand_run(&text[i..end], session, &mut out)?;
            i = end;
        }
    }
    Ok(out)
}

#[derive(Clone, Copy)]
struct Token {
    bytes: [u8; MAX_TEXT],
    len: usize,
    script: bool,
    quoted: bool,
    /// Set when the whole token was one `$variable`, so a number
    /// stays a number instead of becoming its spelling.
    scalar: Option<Value>,
}

const NO_TOKEN: Token = Token {
    bytes: [0; MAX_TEXT],
    len: 0,
    script: false,
    quoted: false,
    scalar: None,
};

impl Token {
    fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
    fn is(&self, word: &[u8]) -> bool {
        !self.script && self.as_slice().eq_ignore_ascii_case(word)
    }
    fn value(&self) -> Value {
        if let Some(value) = self.scalar {
            return value;
        }
        if !self.quoted {
            if let Some(n) = parse_int(self.as_slice()) {
                return Value::Int(n);
            }
        }
        text_value(self.as_slice()).unwrap_or(Value::Null)
    }
    fn int(&self, what: &str) -> Result<i64> {
        match self.value() {
            Value::Int(n) => Ok(n),
            _ => {
                let mut buf = Buf::new();
                buf.s("shell: ")
                    .s(what)
                    .s(" needs a whole number, not ")
                    .b(self.as_slice());
                Err(Error { buf })
            }
        }
    }
}

fn parse_int(text: &[u8]) -> Option<i64> {
    let (negative, digits) = match text.first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    if digits.is_empty() || !digits.iter().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut value: i64 = 0;
    for &c in digits {
        value = value.checked_mul(10)?.checked_add((c - b'0') as i64)?;
    }
    if negative {
        value.checked_neg()
    } else {
        Some(value)
    }
}

fn tokenize(text: &[u8], session: &Session) -> Result<([Token; MAX_TOKENS], usize)> {
    let mut tokens = [NO_TOKEN; MAX_TOKENS];
    let mut count = 0;
    let mut i = 0;
    while i < text.len() {
        while i < text.len() && text[i] == b' ' {
            i += 1;
        }
        if i == text.len() {
            break;
        }
        if count == MAX_TOKENS {
            return Err(err("12 arguments at most"));
        }
        let mut token = NO_TOKEN;
        if text[i] == b'{' {
            // One script block, quotes respected, no nesting: a
            // predicate is all Flow evaluates, so a predicate is
            // all the braces may hold.
            let mut quote = 0u8;
            let mut end = None;
            for j in i + 1..text.len() {
                let c = text[j];
                if quote != 0 {
                    if c == quote {
                        quote = 0;
                    }
                } else if c == b'"' || c == b'\'' {
                    quote = c;
                } else if c == b'{' {
                    return Err(err("script blocks do not nest here"));
                } else if c == b'}' {
                    end = Some(j);
                    break;
                }
            }
            let end = end.ok_or_else(|| err("unclosed { script block"))?;
            let inside = trim(&text[i + 1..end]);
            if inside.len() > MAX_TEXT {
                return Err(err("a { } block is 96 bytes at most"));
            }
            token.bytes[..inside.len()].copy_from_slice(inside);
            token.len = inside.len();
            token.script = true;
            i = end + 1;
            if i < text.len() && text[i] != b' ' {
                return Err(err("a space belongs after a { } block"));
            }
        } else {
            let raw_start = i;
            let mut buf = Buf::<MAX_TEXT>::new();
            while i < text.len() && text[i] != b' ' {
                if text[i] == b'"' || text[i] == b'\'' {
                    token.quoted = true;
                    read_quoted(text, &mut i, session, &mut buf)?;
                } else if text[i] == b'{' || text[i] == b'}' {
                    return Err(err("braces belong around a Where-Object predicate only"));
                } else {
                    let end = text[i..]
                        .iter()
                        .position(|&c| {
                            c == b' ' || c == b'"' || c == b'\'' || c == b'{' || c == b'}'
                        })
                        .map_or(text.len(), |at| i + at);
                    expand_run(&text[i..end], session, &mut buf)?;
                    i = end;
                }
            }
            token.bytes[..buf.len].copy_from_slice(buf.as_slice());
            token.len = buf.len;
            let raw = &text[raw_start..i];
            if raw.first() == Some(&b'$') && raw[1..].iter().all(|&c| name_byte(c)) && raw.len() > 1
            {
                token.scalar = session.lookup(&raw[1..]);
            }
        }
        tokens[count] = token;
        count += 1;
    }
    Ok((tokens, count))
}

// ---- expressions ------------------------------------------------------------------

struct Parser<'a> {
    text: &'a [u8],
    pos: usize,
    session: &'a Session,
    current: Option<&'a Row>,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn new(text: &'a [u8], session: &'a Session, current: Option<&'a Row>) -> Self {
        Parser {
            text,
            pos: 0,
            session,
            current,
            depth: 0,
        }
    }
    fn skip(&mut self) {
        while self.pos < self.text.len() && self.text[self.pos] == b' ' {
            self.pos += 1;
        }
    }
    fn peek(&mut self) -> Option<u8> {
        self.skip();
        self.text.get(self.pos).copied()
    }
    /// A `-word` operator, whole: `-gt` matches, `-gthan` does not.
    fn word_op(&mut self, op: &[u8]) -> bool {
        self.skip();
        let rest = &self.text[self.pos..];
        if rest.len() >= op.len()
            && rest[..op.len()].eq_ignore_ascii_case(op)
            && rest.get(op.len()).is_none_or(|&c| !name_byte(c))
        {
            self.pos += op.len();
            true
        } else {
            false
        }
    }
    fn parse(&mut self) -> Result<Value> {
        let value = self.or()?;
        self.skip();
        if self.pos != self.text.len() {
            return Err(err_with(
                "unexpected ",
                &self.text[self.pos..],
                " in the expression",
            ));
        }
        Ok(value)
    }
    fn boolean(&self, value: Value, what: &str) -> Result<bool> {
        match value {
            Value::Bool(b) => Ok(b),
            other => {
                let mut buf = Buf::new();
                buf.s("shell: ")
                    .s(what)
                    .s(" needs a boolean, not ")
                    .s(other.kind());
                Err(Error { buf })
            }
        }
    }
    fn or(&mut self) -> Result<Value> {
        let mut left = self.and()?;
        while self.word_op(b"-or") {
            let right = self.and()?;
            left = Value::Bool(self.boolean(left, "-or")? || self.boolean(right, "-or")?);
        }
        Ok(left)
    }
    fn and(&mut self) -> Result<Value> {
        let mut left = self.comparison()?;
        while self.word_op(b"-and") {
            let right = self.comparison()?;
            left = Value::Bool(self.boolean(left, "-and")? && self.boolean(right, "-and")?);
        }
        Ok(left)
    }
    fn comparison(&mut self) -> Result<Value> {
        let left = self.additive()?;
        for op in OPERATORS {
            if self.word_op(op) {
                let right = self.additive()?;
                return Ok(Value::Bool(apply_comparison(op, &left, &right)?));
            }
        }
        Ok(left)
    }
    fn additive(&mut self) -> Result<Value> {
        let mut left = self.term()?;
        loop {
            self.skip();
            // A '-' before a letter starts a -word operator, not
            // a subtraction.
            let op = match self.text.get(self.pos) {
                Some(b'+') => b'+',
                Some(b'-')
                    if self
                        .text
                        .get(self.pos + 1)
                        .is_none_or(|c| !c.is_ascii_alphabetic()) =>
                {
                    b'-'
                }
                _ => return Ok(left),
            };
            self.pos += 1;
            let right = self.term()?;
            left = if op == b'+' {
                add(left, right)?
            } else {
                arithmetic(left, right, b'-')?
            };
        }
    }
    fn term(&mut self) -> Result<Value> {
        let mut left = self.unary()?;
        loop {
            self.skip();
            let op = match self.text.get(self.pos) {
                Some(&c @ (b'*' | b'/' | b'%')) => c,
                _ => return Ok(left),
            };
            self.pos += 1;
            let right = self.unary()?;
            left = arithmetic(left, right, op)?;
        }
    }
    fn unary(&mut self) -> Result<Value> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(err("the expression nests deeper than 16"));
        }
        let value = self.unary_inner();
        self.depth -= 1;
        value
    }
    fn unary_inner(&mut self) -> Result<Value> {
        if self.word_op(b"-not") {
            let value = self.unary()?;
            return Ok(Value::Bool(!self.boolean(value, "-not")?));
        }
        self.skip();
        if self.text.get(self.pos) == Some(&b'-')
            && self
                .text
                .get(self.pos + 1)
                .is_none_or(|c| !c.is_ascii_alphabetic())
        {
            self.pos += 1;
            return match self.unary()? {
                Value::Int(n) => n
                    .checked_neg()
                    .map(Value::Int)
                    .ok_or_else(|| err("the number overflows 64 bits")),
                other => Err(err_with("cannot negate ", other.kind().as_bytes(), "")),
            };
        }
        self.primary()
    }
    fn primary(&mut self) -> Result<Value> {
        self.skip();
        let Some(c) = self.text.get(self.pos).copied() else {
            return Err(err("the expression ends where a value belongs"));
        };
        match c {
            b'(' => {
                self.pos += 1;
                let value = self.or()?;
                if self.peek() != Some(b')') {
                    return Err(err("a ( with no ) after it"));
                }
                self.pos += 1;
                Ok(value)
            }
            b'"' | b'\'' => {
                let mut buf = Buf::<MAX_TEXT>::new();
                read_quoted(self.text, &mut self.pos, self.session, &mut buf)?;
                text_value(buf.as_slice())
            }
            b'$' => {
                self.pos += 1;
                let name = scan_name(self.text, &mut self.pos)?;
                if name == b"_" {
                    let row = self
                        .current
                        .ok_or_else(|| err("$_ exists only inside a Where-Object { } block"))?;
                    if self.text.get(self.pos) == Some(&b'.') {
                        self.pos += 1;
                        let prop = scan_name(self.text, &mut self.pos)?;
                        property(row, prop)
                    } else {
                        row_scalar(row)
                    }
                } else {
                    let value = self.session.lookup(name).ok_or_else(|| undefined(name))?;
                    if self.text.get(self.pos) == Some(&b'.') {
                        self.pos += 1;
                        let prop = scan_name(self.text, &mut self.pos)?;
                        match (value, prop.eq_ignore_ascii_case(b"Length")) {
                            (Value::Text { len, .. }, true) => Ok(Value::Int(len as i64)),
                            _ => Err(err("a variable has only .Length, and only on text")),
                        }
                    } else {
                        Ok(value)
                    }
                }
            }
            c if c.is_ascii_digit() => {
                let start = self.pos;
                while self.pos < self.text.len() && self.text[self.pos].is_ascii_digit() {
                    self.pos += 1;
                }
                if self.text.get(self.pos) == Some(&b'.') {
                    return Err(err("whole numbers only; there are no fractions here"));
                }
                parse_int(&self.text[start..self.pos])
                    .map(Value::Int)
                    .ok_or_else(|| err("the number overflows 64 bits"))
            }
            _ => Err(err(
                "expected a value (quote text, $ for a variable, digits for a number)",
            )),
        }
    }
}

fn add(left: Value, right: Value) -> Result<Value> {
    if let Value::Text { .. } = left {
        let mut buf = Buf::<MAX_TEXT>::new();
        if !left.write_to(&mut buf, false) || !right.write_to(&mut buf, false) {
            return Err(err("the joined text is longer than 96 bytes"));
        }
        return text_value(buf.as_slice());
    }
    arithmetic(left, right, b'+')
}

fn arithmetic(left: Value, right: Value, op: u8) -> Result<Value> {
    let (Value::Int(a), Value::Int(b)) = (left, right) else {
        return Err(type_error(&left, &right, "do arithmetic on"));
    };
    if (op == b'/' || op == b'%') && b == 0 {
        return Err(err("division by zero"));
    }
    let value = match op {
        b'+' => a.checked_add(b),
        b'-' => a.checked_sub(b),
        b'*' => a.checked_mul(b),
        b'/' => a.checked_div(b),
        _ => a.checked_rem(b),
    };
    value
        .map(Value::Int)
        .ok_or_else(|| err("the number overflows 64 bits"))
}

#[inline(never)]
fn evaluate(text: &[u8], session: &Session, current: Option<&Row>) -> Result<Value> {
    Parser::new(text, session, current).parse()
}

// ---- commands -----------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Cmd {
    ChildItem,
    Content,
    WriteOutput,
    Echo,
    GetVariable,
    RemoveVariable,
    Help,
    Where,
    Sort,
    Select,
    Measure,
    Grep,
    Count,
    OutFile,
    Legacy,
    Unknown,
}

/// Every old Terminal command, so a refusal can name it as one
/// that runs alone instead of pretending it does not exist.
const LEGACY: &[&[u8]] = &[
    b"help",
    b"clear",
    b"mkdir",
    b"cp",
    b"mv",
    b"rename",
    b"date",
    b"time",
    b"ticks",
    b"about",
    b"disks",
    b"nvme",
    b"install",
    b"usb",
    b"net",
    b"ip",
    b"ping",
    b"dns",
    b"http",
    b"tls",
    b"certcheck",
    b"get",
    b"hello",
    b"hello.exe",
    b"filetest",
    b"filetest.exe",
    b"run",
    b"power",
    b"acpi",
    b"sound",
    b"audio",
    b"beep",
    b"play",
    b"shutdown",
    b"poweroff",
    b"reboot",
    b"restart",
    b"lock",
    b"scan",
    b"tasks",
    b"ps",
    b"taskmgr",
    b"kill",
    b"end",
    b"notify",
    b"notifications",
    b"photos",
    b"music",
    b"calendar",
    b"store",
    b"backup",
    b"lang",
    b"kbd",
    b"keyboard",
    b"yes",
    b"cancel",
    b"no",
];

fn classify(word: &[u8], rest: &[u8]) -> Cmd {
    let is = |names: &[&[u8]]| names.iter().any(|n| word.eq_ignore_ascii_case(n));
    if is(&[b"Get-ChildItem", b"gci", b"dir", b"ls"]) {
        Cmd::ChildItem
    } else if is(&[b"Get-Content", b"gc", b"cat"]) {
        Cmd::Content
    } else if is(&[b"Write-Output", b"write"]) {
        Cmd::WriteOutput
    } else if is(&[b"echo"]) {
        Cmd::Echo
    } else if is(&[b"Get-Variable", b"vars"]) {
        Cmd::GetVariable
    } else if is(&[b"Remove-Variable"]) {
        Cmd::RemoveVariable
    } else if is(&[b"Get-Help"]) || (is(&[b"help"]) && rest.eq_ignore_ascii_case(b"shell")) {
        Cmd::Help
    } else if is(&[b"Where-Object", b"where"]) {
        Cmd::Where
    } else if is(&[b"Sort-Object", b"sort"]) {
        Cmd::Sort
    } else if is(&[b"Select-Object", b"select"]) {
        Cmd::Select
    } else if is(&[b"Measure-Object", b"measure"]) {
        Cmd::Measure
    } else if is(&[b"grep", b"Select-String"]) {
        Cmd::Grep
    } else if is(&[b"Count"]) {
        Cmd::Count
    } else if is(&[b"Out-File"]) {
        Cmd::OutFile
    } else if is(LEGACY) {
        Cmd::Legacy
    } else {
        Cmd::Unknown
    }
}

impl Cmd {
    fn source(self) -> bool {
        matches!(
            self,
            Cmd::ChildItem
                | Cmd::Content
                | Cmd::WriteOutput
                | Cmd::Echo
                | Cmd::GetVariable
                | Cmd::Help
        )
    }
}

/// An expression, not a command: `$x`, a number, a quote, a
/// parenthesis, a signed number, `-not`.
fn expression_start(text: &[u8]) -> bool {
    let text = trim(text);
    match text.first() {
        Some(b'$' | b'"' | b'\'' | b'(') => true,
        Some(c) if c.is_ascii_digit() => true,
        Some(b'-') => {
            text.get(1)
                .is_some_and(|&c| c.is_ascii_digit() || c == b'$' || c == b'(')
                || text[..4.min(text.len())].eq_ignore_ascii_case(b"-not")
        }
        _ => false,
    }
}

/// Whether the shell should even look at a line.  A plain old
/// command -- `ls`, `cat BIG.TXT`, `echo hi > NOTE.TXT`,
/// `run HELLO.EXE` -- is not the shell's, and keeps its exact
/// old behaviour, limits included.
fn is_shell(text: &[u8]) -> bool {
    let text = trim(text);
    if text.is_empty() {
        return false;
    }
    if expression_start(text) {
        return true;
    }
    let (word, rest) = first_word(text);
    let cmd = classify(word, rest);
    if !matches!(cmd, Cmd::Legacy | Cmd::Unknown | Cmd::Echo)
        && !(cmd == Cmd::ChildItem && word.eq_ignore_ascii_case(b"ls"))
        && !(cmd == Cmd::Content && word.eq_ignore_ascii_case(b"cat"))
    {
        return true;
    }
    if text
        .iter()
        .any(|&c| matches!(c, b'$' | b'"' | b'\'' | b'{' | b'|' | b';'))
    {
        return true;
    }
    // `echo hi > FILE` is the old command; any other `>` is a
    // shell redirect, or a refusal naming why not.
    text.contains(&b'>') && cmd != Cmd::Echo
}

const HELP: &[&[u8]] = &[
    b"Flow shell - PowerShell-style, original and bounded (not PowerShell)",
    b"$name = \"text\"   $n = 42   $n + 8   \"hi \" + $name   $true $false $null",
    b"Get-ChildItem [dir] [-Filter *.EXE] [-File]   (ls, dir, gci)",
    b"Get-Content <file> (cat, gc)   Write-Output <values> (echo)",
    b"  | Where-Object Size -gt 1000   | Where-Object { $_.Name -like \"*.EXE\" }",
    b"  | Sort-Object [Size|Name] [-Descending]   | Select-Object [Name] [-First n]",
    b"  | Measure-Object [-Property Size]   | Count   | grep <text>",
    b"pipeline > FILE.TXT   or   | Out-File FILE.TXT   (guarded FLOWDATA writer)",
    b"Get-Variable   Remove-Variable <name>   ; joins shell statements",
    b"records: file Name/Size/Type/Extension, text lines, numbers, measures",
    b"limits: 16 variables, 48 rows, 6 stages, 4 statements, 4096-byte files",
    b"no .ps1, functions, loops, modules, regex or PowerShell compatibility",
    b"install/run/scan/power and the other old commands: alone, never piped",
];

struct Ctx<'a> {
    session: &'a mut Session,
    io: &'a Io,
    out: &'a mut dyn FnMut(&[u8]),
    wrote: bool,
}

impl Ctx<'_> {
    fn line(&mut self, bytes: &[u8]) {
        (self.out)(bytes);
    }

    // ---- sources ----

    #[inline(never)]
    fn child_item(&mut self, args: &[u8], rows: &mut Rows) -> Result<()> {
        let (tokens, n) = tokenize(args, self.session)?;
        let (mut path, mut filter) = (None, None);
        let (mut files, mut folders) = (false, false);
        let mut i = 0;
        while i < n {
            let token = &tokens[i];
            if token.is(b"-Filter") || token.is(b"-Path") {
                let wanted = token.is(b"-Filter");
                i += 1;
                let value = tokens.get(i).filter(|_| i < n).ok_or_else(|| {
                    err(if wanted {
                        "-Filter needs a pattern"
                    } else {
                        "-Path needs a folder"
                    })
                })?;
                if wanted {
                    filter = Some(*value);
                } else if path.replace(*value).is_some() {
                    return Err(err("Get-ChildItem takes one folder"));
                }
            } else if token.is(b"-File") {
                files = true;
            } else if token.is(b"-Directory") {
                folders = true;
            } else if token.script || token.as_slice().first() == Some(&b'-') {
                return Err(err_with(
                    "Get-ChildItem has no ",
                    token.as_slice(),
                    " (a folder, -Filter, -File, -Directory)",
                ));
            } else if path.replace(*token).is_some() {
                return Err(err("Get-ChildItem takes one folder"));
            }
            i += 1;
        }
        let path = path.as_ref().map(|t| t.as_slice()).unwrap_or(b"");
        if !path.is_empty() {
            match (self.io.info)(path) {
                None => return Err(err_with("no such folder: ", path, "")),
                Some((false, _)) => {
                    return Err(err_with(
                        "not a folder: ",
                        path,
                        " (Get-Content reads a file)",
                    ))
                }
                Some((true, _)) => {}
            }
        }
        let mut entries = [FileEntry::EMPTY; 32];
        let (count, truncated) = (self.io.list)(path, &mut entries);
        if truncated {
            self.line(b"shell: warning: the folder has more than the 32-entry listing cap; this is the first part");
        }
        for entry in &entries[..count] {
            let name = &entry.name[..entry.name_len];
            if (files && entry.directory && !folders)
                || (folders && !entry.directory && !files)
                || filter.is_some_and(|f| !like(name, f.as_slice()))
            {
                continue;
            }
            let mut row = Row::text(name)?;
            row.kind = Kind::File;
            row.size = entry.size;
            row.directory = entry.directory;
            rows.push(row)?;
        }
        Ok(())
    }

    #[inline(never)]
    fn content(&mut self, args: &[u8], rows: &mut Rows) -> Result<()> {
        let (tokens, n) = tokenize(args, self.session)?;
        let path = match n {
            1 if !tokens[0].script => tokens[0],
            2 if tokens[0].is(b"-Path") => tokens[1],
            _ => {
                return Err(err(
                    "Get-Content <file>   (one file, read whole, 4096 bytes at most)",
                ))
            }
        };
        let path = path.as_slice();
        let (directory, size) =
            (self.io.info)(path).ok_or_else(|| err_with("no such file: ", path, ""))?;
        if directory {
            return Err(err_with(
                "not a file: ",
                path,
                " (Get-ChildItem lists a folder)",
            ));
        }
        if size as usize > MAX_FILE {
            let mut buf = Buf::new();
            buf.s("shell: ")
                .b(path)
                .s(" is ")
                .uint(size as u64)
                .s(" bytes; Get-Content reads 4096 whole or not at all");
            return Err(Error { buf });
        }
        let mut bytes = [0u8; MAX_FILE];
        let read = (self.io.read)(path, &mut bytes)
            .ok_or_else(|| err_with("could not read ", path, ""))?;
        if read != size as usize {
            return Err(err_with("could not read ", path, " whole"));
        }
        let text = &bytes[..read];
        if text.is_empty() {
            return Ok(());
        }
        let mut lines = text.split(|&c| c == b'\n').peekable();
        while let Some(line) = lines.next() {
            if line.is_empty() && lines.peek().is_none() {
                break; // the newline at the end is not a line
            }
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.len() > MAX_TEXT {
                return Err(err_with("a line of ", path, " is longer than 96 bytes"));
            }
            // Latin console, said with '?'; a tab is one space.
            let mut clean = [0u8; MAX_TEXT];
            for (at, &c) in line.iter().enumerate() {
                clean[at] = match c {
                    0x20..=0x7e => c,
                    b'\t' => b' ',
                    _ => b'?',
                };
            }
            rows.push(Row::text(&clean[..line.len()])?)?;
        }
        Ok(())
    }

    #[inline(never)]
    fn write_output(&mut self, args: &[u8], echo: bool, rows: &mut Rows) -> Result<()> {
        let (tokens, n) = tokenize(args, self.session)?;
        if echo {
            // echo is the old friend: its words are one line.
            let mut buf = Buf::<MAX_TEXT>::new();
            for (i, token) in tokens[..n].iter().enumerate() {
                if token.script {
                    return Err(err("a { } block is a Where-Object predicate, not text"));
                }
                if (i > 0 && !buf.push(b" ")) || !buf.push(token.as_slice()) {
                    return Err(err("the line is longer than 96 bytes"));
                }
            }
            rows.push(Row::text(buf.as_slice())?)?;
        } else {
            for token in &tokens[..n] {
                if token.script {
                    return Err(err("a { } block is a Where-Object predicate, not a value"));
                }
                rows.push(Row::of_value(token.value())?)?;
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn variables(&mut self, args: &[u8], rows: &mut Rows) -> Result<()> {
        let (tokens, n) = tokenize(args, self.session)?;
        let show = |rows: &mut Rows, name: &[u8], value: Value| -> Result<()> {
            let mut buf = Buf::<160>::new();
            buf.s("$").b(name).s(" = ");
            if let Value::Text { .. } = value {
                buf.s("\"");
                value.write_to(&mut buf, true);
                buf.s("\"");
            } else {
                value.write_to(&mut buf, true);
            }
            buf.s("  (").s(value.kind()).s(")");
            if buf.len > MAX_TEXT {
                // A 96-byte text with its name around it does not
                // fit a row; say so instead of cutting it.
                return Err(err("a variable is too long to list whole; echo it by name"));
            }
            rows.push(Row::text(buf.as_slice())?)
        };
        if n == 0 {
            for i in 0..self.session.count {
                let v = self.session.variables[i];
                show(rows, &v.name[..v.name_len], v.value)?;
            }
        } else if n == 1 {
            let name = tokens[0]
                .as_slice()
                .strip_prefix(b"$")
                .unwrap_or(tokens[0].as_slice());
            let value = self.session.lookup(name).ok_or_else(|| undefined(name))?;
            show(rows, name, value)?;
        } else {
            return Err(err("Get-Variable [name]"));
        }
        Ok(())
    }

    // ---- stages ----

    #[inline(never)]
    fn where_rows(&mut self, args: &[u8], rows: &mut Rows) -> Result<()> {
        let (tokens, n) = tokenize(args, self.session)?;
        let mut kept = Rows::new();
        if n == 1 && tokens[0].script {
            for row in rows.as_slice() {
                match evaluate(tokens[0].as_slice(), self.session, Some(row))? {
                    Value::Bool(true) => kept.push(*row)?,
                    Value::Bool(false) => {}
                    other => {
                        return Err(err_with(
                            "a Where-Object { } block must answer True or False, not ",
                            other.kind().as_bytes(),
                            "",
                        ))
                    }
                }
            }
            *rows = kept;
            return Ok(());
        }
        if n != 3
            || !OPERATORS
                .iter()
                .any(|op| tokens[1].as_slice().eq_ignore_ascii_case(op))
        {
            return Err(err(
                "Where-Object Size -gt 1000   or   Where-Object { $_.Size -gt 1000 }",
            ));
        }
        if !PROPERTIES
            .iter()
            .any(|p| tokens[0].as_slice().eq_ignore_ascii_case(p))
        {
            return Err(err_with(
                "no property ",
                tokens[0].as_slice(),
                " (try Name, Size, Type, Text, Length)",
            ));
        }
        let wanted = tokens[2].value();
        for row in rows.as_slice() {
            let value = property(row, tokens[0].as_slice())?;
            if apply_comparison(tokens[1].as_slice(), &value, &wanted)? {
                kept.push(*row)?;
            }
        }
        *rows = kept;
        Ok(())
    }

    #[inline(never)]
    fn sort_rows(&mut self, args: &[u8], rows: &mut Rows) -> Result<()> {
        let (tokens, n) = tokenize(args, self.session)?;
        let (mut prop, mut descending) = (None, false);
        for token in &tokens[..n] {
            if token.is(b"-Descending") {
                descending = true;
            } else if token.script || token.as_slice().first() == Some(&b'-') {
                return Err(err("Sort-Object [property] [-Descending]"));
            } else if prop.replace(*token).is_some() {
                return Err(err("Sort-Object sorts by one property here"));
            }
        }
        let mut keys = [Value::Null; MAX_ROWS];
        for (i, row) in rows.as_slice().iter().enumerate() {
            keys[i] = match prop {
                Some(p) => property(row, p.as_slice())?,
                None => match row.kind {
                    Kind::File => property(row, b"Name")?,
                    Kind::Text => property(row, b"Text")?,
                    Kind::Number => property(row, b"Value")?,
                    Kind::Measure => property(row, b"Count")?,
                },
            };
        }
        // One kind of key, checked before a single swap, then a
        // stable insertion sort: 48 rows need nothing cleverer.
        for i in 1..rows.len {
            compare_values(&keys[0], &keys[i])?;
        }
        for i in 1..rows.len {
            let mut j = i;
            while j > 0 {
                let order = compare_values(&keys[j - 1], &keys[j]).unwrap_or(Ordering::Equal);
                let swap = if descending {
                    order == Ordering::Less
                } else {
                    order == Ordering::Greater
                };
                if !swap {
                    break;
                }
                rows.items.swap(j - 1, j);
                keys.swap(j - 1, j);
                j -= 1;
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn select_rows(&mut self, args: &[u8], rows: &mut Rows) -> Result<()> {
        let (tokens, n) = tokenize(args, self.session)?;
        let (mut prop, mut first, mut last) = (None, None, None);
        let mut i = 0;
        while i < n {
            let token = &tokens[i];
            if token.is(b"-First") || token.is(b"-Last") {
                let is_first = token.is(b"-First");
                i += 1;
                let count = tokens
                    .get(i)
                    .filter(|_| i < n)
                    .ok_or_else(|| err("-First and -Last need a count"))?
                    .int("a count")?;
                if count < 0 {
                    return Err(err("a count cannot be negative"));
                }
                if is_first {
                    first = Some(count as usize);
                } else {
                    last = Some(count as usize);
                }
            } else if token.is(b"-Property") {
                i += 1;
                let value = tokens
                    .get(i)
                    .filter(|_| i < n)
                    .ok_or_else(|| err("-Property needs a name"))?;
                if prop.replace(*value).is_some() {
                    return Err(err("Select-Object takes one property here"));
                }
            } else if token.script || token.as_slice().first() == Some(&b'-') {
                return Err(err("Select-Object [property] [-First n] [-Last n]"));
            } else if prop.replace(*token).is_some() {
                return Err(err("Select-Object takes one property here"));
            }
            i += 1;
        }
        if first.is_some() && last.is_some() {
            return Err(err("-First or -Last, not both"));
        }
        let (start, end) = match (first, last) {
            (Some(n), _) => (0, n.min(rows.len)),
            (_, Some(n)) => (rows.len.saturating_sub(n), rows.len),
            _ => (0, rows.len),
        };
        let mut kept = Rows::new();
        for row in &rows.as_slice()[start..end] {
            match prop {
                Some(p) => kept.push(Row::of_value(property(row, p.as_slice())?)?)?,
                None => kept.push(*row)?,
            }
        }
        *rows = kept;
        Ok(())
    }

    #[inline(never)]
    fn measure_rows(&mut self, args: &[u8], rows: &mut Rows) -> Result<()> {
        let (tokens, n) = tokenize(args, self.session)?;
        let mut prop = None;
        let mut i = 0;
        while i < n {
            let token = &tokens[i];
            if token.is(b"-Property") {
                i += 1;
                let value = tokens
                    .get(i)
                    .filter(|_| i < n)
                    .ok_or_else(|| err("-Property needs a name"))?;
                if prop.replace(*value).is_some() {
                    return Err(err("Measure-Object measures one property here"));
                }
            } else if [b"-Sum".as_slice(), b"-Average", b"-Minimum", b"-Maximum"]
                .iter()
                .any(|f| token.is(f))
            {
                // Accepted and answered: a measured property always
                // reports Sum, Average, Min and Max together.
                if prop.is_none() && i + 1 >= n {
                    return Err(err(
                        "Measure-Object -Property Size -Sum   (a property first)",
                    ));
                }
            } else if token.script || token.as_slice().first() == Some(&b'-') {
                return Err(err("Measure-Object [-Property Size]"));
            } else if prop.replace(*token).is_some() {
                return Err(err("Measure-Object measures one property here"));
            }
            i += 1;
        }
        let mut row = Row {
            kind: Kind::Measure,
            count: rows.len,
            ..NO_ROW
        };
        if let Some(p) = prop {
            let mut values = [0i64; MAX_ROWS];
            for (i, item) in rows.as_slice().iter().enumerate() {
                match property(item, p.as_slice())? {
                    Value::Int(value) => values[i] = value,
                    _ => {
                        return Err(err_with(
                            "Measure-Object needs a numeric property, not ",
                            p.as_slice(),
                            "",
                        ))
                    }
                }
            }
            if rows.len > 0 {
                row.stats = true;
                row.min = values[0];
                row.max = values[0];
                for &value in &values[..rows.len] {
                    row.sum = row
                        .sum
                        .checked_add(value)
                        .ok_or_else(|| err("the sum overflows 64 bits"))?;
                    row.min = row.min.min(value);
                    row.max = row.max.max(value);
                }
                // Whole numbers only, toward zero, said in the docs.
                row.average = row.sum / rows.len as i64;
            }
        }
        rows.len = 0;
        rows.push(row)
    }

    #[inline(never)]
    fn write_rows(&mut self, rows: &Rows, target: &[u8]) -> Result<()> {
        let mut data = [0u8; 8192];
        let mut len = 0;
        for row in rows.as_slice() {
            let mut line = Buf::<160>::new();
            row.display(&mut line);
            data[len..len + line.len].copy_from_slice(line.as_slice());
            len += line.len;
            data[len] = b'\n';
            len += 1;
        }
        (self.io.write)(target, &data[..len]).map_err(|why| {
            let mut buf = Buf::new();
            buf.s("shell: ").b(target).s(": ").s(why);
            Error { buf }
        })?;
        self.wrote = true;
        let mut line = Buf::<160>::new();
        line.s("wrote ")
            .uint(len as u64)
            .s(" bytes to ")
            .b(target)
            .s(" (flushed)");
        self.line(line.as_slice());
        Ok(())
    }

    // ---- pipelines and statements ----

    /// Name every stage before any of them runs, so a refused
    /// command at the end cannot leave half a pipeline done.
    fn validate(&self, text: &[u8]) -> Result<usize> {
        let mut stages: [&[u8]; MAX_STAGES] = [b""; MAX_STAGES];
        let n = split_top(text, b'|', &mut stages, "6 pipeline stages at most")?;
        for (i, stage) in stages[..n].iter().enumerate() {
            let stage = trim(stage);
            if stage.is_empty() {
                return Err(err("an empty pipeline stage (a | with nothing after it)"));
            }
            if expression_start(stage) {
                if i > 0 {
                    return Err(err("an expression can only start a pipeline"));
                }
                continue;
            }
            let (word, rest) = first_word(stage);
            let cmd = classify(word, rest);
            match cmd {
                Cmd::Legacy => {
                    return Err(err_with(
                        "'",
                        word,
                        "' is an old command: it runs alone, never in a pipeline or a ; sequence",
                    ))
                }
                Cmd::Unknown => {
                    return Err(err_with("unknown shell command: ", word, "  (help shell)"))
                }
                Cmd::RemoveVariable if n > 1 => {
                    return Err(err("Remove-Variable runs alone, not in a pipeline"))
                }
                Cmd::OutFile if i + 1 != n => return Err(err("Out-File must be the last stage")),
                _ if cmd.source() && i > 0 => {
                    return Err(err_with("'", word, "' can only start a pipeline"))
                }
                _ if !cmd.source() && cmd != Cmd::RemoveVariable && i == 0 => {
                    return Err(err_with(
                        "'",
                        word,
                        "' needs pipeline input, like ls | Where-Object Size -gt 0",
                    ))
                }
                _ => {}
            }
        }
        Ok(n)
    }

    #[inline(never)]
    fn pipeline(&mut self, text: &[u8], rows: &mut Rows) -> Result<()> {
        self.validate(text)?;
        let mut stages: [&[u8]; MAX_STAGES] = [b""; MAX_STAGES];
        let n = split_top(text, b'|', &mut stages, "6 pipeline stages at most")?;
        for (i, stage) in stages[..n].iter().enumerate() {
            let stage = trim(stage);
            if i == 0 && expression_start(stage) {
                let value = evaluate(stage, self.session, None)?;
                rows.push(Row::of_value(value)?)?;
                continue;
            }
            let (word, rest) = first_word(stage);
            match classify(word, rest) {
                Cmd::ChildItem => self.child_item(rest, rows)?,
                Cmd::Content => self.content(rest, rows)?,
                Cmd::WriteOutput => self.write_output(rest, false, rows)?,
                Cmd::Echo => self.write_output(rest, true, rows)?,
                Cmd::GetVariable => self.variables(rest, rows)?,
                Cmd::Help => {
                    for line in HELP {
                        rows.push(Row::text(line)?)?;
                    }
                }
                Cmd::RemoveVariable => {
                    let (tokens, count) = tokenize(rest, self.session)?;
                    if count != 1 {
                        return Err(err("Remove-Variable <name>"));
                    }
                    let name = tokens[0]
                        .as_slice()
                        .strip_prefix(b"$")
                        .unwrap_or(tokens[0].as_slice());
                    if reserved(name) {
                        return Err(err_with("$", name, " is built in and stays"));
                    }
                    let at = self.session.variables[..self.session.count]
                        .iter()
                        .position(|v| v.name[..v.name_len].eq_ignore_ascii_case(name))
                        .ok_or_else(|| undefined(name))?;
                    self.session
                        .variables
                        .copy_within(at + 1..self.session.count, at);
                    self.session.count -= 1;
                    let mut line = Buf::<64>::new();
                    line.s("removed $").b(name);
                    self.line(line.as_slice());
                    rows.len = 0;
                }
                Cmd::Where => self.where_rows(rest, rows)?,
                Cmd::Sort => self.sort_rows(rest, rows)?,
                Cmd::Select => self.select_rows(rest, rows)?,
                Cmd::Measure => self.measure_rows(rest, rows)?,
                Cmd::Grep => {
                    let (tokens, count) = tokenize(rest, self.session)?;
                    if count == 0 {
                        return Err(err("grep <text>   (plain text, not a regex)"));
                    }
                    let mut needle = Buf::<MAX_TEXT>::new();
                    for (at, token) in tokens[..count].iter().enumerate() {
                        if (at > 0 && !needle.push(b" ")) || !needle.push(token.as_slice()) {
                            return Err(err("the grep text is longer than 96 bytes"));
                        }
                    }
                    let mut kept = Rows::new();
                    for row in rows.as_slice() {
                        let mut line = Buf::<160>::new();
                        row.display(&mut line);
                        if contains_ci(line.as_slice(), needle.as_slice()) {
                            kept.push(*row)?;
                        }
                    }
                    *rows = kept;
                }
                Cmd::Count => {
                    if !trim(rest).is_empty() {
                        return Err(err("Count takes no arguments"));
                    }
                    let count = rows.len as i64;
                    rows.len = 0;
                    rows.push(Row::number(count))?;
                }
                Cmd::OutFile => {
                    let (tokens, count) = tokenize(rest, self.session)?;
                    let target = match count {
                        1 => tokens[0],
                        2 if tokens[0].is(b"-FilePath") => tokens[1],
                        _ => return Err(err("Out-File <file>")),
                    };
                    self.write_rows(rows, target.as_slice())?;
                    rows.len = 0;
                }
                Cmd::Legacy | Cmd::Unknown => unreachable!("validate refused it"),
            };
        }
        Ok(())
    }

    #[inline(never)]
    fn statement(&mut self, text: &[u8]) -> Result<()> {
        let text = trim(text);
        // $name = ...  first, before a redirect can be misread.
        if let Some((name, rhs)) = assignment(text)? {
            let (body, redirect) = split_redirect(rhs)?;
            if redirect.is_some() {
                return Err(err(
                    "an assignment cannot also redirect; do one or the other",
                ));
            }
            let body = trim(body);
            let value = if command_text(body) {
                if split_top(
                    body,
                    b'|',
                    &mut [b""; MAX_STAGES],
                    "6 pipeline stages at most",
                )? > 0
                    && body.split(|&c| c == b'|').any(|s| {
                        let (w, r) = first_word(s);
                        classify(w, r) == Cmd::OutFile
                    })
                {
                    return Err(err("an assignment cannot end in Out-File"));
                }
                let mut rows = Rows::new();
                self.pipeline(body, &mut rows)?;
                match rows.as_slice() {
                    [row] if row.kind == Kind::Number => Value::Int(row.number),
                    [row] if row.kind == Kind::Text => text_value(row.name())?,
                    [row] => {
                        let _ = row;
                        return Err(err(
                            "a variable holds text, a number, a boolean or null; Select-Object a property first",
                        ));
                    }
                    _ => {
                        let mut buf = Buf::new();
                        buf.s("shell: that pipeline gave ")
                            .uint(rows.len as u64)
                            .s(" rows; a variable holds exactly one text line or number");
                        return Err(Error { buf });
                    }
                }
            } else {
                evaluate(body, self.session, None)?
            };
            return self.session.set(name, value);
        }
        let (body, redirect) = split_redirect(text)?;
        let body = trim(body);
        if body.is_empty() {
            return Err(err("a > with no command before it"));
        }
        if redirect.is_some()
            && body.split(|&c| c == b'|').any(|s| {
                let (w, r) = first_word(s);
                classify(w, r) == Cmd::OutFile
            })
        {
            return Err(err("Out-File or >, not both"));
        }
        let mut rows = Rows::new();
        self.pipeline(body, &mut rows)?;
        match redirect {
            Some(target) => {
                let (tokens, n) = tokenize(trim(target), self.session)?;
                if n != 1 || tokens[0].script {
                    return Err(err("> needs one file name after it"));
                }
                self.write_rows(&rows, tokens[0].as_slice())
            }
            None => {
                for row in rows.as_slice() {
                    let mut line = Buf::<160>::new();
                    row.display(&mut line);
                    self.line(line.as_slice());
                }
                Ok(())
            }
        }
    }

    fn check_statement(&self, text: &[u8]) -> Result<()> {
        let text = trim(text);
        if let Some((_, rhs)) = assignment(text)? {
            let (body, _) = split_redirect(rhs)?;
            if command_text(trim(body)) {
                self.validate(trim(body))?;
            }
            return Ok(());
        }
        let (body, _) = split_redirect(text)?;
        self.validate(trim(body))?;
        Ok(())
    }
}

/// `$name = rest`, or nothing.  `==` is named as the mistake it
/// is, and the built-ins stay built in.
fn assignment(text: &[u8]) -> Result<Option<(&[u8], &[u8])>> {
    let text = trim(text);
    if text.first() != Some(&b'$') {
        return Ok(None);
    }
    let mut pos = 1;
    let Ok(name) = scan_name(text, &mut pos) else {
        return Ok(None); // the expression parser says it better
    };
    while pos < text.len() && text[pos] == b' ' {
        pos += 1;
    }
    if text.get(pos) != Some(&b'=') {
        return Ok(None);
    }
    if text.get(pos + 1) == Some(&b'=') {
        return Err(err("== does not exist here; -eq compares, = assigns"));
    }
    if name == b"_" {
        return Err(err("$_ is the pipeline row, not a variable to set"));
    }
    if reserved(name) {
        return Err(err_with("$", name, " is built in and cannot be set"));
    }
    let rhs = trim(&text[pos + 1..]);
    if rhs.is_empty() {
        return Err(err("an assignment needs a value after ="));
    }
    Ok(Some((name, rhs)))
}

/// A command or pipeline, as against a bare expression.
fn command_text(text: &[u8]) -> bool {
    let text = trim(text);
    if split_top(text, b'|', &mut [b""; MAX_STAGES], "").map_or(false, |n| n > 1) {
        return true;
    }
    if expression_start(text) {
        return false;
    }
    let (word, rest) = first_word(text);
    classify(word, rest) != Cmd::Unknown
}

/// Run one typed line, if it is the shell's at all.  Statements
/// run in order and the first error stops the line, said once;
/// every statement's command names are checked before the first
/// one runs, so a refused old command later in the line cannot
/// leave earlier work done under false pretences.
#[inline(never)]
pub fn run(line: &[u8], session: &mut Session, io: &Io, out: &mut dyn FnMut(&[u8])) -> Outcome {
    let text = trim(line);
    if !is_shell(text) {
        return Outcome::NotShell;
    }
    let mut ctx = Ctx {
        session,
        io,
        out,
        wrote: false,
    };
    match run_inner(&mut ctx, text) {
        Ok(outcome) => outcome,
        Err(error) => {
            ctx.line(error.buf.as_slice());
            Outcome::Done { wrote: ctx.wrote }
        }
    }
}

fn run_inner(ctx: &mut Ctx, text: &[u8]) -> Result<Outcome> {
    let mut statements: [&[u8]; MAX_STATEMENTS] = [b""; MAX_STATEMENTS];
    let n = split_top(
        text,
        b';',
        &mut statements,
        "4 statements at most in one line",
    )?;
    for statement in &statements[..n] {
        if trim(statement).is_empty() {
            return Err(err("an empty statement (a ; with nothing after it)"));
        }
    }
    if n == 1 {
        let statement = trim(statements[0]);
        let (body, redirect) = split_redirect(statement)?;
        let body = trim(body);
        // One old or unknown command, no pipeline, no redirect:
        // expand its variables and quotes and hand it back whole.
        if assignment(statement)?.is_none()
            && redirect.is_none()
            && split_top(
                body,
                b'|',
                &mut [b""; MAX_STAGES],
                "6 pipeline stages at most",
            )? == 1
            && !expression_start(body)
        {
            let (word, rest) = first_word(body);
            if matches!(classify(word, rest), Cmd::Legacy | Cmd::Unknown) {
                let expanded = expand_legacy(statement, ctx.session)?;
                return Ok(Outcome::Legacy {
                    bytes: expanded.bytes,
                    len: expanded.len,
                });
            }
        }
    }
    for statement in &statements[..n] {
        ctx.check_statement(statement)?;
    }
    for statement in &statements[..n] {
        ctx.statement(statement)?;
    }
    Ok(Outcome::Done { wrote: ctx.wrote })
}
