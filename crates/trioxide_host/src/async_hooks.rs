//! `node:async_hooks`: `AsyncLocalStorage` and `AsyncResource`, the ids of asynchronous operations
//! and the hooks that hear of them.
//!
//! The runtime tells of its own operations and of promises, but only in programs that name what
//! needs that ([`hooks`]). `AsyncResource` tells of those of programs.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use trioxide_ecma::{
    self as js, AsyncHooks, AsyncOperation, Attributes, Call, Completion, ErrorKind, Method,
    Object, PropertyKey, Symbol, Value,
};

use crate::{
    common::{closure, is_function, needs_new, object, process},
    errors::{check_function, check_string},
    warning::deprecated,
};

/// The Symbols of the properties that Node has for this too.
struct Names {
    context: PropertyKey,
    id: PropertyKey,
    trigger: PropertyKey,
    /// Of a hook: its callbacks, in the order of [`EVENTS`].
    callbacks: [PropertyKey; 5],
}

const EVENTS: [&str; 5] = ["init", "before", "after", "destroy", "promiseResolve"];
const INIT: usize = 0;
const BEFORE: usize = 1;
const AFTER: usize = 2;
const DESTROY: usize = 3;
const PROMISE_RESOLVE: usize = 4;

/// What runs now, and the hooks.
struct State {
    names: Names,
    last_id: Cell<f64>,
    /// The operations that run now, the innermost last.
    stack: RefCell<Vec<AsyncOperation>>,
    /// The enabled hooks: a new list for each change, as hooks may change it while they are called.
    hooks: RefCell<Rc<[Value]>>,
    /// Tells of the promises and resources that nothing can reach any more, once a hook asks for
    /// that: a `FinalizationRegistry`.
    collected: RefCell<Option<Value>>,
    is_told: Cell<bool>,
}

thread_local! {
    static STATE: Rc<State> = Rc::new(State::new());
}

impl State {
    fn new() -> Self {
        let symbol = |name: &str| PropertyKey::Symbol(Symbol::new(Some(name.into())));
        Self {
            names: Names {
                context: symbol("context_frame"),
                id: symbol("async_id_symbol"),
                trigger: symbol("trigger_async_id_symbol"),
                callbacks: ["init", "before", "after", "destroy", "promise_resolve"].map(symbol),
            },
            last_id: Cell::new(1.0),
            stack: RefCell::default(),
            hooks: RefCell::new(Rc::new([])),
            collected: RefCell::default(),
            is_told: Cell::default(),
        }
    }

    fn next_id(&self) -> f64 {
        let id = self.last_id.get() + 1.0;
        self.last_id.set(id);
        id
    }

    /// What runs now: its id and what caused it.
    fn executing(&self) -> (f64, f64) {
        match self.stack.borrow().last() {
            Some(operation) => (operation.id, operation.trigger),
            // Without hooks, all but resources seems to be the program's start.
            None if self.is_told.get() => (0.0, 0.0),
            None => (1.0, 0.0),
        }
    }

    fn emit(&self, event: usize, arguments: &[Value]) {
        let hooks = self.hooks.borrow().clone();
        for hook in &*hooks {
            let call = || -> Completion<()> {
                let callback = js::get_v(hook, &self.names.callbacks[event])?;
                if is_function(&callback) {
                    js::call(&callback, hook, arguments)?;
                }
                Ok(())
            };
            if let Err(error) = call() {
                end_after(error.value());
            }
        }
    }

    fn push(&self, operation: &AsyncOperation) {
        self.stack.borrow_mut().push(operation.clone());
        self.emit(BEFORE, &[operation.id.into()]);
    }

    fn pop(&self, id: f64) {
        self.emit(AFTER, &[id.into()]);
        let is_innermost = self.executing().0.to_bits() == id.to_bits();
        let operation = is_innermost.then(|| self.stack.borrow_mut().pop());
        drop(operation);
    }

    /// The ids of a promise. The hooks may have missed how it began.
    fn of_promise(&self, promise: &Object, parent: Option<&Object>) -> AsyncOperation {
        let resource = Value::from(promise);
        let number = |key| match js::get_v(&resource, key) {
            Ok(Value::Number(own)) => Some(own.get()),
            _ => None,
        };
        if let (Some(id), Some(trigger)) = (number(&self.names.id), number(&self.names.trigger)) {
            return AsyncOperation {
                id,
                trigger,
                resource,
            };
        }
        let trigger = match parent {
            Some(parent) => self.of_promise(parent, None).id,
            None => self.executing().0,
        };
        let id = self.next_id();
        self.set_ids(promise, id, trigger);
        AsyncOperation {
            id,
            trigger,
            resource,
        }
    }

    fn set_ids(&self, object: &Object, id: f64, trigger: f64) {
        object.define_value(self.names.id.clone(), id, Attributes::ALL);
        object.define_value(self.names.trigger.clone(), trigger, Attributes::ALL);
    }

    /// Has the end of an operation told once nothing can reach its object.
    fn collect(&self, object: &Value, id: f64) -> Completion<()> {
        let collected = self.collected.borrow().clone();
        if let Some(collected) = collected {
            let register = Method::member(&collected, js::site!("register"))?;
            register.call(&[object.clone(), id.into(), object.clone()], "register")?;
        }
        Ok(())
    }
}

fn state() -> Rc<State> {
    STATE.with(Rc::clone)
}

/// Ends the program with an error of a hook, from which nothing can go on.
#[cold]
fn end_after(error: &Value) {
    let end = || {
        let stack = match error {
            Value::Object(_) => js::get_v_at(error, js::site!("stack"))?,
            _ => Value::Undefined,
        };
        let text = if stack.is_nullish() {
            format!("Error: {}", js::to_string(error)?)
        } else {
            js::to_string(&stack)?.to_string()
        };
        let process = process()?;
        let stream = js::get_v_at(&process, js::site!("stderr"))?;
        crate::common::write_to(&stream, &format!("{text}\n"))?;
        Method::member(&process, js::site!("exit"))?.call(&[1.0.into()], "process.exit")?;
        Ok::<_, js::Throw>(())
    };
    // It is an error in what reports one.
    let _ = end();
}

struct Hooks;

impl AsyncHooks for Hooks {
    fn init(&self, kind: &str, resource: Value) -> AsyncOperation {
        let state = state();
        let resource = match resource {
            Value::Undefined => Object::new().into(),
            resource => resource,
        };
        let operation = AsyncOperation {
            id: state.next_id(),
            trigger: state.executing().0,
            resource,
        };
        let AsyncOperation {
            id,
            trigger,
            resource,
        } = operation.clone();
        state.emit(INIT, &[id.into(), kind.into(), trigger.into(), resource]);
        operation
    }

    fn before(&self, operation: &AsyncOperation) {
        state().push(operation);
    }

    fn after(&self, operation: &AsyncOperation) {
        state().pop(operation.id);
    }

    fn destroy(&self, id: f64) {
        state().emit(DESTROY, &[id.into()]);
    }

    fn thrown(&self) {
        let state = state();
        while !state.stack.borrow().is_empty() {
            state.pop(state.executing().0);
        }
    }

    fn promise_init(&self, promise: &Object, parent: Option<&Object>) {
        let state = state();
        let AsyncOperation {
            id,
            trigger,
            resource,
        } = state.of_promise(promise, parent);
        let arguments = [id.into(), "PROMISE".into(), trigger.into(), resource];
        state.emit(INIT, &arguments);
        let [.., resource] = &arguments;
        // Only a program that replaces the registry's methods has this fail.
        let _ = state.collect(resource, id);
    }

    fn promise_before(&self, promise: &Value) {
        if let Value::Object(promise) = promise {
            let state = state();
            state.push(&state.of_promise(promise, None));
        }
    }

    fn promise_after(&self, promise: &Value) {
        if let Value::Object(promise) = promise {
            let state = state();
            state.pop(state.of_promise(promise, None).id);
        }
    }

    fn promise_settled(&self, promise: &Object) {
        let state = state();
        let id = state.of_promise(promise, None).id;
        state.emit(PROMISE_RESOLVE, &[id.into()]);
    }
}

/// What only programs have that name a function which needs the ids: has the runtime tell of its
/// operations.
pub fn hooks(_: &Call<'_>) -> Completion {
    state().is_told.set(true);
    js::set_async_hooks(&Hooks);
    Ok(Object::new().into())
}

fn change_hooks(hooks: Vec<Value>) -> Completion<()> {
    let own = state();
    let mut has_destroy = false;
    for hook in &hooks {
        has_destroy |= is_function(&js::get_v(hook, &own.names.callbacks[DESTROY])?);
    }
    if has_destroy && own.collected.borrow().is_none() {
        let class = js::host_global_at(js::site!("FinalizationRegistry"))?;
        let destroy = closure("destroy", [], |call| {
            state().emit(DESTROY, &[call.argument(0)]);
            Ok(Value::Undefined)
        });
        let registry = js::evaluate_new(&class, &[destroy], "FinalizationRegistry")?;
        *own.collected.borrow_mut() = Some(registry);
    }
    js::set_hears_promises(!hooks.is_empty());
    let before = own.hooks.replace(hooks.into());
    drop(before);
    Ok(())
}

fn hook_class() -> Completion<Object> {
    let (constructor, prototype) = js::native_class("AsyncHook", 1, None, |call| {
        needs_new(call, "AsyncHook")?;
        let default = js::get_v_at(&call.function.into(), js::site!("prototype"))?;
        let default = default.as_object().cloned().unwrap_or_default();
        let hook = Object::create(Some(js::prototype_for(call, &default)?));
        let state = state();
        for (event, key) in EVENTS.iter().zip(&state.names.callbacks) {
            let callback = js::get_v(call.borrowed(0), &(*event).into())?;
            if !callback.is_undefined() && !is_function(&callback) {
                let message = format!("hook.{event} must be a function");
                let code = "ERR_ASYNC_CALLBACK";
                return Err(js::coded_error(ErrorKind::Type, code, &message));
            }
            hook.define_value(key.clone(), callback, Attributes::ALL);
        }
        Ok(hook.into())
    })?;
    prototype.define_methods(&[
        ("enable", 0, |call| {
            let mut hooks = state().hooks.borrow().to_vec();
            if !hooks
                .iter()
                .any(|own| own.as_object() == call.this.as_object())
            {
                hooks.push(call.this.clone());
                change_hooks(hooks)?;
            }
            Ok(call.this.clone())
        }),
        ("disable", 0, |call| {
            let mut hooks = state().hooks.borrow().to_vec();
            hooks.retain(|own| own.as_object() != call.this.as_object());
            change_hooks(hooks)?;
            Ok(call.this.clone())
        }),
    ]);
    Ok(constructor)
}

fn create_hook(call: &Call<'_>) -> Completion {
    let class = crate::exports!({ hook_class()? });
    js::evaluate_new(&class.into(), &[call.argument(0)], "AsyncHook")
}

fn execution_async_resource() -> Value {
    let innermost = state().stack.borrow().last().cloned();
    match innermost {
        Some(operation) => operation.resource,
        None => crate::exports!({ Object::new() }).into(),
    }
}

/// Calls a function as `Reflect.apply` does, with V8's error.
fn apply(function: &Value, this: &Value, arguments: &[Value]) -> Completion {
    if is_function(function) {
        return js::call(function, this, arguments);
    }
    let kind = match function {
        Value::Object(_) | Value::Null => "an object".to_owned(),
        function => format!("a {}", js::to_string(&js::typeof_operator(function))?),
    };
    let shown = js::describe(function);
    let message = format!(
        "Function.prototype.apply was called on {shown}, which is {kind} and not a function"
    );
    Err(js::type_error(&message))
}

/// The class `AsyncResource` and its prototype.
fn resource_class() -> Completion<Object> {
    let (constructor, prototype) = js::native_class("AsyncResource", 1, None, |call| {
        needs_new(call, "AsyncResource")?;
        let default = js::get_v_at(&resource_constructor()?.into(), js::site!("prototype"))?;
        let default = default.as_object().cloned().unwrap_or_default();
        let resource = Object::create(Some(js::prototype_for(call, &default)?));
        start_resource(&resource, call.borrowed(0), call.borrowed(1))?;
        Ok(resource.into())
    })?;
    constructor.define_methods(&[("bind", 3, |call| {
        let function = call.borrowed(0);
        let mut kind = call.argument(1);
        if !js::to_boolean(&kind) {
            kind = js::get_v_at(function, js::site!("name"))?;
        }
        if !js::to_boolean(&kind) {
            kind = "bound-anonymous-fn".into();
        }
        let class = resource_constructor()?.into();
        let resource = js::evaluate_new(&class, &[kind], "AsyncResource")?;
        let bind = Method::member(&resource, js::site!("bind"))?;
        bind.call(&[function.clone(), call.argument(2)], "bind")
    })]);
    prototype.define_methods(&[
        ("runInAsyncScope", 2, run_in_async_scope),
        ("emitDestroy", 0, |call| {
            let state = state();
            if state.is_told.get() {
                let collected = state.collected.borrow().clone();
                if let Some(collected) = collected {
                    let unregister = Method::member(&collected, js::site!("unregister"))?;
                    unregister.call(std::slice::from_ref(call.this), "unregister")?;
                }
                if let Value::Number(id) = js::get_v(call.this, &state.names.id)? {
                    js::end_operation(id.get());
                }
            }
            Ok(call.this.clone())
        }),
        ("asyncId", 0, |call| js::get_v(call.this, &state().names.id)),
        ("triggerAsyncId", 0, |call| {
            js::get_v(call.this, &state().names.trigger)
        }),
        ("bind", 2, bind),
    ]);
    Ok(constructor)
}

pub(crate) fn resource_constructor() -> Completion<Object> {
    Ok(crate::exports!({ resource_class()? }))
}

/// What `new AsyncResource(type, options)` sets up.
pub(crate) fn start_resource(resource: &Object, kind: &Value, options: &Value) -> Completion<()> {
    let name = check_string(kind, "type")?;
    let state = state();
    let mut trigger = Value::Undefined;
    let mut is_destroyed_by_program = false;
    match options {
        Value::Undefined => {}
        Value::Number(_) => trigger = options.clone(),
        options => {
            trigger = js::get_v_at(options, js::site!("triggerAsyncId"))?;
            let is_manual = js::get_v_at(options, js::site!("requireManualDestroy"))?;
            is_destroyed_by_program = js::to_boolean(&is_manual);
        }
    }
    let trigger = match &trigger {
        Value::Undefined => state.executing().0,
        Value::Number(own) if own.get() >= -1.0 && is_safe_integer(own.get()) => own.get(),
        trigger => {
            let shown = js::inspect(trigger);
            let shown = match trigger {
                Value::String(text) => text.to_string(),
                _ => shown,
            };
            let message = format!("Invalid triggerAsyncId value: {shown}");
            let code = "ERR_INVALID_ASYNC_ID";
            return Err(js::coded_error(ErrorKind::Range, code, &message));
        }
    };
    let context = js::async_context();
    resource.define_value(state.names.context.clone(), context, Attributes::ALL);
    let id = state.next_id();
    state.set_ids(resource, id, trigger);
    if state.is_told.get() {
        if name.is_empty() && !state.hooks.borrow().is_empty() {
            let message = "Invalid name for async \"type\": ";
            return Err(js::coded_error(ErrorKind::Type, "ERR_ASYNC_TYPE", message));
        }
        let arguments = [id.into(), kind.clone(), trigger.into(), resource.into()];
        state.emit(INIT, &arguments);
        if !is_destroyed_by_program {
            state.collect(&resource.into(), id)?;
        }
    }
    Ok(())
}

fn is_safe_integer(number: f64) -> bool {
    number.fract() == 0.0 && number.abs() <= 9_007_199_254_740_991.0
}

/// `runInAsyncScope(function, this, …arguments)`: calls it in the context that the resource was
/// made in.
fn run_in_async_scope(call: &Call<'_>) -> Completion {
    let state = state();
    let number = |key| -> Completion<f64> {
        match js::get_v(call.this, key)? {
            Value::Number(own) => Ok(own.get()),
            _ => Err(js::type_error(
                "The value of \"this\" is not an AsyncResource",
            )),
        }
    };
    let operation = AsyncOperation {
        id: number(&state.names.id)?,
        trigger: number(&state.names.trigger)?,
        resource: call.this.clone(),
    };
    let context = js::get_v(call.this, &state.names.context)?;
    let before = js::set_async_context(context);
    let arguments = call.arguments.get(2..).unwrap_or_default();
    let (function, this) = (call.borrowed(0), call.borrowed(1));
    state.push(&operation);
    let result = apply(function, this, arguments);
    state.pop(operation.id);
    js::set_async_context(before);
    result
}

/// `bind(function, this)`: a function that does the same each time. Without a `this`, it gets its
/// own.
fn bind(call: &Call<'_>) -> Completion {
    let (function, this) = (call.borrowed(0), call.borrowed(1));
    check_function(function, "fn")?;
    let bound = if this.is_undefined() {
        closure("bound", [call.this, function], |call| {
            let [resource, function] = call.values();
            run_bound(resource, function, call.this, call.arguments)
        })
    } else {
        let values = [call.this, function, this];
        closure("bound runInAsyncScope", values, |call| {
            let [resource, function, this] = call.values();
            run_bound(resource, function, this, call.arguments)
        })
    };
    let Value::Object(own) = &bound else {
        return Ok(bound);
    };
    let length = js::get_v_at(function, js::site!("length"))?;
    own.define_value("length", length, Attributes::CONFIGURABLE);
    // Programs may set another one, which only the getter gives then.
    let holder = Value::from(object([("resource", call.this.clone())]));
    let key = js::key!("asyncResource");
    let get = closure("deprecated", [&holder], |call| {
        warn_of_bound()?;
        let [holder] = call.values();
        js::get_v_at(holder, js::site!("resource"))
    });
    let set = closure("deprecated", [&holder], |call| {
        warn_of_bound()?;
        let [holder] = call.values();
        js::put_value_at(holder, js::site!("resource"), call.argument(0))?;
        Ok(Value::Undefined)
    });
    if let (Value::Object(get), Value::Object(set)) = (&get, &set) {
        js::define_getter(own, &key, get, true)?;
        js::define_setter(own, &key, set, true)?;
    }
    Ok(bound)
}

fn run_bound(resource: &Value, function: &Value, this: &Value, given: &[Value]) -> Completion {
    let mut arguments = Vec::with_capacity(given.len() + 2);
    arguments.extend([function.clone(), this.clone()]);
    arguments.extend_from_slice(given);
    let run = Method::member(resource, js::site!("runInAsyncScope"))?;
    run.call(&arguments, "resource.runInAsyncScope")
}

fn warn_of_bound() -> Completion<()> {
    thread_local!(static WARNED: Cell<bool> = const { Cell::new(false) });
    if WARNED.replace(true) {
        return Ok(());
    }
    let message = "The asyncResource property on bound functions is deprecated";
    deprecated(&message.into(), &"DEP0172".into(), Value::Undefined)
}

/// What an `AsyncLocalStorage` has.
struct Storage {
    name: Value,
    default: Value,
}

/// `AsyncLocalStorage`. A context is a map from each storage to its store, which only `disable`
/// changes once it is one.
fn storage_class() -> Completion<Object> {
    let (constructor, prototype) = js::native_class("AsyncLocalStorage", 0, None, |call| {
        needs_new(call, "AsyncLocalStorage")?;
        let default = js::get_v_at(&storage_constructor()?.into(), js::site!("prototype"))?;
        let default = default.as_object().cloned().unwrap_or_default();
        let prototype = js::prototype_for(call, &default)?;
        let options = call.borrowed(0);
        let mut storage = Storage {
            name: "".into(),
            default: Value::Undefined,
        };
        if !options.is_undefined() {
            storage.default = js::get_v_at(options, js::site!("defaultValue"))?;
            let name = js::get_v_at(options, js::site!("name"))?;
            if !name.is_undefined() {
                storage.name = js::to_string(&name)?.into();
            }
        }
        Ok(js::host_object(&prototype.into(), Box::new(storage)).into())
    })?;
    constructor.define_methods(&[
        ("bind", 1, |call| {
            let class = Value::from(resource_constructor()?);
            let bind = Method::member(&class, js::site!("bind"))?;
            bind.call(&[call.argument(0)], "AsyncResource.bind")
        }),
        ("snapshot", 0, |call| {
            let run = closure("", [], |call| {
                let arguments = call.arguments.get(1..).unwrap_or_default();
                js::call_function(call.borrowed(0), arguments, "cb")
            });
            let bind = Method::member(call.this, js::site!("bind"))?;
            bind.call(&[run], "AsyncLocalStorage.bind")
        }),
    ]);
    prototype.define_methods(&[
        ("disable", 0, |call| {
            js::map_delete(&js::async_context(), call.this);
            Ok(Value::Undefined)
        }),
        ("enterWith", 1, |call| {
            let context = js::async_context();
            let context = js::map_with(&context, call.this.clone(), call.argument(0));
            js::enter_async_context(context.map(Value::from).unwrap_or_default());
            Ok(Value::Undefined)
        }),
        ("run", 2, |call| {
            let context = js::async_context();
            let context = js::map_with(&context, call.this.clone(), call.argument(0));
            let context = context.map(Value::from).unwrap_or_default();
            let before = js::set_async_context(context);
            let arguments = call.arguments.get(2..).unwrap_or_default();
            let result = apply(call.borrowed(1), &Value::Null, arguments);
            js::set_async_context(before);
            result
        }),
        ("exit", 1, |call| {
            let mut arguments = vec![Value::Undefined];
            arguments.extend_from_slice(call.arguments);
            Method::member(call.this, js::site!("run"))?.call(&arguments, "this.run")
        }),
        ("getStore", 0, |call| {
            Ok(match js::map_get(&js::async_context(), call.this) {
                Some(store) => store,
                None => js::host_data::<Storage>(call.this)
                    .map(|own| own.default.clone())
                    .unwrap_or_default(),
            })
        }),
    ]);
    prototype.define_accessor(
        "name",
        |call| {
            let storage = js::host_data::<Storage>(call.this);
            Ok(storage.map(|own| own.name.clone()).unwrap_or_default())
        },
        None,
        Attributes::CONFIGURABLE,
    );
    Ok(constructor)
}

fn storage_constructor() -> Completion<Object> {
    Ok(crate::exports!({ storage_class()? }))
}

/// The types of Node's own operations by their numbers. The runtime has some of them.
const PROVIDERS: [&str; 66] = [
    "NONE",
    "DIRHANDLE",
    "DNSCHANNEL",
    "ELDHISTOGRAM",
    "FILEHANDLE",
    "FILEHANDLECLOSEREQ",
    "BLOBREADER",
    "FSEVENTWRAP",
    "FSREQCALLBACK",
    "FSREQPROMISE",
    "GETADDRINFOREQWRAP",
    "GETNAMEINFOREQWRAP",
    "HEAPSNAPSHOT",
    "HTTP2SESSION",
    "HTTP2STREAM",
    "HTTP2PING",
    "HTTP2SETTINGS",
    "HTTPINCOMINGMESSAGE",
    "HTTPCLIENTREQUEST",
    "JSSTREAM",
    "JSUDPWRAP",
    "MESSAGEPORT",
    "PIPECONNECTWRAP",
    "PIPESERVERWRAP",
    "PIPEWRAP",
    "PROCESSWRAP",
    "PROMISE",
    "QUERYWRAP",
    "QUIC_ENDPOINT",
    "QUIC_LOGSTREAM",
    "QUIC_PACKET",
    "QUIC_SESSION",
    "QUIC_STREAM",
    "QUIC_UDP",
    "SHUTDOWNWRAP",
    "SIGNALWRAP",
    "STATWATCHER",
    "STREAMPIPE",
    "TCPCONNECTWRAP",
    "TCPSERVERWRAP",
    "TCPWRAP",
    "TTYWRAP",
    "UDPSENDWRAP",
    "UDPWRAP",
    "SIGINTWATCHDOG",
    "WORKER",
    "WORKERCPUPROFILE",
    "WORKERCPUUSAGE",
    "WORKERHEAPSNAPSHOT",
    "WORKERHEAPSTATISTICS",
    "WRITEWRAP",
    "ZLIB",
    "CHECKPRIMEREQUEST",
    "PBKDF2REQUEST",
    "KEYPAIRGENREQUEST",
    "KEYGENREQUEST",
    "KEYEXPORTREQUEST",
    "CIPHERREQUEST",
    "DERIVEBITSREQUEST",
    "HASHREQUEST",
    "RANDOMBYTESREQUEST",
    "RANDOMPRIMEREQUEST",
    "SCRYPTREQUEST",
    "SIGNREQUEST",
    "TLSWRAP",
    "VERIFYREQUEST",
];

/// `node:async_hooks`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        exports.define_value("AsyncLocalStorage", storage_constructor()?, Attributes::ALL);
        exports.define_functions(&[
            ("createHook", 1, create_hook),
            ("executionAsyncId", 0, |_| Ok(state().executing().0.into())),
            ("triggerAsyncId", 0, |_| Ok(state().executing().1.into())),
            ("executionAsyncResource", 0, |_| {
                Ok(execution_async_resource())
            }),
        ]);
        let providers = Object::create(None);
        for (index, name) in (0_u32..).zip(PROVIDERS) {
            providers.define_value(name, f64::from(index), Attributes::ENUMERABLE);
        }
        providers.prevent_extensions()?;
        exports.define_value("asyncWrapProviders", providers, Attributes::ALL);
        exports.define_value("AsyncResource", resource_constructor()?, Attributes::ALL);
        exports
    });
    Ok(exports.into())
}
