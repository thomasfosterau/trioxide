//! `node:worker_threads`. A worker runs a module of the program on a thread of its own, where this
//! module comes first: it sets up `process` there, and the port to the parent.

mod errors;
#[cfg(feature = "worker_stdio")]
pub mod stdio;
mod threads;
mod worker;

use std::cell::RefCell;

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Throw, Value};

use crate::{
    access::{get, put},
    common::{object, process},
    messaging::{self, broadcast},
};

thread_local! {
    /// The map of `setEnvironmentData`, which workers get a copy of.
    static ENVIRONMENT_DATA: RefCell<Value> = const { RefCell::new(Value::Undefined) };
}

fn environment_data() -> Completion {
    let known = ENVIRONMENT_DATA.with_borrow(Clone::clone);
    if !known.is_undefined() {
        return Ok(known);
    }
    let map = js::evaluate_new(&js::host_global_at(js::site!("Map"))?, &[], "Map")?;
    ENVIRONMENT_DATA.set(map.clone());
    Ok(map)
}

/// `ERR_METHOD_NOT_IMPLEMENTED`, for what compiled programs can't do.
fn not_implemented(message: &str) -> Throw {
    js::coded_error(ErrorKind::Error, "ERR_METHOD_NOT_IMPLEMENTED", message)
}

fn invalid_argument(message: &str) -> Throw {
    js::coded_error(ErrorKind::Type, "ERR_INVALID_ARG_TYPE", message)
}

/// `receiveMessageOnPort(port)`.
fn receive_message_on_port(call: &Call<'_>) -> Completion {
    let port = call.borrowed(0);
    let received = if messaging::is_port(port) {
        messaging::receive_message(port)?
    } else if broadcast::is_channel(port) {
        broadcast::receive_broadcast(port)?
    } else {
        let message = "The \"port\" argument must be a MessagePort instance";
        return Err(invalid_argument(message));
    };
    Ok(received.map_or(Value::Undefined, |message| {
        object([("message", message)]).into()
    }))
}

/// `moveMessagePortToContext(port, context)`. Compiled programs only have one context.
fn move_port_to_context(call: &Call<'_>) -> Completion {
    Err(invalid_argument(if messaging::is_port(call.borrowed(0)) {
        "Invalid context argument"
    } else {
        "The \"port\" argument must be a MessagePort instance"
    }))
}

/// `postMessageToThread(destination, …)`. Nothing can listen for these: `process` has no events for
/// them.
#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn post_message_to_thread(call: &Call<'_>) -> Completion {
    let own = Value::from(threads::number());
    let (code, message) = if js::is_strictly_equal(call.borrowed(0), &own) {
        let message = "Cannot sent a message to the same thread";
        ("ERR_WORKER_MESSAGING_SAME_THREAD", message)
    } else {
        let message = "Cannot find the destination thread or listener";
        ("ERR_WORKER_MESSAGING_FAILED", message)
    };
    let outcome = js::Deferred::new();
    outcome.reject(js::coded_error(ErrorKind::Error, code, message).into_value());
    Ok(outcome.promise())
}

fn mark(call: &Call<'_>, is_uncloneable: bool) {
    if let Some(object) = call.borrowed(0).as_object() {
        js::mark(object, is_uncloneable);
    }
}

/// What the parent of this thread gave it, or what the main thread has instead.
struct Start {
    name: Value,
    data: Value,
    port: Value,
    limits: Value,
}

/// Sets this thread up. The main thread has nothing to set up.
fn start() -> Completion<Start> {
    let Some(given) = threads::take_start_data()? else {
        return Ok(Start {
            name: "".into(),
            data: Value::Null,
            port: Value::Null,
            limits: Object::new().into(),
        });
    };
    ENVIRONMENT_DATA.set(get!(&given, "environmentData"));
    let process = process()?;
    let command = js::get_element_at(&get!(&process, "argv"), 0)?;
    let mut arguments = vec![command, get!(&given, "path")];
    arguments.extend(js::create_list_from_array_like(&get!(&given, "argv"))?);
    put!(&process, "argv", js::create_array_from_list(arguments));
    put!(&process, "env", get!(&given, "env"));
    let mailboxes = js::create_list_from_array_like(&get!(&given, "port"))?;
    let mut mailboxes = mailboxes.iter().map(js::to_uint32);
    let mut next = || mailboxes.next().unwrap_or(Ok(0));
    Ok(Start {
        name: get!(&given, "name"),
        data: get!(&given, "workerData"),
        port: messaging::create_port(next()?, next()?)?,
        limits: get!(&given, "resourceLimits"),
    })
}

fn define_functions(exports: &Object) {
    exports.define_functions(&[
        ("markAsUncloneable", 1, |call| {
            mark(call, true);
            Ok(Value::Undefined)
        }),
        ("markAsUntransferable", 1, |call| {
            mark(call, false);
            Ok(Value::Undefined)
        }),
        ("isMarkedAsUntransferable", 1, |call| {
            let object = call.borrowed(0).as_object();
            Ok(object.is_some_and(|it| js::is_marked(it, false)).into())
        }),
        ("moveMessagePortToContext", 0, move_port_to_context),
        ("receiveMessageOnPort", 1, receive_message_on_port),
    ]);
}

fn make_exports() -> Completion<Object> {
    let ports = messaging::exported()?;
    let channel = broadcast::class()?;
    let is_main_thread = is_main_thread();
    let start = start()?;
    let exports = object([
        ("isInternalThread", false.into()),
        ("isMainThread", is_main_thread.into()),
        ("MessagePort", get!(&ports, "MessagePort")),
        ("MessageChannel", get!(&ports, "MessageChannel")),
    ]);
    define_functions(&exports);
    let define = |name: &str, value: Value| exports.define_value(name, value, Attributes::ALL);
    define("resourceLimits", start.limits);
    exports.define_functions(&[("postMessageToThread", 4, post_message_to_thread)]);
    define("threadId", threads::number().into());
    define("threadName", start.name);
    define(
        "SHARE_ENV",
        js::shared_symbol("nodejs.worker_threads.SHARE_ENV").into(),
    );
    define("Worker", worker::make_class()?.into());
    define("parentPort", start.port);
    define("workerData", start.data);
    define("BroadcastChannel", channel.into());
    exports.define_functions(&[
        ("setEnvironmentData", 2, |call| {
            let [key, value] = [call.argument(0), call.argument(1)];
            let data = environment_data()?;
            if value.is_undefined() {
                js::map_delete(&data, &key);
            } else if let Some(with) = js::map_with(&data, key, value) {
                ENVIRONMENT_DATA.set(with.into());
            }
            Ok(Value::Undefined)
        }),
        ("getEnvironmentData", 1, |call| {
            let data = environment_data()?;
            Ok(js::map_get(&data, call.borrowed(0)).unwrap_or_default())
        }),
    ]);
    Ok(exports)
}

/// Whether this is the thread that the program started with.
pub(crate) fn is_main_thread() -> bool {
    threads::number() == 0
}

/// `node:worker_threads`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({ make_exports()? });
    Ok(exports.into())
}
