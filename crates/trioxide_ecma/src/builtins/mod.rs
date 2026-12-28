//! The built-in objects (ECMA-262 §19-28), one module per section.

pub(crate) use atomics::forget_waiters;

pub(crate) mod array;
pub(crate) mod async_iterator;
mod atomics;
mod base64;
mod bigint;
mod boolean;
pub(crate) mod collections;
pub(crate) mod common;
pub(crate) mod date;
pub mod direct;
mod disposable;
pub(crate) mod dom_exception;
mod errors;
pub mod events;
pub(crate) mod function;
pub mod global;
#[cfg(feature = "intl")]
pub(crate) mod intl;
pub(crate) mod iterator;
pub(crate) mod json;
pub(crate) mod known_date;
pub mod math;
pub(crate) mod message;
pub mod number;
mod object;
pub(crate) mod own_date;
pub(crate) mod promise;
mod reflect;
pub(crate) mod regexp;
#[cfg(feature = "interpret")]
mod shadow_realm;
mod shared_memory;
pub(crate) mod string;
pub(crate) mod structured_clone;
mod symbol;
#[cfg(feature = "temporal")]
pub(crate) mod temporal;
pub(crate) mod typed_array;
pub(crate) mod typed_element;
pub(crate) mod visit;
pub(crate) mod web;
pub(crate) mod wire;

pub(crate) use self::symbol::symbol_for;

use std::{
    any::Any,
    cell::{Cell, RefCell, UnsafeCell},
    fmt,
    mem::MaybeUninit,
    ptr::NonNull,
    rc::Rc,
};

pub(crate) use self::{
    array::push,
    function::{is_apply, is_call, is_has_instance},
};
use crate::{
    Attributes, BigInt, Binding, Call, Completion, JsString, Object, Property, PropertyKey,
    PropertyValue, Symbol, Value,
    array::Array,
    coroutine::{AsyncGenerator, Suspended},
    create_data_property_or_throw, error,
    face::FacedInstance,
    function::{BoundFunction, Function, get_prototype_from_constructor},
    object::Namespace,
    promise::Promise,
    properties::Slot,
    proxy::Proxy,
    realm::Intrinsics,
    trace::{Trace, Tracer},
};

/// Number of property slots stored inside `Slots::Ordinary` without extra allocation.
pub(crate) const INLINE_SLOTS: usize = 3;

/// Inline property slot storage owned by an ordinary object's `Slots::Ordinary`.
/// Wrapped in `UnsafeCell` so forming `&Slots` never aliases mutable slot memory.
pub(crate) struct InlineSlots(UnsafeCell<[MaybeUninit<Slot>; INLINE_SLOTS]>);

impl InlineSlots {
    #[inline]
    pub(crate) const fn new() -> Self {
        Self(UnsafeCell::new(
            [const { MaybeUninit::uninit() }; INLINE_SLOTS],
        ))
    }

    #[inline]
    pub(crate) const fn as_mut_ptr(&self) -> NonNull<Slot> {
        // SAFETY: `UnsafeCell::get` returns a non-null pointer to the inline array.
        unsafe { NonNull::new_unchecked(self.0.get().cast::<Slot>()) }
    }
}

impl fmt::Debug for InlineSlots {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InlineSlots")
    }
}

/// An object's internal slots, which also say what kind of object it is.
#[derive(Debug)]
pub(crate) enum Slots {
    /// An `AbortController`'s signal.
    AbortController(Object),
    Ordinary(InlineSlots),
    /// The `arguments` of a function.
    Arguments(Box<Arguments>),
    Array(Array),
    ArrayBuffer(Box<typed_array::Buffer>),
    AsyncGenerator(Box<AsyncGenerator>),
    BigInt(BigInt),
    Boolean(bool),
    /// An instance of a struct.
    Boxed(crate::boxed::Boxed),
    BoundFunction(Box<BoundFunction>),
    Date(Cell<f64>),
    DataView(typed_array::View),
    DisposableStack(Box<disposable::DisposableStack>),
    /// Whether it has its `stack` already, which it is given when something first reads that.
    Error(RefCell<Option<JsString>>),
    Event(Box<events::Event>),
    EventTarget(Box<events::EventTarget>),
    /// What `unregister` can be given.
    FinalizationRegistry(collections::WeakTable),
    Function(Box<Function>),
    Generator(Suspended),
    /// What a library made of Rust keeps in it, which refers to no objects.
    Host(Box<dyn Any>),
    /// The object is the face of an instance (`face.rs`).
    Instance(FacedInstance),
    #[cfg(feature = "intl")]
    Intl(Box<intl::IntlSlots>),
    Iterator(Box<iterator::BuiltinIterator>),
    Map(collections::Table),
    Namespace(Namespace),
    Number(f64),
    Promise(Promise),
    Proxy(Proxy),
    RawJson,
    /// With the realm whose `RegExp.prototype.compile` can change it, if one can.
    RegExp(RefCell<Rc<regexp::RegExp>>, Option<&'static Intrinsics>),
    Set(collections::Table),
    String(JsString),
    Symbol(Symbol),
    #[cfg(feature = "temporal")]
    Temporal(Box<temporal::TemporalSlots>),
    TextDecoder(Box<web::TextDecoder>),
    /// What `setTimeout` and the like return.
    Timer(Box<crate::host::TimerSlots>),
    /// Which has many fields, and every object has room for the largest of these.
    TypedArray(Box<typed_array::TypedArray>),
    WeakMap(collections::WeakTable),
    WeakRef(collections::WeakTarget),
    WeakSet(collections::WeakTable),
}

/// The elements and `callee` that `arguments` starts with.
type FirstArguments = (Box<[Value]>, Option<Object>);

/// The internal slots of a function's `arguments`.
#[derive(Debug)]
pub(crate) struct Arguments {
    /// The one of the function.
    pub(crate) realm: &'static Intrinsics,
    /// The parameters that sloppy code ties to its elements.
    pub(crate) mapped: RefCell<Vec<Option<Binding>>>,
    /// The elements and `callee`, whose getter throws if there is none, until they become
    /// properties.
    pub(crate) initial: RefCell<Option<FirstArguments>>,
}

impl Trace for Arguments {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        for parameter in self.mapped.borrow().iter().flatten() {
            parameter.trace(tracer);
        }
        tracer.cell(&self.initial);
    }
}

impl Arguments {
    /// The value of a property that the object started with, if nothing looked at any other
    /// since.
    pub(crate) fn first(&self, key: &PropertyKey) -> Option<Value> {
        let initial = self.initial.borrow();
        let (elements, _) = initial.as_ref()?;
        match key {
            PropertyKey::Index(index) => {
                let element = elements.get(*index as usize)?;
                let mapped = self.mapped.borrow();
                let parameter = mapped.get(*index as usize).and_then(Option::as_ref);
                Some(parameter.map_or_else(|| element.clone(), Binding::value))
            }
            _ if key.is_length() => Some(elements.len().into()),
            _ => None,
        }
    }

    /// Gives `object`, which has this, the properties that it starts with.
    pub(crate) fn materialize(&self, object: &Object) {
        let Some((elements, callee)) = self.initial.take() else {
            return;
        };
        let define = |key: &PropertyKey, value, attributes| {
            object.define_on_map(key, Property::data(value, attributes));
        };
        define(
            &crate::key!("length"),
            elements.len().into(),
            Attributes::HIDDEN,
        );
        for (index, value) in elements.into_iter().enumerate() {
            define(&PropertyKey::from_index(index), value, Attributes::ALL);
        }
        let values = self.realm.array_values().into();
        define(&Symbol::iterator().into(), values, Attributes::HIDDEN);
        let key = crate::key!("callee");
        if let Some(callee) = callee {
            define(&key, callee.into(), Attributes::HIDDEN);
        } else {
            let thrower = Value::from(&self.realm.throw_type_error);
            object.define_on_map(
                &key,
                Property {
                    value: PropertyValue::Accessor(thrower.clone(), thrower),
                    attributes: Attributes::NONE,
                },
            );
        }
    }
}

/// Lists every variant, so that a new one can't be forgotten: one that can hold objects or
/// bindings has to report them.
impl Trace for Slots {
    #[inline]
    fn trace(&self, tracer: &mut Tracer<'_>) {
        // Most objects.
        if !matches!(self, Self::Ordinary(_)) {
            self.trace_others(tracer);
        }
    }
}

impl Slots {
    /// Creates ordinary object internal slots with inline property slot storage.
    #[inline]
    pub(crate) const fn ordinary() -> Self {
        Self::Ordinary(InlineSlots::new())
    }

    fn trace_others(&self, tracer: &mut Tracer<'_>) {
        match self {
            Self::AbortController(signal) => signal.trace(tracer),
            Self::Arguments(arguments) => arguments.trace(tracer),
            Self::Array(array) => array.trace(tracer),
            Self::AsyncGenerator(generator) => generator.trace(tracer),
            Self::BoundFunction(function) => function.trace(tracer),
            Self::DataView(view) => view.trace(tracer),
            Self::DisposableStack(stack) => stack.trace(tracer),
            Self::Event(event) => event.trace(tracer),
            Self::EventTarget(target) => target.trace(tracer),
            Self::Function(function) => function.trace(tracer),
            Self::Instance(instance) => instance.trace(tracer),
            #[cfg(feature = "intl")]
            Self::Intl(slots) => slots.trace(tracer),
            Self::Iterator(iterator) => iterator.trace(tracer),
            Self::Map(table) | Self::Set(table) => table.trace(tracer),
            Self::Namespace(it) => it.exports.values().for_each(|export| export.trace(tracer)),
            Self::Promise(promise) => promise.trace(tracer),
            Self::Proxy(proxy) => proxy.trace(tracer),
            Self::Timer(timer) => timer.trace(tracer),
            Self::TypedArray(array) => array.trace(tracer),
            Self::FinalizationRegistry(table) | Self::WeakMap(table) | Self::WeakSet(table) => {
                table.trace(tracer);
            }
            #[cfg(feature = "temporal")]
            Self::Temporal(_) => {}
            Self::Generator(body) => body.trace(tracer),
            // Weak references aren't counted.
            Self::Host(_)
            | Self::WeakRef(_)
            | Self::Ordinary(_)
            | Self::ArrayBuffer(_)
            | Self::BigInt(_)
            | Self::Boolean(_)
            | Self::Boxed(_)
            | Self::Date(_)
            | Self::Error(_)
            | Self::Number(_)
            | Self::RawJson
            | Self::RegExp(..)
            | Self::String(_)
            | Self::Symbol(_)
            | Self::TextDecoder(_) => {}
        }
    }
}

/// `JSON.stringify(value)`.
pub(crate) fn json_stringify(value: &Value) -> Completion {
    json::stringify(value, &Value::Undefined, &Value::Undefined)
}

/// Sets up every built-in object of a realm.
pub(crate) fn set_up(realm: &Intrinsics) {
    object::set_up(realm);
    function::set_up(realm);
    errors::set_up(realm);
    dom_exception::set_up(realm);
    symbol::set_up(realm);
    boolean::set_up(realm);
    number::set_up(realm);
    bigint::set_up(realm);
    math::set_up(realm);
    date::set_up(realm);
    string::set_up(realm);
    regexp::set_up(realm);
    iterator::set_up(realm);
    async_iterator::set_up(realm);
    array::set_up(realm);
    collections::set_up(realm);
    promise::set_up(realm);
    json::set_up(realm);
    reflect::set_up(realm);
    typed_array::set_up(realm);
    atomics::set_up(realm);
    disposable::set_up(realm);
    global::set_up(realm);
    #[cfg(feature = "interpret")]
    shadow_realm::set_up(realm);
    structured_clone::set_up(realm);
    events::set_up(realm);
    web::set_up(realm);
    #[cfg(feature = "intl")]
    intl::set_up(realm);
    #[cfg(feature = "temporal")]
    temporal::set_up(realm);
    crate::host::set_up(realm);
}

/// `OrdinaryCreateFromConstructor`, for a constructor that needs `new`.
fn create_from_constructor(
    call: &Call<'_>,
    name: &str,
    default: &Object,
    slots: Slots,
) -> Completion<Object> {
    let Some(new_target) = call.new_target else {
        return Err(error::type_error(&format!(
            "Constructor {name} requires 'new'"
        )));
    };
    let prototype = get_prototype_from_constructor(new_target, default)?;
    Ok(Object::with_slots(Some(prototype), slots))
}

/// The setter of a property of the prototype `home`, which gives objects that inherit it one of
/// their own (`SetterThatIgnoresPrototypeProperties`, ECMA-262 §7.3.36).
fn set_own(call: &Call<'_>, home: &Object, key: &PropertyKey) -> Completion {
    let Value::Object(this) = call.this else {
        let value = error::describe(call.this);
        return Err(error::type_error(&format!("{value} is not an object")));
    };
    if this == home {
        return Err(error::type_error(
            "Cannot assign to this property on this object",
        ));
    }
    if this.get_own_property(key)?.is_none() {
        create_data_property_or_throw(this, key, call.argument(0))?;
    } else {
        crate::set(this, key, call.argument(0))?;
    }
    Ok(Value::Undefined)
}

/// The error for a method called on something else.
fn incompatible_receiver(method: &str, value: &Value) -> crate::Throw {
    error::type_error(&format!(
        "Method {method} called on incompatible receiver {}",
        error::describe(value)
    ))
}

/// The callback argument of an iteration method.
/// An object without a prototype that has `values` at `keys`.
fn create_keyed(
    keys: &[PropertyKey],
    values: impl IntoIterator<Item = Value>,
) -> Completion<Object> {
    let object = Object::create(None);
    for (key, value) in keys.iter().zip(values) {
        create_data_property_or_throw(&object, key, value)?;
    }
    Ok(object)
}

fn callback(call: &Call<'_>, index: usize) -> Completion {
    let callback = call.argument(index);
    if callback.as_callable().is_none() {
        return Err(error::type_error(&format!(
            "{} is not a function",
            error::describe(&callback)
        )));
    }
    Ok(callback)
}
