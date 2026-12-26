//! `$262`: what Test262 expects of a host. This is part of the library that tests are linked with.

use std::{
    cell::OnceCell,
    collections::VecDeque,
    sync::{
        LazyLock, Mutex, MutexGuard, PoisonError,
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    time::{Duration, Instant},
};

use trioxide_ecma as js;

use js::{Call, Completion, Message, Object, PropertyDescriptor, Realm, Value};

/// Gives the current realm its `$262`.
pub fn install() {
    let host = define(Realm::current());
    set(&host, "IsHTMLDDA", html_dda());
}

/// Gives an object a property that can be written and deleted.
fn set(object: &Object, name: &str, value: Value) {
    let descriptor = PropertyDescriptor {
        value: Some(value),
        writable: Some(true),
        configurable: Some(true),
        ..PropertyDescriptor::default()
    };
    let defined = object.define_own_property(&name.into(), descriptor);
    defined.expect("it is ordinary");
}

/// An object as `document.all` is. A thread has only one, so other realms get none.
fn html_dda() -> Value {
    let all = method("IsHTMLDDA", |_| Ok(Value::Null));
    js::emulate_undefined(all.as_object().expect("functions are objects"));
    all
}

/// `%AbstractModuleSource%`. No module that is compiled has a source, so its getter finds none.
const ABSTRACT_MODULE_SOURCE: &str = "(class AbstractModuleSource {
    constructor() { throw new TypeError('AbstractModuleSource is abstract'); }
    get [Symbol.toStringTag]() {}
})";

fn define(realm: Realm) -> Object {
    realm.run(|| {
        let host = Object::new();
        let global = realm.global();
        set(&host, "global", global.clone());
        set(
            &host,
            "createRealm",
            method("createRealm", |_| Ok(define(Realm::new()).into())),
        );
        let source = js::evaluate_script(&ABSTRACT_MODULE_SOURCE.into());
        set(&host, "AbstractModuleSource", source.expect("it is right"));
        set(&host, "detachArrayBuffer", detach_array_buffer(&global));
        set(
            &host,
            "evalScript",
            method("evalScript", |call| match call.argument(0) {
                Value::String(source) => js::evaluate_script(&source),
                other => Ok(other),
            }),
        );
        set(
            &host,
            "gc",
            method("gc", |_| {
                js::collect_garbage();
                Ok(Value::Undefined)
            }),
        );
        let agent = Object::new();
        for (name, code) in AGENT {
            set(&agent, name, method(name, code));
        }
        set(&host, "agent", agent.into());
        let global = global.as_object().expect("it is an object");
        set(global, "$262", (&host).into());
        host
    })
}

fn method(name: &str, code: js::Code) -> Value {
    js::native_function(name, code)
}

/// `DetachArrayBuffer`, by the original `ArrayBuffer.prototype.transfer`.
fn detach_array_buffer(global: &Value) -> Value {
    let find = || -> Completion<[Value; 2]> {
        let constructor = js::get_v(global, &"ArrayBuffer".into())?;
        let prototype = js::get_v(&constructor, &"prototype".into())?;
        let detached = prototype.as_object().and_then(|it| {
            let property = it.get_own_property(&"detached".into()).ok()??;
            match property.value {
                js::PropertyValue::Accessor(getter, _) => Some(getter),
                js::PropertyValue::Data(_) => None,
            }
        });
        let transfer = js::get_v(&prototype, &"transfer".into())?;
        Ok([transfer, detached.unwrap_or_default()])
    };
    let [transfer, detached] = find().unwrap_or_default();
    js::native_closure("detachArrayBuffer", move |call| {
        let buffer = call.argument(0);
        if !js::to_boolean(&js::call(&detached, &buffer, &[])?) {
            js::call(&transfer, &buffer, &[])?;
        }
        Ok(Value::Null)
    })
}

const AGENT: [(&str, js::Code); 8] = [
    ("start", start),
    ("broadcast", broadcast),
    ("getReport", |_| {
        let report = lock(&REPORTS).pop_front();
        Ok(report.map_or(Value::Null, |text| text.as_str().into()))
    }),
    ("receiveBroadcast", receive_broadcast),
    ("report", |call| {
        let text = js::to_string(&call.argument(0))?.to_string();
        lock(&REPORTS).push_back(text);
        Ok(Value::Undefined)
    }),
    ("leaving", |_| {
        js::keep_running(false);
        Ok(Value::Undefined)
    }),
    ("sleep", |call| {
        let time = js::to_number(&call.argument(0))?;
        std::thread::sleep(Duration::from_secs_f64(time.max(0.0) / 1000.0));
        Ok(Value::Undefined)
    }),
    ("monotonicNow", |_| {
        Ok((START.elapsed().as_secs_f64() * 1000.0).into())
    }),
];

/// What agents reported and nothing has read yet.
static REPORTS: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
/// Where the agents wait for a broadcast.
static AGENTS: Mutex<Vec<SyncSender<Message>>> = Mutex::new(Vec::new());
static START: LazyLock<Instant> = LazyLock::new(Instant::now);

thread_local! {
    /// Where broadcasts come to this agent, if it was started by another.
    static BROADCASTS: OnceCell<Receiver<Message>> = const { OnceCell::new() };
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs a script in a new agent.
fn start(call: &Call<'_>) -> Completion {
    let source = js::pack(&js::to_string(&call.argument(0))?.into())?;
    // Without room for messages, sending one waits until the agent takes it.
    let (sender, receiver) = sync_channel(0);
    lock(&AGENTS).push(sender);
    let started = js::start_agent(move || {
        BROADCASTS.with(|own| own.set(receiver)).expect("a new thread");
        install();
        // Until it calls `leaving`, also if it only waits for a promise of `Atomics.waitAsync`.
        js::keep_running(true);
        js::evaluate_script(&js::to_string(&source.unpack()?)?)
    });
    started.expect("a thread can be started");
    Ok(Value::Undefined)
}

/// Sends a `SharedArrayBuffer` and a number to all agents, and returns once they have it.
fn broadcast(call: &Call<'_>) -> Completion {
    let agents = lock(&AGENTS).clone();
    for agent in agents {
        let message = js::create_array_from_list([call.argument(0), call.argument(1)]);
        // One that has ended doesn't need it.
        let _ = agent.send(js::pack(&message.into())?);
    }
    Ok(Value::Undefined)
}

fn receive_broadcast(call: &Call<'_>) -> Completion {
    let message = BROADCASTS.with(|own| own.get().and_then(|it| it.recv().ok()));
    let message = message.ok_or_else(|| js::type_error("nothing broadcasts to this agent"))?;
    let message = message.unpack()?;
    let argument = |index: &str| js::get_v(&message, &index.into());
    js::call(&call.argument(0), &Value::Undefined, &[argument("0")?, argument("1")?])
}
