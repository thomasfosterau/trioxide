//! The headers of HTTP/2: what programs may send, and the objects of what arrives.

use trioxide_ecma::{self as js, Attributes, Completion, JsString, Object, Symbol, Value};

use super::{
    errors::{connection_header, pseudo_header, single_value},
    protocol::hpack::Header,
};
use crate::{
    access::get,
    buffer,
    http1::{entries, head::check_name, lower},
};

thread_local! {
    /// The key of the names whose values aren't to be remembered by what compresses headers.
    pub(crate) static SENSITIVE: Symbol = Symbol::new(Some("sensitiveHeaders".into()));
}

/// The names in an object of headers whose values are sensitive, or `undefined`.
pub(crate) fn sensitive_of(headers: &Value) -> Completion {
    js::get_v_at(headers, js::site!(symbol SENSITIVE.with(Clone::clone)))
}

fn is_pseudo(name: &str) -> bool {
    matches!(
        name,
        ":status" | ":method" | ":authority" | ":scheme" | ":path" | ":protocol"
    )
}

/// Whether there can be only one header with this name.
fn is_single(name: &str) -> bool {
    is_pseudo(name)
        || matches!(
            name,
            "access-control-allow-credentials"
                | "access-control-max-age"
                | "access-control-request-method"
                | "age"
                | "authorization"
                | "content-encoding"
                | "content-language"
                | "content-length"
                | "content-location"
                | "content-md5"
                | "content-range"
                | "content-type"
                | "date"
                | "dnt"
                | "etag"
                | "expires"
                | "from"
                | "host"
                | "if-match"
                | "if-modified-since"
                | "if-none-match"
                | "if-range"
                | "if-unmodified-since"
                | "last-modified"
                | "location"
                | "max-forwards"
                | "proxy-authorization"
                | "range"
                | "referer"
                | "retry-after"
                | "tk"
                | "upgrade-insecure-requests"
                | "user-agent"
                | "x-content-type-options"
        )
}

/// Whether a header is about the connection, which HTTP/2 has other means for.
fn is_of_connection(name: &str) -> bool {
    matches!(
        name,
        "connection"
            | "upgrade"
            | "http2-settings"
            | "keep-alive"
            | "proxy-connection"
            | "transfer-encoding"
    )
}

/// What headers are for, which says what pseudo-headers they can have.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Purpose {
    Request,
    Response,
    Trailers,
}

impl Purpose {
    pub(super) fn check(self, name: &str) -> Completion<()> {
        let is_right = match self {
            Self::Request => is_pseudo(name),
            Self::Response => name == ":status",
            Self::Trailers => false,
        };
        if is_right {
            return Ok(());
        }
        Err(pseudo_header(name))
    }
}

/// Without `:authority` a request can say the same with `host`.
pub(crate) fn authority_of(headers: &Value) -> Completion {
    let own = get!(headers, ":authority");
    Ok(if own.is_nullish() {
        get!(headers, "host")
    } else {
        own
    })
}

/// Checks headers and gathers them, the pseudo-headers first.
struct Writer {
    purpose: Purpose,
    sensitive: Vec<JsString>,
    seen: Vec<JsString>,
    first: Vec<Header>,
    rest: Vec<Header>,
}

impl Writer {
    fn add(&mut self, key: &JsString, given: &Value) -> Completion<()> {
        if given.is_undefined() || key.is_empty() {
            return Ok(());
        }
        let name = lower(key);
        let list;
        let values = if js::is_array(given)? {
            list = js::create_list_from_array_like(given)?;
            &list[..]
        } else {
            std::slice::from_ref(given)
        };
        if values.is_empty() {
            return Ok(());
        }
        let known = name.as_ascii().unwrap_or_default();
        if is_single(known) {
            if values.len() > 1 || self.seen.contains(&name) {
                return Err(single_value(known));
            }
            self.seen.push(name.clone());
        }
        let is_first = known.starts_with(':');
        if is_first {
            self.purpose.check(known)?;
        } else {
            check_name(&name.clone().into(), "Header name")?;
            let is_more = known == "te"
                && (values.len() > 1 || js::to_string(&values[0])?.as_ascii() != Some("trailers"));
            if is_more || is_of_connection(known) {
                return Err(connection_header(known));
            }
        }
        for value in values {
            let mut bytes = Vec::new();
            let text = js::to_string(value)?.into();
            buffer::append(&mut bytes, &text, &js::string!("latin1"));
            // As for Node, a value ends where text in C does.
            if let Some(end) = bytes.iter().position(|&byte| byte == 0) {
                bytes.truncate(end);
            }
            let header = Header {
                name: known.as_bytes().into(),
                value: bytes.as_slice().into(),
                is_sensitive: self.sensitive.contains(&name),
            };
            if is_first {
                self.first.push(header);
            } else {
                self.rest.push(header);
            }
        }
        Ok(())
    }
}

/// Checks headers, from an object or from a list of names and values in turn, and returns them as
/// they are sent.
pub(crate) fn write_headers(source: &Value, purpose: Purpose) -> Completion<Vec<Header>> {
    let names = sensitive_of(source)?;
    let sensitive = if names.is_nullish() {
        Vec::new()
    } else {
        let names = js::create_list_from_array_like(&names)?;
        let names = names.iter().map(|name| Ok(lower(&js::to_string(name)?)));
        names.collect::<Completion<_>>()?
    };
    let mut writer = Writer {
        purpose,
        sensitive,
        seen: Vec::new(),
        first: Vec::new(),
        rest: Vec::new(),
    };
    if js::is_array(source)? {
        for pair in js::create_list_from_array_like(source)?.chunks(2) {
            let value = pair.get(1).unwrap_or(&Value::Undefined);
            writer.add(&js::to_string(&pair[0])?, value)?;
        }
    } else {
        for (name, value) in entries(source)? {
            writer.add(&name, &value)?;
        }
    }
    let mut headers = writer.first;
    headers.append(&mut writer.rest);
    Ok(headers)
}

/// The names and values of headers that arrived, in turn.
pub(super) fn list_of(headers: &[Header]) -> Value {
    let list = headers.iter().flat_map(|header| {
        [
            Value::from(buffer::latin1(&header.name)),
            buffer::latin1(&header.value).into(),
        ]
    });
    js::create_array_from_list(list).into()
}

/// The object of headers that arrived.
pub(super) fn object_of(headers: &[Header]) -> Completion {
    enum Joined {
        Status(i32),
        Text(JsString),
        Cookies(Vec<Value>),
    }
    let mut all: Vec<(&[u8], Joined)> = Vec::with_capacity(headers.len());
    for header in headers {
        let name = &*header.name;
        let value = buffer::latin1(&header.value);
        match all.iter_mut().find(|(own, _)| *own == name) {
            Some((_, Joined::Cookies(cookies))) => cookies.push(value.into()),
            Some((_, Joined::Text(text))) => {
                let is_single = std::str::from_utf8(name).is_ok_and(is_single);
                if !is_single {
                    let separator = if name == b"cookie" { "; " } else { ", " };
                    *text = text.concat(&separator.into()).concat(&value);
                }
            }
            Some((_, Joined::Status(_))) => {}
            None => {
                let value = match name {
                    b":status" => Joined::Status(js::to_int32(&value.into())?),
                    b"set-cookie" => Joined::Cookies(vec![value.into()]),
                    _ => Joined::Text(value),
                };
                all.push((name, value));
            }
        }
    }
    let object = Object::create(None);
    for (name, value) in all {
        let value: Value = match value {
            Joined::Status(status) => status.into(),
            Joined::Text(text) => text.into(),
            Joined::Cookies(cookies) => js::create_array_from_list(cookies).into(),
        };
        object.define_value(&buffer::latin1(name), value, Attributes::ALL);
    }
    let sensitive = headers.iter().filter(|header| header.is_sensitive);
    let sensitive = sensitive.map(|header| buffer::latin1(&header.name).into());
    let sensitive = js::create_array_from_list(sensitive);
    object.define_value(SENSITIVE.with(Clone::clone), sensitive, Attributes::ALL);
    Ok(object.into())
}
