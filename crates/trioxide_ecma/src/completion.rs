//! Completion Records (ECMA-262 §6.2.4).
//!
//! `Result` is the completion record of everything that can only complete normally or throw,
//! which is every abstract operation and every expression: `?` is the specification's `?`
//! (`ReturnIfAbrupt`). Statements can also complete with `return`, `break` and `continue`. The
//! compiler turns those into Rust's own control flow, except where a `try` or a generator has to
//! hold on to them; there a [`StatementCompletion`] does, and `?` still works because every
//! [`Throw`] is an [`Abrupt`].

use crate::Value;

/// What an abstract operation or expression evaluates to.
pub type Completion<T = Value> = Result<T, Throw>;

/// What a statement evaluates to where all its completion types matter.
pub type StatementCompletion<T = ()> = Result<T, Abrupt>;

/// A throw completion.
///
/// It is a pointer, so that a [`Completion`] isn't larger than its value. Copying a larger one in
/// other steps than it was written in makes the processor wait for that.
#[derive(Debug, Clone)]
pub struct Throw(Box<Value>);

const _: () = assert!(size_of::<Completion>() == size_of::<Value>());

impl Throw {
    /// `ThrowCompletion`.
    #[cold]
    pub fn new(value: Value) -> Self {
        Self(Box::new(value))
    }

    /// The value that is thrown.
    pub fn value(&self) -> &Value {
        &self.0
    }

    /// The same, for what catches it.
    pub fn into_value(self) -> Value {
        *self.0
    }
}

/// An abrupt completion.
#[derive(Debug, Clone)]
pub enum Abrupt {
    /// `throw`.
    Throw(Value),
    /// `return`.
    Return(Value),
    /// `break`, out of the statement with this number in its function.
    Break(u32),
    /// `continue`, of the loop with this number in its function.
    Continue(u32),
}

impl From<Throw> for Abrupt {
    fn from(throw: Throw) -> Self {
        Self::Throw(throw.into_value())
    }
}

/// What a function body that ended with `completion` returns.
pub fn function_result(completion: StatementCompletion<Value>) -> Completion {
    match completion {
        Ok(value) | Err(Abrupt::Return(value)) => Ok(value),
        Err(Abrupt::Throw(value)) => Err(Throw::new(value)),
        Err(Abrupt::Break(_) | Abrupt::Continue(_)) => {
            unreachable!("break and continue never leave a function")
        }
    }
}
