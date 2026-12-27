//! The functions of `node:url`.

use std::fmt::Write as _;

use trioxide_ecma::{self as js, Attributes, Call, Completion, JsString, Object, Value};
use url::{Url, quirks};

use super::{legacy, legacy_class, params, site};
use crate::{
    buffer, errors,
    file_url::{check_file_url, path_of},
    punycode,
};

/// The name of a host as in a URL, or empty.
pub(crate) fn domain_to_ascii(domain: &JsString) -> JsString {
    match Url::parse(&format!("ws://{domain}")) {
        Ok(url) => quirks::hostname(&url).into(),
        Err(_) => JsString::empty(),
    }
}

fn domain_to_unicode(domain: &JsString) -> Completion<JsString> {
    punycode::domain_to_unicode(&domain_to_ascii(domain))
}

fn domain_argument(call: &Call<'_>, name: &str) -> Completion<JsString> {
    super::check_count(call, &[name])?;
    js::to_string(call.borrowed(0))
}

/// The class `URL`.
pub(crate) fn url_class() -> Completion {
    crate::common::get(&exports_object()?.into(), "URL")
}

/// The class `URLSearchParams`.
#[cfg(feature = "workers")]
pub(crate) fn params_class() -> Completion {
    crate::common::get(&exports_object()?.into(), "URLSearchParams")
}

/// `format(urlObject, options)`.
fn format(call: &Call<'_>) -> Completion {
    let value = call.borrowed(0);
    match value {
        Value::String(_) => {
            let parsed = legacy::parse_one(value)?;
            js::Method::member(&parsed, js::site!("format"))?.call(&[], "format")
        }
        Value::Object(object) if !object.is_callable() => {
            if js::instanceof_operator(value, &url_class()?)? {
                return format_url(value, call.borrowed(1));
            }
            legacy::format_parts(value)
        }
        _ => Err(errors::invalid_type(
            "urlObject",
            "one of type object or string",
            value,
        )),
    }
}

fn format_url(url: &Value, options: &Value) -> Completion {
    if js::to_boolean(options) {
        errors::check_object(options, "options")?;
    }
    let option = |name: &str, default| {
        if !js::to_boolean(options) {
            return Ok(default);
        }
        let own = js::get_v(options, &name.into())?;
        Ok(if own.is_nullish() {
            default
        } else {
            js::to_boolean(&own)
        })
    };
    let get = |name: &str| Ok(js::to_string(&js::get_v(url, &name.into())?)?.to_string());
    let (username, password) = (get("username")?, get("password")?);
    let mut host = get("hostname")?;
    if option("unicode", false)? && host.contains("xn--") {
        host = domain_to_unicode(&host.into())?.to_string();
    }
    let port = get("port")?;
    if !port.is_empty() {
        host = format!("{host}:{port}");
    }
    let mut text = get("protocol")?;
    let start = format!("{text}//");
    // Those without a host have no `//`.
    if !host.is_empty() || get("href")?.starts_with(&start) {
        text = start;
        if option("auth", true)? && !(username.is_empty() && password.is_empty()) {
            text.push_str(&username);
            if !password.is_empty() {
                text.push(':');
                text.push_str(&password);
            }
            text.push('@');
        }
        text.push_str(&host);
    }
    text.push_str(&get("pathname")?);
    if option("search", true)? {
        text.push_str(&get("search")?);
    }
    if option("fragment", true)? {
        text.push_str(&get("hash")?);
    }
    Ok(text.into())
}

/// The argument of the functions that take a URL or its text.
fn url_argument(value: &Value) -> Completion {
    if let Value::String(_) = value {
        return js::evaluate_new(&url_class()?, std::slice::from_ref(value), "URL");
    }
    if crate::file_url::is_url(value)? {
        return Ok(value.clone());
    }
    Err(errors::invalid_type(
        "path",
        "of type string or an instance of URL",
        value,
    ))
}

/// `fileURLToPathBuffer(url)`, as paths needn't be text.
fn file_url_to_path_buffer(call: &Call<'_>) -> Completion {
    let url = url_argument(call.borrowed(0))?;
    if cfg!(windows) {
        let path = js::to_string(&path_of(&url)?)?;
        return Ok(buffer::create(path.to_string().into_bytes()));
    }
    check_file_url(&url)?;
    let pathname = js::to_string(&js::get_v_at(&url, js::site!("pathname"))?)?.to_string();
    let mut rest = pathname.as_bytes();
    let mut path = Vec::with_capacity(rest.len());
    while let Some((&byte, after)) = rest.split_first() {
        let digit = |index: usize| char::from(*after.get(index)?).to_digit(16);
        if byte == b'%'
            && let (Some(high), Some(low)) = (digit(0), digit(1))
        {
            path.push((high << 4 | low).to_le_bytes()[0]);
            rest = &after[2..];
        } else {
            path.push(byte);
            rest = after;
        }
    }
    Ok(buffer::create(path))
}

/// `pathToFileURL(path)`.
fn path_to_file_url(call: &Call<'_>) -> Completion {
    let path = errors::check_string(call.borrowed(0), "path")?.to_string();
    file_url_of(path)
}

/// The URL of a file, or of one in the current directory.
pub(crate) fn file_url_of(path: String) -> Completion {
    let absolute = if path.starts_with('/') {
        path
    } else {
        let process = js::host_global_at(js::site!("process"))?;
        let directory = js::Method::member(&process, js::site!("cwd"))?.call(&[], "process.cwd")?;
        format!("{}/{path}", js::to_string(&directory)?)
    };
    let mut pathname = String::with_capacity(absolute.len() + 8);
    for character in absolute.chars() {
        if matches!(character, '%' | '\\' | '\n' | '\r' | '\t' | '?' | '#') {
            let _ = write!(pathname, "%{:02X}", u32::from(character));
        } else {
            pathname.push(character);
        }
    }
    let url = js::evaluate_new(&url_class()?, &["file:///".into()], "URL")?;
    js::put_value(&url, &js::key!("pathname"), pathname.into())?;
    Ok(url)
}

/// `urlToHttpOptions(url)`: the options that `http.request` takes for a URL.
fn url_to_http_options(call: &Call<'_>) -> Completion {
    let url = call.borrowed(0);
    let get = |name: &str| js::get_v(url, &name.into());
    let options = Object::create(None);
    js::copy_data_properties(&options, url, &[])?;
    let set = |name: &str, value: Value| options.define_value(name, value, Attributes::ALL);
    let mut hostname = get("hostname")?;
    if let Value::String(name) = &hostname
        && name.code_unit_at(0) == Some(b'['.into())
    {
        hostname = name
            .substring(1, name.len().saturating_sub(1).max(1))
            .into();
    }
    let (pathname, search) = (get("pathname")?, get("search")?);
    let shown = |value: &Value| {
        if js::to_boolean(value) {
            js::to_string(value)
        } else {
            Ok(JsString::empty())
        }
    };
    let path = format!("{}{}", shown(&pathname)?, shown(&search)?);
    set("protocol", get("protocol")?);
    set("hostname", hostname);
    set("hash", get("hash")?);
    set("search", search);
    set("pathname", pathname);
    set("path", path.into());
    set("href", get("href")?);
    let port = get("port")?;
    if !matches!(&port, Value::String(port) if port.is_empty()) {
        set("port", js::to_number(&port)?.into());
    }
    let (username, password) = (get("username")?, get("password")?);
    if js::to_boolean(&username) || js::to_boolean(&password) {
        let decoded = |value: &Value| js::decode_uri_component(&js::to_string(value)?);
        let auth = format!("{}:{}", decoded(&username)?, decoded(&password)?);
        set("auth", auth.into());
    }
    Ok(options.into())
}

/// The exports of `node:url`.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(exports_object()?.into())
}

fn exports_object() -> Completion<Object> {
    let exports = crate::exports!({
        let own = Object::new();
        own.define_value("URL", site::make_class()?, Attributes::ALL);
        own.define_value("URLSearchParams", params::make_class()?, Attributes::ALL);
        own.define_value("Url", legacy_class().0, Attributes::ALL);
        own.define_functions(&[
            ("parse", 3, legacy::parse),
            ("resolve", 2, legacy::resolve),
            ("resolveObject", 2, legacy::resolve_objects),
            ("format", 2, format),
            ("domainToASCII", 1, |call| {
                Ok(domain_to_ascii(&domain_argument(call, "domain")?).into())
            }),
            ("domainToUnicode", 1, |call| {
                Ok(domain_to_unicode(&domain_argument(call, "domain")?)?.into())
            }),
            ("pathToFileURL", 2, path_to_file_url),
            ("fileURLToPath", 2, |call| {
                path_of(&url_argument(call.borrowed(0))?)
            }),
            ("fileURLToPathBuffer", 2, file_url_to_path_buffer),
            ("urlToHttpOptions", 1, url_to_http_options),
        ]);
        own
    });
    Ok(exports)
}
