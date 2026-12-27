//! What the streams of the web platform share: classes, errors, promises that few ask for, and the
//! functions of a program's sources and sinks.

use std::cell::RefCell;

use trioxide_ecma::{
    self as js, Attributes, Call, Code, Completion, Cyclic, Deferred, ErrorKind, Faced, Instance,
    Links, Object, StepCode, Throw, Value,
};

use crate::errors::{check_function, invalid_type};

/// A class of the web platform.
pub(crate) struct Class {
    pub(crate) constructor: Object,
    pub(crate) prototype: Object,
}

/// What a class has, which is enumerable.
pub(crate) enum Member {
    Get(&'static str, Code),
    Method(&'static str, u32, Code),
}

impl Class {
    pub(crate) fn new(
        name: &str,
        length: u32,
        construct: Code,
        members: &[Member],
        inspect: Code,
    ) -> Self {
        Self::extending(None, name, length, construct, members, inspect)
    }

    /// A class that extends the one with the constructor `parent`.
    pub(crate) fn extending(
        parent: Option<&Object>,
        name: &str,
        length: u32,
        construct: Code,
        members: &[Member],
        inspect: Code,
    ) -> Self {
        let Ok((constructor, prototype)) = js::native_class(name, length, parent, construct) else {
            unreachable!("only a parent can make it throw")
        };
        let listed = Attributes {
            writable: false,
            ..Attributes::ALL
        };
        for member in members {
            match *member {
                Member::Get(name, get) => prototype.define_accessor(name, get, None, listed),
                Member::Method(name, length, code) => {
                    prototype.define_functions(&[(name, length, code)]);
                }
            }
        }
        let custom = js::shared_symbol("nodejs.util.inspect.custom");
        prototype.define_symbol_method(custom, 3, inspect);
        Self {
            constructor,
            prototype,
        }
    }

    /// Gives its objects a name that `Object.prototype.toString` shows.
    pub(crate) fn tagged(self, name: &str) -> Self {
        let tag = js::Symbol::to_string_tag();
        let attributes = Attributes {
            writable: false,
            ..Attributes::HIDDEN
        };
        self.prototype.define_value(tag, name, attributes);
        self
    }
}

/// Makes a struct what stands behind the objects of a class.
macro_rules! record {
    ($name:ident, |$own:ident| $class:expr, [$($link:ident),*], |$this:ident, $links:ident| $more:block) => {
        impl ::trioxide_ecma::Cyclic for $name {
            fn header(&self) -> &::trioxide_ecma::Header {
                &self.header
            }

            fn trace(&self, $links: &mut ::trioxide_ecma::Links<'_, '_>) {
                $links.face(&self.face);
                $($links.value(&self.$link);)*
                let $this = self;
                $more
            }
        }

        impl ::trioxide_ecma::Faced for $name {
            fn face(&self) -> &::trioxide_ecma::Face {
                &self.face
            }

            fn class(&self) -> &'static ::std::thread::LocalKey<::trioxide_ecma::FacedClass> {
                let $own = self;
                $class
            }

            fn read(_: &::trioxide_ecma::Instance<Self>, _: usize) -> ::trioxide_ecma::Value {
                ::trioxide_ecma::Value::Undefined
            }

            fn position(&self, _: &[u8]) -> Option<usize> {
                None
            }

            fn write(
                _: &::trioxide_ecma::Instance<Self>,
                _: usize,
                _: ::trioxide_ecma::Value,
            ) -> ::trioxide_ecma::Completion<()> {
                Ok(())
            }

            fn is_assigned(&self, _: usize) -> bool {
                true
            }
        }
    };
}

/// What the objects of a [`Class`] have in common.
macro_rules! faces {
    ($($class:ident = $faced:ident),* $(,)?) => {
        ::std::thread_local! {$(
            static $faced: ::trioxide_ecma::FacedClass = ::trioxide_ecma::FacedClass::new(
                $class.with(|it| it.prototype.clone()),
                Vec::new(),
            );
        )*}
    };
}

pub(crate) use {faces, record};

/// The object of an instance that a constructor made, whose class may extend the one with
/// `prototype`.
pub(crate) fn constructed<T: Faced>(
    call: &Call<'_>,
    instance: &Instance<T>,
    default: &Object,
) -> Completion {
    let object = js::face(instance);
    let prototype = js::prototype_for(call, default)?;
    if prototype != *default {
        object.set_prototype_of(Some(prototype))?;
    }
    Ok(object.into())
}

/// Checks that a constructor was called with `new`.
pub(crate) fn check_new(call: &Call<'_>, name: &str) -> Completion<()> {
    if call.new_target.is_some() {
        return Ok(());
    }
    let message = format!("Class constructor {name} cannot be invoked without 'new'");
    Err(js::type_error(&message))
}

/// The constructor of a class whose objects only the streams themselves make.
pub(crate) fn construct_nothing(_: &Call<'_>) -> Completion {
    Err(js::coded_error(
        ErrorKind::Type,
        "ERR_ILLEGAL_CONSTRUCTOR",
        "Illegal constructor",
    ))
}

#[cold]
pub(crate) fn invalid_state(message: &str) -> Throw {
    let message = format!("Invalid state: {message}");
    js::coded_error(ErrorKind::Type, "ERR_INVALID_STATE", &message)
}

#[cold]
pub(crate) fn invalid_this(name: &str) -> Throw {
    let message = format!("Value of \"this\" must be of type {name}");
    js::coded_error(ErrorKind::Type, "ERR_INVALID_THIS", &message)
}

/// What stands behind `this`.
pub(crate) fn this<T: 'static>(call: &Call<'_>, name: &str) -> Completion<Instance<T>> {
    js::instance_behind(call.this).ok_or_else(|| invalid_this(name))
}

/// `ERR_INVALID_ARG_VALUE`. `what` is "The property 'name'", say, without "The".
#[cold]
pub(crate) fn invalid_value(kind: ErrorKind, what: &str, value: &Value, reason: &str) -> Throw {
    let message = format!("The {what} {reason}. Received {}", js::inspect(value));
    js::coded_error(kind, "ERR_INVALID_ARG_VALUE", &message)
}

/// An argument of a constructor that has to be an object, or nothing.
pub(crate) fn optional_object(value: &Value, name: &str) -> Completion {
    match value {
        Value::Undefined => Ok(Object::new().into()),
        Value::Object(_) => Ok(value.clone()),
        _ => Err(invalid_type(name, "of type object", value)),
    }
}

/// The same where `null` is nothing too.
pub(crate) fn nullable_object(value: &Value, name: &str) -> Completion {
    match value {
        Value::Null => Ok(Object::new().into()),
        value => optional_object(value, name),
    }
}

/// The promise that a method returns, which is rejected with what the method throws.
#[expect(clippy::unnecessary_wraps, reason = "as all methods")]
pub(crate) fn promised(outcome: Completion) -> Completion {
    Ok(match outcome {
        Ok(promise) => promise,
        Err(throw) => rejected(throw),
    })
}

pub(crate) fn rejected(throw: Throw) -> Value {
    let deferred = Deferred::new();
    deferred.reject(throw.into_value());
    deferred.promise()
}

pub(crate) fn resolved(value: Value) -> Value {
    let deferred = Deferred::new();
    deferred.resolve(value);
    deferred.promise()
}

/// What a function of a source, sink or transformer returned, as if it was asynchronous. It is only
/// a promise if it has to be.
pub(crate) enum Settled {
    Done(Completion),
    Promise(Value),
}

impl Settled {
    pub(crate) fn of(outcome: Completion) -> Self {
        match outcome {
            Ok(value @ Value::Object(_)) => Self::Promise(resolved(value)),
            outcome => Self::Done(outcome),
        }
    }

    pub(crate) const fn nothing() -> Self {
        Self::Done(Ok(Value::Undefined))
    }

    /// Runs `code` once it is settled.
    pub(crate) fn then<T: Cyclic>(self, instance: &Instance<T>, value: Value, code: StepCode<T>) {
        match self {
            Self::Done(outcome) => js::when_done(outcome, instance, value, code),
            Self::Promise(promise) => js::when_settled(&promise, instance, value, code),
        }
    }

    pub(crate) fn promise(self) -> Value {
        match self {
            Self::Promise(promise) => promise,
            Self::Done(outcome) => {
                let deferred = Deferred::new();
                deferred.settle(outcome);
                deferred.promise()
            }
        }
    }
}

#[derive(Clone, Default)]
enum Outcome {
    #[default]
    Pending,
    Resolved,
    Rejected(Value),
}

/// A promise of nothing which is only there once something asks for it. Nobody has to handle that it
/// is rejected.
///
/// Making and settling promises can start the collector, so nothing may be borrowed mutably meanwhile.
#[derive(Default)]
pub(crate) struct Promised {
    outcome: RefCell<Outcome>,
    promise: RefCell<Option<Deferred>>,
}

impl Promised {
    fn settled(outcome: Outcome) -> Self {
        Self {
            outcome: RefCell::new(outcome),
            promise: RefCell::default(),
        }
    }

    pub(crate) fn resolved() -> Self {
        Self::settled(Outcome::Resolved)
    }

    pub(crate) fn rejected(reason: Value) -> Self {
        Self::settled(Outcome::Rejected(reason))
    }

    pub(crate) fn is_pending(&self) -> bool {
        matches!(*self.outcome.borrow(), Outcome::Pending)
    }

    /// The promise itself.
    pub(crate) fn promise(&self) -> Value {
        if let Some(promise) = &*self.promise.borrow() {
            return promise.promise();
        }
        let promise = Deferred::new();
        let result = promise.promise();
        let outcome = self.outcome.borrow().clone();
        match outcome {
            Outcome::Pending => {}
            Outcome::Resolved => promise.resolve(Value::Undefined),
            Outcome::Rejected(reason) => {
                js::set_handled(&result);
                promise.reject(reason);
            }
        }
        *self.promise.borrow_mut() = Some(promise);
        result
    }

    pub(crate) fn resolve(&self) {
        if !self.is_pending() {
            return;
        }
        *self.outcome.borrow_mut() = Outcome::Resolved;
        let promise = self.promise.borrow().clone();
        if let Some(promise) = promise {
            promise.resolve(Value::Undefined);
        }
    }

    pub(crate) fn reject(&self, reason: Value) {
        if !self.is_pending() {
            return;
        }
        *self.outcome.borrow_mut() = Outcome::Rejected(reason.clone());
        let promise = self.promise.borrow().clone();
        if let Some(promise) = promise {
            js::set_handled(&promise.promise());
            promise.reject(reason);
        }
    }

    /// Is pending again, with another promise. The old one stays as it is.
    pub(crate) fn renew(&self) {
        let _old = (self.outcome.take(), self.promise.take());
    }

    /// Is rejected, whatever happened before.
    pub(crate) fn fail(&self, reason: Value) {
        if !self.is_pending() {
            self.renew();
        }
        self.reject(reason);
    }

    /// Runs `code` once it is settled.
    pub(crate) fn then<T: Cyclic>(&self, instance: &Instance<T>, value: Value, code: StepCode<T>) {
        let outcome = self.outcome.borrow().clone();
        match outcome {
            Outcome::Pending => js::when_settled(&self.promise(), instance, value, code),
            Outcome::Resolved => js::when_done(Ok(Value::Undefined), instance, value, code),
            Outcome::Rejected(reason) => {
                js::when_done(Err(Throw::new(reason)), instance, value, code);
            }
        }
    }

    pub(crate) fn trace(&self, links: &mut Links<'_, '_>) {
        if let Outcome::Rejected(reason) = &*self.outcome.borrow() {
            links.any(reason);
        }
        if let Some(promise) = &*self.promise.borrow() {
            links.any(&promise.promise());
        }
    }
}

/// A function that a source, sink or transformer may have.
pub(crate) fn function_of(object: &Value, key: &str, name: &str) -> Completion<Option<Value>> {
    let function = js::get_v(object, &key.into())?;
    if !js::to_boolean(&function) {
        return Ok(None);
    }
    check_function(&function, &format!("{name}.{key}"))?;
    Ok(Some(function))
}

/// Calls such a function.
pub(crate) fn run(function: Option<&Value>, object: &Value, arguments: &[Value]) -> Settled {
    match function {
        Some(function) => Settled::of(js::call(function, object, arguments)),
        None => Settled::nothing(),
    }
}

/// `ExtractHighWaterMark`.
pub(crate) fn high_water_mark(strategy: &Value, default: f64) -> Completion<f64> {
    let given = js::get_v_at(strategy, js::site!("highWaterMark"))?;
    if given.is_undefined() {
        return Ok(default);
    }
    let mark = js::to_number(&given)?;
    if mark.is_nan() || mark < 0.0 {
        let what = "property 'strategy.highWaterMark'";
        return Err(invalid_value(
            ErrorKind::Range,
            what,
            &mark.into(),
            "is invalid",
        ));
    }
    Ok(mark)
}

/// `ExtractSizeAlgorithm`: a function, or `undefined` if every chunk counts as one.
pub(crate) fn size_of(strategy: &Value) -> Completion {
    let size = js::get_v_at(strategy, js::site!("size"))?;
    if !size.is_undefined() {
        check_function(&size, "strategy.size")?;
    }
    Ok(size)
}

/// How large a chunk is, as `size` says.
pub(crate) fn measure(size: &Value, chunk: &Value) -> Completion {
    if size.is_undefined() {
        return Ok(1.into());
    }
    js::call(size, &Value::Undefined, std::slice::from_ref(chunk))
}

/// The size of a chunk in a queue, for `EnqueueValueWithSize`.
pub(crate) fn checked_size(size: &Value) -> Completion<f64> {
    let own = js::to_number(size)?;
    if own.is_nan() || own < 0.0 || own == f64::INFINITY {
        return Err(invalid_value(
            ErrorKind::Range,
            "argument 'size'",
            &own.into(),
            "is invalid",
        ));
    }
    Ok(own)
}

/// Shows an object with a few properties, as Node does with streams, for a call of
/// `[inspect.custom](depth, options, inspect)`.
pub(crate) fn show_as<const N: usize>(
    call: &Call<'_>,
    name: &str,
    properties: [(&str, Value); N],
) -> Completion {
    // Deep in other objects Node shows `undefined`.
    if matches!(call.borrowed(0), Value::Number(depth) if depth.get() < 0.0) {
        return Ok(Value::Undefined);
    }
    let own = Object::new();
    for (name, value) in properties {
        own.define_value(name, value, Attributes::ALL);
    }
    let options = Object::new();
    js::copy_data_properties(&options, call.borrowed(1), &[])?;
    let depth = js::get_v_at(call.borrowed(1), js::site!("depth"))?;
    let depth = if depth.is_nullish() {
        Value::Null
    } else {
        (js::to_number(&depth)? - 1.0).into()
    };
    options.define_value("depth", depth, Attributes::ALL);
    let shown = js::call(
        call.borrowed(2),
        &Value::Undefined,
        &[own.into(), options.into()],
    )?;
    Ok(format!("{name} {}", js::to_string(&shown)?).into())
}

/// The boolean options of a pipe.
pub(crate) fn flag(options: &Value, name: &str) -> Completion<bool> {
    Ok(js::to_boolean(&js::get_v(options, &name.into())?))
}

/// The result of an iterator that has ended, as Node orders its properties.
pub(crate) fn ended(value: Value) -> Value {
    let keys = js::literal![js::key!("done"), js::key!("value")];
    js::object_literal(keys, [true.into(), value]).into()
}
