//! Async functions and generators (ECMA-262 §27.3-27.7).
//!
//! The specification suspends execution contexts. Here a body that can suspend is a Rust
//! future: `yield` and `await` leave what they suspend with in the body's [`Coroutine`] and
//! return `Pending`, and resuming polls the future again with a completion.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    fmt,
    future::{Future, poll_fn},
    pin::{Pin, pin},
    rc::Rc,
    task::{Context, Poll, Waker, ready},
};

use crate::{
    Abrupt, Call, Completion, Depth, Object, StatementCompletion, Value,
    builtins::Slots,
    context, create_iter_result_object, error,
    function::too_deep,
    function_result, get_v_at, hooks,
    promise::{self, Capability},
    realm::{Entered, Intrinsics, intrinsics},
    site,
    site::symbol_site,
    to_boolean,
    trace::{Trace, Tracer},
};

/// The body's side of a suspended function.
#[derive(Debug, Clone, Default)]
pub struct Coroutine(Rc<Channel>);

#[derive(Debug, Default)]
struct Channel {
    suspended_with: RefCell<Option<Suspension>>,
    resumed_with: RefCell<Option<StatementCompletion<Value>>>,
}

/// Why a body suspended.
#[derive(Debug)]
enum Suspension {
    Await(Value),
    /// Like awaiting a primitive value.
    Turn,
    Yield(Value),
    /// A result object passed on by `yield*` as it is.
    YieldResult(Value),
}

impl Suspension {
    fn awaited(self) -> Value {
        match self {
            Self::Await(value) | Self::Yield(value) | Self::YieldResult(value) => value,
            Self::Turn => Value::Undefined,
        }
    }
}

/// Suspends once.
struct Suspend(bool);

impl Future for Suspend {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            return Poll::Ready(());
        }
        self.0 = true;
        Poll::Pending
    }
}

impl Coroutine {
    async fn suspend(&self, with: Suspension) -> StatementCompletion<Value> {
        self.will_suspend(with);
        Suspend(false).await;
        self.resumed()
    }

    /// Says why the body is about to suspend.
    fn will_suspend(&self, with: Suspension) {
        *self.0.suspended_with.borrow_mut() = Some(with);
    }

    /// What the body was resumed with.
    fn resumed(&self) -> StatementCompletion<Value> {
        self.0
            .resumed_with
            .borrow_mut()
            .take()
            .unwrap_or(Ok(Value::Undefined))
    }

    /// One for bodies that never suspend.
    pub fn idle() -> Self {
        thread_local! {
            static IDLE: Coroutine = Coroutine::default();
        }
        IDLE.with(Self::clone)
    }

    /// `Await`.
    pub async fn await_value(&self, value: Value) -> Completion {
        function_result(self.suspend(Suspension::Await(value)).await)
    }

    /// Lets the jobs run that are waiting, as awaiting a value does that isn't a promise.
    pub async fn turn(&self) {
        let _ = self.suspend(Suspension::Turn).await;
    }

    /// Awaits a call of an async function that nothing else sees the promise of. Its body then
    /// runs as part of this one. What it returns can't be a promise.
    pub fn call<T, F>(&self, body: F) -> impl Future<Output = Completion<T>>
    where
        F: Future<Output = Completion<T>>,
    {
        Called {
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

    /// `Yield` in a generator. A `return` completion is what `generator.return()` resumes with.
    pub async fn yield_value(&self, value: Value) -> StatementCompletion<Value> {
        self.suspend(Suspension::Yield(value)).await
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
        self.delegate(&iterator, false).await
    }

    /// `yield* iterable` in an async generator.
    pub async fn async_yield_delegate(&self, iterable: Value) -> StatementCompletion<Value> {
        let iterator = crate::get_async_iterator(&iterable, "")?;
        self.delegate(&iterator, true).await
    }

    async fn delegate(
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
                        return Err(error::type_error(
                            "The iterator does not provide a 'throw' method",
                        )
                        .into());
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
    /// The async context in which the caller goes on: the one at the end of what the body ran at
    /// once.
    context: Option<Value>,
}

impl<F> Running<F> {
    fn new(body: F) -> Self {
        Self {
            body,
            context: None,
        }
    }

    fn poll<T>(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<(Completion<T>, Value)>
    where
        F: Future<Output = Completion<T>>,
    {
        // SAFETY: nothing moves the body, which stays pinned with this.
        let (body, context) = unsafe {
            let this = self.get_unchecked_mut();
            (Pin::new_unchecked(&mut this.body), &mut this.context)
        };
        let polled = match Nested::enter() {
            Ok(_depth) => body.poll(cx),
            Err(throw) => Poll::Ready(Err(throw)),
        };
        let context = context.get_or_insert_with(context::async_context);
        polled.map(|result| (result, std::mem::take(context)))
    }
}

/// [`Coroutine::call`].
struct Called<'c, T, F> {
    caller: &'c Coroutine,
    body: Running<F>,
    /// Once the body has ended.
    result: Option<Completion<T>>,
}

impl<T, F: Future<Output = Completion<T>>> Future for Called<'_, T, F> {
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
        if let Some(result) = result.take() {
            let _ = caller.resumed();
            return Poll::Ready(result);
        }
        let (ended, context) = ready!(body.poll(cx));
        context::restore(context);
        *result = Some(ended);
        caller.will_suspend(Suspension::Turn);
        Poll::Pending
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
        if let Some(then) = then.take() {
            let awaited = caller.resumed();
            return Poll::Ready(match then {
                Then::Return(result) => result,
                Then::ReturnAwaited => function_result(awaited),
            });
        }
        let (ended, context) = ready!(body.poll(cx));
        if let Ok(value @ Value::Object(_)) = ended {
            // It could be a promise, or something else with a method `then`.
            let promise = promise::new_promise();
            promise::resolve_promise(&promise, value);
            context::restore(context);
            *then = Some(Then::ReturnAwaited);
            caller.will_suspend(Suspension::Await(promise.into()));
        } else {
            context::restore(context);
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

type Body = Pin<Box<dyn Future<Output = StatementCompletion<Value>>>>;

/// A function body that can suspend, and its state.
pub(crate) struct Suspended {
    body: RefCell<Option<Body>>,
    channel: Coroutine,
    started: Cell<bool>,
}

impl fmt::Debug for Suspended {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Suspended").finish_non_exhaustive()
    }
}

enum Step {
    Suspended(Suspension),
    Completed(Completion),
}

impl Suspended {
    fn new<F>(body: impl FnOnce(Coroutine) -> F) -> Self
    where
        F: Future<Output = StatementCompletion<Value>> + 'static,
    {
        let channel = Coroutine::default();
        let realm = intrinsics();
        let body: Body = if realm.is_first() {
            // Made where it stays, as `Box::pin` would copy it there, with the room for all that
            // it needs later.
            let mut place = Box::<F>::new_uninit();
            place.write(body(channel.clone()));
            // SAFETY: it was just written.
            Box::into_pin(unsafe { place.assume_init() })
        } else {
            in_realm(realm, body(channel.clone()))
        };
        Self {
            body: RefCell::new(Some(body)),
            channel,
            started: Cell::new(false),
        }
    }

    /// Runs the body until it next suspends. The body must not be running already.
    fn resume(&self, with: StatementCompletion<Value>) -> Step {
        self.started.set(true);
        *self.channel.0.resumed_with.borrow_mut() = Some(with);
        let mut slot = self.body.borrow_mut();
        let Some(body) = &mut *slot else {
            unreachable!("only suspended bodies are resumed");
        };
        let _entered = Entered::first();
        match body.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(completion) => {
                *slot = None;
                Step::Completed(function_result(completion))
            }
            Poll::Pending => {
                let suspension = self.channel.0.suspended_with.borrow_mut().take();
                Step::Suspended(suspension.expect("bodies only suspend through the channel"))
            }
        }
    }

    fn is_running(&self) -> bool {
        self.body.try_borrow_mut().is_err()
    }

    fn is_completed(&self) -> bool {
        self.body.try_borrow().is_ok_and(|body| body.is_none())
    }
}

/// Continues with `value`'s outcome once it settles (`Await` steps 2 to 9). `outer` is the promise of
/// the async function.
fn when_settled(
    value: &Value,
    outer: Option<&Object>,
    continuation: impl Fn(Completion) + 'static,
) {
    if !matches!(value, Value::Object(_)) && !hooks::hears_promises() {
        let value = value.clone();
        return next_turn(move || continuation(Ok(value.clone())));
    }
    if hooks::hears_promises() && outer.is_some() && !promise::is_promise(value) {
        // The same, for hooks to hear where the promise is from.
        let promise = promise::derived_promise(outer);
        promise::resolve_promise(&promise, value.clone());
        return promise::then_native(&promise, continuation);
    }
    match promise::promise_resolve(&intrinsics().promise(), value) {
        Ok(Value::Object(promise)) => promise::then_native(&promise, continuation),
        Ok(_) => unreachable!("PromiseResolve returns an object"),
        // Awaiting it throws at once, but the body is still suspended here.
        Err(throw) => continuation(Err(throw)),
    }
}

/// Continues in a job of its own.
fn next_turn(continuation: impl Fn() + 'static) {
    match context::runner() {
        None => promise::enqueue_job(continuation),
        Some(run) => promise::enqueue_job(move || run(&continuation)),
    }
}

/// `AsyncFunctionStart`: runs an async function's body up to its first `await`, and returns
/// the promise for its result.
pub fn async_function_start<F>(body: impl FnOnce(Coroutine) -> F) -> Completion
where
    F: Future<Output = StatementCompletion<Value>> + 'static,
{
    fn step(body: &Rc<Suspended>, promise: &Object, with: Completion) {
        match body.resume(with.map_err(Into::into)) {
            Step::Completed(Ok(value)) => promise::resolve_promise(promise, value),
            Step::Completed(Err(throw)) => promise::reject_promise(promise, throw.into_value()),
            Step::Suspended(suspension @ (Suspension::Await(_) | Suspension::Turn)) => {
                let (body, promise) = (Rc::clone(body), promise.clone());
                let outer = promise.clone();
                let value = suspension.awaited();
                when_settled(&value, Some(&outer), move |outcome| {
                    step(&body, &promise, outcome);
                });
            }
            Step::Suspended(_) => unreachable!("async functions can't yield"),
        }
    }
    let promise = promise::new_promise();
    let body = Rc::new(Suspended::new(body));
    step(&body, &promise, Ok(Value::Undefined));
    Ok(promise.into())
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
        Step::Suspended(Suspension::Await(_) | Suspension::Turn) => {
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
    if with.is_err() && !body.started.get() {
        // Suspended at the start: it completes without running.
        *body.body.borrow_mut() = None;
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
        Step::Suspended(Suspension::Await(_) | Suspension::Turn) => {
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
        // The body's variables can't be looked into.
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
        if with.is_err() && !generator.body.started.get() {
            *generator.body.body.borrow_mut() = None;
        }
        if generator.body.is_completed() {
            match with {
                Ok(_) => async_generator_complete(generator, Ok((Value::Undefined, true))),
                Err(Abrupt::Return(value)) => {
                    // AsyncGeneratorAwaitReturn.
                    generator.executing.set(true);
                    let object = object.clone();
                    when_settled(&value, None, move |outcome| {
                        let generator = slots_of(&object);
                        generator.executing.set(false);
                        async_generator_complete(generator, outcome.map(|value| (value, true)));
                        async_generator_drain(&object);
                    });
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
            let value = suspension.awaited();
            let object = object.clone();
            when_settled(&value, None, move |outcome| {
                async_generator_step(&object, outcome.map_err(Into::into));
                if !slots_of(&object).executing.get() {
                    async_generator_drain(&object);
                }
            });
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
