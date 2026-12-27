//! What functions capture that the compiler makes Rust structs of.
//!
//! Such a function has no object. What calls it knows the types of its parameters and of what it
//! returns, and calls its code through a pointer that the struct holds, next to its [`Captures`].

use std::{any::TypeId, marker::PhantomData, mem::ManuallyDrop};

use crate::{
    Completion, Value,
    environment::Binding,
    instance::{Cyclic, Instance, Links, Nullable},
    operations::not_a_function,
    trace::{Trace, Tracer},
};

/// The instance in a variable that a function captured and nothing changes, or `null` or
/// `undefined`. Only the function's code knows of what class it is.
pub struct Kept {
    /// A `Nullable` of the type that `class` is for, with its count.
    instance: ManuallyDrop<Nullable<()>>,
    class: &'static KeptClass,
}

struct KeptClass {
    id: TypeId,
    /// Gives back the count. The instance must be of this class.
    release: unsafe fn(&mut ManuallyDrop<Nullable<()>>),
    /// Counts one more reference to the instance, which must be of this class.
    count: unsafe fn(&Nullable<()>),
    /// Reports the instance, which must be of this class.
    trace: unsafe fn(&Nullable<()>, &mut Links<'_, '_>),
}

/// Makes the [`KeptClass`] of `T`.
struct KeptAs<T>(PhantomData<T>);

impl<T: 'static> KeptAs<T> {
    const PLAIN: &'static KeptClass = &KeptClass {
        id: TypeId::of::<T>(),
        release: Self::release,
        count: Self::count,
        trace: |_, _| {},
    };

    unsafe fn count(instance: &Nullable<()>) {
        // SAFETY: the caller says that this is a `Nullable<T>`.
        std::mem::forget(unsafe { instance.cast::<T>() }.clone());
    }

    unsafe fn release(instance: &mut ManuallyDrop<Nullable<()>>) {
        // SAFETY: the caller says that this is a `Nullable<T>`, and it isn't used again.
        unsafe {
            std::ptr::from_mut(instance)
                .cast::<Nullable<T>>()
                .drop_in_place();
        }
    }
}

impl<T: Cyclic> KeptAs<T> {
    const CYCLIC: &'static KeptClass = &KeptClass {
        id: TypeId::of::<T>(),
        release: Self::release,
        count: Self::count,
        trace: Self::trace,
    };

    unsafe fn trace(instance: &Nullable<()>, links: &mut Links<'_, '_>) {
        // SAFETY: the caller says that this is a `Nullable<T>`.
        links.instance(unsafe { instance.cast::<T>() });
    }
}

impl Kept {
    fn with<T>(instance: Nullable<T>, class: &'static KeptClass) -> Self {
        let instance = ManuallyDrop::new(instance);
        Self {
            // SAFETY: it is only used as a `Nullable<T>` again, which `class` is for.
            instance: ManuallyDrop::new(unsafe { std::ptr::read(instance.cast::<()>()) }),
            class,
        }
    }

    /// One of a class whose instances can't lead back to the function.
    #[inline]
    pub fn of<T: 'static>(instance: &Nullable<T>) -> Self {
        Self::taking(instance.clone())
    }

    /// One of a class whose instances can.
    #[inline]
    pub fn of_cyclic<T: Cyclic>(instance: &Nullable<T>) -> Self {
        Self::taking_cyclic(instance.clone())
    }

    /// [`of`](Self::of) with the count that `instance` has.
    #[inline]
    pub(crate) fn taking<T: 'static>(instance: Nullable<T>) -> Self {
        Self::with(instance, KeptAs::<T>::PLAIN)
    }

    /// [`of_cyclic`](Self::of_cyclic) with the count that `instance` has.
    #[inline]
    pub(crate) fn taking_cyclic<T: Cyclic>(instance: Nullable<T>) -> Self {
        Self::with(instance, KeptAs::<T>::CYCLIC)
    }

    /// The instance, `null` or `undefined`, if `T` is its class.
    #[inline]
    pub(crate) fn if_of<T: 'static>(&self) -> Option<&Nullable<T>> {
        // SAFETY: it is of that class.
        (self.class.id == TypeId::of::<T>()).then(|| unsafe { self.instance.cast::<T>() })
    }

    /// The instance, `null` or `undefined`.
    #[inline]
    pub fn nullable<T: 'static>(&self) -> &Nullable<T> {
        let instance = self.if_of();
        instance.expect("the compiler knows the class of what it captured")
    }

    /// The instance, which is always there.
    #[inline]
    pub fn instance<T: 'static>(&self) -> &Instance<T> {
        self.nullable().known_ref()
    }
}

impl Trace for Kept {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        // SAFETY: `class` is that of the instance.
        unsafe { (self.class.trace)(&self.instance, &mut Links::new(tracer)) }
    }
}

impl Clone for Kept {
    fn clone(&self) -> Self {
        // SAFETY: `class` is that of the instance, and the copy has the count that this adds.
        let instance = unsafe {
            (self.class.count)(&self.instance);
            std::ptr::read(&raw const self.instance)
        };
        Self {
            instance,
            class: self.class,
        }
    }
}

impl std::fmt::Debug for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Instance")
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        // SAFETY: `class` is that of the instance, and nothing uses it after this.
        unsafe { (self.class.release)(&mut self.instance) }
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
    pub(crate) fn report(&self, links: &mut Links<'_, '_>) {
        let tracer = links.tracer();
        self.bindings.trace(tracer);
        self.values.trace(tracer);
        self.instances.trace(tracer);
    }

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
