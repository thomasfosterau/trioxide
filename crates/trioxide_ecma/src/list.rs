//! Arrays of instances or of other values, for those the compiler follows everywhere like instances.
//!
//! The compiler makes a struct for each kind of list, with its [`Elements`], and only uses what
//! is here: element access, `length`, `in`, some methods and `for`-`of`. Nothing else can see
//! such an array. A hole is stored as `undefined`, and noted apart from the elements.

mod bigint;
mod callbacks;
mod changes;
mod copies;
mod dense;
mod faced;
mod held;
mod integer;
mod lent;
mod local;
mod view;

use std::{any::Any, mem, ops::Range, rc::Rc};

use rustc_hash::FxHashMap;

use self::dense::Dense;
pub(crate) use self::faced::ListBehind;
pub use self::{
    bigint::OptionalBigInt,
    changes::ListPart,
    faced::{FacedList, list_behind, list_face},
    held::{ListView, Viewed, limit_below, limit_up_to},
    integer::{OptionalInteger, is_at_least, is_at_most, is_greater, is_less},
    local::Local,
    view::Elements,
};

use crate::{
    Completion, Throw, Value,
    builtins::array::{Present, concat_elements},
    error,
    heap::{self, Freed},
    instance::{Cyclic, Instance, Nullable},
    operations::{
        check_length, get_v, has_property, is_strictly_equal, iterate, known_integer,
        number_to_string, string_to_number, to_string,
    },
    string::{JsString, StringBuilder},
    trace::Reference,
};

/// How many holes an assignment can make before they are no longer stored.
const MOST_HOLES: usize = 1 << 10;

/// How many holes `new Array(length)` can make before they are not stored.
const MOST_INITIAL_HOLES: u32 = 1 << 25;

/// The largest length of an array.
const MOST_ELEMENTS: u32 = u32::MAX;

/// A struct that the compiler makes for a kind of list.
pub trait List: Sized + 'static {
    /// What it is a list of.
    type Element: ListElement;

    /// One with these elements.
    fn holding(elements: Elements<Self::Element>) -> Self;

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

/// What `join` puts between elements.
pub trait Separator {
    /// How long it is.
    fn length(&self) -> usize;

    /// Appends it.
    fn add_to(&self, text: &mut StringBuilder);
}

impl Separator for str {
    fn length(&self) -> usize {
        self.len()
    }

    fn add_to(&self, text: &mut StringBuilder) {
        text.push_str(self);
    }
}

impl Separator for JsString {
    fn length(&self) -> usize {
        self.len()
    }

    fn add_to(&self, text: &mut StringBuilder) {
        text.push(self);
    }
}

/// What lists can hold. The default stands for `undefined` and holes.
pub trait ListElement: Clone + Default + 'static {
    /// The default, where a reference to it is needed.
    const MISSING: &'static Self;

    /// Drops it later, for elements of which that could overflow the stack.
    fn free_later(self) {}

    /// `IsStrictlyEqual`.
    fn is_same(&self, other: &Self) -> bool;

    /// `ToString`, for lists that nothing else than `join` and `sort` without a function needs
    /// it for.
    fn text(&self) -> Completion<JsString> {
        unreachable!("lists of instances have neither")
    }

    /// Whether `join` leaves it out.
    fn is_nullish(&self) -> bool {
        false
    }

    /// What `concat` adds instead of the value itself, if it is an array.
    fn spread(&self, _: usize) -> Completion<Option<Present<Self>>> {
        Ok(None)
    }

    /// Whether it is the Number NaN.
    fn is_nan(&self) -> bool {
        false
    }
}

impl<T: 'static> ListElement for Nullable<T> {
    const MISSING: &'static Self = &Self::UNDEFINED;

    fn free_later(self) {
        if let Some(instance) = self.into_object() {
            heap::free_later(Freed::Instance(instance.into_rc() as Rc<dyn Any>));
        }
    }

    fn is_same(&self, other: &Self) -> bool {
        self == other
    }
}

impl ListElement for Value {
    const MISSING: &'static Self = &Self::Undefined;

    fn is_same(&self, other: &Self) -> bool {
        is_strictly_equal(self, other)
    }

    fn is_nan(&self) -> bool {
        matches!(self, Self::Number(number) if number.get().is_nan())
    }

    fn text(&self) -> Completion<JsString> {
        to_string(self)
    }

    fn is_nullish(&self) -> bool {
        self.is_nullish()
    }

    fn spread(&self, before: usize) -> Completion<Option<Present<Self>>> {
        concat_elements(self, before)
    }
}

/// A Number or `undefined`, which is what reading a list of Numbers gives.
///
/// `undefined` is a NaN of its own, so that `ToNumber` is free. Any other NaN is the usual one.
#[derive(Debug, Clone, Copy)]
pub struct OptionalNumber(f64);

/// The bits of the NaN that stands for `undefined`.
const UNDEFINED: u64 = 0x7ff8_0000_756e_6465;

/// The error for a value that isn't of the type which the program declares it to be.
#[cold]
#[inline(never)]
pub(crate) fn wrong_type(value: &Value, ty: &str) -> Throw {
    let found = match value {
        Value::Object(_) => "an object".to_owned(),
        value => error::describe(value),
    };
    found_instead(&found, ty)
}

/// The same for a value with this description.
pub(crate) fn found_instead(found: &str, ty: &str) -> Throw {
    error::type_error(&format!(
        "Found {found}, where the program's types say a {ty}"
    ))
}

impl OptionalNumber {
    /// `undefined`.
    pub const UNDEFINED: Self = Self(f64::from_bits(UNDEFINED));

    /// One in a value that the program declares to be a Number or `undefined`.
    #[inline]
    pub fn declared(value: &Value) -> Completion<Self> {
        match value {
            Value::Undefined => Ok(Self::UNDEFINED),
            Value::Number(number) => Ok(number.get().into()),
            value => Err(wrong_type(value, "number")),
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

    /// `ToBoolean`.
    #[inline]
    pub fn is_true(self) -> bool {
        self.0 != 0.0 && !self.0.is_nan()
    }

    /// As any value.
    #[inline]
    pub fn value(self) -> Value {
        if self.is_undefined() {
            Value::Undefined
        } else {
            Value::number(self.0)
        }
    }
}

/// `IsStrictlyEqual`.
impl PartialEq for OptionalNumber {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 || self.is_undefined() && other.is_undefined()
    }
}

/// `IsStrictlyEqual`: a Number isn't `undefined`, and the NaN that stands for that equals none.
impl PartialEq<f64> for OptionalNumber {
    #[inline]
    fn eq(&self, other: &f64) -> bool {
        self.0 == *other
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

impl ListElement for OptionalNumber {
    const MISSING: &'static Self = &Self::UNDEFINED;

    fn is_same(&self, other: &Self) -> bool {
        self == other
    }

    fn is_nan(&self) -> bool {
        self.0.is_nan() && !self.is_undefined()
    }

    fn text(&self) -> Completion<JsString> {
        Ok(number_to_string(self.0))
    }

    fn is_nullish(&self) -> bool {
        self.is_undefined()
    }
}

/// A Boolean or `undefined`, which is what reading a list of Booleans gives.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OptionalBoolean {
    /// `undefined`.
    #[default]
    Undefined,
    /// `false`.
    False,
    /// `true`.
    True,
}

impl OptionalBoolean {
    /// `ToBoolean`.
    #[inline]
    pub fn is_true(self) -> bool {
        self == Self::True
    }

    /// Whether it is `undefined`.
    #[inline]
    pub fn is_undefined(self) -> bool {
        self == Self::Undefined
    }

    /// As any value.
    #[inline]
    pub fn value(self) -> Value {
        match self {
            Self::Undefined => Value::Undefined,
            Self::False => Value::boolean(false),
            Self::True => Value::boolean(true),
        }
    }

    /// One in a value that the program declares to be a Boolean or `undefined`.
    #[inline]
    pub fn declared(value: &Value) -> Completion<Self> {
        match value {
            Value::Undefined => Ok(Self::Undefined),
            Value::Boolean(value) => Ok(value.get().into()),
            value => Err(wrong_type(value, "boolean")),
        }
    }
}

/// `IsStrictlyEqual`.
impl PartialEq<bool> for OptionalBoolean {
    #[inline]
    fn eq(&self, other: &bool) -> bool {
        *self == Self::from(*other)
    }
}

impl From<bool> for OptionalBoolean {
    #[inline]
    fn from(value: bool) -> Self {
        if value { Self::True } else { Self::False }
    }
}

impl ListElement for OptionalBoolean {
    const MISSING: &'static Self = &Self::Undefined;

    fn is_same(&self, other: &Self) -> bool {
        self == other
    }

    fn text(&self) -> Completion<JsString> {
        to_string(&self.value())
    }

    fn is_nullish(&self) -> bool {
        *self == Self::Undefined
    }
}

/// A String or `undefined`, which is what reading a list of Strings gives.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct OptionalString(Option<JsString>);

impl OptionalString {
    /// `undefined`.
    pub const UNDEFINED: Self = Self(None);

    /// A reference to a String as one to what may be `undefined`.
    #[inline]
    #[must_use]
    pub const fn of_text(text: &JsString) -> &Self {
        // SAFETY: a string is a pointer that isn't null, so an `Option` of one is the same.
        unsafe { &*std::ptr::from_ref(text).cast() }
    }

    /// As a value, without counting another reference to the String.
    #[inline]
    pub fn lent(&self) -> crate::LentText<'_> {
        match &self.0 {
            Some(text) => crate::lent(text),
            None => crate::LentText::UNDEFINED,
        }
    }

    /// The String that the compiler knows this is.
    #[inline]
    pub fn known_string(self) -> JsString {
        self.0.unwrap_or_else(|| crate::operations::disproved())
    }

    /// A reference to that.
    #[inline]
    pub fn known_text(&self) -> &JsString {
        self.0
            .as_ref()
            .unwrap_or_else(|| crate::operations::disproved())
    }

    /// A reference to that, to change it.
    #[inline]
    pub(crate) fn known_text_mut(&mut self) -> &mut JsString {
        self.0
            .as_mut()
            .unwrap_or_else(|| crate::operations::disproved())
    }

    /// `ToNumber`.
    #[inline]
    pub fn number(&self) -> f64 {
        self.0.as_ref().map_or(f64::NAN, string_to_number)
    }

    /// `ToString`.
    #[inline]
    pub fn or_undefined(&self) -> JsString {
        self.0.clone().unwrap_or_else(|| crate::text!("undefined"))
    }

    /// The String, for reading its property `key` or calling that method. Throws as `GetV` does.
    #[inline]
    pub fn reading(&self, key: &str) -> Completion<&JsString> {
        self.0.as_ref().ok_or_else(|| no_property(key))
    }

    /// The code unit that `this[index]` is made of. Throws as [`Self::reading`] does.
    #[inline]
    pub fn reading_unit(&self, index: impl ListKey) -> Completion<Option<u16>> {
        Ok(self.reading_at(index)?.unit(index))
    }

    /// `this[index]`. Throws as [`Self::reading`] does.
    #[inline]
    pub fn reading_element(&self, index: impl ListKey) -> Completion<Self> {
        Ok(self.reading_at(index)?.element(index))
    }

    #[inline]
    fn reading_at(&self, index: impl ListKey) -> Completion<&JsString> {
        let text = self.0.as_ref();
        text.ok_or_else(|| no_property(&key_of(index)))
    }

    pub(crate) fn text(&self) -> Option<&JsString> {
        self.0.as_ref()
    }

    /// Whether it is `undefined`.
    #[inline]
    pub fn is_undefined(&self) -> bool {
        self.0.is_none()
    }

    /// `ToBoolean`.
    #[inline]
    pub fn is_true(&self) -> bool {
        self.0.as_ref().is_some_and(|text| !text.is_empty())
    }

    /// `this === text`, for a literal of only ASCII characters.
    #[inline]
    pub fn is(&self, text: &'static str) -> bool {
        self.0.as_ref().is_some_and(|own| own.is(text))
    }

    /// How it compares with a literal of only ASCII characters: `undefined` with none.
    #[inline]
    pub fn order(&self, text: &'static str) -> Option<std::cmp::Ordering> {
        self.0.as_ref()?.order(text)
    }

    /// As any value.
    #[inline]
    pub fn value(self) -> Value {
        self.0.map_or(Value::Undefined, Value::String)
    }

    /// One in a value that the program declares to be a String or `undefined`.
    #[inline]
    pub fn declared(value: Value) -> Completion<Self> {
        match value {
            Value::Undefined => Ok(Self(None)),
            Value::String(text) => Ok(Self(Some(text))),
            value => Err(wrong_type(&value, "string")),
        }
    }

    /// Its `length`.
    #[inline]
    pub fn length(&self) -> Completion<u32> {
        match &self.0 {
            Some(text) => Ok(text.length()),
            None => get_v(&Value::Undefined, &"length".into()).map(|_| 0),
        }
    }
}

#[cold]
fn no_property(key: &str) -> Throw {
    get_v(&Value::Undefined, &key.into()).expect_err("undefined has no properties")
}

/// `IsStrictlyEqual`.
impl PartialEq<JsString> for OptionalString {
    #[inline]
    fn eq(&self, other: &JsString) -> bool {
        self.0.as_ref() == Some(other)
    }
}

impl From<JsString> for OptionalString {
    #[inline]
    fn from(text: JsString) -> Self {
        Self(Some(text))
    }
}

impl ListElement for OptionalString {
    const MISSING: &'static Self = &Self::UNDEFINED;

    fn is_same(&self, other: &Self) -> bool {
        self == other
    }

    fn text(&self) -> Completion<JsString> {
        self.0
            .clone()
            .map_or_else(|| to_string(&Value::Undefined), Ok)
    }

    fn is_nullish(&self) -> bool {
        self.0.is_none()
    }
}

/// What names an element: a Number, or `undefined`.
pub trait ListKey: Copy {
    /// The Number, or a NaN.
    fn number(self) -> f64;

    /// The bits that stand for a key that isn't an index.
    fn bits(self) -> u64;

    /// As any value.
    fn value(self) -> Value;

    /// The index that this is as a property key.
    #[inline]
    fn index(self) -> Option<u32> {
        to_index(self.number())
    }

    /// That index, or perhaps a larger integer if there is none.
    #[inline]
    #[expect(
        clippy::cast_precision_loss,
        clippy::float_cmp,
        reason = "only a number that is an integer survives this unchanged"
    )]
    fn place(self) -> Option<usize> {
        let index = known_integer(self.number());
        if index as f64 == self.number() {
            usize::try_from(index.cast_unsigned()).ok()
        } else {
            None
        }
    }

    /// The Number, unless it is `undefined`.
    fn defined(self) -> Option<f64> {
        let number = self.number();
        (!matches!(self.value(), Value::Undefined)).then_some(number)
    }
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
        Value::number(self)
    }
}

impl ListKey for OptionalInteger {
    #[inline]
    fn number(self) -> f64 {
        self.number()
    }

    fn bits(self) -> u64 {
        self.optional().bits()
    }

    fn value(self) -> Value {
        self.optional().value()
    }

    #[inline]
    fn index(self) -> Option<u32> {
        u32::try_from(self.0).ok()
    }

    #[inline]
    fn place(self) -> Option<usize> {
        i64::from(self.0).place()
    }
}

impl ListKey for i64 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "the compiler only uses exact ones"
    )]
    fn number(self) -> f64 {
        self as f64
    }

    fn bits(self) -> u64 {
        self.number().to_bits()
    }

    fn value(self) -> Value {
        Value::number(self.number())
    }

    #[inline]
    fn index(self) -> Option<u32> {
        u32::try_from(self).ok().filter(|index| *index != u32::MAX)
    }

    #[inline]
    fn place(self) -> Option<usize> {
        // Negative ones become larger than any index.
        usize::try_from(self.cast_unsigned()).ok()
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

/// What a list holds.
pub(crate) struct Contents<T: ListElement> {
    /// The elements from 0.
    dense: Dense<T>,
    sparse: Option<Box<Sparse<T>>>,
}

/// What is not at the start of a list.
struct Sparse<T: ListElement> {
    /// The length of the array, which is at least that of `dense`.
    length: u32,
    /// The other elements, and properties whose names are numbers but not indexes, by the bits
    /// of the number.
    others: FxHashMap<u64, T>,
    /// A bit for each element of `dense` that is a hole, up to the last one.
    holes: Vec<u64>,
}

impl<T: ListElement> Sparse<T> {
    fn is_hole(&self, index: usize) -> bool {
        let bits = self.holes.get(index / 64);
        bits.is_some_and(|bits| bits & (1 << (index % 64)) != 0)
    }

    fn add_holes(&mut self, holes: Range<usize>) {
        if self.holes.len() * 64 < holes.end {
            self.holes.resize(holes.end.div_ceil(64), 0);
        }
        for index in holes {
            self.holes[index / 64] |= 1 << (index % 64);
        }
    }

    fn fill_hole(&mut self, index: usize) {
        if let Some(bits) = self.holes.get_mut(index / 64) {
            *bits &= !(1 << (index % 64));
            self.trim();
        }
    }

    fn trim(&mut self) {
        while self.holes.last() == Some(&0) {
            self.holes.pop();
        }
    }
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
    let index = known_integer(number) as u32;
    (f64::from(index) == number && index != u32::MAX).then_some(index)
}

fn index_key(index: u32) -> u64 {
    f64::from(index).bits()
}

impl<T: ListElement> Default for Contents<T> {
    fn default() -> Self {
        Self {
            dense: Dense::new(),
            sparse: None,
        }
    }
}

impl<T: ListElement> Contents<T> {
    /// `ArrayCreate`: only holes.
    /// Without elements, but with room for some.
    fn with_capacity(count: usize) -> Self {
        Self {
            dense: Dense::with_capacity(count),
            sparse: None,
        }
    }

    fn with_length(length: u32) -> Self {
        let mut contents = Self::default();
        let sparse = contents.sparse_part();
        sparse.length = length;
        if length <= MOST_INITIAL_HOLES {
            sparse.add_holes(0..length as usize);
            contents.dense.lengthen(length as usize);
        }
        contents.tidy();
        contents
    }

    /// Where the elements are, and how many, or 0 if some are holes or kept elsewhere.
    #[inline]
    fn stored(&mut self) -> (*mut T, usize) {
        let count = if self.sparse.is_none() {
            self.dense.len()
        } else {
            0
        };
        (self.dense.first(), count)
    }

    fn sparse_part(&mut self) -> &mut Sparse<T> {
        let length = self.length();
        self.sparse.get_or_insert_with(|| {
            Box::new(Sparse {
                length,
                others: FxHashMap::default(),
                holes: Vec::new(),
            })
        })
    }

    /// Drops the part that isn't needed for a list without holes.
    fn tidy(&mut self) {
        let length = self.dense_length();
        if self.sparse.as_ref().is_some_and(|sparse| {
            sparse.holes.is_empty() && sparse.others.is_empty() && sparse.length == length
        }) {
            self.sparse = None;
        }
    }

    /// `HasProperty`, for a key that is a number.
    fn has(&self, key: impl ListKey) -> bool {
        let index = key.index().map(|index| index as usize);
        match (index, &self.sparse) {
            (Some(index), None) => index < self.dense.len(),
            (Some(index), Some(sparse)) if index < self.dense.len() => !sparse.is_hole(index),
            (_, Some(sparse)) => sparse.others.contains_key(&key.bits()),
            (None, None) => false,
        }
    }

    /// The elements that aren't holes, with their indexes in order.
    fn present(&self) -> impl Iterator<Item = (u32, &T)> {
        let sparse = self.sparse.as_ref();
        let dense = (0..).zip(self.dense.iter());
        let dense = dense
            .filter(move |(index, _)| sparse.is_none_or(|sparse| !sparse.is_hole(*index as usize)));
        let others = sparse.into_iter().flat_map(|sparse| &sparse.others);
        let others =
            others.filter_map(|(key, value)| Some((to_index(f64::from_bits(*key))?, value)));
        let mut others: Vec<_> = others.collect();
        others.sort_unstable_by_key(|(index, _)| *index);
        dense.chain(others)
    }

    /// The index of the first element that is strictly equal to `wanted`.
    fn position(&self, wanted: &T) -> Option<u32> {
        if self.sparse.is_none() {
            let mut all = (0..).zip(self.dense.iter());
            return all.find_map(|(index, value)| value.is_same(wanted).then_some(index));
        }
        let mut present = self.present();
        present.find_map(|(index, value)| value.is_same(wanted).then_some(index))
    }

    fn slice(&self, range: Range<u32>) -> Self {
        if self.sparse.is_none() {
            let range = range.start as usize..range.end as usize;
            return Self {
                dense: self.dense[range].to_vec().into(),
                sparse: None,
            };
        }
        let mut slice = Self::with_length(range.end - range.start);
        for (index, value) in self.present() {
            if range.contains(&index) {
                slice.set(f64::from(index - range.start), value.clone());
            }
        }
        slice
    }

    /// What `map` gives for each element, in the same places.
    pub(crate) fn map_all(&self, mut map: impl FnMut(&T) -> T) -> Self {
        Self {
            dense: self.dense.iter().map(&mut map).collect(),
            sparse: self.sparse.as_ref().map(|sparse| {
                let others = sparse.others.iter();
                Box::new(Sparse {
                    length: sparse.length,
                    others: others.map(|(key, value)| (*key, map(value))).collect(),
                    holes: sparse.holes.clone(),
                })
            }),
        }
    }

    fn reverse(&mut self) {
        let Some(sparse) = &self.sparse else {
            self.dense.reverse();
            return;
        };
        let length = sparse.length;
        let mut reversed = Self::with_length(length);
        for (index, value) in self.present() {
            reversed.set(f64::from(length - 1 - index), value.clone());
        }
        reversed.take_names(self);
        *self = reversed;
    }

    /// Takes the properties whose names are numbers but not indexes from another list.
    fn take_names(&mut self, from: &mut Self) {
        let sparse = from.sparse.take();
        let others = sparse.into_iter().flat_map(|sparse| sparse.others);
        let others = others.filter(|(key, _)| to_index(f64::from_bits(*key)).is_none());
        self.sparse_part().others.extend(others);
        self.tidy();
    }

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
        self.read(key, T::clone)
    }

    #[inline]
    fn read<R>(&self, key: impl ListKey, read: impl FnOnce(&T) -> R) -> R {
        if let Some(index) = key.index()
            && let Some(value) = self.dense.at(index)
        {
            return read(value);
        }
        read(self.other(key))
    }

    /// An element or property that isn't in `dense`.
    #[cold]
    fn other(&self, key: impl ListKey) -> &T {
        let other = self.sparse.as_ref();
        let other = other.and_then(|sparse| sparse.others.get(&key.bits()));
        other.unwrap_or(T::MISSING)
    }

    /// Changes an element, and returns the one it had.
    #[inline]
    fn set(&mut self, key: impl ListKey, value: T) -> T {
        if let Some(index) = key.index() {
            if let Some(element) = self.dense.at_mut(index) {
                let old = mem::replace(element, value);
                let index = index as usize;
                if let Some(sparse) = &mut self.sparse {
                    sparse.fill_hole(index);
                    self.tidy();
                }
                return old;
            }
            let index = index as usize;
            if self.length() as usize == self.dense.len() && index - self.dense.len() <= MOST_HOLES
            {
                let end = self.dense.len();
                if index > end {
                    self.dense.lengthen(index);
                    self.sparse_part().add_holes(end..index);
                }
                self.dense.push(value);
                let length = self.dense_length();
                if let Some(sparse) = &mut self.sparse {
                    sparse.length = length;
                }
                return T::default();
            }
        }
        self.set_other(key, value)
    }

    /// [`set`](Self::set) for a new list, which gets its elements in order.
    #[inline]
    fn put(&mut self, index: u32, value: T) {
        if self.sparse.is_none() && index as usize == self.dense.len() {
            self.dense.push(value);
        } else {
            self.set(f64::from(index), value);
        }
    }

    #[cold]
    fn set_other(&mut self, key: impl ListKey, value: T) -> T {
        let sparse = self.sparse_part();
        if let Some(index) = key.index() {
            sparse.length = sparse.length.max(index + 1);
        }
        let old = sparse.others.insert(key.bits(), value);
        old.unwrap_or_default()
    }

    /// Makes an element a hole, and returns it.
    fn remove(&mut self, index: u32) -> T {
        let place = index as usize;
        if let Some(element) = self.dense.at_mut(index) {
            let old = mem::take(element);
            self.sparse_part().add_holes(place..place + 1);
            return old;
        }
        let others = self.sparse.as_mut().map(|it| &mut it.others);
        let old = others.and_then(|it| it.remove(&index_key(index)));
        old.unwrap_or_default()
    }

    #[inline]
    fn pop(&mut self) -> T {
        if self.sparse.is_none() {
            return self.dense.pop().unwrap_or_default();
        }
        self.pop_sparse()
    }

    #[cold]
    fn pop_sparse(&mut self) -> T {
        let Some(sparse) = &mut self.sparse else {
            return T::default();
        };
        let Some(last) = sparse.length.checked_sub(1) else {
            return T::default();
        };
        sparse.length = last;
        let value = if self.dense.len() > last as usize {
            sparse.fill_hole(last as usize);
            self.dense.pop()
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
        let mut carried = 0;
        for bits in sparse.holes.iter_mut().rev() {
            let next = *bits << 63;
            *bits = *bits >> 1 | carried;
            carried = next;
        }
        sparse.trim();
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

impl<T: ListElement> Elements<T> {
    /// What `map` gives for each element, in the same places. It must not run code that could
    /// change the list.
    pub(crate) fn map_all(&self, map: impl FnMut(&T) -> T) -> Self {
        Self::of(self.borrow().map_all(map))
    }

    /// The elements that aren't holes, with their indexes in order.
    pub(crate) fn with_indexes(&self) -> Vec<(u32, T)> {
        let part = self.borrow();
        part.present()
            .map(|(index, value)| (index, value.clone()))
            .collect()
    }

    /// What `read` gets of the element with a key. It must not run code that could change the list.
    #[inline]
    fn read<R>(&self, key: impl ListKey, read: impl FnOnce(&T) -> R) -> R {
        match self.quick(key, read) {
            Ok(result) => result,
            Err(read) => self.borrow().read(key, read),
        }
    }

    /// The one with a key.
    #[inline]
    pub(crate) fn get(&self, key: impl ListKey) -> T {
        self.read(key, T::clone)
    }

    /// The elements of an array literal.
    pub fn new(values: impl IntoIterator<Item = T>) -> Self {
        Self::of(Contents {
            dense: values.into_iter().collect(),
            sparse: None,
        })
    }
}

impl<T: ListElement> Drop for Elements<T> {
    #[inline]
    fn drop(&mut self) {
        // Long chains of lists would overflow the stack.
        if mem::needs_drop::<T>() && heap::is_stack_deep() {
            let contents = self.clear();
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
    matches!(value.object(), Some(value)
        if list.header().is_older_than_node(value.header()))
}

/// [`List::added`] for a list that can be part of a cycle.
#[inline]
pub fn added<L: Cyclic>(list: &Instance<L>, is_newer: bool) {
    if is_newer {
        heap::add_candidate(Reference::instance(list));
    }
}

/// [`List::is_newer`] for a list of values that can be part of a cycle.
#[inline]
pub fn is_newer_value<L: Cyclic>(list: &L, value: &Value) -> bool {
    list.header().is_older_than(value)
}

/// The index that an argument means, counted from the end if it is negative.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it is between 0 and the length"
)]
fn relative_index(argument: f64, length: u32) -> u32 {
    let length = f64::from(length);
    let index = if argument.is_nan() {
        0.0
    } else {
        argument.trunc()
    };
    let index = if index < 0.0 { length + index } else { index };
    index.clamp(0.0, length) as u32
}

/// What the module does with a list.
impl<L: List> Instance<L> {
    /// `new Array(length)`.
    pub fn with_length(length: f64) -> Completion<Self> {
        let contents = Contents::with_length(array_length(length)?);
        Ok(Self::new(L::holding(Elements::of(contents))))
    }

    /// What `new Array(first)` makes, given a list of only that element.
    pub fn constructed(&self, first: &Value) -> Completion<Self> {
        match first {
            Value::Number(length) => Self::with_length(length.get()),
            _ => Ok(self.clone()),
        }
    }

    /// `new Array(length).fill(value)`.
    pub fn filled(length: u32, value: L::Element) -> Self {
        Self::new(L::holding(Elements::of(Contents {
            dense: vec![value; length as usize].into(),
            sparse: None,
        })))
    }

    /// `key in list`.
    pub fn has(&self, key: impl ListKey) -> bool {
        self.elements().borrow().has(key)
    }

    /// `list.fill(value)`.
    #[expect(clippy::return_self_not_must_use, reason = "programs can ignore it")]
    pub fn fill(&self, value: &L::Element) -> Self {
        let length = self.length();
        for index in 0..length {
            self.set_at(f64::from(index), value.clone());
        }
        self.clone()
    }

    /// `list.indexOf(wanted)`.
    pub fn index_of(&self, wanted: &L::Element) -> f64 {
        let position = self.elements().borrow().position(wanted);
        position.map_or(-1.0, f64::from)
    }

    /// `list.slice(start, end)`, without the `undefined` that stands for the length.
    #[must_use]
    pub fn slice(&self, start: f64, end: Option<f64>) -> Self {
        let elements = self.elements().borrow();
        let length = elements.length();
        let start = relative_index(start, length);
        let end = end.map_or(length, |end| relative_index(end, length));
        let slice = elements.slice(start..end.max(start));
        drop(elements);
        // It is newer than its elements.
        Self::new(L::holding(Elements::of(slice)))
    }

    /// `list.includes(wanted)`.
    pub fn includes(&self, wanted: &L::Element) -> bool {
        let is_wanted = |it: &L::Element| it.is_same(wanted) || it.is_nan() && wanted.is_nan();
        let elements = self.elements().borrow();
        if elements.sparse.is_none() {
            return elements.dense.iter().any(is_wanted);
        }
        drop(elements);
        self.clone().iterate().any(|it| is_wanted(&it))
    }

    /// `list.reverse()`.
    #[expect(clippy::return_self_not_must_use, reason = "programs can ignore it")]
    pub fn reverse(&self) -> Self {
        self.elements().change().reverse();
        self.clone()
    }

    /// `list.at(index)`.
    pub fn relative_at(&self, index: f64) -> L::Element {
        let index = if index.is_nan() { 0.0 } else { index.trunc() };
        let index = if index < 0.0 {
            f64::from(self.length()) + index
        } else {
            index
        };
        if index < 0.0 {
            return L::Element::default();
        }
        self.at(index)
    }
    /// `list.length`.
    #[inline]
    pub fn length(&self) -> u32 {
        self.elements().length()
    }

    /// `list[key]`.
    #[inline]
    pub fn at(&self, key: impl ListKey) -> L::Element {
        self.elements().get(key)
    }

    /// What `read` gets of `list[key]`, without counting another reference to that. It must not
    /// run code that could change the list.
    #[inline]
    pub fn read_at<T>(
        &self,
        key: impl ListKey,
        read: impl FnOnce(&L::Element) -> Completion<T>,
    ) -> Completion<T> {
        self.elements().read(key, read)
    }

    /// `list[key]` where the list has it, which nothing may change while this is used. The compiler
    /// proves that.
    #[inline]
    pub fn peek(&self, key: impl ListKey) -> &L::Element {
        self.elements().peek(key)
    }

    /// Goes through the elements where the list has them. Nothing may change it until that is done,
    /// as with [`Self::peek`].
    #[inline]
    pub fn lend(&self) -> impl Iterator<Item = &L::Element> {
        let elements = self.elements().lent();
        let others = elements.dense_length()..elements.length();
        let others = others.map(|index| elements.other(f64::from(index)));
        elements.dense.iter().chain(others)
    }

    /// `list[key] = value`.
    #[inline]
    pub fn set_at(&self, key: impl ListKey, value: L::Element) {
        let is_newer = self.is_newer(&value);
        // Dropped once the list can be used again.
        let _old = match self.elements().replace(key, value) {
            Ok(old) => old,
            Err(value) => self.elements().change().set(key, value),
        };
        L::added(self, is_newer);
    }

    /// `[list[i], list[j]] = [list[j], list[i]]`.
    #[inline]
    pub fn swap(&self, i: impl ListKey, j: impl ListKey) {
        if self.elements().swap(i, j) {
            return;
        }
        let (first, second) = (self.at(j), self.at(i));
        self.set_at(i, first);
        self.set_at(j, second);
    }

    /// `list.push(value)`.
    #[inline]
    pub fn push(&self, value: L::Element) -> Completion<f64> {
        let is_newer = self.is_newer(&value);
        match self.elements().push(value) {
            Ok(before) => {
                L::added(self, is_newer);
                Ok(f64::from(before) + 1.0)
            }
            Err(value) => self.push_other(value),
        }
    }

    /// The same for a list with holes, or a full one.
    #[cold]
    #[inline(never)]
    fn push_other(&self, value: L::Element) -> Completion<f64> {
        let length = self.length();
        self.set_at(f64::from(length), value);
        if length == MOST_ELEMENTS {
            // It would be a property like any other, but the length can't follow.
            return Err(error::range_error("Invalid array length"));
        }
        Ok(f64::from(length) + 1.0)
    }

    /// `list.push(…values)`.
    pub fn push_all<const N: usize>(&self, values: [L::Element; N]) -> Completion<f64> {
        for value in values {
            self.push(value)?;
        }
        Ok(f64::from(self.length()))
    }

    /// `list.pop()`.
    #[inline]
    pub fn pop(&self) -> L::Element {
        let elements = self.elements();
        elements.pop().unwrap_or_else(|| elements.change().pop())
    }

    /// `list.shift()`.
    #[inline]
    pub fn shift(&self) -> L::Element {
        self.elements().change().shift()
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

/// `ArrayCreate`'s check of a length.
pub fn array_length(length: f64) -> Completion<u32> {
    match to_index(length) {
        Some(length) => Ok(length),
        None if length.to_bits() == f64::from(MOST_ELEMENTS).to_bits() => Ok(MOST_ELEMENTS),
        None => Err(error::range_error("Invalid array length")),
    }
}

/// What the module does with a list of Numbers or of values.
impl<L: List> Instance<L> {
    /// `list.join(separator)`.
    pub fn join(&self, separator: &(impl Separator + ?Sized)) -> Completion<JsString> {
        self.join_with(separator, |value| {
            (!value.is_nullish()).then(|| value.text()).transpose()
        })
    }

    /// The same with the text that a function gives each element, or none.
    pub fn join_with(
        &self,
        separator: &(impl Separator + ?Sized),
        text_of: impl Fn(&L::Element) -> Completion<Option<JsString>>,
    ) -> Completion<JsString> {
        let stored = self.elements().borrow().dense.len();
        let at = |index| self.at(f64::from(index));
        join_all((self.length(), stored), at, separator, text_of)
    }
}

/// The text of a list's elements, which `at` reads, with separators in between. The list has a
/// length, and stores some elements next to each other.
fn join_all<T>(
    (length, stored): (u32, usize),
    at: impl Fn(u32) -> T,
    separator: &(impl Separator + ?Sized),
    text_of: impl Fn(&T) -> Completion<Option<JsString>>,
) -> Completion<JsString> {
    // Holes past the elements that are stored can be many.
    let mut text = StringBuilder::with_capacity(stored * (separator.length() + 4));
    let mut total = 0;
    for index in 0..length {
        if index > 0 {
            separator.add_to(&mut text);
            total += separator.length();
        }
        // `toString` can change the list.
        let value = at(index);
        if let Some(shown) = text_of(&value)? {
            total += shown.len();
            text.push(&shown);
        }
        check_length(total)?;
    }
    Ok(text.finish())
}

/// What the module does with a list that can be `null` or `undefined`.
impl<L: List> Nullable<L> {
    /// `key in list`.
    pub fn has(&self, key: impl ListKey) -> Completion<bool> {
        match self.object() {
            Some(list) => Ok(list.has(key)),
            None => has_property(&self.nullish(), &key.value()),
        }
    }

    /// `list[key]`.
    #[inline]
    pub fn at(&self, key: impl ListKey) -> Completion<L::Element> {
        match self.object() {
            Some(list) => Ok(list.at(key)),
            None => Err(self.no_property(&key_of(key), false)),
        }
    }

    /// What `read` gets of `list[key]`, as [`Instance::read_at`].
    #[inline]
    pub fn read_at<T>(
        &self,
        key: impl ListKey,
        read: impl FnOnce(&L::Element) -> Completion<T>,
    ) -> Completion<T> {
        match self.object() {
            Some(list) => list.read_at(key, read),
            None => Err(self.no_property(&key_of(key), false)),
        }
    }

    /// `list[key]` where the list has it, as [`Instance::peek`].
    #[inline]
    pub fn peek(&self, key: impl ListKey) -> Completion<&L::Element> {
        match self.object() {
            Some(list) => Ok(list.peek(key)),
            None => Err(self.no_property(&key_of(key), false)),
        }
    }

    /// The list that a `for`-`of` loop over the expression `name` goes through.
    #[inline]
    pub fn iterated_list(&self, name: &str) -> Completion<&Instance<L>> {
        self.object().ok_or_else(|| not_iterable(self, name))
    }

    /// `list[key] = value`.
    #[inline]
    pub fn set_at(&self, key: impl ListKey, value: L::Element) -> Completion<()> {
        match self.object() {
            Some(list) => {
                list.set_at(key, value);
                Ok(())
            }
            None => Err(self.no_property(&key_of(key), true)),
        }
    }

    /// Goes through the elements for a `for`-`of` loop over the expression `name`.
    #[inline]
    pub fn iterate(self, name: &str) -> Completion<ListIteration<L>> {
        if !self.is_object() {
            return Err(not_iterable(&self, name));
        }
        Ok(self.known().iterate())
    }
}

#[cold]
fn not_iterable<T>(nullish: &Nullable<T>, name: &str) -> Throw {
    nullish_not_iterable(&nullish.nullish(), name)
}

/// What a `for`-`of` loop over the expression `name`, whose value is `undefined`, throws.
#[cold]
pub(crate) fn undefined_not_iterable(name: &str) -> Throw {
    nullish_not_iterable(&Value::Undefined, name)
}

fn nullish_not_iterable(nullish: &Value, name: &str) -> Throw {
    match iterate(nullish, name) {
        Err(error) => error,
        Ok(_) => unreachable!("null and undefined aren't iterable"),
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

impl<L: List> ListIteration<L> {
    /// The next element where the contents have to be looked at for it, or the end.
    #[inline(never)]
    fn next_other(&mut self) -> Option<L::Element> {
        let elements = self.list.as_ref()?.elements();
        let value = (self.next < elements.length()).then(|| elements.get(i64::from(self.next)));
        match value {
            Some(_) => self.next += 1,
            None => self.list = None,
        }
        value
    }
}

impl<L: List> Iterator for ListIteration<L> {
    type Item = L::Element;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let place = self.next;
        let elements = self.list.as_ref()?.elements();
        let quick = elements.quick(i64::from(place), L::Element::clone).ok();
        if let Some(value) = quick {
            self.next += 1;
            return Some(value);
        }
        self.next_other()
    }

    /// How many there are now, without holes and what is stored elsewhere.
    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let count = self.list.as_ref().map_or(0, |list| list.elements().count());
        (count.saturating_sub(self.next as usize), None)
    }
}

/// Adds what an array literal or call spreads to the values that it has so far, and makes room for
/// `more` that follow.
#[inline]
pub fn spread_into<T>(values: &mut Vec<T>, items: impl Iterator<Item = T>, more: usize) {
    let expected = items.size_hint().0;
    if expected > 0 {
        values.reserve_exact(expected + more);
    }
    // Without another look at how many there are, as `extend` would.
    for item in items {
        values.push(item);
    }
}

#[cfg(test)]
mod tests {
    use super::{Elements, List, OptionalNumber};
    use crate::{Instance, Nullable};

    struct Numbers(Elements<OptionalNumber>);

    impl List for Numbers {
        type Element = OptionalNumber;

        fn holding(elements: Elements<OptionalNumber>) -> Self {
            Self(elements)
        }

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
        assert!(list.at(undefined) == 2.0 && list.at(f64::NAN) == 1.0);
    }

    /// Does the same to one and to a `Vec`, so that a place noted for quick access that is no
    /// longer right shows.
    #[test]
    fn has_the_same_elements_as_a_vec() -> crate::Completion<()> {
        let list = Instance::new(Numbers(Elements::default()));
        let mut vec: Vec<Option<f64>> = Vec::new();
        let mut seed = 7_u64;
        let of = |it: Option<f64>| it.map_or(OptionalNumber::UNDEFINED, OptionalNumber::from);
        for step in 0..20_000_u32 {
            seed = seed.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(11);
            let index = usize::try_from(seed >> 32).expect("a small one") % (vec.len() + 2);
            let key = i64::try_from(index).expect("a small one");
            let value = f64::from(step);
            // Long and short by turns.
            let is_growing = step / 500 % 2 == 0;
            match seed >> 24 & 15 {
                0..=6 if is_growing => {
                    list.push(value.into())?;
                    vec.push(Some(value));
                }
                0..=2 => assert_eq!(list.pop(), of(vec.pop().flatten())),
                3..=5 => {
                    let first = (!vec.is_empty()).then(|| vec.remove(0));
                    assert_eq!(list.shift(), of(first.flatten()));
                }
                6 | 7 => {
                    list.unshift(vec![value.into()])?;
                    vec.insert(0, Some(value));
                }
                8..=11 => {
                    list.set_at(key, value.into());
                    vec.resize(vec.len().max(index + 1), None);
                    vec[index] = Some(value);
                }
                12 if index < vec.len() => {
                    list.swap(key, 0_i64);
                    vec.swap(index, 0);
                }
                13 => {
                    list.reverse();
                    vec.reverse();
                }
                _ => {
                    let known = vec.get(index).copied().flatten();
                    assert!(list.at(key) == of(known) && list.at(value + 0.5).is_undefined());
                }
            }
            assert_eq!(list.length() as usize, vec.len());
        }
        assert!(list.iterate().eq(vec.into_iter().map(of)));
        Ok(())
    }

    struct Item(f64);

    struct Items(Elements<Nullable<Item>>);

    impl List for Items {
        type Element = Nullable<Item>;

        fn holding(elements: Elements<Nullable<Item>>) -> Self {
            Self(elements)
        }

        fn elements(&self) -> &Elements<Nullable<Item>> {
            &self.0
        }
    }

    fn item(value: f64) -> Nullable<Item> {
        Nullable::of(Instance::new(Item(value)))
    }

    fn shown(list: &Instance<Items>) -> Vec<Option<f64>> {
        let value = |it: Nullable<Item>| it.is_object().then(|| it.known().0);
        list.clone().iterate().map(value).collect()
    }

    #[test]
    fn elements_far_past_the_end_are_kept_apart() {
        let list = Instance::new(Items(Elements::new([item(1.0)])));
        list.set_at(3.0, item(2.0));
        assert_eq!(shown(&list), [Some(1.0), None, None, Some(2.0)]);
        list.set_at(1e9, item(3.0));
        assert_eq!(list.length(), 1_000_000_001);
        assert!(list.push(item(4.0)).is_ok());
        assert!(list.shift().is_object());
        assert!(list.at(1e9).is_object() && list.at(1e9 - 1.0).is_object());
        assert!(list.pop().is_object() && list.pop().is_object());
        assert_eq!(list.length(), 999_999_999);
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
        assert_eq!(list.length(), 0);
        list.set_at(-0.0, item(1.0));
        assert!(list.push(item(2.0)).is_ok());
        assert_eq!(shown(&list), [Some(1.0), Some(2.0)]);
        assert!(list.shift().is_object());
        assert!(list.at(-1.0).is_object());
        assert_eq!(shown(&list), [Some(2.0)]);
    }
}
