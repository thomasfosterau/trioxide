//! The class `URLSearchParams`.

use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, PropertyKey, Throw,
    Value,
};
use url::form_urlencoded;

use super::{Address, SEARCH, check_count, define_class, is_too_deep};
use crate::errors;

/// The prototypes of the class and of its iterators.
struct Prototypes {
    params: Object,
    iterator: Object,
}

thread_local!(static PROTOTYPES: OnceCell<Prototypes> = const { OnceCell::new() });

/// Names and values.
#[derive(Default)]
pub(super) struct Query {
    pairs: RefCell<Vec<[JsString; 2]>>,
}

/// What a `URLSearchParams` holds.
struct Params {
    query: Rc<Query>,
    /// The URL that changes with it.
    address: Option<Rc<RefCell<Address>>>,
}

/// What an iterator over one holds.
struct Iteration {
    query: Rc<Query>,
    index: Cell<usize>,
    part: Part,
}

/// What an iterator returns of each pair.
#[derive(Clone, Copy)]
enum Part {
    Name,
    Value,
    Both,
}

impl Query {
    /// The query of a URL or the body of a form, without `?`.
    pub(super) fn parse(&self, text: &JsString) {
        *self.pairs.borrow_mut() = parsed(text);
    }

    /// The `application/x-www-form-urlencoded` serializer.
    pub(super) fn to_text(&self) -> String {
        let pairs = self.pairs.borrow();
        let mut out = String::with_capacity(pairs.len() * 16);
        for [name, value] in pairs.iter() {
            if !out.is_empty() {
                out.push('&');
            }
            encode(name, &mut out);
            out.push('=');
            encode(value, &mut out);
        }
        out
    }
}

impl Params {
    #[inline]
    fn of(value: &Value) -> Completion<&Self> {
        js::host_data(value).ok_or_else(|| invalid_this("URLSearchParams"))
    }

    fn changed(&self) {
        if let Some(address) = &self.address {
            address.borrow_mut().set(SEARCH, &self.query.to_text());
        }
    }
}

fn parsed(text: &JsString) -> Vec<[JsString; 2]> {
    let Some(ascii) = text.as_ascii() else {
        return decoded(&text.to_string()).collect();
    };
    let mut pairs = Vec::new();
    let mut start = 0;
    for part in ascii.split('&') {
        let end = start + part.len();
        if part.bytes().any(|it| matches!(it, b'%' | b'+')) {
            pairs.extend(decoded(part));
        } else if !part.is_empty() {
            // What is as it was given needs no text of its own.
            let name_end = part.find('=').map_or(end, |it| start + it);
            let value = (name_end + 1).min(end);
            pairs.push([text.substring(start, name_end), text.substring(value, end)]);
        }
        start = end + 1;
    }
    pairs
}

fn decoded(text: &str) -> impl Iterator<Item = [JsString; 2]> {
    form_urlencoded::parse(text.as_bytes())
        .map(|(name, value)| [name, value].map(|it| it.into_owned().into()))
}

fn encode(text: &JsString, out: &mut String) {
    match text.as_ascii() {
        Some(text) => out.extend(form_urlencoded::byte_serialize(text.as_bytes())),
        None => out.extend(form_urlencoded::byte_serialize(text.to_string().as_bytes())),
    }
}

#[cold]
fn invalid_this(name: &str) -> Throw {
    let message = format!("Value of \"this\" must be of type {name}");
    js::coded_error(ErrorKind::Type, "ERR_INVALID_THIS", &message)
}

/// A value as a String without halves of surrogate pairs.
#[inline]
fn text(value: &Value) -> Completion<JsString> {
    let text = js::to_string(value)?;
    Ok(if text.is_well_formed() {
        text
    } else {
        text.to_string().into()
    })
}

/// Which pairs a call is about, by the name and, unless that is `undefined`, the value it has.
struct Wanted {
    name: JsString,
    value: Option<JsString>,
}

impl Wanted {
    fn of(call: &Call<'_>) -> Completion<Self> {
        check_count(call, &["name"])?;
        let name = text(call.borrowed(0))?;
        let value = match call.borrowed(1) {
            Value::Undefined => None,
            value => Some(text(value)?),
        };
        Ok(Self { name, value })
    }

    fn is(&self, [name, value]: &[JsString; 2]) -> bool {
        *name == self.name && self.value.as_ref().is_none_or(|wanted| value == wanted)
    }
}

/// The pair that a call has as its arguments.
fn pair(call: &Call<'_>) -> Completion<[JsString; 2]> {
    check_count(call, &["name", "value"])?;
    Ok([text(call.borrowed(0))?, text(call.borrowed(1))?])
}

/// The `searchParams` of a URL.
pub(super) fn of_address(query: Rc<Query>, address: Rc<RefCell<Address>>) -> Value {
    let prototype = PROTOTYPES.with(|own| own.get().map(|own| own.params.clone()));
    let params = Params {
        query,
        address: Some(address),
    };
    js::host_object(&prototype.unwrap_or_default().into(), Box::new(params)).into()
}

/// `new URLSearchParams(init)`.
fn construct(call: &Call<'_>) -> Completion {
    if call.new_target.is_none() {
        let message = "Class constructor URLSearchParams cannot be invoked without 'new'";
        return Err(js::type_error(message));
    }
    let query = Query::default();
    match call.borrowed(0) {
        Value::Undefined | Value::Null => {}
        init @ Value::Object(object) => {
            *query.pairs.borrow_mut() = match js::host_data::<Params>(init) {
                Some(other) => other.query.pairs.borrow().clone(),
                None => pairs_from(init, object)?,
            };
        }
        init => {
            let text = js::to_string(init)?;
            let start = usize::from(text.code_unit_at(0) == Some(b'?'.into()));
            query.parse(&text.substring(start, text.len()));
        }
    }
    let default = PROTOTYPES.with(|own| own.get().map(|own| own.params.clone()));
    let prototype = js::prototype_for(call, &default.unwrap_or_default())?;
    let params = Params {
        query: Rc::new(query),
        address: None,
    };
    Ok(js::host_object(&prototype.into(), Box::new(params)).into())
}

/// The names and values of an iterable of pairs, or else of the object's own properties.
fn pairs_from(init: &Value, object: &Object) -> Completion<Vec<[JsString; 2]>> {
    let mut pairs = Vec::new();
    let method = js::get_v(init, &js::Symbol::iterator().into())?;
    if method.is_nullish() {
        for key in object.own_property_keys()? {
            let own = object.get_own_property(&key)?;
            if own.is_some_and(|it| it.attributes.enumerable) {
                let value = js::get_v(init, &key)?;
                pairs.push([text(&key.to_value())?, text(&value)?]);
            }
        }
        return Ok(pairs);
    }
    let mut iterator = js::get_iterator(init, "init")?;
    while let Some(pair) = iterator.step_value()? {
        pairs.push(pair_from(&pair).map_err(|error| iterator.close_after_throw(error))?);
    }
    Ok(pairs)
}

fn pair_from(pair: &Value) -> Completion<[JsString; 2]> {
    let own = if pair.is_nullish() {
        Vec::new()
    } else {
        js::iterable_to_list(pair, "pair")?
    };
    let [name, value] = &own[..] else {
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_INVALID_TUPLE",
            "Each query pair must be an iterable [name, value] tuple",
        ));
    };
    Ok([text(name)?, text(value)?])
}

fn size(call: &Call<'_>) -> Completion {
    Ok(Params::of(call.this)?.query.pairs.borrow().len().into())
}

fn append(call: &Call<'_>) -> Completion {
    let params = Params::of(call.this)?;
    let pair = pair(call)?;
    params.query.pairs.borrow_mut().push(pair);
    params.changed();
    Ok(Value::Undefined)
}

fn delete(call: &Call<'_>) -> Completion {
    let params = Params::of(call.this)?;
    let wanted = Wanted::of(call)?;
    params.query.pairs.borrow_mut().retain(|it| !wanted.is(it));
    params.changed();
    Ok(Value::Undefined)
}

fn get(call: &Call<'_>) -> Completion {
    let params = Params::of(call.this)?;
    check_count(call, &["name"])?;
    let name = text(call.borrowed(0))?;
    let pairs = params.query.pairs.borrow();
    let pair = pairs.iter().find(|it| it[0] == name);
    Ok(pair.map_or(Value::Null, |[_, value]| Value::String(value.clone())))
}

fn get_all(call: &Call<'_>) -> Completion {
    let params = Params::of(call.this)?;
    check_count(call, &["name"])?;
    let name = text(call.borrowed(0))?;
    let pairs = params.query.pairs.borrow();
    let values = pairs.iter().filter(|it| it[0] == name);
    Ok(js::create_array_from_list(values.map(|it| Value::String(it[1].clone()))).into())
}

fn has(call: &Call<'_>) -> Completion {
    let params = Params::of(call.this)?;
    let wanted = Wanted::of(call)?;
    let pairs = params.query.pairs.borrow();
    Ok(pairs.iter().any(|it| wanted.is(it)).into())
}

fn set(call: &Call<'_>) -> Completion {
    let params = Params::of(call.this)?;
    let [name, value] = pair(call)?;
    let mut pairs = params.query.pairs.borrow_mut();
    if let Some(first) = pairs.iter().position(|it| it[0] == name) {
        pairs[first][1] = value;
        let mut index = 0;
        pairs.retain(|it| {
            index += 1;
            index <= first + 1 || it[0] != name
        });
    } else {
        pairs.push([name, value]);
    }
    drop(pairs);
    params.changed();
    Ok(Value::Undefined)
}

/// `sort()`: by name, in code units.
fn sort(call: &Call<'_>) -> Completion {
    let params = Params::of(call.this)?;
    let mut pairs = params.query.pairs.borrow_mut();
    pairs.sort_by(|a, b| a[0].cmp(&b[0]));
    drop(pairs);
    params.changed();
    Ok(Value::Undefined)
}

fn for_each(call: &Call<'_>) -> Completion {
    let params = Params::of(call.this)?;
    let callback = call.borrowed(0);
    if callback.as_object().is_none_or(|it| !it.is_callable()) {
        return Err(errors::invalid_type(
            "callback",
            "of type function",
            callback,
        ));
    }
    let mut index = 0;
    // The callback can change them.
    loop {
        let Some([name, value]) = params.query.pairs.borrow().get(index).cloned() else {
            return Ok(Value::Undefined);
        };
        let arguments = [value.into(), name.into(), call.this.clone()];
        js::call(callback, call.borrowed(1), &arguments)?;
        index += 1;
    }
}

fn to_text(call: &Call<'_>) -> Completion {
    Ok(Params::of(call.this)?.query.to_text().into())
}

fn iterate(call: &Call<'_>, part: Part) -> Completion {
    let iteration = Iteration {
        query: Rc::clone(&Params::of(call.this)?.query),
        index: Cell::new(0),
        part,
    };
    let prototype = PROTOTYPES.with(|own| own.get().map(|own| own.iterator.clone()));
    Ok(js::host_object(&prototype.unwrap_or_default().into(), Box::new(iteration)).into())
}

/// The `next` of the iterators.
fn next(call: &Call<'_>) -> Completion {
    let iteration: Option<&Iteration> = js::host_data(call.this);
    let it = iteration.ok_or_else(|| invalid_this("URLSearchParamsIterator"))?;
    let pairs = it.query.pairs.borrow();
    let Some([name, value]) = pairs.get(it.index.get()) else {
        return Ok(js::create_iter_result_object(Value::Undefined, true));
    };
    it.index.set(it.index.get() + 1);
    let value = match it.part {
        Part::Name => name.clone().into(),
        Part::Value => value.clone().into(),
        Part::Both => {
            js::create_array_from_list([name, value].map(|it| Value::String(it.clone()))).into()
        }
    };
    Ok(js::create_iter_result_object(value, false))
}

/// `params[inspect.custom](depth)`.
fn shown(call: &Call<'_>) -> Completion {
    if is_too_deep(call) {
        return Ok("[Object]".into());
    }
    let pairs = Params::of(call.this)?.query.pairs.borrow();
    let show = |text: &JsString| js::inspect(&text.clone().into());
    let shown = pairs
        .iter()
        .map(|[name, value]| format!("{} => {}", show(name), show(value)));
    let shown: Vec<_> = shown.collect();
    let text = shown.join(", ");
    Ok(if shown.is_empty() {
        "URLSearchParams {}".into()
    } else if text.encode_utf16().count() <= 72 {
        format!("URLSearchParams {{ {text} }}").into()
    } else {
        format!("URLSearchParams {{\n  {} }}", shown.join(",\n  ")).into()
    })
}

/// The class, which is global from then on.
pub(super) fn make_class() -> Completion<Object> {
    let (constructor, prototype) = js::native_class("URLSearchParams", 0, None, construct)?;
    prototype.define_accessor("size", size, None, Attributes::ALL);
    prototype.define_functions(&[
        ("append", 2, append),
        ("delete", 1, delete),
        ("get", 1, get),
        ("getAll", 1, get_all),
        ("has", 1, has),
        ("set", 2, set),
        ("sort", 0, sort),
        ("entries", 0, |call| iterate(call, Part::Both)),
        ("forEach", 1, for_each),
        ("keys", 0, |call| iterate(call, Part::Name)),
        ("values", 0, |call| iterate(call, Part::Value)),
        ("toString", 0, to_text),
    ]);
    let entries = js::get_v(&(&prototype).into(), &PropertyKey::from("entries"))?;
    prototype.define_value(js::Symbol::iterator(), entries, Attributes::HIDDEN);
    let custom = js::shared_symbol("nodejs.util.inspect.custom");
    prototype.define_symbol_method(custom, 1, shown);
    define_class("URLSearchParams", &constructor, &prototype);

    let iterator = Object::create(Some(js::iterator_prototype()));
    iterator.define_functions(&[("next", 0, next)]);
    iterator.to_string_tag("URLSearchParams Iterator");
    PROTOTYPES.with(|own| {
        own.get_or_init(|| Prototypes {
            params: prototype,
            iterator,
        });
    });
    Ok(constructor)
}
