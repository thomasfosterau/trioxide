//! Operations on iterators (ECMA-262 §7.4) and `for…in` (§14.7.5).

use rustc_hash::FxHashSet;

use super::{call, get_v, to_boolean};
use crate::{
    Abrupt, Attributes, Completion, Instance, List, Object, PropertyKey, StatementCompletion,
    Symbol, Throw, Value,
    builtins::{Slots, collections::Cursor, iterator::Items},
    coroutine::{self, Next},
    error,
    function::native_closure,
    get_v_at,
    instance::Links,
    literal, object_literal,
    operations::get_method_at,
    properties::{Layout, Shape},
    realm::intrinsics,
    site,
    site::{get_called_at, symbol_site},
    trace::Trace as _,
};

/// An Iterator Record.
#[derive(Debug, Clone)]
pub struct Iterator {
    /// `[[Iterator]]`.
    pub iterator: Value,
    next: Value,
    /// `[[Done]]`: it finished or threw, so it must not be closed.
    pub done: bool,
    steps: Steps,
}

/// The first `N` elements of a value that is only taken apart. They are `undefined` where it has
/// fewer.
pub fn take_elements<const N: usize>(value: &Value) -> Completion<[Value; N]> {
    let mut elements = iterate(value, ".for")?;
    let mut taken = [const { Value::Undefined }; N];
    for place in &mut taken {
        *place = elements.next_or_undefined()?;
    }
    elements.close()?;
    Ok(taken)
}

impl Iterator {
    pub(crate) fn report(&self, links: &mut Links<'_, '_>) {
        let tracer = links.tracer();
        self.iterator.trace(tracer);
        self.next.trace(tracer);
        match &self.steps {
            Steps::Array(array, _) => array.trace(tracer),
            Steps::Entries(entries) => {
                for (_, value) in entries.as_slice() {
                    value.trace(tracer);
                }
            }
            // An iterator in progress shares the entries, and doesn't report them.
            Steps::Collection(..) | Steps::Call | Steps::Generator | Steps::BuiltIn => {}
        }
    }
}

/// How an iterator is asked for its next value.
#[derive(Debug, Clone)]
enum Steps {
    /// By calling `next`.
    Call,
    /// `iterator` is a generator and `next` its original method.
    Generator,
    /// `iterator` is a built-in iterator and `next` its original method.
    BuiltIn,
    /// An array is being iterated by its own unpatched iterator, and this is the next index.
    Array(Object, u32),
    /// The same for an array of entries that nothing else has, so that it needn't be made.
    Entries(std::vec::IntoIter<(PropertyKey, Value)>),
    /// A `Map` or `Set` is being iterated by its own unpatched iterator, which nothing else has.
    Collection(Cursor, Items),
}

/// What [`Iterator::step_entry`] finds.
pub(crate) enum Step {
    /// The elements of an array of two.
    Entry(Value, Value),
    /// A value as it is.
    Value(Value),
    Done,
}

impl Steps {
    /// Those over a value whose iterator needn't be an object, as nothing changed how such values
    /// are iterated.
    #[inline]
    fn over(value: &Value) -> Option<Self> {
        let Value::Object(object) = value else {
            return None;
        };
        let intrinsics = intrinsics();
        let (table, prototype, iterator, items) = match object.slots() {
            Slots::Map(table) => (
                table,
                &intrinsics.map_prototype,
                &intrinsics.map_iterator_prototype,
                Items::Entries,
            ),
            Slots::Set(table) => (
                table,
                &intrinsics.set_prototype,
                &intrinsics.set_iterator_prototype,
                // A `Set` has its values as keys.
                Items::Keys,
            ),
            _ => return None,
        };
        (object.has_only_inherited(prototype)
            && iterator.is_as_set_up()
            && intrinsics.iterator_prototype.is_as_set_up())
        .then(|| Self::Collection(table.cursor(), items))
    }
}

/// `CreateIterResultObject`.
pub fn create_iter_result_object(value: Value, done: bool) -> Value {
    let keys = literal!["value".into(), "done".into()];
    object_literal(keys, [value, done.into()]).into()
}

/// `GetIterator` with kind sync. `name` is how the source refers to `value`, for errors; it is
/// empty where V8 shows the value instead.
pub fn get_iterator(value: &Value, name: &str) -> Completion<Iterator> {
    if let Value::Object(object) = value
        && object.as_array().is_some()
        && object.has_only_inherited(&intrinsics().array_prototype)
        && intrinsics().iterates_arrays_as_set_up()
    {
        return Ok(Iterator::without_object(Steps::Array(object.clone(), 0)));
    }
    if let Some(steps) = Steps::over(value) {
        return Ok(Iterator::without_object(steps));
    }
    let method = get_method_for(value, name)?;
    get_iterator_with(value, &method)
}

/// `GetIteratorFromMethod`, for a caller that doesn't need the iterator as an object.
pub(crate) fn get_iterator_with(value: &Value, method: &Value) -> Completion<Iterator> {
    if let Value::Object(object) = value
        && object.as_array().is_some()
        && matches!(method, Value::Object(method) if intrinsics().is_unpatched_array_iteration(method))
    {
        return Ok(Iterator::without_object(Steps::Array(object.clone(), 0)));
    }
    if let Some(steps) = Steps::over(value) {
        return Ok(Iterator::without_object(steps));
    }
    get_iterator_from_method(value, method)
}

fn get_method_for(value: &Value, name: &str) -> Completion {
    if value.is_nullish() {
        return Err(not_iterable(value, name));
    }
    let method = get_called_at(value, symbol_site!(iterator))?;
    if method.as_callable().is_none() {
        return Err(not_iterable(value, name));
    }
    Ok(method)
}

pub(crate) fn not_iterable(value: &Value, name: &str) -> Throw {
    if !name.is_empty() {
        return error::type_error(&format!("{name} is not iterable"));
    }
    let shown = match value {
        Value::Object(object) if !object.is_callable() => "object".to_owned(),
        Value::Undefined => "undefined".to_owned(),
        Value::Null => "object null".to_owned(),
        Value::Object(_) => error::describe(value),
        _ => format!(
            "{} {}",
            match super::typeof_operator(value) {
                Value::String(name) => name.to_string(),
                _ => String::new(),
            },
            error::describe(value)
        ),
    };
    error::type_error(&format!(
        "{shown} is not iterable (cannot read property Symbol(Symbol.iterator))"
    ))
}

/// `GetIteratorFromMethod`.
pub(crate) fn get_iterator_from_method(value: &Value, method: &Value) -> Completion<Iterator> {
    let iterator = call(method, value, &[])?;
    if !matches!(iterator, Value::Object(_)) {
        return Err(error::type_error(
            "Result of the Symbol.iterator method is not an object",
        ));
    }
    get_iterator_direct(iterator)
}

/// Something that only has what a `[Symbol.iterator]()` that was already called gave, for
/// what goes through it right away.
pub fn iterable_of(iterator: Value) -> Completion {
    if !matches!(iterator, Value::Object(_)) {
        return Err(error::type_error(
            "Result of the Symbol.iterator method is not an object",
        ));
    }
    Ok(with_iterator(Symbol::iterator(), iterator))
}

/// The same for a `[Symbol.asyncIterator]()`.
pub fn async_iterable_of(iterator: Value) -> Completion {
    if !matches!(iterator, Value::Object(_)) {
        return Err(error::type_error(
            "Result of the Symbol.asyncIterator method is not an object",
        ));
    }
    Ok(with_iterator(Symbol::async_iterator(), iterator))
}

fn with_iterator(symbol: Symbol, iterator: Value) -> Value {
    let object = Object::with_slots(None, Slots::ordinary());
    let method = native_closure("", move |_| Ok(iterator.clone()));
    object.define(symbol, method, Attributes::HIDDEN);
    object.into()
}

/// `GetIteratorDirect`.
pub(crate) fn get_iterator_direct(iterator: Value) -> Completion<Iterator> {
    let next = get_called_at(&iterator, site!("next"))?;
    let steps = match (&iterator, &next) {
        (Value::Object(iterator), Value::Object(next)) => match iterator.slots() {
            Slots::Generator(_) if coroutine::is_original_next(next) => Steps::Generator,
            Slots::Iterator(iterator) if iterator.is_original_next(next) => Steps::BuiltIn,
            _ => Steps::Call,
        },
        _ => Steps::Call,
    };
    Ok(Iterator {
        iterator,
        next,
        done: false,
        steps,
    })
}

/// `GetIterator` with kind async. A sync iterator is wrapped (`CreateAsyncFromSyncIterator`).
pub fn get_async_iterator(value: &Value, name: &str) -> Completion<Iterator> {
    if value.is_nullish() {
        return Err(not_async_iterable(value, name));
    }
    get_async_iterator_if_any(value)?.ok_or_else(|| not_async_iterable(value, name))
}

/// The same, or `None` for a value without the methods that iterable ones have.
pub(crate) fn get_async_iterator_if_any(value: &Value) -> Completion<Option<Iterator>> {
    match find_async_iterator(value)? {
        Some(Found::Iterator(iterator)) => Ok(Some(iterator)),
        Some(Found::SyncMethod(method)) => wrap_sync_iterator(value, &method).map(Some),
        None => Ok(None),
    }
}

/// What `yield*` goes through in an async generator.
pub(crate) enum AsyncIterable {
    Iterator(Iterator),
    /// The sync iterator of an array, which has no object and needn't be wrapped in one.
    Array(Iterator),
}

/// `GetIterator` with kind async for `yield*`.
pub(crate) fn get_async_iterable(value: &Value) -> Completion<AsyncIterable> {
    let found = if value.is_nullish() {
        None
    } else {
        find_async_iterator(value)?
    };
    match (found, value) {
        (Some(Found::Iterator(iterator)), _) => Ok(AsyncIterable::Iterator(iterator)),
        (Some(Found::SyncMethod(Value::Object(method))), Value::Object(object))
            if object.as_array().is_some()
                && intrinsics().is_unpatched_array_iteration(&method) =>
        {
            let steps = Steps::Array(object.clone(), 0);
            Ok(AsyncIterable::Array(Iterator::without_object(steps)))
        }
        (Some(Found::SyncMethod(method)), _) => {
            wrap_sync_iterator(value, &method).map(AsyncIterable::Iterator)
        }
        (None, _) => Err(not_async_iterable(value, "")),
    }
}

enum Found {
    /// What the method for async iterators gave.
    Iterator(Iterator),
    /// The method for sync ones, if there is no other.
    SyncMethod(Value),
}

fn find_async_iterator(value: &Value) -> Completion<Option<Found>> {
    let method = get_method_at(value, symbol_site!(async_iterator))?;
    if !method.is_undefined() {
        let iterator = call(&method, value, &[])?;
        if !matches!(iterator, Value::Object(_)) {
            return Err(error::type_error(
                "Result of the Symbol.asyncIterator method is not an object",
            ));
        }
        return get_iterator_direct(iterator).map(|it| Some(Found::Iterator(it)));
    }
    let method = get_method_at(value, symbol_site!(iterator))?;
    Ok((!method.is_undefined()).then_some(Found::SyncMethod(method)))
}

fn wrap_sync_iterator(value: &Value, method: &Value) -> Completion<Iterator> {
    let sync = get_iterator_from_method(value, method)?;
    let sync = crate::builtins::async_iterator::create_async_from_sync_iterator(&sync);
    get_iterator_direct(sync)
}

fn not_async_iterable(value: &Value, name: &str) -> Throw {
    let shown = match value {
        _ if !name.is_empty() => name.to_owned(),
        Value::Object(object) if !object.is_callable() => error::describe_object(object),
        _ => error::describe(value),
    };
    error::type_error(&format!("{shown} is not async iterable"))
}

impl Iterator {
    /// One whose object the program can't get hold of.
    fn without_object(steps: Steps) -> Self {
        Self {
            iterator: Value::Undefined,
            next: Value::Undefined,
            done: false,
            steps,
        }
    }

    /// `IteratorNext`, without checking the result.
    pub(crate) fn call_next(&self, arguments: &[Value]) -> Completion {
        call(&self.next, &self.iterator, arguments)
    }

    /// `[[NextMethod]]`.
    pub(crate) fn next_method(&self) -> &Value {
        &self.next
    }

    /// `IteratorStepValue`: the next value, or `None` when it is done.
    #[inline]
    pub fn step_value(&mut self) -> Completion<Option<Value>> {
        self.advance::<true>()
    }

    /// `IteratorStep`: whether there is a next value, which isn't read.
    pub(crate) fn step(&mut self) -> Completion<bool> {
        Ok(self.advance::<false>()?.is_some())
    }

    fn advance<const READS: bool>(&mut self) -> Completion<Option<Value>> {
        if let Steps::Array(array, index) = &mut self.steps {
            let elements = array.as_array().expect("checked when it was made");
            if *index >= elements.length() {
                self.done = true;
                return Ok(None);
            }
            let key = PropertyKey::Index(*index);
            *index += 1;
            if let PropertyKey::Index(index) = key
                && let Some(value) = elements.get(index)
            {
                return Ok(Some(value));
            }
            let array = Value::from(&*array);
            let value = get_v(&array, &key);
            self.done = value.is_err();
            return value.map(Some);
        }
        if let Steps::Entries(entries) = &mut self.steps {
            let entry = entries.next();
            self.done = entry.is_none();
            return Ok(entry.map(|(key, value)| create_entry(key.to_value(), value)));
        }
        if let Steps::Collection(cursor, items) = &mut self.steps {
            let entry = cursor.next();
            self.done = entry.is_none();
            return Ok(entry.map(|entry| items.of(entry)));
        }
        let step = || -> Completion<Option<Value>> {
            let slots = self.iterator.as_object().map(Object::slots);
            let result = match (&self.steps, slots) {
                (Steps::Generator, Some(Slots::Generator(generator))) => {
                    match coroutine::generator_next(generator)? {
                        Next::Value(value) => return Ok(Some(value)),
                        Next::Done => return Ok(None),
                        Next::Result(result) => result,
                    }
                }
                (Steps::BuiltIn, Some(Slots::Iterator(iterator))) => return iterator.advance(),
                _ => self.call_next(&[])?,
            };
            if !matches!(result, Value::Object(_)) {
                return Err(not_an_object(&result));
            }
            if to_boolean(&get_v_at(&result, site!("done"))?) {
                return Ok(None);
            }
            if READS {
                get_v_at(&result, site!("value")).map(Some)
            } else {
                Ok(Some(Value::Undefined))
            }
        };
        let value = step();
        self.done = !matches!(value, Ok(Some(_)));
        value
    }

    /// [`step_value`](Self::step_value), and the first `N` elements of that value, which is only
    /// taken apart. They are `undefined` where it has fewer.
    pub fn step_elements<const N: usize>(&mut self) -> Completion<Option<[Value; N]>> {
        match self.step_entry()? {
            Step::Entry(key, value) => {
                let mut taken = [const { Value::Undefined }; N];
                // These are known when `N` is, unlike with an iterator over both.
                if N > 0 {
                    taken[0] = key;
                }
                if N > 1 {
                    taken[1] = value;
                }
                Ok(Some(taken))
            }
            Step::Value(value) => take_elements(&value).map(Some),
            Step::Done => Ok(None),
        }
    }

    /// [`step_value`](Self::step_value) for a caller that only wants the first two elements of
    /// each value, by reading them or by iterating it. If the value is an array of two that nothing
    /// else has, it isn't made.
    #[inline]
    pub(crate) fn step_entry(&mut self) -> Completion<Step> {
        let entry = match &mut self.steps {
            Steps::Entries(entries) => entries.next().map(|(key, value)| (key.to_value(), value)),
            Steps::Collection(cursor, Items::Entries)
                if intrinsics().iterates_arrays_as_set_up() =>
            {
                cursor.next()
            }
            Steps::BuiltIn
                if let Some(Slots::Iterator(iterator)) =
                    self.iterator.as_object().map(Object::slots)
                    && iterator.has_entries()
                    && intrinsics().iterates_arrays_as_set_up() =>
            {
                iterator.advance_entry().inspect_err(|_| self.done = true)?
            }
            _ => return Ok(self.step_value()?.map_or(Step::Done, Step::Value)),
        };
        self.done = entry.is_none();
        Ok(entry.map_or(Step::Done, |(key, value)| Step::Entry(key, value)))
    }

    /// The next value while destructuring: `undefined` once it is done.
    pub fn next_or_undefined(&mut self) -> Completion {
        if self.done {
            return Ok(Value::Undefined);
        }
        Ok(self.step_value()?.unwrap_or_default())
    }

    /// The remaining values as an array, for a rest element.
    pub fn rest(&mut self) -> Completion {
        let mut values = Vec::new();
        while !self.done {
            values.extend(self.step_value()?);
        }
        Ok(crate::create_array_from_list(values).into())
    }

    /// `IteratorClose` with a normal completion.
    pub fn close(&self) -> Completion<()> {
        if matches!(
            self.steps,
            Steps::Array(..) | Steps::Entries(_) | Steps::Collection(..)
        ) {
            return Ok(());
        }
        let method = get_method_at(&self.iterator, site!("return"))?;
        if method.is_undefined() {
            return Ok(());
        }
        let result = call(&method, &self.iterator, &[])?;
        if !matches!(result, Value::Object(_)) {
            return Err(not_an_object(&result));
        }
        Ok(())
    }

    /// `IteratorClose` with a throw completion, which wins over any error of closing.
    pub fn close_after_throw(&self, throw: Throw) -> Throw {
        if !self.done {
            let _ = self.close();
        }
        throw
    }

    /// Ends destructuring: closes the iterator unless it is done, and passes `completion` on.
    pub fn finish<T, E: From<Throw>>(&self, completion: Result<T, E>) -> Result<T, E>
    where
        T: Default,
    {
        if self.done {
            return completion;
        }
        match completion {
            Ok(value) => {
                self.close()?;
                Ok(value)
            }
            Err(abrupt) => {
                let _ = self.close();
                Err(abrupt)
            }
        }
    }

    /// Ends one iteration of `for…of` whose body completed with `completion`: closes the
    /// iterator if the loop is left (`IteratorClose`).
    pub fn close_after(&self, completion: StatementCompletion) -> StatementCompletion {
        match completion {
            Ok(()) => Ok(()),
            Err(Abrupt::Throw(value)) => Err(self.close_after_throw(Throw::new(value)).into()),
            Err(abrupt) => {
                self.close()?;
                Err(abrupt)
            }
        }
    }

    /// `return` of an async iterator, for `AsyncIteratorClose` to await: `None` if it has none.
    pub fn call_return(&self) -> Completion<Option<Value>> {
        let method = get_method_at(&self.iterator, site!("return"))?;
        if method.is_undefined() {
            return Ok(None);
        }
        call(&method, &self.iterator, &[]).map(Some)
    }

    /// Starts `next` of an async iterator, for `for await` to await.
    pub fn start_next(&self) -> Completion {
        self.call_next(&[])
    }

    /// What an async iterator's awaited result says: the next value, or `None` when done.
    pub fn complete_next(&mut self, result: &Value) -> Completion<Option<Value>> {
        if !matches!(result, Value::Object(_)) {
            return Err(not_an_object(result));
        }
        if to_boolean(&get_v_at(result, site!("done"))?) {
            self.done = true;
            return Ok(None);
        }
        get_v_at(result, site!("value")).map(Some)
    }
}

/// The iterator of a `for…of` loop or an array pattern. If an error leaves the loop, dropping
/// this closes the iterator.
#[derive(Debug)]
pub struct Iteration(Iterator);

/// `GetIterator` of `Object.entries(value)`, for a loop that closes the iterator itself.
pub fn iterate_entries(value: &Value) -> Completion<Iteration> {
    if intrinsics().iterates_arrays_as_set_up()
        && let Value::Object(object) = value
        && let Some(entries) = object.plain_entries()
    {
        let steps = Steps::Entries(entries.into_iter());
        return Ok(Iteration(Iterator::without_object(steps)));
    }
    iterate(&crate::builtins::direct::object_entries(value)?, "")
}

/// An array of a key and a value.
pub(crate) fn create_entry(key: Value, value: Value) -> Value {
    crate::create_array_from_list([key, value]).into()
}

/// `GetIterator` for a loop or pattern that closes the iterator itself.
pub fn iterate(value: &Value, name: &str) -> Completion<Iteration> {
    get_iterator(value, name).map(Iteration)
}

impl Iteration {
    /// `IteratorClose` with a normal, `break` or `return` completion; nothing once it is done.
    pub fn close(&mut self) -> Completion<()> {
        if std::mem::replace(&mut self.0.done, true) {
            return Ok(());
        }
        self.0.close()
    }

    /// Passes on how a generator goes on inside of a pattern. If that is with `return`, this
    /// closes the iterator, whose error wins.
    pub fn close_on_return<T>(
        &mut self,
        resumed: StatementCompletion<T>,
    ) -> StatementCompletion<T> {
        if let Err(Abrupt::Return(_)) = resumed {
            self.close()?;
        }
        resumed
    }
}

impl std::ops::Deref for Iteration {
    type Target = Iterator;

    fn deref(&self) -> &Iterator {
        &self.0
    }
}

impl std::ops::DerefMut for Iteration {
    fn deref_mut(&mut self) -> &mut Iterator {
        &mut self.0
    }
}

impl Drop for Iteration {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

impl Iterator {
    /// All values, if it has just started with an array that has no holes.
    pub(crate) fn take_dense(&self) -> Option<Vec<Value>> {
        let mut values = Vec::new();
        self.copy_dense(&mut values, 0).then_some(values)
    }

    /// Adds the same to `values`, with room for `more` after them, and says whether it could.
    fn copy_dense(&self, values: &mut Vec<Value>, more: usize) -> bool {
        match &self.steps {
            Steps::Array(array, 0) => array.copy_dense_elements(values, more),
            _ => false,
        }
    }

    /// [`close_after`](Self::close_after) for `for await`: `AsyncIteratorClose`.
    pub async fn close_after_async(
        &self,
        coroutine: &crate::Coroutine,
        completion: StatementCompletion,
    ) -> StatementCompletion {
        let Err(abrupt) = completion else {
            return Ok(());
        };
        let closed = async {
            let Some(result) = self.call_return()? else {
                return Ok(());
            };
            match coroutine.await_value(result).await? {
                Value::Object(_) => Ok(()),
                result => Err(not_an_object(&result)),
            }
        }
        .await;
        match (abrupt, closed) {
            (Abrupt::Throw(value), _) => Err(Abrupt::Throw(value)),
            (_, Err(throw)) => Err(throw.into()),
            (abrupt, _) => Err(abrupt),
        }
    }
}

pub(crate) fn not_an_object(result: &Value) -> Throw {
    error::type_error(&format!(
        "Iterator result {} is not an object",
        error::describe(result)
    ))
}

/// `IteratorToList`: every value of an iterable, for spread.
pub fn iterable_to_list(value: &Value, name: &str) -> Completion<Vec<Value>> {
    let mut values = Vec::new();
    add_iterable(&mut values, value, name, 0)?;
    Ok(values)
}

/// Adds every value of an iterable to those that an array literal has so far, and makes room for
/// `more` that follow.
pub fn add_iterable(
    values: &mut Vec<Value>,
    value: &Value,
    name: &str,
    more: usize,
) -> Completion<()> {
    let mut iterator = get_iterator(value, name)?;
    if iterator.copy_dense(values, more) {
        return Ok(());
    }
    while let Some(value) = iterator.step_value()? {
        values.push(value);
    }
    Ok(())
}

/// The value of `[...value].map(…)` that a program has as `value.map(…)`, where it declares `value`
/// to be an array.
pub fn declared_list(value: Value) -> Completion<Value> {
    if crate::is_array(&value)? {
        Ok(value)
    } else {
        Err(not_a_list(&value))
    }
}

/// The elements of such an array as a list, with its holes.
pub fn declared_elements<L: List<Element = Value>>(value: &Value) -> Completion<Instance<L>> {
    let (true, Value::Object(object)) = (crate::is_array(value)?, value) else {
        return Err(not_a_list(value));
    };
    let mut elements = Vec::new();
    if object.copy_dense_elements(&mut elements, 0) {
        return Ok(Instance::collected(elements));
    }
    // Arrays have no more.
    let length = u32::try_from(super::length_of_array_like(object)?).unwrap_or(u32::MAX);
    let list = Instance::<L>::with_length(f64::from(length))?;
    for index in 0..length {
        let key = PropertyKey::Index(index);
        if object.has_property(&key)? {
            list.set_at(i64::from(index), object.get(&key, value)?);
        }
    }
    Ok(list)
}

#[cold]
fn not_a_list(value: &Value) -> Throw {
    if !value.is_nullish() {
        return crate::list::wrong_type(value, "list");
    }
    match crate::to_string(value) {
        Ok(value) => error::type_error(&format!(
            "Cannot read properties of {value} (reading 'map')"
        )),
        Err(thrown) => thrown,
    }
}

/// The array of what `...value` passes to a rest parameter.
pub fn spread_argument(value: &Value, name: &str) -> Completion<Value> {
    let values = spread_arguments(value, name)?;
    Ok(Value::Object(crate::array::create_array_from_list(values)))
}

/// `ArgumentListEvaluation` of `...value`.
pub fn spread_arguments(value: &Value, name: &str) -> Completion<Vec<Value>> {
    let mut values = Vec::new();
    add_arguments(&mut values, value, name, 0)?;
    Ok(values)
}

/// Adds the values of `...value` to the arguments that a call has so far, and makes room for
/// `more` that follow.
pub fn add_arguments(
    values: &mut Vec<Value>,
    value: &Value,
    name: &str,
    more: usize,
) -> Completion<()> {
    if value.is_nullish() {
        let value = if matches!(value, Value::Null) {
            "null"
        } else {
            "undefined"
        };
        return Err(error::type_error(&format!(
            "{name} is not iterable (cannot read property {value})"
        )));
    }
    if get_v_at(value, symbol_site!(iterator))?
        .as_callable()
        .is_none()
    {
        return Err(error::type_error(
            "Spread syntax requires ...iterable[Symbol.iterator] to be a function",
        ));
    }
    add_iterable(values, value, name, more)
}

/// `EnumerateObjectProperties`: the keys `for…in` visits. As in V8, those are the ones that the
/// object has at the start and that are still there when it is their turn.
#[derive(Debug)]
pub struct PropertyEnumerator {
    object: Option<Object>,
    keys: Keys,
}

/// The keys that a `for…in` loop still has to visit.
#[derive(Debug)]
enum Keys {
    /// Those of a shape from a position on, which the object had when the loop started. The
    /// object has the same keys for as long as it has the shape.
    Shared(&'static Shape, usize),
    /// Those of an ordinary object with this layout. While it has that, the keys are there.
    Listed(std::vec::IntoIter<PropertyKey>, Layout),
    /// Any others.
    Own(std::vec::IntoIter<PropertyKey>),
}

/// Starts `for (… in value)`: nothing for `undefined` and `null`.
pub fn enumerate_object_properties(value: &Value) -> Completion<PropertyEnumerator> {
    if value.is_nullish() {
        return Ok(PropertyEnumerator {
            object: None,
            keys: Keys::Own(Vec::new().into_iter()),
        });
    }
    let object = super::to_object(value)?;
    let inherits_none = object.inherits_no_enumerable();
    if inherits_none && let Some(shape) = object.plain_shape() {
        return Ok(PropertyEnumerator {
            object: Some(object),
            keys: Keys::Shared(shape, 0),
        });
    }
    if inherits_none && let Some((keys, layout)) = object.plain_enumerable() {
        return Ok(PropertyEnumerator {
            object: Some(object),
            keys: Keys::Listed(keys.into_iter(), layout),
        });
    }
    let mut keys = object.own_property_keys()?;
    if !inherits_none {
        let own = std::mem::take(&mut keys);
        keys = keys_of_chain(&object, own)?;
    }
    Ok(PropertyEnumerator {
        object: Some(object),
        keys: Keys::Own(keys.into_iter()),
    })
}

/// The keys of enumerable properties of `object`, whose own keys are `own`, and of what it
/// inherits from. A proxy is only asked about its properties when it is their turn.
fn keys_of_chain(object: &Object, own: Vec<PropertyKey>) -> Completion<Vec<PropertyKey>> {
    let mut keys = Vec::new();
    let mut found = FxHashSet::default();
    let mut next = Some((object.clone(), own));
    while let Some((object, own)) = next {
        let is_proxy = matches!(object.slots(), Slots::Proxy(_));
        for key in own {
            if found.insert(key.clone())
                && (is_proxy || object.is_own_enumerable(&key)? == Some(true))
            {
                keys.push(key);
            }
        }
        next = match object.get_prototype_of()? {
            Some(prototype) => {
                let own = prototype.own_property_keys()?;
                Some((prototype, own))
            }
            None => None,
        };
    }
    Ok(keys)
}

impl PropertyEnumerator {
    /// The next key, as a String.
    pub fn step_value(&mut self) -> Completion<Option<Value>> {
        loop {
            let key = match &mut self.keys {
                Keys::Shared(shape, next) => {
                    let Some(entry) = shape.entries().get(*next) else {
                        return Ok(None);
                    };
                    *next += 1;
                    if entry.key.is_symbol() {
                        continue;
                    }
                    let now = self.object.as_ref().and_then(Object::plain_shape);
                    if now.is_some_and(|now| std::ptr::eq(now, *shape)) {
                        if entry.attributes.enumerable {
                            return Ok(Some(entry.key.to_value()));
                        }
                        continue;
                    }
                    entry.key.clone()
                }
                Keys::Listed(keys, layout) => {
                    let Some(key) = keys.next() else {
                        return Ok(None);
                    };
                    let now = self.object.as_ref().and_then(Object::plain_layout);
                    if now == Some(*layout) {
                        return Ok(Some(key.into_value()));
                    }
                    key
                }
                Keys::Own(keys) => match keys.next() {
                    Some(key) if key.is_symbol() => continue,
                    Some(key) => key,
                    None => return Ok(None),
                },
            };
            let mut next = self.object.clone();
            while let Some(object) = next {
                match object.is_own_enumerable(&key)? {
                    Some(true) => return Ok(Some(key.into_value())),
                    Some(false) => break,
                    None => next = object.get_prototype_of()?,
                }
            }
        }
    }
}
