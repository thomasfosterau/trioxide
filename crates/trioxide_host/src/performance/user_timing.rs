//! Marks and measures (User Timing).

use std::cell::RefCell;

use trioxide_ecma::{self as js, Call, Completion, ErrorKind, JsString, Object, Throw, Value};

use super::{
    GETTER,
    entry::{Entry, MARK, MEASURE, More, add_detail, create},
    needs_argument, node_timing, timeline, with_classes,
};
use crate::{
    common::{illegal_constructor, name_interface, needs_new},
    errors::{check_object, check_string, invalid_type, invalid_value},
};

thread_local! {
    /// The time of the latest mark with each name.
    static TIMES: RefCell<Vec<(JsString, f64)>> = const { RefCell::new(Vec::new()) };
}

fn invalid_timestamp(time: f64) -> Throw {
    let message = format!("{} is not a valid timestamp", js::number_to_string(time));
    js::coded_error(
        ErrorKind::Type,
        "ERR_PERFORMANCE_INVALID_TIMESTAMP",
        &message,
    )
}

fn invalid_options(message: &str) -> Throw {
    let code = "ERR_PERFORMANCE_MEASURE_INVALID_OPTIONS";
    js::coded_error(ErrorKind::Type, code, message)
}

fn copy_detail(options: &Value) -> Completion {
    if options.is_nullish() {
        return Ok(Value::Null);
    }
    match js::get_v_at(options, js::site!("detail"))? {
        detail if detail.is_nullish() => Ok(Value::Null),
        detail => Ok(js::structured_clone(&detail, &[], None)?.0),
    }
}

/// The time that a mark's name, or a number, stands for.
fn time_of(mark: &Value) -> Completion<f64> {
    if let Value::Number(time) = mark {
        let time = time.get();
        return if time < 0.0 {
            Err(invalid_timestamp(time))
        } else {
            Ok(time)
        };
    }
    let name = js::to_string(mark)?;
    if let Some(time) = node_timing::milestone(&name.to_string()) {
        return Ok(time);
    }
    let time = TIMES.with_borrow(|times| {
        let found = times.iter().find(|(own, _)| *own == name);
        found.map(|(_, time)| *time)
    });
    time.ok_or_else(|| {
        let message = format!("The \"{name}\" performance mark has not been set");
        js::dom_exception("SyntaxError", &message)
    })
}

/// What a mark with a name and options is, whose time later measures can use.
fn new_mark(name: &Value, options: &Value) -> Completion<Entry> {
    let name = js::to_string(name)?;
    if node_timing::milestone(&name.to_string()).is_some() {
        return Err(invalid_value("name", &name.into(), "is invalid"));
    }
    let mut start = Value::Undefined;
    if !options.is_nullish() {
        check_object(options, "options")?;
        start = js::get_v_at(options, js::site!("startTime"))?;
    }
    let start = match &start {
        start if start.is_nullish() => js::now(),
        Value::Number(start) => start.get(),
        start => return Err(invalid_type("startTime", "of type number", start)),
    };
    if start < 0.0 {
        return Err(invalid_timestamp(start));
    }
    TIMES.with_borrow_mut(
        |times| match times.iter_mut().find(|(own, _)| *own == name) {
            Some((_, time)) => *time = start,
            None => times.push((name.clone(), start)),
        },
    );
    Ok(Entry {
        name: name.into(),
        kind: "mark".into(),
        start,
        duration: 0.0,
        more: More::Mark(copy_detail(options)?),
    })
}

fn add(kind: &str, entry: Entry) -> Completion {
    let entry = create(entry);
    timeline::enqueue(kind, &entry)?;
    timeline::buffer(kind, entry.clone());
    Ok(entry)
}

pub(super) fn mark(call: &Call<'_>) -> Completion {
    add("mark", new_mark(call.borrowed(0), call.borrowed(1))?)
}

/// When a measure starts and ends.
fn span(start_or_options: &Value, end_mark: &Value) -> Completion<(f64, f64)> {
    let has_options = start_or_options
        .as_object()
        .is_some_and(|options| !options.is_callable());
    let option = |name: &str| {
        if has_options {
            js::get_v(start_or_options, &name.into())
        } else {
            Ok(Value::Undefined)
        }
    };
    let (start, end, duration) = (option("start")?, option("end")?, option("duration")?);
    let has_times = !start.is_undefined() || !end.is_undefined();
    if has_times {
        if !end_mark.is_undefined() {
            return Err(invalid_options("endMark must not be specified"));
        }
        if !start.is_undefined() && !end.is_undefined() && !duration.is_undefined() {
            return Err(invalid_options(
                "Must not have options.start, options.end, and options.duration specified",
            ));
        }
    }
    let has_duration = has_times && !duration.is_undefined();
    let to = if !end_mark.is_undefined() {
        time_of(end_mark)?
    } else if !end.is_undefined() {
        time_of(&end)?
    } else if has_duration {
        time_of(&start)? + time_of(&duration)?
    } else {
        js::now()
    };
    let from = if matches!(start_or_options, Value::String(_)) {
        time_of(start_or_options)?
    } else if !start.is_undefined() {
        time_of(&start)?
    } else if has_duration {
        to - time_of(&duration)?
    } else {
        0.0
    };
    Ok((from, to))
}

pub(super) fn measure(call: &Call<'_>) -> Completion {
    let name = check_string(call.borrowed(0), "name")?;
    let options = call.borrowed(1);
    let (from, to) = span(options, call.borrowed(2))?;
    add(
        "measure",
        Entry {
            name: name.clone().into(),
            kind: "measure".into(),
            start: from,
            duration: to - from,
            more: More::Measure(copy_detail(options)?),
        },
    )
}

/// Forgets the time of the marks with a name, or of all.
pub(super) fn clear_times(name: Option<&JsString>) -> Completion<()> {
    let Some(name) = name else {
        TIMES.take();
        return Ok(());
    };
    if node_timing::milestone(&name.to_string()).is_some() {
        return Err(invalid_value("name", &name.clone().into(), "is invalid"));
    }
    TIMES.with_borrow_mut(|times| times.retain(|(own, _)| own != name));
    Ok(())
}

fn construct_mark(call: &Call<'_>) -> Completion {
    needs_new(call, "PerformanceMark")?;
    needs_argument(call, "name")?;
    let entry = new_mark(call.borrowed(0), call.borrowed(1))?;
    let default = with_classes(|classes| classes.mark.1.clone());
    let prototype = js::prototype_for(call, &default)?;
    Ok(js::host_object(&prototype.into(), Box::new(entry)).into())
}

pub(super) fn make_mark_class(entry: &Object) -> Completion<(Object, Object)> {
    let made = js::native_class("PerformanceMark", 1, Some(entry), construct_mark)?;
    add_detail::<MARK>(&made.1, GETTER);
    name_interface(&made.1, "PerformanceMark");
    Ok(made)
}

pub(super) fn make_measure_class(entry: &Object) -> Completion<(Object, Object)> {
    let name = "PerformanceMeasure";
    let made = js::native_class(name, 0, Some(entry), |_| Err(illegal_constructor()))?;
    add_detail::<MEASURE>(&made.1, GETTER);
    name_interface(&made.1, name);
    Ok(made)
}
