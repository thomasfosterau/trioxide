//! Promises and jobs (ECMA-262 §27.2, §9.5).

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

use crate::{
    Completion, Object, Symbol, Throw, Value,
    builtins::Slots,
    context::{self, async_context, bind_async_context, run_in},
    error,
    function::{closure, get_prototype_from_constructor},
    get_v_at, hooks,
    realm::intrinsics,
    site,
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
    settling: Settling,
}

/// How to settle the promise of a capability.
#[derive(Debug, Clone)]
enum Settling {
    /// `[[Resolve]]` and `[[Reject]]`.
    Functions(Value, Value),
    /// It is a promise of `%Promise%` whose functions nothing asked for, so nothing else can
    /// settle it.
    Directly,
}

impl Capability {
    /// Calls `[[Resolve]]`. One of this and [`reject`](Self::reject) can be called once.
    pub(crate) fn resolve(&self, value: Value) -> Completion<()> {
        match (&self.settling, &self.promise) {
            (Settling::Functions(resolve, _), _) => {
                crate::call(resolve, &Value::Undefined, &[value]).map(drop)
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
            (Settling::Functions(_, reject), _) => {
                crate::call(reject, &Value::Undefined, &[reason]).map(drop)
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
            self.settling = Settling::Functions(resolve.into(), reject.into());
        }
        match &self.settling {
            Settling::Functions(resolve, reject) => (resolve.clone(), reject.clone()),
            Settling::Directly => unreachable!("replaced above"),
        }
    }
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
    /// Another promise of `%Promise%` was resolved to this one, in an async context, and settles
    /// in the same way.
    Adopt(Object, Value),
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
        if let Settling::Functions(resolve, reject) = &self.settling {
            resolve.trace(tracer);
            reject.trace(tracer);
        }
    }
}

impl Trace for Reaction {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        self.capability.trace(tracer);
        match &self.handler {
            Handler::Functions(on_fulfilled, on_rejected) => {
                on_fulfilled.trace(tracer);
                on_rejected.trace(tracer);
            }
            Handler::Adopt(promise, context) => {
                promise.trace(tracer);
                context.trace(tracer);
            }
            Handler::Native(_) => {}
        }
    }
}

type Job = Box<dyn FnOnce()>;

thread_local! {
    static JOBS: RefCell<VecDeque<Job>> = RefCell::default();
    /// With the contexts that they were rejected in.
    static UNHANDLED: RefCell<Vec<(Object, Value)>> = RefCell::default();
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

/// The first promise that was rejected and has no handler, if any, with the reason and the context
/// (`HostPromiseRejectionTracker`).
pub(crate) fn take_unhandled_rejection() -> Option<(Object, Throw, Value)> {
    let unhandled = UNHANDLED.with_borrow_mut(std::mem::take);
    unhandled
        .iter()
        .find_map(|(promise, context)| match &*slots(promise).state.borrow() {
            State::Rejected(reason) if !slots(promise).handled.get() => {
                Some((promise.clone(), Throw::new(reason.clone()), context.clone()))
            }
            _ => None,
        })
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

pub(crate) fn is_pending(promise: &Object) -> bool {
    matches!(&*slots(promise).state.borrow(), State::Pending(_))
}

fn settle(promise: &Object, outcome: &Completion) {
    hooks::tell_settled(promise);
    let slots = slots(promise);
    let state = match outcome {
        Ok(value) => State::Fulfilled(value.clone()),
        Err(throw) => State::Rejected(throw.value().clone()),
    };
    promise.will_hold(outcome.as_ref().unwrap_or_else(Throw::value));
    let State::Pending(reactions) = slots.state.replace(state) else {
        unreachable!("promises settle once");
    };
    if outcome.is_err() && !slots.handled.get() {
        UNHANDLED.with_borrow_mut(|unhandled| unhandled.push((promise.clone(), async_context())));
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
    settle(promise, &Err(Throw::new(reason)));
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
                let handler = Handler::Adopt(promise, context);
                perform_then(
                    &thenable,
                    Reaction {
                        capability: None,
                        handler,
                    },
                );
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
        settling: Settling::Functions(resolve, reject),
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

fn perform_then(promise: &Object, reaction: Reaction) {
    let slots = slots(promise);
    if is_pending(promise) && !matches!(reaction.handler, Handler::Native(_)) {
        promise.add_candidate();
    }
    let outcome = match &mut *slots.state.borrow_mut() {
        State::Pending(reactions) => {
            reactions.push(reaction);
            slots.handled.set(true);
            return;
        }
        State::Fulfilled(value) => Ok(value.clone()),
        State::Rejected(reason) => Err(Throw::new(reason.clone())),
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
    // The specification has no promise for this. V8 makes one for hooks.
    let capability = hooks::hears_promises().then(|| own_capability(Some(promise)));
    let handler: Rc<dyn Fn(Completion)> = match context::runner() {
        None => Rc::new(handler),
        Some(run) => Rc::new(move |outcome| run(&|| handler(outcome.clone()))),
    };
    perform_then(
        promise,
        Reaction {
            capability,
            handler: Handler::Native(handler),
        },
    );
}

/// `NewPromiseReactionJob`.
fn enqueue_reaction(reaction: Reaction, outcome: Completion) {
    enqueue_job(move || {
        let promise = reaction.capability.as_ref().map(|own| own.promise.clone());
        hooks::within_promise(promise.as_ref(), || run_reaction(reaction, outcome));
    });
}

fn run_reaction(reaction: Reaction, outcome: Completion) {
    let (on_fulfilled, on_rejected) = match reaction.handler {
        Handler::Native(handler) => {
            handler(outcome);
            if let Some(capability) = reaction.capability {
                let _ = capability.resolve(Value::Undefined);
            }
            return;
        }
        Handler::Adopt(promise, context) => {
            return run_in(context, || match outcome {
                Ok(value) => resolve_promise(&promise, value),
                Err(throw) => reject_promise(&promise, throw.into_value()),
            });
        }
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
        let argument = outcome.unwrap_or_else(Throw::into_value);
        crate::call(&handler, &Value::Undefined, &[argument])
    };
    let Some(capability) = reaction.capability else {
        return;
    };
    let _ = match result {
        Ok(value) => capability.resolve(value),
        Err(throw) => capability.reject(throw.into_value()),
    };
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
        new_promise_capability(&constructor.into())?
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
