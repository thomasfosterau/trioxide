//! Async functions and generators (ECMA-262 §27.3-27.7).
//!
//! The specification suspends execution contexts. Here a body that can suspend is a Rust
//! future: `yield` and `await` leave what they suspend with in the body's [`Coroutine`] and
//! return `Pending`, and resuming polls the future again with a completion.

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::VecDeque,
    fmt,
    future::{Future, poll_fn, ready},
    pin::{Pin, pin},
    ptr::NonNull,
    rc::Rc,
    task::{self, Context, Poll, Waker},
};

use crate::{
    Abrupt, Call, Completion, Depth, Object, StatementCompletion, Throw, Value,
    builtins::Slots,
    context, create_iter_result_object, error,
    function::too_deep,
    function_result, get_v_at, heap, hooks,
    instance::Links,
    keeping::{Report, Variable, keeping},
    operations::{AsyncIterable, get_async_iterable},
    promise::{self, Capability, Handler, Reaction},
    realm::{Entered, Intrinsics, intrinsics},
    site,
    site::symbol_site,
    task::{Settles, Task},
    to_boolean,
    trace::{Reference, Trace, Tracer},
};

/// The body's side of a suspended function.
#[derive(Debug, Clone, Default)]
pub struct Coroutine(Rc<Channel>);

#[derive(Default)]
struct Channel {
    suspended_with: RefCell<Option<Suspension>>,
    /// Unless it [goes on](Self::goes_on).
    resumed_with: RefCell<Option<StatementCompletion<Value>>>,
    /// Whether the last time it was resumed was with `undefined`, as loops do.
    goes_on: Cell<bool>,
    /// Whether the last time it was resumed was to return.
    is_returning: Cell<bool>,
    /// The body of an async function that the one that suspended called and awaits.
    called: Cell<Option<Body>>,
    /// Once it awaited one. Bodies have the channel, so these are dropped with [`Suspended`].
    calls: Cell<Option<Box<Calls>>>,
    /// While the collector looks into the body: see [`keeping`](crate::keeping()).
    tracer: Cell<Option<NonNull<Tracer<'static>>>>,
    /// The body itself, until it ends. It has the channel too, so [`Suspended`] drops it.
    body: RefCell<Option<Body>>,
    started: Cell<bool>,
    /// The promise of the function, if it is an async one.
    goal: OnceCell<Goal>,
}

impl Channel {
    fn is_traced(&self) -> bool {
        self.tracer.get().is_some()
    }

    fn resume_with(&self, with: StatementCompletion<Value>) {
        self.goes_on.set(false);
        let is_returning = matches!(with, Err(Abrupt::Return(_)));
        self.is_returning.set(is_returning);
        *self.resumed_with.borrow_mut() = Some(with);
    }

    /// The same with `undefined`.
    #[inline]
    fn go_on(&self) {
        self.goes_on.set(true);
        self.is_returning.set(false);
        let mut resumed_with = self.resumed_with.borrow_mut();
        if resumed_with.is_some() {
            *resumed_with = None;
        }
    }
}

impl fmt::Debug for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Channel").finish_non_exhaustive()
    }
}

/// Why a body suspended.
pub(crate) enum Suspension {
    Await(Value),
    /// Like awaiting a primitive value.
    Turn,
    /// Awaiting a promise without an object.
    Task(Rc<dyn Settles>),
    Yield(Value),
    /// A result object passed on by `yield*` as it is.
    YieldResult(Value),
}

impl Suspension {
    fn awaited(self) -> Value {
        match self {
            Self::Await(value) | Self::Yield(value) | Self::YieldResult(value) => value,
            Self::Turn | Self::Task(_) => Value::Undefined,
        }
    }
}

thread_local! {
    /// Whether the body that runs was resumed by a job that does nothing else, and has nothing but
    /// other bodies between it and the job.
    static IS_ALL_OF_JOB: Cell<bool> = const { Cell::new(false) };
    /// How often a body went on at once instead of suspending.
    static SKIPPED: Cell<u32> = const { Cell::new(0) };
}

/// Whether a body that suspended now for something that is ready would be the next to run. Then it
/// makes no difference if it goes on at once, except to hooks, which hear of the promises. Once code
/// changed the async context for what comes after, which one it suspends in matters too.
#[inline]
pub(crate) fn would_go_on() -> bool {
    IS_ALL_OF_JOB.get() && promise::is_idle() && context::is_scoped() && !hooks::hears_promises()
}

/// Goes on at once instead of suspending.
#[inline]
pub(crate) fn skip() {
    SKIPPED.set(SKIPPED.get().wrapping_add(1));
}

/// The async context in which the caller of a body goes on: the one at the end of what the body ran
/// at once.
struct CallerContext {
    /// The one in which the body started, and what [`SKIPPED`] was.
    start: Option<(Value, u32)>,
    known: Option<Value>,
}

impl CallerContext {
    /// For a body that starts now.
    fn new() -> Self {
        Self {
            start: Some((context::async_context(), SKIPPED.get())),
            known: None,
        }
    }

    /// Finds it out, when the body suspended or ended.
    #[inline]
    fn find(&mut self) {
        if let Some((context, skipped)) = self.start.take() {
            // Nothing had ever changed the context when the body should have suspended first.
            self.known = Some(if skipped == SKIPPED.get() {
                context::async_context()
            } else {
                context
            });
        }
    }

    fn enter(&mut self) {
        if let Some(context) = self.known.take() {
            context::restore(context);
        }
    }
}

/// [`Coroutine::suspend_unless`]. Bodies wait in these all the time, so this is no `async fn` made
/// of others, each of which would keep its state and look at it.
struct Suspend<'c, S> {
    coroutine: &'c Coroutine,
    /// Until it suspends.
    start: Option<S>,
}

impl<S> Unpin for Suspend<'_, S> {}

impl<S: FnOnce(&Coroutine) -> Option<Completion>> Future for Suspend<'_, S> {
    type Output = StatementCompletion<Value>;

    #[inline]
    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Self::Output> {
        let coroutine = self.coroutine;
        if let Some(start) = self.start.take() {
            return match start(coroutine) {
                Some(known) => {
                    skip();
                    Poll::Ready(known.map_err(Into::into))
                }
                None => Poll::Pending,
            };
        }
        if coroutine.is_traced() {
            return Poll::Pending;
        }
        Poll::Ready(coroutine.resumed())
    }
}

/// The same as an `await`, which nothing can return from.
struct Await<'c, S>(Suspend<'c, S>);

impl<S: FnOnce(&Coroutine) -> Option<Completion>> Future for Await<'_, S> {
    type Output = Completion;

    #[inline]
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Completion> {
        Pin::new(&mut self.0).poll(cx).map(function_result)
    }
}

impl Coroutine {
    pub(crate) fn suspend(
        &self,
        with: Suspension,
    ) -> impl Future<Output = StatementCompletion<Value>> {
        self.suspend_unless(move |coroutine| {
            coroutine.will_suspend(with);
            None
        })
    }

    /// Suspends for what `start` says to the coroutine, or goes on at once with what it gives.
    fn suspend_unless<S>(&self, start: S) -> Suspend<'_, S>
    where
        S: FnOnce(&Self) -> Option<Completion>,
    {
        Suspend {
            coroutine: self,
            start: Some(start),
        }
    }

    /// The same for an `await`.
    pub(crate) fn await_unless<S>(&self, start: S) -> impl Future<Output = Completion> + Unpin
    where
        S: FnOnce(&Self) -> Option<Completion>,
    {
        Await(self.suspend_unless(start))
    }

    /// If the collector looks into the body, lets `report` tell it what the body refers to.
    #[inline]
    pub(crate) fn report(&self, report: impl Fn(&mut Links<'_, '_>)) {
        if let Some(tracer) = self.0.tracer.get() {
            // SAFETY: `Suspended::trace` keeps it there only while it has the tracer, and one
            // variable is reported after the other.
            report(&mut Links::new(unsafe { &mut *tracer.as_ptr() }));
        }
    }

    /// Whether the collector looks into the body.
    pub(crate) fn is_traced(&self) -> bool {
        self.0.is_traced()
    }

    /// This, for a function that may run as part of the body.
    #[must_use]
    pub fn handle(&self) -> &Self {
        self
    }

    /// Says why the body is about to suspend.
    pub(crate) fn will_suspend(&self, with: Suspension) {
        *self.0.suspended_with.borrow_mut() = Some(with);
    }

    /// What a body yielded that suspended, unless it awaits something.
    fn take_yielded(&self) -> Option<Value> {
        let mut suspended_with = self.0.suspended_with.borrow_mut();
        let Some(Suspension::Yield(value)) = &mut *suspended_with else {
            return None;
        };
        let value = std::mem::take(value);
        *suspended_with = None;
        Some(value)
    }

    /// What the body was resumed with.
    #[inline]
    pub(crate) fn resumed(&self) -> StatementCompletion<Value> {
        if self.0.goes_on.get() {
            return Ok(Value::Undefined);
        }
        let resumed_with = self.0.resumed_with.borrow_mut().take();
        resumed_with.unwrap_or(Ok(Value::Undefined))
    }

    /// One for bodies that never suspend.
    pub fn idle() -> Self {
        thread_local! {
            static IDLE: Coroutine = Coroutine::default();
        }
        IDLE.with(Self::clone)
    }

    /// `Await`.
    pub fn await_value(&self, value: Value) -> impl Future<Output = Completion> {
        self.await_unless(move |coroutine| {
            if would_go_on()
                && let Some(value) = promise::ready_value(&value)
            {
                return Some(Ok(value));
            }
            coroutine.will_suspend(Suspension::Await(value));
            None
        })
    }

    /// Lets the jobs run that are waiting, as awaiting a value does that isn't a promise.
    pub async fn turn(&self) {
        let start = |coroutine: &Self| {
            if would_go_on() {
                return Some(Ok(Value::Undefined));
            }
            coroutine.will_suspend(Suspension::Turn);
            None
        };
        let _ = self.await_unless(start).await;
    }

    /// Awaits a call of an async function that nothing else sees the promise of. Its body then
    /// runs as part of this one. What it returns can't be a promise.
    pub fn call<T, F>(&self, body: F) -> impl Future<Output = Completion<T>>
    where
        F: Future<Output = Completion<T>>,
    {
        Calling {
            caller: self,
            body: Running::new(body),
            result: None,
        }
    }

    /// The same for one that can return anything.
    pub fn call_any<F>(&self, body: F) -> impl Future<Output = Completion>
    where
        F: Future<Output = Completion>,
    {
        CalledAny {
            caller: self,
            body: Running::new(body),
            then: None,
        }
    }

    /// [`call`](Self::call) for a function that may call itself. Only the innermost of its bodies
    /// runs when they go on, however many there are.
    pub fn call_recursive<'c, T: 'c, F>(
        &'c self,
        body: F,
    ) -> impl Future<Output = Completion<T>> + use<'c, T, F>
    where
        F: Future<Output = Completion<T>> + 'c,
    {
        Apart::new(
            self,
            body,
            |result, value| {
                result.set(Some(value));
                Value::Undefined
            },
            |result, _| result.take().unwrap_or_else(|| unreachable!("it ended")),
        )
    }

    /// [`call_any`](Self::call_any) for a function that may call itself.
    pub fn call_any_recursive<'c, F>(
        &'c self,
        body: F,
    ) -> impl Future<Output = Completion> + use<'c, F>
    where
        F: Future<Output = Completion> + 'c,
    {
        Apart::new(self, body, |_, value| value, |_, value| value)
    }

    /// Awaits a call of a function that is a value and may be async.
    pub async fn call_value(&self, called: Called) -> Completion {
        match called.0 {
            Outcome::Value(value) => self.await_value(value).await,
            Outcome::Ended(result @ Ok(Value::Object(_))) => self.call_any(ready(result)).await,
            Outcome::Ended(result) => {
                self.turn().await;
                result
            }
            // Whatever resumes this one runs that one first.
            Outcome::Suspends { body, .. } => self.await_body(body).await,
            Outcome::Task(task) => {
                let awaited = self.task_any(&task);
                keeping(self, awaited, |links| Variable(&task).report(links)).await
            }
        }
    }

    /// Runs `body` in place of this one until that has ended.
    pub(crate) fn await_body(&self, body: Body) -> impl Future<Output = Completion> + Unpin {
        self.await_unless(|coroutine| {
            coroutine.0.called.set(Some(body));
            None
        })
    }

    /// `Yield` in a generator. A `return` completion is what `generator.return()` resumes with.
    #[inline]
    pub fn yield_value(&self, value: Value) -> impl Future<Output = StatementCompletion<Value>> {
        self.suspend(Suspension::Yield(value))
    }

    /// `Yield` in an async generator.
    pub async fn async_yield_value(&self, value: Value) -> StatementCompletion<Value> {
        let value = self.await_value(value).await?;
        match self.suspend(Suspension::Yield(value)).await {
            Err(Abrupt::Return(value)) => Err(Abrupt::Return(self.await_value(value).await?)),
            resumed => resumed,
        }
    }

    /// `yield* iterable`.
    pub async fn yield_delegate(&self, iterable: Value) -> StatementCompletion<Value> {
        if iterable.is_nullish() {
            return Err(crate::not_iterable(&iterable, "").into());
        }
        let method = get_v_at(&iterable, symbol_site!(iterator))?;
        if method.as_callable().is_none() {
            return Err(crate::not_iterable(&iterable, "").into());
        }
        let iterator = crate::get_iterator_from_method(&iterable, &method)?;
        drop((iterable, method));
        self.delegate(&iterator, false).await
    }

    /// `Yield` in a generator that only loops get values of, as [`Generation::step_into`] does. They
    /// are of the type that the program gives them.
    #[inline]
    pub fn yield_into<T>(
        &self,
        yields: &Yields<T>,
        value: T,
    ) -> impl Future<Output = StatementCompletion<Value>> + use<'_, T> {
        yields.0.set(Some(value));
        self.suspend(Suspension::Turn)
    }

    /// `Yield` in an async generator that only an [`AsyncGeneration`] goes through. The value can't be
    /// a promise.
    pub async fn async_yield_into<T>(
        &self,
        yields: &Yields<T>,
        value: T,
    ) -> StatementCompletion<Value> {
        self.turn().await;
        yields.0.set(Some(value));
        let resumed = self.suspend(Suspension::Yield(Value::Undefined)).await;
        if let Err(Abrupt::Return(_)) = &resumed {
            self.turn().await;
        }
        resumed
    }

    /// `yield*` of a call of a generator function, whose code runs as part of the generator that
    /// this is of.
    pub fn delegate_to<F>(&self, body: F) -> impl Future<Output = StatementCompletion<Value>>
    where
        F: Future<Output = StatementCompletion<Value>>,
    {
        Delegated {
            caller: self,
            body,
            is_started: false,
        }
    }

    /// The same in an async generator, for a call of an async generator function.
    pub fn async_delegate_to<F>(&self, body: F) -> impl Future<Output = StatementCompletion<Value>>
    where
        F: Future<Output = StatementCompletion<Value>>,
    {
        AsyncDelegated {
            coroutine: self,
            body,
            delegation: Delegation::GoOn(Ok(Value::Undefined)),
            is_returning: false,
            context: CallerContext::new(),
        }
    }

    /// `yield*` of a list, `Map` or `Set`, or of an iterator of one, whose `items` these are.
    pub async fn yield_values(
        &self,
        items: impl Iterator<Item = Value>,
    ) -> StatementCompletion<Value> {
        for item in items {
            only_returned(self.suspend(Suspension::Yield(item)).await)?;
        }
        Ok(Value::Undefined)
    }

    /// The same in a generator that yields as [`yield_into`](Self::yield_into) does.
    pub async fn yield_items<T>(
        &self,
        yields: &Yields<T>,
        items: impl Iterator<Item = T>,
    ) -> StatementCompletion<Value> {
        for item in items {
            yields.0.set(Some(item));
            only_returned(self.suspend(Suspension::Turn).await)?;
        }
        Ok(Value::Undefined)
    }

    /// The same as [`yield_values`](Self::yield_values) in an async generator.
    pub fn async_yield_values(
        &self,
        mut items: impl Iterator<Item = Value>,
    ) -> impl Future<Output = StatementCompletion<Value>> {
        self.async_yield_each(move || Ok(items.next()))
    }

    /// The same in an async generator that yields as [`async_yield_into`](Self::async_yield_into)
    /// does.
    pub fn async_yield_items<T>(
        &self,
        yields: &Yields<T>,
        mut items: impl Iterator<Item = T>,
    ) -> impl Future<Output = StatementCompletion<Value>> {
        self.async_yield_each(move || {
            Ok(items.next().map(|item| {
                yields.0.set(Some(item));
                Value::Undefined
            }))
        })
    }

    /// Yields what `next` gives as `yield*` does in an async generator with a sync iterator that has
    /// only `next`: that waits for each value, and then for the promise of
    /// `%AsyncFromSyncIteratorPrototype%.next()`.
    async fn async_yield_each(
        &self,
        mut next: impl FnMut() -> Completion<Option<Value>>,
    ) -> StatementCompletion<Value> {
        loop {
            let next = match next() {
                Ok(next) => next,
                Err(throw) => {
                    self.turn().await;
                    return Err(throw.into());
                }
            };
            let is_done = next.is_none();
            let settled = self.await_value(next.unwrap_or_default()).await;
            self.turn().await;
            let value = settled?;
            if is_done {
                return Ok(Value::Undefined);
            }
            let received = match self.suspend(Suspension::Yield(value)).await {
                Ok(_) => continue,
                Err(Abrupt::Return(value)) => match self.await_value(value).await {
                    Ok(value) => Err(Abrupt::Return(value)),
                    Err(throw) => Err(throw.into()),
                },
                thrown => thrown,
            };
            self.turn().await;
            return only_returned(received);
        }
    }

    /// `yield* iterable` in an async generator.
    pub async fn async_yield_delegate(&self, iterable: Value) -> StatementCompletion<Value> {
        let found = get_async_iterable(&iterable)?;
        drop(iterable);
        match found {
            AsyncIterable::Iterator(iterator) => self.delegate(&iterator, true).await,
            AsyncIterable::Array(array) => {
                let array = RefCell::new(array);
                let next = || array.borrow_mut().step_value();
                let report = |links: &mut Links<'_, '_>| array.borrow().report(links);
                keeping(self, self.async_yield_each(next), report).await
            }
        }
    }

    fn delegate(
        &self,
        iterator: &crate::Iterator,
        is_async: bool,
    ) -> impl Future<Output = StatementCompletion<Value>> {
        let report = |links: &mut Links<'_, '_>| iterator.report(links);
        keeping(self, self.delegate_steps(iterator, is_async), report)
    }

    async fn delegate_steps(
        &self,
        iterator: &crate::Iterator,
        is_async: bool,
    ) -> StatementCompletion<Value> {
        let settle = async |result: Value| -> StatementCompletion<Value> {
            let result = if is_async {
                self.await_value(result).await?
            } else {
                result
            };
            if matches!(result, Value::Object(_)) {
                Ok(result)
            } else {
                Err(crate::not_an_object(&result).into())
            }
        };
        let target = &iterator.iterator;
        let mut received = Ok(Value::Undefined);
        loop {
            let (result, returning) = match received {
                Ok(value) => (settle(iterator.call_next(&[value])?).await?, false),
                Err(Abrupt::Throw(value)) => {
                    let method = crate::get_method_at(target, site!("throw"))?;
                    if method.is_undefined() {
                        if let Some(closing) = iterator.call_return()? {
                            settle(closing).await?;
                        }
                        return Err(no_throw_method().into());
                    }
                    (
                        settle(crate::call(&method, target, &[value])?).await?,
                        false,
                    )
                }
                Err(Abrupt::Return(value)) => {
                    let method = crate::get_method_at(target, site!("return"))?;
                    if method.is_undefined() {
                        let value = if is_async {
                            self.await_value(value).await?
                        } else {
                            value
                        };
                        return Err(Abrupt::Return(value));
                    }
                    (settle(crate::call(&method, target, &[value])?).await?, true)
                }
                Err(abrupt) => return Err(abrupt),
            };
            if to_boolean(&get_v_at(&result, site!("done"))?) {
                let value = get_v_at(&result, site!("value"))?;
                return if returning {
                    Err(Abrupt::Return(value))
                } else {
                    Ok(value)
                };
            }
            received = if is_async {
                let value = get_v_at(&result, site!("value"))?;
                match self.suspend(Suspension::Yield(value)).await {
                    Err(Abrupt::Return(value)) => match self.await_value(value).await {
                        Ok(value) => Err(Abrupt::Return(value)),
                        Err(throw) => Err(throw.into()),
                    },
                    resumed => resumed,
                }
            } else {
                self.suspend(Suspension::YieldResult(result)).await
            };
        }
    }
}

/// What a `yield*` does with how it was resumed, if the iterator has neither `return` nor `throw`.
fn only_returned(received: StatementCompletion<Value>) -> StatementCompletion<Value> {
    match received {
        Err(Abrupt::Throw(_)) => Err(no_throw_method().into()),
        received => received,
    }
}

fn no_throw_method() -> Throw {
    error::type_error("The iterator does not provide a 'throw' method")
}

/// How deep bodies that can suspend may be nested in each other: about as deep as Node's default
/// stack allows. Going on with the innermost one goes through all of them, so with as many as the
/// stack has room for that would take minutes.
const MAX_NESTED: u32 = 9000;

thread_local!(static NESTED: Cell<u32> = const { Cell::new(0) });

/// Such a body, while it runs.
struct Nested(());

impl Nested {
    fn enter() -> Completion<Self> {
        let depth = NESTED.get();
        if depth >= MAX_NESTED {
            return Err(too_deep());
        }
        NESTED.set(depth + 1);
        Ok(Self(()))
    }
}

impl Drop for Nested {
    fn drop(&mut self) {
        NESTED.set(NESTED.get() - 1);
    }
}

/// The body of an async function that runs as part of its caller's.
///
/// This and what uses it aren't `async fn`s, as those have room for a future that they are given
/// twice: as a parameter and where they await it. A call in a call in a call would take many times
/// the space of the innermost, all of which is copied when it starts.
struct Running<F> {
    body: F,
    context: CallerContext,
}

impl<F> Running<F> {
    fn new(body: F) -> Self {
        Self {
            body,
            context: CallerContext::new(),
        }
    }

    /// What the body gives, once it ended, and the caller's context.
    fn poll<T>(
        self: Pin<&mut Self>,
        caller: &Coroutine,
        cx: &mut Context<'_>,
    ) -> Poll<(Completion<T>, &mut CallerContext)>
    where
        F: Future<Output = Completion<T>>,
    {
        // SAFETY: nothing moves the body, which stays pinned with this.
        let (body, context) = unsafe {
            let this = self.get_unchecked_mut();
            (Pin::new_unchecked(&mut this.body), &mut this.context)
        };
        if caller.0.is_traced() {
            let _pending = body.poll(cx);
            return Poll::Pending;
        }
        let polled = match Nested::enter() {
            Ok(_depth) => body.poll(cx),
            Err(throw) => Poll::Ready(Err(throw)),
        };
        context.find();
        polled.map(|result| (result, context))
    }
}

/// [`Coroutine::delegate_to`].
struct Delegated<'c, F> {
    caller: &'c Coroutine,
    body: F,
    is_started: bool,
}

impl<F: Future<Output = StatementCompletion<Value>>> Future for Delegated<'_, F> {
    type Output = StatementCompletion<Value>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        // SAFETY: nothing moves the body, which stays pinned with this.
        let (caller, body, is_started) = unsafe {
            let this = self.get_unchecked_mut();
            (
                this.caller,
                Pin::new_unchecked(&mut this.body),
                &mut this.is_started,
            )
        };
        if caller.0.is_traced() {
            return body.poll(cx);
        }
        let was_resumed = std::mem::replace(is_started, true);
        let _depth = Nested::enter()?;
        let result = task::ready!(body.poll(cx));
        // What ends because it was told to return ends its caller too.
        Poll::Ready(match result {
            Ok(value) if was_resumed && caller.0.is_returning.get() => Err(Abrupt::Return(value)),
            result => result,
        })
    }
}

/// [`Coroutine::async_delegate_to`].
struct AsyncDelegated<'c, F> {
    coroutine: &'c Coroutine,
    body: F,
    delegation: Delegation,
    /// Whether the body goes on to return.
    is_returning: bool,
    context: CallerContext,
}

/// What a [`AsyncDelegated`] does next.
enum Delegation {
    /// Resumes the body.
    GoOn(StatementCompletion<Value>),
    /// The body awaits something.
    Awaiting,
    /// The body yielded this, which the caller yields too, once the jobs ran that are waiting.
    Yields(Value),
    /// The caller yielded.
    Yielded,
    /// The caller awaits what it was told to return.
    Returns,
    /// The body ended with this, and the caller goes on once those jobs ran.
    Ends(Completion),
}

impl<F: Future<Output = StatementCompletion<Value>>> Future for AsyncDelegated<'_, F> {
    type Output = StatementCompletion<Value>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        // SAFETY: nothing moves the body, which stays pinned with this.
        let this = unsafe { self.get_unchecked_mut() };
        // SAFETY: as above.
        let mut body = unsafe { Pin::new_unchecked(&mut this.body) };
        let coroutine = this.coroutine;
        if coroutine.is_traced() {
            return match &this.delegation {
                Delegation::Ends(_) => Poll::Pending,
                _ => body.poll(cx),
            };
        }
        loop {
            match std::mem::replace(&mut this.delegation, Delegation::Awaiting) {
                Delegation::GoOn(with) => {
                    this.is_returning = matches!(with, Err(Abrupt::Return(_)));
                    this.context = CallerContext::new();
                    coroutine.0.resume_with(with);
                }
                Delegation::Awaiting => {}
                Delegation::Yields(value) => {
                    let _ = coroutine.resumed();
                    this.delegation = Delegation::Yielded;
                    coroutine.will_suspend(Suspension::Yield(value));
                    return Poll::Pending;
                }
                Delegation::Yielded => {
                    let with = coroutine.resumed();
                    let Err(Abrupt::Return(value)) = with else {
                        this.delegation = Delegation::GoOn(with);
                        continue;
                    };
                    if would_go_on()
                        && let Some(value) = promise::ready_value(&value)
                    {
                        skip();
                        this.delegation = Delegation::GoOn(Err(Abrupt::Return(value)));
                        continue;
                    }
                    this.delegation = Delegation::Returns;
                    coroutine.will_suspend(Suspension::Await(value));
                    return Poll::Pending;
                }
                Delegation::Returns => {
                    let settled = coroutine.resumed();
                    let with = settled.and_then(|value| Err(Abrupt::Return(value)));
                    this.delegation = Delegation::GoOn(with);
                    continue;
                }
                Delegation::Ends(ended) => {
                    let _ = coroutine.resumed();
                    return Poll::Ready(match ended {
                        Ok(value) if this.is_returning => Err(Abrupt::Return(value)),
                        ended => ended.map_err(Into::into),
                    });
                }
            }
            let polled = match Nested::enter() {
                Ok(_depth) => body.as_mut().poll(cx),
                Err(throw) => Poll::Ready(Err(throw.into())),
            };
            this.context.find();
            this.delegation = match polled {
                Poll::Ready(ended) => Delegation::Ends(function_result(ended)),
                Poll::Pending => match coroutine.take_yielded() {
                    Some(value) => Delegation::Yields(value),
                    None => return Poll::Pending,
                },
            };
            this.context.enter();
            if would_go_on() {
                skip();
            } else {
                coroutine.will_suspend(Suspension::Turn);
                return Poll::Pending;
            }
        }
    }
}

/// Where a generator puts what it yields, for a loop to take.
pub struct Yields<T>(Cell<Option<T>>);

impl<T> fmt::Debug for Yields<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Yields").finish_non_exhaustive()
    }
}

impl<T> Default for Yields<T> {
    fn default() -> Self {
        Self(Cell::new(None))
    }
}

/// The code of a generator that a loop goes through and nothing else sees, so that it needs no
/// object. It has the methods of [`Iterator`](crate::Iterator) that loops use.
#[derive(Debug)]
pub struct Generation<'c, F: Future<Output = StatementCompletion<Value>>> {
    coroutine: &'c Coroutine,
    body: Pin<&'c mut F>,
    is_done: bool,
    /// Whether an error that leaves the loop closes this by dropping it.
    closes: bool,
}

impl<'c, F: Future<Output = StatementCompletion<Value>>> Generation<'c, F> {
    /// One for a loop that closes it itself, also when an error leaves the loop.
    pub fn new(coroutine: &'c Coroutine, body: Pin<&'c mut F>) -> Self {
        Self {
            coroutine,
            body,
            is_done: false,
            closes: true,
        }
    }

    /// One for a loop with `await` or `yield`, which may never go on. It uses
    /// [`close_after`](Self::close_after).
    pub fn suspending(coroutine: &'c Coroutine, body: Pin<&'c mut F>) -> Self {
        let mut generation = Self::new(coroutine, body);
        generation.closes = false;
        generation
    }

    /// The next value, or `None` when it is done.
    pub fn step_value(&mut self) -> Completion<Option<Value>> {
        if !self.go_on()? {
            return Ok(None);
        }
        match self.coroutine.0.suspended_with.take() {
            Some(Suspension::Yield(value)) => Ok(Some(value)),
            Some(Suspension::YieldResult(result)) => {
                let is_done =
                    get_v_at(&result, site!("done")).inspect_err(|_| self.is_done = true)?;
                self.is_done = to_boolean(&is_done);
                if self.is_done {
                    return Ok(None);
                }
                let value = get_v_at(&result, site!("value"));
                self.is_done = value.is_err();
                value.map(Some)
            }
            Some(Suspension::Await(_) | Suspension::Turn | Suspension::Task(_)) | None => {
                unreachable!("generators can't await")
            }
        }
    }

    /// The next value of a generator that [yields into](Coroutine::yield_into) `yields`.
    pub fn step_into<T>(&mut self, yields: &Yields<T>) -> Completion<Option<T>> {
        Ok(if self.go_on()? { yields.0.take() } else { None })
    }

    /// The same as [`step_value`](Self::step_value) for a value that is only taken apart, as
    /// [`Iterator::step_elements`](crate::Iterator::step_elements) does.
    pub fn step_elements<const N: usize>(&mut self) -> Completion<Option<[Value; N]>> {
        let value = self.step_value()?;
        value.map(|it| crate::take_elements(&it)).transpose()
    }

    /// Goes on with `undefined`. Whether it suspended again.
    #[inline]
    fn go_on(&mut self) -> Completion<bool> {
        if self.is_done {
            return Ok(false);
        }
        self.coroutine.0.go_on();
        self.run()
    }

    #[inline]
    fn run(&mut self) -> Completion<bool> {
        let _depth = Depth::enter()?;
        // Until it suspends, for an error to leave it done.
        self.is_done = true;
        let body = self.body.as_mut();
        if let Poll::Ready(ended) = body.poll(&mut Context::from_waker(Waker::noop())) {
            function_result(ended)?;
            return Ok(false);
        }
        self.is_done = false;
        Ok(true)
    }

    /// `IteratorClose` with a normal, `break` or `return` completion; nothing once it is done.
    pub fn close(&mut self) -> Completion<()> {
        if self.is_done {
            return Ok(());
        }
        let channel = &self.coroutine.0;
        channel.resume_with(Err(Abrupt::Return(Value::Undefined)));
        let result = self.run();
        self.is_done = true;
        // What it yielded in a `finally` block.
        channel.suspended_with.take();
        result.map(drop)
    }

    /// Ends one iteration whose body completed with `completion`, and closes this if the loop is
    /// left.
    pub fn close_after(&mut self, completion: StatementCompletion) -> StatementCompletion {
        match completion {
            Ok(()) => Ok(()),
            Err(Abrupt::Throw(value)) => {
                let _ = self.close();
                Err(Abrupt::Throw(value))
            }
            Err(abrupt) => {
                self.close()?;
                Err(abrupt)
            }
        }
    }
}

/// The code of an async generator that a `for await` goes through and nothing else sees, so that it
/// needs no object. It suspends together with that of the loop.
pub struct AsyncGeneration<'c, F> {
    coroutine: &'c Coroutine,
    /// Unless it runs.
    body: Cell<Option<Pin<&'c mut F>>>,
}

impl<F> fmt::Debug for AsyncGeneration<'_, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AsyncGeneration").finish_non_exhaustive()
    }
}

impl<'c, F: Future<Output = StatementCompletion<Value>>> AsyncGeneration<'c, F> {
    /// One for a `body` that suspends with `coroutine`, which is that of the loop.
    pub fn new(coroutine: &'c Coroutine, body: Pin<&'c mut F>) -> Self {
        Self {
            coroutine,
            body: Cell::new(Some(body)),
        }
    }

    /// The next value, or `None` when it is done.
    pub fn step_value(&self) -> impl Future<Output = Completion<Option<Value>>> {
        self.resume(Ok(Value::Undefined), Some)
    }

    /// The next value of one that [yields into](Coroutine::async_yield_into) `yields`.
    pub fn step_into<T>(&self, yields: &Yields<T>) -> impl Future<Output = Completion<Option<T>>> {
        self.resume(Ok(Value::Undefined), |_| yields.0.take())
    }

    /// Goes on with the body until it yields again or ends, and lets the jobs run that are waiting,
    /// as awaiting the promise of `next()` does.
    fn resume<T, G: Fn(Value) -> Option<T>>(
        &self,
        with: StatementCompletion<Value>,
        take: G,
    ) -> AsyncStep<'_, 'c, F, T, G> {
        AsyncStep {
            generation: self,
            with: Some(with),
            take,
            context: CallerContext::new(),
            ended: None,
        }
    }

    /// Ends one iteration whose body completed with `completion`, and closes this if the loop is
    /// left: `AsyncIteratorClose`.
    pub async fn close_after_async(
        &self,
        _: &Coroutine,
        completion: StatementCompletion,
    ) -> StatementCompletion {
        let Err(abrupt) = completion else {
            return Ok(());
        };
        let closed = self.resume(Err(Abrupt::Return(Value::Undefined)), Some);
        match (abrupt, closed.await) {
            (Abrupt::Throw(value), _) => Err(Abrupt::Throw(value)),
            (_, Err(throw)) => Err(throw.into()),
            (abrupt, Ok(_)) => Err(abrupt),
        }
    }
}

impl<F: Future<Output = StatementCompletion<Value>>> Report
    for Variable<'_, AsyncGeneration<'_, F>>
{
    fn report(&self, links: &mut Links<'_, '_>) {
        let Some(mut body) = self.0.body.take() else {
            return;
        };
        let tracer = &self.0.coroutine.0.tracer;
        let outer = tracer.replace(Some(NonNull::from(links.tracer()).cast()));
        let polled = body.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        debug_assert!(polled.is_pending(), "a suspended body stays suspended");
        tracer.set(outer);
        self.0.body.set(Some(body));
    }
}

/// [`AsyncGeneration::resume`].
struct AsyncStep<'g, 'c, F, T, G> {
    generation: &'g AsyncGeneration<'c, F>,
    /// Until it starts.
    with: Option<StatementCompletion<Value>>,
    /// What to do with what the body yields.
    take: G,
    context: CallerContext,
    /// Once the body has yielded or ended.
    ended: Option<Completion<Option<T>>>,
}

impl<F, T, G> Unpin for AsyncStep<'_, '_, F, T, G> {}

impl<F, T, G> Future for AsyncStep<'_, '_, F, T, G>
where
    F: Future<Output = StatementCompletion<Value>>,
    G: Fn(Value) -> Option<T>,
{
    type Output = Completion<Option<T>>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let generation = self.generation;
        let coroutine = generation.coroutine;
        if coroutine.is_traced() {
            return Poll::Pending;
        }
        if let Some(ended) = self.ended.take() {
            let _ = coroutine.resumed();
            return Poll::Ready(ended);
        }
        if let Some(with) = self.with.take() {
            coroutine.0.resume_with(with);
        }
        let Some(mut body) = generation.body.take() else {
            unreachable!("a loop is left once its generator ended");
        };
        let polled = match Nested::enter() {
            Ok(_depth) => body.as_mut().poll(cx),
            Err(throw) => Poll::Ready(Err(throw.into())),
        };
        self.context.find();
        let ended = match polled {
            Poll::Ready(ended) => function_result(ended).map(|_| None),
            Poll::Pending => {
                generation.body.set(Some(body));
                let Some(value) = coroutine.take_yielded() else {
                    return Poll::Pending;
                };
                Ok((self.take)(value))
            }
        };
        self.context.enter();
        if would_go_on() {
            skip();
            return Poll::Ready(ended);
        }
        self.ended = Some(ended);
        coroutine.will_suspend(Suspension::Turn);
        Poll::Pending
    }
}

/// All that the code of a generator yields, for a use of it like that of a [`Generation`].
pub fn generated(
    coroutine: &Coroutine,
    body: impl Future<Output = StatementCompletion<Value>>,
) -> Completion<Vec<Value>> {
    let body = pin!(body);
    let mut generation = Generation::new(coroutine, body);
    let mut values = Vec::new();
    while let Some(value) = generation.step_value()? {
        values.push(value);
    }
    Ok(values)
}

/// The same with values that `next` gets, each converted with `convert`.
pub fn generated_as<F, T, U>(
    coroutine: &Coroutine,
    body: F,
    next: impl Fn(&mut Generation<'_, F>) -> Completion<Option<T>>,
    convert: impl Fn(T) -> Completion<U>,
) -> Completion<Vec<U>>
where
    F: Future<Output = StatementCompletion<Value>>,
{
    let body = pin!(body);
    let mut generation = Generation::new(coroutine, body);
    let mut values = Vec::new();
    while let Some(value) = next(&mut generation)? {
        values.push(convert(value)?);
    }
    Ok(values)
}

impl<F: Future<Output = StatementCompletion<Value>>> Drop for Generation<'_, F> {
    fn drop(&mut self) {
        if self.closes {
            let _ = self.close();
        }
    }
}

/// [`Coroutine::call`].
struct Calling<'c, T, F> {
    caller: &'c Coroutine,
    body: Running<F>,
    /// Once the body has ended.
    result: Option<Completion<T>>,
}

impl<T, F: Future<Output = Completion<T>>> Future for Calling<'_, T, F> {
    type Output = Completion<T>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Completion<T>> {
        // SAFETY: nothing moves the body, which stays pinned with this.
        let (caller, body, result) = unsafe {
            let this = self.get_unchecked_mut();
            (
                this.caller,
                Pin::new_unchecked(&mut this.body),
                &mut this.result,
            )
        };
        if result.is_some() && caller.0.is_traced() {
            return Poll::Pending;
        }
        if let Some(result) = result.take() {
            let _ = caller.resumed();
            return Poll::Ready(result);
        }
        let (ended, context) = task::ready!(body.poll(caller, cx));
        context.enter();
        if would_go_on() {
            skip();
            return Poll::Ready(ended);
        }
        *result = Some(ended);
        caller.will_suspend(Suspension::Turn);
        Poll::Pending
    }
}

/// A call whose body isn't part of the caller's but the next of its [`Calls`].
struct Apart<'c, T, F> {
    caller: &'c Coroutine,
    /// Until it starts.
    body: Option<Pin<Box<Ending<T, F>>>>,
    /// Where the body puts what it returns.
    result: Cell<Option<T>>,
    returned: fn(&Cell<Option<T>>, Value) -> T,
}

/// Such a body.
pub(crate) struct Ending<T, F> {
    body: F,
    /// The caller's, once this starts.
    result: Option<NonNull<Cell<Option<T>>>>,
    /// Leaves the result there, or gives it to be awaited if that could be a promise.
    leave: fn(&Cell<Option<T>>, T) -> Value,
}

impl<T, F> Ending<T, F> {
    /// One that leaves what `body` returns in `result`.
    ///
    /// # Safety
    ///
    /// The result has to be there whenever this is polled.
    pub(crate) unsafe fn new(
        body: F,
        result: NonNull<Cell<Option<T>>>,
        leave: fn(&Cell<Option<T>>, T) -> Value,
    ) -> Self {
        Self {
            body,
            result: Some(result),
            leave,
        }
    }

    /// One whose caller [sets](Self::set_result) where that is before it starts.
    pub(crate) fn later(body: F, leave: fn(&Cell<Option<T>>, T) -> Value) -> Self {
        Self {
            body,
            result: None,
            leave,
        }
    }

    /// The result has to be there whenever this is polled.
    pub(crate) fn set_result(self: Pin<&mut Self>, result: NonNull<Cell<Option<T>>>) {
        // SAFETY: this doesn't move the body.
        unsafe { self.get_unchecked_mut() }.result = Some(result);
    }
}

impl<'c, T: 'c, F: Future<Output = Completion<T>> + 'c> Apart<'c, T, F> {
    fn new(
        caller: &'c Coroutine,
        body: F,
        leave: fn(&Cell<Option<T>>, T) -> Value,
        returned: fn(&Cell<Option<T>>, Value) -> T,
    ) -> Self {
        Self {
            caller,
            body: Some(Box::pin(Ending::later(body, leave))),
            result: Cell::new(None),
            returned,
        }
    }
}

impl<'c, T: 'c, F: Future<Output = Completion<T>> + 'c> Future for Apart<'c, T, F> {
    type Output = Completion<T>;

    fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Completion<T>> {
        // SAFETY: the box can move, and nothing moves the result, which the body refers to.
        let this = unsafe { self.get_unchecked_mut() };
        let channel = &*this.caller.0;
        let Some(mut body) = this.body.take() else {
            if channel.is_traced() {
                return Poll::Pending;
            }
            let resumed = function_result(this.caller.resumed());
            return Poll::Ready(resumed.map(|value| (this.returned)(&this.result, value)));
        };
        body.as_mut().set_result(NonNull::from(&this.result));
        let body: Pin<Box<dyn Future<Output = StatementCompletion<Value>> + 'c>> = body;
        // SAFETY: the body borrows from its caller, which stays where it is until the body is
        // dropped: it goes on only when the body has ended, and [`Calls`] and what has them drop
        // each body before its caller.
        let body =
            unsafe { std::mem::transmute::<Pin<Box<dyn Future<Output = _> + 'c>>, Body>(body) };
        channel.called.set(Some(here(body)));
        Poll::Pending
    }
}

impl<T, F: Future<Output = Completion<T>>> Future for Ending<T, F> {
    type Output = StatementCompletion<Value>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        // SAFETY: nothing moves the body, which stays pinned with this.
        let (body, result, leave) = unsafe {
            let this = self.get_unchecked_mut();
            (Pin::new_unchecked(&mut this.body), this.result, this.leave)
        };
        let value = task::ready!(body.poll(cx))?;
        let Some(result) = result else {
            unreachable!("the caller sets it first");
        };
        // SAFETY: the caller waits where it is until this has ended.
        Poll::Ready(Ok(leave(unsafe { result.as_ref() }, value)))
    }
}

/// What a call of a function without an object gives, if some functions of its kind are async. The
/// caller awaits it or makes a promise of it at once.
pub struct Called(Outcome);

enum Outcome {
    /// What a function that isn't async returned.
    Value(Value),
    /// How an async function ended that never suspends.
    Ended(Completion),
    /// The body of an async function, which hasn't started. `own` is its coroutine if that isn't
    /// the caller's.
    Suspends { own: Option<Coroutine>, body: Body },
    /// The promise that a function returned which isn't async.
    Task(Task<Value>),
}

impl Called {
    /// What a function that isn't async returned.
    #[must_use]
    pub fn value(value: Value) -> Self {
        Self(Outcome::Value(value))
    }

    /// Runs the body of an async function that never suspends.
    pub fn run(body: impl Future<Output = Completion>) -> Self {
        match pin!(body).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(result) => Self(Outcome::Ended(result)),
            Poll::Pending => unreachable!("the body has no `await`"),
        }
    }

    /// The body of an async function, which suspends as part of `caller` if that awaits the call.
    pub fn suspends<F>(caller: Option<&Coroutine>, body: impl FnOnce(Coroutine) -> F) -> Self
    where
        F: Future<Output = StatementCompletion<Value>> + 'static,
    {
        let coroutine = caller.cloned().unwrap_or_default();
        let own = caller.is_none().then(|| coroutine.clone());
        let body = boxed(|| body(coroutine));
        Self(Outcome::Suspends { own, body })
    }

    /// What the call returns, which is a promise if the function is async.
    pub fn returned(self) -> Completion {
        match self.0 {
            Outcome::Value(value) => Ok(value),
            Outcome::Ended(result) => async_function_run(ready(result)),
            Outcome::Suspends { own, body } => {
                let _depth = Depth::enter()?;
                Ok(start(Suspended::of(own.unwrap_or_default(), body)))
            }
            Outcome::Task(task) => Ok(task.object_any()),
        }
    }

    /// What a function returned that isn't async.
    #[must_use]
    pub fn task(task: Task<Value>) -> Self {
        Self(Outcome::Task(task))
    }

    /// The promise, for a `Promise.all` or something else that awaits it later.
    pub fn into_task(self) -> Completion<Task<Value>> {
        Ok(match self.0 {
            Outcome::Value(value) => Task::given(value),
            Outcome::Ended(result) => Task::run_any(ready(result)),
            Outcome::Suspends { own, body } => {
                let _depth = Depth::enter()?;
                Task::start_body(own.unwrap_or_default(), |_| body)
            }
            Outcome::Task(task) => task,
        })
    }
}

impl fmt::Debug for Called {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Called").finish_non_exhaustive()
    }
}

/// [`Coroutine::call_any`].
struct CalledAny<'c, F> {
    caller: &'c Coroutine,
    body: Running<F>,
    /// Once the body has ended.
    then: Option<Then>,
}

/// What a [`CalledAny`] does when it goes on.
enum Then {
    Return(Completion),
    /// Returns what it awaited.
    ReturnAwaited,
}

impl<F: Future<Output = Completion>> Future for CalledAny<'_, F> {
    type Output = Completion;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Completion> {
        // SAFETY: nothing moves the body, which stays pinned with this.
        let (caller, body, then) = unsafe {
            let this = self.get_unchecked_mut();
            (
                this.caller,
                Pin::new_unchecked(&mut this.body),
                &mut this.then,
            )
        };
        if then.is_some() && caller.0.is_traced() {
            return Poll::Pending;
        }
        if let Some(then) = then.take() {
            let awaited = caller.resumed();
            return Poll::Ready(match then {
                Then::Return(result) => result,
                Then::ReturnAwaited => function_result(awaited),
            });
        }
        let (ended, context) = task::ready!(body.poll(caller, cx));
        if let Ok(value @ Value::Object(_)) = ended {
            // It could be a promise, or something else with a method `then`.
            let promise = promise::new_promise();
            promise::resolve_promise(&promise, value);
            context.enter();
            let promise = promise.into();
            if would_go_on()
                && let Some(value) = promise::ready_value(&promise)
            {
                skip();
                return Poll::Ready(Ok(value));
            }
            *then = Some(Then::ReturnAwaited);
            caller.will_suspend(Suspension::Await(promise));
        } else {
            context.enter();
            if would_go_on() {
                skip();
                return Poll::Ready(ended);
            }
            *then = Some(Then::Return(ended));
            caller.will_suspend(Suspension::Turn);
        }
        Poll::Pending
    }
}

/// A body that runs in a realm other than the thread's first.
#[cold]
fn in_realm(
    realm: &'static Intrinsics,
    body: impl Future<Output = StatementCompletion<Value>> + 'static,
) -> Body {
    let mut body = Box::pin(body);
    Box::pin(poll_fn(move |cx| {
        let _entered = Entered::new(realm);
        body.as_mut().poll(cx)
    }))
}

/// A body that goes on in the realm that it starts in.
pub(crate) fn here(body: Body) -> Body {
    let realm = intrinsics();
    if realm.is_first() {
        body
    } else {
        in_realm(realm, body)
    }
}

pub(crate) type Body = Pin<Box<dyn Future<Output = StatementCompletion<Value>>>>;

/// Puts a body on the heap.
fn boxed<F>(body: impl FnOnce() -> F) -> Body
where
    F: Future<Output = StatementCompletion<Value>> + 'static,
{
    let realm = intrinsics();
    if !realm.is_first() {
        return in_realm(realm, body());
    }
    // Made where it stays, as `Box::pin` would copy it there, with the room for all that it needs
    // later.
    let mut place = Box::<F>::new_uninit();
    place.write(body());
    // SAFETY: it was just written.
    Box::into_pin(unsafe { place.assume_init() })
}

/// A function body that can suspend, and its state, all of it in its channel.
pub(crate) struct Suspended(Coroutine);

impl fmt::Debug for Suspended {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Suspended").finish_non_exhaustive()
    }
}

impl Drop for Suspended {
    fn drop(&mut self) {
        let channel = &*self.0.0;
        if let Some(calls) = channel.calls.take() {
            drop(calls);
        }
        // Nothing runs it now, as that has this.
        let body = channel.body.take();
        drop(body);
    }
}

impl Trace for Suspended {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        // One that runs is in use.
        let channel = &*self.0.0;
        let Ok(mut own) = channel.body.try_borrow_mut() else {
            return;
        };
        if tracer.is_clearing() {
            // Those that others called may borrow from them.
            drop(channel.calls.take());
            let body = own.take();
            drop(own);
            drop(body);
            return;
        }
        // Polling one that didn't start would start it.
        if !channel.started.get() {
            return;
        }
        let mut calls = channel.calls.take();
        channel.tracer.set(Some(NonNull::from(&mut *tracer).cast()));
        let frames = calls.iter_mut().flat_map(|it| &mut it.frames);
        for body in own.iter_mut().chain(frames.map(|it| &mut it.body)) {
            let polled = body.as_mut().poll(&mut Context::from_waker(Waker::noop()));
            debug_assert!(polled.is_pending(), "a suspended body stays suspended");
        }
        channel.tracer.set(None);
        if let Some(calls) = &calls {
            for frame in &calls.frames {
                if let Some((context, _)) = &frame.context.start {
                    context.trace(tracer);
                }
                frame.context.known.trace(tracer);
            }
            calls.result.trace(tracer);
        }
        channel.calls.set(calls);
    }
}

/// The bodies that one [awaits](Coroutine::call_value).
#[derive(Default)]
struct Calls {
    /// Each is called by the one before. Only the last one runs, so resuming it takes as long
    /// however many there are.
    frames: Vec<Frame>,
    /// How the last one ended, for its caller when that goes on.
    result: Option<Completion>,
}

impl Drop for Calls {
    fn drop(&mut self) {
        // Each can borrow from the one before.
        while self.frames.pop().is_some() {}
    }
}

/// The body of an async function that runs in place of its caller, which awaits it.
struct Frame {
    body: Body,
    context: CallerContext,
}

impl Frame {
    /// Goes back to the caller after the body ended. Returns what to wait for before that, and how
    /// the body ended unless that says it.
    fn end(mut self, ended: Completion) -> (Suspension, Option<Completion>) {
        self.context.find();
        let promise = match ended {
            // It could be a promise, or something else with a method `then`.
            Ok(value @ Value::Object(_)) => {
                let promise = promise::new_promise();
                promise::resolve_promise(&promise, value);
                Ok(promise)
            }
            ended => Err(ended),
        };
        self.context.enter();
        match promise {
            Ok(promise) => (Suspension::Await(promise.into()), None),
            Err(ended) => (Suspension::Turn, Some(ended)),
        }
    }
}

enum Step {
    Suspended(Suspension),
    Completed(Completion),
}

impl Suspended {
    pub(crate) fn new<F>(body: impl FnOnce(Coroutine) -> F) -> Self
    where
        F: Future<Output = StatementCompletion<Value>> + 'static,
    {
        let channel = Coroutine::default();
        let body = boxed(|| body(channel.clone()));
        Self::of(channel, body)
    }

    pub(crate) fn of(channel: Coroutine, body: Body) -> Self {
        channel.0.body.replace(Some(body));
        Self(channel)
    }

    /// Runs the body until it next suspends. The body must not be running already.
    fn resume(&self, with: StatementCompletion<Value>) -> Step {
        self.resume_in(with, false)
    }

    /// The same, `is_all_of_job` if this is all that a job does.
    fn resume_in(&self, with: StatementCompletion<Value>, is_all_of_job: bool) -> Step {
        let outer = IS_ALL_OF_JOB.replace(is_all_of_job);
        let step = self.go_on(with);
        IS_ALL_OF_JOB.set(outer);
        step
    }

    fn go_on(&self, with: StatementCompletion<Value>) -> Step {
        let channel = &*self.0.0;
        channel.started.set(true);
        let own = &mut *channel.body.borrow_mut();
        let mut calls = channel.calls.take();
        let step = Self::run(channel, own, &mut calls, with);
        if let Some(mut calls) = calls {
            let new = calls.frames.iter_mut().rev();
            for frame in new.take_while(|it| it.context.start.is_some()) {
                frame.context.find();
            }
            channel.calls.set(Some(calls));
        }
        step
    }

    fn run(
        channel: &Channel,
        own: &mut Option<Body>,
        calls: &mut Option<Box<Calls>>,
        with: StatementCompletion<Value>,
    ) -> Step {
        let result = calls.as_mut().and_then(|it| it.result.take());
        let with = result.map_or(with, |it| it.map_err(Into::into));
        channel.resume_with(with);
        let _entered = Entered::first();
        let cx = &mut Context::from_waker(Waker::noop());
        loop {
            let Some(frame) = calls.as_mut().and_then(|it| it.frames.last_mut()) else {
                let Some(body) = own else {
                    unreachable!("only suspended bodies are resumed");
                };
                if let Poll::Ready(completion) = body.as_mut().poll(cx) {
                    *own = None;
                    return Step::Completed(function_result(completion));
                }
                if let Some(step) = Self::suspended(channel, calls) {
                    return step;
                }
                continue;
            };
            let polled = frame.body.as_mut().poll(cx);
            if let Poll::Ready(completion) = polled
                && let Some(calls) = calls
                && let Some(frame) = calls.frames.pop()
            {
                let (suspension, ended) = frame.end(function_result(completion));
                if would_go_on() {
                    let ended = ended.or_else(|| match &suspension {
                        Suspension::Await(value) => promise::ready_value(value).map(Ok),
                        _ => None,
                    });
                    if let Some(ended) = ended {
                        skip();
                        channel.resume_with(ended.map_err(Into::into));
                        continue;
                    }
                    return Step::Suspended(suspension);
                }
                calls.result = ended;
                return Step::Suspended(suspension);
            }
            if let Some(step) = Self::suspended(channel, calls) {
                return step;
            }
        }
    }

    /// Why the body that ran last suspended, if it wasn't to call another one, which runs next.
    fn suspended(channel: &Channel, calls: &mut Option<Box<Calls>>) -> Option<Step> {
        let Some(body) = channel.called.take() else {
            let suspension = channel.suspended_with.borrow_mut().take();
            let suspension = suspension.expect("bodies only suspend through the channel");
            return Some(Step::Suspended(suspension));
        };
        let calls = calls.get_or_insert_default();
        if calls.frames.len() >= MAX_NESTED as usize {
            calls.result = Some(Err(too_deep()));
            return Some(Step::Suspended(Suspension::Turn));
        }
        calls.frames.push(Frame {
            body,
            context: CallerContext::new(),
        });
        None
    }

    /// Ends the body where it is.
    fn end(&self) {
        *self.0.0.body.borrow_mut() = None;
    }

    fn is_running(&self) -> bool {
        self.0.0.body.try_borrow_mut().is_err()
    }

    fn is_started(&self) -> bool {
        self.0.0.started.get()
    }

    fn is_completed(&self) -> bool {
        self.0.0.body.try_borrow().is_ok_and(|body| body.is_none())
    }
}

/// Continues with `value`'s outcome once it settles (`Await` steps 2 to 9).
fn when_settled(value: &Value, handler: Handler) {
    if hooks::hears_promises() {
        if let Handler::Await(waiting) = &handler
            && let Some(Goal::Promise(outer)) = waiting.goal()
            && !promise::is_promise(value)
        {
            // The same, for hooks to hear where the promise is from.
            let promise = promise::derived_promise(Some(outer));
            promise::resolve_promise(&promise, value.clone());
            return promise::then_handle(&promise, handler);
        }
    } else if !matches!(value, Value::Object(_)) {
        return match handler {
            Handler::Await(waiting) => promise::go_on(waiting, value.clone()),
            handler => promise::enqueue_handler(handler, Ok(value.clone())),
        };
    }
    match promise::promise_resolve(&intrinsics().promise(), value) {
        Ok(Value::Object(promise)) => match handler {
            Handler::Await(waiting) => promise::then_go_on(&promise, waiting),
            handler => promise::then_handle(&promise, handler),
        },
        Ok(_) => unreachable!("PromiseResolve returns an object"),
        // Awaiting it throws at once, but the body is still suspended here.
        Err(throw) => match handler {
            Handler::Await(waiting) => waiting.go_on(Err(throw), false),
            handler => handler.run(Err(throw)),
        },
    }
}

/// An async function that waits for a promise.
pub(crate) struct Waiting(Suspended);

/// The promise of an async function.
enum Goal {
    Promise(Object),
    Task(Rc<dyn Settles>),
}

impl fmt::Debug for Waiting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Waiting").finish_non_exhaustive()
    }
}

impl Trace for Waiting {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        match self.goal() {
            Some(Goal::Promise(promise)) => promise.trace(tracer),
            Some(Goal::Task(task)) => tracer.instance(task),
            None => {}
        }
        self.0.trace(tracer);
    }
}

impl Waiting {
    /// The body of a function that hasn't started, whose promise is `task`.
    pub(crate) fn of_task(body: Suspended, task: Rc<dyn Settles>) -> Self {
        Self::new(body, Goal::Task(task))
    }

    fn new(body: Suspended, goal: Goal) -> Self {
        let _ = body.0.0.goal.set(goal);
        Self(body)
    }

    /// The function's own promise.
    fn goal(&self) -> Option<&Goal> {
        self.0.0.0.goal.get()
    }

    /// Runs the function up to its first `await`.
    pub(crate) fn start(self) {
        self.go_on(Ok(Value::Undefined), false);
    }

    /// Runs the function until it waits again or ends, as all that a job does.
    pub(crate) fn go_on_in_job(self, with: Completion) {
        self.go_on(with, true);
    }

    fn go_on(self, with: Completion, is_all_of_job: bool) {
        match self.0.resume_in(with.map_err(Into::into), is_all_of_job) {
            Step::Completed(outcome) => match (self.goal(), outcome) {
                (Some(Goal::Promise(promise)), Ok(value)) => {
                    promise::resolve_promise(promise, value);
                }
                (Some(Goal::Promise(promise)), Err(throw)) => {
                    promise::reject_promise(promise, throw.into_value());
                }
                (Some(Goal::Task(task)), outcome) => task.settlement().settle(outcome),
                (None, _) => unreachable!("set when it was made"),
            },
            Step::Suspended(Suspension::Task(task)) => {
                let reaction = Reaction::new(Handler::Await(self), context::async_context());
                task.settlement().react(reaction);
                // Those that it waits for refer to it, and the body to them, so all of them can be
                // garbage that only this leads to.
                heap::add_candidate(Reference::instance(&task));
            }
            Step::Suspended(suspension @ (Suspension::Await(_) | Suspension::Turn)) => {
                when_settled(&suspension.awaited(), Handler::Await(self));
            }
            Step::Suspended(_) => unreachable!("async functions can't yield"),
        }
    }
}

/// `AsyncFunctionStart`: runs an async function's body up to its first `await`, and returns
/// the promise for its result.
pub fn async_function_start<F>(body: impl FnOnce(Coroutine) -> F) -> Completion
where
    F: Future<Output = StatementCompletion<Value>> + 'static,
{
    Ok(start(Suspended::new(body)))
}

/// Runs the body of an async function up to its first `await`, and returns its promise.
fn start(body: Suspended) -> Value {
    let promise = promise::new_promise();
    Waiting::new(body, Goal::Promise(promise.clone())).start();
    promise.into()
}

/// The same for a body that never suspends, which needs no place on the heap.
pub fn async_function_run(body: impl Future<Output = Completion>) -> Completion {
    let promise = promise::new_promise();
    match pin!(body).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(Ok(value)) => promise::resolve_promise(&promise, value),
        Poll::Ready(Err(throw)) => promise::reject_promise(&promise, throw.into_value()),
        Poll::Pending => unreachable!("the body has no `await`"),
    }
    Ok(promise.into())
}

/// `GeneratorStart`: a generator object for a call of a generator function.
pub fn generator_start<F>(call: &Call<'_>, body: impl FnOnce(Coroutine) -> F) -> Completion
where
    F: Future<Output = StatementCompletion<Value>> + 'static,
{
    let prototype = crate::function::get_prototype_from_constructor(
        call.function,
        &intrinsics().generator_prototype,
    )?;
    Ok(Object::with_slots(Some(prototype), Slots::Generator(Suspended::new(body))).into())
}

/// A generator object for a call of a generator function that has no object. All such functions
/// share what would be the `prototype` of each.
pub fn generator<F>(body: impl FnOnce(Coroutine) -> F) -> Completion
where
    F: Future<Output = StatementCompletion<Value>> + 'static,
{
    let prototype = intrinsics().direct_generator_prototype.clone();
    Ok(Object::with_slots(Some(prototype), Slots::Generator(Suspended::new(body))).into())
}

/// What [`generator_next`] found out.
pub(crate) enum Next {
    Value(Value),
    Done,
    /// The object that a `yield*` got.
    Result(Value),
}

/// The same as [`generator_resume`] for `generator.next()`, without an object for the result.
pub(crate) fn generator_next(generator: &Suspended) -> Completion<Next> {
    if generator.is_running() {
        return Err(error::type_error("Generator is already running"));
    }
    if generator.is_completed() {
        return Ok(Next::Done);
    }
    let _depth = Depth::enter()?;
    match generator.resume(Ok(Value::Undefined)) {
        Step::Completed(result) => result.map(|_| Next::Done),
        Step::Suspended(Suspension::Yield(value)) => Ok(Next::Value(value)),
        Step::Suspended(Suspension::YieldResult(result)) => Ok(Next::Result(result)),
        Step::Suspended(Suspension::Await(_) | Suspension::Turn | Suspension::Task(_)) => {
            unreachable!("generators can't await")
        }
    }
}

/// Whether a function is the generators' original `next`.
pub(crate) fn is_original_next(function: &Object) -> bool {
    intrinsics().originals.generator_next.get() == Some(function)
}

/// `GeneratorResume` and `GeneratorResumeAbrupt`.
pub(crate) fn generator_resume(
    generator: &Value,
    with: StatementCompletion<Value>,
    method: &str,
) -> Completion {
    let Some(Slots::Generator(body)) = generator.as_object().map(Object::slots) else {
        return Err(error::type_error(&format!(
            "{method} method called on incompatible receiver {}",
            error::describe(generator)
        )));
    };
    if body.is_running() {
        return Err(error::type_error("Generator is already running"));
    }
    if with.is_err() && !body.is_started() {
        // Suspended at the start: it completes without running.
        body.end();
    }
    if body.is_completed() {
        return match with {
            Ok(_) => Ok(create_iter_result_object(Value::Undefined, true)),
            abrupt => Ok(create_iter_result_object(function_result(abrupt)?, true)),
        };
    }
    match body.resume(with) {
        Step::Completed(result) => Ok(create_iter_result_object(result?, true)),
        Step::Suspended(Suspension::Yield(value)) => Ok(create_iter_result_object(value, false)),
        Step::Suspended(Suspension::YieldResult(result)) => Ok(result),
        Step::Suspended(Suspension::Await(_) | Suspension::Turn | Suspension::Task(_)) => {
            unreachable!("generators can't await")
        }
    }
}

/// An async generator's internal slots.
#[derive(Debug)]
pub(crate) struct AsyncGenerator {
    body: Suspended,
    queue: RefCell<VecDeque<(StatementCompletion<Value>, Capability)>>,
    /// Running, or awaiting something.
    executing: Cell<bool>,
}

impl Trace for AsyncGenerator {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        self.body.trace(tracer);
        tracer.cell(&self.queue);
    }
}

/// `AsyncGeneratorStart`: an async generator object for a call.
pub fn async_generator_start<F>(call: &Call<'_>, body: impl FnOnce(Coroutine) -> F) -> Completion
where
    F: Future<Output = StatementCompletion<Value>> + 'static,
{
    let prototype = crate::function::get_prototype_from_constructor(
        call.function,
        &intrinsics().async_generator_prototype,
    )?;
    Ok(new_async_generator(prototype, body))
}

/// An async generator object for a call of a function that has no object.
pub fn async_generator<F>(body: impl FnOnce(Coroutine) -> F) -> Completion
where
    F: Future<Output = StatementCompletion<Value>> + 'static,
{
    let prototype = intrinsics().direct_async_generator_prototype.clone();
    Ok(new_async_generator(prototype, body))
}

fn new_async_generator<F>(prototype: Object, body: impl FnOnce(Coroutine) -> F) -> Value
where
    F: Future<Output = StatementCompletion<Value>> + 'static,
{
    Object::with_slots(
        Some(prototype),
        Slots::AsyncGenerator(Box::new(AsyncGenerator {
            body: Suspended::new(body),
            queue: RefCell::default(),
            executing: Cell::new(false),
        })),
    )
    .into()
}

fn slots_of(object: &Object) -> &AsyncGenerator {
    match object.slots() {
        Slots::AsyncGenerator(generator) => generator,
        _ => unreachable!("only called with async generators"),
    }
}

/// `next`, `throw` and `return` of an async generator.
pub(crate) fn async_generator_enqueue(
    generator: &Value,
    with: StatementCompletion<Value>,
) -> Completion {
    let capability = promise::own_capability(None);
    let result = capability.promise.clone();
    match generator.as_object() {
        Some(object) if matches!(object.slots(), Slots::AsyncGenerator(_)) => {
            let slots = slots_of(object);
            object.add_candidate();
            slots.queue.borrow_mut().push_back((with, capability));
            if !slots.executing.get() {
                async_generator_drain(object);
            }
        }
        _ => {
            let throw = error::type_error(&format!(
                "next method called on incompatible receiver {}",
                error::describe(generator)
            ));
            capability.reject(throw.into_value())?;
        }
    }
    Ok(result)
}

/// Serves requests until the generator is busy or none are left.
fn async_generator_drain(object: &Object) {
    let generator = slots_of(object);
    loop {
        let Some((with, _)) = generator.queue.borrow().front().cloned() else {
            return;
        };
        if with.is_err() && !generator.body.is_started() {
            generator.body.end();
        }
        if generator.body.is_completed() {
            match with {
                Ok(_) => async_generator_complete(generator, Ok((Value::Undefined, true))),
                Err(Abrupt::Return(value)) => {
                    // AsyncGeneratorAwaitReturn.
                    generator.executing.set(true);
                    let object = object.clone();
                    let continuation = move |outcome: Completion| {
                        let generator = slots_of(&object);
                        generator.executing.set(false);
                        async_generator_complete(generator, outcome.map(|value| (value, true)));
                        async_generator_drain(&object);
                    };
                    when_settled(&value, Handler::Native(Box::new(continuation)));
                    return;
                }
                abrupt => async_generator_complete(
                    generator,
                    function_result(abrupt).map(|value| (value, true)),
                ),
            }
            continue;
        }
        async_generator_step(object, with);
        if generator.executing.get() {
            return;
        }
    }
}

/// Goes on with an async generator that awaited something.
pub(crate) fn async_generator_go_on(object: &Object, with: Completion) {
    async_generator_step(object, with.map_err(Into::into));
    if !slots_of(object).executing.get() {
        async_generator_drain(object);
    }
}

/// Runs the body until it yields, awaits or completes.
fn async_generator_step(object: &Object, with: StatementCompletion<Value>) {
    let generator = slots_of(object);
    generator.executing.set(true);
    match generator.body.resume(with) {
        Step::Completed(result) => {
            generator.executing.set(false);
            async_generator_complete(generator, result.map(|value| (value, true)));
        }
        Step::Suspended(Suspension::Yield(value) | Suspension::YieldResult(value)) => {
            generator.executing.set(false);
            async_generator_complete(generator, Ok((value, false)));
        }
        Step::Suspended(suspension @ (Suspension::Await(_) | Suspension::Turn)) => {
            when_settled(&suspension.awaited(), Handler::Generator(object.clone()));
        }
        Step::Suspended(Suspension::Task(task)) => {
            let handler = Handler::Generator(object.clone());
            let reaction = Reaction::new(handler, context::async_context());
            task.settlement().react(reaction);
        }
    }
}

/// `AsyncGeneratorCompleteStep`: settles the oldest request.
fn async_generator_complete(generator: &AsyncGenerator, result: Completion<(Value, bool)>) {
    let Some((_, capability)) = generator.queue.borrow_mut().pop_front() else {
        return;
    };
    let _ = match result {
        Ok((value, done)) => capability.resolve(create_iter_result_object(value, done)),
        Err(throw) => capability.reject(throw.into_value()),
    };
}

#[cfg(test)]
mod tests {
    use super::Coroutine;
    use crate::{Completion, Value};

    async fn body(coroutine: &Coroutine) -> Completion {
        let large = [0.0; 100];
        coroutine.turn().await;
        Ok(Value::from(large.iter().sum::<f64>()))
    }

    #[test]
    fn calls_in_calls_take_the_space_of_one_body() {
        let coroutine = &Coroutine::default();
        let outer = async || {
            let middle = async || coroutine.call_any(coroutine.call(body(coroutine))).await;
            coroutine.call(coroutine.call_any(middle())).await
        };
        let (one, all) = (size_of_val(&body(coroutine)), size_of_val(&outer()));
        assert!(all < one + 600, "{all} bytes instead of {one}");
    }
}
