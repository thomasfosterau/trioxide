//! `performance.nodeTiming` and `performance.eventLoopUtilization`.

use trioxide_ecma::{self as js, Attributes, Call, Code, Completion, Object, Value};

use super::{GETTER, show, with_classes};
use crate::common::{get, illegal_constructor, object};

/// A time with a name.
type Milestone = (&'static str, fn() -> f64);

/// The times when something was reached, whose names marks can't have.
const MILESTONES: [Milestone; 6] = [
    ("nodeStart", || 0.0),
    ("v8Start", || 0.0),
    ("environment", || 0.0),
    ("loopStart", || js::loop_times().start.unwrap_or(-1.0)),
    ("loopExit", || js::loop_times().exit.unwrap_or(-1.0)),
    ("bootstrapComplete", || {
        with_classes(|classes| classes.bootstrap_complete)
    }),
];

pub(super) fn milestone(name: &str) -> Option<f64> {
    let found = MILESTONES.iter().find(|(own, _)| *own == name);
    found.map(|(_, time)| time())
}

#[expect(clippy::cast_precision_loss, reason = "the counts are small")]
fn metrics() -> Value {
    let times = js::loop_times();
    object([
        ("loopCount", (times.turns as f64).into()),
        ("events", (times.events as f64).into()),
        ("eventsWaiting", (times.waiting_events as f64).into()),
    ])
    .into()
}

/// What `toJSON` has of it.
const SHOWN: [&str; 11] = [
    "name",
    "entryType",
    "startTime",
    "duration",
    "nodeStart",
    "v8Start",
    "bootstrapComplete",
    "environment",
    "loopStart",
    "loopExit",
    "idleTime",
];

/// `nodeTiming`, whose class seems to extend `PerformanceEntry`.
pub(super) fn make(entry: &Object) -> Completion {
    let (_, prototype) = js::native_class("PerformanceNodeTiming", 0, None, |_| {
        Err(illegal_constructor())
    })?;
    prototype.set_prototype_of(Some(entry.clone()))?;
    prototype.define_methods(&[("toJSON", 0, |call| {
        let shown = Object::new();
        for name in SHOWN {
            shown.define_value(name, get(call.this, name)?, Attributes::ALL);
        }
        Ok(shown.into())
    })]);
    let custom = js::shared_symbol("nodejs.util.inspect.custom");
    prototype.define_symbol_method(custom, 3, |call| {
        show(call, "PerformanceNodeTiming", || {
            js::Method::member(call.this, js::site!("toJSON"))?.call(&[], "toJSON")
        })
    });

    let own = Object::create(Some(prototype));
    let fixed = Attributes {
        writable: false,
        ..Attributes::ALL
    };
    own.define_value("name", "node", fixed);
    own.define_value("entryType", "node", fixed);
    own.define_value("startTime", 0, fixed);
    let getters: [(&str, Code); 9] = [
        ("duration", |_| Ok(js::now().into())),
        ("nodeStart", |_| Ok(MILESTONES[0].1().into())),
        ("v8Start", |_| Ok(MILESTONES[1].1().into())),
        ("environment", |_| Ok(MILESTONES[2].1().into())),
        ("loopStart", |_| Ok(MILESTONES[3].1().into())),
        ("loopExit", |_| Ok(MILESTONES[4].1().into())),
        ("bootstrapComplete", |_| Ok(MILESTONES[5].1().into())),
        ("idleTime", |_| Ok(js::loop_times().idle.into())),
        ("uvMetricsInfo", |_| Ok(metrics())),
    ];
    for (name, get) in getters {
        own.define_accessor(name, get, None, GETTER);
    }
    Ok(own.into())
}

fn utilization(idle: f64, active: f64) -> Value {
    object([
        ("idle", idle.into()),
        ("active", active.into()),
        ("utilization", (active / (idle + active)).into()),
    ])
    .into()
}

/// From how long a loop was idle and active: ever, since `later`, or between `earlier` and that.
fn compare(load: Option<(f64, f64)>, later: &Value, earlier: &Value) -> Completion {
    let Some((idle, active)) = load else {
        let zero = || Value::from(0);
        let none = [
            ("idle", zero()),
            ("active", zero()),
            ("utilization", zero()),
        ];
        return Ok(object(none).into());
    };
    let read = |from: &Value| -> Completion<(f64, f64)> {
        let number = |name| js::to_number(&get(from, name)?);
        Ok((number("idle")?, number("active")?))
    };
    if js::to_boolean(earlier) {
        let (later, earlier) = (read(later)?, read(earlier)?);
        return Ok(utilization(later.0 - earlier.0, later.1 - earlier.1));
    }
    if js::to_boolean(later) {
        let later = read(later)?;
        return Ok(utilization(idle - later.0, active - later.1));
    }
    Ok(utilization(idle, active))
}

/// `utilization_of(load, later, earlier)`: how busy the event loop of a worker was, from how long
/// that was idle and active, or `undefined`.
pub fn utilization_of(call: &Call<'_>) -> Completion {
    let load = match call.borrowed(0) {
        Value::Undefined => None,
        load => match &js::iterable_to_list(load, "load")?[..] {
            [idle, active, ..] => Some((js::to_number(idle)?, js::to_number(active)?)),
            _ => None,
        },
    };
    compare(load, call.borrowed(1), call.borrowed(2))
}

/// `eventLoopUtilization(later, earlier)`: how busy the event loop was.
pub(super) fn event_loop_utilization(call: &Call<'_>) -> Completion {
    let times = js::loop_times();
    let start = times.start.filter(|start| *start > 0.0);
    let load = start.map(|start| (times.idle, js::now() - start - times.idle));
    compare(load, call.borrowed(0), call.borrowed(1))
}
