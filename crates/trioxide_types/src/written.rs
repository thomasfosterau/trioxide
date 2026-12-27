//! What `object[key] = value` and `delete object[key]` can reach, by the types of the object and
//! the key.

/// The properties that such code can assign or delete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Written {
    /// Only those with these names.
    Named(Vec<String>),
    /// Only elements, or others named by a number.
    Numbered,
    /// Any of an object that is declared to have only properties of these sorts of values, like a
    /// `Record<string, number>`.
    Dictionary(Sorts),
}

/// Some sorts of values. `null` and `undefined` are not among them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sorts(u8);

impl Sorts {
    /// None.
    pub const NONE: Self = Self(0);
    /// Numbers.
    pub const NUMBERS: Self = Self(1);
    /// Strings.
    pub const STRINGS: Self = Self(2);
    /// Booleans.
    pub const BOOLEANS: Self = Self(4);
    /// `BigInt`s.
    pub const BIGINTS: Self = Self(8);
    /// Objects and functions.
    pub const OBJECTS: Self = Self(16);
    /// All of these.
    pub const ALL: Self = Self(31);

    /// The sorts that are in either.
    #[must_use]
    pub const fn join(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether no sort is in both.
    #[must_use]
    pub const fn is_disjoint(self, other: Self) -> bool {
        self.0 & other.0 == 0
    }

    /// A number below 32 that stands for these.
    #[must_use]
    pub const fn number(self) -> u8 {
        self.0
    }

    /// The sorts that a number stands for.
    #[must_use]
    pub const fn of_number(number: u8) -> Option<Self> {
        if number <= Self::ALL.0 {
            Some(Self(number))
        } else {
            None
        }
    }
}
