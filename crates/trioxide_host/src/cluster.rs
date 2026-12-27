//! `node:cluster`: copies of the program that share its servers.
//!
//! The runtime evaluates this first in a program that has it, as a worker says that it's there
//! whatever its own module does.

mod primary;
mod servers;
mod worker;

use std::cell::{Cell, OnceCell, RefCell};

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Value};

use crate::{
    access::{call, get, put},
    common::{closure, is_function, object, process},
    events, optional,
};

/// `new Worker(options)`: a process of the cluster.
fn construct(call: &Call<'_>) -> Completion {
    let class = class()?;
    if call.new_target.is_none() {
        if !js::ordinary_has_instance(&(&class.0).into(), call.this)? {
            return js::evaluate_new(&class.0.into(), &[call.argument(0)], "Worker");
        }
        start(call.this, call.borrowed(0))?;
        return Ok(Value::Undefined);
    }
    let made = Object::create(Some(js::prototype_for(call, &class.1)?)).into();
    start(&made, call.borrowed(0))?;
    Ok(made)
}

fn start(worker: &Value, options: &Value) -> Completion<()> {
    events::start(worker, &Value::Undefined)?;
    let nothing = Object::new().into();
    let options = if options.as_object().is_some_and(|it| !it.is_callable()) {
        options
    } else {
        &nothing
    };
    put!(worker, "exitedAfterDisconnect", Value::Undefined);
    let state = match get!(options, "state") {
        state if js::to_boolean(&state) => state,
        _ => "none".into(),
    };
    put!(worker, "state", state);
    put!(worker, "id", js::to_int32(&get!(options, "id"))?);
    let process = get!(options, "process");
    if !js::to_boolean(&process) {
        return Ok(());
    }
    put!(worker, "process", process.clone());
    let on_error = closure("", [worker], |call| {
        let [worker] = call.values();
        call!(worker, "emit", "error", call.argument(0), call.argument(1));
        Ok(Value::Undefined)
    });
    call!(&process, "on", "error", on_error);
    let on_message = closure("", [worker], |call| {
        let [worker] = call.values();
        call!(
            worker,
            "emit",
            "message",
            call.argument(0),
            call.argument(1)
        );
        Ok(Value::Undefined)
    });
    call!(&process, "on", "message", on_message);
    Ok(())
}

/// `cluster.Worker`.
fn class() -> Completion<(Object, Object)> {
    thread_local!(static CLASS: OnceCell<(Object, Object)> = const { OnceCell::new() });
    if let Some(class) = CLASS.with(|own| own.get().cloned()) {
        return Ok(class);
    }
    let made = js::native_class("Worker", 1, Some(&events::class()?), construct)?;
    made.1.define_functions(&[
        ("kill", 0, |call| {
            js::Method::member(call.this, js::site!("destroy"))?
                .call(call.arguments, "this.destroy")?;
            Ok(Value::Undefined)
        }),
        ("send", 0, |call| {
            js::Method::member(&get!(call.this, "process"), js::site!("send"))?
                .call(call.arguments, "this.process.send")
        }),
        ("isDead", 0, |call| {
            let process = get!(call.this, "process");
            let is_dead = !get!(&process, "exitCode").is_nullish()
                || !get!(&process, "signalCode").is_nullish();
            Ok(is_dead.into())
        }),
        ("isConnected", 0, |call| {
            Ok(get!(&get!(call.this, "process"), "connected"))
        }),
    ]);
    Ok(CLASS.with(|own| own.get_or_init(|| made).clone()))
}

thread_local! {
    /// What waits for an answer, by the number of its message.
    static CALLBACKS: RefCell<Vec<(u32, Value)>> = const { RefCell::new(Vec::new()) };
    static SEQUENCE: Cell<u32> = const { Cell::new(0) };
}

/// Sends a message that the program doesn't see. `callback` gets the answer.
fn send(target: &Value, message: &Object, handle: Value, callback: Value) -> Completion {
    if !js::to_boolean(&get!(target, "connected")) {
        return Ok(false.into());
    }
    let number = SEQUENCE.get();
    SEQUENCE.set(number + 1);
    if is_function(&callback) {
        CALLBACKS.with_borrow_mut(|callbacks| callbacks.push((number, callback)));
    }
    let whole = object([("cmd", "NODE_CLUSTER".into())]);
    js::copy_data_properties(&whole, &message.into(), &[])?;
    whole.define_value("seq", number, Attributes::ALL);
    Ok(call!(target, "send", whole, handle))
}

/// A listener for such messages, but for the answers, which go to what waits for them.
fn internal(worker: &Value, listener: &Value) -> Value {
    closure("", [worker, listener], |call| {
        let [worker, listener] = call.values();
        let (message, handle) = (call.borrowed(0), call.argument(1));
        if !js::is_text(&get!(message, "cmd"), "NODE_CLUSTER") {
            return Ok(Value::Undefined);
        }
        let callback = match get!(message, "ack") {
            Value::Number(_) => {
                let number = js::to_uint32(&get!(message, "ack"))?;
                CALLBACKS.with_borrow_mut(|callbacks| {
                    let found = callbacks.iter().position(|(own, _)| *own == number)?;
                    Some(callbacks.swap_remove(found).1)
                })
            }
            _ => None,
        };
        let listener = callback.as_ref().unwrap_or(listener);
        js::call(listener, worker, &[message.clone(), handle])
    })
}

fn make() -> Completion<Value> {
    let env = get!(&process()?, "env");
    let is_worker = js::has_property(&env, &js::string!("NODE_UNIQUE_ID"))?;
    let cluster = Value::from(Object::create(Some(emitter()?)));
    events::start(&cluster, &Value::Undefined)?;
    if is_worker {
        worker::set_up(&cluster)?;
    } else {
        primary::set_up(&cluster)?;
    }
    optional::provide_part("cluster".into(), cluster.clone());
    if is_worker {
        call!(&cluster, "_setupWorker");
        js::delete_property(&env, &"NODE_UNIQUE_ID".into())?;
    }
    Ok(cluster)
}

/// `EventEmitter.prototype`.
fn emitter() -> Completion<Object> {
    let prototype = get!(&events::class()?.into(), "prototype");
    Ok(prototype.as_object().cloned().unwrap_or_default())
}

/// `node:cluster`.
pub fn exports(_: &Call<'_>) -> Completion {
    let cluster = crate::exports!(make()?.as_object().cloned().unwrap_or_default());
    Ok(cluster.into())
}
