//! The names of properties of dictionaries that a program names with Numbers: `Record<number, T>`.

use crate::{
    Completion, JsString,
    key::array_index,
    list::{ListElement, OptionalNumber, OptionalString},
    number_to_string,
    record::Name,
    table::{TableKey, mix},
};

/// The name of a property, as an integer if it is an array index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexKey {
    /// An array index.
    Index(u32),
    /// Any other name.
    Other(OptionalString),
}

impl IndexKey {
    /// The name.
    #[must_use]
    pub fn text(&self) -> JsString {
        match self {
            Self::Index(index) => number_to_string(f64::from(*index)),
            Self::Other(name) => name.known_text().clone(),
        }
    }
}

impl Default for IndexKey {
    fn default() -> Self {
        Self::MISSING.clone()
    }
}

impl From<f64> for IndexKey {
    #[inline]
    fn from(number: f64) -> Self {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "this checks it"
        )]
        let index = number as u32;
        #[expect(clippy::float_cmp, reason = "an index is an integer")]
        if f64::from(index) == number && index != u32::MAX {
            Self::Index(index)
        } else {
            Self::Other(number_to_string(number).into())
        }
    }
}

impl From<OptionalNumber> for IndexKey {
    #[inline]
    fn from(number: OptionalNumber) -> Self {
        if number.is_undefined() {
            Self::Other(crate::text!("undefined").into())
        } else {
            number.number().into()
        }
    }
}

impl From<&JsString> for IndexKey {
    #[inline]
    fn from(name: &JsString) -> Self {
        match array_index(name) {
            Some(index) => Self::Index(index),
            None => Self::Other(name.clone().into()),
        }
    }
}

impl ListElement for IndexKey {
    const MISSING: &'static Self = &Self::Other(OptionalString::UNDEFINED);

    #[inline]
    fn is_same(&self, other: &Self) -> bool {
        self == other
    }

    fn text(&self) -> Completion<JsString> {
        Ok(self.text())
    }
}

impl TableKey for IndexKey {
    #[inline]
    fn hash(&self) -> u32 {
        match self {
            Self::Index(index) => mix((*index).into()),
            Self::Other(name) => name.hash(),
        }
    }

    #[inline]
    fn is_same_key(&self, other: &Self) -> bool {
        self == other
    }
}

impl Name for IndexKey {
    type Given = Self;

    fn describe(given: &Self) -> JsString {
        given.text()
    }

    #[inline]
    fn is(given: &Self, text: &'static str) -> bool {
        matches!(given, Self::Other(name) if name.known_text().is(text))
    }

    #[inline]
    fn hash_of(given: &Self) -> u32 {
        given.hash()
    }

    #[inline]
    fn is_for(&self, given: &Self) -> bool {
        self == given
    }

    #[inline]
    fn of(given: &Self) -> Self {
        given.clone()
    }

    fn text_of(&self) -> JsString {
        self.text()
    }

    #[inline]
    fn index(&self) -> Option<u32> {
        match self {
            Self::Index(index) => Some(*index),
            Self::Other(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::IndexKey;

    #[test]
    fn numbers_and_strings_give_the_same_names() {
        for number in [
            0.0,
            -0.0,
            7.0,
            4_294_967_294.0,
            4_294_967_295.0,
            -1.0,
            1.5,
            1e21,
            f64::NAN,
        ] {
            let key = IndexKey::from(number);
            assert_eq!(key, IndexKey::from(&key.text()));
        }
        assert_eq!(IndexKey::from(-0.0), IndexKey::Index(0));
        assert!(matches!(IndexKey::from(&"07".into()), IndexKey::Other(_)));
    }
}
