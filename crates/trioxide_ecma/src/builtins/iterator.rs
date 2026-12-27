//! `Iterator`, its helpers and the built-in iterators (ECMA-262 §27.1).

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::VecDeque,
    fmt,
    rc::Rc,
};

use crate::{
    Attributes, Call, Completion, Iterator, JsString, Object, PropertyKey, StringBuilder, Symbol,
    Throw, Value,
    builtins::{Slots, callback, collections::Cursor},
    call, check_length, create_array_from_list, create_iter_result_object, error,
    function::{self, get_prototype_from_constructor},
    get_iterator_direct, is_integer, key,
    operations::{create_entry, get_method_at},
    realm::{Intrinsics, intrinsics},
    same_value_zero, site,
    site::symbol_site,
    to_boolean, to_integer_or_infinity, to_number, to_string,
    trace::{Trace, Tracer},
};

/// The kinds of built-in iterators: each has its own prototype. The last two have no steps of their
/// own here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Brand {
    Array,
    String,
    Map,
    Set,
    RegExpString,
    Helper,
    WrapForValid,
    /// Over what an interface of the host's has, see [`PairIterators`].
    Pairs,
}

/// A key and its value.
type Entry = (Value, Value);

/// What gives an iterator's values.
enum Source {
    Closure(Box<dyn FnMut() -> Completion<Option<Value>>>),
    /// One that can run while it is already running.
    Shared(Rc<dyn Fn() -> Completion<Option<Value>>>),
    /// The same for entries, whose arrays are only made if something needs them.
    Entries(Rc<dyn Fn() -> Completion<Option<Entry>>>),
    Helper(Box<dyn FnMut(Resumption) -> Completion<Option<Value>>>),
    Collection(Cursor, Items),
    /// What is at an index, and the next one. It goes on if there is more after its end.
    Pairs(PairAt, usize, Items),
}

/// What an object of an interface with pairs has at an index.
type PairAt = Box<dyn Fn(usize) -> Option<Entry>>;

/// What an iterator helper, which the specification makes of a generator, is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resumption {
    /// Its next value.
    Next,
    /// To close what it is over.
    Return,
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
    #[inline]
    pub(crate) fn of(self, (key, value): (Value, Value)) -> Value {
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
    /// What its source has of the program's.
    underlying: Vec<Value>,
    /// Whether it was asked for a value.
    is_started: Cell<bool>,
    /// What it gives, if it is over a `Map` or `Set`.
    items: Option<Items>,
    /// The original `next` of its interface, if it is over the pairs of one.
    next: Option<Object>,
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
        match &self.next {
            Some(next) => next == function,
            None => self.brand.is_original_next(function),
        }
    }

    /// Whether [`PairIterators`] made it.
    pub(crate) fn is_of_host(&self) -> bool {
        self.brand == Brand::Pairs
    }

    /// The next value, or `None` when it is done.
    pub(crate) fn advance(&self) -> Completion<Option<Value>> {
        let Ok(mut slot) = self.source.try_borrow_mut() else {
            return Err(already_running());
        };
        self.is_started.set(true);
        if let Some(Source::Entries(_)) = &*slot {
            drop(slot);
            let entry = self.advance_entry()?;
            return Ok(entry.map(|(key, value)| create_entry(key, value)));
        }
        if let Some(Source::Shared(next)) = &*slot {
            let next = next.clone();
            drop(slot);
            let value = next();
            if !matches!(value, Ok(Some(_))) {
                *self.source.borrow_mut() = None;
            }
            return value;
        }
        let value = match &mut *slot {
            Some(Source::Helper(resume)) => resume(Resumption::Next),
            Some(Source::Closure(next)) => next(),
            Some(Source::Collection(cursor, items)) => Ok(cursor.next().map(|it| items.of(it))),
            Some(Source::Pairs(at, index, items)) => {
                return Ok(next_pair(at, index).map(|it| items.of(it)));
            }
            Some(Source::Shared(_) | Source::Entries(_)) | None => Ok(None),
        };
        if !matches!(value, Ok(Some(_))) {
            *slot = None;
        }
        value
    }

    /// `return` of an iterator helper.
    fn end(&self) -> Completion<()> {
        let Ok(mut slot) = self.source.try_borrow_mut() else {
            return Err(already_running());
        };
        if !self.is_started.get() {
            // It counts as done while it closes what it is over.
            let source = slot.take();
            drop(slot);
            return match source {
                Some(Source::Helper(mut resume)) => resume(Resumption::Return).map(drop),
                _ => Ok(()),
            };
        }
        let closed = match &mut *slot {
            Some(Source::Helper(resume)) => resume(Resumption::Return).map(drop),
            _ => Ok(()),
        };
        *slot = None;
        closed
    }

    /// Whether it gives the entries of a `Map`, a `Set` or an array.
    pub(crate) fn has_entries(&self) -> bool {
        self.items.is_some_and(Items::are_entries)
            || matches!(
                &*self.source.borrow(),
                Some(Source::Entries(_) | Source::Pairs(.., Items::Entries))
            )
    }

    /// The next entry of one that [has them](Self::has_entries), without an array for it.
    pub(crate) fn advance_entry(&self) -> Completion<Option<(Value, Value)>> {
        let mut slot = self.source.borrow_mut();
        if let Some(Source::Entries(next)) = &*slot {
            let next = next.clone();
            drop(slot);
            let entry = next();
            if !matches!(entry, Ok(Some(_))) {
                *self.source.borrow_mut() = None;
            }
            return entry;
        }
        let entry = match &mut *slot {
            Some(Source::Collection(cursor, items)) => cursor.next().map(|it| items.entry(it)),
            Some(Source::Pairs(at, index, _)) => return Ok(next_pair(at, index)),
            _ => None,
        };
        if entry.is_none() {
            *slot = None;
        }
        Ok(entry)
    }
}

fn next_pair(at: &PairAt, index: &mut usize) -> Option<Entry> {
    let pair = at(*index);
    *index += usize::from(pair.is_some());
    pair
}

/// The iterators over the pairs of an interface of the host's (Web IDL §3.7.10).
#[derive(Debug)]
pub struct PairIterators {
    prototype: Object,
    next: Object,
}

impl PairIterators {
    /// Those of the interface `name`, whose prototype gets a `next`.
    pub fn new(prototype: Object, name: &str) -> Self {
        let name = name.to_owned();
        Self::with_error(prototype, move || {
            error::type_error(&format!(
                "'next' called on an object that does not implement interface {name} Iterator."
            ))
        })
    }

    /// The same where `next` throws what `error` makes if it is called on something else.
    pub fn with_error(prototype: Object, error: impl Fn() -> Throw + 'static) -> Self {
        let next = function::native_closure("next", move |call| {
            match call.this.as_object().map(Object::slots) {
                Some(Slots::Iterator(iterator))
                    if iterator.next.as_ref() == Some(call.function) =>
                {
                    step(iterator)
                }
                _ => Err(error()),
            }
        });
        let next = next.as_object().expect("a function is one").clone();
        prototype.define(key!("next"), (&next).into(), Attributes::ALL);
        Self { prototype, next }
    }

    /// An iterator over the names (0), the values (1) or both (2) of what `at` gives by index.
    pub fn over(&self, part: u32, at: impl Fn(usize) -> Option<(Value, Value)> + 'static) -> Value {
        let items = match part {
            0 => Items::Keys,
            1 => Items::Values,
            _ => Items::Entries,
        };
        let iterator = BuiltinIterator {
            brand: Brand::Pairs,
            source: RefCell::new(Some(Source::Pairs(Box::new(at), 0, items))),
            underlying: Vec::new(),
            is_started: Cell::new(false),
            items: None,
            next: Some(self.next.clone()),
        };
        let slots = Slots::Iterator(Box::new(iterator));
        Object::with_slots(Some(self.prototype.clone()), slots).into()
    }
}

impl Trace for BuiltinIterator {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        // `source` can't be looked into.
        self.underlying.trace(tracer);
        self.next.trace(tracer);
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
    build(
        brand,
        Vec::new(),
        None,
        Some(Source::Closure(Box::new(next))),
    )
}

/// The same for a closure that can run while it is already running.
pub(crate) fn create_shared(
    brand: Brand,
    next: impl Fn() -> Completion<Option<Value>> + 'static,
) -> Value {
    build(brand, Vec::new(), None, Some(Source::Shared(Rc::new(next))))
}

/// The same for one that gives entries.
pub(crate) fn create_of_entries(
    brand: Brand,
    next: impl Fn() -> Completion<Option<(Value, Value)>> + 'static,
) -> Value {
    build(
        brand,
        Vec::new(),
        None,
        Some(Source::Entries(Rc::new(next))),
    )
}

/// An iterator over a `Map` or `Set`.
pub(crate) fn over_collection(brand: Brand, cursor: Cursor, items: Items) -> Value {
    let source = Source::Collection(cursor, items);
    build(brand, Vec::new(), Some(items), Some(source))
}

/// An iterator helper. `underlying` is what its source has of the program's.
fn create_helper(
    underlying: Vec<Value>,
    resume: impl FnMut(Resumption) -> Completion<Option<Value>> + 'static,
) -> Value {
    let source = Source::Helper(Box::new(resume));
    build(Brand::Helper, underlying, None, Some(source))
}

/// An iterator helper over one iterator, which `return` closes unless it is done.
fn helper(
    mut iterator: Iterator,
    mut next: impl FnMut(&mut Iterator) -> Completion<Option<Value>> + 'static,
) -> Value {
    create_helper(
        vec![iterator.iterator.clone()],
        move |resumption| match resumption {
            Resumption::Next => next(&mut iterator),
            Resumption::Return => close_all([&iterator], Ok(())).map(|()| None),
        },
    )
}

fn already_running() -> Throw {
    error::type_error("Generator is already running")
}

fn build(
    brand: Brand,
    underlying: Vec<Value>,
    items: Option<Items>,
    source: Option<Source>,
) -> Value {
    let intrinsics = intrinsics();
    let prototype = match brand {
        Brand::Array => &intrinsics.array_iterator_prototype,
        Brand::String => &intrinsics.string_iterator_prototype,
        Brand::Map => &intrinsics.map_iterator_prototype,
        Brand::Set => &intrinsics.set_iterator_prototype,
        Brand::RegExpString => &intrinsics.regexp_string_iterator_prototype,
        Brand::Helper => &intrinsics.iterator_helper_prototype,
        Brand::WrapForValid => &intrinsics.wrap_for_valid_iterator_prototype,
        Brand::Pairs => unreachable!("`PairIterators` makes these"),
    };
    Object::with_slots(
        Some(prototype.clone()),
        Slots::Iterator(Box::new(BuiltinIterator {
            brand,
            source: RefCell::new(source),
            underlying,
            is_started: Cell::new(false),
            items,
            next: None,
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

impl Brand {
    /// How many there are.
    pub(crate) const COUNT: usize = Self::Helper as usize + 1;

    /// Whether a function is the original `next` of iterators of this kind.
    pub(crate) fn is_original_next(self, function: &Object) -> bool {
        let next = intrinsics().originals.iterators.get(self as usize);
        next.and_then(OnceCell::get) == Some(function)
    }

    /// Defines `next` of such iterators.
    fn define_next(self, realm: &Intrinsics, prototype: &Object, code: function::Code) {
        let next = function::builtin("next", 0, code);
        prototype.define(key!("next"), (&next).into(), Attributes::HIDDEN);
        let original = realm.originals.iterators[self as usize].set(next);
        original.expect("set up once");
    }
}

pub(super) fn set_up(realm: &Intrinsics) {
    Brand::Array.define_next(realm, &realm.array_iterator_prototype, |call| {
        step(this_iterator(call.this, Brand::Array)?)
    });
    Brand::String.define_next(realm, &realm.string_iterator_prototype, |call| {
        step(this_iterator(call.this, Brand::String)?)
    });
    Brand::Map.define_next(realm, &realm.map_iterator_prototype, |call| {
        step(this_iterator(call.this, Brand::Map)?)
    });
    Brand::Set.define_next(realm, &realm.set_iterator_prototype, |call| {
        step(this_iterator(call.this, Brand::Set)?)
    });
    Brand::RegExpString.define_next(realm, &realm.regexp_string_iterator_prototype, |call| {
        step(this_iterator(call.this, Brand::RegExpString)?)
    });
    Brand::Helper.define_next(realm, &realm.iterator_helper_prototype, |call| {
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
            this_iterator(call.this, Brand::Helper)?.end()?;
            Ok(create_iter_result_object(Value::Undefined, true))
        })]);
    realm.wrap_for_valid_iterator_prototype.methods(&[
        ("next", 0, |call| {
            let iterator = this_iterator(call.this, Brand::WrapForValid)?;
            let [iterator, next] = &iterator.underlying[..] else {
                unreachable!("`Iterator.from` gives both");
            };
            self::call(next, iterator, &[])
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
            let resume = move |resumption| {
                if resumption == Resumption::Return {
                    return close_all(current.as_ref(), Ok(())).map(|()| None);
                }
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
            };
            Ok(create_helper(Vec::new(), resume))
        }),
        ("from", 1, |call| {
            let value = call.argument(0);
            let record = get_iterator_flattenable(&value, true)?;
            let next = record.next_method().clone();
            let iterator = record.iterator;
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
            Ok(build(Brand::WrapForValid, vec![iterator, next], None, None))
        }),
        ("zip", 1, zip),
        ("zipKeyed", 1, zip_keyed),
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
        ("chunks", 1, |call| {
            let (iterator, size) = this_and(call, |call| size(call.borrowed(0)))?;
            Ok(helper(iterator, move |iterator| {
                // The last chunk may have come when it was done.
                if iterator.done {
                    return Ok(None);
                }
                let mut chunk = Vec::new();
                while chunk.len() < size
                    && let Some(value) = iterator.step_value()?
                {
                    chunk.push(value);
                }
                Ok((!chunk.is_empty()).then(|| create_array_from_list(chunk).into()))
            }))
        }),
        ("drop", 1, |call| {
            let (iterator, mut remaining) = this_and_limit(call)?;
            Ok(helper(iterator, move |iterator| {
                while remaining > 0.0 {
                    remaining -= 1.0;
                    if !iterator.step()? {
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
            let (iterator, predicate) = this_and_callback(call)?;
            let mut index = 0_usize;
            Ok(helper(iterator, move |iterator| {
                while let Some(value) = iterator.step_value()? {
                    let kept = call_or_close(iterator, &predicate, &value, &mut index)?;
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
            let underlying = vec![iterator.iterator.clone()];
            let resume = move |resumption| {
                if resumption == Resumption::Return {
                    let both = std::iter::once(&iterator).chain(&inner);
                    return close_all(both, Ok(())).map(|()| None);
                }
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
            };
            Ok(create_helper(underlying, resume))
        }),
        ("forEach", 1, |call| {
            consume(call, |_, _| None, Value::Undefined)
        }),
        ("includes", 1, includes),
        ("join", 1, join),
        ("map", 1, |call| {
            let (iterator, mapper) = this_and_callback(call)?;
            let mut index = 0_usize;
            Ok(helper(iterator, move |iterator| {
                let Some(value) = iterator.step_value()? else {
                    return Ok(None);
                };
                call_or_close(iterator, &mapper, &value, &mut index).map(Some)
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
            let (iterator, mut remaining) = this_and_limit(call)?;
            Ok(helper(iterator, move |iterator| {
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
        ("windows", 1, windows),
    ]);
}

fn includes(call: &Call<'_>) -> Completion {
    let (mut iterator, mut skipped) = this_and(call, |call| {
        let skipped = match call.borrowed(1) {
            Value::Undefined => 0.0,
            Value::Number(number) if is_integer(number.get()) || number.get().is_infinite() => {
                number.get()
            }
            other => return Err(not_an_integer(other)),
        };
        if skipped < 0.0 || skipped.is_finite() && skipped > MAX_SAFE_INTEGER {
            return Err(out_of_range(call.borrowed(1)));
        }
        Ok(skipped)
    })?;
    while let Some(value) = iterator.step_value()? {
        if skipped > 0.0 {
            skipped -= 1.0;
        } else if same_value_zero(&value, call.borrowed(0)) {
            iterator.close()?;
            return Ok(true.into());
        }
    }
    Ok(false.into())
}

fn join(call: &Call<'_>) -> Completion {
    let (mut iterator, separator) = this_and(call, |call| match call.borrowed(0) {
        Value::Undefined => Ok(JsString::from(",")),
        separator => to_string(separator),
    })?;
    let mut text = StringBuilder::default();
    let mut length = 0;
    let mut is_first = true;
    while let Some(value) = iterator.step_value()? {
        let mut add = |part: &JsString| {
            text.push(part);
            length += part.len();
            check_length(length)
        };
        let added = (|| {
            if !std::mem::take(&mut is_first) {
                add(&separator)?;
            }
            if !value.is_nullish() {
                add(&to_string(&value)?)?;
            }
            Ok(())
        })();
        added.map_err(|throw| iterator.close_after_throw(throw))?;
    }
    Ok(text.finish().into())
}

fn windows(call: &Call<'_>) -> Completion {
    let (iterator, (size, allows_partial)) = this_and(call, |call| {
        let size = size(call.borrowed(0))?;
        let allows_partial = match call.borrowed(1) {
            Value::Undefined => false,
            Value::String(text) if *text == *"only-full" => false,
            Value::String(text) if *text == *"allow-partial" => true,
            other => {
                return Err(error::type_error(&format!(
                    "{} is not \"only-full\" or \"allow-partial\"",
                    error::describe(other)
                )));
            }
        };
        Ok((size, allows_partial))
    })?;
    let mut window = VecDeque::new();
    Ok(helper(iterator, move |iterator| {
        // A partial window may have come when it was done.
        if iterator.done {
            return Ok(None);
        }
        let shown =
            |window: &VecDeque<Value>| Some(create_array_from_list(window.iter().cloned()).into());
        while let Some(value) = iterator.step_value()? {
            if window.len() == size {
                window.pop_front();
            }
            window.push_back(value);
            if window.len() == size {
                return Ok(shown(&window));
            }
        }
        let is_partial = !window.is_empty() && window.len() < size;
        Ok(if allows_partial && is_partial {
            shown(&window)
        } else {
            None
        })
    }))
}

/// What `Iterator.zip` does when one of its iterators is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Shortest,
    Longest,
    Strict,
}

/// The mode of `Iterator.zip` and `Iterator.zipKeyed`, and what has the padding.
fn zip_options(options: &Value) -> Completion<(Mode, Option<Object>)> {
    if !matches!(options, Value::Undefined | Value::Object(_)) {
        return Err(not_an_object(options));
    }
    if options.is_undefined() {
        return Ok((Mode::Shortest, None));
    }
    let mode = match crate::get_v_at(options, site!("mode"))? {
        Value::Undefined => Mode::Shortest,
        Value::String(mode) if mode == *"shortest" => Mode::Shortest,
        Value::String(mode) if mode == *"longest" => Mode::Longest,
        Value::String(mode) if mode == *"strict" => Mode::Strict,
        other => {
            return Err(error::type_error(&format!(
                "{} is not \"shortest\", \"longest\" or \"strict\"",
                error::describe(&other)
            )));
        }
    };
    if mode != Mode::Longest {
        return Ok((mode, None));
    }
    match crate::get_v_at(options, site!("padding"))? {
        Value::Undefined => Ok((mode, None)),
        Value::Object(padding) => Ok((mode, Some(padding))),
        other => Err(not_an_object(&other)),
    }
}

/// The state of `IteratorZip`.
struct Zip {
    /// Those that are done aren't closed.
    iterators: Vec<Iterator>,
    mode: Mode,
    /// What stands for the values of each that is done, in [`Mode::Longest`].
    padding: Vec<Value>,
}

impl Zip {
    fn next(&mut self) -> Completion<Option<Vec<Value>>> {
        if self.iterators.is_empty() {
            return Ok(None);
        }
        let mut results = Vec::with_capacity(self.iterators.len());
        for index in 0..self.iterators.len() {
            let iterator = &mut self.iterators[index];
            if !iterator.done {
                match iterator.step_value() {
                    Ok(Some(value)) => {
                        results.push(value);
                        continue;
                    }
                    Ok(None) => {}
                    Err(throw) => return self.close(Err(throw)).map(|()| None),
                }
                match self.mode {
                    Mode::Shortest => return self.close(Ok(())).map(|()| None),
                    Mode::Strict => return self.finish_strict(index).map(|()| None),
                    Mode::Longest if self.iterators.iter().all(|it| it.done) => return Ok(None),
                    Mode::Longest => {}
                }
            }
            results.push(self.padding[index].clone());
        }
        Ok(Some(results))
    }

    /// Checks that all are done, now that the one at `index` is.
    fn finish_strict(&mut self, index: usize) -> Completion<()> {
        let mismatch = || Err(error::type_error("Iterators have different lengths"));
        if index > 0 {
            return self.close(mismatch());
        }
        for index in 1..self.iterators.len() {
            match self.iterators[index].step() {
                Ok(false) => {}
                Ok(true) => return self.close(mismatch()),
                Err(throw) => return self.close(Err(throw)),
            }
        }
        Ok(())
    }

    fn close(&self, completion: Completion<()>) -> Completion<()> {
        close_all(&self.iterators, completion)
    }

    /// `IteratorZip`: `finish` makes the results of a step one value.
    fn into_helper(mut self, finish: impl Fn(Vec<Value>) -> Completion + 'static) -> Value {
        let iterators = self.iterators.iter().map(|it| it.iterator.clone());
        create_helper(iterators.collect(), move |resumption| match resumption {
            Resumption::Next => self.next()?.map(&finish).transpose(),
            Resumption::Return => self.close(Ok(())).map(|()| None),
        })
    }
}

fn zip(call: &Call<'_>) -> Completion {
    let iterables = call.borrowed(0);
    if !matches!(iterables, Value::Object(_)) {
        return Err(not_an_object(iterables));
    }
    let (mode, padding_option) = zip_options(call.borrowed(1))?;
    let mut iterators: Vec<Iterator> = Vec::new();
    let mut input = crate::get_iterator(iterables, "iterables")?;
    loop {
        let value = match input.step_value() {
            Ok(Some(value)) => value,
            Ok(None) => break,
            Err(throw) => return close_all(&iterators, Err(throw)).map(|()| Value::Undefined),
        };
        match get_iterator_flattenable(&value, false) {
            Ok(iterator) => iterators.push(iterator),
            Err(throw) => {
                let all = std::iter::once(&input).chain(&iterators);
                return close_all(all, Err(throw)).map(|()| Value::Undefined);
            }
        }
    }
    let mut padding = Vec::new();
    if let Some(option) = padding_option {
        let read = || -> Completion<()> {
            let mut values = crate::get_iterator(&option.into(), "padding")?;
            while padding.len() < iterators.len()
                && let Some(value) = values.step_value()?
            {
                padding.push(value);
            }
            close_all([&values], Ok(()))
        };
        read().or_else(|throw| close_all(&iterators, Err(throw)))?;
    }
    padding.resize(iterators.len(), Value::Undefined);
    let zip = Zip {
        iterators,
        mode,
        padding,
    };
    Ok(zip.into_helper(|results| Ok(create_array_from_list(results).into())))
}

fn zip_keyed(call: &Call<'_>) -> Completion {
    let Value::Object(iterables) = call.borrowed(0) else {
        return Err(not_an_object(call.borrowed(0)));
    };
    let (mode, padding_option) = zip_options(call.borrowed(1))?;
    let mut iterators: Vec<Iterator> = Vec::new();
    let mut keys = Vec::new();
    let mut padding = Vec::new();
    for key in iterables.own_property_keys()? {
        let open = || -> Completion<Option<Iterator>> {
            if iterables.is_own_enumerable(&key)? != Some(true) {
                return Ok(None);
            }
            let value = iterables.get(&key, call.borrowed(0))?;
            if value.is_undefined() {
                return Ok(None);
            }
            get_iterator_flattenable(&value, false).map(Some)
        };
        match open() {
            Ok(Some(iterator)) => {
                keys.push(key);
                iterators.push(iterator);
            }
            Ok(None) => {}
            Err(throw) => return close_all(&iterators, Err(throw)).map(|()| Value::Undefined),
        }
    }
    if let Some(option) = padding_option {
        let holder = Value::from(&option);
        for key in &keys {
            match option.get(key, &holder) {
                Ok(value) => padding.push(value),
                Err(throw) => return close_all(&iterators, Err(throw)).map(|()| Value::Undefined),
            }
        }
    }
    padding.resize(iterators.len(), Value::Undefined);
    let zip = Zip {
        iterators,
        mode,
        padding,
    };
    Ok(zip.into_helper(move |results| Ok(super::create_keyed(&keys, results)?.into())))
}

/// `IteratorCloseAll`, of those that aren't done.
fn close_all<'a>(
    iterators: impl IntoIterator<Item = &'a Iterator, IntoIter: DoubleEndedIterator>,
    completion: Completion<()>,
) -> Completion<()> {
    let open = iterators.into_iter().filter(|it| !it.done);
    open.rfold(completion, |completion, iterator| match completion {
        Ok(()) => iterator.close(),
        Err(throw) => Err(iterator.close_after_throw(throw)),
    })
}

fn set_own(call: &Call<'_>, key: &PropertyKey) -> Completion {
    super::set_own(call, &intrinsics().iterator_prototype, key)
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

/// Reads the arguments of a method, which closes the iterator if they are wrong, and then `next`.
fn this_and<T>(
    call: &Call<'_>,
    read: impl FnOnce(&Call<'_>) -> Completion<T>,
) -> Completion<(Iterator, T)> {
    if !matches!(call.this, Value::Object(_)) {
        return Err(super::incompatible_receiver(
            "Iterator.prototype",
            call.this,
        ));
    }
    let arguments = read(call).map_err(|throw| close_value(call.this, throw))?;
    Ok((this_direct(call.this)?, arguments))
}

fn this_and_callback(call: &Call<'_>) -> Completion<(Iterator, Value)> {
    this_and(call, |call| callback(call, 0))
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
    this_and(call, |call| {
        let limit = to_number(call.borrowed(0))?;
        let integer = to_integer_or_infinity(&limit.into())?;
        let is_unsafe = limit.is_finite() && limit > MAX_SAFE_INTEGER;
        if limit.is_nan() || integer < 0.0 || is_unsafe {
            let shown = match call.argument(0) {
                // It was converted once, which the program can tell.
                Value::Object(_) => limit.into(),
                argument => argument,
            };
            let shown = to_string(&shown)?;
            return Err(error::range_error(&if is_unsafe {
                format!("{shown} is out of range")
            } else {
                format!("{shown} must be positive")
            }));
        }
        Ok(integer)
    })
}

const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// The size of a chunk or window.
fn size(value: &Value) -> Completion<usize> {
    let Value::Number(number) = value else {
        return Err(not_an_integer(value));
    };
    let number = number.get();
    if !is_integer(number) {
        return Err(not_an_integer(value));
    }
    if !(1.0..=f64::from(u32::MAX)).contains(&number) {
        return Err(out_of_range(value));
    }
    Ok(crate::number_to_index(number))
}

fn not_an_integer(value: &Value) -> Throw {
    error::type_error(&format!("{} is not an integer", error::describe(value)))
}

fn out_of_range(value: &Value) -> Throw {
    error::range_error(&format!("{} is out of range", error::describe(value)))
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
