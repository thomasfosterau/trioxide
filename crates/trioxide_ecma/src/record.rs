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
    table::{Collection, Table},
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
#[cold]
fn missing(name: &JsString) -> Completion<()> {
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

impl<V: ListElement> Table<OptionalString, V> {
    /// The properties in the order of an object's: first those with an index for a name.
    fn properties<T>(&self, read: impl Fn(&OptionalString, &V) -> T) -> Vec<T> {
        let entries = self.entries.borrow();
        let all = || {
            entries
                .iter()
                .map(|(key, value)| (key.known_text(), key, value))
        };
        let mut indexed: Vec<_> = all()
            .filter_map(|(name, key, value)| Some((array_index(name)?, read(key, value))))
            .collect();
        if indexed.is_empty() {
            return all().map(|(_, key, value)| read(key, value)).collect();
        }
        indexed.sort_by_key(|(index, _)| *index);
        let others = all().filter(|(name, ..)| array_index(name).is_none());
        let others = others.map(|(_, key, value)| read(key, value));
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
            let key = PropertyKey::from(key.known_text());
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
            out.named_property(start, key.known_text(), &value)?;
        }
        out.close(start);
        Ok(())
    }
}

/// What the module does with an object that is a dictionary.
impl<V, C> Instance<C>
where
    V: ListElement,
    C: Collection<Key = OptionalString, Value = V>,
{
    /// One with these properties, of which the last with a name counts.
    pub fn with_properties(
        properties: impl IntoIterator<Item = (JsString, V)>,
    ) -> Completion<Self> {
        let record = Self::new(C::holding(Table::default()));
        for (name, value) in properties {
            record.set_property(&name, value)?;
        }
        Ok(record)
    }

    /// `record[name]`.
    #[inline]
    pub fn property(&self, name: &JsString) -> Completion<V> {
        self.look_property(name, |value| Ok(value.clone()))
    }

    /// What `look` gets of `record[name]`. It can't use the object.
    #[inline]
    pub fn look_property<T>(
        &self,
        name: &JsString,
        look: impl FnOnce(&V) -> Completion<T>,
    ) -> Completion<T> {
        let entries = self.table().entries.borrow();
        if let Some(value) = entries.named(name) {
            return look(value);
        }
        missing(name)?;
        look(&V::default())
    }

    /// `record[name] = value`.
    #[inline]
    pub fn set_property(&self, name: &JsString, value: V) -> Completion<()> {
        let mut entries = self.table().entries.borrow_mut();
        if let Some(place) = entries.named_mut(name) {
            let is_newer = self.is_older_than(&OptionalString::UNDEFINED, &value);
            let old = std::mem::replace(place, value);
            // Dropped once the table can be used again.
            drop(entries);
            drop(old);
            C::has_added(self, is_newer);
            return Ok(());
        }
        drop(entries);
        if name.is("__proto__") {
            return missing(name);
        }
        self.store(name.clone().into(), value);
        Ok(())
    }

    /// `name in record`.
    pub fn has_property(&self, name: &JsString) -> bool {
        self.has_own(name) || is_inherited(name)
    }

    /// `Object.hasOwn(record, name)`.
    #[inline]
    pub fn has_own(&self, name: &JsString) -> bool {
        self.table().entries.borrow().named(name).is_some()
    }

    /// `delete record[name]`.
    #[inline]
    pub fn delete_property(&self, name: &JsString) -> bool {
        self.remove(&name.clone().into());
        true
    }

    /// The properties as they are now, for `Object.entries` and the like. `read` takes what is
    /// needed of each.
    pub fn properties<T>(&self, read: impl Fn(&OptionalString, &V) -> T) -> std::vec::IntoIter<T> {
        self.table().properties(read).into_iter()
    }
}

/// What the module does with such an object that can be `null` or `undefined`.
impl<V, C> Nullable<C>
where
    V: ListElement,
    C: Collection<Key = OptionalString, Value = V>,
{
    /// `record[name]`.
    #[inline]
    pub fn property(&self, name: &JsString) -> Completion<V> {
        self.look_property(name, |value| Ok(value.clone()))
    }

    /// See [`Instance::look_property`].
    #[inline]
    pub fn look_property<T>(
        &self,
        name: &JsString,
        look: impl FnOnce(&V) -> Completion<T>,
    ) -> Completion<T> {
        match self {
            Self::Object(record) => record.look_property(name, look),
            _ => Err(self.no_property(&name.to_string(), false)),
        }
    }

    /// `record[name] = value`.
    #[inline]
    pub fn set_property(&self, name: &JsString, value: V) -> Completion<()> {
        match self {
            Self::Object(record) => record.set_property(name, value),
            _ => Err(self.no_property(&name.to_string(), true)),
        }
    }

    /// `name in record`.
    pub fn has_property(&self, name: &JsString) -> Completion<bool> {
        match self {
            Self::Object(record) => Ok(record.has_property(name)),
            nullish => has_property(&nullish.nullish(), &Value::from(name.clone())),
        }
    }

    /// `Object.hasOwn(record, name)`.
    pub fn has_own(&self, name: &JsString) -> Completion<bool> {
        match self {
            Self::Object(record) => Ok(record.has_own(name)),
            nullish => to_object(&nullish.nullish()).map(|_| false),
        }
    }

    /// `delete record[name]`.
    pub fn delete_property(&self, name: &JsString) -> Completion<bool> {
        match self {
            Self::Object(record) => Ok(record.delete_property(name)),
            nullish => to_object(&nullish.nullish()).map(|_| false),
        }
    }
}
