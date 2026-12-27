//! Array exotic objects (ECMA-262 §10.4.2).

use std::cell::{Cell, RefCell};

use crate::{
    Completion, JsString, Object, PropertyKey, Value,
    builtins::Slots,
    error,
    list::ListBehind,
    operations::number_to_string,
    realm::intrinsics,
    trace::{Trace, Tracer},
};

/// An array's internal state.
#[derive(Debug)]
pub(crate) struct Array {
    pub(crate) elements: RefCell<Elements>,
    /// `length`'s `[[Writable]]`.
    pub(crate) length_writable: Cell<bool>,
}

/// Where an array's elements are.
#[derive(Debug)]
pub(crate) enum Elements {
    /// Here, all with the attributes assignment gives; `None` is a hole.
    Dense(Vec<Option<Value>>),
    /// Here, all as `Object.freeze` leaves them. The array isn't extensible.
    Frozen(Box<[Option<Value>]>),
    /// Among the object's properties. The length.
    Sparse(u32),
    /// In a list that code knows the type of. The array isn't frozen, and all elements have the
    /// attributes assignment gives.
    Faced(ListBehind),
}

impl Elements {
    /// Those that are here, to read them.
    #[inline]
    pub(crate) fn here(&self) -> Option<&[Option<Value>]> {
        match self {
            Self::Dense(elements) => Some(elements),
            Self::Frozen(elements) => Some(elements),
            Self::Sparse(_) | Self::Faced(_) => None,
        }
    }
}

impl Trace for Array {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        tracer.cell(&self.elements);
    }
}

impl Default for Elements {
    fn default() -> Self {
        Self::Dense(Vec::new())
    }
}

impl Trace for Elements {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        if let Self::Faced(list) = self {
            list.trace(tracer);
        }
        for value in self.here().into_iter().flatten().flatten() {
            value.trace(tracer);
        }
    }
}

/// Arrays longer than this start sparse, and don't get more than a few holes at once.
const MAX_HOLES: usize = 1 << 25;
/// How far past the end an element can be written before the array becomes sparse.
const MAX_GAP: usize = 1024;

impl Array {
    pub(crate) fn length(&self) -> u32 {
        // SAFETY: reading the length doesn't change the elements.
        match unsafe { self.elements.try_borrow_unguarded() } {
            Ok(Elements::Dense(elements)) => u32::try_from(elements.len()).unwrap_or(u32::MAX),
            Ok(Elements::Frozen(elements)) => u32::try_from(elements.len()).unwrap_or(u32::MAX),
            Ok(Elements::Sparse(length)) => *length,
            Ok(Elements::Faced(list)) => list.length(),
            Err(_) => unreachable!("nothing reads an array while it changes"),
        }
    }

    /// The element at `index`, if it is here.
    #[inline]
    pub(crate) fn get(&self, index: u32) -> Option<Value> {
        let elements = self.elements.borrow();
        match elements.here() {
            Some(elements) => elements.get(index as usize)?.clone(),
            None => match &*elements {
                Elements::Faced(list) => list.get(index),
                _ => None,
            },
        }
    }

    /// The list that it stands for, if it does.
    pub(crate) fn list(&self) -> Option<&ListBehind> {
        // SAFETY: an array stands for the same list as long as it lives.
        match unsafe { self.elements.try_borrow_unguarded() } {
            Ok(Elements::Faced(list)) => Some(list),
            _ => None,
        }
    }

    /// Whether it has no such element, and its elements are here if it has any.
    pub(crate) fn is_without(&self, index: u32) -> bool {
        let elements = self.elements.borrow();
        let elements = elements.here();
        elements.is_some_and(|it| !matches!(it.get(index as usize), Some(Some(_))))
    }

    /// The same, where it is stored. Nothing may change the array while the reference is used, as
    /// anything that runs or frees can.
    #[inline]
    pub(crate) fn peek(&self, index: u32) -> Option<&Value> {
        // SAFETY: callers keep to the above.
        match unsafe { self.elements.try_borrow_unguarded() } {
            Ok(elements) => elements.here()?.get(index as usize)?.as_ref(),
            Err(_) => None,
        }
    }

    /// Removes the last element, if it is here.
    pub(crate) fn pop(&self) -> Option<Value> {
        match &mut *self.elements.borrow_mut() {
            Elements::Dense(elements)
                if self.length_writable.get() && matches!(elements.last(), Some(Some(_))) =>
            {
                elements.pop().flatten()
            }
            _ => None,
        }
    }

    /// Overwrites an existing element, or gives the new one back if there is none.
    #[inline]
    pub(crate) fn replace(&self, index: u32, value: Value) -> Result<(), Value> {
        let mut all = self.elements.borrow_mut();
        if let Elements::Dense(elements) = &mut *all
            && let Some(Some(element)) = elements.get_mut(index as usize)
        {
            let old = std::mem::replace(element, value);
            // Freeing the old value can run into this array again.
            drop(all);
            drop(old);
            return Ok(());
        }
        Err(value)
    }

    /// Whether its elements are here and there is none at `index`.
    pub(crate) fn lacks(&self, index: u32) -> bool {
        let elements = self.elements.borrow();
        let elements = elements.here();
        elements.is_some_and(|it| !matches!(it.get(index as usize), Some(Some(_))))
    }

    /// Stores an element, or gives it back if it can't be kept here.
    pub(crate) fn store(&self, index: u32, value: Value) -> Result<(), Value> {
        let Elements::Dense(elements) = &mut *self.elements.borrow_mut() else {
            return Err(value);
        };
        let index = index as usize;
        if index == elements.len() {
            elements.push(Some(value));
        } else if index < elements.len() {
            elements[index] = Some(value);
        } else if index - elements.len() <= MAX_GAP
            || index <= MAX_HOLES && index - elements.len() <= elements.len()
        {
            elements.resize(index, None);
            elements.push(Some(value));
        } else {
            return Err(value);
        }
        Ok(())
    }

    /// Removes an element that is here, or returns false if that takes more.
    pub(crate) fn remove(&self, index: u32) -> bool {
        match &mut *self.elements.borrow_mut() {
            Elements::Dense(elements) => {
                if let Some(element) = elements.get_mut(index as usize) {
                    *element = None;
                }
                true
            }
            Elements::Faced(list) => {
                list.remove(index);
                true
            }
            Elements::Frozen(_) | Elements::Sparse(_) => false,
        }
    }

    /// Whether its elements are here and frozen.
    pub(crate) fn is_frozen(&self) -> bool {
        matches!(&*self.elements.borrow(), Elements::Frozen(_))
    }

    /// Freezes the elements that are here, and the length.
    pub(crate) fn freeze(&self) {
        let elements = &mut *self.elements.borrow_mut();
        if let Elements::Dense(dense) = elements {
            *elements = Elements::Frozen(std::mem::take(dense).into());
        }
        self.length_writable.set(false);
    }

    /// Makes a sparse array long enough for an element at `index`.
    pub(crate) fn grow_to(&self, index: u32) {
        if let Elements::Sparse(length) = &mut *self.elements.borrow_mut() {
            *length = (*length).max(index + 1);
        }
    }

    /// Sets the length, if the elements stay here.
    pub(crate) fn set_dense_length(&self, length: u32) -> bool {
        if let Some(list) = self.list() {
            list.set_length(length);
            return true;
        }
        let Elements::Dense(elements) = &mut *self.elements.borrow_mut() else {
            return false;
        };
        let length = length as usize;
        if length > elements.len() && length > MAX_HOLES {
            return false;
        }
        elements.resize(length, None);
        true
    }

    /// The Strings of the indices of its elements, unless they are elsewhere.
    pub(crate) fn index_names<T>(&self, of: impl Fn(JsString) -> T) -> Vec<T> {
        let elements = self.elements.borrow();
        let Some(elements) = elements.here() else {
            let indexes = self
                .listed()
                .map(|index| of(number_to_string(index.into())));
            return indexes.collect();
        };
        let mut names = Vec::with_capacity(elements.len());
        for (index, element) in (0_u32..).zip(elements) {
            if element.is_some() {
                names.push(of(number_to_string(index.into())));
            }
        }
        names
    }

    /// How many elements are here.
    pub(crate) fn count_indices(&self) -> u32 {
        if self.list().is_some() {
            return u32::try_from(self.listed().count()).unwrap_or(u32::MAX);
        }
        let elements = self.elements.borrow();
        let elements = elements.here().into_iter().flatten();
        u32::try_from(elements.filter(|it| it.is_some()).count()).unwrap_or(u32::MAX)
    }

    /// The keys of the elements that are here.
    pub(crate) fn indices(&self) -> Vec<PropertyKey> {
        let elements = self.elements.borrow();
        (0..)
            .zip(elements.here().unwrap_or_default())
            .filter(|(_, element)| element.is_some())
            .map(|(index, _)| PropertyKey::Index(index))
            .chain(self.listed().map(PropertyKey::Index))
            .collect()
    }

    /// The indexes of the elements of the list that it stands for.
    fn listed(&self) -> impl Iterator<Item = u32> {
        let list = self.list().into_iter();
        list.flat_map(|list| (0..list.length()).filter(|index| list.has(*index)))
    }
}

fn with_elements(elements: Vec<Option<Value>>, prototype: Object) -> Object {
    Object::with_slots(
        Some(prototype),
        Slots::Array(Array {
            elements: RefCell::new(Elements::Dense(elements)),
            length_writable: Cell::new(true),
        }),
    )
}

/// An array that stands for a list.
pub(crate) fn array_before(list: ListBehind) -> Object {
    Object::with_slots(
        Some(intrinsics().array_prototype.clone()),
        Slots::Array(Array {
            elements: RefCell::new(Elements::Faced(list)),
            length_writable: Cell::new(true),
        }),
    )
}

/// `ArrayCreate`.
pub(crate) fn array_create(length: f64, prototype: Option<Object>) -> Completion<Object> {
    if length > f64::from(u32::MAX) {
        return Err(error::range_error("Invalid array length"));
    }
    let holes = crate::number_to_index(length);
    let is_dense = holes <= MAX_HOLES;
    let array = with_elements(
        if is_dense {
            vec![None; holes]
        } else {
            Vec::new()
        },
        prototype.unwrap_or_else(|| intrinsics().array_prototype.clone()),
    );
    if !is_dense {
        crate::set(&array, &crate::key!("length"), length.into())?;
    }
    Ok(array)
}

/// `CreateArrayFromList`.
pub fn create_array_from_list(elements: impl IntoIterator<Item = Value>) -> Object {
    with_elements(
        elements.into_iter().map(Some).collect(),
        intrinsics().array_prototype.clone(),
    )
}

/// An array literal's array; `None` for an elision.
pub fn create_array_from_literal(elements: Vec<Option<Value>>) -> Object {
    with_elements(elements, intrinsics().array_prototype.clone())
}

/// `%Array.prototype%`, an array itself.
pub(crate) fn array_prototype(object_prototype: Object) -> Object {
    with_elements(Vec::new(), object_prototype)
}
