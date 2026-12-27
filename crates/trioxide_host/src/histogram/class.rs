//! The classes of histograms, and the exports of `node:perf_hooks`.

use std::{
    cell::{OnceCell, RefCell},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use trioxide_ecma::{
    self as js, Attributes, BigInt, Call, Code, Completion, ErrorKind, Method, Object, Value,
};

use super::Histogram;
use crate::{
    common::{get, illegal_constructor, invalid_this, object},
    errors::{check_integer, check_object, invalid_type, out_of_range},
    performance::show,
};

/// `Number.MAX_SAFE_INTEGER`
const MOST: f64 = 9_007_199_254_740_991.0;
/// Nanoseconds
const HOUR: i64 = 3_600_000_000_000;

/// What the object of a histogram has. Copies count together, on other threads too.
struct Own {
    shared: Arc<Mutex<Histogram>>,
    kind: Kind,
    /// The map that `percentiles` returns each time.
    percentiles: Value,
}

enum Kind {
    Plain,
    Recordable,
    /// How long the event loop takes from one turn of a timer to the next.
    Delay {
        resolution: f64,
        timer: RefCell<Option<Value>>,
    },
}

impl Own {
    fn read(&self) -> MutexGuard<'_, Histogram> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_recordable(&self) -> bool {
        matches!(self.kind, Kind::Recordable)
    }
}

struct Classes {
    plain: (Object, Object),
    recordable: (Object, Object),
    delay: (Object, Object),
    /// What Node calls the map that a histogram of the event loop has.
    safe_map: Object,
}

fn with_classes<T>(read: impl FnOnce(&Classes) -> T) -> Completion<T> {
    thread_local!(static CLASSES: OnceCell<Classes> = const { OnceCell::new() });
    CLASSES.with(|own| {
        if own.get().is_none() {
            let _ = own.set(make_classes()?);
        }
        Ok(read(own.get().expect("they were just made")))
    })
}

fn this<'c>(call: &'c Call<'_>) -> Completion<&'c Own> {
    js::host_data(call.this).ok_or_else(|| invalid_this("Histogram"))
}

fn recordable<'c>(call: &'c Call<'_>) -> Completion<&'c Own> {
    let own: Option<&Own> = js::host_data(call.this);
    let own = own.filter(|own| own.is_recordable());
    own.ok_or_else(|| invalid_this("RecordableHistogram"))
}

pub(crate) fn is_recordable(value: &Value) -> bool {
    js::host_data::<Own>(value).is_some_and(Own::is_recordable)
}

fn big(value: i64) -> Value {
    BigInt::from(value).into()
}

#[expect(clippy::cast_precision_loss, reason = "as `Number(bigint)`")]
fn number(value: i64) -> Value {
    (value as f64).into()
}

/// The value that a call asks for.
fn percentile(call: &Call<'_>) -> Completion<i64> {
    let own = this(call)?;
    let given = call.borrowed(0);
    let Value::Number(percentile) = given else {
        return Err(invalid_type("percentile", "of type number", given));
    };
    let percentile = percentile.get();
    if percentile > 0.0 && percentile <= 100.0 {
        return Ok(own.read().percentile(percentile));
    }
    Err(out_of_range("percentile", "> 0 && <= 100", given))
}

fn percentiles(call: &Call<'_>, value_of: fn(i64) -> Value) -> Completion {
    let own = this(call)?;
    let all = own.read().percentiles();
    Method::member(&own.percentiles, js::site!("clear"))?.call(&[], "clear")?;
    for (percentile, value) in all {
        Method::member(&own.percentiles, js::site!("set"))?
            .call(&[percentile.into(), value_of(value)], "set")?;
    }
    Ok(own.percentiles.clone())
}

/// The properties with these names, of which `percentiles` may be made an object.
fn shown(call: &Call<'_>, names: [&str; 7], has_map: bool) -> Completion {
    this(call)?;
    let shown = Object::new();
    for name in names {
        let mut value = get(call.this, name)?;
        if name == "percentiles" && !has_map {
            let own = Object::new();
            for (percentile, value) in this(call)?.read().percentiles() {
                let key = js::to_property_key(&Value::from(percentile))?;
                own.define_value(key, number(value), Attributes::ALL);
            }
            value = own.into();
        }
        shown.define_value(name, value, Attributes::ALL);
    }
    Ok(shown.into())
}

const GETTERS: [(&str, Code); 12] = [
    ("count", |call| Ok(number(this(call)?.read().recorded))),
    ("countBigInt", |call| Ok(big(this(call)?.read().recorded))),
    ("min", |call| Ok(number(this(call)?.read().min()))),
    ("minBigInt", |call| Ok(big(this(call)?.read().min()))),
    ("max", |call| Ok(number(this(call)?.read().max()))),
    ("maxBigInt", |call| Ok(big(this(call)?.read().max()))),
    ("mean", |call| Ok(this(call)?.read().mean().into())),
    ("exceeds", |call| Ok(number(this(call)?.read().exceeds))),
    ("exceedsBigInt", |call| Ok(big(this(call)?.read().exceeds))),
    ("stddev", |call| Ok(this(call)?.read().deviation().into())),
    ("percentiles", |call| percentiles(call, number)),
    ("percentilesBigInt", |call| percentiles(call, big)),
];

fn make_plain() -> Completion<(Object, Object)> {
    let made = js::native_class("Histogram", 0, None, |_| Err(illegal_constructor()))?;
    let prototype = &made.1;
    for (name, get) in GETTERS {
        prototype.define_accessor(name, get, None, Attributes::CONFIGURABLE);
    }
    prototype.define_methods(&[
        ("percentile", 1, |call| Ok(number(percentile(call)?))),
        ("percentileBigInt", 1, |call| Ok(big(percentile(call)?))),
        ("reset", 0, |call| {
            this(call)?.read().reset();
            Ok(Value::Undefined)
        }),
        ("toJSON", 0, |call| {
            let names = [
                "count",
                "min",
                "max",
                "mean",
                "exceeds",
                "stddev",
                "percentiles",
            ];
            shown(call, names, false)
        }),
    ]);
    let custom = js::shared_symbol("nodejs.util.inspect.custom");
    prototype.define_symbol_method(custom, 3, |call| {
        show(call, "Histogram", || {
            let names = [
                "min",
                "max",
                "mean",
                "exceeds",
                "stddev",
                "count",
                "percentiles",
            ];
            shown(call, names, true)
        })
    });
    add_clone_steps(prototype, "Histogram", |shared| create(shared, Kind::Plain));
    Ok(made)
}

fn record(call: &Call<'_>) -> Completion {
    let own = recordable(call)?;
    let value = call.borrowed(0);
    let value = if let Value::BigInt(value) = value {
        let value = value.to_i64().filter(|value| *value > 0);
        value.ok_or_else(|| {
            js::coded_error(
                ErrorKind::Range,
                "ERR_OUT_OF_RANGE",
                "value is out of range",
            )
        })?
    } else {
        integer(check_integer(value, "val", 1.0, MOST)?)
    };
    own.read().record(value);
    Ok(Value::Undefined)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "integers were checked to be in range"
)]
fn integer(value: f64) -> i64 {
    value as i64
}

fn make_recordable(plain: &Object) -> Completion<(Object, Object)> {
    let made = js::native_class("RecordableHistogram", 0, Some(plain), |_| {
        Err(illegal_constructor())
    })?;
    made.1.define_methods(&[
        ("record", 1, record),
        ("recordDelta", 0, |call| {
            recordable(call)?.read().record_delta();
            Ok(Value::Undefined)
        }),
        ("add", 1, |call| {
            let own = recordable(call)?;
            let other = call.borrowed(0);
            if !is_recordable(other) {
                let expected = "an instance of RecordableHistogram";
                return Err(invalid_type("other", expected, other));
            }
            let other = js::host_data::<Own>(other).expect("this was checked");
            // They can be the same one.
            let (values, recorded, exceeds, previous) = {
                let from = other.read();
                let values: Vec<_> = from.values().collect();
                (values, from.recorded, from.exceeds, from.previous)
            };
            own.read().add(&values, recorded, exceeds, previous);
            Ok(Value::Undefined)
        }),
    ]);
    add_clone_steps(&made.1, "RecordableHistogram", |shared| {
        create(shared, Kind::Recordable)
    });
    Ok(made)
}

/// Has copies of the objects of a class count with them.
fn add_clone_steps(
    prototype: &Object,
    name: &str,
    create: fn(Arc<Mutex<Histogram>>) -> Completion,
) {
    let copy = move |object: &Value| {
        let own: Option<&Own> = js::host_data(object);
        own.map(|own| own.shared.clone())
    };
    let steps = object([
        ("name", name.into()),
        (
            "clone",
            js::native_closure("clone", move |call| {
                copy(call.borrowed(0)).map_or(Ok(Value::Undefined), create)
            }),
        ),
        // A function that another thread can call makes the object there.
        (
            "send",
            js::native_closure("send", move |call| {
                let shared = copy(call.borrowed(0));
                Ok(js::shared_closure(move |_| {
                    shared.clone().map_or(Ok(Value::Undefined), create)
                }))
            }),
        ),
        (
            "receive",
            js::native_method("receive", 1, |call| {
                js::call(call.borrowed(0), &Value::Undefined, &[])
            }),
        ),
    ]);
    js::set_clone_steps(prototype, steps.into());
}

fn delay<'c>(call: &'c Call<'_>) -> Completion<(&'c Own, f64, &'c RefCell<Option<Value>>)> {
    let own: Option<&Own> = js::host_data(call.this);
    match own.map(|own| (own, &own.kind)) {
        Some((own, Kind::Delay { resolution, timer })) => Ok((own, *resolution, timer)),
        _ => Err(invalid_this("ELDHistogram")),
    }
}

fn make_delay(plain: &Object) -> Completion<(Object, Object)> {
    let made = js::native_class("ELDHistogram", 0, Some(plain), |_| {
        Err(illegal_constructor())
    })?;
    made.1.define_methods(&[
        ("enable", 0, |call| {
            let (own, resolution, timer) = delay(call)?;
            if timer.borrow().is_some() {
                return Ok(false.into());
            }
            let shared = own.shared.clone();
            let record = js::native_closure("", move |_| {
                let mut histogram = shared.lock().unwrap_or_else(PoisonError::into_inner);
                histogram.record_delta();
                Ok(Value::Undefined)
            });
            let set = js::host_global_at(js::site!("setInterval"))?;
            let made = js::call(&set, &Value::Undefined, &[record, resolution.into()])?;
            let made = Method::member(&made, js::site!("unref"))?.call(&[], "unref")?;
            *timer.borrow_mut() = Some(made);
            Ok(true.into())
        }),
        ("disable", 0, |call| {
            let Some(timer) = delay(call)?.2.take() else {
                return Ok(false.into());
            };
            let clear = js::host_global_at(js::site!("clearInterval"))?;
            js::call(&clear, &Value::Undefined, &[timer])?;
            Ok(true.into())
        }),
    ]);
    Ok(made)
}

fn make_classes() -> Completion<Classes> {
    let plain = make_plain()?;
    let map = js::host_global_at(js::site!("Map"))?;
    let safe_map = js::native_class(
        "SafeMap",
        0,
        map.as_object(),
        |_| Err(illegal_constructor()),
    )?;
    Ok(Classes {
        recordable: make_recordable(&plain.0)?,
        delay: make_delay(&plain.0)?,
        plain,
        safe_map: safe_map.1,
    })
}

fn create(shared: Arc<Mutex<Histogram>>, kind: Kind) -> Completion {
    let percentiles = js::evaluate_new(&js::host_global_at(js::site!("Map"))?, &[], "Map")?;
    let (constructor, prototype, map) = with_classes(|classes| {
        let (class, map) = match kind {
            Kind::Plain => (&classes.plain, None),
            Kind::Recordable => (&classes.recordable, None),
            Kind::Delay { .. } => (&classes.delay, Some(classes.safe_map.clone())),
        };
        (class.0.clone(), Value::from(&class.1), map)
    })?;
    if let (Some(map), Value::Object(own)) = (map, &percentiles) {
        own.set_prototype_of(Some(map))?;
    }
    let is_recordable = matches!(kind, Kind::Recordable);
    let own = Own {
        shared,
        kind,
        percentiles,
    };
    let made = js::host_object(&prototype, Box::new(own));
    if is_recordable {
        made.define_value("constructor", constructor, Attributes::ALL);
    }
    Ok(made.into())
}

fn new_histogram(lowest: i64, highest: i64, figures: u32) -> Arc<Mutex<Histogram>> {
    Arc::new(Mutex::new(Histogram::new(lowest, highest, figures)))
}

/// An option, or an object without any.
fn option(options: &Value, name: &str, otherwise: f64) -> Completion {
    if options.is_undefined() {
        return Ok(otherwise.into());
    }
    Ok(match js::get_v(options, &name.into())? {
        Value::Undefined => otherwise.into(),
        value => value,
    })
}

/// `createHistogram(options)`
fn create_histogram(call: &Call<'_>) -> Completion {
    let options = call.borrowed(0);
    if !options.is_undefined() {
        check_object(options, "options")?;
    }
    let lowest = option(options, "lowest", 1.0)?;
    let highest = option(options, "highest", MOST)?;
    let figures = option(options, "figures", 3.0)?;
    let lowest = match &lowest {
        Value::BigInt(lowest) => lowest.to_i64().unwrap_or(i64::MAX),
        lowest => integer(check_integer(lowest, "options.lowest", 1.0, MOST)?),
    };
    #[expect(
        clippy::cast_precision_loss,
        reason = "it's a safe integer, or too large anyway"
    )]
    let least = 2.0 * lowest as f64;
    let highest = match &highest {
        Value::BigInt(own) => {
            let own = own.to_i64().unwrap_or(i64::MAX);
            if own < lowest.saturating_mul(2) {
                let shown = js::inspect(&highest);
                let message =
                    format!("The property 'options.highest' is invalid. Received {shown}");
                return Err(js::coded_error(
                    ErrorKind::Range,
                    "ERR_INVALID_ARG_VALUE",
                    &message,
                ));
            }
            own
        }
        highest => integer(check_integer(highest, "options.highest", least, MOST)?),
    };
    check_integer(&figures, "options.figures", 1.0, 5.0)?;
    let figures = js::to_uint32(&figures)?;
    create(new_histogram(lowest, highest, figures), Kind::Recordable)
}

/// `monitorEventLoopDelay(options)`
fn monitor_event_loop_delay(call: &Call<'_>) -> Completion {
    let options = call.borrowed(0);
    if !options.is_undefined() {
        check_object(options, "options")?;
    }
    let resolution = option(options, "resolution", 10.0)?;
    let kind = Kind::Delay {
        resolution: check_integer(&resolution, "options.resolution", 1.0, MOST)?,
        timer: RefCell::default(),
    };
    create(new_histogram(1, HOUR, 3), kind)
}

/// The part of `node:perf_hooks` that `node:worker_threads` needs, for the histograms it is sent.
pub fn exports(_: &Call<'_>) -> Completion {
    with_classes(|_| ())?;
    Ok(crate::exports!(Object::new()).into())
}

const CONSTANTS: [(&str, u32); 11] = [
    ("NODE_PERFORMANCE_GC_MAJOR", 4),
    ("NODE_PERFORMANCE_GC_MINOR", 1),
    ("NODE_PERFORMANCE_GC_INCREMENTAL", 8),
    ("NODE_PERFORMANCE_GC_WEAKCB", 16),
    ("NODE_PERFORMANCE_GC_FLAGS_NO", 0),
    ("NODE_PERFORMANCE_GC_FLAGS_CONSTRUCT_RETAINED", 2),
    ("NODE_PERFORMANCE_GC_FLAGS_FORCED", 4),
    (
        "NODE_PERFORMANCE_GC_FLAGS_SYNCHRONOUS_PHANTOM_PROCESSING",
        8,
    ),
    ("NODE_PERFORMANCE_GC_FLAGS_ALL_AVAILABLE_GARBAGE", 16),
    ("NODE_PERFORMANCE_GC_FLAGS_ALL_EXTERNAL_MEMORY", 32),
    ("NODE_PERFORMANCE_GC_FLAGS_SCHEDULE_IDLE", 64),
];

/// The exports of `node:perf_hooks`.
pub fn perf_hooks(call: &Call<'_>) -> Completion {
    let shared = crate::performance::exports(call)?;
    let made = crate::exports!({
        let exports = Object::new();
        for name in [
            "Performance",
            "PerformanceEntry",
            "PerformanceMark",
            "PerformanceMeasure",
            "PerformanceObserver",
            "PerformanceObserverEntryList",
            "PerformanceResourceTiming",
        ] {
            exports.define_value(name, get(&shared, name)?, Attributes::ALL);
        }
        exports.define_functions(&[
            ("monitorEventLoopDelay", 0, monitor_event_loop_delay),
            ("createHistogram", 0, create_histogram),
        ]);
        exports.define_value("performance", get(&shared, "performance")?, Attributes::ALL);
        let constants = Object::new();
        for (name, value) in CONSTANTS {
            constants.define_value(name, value, Attributes::ENUMERABLE);
        }
        exports.define_value("constants", constants, Attributes::ENUMERABLE);
        exports
    });
    Ok(made.into())
}
