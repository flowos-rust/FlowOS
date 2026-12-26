//! The text browser's bounded URL, HTTP-response and HTML handling.
//!
//! Network I/O is not here: desktop.rs calls net::http_get or, for
//! an https:// address, net::https_get (https.rs: verified TLS 1.3
//! against the one matching Mozilla root from disk, roots.rs), which are
//! the kernel's real e1000/ARP/IPv4/DNS/TCP path.  This module only
//! decides whether an address is one that path can honestly fetch,
//! resolves links and redirect targets against the page they came
//! from, then turns one already-bounded response into plain ASCII
//! text plus the byte ranges of its clickable plain-HTTP links.
//! Chunked transfer coding is decoded in place (strictly, or the
//! reply is refused by name).  One gzip Content-Encoding is decoded
//! by the original bounded DEFLATE decoder below (CRC-32 and size
//! checked, whole reply refused on any damage); every other
//! compressed encoding is refused, never guessed at.  Page text is
//! UTF-8: Arabic is kept logical for the kernel's own shaping code,
//! other scripts become one '?' per character.  The first usable GET or simple POST
//! search form and bounded host-only session cookies are parsed here
//! too.  There is deliberately no JavaScript
//! or CSS, no password form, and no persistent cookie.  PNG and
//! baseline-JPEG pictures and one simple POST form live below.  Script,
//! style, comment and SVG contents are skipped rather than shown as
//! page text; malformed or unsupported replies get a named refusal
//! instead of a confident-looking blank page.
//!
//! Every bound is fixed and said out loud where it bites: one reply
//! of RESPONSE_LIMIT bytes (the caller's buffer), one canonical
//! address of MAX_URL bytes, MAX_LINKS clickable links a page, and
//! text that stops at the caller's buffer with the fact reported.
//! Nothing here trusts a length, a header or a tag from the wire
//! without checking it against the bytes actually received.

/// One browser reply, headers included.  The Terminal's `http`
/// command keeps its own smaller buffer; this is the window's.
pub const RESPONSE_LIMIT: usize = 131072;
/// A gzip body after decoding.  Twice the wire reply, on purpose:
/// compression lets a real article fit the wire bound, without
/// letting one small reply expand into unbounded memory.  Past it the page is refused
/// whole, never shown half-decoded.
pub const DECODED_LIMIT: usize = 262144;
/// Rendered page text.  The wire reply stays 131072 bytes; a gzip
/// page may honestly expand to this much and no more.
pub const TEXT_LIMIT: usize = 65536;
/// A canonical `http://host[:port]/path` address, whole.
pub const MAX_URL: usize = 512;
/// Clickable links kept from one page; the rest stay plain text and
/// the window says so.
pub const MAX_LINKS: usize = 64;
/// Image candidates examined on one page, and PNG pictures kept
/// and drawn in place.  Further images keep their alt text.
pub const MAX_IMAGE_CANDIDATES: usize = 4;
pub const MAX_IMAGES: usize = 2;
pub const IMAGE_WIDTH: usize = 640;
pub const IMAGE_HEIGHT: usize = 300;
/// One PNG's inflated scanlines, in the caller's shared scratch.
pub const PNG_SCRATCH: usize = 3 * 1024 * 1024;
/// Styled element ranges kept for one page, and simple CSS rules
/// read from its <style> elements and up to two linked sheets.
pub const MAX_STYLE_SPANS: usize = 192;
pub const MAX_CSS_RULES: usize = 160;
pub const MAX_STYLESHEETS: usize = 2;

/// One element's effective bounded CSS over a byte range of the
/// rendered text.  Colours are 0 for none, else 0x01000000|RGB.
/// `align`: 0 default, 1 left, 2 centre, 3 right.  This is colour,
/// background, alignment, weight and hiding only -- no boxes,
/// floats, flex, grid, fonts or positioning are pretended.
#[derive(Clone, Copy, PartialEq)]
pub struct StyleSpan {
    pub start: usize, pub end: usize, pub fg: u32, pub bg: u32,
    pub align: u8, pub bold: bool, pub underline: bool, pub block: bool,
}
pub const NO_STYLE: StyleSpan = StyleSpan { start:0,end:0,fg:0,bg:0,align:0,bold:false,underline:false,block:false };

#[derive(Clone, Copy)]
pub struct Url {
    pub https: bool,
    pub host: [u8; 128],
    pub host_len: usize,
    pub port: u16,
    pub path: [u8; 385],
    pub path_len: usize,
}

/// One clickable link: the byte range of its text in the rendered
/// page, and the canonical HTTP or HTTPS address it resolved to.
#[derive(Clone, Copy)]
pub struct Link {
    pub start: usize,
    pub end: usize,
    pub url: [u8; MAX_URL],
    pub url_len: usize,
}

pub const NO_LINK: Link = Link {
    start: 0,
    end: 0,
    url: [0; MAX_URL],
    url_len: 0,
};

/// One image the page named: its resolved address and the byte
/// offset of its four-byte in-text marker (0x01, 'I', candidate,
/// height bucket).  The caller fetches it, then patches the bucket
/// to the drawn height or 'x' when it is honestly skipped.
#[derive(Clone, Copy)]
pub struct ImageRef {
    pub url: [u8; MAX_URL],
    pub url_len: usize,
    pub marker: usize,
}
pub const NO_IMAGE: ImageRef = ImageRef { url: [0; MAX_URL], url_len: 0, marker: 0 };

/// One hidden (or named submit) field of a GET form.
#[derive(Clone, Copy)]
pub struct HiddenField {
    pub name: [u8; 32],
    pub name_len: usize,
    pub value: [u8; 96],
    pub value_len: usize,
}

/// The first usable GET search form of a page: one text/search
/// field, up to four hidden fields, and the submit label.  POST,
/// password, select, textarea and multi-field forms are not this
/// and are never half-submitted.
#[derive(Clone, Copy)]
pub struct Form {
    pub action: [u8; MAX_URL],
    pub action_len: usize,
    pub field: [u8; 32],
    pub field_len: usize,
    pub initial: [u8; 96],
    pub initial_len: usize,
    pub placeholder: [u8; 64],
    pub placeholder_len: usize,
    pub label: [u8; 32],
    pub label_len: usize,
    pub hidden: [HiddenField; 4],
    pub hidden_count: usize,
    pub post: bool,
}

pub const NO_FORM: Form = Form {
    action: [0; MAX_URL], action_len: 0,
    field: [0; 32], field_len: 0,
    initial: [0; 96], initial_len: 0,
    placeholder: [0; 64], placeholder_len: 0,
    label: [0; 32], label_len: 0,
    hidden: [HiddenField { name: [0; 32], name_len: 0, value: [0; 96], value_len: 0 }; 4],
    hidden_count: 0, post: false,
};

/// Session cookies kept in memory only, for the whole browser.
pub const MAX_COOKIES: usize = 12;

/// One host-only session cookie.  No disk, no Domain widening, a
/// Secure cookie only over verified HTTPS and only ever sent back
/// there, and the value is never logged.
#[derive(Clone, Copy)]
pub struct Cookie {
    pub host: [u8; 64],
    pub host_len: usize,
    pub name: [u8; 32],
    pub name_len: usize,
    pub value: [u8; 128],
    pub value_len: usize,
    pub path: [u8; 64],
    pub path_len: usize,
    pub delete: bool,
    pub secure: bool,
}

pub const NO_COOKIE: Cookie = Cookie {
    host: [0; 64], host_len: 0, name: [0; 32], name_len: 0,
    value: [0; 128], value_len: 0, path: [0; 64], path_len: 0, delete: false, secure: false,
};

fn starts_with_ignore_case(text: &[u8], prefix: &[u8]) -> bool {
    text.len() >= prefix.len() && text[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn contains_ignore_case(text: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && text
            .windows(needle.len())
            .any(|w| w.eq_ignore_ascii_case(needle))
}

fn find_ignore_case(text: &[u8], needle: &[u8]) -> Option<usize> {
    text.windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
}

/// Remove `.` and `..` segments from an absolute path, keeping the
/// query, empty segments and a trailing slash.  `..` at the root
/// stays at the root, as in a real URL; percent-encoded dots are
/// the server's business and are not decoded here.
fn normalise_path(path: &[u8], out: &mut [u8]) -> usize {
    let (path, query) = match path.iter().position(|&b| b == b'?') {
        Some(i) => (&path[..i], &path[i..]),
        None => (path, b"".as_slice()),
    };
    let mut len = 0usize;
    let mut trailing = false;
    for segment in path[1..].split(|&b| b == b'/') {
        trailing = segment == b"." || segment == b"..";
        match segment {
            b"." => {}
            b".." => {
                while len > 0 && out[len - 1] != b'/' {
                    len -= 1;
                }
                len = len.saturating_sub(1);
            }
            _ => {
                out[len] = b'/';
                len += 1;
                out[len..len + segment.len()].copy_from_slice(segment);
                len += segment.len();
            }
        }
    }
    if len == 0 || (trailing && out[len - 1] != b'/') {
        out[len] = b'/';
        len += 1;
    }
    out[len..len + query.len()].copy_from_slice(query);
    len + query.len()
}

/// `host`, `host:port/path?query`, or the same with `http://` or
/// `https://` (a bare address stays plain HTTP, never upgraded or
/// downgraded behind the user's back).
/// A name is left as a name for net::http_get's DNS; this function
/// never invents an address for it.  Fragments are local to a page,
/// so they are not sent to the server.  No byte that could break the
/// request line (space, control, non-ASCII) survives this check.
pub fn parse_url(input: &[u8]) -> Result<Url, &'static str> {
    let input = input.trim_ascii();
    let input = &input[..input.iter().position(|&b| b == b'#').unwrap_or(input.len())];
    if input.is_empty() {
        return Err("type an address first, for example 10.0.2.2:18080/");
    }
    let (https, rest) = if starts_with_ignore_case(input, b"https://") {
        (true, &input[8..])
    } else if starts_with_ignore_case(input, b"http://") {
        (false, &input[7..])
    } else if input.windows(3).any(|w| w == b"://") {
        return Err("only http:// and https:// addresses are supported");
    } else {
        (false, input)
    };
    if rest.iter().any(|&b| !(0x21..0x7f).contains(&b)) {
        return Err("the address has a space or a non-ASCII character");
    }
    let split = rest
        .iter()
        .position(|&b| b == b'/' || b == b'?')
        .unwrap_or(rest.len());
    let (authority, path) = (&rest[..split], &rest[split..]);
    if authority.contains(&b'@') {
        return Err("user names and passwords in addresses are not supported");
    }
    if authority.first() == Some(&b'[') || authority.iter().filter(|&&b| b == b':').count() > 1 {
        return Err("IPv6 addresses are not supported; use an IPv4 address or a DNS name");
    }
    let (host, port) = match authority.iter().position(|&b| b == b':') {
        Some(i) => {
            let digits = &authority[i + 1..];
            if digits.is_empty() || digits.len() > 5 || !digits.iter().all(u8::is_ascii_digit) {
                return Err("the port must be a number from 1 to 65535");
            }
            let mut port = 0u32;
            for &d in digits {
                port = port * 10 + (d - b'0') as u32;
            }
            if !(1..=65535).contains(&port) {
                return Err("the port must be a number from 1 to 65535");
            }
            (&authority[..i], port as u16)
        }
        None => (authority, if https { 443 } else { 80 }),
    };
    if host.is_empty() || host.len() > 128 {
        return Err("the host name is empty or too long");
    }
    if !host
        .iter()
        .all(|&b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        || host.first().is_some_and(|&b| b == b'.' || b == b'-')
        || host.last().is_some_and(|&b| b == b'.' || b == b'-')
        || host.windows(2).any(|w| w == b"..")
    {
        return Err("the host must be an IPv4 address or a plain DNS name");
    }
    // A query with no path is a query on the root.
    let mut rooted = [0u8; 385];
    let path = if path.is_empty() {
        b"/".as_slice()
    } else if path[0] == b'?' {
        if path.len() >= rooted.len() {
            return Err("the path is longer than 384 bytes");
        }
        rooted[0] = b'/';
        rooted[1..1 + path.len()].copy_from_slice(path);
        &rooted[..1 + path.len()]
    } else {
        path
    };
    if path.len() > 384 {
        return Err("the path is longer than 384 bytes");
    }
    let mut url = Url {
        https,
        host: [0; 128],
        host_len: host.len(),
        port,
        path: [0; 385],
        path_len: 0,
    };
    url.host[..host.len()].copy_from_slice(host);
    url.path_len = normalise_path(path, &mut url.path);
    if canonical_len(&url) > MAX_URL {
        return Err("the address is longer than 512 bytes");
    }
    Ok(url)
}

fn default_port(url: &Url) -> u16 {
    if url.https { 443 } else { 80 }
}

fn canonical_len(url: &Url) -> usize {
    (if url.https { 8 } else { 7 }) + url.host_len
        + if url.port == default_port(url) {
            0
        } else {
            1 + match url.port {
                0..=9 => 1,
                10..=99 => 2,
                100..=999 => 3,
                1000..=9999 => 4,
                _ => 5,
            }
        }
        + url.path_len
}

/// The one spelling of an address the window, the history and a
/// link all keep: `http(s)://host[:port]/path`, the port only when
/// it is not the scheme's own.  parse_url has proved it fits.
pub fn canonical(url: &Url) -> ([u8; MAX_URL], usize) {
    let mut out = [0u8; MAX_URL];
    let mut len = 0;
    let put = |out: &mut [u8; MAX_URL], len: &mut usize, bytes: &[u8]| {
        out[*len..*len + bytes.len()].copy_from_slice(bytes);
        *len += bytes.len();
    };
    put(&mut out, &mut len, if url.https { b"https://".as_slice() } else { b"http://" });
    put(&mut out, &mut len, &url.host[..url.host_len]);
    if url.port != default_port(url) {
        let mut digits = [0u8; 6];
        digits[0] = b':';
        let (mut value, mut reversed, mut count) = (url.port, [0u8; 5], 0);
        while value > 0 {
            reversed[count] = b'0' + (value % 10) as u8;
            value /= 10;
            count += 1;
        }
        for i in 0..count {
            digits[1 + i] = reversed[count - 1 - i];
        }
        put(&mut out, &mut len, &digits[..1 + count]);
    }
    put(&mut out, &mut len, &url.path[..url.path_len]);
    (out, len)
}

/// Resolve a link or a redirect's Location against the page it came
/// from: an absolute HTTP or HTTPS address, `//host/path` in the
/// page's own scheme, `/path`, `?query`, or a path relative to the
/// page's own directory, with dot segments removed by parse_url.
/// Anything else -- another scheme, a space, credentials, an
/// over-long address -- is refused by name, never repaired into a
/// different address.  A redirect or form may still not step down
/// from HTTPS to plain HTTP; render_response and start_form say so.
pub fn resolve_url(base: &Url, reference: &[u8]) -> Result<Url, &'static str> {
    let reference = reference.trim_ascii();
    let reference = &reference[..reference
        .iter()
        .position(|&b| b == b'#')
        .unwrap_or(reference.len())];
    if reference.is_empty() {
        return Err("the address was empty");
    }
    if reference.len() > 512 {
        return Err("the address is longer than 512 bytes");
    }
    if reference.iter().any(|&b| !(0x21..0x7f).contains(&b)) {
        return Err("the address has a space or a non-ASCII character");
    }
    // A scheme is a colon before any slash or query, spelled like
    // one.  `a:b` is a scheme by the same rule a real URL uses.
    let first = reference
        .iter()
        .position(|&b| b == b':' || b == b'/' || b == b'?');
    if let Some(i) = first.filter(|&i| reference[i] == b':') {
        let scheme = &reference[..i];
        if !scheme.is_empty()
            && scheme[0].is_ascii_alphabetic()
            && scheme
                .iter()
                .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        {
            if !scheme.eq_ignore_ascii_case(b"http")
                && !scheme.eq_ignore_ascii_case(b"https")
            {
                return Err("only http:// and https:// addresses are supported");
            }
            return parse_url(reference);
        }
    }
    let mut candidate = [0u8; 1024];
    let mut len = 0;
    let mut put = |bytes: &[u8]| {
        candidate[len..len + bytes.len()].copy_from_slice(bytes);
        len += bytes.len();
    };
    if reference.starts_with(b"//") {
        put(if base.https { b"https:".as_slice() } else { b"http:" });
        put(reference);
    } else {
        let (authority, authority_len) = canonical(base);
        // canonical is http(s)://host[:port]/path; the authority ends
        // where the base path begins.
        put(&authority[..authority_len - base.path_len]);
        let base_path = &base.path[..base.path_len];
        let base_path = &base_path[..base_path
            .iter()
            .position(|&b| b == b'?')
            .unwrap_or(base_path.len())];
        if reference[0] == b'/' {
            put(reference);
        } else if reference[0] == b'?' {
            put(base_path);
            put(reference);
        } else {
            let directory = base_path.iter().rposition(|&b| b == b'/').unwrap_or(0) + 1;
            put(&base_path[..directory]);
            put(reference);
        }
    }
    parse_url(&candidate[..len])
}

pub struct Page {
    pub code: u16,
    pub status: [u8; 80],
    pub status_len: usize,
    pub text_len: usize,
    /// Empty for an ordinary 2xx page; otherwise the exact limit or
    /// failure the window must show beside the status and byte count.
    pub note: &'static str,
    pub chunked: bool,
    /// The body arrived as one gzip Content-Encoding and was
    /// decoded and CRC-checked; the two byte counts are the wire
    /// body and the decoded body, for the status line and receipt.
    pub gzip: bool,
    pub encoded_bytes: usize,
    pub decoded_bytes: usize,
    /// Content-Length promised more than the closed reply carried.
    pub incomplete: bool,
    /// The rendered text filled the caller's buffer.
    pub text_truncated: bool,
    pub link_count: usize,
    /// More clickable links than MAX_LINKS; the rest are plain text.
    pub links_omitted: bool,
    /// A 301/302/303/307/308 whose Location resolved to this
    /// canonical plain-HTTP address.  Following it, counting hops
    /// and refusing loops is the caller's job.
    pub redirect: [u8; MAX_URL],
    pub redirect_len: usize,
    pub form: Option<Form>,
    /// Valid Set-Cookie lines of this reply, redirects included.
    /// The page's own <title>, for its tab; empty when it has none.
    pub title: [u8; 96],
    pub title_len: usize,
    pub cookies: [Cookie; 4],
    pub cookie_count: usize,
    pub cookies_dropped: usize,
    pub images: [ImageRef; MAX_IMAGE_CANDIDATES],
    pub image_count: usize,
    pub styles: [StyleSpan; MAX_STYLE_SPANS],
    pub style_count: usize,
    pub page_bg: u32,
    pub css_rules: usize,
    /// Counts only. Script contents and attributes do not leave the parser.
    pub scripts: ScriptSummary,
    /// Linked stylesheets the caller may fetch (same scheme rules
    /// as pictures) and render the page again with.
    pub sheets: [[u8; MAX_URL]; MAX_STYLESHEETS],
    pub sheet_lens: [usize; MAX_STYLESHEETS],
    pub sheet_count: usize,
}

/// Read-only metadata about script elements encountered by the static parser.
/// These are observations, not an execution or fetch list.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScriptSummary {
    pub count: usize,
    pub with_src: usize,
    pub with_type: usize,
    pub body_bytes: usize,
    pub unclosed: usize,
    pub classic: usize,
    pub module: usize,
    pub import_map: usize,
    pub speculation_rules: usize,
    pub data_or_unknown: usize,
}

struct Text<'a> {
    out: &'a mut [u8],
    len: usize,
    space: bool,
    overflow: bool,
}

impl Text<'_> {
    fn raw(&mut self, b: u8) {
        if self.len < self.out.len() {
            self.out[self.len] = b;
            self.len += 1;
        } else {
            self.overflow = true;
        }
    }

    fn flush_space(&mut self) {
        if self.space && self.len > 0 && self.out[self.len - 1] != b'\n' {
            self.raw(b' ');
        }
        self.space = false;
    }

    fn byte(&mut self, b: u8) {
        self.flush_space();
        self.raw(b);
    }

    fn bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if b == b'\n' {
                self.newlines(1);
            } else if b == b' ' {
                self.space = true;
            } else {
                self.byte(b);
            }
        }
    }

    /// List indentation, which the space-collapsing path would eat.
    fn indent(&mut self, spaces: usize) {
        self.space = false;
        if self.len > 0 {
            for _ in 0..spaces {
                self.raw(b' ');
            }
        }
    }

    fn newlines(&mut self, wanted: usize) {
        self.space = false;
        while self.len > 0 && self.out[self.len - 1] == b' ' {
            self.len -= 1;
        }
        if self.len == 0 {
            return;
        }
        let have = self.out[..self.len]
            .iter()
            .rev()
            .take_while(|&&b| b == b'\n')
            .count();
        for _ in have..wanted.min(2) {
            self.raw(b'\n');
        }
    }

    fn finish(mut self) -> (usize, bool) {
        while self.len > 0 && matches!(self.out[self.len - 1], b' ' | b'\n') {
            self.len -= 1;
        }
        (self.len, self.overflow)
    }
}

/// One strict UTF-8 character: (code point, bytes).  Overlong
/// forms, surrogates and stray continuations are damage, not text.
pub fn decode_utf8(bytes: &[u8]) -> Option<(u32, usize)> {
    let first = *bytes.first()?;
    let (len, mut cp, min) = match first {
        0x00..=0x7f => return Some((u32::from(first), 1)),
        0xc2..=0xdf => (2, u32::from(first & 0x1f), 0x80),
        0xe0..=0xef => (3, u32::from(first & 0x0f), 0x800),
        0xf0..=0xf4 => (4, u32::from(first & 0x07), 0x10000),
        _ => return None,
    };
    if bytes.len() < len {
        return None;
    }
    for &b in &bytes[1..len] {
        if !(0x80..0xc0).contains(&b) {
            return None;
        }
        cp = cp * 64 + u32::from(b & 0x3f);
    }
    (cp >= min && cp <= 0x10_ffff && !(0xd800..0xe000).contains(&cp)).then_some((cp, len))
}

fn arabic_cp(cp: u32) -> bool {
    (0x0600..=0x06ff).contains(&cp) || (0xfe70..=0xfefc).contains(&cp)
}

/// Printable ASCII and Arabic UTF-8 only: what the page font and
/// shaping code can honestly draw.
fn text_ok(bytes: &[u8]) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        match decode_utf8(&bytes[i..]) {
            Some((cp, n)) if (0x20..0x7f).contains(&cp) || arabic_cp(cp) => i += n,
            _ => return false,
        }
    }
    true
}

impl Text<'_> {
    /// Arabic stays logical UTF-8 for the shaping code; a script
    /// the font does not hold is one '?', never raw bytes.
    fn codepoint(&mut self, cp: u32) {
        if cp == 0xfeff || (0x200b..=0x200f).contains(&cp) {
            return;
        }
        if arabic_cp(cp) {
            if let Some(ch) = char::from_u32(cp) {
                let mut buf = [0u8; 4];
                self.flush_space();
                for &b in ch.encode_utf8(&mut buf).as_bytes() {
                    self.raw(b);
                }
                return;
            }
        }
        self.byte(if (0x20..0x7f).contains(&cp) { cp as u8 } else { b'?' });
    }
}

fn entity(name: &[u8]) -> Option<u32> {
    let named: &[(&[u8], u8)] = &[
        (b"amp", b'&'),
        (b"lt", b'<'),
        (b"gt", b'>'),
        (b"quot", b'"'),
        (b"apos", b'\''),
        (b"nbsp", b' '),
        (b"mdash", b'-'),
        (b"ndash", b'-'),
        (b"hellip", b'.'),
        (b"rsquo", b'\''),
        (b"lsquo", b'\''),
        (b"rdquo", b'"'),
        (b"ldquo", b'"'),
        (b"laquo", b'<'),
        (b"raquo", b'>'),
        (b"bull", b'*'),
        (b"middot", b'.'),
        (b"deg", b'?'),
        (b"copy", b'?'),
        (b"reg", b'?'),
        (b"trade", b'?'),
        (b"euro", b'?'),
        (b"pound", b'?'),
    ];
    if let Some(&(_, b)) = named.iter().find(|&&(n, _)| name.eq_ignore_ascii_case(n)) {
        return Some(u32::from(b));
    }
    let digits = name.strip_prefix(b"#")?;
    let (digits, radix) = match digits
        .strip_prefix(b"x")
        .or_else(|| digits.strip_prefix(b"X"))
    {
        Some(hex) => (hex, 16),
        None => (digits, 10),
    };
    if digits.is_empty() || digits.len() > 6 {
        return None;
    }
    let mut value = 0u32;
    for &d in digits {
        value = value * radix + (d as char).to_digit(radix)?;
        if value > 0x10_ffff {
            return Some(u32::from(b'?'));
        }
    }
    Some(match value {
        9 | 10 | 13 | 160 => u32::from(b' '),
        0 => u32::from(b'?'),
        _ => value,
    })
}

/// Decode the entities an attribute value may carry (`&amp;` in a
/// query above all) into a fixed buffer; None when it will not fit,
/// so an over-long href is dropped whole, never cut into another
/// address.
fn decode_entities(input: &[u8], out: &mut [u8]) -> Option<usize> {
    let (mut i, mut len) = (0, 0);
    while i < input.len() {
        let mut buf = [0u8; 4];
        let (bytes, next): (&[u8], usize) = if input[i] == b'&' {
            let rest = &input[i + 1..(i + 14).min(input.len())];
            match rest
                .iter()
                .position(|&b| b == b';')
                .and_then(|end| entity(&rest[..end]).map(|cp| (end, cp)))
            {
                Some((end, cp)) if (0x20..0x7f).contains(&cp) || arabic_cp(cp) => {
                    let n = char::from_u32(cp)?.encode_utf8(&mut buf).len();
                    (&buf[..n], i + end + 2)
                }
                Some((end, _)) => (b"?", i + end + 2),
                None => (b"&", i + 1),
            }
        } else {
            (&input[i..i + 1], i + 1)
        };
        if bytes.len() > out.len() - len {
            return None;
        }
        out[len..len + bytes.len()].copy_from_slice(bytes);
        len += bytes.len();
        i = next;
    }
    Some(len)
}

/// One attribute of a tag, by name, however it was quoted.  The tag
/// bytes are the inside of `<...>`, the name already measured.
fn attribute<'a>(inside: &'a [u8], name_len: usize, wanted: &[u8]) -> Option<&'a [u8]> {
    let mut i = name_len;
    while i < inside.len() {
        while i < inside.len() && (inside[i].is_ascii_whitespace() || inside[i] == b'/') {
            i += 1;
        }
        if i >= inside.len() {
            return None;
        }
        let start = i;
        while i < inside.len()
            && !inside[i].is_ascii_whitespace()
            && inside[i] != b'='
            && inside[i] != b'/'
        {
            i += 1;
        }
        let name = &inside[start..i];
        while i < inside.len() && inside[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = b"".as_slice();
        if i < inside.len() && inside[i] == b'=' {
            i += 1;
            while i < inside.len() && inside[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < inside.len() && matches!(inside[i], b'"' | b'\'') {
                let quote = inside[i];
                i += 1;
                let start = i;
                while i < inside.len() && inside[i] != quote {
                    i += 1;
                }
                value = &inside[start..i];
                i = (i + 1).min(inside.len());
            } else {
                let start = i;
                while i < inside.len() && !inside[i].is_ascii_whitespace() {
                    i += 1;
                }
                value = &inside[start..i];
            }
        }
        if name.eq_ignore_ascii_case(wanted) {
            return Some(value);
        }
        if name.is_empty() {
            i += 1; // a stray '=' must not spin the loop
        }
    }
    None
}

/// The `>` that ends a tag, respecting a quoted attribute value --
/// `title="a > b"` is one tag, not two.  A quote only opens after
/// `=`, so an apostrophe in bare text cannot swallow the tag.
fn tag_end(body: &[u8], at: usize) -> Option<usize> {
    let (mut quote, mut last) = (0u8, 0u8);
    for (i, &b) in body.iter().enumerate().skip(at + 1) {
        if quote != 0 {
            if b == quote {
                quote = 0;
            }
        } else if matches!(b, b'"' | b'\'') && last == b'=' {
            quote = b;
        } else if b == b'>' {
            return Some(i);
        }
        if !b.is_ascii_whitespace() {
            last = b;
        }
    }
    None
}

// Both the renderer and stylesheet prepass distinguish markup from a
// literal '<', as in "2 < 3". A comment or declaration isn't an element.
enum Markup {
    Literal,
    Skip(usize),
    Element { start: usize, end: usize, closing: bool },
    Incomplete,
}

fn markup(body: &[u8], at: usize) -> Markup {
    if body[at..].starts_with(b"<!--") {
        return body[at + 4..].windows(3).position(|w| w == b"-->")
            .map_or(Markup::Incomplete, |n| Markup::Skip(at + 7 + n));
    }
    let next = body.get(at + 1);
    if matches!(next, Some(b'!' | b'?')) {
        return tag_end(body, at).map_or(Markup::Incomplete, |end| Markup::Skip(end + 1));
    }
    let closing = next == Some(&b'/');
    let start = at + if closing { 2 } else { 1 };
    if !body.get(start).is_some_and(u8::is_ascii_alphabetic) {
        return Markup::Literal;
    }
    tag_end(body, at).map_or(Markup::Incomplete, |end| Markup::Element { start, end, closing })
}

// Names end at markup boundaries, not at punctuation inside a custom tag.
fn tag_name_len(inside: &[u8]) -> usize {
    inside.iter().position(|b| b.is_ascii_whitespace() || *b == b'/')
        .unwrap_or(inside.len())
}

// A closing tag needs a name boundary. A string like </script-data>
// inside a script cannot expose its remaining contents as page markup.
fn raw_close(body: &[u8], mut at: usize, name: &[u8]) -> Option<(usize, usize)> {
    while let Some(n) = find_ignore_case(&body[at..], b"</") {
        let start = at + n;
        let after = start + 2 + name.len();
        if starts_with_ignore_case(&body[start + 2..], name)
            && body.get(after).is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/')) {
            return tag_end(body, start).map(|end| (start, end + 1));
        }
        at = start + 2;
    }
    None
}

// Borrow from the decoded HTML only while the parser holds the reply.
// Attribute values are raw bytes, and a missing src differs from an
// empty one. No decoding, URL resolution, evaluation or fetch happens here.
struct ScriptElement<'a> {
    src: Option<&'a [u8]>,
    kind: Option<&'a [u8]>,
    language: Option<&'a [u8]>,
    body: &'a [u8],
    next: Option<usize>,
}

fn script_element<'a>(html: &'a [u8], start: usize, tag: &'a [u8]) -> ScriptElement<'a> {
    let close = raw_close(html, start, b"script");
    ScriptElement {
        src: attribute(tag, b"script".len(), b"src"),
        kind: attribute(tag, b"script".len(), b"type"),
        language: attribute(tag, b"script".len(), b"language"),
        body: &html[start..close.map_or(html.len(), |(end, _)| end)],
        next: close.map(|(_, next)| next),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ScriptKind { Classic, Module, ImportMap, SpeculationRules, DataOrUnknown }

fn javascript_essence(value: &[u8]) -> bool {
    // The MIME Sniffing Standard's whole-string matches. Parameters must
    // not turn a data block into JavaScript.
    const TYPES: &[&[u8]] = &[
        b"application/ecmascript", b"application/javascript", b"application/x-ecmascript",
        b"application/x-javascript", b"text/ecmascript", b"text/javascript",
        b"text/javascript1.0", b"text/javascript1.1", b"text/javascript1.2",
        b"text/javascript1.3", b"text/javascript1.4", b"text/javascript1.5",
        b"text/jscript", b"text/livescript", b"text/x-ecmascript", b"text/x-javascript",
    ];
    TYPES.iter().any(|kind| value.eq_ignore_ascii_case(kind))
}

// Classify literal attributes conservatively. The static parser does not
// have a lossless HTML attribute decoder; escaped/unknown values remain
// unknown instead of being guessed from the display text decoder.
fn script_kind(kind: Option<&[u8]>, language: Option<&[u8]>) -> ScriptKind {
    use ScriptKind::*;
    let Some(kind) = kind else {
        let lang = language.unwrap_or(b"");
        if lang.is_empty() { return Classic; }
        let mut mime = [0; 32];
        if lang.len() > mime.len() - 5 { return DataOrUnknown; }
        mime[..5].copy_from_slice(b"text/");
        mime[5..5 + lang.len()].copy_from_slice(lang);
        return if javascript_essence(&mime[..5 + lang.len()]) { Classic } else { DataOrUnknown };
    };
    // ASCII whitespace (TAB, LF, FF, CR, SP) is stripped for MIME types
    // only. The three reserved keywords are exact apart from case.
    let whitespace = |b: u8| matches!(b, b'\t' | b'\n' | 0x0c | b'\r' | b' ');
    let start = kind.iter().position(|&b| !whitespace(b)).unwrap_or(kind.len());
    let end = kind.iter().rposition(|&b| !whitespace(b)).map_or(start, |i| i + 1);
    if kind.is_empty() || javascript_essence(&kind[start..end]) { Classic }
    else if kind.eq_ignore_ascii_case(b"module") { Module }
    else if kind.eq_ignore_ascii_case(b"importmap") { ImportMap }
    else if kind.eq_ignore_ascii_case(b"speculationrules") { SpeculationRules }
    else { DataOrUnknown }
}

impl ScriptSummary {
    fn observe(&mut self, script: &ScriptElement<'_>) {
        self.count += 1;
        self.with_src += usize::from(script.src.is_some());
        self.with_type += usize::from(script.kind.is_some());
        self.body_bytes += script.body.len();
        self.unclosed += usize::from(script.next.is_none());
        match script_kind(script.kind, script.language) {
            ScriptKind::Classic => self.classic += 1,
            ScriptKind::Module => self.module += 1,
            ScriptKind::ImportMap => self.import_map += 1,
            ScriptKind::SpeculationRules => self.speculation_rules += 1,
            ScriptKind::DataOrUnknown => self.data_or_unknown += 1,
        }
    }
}

// Flow does not run scripts. Show authored noscript fallback in the page
// body, but keep noscript in an explicit head out of the text view and out
// of the stylesheet scan. Head metadata handling is not a full HTML DOM.
fn track_head(in_head: &mut bool, name: &[u8], closing: bool) {
    if name.eq_ignore_ascii_case(b"head") {
        *in_head = !closing;
    } else if name.eq_ignore_ascii_case(b"body") && !closing {
        *in_head = false;
    }
}

fn inert_body(name: &[u8], in_head: bool) -> bool {
    (in_head && name.eq_ignore_ascii_case(b"noscript"))
        || [b"script".as_slice(), b"svg", b"template", b"iframe", b"title",
            b"textarea", b"xmp", b"noembed", b"noframes"]
            .iter().any(|tag| name.eq_ignore_ascii_case(tag))
}

// A template contains a separate tree, unlike a raw-text element. Walk
// nested templates without recursion. Keep its stylesheet and contents
// off the visible page, including after the nested template closes.
fn inert_end(body: &[u8], mut at: usize, name: &[u8]) -> Option<usize> {
    if !name.eq_ignore_ascii_case(b"template") {
        return raw_close(body, at, name).map(|(_, next)| next);
    }
    let mut depth = 1usize;
    while let Some(n) = body[at..].iter().position(|&b| b == b'<') {
        at += n;
        match markup(body, at) {
            Markup::Literal => at += 1,
            Markup::Skip(next) => at = next,
            Markup::Incomplete => return None,
            Markup::Element { start, end, closing } => {
                let inside = &body[start..end];
                let tag = &inside[..tag_name_len(inside)];
                at = end + 1;
                if tag.eq_ignore_ascii_case(b"template") {
                    if closing {
                        depth -= 1;
                        if depth == 0 { return Some(at); }
                    } else {
                        depth += 1;
                    }
                } else if !closing && (inert_body(tag, false) || tag.eq_ignore_ascii_case(b"style")) {
                    at = raw_close(body, at, tag)?.1;
                }
            }
        }
    }
    None
}

// A CSS prepass must not turn apparent tags inside comments, quoted
// attributes, or script text into stylesheet rules. Scan markup once.
fn page_styles(body: &[u8], rules: &mut [CssRule; MAX_CSS_RULES], count: &mut usize) {
    let mut at = 0;
    let mut in_head = false;
    while let Some(n) = body[at..].iter().position(|&b| b == b'<') {
        at += n;
        let (start, end, closing) = match markup(body, at) {
            Markup::Literal => { at += 1; continue; }
            Markup::Skip(next) => { at = next; continue; }
            Markup::Element { start, end, closing } => (start, end, closing),
            Markup::Incomplete => break,
        };
        let inside = &body[start..end];
        let name = &inside[..tag_name_len(inside)];
        at = end + 1;
        track_head(&mut in_head, name, closing);
        if closing { continue; }
        let style = name.eq_ignore_ascii_case(b"style");
        if style {
            let Some((close, next)) = raw_close(body, at, name) else { break };
            parse_stylesheet(&body[at..close], rules, count);
            at = next;
        } else if inert_body(name, in_head) {
            let Some(next) = inert_end(body, at, name) else { break };
            at = next;
        }
    }
}

fn plain_text(body: &[u8], text: &mut Text) {
    let mut i = 0;
    while i < body.len() {
        let b = body[i];
        i += 1;
        match b {
            b'\r' => {}
            b'\n' => {
                text.space = false;
                if text.len > 0 {
                    text.raw(b'\n');
                }
            }
            b'\t' => text.space = true,
            0x20..=0x7e => {
                if b == b' ' && text.space {
                    // One separator is enough in a wrapped text view.
                } else if b == b' ' {
                    text.space = true;
                } else {
                    text.byte(b);
                }
            }
            0x80..=0xff => match decode_utf8(&body[i - 1..]) {
                Some((cp, n)) => {
                    text.codepoint(cp);
                    i += n - 1;
                }
                None => text.byte(b'?'),
            },
            _ => {}
        }
    }
}


fn field_name_ok(name: &[u8]) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name.iter().all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'[' | b']'))
}

fn attr_text(inside: &[u8], name_len: usize, wanted: &[u8], out: &mut [u8]) -> Option<usize> {
    decode_entities(attribute(inside, name_len, wanted)?, out)
}

/// Begin one form.  The boolean is "already unusable": not GET, or
/// an action this browser cannot fetch.  An unusable form is still
/// tracked to its close so its fields never leak into the next one.
fn start_form(inside: &[u8], name_len: usize, base: &Url) -> (Form, bool) {
    let mut form = NO_FORM;
    let method = attribute(inside, name_len, b"method").unwrap_or(b"get");
    form.post = method.trim_ascii().eq_ignore_ascii_case(b"post");
    let enctype = attribute(inside, name_len, b"enctype").unwrap_or(b"application/x-www-form-urlencoded");
    let mut bad = !(form.post || method.trim_ascii().eq_ignore_ascii_case(b"get"))
        || !enctype.trim_ascii().eq_ignore_ascii_case(b"application/x-www-form-urlencoded");
    let mut raw = [0u8; 320];
    let action = match attr_text(inside, name_len, b"action", &mut raw) {
        Some(n) if !raw[..n].trim_ascii().is_empty() => {
            resolve_url(base, raw[..n].trim_ascii()).ok()
        }
        Some(_) | None if attribute(inside, name_len, b"action").is_none_or(|a| a.trim_ascii().is_empty()) => {
            Some(*base)
        }
        _ => None,
    };
    match action.filter(|url| !base.https || url.https) {
        Some(url) => {
            let (bytes, n) = canonical(&url);
            form.action = bytes;
            form.action_len = n;
        }
        None => bad = true,
    }
    (form, bad)
}

fn add_hidden(form: &mut Form, name: &[u8], value: &[u8]) -> bool {
    if form.hidden_count == form.hidden.len() || !field_name_ok(name) || value.len() > 96 || !text_ok(value) {
        return false;
    }
    let h = &mut form.hidden[form.hidden_count];
    h.name[..name.len()].copy_from_slice(name);
    h.name_len = name.len();
    h.value[..value.len()].copy_from_slice(value);
    h.value_len = value.len();
    form.hidden_count += 1;
    true
}

/// One input of the form being tracked; false makes the whole form
/// unusable rather than submitting a subset of what the site asked.
fn form_input(form: &mut Form, inside: &[u8], name_len: usize) -> bool {
    if attribute(inside, name_len, b"disabled").is_some() {
        return true; // disabled controls send nothing
    }
    let kind = attribute(inside, name_len, b"type").unwrap_or(b"text");
    let kind = kind.trim_ascii();
    let (mut name, mut value) = ([0u8; 64], [0u8; 160]);
    let name_len_v = attr_text(inside, name_len, b"name", &mut name).unwrap_or(0);
    let value_len = match attribute(inside, name_len, b"value") {
        Some(_) => match attr_text(inside, name_len, b"value", &mut value) {
            Some(n) => n,
            None => return false,
        },
        None => 0,
    };
    let (name, value) = (&name[..name_len_v], &value[..value_len]);
    if kind.eq_ignore_ascii_case(b"hidden") {
        return name.is_empty() || add_hidden(form, name, value);
    }
    if kind.is_empty() || kind.eq_ignore_ascii_case(b"text") || kind.eq_ignore_ascii_case(b"search") {
        if form.field_len > 0 || !field_name_ok(name) || value.len() > 96 || !text_ok(value) {
            return false;
        }
        form.field[..name.len()].copy_from_slice(name);
        form.field_len = name.len();
        form.initial[..value.len()].copy_from_slice(value);
        form.initial_len = value.len();
        let mut ph = [0u8; 64];
        if let Some(n) = attr_text(inside, name_len, b"placeholder", &mut ph) {
            if text_ok(&ph[..n]) {
                form.placeholder = ph;
                form.placeholder_len = n;
            }
        }
        return true;
    }
    if kind.eq_ignore_ascii_case(b"submit") {
        if !value.is_empty() && value.len() <= 32 && text_ok(value) {
            form.label[..value.len()].copy_from_slice(value);
            form.label_len = value.len();
        }
        return name.is_empty() || add_hidden(form, name, value);
    }
    // Buttons and resets send nothing; every data control beyond
    // the one search field (password above all) refuses the form.
    kind.eq_ignore_ascii_case(b"button") || kind.eq_ignore_ascii_case(b"reset")
}

/// The address a GET form really submits: the action with its old
/// query replaced, the search field and hidden fields percent-
/// encoded as UTF-8 (an Arabic query travels as Arabic).
fn encode_fields(form: &Form, query: &[u8], out: &mut [u8], n: &mut usize, first_sep: &[u8]) -> bool {
    fn put(out: &mut [u8], n: &mut usize, bytes: &[u8]) -> bool {
        if bytes.len() > out.len() - *n { return false; }
        out[*n..*n+bytes.len()].copy_from_slice(bytes); *n += bytes.len(); true
    }
    let mut ok = true;
    let mut first = true;
    let pair = |out: &mut [u8], n: &mut usize, name: &[u8], value: &[u8], first: bool| -> bool {
        let mut ok = put(out, n, if first { first_sep } else { b"&" });
        for (at, part) in [name, value].into_iter().enumerate() {
            if at == 1 { ok &= put(out, n, b"="); }
            for &b in part {
                ok &= match b {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => put(out,n,&[b]),
                    b' ' => put(out,n,b"+"),
                    _ => { const HEX:&[u8;16]=b"0123456789ABCDEF";
                           put(out,n,&[b'%',HEX[(b/16) as usize],HEX[(b%16) as usize]]) }
                };
            }
        }
        ok
    };
    ok &= pair(out, n, &form.field[..form.field_len], query, first); first = false;
    for h in &form.hidden[..form.hidden_count] {
        ok &= pair(out, n, &h.name[..h.name_len], &h.value[..h.value_len], first);
    }
    ok
}

pub fn form_url(form: &Form, query: &[u8]) -> Result<([u8; MAX_URL], usize), &'static str> {
    let action = &form.action[..form.action_len];
    let action = &action[..action.iter().position(|&b| b == b'?').unwrap_or(action.len())];
    let mut out = [0u8; MAX_URL];
    out[..action.len()].copy_from_slice(action);
    let mut n = action.len();
    if encode_fields(form, query, &mut out, &mut n, b"?") { Ok((out,n)) }
    else { Err("the search address is longer than 512 bytes; shorten the search") }
}

/// A simple POST form's urlencoded body.  The form was already
/// refused whole if it held a password, file, select, textarea or
/// a second data field, so this is one typed field and its hidden
/// companions, never a login.
pub fn form_body(form: &Form, query: &[u8]) -> Result<([u8; 768], usize), &'static str> {
    let mut out = [0u8; 768]; let mut n = 0;
    if encode_fields(form, query, &mut out, &mut n, b"") { Ok((out,n)) }
    else { Err("the form is longer than 768 bytes; it was not sent") }
}

/// The picture address an <img> really names: `src`, a lazy
/// `data-src`, or the `srcset` candidate nearest the drawn width.
/// Entities are decoded after choosing, so a long srcset never has
/// to fit one small buffer whole.
fn image_source(inside: &[u8], name_len: usize) -> Option<([u8; 512], usize)> {
    let mut chosen: Option<&[u8]> = attribute(inside, name_len, b"src")
        .filter(|v| !v.trim_ascii().is_empty() && !starts_with_ignore_case(v.trim_ascii(), b"data:"))
        .or_else(|| attribute(inside, name_len, b"data-src"));
    if chosen.is_none() {
        if let Some(set) = attribute(inside, name_len, b"srcset") {
            let (mut best, mut best_w) = (None, 0usize);
            for part in set.split(|&b| b == b',') {
                let part = part.trim_ascii();
                if part.is_empty() { continue; }
                let split = part.iter().position(|&b| b == b' ' || b == b'\t').unwrap_or(part.len());
                let (url, desc) = (&part[..split], part[split..].trim_ascii());
                let w = desc.strip_suffix(b"w")
                    .filter(|d| !d.is_empty() && d.iter().all(u8::is_ascii_digit))
                    .map(|d| d.iter().fold(0usize, |n, &c| n * 10 + (c - b'0') as usize))
                    .unwrap_or(0);
                let better = match (best, w) {
                    (None, _) => true,
                    (_, 0) => false,
                    _ if best_w == 0 => true,
                    _ if best_w < IMAGE_WIDTH => w > best_w,
                    _ => w >= IMAGE_WIDTH && w < best_w,
                };
                if better { best = Some(url); best_w = w; }
            }
            chosen = best;
        }
    }
    let mut out = [0u8; 512];
    let n = decode_entities(chosen?.trim_ascii(), &mut out)?;
    (n > 0).then_some((out, n))
}

// ---- bounded CSS: colour, background, alignment, weight, hiding ----
//
// Simple selectors only (element, .class, #id, element.class,
// element#id, *), from <style> elements, up to two linked sheets
// the caller fetched, and inline style attributes, with real
// specificity order and inheritance of colour/alignment/weight.
// Descendant/pseudo/attribute selectors, @media and every layout
// property are skipped, never guessed: Flow's page is still one
// readable column, now in the site's own colours where it said so.

#[derive(Clone, Copy, Default)]
struct Decl { fg: u32, bg: u32, align: u8, bold: u8, underline: u8, hidden: u8 }

#[derive(Clone, Copy)]
struct CssRule {
    elem: [u8; 16], elem_len: usize, key: [u8; 32], key_len: usize,
    kind: u8, // 0 element only, 1 class, 2 id
    spec: u8, decl: Decl,
}
const NO_RULE: CssRule = CssRule { elem: [0;16], elem_len: 0, key: [0;32], key_len: 0,
    kind: 0, spec: 0, decl: Decl { fg:0,bg:0,align:0,bold:0,underline:0,hidden:0 } };

fn css_color(value: &[u8]) -> Option<u32> {
    let v = value.trim_ascii();
    let v = if v.len() > 10 && v[v.len()-10..].eq_ignore_ascii_case(b"!important") {
        v[..v.len()-10].trim_ascii()
    } else { v };
    if v.eq_ignore_ascii_case(b"transparent") || v.eq_ignore_ascii_case(b"inherit")
        || v.eq_ignore_ascii_case(b"initial") || v.eq_ignore_ascii_case(b"currentcolor") {
        return None;
    }
    if v.first() == Some(&b'#') {
        let h = &v[1..];
        if !h.iter().all(u8::is_ascii_hexdigit) { return None; }
        let n = |b: &[u8]| b.iter().fold(0u32, |a,&c| a*16 + (c as char).to_digit(16).unwrap_or(0));
        return match h.len() {
            3 | 4 => Some(0x0100_0000 | (n(&h[0..1])*17)<<16 | (n(&h[1..2])*17)<<8 | n(&h[2..3])*17),
            6 => Some(0x0100_0000 | n(h)),
            8 if n(&h[6..8]) > 0 => Some(0x0100_0000 | n(&h[..6])),
            _ => None,
        };
    }
    if starts_with_ignore_case(v, b"rgb") {
        // rgb()/rgba(), comma or space separated, bytes or percents.
        let mut parts = [0u32; 3]; let mut count = 0; let mut i = 0;
        while i < v.len() && count < 3 {
            if v[i].is_ascii_digit() {
                let start = i; let mut n = 0u32;
                while i < v.len() && v[i].is_ascii_digit() { n = n*10 + (v[i]-b'0') as u32; i += 1; }
                let _ = start;
                if v.get(i) == Some(&b'%') { n = n.min(100) * 255 / 100; i += 1; }
                parts[count] = n.min(255); count += 1;
                // A decimal alpha after the third part is not a part.
                while i < v.len() && (v[i] == b'.' ) { i += 1; while i < v.len() && v[i].is_ascii_digit() { i += 1; } }
            } else { i += 1; }
        }
        return (count == 3).then_some(0x0100_0000 | parts[0]<<16 | parts[1]<<8 | parts[2]);
    }
    const NAMED: &[(&[u8], u32)] = &[
        (b"black",0x000000),(b"white",0xffffff),(b"red",0xff0000),(b"green",0x008000),
        (b"blue",0x0000ff),(b"yellow",0xffff00),(b"orange",0xffa500),(b"purple",0x800080),
        (b"pink",0xffc0cb),(b"brown",0xa52a2a),(b"gray",0x808080),(b"grey",0x808080),
        (b"silver",0xc0c0c0),(b"maroon",0x800000),(b"navy",0x000080),(b"teal",0x008080),
        (b"olive",0x808000),(b"lime",0x00ff00),(b"aqua",0x00ffff),(b"cyan",0x00ffff),
        (b"magenta",0xff00ff),(b"gold",0xffd700),(b"beige",0xf5f5dc),(b"ivory",0xfffff0),
        (b"coral",0xff7f50),(b"salmon",0xfa8072),(b"khaki",0xf0e68c),(b"indigo",0x4b0082),
        (b"violet",0xee82ee),(b"turquoise",0x40e0d0),(b"crimson",0xdc143c),(b"darkblue",0x00008b),
        (b"darkgreen",0x006400),(b"darkred",0x8b0000),(b"darkgray",0xa9a9a9),(b"darkgrey",0xa9a9a9),
        (b"lightblue",0xadd8e6),(b"lightgreen",0x90ee90),(b"lightgray",0xd3d3d3),(b"lightgrey",0xd3d3d3),
        (b"whitesmoke",0xf5f5f5),(b"royalblue",0x4169e1),(b"steelblue",0x4682b4),(b"seagreen",0x2e8b57),
    ];
    NAMED.iter().find(|(n,_)| v.eq_ignore_ascii_case(n)).map(|(_,c)| 0x0100_0000 | c)
}

fn parse_decls(text: &[u8], d: &mut Decl) {
    for part in text.split(|&b| b == b';') {
        let Some(at) = part.iter().position(|&b| b == b':') else { continue };
        let (prop, value) = (part[..at].trim_ascii(), part[at+1..].trim_ascii());
        let is = |w: &[u8]| prop.eq_ignore_ascii_case(w);
        let word = value.split(|b: &u8| b.is_ascii_whitespace()).next().unwrap_or(b"");
        if is(b"color") { if let Some(c) = css_color(value) { d.fg = c; } }
        else if is(b"background-color") { if let Some(c) = css_color(value) { d.bg = c; } }
        else if is(b"background") {
            // The colour inside a shorthand, if it plainly has one;
            // images and gradients are not this and stay unpainted.
            if !contains_ignore_case(value, b"url(") && !contains_ignore_case(value, b"gradient") {
                if let Some(c) = css_color(value)
                    .or_else(|| value.split(|b: &u8| b.is_ascii_whitespace()).find_map(css_color)) {
                    d.bg = c;
                }
            }
        }
        else if is(b"text-align") {
            d.align = if word.eq_ignore_ascii_case(b"left") || word.eq_ignore_ascii_case(b"start") { 1 }
                else if word.eq_ignore_ascii_case(b"center") { 2 }
                else if word.eq_ignore_ascii_case(b"right") || word.eq_ignore_ascii_case(b"end") { 3 }
                else { d.align };
        }
        else if is(b"font-weight") {
            d.bold = if word.eq_ignore_ascii_case(b"bold") || word.eq_ignore_ascii_case(b"bolder")
                || matches!(word, b"600"|b"700"|b"800"|b"900") { 2 }
                else if word.eq_ignore_ascii_case(b"normal") || matches!(word, b"100"|b"200"|b"300"|b"400"|b"500") { 1 }
                else { d.bold };
        }
        else if is(b"display") { d.hidden = if word.eq_ignore_ascii_case(b"none") { 1 } else { 2 }; }
        else if is(b"visibility") {
            if word.eq_ignore_ascii_case(b"hidden") || word.eq_ignore_ascii_case(b"collapse") { d.hidden = 1; }
        }
        else if is(b"text-decoration") || is(b"text-decoration-line") {
            d.underline = if contains_ignore_case(value, b"underline") { 2 } else { 1 };
        }
    }
}

fn decl_empty(d: &Decl) -> bool {
    d.fg == 0 && d.bg == 0 && d.align == 0 && d.bold == 0 && d.underline == 0 && d.hidden == 0
}

fn parse_stylesheet(css: &[u8], rules: &mut [CssRule; MAX_CSS_RULES], count: &mut usize) {
    let mut i = 0;
    while i < css.len() && *count < MAX_CSS_RULES {
        if css[i..].starts_with(b"/*") {
            i = css[i+2..].windows(2).position(|w| w == b"*/").map_or(css.len(), |e| i+2+e+2);
            continue;
        }
        let Some(open) = css[i..].iter().position(|&b| b == b'{' || b == b';') else { break };
        let open = i + open;
        if css[open] == b';' { i = open + 1; continue; } // @import and strays
        let selector = &css[i..open];
        // The matching close, nesting counted so @media is skipped whole.
        let (mut depth, mut j) = (0i32, open);
        while j < css.len() {
            match css[j] { b'{' => depth += 1, b'}' => { depth -= 1; if depth == 0 { break; } } _ => {} }
            j += 1;
        }
        if j >= css.len() { break; }
        let body = &css[open+1..j];
        i = j + 1;
        if selector.trim_ascii().first() == Some(&b'@') { continue; }
        let mut decl = Decl::default();
        parse_decls(body, &mut decl);
        if decl_empty(&decl) { continue; }
        for one in selector.split(|&b| b == b',') {
            if *count >= MAX_CSS_RULES { break; }
            let one = one.trim_ascii();
            // One simple selector or nothing: a descendant, pseudo
            // or attribute selector is skipped, not approximated.
            if one.is_empty() || one.iter().any(|b| b.is_ascii_whitespace()
                || matches!(b, b'>'|b'+'|b'~'|b':'|b'['|b']'|b'('|b')'|b'='|b'"'|b'\'')) { continue; }
            let (mut rule, rest) = (NO_RULE, one);
            rule.decl = decl;
            let cut = rest.iter().position(|&b| b == b'.' || b == b'#').unwrap_or(rest.len());
            let (elem, tail) = (&rest[..cut], &rest[cut..]);
            if elem != b"*" {
                if elem.len() > 16 || !elem.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'-') { continue; }
                rule.elem[..elem.len()].copy_from_slice(elem); rule.elem_len = elem.len();
            }
            if !tail.is_empty() {
                let key = &tail[1..];
                if key.is_empty() || key.len() > 32
                    || !key.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-'|b'_')) { continue; }
                rule.kind = if tail[0] == b'.' { 1 } else { 2 };
                rule.key[..key.len()].copy_from_slice(key); rule.key_len = key.len();
            }
            if rule.elem_len == 0 && rule.key_len == 0 && elem != b"*" { continue; }
            rule.spec = match (rule.kind, rule.elem_len > 0) {
                (2, true) => 5, (2, false) => 4, (1, true) => 3,
                (1, false) => 2, (_, true) => 1, _ => 0,
            };
            rules[*count] = rule; *count += 1;
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Eff { fg: u32, bg: u32, align: u8, bold: bool, underline: bool, hidden: bool }

fn apply_decl(e: &mut Eff, d: &Decl) {
    if d.fg != 0 { e.fg = d.fg; }
    if d.bg != 0 { e.bg = d.bg; }
    if d.align != 0 { e.align = d.align; }
    if d.bold != 0 { e.bold = d.bold == 2; }
    if d.underline != 0 { e.underline = d.underline == 2; }
    if d.hidden != 0 { e.hidden = d.hidden == 1; }
}

/// HTML to readable Latin and Arabic text and clickable links.  Headings keep
/// a `#` marker, ordered lists their real numbers, nesting its
/// indent, table cells their separators, an image its alt text --
/// structure the one text font can honestly carry, no layout
/// pretended.  A link is kept only when its href resolves to a
/// HTTP or HTTPS address this browser can fetch; another scheme,
/// a fragment or an over-long address stays plain text.
struct HtmlOut {
    link_count: usize, links_omitted: bool, form: Option<Form>,
    title: [u8; 96], title_len: usize,
    images: [ImageRef; MAX_IMAGE_CANDIDATES], image_count: usize,
    styles: [StyleSpan; MAX_STYLE_SPANS], style_count: usize,
    page_bg: u32, css_rules: usize, scripts: ScriptSummary,
    sheets: [[u8; MAX_URL]; MAX_STYLESHEETS], sheet_lens: [usize; MAX_STYLESHEETS],
    sheet_count: usize,
}

fn html_text(
    body: &[u8],
    base: &Url,
    external_css: &[u8],
    text: &mut Text,
    links: &mut [Link; MAX_LINKS],
) -> HtmlOut {
    let (mut link_count, mut links_omitted) = (0, false);
    let mut anchor: Option<(usize, [u8; MAX_URL], usize)> = None;
    let close_anchor = |text: &mut Text,
                        anchor: &mut Option<(usize, [u8; MAX_URL], usize)>,
                        links: &mut [Link; MAX_LINKS],
                        link_count: &mut usize,
                        links_omitted: &mut bool| {
        let Some((start, url, url_len)) = anchor.take() else {
            return;
        };
        let mut end = text.len;
        while end > start && matches!(text.out[end - 1], b' ' | b'\n') {
            end -= 1;
        }
        if end == start {
            text.bytes(b"[link]");
            end = text.len;
        }
        if end > start {
            if *link_count < MAX_LINKS {
                links[*link_count] = Link {
                    start,
                    end,
                    url,
                    url_len,
                };
                *link_count += 1;
            } else {
                *links_omitted = true;
            }
        }
    };
    let mut i = 0;
    let mut pre = 0usize;
    // -1 an unordered list, otherwise the items counted so far.
    let (mut lists, mut depth) = ([-1i16; 4], 0usize);
    let mut cells = 0usize;
    let mut found_form: Option<Form> = None;
    let mut title = [0u8; 96];
    let mut title_len = 0usize;
    let mut current_form: Option<(Form, bool)> = None;
    let mut images = [NO_IMAGE; MAX_IMAGE_CANDIDATES];
    let mut image_count = 0usize;
    // CSS first, whole: linked sheets the caller fetched, then
    // every <style> element wherever it sits, so a late sheet
    // still colours an early heading as a browser's would.
    let mut rules = [NO_RULE; MAX_CSS_RULES];
    let mut rule_count = 0usize;
    parse_stylesheet(external_css, &mut rules, &mut rule_count);
    page_styles(body, &mut rules, &mut rule_count);
    let mut scripts = ScriptSummary::default();
    let mut in_head = false;
    let mut styles = [NO_STYLE; MAX_STYLE_SPANS];
    let mut style_count = 0usize;
    let mut page_bg = 0u32;
    let mut sheets = [[0u8; MAX_URL]; MAX_STYLESHEETS];
    let mut sheet_lens = [0usize; MAX_STYLESHEETS];
    let mut sheet_count = 0usize;
    // The open elements, bounded: name, text start, effective style.
    #[derive(Clone, Copy)]
    struct Open { name: [u8; 16], len: usize, start: usize, eff: Eff, block: bool }
    let mut stack = [Open { name: [0;16], len: 0, start: 0, eff: Eff::default(), block: false }; 24];
    let mut depth_el = 0usize;
    macro_rules! emit_style { ($open:expr, $end:expr) => {{
        let o = $open;
        if !o.eff.hidden && $end > o.start && style_count < MAX_STYLE_SPANS
            && (o.eff.fg != 0 || o.eff.bg != 0 || o.eff.align != 0 || o.eff.bold || o.eff.underline) {
            styles[style_count] = StyleSpan { start: o.start, end: $end, fg: o.eff.fg,
                bg: o.eff.bg, align: o.eff.align, bold: o.eff.bold,
                underline: o.eff.underline, block: o.block };
            style_count += 1;
        }
    }} }
    while i < body.len() {
        if body[i] != b'<' && stack[..depth_el].iter().any(|o| o.eff.hidden) {
            i += 1; // display:none text is not page text
            continue;
        }
        match body[i] {
            b'<' => {
                let (start, end, closing) = match markup(body, i) {
                    Markup::Literal => {
                        if !stack[..depth_el].iter().any(|o| o.eff.hidden) { text.byte(b'<'); }
                        i += 1;
                        continue;
                    }
                    Markup::Skip(next) => { i = next; continue; }
                    Markup::Element { start, end, closing } => (start, end, closing),
                    Markup::Incomplete => break,
                };
                let inside = body[start..end].trim_ascii_end();
                i = end + 1;
                let name_len = tag_name_len(inside);
                let name = &inside[..name_len];
                let is = |wanted: &[u8]| name.eq_ignore_ascii_case(wanted);
                // The element stack and its CSS, before the text
                // handling below.  Skipped elements (script, style
                // and kin) are the chain's own business.
                track_head(&mut in_head, name, closing);
                let special = inert_body(name, in_head) || is(b"style");
                if !special && !name.is_empty() {
                    let was_hidden = stack[..depth_el].iter().any(|o| o.eff.hidden);
                    if closing {
                        if let Some(at) = (0..depth_el).rev()
                            .find(|&k| stack[k].name[..stack[k].len].eq_ignore_ascii_case(name)) {
                            while depth_el > at {
                                depth_el -= 1;
                                let o = stack[depth_el];
                                emit_style!(o, text.len);
                            }
                        }
                        if was_hidden { continue; }
                    } else {
                        if is(b"link") && sheet_count < MAX_STYLESHEETS && !was_hidden {
                            let rel = attribute(inside, name_len, b"rel").unwrap_or(b"");
                            if rel.split(|b: &u8| b.is_ascii_whitespace())
                                .any(|w| w.eq_ignore_ascii_case(b"stylesheet")) {
                                if let Some(href) = attribute(inside, name_len, b"href") {
                                    let mut decoded = [0u8; 320];
                                    if let Some(n) = decode_entities(href, &mut decoded) {
                                        if let Ok(url) = resolve_url(base, decoded[..n].trim_ascii()) {
                                            if !(base.https && !url.https) {
                                                let (u, n) = canonical(&url);
                                                sheets[sheet_count] = u;
                                                sheet_lens[sheet_count] = n;
                                                sheet_count += 1;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        let void = [b"br".as_slice(), b"hr", b"img", b"input", b"link",
                            b"meta", b"area", b"base", b"col", b"embed", b"source",
                            b"track", b"wbr"].iter().any(|w| is(w))
                            || inside.last() == Some(&b'/');
                        if !void && depth_el < stack.len() && name.len() <= 16 {
                            let parent = if depth_el > 0 { stack[depth_el-1].eff } else { Eff::default() };
                            let mut eff = Eff { fg: parent.fg, bg: 0, align: parent.align,
                                bold: parent.bold, underline: parent.underline, hidden: parent.hidden };
                            if is(b"b") || is(b"strong") { eff.bold = true; }
                            if is(b"u") { eff.underline = true; }
                            if is(b"center") { eff.align = 2; }
                            if attribute(inside, name_len, b"hidden").is_some() { eff.hidden = true; }
                            if let Some(c) = attribute(inside, name_len, b"bgcolor").and_then(css_color) { eff.bg = c; }
                            if let Some(c) = attribute(inside, name_len, b"color").and_then(css_color) { eff.fg = c; }
                            let classes = attribute(inside, name_len, b"class").unwrap_or(b"");
                            let id = attribute(inside, name_len, b"id").unwrap_or(b"");
                            for level in 0..=5u8 {
                                for rule in &rules[..rule_count] {
                                    if rule.spec != level { continue; }
                                    if rule.elem_len > 0
                                        && !rule.elem[..rule.elem_len].eq_ignore_ascii_case(name) { continue; }
                                    let key_ok = match rule.kind {
                                        1 => classes.split(|b: &u8| b.is_ascii_whitespace())
                                            .any(|c| c == &rule.key[..rule.key_len]),
                                        2 => id == &rule.key[..rule.key_len],
                                        _ => true,
                                    };
                                    if key_ok { apply_decl(&mut eff, &rule.decl); }
                                }
                            }
                            if let Some(inline) = attribute(inside, name_len, b"style") {
                                let mut d = Decl::default();
                                parse_decls(inline, &mut d);
                                apply_decl(&mut eff, &d);
                            }
                            if (is(b"body") || is(b"html")) && eff.bg != 0 { page_bg = eff.bg; }
                            let block = [b"p".as_slice(), b"div", b"section", b"article",
                                b"header", b"footer", b"main", b"nav", b"aside", b"figure",
                                b"figcaption", b"blockquote", b"li", b"ul", b"ol", b"table",
                                b"tr", b"td", b"th", b"pre", b"body", b"center", b"h1", b"h2",
                                b"h3", b"h4", b"h5", b"h6", b"dt", b"dd", b"summary"]
                                .iter().any(|w| is(w));
                            let mut open = Open { name: [0;16], len: name.len(),
                                start: text.len, eff, block };
                            open.name[..name.len()].copy_from_slice(name);
                            stack[depth_el] = open;
                            depth_el += 1;
                            if eff.hidden { continue; }
                        } else if was_hidden { continue; }
                    }
                }
                if is(b"title") && !closing {
                    // The tab's name, never page text: capture the
                    // first title whole (entities and Arabic too),
                    // bounded, and skip the element either way.
                    let (end, next) = raw_close(body, i, b"title").unwrap_or((body.len(), body.len()));
                    if title_len == 0 {
                        let mut t = Text { out: &mut title, len: 0, space: false, overflow: false };
                        let inner = &body[i..end];
                        let mut k = 0;
                        while k < inner.len() {
                            match inner[k] {
                                b'&' => {
                                    let rest = &inner[k + 1..(k + 14).min(inner.len())];
                                    match rest.iter().position(|&b| b == b';')
                                        .and_then(|e| entity(&rest[..e]).map(|cp| (e, cp)))
                                    {
                                        Some((e, 0x20)) => { t.space = true; k += e + 2; }
                                        Some((e, cp)) => { t.codepoint(cp); k += e + 2; }
                                        None => { t.byte(b'&'); k += 1; }
                                    }
                                }
                                b' ' | b'\n' | b'\t' | b'\r' => { t.space = true; k += 1; }
                                0x21..=0x7e => { t.byte(inner[k]); k += 1; }
                                0x80..=0xff => match decode_utf8(&inner[k..]) {
                                    Some((cp, n)) => { t.codepoint(cp); k += n; }
                                    None => { t.byte(b'?'); k += 1; }
                                },
                                _ => k += 1,
                            }
                        }
                        title_len = t.finish().0;
                        // A cut Arabic character is not a title tail.
                        while title_len > 0 && core::str::from_utf8(&title[..title_len]).is_err() {
                            title_len -= 1;
                        }
                    }
                    i = next;
                } else if !closing && is(b"script") {
                    let script = script_element(body, i, inside);
                    scripts.observe(&script);
                    let Some(next) = script.next else { break };
                    i = next;
                } else if !closing && special {
                    // Even though its contents stay out of the text view, a
                    // textarea still makes this form unsupported. Do not offer
                    // to submit only the fields that fit the simple form UI.
                    if is(b"textarea") {
                        if let Some((_, bad)) = &mut current_form { *bad = true; }
                    }
                    // An unclosed skipped element stays inert to the end of the reply.
                    let Some(next) = inert_end(body, i, name) else { break };
                    i = next;
                } else if is(b"a") {
                    if closing {
                        close_anchor(
                            text,
                            &mut anchor,
                            links,
                            &mut link_count,
                            &mut links_omitted,
                        );
                    } else if anchor.is_none() && inside.last() != Some(&b'/') {
                        if let Some(href) = attribute(inside, name_len, b"href") {
                            let mut decoded = [0u8; 320];
                            if let Some(len) = decode_entities(href, &mut decoded) {
                                let href = decoded[..len].trim_ascii();
                                if !href.is_empty() && href[0] != b'#' {
                                    if let Ok(url) = resolve_url(base, href) {
                                        text.flush_space();
                                        let (url, url_len) = canonical(&url);
                                        anchor = Some((text.len, url, url_len));
                                    }
                                }
                            } else {
                                links_omitted = true;
                            }
                        }
                    }
                } else if is(b"br") {
                    text.newlines(1);
                } else if is(b"hr") {
                    text.newlines(2);
                    text.bytes(b"---");
                    text.newlines(2);
                } else if is(b"ul") || is(b"ol") {
                    if closing {
                        depth = depth.saturating_sub(1);
                        text.newlines(if depth == 0 { 2 } else { 1 });
                    } else {
                        text.newlines(if depth == 0 { 2 } else { 1 });
                        if depth < lists.len() {
                            lists[depth] = if is(b"ol") { 0 } else { -1 };
                            depth += 1;
                        }
                    }
                } else if is(b"li") && !closing {
                    text.newlines(1);
                    text.indent(depth.saturating_sub(1) * 2);
                    if depth > 0 && lists[depth - 1] >= 0 {
                        lists[depth - 1] = lists[depth - 1].saturating_add(1);
                        let mut number = lists[depth - 1] as u16;
                        let (mut reversed, mut count) = ([0u8; 5], 0);
                        while number > 0 {
                            reversed[count] = b'0' + (number % 10) as u8;
                            number /= 10;
                            count += 1;
                        }
                        for k in 0..count {
                            text.byte(reversed[count - 1 - k]);
                        }
                        text.bytes(b". ");
                    } else {
                        text.bytes(b"- ");
                    }
                } else if is(b"img") && !closing {
                    let mut alt = [0u8; 96];
                    let alt_len = attribute(inside, name_len, b"alt")
                        .and_then(|value| decode_entities(value, &mut alt))
                        .unwrap_or(0);
                    let alt = alt[..alt_len].trim_ascii();
                    // A PNG/JPEG candidate gets its own marker line in
                    // place; a format Flow cannot draw yet, a mixed
                    // plain-HTTP picture on an HTTPS page, or one
                    // past the candidate bound keeps its alt text
                    // and is never fetched behind the user's back.
                    let candidate = (image_count < MAX_IMAGE_CANDIDATES)
                        .then(|| image_source(inside, name_len)).flatten()
                        .and_then(|(src, n)| resolve_url(base, &src[..n]).ok())
                        .filter(|u| !(base.https && !u.https))
                        .filter(|u| {
                            let path = &u.path[..u.path_len];
                            let path = &path[..path.iter().position(|&b| b == b'?').unwrap_or(path.len())];
                            ![b".webp".as_slice(), b".svg", b".avif", b".ico"]
                                .iter().any(|e| path.len() >= e.len() && path[path.len()-e.len()..].eq_ignore_ascii_case(e))
                        });
                    if let Some(url) = candidate.filter(|_| text.len + 8 <= text.out.len()) {
                        text.newlines(2);
                        let marker = text.len;
                        for b in [1u8, b'I', b'0' + image_count as u8, b'?'] { text.raw(b); }
                        let (url, url_len) = canonical(&url);
                        images[image_count] = ImageRef { url, url_len, marker };
                        image_count += 1;
                        text.newlines(1);
                        if !alt.is_empty() {
                            let mut at = 0;
                            while at < alt.len() {
                                match decode_utf8(&alt[at..]) {
                                    Some((0x20, n)) => { text.space = true; at += n; }
                                    Some((cp, n)) => { text.codepoint(cp); at += n; }
                                    None => at += 1,
                                }
                            }
                            text.newlines(2);
                        }
                    } else {
                        text.space = true;
                        if alt.is_empty() {
                            text.bytes(b"[image]");
                        } else {
                            text.bytes(b"[image: ");
                            let mut at = 0;
                            while at < alt.len() {
                                match decode_utf8(&alt[at..]) {
                                    Some((0x20, n)) => { text.space = true; at += n; }
                                    Some((cp, n)) => { text.codepoint(cp); at += n; }
                                    None => at += 1,
                                }
                            }
                            text.space = false;
                            text.byte(b']');
                        }
                        text.space = true;
                    }
                } else if is(b"form") {
                    text.newlines(2);
                    if closing {
                        if let Some((form, bad)) = current_form.take() {
                            if !bad && form.field_len > 0 && found_form.is_none() {
                                found_form = Some(form);
                            }
                        }
                    } else if current_form.is_none() {
                        current_form = Some(start_form(inside, name_len, base));
                    }
                } else if is(b"select") && !closing {
                    if let Some((_, bad)) = &mut current_form {
                        *bad = true;
                    }
                } else if is(b"input") && !closing {
                    match &mut current_form {
                        Some((form, bad)) => {
                            if !form_input(form, inside, name_len) {
                                *bad = true;
                            }
                        }
                        None => {
                            text.space = true;
                            text.bytes(b"[form field]");
                            text.space = true;
                        }
                    }
                } else if is(b"pre") {
                    pre = if closing {
                        pre.saturating_sub(1)
                    } else {
                        pre + 1
                    };
                    text.newlines(2);
                } else if (1..=6).any(|n| {
                    name.len() == 2 && name[0].eq_ignore_ascii_case(&b'h') && name[1] == b'0' + n
                }) {
                    text.newlines(2);
                    if !closing {
                        let marks = match name[1] {
                            b'1' => b"# ".as_slice(),
                            b'2' => b"## ",
                            _ => b"### ",
                        };
                        text.bytes(marks);
                    }
                } else if is(b"blockquote") {
                    text.newlines(2);
                    if !closing {
                        text.bytes(b"> ");
                    }
                } else if is(b"tr") {
                    text.newlines(1);
                    if !closing {
                        cells = 0;
                    }
                } else if is(b"td") || is(b"th") {
                    if closing {
                        text.space = true;
                    } else {
                        if cells > 0 {
                            text.bytes(b" | ");
                        }
                        cells += 1;
                    }
                } else if [
                    b"p".as_slice(),
                    b"div",
                    b"section",
                    b"article",
                    b"header",
                    b"footer",
                    b"main",
                    b"nav",
                    b"aside",
                    b"figure",
                    b"figcaption",
                    b"summary",
                    b"address",
                    b"dl",
                    b"dt",
                    b"dd",
                    b"table",
                    b"form",
                    b"fieldset",
                    b"legend",
                ]
                .iter()
                .any(|&wanted| is(wanted))
                {
                    text.newlines(if is(b"dt") || is(b"dd") { 1 } else { 2 });
                    if is(b"dd") && !closing {
                        text.indent(2);
                    }
                }
            }
            b'&' => {
                let rest = &body[i + 1..(i + 14).min(body.len())];
                match rest
                    .iter()
                    .position(|&b| b == b';')
                    .and_then(|end| entity(&rest[..end]).map(|b| (end, b)))
                {
                    Some((end, 0x20)) => {
                        text.space = true;
                        i += end + 2;
                    }
                    Some((end, cp)) => {
                        text.codepoint(cp);
                        i += end + 2;
                    }
                    None => {
                        text.byte(b'&');
                        i += 1;
                    }
                }
            }
            b'\r' => i += 1,
            b'\n' if pre > 0 => {
                text.space = false;
                if text.len > 0 {
                    text.raw(b'\n');
                }
                i += 1;
            }
            b' ' | b'\n' | b'\t' => {
                text.space = true;
                i += 1;
            }
            0x21..=0x7e => {
                text.byte(body[i]);
                i += 1;
            }
            0x80..=0xff => match decode_utf8(&body[i..]) {
                Some((cp, n)) => {
                    text.codepoint(cp);
                    i += n;
                }
                None => {
                    text.byte(b'?');
                    i += 1;
                }
            },
            _ => i += 1,
        }
    }
    // An anchor the reply never closed still holds its text.
    close_anchor(
        text,
        &mut anchor,
        links,
        &mut link_count,
        &mut links_omitted,
    );
    if found_form.is_none() {
        if let Some((form, false)) = current_form {
            if form.field_len > 0 { found_form = Some(form); }
        }
    }
    while depth_el > 0 {
        depth_el -= 1;
        let o = stack[depth_el];
        emit_style!(o, text.len);
    }
    HtmlOut { link_count, links_omitted, form: found_form, title, title_len,
        images, image_count, styles, style_count, page_bg, css_rules: rule_count, scripts,
        sheets, sheet_lens, sheet_count }
}

struct Head {
    code: u16,
    status: [u8; 80],
    status_len: usize,
    body_at: usize,
    /// 0 unnamed, 1 HTML, 2 plain text, 3 something else.
    kind: u8,
    chunked: bool,
    /// One gzip Content-Encoding (the only one decoded).
    gzip: bool,
    /// Another compressed or unknown transfer/content encoding,
    /// or gzip stacked with anything else.
    encoded: bool,
    content_length: Option<usize>,
    location: [u8; 512],
    location_len: usize,
    location_too_long: bool,
    set_cookies: [[u8; 256]; 4],
    set_cookie_lens: [usize; 4],
    set_cookie_count: usize,
    cookies_dropped: usize,
}

fn parse_head(raw: &[u8]) -> Result<Head, &'static str> {
    let (head, body_at) = match raw.windows(4).position(|w| w == b"\r\n\r\n") {
        Some(i) => (&raw[..i], i + 4),
        None => match raw.windows(2).position(|w| w == b"\n\n") {
            Some(i) => (&raw[..i], i + 2),
            None => return Err("the HTTP reply had no end of headers"),
        },
    };
    let mut lines = head.split(|&b| b == b'\n');
    let status = lines.next().unwrap_or(b"").trim_ascii();
    if !status.starts_with(b"HTTP/") {
        return Err("what answered was not an HTTP response");
    }
    let code_at = status
        .iter()
        .position(|&b| b == b' ')
        .map(|i| i + 1)
        .filter(|&i| i + 3 <= status.len())
        .ok_or("the HTTP status line was malformed")?;
    let digits = &status[code_at..code_at + 3];
    if !digits.iter().all(u8::is_ascii_digit) {
        return Err("the HTTP status line was malformed");
    }
    let code = digits.iter().fold(0u16, |n, &d| n * 10 + (d - b'0') as u16);
    if !(100..=599).contains(&code) {
        return Err("the HTTP status line was malformed");
    }
    let mut parsed = Head {
        code,
        status: [0; 80],
        status_len: status.len().min(80),
        body_at,
        kind: 0,
        chunked: false,
        gzip: false,
        encoded: false,
        content_length: None,
        location: [0; 512],
        location_len: 0,
        location_too_long: false,
        set_cookies: [[0; 256]; 4],
        set_cookie_lens: [0; 4],
        set_cookie_count: 0,
        cookies_dropped: 0,
    };
    for (dst, &b) in parsed.status.iter_mut().zip(status) {
        *dst = if (0x20..0x7f).contains(&b) { b } else { b'?' };
    }
    for line in lines {
        let line = line.trim_ascii();
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            continue;
        };
        let (name, value) = (line[..colon].trim_ascii(), line[colon + 1..].trim_ascii());
        if name.eq_ignore_ascii_case(b"transfer-encoding") {
            for token in value.split(|&b| b == b',') {
                let token = token.trim_ascii();
                if token.eq_ignore_ascii_case(b"chunked") {
                    parsed.chunked = true;
                } else if !token.is_empty() && !token.eq_ignore_ascii_case(b"identity") {
                    parsed.encoded = true;
                }
            }
        } else if name.eq_ignore_ascii_case(b"content-encoding") {
            for token in value.split(|&b| b == b',') {
                let token = token.trim_ascii();
                if token.eq_ignore_ascii_case(b"gzip") && !parsed.gzip {
                    parsed.gzip = true;
                } else if !token.is_empty() && !token.eq_ignore_ascii_case(b"identity") {
                    // br, deflate, a second gzip, anything unknown:
                    // one gzip layer is all that is decoded.
                    parsed.encoded = true;
                }
            }
        } else if name.eq_ignore_ascii_case(b"content-type") && parsed.kind == 0 {
            parsed.kind = if contains_ignore_case(value, b"text/html")
                || contains_ignore_case(value, b"application/xhtml")
            {
                1
            } else if contains_ignore_case(value, b"text/plain") {
                2
            } else {
                3
            };
        } else if name.eq_ignore_ascii_case(b"content-length") {
            if value.is_empty() || value.len() > 10 || !value.iter().all(u8::is_ascii_digit) {
                return Err("the HTTP Content-Length was malformed");
            }
            let length = value
                .iter()
                .fold(0u64, |n, &d| n * 10 + (d - b'0') as u64)
                .min(usize::MAX as u64) as usize;
            if parsed.content_length.is_some_and(|seen| seen != length) {
                return Err("the HTTP reply named two different Content-Lengths");
            }
            parsed.content_length = Some(length);
        } else if name.eq_ignore_ascii_case(b"set-cookie") {
            if parsed.set_cookie_count < 4 && value.len() <= 256 {
                let at = parsed.set_cookie_count;
                parsed.set_cookies[at][..value.len()].copy_from_slice(value);
                parsed.set_cookie_lens[at] = value.len();
                parsed.set_cookie_count += 1;
            } else {
                parsed.cookies_dropped += 1;
            }
        } else if name.eq_ignore_ascii_case(b"location") && parsed.location_len == 0 {
            if value.len() > parsed.location.len() {
                parsed.location_too_long = true;
            } else {
                parsed.location[..value.len()].copy_from_slice(value);
                parsed.location_len = value.len();
            }
        }
    }
    Ok(parsed)
}


// ---- session cookies ------------------------------------------------------
//
// Memory only, host-only, and small on purpose: a site can remember
// this boot's session, nothing is written to disk, a Domain can
// never widen a cookie past the host that set it, a Secure cookie
// lives only over verified HTTPS, and values are never logged.

fn parse_cookie(line: &[u8], base: &Url) -> Option<Cookie> {
    let host = &base.host[..base.host_len];
    if host.len() > 64 {
        return None;
    }
    let mut parts = line.split(|&b| b == b';');
    let first = parts.next()?.trim_ascii();
    let eq = first.iter().position(|&b| b == b'=')?;
    let (name, value) = (first[..eq].trim_ascii(), first[eq + 1..].trim_ascii());
    let value = value.strip_prefix(b"\"").and_then(|v| v.strip_suffix(b"\"")).unwrap_or(value);
    if name.is_empty() || name.len() > 32 || value.len() > 128
        || !name.iter().all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'))
        || !value.iter().all(|&b| (0x21..0x7f).contains(&b) && !matches!(b, b'"' | b',' | b';' | b'\\'))
    {
        return None;
    }
    let mut cookie = NO_COOKIE;
    cookie.host[..host.len()].copy_from_slice(host);
    cookie.host_len = host.len();
    cookie.name[..name.len()].copy_from_slice(name);
    cookie.name_len = name.len();
    cookie.value[..value.len()].copy_from_slice(value);
    cookie.value_len = value.len();
    // Default path: the directory of the page that set it.
    let page = &base.path[..base.path_len];
    let page = &page[..page.iter().position(|&b| b == b'?').unwrap_or(page.len())];
    let dir = match page.iter().rposition(|&b| b == b'/') {
        Some(0) | None => b"/".as_slice(),
        Some(at) => &page[..at],
    };
    if dir.len() > 64 {
        return None;
    }
    cookie.path[..dir.len()].copy_from_slice(dir);
    cookie.path_len = dir.len();
    for part in parts {
        let part = part.trim_ascii();
        let (key, val) = match part.iter().position(|&b| b == b'=') {
            Some(at) => (part[..at].trim_ascii(), part[at + 1..].trim_ascii()),
            None => (part, b"".as_slice()),
        };
        if key.eq_ignore_ascii_case(b"secure") {
            if !base.https {
                return None; // plain HTTP must not carry it
            }
            cookie.secure = true;
        } else if key.eq_ignore_ascii_case(b"path") {
            if val.first() == Some(&b'/') && val.len() <= 64
                && val.iter().all(|&b| (0x21..0x7f).contains(&b))
            {
                cookie.path = [0; 64];
                cookie.path[..val.len()].copy_from_slice(val);
                cookie.path_len = val.len();
            }
        } else if key.eq_ignore_ascii_case(b"domain") {
            let domain = val.strip_prefix(b".").unwrap_or(val);
            let matches = host.eq_ignore_ascii_case(domain)
                || (host.len() > domain.len()
                    && host[host.len() - domain.len() - 1] == b'.'
                    && host[host.len() - domain.len()..].eq_ignore_ascii_case(domain));
            if !matches {
                return None;
            }
            // Even a matching Domain stays host-only here.
        } else if key.eq_ignore_ascii_case(b"max-age") {
            let (sign, digits) = match val.strip_prefix(b"-") {
                Some(d) => (-1i64, d),
                None => (1, val),
            };
            if !digits.is_empty() && digits.len() <= 10 && digits.iter().all(u8::is_ascii_digit) {
                let n = digits.iter().fold(0i64, |n, &d| n * 10 + i64::from(d - b'0'));
                cookie.delete = sign * n <= 0;
            }
        }
        // Expires is deliberately not honoured past the boot:
        // every cookie here is a session cookie.  HttpOnly and
        // SameSite have nothing to bind without JavaScript.
    }
    Some(cookie)
}

/// Store one reply's cookies: same host/name/path replaces, a
/// deletion removes, and a full jar drops its oldest.
pub fn store_cookies(jar: &mut [Cookie; MAX_COOKIES], count: &mut usize, new: &[Cookie]) {
    for cookie in new {
        let same = |c: &Cookie| {
            c.host[..c.host_len].eq_ignore_ascii_case(&cookie.host[..cookie.host_len])
                && c.name[..c.name_len] == cookie.name[..cookie.name_len]
                && c.path[..c.path_len] == cookie.path[..cookie.path_len]
        };
        if let Some(at) = jar[..*count].iter().position(same) {
            jar.copy_within(at + 1..*count, at);
            *count -= 1;
        }
        if cookie.delete {
            continue;
        }
        if *count == jar.len() {
            jar.copy_within(1.., 0);
            *count -= 1;
        }
        jar[*count] = *cookie;
        *count += 1;
    }
}

/// The Cookie header for one request, bounded by the caller's
/// buffer: exact host, path match, longest paths first is not
/// claimed -- jar order, and a cookie that will not fit is left
/// out whole.
pub fn cookie_header(cookies: &[Cookie], https: bool, host: &[u8], path: &[u8], out: &mut [u8]) -> usize {
    let path = &path[..path.iter().position(|&b| b == b'?').unwrap_or(path.len())];
    let mut n = 0;
    for c in cookies {
        let cp = &c.path[..c.path_len];
        let path_ok = path == cp
            || (path.len() > cp.len()
                && &path[..cp.len()] == cp
                && (cp.last() == Some(&b'/') || path[cp.len()] == b'/'));
        if (c.secure && !https)
            || !c.host[..c.host_len].eq_ignore_ascii_case(host)
            || !path_ok
        {
            continue;
        }
        let need = usize::from(n > 0) * 2 + c.name_len + 1 + c.value_len;
        if need > out.len() - n {
            continue;
        }
        if n > 0 {
            out[n..n + 2].copy_from_slice(b"; ");
            n += 2;
        }
        out[n..n + c.name_len].copy_from_slice(&c.name[..c.name_len]);
        n += c.name_len;
        out[n] = b'=';
        n += 1;
        out[n..n + c.value_len].copy_from_slice(&c.value[..c.value_len]);
        n += c.value_len;
    }
    n
}

/// Decode chunked transfer coding where it lies -- the decoded
/// body is never longer than the coded one -- and return its
/// length.  Strict about the shape: a hex size of at most eight
/// digits (extensions allowed), exactly that many bytes, then the
/// line ending.  A reply the caller's bound cut short keeps the
/// bytes that did arrive; a complete reply that breaks the shape
/// is refused rather than guessed at.
fn decode_chunked(raw: &mut [u8], start: usize, truncated: bool) -> Result<usize, &'static str> {
    const MALFORMED: &str = "the chunked HTTP reply was malformed";
    let (mut read, mut write) = (start, start);
    loop {
        if read >= raw.len() {
            return if truncated {
                Ok(write - start)
            } else {
                Err("the chunked HTTP reply ended before its final chunk")
            };
        }
        let line = &raw[read..(read + 128).min(raw.len())];
        let Some(end) = line.iter().position(|&b| b == b'\n') else {
            return if truncated && read + 128 >= raw.len() {
                Ok(write - start)
            } else {
                Err(MALFORMED)
            };
        };
        let line = line[..end].trim_ascii();
        let digits =
            line[..line.iter().position(|&b| b == b';').unwrap_or(line.len())].trim_ascii();
        if digits.is_empty() || digits.len() > 8 || !digits.iter().all(u8::is_ascii_hexdigit) {
            return Err(MALFORMED);
        }
        let size = digits.iter().fold(0usize, |n, &d| {
            n * 16 + (d as char).to_digit(16).unwrap_or(0) as usize
        });
        read += end + 1;
        if size == 0 {
            return Ok(write - start); // trailers, if any, are not page text
        }
        let take = size.min(raw.len().saturating_sub(read));
        raw.copy_within(read..read + take, write);
        write += take;
        read += take;
        if take < size {
            return if truncated {
                Ok(write - start)
            } else {
                Err("the chunked HTTP reply ended inside a chunk")
            };
        }
        if raw[read..].starts_with(b"\r\n") {
            read += 2;
        } else if raw.get(read) == Some(&b'\n') {
            read += 1;
        } else if truncated && read >= raw.len() {
            return Ok(write - start);
        } else {
            return Err(MALFORMED);
        }
    }
}


// ---- gzip / DEFLATE: one original, bounded decoder ----------------------
//
// Written here from the format itself (RFC 1951 DEFLATE inside the
// RFC 1952 gzip member), no library and no allocation: stored, fixed
// and dynamic Huffman blocks, one member, the header's optional
// fields skipped with their own CRC checked when present, and the
// trailer's CRC-32 and size checked before a byte is trusted.
// Every length, distance and code table from the wire is checked
// against the bytes received and the caller's fixed output; damage
// or expansion past DECODED_LIMIT refuses the whole page by name.

const GZIP_BAD: &str = "the gzip reply was damaged or malformed; nothing was shown from it";
const GZIP_BIG: &str =
    "the gzip page expands past 262144 bytes; it was refused whole, not shown half";

struct Huffman<const N: usize> {
    counts: [u16; 16],
    symbols: [u16; N],
}

/// The decoder's whole workspace, one named struct so the browser's
/// RAM receipt can measure it with size_of instead of estimating.
pub struct InflateScratch {
    lit: Huffman<288>,
    dist: Huffman<32>,
    code: Huffman<19>,
    lengths: [u8; 318],
}

pub const INFLATE_SCRATCH_BYTES: usize = core::mem::size_of::<InflateScratch>();

struct Bits<'a> {
    bytes: &'a [u8],
    at: usize, // bit position
}

impl Bits<'_> {
    fn bit(&mut self) -> Result<u32, &'static str> {
        let byte = *self.bytes.get(self.at / 8).ok_or(GZIP_BAD)?;
        self.at += 1;
        Ok(u32::from(byte >> ((self.at - 1) % 8)) & 1)
    }
    fn take(&mut self, count: u32) -> Result<u32, &'static str> {
        let mut value = 0;
        for i in 0..count {
            value |= self.bit()? << i;
        }
        Ok(value)
    }
}

fn build_huffman<const N: usize>(
    table: &mut Huffman<N>,
    lengths: &[u8],
) -> Result<(), &'static str> {
    table.counts = [0; 16];
    for &len in lengths {
        if len > 15 {
            return Err(GZIP_BAD);
        }
        table.counts[len as usize] += 1;
    }
    if table.counts[0] as usize == lengths.len() {
        return Ok(()); // no codes; using one is the error, below
    }
    // Over-subscribed tables are damage.  An incomplete table is
    // left to fail exactly where a missing code is used, which is
    // also what the one-distance-code case needs.
    let mut left = 1i32;
    for len in 1..16 {
        left = left * 2 - i32::from(table.counts[len]);
        if left < 0 {
            return Err(GZIP_BAD);
        }
    }
    let mut offsets = [0usize; 16];
    for len in 1..15 {
        offsets[len + 1] = offsets[len] + table.counts[len] as usize;
    }
    for (symbol, &len) in lengths.iter().enumerate() {
        if len > 0 {
            table.symbols[offsets[len as usize]] = symbol as u16;
            offsets[len as usize] += 1;
        }
    }
    Ok(())
}

fn decode_symbol<const N: usize>(
    bits: &mut Bits,
    table: &Huffman<N>,
) -> Result<usize, &'static str> {
    let (mut code, mut first, mut index) = (0i32, 0i32, 0usize);
    for len in 1..16 {
        code |= bits.bit()? as i32;
        let count = i32::from(table.counts[len]);
        if code - first < count {
            return Ok(table.symbols[index + (code - first) as usize] as usize);
        }
        index += count as usize;
        first = (first + count) * 2;
        code *= 2;
    }
    Err(GZIP_BAD)
}

const LENGTH_BASE: [usize; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
    131, 163, 195, 227, 258,
];
const LENGTH_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [usize; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
    13, 13,
];

fn inflate_block(
    bits: &mut Bits,
    scratch: &InflateScratch,
    out: &mut [u8],
    len: &mut usize,
) -> Result<(), &'static str> {
    loop {
        let symbol = decode_symbol(bits, &scratch.lit)?;
        match symbol {
            0..=255 => {
                if *len == out.len() {
                    return Err(GZIP_BIG);
                }
                out[*len] = symbol as u8;
                *len += 1;
            }
            256 => return Ok(()),
            257..=285 => {
                let at = symbol - 257;
                let count = LENGTH_BASE[at] + bits.take(LENGTH_EXTRA[at])? as usize;
                let dist_symbol = decode_symbol(bits, &scratch.dist)?;
                if dist_symbol >= 30 {
                    return Err(GZIP_BAD);
                }
                let dist = DIST_BASE[dist_symbol]
                    + bits.take(DIST_EXTRA[dist_symbol])? as usize;
                if dist > *len {
                    return Err(GZIP_BAD); // a copy from before the page
                }
                if count > out.len() - *len {
                    return Err(GZIP_BIG);
                }
                for _ in 0..count {
                    out[*len] = out[*len - dist];
                    *len += 1;
                }
            }
            _ => return Err(GZIP_BAD),
        }
    }
}

fn crc32_gzip(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

/// Raw DEFLATE from a byte offset: (bytes written, first byte
/// after the stream).  Gzip and PNG's zlib share this one decoder.
fn inflate(body: &[u8], at: usize, out: &mut [u8]) -> Result<(usize, usize), &'static str> {
    let mut scratch = InflateScratch {
        lit: Huffman { counts: [0; 16], symbols: [0; 288] },
        dist: Huffman { counts: [0; 16], symbols: [0; 32] },
        code: Huffman { counts: [0; 16], symbols: [0; 19] },
        lengths: [0; 318],
    };
    let mut bits = Bits { bytes: body, at: at * 8 };
    let mut len = 0usize;
    loop {
        let last = bits.bit()? == 1;
        match bits.take(2)? {
            0 => {
                bits.at = bits.at.div_ceil(8) * 8;
                let start = bits.at / 8;
                let head = body.get(start..start + 4).ok_or(GZIP_BAD)?;
                let count = usize::from(u16::from_le_bytes([head[0], head[1]]));
                if u16::from_le_bytes([head[0], head[1]])
                    != !u16::from_le_bytes([head[2], head[3]])
                {
                    return Err(GZIP_BAD);
                }
                let bytes = body.get(start + 4..start + 4 + count).ok_or(GZIP_BAD)?;
                if count > out.len() - len {
                    return Err(GZIP_BIG);
                }
                out[len..len + count].copy_from_slice(bytes);
                len += count;
                bits.at = (start + 4 + count) * 8;
            }
            kind @ (1 | 2) => {
                if kind == 1 {
                    for (i, l) in scratch.lengths[..288].iter_mut().enumerate() {
                        *l = match i {
                            0..=143 => 8,
                            144..=255 => 9,
                            256..=279 => 7,
                            _ => 8,
                        };
                    }
                    build_huffman(&mut scratch.lit, &scratch.lengths[..288])?;
                    scratch.lengths[..32].fill(5);
                    build_huffman(&mut scratch.dist, &scratch.lengths[..32])?;
                } else {
                    let lit_count = 257 + bits.take(5)? as usize;
                    let dist_count = 1 + bits.take(5)? as usize;
                    let code_count = 4 + bits.take(4)? as usize;
                    if lit_count > 286 || dist_count > 32 {
                        return Err(GZIP_BAD);
                    }
                    const ORDER: [usize; 19] =
                        [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
                    scratch.lengths = [0; 318];
                    for &slot in &ORDER[..code_count] {
                        scratch.lengths[slot] = bits.take(3)? as u8;
                    }
                    build_huffman(&mut scratch.code, &scratch.lengths[..19])?;
                    scratch.lengths = [0; 318];
                    let total = lit_count + dist_count;
                    let mut done = 0usize;
                    while done < total {
                        let symbol = decode_symbol(&mut bits, &scratch.code)?;
                        let (value, repeat) = match symbol {
                            0..=15 => (symbol as u8, 1),
                            16 if done > 0 => {
                                (scratch.lengths[done - 1], 3 + bits.take(2)? as usize)
                            }
                            17 => (0, 3 + bits.take(3)? as usize),
                            18 => (0, 11 + bits.take(7)? as usize),
                            _ => return Err(GZIP_BAD),
                        };
                        if repeat > total - done {
                            return Err(GZIP_BAD);
                        }
                        scratch.lengths[done..done + repeat].fill(value);
                        done += repeat;
                    }
                    if scratch.lengths[256] == 0 {
                        return Err(GZIP_BAD); // no end-of-block code
                    }
                    build_huffman(&mut scratch.lit, &scratch.lengths[..lit_count])?;
                    build_huffman(
                        &mut scratch.dist,
                        &scratch.lengths[lit_count..lit_count + dist_count],
                    )?;
                }
                inflate_block(&mut bits, &scratch, out, &mut len)?;
            }
            _ => return Err(GZIP_BAD),
        }
        if last {
            break;
        }
    }
    let trailer = bits.at.div_ceil(8);
    Ok((len, trailer))
}

/// One whole raw DEFLATE stream (a ZIP entry) into the caller's
/// fixed buffer, through the same one decoder gzip and PNG use.
/// The stream must end exactly at the end of its bytes.
pub fn inflate_raw(body: &[u8], out: &mut [u8]) -> Result<usize, &'static str> {
    let (len, used) = inflate(body, 0, out)?;
    if used != body.len() {
        return Err(GZIP_BAD);
    }
    Ok(len)
}

/// One whole gzip member into the caller's fixed buffer, or a named
/// refusal.  Multi-member streams and trailing bytes are refused
/// rather than partly read.
pub fn decode_gzip(body: &[u8], out: &mut [u8]) -> Result<usize, &'static str> {
    if body.len() < 18 || body[..3] != [0x1f, 0x8b, 8] || body[3] & 0xe0 != 0 {
        return Err(GZIP_BAD);
    }
    let flags = body[3];
    let mut at = 10usize;
    if flags & 0x04 != 0 {
        // FEXTRA
        let extra = body.get(at..at + 2).ok_or(GZIP_BAD)?;
        at += 2 + usize::from(u16::from_le_bytes([extra[0], extra[1]]));
        if at > body.len() {
            return Err(GZIP_BAD);
        }
    }
    for flag in [0x08, 0x10] {
        // FNAME, FCOMMENT: zero-terminated, inside the body.
        if flags & flag != 0 {
            at += body[at..].iter().position(|&b| b == 0).ok_or(GZIP_BAD)? + 1;
        }
    }
    if flags & 0x02 != 0 {
        let named = body.get(at..at + 2).ok_or(GZIP_BAD)?;
        if u16::from_le_bytes([named[0], named[1]]) != crc32_gzip(&body[..at]) as u16 {
            return Err(GZIP_BAD);
        }
        at += 2;
    }
    let (len, trailer) = inflate(body, at, out)?;
    if body.len() - trailer != 8 {
        return Err(GZIP_BAD); // truncated, trailing, or a second member
    }
    let crc = u32::from_le_bytes(body[trailer..trailer + 4].try_into().map_err(|_| GZIP_BAD)?);
    let size =
        u32::from_le_bytes(body[trailer + 4..trailer + 8].try_into().map_err(|_| GZIP_BAD)?);
    if size != len as u32 {
        return Err("the gzip reply's size did not match its contents; nothing was shown");
    }
    if crc != crc32_gzip(&out[..len]) {
        return Err("the gzip reply failed its CRC check; nothing was shown from it");
    }
    Ok(len)
}

// ---- PNG pictures, decoded here ---------------------------------------
//
// One original bounded decoder from the format: every chunk's CRC,
// zlib through the same DEFLATE decoder gzip uses (Adler-32 checked),
// all five scanline filters, grey/RGB/palette/alpha at the depths PNG
// allows them, palette and colour transparency, then a box-averaged
// reduction to the drawn size, composited on the page colour.  Adam7
// interlace and anything past the named bounds are refused by name,
// never drawn half.  GIF lives below; no WebP or SVG code pretends here.

pub struct BodyReply {
    pub start: usize,
    pub len: usize,
    pub redirect: [u8; MAX_URL],
    pub redirect_len: usize,
    pub cookies: [Cookie; 4],
    pub cookie_count: usize,
}

/// The body of one subresource reply (a picture), with the same
/// header, chunked, redirect and cookie checks a page gets.  A
/// truncated or encoded picture is refused whole.
pub fn response_body(raw: &mut [u8], base: &Url, truncated: bool) -> Result<BodyReply, &'static str> {
    if truncated { return Err("the picture was larger than 131072 bytes"); }
    let head = parse_head(raw)?;
    let mut out = BodyReply { start: head.body_at, len: 0, redirect: [0; MAX_URL], redirect_len: 0, cookies: [NO_COOKIE; 4], cookie_count: 0 };
    for at in 0..head.set_cookie_count {
        if let Some(c) = parse_cookie(&head.set_cookies[at][..head.set_cookie_lens[at]], base) {
            out.cookies[out.cookie_count] = c; out.cookie_count += 1;
        }
    }
    if matches!(head.code, 301 | 302 | 303 | 307 | 308) {
        if head.location_too_long || head.location_len == 0 { return Err("the picture redirect named no usable address"); }
        let url = resolve_url(base, &head.location[..head.location_len])?;
        if base.https && !url.https { return Err("the picture redirect stepped down from HTTPS; not followed"); }
        let (r, n) = canonical(&url); out.redirect = r; out.redirect_len = n;
        return Ok(out);
    }
    if !(200..300).contains(&head.code) { return Err("the picture server answered an error"); }
    if head.encoded || head.gzip { return Err("the picture arrived with an encoding Flow did not ask for"); }
    out.len = if head.chunked {
        decode_chunked(raw, head.body_at, false)?
    } else {
        let available = raw.len() - head.body_at;
        match head.content_length {
            Some(named) if named > available => return Err("the picture closed short of its Content-Length"),
            Some(named) => named,
            None => available,
        }
    };
    Ok(out)
}

const PNG_BAD: &str = "the PNG picture was damaged or malformed";
const PNG_BIG: &str = "the picture is past Flow's drawn-picture bounds";

/// (source width, source height, drawn width, drawn height); pixels
/// are RGB rows of the drawn size at the front of `pixels`.
#[allow(dead_code)] // the host tests' page-size door
pub fn decode_png(body: &mut [u8], scratch: &mut [u8], pixels: &mut [u8]) -> Result<(usize, usize, usize, usize), &'static str> {
    decode_png_fit(body, scratch, pixels, IMAGE_WIDTH, IMAGE_HEIGHT, 8, false)
}

/// The same checked PNG decoder fitted to a caller's own bounds:
/// the browser draws a page picture at 640x300 and skips tracking
/// pixels, Photos asks for the picture whole (its bounds are the
/// decoder's own source bounds) and keeps a small picture the user
/// put on the disk on purpose.  One decoder, never a second copy.
fn decode_png_fit(body: &mut [u8], scratch: &mut [u8], pixels: &mut [u8],
                  max_w: usize, max_h: usize, min_side: usize, rgba: bool)
    -> Result<(usize, usize, usize, usize), &'static str> {
    if body.len() < 8 || body[..8] != [137, 80, 78, 71, 13, 10, 26, 10] {
        return Err("the picture is not a PNG");
    }
    let (mut w, mut h, mut depth, mut kind) = (0usize, 0usize, 0u8, 255u8);
    let mut palette = [[0u8; 3]; 256];
    let mut palette_len = 0usize;
    let mut alpha = [255u8; 256];
    let mut transparent: Option<[u16; 3]> = None;
    let (mut at, mut idat, mut seen_iend, mut first) = (8usize, 0usize, false, true);
    while at + 12 <= body.len() {
        let len = u32::from_be_bytes(body[at..at+4].try_into().map_err(|_| PNG_BAD)?) as usize;
        let name: [u8; 4] = body[at+4..at+8].try_into().map_err(|_| PNG_BAD)?;
        let end = at.checked_add(12).and_then(|v| v.checked_add(len)).filter(|&v| v <= body.len()).ok_or(PNG_BAD)?;
        let crc = u32::from_be_bytes(body[end-4..end].try_into().map_err(|_| PNG_BAD)?);
        if crc32_gzip(&body[at+4..end-4]) != crc { return Err(PNG_BAD); }
        let data = at + 8;
        if first && &name != b"IHDR" { return Err(PNG_BAD); }
        first = false;
        match &name {
            b"IHDR" => {
                if len != 13 || kind != 255 { return Err(PNG_BAD); }
                w = u32::from_be_bytes(body[data..data+4].try_into().map_err(|_| PNG_BAD)?) as usize;
                h = u32::from_be_bytes(body[data+4..data+8].try_into().map_err(|_| PNG_BAD)?) as usize;
                depth = body[data+8]; kind = body[data+9];
                if body[data+10] != 0 || body[data+11] != 0 { return Err(PNG_BAD); }
                if body[data+12] == 1 { return Err("the PNG is interlaced (Adam7), which Flow does not draw yet"); }
                if body[data+12] != 0 { return Err(PNG_BAD); }
                let depths: &[u8] = match kind { 0 => &[1,2,4,8,16], 3 => &[1,2,4,8], 2|4|6 => &[8,16], _ => return Err(PNG_BAD) };
                if !depths.contains(&depth) { return Err(PNG_BAD); }
                if w < min_side || h < min_side { return Err("the picture is a tracking pixel or tiny icon; skipped"); }
                if w > 1600 || h > 1200 { return Err(PNG_BIG); }
            }
            b"PLTE" => {
                if len % 3 != 0 || len / 3 > 256 || idat > 0 { return Err(PNG_BAD); }
                palette_len = len / 3;
                for i in 0..palette_len { palette[i] = [body[data+i*3], body[data+i*3+1], body[data+i*3+2]]; }
            }
            b"tRNS" => {
                if kind == 3 {
                    if len > palette_len { return Err(PNG_BAD); }
                    alpha[..len].copy_from_slice(&body[data..data+len]);
                } else if kind == 0 && len == 2 {
                    transparent = Some([u16::from_be_bytes([body[data], body[data+1]]), 0, 0]);
                } else if kind == 2 && len == 6 {
                    transparent = Some([0,1,2].map(|i| u16::from_be_bytes([body[data+i*2], body[data+i*2+1]])));
                }
            }
            b"IDAT" => {
                body.copy_within(data..data+len, idat);
                idat += len;
            }
            b"IEND" => { seen_iend = true; break; }
            _ if name[0].is_ascii_uppercase() => return Err("the PNG uses a critical chunk Flow does not know"),
            _ => {}
        }
        at = end;
    }
    if !seen_iend || kind == 255 || idat < 6 || (kind == 3 && palette_len == 0) { return Err(PNG_BAD); }
    let channels = match kind { 0|3 => 1, 4 => 2, 2 => 3, _ => 4 };
    let row = (w * channels * depth as usize).div_ceil(8);
    let expected = h * (row + 1);
    if expected > scratch.len() { return Err(PNG_BIG); }
    let (cmf, flg) = (body[0], body[1]);
    if cmf & 15 != 8 || flg & 32 != 0 || (cmf as usize * 256 + flg as usize) % 31 != 0 { return Err(PNG_BAD); }
    let (len, trailer) = inflate(&body[..idat], 2, &mut scratch[..expected])
        .map_err(|e| if e == GZIP_BIG { PNG_BIG } else { PNG_BAD })?;
    if len != expected || idat - trailer != 4 { return Err(PNG_BAD); }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &scratch[..expected] { a = (a + x as u32) % 65521; b = (b + a) % 65521; }
    if u32::from_be_bytes(body[trailer..trailer+4].try_into().map_err(|_| PNG_BAD)?) != (b << 16) | a { return Err(PNG_BAD); }
    // Undo the five filters in place, row by row.
    let bpp = (channels * depth as usize).div_ceil(8);
    for y in 0..h {
        let base = y * (row + 1) + 1;
        let filter = scratch[base - 1];
        if filter > 4 { return Err(PNG_BAD); }
        for x in 0..row {
            let left = if x >= bpp { scratch[base + x - bpp] } else { 0 };
            let up = if y > 0 { scratch[base + x - row - 1] } else { 0 };
            let corner = if y > 0 && x >= bpp { scratch[base + x - row - 1 - bpp] } else { 0 };
            let add = match filter {
                0 => 0, 1 => left, 2 => up,
                3 => ((left as u16 + up as u16) / 2) as u8,
                _ => {
                    let p = left as i32 + up as i32 - corner as i32;
                    let (dl, du, dc) = ((p-left as i32).abs(), (p-up as i32).abs(), (p-corner as i32).abs());
                    if dl <= du && dl <= dc { left } else if du <= dc { up } else { corner }
                }
            };
            scratch[base + x] = scratch[base + x].wrapping_add(add);
        }
    }
    let sample = |scratch: &[u8], x: usize, y: usize, c: usize| -> u16 {
        let base = y * (row + 1) + 1;
        let n = x * channels + c;
        match depth {
            16 => u16::from_be_bytes([scratch[base+n*2], scratch[base+n*2+1]]),
            8 => scratch[base+n] as u16,
            d => {
                let bit = n * d as usize;
                let shift = 8 - d as usize - bit % 8;
                ((scratch[base + bit/8] >> shift) & ((1u16 << d) - 1) as u8) as u16
            }
        }
    };
    let byte = |v: u16| -> u32 {
        match depth { 16 => (v >> 8) as u32, 8 => v as u32, d => v as u32 * 255 / ((1u32 << d) - 1) }
    };
    let pixel = |scratch: &[u8], x: usize, y: usize| -> Option<[u32; 4]> {
        let s = [sample(scratch,x,y,0), if channels>1 {sample(scratch,x,y,1)} else {0},
                 if channels>2 {sample(scratch,x,y,2)} else {0}, if channels>3 {sample(scratch,x,y,3)} else {0}];
        let (rgb, a) = match kind {
            3 => { let i = s[0] as usize; if i >= palette_len { return None; }
                   (palette[i].map(|v| v as u32), alpha[i] as u32) }
            0 => ([byte(s[0]); 3], if transparent.is_some_and(|t| t[0]==s[0]) {0} else {255}),
            4 => ([byte(s[0]); 3], byte(s[1])),
            2 => ([byte(s[0]),byte(s[1]),byte(s[2])],
                  if transparent.is_some_and(|t| t==[s[0],s[1],s[2]]) {0} else {255}),
            _ => ([byte(s[0]),byte(s[1]),byte(s[2])], byte(s[3])),
        };
        Some([rgb[0], rgb[1], rgb[2], a])
    };
    // Fit, never enlarge: a logo stays its size, a photo shrinks whole.
    let mut dw = w.min(max_w.max(1));
    let mut dh = (h * dw / w).max(1);
    if dh > max_h.max(1) { dh = max_h.max(1); dw = (w * dh / h).max(1); }
    let stride = if rgba { 4 } else { 3 };
    if dw * dh * stride > pixels.len() { return Err(PNG_BIG); }
    for y in 0..dh {
        for x in 0..dw {
            let (x0, x1) = (x*w/dw, ((x+1)*w/dw).max(x*w/dw+1));
            let (y0, y1) = (y*h/dh, ((y+1)*h/dh).max(y*h/dh+1));
            let (mut sum, mut n) = ([0u32;4], 0u32);
            for sy in y0..y1.min(h) { for sx in x0..x1.min(w) {
                let px = pixel(scratch, sx, sy).ok_or(PNG_BAD)?;
                if rgba {
                    // Premultiplied average, unpremultiplied at
                    // the end: no halo from transparent pixels.
                    for i in 0..3 { sum[i] += px[i] * px[3] / 255; }
                    sum[3] += px[3];
                } else {
                    for i in 0..3 {
                        sum[i] += (px[i]*px[3]
                            + [251,253,255][i]*(255-px[3]) + 127) / 255;
                    }
                }
                n += 1;
            }}
            let n = n.max(1);
            if rgba {
                let a = sum[3] / n;
                for i in 0..3 {
                    pixels[(y*dw+x)*4+i] = if a == 0 { 0 } else {
                        ((sum[i] / n) * 255 / a).min(255) as u8
                    };
                }
                pixels[(y*dw+x)*4+3] = a as u8;
            } else {
                for i in 0..3 {
                    pixels[(y*dw+x)*3+i] = (sum[i] / n) as u8;
                }
            }
        }
    }
    Ok((w, h, dw, dh))
}

// ---- baseline JPEG pictures -------------------------------------------
//
// One original bounded decoder: Huffman DC/AC, quantisation,
// fixed-point inverse DCT, restart markers, grey and YCbCr (or
// RGB-named) components at their real sampling factors, decoded
// MCU by MCU into the shared scratch and reduced like a PNG.
// Progressive, arithmetic, lossless, 12-bit and CMYK files are
// refused by name instead of drawn wrong.

const JPEG_BAD: &str = "the JPEG picture was damaged or malformed";
const ZIGZAG: [usize; 64] = [
    0,1,8,16,9,2,3,10,17,24,32,25,18,11,4,5,12,19,26,33,40,48,41,34,27,20,13,6,7,14,21,28,
    35,42,49,56,57,50,43,36,29,22,15,23,30,37,44,51,58,59,52,45,38,31,39,46,53,60,61,54,47,55,62,63];
const IDCT_COS: [[i64; 8]; 8] = [
    [2896,4017,3784,3406,2896,2276,1567,799],[2896,3406,1567,-799,-2896,-4017,-3784,-2276],
    [2896,2276,-1567,-4017,-2896,799,3784,3406],[2896,799,-3784,-2276,2896,3406,-1567,-4017],
    [2896,-799,-3784,2276,2896,-3406,-1567,4017],[2896,-2276,-1567,4017,-2896,-799,3784,-3406],
    [2896,-3406,1567,799,-2896,4017,-3784,2276],[2896,-4017,3784,-3406,2896,-2276,1567,-799]];

#[derive(Clone, Copy)]
struct JpegHuffman { counts: [u16; 16], symbols: [u8; 256], present: bool }
const NO_JHUFF: JpegHuffman = JpegHuffman { counts: [0;16], symbols: [0;256], present: false };

struct JpegBits<'a> { bytes: &'a [u8], at: usize, buf: u32, count: u32 }
impl JpegBits<'_> {
    fn bit(&mut self) -> Result<u32, &'static str> {
        if self.count == 0 {
            let b = *self.bytes.get(self.at).ok_or(JPEG_BAD)?;
            self.at += 1;
            if b == 0xff {
                match self.bytes.get(self.at) {
                    Some(0) => self.at += 1,
                    _ => return Err(JPEG_BAD), // a marker where data belongs
                }
            }
            self.buf = b as u32; self.count = 8;
        }
        self.count -= 1;
        Ok((self.buf >> self.count) & 1)
    }
    fn take(&mut self, n: u32) -> Result<i32, &'static str> {
        let mut v = 0i32;
        for _ in 0..n { v = v * 2 + self.bit()? as i32; }
        Ok(v)
    }
    fn receive(&mut self, n: u32) -> Result<i32, &'static str> {
        if n == 0 { return Ok(0); }
        let v = self.take(n)?;
        Ok(if v < (1 << (n - 1)) { v - (1 << n) + 1 } else { v })
    }
    fn symbol(&mut self, t: &JpegHuffman) -> Result<u8, &'static str> {
        if !t.present { return Err(JPEG_BAD); }
        let (mut code, mut first, mut index) = (0i32, 0i32, 0usize);
        for len in 0..16 {
            code = code * 2 + self.bit()? as i32;
            let count = t.counts[len] as i32;
            let delta = code - first;
            if delta >= 0 && delta < count { return t.symbols.get(index + delta as usize).copied().ok_or(JPEG_BAD); }
            index += count as usize;
            first = (first + count) * 2;
        }
        Err(JPEG_BAD)
    }
    fn restart(&mut self, expected: u8) -> Result<(), &'static str> {
        self.count = 0;
        while self.bytes.get(self.at) == Some(&0xff) && self.bytes.get(self.at+1) == Some(&0xff) { self.at += 1; }
        if self.bytes.get(self.at) != Some(&0xff) || self.bytes.get(self.at+1) != Some(&expected) {
            return Err(JPEG_BAD);
        }
        self.at += 2; Ok(())
    }
}

#[derive(Clone, Copy)]
struct JpegComp { id: u8, h: usize, v: usize, tq: usize, dc: usize, ac: usize, pred: i32 }

#[allow(dead_code)] // the host tests' page-size door
pub fn decode_jpeg(body: &[u8], scratch: &mut [u8], pixels: &mut [u8])
    -> Result<(usize, usize, usize, usize), &'static str> {
    decode_jpeg_fit(body, scratch, pixels, IMAGE_WIDTH, IMAGE_HEIGHT, 8, false)
}

/// The same checked baseline-JPEG decoder fitted to a caller's own
/// bounds, exactly as decode_png_fit above.
fn decode_jpeg_fit(body: &[u8], scratch: &mut [u8], pixels: &mut [u8],
                   max_w: usize, max_h: usize, min_side: usize, rgba: bool)
    -> Result<(usize, usize, usize, usize), &'static str> {
    decode_jpeg_impl(body, scratch, pixels, max_w, max_h, min_side, rgba, false)
}

/// A document-only fitted baseline decoder. Source <=2048x2600, compressed
/// stream <=512 KiB, output <=1024x1024 packed RGB, scratch <=208896 bytes.
/// Keeps only one MCU stripe and one row of sums, never a full source raster.
/// Render only on success. Browser, Photos and MJPEG source limits stay intact.
pub fn decode_document_jpeg(body: &[u8], scratch: &mut [u8], pixels: &mut [u8],
                            max_w: usize, max_h: usize)
    -> Result<(usize, usize, usize, usize), &'static str> {
    if body.len() > 512*1024 || !(1..=1024).contains(&max_w) || !(1..=1024).contains(&max_h) {
        return Err(PNG_BIG);
    }
    decode_jpeg_impl(body, scratch, pixels, max_w, max_h, 1, false, true)
}

fn decode_jpeg_impl(body: &[u8], scratch: &mut [u8], pixels: &mut [u8],
                    max_w: usize, max_h: usize, min_side: usize, rgba: bool, document: bool)
    -> Result<(usize, usize, usize, usize), &'static str> {
    if body.len() < 4 || body[..2] != [0xff, 0xd8] { return Err(JPEG_BAD); }
    let mut quant = [[0u16; 64]; 4];
    let mut dc_tables = [NO_JHUFF; 4];
    let mut ac_tables = [NO_JHUFF; 4];
    let (mut w, mut h, mut ncomp, mut restart_every) = (0usize, 0usize, 0usize, 0usize);
    let mut comps = [JpegComp { id:0,h:1,v:1,tq:0,dc:0,ac:0,pred:0 }; 3];
    let mut scan_order = [0usize;3];
    let mut at = 2usize;
    let entropy = loop {
        while body.get(at) == Some(&0xff) && body.get(at+1) == Some(&0xff) { at += 1; }
        if body.get(at) != Some(&0xff) { return Err(JPEG_BAD); }
        let marker = *body.get(at+1).ok_or(JPEG_BAD)?;
        at += 2;
        if marker == 0xd9 { return Err(JPEG_BAD); }
        if (0xd0..=0xd8).contains(&marker) || marker == 1 { continue; }
        let len = u16::from_be_bytes([*body.get(at).ok_or(JPEG_BAD)?, *body.get(at+1).ok_or(JPEG_BAD)?]) as usize;
        if len < 2 || at + len > body.len() { return Err(JPEG_BAD); }
        let d = &body[at+2..at+len];
        match marker {
            0xc0 => { // baseline SOF0
                if ncomp != 0 || d.len() < 6 || d[0] != 8 { return Err("the JPEG is not 8-bit baseline"); }
                h = u16::from_be_bytes([d[1],d[2]]) as usize;
                w = u16::from_be_bytes([d[3],d[4]]) as usize;
                ncomp = d[5] as usize;
                if ![1,3].contains(&ncomp) || d.len() < 6 + ncomp*3 {
                    return Err("the JPEG colour model is not grey or YCbCr");
                }
                if w < min_side || h < min_side { return Err("the picture is a tracking pixel or tiny icon; skipped"); }
                if document {
                    if w > 2048 || h > 2600 { return Err(PNG_BIG); }
                } else if w > 1280 || h > 960 || w*h*3 > scratch.len() { return Err(PNG_BIG); }
                for i in 0..ncomp {
                    comps[i].id = d[6+i*3];
                    if comps[..i].iter().any(|c| c.id == comps[i].id) { return Err(JPEG_BAD); }
                    comps[i].h = (d[7+i*3] >> 4) as usize;
                    comps[i].v = (d[7+i*3] & 15) as usize;
                    comps[i].tq = d[8+i*3] as usize;
                    if !(1..=4).contains(&comps[i].h) || !(1..=4).contains(&comps[i].v) || comps[i].tq > 3 {
                        return Err(JPEG_BAD);
                    }
                }
            }
            0xc1..=0xcf if marker != 0xc4 && marker != 0xc8 && marker != 0xcc => {
                return Err("the JPEG is progressive or lossless, which Flow does not draw yet");
            }
            0xdb => {
                let mut i = 0;
                while i < d.len() {
                    let (prec, tq) = (d[i] >> 4, (d[i] & 15) as usize); i += 1;
                    if tq > 3 || prec > 1 { return Err(JPEG_BAD); }
                    for k in 0..64 {
                        quant[tq][ZIGZAG[k]] = if prec == 0 {
                            *d.get(i).ok_or(JPEG_BAD)? as u16
                        } else {
                            u16::from_be_bytes([*d.get(i).ok_or(JPEG_BAD)?, *d.get(i+1).ok_or(JPEG_BAD)?])
                        };
                        i += 1 + prec as usize;
                    }
                }
            }
            0xc4 => {
                let mut i = 0;
                while i < d.len() {
                    let (class, id) = (d[i] >> 4, (d[i] & 15) as usize); i += 1;
                    if id > 3 || class > 1 || i + 16 > d.len() { return Err(JPEG_BAD); }
                    let mut t = NO_JHUFF; t.present = true;
                    let mut total = 0usize;
                    for k in 0..16 { t.counts[k] = d[i+k] as u16; total += d[i+k] as usize; }
                    i += 16;
                    if total == 0 || total > 256 || i + total > d.len() { return Err(JPEG_BAD); }
                    let mut available = 1i32;
                    for count in t.counts {
                        available = available * 2 - count as i32;
                        if available < 0 { return Err(JPEG_BAD); }
                    }
                    t.symbols[..total].copy_from_slice(&d[i..i+total]); i += total;
                    if class == 0 { dc_tables[id] = t; } else { ac_tables[id] = t; }
                }
            }
            0xdd => { if d.len() >= 2 { restart_every = u16::from_be_bytes([d[0],d[1]]) as usize; } }
            0xda => { // SOS: entropy data follows this segment
                if ncomp == 0 || d.is_empty() || d[0] as usize != ncomp || d.len() != 4 + ncomp*2 { return Err(JPEG_BAD); }
                if d[1+ncomp*2..] != [0,63,0] { return Err(JPEG_BAD); }
                for i in 0..ncomp {
                    let id = d[1+i*2];
                    let ci = comps[..ncomp].iter().position(|c| c.id == id).ok_or(JPEG_BAD)?;
                    if scan_order[..i].contains(&ci) { return Err(JPEG_BAD); }
                    scan_order[i] = ci;
                    let c = &mut comps[ci];
                    c.dc = (d[2+i*2] >> 4) as usize; c.ac = (d[2+i*2] & 15) as usize;
                    if c.dc > 3 || c.ac > 3 { return Err(JPEG_BAD); }
                }
                break at + len;
            }
            _ => {}
        }
        at += len;
    };
    let hmax = comps[..ncomp].iter().map(|c| c.h).max().unwrap_or(1);
    let vmax = comps[..ncomp].iter().map(|c| c.v).max().unwrap_or(1);
    let (mcus_x, mcus_y) = (w.div_ceil(hmax*8), h.div_ceil(vmax*8));
    if comps[..ncomp].iter().any(|c| quant[c.tq].iter().any(|&v| v == 0)) { return Err(JPEG_BAD); }
    if document && (comps[..ncomp].iter().map(|c| c.h*c.v).sum::<usize>() > 10
        || comps[..ncomp].iter().any(|c| hmax % c.h != 0 || vmax % c.v != 0)) { return Err(JPEG_BAD); }
    let mut dw = w.min(max_w.max(1));
    let mut dh = (h*dw/w).max(1);
    if dh > max_h.max(1) { dh = max_h.max(1); dw = (w*dh/h).max(1); }
    let stride = if rgba { 4 } else { 3 };
    if dw*dh*stride > pixels.len() { return Err(PNG_BIG); }
    let stripe_bytes = w*vmax*8*3;
    let sums_bytes = dw*3*4;
    let (raster, sums) = if document {
        if stripe_bytes+sums_bytes > scratch.len() { return Err(PNG_BIG); }
        let (r, rest) = scratch.split_at_mut(stripe_bytes);
        let sums = &mut rest[..sums_bytes];
        sums.fill(0);
        (r, sums)
    } else { (&mut scratch[..w*h*3], &mut [][..]) };
    let mut out_y = 0usize;
    let rgb_named = ncomp == 3 && [comps[0].id,comps[1].id,comps[2].id] == [b'R',b'G',b'B'];
    let mut bits = JpegBits { bytes: &body[entropy..], at: 0, buf: 0, count: 0 };
    let mut done = 0usize;
    for my in 0..mcus_y { for mx in 0..mcus_x {
        if restart_every > 0 && done > 0 && done % restart_every == 0 {
            bits.restart(0xd0 + ((done / restart_every - 1) % 8) as u8)?;
            for c in &mut comps[..ncomp] { c.pred = 0; }
        }
        let mut blocks = [[[0u8; 64]; 16]; 3];
        for &ci in &scan_order[..ncomp] {
            for by in 0..comps[ci].v { for bx in 0..comps[ci].h {
                let mut coef = [0i32; 64];
                let n = bits.symbol(&dc_tables[comps[ci].dc])? as u32;
                if n > 11 { return Err(JPEG_BAD); }
                comps[ci].pred = comps[ci].pred.checked_add(bits.receive(n)?).ok_or(JPEG_BAD)?;
                if !(-32768..=32767).contains(&comps[ci].pred) { return Err(JPEG_BAD); }
                coef[0] = comps[ci].pred;
                let mut k = 1usize;
                while k < 64 {
                    let s = bits.symbol(&ac_tables[comps[ci].ac])?;
                    let (run, size) = ((s >> 4) as usize, (s & 15) as u32);
                    if size == 0 {
                        if run == 0 { break; }
                        if run != 15 || k+16 > 64 { return Err(JPEG_BAD); }
                        k += 16;
                    } else {
                        k += run;
                        if k >= 64 || size > 10 { return Err(JPEG_BAD); }
                        coef[ZIGZAG[k]] = bits.receive(size)?;
                        k += 1;
                    }
                }
                for i in 0..64 { coef[i] = coef[i].checked_mul(quant[comps[ci].tq][i] as i32).ok_or(JPEG_BAD)?; }
                // Separable fixed-point IDCT, rows then columns.
                let mut tmp = [0i64; 64];
                for y in 0..8 { for x in 0..8 {
                    tmp[y*8+x] = (0..8).map(|u| coef[y*8+u] as i64 * IDCT_COS[x][u]).sum::<i64>() / 4096;
                }}
                let out = &mut blocks[ci][by*comps[ci].h+bx];
                for y in 0..8 { for x in 0..8 {
                    let v = (0..8).map(|u| tmp[u*8+x] * IDCT_COS[y][u]).sum::<i64>() / 4096;
                    out[y*8+x] = (v/4 + 128).clamp(0,255) as u8;
                }}
            }}
        }
        for py in 0..vmax*8 { for px in 0..hmax*8 {
            let (x, y) = (mx*hmax*8+px, my*vmax*8+py);
            if x >= w || y >= h { continue; }
            let mut s = [0i32; 3];
            for ci in 0..ncomp {
                let c = comps[ci];
                let (cx, cy) = (px*c.h/hmax, py*c.v/vmax);
                s[ci] = blocks[ci][(cy/8)*c.h+cx/8][(cy%8)*8+cx%8] as i32;
            }
            let rgb = if ncomp == 1 { [s[0];3] } else if rgb_named { s } else {
                let (cb, cr) = (s[1]-128, s[2]-128);
                [s[0] + 91881*cr/65536,
                 s[0] - 22553*cb/65536 - 46802*cr/65536,
                 s[0] + 116130*cb/65536]
            };
            let row = if document { py } else { y };
            for i in 0..3 { raster[(row*w+x)*3+i] = rgb[i].clamp(0,255) as u8; }
        }}
        done += 1;
    }
        // All MCUs in this source stripe are now present. Box-average
        // source columns into one output row, carrying partial vertical
        // sums over stripe boundaries until all source rows are decoded.
        if document {
            let stripe_y = my*vmax*8;
            for sy in 0..(h-stripe_y).min(vmax*8) {
                if out_y >= dh { return Err(JPEG_BAD); }
                let end_y = (out_y+1)*h/dh;
                let flush = stripe_y+sy+1 == end_y;
                for x in 0..dw {
                    let (x0,x1) = (x*w/dw,(x+1)*w/dw);
                    let mut sum = [0u32;3];
                    for sx in x0..x1 { for c in 0..3 {
                        sum[c] += raster[(sy*w+sx)*3+c] as u32;
                    }}
                    for c in 0..3 {
                        let offset = (x*3+c)*4;
                        let old = u32::from_le_bytes(sums[offset..offset+4].try_into().map_err(|_| JPEG_BAD)?);
                        let total = old + sum[c];
                        if flush {
                            let area = (x1-x0)*(end_y-out_y*h/dh);
                            pixels[(out_y*dw+x)*3+c] = (total / area as u32) as u8;
                            sums[offset..offset+4].fill(0);
                        } else { sums[offset..offset+4].copy_from_slice(&total.to_le_bytes()); }
                    }
                }
                if flush { out_y += 1; }
            }
        }
    }
    if document {
        if out_y != dh { return Err(JPEG_BAD); }
        while bits.bytes.get(bits.at) == Some(&0xff)
            && bits.bytes.get(bits.at+1) == Some(&0xff) { bits.at += 1; }
        if bits.bytes.get(bits.at..bits.at+2) != Some(&[0xff,0xd9]) { return Err(JPEG_BAD); }
        return Ok((w,h,dw,dh));
    }
    for y in 0..dh { for x in 0..dw {
        let (x0,x1) = (x*w/dw, ((x+1)*w/dw).max(x*w/dw+1));
        let (y0,y1) = (y*h/dh, ((y+1)*h/dh).max(y*h/dh+1));
        let (mut sum, mut n) = ([0u32;3],0u32);
        for sy in y0..y1.min(h) { for sx in x0..x1.min(w) {
            for i in 0..3 { sum[i] += raster[(sy*w+sx)*3+i] as u32; } n += 1;
        }}
        for i in 0..3 { pixels[(y*dw+x)*stride+i] = (sum[i]/n.max(1)) as u8; }
        if rgba { pixels[(y*dw+x)*4+3] = 255; }
    }}
    Ok((w,h,dw,dh))
}

const GIF_BAD: &str = "the GIF picture was damaged or malformed";

/// One GIF87a/89a picture, original and bounded: global and local
/// palettes, transparency, interlace and the LZW stream, checked
/// whole.  An animated GIF draws its first frame and says so in
/// the docs -- nothing here pretends to play it yet.
fn decode_gif_fit(body: &[u8], scratch: &mut [u8], pixels: &mut [u8],
                  max_w: usize, max_h: usize, min_side: usize, rgba: bool)
    -> Result<(usize, usize, usize, usize), &'static str> {
    if body.len() < 13 || !(body.starts_with(b"GIF87a") || body.starts_with(b"GIF89a")) {
        return Err(GIF_BAD);
    }
    let u16le = |at: usize| body.get(at..at+2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let (w, h) = (u16le(6).ok_or(GIF_BAD)?, u16le(8).ok_or(GIF_BAD)?);
    if w < min_side || h < min_side { return Err("the picture is a tracking pixel or tiny icon; skipped"); }
    let stride = if rgba { 4 } else { 3 };
    if w > 1600 || h > 1200 || w * h * stride > scratch.len() { return Err(PNG_BIG); }
    let packed = body[10];
    let mut at = 13usize;
    let mut global = [[0u8; 3]; 256];
    let mut global_len = 0usize;
    if packed & 0x80 != 0 {
        global_len = 1 << ((packed & 7) + 1);
        if at + global_len * 3 > body.len() { return Err(GIF_BAD); }
        for i in 0..global_len { global[i] = [body[at+i*3], body[at+i*3+1], body[at+i*3+2]]; }
        at += global_len * 3;
    }
    // The page colour under anything transparent or uncovered;
    // an RGBA caller gets real transparency instead.
    for i in 0..w * h {
        if rgba {
            scratch[i*4..i*4+4].copy_from_slice(&[0, 0, 0, 0]);
        } else {
            scratch[i*3..i*3+3].copy_from_slice(&[251, 253, 255]);
        }
    }
    let mut transparent: Option<u8> = None;
    loop {
        match body.get(at) {
            Some(0x3b) | None => return Err(GIF_BAD), // no frame at all
            Some(0x21) => { // an extension: read the graphic control, skip the rest
                let label = *body.get(at + 1).ok_or(GIF_BAD)?;
                at += 2;
                loop {
                    let n = *body.get(at).ok_or(GIF_BAD)? as usize;
                    at += 1;
                    if n == 0 { break; }
                    if at + n > body.len() { return Err(GIF_BAD); }
                    if label == 0xf9 && n >= 4 {
                        transparent = (body[at] & 1 != 0).then_some(body[at + 3]);
                    }
                    at += n;
                }
            }
            Some(0x2c) => break,
            _ => return Err(GIF_BAD),
        }
    }
    let (fx, fy) = (u16le(at+1).ok_or(GIF_BAD)?, u16le(at+3).ok_or(GIF_BAD)?);
    let (fw, fh) = (u16le(at+5).ok_or(GIF_BAD)?, u16le(at+7).ok_or(GIF_BAD)?);
    let fpacked = *body.get(at + 9).ok_or(GIF_BAD)?;
    at += 10;
    if fw == 0 || fh == 0 || fx + fw > w || fy + fh > h { return Err(GIF_BAD); }
    let (mut palette, mut palette_len) = (global, global_len);
    if fpacked & 0x80 != 0 {
        palette_len = 1 << ((fpacked & 7) + 1);
        if at + palette_len * 3 > body.len() { return Err(GIF_BAD); }
        for i in 0..palette_len { palette[i] = [body[at+i*3], body[at+i*3+1], body[at+i*3+2]]; }
        at += palette_len * 3;
    }
    if palette_len == 0 { return Err(GIF_BAD); }
    let min_code = *body.get(at).ok_or(GIF_BAD)? as u32;
    at += 1;
    if !(2..=8).contains(&min_code) { return Err(GIF_BAD); }
    // The LZW stream across its sub-blocks, one code at a time.
    let (mut block_end, mut bitbuf, mut bitlen) = (at, 0u32, 0u32);
    let next_byte = |at: &mut usize, block_end: &mut usize| -> Option<u8> {
        if *at >= *block_end {
            let n = *body.get(*at)? as usize;
            *at += 1;
            if n == 0 || *at + n > body.len() { return None; }
            *block_end = *at + n;
        }
        let b = *body.get(*at)?;
        *at += 1;
        Some(b)
    };
    let clear = 1u32 << min_code;
    let end_code = clear + 1;
    let (mut code_size, mut next_code) = (min_code + 1, end_code + 1);
    // Dictionary as (prefix, last byte); a string is walked back
    // and reversed, bounded by the 4096 entries the format allows.
    let mut prefix = [0u16; 4096];
    let mut suffix = [0u8; 4096];
    let mut prev: Option<u32> = None;
    let mut prev_first = 0u8;
    let total = fw * fh;
    let mut written = 0usize;
    let interlaced = fpacked & 0x40 != 0;
    let row_of = |n: usize| -> usize {
        if !interlaced { return n; }
        let mut rest = n;
        for (start, step) in [(0, 8), (4, 8), (2, 4), (1, 2)] {
            let rows = fh.saturating_sub(start).div_ceil(step);
            if rest < rows { return start + rest * step; }
            rest -= rows;
        }
        fh - 1
    };
    'codes: loop {
        while bitlen < code_size {
            match next_byte(&mut at, &mut block_end) {
                Some(b) => { bitbuf |= (b as u32) << bitlen; bitlen += 8; }
                None => break 'codes,
            }
        }
        let code = bitbuf & ((1u32 << code_size) - 1);
        bitbuf >>= code_size;
        bitlen -= code_size;
        if code == clear {
            code_size = min_code + 1;
            next_code = end_code + 1;
            prev = None;
            continue;
        }
        if code == end_code { break; }
        if code > next_code || (code == next_code && prev.is_none()) { return Err(GIF_BAD); }
        // This code's string, reversed into a bounded stack.
        let mut stack = [0u8; 4098];
        let mut n = 0usize;
        let mut walk = code;
        if code == next_code {
            stack[n] = prev_first; n += 1;
            walk = prev.unwrap_or(0);
        }
        while walk > end_code {
            if n >= stack.len() { return Err(GIF_BAD); }
            stack[n] = suffix[walk as usize]; n += 1;
            walk = prefix[walk as usize] as u32;
        }
        if walk >= clear { return Err(GIF_BAD); }
        stack[n] = walk as u8; n += 1;
        let first = stack[n - 1];
        if let Some(p) = prev {
            if next_code < 4096 {
                prefix[next_code as usize] = p as u16;
                suffix[next_code as usize] = first;
                next_code += 1;
                if next_code == (1 << code_size) && code_size < 12 {
                    // GIF grows the code when the next entry no
                    // longer fits the current width.
                    code_size += 1;
                }
            }
        }
        prev = Some(code);
        prev_first = first;
        for k in (0..n).rev() {
            if written >= total { break 'codes; }
            let index = stack[k];
            if Some(index) != transparent {
                if index as usize >= palette_len { return Err(GIF_BAD); }
                let (x, y) = (fx + written % fw, fy + row_of(written / fw));
                if rgba {
                    let p = palette[index as usize];
                    scratch[(y*w+x)*4..(y*w+x)*4+4]
                        .copy_from_slice(&[p[0], p[1], p[2], 255]);
                } else {
                    scratch[(y*w+x)*3..(y*w+x)*3+3]
                        .copy_from_slice(&palette[index as usize]);
                }
            }
            written += 1;
        }
    }
    if written < total { return Err(GIF_BAD); }
    let mut dw = w.min(max_w.max(1));
    let mut dh = (h * dw / w).max(1);
    if dh > max_h.max(1) { dh = max_h.max(1); dw = (w * dh / h).max(1); }
    if dw * dh * stride > pixels.len() { return Err(PNG_BIG); }
    for y in 0..dh { for x in 0..dw {
        let (x0,x1) = (x*w/dw, ((x+1)*w/dw).max(x*w/dw+1));
        let (y0,y1) = (y*h/dh, ((y+1)*h/dh).max(y*h/dh+1));
        let (mut sum, mut n) = ([0u32;4],0u32);
        for sy in y0..y1.min(h) { for sx in x0..x1.min(w) {
            if rgba {
                let a = scratch[(sy*w+sx)*4+3] as u32;
                for i in 0..3 {
                    sum[i] += scratch[(sy*w+sx)*4+i] as u32 * a / 255;
                }
                sum[3] += a;
            } else {
                for i in 0..3 { sum[i] += scratch[(sy*w+sx)*3+i] as u32; }
            }
            n += 1;
        }}
        let n = n.max(1);
        if rgba {
            let a = sum[3] / n;
            for i in 0..3 {
                pixels[(y*dw+x)*4+i] = if a == 0 { 0 } else {
                    ((sum[i] / n) * 255 / a).min(255) as u8
                };
            }
            pixels[(y*dw+x)*4+3] = a as u8;
        } else {
            for i in 0..3 { pixels[(y*dw+x)*3+i] = (sum[i]/n) as u8; }
        }
    }}
    Ok((w,h,dw,dh))
}

/// A picture by its own signature, never its name.
pub fn decode_picture(body: &mut [u8], scratch: &mut [u8], pixels: &mut [u8])
    -> Result<(usize, usize, usize, usize), &'static str> {
    decode_picture_fit(body, scratch, pixels, IMAGE_WIDTH, IMAGE_HEIGHT, 8)
}

/// A picture by its own signature, fitted to a caller's bounds.
/// Photos uses this with the decoders' full source bounds, so a
/// picture on the disk is kept whole, never shrunk to page size;
/// the source bounds themselves (PNG 1600x1200 with 3 MiB of
/// inflated scanlines, baseline JPEG 1280x960) refuse by name.
pub fn decode_picture_fit(body: &mut [u8], scratch: &mut [u8], pixels: &mut [u8],
                          max_w: usize, max_h: usize, min_side: usize)
    -> Result<(usize, usize, usize, usize), &'static str> {
    if body.starts_with(&[0xff, 0xd8]) { decode_jpeg_fit(body, scratch, pixels, max_w, max_h, min_side, false) }
    else if body.starts_with(&[137,80,78,71]) { decode_png_fit(body, scratch, pixels, max_w, max_h, min_side, false) }
    else if body.starts_with(b"GIF8") { decode_gif_fit(body, scratch, pixels, max_w, max_h, min_side, false) }
    else { Err("the picture is not PNG, JPEG or GIF; WebP and SVG are not drawn yet") }
}

/// The same picture fitted to a caller's bounds as straight
/// RGBA: PNG and GIF transparency survives, JPEG is opaque.
/// WIC decodes through this door; the browser and Photos keep
/// the RGB door above, byte for byte.
pub fn decode_picture_rgba_fit(body: &mut [u8], scratch: &mut [u8],
                               pixels: &mut [u8], max_w: usize,
                               max_h: usize, min_side: usize)
    -> Result<(usize, usize, usize, usize), &'static str> {
    if body.starts_with(&[0xff, 0xd8]) { decode_jpeg_fit(body, scratch, pixels, max_w, max_h, min_side, true) }
    else if body.starts_with(&[137,80,78,71]) { decode_png_fit(body, scratch, pixels, max_w, max_h, min_side, true) }
    else if body.starts_with(b"GIF8") { decode_gif_fit(body, scratch, pixels, max_w, max_h, min_side, true) }
    else { Err("the picture is not PNG, JPEG or GIF; WebP and SVG are not drawn yet") }
}

/// One complete-or-truncated HTTP response from net::http_get,
/// against the address it was fetched from.  Truncation at the
/// caller's bound is the caller's fact to display; every other
/// limit found in the headers or the body is returned here.
pub fn render_response(
    raw: &mut [u8], base: &Url, truncated: bool, decoded: &mut [u8],
    out: &mut [u8], links: &mut [Link; MAX_LINKS],
) -> Result<Page, &'static str> {
    render_response_css(raw, base, truncated, decoded, out, links, b"")
}

/// The same page with the linked stylesheets the caller fetched
/// (bounded, concatenated); <style> and inline rules still win
/// their specificity ties by coming later.
pub fn render_response_css(
    raw: &mut [u8],
    base: &Url,
    truncated: bool,
    decoded: &mut [u8],
    out: &mut [u8],
    links: &mut [Link; MAX_LINKS],
    external_css: &[u8],
) -> Result<Page, &'static str> {
    let head = parse_head(raw)?;
    let mut text = Text {
        out,
        len: 0,
        space: false,
        overflow: false,
    };
    let mut page = Page {
        code: head.code,
        status: head.status,
        status_len: head.status_len,
        text_len: 0,
        note: "",
        chunked: head.chunked,
        gzip: false,
        encoded_bytes: 0,
        decoded_bytes: 0,
        incomplete: false,
        text_truncated: false,
        link_count: 0,
        links_omitted: false,
        redirect: [0; MAX_URL],
        redirect_len: 0,
        form: None,
        title: [0; 96],
        title_len: 0,
        cookies: [NO_COOKIE; 4],
        cookie_count: 0,
        cookies_dropped: head.cookies_dropped,
        images: [NO_IMAGE; MAX_IMAGE_CANDIDATES],
        image_count: 0,
        styles: [NO_STYLE; MAX_STYLE_SPANS], style_count: 0,
        page_bg: 0, css_rules: 0, scripts: ScriptSummary::default(),
        sheets: [[0; MAX_URL]; MAX_STYLESHEETS],
        sheet_lens: [0; MAX_STYLESHEETS], sheet_count: 0,
    };
    for at in 0..head.set_cookie_count {
        match parse_cookie(&head.set_cookies[at][..head.set_cookie_lens[at]], base) {
            Some(cookie) => {
                page.cookies[page.cookie_count] = cookie;
                page.cookie_count += 1;
            }
            None => page.cookies_dropped += 1,
        }
    }
    // A redirect the caller may follow, resolved before the body is
    // touched.  One that cannot be followed -- a step down from
    // HTTPS to plain HTTP above all -- keeps its reply text and the
    // exact reason.
    let mut redirect_refusal = "";
    if matches!(head.code, 301 | 302 | 303 | 307 | 308) {
        if head.location_too_long {
            redirect_refusal = "the redirect address is longer than 512 bytes";
        } else if head.location_len == 0 {
            redirect_refusal = "the redirect named no Location";
        } else {
            match resolve_url(base, &head.location[..head.location_len]) {
                Ok(url) if base.https && !url.https => {
                    redirect_refusal =
                        "the redirect stepped down from HTTPS to plain HTTP; not followed";
                }
                Ok(url) => {
                    let (redirect, redirect_len) = canonical(&url);
                    page.redirect = redirect;
                    page.redirect_len = redirect_len;
                    text.bytes(b"Redirecting to ");
                    text.bytes(&page.redirect[..page.redirect_len]);
                    let (len, overflow) = text.finish();
                    page.text_len = len;
                    page.text_truncated = overflow;
                    return Ok(page);
                }
                Err(reason) => redirect_refusal = reason,
            }
        }
    }
    let body_len = if head.chunked {
        decode_chunked(raw, head.body_at, truncated)?
    } else {
        let available = raw.len() - head.body_at;
        match head.content_length {
            Some(named) if !head.chunked => {
                page.incomplete = named > available && !truncated;
                named.min(available)
            }
            _ => available,
        }
    };
    // One gzip layer, decoded whole or refused whole.  A reply the
    // 131072-byte bound cut short cannot pass its CRC, so it is
    // named as truncated instead of fed to the decoder at all.
    let decoded_len = if head.gzip && !head.encoded {
        if truncated {
            return Err(
                "the gzip reply was cut at 131072 bytes, so it cannot be checked; refused whole",
            );
        }
        page.gzip = true;
        page.encoded_bytes = body_len;
        let len = decode_gzip(&raw[head.body_at..head.body_at + body_len], decoded)?;
        page.decoded_bytes = len;
        len
    } else {
        0
    };
    let body = if page.gzip {
        &decoded[..decoded_len]
    } else {
        &raw[head.body_at..head.body_at + body_len]
    };
    page.note = if head.encoded {
        text.bytes(
            b"This server used a compressed encoding Flow does not decode (gzip is the one it does). Nothing was guessed from the encoded bytes.",
        );
        "encoded reply is not decoded"
    } else if head.kind == 3 {
        text.bytes(
            b"This reply is not HTML or plain text, so the text browser did not try to draw it.",
        );
        "unsupported content type"
    } else {
        if (300..400).contains(&head.code) {
            text.bytes(b"Redirect not followed.");
            if head.location_len > 0 {
                text.bytes(b" Location: ");
                for &b in &head.location[..head.location_len.min(160)] {
                    if (0x21..0x7f).contains(&b) {
                        text.byte(b);
                    }
                }
            }
            text.newlines(2);
        }
        if head.kind == 2 || (head.kind == 0 && !body.contains(&b'<')) {
            plain_text(body, &mut text);
        } else {
            let h = html_text(body, base, external_css, &mut text, links);
            page.link_count = h.link_count;
            page.links_omitted = h.links_omitted;
            page.form = h.form;
            page.title = h.title;
            page.title_len = h.title_len;
            page.images = h.images;
            page.image_count = h.image_count;
            page.styles = h.styles;
            page.style_count = h.style_count;
            page.page_bg = h.page_bg;
            page.css_rules = h.css_rules;
            page.scripts = h.scripts;
            page.sheets = h.sheets;
            page.sheet_lens = h.sheet_lens;
            page.sheet_count = h.sheet_count;
        }
        if text.len == 0 {
            text.bytes(b"(the reply had no readable text)");
        }
        match head.code {
            100..=199 => "informational HTTP reply",
            200..=299 => "",
            300..=399 if !redirect_refusal.is_empty() => redirect_refusal,
            300..=399 => "redirect not followed",
            _ => "HTTP error; the reply text is shown",
        }
    };
    let (len, overflow) = text.finish();
    page.text_len = len;
    page.text_truncated = overflow;
    // A link whose text the finish trimmed away is not a link.
    while page.link_count > 0 && links[page.link_count - 1].start >= len {
        page.link_count -= 1;
    }
    if page.link_count > 0 {
        let last = &mut links[page.link_count - 1];
        last.end = last.end.min(len);
    }
    let mut kept = 0;
    for at in 0..page.style_count {
        let mut span = page.styles[at];
        span.end = span.end.min(len);
        if span.end > span.start { page.styles[kept] = span; kept += 1; }
    }
    page.style_count = kept;
    Ok(page)
}

// ---- Flow extensions: declarative, zero-code page filters --------------
//
// A Flow extension is one small text file, not a program.  It can ask
// for exactly one permission (`page-text`) and state bounded
// `hide-line:` / `hide-link:` patterns; this module is the only thing
// that ever acts on it, in place, on text the browser already fetched
// and rendered.  There is no script, no network, no file, no cookie
// and no allocation an extension can reach, which is both the safety
// story and the memory story: an extension costs its fixed slot and
// nothing per page.  This is deliberately NOT a Chrome/WebExtension
// format -- those need a JavaScript engine, DOM, CSS and the
// WebExtension APIs, none of which exist here -- and an unknown key
// or permission is refused by name instead of ignored.

pub const MAX_EXTENSIONS: usize = 4;
pub const MAX_EXTENSION_FILE: usize = 1024;
pub const MAX_EXTENSION_RULES: usize = 8;

#[derive(Clone, Copy)]
pub struct ExtensionRule {
    pub link: bool, // false: hide a text line; true: drop a link by URL
    pub pattern: [u8; 48],
    pub pattern_len: usize,
}

#[derive(Clone, Copy)]
pub struct Extension {
    pub file: [u8; 16],
    pub file_len: usize,
    pub name: [u8; 32],
    pub name_len: usize,
    pub description: [u8; 64],
    pub description_len: usize,
    /// Optional `host:` scope: empty means every site; otherwise
    /// this host and its subdomains only (an IP matches exactly).
    pub host: [u8; 48],
    pub host_len: usize,
    pub rules: [ExtensionRule; MAX_EXTENSION_RULES],
    pub rule_count: usize,
    pub file_bytes: usize,
    pub enabled: bool,
}

pub const NO_EXTENSION: Extension = Extension {
    file: [0; 16],
    file_len: 0,
    name: [0; 32],
    name_len: 0,
    description: [0; 64],
    description_len: 0,
    host: [0; 48],
    host_len: 0,
    rules: [ExtensionRule { link: false, pattern: [0; 48], pattern_len: 0 };
        MAX_EXTENSION_RULES],
    rule_count: 0,
    file_bytes: 0,
    enabled: false,
};

/// What the enabled extensions actually did to one page: the RAM
/// receipt's numbers, measured on the bytes themselves.
#[derive(Clone, Copy, Default)]
pub struct ExtensionStats {
    pub active: usize,
    pub removed_bytes: usize,
    pub removed_lines: usize,
    pub removed_links: usize,
}

/// Parse one whole `.FEX` file strictly.  Format (one `key: value`
/// per line, `#` comments, printable ASCII):
/// `flow-extension: 1`, `name:`, `permission: page-text`, optional
/// `version:` / `description:` / `host:` (one site and its
/// subdomains; absent means every site), then 1..=8 `hide-line:` or
/// `hide-link:` patterns of 2..=48 bytes.  Anything else -- a script
/// key, another permission, a duplicate, a control byte -- refuses
/// the file whole, so a damaged extension never half-applies.
pub fn parse_extension(file: &[u8], bytes: &[u8]) -> Result<Extension, &'static str> {
    if bytes.len() > MAX_EXTENSION_FILE {
        return Err("larger than the 1024-byte extension limit");
    }
    if file.is_empty() || file.len() > 16 {
        return Err("extension file name is too long");
    }
    if bytes.iter().any(|&b| b < 0x20 && b != b'\n' && b != b'\r') || bytes.contains(&0x7f) {
        return Err("not printable text");
    }
    let mut ext = NO_EXTENSION;
    ext.file[..file.len()].copy_from_slice(file);
    ext.file_len = file.len();
    ext.file_bytes = bytes.len();
    ext.enabled = true;
    let (mut format, mut permission, mut version) = (false, false, false);
    for raw in bytes.split(|&b| b == b'\n') {
        let line = raw.strip_suffix(b"\r").unwrap_or(raw).trim_ascii();
        if line.is_empty() || line[0] == b'#' {
            continue;
        }
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            return Err("a line is not 'key: value'");
        };
        let (key, value) = (&line[..colon], line[colon + 1..].trim_ascii());
        // Only a hide-line pattern may be Arabic; names, hosts and
        // URL patterns stay printable ASCII, and Arabic must be
        // valid UTF-8, never loose bytes.
        if key == b"hide-line" {
            if !text_ok(value) {
                return Err("a hide-line pattern is not ASCII/Arabic UTF-8");
            }
        } else if !value.iter().all(|&b| (0x20..0x7f).contains(&b)) {
            return Err("only hide-line patterns may be Arabic");
        }
        match key {
            b"flow-extension" => {
                if format || value != b"1" {
                    return Err("flow-extension must be exactly 1, once");
                }
                format = true;
            }
            b"name" => {
                if ext.name_len > 0 || value.is_empty() || value.len() > ext.name.len() {
                    return Err("name is missing, repeated or over 32 bytes");
                }
                ext.name[..value.len()].copy_from_slice(value);
                ext.name_len = value.len();
            }
            b"description" => {
                if ext.description_len > 0 || value.len() > ext.description.len() {
                    return Err("description is repeated or over 64 bytes");
                }
                ext.description[..value.len()].copy_from_slice(value);
                ext.description_len = value.len();
            }
            b"version" => {
                if version || value.is_empty() || value.len() > 8
                    || !value.iter().all(|&b| b.is_ascii_digit() || b == b'.')
                {
                    return Err("version must be a short number, once");
                }
                version = true;
            }
            b"permission" => {
                if permission || value != b"page-text" {
                    return Err("only the page-text permission exists");
                }
                permission = true;
            }
            b"host" => {
                if ext.host_len > 0
                    || value.is_empty()
                    || value.len() > ext.host.len()
                    || !value
                        .iter()
                        .all(|&b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
                    || value.first().is_some_and(|&b| b == b'.' || b == b'-')
                    || value.last().is_some_and(|&b| b == b'.' || b == b'-')
                    || value.windows(2).any(|w| w == b"..")
                {
                    return Err("host must be one plain host name up to 48 bytes, once");
                }
                ext.host[..value.len()].copy_from_slice(value);
                ext.host_len = value.len();
            }
            b"hide-line" | b"hide-link" => {
                if ext.rule_count == MAX_EXTENSION_RULES {
                    return Err("more than 8 rules");
                }
                if !(2..=48).contains(&value.len()) {
                    return Err("a rule pattern must be 2 to 48 bytes");
                }
                let rule = &mut ext.rules[ext.rule_count];
                rule.link = key == b"hide-link";
                rule.pattern[..value.len()].copy_from_slice(value);
                rule.pattern_len = value.len();
                ext.rule_count += 1;
            }
            _ => return Err("unknown key (no script, network or file access exists)"),
        }
    }
    if !format || !permission || ext.name_len == 0 {
        return Err("flow-extension, name and permission are all required");
    }
    if ext.rule_count == 0 {
        return Err("an extension needs at least one rule");
    }
    Ok(ext)
}

/// Apply the enabled extensions to one rendered page, in place and
/// with no allocation: lines a `hide-line` pattern matches
/// (case-insensitively) are removed whole, links a `hide-link`
/// pattern matches by URL stop being links, and every surviving
/// link's byte range is remapped to the compacted text.  A link
/// whose text sat in a removed line goes with it.
fn host_matches(scope: &[u8], host: &[u8]) -> bool {
    scope.is_empty()
        || host.eq_ignore_ascii_case(scope)
        || (!scope.iter().all(|&b| b.is_ascii_digit() || b == b'.')
            && host.len() > scope.len()
            && host[host.len() - scope.len() - 1] == b'.'
            && host[host.len() - scope.len()..].eq_ignore_ascii_case(scope))
}

pub fn apply_extensions(
    extensions: &[Extension],
    host: &[u8],
    text: &mut [u8],
    text_len: &mut usize,
    links: &mut [Link],
    link_count: &mut usize,
    styles: &mut [StyleSpan; MAX_STYLE_SPANS],
    style_count: &mut usize,
) -> ExtensionStats {
    let mut stats = ExtensionStats::default();
    for ext in extensions
        .iter()
        .filter(|e| e.enabled && host_matches(&e.host[..e.host_len], host))
    {
        stats.active += 1;
        // Segments are lines including their newline, so compaction
        // is one forward pass; the at most 16 links are remapped as
        // their line is kept, with no table of lines anywhere.
        let (mut read, mut write) = (0usize, 0usize);
        let mut moved = [None; MAX_LINKS];
        let old_styles = *styles;
        let old_count = *style_count;
        let mut kept_styles = 0usize;
        while read < *text_len {
            let end = text[read..*text_len]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(*text_len, |i| read + i + 1);
            let hidden = ext.rules[..ext.rule_count].iter().any(|rule| {
                !rule.link
                    && contains_ignore_case(&text[read..end], &rule.pattern[..rule.pattern_len])
            });
            if hidden {
                stats.removed_bytes += end - read;
                stats.removed_lines += 1;
            } else {
                for (i, link) in links[..*link_count].iter().enumerate() {
                    if link.start >= read && link.end <= end {
                        moved[i] = Some((write + link.start - read, write + link.end - read));
                    }
                }
                // CSS ranges are remapped with the lines they
                // survive in, split at a removed line and merged
                // back where kept lines stay neighbours.
                for span in &old_styles[..old_count] {
                    let (a, b) = (span.start.max(read), span.end.min(end));
                    if b <= a { continue; }
                    let mut next = *span;
                    next.start = write + a - read;
                    next.end = write + b - read;
                    if kept_styles > 0 {
                        let prev = &mut styles[kept_styles - 1];
                        if prev.end == next.start && prev.fg == next.fg && prev.bg == next.bg
                            && prev.align == next.align && prev.bold == next.bold
                            && prev.underline == next.underline && prev.block == next.block {
                            prev.end = next.end;
                            continue;
                        }
                    }
                    if kept_styles < MAX_STYLE_SPANS {
                        styles[kept_styles] = next;
                        kept_styles += 1;
                    }
                }
                text.copy_within(read..end, write);
                write += end - read;
            }
            read = end;
        }
        *text_len = write;
        let mut out = 0usize;
        for i in 0..*link_count {
            let mut link = links[i];
            let dropped = ext.rules[..ext.rule_count].iter().any(|rule| {
                rule.link
                    && contains_ignore_case(&link.url[..link.url_len], &rule.pattern[..rule.pattern_len])
            });
            match (dropped, moved[i]) {
                (false, Some((start, end))) => {
                    link.start = start;
                    link.end = end;
                    links[out] = link;
                    out += 1;
                }
                _ => stats.removed_links += 1,
            }
        }
        *link_count = out;
        *style_count = kept_styles;
    }
    stats
}

#[cfg(test)]
mod inert_script_tests {
    use super::*;

    #[test]
    fn raw_script_text_is_neither_page_markup_nor_css() {
        let html = br#"<!-- <style>p {display:none}</style> --><style>p {color:blue}</style>
            <p>Before</p><SCRIPT src='/not-fetched.js'>
            </script-data><a href='/not-a-link'>Hidden link</a><style>p {display:none}</style>
            </ScRiPt ><p>After</p><script-data>Custom tag text</script-data>
            <script>Never visible"#;
        let mut text_buf = [0; 256];
        let mut text = Text { out: &mut text_buf, len: 0, space: false, overflow: false };
        let mut links = [NO_LINK; MAX_LINKS];
        let url = parse_url(b"http://example.invalid/").unwrap();
        let doc = html_text(html, &url, b"", &mut text, &mut links);
        let (n, truncated) = text.finish();
        assert!(!truncated);
        assert_eq!(&text_buf[..n], b"Before\n\nAfter\n\nCustom tag text");
        assert_eq!((doc.scripts.count, doc.css_rules, doc.link_count), (2, 1, 0));
    }

    #[test]
    fn comparisons_and_comments_preserve_visible_text() {
        let html = br#"<!doctype html><style>p {color:blue}</style>
            <p title="a > b">2 < 3 and 4 > 1</p>
            <!-- note > still a comment --> <p>Footer: &lt;ended&gt; and <</p>
            <p hidden>4 < 5</p><!-- no visible tail"#;
        let mut text_buf = [0; 256];
        let mut text = Text { out: &mut text_buf, len: 0, space: false, overflow: false };
        let mut links = [NO_LINK; MAX_LINKS];
        let url = parse_url(b"http://example.invalid/").unwrap();
        let doc = html_text(html, &url, b"", &mut text, &mut links);
        let (n, truncated) = text.finish();
        assert!(!truncated);
        assert_eq!(&text_buf[..n], b"2 < 3 and 4 > 1\n\nFooter: <ended> and <");
        assert_eq!((doc.scripts.count, doc.css_rules, doc.link_count), (0, 1, 0));
    }

    #[test]
    fn forms_with_a_textarea_are_not_offered_for_partial_submission() {
        let mut text_buf = [0; 256];
        let mut links = [NO_LINK; MAX_LINKS];
        let url = parse_url(b"http://example.invalid/").unwrap();
        for (html, usable) in [
            (&br#"<form action='/query'><input name='q'></form>"#[..], true),
            (&br#"<form action='/query'><input name='q'>
                <textarea name='notes'>Plain notes</textarea></form>"#[..], false),
        ] {
            let mut text = Text { out: &mut text_buf, len: 0, space: false, overflow: false };
            let doc = html_text(html, &url, b"", &mut text, &mut links);
            assert_eq!(doc.form.is_some(), usable);
        }
    }

    #[test]
    fn body_noscript_is_readable_when_scripts_do_not_run() {
        let html = br#"<head><title>Fallback</title>
            <noscript><style>p { display:none }</style></noscript></head>
            <body><p>Page</p><script>ignored</script>
            <noscript><style>p { color:blue }</style>
            <p>Use the <a href='/guide'>static guide</a>.</p></noscript></body>"#;
        let mut text_buf = [0; 256];
        let mut text = Text { out: &mut text_buf, len: 0, space: false, overflow: false };
        let mut links = [NO_LINK; MAX_LINKS];
        let url = parse_url(b"http://example.invalid/").unwrap();
        let doc = html_text(html, &url, b"", &mut text, &mut links);
        let (n, truncated) = text.finish();
        assert!(!truncated);
        assert_eq!(&text_buf[..n], b"Page\n\nUse the static guide.");
        assert_eq!((doc.scripts.count, doc.css_rules, doc.link_count), (1, 1, 1));
        assert_eq!(&links[0].url[..links[0].url_len], b"http://example.invalid/guide");
        assert_eq!(&text_buf[links[0].start..links[0].end], b"static guide");
    }

    #[test]
    fn nested_templates_stay_outside_the_rendered_page() {
        let html = br#"<p>Before</p><template>
            <template><p>Inner content</p></template>
            <style>p {color:red}</style><p>Outer content</p>
            <script>const markup = '</template>';</script>
            </template><style>p {color:blue}</style><p>After</p>"#;
        let mut text_buf = [0; 256];
        let mut text = Text { out: &mut text_buf, len: 0, space: false, overflow: false };
        let mut links = [NO_LINK; MAX_LINKS];
        let url = parse_url(b"http://example.invalid/").unwrap();
        let doc = html_text(html, &url, b"", &mut text, &mut links);
        let (n, truncated) = text.finish();
        assert!(!truncated);
        assert_eq!(&text_buf[..n], b"Before\n\nAfter");
        assert_eq!((doc.scripts.count, doc.css_rules, doc.link_count), (0, 1, 0));
    }

    #[test]
    fn script_metadata_borrows_raw_attributes_and_bounded_body() {
        let tag = br#"ScRiPt TYPE="text/example" SRC="/a&amp;b" src="/duplicate""#;
        let body = b"raw </script-data>&amp;</SCRIPT >tail";
        let script = script_element(body, 0, tag);
        assert_eq!(script.src, Some(b"/a&amp;b".as_slice()));
        assert_eq!(script.kind, Some(b"text/example".as_slice()));
        assert_eq!(script.body, b"raw </script-data>&amp;");
        assert_eq!(&body[script.next.unwrap()..], b"tail");
        let unclosed = script_element(b"remaining", 0, b"script src");
        assert_eq!(unclosed.src, Some(b"".as_slice()));
        assert_eq!(unclosed.kind, None);
        assert_eq!(unclosed.body, b"remaining");
        assert_eq!(unclosed.next, None);
    }

    #[test]
    fn script_kind_distinguishes_metadata_from_executable_mime_types() {
        use ScriptKind::*;
        for (kind, language, expected) in [
            (None, None, Classic),
            (Some(b"".as_slice()), Some(b"vbscript".as_slice()), Classic),
            (None, Some(b"JavaScript1.5".as_slice()), Classic),
            (None, Some(b" javascript".as_slice()), DataOrUnknown),
            (Some(b" \tText/JaVaScRiPt\r".as_slice()), None, Classic),
            (Some(b"text/javascript; charset=utf-8".as_slice()), None, DataOrUnknown),
            (Some(b"application/ld+json".as_slice()), None, DataOrUnknown),
            (Some(b"text&#47;javascript".as_slice()), None, DataOrUnknown),
            (Some(b" ".as_slice()), None, DataOrUnknown),
            (Some(b"MoDuLe".as_slice()), None, Module),
            (Some(b" module ".as_slice()), None, DataOrUnknown),
            (Some(b"IMPORTMAP".as_slice()), None, ImportMap),
            (Some(b"speculationrules".as_slice()), None, SpeculationRules),
        ] {
            assert_eq!(script_kind(kind, language), expected, "{kind:?} {language:?}");
        }
    }

    #[test]
    fn script_summary_is_not_a_fetch_list() {
        let html = br#"<script src="/asset.js">fallback</script>
            <template><script src="/template.js"></script></template>
            <!-- <script src="/comment.js"></script> -->
            <script type="application/json">{}</script><script>unfinished"#;
        let mut text_buf = [0; 256];
        let mut text = Text { out: &mut text_buf, len: 0, space: false, overflow: false };
        let mut links = [NO_LINK; MAX_LINKS];
        let url = parse_url(b"http://example.invalid/").unwrap();
        let doc = html_text(html, &url, b"", &mut text, &mut links);
        assert_eq!(text.finish(), (0, false));
        assert_eq!(doc.link_count, 0);
        assert_eq!(doc.scripts, ScriptSummary {
            count: 3, with_src: 1, with_type: 1, body_bytes: 20, unclosed: 1,
            classic: 2, data_or_unknown: 1, ..ScriptSummary::default()
        });
    }

}
