//! `node:inspector`, for programs that ask whether something debugs them. Nothing can debug a
//! compiled program: it's machine code without V8's inspector. A session answers each command as
//! one of V8's does that it doesn't know.

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Throw, Value};

use crate::{
    access::call,
    common::{is_function, made_by, needs_new, process},
    errors::{check_function, check_object, check_string},
    events, worker_threads,
};

thread_local! {
    /// What a session has while it is connected.
    static CONNECTED: js::PrivateName = js::PrivateName::new("isConnected");
}

#[cold]
fn error(code: &str, message: &str) -> Throw {
    js::coded_error(ErrorKind::Error, code, message)
}

fn is_connected(session: &Value) -> Completion<bool> {
    let field = match session {
        Value::Object(session) => CONNECTED.with(|name| session.private_field(name)),
        _ => None,
    };
    let field = field.ok_or_else(|| js::type_error("Illegal invocation"))?;
    Ok(js::to_boolean(&field))
}

fn set_connected(session: &Value, is_connected: bool) {
    if let Value::Object(session) = session {
        CONNECTED.with(|name| session.set_private_field(name, is_connected.into()));
    }
}

fn connect(call: &Call<'_>) -> Completion {
    if is_connected(call.this)? {
        let message = "The inspector session is already connected";
        return Err(error("ERR_INSPECTOR_ALREADY_CONNECTED", message));
    }
    set_connected(call.this, true);
    Ok(Value::Undefined)
}

fn connect_to_main_thread(call: &Call<'_>) -> Completion {
    if worker_threads::is_main_thread() {
        let message = "Current thread is not a worker";
        return Err(error("ERR_INSPECTOR_NOT_WORKER", message));
    }
    connect(call)
}

/// Checks a command, and returns the error that answers it.
fn answer(session: &Value, method: &Value, params: &Value) -> Completion {
    check_string(method, "method")?;
    if js::to_boolean(params) {
        check_object(params, "params")?;
    }
    if !is_connected(session)? {
        let message = "Session is not connected";
        return Err(error("ERR_INSPECTOR_NOT_CONNECTED", message));
    }
    let method = js::to_string(method)?;
    let message = format!("Inspector error -32601: '{method}' wasn't found");
    Ok(error("ERR_INSPECTOR_COMMAND", &message).into_value())
}

fn post(call: &Call<'_>) -> Completion {
    let [mut params, mut callback] = [call.borrowed(1), call.borrowed(2)];
    if !js::to_boolean(callback) && is_function(params) {
        (params, callback) = (&Value::Null, params);
    }
    let has_callback = js::to_boolean(callback);
    if has_callback {
        check_string(call.borrowed(0), "method")?;
        if js::to_boolean(params) {
            check_object(params, "params")?;
        }
        check_function(callback, "callback")?;
    }
    let answer = answer(call.this, call.borrowed(0), params)?;
    if has_callback && let Err(thrown) = js::call(callback, &Value::Undefined, &[answer]) {
        call!(&process()?, "emitWarning", thrown.into_value());
    }
    Ok(Value::Undefined)
}

/// `post` of `node:inspector/promises`.
#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn post_promising(call: &Call<'_>) -> Completion {
    let deferred = js::Deferred::new();
    let promise = deferred.promise();
    let answered = answer(call.this, call.borrowed(0), call.borrowed(1));
    deferred.reject(answered.unwrap_or_else(Throw::into_value));
    Ok(promise)
}

fn construct(call: &Call<'_>) -> Completion {
    needs_new(call, "Session")?;
    let session = made_by(call, call.function)?;
    events::start(&session, &Value::Undefined)?;
    set_connected(&session, false);
    Ok(session)
}

#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn nothing(_: &Call<'_>) -> Completion {
    Ok(Value::Undefined)
}

/// A method that would tell a debugger something.
fn unheard(names: &[&'static str], check: js::Code) -> Object {
    let methods = Object::new();
    for name in names {
        methods.define_functions(&[(name, 0, check)]);
    }
    methods
}

fn exports_with(session: &Object) -> Object {
    let own = Object::new();
    own.define_functions(&[
        ("open", 0, |_| {
            let message = "Inspector is not available";
            Err(error("ERR_INSPECTOR_NOT_AVAILABLE", message))
        }),
        ("close", 0, nothing),
        // The address of the debugger's server, of which there is none.
        ("url", 0, nothing),
        ("waitForDebugger", 0, |_| {
            Err(error("ERR_INSPECTOR_NOT_ACTIVE", "Inspector is not active"))
        }),
    ]);
    // It only writes to the debugger, never to the standard streams.
    let console = unheard(
        &[
            "debug",
            "error",
            "info",
            "log",
            "warn",
            "dir",
            "dirxml",
            "table",
            "trace",
            "group",
            "groupCollapsed",
            "groupEnd",
            "clear",
            "count",
            "countReset",
            "assert",
            "profile",
            "profileEnd",
            "time",
            "timeLog",
            "timeEnd",
            "timeStamp",
            "context",
        ],
        nothing,
    );
    let network = unheard(
        &[
            "requestWillBeSent",
            "responseReceived",
            "loadingFinished",
            "loadingFailed",
            "dataSent",
            "dataReceived",
        ],
        |call| {
            if !call.borrowed(0).is_undefined() {
                check_object(call.borrowed(0), "params")?;
            }
            Ok(Value::Undefined)
        },
    );
    let resources = unheard(&["put"], |call| {
        check_string(call.borrowed(0), "url")?;
        check_string(call.borrowed(1), "data")?;
        Ok(Value::Undefined)
    });
    for (name, value) in [
        ("console", &console),
        ("Session", session),
        ("Network", &network),
        ("NetworkResources", &resources),
    ] {
        own.define_value(name, value, Attributes::ALL);
    }
    own
}

fn session() -> Completion<Object> {
    Ok(crate::exports!({
        let parent = events::class()?;
        let (class, prototype) = js::native_class("Session", 0, Some(&parent), construct)?;
        prototype.define_methods(&[
            ("connect", 0, connect),
            ("connectToMainThread", 0, connect_to_main_thread),
            ("post", 3, post),
            ("disconnect", 0, |call| {
                is_connected(call.this)?;
                set_connected(call.this, false);
                Ok(Value::Undefined)
            }),
        ]);
        class
    }))
}

/// `node:inspector`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({ exports_with(&session()?) });
    Ok(exports.into())
}

/// `node:inspector/promises`.
pub fn promises(call: &Call<'_>) -> Completion {
    let made = crate::exports!({
        let parent = session()?;
        let (class, prototype) = js::native_class("Session", 0, Some(&parent), construct)?;
        prototype.define_methods(&[("post", 2, post_promising)]);
        let own = Object::new();
        js::copy_data_properties(&own, &exports(call)?, &[])?;
        own.define_value("Session", &class, Attributes::ALL);
        own
    });
    Ok(made.into())
}
