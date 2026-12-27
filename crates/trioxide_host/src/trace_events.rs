//! `node:trace_events`: which categories are on. Compiled programs write no traces.

use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    rc::Rc,
};

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Method, Object, Value};

use crate::{
    common::{object, process},
    errors::{check_object, invalid_type},
};

struct Tracing {
    categories: Vec<js::JsString>,
    is_enabled: Cell<bool>,
}

impl Tracing {
    fn joined(&self) -> String {
        let all: Vec<String> = self.categories.iter().map(ToString::to_string).collect();
        all.join(",")
    }
}

thread_local! {
    static ENABLED: RefCell<Vec<Rc<Tracing>>> = const { RefCell::new(Vec::new()) };
}

fn tracing<'c>(call: &'c Call<'_>) -> Completion<&'c Rc<Tracing>> {
    js::host_data(call.this).ok_or_else(|| js::type_error("Illegal invocation"))
}

fn enable(call: &Call<'_>) -> Completion {
    let own = tracing(call)?;
    if own.is_enabled.replace(true) {
        return Ok(Value::Undefined);
    }
    let count = ENABLED.with_borrow_mut(|all| {
        all.push(Rc::clone(own));
        all.len()
    });
    if count > 10 {
        let message = js::string!(
            "Possible trace_events memory leak detected. There are more than 10 enabled Tracing objects."
        );
        let process = process()?;
        let emit = Method::member(&process, js::site!("emitWarning"))?;
        emit.call(&[message], "process.emitWarning")?;
    }
    Ok(Value::Undefined)
}

fn disable(call: &Call<'_>) -> Completion {
    let own = tracing(call)?;
    own.is_enabled.set(false);
    ENABLED.with_borrow_mut(|all| all.retain(|one| !Rc::ptr_eq(one, own)));
    Ok(Value::Undefined)
}

fn is_enabled(call: &Call<'_>) -> Completion {
    Ok(tracing(call)?.is_enabled.get().into())
}

fn categories(call: &Call<'_>) -> Completion {
    Ok(tracing(call)?.joined().into())
}

fn show(call: &Call<'_>) -> Completion {
    if matches!(call.borrowed(0), Value::Number(depth) if depth.get() < 0.0) {
        return Ok(call.this.clone());
    }
    let shown = object([
        ("enabled", is_enabled(call)?),
        ("categories", categories(call)?),
    ]);
    let shown = js::format_with_options(&Object::new().into(), &[shown.into()])?;
    Ok(format!("Tracing {shown}").into())
}

fn make_prototype() -> Completion<Object> {
    let (_, prototype) = js::native_class("Tracing", 1, None, |_| {
        Err(js::type_error("Illegal constructor"))
    })?;
    prototype.define_methods(&[("enable", 0, enable), ("disable", 0, disable)]);
    prototype.define_accessor("enabled", is_enabled, None, Attributes::CONFIGURABLE);
    prototype.define_accessor("categories", categories, None, Attributes::CONFIGURABLE);
    let custom = js::shared_symbol("nodejs.util.inspect.custom");
    prototype.define_symbol_method(custom, 1, show);
    Ok(prototype)
}

fn create_tracing(call: &Call<'_>) -> Completion {
    thread_local!(static PROTOTYPE: Value = make_prototype().expect("it extends nothing").into());
    let options = call.borrowed(0);
    check_object(options, "options")?;
    let categories = js::get_v_at(options, js::site!("categories"))?;
    if !js::is_array(&categories)? {
        let expected = "an instance of Array";
        return Err(invalid_type("options.categories", expected, &categories));
    }
    let mut names = Vec::new();
    for (index, category) in js::create_list_from_array_like(&categories)?
        .into_iter()
        .enumerate()
    {
        let Value::String(name) = category else {
            let name = format!("options.categories[{index}]");
            return Err(invalid_type(&name, "of type string", &category));
        };
        names.push(name);
    }
    if names.is_empty() {
        let message = "At least one category is required";
        let kind = ErrorKind::Type;
        return Err(js::coded_error(
            kind,
            "ERR_TRACE_EVENTS_CATEGORY_REQUIRED",
            message,
        ));
    }
    let own = Rc::new(Tracing {
        categories: names,
        is_enabled: Cell::new(false),
    });
    let prototype = PROTOTYPE.with(Clone::clone);
    Ok(js::host_object(&prototype, Box::new(own)).into())
}

#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn get_enabled_categories(_: &Call<'_>) -> Completion {
    let joined = ENABLED.with_borrow(|all| {
        let all: Vec<String> = all.iter().map(|one| one.joined()).collect();
        all.join(",")
    });
    if joined.is_empty() {
        return Ok(Value::Undefined);
    }
    // In the order of their code units, as `sort` has them.
    let all: BTreeSet<Vec<u16>> = joined
        .split(',')
        .map(|name| name.encode_utf16().collect())
        .collect();
    let all: Vec<String> = all
        .iter()
        .map(|name| String::from_utf16_lossy(name))
        .collect();
    Ok(all.join(",").into())
}

/// `node:trace_events`.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        let own = Object::new();
        own.define_functions(&[
            ("createTracing", 1, create_tracing),
            ("getEnabledCategories", 0, get_enabled_categories),
        ]);
        own
    });
    Ok(made.into())
}
