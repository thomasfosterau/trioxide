//! `Event`, `CustomEvent`, `EventTarget`, `AbortController` and `AbortSignal` (the DOM standard
//! §2 and §3), as Node has them: targets have no parents, so events don't bubble.

use std::cell::{Cell, RefCell};

use crate::{
    Attributes, Call, Completion, JsString, Object, Symbol, Throw, Value,
    builtins::{
        Slots, create_from_constructor,
        dom_exception::{
            self, invalid_argument, invalid_this, needs_new, out_of_range, plain_error, type_error,
        },
        symbol_for,
    },
    call as call_function, create_array_from_list, get_v, get_v_at, host,
    inspect::{Options, constructor_name, inspect_with},
    iterable_to_list, native_closure,
    object::WeakObject,
    promise,
    realm::{Intrinsics, intrinsics},
    site, to_boolean, to_string,
    trace::{Trace, Tracer},
};

/// The internal slots of an `Event`.
#[derive(Debug)]
pub(crate) struct Event {
    kind: RefCell<JsString>,
    bubbles: Cell<bool>,
    is_cancelable: Cell<bool>,
    is_composed: bool,
    is_trusted: bool,
    time_stamp: f64,
    is_canceled: Cell<bool>,
    is_stopped: Cell<bool>,
    is_stopped_immediately: Cell<bool>,
    is_dispatching: Cell<bool>,
    /// Whether a passive listener has it, which can't cancel it.
    is_passive: Cell<bool>,
    target: RefCell<Option<Object>>,
    /// Of a `CustomEvent`.
    detail: Option<Value>,
    /// Of an event of a library's class: the class, and what the event has besides.
    more: Option<(&'static str, Vec<Value>)>,
}

impl Trace for Event {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        tracer.cell(&self.target);
        self.detail.trace(tracer);
        if let Some((_, members)) = &self.more {
            members.trace(tracer);
        }
    }
}

impl Event {
    fn new(kind: JsString, is_trusted: bool) -> Self {
        Self {
            kind: RefCell::new(kind),
            bubbles: Cell::new(false),
            is_cancelable: Cell::new(false),
            is_composed: false,
            is_trusted,
            time_stamp: host::now(),
            is_canceled: Cell::new(false),
            is_stopped: Cell::new(false),
            is_stopped_immediately: Cell::new(false),
            is_dispatching: Cell::new(false),
            is_passive: Cell::new(false),
            target: RefCell::new(None),
            detail: None,
            more: None,
        }
    }

    fn is_default_prevented(&self) -> bool {
        self.is_cancelable.get() && self.is_canceled.get()
    }

    /// Where the event is now, which is its target or nowhere.
    fn current_target(&self) -> Option<Object> {
        self.is_dispatching
            .get()
            .then(|| self.target.borrow().clone())?
    }
}

/// An event listener.
#[derive(Debug, Clone)]
struct Listener {
    id: u64,
    kind: JsString,
    callback: Value,
    is_capture: bool,
    is_once: bool,
    is_passive: bool,
    /// Whether it is the value of an `on…` property.
    is_handler: bool,
    /// Whether it gets the value an event is about instead of the event, as those of Node's own
    /// emitters do.
    takes_value: bool,
}

/// The internal slots of an `EventTarget`.
#[derive(Debug, Default)]
pub(crate) struct EventTarget {
    listeners: RefCell<Vec<Listener>>,
    next_id: Cell<u64>,
    /// Of an `AbortSignal`.
    signal: Option<Signal>,
    /// A function called with the type of the listeners that came or went, how many there are
    /// now, and whether one came.
    observer: RefCell<Option<Value>>,
}

impl Trace for Listener {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        self.callback.trace(tracer);
    }
}

impl Trace for EventTarget {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        tracer.cell(&self.listeners);
        tracer.cell(&self.observer);
        if let Some(signal) = &self.signal {
            tracer.cell(&signal.reason);
            tracer.cell(&signal.sources);
            tracer.cell(&signal.observed);
        }
    }
}

/// The part of an `AbortSignal` that other targets don't have.
#[derive(Debug, Default)]
struct Signal {
    /// The abort reason; there is one once the signal is aborted.
    reason: RefCell<Option<Value>>,
    /// The signals this one follows, for one made by `AbortSignal.any` or [`follow_signal`].
    sources: RefCell<Vec<Object>>,
    /// Whether it follows by a listener, so that to others it is a signal of its own.
    is_listener: Cell<bool>,
    /// The signals that follow this one. They only live on by themselves…
    dependents: RefCell<Vec<WeakObject>>,
    /// …or while they have listeners.
    observed: RefCell<Vec<Object>>,
    /// The listeners that go away when the signal is aborted.
    removals: RefCell<Vec<(WeakObject, u64)>>,
}

impl EventTarget {
    fn count(&self, kind: &JsString) -> usize {
        let listeners = self.listeners.borrow();
        listeners.iter().filter(|it| it.kind == *kind).count()
    }

    fn notify(&self, kind: &JsString, is_added: bool) {
        let observer = self.observer.borrow().clone();
        if let Some(observer) = observer {
            let arguments = [
                kind.clone().into(),
                self.count(kind).into(),
                is_added.into(),
            ];
            if let Err(throw) = call_function(&observer, &Value::Undefined, &arguments) {
                host::throw_later(throw);
            }
        }
    }
}

impl Signal {
    fn is_aborted(&self) -> bool {
        self.reason.borrow().is_some()
    }
}

fn event_of(object: &Object) -> Option<&Event> {
    match object.slots() {
        Slots::Event(event) => Some(event),
        _ => None,
    }
}

fn target_of(object: &Object) -> Option<&EventTarget> {
    match object.slots() {
        Slots::EventTarget(target) => Some(target),
        _ => None,
    }
}

fn signal_of(object: &Object) -> Option<&Signal> {
    target_of(object)?.signal.as_ref()
}

fn this_event<'v>(call: &Call<'v>) -> Completion<&'v Event> {
    call.this
        .as_object()
        .and_then(event_of)
        .ok_or_else(|| invalid_this("Event"))
}

fn this_target<'v>(call: &Call<'v>) -> Completion<(&'v Object, &'v EventTarget)> {
    call.this
        .as_object()
        .and_then(|object| Some((object, target_of(object)?)))
        .ok_or_else(|| invalid_this("EventTarget"))
}

fn this_signal<'v>(call: &Call<'v>) -> Completion<(&'v Object, &'v Signal)> {
    call.this
        .as_object()
        .and_then(|object| Some((object, signal_of(object)?)))
        .ok_or_else(|| invalid_this("AbortSignal"))
}

fn nullable(object: Option<Object>) -> Value {
    object.map_or(Value::Null, Value::from)
}

/// The constructor of `Event` and `CustomEvent`.
fn construct_event(call: &Call<'_>, name: &str, default: &Object, is_custom: bool) -> Completion {
    if call.new_target.is_none() {
        return Err(needs_new(name));
    }
    if call.arguments.is_empty() {
        return Err(type_error(
            "ERR_MISSING_ARGS",
            "The \"type\" argument must be specified",
        ));
    }
    let options = call.argument(1);
    if !matches!(options, Value::Undefined | Value::Null | Value::Object(_)) {
        return Err(not_options(&options));
    }
    let option = |key: &str| match &options {
        Value::Object(_) => get_v(&options, &key.into()),
        _ => Ok(Value::Undefined),
    };
    let bubbles = to_boolean(&option("bubbles")?);
    let is_cancelable = to_boolean(&option("cancelable")?);
    let is_composed = to_boolean(&option("composed")?);
    let detail = if is_custom {
        Some(match option("detail")? {
            Value::Undefined => Value::Null,
            detail => detail,
        })
    } else {
        None
    };
    let mut event = Event::new(to_string(call.borrowed(0))?, false);
    event.bubbles.set(bubbles);
    event.is_cancelable.set(is_cancelable);
    event.is_composed = is_composed;
    event.detail = detail;
    Ok(create_from_constructor(call, name, default, Slots::Event(Box::new(event)))?.into())
}

fn not_options(options: &Value) -> Throw {
    invalid_argument("options", "argument must be of type object", options)
}

/// Calls the listeners of a target, and says whether nothing canceled the event.
fn dispatch(target: &Object, own: &EventTarget, event_object: &Object, event: &Event) -> bool {
    let kind = event.kind.borrow().clone();
    let value = Value::from(event_object);
    run_listeners(target, own, &kind, &value, Some((event_object, event)));
    !event.is_default_prevented()
}

/// Calls the listeners for a type. Those that take a value get `value`, and the others the event,
/// if there is one.
fn run_listeners(
    target: &Object,
    own: &EventTarget,
    kind: &JsString,
    value: &Value,
    event: Option<(&Object, &Event)>,
) {
    if let Some((object, event)) = event {
        object.will_hold(&target.into());
        *event.target.borrow_mut() = Some(target.clone());
        event.is_dispatching.set(true);
    }
    // Listeners added from here on don't see this event; those removed don't either.
    let listeners: Vec<Listener> = own
        .listeners
        .borrow()
        .iter()
        .filter(|listener| listener.kind == *kind)
        .cloned()
        .collect();
    for listener in listeners {
        let is_there = own
            .listeners
            .borrow()
            .iter()
            .any(|current| current.id == listener.id);
        if !is_there {
            continue;
        }
        if listener.is_once {
            remove_listener(target, own, |current| current.id == listener.id);
        }
        // An `on…` property can be set again while the event is on its way.
        let callback = own
            .listeners
            .borrow()
            .iter()
            .find(|current| current.id == listener.id)
            .map_or(listener.callback, |current| current.callback.clone());
        if listener.takes_value {
            call_listener(&callback, target, value);
        } else if let Some((object, event)) = event {
            event.is_passive.set(listener.is_passive);
            call_listener(&callback, target, &object.into());
            event.is_passive.set(false);
        }
        if event.is_some_and(|(_, event)| event.is_stopped_immediately.get()) {
            break;
        }
    }
    if let Some((_, event)) = event {
        event.is_dispatching.set(false);
    }
}

/// Calls one listener with an event or a value. What it throws doesn't reach whoever dispatched the event: it is
/// reported as uncaught.
fn call_listener(callback: &Value, target: &Object, value: &Value) {
    let arguments = std::slice::from_ref(value);
    let result = if callback.as_callable().is_some() {
        call_function(callback, &target.into(), arguments)
    } else {
        get_v_at(callback, site!("handleEvent")).and_then(|method| {
            if method.as_callable().is_some() {
                call_function(&method, callback, arguments)
            } else {
                Ok(Value::Undefined)
            }
        })
    };
    match result {
        Err(throw) => host::throw_later(throw),
        Ok(Value::Object(result)) if promise::is_promise(&(&result).into()) => {
            promise::then_native(&result, |outcome| {
                if let Err(throw) = outcome {
                    host::throw_later(throw);
                }
            });
        }
        Ok(_) => {}
    }
}

fn add_listener(target: &Object, own: &EventTarget, mut listener: Listener) -> u64 {
    let id = own.next_id.get();
    own.next_id.set(id + 1);
    listener.id = id;
    let kind = listener.kind.clone();
    target.will_hold(&listener.callback);
    own.listeners.borrow_mut().push(listener);
    // A signal someone listens to lives as long as those it follows.
    if let Some(signal) = &own.signal {
        for source_object in signal.sources.borrow().iter() {
            let Some(source) = signal_of(source_object) else {
                continue;
            };
            let mut observed = source.observed.borrow_mut();
            if !observed.contains(target) {
                source_object.add_candidate();
                observed.push(target.clone());
            }
        }
    }
    own.notify(&kind, true);
    id
}

fn remove_listener(target: &Object, own: &EventTarget, which: impl Fn(&Listener) -> bool) {
    // Dropped after the borrows: a listener can own anything.
    let removed = {
        let mut listeners = own.listeners.borrow_mut();
        let index = listeners.iter().position(which);
        index.map(|index| listeners.remove(index))
    };
    let mut unobserved = Vec::new();
    if let Some(signal) = &own.signal
        && own.listeners.borrow().is_empty()
    {
        for source in signal.sources.borrow().iter().filter_map(signal_of) {
            let mut observed = source.observed.borrow_mut();
            if let Some(index) = observed.iter().position(|object| object == target) {
                unobserved.push(observed.swap_remove(index));
            }
        }
    }
    drop(unobserved);
    if let Some(removed) = removed {
        own.notify(&removed.kind, false);
    }
}

/// The `capture` of the options of `addEventListener` and `removeEventListener`.
fn is_capture(options: &Value) -> Completion<bool> {
    match options {
        Value::Boolean(capture) => Ok(capture.get()),
        Value::Object(_) => Ok(to_boolean(&get_v_at(options, site!("capture"))?)),
        _ => Ok(false),
    }
}

fn missing_listener() -> Throw {
    type_error(
        "ERR_MISSING_ARGS",
        "The \"type\" and \"listener\" arguments must be specified",
    )
}

fn add_event_listener(call: &Call<'_>) -> Completion {
    let (target, own) = this_target(call)?;
    if call.arguments.len() < 2 {
        return Err(missing_listener());
    }
    let options = call.argument(2);
    if !matches!(
        options,
        Value::Undefined | Value::Null | Value::Boolean(_) | Value::Object(_)
    ) {
        return Err(not_options(&options));
    }
    let capture = is_capture(&options)?;
    let (once, passive, signal) = if let Value::Object(_) = options {
        let once = to_boolean(&get_v_at(&options, site!("once"))?);
        let passive = to_boolean(&get_v_at(&options, site!("passive"))?);
        (once, passive, get_v_at(&options, site!("signal"))?)
    } else {
        (false, false, Value::Undefined)
    };
    let signal = match &signal {
        Value::Undefined => None,
        signal => Some(signal.as_object().and_then(signal_of).ok_or_else(|| {
            invalid_argument(
                "options.signal",
                "property must be an instance of AbortSignal",
                signal,
            )
        })?),
    };
    let callback = call.argument(1);
    match &callback {
        Value::Object(_) => {}
        Value::Undefined | Value::Null => return Ok(Value::Undefined),
        callback => {
            return Err(invalid_argument(
                "listener",
                "argument must be an instance of EventListener",
                callback,
            ));
        }
    }
    let kind = to_string(call.borrowed(0))?;
    let is_known = own.listeners.borrow().iter().any(|listener| {
        !listener.is_handler
            && listener.kind == kind
            && listener.is_capture == capture
            && crate::is_strictly_equal(&listener.callback, &callback)
    });
    if is_known || signal.is_some_and(Signal::is_aborted) {
        return Ok(Value::Undefined);
    }
    let listener = Listener {
        id: 0,
        kind,
        callback,
        is_capture: capture,
        is_once: once,
        is_passive: passive,
        is_handler: false,
        takes_value: false,
    };
    let id = add_listener(target, own, listener);
    if let Some(signal) = signal {
        let mut removals = signal.removals.borrow_mut();
        removals.retain(|(target, _)| target.upgrade().is_some());
        removals.push((target.downgrade(), id));
    }
    Ok(Value::Undefined)
}

fn remove_event_listener(call: &Call<'_>) -> Completion {
    let (target, own) = this_target(call)?;
    if call.arguments.len() < 2 {
        return Err(missing_listener());
    }
    let kind = to_string(call.borrowed(0))?;
    let callback = call.argument(1);
    let capture = is_capture(call.borrowed(2))?;
    remove_listener(target, own, |listener| {
        !listener.is_handler
            && listener.kind == kind
            && listener.is_capture == capture
            && crate::is_strictly_equal(&listener.callback, &callback)
    });
    Ok(Value::Undefined)
}

fn dispatch_event(call: &Call<'_>) -> Completion {
    let (target, own) = this_target(call)?;
    let argument = call.argument(0);
    let Some((object, event)) = argument
        .as_object()
        .and_then(|object| Some((object, event_of(object)?)))
    else {
        return Err(invalid_argument(
            "event",
            "argument must be an instance of Event",
            &argument,
        ));
    };
    if event.is_dispatching.get() {
        return Err(plain_error(
            "ERR_EVENT_RECURSION",
            &format!(
                "The event \"{}\" is already being dispatched",
                event.kind.borrow()
            ),
        ));
    }
    Ok(dispatch(target, own, object, event).into())
}

fn target_in(value: &Value) -> Completion<(&Object, &EventTarget)> {
    value
        .as_object()
        .and_then(|object| Some((object, target_of(object)?)))
        .ok_or_else(|| invalid_this("EventTarget"))
}

/// Calls `observer` with the type of a listener of `target` that comes or goes, how many there are
/// now and whether one came.
pub fn observe(target: &Value, observer: Value) -> Completion<()> {
    let (target, own) = target_in(target)?;
    target.will_hold(&observer);
    drop(own.observer.replace(Some(observer)));
    Ok(())
}

/// Adds a listener that gets the value an event is about, as `on` of Node's `NodeEventTarget` does.
pub fn add_value_listener(
    target: &Value,
    kind: JsString,
    callback: Value,
    is_once: bool,
) -> Completion<()> {
    let (target, own) = target_in(target)?;
    match &callback {
        Value::Object(_) => {}
        Value::Undefined | Value::Null => return Ok(()),
        callback => {
            return Err(invalid_argument(
                "listener",
                "argument must be an instance of EventListener",
                callback,
            ));
        }
    }
    let is_known = own.listeners.borrow().iter().any(|listener| {
        !listener.is_handler
            && listener.kind == kind
            && !listener.is_capture
            && crate::is_strictly_equal(&listener.callback, &callback)
    });
    if !is_known {
        let listener = Listener {
            id: 0,
            kind,
            callback,
            is_capture: false,
            is_once,
            is_passive: false,
            is_handler: false,
            takes_value: true,
        };
        add_listener(target, own, listener);
    }
    Ok(())
}

/// How many listeners a target has for a type.
pub fn listener_count(target: &Value, kind: &JsString) -> Completion<usize> {
    Ok(target_in(target)?.1.count(kind))
}

/// `target_listeners(target, type)`: a target's listeners as `getEventListeners` gives them, or
/// `undefined` for another object.
pub fn target_listeners(call: &Call<'_>) -> Completion {
    let Some(own) = call.borrowed(0).as_object().and_then(target_of) else {
        return Ok(Value::Undefined);
    };
    let kind = to_string(call.borrowed(1))?;
    let found: Vec<Value> = own
        .listeners
        .borrow()
        .iter()
        .filter(|listener| listener.kind == kind)
        .map(|listener| {
            if !listener.is_handler {
                return listener.callback.clone();
            }
            // Node calls the value of an `on…` property from a function of its own.
            let callback = listener.callback.clone();
            let handler = native_closure("eventHandler", move |call| {
                call_function(&callback, call.this, call.arguments)
            });
            if let Some(function) = handler.as_object() {
                function.define("handler", listener.callback.clone(), Attributes::ALL);
            }
            handler
        })
        .collect();
    Ok(create_array_from_list(found).into())
}

/// The types a target has listeners for.
pub fn listener_types(target: &Value) -> Completion<Vec<JsString>> {
    let (_, own) = target_in(target)?;
    let mut kinds: Vec<JsString> = Vec::new();
    for listener in &*own.listeners.borrow() {
        if !kinds.contains(&listener.kind) {
            kinds.push(listener.kind.clone());
        }
    }
    Ok(kinds)
}

/// Removes every listener for a type, or for all of them. The observer doesn't hear of it, as in
/// Node.
pub fn remove_listeners(target: &Value, kind: Option<&JsString>) -> Completion<()> {
    let (_, own) = target_in(target)?;
    let removed: Vec<Listener> = match kind {
        None => own.listeners.take(),
        Some(kind) => {
            let mut listeners = own.listeners.borrow_mut();
            listeners.extract_if(.., |it| it.kind == *kind).collect()
        }
    };
    drop(removed);
    Ok(())
}

/// Calls the listeners for a type with a value, or with the event about it, which is only made if
/// one of them wants that.
pub fn dispatch_value(
    target: &Value,
    kind: &JsString,
    value: &Value,
    create_event: impl FnOnce() -> Completion,
) -> Completion<()> {
    let (target, own) = target_in(target)?;
    let needs_event = {
        let listeners = own.listeners.borrow();
        listeners
            .iter()
            .any(|it| it.kind == *kind && !it.takes_value)
    };
    let event = if needs_event {
        create_event()?
    } else {
        Value::Undefined
    };
    let known = event
        .as_object()
        .and_then(|object| Some((object, event_of(object)?)));
    run_listeners(target, own, kind, value, known);
    Ok(())
}

/// What `new Event(type, options)` reads of its options.
#[derive(Debug, Clone, Copy, Default)]
pub struct EventFlags {
    /// `bubbles`.
    pub bubbles: bool,
    /// `cancelable`.
    pub is_cancelable: bool,
    /// `composed`.
    pub is_composed: bool,
}

/// An event of a library's class that extends `Event`, with what it has besides.
#[must_use]
pub fn create_event(
    prototype: Object,
    kind: JsString,
    flags: EventFlags,
    class: &'static str,
    members: Vec<Value>,
) -> Value {
    let mut event = Event::new(kind, false);
    event.bubbles.set(flags.bubbles);
    event.is_cancelable.set(flags.is_cancelable);
    event.is_composed = flags.is_composed;
    event.more = Some((class, members));
    Object::with_slots(Some(prototype), Slots::Event(Box::new(event))).into()
}

/// What an event that [`create_event`] made has at this place, unless it's of another class.
#[must_use]
pub fn event_member(event: &Value, class: &str, index: usize) -> Option<Value> {
    let (own, members) = event_of(event.as_object()?)?.more.as_ref()?;
    members.get(index).filter(|_| *own == class).cloned()
}

/// The value of an `on…` property.
pub fn event_handler(target: &Value, kind: &JsString) -> Completion {
    Ok(target_in(target)?.1.handler(kind))
}

/// Sets an `on…` property.
pub fn set_event_handler(target: &Value, kind: JsString, value: Value) -> Completion<()> {
    let (target, own) = target_in(target)?;
    set_handler(target, own, kind, value);
    Ok(())
}

/// The method that shows an object as Node does: its class and some of its properties.
fn shown_as(prototype: &Object, code: fn(&Call<'_>) -> Completion) {
    let symbol: Symbol = symbol_for(&"nodejs.util.inspect.custom".into());
    prototype.symbol_method(symbol, 2, code);
}

fn show(call: &Call<'_>, properties: &[(&str, Value)]) -> Completion {
    let name = call
        .this
        .as_object()
        .and_then(constructor_name)
        .unwrap_or_default();
    let options = Options::from_object(call.borrowed(1))?;
    if matches!(call.argument(0), Value::Number(depth) if depth.get() < 0.0) {
        return Ok(name.into());
    }
    let shown = Object::new();
    for (key, value) in properties {
        shown.define(*key, value.clone(), Attributes::ALL);
    }
    let options = Options {
        depth: options.depth.map(|depth| depth - 1),
        ..options
    };
    Ok(format!("{name} {}", inspect_with(&shown.into(), options)).into())
}

fn prevent_default(call: &Call<'_>) -> Completion {
    let event = this_event(call)?;
    if !event.is_passive.get() {
        event.is_canceled.set(true);
    }
    Ok(Value::Undefined)
}

fn set_up_event(realm: &Intrinsics) {
    let prototype = &realm.event_prototype;
    let event = realm.constructor("Event", 1, prototype, |call| {
        construct_event(call, "Event", &intrinsics().event_prototype, false)
    });
    for (phase, name) in ["NONE", "CAPTURING_PHASE", "AT_TARGET", "BUBBLING_PHASE"]
        .into_iter()
        .enumerate()
    {
        event.define(name, phase.into(), Attributes::ENUMERABLE);
    }
    prototype.methods(&[
        ("initEvent", 1, |call| {
            let event = this_event(call)?;
            if call.arguments.is_empty() {
                return Err(type_error(
                    "ERR_MISSING_ARGS",
                    "The \"type\" argument must be specified",
                ));
            }
            if !event.is_dispatching.get() {
                let kind = to_string(call.borrowed(0))?;
                *event.kind.borrow_mut() = kind;
                event.bubbles.set(to_boolean(call.borrowed(1)));
                event.is_cancelable.set(to_boolean(call.borrowed(2)));
            }
            Ok(Value::Undefined)
        }),
        ("stopImmediatePropagation", 0, |call| {
            let event = this_event(call)?;
            event.is_stopped.set(true);
            event.is_stopped_immediately.set(true);
            Ok(Value::Undefined)
        }),
        ("preventDefault", 0, prevent_default),
        ("composedPath", 0, |call| {
            let target = this_event(call)?.current_target();
            Ok(create_array_from_list(target.map(Value::from)).into())
        }),
        ("stopPropagation", 0, |call| {
            this_event(call)?.is_stopped.set(true);
            Ok(Value::Undefined)
        }),
    ]);
    let target: crate::Code = |call| Ok(nullable(this_event(call)?.target.borrow().clone()));
    prototype.getter("target", target);
    prototype.getter("srcElement", target);
    prototype.getter("currentTarget", |call| {
        Ok(nullable(this_event(call)?.current_target()))
    });
    prototype.getter("type", |call| {
        Ok(this_event(call)?.kind.borrow().clone().into())
    });
    prototype.getter("cancelable", |call| {
        Ok(this_event(call)?.is_cancelable.get().into())
    });
    prototype.getter("defaultPrevented", |call| {
        Ok(this_event(call)?.is_default_prevented().into())
    });
    prototype.getter("timeStamp", |call| Ok(this_event(call)?.time_stamp.into()));
    prototype.accessor(
        "returnValue",
        |call| Ok((!this_event(call)?.is_default_prevented()).into()),
        Some(|call| {
            if !to_boolean(call.borrowed(0)) {
                prevent_default(call)?;
            }
            Ok(Value::Undefined)
        }),
    );
    prototype.getter("bubbles", |call| Ok(this_event(call)?.bubbles.get().into()));
    prototype.getter("composed", |call| Ok(this_event(call)?.is_composed.into()));
    prototype.getter("eventPhase", |call| {
        let phase = if this_event(call)?.is_dispatching.get() {
            2
        } else {
            0
        };
        Ok(phase.into())
    });
    prototype.accessor(
        "cancelBubble",
        |call| Ok(this_event(call)?.is_stopped.get().into()),
        Some(|call| {
            let event = this_event(call)?;
            if to_boolean(call.borrowed(0)) {
                event.is_stopped.set(true);
            }
            Ok(Value::Undefined)
        }),
    );
    prototype.getter("isTrusted", |call| Ok(this_event(call)?.is_trusted.into()));
    prototype.enumerate(&[
        "initEvent",
        "stopImmediatePropagation",
        "preventDefault",
        "target",
        "currentTarget",
        "srcElement",
        "type",
        "cancelable",
        "defaultPrevented",
        "timeStamp",
        "composedPath",
        "returnValue",
        "bubbles",
        "composed",
        "eventPhase",
        "cancelBubble",
        "stopPropagation",
        "isTrusted",
    ]);
    prototype.to_string_tag("Event");
    shown_as(prototype, |call| {
        let event = this_event(call)?;
        show(
            call,
            &[
                ("type", event.kind.borrow().clone().into()),
                ("defaultPrevented", event.is_default_prevented().into()),
                ("cancelable", event.is_cancelable.get().into()),
                ("timeStamp", event.time_stamp.into()),
            ],
        )
    });

    let prototype = &realm.custom_event_prototype;
    let custom = realm.constructor("CustomEvent", 1, prototype, |call| {
        construct_event(
            call,
            "CustomEvent",
            &intrinsics().custom_event_prototype,
            true,
        )
    });
    custom
        .set_prototype_of(Some(event))
        .expect("constructors are ordinary objects");
    prototype.getter("detail", |call| {
        this_event(call)?
            .detail
            .clone()
            .ok_or_else(|| invalid_this("CustomEvent"))
    });
    prototype.enumerate(&["detail"]);
    prototype.to_string_tag("CustomEvent");
}

fn new_signal() -> Object {
    let target = EventTarget {
        signal: Some(Signal::default()),
        ..EventTarget::default()
    };
    let prototype = intrinsics().abort_signal_prototype.clone();
    Object::with_slots(Some(prototype), Slots::EventTarget(Box::new(target)))
}

/// Whether a value is an `AbortSignal`.
pub fn is_abort_signal(value: &Value) -> bool {
    value.as_object().and_then(signal_of).is_some()
}

/// The signal of a new `AbortController`.
pub fn new_abort_signal() -> Value {
    new_signal().into()
}

/// Aborts a signal, as its `AbortController` does.
pub fn abort_signal(signal: &Value, reason: Value) {
    if let Value::Object(signal) = signal
        && !signal_of(signal).is_some_and(Signal::is_aborted)
    {
        abort(signal, &reason_or_default(reason));
    }
}

/// Why a signal was aborted, if it was.
#[must_use]
pub fn abort_reason(signal: &Value) -> Option<Value> {
    signal_of(signal.as_object()?)?.reason.borrow().clone()
}

/// The reason for `abort(reason)`.
fn reason_or_default(reason: Value) -> Value {
    match reason {
        Value::Undefined => dom_exception::create("AbortError", "This operation was aborted"),
        reason => reason,
    }
}

/// Signals abort: this signal's listeners run, then those of the signals that follow it.
fn abort(object: &Object, reason: &Value) {
    let Some(signal) = signal_of(object).filter(|signal| !signal.is_aborted()) else {
        return;
    };
    object.will_hold(reason);
    *signal.reason.borrow_mut() = Some(reason.clone());
    let mut aborted = vec![object.clone()];
    for dependent in signal.dependents.take() {
        let Some(dependent) = dependent.upgrade() else {
            continue;
        };
        if let Some(own) = signal_of(&dependent).filter(|own| !own.is_aborted()) {
            dependent.will_hold(reason);
            *own.reason.borrow_mut() = Some(reason.clone());
            aborted.push(dependent);
        }
    }
    for object in &aborted {
        run_abort_steps(object);
    }
    drop(signal.observed.take());
}

fn run_abort_steps(object: &Object) {
    let (Some(own), Some(signal)) = (target_of(object), signal_of(object)) else {
        return;
    };
    for (target, id) in signal.removals.take() {
        if let Some(target) = target.upgrade()
            && let Some(own) = target_of(&target)
        {
            remove_listener(&target, own, |listener| listener.id == id);
        }
    }
    let event = Object::with_slots(
        Some(intrinsics().event_prototype.clone()),
        Slots::Event(Box::new(Event::new("abort".into(), true))),
    );
    if let Some(slots) = event_of(&event) {
        dispatch(object, own, &event, slots);
    }
}

/// `AbortSignal.any(signals)`.
fn any(call: &Call<'_>) -> Completion {
    let signals = call.argument(0);
    if !matches!(signals, Value::Object(_)) {
        return Err(type_error(
            "ERR_INVALID_ARG_TYPE",
            "Value can not be converted to sequence.",
        ));
    }
    let signals = iterable_to_list(&signals, "")?;
    for (index, signal) in signals.iter().enumerate() {
        if signal.as_object().and_then(signal_of).is_none() {
            return Err(invalid_argument(
                &format!("signals[{index}]"),
                "argument must be an instance of AbortSignal",
                signal,
            ));
        }
    }
    let result = new_signal();
    let sources = signals
        .iter()
        .filter_map(|signal| Some((signal.as_object()?, signal.as_object().and_then(signal_of)?)));
    let Some(own) = signal_of(&result) else {
        return Ok(result.into());
    };
    for (_, source) in sources.clone() {
        if let Some(reason) = &*source.reason.borrow() {
            *own.reason.borrow_mut() = Some(reason.clone());
            return Ok(result.into());
        }
    }
    let mut follow = |source: &Object| {
        let mut sources = own.sources.borrow_mut();
        if let Some(signal) = signal_of(source)
            && !sources.contains(source)
        {
            let mut dependents = signal.dependents.borrow_mut();
            dependents.retain(|dependent| dependent.upgrade().is_some());
            dependents.push(result.downgrade());
            result.will_hold(&source.into());
            sources.push(source.clone());
        }
    };
    for (object, source) in sources {
        // Following what a signal follows makes the order of events that of the standard.
        let above = source.sources.borrow().clone();
        if above.is_empty() || source.is_listener.get() {
            follow(object);
        } else {
            above.iter().for_each(&mut follow);
        }
    }
    Ok(result.into())
}

/// A new signal that is aborted by a listener of `signal`, which isn't aborted yet, or nothing for
/// another object. It lives on by itself only while something listens to it.
#[must_use]
pub fn follow_signal(signal: &Value) -> Option<Value> {
    let source = signal.as_object()?;
    let target = target_of(source)?;
    target.signal.as_ref()?;
    let result = new_signal();
    let own = signal_of(&result)?;
    own.sources.borrow_mut().push(source.clone());
    own.is_listener.set(true);
    let follower = result.downgrade();
    let callback = native_closure("", move |call| {
        if let Some(follower) = follower.upgrade()
            && let Some(source) = call.this.as_object().and_then(signal_of)
        {
            let reason = source.reason.borrow().clone();
            abort(&follower, &reason.unwrap_or_default());
        }
        Ok(Value::Undefined)
    });
    let listener = Listener {
        id: 0,
        kind: "abort".into(),
        callback,
        is_capture: false,
        is_once: true,
        is_passive: false,
        is_handler: false,
        takes_value: false,
    };
    add_listener(source, target, listener);
    Some(result.into())
}

/// `AbortSignal.timeout(delay)`. The timer doesn't keep the program running.
fn timeout(call: &Call<'_>) -> Completion {
    let argument = call.argument(0);
    let Value::Number(delay) = argument else {
        return Err(invalid_argument(
            "delay",
            "argument must be of type number",
            &argument,
        ));
    };
    if delay.get().fract() != 0.0 || !delay.get().is_finite() {
        return Err(out_of_range("delay", "an integer", &argument));
    }
    if !(0.0..=4_294_967_295.0).contains(&delay.get()) {
        return Err(out_of_range("delay", ">= 0 && <= 4294967295", &argument));
    }
    let signal = new_signal();
    let own = signal.clone();
    host::set_background_timer(delay.get(), move || {
        let message = "The operation was aborted due to timeout";
        abort(&own, &dom_exception::create("TimeoutError", message));
    });
    Ok(signal.into())
}

fn set_up_abort(realm: &Intrinsics) {
    let prototype = &realm.abort_signal_prototype;
    let signal = realm.constructor("AbortSignal", 0, prototype, |_| {
        Err(type_error("ERR_ILLEGAL_CONSTRUCTOR", "Illegal constructor"))
    });
    signal
        .set_prototype_of(
            get_v_at(&(&realm.global).into(), site!("EventTarget"))
                .ok()
                .and_then(|target| target.as_object().cloned()),
        )
        .expect("constructors are ordinary objects");
    signal.methods(&[
        ("abort", 0, |call| {
            let signal = new_signal();
            if let Some(own) = signal_of(&signal) {
                *own.reason.borrow_mut() = Some(reason_or_default(call.argument(0)));
            }
            Ok(signal.into())
        }),
        ("timeout", 1, timeout),
        ("any", 1, any),
    ]);
    prototype.getter("aborted", |call| {
        Ok(this_signal(call)?.1.is_aborted().into())
    });
    prototype.getter("reason", |call| {
        Ok(this_signal(call)?
            .1
            .reason
            .borrow()
            .clone()
            .unwrap_or_default())
    });
    prototype.methods(&[("throwIfAborted", 0, |call| {
        match &*this_signal(call)?.1.reason.borrow() {
            Some(reason) => Err(Throw::new(reason.clone())),
            None => Ok(Value::Undefined),
        }
    })]);
    prototype.accessor("onabort", on_abort, Some(set_on_abort));
    prototype.enumerate(&["aborted", "onabort"]);
    prototype.to_string_tag("AbortSignal");
    shown_as(prototype, |call| {
        let is_aborted = this_signal(call)?.1.is_aborted();
        show(call, &[("aborted", is_aborted.into())])
    });

    let prototype = &realm.abort_controller_prototype;
    realm.constructor("AbortController", 0, prototype, |call| {
        if call.new_target.is_none() {
            return Err(needs_new("AbortController"));
        }
        let slots = Slots::AbortController(new_signal());
        let default = &intrinsics().abort_controller_prototype;
        Ok(create_from_constructor(call, "AbortController", default, slots)?.into())
    });
    prototype.methods(&[("abort", 0, |call| {
        let signal = this_controller(call)?;
        if !signal_of(signal).is_some_and(Signal::is_aborted) {
            abort(signal, &reason_or_default(call.argument(0)));
        }
        Ok(Value::Undefined)
    })]);
    prototype.getter("signal", |call| Ok(this_controller(call)?.into()));
    prototype.enumerate(&["abort", "signal"]);
    prototype.to_string_tag("AbortController");
    shown_as(prototype, |call| {
        let signal = this_controller(call)?.into();
        show(call, &[("signal", signal)])
    });
}

fn this_controller<'v>(call: &Call<'v>) -> Completion<&'v Object> {
    match call.this.as_object().map(Object::slots) {
        Some(Slots::AbortController(signal)) => Ok(signal),
        _ => Err(invalid_this("AbortController")),
    }
}

impl EventTarget {
    /// The value of the `on…` property for a type.
    fn handler(&self, kind: &JsString) -> Value {
        let listeners = self.listeners.borrow();
        let handler = listeners
            .iter()
            .find(|it| it.is_handler && it.kind == *kind);
        handler.map_or(Value::Null, |handler| handler.callback.clone())
    }
}

/// Sets the `on…` property for a type. Setting it again keeps its place among the listeners.
fn set_handler(target: &Object, own: &EventTarget, kind: JsString, callback: Value) {
    if !matches!(callback, Value::Object(_)) {
        remove_listener(target, own, |it| it.is_handler && it.kind == kind);
        return;
    }
    let mut callback = Some(callback);
    if let Some(handler) = own
        .listeners
        .borrow_mut()
        .iter_mut()
        .find(|it| it.is_handler && it.kind == kind)
    {
        // The old one is dropped after the borrow.
        std::mem::swap(&mut handler.callback, callback.as_mut().expect("just made"));
        return;
    }
    if let Some(callback) = callback {
        let listener = Listener {
            id: 0,
            kind,
            callback,
            is_capture: false,
            is_once: false,
            is_passive: false,
            is_handler: true,
            takes_value: false,
        };
        add_listener(target, own, listener);
    }
}

fn on_abort(call: &Call<'_>) -> Completion {
    let (_, own) = this_target(call)?;
    Ok(own.handler(&"abort".into()))
}

fn set_on_abort(call: &Call<'_>) -> Completion {
    let (target, own) = this_target(call)?;
    set_handler(target, own, "abort".into(), call.argument(0));
    Ok(Value::Undefined)
}

pub(super) fn set_up(realm: &Intrinsics) {
    set_up_event(realm);
    let prototype = &realm.event_target_prototype;
    realm.constructor("EventTarget", 0, prototype, |call| {
        if call.new_target.is_none() {
            return Err(needs_new("EventTarget"));
        }
        let slots = Slots::EventTarget(Box::default());
        let default = &intrinsics().event_target_prototype;
        Ok(create_from_constructor(call, "EventTarget", default, slots)?.into())
    });
    prototype.methods(&[
        ("addEventListener", 2, add_event_listener),
        ("removeEventListener", 2, remove_event_listener),
        ("dispatchEvent", 1, dispatch_event),
    ]);
    prototype.enumerate(&["addEventListener", "removeEventListener", "dispatchEvent"]);
    prototype.to_string_tag("EventTarget");
    shown_as(prototype, |call| {
        this_target(call)?;
        show(call, &[])
    });
    set_up_abort(realm);
}
