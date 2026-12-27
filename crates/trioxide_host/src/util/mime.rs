//! `util.MIMEType` and `util.MIMEParams`.

use std::cell::{OnceCell, RefCell};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, StringBuilder, Symbol,
    Throw, Value,
};

const QUOTE: u16 = b'"' as u16;
const BACKSLASH: u16 = b'\\' as u16;
const SEMICOLON: u16 = b';' as u16;
const EQUALS: u16 = b'=' as u16;
const SLASH: u16 = b'/' as u16;

/// A character of a token of HTTP.
fn is_token(unit: u16) -> bool {
    u8::try_from(unit)
        .is_ok_and(|it| it.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&it))
}

/// A character that can be in quotes.
fn is_quotable(unit: u16) -> bool {
    matches!(unit, 0x09 | 0x20..=0x7e | 0x80..=0xff)
}

fn is_space(unit: u16) -> bool {
    matches!(unit, 0x09 | 0x0a | 0x0d | 0x20)
}

fn lowercase(text: &[u16]) -> JsString {
    let lower = |unit: &u16| match *unit {
        unit @ 0x41..=0x5a => unit + 0x20,
        unit => unit,
    };
    JsString::from_utf16(&text.iter().map(lower).collect::<Vec<_>>())
}

fn without_end(text: &[u16]) -> &[u16] {
    let end = text.iter().rposition(|unit| !is_space(*unit));
    &text[..end.map_or(0, |at| at + 1)]
}

/// What comes before one of `ends`, or all.
fn until(text: &[u16], ends: &[u16]) -> usize {
    let found = text.iter().position(|unit| ends.contains(unit));
    found.unwrap_or(text.len())
}

#[cold]
fn invalid(kind: &str, shown: &JsString, at: Option<usize>) -> Throw {
    let quoted = js::host_global_at(js::site!("JSON"))
        .and_then(|json| {
            js::Method::member(&json, js::site!("stringify"))?
                .call(&[shown.clone().into()], "JSON.stringify")
        })
        .and_then(|text| js::to_string(&text));
    let shown = match quoted {
        Ok(text) => text,
        Err(error) => return error,
    };
    let place = at.map_or_else(String::new, |at| format!(" at {at}"));
    let message = format!("The MIME syntax for a {kind} in {shown} is invalid{place}");
    js::coded_error(ErrorKind::Type, "ERR_INVALID_MIME_SYNTAX", &message)
}

/// Checks a name, which can't be empty.
fn check(kind: &str, text: &[u16], shown: &JsString) -> Completion<()> {
    let at = text.iter().position(|unit| !is_token(*unit));
    if at.is_none() && !text.is_empty() {
        return Ok(());
    }
    Err(invalid(kind, shown, at))
}

/// Reads the parameters after the type into a `Map`. What isn't valid is left out.
fn parse_parameters(source: &[u16], map: &Value) -> Completion<()> {
    let has = js::Method::member(map, js::site!("has"))?;
    let set = js::Method::member(map, js::site!("set"))?;
    let mut rest = without_end(source);
    while !rest.is_empty() {
        rest = &rest[rest.iter().take_while(|unit| is_space(**unit)).count()..];
        let (raw_name, after) = rest.split_at(until(rest, &[SEMICOLON, EQUALS]));
        let Some((mark, after)) = after.split_first() else {
            break;
        };
        rest = after;
        if *mark == SEMICOLON {
            continue;
        }
        let Some(first) = rest.first() else {
            break;
        };
        let value;
        if *first == QUOTE {
            let mut inside = Vec::new();
            let mut at = 1;
            while let Some(&unit) = rest.get(at) {
                at += 1;
                match (unit, rest.get(at)) {
                    (QUOTE, _) => break,
                    (BACKSLASH, Some(&escaped)) => {
                        inside.push(escaped);
                        at += 1;
                    }
                    (unit, _) => inside.push(unit),
                }
            }
            rest = &rest[at..];
            value = inside;
        } else {
            let (raw, after) = rest.split_at(until(rest, &[SEMICOLON]));
            rest = after;
            value = without_end(raw).to_vec();
            if value.is_empty() {
                rest = rest.get(1..).unwrap_or_default();
                continue;
            }
        }
        rest = rest.get(1..).unwrap_or_default();
        let is_valid = !raw_name.is_empty()
            && raw_name.iter().all(|unit| is_token(*unit))
            && value.iter().all(|unit| is_quotable(*unit));
        if !is_valid {
            continue;
        }
        let name = Value::from(lowercase(raw_name));
        if !js::to_boolean(&has.call(std::slice::from_ref(&name), "map.has")?) {
            set.call(&[name, JsString::from_utf16(&value).into()], "map.set")?;
        }
    }
    Ok(())
}

/// A value as it is written, in quotes if it has to be.
fn encode(out: &mut StringBuilder, value: &JsString) {
    let units = value.to_units();
    if !units.is_empty() && units.iter().all(|unit| is_token(*unit)) {
        out.push(value);
        return;
    }
    out.push_unit(QUOTE);
    for unit in units {
        if matches!(unit, QUOTE | BACKSLASH) {
            out.push_unit(BACKSLASH);
        }
        out.push_unit(unit);
    }
    out.push_unit(QUOTE);
}

/// What a `MIMEParams` keeps: a `Map` of strings.
struct Parameters(Value);

fn new_parameters(prototype: &Object) -> Completion {
    let map = js::evaluate_new(&js::host_global_at(js::site!("Map"))?, &[], "Map")?;
    let own = Box::new(Parameters(map));
    Ok(js::host_object(&prototype.into(), own).into())
}

fn map_of(this: &Value) -> Completion<Value> {
    match js::host_data::<Parameters>(this) {
        Some(Parameters(map)) => Ok(map.clone()),
        None => Err(js::type_error(
            "Cannot read private member #data from an object whose class did not declare it",
        )),
    }
}

fn delegate(call: &Call<'_>, site: &'static js::Site) -> Completion {
    js::Method::member(&map_of(call.this)?, site)?.call(call.arguments, "map")
}

/// A generator of what one of the map's own iterators gives.
fn generate(call: &Call<'_>, site: &'static js::Site) -> Completion {
    let map = map_of(call.this)?;
    js::generator(|own| async move {
        let items = js::Method::member(&map, site)?.call(&[], "map")?;
        own.yield_delegate(items).await?;
        Ok(Value::Undefined)
    })
}

fn set(call: &Call<'_>) -> Completion {
    let map = map_of(call.this)?;
    let name = js::to_string(call.borrowed(0))?;
    let value = js::to_string(call.borrowed(1))?;
    check("parameter name", &name.to_units(), &name)?;
    if let Some(at) = value.to_units().iter().position(|unit| !is_quotable(*unit)) {
        return Err(invalid("parameter value", &value, Some(at)));
    }
    js::Method::member(&map, js::site!("set"))?.call(&[name.into(), value.into()], "map.set")?;
    Ok(Value::Undefined)
}

fn parameters_text(this: &Value) -> Completion<JsString> {
    let mut out = StringBuilder::default();
    for (index, entry) in js::iterable_to_list(&map_of(this)?, "map")?
        .iter()
        .enumerate()
    {
        if index > 0 {
            out.push_unit(SEMICOLON);
        }
        out.push(&js::to_string(&js::get_element_at(entry, 0)?)?);
        out.push_unit(EQUALS);
        encode(&mut out, &js::to_string(&js::get_element_at(entry, 1)?)?);
    }
    Ok(out.finish())
}

fn hide_copy(prototype: &Object, from: &str, key: impl Into<js::PropertyKey>) -> Completion<()> {
    let method = js::get_v(&prototype.into(), &from.into())?;
    prototype.define_value(key, method, Attributes::HIDDEN);
    Ok(())
}

fn make_parameters() -> Completion<(Object, Object)> {
    let (class, prototype) = js::native_class("MIMEParams", 0, None, |call| {
        if call.new_target.is_none() {
            return Err(js::type_error(
                "Class constructor MIMEParams cannot be invoked without 'new'",
            ));
        }
        new_parameters(&js::prototype_for(call, &classes().parameters.1)?)
    })?;
    prototype.define_methods(&[
        ("delete", 1, |call| {
            delegate(call, js::site!("delete"))?;
            Ok(Value::Undefined)
        }),
        ("get", 1, |call| {
            let found = delegate(call, js::site!("get"))?;
            Ok(if found.is_undefined() {
                Value::Null
            } else {
                found
            })
        }),
        ("has", 1, |call| delegate(call, js::site!("has"))),
        ("set", 2, set),
        ("entries", 0, |call| generate(call, js::site!("entries"))),
        ("keys", 0, |call| generate(call, js::site!("keys"))),
        ("values", 0, |call| generate(call, js::site!("values"))),
        ("toString", 0, |call| Ok(parameters_text(call.this)?.into())),
    ]);
    hide_copy(&prototype, "entries", Symbol::iterator())?;
    hide_copy(&prototype, "toString", "toJSON")?;
    Ok((class, prototype))
}

/// What a `MIMEType` keeps.
struct Type {
    kind: RefCell<JsString>,
    subtype: RefCell<JsString>,
    parameters: Value,
}

fn with_type<T>(this: &Value, read: impl FnOnce(&Type) -> Completion<T>) -> Completion<T> {
    match js::host_data::<Type>(this) {
        Some(own) => read(own),
        None => Err(js::type_error(
            "Cannot read private member #type from an object whose class did not declare it",
        )),
    }
}

fn construct_type(call: &Call<'_>) -> Completion {
    if call.new_target.is_none() {
        return Err(js::type_error(
            "Class constructor MIMEType cannot be invoked without 'new'",
        ));
    }
    let source = js::to_string(call.borrowed(0))?;
    let units = source.to_units();
    let rest = &units[units.iter().take_while(|unit| is_space(**unit)).count()..];
    let (kind, rest) = rest.split_at(until(rest, &[SLASH]));
    let at = kind.iter().position(|unit| !is_token(*unit));
    if rest.is_empty() || kind.is_empty() || at.is_some() {
        return Err(invalid("type", &source, at));
    }
    let (raw, rest) = rest[1..].split_at(until(&rest[1..], &[SEMICOLON]));
    let subtype = without_end(raw);
    check("subtype", subtype, &source)?;
    let parameters = new_parameters(&classes().parameters.1)?;
    parse_parameters(rest.get(1..).unwrap_or_default(), &map_of(&parameters)?)?;
    let own = Type {
        kind: RefCell::new(lowercase(kind)),
        subtype: RefCell::new(lowercase(subtype)),
        parameters,
    };
    let prototype = js::prototype_for(call, &classes().types.1)?;
    Ok(js::host_object(&prototype.into(), Box::new(own)).into())
}

/// Sets the type or the subtype.
fn change(call: &Call<'_>, name: &str, part: fn(&Type) -> &RefCell<JsString>) -> Completion {
    let text = js::to_string(call.borrowed(0))?;
    check(name, &text.to_units(), &text)?;
    with_type(call.this, |own| {
        part(own).replace(lowercase(&text.to_units()));
        Ok(Value::Undefined)
    })
}

fn essence(own: &Type) -> StringBuilder {
    let mut out = StringBuilder::default();
    out.push(&own.kind.borrow());
    out.push_unit(SLASH);
    out.push(&own.subtype.borrow());
    out
}

fn make_type() -> Completion<(Object, Object)> {
    let (class, prototype) = js::native_class("MIMEType", 1, None, construct_type)?;
    let hidden = Attributes::HIDDEN;
    prototype.define_accessor(
        "type",
        |call| with_type(call.this, |own| Ok(own.kind.borrow().clone().into())),
        Some(|call| change(call, "type", |own| &own.kind)),
        hidden,
    );
    prototype.define_accessor(
        "subtype",
        |call| with_type(call.this, |own| Ok(own.subtype.borrow().clone().into())),
        Some(|call| change(call, "subtype", |own| &own.subtype)),
        hidden,
    );
    prototype.define_accessor(
        "essence",
        |call| with_type(call.this, |own| Ok(essence(own).finish().into())),
        None,
        hidden,
    );
    prototype.define_accessor(
        "params",
        |call| with_type(call.this, |own| Ok(own.parameters.clone())),
        None,
        hidden,
    );
    prototype.define_methods(&[("toString", 0, |call| {
        with_type(call.this, |own| {
            let mut out = essence(own);
            let parameters = parameters_text(&own.parameters)?;
            if !parameters.is_empty() {
                out.push_unit(SEMICOLON);
                out.push(&parameters);
            }
            Ok(out.finish().into())
        })
    })]);
    hide_copy(&prototype, "toString", "toJSON")?;
    Ok((class, prototype))
}

/// The constructor and the prototype of each class.
#[derive(Clone)]
struct Classes {
    parameters: (Object, Object),
    types: (Object, Object),
}

fn classes() -> Classes {
    thread_local!(static CLASSES: OnceCell<Classes> = const { OnceCell::new() });
    CLASSES.with(|classes| {
        let make = || Classes {
            parameters: make_parameters().expect("a class that extends nothing"),
            types: make_type().expect("a class that extends nothing"),
        };
        classes.get_or_init(make).clone()
    })
}

pub(super) fn define(own: &Object) {
    let Classes { parameters, types } = classes();
    own.define_value("MIMEType", types.0, Attributes::ALL);
    own.define_value("MIMEParams", parameters.0, Attributes::ALL);
}
