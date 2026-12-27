//! The first process of a `node:cluster`, which starts the others.

use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
};

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Value};

use super::{class, emitter, internal, send, servers};
use crate::{
    access::{call, get, is, put},
    child_process::start_module,
    common::{closure, is_function, object, process},
    events,
};

/// Whether the workers share a socket or get connections one after the other.
const SHARED: u32 = 1;
const ROUND_ROBIN: u32 = 2;

struct Primary {
    cluster: Value,
    /// Hears when the last worker is gone.
    intercom: Value,
    last_id: Cell<u32>,
    /// It can't change once it's used.
    policy: RefCell<Option<Value>>,
}

thread_local!(static PRIMARY: OnceCell<Rc<Primary>> = const { OnceCell::new() });

fn primary() -> Completion<Rc<Primary>> {
    let own = PRIMARY.with(|own| own.get().cloned());
    own.ok_or_else(|| js::type_error("This process isn't the first of a cluster"))
}

/// Whether connections go to the workers one after the other.
pub(super) fn is_round_robin() -> Completion<bool> {
    let primary = primary()?;
    let policy = primary.policy.borrow();
    let policy = policy.as_ref();
    Ok(policy.is_some_and(|policy| js::is_strictly_equal(policy, f64::from(ROUND_ROBIN))))
}

pub(super) fn set_up(cluster: &Value) -> Completion<()> {
    let env = get!(&process()?, "env");
    let is_none = js::is_text(&get!(&env, "NODE_CLUSTER_SCHED_POLICY"), "none");
    put!(cluster, "isWorker", false);
    put!(cluster, "isMaster", true);
    put!(cluster, "isPrimary", true);
    let (worker, prototype) = class()?;
    put!(cluster, "Worker", &worker);
    put!(cluster, "workers", Object::new());
    put!(cluster, "settings", Object::new());
    put!(cluster, "SCHED_NONE", SHARED);
    put!(cluster, "SCHED_RR", ROUND_ROBIN);
    let policy = if is_none { SHARED } else { ROUND_ROBIN };
    put!(cluster, "schedulingPolicy", policy);
    let set_up = js::native_method("setupPrimary", 1, |call| {
        configure(call.borrowed(0))?;
        Ok(Value::Undefined)
    });
    put!(cluster, "setupPrimary", set_up.clone());
    put!(cluster, "setupMaster", set_up);
    put!(cluster, "fork", js::native_method("", 1, fork));
    put!(cluster, "disconnect", js::native_method("", 1, disconnect));

    prototype.define_functions(&[
        ("disconnect", 0, |call| {
            let worker = call.this;
            put!(worker, "exitedAfterDisconnect", true);
            tell(
                worker,
                &object([("act", "disconnect".into())]),
                Value::Undefined,
            )?;
            servers::remove_worker(worker)?;
            remove_worker(worker)?;
            Ok(worker.clone())
        }),
        ("destroy", 1, |call| {
            let signal = match call.argument(0) {
                signal if js::to_boolean(&signal) => signal,
                _ => "SIGTERM".into(),
            };
            call!(&get!(call.this, "process"), "kill", signal);
            Ok(Value::Undefined)
        }),
    ]);
    let intercom = Value::from(Object::create(Some(emitter()?)));
    events::start(&intercom, &Value::Undefined)?;
    let own = Primary {
        cluster: cluster.clone(),
        intercom,
        last_id: Cell::new(0),
        policy: RefCell::default(),
    };
    PRIMARY.with(|primary| {
        primary.get_or_init(|| Rc::new(own));
    });
    Ok(())
}

/// Sends a worker a message.
pub(super) fn tell(worker: &Value, message: &Object, handle: Value) -> Completion {
    send(&get!(worker, "process"), message, handle, Value::Undefined)
}

/// `setupPrimary(options)`.
fn configure(options: &Value) -> Completion<()> {
    let primary = primary()?;
    let cluster = &primary.cluster;
    let process = process()?;
    let argv = get!(&process, "argv");
    let settings = object([
        ("args", call!(&argv, "slice", 2)),
        ("exec", js::get_element_at(&argv, 1)?),
        ("execArgv", get!(&process, "execArgv")),
        ("silent", false.into()),
    ]);
    js::copy_data_properties(&settings, &get!(cluster, "settings"), &[])?;
    js::copy_data_properties(&settings, options, &[])?;
    let settings = Value::from(settings);
    put!(cluster, "settings", settings.clone());
    let own = cluster.clone();
    js::next_tick(move || Ok(call!(&own, "emit", "setup", settings)));
    if primary.policy.borrow().is_some() {
        return Ok(());
    }
    let policy = get!(cluster, "schedulingPolicy");
    primary.policy.replace(Some(policy.clone()));
    let is_known = |known: u32| js::is_strictly_equal(&policy, f64::from(known));
    if is_known(SHARED) || is_known(ROUND_ROBIN) {
        return Ok(());
    }
    let message = format!("Bad cluster.schedulingPolicy: {}", js::to_string(&policy)?);
    let error = js::error_object(ErrorKind::Error, &message);
    error.define_value("code", "ERR_INTERNAL_ASSERTION", Attributes::ALL);
    Err(js::Throw::new(error.into()))
}

fn remove_worker(worker: &Value) -> Completion<()> {
    let primary = primary()?;
    let workers = get!(&primary.cluster, "workers");
    let id = js::to_string(&get!(worker, "id"))?;
    js::delete_property(&workers, &(&id).into())?;
    let mut left = js::enumerate_object_properties(&workers)?;
    if left.step_value()?.is_none() {
        call!(&primary.intercom, "emit", "disconnect");
    }
    Ok(())
}

/// Emits an event of a worker, there and on the cluster.
fn emit(worker: &Value, event: &str, arguments: &[Value]) -> Completion<()> {
    let mut given = vec![event.into()];
    given.extend_from_slice(arguments);
    js::Method::member(worker, js::site!("emit"))?.call(&given, "worker.emit")?;
    given.insert(1, worker.clone());
    let cluster = &primary()?.cluster;
    js::Method::member(cluster, js::site!("emit"))?.call(&given, "cluster.emit")?;
    Ok(())
}

fn settle_reason(worker: &Value) -> Completion<()> {
    let was_asked = is!(worker, "exitedAfterDisconnect");
    put!(worker, "exitedAfterDisconnect", was_asked);
    Ok(())
}

/// `cluster.fork(env)`.
fn fork(call: &Call<'_>) -> Completion {
    let primary = primary()?;
    let cluster = &primary.cluster;
    call!(cluster, "setupPrimary");
    let id = primary.last_id.get() + 1;
    primary.last_id.set(id);
    let settings = get!(cluster, "settings");
    let env = Object::new();
    js::copy_data_properties(&env, &get!(&process()?, "env"), &[])?;
    js::copy_data_properties(&env, call.borrowed(0), &[])?;
    env.define_value("NODE_UNIQUE_ID", id.to_string(), Attributes::ALL);
    let flags = js::create_list_from_array_like(&get!(&settings, "execArgv"))?;
    let options = object([
        ("cwd", get!(&settings, "cwd")),
        ("env", env.into()),
        ("serialization", get!(&settings, "serialization")),
        ("silent", get!(&settings, "silent")),
        ("windowsHide", get!(&settings, "windowsHide")),
        ("execArgv", js::create_array_from_list(flags).into()),
        ("stdio", get!(&settings, "stdio")),
        ("gid", get!(&settings, "gid")),
        ("uid", get!(&settings, "uid")),
    ]);
    let (file, arguments) = (get!(&settings, "exec"), get!(&settings, "args"));
    let child = start_module(&file, &arguments, &options.into())?;
    let options = object([("id", id.into()), ("process", child.clone())]);
    let worker = js::evaluate_new(&class()?.0.into(), &[options.into()], "Worker")?;
    listen_to(&worker, &child)?;
    let own = worker.clone();
    js::next_tick(move || Ok(call!(&self::primary()?.cluster, "emit", "fork", own)));
    let workers = get!(cluster, "workers");
    js::put_value(&workers, &id.to_string().as_str().into(), worker.clone())?;
    Ok(worker)
}

fn listen_to(worker: &Value, child: &Value) -> Completion<()> {
    let on_message = js::native_method("", 2, |call| {
        let cluster = &primary()?.cluster;
        let (message, handle) = (call.argument(0), call.argument(1));
        call!(
            cluster,
            "emit",
            "message",
            call.this.clone(),
            message,
            handle
        );
        Ok(Value::Undefined)
    });
    call!(worker, "on", "message", on_message);
    let on_exit = closure("", [worker], |call| {
        let [worker] = call.values();
        // Until it has disconnected the program may still want it.
        if !js::to_boolean(&call!(worker, "isConnected")) {
            servers::remove_worker(worker)?;
            remove_worker(worker)?;
        }
        settle_reason(worker)?;
        put!(worker, "state", "dead");
        emit(worker, "exit", &[call.argument(0), call.argument(1)])?;
        Ok(Value::Undefined)
    });
    call!(child, "once", "exit", on_exit);
    let on_disconnect = closure("", [worker], |call| {
        let [worker] = call.values();
        servers::remove_worker(worker)?;
        if js::to_boolean(&call!(worker, "isDead")) {
            remove_worker(worker)?;
        }
        settle_reason(worker)?;
        put!(worker, "state", "disconnected");
        emit(worker, "disconnect", &[])?;
        Ok(Value::Undefined)
    });
    call!(child, "once", "disconnect", on_disconnect);
    let on_request = js::native_method("", 2, on_request);
    call!(
        child,
        "on",
        "internalMessage",
        internal(worker, &on_request)
    );
    Ok(())
}

/// Does what a worker asks for.
fn on_request(call: &Call<'_>) -> Completion {
    let (worker, message) = (call.this, call.borrowed(0));
    let Value::String(act) = get!(message, "act") else {
        return Ok(Value::Undefined);
    };
    match act.to_string().as_str() {
        "close" => servers::leave(worker, &get!(message, "key"))?,
        "exitedAfterDisconnect" => {
            put!(worker, "exitedAfterDisconnect", true);
            let answer = object([("ack", get!(message, "seq"))]);
            tell(worker, &answer, Value::Undefined)?;
        }
        "listening" => {
            put!(worker, "state", "listening");
            let address = object([
                ("addressType", get!(message, "addressType")),
                ("address", get!(message, "address")),
                ("port", get!(message, "port")),
                ("fd", get!(message, "fd")),
            ]);
            emit(worker, "listening", &[address.into()])?;
        }
        "online" => {
            put!(worker, "state", "online");
            emit(worker, "online", &[])?;
        }
        "queryServer" if !is!(worker, "exitedAfterDisconnect") => servers::find(worker, message)?,
        _ => {}
    }
    Ok(Value::Undefined)
}

/// `cluster.disconnect(callback)`.
fn disconnect(call: &Call<'_>) -> Completion {
    let primary = primary()?;
    let workers = get!(&primary.cluster, "workers");
    let mut names = js::enumerate_object_properties(&workers)?;
    let mut all = Vec::new();
    while let Some(name) = names.step_value()? {
        all.push(js::get_element(&workers, &name)?);
    }
    if all.is_empty() {
        let intercom = primary.intercom.clone();
        js::next_tick(move || Ok(call!(&intercom, "emit", "disconnect")));
    }
    for worker in all {
        if js::to_boolean(&call!(&worker, "isConnected")) {
            call!(&worker, "disconnect");
        }
    }
    let callback = call.argument(0);
    if is_function(&callback) {
        call!(&primary.intercom, "once", "disconnect", callback);
    }
    Ok(Value::Undefined)
}
