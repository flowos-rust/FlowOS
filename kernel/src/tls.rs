//! The TLS 1.3 foundation under https.rs.
//!
//! What is here, written originally from the public specifications
//! (RFC 8446 TLS 1.3, RFC 5869 HKDF, RFC 7748 X25519, RFC 8439
//! ChaCha20-Poly1305; the test vectors quoted in `self_test` are
//! those RFCs' own published vectors, no external code or asset):
//!
//!   * HKDF-SHA256 over account.rs's SHA-256/HMAC, and TLS 1.3's
//!     HKDF-Expand-Label, Derive-Secret, the early/handshake/master
//!     key schedule, traffic keys and Finished MACs;
//!   * X25519 (clamped scalar, Montgomery ladder, all-zero shared
//!     secret refused);
//!   * ChaCha20-Poly1305 AEAD and the TLS 1.3 record layer over it
//!     (TLS_CHACHA20_POLY1305_SHA256 is the one suite Flow offers:
//!     no AES, no SHA-384, no TLS 1.2, no downgrade path at all);
//!   * a ClientHello builder (TLS 1.3 only, X25519 only, SNI, ALPN
//!     http/1.1) and a strict ServerHello parser.
//!
//! Certificates live in x509.rs (strict X.509, ordered chains, host
//! and dates, ECDSA P-256 and RSA signatures, CertificateVerify),
//! net.rs carries the bidirectional TCP stream, and https.rs joins
//! them in the one safe order: the whole certificate check before a
//! client Finished or any application byte, no proceed-anyway path.
//! The roots are Mozilla's website roots on disk (roots.rs, chosen
//! by the author on 2026-12-16), hashed whole before a connection and
//! loaded one matching certificate at a time.  There is still no
//! revocation or Certificate Transparency, and the one suite, one
//! group and P-256/RSA-SHA-256 verifiers mean many public sites are
//! refused by name rather than opened.
//!
//! Honesty about the cryptography: it is original and unaudited.
//! The field arithmetic avoids secret-dependent branches and table
//! lookups by construction (fixed ladder, masked swaps, fixed
//! reduction loops), tags are compared without an early exit, and
//! every length from the wire is checked before it is used -- but
//! none of that is a side-channel proof or an audit, and nothing
//! here claims one.  Randomness is the caller's problem on purpose:
//! this module takes the client random and private key as inputs,
//! and net.rs supplies RDRAND-or-refuse, the only acceptable source
//! (account.rs's documented salt fallback is NOT good enough for
//! TLS keys).

use super::account::{sha256, wipe, Hmac, Sha256};

/// A handshake transcript is just the running SHA-256.
pub(crate) type Transcript = Sha256;

/// TLS_CHACHA20_POLY1305_SHA256, the one suite.
pub const SUITE: u16 = 0x1303;
/// Largest plaintext fragment one record may carry (RFC 8446 5.1).
pub const MAX_PLAINTEXT: usize = 16384;
/// Largest TLSCiphertext fragment: plaintext + type + tag + padding
/// room the RFC allows.
pub const MAX_CIPHERTEXT: usize = MAX_PLAINTEXT + 256;

// ---- HKDF and the TLS 1.3 key schedule ---------------------------------------

pub fn hkdf_extract(salt: &[u8], ikm: &[u8]) -> [u8; 32] {
    // An absent salt is HashLen zeroes (RFC 5869); HMAC pads a short
    // key with zeroes to the block, so the empty key already is that.
    Hmac::new(salt).mac(&[ikm])
}

pub fn hkdf_expand(prk: &[u8; 32], info: &[u8], out: &mut [u8]) {
    let hmac = Hmac::new(prk);
    let mut previous = [0u8; 32];
    let mut have_previous = false;
    let mut done = 0;
    let mut counter = 1u8;
    while done < out.len() {
        let block = if have_previous {
            hmac.mac(&[&previous, info, &[counter]])
        } else {
            hmac.mac(&[info, &[counter]])
        };
        let take = (out.len() - done).min(32);
        out[done..done + take].copy_from_slice(&block[..take]);
        previous = block;
        have_previous = true;
        done += take;
        counter += 1;
    }
    wipe(&mut previous);
}

/// HKDF-Expand-Label (RFC 8446 7.1): the HkdfLabel structure is
/// built in a fixed buffer; Flow's labels and contexts are short
/// (a label under 32 bytes, a context of at most one hash), and a
/// longer one is a programming error here, not wire data.
pub fn expand_label(secret: &[u8; 32], label: &[u8], context: &[u8], out: &mut [u8]) {
    let mut info = [0u8; 2 + 1 + 6 + 32 + 1 + 32];
    let mut at = 0;
    info[at..at + 2].copy_from_slice(&(out.len() as u16).to_be_bytes());
    at += 2;
    info[at] = (6 + label.len()) as u8;
    at += 1;
    info[at..at + 6].copy_from_slice(b"tls13 ");
    at += 6;
    info[at..at + label.len()].copy_from_slice(label);
    at += label.len();
    info[at] = context.len() as u8;
    at += 1;
    info[at..at + context.len()].copy_from_slice(context);
    at += context.len();
    hkdf_expand(secret, &info[..at], out);
}

pub fn derive_secret(secret: &[u8; 32], label: &[u8], transcript_hash: &[u8; 32]) -> [u8; 32] {
    let mut out = [0u8; 32];
    expand_label(secret, label, transcript_hash, &mut out);
    out
}

fn derived(secret: &[u8; 32]) -> [u8; 32] {
    derive_secret(secret, b"derived", &sha256(b""))
}

/// The two handshake traffic secrets, plus the handshake secret
/// itself because the master secret is derived from it later.
pub struct HandshakeSecrets {
    pub client: [u8; 32],
    pub server: [u8; 32],
    pub secret: [u8; 32],
}

/// Early secret (no PSK: Flow offers none) through the X25519 shared
/// secret to the handshake traffic secrets for one transcript hash
/// (ClientHello..ServerHello).
pub fn handshake_secrets(shared: &[u8; 32], transcript_hash: &[u8; 32]) -> HandshakeSecrets {
    let early = hkdf_extract(&[], &[0u8; 32]);
    let secret = hkdf_extract(&derived(&early), shared);
    HandshakeSecrets {
        client: derive_secret(&secret, b"c hs traffic", transcript_hash),
        server: derive_secret(&secret, b"s hs traffic", transcript_hash),
        secret,
    }
}

/// Master secret to the application traffic secrets for the
/// transcript through the server Finished.
pub fn application_secrets(
    handshake_secret: &[u8; 32],
    transcript_hash: &[u8; 32],
) -> ([u8; 32], [u8; 32]) {
    let master = hkdf_extract(&derived(handshake_secret), &[0u8; 32]);
    (
        derive_secret(&master, b"c ap traffic", transcript_hash),
        derive_secret(&master, b"s ap traffic", transcript_hash),
    )
}

/// One direction's record keys.
pub struct TrafficKeys {
    pub key: [u8; 32],
    pub iv: [u8; 12],
}

pub fn traffic_keys(secret: &[u8; 32]) -> TrafficKeys {
    let mut keys = TrafficKeys {
        key: [0; 32],
        iv: [0; 12],
    };
    expand_label(secret, b"key", b"", &mut keys.key);
    expand_label(secret, b"iv", b"", &mut keys.iv);
    keys
}

/// The Finished verify_data for one traffic secret and transcript.
/// Checking the server's proves the peer holds the handshake keys;
/// it authenticates nobody by itself -- that is the certificate's
/// job, and https.rs checks it whole before this MAC is believed.
pub fn finished_mac(secret: &[u8; 32], transcript_hash: &[u8; 32]) -> [u8; 32] {
    let mut finished_key = [0u8; 32];
    expand_label(secret, b"finished", b"", &mut finished_key);
    let mac = Hmac::new(&finished_key).mac(&[transcript_hash]);
    wipe(&mut finished_key);
    mac
}

/// No early exit: every byte is compared whatever the first ones say.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut difference = 0u8;
    for (x, y) in a.iter().zip(b) {
        difference |= x ^ y;
    }
    difference == 0
}

// ---- X25519 (RFC 7748) ---------------------------------------------------------
//
// Field elements modulo 2^255-19 as five 51-bit limbs, because
// 5*51 is exactly 255: a limb past the top folds back times 19, and
// u128 holds every schoolbook sum with room to spare.  Reduction is
// a fixed number of carry passes, subtraction adds twice the prime
// first so nothing ever goes negative, and the ladder swaps by mask
// -- no branch or index depends on the scalar.

const MASK51: u128 = (1 << 51) - 1;

#[derive(Clone, Copy)]
struct Fe([u64; 5]);

fn fe_reduce(mut t: [u128; 9]) -> Fe {
    for i in (5..9).rev() {
        t[i - 5] += t[i] * 19;
    }
    // Four carry passes: each pass leaves every limb under 2^51 plus
    // what the next limb's carry adds, and the top carry folds back
    // times 19, so the excess shrinks by far more than half a pass.
    for _ in 0..4 {
        for i in 0..5 {
            let carry = t[i] >> 51;
            t[i] &= MASK51;
            if i < 4 {
                t[i + 1] += carry;
            } else {
                t[0] += carry * 19;
            }
        }
    }
    let mut limbs = [0u64; 5];
    for (dst, src) in limbs.iter_mut().zip(&t[..5]) {
        *dst = *src as u64;
    }
    Fe(limbs)
}

impl Fe {
    fn zero() -> Fe {
        Fe([0; 5])
    }
    fn one() -> Fe {
        Fe([1, 0, 0, 0, 0])
    }
    fn add(self, other: Fe) -> Fe {
        let mut t = [0u128; 9];
        for i in 0..5 {
            t[i] = self.0[i] as u128 + other.0[i] as u128;
        }
        fe_reduce(t)
    }
    fn sub(self, other: Fe) -> Fe {
        // self + 2p - other, limb by limb: 2p's limbs are
        // 2*(2^51-19) and 2*(2^51-1), so no limb can go negative.
        let mut t = [0u128; 9];
        for i in 0..5 {
            let twice_p = if i == 0 {
                2 * (MASK51 + 1 - 19)
            } else {
                2 * MASK51
            };
            t[i] = self.0[i] as u128 + twice_p - other.0[i] as u128;
        }
        fe_reduce(t)
    }
    fn mul(self, other: Fe) -> Fe {
        let mut t = [0u128; 9];
        for i in 0..5 {
            for j in 0..5 {
                t[i + j] += self.0[i] as u128 * other.0[j] as u128;
            }
        }
        fe_reduce(t)
    }
    fn mul_small(self, small: u64) -> Fe {
        let mut t = [0u128; 9];
        for i in 0..5 {
            t[i] = self.0[i] as u128 * small as u128;
        }
        fe_reduce(t)
    }
    fn square(self) -> Fe {
        self.mul(self)
    }
    /// self^(p-2).  The exponent is public (2^255-21: low byte 0xeb,
    /// then ones through bit 254), so branching on its bits branches
    /// on nothing secret.
    fn invert(self) -> Fe {
        let mut out = Fe::one();
        for i in (0..255).rev() {
            out = out.square();
            let bit = if i < 8 { (0xebu32 >> i) & 1 } else { 1 };
            if bit == 1 {
                out = out.mul(self);
            }
        }
        out
    }
    fn from_bytes(bytes: &[u8; 32]) -> Fe {
        // The top bit of a received u-coordinate is masked (RFC 7748).
        let mut limbs = [0u64; 5];
        for (i, limb) in limbs.iter_mut().enumerate() {
            let bit = i * 51;
            let byte = bit / 8;
            let mut wide = 0u128;
            for k in 0..8 {
                if byte + k < 32 {
                    wide |= (bytes[byte + k] as u128) << (8 * k);
                }
            }
            *limb = ((wide >> (bit % 8)) & MASK51) as u64;
        }
        let mut t = [0u128; 9];
        for i in 0..5 {
            t[i] = limbs[i] as u128;
        }
        fe_reduce(t)
    }
    fn to_bytes(self) -> [u8; 32] {
        // Canonical first: a reduced element is under 2^255 plus a
        // little, so subtracting p whenever it fits, twice, by mask
        // rather than by branch, leaves the one true representative.
        let mut limbs = self.0;
        let prime = [
            (MASK51 + 1 - 19) as u64,
            MASK51 as u64,
            MASK51 as u64,
            MASK51 as u64,
            MASK51 as u64,
        ];
        for _ in 0..2 {
            let mut diff = [0u64; 5];
            let mut borrow = 0i128;
            for i in 0..5 {
                let d = limbs[i] as i128 - prime[i] as i128 - borrow;
                borrow = if d < 0 { 1 } else { 0 };
                diff[i] = (d + (borrow << 51)) as u64;
            }
            // borrow == 1 means limbs < p: keep limbs.  Mask, no branch
            // on the value beyond the borrow arithmetic itself.
            let keep = (borrow as u64).wrapping_neg();
            for i in 0..5 {
                limbs[i] = (limbs[i] & keep) | (diff[i] & !keep);
            }
        }
        let mut out = [0u8; 32];
        for (i, &limb) in limbs.iter().enumerate() {
            let bit = i * 51;
            let byte = bit / 8;
            let wide = (limb as u128) << (bit % 8);
            for k in 0..8 {
                if byte + k < 32 {
                    out[byte + k] |= (wide >> (8 * k)) as u8;
                }
            }
        }
        out
    }
}

fn fe_cswap(swap: u64, a: &mut Fe, b: &mut Fe) {
    let mask = swap.wrapping_neg();
    for i in 0..5 {
        let t = mask & (a.0[i] ^ b.0[i]);
        a.0[i] ^= t;
        b.0[i] ^= t;
    }
}

/// X25519 with one private key and one u-coordinate (9 for a public
/// key, the peer's share for the shared secret).  An all-zero result
/// is a low-order peer share and is refused, never used as a secret.
pub fn x25519(private: &[u8; 32], u: &[u8; 32]) -> Option<[u8; 32]> {
    let mut scalar = *private;
    scalar[0] &= 248;
    scalar[31] &= 127;
    scalar[31] |= 64;
    let x1 = Fe::from_bytes(u);
    let (mut x2, mut z2) = (Fe::one(), Fe::zero());
    let (mut x3, mut z3) = (x1, Fe::one());
    let mut swap = 0u64;
    for t in (0..255).rev() {
        let bit = ((scalar[t / 8] >> (t % 8)) & 1) as u64;
        swap ^= bit;
        fe_cswap(swap, &mut x2, &mut x3);
        fe_cswap(swap, &mut z2, &mut z3);
        swap = bit;
        let a = x2.add(z2);
        let aa = a.square();
        let b = x2.sub(z2);
        let bb = b.square();
        let e = aa.sub(bb);
        let c = x3.add(z3);
        let d = x3.sub(z3);
        let da = d.mul(a);
        let cb = c.mul(b);
        x3 = da.add(cb).square();
        z3 = x1.mul(da.sub(cb).square());
        x2 = aa.mul(bb);
        // a24 = (486662-2)/4
        z2 = e.mul(aa.add(e.mul_small(121665)));
    }
    fe_cswap(swap, &mut x2, &mut x3);
    fe_cswap(swap, &mut z2, &mut z3);
    wipe(&mut scalar);
    let out = x2.mul(z2.invert()).to_bytes();
    if out == [0u8; 32] {
        None
    } else {
        Some(out)
    }
}

pub fn x25519_public(private: &[u8; 32]) -> [u8; 32] {
    let mut base = [0u8; 32];
    base[0] = 9;
    // The base point is not low-order; the None arm cannot happen and
    // a zero public key would be refused by any peer, not trusted.
    x25519(private, &base).unwrap_or([0; 32])
}

// ---- ChaCha20-Poly1305 (RFC 8439) ---------------------------------------------

fn chacha_block(key: &[u8; 32], nonce: &[u8; 12], counter: u32) -> [u8; 64] {
    let word = |bytes: &[u8]| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let mut state = [0u32; 16];
    state[0] = 0x6170_7865;
    state[1] = 0x3320_646e;
    state[2] = 0x7962_2d32;
    state[3] = 0x6b20_6574;
    for i in 0..8 {
        state[4 + i] = word(&key[i * 4..]);
    }
    state[12] = counter;
    for i in 0..3 {
        state[13 + i] = word(&nonce[i * 4..]);
    }
    let start = state;
    fn quarter(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
        s[a] = s[a].wrapping_add(s[b]);
        s[d] = (s[d] ^ s[a]).rotate_left(16);
        s[c] = s[c].wrapping_add(s[d]);
        s[b] = (s[b] ^ s[c]).rotate_left(12);
        s[a] = s[a].wrapping_add(s[b]);
        s[d] = (s[d] ^ s[a]).rotate_left(8);
        s[c] = s[c].wrapping_add(s[d]);
        s[b] = (s[b] ^ s[c]).rotate_left(7);
    }
    for _ in 0..10 {
        quarter(&mut state, 0, 4, 8, 12);
        quarter(&mut state, 1, 5, 9, 13);
        quarter(&mut state, 2, 6, 10, 14);
        quarter(&mut state, 3, 7, 11, 15);
        quarter(&mut state, 0, 5, 10, 15);
        quarter(&mut state, 1, 6, 11, 12);
        quarter(&mut state, 2, 7, 8, 13);
        quarter(&mut state, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        out[i * 4..i * 4 + 4].copy_from_slice(&state[i].wrapping_add(start[i]).to_le_bytes());
    }
    out
}

fn chacha_xor(key: &[u8; 32], nonce: &[u8; 12], mut counter: u32, data: &mut [u8]) {
    for chunk in data.chunks_mut(64) {
        let stream = chacha_block(key, nonce, counter);
        counter += 1;
        for (byte, pad) in chunk.iter_mut().zip(&stream) {
            *byte ^= pad;
        }
    }
}

/// Poly1305 modulo 2^130-5 as five 26-bit limbs (5*26 is exactly
/// 130, so a limb past the top folds back times 5), streamed a
/// 16-byte block at a time.
struct Poly1305 {
    r: [u64; 5],
    acc: [u64; 5],
    s: u128,
    block: [u8; 16],
    held: usize,
}

const MASK26: u128 = (1 << 26) - 1;

fn poly_reduce(mut t: [u128; 9]) -> [u64; 5] {
    for i in (5..9).rev() {
        t[i - 5] += t[i] * 5;
    }
    for _ in 0..3 {
        for i in 0..5 {
            let carry = t[i] >> 26;
            t[i] &= MASK26;
            if i < 4 {
                t[i + 1] += carry;
            } else {
                t[0] += carry * 5;
            }
        }
    }
    let mut limbs = [0u64; 5];
    for (dst, src) in limbs.iter_mut().zip(&t[..5]) {
        *dst = *src as u64;
    }
    limbs
}

impl Poly1305 {
    fn new(key: &[u8; 32]) -> Poly1305 {
        let mut r_bytes = [0u8; 16];
        r_bytes.copy_from_slice(&key[..16]);
        // clamp(r) (RFC 8439 2.5.2)
        for at in [3, 7, 11, 15] {
            r_bytes[at] &= 15;
        }
        for at in [4, 8, 12] {
            r_bytes[at] &= 252;
        }
        let r_wide = u128::from_le_bytes(r_bytes);
        let mut r = [0u64; 5];
        for (i, limb) in r.iter_mut().enumerate() {
            *limb = ((r_wide >> (26 * i)) & MASK26) as u64;
        }
        let mut s_bytes = [0u8; 16];
        s_bytes.copy_from_slice(&key[16..]);
        Poly1305 {
            r,
            acc: [0; 5],
            s: u128::from_le_bytes(s_bytes),
            block: [0; 16],
            held: 0,
        }
    }
    fn absorb(&mut self, block: &[u8]) {
        let mut bytes = [0u8; 16];
        bytes[..block.len()].copy_from_slice(block);
        let wide = u128::from_le_bytes(bytes);
        let mut t = [0u128; 9];
        for i in 0..5 {
            t[i] = self.acc[i] as u128 + ((wide >> (26 * i).min(104)) & MASK26);
        }
        // The 1 bit past the block's own length.
        let bit = 8 * block.len();
        t[bit / 26] += 1u128 << (bit % 26);
        let sum = poly_reduce(t);
        let mut product = [0u128; 9];
        for i in 0..5 {
            for j in 0..5 {
                product[i + j] += sum[i] as u128 * self.r[j] as u128;
            }
        }
        self.acc = poly_reduce(product);
    }
    fn update(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            let take = (16 - self.held).min(data.len());
            self.block[self.held..self.held + take].copy_from_slice(&data[..take]);
            self.held += take;
            data = &data[take..];
            if self.held == 16 {
                let block = self.block;
                self.absorb(&block);
                self.held = 0;
            }
        }
    }
    fn finish(mut self) -> [u8; 16] {
        if self.held > 0 {
            let block = self.block;
            let held = self.held;
            self.absorb(&block[..held]);
        }
        // Canonical modulo 2^130-5, by masked subtraction, then
        // (acc + s) modulo 2^128.
        let prime = [
            (MASK26 + 1 - 5) as u64,
            MASK26 as u64,
            MASK26 as u64,
            MASK26 as u64,
            MASK26 as u64,
        ];
        let mut limbs = self.acc;
        for _ in 0..2 {
            let mut diff = [0u64; 5];
            let mut borrow = 0i128;
            for i in 0..5 {
                let d = limbs[i] as i128 - prime[i] as i128 - borrow;
                borrow = if d < 0 { 1 } else { 0 };
                diff[i] = (d + (borrow << 26)) as u64;
            }
            let keep = (borrow as u64).wrapping_neg();
            for i in 0..5 {
                limbs[i] = (limbs[i] & keep) | (diff[i] & !keep);
            }
        }
        let mut low = 0u128;
        for i in 0..4 {
            low |= (limbs[i] as u128) << (26 * i);
        }
        low |= ((limbs[4] as u128) & ((1 << 24) - 1)) << 104;
        low.wrapping_add(self.s).to_le_bytes()
    }
}

fn aead_tag(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], ciphertext: &[u8]) -> [u8; 16] {
    let stream = chacha_block(key, nonce, 0);
    let mut poly_key = [0u8; 32];
    poly_key.copy_from_slice(&stream[..32]);
    let mut mac = Poly1305::new(&poly_key);
    wipe(&mut poly_key);
    mac.update(aad);
    mac.update(&[0u8; 16][..(16 - aad.len() % 16) % 16]);
    mac.update(ciphertext);
    mac.update(&[0u8; 16][..(16 - ciphertext.len() % 16) % 16]);
    mac.update(&(aad.len() as u64).to_le_bytes());
    mac.update(&(ciphertext.len() as u64).to_le_bytes());
    mac.finish()
}

pub fn aead_encrypt(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], data: &mut [u8]) -> [u8; 16] {
    chacha_xor(key, nonce, 1, data);
    aead_tag(key, nonce, aad, data)
}

/// The tag is checked whole before one plaintext byte exists.
pub fn aead_decrypt(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    data: &mut [u8],
    tag: &[u8; 16],
) -> bool {
    if !constant_time_eq(&aead_tag(key, nonce, aad, data), tag) {
        return false;
    }
    chacha_xor(key, nonce, 1, data);
    true
}

// ---- the record layer (RFC 8446 5.2) ------------------------------------------

fn record_nonce(iv: &[u8; 12], sequence: u64) -> [u8; 12] {
    let mut nonce = *iv;
    for (dst, src) in nonce[4..].iter_mut().zip(&sequence.to_be_bytes()) {
        *dst ^= src;
    }
    nonce
}

/// One protected record into `out`, no padding added.  Returns the
/// whole record's length, header included.
pub fn encrypt_record(
    keys: &TrafficKeys,
    sequence: u64,
    inner_type: u8,
    plaintext: &[u8],
    out: &mut [u8],
) -> Result<usize, &'static str> {
    if !matches!(inner_type, 20..=23) {
        return Err("not a TLS content type");
    }
    if plaintext.len() > MAX_PLAINTEXT {
        return Err("one TLS record carries at most 16384 plaintext bytes");
    }
    let fragment = plaintext.len() + 1 + 16;
    if out.len() < 5 + fragment {
        return Err("the record buffer is too small");
    }
    out[0] = 23;
    out[1] = 0x03;
    out[2] = 0x03;
    out[3..5].copy_from_slice(&(fragment as u16).to_be_bytes());
    out[5..5 + plaintext.len()].copy_from_slice(plaintext);
    out[5 + plaintext.len()] = inner_type;
    let (header, rest) = out.split_at_mut(5);
    let tag = aead_encrypt(
        &keys.key,
        &record_nonce(&keys.iv, sequence),
        header,
        &mut rest[..plaintext.len() + 1],
    );
    rest[plaintext.len() + 1..fragment].copy_from_slice(&tag);
    Ok(5 + fragment)
}

/// One protected record, decrypted in place.  Returns the inner type
/// and the plaintext length; the plaintext is `record[5..5+len]`.
/// A damaged, replayed-sequence, oversized or mistyped record is
/// refused whole -- in TLS that ends the connection, and the caller
/// in https.rs does exactly that, never resynchronising.
pub fn decrypt_record(
    keys: &TrafficKeys,
    sequence: u64,
    record: &mut [u8],
) -> Result<(u8, usize), &'static str> {
    if record.len() < 5 {
        return Err("a TLS record shorter than its header");
    }
    if record[0] != 23 || record[1] != 0x03 || record[2] != 0x03 {
        return Err("not a TLS 1.3 protected record");
    }
    let fragment = u16::from_be_bytes([record[3], record[4]]) as usize;
    if fragment != record.len() - 5 {
        return Err("the TLS record length does not match the bytes");
    }
    if !(17..=MAX_CIPHERTEXT).contains(&fragment) {
        return Err("a TLS record outside the RFC's size bounds");
    }
    let (header, rest) = record.split_at_mut(5);
    let (ciphertext, tag) = rest.split_at_mut(fragment - 16);
    let mut tag_bytes = [0u8; 16];
    tag_bytes.copy_from_slice(tag);
    if !aead_decrypt(
        &keys.key,
        &record_nonce(&keys.iv, sequence),
        header,
        ciphertext,
        &tag_bytes,
    ) {
        return Err("the TLS record's authentication tag does not match");
    }
    // Strip the zero padding; the last nonzero byte is the type.
    let mut end = ciphertext.len();
    while end > 0 && ciphertext[end - 1] == 0 {
        end -= 1;
    }
    if end == 0 {
        return Err("a TLS record of padding alone");
    }
    let inner_type = ciphertext[end - 1];
    if !matches!(inner_type, 20..=23) {
        return Err("a TLS record with an unknown inner type");
    }
    if end - 1 > MAX_PLAINTEXT {
        return Err("a TLS record past 16384 plaintext bytes");
    }
    Ok((inner_type, end - 1))
}

// ---- ClientHello and ServerHello ------------------------------------------------

struct Writer<'a> {
    out: &'a mut [u8],
    at: usize,
    failed: bool,
}

impl Writer<'_> {
    fn put(&mut self, bytes: &[u8]) {
        if self.at + bytes.len() > self.out.len() {
            self.failed = true;
            return;
        }
        self.out[self.at..self.at + bytes.len()].copy_from_slice(bytes);
        self.at += bytes.len();
    }
    fn u8(&mut self, value: u8) {
        self.put(&[value]);
    }
    fn u16(&mut self, value: u16) {
        self.put(&value.to_be_bytes());
    }
    /// Reserve a two-byte length, run the body, fill the length in.
    fn block16(&mut self, body: impl FnOnce(&mut Writer)) {
        let at = self.at;
        self.u16(0);
        body(self);
        if !self.failed {
            let len = (self.at - at - 2) as u16;
            self.out[at..at + 2].copy_from_slice(&len.to_be_bytes());
        }
    }
    fn extension(&mut self, kind: u16, body: impl FnOnce(&mut Writer)) {
        self.u16(kind);
        self.block16(body);
    }
}

/// One ClientHello record: TLS 1.3 only, the one ChaCha20 suite,
/// X25519 only, SNI when a name is given (never for an address --
/// the caller decides and passes an empty name), ALPN http/1.1.
/// The random, legacy session id and key share are the caller's;
/// see the module header for who may supply them.  The two listed
/// signature algorithms are exactly the verifiers x509.rs has, said
/// separately for CertificateVerify and for certificate signatures
/// (RSA-PSS proves the leaf key in TLS 1.3, while the chain itself
/// is RSA PKCS#1 v1.5; without signature_algorithms_cert a strict
/// server could rightly read the first list as the whole story and
/// send no RSA chain at all).  No PSK, no 0-RTT, no compression, no
/// fallback.
pub fn client_hello(
    server_name: &[u8],
    random: &[u8; 32],
    session_id: &[u8; 32],
    public_key: &[u8; 32],
    out: &mut [u8],
) -> Result<usize, &'static str> {
    if server_name.len() > 253
        || !server_name
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    {
        return Err("not a server name a ClientHello may carry");
    }
    let mut w = Writer {
        out,
        at: 0,
        failed: false,
    };
    w.put(&[22, 0x03, 0x01]);
    w.block16(|w| {
        w.u8(1); // client_hello
        let at = w.at;
        w.put(&[0, 0, 0]); // three-byte handshake length
        w.put(&[0x03, 0x03]);
        w.put(random);
        w.u8(32);
        w.put(session_id);
        w.block16(|w| w.u16(SUITE));
        w.u8(1);
        w.u8(0); // null compression, the only one TLS 1.3 allows
        w.block16(|w| {
            if !server_name.is_empty() {
                w.extension(0, |w| {
                    w.block16(|w| {
                        w.u8(0); // host_name
                        w.block16(|w| w.put(server_name));
                    });
                });
            }
            w.extension(10, |w| w.block16(|w| w.u16(0x001d))); // x25519
                                                               // ecdsa_secp256r1_sha256, rsa_pss_rsae_sha256: the two
                                                               // verifiers x509.rs really has.
            w.extension(13, |w| {
                w.block16(|w| {
                    w.u16(0x0403);
                    w.u16(0x0804);
                })
            });
            // signature_algorithms_cert: ecdsa_secp256r1_sha256 and
            // rsa_pkcs1_sha256, the two chain signatures x509.rs
            // verifies.  A P-384 or SHA-384 chain is not offered and
            // is refused by name if a server sends one anyway.
            w.extension(50, |w| {
                w.block16(|w| {
                    w.u16(0x0403);
                    w.u16(0x0401);
                })
            });
            w.extension(16, |w| {
                w.block16(|w| {
                    w.u8(8);
                    w.put(b"http/1.1");
                })
            });
            w.extension(43, |w| {
                w.u8(2);
                w.put(&[0x03, 0x04]); // TLS 1.3, nothing older
            });
            w.extension(51, |w| {
                w.block16(|w| {
                    w.u16(0x001d);
                    w.block16(|w| w.put(public_key));
                })
            });
        });
        if !w.failed {
            let len = w.at - at - 3;
            w.out[at] = (len >> 16) as u8;
            w.out[at + 1] = (len >> 8) as u8;
            w.out[at + 2] = len as u8;
        }
    });
    if w.failed {
        Err("the ClientHello buffer is too small")
    } else {
        Ok(w.at)
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let out = self.bytes.get(self.at..self.at + n)?;
        self.at += n;
        Some(out)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        let b = self.take(2)?;
        Some(u16::from_be_bytes([b[0], b[1]]))
    }
    fn block16(&mut self) -> Option<&'a [u8]> {
        let n = self.u16()? as usize;
        self.take(n)
    }
    fn done(&self) -> bool {
        self.at == self.bytes.len()
    }
}

pub struct ServerHello {
    pub random: [u8; 32],
    pub key_share: [u8; 32],
}

/// The HelloRetryRequest magic random (RFC 8446 4.1.3): Flow offers
/// one group and one share, so a retry can only be a refusal here,
/// said by name instead of misparsed.
const HRR_RANDOM: [u8; 32] = [
    0xcf, 0x21, 0xad, 0x74, 0xe5, 0x9a, 0x61, 0x11, 0xbe, 0x1d, 0x8c, 0x02, 0x1e, 0x65, 0xb8, 0x91,
    0xc2, 0xa2, 0x11, 0x16, 0x7a, 0xbb, 0x8c, 0x5e, 0x07, 0x9e, 0x09, 0xe2, 0xc8, 0xa8, 0x33, 0x9c,
];

/// One ServerHello handshake message (type byte included), checked
/// whole: the session id echoed exactly, our one suite, null
/// compression, TLS 1.3 named in supported_versions, one X25519
/// share of exactly 32 bytes, and no extension Flow did not ask
/// about, duplicated or trailing byte anywhere.
pub fn parse_server_hello(
    message: &[u8],
    session_id: &[u8; 32],
) -> Result<ServerHello, &'static str> {
    let bad = "a malformed ServerHello";
    let mut r = Reader {
        bytes: message,
        at: 0,
    };
    if r.u8() != Some(2) {
        return Err("not a ServerHello");
    }
    let len = r.take(3).ok_or(bad)?;
    let len = ((len[0] as usize) << 16) | ((len[1] as usize) << 8) | len[2] as usize;
    if len != message.len() - 4 {
        return Err("the ServerHello length does not match the bytes");
    }
    if r.take(2) != Some(&[0x03, 0x03][..]) {
        return Err("a ServerHello with a legacy version that is not 0x0303");
    }
    let mut random = [0u8; 32];
    random.copy_from_slice(r.take(32).ok_or(bad)?);
    if random == HRR_RANDOM {
        return Err("the server asked for a HelloRetryRequest, which Flow does not do");
    }
    let echoed = r.u8().ok_or(bad)? as usize;
    if r.take(echoed) != Some(&session_id[..]) {
        return Err("the ServerHello did not echo our session id");
    }
    if r.u16() != Some(SUITE) {
        return Err("the server chose a cipher suite Flow did not offer");
    }
    if r.u8() != Some(0) {
        return Err("a ServerHello with compression, which TLS 1.3 forbids");
    }
    let extensions = r.block16().ok_or(bad)?;
    if !r.done() {
        return Err("trailing bytes after the ServerHello");
    }
    let mut e = Reader {
        bytes: extensions,
        at: 0,
    };
    let mut version_seen = false;
    let mut key_share = None;
    while !e.done() {
        let kind = e.u16().ok_or(bad)?;
        let body = e.block16().ok_or(bad)?;
        match kind {
            43 => {
                if version_seen || body != [0x03, 0x04] {
                    return Err("the server did not plainly choose TLS 1.3");
                }
                version_seen = true;
            }
            51 => {
                if key_share.is_some() {
                    return Err("two key shares in one ServerHello");
                }
                let mut k = Reader { bytes: body, at: 0 };
                if k.u16() != Some(0x001d) {
                    return Err("the server chose a key-exchange group Flow did not offer");
                }
                let share = k.block16().ok_or(bad)?;
                if share.len() != 32 || !k.done() {
                    return Err("an X25519 share that is not exactly 32 bytes");
                }
                let mut bytes = [0u8; 32];
                bytes.copy_from_slice(share);
                key_share = Some(bytes);
            }
            _ => return Err("a ServerHello extension Flow did not ask about"),
        }
    }
    if !version_seen {
        return Err("the server did not plainly choose TLS 1.3");
    }
    Ok(ServerHello {
        random,
        key_share: key_share.ok_or("a ServerHello with no key share")?,
    })
}

// ---- the diagnostic's self-test ---------------------------------------------------

pub const SELF_TEST_NAMES: &[&str] = &[
    "HKDF-SHA256 (RFC 5869 vector)",
    "X25519 public key (RFC 7748 vector)",
    "X25519 shared secret, low-order share refused",
    "ChaCha20-Poly1305 (RFC 8439 vector)",
    "AEAD damage refused (tag, bytes, header)",
    "TLS 1.3 key schedule and record round trip",
    "record damage, wrong sequence and size refused",
    "ClientHello shape (one suite, X25519, SNI, ALPN)",
    "ServerHello accepted whole, six forgeries refused",
];

fn unhex<const N: usize>(text: &[u8]) -> [u8; N] {
    let digit = |b: u8| match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        _ => 0,
    };
    let mut out = [0u8; N];
    for i in 0..N {
        out[i] = (digit(text[i * 2]) << 4) | digit(text[i * 2 + 1]);
    }
    out
}

/// The published vectors and the refusals, run where they are asked
/// for (the Terminal's `tls`), never silently at boot and never as
/// a substitute for the certificate code that does not exist.
pub fn self_test() -> [bool; 9] {
    let mut ok = [false; 9];

    // RFC 5869 test case 1.
    let prk = hkdf_extract(&unhex::<13>(b"000102030405060708090a0b0c"), &[0x0b; 22]);
    let mut okm = [0u8; 42];
    hkdf_expand(&prk, &unhex::<10>(b"f0f1f2f3f4f5f6f7f8f9"), &mut okm);
    ok[0] = prk == unhex::<32>(b"077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5")
        && okm == unhex::<42>(
            b"3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865",
        );

    // RFC 7748: Alice's keys, then the shared secret with Bob.
    let alice = unhex::<32>(b"77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
    ok[1] = x25519_public(&alice)
        == unhex::<32>(b"8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
    let bob_public =
        unhex::<32>(b"de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
    ok[2] = x25519(&alice, &bob_public)
        == Some(unhex::<32>(
            b"4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742",
        ))
        && x25519(&alice, &[0; 32]).is_none();

    // RFC 8439 2.8.2.
    let key = unhex::<32>(b"808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f");
    let nonce = unhex::<12>(b"070000004041424344454647");
    let aad = unhex::<12>(b"50515253c0c1c2c3c4c5c6c7");
    let plain: &[u8] = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
    let mut data = [0u8; 114];
    data.copy_from_slice(plain);
    let tag = aead_encrypt(&key, &nonce, &aad, &mut data);
    ok[3] = data
        == unhex::<114>(
            b"d31a8d34648e60db7b86afbc53ef7ec2a4aded51296e08fea9e2b5a736ee62d63dbea45e8ca9671282fafb69da92728b1a71de0a9e060b2905d6a5b67ecd3b3692ddbd7f2d778b8c9803aee328091b58fab324e4fad675945585808b4831d7bc3ff4def08e4b7a9de576d26586cec64b6116",
        )
        && tag == unhex::<16>(b"1ae10b594f09e26a7e902ecbd0600691");
    let mut damaged = data;
    damaged[10] ^= 1;
    let mut wrong_tag = tag;
    wrong_tag[0] ^= 1;
    let mut copy = data;
    ok[4] = !aead_decrypt(&key, &nonce, &aad, &mut damaged, &tag)
        && !aead_decrypt(&key, &nonce, &aad, &mut copy, &wrong_tag)
        && !aead_decrypt(&key, &nonce, b"other header", &mut copy, &tag)
        && aead_decrypt(&key, &nonce, &aad, &mut copy, &tag)
        && copy == plain;

    // The schedule end to end on fixed inputs: distinct secrets in
    // every direction and stage, a Finished MAC that depends on the
    // transcript, and a record that comes back byte for byte.
    let shared = unhex::<32>(b"4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");
    let mut transcript = Transcript::new();
    transcript.update(b"Flow self-test ClientHello");
    transcript.update(b"Flow self-test ServerHello");
    let hash = transcript.clone().finish();
    let secrets = handshake_secrets(&shared, &hash);
    let (client_app, server_app) = application_secrets(&secrets.secret, &hash);
    let keys = traffic_keys(&secrets.server);
    let mut record = [0u8; 256];
    let message: &[u8] = b"\x08\x00\x00\x02\x00\x00"; // EncryptedExtensions, empty
    let written = encrypt_record(&keys, 0, 22, message, &mut record).unwrap_or(0);
    let mut back = record;
    let opened = decrypt_record(&keys, 0, &mut back[..written]);
    ok[5] = secrets.client != secrets.server
        && client_app != server_app
        && client_app != secrets.client
        && server_app != secrets.server
        && finished_mac(&secrets.server, &hash)
            != finished_mac(&secrets.server, &sha256(b"another transcript"))
        && opened == Ok((22, message.len()))
        && &back[5..5 + message.len()] == message;
    let mut hurt = record;
    hurt[8] ^= 1;
    let mut replayed = record;
    let mut big = [0u8; 64];
    ok[6] = decrypt_record(&keys, 0, &mut hurt[..written]).is_err()
        && decrypt_record(&keys, 1, &mut replayed[..written]).is_err()
        && encrypt_record(&keys, 0, 23, &[0u8; MAX_PLAINTEXT + 1], &mut big).is_err()
        && decrypt_record(&keys, 0, &mut [23, 3, 3, 0, 3, 1, 2, 3]).is_err();

    // Our own ClientHello, read back at the byte level.
    let mut hello = [0u8; 512];
    let n = client_hello(
        b"example.com",
        &[7; 32],
        &[9; 32],
        &x25519_public(&alice),
        &mut hello,
    )
    .unwrap_or(0);
    let hello = &hello[..n];
    let contains = |needle: &[u8]| hello.windows(needle.len()).any(|w| w == needle);
    ok[7] = n > 0
        && hello[..3] == [22, 0x03, 0x01]
        && u16::from_be_bytes([hello[3], hello[4]]) as usize == n - 5
        && hello[5] == 1
        && contains(b"example.com")
        && contains(b"http/1.1")
        && contains(&[0x00, 0x32, 0x00, 0x06, 0x00, 0x04, 0x04, 0x03, 0x04, 0x01])
        && contains(&[0x13, 0x03])
        && !contains(&[0x13, 0x01])
        && !contains(&[0x03, 0x03, 0x03, 0x04]);

    // A ServerHello built here, then six ways of forging one.
    let mut sh = [0u8; 256];
    let sh_len = {
        let mut w = Writer {
            out: &mut sh,
            at: 0,
            failed: false,
        };
        w.u8(2);
        let at = w.at;
        w.put(&[0, 0, 0]);
        w.put(&[0x03, 0x03]);
        w.put(&[5; 32]);
        w.u8(32);
        w.put(&[9; 32]);
        w.u16(SUITE);
        w.u8(0);
        w.block16(|w| {
            w.extension(43, |w| w.put(&[0x03, 0x04]));
            w.extension(51, |w| {
                w.u16(0x001d);
                w.block16(|w| w.put(&bob_public));
            });
        });
        let len = w.at - at - 3;
        w.out[at + 1] = (len >> 8) as u8;
        w.out[at + 2] = len as u8;
        w.at
    };
    let good = parse_server_hello(&sh[..sh_len], &[9; 32]);
    let forge = |at: usize, value: u8| {
        let mut copy = sh;
        copy[at] = value;
        parse_server_hello(&copy[..sh_len], &[9; 32]).is_err()
    };
    ok[8] = good.is_ok_and(|parsed| parsed.key_share == bob_public && parsed.random == [5; 32])
        && forge(5, 0x02) // legacy version
        && forge(40, 8) // echoed session id
        && forge(72, 0x01) // a suite we never offered
        && forge(73, 1) // compression
        && forge(81, 0x03) // TLS 1.2 in supported_versions
        && parse_server_hello(&sh[..sh_len - 1], &[9; 32]).is_err();

    ok
}
