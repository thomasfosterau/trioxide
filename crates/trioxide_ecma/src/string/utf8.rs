//! Strings as UTF-8, and the other way round.

use std::borrow::Cow;

use super::{JsString, Units};

/// How many code units or bytes are looked at together. Most text is ASCII, which then becomes
/// vector instructions.
const AT_ONCE: usize = 16;

impl JsString {
    /// The string as UTF-8, with U+FFFD for unpaired surrogates.
    #[must_use]
    pub fn to_utf8(&self) -> Cow<'_, [u8]> {
        if let Some(text) = self.as_ascii() {
            return Cow::Borrowed(text.as_bytes());
        }
        let mut out = Vec::new();
        self.append_utf8(&mut out);
        Cow::Owned(out)
    }

    /// Adds [`Self::to_utf8`] to `out`.
    pub fn append_utf8(&self, out: &mut Vec<u8>) {
        if let Some(text) = self.as_ascii() {
            return out.extend_from_slice(text.as_bytes());
        }
        // Often a bit more than what is needed, as most text is ASCII.
        out.reserve(self.len() + self.len() / 8);
        match self.units() {
            Units::Latin1(units) => append_latin1(units, out),
            Units::Utf16(units) => append_utf16(units, out),
        }
    }

    /// How many bytes [`Self::to_utf8`] has.
    #[must_use]
    pub fn utf8_length(&self) -> usize {
        if self.is_ascii() {
            return self.len();
        }
        match self.units() {
            Units::Latin1(units) => {
                units.len() + units.iter().filter(|unit| !unit.is_ascii()).count()
            }
            Units::Utf16(units) => utf16_length(units),
        }
    }

    /// The string of a text that isn't ASCII.
    pub(super) fn from_utf8(text: &str) -> Self {
        // The characters up to U+00FF start with a byte up to 0xC3.
        if text.bytes().fold(0, u8::max) <= 0xc3 {
            let mut units = Vec::with_capacity(text.len());
            each_run(text, |run| match run {
                Run::Ascii(bytes) => units.extend_from_slice(bytes),
                Run::Other(character) => units.extend(u8::try_from(character)),
            });
            return Self::of(Units::Latin1(&units));
        }
        let mut units = Vec::with_capacity(text.len());
        each_run(text, |run| match run {
            Run::Ascii(bytes) => units.extend(bytes.iter().copied().map(u16::from)),
            Run::Other(character) => units.extend_from_slice(character.encode_utf16(&mut [0; 2])),
        });
        Self::of(Units::Utf16(&units))
    }
}

/// A part of a text.
enum Run<'t> {
    Ascii(&'t [u8]),
    Other(char),
}

/// Goes through a text, with ASCII characters together.
fn each_run(text: &str, mut run: impl FnMut(Run<'_>)) {
    let mut rest = text;
    while !rest.is_empty() {
        let bytes = rest.as_bytes();
        let chunks = bytes.as_chunks::<AT_ONCE>().0.iter();
        let whole = AT_ONCE * chunks.take_while(|chunk| chunk.is_ascii()).count();
        let others = bytes[whole..].iter();
        let ascii = whole + others.take_while(|byte| byte.is_ascii()).count();
        if ascii > 0 {
            run(Run::Ascii(&bytes[..ascii]));
        }
        let mut characters = rest[ascii..].chars();
        if let Some(character) = characters.next() {
            run(Run::Other(character));
        }
        rest = characters.as_str();
    }
}

/// Whether two code units are one character.
fn is_pair(first: u16, second: u16) -> bool {
    first & 0xfc00 == 0xd800 && second & 0xfc00 == 0xdc00
}

fn append_latin1(units: &[u8], out: &mut Vec<u8>) {
    let (chunks, rest) = units.as_chunks::<AT_ONCE>();
    for chunk in chunks {
        if chunk.is_ascii() {
            out.extend_from_slice(chunk);
        } else {
            append_latin1_units(chunk, out);
        }
    }
    append_latin1_units(rest, out);
}

fn append_latin1_units(units: &[u8], out: &mut Vec<u8>) {
    for unit in units {
        if unit.is_ascii() {
            out.push(*unit);
        } else {
            out.extend_from_slice(&[0xc0 | unit >> 6, 0x80 | unit & 0x3f]);
        }
    }
}

fn append_utf16(units: &[u16], out: &mut Vec<u8>) {
    let mut rest = units;
    while let Some((chunk, after)) = rest.split_first_chunk::<AT_ONCE>() {
        if is_ascii(chunk) {
            out.extend_from_slice(&chunk.map(|unit| unit.to_le_bytes()[0]));
            rest = after;
            continue;
        }
        // A pair can end after the chunk.
        let is_cut = is_pair(chunk[AT_ONCE - 1], after.first().copied().unwrap_or(0));
        let (chunk, after) = rest.split_at(AT_ONCE + usize::from(is_cut));
        append_utf16_units(chunk, out);
        rest = after;
    }
    append_utf16_units(rest, out);
}

fn utf16_length(units: &[u16]) -> usize {
    let mut length = units.len();
    let mut before = 0;
    for chunk in units.chunks(AT_ONCE) {
        if chunk.first_chunk().is_some_and(is_ascii) {
            before = 0;
            continue;
        }
        for &unit in chunk {
            length += usize::from(unit >= 0x80) + usize::from(unit >= 0x800);
            // Four bytes for both, instead of three for each.
            length -= 2 * usize::from(is_pair(before, unit));
            before = unit;
        }
    }
    length
}

fn is_ascii(units: &[u16; AT_ONCE]) -> bool {
    units.iter().fold(0, |all, unit| all | unit) < 0x80
}

fn append_utf16_units(units: &[u16], out: &mut Vec<u8>) {
    let mut units = units.iter();
    while let Some(&unit) = units.next() {
        let [low, high] = unit.to_le_bytes();
        // The six bits from `shift` on.
        let bits = |shift: u32| 0x80 | (unit >> shift).to_le_bytes()[0] & 0x3f;
        match unit {
            0..0x80 => out.push(low),
            0x80..0x800 => out.extend_from_slice(&[0xc0 | high << 2 | low >> 6, bits(0)]),
            0xd800..0xe000 => {
                let second = units.as_slice().first().copied().unwrap_or(0);
                let character = if is_pair(unit, second) {
                    units.next();
                    let (first, second) = (u32::from(unit) & 0x3ff, u32::from(second) & 0x3ff);
                    char::from_u32(0x10000 + (first << 10 | second))
                } else {
                    None
                };
                let character = character.unwrap_or(char::REPLACEMENT_CHARACTER);
                out.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
            }
            _ => out.extend_from_slice(&[0xe0 | high >> 4, bits(6), bits(0)]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(units: &[u16]) {
        let text = JsString::from_utf16(units);
        let expected = String::from_utf16_lossy(units);
        assert_eq!(*text.to_utf8(), *expected.as_bytes(), "{units:x?}");
        assert_eq!(text.utf8_length(), expected.len(), "{units:x?}");
        let back = JsString::from(expected.as_str());
        assert_eq!(
            back,
            JsString::from_utf16(&expected.encode_utf16().collect::<Vec<_>>())
        );
        let is_wide = matches!(back.units(), Units::Utf16(_));
        assert_eq!(is_wide, expected.chars().any(|it| it > '\u{ff}'));
    }

    #[test]
    fn is_what_the_standard_library_makes_for_every_unit_and_place() {
        for unit in 0..=u16::MAX {
            check(&[0x61, unit, 0x62]);
        }
        let units = [0x61, 0x7f, 0x80, 0xe9, 0xff, 0x100, 0x7ff, 0x800, 0x2019];
        let surrogates = [0xd800, 0xdbff, 0xdc00, 0xdfff, 0xd83d, 0xdca1];
        for first in units.into_iter().chain(surrogates) {
            for second in units.into_iter().chain(surrogates) {
                for at in 0..2 * AT_ONCE {
                    let mut text = [0x61; 2 * AT_ONCE + 3];
                    text[at] = first;
                    text[at + 1] = second;
                    check(&text);
                    check(&text[..at + 2]);
                    // With others between them.
                    text[at + 1] = 0x61;
                    text[(at + 1 + AT_ONCE) % text.len()] = second;
                    check(&text);
                }
            }
        }
    }
}
