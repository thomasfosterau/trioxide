//! `once`, `on` and `addAbortListener` of `node:events`.

use std::{cell::Cell, cell::RefCell, collections::VecDeque};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Cyclic, Deferred, Header, Instance, Links, Object,
    Symbol, Throw, Value, ValueLink,
};

use crate::{
    errors::{
        MAX_SAFE_INTEGER, abort_error, check_function, check_integer, check_object, invalid_type,
    },
    functions::{function_of, is_function},
};

/// Checks an option that has to be an `AbortSignal`, if it is there.
pub(crate) fn check_signal(signal: &Value, name: &str) -> Completion<()> {
    let is_signal = signal.is_undefined()
        || matches!(signal, Value::Object(it) if !it.is_callable()
            && js::has_property_at(signal, js::site!("aborted"))?);
    if is_signal {
        Ok(())
    } else {
        Err(invalid_type(name, "an instance of AbortSignal", signal))
    }
}

/// The error of what a signal aborts.
fn aborted(signal: &Value) -> Completion<Throw> {
    let reason = js::get_v_at(signal, js::site!("reason"))?;
    Ok(Throw::new(abort_error(Some(&reason))?))
}

fn is_aborted(signal: &Value) -> Completion<bool> {
    Ok(!signal.is_undefined() && js::to_boolean(&js::get_v_at(signal, js::site!("aborted"))?))
}

/// The `signal` of the options of `on` and `once`.
fn signal_of(options: &Value) -> Completion {
    if options.is_undefined() {
        return Ok(Value::Undefined);
    }
    check_object(options, "options")?;
    let signal = js::get_v_at(options, js::site!("signal"))?;
    check_signal(&signal, "options.signal")?;
    Ok(signal)
}

/// Adds a listener to an emitter or an event target.
fn listen(target: &Value, kind: &Value, listener: &Value, is_once: bool) -> Completion<()> {
    let given = [kind.clone(), listener.clone()];
    let on = js::get_v_at(target, js::site!("on"))?;
    if is_function(&on) {
        let method = if is_once {
            js::get_v_at(target, js::site!("once"))?
        } else {
            on
        };
        js::call(&method, target, &given)?;
        return Ok(());
    }
    let add = js::get_v_at(target, js::site!("addEventListener"))?;
    if !is_function(&add) {
        return Err(invalid_type(
            "emitter",
            "an instance of EventEmitter",
            target,
        ));
    }
    let [kind, listener] = given;
    let options = js::object_literal(js::literal![js::key!("once")], [is_once.into()]);
    js::call(&add, target, &[kind, listener, options.into()])?;
    Ok(())
}

/// Removes a listener from an emitter or an event target.
fn unlisten(target: &Value, kind: &Value, listener: &Value) -> Completion<()> {
    let given = [kind.clone(), listener.clone()];
    let mut remove = js::get_v_at(target, js::site!("removeListener"))?;
    if !is_function(&remove) {
        remove = js::get_v_at(target, js::site!("removeEventListener"))?;
    }
    js::call(&remove, target, &given)?;
    Ok(())
}

/// `addAbortListener(signal, listener)`: calls a listener once a signal aborts, or soon if it did.
/// Disposing of the result undoes that.
pub(super) fn add_abort_listener(call: &Call<'_>) -> Completion {
    let (signal, listener) = (call.borrowed(0), call.borrowed(1));
    if signal.is_undefined() {
        return Err(invalid_type("signal", "an instance of AbortSignal", signal));
    }
    check_signal(signal, "signal")?;
    check_function(listener, "listener")?;
    let dispose = if js::to_boolean(&js::get_v_at(signal, js::site!("aborted"))?) {
        let later = js::function_create(
            js::FunctionKind::Method,
            &js::key!(""),
            0,
            js::captured([], [listener], []),
            |call| {
                let [listener] = call.values();
                js::call(listener, &Value::Undefined, &[])
            },
        );
        let queue = js::host_global_at(js::site!("queueMicrotask"))?;
        js::call(&queue, &Value::Undefined, &[later.into()])?;
        js::native_function("[Symbol.dispose]", |_| Ok(Value::Undefined))
    } else {
        listen(signal, &js::string!("abort"), listener, true)?;
        js::function_create(
            js::FunctionKind::Method,
            &Symbol::dispose().into(),
            0,
            js::captured([], [signal, listener], []),
            |call| {
                let [signal, listener] = call.values();
                unlisten(signal, &js::string!("abort"), listener)?;
                Ok(Value::Undefined)
            },
        )
        .into()
    };
    let made = Object::create(None);
    made.define_value(Symbol::dispose(), dispose, Attributes::ALL);
    Ok(made.into())
}

/// What one call of `once` waits for.
struct Once {
    header: Header,
    emitter: ValueLink,
    name: ValueLink,
    /// `undefined` if there is none.
    signal: ValueLink,
    fired: ValueLink,
    failed: ValueLink,
    aborted: ValueLink,
    promise: Deferred,
}

impl Cyclic for Once {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        for link in [
            &self.emitter,
            &self.name,
            &self.signal,
            &self.fired,
            &self.failed,
            &self.aborted,
        ] {
            links.value(link);
        }
    }
}

impl Once {
    fn is_error(&self) -> bool {
        js::is_strictly_equal(self.name.peek(), &js::string!("error"))
    }

    fn forget_signal(&self) -> Completion<()> {
        let signal = self.signal.get();
        if signal.is_undefined() {
            return Ok(());
        }
        unlisten(&signal, &js::string!("abort"), &self.aborted.get())
    }

    /// Emitters that aren't event targets also tell of errors.
    fn forget_errors(&self) -> Completion<()> {
        let emitter = self.emitter.get();
        if is_function(&js::get_v_at(&emitter, js::site!("removeListener"))?) {
            unlisten(&emitter, &js::string!("error"), &self.failed.get())?;
        }
        Ok(())
    }

    fn start(this: &Instance<Self>) -> Completion<()> {
        let fired = function_of(&js::key!("resolver"), 0, this, |call| {
            let [once] = call.instances();
            let once: &Instance<Self> = once.instance();
            once.forget_errors()?;
            once.forget_signal()?;
            let arguments = js::create_array_from_list(call.arguments.iter().cloned());
            once.promise.resolve(arguments.into());
            Ok(Value::Undefined)
        });
        let failed = function_of(&js::key!("errorListener"), 1, this, |call| {
            let [once] = call.instances();
            let once: &Instance<Self> = once.instance();
            unlisten(&once.emitter.get(), &once.name.get(), &once.fired.get())?;
            once.forget_signal()?;
            once.promise.reject(call.argument(0));
            Ok(Value::Undefined)
        });
        this.link_value(|it| &it.fired, fired.clone());
        this.link_value(|it| &it.failed, failed.clone());
        let emitter = this.emitter.get();
        listen(&emitter, &this.name.get(), &fired, true)?;
        if !this.is_error() && is_function(&js::get_v_at(&emitter, js::site!("once"))?) {
            listen(&emitter, &js::string!("error"), &failed, true)?;
        }
        let signal = this.signal.get();
        if signal.is_undefined() {
            return Ok(());
        }
        let on_abort = function_of(&js::key!("abortListener"), 0, this, |call| {
            let [once] = call.instances();
            let once: &Instance<Self> = once.instance();
            unlisten(&once.emitter.get(), &once.name.get(), &once.fired.get())?;
            once.forget_errors()?;
            let error = aborted(once.signal.peek())?;
            once.promise.reject(error.into_value());
            Ok(Value::Undefined)
        });
        this.link_value(|it| &it.aborted, on_abort.clone());
        listen(&signal, &js::string!("abort"), &on_abort, true)
    }
}

/// `once(emitter, name, options)`: a promise of the next event, with its arguments.
#[expect(clippy::unnecessary_wraps, reason = "as all functions")]
pub(super) fn once(call: &Call<'_>) -> Completion {
    let promise = Deferred::default();
    let result = promise.promise();
    let start = |promise: Deferred| {
        let signal = signal_of(call.borrowed(2))?;
        if is_aborted(&signal)? {
            return Err(aborted(&signal)?);
        }
        Once::start(&Instance::new(Once {
            header: Header::new(),
            emitter: ValueLink::new(call.argument(0)),
            name: ValueLink::new(call.argument(1)),
            signal: ValueLink::new(signal),
            fired: ValueLink::default(),
            failed: ValueLink::default(),
            aborted: ValueLink::default(),
            promise,
        }))
    };
    if let Err(error) = start(promise.clone()) {
        promise.reject(error.into_value());
    }
    Ok(result)
}

/// The iterator over the events of an emitter.
struct Events {
    header: Header,
    emitter: ValueLink,
    name: ValueLink,
    /// The names of the events that end it.
    ends: Vec<Value>,
    signal: ValueLink,
    received: ValueLink,
    failed: ValueLink,
    closed: ValueLink,
    aborted: ValueLink,
    /// The error that `next` still has to throw.
    error: ValueLink,
    unread: RefCell<VecDeque<Value>>,
    waiting: RefCell<VecDeque<Deferred>>,
    is_finished: Cell<bool>,
    is_paused: Cell<bool>,
    /// The emitter is paused with more unread events than the first, until fewer than the second.
    marks: (f64, f64),
}

impl Cyclic for Events {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        for link in [
            &self.emitter,
            &self.name,
            &self.signal,
            &self.received,
            &self.failed,
            &self.closed,
            &self.aborted,
            &self.error,
        ] {
            links.value(link);
        }
        if links.is_visiting() {
            self.unread.borrow().iter().for_each(|it| links.any(it));
        } else {
            // Dropped once the borrow has ended.
            let _old = self.unread.take();
        }
    }
}

fn done() -> Value {
    js::create_iter_result_object(Value::Undefined, true)
}

fn resolved(value: Value) -> Value {
    let promise = Deferred::default();
    promise.resolve(value);
    promise.promise()
}

/// `emitter.pause()` or `emitter.resume()`.
macro_rules! tell {
    ($emitter:expr, $name:literal) => {
        js::Method::member($emitter, js::site!($name))?.call(&[], concat!("emitter.", $name))?
    };
}

#[expect(clippy::cast_precision_loss, reason = "nothing has that many events")]
fn count(events: &RefCell<VecDeque<Value>>) -> f64 {
    events.borrow().len() as f64
}

/// The iterator that is `this` in one of its methods.
macro_rules! iterator_of {
    ($call:expr) => {{
        let [events] = $call.instances();
        let events: &Instance<Events> = events.instance();
        events
    }};
}

impl Events {
    fn next(this: &Instance<Self>) -> Completion {
        let first = this.unread.borrow_mut().pop_front();
        if let Some(event) = first {
            if this.is_paused.get() && count(&this.unread) < this.marks.1 {
                tell!(&this.emitter.get(), "resume");
                this.is_paused.set(false);
            }
            return Ok(resolved(js::create_iter_result_object(event, false)));
        }
        let error = this.error.get();
        if js::to_boolean(&error) {
            this.link_value(|it| &it.error, Value::Undefined);
            let promise = Deferred::default();
            promise.reject(error);
            return Ok(promise.promise());
        }
        if this.is_finished.get() {
            return Self::close(this);
        }
        let promise = Deferred::default();
        let result = promise.promise();
        this.waiting.borrow_mut().push_back(promise);
        Ok(result)
    }

    fn receive(this: &Instance<Self>, event: Value) -> Completion<()> {
        let first = this.waiting.borrow_mut().pop_front();
        if let Some(waiting) = first {
            waiting.resolve(js::create_iter_result_object(event, false));
            return Ok(());
        }
        if !this.is_paused.get() && count(&this.unread) + 1.0 > this.marks.0 {
            this.is_paused.set(true);
            tell!(&this.emitter.get(), "pause");
        }
        this.note(&event);
        this.unread.borrow_mut().push_back(event);
        Ok(())
    }

    fn fail(this: &Instance<Self>, error: Value) -> Completion {
        let first = this.waiting.borrow_mut().pop_front();
        match first {
            Some(waiting) => waiting.reject(error),
            None => this.link_value(|it| &it.error, error),
        }
        Self::close(this)
    }

    fn close(this: &Instance<Self>) -> Completion {
        if !this.is_finished.replace(true) {
            let signal = this.signal.get();
            if !signal.is_undefined() {
                unlisten(&signal, &js::string!("abort"), &this.aborted.get())?;
            }
            let emitter = this.emitter.get();
            unlisten(&emitter, &this.name.get(), &this.received.get())?;
            let failed = this.failed.get();
            if !failed.is_undefined() {
                unlisten(&emitter, &js::string!("error"), &failed)?;
            }
            for name in &this.ends {
                unlisten(&emitter, name, &this.closed.get())?;
            }
        }
        let waiting = this.waiting.take();
        for promise in waiting {
            promise.resolve(done());
        }
        Ok(resolved(done()))
    }

    fn listen(this: &Instance<Self>) -> Completion<()> {
        let emitter = this.emitter.get();
        let received = function_of(&js::key!(""), 0, this, |call| {
            let event = js::create_array_from_list(call.arguments.iter().cloned());
            Self::receive(iterator_of!(call), event.into())?;
            Ok(Value::Undefined)
        });
        this.link_value(|it| &it.received, received.clone());
        let name = this.name.get();
        listen(&emitter, &name, &received, false)?;
        if !js::is_strictly_equal(&name, &js::string!("error"))
            && is_function(&js::get_v_at(&emitter, js::site!("on"))?)
        {
            let failed = function_of(&js::key!("errorHandler"), 1, this, |call| {
                Self::fail(iterator_of!(call), call.argument(0))?;
                Ok(Value::Undefined)
            });
            this.link_value(|it| &it.failed, failed.clone());
            listen(&emitter, &js::string!("error"), &failed, false)?;
        }
        if !this.ends.is_empty() {
            let closed = function_of(&js::key!("closeHandler"), 0, this, |call| {
                Self::close(iterator_of!(call))
            });
            this.link_value(|it| &it.closed, closed.clone());
            for name in &this.ends {
                listen(&emitter, name, &closed, false)?;
            }
        }
        let signal = this.signal.get();
        if signal.is_undefined() {
            return Ok(());
        }
        let on_abort = function_of(&js::key!("abortListener"), 0, this, |call| {
            let events = iterator_of!(call);
            let error = aborted(events.signal.peek())?;
            Self::fail(events, error.into_value())?;
            Ok(Value::Undefined)
        });
        this.link_value(|it| &it.aborted, on_abort.clone());
        listen(&signal, &js::string!("abort"), &on_abort, true)
    }

    fn to_object(this: &Instance<Self>) -> Object {
        let made = Object::create(Some(js::async_iterator_prototype()));
        let next = function_of(&js::key!("next"), 0, this, |call| {
            Self::next(iterator_of!(call))
        });
        let end = function_of(&js::key!("return"), 0, this, |call| {
            Self::close(iterator_of!(call))
        });
        let throw = function_of(&js::key!("throw"), 1, this, |call| {
            let error = call.borrowed(0);
            let class = js::host_global_at(js::site!("Error"))?;
            if !js::instanceof_operator(error, &class)? {
                return Err(invalid_type(
                    "EventEmitter.AsyncIterator",
                    "an instance of Error",
                    error,
                ));
            }
            Self::fail(iterator_of!(call), error.clone())?;
            Ok(Value::Undefined)
        });
        let own = js::native_method(Symbol::async_iterator(), 0, |call| Ok(call.this.clone()));
        made.define_value("next", next, Attributes::ALL);
        made.define_value("return", end, Attributes::ALL);
        made.define_value("throw", throw, Attributes::ALL);
        made.define_value(Symbol::async_iterator(), own, Attributes::ALL);
        made
    }
}

/// `on(emitter, name, options)`: an async iterator over the events of an emitter.
pub(super) fn on(call: &Call<'_>) -> Completion {
    let options = call.borrowed(2);
    let signal = signal_of(options)?;
    if is_aborted(&signal)? {
        return Err(aborted(&signal)?);
    }
    let mut ends = Vec::new();
    let mut marks = (MAX_SAFE_INTEGER, 1.0);
    if !options.is_undefined() {
        // Node takes both spellings.
        let mut high = js::get_v_at(options, js::site!("highWaterMark"))?;
        if high.is_nullish() {
            high = js::get_v_at(options, js::site!("highWatermark"))?;
        }
        if !high.is_nullish() {
            marks.0 = check_integer(&high, "options.highWaterMark", 1.0, MAX_SAFE_INTEGER)?;
        }
        let mut low = js::get_v_at(options, js::site!("lowWaterMark"))?;
        if low.is_nullish() {
            low = js::get_v_at(options, js::site!("lowWatermark"))?;
        }
        if !low.is_nullish() {
            marks.1 = check_integer(&low, "options.lowWaterMark", 1.0, MAX_SAFE_INTEGER)?;
        }
        let close = js::get_v_at(options, js::site!("close"))?;
        if !close.is_nullish() {
            ends = js::create_list_from_array_like(&close)?;
        }
    }
    let events = Instance::new(Events {
        header: Header::new(),
        emitter: ValueLink::new(call.argument(0)),
        name: ValueLink::new(call.argument(1)),
        ends,
        signal: ValueLink::new(signal),
        received: ValueLink::default(),
        failed: ValueLink::default(),
        closed: ValueLink::default(),
        aborted: ValueLink::default(),
        error: ValueLink::default(),
        unread: RefCell::default(),
        waiting: RefCell::default(),
        is_finished: Cell::new(false),
        is_paused: Cell::new(false),
        marks,
    });
    Events::listen(&events)?;
    Ok(Events::to_object(&events).into())
}
