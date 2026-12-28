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

/// An object with more properties has a map, unless a literal gave it all of them.
const MAX_SHAPED: usize = 64;

/// The same for such literals. There is one shape for all of its objects, and none for objects with
/// only some of the keys.
const MAX_LITERAL: usize = 1 << 10;

/// How many shapes one can lead to by keys that may be data. More means that they are.
const MAX_NEXT: usize = 256;

/// How many shapes there can be that such keys lead to. They live as long as the thread.
const MAX_SHAPES: usize = 1 << 14;

/// How many there can be with those that keys in the program's code lead to.
const MAX_ALL_SHAPES: usize = 1 << 16;

/// How many keys the shapes can have in all that were made for one object each.
const MAX_SINGLE: usize = 1 << 16;

/// How often one object can get such a shape. The program may still change it a few times.
const MAX_SHARES: u8 = 8;

/// How many accesses look for a property first while its keys stay the same. Twice as many each
/// time, because programs add globals and use them in turn while they start.
const MIN_READS: u32 = 16;

/// With more keys than this, finding one takes a hash table.
const MAX_SEARCH: usize = 8;

type Index = FxHashMap<PropertyKey, usize>;

/// One key entry stored inside a [`Shape`] or [`OwnKeys`], packing the accessor discriminant into
/// the padding bytes of `(PropertyKey, Attributes)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct KeyEntry {
    pub(crate) key: PropertyKey,
    pub(crate) attributes: Attributes,
    pub(crate) is_accessor: bool,
}

impl KeyEntry {
    #[inline]
    const fn new(key: PropertyKey, attributes: Attributes, is_accessor: bool) -> Self {
        Self {
            key,
            attributes,
            is_accessor,
        }
    }
}

const _: () = assert!(size_of::<KeyEntry>() == size_of::<(PropertyKey, Attributes)>());

/// The position of a key among a few.
#[inline]
fn search(keys: &[KeyEntry], key: &PropertyKey) -> Option<usize> {
    let mut keys = keys.iter();
    match key {
        // The usual case, which is one comparison of addresses each.
        PropertyKey::String(key) => {
            keys.position(|entry| matches!(&entry.key, PropertyKey::String(own) if own == key))
        }
        key => keys.position(|entry| entry.key == *key),
    }
}

/// The keys and attributes that objects share.
#[derive(Debug, Default)]
#[repr(align(8))]
pub(crate) struct Shape {
    keys: Vec<KeyEntry>,
    /// Whether one is a Symbol, an accessor, or has other attributes than what an assignment adds.
    /// All others are plain data.
    is_special: bool,
    /// Positions in `keys`, once there are too many to search.
    index: OnceCell<Index>,
    next: RefCell<FxHashMap<KeyEntry, &'static Self>>,
    /// The one that this is one of the `next` of, so what it is without its last key.
    before: Option<&'static Self>,
    /// The one of `next` that was used last, which is often the one needed.
    latest: Cell<Option<&'static Self>>,
    /// How many of `next` came of keys that may be data.
    from_data: Cell<usize>,
    /// The shape of such objects once they are frozen, if something froze one.
    frozen: Cell<Option<&'static Self>>,
    /// How often its only object can get another one, if it was made for one object. See
    /// [`Properties::share_keys`].
    shares_left: Option<u8>,
}

thread_local! {
    /// The shape without properties, once something asked for it.
    static EMPTY: Cell<Option<&'static Shape>> = const { Cell::new(None) };
    static SHAPES: Cell<usize> = const { Cell::new(0) };
    /// How many keys the shapes have that were made for one object.
    static SINGLE: Cell<usize> = const { Cell::new(0) };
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
            .get_or_init(|| index(self.keys.iter().map(|entry| &entry.key)))
            .get(key)
            .copied()
    }

    pub(crate) fn len(&self) -> usize {
        self.keys.len()
    }

    /// The keys, attributes, and accessor bits in creation order. None is an array index.
    pub(crate) fn entries(&self) -> &[KeyEntry] {
        &self.keys
    }

    /// The shape of an object without properties, once objects share their keys.
    #[inline]
    pub(crate) fn start() -> Option<&'static Self> {
        heap::is_started().then(Self::empty)
    }

    /// The shape that objects of this one got last, if that was by adding data under a name.
    #[inline]
    pub(crate) fn expected(&self) -> Option<&'static Self> {
        self.latest.get().filter(|it| !it.is_special)
    }

    /// The shape with one more data property, unless it isn't worth sharing.
    pub(crate) fn with(
        &'static self,
        key: &PropertyKey,
        attributes: Attributes,
    ) -> Option<&'static Self> {
        self.next(key, attributes, false, false)
    }

    /// The shape with one more property (data or accessor), unless it isn't worth sharing.
    pub(crate) fn with_slot(
        &'static self,
        key: &PropertyKey,
        attributes: Attributes,
        is_accessor: bool,
    ) -> Option<&'static Self> {
        self.next(key, attributes, is_accessor, false)
    }

    /// [`with`](Self::with) a key that is in the program's code, so there are only so many.
    pub(crate) fn with_fixed(
        &'static self,
        key: &PropertyKey,
        attributes: Attributes,
    ) -> Option<&'static Self> {
        self.next(key, attributes, false, true)
    }

    /// The shape with these keys, which are in the program's code, all with plain values. `None`
    /// if one is an array index or there twice, or if objects don't share their keys yet.
    pub(crate) fn of(keys: &[PropertyKey]) -> Option<&'static Self> {
        Self::of_keys(keys, true)
    }

    /// The shape of the objects that one literal in the program's code makes: [`of`](Self::of), but
    /// with more keys than shapes otherwise have that is another one each time.
    pub(crate) fn of_literal(keys: &[PropertyKey]) -> Option<&'static Self> {
        if !(MAX_SHAPED + 1..=MAX_LITERAL).contains(&keys.len()) {
            return Self::of(keys);
        }
        let is_index = |key: &PropertyKey| matches!(key, PropertyKey::Index(_));
        let index = index(keys.iter());
        let is_shared = heap::is_started()
            && SHAPES.get() < MAX_ALL_SHAPES
            && index.len() == keys.len()
            && !keys.iter().any(is_index);
        if !is_shared {
            return None;
        }
        SHAPES.set(SHAPES.get() + 1);
        let keys = keys
            .iter()
            .map(|key| KeyEntry::new(key.clone(), Attributes::ALL, false));
        Some(lasting::keep(Self {
            keys: keys.collect(),
            index: index.into(),
            ..Self::default()
        }))
    }

    /// [`of`](Self::of). Whether the keys are in the program's code is `is_fixed`.
    pub(crate) fn of_keys(keys: &[PropertyKey], is_fixed: bool) -> Option<&'static Self> {
        if !heap::is_started() {
            return None;
        }
        let mut shape = Self::empty();
        for key in keys {
            if shape.position(key).is_some() {
                return None;
            }
            shape = shape.next(key, Attributes::ALL, false, is_fixed)?;
        }
        Some(shape)
    }

    fn next(
        &'static self,
        key: &PropertyKey,
        attributes: Attributes,
        is_accessor: bool,
        is_fixed: bool,
    ) -> Option<&'static Self> {
        if matches!(key, PropertyKey::Index(_)) {
            return None;
        }
        if let Some(shape) = self.latest.get()
            && matches!(
                shape.keys.last(),
                Some(own) if own.key == *key && own.attributes == attributes && own.is_accessor == is_accessor
            )
        {
            return Some(shape);
        }
        let mut next = self.next.borrow_mut();
        let entry = KeyEntry::new(key.clone(), attributes, is_accessor);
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
            is_special: self.is_special
                || is_accessor
                || attributes != Attributes::ALL
                || !matches!(key, PropertyKey::String(_)),
            before: Some(self),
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
        let shape = keys.try_fold(Self::empty(), |shape, entry| {
            shape.with_slot(
                &entry.key,
                restricted(entry.attributes, frozen),
                entry.is_accessor,
            )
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
    pub(crate) fn likely_more(&self) -> usize {
        std::iter::successors(self.latest.get(), |shape| shape.latest.get())
            .take(MAX_SEARCH)
            .count()
    }
}

/// The enumerable keys of a shape that are Strings.
#[derive(Debug)]
pub(crate) struct Names(std::slice::Iter<'static, KeyEntry>);

impl Iterator for Names {
    type Item = JsString;

    #[inline]
    fn next(&mut self) -> Option<JsString> {
        self.0.find_map(|entry| match &entry.key {
            PropertyKey::String(name) if entry.attributes.enumerable => Some(name.text()),
            _ => None,
        })
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, self.0.size_hint().1)
    }
}

/// Where the properties go that a literal adds to objects of one shape.
#[derive(Debug)]
pub(crate) struct Extended {
    before: &'static Shape,
    /// What the objects have then.
    shape: &'static Shape,
    /// In the order of the literal. One past those there are by then is a new one.
    positions: Box<[u32]>,
}

impl Extended {
    /// Where these keys went in an object that had the shape `before`, and then `shape`.
    pub(crate) fn find(
        before: &'static Shape,
        shape: &'static Shape,
        keys: &[PropertyKey],
    ) -> Option<Self> {
        let positions = keys
            .iter()
            .map(|key| u32::try_from(shape.position(key)?).ok());
        Some(Self {
            before,
            shape,
            positions: positions.collect::<Option<_>>()?,
        })
    }

    #[inline]
    pub(crate) fn is_of(&self, before: &'static Shape) -> bool {
        std::ptr::eq(self.before, before)
    }
}

/// How many ways to spread one object after another are remembered. A power of two.
const MERGED: usize = 128;
/// How many are found in all, as they live as long as the thread.
const MOST_MERGED: usize = 1 << 12;

/// Where the properties of objects of one shape go that are spread after others.
struct Merged {
    source: &'static Shape,
    extended: Extended,
}

thread_local! {
    static KNOWN: [Cell<Option<&'static Merged>>; MERGED] =
        const { [const { Cell::new(None) }; MERGED] };
    static FOUND: Cell<usize> = const { Cell::new(0) };
}

/// The place in `KNOWN` for a spread of objects of the shape `source`.
#[inline]
fn merged_place(before: &'static Shape, source: &'static Shape) -> usize {
    let (before, source) = (Layout::of(before).number(), Layout::of(source).number());
    let mixed = (before >> 4) ^ (source >> 4).wrapping_mul(5);
    (mixed ^ (mixed >> 7)) % MERGED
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

    /// The address of the shape, if it is that of one.
    pub(crate) fn shape_address(self) -> Option<usize> {
        let address = self.0.get();
        address.is_multiple_of(2).then_some(address)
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
#[repr(align(8))]
struct OwnKeys {
    keys: Vec<KeyEntry>,
    /// Positions in `keys`, once there are too many to search.
    index: Option<Index>,
    /// Where they are, once an access asked. Changing them clears it.
    layout: Cell<Option<Layout>>,
    /// How many accesses looked for a property since they changed.
    reads: Cell<u32>,
    /// How often [`Properties::share_keys`] may still make a shape of them.
    shares_left: u8,
}

impl OwnKeys {
    fn new(keys: Vec<KeyEntry>, shares_left: u8) -> Self {
        Self {
            reads: Cell::new(0),
            shares_left,
            index: (keys.len() > MAX_SEARCH).then(|| index(keys.iter().map(|entry| &entry.key))),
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

    fn push(&mut self, key: PropertyKey, attributes: Attributes, is_accessor: bool) {
        if let Some(index) = &mut self.index {
            index.insert(key.clone(), self.keys.len());
        }
        self.keys.push(KeyEntry::new(key, attributes, is_accessor));
        if self.index.is_none() && self.keys.len() > MAX_SEARCH {
            self.index = Some(index(self.keys.iter().map(|entry| &entry.key)));
        }
    }

    fn remove(&mut self, position: usize) {
        let entry = self.keys.remove(position);
        if let Some(index) = &mut self.index {
            index.remove(&entry.key);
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
        #[cold]
        #[inline(never)]
        fn of_realm() -> Properties {
            Properties {
                keys: Keys::own(Box::new(OwnKeys::new(Vec::new(), MAX_SHARES)), false),
                slots: ThinVec::new(),
            }
        }

        if heap::is_started() {
            return Self::default();
        }
        of_realm()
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

    /// Empty slot storage tagged with `shape`, used before attaching inline slot storage.
    #[inline]
    pub(crate) fn with_shape_empty(shape: &'static Shape) -> Self {
        Self {
            keys: Keys::shared(shape, false),
            slots: ThinVec::new(),
        }
    }

    /// Attaches caller-owned inline storage to empty properties with no existing capacity.
    ///
    /// # Safety
    ///
    /// `start` must remain valid, aligned, and exclusively owned by this `Properties` until
    /// spilled or dropped. The first `len` slots must be initialized.
    #[inline]
    pub(crate) unsafe fn attach_inline(
        &mut self,
        start: NonNull<Slot>,
        len: usize,
        capacity: usize,
    ) {
        debug_assert!(self.slots.is_empty() && self.slots.capacity() == 0);
        // SAFETY: caller guarantees inline storage validity and initialization.
        self.slots = unsafe { ThinVec::inline(start, len, capacity) };
    }

    /// Appends data values matching `shape` into already-attached storage, then assigns `shape`.
    #[inline]
    pub(crate) fn push_values_for_shape(
        &mut self,
        shape: &'static Shape,
        values: impl Iterator<Item = Value>,
    ) {
        for value in values {
            self.slots.push(Slot::Data(value));
        }
        debug_assert_eq!(self.slots.len(), shape.len());
        self.keys.replace(Keys::shared(shape, false));
    }

    /// Populates empty properties with `shape` and `values`, staying inline when they fit.
    #[inline]
    pub(crate) fn fill_shape<const N: usize>(&mut self, shape: &'static Shape, values: [Value; N]) {
        debug_assert!(self.slots.is_empty());
        debug_assert_eq!(shape.len(), N);
        if self.slots.capacity() < N {
            self.slots.reserve_exact(N);
        }
        self.slots.push_all(values.map(Slot::Data));
        self.keys.replace(Keys::shared(shape, false));
    }

    /// The same with room for those that such objects are likely to get.
    #[inline]
    pub(crate) fn starting<const N: usize>(shape: &'static Shape, values: [Value; N]) -> Self {
        debug_assert_eq!(shape.len(), N);
        let mut slots = ThinVec::from(Vec::with_capacity(N + shape.likely_more()));
        slots.push_all(values.map(Slot::Data));
        Self {
            keys: Keys::shared(shape, false),
            slots,
        }
    }

    /// How many slots there is currently room for (inline or heap).
    #[inline]
    pub(crate) const fn capacity(&self) -> usize {
        self.slots.capacity()
    }

    /// Whether the slots live in inline object storage.
    #[cfg(test)]
    #[inline]
    pub(crate) const fn is_inline(&self) -> bool {
        self.slots.is_inline()
    }

    /// Moves any inline slots to the heap so the owning `Slots::Ordinary` can be overwritten or
    /// `Properties` can be moved out of the object.
    #[inline]
    pub(crate) fn spill_inline(&mut self) {
        self.slots.spill_inline();
    }

    /// Whether there is one property only, one that can be assigned and holds a Number.
    pub(crate) fn is_one_writable_number(&self) -> bool {
        matches!(&*self.slots, [Slot::Data(Value::Number(_))]) && self.is_writable(0)
    }

    /// Whether the property `key` is enumerable, if there is one.
    pub(crate) fn is_enumerable(&self, key: &PropertyKey) -> Option<bool> {
        let position = self.position(key)?;
        Some(self.entries()[position].attributes.enumerable)
    }

    /// The enumerable keys that are Strings, in the order of `Reflect.ownKeys`. `None` if any is an
    /// array index, as those come first.
    #[inline]
    pub(crate) fn enumerable_names<T>(&self, of: impl Fn(JsString) -> T) -> Option<Vec<T>> {
        let entries = self.entries();
        let mut names = Vec::with_capacity(entries.len());
        for entry in entries {
            match &entry.key {
                PropertyKey::Index(_) => return None,
                PropertyKey::String(name) if entry.attributes.enumerable => {
                    names.push(of(name.text()));
                }
                PropertyKey::String(_) | PropertyKey::Symbol(_) => {}
            }
        }
        Some(names)
    }

    /// The same names one after the other, if the object has its keys from a shape.
    #[inline]
    pub(crate) fn shared_names(&self) -> Option<Names> {
        let Either::Shared(shape) = self.keys.get() else {
            return None;
        };
        let is_index = |entry: &KeyEntry| matches!(entry.key, PropertyKey::Index(_));
        (!shape.keys.iter().any(is_index)).then(|| Names(shape.keys.iter()))
    }

    /// How many enumerable keys are Strings or array indices.
    pub(crate) fn count_enumerable_names(&self) -> Option<u32> {
        let entries = self.entries().iter();
        let names = entries.filter(|entry| entry.attributes.enumerable && !entry.key.is_symbol());
        u32::try_from(names.count()).ok()
    }

    /// Whether there are few properties and no key is a Symbol.
    pub(crate) fn has_no_symbols(&self) -> bool {
        let entries = self.entries();
        entries.len() <= 2 * MAX_SEARCH && !entries.iter().any(|entry| entry.key.is_symbol())
    }

    /// Whether a property is enumerable and has a String as its key.
    pub(crate) fn has_enumerable(&self) -> bool {
        let mut entries = self.entries().iter();
        entries.any(|entry| entry.attributes.enumerable && !entry.key.is_symbol())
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

    pub(crate) fn entries(&self) -> &[KeyEntry] {
        match self.keys.get() {
            Either::Shared(shape) => &shape.keys,
            Either::Own(own) => &own.keys,
        }
    }

    pub(crate) fn get(&self, key: &PropertyKey) -> Option<Property> {
        let position = self.position(key)?;
        Some(self.slots[position].to_property(self.entries()[position].attributes))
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
        let is_plain = |(entry, slot): (&KeyEntry, &Slot)| {
            matches!((&entry.key, slot), (PropertyKey::String(_), Slot::Data(_)))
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

    /// The same if the object shares its keys and `shape` is the address of its shape, which has a
    /// key at that position. One comparison is all this takes.
    ///
    /// # Safety
    ///
    /// If `shape` is the address of a [`Shape`], that has to have more than `position` keys.
    #[inline]
    pub(crate) unsafe fn slot_in(&self, shape: usize, position: usize) -> Option<&Slot> {
        if self.keys.shared_address() != shape {
            return None;
        }
        debug_assert!(position < self.slots.len(), "as many as the shape has keys");
        // SAFETY: there is a slot for each key of the shape, and the caller knows of the shape.
        Some(unsafe { self.slots.get_unchecked(position) })
    }

    /// Whether `shape` is the address of the object's shape.
    #[inline]
    pub(crate) fn is_in(&self, shape: usize) -> bool {
        self.keys.shared_address() == shape
    }

    /// All slots if the object shares its keys and `shape` is the address of its shape.
    #[inline]
    pub(crate) fn slots_in(&self, shape: usize) -> Option<&[Slot]> {
        if self.keys.shared_address() != shape {
            return None;
        }
        Some(&self.slots)
    }

    /// Returns the shared shape if all properties are plain data String properties.
    #[inline]
    pub(crate) fn plain_copy_shape(&self) -> Option<&'static Shape> {
        self.shape().filter(|it| !it.is_special)
    }

    /// Copies plain data properties from `source` into empty `self`, keeping inline storage when
    /// possible.
    #[inline]
    pub(crate) fn copy_from_plain(&mut self, shape: &'static Shape, source: &Self) {
        debug_assert!(self.slots.is_empty());
        debug_assert_eq!(shape.len(), source.len());
        let needed = source.len();
        if needed > self.slots.capacity() {
            self.slots.reserve_exact(needed + shape.likely_more());
        }
        for slot in &*source.slots {
            let Slot::Data(value) = slot else {
                unreachable!("plain shape has only data properties");
            };
            self.slots.push(Slot::Data(value.clone()));
        }
        self.keys.replace(Keys::shared(shape, false));
    }

    /// Copies the properties of an object that is spread after these, if what they become is
    /// remembered. Returns what those held that were there.
    pub(crate) fn merge(&mut self, from: &Self) -> Option<Vec<Value>> {
        let (before, source) = (self.shape()?, from.shape()?);
        let known = KNOWN.with(|known| known[merged_place(before, source)].get())?;
        if !known.extended.is_of(before) || !std::ptr::eq(known.source, source) {
            return None;
        }
        let mut values = Vec::with_capacity(source.len());
        values.extend(from.values().cloned());
        if values.len() != source.len() {
            return None;
        }
        self.extend(&known.extended, &mut values);
        Some(values)
    }

    /// Remembers what a spread of an object of the shape `source` did to one that had the shape
    /// `before`, and has these now.
    pub(crate) fn remember_merged(&self, before: &'static Shape, source: &'static Shape) {
        let found = FOUND.get();
        if source.is_special || found >= MOST_MERGED {
            return;
        }
        let keys: Vec<PropertyKey> = source.keys.iter().map(|entry| entry.key.clone()).collect();
        if let Some(shape) = self.shape()
            && let Some(extended) = Extended::find(before, shape, &keys)
        {
            FOUND.set(found + 1);
            let merged = lasting::keep(Merged { source, extended });
            KNOWN.with(|known| known[merged_place(before, source)].set(Some(merged)));
        }
    }

    /// The values of those that are data.
    pub(crate) fn values(&self) -> impl Iterator<Item = &Value> {
        self.slots.iter().filter_map(|slot| match slot {
            Slot::Data(value) => Some(value),
            Slot::Accessor(_) => None,
        })
    }

    /// Adds the properties of a literal to an object of the shape that `known` is of. Leaves what
    /// those held that were there in `values`.
    #[inline]
    pub(crate) fn extend(&mut self, known: &Extended, values: &mut [Value]) {
        let more = known.shape.len() - self.slots.len();
        if self.slots.capacity() - self.slots.len() < more {
            self.make_room(more + known.shape.likely_more());
        }
        for (value, position) in values.iter_mut().zip(&known.positions) {
            match self.slots.get_mut(*position as usize) {
                Some(Slot::Data(own)) => std::mem::swap(own, value),
                Some(own) => *own = Slot::Data(std::mem::take(value)),
                None => self.slots.push(Slot::Data(std::mem::take(value))),
            }
        }
        self.keys = Keys::shared(known.shape, true);
        debug_assert_eq!(self.slots.len(), known.shape.len());
    }

    /// Whether the property at a position can be assigned.
    pub(crate) fn is_writable(&self, position: usize) -> bool {
        self.entries()[position].attributes.writable
    }

    /// Whether the property at a position is an accessor property.
    #[inline]
    pub(crate) fn is_accessor(&self, position: usize) -> bool {
        self.entries()[position].is_accessor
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
        if !self.entries()[position].attributes.writable {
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

    /// Replaces them with others of the same object.
    pub(crate) fn replace(&mut self, new: Self) {
        self.keys.replace(new.keys);
        self.slots = new.slots;
    }

    /// Whether the object may have something else under some of the keys than what is here, so that
    /// no access may find it by the object's shape alone.
    pub(crate) fn set_apart(&mut self, is_apart: bool) {
        self.keys.set_apart(is_apart);
    }

    /// Before an access looks for a property: whether [`share_keys`](Self::share_keys) is due.
    #[inline]
    pub(crate) fn note_read(&self) -> bool {
        let Either::Own(own) = self.keys.get() else {
            return false;
        };
        if own.shares_left == 0 {
            return false;
        }
        own.reads.set(own.reads.get().saturating_add(1));
        own.reads.get() >= MIN_READS << MAX_SHARES.saturating_sub(own.shares_left)
    }

    /// Has the object, which the program's code reads a property of, use a shape in place of keys of
    /// its own, as accesses find properties faster then. The shape is never freed, so this happens
    /// only a few times, to objects of the realm and those with many keys.
    pub(crate) fn share_keys(&mut self) {
        let is_changed = self.keys.flag();
        let Some(own) = self.keys.own_mut() else {
            return;
        };
        let all = SINGLE.get() + own.keys.len();
        let shares_left = std::mem::take(&mut own.shares_left).checked_sub(1);
        if shares_left.is_none() || own.keys.len() > MAX_LITERAL || all > MAX_SINGLE {
            return;
        }
        SINGLE.set(all);
        let keys = std::mem::take(&mut own.keys);
        let is_special = keys.iter().any(|entry| {
            entry.is_accessor
                || entry.attributes != Attributes::ALL
                || !matches!(entry.key, PropertyKey::String(_))
        });
        let shape = lasting::keep(Shape {
            keys,
            is_special,
            index: own.index.take().map_or_else(OnceCell::new, OnceCell::from),
            shares_left,
            ..Shape::default()
        });
        self.keys.replace(Keys::shared(shape, is_changed));
    }

    /// The keys to change, which from now on the object has for itself.
    fn own_keys(&mut self) -> &mut OwnKeys {
        if let Either::Shared(shape) = self.keys.get() {
            // One with fewer keys was changed in another way than by adding some, which can happen
            // to any number of objects.
            let is_large = shape.len() >= MAX_SHAPED;
            let shares = shape.shares_left;
            let shares = shares.unwrap_or(if is_large { MAX_SHARES } else { 0 });
            let own = Box::new(OwnKeys::new(shape.keys.clone(), shares));
            self.keys.replace(Keys::own(own, self.keys.flag()));
        }
        let Some(own) = self.keys.own_mut() else {
            unreachable!("replaced above");
        };
        own.layout.set(None);
        own.reads.set(0);
        own
    }

    /// Adds or replaces a property. Returns what it held.
    pub(crate) fn insert(&mut self, key: &PropertyKey, property: Property) -> Option<Slot> {
        let Property { value, attributes } = property;
        let is_accessor = matches!(value, PropertyValue::Accessor(..));
        self.keys.set_flag();
        if let Some(position) = self.position(key) {
            let entry = &self.entries()[position];
            if entry.attributes != attributes || entry.is_accessor != is_accessor {
                let own = &mut self.own_keys().keys[position];
                own.attributes = attributes;
                own.is_accessor = is_accessor;
            }
            return Some(std::mem::replace(&mut self.slots[position], value.into()));
        }
        self.append(key, attributes, value.into());
        None
    }

    /// Adds a property that isn't there.
    pub(crate) fn append(&mut self, key: &PropertyKey, attributes: Attributes, slot: Slot) {
        let is_accessor = matches!(slot, Slot::Accessor(_));
        self.keys.set_flag();
        let next = match self.keys.get() {
            Either::Shared(shape) => shape.with_slot(key, attributes, is_accessor),
            Either::Own(_) => None,
        };
        match next {
            Some(shape) => self.keys.replace(Keys::shared(shape, true)),
            None => self.own_keys().push(key.clone(), attributes, is_accessor),
        }
        self.push(slot);
    }

    /// Adds the property that `shape` has in addition to the present one.
    #[inline]
    pub(crate) fn add(&mut self, shape: &'static Shape, value: Value) {
        self.keys.set_flag();
        self.keys.replace(Keys::shared(shape, true));
        self.push(Slot::Data(value));
    }

    /// Adds the properties that `shape` has in addition to the present ones.
    #[inline]
    pub(crate) fn add_all<const N: usize>(&mut self, shape: &'static Shape, values: [Value; N]) {
        self.keys.replace(Keys::shared(shape, true));
        if self.slots.capacity() - self.slots.len() < N {
            self.make_room(N + shape.likely_more());
        }
        self.slots.push_all(values.map(Slot::Data));
        debug_assert_eq!(self.slots.len(), shape.len());
    }

    /// Makes room for the values of `more` properties.
    #[inline]
    fn make_room(&mut self, more: usize) {
        let additional = if self.slots.capacity() == 0 {
            more
        } else {
            // At least doubling keeps adding properties linear.
            more.max(self.slots.len())
        };
        self.slots.reserve_exact(additional);
    }

    #[inline(never)]
    fn make_room_in(&mut self, shape: &Shape) {
        self.make_room(1 + shape.likely_more());
    }

    /// Adds what the last of the keys holds.
    #[inline]
    fn push(&mut self, slot: Slot) {
        if self.slots.len() == self.slots.capacity()
            && let Either::Shared(shape) = self.keys.get()
        {
            self.make_room_in(shape);
        }
        self.slots.push(slot);
        debug_assert_eq!(self.slots.len(), self.entries().len());
    }

    /// Removes a property. Returns what it held.
    pub(crate) fn remove(&mut self, key: &PropertyKey) -> Option<Slot> {
        let position = self.position(key)?;
        self.keys.set_flag();
        if position + 1 == self.len()
            && let Either::Shared(shape) = self.keys.get()
            && let Some(before) = shape.before
        {
            self.keys.replace(Keys::shared(before, true));
        } else {
            self.own_keys().remove(position);
        }
        Some(self.slots.remove(position))
    }

    /// Whether all are as freezing, or else sealing, leaves them.
    pub(crate) fn is_restricted(&self, frozen: bool) -> bool {
        let mut entries = self.entries().iter();
        entries.all(|entry| entry.attributes == restricted(entry.attributes, frozen))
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
            self.keys.replace(Keys::shared(shape, true));
            return;
        }
        for entry in &mut self.own_keys().keys {
            entry.attributes = restricted(entry.attributes, frozen);
        }
    }

    /// `OrdinaryOwnPropertyKeys`: array indices ascending, then strings and then symbols in
    /// creation order.
    pub(crate) fn keys(&self) -> Vec<PropertyKey> {
        in_order(
            self.entries()
                .iter()
                .map(|entry| entry.key.clone())
                .collect(),
        )
    }

    /// Those of enumerable properties, without symbols.
    pub(crate) fn enumerable_keys(&self) -> Vec<PropertyKey> {
        let entries = self.entries().iter();
        let entries = entries.filter(|entry| entry.attributes.enumerable && !entry.key.is_symbol());
        in_order(entries.map(|entry| entry.key.clone()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::{Either, KeyEntry, MAX_SHARES, MIN_READS, Properties, Slot};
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
    fn keys_of_one_object_become_a_shape_a_few_times() {
        for count in [3, 70] {
            let mut all: Vec<String> = (0..count).map(|index| format!("k{index}")).collect();
            let keys = all
                .iter()
                .map(|key| KeyEntry::new(key.as_str().into(), Attributes::ALL, false));
            let mut properties = Properties {
                keys: super::Keys::own(
                    Box::new(super::OwnKeys::new(keys.collect(), MAX_SHARES)),
                    false,
                ),
                slots: all
                    .iter()
                    .map(|key| Slot::Data(Value::String(key.as_str().into())))
                    .collect::<Vec<_>>()
                    .into(),
            };
            properties.share_keys();
            assert!(properties.layout().shape_address().is_some());
            assert_eq!(names(&properties), all);

            for time in 1..=MAX_SHARES {
                let attributes = Attributes {
                    writable: time % 2 == 0,
                    ..Attributes::ALL
                };
                insert(&mut properties, "k1", attributes);
                let is_last = time == MAX_SHARES;
                let reads = MIN_READS << time;
                assert!((1..reads).all(|_| !properties.note_read()));
                assert_eq!(properties.note_read(), !is_last);
                properties.share_keys();
                assert_eq!(properties.layout().shape_address().is_none(), is_last);
                assert_eq!(names(&properties), all);
            }
            properties.remove(&"k1".into());
            all.retain(|key| key != "k1");
            assert_eq!(names(&properties), all);
        }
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
    fn accessor_bit_transitions_shape_and_layout() {
        let accessor_attrs = Attributes {
            writable: false,
            ..Attributes::ALL
        };
        let mut data_obj = Properties::default();
        data_obj.insert(
            &"prop".into(),
            Property::data(Value::Undefined, accessor_attrs),
        );
        let data_layout = data_obj.layout();
        assert!(!data_obj.is_accessor(0));

        let mut acc_obj = Properties::default();
        acc_obj.insert(
            &"prop".into(),
            Property {
                value: PropertyValue::Accessor(Value::Undefined, Value::Undefined),
                attributes: accessor_attrs,
            },
        );
        assert!(acc_obj.is_accessor(0));
        assert_ne!(acc_obj.layout(), data_layout);
        assert!(acc_obj.plain_copy_shape().is_none());

        // Converting a data property to an accessor with identical attributes changes layout.
        data_obj.insert(
            &"prop".into(),
            Property {
                value: PropertyValue::Accessor(Value::Undefined, Value::Undefined),
                attributes: accessor_attrs,
            },
        );
        assert!(data_obj.is_accessor(0));
        assert_ne!(data_obj.layout(), data_layout);

        // Converting back to data clears the accessor bit and changes layout again.
        let acc_layout = data_obj.layout();
        data_obj.insert(
            &"prop".into(),
            Property::data(Value::Undefined, accessor_attrs),
        );
        assert!(!data_obj.is_accessor(0));
        assert_ne!(data_obj.layout(), acc_layout);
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
    fn an_object_without_its_last_property_is_like_one_that_never_had_it() {
        let mut properties = with(&["a", "b", "c"]);
        assert!(properties.remove(&"c".into()).is_some());
        assert_eq!(shape(&properties), shape(&with(&["a", "b"])));
        assert!(properties.is_changed());
        insert(&mut properties, "d", Attributes::ALL);
        assert_eq!(names(&properties), ["a", "b", "d"]);
        assert_eq!(shape(&properties), shape(&with(&["a", "b", "d"])));
        properties.remove(&"a".into());
        assert_eq!(names(&properties), ["b", "d"]);
        assert_eq!(shape(&properties), None);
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
