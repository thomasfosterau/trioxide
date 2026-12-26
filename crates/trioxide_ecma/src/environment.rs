//! Bindings of Environment Records (ECMA-262 §9.1).
//!
//! The compiler resolves every name, so there are no records at run time, only their bindings.
//! A variable no closure captures is a plain Rust variable on the stack; the rest are
//! [`Binding`]s, which every closure over the variable shares.

use std::{
    any::Any,
    cell::RefCell,
    rc::{Rc, Weak},
    thread::LocalKey,
};

use crate::{
    Completion, Holder, PrivateName, Throw, Value, error,
    heap::{self, Header},
    instance::{Cyclic, Instance, Nullable},
    operations::disproved,
    path::Path,
    trace::{Reference, Trace, Tracer},
};

/// A binding several functions can share.
#[derive(Debug, Clone)]
pub struct Binding(Rc<Data>);

#[derive(Debug)]
struct Data {
    header: Header,
    value: RefCell<Option<Held>>,
}

/// What a binding holds.
#[derive(Debug, Clone)]
enum Held {
    Value(Value),
    /// The instance of a class that can't lead back to the binding.
    Instance(Rc<dyn Any>),
    /// One that can.
    Cyclic(Rc<dyn Cyclic>),
}

impl Held {
    /// The value of a binding for values.
    #[inline]
    fn value(&self) -> &Value {
        match self {
            Self::Value(value) => value,
            Self::Instance(_) | Self::Cyclic(_) => {
                unreachable!("the compiler keeps instances out of values")
            }
        }
    }
}

impl Trace for Held {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        match self {
            Self::Value(value) => value.trace(tracer),
            Self::Instance(_) => {}
            Self::Cyclic(instance) => tracer.instance(instance),
        }
    }
}

/// A reference that doesn't keep its binding alive.
pub(crate) struct WeakBinding(Weak<Data>);

impl WeakBinding {
    pub(crate) fn upgrade(&self) -> Option<Binding> {
        self.0.upgrade().map(Binding)
    }
}

impl Binding {
    fn with(value: Option<Value>) -> Self {
        Self(Rc::new(Data {
            header: Header::new(),
            value: RefCell::new(value.map(Held::Value)),
        }))
    }

    pub(crate) fn header(&self) -> &Header {
        &self.0.header
    }

    pub(crate) fn strong_count(&self) -> usize {
        Rc::strong_count(&self.0)
    }

    pub(crate) fn downgrade(&self) -> WeakBinding {
        WeakBinding(Rc::downgrade(&self.0))
    }

    /// Has to be called whenever the binding starts to refer to `value`.
    fn will_hold(&self, value: &Value) {
        if self.0.header.is_older_than(value) {
            heap::add_candidate(Reference::Binding(self));
        }
    }

    /// `CreateMutableBinding` or `CreateImmutableBinding`: a binding without a value, which
    /// can't be used until it is initialised.
    pub fn uninitialized() -> Self {
        Self::with(None)
    }

    /// A binding that starts with a value.
    pub fn new(value: Value) -> Self {
        Self::with(Some(value))
    }

    /// `InitializeBinding`, in the scope that declares the binding.
    pub fn initialize(&self, value: Value) {
        if self.strong_count() > 1 {
            self.will_hold(&value);
        } else if self.0.header.is_older_than(&value) {
            // Nothing captured the binding yet.
            self.0.header.renew();
        }
        let _old = self.0.value.replace(Some(Held::Value(value)));
    }

    /// Initialises or assigns a binding for instances of a class that can't lead back to it.
    pub fn hold<T: 'static>(&self, value: Nullable<T>) {
        let held = if value.is_object() {
            Held::Instance(value.known().into_rc())
        } else {
            Held::Value(value.nullish())
        };
        let _old = self.0.value.replace(Some(held));
    }

    /// Initialises or assigns a binding for instances of a class that can.
    pub fn hold_cyclic<T: Cyclic>(&self, value: Nullable<T>) {
        let held = if let Some(instance) = value.object() {
            if self.0.header.is_older_than_node(instance.header()) {
                if self.strong_count() > 1 {
                    heap::add_candidate(Reference::Binding(self));
                } else {
                    self.0.header.renew();
                }
            }
            Held::Cyclic(value.known().into_rc())
        } else {
            Held::Value(value.nullish())
        };
        let _old = self.0.value.replace(Some(held));
    }

    /// A binding that starts with an instance, as `hold` holds it.
    pub fn holding<T: 'static>(value: Nullable<T>) -> Self {
        let binding = Self::uninitialized();
        binding.hold(value);
        binding
    }

    /// A binding that starts with an instance, as `hold_cyclic` holds it.
    pub fn holding_cyclic<T: Cyclic>(value: Nullable<T>) -> Self {
        let binding = Self::uninitialized();
        binding.hold_cyclic(value);
        binding
    }

    /// The value of a binding for instances, or `undefined` before it has one.
    pub fn instance<T: 'static>(&self) -> Nullable<T> {
        let instance: Rc<dyn Any> = match &*self.0.value.borrow() {
            None => return Nullable::UNDEFINED,
            Some(Held::Value(value)) => return Nullable::from_nullish(value),
            Some(Held::Instance(instance)) => instance.clone(),
            Some(Held::Cyclic(instance)) => instance.clone(),
        };
        match instance.downcast() {
            Ok(instance) => Nullable::of(Instance::from_rc(instance)),
            Err(_) => unreachable!("the compiler knows the binding's class"),
        }
    }

    /// As `instance`, for a binding called `name` that always holds an instance once it is
    /// initialised. Throws a `ReferenceError` before that.
    pub fn known_instance<T: 'static>(&self, name: &str) -> Completion<Instance<T>> {
        let instance = self.instance().into_object();
        instance.ok_or_else(|| uninitialized(name))
    }

    /// `GetBindingValue`: throws a `ReferenceError` before initialisation.
    #[inline]
    pub fn get(&self, name: &str) -> Completion {
        self.path_of(name).map(Path::value)
    }

    /// The value of a binding the compiler knows is initialised.
    #[inline]
    pub fn value(&self) -> Value {
        self.peek().cloned().unwrap_or(Value::Undefined)
    }

    /// The start of a chain of property reads at the value, which the compiler knows is
    /// initialised.
    #[inline]
    pub fn path(&self) -> Path<'_> {
        Path::At(self.lasting())
    }

    /// The same, but throws a `ReferenceError` before initialisation.
    #[inline]
    pub fn path_of(&self, name: &str) -> Completion<Path<'_>> {
        self.lasting_of(name).map(Path::At)
    }

    /// The value of a binding that is initialised, and never changes after that.
    #[inline]
    pub fn lasting(&self) -> &Value {
        self.peek().unwrap_or(&Value::Undefined)
    }

    /// The same, but throws a `ReferenceError` before initialisation.
    #[inline]
    pub fn lasting_of(&self, name: &str) -> Completion<&Value> {
        self.peek().ok_or_else(|| uninitialized(name))
    }

    /// The value where it is stored, once it is initialised. Nothing may change the binding
    /// while the reference is used.
    #[inline]
    fn peek(&self) -> Option<&Value> {
        // SAFETY: callers keep to the above.
        let held = unsafe { self.0.value.try_borrow_unguarded() };
        let held = held.expect("nothing reads a binding while it changes");
        held.as_ref().map(Held::value)
    }

    /// The Number that the compiler knows it holds.
    #[inline]
    pub fn number(&self) -> f64 {
        // SAFETY: copying a Number doesn't change any binding.
        match unsafe { self.0.value.try_borrow_unguarded() } {
            Ok(Some(Held::Value(Value::Number(number)))) => number.get(),
            _ => disproved(),
        }
    }

    /// Initialises or assigns a binding that only ever holds Numbers.
    #[inline]
    pub fn set_number(&self, number: f64) {
        *self.0.value.borrow_mut() = Some(Held::Value(Value::number(number)));
    }

    /// `SetMutableBinding`: throws a `ReferenceError` before initialisation.
    pub fn set(&self, name: &str, value: Value) -> Completion<()> {
        self.will_hold(&value);
        let mut slot = self.0.value.borrow_mut();
        if slot.is_none() {
            return Err(uninitialized(name));
        }
        let _old = slot.replace(Held::Value(value));
        drop(slot);
        Ok(())
    }

    /// Traces what the binding refers to.
    pub(crate) fn trace_contents(&self, tracer: &mut Tracer<'_>) {
        tracer.cell(&self.0.value);
    }

    /// The private name this binding holds.
    pub fn private_name(&self) -> PrivateName {
        PrivateName::from_value(self.value())
    }

    /// One iteration's part of `CreatePerIterationEnvironment`: a new binding with the same
    /// value.
    #[must_use]
    pub fn copy(&self) -> Self {
        let copy = Self::with(None);
        copy.0.value.replace(self.0.value.borrow().clone());
        copy
    }

    /// `BindThisValue`, for the `this` of a derived class's constructor.
    pub fn bind_this(&self, this: Value) -> Completion {
        if self.0.value.borrow().is_some() {
            return Err(error::reference_error(
                "Super constructor may only be called once",
            ));
        }
        // Not `initialize`: an arrow function that captured `this` can call `super`.
        self.will_hold(&this);
        self.0.value.replace(Some(Held::Value(this.clone())));
        Ok(this)
    }

    /// `GetThisBinding` in a derived class's constructor.
    pub fn this(&self) -> Completion {
        let held = self.0.value.borrow();
        let this = held.as_ref().map(|held| held.value().clone());
        this.ok_or_else(|| {
            error::reference_error(
                "Must call super constructor in derived class before accessing 'this' or \
                 returning from derived constructor",
            )
        })
    }
}

#[cold]
pub(crate) fn uninitialized(name: &str) -> Throw {
    error::reference_error(&format!("Cannot access '{name}' before initialization"))
}

/// Assigning to a `const`.
pub fn assign_to_constant<T>() -> Completion<T> {
    Err(error::type_error("Assignment to constant variable."))
}

/// A module's top-level bindings: like [`Binding`], for the statics modules keep them in.
pub trait ModuleBinding {
    /// See [`Binding::initialize`].
    fn initialize(&'static self, value: Value);
    /// See [`Binding::get`].
    fn get(&'static self, name: &str) -> Completion;
    /// See [`Binding::value`].
    fn value(&'static self) -> Value;
    /// See [`Binding::path`].
    fn path(&'static self) -> Path<'static>;
    /// See [`Binding::path_of`].
    fn path_of(&'static self, name: &str) -> Completion<Path<'static>>;
    /// See [`Binding::lasting`].
    fn lasting(&'static self) -> &'static Value;
    /// See [`Binding::lasting_of`].
    fn lasting_of(&'static self, name: &str) -> Completion<&'static Value>;
    /// See [`Binding::number`].
    fn number(&'static self) -> f64;
    /// See [`Binding::set_number`].
    fn set_number(&'static self, number: f64);
    /// See [`Binding::set`].
    fn set(&'static self, name: &str, value: Value) -> Completion<()>;
    /// See [`Binding::private_name`].
    fn private_name(&'static self) -> PrivateName;
    /// The binding itself, for module namespace objects.
    fn binding(&'static self) -> Binding;
}

impl Holder for &Binding {
    #[inline]
    fn look<R>(self, look: impl FnOnce(&Value) -> R) -> R {
        // SAFETY: `look` doesn't change the binding, which its callers promise.
        match unsafe { self.0.value.try_borrow_unguarded() } {
            Ok(Some(Held::Value(value))) => look(value),
            _ => look(&self.value()),
        }
    }
}

impl Holder for &'static LocalKey<Binding> {
    #[inline]
    fn look<R>(self, look: impl FnOnce(&Value) -> R) -> R {
        self.with(|binding| binding.look(look))
    }
}

impl ModuleBinding for LocalKey<Binding> {
    fn initialize(&'static self, value: Value) {
        self.with(|binding| binding.initialize(value));
    }

    fn get(&'static self, name: &str) -> Completion {
        self.with(|binding| binding.get(name))
    }

    fn value(&'static self) -> Value {
        self.with(Binding::value)
    }

    #[inline]
    fn path(&'static self) -> Path<'static> {
        Path::At(self.lasting())
    }

    #[inline]
    fn path_of(&'static self, name: &str) -> Completion<Path<'static>> {
        self.lasting_of(name).map(Path::At)
    }

    #[inline]
    fn lasting(&'static self) -> &'static Value {
        peek_static(self).unwrap_or(&Value::Undefined)
    }

    #[inline]
    fn lasting_of(&'static self, name: &str) -> Completion<&'static Value> {
        peek_static(self).ok_or_else(|| uninitialized(name))
    }

    fn set(&'static self, name: &str, value: Value) -> Completion<()> {
        self.with(|binding| binding.set(name, value))
    }

    fn number(&'static self) -> f64 {
        self.with(Binding::number)
    }

    fn set_number(&'static self, number: f64) {
        self.with(|binding| binding.set_number(number));
    }

    fn private_name(&'static self) -> PrivateName {
        self.with(Binding::private_name)
    }

    fn binding(&'static self) -> Binding {
        self.with(Clone::clone)
    }
}

/// The value of a module's binding where it is stored, once it is initialised. Nothing may change
/// the binding while the reference is used.
#[inline]
fn peek_static(binding: &'static LocalKey<Binding>) -> Option<&'static Value> {
    let value = binding.with(|binding| binding.peek().map(std::ptr::from_ref));
    // SAFETY: the binding lives as long as its thread runs the program, and callers don't change
    // it.
    value.map(|value| unsafe { &*value })
}

/// Declares a module's top-level bindings.
#[macro_export]
macro_rules! module_environment {
    ($($name:ident),* $(,)?) => {
        // Each on its own, as `thread_local!` recurses for every other it declares.
        $(::std::thread_local! {
            pub static $name: $crate::Binding = $crate::Binding::uninitialized();
        })*
    };
}
