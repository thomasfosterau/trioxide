//! `native:url`: the WHATWG URL Standard, by the `url` crate.

mod functions;
mod legacy;
mod ordinary;
mod params;
mod site;

use std::cell::OnceCell;

pub(crate) use functions::domain_to_ascii;
pub use functions::exports;
#[cfg(feature = "package_json")]
pub(crate) use functions::file_url_of;
#[cfg(feature = "workers")]
pub(crate) use functions::params_class;
#[cfg(any(feature = "module", feature = "package_json", feature = "workers"))]
pub(crate) use functions::url_class;
use ordinary::Places;
#[cfg(feature = "fetch")]
pub(crate) use params::{form_pairs, form_text};
pub(crate) use site::invalid;
use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, Throw, Value,
};
use url::{Url, quirks};

/// `Url`, the class of the older API, and its prototype.
fn legacy_class() -> (Object, Object) {
    thread_local!(static CLASS: OnceCell<(Object, Object)> = const { OnceCell::new() });
    CLASS.with(|class| {
        let made = || legacy::make_class().expect("a class that extends nothing");
        class.get_or_init(made).clone()
    })
}

/// `ERR_MISSING_ARGS`, unless a call has an argument for each of the names.
#[inline]
fn check_count(call: &Call<'_>, names: &[&str]) -> Completion<()> {
    if call.arguments.len() < names.len() {
        return Err(missing(names));
    }
    Ok(())
}

#[cold]
fn missing(names: &[&str]) -> Throw {
    let list: Vec<_> = names.iter().map(|name| format!("\"{name}\"")).collect();
    let noun = if names.len() == 1 {
        "argument"
    } else {
        "arguments"
    };
    let message = format!("The {} {noun} must be specified", list.join(" and "));
    js::coded_error(ErrorKind::Type, "ERR_MISSING_ARGS", &message)
}

/// The origin of a URL, which throws as `new URL` if it isn't one.
#[cfg(feature = "http2")]
pub(crate) fn origin_of(input: &JsString) -> Completion<JsString> {
    let address = Address::parse(input, None);
    let address = address.ok_or_else(|| invalid(Some(input), None))?;
    Ok(address.part(1))
}

/// Whether what a class shows of itself is left out, as the object is too deep in another.
fn is_too_deep(call: &Call<'_>) -> bool {
    matches!(call.borrowed(0), Value::Number(depth) if depth.get() < 0.0)
}

/// Makes a class of this module global. Its objects can't be cloned.
fn define_class(name: &str, constructor: &Object, prototype: &Object) {
    prototype.to_string_tag(name);
    js::define_library_global(name, &constructor.into(), Attributes::HIDDEN);
    js::set_clone_steps(prototype, Value::Null);
}

/// A URL, or a type error with a message whose cause says that it isn't one.
#[cfg(feature = "fetch")]
pub(crate) fn address_of(
    input: &JsString,
    message: impl FnOnce() -> String,
) -> Completion<Address> {
    Address::parse(input, None).ok_or_else(|| {
        let error = js::type_error(&message()).into_value();
        if let Value::Object(error) = &error {
            let cause = invalid(Some(input), None).into_value();
            error.define_value("cause", cause, Attributes::HIDDEN);
        }
        Throw::new(error)
    })
}

/// The parts of a URL, by number.
#[cfg(feature = "fetch")]
#[derive(Clone, Copy)]
pub(crate) enum Part {
    Href = 0,
    Origin = 1,
    Protocol = 2,
    Username = 3,
    Password = 4,
    Host = 5,
    Hostname = 6,
    Port = 7,
    Pathname = 8,
    Search = 9,
    Hash = 10,
}

/// A URL, whose parts are numbered in this order: href, origin, protocol,
/// username, password, host, hostname, port, pathname, search, hash.
pub(crate) enum Address {
    /// One whose parts are parts of its text.
    Ordinary {
        href: JsString,
        places: Places,
    },
    Other(Box<Other>),
}

/// A URL that the `url` crate took apart.
pub(crate) struct Other {
    url: Url,
    /// The parts that something read since the last change.
    parts: [OnceCell<JsString>; PARTS],
}

impl From<Url> for Address {
    fn from(url: Url) -> Self {
        let parts = [const { OnceCell::new() }; PARTS];
        Self::Other(Box::new(Other { url, parts }))
    }
}

/// How many parts there are.
const PARTS: usize = 11;
/// The number of the query.
const SEARCH: usize = 9;

impl Address {
    fn ordinary(href: JsString) -> Option<Self> {
        let places = Places::of(href.as_ascii()?)?;
        Some(Self::Ordinary { href, places })
    }

    /// A path on the site of an ordinary URL.
    fn ordinary_on(base: &JsString, path: &JsString) -> Option<Self> {
        let (base, path) = (base.as_ascii()?, path.as_ascii()?);
        if !path.starts_with('/') || path.starts_with("//") {
            return None;
        }
        let origin = &base[..Places::of(base)?.origin_end()];
        Self::ordinary([origin, path].concat().into())
    }

    /// `None` if this isn't a URL.
    pub(crate) fn parse(input: &JsString, base: Option<&JsString>) -> Option<Self> {
        let ordinary = match base {
            None => Self::ordinary(input.clone()),
            Some(base) => Self::ordinary_on(base, input),
        };
        if ordinary.is_some() {
            return ordinary;
        }
        let input = input.to_string();
        let url = match base {
            None => Url::parse(&input),
            Some(base) => Url::parse(&base.to_string()).and_then(|base| base.join(&input)),
        };
        url.ok().map(Self::from)
    }

    #[cfg(feature = "fetch")]
    pub(crate) fn get(&self, part: Part) -> JsString {
        self.part(part as usize)
    }

    fn part(&self, part: usize) -> JsString {
        let url = match self {
            Self::Ordinary { href, places } => {
                let Some(part) = part.checked_sub(1) else {
                    return href.clone();
                };
                let place = &places.parts()[part];
                return href.substring(place.start, place.end);
            }
            Self::Other(url) => url,
        };
        let known = url
            .parts
            .get(part)
            .map(|known| known.get_or_init(|| url.part(part)));
        known.cloned().unwrap_or_else(JsString::empty)
    }

    /// Sets a part. A value it can't have is ignored.
    pub(crate) fn set(&mut self, part: usize, value: &str) {
        if let Self::Ordinary { href, .. } = self {
            let Ok(url) = Url::parse(&href.to_string()) else {
                return;
            };
            *self = url.into();
        }
        let Self::Other(other) = self else { return };
        other.parts = [const { OnceCell::new() }; PARTS];
        let url = &mut other.url;
        let _ = match part {
            2 => quirks::set_protocol(url, value),
            3 => quirks::set_username(url, value),
            4 => quirks::set_password(url, value),
            5 => quirks::set_host(url, value),
            6 => quirks::set_hostname(url, value),
            7 => quirks::set_port(url, value),
            8 => {
                quirks::set_pathname(url, value);
                Ok(())
            }
            SEARCH => {
                quirks::set_search(url, value);
                Ok(())
            }
            10 => {
                quirks::set_hash(url, value);
                Ok(())
            }
            _ => Err(()),
        };
    }
}

impl Other {
    fn part(&self, part: usize) -> JsString {
        let url = &self.url;
        match part {
            0 => quirks::href(url).into(),
            1 => quirks::origin(url).into(),
            2 => quirks::protocol(url).into(),
            3 => quirks::username(url).into(),
            4 => quirks::password(url).into(),
            5 => quirks::host(url).into(),
            6 => quirks::hostname(url).into(),
            7 => quirks::port(url).into(),
            8 => quirks::pathname(url).into(),
            SEARCH => quirks::search(url).into(),
            _ => quirks::hash(url).into(),
        }
    }
}

/// The `base` that a call has after a URL, if any.
fn base(call: &Call<'_>) -> Completion<Option<JsString>> {
    Ok(match call.borrowed(1) {
        Value::Undefined => None,
        base => Some(js::to_string(base)?),
    })
}

/// `parse(input, base?)`: a list of the parts, or `undefined` if it isn't a URL.
pub fn parse(call: &Call<'_>) -> Completion {
    let input = crate::text(call, 0)?;
    let base = base(call)?;
    let address = Address::parse(&input, base.as_ref());
    Ok(address.map_or(Value::Undefined, |address| {
        let parts = (0..PARTS).map(|part| Value::String(address.part(part)));
        js::create_array_from_list(parts).into()
    }))
}
