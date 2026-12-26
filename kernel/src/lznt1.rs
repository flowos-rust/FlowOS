//! Bounded LZNT1 encoding and expansion (MS-XCA sections 2.5 and 3.3).
//! The caller supplies scratch output and decides when to publish it.

pub(crate) const CHUNK: usize = 4096;
// Match the Windows standard-engine allocation; the last bytes are reserved.
pub(crate) const STANDARD_WORKSPACE: usize = 0x8010;
const HASH_BUCKETS: usize = 8192;
const PREV_OFFSET: usize = HASH_BUCKETS * 2;
const MAX_CHAIN: usize = 32;

fn length_bits(at: usize) -> usize {
    let mut bits = 12;
    let mut previous = at.saturating_sub(1);
    while previous >= 16 {
        bits -= 1;
        previous >>= 1;
    }
    bits
}

fn slot(work: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([work[offset], work[offset + 1]])
}
fn set_slot(work: &mut [u8], offset: usize, value: u16) {
    work[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}
fn hash(src: &[u8], at: usize) -> usize {
    let key = u32::from_le_bytes([src[at], src[at + 1], src[at + 2], 0]);
    (key.wrapping_mul(0x9e37_79b1) >> 19) as usize
}
fn remember(src: &[u8], at: usize, work: &mut [u8]) {
    if at + 3 > src.len() { return; }
    let head = hash(src, at) * 2;
    let previous = slot(work, head);
    set_slot(work, PREV_OFFSET + at * 2, previous);
    set_slot(work, head, at as u16 + 1); // 0 is an empty bucket
}

fn token(src: &[u8], at: usize, work: &[u8]) -> Option<(u16, usize)> {
    if at == 0 || at + 3 > src.len() { return None; }
    let bits = length_bits(at);
    let max_distance = 1 << (16 - bits);
    let max_length = (src.len() - at).min((1 << bits) + 2);
    let mut next = slot(work, hash(src, at) * 2);
    let mut best_length = 2;
    let mut best_distance = 0;
    for _ in 0..MAX_CHAIN {
        if next == 0 { break; }
        let prior = usize::from(next - 1);
        let distance = at - prior;
        if distance > max_distance { break; } // every older entry is farther away
        if src[prior..prior + 3] == src[at..at + 3] {
            let mut count = 3;
            while count < max_length && src[prior + count] == src[at + count] { count += 1; }
            if count > best_length {
                best_length = count;
                best_distance = distance;
                if count == max_length { break; }
            }
        }
        next = slot(work, PREV_OFFSET + prior * 2);
    }
    (best_length >= 3).then(|| (((best_distance - 1) << bits | (best_length - 3)) as u16, best_length))
}

fn compress_chunk(src: &[u8], packed: &mut [u8], work: &mut [u8]) -> Option<usize> {
    work[..PREV_OFFSET].fill(0);
    let (mut read, mut write) = (0, 0);
    while read < src.len() {
        let flags_at = write;
        let mut flags = 0u8;
        write += 1;
        for bit in 0..8 {
            if read == src.len() { break; }
            let count = if let Some((code, count)) = token(src, read, work) {
                packed.get_mut(write..write + 2)?.copy_from_slice(&code.to_le_bytes());
                write += 2;
                flags |= 1 << bit;
                count
            } else {
                *packed.get_mut(write)? = src[read];
                write += 1;
                1
            };
            for position in read..read + count { remember(src, position, work); }
            read += count;
        }
        *packed.get_mut(flags_at)? = flags;
    }
    Some(write)
}

pub(crate) fn compress(input: &[u8], output: &mut [u8], work: &mut [u8], temporary: &mut [u8; CHUNK]) -> Option<usize> {
    if work.len() < STANDARD_WORKSPACE { return None; }
    if input.is_empty() {
        output.get_mut(..2)?.fill(0);
        return Some(2);
    }
    let mut end = 0;
    for chunk in input.chunks(CHUNK) {
        let matched = compress_chunk(chunk, &mut temporary[..chunk.len()], work);
        let (flags, body): (u16, &[u8]) = match matched {
            Some(n) if n < chunk.len() => (0xb000, &temporary[..n]),
            _ => (0x3000, chunk),
        };
        let header = flags | (body.len() - 1) as u16;
        output.get_mut(end..end + 2)?.copy_from_slice(&header.to_le_bytes());
        end += 2;
        output.get_mut(end..end + body.len())?.copy_from_slice(body);
        end += body.len();
    }
    Some(end)
}


fn word(bytes: &[u8], at: usize) -> Option<u16> {
    let p = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([p[0], p[1]]))
}

fn expand_chunk(input: &[u8], output: &mut [u8]) -> Option<usize> {
    let mut src = 0;
    let mut dst: usize = 0;
    while src < input.len() {
        let flags = input[src];
        src += 1;
        for bit in 0..8 {
            if src == input.len() { break; }
            if flags & (1 << bit) == 0 {
                *output.get_mut(dst)? = input[src];
                src += 1;
                dst += 1;
            } else {
                let code = word(input, src)? as usize;
                src += 2;
                let length_bits = length_bits(dst);
                let distance = (code >> length_bits) + 1;
                let count = (code & ((1 << length_bits) - 1)) + 3;
                if distance > dst || count > output.len().saturating_sub(dst) { return None; }
                // Repeated runs may intentionally refer to data this token
                // has just produced. Copy each byte after reading it.
                for _ in 0..count {
                    output[dst] = output[dst - distance];
                    dst += 1;
                }
            }
        }
    }
    Some(dst)
}

pub(crate) fn expand(input: &[u8], output: &mut [u8]) -> Option<usize> {
    if input.len() < 2 { return None; }
    let mut src = 0;
    let mut dst = 0;
    while src < input.len() {
        let header = word(input, src)?;
        src += 2;
        if header == 0 { break; }
        if header & 0x7000 != 0x3000 { return None; }
        let stored = usize::from(header & 0x0fff) + 1;
        let end = src.checked_add(stored)?;
        let chunk = input.get(src..end)?;
        // Non-final chunks occupy one 4 KiB logical block. A short
        // final chunk is not padded (including when followed by zero).
        let start = (dst + CHUNK - 1) & !(CHUNK - 1);
        output.get_mut(dst..start)?.fill(0);
        let limit = (start + CHUNK).min(output.len());
        let target = output.get_mut(start..limit)?;
        let count = if header & 0x8000 != 0 {
            expand_chunk(chunk, target)?
        } else {
            target.get_mut(..stored)?.copy_from_slice(chunk);
            stored
        };
        dst = start + count;
        src = end;
        // An empty non-final chunk still occupies a logical block.
        if count == 0 && src < input.len() && word(input, src)? != 0 {
            let finish = start + CHUNK;
            output.get_mut(start..finish)?.fill(0);
            dst = finish;
        }
    }
    Some(dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_known_match_and_literal_streams() {
        let mut work = [0xa5; STANDARD_WORKSPACE];
        let mut scratch = [0x55; CHUNK];
        let mut encoded = [0x55; 32];
        assert_eq!(compress(b"ABCDABCDABCD", &mut encoded, &mut work, &mut scratch), Some(9));
        assert_eq!(&encoded[..9], &[6, 0xb0, 0x10, b'A', b'B', b'C', b'D', 5, 0x30]);
        assert_eq!(encoded[9], 0x55);
        assert_eq!(compress(b"abcd", &mut encoded, &mut work, &mut scratch), Some(6));
        assert_eq!(&encoded[..6], &[3, 0x30, b'a', b'b', b'c', b'd']);
        assert_eq!(compress(b"ABCDABCDABCD", &mut encoded[..8], &mut work, &mut scratch), None);
        assert_eq!(compress(b"", &mut encoded, &mut work, &mut scratch), Some(2));
        assert_eq!(&encoded[..2], &[0, 0]);
    }

    #[test]
    fn encode_chunk_boundaries_and_adversarial_patterns() {
        let mut work = [0xa5; STANDARD_WORKSPACE];
        let mut scratch = [0x55; CHUNK];
        let mut input = [0u8; CHUNK * 16];
        let mut encoded = [0u8; (CHUNK + 2) * 16];
        let mut decoded = [0u8; CHUNK * 16];
        let mut random = 0x1234_5678u32;
        for (i, byte) in input.iter_mut().enumerate() {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *byte = if i / CHUNK % 2 != 0 { ((i * 7) % 127) as u8 } else { (random >> 22) as u8 };
        }
        for n in [1, 16, 17, 32, 33, 254, 511, 4095, 4096, 4097, 8192, input.len()] {
            let got = compress(&input[..n], &mut encoded, &mut work, &mut scratch).unwrap();
            assert!(got <= n + n.div_ceil(CHUNK) * 2);
            assert_eq!(expand(&encoded[..got], &mut decoded), Some(n));
            assert_eq!(&decoded[..n], &input[..n]);
        }
    }

    #[test]
    fn literal_match_terminator_and_short_output() {
        let block = [6, 0xb0, 0x10, b'A', b'B', b'C', b'D', 5, 0x30];
        let mut out = [0x55; 32];
        assert_eq!(expand(&block, &mut out), Some(12));
        assert_eq!(&out[..12], b"ABCDABCDABCD");
        assert_eq!(out[12], 0x55);
        assert_eq!(expand(&block, &mut out[..11]), None);
        assert_eq!(expand(&[0, 0], &mut out), Some(0));
        assert_eq!(expand(&[0, 0x30, b'z', 0, 0], &mut out), Some(1));
        assert_eq!(out[0], b'z');
    }

    #[test]
    fn microsoft_ms_xca_section_3_3() {
        let compressed = [
            56, 176, 136, 70, 35, 32, 0, 32, 71, 32, 65, 0, 16, 162, 71,
            1, 160, 69, 32, 68, 0, 8, 69, 1, 80, 121, 0, 192, 69, 32, 5,
            36, 19, 136, 5, 180, 2, 74, 68, 239, 3, 88, 2, 140, 9, 22, 1,
            72, 69, 0, 190, 0, 158, 0, 4, 1, 24, 144, 0,
        ];
        let expected = [
            70, 35, 32, 70, 35, 32, 71, 32, 65, 32, 65, 32, 71, 32, 70,
            35, 32, 69, 32, 68, 32, 68, 32, 69, 32, 70, 35, 32, 70, 35,
            32, 69, 32, 69, 32, 70, 35, 32, 70, 35, 32, 71, 32, 65, 32,
            65, 32, 71, 32, 70, 35, 32, 69, 32, 68, 32, 68, 32, 69, 32,
            70, 35, 32, 69, 32, 68, 32, 68, 32, 69, 32, 69, 32, 70, 35,
            32, 68, 32, 69, 32, 70, 35, 32, 71, 32, 70, 35, 32, 68, 32,
            69, 32, 70, 35, 32, 71, 32, 70, 35, 32, 69, 32, 68, 32, 69,
            32, 65, 32, 70, 35, 32, 70, 35, 32, 71, 32, 65, 32, 65, 32,
            71, 32, 70, 35, 32, 69, 32, 68, 32, 68, 32, 69, 32, 70, 35,
            32, 69, 32, 68, 32, 68, 0,
        ];
        let mut out = [0; 256];
        let n = expand(&compressed, &mut out).expect("Microsoft vector");
        assert_eq!(&out[..n], expected);
    }

    #[test]
    fn nonfinal_chunk_alignment_and_new_history() {
        let mut out = [0x55; CHUNK + 2];
        assert_eq!(expand(&[0, 0x30, b'x', 0, 0x30, b'y'], &mut out), Some(CHUNK + 1));
        assert_eq!(out[0], b'x');
        assert!(out[1..CHUNK].iter().all(|&v| v == 0));
        assert_eq!(out[CHUNK], b'y');
        assert_eq!(out[CHUNK + 1], 0x55);
        assert_eq!(expand(&[0, 0x30, b'x', 2, 0xb0, 1, 0, 0], &mut out), None);
    }

    #[test]
    fn reject_bad_headers_lengths_and_history() {
        let mut out = [0; 8192];
        for bad in [&[][..], &[0x01], &[0x03, 0x30, 1, 2], &[0, 0x20, b'z'],
            &[1, 0xb0, 1, 0], &[2, 0xb0, 1, 0, 0], &[3, 0xb0, 2, b'x', 0xff, 0x0f],
            &[0, 0x30, b'x', 0xff]] {
            assert_eq!(expand(bad, &mut out), None, "{bad:?}");
        }
    }
}
