//! Bindings of Environment Records (ECMA-262 §9.1).
//!
//! The compiler resolves every name, so there are no records at run time, only their bindings.
//! A variable no closure captures is a plain Rust variable on the stack; the rest are
//! [`Binding`]s, which every closure over the variable shares.

use std::{
    cell::{OnceCell, RefCell},
    rc::Rc,
    thread::LocalKey,
};

use crate::{
    Completion, Holder, JsString, PrivateName, Throw, Value,
    closure::Kept,
    error,
    heap::{self, Header},
    instance::{Cyclic, Instance, Nullable},
    mixed::Mixed,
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

impl Data {
    /// Replaces what the binding holds.
    #[inline]
    fn put(&self, held: Held) -> Option<Held> {
        let mut value = self.value.borrow_mut();
        // There can be references to its slots.
        assert!(!matches!(*value, Some(Held::Scope(_))), "a scope is fixed");
        value.replace(held)
    }
}

/// What a binding holds.
#[derive(Debug, Clone)]
enum Held {
    Value(Value),
    /// The instance of a class.
    Instance(Kept),
    /// The variables of a [`Binding::scope`].
    Scope(Box<[RefCell<Option<Held>>]>),
}

impl Held {
    /// The value of a binding for values.
    #[inline]
    fn value(&self) -> &Value {
        match self {
            Self::Value(value) => value,
            Self::Instance(_) | Self::Scope(_) => {
                unreachable!("the compiler keeps instances out of values")
            }
        }
    }
}

impl Trace for Held {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        match self {
            Self::Value(value) => value.trace(tracer),
            Self::Instance(instance) => instance.trace(tracer),
            Self::Scope(_) => unreachable!("the binding traces its slots"),
        }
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

    /// Has to be called whenever the binding starts to refer to `value`.
    fn will_hold(&self, value: &Value) {
        if self.0.header.is_older_than(value) {
            heap::add_candidate(Reference::Binding(self));
        }
    }

    /// Notes that the binding is about to hold its first value.
    fn will_initialize(&self, value: &Value) {
        if self.strong_count() > 1 {
            self.will_hold(value);
        } else if self.0.header.is_older_than(value) {
            // Nothing captured the binding yet.
            self.0.header.renew();
        }
    }

    /// One binding for `all` variables of a function, which functions capture together. The
    /// first `undefined` of them start as that, and the others uninitialised.
    pub fn scope(undefined: usize, all: usize) -> Self {
        let slots = (0..all)
            .map(|slot| RefCell::new((slot < undefined).then_some(Held::Value(Value::Undefined))));
        let scope = Self::with(None);
        scope.0.value.replace(Some(Held::Scope(slots.collect())));
        scope
    }

    /// One of the variables of a [`Binding::scope`].
    #[inline]
    pub fn slot(&self, slot: usize) -> Slot<'_> {
        // SAFETY: nothing replaces the slots. `Data::put` checks that, and what frees a cycle
        // only empties them.
        match unsafe { self.0.value.try_borrow_unguarded() } {
            Ok(Some(Held::Scope(slots))) => Slot {
                scope: self,
                value: &slots[slot],
            },
            _ => disproved(),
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
    #[inline]
    pub fn initialize(&self, value: Value) {
        if !replace_number(&self.0.value, &value) {
            self.initialize_other(value);
        }
    }

    #[inline(never)]
    fn initialize_other(&self, value: Value) {
        self.will_initialize(&value);
        let _old = self.0.put(Held::Value(value));
    }

    /// Initialises or assigns a binding for instances of a class that can't lead back to it.
    pub fn hold<T: 'static>(&self, value: Nullable<T>) {
        let held = if value.is_object() {
            Held::Instance(Kept::taking(value))
        } else {
            Held::Value(value.nullish())
        };
        let _old = self.0.put(held);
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
            Held::Instance(Kept::taking_cyclic(value))
        } else {
            Held::Value(value.nullish())
        };
        let _old = self.0.put(held);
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

    /// Initialises or assigns a binding for a union of primitive values and such instances.
    pub fn hold_mixed<T: 'static>(&self, value: Mixed<T>) {
        match value {
            Mixed::Object(instance) => self.hold(Nullable::of(instance)),
            value => self.hold_primitive(value.value()),
        }
    }

    /// The same for instances that can lead back to the binding.
    pub fn hold_mixed_cyclic<T: Cyclic>(&self, value: Mixed<T>) {
        match value {
            Mixed::Object(instance) => self.hold_cyclic(Nullable::of(instance)),
            value => self.hold_primitive(value.value()),
        }
    }

    fn hold_primitive(&self, value: Value) {
        let _old = self.0.put(Held::Value(value));
    }

    /// A binding that starts with a value of a union, as `hold_mixed` holds it.
    pub fn holding_mixed<T: 'static>(value: Mixed<T>) -> Self {
        let binding = Self::uninitialized();
        binding.hold_mixed(value);
        binding
    }

    /// A binding that starts with a value of a union, as `hold_mixed_cyclic` holds it.
    pub fn holding_mixed_cyclic<T: Cyclic>(value: Mixed<T>) -> Self {
        let binding = Self::uninitialized();
        binding.hold_mixed_cyclic(value);
        binding
    }

    /// The value of a binding for a union, or `undefined` before it has one.
    #[inline]
    pub fn mixed<T: 'static>(&self) -> Mixed<T> {
        // SAFETY: cloning a value doesn't change any binding.
        match unsafe { self.0.value.try_borrow_unguarded() } {
            Ok(Some(Held::Value(value))) => value.clone().into(),
            _ => self.instance().into(),
        }
    }

    /// The value of a binding for instances, or `undefined` before it has one.
    #[inline]
    pub fn instance<T: 'static>(&self) -> Nullable<T> {
        // SAFETY: counting a reference doesn't change any binding.
        match unsafe { self.0.value.try_borrow_unguarded() } {
            Ok(Some(Held::Instance(instance))) => instance.nullable().clone(),
            Ok(Some(Held::Value(value))) => Nullable::from_nullish(value),
            Ok(None) => Nullable::UNDEFINED,
            _ => disproved(),
        }
    }

    /// The instance in a binding called `name` that never changes once it holds that. Throws a
    /// `ReferenceError` before.
    #[inline]
    pub fn lasting_instance_of<T: 'static>(&self, name: &str) -> Completion<&Instance<T>> {
        // SAFETY: nothing changes the binding while the reference is used, as the compiler knows.
        match unsafe { self.0.value.try_borrow_unguarded() } {
            Ok(Some(Held::Instance(instance))) => Ok(instance.instance()),
            _ => Err(uninitialized(name)),
        }
    }

    /// The same for a binding that the compiler knows is initialised.
    #[inline]
    pub fn lasting_instance<T: 'static>(&self) -> &Instance<T> {
        // SAFETY: as in `lasting_instance_of`.
        match unsafe { self.0.value.try_borrow_unguarded() } {
            Ok(Some(Held::Instance(instance))) => instance.instance(),
            _ => disproved(),
        }
    }

    /// As `instance`, for a binding called `name` that always holds an instance once it is
    /// initialised. Throws a `ReferenceError` before that.
    pub fn known_instance<T: 'static>(&self, name: &str) -> Completion<Instance<T>> {
        let instance = self.instance().into_object();
        instance.ok_or_else(|| match name {
            "this" => no_this(),
            name => uninitialized(name),
        })
    }

    /// Throws what [`Binding::get`] does if there is no value yet.
    #[inline]
    pub fn check(&self, name: &str) -> Completion<()> {
        if self.0.value.borrow().is_none() {
            return Err(uninitialized(name));
        }
        Ok(())
    }

    /// `GetBindingValue`: throws a `ReferenceError` before initialisation.
    #[inline]
    pub fn get(&self, name: &str) -> Completion {
        checked(&self.0.value, name)
    }

    /// The value, if it has one yet.
    pub(crate) fn initialized(&self) -> Option<Value> {
        self.0.value.borrow().as_ref().map(|it| it.value().clone())
    }

    /// Initialises a variable that functions captured before.
    #[cfg(feature = "interpret")]
    pub(crate) fn initialize_shared(&self, value: Value) {
        self.will_hold(&value);
        let _old = self.0.put(Held::Value(value));
    }

    /// The instance that it was made with by [`Binding::holding`].
    #[cfg(feature = "interpret")]
    pub(crate) fn held<T: 'static>(&self) -> Option<Rc<T>> {
        match &*self.0.value.borrow() {
            Some(Held::Instance(instance)) => {
                Some(instance.if_of::<T>()?.object()?.clone().into_rc())
            }
            _ => None,
        }
    }

    /// The value of a binding the compiler knows is initialised.
    #[inline]
    pub fn value(&self) -> Value {
        known(&self.0.value)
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

    /// The value of a binding that is initialised, and never changes after that. A `var` can be
    /// `undefined` before.
    #[inline]
    pub fn lasting(&self) -> &Value {
        lasting(self.peek())
    }

    /// The same, but throws a `ReferenceError` before initialisation.
    #[inline]
    pub fn lasting_of(&self, name: &str) -> Completion<&Value> {
        match self.peek() {
            None => Err(uninitialized(name)),
            value => Ok(lasting(value)),
        }
    }

    /// The value where it is stored, once it is initialised. Nothing may change the binding
    /// while the reference is used.
    #[inline]
    fn peek(&self) -> Option<&Value> {
        peek(&self.0.value)
    }

    /// The Number that the compiler knows it holds.
    #[inline]
    pub fn number(&self) -> f64 {
        known_number(&self.0.value)
    }

    /// Initialises or assigns a binding that only ever holds Numbers.
    #[inline]
    pub fn set_number(&self, number: f64) {
        let _old = self.0.put(Held::Value(Value::number(number)));
    }

    /// Has `update` change the String that the compiler knows it holds.
    #[inline]
    pub(crate) fn update_text<R>(&self, update: impl FnOnce(&mut JsString) -> R) -> R {
        update_text(&self.0.value, update)
    }

    /// `SetMutableBinding`: throws a `ReferenceError` before initialisation.
    #[inline]
    pub fn set(&self, name: &str, value: Value) -> Completion<()> {
        if replace_number(&self.0.value, &value) {
            return Ok(());
        }
        self.set_other(name, value)
    }

    #[inline(never)]
    fn set_other(&self, name: &str, value: Value) -> Completion<()> {
        self.will_hold(&value);
        if self.0.value.borrow().is_none() {
            return Err(uninitialized(name));
        }
        let _old = self.0.put(Held::Value(value));
        Ok(())
    }

    /// Whether it leads nowhere now, so that the collector needn't look at it.
    #[inline]
    pub(crate) fn holds_primitive(&self) -> bool {
        // SAFETY: this only looks at what kind of value it is.
        let held = unsafe { self.0.value.try_borrow_unguarded() };
        matches!(held, Ok(Some(Held::Value(value))) if !matches!(value, Value::Object(_)))
    }

    /// Traces what the binding refers to.
    pub(crate) fn trace_contents(&self, tracer: &mut Tracer<'_>) {
        // SAFETY: nothing replaces the slots of a scope, see `slot`.
        if let Ok(Some(Held::Scope(slots))) = unsafe { self.0.value.try_borrow_unguarded() } {
            slots.iter().for_each(|slot| tracer.cell(slot));
        } else {
            tracer.cell(&self.0.value);
        }
    }

    /// The private name this binding holds.
    #[inline]
    pub fn private_name(&self) -> &PrivateName {
        PrivateName::of_value(self.lasting())
    }

    /// One iteration's part of `CreatePerIterationEnvironment`: a new binding with the same
    /// value.
    #[must_use]
    pub fn copy(&self) -> Self {
        let copy = Self::with(None);
        copy.0.value.replace(self.0.value.borrow().clone());
        copy
    }

    /// `GetThisBinding` in a derived class's constructor.
    pub fn this(&self) -> Completion {
        let held = self.0.value.borrow();
        let this = held.as_ref().map(|held| held.value().clone());
        this.ok_or_else(no_this)
    }
}

#[cold]
fn this_initialized() -> Throw {
    error::reference_error("Super constructor may only be called once")
}

/// `this` in the constructor of a derived class, which `super(…)` gives its value.
pub trait DerivedThis {
    /// `BindThisValue`.
    fn bind_this(&self, this: Value) -> Completion;

    /// `GetThisBinding`.
    fn this_value(&self) -> Completion;
}

impl<T: DerivedThis> DerivedThis for &T {
    fn bind_this(&self, this: Value) -> Completion {
        (*self).bind_this(this)
    }

    fn this_value(&self) -> Completion {
        (*self).this_value()
    }
}

impl DerivedThis for Binding {
    fn bind_this(&self, this: Value) -> Completion {
        if self.0.value.borrow().is_some() {
            return Err(this_initialized());
        }
        // Not `initialize`: an arrow function that captured `this` can call `super`.
        self.will_hold(&this);
        let _old = self.0.put(Held::Value(this.clone()));
        Ok(this)
    }

    fn this_value(&self) -> Completion {
        self.this()
    }
}

/// [`DerivedThis`] where no function inside the constructor uses `this` or `super`. It takes no
/// allocation, and can't be part of a cycle.
#[derive(Debug, Default)]
pub struct OwnThis(OnceCell<Value>);

impl OwnThis {
    /// Before `super(…)`.
    #[inline]
    #[must_use]
    pub const fn new() -> Self {
        Self(OnceCell::new())
    }

    /// `GetThisBinding`.
    #[inline]
    pub fn this(&self) -> Completion<&Value> {
        self.0.get().ok_or_else(no_this)
    }
}

impl DerivedThis for OwnThis {
    #[inline]
    fn bind_this(&self, this: Value) -> Completion {
        match self.0.set(this.clone()) {
            Ok(()) => Ok(this),
            Err(_) => Err(this_initialized()),
        }
    }

    #[inline]
    fn this_value(&self) -> Completion {
        self.this().cloned()
    }
}

/// The error for `this` before `super(…)` has returned.
#[cold]
fn no_this() -> Throw {
    error::reference_error(
        "Must call super constructor in derived class before accessing 'this' or returning from \
         derived constructor",
    )
}

/// See [`Binding::value`].
#[inline]
fn known(value: &RefCell<Option<Held>>) -> Value {
    // SAFETY: copying a Number doesn't change any binding.
    match unsafe { value.try_borrow_unguarded() } {
        Ok(Some(Held::Value(Value::Number(number)))) => Value::number(number.get()),
        _ => known_other(value),
    }
}

#[inline(never)]
fn known_other(value: &RefCell<Option<Held>>) -> Value {
    // SAFETY: cloning a value doesn't change any binding.
    match unsafe { value.try_borrow_unguarded() } {
        Ok(Some(Held::Value(value))) => value.clone(),
        Ok(None) => Value::Undefined,
        _ => value.borrow().as_ref().expect("held").value().clone(),
    }
}

/// Replaces a Number by another one, which needs none of what other values do. Returns whether
/// both are.
#[inline]
fn replace_number(held: &RefCell<Option<Held>>, new: &Value) -> bool {
    if let Value::Number(new) = new
        && let Ok(mut held) = held.try_borrow_mut()
        && let Some(Held::Value(Value::Number(old))) = &mut *held
    {
        *old = *new;
        return true;
    }
    false
}

/// See [`Binding::peek`].
#[inline]
fn peek(value: &RefCell<Option<Held>>) -> Option<&Value> {
    // SAFETY: callers keep to what `Binding::peek` asks.
    let held = unsafe { value.try_borrow_unguarded() };
    let held = held.expect("nothing reads a binding while it changes");
    held.as_ref().map(Held::value)
}

/// See [`Binding::lasting`]. `undefined` could be what a `var` holds before its declaration runs,
/// so a reference to it can't be one to the binding.
#[inline]
fn lasting(value: Option<&Value>) -> &Value {
    match value {
        None | Some(Value::Undefined) => &Value::Undefined,
        Some(value) => value,
    }
}

/// See [`Binding::number`].
#[inline]
fn known_number(value: &RefCell<Option<Held>>) -> f64 {
    // SAFETY: copying a Number doesn't change any binding.
    match unsafe { value.try_borrow_unguarded() } {
        Ok(Some(Held::Value(Value::Number(number)))) => number.get(),
        _ => disproved(),
    }
}

/// See [`Binding::get`].
#[inline]
fn checked(value: &RefCell<Option<Held>>, name: &str) -> Completion {
    // SAFETY: copying a Number doesn't change any binding.
    match unsafe { value.try_borrow_unguarded() } {
        Ok(Some(Held::Value(Value::Number(number)))) => Ok(Value::number(number.get())),
        _ => checked_other(value, name),
    }
}

#[inline(never)]
fn checked_other(value: &RefCell<Option<Held>>, name: &str) -> Completion {
    match &*value.borrow() {
        Some(held) => Ok(held.value().clone()),
        None => Err(uninitialized(name)),
    }
}

/// See [`Binding::update_text`].
#[inline]
fn update_text<R>(value: &RefCell<Option<Held>>, update: impl FnOnce(&mut JsString) -> R) -> R {
    match &mut *value.borrow_mut() {
        Some(Held::Value(Value::String(text))) => update(text),
        _ => disproved(),
    }
}

/// A variable of a [`Binding::scope`]. Its methods are like those of a [`Binding`].
#[derive(Clone, Copy)]
pub struct Slot<'s> {
    scope: &'s Binding,
    value: &'s RefCell<Option<Held>>,
}

impl<'s> Slot<'s> {
    /// See [`Binding::path`].
    #[inline]
    pub fn path(self) -> Path<'s> {
        Path::At(self.lasting())
    }

    /// See [`Binding::path_of`].
    #[inline]
    pub fn path_of(self, name: &str) -> Completion<Path<'s>> {
        self.lasting_of(name).map(Path::At)
    }

    /// See [`Binding::lasting`].
    #[inline]
    pub fn lasting(self) -> &'s Value {
        lasting(peek(self.value))
    }

    /// See [`Binding::lasting_of`].
    #[inline]
    pub fn lasting_of(self, name: &str) -> Completion<&'s Value> {
        match peek(self.value) {
            None => Err(uninitialized(name)),
            value => Ok(lasting(value)),
        }
    }

    /// See [`Binding::initialize`].
    #[inline]
    pub fn initialize(self, value: Value) {
        if !replace_number(self.value, &value) {
            self.initialize_other(value);
        }
    }

    #[inline(never)]
    fn initialize_other(self, value: Value) {
        self.scope.will_initialize(&value);
        let _old = self.value.replace(Some(Held::Value(value)));
    }

    /// See [`Binding::get`].
    pub fn get(self, name: &str) -> Completion {
        checked(self.value, name)
    }

    /// See [`Binding::value`].
    #[inline]
    pub fn value(self) -> Value {
        known(self.value)
    }

    /// The value, if it has one yet.
    #[cfg(feature = "interpret")]
    #[inline]
    pub(crate) fn initialized(self) -> Option<Value> {
        self.value.borrow().as_ref().map(|it| it.value().clone())
    }

    /// Initialises a variable that functions captured before.
    #[cfg(feature = "interpret")]
    pub(crate) fn initialize_shared(self, value: Value) {
        self.scope.will_hold(&value);
        let _old = self.value.replace(Some(Held::Value(value)));
    }

    /// See [`Binding::number`].
    #[inline]
    pub fn number(self) -> f64 {
        known_number(self.value)
    }

    /// See [`Binding::set_number`].
    #[inline]
    pub fn set_number(self, number: f64) {
        let _old = self.value.replace(Some(Held::Value(Value::number(number))));
    }

    /// See [`Binding::update_text`].
    #[inline]
    pub(crate) fn update_text<R>(self, update: impl FnOnce(&mut JsString) -> R) -> R {
        update_text(self.value, update)
    }

    /// See [`Binding::set`].
    #[inline]
    pub fn set(self, name: &str, value: Value) -> Completion<()> {
        if replace_number(self.value, &value) {
            return Ok(());
        }
        self.set_other(name, value)
    }

    #[inline(never)]
    fn set_other(self, name: &str, value: Value) -> Completion<()> {
        if self.value.borrow().is_none() {
            return Err(uninitialized(name));
        }
        self.scope.will_hold(&value);
        let _old = self.value.replace(Some(Held::Value(value)));
        Ok(())
    }
}

/// Throws a `ReferenceError` for using a class called `name` that isn't declared yet.
#[inline]
pub fn check_declared(is_declared: bool, name: &str) -> Completion<()> {
    if is_declared {
        Ok(())
    } else {
        Err(uninitialized(name))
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
    /// See [`Binding::check`].
    fn check(&'static self, name: &str) -> Completion<()>;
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
    fn private_name(&'static self) -> &'static PrivateName;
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

    #[inline]
    fn check(&'static self, name: &str) -> Completion<()> {
        self.with(|binding| binding.check(name))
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
        lasting(peek_static(self))
    }

    #[inline]
    fn lasting_of(&'static self, name: &str) -> Completion<&'static Value> {
        match peek_static(self) {
            None => Err(uninitialized(name)),
            value => Ok(lasting(value)),
        }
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

    #[inline]
    fn private_name(&'static self) -> &'static PrivateName {
        PrivateName::of_value(self.lasting())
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
