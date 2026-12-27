//! The modules of the library that only a Worker has.

use std::cell::{Cell, OnceCell};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Object, Value, define_library_global,
};
use worker::wasm_bindgen::JsValue;

use super::{
    WORKER, classes,
    classes::cloudflare_workers,
    engine::{self, Kind, apply, get, global, invoke, kind, listen, read_bytes},
    proxy,
    to_engine::{from_request, to_engine},
    to_program::{invoke_keys, to_program},
};
use crate::{
    access::get as get_member,
    common::{is_function, needs_new, object},
    fetch::{request, response, response::Response},
    timers,
    web_streams::common::promised,
};

/// The Worker's settings and bindings, the same object each time.
pub(super) fn bindings() -> Completion {
    thread_local!(static BINDINGS: OnceCell<Value> = const { OnceCell::new() });
    if let Some(known) = BINDINGS.with(|own| own.get().cloned()) {
        return Ok(known);
    }
    let made = to_program(get(&cloudflare_workers(), "env")?)?;
    Ok(BINDINGS.with(|own| own.get_or_init(|| made).clone()))
}

/// What programs find in a Worker's `Response` that isn't in other ones, and what every other module
/// here needs.
fn set_up() {
    thread_local!(static DONE: Cell<bool> = const { Cell::new(false) });
    if DONE.replace(true) {
        return;
    }
    classes::find();
    response::set_extension(js::native_function("", |call| {
        let (init, status) = (call.borrowed(0), js::to_number(call.borrowed(1))?);
        let cf = get_member!(init, "cf");
        let encode_body = get_member!(init, "encodeBody");
        let socket = get_member!(init, "webSocket");
        let message = if js::to_boolean(&socket) {
            ((status - 101.0).abs() > 0.0)
                .then_some("Responses with a WebSocket must have status code 101.")
        } else {
            let message = "Responses may only be constructed with status codes in the range 200 \
                           to 599, inclusive.";
            (!(200.0..600.0).contains(&status)).then_some(message)
        };
        if let Some(message) = message {
            return Err(js::range_error(message));
        }
        Ok(object([
            ("cf", cf),
            ("encodeBody", encode_body),
            ("webSocket", socket),
        ])
        .into())
    }));
    let class = response::class();
    let prototype = js::get_v_at(&class.into(), js::site!("prototype"));
    let Ok(Value::Object(prototype)) = prototype else {
        return;
    };
    prototype.define_accessor(
        "webSocket",
        |call| {
            let socket = extended(call, "webSocket")?;
            Ok(if socket.is_undefined() {
                Value::Null
            } else {
                socket
            })
        },
        None,
        Attributes::ALL,
    );
    prototype.define_accessor("cf", |call| extended(call, "cf"), None, Attributes::ALL);
}

/// What a response has that only Workers know of.
fn extended(call: &Call<'_>, name: &str) -> Completion {
    let own = js::instance_behind::<Response>(call.this);
    let own = own.ok_or_else(crate::webidl::illegal_invocation)?;
    match own.extension() {
        Value::Undefined => Ok(Value::Undefined),
        extension => js::get_v(&extension, &name.into()),
    }
}

fn define_global(name: &str, value: &Value, is_enumerable: bool) {
    let attributes = if is_enumerable {
        Attributes::ALL
    } else {
        Attributes::HIDDEN
    };
    define_library_global(name, value, attributes);
}

/// `internal/workers/process`: the settings of a Worker, for `node:process`.
pub fn process(_: &Call<'_>) -> Completion {
    set_up();
    let process = crate::common::process()?;
    let env = get_member!(&process, "env");
    // Text is as it is in the Worker's settings, and JSON is text again. Bindings aren't there.
    let settings = get(&cloudflare_workers(), "env")?;
    let json = crate::common::get(&js::host_global(), "JSON")?;
    let stringify = get_member!(&json, "stringify");
    for name in invoke_keys(&settings)? {
        let value = engine::checked(worker::js_sys::Reflect::get(&settings, &name))?;
        if value.is_object() && !matches!(kind(&value), Kind::Array | Kind::Plain)
            || value.is_function()
        {
            continue;
        }
        let text = if value.is_string() {
            to_program(value)?
        } else {
            js::call(&stringify, &Value::Undefined, &[to_program(value)?])?
        };
        js::put_value(&env, &js::to_property_key(&to_program(name)?)?, text)?;
    }
    Ok(Object::new().into())
}

/// `internal/workers/globals`: the globals that other programs don't have, or not like this.
pub fn globals(_: &Call<'_>) -> Completion {
    set_up();
    for name in [
        "FixedLengthStream",
        "HTMLRewriter",
        "IdentityTransformStream",
        "WebSocket",
        "WebSocketPair",
        "WebSocketRequestResponsePair",
        "caches",
        "navigator",
    ] {
        define_global(name, &to_program(global(name)?)?, name == "navigator");
    }
    let scheduler = Object::new();
    scheduler.define_functions(&[("wait", 2, |call| {
        let timers = timers::promises_object().into();
        let set = get_member!(&timers, "setTimeout");
        let arguments = [call.argument(0), Value::Undefined, call.argument(1)];
        js::call(&set, &timers, &arguments)
    })]);
    define_global("scheduler", &scheduler.into(), true);
    Ok(Object::new().into())
}

/// `internal/workers/fetch`: `fetch`, which is the engine's.
pub fn fetch(_: &Call<'_>) -> Completion {
    set_up();
    let fetch = js::native_method("fetch", 1, |call| promised(start_fetch(call)));
    define_global("fetch", &fetch, true);
    Ok(Object::new().into())
}

fn start_fetch(call: &Call<'_>) -> Completion {
    let request = request::create_from(call)?;
    let cf_of = |value: &Value| {
        Ok(if value.is_nullish() {
            Value::Undefined
        } else {
            get_member!(value, "cf")
        })
    };
    let mut cf = cf_of(call.borrowed(1))?;
    if cf.is_nullish() {
        cf = cf_of(call.borrowed(0))?;
    }
    let arguments = worker::js_sys::Array::of1(&from_request(&request, &cf)?);
    let response = apply(&global("fetch")?, &JsValue::UNDEFINED, &arguments)?;
    listen(&response, to_program)
}

const CRYPTO: &str = "Crypto";

/// What is in the object `crypto`: its `subtle`, once something asks for that.
struct Crypto(OnceCell<Value>);

fn this_crypto<'c>(call: &'c Call<'_>) -> Completion<&'c Crypto> {
    js::host_data(call.this).ok_or_else(|| crate::common::invalid_this(CRYPTO))
}

/// `internal/workers/crypto`: Web Crypto, which is the engine's.
pub fn crypto(_: &Call<'_>) -> Completion {
    set_up();
    let (class, prototype) = js::native_class(CRYPTO, 0, None, |call| {
        needs_new(call, CRYPTO)?;
        Err(crate::common::illegal_constructor())
    })?;
    prototype.define_accessor(
        "subtle",
        |call| {
            let own = this_crypto(call)?;
            if let Some(known) = own.0.get() {
                return Ok(known.clone());
            }
            let subtle = to_program(get(&global("crypto")?, "subtle")?)?;
            Ok(own.0.get_or_init(|| subtle).clone())
        },
        None,
        Attributes::HIDDEN,
    );
    prototype.define_methods(&[
        ("getRandomValues", 1, |call| {
            this_crypto(call)?;
            // The engine fills a copy, or says what's wrong with it.
            let array = call.argument(0);
            let filled = invoke(&global("crypto")?, "getRandomValues", &[to_engine(&array)?])?;
            let filled = read_bytes(&filled);
            js::with_bytes_mut(&array, |bytes| bytes.copy_from_slice(&filled));
            Ok(array)
        }),
        ("randomUUID", 0, |call| {
            this_crypto(call)?;
            to_program(invoke(&global("crypto")?, "randomUUID", &[])?)
        }),
    ]);
    crate::common::name_interface(&prototype, CRYPTO);
    define_global(CRYPTO, &class.into(), false);
    let crypto = js::host_object(&prototype.into(), Box::new(Crypto(OnceCell::new())));
    define_global("crypto", &crypto.into(), true);
    Ok(Object::new().into())
}

/// `cloudflare:workers`, which is the engine's.
pub fn module(_: &Call<'_>) -> Completion {
    set_up();
    let exports = Object::new();
    for name in [
        "DurableObject",
        "RpcTarget",
        "WorkerEntrypoint",
        "WorkflowEntrypoint",
    ] {
        exports.define_value(name, classes::exported(name), Attributes::ALL);
    }
    let own = cloudflare_workers();
    exports.define_value("env", bindings()?, Attributes::ALL);
    // Not yet all of them are there, as those of the entry come last.
    let later = proxy::create(&get(&own, "exports")?, false)?;
    exports.define_value("exports", later, Attributes::ALL);
    for name in ["RpcStub", "waitUntil"] {
        exports.define_value(name, to_program(get(&own, name)?)?, Attributes::ALL);
    }
    Ok(exports.into())
}

/// `internal/workers/entry`: `start(worker)`, which a module that trioxide adds to the program calls
/// with the exports of its entry.
pub fn entry(_: &Call<'_>) -> Completion {
    set_up();
    let exports = Object::new();
    exports.define_functions(&[("start", 1, |call| {
        WORKER.set(call.argument(0));
        Ok(Value::Undefined)
    })]);
    Ok(exports.into())
}

const HANDLERS: [&str; 9] = [
    "connect",
    "email",
    "fetch",
    "queue",
    "scheduled",
    "tail",
    "tailStream",
    "test",
    "trace",
];

/// What the program's entry exports, for the engine: an object with a class or handlers for each
/// name.
pub(super) fn exported() -> Completion<JsValue> {
    let worker = WORKER.with_borrow(Clone::clone);
    let exports = engine::object(&[]);
    for name in js::object_names(&worker)? {
        let value = from_export(&js::get_v(&worker, &(&name).into())?)?;
        engine::set_text(&exports, &name, &value);
    }
    Ok(exports)
}

fn from_export(value: &Value) -> Completion<JsValue> {
    if is_function(value) {
        let class = value.clone();
        return classes::from_class(value, move |arguments| {
            let context = arguments.into_iter().next().unwrap_or_default();
            classes::construct(&class, &[to_program(context)?, bindings()?])
        });
    }
    if value.as_object().is_none() {
        return to_engine(value);
    }
    let own = engine::object(&[]);
    for kind in HANDLERS {
        if is_function(&js::get_v(value, &kind.into())?) {
            let object = value.clone();
            let handler = engine::function(move |_, arguments| {
                let handler = js::get_v(&object, &kind.into())?;
                let event = to_program(arguments.get(0))?;
                let context = to_program(arguments.get(2))?;
                to_engine(&js::call(
                    &handler,
                    &object,
                    &[event, bindings()?, context],
                )?)
            });
            engine::set(&own, kind, &handler);
        }
    }
    Ok(own)
}
