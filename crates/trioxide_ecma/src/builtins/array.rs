//! `Array` (ECMA-262 §23.1).

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    ops::Range,
};

use crate::{
    Attributes, Call, Completion, JsString, Object, PropertyKey, StringBuilder, Symbol, Value,
    array::{Array, Elements, array_create, create_array_from_literal},
    builtins::{Slots, callback, iterator},
    call, check_length, create_array_from_list, create_data_property_or_throw,
    delete_property_or_throw, error,
    function::{Code, Lent, function_realm, get_prototype_from_constructor},
    get_element, get_v_at, invoke, is_array, is_strictly_equal, key, length_of_array_like,
    operations::{get_iterator_with, get_method_at, object_for},
    push_dense,
    realm::{IntrinsicFunction, Intrinsics, intrinsics},
    relative_index, same_value_zero, set, site,
    site::symbol_site,
    to_boolean, to_integer_or_infinity, to_number, to_object, to_string,
    value::length_to_number,
};

const MAX_LENGTH: u64 = 9_007_199_254_740_991;

/// Throws for a length that no array-like object can have.
fn check_array_like_length(length: usize) -> Completion<()> {
    if u64::try_from(length).is_ok_and(|it| it > MAX_LENGTH) {
        return Err(error::type_error(&format!(
            "An array-like of length {length} is disallowed by ECMA-262"
        )));
    }
    Ok(())
}

/// Throws for a length that no array can have, as `ArrayCreate` does.
fn check_array_length(length: usize) -> Completion<()> {
    if u32::try_from(length).is_err() {
        return Err(error::range_error("Invalid array length"));
    }
    Ok(())
}

/// `Array.prototype.push`.
pub(crate) fn push(object: &Object, values: &[Value]) -> Completion {
    if push_dense(object, values) {
        return Ok(length_of_array_like(object)?.into());
    }
    let length = length_of_array_like(object)?;
    if (length + values.len()) as u64 > MAX_LENGTH {
        return Err(error::type_error(
            "Pushing 1 elements on an array-like of length 9007199254740991 is disallowed by ECMA-262",
        ));
    }
    for (index, value) in values.iter().enumerate() {
        set(
            object,
            &PropertyKey::from_index(length + index),
            value.clone(),
        )?;
    }
    let length = length + values.len();
    set_length(object, length)?;
    Ok(length.into())
}

pub(super) fn set_up(realm: &Intrinsics) {
    let prototype = &realm.array_prototype;
    let constructor = realm.constructor("Array", 1, prototype, |call| {
        let new_target = call.new_target.unwrap_or(call.function);
        let prototype = get_prototype_from_constructor(new_target, &intrinsics().array_prototype)?;
        if let [length] = call.arguments
            && let Value::Number(number) = length
        {
            let length = crate::number_to_uint32(number.get());
            #[expect(clippy::float_cmp, reason = "the specification compares exactly")]
            if f64::from(length) != number.get() {
                return Err(error::range_error("Invalid array length"));
            }
            return Ok(array_create(number.get(), Some(prototype))?.into());
        }
        let array = create_array_from_list(call.arguments.iter().cloned());
        array.set_prototype_of(Some(prototype))?;
        Ok(array.into())
    });
    realm.set_function(IntrinsicFunction::array, constructor.clone());
    constructor.methods(&[
        ("from", 1, from),
        ("fromAsync", 1, from_async),
        ("isArray", 1, |call| Ok(is_array(call.borrowed(0))?.into())),
        ("of", 0, |call| {
            let array = construct_or_create(call.this, Some(call.arguments.len()))?;
            for (index, value) in call.arguments.iter().enumerate() {
                create_data_property_or_throw(
                    &array,
                    &PropertyKey::from_index(index),
                    value.clone(),
                )?;
            }
            set_length(&array, call.arguments.len())?;
            Ok(array.into())
        }),
    ]);
    constructor.getter(crate::promise::species_key(), |call| Ok(call.this.clone()));

    prototype.methods(&shared_methods::<ArrayLike>());
    prototype.methods(&[
        ("concat", 1, concat),
        ("copyWithin", 2, copy_within),
        ("entries", 0, |call| {
            Ok(array_iterator(to_object(call.this)?, Items::Entries))
        }),
        ("fill", 1, |call| {
            let (object, length) = this_array_like(call)?;
            let start = relative_index(call.borrowed(1), length, 0)?;
            let end = relative_index(call.borrowed(2), length, length)?;
            for index in start..end {
                set(&object, &PropertyKey::from_index(index), call.argument(0))?;
            }
            Ok(object.into_owned().into())
        }),
        ("filter", 1, |call| {
            let (object, length) = this_array_like(call)?;
            let predicate = Visitor::new(call, &object)?;
            let result = array_species_create(&object, 0)?;
            let mut count = 0;
            for_each_present(&object, length, |index, value| {
                if to_boolean(&predicate.visit(&value, index)?) {
                    append(&result, count, value)?;
                    count += 1;
                }
                Ok(())
            })?;
            Ok(result.into())
        }),
        ("flat", 0, |call| {
            let (object, length) = this_array_like(call)?;
            let depth = match call.argument(0) {
                Value::Undefined => 1.0,
                depth => to_integer_or_infinity(&depth)?,
            };
            let result = array_species_create(&object, 0)?;
            flatten(&result, &object, length, 0, depth)?;
            Ok(result.into())
        }),
        ("flatMap", 1, |call| {
            let (object, length) = this_array_like(call)?;
            let mapper = Visitor::new(call, &object)?;
            let result = array_species_create(&object, 0)?;
            let mut count = 0;
            for_each_present(&object, length, |index, value| {
                let mapped = mapper.visit(&value, index)?;
                if let Value::Object(inner) = &mapped
                    && is_array(&mapped)?
                {
                    count = flatten(&result, inner, length_of_array_like(inner)?, count, 0.0)?;
                } else {
                    append(&result, count, mapped)?;
                    count += 1;
                }
                Ok(())
            })?;
            Ok(result.into())
        }),
        ("keys", 0, |call| {
            Ok(array_iterator(to_object(call.this)?, Items::Keys))
        }),
        ("map", 1, |call| {
            let (object, length) = this_array_like(call)?;
            let mapper = Visitor::new(call, &object)?;
            let species = array_species(&object)?;
            if species.is_none() && object.dense_length() == Some(length) {
                // Nothing sees the new array before it is done.
                let mut mapped = Vec::with_capacity(length);
                for_each_present(&object, length, |index, value| {
                    let value = mapper.visit(&value, index)?;
                    mapped.resize(index, None);
                    mapped.push(Some(value));
                    Ok(())
                })?;
                mapped.resize(length, None);
                return Ok(create_array_from_literal(mapped).into());
            }
            let result = create_of_species(species, length)?;
            for_each_present(&object, length, |index, value| {
                append(&result, index, mapper.visit(&value, index)?)
            })?;
            Ok(result.into())
        }),
        ("pop", 0, |call| {
            let (object, length) = this_array_like(call)?;
            if let Some(value) = object.as_array().and_then(Array::pop) {
                return Ok(value);
            }
            let Some(last) = length.checked_sub(1) else {
                set_length(&object, 0)?;
                return Ok(Value::Undefined);
            };
            let value = at(&object, last)?;
            delete_property_or_throw(&object, &PropertyKey::from_index(last))?;
            set_length(&object, last)?;
            Ok(value)
        }),
        ("push", 1, |call| {
            push(&*object_for(call.this)?, call.arguments)
        }),
        ("shift", 0, |call| {
            let (object, length) = this_array_like(call)?;
            let shifted = with_dense(&object, |elements| {
                (!elements.is_empty()).then(|| elements.remove(0)).flatten()
            });
            if let Some(value) = shifted {
                return Ok(value.into());
            }
            if length == 0 {
                set_length(&object, 0)?;
                return Ok(Value::Undefined);
            }
            let first = at(&object, 0)?;
            for index in 1..length {
                let value = present(&object, index)?;
                put_or_delete(&object, index - 1, value)?;
            }
            delete_property_or_throw(&object, &PropertyKey::from_index(length - 1))?;
            set_length(&object, length - 1)?;
            Ok(first)
        }),
        ("slice", 2, |call| {
            let (object, length) = this_array_like(call)?;
            let start = relative_index(call.borrowed(0), length, 0)?;
            let end = relative_index(call.borrowed(1), length, length)?.max(start);
            let species = array_species(&object)?;
            if species.is_none()
                && let Some(elements) = object.dense_range(start..end)
            {
                return Ok(create_array_from_literal(elements).into());
            }
            let result = create_of_species(species, end - start)?;
            for index in start..end {
                if let Some(value) = present(&object, index)? {
                    create_data_property_or_throw(
                        &result,
                        &PropertyKey::from_index(index - start),
                        value,
                    )?;
                }
            }
            set_length(&result, end - start)?;
            Ok(result.into())
        }),
        ("sort", 1, |call| {
            let comparator = comparator(call)?;
            let (object, length) = this_array_like(call)?;
            if length <= 1 {
                return Ok(object.into_owned().into());
            }
            sort_elements(&object, length, |values| sort(values, &comparator))?;
            Ok(object.into_owned().into())
        }),
        ("splice", 2, splice),
        ("toReversed", 0, |call| {
            let (object, length) = this_array_like(call)?;
            check_array_length(length)?;
            let values: Completion<Vec<_>> = (0..length).rev().map(|i| at(&object, i)).collect();
            Ok(create_array_from_list(values?).into())
        }),
        ("toSorted", 1, |call| {
            let comparator = comparator(call)?;
            let (object, length) = this_array_like(call)?;
            check_array_length(length)?;
            let values: Completion<Vec<_>> = (0..length).map(|i| at(&object, i)).collect();
            Ok(create_array_from_list(sort(values?, &comparator)?).into())
        }),
        ("toSpliced", 2, |call| {
            let (object, length) = this_array_like(call)?;
            let (start, skip) = splice_range(call, length)?;
            let new_length = length - skip + call.arguments.len().saturating_sub(2);
            check_array_like_length(new_length)?;
            check_array_length(new_length)?;
            let mut values = Vec::new();
            for index in 0..start {
                values.push(at(&object, index)?);
            }
            values.extend(call.arguments.iter().skip(2).cloned());
            for index in start + skip..length {
                values.push(at(&object, index)?);
            }
            Ok(create_array_from_list(values).into())
        }),
        ("toString", 0, |call| {
            let object = Value::from(to_object(call.this)?);
            let join = get_v_at(&object, site!("join"))?;
            if join.as_callable().is_some() {
                self::call(&join, &object, &[])
            } else {
                super::object::to_string_method(&object)
            }
        }),
        ("unshift", 1, |call| {
            let (object, length) = this_array_like(call)?;
            let count = call.arguments.len();
            let inserted = with_dense(&object, |elements| {
                elements.splice(0..0, call.arguments.iter().cloned().map(Some));
            });
            if inserted.is_none() {
                if count > 0 {
                    check_array_like_length(length + count)?;
                    for index in (0..length).rev() {
                        let value = present(&object, index)?;
                        put_or_delete(&object, index + count, value)?;
                    }
                    for (index, value) in call.arguments.iter().enumerate() {
                        set(&object, &PropertyKey::from_index(index), value.clone())?;
                    }
                }
                set_length(&object, length + count)?;
            }
            Ok((length + count).into())
        }),
        ("with", 2, |call| {
            let (object, length) = this_array_like(call)?;
            let relative = to_integer_or_infinity(call.borrowed(0))?;
            let index = if relative < 0.0 {
                length_to_number(length) + relative
            } else {
                relative
            };
            if index < 0.0 || index >= length_to_number(length) {
                return Err(error::range_error(&format!(
                    "Invalid index : {}",
                    to_string(call.borrowed(0))?
                )));
            }
            check_array_length(length)?;
            let replaced = crate::number_to_index(index);
            let values: Completion<Vec<_>> = (0..length)
                .map(|index| {
                    if index == replaced {
                        Ok(call.argument(1))
                    } else {
                        at(&object, index)
                    }
                })
                .collect();
            Ok(create_array_from_list(values?).into())
        }),
    ]);
    let values = crate::function::builtin("values", 0, |call| {
        Ok(array_iterator(to_object(call.this)?, Items::Values))
    });
    realm.set_function(IntrinsicFunction::array_values, values.clone());
    prototype.define(key!("values"), (&values).into(), Attributes::HIDDEN);
    prototype.define(Symbol::iterator(), values.into(), Attributes::HIDDEN);
    let unscopables = Object::create(None);
    for name in [
        "at",
        "copyWithin",
        "entries",
        "fill",
        "find",
        "findIndex",
        "findLast",
        "findLastIndex",
        "flat",
        "flatMap",
        "includes",
        "keys",
        "toReversed",
        "toSorted",
        "toSpliced",
        "values",
    ] {
        unscopables.define(name, true.into(), Attributes::ALL);
    }
    prototype.define(
        Symbol::unscopables(),
        unscopables.into(),
        Attributes::CONFIGURABLE,
    );
}

/// Which items an array iterator gives.
#[derive(Debug, Clone, Copy)]
pub(super) enum Items {
    Keys,
    Values,
    Entries,
}

/// Takes the next index of the items of an array or typed array, if it is that long.
fn next_index(object: &Object, next: &Cell<usize>) -> Completion<Option<usize>> {
    // Finding the length can call this again.
    let index = next.get();
    let length = match object.slots() {
        Slots::TypedArray(array) => array.length().ok_or_else(|| {
            error::type_error(
                "Cannot perform %ArrayIteratorPrototype%.next on a detached ArrayBuffer",
            )
        })?,
        _ => length_of_array_like(object)?,
    };
    if index >= length {
        return Ok(None);
    }
    next.set(index + 1);
    Ok(Some(index))
}

/// `CreateArrayIterator`.
pub(super) fn array_iterator(object: Object, items: Items) -> Value {
    let next = Cell::new(0);
    if let Items::Entries = items {
        return iterator::create_of_entries(iterator::Brand::Array, move || {
            let Some(index) = next_index(&object, &next)? else {
                return Ok(None);
            };
            Ok(Some((index.into(), at(&object, index)?)))
        });
    }
    iterator::create_shared(iterator::Brand::Array, move || {
        let Some(index) = next_index(&object, &next)? else {
            return Ok(None);
        };
        Ok(Some(match items {
            Items::Keys => index.into(),
            Items::Values | Items::Entries => at(&object, index)?,
        }))
    })
}

/// The methods that do the same for arrays and for typed arrays.
pub(super) fn shared_methods<R: Receiver>() -> [(&'static str, u32, Code); 16] {
    [
        ("at", 1, |call| {
            let (object, length) = R::receiver(call)?;
            let relative = to_integer_or_infinity(call.borrowed(0))?;
            let index = if relative < 0.0 {
                length_to_number(length) + relative
            } else {
                relative
            };
            if index < 0.0 || index >= length_to_number(length) {
                return Ok(Value::Undefined);
            }
            at(&object, crate::number_to_index(index))
        }),
        ("every", 1, |call| {
            Ok(find_with::<R>(call, |result| !result)?.is_none().into())
        }),
        ("find", 1, |call| {
            Ok(find_any::<R>(call, Search::First)?
                .map(|(_, value)| value)
                .into())
        }),
        ("findIndex", 1, |call| {
            index_or_minus_one(find_any::<R>(call, Search::First)?)
        }),
        ("findLast", 1, |call| {
            Ok(find_any::<R>(call, Search::Last)?
                .map(|(_, value)| value)
                .into())
        }),
        ("findLastIndex", 1, |call| {
            index_or_minus_one(find_any::<R>(call, Search::Last)?)
        }),
        ("forEach", 1, |call| {
            let (object, length) = R::receiver(call)?;
            let visitor = Visitor::new(call, &object)?;
            for_each::<R>(&object, length, |index, value| {
                visitor.visit(&value, index)?;
                Ok(())
            })?;
            Ok(Value::Undefined)
        }),
        ("includes", 1, |call| {
            let (object, length) = R::receiver(call)?;
            if length == 0 {
                return Ok(false.into());
            }
            let start = relative_index(call.borrowed(1), length, 0)?;
            let search = call.argument(0);
            if let Some(found) = R::find(&object, start..length, &search) {
                return Ok((found >= 0.0).into());
            }
            for index in start..length {
                if same_value_zero(&at(&object, index)?, &search) {
                    return Ok(true.into());
                }
            }
            Ok(false.into())
        }),
        ("indexOf", 1, |call| {
            let (object, length) = R::receiver(call)?;
            if length == 0 {
                return Ok((-1).into());
            }
            let start = relative_index(call.borrowed(1), length, 0)?;
            let search = call.argument(0);
            if let Some(found) = R::find(&object, start..length, &search) {
                return Ok(found.into());
            }
            for index in start..length {
                if present(&object, index)?.is_some_and(|own| is_strictly_equal(&own, &search)) {
                    return Ok(index.into());
                }
            }
            Ok((-1).into())
        }),
        ("join", 1, |call| {
            let (object, length) = R::receiver(call)?;
            let separator = match call.argument(0) {
                Value::Undefined => ",".into(),
                separator => to_string(&separator)?,
            };
            Ok(join(&object, length, &separator, to_string)?.into())
        }),
        ("lastIndexOf", 1, |call| {
            let (object, length) = R::receiver(call)?;
            if length == 0 {
                return Ok((-1).into());
            }
            let start = match call.arguments.get(1) {
                None => length_to_number(length) - 1.0,
                Some(start) => {
                    let start = to_integer_or_infinity(start)?;
                    if start < 0.0 {
                        length_to_number(length) + start
                    } else {
                        start.min(length_to_number(length) - 1.0)
                    }
                }
            };
            if start < 0.0 {
                return Ok((-1).into());
            }
            let search = call.argument(0);
            for index in (0..=crate::number_to_index(start)).rev() {
                if present(&object, index)?.is_some_and(|own| is_strictly_equal(&own, &search)) {
                    return Ok(index.into());
                }
            }
            Ok((-1).into())
        }),
        ("reduce", 1, |call| reduce::<R>(call, false)),
        ("reduceRight", 1, |call| reduce::<R>(call, true)),
        ("reverse", 0, |call| {
            let (object, length) = R::writable(call)?;
            if with_dense(&object, |elements| elements.reverse()).is_some() {
                return Ok(object.into());
            }
            for lower in 0..length / 2 {
                let upper = length - lower - 1;
                let low = present(&object, lower)?;
                let high = present(&object, upper)?;
                if low.is_none() && high.is_none() {
                    continue;
                }
                put_or_delete(&object, lower, high)?;
                put_or_delete(&object, upper, low)?;
            }
            Ok(object.into())
        }),
        ("some", 1, |call| {
            Ok(find_with::<R>(call, |result| result)?.is_some().into())
        }),
        ("toLocaleString", 0, |call| {
            let (object, length) = R::receiver(call)?;
            // ECMA-402 passes both on, given or not.
            let arguments = [call.argument(0), call.argument(1)];
            Ok(join(&object, length, &",".into(), |value| {
                to_string(&invoke(value, &key!("toLocaleString"), &arguments)?)
            })?
            .into())
        }),
    ]
}

/// What a method takes `this` for.
pub(super) trait Receiver {
    /// The object that `this` is, and its length.
    fn receiver(call: &Call<'_>) -> Completion<(Object, usize)>;

    /// The same for a method that writes to it.
    fn writable(call: &Call<'_>) -> Completion<(Object, usize)> {
        Self::receiver(call)
    }

    /// The element that a callback gets for `index`. `None` if it gets no call.
    fn element(object: &Object, index: usize) -> Completion<Option<Value>>;

    /// What `indexOf` returns for a value among the elements in `range`, if that needs no look at
    /// each element.
    fn find(_object: &Object, _range: Range<usize>, _search: &Value) -> Option<f64> {
        None
    }
}

/// Any object, with a `length` property and maybe holes.
struct ArrayLike;

impl Receiver for ArrayLike {
    fn receiver(call: &Call<'_>) -> Completion<(Object, usize)> {
        let (object, length) = this_array_like(call)?;
        Ok((object.into_owned(), length))
    }

    fn element(object: &Object, index: usize) -> Completion<Option<Value>> {
        present(object, index)
    }
}

/// Calls `visit` with each element that `R` has.
fn for_each<R: Receiver>(
    object: &Object,
    length: usize,
    mut visit: impl FnMut(usize, Value) -> Completion<()>,
) -> Completion<()> {
    for index in 0..length {
        if let Some(value) = R::element(object, index)? {
            visit(index, value)?;
        }
    }
    Ok(())
}

fn this_array_like<'c>(call: &'c Call<'_>) -> Completion<(Cow<'c, Object>, usize)> {
    let object = object_for(call.this)?;
    let length = length_of_array_like(&object)?;
    Ok((object, length))
}

/// The function that a method calls for the elements of an array.
struct Visitor<'c> {
    function: Value,
    this: &'c Value,
    array: Value,
}

impl<'c> Visitor<'c> {
    /// The function and the `this` value that a call of a method gives for `array`.
    fn new(call: &'c Call<'_>, array: &Object) -> Completion<Self> {
        Ok(Self {
            function: callback(call, 0)?,
            this: call.borrowed(1),
            array: array.into(),
        })
    }

    /// Calls it.
    #[inline]
    fn visit(&self, value: &Value, index: usize) -> Completion {
        let index = Value::from(index);
        let arguments = Lent::new([value, &index, &self.array]);
        call(&self.function, self.this, &arguments)
    }
}

/// `Get(object, index)`.
fn at(object: &Object, index: usize) -> Completion {
    if let Some(array) = object.as_array()
        && let Ok(index) = u32::try_from(index)
        && let Some(value) = array.get(index)
    {
        return Ok(value);
    }
    get_element(&object.into(), length_to_number(index))
}

/// The element at `index`, if `HasProperty` says there is one.
pub(super) fn present(object: &Object, index: usize) -> Completion<Option<Value>> {
    if let Some(array) = object.as_array()
        && let Ok(index) = u32::try_from(index)
        && let Some(value) = array.get(index)
    {
        return Ok(Some(value));
    }
    if let Slots::TypedArray(array) = object.slots() {
        return Ok(array.get(index));
    }
    let key = PropertyKey::from_index(index);
    if let Slots::Arguments(arguments) = object.slots()
        && let Some(value) = arguments.first(&key)
    {
        return Ok(Some(value));
    }
    if object.has_property(&key)? {
        object.get(&key, &object.into()).map(Some)
    } else {
        Ok(None)
    }
}

pub(crate) fn for_each_present(
    object: &Object,
    length: usize,
    mut visit: impl FnMut(usize, Value) -> Completion<()>,
) -> Completion<()> {
    for index in 0..length {
        if let Some(value) = present(object, index)? {
            visit(index, value)?;
        }
    }
    Ok(())
}

fn put_or_delete(object: &Object, index: usize, value: Option<Value>) -> Completion<()> {
    let key = PropertyKey::from_index(index);
    match value {
        Some(value) => set(object, &key, value),
        None => delete_property_or_throw(object, &key),
    }
}

fn set_length(object: &Object, length: usize) -> Completion<()> {
    if object
        .as_array()
        .is_some_and(|array| array.length() as usize == length && array.length_writable.get())
    {
        return Ok(());
    }
    set(object, &key!("length"), length.into())
}

/// Changes the elements of an array directly, where that can't be told from doing it with
/// `Get`, `Set` and `DeletePropertyOrThrow`: they are dense, without holes.
fn with_dense<R>(object: &Object, change: impl FnOnce(&mut Vec<Option<Value>>) -> R) -> Option<R> {
    let Array {
        elements,
        length_writable,
    } = object.as_array()?;
    if !object.inherits_no_elements() {
        return None;
    }
    object.add_candidate();
    match &mut *elements.borrow_mut() {
        Elements::Dense(elements)
            if length_writable.get() && elements.iter().all(Option::is_some) =>
        {
            Some(change(elements))
        }
        _ => None,
    }
}

fn append(object: &Object, index: usize, value: Value) -> Completion<()> {
    let value = match u32::try_from(index) {
        Ok(index) => match object.store_element(index, value) {
            Ok(()) => return Ok(()),
            Err(value) => value,
        },
        Err(_) => value,
    };
    create_data_property_or_throw(object, &PropertyKey::from_index(index), value)
}

/// `ArraySpeciesCreate`.
fn array_species_create(original: &Object, length: usize) -> Completion<Object> {
    create_of_species(array_species(original)?, length)
}

/// The second half of [`array_species_create`].
fn create_of_species(species: Option<Value>, length: usize) -> Completion<Object> {
    let Some(species) = species else {
        return array_create(length_to_number(length), None);
    };
    match species.as_constructor() {
        Some(constructor) => constructor.construct(&[length.into()], constructor),
        None => Err(error::type_error(
            "object.constructor[Symbol.species] is not a constructor",
        )),
    }
}

/// The constructor that [`array_species_create`] calls, unless it makes an ordinary array.
fn array_species(original: &Object) -> Completion<Option<Value>> {
    let intrinsics = intrinsics();
    if !is_array(&original.into())? {
        return Ok(None);
    }
    let mut constructor = original.read(site!("constructor"))?;
    if constructor == intrinsics.array() {
        return Ok(None);
    }
    if let Some(object) = constructor.as_constructor() {
        let realm = function_realm(object)?;
        if !std::ptr::eq(realm, intrinsics) && *object == realm.array() {
            return Ok(None);
        }
    }
    if matches!(constructor, Value::Object(_)) {
        constructor = get_v_at(&constructor, symbol_site!(species))?;
        if constructor.is_nullish() {
            constructor = Value::Undefined;
        }
    }
    Ok((!constructor.is_undefined()).then_some(constructor))
}

impl PartialEq<Object> for Value {
    fn eq(&self, other: &Object) -> bool {
        matches!(self, Self::Object(object) if object == other)
    }
}

/// A new object of the constructor `this`, or an array if it isn't one.
fn construct_or_create(this: &Value, length: Option<usize>) -> Completion<Object> {
    match this.as_constructor() {
        Some(constructor) if *constructor != intrinsics().array() => {
            let arguments: Vec<Value> = length.map(Value::from).into_iter().collect();
            constructor.construct(&arguments, constructor)
        }
        _ => array_create(length.map_or(0.0, length_to_number), None),
    }
}

fn from(call: &Call<'_>) -> Completion {
    let items = call.argument(0);
    let mapper = match call.argument(1) {
        Value::Undefined => None,
        _ => Some(callback(call, 1)?),
    };
    let map = |value: Value, index: usize| match &mapper {
        Some(mapper) => self::call(mapper, call.borrowed(2), &[value, index.into()]),
        None => Ok(value),
    };
    let method = get_method_at(&items, symbol_site!(iterator))?;
    if !method.is_undefined() {
        let array = construct_or_create(call.this, None)?;
        let mut iterator = get_iterator_with(&items, &method)?;
        if mapper.is_none()
            && *call.this == intrinsics().array()
            && let Some(elements) = iterator.take_dense()
        {
            return Ok(create_array_from_list(elements).into());
        }
        let mut index = 0;
        while let Some(value) = iterator.step_value()? {
            map(value, index)
                .and_then(|value| append(&array, index, value))
                .map_err(|throw| iterator.close_after_throw(throw))?;
            index += 1;
        }
        set_length(&array, index)?;
        return Ok(array.into());
    }
    let source = to_object(&items)?;
    let length = length_of_array_like(&source)?;
    let array = construct_or_create(call.this, Some(length))?;
    for index in 0..length {
        append(&array, index, map(at(&source, index)?, index)?)?;
    }
    set_length(&array, length)?;
    Ok(array.into())
}

fn from_async(call: &Call<'_>) -> Completion {
    let (this, items, this_argument) = (call.this.clone(), call.argument(0), call.argument(2));
    let mapper = match call.argument(1) {
        Value::Undefined => Ok(None),
        _ => callback(call, 1).map(Some),
    };
    crate::async_function_start(|coroutine| async move {
        let mapper = mapper?;
        let Some(mut iterator) = crate::get_async_iterator_if_any(&items)? else {
            let source = to_object(&items)?;
            let length = length_of_array_like(&source)?;
            let array = construct_or_create(&this, Some(length))?;
            for index in 0..length {
                let mut value = coroutine.await_value(at(&source, index)?).await?;
                if let Some(mapper) = &mapper {
                    let mapped = self::call(mapper, &this_argument, &[value, index.into()])?;
                    value = coroutine.await_value(mapped).await?;
                }
                append(&array, index, value)?;
            }
            set_length(&array, length)?;
            return Ok(array.into());
        };
        let array = construct_or_create(&this, None)?;
        let mut index = 0;
        loop {
            let result = coroutine.await_value(iterator.start_next()?).await?;
            let Some(mut value) = iterator.complete_next(&result)? else {
                set_length(&array, index)?;
                return Ok(array.into());
            };
            let mut added = Ok(());
            if let Some(mapper) = &mapper {
                let mapped = self::call(mapper, &this_argument, &[value.clone(), index.into()]);
                match mapped {
                    Ok(mapped) => match coroutine.await_value(mapped).await {
                        Ok(mapped) => value = mapped,
                        Err(throw) => added = Err(throw),
                    },
                    Err(throw) => added = Err(throw),
                }
            }
            if let Err(throw) = added.and_then(|()| append(&array, index, value)) {
                if let Ok(Some(closing)) = iterator.call_return() {
                    let _ = coroutine.await_value(closing).await;
                }
                return Err(throw.into());
            }
            index += 1;
        }
    })
}

fn concat(call: &Call<'_>) -> Completion {
    let object = to_object(call.this)?;
    let species = array_species(&object)?;
    // Only this function has the result until it returns.
    let is_new = species.is_none();
    let result = create_of_species(species, 0)?;
    let mut count = 0;
    for item in std::iter::once(&Value::from(&object)).chain(call.arguments) {
        let spreadable = is_concat_spreadable(item)?;
        if let Value::Object(source) = item
            && spreadable
        {
            let length = length_of_array_like(source)?;
            check_array_like_length(count + length)?;
            if is_new && append_dense(&result, count, source) {
                count += length;
                continue;
            }
            for_each_present(source, length, |index, value| {
                append(&result, count + index, value)
            })?;
            count += length;
        } else {
            check_array_like_length(count + 1)?;
            append(&result, count, item.clone())?;
            count += 1;
        }
    }
    set_length(&result, count)?;
    Ok(result.into())
}

/// Adds the elements of an array without holes to `result`, another array that has `count` of them,
/// and says whether it could.
fn append_dense(result: &Object, count: usize, source: &Object) -> bool {
    let (Some(result), Some(source)) = (result.as_array(), source.as_array()) else {
        return false;
    };
    match (
        &mut *result.elements.borrow_mut(),
        &*source.elements.borrow(),
    ) {
        (Elements::Dense(all), Elements::Dense(more))
            if all.len() == count && more.iter().all(Option::is_some) =>
        {
            all.extend_from_slice(more);
            true
        }
        _ => false,
    }
}

fn copy_within(call: &Call<'_>) -> Completion {
    let (object, length) = this_array_like(call)?;
    let to = relative_index(call.borrowed(0), length, 0)?;
    let from = relative_index(call.borrowed(1), length, 0)?;
    let end = relative_index(call.borrowed(2), length, length)?;
    let count = end.saturating_sub(from).min(length - to);
    let mut copy = |offset: usize| {
        let value = present(&object, from + offset)?;
        put_or_delete(&object, to + offset, value)
    };
    if from < to {
        (0..count).rev().try_for_each(&mut copy)?;
    } else {
        (0..count).try_for_each(&mut copy)?;
    }
    Ok(object.into_owned().into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Search {
    First,
    Last,
}

/// The first element present for which the callback's result satisfies `test`.
fn find_with<R: Receiver>(
    call: &Call<'_>,
    test: impl Fn(bool) -> bool,
) -> Completion<Option<usize>> {
    let (object, length) = R::receiver(call)?;
    let predicate = Visitor::new(call, &object)?;
    for index in 0..length {
        if let Some(value) = R::element(&object, index)?
            && test(to_boolean(&predicate.visit(&value, index)?))
        {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

/// `FindViaPredicate`, which visits holes too.
fn find_any<R: Receiver>(call: &Call<'_>, from: Search) -> Completion<Option<(usize, Value)>> {
    let (object, length) = R::receiver(call)?;
    let predicate = Visitor::new(call, &object)?;
    for step in 0..length {
        let index = if from == Search::First {
            step
        } else {
            length - 1 - step
        };
        let value = at(&object, index)?;
        if to_boolean(&predicate.visit(&value, index)?) {
            return Ok(Some((index, value)));
        }
    }
    Ok(None)
}

#[expect(clippy::unnecessary_wraps, reason = "it ends built-in functions")]
pub(super) fn index_or_minus_one(found: Option<(usize, Value)>) -> Completion {
    Ok(found.map_or(Value::from(-1), |(index, _)| index.into()))
}

/// `FlattenIntoArray`. Returns the next target index.
fn flatten(
    target: &Object,
    source: &Object,
    length: usize,
    mut count: usize,
    depth: f64,
) -> Completion<usize> {
    for_each_present(source, length, |_, value| {
        if let Value::Object(inner) = &value
            && depth > 0.0
            && is_array(&value)?
        {
            count = flatten(
                target,
                inner,
                length_of_array_like(inner)?,
                count,
                depth - 1.0,
            )?;
        } else {
            append(target, count, value)?;
            count += 1;
        }
        Ok(())
    })?;
    Ok(count)
}

// Arrays being joined: one inside itself is left out, as in V8.
thread_local!(static JOINING: RefCell<Vec<Object>> = RefCell::default());

fn join(
    object: &Object,
    length: usize,
    separator: &JsString,
    show: impl Fn(&Value) -> Completion<JsString>,
) -> Completion<JsString> {
    if JOINING.with_borrow(|joining| joining.contains(object)) {
        return Ok(JsString::empty());
    }
    JOINING.with_borrow_mut(|joining| joining.push(object.clone()));
    let joined = (|| {
        let mut text = StringBuilder::default();
        let mut total = 0;
        for index in 0..length {
            if index > 0 {
                text.push(separator);
                total += separator.len();
            }
            let value = at(object, index)?;
            if !value.is_nullish() {
                let shown = show(&value)?;
                total += shown.len();
                text.push(&shown);
            }
            check_length(total)?;
        }
        Ok(text.finish())
    })();
    JOINING.with_borrow_mut(Vec::pop);
    joined
}

fn reduce<R: Receiver>(call: &Call<'_>, from_right: bool) -> Completion {
    let (object, length) = R::receiver(call)?;
    let reducer = callback(call, 0)?;
    let visited = Value::from(&object);
    let mut accumulator = call.arguments.get(1).cloned();
    for step in 0..length {
        let index = if from_right { length - 1 - step } else { step };
        let Some(value) = R::element(&object, index)? else {
            continue;
        };
        accumulator = Some(match accumulator {
            None => value,
            Some(accumulator) => self::call(
                &reducer,
                &Value::Undefined,
                &Lent::new([&accumulator, &value, &index.into(), &visited]),
            )?,
        });
    }
    accumulator.ok_or_else(|| error::type_error("Reduce of empty array with no initial value"))
}

fn comparator(call: &Call<'_>) -> Completion {
    let comparator = call.argument(0);
    if !comparator.is_undefined() && comparator.as_callable().is_none() {
        return Err(error::type_error(
            "The comparison function must be either a function or undefined",
        ));
    }
    Ok(comparator)
}

/// Sorts what an object has below `length` with `sort`.
pub(super) fn sort_elements(
    object: &Object,
    length: usize,
    sort: impl FnOnce(Vec<Value>) -> Completion<Vec<Value>>,
) -> Completion<()> {
    let mut values = Vec::new();
    for_each_present(object, length, |_, value| {
        values.push(value);
        Ok(())
    })?;
    let count = values.len();
    for (index, value) in sort(values)?.into_iter().enumerate() {
        set(object, &PropertyKey::from_index(index), value)?;
    }
    for index in count..length {
        delete_property_or_throw(object, &PropertyKey::from_index(index))?;
    }
    Ok(())
}

/// `SortIndexedProperties` and `CompareArrayElements`: a stable sort, `undefined` last.
pub(super) fn sort(values: Vec<Value>, comparator: &Value) -> Completion<Vec<Value>> {
    if comparator.is_undefined() {
        return sort_as_text(values);
    }
    sort_with(values, |arguments| {
        call(comparator, &Value::Undefined, arguments)
    })
}

/// [`sort`] with a function to compare with.
pub(super) fn sort_with(
    mut values: Vec<Value>,
    compare: impl Fn(&[Value]) -> Completion,
) -> Completion<Vec<Value>> {
    let count = values.len();
    values.retain(|value| !value.is_undefined());
    let mut values = merge_sort(values, &mut |later, earlier| {
        Ok(to_number(&compare(&Lent::new([later, earlier]))?)? < 0.0)
    })?;
    values.resize(count, Value::Undefined);
    Ok(values)
}

fn sort_as_text(mut values: Vec<Value>) -> Completion<Vec<Value>> {
    let count = values.len();
    values.retain(|value| !value.is_undefined());
    if values.iter().all(|value| matches!(value, Value::String(_))) {
        values.sort_by(|a, b| match (a, b) {
            (Value::String(a), Value::String(b)) => a.cmp(b),
            _ => std::cmp::Ordering::Equal,
        });
    } else {
        let mut keyed = Vec::new();
        for value in values {
            keyed.push((to_string(&value)?, value));
        }
        keyed.sort_by(|(a, _), (b, _)| a.cmp(b));
        values = keyed.into_iter().map(|(_, value)| value).collect();
    }
    values.resize(count, Value::Undefined);
    Ok(values)
}

/// The elements of an array that aren't holes, with their indexes, and its length.
pub(crate) type Present<T> = (Vec<(usize, T)>, usize);

/// What `concat` adds of a value that is spreadable: the elements that aren't holes, with their indexes,
/// and the length. The result has `before` elements already.
pub(crate) fn concat_elements(item: &Value, before: usize) -> Completion<Option<Present<Value>>> {
    let Value::Object(source) = item else {
        return Ok(None);
    };
    if !is_concat_spreadable(item)? {
        return Ok(None);
    }
    let length = length_of_array_like(source)?;
    check_array_like_length(before.saturating_add(length))?;
    let mut elements = Vec::new();
    for_each_present(source, length, |index, value| {
        elements.push((index, value));
        Ok(())
    })?;
    Ok(Some((elements, length)))
}

/// `IsConcatSpreadable`.
fn is_concat_spreadable(item: &Value) -> Completion<bool> {
    Ok(match item {
        Value::Object(_) => match get_v_at(item, symbol_site!(is_concat_spreadable))? {
            Value::Undefined => is_array(item)?,
            spreadable => to_boolean(&spreadable),
        },
        _ => false,
    })
}

/// Sorts with a comparison that can throw. `moves(later, earlier)` says whether the value that
/// comes later belongs before the other. V8 asks that too, which matters for comparisons that
/// aren't consistent, such as `(a, b) => a > b`.
pub(crate) fn merge_sort<T>(
    mut values: Vec<T>,
    moves: &mut impl FnMut(&T, &T) -> Completion<bool>,
) -> Completion<Vec<T>> {
    if values.len() <= 10 {
        for end in 1..values.len() {
            let mut index = end;
            while index > 0 && moves(&values[index], &values[index - 1])? {
                values.swap(index - 1, index);
                index -= 1;
            }
        }
        return Ok(values);
    }
    let right = values.split_off(values.len() / 2);
    let left = merge_sort(values, moves)?;
    let right = merge_sort(right, moves)?;
    let mut merged = Vec::with_capacity(left.len() + right.len());
    let (mut left, mut right) = (left.into_iter().peekable(), right.into_iter().peekable());
    while let (Some(a), Some(b)) = (left.peek(), right.peek()) {
        let next = if moves(b, a)? {
            right.next()
        } else {
            left.next()
        };
        merged.extend(next);
    }
    merged.extend(left);
    merged.extend(right);
    Ok(merged)
}

/// Where `splice` starts, and how many elements it removes.
fn splice_range(call: &Call<'_>, length: usize) -> Completion<(usize, usize)> {
    let start = relative_index(call.borrowed(0), length, 0)?;
    let count = match call.arguments.len() {
        0 => 0,
        1 => length - start,
        _ => crate::number_to_index(
            to_integer_or_infinity(call.borrowed(1))?.clamp(0.0, length_to_number(length - start)),
        ),
    };
    Ok((start, count))
}

fn splice(call: &Call<'_>) -> Completion {
    let (object, length) = this_array_like(call)?;
    let (start, removed) = splice_range(call, length)?;
    let items = call.arguments.get(2..).unwrap_or(&[]);
    check_array_like_length(length - removed + items.len())?;
    let result = array_species_create(&object, removed)?;
    let spliced = with_dense(&object, |elements| {
        (elements.len() == length).then(|| {
            elements
                .splice(start..start + removed, items.iter().cloned().map(Some))
                .flatten()
                .collect::<Vec<_>>()
        })
    });
    if let Some(Some(values)) = spliced {
        for (index, value) in values.into_iter().enumerate() {
            append(&result, index, value)?;
        }
        set_length(&result, removed)?;
        return Ok(result.into());
    }
    for index in 0..removed {
        if let Some(value) = present(&object, start + index)? {
            append(&result, index, value)?;
        }
    }
    set_length(&result, removed)?;
    let mut shift = |index: usize| {
        let value = present(&object, index + removed)?;
        put_or_delete(&object, index + items.len(), value)
    };
    if items.len() < removed {
        (start..length - removed).try_for_each(&mut shift)?;
        for index in (length - removed + items.len()..length).rev() {
            delete_property_or_throw(&object, &PropertyKey::from_index(index))?;
        }
    } else if items.len() > removed {
        (start..length - removed).rev().try_for_each(&mut shift)?;
    }
    for (index, item) in items.iter().enumerate() {
        set(
            &object,
            &PropertyKey::from_index(start + index),
            item.clone(),
        )?;
    }
    set_length(&object, length - removed + items.len())?;
    Ok(result.into())
}
