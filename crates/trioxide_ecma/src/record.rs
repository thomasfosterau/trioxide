//! Objects that a program uses as dictionaries: `Record<string, T>`.
//!
//! The compiler makes a struct for each kind of them like it does for `Map`s (`table.rs`), whose
//! keys are the names of the properties. They differ from those in the order of the properties,
//! and in that every object inherits some.

use crate::{
    Completion, Object, PropertyKey, Value,
    copy::{Copied, Copies},
    error, has_property,
    instance::{Instance, Nullable},
    json::{JsonWriter, ToJson},
    key::array_index,
    list::{ListElement, OptionalString},
    string::JsString,
    table::{Collection, Table, TableKey},
    tag::Tag,
    to_object,
};

/// Whether this is the name of a property of `Object.prototype`.
fn is_inherited(name: &JsString) -> bool {
    // Most names are neither as short as `valueOf` nor start with one of these.
    let first = name
        .code_unit_at(0)
        .and_then(|unit| u8::try_from(unit).ok());
    matches!(first, Some(b'_' | b'c' | b'h' | b'i' | b'p' | b't' | b'v'))
        && [
            "__defineGetter__",
            "__defineSetter__",
            "__lookupGetter__",
            "__lookupSetter__",
            "__proto__",
            "constructor",
            "hasOwnProperty",
            "isPrototypeOf",
            "propertyIsEnumerable",
            "toLocaleString",
            "toString",
            "valueOf",
        ]
        .into_iter()
        .any(|it| name.is(it))
}

/// A property that isn't one of the object's own. Those that it inherits aren't of the type that
/// the program gives its properties.
///
/// # Errors
///
/// Throws a `TypeError` for the name of a property that every object inherits.
#[cold]
pub fn missing(name: &JsString) -> Completion<()> {
    if is_inherited(name) {
        return Err(error::type_error(&format!(
            "Every object inherits a property '{name}', which isn't of the type that this object's properties have"
        )));
    }
    Ok(())
}

impl OptionalString {
    /// The name of the property that this is the key of.
    #[inline]
    pub fn name(&self) -> JsString {
        if self.is_undefined() {
            return "undefined".into();
        }
        self.known_text().clone()
    }
}

/// What tables can use for the names of an object's properties.
pub trait Name: TableKey {
    /// How code gives a name.
    type Given: Clone;

    /// The name as a String, for errors.
    fn describe(given: &Self::Given) -> JsString;

    /// Whether the name is this.
    fn is(given: &Self::Given, text: &'static str) -> bool;

    /// [`TableKey::hash`] of the key for a name.
    fn hash_of(given: &Self::Given) -> u32;

    /// Whether this is the key for a name.
    fn is_for(&self, given: &Self::Given) -> bool;

    /// The key for a name.
    fn of(given: &Self::Given) -> Self;

    /// The name that this is the key of.
    fn text_of(&self) -> JsString;

    /// The same if it is an array index.
    fn index(&self) -> Option<u32> {
        array_index(&self.text_of())
    }

    /// See [`Collection::place`].
    #[inline]
    fn place_in<C: Collection>(_given: &Self::Given) -> usize {
        usize::MAX
    }
}

impl Name for OptionalString {
    type Given = JsString;

    fn describe(given: &JsString) -> JsString {
        given.clone()
    }

    #[inline]
    fn is(given: &JsString, text: &'static str) -> bool {
        given.is(text)
    }

    #[inline]
    fn hash_of(given: &JsString) -> u32 {
        given.content_hash()
    }

    #[inline]
    fn is_for(&self, given: &JsString) -> bool {
        self == given
    }

    #[inline]
    fn of(given: &JsString) -> Self {
        given.clone().into()
    }

    #[inline]
    fn text_of(&self) -> JsString {
        self.known_text().clone()
    }
}

impl Name for Tag {
    type Given = Self;

    fn describe(given: &Self) -> JsString {
        given.named().known_string()
    }

    fn is(given: &Self, text: &'static str) -> bool {
        given.named().is(text)
    }

    #[inline]
    fn place_in<C: Collection>(given: &Self) -> usize {
        C::place(*given)
    }

    #[inline]
    fn hash_of(given: &Self) -> u32 {
        TableKey::hash(given)
    }

    #[inline]
    fn is_for(&self, given: &Self) -> bool {
        self == given
    }

    #[inline]
    fn of(given: &Self) -> Self {
        *given
    }

    fn text_of(&self) -> JsString {
        self.named().known_string()
    }
}

impl<K: Name, V: ListElement> Table<K, V> {
    /// An object without the properties, for [`crate::CopyStruct`].
    #[must_use]
    pub fn empty_object(&self) -> Object {
        if self.is_bare {
            Object::create(None)
        } else {
            Object::new()
        }
    }

    /// The properties in the order of an object's: first those with an index for a name.
    fn properties<T>(&self, read: impl Fn(&K, &V) -> T) -> Vec<T> {
        let entries = self.entries.borrow();
        let mut indexed: Vec<_> = entries
            .iter()
            .filter_map(|(key, value)| Some((key.index()?, read(key, value))))
            .collect();
        if indexed.is_empty() {
            return entries
                .iter()
                .map(|(key, value)| read(key, value))
                .collect();
        }
        indexed.sort_by_key(|(index, _)| *index);
        let others = entries.iter().filter(|(key, _)| key.index().is_none());
        let others = others.map(|(key, value)| read(key, value));
        indexed
            .into_iter()
            .map(|(_, it)| it)
            .chain(others)
            .collect()
    }

    /// Adds the properties to an object, for [`crate::CopyStruct`].
    pub fn copy_to(&self, object: &Object, copies: &mut Copies)
    where
        V: Copied,
    {
        for (key, value) in self.properties(|key, value| (key.clone(), value.clone())) {
            let key = PropertyKey::from(&key.text_of());
            object.literal_property(key, value.copied(copies));
        }
    }

    /// Writes the properties, for [`crate::ToJsonStruct`].
    pub fn write_to(&self, out: &mut JsonWriter) -> Completion<()>
    where
        V: ToJson,
    {
        let start = out.open();
        for (key, value) in self.properties(|key, value| (key.clone(), value.clone())) {
            out.named_property(start, &key.text_of(), &value)?;
        }
        out.close(start);
        Ok(())
    }
}

/// What the module does with an object that is a dictionary.
impl<K, V, C> Instance<C>
where
    K: Name,
    V: ListElement,
    C: Collection<Key = K, Value = V>,
{
    /// `Object.create(null)`: one that inherits nothing.
    #[must_use]
    pub fn bare() -> Self {
        let mut table = Table::default();
        table.is_bare = true;
        Self::new(C::holding(table))
    }

    /// One with these properties, of which the last with a name counts.
    pub fn with_properties(
        properties: impl IntoIterator<Item = (K::Given, V)>,
    ) -> Completion<Self> {
        let record = Self::new(C::holding(Table::default()));
        for (name, value) in properties {
            record.set_property(&name, value)?;
        }
        Ok(record)
    }

    /// `{ ...record }`. The order in which names were added is all that a copy has to keep, as
    /// going through it sorts those that are an index.
    #[must_use]
    pub fn spread(&self) -> Self {
        Self::new(C::holding(self.table().copied()))
    }

    /// `record[name]`.
    #[inline]
    pub fn property(&self, name: &K::Given) -> Completion<V> {
        self.look_property(name, |value| Ok(value.clone()))
    }

    /// What `look` gets of `record[name]`. It can't use the object.
    #[inline]
    pub fn look_property<T>(
        &self,
        name: &K::Given,
        look: impl FnOnce(&V) -> Completion<T>,
    ) -> Completion<T> {
        let entries = self.table().entries.borrow();
        if let Some(value) = entries.named_at(K::place_in::<C>(name), name) {
            return look(value);
        }
        if !self.table().is_bare {
            missing(&K::describe(name))?;
        }
        look(&V::default())
    }

    /// `record[name] = value`.
    #[inline]
    pub fn set_property(&self, name: &K::Given, value: V) -> Completion<()> {
        let mut entries = self.table().entries.borrow_mut();
        if let Some(place) = entries.named_mut_at(K::place_in::<C>(name), name) {
            let is_newer = self.is_older_than(&K::default(), &value);
            let old = std::mem::replace(place, value);
            // Dropped once the table can be used again.
            drop(entries);
            drop(old);
            C::has_added(self, is_newer);
            return Ok(());
        }
        drop(entries);
        if !self.table().is_bare && K::is(name, "__proto__") {
            return missing(&K::describe(name));
        }
        self.store(K::of(name), value);
        Ok(())
    }

    /// `name in record`.
    pub fn has_property(&self, name: &K::Given) -> bool {
        self.has_own(name) || !self.table().is_bare && is_inherited(&K::describe(name))
    }

    /// `Object.hasOwn(record, name)`.
    #[inline]
    pub fn has_own(&self, name: &K::Given) -> bool {
        self.table().entries.borrow().named(name).is_some()
    }

    /// `record.hasOwnProperty(name)`, whose callee errors call `callee`.
    #[inline]
    pub fn calls_has_own(&self, name: &K::Given, callee: &str) -> Completion<bool> {
        if self.table().is_bare {
            return Err(error::type_error(&format!("{callee} is not a function")));
        }
        Ok(self.has_own(name))
    }

    /// `delete record[name]`.
    #[inline]
    pub fn delete_property(&self, name: &K::Given) -> bool {
        self.remove(&K::of(name));
        true
    }

    /// The properties as they are now, for `Object.entries` and the like. `read` takes what is
    /// needed of each.
    pub fn properties<T>(&self, read: impl Fn(&K, &V) -> T) -> std::vec::IntoIter<T> {
        self.table().properties(read).into_iter()
    }
}

/// What the module does with such an object that can be `null` or `undefined`.
impl<K, V, C> Nullable<C>
where
    K: Name,
    V: ListElement,
    C: Collection<Key = K, Value = V>,
{
    /// `record[name]`.
    #[inline]
    pub fn property(&self, name: &K::Given) -> Completion<V> {
        self.look_property(name, |value| Ok(value.clone()))
    }

    /// See [`Instance::look_property`].
    #[inline]
    pub fn look_property<T>(
        &self,
        name: &K::Given,
        look: impl FnOnce(&V) -> Completion<T>,
    ) -> Completion<T> {
        match self.object() {
            Some(record) => record.look_property(name, look),
            None => Err(self.no_property(&K::describe(name).to_string(), false)),
        }
    }

    /// `record[name] = value`.
    #[inline]
    pub fn set_property(&self, name: &K::Given, value: V) -> Completion<()> {
        match self.object() {
            Some(record) => record.set_property(name, value),
            None => Err(self.no_property(&K::describe(name).to_string(), true)),
        }
    }

    /// `name in record`.
    pub fn has_property(&self, name: &K::Given) -> Completion<bool> {
        match self.object() {
            Some(record) => Ok(record.has_property(name)),
            None => has_property(&self.nullish(), &Value::from(K::describe(name))),
        }
    }

    /// `Object.hasOwn(record, name)`.
    pub fn has_own(&self, name: &K::Given) -> Completion<bool> {
        match self.object() {
            Some(record) => Ok(record.has_own(name)),
            None => to_object(&self.nullish()).map(|_| false),
        }
    }

    /// `delete record[name]`.
    pub fn delete_property(&self, name: &K::Given) -> Completion<bool> {
        match self.object() {
            Some(record) => Ok(record.delete_property(name)),
            None => to_object(&self.nullish()).map(|_| false),
        }
    }
}
