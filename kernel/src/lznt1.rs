//! Bounded LZNT1 expansion (MS-XCA sections 2.5 and 3.3).
//! The caller supplies scratch output and decides when to publish it.

pub(crate) const CHUNK: usize = 4096;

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
                let mut length_bits = 12;
                let mut position = dst.checked_sub(1)?;
                while position >= 16 {
                    length_bits -= 1;
                    position >>= 1;
                }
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
