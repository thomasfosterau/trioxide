//! Functions that are only called while the function runs that they are passed to. They need no
//! object, so they and what they capture are on the stack.

use std::fmt;

use crate::{
    completion::Completion,
    environment::Binding,
    function::{Depth, Lent},
    operations::call_function,
    value::Value,
};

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
pub struct PassedCall<'a, const C: usize, const V: usize> {
    captures: &'a [Binding; C],
    values: &'a [Value],
    arguments: &'a [Value],
}

impl<const C: usize, const V: usize> PassedCall<'_, C, V> {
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

    /// The bindings the function captured, in the order it was created with.
    #[inline]
    pub fn captures(&self) -> &[Binding; C] {
        self.captures
    }

    /// The values the function captured, in the order it was created with.
    #[inline]
    pub fn values(&self) -> &[Value; V] {
        self.values.try_into().expect("they are as many")
    }
}

/// A function without an object.
pub struct Passed<'v, const C: usize, const V: usize, F> {
    captures: [Binding; C],
    values: Lent<'v, V>,
    code: F,
}

/// A function whose `code` can use the bindings in `captures` and the variables in `values`.
#[inline]
pub fn passed<'v, const C: usize, const V: usize, F>(
    captures: [&Binding; C],
    values: [&'v Value; V],
    code: F,
) -> Passed<'v, C, V, F>
where
    F: Fn(&PassedCall<'_, C, V>) -> Completion,
{
    Passed {
        captures: captures.map(Clone::clone),
        values: Lent::new(values),
        code,
    }
}

impl<const C: usize, const V: usize, F> fmt::Debug for Passed<'_, C, V, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Passed")
    }
}

impl<const C: usize, const V: usize, F> Callable for Passed<'_, C, V, F>
where
    F: Fn(&PassedCall<'_, C, V>) -> Completion,
{
    fn call_passed(&self, arguments: &[Value], _source: &str) -> Completion {
        let _depth = Depth::enter()?;
        (self.code)(&PassedCall {
            captures: &self.captures,
            values: &self.values,
            arguments,
        })
    }
}
