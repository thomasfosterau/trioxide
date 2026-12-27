//! Doing what the functions of `node:fs` do once they have checked what they got: while the
//! program waits, for a callback or for a promise.

use std::{
    cell::Cell,
    pin::pin,
    rc::Rc,
    task::{Context, Poll, Waker},
};

use trioxide_ecma::{self as js, Call, Completion, Coroutine, Deferred, Throw, Value};

use super::failure::{Explain, Names};
use crate::{common, errors, reactor};

/// Takes what came of an operation.
pub(crate) type Done = Box<dyn FnOnce(Completion) -> Completion>;

/// Something to do, for which the program waits unless it says who takes the result.
pub(crate) struct Operation {
    start: Box<dyn FnOnce(Option<Done>) -> Completion>,
    /// An `AbortSignal`, or `undefined`.
    signal: Value,
    /// Whether `Done` is called where nothing would see it throw.
    is_stepped: bool,
}

/// What programs with `async_hooks` see an operation as.
const KIND: &str = "FSREQCALLBACK";

impl Operation {
    /// One that does as it likes if the program waits, and otherwise begins another.
    pub fn starting(start: impl FnOnce(Option<Done>) -> Completion + 'static) -> Self {
        Self {
            start: Box::new(start),
            signal: Value::Undefined,
            is_stepped: false,
        }
    }

    /// Something for the system to do, on another thread unless the program waits.
    pub fn new<T: Send + 'static, E: Explain + Send + 'static>(
        names: Names,
        work: impl FnOnce() -> Result<T, E> + Send + 'static,
        finish: impl FnOnce(T) -> Completion + 'static,
    ) -> Self {
        let complete = move |outcome: Result<T, E>| match outcome {
            Ok(value) => finish(value),
            Err(error) => Err(error.explain(&names)),
        };
        Self::starting(move |done| match done {
            None => complete(work()),
            Some(done) => {
                reactor::perform(KIND, work, move |outcome| done(complete(outcome)));
                Ok(Value::Undefined)
            }
        })
    }

    /// The same for what returns nothing.
    pub fn act<E: Explain + Send + 'static>(
        names: Names,
        work: impl FnOnce() -> Result<(), E> + Send + 'static,
    ) -> Self {
        Self::new(names, work, |()| Ok(Value::Undefined))
    }

    /// Begins it for what [`starting`](Self::starting) was given.
    pub fn begin(self, done: Done) -> Completion {
        (self.start)(Some(done))
    }

    /// One of several steps, some of which are functions of the program's.
    pub fn steps<F>(steps: impl FnOnce(Way) -> F + 'static) -> Self
    where
        F: Future<Output = Completion> + 'static,
    {
        Self {
            is_stepped: true,
            ..Self::starting(move |done| match done {
                None => at_once(steps(Way::Now)),
                Some(done) => js::async_function_start(|own| async move {
                    done(steps(Way::Later(own)).await)?;
                    Ok(Value::Undefined)
                }),
            })
        }
    }

    /// Has something made of its result, if it works.
    pub fn map(self, change: impl FnOnce(Value) -> Completion + 'static) -> Self {
        let start = self.start;
        let (signal, is_stepped) = (self.signal, self.is_stepped);
        Self {
            start: Box::new(move |done| match done {
                None => change(start(None)?),
                Some(done) => start(Some(Box::new(move |result| done(result.and_then(change))))),
            }),
            signal,
            is_stepped,
        }
    }

    pub fn with_signal(self, signal: Value) -> Self {
        Self { signal, ..self }
    }

    /// Does it while the program waits.
    pub fn now(self) -> Completion {
        (self.start)(None)
    }

    /// Does it for `done`.
    pub fn later(self, done: Done) -> Completion {
        let signal = self.signal;
        if signal.is_undefined() {
            return (self.start)(Some(done));
        }
        if js::to_boolean(&js::get_v_at(&signal, js::site!("aborted"))?) {
            return done(Err(aborted_by(&signal)?));
        }
        let done = Rc::new(Cell::new(Some(done)));
        let own = done.clone();
        let of = signal.clone();
        let abort = js::native_closure("abort", move |_| match own.take() {
            Some(done) => done(Err(aborted_by(&of)?)),
            None => Ok(Value::Undefined),
        });
        let once = common::object([("once", true.into())]);
        js::Method::member(&signal, js::site!("addEventListener"))?.call(
            &["abort".into(), abort.clone(), once.into()],
            "signal.addEventListener",
        )?;
        (self.start)(Some(Box::new(move |result| {
            js::Method::member(&signal, js::site!("removeEventListener"))?
                .call(&["abort".into(), abort], "signal.removeEventListener")?;
            match done.take() {
                Some(done) => done(result),
                None => Ok(Value::Undefined),
            }
        })))
    }

    /// Does it for a callback that gets an error or `null`, and a value if there is one.
    pub fn call_back(self, callback: &Value) -> Completion {
        let callback = callback.clone();
        self.for_function(move |result| match result {
            Ok(Value::Undefined) => call(&callback, &[Value::Null]),
            Ok(value) => call(&callback, &[Value::Null, value]),
            Err(error) => call(&callback, &[error.into_value()]),
        })
    }

    /// Does it for a function that calls the program's, whose errors nothing catches.
    pub fn for_function(self, done: impl FnOnce(Completion) -> Completion + 'static) -> Completion {
        let is_apart = self.is_stepped || !self.signal.is_undefined();
        self.later(if is_apart {
            Box::new(move |result| {
                js::next_tick(move || done(result));
                Ok(Value::Undefined)
            })
        } else {
            Box::new(done)
        })?;
        Ok(Value::Undefined)
    }

    /// A promise of what comes of it.
    pub fn promise(self) -> Value {
        let deferred = Deferred::new();
        let promise = deferred.promise();
        let own = deferred.clone();
        if let Err(error) = self.later(settling(own)) {
            deferred.reject(error.into_value());
        }
        promise
    }
}

/// Settles a promise with what came of an operation.
pub(super) fn settling(deferred: Deferred) -> Done {
    Box::new(move |result| {
        deferred.settle(result);
        Ok(Value::Undefined)
    })
}

pub(super) fn call(callback: &Value, arguments: &[Value]) -> Completion {
    js::call(callback, &Value::Undefined, arguments)
}

/// The error of what a signal aborted.
pub(super) fn aborted_by(signal: &Value) -> Completion<Throw> {
    let reason = js::get_v_at(signal, js::site!("reason"))?;
    Ok(Throw::new(errors::abort_error(Some(&reason))?))
}

/// Runs a body that never waits.
pub(super) fn at_once<T>(body: impl Future<Output = T>) -> T {
    match pin!(body).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(result) => result,
        Poll::Pending => unreachable!("nothing in it waits"),
    }
}

/// How the steps of an operation are done.
#[derive(Debug, Clone)]
pub(crate) enum Way {
    Now,
    Later(Coroutine),
}

impl Way {
    /// Has the system do something.
    pub async fn work<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> T {
        let Self::Later(own) = self else {
            return work();
        };
        let result = Rc::new(Cell::new(None));
        let deferred = Deferred::new();
        let promise = deferred.promise();
        let filled = result.clone();
        reactor::perform(KIND, work, move |outcome| {
            filled.set(Some(outcome));
            deferred.resolve(Value::Undefined);
            Ok(Value::Undefined)
        });
        loop {
            // An async generator that is told to end while it waits doesn't go on sooner.
            let _ = own.await_value(promise.clone()).await;
            if let Some(result) = result.take() {
                return result;
            }
        }
    }

    /// Does another operation as a step of this one.
    pub async fn run(&self, operation: Operation) -> Completion {
        match self {
            Self::Now => operation.now(),
            Self::Later(own) => own.await_value(operation.promise()).await,
        }
    }

    /// What a function of the program's returned, or what a promise of it says. A program that
    /// waits gets the promise itself.
    pub async fn settle(&self, value: Value) -> Completion {
        match self {
            Self::Now => Ok(value),
            Self::Later(own) => own.await_value(value).await,
        }
    }
}

/// Checks the arguments of a function and returns what it does.
pub(super) type Prepare = fn(&[Value]) -> Completion<Operation>;

/// An argument, or `undefined`.
pub(super) fn at(arguments: &[Value], index: usize) -> &Value {
    const UNDEFINED: &Value = &Value::Undefined;
    arguments.get(index).unwrap_or(UNDEFINED)
}

/// The form of a function for which the program waits.
pub(super) fn waiting(call: &Call<'_>, prepare: Prepare) -> Completion {
    prepare(call.arguments)?.now()
}

/// The form of a function whose last argument is a callback.
pub(super) fn calling_back(call: &Call<'_>, prepare: Prepare) -> Completion {
    // Some pass `undefined` after it.
    let count = call.arguments.iter().rposition(|it| !it.is_undefined());
    let all = match count {
        Some(last) if common::is_function(&call.arguments[last]) => &call.arguments[..=last],
        _ => call.arguments,
    };
    let (callback, given) = match all {
        [given @ .., callback] if !given.is_empty() => (callback, given),
        _ => (at(&[], 0), &[][..]),
    };
    errors::check_function(callback, "cb")?;
    prepare(given)?.call_back(callback)
}

/// The form of a function that returns a promise, also for what is wrong with its arguments.
#[expect(clippy::unnecessary_wraps, reason = "the code of a function")]
pub(super) fn promising(call: &Call<'_>, prepare: Prepare) -> Completion {
    Ok(match prepare(call.arguments) {
        Ok(operation) => operation.promise(),
        Err(error) => rejected(error),
    })
}

/// A promise that something was thrown for.
pub(super) fn rejected(error: Throw) -> Value {
    let deferred = Deferred::new();
    deferred.reject(error.into_value());
    deferred.promise()
}
