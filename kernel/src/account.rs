//! One optional local account: the password verifier, never the password.
//!
//! The cryptography is original, small and deliberately unglamorous:
//! SHA-256 from the public specification (checked at every boot
//! against three known vectors before any account is trusted), HMAC
//! over it, and PBKDF2-HMAC-SHA256 with a fresh 128-bit salt and
//! 150,000 iterations for the one 256-bit verifier Flow stores.
//! PBKDF2 is not Argon2 -- it has no memory hardness, so a stolen
//! verifier can be attacked on parallel hardware faster than an
//! Argon2 one would allow.  150,000 is the count that stays usable
//! in the QEMU machine Flow is proved on; the file records the count
//! it was made with, inside strict bounds, so a later build can
//! raise it without locking anyone out.
//!
//! The salt comes from RDRAND when CPUID says the CPU has it (each
//! 64-bit draw retried, and a CPU that keeps refusing falls through
//! rather than hanging).  Without RDRAND the fallback hashes the
//! timestamp counter, the PIT tick count and the CMOS clock together:
//! that is documented weakness, not entropy -- the values are largely
//! predictable to someone who knows roughly when the account was
//! made, so the fallback salt mainly stops precomputed tables shared
//! between machines.  Which source made a salt is recorded in the
//! file and said on the serial log; neither is ever the password.
//!
//! FLOWACCT.DAT is exactly 128 bytes and parsed strictly: magic,
//! version, KDF id, a bounded iteration count, a valid username,
//! zero padding, and a SHA-256 checksum over the first 96 bytes.
//! The checksum is unkeyed -- it catches corruption and truncation,
//! not an attacker, who can recompute it.  FAT32 has no permissions
//! and no encryption, so anyone holding the disk can read, replace
//! or delete this file from another system; the lock screen is a
//! lock, not disk encryption, and the README says so plainly.

pub const FILE_LEN: usize = 128;
pub const ITERATIONS: u32 = 150_000;
pub const MIN_PASSWORD: usize = 8;
pub const MAX_PASSWORD: usize = 48;
pub const MAX_USERNAME: usize = 24;
/// Salt sources as recorded in the file.
pub const SALT_RDRAND: u8 = 1;
pub const SALT_FALLBACK: u8 = 2;

const MAGIC: &[u8; 8] = b"FLOWACCT";
const VERSION: u8 = 1;
const KDF_PBKDF2_HMAC_SHA256: u8 = 1;
/// A file asking for fewer iterations was weakened; one asking for
/// millions is a denial of service at the lock screen.  Both are
/// refused whole rather than honoured.
const MIN_ITERATIONS: u32 = 50_000;
const MAX_ITERATIONS: u32 = 1_000_000;

#[derive(Clone, Copy)]
pub struct Account {
    pub username: [u8; MAX_USERNAME],
    pub username_len: usize,
    salt: [u8; 16],
    verifier: [u8; 32],
    pub iterations: u32,
    pub salt_source: u8,
}

/// Overwrite a password buffer so the compiler may not decide the
/// writes were dead.  This clears the copy it is given; it cannot
/// promise no register or spill slot ever held a byte, and nothing
/// here claims otherwise.
pub fn wipe(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        unsafe { core::ptr::write_volatile(byte, 0) };
    }
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
}

/// Usernames are Latin ASCII, like Flow's paths: letters, digits,
/// dot, dash and underscore, starting with a letter or digit.  An
/// Arabic display name is not supported yet and the interface says
/// so instead of mangling one.
pub fn valid_username(name: &[u8]) -> bool {
    !name.is_empty()
        && name.len() <= MAX_USERNAME
        && name[0].is_ascii_alphanumeric()
        && name
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
}

/// Passwords are printable ASCII without spaces: the keyboard events
/// both drivers produce are US-layout ASCII, and the Arabic layout
/// maps keys only inside the text editor.  The account page and the
/// lock screen both say Latin ASCII, so nobody sets a password in
/// one layout and meets another at the lock.
pub fn valid_password(password: &[u8]) -> bool {
    (MIN_PASSWORD..=MAX_PASSWORD).contains(&password.len())
        && password.iter().all(|&b| (0x21..=0x7e).contains(&b))
}

pub fn password_char(key: u8) -> bool {
    (0x21..=0x7e).contains(&key)
}

// ---- SHA-256 -----------------------------------------------------------------
// FIPS 180-4, written from the specification: the round constants are
// the fractional parts of the cube roots of the first 64 primes, the
// initial state the square roots of the first eight.

const K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

#[derive(Clone)]
pub(crate) struct Sha256 {
    state: [u32; 8],
    block: [u8; 64],
    block_len: usize,
    total: u64,
}

impl Sha256 {
    pub(crate) fn new() -> Self {
        Sha256 {
            state: [
                0x6a09_e667,
                0xbb67_ae85,
                0x3c6e_f372,
                0xa54f_f53a,
                0x510e_527f,
                0x9b05_688c,
                0x1f83_d9ab,
                0x5be0_cd19,
            ],
            block: [0; 64],
            block_len: 0,
            total: 0,
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let big_s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = h
                .wrapping_add(big_s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let big_s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = big_s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, value) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(value);
        }
    }

    pub(crate) fn update(&mut self, mut data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        if self.block_len > 0 {
            let take = (64 - self.block_len).min(data.len());
            self.block[self.block_len..self.block_len + take].copy_from_slice(&data[..take]);
            self.block_len += take;
            data = &data[take..];
            if self.block_len == 64 {
                let block = self.block;
                self.compress(&block);
                self.block_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.block[..data.len()].copy_from_slice(data);
            self.block_len = data.len();
        }
    }

    pub(crate) fn finish(mut self) -> [u8; 32] {
        let bits = self.total.wrapping_mul(8);
        self.update(&[0x80]);
        while self.block_len != 56 {
            self.update(&[0]);
        }
        // The length goes in by hand: update() would count it.
        self.block[56..64].copy_from_slice(&bits.to_be_bytes());
        let block = self.block;
        self.compress(&block);
        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(data);
    hash.finish()
}

/// Three published vectors: the empty string, "abc", and the 56-byte
/// message whose padding spills into a second block.  Run at boot;
/// an account is neither created nor trusted if this ever fails.
pub fn self_test() -> bool {
    fn hex(bytes: &[u8; 32], wanted: &[u8; 64]) -> bool {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        bytes.iter().enumerate().all(|(i, &b)| {
            DIGITS[(b >> 4) as usize] == wanted[i * 2]
                && DIGITS[(b & 15) as usize] == wanted[i * 2 + 1]
        })
    }
    hex(
        &sha256(b""),
        b"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
    ) && hex(
        &sha256(b"abc"),
        b"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    ) && hex(
        &sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        b"248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
    )
}

/// HMAC with its two pad blocks already compressed: PBKDF2 asks
/// for 150,000 of these with one password, and re-hashing the same
/// pads every time would double the lock screen's wait for nothing.
pub(crate) struct Hmac {
    inner: Sha256,
    outer: Sha256,
}

impl Hmac {
    pub(crate) fn new(key: &[u8]) -> Self {
        // Flow's keys are passwords of at most 48 bytes, so the key
        // never needs hashing down to the block; the branch exists
        // anyway so this is HMAC, not HMAC-for-short-keys.
        let mut key_block = [0u8; 64];
        if key.len() > 64 {
            key_block[..32].copy_from_slice(&sha256(key));
        } else {
            key_block[..key.len()].copy_from_slice(key);
        }
        let padded = |mask: u8| {
            let mut pad = [0u8; 64];
            for (dst, &b) in pad.iter_mut().zip(&key_block) {
                *dst = b ^ mask;
            }
            let mut hash = Sha256::new();
            hash.update(&pad);
            wipe(&mut pad);
            hash
        };
        let hmac = Hmac {
            inner: padded(0x36),
            outer: padded(0x5c),
        };
        wipe(&mut key_block);
        hmac
    }

    pub(crate) fn mac(&self, parts: &[&[u8]]) -> [u8; 32] {
        let mut inner = self.inner.clone();
        for part in parts {
            inner.update(part);
        }
        let mut outer = self.outer.clone();
        outer.update(&inner.finish());
        outer.finish()
    }
}

/// PBKDF2 with one 32-byte block, which is all a verifier needs.
fn pbkdf2(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let hmac = Hmac::new(password);
    let mut u = hmac.mac(&[salt, &1u32.to_be_bytes()]);
    let mut out = u;
    for _ in 1..iterations {
        u = hmac.mac(&[&u]);
        for (dst, &b) in out.iter_mut().zip(&u) {
            *dst ^= b;
        }
    }
    wipe(&mut u);
    out
}

/// No early exit: every byte is compared whatever the first ones say.
fn constant_time_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut difference = 0u8;
    for (x, y) in a.iter().zip(b) {
        difference |= x ^ y;
    }
    difference == 0
}

// ---- the salt ------------------------------------------------------------------

fn rdrand64() -> Option<u64> {
    // CPUID.01H:ECX.RDRAND[bit 30], checked before the instruction
    // is ever issued; the carry flag is the CPU's own success word.
    if core::arch::x86_64::__cpuid(1).ecx & (1 << 30) == 0 {
        return None;
    }
    for _ in 0..10 {
        let value: u64;
        let ok: u8;
        unsafe {
            core::arch::asm!(
                "rdrand {value}",
                "setc {ok}",
                value = out(reg) value,
                ok = out(reg_byte) ok,
                options(nomem, nostack),
            );
        }
        if ok != 0 {
            return Some(value);
        }
        core::hint::spin_loop();
    }
    None
}

/// Hardware randomness or nothing: every byte from RDRAND, and a
/// plain refusal when the CPU has none.  TLS keys use this and only
/// this -- the salt fallback below is documented weak seasoning and
/// must never key a connection.
pub fn rdrand_bytes(out: &mut [u8]) -> bool {
    for chunk in out.chunks_mut(8) {
        let Some(value) = rdrand64() else {
            wipe(out);
            return false;
        };
        chunk.copy_from_slice(&value.to_le_bytes()[..chunk.len()]);
    }
    true
}

fn timestamp_counter() -> u64 {
    // CPUID.01H:EDX.TSC[bit 4]; zero when even that is missing, and
    // the tick count and clock still go into the fallback hash.
    if core::arch::x86_64::__cpuid(1).edx & (1 << 4) == 0 {
        return 0;
    }
    let low: u32;
    let high: u32;
    unsafe {
        core::arch::asm!(
            "rdtsc",
            out("eax") low,
            out("edx") high,
            options(nomem, nostack),
        );
    }
    ((high as u64) << 32) | low as u64
}

/// A fresh 128-bit salt and where it honestly came from.  `ticks` is
/// the PIT count and `clock` the CMOS time packed by the caller;
/// both are fallback seasoning only, never called entropy.
pub fn new_salt(ticks: u64, clock: u64) -> ([u8; 16], u8) {
    if let (Some(a), Some(b)) = (rdrand64(), rdrand64()) {
        let mut salt = [0u8; 16];
        salt[..8].copy_from_slice(&a.to_le_bytes());
        salt[8..].copy_from_slice(&b.to_le_bytes());
        return (salt, SALT_RDRAND);
    }
    let mut hash = Sha256::new();
    hash.update(b"Flow OS account salt, no RDRAND on this CPU");
    hash.update(&timestamp_counter().to_le_bytes());
    hash.update(&ticks.to_le_bytes());
    hash.update(&clock.to_le_bytes());
    // A second counter read after the hashing above: how long that
    // took is the least predictable thing a CPU without RDRAND
    // offers here, which is still not much, and is not claimed to be.
    hash.update(&timestamp_counter().to_le_bytes());
    let digest = hash.finish();
    let mut salt = [0u8; 16];
    salt.copy_from_slice(&digest[..16]);
    (salt, SALT_FALLBACK)
}

// ---- the account and its file ----------------------------------------------------

impl Account {
    pub fn create(username: &[u8], password: &[u8], ticks: u64, clock: u64) -> Self {
        let (salt, salt_source) = new_salt(ticks, clock);
        let mut name = [0u8; MAX_USERNAME];
        name[..username.len()].copy_from_slice(username);
        Account {
            username: name,
            username_len: username.len(),
            salt,
            verifier: pbkdf2(password, &salt, ITERATIONS),
            iterations: ITERATIONS,
            salt_source,
        }
    }

    pub fn verify(&self, password: &[u8]) -> bool {
        // The KDF runs whole even for a password that could never
        // have been set, so the lock screen's timing does not sort
        // guesses into shapes before the delay does its work.
        let mut candidate = pbkdf2(password, &self.salt, self.iterations);
        let ok = constant_time_eq(&candidate, &self.verifier) && valid_password(password);
        wipe(&mut candidate);
        ok
    }

    pub fn encode(&self) -> [u8; FILE_LEN] {
        let mut out = [0u8; FILE_LEN];
        out[..8].copy_from_slice(MAGIC);
        out[8] = VERSION;
        out[9] = KDF_PBKDF2_HMAC_SHA256;
        out[10] = self.username_len as u8;
        out[11] = self.salt_source;
        out[12..16].copy_from_slice(&self.iterations.to_le_bytes());
        out[16..32].copy_from_slice(&self.salt);
        out[32..64].copy_from_slice(&self.verifier);
        out[64..64 + MAX_USERNAME].copy_from_slice(&self.username);
        // 88..96 reserved, zero; 96..128 the unkeyed checksum.
        let checksum = sha256(&out[..96]);
        out[96..].copy_from_slice(&checksum);
        out
    }

    /// Strict, whole-file: anything unexpected is no account at all,
    /// and the caller fails closed on a file that exists but does
    /// not parse, rather than booting past a damaged lock.
    pub fn decode(data: &[u8]) -> Option<Self> {
        if data.len() != FILE_LEN
            || &data[..8] != MAGIC
            || data[8] != VERSION
            || data[9] != KDF_PBKDF2_HMAC_SHA256
            || !matches!(data[11], SALT_RDRAND | SALT_FALLBACK)
            || data[88..96].iter().any(|&b| b != 0)
            || sha256(&data[..96]) != data[96..]
        {
            return None;
        }
        let iterations = u32::from_le_bytes(data[12..16].try_into().ok()?);
        let username_len = data[10] as usize;
        if !(MIN_ITERATIONS..=MAX_ITERATIONS).contains(&iterations)
            || username_len == 0
            || username_len > MAX_USERNAME
            || !valid_username(&data[64..64 + username_len])
            || data[64 + username_len..88].iter().any(|&b| b != 0)
        {
            return None;
        }
        let mut account = Account {
            username: [0; MAX_USERNAME],
            username_len,
            salt: [0; 16],
            verifier: [0; 32],
            iterations,
            salt_source: data[11],
        };
        account.salt.copy_from_slice(&data[16..32]);
        account.verifier.copy_from_slice(&data[32..64]);
        account.username.copy_from_slice(&data[64..88]);
        Some(account)
    }
}
