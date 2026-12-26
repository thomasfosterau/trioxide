//! Source text, which may have halves of surrogate pairs, for a parser that takes UTF-8.

use crate::{JsString, string::Units};

/// The character that stands for the first half. The others follow it, up to the last character.
const FIRST: u32 = 0x0010_F800;

/// Source text as the parser takes it.
#[derive(Debug, Clone, Default)]
pub(super) struct SourceText {
    pub(super) text: String,
    /// Whether the characters from [`FIRST`] stand for halves of surrogate pairs.
    has_halves: bool,
}

impl SourceText {
    pub(super) fn new(source: &JsString) -> Self {
        let mut has_halves = false;
        let mut text = String::new();
        let units = match source.units() {
            Units::Latin1(units) => {
                text.extend(units.iter().map(|unit| char::from(*unit)));
                &[]
            }
            Units::Utf16(units) => units,
        };
        for unit in char::decode_utf16(units.iter().copied()) {
            text.push(unit.unwrap_or_else(|half| {
                has_halves = true;
                let index = u32::from(half.unpaired_surrogate()) - 0xD800;
                char::from_u32(FIRST + index).unwrap_or(char::REPLACEMENT_CHARACTER)
            }));
        }
        Self { text, has_halves }
    }

    /// Text that code around the others is.
    pub(super) fn with(&self, text: String) -> Self {
        Self { text, ..*self }
    }

    pub(super) fn push(&mut self, other: &Self) {
        self.text.push_str(&other.text);
        self.has_halves |= other.has_halves;
    }

    /// What a part of the text means.
    pub(super) fn string(&self, text: &str) -> JsString {
        if !self.has_halves {
            return text.into();
        }
        let mut units = Vec::new();
        for character in text.chars() {
            match u32::from(character).checked_sub(FIRST) {
                #[expect(clippy::cast_possible_truncation, reason = "there are 0x800 of them")]
                Some(index) => units.push(0xD800 + index as u16),
                None => units.extend_from_slice(character.encode_utf16(&mut [0; 2])),
            }
        }
        JsString::from_utf16(&units)
    }
}
