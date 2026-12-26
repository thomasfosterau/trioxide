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
    Attributes, Completion, Object, PropertyKey, Value,
    builtins::Slots,
    copy::{Copies, CopyStruct},
    error::current_stack,
    instance::{Instance, Nullable},
    key,
    list::OptionalString,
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

    /// What it is as an error, if it is one.
    fn error(&self) -> Option<ShownError<'_>> {
        None
    }

    /// Gives it another `message`, if it is an error.
    fn set_message(&self, _message: JsString) {}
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
    /// Whether `Error` got a message, so that the error has one of its own.
    has_message: Cell<bool>,
    cause: RefCell<Option<Value>>,
    /// The `stack`, which is made when something first reads it, from what the error has then.
    stack: RefCell<Option<JsString>>,
}

/// An error, as the objects that hold it show it.
#[derive(Debug)]
pub struct ShownError<'e> {
    /// What only errors have.
    pub part: &'e ErrorPart,
    /// The `message`.
    pub message: JsString,
}

impl ErrorPart {
    /// `super(message, options)`. Returns the `message` that the error has.
    #[inline]
    pub fn start(&self, message: OptionalString, options: &Value) -> Completion<JsString> {
        if let Value::Object(options) = options {
            self.find_cause(options)?;
        }
        if message.is_undefined() {
            return Ok(JsString::empty());
        }
        self.has_message.set(true);
        Ok(message.known_string())
    }

    #[cold]
    fn find_cause(&self, options: &Object) -> Completion<()> {
        if options.has_property(&key!("cause"))? {
            let cause = options.get(&key!("cause"), &options.into())?;
            self.cause.replace(Some(cause));
        }
        Ok(())
    }
}

impl ShownError<'_> {
    /// Gives an object what `Error` gives it. The `stack` comes later.
    fn define(&self, object: &Object, is_new: bool) {
        if is_new {
            object.define(key!("stack"), Value::Undefined, Attributes::HIDDEN);
        }
        if self.part.has_message.get() {
            let message = Value::String(self.message.clone());
            object.define(key!("message"), message, Attributes::HIDDEN);
        }
        if let Some(cause) = &*self.part.cause.borrow() {
            object.define(key!("cause"), cause.clone(), Attributes::HIDDEN);
        }
    }

    /// Gives it the message if `Error` didn't get one, but something assigned it.
    fn define_assigned(&self, object: &Object) {
        if !self.part.has_message.get() && !self.message.is_empty() {
            let message = Value::String(self.message.clone());
            object.define(key!("message"), message, Attributes::ALL);
        }
    }

    /// The `stack`, given the object that shows it.
    fn stack(&self, object: &Object) -> JsString {
        if let Some(stack) = &*self.part.stack.borrow() {
            return stack.clone();
        }
        let stack: JsString = current_stack(object).into();
        self.part.stack.replace(Some(stack.clone()));
        stack
    }
}

/// What `Error` makes of its first argument, where that isn't known to be a String.
pub fn error_message(message: &Value) -> Completion<OptionalString> {
    if message.is_undefined() {
        return Ok(OptionalString::UNDEFINED);
    }
    crate::to_string(message).map(OptionalString::from)
}

/// An instance in an object.
pub(crate) struct Boxed {
    instance: Box<dyn AnyInstance>,
    state: Cell<State>,
    /// Whether the object has its `stack`, for an error.
    has_stack: Cell<bool>,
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
    fn fill(&self, object: &Object, is_new: bool) -> bool;

    fn is_error(&self) -> bool;

    fn stack(&self, object: &Object) -> Option<JsString>;

    fn set_message(&self, message: JsString);

    fn keep(&self, object: &Object);
}

impl<T: BoxStruct> AnyInstance for Instance<T> {
    fn fill(&self, object: &Object, is_new: bool) -> bool {
        let error = self.error();
        if let Some(error) = &error {
            error.define(object, is_new);
        }
        CopyStruct::fill(&**self, object, &mut Copies::lazy());
        if let Some(error) = &error {
            error.define_assigned(object);
        }
        T::IS_FIXED
    }

    fn is_error(&self) -> bool {
        self.error().is_some()
    }

    fn stack(&self, object: &Object) -> Option<JsString> {
        Some(self.error()?.stack(object))
    }

    fn set_message(&self, message: JsString) {
        BoxStruct::set_message(&**self, message);
    }

    fn keep(&self, object: &Object) {
        *self.carrier().0.borrow_mut() = Holding::Kept(object.clone());
    }
}

/// An instance that something in an object refers to. The object is only a copy, for code that
/// looks at all there is.
struct Inner<T: CopyStruct>(Instance<T>);

impl<T: CopyStruct> AnyInstance for Inner<T> {
    fn fill(&self, object: &Object, _: bool) -> bool {
        self.0.fill(object, &mut Copies::lazy());
        false
    }

    fn is_error(&self) -> bool {
        false
    }

    fn stack(&self, _: &Object) -> Option<JsString> {
        None
    }

    fn set_message(&self, _: JsString) {}

    fn keep(&self, _: &Object) {}
}

impl Boxed {
    fn slots(instance: impl AnyInstance) -> Slots {
        Slots::Boxed(Self {
            instance: Box::new(instance),
            state: Cell::new(State::Empty),
            has_stack: Cell::new(false),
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
        let is_new = self.state.replace(State::Filling) == State::Empty;
        let is_final = self.instance.fill(object, is_new);
        self.state.set(if is_final {
            State::Final
        } else {
            State::Filled
        });
        is_final
    }

    /// Gives `object`, which has this and the instance's properties, its `stack` if `key` is that.
    pub(crate) fn look(&self, object: &Object, key: &PropertyKey) {
        let state = self.state.get();
        if self.has_stack.get() || state == State::Filling || *key != key!("stack") {
            return;
        }
        self.has_stack.set(true);
        if let Some(stack) = self.instance.stack(object) {
            self.state.set(State::Filling);
            object.define(key!("stack"), Value::String(stack), Attributes::HIDDEN);
            self.state.set(state);
        }
    }

    /// Has to be called when the program gives `object`, which has this, a property.
    pub(crate) fn extended(&self, object: &Object, key: &PropertyKey) {
        if matches!(self.state.get(), State::Final | State::Filled) {
            if *key == key!("stack") {
                self.has_stack.set(true);
            } else if *key == key!("message")
                && let Some(Value::String(message)) = object.stored(key)
            {
                self.instance.set_message(message);
            }
            self.instance.keep(object);
        }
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
