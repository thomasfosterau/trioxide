//! `node:domain`: objects that hear of the errors of what they cause. The domain is part of the
//! async context, so that it is back when the runtime calls something that was given to it in a
//! domain.

use std::cell::RefCell;

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Value};

use crate::{
    access::{call, get, put},
    common::{closure, is_function, is_instance, made_by, needs_new, object, process},
    events, optional,
};

struct State {
    /// What the async context has the active domain under.
    key: Value,
    /// The domains that were entered and not left, until the runtime calls something else: an
    /// array, which programs can see.
    stack: Value,
    /// What the context holds if `stack` belongs to it.
    live: RefCell<Value>,
    /// The active domain, which is the last on the stack unless a program sets `process.domain`.
    active: RefCell<Value>,
}

thread_local!(static STATE: State = State {
    key: object([("name", "domain".into())]).into(),
    stack: js::create_array_from_list([]).into(),
    live: RefCell::default(),
    active: RefCell::new(Value::Null),
});

fn stack() -> Completion<Vec<Value>> {
    let stack = STATE.with(|own| own.stack.clone());
    Ok(js::create_list_from_array_like(&stack)?
        .into_iter()
        .collect())
}

fn set_stack(domains: Vec<Value>) -> Completion<()> {
    let stack = STATE.with(|own| own.stack.clone());
    put!(&stack, "length", 0);
    for domain in domains {
        call!(&stack, "push", domain);
    }
    Ok(())
}

/// The active domain, or a nullish value.
fn read() -> Completion {
    let entry = js::map_get(&js::async_context(), &STATE.with(|own| own.key.clone()));
    let entry = entry.unwrap_or_default();
    if !STATE.with(|own| js::is_strictly_equal(&entry, &*own.live.borrow())) {
        let domain = if entry.is_undefined() {
            set_stack(Vec::new())?;
            Value::Undefined
        } else {
            let domain = get!(&entry, "domain");
            set_stack(vec![domain.clone()])?;
            domain
        };
        STATE.with(|own| {
            own.live.replace(entry);
            own.active.replace(domain);
        });
    }
    Ok(STATE.with(|own| own.active.borrow().clone()))
}

fn activate(domain: Value) -> Completion<()> {
    let is_there = js::to_boolean(&domain);
    let live = if is_there {
        object([("domain", domain.clone())]).into()
    } else {
        Value::Undefined
    };
    let key = STATE.with(|own| own.key.clone());
    let context = js::map_with(&js::async_context(), key.clone(), live.clone());
    let mut context = context.map(Value::from).unwrap_or_default();
    if !is_there {
        js::map_delete(&context, &key);
        if js::is_strictly_equal(&get!(&context, "size"), 0.0) {
            context = Value::Undefined;
        }
    }
    js::enter_async_context(context);
    STATE.with(|own| {
        own.live.replace(live);
        own.active.replace(domain);
    });
    Ok(())
}

fn activate_last() -> Completion<()> {
    activate(stack()?.pop().unwrap_or_default())
}

fn clear() -> Completion<()> {
    set_stack(Vec::new())?;
    activate(Value::Null)
}

fn hears(emitter: &Value) -> Completion<bool> {
    let count = call!(emitter, "listenerCount", "error");
    Ok(js::to_number(&count)? > 0.0)
}

fn does_any_hear() -> Completion<bool> {
    read()?;
    for domain in stack()? {
        if hears(&domain)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn mark(it: &Value, domain: Value) {
    if let Value::Object(it) = it {
        it.define_value("domain", domain, Attributes::HIDDEN);
    }
}

fn is_same(domain: &Value, other: &Value) -> bool {
    js::is_strictly_equal(domain, other)
}

/// `domain._errorHandler(error)`: returns whether something heard of it.
fn handle_error(call: &Call<'_>) -> Completion {
    let (own, error) = (call.this, call.argument(0));
    if error.as_object().is_some() {
        mark(&error, own.clone());
        put!(&error, "domainThrown", true);
    }
    // Its listeners don't run in the domain itself.
    while is_same(&read()?, own) {
        call!(own, "exit");
    }
    let mut is_caught = Value::from(false);
    if stack()?.is_empty() {
        if hears(own)? {
            is_caught = call!(own, "emit", "error", error);
        }
    } else {
        let method = js::Method::member(own, js::site!("emit"));
        let result = method.and_then(|it| it.call(&["error".into(), error], "this.emit"));
        match result {
            Ok(own) => is_caught = own,
            Err(other) if stack()?.is_empty() => return Err(other),
            Err(other) => {
                activate_last()?;
                let domain = STATE.with(|own| own.active.borrow().clone());
                is_caught = call!(&domain, "_errorHandler", other.into_value());
            }
        }
    }
    clear()?;
    Ok(is_caught)
}

fn enter(domain: &Value) -> Completion<()> {
    read()?;
    let stack = STATE.with(|own| own.stack.clone());
    call!(&stack, "push", domain.clone());
    activate(domain.clone())
}

fn exit(domain: &Value) -> Completion<()> {
    read()?;
    let mut all = stack()?;
    let Some(index) = all.iter().rposition(|own| is_same(own, domain)) else {
        return Ok(());
    };
    all.truncate(index);
    set_stack(all)?;
    activate_last()
}

/// `domain.add(emitter)`.
fn add(call: &Call<'_>) -> Completion {
    let (own, emitter) = (call.this, call.borrowed(0));
    let other = get!(emitter, "domain");
    if is_same(&other, own) {
        return Ok(Value::Undefined);
    }
    if js::to_boolean(&other) {
        call!(&other, "remove", emitter.clone());
    }
    // Domains that are in each other would never stop handing on their errors.
    let mut around = get!(own, "domain");
    if js::to_boolean(&around) && is_domain(emitter)? {
        while js::to_boolean(&around) {
            if is_same(&around, emitter) {
                return Ok(Value::Undefined);
            }
            around = get!(&around, "domain");
        }
    }
    mark(emitter, own.clone());
    call!(&get!(own, "members"), "push", emitter.clone());
    Ok(Value::Undefined)
}

fn remove(call: &Call<'_>) -> Completion {
    let emitter = call.borrowed(0);
    put!(emitter, "domain", Value::Null);
    let members = get!(call.this, "members");
    let index = js::to_number(&call!(&members, "indexOf", emitter.clone()))?;
    if index >= 0.0 {
        call!(&members, "splice", index, 1);
    }
    Ok(Value::Undefined)
}

/// Calls a function in a domain, which stays active if it throws.
fn call_in(domain: &Value, callback: &Value, this: &Value, arguments: &[Value]) -> Completion {
    call!(domain, "enter");
    let result = js::call(callback, this, arguments)?;
    call!(domain, "exit");
    Ok(result)
}

fn rest<'t>(call: &'t Call<'_>) -> &'t [Value] {
    call.arguments.get(1..).unwrap_or_default()
}

/// `domain.intercept(callback)`: a function that gets an error first, for the domain.
#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn intercept(call: &Call<'_>) -> Completion {
    let own = closure("runIntercepted", [call.this, call.borrowed(0)], |call| {
        let [domain, callback] = call.values();
        let error = call.borrowed(0);
        if is_instance(error, "Error")? {
            put!(error, "domainBound", callback.clone());
            put!(error, "domainThrown", false);
            mark(error, domain.clone());
            call!(domain, "emit", "error", error.clone());
            return Ok(Value::Undefined);
        }
        call_in(domain, callback, call.this, rest(call))
    });
    Ok(own)
}

/// `domain.bind(callback)`.
#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn bind(call: &Call<'_>) -> Completion {
    let own = closure("runBound", [call.this, call.borrowed(0)], |call| {
        let [domain, callback] = call.values();
        call_in(domain, callback, call.this, call.arguments)
    });
    mark(&own, call.this.clone());
    Ok(own)
}

fn construct(call: &Call<'_>) -> Completion {
    needs_new(call, "Domain")?;
    let own = made_by(call, &class()?)?;
    events::start(&own, &Value::Undefined)?;
    put!(&own, "members", js::create_array_from_list([]));
    Ok(own)
}

/// `Domain`.
fn class() -> Completion<Object> {
    Ok(crate::exports!({
        let parent = events::class()?;
        let (class, prototype) = js::native_class("Domain", 0, Some(&parent), construct)?;
        prototype.define_methods(&[
            ("_errorHandler", 1, handle_error),
            ("enter", 0, |call| {
                enter(call.this).map(|()| Value::Undefined)
            }),
            ("exit", 0, |call| exit(call.this).map(|()| Value::Undefined)),
            ("add", 1, add),
            ("remove", 1, remove),
            ("run", 1, |call| {
                call_in(call.this, call.borrowed(0), call.this, rest(call))
            }),
            ("intercept", 1, intercept),
            ("bind", 1, bind),
        ]);
        prototype.define_value("members", Value::Undefined, Attributes::ALL);
        class
    }))
}

fn is_domain(value: &Value) -> Completion<bool> {
    js::ordinary_has_instance(&class()?.into(), value)
}

/// What `process` asks when nothing caught an error.
fn define_part() {
    let own = Object::new();
    own.define_functions(&[
        ("hears", 0, |_| Ok(does_any_hear()?.into())),
        // Gives an error to the active domain, if one on the stack listens.
        ("handle", 1, |call| {
            let domain = read()?;
            if js::to_boolean(&domain) && does_any_hear()? {
                call!(&domain, "_errorHandler", call.argument(0));
                return Ok(true.into());
            }
            clear()?;
            Ok(false.into())
        }),
        // Gives a rejection to the domain it happened in.
        ("reject", 1, |call| {
            let domain = read()?;
            clear()?;
            if !js::to_boolean(&domain) {
                return Ok(false.into());
            }
            Ok(call!(&domain, "emit", "error", call.argument(0)))
        }),
    ]);
    optional::provide_part("process/domain".into(), own.into());
}

fn set_up_process() -> Completion<()> {
    let Value::Object(process) = process()? else {
        return Ok(());
    };
    let set: js::Code = |call| {
        read()?;
        activate(call.argument(0))?;
        Ok(Value::Undefined)
    };
    process.define_accessor("domain", |_| read(), Some(set), Attributes::ALL);
    process.define_functions(&[("setUncaughtExceptionCaptureCallback", 0, |_| {
        Err(js::coded_error(
            ErrorKind::Error,
            "ERR_DOMAIN_CANNOT_SET_UNCAUGHT_EXCEPTION_CAPTURE",
            "The `domain` module is in use, which is mutually exclusive with calling \
             process.setUncaughtExceptionCaptureCallback()",
        ))
    })]);
    Ok(())
}

/// `emit` of each emitter: one that belongs to a domain has its listeners run there, and gives it
/// the errors that nothing listens for.
fn emit(call: &Call<'_>) -> Completion {
    let ([emit], own) = (call.values(), call.this);
    let domain = get!(own, "domain");
    let kind = call.borrowed(0);
    let is_error = js::is_text(kind, "error");
    if domain.is_nullish() || is_same(own, &process()?) || (is_error && hears(own)?) {
        return js::call(emit, own, call.arguments);
    }
    if !is_error {
        return call_in(&domain, emit, own, call.arguments);
    }
    let mut error = call.argument(1);
    if !js::to_boolean(&error) {
        let message = "Unhandled error.";
        error = js::coded_error(ErrorKind::Error, "ERR_UNHANDLED_ERROR", message).into_value();
    }
    if error.as_object().is_some() && !is_function(&error) {
        put!(&error, "domainEmitter", own.clone());
        mark(&error, domain.clone());
        put!(&error, "domainThrown", false);
    }
    // The listeners run in what is around the active domain.
    let before = read()?;
    let entered = stack()?;
    let mut around = entered.clone();
    while around.last().is_some_and(|last| is_same(last, &before)) {
        around.pop();
    }
    let last = around.last().cloned();
    set_stack(around)?;
    activate(last.unwrap_or(Value::Null))?;
    call!(&domain, "emit", "error", error);
    set_stack(entered)?;
    activate(before)?;
    Ok(false.into())
}

fn set_up_emitters() -> Completion<()> {
    let class = events::class()?.into();
    put!(&class, "usingDomains", true);
    let init = closure("", [&get!(&class, "init")], |call| {
        let ([init], own) = (call.values(), call.this);
        mark(own, Value::Null);
        let domain = read()?;
        if js::to_boolean(&domain) && !is_domain(own)? {
            put!(own, "domain", domain);
        }
        js::call(init, own, &[call.argument(0)])
    });
    put!(&class, "init", init);
    let prototype = get!(&class, "prototype");
    let own = closure("", [&get!(&prototype, "emit")], emit);
    put!(&prototype, "emit", own);
    Ok(())
}

/// `node:domain`.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        set_up_process()?;
        define_part();
        set_up_emitters()?;
        let own = Object::new();
        own.define_value(
            "_stack",
            STATE.with(|own| own.stack.clone()),
            Attributes::ALL,
        );
        own.define_value("Domain", class()?, Attributes::ALL);
        let create = js::native_method("createDomain", 0, |_| {
            js::evaluate_new(&class()?.into(), &[], "Domain")
        });
        own.define_value("createDomain", create.clone(), Attributes::ALL);
        own.define_value("create", create, Attributes::ALL);
        own.define_accessor("active", |_| read(), None, Attributes::ALL);
        own
    });
    Ok(made.into())
}
