//! The entries of a `Map` or `Set`, in insertion order.
//!
//! `Map` and `Set` objects keep any values in one. For those that the compiler follows everywhere
//! it makes a struct like it does for lists (`list.rs`), whose keys and values have Rust types.

use std::{
    cell::{Cell, RefCell},
    mem,
};

use crate::{
    Completion, Value, heap,
    instance::{Instance, Links, Nullable},
    list::{ListElement, OptionalBoolean, OptionalNumber, OptionalString},
    mixed::Mixed,
    operations::iterate,
    record::Name,
    same_value_zero,
    tag::Tag,
    trace::{Trace, Tracer},
    value::length_to_number,
};

/// With no more entries than this, a key is searched among them all.
const MAX_SEARCH: usize = 8;

/// What tables can find entries by.
pub trait TableKey: ListElement {
    /// The same for keys that are equal by `SameValueZero`.
    fn hash(&self) -> u32;

    /// `SameValueZero`.
    fn is_same_key(&self, other: &Self) -> bool;

    /// The key that a table stores: +0 for -0.
    #[must_use]
    fn stored(self) -> Self {
        self
    }
}

/// What tables can store for a key.
pub trait TableValue: Clone + 'static {
    /// See [`ListElement::free_later`].
    fn free_later(self) {}
}

impl TableValue for () {}

impl<T: ListElement> TableValue for T {
    fn free_later(self) {
        ListElement::free_later(self);
    }
}

/// Mixes the bits of a hash, as the lowest ones choose the place.
#[inline]
#[expect(clippy::cast_possible_truncation, reason = "a hash has 32 bits")]
pub(crate) fn mix(bits: u64) -> u32 {
    // Multiplying only carries bits upwards, so both halves of the product are needed. The middle
    // bits alone put objects that were made one after another next to each other.
    let product = u128::from(bits) * 0x9e37_79b9_7f4a_7c15;
    (product >> 64) as u32 ^ product as u32
}

fn number_hash(number: f64) -> u32 {
    if number.is_nan() {
        return 4;
    }
    // -0 and +0 are the same key.
    let bits = (number + 0.0).to_bits();
    // Small integers only differ in the highest bits.
    mix(bits ^ bits >> 32)
}

impl TableKey for Value {
    #[inline]
    fn hash(&self) -> u32 {
        match self {
            Self::Object(value) => mix(value.address() as u64),
            key => key.other_hash(),
        }
    }

    #[inline]
    fn is_same_key(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Object(one), Self::Object(other)) => one.address() == other.address(),
            _ => same_value_zero(self, other),
        }
    }

    #[inline]
    fn stored(self) -> Self {
        match self {
            Self::Number(number) => Self::number(number.get() + 0.0),
            key => key,
        }
    }
}

impl Value {
    /// The hash of a key that is any value.
    fn other_hash(&self) -> u32 {
        match self {
            Self::Undefined => 0,
            Self::Null => 1,
            Self::Boolean(value) => 2 + u32::from(value.get()),
            Self::Number(value) => number_hash(value.get()),
            Self::String(value) => value.content_hash(),
            Self::Object(value) => mix(value.address() as u64),
            Self::Symbol(value) => std_hash(value),
            Self::BigInt(value) => std_hash(value),
        }
    }
}

fn std_hash(value: &impl std::hash::Hash) -> u32 {
    use std::hash::Hasher as _;

    let mut hasher = rustc_hash::FxHasher::default();
    value.hash(&mut hasher);
    mix(hasher.finish())
}

impl TableKey for OptionalNumber {
    #[inline]
    fn hash(&self) -> u32 {
        if self.is_undefined() {
            0
        } else {
            number_hash(self.number())
        }
    }

    #[inline]
    fn is_same_key(&self, other: &Self) -> bool {
        self == other || self.is_nan() && other.is_nan()
    }

    #[inline]
    fn stored(self) -> Self {
        if self.is_undefined() {
            self
        } else {
            (self.number() + 0.0).into()
        }
    }
}

impl TableKey for OptionalBoolean {
    #[inline]
    fn hash(&self) -> u32 {
        *self as u32
    }

    #[inline]
    fn is_same_key(&self, other: &Self) -> bool {
        self == other
    }
}

impl TableKey for OptionalString {
    #[inline]
    fn hash(&self) -> u32 {
        if self.is_undefined() {
            0
        } else {
            self.known_text().content_hash()
        }
    }

    #[inline]
    fn is_same_key(&self, other: &Self) -> bool {
        self == other
    }
}

impl<T: 'static> TableKey for Nullable<T> {
    #[inline]
    fn hash(&self) -> u32 {
        match self.object() {
            None => u32::from(self.is_null()),
            Some(instance) => mix(std::ptr::from_ref::<T>(instance).addr() as u64),
        }
    }

    #[inline]
    fn is_same_key(&self, other: &Self) -> bool {
        self == other
    }
}

impl<T: 'static> TableKey for Mixed<T> {
    #[inline]
    fn hash(&self) -> u32 {
        match self {
            Self::Text(text) => text.content_hash(),
            Self::Object(instance) => instance.as_nullable().hash(),
            _ => self.value().hash(),
        }
    }

    #[inline]
    fn is_same_key(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Text(_) | Self::Object(_), _) => self == other,
            _ => !other.is_object() && same_value_zero(&self.value(), &other.value()),
        }
    }

    #[inline]
    fn stored(self) -> Self {
        match self {
            Self::Number(number) => Self::from(number.get() + 0.0),
            other => other,
        }
    }
}

/// What a table stores for each key.
#[derive(Debug)]
struct Entry<K, V> {
    hash: u32,
    key: K,
    value: V,
}

/// Where an entry is, with its hash, so that others are passed over without reading them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Slot {
    hash: u32,
    /// The place in the list plus 1, or 0 if the slot is free.
    next: u32,
}

impl Slot {
    const FREE: Self = Self { hash: 0, next: 0 };

    #[expect(
        clippy::cast_possible_truncation,
        reason = "a table with that many entries doesn't fit in memory"
    )]
    const fn new(hash: u32, place: usize) -> Self {
        Self {
            hash,
            next: place as u32 + 1,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Entries<K, V> {
    /// In insertion order. Deleted entries stay as `None` until there are many.
    list: Vec<Option<Entry<K, V>>>,
    /// How many of them aren't deleted.
    count: usize,
    /// How many deleted ones `list` starts with, at least.
    first: usize,
    /// Once `list` is too long to search, a hash table of its entries that aren't deleted. Its
    /// size is a power of 2, and at least three eighths of it are free.
    index: Vec<Slot>,
    /// The deleted entries that were dropped each time, so that iterators can find their place.
    compactions: Vec<Vec<usize>>,
}

impl<K, V> Default for Entries<K, V> {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            count: 0,
            first: 0,
            index: Vec::new(),
            compactions: Vec::new(),
        }
    }
}

impl<K: TableKey, V> Entries<K, V> {
    /// The place of a key's entry.
    #[inline]
    fn find(&self, hash: u32, key: &K) -> Option<usize> {
        self.find_by(hash, |it| it.is_same_key(key))
    }

    /// The place of the entry with this hash whose key `is_same`.
    #[inline]
    fn find_by(&self, hash: u32, is_same: impl Fn(&K) -> bool) -> Option<usize> {
        let is_found = |entry: &Option<Entry<K, V>>| {
            entry
                .as_ref()
                .is_some_and(|it| it.hash == hash && is_same(&it.key))
        };
        if self.index.is_empty() {
            return self.list.iter().position(is_found);
        }
        let last = self.index.len() - 1;
        let mut at = hash as usize & last;
        loop {
            let slot = self.index[at];
            let place = (slot.next as usize).checked_sub(1)?;
            if slot.hash == hash && is_found(&self.list[place]) {
                return Some(place);
            }
            at = (at + 1) & last;
        }
    }

    /// Adds an entry for a key that has none.
    fn push(&mut self, entry: Entry<K, V>) {
        let hash = entry.hash;
        self.list.push(Some(entry));
        self.count += 1;
        let length = self.list.len();
        if length <= MAX_SEARCH {
            return;
        }
        if self.index.len() * 5 < self.count * 8 {
            self.build_index();
        } else {
            add_to_index(&mut self.index, Slot::new(hash, length - 1));
        }
    }

    /// Makes the index anew, if one is needed.
    fn build_index(&mut self) {
        self.index.clear();
        let length = self.list.len();
        if length <= MAX_SEARCH {
            return;
        }
        self.index
            .resize((self.count * 2).next_power_of_two(), Slot::FREE);
        for (place, entry) in self.list.iter().enumerate() {
            if let Some(entry) = entry {
                add_to_index(&mut self.index, Slot::new(entry.hash, place));
            }
        }
    }

    /// Takes a key's entry out.
    fn remove(&mut self, key: &K, is_iterated: bool) -> Option<Entry<K, V>> {
        let hash = key.hash();
        let place = self.find(hash, key)?;
        let entry = self.list[place].take();
        if !self.index.is_empty() {
            remove_from_index(&mut self.index, Slot::new(hash, place));
        }
        self.count -= 1;
        while self.first < self.list.len() && self.list[self.first].is_none() {
            self.first += 1;
        }
        if self.list.len() > 32 && self.count * 2 < self.list.len() {
            self.compact(is_iterated);
        }
        entry
    }

    /// The same entries without the deleted ones, with room for another.
    fn copied(&self) -> Self
    where
        V: Clone,
    {
        let mut list = Vec::with_capacity(self.count + 1);
        list.extend(self.list.iter().flatten().map(|it| {
            Some(Entry {
                hash: it.hash,
                key: it.key.clone(),
                value: it.value.clone(),
            })
        }));
        let mut copy = Self {
            count: self.count,
            list,
            ..Self::default()
        };
        if self.count == self.list.len() {
            copy.index.clone_from(&self.index);
        } else {
            copy.build_index();
        }
        copy
    }

    /// Finds the place of an iterator after compactions.
    #[cold]
    fn move_on(&self, position: &mut Position) {
        for deleted in self.compactions.iter().skip(position.compaction) {
            position.next -= deleted.partition_point(|&place| place < position.next);
        }
        position.compaction = self.compactions.len();
    }

    /// Drops the deleted entries. `is_iterated` is whether iterators have to know which.
    fn compact(&mut self, is_iterated: bool) {
        if is_iterated {
            let deleted = self.list.iter().enumerate();
            let deleted = deleted.filter(|(_, entry)| entry.is_none());
            self.compactions
                .push(deleted.map(|(place, _)| place).collect());
        } else {
            self.compactions.clear();
        }
        self.list.retain(Option::is_some);
        self.first = 0;
        self.build_index();
    }
}

impl<K: Name, V> Entries<K, V> {
    /// The value for a name.
    #[inline]
    pub(crate) fn named(&self, name: &K::Given) -> Option<&V> {
        self.named_at(usize::MAX, name)
    }

    /// The same for one that is likely to be at `place`.
    #[inline]
    pub(crate) fn named_at(&self, place: usize, name: &K::Given) -> Option<&V> {
        if let Some(Some(entry)) = self.list.get(place)
            && entry.key.is_for(name)
        {
            return Some(&entry.value);
        }
        let place = self.find_by(K::hash_of(name), |it| it.is_for(name))?;
        self.list[place].as_ref().map(|it| &it.value)
    }

    #[inline]
    pub(crate) fn named_mut_at(&mut self, place: usize, name: &K::Given) -> Option<&mut V> {
        let is_there = matches!(self.list.get(place), Some(Some(it)) if it.key.is_for(name));
        let place = if is_there {
            place
        } else {
            self.find_by(K::hash_of(name), |it| it.is_for(name))?
        };
        self.list[place].as_mut().map(|it| &mut it.value)
    }
}

impl<K, V> Entries<K, V> {
    /// The entries, in insertion order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.list.iter().flatten().map(|it| (&it.key, &it.value))
    }
}

fn add_to_index(index: &mut [Slot], slot: Slot) {
    let last = index.len() - 1;
    let mut at = slot.hash as usize & last;
    while index[at] != Slot::FREE {
        at = (at + 1) & last;
    }
    index[at] = slot;
}

/// Frees a slot, and moves those after it that are only there because it was taken.
fn remove_from_index(index: &mut [Slot], slot: Slot) {
    let last = index.len() - 1;
    let mut free = slot.hash as usize & last;
    while index[free] != slot {
        free = (free + 1) & last;
    }
    let mut at = free;
    loop {
        at = (at + 1) & last;
        let other = index[at];
        if other == Slot::FREE {
            break;
        }
        let distance = at.wrapping_sub(other.hash as usize) & last;
        if distance >= at.wrapping_sub(free) & last {
            index[free] = other;
            free = at;
        }
    }
    index[free] = Slot::FREE;
}

/// `[[MapData]]`, or `[[SetData]]` with `()` as values.
#[derive(Debug)]
pub struct Table<K: TableKey, V: TableValue> {
    pub(crate) entries: RefCell<Entries<K, V>>,
    /// Iterators in progress.
    iterators: Cell<u32>,
    /// Whether this is an object that inherits nothing, see `record.rs`.
    pub(crate) is_bare: bool,
}

impl<K: TableKey, V: TableValue> Default for Table<K, V> {
    fn default() -> Self {
        Self {
            entries: RefCell::default(),
            iterators: Cell::new(0),
            is_bare: false,
        }
    }
}

impl<K: TableKey, V: TableValue> Drop for Table<K, V> {
    #[inline]
    fn drop(&mut self) {
        // Long chains of them would overflow the stack.
        if (mem::needs_drop::<K>() || mem::needs_drop::<V>()) && heap::is_stack_deep() {
            for it in mem::take(&mut self.entries.get_mut().list)
                .into_iter()
                .flatten()
            {
                ListElement::free_later(it.key);
                TableValue::free_later(it.value);
            }
        }
    }
}

/// Where a table has a key, or would have it.
#[derive(Debug, Clone, Copy)]
pub struct Place {
    hash: u32,
    found: Option<usize>,
}

/// How far an iterator is.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Position {
    next: usize,
    compaction: usize,
}

impl<K: TableKey, V: TableValue> Table<K, V> {
    /// Another one with the same entries.
    pub(crate) fn copied(&self) -> Self {
        let mut copy = Self::default();
        *copy.entries.get_mut() = self.entries.borrow().copied();
        copy
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.entries.borrow().count
    }

    #[inline]
    pub(crate) fn get(&self, key: &K) -> Option<V> {
        let entries = self.entries.borrow();
        if entries.count == 0 {
            return None;
        }
        let place = entries.find(key.hash(), key)?;
        entries.list[place].as_ref().map(|it| it.value.clone())
    }

    #[inline]
    pub(crate) fn has(&self, key: &K) -> bool {
        let entries = self.entries.borrow();
        entries.count > 0 && entries.find(key.hash(), key).is_some()
    }

    #[inline]
    pub(crate) fn set(&self, key: K, value: V) {
        let hash = key.hash();
        let mut entries = self.entries.borrow_mut();
        let place = entries.find(hash, &key);
        if let Some(entry) = place.and_then(|place| entries.list[place].as_mut()) {
            let old = mem::replace(&mut entry.value, value);
            // Dropped once the table can be used again.
            drop(entries);
            drop(old);
            return;
        }
        let key = key.stored();
        entries.push(Entry { hash, key, value });
    }

    /// Where a key is.
    #[inline]
    pub(crate) fn place(&self, key: &K) -> Place {
        let hash = key.hash();
        let found = self.entries.borrow().find(hash, key);
        Place { hash, found }
    }

    /// The value there.
    #[inline]
    pub(crate) fn at(&self, place: Place) -> Option<V> {
        let entries = self.entries.borrow();
        entries.list[place.found?]
            .as_ref()
            .map(|it| it.value.clone())
    }

    /// Sets the value of a key that was at `place`. The table can have changed since.
    #[inline]
    pub(crate) fn set_at(&self, place: Place, key: &K, value: V) {
        let mut entries = self.entries.borrow_mut();
        let entry = place
            .found
            .and_then(|it| entries.list.get_mut(it)?.as_mut());
        if let Some(entry) = entry
            && entry.hash == place.hash
            && entry.key.is_same_key(key)
        {
            let old = mem::replace(&mut entry.value, value);
            // Dropped once the table can be used again.
            drop(entries);
            drop(old);
            return;
        }
        drop(entries);
        self.set(key.clone(), value);
    }

    #[inline]
    pub(crate) fn delete(&self, key: &K) -> bool {
        let is_iterated = self.iterators.get() > 0;
        let old = self.entries.borrow_mut().remove(key, is_iterated);
        old.is_some()
    }

    pub(crate) fn clear(&self) {
        let mut entries = self.entries.borrow_mut();
        let empty = entries.list.iter().map(|_| None).collect();
        let old = mem::replace(&mut entries.list, empty);
        entries.count = 0;
        entries.compact(self.iterators.get() > 0);
        drop(entries);
        drop(old);
    }

    /// Where an iterator starts, which has to end with [`Table::stop`].
    #[inline]
    pub(crate) fn start(&self) -> Position {
        let position = Position {
            next: 0,
            compaction: self.entries.borrow().compactions.len(),
        };
        self.fork(position)
    }

    /// The same for one that starts where another one is.
    pub(crate) fn fork(&self, position: Position) -> Position {
        self.iterators.set(self.iterators.get() + 1);
        position
    }

    #[inline]
    pub(crate) fn stop(&self) {
        self.iterators.set(self.iterators.get() - 1);
    }

    /// The next entry, which can be one that was added meanwhile.
    #[inline]
    pub(crate) fn step<T>(
        &self,
        position: &mut Position,
        read: impl FnOnce(&K, &V) -> T,
    ) -> Option<T> {
        let entries = self.entries.borrow();
        if position.compaction != entries.compactions.len() {
            entries.move_on(position);
        }
        position.next = position.next.max(entries.first);
        while let Some(entry) = entries.list.get(position.next) {
            position.next += 1;
            if let Some(it) = entry {
                return Some(read(&it.key, &it.value));
            }
        }
        None
    }

    /// The entries as they are now.
    pub(crate) fn entries(&self) -> Vec<(K, V)> {
        let entries = self.entries.borrow();
        let entries = entries.list.iter().flatten();
        entries
            .map(|it| (it.key.clone(), it.value.clone()))
            .collect()
    }
}

impl Trace for Entries<Value, Value> {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        for it in self.list.iter().flatten() {
            it.key.trace(tracer);
            it.value.trace(tracer);
        }
    }
}

impl Links<'_, '_> {
    /// Reports what a table refers to, or clears it. `entry` reports a key and a value.
    pub fn table<K: TableKey, V: TableValue>(
        &mut self,
        table: &Table<K, V>,
        mut entry: impl FnMut(&mut Self, &K, &V),
    ) {
        if self.is_visiting() {
            for it in table.entries.borrow().list.iter().flatten() {
                entry(self, &it.key, &it.value);
            }
        } else {
            // Dropped once the table can be used again.
            let _entries = table.entries.take();
        }
    }
}

/// A struct that the compiler makes for a kind of `Map` or `Set`.
pub trait Collection: Sized + 'static {
    /// The type of the keys.
    type Key: TableKey;

    /// That of the values, or `()` for a `Set`.
    type Value: TableValue;

    /// One with these entries.
    fn holding(table: Table<Self::Key, Self::Value>) -> Self;

    /// Its entries.
    fn table(&self) -> &Table<Self::Key, Self::Value>;

    /// Called once `collection` has another entry, for the collector.
    #[inline]
    fn has_added(_collection: &Instance<Self>, _is_newer: bool) {}

    /// Whether `key` or `value` was made after the collection, for the collector.
    #[inline]
    fn is_older_than(&self, _key: &Self::Key, _value: &Self::Value) -> bool {
        false
    }

    /// Where the literals of a kind of dictionary put the property that `name` names, or
    /// `usize::MAX`. It can be somewhere else by now.
    #[inline]
    fn place(_name: Tag) -> usize {
        usize::MAX
    }
}

/// What the module does with a `Map` or `Set`. The names differ from those of lists' methods, as
/// Rust can't tell that nothing is both.
impl<C: Collection> Instance<C> {
    /// One with these entries, of which the last with a key counts.
    pub fn with_entries(entries: impl IntoIterator<Item = (C::Key, C::Value)>) -> Self {
        let table = Table::default();
        for (key, value) in entries {
            table.set(key, value);
        }
        Self::new(C::holding(table))
    }

    /// `map.size`.
    #[inline]
    pub fn size(&self) -> f64 {
        length_to_number(self.table().len())
    }

    /// `map.has(key)`.
    #[inline]
    pub fn holds(&self, key: &C::Key) -> bool {
        self.table().has(key)
    }

    /// `map.set(key, value)`.
    #[inline]
    #[expect(clippy::return_self_not_must_use, reason = "programs can ignore it")]
    pub fn store(&self, key: C::Key, value: C::Value) -> Self {
        let is_newer = self.is_older_than(&key, &value);
        self.table().set(key, value);
        C::has_added(self, is_newer);
        self.clone()
    }

    /// Where a key is, for a program that reads and changes its value.
    #[inline]
    #[must_use]
    pub fn place_of(&self, key: &C::Key) -> Place {
        self.table().place(key)
    }

    /// `map.set(key, value)` for a key that was at `place`.
    #[inline]
    pub fn store_at(&self, place: Place, key: &C::Key, value: C::Value) {
        let is_newer = self.is_older_than(key, &value);
        self.table().set_at(place, key, value);
        C::has_added(self, is_newer);
    }

    /// `map.delete(key)`.
    #[inline]
    pub fn remove(&self, key: &C::Key) -> bool {
        self.table().delete(key)
    }

    /// `map.clear()`.
    pub fn remove_all(&self) {
        self.table().clear();
    }

    /// Goes through the entries. `read` takes what is needed of each.
    #[inline]
    pub fn entries<T, F: Fn(&C::Key, &C::Value) -> T>(self, read: F) -> TableIteration<C, F> {
        let position = self.table().start();
        TableIteration {
            collection: Some(self),
            position,
            read,
        }
    }

    /// `map.forEach(callback)`.
    #[inline]
    pub fn visit_entries<R>(
        &self,
        mut callback: impl FnMut(C::Value, C::Key) -> Completion<R>,
    ) -> Completion<()> {
        for (value, key) in self
            .clone()
            .entries(|key, value| (value.clone(), key.clone()))
        {
            callback(value, key)?;
        }
        Ok(())
    }
}

/// What the module does with a `Set`.
impl<C: Collection<Value = ()>> Instance<C> {
    /// `set.forEach(callback)`.
    #[inline]
    pub fn visit_elements<R>(
        &self,
        mut callback: impl FnMut(C::Key, C::Key) -> Completion<R>,
    ) -> Completion<()> {
        for key in self.clone().entries(|key, ()| key.clone()) {
            callback(key.clone(), key)?;
        }
        Ok(())
    }
}

/// What the module does with a `Map` or `Set`, or an instance of a class that extends one, that can
/// be `null` or `undefined`.
impl<C> Nullable<C> {
    /// The collection, for going through it with a `for`-`of` loop or a spread of the expression
    /// `name`.
    #[inline]
    pub fn iterated(self, name: &str) -> Completion<Instance<C>> {
        if !self.is_object() {
            return match iterate(&self.nullish(), name) {
                Err(error) => Err(error),
                Ok(_) => unreachable!("null and undefined aren't iterable"),
            };
        }
        Ok(self.known())
    }
}

impl<C: Collection<Value: ListElement>> Instance<C> {
    /// `map.get(key)`.
    #[inline]
    pub fn look_up(&self, key: &C::Key) -> C::Value {
        self.table().get(key).unwrap_or_default()
    }

    /// The same for one that is at `place`.
    #[inline]
    #[must_use]
    pub fn value_at(&self, place: Place) -> C::Value {
        self.table().at(place).unwrap_or_default()
    }
}

/// An iterator over a `Map` or `Set`.
pub struct TableIteration<C: Collection, F> {
    /// Nothing once it is done.
    collection: Option<Instance<C>>,
    position: Position,
    read: F,
}

impl<C: Collection, T, F: Fn(&C::Key, &C::Value) -> T> Iterator for TableIteration<C, F> {
    type Item = T;

    #[inline]
    fn next(&mut self) -> Option<T> {
        let collection = self.collection.as_ref()?;
        let next = collection.table().step(&mut self.position, &self.read);
        if next.is_none() {
            collection.table().stop();
            self.collection = None;
        }
        next
    }
}

impl<C: Collection, F> Drop for TableIteration<C, F> {
    #[inline]
    fn drop(&mut self) {
        if let Some(collection) = &self.collection {
            collection.table().stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::JsString;

    fn text(number: u32) -> OptionalString {
        JsString::from(format!("item-{number}")).into()
    }

    #[test]
    fn similar_keys_have_hashes_that_differ_in_the_lowest_bits() {
        let spread = |hash: &dyn Fn(u32) -> u32| {
            let places: HashSet<_> = (0..1024).map(|number| hash(number) & 1023).collect();
            places.len()
        };
        // Of random hashes, 647 on average.
        assert!(spread(&|number| OptionalNumber::from(f64::from(number)).hash()) > 550);
        assert!(spread(&|number| OptionalNumber::from(f64::from(number) * 1e6).hash()) > 550);
        assert!(spread(&|number| text(number).hash()) > 550);
        // Objects made one after another, in a small table.
        let places: HashSet<_> = (0..75_u64)
            .map(|place| mix(0x7f12_a460_0040 + place * 128) & 127)
            .collect();
        assert!(places.len() > 65);
        assert!(spread(&|number| JsString::from(number.to_string()).content_hash()) > 550);
    }

    #[test]
    fn finds_what_a_list_has_after_any_changes() {
        let table = Table::<OptionalString, OptionalNumber>::default();
        let mut expected: Vec<(u32, u32)> = Vec::new();
        let mut random = 1_u32;
        for step in 0..20_000 {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            // The number of keys grows, and shrinks again.
            let number = (random >> 8) % 200;
            let place = expected.iter().position(|it| it.0 == number);
            if random % 100 < if step / 1000 % 2 == 0 { 60 } else { 35 } {
                table.set(text(number), f64::from(step).into());
                match place {
                    Some(place) => expected[place].1 = step,
                    None => expected.push((number, step)),
                }
            } else {
                assert_eq!(table.delete(&text(number)), place.is_some());
                if let Some(place) = place {
                    expected.remove(place);
                }
            }
            assert_eq!(table.len(), expected.len());
            let other = random % 200;
            let value = expected
                .iter()
                .find(|it| it.0 == other)
                .map(|it| f64::from(it.1).into());
            assert_eq!(table.get(&text(other)), value);
        }
        let entries = expected.into_iter();
        let entries = entries.map(|(key, value)| (text(key), f64::from(value).into()));
        assert_eq!(table.entries(), entries.collect::<Vec<_>>());
    }
}
