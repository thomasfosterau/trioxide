//! Signals: [`Slot`]s hold values, [`Derived`]s compute them, effects react to them.
//!
//! A change marks what depends on it, transitively, as possibly stale and queues the effects
//! among them. [`flush`] then runs those whose dependencies really changed, oldest first, so a
//! block runs before the effects inside it, which it may have removed.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    rc::{Rc, Weak},
};

use crate::{Data, throw};

/// How many effects one event may run before it is taken for an infinite loop.
const MAX_EFFECTS: usize = 1_000_000;

thread_local! {
    static NEXT_ID: Cell<u64> = const { Cell::new(0) };
    static OBSERVER: RefCell<Option<Rc<Observer>>> = const { RefCell::new(None) };
    static OWNER: RefCell<Option<Rc<Scope>>> = const { RefCell::new(None) };
    static QUEUE: RefCell<BTreeMap<u64, Weak<Effect>>> = const { RefCell::new(BTreeMap::new()) };
}

fn next_id() -> u64 {
    NEXT_ID.with(|next| next.replace(next.get() + 1))
}

/// Something that may have to run again.
trait React {
    fn invalidate(self: Rc<Self>);
}

/// Something with a value that changes.
trait Source {
    fn signal(&self) -> &Signal;
    /// Brings the value up to date.
    fn refresh(&self) {}
}

/// Who depends on a value.
struct Signal {
    version: Cell<u64>,
    observers: RefCell<BTreeMap<u64, Weak<dyn React>>>,
}

impl Signal {
    fn new() -> Self {
        Self {
            version: Cell::new(0),
            observers: RefCell::new(BTreeMap::new()),
        }
    }

    fn changed(&self) {
        self.version.set(self.version.get() + 1);
        self.invalidate();
    }

    fn invalidate(&self) {
        let observers: Vec<_> = self.observers.borrow().values().cloned().collect();
        for observer in observers.iter().filter_map(Weak::upgrade) {
            observer.invalidate();
        }
    }
}

/// The dependencies one run of an effect or derived value reads.
struct Observer {
    id: u64,
    react: Weak<dyn React>,
    /// Setting state while it runs is an error.
    pure: bool,
    /// In the order it read them, with the version each had.
    seen: RefCell<Vec<(Rc<dyn Source>, u64)>>,
    addresses: RefCell<BTreeSet<usize>>,
}

impl Observer {
    fn new(id: u64, react: Weak<dyn React>, pure: bool) -> Rc<Self> {
        Rc::new(Self {
            id,
            react,
            pure,
            seen: RefCell::default(),
            addresses: RefCell::default(),
        })
    }

    /// Stops observing.
    fn detach(&self) {
        self.addresses.borrow_mut().clear();
        for (source, _) in std::mem::take(&mut *self.seen.borrow_mut()) {
            source.signal().observers.borrow_mut().remove(&self.id);
        }
    }

    /// Whether anything it read has changed since. In reading order: what it read last may
    /// only make sense while the rest is unchanged.
    fn stale(&self) -> bool {
        let seen = self.seen.borrow().clone();
        seen.iter().any(|(source, version)| {
            source.refresh();
            source.signal().version.get() != *version
        })
    }

    fn run<T>(self: &Rc<Self>, run: impl FnOnce() -> T) -> T {
        self.detach();
        let outer = OBSERVER.replace(Some(self.clone()));
        let result = run();
        OBSERVER.set(outer);
        result
    }
}

fn observe<S: Source + 'static>(source: &Rc<S>) {
    OBSERVER.with_borrow(|observer| {
        let Some(observer) = observer else { return };
        if !observer
            .addresses
            .borrow_mut()
            .insert(Rc::as_ptr(source).addr())
        {
            return;
        }
        let signal = source.signal();
        signal
            .observers
            .borrow_mut()
            .insert(observer.id, observer.react.clone());
        observer
            .seen
            .borrow_mut()
            .push((source.clone(), signal.version.get()));
    });
}

/// Runs `run` without recording what it reads.
pub fn untracked<T>(run: impl FnOnce() -> T) -> T {
    let outer = OBSERVER.replace(None);
    let result = run();
    OBSERVER.set(outer);
    result
}

/// What belongs to a component or block and ends with it.
#[derive(Default)]
pub struct Scope(RefCell<Vec<Box<dyn FnOnce()>>>);

impl Scope {
    /// Runs `run` with what it creates belonging to a new scope.
    pub fn enter(run: impl FnOnce()) -> Rc<Self> {
        let scope = Rc::new(Self::default());
        let outer = OWNER.replace(Some(scope.clone()));
        untracked(run);
        OWNER.set(outer);
        scope
    }

    /// Ends everything in it.
    pub fn end(&self) {
        for end in std::mem::take(&mut *self.0.borrow_mut()) {
            end();
        }
    }
}

/// Runs `end` when the current scope ends.
pub fn on_end(end: impl FnOnce() + 'static) {
    OWNER.with_borrow(|owner| {
        if let Some(owner) = owner {
            owner.0.borrow_mut().push(Box::new(end));
        }
    });
}

struct Effect {
    observer: Rc<Observer>,
    run: RefCell<Option<Box<dyn FnMut()>>>,
}

impl React for Effect {
    fn invalidate(self: Rc<Self>) {
        QUEUE.with_borrow_mut(|queue| queue.insert(self.observer.id, Rc::downgrade(&self)));
    }
}

/// Runs `run` now, and, if there is a scope, again whenever something it read has changed, until the scope ends.
pub fn effect(run: impl FnMut() + 'static) {
    let effect = Rc::new_cyclic(|effect: &Weak<Effect>| Effect {
        observer: Observer::new(next_id(), effect.clone(), true),
        run: RefCell::new(None),
    });
    let mut run: Box<dyn FnMut()> = Box::new(run);
    effect.observer.run(&mut run);
    *effect.run.borrow_mut() = Some(run);
    on_end(move || {
        effect.observer.detach();
        effect.run.borrow_mut().take();
    });
}

/// Runs the effects whose dependencies changed.
pub fn flush() {
    for _ in 0..MAX_EFFECTS {
        let Some((_, effect)) = QUEUE.with_borrow_mut(BTreeMap::pop_first) else {
            return;
        };
        let Some(effect) = effect.upgrade() else {
            continue;
        };
        if !effect.observer.stale() {
            continue;
        }
        let run = effect.run.borrow_mut().take();
        if let Some(mut run) = run {
            effect.observer.run(&mut run);
            *effect.run.borrow_mut() = Some(run);
        }
    }
    throw("Error: effect_update_depth_exceeded");
}

struct SlotInner<T> {
    signal: Signal,
    value: RefCell<Option<T>>,
}

impl<T> Source for SlotInner<T> {
    fn signal(&self) -> &Signal {
        &self.signal
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Never notifies anyone.
    Plain,
    /// `$state`: values put into it become state.
    State,
    /// The runtime's own, such as an `{#each}` element: it notifies, but keeps values as
    /// they are.
    Tracked,
}

/// A variable or an object's field.
pub struct Slot<T> {
    inner: Rc<SlotInner<T>>,
    kind: Kind,
}

impl<T> Clone for Slot<T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            kind: self.kind,
        }
    }
}

impl<T: Data> Slot<T> {
    fn empty(kind: Kind) -> Self {
        Self {
            inner: Rc::new(SlotInner {
                signal: Signal::new(),
                value: RefCell::new(None),
            }),
            kind,
        }
    }

    /// A plain variable whose declaration hasn't run.
    pub fn plain() -> Self {
        Self::empty(Kind::Plain)
    }

    /// A `$state` variable whose declaration hasn't run.
    pub fn state() -> Self {
        Self::empty(Kind::State)
    }

    /// A variable of the runtime without a value.
    pub fn unset() -> Self {
        Self::empty(Kind::Tracked)
    }

    /// A variable of the runtime.
    pub fn tracked(value: T) -> Self {
        let slot = Self::unset();
        slot.init(value);
        slot
    }

    /// A field with its value.
    pub fn field(value: T, state: bool) -> Self {
        let slot = Self::empty(if state { Kind::State } else { Kind::Plain });
        slot.init(value);
        slot
    }

    fn keep(&self, value: T) -> T {
        if self.kind == Kind::State {
            value.into_state()
        } else {
            value
        }
    }

    /// Runs its declaration.
    pub fn init(&self, value: T) {
        let value = self.keep(value);
        *self.inner.value.borrow_mut() = Some(value);
    }

    /// Its value. Reading a variable before its declaration has run throws, as in JS.
    pub fn read(&self, name: &str) -> T {
        if self.kind != Kind::Plain {
            observe(&self.inner);
        }
        self.inner.value.borrow().clone().unwrap_or_else(|| {
            throw(&format!(
                "ReferenceError: Cannot access '{name}' before initialization"
            ))
        })
    }

    /// The value of a field, which always has one.
    pub fn get(&self) -> T {
        self.read("")
    }

    /// Assigns to it.
    pub fn set(&self, value: T) {
        if self.kind == Kind::State {
            check_mutation();
        }
        let value = self.keep(value);
        let same = match &*self.inner.value.borrow() {
            Some(old) => old.same(&value),
            None if self.kind == Kind::Tracked => false,
            None => throw("ReferenceError: a variable was assigned before its declaration"),
        };
        if same {
            return;
        }
        let old = self.inner.value.borrow_mut().replace(value);
        drop(old);
        if self.kind != Kind::Plain {
            self.inner.signal.changed();
        }
    }

    /// Whether it is state.
    pub fn is_state(&self) -> bool {
        self.kind == Kind::State
    }

    /// Records that the current effect depends on it, without reading it.
    pub fn track(&self) {
        if self.kind != Kind::Plain {
            observe(&self.inner);
        }
    }

    /// Reads the value in place.
    pub fn with<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        self.track();
        read(
            self.inner
                .value
                .borrow()
                .as_ref()
                .expect("a field always has a value"),
        )
    }

    /// Changes the value in place.
    pub fn update<R>(&self, change: impl FnOnce(&mut T) -> R) -> R {
        if self.kind == Kind::State {
            check_mutation();
        }
        let result = change(
            self.inner
                .value
                .borrow_mut()
                .as_mut()
                .expect("a field always has a value"),
        );
        if self.kind != Kind::Plain {
            self.inner.signal.changed();
        }
        result
    }

    /// Whether both are the same variable.
    pub fn is(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }

    /// Identifies the variable.
    pub fn address(&self) -> usize {
        Rc::as_ptr(&self.inner).addr()
    }
}

/// Svelte throws when a template or `$derived` changes state.
fn check_mutation() {
    let pure = OBSERVER.with_borrow(|observer| observer.as_ref().is_some_and(|o| o.pure));
    if pure {
        throw("Error: state_unsafe_mutation: a `$derived` or a template can't change state");
    }
}

type Compute<T> = Rc<dyn Fn() -> T>;

struct DerivedInner<T> {
    signal: Signal,
    observer: Rc<Observer>,
    value: RefCell<Option<T>>,
    compute: RefCell<Option<Compute<T>>>,
    maybe_stale: Cell<bool>,
}

impl<T: Data> React for DerivedInner<T> {
    fn invalidate(self: Rc<Self>) {
        if !self.maybe_stale.replace(true) {
            self.signal.invalidate();
        }
    }
}

impl<T: Data> Source for DerivedInner<T> {
    fn signal(&self) -> &Signal {
        &self.signal
    }

    fn refresh(&self) {
        if !self.maybe_stale.replace(false) {
            return;
        }
        let first = self.value.borrow().is_none();
        if !first && !self.observer.stale() {
            return;
        }
        // Gone once its component is; then the last value stays.
        let Some(compute) = self.compute.borrow().clone() else {
            return;
        };
        let value = self.observer.run(|| compute());
        let same = self
            .value
            .borrow()
            .as_ref()
            .is_some_and(|old| old.same(&value));
        if !same {
            let old = self.value.borrow_mut().replace(value);
            drop(old);
            // Whoever depends on it was told when it became stale.
            self.signal.version.set(self.signal.version.get() + 1);
        }
    }
}

/// A `$derived` value: computed when read, if something it depends on has changed.
pub struct Derived<T>(Rc<DerivedInner<T>>);

impl<T> Clone for Derived<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: Data> Derived<T> {
    /// One whose declaration hasn't run.
    #[expect(
        clippy::new_without_default,
        reason = "it isn't a value until `init` runs"
    )]
    pub fn new() -> Self {
        Self(Rc::new_cyclic(|inner: &Weak<DerivedInner<T>>| {
            DerivedInner {
                signal: Signal::new(),
                observer: Observer::new(next_id(), inner.clone(), true),
                value: RefCell::new(None),
                compute: RefCell::new(None),
                maybe_stale: Cell::new(true),
            }
        }))
    }

    /// Runs its declaration.
    pub fn init(&self, compute: impl Fn() -> T + 'static) {
        *self.0.compute.borrow_mut() = Some(Rc::new(compute));
        let inner = self.0.clone();
        // The closure refers to the component, which refers to this.
        on_end(move || {
            inner.observer.detach();
            inner.compute.borrow_mut().take();
        });
    }

    /// Its value.
    pub fn read(&self, name: &str) -> T {
        self.0.refresh();
        observe(&self.0);
        self.0.value.borrow().clone().unwrap_or_else(|| {
            throw(&format!(
                "ReferenceError: Cannot access '{name}' before initialization"
            ))
        })
    }
}

/// A component's prop: reads the parent's expression.
pub fn prop<T>(read: impl Fn() -> T + 'static) -> Rc<dyn Fn() -> T> {
    Rc::new(read)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log_effect(log: &Rc<RefCell<Vec<String>>>, text: impl Fn() -> String + 'static) {
        let log = log.clone();
        effect(move || log.borrow_mut().push(text()));
    }

    fn state(value: f64) -> Slot<f64> {
        Slot::field(value, true)
    }

    #[test]
    fn an_effect_skips_a_derived_value_that_stayed_the_same() {
        let log = Rc::default();
        let count = state(1.0);
        let positive = Derived::new();
        let read = count.clone();
        positive.init(move || read.get() > 0.0);
        let scope =
            Scope::enter(|| log_effect(&log, move || positive.read("positive").to_string()));
        count.set(2.0);
        flush();
        count.set(-1.0);
        flush();
        // Still subscribed after the run it skipped.
        count.set(3.0);
        flush();
        assert_eq!(*log.borrow(), ["true", "false", "true"]);
        scope.end();
        count.set(-3.0);
        flush();
        assert_eq!(log.borrow().len(), 3);
    }

    #[test]
    fn changes_in_one_event_run_an_effect_once_with_the_last_values() {
        let log = Rc::default();
        let (a, b) = (state(1.0), state(10.0));
        let sum = Derived::new();
        let (x, y) = (a.clone(), b.clone());
        sum.init(move || x.get() + y.get());
        let first = a.clone();
        let _scope = Scope::enter(|| {
            log_effect(&log, move || format!("{} {}", first.get(), sum.read("sum")));
        });
        a.set(2.0);
        b.set(20.0);
        flush();
        assert_eq!(*log.borrow(), ["1 11", "2 22"]);
    }

    #[test]
    fn dependencies_are_those_of_the_last_run() {
        let log = Rc::default();
        let (on, value) = (Slot::field(true, true), state(1.0));
        let (read_on, read_value) = (on.clone(), value.clone());
        let _scope = Scope::enter(|| {
            log_effect(&log, move || {
                if read_on.get() {
                    read_value.get().to_string()
                } else {
                    "off".into()
                }
            });
        });
        on.set(false);
        flush();
        value.set(2.0);
        flush();
        assert_eq!(*log.borrow(), ["1", "off"]);
    }
}
