//! Promises and jobs (ECMA-262 §27.2, §9.5).

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

use crate::{
    Completion, Method, Object, Symbol, Throw, Value,
    builtins::Slots,
    context::{self, async_context, bind_async_context, call_in, run_in, within},
    coroutine::{Waiting, async_generator_go_on},
    error,
    function::{
        Capturing, JobCode, Later, closure, create_resolving_function, create_resolving_functions,
        get_prototype_from_constructor,
    },
    get_v_at, heap, hooks,
    instance::{Cyclic, Instance},
    invoke, key,
    realm::intrinsics,
    site,
    task::All,
    trace::{Reference, Trace, Tracer},
};

/// A promise's internal slots.
#[derive(Debug, Default)]
pub(crate) struct Promise {
    pub(crate) state: RefCell<State>,
    handled: Cell<bool>,
    /// Whether the program heard that nothing handles its rejection.
    is_told: Cell<bool>,
    /// How many pairs of resolving functions were used. There can be more than one, as resolving
    /// with a thenable makes the next, but only after the one before was used.
    used: Cell<u32>,
}

/// `[[PromiseState]]`, with what belongs to it.
#[derive(Debug)]
pub(crate) enum State {
    Pending(Reactions),
    Fulfilled(Value),
    Rejected(Value),
}

impl Default for State {
    fn default() -> Self {
        Self::Pending(Reactions::None)
    }
}

/// `[[PromiseFulfillReactions]]` and `[[PromiseRejectReactions]]`, in order. Most promises have one.
#[derive(Debug, Default)]
pub(crate) enum Reactions {
    #[default]
    None,
    /// An async function goes on in this async context.
    Await(Waiting, Value),
    /// Something of the runtime settles, in no async context.
    Follow(Box<dyn Follow>),
    /// Another promise of `%Promise%` adopts this promise's outcome in no async context.
    Adopt(Object),
    One(Box<Reaction>),
    #[expect(
        clippy::box_collection,
        reason = "keeps Promise and object Data small while avoiding per-reaction heap boxes"
    )]
    Many(Box<Vec<Reaction>>),
}

impl Reactions {
    pub(crate) fn push(&mut self, reaction: Reaction) {
        *self = match (std::mem::take(self), reaction) {
            (
                Self::None,
                Reaction {
                    capability: None,
                    handler: Handler::Await(waiting),
                    context,
                },
            ) => Self::Await(waiting, context),
            (
                Self::None,
                Reaction {
                    capability: None,
                    handler: Handler::Job(follower),
                    context: Value::Undefined,
                },
            ) => Self::Follow(follower),
            (
                Self::None,
                Reaction {
                    capability: None,
                    handler: Handler::Adopt(promise),
                    context: Value::Undefined,
                },
            ) => Self::Adopt(promise),
            (Self::None, reaction) => Self::One(Box::new(reaction)),
            (Self::Await(waiting, context), reaction) => {
                let first = Reaction::new(Handler::Await(waiting), context);
                Self::Many(Box::new(vec![first, reaction]))
            }
            (Self::Follow(follower), reaction) => {
                let first = Reaction::new(Handler::Job(follower), Value::Undefined);
                Self::Many(Box::new(vec![first, reaction]))
            }
            (Self::Adopt(promise), reaction) => {
                let first = Reaction::new(Handler::Adopt(promise), Value::Undefined);
                Self::Many(Box::new(vec![first, reaction]))
            }
            (Self::One(first), reaction) => Self::Many(Box::new(vec![*first, reaction])),
            (Self::Many(mut all), reaction) => {
                all.push(reaction);
                Self::Many(all)
            }
        };
    }

    /// Has each of them run in a job of its own.
    pub(crate) fn enqueue(self, outcome: Completion) {
        match self {
            Self::None => {}
            Self::Await(waiting, context) => enqueue(Job::GoOn(waiting, context, outcome)),
            Self::Follow(follower) => enqueue_follower(follower, outcome),
            Self::Adopt(promise) => {
                enqueue_reaction(
                    Reaction::new(Handler::Adopt(promise), Value::Undefined),
                    outcome,
                );
            }
            Self::One(reaction) => enqueue_reaction(*reaction, outcome),
            Self::Many(all) => {
                for reaction in *all {
                    enqueue_reaction(reaction, outcome.clone());
                }
            }
        }
    }
}

impl IntoIterator for Reactions {
    type Item = Reaction;
    type IntoIter = std::iter::Chain<std::option::IntoIter<Reaction>, std::vec::IntoIter<Reaction>>;

    fn into_iter(self) -> Self::IntoIter {
        let (one, many) = match self {
            Self::None => (None, Vec::new()),
            Self::Await(waiting, context) => {
                let reaction = Reaction::new(Handler::Await(waiting), context);
                (Some(reaction), Vec::new())
            }
            Self::Follow(follower) => {
                let reaction = Reaction::new(Handler::Job(follower), Value::Undefined);
                (Some(reaction), Vec::new())
            }
            Self::Adopt(promise) => {
                let reaction = Reaction::new(Handler::Adopt(promise), Value::Undefined);
                (Some(reaction), Vec::new())
            }
            Self::One(reaction) => (Some(*reaction), Vec::new()),
            Self::Many(all) => (None, *all),
        };
        one.into_iter().chain(many)
    }
}

/// A `PromiseCapability` Record.
#[derive(Debug, Clone)]
pub(crate) struct Capability {
    pub(crate) promise: Value,
    settling: Settling,
}

/// How to settle the promise of a capability.
#[derive(Debug, Clone)]
enum Settling {
    /// `[[Resolve]]` and `[[Reject]]`.
    Functions(Box<(Value, Value)>),
    /// It is a promise of `%Promise%` whose functions nothing asked for, so nothing else can
    /// settle it.
    Directly,
}

impl Capability {
    /// Calls `[[Resolve]]`. One of this and [`reject`](Self::reject) can be called once.
    pub(crate) fn resolve(&self, value: Value) -> Completion<()> {
        match (&self.settling, &self.promise) {
            (Settling::Functions(both), _) => {
                crate::call(&both.0, &Value::Undefined, &[value]).map(drop)
            }
            (Settling::Directly, Value::Object(promise)) => {
                resolve_promise(promise, value);
                Ok(())
            }
            _ => unreachable!("promises are objects"),
        }
    }

    /// Calls `[[Reject]]`.
    pub(crate) fn reject(&self, reason: Value) -> Completion<()> {
        match (&self.settling, &self.promise) {
            (Settling::Functions(both), _) => {
                crate::call(&both.1, &Value::Undefined, &[reason]).map(drop)
            }
            (Settling::Directly, Value::Object(promise)) => {
                reject_promise(promise, reason);
                Ok(())
            }
            _ => unreachable!("promises are objects"),
        }
    }

    /// `[[Resolve]]` and `[[Reject]]`, which others may call as often as they like.
    pub(crate) fn functions(&mut self) -> (Value, Value) {
        if let (Settling::Directly, Value::Object(promise)) = (&self.settling, &self.promise) {
            let (resolve, reject) = create_resolving_functions(promise);
            self.settling = Settling::Functions(Box::new((resolve.into(), reject.into())));
        }
        match &self.settling {
            Settling::Functions(both) => (**both).clone(),
            Settling::Directly => unreachable!("replaced above"),
        }
    }
}

/// The fulfil and reject `PromiseReaction` Records made by one `then`.
pub(crate) struct Reaction {
    capability: Option<Capability>,
    handler: Handler,
    /// The async context that it was made in, which the handler runs in.
    context: Value,
}

impl Reaction {
    /// One of the runtime, whose handler runs in `context`.
    pub(crate) fn new(handler: Handler, context: Value) -> Self {
        Self {
            capability: None,
            handler,
            context,
        }
    }

    /// Runs the handler of the runtime as part of what runs now.
    pub(crate) fn run_now(self, outcome: Completion) {
        self.handler.run(outcome);
    }
}

impl std::fmt::Debug for Reaction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reaction").finish_non_exhaustive()
    }
}

pub(crate) enum Handler {
    /// `onFulfilled` and `onRejected`: each a function or `undefined`.
    Functions(Value, Value),
    /// The function that a `then` with no other got.
    Fulfilled(JobCode),
    /// The function that `catch` got.
    Rejected(JobCode),
    /// The function that `finally` got.
    Finally(Callback),
    /// An async function goes on with the outcome.
    Await(Waiting),
    /// An async generator goes on with the outcome.
    Generator(Object),
    /// The element of a `Promise.all` with this number has the outcome.
    Element(Instance<All>, usize),
    /// The runtime continues with the outcome.
    Native(Box<dyn FnOnce(Completion)>),
    /// A library does, with an instance of its own.
    Library(Box<dyn Continue>),
    /// The object of a promise that had none settles right away, without a job.
    Object(Box<dyn Follow>),
    /// The same in a job.
    Job(Box<dyn Follow>),
    /// Another promise of `%Promise%` was resolved to this one, and settles in the same way.
    Adopt(Object),
}

/// An object that settles together with a promise which has none.
pub(crate) trait Follow: Trace {
    fn settle(self: Box<Self>, outcome: Completion);
}

impl std::fmt::Debug for dyn Follow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Follow").finish_non_exhaustive()
    }
}

/// What a library does with an outcome.
pub(crate) trait Continue: Trace {
    fn go_on(self: Box<Self>, outcome: Completion);
}

/// The code of a library, with what it needs.
struct Step<T: Cyclic> {
    instance: Instance<T>,
    value: Value,
    code: StepCode<T>,
}

/// What a library does with an instance, a value and the outcome of a promise.
pub type StepCode<T> = fn(&Instance<T>, Value, Completion);

impl<T: Cyclic> Trace for Step<T> {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        tracer.instance(&self.instance);
        self.value.trace(tracer);
    }
}

impl<T: Cyclic> Continue for Step<T> {
    fn go_on(self: Box<Self>, outcome: Completion) {
        (self.code)(&self.instance, self.value, outcome);
    }
}

/// Runs `code` in a job once a promise of `%Promise%` settles, as `then` does with functions, but
/// without any. The collector sees `instance` and `value` meanwhile.
///
/// # Panics
///
/// If `promise` isn't a promise.
pub fn when_settled<T: Cyclic>(
    promise: &Value,
    instance: &Instance<T>,
    value: Value,
    code: StepCode<T>,
) {
    let step = Box::new(Step {
        instance: instance.clone(),
        value,
        code,
    });
    match promise {
        Value::Object(object) if is_promise(promise) => {
            then_handle(object, Handler::Library(step));
        }
        _ => panic!("only promises settle"),
    }
}

/// `Promise.resolve(value)`, for the promise that an `await` of the value waits for.
///
/// # Errors
///
/// What reading the `constructor` of a promise throws.
pub fn promise_of(value: &Value) -> Completion {
    promise_resolve(&intrinsics().promise(), value)
}

/// The same as [`when_settled`] for something that has settled already, whose promise nothing else
/// needs.
pub fn when_done<T: Cyclic>(
    outcome: Completion,
    instance: &Instance<T>,
    value: Value,
    code: StepCode<T>,
) {
    let step = Box::new(Step {
        instance: instance.clone(),
        value,
        code,
    });
    enqueue_handler(Handler::Library(step), outcome);
}

/// A function that a job calls.
pub(crate) enum Callback {
    Value(Value),
    Code(JobCode),
}

impl Callback {
    fn call(&self, context: &Value, arguments: &[Value]) -> Completion {
        match self {
            Self::Value(function) => call_in(context, function, &Value::Undefined, arguments),
            Self::Code(code) => within(context, || code.call(arguments)),
        }
    }
}

impl Trace for Callback {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        match self {
            Self::Value(function) => function.trace(tracer),
            Self::Code(code) => code.trace(tracer),
        }
    }
}

impl Trace for Promise {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        tracer.cell(&self.state);
    }
}

impl Trace for State {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        match self {
            Self::Pending(reactions) => reactions.trace(tracer),
            Self::Fulfilled(value) | Self::Rejected(value) => value.trace(tracer),
        }
    }
}

impl Trace for Reactions {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        match self {
            Self::None => {}
            Self::Await(waiting, context) => {
                waiting.trace(tracer);
                context.trace(tracer);
            }
            Self::Follow(follower) => follower.trace(tracer),
            Self::Adopt(promise) => promise.trace(tracer),
            Self::One(reaction) => reaction.trace(tracer),
            Self::Many(all) => all.trace(tracer),
        }
    }
}

impl Trace for Capability {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        self.promise.trace(tracer);
        if let Settling::Functions(both) = &self.settling {
            both.trace(tracer);
        }
    }
}

impl Trace for Reaction {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        self.capability.trace(tracer);
        self.context.trace(tracer);
        match &self.handler {
            Handler::Functions(on_fulfilled, on_rejected) => {
                on_fulfilled.trace(tracer);
                on_rejected.trace(tracer);
            }
            Handler::Fulfilled(code) | Handler::Rejected(code) => code.trace(tracer),
            Handler::Finally(handler) => handler.trace(tracer),
            Handler::Adopt(object) | Handler::Generator(object) => object.trace(tracer),
            Handler::Await(waiting) => waiting.trace(tracer),
            Handler::Element(all, _) => tracer.instance(all),
            Handler::Object(object) | Handler::Job(object) => object.trace(tracer),
            Handler::Library(step) => step.trace(tracer),
            Handler::Native(_) => {}
        }
    }
}

enum Job {
    /// `NewPromiseReactionJob`.
    Reaction(Reaction, Completion),
    /// The same for an `await`, with the async context to go on in.
    GoOn(Waiting, Value, Completion),
    /// The same for something of the runtime, in no async context.
    Follow(Box<dyn Follow>, Completion),
    Other(Box<dyn FnOnce()>),
}

thread_local! {
    static JOBS: RefCell<VecDeque<Job>> = RefCell::default();
    /// Mirrors `JOBS.len()` so `is_idle` avoids borrowing the queue on every `await`.
    static JOB_COUNT: Cell<usize> = const { Cell::new(0) };
    /// With the contexts that they were rejected in.
    static UNHANDLED: RefCell<VecDeque<(Object, Value)>> = RefCell::default();
    /// Those that got a handler after the program heard that they had none.
    static HANDLED_LATE: RefCell<Vec<Object>> = RefCell::default();
}

/// `HostEnqueuePromiseJob`.
pub(crate) fn enqueue_job(job: impl FnOnce() + 'static) {
    enqueue(Job::Other(Box::new(job)));
}

fn enqueue(job: Job) {
    JOB_COUNT.set(JOB_COUNT.get() + 1);
    JOBS.with_borrow_mut(|jobs| jobs.push_back(job));
}

/// Has `follower` settle in a job, in no async context.
pub(crate) fn enqueue_follower(follower: Box<dyn Follow>, outcome: Completion) {
    enqueue(Job::Follow(follower, outcome));
}

/// Runs jobs until there are none.
pub(crate) fn run_jobs() {
    if JOB_COUNT.get() == 0 {
        return;
    }
    while let Some(job) = JOBS.with_borrow_mut(VecDeque::pop_front) {
        JOB_COUNT.set(JOB_COUNT.get() - 1);
        match job {
            Job::Reaction(reaction, outcome) => {
                if hooks::hears_promises() {
                    let promise = reaction.capability.as_ref().map(|own| own.promise.clone());
                    hooks::within_promise(promise.as_ref(), || run_reaction(reaction, outcome));
                } else {
                    run_reaction(reaction, outcome);
                }
                context::clear();
            }
            Job::GoOn(waiting, context, outcome) => {
                run_in(context, || waiting.go_on_in_job(outcome));
            }
            Job::Follow(follower, outcome) => {
                run_in(Value::Undefined, || follower.settle(outcome));
            }
            Job::Other(job) => {
                job();
                context::clear();
            }
        }
    }
}

/// Whether no job waits, so that the next one enqueued would be the next to run.
#[inline]
pub(crate) fn is_idle() -> bool {
    JOB_COUNT.get() == 0
}

/// Forgets every job and rejection, for a program that ends.
pub(crate) fn clear_jobs() {
    JOB_COUNT.set(0);
    drop(JOBS.take());
    drop(UNHANDLED.take());
    drop(HANDLED_LATE.take());
}

/// The next promise that was rejected and has no handler, if any, with the reason and the context
/// (`HostPromiseRejectionTracker`).
pub(crate) fn take_unhandled_rejection() -> Option<(Object, Throw, Value)> {
    while let Some((promise, context)) = UNHANDLED.with_borrow_mut(VecDeque::pop_front) {
        let slots = slots(&promise);
        let reason = match &*slots.state.borrow() {
            State::Rejected(reason) if !slots.handled.get() => reason.clone(),
            _ => continue,
        };
        slots.is_told.set(true);
        return Some((promise, Throw::new(reason), context));
    }
    None
}

/// The promises that [`take_unhandled_rejection`] gave and that got a handler since.
pub(crate) fn take_handled_late() -> Vec<Object> {
    HANDLED_LATE.take()
}

/// A pending promise of `%Promise%`.
pub(crate) fn new_promise() -> Object {
    derived_promise(None)
}

/// A pending promise, made because of `parent`.
pub(crate) fn derived_promise(parent: Option<&Object>) -> Object {
    let promise = Object::with_slots(
        Some(intrinsics().promise_prototype.clone()),
        Slots::Promise(Promise::default()),
    );
    hooks::tell_new_promise(&promise, parent);
    promise
}

/// Stops a rejection from being reported when nothing handles it.
pub(crate) fn mark_handled(promise: &Object) {
    slots(promise).handled.set(true);
}

fn slots(promise: &Object) -> &Promise {
    match promise.slots() {
        Slots::Promise(slots) => slots,
        _ => unreachable!("only called with promises"),
    }
}

pub(crate) fn is_promise(value: &Value) -> bool {
    matches!(value, Value::Object(object) if matches!(object.slots(), Slots::Promise(_)))
}

/// What says to resolving functions of a promise that are made now if they were used:
/// `[[AlreadyResolved]]`.
pub(crate) fn turn(promise: &Object) -> u32 {
    slots(promise).used.get()
}

/// Uses the resolving functions with this [`turn`]. `false` if they already were.
pub(crate) fn use_turn(promise: &Object, turn: u32) -> bool {
    let used = &slots(promise).used;
    let is_first = used.get() == turn;
    if is_first {
        used.set(turn + 1);
    }
    is_first
}

pub(crate) fn is_pending(promise: &Object) -> bool {
    matches!(&*slots(promise).state.borrow(), State::Pending(_))
}

/// Whether a promise is rejected.
pub(crate) fn is_rejected(promise: &Object) -> bool {
    matches!(&*slots(promise).state.borrow(), State::Rejected(_))
}

fn settle(promise: &Object, outcome: Completion) {
    hooks::tell_settled(promise);
    let slots = slots(promise);
    let state = match &outcome {
        Ok(value) => State::Fulfilled(value.clone()),
        Err(throw) => State::Rejected(throw.value().clone()),
    };
    promise.will_hold(outcome.as_ref().unwrap_or_else(Throw::value));
    let State::Pending(reactions) = slots.state.replace(state) else {
        unreachable!("promises settle once");
    };
    if outcome.is_err() && !slots.handled.get() {
        UNHANDLED.with_borrow_mut(|unhandled| {
            unhandled.push_back((promise.clone(), async_context()));
        });
    }
    reactions.enqueue(outcome);
}

/// `FulfillPromise`.
pub(crate) fn fulfill_promise(promise: &Object, value: Value) {
    settle(promise, Ok(value));
}

/// `RejectPromise`.
pub(crate) fn reject_promise(promise: &Object, reason: Value) {
    settle(promise, Err(Throw::new(reason)));
}

/// What a promise's resolve function does the first time.
pub(crate) fn resolve_promise(promise: &Object, resolution: Value) {
    let Value::Object(thenable) = &resolution else {
        return fulfill_promise(promise, resolution);
    };
    if thenable == promise {
        let throw = error::type_error("Chaining cycle detected for promise #<Promise>");
        return reject_promise(promise, throw.into_value());
    }
    let then = match get_v_at(&resolution, site!("then")) {
        Ok(then) => then,
        Err(throw) => return reject_promise(promise, throw.into_value()),
    };
    if then.as_callable().is_none() {
        return fulfill_promise(promise, resolution);
    }
    if !hooks::hears_promises() && is_unpatched(thenable) {
        // The same as below, without the functions that only `then` gets to see.
        let (promise, thenable, context) = (promise.clone(), thenable.clone(), async_context());
        enqueue_job(move || {
            if is_unpatched(&thenable) {
                let reaction = Reaction {
                    capability: None,
                    handler: Handler::Adopt(promise),
                    context,
                };
                perform_then(&thenable, reaction);
            } else {
                run_in(context, || call_then(&promise, &thenable.into(), &then));
            }
        });
        return;
    }
    // NewPromiseResolveThenableJob.
    let (promise, then) = (promise.clone(), bind_async_context(then));
    enqueue_job(move || {
        let own = Value::from(&promise);
        hooks::within_promise(Some(&own), || call_then(&promise, &resolution, &then));
    });
}

/// What a `NewPromiseResolveThenableJob` does.
fn call_then(promise: &Object, thenable: &Value, then: &Value) {
    let (resolve, reject) = create_resolving_functions(promise);
    if let Err(throw) = crate::call(then, thenable, &[resolve.into(), (&reject).into()]) {
        let _ = reject.call(&Value::Undefined, &[throw.into_value()]);
    }
}

/// Whether an object is a promise of `%Promise%` for which `then`, `constructor` and the
/// constructor's species are the built-in ones.
pub(crate) fn is_unpatched(object: &Object) -> bool {
    let intrinsics = intrinsics();
    matches!(object.slots(), Slots::Promise(_))
        && object.inherits_from(&intrinsics.promise_prototype)
        && !object.plain_properties().is_changed()
        && intrinsics.promise_prototype.is_as_set_up()
        && intrinsics.promise().is_as_set_up()
}

/// `NewPromiseCapability`.
pub(crate) fn new_promise_capability(constructor: &Value) -> Completion<Capability> {
    let Some(constructor) = constructor.as_constructor() else {
        return Err(error::type_error(&format!(
            "{} is not a constructor",
            error::describe(constructor)
        )));
    };
    if *constructor == intrinsics().promise() {
        return Ok(own_capability(None));
    }
    let functions: Rc<RefCell<(Value, Value)>> = Rc::default();
    let executor = {
        let functions = Rc::clone(&functions);
        closure(2, move |call| {
            let mut functions = functions.borrow_mut();
            if !functions.0.is_undefined() || !functions.1.is_undefined() {
                return Err(error::type_error(
                    "Promise executor has already been invoked with non-undefined arguments",
                ));
            }
            *functions = (call.argument(0), call.argument(1));
            Ok(Value::Undefined)
        })
    };
    let promise = constructor.construct(&[executor.into()], constructor)?;
    let (resolve, reject) = functions.take();
    if resolve.as_callable().is_none() || reject.as_callable().is_none() {
        return Err(error::type_error(
            "Promise resolve or reject function is not callable",
        ));
    }
    Ok(Capability {
        promise: promise.into(),
        settling: Settling::Functions(Box::new((resolve, reject))),
    })
}

/// `NewPromiseCapability(%Promise%)`, for a promise that may be derived from another.
pub(crate) fn own_capability(parent: Option<&Object>) -> Capability {
    Capability {
        promise: derived_promise(parent).into(),
        settling: Settling::Directly,
    }
}

/// `PromiseResolve`.
pub(crate) fn promise_resolve(constructor: &Object, value: &Value) -> Completion {
    if is_promise(value) {
        if *constructor == intrinsics().promise()
            && matches!(value, Value::Object(promise) if is_unpatched(promise))
        {
            return Ok(value.clone());
        }
        let own = get_v_at(value, site!("constructor"))?;
        if matches!(&own, Value::Object(own) if own == constructor) {
            return Ok(value.clone());
        }
    }
    let capability = new_promise_capability(&constructor.into())?;
    capability.resolve(value.clone())?;
    Ok(capability.promise)
}

pub(crate) fn perform_then(promise: &Object, reaction: Reaction) {
    let slots = slots(promise);
    let can_be_traced = !matches!(reaction.handler, Handler::Native(_));
    let mut state = slots.state.borrow_mut();
    let outcome = match &mut *state {
        State::Pending(reactions) => {
            reactions.push(reaction);
            slots.handled.set(true);
            drop(state);
            if can_be_traced {
                promise.add_candidate();
            }
            return;
        }
        State::Fulfilled(value) => Ok(value.clone()),
        State::Rejected(reason) => Err(Throw::new(reason.clone())),
    };
    drop(state);
    slots.handled.set(true);
    if slots.is_told.take() {
        HANDLED_LATE.with_borrow_mut(|late| late.push(promise.clone()));
    }
    enqueue_reaction(reaction, outcome);
}

/// `PerformPromiseThen`.
pub(crate) fn perform_promise_then(
    promise: &Object,
    on_fulfilled: Value,
    on_rejected: Value,
    capability: Option<Capability>,
) {
    let callable = |handler: Value| {
        if handler.as_callable().is_some() {
            handler
        } else {
            Value::Undefined
        }
    };
    perform_then(
        promise,
        Reaction {
            capability,
            handler: Handler::Functions(callable(on_fulfilled), callable(on_rejected)),
            context: async_context(),
        },
    );
}

/// `PerformPromiseThen`, for the runtime itself.
pub(crate) fn then_native(promise: &Object, handler: impl FnOnce(Completion) + 'static) {
    then_handle(promise, Handler::Native(Box::new(handler)));
}

/// [`then_native`] for any handler.
pub(crate) fn then_handle(promise: &Object, handler: Handler) {
    // The specification has no promise for this. V8 makes one for hooks.
    let capability = hooks::hears_promises().then(|| own_capability(Some(promise)));
    perform_then(
        promise,
        Reaction {
            capability,
            handler,
            context: async_context(),
        },
    );
}

/// `Await` of a promise.
pub(crate) fn then_go_on(promise: &Object, waiting: Waiting) {
    then_handle(promise, Handler::Await(waiting));
}

/// What awaiting a value gives, if that is known already and takes only one job to find out.
pub(crate) fn ready_value(value: &Value) -> Option<Value> {
    let Value::Object(object) = value else {
        return Some(value.clone());
    };
    if !is_unpatched(object) {
        return None;
    }
    match &*slots(object).state.borrow() {
        State::Fulfilled(value) => Some(value.clone()),
        _ => None,
    }
}

/// `Await` of what isn't a promise or a fulfilled one.
pub(crate) fn go_on(waiting: Waiting, value: Value) {
    enqueue(Job::GoOn(waiting, async_context(), Ok(value)));
}

/// Runs a handler of the runtime in a job of its own.
pub(crate) fn enqueue_handler(handler: Handler, outcome: Completion) {
    if let Handler::Object(object) = handler {
        object.settle(outcome);
        return;
    }
    enqueue_reaction(Reaction::new(handler, async_context()), outcome);
}

pub(crate) fn enqueue_reaction(reaction: Reaction, outcome: Completion) {
    match reaction {
        Reaction {
            handler: Handler::Object(object),
            ..
        } => object.settle(outcome),
        Reaction {
            capability: None,
            handler: Handler::Await(waiting),
            context,
        } => enqueue(Job::GoOn(waiting, context, outcome)),
        Reaction {
            capability: None,
            handler: Handler::Job(follower),
            context: Value::Undefined,
        } => enqueue(Job::Follow(follower, outcome)),
        reaction => enqueue(Job::Reaction(reaction, outcome)),
    }
}

impl Handler {
    /// Runs a handler of the runtime, in a job of its own.
    pub(crate) fn run(self, outcome: Completion) {
        match self {
            Self::Await(waiting) => waiting.go_on_in_job(outcome),
            Self::Generator(object) => async_generator_go_on(&object, outcome),
            Self::Element(all, index) => {
                all.element_settled(index, outcome);
                if all.is_pending() {
                    // It has what only this job had, which may lead back to it.
                    heap::add_candidate(Reference::instance(&all));
                }
            }
            Self::Native(handler) => handler(outcome),
            Self::Library(step) => step.go_on(outcome),
            Self::Object(object) | Self::Job(object) => object.settle(outcome),
            Self::Adopt(promise) => match outcome {
                Ok(value) => resolve_promise(&promise, value),
                Err(throw) => reject_promise(&promise, throw.into_value()),
            },
            Self::Functions(..) | Self::Fulfilled(_) | Self::Rejected(_) | Self::Finally(_) => {
                unreachable!("only `run_reaction` calls functions")
            }
        }
    }
}

fn run_reaction(reaction: Reaction, outcome: Completion) {
    let Reaction {
        capability,
        handler,
        context,
    } = reaction;
    let handler = match handler {
        Handler::Functions(on_fulfilled, _) if outcome.is_ok() => {
            Some(Callback::Value(on_fulfilled))
        }
        Handler::Functions(_, on_rejected) => Some(Callback::Value(on_rejected)),
        Handler::Fulfilled(code) => outcome.is_ok().then_some(Callback::Code(code)),
        Handler::Rejected(code) => outcome.is_err().then_some(Callback::Code(code)),
        Handler::Finally(handler) => {
            if let Some(capability) = capability {
                run_finally(&capability, &handler, context, outcome);
            }
            return;
        }
        handler => {
            run_in(context, || handler.run(outcome));
            if let Some(capability) = capability {
                let _ = capability.resolve(Value::Undefined);
            }
            return;
        }
    };
    let result = match handler {
        None | Some(Callback::Value(Value::Undefined)) => outcome,
        Some(handler) => {
            let argument = outcome.unwrap_or_else(Throw::into_value);
            handler.call(&context, &[argument])
        }
    };
    let Some(capability) = capability else {
        return;
    };
    let _ = match result {
        Ok(value) => capability.resolve(value),
        Err(throw) => capability.reject(throw.into_value()),
    };
}

/// `promise.finally(handler)`, if both that and `then` are the built-in ones.
pub(crate) fn finally_unpatched(promise: &Object, handler: &Value) -> Option<Value> {
    if handler.as_callable().is_none() || hooks::hears_promises() || !is_unpatched(promise) {
        return None;
    }
    let handler = Handler::Finally(Callback::Value(handler.clone()));
    Some(derive(promise, handler))
}

/// What a method of `promise` returns whose function is in `handler`.
fn derive(promise: &Object, handler: Handler) -> Value {
    let capability = own_capability(Some(promise));
    let result = capability.promise.clone();
    let reaction = Reaction {
        capability: Some(capability),
        handler,
        context: async_context(),
    };
    perform_then(promise, reaction);
    result
}

/// The promise that a method of compiled code is called on, if it can take a [`JobCode`].
#[inline]
fn takes_code<'v>(method: &Method<'v>) -> Option<&'v Object> {
    match method.this() {
        // If the promise still has the language's methods, that is what `method` is.
        Value::Object(promise)
            if !cfg!(feature = "callers") && !hooks::hears_promises() && is_unpatched(promise) =>
        {
            Some(promise)
        }
        _ => None,
    }
}

impl Method<'_> {
    /// `value.then(function)`, for a function that is written there.
    pub fn then<C: Capturing>(&self, function: Later<C>, source: &str) -> Completion {
        match takes_code(self) {
            Some(promise) => Ok(derive(promise, Handler::Fulfilled(function.job()))),
            None => self.call(&[function.object().into()], source),
        }
    }

    /// `value.catch(function)`.
    pub fn catch<C: Capturing>(&self, function: Later<C>, source: &str) -> Completion {
        match takes_code(self) {
            Some(promise) => Ok(derive(promise, Handler::Rejected(function.job()))),
            None => self.call(&[function.object().into()], source),
        }
    }

    /// `value.finally(function)`.
    pub fn finally<C: Capturing>(&self, function: Later<C>, source: &str) -> Completion {
        match takes_code(self) {
            Some(promise) => {
                let handler = Handler::Finally(Callback::Code(function.job()));
                Ok(derive(promise, handler))
            }
            None => self.call(&[function.object().into()], source),
        }
    }
}

/// Calls the function that `finally` got, and settles the promise of `capability` as the one that
/// `finally` was called on, unless the function throws or returns a promise that is rejected.
///
/// In the specification, two functions made by `finally` do this. Without them, everything still
/// takes as many jobs.
fn run_finally(capability: &Capability, handler: &Callback, context: Value, outcome: Completion) {
    let Value::Object(own) = &capability.promise else {
        unreachable!("promises are objects");
    };
    let result = match handler.call(&context, &[]) {
        Ok(result) => result,
        Err(throw) => return reject_promise(own, throw.into_value()),
    };
    // The program can have changed `then` in the meantime.
    if matches!(result, Value::Object(_)) || !is_unpatched(own) {
        let waited = run_in(context, || {
            let waited = promise_resolve(&intrinsics().promise(), &result)?;
            let give = closure(0, move |_| outcome.clone());
            invoke(&waited, &key!("then"), &[give.into()])
        });
        return match waited {
            Ok(waited) => resolve_promise(own, waited),
            Err(throw) => reject_promise(own, throw.into_value()),
        };
    }
    if matches!(outcome, Ok(Value::Object(_))) {
        // The value's `then` is read twice.
        let given = new_promise();
        let give = Reaction::new(Handler::Adopt(given.clone()), context);
        enqueue_reaction(give, outcome);
        return resolve_promise(own, given.into());
    }
    let settle = Reaction::new(Handler::Adopt(own.clone()), context);
    enqueue_job(move || enqueue_reaction(settle, outcome));
}

/// The `Promise` constructor.
pub(crate) fn construct(executor: &Value, new_target: Option<&Object>) -> Completion {
    let Some(new_target) = new_target else {
        return Err(error::type_error(
            "Promise constructor cannot be invoked without 'new'",
        ));
    };
    if executor.as_callable().is_none() {
        return Err(error::type_error(&format!(
            "Promise resolver {} is not a function",
            error::describe(executor)
        )));
    }
    let prototype = get_prototype_from_constructor(new_target, &intrinsics().promise_prototype)?;
    let promise = Object::with_slots(Some(prototype), Slots::Promise(Promise::default()));
    hooks::tell_new_promise(&promise, None);
    let (resolve, reject) = create_resolving_functions(&promise);
    if let Err(throw) = crate::call(
        executor,
        &Value::Undefined,
        &[resolve.into(), (&reject).into()],
    ) {
        reject.call(&Value::Undefined, &[throw.into_value()])?;
    }
    Ok(promise.into())
}

/// `new Promise(executor)`, with what a function does that is written there.
pub fn promise_with(executor: impl FnOnce(Value, Value) -> Completion) -> Value {
    let promise = new_promise();
    let (resolve, reject) = create_resolving_functions(&promise);
    if let Err(throw) = executor(resolve.into(), (&reject).into()) {
        let _ = reject.call(&Value::Undefined, &[throw.into_value()]);
    }
    promise.into()
}

/// The same for a function that doesn't use its second parameter.
pub fn promise_resolved_by(executor: impl FnOnce(Value) -> Completion) -> Value {
    let promise = new_promise();
    let turn = turn(&promise);
    if let Err(throw) = executor(create_resolving_function(&promise, false).into())
        && use_turn(&promise, turn)
    {
        reject_promise(&promise, throw.into_value());
    }
    promise.into()
}

/// `promise.then(…)`.
pub(crate) fn then(promise: &Value, on_fulfilled: Value, on_rejected: Value) -> Completion {
    let Value::Object(object) = promise else {
        return Err(incompatible(promise));
    };
    if !is_promise(promise) {
        return Err(incompatible(promise));
    }
    let capability = if is_unpatched(object) {
        own_capability(Some(object))
    } else {
        let constructor = crate::species_constructor(object, &intrinsics().promise())?;
        if constructor == intrinsics().promise() {
            own_capability(Some(object))
        } else {
            new_promise_capability(&constructor.into())?
        }
    };
    let result = capability.promise.clone();
    perform_promise_then(object, on_fulfilled, on_rejected, Some(capability));
    Ok(result)
}

fn incompatible(value: &Value) -> Throw {
    error::type_error(&format!(
        "Method Promise.prototype.then called on incompatible receiver {}",
        error::describe(value)
    ))
}

/// The species getter: `return this`.
pub(crate) fn species_key() -> crate::PropertyKey {
    Symbol::species().into()
}

/// Stops a rejection of the promise that an async function returned from being reported.
pub fn set_handled(promise: &Value) {
    if let Value::Object(object) = promise
        && is_promise(promise)
    {
        mark_handled(object);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[test]
    fn job_count_tracks_idle_run_and_clear() {
        clear_jobs();
        assert!(is_idle());
        let ran = Rc::new(Cell::new(false));
        let flag = ran.clone();
        enqueue_job(move || flag.set(true));
        assert!(!is_idle());
        run_jobs();
        assert!(ran.get());
        assert!(is_idle());

        let skipped = Rc::new(Cell::new(false));
        let flag = skipped.clone();
        enqueue_job(move || flag.set(true));
        assert!(!is_idle());
        clear_jobs();
        assert!(is_idle());
        run_jobs();
        assert!(!skipped.get());
    }

    #[test]
    fn reactions_preserve_order_across_inline_and_many_transitions() {
        clear_jobs();
        heap::start();
        let _ = intrinsics();

        // Adopt -> Many transition resolves the adopted promise and keeps FIFO order.
        let source = new_promise();
        let adopted = new_promise();
        let order: Rc<RefCell<Vec<&'static str>>> = Rc::default();

        let order_adopted = order.clone();
        then_native(&adopted, move |outcome| {
            assert!(crate::is_strictly_equal(&outcome.unwrap(), 42.0));
            order_adopted.borrow_mut().push("adopted");
        });
        then_handle(&source, Handler::Adopt(adopted));
        let order_second = order.clone();
        then_native(&source, move |outcome| {
            assert!(crate::is_strictly_equal(&outcome.unwrap(), 42.0));
            order_second.borrow_mut().push("second");
        });
        fulfill_promise(&source, 42.0.into());
        run_jobs();
        assert_eq!(order.borrow().as_slice(), ["second", "adopted"]);

        // One -> Many transition runs both handlers in FIFO order.
        let other = new_promise();
        let seen: Rc<RefCell<Vec<&'static str>>> = Rc::default();
        let seen_first = seen.clone();
        let first_fn = crate::native_closure("first", move |call| {
            assert!(crate::is_strictly_equal(call.borrowed(0), 7.0));
            seen_first.borrow_mut().push("first");
            Ok(Value::Undefined)
        });
        perform_promise_then(&other, first_fn, Value::Undefined, None);
        let seen_second = seen.clone();
        then_native(&other, move |outcome| {
            assert!(crate::is_strictly_equal(&outcome.unwrap(), 7.0));
            seen_second.borrow_mut().push("second");
        });
        fulfill_promise(&other, 7.0.into());
        run_jobs();
        assert_eq!(seen.borrow().as_slice(), ["first", "second"]);
    }

    #[test]
    fn settled_promise_perform_then_and_late_handling() {
        clear_jobs();
        heap::start();
        let _ = intrinsics();

        let fulfilled = new_promise();
        fulfill_promise(&fulfilled, 9.0.into());
        let order: Rc<RefCell<Vec<i32>>> = Rc::default();
        let o1 = order.clone();
        then_native(&fulfilled, move |outcome| {
            assert!(crate::is_strictly_equal(&outcome.unwrap(), 9.0));
            o1.borrow_mut().push(1);
        });
        let o2 = order.clone();
        then_native(&fulfilled, move |outcome| {
            assert!(crate::is_strictly_equal(&outcome.unwrap(), 9.0));
            o2.borrow_mut().push(2);
        });
        assert!(!is_idle());
        run_jobs();
        assert_eq!(order.borrow().as_slice(), [1, 2]);

        let rejected = new_promise();
        reject_promise(&rejected, Value::String("oops".into()));
        let (unhandled, throw, _) = take_unhandled_rejection().expect("unhandled rejection");
        assert_eq!(unhandled, rejected);
        assert!(matches!(throw.value(), Value::String(s) if s == "oops"));

        let saw_reason = Rc::new(Cell::new(false));
        let flag = saw_reason.clone();
        then_native(&rejected, move |outcome| {
            let err = outcome.unwrap_err();
            assert!(matches!(err.value(), Value::String(s) if s == "oops"));
            flag.set(true);
        });
        let late = take_handled_late();
        assert_eq!(late, [rejected]);
        run_jobs();
        assert!(saw_reason.get());
        assert!(is_idle());
    }
}
