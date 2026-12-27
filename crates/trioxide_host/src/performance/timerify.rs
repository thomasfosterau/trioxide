//! `performance.timerify`.

use trioxide_ecma::{self as js, Attributes, Call, Completion, FunctionKind, Method, Value};

use super::finish;
use crate::{
    common::{closure, get, is_function},
    errors::{check_function, check_object, invalid_type},
};

/// Whether a value is a histogram that takes values.
#[cfg(feature = "histogram")]
fn is_recordable(value: &Value) -> bool {
    crate::histogram::is_recordable(value)
}

/// There are no histograms.
#[cfg(not(feature = "histogram"))]
fn is_recordable(_: &Value) -> bool {
    false
}

/// `timerify(fn, options)`: a function that does what another does, and makes an entry of how long
/// it took.
pub(super) fn timerify(call: &Call<'_>) -> Completion {
    let function = call.borrowed(0);
    let options = call.borrowed(1);
    check_function(function, "fn")?;
    let mut histogram = Value::Undefined;
    if !options.is_undefined() {
        check_object(options, "options")?;
        histogram = js::get_v_at(options, js::site!("histogram"))?;
    }
    if !histogram.is_undefined() && !is_recordable(&histogram) {
        let expected = "an instance of RecordableHistogram";
        return Err(invalid_type("options.histogram", expected, &histogram));
    }
    let name = js::to_string(&get(function, "name")?)?;
    let timed = js::function_create(
        FunctionKind::Normal,
        &"timerified".into(),
        0,
        js::captured([], [function, &histogram], []),
        run,
    );
    let shape = Attributes::ENUMERABLE;
    timed.define_value("length", get(function, "length")?, shape);
    timed.define_value("name", format!("timerified {name}"), shape);
    Ok(timed.into())
}

fn run(call: &Call<'_>) -> Completion {
    let start = js::now();
    let [function, histogram] = call.values();
    if call.new_target.is_some() {
        let made = js::evaluate_new(function, call.arguments, "fn")?;
        complete(function, histogram, start, call.arguments)?;
        return Ok(made);
    }
    let result = js::call(function, call.this, call.arguments)?;
    if !result.is_nullish() && is_function(&js::get_v_at(&result, js::site!("finally"))?) {
        let arguments = js::create_array_from_list(call.arguments.iter().cloned()).into();
        let done = closure(
            "",
            [function, histogram, &start.into(), &arguments],
            |call| {
                let [function, histogram, start, arguments] = call.values();
                let arguments = js::iterable_to_list(arguments, "args")?;
                complete(function, histogram, js::to_number(start)?, &arguments)?;
                Ok(Value::Undefined)
            },
        );
        return Method::member(&result, js::site!("finally"))?.call(&[done], "finally");
    }
    complete(function, histogram, start, call.arguments)?;
    Ok(result)
}

fn complete(function: &Value, histogram: &Value, start: f64, given: &[Value]) -> Completion<()> {
    let detail = js::create_array_from_list(given.iter().cloned()).into();
    let entry = finish(get(function, "name")?, "function".into(), start, detail)?;
    if !histogram.is_undefined() {
        let duration = js::to_number(&js::get_v_at(&entry, js::site!("duration"))?)?;
        let time = (duration * 1e6).ceil().into();
        Method::member(histogram, js::site!("record"))?.call(&[time], "histogram.record")?;
    }
    if let Value::Object(entry) = &entry {
        for (index, argument) in given.iter().enumerate() {
            let key = js::to_property_key(&Value::from(index))?;
            entry.define_value(key, argument.clone(), Attributes::ALL);
        }
    }
    Ok(())
}
