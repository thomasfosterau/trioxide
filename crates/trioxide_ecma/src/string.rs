//! The String type: immutable sequences of UTF-16 code units.

use std::{
    cell::{Cell, OnceCell, RefCell},
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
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
}

/// A string's code units.
#[derive(Debug)]
enum Flat {
    /// All at most U+00FF.
    Latin1(Box<[u8]>),
    Utf16(Box<[u16]>),
}

/// Shorter results are copied at once.
const MIN_ROPE: usize = 32;

impl JsString {
    fn new(flat: Flat) -> Self {
        let length = match &flat {
            Flat::Latin1(units) => units.len(),
            Flat::Utf16(units) => units.len(),
        };
        Self(Rc::new(Inner {
            length,
            flat: OnceCell::from(flat),
            rope: RefCell::new(None),
            hash: Cell::new(0),
        }))
    }

    /// The empty string.
    pub fn empty() -> Self {
        Self::new(Flat::Latin1(Box::default()))
    }

    /// A string of the given code units.
    pub fn from_utf16(units: &[u16]) -> Self {
        let latin1: Option<Box<[u8]>> = units.iter().map(|&u| u8::try_from(u).ok()).collect();
        Self::new(latin1.map_or_else(|| Flat::Utf16(units.into()), Flat::Latin1))
    }

    /// A string of one code unit.
    pub fn from_unit(unit: u16) -> Self {
        Self::from_utf16(&[unit])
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
                match flat {
                    Flat::Latin1(units) if wide => {
                        utf16.extend(units.iter().map(|&u| u16::from(u)));
                    }
                    Flat::Latin1(units) => latin1.extend_from_slice(units),
                    Flat::Utf16(units) => {
                        if !wide {
                            wide = true;
                            utf16 = latin1.iter().map(|&u| u16::from(u)).collect();
                        }
                        utf16.extend_from_slice(units);
                    }
                }
            }
            if wide {
                Flat::Utf16(utf16.into())
            } else {
                Flat::Latin1(latin1.into())
            }
        })
    }

    /// The code unit at `index`.
    pub fn code_unit_at(&self, index: usize) -> Option<u16> {
        match self.flat() {
            Flat::Latin1(units) => units.get(index).map(|&u| u16::from(u)),
            Flat::Utf16(units) => units.get(index).copied(),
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
        match self.flat() {
            Flat::Latin1(units) => units.iter().map(|&u| u16::from(u)).collect(),
            Flat::Utf16(units) => units.to_vec(),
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
        match self.flat() {
            Flat::Latin1(units) => Self::new(Flat::Latin1(units[start..end].into())),
            Flat::Utf16(units) => Self::from_utf16(&units[start..end]),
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
            return match (self.flat(), other.flat()) {
                (Flat::Latin1(a), Flat::Latin1(b)) => {
                    Self::new(Flat::Latin1([&**a, &**b].concat().into()))
                }
                _ => Self::from_utf16(&[self.to_units(), other.to_units()].concat()),
            };
        }
        Self(Rc::new(Inner {
            length,
            flat: OnceCell::new(),
            rope: RefCell::new(Some((self.clone(), other.clone()))),
            hash: Cell::new(0),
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
        match (self.flat(), search.flat()) {
            (Flat::Latin1(a), Flat::Latin1(b)) => find(a, b, from),
            (Flat::Utf16(a), Flat::Utf16(b)) => find(a, b, from),
            (Flat::Latin1(_), Flat::Utf16(_)) => None,
            (Flat::Utf16(a), Flat::Latin1(_)) => find(a, &search.to_units(), from),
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
        index + other.len() <= self.len()
            && (0..other.len()).all(|i| self.code_unit_at(index + i) == other.code_unit_at(i))
    }

    /// The string's bytes, if every code unit is ASCII.
    pub fn as_ascii(&self) -> Option<&str> {
        match self.flat() {
            Flat::Latin1(units) if units.is_ascii() => std::str::from_utf8(units).ok(),
            _ => None,
        }
    }

    /// Whether it has no unpaired surrogate.
    pub fn is_well_formed(&self) -> bool {
        match self.flat() {
            Flat::Latin1(_) => true,
            Flat::Utf16(units) => char::decode_utf16(units.iter().copied()).all(|c| c.is_ok()),
        }
    }

    fn content_hash(&self) -> u32 {
        let cached = self.0.hash.get();
        if cached != 0 {
            return cached;
        }
        let mix = |hash: u32, unit: u16| (hash ^ u32::from(unit)).wrapping_mul(0x0100_0193);
        let hash = match self.flat() {
            Flat::Latin1(units) => units
                .iter()
                .fold(0x811C_9DC5, |hash, &unit| mix(hash, u16::from(unit))),
            Flat::Utf16(units) => units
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
    fn drop(&mut self) {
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
            Self::new(Flat::Latin1(text.as_bytes().into()))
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

impl PartialEq for JsString {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
            || self.len() == other.len()
                && match (self.flat(), other.flat()) {
                    (Flat::Latin1(a), Flat::Latin1(b)) => a == b,
                    (Flat::Utf16(a), Flat::Utf16(b)) => a == b,
                    // Constructors use Latin-1 whenever they can, but joining keeps UTF-16.
                    (Flat::Latin1(a), Flat::Utf16(b)) | (Flat::Utf16(b), Flat::Latin1(a)) => {
                        a.iter().zip(b).all(|(&a, &b)| u16::from(a) == b)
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
        match (self.flat(), other.flat()) {
            (Flat::Latin1(a), Flat::Latin1(b)) => a.cmp(b),
            (Flat::Utf16(a), Flat::Utf16(b)) => a.cmp(b),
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
pub struct StringBuilder(Vec<u16>);

impl StringBuilder {
    /// Appends a string.
    pub fn push(&mut self, text: &JsString) {
        match text.flat() {
            Flat::Latin1(units) => self.0.extend(units.iter().map(|&u| u16::from(u))),
            Flat::Utf16(units) => self.0.extend_from_slice(units),
        }
    }

    /// Appends text.
    pub fn push_str(&mut self, text: &str) {
        self.0.extend(text.encode_utf16());
    }

    /// Appends one code unit.
    pub fn push_unit(&mut self, unit: u16) {
        self.0.push(unit);
    }

    /// Appends a code point.
    pub fn push_code_point(&mut self, point: u32) {
        match char::from_u32(point) {
            Some(c) => self.0.extend_from_slice(c.encode_utf16(&mut [0; 2])),
            None => self.0.push(u16::try_from(point).unwrap_or(0xFFFD)),
        }
    }

    /// How many code units there are so far.
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// Drops everything after the first `length` code units.
    pub(crate) fn truncate(&mut self, length: usize) {
        self.0.truncate(length);
    }

    /// The string.
    pub fn finish(&self) -> JsString {
        JsString::from_utf16(&self.0)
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
    fn equal_strings_hash_alike_in_both_forms() {
        let wide = JsString::from("a\u{100}").concat(&"b".repeat(40).into());
        let narrow = JsString(Rc::clone(&wide.0)).substring(2, 42);
        let copy = JsString::new(Flat::Utf16(narrow.to_units().into()));
        assert_eq!(narrow, copy);
        assert_eq!(narrow.content_hash(), copy.content_hash());
    }
}
