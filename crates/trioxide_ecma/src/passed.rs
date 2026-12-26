//! Functions that are only called while the function runs that they are passed to. They need no
//! object, so they are on the stack, and refer to the variables around them.

use std::fmt;

use crate::{completion::Completion, function::Depth, operations::call_function, value::Value};

/// What a parameter holds that is only ever called.
pub trait Callable: fmt::Debug {
    /// `EvaluateCall`, with `undefined` as `this`. `source` is the callee's source text, for the
    /// error if it isn't callable.
    ///
    /// # Errors
    ///
    /// Whatever the function throws, or that it is no function.
    fn call_passed(&self, arguments: &[Value], source: &str) -> Completion;
}

impl Callable for Value {
    #[inline]
    fn call_passed(&self, arguments: &[Value], source: &str) -> Completion {
        call_function(self, arguments, source)
    }
}

/// A call of a [`Passed`] function, with the methods of a [`Call`](crate::Call) that the code of
/// such a function uses.
#[derive(Debug)]
pub struct PassedCall<'a> {
    arguments: &'a [Value],
}

impl PassedCall<'_> {
    /// The argument at `index`, or `undefined`.
    #[inline]
    pub fn argument(&self, index: usize) -> Value {
        self.borrowed(index).clone()
    }

    /// The argument at `index` where it is, or `undefined`.
    #[inline]
    pub fn borrowed(&self, index: usize) -> &Value {
        const UNDEFINED: &Value = &Value::Undefined;
        self.arguments.get(index).unwrap_or(UNDEFINED)
    }

    /// The arguments from `index` on, for a rest parameter.
    pub fn rest(&self, index: usize) -> Value {
        crate::create_array_from_list(self.arguments.iter().skip(index).cloned()).into()
    }

    /// The same for one that needs no array.
    #[inline]
    pub fn rest_slice(&self, index: usize) -> &[Value] {
        self.arguments.get(index..).unwrap_or_default()
    }
}

/// A function without an object.
pub struct Passed<F>(F);

/// A function that `code` is the code of.
#[inline]
pub fn passed<F>(code: F) -> Passed<F>
where
    F: Fn(&PassedCall<'_>) -> Completion,
{
    Passed(code)
}

impl<F> fmt::Debug for Passed<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Passed")
    }
}

impl<F> Callable for Passed<F>
where
    F: Fn(&PassedCall<'_>) -> Completion,
{
    fn call_passed(&self, arguments: &[Value], _source: &str) -> Completion {
        let _depth = Depth::enter()?;
        (self.0)(&PassedCall { arguments })
    }
}
