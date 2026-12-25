//! The values of properties such as `kind` in `{ kind: 'circle' } | { kind: 'square' }`.

use crate::{
    list::OptionalString,
    string::{JsString, StaticText},
};

/// One of the texts that the program gives such properties, by its number, or `undefined`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tag(u32);

impl Tag {
    /// `undefined`.
    pub const UNDEFINED: Self = Self(0);
    /// A text that no such property has.
    pub const NONE: Self = Self(u32::MAX);

    /// The tag of a text, given the program's list.
    #[must_use]
    pub const fn of(all: &'static [StaticText], text: &str) -> Self {
        let mut index = 0;
        while index < all.len() {
            if all[index].is(text) {
                #[expect(clippy::cast_possible_truncation, reason = "programs are smaller")]
                return Self(index as u32 + 1);
            }
            index += 1;
        }
        Self::NONE
    }

    /// The tag of a String that the compiler knows to be in the program's list, or `undefined`.
    #[must_use]
    pub fn of_string(all: &'static [StaticText], text: &OptionalString) -> Self {
        let Some(text) = text.text() else {
            return Self::UNDEFINED;
        };
        let index = all.iter().position(|it| *text == JsString::literal(it));
        let index = index.and_then(|index| u32::try_from(index + 1).ok());
        Self(index.unwrap_or_else(|| crate::operations::disproved()))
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
