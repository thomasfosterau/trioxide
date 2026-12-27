//! `Object` (ECMA-262 §20.1).

use crate::{
    Attributes, Call, Completion, JsString, Object, OptionalString, PropertyDescriptor,
    PropertyKey, PropertyValue, StringBuilder, Value,
    array::create_array_from_literal,
    builtins::Slots,
    call, create_array_from_list, create_data_property_or_throw, define_property_or_throw, error,
    function::get_prototype_from_constructor,
    get_iterator, get_v, key,
    operations::{Step, is_array_object, object_for},
    proxy::{from_property_descriptor, to_property_descriptor},
    realm::{Intrinsics, intrinsics},
    same_value, set, set_integrity_level,
    site::symbol_site,
    test_integrity_level, to_object, to_property_key, to_string,
};

pub(super) fn set_up(realm: &Intrinsics) {
    let prototype = &realm.object_prototype;
    let constructor = realm.constructor("Object", 1, prototype, |call| {
        if let Some(new_target) = call.new_target
            && new_target != call.function
        {
            let prototype =
                get_prototype_from_constructor(new_target, &intrinsics().object_prototype)?;
            return Ok(Object::create(Some(prototype)).into());
        }
        match call.argument(0) {
            Value::Undefined | Value::Null => Ok(Object::new().into()),
            value => Ok(to_object(&value)?.into()),
        }
    });
    constructor.methods(&[
        ("assign", 2, assign),
        ("create", 2, create),
        ("defineProperties", 2, |call| {
            let target = object_argument(call, "Object.defineProperties")?;
            define_properties(&target, call.borrowed(1))
        }),
        ("defineProperty", 3, |call| {
            let target = object_argument(call, "Object.defineProperty")?;
            let key = to_property_key(call.borrowed(1))?;
            let descriptor = to_property_descriptor(call.borrowed(2))?;
            define_property_or_throw(&target, &key, descriptor)?;
            Ok(target.into())
        }),
        ("entries", 1, |call| {
            own_enumerable(call.borrowed(0), |key, value| {
                create_array_from_list([key.to_value(), value]).into()
            })
        }),
        ("freeze", 1, |call| integrity(call, true)),
        ("fromEntries", 1, |call| {
            let entries = call.argument(0);
            if entries.is_nullish() {
                return Err(error::type_error(&format!(
                    "{} is not iterable",
                    to_string(&entries)?
                )));
            }
            let object = Object::new();
            add_entries(&entries, |key, value| {
                create_data_property_or_throw(&object, &to_property_key(&key)?, value)
            })?;
            Ok(object.into())
        }),
        ("getOwnPropertyDescriptor", 2, |call| {
            let object = to_object(call.borrowed(0))?;
            let key = to_property_key(call.borrowed(1))?;
            Ok(object
                .get_own_property(&key)?
                .map(|property| from_property_descriptor(&property.into()))
                .into())
        }),
        ("getOwnPropertyDescriptors", 1, |call| {
            let object = to_object(call.borrowed(0))?;
            let result = Object::new();
            for key in object.own_property_keys()? {
                if let Some(property) = object.get_own_property(&key)? {
                    let descriptor = from_property_descriptor(&property.into());
                    result.define(key, descriptor.into(), Attributes::ALL);
                }
            }
            Ok(result.into())
        }),
        ("getOwnPropertyNames", 1, |call| {
            own_keys(call.borrowed(0), false)
        }),
        ("getOwnPropertySymbols", 1, |call| {
            own_keys(call.borrowed(0), true)
        }),
        ("getPrototypeOf", 1, |call| {
            Ok(to_object(call.borrowed(0))?
                .get_prototype_of()?
                .map_or(Value::Null, Value::Object))
        }),
        ("groupBy", 2, |call| {
            let result = Object::create(None);
            for (key, group) in group_by(call, |key| to_property_key(&key))? {
                result.define(key, create_array_from_list(group).into(), Attributes::ALL);
            }
            Ok(result.into())
        }),
        ("hasOwn", 2, |call| {
            let object = to_object(call.borrowed(0))?;
            let key = to_property_key(call.borrowed(1))?;
            Ok(object.has_own(&key)?.into())
        }),
        ("is", 2, |call| {
            Ok(same_value(call.borrowed(0), call.borrowed(1)).into())
        }),
        ("isExtensible", 1, |call| match call.argument(0) {
            Value::Object(object) => Ok(object.is_extensible()?.into()),
            _ => Ok(false.into()),
        }),
        ("isFrozen", 1, |call| match call.argument(0) {
            Value::Object(object) => Ok(test_integrity_level(&object, true)?.into()),
            _ => Ok(true.into()),
        }),
        ("isSealed", 1, |call| match call.argument(0) {
            Value::Object(object) => Ok(test_integrity_level(&object, false)?.into()),
            _ => Ok(true.into()),
        }),
        ("keys", 1, |call| keys(call.borrowed(0))),
        ("preventExtensions", 1, |call| {
            let value = call.argument(0);
            if let Value::Object(object) = &value
                && !object.prevent_extensions()?
            {
                return Err(error::type_error("Cannot prevent extensions"));
            }
            Ok(value)
        }),
        ("seal", 1, |call| integrity(call, false)),
        ("setPrototypeOf", 2, |call| {
            let value = call.argument(0);
            if value.is_nullish() {
                return Err(error::type_error(
                    "Object.setPrototypeOf called on null or undefined",
                ));
            }
            let prototype = prototype_argument(call.borrowed(1))?;
            if let Value::Object(object) = &value
                && !object.set_prototype_of(prototype)?
            {
                return Err(cannot_set_prototype(object)?);
            }
            Ok(value)
        }),
        ("values", 1, |call| {
            own_enumerable(call.borrowed(0), |_, value| value)
        }),
    ]);

    prototype.methods(&[
        ("__defineGetter__", 2, |call| {
            let getter = super::callback(call, 1)?;
            define_accessor(
                call,
                PropertyDescriptor {
                    get: Some(getter),
                    ..PropertyDescriptor::default()
                },
            )
        }),
        ("__defineSetter__", 2, |call| {
            let setter = super::callback(call, 1)?;
            define_accessor(
                call,
                PropertyDescriptor {
                    set: Some(setter),
                    ..PropertyDescriptor::default()
                },
            )
        }),
        ("hasOwnProperty", 1, |call| {
            let key = to_property_key(call.borrowed(0))?;
            Ok(object_for(call.this)?.has_own(&key)?.into())
        }),
        ("__lookupGetter__", 1, |call| lookup_accessor(call, true)),
        ("__lookupSetter__", 1, |call| lookup_accessor(call, false)),
        ("isPrototypeOf", 1, |call| {
            let Value::Object(object) = call.argument(0) else {
                return Ok(false.into());
            };
            let this = to_object(call.this)?;
            let mut parent = object.get_prototype_of()?;
            while let Some(object) = parent {
                if object == this {
                    return Ok(true.into());
                }
                parent = object.get_prototype_of()?;
            }
            Ok(false.into())
        }),
        ("propertyIsEnumerable", 1, |call| {
            let key = to_property_key(call.borrowed(0))?;
            Ok(to_object(call.this)?
                .get_own_property(&key)?
                .is_some_and(|property| property.attributes.enumerable)
                .into())
        }),
        ("toString", 0, |call| to_string_method(call.this)),
        ("valueOf", 0, |call| Ok(to_object(call.this)?.into())),
        ("toLocaleString", 0, |call| {
            crate::invoke(call.this, &key!("toString"), &[])
        }),
    ]);
    prototype.accessor(
        "__proto__",
        |call| {
            Ok(to_object(call.this)?
                .get_prototype_of()?
                .map_or(Value::Null, Value::Object))
        },
        Some(|call| {
            if call.this.is_nullish() {
                return Err(error::type_error(
                    "Object.prototype.__proto__ called on null or undefined",
                ));
            }
            let prototype = match call.argument(0) {
                Value::Object(prototype) => Some(prototype),
                Value::Null => None,
                _ => return Ok(Value::Undefined),
            };
            if let Value::Object(object) = call.this
                && !object.set_prototype_of(prototype)?
            {
                return Err(cannot_set_prototype(object)?);
            }
            Ok(Value::Undefined)
        }),
    );
}

fn cannot_set_prototype(object: &Object) -> Completion<crate::Throw> {
    Ok(error::type_error(&if object.is_extensible()? {
        "Cyclic __proto__ value".to_string()
    } else {
        format!("{} is not extensible", error::describe_object(object))
    }))
}

fn object_argument(call: &Call<'_>, name: &str) -> Completion<Object> {
    match call.argument(0) {
        Value::Object(object) => Ok(object),
        _ => Err(error::type_error(&format!("{name} called on non-object"))),
    }
}

pub(super) fn prototype_argument(value: &Value) -> Completion<Option<Object>> {
    match value {
        Value::Object(object) => Ok(Some(object.clone())),
        Value::Null => Ok(None),
        _ => {
            let found = match value {
                Value::String(text) => text.to_string(),
                _ => error::describe(value),
            };
            Err(error::type_error(&format!(
                "Object prototype may only be an Object or null: {found}"
            )))
        }
    }
}

fn assign(call: &Call<'_>) -> Completion {
    let target = to_object(call.borrowed(0))?;
    for source in call.arguments.iter().skip(1) {
        if source.is_nullish() {
            continue;
        }
        let source = to_object(source)?;
        if target.assign_plain(&source) {
            continue;
        }
        for key in source.own_property_keys()? {
            if source
                .get_own_property(&key)?
                .is_some_and(|property| property.attributes.enumerable)
            {
                let value = source.get(&key, &(&source).into())?;
                set(&target, &key, value)?;
            }
        }
    }
    Ok(target.into())
}

fn create(call: &Call<'_>) -> Completion {
    let object = Object::create(prototype_argument(call.borrowed(0))?);
    let properties = call.argument(1);
    if properties.is_undefined() {
        return Ok(object.into());
    }
    define_properties(&object, &properties)
}

/// `ObjectDefineProperties`.
fn define_properties(object: &Object, properties: &Value) -> Completion {
    let properties = to_object(properties)?;
    let mut descriptors = Vec::new();
    for key in properties.own_property_keys()? {
        if properties
            .get_own_property(&key)?
            .is_some_and(|property| property.attributes.enumerable)
        {
            let descriptor = properties.get(&key, &(&properties).into())?;
            descriptors.push((key, to_property_descriptor(&descriptor)?));
        }
    }
    for (key, descriptor) in descriptors {
        define_property_or_throw(object, &key, descriptor)?;
    }
    Ok(object.into())
}

/// `Object.keys`.
pub(super) fn keys(value: &Value) -> Completion {
    if let Value::Object(object) = value
        && let Some(names) = object.plain_names(|name| Some(name.into()))
    {
        return Ok(create_array_from_literal(names).into());
    }
    let names = object_names(value)?;
    Ok(create_array_from_list(names.into_iter().map(Value::String)).into())
}

/// The Strings in the array that `Object.keys` gives.
pub fn object_names(value: &Value) -> Completion<Vec<JsString>> {
    let object = object_for(value)?;
    let text = |key: PropertyKey| crate::into_string(key.into_value());
    if let Some(names) = object.plain_names(|name| name) {
        return Ok(names);
    }
    let mut names = Vec::new();
    for key in object.own_property_keys()? {
        if !key.is_symbol()
            && object
                .get_own_property(&key)?
                .is_some_and(|property| property.attributes.enumerable)
        {
            names.push(text(key));
        }
    }
    Ok(names)
}

/// How many Strings [`object_names`] gives.
pub fn count_object_names(value: &Value) -> Completion<u32> {
    let object = object_for(value)?;
    if let Some(count) = object.count_plain_names() {
        return Ok(count);
    }
    Ok(u32::try_from(object_names(value)?.len()).unwrap_or(u32::MAX))
}

/// `EnumerableOwnProperties`.
pub(super) fn own_enumerable(
    value: &Value,
    entry: impl Fn(&PropertyKey, Value) -> Value,
) -> Completion {
    let entries = own_entries(value)?.into_iter();
    let entries = entries.map(|(key, value)| entry(&key, value));
    Ok(create_array_from_list(entries).into())
}

fn own_entries(value: &Value) -> Completion<Vec<(PropertyKey, Value)>> {
    let object = object_for(value)?;
    if let Some(entries) = object.plain_entries() {
        return Ok(entries);
    }
    let mut entries = Vec::new();
    for key in object.own_property_keys()? {
        if !key.is_symbol()
            && object
                .get_own_property(&key)?
                .is_some_and(|property| property.attributes.enumerable)
        {
            let value = object.get(&key, &(&*object).into())?;
            entries.push((key, value));
        }
    }
    Ok(entries)
}

/// The keys and values in the arrays that `Object.entries` gives.
pub fn object_pairs(value: &Value) -> Completion<impl Iterator<Item = (JsString, Value)>> {
    let text = |key: PropertyKey| crate::into_string(key.into_value());
    let entries = own_entries(value)?.into_iter();
    Ok(entries.map(move |(key, value)| (text(key), value)))
}

/// `Object.fromEntries` of arrays with these keys and values.
pub fn object_from_pairs(pairs: impl IntoIterator<Item = (OptionalString, Value)>) -> Completion {
    let object = Object::new();
    for (key, value) in pairs {
        create_data_property_or_throw(&object, &(&key.or_undefined()).into(), value)?;
    }
    Ok(object.into())
}

pub(super) fn own_keys(value: &Value, symbols: bool) -> Completion {
    if symbols
        && let Value::Object(object) = value
        && object.is_without_symbols()
    {
        return Ok(create_array_from_list([]).into());
    }
    let keys = object_for(value)?.own_property_keys()?;
    Ok(create_array_from_list(
        keys.into_iter()
            .filter(|key| key.is_symbol() == symbols)
            .map(PropertyKey::into_value),
    )
    .into())
}

fn integrity(call: &Call<'_>, frozen: bool) -> Completion {
    let value = call.argument(0);
    if let Value::Object(object) = &value
        && !set_integrity_level(object, frozen)?
    {
        return Err(error::type_error(if frozen {
            "Cannot freeze"
        } else {
            "Cannot seal"
        }));
    }
    Ok(value)
}

/// `AddEntriesFromIterable`.
pub(super) fn add_entries(
    iterable: &Value,
    mut add: impl FnMut(Value, Value) -> Completion<()>,
) -> Completion<()> {
    let mut iterator = get_iterator(iterable, "")?;
    loop {
        let mut added = |entry: Step| {
            let entry = match entry {
                Step::Entry(key, value) => return add(key, value),
                Step::Value(entry) => entry,
                Step::Done => return Ok(()),
            };
            let Value::Object(object) = &entry else {
                let shown = match &entry {
                    Value::String(text) => text.to_string(),
                    entry => error::describe(entry),
                };
                return Err(error::type_error(&format!(
                    "Iterator value {shown} is not an entry object"
                )));
            };
            if let Some(array) = object.as_array()
                && let (Some(key), Some(value)) = (array.get(0), array.get(1))
            {
                return add(key, value);
            }
            add(
                get_v(&entry, &PropertyKey::Index(0))?,
                get_v(&entry, &PropertyKey::Index(1))?,
            )
        };
        let entry = iterator.step_entry()?;
        if matches!(entry, Step::Done) {
            return Ok(());
        }
        added(entry).map_err(|throw| iterator.close_after_throw(throw))?;
    }
}

/// `GroupBy`.
pub(super) fn group_by<K: PartialEq>(
    call: &Call<'_>,
    to_key: impl Fn(Value) -> Completion<K>,
) -> Completion<Vec<(K, Vec<Value>)>> {
    let items = call.argument(0);
    let callback = super::callback(call, 1)?;
    let mut groups: Vec<(K, Vec<Value>)> = Vec::new();
    let mut iterator = get_iterator(&items, "")?;
    let mut index = 0_usize;
    while let Some(value) = iterator.step_value()? {
        let key = self::call(&callback, &Value::Undefined, &[value.clone(), index.into()])
            .and_then(&to_key)
            .map_err(|throw| iterator.close_after_throw(throw))?;
        match groups.iter_mut().find(|(own, _)| *own == key) {
            Some((_, group)) => group.push(value),
            None => groups.push((key, vec![value])),
        }
        index += 1;
    }
    Ok(groups)
}

fn define_accessor(call: &Call<'_>, accessor: PropertyDescriptor) -> Completion {
    let object = to_object(call.this)?;
    let key = to_property_key(call.borrowed(0))?;
    define_property_or_throw(
        &object,
        &key,
        PropertyDescriptor {
            enumerable: Some(true),
            configurable: Some(true),
            ..accessor
        },
    )?;
    Ok(Value::Undefined)
}

fn lookup_accessor(call: &Call<'_>, getter: bool) -> Completion {
    let mut holder = Some(to_object(call.this)?);
    let key = to_property_key(call.borrowed(0))?;
    while let Some(object) = holder {
        if let Some(property) = object.get_own_property(&key)? {
            return Ok(match property.value {
                PropertyValue::Accessor(get, _) if getter => get,
                PropertyValue::Accessor(_, set) => set,
                PropertyValue::Data(_) => Value::Undefined,
            });
        }
        holder = object.get_prototype_of()?;
    }
    Ok(Value::Undefined)
}

/// `Object.prototype.toString`.
pub(super) fn to_string_method(this: &Value) -> Completion {
    with_tag(this, |tag| match tag {
        Tag::Known(name) => {
            let mut text = StringBuilder::default();
            text.push_str("[object ");
            text.push_str(name);
            text.push_str("]");
            text.finish().into()
        }
        Tag::Own(tag) => {
            let mut text = StringBuilder::default();
            text.push_str("[object ");
            text.push(tag);
            text.push_str("]");
            text.finish().into()
        }
    })
}

/// What `Object.prototype.toString` says that an object is.
pub(super) enum Tag<'t> {
    /// By its kind.
    Known(&'static str),
    /// By its `Symbol.toStringTag`.
    Own(&'t JsString),
}

/// Has `read` see what `Object.prototype.toString` says that a value is.
pub(super) fn with_tag<T>(this: &Value, read: impl FnOnce(Tag<'_>) -> T) -> Completion<T> {
    let object = match this {
        Value::Undefined => return Ok(read(Tag::Known("Undefined"))),
        Value::Null => return Ok(read(Tag::Known("Null"))),
        _ => object_for(this)?,
    };
    let builtin = if is_array_object(&object)? {
        "Array"
    } else if object.is_callable() {
        "Function"
    } else {
        match object.slots() {
            Slots::Arguments(_) => "Arguments",
            _ if object.is_error() => "Error",
            Slots::Boolean(_) => "Boolean",
            Slots::Number(_) => "Number",
            Slots::String(_) => "String",
            Slots::Date(_) => "Date",
            Slots::RegExp(..) => "RegExp",
            _ => "Object",
        }
    };
    let tag = object.read(symbol_site!(to_string_tag))?;
    Ok(match tag {
        Value::String(tag) => read(Tag::Own(&tag)),
        _ => read(Tag::Known(builtin)),
    })
}
