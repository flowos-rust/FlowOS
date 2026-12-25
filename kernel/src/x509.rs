//! X.509 certificate and signature checking for https.rs.
//!
//! Original code from the public specifications (RFC 5280 X.509,
//! RFC 8446 for CertificateVerify, FIPS 186-5 ECDSA, RFC 8017 RSA).
//! What is real here: a strict DER parser for v3 certificates,
//! validity, subject alternative names (DNS and IPv4, never a CN
//! fallback), basic constraints with path length, key and extended
//! key usage, ordered chain building to a caller-supplied trust
//! anchor, ECDSA P-256/SHA-256 and RSA PKCS#1 v1.5/SHA-256 chain
//! signatures, and TLS 1.3 CertificateVerify for
//! ecdsa_secp256r1_sha256 and rsa_pss_rsae_sha256.
//!
//! What is deliberately absent: no revocation (CRL/OCSP), no
//! Certificate Transparency, no name constraints or policy
//! processing (a critical extension we do not process is a refusal,
//! never a skip), no P-384/P-521, Ed25519, SHA-384/512 or RSA-PSS
//! chain signatures, and no cross-signed path search (the chain must
//! arrive ordered, so a cross-signed intermediate or a root sent in
//! the chain can still be refused by name).  The roots themselves
//! are Mozilla's website roots on disk (roots.rs, chosen by the author
//! on 2026-12-16): https.rs checks the leaf and intermediates whole,
//! loads only the one root whose subject issued the top, honours
//! Mozilla's server distrust-after date against the leaf's notBefore,
//! and only then may a request exist.  A trust anchor's own
//! self-signature is not verified, as in any browser -- the store is
//! what trusts it -- so an old RSA root self-signed with SHA-1 or
//! SHA-384 can still verify a SHA-256 intermediate; its key, dates,
//! CA shape and usage are checked strictly all the same, and a
//! P-384 root key is still unsupported.  The Terminal's `certcheck`
//! diagnostic stays offline.
//!
//! Honesty: unaudited cryptography.  Verification works on public
//! values only, so the arithmetic makes no side-channel claim; every
//! length is checked before use and malformed DER is refused whole.

use super::account::{sha256, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Malformed,
    Unsupported,
    NotYetValid,
    Expired,
    WrongHost,
    Untrusted,
    BadSignature,
    NotCa,
    BadUsage,
    ChainTooLong,
    Distrusted,
}

impl Error {
    pub fn name(self) -> &'static str {
        match self {
            Error::Malformed => "malformed certificate",
            Error::Unsupported => "unsupported certificate or algorithm",
            Error::NotYetValid => "certificate is not valid yet",
            Error::Expired => "certificate has expired",
            Error::WrongHost => "certificate is for a different host",
            Error::Untrusted => "no trusted issuer for this chain",
            Error::BadSignature => "signature does not verify",
            Error::NotCa => "issuer is not a CA",
            Error::BadUsage => "key usage does not allow this",
            Error::ChainTooLong => "certificate chain is too long",
            Error::Distrusted => "Mozilla distrusts this root for newer certificates",
        }
    }
}

type R<T> = Result<T, Error>;
pub const MAX_CERTIFICATE: usize = 8192;
pub const MAX_CHAIN: usize = 5;

// ---- strict DER --------------------------------------------------------------

#[derive(Clone, Copy)]
struct Tlv<'a> {
    tag: u8,
    value: &'a [u8],
    full: &'a [u8],
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Reader { data, at: 0 }
    }
    fn done(&self) -> bool {
        self.at == self.data.len()
    }
    fn next(&mut self) -> R<Tlv<'a>> {
        let start = self.at;
        let tag = *self.data.get(self.at).ok_or(Error::Malformed)?;
        self.at += 1;
        if tag & 0x1f == 0x1f {
            return Err(Error::Malformed); // no multi-byte tags in a certificate
        }
        let first = *self.data.get(self.at).ok_or(Error::Malformed)?;
        self.at += 1;
        let len = if first < 0x80 {
            first as usize
        } else {
            let n = (first & 0x7f) as usize;
            if n == 0 || n > 3 {
                return Err(Error::Malformed); // indefinite or absurd
            }
            let bytes = self
                .data
                .get(self.at..self.at + n)
                .ok_or(Error::Malformed)?;
            if bytes[0] == 0 {
                return Err(Error::Malformed); // non-minimal
            }
            self.at += n;
            let len = bytes.iter().fold(0usize, |a, &b| a << 8 | b as usize);
            if len < 0x80 {
                return Err(Error::Malformed); // should have been short form
            }
            len
        };
        let value = self
            .data
            .get(self.at..self.at + len)
            .ok_or(Error::Malformed)?;
        self.at += len;
        Ok(Tlv {
            tag,
            value,
            full: &self.data[start..self.at],
        })
    }
    fn expect(&mut self, tag: u8) -> R<Tlv<'a>> {
        let tlv = self.next()?;
        if tlv.tag == tag {
            Ok(tlv)
        } else {
            Err(Error::Malformed)
        }
    }
    fn finish(self) -> R<()> {
        if self.done() {
            Ok(())
        } else {
            Err(Error::Malformed)
        }
    }
}

fn one(data: &[u8], tag: u8) -> R<Tlv<'_>> {
    let mut r = Reader::new(data);
    let tlv = r.expect(tag)?;
    r.finish()?;
    Ok(tlv)
}

fn check_oid(oid: &[u8]) -> R<()> {
    if oid.is_empty() || oid.len() > 32 {
        return Err(Error::Malformed);
    }
    let mut at = 1;
    while at < oid.len() {
        if oid[at] == 0x80 {
            return Err(Error::Malformed); // non-minimal arc
        }
        while at < oid.len() && oid[at] & 0x80 != 0 {
            at += 1;
        }
        at += 1;
    }
    if at != oid.len() {
        return Err(Error::Malformed);
    }
    Ok(())
}

/// A positive, minimal DER INTEGER, returned without a sign byte.
fn positive(tlv: Tlv<'_>) -> R<&[u8]> {
    if tlv.tag != 0x02 || tlv.value.is_empty() || tlv.value[0] & 0x80 != 0 {
        return Err(Error::Malformed);
    }
    if tlv.value.len() > 1 && tlv.value[0] == 0 {
        if tlv.value[1] & 0x80 == 0 {
            return Err(Error::Malformed);
        }
        Ok(&tlv.value[1..])
    } else {
        Ok(tlv.value)
    }
}

fn boolean(tlv: Tlv<'_>) -> R<bool> {
    match tlv.value {
        [0] => Ok(false),
        [0xff] => Ok(true),
        _ => Err(Error::Malformed),
    }
}

fn bit_string(tlv: Tlv<'_>) -> R<(u8, &[u8])> {
    if tlv.tag != 0x03 || tlv.value.is_empty() || tlv.value[0] > 7 {
        return Err(Error::Malformed);
    }
    let unused = tlv.value[0];
    let bytes = &tlv.value[1..];
    if bytes.is_empty() && unused != 0 {
        return Err(Error::Malformed);
    }
    if unused > 0 && bytes[bytes.len() - 1] & ((1u8 << unused) - 1) != 0 {
        return Err(Error::Malformed);
    }
    Ok((unused, bytes))
}

// ---- certificate shape --------------------------------------------------------

const OID_EC: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const OID_P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
const OID_ECDSA_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
const OID_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
const OID_RSA_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b];
const OID_SAN: &[u8] = &[0x55, 0x1d, 0x11];
const OID_BASIC: &[u8] = &[0x55, 0x1d, 0x13];
const OID_KEY_USAGE: &[u8] = &[0x55, 0x1d, 0x0f];
const OID_EXT_USAGE: &[u8] = &[0x55, 0x1d, 0x25];
const OID_SERVER_AUTH: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01];
const OID_ANY_USAGE: &[u8] = &[0x55, 0x1d, 0x25, 0x00];

#[derive(Clone, Copy, PartialEq, Eq)]
enum SigAlg {
    EcdsaSha256,
    RsaSha256,
    /// A trust anchor's own self-signature, never verified and never
    /// accepted on a certificate from the wire (see the header).
    AnchorOnly,
}

#[derive(Clone, Copy)]
pub enum PublicKey<'a> {
    EcP256(&'a [u8]),
    Rsa { modulus: &'a [u8], exponent: u32 },
}

#[derive(Clone, Copy)]
pub struct Certificate<'a> {
    tbs: &'a [u8],
    issuer: &'a [u8],
    subject: &'a [u8],
    pub not_before: i64,
    pub not_after: i64,
    pub key: PublicKey<'a>,
    sig_alg: SigAlg,
    signature: &'a [u8],
    san: Option<&'a [u8]>,
    pub is_ca: bool,
    path_len: Option<u8>,
    key_usage: Option<u16>,
    ext_usage: Option<&'a [u8]>,
}

fn algorithm(tlv: Tlv<'_>) -> R<(&[u8], Option<Tlv<'_>>)> {
    if tlv.tag != 0x30 {
        return Err(Error::Malformed);
    }
    let mut r = Reader::new(tlv.value);
    let oid = r.expect(0x06)?.value;
    check_oid(oid)?;
    let params = if r.done() { None } else { Some(r.next()?) };
    r.finish()?;
    Ok((oid, params))
}

fn signature_algorithm(tlv: Tlv<'_>, anchor: bool) -> R<SigAlg> {
    let (oid, params) = algorithm(tlv)?;
    if oid == OID_ECDSA_SHA256 && params.is_none() {
        Ok(SigAlg::EcdsaSha256)
    } else if oid == OID_RSA_SHA256 && params.is_some_and(|p| p.tag == 0x05 && p.value.is_empty()) {
        Ok(SigAlg::RsaSha256)
    } else if anchor {
        // The OID and parameters were still parsed strictly above, and
        // the inner and outer algorithms must still match byte for
        // byte; only the self-signature itself is not Flow's to check.
        Ok(SigAlg::AnchorOnly)
    } else {
        Err(Error::Unsupported)
    }
}

fn check_name(tlv: Tlv<'_>, may_be_empty: bool) -> R<()> {
    if tlv.tag != 0x30 || (tlv.value.is_empty() && !may_be_empty) {
        return Err(Error::Malformed);
    }
    let mut rdns = Reader::new(tlv.value);
    while !rdns.done() {
        let set = rdns.expect(0x31)?;
        if set.value.is_empty() {
            return Err(Error::Malformed);
        }
        let mut attrs = Reader::new(set.value);
        while !attrs.done() {
            let attr = attrs.expect(0x30)?;
            let mut r = Reader::new(attr.value);
            check_oid(r.expect(0x06)?.value)?;
            r.next()?; // the value; names are compared as DER, never displayed as trust
            r.finish()?;
        }
    }
    Ok(())
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}

/// Unix seconds for a civil UTC time, for the RTC caller.  The RTC
/// holds whatever the firmware says; nothing here invents a timezone.
pub fn unix_time(y: u16, mo: u8, d: u8, h: u8, mi: u8, s: u8) -> Option<i64> {
    let (y, mo, d) = (y as i64, mo as i64, d as i64);
    if !(1970..=2100).contains(&y) || !(1..=12).contains(&mo) || h > 23 || mi > 59 || s > 59 {
        return None;
    }
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if d < 1 || d > days[(mo - 1) as usize] {
        return None;
    }
    Some(days_from_civil(y, mo, d) * 86400 + h as i64 * 3600 + mi as i64 * 60 + s as i64)
}

fn cert_time(tlv: Tlv<'_>) -> R<i64> {
    let text = tlv.value;
    let (year, rest) = match tlv.tag {
        0x17 if text.len() == 13 => {
            let yy = digits(&text[..2])?;
            (if yy >= 50 { 1900 + yy } else { 2000 + yy }, &text[2..])
        }
        0x18 if text.len() == 15 => (digits(&text[..4])?, &text[4..]),
        _ => return Err(Error::Malformed),
    };
    if rest[10] != b'Z' {
        return Err(Error::Malformed); // Zulu only, as RFC 5280 requires
    }
    unix_time(
        year as u16,
        digits(&rest[0..2])? as u8,
        digits(&rest[2..4])? as u8,
        digits(&rest[4..6])? as u8,
        digits(&rest[6..8])? as u8,
        digits(&rest[8..10])? as u8,
    )
    .ok_or(Error::Malformed)
}

fn digits(text: &[u8]) -> R<i64> {
    let mut n = 0i64;
    for &b in text {
        if !b.is_ascii_digit() {
            return Err(Error::Malformed);
        }
        n = n * 10 + (b - b'0') as i64;
    }
    Ok(n)
}

fn public_key(tlv: Tlv<'_>) -> R<PublicKey<'_>> {
    if tlv.tag != 0x30 {
        return Err(Error::Malformed);
    }
    let mut r = Reader::new(tlv.value);
    let (oid, params) = algorithm(r.next()?)?;
    let (unused, bits) = bit_string(r.next()?)?;
    r.finish()?;
    if unused != 0 {
        return Err(Error::Malformed);
    }
    if oid == OID_EC {
        let p = params.ok_or(Error::Unsupported)?;
        if p.tag != 0x06 || p.value != OID_P256 {
            return Err(Error::Unsupported);
        }
        if bits.len() != 65 || bits[0] != 4 {
            return Err(Error::Malformed);
        }
        p256_point(bits)?; // on the curve, or it is not a key
        Ok(PublicKey::EcP256(bits))
    } else if oid == OID_RSA {
        if !params.is_some_and(|p| p.tag == 0x05 && p.value.is_empty()) {
            return Err(Error::Malformed);
        }
        let seq = one(bits, 0x30)?;
        let mut r = Reader::new(seq.value);
        let modulus = positive(r.next()?)?;
        let exponent = positive(r.next()?)?;
        r.finish()?;
        let bits_len = modulus.len() * 8 - modulus[0].leading_zeros() as usize;
        if !(2048..=4096).contains(&bits_len)
            || modulus[modulus.len() - 1] & 1 == 0
            || exponent.len() > 4
        {
            return Err(Error::Unsupported);
        }
        let e = exponent.iter().fold(0u32, |a, &b| a << 8 | b as u32);
        if e < 3 || e & 1 == 0 {
            return Err(Error::Unsupported);
        }
        Ok(PublicKey::Rsa {
            modulus,
            exponent: e,
        })
    } else {
        Err(Error::Unsupported)
    }
}

/// One certificate from the wire: only the signature algorithms
/// Flow really verifies.
pub fn parse<'a>(der: &'a [u8]) -> R<Certificate<'a>> {
    parse_shaped(der, false)
}

/// One trust anchor from the checked root store: the same strict
/// shape, key, dates and extensions, with only its self-signature
/// algorithm allowed to be one Flow does not verify (header).
pub fn parse_anchor<'a>(der: &'a [u8]) -> R<Certificate<'a>> {
    parse_shaped(der, true)
}

fn parse_shaped<'a>(der: &'a [u8], anchor: bool) -> R<Certificate<'a>> {
    if der.len() > MAX_CERTIFICATE {
        return Err(Error::Unsupported);
    }
    let outer = one(der, 0x30)?;
    let mut r = Reader::new(outer.value);
    let tbs = r.expect(0x30)?;
    let outer_alg = r.next()?;
    let sig_alg = signature_algorithm(outer_alg, anchor)?;
    let (unused, signature) = bit_string(r.next()?)?;
    r.finish()?;
    if unused != 0 || signature.is_empty() {
        return Err(Error::Malformed);
    }

    let mut t = Reader::new(tbs.value);
    let version = t.expect(0xa0)?;
    if one(version.value, 0x02)?.value != [2] {
        return Err(Error::Unsupported); // v3 only
    }
    let serial = positive(t.next()?)?;
    if serial.len() > 20 {
        return Err(Error::Malformed);
    }
    if t.next()?.full != outer_alg.full {
        return Err(Error::Malformed); // inner and outer algorithms must match
    }
    let issuer = t.next()?;
    check_name(issuer, false)?;
    let validity = t.expect(0x30)?;
    let mut v = Reader::new(validity.value);
    let not_before = cert_time(v.next()?)?;
    let not_after = cert_time(v.next()?)?;
    v.finish()?;
    if not_after < not_before {
        return Err(Error::Malformed);
    }
    let subject = t.next()?;
    check_name(subject, true)?;
    let key = public_key(t.next()?)?;

    let (mut san, mut ext_usage) = (None, None);
    let (mut is_ca, mut path_len, mut key_usage) = (false, None, None);
    let mut seen_extensions = false;
    while !t.done() {
        let field = t.next()?;
        match field.tag {
            0x81 | 0x82 => {} // unique identifiers: present, never trusted
            0xa3 if !seen_extensions => {
                seen_extensions = true;
                let seq = one(field.value, 0x30)?;
                let mut exts = Reader::new(seq.value);
                let mut seen: [&[u8]; 16] = [&[]; 16];
                let mut count = 0;
                while !exts.done() {
                    let ext = exts.expect(0x30)?;
                    let mut e = Reader::new(ext.value);
                    let oid = e.expect(0x06)?.value;
                    check_oid(oid)?;
                    if count == seen.len() || seen[..count].contains(&oid) {
                        return Err(Error::Malformed);
                    }
                    seen[count] = oid;
                    count += 1;
                    let mut next = e.next()?;
                    let critical = if next.tag == 0x01 {
                        let c = boolean(next)?;
                        next = e.next()?;
                        c
                    } else {
                        false
                    };
                    if next.tag != 0x04 {
                        return Err(Error::Malformed);
                    }
                    e.finish()?;
                    let value = next.value;
                    if oid == OID_SAN {
                        one(value, 0x30)?;
                        san = Some(value);
                    } else if oid == OID_EXT_USAGE {
                        one(value, 0x30)?;
                        ext_usage = Some(value);
                    } else if oid == OID_BASIC {
                        let seq = one(value, 0x30)?;
                        let mut b = Reader::new(seq.value);
                        if !b.done() {
                            let first = b.next()?;
                            if first.tag == 0x01 {
                                is_ca = boolean(first)?;
                                if !b.done() {
                                    let n = positive(b.next()?)?;
                                    if n.len() != 1 {
                                        return Err(Error::Malformed);
                                    }
                                    path_len = Some(n[0]);
                                }
                            } else {
                                return Err(Error::Malformed);
                            }
                        }
                        b.finish()?;
                        if path_len.is_some() && !is_ca {
                            return Err(Error::Malformed);
                        }
                    } else if oid == OID_KEY_USAGE {
                        let (unused, bytes) = bit_string(one(value, 0x03)?)?;
                        if bytes.is_empty() || bytes.len() > 2 || unused > 7 {
                            return Err(Error::Malformed);
                        }
                        let mut bits = 0u16;
                        for i in 0..16 {
                            if bytes.get(i / 8).is_some_and(|b| b & (0x80 >> (i % 8)) != 0) {
                                bits |= 1 << i;
                            }
                        }
                        key_usage = Some(bits);
                    } else if critical {
                        // Name constraints, policies, anything else we do
                        // not process: a critical extension is a refusal.
                        return Err(Error::Unsupported);
                    }
                }
            }
            _ => return Err(Error::Malformed),
        }
    }
    Ok(Certificate {
        tbs: tbs.full,
        issuer: issuer.full,
        subject: subject.full,
        not_before,
        not_after,
        key,
        sig_alg,
        signature,
        san,
        is_ca,
        path_len,
        key_usage,
        ext_usage,
    })
}

fn usage_allows(cert: &Certificate, ca: bool) -> R<()> {
    if let Some(bits) = cert.key_usage {
        let wanted = if ca { 1 << 5 } else { 1 }; // keyCertSign / digitalSignature
        if bits & wanted == 0 {
            return Err(Error::BadUsage);
        }
    }
    if let Some(eku) = cert.ext_usage {
        let seq = one(eku, 0x30)?;
        let mut r = Reader::new(seq.value);
        let mut ok = false;
        while !r.done() {
            let oid = r.expect(0x06)?.value;
            check_oid(oid)?;
            // A leaf must name serverAuth itself; a CA may carry anyEKU.
            ok |= oid == OID_SERVER_AUTH || (ca && oid == OID_ANY_USAGE);
        }
        if !ok {
            return Err(Error::BadUsage);
        }
    }
    Ok(())
}

fn valid_at(cert: &Certificate, now: i64) -> R<()> {
    if now < cert.not_before {
        Err(Error::NotYetValid)
    } else if now > cert.not_after {
        Err(Error::Expired)
    } else {
        Ok(())
    }
}

fn dns_matches(pattern: &[u8], host: &[u8]) -> bool {
    if pattern.is_empty()
        || !pattern.iter().all(|b| b.is_ascii_graphic())
        || pattern.contains(&b'_')
    {
        return false;
    }
    if let Some(rest) = pattern.strip_prefix(b"*.") {
        // One label only, and the rest must itself be a real domain.
        if rest.contains(&b'*') || !rest.contains(&b'.') {
            return false;
        }
        return match host.iter().position(|&b| b == b'.') {
            Some(i) if i > 0 => host[i + 1..].eq_ignore_ascii_case(rest),
            _ => false,
        };
    }
    !pattern.contains(&b'*') && pattern.eq_ignore_ascii_case(host)
}

fn host_matches(cert: &Certificate, host: &[u8]) -> R<()> {
    let host = host.strip_suffix(b".").unwrap_or(host);
    if host.is_empty()
        || host.len() > 253
        || !host
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        || host
            .split(|&b| b == b'.')
            .any(|l| l.is_empty() || l.len() > 63)
    {
        return Err(Error::WrongHost);
    }
    let san = cert.san.ok_or(Error::WrongHost)?; // no CN fallback, ever
    let seq = one(san, 0x30)?;
    let mut r = Reader::new(seq.value);
    let ipv4 = parse_ipv4(host);
    while !r.done() {
        let name = r.next()?;
        match name.tag {
            0x82 if ipv4.is_none() && dns_matches(name.value, host) => return Ok(()),
            0x87 if ipv4.is_some_and(|ip| name.value == ip) => return Ok(()),
            _ => {}
        }
    }
    Err(Error::WrongHost)
}

fn parse_ipv4(host: &[u8]) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut parts = host.split(|&b| b == b'.');
    for slot in &mut out {
        let p = parts.next()?;
        if p.is_empty() || p.len() > 3 || (p.len() > 1 && p[0] == b'0') {
            return None;
        }
        *slot = digits(p).ok().filter(|n| *n <= 255)? as u8;
    }
    parts.next().is_none().then_some(out)
}

fn verify_signature(cert: &Certificate, issuer: &Certificate) -> R<()> {
    let digest = sha256(cert.tbs);
    let ok = match (cert.sig_alg, issuer.key) {
        (SigAlg::EcdsaSha256, PublicKey::EcP256(point)) => {
            ecdsa_verify(point, &digest, cert.signature)
        }
        (SigAlg::RsaSha256, PublicKey::Rsa { modulus, exponent }) => {
            rsa_pkcs1_sha256(modulus, exponent, &digest, cert.signature)
        }
        _ => return Err(Error::Unsupported),
    };
    if ok {
        Ok(())
    } else {
        Err(Error::BadSignature)
    }
}

/// The leaf and intermediates, checked whole before any root is
/// loaded: every signature between them, validity, CA and usage
/// rules, path length, and the host against the SAN.  Keeping this
/// apart from the anchor is what lets roots.rs load only the one
/// matching Mozilla root, and what keeps a wrong-host or expired
/// leaf named as itself even when no root would trust it.
pub struct CheckedChain<'a> {
    certs: [Option<Certificate<'a>>; MAX_CHAIN],
    count: usize,
    now: i64,
}

impl<'a> CheckedChain<'a> {
    /// The DER name that issued the top certificate: the root
    /// store's whole question.
    pub fn issuer(&self) -> &'a [u8] {
        self.certs[self.count - 1].unwrap().issuer
    }

    fn finish_anchor(
        &self,
        anchor: Certificate,
        distrust_after: Option<i64>,
    ) -> R<Certificate<'a>> {
        let leaf = self.certs[0].unwrap();
        let top = self.certs[self.count - 1].unwrap();
        if anchor.subject != top.issuer {
            return Err(Error::Untrusted);
        }
        if !anchor.is_ca {
            return Err(Error::NotCa);
        }
        usage_allows(&anchor, true)?;
        valid_at(&anchor, self.now)?;
        if anchor.path_len.is_some_and(|p| self.count - 1 > p as usize) {
            return Err(Error::ChainTooLong);
        }
        if distrust_after.is_some_and(|cutoff| leaf.not_before > cutoff) {
            return Err(Error::Distrusted);
        }
        verify_signature(&top, &anchor)?;
        Ok(leaf)
    }

    /// Finish against the one loaded root.  An unsupported root key
    /// (P-384, say) is named unsupported, never blurred into
    /// untrusted, and there is no override.
    pub fn finish(
        &self,
        anchor_der: &[u8],
        distrust_after: Option<i64>,
    ) -> R<Certificate<'a>> {
        self.finish_anchor(parse_anchor(anchor_der)?, distrust_after)
    }
}

pub fn check_chain<'a>(chain: &[&'a [u8]], host: &[u8], now: i64) -> R<CheckedChain<'a>> {
    if chain.is_empty() {
        return Err(Error::Malformed);
    }
    if chain.len() > MAX_CHAIN {
        return Err(Error::ChainTooLong);
    }
    let mut certs: [Option<Certificate>; MAX_CHAIN] = [None; MAX_CHAIN];
    for (i, der) in chain.iter().enumerate() {
        certs[i] = Some(parse(der)?);
    }
    let leaf = certs[0].unwrap();
    if leaf.is_ca {
        return Err(Error::BadUsage);
    }
    usage_allows(&leaf, false)?;
    valid_at(&leaf, now)?;
    host_matches(&leaf, host)?;
    for i in 1..chain.len() {
        let ca = certs[i].unwrap();
        if !ca.is_ca {
            return Err(Error::NotCa);
        }
        usage_allows(&ca, true)?;
        valid_at(&ca, now)?;
        if ca.path_len.is_some_and(|p| (i - 1) > p as usize) {
            return Err(Error::ChainTooLong);
        }
        if certs[i - 1].unwrap().issuer != ca.subject {
            return Err(Error::Untrusted);
        }
        verify_signature(&certs[i - 1].unwrap(), &ca)?;
    }
    Ok(CheckedChain {
        certs,
        count: chain.len(),
        now,
    })
}

/// The whole check against anchors already in hand, for the offline
/// diagnostic and the host tests.  The browser's path is check_chain
/// plus the one root roots.rs loads; both end in the same finish.
pub fn verify_chain<'a>(
    chain: &[&'a [u8]],
    anchors: &[&[u8]],
    host: &[u8],
    now: i64,
) -> R<Certificate<'a>> {
    let checked = check_chain(chain, host, now)?;
    for der in anchors {
        let Ok(anchor) = parse_anchor(der) else { continue };
        if anchor.subject != checked.issuer() {
            continue;
        }
        return checked.finish_anchor(anchor, None);
    }
    Err(Error::Untrusted)
}

/// TLS 1.3 CertificateVerify (RFC 8446 4.4.3) for the two schemes
/// Flow's ClientHello offers.  Only meaningful after verify_chain.
pub fn verify_certificate_verify(
    leaf: &Certificate,
    scheme: u16,
    transcript_hash: &[u8; 32],
    signature: &[u8],
) -> R<()> {
    let mut h = Sha256::new();
    h.update(&[b' '; 64]);
    h.update(b"TLS 1.3, server CertificateVerify");
    h.update(&[0]);
    h.update(transcript_hash);
    let digest = h.finish();
    let ok = match (scheme, leaf.key) {
        (0x0403, PublicKey::EcP256(point)) => ecdsa_verify(point, &digest, signature),
        (0x0804, PublicKey::Rsa { modulus, exponent }) => {
            rsa_pss_sha256(modulus, exponent, &digest, signature)
        }
        _ => return Err(Error::Unsupported),
    };
    if ok {
        Ok(())
    } else {
        Err(Error::BadSignature)
    }
}

// ---- P-256 ECDSA verification (public values only) ----------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
struct U256([u64; 4]);

const ZERO: U256 = U256([0; 4]);
const ONE: U256 = U256([1, 0, 0, 0]);
const P: U256 = U256([
    0xffff_ffff_ffff_ffff,
    0x0000_0000_ffff_ffff,
    0,
    0xffff_ffff_0000_0001,
]);
const N: U256 = U256([
    0xf3b9_cac2_fc63_2551,
    0xbce6_faad_a717_9e84,
    0xffff_ffff_ffff_ffff,
    0xffff_ffff_0000_0000,
]);
const B: U256 = U256([
    0x3bce_3c3e_27d2_604b,
    0x651d_06b0_cc53_b0f6,
    0xb3eb_bd55_7698_86bc,
    0x5ac6_35d8_aa3a_93e7,
]);
const GX: U256 = U256([
    0xf4a1_3945_d898_c296,
    0x7703_7d81_2deb_33a0,
    0xf8bc_e6e5_63a4_40f2,
    0x6b17_d1f2_e12c_4247,
]);
const GY: U256 = U256([
    0xcbb6_4068_37bf_51f5,
    0x2bce_3357_6b31_5ece,
    0x8ee7_eb4a_7c0f_9e16,
    0x4fe3_42e2_fe1a_7f9b,
]);

fn u256_bytes(bytes: &[u8]) -> U256 {
    let mut out = [0u64; 4];
    for (i, &b) in bytes.iter().rev().enumerate() {
        out[i / 8] |= (b as u64) << (i % 8 * 8);
    }
    U256(out)
}

fn cmp(a: &U256, b: &U256) -> core::cmp::Ordering {
    for i in (0..4).rev() {
        if a.0[i] != b.0[i] {
            return a.0[i].cmp(&b.0[i]);
        }
    }
    core::cmp::Ordering::Equal
}

fn add_raw(a: U256, b: U256) -> (U256, bool) {
    let mut out = [0u64; 4];
    let mut carry = false;
    for i in 0..4 {
        let (s, c1) = a.0[i].overflowing_add(b.0[i]);
        let (s, c2) = s.overflowing_add(carry as u64);
        out[i] = s;
        carry = c1 || c2;
    }
    (U256(out), carry)
}

fn sub_raw(a: U256, b: U256) -> U256 {
    let mut out = [0u64; 4];
    let mut borrow = false;
    for i in 0..4 {
        let (s, c1) = a.0[i].overflowing_sub(b.0[i]);
        let (s, c2) = s.overflowing_sub(borrow as u64);
        out[i] = s;
        borrow = c1 || c2;
    }
    U256(out)
}

fn addm(a: U256, b: U256, m: U256) -> U256 {
    let (s, carry) = add_raw(a, b);
    if carry || cmp(&s, &m) != core::cmp::Ordering::Less {
        sub_raw(s, m)
    } else {
        s
    }
}

fn subm(a: U256, b: U256, m: U256) -> U256 {
    if cmp(&a, &b) == core::cmp::Ordering::Less {
        add_raw(a, sub_raw(m, b)).0
    } else {
        sub_raw(a, b)
    }
}

fn mulm(a: U256, b: U256, m: U256) -> U256 {
    let mut product = [0u64; 8];
    for i in 0..4 {
        let mut carry = 0u128;
        for j in 0..4 {
            let at = product[i + j] as u128 + a.0[i] as u128 * b.0[j] as u128 + carry;
            product[i + j] = at as u64;
            carry = at >> 64;
        }
        product[i + 4] = carry as u64;
    }
    // Bitwise reduction: simple, obviously bounded, public values.
    let mut rem = [0u64; 5];
    for i in (0..512).rev() {
        let mut carry = (product[i / 64] >> (i % 64)) & 1;
        for limb in &mut rem {
            let next = *limb >> 63;
            *limb = *limb << 1 | carry;
            carry = next;
        }
        let over = rem[4] > 0
            || cmp(&U256([rem[0], rem[1], rem[2], rem[3]]), &m) != core::cmp::Ordering::Less;
        if over {
            let mut borrow = false;
            for j in 0..5 {
                let sub = if j < 4 { m.0[j] } else { 0 };
                let (s, c1) = rem[j].overflowing_sub(sub);
                let (s, c2) = s.overflowing_sub(borrow as u64);
                rem[j] = s;
                borrow = c1 || c2;
            }
        }
    }
    U256([rem[0], rem[1], rem[2], rem[3]])
}

fn invm(a: U256, m: U256) -> U256 {
    // Fermat: both moduli here are prime and a is never zero.
    let e = sub_raw(m, U256([2, 0, 0, 0]));
    let mut out = ONE;
    for i in (0..256).rev() {
        out = mulm(out, out, m);
        if e.0[i / 64] >> (i % 64) & 1 == 1 {
            out = mulm(out, a, m);
        }
    }
    out
}

fn small(n: u64) -> U256 {
    U256([n, 0, 0, 0])
}

#[derive(Clone, Copy)]
struct Point {
    x: U256,
    y: U256,
    z: U256,
}

const INFINITY: Point = Point {
    x: ZERO,
    y: ONE,
    z: ZERO,
};

fn double(p: Point) -> Point {
    if p.z == ZERO || p.y == ZERO {
        return INFINITY;
    }
    let yy = mulm(p.y, p.y, P);
    let s = mulm(small(4), mulm(p.x, yy, P), P);
    let zz = mulm(p.z, p.z, P);
    let m = mulm(small(3), mulm(subm(p.x, zz, P), addm(p.x, zz, P), P), P);
    let x = subm(mulm(m, m, P), addm(s, s, P), P);
    let y = subm(
        mulm(m, subm(s, x, P), P),
        mulm(small(8), mulm(yy, yy, P), P),
        P,
    );
    Point {
        x,
        y,
        z: mulm(small(2), mulm(p.y, p.z, P), P),
    }
}

fn add_points(a: Point, b: Point) -> Point {
    if a.z == ZERO {
        return b;
    }
    if b.z == ZERO {
        return a;
    }
    let z1z1 = mulm(a.z, a.z, P);
    let z2z2 = mulm(b.z, b.z, P);
    let u1 = mulm(a.x, z2z2, P);
    let u2 = mulm(b.x, z1z1, P);
    let s1 = mulm(a.y, mulm(b.z, z2z2, P), P);
    let s2 = mulm(b.y, mulm(a.z, z1z1, P), P);
    if u1 == u2 {
        return if s1 == s2 { double(a) } else { INFINITY };
    }
    let h = subm(u2, u1, P);
    let r = subm(s2, s1, P);
    let h2 = mulm(h, h, P);
    let h3 = mulm(h, h2, P);
    let x = subm(
        subm(mulm(r, r, P), h3, P),
        mulm(small(2), mulm(u1, h2, P), P),
        P,
    );
    let y = subm(mulm(r, subm(mulm(u1, h2, P), x, P), P), mulm(s1, h3, P), P);
    Point {
        x,
        y,
        z: mulm(h, mulm(a.z, b.z, P), P),
    }
}

fn scalar_mul(k: U256, p: Point) -> Point {
    let mut out = INFINITY;
    for i in (0..256).rev() {
        out = double(out);
        if k.0[i / 64] >> (i % 64) & 1 == 1 {
            out = add_points(out, p);
        }
    }
    out
}

fn p256_point(bytes: &[u8]) -> R<Point> {
    let x = u256_bytes(&bytes[1..33]);
    let y = u256_bytes(&bytes[33..65]);
    if cmp(&x, &P) != core::cmp::Ordering::Less || cmp(&y, &P) != core::cmp::Ordering::Less {
        return Err(Error::Malformed);
    }
    // y^2 = x^3 - 3x + b
    let left = mulm(y, y, P);
    let right = addm(
        subm(mulm(mulm(x, x, P), x, P), mulm(small(3), x, P), P),
        B,
        P,
    );
    if left != right {
        return Err(Error::Malformed);
    }
    Ok(Point { x, y, z: ONE })
}

fn ecdsa_verify(point: &[u8], digest: &[u8; 32], signature: &[u8]) -> bool {
    let Ok(q) = p256_point(point) else {
        return false;
    };
    let Ok(seq) = one(signature, 0x30) else {
        return false;
    };
    let mut r = Reader::new(seq.value);
    let (Ok(a), Ok(b)) = (r.next(), r.next()) else {
        return false;
    };
    if r.finish().is_err() {
        return false;
    }
    let (Ok(rb), Ok(sb)) = (positive(a), positive(b)) else {
        return false;
    };
    if rb.len() > 32 || sb.len() > 32 {
        return false;
    }
    let (rr, ss) = (u256_bytes(rb), u256_bytes(sb));
    let in_range = |v: &U256| *v != ZERO && cmp(v, &N) == core::cmp::Ordering::Less;
    if !in_range(&rr) || !in_range(&ss) {
        return false;
    }
    let mut z = u256_bytes(digest);
    if cmp(&z, &N) != core::cmp::Ordering::Less {
        z = sub_raw(z, N);
    }
    let w = invm(ss, N);
    let sum = add_points(
        scalar_mul(
            mulm(z, w, N),
            Point {
                x: GX,
                y: GY,
                z: ONE,
            },
        ),
        scalar_mul(mulm(rr, w, N), q),
    );
    if sum.z == ZERO {
        return false;
    }
    let zi = invm(sum.z, P);
    let mut x = mulm(sum.x, mulm(zi, zi, P), P);
    if cmp(&x, &N) != core::cmp::Ordering::Less {
        x = sub_raw(x, N);
    }
    x == rr
}

// ---- RSA verification (2048..4096 bits, public exponent only) -----------------

type Big = [u64; 64];

fn big_bytes(bytes: &[u8]) -> Big {
    let mut out = [0u64; 64];
    for (i, &b) in bytes.iter().rev().enumerate() {
        out[i / 8] |= (b as u64) << (i % 8 * 8);
    }
    out
}

fn big_mulm(a: &Big, b: &Big, m: &Big, limbs: usize) -> Big {
    let mut product = [0u64; 128];
    for i in 0..limbs {
        let mut carry = 0u128;
        for j in 0..limbs {
            let at = product[i + j] as u128 + a[i] as u128 * b[j] as u128 + carry;
            product[i + j] = at as u64;
            carry = at >> 64;
        }
        product[i + limbs] = carry as u64;
    }
    let mut rem = [0u64; 65];
    for i in (0..limbs * 128).rev() {
        let mut carry = (product[i / 64] >> (i % 64)) & 1;
        for limb in rem.iter_mut().take(limbs + 1) {
            let next = *limb >> 63;
            *limb = *limb << 1 | carry;
            carry = next;
        }
        let mut over = rem[limbs] > 0;
        if !over {
            over = true;
            for j in (0..limbs).rev() {
                if rem[j] != m[j] {
                    over = rem[j] > m[j];
                    break;
                }
            }
        }
        if over {
            let mut borrow = false;
            for j in 0..=limbs {
                let sub = if j < limbs { m[j] } else { 0 };
                let (s, c1) = rem[j].overflowing_sub(sub);
                let (s, c2) = s.overflowing_sub(borrow as u64);
                rem[j] = s;
                borrow = c1 || c2;
            }
        }
    }
    let mut out = [0u64; 64];
    out[..limbs].copy_from_slice(&rem[..limbs]);
    out
}

/// The encoded message, exactly modulus-sized, or None.
fn rsa_public(modulus: &[u8], exponent: u32, signature: &[u8]) -> Option<([u8; 512], usize)> {
    if signature.len() != modulus.len() || signature >= modulus {
        return None;
    }
    let limbs = modulus.len().div_ceil(8);
    let m = big_bytes(modulus);
    let base = big_bytes(signature);
    let mut out = [0u64; 64];
    out[0] = 1;
    for i in (0..32).rev() {
        out = big_mulm(&out, &out, &m, limbs);
        if exponent >> i & 1 == 1 {
            out = big_mulm(&out, &base, &m, limbs);
        }
    }
    let mut bytes = [0u8; 512];
    for i in 0..modulus.len() {
        bytes[modulus.len() - 1 - i] = (out[i / 8] >> (i % 8 * 8)) as u8;
    }
    Some((bytes, modulus.len()))
}

fn rsa_pkcs1_sha256(modulus: &[u8], e: u32, digest: &[u8; 32], signature: &[u8]) -> bool {
    let Some((em, k)) = rsa_public(modulus, e, signature) else {
        return false;
    };
    // DigestInfo for SHA-256, then the digest; everything else is
    // checked byte for byte, so no padding oracle shape survives.
    const PREFIX: &[u8] = &[
        0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01,
        0x05, 0x00, 0x04, 0x20,
    ];
    let tail = PREFIX.len() + 32;
    k >= tail + 11
        && em[0] == 0
        && em[1] == 1
        && em[2..k - tail - 1].iter().all(|&b| b == 0xff)
        && em[k - tail - 1] == 0
        && &em[k - tail..k - 32] == PREFIX
        && &em[k - 32..k] == digest
}

fn rsa_pss_sha256(modulus: &[u8], e: u32, digest: &[u8; 32], signature: &[u8]) -> bool {
    // TLS 1.3 rsa_pss_rsae_sha256: MGF1-SHA-256, 32-byte salt.
    let Some((em, k)) = rsa_public(modulus, e, signature) else {
        return false;
    };
    let mod_bits = modulus.len() * 8 - modulus[0].leading_zeros() as usize;
    let em_bits = mod_bits - 1;
    if k < 32 + 32 + 2 || em[k - 1] != 0xbc {
        return false;
    }
    let lead = k * 8 - em_bits;
    if lead >= 8 || em[0] >> (8 - lead) != 0 {
        return false;
    }
    let (masked, hash) = (&em[..k - 33], &em[k - 33..k - 1]);
    let mut db = [0u8; 512];
    let mut at = 0;
    let mut counter = 0u32;
    while at < masked.len() {
        let mut h = Sha256::new();
        h.update(hash);
        h.update(&counter.to_be_bytes());
        let block = h.finish();
        let take = (masked.len() - at).min(32);
        for i in 0..take {
            db[at + i] = masked[at + i] ^ block[i];
        }
        at += take;
        counter += 1;
    }
    if lead > 0 {
        db[0] &= 0xffu8 >> lead;
    }
    let salt_at = masked.len() - 32;
    if db[..salt_at - 1].iter().any(|&b| b != 0) || db[salt_at - 1] != 1 {
        return false;
    }
    let mut h = Sha256::new();
    h.update(&[0; 8]);
    h.update(digest);
    h.update(&db[salt_at..masked.len()]);
    h.finish() == hash
}
