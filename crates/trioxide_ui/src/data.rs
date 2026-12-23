//! JS values.

use std::{
    ops::Deref,
    rc::{Rc, Weak},
};

/// A value a JS variable can hold.
pub trait Data: Clone + 'static {
    /// The value `$state` keeps for it: plain objects and arrays become deep copies made of
    /// state, as with Svelte's proxies. State stays itself.
    #[must_use]
    fn into_state(self) -> Self {
        self
    }

    /// `===`.
    fn same(&self, other: &Self) -> bool;
}

/// A key of a keyed `{#each}` block.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key {
    /// A number's bits, with one zero and one NaN, as in a JS `Map`.
    Number(u64),
    /// A string.
    String(String),
    /// A boolean.
    Boolean(bool),
}

impl From<f64> for Key {
    fn from(x: f64) -> Self {
        let x = if x == 0.0 { 0.0 } else { x };
        Self::Number(if x.is_nan() { f64::NAN } else { x }.to_bits())
    }
}

impl From<String> for Key {
    fn from(text: String) -> Self {
        Self::String(text)
    }
}

impl From<bool> for Key {
    fn from(value: bool) -> Self {
        Self::Boolean(value)
    }
}

macro_rules! primitive {
    ($($ty:ty),*) => {$(
        impl Data for $ty {
            fn same(&self, other: &Self) -> bool {
                PartialEq::eq(self, other)
            }
        }
    )*};
}
primitive!(f64, String, bool);

/// `null` or `undefined`, or a value.
impl<T: Data> Data for Option<T> {
    fn into_state(self) -> Self {
        self.map(T::into_state)
    }

    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (None, None) => true,
            (Some(a), Some(b)) => a.same(b),
            _ => false,
        }
    }
}

/// A function value.
pub struct Function<F: ?Sized>(pub Rc<F>);

impl<F: ?Sized> Clone for Function<F> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<F: ?Sized> Deref for Function<F> {
    type Target = F;

    fn deref(&self) -> &F {
        &self.0
    }
}

impl<F: ?Sized + 'static> Data for Function<F> {
    fn same(&self, other: &Self) -> bool {
        Weak::ptr_eq(&Rc::downgrade(&self.0), &Rc::downgrade(&other.0))
    }
}

/// The fields of an object type, declared with [`object!`](crate::object).
pub trait Fields: 'static {
    /// Whether it belongs to a `$state` value.
    fn is_state(&self) -> bool;
    /// A deep copy that does.
    #[must_use]
    fn state_copy(&self) -> Self;
}

/// A reference to a JS object.
pub struct Object<T>(Rc<T>);

impl<T> Object<T> {
    /// A new object.
    pub fn new(fields: T) -> Self {
        Self(Rc::new(fields))
    }
}

impl<T> Clone for Object<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> Deref for Object<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Fields> Data for Object<T> {
    fn into_state(self) -> Self {
        if self.is_state() {
            self
        } else {
            Self::new(self.state_copy())
        }
    }

    fn same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// `s.trim()`.
pub fn js_trim(s: &str) -> String {
    s.trim_matches(crate::convert::is_js_whitespace).to_string()
}

/// `Math.round(x)`: ties go up.
pub fn round(x: f64) -> f64 {
    let floor = x.floor();
    let rounded = if x - floor >= 0.5 { floor + 1.0 } else { floor };
    rounded.copysign(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Expected values printed by Node.
    #[test]
    fn round_follows_js() {
        for (x, expected) in [
            (2.5, 3.0),
            (-2.5, -2.0),
            (-0.5, -0.0),
            (-0.2, -0.0),
            (0.499_999_999_999_999_94, 0.0),
            (4_503_599_627_370_497.0, 4_503_599_627_370_497.0),
            (f64::NEG_INFINITY, f64::NEG_INFINITY),
        ] {
            assert_eq!(round(x).to_bits(), expected.to_bits(), "{x}");
        }
        assert!(round(f64::NAN).is_nan());
    }
}
