//! `Map`, `Set`, `WeakMap`, `WeakSet`, `WeakRef` and `FinalizationRegistry`
//! (ECMA-262 §24, §26).

use std::{
    cell::{Cell, RefCell},
    hash::{Hash, Hasher},
    rc::Rc,
};

use rustc_hash::FxHashMap;

use crate::{
    Attributes, Call, Completion, Object, Symbol, Value,
    builtins::{Slots, callback, create_from_constructor, iterator, object::group_by},
    call, create_array_from_list, error, get_iterator, get_v, get_v_at, key,
    object::WeakObject,
    realm::{Intrinsics, intrinsics},
    same_value_zero, site, to_integer_or_infinity, to_number,
    trace::{Trace, Tracer},
};

/// A map's key: values equal by `SameValueZero`.
#[derive(Debug, Clone)]
#[repr(transparent)]
struct Key(Value);

impl Key {
    /// The value as a key, to look for.
    #[inline]
    fn of(value: &Value) -> &Self {
        // SAFETY: a key is laid out as the value it holds.
        unsafe { &*std::ptr::from_ref(value).cast() }
    }
}

impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        same_value_zero(&self.0, &other.0)
    }
}

impl Eq for Key {}

impl Hash for Key {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match &self.0 {
            Value::Undefined => state.write_u8(0),
            Value::Null => state.write_u8(1),
            Value::Boolean(value) => state.write_u8(2 + u8::from(value.get())),
            Value::Number(value) if value.get().is_nan() => state.write_u8(4),
            // -0 and +0 are the same key.
            Value::Number(value) => state.write_u64((value.get() + 0.0).to_bits()),
            Value::String(value) => value.hash(state),
            Value::Symbol(value) => value.hash(state),
            Value::BigInt(value) => value.hash(state),
            Value::Object(value) => state.write_usize(value.address()),
        }
    }
}

/// `[[MapData]]` or `[[SetData]]`. Iterators can outlive the borrow, so it is shared.
#[derive(Debug, Clone, Default)]
pub(crate) struct Table(Rc<Shared>);

#[derive(Debug, Default)]
struct Shared {
    entries: RefCell<Entries>,
    /// Iterators in progress.
    iterators: Cell<usize>,
}

/// With no more entries than this, a key is searched among them all.
const MAX_SEARCH: usize = 8;

#[derive(Debug, Default)]
struct Entries {
    /// In insertion order. Deleted entries stay as `None` until there are many.
    list: Vec<Option<(Key, Value)>>,
    /// How many of them aren't deleted.
    count: usize,
    /// Where they are, once `list` is too long to search.
    index: Option<FxHashMap<Key, usize>>,
    /// How many times deleted entries were dropped, so that iterators can find their place.
    compactions: Vec<Vec<usize>>,
}

impl Trace for Table {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        // An iterator in progress shares the entries.
        if Rc::strong_count(&self.0) == 1 {
            tracer.cell(&self.0.entries);
        }
    }
}

impl Trace for Entries {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        for (Key(key), value) in self.list.iter().flatten() {
            key.trace(tracer);
            value.trace(tracer);
        }
        for Key(key) in self.index.iter().flat_map(FxHashMap::keys) {
            key.trace(tracer);
        }
    }
}

impl Table {
    pub(crate) fn len(&self) -> usize {
        self.0.entries.borrow().count
    }

    fn get(&self, key: &Value) -> Option<Value> {
        let entries = self.0.entries.borrow();
        let index = entries.find(Key::of(key))?;
        entries.list[index].as_ref().map(|(_, value)| value.clone())
    }

    fn has(&self, key: &Value) -> bool {
        self.0.entries.borrow().find(Key::of(key)).is_some()
    }

    pub(crate) fn set(&self, key: Value, value: Value) {
        let key = Key(match key {
            Value::Number(number) => Value::number(number.get() + 0.0),
            key => key,
        });
        let mut entries = self.0.entries.borrow_mut();
        let entries = &mut *entries;
        if let Some(index) = entries.find(&key) {
            entries.list[index] = Some((key, value));
            return;
        }
        let next = entries.list.len();
        if let Some(index) = &mut entries.index {
            index.insert(key.clone(), next);
        }
        entries.list.push(Some((key, value)));
        entries.count += 1;
        if entries.index.is_none() && entries.list.len() > MAX_SEARCH {
            entries.index = Some(entries.places());
        }
    }

    fn delete(&self, key: &Value) -> bool {
        let mut entries = self.0.entries.borrow_mut();
        let Some(place) = entries.find(Key::of(key)) else {
            return false;
        };
        if let Some(index) = &mut entries.index {
            index.remove(Key::of(key));
        }
        entries.list[place] = None;
        entries.count -= 1;
        if entries.list.len() > 32 && entries.count * 2 < entries.list.len() {
            entries.compact(self.0.iterators.get() > 0);
        }
        true
    }

    fn clear(&self) {
        let mut entries = self.0.entries.borrow_mut();
        entries.count = 0;
        entries.list.iter_mut().for_each(|entry| *entry = None);
        entries.compact(self.0.iterators.get() > 0);
    }

    /// The entries in insertion order, including ones added meanwhile.
    fn cursor(&self) -> Cursor {
        self.0.iterators.set(self.0.iterators.get() + 1);
        Cursor {
            table: self.clone(),
            position: 0,
            compaction: self.0.entries.borrow().compactions.len(),
        }
    }

    /// The entries as they are now.
    pub(crate) fn entries(&self) -> Vec<(Value, Value)> {
        let entries = self.0.entries.borrow();
        let live = entries.list.iter().flatten().cloned();
        live.map(|(Key(key), value)| (key, value)).collect()
    }
}

impl Entries {
    /// The place of a key's entry.
    #[inline]
    fn find(&self, key: &Key) -> Option<usize> {
        match &self.index {
            Some(index) => index.get(key).copied(),
            None => self
                .list
                .iter()
                .position(|entry| entry.as_ref().is_some_and(|(own, _)| own == key)),
        }
    }

    /// The place of each entry.
    #[expect(clippy::mutable_key_type, reason = "a key's hash doesn't change")]
    fn places(&self) -> FxHashMap<Key, usize> {
        let entries = self.list.iter().enumerate();
        entries
            .filter_map(|(place, entry)| Some((entry.as_ref()?.0.clone(), place)))
            .collect()
    }

    /// Drops the deleted entries. `is_iterated` is whether iterators have to know which.
    fn compact(&mut self, is_iterated: bool) {
        let mut removed = Vec::new();
        let mut kept = Vec::with_capacity(self.count);
        for (index, entry) in std::mem::take(&mut self.list).into_iter().enumerate() {
            match entry {
                Some(entry) => kept.push(Some(entry)),
                None => removed.push(index),
            }
        }
        self.list = kept;
        self.index = (self.list.len() > MAX_SEARCH).then(|| self.places());
        if is_iterated {
            self.compactions.push(removed);
        } else {
            self.compactions.clear();
        }
    }
}

struct Cursor {
    table: Table,
    position: usize,
    compaction: usize,
}

impl Cursor {
    /// Another cursor at the same place.
    fn fork(&self) -> Self {
        let iterators = &self.table.0.iterators;
        iterators.set(iterators.get() + 1);
        Self {
            table: self.table.clone(),
            position: self.position,
            compaction: self.compaction,
        }
    }

    fn next(&mut self) -> Option<(Value, Value)> {
        let entries = self.table.0.entries.borrow();
        for removed in entries.compactions.iter().skip(self.compaction) {
            self.position -= removed.partition_point(|&index| index < self.position);
        }
        self.compaction = entries.compactions.len();
        while let Some(entry) = entries.list.get(self.position) {
            self.position += 1;
            if let Some((Key(key), value)) = entry {
                return Some((key.clone(), value.clone()));
            }
        }
        None
    }
}

impl Drop for Cursor {
    fn drop(&mut self) {
        let iterators = &self.table.0.iterators;
        iterators.set(iterators.get() - 1);
    }
}

fn this_map<'v>(call: &Call<'v>, method: &str) -> Completion<&'v Table> {
    match call.this.as_object().map(Object::slots) {
        Some(Slots::Map(table)) => Ok(table),
        _ => Err(super::incompatible_receiver(
            &format!("Map.prototype.{method}"),
            call.this,
        )),
    }
}

fn this_set<'v>(call: &Call<'v>, method: &str) -> Completion<&'v Table> {
    match call.this.as_object().map(Object::slots) {
        Some(Slots::Set(table)) => Ok(table),
        _ => Err(super::incompatible_receiver(
            &format!("Set.prototype.{method}"),
            call.this,
        )),
    }
}

/// Fills a new collection from the constructor's argument, through its `adder` method.
fn fill(collection: &Object, items: &Value, adder: &str, entries: bool) -> Completion {
    let this = Value::from(collection);
    if items.is_nullish() {
        return Ok(this);
    }
    let add = get_v(&this, &adder.into())?;
    if add.as_callable().is_none() {
        return Err(error::type_error(&format!(
            "'{}' returned for property '{adder}' of object '{}' is not a function",
            error::describe(&add),
            error::describe(&this)
        )));
    }
    if entries {
        super::object::add_entries(items, |key, value| {
            call(&add, &this, &[key, value]).map(|_| ())
        })?;
    } else {
        let mut iterator = get_iterator(items, "")?;
        while let Some(value) = iterator.step_value()? {
            call(&add, &this, &[value]).map_err(|throw| iterator.close_after_throw(throw))?;
        }
    }
    Ok(this)
}

pub(super) fn set_up(realm: &Intrinsics) {
    set_up_map(realm);
    set_up_set(realm);
    set_up_weak(realm);
}

fn set_up_map(realm: &Intrinsics) {
    let prototype = &realm.map_prototype;
    let constructor = realm.constructor("Map", 0, prototype, |call| {
        let slots = Slots::Map(Table::default());
        let map = create_from_constructor(call, "Map", &intrinsics().map_prototype, slots)?;
        fill(&map, call.borrowed(0), "set", true)
    });
    constructor.getter(Symbol::species(), |call| Ok(call.this.clone()));
    constructor.methods(&[("groupBy", 2, |call| {
        let table = Table::default();
        for (Key(key), group) in group_by(call, |key| Ok(Key(key)))? {
            table.set(key, create_array_from_list(group).into());
        }
        Ok(Object::with_slots(Some(intrinsics().map_prototype.clone()), Slots::Map(table)).into())
    })]);
    prototype.methods(&[
        ("get", 1, |call| {
            Ok(this_map(call, "get")?.get(call.borrowed(0)).into())
        }),
        ("set", 2, |call| {
            this_map(call, "set")?.set(call.argument(0), call.argument(1));
            Ok(call.this.clone())
        }),
        ("has", 1, |call| {
            Ok(this_map(call, "has")?.has(call.borrowed(0)).into())
        }),
        ("delete", 1, |call| {
            Ok(this_map(call, "delete")?.delete(call.borrowed(0)).into())
        }),
        ("clear", 0, |call| {
            this_map(call, "clear")?.clear();
            Ok(Value::Undefined)
        }),
        ("entries", 0, |call| {
            Ok(iterate(
                this_map(call, "entries")?,
                iterator::Brand::Map,
                true,
                |key, value| create_array_from_list([key, value]).into(),
            ))
        }),
        ("forEach", 1, |call| {
            let mut cursor = this_map(call, "forEach")?.cursor();
            let function = callback(call, 0)?;
            while let Some((key, value)) = cursor.next() {
                let arguments = [value, key, call.this.clone()];
                self::call(&function, call.borrowed(1), &arguments)?;
            }
            Ok(Value::Undefined)
        }),
        ("getOrInsert", 2, |call| {
            let map = this_map(call, "getOrInsert")?;
            if let Some(value) = map.get(call.borrowed(0)) {
                return Ok(value);
            }
            map.set(call.argument(0), call.argument(1));
            Ok(call.argument(1))
        }),
        ("getOrInsertComputed", 2, |call| {
            let map = this_map(call, "getOrInsertComputed")?;
            let compute = callback(call, 1)?;
            if let Some(value) = map.get(call.borrowed(0)) {
                return Ok(value);
            }
            let value = self::call(&compute, &Value::Undefined, &[call.argument(0)])?;
            map.set(call.argument(0), value.clone());
            Ok(value)
        }),
        ("keys", 0, |call| {
            Ok(iterate(
                this_map(call, "keys")?,
                iterator::Brand::Map,
                false,
                |key, _| key,
            ))
        }),
        ("values", 0, |call| {
            Ok(iterate(
                this_map(call, "values")?,
                iterator::Brand::Map,
                false,
                |_, value| value,
            ))
        }),
    ]);
    prototype.getter(key!("size"), |call| {
        Ok(this_map(call, "size")?.len().into())
    });
    prototype.to_string_tag("Map");
    let entries = prototype
        .get(&key!("entries"), &prototype.into())
        .expect("just defined");
    prototype.define(Symbol::iterator(), entries, Attributes::HIDDEN);
}

fn iterate(
    table: &Table,
    brand: iterator::Brand,
    is_entries: bool,
    item: impl Fn(Value, Value) -> Value + 'static,
) -> Value {
    let cursor = Rc::new(RefCell::new(table.cursor()));
    let item = Rc::new(item);
    let preview = {
        let (cursor, item) = (Rc::clone(&cursor), Rc::clone(&item));
        move || {
            let mut cursor = cursor.borrow().fork();
            std::iter::from_fn(|| cursor.next().map(|(key, value)| item(key, value))).collect()
        }
    };
    iterator::create_with_preview(brand, is_entries, preview, move || {
        Ok(cursor
            .borrow_mut()
            .next()
            .map(|(key, value)| item(key, value)))
    })
}

/// A Set Record: another set-like object, for the set methods.
struct SetRecord {
    object: Value,
    size: f64,
    has: Value,
    keys: Value,
}

/// `GetSetRecord`.
fn get_set_record(value: &Value) -> Completion<SetRecord> {
    if !matches!(value, Value::Object(_)) {
        return Err(error::type_error(&format!(
            "{} is not an object",
            error::describe(value)
        )));
    }
    let size = to_number(&get_v_at(value, site!("size"))?)?;
    if size.is_nan() {
        return Err(error::type_error("The 'size' property must be a number"));
    }
    let size = to_integer_or_infinity(&size.into())?;
    if size < 0.0 {
        return Err(error::range_error(&format!("'{size}' is an invalid size")));
    }
    let method = |key: crate::PropertyKey| {
        let method = get_v(value, &key)?;
        if method.as_callable().is_none() {
            return Err(error::type_error(&format!(
                "The '{}' property must be a function",
                key.to_js_string()
            )));
        }
        Ok(method)
    };
    Ok(SetRecord {
        object: value.clone(),
        size,
        has: method(key!("has"))?,
        keys: method(key!("keys"))?,
    })
}

impl SetRecord {
    fn has(&self, value: &Value) -> Completion<bool> {
        call(&self.has, &self.object, std::slice::from_ref(value))
            .map(|has| crate::to_boolean(&has))
    }

    fn keys(&self) -> Completion<crate::Iterator> {
        let iterator = call(&self.keys, &self.object, &[])?;
        if !matches!(iterator, Value::Object(_)) {
            return Err(crate::not_an_object(&iterator));
        }
        crate::get_iterator_direct(iterator)
    }

    fn is_larger_than(&self, table: &Table) -> bool {
        crate::value::length_to_number(table.len()) <= self.size
    }
}

fn new_set(table: Table) -> Value {
    Object::with_slots(Some(intrinsics().set_prototype.clone()), Slots::Set(table)).into()
}

fn copy(table: &Table) -> Table {
    let copy = Table::default();
    for (key, value) in table.entries() {
        copy.set(key, value);
    }
    copy
}

fn set_up_set(realm: &Intrinsics) {
    let prototype = &realm.set_prototype;
    let constructor = realm.constructor("Set", 0, prototype, |call| {
        let slots = Slots::Set(Table::default());
        let set = create_from_constructor(call, "Set", &intrinsics().set_prototype, slots)?;
        fill(&set, call.borrowed(0), "add", false)
    });
    constructor.getter(Symbol::species(), |call| Ok(call.this.clone()));
    prototype.methods(&[
        ("has", 1, |call| {
            Ok(this_set(call, "has")?.has(call.borrowed(0)).into())
        }),
        ("add", 1, |call| {
            this_set(call, "add")?.set(call.argument(0), Value::Undefined);
            Ok(call.this.clone())
        }),
        ("delete", 1, |call| {
            Ok(this_set(call, "delete")?.delete(call.borrowed(0)).into())
        }),
        ("clear", 0, |call| {
            this_set(call, "clear")?.clear();
            Ok(Value::Undefined)
        }),
        ("entries", 0, |call| {
            Ok(iterate(
                this_set(call, "entries")?,
                iterator::Brand::Set,
                true,
                |key, _| create_array_from_list([key.clone(), key]).into(),
            ))
        }),
        ("forEach", 1, |call| {
            let mut cursor = this_set(call, "forEach")?.cursor();
            let function = callback(call, 0)?;
            while let Some((key, _)) = cursor.next() {
                let arguments = [key.clone(), key, call.this.clone()];
                self::call(&function, call.borrowed(1), &arguments)?;
            }
            Ok(Value::Undefined)
        }),
        ("values", 0, |call| {
            Ok(iterate(
                this_set(call, "values")?,
                iterator::Brand::Set,
                false,
                |key, _| key,
            ))
        }),
        ("union", 1, |call| {
            let own = this_set(call, "union")?;
            let other = get_set_record(call.borrowed(0))?;
            let mut keys = other.keys()?;
            let result = copy(own);
            while let Some(key) = keys.step_value()? {
                result.set(key, Value::Undefined);
            }
            Ok(new_set(result))
        }),
        ("intersection", 1, |call| {
            let own = this_set(call, "intersection")?;
            let other = get_set_record(call.borrowed(0))?;
            let result = Table::default();
            if other.is_larger_than(own) {
                let mut cursor = own.cursor();
                while let Some((key, _)) = cursor.next() {
                    if other.has(&key)? {
                        result.set(key, Value::Undefined);
                    }
                }
            } else {
                let mut keys = other.keys()?;
                while let Some(key) = keys.step_value()? {
                    if own.has(&key) {
                        result.set(key, Value::Undefined);
                    }
                }
            }
            Ok(new_set(result))
        }),
        ("difference", 1, |call| {
            let own = this_set(call, "difference")?;
            let other = get_set_record(call.borrowed(0))?;
            let result = copy(own);
            if other.is_larger_than(own) {
                let mut cursor = own.cursor();
                while let Some((key, _)) = cursor.next() {
                    if other.has(&key)? {
                        result.delete(&key);
                    }
                }
            } else {
                let mut keys = other.keys()?;
                while let Some(key) = keys.step_value()? {
                    result.delete(&key);
                }
            }
            Ok(new_set(result))
        }),
        ("symmetricDifference", 1, |call| {
            let own = this_set(call, "symmetricDifference")?;
            let other = get_set_record(call.borrowed(0))?;
            let mut keys = other.keys()?;
            let result = copy(own);
            while let Some(key) = keys.step_value()? {
                if own.has(&key) {
                    result.delete(&key);
                } else {
                    result.set(key, Value::Undefined);
                }
            }
            Ok(new_set(result))
        }),
        ("isSubsetOf", 1, |call| {
            let own = this_set(call, "isSubsetOf")?;
            let other = get_set_record(call.borrowed(0))?;
            if !other.is_larger_than(own) {
                return Ok(false.into());
            }
            let mut cursor = own.cursor();
            while let Some((key, _)) = cursor.next() {
                if !other.has(&key)? {
                    return Ok(false.into());
                }
            }
            Ok(true.into())
        }),
        ("isSupersetOf", 1, |call| {
            let own = this_set(call, "isSupersetOf")?;
            let other = get_set_record(call.borrowed(0))?;
            if crate::value::length_to_number(own.len()) < other.size {
                return Ok(false.into());
            }
            let mut keys = other.keys()?;
            while let Some(key) = keys.step_value()? {
                if !own.has(&key) {
                    keys.close()?;
                    return Ok(false.into());
                }
            }
            Ok(true.into())
        }),
        ("isDisjointFrom", 1, |call| {
            let own = this_set(call, "isDisjointFrom")?;
            let other = get_set_record(call.borrowed(0))?;
            if other.is_larger_than(own) {
                let mut cursor = own.cursor();
                while let Some((key, _)) = cursor.next() {
                    if other.has(&key)? {
                        return Ok(false.into());
                    }
                }
            } else {
                let mut keys = other.keys()?;
                while let Some(key) = keys.step_value()? {
                    if own.has(&key) {
                        keys.close()?;
                        return Ok(false.into());
                    }
                }
            }
            Ok(true.into())
        }),
    ]);
    prototype.getter(key!("size"), |call| {
        Ok(this_set(call, "size")?.len().into())
    });
    prototype.to_string_tag("Set");
    let values = prototype
        .get(&key!("values"), &prototype.into())
        .expect("just defined");
    prototype.define(key!("keys"), values.clone(), Attributes::HIDDEN);
    prototype.define(Symbol::iterator(), values, Attributes::HIDDEN);
}

/// A weak collection. Objects keep the values stored for them, so entries go with their keys
/// (see `Rare` in `object.rs`); symbols are kept here.
#[derive(Debug)]
pub(crate) struct WeakTable {
    id: u64,
    symbols: Table,
}

impl Trace for WeakTable {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        self.symbols.trace(tracer);
    }
}

impl WeakTable {
    fn new() -> Self {
        thread_local!(static NEXT: Cell<u64> = const { Cell::new(0) });
        let id = NEXT.get();
        NEXT.set(id + 1);
        Self {
            id,
            symbols: Table::default(),
        }
    }

    fn get(&self, key: &Value) -> Option<Value> {
        match key {
            Value::Object(object) => object.weak_entry(self.id),
            _ => self.symbols.get(key),
        }
    }

    fn set(&self, key: &Value, value: Value) {
        match key {
            Value::Object(object) => object.set_weak_entry(self.id, value),
            _ => self.symbols.set(key.clone(), value),
        }
    }

    fn delete(&self, key: &Value) -> bool {
        match key {
            Value::Object(object) => object.remove_weak_entry(self.id),
            _ => self.symbols.delete(key),
        }
    }
}

/// `CanBeHeldWeakly`.
fn can_be_held_weakly(value: &Value) -> bool {
    match value {
        Value::Object(_) => true,
        Value::Symbol(symbol) => super::symbol::key_for(symbol).is_none(),
        _ => false,
    }
}

/// `[[WeakRefTarget]]`.
#[derive(Clone)]
pub(crate) enum WeakTarget {
    Object(WeakObject),
    Symbol(Symbol),
}

impl std::fmt::Debug for WeakTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WeakTarget")
    }
}

impl WeakTarget {
    pub(crate) fn get(&self) -> Value {
        match self {
            Self::Object(object) => object.upgrade().into(),
            Self::Symbol(symbol) => symbol.clone().into(),
        }
    }
}

fn set_up_weak(realm: &Intrinsics) {
    fn weak_map<'v>(call: &Call<'v>, method: &str) -> Completion<&'v WeakTable> {
        match call.this.as_object().map(Object::slots) {
            Some(Slots::WeakMap(table)) => Ok(table),
            _ => Err(super::incompatible_receiver(
                &format!("WeakMap.prototype.{method}"),
                call.this,
            )),
        }
    }
    fn weak_set<'v>(call: &Call<'v>, method: &str) -> Completion<&'v WeakTable> {
        match call.this.as_object().map(Object::slots) {
            Some(Slots::WeakSet(table)) => Ok(table),
            _ => Err(super::incompatible_receiver(
                &format!("WeakSet.prototype.{method}"),
                call.this,
            )),
        }
    }
    fn key(call: &Call<'_>, what: &str) -> Completion {
        let key = call.argument(0);
        if can_be_held_weakly(&key) {
            Ok(key)
        } else {
            Err(error::type_error(&format!("Invalid value used {what}")))
        }
    }

    let prototype = &realm.weak_map_prototype;
    realm.constructor("WeakMap", 0, prototype, |call| {
        let slots = Slots::WeakMap(WeakTable::new());
        let map =
            create_from_constructor(call, "WeakMap", &intrinsics().weak_map_prototype, slots)?;
        fill(&map, call.borrowed(0), "set", true)
    });
    prototype.methods(&[
        ("delete", 1, |call| {
            Ok(weak_map(call, "delete")?.delete(call.borrowed(0)).into())
        }),
        ("get", 1, |call| {
            Ok(weak_map(call, "get")?.get(call.borrowed(0)).into())
        }),
        ("set", 2, |call| {
            let map = weak_map(call, "set")?;
            map.set(&key(call, "as weak map key")?, call.argument(1));
            Ok(call.this.clone())
        }),
        ("has", 1, |call| {
            Ok(weak_map(call, "has")?
                .get(call.borrowed(0))
                .is_some()
                .into())
        }),
        ("getOrInsert", 2, |call| {
            let map = weak_map(call, "getOrInsert")?;
            let key = key(call, "as weak map key")?;
            if let Some(value) = map.get(&key) {
                return Ok(value);
            }
            map.set(&key, call.argument(1));
            Ok(call.argument(1))
        }),
        ("getOrInsertComputed", 2, |call| {
            let map = weak_map(call, "getOrInsertComputed")?;
            let key = key(call, "as weak map key")?;
            let compute = callback(call, 1)?;
            if let Some(value) = map.get(&key) {
                return Ok(value);
            }
            let value = self::call(&compute, &Value::Undefined, std::slice::from_ref(&key))?;
            map.set(&key, value.clone());
            Ok(value)
        }),
    ]);
    prototype.to_string_tag("WeakMap");

    let prototype = &realm.weak_set_prototype;
    realm.constructor("WeakSet", 0, prototype, |call| {
        let slots = Slots::WeakSet(WeakTable::new());
        let set =
            create_from_constructor(call, "WeakSet", &intrinsics().weak_set_prototype, slots)?;
        fill(&set, call.borrowed(0), "add", false)
    });
    prototype.methods(&[
        ("delete", 1, |call| {
            Ok(weak_set(call, "delete")?.delete(call.borrowed(0)).into())
        }),
        ("has", 1, |call| {
            Ok(weak_set(call, "has")?
                .get(call.borrowed(0))
                .is_some()
                .into())
        }),
        ("add", 1, |call| {
            let set = weak_set(call, "add")?;
            set.set(&key(call, "in weak set")?, Value::Undefined);
            Ok(call.this.clone())
        }),
    ]);
    prototype.to_string_tag("WeakSet");

    let prototype = &realm.weak_ref_prototype;
    realm.constructor("WeakRef", 1, prototype, |call| {
        if call.new_target.is_none() {
            return Err(error::type_error("Constructor WeakRef requires 'new'"));
        }
        let target = match key(call, "as WeakRef target") {
            Ok(Value::Object(object)) => WeakTarget::Object(object.downgrade()),
            Ok(Value::Symbol(symbol)) => WeakTarget::Symbol(symbol),
            _ => {
                return Err(error::type_error("WeakRef: target must be an object"));
            }
        };
        let slots = Slots::WeakRef(target);
        Ok(
            create_from_constructor(call, "WeakRef", &intrinsics().weak_ref_prototype, slots)?
                .into(),
        )
    });
    prototype.methods(&[("deref", 0, |call| {
        match call.this.as_object().map(Object::slots) {
            Some(Slots::WeakRef(target)) => Ok(target.get()),
            _ => Err(super::incompatible_receiver(
                "WeakRef.prototype.deref",
                call.this,
            )),
        }
    })]);
    prototype.to_string_tag("WeakRef");

    // Cleanup callbacks are optional (§9.13), and none are made yet.
    let prototype = &realm.finalization_registry_prototype;
    realm.constructor("FinalizationRegistry", 1, prototype, |call| {
        callback(call, 0)?;
        let default = &intrinsics().finalization_registry_prototype;
        let slots = Slots::FinalizationRegistry;
        Ok(create_from_constructor(call, "FinalizationRegistry", default, slots)?.into())
    });
    prototype.methods(&[
        ("register", 2, |_| Ok(Value::Undefined)),
        ("unregister", 1, |_| Ok(false.into())),
    ]);
    prototype.to_string_tag("FinalizationRegistry");
}
