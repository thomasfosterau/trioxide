//! Instances of classes that the compiler makes Rust structs of.
//!
//! The compiler does this for classes whose instances it follows everywhere: they are only ever
//! in variables, parameters, results and fields whose types it knows. Such an instance has no
//! shape and no prototype, and its class no object. Values never hold one.
//!
//! An instance is counted like an object. A class whose instances can refer to each other in a
//! cycle has a [`Header`] among its fields, and [`Link`]s for those that can be part of one, for
//! the collector (`heap.rs`).

use std::{
    any::Any, cell::Cell, marker::PhantomData, mem::ManuallyDrop, num::NonZero, ops::Deref,
    ptr::NonNull, rc::Rc,
};

use crate::{
    Completion, Holder, JsString, Throw, Value,
    environment::{Binding, uninitialized},
    error::type_error,
    heap::{self, Freed, Header},
    list::Elements,
    mixed::{Mixed, is_newer_mixed},
    operations::{get_v, put_value},
    trace::{Reference, Trace as _, Tracer},
};

/// A reference to an instance with the fields `T`: a pointer from [`Rc::into_raw`], with one of
/// its counts.
#[repr(transparent)]
pub struct Instance<T>(NonNull<T>, PhantomData<Rc<T>>);

impl<T> Instance<T> {
    /// Whether nothing else refers to the instance.
    #[inline]
    pub(crate) fn is_only_reference(&self) -> bool {
        // SAFETY: the pointer is one from `Rc::into_raw`, and its count stays with `self`.
        let rc = ManuallyDrop::new(unsafe { Rc::from_raw(self.0.as_ptr()) });
        Rc::strong_count(&rc) == 1
    }

    /// A new instance.
    #[inline]
    pub fn new(fields: T) -> Self {
        Self::from_rc(Rc::new(fields))
    }

    /// One without a count of its own.
    ///
    /// # Safety
    ///
    /// The pointer must be from an `Rc` that outlives what this returns.
    #[inline]
    pub(crate) unsafe fn without_count(fields: *const T) -> ManuallyDrop<Self> {
        // SAFETY: an `Rc` never has a null pointer.
        let fields = unsafe { NonNull::new_unchecked(fields.cast_mut()) };
        ManuallyDrop::new(Self(fields, PhantomData))
    }

    #[inline]
    pub(crate) fn from_rc(fields: Rc<T>) -> Self {
        let fields = Rc::into_raw(fields).cast_mut();
        // SAFETY: `Rc` never gives a null pointer.
        Self(unsafe { NonNull::new_unchecked(fields) }, PhantomData)
    }

    /// The same as an `Rc`.
    #[inline]
    pub(crate) fn into_rc(self) -> Rc<T> {
        let this = ManuallyDrop::new(self);
        // SAFETY: it is from `Rc::into_raw`, and its count isn't given back with `self`.
        unsafe { Rc::from_raw(this.0.as_ptr()) }
    }

    /// Whether nothing else has a reference to it.
    #[inline]
    pub(crate) fn is_only(&self) -> bool {
        // SAFETY: as for `strong_count`.
        let fields = ManuallyDrop::new(unsafe { Rc::from_raw(self.0.as_ptr()) });
        Rc::strong_count(&fields) == 1 && Rc::weak_count(&fields) == 0
    }

    /// How many references to it there are.
    #[inline]
    pub(crate) fn strong_count(&self) -> usize {
        // SAFETY: it is from `Rc::into_raw`, and the count stays with `self`.
        Rc::strong_count(&ManuallyDrop::new(unsafe { Rc::from_raw(self.0.as_ptr()) }))
    }
}

impl<T> Instance<T> {
    /// The same reference where it could also be `null` or `undefined`.
    #[inline]
    pub fn as_nullable(&self) -> &Nullable<T> {
        // SAFETY: both types are only the pointer, and `Nullable` has the same count of it.
        unsafe { &*std::ptr::from_ref(self).cast::<Nullable<T>>() }
    }
}

impl<T> Clone for Instance<T> {
    #[inline]
    fn clone(&self) -> Self {
        // SAFETY: it is from `Rc::into_raw`, and `self` has one of its counts.
        unsafe { Rc::increment_strong_count(self.0.as_ptr()) }
        Self(self.0, PhantomData)
    }
}

impl<T> Drop for Instance<T> {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: it is from `Rc::into_raw`, and this gives back the count of `self`.
        unsafe { Rc::decrement_strong_count(self.0.as_ptr()) }
    }
}

impl<T> Deref for Instance<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        // SAFETY: `self` keeps it alive, and it only changes in cells.
        unsafe { self.0.as_ref() }
    }
}

/// `IsStrictlyEqual`.
impl<T> PartialEq for Instance<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

/// An instance, `null` or `undefined`, in as much space as a pointer. An enum would take twice
/// that, as a pointer has only one value to spare that Rust knows of.
#[repr(transparent)]
pub struct Nullable<T>(Option<NonNull<T>>, PhantomData<Rc<T>>);

impl<T> Nullable<T> {
    /// `undefined`.
    pub const UNDEFINED: Self = Self(None, PhantomData);

    /// The same as [`Instance::as_nullable`], which it already is.
    #[inline]
    pub fn as_nullable(&self) -> &Self {
        self
    }

    /// `null`. An instance is behind the counts of its `Rc`, so never at this address.
    pub const NULL: Self = Self(
        Some(NonNull::without_provenance(NonZero::<usize>::MIN)),
        PhantomData,
    );

    /// An instance.
    #[inline]
    pub fn of(instance: Instance<T>) -> Self {
        Self(Some(ManuallyDrop::new(instance).0), PhantomData)
    }

    /// Whether it is neither `null` nor `undefined`, which is also `ToBoolean`.
    #[inline]
    pub fn is_object(&self) -> bool {
        self.0.map_or(0, |it| it.addr().get()) > 1
    }

    /// The instance, if it is one.
    #[inline]
    pub fn object(&self) -> Option<&Instance<T>> {
        // SAFETY: it holds the pointer of an instance, and both types are only that.
        self.is_object()
            .then(|| unsafe { &*std::ptr::from_ref(self).cast::<Instance<T>>() })
    }

    /// The instance itself, if it is one.
    #[inline]
    pub fn into_object(self) -> Option<Instance<T>> {
        let this = ManuallyDrop::new(self);
        let pointer = this.0.filter(|_| this.is_object())?;
        // The count goes from `self` to it.
        Some(Instance(pointer, PhantomData))
    }

    /// Whether it is `null` or `undefined`.
    #[inline]
    pub fn is_nullish(&self) -> bool {
        !self.is_object()
    }

    /// Whether it is `undefined`.
    #[inline]
    pub fn is_undefined(&self) -> bool {
        self.0.is_none()
    }

    /// Whether it is `null`.
    #[inline]
    pub fn is_null(&self) -> bool {
        *self == Self::NULL
    }

    /// `IsLooselyEqual`: `null` and `undefined` are equal.
    #[inline]
    pub fn is_loosely_equal(&self, other: &Self) -> bool {
        self == other || self.is_nullish() && other.is_nullish()
    }

    /// The instance, for reading its property `key` or calling that method. Throws as `GetV`
    /// does.
    #[inline]
    pub fn reading(&self, key: &str) -> Completion<&Instance<T>> {
        self.object().ok_or_else(|| self.no_property(key, false))
    }

    /// The instance, for looking whether it has a property `key`. Throws as `in` does.
    #[inline]
    pub fn searched(&self, key: &str) -> Completion<&Instance<T>> {
        self.object().ok_or_else(|| {
            let what = if self.is_null() { "null" } else { "undefined" };
            type_error(&format!(
                "Cannot use 'in' operator to search for '{key}' in {what}"
            ))
        })
    }

    /// The instance, for assigning its property `key`. Throws as `PutValue` does.
    #[inline]
    pub fn assigning(&self, key: &str) -> Completion<&Instance<T>> {
        self.object().ok_or_else(|| self.no_property(key, true))
    }

    /// The instance in a variable or field that the compiler knows holds one.
    #[inline]
    pub fn known(self) -> Instance<T> {
        match self.into_object() {
            Some(instance) => instance,
            None => unreachable!("the compiler proved this to be an instance"),
        }
    }

    /// A reference to that.
    #[inline]
    pub fn known_ref(&self) -> &Instance<T> {
        match self.object() {
            Some(instance) => instance,
            None => unreachable!("the compiler proved this to be an instance"),
        }
    }

    /// The same pointer for another type of instance.
    ///
    /// # Safety
    ///
    /// The result may only be used, dropped or cloned if the instance is a `U`.
    #[inline]
    pub(crate) unsafe fn cast<U>(&self) -> &Nullable<U> {
        // SAFETY: both types are only the pointer.
        unsafe { &*std::ptr::from_ref(self).cast::<Nullable<U>>() }
    }

    /// The value of one that isn't an instance.
    pub fn nullish(&self) -> Value {
        match self {
            it if it.is_undefined() => Value::Undefined,
            it if it.is_null() => Value::Null,
            _ => unreachable!("the compiler keeps instances out of values"),
        }
    }

    /// One that is `null` or `undefined`, as `value` is.
    pub fn from_nullish(value: &Value) -> Self {
        match value {
            Value::Undefined => Self::UNDEFINED,
            Value::Null => Self::NULL,
            _ => unreachable!("the compiler proved this to be null or undefined"),
        }
    }

    #[cold]
    pub(crate) fn no_property(&self, key: &str, is_assigned: bool) -> Throw {
        let value = self.nullish();
        let result = if is_assigned {
            put_value(&value, &key.into(), Value::Undefined)
        } else {
            get_v(&value, &key.into()).map(|_| ())
        };
        result.expect_err("null and undefined have no properties")
    }
}

impl<T> Default for Nullable<T> {
    #[inline]
    fn default() -> Self {
        Self::UNDEFINED
    }
}

impl<T> Clone for Nullable<T> {
    #[inline]
    fn clone(&self) -> Self {
        // Its own copy of the pointer needs a count of its own.
        let _counted = self.object().map(|it| ManuallyDrop::new(it.clone()));
        Self(self.0, PhantomData)
    }
}

impl<T> Drop for Nullable<T> {
    #[inline]
    fn drop(&mut self) {
        // This gives back the count of `self`.
        drop(self.object().map(|it| Instance(it.0, PhantomData)));
    }
}

/// `IsStrictlyEqual`.
impl<T> PartialEq for Nullable<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

/// What `look` gets of what a cell holds. It must not run code that could change that.
#[inline]
fn look_at<T, R>(cell: &Cell<T>, look: impl FnOnce(&T) -> R) -> R {
    // SAFETY: the cell belongs to this thread, and `look` doesn't change what it holds, which
    // its callers promise.
    look(unsafe { &*cell.as_ptr() })
}

/// What a cell holds, which nothing may change while this is used. The compiler proves that where
/// it reads a field so.
#[inline]
fn peek_at<T>(cell: &Cell<T>) -> &T {
    // SAFETY: the cell belongs to this thread, and the compiler found that nothing which runs
    // while this is used changes the field.
    unsafe { &*cell.as_ptr() }
}

/// A copy of what a cell holds. Making one of a value never runs code of the program.
#[inline]
fn copy_of<T: Clone>(cell: &Cell<T>) -> T {
    look_at(cell, T::clone)
}

/// A field that can hold more than a Number or Boolean.
#[derive(Default)]
pub struct Field<T: Default>(Cell<T>);

impl<T: Default + Clone> Clone for Field<T> {
    #[inline]
    fn clone(&self) -> Self {
        Self::new(self.get())
    }
}

impl<T: Default + Clone> Field<T> {
    /// A field with a value.
    #[inline]
    pub fn new(value: T) -> Self {
        Self(Cell::new(value))
    }

    /// Its value.
    #[inline]
    pub fn get(&self) -> T {
        copy_of(&self.0)
    }

    /// A reference to its value, which nothing may change while that is used.
    #[inline]
    pub fn peek(&self) -> &T {
        peek_at(&self.0)
    }

    /// What `look` gets of its value, without a copy of that. It must not run code that could
    /// change the field.
    #[inline]
    pub fn look<R>(&self, look: impl FnOnce(&T) -> Completion<R>) -> Completion<R> {
        look_at(&self.0, look)
    }

    /// Changes its value.
    #[inline]
    pub fn set(&self, value: T) {
        self.0.set(value);
    }

    /// Has `update` change its value, which must not run code of the program.
    #[inline]
    pub(crate) fn update<R>(&self, update: impl FnOnce(&mut T) -> R) -> R {
        let mut value = self.0.take();
        let result = update(&mut value);
        self.0.set(value);
        result
    }
}

/// A field for an instance that can lead back to the one the field is in.
pub struct Link<T: 'static>(Cell<Nullable<T>>);

impl<T> Default for Link<T> {
    fn default() -> Self {
        Self(Cell::new(Nullable::UNDEFINED))
    }
}

impl<T> Link<T> {
    /// Its value, which it no longer has.
    #[inline]
    pub fn take(&self) -> Nullable<T> {
        self.0.take()
    }

    /// A field of an instance that is made now, with a value that is older.
    #[inline]
    pub const fn new(value: Nullable<T>) -> Self {
        Self(Cell::new(value))
    }

    /// Its value.
    #[inline]
    pub fn get(&self) -> Nullable<T> {
        copy_of(&self.0)
    }

    /// A reference to its value, which nothing may change while that is used.
    #[inline]
    pub fn peek(&self) -> &Nullable<T> {
        peek_at(&self.0)
    }

    /// [`Field::look`].
    #[inline]
    pub fn look<R>(&self, look: impl FnOnce(&Nullable<T>) -> Completion<R>) -> Completion<R> {
        look_at(&self.0, look)
    }
}

/// A field for a value that can lead back to the instance the field is in.
#[derive(Default)]
pub struct ValueLink(Cell<Value>);

impl ValueLink {
    /// Its value, which it no longer has.
    #[inline]
    pub fn take(&self) -> Value {
        self.0.take()
    }

    /// [`Link::new`].
    #[inline]
    pub const fn new(value: Value) -> Self {
        Self(Cell::new(value))
    }

    /// Its value.
    #[inline]
    pub fn get(&self) -> Value {
        copy_of(&self.0)
    }

    /// [`Field::peek`].
    #[inline]
    pub fn peek(&self) -> &Value {
        peek_at(&self.0)
    }
}

/// A field that can hold any value.
pub trait ValuePlace {
    /// The cell with the value.
    #[doc(hidden)]
    fn cell(&self) -> &Cell<Value>;

    /// Its value.
    #[doc(hidden)]
    #[inline]
    fn held(&self) -> Value {
        copy_of(self.cell())
    }

    /// Has `change` change the String that this holds, if it holds one. It must not run code of
    /// the program.
    #[doc(hidden)]
    #[inline]
    fn update_text<R>(&self, change: impl FnOnce(&mut JsString) -> R) -> Option<R> {
        // SAFETY: nothing else has a reference to what is in the cell while `change` runs.
        match unsafe { &mut *self.cell().as_ptr() } {
            Value::String(text) => Some(change(text)),
            _ => None,
        }
    }

    /// Has this hold a String, which is no newer node.
    #[doc(hidden)]
    fn set_text(&self, text: JsString) {
        let _old = self.cell().replace(Value::String(text));
    }
}

impl ValuePlace for ValueLink {
    #[inline]
    fn cell(&self) -> &Cell<Value> {
        &self.0
    }
}

impl ValuePlace for Field<Value> {
    #[inline]
    fn cell(&self) -> &Cell<Value> {
        &self.0
    }
}

impl Holder for &ValueLink {
    #[inline]
    fn look<R>(self, look: impl FnOnce(&Value) -> R) -> R {
        look_at(&self.0, look)
    }
}

impl Holder for &Field<Value> {
    #[inline]
    fn look<R>(self, look: impl FnOnce(&Value) -> R) -> R {
        look_at(&self.0, look)
    }
}

impl<T> Drop for Link<T> {
    #[inline]
    fn drop(&mut self) {
        // A long chain would overflow the stack.
        if heap::is_stack_deep()
            && let Some(instance) = self.0.take().into_object()
        {
            heap::free_later(Freed::Instance(instance.into_rc() as Rc<dyn Any>));
        }
    }
}

/// A field for a union with an instance that can lead back to the one the field is in.
pub struct MixedLink<T: 'static>(Cell<Mixed<T>>);

impl<T> Default for MixedLink<T> {
    fn default() -> Self {
        Self(Cell::new(Mixed::Undefined))
    }
}

impl<T> MixedLink<T> {
    /// [`Link::new`].
    #[inline]
    pub const fn new(value: Mixed<T>) -> Self {
        Self(Cell::new(value))
    }

    /// Its value.
    #[inline]
    pub fn get(&self) -> Mixed<T> {
        copy_of(&self.0)
    }

    /// [`Field::peek`].
    #[inline]
    pub fn peek(&self) -> &Mixed<T> {
        peek_at(&self.0)
    }
}

impl<T> Drop for MixedLink<T> {
    #[inline]
    fn drop(&mut self) {
        // A long chain would overflow the stack.
        if heap::is_stack_deep() {
            Nests::free_later(self.0.take());
        }
    }
}

/// What a [`Nested`] field can hold.
pub trait Nests {
    /// Drops it later, where that could overflow the stack.
    fn free_later(self);
}

impl<T: 'static> Nests for Instance<T> {
    #[cold]
    fn free_later(self) {
        heap::free_later(Freed::Instance(self.into_rc() as Rc<dyn Any>));
    }
}

impl<T: 'static> Nests for Nullable<T> {
    #[inline]
    fn free_later(self) {
        if let Some(instance) = self.into_object() {
            instance.free_later();
        }
    }
}

/// A field that never changes, for an instance that can hold others of the same kind.
#[repr(transparent)]
pub struct Nested<T: Nests>(ManuallyDrop<T>);

impl<T: Nests> Nested<T> {
    /// A field with a value.
    #[inline]
    pub const fn new(value: T) -> Self {
        Self(ManuallyDrop::new(value))
    }
}

impl<T: Nests> Deref for Nested<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Nests> Drop for Nested<T> {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: nothing uses the field after this.
        let value = unsafe { ManuallyDrop::take(&mut self.0) };
        // A long chain would overflow the stack.
        if heap::is_stack_deep() {
            value.free_later();
        }
    }
}

/// A top-level variable that holds instances.
pub struct InstanceVariable<T>(ManuallyDrop<Cell<Nullable<T>>>);

impl<T> InstanceVariable<T> {
    /// A variable that isn't initialised yet.
    #[expect(clippy::new_without_default, reason = "`Default` can't be `const`")]
    pub const fn new() -> Self {
        Self(ManuallyDrop::new(Cell::new(Nullable::UNDEFINED)))
    }

    /// Its value, or `undefined` before it has one.
    #[inline]
    pub fn get(&self) -> Nullable<T> {
        copy_of(&self.0)
    }

    /// The value of a variable called `name` that always holds an instance once it is
    /// initialised. Throws a `ReferenceError` before that.
    #[inline]
    pub fn known(&self, name: &str) -> Completion<Instance<T>> {
        let instance = self.get().into_object();
        instance.ok_or_else(|| uninitialized(name))
    }

    /// The same, for a variable that never changes once it holds an instance.
    #[inline]
    pub fn lasting(&self, name: &str) -> Completion<&'static Instance<T>> {
        // SAFETY: a thread's variables stay where they are for as long as it runs the program,
        // and nothing changes this one while the reference is used, as the compiler knows.
        let value: &'static Nullable<T> = unsafe { &*self.0.as_ptr() };
        value.object().ok_or_else(|| uninitialized(name))
    }

    /// Changes its value.
    #[inline]
    pub fn set(&self, value: Nullable<T>) {
        self.0.set(value);
    }
}

/// A top-level variable that holds instances or primitive values.
pub struct MixedVariable<T>(ManuallyDrop<Cell<Mixed<T>>>);

impl<T> MixedVariable<T> {
    /// [`InstanceVariable::new`].
    #[expect(clippy::new_without_default, reason = "`Default` can't be `const`")]
    pub const fn new() -> Self {
        Self(ManuallyDrop::new(Cell::new(Mixed::Undefined)))
    }

    /// Its value, or `undefined` before it has one.
    #[inline]
    pub fn get(&self) -> Mixed<T> {
        copy_of(&self.0)
    }

    /// Changes its value.
    #[inline]
    pub fn set(&self, value: Mixed<T>) {
        self.0.set(value);
    }
}

/// Declares a module's top-level variables that hold instances or primitive values.
#[macro_export]
macro_rules! mixed_environment {
    ($($name:ident: $of:ty),* $(,)?) => {
        $(::std::thread_local! {
            static $name: $crate::MixedVariable<$of> =
                const { $crate::MixedVariable::new() };
        })*
    };
}

/// Declares a module's top-level variables that hold instances.
#[macro_export]
macro_rules! instance_environment {
    ($($name:ident: $of:ty),* $(,)?) => {
        // Each on its own, as `thread_local!` recurses for every other it declares.
        $(::std::thread_local! {
            pub static $name: $crate::InstanceVariable<$of> =
                const { $crate::InstanceVariable::new() };
        })*
    };
}

/// The fields of a class whose instances can be part of a cycle.
pub trait Cyclic: Any {
    /// What the collector keeps in the instance.
    fn header(&self) -> &Header;

    /// Passes each of the class's [`Link`]s to `links`.
    fn trace(&self, links: &mut Links<'_, '_>);
}

impl std::fmt::Debug for dyn Cyclic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Instance")
    }
}

/// Goes through an instance's [`Link`]s for the collector.
pub struct Links<'a, 't>(&'a mut Tracer<'t>);

impl<'a, 't> Links<'a, 't> {
    pub(crate) fn new(tracer: &'a mut Tracer<'t>) -> Self {
        Self(tracer)
    }

    /// Whether this reports what the instance refers to, and doesn't clear it.
    #[inline]
    pub fn is_visiting(&self) -> bool {
        !self.0.is_clearing()
    }

    pub(crate) fn tracer(&mut self) -> &mut Tracer<'t> {
        self.0
    }

    /// Reports an instance that a table refers to.
    pub fn instance<T: Cyclic>(&mut self, value: &Nullable<T>) {
        if let Some(instance) = value.object() {
            self.0.instance(instance);
        }
    }

    /// Reports a union that a table refers to.
    pub fn mixed<T: Cyclic>(&mut self, value: &Mixed<T>) {
        if let Mixed::Object(instance) = value {
            self.0.instance(instance);
        }
    }

    /// Reports what a field for unions refers to, or clears it.
    pub fn mixed_link<T: Cyclic>(&mut self, link: &MixedLink<T>) {
        if self.is_visiting() {
            // SAFETY: visiting changes no fields.
            self.mixed(unsafe { &*link.0.as_ptr() });
        } else {
            drop(link.0.take());
        }
    }

    /// Reports what a list of unions refers to, or clears it.
    pub fn mixed_elements<T: Cyclic>(&mut self, elements: &Elements<Mixed<T>>) {
        if self.is_visiting() {
            for value in elements.borrow().values() {
                self.mixed(value);
            }
        } else {
            // Dropped once the list can be used again.
            let _contents = elements.clear();
        }
    }

    /// Reports a variable that a function captured.
    pub fn binding(&mut self, binding: &Binding) {
        binding.trace(self.0);
    }

    /// Reports an object.
    pub(crate) fn object(&mut self, object: &crate::Object) {
        object.trace(self.0);
    }

    /// Reports a value that a table refers to.
    pub fn any(&mut self, value: &Value) {
        value.trace(self.0);
    }

    /// Reports what a field refers to, or clears it.
    #[inline]
    pub fn link<T: Cyclic>(&mut self, link: &Link<T>) {
        // SAFETY: visiting changes no fields, and clearing starts after the last use of this.
        let Some(instance) = unsafe { &*link.0.as_ptr() }.object() else {
            return;
        };
        if let Tracer::Count(members) = &mut *self.0 {
            members.explain(instance.header(), |members| members.add_instance(instance));
        } else {
            self.other_link(link);
        }
    }

    #[inline(never)]
    fn other_link<T: Cyclic>(&mut self, link: &Link<T>) {
        if self.is_visiting() {
            // SAFETY: as in `link`.
            self.instance(unsafe { &*link.0.as_ptr() });
        } else {
            drop(link.0.take());
        }
    }

    /// Reports what a list refers to, or clears it.
    pub fn elements<T: Cyclic>(&mut self, elements: &Elements<Nullable<T>>) {
        if self.is_visiting() {
            for value in elements.borrow().values() {
                if let Some(instance) = value.object() {
                    self.0.instance(instance);
                }
            }
        } else {
            // Dropped once the list can be used again.
            let _contents = elements.clear();
        }
    }

    /// Reports what a list of values refers to, or clears it.
    pub fn values(&mut self, elements: &Elements<Value>) {
        if self.is_visiting() {
            for value in elements.borrow().values() {
                value.trace(self.0);
            }
        } else {
            let _contents = elements.clear();
        }
    }

    /// Reports what a field for values refers to, or clears it.
    pub fn value(&mut self, link: &ValueLink) {
        if self.is_visiting() {
            // SAFETY: visiting changes no fields.
            unsafe { &*link.0.as_ptr() }.trace(self.0);
        } else {
            drop(link.0.take());
        }
    }
}

impl<T: Cyclic> Instance<T> {
    /// Assigns one of the instance's own fields.
    #[inline]
    pub fn link<U: Cyclic>(&self, field: impl FnOnce(&T) -> &Link<U>, value: Nullable<U>) {
        let is_newer = matches!(value.object(), Some(other)
            if self.header().is_older_than_node(other.header()));
        let field = field(self);
        // Dropped once the field has its new value.
        let _old = field.0.replace(value);
        if is_newer && !self.header().is_noted() {
            // SAFETY: nothing changes the field while this looks at it.
            if let Some(value) = unsafe { &*field.0.as_ptr() }.object() {
                self.now_holds(value);
            }
        }
    }

    /// Notes that the instance now refers to a newer one. If that refers to nothing newer than this one,
    /// it is numbered as if it had been there first, as in `this.last.next = new Node()`.
    #[inline(never)]
    fn now_holds<U: Cyclic>(&self, value: &Instance<U>) {
        let birth = self.header().before();
        if birth > 0 && value.is_from_before(birth) {
            value.header().predate(birth);
        } else {
            heap::add_candidate(Reference::instance(self));
        }
    }

    /// Whether the instance could have been created with the number `birth`: whether all it refers to
    /// is older than that, or a collection finds the cycles that it is in anyway.
    fn is_from_before(&self, birth: u64) -> bool {
        let mut is_older = true;
        if !self.header().is_noted() {
            self.trace(&mut Links(&mut Tracer::Visit(&mut |reference| {
                is_older &= !reference.header().is_since(birth);
            })));
        }
        is_older
    }

    /// Assigns one of the instance's own fields for unions.
    #[inline]
    pub fn link_mixed<U: Cyclic>(&self, field: impl FnOnce(&T) -> &MixedLink<U>, value: Mixed<U>) {
        let is_newer = is_newer_mixed(&**self, &value);
        let _old = field(self).0.replace(value);
        if is_newer {
            heap::add_candidate(Reference::instance(self));
        }
    }

    /// Assigns one of the instance's own fields for values.
    #[inline]
    pub fn link_value(&self, field: impl FnOnce(&T) -> &ValueLink, value: Value) {
        let is_newer = self.header().is_older_than(&value);
        let _old = field(self).0.replace(value);
        if is_newer {
            heap::add_candidate(Reference::instance(self));
        }
    }
}

/// The same while the instance's constructor runs, on the reference to it that this has.
impl<T: Cyclic> Instance<T> {
    /// Notes that the instance now refers to a newer node. While only its constructor refers to it, it
    /// becomes the newest instead of a candidate.
    #[inline]
    fn now_holds_newer(&self) {
        if self.strong_count() > 1 {
            heap::add_candidate(Reference::instance(self));
        } else {
            self.header().renew();
        }
    }

    /// [`link`](Self::link) in the constructor.
    #[inline]
    pub fn start_link<U: Cyclic>(&self, field: impl FnOnce(&T) -> &Link<U>, value: Nullable<U>) {
        let is_newer = matches!(value.object(), Some(other)
            if self.header().is_older_than_node(other.header()));
        let _old = field(self).0.replace(value);
        if is_newer {
            self.now_holds_newer();
        }
    }

    /// [`link_mixed`](Self::link_mixed) in the constructor.
    #[inline]
    pub fn start_link_mixed<U: Cyclic>(
        &self,
        field: impl FnOnce(&T) -> &MixedLink<U>,
        value: Mixed<U>,
    ) {
        let is_newer = is_newer_mixed(&**self, &value);
        let _old = field(self).0.replace(value);
        if is_newer {
            self.now_holds_newer();
        }
    }

    /// [`link_value`](Self::link_value) in the constructor.
    #[inline]
    pub fn start_link_value(&self, field: impl FnOnce(&T) -> &ValueLink, value: Value) {
        let is_newer = self.header().is_older_than(&value);
        let _old = field(self).0.replace(value);
        if is_newer {
            self.now_holds_newer();
        }
    }
}

impl<T: Cyclic> Instance<T> {
    /// Tells the collector that the instance now holds a value elsewhere than in a [`ValueLink`].
    #[inline]
    pub fn note(&self, value: &Value) {
        if self.header().is_older_than(value) {
            heap::add_candidate(Reference::instance(self));
        }
    }
}

/// A counted reference to a [`Cyclic`] instance of any class.
pub(crate) trait Counted {
    fn header(&self) -> &Header;
    fn share(&self) -> Rc<dyn Cyclic>;

    /// Whether this is the only reference to the instance.
    fn is_only(&self) -> bool;

    /// [`Cyclic::trace`] of the instance.
    fn trace_contents(&self, tracer: &mut Tracer<'_>);

    /// [`share`](Self::share) that isn't counted, and the count.
    fn uncounted(&self) -> (ManuallyDrop<Rc<dyn Cyclic>>, usize) {
        let instance = self.share();
        let count = Rc::strong_count(&instance) - 1;
        // SAFETY: nothing drops the copy, so the count stays right.
        let copy = ManuallyDrop::new(unsafe { std::ptr::read(&raw const instance) });
        (copy, count)
    }
}

impl<T: Cyclic> Counted for Instance<T> {
    fn header(&self) -> &Header {
        (**self).header()
    }

    fn share(&self) -> Rc<dyn Cyclic> {
        self.clone().into_rc()
    }

    #[inline]
    fn is_only(&self) -> bool {
        self.strong_count() == 1
    }

    #[inline]
    fn trace_contents(&self, tracer: &mut Tracer<'_>) {
        self.trace(&mut Links(tracer));
    }
}

impl Counted for Rc<dyn Cyclic> {
    fn header(&self) -> &Header {
        (**self).header()
    }

    fn share(&self) -> Rc<dyn Cyclic> {
        self.clone()
    }

    fn is_only(&self) -> bool {
        Rc::strong_count(self) == 1
    }

    fn trace_contents(&self, tracer: &mut Tracer<'_>) {
        self.trace(&mut Links(tracer));
    }
}

/// [`Cyclic::trace`] for the collector.
pub(crate) fn trace_contents(instance: &dyn Cyclic, tracer: &mut Tracer<'_>) {
    instance.trace(&mut Links(tracer));
}

#[cfg(test)]
mod tests {
    use super::{Cyclic, Header, Instance, Link, Links, Nested, Nullable};
    use crate::heap::collect;

    struct Node {
        header: Header,
        next: Link<Node>,
    }

    impl Cyclic for Node {
        fn header(&self) -> &Header {
            &self.header
        }

        fn trace(&self, links: &mut Links<'_, '_>) {
            links.link(&self.next);
        }
    }

    fn node(next: Nullable<Node>) -> Instance<Node> {
        let node = Instance::new(Node {
            header: Header::new(),
            next: Link::default(),
        });
        node.link(|it| &it.next, next);
        node
    }

    #[test]
    fn cycles_are_freed_once_nothing_else_refers_to_them() {
        crate::heap::start();
        let last = node(Nullable::NULL);
        let first = node(Nullable::of(node(Nullable::of(last.clone()))));
        last.link(|it| &it.next, Nullable::of(first.clone()));
        let weak = std::rc::Rc::downgrade(&last.clone().into_rc());
        drop(last);
        collect(true);
        assert!(weak.upgrade().is_some(), "still in use");
        assert!(first.next.get().known().next.get().known().next.get() == Nullable::of(first));
        collect(true);
        assert!(weak.upgrade().is_none());
    }

    /// What a constructor does that gives its instance a new one, after `register`.
    fn start(register: impl FnOnce(&Instance<Node>)) -> Instance<Node> {
        let this = Instance::new(Node {
            header: Header::new(),
            next: Link::default(),
        });
        register(&this);
        this.start_link(|it| &it.next, Nullable::of(node(Nullable::NULL)));
        this
    }

    /// Whether the collector knows the instance, and frees it once the next one refers to it.
    fn check(this: Instance<Node>, is_known: bool) {
        assert_eq!(this.header.is_noted(), is_known);
        let next = this.next.get().known();
        next.link(|it| &it.next, Nullable::of(this.clone()));
        let weak = std::rc::Rc::downgrade(&this.into_rc());
        drop(next);
        assert!(weak.upgrade().is_some(), "a cycle");
        collect(true);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn a_constructor_makes_no_candidate_until_something_refers_to_its_instance() {
        crate::heap::start();
        check(start(|_| ()), false);
        let known = node(Nullable::NULL);
        let this = start(|this| known.link(|it| &it.next, Nullable::of(this.clone())));
        known.link(|it| &it.next, Nullable::NULL);
        check(this, true);
    }

    /// `last.next = new Node(next)`, and then whether the collector knows `last`.
    fn append(last: &Instance<Node>, next: Nullable<Node>) -> (Instance<Node>, bool) {
        let new = node(next);
        last.link(|it| &it.next, Nullable::of(new.clone()));
        (new, last.header.is_noted())
    }

    #[test]
    fn new_instances_in_older_ones_make_no_candidates_until_they_lead_back() {
        crate::heap::start();
        let first = node(Nullable::NULL);
        let mut last = first.clone();
        for _ in 0..1_000 {
            let (next, is_known) = append(&last, Nullable::NULL);
            assert!(!is_known);
            last = next;
        }
        // The new one leads back to the first.
        let (_, is_known) = append(&last, Nullable::of(first.clone()));
        assert!(is_known);
        let weak = std::rc::Rc::downgrade(&first.into_rc());
        drop(last);
        assert!(weak.upgrade().is_some(), "a cycle");
        collect(true);
        assert!(weak.upgrade().is_none());

        // And one that refers to something newer than the one it is in.
        let old = node(Nullable::NULL);
        let between = node(Nullable::NULL);
        let (_, is_known) = append(&old, Nullable::of(between.clone()));
        assert!(is_known);
        between.link(|it| &it.next, Nullable::of(old.clone()));
        let weak = std::rc::Rc::downgrade(&old.into_rc());
        drop(between);
        collect(true);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn a_long_chain_is_freed_without_overflow() {
        std::thread::Builder::new()
            .stack_size(1 << 25)
            .spawn(|| {
                crate::heap::set_stack_start();
                let mut head = Nullable::NULL;
                for _ in 0..1_000_000 {
                    head = Nullable::of(node(head));
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn a_long_chain_of_fixed_fields_is_freed_without_overflow() {
        struct Fixed {
            next: Nested<Nullable<Fixed>>,
        }
        std::thread::Builder::new()
            .stack_size(1 << 25)
            .spawn(|| {
                crate::heap::set_stack_start();
                let mut head = Nullable::NULL;
                for _ in 0..1_000_000 {
                    let next = Nested::new(head);
                    head = Nullable::of(Instance::new(Fixed { next }));
                }
                assert!(head.known().next.is_object());
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn nullish_ones_take_no_space_of_their_own() {
        assert_eq!(size_of::<Nullable<Node>>(), size_of::<usize>());
        let one = node(Nullable::NULL);
        let (null, undefined, object) = (
            Nullable::<Node>::NULL,
            Nullable::<Node>::default(),
            Nullable::of(one.clone()),
        );
        assert!(null.is_null() && null.is_nullish() && !null.is_undefined());
        assert!(undefined.is_undefined() && undefined.is_nullish() && !undefined.is_null());
        assert!(object.is_object() && !object.is_null() && !object.is_undefined());
        assert!(null != undefined && null.is_loosely_equal(&undefined) && null == null.clone());
        assert_eq!(one.strong_count(), 2);
        let copy = object.clone();
        assert!(copy == object && copy.known() == one);
        assert_eq!(one.strong_count(), 2);
        assert!(
            object
                .into_object()
                .is_some_and(|it| it.strong_count() == 2)
        );
        assert_eq!(one.strong_count(), 1);
        assert!(null.clone().into_object().is_none() && undefined.into_object().is_none());
    }
}
