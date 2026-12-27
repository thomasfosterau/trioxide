//! `setTimeout`, `setInterval` and `setImmediate`, and the objects that these return.

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::BTreeMap,
};

use rustc_hash::FxHashMap;

use super::{EventLoop, Immediate, LOOP, elapsed, embedded, function_argument, now, run_task};
use crate::{
    Attributes, Call, Completion, Object, Symbol, Value, bind_async_context,
    builtins::Slots,
    call, error, hooks,
    realm::Intrinsics,
    to_number,
    trace::{Trace, Tracer},
};

/// When a timer is due, and a number that orders those due at the same time.
type Due = (u64, u64);

/// The timers that are set.
#[derive(Default)]
pub(super) struct Timers {
    queue: BTreeMap<Due, Object>,
    /// Those that something knows the number of.
    by_id: FxHashMap<u64, Object>,
    /// How many of them keep the program running.
    referenced: usize,
}

impl Timers {
    /// When the next one is due.
    pub(super) fn next(&self) -> Option<u64> {
        self.queue.first_key_value().map(|((due, _), _)| *due)
    }

    pub(super) fn has_referenced(&self) -> bool {
        self.referenced > 0
    }

    /// Sets a timer that isn't set.
    fn insert(&mut self, due: Due, object: Object) {
        let slots = slots(&object);
        slots.due.set(Some(due));
        self.referenced += usize::from(slots.is_referenced.get());
        if slots.is_numbered.get() {
            self.by_id.insert(slots.id, object.clone());
        }
        self.queue.insert(due, object);
    }

    /// Stops a timer, if it is set.
    #[must_use = "it must be dropped after the borrow, since its callback can own anything"]
    fn take(&mut self, object: &Object) -> Option<Object> {
        let due = slots(object).due.get()?;
        let taken = self.queue.remove(&due)?;
        self.has_taken(&taken);
        Some(taken)
    }

    /// Takes the next one that is due at `now`.
    fn take_due(&mut self, now: u64) -> Option<Object> {
        let first = self.queue.first_entry()?;
        if first.key().0 > now {
            return None;
        }
        let taken = first.remove();
        self.has_taken(&taken);
        Some(taken)
    }

    fn has_taken(&mut self, object: &Object) {
        let slots = slots(object);
        slots.due.set(None);
        self.referenced -= usize::from(slots.is_referenced.get());
        if slots.is_numbered.get() {
            // `object` keeps it.
            self.by_id.remove(&slots.id);
        }
    }
}

/// What a timer object knows about itself: a timer that ran, or that was refreshed, can be set
/// again.
#[derive(Debug)]
pub(crate) struct TimerSlots {
    id: u64,
    /// The callback and its arguments, until it is cleared, or an immediate one ran.
    call: RefCell<Option<(Value, Box<[Value]>)>>,
    delay: u64,
    kind: Kind,
    is_referenced: Cell<bool>,
    /// While it is set, except for an immediate one.
    due: Cell<Option<Due>>,
    /// Whether something may know it by its id.
    is_numbered: Cell<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Once,
    Repeats,
    Immediate,
}

impl Trace for TimerSlots {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        if let Some((callback, arguments)) = &*self.call.borrow() {
            callback.trace(tracer);
            for argument in arguments {
                argument.trace(tracer);
            }
        }
    }
}

fn slots(timer: &Object) -> &TimerSlots {
    slots_of(timer).expect("only called with timers")
}

fn slots_of(object: &Object) -> Option<&TimerSlots> {
    match object.slots() {
        Slots::Timer(slots) => Some(slots),
        _ => None,
    }
}

fn next_id(event_loop: &EventLoop) -> u64 {
    let id = event_loop.next_id.get() + 1;
    event_loop.next_id.set(id);
    id
}

fn new_timer(kind: Kind, delay: u64, prototype: Option<Object>) -> Object {
    let slots = TimerSlots {
        id: LOOP.with(next_id),
        call: RefCell::default(),
        delay,
        kind,
        is_referenced: Cell::new(true),
        due: Cell::default(),
        is_numbered: Cell::new(embedded(|_| ()).is_some()),
    };
    Object::with_slots(prototype, Slots::Timer(Box::new(slots)))
}

fn set_call(timer: &Object, callback: Value, arguments: &[Value]) {
    timer.will_hold(&callback);
    for argument in arguments {
        timer.will_hold(argument);
    }
    *slots(timer).call.borrow_mut() = Some((callback, arguments.into()));
}

/// Takes the next timer that is due, and sets it again if it repeats.
pub(super) fn next_due() -> Option<Object> {
    let timer = LOOP.with(|own| own.timers.borrow_mut().take_due(own.now.get()))?;
    set_again(&timer);
    Some(timer)
}

/// The same for the one with this id, which the embedder says is due.
pub(super) fn take_by_id(id: u64) -> Option<Object> {
    let timer = LOOP.with(|own| {
        let mut timers = own.timers.borrow_mut();
        let timer = timers.by_id.get(&id)?.clone();
        timers.take(&timer)
    })?;
    set_again(&timer);
    Some(timer)
}

fn set_again(timer: &Object) {
    if slots(timer).kind == Kind::Repeats {
        start(timer, LOOP.with(|own| own.now.get()));
    }
}

/// Whether an immediate timer has nothing to run any more.
pub(super) fn is_cleared(timer: &Object) -> bool {
    slots(timer).call.borrow().is_none()
}

/// Runs the callback of a timer as a task.
pub(super) fn run(timer: &Object) {
    let slots = slots(timer);
    let known = if slots.kind == Kind::Immediate {
        slots.call.take()
    } else {
        slots.call.borrow().clone()
    };
    let Some((callback, arguments)) = known else {
        return;
    };
    run_task(|| call(&callback, &timer.into(), &arguments));
}

/// Sets a timer that isn't set to run its delay after `now`.
fn start(timer: &Object, now: u64) {
    let slots = slots(timer);
    LOOP.with(|own| {
        let due = (now + slots.delay, next_id(own));
        own.timers.borrow_mut().insert(due, timer.clone());
    });
    let _ = embedded(|embedder| embedder.set_timer(slots.id, slots.delay));
}

fn stop(timer: &Object) {
    let taken = LOOP.with(|own| own.timers.borrow_mut().take(timer));
    if taken.is_some() {
        let _ = embedded(|embedder| embedder.clear_timer(slots(timer).id));
    }
}

fn started_at() -> u64 {
    LOOP.with(|own| own.now.get()).max(elapsed())
}

fn number(id: u64) -> Value {
    #[expect(clippy::cast_precision_loss, reason = "there are fewer timers")]
    let id = id as f64;
    id.into()
}

/// The number of a timer, for something that may stop it by that.
fn number_of(timer: &Object) -> Value {
    let slots = slots(timer);
    if slots.kind != Kind::Immediate
        && !slots.is_numbered.replace(true)
        && slots.due.get().is_some()
    {
        LOOP.with(|own| {
            let mut timers = own.timers.borrow_mut();
            timers.by_id.insert(slots.id, timer.clone());
        });
    }
    number(slots.id)
}

/// What the objects inherit that `setTimeout` and `setInterval` return, or `setImmediate`.
fn prototype(name: &str) -> Object {
    let prototype = Object::new();
    let constructor = crate::function::builtin_constructor(name, 0, |_| {
        Err(error::type_error("Illegal constructor"))
    });
    constructor.define("prototype", (&prototype).into(), Attributes::NONE);
    prototype.define("constructor", constructor.into(), Attributes::HIDDEN);
    prototype.methods(&[
        ("ref", 0, |call| reference(call, true)),
        ("unref", 0, |call| reference(call, false)),
        ("hasRef", 0, |call| {
            let slots = call.this.as_object().and_then(slots_of);
            Ok(slots.is_some_and(|it| it.is_referenced.get()).into())
        }),
        ("refresh", 0, |call| {
            refresh_host_timer(call.this);
            Ok(call.this.clone())
        }),
        ("close", 0, |call| {
            clear(call.this);
            Ok(call.this.clone())
        }),
    ]);
    prototype.symbol_method(Symbol::to_primitive(), 0, |call| {
        let timer = call.this.as_object().filter(|it| slots_of(it).is_some());
        Ok(timer.map_or_else(|| number(0), number_of))
    });
    prototype.symbol_method(Symbol::dispose(), 0, |call| {
        clear(call.this);
        Ok(Value::Undefined)
    });
    prototype
}

#[expect(clippy::unnecessary_wraps, reason = "a built-in function")]
fn reference(call: &Call<'_>, is_referenced: bool) -> Completion {
    if let Some(slots) = call.this.as_object().and_then(slots_of)
        && slots.is_referenced.replace(is_referenced) != is_referenced
        && slots.due.get().is_some()
    {
        LOOP.with(|own| {
            let referenced = &mut own.timers.borrow_mut().referenced;
            if is_referenced {
                *referenced += 1;
            } else {
                *referenced -= 1;
            }
        });
    }
    Ok(call.this.clone())
}

/// Clears a timer, given its object or a number made from that.
fn clear(timer: &Value) {
    let found;
    let object = match timer {
        Value::Object(object) => object,
        Value::Number(_) | Value::String(_) => {
            let id = to_number(timer).unwrap_or(0.0);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "saturates"
            )]
            let id = id as u64;
            found = LOOP.with(|own| own.timers.borrow().by_id.get(&id).cloned());
            let Some(found) = &found else {
                return;
            };
            found
        }
        _ => return,
    };
    let Some(slots) = slots_of(object) else {
        return;
    };
    stop(object);
    drop(slots.call.take());
}

#[expect(clippy::unnecessary_wraps, reason = "a built-in function")]
fn clear_timer(call: &Call<'_>) -> Completion {
    clear(call.borrowed(0));
    Ok(Value::Undefined)
}

thread_local! {
    static TIMEOUT: OnceCell<Object> = const { OnceCell::new() };
    static IMMEDIATE: OnceCell<Object> = const { OnceCell::new() };
}

fn timeout_prototype() -> Object {
    TIMEOUT.with(|it| it.get_or_init(|| prototype("Timeout")).clone())
}

/// `setTimeout(callback, delay)` for the code of a host. The timer doesn't keep the program running.
/// `callback` is a function, and `delay` is at least 1.
#[must_use]
pub fn set_host_timer(callback: Value, delay: u64) -> Value {
    let object = new_timer(Kind::Once, delay, Some(timeout_prototype()));
    slots(&object).is_referenced.set(false);
    let resource = (&object).into();
    let callback = hooks::bind_operation(bind_async_context(callback), "Timeout", false, resource);
    set_call(&object, callback, &[]);
    start(&object, started_at());
    object.into()
}

/// `timer.refresh()`: starts its delay again.
pub fn refresh_host_timer(timer: &Value) {
    if let Value::Object(object) = timer
        && let Some(slots) = slots_of(object)
        && slots.kind != Kind::Immediate
        && slots.call.borrow().is_some()
    {
        stop(object);
        start(object, started_at());
    }
}

/// `clearTimeout(timer)`.
pub fn clear_host_timer(timer: &Value) {
    clear(timer);
}

fn set_timer(call: &Call<'_>, kind: Kind) -> Completion {
    let (name, first) = if kind == Kind::Immediate {
        ("Immediate", 1)
    } else {
        ("Timeout", 2)
    };
    let mut delay = 1;
    if kind != Kind::Immediate {
        // Its callback is checked first.
        let given = call.borrowed(1);
        if call.borrowed(0).as_callable().is_some() {
            let given = to_number(given)?;
            if (1.0..=2_147_483_647.0).contains(&given) {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "in range"
                )]
                let given = given as u64;
                delay = given;
            }
        }
    }
    let prototype = if kind == Kind::Immediate {
        IMMEDIATE.with(|it| it.get_or_init(|| prototype(name)).clone())
    } else {
        timeout_prototype()
    };
    let object = new_timer(kind, delay, Some(prototype));
    let callback = function_argument(call, name, kind != Kind::Repeats, (&object).into())?;
    set_call(
        &object,
        callback,
        call.arguments.get(first..).unwrap_or(&[]),
    );
    if kind == Kind::Immediate {
        let immediate = Immediate::Timer(object.clone());
        LOOP.with(|own| own.immediates.borrow_mut().push_back(immediate));
        return Ok(object.into());
    }
    start(&object, started_at());
    if embedded(|_| ()).is_some() {
        // Only Node's timers are objects.
        return Ok(number(slots(&object).id));
    }
    Ok(object.into())
}

/// Defines the globals.
pub(super) fn set_up(realm: &Intrinsics) {
    realm.global.methods(&[
        ("setTimeout", 2, |call| set_timer(call, Kind::Once)),
        ("setInterval", 2, |call| set_timer(call, Kind::Repeats)),
        ("setImmediate", 1, |call| set_timer(call, Kind::Immediate)),
        ("clearTimeout", 1, clear_timer),
        ("clearInterval", 1, clear_timer),
        ("clearImmediate", 1, clear_timer),
    ]);
}

/// Runs `task` after so many milliseconds and never earlier, unless the program has ended by then.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "saturates"
)]
pub(crate) fn set_background_timer(delay: f64, task: impl Fn() + 'static) {
    // `elapsed` may be a part of a millisecond behind.
    let due = (now() + delay).ceil() as u64;
    let callback = crate::function::closure(0, move |_| {
        task();
        Ok(Value::Undefined)
    });
    let timer = new_timer(Kind::Once, 0, None);
    slots(&timer).is_referenced.set(false);
    set_call(&timer, callback.into(), &[]);
    let id = slots(&timer).id;
    LOOP.with(|own| {
        let due = (due, next_id(own));
        own.timers.borrow_mut().insert(due, timer);
    });
    let _ = embedded(|embedder| embedder.set_timer(id, delay.ceil() as u64));
}
