//! The properties of objects.
//!
//! Objects made by the same code have the same keys, in the same order and with the same
//! attributes. They share those as a [`Shape`], and hold only their values. A shape leads to
//! those with one more property, so adding the same properties in the same order leads to the
//! same shape. An object used as a dictionary, or one that is changed in a way few are, has a
//! map of its own instead.

use std::{
    cell::{Cell, OnceCell, RefCell},
    num::NonZeroUsize,
    ptr::NonNull,
};

use rustc_hash::FxHashMap;

use crate::{
    Attributes, JsString, Property, PropertyKey, PropertyValue, Value, heap, lasting,
    thin::{Either, SharedOrOwn, ThinVec},
    trace::{Trace, Tracer},
};

/// An object with more properties has a map.
const MAX_SHAPED: usize = 64;

/// How many shapes one can lead to by keys that may be data. More means that they are.
const MAX_NEXT: usize = 256;

/// How many shapes there can be that such keys lead to. They live as long as the thread.
const MAX_SHAPES: usize = 1 << 14;

/// How many there can be with those that keys in the program's code lead to.
const MAX_ALL_SHAPES: usize = 1 << 16;

/// With more keys than this, finding one takes a hash table.
const MAX_SEARCH: usize = 8;

type Index = FxHashMap<PropertyKey, usize>;

/// The position of a key among a few.
#[inline]
fn search(keys: &[(PropertyKey, Attributes)], key: &PropertyKey) -> Option<usize> {
    let mut keys = keys.iter();
    match key {
        // The usual case, which is one comparison of addresses each.
        PropertyKey::String(key) => {
            keys.position(|(own, _)| matches!(own, PropertyKey::String(own) if own == key))
        }
        key => keys.position(|(own, _)| own == key),
    }
}

/// The keys and attributes that objects share.
#[derive(Debug, Default)]
pub(crate) struct Shape {
    keys: Vec<(PropertyKey, Attributes)>,
    /// Positions in `keys`, once there are too many to search.
    index: OnceCell<Index>,
    next: RefCell<FxHashMap<(PropertyKey, Attributes), &'static Self>>,
    /// The one of `next` that was used last, which is often the one needed.
    latest: Cell<Option<&'static Self>>,
    /// How many of `next` came of keys that may be data.
    from_data: Cell<usize>,
    /// The shape of such objects once they are frozen, if something froze one.
    frozen: Cell<Option<&'static Self>>,
}

thread_local! {
    /// The shape without properties, once something asked for it.
    static EMPTY: Cell<Option<&'static Shape>> = const { Cell::new(None) };
    static SHAPES: Cell<usize> = const { Cell::new(0) };
    /// How many layouts of an object's own keys there were.
    static LAYOUTS: Cell<usize> = const { Cell::new(0) };
}

impl Shape {
    /// The shape without properties.
    #[inline]
    fn empty() -> &'static Self {
        #[cold]
        #[inline(never)]
        fn first() -> &'static Shape {
            let shape = lasting::keep(Shape::default());
            EMPTY.set(Some(shape));
            shape
        }
        EMPTY.get().unwrap_or_else(first)
    }

    #[inline]
    pub(crate) fn position(&self, key: &PropertyKey) -> Option<usize> {
        if self.keys.len() <= MAX_SEARCH {
            return search(&self.keys, key);
        }
        self.index
            .get_or_init(|| index(self.keys.iter().map(|(key, _)| key)))
            .get(key)
            .copied()
    }

    pub(crate) fn len(&self) -> usize {
        self.keys.len()
    }

    /// The keys and their attributes, in the order of creation. None is an array index.
    pub(crate) fn entries(&self) -> &[(PropertyKey, Attributes)] {
        &self.keys
    }

    /// The shape with one more property, unless it isn't worth sharing.
    pub(crate) fn with(&self, key: &PropertyKey, attributes: Attributes) -> Option<&'static Self> {
        self.next(key, attributes, false)
    }

    /// [`with`](Self::with) a key that is in the program's code, so there are only so many.
    pub(crate) fn with_fixed(
        &self,
        key: &PropertyKey,
        attributes: Attributes,
    ) -> Option<&'static Self> {
        self.next(key, attributes, true)
    }

    /// The shape with these keys, which are in the program's code, all with plain values. `None`
    /// if one is an array index or there twice, or if objects don't share their keys yet.
    pub(crate) fn of(keys: &[PropertyKey]) -> Option<&'static Self> {
        Self::of_keys(keys, true)
    }

    /// The same. Whether the keys are in the program's code is `is_fixed`.
    pub(crate) fn of_keys(keys: &[PropertyKey], is_fixed: bool) -> Option<&'static Self> {
        if !heap::is_started() {
            return None;
        }
        let mut shape = Self::empty();
        for key in keys {
            if shape.position(key).is_some() {
                return None;
            }
            shape = shape.next(key, Attributes::ALL, is_fixed)?;
        }
        Some(shape)
    }

    fn next(
        &self,
        key: &PropertyKey,
        attributes: Attributes,
        is_fixed: bool,
    ) -> Option<&'static Self> {
        if matches!(key, PropertyKey::Index(_)) {
            return None;
        }
        if let Some(shape) = self.latest.get()
            && matches!(shape.keys.last(), Some((own, with)) if own == key && *with == attributes)
        {
            return Some(shape);
        }
        let mut next = self.next.borrow_mut();
        let entry = (key.clone(), attributes);
        if let Some(shape) = next.get(&entry) {
            self.latest.set(Some(shape));
            return Some(shape);
        }
        let has_room = if is_fixed {
            SHAPES.get() < MAX_ALL_SHAPES
        } else {
            self.from_data.get() < MAX_NEXT && SHAPES.get() < MAX_SHAPES
        };
        if self.keys.len() >= MAX_SHAPED || !has_room {
            return None;
        }
        if !is_fixed {
            self.from_data.set(self.from_data.get() + 1);
        }
        SHAPES.set(SHAPES.get() + 1);
        let mut keys = Vec::with_capacity(self.keys.len() + 1);
        keys.extend_from_slice(&self.keys);
        keys.push(entry.clone());
        let shape: &'static Self = lasting::keep(Self {
            keys,
            ..Self::default()
        });
        next.insert(entry, shape);
        self.latest.set(Some(shape));
        Some(shape)
    }

    /// The shape of such objects once they are frozen, or else sealed, unless it isn't worth
    /// sharing.
    fn restricted(&self, frozen: bool) -> Option<&'static Self> {
        if frozen && let Some(shape) = self.frozen.get() {
            return Some(shape);
        }
        let mut keys = self.keys.iter();
        let shape = keys.try_fold(Self::empty(), |shape, (key, attributes)| {
            shape.with(key, restricted(*attributes, frozen))
        })?;
        if frozen {
            self.frozen.set(Some(shape));
        }
        Some(shape)
    }

    /// The values of an object of this shape, with space for those it is likely to get.
    pub(crate) fn list_of(&self, values: impl Iterator<Item = Value>) -> Vec<Value> {
        let mut list = Vec::with_capacity(self.len() + self.likely_more());
        list.extend(values);
        list
    }

    /// How many more properties objects of this shape are likely to get.
    fn likely_more(&self) -> usize {
        std::iter::successors(self.latest.get(), |shape| shape.latest.get())
            .take(MAX_SEARCH)
            .count()
    }
}

/// The attributes of a property once its object is frozen, or else sealed.
fn restricted(attributes: Attributes, frozen: bool) -> Attributes {
    Attributes {
        writable: attributes.writable && !frozen,
        configurable: false,
        ..attributes
    }
}

/// Keys in the order of `OrdinaryOwnPropertyKeys`.
fn in_order(mut keys: Vec<PropertyKey>) -> Vec<PropertyKey> {
    if keys
        .iter()
        .any(|key| !matches!(key, PropertyKey::String(_)))
    {
        // Stable, so creation order stays where the ranks are equal.
        keys.sort_by_key(|key| match key {
            PropertyKey::Index(index) => (0, *index),
            PropertyKey::String(_) => (1, 0),
            PropertyKey::Symbol(_) => (2, 0),
        });
    }
    keys
}

fn index<'a>(keys: impl Iterator<Item = &'a PropertyKey>) -> Index {
    keys.enumerate().map(|(i, key)| (key.clone(), i)).collect()
}

/// What a property holds, in half the space of a [`PropertyValue`].
#[derive(Debug)]
pub(crate) enum Slot {
    Data(Value),
    Accessor(Box<(Value, Value)>),
}

impl From<PropertyValue> for Slot {
    fn from(value: PropertyValue) -> Self {
        match value {
            PropertyValue::Data(value) => Self::Data(value),
            PropertyValue::Accessor(get, set) => Self::Accessor(Box::new((get, set))),
        }
    }
}

impl Slot {
    fn to_property(&self, attributes: Attributes) -> Property {
        Property {
            value: match self {
                Self::Data(value) => PropertyValue::Data(value.clone()),
                Self::Accessor(accessor) => {
                    PropertyValue::Accessor(accessor.0.clone(), accessor.1.clone())
                }
            },
            attributes,
        }
    }
}

impl Trace for Slot {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        match self {
            Self::Data(value) => value.trace(tracer),
            Self::Accessor(accessor) => accessor.trace(tracer),
        }
    }
}

/// An object's own properties in creation order.
#[derive(Debug)]
pub(crate) struct Properties {
    keys: Keys,
    /// As many as there are keys, in the same order.
    slots: ThinVec<Slot>,
}

/// Which keys an object has, where, and with which attributes. While this stays the same, so do
/// they.
///
/// Either the address of a [`Shape`], or, for keys that are the object's own, an odd number that
/// they got when they last changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Layout(NonZeroUsize);

impl Layout {
    /// That of objects of a shape.
    pub(crate) fn of(shape: &'static Shape) -> Self {
        Self(NonNull::from(shape).addr())
    }

    /// A number that no other layout has.
    pub(crate) fn number(self) -> usize {
        self.0.get()
    }
}

/// A shape, or keys of the object's own. The flag says whether any property changed since
/// [`Properties::settle`]. It is with the keys as that takes no more space.
type Keys = SharedOrOwn<Shape, OwnKeys>;

/// The keys of an object that shares them with no other.
#[derive(Debug, Default)]
struct OwnKeys {
    keys: Vec<(PropertyKey, Attributes)>,
    /// Positions in `keys`, once there are too many to search.
    index: Option<Index>,
    /// Where they are, once an access asked. Changing them clears it.
    layout: Cell<Option<Layout>>,
}

impl OwnKeys {
    fn new(keys: Vec<(PropertyKey, Attributes)>) -> Self {
        Self {
            index: (keys.len() > MAX_SEARCH).then(|| index(keys.iter().map(|(key, _)| key))),
            keys,
            layout: Cell::new(None),
        }
    }

    #[inline]
    fn layout(&self) -> Layout {
        self.layout.get().unwrap_or_else(|| {
            let layout = Layout(NonZeroUsize::MIN | LAYOUTS.replace(LAYOUTS.get() + 2));
            self.layout.set(Some(layout));
            layout
        })
    }

    fn position(&self, key: &PropertyKey) -> Option<usize> {
        match &self.index {
            Some(index) => index.get(key).copied(),
            None => search(&self.keys, key),
        }
    }

    fn push(&mut self, key: PropertyKey, attributes: Attributes) {
        if let Some(index) = &mut self.index {
            index.insert(key.clone(), self.keys.len());
        }
        self.keys.push((key, attributes));
        if self.index.is_none() && self.keys.len() > MAX_SEARCH {
            self.index = Some(index(self.keys.iter().map(|(key, _)| key)));
        }
    }

    fn remove(&mut self, position: usize) {
        let (key, _) = self.keys.remove(position);
        if let Some(index) = &mut self.index {
            index.remove(&key);
            if position < self.keys.len() {
                for at in index.values_mut().filter(|at| **at > position) {
                    *at -= 1;
                }
            }
        }
    }
}

impl Default for Properties {
    #[inline]
    fn default() -> Self {
        Self {
            keys: Keys::shared(Shape::empty(), false),
            slots: ThinVec::new(),
        }
    }
}

impl Trace for Properties {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        self.slots.trace(tracer);
    }
}

impl Properties {
    /// No properties. The objects of the realm are one of a kind, so they don't share keys.
    #[inline]
    pub(crate) fn new() -> Self {
        if heap::is_started() {
            return Self::default();
        }
        Self {
            keys: Keys::own(Box::default(), false),
            slots: ThinVec::new(),
        }
    }

    /// The properties of `shape` with these values, as many as it has keys. More are likely.
    pub(crate) fn with_values(shape: &'static Shape, values: Vec<Value>) -> Self {
        debug_assert_eq!(shape.len(), values.len());
        Self {
            keys: Keys::shared(shape, false),
            slots: values
                .into_iter()
                .map(Slot::Data)
                .collect::<Vec<_>>()
                .into(),
        }
    }

    /// The properties of `shape` with these values, as many as it has keys.
    #[inline]
    pub(crate) fn with_shape<const N: usize>(shape: &'static Shape, values: [Value; N]) -> Self {
        debug_assert_eq!(shape.len(), N);
        Self {
            keys: Keys::shared(shape, false),
            slots: values
                .into_iter()
                .map(Slot::Data)
                .collect::<Vec<_>>()
                .into(),
        }
    }

    /// Whether there is one property only, one that can be assigned and holds a Number.
    pub(crate) fn is_one_writable_number(&self) -> bool {
        matches!(&*self.slots, [Slot::Data(Value::Number(_))]) && self.is_writable(0)
    }

    /// Whether the property `key` is enumerable, if there is one.
    pub(crate) fn is_enumerable(&self, key: &PropertyKey) -> Option<bool> {
        let position = self.position(key)?;
        Some(self.entries()[position].1.enumerable)
    }

    /// The enumerable keys that are Strings, in the order of `Reflect.ownKeys`. `None` if any is an
    /// array index, as those come first.
    #[inline]
    pub(crate) fn enumerable_names<T>(&self, of: impl Fn(JsString) -> T) -> Option<Vec<T>> {
        let entries = self.entries();
        let mut names = Vec::with_capacity(entries.len());
        for (key, attributes) in entries {
            match key {
                PropertyKey::Index(_) => return None,
                PropertyKey::String(name) if attributes.enumerable => {
                    names.push(of(name.text()));
                }
                PropertyKey::String(_) | PropertyKey::Symbol(_) => {}
            }
        }
        Some(names)
    }

    /// Whether there are few properties and no key is a Symbol.
    pub(crate) fn has_no_symbols(&self) -> bool {
        let entries = self.entries();
        entries.len() <= 2 * MAX_SEARCH && !entries.iter().any(|(key, _)| key.is_symbol())
    }

    /// Whether a property is enumerable and has a String as its key.
    pub(crate) fn has_enumerable(&self) -> bool {
        let mut entries = self.entries().iter();
        entries.any(|(key, attributes)| attributes.enumerable && !key.is_symbol())
    }

    /// The Number that the first property holds, which isn't an accessor's.
    pub(crate) fn first_number(&self) -> Option<f64> {
        match self.slots.first() {
            Some(Slot::Data(Value::Number(number))) => Some(number.get()),
            _ => None,
        }
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }

    /// Makes these the properties that [`is_changed`](Self::is_changed) compares with.
    pub(crate) fn settle(&mut self) {
        self.keys.clear_flag();
    }

    /// Whether a property was added, assigned, redefined or removed.
    #[inline]
    pub(crate) fn is_changed(&self) -> bool {
        self.keys.flag()
    }

    #[inline]
    pub(crate) fn position(&self, key: &PropertyKey) -> Option<usize> {
        match self.keys.get() {
            Either::Shared(shape) => shape.position(key),
            Either::Own(own) => own.position(key),
        }
    }

    pub(crate) fn entries(&self) -> &[(PropertyKey, Attributes)] {
        match self.keys.get() {
            Either::Shared(shape) => &shape.keys,
            Either::Own(own) => &own.keys,
        }
    }

    pub(crate) fn get(&self, key: &PropertyKey) -> Option<Property> {
        let position = self.position(key)?;
        Some(self.slots[position].to_property(self.entries()[position].1))
    }

    /// The shape, if the object shares its keys.
    #[inline]
    pub(crate) fn shape(&self) -> Option<&'static Shape> {
        match self.keys.get() {
            Either::Shared(shape) => Some(shape),
            Either::Own(_) => None,
        }
    }

    /// What the property at a position of the layout holds.
    #[inline]
    pub(crate) fn slot_at(&self, position: usize) -> Option<&Slot> {
        self.slots.get(position)
    }

    /// The shape and the values in the order of its keys, if the object shares them, all are
    /// data and no key is a Symbol.
    pub(crate) fn copied(&self) -> Option<(&'static Shape, Vec<Value>)> {
        let shape = self.shape()?;
        let slots = shape.keys.iter().zip(&*self.slots);
        let is_plain = |(entry, slot): (&(PropertyKey, Attributes), &Slot)| {
            matches!((&entry.0, slot), (PropertyKey::String(_), Slot::Data(_)))
        };
        if !slots.clone().all(is_plain) {
            return None;
        }
        let values = slots.filter_map(|(_, slot)| match slot {
            Slot::Data(value) => Some(value.clone()),
            Slot::Accessor(_) => None,
        });
        Some((shape, shape.list_of(values)))
    }

    /// Whether the property at a position can be assigned.
    pub(crate) fn is_writable(&self, position: usize) -> bool {
        self.entries()[position].1.writable
    }

    /// The value at a position, if it is that of a data property, to change it. Doesn't check
    /// that it is writable.
    #[inline]
    pub(crate) fn value_at_mut(&mut self, position: usize) -> Option<&mut Value> {
        self.keys.set_flag();
        match self.slots.get_mut(position)? {
            Slot::Data(value) => Some(value),
            Slot::Accessor(_) => None,
        }
    }

    #[inline]
    pub(crate) fn slot(&self, key: &PropertyKey) -> Option<&Slot> {
        self.position(key).map(|position| &self.slots[position])
    }

    /// The getter and setter of a property that has them.
    pub(crate) fn accessor_mut(&mut self, key: &PropertyKey) -> Option<&mut (Value, Value)> {
        let position = self.position(key)?;
        match &mut self.slots[position] {
            Slot::Accessor(accessor) => {
                self.keys.set_flag();
                Some(accessor)
            }
            Slot::Data(_) => None,
        }
    }

    /// The value at a position of the layout, if it is that of a writable data property.
    #[inline]
    pub(crate) fn writable_at(&mut self, position: usize) -> Option<&mut Value> {
        if !self.entries()[position].1.writable {
            return None;
        }
        self.keys.set_flag();
        match &mut self.slots[position] {
            Slot::Data(value) => Some(value),
            Slot::Accessor(_) => None,
        }
    }

    /// Which keys there are, and where.
    #[inline]
    pub(crate) fn layout(&self) -> Layout {
        match self.keys.get() {
            Either::Shared(shape) => Layout::of(shape),
            Either::Own(own) => own.layout(),
        }
    }

    /// The keys to change, which from now on the object has for itself.
    fn own_keys(&mut self) -> &mut OwnKeys {
        if let Either::Shared(shape) = self.keys.get() {
            let own = Box::new(OwnKeys::new(shape.keys.clone()));
            self.keys = Keys::own(own, self.keys.flag());
        }
        let Some(own) = self.keys.own_mut() else {
            unreachable!("replaced above");
        };
        own.layout.set(None);
        own
    }

    /// Adds or replaces a property. Returns what it held.
    pub(crate) fn insert(&mut self, key: &PropertyKey, property: Property) -> Option<Slot> {
        let Property { value, attributes } = property;
        self.keys.set_flag();
        if let Some(position) = self.position(key) {
            if self.entries()[position].1 != attributes {
                self.own_keys().keys[position].1 = attributes;
            }
            return Some(std::mem::replace(&mut self.slots[position], value.into()));
        }
        self.append(key, attributes, value.into());
        None
    }

    /// Adds a property that isn't there.
    pub(crate) fn append(&mut self, key: &PropertyKey, attributes: Attributes, slot: Slot) {
        self.keys.set_flag();
        let next = match self.keys.get() {
            Either::Shared(shape) => shape.with(key, attributes),
            Either::Own(_) => None,
        };
        match next {
            Some(shape) => self.keys = Keys::shared(shape, true),
            None => self.own_keys().push(key.clone(), attributes),
        }
        self.push(slot);
    }

    /// Adds the property that `shape` has in addition to the present one.
    #[inline]
    pub(crate) fn add(&mut self, shape: &'static Shape, value: Value) {
        self.keys.set_flag();
        self.keys = Keys::shared(shape, true);
        self.push(Slot::Data(value));
    }

    /// Adds the properties that `shape` has in addition to the present ones.
    #[inline]
    pub(crate) fn add_all<const N: usize>(&mut self, shape: &'static Shape, values: [Value; N]) {
        self.keys = Keys::shared(shape, true);
        if self.slots.capacity() - self.slots.len() < N {
            self.make_room(N + shape.likely_more());
        }
        self.slots.push_all(values.map(Slot::Data));
        debug_assert_eq!(self.slots.len(), shape.len());
    }

    /// Makes room for the values of `more` properties.
    #[inline]
    fn make_room(&mut self, more: usize) {
        if self.slots.capacity() == 0 {
            // This takes fewer steps than making a list larger.
            self.slots.set_empty(Vec::with_capacity(more).into());
        } else {
            // At least doubling keeps adding properties linear.
            self.slots
                .change(|slots| slots.reserve_exact(more.max(slots.len())));
        }
    }

    /// Adds what the last of the keys holds.
    #[inline]
    fn push(&mut self, slot: Slot) {
        if self.slots.len() == self.slots.capacity()
            && let Either::Shared(shape) = self.keys.get()
        {
            self.make_room(1 + shape.likely_more());
        }
        self.slots.push(slot);
        debug_assert_eq!(self.slots.len(), self.entries().len());
    }

    /// Removes a property. Returns what it held.
    pub(crate) fn remove(&mut self, key: &PropertyKey) -> Option<Slot> {
        let position = self.position(key)?;
        self.keys.set_flag();
        self.own_keys().remove(position);
        Some(self.slots.change(|slots| slots.remove(position)))
    }

    /// Whether all are as freezing, or else sealing, leaves them.
    pub(crate) fn is_restricted(&self, frozen: bool) -> bool {
        let mut entries = self.entries().iter();
        entries.all(|(_, attributes)| *attributes == restricted(*attributes, frozen))
    }

    /// Freezes all, or else seals them.
    pub(crate) fn restrict(&mut self, frozen: bool) {
        if self.is_restricted(frozen) {
            return;
        }
        self.keys.set_flag();
        if let Either::Shared(shape) = self.keys.get()
            && let Some(shape) = shape.restricted(frozen)
        {
            self.keys = Keys::shared(shape, true);
            return;
        }
        for (_, attributes) in &mut self.own_keys().keys {
            *attributes = restricted(*attributes, frozen);
        }
    }

    /// `OrdinaryOwnPropertyKeys`: array indices ascending, then strings and then symbols in
    /// creation order.
    pub(crate) fn keys(&self) -> Vec<PropertyKey> {
        in_order(self.entries().iter().map(|(key, _)| key.clone()).collect())
    }

    /// Those of enumerable properties, without symbols.
    pub(crate) fn enumerable_keys(&self) -> Vec<PropertyKey> {
        let entries = self.entries().iter();
        let entries = entries.filter(|(key, it)| it.enumerable && !key.is_symbol());
        in_order(entries.map(|(key, _)| key.clone()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::{Either, Properties, Slot};
    use crate::{Attributes, Property, PropertyKey, PropertyValue, Value};

    fn with(names: &[&str]) -> Properties {
        let mut properties = Properties::default();
        for name in names {
            insert(&mut properties, name, Attributes::ALL);
        }
        properties
    }

    fn insert(properties: &mut Properties, name: &str, attributes: Attributes) {
        let value = Value::String(name.into());
        properties.insert(&name.into(), Property::data(value, attributes));
    }

    /// What each property holds is its name, so this checks that none was mixed up.
    fn names(properties: &Properties) -> Vec<String> {
        let keys = properties.keys();
        for key in &keys {
            let held = properties.get(key).unwrap().value;
            assert!(matches!(held, PropertyValue::Data(Value::String(text))
                if text == key.to_js_string()));
        }
        keys.iter()
            .map(|key| key.to_js_string().to_string())
            .collect()
    }

    #[test]
    fn objects_take_no_more_space_than_those_before_them() {
        with(&["x", "y", "z"]);
        assert_eq!(with(&["x", "y", "z"]).slots.capacity(), 3);
    }

    fn shape(properties: &Properties) -> Option<*const super::Shape> {
        match properties.keys.get() {
            Either::Shared(shape) => Some(std::ptr::from_ref(shape)),
            Either::Own(_) => None,
        }
    }

    #[test]
    fn a_slot_is_as_small_as_a_value() {
        assert_eq!(size_of::<Slot>(), size_of::<Value>());
    }

    #[test]
    fn the_same_properties_share_a_shape() {
        assert_eq!(shape(&with(&["a", "b"])), shape(&with(&["a", "b"])));
        assert_ne!(shape(&with(&["a", "b"])), shape(&with(&["b", "a"])));
        let mut hidden = with(&["a"]);
        insert(&mut hidden, "b", Attributes::HIDDEN);
        assert_ne!(shape(&with(&["a", "b"])), shape(&hidden));
    }

    #[test]
    fn a_change_leaves_objects_of_the_same_shape_alone() {
        let other = with(&["a", "b", "c"]);
        let mut changed = with(&["a", "b", "c"]);
        changed.remove(&"b".into());
        insert(&mut changed, "a", Attributes::NONE);
        insert(&mut changed, "b", Attributes::ALL);
        assert_eq!(names(&changed), ["a", "c", "b"]);
        assert!(changed.writable_at(0).is_none());
        assert!(changed.writable_at(1).is_some());
        assert_eq!(names(&other), ["a", "b", "c"]);
        assert_eq!(other.get(&"a".into()).unwrap().attributes, Attributes::ALL);
    }

    #[test]
    fn many_properties() {
        let all: Vec<String> = (0..200).map(|i| format!("p{i}")).collect();
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        for count in [8, 9, 64, 65, 200] {
            let mut properties = with(&all[..count]);
            assert_eq!(names(&properties), all[..count]);
            properties.remove(&PropertyKey::from("p3"));
            assert_eq!(names(&properties), [&all[..3], &all[4..count]].concat());
        }
    }

    #[test]
    fn keys_that_are_data_do_not_make_shapes_without_end() {
        for i in 0..2 * super::MAX_NEXT {
            with(&[&format!("key {i}")]);
        }
        let next = super::Shape::empty().next.borrow().len();
        assert_eq!(next, super::MAX_NEXT);
    }
}
