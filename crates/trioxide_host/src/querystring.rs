//! `node:querystring`.

use std::cell::OnceCell;

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, PropertyKey, Value,
};

use crate::buffer;

/// The exports, whose `escape` and `unescape` programs may replace, and what those were.
#[derive(Clone)]
struct Module {
    exports: Object,
    escape: Value,
    unescape: Value,
    unescape_buffer: Value,
}

thread_local! {
    static MODULE: OnceCell<Module> = const { OnceCell::new() };
}

fn module() -> Module {
    MODULE.with(|own| own.get_or_init(make_module).clone())
}

fn make_module() -> Module {
    let exports = Object::new();
    let add = |name: &str, function: &Value| {
        exports.define_value(name, function.clone(), Attributes::ALL);
    };
    let unescape_buffer = js::native_method("unescapeBuffer", 2, unescape_buffer);
    let unescape = js::native_method("qsUnescape", 2, unescape);
    let escape = js::native_method("qsEscape", 1, escape);
    let stringify = js::native_method("stringify", 4, stringify);
    let parse = js::native_method("parse", 4, parse);
    add("unescapeBuffer", &unescape_buffer);
    add("unescape", &unescape);
    add("escape", &escape);
    add("stringify", &stringify);
    add("encode", &stringify);
    add("parse", &parse);
    add("decode", &parse);
    Module {
        exports,
        escape,
        unescape,
        unescape_buffer,
    }
}

/// The exports of `node:querystring`.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(module().exports.into())
}

/// What `escape` and `unescape` are now.
enum Conversion {
    /// The module's own.
    Own,
    /// A function of the program's.
    Given(Value),
}

impl Conversion {
    /// The function in an option, or else the module's one that has `name`, which was `own`.
    fn find(options: &Value, option: &str, name: &str, own: &Value) -> Completion<Self> {
        let mut function = js::get_v(&module().exports.into(), &name.into())?;
        if js::to_boolean(options) {
            let given = js::get_v(options, &option.into())?;
            if given.as_object().is_some_and(Object::is_callable) {
                function = given;
            }
        }
        Ok(if js::is_strictly_equal(&function, own) {
            Self::Own
        } else {
            Self::Given(function)
        })
    }
}

/// `unescapeBuffer(text, spaces)`: decodes percent escapes and leaves alone what isn't one.
fn unescape_buffer(call: &Call<'_>) -> Completion {
    let text = js::to_string(call.borrowed(0))?;
    let has_spaces = js::to_boolean(call.borrowed(1));
    Ok(buffer::create(unescaped(&text, has_spaces)))
}

fn unescaped(text: &JsString, has_spaces: bool) -> Vec<u8> {
    let units = text.to_units();
    let digit = |index: usize| char::from_u32((*units.get(index)?).into())?.to_digit(16);
    let mut out = Vec::with_capacity(units.len());
    let (mut index, mut has_hex) = (0, false);
    while let Some(&unit) = units.get(index) {
        index += 1;
        let mut byte = unit.to_le_bytes()[0];
        if unit == u16::from(b'+') && has_spaces {
            byte = b' ';
        } else if unit == u16::from(b'%')
            && let (Some(high), Some(low)) = (digit(index), digit(index + 1))
        {
            byte = (high << 4 | low).to_le_bytes()[0];
            has_hex = true;
            index += 2;
        }
        out.push(byte);
    }
    if !has_hex {
        out.resize(units.len(), 0);
    }
    out
}

fn unescape_text(text: &JsString, has_spaces: bool) -> Completion<JsString> {
    if let Ok(decoded) = js::decode_uri_component(text) {
        return Ok(decoded);
    }
    let module = module();
    let exports = Value::from(module.exports);
    let own = js::get_v_at(&exports, js::site!("unescapeBuffer"))?;
    if js::is_strictly_equal(&own, &module.unescape_buffer) {
        let bytes = unescaped(text, has_spaces);
        return Ok(buffer::decode(&bytes, buffer::Encoding::Utf8));
    }
    let arguments = [text.clone().into(), has_spaces.into()];
    let bytes = js::call(&own, &exports, &arguments)?;
    let text = js::Method::member(&bytes, js::site!("toString"))?.call(&[], "toString")?;
    js::to_string(&text)
}

fn unescape(call: &Call<'_>) -> Completion {
    let text = js::to_string(call.borrowed(0))?;
    Ok(unescape_text(&text, js::to_boolean(call.borrowed(1)))?.into())
}

fn escape_text(text: &JsString) -> Completion<JsString> {
    js::encode_uri_component(text)
        .map_err(|_| js::coded_error(ErrorKind::Uri, "ERR_INVALID_URI", "URI malformed"))
}

fn escape(call: &Call<'_>) -> Completion {
    let text = js::to_string(call.borrowed(0))?;
    Ok(escape_text(&text)?.into())
}

/// A key or a value as text, which is empty for objects and other things.
fn text_of(value: &Value) -> Completion<JsString> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) if number.get().is_finite() => js::to_string(value),
        Value::BigInt(_) | Value::Boolean(_) => js::to_string(value),
        _ => Ok(JsString::empty()),
    }
}

fn converted(value: &Value, escape: &Conversion) -> Completion<JsString> {
    let text = text_of(value)?;
    match escape {
        Conversion::Own => escape_text(&text),
        Conversion::Given(escape) => {
            js::to_string(&js::call(escape, &Value::Undefined, &[text.into()])?)
        }
    }
}

/// A separator, or what it is by default.
fn separator(value: &Value, default: &'static str) -> Completion<JsString> {
    if js::to_boolean(value) {
        js::to_string(value)
    } else {
        Ok(default.into())
    }
}

/// `stringify(object, separator, equals, options)`.
fn stringify(call: &Call<'_>) -> Completion {
    let source = call.borrowed(0);
    let between = separator(call.borrowed(1), "&")?;
    let equals = separator(call.borrowed(2), "=")?;
    let escape = Conversion::find(
        call.borrowed(3),
        "encodeURIComponent",
        "escape",
        &module().escape,
    )?;
    if source.as_object().is_none_or(Object::is_callable) {
        return Ok(JsString::empty().into());
    }
    let mut out = js::StringBuilder::default();
    let mut is_first = true;
    let mut add = |key: &JsString, value: &Value| {
        if !std::mem::take(&mut is_first) {
            out.push(&between);
        }
        out.push(key);
        out.push(&equals);
        out.push(&converted(value, &escape)?);
        Ok::<_, js::Throw>(())
    };
    for name in js::object_names(source)? {
        let value = js::get_v(source, &js::to_property_key(&name)?)?;
        let key = converted(&name.clone().into(), &escape)?;
        if js::is_array(&value)? {
            for value in js::create_list_from_array_like(&value)? {
                add(&key, &value)?;
            }
        } else {
            add(&key, &value)?;
        }
    }
    Ok(out.finish().into())
}

/// Part of a query: a name or a value that is being read.
struct Field {
    units: Vec<u16>,
    has_escape: bool,
}

/// What `parse` reads a query into.
struct Fields {
    object: Object,
    unescape: Conversion,
}

impl Fields {
    fn decoded(&self, field: &Field) -> Completion {
        let text = JsString::from_utf16(&field.units);
        let decoded = match &self.unescape {
            _ if text.is_empty() => return Ok(text.into()),
            Conversion::Own if !field.has_escape => return Ok(text.into()),
            Conversion::Own => return Ok(unescape_text(&text, false)?.into()),
            Conversion::Given(decode) => {
                js::call(decode, &Value::Undefined, &[text.clone().into()])
            }
        };
        if let Ok(decoded) = decoded {
            return Ok(decoded);
        }
        let exports = module().exports.into();
        let unescape = js::get_v_at(&exports, js::site!("unescape"))?;
        js::call(&unescape, &exports, &[text.into(), true.into()])
    }

    fn add(&self, key: &Field, value: &Field) -> Completion<()> {
        let key: PropertyKey = js::to_property_key(&self.decoded(key)?)?;
        let value = self.decoded(value)?;
        let object = Value::from(&self.object);
        let new = match js::get_v(&object, &key)? {
            Value::Undefined => value,
            current if js::is_array(&current)? => {
                let length = js::get_v_at(&current, js::site!("length"))?;
                return js::put_value(&current, &js::to_property_key(&length)?, value);
            }
            current => js::create_array_from_list([current, value]).into(),
        };
        js::put_value(&object, &key, new)
    }
}

/// Whether there is an escape in a part of a query.
fn has_escape(units: &[u16]) -> bool {
    let is_digit = |unit: u16| u8::try_from(unit).is_ok_and(|it| it.is_ascii_hexdigit());
    let mut found = units.windows(3);
    found.any(|it| it[0] == u16::from(b'%') && is_digit(it[1]) && is_digit(it[2]))
}

/// `parse(query, separator, equals, options)`.
fn parse(call: &Call<'_>) -> Completion {
    let object = Object::create(None);
    let query = match call.borrowed(0) {
        Value::String(query) if !query.is_empty() => query.to_units(),
        _ => return Ok(object.into()),
    };
    let between = separator(call.borrowed(1), "&")?.to_units();
    let equals = separator(call.borrowed(2), "=")?.to_units();
    let options = call.borrowed(3);
    let mut most = 1000.0;
    if js::to_boolean(options)
        && let Value::Number(keys) = js::get_v_at(options, js::site!("maxKeys"))?
    {
        most = if keys.get() > 0.0 { keys.get() } else { -1.0 };
    }
    let fields = Fields {
        object,
        unescape: Conversion::find(
            options,
            "decodeURIComponent",
            "unescape",
            &module().unescape,
        )?,
    };
    // A decoder of the program's sees a space as it would be escaped.
    let space: &[u8] = match fields.unescape {
        Conversion::Own => b" ",
        Conversion::Given(_) => b"%20",
    };
    let field = |units: &[u16]| {
        let mut field = Field {
            has_escape: has_escape(units),
            units: Vec::with_capacity(units.len()),
        };
        for &unit in units {
            if unit == u16::from(b'+') {
                field
                    .units
                    .extend(space.iter().map(|&byte| u16::from(byte)));
            } else {
                field.units.push(unit);
            }
        }
        field
    };
    let mut rest = Some(&*query);
    while let Some(own) = rest {
        let end = position(own, &between);
        let pair = &own[..end.unwrap_or(own.len())];
        rest = end.map(|end| &own[end + between.len()..]);
        if !pair.is_empty() {
            let (key, value) = match position(pair, &equals) {
                Some(at) => (&pair[..at], &pair[at + equals.len()..]),
                None => (pair, &[][..]),
            };
            fields.add(&field(key), &field(value))?;
        } else if rest.is_none() {
            break;
        }
        most -= 1.0;
        if most == 0.0 {
            break;
        }
    }
    Ok(fields.object.into())
}

/// Where a separator is, which isn't empty. Like Node's, this doesn't look for its start again in the
/// character with which something similar ends.
fn position(units: &[u16], separator: &[u16]) -> Option<usize> {
    if let [unit] = separator {
        return units.iter().position(|it| it == unit);
    }
    let mut matched = 0;
    for (index, unit) in units.iter().enumerate() {
        matched = if *unit == separator[matched] {
            matched + 1
        } else {
            0
        };
        if matched == separator.len() {
            return Some(index + 1 - matched);
        }
    }
    None
}

/// Calls a function of the module, for `node:url`.
#[cfg(feature = "url")]
pub(crate) fn call(name: &str, arguments: &[Value]) -> Completion {
    let exports = module().exports.into();
    js::call(&js::get_v(&exports, &name.into())?, &exports, arguments)
}
