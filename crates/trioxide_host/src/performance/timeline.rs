//! The timeline: what is buffered of the entries, and who observes them.

use std::cell::{Cell, RefCell};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, JsString, Object, PropertyKey, Symbol, Value,
};

use super::{
    entry::{Entry, More, create, entry_of},
    missing_arguments, needs_argument, show, with_classes,
};
use crate::{
    common::{illegal_constructor, invalid_this, name_interface, needs_new, object},
    errors::{check_function, check_object, invalid_type, invalid_value},
};

const SUPPORTED: [&str; 9] = [
    "dns", "function", "gc", "http", "http2", "mark", "measure", "net", "resource",
];

/// The types whose entries `performance` returns.
const BUFFERED: [&str; 3] = ["mark", "measure", "resource"];

struct Observer {
    entries: RefCell<Vec<Value>>,
    /// The types it was given that there are.
    kinds: RefCell<Vec<&'static str>>,
    /// Whether it was given a list of types, once it was given any.
    is_multiple: Cell<Option<bool>>,
}

/// What a `PerformanceObserverEntryList` has.
struct List(Vec<Value>);

struct Timeline {
    /// The entries of each of the types in [`BUFFERED`].
    buffers: [Vec<Value>; 3],
    /// The observers that have a type.
    observers: Vec<Value>,
    /// Those that wait for being told of entries.
    pending: Vec<Value>,
    is_dispatching: bool,
}

thread_local! {
    static TIMELINE: RefCell<Timeline> = const {
        RefCell::new(Timeline {
            buffers: [const { Vec::new() }; 3],
            observers: Vec::new(),
            pending: Vec::new(),
            is_dispatching: false,
        })
    };
    /// The Symbol under which an observer has its callback, where the collector sees it.
    static CALLBACK: PropertyKey =
        PropertyKey::Symbol(Symbol::new(Some("kObserverCallback".into())));
}

fn with<T>(act: impl FnOnce(&mut Timeline) -> T) -> T {
    TIMELINE.with_borrow_mut(act)
}

fn sort(entries: &mut [Value]) {
    let start = |entry: &Value| entry_of(entry).map_or(0.0, |entry| entry.start);
    entries.sort_by(|one, other| {
        let order = start(one).partial_cmp(&start(other));
        order.unwrap_or(std::cmp::Ordering::Equal)
    });
}

fn has_name(entry: &Value, name: &JsString) -> bool {
    matches!(entry_of(entry), Some(Entry { name: Value::String(own), .. }) if own == name)
}

fn has_kind(entry: &Value, kind: &JsString) -> bool {
    entry_of(entry).is_some_and(|entry| entry.kind == *kind)
}

/// Adds an entry to the ones that `performance` returns.
pub(super) fn buffer(kind: &str, entry: Value) {
    if let Some(index) = BUFFERED.iter().position(|own| *own == kind) {
        with(|timeline| timeline.buffers[index].push(entry));
    }
}

pub(super) fn buffered_resources() -> usize {
    with(|timeline| timeline.buffers[2].len())
}

/// Forgets the entries of a type, or those of them with a name.
pub(super) fn clear(kind: &str, name: Option<&JsString>) {
    let Some(index) = BUFFERED.iter().position(|own| *own == kind) else {
        return;
    };
    let removed = with(|timeline| {
        let is_removed = |entry: &mut Value| name.is_none_or(|name| has_name(entry, name));
        let entries = &mut timeline.buffers[index];
        entries.extract_if(.., is_removed).collect::<Vec<_>>()
    });
    drop(removed);
}

/// The buffered entries, of a name and of a type if those are given.
pub(super) fn buffered(name: Option<&JsString>, kind: Option<&JsString>) -> Vec<Value> {
    let mut entries: Vec<_> = with(|timeline| {
        let all = timeline.buffers.iter().flatten();
        all.filter(|entry| {
            name.is_none_or(|name| has_name(entry, name))
                && kind.is_none_or(|kind| has_kind(entry, kind))
        })
        .cloned()
        .collect()
    });
    sort(&mut entries);
    entries
}

fn observer_of(object: &Value) -> Option<&Observer> {
    js::host_data(object)
}

fn has(all: &[Value], object: &Value) -> bool {
    all.iter().any(|own| own.as_object() == object.as_object())
}

fn schedule(observer: &Value) -> Completion<()> {
    let is_dispatching = with(|timeline| {
        if !has(&timeline.pending, observer) {
            timeline.pending.push(observer.clone());
        }
        std::mem::replace(&mut timeline.is_dispatching, true)
    });
    if is_dispatching {
        return Ok(());
    }
    soon(|_| {
        let pending = with(|timeline| {
            timeline.is_dispatching = false;
            std::mem::take(&mut timeline.pending)
        });
        for observer in &pending {
            dispatch(observer)?;
        }
        Ok(Value::Undefined)
    })
}

/// Calls something in the next turn of the event loop.
pub(super) fn soon(code: js::Code) -> Completion<()> {
    let set = js::host_global_at(js::site!("setImmediate"))?;
    js::call(&set, &Value::Undefined, &[js::native_method("", 0, code)])?;
    Ok(())
}

fn dispatch(observer: &Value) -> Completion<()> {
    let mut entries = observer_of(observer).map_or_else(Vec::new, |own| own.entries.take());
    sort(&mut entries);
    let prototype = with_classes(|classes| Value::from(&classes.list.1));
    let list = js::host_object(&prototype, Box::new(List(entries)));
    let callback = js::get_v(observer, &CALLBACK.with(Clone::clone))?;
    js::call(&callback, observer, &[list.into(), observer.clone()])?;
    Ok(())
}

/// Gives an entry to those that observe its type.
pub(super) fn enqueue(kind: &str, entry: &Value) -> Completion<()> {
    let observers: Vec<_> = with(|timeline| {
        let is_told =
            |own: &&Value| observer_of(own).is_some_and(|own| own.kinds.borrow().contains(&kind));
        timeline.observers.iter().filter(is_told).cloned().collect()
    });
    for observer in &observers {
        if let Some(own) = observer_of(observer) {
            own.entries.borrow_mut().push(entry.clone());
            schedule(observer)?;
        }
    }
    Ok(())
}

/// Whether something observes a type, for modules that only then make entries of it.
pub(super) fn is_observed(kind: &str) -> bool {
    with(|timeline| {
        let mut all = timeline.observers.iter().filter_map(observer_of);
        all.any(|own| own.kinds.borrow().contains(&kind))
    })
}

/// An entry for something that began at `start` and ends now.
pub(crate) fn finish(name: Value, kind: JsString, start: f64, detail: Value) -> Completion {
    let text = kind.to_string();
    let entry = create(Entry {
        name,
        kind,
        start,
        duration: js::now() - start,
        more: More::Node(detail),
    });
    enqueue(&text, &entry)?;
    Ok(entry)
}

fn list<'c>(call: &'c Call<'_>) -> Completion<&'c [Value]> {
    let own: Option<&List> = js::host_data(call.this);
    let own = own.ok_or_else(|| invalid_this("PerformanceObserverEntryList"))?;
    Ok(&own.0)
}

fn array(entries: impl IntoIterator<Item = Value>) -> Value {
    js::create_array_from_list(entries).into()
}

fn custom() -> Symbol {
    js::shared_symbol("nodejs.util.inspect.custom")
}

pub(super) fn make_list_class() -> Completion<(Object, Object)> {
    let name = "PerformanceObserverEntryList";
    let made = js::native_class(name, 0, None, |_| Err(illegal_constructor()))?;
    let prototype = &made.1;
    prototype.define_functions(&[
        ("getEntries", 0, |call| {
            Ok(array(list(call)?.iter().cloned()))
        }),
        ("getEntriesByType", 1, |call| {
            let entries = list(call)?;
            needs_argument(call, "type")?;
            let kind = js::to_string(call.borrowed(0))?;
            let found = entries.iter().filter(|entry| has_kind(entry, &kind));
            Ok(array(found.cloned()))
        }),
        ("getEntriesByName", 1, |call| {
            let entries = list(call)?;
            needs_argument(call, "name")?;
            let name = js::to_string(call.borrowed(0))?;
            let kind = match call.borrowed(1) {
                kind if kind.is_nullish() => None,
                kind => Some(kind),
            };
            let is_kind = |entry: &Value| match kind {
                Some(Value::String(kind)) => has_kind(entry, kind),
                kind => kind.is_none(),
            };
            let is_found = |entry: &&Value| has_name(entry, &name) && is_kind(entry);
            Ok(array(entries.iter().filter(is_found).cloned()))
        }),
    ]);
    prototype.define_symbol_method(custom(), 3, |call| {
        show(call, "PerformanceObserverEntryList", || {
            Ok(array(list(call)?.iter().cloned()))
        })
    });
    name_interface(prototype, name);
    Ok(made)
}

fn this<'c>(call: &'c Call<'_>) -> Completion<&'c Observer> {
    observer_of(call.this).ok_or_else(|| invalid_this("PerformanceObserver"))
}

fn construct(call: &Call<'_>) -> Completion {
    needs_new(call, "PerformanceObserver")?;
    let callback = call.borrowed(0);
    check_function(callback, "callback")?;
    let default = with_classes(|classes| classes.observer.1.clone());
    let prototype = js::prototype_for(call, &default)?;
    let own = Observer {
        entries: RefCell::default(),
        kinds: RefCell::default(),
        is_multiple: Cell::new(None),
    };
    let made = js::host_object(&prototype.into(), Box::new(own));
    let key = CALLBACK.with(Clone::clone);
    made.define_value(key, callback.clone(), Attributes::HIDDEN);
    Ok(made.into())
}

fn invalid_modification(kind: &str) -> js::Throw {
    let message = format!("PerformanceObserver can not change to {kind}");
    js::dom_exception("InvalidModificationError", &message)
}

/// One of the types that there are.
fn supported(kind: &Value) -> Option<&'static str> {
    let Value::String(kind) = kind else {
        return None;
    };
    SUPPORTED.into_iter().find(|own| *kind == **own)
}

fn observe(call: &Call<'_>) -> Completion {
    let (object, own) = (call.this, this(call)?);
    let options = match call.argument(0) {
        Value::Undefined => Object::new().into(),
        options => options,
    };
    check_object(&options, "options")?;
    let kinds = js::get_v_at(&options, js::site!("entryTypes"))?;
    let kind = js::get_v_at(&options, js::site!("type"))?;
    let is_buffered = js::to_boolean(&js::get_v_at(&options, js::site!("buffered"))?);
    if kinds.is_undefined() && kind.is_undefined() {
        return Err(missing_arguments(&["options.entryTypes", "options.type"]));
    }
    if !kinds.is_nullish() && !kind.is_nullish() {
        let reason = "options.entryTypes can not set with options.type together";
        return Err(invalid_value("options.entryTypes", &kinds, reason));
    }
    match own.is_multiple.get() {
        None => own.is_multiple.set(Some(kind.is_undefined())),
        Some(false) if !kinds.is_undefined() => {
            return Err(invalid_modification("multiple observations"));
        }
        Some(true) if !kind.is_undefined() => {
            return Err(invalid_modification("single observation"));
        }
        Some(_) => {}
    }
    if own.is_multiple.get() == Some(true) {
        if !js::is_array(&kinds)? {
            return Err(invalid_type("options.entryTypes", "string[]", &kinds));
        }
        let mut found = Vec::new();
        for kind in js::iterable_to_list(&kinds, "options.entryTypes")? {
            found.extend(supported(&kind).filter(|kind| !found.contains(kind)));
        }
        own.kinds.replace(found);
    } else {
        let Some(name) = supported(&kind) else {
            return Ok(Value::Undefined);
        };
        let is_new = !own.kinds.borrow().contains(&name);
        if is_new {
            own.kinds.borrow_mut().push(name);
        }
        if is_buffered {
            own.entries
                .borrow_mut()
                .extend(buffered(None, Some(&name.into())));
            schedule(object)?;
        }
    }
    if own.kinds.borrow().is_empty() {
        disconnect(object, own);
        return Ok(Value::Undefined);
    }
    with(|timeline| {
        if !has(&timeline.observers, object) {
            timeline.observers.push(object.clone());
            crate::optional::set_timeline_observers(timeline.observers.len());
        }
    });
    Ok(Value::Undefined)
}

fn disconnect(object: &Value, own: &Observer) {
    own.kinds.take();
    own.is_multiple.set(None);
    let entries = own.entries.take();
    with(|timeline| {
        timeline
            .observers
            .retain(|own| own.as_object() != object.as_object());
        timeline
            .pending
            .retain(|own| own.as_object() != object.as_object());
        crate::optional::set_timeline_observers(timeline.observers.len());
    });
    drop(entries);
}

pub(super) fn make_observer_class() -> Completion<(Object, Object)> {
    let made = js::native_class("PerformanceObserver", 1, None, construct)?;
    let supported = js::create_array_from_list(SUPPORTED.map(Value::from));
    let freeze = crate::common::get(&js::host_global_at(js::site!("Object"))?, "freeze")?;
    js::call(&freeze, &Value::Undefined, &[(&supported).into()])?;
    let supported: Value = supported.into();
    let getter = crate::common::closure("get supportedEntryTypes", [&supported], |call| {
        let [supported] = call.values();
        Ok(supported.clone())
    });
    if let Value::Object(getter) = getter {
        js::define_getter(&made.0, &"supportedEntryTypes".into(), &getter, false)?;
    }
    let prototype = &made.1;
    prototype.define_functions(&[
        ("observe", 0, observe),
        ("disconnect", 0, |call| {
            let (object, own) = (call.this, this(call)?);
            disconnect(object, own);
            Ok(Value::Undefined)
        }),
        ("takeRecords", 0, |call| {
            Ok(array(this(call)?.entries.take()))
        }),
    ]);
    prototype.define_symbol_method(custom(), 3, |call| {
        show(call, "PerformanceObserver", || {
            let (object, own) = (call.this, this(call)?);
            let (is_connected, is_pending) = with(|timeline| {
                (
                    has(&timeline.observers, object),
                    has(&timeline.pending, object),
                )
            });
            let kinds = own.kinds.borrow();
            let entries = own.entries.borrow();
            Ok(object_of_observer(
                is_connected,
                is_pending,
                &kinds,
                &entries,
            ))
        })
    });
    name_interface(prototype, "PerformanceObserver");
    Ok(made)
}

fn object_of_observer(
    is_connected: bool,
    is_pending: bool,
    kinds: &[&'static str],
    entries: &[Value],
) -> Value {
    object([
        ("connected", is_connected.into()),
        ("pending", is_pending.into()),
        (
            "entryTypes",
            array(kinds.iter().map(|kind| Value::from(*kind))),
        ),
        ("buffer", array(entries.iter().cloned())),
    ])
    .into()
}
