//! `performance` and the classes around it (High Resolution Time, Performance Timeline), with what
//! Node adds to them.

mod entry;
mod node_timing;
mod resource;
mod timeline;
mod timerify;
mod user_timing;

use std::cell::OnceCell;

use trioxide_ecma::{
    self as js, Attributes, Call, Code, Completion, ErrorKind, Method, Object, Throw, Value,
    clock::{SystemTime, UNIX_EPOCH},
};

use crate::{
    common::{get, illegal_constructor, invalid_this, object, show_as},
    optional::provide_part,
};

pub use node_timing::utilization_of;
pub(crate) use timeline::finish;

const FULL: &str = "resourcetimingbufferfull";

/// The enumerable members of an interface of the web.
const GETTER: Attributes = Attributes {
    writable: false,
    ..Attributes::ALL
};

struct Classes {
    performance: (Object, Object),
    entry: (Object, Object),
    node_entry: (Object, Object),
    mark: (Object, Object),
    measure: (Object, Object),
    observer: (Object, Object),
    list: (Object, Object),
    resource: (Object, Object),
    /// `performance` itself, the only object of its class.
    own: Value,
    time_origin: f64,
    /// Modules like this one are evaluated before the program's.
    bootstrap_complete: f64,
}

thread_local! {
    static CLASSES: OnceCell<Classes> = const { OnceCell::new() };
}

fn with_classes<T>(read: impl FnOnce(&Classes) -> T) -> T {
    CLASSES.with(|own| read(own.get().expect("the module makes the classes first")))
}

/// When the program started, in milliseconds since 1970. As Node's it has microseconds.
fn time_origin() -> f64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let time = since.map_or(0.0, |since| since.as_secs_f64() * 1000.0);
    ((time - js::now()) * 1000.0).round() / 1000.0
}

#[cold]
fn missing_arguments(names: &[&str]) -> Throw {
    let listed: Vec<_> = names.iter().map(|name| format!("\"{name}\"")).collect();
    let noun = if names.len() == 1 {
        "argument"
    } else {
        "arguments"
    };
    let message = format!("The {} {noun} must be specified", listed.join(" and "));
    js::coded_error(ErrorKind::Type, "ERR_MISSING_ARGS", &message)
}

/// Throws if a call has no arguments, of which the first has this name.
fn needs_argument(call: &Call<'_>, name: &str) -> Completion<()> {
    if call.arguments.is_empty() {
        return Err(missing_arguments(&[name]));
    }
    Ok(())
}

/// Shows an object as something else, unless it's too deep in others.
pub(crate) fn show(
    call: &Call<'_>,
    name: &str,
    content: impl FnOnce() -> Completion,
) -> Completion {
    if js::to_number(call.borrowed(0))? < 0.0 {
        let name = js::to_string(&get(&get(call.this, "constructor")?, "name")?)?;
        return Ok(format!("[{name}]").into());
    }
    match content()? {
        Value::Object(content) => show_as(name, &content, call),
        content => Ok(content),
    }
}

/// A text that may be left out.
fn optional_text(value: &Value) -> Completion<Option<js::JsString>> {
    if value.is_undefined() {
        return Ok(None);
    }
    js::to_string(value).map(Some)
}

fn check(call: &Call<'_>) -> Completion<()> {
    let is_own = match call.this {
        Value::Object(this) => {
            with_classes(|classes| matches!(&classes.own, Value::Object(own) if own == this))
        }
        _ => false,
    };
    if is_own {
        return Ok(());
    }
    Err(invalid_this("Performance"))
}

const FUNCTIONS: &[(&str, u32, Code)] = &[
    ("clearMarks", 0, |call| {
        check(call)?;
        let name = optional_text(call.borrowed(0))?;
        user_timing::clear_times(name.as_ref())?;
        timeline::clear("mark", name.as_ref());
        Ok(Value::Undefined)
    }),
    ("clearMeasures", 0, |call| {
        check(call)?;
        timeline::clear("measure", optional_text(call.borrowed(0))?.as_ref());
        Ok(Value::Undefined)
    }),
    ("clearResourceTimings", 0, |call| {
        check(call)?;
        timeline::clear("resource", optional_text(call.borrowed(0))?.as_ref());
        Ok(Value::Undefined)
    }),
    ("getEntries", 0, |call| {
        check(call)?;
        Ok(js::create_array_from_list(timeline::buffered(None, None)).into())
    }),
    ("getEntriesByName", 1, |call| {
        check(call)?;
        needs_argument(call, "name")?;
        let name = js::to_string(call.borrowed(0))?;
        let kind = optional_text(call.borrowed(1))?;
        let found = timeline::buffered(Some(&name), kind.as_ref());
        Ok(js::create_array_from_list(found).into())
    }),
    ("getEntriesByType", 1, |call| {
        check(call)?;
        needs_argument(call, "type")?;
        let kind = js::to_string(call.borrowed(0))?;
        Ok(js::create_array_from_list(timeline::buffered(None, Some(&kind))).into())
    }),
    ("mark", 1, |call| {
        check(call)?;
        needs_argument(call, "name")?;
        user_timing::mark(call)
    }),
    ("measure", 1, |call| {
        check(call)?;
        needs_argument(call, "name")?;
        user_timing::measure(call)
    }),
    ("now", 0, |call| {
        check(call)?;
        Ok(js::now().into())
    }),
    ("setResourceTimingBufferSize", 1, |call| {
        check(call)?;
        needs_argument(call, "maxSize")?;
        resource::set_buffer_size(js::to_uint32(call.borrowed(0))? as usize);
        Ok(Value::Undefined)
    }),
    ("toJSON", 0, |call| {
        check(call)?;
        let find = js::site!("eventLoopUtilization");
        let utilization = Method::member(call.this, find)?.call(&[], "eventLoopUtilization")?;
        Ok(object([
            ("nodeTiming", get(call.this, "nodeTiming")?),
            ("timeOrigin", get(call.this, "timeOrigin")?),
            ("eventLoopUtilization", utilization),
        ])
        .into())
    }),
];

fn make_performance() -> Completion<(Object, Object)> {
    let target = js::host_global_at(js::site!("EventTarget"))?;
    let made = js::native_class("Performance", 0, target.as_object(), |_| {
        Err(illegal_constructor())
    })?;
    let prototype = &made.1;
    prototype.define_functions(FUNCTIONS);
    let time_origin: Code = |call| {
        check(call)?;
        Ok(with_classes(|classes| classes.time_origin).into())
    };
    prototype.define_accessor("timeOrigin", time_origin, None, GETTER);
    // The functions of handlers take what has them as an argument.
    let handler: Code = |call| {
        let read = js::native_method("", 2, js::events::event_handler);
        js::call(&read, &Value::Undefined, &[call.this.clone(), FULL.into()])
    };
    let set_handler: Code = |call| {
        let set = js::native_method("", 3, js::events::set_event_handler);
        let arguments = [call.this.clone(), FULL.into(), call.argument(0)];
        js::call(&set, &Value::Undefined, &arguments)
    };
    prototype.define_accessor(
        "onresourcetimingbufferfull",
        handler,
        Some(set_handler),
        GETTER,
    );
    prototype.define_symbol_method(js::shared_symbol("nodejs.util.inspect.custom"), 3, |call| {
        show(call, "Performance", || {
            Ok(object([
                ("nodeTiming", get(call.this, "nodeTiming")?),
                ("timeOrigin", get(call.this, "timeOrigin")?),
            ])
            .into())
        })
    });
    prototype.define_methods(&[
        (
            "eventLoopUtilization",
            2,
            node_timing::event_loop_utilization,
        ),
        ("markResourceTiming", 7, resource::mark_resource_timing),
        ("timerify", 1, timerify::timerify),
    ]);
    crate::common::name_interface(prototype, "Performance");
    Ok(made)
}

/// Tells the program that there is no room for more entries of resources, so that it can make some.
fn tell_full() -> Completion<()> {
    let event = js::host_global_at(js::site!("Event"))?;
    let event = js::evaluate_new(&event, &[FULL.into()], "Event")?;
    let own = with_classes(|classes| classes.own.clone());
    Method::member(&own, js::site!("dispatchEvent"))?.call(&[event], "dispatchEvent")?;
    Ok(())
}

fn make_exports() -> Completion<Object> {
    let performance = make_performance()?;
    let target = js::host_global_at(js::site!("EventTarget"))?;
    let own = js::evaluate_new(&target, &[], "EventTarget")?;
    if let Value::Object(own) = &own {
        own.set_prototype_of(Some(performance.1.clone()))?;
    }
    let entry = entry::make_class()?;
    let classes = Classes {
        node_entry: entry::make_node_class(&entry.0)?,
        mark: user_timing::make_mark_class(&entry.0)?,
        measure: user_timing::make_measure_class(&entry.0)?,
        observer: timeline::make_observer_class()?,
        list: timeline::make_list_class()?,
        resource: resource::make_class(&entry.0)?,
        performance,
        entry,
        own,
        time_origin: time_origin(),
        bootstrap_complete: js::now(),
    };
    let exports = Object::new();
    for (name, class) in [
        ("Performance", &classes.performance),
        ("PerformanceEntry", &classes.entry),
        ("PerformanceMark", &classes.mark),
        ("PerformanceMeasure", &classes.measure),
        ("PerformanceObserver", &classes.observer),
        ("PerformanceObserverEntryList", &classes.list),
        ("PerformanceResourceTiming", &classes.resource),
    ] {
        exports.define_value(name, &class.0, Attributes::ALL);
        js::define_library_global(name, &Value::from(&class.0), Attributes::HIDDEN);
    }
    exports.define_value("performance", classes.own.clone(), Attributes::ALL);
    js::define_library_global("performance", &classes.own, Attributes::ALL);
    let timing = node_timing::make(&classes.entry.1)?;
    let prototype = &classes.performance.1;
    prototype.define_value("nodeTiming", timing, Attributes::HIDDEN);
    CLASSES.with(|own| {
        own.get_or_init(|| classes);
    });

    let timeline = Object::new();
    timeline.define_functions(&[
        ("isObserved", 1, |call| {
            let kind = js::to_string(call.borrowed(0))?;
            Ok(timeline::is_observed(&kind.to_string()).into())
        }),
        ("finish", 4, |call| {
            let kind = js::to_string(call.borrowed(1))?;
            let start = js::to_number(call.borrowed(2))?;
            finish(call.argument(0), kind, start, call.argument(3))
        }),
    ]);
    provide_part("timeline".into(), timeline.into());
    let mark = js::native_method("markResourceTiming", 7, resource::mark_resource_timing);
    provide_part("markResourceTiming".into(), mark);
    Ok(exports)
}

/// The exports of `internal/performance`, which also defines the globals.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(crate::exports!(make_exports()?).into())
}
