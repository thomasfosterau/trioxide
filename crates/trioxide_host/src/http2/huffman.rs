//! The Huffman code of HPACK (RFC 7541, appendix B).
//!
//! It is canonical: codes of a length are consecutive in the order of their symbols, and shorter
//! ones come first. So the lengths say everything.

/// How many bits each byte's code has, and that of the end of a string.
#[rustfmt::skip]
const LENGTHS: [u8; 257] = [
    13, 23, 28, 28, 28, 28, 28, 28, 28, 24, 30, 28, 28, 30, 28, 28,
    28, 28, 28, 28, 28, 28, 30, 28, 28, 28, 28, 28, 28, 28, 28, 28,
    6, 10, 10, 12, 13, 6, 8, 11, 10, 10, 8, 11, 8, 6, 6, 6,
    5, 5, 5, 6, 6, 6, 6, 6, 6, 6, 7, 8, 15, 6, 12, 10,
    13, 6, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7,
    7, 7, 7, 7, 7, 7, 7, 7, 8, 7, 8, 13, 19, 13, 14, 6,
    15, 5, 6, 5, 6, 5, 6, 6, 6, 5, 7, 7, 6, 6, 6, 5,
    6, 7, 6, 5, 5, 6, 7, 7, 7, 7, 7, 15, 11, 14, 13, 28,
    20, 22, 20, 20, 22, 22, 22, 23, 22, 23, 23, 23, 23, 23, 24, 23,
    24, 24, 22, 23, 24, 23, 23, 23, 23, 21, 22, 23, 22, 23, 23, 24,
    22, 21, 20, 22, 22, 23, 23, 21, 23, 22, 22, 24, 21, 22, 23, 23,
    21, 21, 22, 21, 23, 22, 23, 23, 20, 22, 22, 22, 23, 22, 22, 23,
    26, 26, 20, 19, 22, 23, 22, 25, 26, 26, 26, 27, 27, 26, 24, 25,
    19, 21, 26, 27, 27, 26, 27, 24, 21, 21, 26, 26, 28, 27, 27, 27,
    20, 24, 20, 21, 22, 21, 21, 23, 22, 22, 25, 25, 24, 24, 26, 23,
    26, 27, 26, 26, 27, 27, 27, 27, 27, 28, 27, 27, 27, 27, 27, 26,
    30,
];

const SHORTEST: usize = 5;
const LONGEST: usize = 30;
const END: u16 = 256;

/// The code, worked out of the lengths.
struct Code {
    /// Of each symbol.
    codes: [u32; 257],
    /// Of each length, the first code, how many there are, and where their symbols start.
    lengths: [(u32, u32, usize); LONGEST + 1],
    /// The symbols in the order of their codes.
    symbols: [u16; 257],
}

const CODE: Code = {
    let mut code = Code {
        codes: [0; 257],
        lengths: [(0, 0, 0); LONGEST + 1],
        symbols: [0; 257],
    };
    let (mut next, mut position, mut length) = (0, 0, SHORTEST);
    while length <= LONGEST {
        next <<= 1;
        let (first, start) = (next, position);
        let mut symbol: u16 = 0;
        while symbol <= END {
            if LENGTHS[symbol as usize] as usize == length {
                code.codes[symbol as usize] = next;
                code.symbols[position] = symbol;
                next += 1;
                position += 1;
            }
            symbol += 1;
        }
        code.lengths[length] = (first, next - first, start);
        length += 1;
    }
    code
};

/// How many bytes some text takes in the code.
pub(super) fn length(text: &[u8]) -> usize {
    let bits: usize = text
        .iter()
        .map(|&byte| usize::from(LENGTHS[usize::from(byte)]))
        .sum();
    bits.div_ceil(8)
}

pub(super) fn encode(text: &[u8], out: &mut Vec<u8>) {
    let (mut pending, mut count) = (0_u64, 0);
    for &byte in text {
        let length = LENGTHS[usize::from(byte)];
        pending = pending << length | u64::from(CODE.codes[usize::from(byte)]);
        count += length;
        while count >= 8 {
            count -= 8;
            #[expect(clippy::cast_possible_truncation, reason = "takes the low byte")]
            out.push((pending >> count) as u8);
        }
    }
    if count > 0 {
        // The rest are the first bits of the end's code, which are ones.
        let rest = pending << (8 - count) | (0xff >> count);
        #[expect(clippy::cast_possible_truncation, reason = "takes the low byte")]
        out.push(rest as u8);
    }
}

/// What some text in the code says. `None` if it isn't valid.
pub(super) fn decode(input: &[u8]) -> Option<Vec<u8>> {
    let mut text = Vec::with_capacity(input.len() * 8 / SHORTEST);
    let (mut code, mut length) = (0_u32, 0);
    for byte in input {
        for bit in (0..8).rev() {
            code = code << 1 | u32::from(byte >> bit & 1);
            length += 1;
            let (first, count, start) = CODE.lengths[length];
            // Codes that are longer are above those of a length.
            let index = code.wrapping_sub(first);
            if index < count {
                let symbol = CODE.symbols[start + index as usize];
                text.push(u8::try_from(symbol).ok()?);
                (code, length) = (0, 0);
            } else if length == LONGEST {
                return None;
            }
        }
    }
    // What is left has to be padding: less than a byte of ones.
    (length < 8 && code == (1 << length) - 1).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_examples_of_the_specification() {
        // RFC 7541, C.4.1 and C.6.1
        for (text, code) in [
            (
                "www.example.com",
                &[
                    0xf1, 0xe3, 0xc2, 0xe5, 0xf2, 0x3a, 0x6b, 0xa0, 0xab, 0x90, 0xf4, 0xff,
                ][..],
            ),
            ("private", &[0xae, 0xc3, 0x77, 0x1a, 0x4b][..]),
            (
                "Mon, 21 Oct 2013 20:13:21 GMT",
                &[
                    0xd0, 0x7a, 0xbe, 0x94, 0x10, 0x54, 0xd4, 0x44, 0xa8, 0x20, 0x05, 0x95, 0x04,
                    0x0b, 0x81, 0x66, 0xe0, 0x82, 0xa6, 0x2d, 0x1b, 0xff,
                ][..],
            ),
        ] {
            let mut encoded = Vec::new();
            encode(text.as_bytes(), &mut encoded);
            assert_eq!(encoded, code);
            assert_eq!(length(text.as_bytes()), encoded.len());
            assert_eq!(decode(&encoded).as_deref(), Some(text.as_bytes()));
        }
    }

    #[test]
    fn reads_back_every_byte() {
        let text: Vec<u8> = (0..=255).chain((0..=255).rev()).collect();
        let mut encoded = Vec::new();
        encode(&text, &mut encoded);
        assert_eq!(decode(&encoded), Some(text));
    }

    #[test]
    fn refuses_wrong_padding() {
        // `a` is 00011: padded with zeros, with a whole byte, and with the end's code.
        assert_eq!(decode(&[0b0001_1111]).as_deref(), Some(&b"a"[..]));
        assert_eq!(decode(&[0b0001_1000]), None);
        assert_eq!(decode(&[0b0001_1111, 0xff]), None);
        assert_eq!(decode(&[0xff; 4]), None);
    }
}
