//! Promises that nothing but the code which awaits them can see (ECMA-262 §27.2), without objects.
//!
//! `await Promise.all([f(a), g(b)])` makes a promise for each call of an async function, and one for
//! all of them. As nothing else gets hold of those, a [`Task`] stands for each of the first, and
//! [`All`] for the last. What the functions return keeps its Rust type. The jobs are the same, in
//! the same order.

use std::{
    cell::{Cell, RefCell},
    future::Future,
    pin::{Pin, pin},
    ptr::NonNull,
    rc::Rc,
    task::{Context, Poll, Waker},
};

use crate::{
    Completion, Coroutine, Object, Throw, Value,
    builtins::promise::{aggregate_error, settled},
    context::async_context,
    coroutine::{Body, Ending, Suspended, Suspension, Waiting, would_go_on},
    create_array_from_list,
    function::closure,
    function_result, get_v_at,
    heap::{self, Header},
    instance::{Counted, Cyclic, Instance, Links, Nullable},
    keeping::{Report, Variable},
    list::List,
    promise::{self, Follow, Handler, Reaction, Reactions},
    realm::intrinsics,
    site,
    trace::{Reference, Trace, Tracer},
};

/// `[[PromiseState]]`, with what belongs to it.
enum State {
    Pending(Reactions),
    Fulfilled(Value),
    Rejected(Value),
    /// What a promise with an object says.
    Promise(Object),
    /// A value that `Promise.all` was given, before it looks at it.
    Given(Value),
}

impl Default for State {
    fn default() -> Self {
        Self::Pending(Reactions::None)
    }
}

impl Trace for State {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        match self {
            Self::Pending(reactions) => reactions.trace(tracer),
            Self::Fulfilled(value) | Self::Rejected(value) | Self::Given(value) => {
                value.trace(tracer);
            }
            Self::Promise(promise) => promise.trace(tracer),
        }
    }
}

/// What every such promise has.
#[derive(Default)]
pub(crate) struct Settlement {
    header: Header,
    state: RefCell<State>,
}

impl Settlement {
    fn of(state: State) -> Self {
        Self {
            header: Header::new(),
            state: RefCell::new(state),
        }
    }

    /// Runs `reaction` in a job once this settles.
    pub(crate) fn react(&self, reaction: Reaction) {
        let mut state = self.state.borrow_mut();
        match &mut *state {
            State::Pending(reactions) => reactions.push(reaction),
            State::Fulfilled(value) => {
                promise::enqueue_reaction(Box::new(reaction), Ok(value.clone()));
            }
            State::Rejected(reason) => {
                promise::enqueue_reaction(Box::new(reaction), Err(Throw::new(reason.clone())));
            }
            State::Promise(promise) => {
                let promise = promise.clone();
                drop(state);
                promise::perform_then(&promise, reaction);
            }
            State::Given(value) => {
                let value = std::mem::take(value);
                drop(state);
                self.look_at(value, reaction);
            }
        }
    }

    /// Has `follower` settle in a job once this has.
    fn follow_later(&self, follower: Box<dyn Follow>) {
        let context = async_context();
        if context.is_undefined()
            && let State::Fulfilled(value) = &*self.state.borrow()
        {
            return promise::enqueue_follower(follower, Ok(value.clone()));
        }
        self.react(Reaction::new(Handler::Job(follower), context));
    }

    /// Whether what this is for can lead to others, as far as is known here.
    fn has_references(&self) -> bool {
        match &*self.state.borrow() {
            State::Pending(_) => false,
            State::Fulfilled(value) => matches!(value, Value::Object(_)),
            State::Rejected(_) | State::Promise(_) | State::Given(_) => true,
        }
    }

    /// What `Promise.all` does with something that it is given.
    fn look_at(&self, value: Value, reaction: Reaction) {
        let resolved = match value {
            Value::Object(_) => promise::promise_resolve(&intrinsics().promise(), &value),
            value => Ok(value),
        };
        let state = match resolved {
            Ok(Value::Object(promise)) if promise::is_unpatched(&promise) => {
                State::Promise(promise)
            }
            Ok(promise @ Value::Object(_)) => return call_then(&promise, reaction),
            Ok(value) => State::Fulfilled(value),
            Err(throw) => State::Rejected(throw.into_value()),
        };
        self.state.replace(state);
        self.react(reaction);
    }

    /// Settles this as the promise of an async function whose body ended with `outcome`.
    pub(crate) fn settle(&self, outcome: Completion) {
        let State::Pending(reactions) = self.state.take() else {
            unreachable!("promises settle once");
        };
        let is_handled = !matches!(reactions, Reactions::None);
        let (state, outcome) = match outcome {
            Ok(value) if !matches!(value, Value::Object(_)) => {
                (State::Fulfilled(value.clone()), Ok(value))
            }
            Err(throw) if is_handled => (State::Rejected(throw.value().clone()), Err(throw)),
            // It could be a promise, or something else with a method `then`. The host hears of
            // rejections that nothing handles from objects.
            outcome => {
                let promise = promise::new_promise();
                match outcome {
                    Ok(value) => promise::resolve_promise(&promise, value),
                    Err(throw) => promise::reject_promise(&promise, throw.into_value()),
                }
                for reaction in reactions {
                    promise::perform_then(&promise, *reaction);
                }
                self.state.replace(State::Promise(promise));
                return;
            }
        };
        self.state.replace(state);
        reactions.enqueue(outcome);
    }

    /// Fulfills this with a value that has no method `then`.
    fn fulfill(&self, value: Value) {
        let state = State::Fulfilled(value.clone());
        if let State::Pending(reactions) = self.state.replace(state) {
            reactions.enqueue(Ok(value));
        }
    }

    /// What it is for, if it is fulfilled.
    fn ready_value(&self) -> Option<Value> {
        match &*self.state.borrow() {
            State::Fulfilled(value) => Some(value.clone()),
            State::Promise(promise) => promise::ready_value(&promise.clone().into()),
            _ => None,
        }
    }

    fn is_pending(&self) -> bool {
        matches!(&*self.state.borrow(), State::Pending(_))
    }
}

/// Calls the method `then` of a promise that may have one of the program, which can run what it is
/// given at any time.
fn call_then(promise: &Value, reaction: Reaction) {
    let reaction = Rc::new(Cell::new(Some(reaction)));
    let handler = |settle: fn(Value) -> Completion| {
        let reaction = Rc::clone(&reaction);
        closure(1, move |call| {
            if let Some(reaction) = reaction.take() {
                reaction.run_now(settle(call.argument(0)));
            }
            Ok(Value::Undefined)
        })
    };
    let handlers = [
        handler(Ok).into(),
        handler(|reason| Err(Throw::new(reason))).into(),
    ];
    let called =
        get_v_at(promise, site!("then")).and_then(|then| crate::call(&then, promise, &handlers));
    if let Err(throw) = called
        && let Some(reaction) = reaction.take()
    {
        reaction.run_now(Err(throw));
    }
}

/// A promise without an object, whatever it is for.
pub(crate) trait Settles: Cyclic {
    fn settlement(&self) -> &Settlement;
}

impl Counted for Rc<dyn Settles> {
    fn header(&self) -> &Header {
        (**self).header()
    }

    fn share(&self) -> Rc<dyn Cyclic> {
        self.clone()
    }

    fn is_only(&self) -> bool {
        Rc::strong_count(self) == 1
    }

    fn trace_contents(&self, tracer: &mut Tracer<'_>) {
        crate::instance::trace_contents(&**self, tracer);
    }
}

/// The promise of a call of an async function that returns a `T`.
pub struct Task<T: 'static>(Instance<Promised<T>>);

/// The same promise as a value that programs keep in variables and fields, and compare.
pub struct Promised<T> {
    settlement: Settlement,
    /// What the function returned, unless that could be a promise.
    result: Cell<Option<T>>,
    /// Reports what `result` refers to, if that can lead back here.
    reports: Cell<Option<Reports<T>>>,
}

/// Passes each counted reference that a value has to the links. [`reports!`](crate::reports) makes
/// one.
pub type Reports<T> = fn(&T, &mut Links<'_, '_>);

impl<T: 'static> Cyclic for Promised<T> {
    fn header(&self) -> &Header {
        &self.settlement.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.tracer().cell(&self.settlement.state);
        if let Some(reports) = self.reports.get()
            && let Some(result) = self.result.take()
            && links.is_visiting()
        {
            reports(&result, links);
            self.result.set(Some(result));
        }
    }
}

impl<T: 'static> Settles for Promised<T> {
    fn settlement(&self) -> &Settlement {
        &self.settlement
    }
}

impl<T: 'static> Promised<T> {
    /// `new Promise(executor)`. `executor` gets the promise, and makes the functions that settle
    /// it. If the collector has to see what it is for, `reports` lets it.
    pub fn executed(
        reports: Option<Reports<T>>,
        executor: impl FnOnce(&Instance<Self>) -> Completion,
    ) -> Instance<Self> {
        let task = Task::of(State::default(), None);
        task.0.reports.set(reports);
        if let Err(throw) = executor(&task.0) {
            task.0.reject(throw.into_value());
        }
        task.promise()
    }

    /// What `resolve` does with a value that has no method `then`.
    pub fn resolve(&self, value: T) {
        if self.settlement.is_pending() {
            self.result.set(Some(value));
            self.settlement.settle(Ok(Value::Undefined));
        }
    }

    /// What `reject` does.
    pub fn reject(&self, reason: Value) {
        if self.settlement.is_pending() {
            self.settlement.settle(Err(Throw::new(reason)));
        }
    }
}

impl Promised<Value> {
    /// What `resolve` does with any value.
    pub fn resolve_any(&self, value: Value) {
        if !self.settlement.is_pending() {
            return;
        }
        if !matches!(value, Value::Object(_)) {
            return self.settlement.settle(Ok(value));
        }
        // Looking for its method `then` can run code that calls this again.
        let promise = promise::new_promise();
        let state = State::Promise(promise.clone());
        if let State::Pending(reactions) = self.settlement.state.replace(state) {
            for reaction in reactions {
                promise::perform_then(&promise, *reaction);
            }
        }
        promise::resolve_promise(&promise, value);
    }
}

impl<T> std::fmt::Debug for Promised<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Promised").finish_non_exhaustive()
    }
}

impl<T> std::fmt::Debug for Task<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Task").finish_non_exhaustive()
    }
}

impl<T: 'static> Report for Variable<'_, Task<T>> {
    fn report(&self, links: &mut Links<'_, '_>) {
        links.instance(self.0.0.as_nullable());
    }
}

impl<T: 'static> Task<T> {
    /// Leaves what a body returned in its task.
    pub(crate) fn leave(result: &Cell<Option<T>>, value: T) -> Value {
        result.set(Some(value));
        Value::Undefined
    }

    fn of(state: State, result: Option<T>) -> Self {
        Self(Instance::new(Promised {
            settlement: Settlement::of(state),
            result: Cell::new(result),
            reports: Cell::new(None),
        }))
    }

    /// This as a value.
    #[must_use]
    pub fn promise(self) -> Instance<Promised<T>> {
        if self.0.strong_count() == 1 {
            self.0.header().renew();
        } else {
            // What it will be for is newer than it, and can refer to it.
            heap::add_candidate(Reference::instance(&self.0));
        }
        self.0
    }

    /// The task that such a value is.
    #[must_use]
    pub fn of_promise(promise: Instance<Promised<T>>) -> Self {
        Self(promise)
    }

    /// Lets the collector see what the result refers to.
    #[must_use]
    pub fn tracing(self, reports: Reports<T>) -> Self {
        self.0.reports.set(Some(reports));
        self
    }

    /// `AsyncFunctionStart`: runs an async function's body up to its first `await`. What it returns
    /// can't be a promise.
    pub fn start<F>(body: impl FnOnce(Coroutine) -> F) -> Self
    where
        F: Future<Output = Completion<T>> + 'static,
    {
        Self::start_with(body, Self::leave)
    }

    fn start_with<F>(
        body: impl FnOnce(Coroutine) -> F,
        leave: fn(&Cell<Option<T>>, T) -> Value,
    ) -> Self
    where
        F: Future<Output = Completion<T>> + 'static,
    {
        let task = Self::of(State::default(), None);
        let result = NonNull::from(&task.0.result);
        let body = Suspended::new(|coroutine| {
            // SAFETY: only a `Waiting` runs the body, and that has the task.
            unsafe { Ending::new(body(coroutine), result, leave) }
        });
        Waiting::of_task(body, task.0.clone().into_rc()).start();
        task
    }

    /// Runs the body that `body` gives up to its first `await`. That leaves what the function
    /// returned in the place that `body` gets, or returns it if it can be anything.
    pub(crate) fn start_body(
        coroutine: Coroutine,
        body: impl FnOnce(NonNull<Cell<Option<T>>>) -> Body,
    ) -> Self {
        let task = Self::of(State::default(), None);
        // Only a `Waiting` runs the body, and that has the task.
        let body = body(NonNull::from(&task.0.result));
        let body = Suspended::of(coroutine, body);
        Waiting::of_task(body, task.0.clone().into_rc()).start();
        task
    }

    /// The same for a body that never suspends, which needs no place on the heap.
    pub fn run(body: impl Future<Output = Completion<T>>) -> Self {
        Self::ended(run_through(body))
    }

    pub(crate) fn ended(result: Completion<T>) -> Self {
        match result {
            Ok(value) => Self::settled(value),
            Err(throw) => Self::rejected(throw),
        }
    }

    fn rejected(throw: Throw) -> Self {
        let task = Self::of(State::default(), None);
        task.0.settlement.settle(Err(throw));
        task
    }

    /// A promise for a value that has no method `then`.
    pub fn settled(value: T) -> Self {
        Self::of(State::Fulfilled(Value::Undefined), Some(value))
    }

    /// This, for [`Coroutine::all`].
    #[must_use]
    pub fn element(&self) -> Element {
        Element(self.0.clone().into_rc())
    }

    /// What a function gives that returns a `Promise.all(…)` which nothing else sees. Once all
    /// promises in `group` are fulfilled, `make` turns what they gave into its value.
    pub fn all<G: Group>(group: G, make: fn(G, &Results) -> Completion<T>) -> Self {
        Self::all_with(group, make, Self::leave)
    }

    fn all_with<G: Group>(
        group: G,
        make: fn(G, &Results) -> Completion<T>,
        leave: fn(&Cell<Option<T>>, T) -> Value,
    ) -> Self {
        let task = Self::of(State::default(), None);
        let mut elements = Vec::new();
        group.elements(&mut elements);
        let gathering = Gathering {
            group,
            make,
            leave,
            task: Self(task.0.clone()),
        };
        let all = All::of(
            elements.len(),
            Target::Task(Cell::new(Some(Box::new(gathering)))),
        );
        all.start(elements.into_iter());
        if all.is_pending() {
            // The tasks lead to it, and it to them.
            heap::add_candidate(Reference::instance(&all));
        }
        task
    }

    /// What the function returned, which can only be asked for once, after waiting for it.
    #[must_use]
    pub fn result(self) -> T {
        match self.0.result.take() {
            Some(value) => value,
            None => unreachable!("only taken once the function has returned"),
        }
    }
}

impl<T: Clone + 'static> Task<T> {
    /// [`result`](Self::result) of one that is awaited more than once.
    #[must_use]
    pub fn shared_result(&self) -> T {
        let value = self.0.result.take();
        self.0.result.set(value.clone());
        match value {
            Some(value) => value,
            None => unreachable!("only read once the function has returned"),
        }
    }
}

impl<T: 'static> Task<T> {
    /// An object for this promise, for which `turn` makes any value of what it is for.
    #[must_use]
    pub fn object(self, turn: fn(T) -> Value) -> Value {
        self.object_with(Some(turn))
    }

    fn object_with(self, turn: Option<fn(T) -> Value>) -> Value {
        let promise = promise::new_promise();
        let task = Self(self.0.clone());
        self.follow(Follower {
            task,
            turn,
            promise: promise.clone(),
        });
        promise.into()
    }

    /// Has something settle together with this.
    fn follow(&self, follower: impl Follow + 'static) {
        let handler = Handler::Object(Box::new(follower));
        self.0
            .settlement
            .react(Reaction::new(handler, async_context()));
        self.note_follower();
    }

    /// The same in a job of its own.
    fn follow_later(&self, follower: impl Follow + 'static) {
        self.0.settlement.follow_later(Box::new(follower));
        self.note_follower();
    }

    fn note_follower(&self) {
        if self.0.settlement.is_pending() {
            // What follows it leads back to it.
            heap::add_candidate(Reference::instance(&self.0));
        }
    }

    /// Tells the collector of this once a job has settled it. What it is for is newer than it, and
    /// can refer to it.
    fn note_settled(&self) {
        let can_lead_back = self.0.reports.get().is_some() || self.0.settlement.has_references();
        if can_lead_back && self.0.strong_count() > 1 && !self.0.settlement.is_pending() {
            heap::add_candidate(Reference::instance(&self.0));
        }
    }

    /// The same promise for what `turn` makes of what it is for, which has no method `then`.
    #[must_use]
    pub fn turned<U: 'static>(self, turn: fn(T) -> Completion<U>) -> Task<U> {
        self.turned_with(turn, Task::leave)
    }

    /// The same for any value.
    #[must_use]
    pub fn turned_any(self, turn: fn(T) -> Completion) -> Task<Value> {
        self.turned_with(turn, |_, value| value)
    }

    fn turned_with<U: 'static>(
        self,
        turn: fn(T) -> Completion<U>,
        leave: fn(&Cell<Option<U>>, U) -> Value,
    ) -> Task<U> {
        let rejected = match &*self.0.settlement.state.borrow() {
            State::Promise(promise) if promise::is_rejected(promise) => Some(promise.clone()),
            _ => None,
        };
        if let Some(promise) = rejected {
            return Task::of(State::Promise(promise), None);
        }
        let to = Task::of(State::default(), None);
        if matches!(&*self.0.settlement.state.borrow(), State::Fulfilled(_)) {
            match turn(self.result()) {
                Ok(value) => {
                    let value = leave(&to.0.result, value);
                    to.0.settlement.fulfill(value);
                }
                Err(throw) => to.0.settlement.settle(Err(throw)),
            }
            return to;
        }
        let task = Self(self.0.clone());
        self.follow(Turned {
            task,
            turn,
            leave,
            to: Task(to.0.clone()),
        });
        to
    }
}

/// Gives a promise what a settled one is for, which is the value if that can be anything.
pub type Pass<T, U> = fn(&Task<T>, &Promised<U>, Value) -> Completion<()>;

/// What a call of `then` and so on does once the promise that it is a method of is settled: calls
/// one of the functions `F`, if any, and settles the promise that the call returned.
pub type Derive<T, U, F> = fn(&F, &Task<T>, &Instance<Promised<U>>, Completion) -> Completion<()>;

impl<T: 'static> Task<T> {
    /// The same promise once more.
    #[must_use]
    pub fn share(&self) -> Self {
        Self(self.0.clone())
    }

    /// `promise.then(…)`, `catch(…)` or `finally(…)`, with a function or two that need no objects.
    pub fn derive<U: 'static, F: 'static>(
        self,
        reports: Option<Reports<U>>,
        (functions, function_reports): (F, Reports<F>),
        run: Derive<T, U, F>,
    ) -> Instance<Promised<U>> {
        let to = Task::of(State::default(), None);
        to.0.reports.set(reports);
        let from = self.share();
        self.follow_later(Derivation {
            from,
            to: to.share(),
            functions,
            reports: function_reports,
            run,
        });
        // The job tells the collector of it.
        to.0
    }
}

impl<U: 'static> Promised<U> {
    /// What `resolve` does with another promise.
    pub fn adopt<T: 'static>(to: &Instance<Self>, from: Task<T>, pass: Pass<T, U>) {
        let to = Task(to.clone());
        promise::enqueue_job(move || {
            let follower = Adopting {
                from: from.share(),
                to,
                pass,
            };
            from.follow_later(follower);
        });
    }
}

impl<U: Clone + 'static> Promised<U> {
    /// The end of a `from.finally(…)` whose function returned the promise `waited`. `outcome` is
    /// that of `from`.
    pub fn adopt_after<W: 'static, T: 'static>(
        to: &Instance<Self>,
        waited: &Task<W>,
        from: Task<T>,
        outcome: Completion,
        pass: Pass<T, U>,
    ) {
        let given = Task::of(State::default(), None);
        waited.follow_later(After {
            from,
            outcome,
            to: given.share(),
            pass,
        });
        Self::adopt(to, given, |from, to, value| {
            let result = from.0.result.take();
            from.0.result.set(result.clone());
            to.result.set(result);
            to.settlement.settle(Ok(value));
            Ok(())
        });
    }
}

struct Derivation<T: 'static, U: 'static, F> {
    from: Task<T>,
    to: Task<U>,
    functions: F,
    reports: Reports<F>,
    run: Derive<T, U, F>,
}

impl<T, U, F> Trace for Derivation<T, U, F> {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        tracer.instance(&self.from.0);
        tracer.instance(&self.to.0);
        (self.reports)(&self.functions, &mut Links::new(tracer));
    }
}

impl<T, U, F> Follow for Derivation<T, U, F> {
    fn settle(self: Box<Self>, outcome: Completion) {
        let run = (self.run)(&self.functions, &self.from, &self.to.0, outcome);
        if let Err(throw) = run {
            self.to.0.reject(throw.into_value());
        }
        self.to.note_settled();
    }
}

struct Adopting<T: 'static, U: 'static> {
    from: Task<T>,
    to: Task<U>,
    pass: Pass<T, U>,
}

impl<T, U> Trace for Adopting<T, U> {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        tracer.instance(&self.from.0);
        tracer.instance(&self.to.0);
    }
}

impl<T, U> Follow for Adopting<T, U> {
    fn settle(self: Box<Self>, outcome: Completion) {
        let passed = outcome.and_then(|value| (self.pass)(&self.from, &self.to.0, value));
        if let Err(throw) = passed {
            self.to.0.reject(throw.into_value());
        }
        self.to.note_settled();
    }
}

struct After<T: 'static, U: 'static> {
    from: Task<T>,
    outcome: Completion,
    to: Task<U>,
    pass: Pass<T, U>,
}

impl<T, U> Trace for After<T, U> {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        tracer.instance(&self.from.0);
        tracer.instance(&self.to.0);
        match &self.outcome {
            Ok(value) => value.trace(tracer),
            Err(throw) => throw.value().trace(tracer),
        }
    }
}

impl<T, U> Follow for After<T, U> {
    fn settle(self: Box<Self>, waited: Completion) {
        let Self {
            from,
            outcome,
            to,
            pass,
        } = *self;
        let passed = waited
            .and(outcome)
            .and_then(|value| pass(&from, &to.0, value));
        if let Err(throw) = passed {
            to.0.reject(throw.into_value());
        }
        to.note_settled();
    }
}

/// A [`Task`] for something else made of what another is for.
struct Turned<T: 'static, U: 'static> {
    task: Task<T>,
    turn: fn(T) -> Completion<U>,
    leave: fn(&Cell<Option<U>>, U) -> Value,
    to: Task<U>,
}

impl<T, U> Trace for Turned<T, U> {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        tracer.instance(&self.task.0);
        tracer.instance(&self.to.0);
    }
}

impl<T, U> Follow for Turned<T, U> {
    fn settle(self: Box<Self>, outcome: Completion) {
        let Self {
            task,
            turn,
            leave,
            to: Task(fields),
        } = *self;
        match outcome.and_then(|_| turn(task.result())) {
            Ok(value) => {
                let value = leave(&fields.result, value);
                fields.settlement.fulfill(value);
            }
            Err(throw) => fields.settlement.settle(Err(throw)),
        }
    }
}

/// The object of a [`Task`].
struct Follower<T: 'static> {
    task: Task<T>,
    /// `None` if the promise is for any value.
    turn: Option<fn(T) -> Value>,
    promise: Object,
}

impl<T> Trace for Follower<T> {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        tracer.instance(&self.task.0);
        self.promise.trace(tracer);
    }
}

impl<T> Follow for Follower<T> {
    fn settle(self: Box<Self>, outcome: Completion) {
        let Self {
            task,
            turn,
            promise,
        } = *self;
        match outcome {
            Ok(value) => {
                let value = match turn {
                    Some(turn) => turn(task.result()),
                    None => value,
                };
                promise::fulfill_promise(&promise, value);
            }
            Err(throw) => promise::reject_promise(&promise, throw.into_value()),
        }
    }
}

/// The promises that `list.map(f)` gives for an async `f`, without any for holes.
pub struct Tasks<T: 'static>(Vec<Option<Task<T>>>);

impl<T> std::fmt::Debug for Tasks<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tasks").finish_non_exhaustive()
    }
}

impl<T: 'static> Report for Variable<'_, Tasks<T>> {
    fn report(&self, links: &mut Links<'_, '_>) {
        for task in self.0.0.iter().flatten() {
            links.instance(task.0.as_nullable());
        }
    }
}

impl<T: 'static> Tasks<T> {
    pub(crate) fn new(tasks: Vec<Option<Task<T>>>) -> Self {
        Self(tasks)
    }

    /// These, for [`Coroutine::all`].
    pub fn elements(&self) -> impl ExactSizeIterator<Item = Element> {
        self.0.iter().map(|task| match task {
            Some(task) => task.element(),
            None => Task::settled(()).element(),
        })
    }

    /// The promises in a list.
    pub fn listed<L: List<Element = Nullable<Promised<T>>>>(list: Instance<L>) -> Self {
        let promises = list.iterate();
        Self(
            promises
                .map(|it| it.into_object().map(Task::of_promise))
                .collect(),
        )
    }

    /// What the functions returned, each turned into another type. For holes, that is `undefined`.
    pub fn results<E: Default>(
        self,
        mut turn: impl FnMut(T) -> Completion<E>,
    ) -> Completion<Vec<E>> {
        let tasks = self.0.into_iter();
        tasks
            .map(|task| task.map_or_else(|| Ok(E::default()), |task| turn(task.result())))
            .collect()
    }
}

impl<T: Clone + 'static> Tasks<T> {
    /// [`results`](Self::results) of promises that others can await too.
    pub fn shared_results<E: Default>(
        self,
        mut turn: impl FnMut(T) -> Completion<E>,
    ) -> Completion<Vec<E>> {
        let tasks = self.0.into_iter();
        tasks
            .map(|task| task.map_or_else(|| Ok(E::default()), |task| turn(task.shared_result())))
            .collect()
    }
}

impl Tasks<Value> {
    /// The same for functions that can return anything.
    pub fn values<E>(
        self,
        results: &Results,
        mut turn: impl FnMut(Value) -> Completion<E>,
    ) -> Completion<Vec<E>> {
        (0..self.0.len())
            .map(|index| turn(results.value(index)))
            .collect()
    }
}

impl Task<Value> {
    /// [`start`](Self::start) for a function that can return anything.
    pub fn start_any<F>(body: impl FnOnce(Coroutine) -> F) -> Self
    where
        F: Future<Output = Completion> + 'static,
    {
        Self::start_with(body, |_, value| value)
    }

    /// [`object`](Self::object) for one that can be for anything.
    #[must_use]
    pub fn object_any(self) -> Value {
        self.object_with(None)
    }

    /// [`run`](Self::run) for a function that can return anything.
    pub fn run_any(body: impl Future<Output = Completion>) -> Self {
        let task = Self::of(State::default(), None);
        task.0.settlement.settle(run_through(body));
        task
    }

    /// [`all`](Self::all) for a value that can be anything.
    pub fn all_any<G: Group>(group: G, make: fn(G, &Results) -> Completion) -> Self {
        Self::all_with(group, make, |_, value| value)
    }

    /// [`settled`](Self::settled) for any value.
    #[must_use]
    pub fn settled_any(value: Value) -> Self {
        Self::of(State::Fulfilled(value), None)
    }

    /// Any value that `Promise.all` is given.
    #[must_use]
    pub fn given(value: Value) -> Self {
        Self::of(State::Given(value), None)
    }
}

fn run_through<T>(body: impl Future<Output = Completion<T>>) -> Completion<T> {
    match pin!(body).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(result) => result,
        Poll::Pending => unreachable!("the body has no `await`"),
    }
}

/// One of those that a `Promise.all` waits for.
pub struct Element(Rc<dyn Settles>);

impl std::fmt::Debug for Element {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Element").finish_non_exhaustive()
    }
}

/// Which function of `Promise` combines promises.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Combinator {
    #[default]
    All,
    AllSettled,
    Any,
    Race,
}

/// The promise that `Promise.all` or another of its kind returns.
#[derive(Default)]
pub(crate) struct All {
    settlement: Settlement,
    combinator: Combinator,
    /// `remainingElementsCount`.
    remaining: Cell<usize>,
    /// What those elements gave that aren't in their tasks, by their numbers.
    values: RefCell<Vec<Value>>,
    target: Target,
}

/// What is settled together with an [`All`].
#[derive(Default)]
enum Target {
    /// Nothing: the code that made it waits for it.
    #[default]
    None,
    /// The object that others see, which gets a list of all values.
    Promise(Object),
    /// The [`Task`] that a function returned, until this is settled.
    Task(Cell<Option<Box<dyn Gather>>>),
}

/// The tasks that a [`Task::all`] waits for: `(task, (task, ()))`, or [`Tasks`].
pub trait Group: 'static {
    #[doc(hidden)]
    fn elements(&self, elements: &mut Vec<Element>);
    #[doc(hidden)]
    fn report(&self, links: &mut Links<'_, '_>);
}

impl Group for () {
    fn elements(&self, _: &mut Vec<Element>) {}

    fn report(&self, _: &mut Links<'_, '_>) {}
}

impl<T: 'static, G: Group> Group for (Task<T>, G) {
    fn elements(&self, elements: &mut Vec<Element>) {
        elements.push(self.0.element());
        self.1.elements(elements);
    }

    fn report(&self, links: &mut Links<'_, '_>) {
        links.instance(self.0.0.as_nullable());
        self.1.report(links);
    }
}

impl<T: 'static> Nullable<Promised<T>> {
    /// The promise, or one for the `null` or `undefined` that this is, for [`Coroutine::all`].
    #[must_use]
    pub fn element(&self) -> Element {
        match self.object() {
            Some(promise) => Element(promise.clone().into_rc()),
            None => Task::settled_any(self.nullish()).element(),
        }
    }
}

impl<T: 'static, G: Group> Group for (Nullable<Promised<T>>, G) {
    fn elements(&self, elements: &mut Vec<Element>) {
        elements.push(self.0.element());
        self.1.elements(elements);
    }

    fn report(&self, links: &mut Links<'_, '_>) {
        links.instance(&self.0);
        self.1.report(links);
    }
}

impl<T: 'static> Group for Tasks<T> {
    fn elements(&self, elements: &mut Vec<Element>) {
        elements.extend(self.elements());
    }

    fn report(&self, links: &mut Links<'_, '_>) {
        Variable(self).report(links);
    }
}

/// A [`Task::all`] that waits.
struct Gathering<G, T: 'static> {
    group: G,
    make: fn(G, &Results) -> Completion<T>,
    leave: fn(&Cell<Option<T>>, T) -> Value,
    task: Task<T>,
}

/// The same, whatever it is for.
trait Gather {
    /// Settles the task.
    fn finish(self: Box<Self>, all: Completion<Results>);
    fn report(&self, links: &mut Links<'_, '_>);
}

impl<G: Group, T: 'static> Gather for Gathering<G, T> {
    fn finish(self: Box<Self>, all: Completion<Results>) {
        let Self {
            group,
            make,
            leave,
            task,
        } = *self;
        let fields = &task.0;
        match all.and_then(|results| make(group, &results)) {
            Ok(value) => {
                let value = leave(&fields.result, value);
                fields.settlement.fulfill(value);
            }
            Err(throw) => fields.settlement.settle(Err(throw)),
        }
    }

    fn report(&self, links: &mut Links<'_, '_>) {
        self.group.report(links);
        links.instance(self.task.0.as_nullable());
    }
}

impl Cyclic for All {
    fn header(&self) -> &Header {
        &self.settlement.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.tracer().cell(&self.settlement.state);
        links.tracer().cell(&self.values);
        match &self.target {
            Target::None => {}
            Target::Promise(promise) => promise.trace(links.tracer()),
            Target::Task(task) => {
                let gathering = task.take().filter(|_| !links.tracer().is_clearing());
                if let Some(gathering) = gathering {
                    gathering.report(links);
                    task.set(Some(gathering));
                }
            }
        }
    }
}

impl Settles for All {
    fn settlement(&self) -> &Settlement {
        &self.settlement
    }
}

impl All {
    fn of(count: usize, target: Target) -> Instance<Self> {
        Instance::new(Self {
            remaining: Cell::new(count),
            target,
            ..Self::default()
        })
    }

    /// Has `promise` settled as `combinator` says for `promises`, which are ones of `%Promise%`.
    pub(crate) fn wait_for(promises: &[Object], promise: Object, combinator: Combinator) {
        let all = Instance::new(Self {
            combinator,
            remaining: Cell::new(promises.len()),
            values: RefCell::new(vec![Value::Undefined; promises.len()]),
            target: Target::Promise(promise),
            ..Self::default()
        });
        for (index, promise) in promises.iter().enumerate() {
            promise::then_handle(promise, Handler::Element(all.clone(), index));
        }
        if promises.is_empty() && combinator != Combinator::Race {
            all.finish();
        }
    }

    pub(crate) fn is_pending(&self) -> bool {
        self.settlement.is_pending()
    }

    /// The element with this number settled.
    pub(crate) fn element_settled(&self, index: usize, outcome: Completion) {
        let kept = match (self.combinator, outcome) {
            (Combinator::All, Ok(value)) => Ok(value),
            (Combinator::AllSettled, outcome) => Ok(settled(outcome)),
            (Combinator::Any, Err(throw)) => Ok(throw.into_value()),
            (Combinator::All | Combinator::Race, Err(throw)) => Err(throw),
            (Combinator::Any | Combinator::Race, Ok(value)) => {
                if self.settlement.is_pending() {
                    self.resolve(value);
                }
                return;
            }
        };
        match kept {
            Ok(value) => {
                if !value.is_undefined() {
                    let mut values = self.values.borrow_mut();
                    if values.len() <= index {
                        values.resize(index + 1, Value::Undefined);
                    }
                    values[index] = value;
                }
                self.remaining.set(self.remaining.get() - 1);
                if self.remaining.get() == 0 && self.settlement.is_pending() {
                    self.finish();
                }
            }
            Err(throw) if self.settlement.is_pending() => self.reject(throw),
            Err(_) => {}
        }
    }

    /// Settles it with what all elements gave.
    fn finish(&self) {
        if self.combinator == Combinator::Any {
            self.reject(Throw::new(aggregate_error(self.values.take())));
            return;
        }
        self.settle_now(State::Fulfilled(Value::Undefined), Ok(Value::Undefined));
        match &self.target {
            Target::None => {}
            Target::Promise(promise) => {
                let values = create_array_from_list(self.values.take());
                promise::resolve_promise(promise, values.into());
            }
            Target::Task(task) => {
                if let Some(gathering) = task.take() {
                    gathering.finish(Ok(Results(self.values.take().into())));
                }
            }
        }
    }

    fn resolve(&self, value: Value) {
        self.settle_now(State::Fulfilled(Value::Undefined), Ok(Value::Undefined));
        if let Target::Promise(promise) = &self.target {
            promise::resolve_promise(promise, value);
        }
    }

    fn reject(&self, throw: Throw) {
        match &self.target {
            Target::None => {}
            Target::Promise(promise) => promise::reject_promise(promise, throw.value().clone()),
            Target::Task(task) => {
                self.settle_now(State::Rejected(throw.value().clone()), Ok(Value::Undefined));
                if let Some(gathering) = task.take() {
                    gathering.finish(Err(throw));
                }
                return;
            }
        }
        self.settle_now(State::Rejected(throw.value().clone()), Err(throw));
    }

    /// Settles it, which the function that called `Promise.all` awaits, or is about to.
    fn settle_now(&self, state: State, outcome: Completion) {
        if let State::Pending(reactions) = self.settlement.state.replace(state) {
            reactions.enqueue(outcome);
        }
    }
}

impl Instance<All> {
    /// Waits for these elements, of which there are as many as it was made for.
    fn start(&self, elements: impl ExactSizeIterator<Item = Element>) {
        if elements.len() == 0 {
            self.finish();
        }
        for (index, element) in elements.enumerate() {
            element.0.settlement().react(Reaction::new(
                Handler::Element(self.clone(), index),
                async_context(),
            ));
        }
    }
}

/// What the elements of a `Promise.all` gave that isn't in their tasks.
pub struct Results(RefCell<Vec<Value>>);

impl std::fmt::Debug for Results {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Results").finish_non_exhaustive()
    }
}

impl Results {
    /// What the element with this number gave, if it is a task for any value.
    #[must_use]
    pub fn value(&self, index: usize) -> Value {
        let mut values = self.0.borrow_mut();
        values
            .get_mut(index)
            .map(std::mem::take)
            .unwrap_or_default()
    }
}

impl Coroutine {
    /// `await` of the promise that a call of an async function gave.
    pub async fn task<T: Clone + 'static>(&self, task: &Task<T>) -> Completion<T> {
        self.task_any(task).await?;
        Ok(task.shared_result())
    }

    /// The same for a function that can return anything.
    pub fn task_any<T: 'static>(&self, task: &Task<T>) -> impl Future<Output = Completion> {
        self.await_unless(|coroutine| {
            if would_go_on()
                && let Some(value) = task.0.settlement.ready_value()
            {
                return Some(Ok(value));
            }
            let own: Rc<dyn Settles> = task.0.clone().into_rc();
            coroutine.will_suspend(Suspension::Task(own));
            None
        })
    }

    /// [`task`](Self::task) for the promise that an async function returns, which is waited for one
    /// job later.
    pub async fn task_late<T: Clone + 'static>(&self, task: &Task<T>) -> Completion<T> {
        self.turn().await;
        self.task(task).await
    }

    /// The same for a function that can return anything.
    pub async fn task_any_late<T: 'static>(&self, task: &Task<T>) -> Completion {
        self.turn().await;
        self.task_any(task).await
    }

    /// `await Promise.all([…])`.
    pub fn all<E: ExactSizeIterator<Item = Element> + Unpin>(
        &self,
        elements: impl IntoIterator<IntoIter = E>,
    ) -> impl Future<Output = Completion<Results>> {
        Together {
            coroutine: self,
            elements: Some(elements.into_iter()),
            all: None,
            is_late: false,
        }
    }

    /// `return Promise.all([…])` in an async function, which waits for the promise one job later.
    pub fn all_late<E: ExactSizeIterator<Item = Element> + Unpin>(
        &self,
        elements: impl IntoIterator<IntoIter = E>,
    ) -> impl Future<Output = Completion<Results>> {
        Together {
            coroutine: self,
            elements: Some(elements.into_iter()),
            all: None,
            is_late: true,
        }
    }
}

/// [`Coroutine::all`].
struct Together<'c, E> {
    coroutine: &'c Coroutine,
    /// Until it waits for them.
    elements: Option<E>,
    all: Option<Instance<All>>,
    /// Whether it only starts to wait for the promise in the next job.
    is_late: bool,
}

impl<E: ExactSizeIterator<Item = Element> + Unpin> Future for Together<'_, E> {
    type Output = Completion<Results>;

    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Self::Output> {
        if self.coroutine.is_traced() {
            self.coroutine.report(|links| {
                if let Some(all) = &self.all {
                    links.instance(all.as_nullable());
                }
            });
            return Poll::Pending;
        }
        let Some(elements) = self.elements.take() else {
            let ended = function_result(self.coroutine.resumed());
            if std::mem::take(&mut self.is_late)
                && let Some(all) = &self.all
            {
                let own: Rc<dyn Settles> = all.clone().into_rc();
                self.coroutine.will_suspend(Suspension::Task(own));
                return Poll::Pending;
            }
            let Some(all) = self.all.take() else {
                unreachable!("nothing polls it once it is done");
            };
            return Poll::Ready(ended.map(|_| Results(all.values.take().into())));
        };
        let all = All::of(elements.len(), Target::None);
        all.start(elements);
        self.coroutine.will_suspend(if self.is_late {
            Suspension::Turn
        } else {
            let own: Rc<dyn Settles> = all.clone().into_rc();
            Suspension::Task(own)
        });
        self.all = Some(all);
        Poll::Pending
    }
}
