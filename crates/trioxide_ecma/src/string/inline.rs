//! Very short strings, which are kept in the reference itself instead of in a block.
//!
//! Blocks have an even address. The first byte of anything else is odd: it has the length, and the
//! code units follow it. Not every short string is kept like this: those that a program is
//! written with, that are added to, or that property keys use have a block.

use std::{cmp::Ordering, marker::PhantomData, num::NonZero, ptr::NonNull, slice};

use super::{JsString, Units};

/// How many code units there is room for, all at most U+00FF.
pub(super) const MOST: usize = size_of::<usize>() - 1;

/// The code units of a very short string while it is made: the first one is the lowest byte.
#[derive(Clone, Copy, Default)]
pub(super) struct Short {
    units: usize,
    length: usize,
}

impl Short {
    /// Adds code units, for which there has to be room.
    #[inline]
    pub(super) fn push(&mut self, units: &[u8]) {
        debug_assert!(self.length + units.len() <= MOST, "there is room");
        #[expect(clippy::cast_possible_truncation, reason = "there is room")]
        let word = word_of(units) as usize;
        self.units |= word << (8 * self.length);
        self.length += units.len();
    }

    /// Adds code units, which have to be at most U+00FF.
    #[inline]
    pub(super) fn push_any(&mut self, units: Units<'_>) {
        match units {
            Units::Latin1(units) => self.push(units),
            Units::Utf16(units) => {
                for unit in units {
                    self.push(&unit.to_le_bytes()[..1]);
                }
            }
        }
    }

    /// The string.
    #[inline]
    pub(super) fn finish(self) -> JsString {
        let word = NonZero::new(self.units << 8 | self.length << 1 | 1);
        let word = word.expect("the lowest bit is set");
        JsString(NonNull::without_provenance(word), PhantomData)
    }
}

/// At most eight bytes as one number, the first one lowest.
#[inline]
pub(super) const fn word_of(bytes: &[u8]) -> u64 {
    // The parts can overlap, where both have the same bits.
    if let (Some(first), Some(last)) = (bytes.first_chunk(), bytes.last_chunk()) {
        let (first, last) = (u32::from_le_bytes(*first), u32::from_le_bytes(*last));
        return first as u64 | (last as u64) << (8 * (bytes.len() - 4));
    }
    match *bytes {
        [] => 0,
        [a] => a as u64,
        [a, b] => u16::from_le_bytes([a, b]) as u64,
        [a, b, c, ..] => u32::from_le_bytes([a, b, c, 0]) as u64,
    }
}

/// The reference to a string of so few code units.
#[expect(
    clippy::cast_possible_truncation,
    reason = "it is as short as a reference"
)]
#[inline]
const fn reference_of(units: &[u8]) -> usize {
    assert!(units.len() <= MOST, "it is short enough");
    ((word_of(units) as usize) << 8) | (units.len() << 1) | 1
}

/// A text that is part of the program, and as short as a reference.
#[derive(Debug, Clone, Copy)]
pub struct ShortText(NonZero<usize>);

impl ShortText {
    /// One for text that is ASCII, if it is short enough.
    #[must_use]
    pub const fn new(text: &str) -> Option<Self> {
        if text.len() > MOST {
            return None;
        }
        match NonZero::new(reference_of(text.as_bytes())) {
            Some(word) => Some(Self(word)),
            None => None,
        }
    }

    /// The string.
    #[inline]
    #[must_use]
    pub const fn string(self) -> JsString {
        JsString(NonNull::without_provenance(self.0), PhantomData)
    }
}

impl JsString {
    /// Whether it has no block.
    #[inline]
    pub(super) fn is_inline(&self) -> bool {
        self.address() & 1 == 1
    }

    /// The string of so few code units at most U+00FF.
    #[inline]
    pub(super) fn inline(units: &[u8]) -> Self {
        let mut short = Short::default();
        short.push(units);
        short.finish()
    }

    /// The number of code units, if it has no block.
    #[inline]
    pub(super) fn inline_length(&self) -> usize {
        debug_assert!(self.is_inline(), "it has no block");
        self.address() >> 1 & 7
    }

    /// The code units, if it has no block.
    #[inline]
    pub(super) fn inline_units(&self) -> &[u8] {
        let length = self.inline_length();
        // SAFETY: they are in this reference after its first byte, and it doesn't change while it
        // is borrowed.
        unsafe { slice::from_raw_parts((&raw const *self).cast::<u8>().add(1), length) }
    }

    /// Whether every code unit is ASCII, if it has no block.
    #[inline]
    pub(super) fn is_inline_ascii(&self) -> bool {
        const HIGH: usize = (usize::MAX / 0xff) << 7;
        self.address() & HIGH == 0
    }

    /// The code units as one number, the first one lowest, if it has no block.
    #[inline]
    pub(super) fn inline_word(&self) -> usize {
        debug_assert!(self.is_inline(), "it has no block");
        self.address() >> 8
    }

    /// Whether the code units are these.
    #[inline]
    pub(super) fn is_text(&self, text: &[u8]) -> bool {
        if self.is_inline() {
            // Often the text is known where this is compiled, and then so is its reference.
            return text.len() <= MOST && self.address() == reference_of(text);
        }
        self.len() == text.len() && matches!(self.units(), Units::Latin1(units) if units == text)
    }

    /// Whether the code units of an inline string are in this at `index`, unless that has any
    /// above U+00FF.
    ///
    /// This doesn't read what was perhaps written just now in larger parts, which is slow.
    #[expect(clippy::cast_possible_truncation, reason = "the units are as short")]
    #[expect(
        clippy::inline_always,
        reason = "often the sought text is known where this is compiled"
    )]
    #[inline(always)]
    pub(super) fn has_inline_at(&self, search: &Self, index: usize) -> Option<bool> {
        let length = search.inline_length();
        let word = if self.is_inline() {
            if self.inline_length() < index + length {
                return Some(false);
            }
            let rest = self.inline_word().wrapping_shr(8 * index as u32);
            rest & ((1 << (8 * length)) - 1)
        } else {
            let Units::Latin1(units) = self.units() else {
                return None;
            };
            match units.get(index..index + length) {
                Some(units) => word_of(units) as usize,
                None => return Some(false),
            }
        };
        Some(word == search.inline_word())
    }

    /// Whether this, which has a block, has the code units of an inline string.
    #[inline]
    pub(super) fn is_inline_text(&self, other: &Self) -> bool {
        self.len() == other.inline_length() && self.has_inline_at(other, 0) == Some(true)
    }

    /// How two inline strings are sorted.
    #[inline]
    pub(super) fn compare_inline(&self, other: &Self) -> Ordering {
        let key = |text: &Self| (text.inline_word().swap_bytes(), text.inline_length());
        key(self).cmp(&key(other))
    }
}
