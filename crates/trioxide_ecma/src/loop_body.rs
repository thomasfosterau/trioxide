//! Generators whose code calls the loop that goes through them (ECMA-262 §27.5).
//!
//! Nothing can tell whether a generator waits at a `yield` while the body of a `for`-`of` loop runs,
//! or calls it, if only the loop has the generator. So its code is an ordinary function that gets
//! the body, as [`Iterator::for_each`](std::iter::Iterator::for_each) does, and rustc can make one
//! loop of both. Leaving the loop is a `return` completion of the `yield`, as for any generator.

use std::fmt;

use crate::{Abrupt, Completion, StatementCompletion, Value, function_result, get_iterator};

/// What a generator gives its values to.
pub trait LoopBody<T> {
    /// `Yield`: runs an iteration. A `return` completion says that the loop was left.
    fn run(&mut self, value: T) -> StatementCompletion<Value>;

    /// Whether the loop was left.
    fn is_left(&self) -> bool;
}

/// The body of a loop, as a closure.
pub struct Iterations<F> {
    body: F,
    /// What left the loop.
    left: Option<Abrupt>,
}

impl<F> fmt::Debug for Iterations<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Iterations").finish_non_exhaustive()
    }
}

impl<F> Iterations<F> {
    /// For a body whose value parameter has type `T`.
    #[inline]
    pub fn of<T>(body: F) -> Self
    where
        F: FnMut(T) -> StatementCompletion,
    {
        Self { body, left: None }
    }

    /// How the loop completes, given how the generator did. An error of the body counts more than one of
    /// what the generator does last, as `IteratorClose` says.
    #[inline]
    pub fn finish(self, generator: StatementCompletion<Value>) -> StatementCompletion {
        match self.left {
            None => Ok(function_result(generator).map(drop)?),
            Some(Abrupt::Throw(error)) => Err(Abrupt::Throw(error)),
            Some(left) => {
                function_result(generator)?;
                Err(left)
            }
        }
    }

    /// The same for a body that nothing but an error leaves.
    #[inline]
    pub fn finish_all(self, generator: StatementCompletion<Value>) -> Completion<()> {
        function_result(self.finish(generator).map(|()| Value::Undefined)).map(drop)
    }
}

impl<T, F: FnMut(T) -> StatementCompletion> LoopBody<T> for Iterations<F> {
    #[inline]
    fn run(&mut self, value: T) -> StatementCompletion<Value> {
        match (self.body)(value) {
            Ok(()) => Ok(Value::Undefined),
            Err(left) => {
                self.left = Some(left);
                Err(Abrupt::Return(Value::Undefined))
            }
        }
    }

    #[inline]
    fn is_left(&self) -> bool {
        self.left.is_some()
    }
}

/// The value of `yield*` of a generator whose code gave its values to `body` and ended with
/// `completion`. Leaving the loop leaves this generator too.
#[inline]
pub fn delegated<T>(
    body: &(impl LoopBody<T> + ?Sized),
    completion: StatementCompletion<Value>,
) -> StatementCompletion<Value> {
    match completion {
        Ok(_) if body.is_left() => Err(Abrupt::Return(Value::Undefined)),
        completion => completion,
    }
}

/// `yield*` of any value, where nothing uses what that gives itself.
pub fn run_values(
    body: &mut (impl LoopBody<Value> + ?Sized),
    values: &Value,
) -> StatementCompletion<Value> {
    let mut iterator = get_iterator(values, "")?;
    while let Some(value) = iterator.step_value()? {
        let completion = body.run(value).map(drop);
        iterator.close_after(completion)?;
    }
    Ok(Value::Undefined)
}

/// `yield*` of a list, `Map` or `Set`, or of an iterator of one, whose `items` these are.
#[inline]
pub fn run_all<T>(
    body: &mut (impl LoopBody<T> + ?Sized),
    items: impl Iterator<Item = T>,
) -> StatementCompletion<Value> {
    for item in items {
        body.run(item)?;
    }
    Ok(Value::Undefined)
}
