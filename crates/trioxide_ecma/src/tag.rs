//! The values of properties such as `kind` in `{ kind: 'circle' } | { kind: 'square' }`.

use std::{cmp::Ordering, sync::OnceLock};

use crate::{
    Completion,
    json::{JsonWriter, ToJson},
    list::{ListElement, OptionalString},
    string::{JsString, StaticText},
    table::{TableKey, mix},
    value::Value,
};

/// The program's list of texts, for what isn't given it.
static ALL: OnceLock<&'static [StaticText]> = OnceLock::new();

/// Tells the runtime the program's list of texts, before the program starts.
pub fn name_tags(all: &'static [StaticText]) {
    let _ = ALL.set(all);
}

/// One of the texts that the program gives such properties, by its number, or `undefined`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tag(u32);

impl Tag {
    /// `undefined`.
    pub const UNDEFINED: Self = Self(0);
    /// A text that no such property has.
    pub const NONE: Self = Self(u32::MAX);

    /// The tag of a text, given the program's list, which is sorted.
    #[must_use]
    pub const fn of(all: &'static [StaticText], text: &str) -> Self {
        let (mut start, mut end) = (0, all.len());
        while start < end {
            let middle = start.midpoint(end);
            match all[middle].compared_with(text) {
                Ordering::Less => start = middle + 1,
                Ordering::Greater => end = middle,
                Ordering::Equal => {
                    #[expect(clippy::cast_possible_truncation, reason = "programs are smaller")]
                    return Self(middle as u32 + 1);
                }
            }
        }
        Self::NONE
    }

    /// The tag of a String that the compiler knows to be in the program's list, or `undefined`.
    #[must_use]
    pub fn of_string(all: &'static [StaticText], text: &OptionalString) -> Self {
        match Self::sought(all, text) {
            Self::NONE => crate::operations::disproved(),
            tag => tag,
        }
    }

    /// Its number, for code that chooses by it.
    #[inline]
    #[must_use]
    pub const fn number(self) -> u32 {
        self.0
    }

    /// The name of a property that this names, given the tag of `"undefined"`.
    #[inline]
    #[must_use]
    pub fn or_name(self, undefined: Self) -> Self {
        if self.is_undefined() { undefined } else { self }
    }

    /// The tag of any String, which is one that nothing has if it isn't in the program's list.
    #[must_use]
    pub fn sought(all: &'static [StaticText], text: &OptionalString) -> Self {
        let Some(text) = text.text() else {
            return Self::UNDEFINED;
        };
        let index = all.binary_search_by(|it| JsString::literal(it).cmp(text));
        let index = index.ok().and_then(|index| u32::try_from(index + 1).ok());
        index.map_or(Self::NONE, Self)
    }

    /// The String that this is.
    pub(crate) fn named(self) -> OptionalString {
        self.text(ALL.get().copied().unwrap_or_default())
    }

    /// The same as a value.
    pub(crate) fn value(self) -> Value {
        self.named().value()
    }

    /// Whether it is `undefined`.
    #[inline]
    #[must_use]
    pub fn is_undefined(self) -> bool {
        self.0 == 0
    }

    /// The String that this is, given the program's list.
    #[inline]
    #[must_use]
    pub fn text(self, all: &'static [StaticText]) -> OptionalString {
        match self.0.checked_sub(1) {
            Some(index) => JsString::literal(&all[index as usize]).into(),
            None => OptionalString::UNDEFINED,
        }
    }
}

impl ListElement for Tag {
    const MISSING: &'static Self = &Self::UNDEFINED;

    fn is_same(&self, other: &Self) -> bool {
        self == other
    }

    fn text(&self) -> Completion<JsString> {
        ListElement::text(&self.named())
    }

    fn is_nullish(&self) -> bool {
        self.is_undefined()
    }
}

impl TableKey for Tag {
    #[inline]
    fn hash(&self) -> u32 {
        mix(self.0.into())
    }

    #[inline]
    fn is_same_key(&self, other: &Self) -> bool {
        self == other
    }
}

impl ToJson for Tag {
    fn is_omitted(&self) -> bool {
        self.is_undefined()
    }

    fn write(&self, key: &dyn Fn() -> JsString, out: &mut JsonWriter) -> Completion<()> {
        self.named().write(key, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_every_text_of_a_sorted_list() {
        const TEXTS: [&str; 6] = ["", "!", "a", "ab", "abc", "b"];
        static ALL: [StaticText; 6] = {
            let [a, b, c, d, e, f] = TEXTS;
            [
                StaticText::new(a),
                StaticText::new(b),
                StaticText::new(c),
                StaticText::new(d),
                StaticText::new(e),
                StaticText::new(f),
            ]
        };
        let sought = |text: &str| Tag::sought(&ALL, &JsString::from(text).into());
        for (number, text) in (1..).zip(TEXTS) {
            assert_eq!(sought(text), Tag(number));
            assert_eq!(Tag::of(&ALL, text), Tag(number));
        }
        for text in ["A", "aa", "abcd", "c", "\u{e9}", "\u{4e00}"] {
            assert_eq!(sought(text), Tag::NONE);
            assert_eq!(Tag::of(&ALL, text), Tag::NONE);
        }
    }
}
