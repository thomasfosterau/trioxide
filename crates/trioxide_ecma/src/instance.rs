//! Instances of classes that the compiler makes Rust structs of.
//!
//! The compiler does this for classes whose instances it follows everywhere: they are only ever
//! in variables, parameters, results and fields whose types it knows. Such an instance has no
//! shape and no prototype, and its class no object. Values never hold one.
//!
//! An instance is counted like an object. A class whose instances can refer to each other in a
//! cycle has a [`Header`] among its fields, and [`Link`]s for those that can be part of one, for
//! the collector (`heap.rs`).

use std::{any::Any, cell::Cell, mem::ManuallyDrop, ops::Deref, rc::Rc};

use crate::{
    Completion, Throw, Value,
    environment::{Binding, uninitialized},
    heap::{self, Freed, Header},
    list::Elements,
    operations::{get_v, put_value},
    trace::{Reference, Trace as _, Tracer},
};

/// A reference to an instance with the fields `T`.
pub struct Instance<T>(pub(crate) Rc<T>);

impl<T> Instance<T> {
    /// A new instance.
    pub fn new(fields: T) -> Self {
        Self(Rc::new(fields))
    }
}

impl<T> Clone for Instance<T> {
    #[inline]
    fn clone(&self) -> Self {
        Self(Rc::clone(&self.0))
    }
}

impl<T> Deref for Instance<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        &self.0
    }
}

/// `IsStrictlyEqual`.
impl<T> PartialEq for Instance<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// An instance, `null` or `undefined`.
#[derive(Default)]
pub enum Nullable<T> {
    /// `undefined`.
    #[default]
    Undefined,
    /// `null`.
    Null,
    /// An instance.
    Object(Instance<T>),
}

impl<T> Clone for Nullable<T> {
    #[inline]
    fn clone(&self) -> Self {
        match self {
            Self::Undefined => Self::Undefined,
            Self::Null => Self::Null,
            Self::Object(instance) => Self::Object(instance.clone()),
        }
    }
}

/// `IsStrictlyEqual`.
impl<T> PartialEq for Nullable<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Undefined, Self::Undefined) | (Self::Null, Self::Null) => true,
            (Self::Object(a), Self::Object(b)) => a == b,
            _ => false,
        }
    }
}

impl<T> Nullable<T> {
    /// Whether it is neither `null` nor `undefined`, which is also `ToBoolean`.
    #[inline]
    pub fn is_object(&self) -> bool {
        matches!(self, Self::Object(_))
    }

    /// The instance, if it is one.
    #[inline]
    pub fn object(&self) -> Option<&Instance<T>> {
        match self {
            Self::Object(instance) => Some(instance),
            _ => None,
        }
    }

    /// Whether it is `null` or `undefined`.
    #[inline]
    pub fn is_nullish(&self) -> bool {
        !self.is_object()
    }

    /// Whether it is `undefined`.
    #[inline]
    pub fn is_undefined(&self) -> bool {
        matches!(self, Self::Undefined)
    }

    /// Whether it is `null`.
    #[inline]
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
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
        match self {
            Self::Object(instance) => Ok(instance),
            _ => Err(self.no_property(key, false)),
        }
    }

    /// The instance, for assigning its property `key`. Throws as `PutValue` does.
    #[inline]
    pub fn assigning(&self, key: &str) -> Completion<&Instance<T>> {
        match self {
            Self::Object(instance) => Ok(instance),
            _ => Err(self.no_property(key, true)),
        }
    }

    /// The instance in a variable or field that the compiler knows holds one.
    #[inline]
    pub fn known(self) -> Instance<T> {
        match self {
            Self::Object(instance) => instance,
            _ => unreachable!("the compiler proved this to be an instance"),
        }
    }

    /// A reference to that.
    #[inline]
    pub fn known_ref(&self) -> &Instance<T> {
        match self {
            Self::Object(instance) => instance,
            _ => unreachable!("the compiler proved this to be an instance"),
        }
    }

    /// The value of one that isn't an instance.
    pub fn nullish(&self) -> Value {
        match self {
            Self::Undefined => Value::Undefined,
            Self::Null => Value::Null,
            Self::Object(_) => unreachable!("the compiler keeps instances out of values"),
        }
    }

    /// One that is `null` or `undefined`, as `value` is.
    pub fn from_nullish(value: &Value) -> Self {
        match value {
            Value::Undefined => Self::Undefined,
            Value::Null => Self::Null,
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

/// What `look` gets of what a cell holds. It must not run code that could change that.
#[inline]
fn look_at<T, R>(cell: &Cell<T>, look: impl FnOnce(&T) -> R) -> R {
    // SAFETY: the cell belongs to this thread, and `look` doesn't change what it holds, which
    // its callers promise.
    look(unsafe { &*cell.as_ptr() })
}

/// A copy of what a cell holds. Making one of a value never runs code of the program.
#[inline]
fn copy_of<T: Clone>(cell: &Cell<T>) -> T {
    look_at(cell, T::clone)
}

/// A field that can hold more than a Number or Boolean.
#[derive(Default)]
pub struct Field<T: Default>(Cell<T>);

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
}

/// A field for an instance that can lead back to the one the field is in.
pub struct Link<T: 'static>(Cell<Nullable<T>>);

impl<T> Default for Link<T> {
    fn default() -> Self {
        Self(Cell::new(Nullable::Undefined))
    }
}

impl<T> Link<T> {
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
}

impl<T> Drop for Link<T> {
    #[inline]
    fn drop(&mut self) {
        // A long chain would overflow the stack.
        if heap::is_stack_deep()
            && let Nullable::Object(instance) = self.0.take()
        {
            heap::free_later(Freed::Instance(instance.0 as Rc<dyn Any>));
        }
    }
}

/// A top-level variable that holds instances.
pub struct InstanceVariable<T>(ManuallyDrop<Cell<Nullable<T>>>);

impl<T> InstanceVariable<T> {
    /// A variable that isn't initialised yet.
    #[expect(clippy::new_without_default, reason = "`Default` can't be `const`")]
    pub const fn new() -> Self {
        Self(ManuallyDrop::new(Cell::new(Nullable::Undefined)))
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
        match self.get() {
            Nullable::Object(instance) => Ok(instance),
            _ => Err(uninitialized(name)),
        }
    }

    /// Changes its value.
    #[inline]
    pub fn set(&self, value: Nullable<T>) {
        self.0.set(value);
    }
}

/// Declares a module's top-level variables that hold instances.
#[macro_export]
macro_rules! instance_environment {
    ($($name:ident: $of:ty),* $(,)?) => {
        ::std::thread_local! {
            $(static $name: $crate::InstanceVariable<$of> =
                const { $crate::InstanceVariable::new() };)*
        }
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

impl Links<'_, '_> {
    /// Whether this reports what the instance refers to, and doesn't clear it.
    pub(crate) fn is_visiting(&self) -> bool {
        matches!(self.0, Tracer::Visit(_))
    }

    /// Reports an instance that a table refers to.
    pub fn instance<T: Cyclic>(&mut self, value: &Nullable<T>) {
        if let (Tracer::Visit(visit), Nullable::Object(instance)) = (&mut *self.0, value) {
            visit(Reference::Instance(&instance.0));
        }
    }

    /// Reports a variable that a function captured.
    pub(crate) fn binding(&mut self, binding: &Binding) {
        binding.trace(self.0);
    }

    /// Reports a value that a table refers to.
    pub fn any(&mut self, value: &Value) {
        value.trace(self.0);
    }

    /// Reports what a field refers to, or clears it.
    pub fn link<T: Cyclic>(&mut self, link: &Link<T>) {
        let value = link.0.take();
        if let Tracer::Visit(visit) = &mut *self.0 {
            if let Nullable::Object(instance) = &value {
                visit(Reference::Instance(&instance.0));
            }
            link.0.set(value);
        }
    }

    /// Reports what a list refers to, or clears it.
    pub fn elements<T: Cyclic>(&mut self, elements: &Elements<Nullable<T>>) {
        if let Tracer::Visit(visit) = &mut *self.0 {
            for value in elements.0.borrow().values() {
                if let Nullable::Object(instance) = value {
                    visit(Reference::Instance(&instance.0));
                }
            }
        } else {
            // Dropped once the list can be used again.
            let _contents = elements.0.take();
        }
    }

    /// Reports what a list of values refers to, or clears it.
    pub fn values(&mut self, elements: &Elements<Value>) {
        if let Tracer::Visit(_) = &*self.0 {
            for value in elements.0.borrow().values() {
                value.trace(self.0);
            }
        } else {
            let _contents = elements.0.take();
        }
    }

    /// Reports what a field for values refers to, or clears it.
    pub fn value(&mut self, link: &ValueLink) {
        let value = link.0.take();
        if let Tracer::Visit(_) = &*self.0 {
            value.trace(self.0);
            link.0.set(value);
        }
    }
}

impl<T: Cyclic> Instance<T> {
    /// Assigns one of the instance's own fields.
    #[inline]
    pub fn link<U: Cyclic>(&self, field: impl FnOnce(&T) -> &Link<U>, value: Nullable<U>) {
        let is_newer = matches!(&value, Nullable::Object(other)
            if self.header().is_older_than_node(other.header()));
        // Dropped once the field has its new value.
        let _old = field(self).0.replace(value);
        if is_newer {
            heap::add_candidate(Reference::Instance(&self.0));
        }
    }

    /// Assigns one of the instance's own fields for values.
    #[inline]
    pub fn link_value(&self, field: impl FnOnce(&T) -> &ValueLink, value: Value) {
        let is_newer = self.header().is_older_than(&value);
        let _old = field(self).0.replace(value);
        if is_newer {
            heap::add_candidate(Reference::Instance(&self.0));
        }
    }
}

/// A counted reference to a [`Cyclic`] instance of any class.
pub(crate) trait Counted {
    fn header(&self) -> &Header;
    fn strong_count(&self) -> usize;
    fn share(&self) -> Rc<dyn Cyclic>;
}

impl<T: Cyclic> Counted for Rc<T> {
    fn header(&self) -> &Header {
        (**self).header()
    }

    fn strong_count(&self) -> usize {
        Self::strong_count(self)
    }

    fn share(&self) -> Rc<dyn Cyclic> {
        self.clone()
    }
}

impl Counted for Rc<dyn Cyclic> {
    fn header(&self) -> &Header {
        (**self).header()
    }

    fn strong_count(&self) -> usize {
        Self::strong_count(self)
    }

    fn share(&self) -> Rc<dyn Cyclic> {
        self.clone()
    }
}

/// [`Cyclic::trace`] for the collector.
pub(crate) fn trace_contents(instance: &dyn Cyclic, tracer: &mut Tracer<'_>) {
    instance.trace(&mut Links(tracer));
}

#[cfg(test)]
mod tests {
    use super::{Cyclic, Header, Instance, Link, Links, Nullable};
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
        let last = node(Nullable::Null);
        let first = node(Nullable::Object(node(Nullable::Object(last.clone()))));
        last.link(|it| &it.next, Nullable::Object(first.clone()));
        let weak = std::rc::Rc::downgrade(&last.0);
        drop(last);
        collect(true);
        assert!(weak.upgrade().is_some(), "still in use");
        assert!(first.next.get().known().next.get().known().next.get() == Nullable::Object(first));
        collect(true);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn a_long_chain_is_freed_without_overflow() {
        std::thread::Builder::new()
            .stack_size(1 << 25)
            .spawn(|| {
                crate::heap::set_stack_start();
                let mut head = Nullable::Null;
                for _ in 0..1_000_000 {
                    head = Nullable::Object(node(head));
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
