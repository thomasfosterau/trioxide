//! Objects made of instances, for `console` to print.
//!
//! Printing only reads, and nothing keeps what it is given. So a program can print structs that
//! have no objects, and gets the same text. Copies of an instance that is there twice are one
//! object, as what is printed can contain itself.

use std::{collections::VecDeque, fmt};

use rustc_hash::FxHashMap;

use crate::{
    Attributes, Object, PropertyKey, Value,
    instance::{Instance, Nullable},
    list::{List, OptionalBoolean, OptionalInteger, OptionalNumber, OptionalString},
    string::JsString,
};

/// How far in `console` prints at most, with one to spare: `%o` shows 5 levels, and says of an
/// object further in only that it is one.
const MOST_LEVELS: usize = 6;

/// Adds an instance's properties to its copy.
type Fill = Box<dyn FnOnce(&mut Copies)>;

/// The copies of the instances that one call is given.
#[derive(Default)]
pub struct Copies {
    /// By where the instances are, which they stay at while this has them.
    made: FxHashMap<*const (), Object>,
    /// Those without properties yet, with how far in they are. The nearest are first, so none is
    /// left empty that is also further out.
    open: VecDeque<(usize, Fill)>,
    level: usize,
    /// Whether the copies get their properties only when something looks for them.
    is_lazy: bool,
}

impl fmt::Debug for Copies {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Copies").finish_non_exhaustive()
    }
}

/// Something that instances hold.
pub trait Copied {
    /// The value it has outside of them.
    fn copied(&self, copies: &mut Copies) -> Value;
}

/// A struct whose instances can be copied to objects.
pub trait CopyStruct: Sized + 'static {
    /// The object without its properties.
    fn empty(&self) -> Object {
        Object::new()
    }

    /// The object that holds the instance instead of a copy, if there can be one.
    fn whole(_instance: &Instance<Self>) -> Option<Value> {
        None
    }

    /// Adds the properties.
    fn fill(&self, object: &Object, copies: &mut Copies);
}

impl Copies {
    /// Copies for code that may look at everything, and later.
    pub(crate) fn lazy() -> Self {
        Self {
            is_lazy: true,
            ..Self::default()
        }
    }

    /// The copy of what an instance holds or a call is given, which has no properties yet.
    pub fn copy(&mut self, value: &impl Copied) -> Value {
        value.copied(self)
    }

    /// An object without properties that is printed as an instance of the class with this name.
    #[must_use]
    pub fn instance_of(class: &str) -> Object {
        Object::create(Some(Self::prototype(class, Object::new())))
    }

    /// Makes `prototype` that of a class with this name.
    pub(crate) fn prototype(class: &str, prototype: Object) -> Object {
        let constructor = crate::function::builtin_constructor(class, 0, |_| Ok(Value::Undefined));
        constructor.define(
            crate::key!("prototype"),
            (&prototype).into(),
            Attributes::NONE,
        );
        prototype.define(
            crate::key!("constructor"),
            constructor.into(),
            Attributes::HIDDEN,
        );
        prototype
    }

    /// Adds the properties to all copies. `values` is what the call is given.
    #[must_use]
    pub fn finish<const N: usize>(mut self, values: [Value; N]) -> [Value; N] {
        // `%j` is replaced by all of the object as JSON.
        let is_whole = matches!(&values[..], [Value::String(format), _, ..]
            if format.to_string().contains("%j"));
        while let Some((level, fill)) = self.open.pop_front() {
            if level < MOST_LEVELS || is_whole {
                self.level = level + 1;
                fill(&mut self);
            }
        }
        values
    }

    fn instance<T: CopyStruct>(&mut self, instance: &Instance<T>) -> Value {
        if let Some(object) = T::whole(instance) {
            return object;
        }
        let place = std::ptr::from_ref::<T>(instance).cast();
        if let Some(object) = self.made.get(&place) {
            return object.into();
        }
        let mut object = instance.empty();
        if self.is_lazy {
            if object.as_array().is_none() {
                object = crate::boxed::inner(instance, object.parent());
            }
            self.made.insert(place, object.clone());
            if object.as_array().is_some() {
                instance.fill(&object, self);
            }
            return object.into();
        }
        self.made.insert(place, object.clone());
        let (instance, copy) = (instance.clone(), object.clone());
        let fill = move |copies: &mut Self| instance.fill(&copy, copies);
        self.open.push_back((self.level, Box::new(fill)));
        object.into()
    }
}

impl<T: CopyStruct> Copied for Nullable<T> {
    fn copied(&self, copies: &mut Copies) -> Value {
        match self.object() {
            Some(instance) => copies.instance(instance),
            None => self.nullish(),
        }
    }
}

impl<T: CopyStruct> Copied for Instance<T> {
    fn copied(&self, copies: &mut Copies) -> Value {
        copies.instance(self)
    }
}

/// Puts copies of the elements of a list in an array without any.
///
/// Each list that needs this has a [`CopyStruct`] of its own, as Rust can't tell that lists which
/// hold lists like themselves have one if all of them share it.
pub fn copy_elements<L: List<Element: Copied>>(list: &L, array: &Object, copies: &mut Copies) {
    let elements = list.elements();
    for (index, element) in elements.with_indexes() {
        let value = element.copied(copies);
        array.literal_property(PropertyKey::Index(index), value);
    }
    let length = Value::from(elements.length());
    // Holes at the end.
    let set = crate::set(array, &crate::key!("length"), length);
    set.expect("a new array takes any length");
}

impl Copied for Value {
    fn copied(&self, _: &mut Copies) -> Value {
        self.clone()
    }
}

macro_rules! copied {
    ($($ty:ty),*) => {
        $(impl Copied for $ty {
            fn copied(&self, _: &mut Copies) -> Value {
                self.clone().into()
            }
        })*
    };
}

copied!(f64, bool, JsString);

macro_rules! optional {
    ($($ty:ty),*) => {
        $(impl Copied for $ty {
            fn copied(&self, _: &mut Copies) -> Value {
                self.clone().value()
            }
        })*
    };
}

optional!(
    OptionalNumber,
    OptionalBoolean,
    OptionalString,
    crate::tag::Tag
);

impl Copied for OptionalInteger {
    fn copied(&self, _: &mut Copies) -> Value {
        self.optional().value()
    }
}
