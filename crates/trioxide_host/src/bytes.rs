//! Strings as bytes, for code that only looks for ASCII characters.

use std::{
    borrow::Cow,
    ops::{Deref, Range},
};

use trioxide_ecma::JsString;

/// A String, each of whose code units is one to three bytes, as in UTF-8. So an unpaired
/// surrogate stays what it is, and a part of the bytes is never found inside of a code unit.
pub(crate) struct Bytes<'t> {
    text: &'t JsString,
    bytes: Cow<'t, [u8]>,
}

impl<'t> Bytes<'t> {
    pub(crate) fn of(text: &'t JsString) -> Self {
        let bytes = match text.as_ascii() {
            Some(own) => own.as_bytes().into(),
            None => encode(&text.to_units()).into(),
        };
        Self { text, bytes }
    }

    pub(crate) fn text(&self) -> &JsString {
        self.text
    }

    /// The String of some of the bytes.
    pub(crate) fn part(&self, range: Range<usize>) -> JsString {
        match self.bytes {
            Cow::Borrowed(_) => self.text.substring(range.start, range.end),
            Cow::Owned(_) => decode(&self.bytes[range]),
        }
    }

    /// The String of the result of a function, which is often what it was given.
    pub(crate) fn or_own(&self, result: &[u8]) -> JsString {
        if *result == **self {
            return self.text.clone();
        }
        decode(result)
    }
}

impl Deref for Bytes<'_> {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

/// The bytes that [`Bytes`] has for code units.
pub(crate) fn encode(units: &[u16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(units.len() * 3 / 2);
    for &unit in units {
        let low = |shift: u32| 0x80 | (unit >> shift & 0x3f).to_le_bytes()[0];
        let high = |shift: u32| (unit >> shift).to_le_bytes()[0];
        match unit {
            0..0x80 => out.push(high(0)),
            0x80..0x800 => out.extend([0xc0 | high(6), low(0)]),
            0x800.. => out.extend([0xe0 | high(12), low(6), low(0)]),
        }
    }
    out
}

/// The String of bytes that [`Bytes`] had.
pub(crate) fn decode(bytes: &[u8]) -> JsString {
    if bytes.is_ascii()
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        return text.into();
    }
    let mut units = Vec::with_capacity(bytes.len());
    let mut rest = bytes.iter().copied().map(u16::from);
    while let Some(first) = rest.next() {
        let mut next = || rest.next().unwrap_or(0) & 0x3f;
        units.push(match first {
            0..0x80 => first,
            0x80..0xe0 => (first & 0x1f) << 6 | next(),
            0xe0.. => (first & 0x0f) << 12 | next() << 6 | next(),
        });
    }
    JsString::from_utf16(&units)
}

#[cfg(test)]
mod tests {
    use super::{decode, encode};

    #[test]
    fn every_unit_comes_back() {
        let units: Vec<u16> = (0..=u16::MAX).rev().collect();
        assert_eq!(decode(&encode(&units)).to_units(), units);
    }
}
