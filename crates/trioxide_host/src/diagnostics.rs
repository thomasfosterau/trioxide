//! `node:diagnostics_channel`.

use std::{cell::RefCell, collections::HashMap};

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, PropertyKey, Throw, Value};

use crate::{
    common::{closure, get, needs_new},
    errors::{check_function, invalid_type},
};

/// What a subscriber throws doesn't reach the publisher.
fn throw_later(error: Throw) {
    js::next_tick(move || Err(error));
}

/// A channel by its name.
struct Known {
    /// The program may be done with the channel.
    reference: js::WeakReference,
    /// How many subscribers and stores keep it, and the channel if there are any.
    kept: Option<(usize, Object)>,
}

/// The channels, and how many there were after those that are gone were last taken out.
#[derive(Default)]
struct Channels {
    by_name: HashMap<PropertyKey, Known>,
    last_count: usize,
}

thread_local! {
    static CHANNELS: RefCell<Channels> = RefCell::default();
}

fn is_name(name: &Value) -> bool {
    matches!(name, Value::String(_) | Value::Symbol(_))
}

fn key_of(name: &Value) -> Completion<Option<PropertyKey>> {
    if is_name(name) {
        js::to_property_key(name).map(Some)
    } else {
        Ok(None)
    }
}

/// The channel with a name, if there is one.
fn known(name: &Value) -> Completion<Option<Value>> {
    let Some(key) = key_of(name)? else {
        return Ok(None);
    };
    let find = |channels: &Channels| channels.by_name.get(&key)?.reference.get();
    Ok(CHANNELS.with_borrow(find).map(Value::from))
}

fn remember(name: &Value, channel: &Object) -> Completion<()> {
    let Some(key) = key_of(name)? else {
        return Ok(());
    };
    CHANNELS.with_borrow_mut(|channels| {
        if channels.by_name.len() > 64 + 2 * channels.last_count {
            let is_there = |known: &Known| known.reference.get().is_some();
            channels.by_name.retain(|_, known| is_there(known));
            channels.last_count = channels.by_name.len();
        }
        let known = Known {
            reference: js::WeakReference::new(channel),
            kept: None,
        };
        channels.by_name.insert(key, known);
    });
    Ok(())
}

/// Counts what uses a channel, which stays as long as something does.
fn count(channel: &Value, is_more: bool) -> Completion<()> {
    let own = this_object(channel)?;
    let name = js::get_v_at(channel, js::site!("name"))?;
    let Some(key) = key_of(&name)? else {
        return Ok(());
    };
    let before = CHANNELS.with_borrow_mut(|channels| {
        let known = channels.by_name.get_mut(&key)?;
        let count = known.kept.as_ref().map_or(0, |(count, _)| *count);
        let count = if is_more {
            count + 1
        } else {
            count.saturating_sub(1)
        };
        let kept = (count > 0).then(|| (count, own.clone()));
        std::mem::replace(&mut known.kept, kept)
    });
    drop(before);
    Ok(())
}

/// The class of channels, and the one that those with subscribers or stores have in its place, so
/// that the others do nothing.
#[derive(Clone)]
struct Classes {
    constructor: Object,
    idle: Object,
    active: Object,
}

fn make_classes() -> Completion<Classes> {
    let (constructor, idle) = js::native_class("Channel", 1, None, |call| {
        needs_new(call, "Channel")?;
        let prototype = js::prototype_for(call, &classes()?.idle)?;
        Ok(new_channel(&prototype, call.borrowed(0))?.into())
    })?;
    constructor.define_symbol_method(js::Symbol::has_instance(), 1, |call| {
        let Value::Object(own) = call.borrowed(0) else {
            return Ok(false.into());
        };
        let prototype = own.get_prototype_of()?;
        let classes = classes()?;
        let is_one = prototype.is_some_and(|own| own == classes.idle || own == classes.active);
        Ok(is_one.into())
    });
    idle.define_methods(&[
        ("subscribe", 1, |call| {
            activate(call.this)?;
            subscribe(call)
        }),
        ("unsubscribe", 0, |_| Ok(false.into())),
        ("bindStore", 2, |call| {
            activate(call.this)?;
            bind_store(call)
        }),
        ("unbindStore", 0, |_| Ok(false.into())),
        ("publish", 0, |_| Ok(Value::Undefined)),
        ("runStores", 3, |call| {
            let values = call.arguments.get(3..).unwrap_or_default();
            js::call(call.borrowed(1), call.borrowed(2), values)
        }),
    ]);
    let (_, active) = js::native_class("ActiveChannel", 0, None, |call| {
        needs_new(call, "ActiveChannel")?;
        Ok(Object::new().into())
    })?;
    active.define_methods(&[
        ("subscribe", 1, subscribe),
        ("unsubscribe", 1, unsubscribe),
        ("bindStore", 2, bind_store),
        ("unbindStore", 1, unbind_store),
        ("publish", 1, publish),
        ("runStores", 3, run_stores),
    ]);
    let hidden = Attributes::CONFIGURABLE;
    idle.define_accessor("hasSubscribers", |_| Ok(false.into()), None, hidden);
    active.define_accessor("hasSubscribers", |_| Ok(true.into()), None, hidden);
    Ok(Classes {
        constructor,
        idle,
        active,
    })
}

fn classes() -> Completion<Classes> {
    thread_local!(static CLASSES: RefCell<Option<Classes>> = const { RefCell::new(None) });
    if let Some(classes) = CLASSES.with_borrow(Clone::clone) {
        return Ok(classes);
    }
    let classes = make_classes()?;
    CLASSES.with_borrow_mut(|own| *own = Some(classes.clone()));
    Ok(classes)
}

fn new_channel(prototype: &Object, name: &Value) -> Completion<Object> {
    let own = Object::create(Some(prototype.clone()));
    own.define_value("_subscribers", Value::Undefined, Attributes::ALL);
    own.define_value("_stores", Value::Undefined, Attributes::ALL);
    own.define_value("name", name.clone(), Attributes::ALL);
    remember(name, &own)?;
    Ok(own)
}

fn this_object(this: &Value) -> Completion<&Object> {
    this.as_object()
        .ok_or_else(|| js::type_error("The value of \"this\" is not a Channel"))
}

/// Gives a channel its first subscriber or store.
fn activate(this: &Value) -> Completion<()> {
    let own = this_object(this)?;
    own.set_prototype_of(Some(classes()?.active))?;
    let stores = js::evaluate_new(&js::host_global_at(js::site!("Map"))?, &[], "Map")?;
    js::put_value_at(
        this,
        js::site!("_subscribers"),
        js::create_array_from_list([]).into(),
    )?;
    js::put_value_at(this, js::site!("_stores"), stores)
}

/// Has a channel without subscribers and stores do nothing again.
fn deactivate(this: &Value) -> Completion<()> {
    let subscribers = js::get_v_at(this, js::site!("_subscribers"))?;
    if js::to_boolean(&js::get_v_at(&subscribers, js::site!("length"))?) {
        return Ok(());
    }
    let stores = js::get_v_at(this, js::site!("_stores"))?;
    if js::to_boolean(&js::get_v_at(&stores, js::site!("size"))?) {
        return Ok(());
    }
    this_object(this)?.set_prototype_of(Some(classes()?.idle))?;
    js::put_value_at(this, js::site!("_subscribers"), Value::Undefined)?;
    js::put_value_at(this, js::site!("_stores"), Value::Undefined)
}

/// The subscribers now. Those that a message is being published to stay the same.
fn subscribers(this: &Value) -> Completion<Vec<Value>> {
    match js::get_v_at(this, js::site!("_subscribers"))? {
        Value::Undefined => Ok(Vec::new()),
        list => js::create_list_from_array_like(&list),
    }
}

fn subscribe(call: &Call<'_>) -> Completion {
    let own = call.borrowed(0);
    check_function(own, "subscription")?;
    let mut list = subscribers(call.this)?;
    list.push(own.clone());
    js::put_value_at(
        call.this,
        js::site!("_subscribers"),
        js::create_array_from_list(list).into(),
    )?;
    count(call.this, true)?;
    Ok(Value::Undefined)
}

fn unsubscribe(call: &Call<'_>) -> Completion {
    let mut list = subscribers(call.this)?;
    let is_own = |own: &Value| js::is_strictly_equal(own, call.borrowed(0));
    let Some(index) = list.iter().position(is_own) else {
        return Ok(false.into());
    };
    list.remove(index);
    js::put_value_at(
        call.this,
        js::site!("_subscribers"),
        js::create_array_from_list(list).into(),
    )?;
    count(call.this, false)?;
    deactivate(call.this)?;
    Ok(true.into())
}

/// Calls a method of the map of stores.
macro_rules! of_stores {
    ($this:expr, $name:literal, $arguments:expr) => {{
        let stores = js::get_v_at($this, js::site!("_stores"))?;
        let method = js::Method::member(&stores, js::site!($name))?;
        method.call($arguments, concat!("stores.", $name))?
    }};
}

fn bind_store(call: &Call<'_>) -> Completion {
    let [store, transform] = [call.argument(0), call.argument(1)];
    if !js::to_boolean(&of_stores!(call.this, "has", std::slice::from_ref(&store))) {
        count(call.this, true)?;
    }
    of_stores!(call.this, "set", &[store, transform]);
    Ok(Value::Undefined)
}

fn unbind_store(call: &Call<'_>) -> Completion {
    let was_bound = of_stores!(call.this, "delete", &[call.argument(0)]);
    if js::to_boolean(&was_bound) {
        count(call.this, false)?;
        deactivate(call.this)?;
    }
    Ok(was_bound)
}

fn publish(call: &Call<'_>) -> Completion {
    for subscriber in subscribers(call.this)? {
        let name = js::get_v_at(call.this, js::site!("name"))?;
        let arguments = [call.argument(0), name];
        if let Err(error) = js::call(&subscriber, &Value::Undefined, &arguments) {
            throw_later(error);
        }
    }
    Ok(Value::Undefined)
}

/// Calls a method of a channel, which the program may have replaced.
fn publish_to(channel: &Value, data: &Value) -> Completion<()> {
    let method = js::Method::member(channel, js::site!("publish"))?;
    method.call(std::slice::from_ref(data), "channel.publish")?;
    Ok(())
}

fn run_stores_of(channel: &Value, data: &Value, run: Value) -> Completion {
    let method = js::Method::member(channel, js::site!("runStores"))?;
    method.call(&[data.clone(), run], "channel.runStores")
}

/// `runStores(data, run, self, ...values)`: publishes, and runs a function while each of the
/// stores has the data, the last one first.
fn run_stores(call: &Call<'_>) -> Completion {
    let stores = js::get_v_at(call.this, js::site!("_stores"))?;
    let stores = js::iterable_to_list(&stores, "stores")?;
    let [data, run, this] = [0, 1, 2].map(|index| call.borrowed(index));
    let values = call.arguments.get(3..).unwrap_or_default();
    if stores.is_empty() {
        publish_to(call.this, data)?;
        return js::call(run, this, values);
    }
    let values = js::create_array_from_list(values.to_vec()).into();
    let captured = [call.this, data, run, this, &values];
    let mut next = closure("run", captured, |call| {
        let [channel, data, run, this, values] = call.values();
        publish_to(channel, data)?;
        js::call(run, this, &js::create_list_from_array_like(values)?)
    });
    for entry in stores {
        let [store, transform] = [
            js::get_element_at(&entry, 0)?,
            js::get_element_at(&entry, 1)?,
        ];
        next = closure("", [&store, &transform, data, &next], |call| {
            let [store, transform, data, next] = call.values();
            let context = if transform.is_undefined() {
                data.clone()
            } else {
                match js::call(transform, &Value::Undefined, std::slice::from_ref(data)) {
                    Ok(context) => context,
                    Err(error) => {
                        throw_later(error);
                        return js::call(next, &Value::Undefined, &[]);
                    }
                }
            };
            let method = js::Method::member(store, js::site!("run"))?;
            method.call(&[context, next.clone()], "store.run")
        });
    }
    js::call(&next, &Value::Undefined, &[])
}

/// `channel(name)`.
fn channel_named(name: &Value) -> Completion {
    if let Some(own) = known(name)? {
        return Ok(own);
    }
    if !is_name(name) {
        return Err(invalid_type(
            "channel",
            "one of type string or symbol",
            name,
        ));
    }
    Ok(new_channel(&classes()?.idle, name)?.into())
}

const EVENTS: [&str; 5] = ["start", "end", "asyncStart", "asyncEnd", "error"];

fn channel_of(source: &Value, event: &str) -> Completion {
    match source {
        Value::String(name) => channel_named(&format!("tracing:{name}:{event}").into()),
        Value::Object(own) if !own.is_callable() => {
            let own = get(source, event)?;
            if !js::instanceof_operator(&own, &(&classes()?.constructor).into())? {
                let name = format!("nameOrChannels.{event}");
                return Err(invalid_type(&name, "an instance of Channel", &own));
            }
            Ok(own)
        }
        _ => {
            let expected = "of type string or an instance of TracingChannel or Object";
            Err(invalid_type("nameOrChannels", expected, source))
        }
    }
}

/// The channels of a `TracingChannel` that its methods use.
struct Tracing {
    start: Value,
    end: Value,
    async_start: Value,
    async_end: Value,
    error: Value,
}

impl Tracing {
    fn of(this: &Value) -> Completion<Self> {
        Ok(Self {
            start: js::get_v_at(this, js::site!("start"))?,
            end: js::get_v_at(this, js::site!("end"))?,
            async_start: js::get_v_at(this, js::site!("asyncStart"))?,
            async_end: js::get_v_at(this, js::site!("asyncEnd"))?,
            error: js::get_v_at(this, js::site!("error"))?,
        })
    }

    fn fail(&self, context: &Value, error: Value) -> Completion<()> {
        js::put_value_at(context, js::site!("error"), error)?;
        publish_to(&self.error, context)
    }

    fn settle(&self, context: &Value) -> Completion<()> {
        publish_to(&self.async_start, context)?;
        publish_to(&self.async_end, context)
    }
}

/// Runs a function of the program between the events `start` and `end`. `finish` gets what it
/// returned, and gives what the caller gets.
fn trace(call: &Call<'_>, traced: &Traced, finish: js::Code) -> Completion {
    let finish = closure("", [call.this, &traced.context], finish);
    let values = js::create_array_from_list(traced.values.clone()).into();
    let captured = [
        call.this,
        &traced.context,
        &traced.run,
        &traced.this,
        &values,
        &finish,
    ];
    let run = closure("", captured, |call| {
        let [own, context, run, this, values, finish] = call.values();
        let own = Tracing::of(own)?;
        let values = js::create_list_from_array_like(values)?;
        let result = js::call(run, this, &values)
            .and_then(|result| js::call(finish, &Value::Undefined, &[result]));
        if let Err(error) = &result {
            own.fail(context, error.value().clone())?;
        }
        publish_to(&own.end, context)?;
        result
    });
    run_stores_of(&Tracing::of(call.this)?.start, &traced.context, run)
}

/// What a method that traces is called with.
struct Traced {
    run: Value,
    context: Value,
    this: Value,
    values: Vec<Value>,
}

impl Traced {
    /// The arguments, where the context is at an index.
    fn new(call: &Call<'_>, index: usize) -> Self {
        let context = match call.borrowed(index) {
            Value::Undefined => Object::new().into(),
            context => context.clone(),
        };
        Self {
            run: call.argument(0),
            context,
            this: call.argument(index + 1),
            values: call.arguments.get(index + 2..).unwrap_or_default().to_vec(),
        }
    }

    /// Calls the function without telling of it, if nobody listens.
    fn untold(&self, call: &Call<'_>) -> Completion<Option<Value>> {
        if js::to_boolean(&js::get_v_at(call.this, js::site!("hasSubscribers"))?) {
            return Ok(None);
        }
        js::call(&self.run, &self.this, &self.values).map(Some)
    }
}

/// `traceSync(run, context, self, ...values)`.
fn trace_sync(call: &Call<'_>) -> Completion {
    let traced = Traced::new(call, 1);
    if let Some(result) = traced.untold(call)? {
        return Ok(result);
    }
    trace(call, &traced, |call| {
        let [_, context] = call.values();
        js::put_value_at(context, js::site!("result"), call.argument(0))?;
        Ok(call.argument(0))
    })
}

/// `tracePromise(run, context, self, ...values)`.
fn trace_promise(call: &Call<'_>) -> Completion {
    let traced = Traced::new(call, 1);
    if let Some(result) = traced.untold(call)? {
        return Ok(result);
    }
    trace(call, &traced, |call| {
        let [own, context] = call.values();
        let class = js::host_global_at(js::site!("Promise"))?;
        let mut promise = call.argument(0);
        if !js::instanceof_operator(&promise, &class)? {
            let resolve = js::Method::member(&class, js::site!("resolve"))?;
            promise = resolve.call(&[promise], "Promise.resolve")?;
        }
        let resolved = closure("resolve", [own, context], |call| {
            let [own, context] = call.values();
            js::put_value_at(context, js::site!("result"), call.argument(0))?;
            Tracing::of(own)?.settle(context)?;
            Ok(call.argument(0))
        });
        let rejected = closure("reject", [own, context], |call| {
            let [own, context] = call.values();
            let own = Tracing::of(own)?;
            own.fail(context, call.argument(0))?;
            own.settle(context)?;
            Err(Throw::new(call.argument(0)))
        });
        let prototype = js::get_v_at(&class, js::site!("prototype"))?;
        let then = js::get_v_at(&prototype, js::site!("then"))?;
        js::call(&then, &promise, &[resolved, rejected])
    })
}

/// `traceCallback(run, position, context, self, ...values)`.
fn trace_callback(call: &Call<'_>) -> Completion {
    let mut traced = Traced::new(call, 2);
    if let Some(result) = traced.untold(call)? {
        return Ok(result);
    }
    let position = match call.borrowed(1) {
        Value::Undefined => -1.0,
        position => js::to_integer_or_infinity(position)?,
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        clippy::cast_sign_loss,
        reason = "there are few arguments, and it's in range"
    )]
    let place = {
        let count = traced.values.len() as f64;
        let index = if position < 0.0 {
            position + count
        } else {
            position
        };
        (0.0..count).contains(&index).then_some(index as usize)
    };
    let callback = place.map_or(Value::Undefined, |index| traced.values[index].clone());
    check_function(&callback, "callback")?;
    let wrapped = closure(
        "wrappedCallback",
        [call.this, &traced.context, &callback],
        |call| {
            let [own, context, callback] = call.values();
            let channels = Tracing::of(own)?;
            if js::to_boolean(call.borrowed(0)) {
                channels.fail(context, call.argument(0))?;
            } else {
                js::put_value_at(context, js::site!("result"), call.argument(1))?;
            }
            let arguments = js::create_array_from_list(call.arguments.to_vec()).into();
            let captured = [
                &channels.async_end,
                context,
                callback,
                call.this,
                &arguments,
            ];
            let run = closure("", captured, |call| {
                let [end, context, callback, this, arguments] = call.values();
                let arguments = js::create_list_from_array_like(arguments)?;
                let result = js::call(callback, this, &arguments);
                publish_to(end, context)?;
                result
            });
            run_stores_of(&channels.async_start, context, run)
        },
    );
    if let Some(index) = place {
        traced.values[index] = wrapped;
    }
    trace(call, &traced, |call| Ok(call.argument(0)))
}

/// Calls a method of each channel that there is a handler for.
fn with_handlers(
    call: &Call<'_>,
    method: &str,
    mut with_result: impl FnMut(Value),
) -> Completion<()> {
    for event in EVENTS {
        let handler = get(call.borrowed(0), event)?;
        if !js::to_boolean(&handler) {
            continue;
        }
        let channel = get(call.this, event)?;
        if !channel.is_nullish() {
            let method = get(&channel, method)?;
            with_result(js::call(&method, &channel, &[handler])?);
        }
    }
    Ok(())
}

fn tracing_prototype() -> Completion<Object> {
    Ok(crate::exports!({
        let (_, prototype) = js::native_class("TracingChannel", 1, None, |call| {
            needs_new(call, "TracingChannel")?;
            let prototype = js::prototype_for(call, &tracing_prototype()?)?;
            new_tracing(prototype, call.borrowed(0))
        })?;
        let has_subscribers = |call: &Call<'_>| {
            let mut has = Value::Undefined;
            for event in EVENTS {
                let own = get(call.this, event)?;
                if !own.is_nullish() {
                    has = js::get_v_at(&own, js::site!("hasSubscribers"))?;
                    if js::to_boolean(&has) {
                        break;
                    }
                }
            }
            Ok(has)
        };
        prototype.define_accessor(
            "hasSubscribers",
            has_subscribers,
            None,
            Attributes::CONFIGURABLE,
        );
        prototype.define_methods(&[
            ("subscribe", 1, |call| {
                with_handlers(call, "subscribe", drop)?;
                Ok(Value::Undefined)
            }),
            ("unsubscribe", 1, |call| {
                let mut are_all_gone = true;
                with_handlers(call, "unsubscribe", |was_there| {
                    are_all_gone &= js::to_boolean(&was_there);
                })?;
                Ok(are_all_gone.into())
            }),
            ("traceSync", 1, trace_sync),
            ("tracePromise", 1, trace_promise),
            ("traceCallback", 1, trace_callback),
        ]);
        prototype
    }))
}

fn new_tracing(prototype: Object, source: &Value) -> Completion {
    let own = Object::create(Some(prototype));
    for event in EVENTS {
        own.define_value(event, channel_of(source, event)?, Attributes::NONE);
    }
    Ok(own.into())
}

/// Calls a method of the channel with the name that is the first argument, with the second.
fn call_named(call: &Call<'_>, name: &str) -> Completion {
    let channel = channel_named(call.borrowed(0))?;
    js::call(&get(&channel, name)?, &channel, &[call.argument(1)])
}

/// `node:diagnostics_channel`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        exports.define_functions(&[
            ("channel", 1, |call| channel_named(call.borrowed(0))),
            ("hasSubscribers", 1, |call| match known(call.borrowed(0))? {
                Some(own) => js::get_v_at(&own, js::site!("hasSubscribers")),
                None => Ok(false.into()),
            }),
            ("subscribe", 2, |call| call_named(call, "subscribe")),
            ("tracingChannel", 1, |call| {
                new_tracing(tracing_prototype()?, call.borrowed(0))
            }),
            ("unsubscribe", 2, |call| call_named(call, "unsubscribe")),
        ]);
        exports.define_value("Channel", &classes()?.constructor, Attributes::ALL);
        exports
    });
    Ok(exports.into())
}
