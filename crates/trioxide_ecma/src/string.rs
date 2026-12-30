//! The String type: immutable sequences of UTF-16 code units.

use std::{
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    marker::PhantomData,
    ptr::NonNull,
    rc::Rc,
};

use memchr::{memchr, memmem, memrchr};

use self::block::Header;
pub(crate) use self::block::Piece;
pub use self::block::{StackText, StringBuilder};
pub use self::inline::ShortText;

mod block;
mod inline;
mod utf8;

/// A JavaScript string.
///
/// Strings without code units above U+00FF take one byte per unit. Concatenating long strings
/// keeps both halves and joins them when the contents are first needed, so building a string
/// with `+=` takes linear time. A long substring keeps the string that it is part of.
///
/// It points to a block with a count, as [`Rc`] does, or to a [`StaticText`]. Most strings that
/// are as short as a pointer have no block, and are [`inline`] instead.
#[repr(transparent)]
pub struct JsString(NonNull<Header>, PhantomData<Rc<()>>);

/// A text that is part of the program.
#[derive(Debug)]
#[repr(transparent)]
pub struct StaticText(Header);

// SAFETY: nothing writes to one.
unsafe impl Send for StaticText {}
// SAFETY: as above.
unsafe impl Sync for StaticText {}

impl StaticText {
    /// One for text that is ASCII.
    #[must_use]
    pub const fn new(text: &'static str) -> Self {
        Self::of(text.as_bytes())
    }

    /// How it is sorted beside this text, which is ASCII or something that it can't be.
    pub(crate) const fn compared_with(&'static self, text: &str) -> Ordering {
        let (text, units) = (text.as_bytes(), self.0.static_units());
        let mut index = 0;
        while index < text.len() && index < units.len() {
            if units[index] != text[index] {
                return if units[index] < text[index] {
                    Ordering::Less
                } else {
                    Ordering::Greater
                };
            }
            index += 1;
        }
        if units.len() == text.len() {
            Ordering::Equal
        } else if units.len() < text.len() {
            Ordering::Less
        } else {
            Ordering::Greater
        }
    }

    /// One for code units that are all at most U+00FF.
    const fn of(units: &'static [u8]) -> Self {
        Self(Header::of_static(units))
    }
}

/// The code units of a string, which other threads can have.
#[derive(Debug, Clone)]
pub(crate) enum Flat {
    /// All at most U+00FF.
    Latin1(Vec<u8>),
    Utf16(Vec<u16>),
}

/// A string's code units.
#[derive(Debug, Clone, Copy)]
pub enum Units<'s> {
    /// All at most U+00FF.
    Latin1(&'s [u8]),
    /// Any others.
    Utf16(&'s [u16]),
}

impl Units<'_> {
    #[inline]
    pub(crate) fn len(self) -> usize {
        match self {
            Self::Latin1(units) => units.len(),
            Self::Utf16(units) => units.len(),
        }
    }

    /// Whether one is above U+00FF, which isn't so for every part of a string where one is.
    #[inline]
    pub(crate) fn is_wide(self) -> bool {
        match self {
            Self::Latin1(_) => false,
            Self::Utf16(units) => units.iter().any(|unit| *unit > 0xFF),
        }
    }

    /// Where the first one that is `unit` is, at or after `from`.
    pub(crate) fn position(self, unit: u16, from: usize) -> Option<usize> {
        let found = match self {
            Self::Latin1(units) => memchr(u8::try_from(unit).ok()?, units.get(from..)?),
            Self::Utf16(units) => position(units.get(from..)?, unit),
        };
        found.map(|index| from + index)
    }

    /// Whether `search` is in this at `index`.
    #[inline]
    pub(crate) fn has_at(self, search: Units<'_>, index: usize) -> bool {
        has_at(self, search, index)
    }

    /// Those from `start` to before `end`.
    #[inline]
    pub(crate) fn range(self, start: usize, end: usize) -> Self {
        match self {
            Self::Latin1(units) => Self::Latin1(&units[start..end]),
            Self::Utf16(units) => Self::Utf16(&units[start..end]),
        }
    }
}

/// Where `unit` is first.
fn position(units: &[u16], unit: u16) -> Option<usize> {
    const AT_ONCE: usize = 16;
    // Without branches in between, so that it becomes vector instructions.
    let has = |chunk: &[u16; AT_ONCE]| chunk.iter().filter(|it| **it == unit).count() > 0;
    let chunks = units.as_chunks().0.iter();
    let start = AT_ONCE * chunks.take_while(|chunk| !has(chunk)).count();
    let found = units[start..].iter().position(|it| *it == unit);
    found.map(|index| start + index)
}

/// In longer texts, preparing a search for a word pays off.
const MOST_SCANNED: usize = 256;

impl JsString {
    /// The string of a text that is part of the program.
    #[inline]
    #[must_use]
    pub fn literal(literal: &'static StaticText) -> Self {
        Self::of_static(&literal.0)
    }

    /// A copy of the code units, for another thread.
    pub(crate) fn to_flat(&self) -> Flat {
        match self.units() {
            Units::Latin1(units) => Flat::Latin1(units.to_vec()),
            Units::Utf16(units) => Flat::Utf16(units.to_vec()),
        }
    }

    /// The string of code units from another thread.
    pub(crate) fn from_flat(flat: Flat) -> Self {
        match flat {
            Flat::Latin1(units) => Self::of(Units::Latin1(&units)),
            Flat::Utf16(units) => Self::of(Units::Utf16(&units)),
        }
    }

    fn of(units: Units<'_>) -> Self {
        Self::joining(units.len(), std::iter::once(units))
    }

    /// The empty string.
    #[inline]
    pub fn empty() -> Self {
        Self::inline(&[])
    }

    /// The parts of a string whose code units are all at most U+00FF.
    #[inline]
    pub(crate) fn from_latin1(parts: &[&[u8]]) -> Self {
        let length = parts.iter().map(|part| part.len()).sum();
        Self::joining(length, parts.iter().map(|part| Units::Latin1(part)))
    }

    /// The string-concatenation of this and text of only ASCII characters.
    pub(crate) fn concat_ascii(&self, text: &[u8]) -> Self {
        let pieces = [Piece::Text(self), Piece::Units(Units::Latin1(text))];
        Self::of_pieces(&pieces)
    }

    /// The string of one code unit.
    #[inline]
    #[must_use]
    pub fn from_unit(unit: u16) -> Self {
        match u8::try_from(unit) {
            Ok(unit) => Self::inline(&[unit]),
            Err(_) => Self::joining_in_block(1, true, std::iter::once(Units::Utf16(&[unit]))),
        }
    }

    /// A string of the given code units.
    pub fn from_utf16(units: &[u16]) -> Self {
        Self::of(Units::Utf16(units))
    }

    /// Where the string is in memory.
    #[inline]
    pub(crate) fn address(&self) -> usize {
        self.0.addr().get()
    }

    /// Whether both are the same string in memory.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        self.0 == other.0
    }

    /// Whether it is `""`.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The code unit at `index`.
    #[inline]
    pub fn code_unit_at(&self, index: usize) -> Option<u16> {
        match self.units() {
            Units::Latin1(units) => units.get(index).map(|&u| u16::from(u)),
            Units::Utf16(units) => units.get(index).copied(),
        }
    }

    /// The code point that starts at `index` and how many code units it takes. An unpaired
    /// surrogate stands for itself.
    pub fn code_point_at(&self, index: usize) -> Option<(u32, usize)> {
        let first = self.code_unit_at(index)?;
        if (0xD800..0xDC00).contains(&first)
            && let Some(second @ 0xDC00..0xE000) = self.code_unit_at(index + 1)
        {
            let point =
                0x10000 + ((u32::from(first) - 0xD800) << 10) + (u32::from(second) - 0xDC00);
            return Some((point, 2));
        }
        Some((u32::from(first), 1))
    }

    /// Every code unit.
    pub fn to_units(&self) -> Vec<u16> {
        match self.units() {
            Units::Latin1(units) => units.iter().map(|&u| u16::from(u)).collect(),
            Units::Utf16(units) => units.to_vec(),
        }
    }

    /// The substring from `start` to before `end`.
    ///
    /// # Panics
    ///
    /// If the range isn't inside the string.
    #[must_use]
    pub fn substring(&self, start: usize, end: usize) -> Self {
        if start == 0 && end == self.len() {
            return self.clone();
        }
        match (self.units(), end.saturating_sub(start)) {
            (_, 0) if end <= self.len() => Self::empty(),
            (Units::Latin1(units), 1) => Self::from_unit(units[start].into()),
            _ => self.part(start, end),
        }
    }

    /// The string-concatenation of `self` and `other`.
    #[must_use]
    pub fn concat(&self, other: &Self) -> Self {
        if self.is_empty() {
            return other.clone();
        }
        if other.is_empty() {
            return self.clone();
        }
        let pieces = [Piece::Text(self), Piece::Text(other)];
        Self::of_pieces(&pieces)
    }

    /// `StringIndexOf`: where `search` first occurs at or after `from`.
    pub fn index_of(&self, search: &Self, from: usize) -> Option<usize> {
        let (text, search) = (self.units(), search.units());
        let first = match search {
            _ if from + search.len() > text.len() => return None,
            Units::Latin1(units) => units.first().copied().map(u16::from),
            Units::Utf16(units) => units.first().copied(),
        };
        let Some(first) = first else {
            return Some(from);
        };
        if search.len() == 1 {
            return text.position(first, from);
        }
        if let (Units::Latin1(text), Units::Latin1(search)) = (text, search)
            && text.len() - from > MOST_SCANNED
        {
            return memmem::find(&text[from..], search).map(|index| from + index);
        }
        let mut from = from;
        loop {
            let found = text.position(first, from)?;
            if has_at(text, search, found) {
                return Some(found);
            }
            from = found + 1;
        }
    }

    /// Where `search` last occurs at or before `from`.
    pub fn last_index_of(&self, search: &Self, from: usize) -> Option<usize> {
        let last = self.len().checked_sub(search.len())?.min(from);
        let (text, search) = (self.units(), search.units());
        match (text, search) {
            (Units::Latin1(text), Units::Latin1([unit])) => memrchr(*unit, &text[..=last]),
            (Units::Latin1(text), Units::Latin1(search)) if last > MOST_SCANNED => {
                memmem::rfind(&text[..last + search.len()], search)
            }
            _ => (0..=last).rev().find(|at| has_at(text, search, *at)),
        }
    }

    /// Whether `other` occurs at `index`.
    #[inline]
    pub fn has_at(&self, other: &Self, index: usize) -> bool {
        if other.is_inline()
            && let Some(has) = self.has_inline_at(other, index)
        {
            return has;
        }
        self.has_any_at(other, index)
    }

    #[inline(never)]
    fn has_any_at(&self, other: &Self, index: usize) -> bool {
        has_at(self.units(), other.units(), index)
    }

    /// Whether its characters are these, all ASCII ones.
    #[inline]
    pub(crate) fn is_ascii_text(&self, text: &[u8]) -> bool {
        self.is_text(text)
    }

    /// Whether all code units are at most U+00FF.
    pub fn is_one_byte(&self) -> bool {
        !self.units().is_wide()
    }

    /// The string's code units as bytes, for comparing it with ASCII texts. `None` if it isn't
    /// equal to any.
    pub fn case_text(&self) -> Option<&[u8]> {
        match self.units() {
            Units::Latin1(units) => Some(units),
            // One is above U+00FF.
            Units::Utf16(_) => None,
        }
    }

    /// The string's bytes, if every code unit is ASCII.
    pub fn as_ascii(&self) -> Option<&str> {
        let Units::Latin1(units) = self.units() else {
            return None;
        };
        // SAFETY: ASCII is UTF-8, and a string never changes.
        self.is_ascii()
            .then(|| unsafe { std::str::from_utf8_unchecked(units) })
    }

    /// Whether it has no unpaired surrogate.
    pub fn is_well_formed(&self) -> bool {
        match self.units() {
            Units::Latin1(_) => true,
            Units::Utf16(units) => char::decode_utf16(units.iter().copied()).all(|c| c.is_ok()),
        }
    }
}

/// [`JsString::case_text`] of a value, which is `None` if that isn't a String.
#[inline]
pub fn case_text(value: &crate::Value) -> Option<&[u8]> {
    match value {
        crate::Value::String(text) => text.case_text(),
        _ => None,
    }
}

/// A text of one code unit, if that is at most U+00FF.
#[inline]
pub(crate) fn latin1_unit(unit: u16) -> Option<&'static [u8]> {
    UNITS
        .get(usize::from(unit))
        .map(|text| text.0.static_units())
}

/// The strings of one code unit up to U+00FF.
static UNITS: [StaticText; 256] = {
    static BYTES: [u8; 256] = {
        let mut bytes = [0; 256];
        let mut byte = 0;
        while byte < 256 {
            #[expect(clippy::cast_possible_truncation, reason = "it is less than 256")]
            {
                bytes[byte] = byte as u8;
            }
            byte += 1;
        }
        bytes
    };
    let mut units = [const { StaticText::new("") }; 256];
    let mut unit = 0;
    while unit < 256 {
        units[unit] = StaticText::of(BYTES.split_at(unit).1.split_at(1).0);
        unit += 1;
    }
    units
};

impl From<&str> for JsString {
    fn from(text: &str) -> Self {
        if text.is_ascii() {
            Self::from_latin1(&[text.as_bytes()])
        } else {
            Self::from_utf8(text)
        }
    }
}

impl From<String> for JsString {
    fn from(text: String) -> Self {
        Self::from(text.as_str())
    }
}

/// Whether `search` is in `text` at `index`.
#[inline]
fn has_at(text: Units<'_>, search: Units<'_>, index: usize) -> bool {
    let end = index + search.len();
    end <= text.len()
        && match (text, search) {
            (Units::Latin1(text), Units::Latin1(search)) => &text[index..end] == search,
            (Units::Utf16(text), Units::Utf16(search)) => &text[index..end] == search,
            (Units::Utf16(text), Units::Latin1(search)) => text[index..end]
                .iter()
                .zip(search)
                .all(|(&a, &b)| a == u16::from(b)),
            // One of the others is above U+00FF.
            (Units::Latin1(_), Units::Utf16(_)) => false,
        }
}

impl PartialEq for JsString {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        if self.0 == other.0 {
            return true;
        }
        match (self.is_inline(), other.is_inline()) {
            (true, true) => return false,
            (true, false) => return other.is_inline_text(self),
            (false, true) => return self.is_inline_text(other),
            (false, false) => {}
        }
        self.len() == other.len()
            && match (self.units(), other.units()) {
                (Units::Latin1(a), Units::Latin1(b)) => a == b,
                (Units::Utf16(a), Units::Utf16(b)) => a == b,
                // One of either is above U+00FF.
                _ => false,
            }
    }
}

impl PartialEq<str> for JsString {
    fn eq(&self, other: &str) -> bool {
        match self.as_ascii() {
            Some(text) => text == other,
            None => match self.units() {
                Units::Latin1(units) => other
                    .encode_utf16()
                    .eq(units.iter().copied().map(u16::from)),
                Units::Utf16(units) => other.encode_utf16().eq(units.iter().copied()),
            },
        }
    }
}

impl Eq for JsString {}

impl PartialOrd for JsString {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// By code units, as `IsLessThan` does.
impl Ord for JsString {
    fn cmp(&self, other: &Self) -> Ordering {
        if self.is_inline() && other.is_inline() {
            return self.compare_inline(other);
        }
        match (self.units(), other.units()) {
            (Units::Latin1(a), Units::Latin1(b)) => a.cmp(b),
            (Units::Utf16(a), Units::Utf16(b)) => a.cmp(b),
            (Units::Latin1(a), Units::Utf16(b)) => {
                a.iter().copied().map(u16::from).cmp(b.iter().copied())
            }
            (Units::Utf16(a), Units::Latin1(b)) => {
                a.iter().copied().cmp(b.iter().copied().map(u16::from))
            }
        }
    }
}

impl Hash for JsString {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u32(self.content_hash());
    }
}

/// Unpaired surrogates print as U+FFFD.
impl fmt::Display for JsString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(str::from_utf8(&self.to_utf8()).unwrap_or_default())
    }
}

impl fmt::Debug for JsString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.to_string(), f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_ropes_join_and_drop() {
        let mut text = JsString::empty();
        for _ in 0..200_000 {
            text = text.concat(&"0123456789".into());
        }
        let copy = text.concat(&"é\u{1F600}".into());
        assert_eq!(copy.len(), 2_000_003);
        assert_eq!(copy.code_unit_at(2_000_001), Some(0xD83D));
        drop(text);
    }

    #[test]
    fn builders_and_short_strings_keep_every_unit() {
        for length in [0, 21, 22, 23, 40] {
            let text = "a".repeat(length);
            let string = JsString::from(text.as_str());
            assert_eq!((string.len(), string.to_string()), (length, text.clone()));
            let narrow = || {
                let mut builder = StringBuilder::default();
                builder.push(&string);
                builder.push_unit(0xE9);
                builder
            };
            assert_eq!(narrow().finish(), JsString::from(format!("{text}é")));
            let mut builder = narrow();
            builder.push_code_point(0x1F600);
            builder.push(&string);
            assert_eq!(builder.len(), 2 * length + 3);
            assert_eq!(builder.finish(), JsString::from(format!("{text}é😀{text}")));
            assert_eq!(
                string.concat_ascii(b"bc"),
                JsString::from(format!("{text}bc"))
            );
        }
    }

    #[test]
    fn parts_of_wide_strings_are_narrow_where_they_can_be() {
        let wide = JsString::from("a\u{100}").concat(&"b".repeat(200).into());
        let narrow = wide.substring(2, 202);
        assert!(matches!(narrow.units(), Units::Latin1(_)));
        assert_eq!(narrow, JsString::from("b".repeat(200)));
        assert_eq!(
            narrow.content_hash(),
            JsString::from("b".repeat(200)).content_hash()
        );
        let mut builder = StringBuilder::default();
        builder.push(&wide);
        builder.truncate(1);
        assert_eq!(builder.finish(), JsString::from("a"));
        let mut builder = StringBuilder::default();
        builder.push_range(&wide, 2, 9);
        assert_eq!(builder.finish(), JsString::from("bbbbbbb"));
    }

    #[test]
    fn long_parts_keep_what_they_are_part_of() {
        for fill in ["x", "\u{416}"] {
            let mut text = JsString::from(format!("ab{}cd", fill.repeat(300)));
            let part = text.substring(1, 303);
            let inner = part.substring(1, 302);
            let same = JsString::from(fill.repeat(300)).concat(&"c".into());
            assert_eq!(inner, same);
            assert_eq!(inner.content_hash(), same.content_hash());
            text.append(&[Piece::Units(Units::Latin1(b"!"))]);
            drop(text);
            assert_eq!(part.code_unit_at(301), Some(u16::from(b'c')));
            drop(part);
            assert_eq!(inner, same);
        }
    }

    #[test]
    fn searches_find_what_a_simple_one_does() {
        let texts = [
            "",
            "a",
            "abcabcab",
            "xaab",
            "\u{416}abcab\u{416}a",
            "aaaaaaaaaaaaaaaaaaaab",
        ];
        let searches = ["", "a", "ab", "abc", "\u{416}", "\u{416}a", "aab", "b"];
        for (text, search) in texts.iter().flat_map(|a| searches.map(|b| (*a, b))) {
            let (a, b) = (JsString::from(text), JsString::from(search));
            let (units, sought) = (a.to_units(), b.to_units());
            let places: Vec<usize> = (0..=units.len())
                .filter(|at| units[*at..].starts_with(&sought))
                .collect();
            for from in 0..=units.len() {
                let first = places.iter().copied().find(|at| *at >= from);
                let last = places.iter().copied().rfind(|at| *at <= from);
                assert_eq!(
                    a.index_of(&b, from),
                    first,
                    "{search:?} in {text:?} from {from}"
                );
                assert_eq!(
                    a.last_index_of(&b, from),
                    last,
                    "{search:?} in {text:?} to {from}"
                );
            }
        }
    }

    #[test]
    fn literals_are_the_strings_that_programs_make() {
        static TEXT: StaticText = StaticText::new("some text");
        let literal = JsString::literal(&TEXT);
        let made = JsString::from("some text");
        assert_eq!(literal, made);
        assert_eq!(literal.content_hash(), made.content_hash());
        assert_eq!(literal.as_ascii(), Some("some text"));
        for unit in 0..=0x100 {
            let made = JsString::from_utf16(&[unit]);
            let own = JsString::from_unit(unit);
            assert_eq!((&own, own.len()), (&made, 1));
            assert_eq!(own.as_ascii(), made.as_ascii());
            assert_eq!(own.content_hash(), made.content_hash());
        }
        let long = "x".repeat(40).into();
        assert_eq!(
            literal.concat(&long).to_string(),
            format!("some text{long}")
        );
    }

    /// What programs do with strings, in a random order, each compared with a plain list of code
    /// units. Many of these strings share memory.
    #[test]
    fn strings_made_of_others_keep_every_unit() {
        let mut state = 0x2545_F491_4F6C_DD1D_u64;
        let mut random = |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state >> 33).expect("31 bits") % below
        };
        let mut all: Vec<(JsString, Vec<u16>)> = vec![(JsString::empty(), Vec::new())];
        for step in 0..60_000 {
            let (text, units) = all[random(all.len())].clone();
            let (other, more) = all[random(all.len())].clone();
            let short = &[0x61, 0xE9, 0x416][..=random(20) / 9];
            let (length, start) = (text.len(), random(text.len() + 1));
            let made = match random(8) {
                0 | 1 if length + other.len() < 20_000 => {
                    (text.concat(&other), [units, more].concat())
                }
                2 => {
                    let end = start + random(length - start + 1);
                    (text.substring(start, end), units[start..end].to_vec())
                }
                3 if length + 2 * other.len() < 20_000 => {
                    let pieces = [
                        Piece::Units(Units::Utf16(short)),
                        Piece::Text(&other),
                        Piece::Units(Units::Latin1(b"<")),
                        Piece::Text(&text),
                        Piece::Text(&other),
                    ];
                    let all = [short, &more, &[0x3C], &units, &more].concat();
                    (JsString::of_pieces(&pieces), all)
                }
                4 => {
                    let index = random(all.len());
                    all.swap_remove(index);
                    if all.is_empty() {
                        all.push((JsString::empty(), Vec::new()));
                    }
                    continue;
                }
                // As `+=` does, often many times, to a string that others can have too.
                _ if length < 20_000 => {
                    let index = random(all.len());
                    drop(text);
                    let (text, units) = &mut all[index];
                    let way = random(6);
                    for _ in 0..random(30) {
                        let pieces = [Piece::Units(Units::Utf16(short)), Piece::Text(&other)];
                        let count = 1 + random(1 + usize::from(other.len() < 100));
                        let pieces = &pieces[..count];
                        let added = [short, if count > 1 { &more } else { &[] }].concat();
                        match way {
                            0 => {
                                text.surround(pieces, &[]);
                                units.splice(..0, added);
                            }
                            1 => {
                                if !text.surround_short(&[pieces[0]], &[pieces[count - 1]]) {
                                    text.surround(&pieces[..1], &pieces[count - 1..]);
                                }
                                units.splice(..0, short.iter().copied());
                                units.extend(if count > 1 { &more[..] } else { short });
                            }
                            _ => {
                                text.append(pieces);
                                units.extend(added);
                            }
                        }
                    }
                    continue;
                }
                _ => continue,
            };
            all.push(made);
            if step % 16 == 0 {
                let (text, units) = &all[random(all.len())];
                assert_eq!(text.to_units(), *units);
                let anew = JsString::from_utf16(units);
                assert_eq!(text.content_hash(), anew.content_hash());
                assert_eq!(*text, anew);
                assert_eq!(text.is_ascii(), units.iter().all(|unit| *unit < 0x80));
            }
            if all.len() > 60 {
                all.drain(..30);
            }
        }
        for (text, units) in &all {
            assert_eq!(text.to_units(), *units);
        }
    }

    #[test]
    fn adding_to_the_start_of_a_string_copies_it_rarely() {
        let piece = JsString::from("0123456789");
        let mut kept = Vec::new();
        let mut text = JsString::from("x".repeat(600));
        for step in 0..2000 {
            text.surround(&[Piece::Text(&piece)], &[]);
            if step % 2 == 0 {
                kept.push(text.clone());
            }
        }
        let ends = kept.iter().map(|text| match text.units() {
            Units::Latin1(units) => units.as_ptr_range().end,
            Units::Utf16(_) => unreachable!("they are narrow"),
        });
        let mut ends: Vec<_> = ends.collect();
        ends.dedup();
        assert!(ends.len() < 20, "{}", ends.len());
        for (index, text) in kept.iter().enumerate() {
            assert_eq!(text.len(), 610 + 20 * index);
            assert_eq!(text.code_unit_at(10 + 20 * index), Some(u16::from(b'x')));
        }
    }

    #[test]
    fn adding_to_a_string_copies_it_rarely() {
        let piece = JsString::from("0123456789");
        let mut kept = Vec::new();
        let mut text = JsString::from("x".repeat(600));
        for _ in 0..1000 {
            text = text.concat(&piece);
            kept.push(text.clone());
        }
        let starts = kept.iter().map(|text| match text.units() {
            Units::Latin1(units) => units.as_ptr(),
            Units::Utf16(_) => unreachable!("they are narrow"),
        });
        let mut starts: Vec<_> = starts.collect();
        starts.dedup();
        assert!(starts.len() < 10, "{}", starts.len());
        for (index, text) in kept.iter().enumerate() {
            assert_eq!(text.len(), 610 + 10 * index);
            assert_eq!(text.code_unit_at(text.len() - 1), Some(u16::from(b'9')));
        }
    }

    #[test]
    fn short_strings_take_little_memory() {
        assert_eq!(size_of::<Header>(), 24);
        assert_eq!(size_of::<Option<JsString>>(), 8);
    }
}
