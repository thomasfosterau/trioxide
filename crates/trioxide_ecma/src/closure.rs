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
    trace::Tracer,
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
    /// Reports the instance, which must be of this class.
    trace: unsafe fn(&Nullable<()>, &mut Links<'_, '_>),
}

/// Makes the [`KeptClass`] of `T`.
struct KeptAs<T>(PhantomData<T>);

impl<T: 'static> KeptAs<T> {
    const PLAIN: &'static KeptClass = &KeptClass {
        id: TypeId::of::<T>(),
        release: Self::release,
        trace: |_, _| {},
    };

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
        trace: Self::trace,
    };

    unsafe fn trace(instance: &Nullable<()>, links: &mut Links<'_, '_>) {
        // SAFETY: the caller says that this is a `Nullable<T>`.
        links.instance(unsafe { instance.cast::<T>() });
    }
}

impl Kept {
    fn with<T>(instance: &Nullable<T>, class: &'static KeptClass) -> Self {
        let instance = ManuallyDrop::new(instance.clone());
        Self {
            // SAFETY: it is only used as a `Nullable<T>` again, which `class` is for.
            instance: ManuallyDrop::new(unsafe { std::ptr::read(instance.cast::<()>()) }),
            class,
        }
    }

    /// An instance that can't lead back to the function.
    #[inline]
    pub fn new<T: 'static>(instance: &Nullable<T>) -> Self {
        Self::with(instance, KeptAs::<T>::PLAIN)
    }

    /// One that can.
    #[inline]
    pub fn cyclic<T: Cyclic>(instance: &Nullable<T>) -> Self {
        Self::with(instance, KeptAs::<T>::CYCLIC)
    }

    /// The instance, `null` or `undefined`.
    #[inline]
    pub fn nullable<T: 'static>(&self) -> &Nullable<T> {
        assert!(
            self.class.id == TypeId::of::<T>(),
            "the compiler knows the variable's class"
        );
        // SAFETY: it is of that class.
        unsafe { self.instance.cast::<T>() }
    }

    /// The instance in a variable that always holds one.
    #[inline]
    pub fn known<T: 'static>(&self) -> &Instance<T> {
        self.nullable().known_ref()
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        // SAFETY: `class` is that of the instance.
        unsafe { (self.class.trace)(&self.instance, links) }
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        // SAFETY: `class` is that of the instance, and nothing uses it after this.
        unsafe { (self.class.release)(&mut self.instance) }
    }
}

/// Reports what a function kept to the collector.
pub(crate) fn trace_kept(kept: &[Kept], tracer: &mut Tracer<'_>) {
    let mut links = Links::new(tracer);
    for instance in kept {
        instance.trace(&mut links);
    }
}

/// The variables around a function that it uses.
pub struct Captures {
    bindings: Box<[Binding]>,
    /// Those that keep the value they had when the function was made.
    values: Box<[Value]>,
    /// The same for those that hold instances.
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
            instances: Box::new(instances),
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
                instance.trace(self);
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
