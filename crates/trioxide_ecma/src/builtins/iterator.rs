//! `Iterator`, its helpers and the built-in iterators (ECMA-262 §27.1).

use std::{
    cell::{OnceCell, RefCell},
    fmt,
};

use crate::{
    Attributes, Call, Completion, Iterator, Object, PropertyKey, Symbol, Throw, Value,
    builtins::{Slots, callback, collections::Cursor},
    call, create_array_from_list, create_iter_result_object, error,
    function::{self, get_prototype_from_constructor},
    get_iterator_direct, key,
    operations::{create_entry, get_method_at},
    realm::{Intrinsics, intrinsics},
    site,
    site::symbol_site,
    to_boolean, to_integer_or_infinity, to_number,
    trace::{Trace, Tracer},
};

/// The kinds of built-in iterators: each has its own prototype. The last has no steps of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Brand {
    Array,
    String,
    Map,
    Set,
    RegExpString,
    Helper,
    WrapForValid,
}

/// What gives an iterator's values.
enum Source {
    Closure(Box<dyn FnMut() -> Completion<Option<Value>>>),
    Collection(Cursor, Items),
}

/// What an iterator over a `Map` or `Set` gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Items {
    Keys,
    Values,
    Entries,
    /// The entries of a `Set`: each value twice.
    Pairs,
}

impl Items {
    fn of(self, (key, value): (Value, Value)) -> Value {
        match self {
            Self::Keys => key,
            Self::Values => value,
            Self::Entries | Self::Pairs => {
                let (key, value) = self.entry((key, value));
                create_entry(key, value)
            }
        }
    }

    fn entry(self, (key, value): (Value, Value)) -> (Value, Value) {
        let value = if self == Self::Pairs {
            key.clone()
        } else {
            value
        };
        (key, value)
    }

    fn are_entries(self) -> bool {
        matches!(self, Self::Entries | Self::Pairs)
    }
}

/// A built-in iterator's internal slots.
pub(crate) struct BuiltinIterator {
    brand: Brand,
    /// `None` once it is done.
    source: RefCell<Option<Source>>,
    /// What `return` closes.
    underlying: Vec<Value>,
    /// What it gives, if it is over a `Map` or `Set`.
    items: Option<Items>,
}

impl BuiltinIterator {
    /// The values left of an iterator over a `Map` or `Set`, and which it is.
    pub(crate) fn preview(&self) -> Option<(&'static str, bool, Vec<Value>)> {
        let name = if self.brand == Brand::Map {
            "Map"
        } else {
            "Set"
        };
        let is_entries = self.items?.are_entries();
        let values = match &*self.source.borrow() {
            Some(Source::Collection(cursor, items)) => {
                let mut cursor = cursor.fork();
                std::iter::from_fn(|| cursor.next().map(|entry| items.of(entry))).collect()
            }
            _ => Vec::new(),
        };
        Some((name, is_entries, values))
    }

    /// Whether a function is the original `next` of such iterators.
    pub(crate) fn is_original_next(&self, function: &Object) -> bool {
        self.brand.is_original_next(function)
    }

    /// The next value, or `None` when it is done.
    pub(crate) fn advance(&self) -> Completion<Option<Value>> {
        let Ok(mut slot) = self.source.try_borrow_mut() else {
            return Err(error::type_error("Generator is already running"));
        };
        let value = match &mut *slot {
            Some(Source::Closure(next)) => next(),
            Some(Source::Collection(cursor, items)) => Ok(cursor.next().map(|it| items.of(it))),
            None => Ok(None),
        };
        if !matches!(value, Ok(Some(_))) {
            *slot = None;
        }
        value
    }

    /// Whether it gives the entries of a `Map` or `Set`.
    pub(crate) fn has_entries(&self) -> bool {
        self.items.is_some_and(Items::are_entries)
    }

    /// The next entry of one that [has them](Self::has_entries), without an array for it.
    pub(crate) fn advance_entry(&self) -> Option<(Value, Value)> {
        let mut slot = self.source.borrow_mut();
        let entry = match &mut *slot {
            Some(Source::Collection(cursor, items)) => cursor.next().map(|it| items.entry(it)),
            _ => None,
        };
        if entry.is_none() {
            *slot = None;
        }
        entry
    }
}

impl Trace for BuiltinIterator {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        // `source` can't be looked into.
        self.underlying.trace(tracer);
    }
}

impl fmt::Debug for BuiltinIterator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("BuiltinIterator").field(&self.brand).finish()
    }
}

/// `CreateIteratorFromClosure`.
pub(crate) fn create(
    brand: Brand,
    next: impl FnMut() -> Completion<Option<Value>> + 'static,
) -> Value {
    create_over(brand, Vec::new(), next)
}

/// An iterator over a `Map` or `Set`.
pub(crate) fn over_collection(brand: Brand, cursor: Cursor, items: Items) -> Value {
    let source = Source::Collection(cursor, items);
    build(brand, Vec::new(), Some(items), source)
}

fn create_over(
    brand: Brand,
    underlying: Vec<Value>,
    next: impl FnMut() -> Completion<Option<Value>> + 'static,
) -> Value {
    build(brand, underlying, None, Source::Closure(Box::new(next)))
}

fn build(brand: Brand, underlying: Vec<Value>, items: Option<Items>, source: Source) -> Value {
    let intrinsics = intrinsics();
    let prototype = match brand {
        Brand::Array => &intrinsics.array_iterator_prototype,
        Brand::String => &intrinsics.string_iterator_prototype,
        Brand::Map => &intrinsics.map_iterator_prototype,
        Brand::Set => &intrinsics.set_iterator_prototype,
        Brand::RegExpString => &intrinsics.regexp_string_iterator_prototype,
        Brand::Helper => &intrinsics.iterator_helper_prototype,
        Brand::WrapForValid => &intrinsics.wrap_for_valid_iterator_prototype,
    };
    Object::with_slots(
        Some(prototype.clone()),
        Slots::Iterator(Box::new(BuiltinIterator {
            brand,
            source: RefCell::new(Some(source)),
            underlying,
            items,
        })),
    )
    .into()
}

fn this_iterator(this: &Value, brand: Brand) -> Completion<&BuiltinIterator> {
    match this.as_object().map(Object::slots) {
        Some(Slots::Iterator(iterator)) if iterator.brand == brand => Ok(iterator),
        _ => Err(super::incompatible_receiver("next", this)),
    }
}

fn step(iterator: &BuiltinIterator) -> Completion {
    let value = iterator.advance()?;
    let done = value.is_none();
    Ok(create_iter_result_object(value.into(), done))
}

thread_local!(static ORIGINAL_NEXT: [OnceCell<Object>; Brand::Helper as usize + 1] =
    const { [const { OnceCell::new() }; Brand::Helper as usize + 1] });

impl Brand {
    /// Whether a function is the original `next` of iterators of this kind.
    pub(crate) fn is_original_next(self, function: &Object) -> bool {
        ORIGINAL_NEXT.with(|all| all.get(self as usize)?.get().map(|next| next == function))
            == Some(true)
    }

    /// Defines `next` of such iterators.
    fn define_next(self, prototype: &Object, code: function::Code) {
        let next = function::builtin("next", 0, code);
        prototype.define(key!("next"), (&next).into(), Attributes::HIDDEN);
        ORIGINAL_NEXT.with(|all| all[self as usize].set(next).expect("set up once"));
    }
}

pub(super) fn set_up(realm: &Intrinsics) {
    Brand::Array.define_next(&realm.array_iterator_prototype, |call| {
        step(this_iterator(call.this, Brand::Array)?)
    });
    Brand::String.define_next(&realm.string_iterator_prototype, |call| {
        step(this_iterator(call.this, Brand::String)?)
    });
    Brand::Map.define_next(&realm.map_iterator_prototype, |call| {
        step(this_iterator(call.this, Brand::Map)?)
    });
    Brand::Set.define_next(&realm.set_iterator_prototype, |call| {
        step(this_iterator(call.this, Brand::Set)?)
    });
    Brand::RegExpString.define_next(&realm.regexp_string_iterator_prototype, |call| {
        step(this_iterator(call.this, Brand::RegExpString)?)
    });
    Brand::Helper.define_next(&realm.iterator_helper_prototype, |call| {
        step(this_iterator(call.this, Brand::Helper)?)
    });
    for (prototype, tag) in [
        (
            &realm.regexp_string_iterator_prototype,
            "RegExp String Iterator",
        ),
        (&realm.array_iterator_prototype, "Array Iterator"),
        (&realm.string_iterator_prototype, "String Iterator"),
        (&realm.map_iterator_prototype, "Map Iterator"),
        (&realm.set_iterator_prototype, "Set Iterator"),
        (&realm.iterator_helper_prototype, "Iterator Helper"),
    ] {
        prototype.to_string_tag(tag);
    }
    realm
        .iterator_helper_prototype
        .methods(&[("return", 0, |call| {
            let iterator = this_iterator(call.this, Brand::Helper)?;
            let Ok(mut slot) = iterator.source.try_borrow_mut() else {
                return Err(error::type_error("Generator is already running"));
            };
            if slot.take().is_some() {
                drop(slot);
                for underlying in &iterator.underlying {
                    get_iterator_direct(underlying.clone())?.close()?;
                }
            }
            Ok(create_iter_result_object(Value::Undefined, true))
        })]);
    realm.wrap_for_valid_iterator_prototype.methods(&[
        ("next", 0, |call| {
            let iterator = this_iterator(call.this, Brand::WrapForValid)?;
            crate::invoke(&iterator.underlying[0], &key!("next"), &[])
        }),
        ("return", 0, |call| {
            let iterator = &this_iterator(call.this, Brand::WrapForValid)?.underlying[0];
            let method = get_method_at(iterator, site!("return"))?;
            if method.is_undefined() {
                return Ok(create_iter_result_object(Value::Undefined, true));
            }
            self::call(&method, iterator, &[])
        }),
    ]);
    set_up_iterator(realm);
}

fn set_up_iterator(realm: &Intrinsics) {
    let prototype = &realm.iterator_prototype;
    let constructor = realm.constructor("Iterator", 0, prototype, |call| match call.new_target {
        Some(new_target) if new_target != call.function => {
            let prototype =
                get_prototype_from_constructor(new_target, &intrinsics().iterator_prototype)?;
            Ok(Object::create(Some(prototype)).into())
        }
        _ => Err(error::type_error(if call.new_target.is_some() {
            "Abstract class Iterator not directly constructable"
        } else {
            "Constructor Iterator requires 'new'"
        })),
    });
    constructor.methods(&[
        ("concat", 0, |call| {
            let mut parts = Vec::new();
            for item in call.arguments {
                if !matches!(item, Value::Object(_)) {
                    return Err(not_an_object(item));
                }
                let method = get_method_at(item, symbol_site!(iterator))?;
                if method.is_undefined() {
                    return Err(error::type_error(&format!(
                        "{} is not iterable",
                        error::describe(item)
                    )));
                }
                parts.push((item.clone(), method));
            }
            let mut parts = parts.into_iter();
            let mut current: Option<Iterator> = None;
            Ok(create(Brand::Helper, move || {
                loop {
                    if let Some(iterator) = &mut current
                        && let Some(value) = iterator.step_value()?
                    {
                        return Ok(Some(value));
                    }
                    let Some((item, method)) = parts.next() else {
                        return Ok(None);
                    };
                    current = Some(crate::get_iterator_from_method(&item, &method)?);
                }
            }))
        }),
        ("from", 1, |call| {
            let value = call.argument(0);
            let iterator = get_iterator_flattenable(&value, true)?.iterator;
            let Value::Object(object) = &iterator else {
                unreachable!("iterators are objects");
            };
            let mut parent = object.get_prototype_of()?;
            while let Some(ancestor) = parent {
                if ancestor == intrinsics().iterator_prototype {
                    return Ok(iterator);
                }
                parent = ancestor.get_prototype_of()?;
            }
            Ok(create_over(Brand::WrapForValid, vec![iterator], || {
                Ok(None)
            }))
        }),
    ]);
    prototype.symbol_method(Symbol::iterator(), 0, |call| Ok(call.this.clone()));
    prototype.symbol_method(Symbol::dispose(), 0, |call| {
        let method = get_method_at(call.this, site!("return"))?;
        if !method.is_undefined() {
            self::call(&method, call.this, &[])?;
        }
        Ok(Value::Undefined)
    });
    // Assigning to these on an iterator defines the property there (SetterThatIgnoresPrototypeProperties).
    prototype.accessor(
        key!("constructor"),
        |_| crate::get_v_at(&(&intrinsics().global).into(), site!("Iterator")),
        Some(|call| set_own(call, &key!("constructor"))),
    );
    prototype.accessor(
        Symbol::to_string_tag(),
        |_| Ok("Iterator".into()),
        Some(|call| set_own(call, &Symbol::to_string_tag().into())),
    );
    prototype.methods(&[
        ("drop", 1, |call| {
            let (mut iterator, mut remaining) = this_and_limit(call)?;
            Ok(helper(&iterator.clone(), move || {
                while remaining > 0.0 {
                    remaining -= 1.0;
                    if iterator.step_value()?.is_none() {
                        return Ok(None);
                    }
                }
                iterator.step_value()
            }))
        }),
        ("every", 1, |call| {
            consume(
                call,
                |result, _| (!to_boolean(result)).then_some(false.into()),
                true.into(),
            )
        }),
        ("filter", 1, |call| {
            let (mut iterator, predicate) = this_and_callback(call)?;
            let mut index = 0_usize;
            Ok(helper(&iterator.clone(), move || {
                while let Some(value) = iterator.step_value()? {
                    let kept = call_or_close(&iterator, &predicate, &value, &mut index)?;
                    if to_boolean(&kept) {
                        return Ok(Some(value));
                    }
                }
                Ok(None)
            }))
        }),
        ("find", 1, |call| {
            consume(
                call,
                |result, value| to_boolean(result).then(|| value.clone()),
                Value::Undefined,
            )
        }),
        ("flatMap", 1, |call| {
            let (mut iterator, mapper) = this_and_callback(call)?;
            let mut index = 0_usize;
            let mut inner: Option<Iterator> = None;
            Ok(helper(&iterator.clone(), move || {
                loop {
                    if let Some(current) = &mut inner {
                        match current.step_value() {
                            Ok(Some(value)) => return Ok(Some(value)),
                            Ok(None) => inner = None,
                            Err(throw) => return Err(iterator.close_after_throw(throw)),
                        }
                        continue;
                    }
                    let Some(value) = iterator.step_value()? else {
                        return Ok(None);
                    };
                    let mapped = call_or_close(&iterator, &mapper, &value, &mut index)?;
                    inner = Some(
                        get_iterator_flattenable(&mapped, false)
                            .map_err(|throw| iterator.close_after_throw(throw))?,
                    );
                }
            }))
        }),
        ("forEach", 1, |call| {
            consume(call, |_, _| None, Value::Undefined)
        }),
        ("map", 1, |call| {
            let (mut iterator, mapper) = this_and_callback(call)?;
            let mut index = 0_usize;
            Ok(helper(&iterator.clone(), move || {
                let Some(value) = iterator.step_value()? else {
                    return Ok(None);
                };
                call_or_close(&iterator, &mapper, &value, &mut index).map(Some)
            }))
        }),
        ("reduce", 1, |call| {
            let (mut iterator, reducer) = this_and_callback(call)?;
            let mut index = 0_usize;
            let mut accumulator = if let Some(initial) = call.arguments.get(1) {
                initial.clone()
            } else {
                index = 1;
                iterator.step_value()?.ok_or_else(|| {
                    error::type_error("Reduce of a done iterator with no initial value")
                })?
            };
            while let Some(value) = iterator.step_value()? {
                accumulator = self::call(
                    &reducer,
                    &Value::Undefined,
                    &[accumulator, value, index.into()],
                )
                .map_err(|throw| iterator.close_after_throw(throw))?;
                index += 1;
            }
            Ok(accumulator)
        }),
        ("some", 1, |call| {
            consume(
                call,
                |result, _| to_boolean(result).then_some(true.into()),
                false.into(),
            )
        }),
        ("take", 1, |call| {
            let (mut iterator, mut remaining) = this_and_limit(call)?;
            Ok(helper(&iterator.clone(), move || {
                if remaining <= 0.0 {
                    iterator.close()?;
                    return Ok(None);
                }
                remaining -= 1.0;
                iterator.step_value()
            }))
        }),
        ("toArray", 0, |call| {
            let mut iterator = this_direct(call.this)?;
            let mut values = Vec::new();
            while let Some(value) = iterator.step_value()? {
                values.push(value);
            }
            Ok(create_array_from_list(values).into())
        }),
    ]);
}

fn helper(
    underlying: &Iterator,
    next: impl FnMut() -> Completion<Option<Value>> + 'static,
) -> Value {
    create_over(Brand::Helper, vec![underlying.iterator.clone()], next)
}

fn set_own(call: &Call<'_>, key: &PropertyKey) -> Completion {
    let Value::Object(this) = call.this else {
        return Err(not_an_object(call.this));
    };
    if *this == intrinsics().iterator_prototype {
        return Err(error::type_error(
            "Cannot assign to this property on this object",
        ));
    }
    if this.get_own_property(key)?.is_none() {
        crate::create_data_property_or_throw(this, key, call.argument(0))?;
    } else {
        crate::set(this, key, call.argument(0))?;
    }
    Ok(Value::Undefined)
}

fn not_an_object(value: &Value) -> Throw {
    error::type_error(&format!("{} is not an object", error::describe(value)))
}

fn this_direct(this: &Value) -> Completion<Iterator> {
    if !matches!(this, Value::Object(_)) {
        return Err(super::incompatible_receiver("Iterator.prototype", this));
    }
    get_iterator_direct(this.clone())
}

fn this_and_callback(call: &Call<'_>) -> Completion<(Iterator, Value)> {
    if !matches!(call.this, Value::Object(_)) {
        return Err(super::incompatible_receiver(
            "Iterator.prototype",
            call.this,
        ));
    }
    let callback = callback(call, 0).map_err(|throw| close_value(call.this, throw))?;
    Ok((this_direct(call.this)?, callback))
}

/// Closes an iterator whose `next` hasn't been read.
fn close_value(iterator: &Value, throw: Throw) -> Throw {
    if let Ok(method) = get_method_at(iterator, site!("return"))
        && !method.is_undefined()
    {
        let _ = call(&method, iterator, &[]);
    }
    throw
}

fn this_and_limit(call: &Call<'_>) -> Completion<(Iterator, f64)> {
    if !matches!(call.this, Value::Object(_)) {
        return Err(super::incompatible_receiver(
            "Iterator.prototype",
            call.this,
        ));
    }
    let limit = (|| {
        let limit = to_number(call.borrowed(0))?;
        let integer = to_integer_or_infinity(&limit.into())?;
        if limit.is_nan() || integer < 0.0 {
            return Err(error::range_error(&format!(
                "{} must be positive",
                crate::to_string(call.borrowed(0))?
            )));
        }
        Ok(integer)
    })()
    .map_err(|throw| close_value(call.this, throw))?;
    Ok((this_direct(call.this)?, limit))
}

fn call_or_close(
    iterator: &Iterator,
    function: &Value,
    value: &Value,
    index: &mut usize,
) -> Completion {
    let result = call(
        function,
        &Value::Undefined,
        &[value.clone(), (*index).into()],
    );
    *index += 1;
    result.map_err(|throw| iterator.close_after_throw(throw))
}

/// Calls the callback with each value until `stop` gives a result; `default` if it never does.
fn consume(
    call: &Call<'_>,
    stop: impl Fn(&Value, &Value) -> Option<Value>,
    default: Value,
) -> Completion {
    let (mut iterator, function) = this_and_callback(call)?;
    let mut index = 0;
    while let Some(value) = iterator.step_value()? {
        let result = call_or_close(&iterator, &function, &value, &mut index)?;
        if let Some(result) = stop(&result, &value) {
            iterator.close()?;
            return Ok(result);
        }
    }
    Ok(default)
}

/// `GetIteratorFlattenable`.
fn get_iterator_flattenable(value: &Value, strings: bool) -> Completion<Iterator> {
    if !(matches!(value, Value::Object(_)) || strings && matches!(value, Value::String(_))) {
        return Err(not_an_object(value));
    }
    let method = get_method_at(value, symbol_site!(iterator))?;
    let iterator = if method.is_undefined() {
        value.clone()
    } else {
        call(&method, value, &[])?
    };
    if !matches!(iterator, Value::Object(_)) {
        return Err(not_an_object(&iterator));
    }
    get_iterator_direct(iterator)
}
