//! Instances of structs where the program needs a value: one that it throws, above all.
//!
//! The value is an object that holds the instance. Code that knows the class, like what follows
//! `error instanceof Failure`, gets the instance back. Any other code finds the properties that
//! the object would have, which it is given once something looks for them.

use std::{
    any::{Any, TypeId},
    cell::{Cell, RefCell},
};

use rustc_hash::FxHashMap;

use crate::{
    Attributes, Object, Value,
    builtins::Slots,
    copy::{Copies, CopyStruct},
    error::error_stack,
    instance::{Instance, Nullable},
    key,
    object::WeakObject,
    realm::intrinsics,
    string::JsString,
};

/// A class as the objects that hold its instances show it.
#[derive(Debug)]
pub struct BoxedClass {
    /// What it is called.
    pub name: &'static str,
    /// What it extends.
    pub extends: Parent,
}

/// What a class extends.
#[derive(Debug, Clone, Copy)]
pub enum Parent {
    /// No class.
    Nothing,
    /// One of the same struct, by its number.
    Class(usize),
    /// `Error` or one of the language's classes that extend it.
    Error(&'static str),
}

/// A struct whose instances can be in objects.
pub trait BoxStruct: CopyStruct {
    /// The classes whose instances are of this struct.
    const CLASSES: &'static [BoxedClass];
    /// Whether its fields never change once the constructor is done.
    const IS_FIXED: bool;

    /// The number of the instance's class.
    fn class(&self) -> usize {
        0
    }

    /// Where it keeps the object that holds it.
    fn carrier(&self) -> &Carrier;

    /// What it has as an error, with its `message`.
    fn error(&self) -> Option<(&ErrorPart, JsString)> {
        None
    }
}

/// Where an instance keeps the object that holds it, so that there is only one.
#[derive(Debug, Default)]
pub struct Carrier(RefCell<Holding>);

#[derive(Debug, Default)]
enum Holding {
    #[default]
    Nothing,
    Weak(WeakObject),
    /// The program gave the object properties, which would go with it.
    Kept(Object),
}

/// What an error has besides the fields that its class gives it.
#[derive(Debug, Default)]
pub struct ErrorPart {
    /// The name and message that `stack` starts with. The name is that of the language's class
    /// unless `Error.captureStackTrace` finds another.
    name: RefCell<Option<JsString>>,
    message: RefCell<Option<JsString>>,
    /// The second argument of `Error`.
    options: RefCell<Value>,
}

impl ErrorPart {
    /// `super(message)`.
    #[inline]
    pub fn start(&self, message: &JsString) {
        self.message.replace(Some(message.clone()));
    }

    /// `super(message, options)`.
    pub fn start_with(&self, message: &JsString, options: Value) {
        self.start(message);
        self.options.replace(options);
    }

    /// `Error.captureStackTrace(this)`.
    pub fn capture(&self, name: Option<JsString>, message: &JsString) {
        self.start(message);
        self.name.replace(name);
    }

    fn define(&self, object: &Object, class: &str, message: &JsString) {
        let name = self.name.borrow();
        let name = name
            .as_ref()
            .map_or_else(|| class.into(), JsString::to_string);
        let first = self.message.borrow();
        let stack = first.as_ref().map(ToString::to_string);
        let stack = error_stack(&name, &stack.unwrap_or_default());
        object.define(key!("stack"), stack.into(), Attributes::HIDDEN);
        if first.is_some() || !message.is_empty() {
            let message = Value::String(message.clone());
            object.define(key!("message"), message, Attributes::HIDDEN);
        }
        if let Value::Object(options) = &*self.options.borrow()
            && let Ok(true) = options.has_property(&key!("cause"))
            && let Ok(cause) = options.get(&key!("cause"), &options.into())
        {
            object.define(key!("cause"), cause, Attributes::HIDDEN);
        }
    }
}

/// What `Error` makes of its first argument, where that isn't known to be a String.
pub fn error_message(message: &Value) -> crate::Completion<JsString> {
    if message.is_undefined() {
        return Ok(JsString::empty());
    }
    crate::to_string(message)
}

/// An instance in an object.
pub(crate) struct Boxed {
    instance: Box<dyn AnyInstance>,
    state: Cell<State>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// The object has no properties yet.
    Empty,
    /// It is being given them.
    Filling,
    /// It has those of the instance, which could have changed since.
    Filled,
    /// It has them for good.
    Final,
}

impl std::fmt::Debug for Boxed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Boxed")
    }
}

/// An instance of any struct.
trait AnyInstance: Any {
    /// Gives the object the properties. Returns whether they stay the same.
    fn fill(&self, object: &Object) -> bool;

    fn is_error(&self) -> bool;

    fn keep(&self, object: &Object);
}

impl<T: BoxStruct> AnyInstance for Instance<T> {
    fn fill(&self, object: &Object) -> bool {
        if let Some((error, message)) = self.error() {
            error.define(object, built_in::<T>(self.class()), &message);
        }
        CopyStruct::fill(&**self, object, &mut Copies::lazy());
        T::IS_FIXED
    }

    fn is_error(&self) -> bool {
        self.error().is_some()
    }

    fn keep(&self, object: &Object) {
        *self.carrier().0.borrow_mut() = Holding::Kept(object.clone());
    }
}

/// An instance that something in an object refers to. The object is only a copy, for code that
/// looks at all there is.
struct Inner<T: CopyStruct>(Instance<T>);

impl<T: CopyStruct> AnyInstance for Inner<T> {
    fn fill(&self, object: &Object) -> bool {
        self.0.fill(object, &mut Copies::lazy());
        false
    }

    fn is_error(&self) -> bool {
        false
    }

    fn keep(&self, _: &Object) {}
}

impl Boxed {
    fn slots(instance: impl AnyInstance) -> Slots {
        Slots::Boxed(Self {
            instance: Box::new(instance),
            state: Cell::new(State::Empty),
        })
    }

    /// Whether the object is one that `Error` makes.
    pub(crate) fn is_error(&self) -> bool {
        self.instance.is_error()
    }

    /// Gives `object`, which has this, the instance's properties. Returns whether they stay the
    /// same.
    pub(crate) fn materialize(&self, object: &Object) -> bool {
        if matches!(self.state.get(), State::Final | State::Filling) {
            return self.state.get() == State::Final;
        }
        self.state.set(State::Filling);
        let is_final = self.instance.fill(object);
        self.state.set(if is_final {
            State::Final
        } else {
            State::Filled
        });
        is_final
    }

    /// Has to be called when `object`, which has this, gets a property.
    pub(crate) fn extended(&self, object: &Object) {
        if matches!(self.state.get(), State::Final | State::Filled) {
            self.instance.keep(object);
        }
    }
}

/// The language's class that a class extends in the end.
fn built_in<T: BoxStruct>(class: usize) -> &'static str {
    match T::CLASSES[class].extends {
        Parent::Nothing => "Error",
        Parent::Class(parent) => built_in::<T>(parent),
        Parent::Error(name) => name,
    }
}

thread_local! {
    /// The prototypes of classes, by their struct and number.
    static PROTOTYPES: RefCell<FxHashMap<(TypeId, usize), Object>> = RefCell::default();
}

fn prototype_of<T: BoxStruct>(class: usize) -> Object {
    let key = (TypeId::of::<T>(), class);
    if let Some(prototype) = PROTOTYPES.with_borrow(|all| all.get(&key).cloned()) {
        return prototype;
    }
    let realm = intrinsics();
    let BoxedClass { name, extends } = &T::CLASSES[class];
    let parent = match extends {
        Parent::Nothing => realm.object_prototype.clone(),
        Parent::Class(parent) => prototype_of::<T>(*parent),
        Parent::Error("TypeError") => realm.type_error_prototype.clone(),
        Parent::Error("RangeError") => realm.range_error_prototype.clone(),
        Parent::Error("SyntaxError") => realm.syntax_error_prototype.clone(),
        Parent::Error("ReferenceError") => realm.reference_error_prototype.clone(),
        Parent::Error(_) => realm.error_prototype.clone(),
    };
    let prototype = Copies::prototype(name, Object::create(Some(parent)));
    PROTOTYPES.with_borrow_mut(|all| all.insert(key, prototype.clone()));
    prototype
}

impl<T: BoxStruct> Instance<T> {
    /// The object that holds the instance.
    pub fn boxed(&self) -> Value {
        let carrier = self.carrier();
        let known = match &*carrier.0.borrow() {
            Holding::Nothing => None,
            Holding::Weak(object) => object.upgrade(),
            Holding::Kept(object) => Some(object.clone()),
        };
        if let Some(object) = known {
            return object.into();
        }
        let prototype = prototype_of::<T>(self.class());
        let object = Object::with_slots(Some(prototype), Boxed::slots(self.clone()));
        *carrier.0.borrow_mut() = Holding::Weak(object.downgrade());
        object.into()
    }
}

impl<T: BoxStruct> Nullable<T> {
    /// The object that holds the instance, or the value that it is instead.
    pub fn boxed(&self) -> Value {
        match self.object() {
            Some(instance) => instance.boxed(),
            None => self.nullish(),
        }
    }
}

/// An object for an instance that others refer to.
pub(crate) fn inner<T: CopyStruct>(instance: &Instance<T>, prototype: Option<Object>) -> Object {
    Object::with_slots(prototype, Boxed::slots(Inner(instance.clone())))
}

/// The instance of this struct that a value holds, if it does.
#[inline]
pub fn unboxed<T: BoxStruct>(value: &Value) -> Option<&Instance<T>> {
    let Value::Object(object) = value else {
        return None;
    };
    let Slots::Boxed(boxed) = object.slots() else {
        return None;
    };
    let instance: &dyn Any = &*boxed.instance;
    instance.downcast_ref()
}

/// The same where the program found out that it does.
#[inline]
pub fn known_unboxed<T: BoxStruct>(value: &Value) -> &Instance<T> {
    match unboxed(value) {
        Some(instance) => instance,
        None => unreachable!("the program found out that this is an instance"),
    }
}
