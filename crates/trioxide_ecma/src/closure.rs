//! What functions capture that the compiler makes Rust structs of.
//!
//! Such a function has no object. What calls it knows the types of its parameters and of what it
//! returns, and calls its code through a pointer that the struct holds, next to its [`Captures`].

use crate::{
    Completion, Value,
    environment::Binding,
    instance::{Instance, Links, Nullable},
    operations::not_a_function,
};

/// The variables around a function that it uses.
pub struct Captures {
    bindings: Box<[Binding]>,
    /// Those that keep the value they had when the function was made.
    values: Box<[Value]>,
}

impl Captures {
    /// Those of a function that is made now.
    pub fn new<const N: usize, const M: usize>(
        bindings: [&Binding; N],
        values: [&Value; M],
    ) -> Self {
        Self {
            bindings: bindings.into_iter().cloned().collect(),
            values: values.into_iter().cloned().collect(),
        }
    }

    /// The bindings, in the order that [`Self::new`] got them.
    #[inline]
    pub fn captures<const N: usize>(&self) -> &[Binding; N] {
        let bindings = (&*self.bindings).try_into().ok();
        bindings.expect("compiled code knows what it captured")
    }

    /// The values, in the order that [`Self::new`] got them.
    #[inline]
    pub fn values<const N: usize>(&self) -> &[Value; N] {
        let values = (&*self.values).try_into().ok();
        values.expect("compiled code knows what it captured")
    }
}

impl Links<'_, '_> {
    /// Reports what a function captured. That stays when the collector clears the function, as
    /// any cycle through it also goes through something that can change.
    pub fn captures(&mut self, captures: &Captures) {
        if self.is_visiting() {
            for binding in &captures.bindings {
                self.binding(binding);
            }
            for value in &captures.values {
                self.any(value);
            }
        }
    }
}

impl<T> Nullable<T> {
    /// The function, for a call of it, which is `source` in the program. Throws if it is none.
    #[inline]
    pub fn callable(&self, source: &str) -> Completion<&Instance<T>> {
        match self {
            Self::Object(function) => Ok(function),
            _ => Err(not_a_function(source)),
        }
    }
}
