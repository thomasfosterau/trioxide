//! What a library made of Rust, such as Node's modules, builds its functions, classes and
//! objects with.

use crate::{
    Attributes, Call, Completion, Object, Property, PropertyKey, PropertyValue, Symbol, Throw,
    Value,
    builtins::{collections::WeakTable, dom_exception, symbol_for},
    error,
    function::{
        Code, builtin, builtin_constructor, get_prototype_from_constructor, native_closure,
    },
    get_v_at, key,
    object::WeakObject,
    promise,
    proxy::proxy_create,
    realm::intrinsics,
    site, to_string,
};

/// The built-in errors that a library throws with a code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// `Error`.
    Error,
    /// `RangeError`.
    Range,
    /// `SyntaxError`.
    Syntax,
    /// `TypeError`.
    Type,
    /// `URIError`.
    Uri,
}

/// A new error, which isn't thrown yet.
pub fn error_object(kind: ErrorKind, message: &str) -> Object {
    let realm = intrinsics();
    let prototype = match kind {
        ErrorKind::Error => &realm.error_prototype,
        ErrorKind::Range => &realm.range_error_prototype,
        ErrorKind::Syntax => &realm.syntax_error_prototype,
        ErrorKind::Type => &realm.type_error_prototype,
        ErrorKind::Uri => &realm.uri_error_prototype,
    };
    error::create(prototype, message)
}

/// Gives an error a `code` as Node's have it: its stack and its text show it after its name.
pub fn set_error_code(object: &Object, code: &str) -> Completion<()> {
    let value = object.into();
    let name = to_string(&get_v_at(&value, site!("name"))?)?.to_string();
    let stack = to_string(&get_v_at(&value, site!("stack"))?)?.to_string();
    let stack = stack.replacen(&name, &format!("{name} [{code}]"), 1);
    object.define(key!("stack"), stack.into(), Attributes::HIDDEN);
    let shown = code.to_owned();
    let to_text = native_closure("toString", move |call| {
        let part = |site| Ok(to_string(&get_v_at(call.this, site)?)?.to_string());
        let (name, message): (String, String) = (part(site!("name"))?, part(site!("message"))?);
        Ok(format!("{name} [{shown}]: {message}").into())
    });
    object.define(key!("toString"), to_text, Attributes::HIDDEN);
    object.define(key!("code"), code.into(), Attributes::ALL);
    Ok(())
}

/// Throws one of the built-in errors with a `code`.
#[cold]
pub fn coded_error(kind: ErrorKind, code: &str, message: &str) -> Throw {
    let object = error_object(kind, message);
    match set_error_code(&object, code) {
        Ok(()) => Throw::new(object.into()),
        Err(error) => error,
    }
}

/// Throws a `DOMException`.
#[cold]
pub fn dom_exception(name: &str, message: &str) -> Throw {
    dom_exception::throw(name, message)
}

/// `CreateBuiltinFunction`, for the functions of a host that say how many parameters they have.
pub fn native_method(name: impl Into<PropertyKey>, length: u32, code: Code) -> Value {
    builtin(name, length, code).into()
}

/// A class of a library: its constructor and its prototype. `code` runs with and without `new`.
/// Without a parent its objects inherit from `%Object.prototype%`.
pub fn native_class(
    name: &str,
    length: u32,
    parent: Option<&Object>,
    code: Code,
) -> Completion<(Object, Object)> {
    let constructor = builtin_constructor(name, length, code);
    let prototype = match parent {
        Some(parent) => {
            constructor.set_prototype_of(Some(parent.clone()))?;
            let above = get_v_at(&parent.into(), site!("prototype"))?;
            Object::create(above.as_object().cloned())
        }
        None => Object::new(),
    };
    constructor.define(key!("prototype"), (&prototype).into(), Attributes::NONE);
    prototype.define(
        key!("constructor"),
        (&constructor).into(),
        Attributes::HIDDEN,
    );
    Ok((constructor, prototype))
}

/// The prototype of what `new` makes, for the constructor of a class of a library whose own is
/// `default`.
pub fn prototype_for(call: &Call<'_>, default: &Object) -> Completion<Object> {
    get_prototype_from_constructor(call.new_target.unwrap_or(call.function), default)
}

/// `Object.freeze(object)` for an object that the library made.
///
/// # Errors
///
/// Throws what a proxy's traps throw.
pub fn freeze(object: &Object) -> Completion<()> {
    crate::operations::set_integrity_level(object, true)?;
    Ok(())
}

/// `%AsyncIteratorPrototype%`.
pub fn async_iterator_prototype() -> Object {
    intrinsics().async_iterator_prototype.clone()
}

/// A value as V8's own error messages show it.
pub fn describe(value: &Value) -> String {
    error::describe(value)
}

/// `%IteratorPrototype%`, for the iterators of a library.
pub fn iterator_prototype() -> Object {
    intrinsics().iterator_prototype.clone()
}

/// `Symbol.for(name)`.
pub fn shared_symbol(name: &str) -> Symbol {
    symbol_for(&name.into())
}

/// A promise that a library settles: `Promise.withResolvers()`, without the functions.
#[derive(Debug, Clone)]
pub struct Deferred(Object);

impl Default for Deferred {
    fn default() -> Self {
        Self(promise::new_promise())
    }
}

impl Deferred {
    /// A new promise of `%Promise%`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The one of a promise that [`promise`](Self::promise) returned, for functions that have the
    /// promise as a value.
    ///
    /// # Panics
    ///
    /// If `value` isn't a promise.
    #[must_use]
    pub fn of(value: &Value) -> Self {
        match value {
            Value::Object(promise) if promise::is_promise(value) => Self(promise.clone()),
            _ => panic!("only promises can be settled"),
        }
    }

    /// The promise.
    #[must_use]
    pub fn promise(&self) -> Value {
        (&self.0).into()
    }

    /// Resolves the promise, if nothing did yet.
    pub fn resolve(&self, value: Value) {
        if promise::use_turn(&self.0, 0) {
            promise::resolve_promise(&self.0, value);
        }
    }

    /// Rejects the promise, if nothing resolved it yet.
    pub fn reject(&self, reason: Value) {
        if promise::use_turn(&self.0, 0) {
            promise::reject_promise(&self.0, reason);
        }
    }

    /// Resolves the promise with a value, or rejects it with what was thrown.
    pub fn settle(&self, outcome: Completion) {
        match outcome {
            Ok(value) => self.resolve(value),
            Err(throw) => self.reject(throw.into_value()),
        }
    }
}

/// A reference that doesn't keep its object alive, as a `WeakRef` does it.
#[derive(Debug, Clone)]
pub struct WeakReference(WeakObject);

impl WeakReference {
    /// A reference to an object.
    #[must_use]
    pub fn new(object: &Object) -> Self {
        object.will_matter();
        Self(object.downgrade())
    }

    /// The object, unless it's gone.
    #[must_use]
    pub fn get(&self) -> Option<Object> {
        self.0.upgrade()
    }
}

/// What a library keeps for objects, each as long as its object is there, as a `WeakMap` does it.
#[derive(Debug)]
pub struct WeakValues(WeakTable);

impl Default for WeakValues {
    fn default() -> Self {
        Self(WeakTable::new())
    }
}

impl WeakValues {
    /// The value for an object.
    pub fn get(&self, object: &Object) -> Option<Value> {
        self.0.get(&object.into())
    }

    /// Sets the value for an object, which may be a proxy.
    pub fn set(&self, object: &Object, value: Value) {
        self.0.set(&object.into(), value);
    }
}

/// `new Proxy(target, handler)`.
pub fn create_proxy(target: &Object, handler: &Object) -> Object {
    proxy_create(&target.into(), &handler.into()).expect("both are objects")
}

/// Building the objects of a library.
impl Object {
    /// Defines a property that is a plain value.
    pub fn define_value(
        &self,
        key: impl Into<PropertyKey>,
        value: impl Into<Value>,
        attributes: Attributes,
    ) {
        self.define(key, value.into(), attributes);
    }

    /// Defines functions that are enumerable, as in an object literal, with their names, lengths
    /// and code.
    pub fn define_functions(&self, functions: &[(&str, u32, Code)]) {
        for (name, length, code) in functions {
            self.define(*name, native_method(*name, *length, *code), Attributes::ALL);
        }
    }

    /// Defines functions that aren't enumerable, as in a class.
    pub fn define_methods(&self, methods: &[(&str, u32, Code)]) {
        self.methods(methods);
    }

    /// Defines a method under a symbol, which isn't enumerable.
    pub fn define_symbol_method(&self, symbol: Symbol, length: u32, code: Code) {
        self.symbol_method(symbol, length, code);
    }

    /// Defines a getter, and a setter if there is one, with the attributes given.
    pub fn define_accessor(
        &self,
        key: impl Into<PropertyKey>,
        get: Code,
        set: Option<Code>,
        attributes: Attributes,
    ) {
        let key = key.into();
        let getter = native_method(key.prefixed("get"), 0, get);
        let setter = set.map(|set| native_method(key.prefixed("set"), 1, set));
        self.store(
            &key,
            Property {
                value: PropertyValue::Accessor(getter, setter.into()),
                attributes: Attributes {
                    writable: false,
                    ..attributes
                },
            },
        );
    }
}
