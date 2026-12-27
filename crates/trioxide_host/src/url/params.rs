//! The class `URLSearchParams`.

use std::{
    cell::{OnceCell, RefCell},
    rc::Rc,
};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, PropertyKey, Throw,
    Value,
};
use url::form_urlencoded;

use super::{Address, SEARCH, check_count, define_class, is_too_deep};
use crate::errors;

/// The prototype of the class, and its iterators.
struct Own {
    prototype: Object,
    iterators: js::PairIterators,
}

thread_local!(static OWN: OnceCell<Own> = const { OnceCell::new() });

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
    let bytes = ascii.as_bytes();
    let mut pairs = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        // Where the name ends, and whether the name and the value need to be decoded.
        let (mut name_end, mut coded, mut end) = (None, [false; 2], start);
        while let Some(byte) = bytes.get(end) {
            match byte {
                b'&' => break,
                b'=' if name_end.is_none() => name_end = Some(end),
                b'%' | b'+' => coded[usize::from(name_end.is_some())] = true,
                _ => {}
            }
            end += 1;
        }
        if end > start {
            let name_end = name_end.unwrap_or(end);
            let name = (start, name_end);
            let value = ((name_end + 1).min(end), end);
            let part = |(start, end): (usize, usize), is_coded| {
                if is_coded {
                    decode(&bytes[start..end])
                } else {
                    // What is as it was given needs no text of its own.
                    text.substring(start, end)
                }
            };
            pairs.push([part(name, coded[0]), part(value, coded[1])]);
        }
        start = end + 1;
    }
    pairs
}

/// The text that a name or value stands for.
fn decode(text: &[u8]) -> JsString {
    let digit = |at: usize| char::from(*text.get(at)?).to_digit(16);
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while let Some(byte) = text.get(at) {
        at += 1;
        out.push(match byte {
            b'+' => b' ',
            b'%' => match (digit(at), digit(at + 1)) {
                (Some(high), Some(low)) => {
                    at += 2;
                    u8::try_from(high * 16 + low).unwrap_or_default()
                }
                _ => b'%',
            },
            byte => *byte,
        });
    }
    (&*String::from_utf8_lossy(&out)).into()
}

/// The names and values of a form's body.
#[cfg(feature = "fetch")]
pub(crate) fn form_pairs(text: &JsString) -> Vec<[JsString; 2]> {
    let start = usize::from(text.code_unit_at(0) == Some(b'?'.into()));
    parsed(&text.substring(start, text.len()))
}

/// The body that a `URLSearchParams` is.
#[cfg(feature = "fetch")]
pub(crate) fn form_text(value: &Value) -> Option<String> {
    js::host_data::<Params>(value).map(|it| it.query.to_text())
}

fn decoded(text: &str) -> impl Iterator<Item = [JsString; 2]> {
    form_urlencoded::parse(text.as_bytes())
        .map(|(name, value)| [name, value].map(|it| it.into_owned().into()))
}

fn encode(text: &JsString, out: &mut String) {
    let own;
    let text = if let Some(text) = text.as_ascii() {
        text
    } else {
        own = text.to_string();
        &own
    };
    let mut start = 0;
    for (at, byte) in text.bytes().enumerate() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'*' | b'-' | b'.' | b'_') {
            continue;
        }
        if start < at {
            out.push_str(&text[start..at]);
        }
        start = at + 1;
        if byte == b' ' {
            out.push('+');
            continue;
        }
        let digit = |it: u8| char::from(b"0123456789ABCDEF"[usize::from(it)]);
        out.extend(['%', digit(byte >> 4), digit(byte & 15)]);
    }
    out.push_str(&text[start..]);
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

fn default_prototype() -> Object {
    OWN.with(|own| own.get().map(|own| own.prototype.clone()))
        .unwrap_or_default()
}

/// The `searchParams` of a URL.
pub(super) fn of_address(query: Rc<Query>, address: Rc<RefCell<Address>>) -> Value {
    let prototype = default_prototype();
    let params = Params {
        query,
        address: Some(address),
    };
    js::host_object(&prototype.into(), Box::new(params)).into()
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
    let prototype = js::prototype_for(call, &default_prototype())?;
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

/// An iterator over the names (0), the values (1) or both (2), which sees what changes meanwhile.
fn iterate(call: &Call<'_>, part: u32) -> Completion {
    let query = Rc::clone(&Params::of(call.this)?.query);
    let at = move |index: usize| {
        let pairs = query.pairs.borrow();
        let [name, value] = pairs.get(index)?;
        Some((name.clone().into(), value.clone().into()))
    };
    OWN.with(|own| {
        let own = own.get().expect("set with the class");
        Ok(own.iterators.over(part, at))
    })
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
        ("entries", 0, |call| iterate(call, 2)),
        ("forEach", 1, for_each),
        ("keys", 0, |call| iterate(call, 0)),
        ("values", 0, |call| iterate(call, 1)),
        ("toString", 0, to_text),
    ]);
    let entries = js::get_v(&(&prototype).into(), &PropertyKey::from("entries"))?;
    prototype.define_value(js::Symbol::iterator(), entries, Attributes::HIDDEN);
    let custom = js::shared_symbol("nodejs.util.inspect.custom");
    prototype.define_symbol_method(custom, 1, shown);
    define_class("URLSearchParams", &constructor, &prototype);

    let iterator = Object::create(Some(js::iterator_prototype()));
    iterator.to_string_tag("URLSearchParams Iterator");
    let iterators =
        js::PairIterators::with_error(iterator, || invalid_this("URLSearchParamsIterator"));
    OWN.with(|own| {
        own.get_or_init(|| Own {
            prototype,
            iterators,
        });
    });
    Ok(constructor)
}
