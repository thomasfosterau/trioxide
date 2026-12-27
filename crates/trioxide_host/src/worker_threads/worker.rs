//! `Worker`.

use std::cell::Cell;

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, Face, Header, Instance, JsString, Object,
    Symbol, Value, ValueLink,
};

use super::{
    environment_data, not_implemented,
    threads::{self, News},
};
use crate::{
    access::{call, get, is, put},
    common::{closure, made_by, needs_new, object, process},
    errors::{check_array, check_string, invalid_type},
    events, file_url,
    hidden::faced,
    mailbox, messaging, optional, path,
    performance::utilization,
};

/// How long a worker that was terminated may take to notice, in milliseconds.
const PATIENCE: u64 = 100;

const LIMITS: [(&str, f64); 4] = [
    ("maxYoungGenerationSizeMb", -1.0),
    ("maxOldGenerationSizeMb", -1.0),
    ("codeRangeSizeMb", -1.0),
    ("stackSizeMb", 4.0),
];

thread_local! {
    static STATE: js::PrivateName = js::PrivateName::new("state");
}

/// What a `Worker` keeps for itself.
struct State {
    header: Header,
    face: Face,
    /// `None` once it has ended.
    thread: Cell<Option<u32>>,
    port: ValueLink,
    name: JsString,
    limits: ValueLink,
    is_referenced: Cell<bool>,
    is_online: Cell<bool>,
    /// The streams of what it writes, if the program names them.
    stdout: ValueLink,
    stderr: ValueLink,
    /// Whether the program asked for them.
    keeps_stdout: bool,
    keeps_stderr: bool,
}

faced!(
    State,
    STATES,
    [port, limits, stdout, stderr],
    |_this, _links| {}
);

fn state_of(value: &Value) -> Completion<Instance<State>> {
    let own = value.as_object();
    own.and_then(|it| STATE.with(|name| it.private_field(name)))
        .and_then(|state| js::instance_behind(&state))
        .ok_or_else(|| js::type_error("Illegal invocation"))
}

fn path_of(filename: &Value) -> Completion<JsString> {
    if file_url::is_url(filename)? {
        return js::to_string(&file_url::path_of(filename)?);
    }
    let Value::String(text) = filename else {
        let expected = "of type string or an instance of URL";
        return Err(invalid_type("filename", expected, filename));
    };
    let name = text.to_string();
    let is_relative = ["./", "../", ".\\", "..\\"]
        .iter()
        .any(|it| name.starts_with(it));
    if !is_relative && !std::path::Path::new(&name).is_absolute() {
        let json = js::host_global_at(js::site!("JSON"))?;
        let shown = js::to_string(&call!(&json, "stringify", filename.clone()))?;
        let message = format!(
            "The worker script or module filename must be an absolute path or a relative path \
             starting with './' or '../'. Received {shown}"
        );
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_WORKER_PATH",
            &message,
        ));
    }
    path::resolved(std::slice::from_ref(filename))
}

/// The variables of the environment that a worker starts with.
fn environment_of(given: &Value) -> Completion<Object> {
    let shared = js::shared_symbol("nodejs.worker_threads.SHARE_ENV");
    if js::is_strictly_equal(given, &Value::from(shared)) {
        let message = "The threads of a compiled program can't share process.env";
        return Err(not_implemented(message));
    }
    let own = Object::new();
    if given.is_nullish() {
        js::copy_data_properties(&own, &get!(&process()?, "env"), &[])?;
        return Ok(own);
    }
    if !crate::common::is_object(given) {
        let expected = "of type object or one of undefined, null, or worker_threads.SHARE_ENV";
        return Err(invalid_type("options.env", expected, given));
    }
    let all = Object::new();
    js::copy_data_properties(&all, given, &[])?;
    for key in all.own_property_keys()? {
        if !matches!(key, js::PropertyKey::Symbol(_)) {
            let value = js::to_string(&js::get_v(&Value::from(&all), &key)?)?;
            own.define_value(key, value, Attributes::ALL);
        }
    }
    Ok(own)
}

/// Only what the program asked for: nothing enforces these.
fn limits_of(given: &Value) -> Completion<Object> {
    let own = Object::new();
    for (name, default) in LIMITS {
        let asked = if crate::common::is_object(given) {
            crate::common::get(given, name)?
        } else {
            Value::Undefined
        };
        let limit = match asked {
            Value::Number(_) => asked,
            _ => default.into(),
        };
        own.define_value(name, limit, Attributes::ALL);
    }
    Ok(own)
}

fn arguments_of(options: &Value) -> Completion<Vec<Value>> {
    let command = get!(options, "execArgv");
    if js::to_boolean(&command) {
        check_array(&command, "options.execArgv")?;
    }
    let given = get!(options, "argv");
    if !js::to_boolean(&given) {
        return Ok(Vec::new());
    }
    check_array(&given, "options.argv")?;
    let given = js::create_list_from_array_like(&given)?;
    // As `String` does, which takes Symbols too.
    let string = js::host_global_at(js::site!("String"))?;
    let texts = given.into_iter();
    texts
        .map(|it| js::call(&string, &Value::Undefined, &[it]))
        .collect()
}

fn output_stream() -> Completion {
    let create = optional::part(&"worker/stdio".into());
    if create.is_undefined() {
        return Ok(create);
    }
    js::call(&create, &Value::Undefined, &[])
}

/// Makes the port to a worker, whose messages the `Worker` emits, and returns it with the mailboxes
/// that are the worker's.
fn open_port(worker: &Value) -> Completion<(Value, [Value; 2])> {
    let (own, far) = (mailbox::create(), mailbox::create());
    let port = messaging::create_port(own, far)?;
    for kind in ["message", "messageerror"] {
        let listener = closure("", [worker, &kind.into()], |call| {
            let [worker, kind] = call.values();
            Ok(call!(worker, "emit", kind.clone(), call.argument(0)))
        });
        call!(&port, "on", kind, listener);
    }
    call!(&port, "unref");
    Ok((port, [far.into(), own.into()]))
}

/// As in Node, the port holds the program up too once something listens to it.
fn reference_port(worker: &Value) -> Completion<()> {
    fn hear(call: &Call<'_>, name: &'static str) -> Completion {
        let [worker] = call.values();
        if js::is_text(call.borrowed(0), "message") {
            let port = state_of(worker)?.port.get();
            let count = call!(worker, "listenerCount", "message");
            if !port.is_undefined() && js::is_strictly_equal(&count, 0.0) {
                js::call(&crate::common::get(&port, name)?, &port, &[])?;
            }
        }
        Ok(Value::Undefined)
    }
    let listener = closure("", [worker], |call| hear(call, "ref"));
    call!(worker, "on", "newListener", listener);
    let listener = closure("", [worker], |call| hear(call, "unref"));
    call!(worker, "on", "removeListener", listener);
    Ok(())
}

fn make_performance(worker: &Value) -> Object {
    let method = closure("eventLoopUtilization", [worker], |call| {
        let [worker] = call.values();
        let state = state_of(worker)?;
        let thread = state.thread.get().filter(|_| state.is_online.get());
        let load = thread.and_then(threads::load);
        utilization(load, call.borrowed(0), call.borrowed(1))
    });
    object([("eventLoopUtilization", method)])
}

/// `new Worker(filename, options)`.
fn construct(call: &Call<'_>) -> Completion {
    needs_new(call, "Worker")?;
    let worker = made_by(call, call.function)?;
    events::start(&worker, &Value::Undefined)?;
    let filename = call.borrowed(0);
    let options = match call.borrowed(1) {
        Value::Undefined => Object::new().into(),
        options => options.clone(),
    };
    let arguments = arguments_of(&options)?;
    let is_data = file_url::is_url(filename)? && js::is_text(&get!(filename, "protocol"), "data:");
    if is!(&options, "eval") || is_data {
        let message =
            "A worker of a compiled program can't run source text, only a module of the program";
        return Err(not_implemented(message));
    }
    if is!(&options, "stdin") {
        let message = "Workers of compiled programs have no process.stdin";
        return Err(not_implemented(message));
    }
    let path = path_of(filename)?;
    let environment = environment_of(&get!(&options, "env"))?;
    let name = get!(&options, "name");
    let name = if js::to_boolean(&name) {
        check_string(&name, "options.name")?;
        js::to_string(&call!(&name, "trim"))?
    } else {
        "".into()
    };
    let limits = Value::from(limits_of(&get!(&options, "resourceLimits"))?);
    // Cloned first, since that may throw.
    let content = object([
        ("workerData", get!(&options, "workerData")),
        ("environmentData", environment_data()?),
    ]);
    let transfer = match get!(&options, "transferList") {
        Value::Undefined => Vec::new(),
        list => js::iterable_to_list(&list, "options.transferList")?,
    };
    let (data, moved) = js::structured_clone(&content.into(), &transfer, None)?;
    let (port, mailboxes) = open_port(&worker)?;
    let state = Instance::new(State {
        name: name.clone(),
        keeps_stdout: is!(&options, "stdout"),
        keeps_stderr: is!(&options, "stderr"),
        header: Header::default(),
        face: Face::default(),
        thread: Cell::default(),
        port: ValueLink::default(),
        limits: ValueLink::default(),
        is_referenced: Cell::default(),
        is_online: Cell::default(),
        stdout: ValueLink::default(),
        stderr: ValueLink::default(),
    });
    state.link_value(|it| &it.port, port);
    state.link_value(|it| &it.limits, limits.clone());
    if let Some(worker) = worker.as_object() {
        STATE.with(|name| worker.set_private_field(name, js::face(&state).into()));
    }
    reference_port(&worker)?;
    state.link_value(|it| &it.stdout, output_stream()?);
    state.link_value(|it| &it.stderr, output_stream()?);
    let start = Object::new();
    js::copy_data_properties(&start, &data, &[])?;
    let ports = js::create_array_from_list(messaging::ports_to_send(moved)?);
    let given: [(&str, Value); 7] = [
        ("ports", ports.into()),
        ("path", path.clone().into()),
        ("argv", js::create_array_from_list(arguments).into()),
        ("env", environment.into()),
        ("name", name.into()),
        ("resourceLimits", limits),
        ("port", js::create_array_from_list(mailboxes).into()),
    ];
    for (name, value) in given {
        start.define_value(name, value, Attributes::ALL);
    }
    let thread = threads::start(path.to_string(), &start.into(), &worker)?;
    state.thread.set(Some(thread));
    put!(&worker, "performance", make_performance(&worker));
    call!(&worker, "ref");
    Ok(worker)
}

/// Tells the program what a worker did.
pub(super) fn hear(worker: &Value, news: News) -> Completion<()> {
    let state = state_of(worker)?;
    if state.thread.get().is_none() {
        return Ok(());
    }
    match news {
        News::Online => {
            state.is_online.set(true);
            call!(worker, "emit", "online");
        }
        News::Output { is_error, text } => {
            let (is_kept, readable) = if is_error {
                (state.keeps_stderr, state.stderr.get())
            } else {
                (state.keeps_stdout, state.stdout.get())
            };
            let text = Value::from(text);
            if !is_kept {
                let process = process()?;
                let stream = if is_error {
                    get!(&process, "stderr")
                } else {
                    get!(&process, "stdout")
                };
                call!(&stream, "write", text.clone());
            }
            if !readable.is_undefined() {
                call!(&readable, "push", text);
            }
        }
        News::Error(error) => {
            call!(worker, "emit", "error", error);
        }
        News::Exit(code) => end(worker, &state, code)?,
    }
    Ok(())
}

fn end(worker: &Value, state: &Instance<State>, code: i32) -> Completion<()> {
    call!(worker, "unref");
    state.thread.set(None);
    state.is_online.set(false);
    let port = state.port.get();
    call!(&port, "close");
    state.link_value(|it| &it.port, Value::Undefined);
    for stream in [state.stdout.get(), state.stderr.get()] {
        if !stream.is_undefined() {
            call!(&stream, "push", Value::Null);
        }
    }
    call!(worker, "emit", "exit", code);
    call!(worker, "removeAllListeners");
    Ok(())
}

/// `worker.terminate()`.
fn terminate(call: &Call<'_>) -> Completion {
    let worker = call.this;
    let state = state_of(worker)?;
    let outcome = js::Deferred::new();
    let Some(thread) = state.thread.get() else {
        outcome.resolve(Value::Undefined);
        return Ok(outcome.promise());
    };
    call!(worker, "ref");
    threads::stop(thread);
    // Code that never returns to the event loop can't be stopped, but nobody hears of it any more.
    let give_up = closure("", [worker], |call| {
        let [worker] = call.values();
        let state = state_of(worker)?;
        if state.thread.get().is_some() {
            end(worker, &state, 1)?;
        }
        Ok(Value::Undefined)
    });
    let patience = js::set_host_timer(give_up, PATIENCE);
    let promise = outcome.promise();
    let done = closure("", [&patience, &promise], |call| {
        let [patience, promise] = call.values();
        js::clear_host_timer(patience);
        js::Deferred::of(promise).resolve(call.argument(0));
        Ok(Value::Undefined)
    });
    call!(worker, "once", "exit", done);
    Ok(promise)
}

fn refer(call: &Call<'_>, is_referenced: bool) -> Completion {
    let state = state_of(call.this)?;
    if state.thread.get().is_some() && state.is_referenced.replace(is_referenced) != is_referenced {
        js::keep_running(is_referenced);
    }
    let port = state.port.get();
    if port.is_undefined() {
        return Ok(Value::Undefined);
    }
    if is_referenced {
        call!(&port, "ref");
    } else {
        call!(&port, "unref");
    }
    Ok(Value::Undefined)
}

fn stream(own: &Value, api: &str) -> Completion {
    if own.is_undefined() {
        return optional::required_part(&"worker/stdio".into(), api);
    }
    Ok(own.clone())
}

fn define_getters(prototype: &Object) {
    let getters: [(&str, js::Code); 6] = [
        ("threadId", |call| {
            let thread = state_of(call.this)?.thread.get();
            Ok(thread.map_or_else(|| (-1).into(), Value::from))
        }),
        ("threadName", |call| {
            let state = state_of(call.this)?;
            let name = state.thread.get().map(|_| state.name.clone());
            Ok(name.map_or(Value::Null, Value::from))
        }),
        ("stdin", |_| Ok(Value::Null)),
        ("stdout", |call| {
            stream(state_of(call.this)?.stdout.peek(), "worker.stdout")
        }),
        ("stderr", |call| {
            stream(state_of(call.this)?.stderr.peek(), "worker.stderr")
        }),
        ("resourceLimits", |call| {
            let state = state_of(call.this)?;
            let limits = Object::new();
            if state.thread.get().is_some() {
                js::copy_data_properties(&limits, state.limits.peek(), &[])?;
            }
            Ok(limits.into())
        }),
    ];
    for (name, code) in getters {
        prototype.define_accessor(name, code, None, Attributes::CONFIGURABLE);
    }
}

/// `Worker`.
pub(super) fn make_class() -> Completion<Object> {
    let parent = events::class()?;
    let (class, prototype) = js::native_class("Worker", 1, Some(&parent), construct)?;
    prototype.define_methods(&[
        ("postMessage", 0, |call| {
            let port = state_of(call.this)?.port.get();
            if !port.is_undefined() {
                let method = js::Method::member(&port, js::site!("postMessage"))?;
                method.call(call.arguments, "port.postMessage")?;
            }
            Ok(Value::Undefined)
        }),
        ("terminate", 0, terminate),
    ]);
    prototype.define_symbol_method(Symbol::async_dispose(), 0, |call| {
        let worker = call.this.clone();
        js::async_function_start(|own| async move {
            let ended = js::Method::member(&worker, js::site!("terminate"))?;
            own.await_value(ended.call(&[], "this.terminate")?).await?;
            Ok(Value::Undefined)
        })
    });
    prototype.define_methods(&[
        ("ref", 0, |call| refer(call, true)),
        ("unref", 0, |call| refer(call, false)),
    ]);
    define_getters(&prototype);
    Ok(class)
}
