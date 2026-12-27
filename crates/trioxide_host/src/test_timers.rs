//! `mock.timers` of `node:test`: timers and dates of a time that only passes when a test says so.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use trioxide_ecma::{
    self as js, Abrupt, Attributes, Call, Code, Completion, Deferred, ErrorKind, FunctionKind,
    Object, Property, PropertyDescriptor, Throw, Value,
};

use crate::{
    access::{call, get, is},
    common::{illegal_constructor, is_object, process},
    errors::{abort_error, check_array, check_number, check_string, invalid_type, invalid_value},
    events, optional, timers,
};

const APIS: [&str; 5] = [
    "setTimeout",
    "setInterval",
    "setImmediate",
    "Date",
    "scheduler.wait",
];
const TIMEOUT_MAX: f64 = 2_147_483_647.0;

#[cold]
fn invalid_state(message: &str) -> Throw {
    let message = format!("Invalid state: {message}");
    js::coded_error(ErrorKind::Error, "ERR_INVALID_STATE", &message)
}

/// A timer of the mocked time.
struct Timer {
    id: u32,
    callback: Value,
    run_at: Cell<f64>,
    interval: Cell<Option<f64>>,
    arguments: Vec<Value>,
}

impl Timer {
    fn is_before(&self, other: &Self) -> bool {
        let order = self.run_at.get().partial_cmp(&other.run_at.get());
        order.is_some_and(|order| order.then(self.id.cmp(&other.id)).is_lt())
    }

    fn set_interval(&self, object: &Value, interval: Option<f64>) {
        self.interval.set(interval);
        if let Value::Object(object) = object {
            let interval = interval.map_or(Value::Undefined, Into::into);
            object.define_value("interval", interval, Attributes::ALL);
        }
    }
}

/// A heap of timers and their objects, whose order Node shows: `runAll` goes by its last element.
#[derive(Default)]
struct Queue(Vec<(Rc<Timer>, Value)>);

impl Queue {
    fn insert(&mut self, timer: Rc<Timer>, object: Value) {
        self.0.push((timer, object));
        self.rise(self.0.len() - 1);
    }

    fn remove(&mut self, timer: &Rc<Timer>) -> bool {
        let Some(index) = self.0.iter().position(|(own, _)| Rc::ptr_eq(own, timer)) else {
            return false;
        };
        self.0.swap_remove(index);
        if index < self.0.len() {
            if index > 0 && self.0[index].0.is_before(&self.0[(index - 1) / 2].0) {
                self.rise(index);
            } else {
                self.sink(index);
            }
        }
        true
    }

    fn rise(&mut self, mut index: usize) {
        while index > 0 {
            let parent = (index - 1) / 2;
            if !self.0[index].0.is_before(&self.0[parent].0) {
                break;
            }
            self.0.swap(index, parent);
            index = parent;
        }
    }

    fn sink(&mut self, mut index: usize) {
        loop {
            let mut child = 2 * index + 1;
            if child >= self.0.len() {
                break;
            }
            if child + 1 < self.0.len() && self.0[child + 1].0.is_before(&self.0[child].0) {
                child += 1;
            }
            if !self.0[child].0.is_before(&self.0[index].0) {
                break;
            }
            self.0.swap(index, child);
            index = child;
        }
    }
}

/// Something that was replaced: the object, the name and the property that it had.
struct Replaced {
    object: Object,
    name: &'static str,
    property: Option<Property>,
}

#[derive(Default)]
struct Timers {
    now: Cell<f64>,
    is_enabled: Cell<bool>,
    last_id: Cell<u32>,
    queue: RefCell<Queue>,
    replaced: RefCell<Vec<Replaced>>,
}

/// Rejects when the signal of the options of a timer aborts it.
fn on_abort(options: &Value, listener: impl Fn(Value) + 'static) -> Completion<Option<Value>> {
    if options.is_nullish() {
        return Ok(None);
    }
    let signal = get!(options, "signal");
    let is_signal = match &signal {
        Value::Undefined => return Ok(None),
        Value::Object(object) if is_object(&signal) => object.has_property(&js::key!("aborted"))?,
        _ => false,
    };
    if !is_signal {
        let expected = "an instance of AbortSignal";
        return Err(invalid_type("options.signal", expected, &signal));
    }
    if is!(&signal, "aborted") {
        return Err(Throw::new(abort_error(Some(&get!(&signal, "reason")))?));
    }
    let own = signal.clone();
    let listener = js::native_closure("", move |_| {
        listener(abort_error(Some(&get!(&own, "reason")))?);
        Ok(Value::Undefined)
    });
    events::on_abort(&signal, listener).map(Some)
}

fn stop_listening(listener: Option<Value>) -> Completion<()> {
    if let Some(listener) = listener {
        events::dispose(&listener)?;
    }
    Ok(())
}

impl Timers {
    fn create(
        &self,
        is_interval: bool,
        callback: Value,
        delay: &Value,
        arguments: Vec<Value>,
    ) -> Completion {
        let mut delay = js::to_number(delay)?;
        if delay > TIMEOUT_MAX {
            delay = 1.0;
        }
        self.last_id.set(self.last_id.get() + 1);
        let timer = Rc::new(Timer {
            id: self.last_id.get(),
            callback,
            run_at: Cell::new(self.now.get() + delay),
            interval: Cell::new(is_interval.then_some(delay)),
            arguments,
        });
        let class = crate::exports!(timeout_class()?);
        let object = js::host_object(&class.into(), Box::new(timer.clone()));
        let interval = timer.interval.get().map_or(Value::Undefined, Into::into);
        let arguments = timer.arguments.iter().cloned();
        for (name, value) in [
            ("id", timer.id.into()),
            ("callback", timer.callback.clone()),
            ("runAt", timer.run_at.get().into()),
            ("interval", interval),
            ("args", js::create_array_from_list(arguments).into()),
        ] {
            object.define_value(name, value, Attributes::ALL);
        }
        let object: Value = object.into();
        self.queue.borrow_mut().insert(timer, object.clone());
        Ok(object)
    }

    fn clear(&self, object: &Value) {
        if let Some(timer) = js::host_data::<Rc<Timer>>(object)
            && self.queue.borrow_mut().remove(timer)
        {
            timer.set_interval(object, None);
        }
    }

    /// What `node:timers/promises` has to wait.
    fn wait(self: &Rc<Self>, delay: Value, value: Value, options: Value) -> Completion {
        let timers = self.clone();
        js::async_function_start(|own| async move {
            let done = Deferred::new();
            let aborted = done.clone();
            let listener = on_abort(&options, move |error| aborted.reject(error))?;
            let ended = done.clone();
            let end = js::native_closure("", move |_| {
                ended.resolve(Value::Undefined);
                Ok(Value::Undefined)
            });
            let timer = timers.create(false, end, &delay, Vec::new())?;
            let outcome = own.await_value(done.promise()).await;
            stop_listening(listener)?;
            timers.clear(&timer);
            outcome?;
            Ok(value)
        })
    }

    /// What `node:timers/promises` has for intervals.
    fn repeat(self: &Rc<Self>, delay: Value, value: Value, options: Value) -> Completion {
        let timers = self.clone();
        js::async_generator(|own| async move {
            let class: Value = events::class()?.into();
            let emitter = js::evaluate_new(&class, &[], "EventEmitter")?;
            let failing = emitter.clone();
            let listener = on_abort(&options, move |error| {
                // Nothing listens any more if this fails.
                let emit = js::get_v_at(&failing, js::site!("emit"));
                let _ = emit.and_then(|emit| js::call(&emit, &failing, &["error".into(), error]));
            })?;
            let events = call!(&class, "on", emitter.clone(), "data");
            let ticking = emitter.clone();
            let tick = js::native_closure("", move |_| Ok(call!(&ticking, "emit", "data")));
            let timer = timers.create(true, tick, &delay, Vec::new())?;
            let outcome: js::StatementCompletion = async {
                let mut events = js::get_async_iterator(&events, "events")?;
                loop {
                    let next = own.await_value(events.start_next()?).await?;
                    if events.complete_next(&next)?.is_none() {
                        return Ok(());
                    }
                    if let Err(abrupt) = own.async_yield_value(value.clone()).await {
                        return events.close_after_async(&own, Err(abrupt)).await;
                    }
                }
            }
            .await;
            stop_listening(listener)?;
            timers.clear(&timer);
            match outcome {
                Ok(()) => Ok(Value::Undefined),
                Err(Abrupt::Return(value)) => Ok(value),
                Err(abrupt) => Err(abrupt),
            }
        })
    }

    /// `Date`, with the time of the mock where it takes none.
    fn create_date(self: &Rc<Self>) -> Completion {
        let original = js::host_global_at(js::site!("Date"))?;
        if is!(&original, "isMock") {
            return Err(invalid_state("Date is already being mocked!"));
        }
        let time: Value = {
            let timers = self.clone();
            js::native_closure("now", move |_| Ok(timers.now.get().into()))
        };
        let code: Code = |call| {
            let [original, time] = call.values();
            let now = || Ok(vec![js::call(time, &Value::Undefined, &[])?]);
            if call.new_target.is_none() {
                let date = js::evaluate_new(original, &now()?, "Date")?;
                let prototype = get!(original, "prototype");
                return js::call(&get!(&prototype, "toString"), &date, &[]);
            }
            if call.arguments.is_empty() {
                return js::evaluate_new(original, &now()?, "Date");
            }
            js::evaluate_new(original, call.arguments, "Date")
        };
        let captures = js::captured([], [&original, &time], []);
        let name = js::key!("MockDate");
        let mock = js::function_create(FunctionKind::Normal, &name, 7, captures, code);
        if let Value::Object(original) = &original {
            for key in original.own_property_keys()? {
                let Some(property) = original.get_own_property(&key)? else {
                    continue;
                };
                if key == js::key!("prototype") {
                    let prototype = js::get_v(&original.into(), &key)?;
                    js::put_value(&(&mock).into(), &key, prototype)?;
                } else {
                    js::define_property_or_throw(&mock, &key, property.into())?;
                }
            }
        }
        let shown = original.clone();
        let to_string = js::native_closure("toString", move |_| {
            crate::common::call_built_in("Function", "toString", &shown)
        });
        let object: Value = (&mock).into();
        js::put_value_at(&object, js::site!("now"), time)?;
        js::put_value_at(&object, js::site!("toString"), to_string)?;
        let is_mock = PropertyDescriptor {
            enumerable: Some(true),
            ..PropertyDescriptor::value(true.into())
        };
        js::define_property_or_throw(&mock, &js::key!("isMock"), is_mock)?;
        Ok(object)
    }

    fn replace(&self, object: &Object, name: &'static str, value: Value) -> Completion<()> {
        let property = object.get_own_property(&name.into())?;
        self.replaced.borrow_mut().push(Replaced {
            object: object.clone(),
            name,
            property,
        });
        js::put_value(&object.into(), &name.into(), value)?;
        Ok(())
    }

    /// A function that starts a timer. The arguments of the callback start at `first`.
    fn starter(self: &Rc<Self>, is_interval: bool, first: usize) -> Value {
        let timers = self.clone();
        js::native_closure("", move |call| {
            let delay = if first == 1 {
                (-1).into()
            } else {
                call.argument(1)
            };
            let arguments = call.arguments.get(first..).unwrap_or_default().to_vec();
            timers.create(is_interval, call.argument(0), &delay, arguments)
        })
    }

    fn replace_api(self: &Rc<Self>, api: &str) -> Completion<()> {
        let own = self.clone();
        let Value::Object(global) = js::host_global() else {
            return Ok(());
        };
        let promised = timers::promises_object();
        let (names, start, promise): ([&'static str; 2], _, _) = match api {
            "Date" => return self.replace(&global, "Date", self.create_date()?),
            "scheduler.wait" => {
                let wait = js::native_closure("", move |call| {
                    own.wait(call.argument(0), Value::Undefined, call.argument(1))
                });
                let scheduler = get!(&(&promised).into(), "scheduler");
                return match &scheduler {
                    Value::Object(scheduler) => self.replace(scheduler, "wait", wait),
                    _ => Ok(()),
                };
            }
            "setTimeout" => (
                ["setTimeout", "clearTimeout"],
                self.starter(false, 2),
                js::native_closure("Timeout", move |call| {
                    own.wait(call.argument(0), call.argument(1), call.argument(2))
                }),
            ),
            "setInterval" => (
                ["setInterval", "clearInterval"],
                self.starter(true, 2),
                js::native_closure("Interval", move |call| {
                    own.repeat(call.argument(0), call.argument(1), call.argument(2))
                }),
            ),
            _ => (
                ["setImmediate", "clearImmediate"],
                self.starter(false, 1),
                js::native_closure("Immediate", move |call| {
                    own.wait((-1).into(), call.argument(0), call.argument(1))
                }),
            ),
        };
        let own = self.clone();
        let clear = js::native_closure("", move |call| {
            own.clear(call.borrowed(0));
            Ok(Value::Undefined)
        });
        for object in [&global, &timers::exports_object()?] {
            self.replace(object, names[0], start.clone())?;
            self.replace(object, names[1], clear.clone())?;
        }
        self.replace(&promised, names[0], promise)
    }

    fn check_enabled(&self) -> Completion<()> {
        if self.is_enabled.get() {
            return Ok(());
        }
        let message = "You should enable MockTimers first by calling the .enable function";
        Err(invalid_state(message))
    }

    fn enable(self: &Rc<Self>, options: &Value) -> Completion<()> {
        if self.is_enabled.get() {
            return Err(invalid_state("MockTimers is already enabled!"));
        }
        let [mut now, mut apis] = [const { Value::Undefined }; 2];
        if !options.is_nullish() {
            now = get!(options, "now");
            apis = get!(options, "apis");
        }
        if matches!(&now, Value::Number(now) if now.get().is_nan()) {
            let reason = "epoch must be a positive integer received NaN";
            return Err(invalid_value("now", &now, reason));
        }
        let mut names = APIS.map(str::to_owned).to_vec();
        if js::to_boolean(&apis) {
            check_array(&apis, "options.apis")?;
            names.clear();
            let given = js::create_list_from_array_like(&apis)?;
            for (index, api) in given.iter().enumerate() {
                let name = check_string(api, &format!("options.apis[{index}]"))?;
                names.push(name.to_string());
            }
            for (name, api) in names.iter().zip(&given) {
                if !APIS.contains(&name.as_str()) {
                    let reason = format!("option {name} is not supported");
                    return Err(invalid_value("options.apis", api, &reason));
                }
            }
        }
        if !js::to_boolean(&now) {
            now = 0.into();
        }
        if crate::common::is_instance(&now, "Date")? {
            now = call!(&now, "getTime");
        } else {
            check_number(&now, "initialTime", f64::NEG_INFINITY, f64::INFINITY)?;
            check_time(&now)?;
        }
        self.now.set(js::to_number(&now)?);
        for name in &names {
            self.replace_api(name)?;
        }
        self.is_enabled.set(true);
        Ok(())
    }

    fn tick(&self, time: &Value) -> Completion<()> {
        self.check_enabled()?;
        let time = check_time(time)?;
        self.now.set(self.now.get() + time);
        loop {
            let first = self.queue.borrow().0.first().cloned();
            let Some((timer, object)) = first else { break };
            if timer
                .run_at
                .get()
                .partial_cmp(&self.now.get())
                .is_none_or(std::cmp::Ordering::is_gt)
            {
                break;
            }
            js::call(&timer.callback, &Value::Undefined, &timer.arguments)?;
            // The callback may have cleared it, or added one that comes before.
            let mut queue = self.queue.borrow_mut();
            let is_first = queue.0.first().is_some_and(|(own, _)| own.id == timer.id);
            if is_first {
                queue.remove(&timer);
            }
            if let Some(interval) = timer.interval.get() {
                timer.run_at.set(timer.run_at.get() + interval);
                if let Value::Object(object) = &object {
                    object.define_value("runAt", timer.run_at.get(), Attributes::ALL);
                }
                queue.insert(timer, object);
            }
        }
        Ok(())
    }

    fn reset(&self) -> Completion<()> {
        if !self.is_enabled.get() {
            return Ok(());
        }
        for Replaced {
            object,
            name,
            property,
        } in self.replaced.take()
        {
            let Some(property) = property else {
                return Err(js::type_error(
                    "Property description must be an object: undefined",
                ));
            };
            js::define_property_or_throw(&object, &name.into(), property.into())?;
        }
        self.is_enabled.set(false);
        self.now.set(0.0);
        self.queue.take();
        Ok(())
    }
}

fn check_time(time: &Value) -> Completion<f64> {
    let number = js::to_number(time)?;
    if number < 0.0 {
        let shown = js::to_string(time)?.to_string();
        // Node has these two the wrong way round.
        return Err(invalid_value("time", &"positive integer".into(), &shown));
    }
    Ok(number)
}

#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn itself(call: &Call<'_>) -> Completion {
    Ok(call.this.clone())
}

fn timeout_class() -> Completion<Object> {
    let (_, prototype) = js::native_class("Timeout", 1, None, |_| Err(illegal_constructor()))?;
    prototype.define_methods(&[
        ("hasRef", 0, |_| Ok(true.into())),
        ("ref", 0, itself),
        ("unref", 0, itself),
        ("refresh", 0, itself),
    ]);
    Ok(prototype)
}

fn timers<'c>(call: &'c Call<'_>) -> Completion<&'c Rc<Timers>> {
    js::host_data(call.this).ok_or_else(|| js::type_error("Value of \"this\" must be MockTimers"))
}

/// An argument, or a number if there is none.
fn or(value: &Value, other: i32) -> Value {
    if value.is_undefined() {
        other.into()
    } else {
        value.clone()
    }
}

fn reset(call: &Call<'_>) -> Completion {
    timers(call)?.reset()?;
    Ok(Value::Undefined)
}

fn timers_class() -> Completion<Object> {
    let (_, prototype) = js::native_class("MockTimers", 0, None, |_| Err(illegal_constructor()))?;
    prototype.define_methods(&[
        ("enable", 0, |call| {
            timers(call)?.enable(call.borrowed(0))?;
            Ok(Value::Undefined)
        }),
        ("tick", 0, |call| {
            timers(call)?.tick(&or(call.borrowed(0), 1))?;
            Ok(Value::Undefined)
        }),
        ("setTime", 0, |call| {
            let timers = timers(call)?;
            let time = or(call.borrowed(0), 0);
            check_number(&time, "time", f64::NEG_INFINITY, f64::INFINITY)?;
            let time = check_time(&time)?;
            timers.check_enabled()?;
            timers.now.set(time);
            Ok(Value::Undefined)
        }),
        ("runAll", 0, |call| {
            let timers = timers(call)?;
            timers.check_enabled()?;
            let last = timers
                .queue
                .borrow()
                .0
                .last()
                .map(|(timer, _)| timer.run_at.get());
            if let Some(last) = last {
                timers.tick(&(last - timers.now.get()).into())?;
            }
            Ok(Value::Undefined)
        }),
        ("reset", 0, reset),
    ]);
    prototype.define_symbol_method(js::Symbol::dispose(), 0, reset);
    Ok(prototype)
}

/// Makes the `timers` of a `MockTracker`.
fn create(_: &Call<'_>) -> Completion {
    let class = crate::exports!(timers_class()?);
    let process = process()?;
    let message = "The MockTimers API is an experimental feature and might change at any time";
    call!(&process, "emitWarning", message, "ExperimentalWarning");
    Ok(js::host_object(&class.into(), Box::new(Rc::new(Timers::default()))).into())
}

/// `internal/test/timers`.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        let create = js::native_method("create", 0, create);
        optional::provide_part("test/timers".into(), create);
        Object::new()
    });
    Ok(made.into())
}
