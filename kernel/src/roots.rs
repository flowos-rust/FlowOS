//! Mozilla's website roots, on disk, one certificate at a time.
//!
//! The data is Mozilla's own, not Flow's: the server-authentication
//! trusted delegators from an official NSS source release
//! (tools/mozilla-roots/SOURCE.txt names the release, archive URL
//! and hashes; COPYING there is the Mozilla Public License 2.0, and
//! the unaltered certdata.txt sits beside it).  the author chose
//! Mozilla roots explicitly on 2026-12-16.  tools/make_mozilla_roots.py
//! packs the exact DER bytes, each root's server distrust-after date
//! when Mozilla set one, and an index sorted by SHA-256 of the DER
//! subject into FLOWCA/ROOTS.BIN; MANIFEST.TXT and LICENSE.TXT ride
//! beside it on the disk.
//!
//! Light on RAM by shape, not by promise: the store stays on disk.
//! Before any DNS or packet the whole file is hashed in the caller's
//! bounded scratch against the size and SHA-256 compiled into this
//! kernel (roots_data.rs), so a changed, damaged or substituted
//! store opens no site.  During the handshake the index is
//! binary-searched by reading single 80-byte entries, and only the
//! one matching certificate is loaded, into https.rs's named root
//! buffer, and hashed against its index entry before x509.rs sees
//! it.  No root is kept between connections.
//!
//! What this is not: no revocation (CRL/OCSP), no Certificate
//! Transparency (so a distrust-after date is compared with the
//! leaf's notBefore only, never an SCT), no name-constraint or
//! policy processing beyond x509.rs's strict refusals, and no
//! silent update.  Updating means a newer official NSS release,
//! tools/make_mozilla_roots.py, and a rebuilt kernel and image; the
//! script's header has the exact steps.  FAT32 has no permissions,
//! so the hash is the real guard: anyone holding the disk can damage
//! the store, and Flow then refuses HTTPS rather than trusting it.
//! The guarded writer also refuses FLOWCA outright, so programs
//! inside Flow cannot do even that.

use super::account::{sha256, Sha256};

include!("roots_data.rs");

const MAGIC: &[u8; 8] = b"FLOWCA1\0";
const HEADER: usize = 64;
const ENTRY: usize = 80;

/// The lookup's own named scratch: one header and one index entry,
/// for the browser's RAM receipt.  The certificate itself lives in
/// https.rs's workspace and is counted there.
pub const LOOKUP_SCRATCH_BYTES: usize = HEADER + ENTRY;

const DAMAGED: &str = "HTTPS refused: the Mozilla root store is missing or damaged; no site opens";

/// One matched root, already copied into the caller's buffer.
pub struct Found {
    pub len: usize,
    /// Mozilla's server distrust-after, when this root carries one.
    pub distrust_after: Option<i64>,
}

fn read_whole(
    read: &mut dyn FnMut(usize, &mut [u8]) -> Option<usize>,
    at: usize,
    out: &mut [u8],
) -> Result<(), &'static str> {
    if read(at, out) == Some(out.len()) {
        Ok(())
    } else {
        Err(DAMAGED)
    }
}

fn u16le(bytes: &[u8], at: usize) -> usize {
    u16::from_le_bytes([bytes[at], bytes[at + 1]]) as usize
}

fn u32le(bytes: &[u8], at: usize) -> usize {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as usize
}

fn header_ok(header: &[u8; HEADER]) -> bool {
    &header[..8] == MAGIC
        && u16le(header, 8) == ROOT_COUNT
        && u16le(header, 10) == ENTRY
        && u16le(header, 12) == HEADER
        && u16le(header, 14) == 0
        && u32le(header, 16) == HEADER
        && u32le(header, 20) == HEADER + ROOT_COUNT * ENTRY
        && u32le(header, 24) == STORE_BYTES
}

/// Hash the whole store through the caller's scratch and compare it
/// with the kernel's compiled-in size and SHA-256.  Called before
/// DNS or any packet, once per browser fetch that needs HTTPS.
pub fn verify_store(
    size: usize,
    scratch: &mut [u8],
    read: &mut dyn FnMut(usize, &mut [u8]) -> Option<usize>,
) -> Result<(), &'static str> {
    if size != STORE_BYTES || scratch.is_empty() {
        return Err(DAMAGED);
    }
    let mut hash = Sha256::new();
    let mut at = 0;
    while at < STORE_BYTES {
        let take = scratch.len().min(STORE_BYTES - at);
        read_whole(read, at, &mut scratch[..take])?;
        if at == 0 {
            let mut header = [0u8; HEADER];
            if take < HEADER {
                return Err(DAMAGED);
            }
            header.copy_from_slice(&scratch[..HEADER]);
            if !header_ok(&header) {
                return Err(DAMAGED);
            }
        }
        hash.update(&scratch[..take]);
        at += take;
    }
    if hash.finish() == STORE_SHA256 {
        Ok(())
    } else {
        Err(DAMAGED)
    }
}

/// The one root whose DER subject is `issuer`, or None when Mozilla
/// trusts no such subject for websites.  The store must already have
/// passed verify_store; the header, the entry's bounds and the
/// certificate's own hash are checked again here anyway, because a
/// disk can change between two reads and trust may not.
pub fn find(
    issuer: &[u8],
    out: &mut [u8],
    read: &mut dyn FnMut(usize, &mut [u8]) -> Option<usize>,
) -> Result<Option<Found>, &'static str> {
    let mut header = [0u8; HEADER];
    read_whole(read, 0, &mut header)?;
    if !header_ok(&header) {
        return Err(DAMAGED);
    }
    let wanted = sha256(issuer);
    let (mut low, mut high) = (0usize, ROOT_COUNT);
    let mut entry = [0u8; ENTRY];
    while low < high {
        let mid = low + (high - low) / 2;
        read_whole(read, HEADER + mid * ENTRY, &mut entry)?;
        match entry[..32].cmp(&wanted) {
            core::cmp::Ordering::Less => low = mid + 1,
            core::cmp::Ordering::Greater => high = mid,
            core::cmp::Ordering::Equal => {
                let offset = u32le(&entry, 64);
                let len = u16le(&entry, 68);
                if u16le(&entry, 70) != 0
                    || len == 0
                    || len > out.len()
                    || offset < HEADER + ROOT_COUNT * ENTRY
                    || offset.checked_add(len).is_none_or(|end| end > STORE_BYTES)
                {
                    return Err(DAMAGED);
                }
                read_whole(read, offset, &mut out[..len])?;
                if sha256(&out[..len]) != entry[32..64] {
                    return Err(DAMAGED);
                }
                let distrust = i64::from_le_bytes(entry[72..80].try_into().unwrap());
                return Ok(Some(Found {
                    len,
                    distrust_after: (distrust != 0).then_some(distrust),
                }));
            }
        }
    }
    Ok(None)
}
