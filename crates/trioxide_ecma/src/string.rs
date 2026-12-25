//! The String type: immutable sequences of UTF-16 code units.

use std::{
    cell::{Cell, OnceCell, RefCell},
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    mem,
    rc::Rc,
};

/// A JavaScript string.
///
/// Strings without code units above U+00FF take one byte per unit. Concatenating long strings
/// keeps both halves and joins them when the contents are first needed, so building a string
/// with `+=` takes linear time.
#[derive(Clone)]
pub struct JsString(Rc<Inner>);

struct Inner {
    length: usize,
    flat: OnceCell<Flat>,
    /// The halves of a string that hasn't been joined yet.
    rope: RefCell<Option<(JsString, JsString)>>,
    hash: Cell<u32>,
    /// Whether every code unit is ASCII, once something asked.
    is_ascii: Cell<Option<bool>>,
}

/// Where a string keeps its code units. Unlike the string, other threads can have it.
#[derive(Debug, Clone)]
pub(crate) enum Flat {
    /// So many, all at most U+00FF, that need no allocation of their own.
    Short(u8, [u8; MOST_SHORT]),
    /// All at most U+00FF.
    Latin1(Vec<u8>),
    Utf16(Vec<u16>),
}

/// As many as don't make [`Flat`] larger.
const MOST_SHORT: usize = 30;

/// A string's code units.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Units<'s> {
    /// All at most U+00FF.
    Latin1(&'s [u8]),
    Utf16(&'s [u16]),
}

impl Units<'_> {
    pub(crate) fn len(self) -> usize {
        match self {
            Self::Latin1(units) => units.len(),
            Self::Utf16(units) => units.len(),
        }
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

impl Flat {
    #[inline]
    fn units(&self) -> Units<'_> {
        match self {
            Self::Short(length, units) => Units::Latin1(&units[..usize::from(*length)]),
            Self::Latin1(units) => Units::Latin1(units),
            Self::Utf16(units) => Units::Utf16(units),
        }
    }
}

/// Shorter results are copied at once.
const MIN_ROPE: usize = 32;

impl JsString {
    fn new(flat: Flat) -> Self {
        let length = match flat.units() {
            Units::Latin1(units) => units.len(),
            Units::Utf16(units) => units.len(),
        };
        Self(Rc::new(Inner {
            length,
            flat: OnceCell::from(flat),
            rope: RefCell::new(None),
            hash: Cell::new(0),
            is_ascii: Cell::new(None),
        }))
    }

    /// A copy of the code units, for another thread.
    pub(crate) fn to_flat(&self) -> Flat {
        self.flat().clone()
    }

    /// The string of code units from another thread.
    pub(crate) fn from_flat(flat: Flat) -> Self {
        Self::new(flat)
    }

    /// The empty string.
    pub fn empty() -> Self {
        Self::from_latin1(&[&[]])
    }

    /// The parts of a string whose code units are all at most U+00FF.
    pub(crate) fn from_latin1(parts: &[&[u8]]) -> Self {
        let length = parts.iter().map(|part| part.len()).sum();
        let mut short = [0; MOST_SHORT];
        let Some(mut rest) = short.get_mut(..length) else {
            return Self::new(Flat::Latin1(parts.concat()));
        };
        for part in parts {
            let place;
            (place, rest) = rest.split_at_mut(part.len());
            place.copy_from_slice(part);
        }
        #[expect(clippy::cast_possible_truncation, reason = "it is short")]
        Self::new(Flat::Short(length as u8, short))
    }

    /// The string of code units that are all at most U+00FF, which are too many for a short one.
    pub(crate) fn from_long_latin1(units: Vec<u8>) -> Self {
        Self::new(Flat::Latin1(units))
    }

    /// The string-concatenation of parts with this many code units together, if it needs no
    /// allocation for those.
    #[inline]
    pub(crate) fn short<'u>(length: usize, parts: impl Iterator<Item = Units<'u>>) -> Option<Self> {
        let mut short = [0; MOST_SHORT];
        let mut rest = short.get_mut(..length)?;
        for part in parts {
            let Units::Latin1(units) = part else {
                return None;
            };
            let place;
            (place, rest) = rest.split_at_mut_checked(units.len())?;
            place.copy_from_slice(units);
        }
        #[expect(clippy::cast_possible_truncation, reason = "it is short")]
        Some(Self::new(Flat::Short(length as u8, short)))
    }

    /// Adds parts with this many code units together to this string in place, if nothing else has
    /// it. Returns whether it did.
    pub(crate) fn extend<'u>(
        &mut self,
        added: usize,
        parts: impl Iterator<Item = Units<'u>> + Clone,
    ) -> bool {
        let Some(inner) = Rc::get_mut(&mut self.0) else {
            return false;
        };
        let Some(flat) = inner.flat.get_mut() else {
            return false;
        };
        let length = inner.length + added;
        let is_wide = |part| matches!(part, Units::Utf16(_));
        if !matches!(flat, Flat::Utf16(_)) && parts.clone().any(is_wide) {
            return false;
        }
        if let Flat::Short(own, units) = flat
            && length > MOST_SHORT
        {
            // Something that grows once will likely do so again.
            let mut all = Vec::with_capacity(length.max(2 * MOST_SHORT));
            all.extend_from_slice(&units[..usize::from(*own)]);
            *flat = Flat::Latin1(all);
        }
        for part in parts {
            match (&mut *flat, part) {
                (Flat::Short(own, units), Units::Latin1(part)) => {
                    let start = usize::from(*own);
                    units[start..start + part.len()].copy_from_slice(part);
                    #[expect(clippy::cast_possible_truncation, reason = "it is short")]
                    {
                        *own += part.len() as u8;
                    }
                }
                (Flat::Latin1(units), Units::Latin1(part)) => units.extend_from_slice(part),
                (Flat::Utf16(units), Units::Latin1(part)) => {
                    units.extend(part.iter().map(|&unit| u16::from(unit)));
                }
                (Flat::Utf16(units), Units::Utf16(part)) => units.extend_from_slice(part),
                (_, Units::Utf16(_)) => unreachable!("this looked for them"),
            }
        }
        inner.length = length;
        inner.hash.set(0);
        inner.is_ascii.set(None);
        true
    }

    /// The string-concatenation of this and text of only ASCII characters.
    pub(crate) fn concat_ascii(&self, text: &[u8]) -> Self {
        match self.units() {
            Units::Latin1(units) if units.len() + text.len() < MIN_ROPE => {
                Self::from_latin1(&[units, text])
            }
            _ => self.concat(&Self::from_latin1(&[text])),
        }
    }

    #[inline]
    pub(crate) fn units(&self) -> Units<'_> {
        self.flat().units()
    }

    /// The string of one code unit. Those up to U+00FF are only made once.
    pub fn from_unit(unit: u16) -> Self {
        thread_local!(static ALL: [OnceCell<JsString>; 256] = const { [const { OnceCell::new() }; 256] });
        let Ok(byte) = u8::try_from(unit) else {
            return Self::from_utf16(&[unit]);
        };
        ALL.with(|all| {
            let text = all[usize::from(byte)].get_or_init(|| Self::from_latin1(&[&[byte]]));
            text.clone()
        })
    }

    /// A string of the given code units.
    pub fn from_utf16(units: &[u16]) -> Self {
        let latin1: Option<Vec<u8>> = units.iter().map(|&u| u8::try_from(u).ok()).collect();
        match latin1 {
            Some(latin1) => Self::from_latin1(&[&latin1]),
            None => Self::new(Flat::Utf16(units.into())),
        }
    }

    /// Whether both are the same string in memory.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// The number of code units.
    pub fn len(&self) -> usize {
        self.0.length
    }

    /// Whether it is `""`.
    pub fn is_empty(&self) -> bool {
        self.0.length == 0
    }

    fn flat(&self) -> &Flat {
        self.0.flat.get_or_init(|| {
            let mut latin1 = Vec::new();
            let mut utf16: Vec<u16> = Vec::new();
            let mut wide = false;
            let mut pending: Vec<Self> = Vec::new();
            if let Some((left, right)) = self.0.rope.borrow_mut().take() {
                pending.push(right);
                pending.push(left);
            }
            while let Some(part) = pending.pop() {
                let Some(flat) = part.0.flat.get() else {
                    let halves = part.0.rope.borrow().clone();
                    if let Some((left, right)) = halves {
                        pending.push(right);
                        pending.push(left);
                    }
                    continue;
                };
                match flat.units() {
                    Units::Latin1(units) if wide => {
                        utf16.extend(units.iter().map(|&u| u16::from(u)));
                    }
                    Units::Latin1(units) => latin1.extend_from_slice(units),
                    Units::Utf16(units) => {
                        if !wide {
                            wide = true;
                            utf16 = latin1.iter().map(|&u| u16::from(u)).collect();
                        }
                        utf16.extend_from_slice(units);
                    }
                }
            }
            if wide {
                Flat::Utf16(utf16)
            } else {
                Flat::Latin1(latin1)
            }
        })
    }

    /// The code unit at `index`.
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
        match self.units() {
            Units::Latin1(units) => Self::from_latin1(&[&units[start..end]]),
            Units::Utf16(units) => Self::from_utf16(&units[start..end]),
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
        let length = self.len() + other.len();
        if length < MIN_ROPE {
            return match (self.units(), other.units()) {
                (Units::Latin1(a), Units::Latin1(b)) => Self::from_latin1(&[a, b]),
                _ => Self::from_utf16(&[self.to_units(), other.to_units()].concat()),
            };
        }
        Self(Rc::new(Inner {
            length,
            flat: OnceCell::new(),
            rope: RefCell::new(Some((self.clone(), other.clone()))),
            hash: Cell::new(0),
            is_ascii: Cell::new(None),
        }))
    }

    /// `StringIndexOf`: where `search` first occurs at or after `from`.
    pub fn index_of(&self, search: &Self, from: usize) -> Option<usize> {
        fn find<T: PartialEq>(text: &[T], search: &[T], from: usize) -> Option<usize> {
            let first = search.first()?;
            let last = text.len().checked_sub(search.len())?;
            (from..=last).find(|&i| text[i] == *first && text[i..].starts_with(search))
        }
        if search.is_empty() {
            return (from <= self.len()).then_some(from);
        }
        match (self.units(), search.units()) {
            (Units::Latin1(a), Units::Latin1(b)) => find(a, b, from),
            (Units::Utf16(a), Units::Utf16(b)) => find(a, b, from),
            (Units::Latin1(_), Units::Utf16(_)) => None,
            (Units::Utf16(a), Units::Latin1(_)) => find(a, &search.to_units(), from),
        }
    }

    /// Where `search` last occurs at or before `from`.
    pub fn last_index_of(&self, search: &Self, from: usize) -> Option<usize> {
        let last = self.len().checked_sub(search.len())?;
        let (text, search) = (self.to_units(), search.to_units());
        (0..=from.min(last))
            .rev()
            .find(|&i| text[i..].starts_with(&search))
    }

    /// Whether `other` occurs at `index`.
    pub fn has_at(&self, other: &Self, index: usize) -> bool {
        let end = index + other.len();
        end <= self.len()
            && match (self.units(), other.units()) {
                (Units::Latin1(a), Units::Latin1(b)) => &a[index..end] == b,
                (Units::Utf16(a), Units::Utf16(b)) => &a[index..end] == b,
                (Units::Utf16(a), Units::Latin1(b)) => is_widened(b, &a[index..end]),
                (Units::Latin1(a), Units::Utf16(b)) => is_widened(&a[index..end], b),
            }
    }

    /// Whether its characters are these, all ASCII ones.
    #[inline]
    pub(crate) fn is_ascii_text(&self, text: &[u8]) -> bool {
        self.len() == text.len()
            && match self.units() {
                Units::Latin1(units) => units == text,
                Units::Utf16(units) => is_widened(text, units),
            }
    }

    /// The string's bytes, if every code unit is ASCII.
    pub fn as_ascii(&self) -> Option<&str> {
        let Units::Latin1(units) = self.units() else {
            return None;
        };
        let is_ascii = self.0.is_ascii.get().unwrap_or_else(|| {
            let is_ascii = units.is_ascii();
            self.0.is_ascii.set(Some(is_ascii));
            is_ascii
        });
        // SAFETY: ASCII is UTF-8, and a string never changes.
        is_ascii.then(|| unsafe { std::str::from_utf8_unchecked(units) })
    }

    /// Whether it has no unpaired surrogate.
    pub fn is_well_formed(&self) -> bool {
        match self.units() {
            Units::Latin1(_) => true,
            Units::Utf16(units) => char::decode_utf16(units.iter().copied()).all(|c| c.is_ok()),
        }
    }

    pub(crate) fn content_hash(&self) -> u32 {
        let cached = self.0.hash.get();
        if cached != 0 {
            return cached;
        }
        let mix = |hash: u32, unit: u16| (hash ^ u32::from(unit)).wrapping_mul(0x0100_0193);
        let hash = match self.units() {
            Units::Latin1(units) => units
                .iter()
                .fold(0x811C_9DC5, |hash, &unit| mix(hash, u16::from(unit))),
            Units::Utf16(units) => units
                .iter()
                .fold(0x811C_9DC5, |hash, &unit| mix(hash, unit)),
        }
        .max(1);
        self.0.hash.set(hash);
        hash
    }
}

/// Ropes can be deeper than the stack: drops them without recursing.
impl Drop for Inner {
    #[inline]
    fn drop(&mut self) {
        if self.rope.get_mut().is_some() {
            self.drop_halves();
        }
    }
}

impl Inner {
    #[cold]
    fn drop_halves(&mut self) {
        let mut pending: Vec<JsString> = Vec::new();
        if let Some((left, right)) = self.rope.get_mut().take() {
            pending.push(left);
            pending.push(right);
        }
        while let Some(part) = pending.pop() {
            if let Some(mut inner) = Rc::into_inner(part.0)
                && let Some((left, right)) = inner.rope.get_mut().take()
            {
                pending.push(left);
                pending.push(right);
            }
        }
    }
}

impl From<&str> for JsString {
    fn from(text: &str) -> Self {
        if text.is_ascii() {
            Self::from_latin1(&[text.as_bytes()])
        } else {
            Self::from_utf16(&text.encode_utf16().collect::<Vec<_>>())
        }
    }
}

impl From<String> for JsString {
    fn from(text: String) -> Self {
        Self::from(text.as_str())
    }
}

/// Whether as many code units are the same.
fn is_widened(narrow: &[u8], wide: &[u16]) -> bool {
    narrow.iter().zip(wide).all(|(&a, &b)| u16::from(a) == b)
}

impl PartialEq for JsString {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
            || self.len() == other.len()
                && match (self.units(), other.units()) {
                    (Units::Latin1(a), Units::Latin1(b)) => a == b,
                    (Units::Utf16(a), Units::Utf16(b)) => a == b,
                    // Constructors use Latin-1 whenever they can, but joining keeps UTF-16.
                    (Units::Latin1(a), Units::Utf16(b)) | (Units::Utf16(b), Units::Latin1(a)) => {
                        is_widened(a, b)
                    }
                }
    }
}

impl PartialEq<str> for JsString {
    fn eq(&self, other: &str) -> bool {
        match self.as_ascii() {
            Some(text) => text == other,
            None => other.encode_utf16().eq(self.to_units()),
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
        match (self.units(), other.units()) {
            (Units::Latin1(a), Units::Latin1(b)) => a.cmp(b),
            (Units::Utf16(a), Units::Utf16(b)) => a.cmp(b),
            _ => self.to_units().cmp(&other.to_units()),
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
        match self.as_ascii() {
            Some(text) => f.pad(text),
            None => f.pad(&String::from_utf16_lossy(&self.to_units())),
        }
    }
}

impl fmt::Debug for JsString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.to_string(), f)
    }
}

/// Collects code units into a string.
#[derive(Debug, Default)]
pub struct StringBuilder {
    /// The code units, while all are at most U+00FF.
    latin1: Vec<u8>,
    /// All of them once one isn't.
    utf16: Option<Vec<u16>>,
}

impl StringBuilder {
    /// One that is expected to have this many code units.
    pub(crate) fn with_capacity(length: usize) -> Self {
        Self {
            latin1: Vec::with_capacity(length),
            utf16: None,
        }
    }

    /// Appends a string.
    pub fn push(&mut self, text: &JsString) {
        self.push_units(text.units());
    }

    /// Appends code units.
    #[inline]
    pub(crate) fn push_units(&mut self, units: Units<'_>) {
        match (units, &mut self.utf16) {
            (Units::Latin1(units), None) => self.latin1.extend_from_slice(units),
            (Units::Latin1(units), Some(utf16)) => {
                utf16.extend(units.iter().map(|&unit| u16::from(unit)));
            }
            (Units::Utf16(units), _) => self.wide().extend_from_slice(units),
        }
    }

    /// Appends the part of a string from `start` to before `end`.
    pub(crate) fn push_range(&mut self, text: &JsString, start: usize, end: usize) {
        match (text.units(), &mut self.utf16) {
            (Units::Latin1(units), None) => self.latin1.extend_from_slice(&units[start..end]),
            (Units::Latin1(units), Some(utf16)) => {
                utf16.extend(units[start..end].iter().map(|&unit| u16::from(unit)));
            }
            (Units::Utf16(units), _) => units[start..end]
                .iter()
                .for_each(|&unit| self.push_unit(unit)),
        }
    }

    /// Appends text.
    pub fn push_str(&mut self, text: &str) {
        if self.utf16.is_none() && text.is_ascii() {
            self.latin1.extend_from_slice(text.as_bytes());
        } else {
            for unit in text.encode_utf16() {
                self.push_unit(unit);
            }
        }
    }

    /// Appends one code unit.
    pub fn push_unit(&mut self, unit: u16) {
        match (u8::try_from(unit), &self.utf16) {
            (Ok(unit), None) => self.latin1.push(unit),
            _ => self.wide().push(unit),
        }
    }

    /// Appends a code point.
    pub fn push_code_point(&mut self, point: u32) {
        match char::from_u32(point) {
            Some(c) => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    self.push_unit(*unit);
                }
            }
            None => self.push_unit(u16::try_from(point).unwrap_or(0xFFFD)),
        }
    }

    /// All code units, of which one can be above U+00FF.
    fn wide(&mut self) -> &mut Vec<u16> {
        let latin1 = &mut self.latin1;
        self.utf16
            .get_or_insert_with(|| mem::take(latin1).into_iter().map(u16::from).collect())
    }

    /// How many code units there are so far.
    pub(crate) fn len(&self) -> usize {
        self.utf16.as_ref().map_or(self.latin1.len(), Vec::len)
    }

    /// Drops everything after the first `length` code units.
    pub(crate) fn truncate(&mut self, length: usize) {
        match &mut self.utf16 {
            Some(utf16) => utf16.truncate(length),
            None => self.latin1.truncate(length),
        }
    }

    /// The string.
    pub fn finish(self) -> JsString {
        match self.utf16 {
            Some(utf16) => JsString::from_utf16(&utf16),
            None if self.latin1.len() <= MOST_SHORT => JsString::from_latin1(&[&self.latin1]),
            None => JsString::new(Flat::Latin1(self.latin1)),
        }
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
    fn equal_strings_hash_alike_in_both_forms() {
        let wide = JsString::from("a\u{100}").concat(&"b".repeat(40).into());
        let narrow = JsString(Rc::clone(&wide.0)).substring(2, 42);
        let copy = JsString::new(Flat::Utf16(narrow.to_units()));
        assert_eq!(narrow, copy);
        assert_eq!(narrow.content_hash(), copy.content_hash());
    }
}
