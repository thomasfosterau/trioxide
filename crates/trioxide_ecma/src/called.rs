//! What calls of functions without objects give if all functions of their kind return promises for
//! a `T`. Whatever comes to an `await` of the call, nothing else sees the promise, so that the
//! value keeps its Rust type. For any value, [`Called`](crate::Called) does the same.

use std::{
    cell::Cell,
    fmt,
    future::Future,
    pin::{Pin, pin},
    ptr::NonNull,
    task::{Context, Poll, Waker},
};

use crate::{
    Completion, Coroutine, Depth, StatementCompletion, Task, Value,
    coroutine::{Ending, here},
    keeping::{Report as _, Variable, keeping},
};

/// Such a result. The caller awaits it or makes a promise of it at once.
pub struct CalledAs<T: 'static>(Outcome<T>);

enum Outcome<T: 'static> {
    /// How an async function ended that never suspends.
    Ended(Completion<T>),
    /// The body of an async function, which hasn't started. `own` is its coroutine if that isn't
    /// the caller's.
    Suspends {
        own: Option<Coroutine>,
        body: Pin<Box<dyn Leaves<T>>>,
    },
    /// The promise that a function returned which isn't async.
    Task(Task<T>),
}

/// A body that leaves what the function returns in a place that is set before it starts.
trait Leaves<T>: Future<Output = StatementCompletion<Value>> {
    fn leave_in(self: Pin<&mut Self>, result: NonNull<Cell<Option<T>>>);
}

impl<T, F: Future<Output = Completion<T>>> Leaves<T> for Ending<T, F> {
    fn leave_in(self: Pin<&mut Self>, result: NonNull<Cell<Option<T>>>) {
        self.set_result(result);
    }
}

impl<T: 'static> CalledAs<T> {
    /// Runs the body of an async function that never suspends.
    pub fn run(body: impl Future<Output = Completion<T>>) -> Self {
        match pin!(body).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(result) => Self(Outcome::Ended(result)),
            Poll::Pending => unreachable!("the body has no `await`"),
        }
    }

    /// The body of an async function, which suspends as part of `caller` if that awaits the call.
    pub fn suspends<F>(caller: Option<&Coroutine>, body: impl FnOnce(Coroutine) -> F) -> Self
    where
        F: Future<Output = Completion<T>> + 'static,
    {
        let coroutine = caller.cloned().unwrap_or_default();
        let own = caller.is_none().then(|| coroutine.clone());
        let body = Box::pin(Ending::later(body(coroutine), Task::leave));
        Self(Outcome::Suspends { own, body })
    }

    /// What a function returned that isn't async.
    #[must_use]
    pub fn task(task: Task<T>) -> Self {
        Self(Outcome::Task(task))
    }

    /// The promise, for code that doesn't await the call at once.
    pub fn into_task(self) -> Completion<Task<T>> {
        Ok(match self.0 {
            Outcome::Ended(result) => Task::ended(result),
            Outcome::Suspends { own, mut body } => {
                let _depth = Depth::enter()?;
                Task::start_body(own.unwrap_or_default(), |result| {
                    body.as_mut().leave_in(result);
                    here(body)
                })
            }
            Outcome::Task(task) => task,
        })
    }
}

impl<T> fmt::Debug for CalledAs<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CalledAs").finish_non_exhaustive()
    }
}

impl Coroutine {
    /// Awaits such a call.
    pub async fn call_as<T: Clone + 'static>(&self, called: CalledAs<T>) -> Completion<T> {
        match called.0 {
            Outcome::Ended(result) => {
                self.turn().await;
                result
            }
            Outcome::Suspends { mut body, .. } => {
                let result = Cell::new(None);
                body.as_mut().leave_in(NonNull::from(&result));
                let body = here(body);
                // Whatever resumes this one runs that one first. It is dropped before this is.
                self.await_body(body).await?;
                match result.take() {
                    Some(value) => Ok(value),
                    None => unreachable!("the body left it there"),
                }
            }
            Outcome::Task(task) => {
                let awaited = self.task(&task);
                keeping(self, awaited, |links| Variable(&task).report(links)).await
            }
        }
    }
}
