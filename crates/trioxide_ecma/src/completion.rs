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
#[derive(Debug, Clone)]
pub struct Throw(pub Value);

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
    fn from(Throw(value): Throw) -> Self {
        Self::Throw(value)
    }
}

/// What a function body that ended with `completion` returns.
pub fn function_result(completion: StatementCompletion<Value>) -> Completion {
    match completion {
        Ok(value) | Err(Abrupt::Return(value)) => Ok(value),
        Err(Abrupt::Throw(value)) => Err(Throw(value)),
        Err(Abrupt::Break(_) | Abrupt::Continue(_)) => {
            unreachable!("break and continue never leave a function")
        }
    }
}
