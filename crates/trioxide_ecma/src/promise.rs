//! Promises and jobs (ECMA-262 §27.2, §9.5).

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

use crate::{
    Completion, Object, Symbol, Throw, Value,
    builtins::Slots,
    context::{self, bind_async_context},
    error,
    function::{closure, get_prototype_from_constructor},
    get_v, key,
    realm::intrinsics,
    trace::{Trace, Tracer},
};

/// A promise's internal slots.
#[derive(Debug, Default)]
pub(crate) struct Promise {
    pub(crate) state: RefCell<State>,
    handled: Cell<bool>,
}

/// `[[PromiseState]]`, with what belongs to it.
#[derive(Debug)]
pub(crate) enum State {
    Pending(Vec<Reaction>),
    Fulfilled(Value),
    Rejected(Value),
}

impl Default for State {
    fn default() -> Self {
        Self::Pending(Vec::new())
    }
}

/// A `PromiseCapability` Record.
#[derive(Debug, Clone)]
pub(crate) struct Capability {
    pub(crate) promise: Value,
    pub(crate) resolve: Value,
    pub(crate) reject: Value,
}

/// The fulfil and reject `PromiseReaction` Records made by one `then`.
#[derive(Clone)]
pub(crate) struct Reaction {
    capability: Option<Capability>,
    handler: Handler,
}

impl std::fmt::Debug for Reaction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reaction").finish_non_exhaustive()
    }
}

#[derive(Clone)]
enum Handler {
    /// `onFulfilled` and `onRejected`: each a function or `undefined`.
    Functions(Value, Value),
    /// The runtime continues with the outcome, as `Await` does.
    Native(Rc<dyn Fn(Completion)>),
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

impl Trace for Capability {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        self.promise.trace(tracer);
        self.resolve.trace(tracer);
        self.reject.trace(tracer);
    }
}

impl Trace for Reaction {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        self.capability.trace(tracer);
        if let Handler::Functions(on_fulfilled, on_rejected) = &self.handler {
            on_fulfilled.trace(tracer);
            on_rejected.trace(tracer);
        }
    }
}

type Job = Box<dyn FnOnce()>;

thread_local! {
    static JOBS: RefCell<VecDeque<Job>> = RefCell::default();
    static UNHANDLED: RefCell<Vec<Object>> = RefCell::default();
}

/// `HostEnqueuePromiseJob`.
pub(crate) fn enqueue_job(job: impl FnOnce() + 'static) {
    JOBS.with_borrow_mut(|jobs| jobs.push_back(Box::new(job)));
}

/// Runs jobs until there are none.
pub(crate) fn run_jobs() {
    while let Some(job) = JOBS.with_borrow_mut(VecDeque::pop_front) {
        job();
        context::clear();
    }
}

/// Forgets every job and rejection, for a program that ends.
pub(crate) fn clear_jobs() {
    drop(JOBS.take());
    drop(UNHANDLED.take());
}

/// The reason of the first promise that was rejected and has no handler, if any
/// (`HostPromiseRejectionTracker`).
pub(crate) fn take_unhandled_rejection() -> Option<(Object, Throw)> {
    let unhandled = UNHANDLED.with_borrow_mut(std::mem::take);
    unhandled
        .iter()
        .find_map(|promise| match &*slots(promise).state.borrow() {
            State::Rejected(reason) if !slots(promise).handled.get() => {
                Some((promise.clone(), Throw(reason.clone())))
            }
            _ => None,
        })
}

/// A pending promise of `%Promise%`.
pub(crate) fn new_promise() -> Object {
    Object::with_slots(
        Some(intrinsics().promise_prototype.clone()),
        Slots::Promise(Promise::default()),
    )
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

pub(crate) fn is_pending(promise: &Object) -> bool {
    matches!(&*slots(promise).state.borrow(), State::Pending(_))
}

fn settle(promise: &Object, outcome: &Completion) {
    let slots = slots(promise);
    let state = match outcome {
        Ok(value) => State::Fulfilled(value.clone()),
        Err(Throw(reason)) => State::Rejected(reason.clone()),
    };
    let (Ok(value) | Err(Throw(value))) = outcome;
    promise.will_hold(value);
    let State::Pending(reactions) = slots.state.replace(state) else {
        unreachable!("promises settle once");
    };
    if outcome.is_err() && !slots.handled.get() {
        UNHANDLED.with_borrow_mut(|unhandled| unhandled.push(promise.clone()));
    }
    for reaction in reactions {
        enqueue_reaction(reaction, outcome.clone());
    }
}

/// `FulfillPromise`.
pub(crate) fn fulfill_promise(promise: &Object, value: Value) {
    settle(promise, &Ok(value));
}

/// `RejectPromise`.
pub(crate) fn reject_promise(promise: &Object, reason: Value) {
    settle(promise, &Err(Throw(reason)));
}

/// What a promise's resolve function does the first time.
pub(crate) fn resolve_promise(promise: &Object, resolution: Value) {
    let Value::Object(thenable) = &resolution else {
        return fulfill_promise(promise, resolution);
    };
    if thenable == promise {
        let Throw(reason) = error::type_error("Chaining cycle detected for promise #<Promise>");
        return reject_promise(promise, reason);
    }
    let then = match get_v(&resolution, &key!("then")) {
        Ok(then) => then,
        Err(Throw(reason)) => return reject_promise(promise, reason),
    };
    if then.as_callable().is_none() {
        return fulfill_promise(promise, resolution);
    }
    // NewPromiseResolveThenableJob.
    let (promise, then) = (promise.clone(), bind_async_context(then));
    enqueue_job(move || {
        let (resolve, reject) = create_resolving_functions(&promise);
        if let Err(Throw(reason)) =
            crate::call(&then, &resolution, &[resolve.into(), (&reject).into()])
        {
            let _ = reject.call(&Value::Undefined, &[reason]);
        }
    });
}

/// `CreateResolvingFunctions`.
pub(crate) fn create_resolving_functions(promise: &Object) -> (Object, Object) {
    let already_resolved = Rc::new(Cell::new(false));
    let resolve = {
        let (promise, already_resolved) = (promise.clone(), Rc::clone(&already_resolved));
        closure(1, move |call| {
            if !already_resolved.replace(true) {
                resolve_promise(&promise, call.argument(0));
            }
            Ok(Value::Undefined)
        })
    };
    let promise = promise.clone();
    let reject = closure(1, move |call| {
        if !already_resolved.replace(true) {
            reject_promise(&promise, call.argument(0));
        }
        Ok(Value::Undefined)
    });
    (resolve, reject)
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
        let promise = new_promise();
        let (resolve, reject) = create_resolving_functions(&promise);
        return Ok(Capability {
            promise: promise.into(),
            resolve: resolve.into(),
            reject: reject.into(),
        });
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
        resolve,
        reject,
    })
}

/// `PromiseResolve`.
pub(crate) fn promise_resolve(constructor: &Object, value: &Value) -> Completion {
    if is_promise(value) {
        let own = get_v(value, &key!("constructor"))?;
        if matches!(&own, Value::Object(own) if own == constructor) {
            return Ok(value.clone());
        }
    }
    let capability = new_promise_capability(&constructor.into())?;
    crate::call(
        &capability.resolve,
        &Value::Undefined,
        std::slice::from_ref(value),
    )?;
    Ok(capability.promise)
}

fn perform_then(promise: &Object, reaction: Reaction) {
    let slots = slots(promise);
    if is_pending(promise) && matches!(reaction.handler, Handler::Functions(..)) {
        promise.add_candidate();
    }
    let outcome = match &mut *slots.state.borrow_mut() {
        State::Pending(reactions) => {
            reactions.push(reaction);
            slots.handled.set(true);
            return;
        }
        State::Fulfilled(value) => Ok(value.clone()),
        State::Rejected(reason) => Err(Throw(reason.clone())),
    };
    slots.handled.set(true);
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
            bind_async_context(handler)
        } else {
            Value::Undefined
        }
    };
    perform_then(
        promise,
        Reaction {
            capability,
            handler: Handler::Functions(callable(on_fulfilled), callable(on_rejected)),
        },
    );
}

/// `PerformPromiseThen`, for the runtime itself.
pub(crate) fn then_native(promise: &Object, handler: impl Fn(Completion) + 'static) {
    let handler: Rc<dyn Fn(Completion)> = match context::runner() {
        None => Rc::new(handler),
        Some(run) => Rc::new(move |outcome| run(&|| handler(outcome.clone()))),
    };
    perform_then(
        promise,
        Reaction {
            capability: None,
            handler: Handler::Native(handler),
        },
    );
}

/// `NewPromiseReactionJob`.
fn enqueue_reaction(reaction: Reaction, outcome: Completion) {
    enqueue_job(move || {
        let (on_fulfilled, on_rejected) = match reaction.handler {
            Handler::Native(handler) => return handler(outcome),
            Handler::Functions(on_fulfilled, on_rejected) => (on_fulfilled, on_rejected),
        };
        let handler = if outcome.is_ok() {
            on_fulfilled
        } else {
            on_rejected
        };
        let result = if handler.is_undefined() {
            outcome
        } else {
            let (Ok(argument) | Err(Throw(argument))) = outcome;
            crate::call(&handler, &Value::Undefined, &[argument])
        };
        let Some(capability) = reaction.capability else {
            return;
        };
        let _ = match result {
            Ok(value) => crate::call(&capability.resolve, &Value::Undefined, &[value]),
            Err(Throw(reason)) => crate::call(&capability.reject, &Value::Undefined, &[reason]),
        };
    });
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
    let (resolve, reject) = create_resolving_functions(&promise);
    if let Err(Throw(reason)) = crate::call(
        executor,
        &Value::Undefined,
        &[resolve.into(), (&reject).into()],
    ) {
        reject.call(&Value::Undefined, &[reason])?;
    }
    Ok(promise.into())
}

/// `promise.then(…)`.
pub(crate) fn then(promise: &Value, on_fulfilled: Value, on_rejected: Value) -> Completion {
    let Value::Object(object) = promise else {
        return Err(incompatible(promise));
    };
    if !is_promise(promise) {
        return Err(incompatible(promise));
    }
    let constructor = crate::species_constructor(object, &intrinsics().promise())?;
    let capability = new_promise_capability(&constructor.into())?;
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
