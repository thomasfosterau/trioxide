//! Arrays of instances or of Numbers, for those the compiler follows everywhere like instances.
//!
//! The compiler makes a struct for each kind of list, with its [`Elements`], and only uses what
//! is here: element access, `length`, a few methods and `for`-`of`. Nothing else can see such an
//! array, so a hole reads like `undefined`, which is what it stands for in all of these.

use std::{any::Any, cell::RefCell, collections::VecDeque, mem, rc::Rc};

use rustc_hash::FxHashMap;

use crate::{
    Completion, Value, error,
    heap::{self, Freed},
    instance::{Cyclic, Instance, Nullable},
    operations::{iterate, known_number},
    trace::Reference,
};

/// How many holes an assignment can make before they are no longer stored.
const MOST_HOLES: usize = 1 << 10;

/// The largest length of an array.
const MOST_ELEMENTS: u32 = u32::MAX;

/// A struct that the compiler makes for a kind of list.
pub trait List: Sized + 'static {
    /// What it is a list of.
    type Element: ListElement;

    /// Its elements.
    fn elements(&self) -> &Elements<Self::Element>;

    /// Called once `list` has another element, for the collector.
    #[inline]
    fn added(_list: &Instance<Self>, _is_newer: bool) {}

    /// Whether `value` was made after the list, for the collector.
    #[inline]
    fn is_newer(&self, _value: &Self::Element) -> bool {
        false
    }
}

/// What lists can hold. The default stands for `undefined` and holes.
pub trait ListElement: Clone + Default + 'static {
    /// Drops it later, for elements of which that could overflow the stack.
    fn free_later(self) {}
}

impl<T: 'static> ListElement for Nullable<T> {
    fn free_later(self) {
        if let Self::Object(instance) = self {
            heap::free_later(Freed::Instance(instance.0 as Rc<dyn Any>));
        }
    }
}

/// A Number or `undefined`, which is what reading a list of Numbers gives.
///
/// `undefined` is a NaN of its own, so that `ToNumber` is free. Any other NaN is the usual one.
#[derive(Debug, Clone, Copy)]
pub struct OptionalNumber(f64);

/// The bits of the NaN that stands for `undefined`.
const UNDEFINED: u64 = 0x7ff8_0000_756e_6465;

impl OptionalNumber {
    /// `undefined`.
    pub const UNDEFINED: Self = Self(f64::from_bits(UNDEFINED));

    /// One in a value that the compiler proved to be a Number or `undefined`.
    pub fn known(value: &Value) -> Self {
        match value {
            Value::Undefined => Self::UNDEFINED,
            value => known_number(value).into(),
        }
    }

    /// `ToNumber`.
    #[inline]
    pub fn number(self) -> f64 {
        self.0
    }

    /// Whether it is `undefined`.
    #[inline]
    pub fn is_undefined(self) -> bool {
        self.0.to_bits() == UNDEFINED
    }

    /// `IsStrictlyEqual`.
    #[inline]
    #[expect(clippy::float_cmp, reason = "this is `===`")]
    pub fn is(self, other: Self) -> bool {
        self.0 == other.0 || self.is_undefined() && other.is_undefined()
    }

    /// As any value.
    #[inline]
    pub fn value(self) -> Value {
        if self.is_undefined() {
            Value::Undefined
        } else {
            Value::Number(self.0)
        }
    }
}

impl From<f64> for OptionalNumber {
    #[inline]
    fn from(number: f64) -> Self {
        // One that is calculated from `undefined` can have the same bits.
        Self(if number.is_nan() { f64::NAN } else { number })
    }
}

impl Default for OptionalNumber {
    #[inline]
    fn default() -> Self {
        Self::UNDEFINED
    }
}

impl ListElement for OptionalNumber {}

/// What names an element: a Number, or `undefined`.
pub trait ListKey: Copy {
    /// The Number, or a NaN.
    fn number(self) -> f64;

    /// The bits that stand for a key that isn't an index.
    fn bits(self) -> u64;

    /// As any value.
    fn value(self) -> Value;
}

impl ListKey for f64 {
    #[inline]
    fn number(self) -> f64 {
        self
    }

    fn bits(self) -> u64 {
        // `-0` is the key "0".
        if self.is_nan() { f64::NAN } else { self + 0.0 }.to_bits()
    }

    fn value(self) -> Value {
        Value::Number(self)
    }
}

impl ListKey for OptionalNumber {
    #[inline]
    fn number(self) -> f64 {
        self.0
    }

    fn bits(self) -> u64 {
        if self.is_undefined() {
            UNDEFINED
        } else {
            self.0.bits()
        }
    }

    fn value(self) -> Value {
        self.value()
    }
}

/// The elements of a list.
pub struct Elements<T: ListElement>(pub(crate) RefCell<Contents<T>>);

pub(crate) struct Contents<T: ListElement> {
    /// The elements from 0.
    dense: VecDeque<T>,
    sparse: Option<Box<Sparse<T>>>,
}

/// What is not at the start of a list.
struct Sparse<T: ListElement> {
    /// The length of the array, which is at least that of `dense`.
    length: u32,
    /// The other elements, and properties whose names are numbers but not indexes, by the bits
    /// of the number.
    others: FxHashMap<u64, T>,
}

/// The index that a number is as a property key.
#[inline]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::float_cmp,
    reason = "only a number that is an index survives this unchanged"
)]
fn to_index(number: f64) -> Option<u32> {
    let index = number as u32;
    (f64::from(index) == number && index != u32::MAX).then_some(index)
}

fn index_key(index: u32) -> u64 {
    f64::from(index).bits()
}

impl<T: ListElement> Default for Contents<T> {
    fn default() -> Self {
        Self {
            dense: VecDeque::new(),
            sparse: None,
        }
    }
}

impl<T: ListElement> Contents<T> {
    #[inline]
    fn length(&self) -> u32 {
        match &self.sparse {
            None => self.dense_length(),
            Some(sparse) => sparse.length,
        }
    }

    #[inline]
    #[expect(clippy::cast_possible_truncation, reason = "arrays aren't longer")]
    fn dense_length(&self) -> u32 {
        self.dense.len() as u32
    }

    #[inline]
    fn get(&self, key: impl ListKey) -> T {
        if let Some(index) = to_index(key.number())
            && let Some(value) = self.dense.get(index as usize)
        {
            return value.clone();
        }
        let other = self.sparse.as_ref();
        other
            .and_then(|sparse| sparse.others.get(&key.bits()))
            .cloned()
            .unwrap_or_default()
    }

    /// Changes an element, and returns the one it had.
    #[inline]
    fn set(&mut self, key: impl ListKey, value: T) -> T {
        if let Some(index) = to_index(key.number()) {
            let index = index as usize;
            if let Some(element) = self.dense.get_mut(index) {
                return mem::replace(element, value);
            }
            if self.length() as usize == self.dense.len() && index - self.dense.len() <= MOST_HOLES
            {
                self.dense.resize_with(index, T::default);
                self.dense.push_back(value);
                let length = self.dense_length();
                if let Some(sparse) = &mut self.sparse {
                    sparse.length = length;
                }
                return T::default();
            }
        }
        self.set_other(key, value)
    }

    #[cold]
    fn set_other(&mut self, key: impl ListKey, value: T) -> T {
        let length = self.length();
        let sparse = self.sparse.get_or_insert_with(|| {
            Box::new(Sparse {
                length,
                others: FxHashMap::default(),
            })
        });
        if let Some(index) = to_index(key.number()) {
            sparse.length = length.max(index + 1);
        }
        let old = sparse.others.insert(key.bits(), value);
        old.unwrap_or_default()
    }

    fn pop(&mut self) -> T {
        let Some(sparse) = &mut self.sparse else {
            return self.dense.pop_back().unwrap_or_default();
        };
        let Some(last) = sparse.length.checked_sub(1) else {
            return T::default();
        };
        sparse.length = last;
        let value = if self.dense.len() > last as usize {
            self.dense.pop_back()
        } else {
            sparse.others.remove(&index_key(last))
        };
        value.unwrap_or_default()
    }

    fn shift(&mut self) -> T {
        let first = self.dense.pop_front();
        let Some(sparse) = &mut self.sparse else {
            return first.unwrap_or_default();
        };
        sparse.length = sparse.length.saturating_sub(1);
        let first = first.or_else(|| sparse.others.remove(&index_key(0)));
        let others = mem::take(&mut sparse.others).into_iter();
        let moved = others.map(|(key, value)| match to_index(f64::from_bits(key)) {
            Some(index) => (index_key(index - 1), value),
            None => (key, value),
        });
        sparse.others = moved.collect();
        first.unwrap_or_default()
    }

    /// Every value it refers to.
    pub(crate) fn values(&self) -> impl Iterator<Item = &T> {
        let others = self.sparse.iter().flat_map(|sparse| sparse.others.values());
        self.dense.iter().chain(others)
    }
}

impl<T: ListElement> Default for Elements<T> {
    fn default() -> Self {
        Self(RefCell::default())
    }
}

impl<T: ListElement> Elements<T> {
    /// The elements of an array literal.
    pub fn new(values: impl IntoIterator<Item = T>) -> Self {
        Self(RefCell::new(Contents {
            dense: values.into_iter().collect(),
            sparse: None,
        }))
    }
}

impl<T: ListElement> Drop for Elements<T> {
    #[inline]
    fn drop(&mut self) {
        // Long chains of lists would overflow the stack.
        if mem::needs_drop::<T>() && heap::is_stack_deep() {
            let contents = mem::take(self.0.get_mut());
            let others = contents
                .sparse
                .into_iter()
                .flat_map(|it| it.others.into_values());
            for value in contents.dense.into_iter().chain(others) {
                value.free_later();
            }
        }
    }
}

/// [`List::is_newer`] for a list that can be part of a cycle.
#[inline]
pub fn is_newer<L: Cyclic, T: Cyclic>(list: &L, value: &Nullable<T>) -> bool {
    matches!(value, Nullable::Object(value)
        if list.header().is_older_than_node(value.header()))
}

/// [`List::added`] for a list that can be part of a cycle.
#[inline]
pub fn added<L: Cyclic>(list: &Instance<L>, is_newer: bool) {
    if is_newer {
        heap::add_candidate(Reference::Instance(&list.0));
    }
}

/// What the module does with a list.
impl<L: List> Instance<L> {
    /// `list.length`.
    #[inline]
    pub fn length(&self) -> f64 {
        f64::from(self.elements().0.borrow().length())
    }

    /// `list[key]`.
    #[inline]
    pub fn at(&self, key: impl ListKey) -> L::Element {
        self.elements().0.borrow().get(key)
    }

    /// `list[key] = value`.
    #[inline]
    pub fn set_at(&self, key: impl ListKey, value: L::Element) {
        let is_newer = self.is_newer(&value);
        // Dropped once the list can be used again.
        let _old = self.elements().0.borrow_mut().set(key, value);
        L::added(self, is_newer);
    }

    /// `list.push(value)`.
    #[inline]
    pub fn push(&self, value: L::Element) -> Completion<f64> {
        let length = self.elements().0.borrow().length();
        if length == MOST_ELEMENTS {
            // It would be a property like any other, but the length can't follow.
            self.set_at(f64::from(length), value);
            return Err(error::range_error("Invalid array length"));
        }
        self.set_at(f64::from(length), value);
        Ok(f64::from(length) + 1.0)
    }

    /// `list.push(…values)`.
    pub fn push_all<const N: usize>(&self, values: [L::Element; N]) -> Completion<f64> {
        for value in values {
            self.push(value)?;
        }
        Ok(self.length())
    }

    /// `list.pop()`.
    #[inline]
    pub fn pop(&self) -> L::Element {
        self.elements().0.borrow_mut().pop()
    }

    /// `list.shift()`.
    #[inline]
    pub fn shift(&self) -> L::Element {
        self.elements().0.borrow_mut().shift()
    }

    /// Goes through the elements for a `for`-`of` loop.
    #[inline]
    pub fn iterate(self) -> ListIteration<L> {
        ListIteration {
            list: Some(self),
            next: 0,
        }
    }
}

/// What the module does with a list that can be `null` or `undefined`.
impl<L: List> Nullable<L> {
    /// `list[key]`.
    #[inline]
    pub fn at(&self, key: impl ListKey) -> Completion<L::Element> {
        match self {
            Self::Object(list) => Ok(list.at(key)),
            _ => Err(self.no_property(&key_of(key), false)),
        }
    }

    /// `list[key] = value`.
    #[inline]
    pub fn set_at(&self, key: impl ListKey, value: L::Element) -> Completion<()> {
        match self {
            Self::Object(list) => {
                list.set_at(key, value);
                Ok(())
            }
            _ => Err(self.no_property(&key_of(key), true)),
        }
    }

    /// Goes through the elements for a `for`-`of` loop over the expression `name`.
    #[inline]
    pub fn iterate(self, name: &str) -> Completion<ListIteration<L>> {
        match self {
            Self::Object(list) => Ok(list.iterate()),
            nullish => match iterate(&nullish.nullish(), name) {
                Err(error) => Err(error),
                Ok(_) => unreachable!("null and undefined aren't iterable"),
            },
        }
    }
}

fn key_of(key: impl ListKey) -> String {
    error::describe(&key.value())
}

/// A `for`-`of` loop over a list.
pub struct ListIteration<L> {
    /// Nothing once it is done.
    list: Option<Instance<L>>,
    next: u32,
}

impl<L: List> Iterator for ListIteration<L> {
    type Item = L::Element;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let list = self.list.as_ref()?;
        let elements = list.elements().0.borrow();
        if self.next >= elements.length() {
            drop(elements);
            self.list = None;
            return None;
        }
        let value = elements.get(f64::from(self.next));
        self.next += 1;
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::{Elements, List, OptionalNumber};
    use crate::{Instance, Nullable};

    struct Numbers(Elements<OptionalNumber>);

    impl List for Numbers {
        type Element = OptionalNumber;

        fn elements(&self) -> &Elements<OptionalNumber> {
            &self.0
        }
    }

    #[test]
    fn undefined_is_no_other_nan() {
        let list = Instance::new(Numbers(Elements::default()));
        let undefined = list.at(0.0);
        assert!(undefined.is_undefined());
        for number in [undefined.number(), undefined.number() + 1.0, f64::NAN] {
            assert!(!OptionalNumber::from(number).is_undefined());
        }
        list.set_at(f64::NAN, 1.0.into());
        assert!(list.at(undefined).is_undefined());
        list.set_at(undefined, 2.0.into());
        assert!(list.at(undefined).is(2.0.into()) && list.at(f64::NAN).is(1.0.into()));
    }

    struct Item(f64);

    struct Items(Elements<Nullable<Item>>);

    impl List for Items {
        type Element = Nullable<Item>;

        fn elements(&self) -> &Elements<Nullable<Item>> {
            &self.0
        }
    }

    fn item(value: f64) -> Nullable<Item> {
        Nullable::Object(Instance::new(Item(value)))
    }

    fn shown(list: &Instance<Items>) -> Vec<Option<f64>> {
        let value = |it: Nullable<Item>| it.is_object().then(|| it.known().0.0);
        list.clone().iterate().map(value).collect()
    }

    #[test]
    fn elements_far_past_the_end_are_kept_apart() {
        let list = Instance::new(Items(Elements::new([item(1.0)])));
        list.set_at(3.0, item(2.0));
        assert_eq!(shown(&list), [Some(1.0), None, None, Some(2.0)]);
        list.set_at(1e9, item(3.0));
        assert_eq!(list.length().to_bits(), (1e9f64 + 1.0).to_bits());
        assert!(list.push(item(4.0)).is_ok());
        assert!(list.shift().is_object());
        assert!(list.at(1e9).is_object() && list.at(1e9 - 1.0).is_object());
        assert!(list.pop().is_object() && list.pop().is_object());
        assert_eq!(list.length().to_bits(), (1e9f64 - 1.0).to_bits());
        assert!(!list.pop().is_object());
    }

    #[test]
    fn keys_that_are_no_indexes_are_properties() {
        let list = Instance::new(Items(Elements::default()));
        for key in [-1.0, 0.5, f64::NAN, 4_294_967_295.0] {
            assert!(!list.at(key).is_object());
            list.set_at(key, item(key));
            assert!(list.at(key).is_object());
        }
        assert_eq!(list.length().to_bits(), 0f64.to_bits());
        list.set_at(-0.0, item(1.0));
        assert!(list.push(item(2.0)).is_ok());
        assert_eq!(shown(&list), [Some(1.0), Some(2.0)]);
        assert!(list.shift().is_object());
        assert!(list.at(-1.0).is_object());
        assert_eq!(shown(&list), [Some(2.0)]);
    }
}
