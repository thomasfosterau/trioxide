//! The String type: immutable sequences of UTF-16 code units.

use std::{
    borrow::Cow,
    cell::{Cell, UnsafeCell},
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    marker::PhantomData,
    mem::{self, ManuallyDrop},
    ptr::{self, NonNull},
    rc::Rc,
};

/// A JavaScript string.
///
/// Strings without code units above U+00FF take one byte per unit. Concatenating long strings
/// keeps both halves and joins them when the contents are first needed, so building a string
/// with `+=` takes linear time.
///
/// It is a pointer from [`Rc::into_raw`], or one to a [`StaticText`] with its lowest bit set.
/// Copying and dropping the latter does nothing.
pub struct JsString(NonNull<()>, PhantomData<Rc<Inner>>);

/// A text that is part of the program.
#[derive(Debug)]
#[repr(align(8))]
pub struct StaticText {
    /// All at most U+00FF.
    units: &'static [u8],
    hash: u32,
    is_ascii: bool,
}

impl StaticText {
    /// One for text that is ASCII.
    #[must_use]
    pub const fn new(text: &'static str) -> Self {
        Self::of(text.as_bytes())
    }

    /// Whether it is this text, which is ASCII or something that it can't be.
    pub(crate) const fn is(&self, text: &str) -> bool {
        let text = text.as_bytes();
        let mut index = 0;
        while index < text.len() && index < self.units.len() && self.units[index] == text[index] {
            index += 1;
        }
        index == text.len() && index == self.units.len()
    }

    const fn of(units: &'static [u8]) -> Self {
        let mut hash = FIRST_HASH;
        let mut index = 0;
        while index < units.len() {
            hash = mix(hash, units[index] as u16);
            index += 1;
        }
        Self {
            units,
            hash: known_hash(hash),
            is_ascii: units.is_ascii(),
        }
    }
}

const FIRST_HASH: u32 = 0x811C_9DC5;

const fn mix(hash: u32, unit: u16) -> u32 {
    (hash ^ unit as u32).wrapping_mul(0x0100_0193)
}

/// 0 stands for a hash that nothing asked for yet.
const fn known_hash(hash: u32) -> u32 {
    if hash == 0 { 1 } else { hash }
}

/// What a string points to.
enum Target<'s> {
    Literal(&'static StaticText),
    Counted(&'s Inner),
}

struct Inner {
    length: usize,
    /// Nothing keeps a reference to halves in it, and what is flat stays as it is while there is
    /// more than one reference to the string.
    contents: UnsafeCell<Contents>,
    hash: Cell<u32>,
    /// Whether every code unit is ASCII, once something asked.
    is_ascii: Cell<Option<bool>>,
}

enum Contents {
    Flat(Flat),
    /// The halves of a string that hasn't been joined yet.
    Halves(JsString, JsString),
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
pub enum Units<'s> {
    /// All at most U+00FF.
    Latin1(&'s [u8]),
    /// Any others.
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
        Self::counted(Inner {
            length: flat.units().len(),
            contents: UnsafeCell::new(Contents::Flat(flat)),
            hash: Cell::new(0),
            is_ascii: Cell::new(None),
        })
    }

    #[inline]
    fn counted(inner: Inner) -> Self {
        let inner = Rc::into_raw(Rc::new(inner)).cast_mut().cast();
        // SAFETY: `Rc` never gives a null pointer.
        Self(unsafe { NonNull::new_unchecked(inner) }, PhantomData)
    }

    /// The string of a text that is part of the program.
    #[inline]
    #[must_use]
    pub fn literal(literal: &'static StaticText) -> Self {
        // Both kinds are aligned to more than one byte, so the lowest bit is free.
        let literal = NonNull::from(literal).cast::<()>();
        Self(literal.map_addr(|address| address | 1), PhantomData)
    }

    #[inline]
    fn is_literal(&self) -> bool {
        self.0.addr().get() & 1 != 0
    }

    #[inline]
    fn target(&self) -> Target<'_> {
        let pointer = self.0.as_ptr();
        if self.is_literal() {
            let literal = pointer.map_addr(|address| address & !1);
            // SAFETY: only `literal` sets the bit, of a reference to one.
            Target::Literal(unsafe { &*literal.cast::<StaticText>() })
        } else {
            // SAFETY: it is from `Rc::into_raw`, and this holds one of its counts.
            Target::Counted(unsafe { &*pointer.cast::<Inner>() })
        }
    }

    /// What it points to, if nothing else does and it isn't a literal.
    #[inline]
    fn only(&mut self) -> Option<&mut Inner> {
        if self.is_literal() {
            return None;
        }
        // SAFETY: it is from `Rc::into_raw`. The count that it stands for stays with `self`.
        let mut inner = ManuallyDrop::new(unsafe { Rc::from_raw(self.0.as_ptr().cast::<Inner>()) });
        let inner = ptr::from_mut(Rc::get_mut(&mut inner)?);
        // SAFETY: `self` is borrowed for as long, and has the only count.
        Some(unsafe { &mut *inner })
    }

    /// What it points to, if nothing else does and it isn't a literal.
    fn into_only(self) -> Option<Inner> {
        let this = ManuallyDrop::new(self);
        if this.is_literal() {
            return None;
        }
        // SAFETY: it is from `Rc::into_raw`, and dropping `self` won't give back its count.
        Rc::into_inner(unsafe { Rc::from_raw(this.0.as_ptr().cast::<Inner>()) })
    }

    /// Its code units, if it isn't one that hasn't been joined yet.
    fn joined(&self) -> Option<Units<'_>> {
        match self.target() {
            Target::Literal(literal) => Some(Units::Latin1(literal.units)),
            Target::Counted(inner) => match inner.contents() {
                Contents::Flat(flat) => Some(flat.units()),
                Contents::Halves(..) => None,
            },
        }
    }

    /// A copy of the code units, for another thread.
    pub(crate) fn to_flat(&self) -> Flat {
        match self.target() {
            Target::Literal(literal) => Flat::Latin1(literal.units.to_vec()),
            Target::Counted(inner) => inner.flat().clone(),
        }
    }

    /// The string of code units from another thread.
    pub(crate) fn from_flat(flat: Flat) -> Self {
        Self::new(flat)
    }

    /// The empty string.
    pub fn empty() -> Self {
        static EMPTY: StaticText = StaticText::new("");
        Self::literal(&EMPTY)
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
        let Some(inner) = self.only() else {
            return false;
        };
        let Contents::Flat(flat) = inner.contents.get_mut() else {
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

    /// Its code units, joined if it was made of several parts.
    #[inline]
    pub fn units(&self) -> Units<'_> {
        match self.target() {
            Target::Literal(literal) => Units::Latin1(literal.units),
            Target::Counted(inner) => inner.flat().units(),
        }
    }

    /// The string of one code unit.
    #[inline]
    #[must_use]
    pub fn from_unit(unit: u16) -> Self {
        match UNITS.get(usize::from(unit)) {
            Some(literal) => Self::literal(literal),
            None => Self::new(Flat::Utf16(vec![unit])),
        }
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
        self.0 == other.0
    }

    /// The number of code units.
    #[inline]
    pub fn len(&self) -> usize {
        match self.target() {
            Target::Literal(literal) => literal.units.len(),
            Target::Counted(inner) => inner.length,
        }
    }

    /// Whether it is `""`.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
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
        Self::counted(Inner {
            length,
            contents: UnsafeCell::new(Contents::Halves(self.clone(), other.clone())),
            hash: Cell::new(0),
            is_ascii: Cell::new(None),
        })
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

    /// The string's code units as bytes, for comparing it with ASCII texts. `None` if it isn't
    /// equal to any.
    pub fn case_text(&self) -> Option<Cow<'_, [u8]>> {
        match self.units() {
            Units::Latin1(units) => Some(Cow::Borrowed(units)),
            Units::Utf16(units) => {
                let units = units.iter().map(|unit| u8::try_from(*unit).ok());
                units.collect::<Option<Vec<u8>>>().map(Cow::Owned)
            }
        }
    }

    /// The string's bytes, if every code unit is ASCII.
    pub fn as_ascii(&self) -> Option<&str> {
        let Units::Latin1(units) = self.units() else {
            return None;
        };
        let is_ascii = match self.target() {
            Target::Literal(literal) => literal.is_ascii,
            Target::Counted(inner) => inner.is_ascii.get().unwrap_or_else(|| {
                let is_ascii = units.is_ascii();
                inner.is_ascii.set(Some(is_ascii));
                is_ascii
            }),
        };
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
        let inner = match self.target() {
            Target::Literal(literal) => return literal.hash,
            Target::Counted(inner) => inner,
        };
        let cached = inner.hash.get();
        if cached != 0 {
            return cached;
        }
        let hash = known_hash(match self.units() {
            Units::Latin1(units) => units
                .iter()
                .fold(FIRST_HASH, |hash, &unit| mix(hash, u16::from(unit))),
            Units::Utf16(units) => units.iter().fold(FIRST_HASH, |hash, &unit| mix(hash, unit)),
        });
        inner.hash.set(hash);
        hash
    }
}

impl Clone for JsString {
    #[inline]
    fn clone(&self) -> Self {
        if !self.is_literal() {
            // SAFETY: it is from `Rc::into_raw`, and `self` holds one of its counts.
            unsafe { Rc::increment_strong_count(self.0.as_ptr().cast::<Inner>()) }
        }
        Self(self.0, PhantomData)
    }
}

impl Drop for JsString {
    #[inline]
    fn drop(&mut self) {
        if !self.is_literal() {
            // SAFETY: it is from `Rc::into_raw`, and this gives back the count of `self`.
            unsafe { Rc::decrement_strong_count(self.0.as_ptr().cast::<Inner>()) }
        }
    }
}

/// [`JsString::case_text`] of a value, which is `None` if that isn't a String.
#[inline]
pub fn case_text(value: &crate::Value) -> Option<Cow<'_, [u8]>> {
    match value {
        crate::Value::String(text) => text.case_text(),
        _ => None,
    }
}

/// A text of one code unit, if that is at most U+00FF.
#[inline]
pub(crate) fn latin1_unit(unit: u16) -> Option<&'static [u8]> {
    UNITS.get(usize::from(unit)).map(|text| text.units)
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

/// Ropes can be deeper than the stack: drops them without recursing.
impl Drop for Inner {
    #[inline]
    fn drop(&mut self) {
        if matches!(self.contents.get_mut(), Contents::Halves(..)) {
            self.drop_halves();
        }
    }
}

impl Inner {
    #[inline]
    fn contents(&self) -> &Contents {
        // SAFETY: only `join` and those with the only reference change them. References to
        // halves end before that, as only `halves` and `drop_halves` look at them.
        unsafe { &*self.contents.get() }
    }

    #[inline]
    fn flat(&self) -> &Flat {
        match self.contents() {
            Contents::Flat(flat) => flat,
            Contents::Halves(..) => self.join(),
        }
    }

    /// The halves, the last one first.
    fn halves(&self) -> Option<[JsString; 2]> {
        match self.contents() {
            Contents::Halves(left, right) => Some([right.clone(), left.clone()]),
            Contents::Flat(_) => None,
        }
    }

    #[cold]
    fn join(&self) -> &Flat {
        let mut latin1 = Vec::new();
        let mut utf16: Vec<u16> = Vec::new();
        let mut wide = false;
        let mut pending: Vec<JsString> = Vec::from_iter(self.halves().into_iter().flatten());
        while let Some(part) = pending.pop() {
            let Some(units) = part.joined() else {
                if let Target::Counted(inner) = part.target() {
                    pending.extend(inner.halves().into_iter().flatten());
                }
                continue;
            };
            match units {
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
        let flat = if wide {
            Flat::Utf16(utf16)
        } else {
            Flat::Latin1(latin1)
        };
        // SAFETY: nothing has a reference to the halves that are there, see `contents`.
        let halves = unsafe { self.contents.get().replace(Contents::Flat(flat)) };
        // This can drop many other strings, but none of them has this one.
        drop(halves);
        self.flat()
    }

    #[cold]
    fn drop_halves(&mut self) {
        let mut pending: Vec<JsString> = Vec::new();
        let take = |inner: &mut Self, pending: &mut Vec<JsString>| {
            let empty = Contents::Flat(Flat::Short(0, [0; MOST_SHORT]));
            if let Contents::Halves(left, right) = mem::replace(inner.contents.get_mut(), empty) {
                pending.push(left);
                pending.push(right);
            }
        };
        take(self, &mut pending);
        while let Some(part) = pending.pop() {
            if let Some(mut inner) = part.into_only() {
                take(&mut inner, &mut pending);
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
        self.0 == other.0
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
        let narrow = wide.substring(2, 42);
        let copy = JsString::new(Flat::Utf16(narrow.to_units()));
        assert_eq!(narrow, copy);
        assert_eq!(narrow.content_hash(), copy.content_hash());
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

    #[test]
    fn only_strings_with_one_owner_change() {
        let piece = [Units::Latin1(b"!")];
        let mut text = JsString::from("text");
        let copy = text.clone();
        assert!(!text.extend(1, piece.into_iter()));
        drop(copy);
        assert!(text.extend(1, piece.into_iter()));
        assert_eq!(text.to_string(), "text!");
        assert!(!JsString::empty().extend(1, piece.into_iter()));
        assert!(text.into_only().is_some());
    }

    #[test]
    fn strings_take_a_block_of_64_bytes() {
        // With the two counts of its `Rc`.
        assert_eq!(size_of::<Inner>() + 2 * size_of::<usize>(), 64);
    }
}
