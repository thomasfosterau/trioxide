//! The colours of `util.inspect` and `util.styleText`.

use trioxide_ecma::{self as js, Attributes, Call, Completion, JsString, Object, Value};

use super::colors::has_colors;
use crate::{
    common::{get, is_function, process},
    errors,
};

const FOREGROUND: u32 = 39;
const BACKGROUND: u32 = 49;

/// Each style, the code that starts it and the one that ends it.
const STYLES: [(&str, u32, u32); 44] = [
    ("reset", 0, 0),
    ("bold", 1, 22),
    ("dim", 2, 22),
    ("italic", 3, 23),
    ("underline", 4, 24),
    ("blink", 5, 25),
    ("inverse", 7, 27),
    ("hidden", 8, 28),
    ("strikethrough", 9, 29),
    ("doubleunderline", 21, 24),
    ("black", 30, FOREGROUND),
    ("red", 31, FOREGROUND),
    ("green", 32, FOREGROUND),
    ("yellow", 33, FOREGROUND),
    ("blue", 34, FOREGROUND),
    ("magenta", 35, FOREGROUND),
    ("cyan", 36, FOREGROUND),
    ("white", 37, FOREGROUND),
    ("bgBlack", 40, BACKGROUND),
    ("bgRed", 41, BACKGROUND),
    ("bgGreen", 42, BACKGROUND),
    ("bgYellow", 43, BACKGROUND),
    ("bgBlue", 44, BACKGROUND),
    ("bgMagenta", 45, BACKGROUND),
    ("bgCyan", 46, BACKGROUND),
    ("bgWhite", 47, BACKGROUND),
    ("framed", 51, 54),
    ("overlined", 53, 55),
    ("gray", 90, FOREGROUND),
    ("redBright", 91, FOREGROUND),
    ("greenBright", 92, FOREGROUND),
    ("yellowBright", 93, FOREGROUND),
    ("blueBright", 94, FOREGROUND),
    ("magentaBright", 95, FOREGROUND),
    ("cyanBright", 96, FOREGROUND),
    ("whiteBright", 97, FOREGROUND),
    ("bgGray", 100, BACKGROUND),
    ("bgRedBright", 101, BACKGROUND),
    ("bgGreenBright", 102, BACKGROUND),
    ("bgYellowBright", 103, BACKGROUND),
    ("bgBlueBright", 104, BACKGROUND),
    ("bgMagentaBright", 105, BACKGROUND),
    ("bgCyanBright", 106, BACKGROUND),
    ("bgWhiteBright", 107, BACKGROUND),
];

const ALIASES: [(&str, &str); 12] = [
    ("grey", "gray"),
    ("blackBright", "gray"),
    ("bgGrey", "bgGray"),
    ("bgBlackBright", "bgGray"),
    ("faint", "dim"),
    ("crossedout", "strikethrough"),
    ("strikeThrough", "strikethrough"),
    ("crossedOut", "strikethrough"),
    ("conceal", "hidden"),
    ("swapColors", "inverse"),
    ("swapcolors", "inverse"),
    ("doubleUnderline", "doubleunderline"),
];

/// The style of each kind of value.
const KINDS: [(&str, &str); 11] = [
    ("special", "cyan"),
    ("number", "yellow"),
    ("bigint", "yellow"),
    ("boolean", "yellow"),
    ("undefined", "grey"),
    ("null", "bold"),
    ("string", "green"),
    ("symbol", "green"),
    ("date", "magenta"),
    ("regexp", "red"),
    ("module", "underline"),
];

/// `inspect.colors`.
pub(super) fn colors() -> Completion<Object> {
    let own = Object::create(None);
    for (name, start, end) in STYLES {
        let pair = js::create_array_from_list([start.into(), end.into()]);
        own.define_value(name, pair, Attributes::ALL);
    }
    for (alias, name) in ALIASES {
        let name = Value::from(name);
        let getter = crate::common::closure("get", [&name], |call| {
            let [name] = call.values();
            js::get_element(call.this, name)
        });
        let setter = crate::common::closure("set", [&name], |call| {
            let [name] = call.values();
            js::put_element(call.this, name, call.argument(0))?;
            Ok(Value::Undefined)
        });
        let property = js::PropertyDescriptor {
            get: Some(getter),
            set: Some(setter),
            configurable: Some(true),
            ..js::PropertyDescriptor::default()
        };
        js::define_property_or_throw(&own, &alias.into(), property)?;
    }
    Ok(own)
}

/// `inspect.styles`.
pub(super) fn styles() -> Object {
    let own = Object::create(None);
    for (kind, style) in KINDS {
        own.define_value(kind, style, Attributes::ALL);
    }
    own
}

fn is_stream(value: &Value) -> Completion<bool> {
    if value.is_nullish() {
        return Ok(false);
    }
    for name in ["pipe", "write", "getReader", "getWriter"] {
        if is_function(&get(value, name)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn code(number: &Value) -> Completion<String> {
    Ok(format!("\x1b[{}m", js::to_string(number)?))
}

/// Starts a style again after each place where one inside of the text ends.
fn with_restarts(text: &JsString, pair: &(Value, Value)) -> Completion<JsString> {
    let (start, end) = (code(&pair.0)?, JsString::from(code(&pair.1)?));
    // Bold and dim end with the same code, and can be together.
    let is_shared = matches!(&pair.0, Value::Number(it) if matches!(it.get(), 1.0 | 2.0));
    let mut out = js::StringBuilder::default();
    let mut at = 0;
    while let Some(found) = text.index_of(&end, at) {
        out.push(&text.substring(at, found));
        at = found + end.len();
        let is_last = at >= text.len();
        if is_last || is_shared {
            out.push(&end);
        }
        if !is_last {
            out.push_str(&start);
        }
    }
    out.push(&text.substring(at, text.len()));
    Ok(out.finish())
}

/// `styleText(format, text, { validateStream, stream })`.
pub(super) fn style_text(call: &Call<'_>) -> Completion {
    let (format, text) = (call.borrowed(0), call.borrowed(1));
    let option = |name: &str| match call.borrowed(2) {
        Value::Undefined => Ok(Value::Undefined),
        options => get(options, name),
    };
    let validates = option("validateStream")?;
    let mut stream = option("stream")?;
    if stream.is_undefined() {
        stream = js::get_v_at(&process()?, js::site!("stdout"))?;
    }
    let text = errors::check_string(text, "text")?;
    let validates = match &validates {
        Value::Undefined => true,
        Value::Boolean(value) => value.get(),
        _ => {
            let name = "options.validateStream";
            return Err(errors::invalid_type(name, "of type boolean", &validates));
        }
    };
    if validates && !is_stream(&stream)? {
        let expected = "an instance of ReadableStream, WritableStream, or Stream";
        return Err(errors::invalid_type("stream", expected, &stream));
    }
    let is_plain = validates && !has_colors(&stream)?;
    let colors = js::get_v_at(&super::inspect_function().into(), js::site!("colors"))?;
    let names = if js::is_array(format)? {
        js::create_list_from_array_like(format)?
    } else {
        vec![format.clone()]
    };
    let mut pairs = Vec::new();
    for name in &names {
        if matches!(name, Value::String(name) if *name == *"none") {
            continue;
        }
        let pair = js::get_v(&colors, &js::to_property_key(name)?)?;
        if pair.is_nullish() {
            let known = js::object_names(&colors)?;
            let known: Vec<_> = known.iter().map(|name| format!("'{name}'")).collect();
            let reason = format!("must be one of: {}", known.join(", "));
            return Err(errors::invalid_value("format", name, &reason));
        }
        pairs.push((js::get_element_at(&pair, 0)?, js::get_element_at(&pair, 1)?));
    }
    if is_plain {
        return Ok(text.clone().into());
    }
    let mut result = text.clone();
    let (mut opening, mut closing) = (String::new(), String::new());
    for pair in &pairs {
        result = with_restarts(&result, pair)?;
        opening.push_str(&code(&pair.0)?);
        closing.insert_str(0, &code(&pair.1)?);
    }
    Ok(JsString::from(opening)
        .concat(&result)
        .concat(&closing.into())
        .into())
}
