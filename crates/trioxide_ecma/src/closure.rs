//! What functions capture that the compiler makes Rust structs of.
//!
//! Such a function has no object. What calls it knows the types of its parameters and of what it
//! returns, and calls its code through a pointer that the struct holds, next to its [`Captures`].

use std::{any::Any, marker::PhantomData, mem::ManuallyDrop, ops::Deref, rc::Rc};

use crate::{
    Completion, Value,
    environment::Binding,
    instance::{Cyclic, Instance, Links, Nullable},
    operations::not_a_function,
    trace::{Trace, Tracer},
};

/// An instance that a function captured, or `null` or `undefined` instead of one, from a variable
/// whose value doesn't change.
#[derive(Debug, Clone)]
pub struct Kept(What);

#[derive(Debug, Clone)]
enum What {
    Nullish(Value),
    /// The instance of a class that can't lead back to the function.
    Instance(Rc<dyn Any>),
    /// One that can.
    Cyclic(Rc<dyn Cyclic>),
}

impl Kept {
    /// One of a class whose instances can't lead back to the function.
    pub fn of<T: 'static>(value: &Nullable<T>) -> Self {
        Self(match value.object() {
            Some(instance) => What::Instance(instance.clone().into_rc()),
            None => What::Nullish(value.nullish()),
        })
    }

    /// One of a class whose instances can.
    pub fn of_cyclic<T: Cyclic>(value: &Nullable<T>) -> Self {
        Self(match value.object() {
            Some(instance) => What::Cyclic(instance.clone().into_rc()),
            None => What::Nullish(value.nullish()),
        })
    }

    fn known<T: 'static>(&self) -> Option<&T> {
        let instance: &dyn Any = match &self.0 {
            What::Nullish(_) => return None,
            What::Instance(instance) => &**instance,
            What::Cyclic(instance) => &**instance,
        };
        let instance = instance.downcast_ref();
        Some(instance.expect("the compiler knows the class of what it captured"))
    }

    /// The instance, which is always there.
    #[inline]
    pub fn instance<T: 'static>(&self) -> Lending<'_, Instance<T>> {
        let instance = self.known().expect("compiled code captured an instance");
        // SAFETY: it is in an `Rc`, whose count stays with `self`.
        Lending::new(Instance::from_rc(unsafe { Rc::from_raw(instance) }))
    }

    /// The same for one that could be `null` or `undefined`.
    #[inline]
    pub fn nullable<T: 'static>(&self) -> Lending<'_, Nullable<T>> {
        Lending::new(match (self.known(), &self.0) {
            // SAFETY: as above.
            (Some(it), _) => Nullable::of(Instance::from_rc(unsafe { Rc::from_raw(it) })),
            (None, What::Nullish(value)) => Nullable::from_nullish(value),
            (None, _) => Nullable::UNDEFINED,
        })
    }
}

impl Trace for Kept {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        if let What::Cyclic(instance) = &self.0 {
            tracer.instance(instance);
        }
    }
}

/// A reference to an instance that isn't counted, as something else has one for as long.
#[derive(Debug)]
pub struct Lending<'k, T>(ManuallyDrop<T>, PhantomData<&'k ()>);

impl<T> Lending<'_, T> {
    #[inline]
    fn new(value: T) -> Self {
        Self(ManuallyDrop::new(value), PhantomData)
    }
}

impl<T> Deref for Lending<'_, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        &self.0
    }
}

/// The variables around a function that it uses.
pub struct Captures {
    bindings: Box<[Binding]>,
    /// Those that keep the value they had when the function was made.
    values: Box<[Value]>,
    /// The same for instances.
    instances: Box<[Kept]>,
}

impl Captures {
    /// Those of a function that is made now.
    pub fn new<const N: usize, const M: usize, const K: usize>(
        bindings: [&Binding; N],
        values: [&Value; M],
        instances: [Kept; K],
    ) -> Self {
        Self {
            bindings: bindings.into_iter().cloned().collect(),
            values: values.into_iter().cloned().collect(),
            instances: instances.into_iter().collect(),
        }
    }

    /// The bindings, in the order that [`Self::new`] got them.
    #[inline]
    pub fn captures<const N: usize>(&self) -> &[Binding; N] {
        let bindings = (&*self.bindings).try_into().ok();
        bindings.expect("compiled code knows what it captured")
    }

    /// The values, in the order that [`Self::new`] got them.
    #[inline]
    pub fn values<const N: usize>(&self) -> &[Value; N] {
        let values = (&*self.values).try_into().ok();
        values.expect("compiled code knows what it captured")
    }

    /// The instances, in the order that [`Self::new`] got them.
    #[inline]
    pub fn instances<const N: usize>(&self) -> &[Kept; N] {
        let instances = (&*self.instances).try_into().ok();
        instances.expect("compiled code knows what it captured")
    }

    /// All of them, for the body of an async function, which can outlive the function.
    #[inline]
    pub fn owned<const N: usize, const M: usize, const K: usize>(&self) -> OwnCaptures<N, M, K> {
        OwnCaptures {
            bindings: self.captures().clone(),
            values: self.values().clone(),
            instances: self.instances().clone(),
        }
    }
}

/// [`Captures`] that the body of an async function has for itself.
#[derive(Debug)]
pub struct OwnCaptures<const N: usize, const M: usize, const K: usize> {
    bindings: [Binding; N],
    values: [Value; M],
    instances: [Kept; K],
}

impl<const N: usize, const M: usize, const K: usize> OwnCaptures<N, M, K> {
    /// [`Captures::captures`].
    #[inline]
    pub fn captures(&self) -> &[Binding; N] {
        &self.bindings
    }

    /// [`Captures::values`].
    #[inline]
    pub fn values(&self) -> &[Value; M] {
        &self.values
    }

    /// [`Captures::instances`].
    #[inline]
    pub fn instances(&self) -> &[Kept; K] {
        &self.instances
    }
}

impl Links<'_, '_> {
    /// Reports what a function captured. That stays when the collector clears the function, as
    /// any cycle through it also goes through something that can change.
    pub fn captures(&mut self, captures: &Captures) {
        if self.is_visiting() {
            for binding in &captures.bindings {
                self.binding(binding);
            }
            for value in &captures.values {
                self.any(value);
            }
            for instance in &captures.instances {
                instance.trace(self.tracer());
            }
        }
    }
}

impl<T> Nullable<T> {
    /// The function, for a call of it, which is `source` in the program. Throws if it is none.
    #[inline]
    pub fn callable(&self, source: &str) -> Completion<&Instance<T>> {
        self.object().ok_or_else(|| not_a_function(source))
    }
}
