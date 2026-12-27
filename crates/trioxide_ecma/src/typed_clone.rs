//! `structuredClone` of instances, which gives instances of the same structs.
//!
//! The compiler only uses this for kinds whose instances can't contain themselves, and which hold
//! nothing that can't be cloned. So there are no errors, and the copy of an instance can be made
//! after those of all that it holds.

use std::{any::Any, fmt};

use rustc_hash::FxHashMap;

use crate::{
    Value,
    instance::{Instance, Nullable},
    list::{List, OptionalBoolean, OptionalInteger, OptionalNumber, OptionalString},
    mixed::{Mixed, Primitives},
    small::{NullableSmall, Small},
    string::JsString,
    table::Collection,
    tag::Tag,
};

/// The copies that one call of `structuredClone` has made.
#[derive(Default)]
pub struct Clones {
    /// By where the originals are, of those that more than one reference leads to.
    made: FxHashMap<*const (), Box<dyn Any>>,
}

impl fmt::Debug for Clones {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Clones").finish_non_exhaustive()
    }
}

/// Something that `structuredClone` can copy.
pub trait TypedClone {
    /// Its copy. What is there twice is there twice in the copy too.
    #[must_use]
    fn typed_clone(&self, clones: &mut Clones) -> Self;
}

/// A struct whose instances `structuredClone` can copy.
pub trait CloneStruct: Sized + 'static {
    /// A copy, with copies of all that it holds.
    fn clone_instance(&self, clones: &mut Clones) -> Instance<Self>;
}

/// `structuredClone(value)`.
#[must_use]
pub fn typed_clone<T: TypedClone>(value: &T) -> T {
    value.typed_clone(&mut Clones::default())
}

/// A list with copies of the elements of another.
pub fn clone_list<L: List<Element: TypedClone>>(list: &L, clones: &mut Clones) -> Instance<L> {
    let elements = list.elements().map_all(|it| it.typed_clone(clones));
    Instance::new(L::holding(elements))
}

/// A `Map`, `Set` or dictionary with copies of the entries of another.
pub fn clone_collection<C>(collection: &C, clones: &mut Clones) -> Instance<C>
where
    C: Collection<Key: TypedClone, Value: TypedClone>,
{
    let entries = collection.table().entries().into_iter();
    Instance::with_entries(
        entries.map(|(key, value)| (key.typed_clone(clones), value.typed_clone(clones))),
    )
}

impl<T: CloneStruct> TypedClone for Instance<T> {
    fn typed_clone(&self, clones: &mut Clones) -> Self {
        if self.is_only_reference() {
            return self.clone_instance(clones);
        }
        let place = std::ptr::from_ref::<T>(self).cast();
        let made = clones.made.get(&place);
        if let Some(made) = made.and_then(|it| it.downcast_ref::<Self>()) {
            return made.clone();
        }
        let copy = self.clone_instance(clones);
        clones.made.insert(place, Box::new(copy.clone()));
        copy
    }
}

impl<T: CloneStruct> TypedClone for Nullable<T> {
    fn typed_clone(&self, clones: &mut Clones) -> Self {
        match self.object() {
            Some(instance) => Self::of(instance.typed_clone(clones)),
            None => self.clone(),
        }
    }
}

/// A value that nothing can tell from its copy, and which only holds such values.
impl<T: Clone> TypedClone for Small<T> {
    #[inline]
    fn typed_clone(&self, _: &mut Clones) -> Self {
        self.clone()
    }
}

impl<T: Clone> TypedClone for NullableSmall<T> {
    #[inline]
    fn typed_clone(&self, _: &mut Clones) -> Self {
        self.clone()
    }
}

macro_rules! primitives {
    ($($ty:ty),*) => {
        $(impl TypedClone for $ty {
            #[inline]
            fn typed_clone(&self, _: &mut Clones) -> Self {
                self.clone()
            }
        })*
    };
}

primitives!(
    (),
    f64,
    i64,
    bool,
    JsString,
    OptionalNumber,
    OptionalInteger,
    OptionalBoolean,
    OptionalString,
    Tag,
    Mixed<Primitives>,
    // Only primitives, in properties that have several types.
    Value
);
