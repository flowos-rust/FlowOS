//! One verified TLS 1.3 HTTPS GET over a byte stream.
//!
//! This is the join the earlier phases refused to fake: tls.rs (the
//! key schedule, X25519, ChaCha20-Poly1305 records, strict hellos)
//! and x509.rs (strict DER, ordered chains, host, dates, usage and
//! ECDSA P-256 / RSA signatures) meet net.rs's bidirectional TCP
//! stream here, and only in this order -- ClientHello, ServerHello,
//! the encrypted server flight, the WHOLE certificate check against
//! the one matching Mozilla root, CertificateVerify, the server
//! Finished MAC, and only then a client Finished and the first
//! application byte.  Any failure at any step ends the connection
//! with no request sent and no page shown; there is no
//! proceed-anyway path anywhere in this file.
//!
//! The roots are Mozilla's website roots on disk (roots.rs; the author
//! chose Mozilla roots explicitly on 2026-12-16).  The caller hashes
//! the whole store against the kernel's compiled-in hash before DNS
//! or any packet, and this file asks it for exactly one thing, only
//! after the leaf and intermediates have checked whole: the one root
//! whose subject issued the top certificate, loaded into the named
//! root buffer below with Mozilla's distrust-after date when it has
//! one.  No root, a damaged store, a distrusted newer leaf or a root
//! key Flow cannot verify (P-384) all end the connection by name.
//! Revocation and Certificate Transparency still do not exist here,
//! and nothing here pretends they do.
//!
//! Bounds, said where they bite: TLS 1.3 only, the one
//! ChaCha20-Poly1305 suite, X25519 only, no PSK or 0-RTT or
//! resumption (session tickets are read and dropped), no client
//! certificates, no HelloRetryRequest, no KeyUpdate, one
//! ServerHello record, a server flight of at most 16384 bytes, at
//! most five certificates with no certificate extensions (Flow
//! asked for no OCSP staple or SCT), and a reply that must end with
//! close_notify unless the caller's buffer cut it first -- a silent
//! TCP close is truncation until proven otherwise.  ALPN, when the
//! server answers it, must be http/1.1 exactly.  Entropy is the
//! caller's 96 RDRAND bytes or no connection at all (account.rs).
//! The cryptography is original and unaudited, as tls.rs says.

use super::account::wipe;
use super::{tls, x509};

/// A bidirectional byte stream: net.rs's TCP in the kernel, a real
/// socket in the host test.  `read_some` returns 0 only for an
/// orderly end of stream; silence and resets are errors.
pub trait Transport {
    fn read_some(&mut self, out: &mut [u8]) -> Result<usize, &'static str>;
    fn write_all(&mut self, bytes: &[u8]) -> Result<(), &'static str>;
}

/// The connection's whole named workspace: one wire record, the
/// server flight, and the one root certificate loaded for this
/// chain.  Measured by the browser's RAM receipt as
/// `size_of::<Workspace>()`, never estimated.
pub struct Workspace {
    record: [u8; 5 + tls::MAX_CIPHERTEXT],
    flight: [u8; 16384],
    root: [u8; x509::MAX_CERTIFICATE],
}

impl Workspace {
    pub const fn new() -> Self {
        Workspace {
            record: [0; 5 + tls::MAX_CIPHERTEXT],
            flight: [0; 16384],
            root: [0; x509::MAX_CERTIFICATE],
        }
    }
}

/// The one root a trust lookup loaded into the workspace: its length
/// there, and Mozilla's server distrust-after date when it has one.
pub struct Root {
    pub len: usize,
    pub distrust_after: Option<i64>,
}

/// Given the DER name that issued the checked top certificate and a
/// buffer, load the one trusted root with that subject, or None.
/// The kernel's is roots.rs over FLOWCA/ROOTS.BIN; the host test may
/// name a throwaway anchor instead, outside the shipped image.
pub type Trust<'a> = dyn FnMut(&[u8], &mut [u8]) -> Result<Option<Root>, &'static str> + 'a;

pub struct Reply {
    pub bytes: usize,
    pub truncated: bool,
    /// Certificates the server sent and Flow verified whole.
    pub certificates: usize,
    /// Bytes of the one root loaded from disk for this chain.
    pub root_bytes: usize,
}

fn cert_error(e: x509::Error) -> &'static str {
    match e {
        x509::Error::Malformed => "HTTPS refused: malformed certificate; no request was sent",
        x509::Error::Unsupported => {
            "HTTPS refused: unsupported certificate or algorithm; no request was sent"
        }
        x509::Error::NotYetValid => {
            "HTTPS refused: certificate is not valid yet; no request was sent"
        }
        x509::Error::Expired => "HTTPS refused: certificate has expired; no request was sent",
        x509::Error::WrongHost => {
            "HTTPS refused: certificate is for a different host; no request was sent"
        }
        x509::Error::Untrusted => {
            "HTTPS refused: no trusted issuer for this chain; no request was sent"
        }
        x509::Error::BadSignature => {
            "HTTPS refused: signature does not verify; no request was sent"
        }
        x509::Error::NotCa => "HTTPS refused: issuer is not a CA; no request was sent",
        x509::Error::BadUsage => {
            "HTTPS refused: key usage does not allow this; no request was sent"
        }
        x509::Error::ChainTooLong => {
            "HTTPS refused: certificate chain is too long; no request was sent"
        }
        x509::Error::Distrusted => {
            "HTTPS refused: Mozilla distrusts this root for newer certificates; no request was sent"
        }
    }
}

fn u24(bytes: &[u8]) -> usize {
    ((bytes[0] as usize) << 16) | ((bytes[1] as usize) << 8) | bytes[2] as usize
}

/// Fill `out` whole; Ok(false) only for an orderly end before the
/// first byte, so a record boundary and a cut record never blur.
fn read_exact<T: Transport>(t: &mut T, out: &mut [u8]) -> Result<bool, &'static str> {
    let mut done = 0;
    while done < out.len() {
        let n = t.read_some(&mut out[done..])?;
        if n == 0 {
            return if done == 0 {
                Ok(false)
            } else {
                Err("the TLS connection closed in the middle of a record")
            };
        }
        done += n;
    }
    Ok(true)
}

/// One wire record into the workspace: its type and fragment length,
/// or None for an orderly TCP end at a record boundary.  Every
/// header byte is checked before the fragment is read at all.
fn read_record<T: Transport>(
    t: &mut T,
    record: &mut [u8; 5 + tls::MAX_CIPHERTEXT],
) -> Result<Option<(u8, usize)>, &'static str> {
    if !read_exact(t, &mut record[..5])? {
        return Ok(None);
    }
    let kind = record[0];
    if !matches!(kind, 20..=23) || record[1] != 0x03 || record[2] != 0x03 {
        return Err("what answered was not a TLS 1.3 record");
    }
    let fragment = u16::from_be_bytes([record[3], record[4]]) as usize;
    if fragment > tls::MAX_CIPHERTEXT || (kind != 23 && fragment > tls::MAX_PLAINTEXT) {
        return Err("a TLS record past the RFC's size bounds");
    }
    if fragment > 0 && !read_exact(t, &mut record[5..5 + fragment])? {
        return Err("the TLS connection closed in the middle of a record");
    }
    Ok(Some((kind, fragment)))
}

/// The one legacy ChangeCipherSpec a TLS 1.3 server may send for
/// middleboxes, exactly one byte of 1, or it is not that.
fn change_cipher_spec(kind: u8, fragment: usize, record: &[u8]) -> bool {
    kind == 20 && fragment == 1 && record[5] == 1
}

/// Whole handshake messages in `flight`: how many bytes they cover,
/// and whether a Finished ends them exactly.  A claimed length past
/// the flight bound is a refusal, not a longer wait.
fn flight_state(flight: &[u8]) -> Result<Option<usize>, &'static str> {
    let mut at = 0;
    while at + 4 <= flight.len() {
        let len = u24(&flight[at + 1..at + 4]);
        if len > 16384 {
            return Err("a TLS handshake message past Flow's 16384-byte flight bound");
        }
        if at + 4 + len > flight.len() {
            return Ok(None);
        }
        let finished = flight[at] == 20;
        at += 4 + len;
        if finished {
            if at != flight.len() {
                return Err("bytes after the server Finished in its flight");
            }
            return Ok(Some(at));
        }
    }
    Ok(None)
}

fn extensions_ok(body: &[u8]) -> Result<(), &'static str> {
    // EncryptedExtensions: one block, only what Flow offered there
    // (SNI, supported groups, ALPN), nothing duplicated, and ALPN
    // http/1.1 exactly when answered.
    let bad = "malformed or unoffered EncryptedExtensions";
    if body.len() < 2 || u16::from_be_bytes([body[0], body[1]]) as usize != body.len() - 2 {
        return Err(bad);
    }
    let mut at = 2;
    let mut seen = [false; 3];
    while at < body.len() {
        if at + 4 > body.len() {
            return Err(bad);
        }
        let kind = u16::from_be_bytes([body[at], body[at + 1]]);
        let len = u16::from_be_bytes([body[at + 2], body[at + 3]]) as usize;
        let Some(value) = body.get(at + 4..at + 4 + len) else {
            return Err(bad);
        };
        let slot = match kind {
            0 if value.is_empty() => 0,
            10 if value.len() >= 4
                && u16::from_be_bytes([value[0], value[1]]) as usize == value.len() - 2
                && (value.len() - 2) % 2 == 0 =>
            {
                1
            }
            16 => {
                if value != [0, 9, 8, b'h', b't', b't', b'p', b'/', b'1', b'.', b'1'] {
                    return Err("the server chose an ALPN protocol Flow did not offer");
                }
                2
            }
            _ => return Err(bad),
        };
        if seen[slot] {
            return Err(bad);
        }
        seen[slot] = true;
        at += 4 + len;
    }
    Ok(())
}

/// One HTTPS GET: `request` is the caller's whole HTTP/1.1 request,
/// sent only after the certificate, the host, the dates, every
/// signature and both Finished MACs have verified.  `host` is what
/// the certificate must name; `trust` loads the one matching root;
/// `server_name` is the SNI (empty for an
/// address).  `entropy` is 96 RDRAND bytes and is wiped either way.
#[allow(clippy::too_many_arguments)]
pub fn get<T: Transport>(
    transport: &mut T,
    host: &[u8],
    server_name: &[u8],
    request: &[u8],
    trust: &mut Trust,
    now: i64,
    entropy: &mut [u8; 96],
    out: &mut [u8],
    workspace: &mut Workspace,
) -> Result<Reply, &'static str> {
    let result = inner(
        transport,
        host,
        server_name,
        request,
        trust,
        now,
        entropy,
        out,
        workspace,
    );
    wipe(entropy);
    wipe(&mut workspace.record);
    wipe(&mut workspace.flight);
    wipe(&mut workspace.root);
    result
}

#[allow(clippy::too_many_arguments)]
fn inner<T: Transport>(
    t: &mut T,
    host: &[u8],
    server_name: &[u8],
    request: &[u8],
    trust: &mut Trust,
    now: i64,
    entropy: &[u8; 96],
    out: &mut [u8],
    w: &mut Workspace,
) -> Result<Reply, &'static str> {
    if request.is_empty() || request.len() > tls::MAX_PLAINTEXT {
        return Err("the HTTP request does not fit one TLS record");
    }
    let mut random = [0u8; 32];
    let mut session_id = [0u8; 32];
    let mut private = [0u8; 32];
    random.copy_from_slice(&entropy[..32]);
    session_id.copy_from_slice(&entropy[32..64]);
    private.copy_from_slice(&entropy[64..]);

    let n = tls::client_hello(
        server_name,
        &random,
        &session_id,
        &tls::x25519_public(&private),
        &mut w.record,
    )?;
    let mut transcript = tls::Transcript::new();
    transcript.update(&w.record[5..n]);
    t.write_all(&w.record[..n])?;

    // ServerHello, one plaintext handshake record exactly.
    let (kind, fragment) =
        read_record(t, &mut w.record)?.ok_or("the server closed before its ServerHello")?;
    if kind == 21 {
        return Err("the server sent a TLS alert instead of a ServerHello");
    }
    if kind != 22 {
        return Err("the first TLS record was not a ServerHello");
    }
    let server = tls::parse_server_hello(&w.record[5..5 + fragment], &session_id)?;
    transcript.update(&w.record[5..5 + fragment]);
    let shared = tls::x25519(&private, &server.key_share)
        .ok_or("the server's X25519 share is a low-order point")?;
    wipe(&mut private);
    let secrets = tls::handshake_secrets(&shared, &transcript.clone().finish());
    let server_keys = tls::traffic_keys(&secrets.server);

    // The encrypted flight, record by record, until its Finished is
    // whole.  A damaged tag ends the connection here; nothing is
    // resynchronised and nothing has been sent but the hello.
    let mut flight_len = 0usize;
    let mut sequence = 0u64;
    let mut ccs_seen = false;
    while flight_state(&w.flight[..flight_len])?.is_none() {
        let (kind, fragment) = read_record(t, &mut w.record)?
            .ok_or("the server closed in the middle of its TLS flight")?;
        if change_cipher_spec(kind, fragment, &w.record) && !ccs_seen {
            ccs_seen = true;
            continue;
        }
        if kind != 23 {
            return Err("a plaintext record inside the encrypted TLS flight");
        }
        let (inner_type, len) =
            tls::decrypt_record(&server_keys, sequence, &mut w.record[..5 + fragment])?;
        sequence += 1;
        if inner_type == 21 {
            return Err("the server sent a TLS alert in its flight");
        }
        if inner_type != 22 {
            return Err("application data before the server Finished");
        }
        if len > w.flight.len() - flight_len {
            return Err("the TLS server flight is past Flow's 16384-byte bound");
        }
        w.flight[flight_len..flight_len + len].copy_from_slice(&w.record[5..5 + len]);
        flight_len += len;
    }
    let flight = &w.flight[..flight_len];

    // Exactly EncryptedExtensions, Certificate, CertificateVerify,
    // Finished -- a certificate request is named, never answered.
    let mut messages: [(u8, usize, usize); 4] = [(0, 0, 0); 4];
    let mut count = 0;
    let mut at = 0;
    while at < flight.len() {
        let len = u24(&flight[at + 1..at + 4]);
        if flight[at] == 13 {
            return Err("the server asked for a client certificate, which Flow does not have");
        }
        if count == 4 {
            return Err("more TLS flight messages than a server flight may hold");
        }
        messages[count] = (flight[at], at, 4 + len);
        count += 1;
        at += 4 + len;
    }
    if count != 4
        || messages[0].0 != 8
        || messages[1].0 != 11
        || messages[2].0 != 15
        || messages[3].0 != 20
    {
        return Err("the TLS flight was not extensions, certificate, verify, Finished");
    }
    let message = |i: usize| &flight[messages[i].1..messages[i].1 + messages[i].2];
    extensions_ok(&message(0)[4..])?;
    transcript.update(message(0));

    // The certificate list: no context, one to five DER certificates,
    // no entry extensions, every length exact.
    let body = &message(1)[4..];
    let bad = "a malformed TLS Certificate message";
    if body.len() < 4 || body[0] != 0 || u24(&body[1..4]) != body.len() - 4 {
        return Err(bad);
    }
    let mut chain: [&[u8]; x509::MAX_CHAIN] = [&[]; x509::MAX_CHAIN];
    let mut certificates = 0;
    let mut at = 4;
    while at < body.len() {
        if at + 3 > body.len() || certificates == x509::MAX_CHAIN {
            return Err(if certificates == x509::MAX_CHAIN {
                "HTTPS refused: certificate chain is too long; no request was sent"
            } else {
                bad
            });
        }
        let len = u24(&body[at..at + 3]);
        let Some(der) = body.get(at + 3..at + 3 + len) else {
            return Err(bad);
        };
        let Some(ext) = body.get(at + 3 + len..at + 5 + len) else {
            return Err(bad);
        };
        if der.is_empty() || der.len() > x509::MAX_CERTIFICATE {
            return Err("HTTPS refused: a certificate past 8192 bytes; no request was sent");
        }
        if ext != [0, 0] {
            return Err("certificate extensions Flow did not ask for (no OCSP or SCT here)");
        }
        chain[certificates] = der;
        certificates += 1;
        at += 5 + len;
    }
    if certificates == 0 {
        return Err("the server sent no certificate");
    }
    transcript.update(message(1));

    // The whole check, before anything else is believed: leaf and
    // intermediates first (every signature between them, dates at
    // the RTC's time, CA and usage rules, this host against the
    // SAN), then the one root whose subject issued the top, loaded
    // from the checked store and finished against it.
    let checked =
        x509::check_chain(&chain[..certificates], host, now).map_err(cert_error)?;
    let Some(root) = trust(checked.issuer(), &mut w.root)? else {
        return Err(cert_error(x509::Error::Untrusted));
    };
    if root.len == 0 || root.len > w.root.len() {
        return Err("HTTPS refused: the root store answered with no certificate");
    }
    let root_bytes = root.len;
    let leaf = checked
        .finish(&w.root[..root.len], root.distrust_after)
        .map_err(cert_error)?;

    // CertificateVerify proves the peer holds the leaf's key, over
    // the transcript through the Certificate.
    let body = &message(2)[4..];
    if body.len() < 4 || u16::from_be_bytes([body[2], body[3]]) as usize != body.len() - 4 {
        return Err("a malformed CertificateVerify");
    }
    x509::verify_certificate_verify(
        &leaf,
        u16::from_be_bytes([body[0], body[1]]),
        &transcript.clone().finish(),
        &body[4..],
    )
    .map_err(cert_error)?;
    transcript.update(message(2));

    // The server Finished MAC over the transcript through the verify.
    let finished = &message(3)[4..];
    if finished.len() != 32
        || !tls::constant_time_eq(
            &tls::finished_mac(&secrets.server, &transcript.clone().finish()),
            finished,
        )
    {
        return Err("HTTPS refused: the server Finished MAC does not verify; no request was sent");
    }
    transcript.update(message(3));
    let through_finished = transcript.finish();
    let (client_secret, server_secret) =
        tls::application_secrets(&secrets.secret, &through_finished);

    // Only now: our Finished, then the request itself.
    let client_keys = tls::traffic_keys(&secrets.client);
    let mut finished_message = [0u8; 36];
    finished_message[..4].copy_from_slice(&[20, 0, 0, 32]);
    finished_message[4..].copy_from_slice(&tls::finished_mac(&secrets.client, &through_finished));
    let n = tls::encrypt_record(&client_keys, 0, 22, &finished_message, &mut w.record)?;
    t.write_all(&w.record[..n])?;
    let app_client = tls::traffic_keys(&client_secret);
    let app_server = tls::traffic_keys(&server_secret);
    let n = tls::encrypt_record(&app_client, 0, 23, request, &mut w.record)?;
    t.write_all(&w.record[..n])?;

    // Application records until close_notify or the caller's bound.
    // Session tickets are dropped (no resumption is offered or kept);
    // a KeyUpdate is refused by name rather than half-honoured.
    let mut received = 0usize;
    let mut truncated = false;
    let mut sequence = 0u64;
    loop {
        let Some((kind, fragment)) = read_record(t, &mut w.record)? else {
            return Err("the TLS connection closed without close_notify; reply not trusted");
        };
        if change_cipher_spec(kind, fragment, &w.record) && !ccs_seen {
            ccs_seen = true;
            continue;
        }
        if kind != 23 {
            return Err("a plaintext record inside the TLS reply");
        }
        let (inner_type, len) =
            tls::decrypt_record(&app_server, sequence, &mut w.record[..5 + fragment])?;
        sequence += 1;
        match inner_type {
            23 => {
                let take = len.min(out.len() - received);
                out[received..received + take].copy_from_slice(&w.record[5..5 + take]);
                received += take;
                if take < len {
                    truncated = true;
                    break;
                }
            }
            22 => {
                let mut at = 5;
                while at < 5 + len {
                    if at + 4 > 5 + len {
                        return Err("a cut post-handshake TLS message");
                    }
                    let message_len = u24(&w.record[at + 1..at + 4]);
                    if at + 4 + message_len > 5 + len {
                        return Err("a cut post-handshake TLS message");
                    }
                    match w.record[at] {
                        4 => {} // a session ticket: dropped, never kept
                        24 => {
                            return Err(
                                "the server asked for a TLS KeyUpdate, which Flow does not do",
                            )
                        }
                        _ => return Err("an unexpected post-handshake TLS message"),
                    }
                    at += 4 + message_len;
                }
            }
            21 => {
                if len == 2 && w.record[6] == 0 {
                    break; // close_notify: the reply is whole
                }
                return Err("the server ended the TLS reply with an alert");
            }
            _ => return Err("a TLS record with an unexpected inner type"),
        }
    }
    // Our own close_notify, best effort: the reply is already whole
    // or already cut at the announced bound.
    if let Ok(n) = tls::encrypt_record(&app_client, 1, 21, &[1, 0], &mut w.record) {
        let _ = t.write_all(&w.record[..n]);
    }
    Ok(Reply {
        bytes: received,
        truncated,
        certificates,
        root_bytes,
    })
}
