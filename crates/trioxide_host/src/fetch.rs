//! The classes of `fetch` (<https://fetch.spec.whatwg.org>), with undici's errors: `FormData`,
//! `Headers`, `Request` and `Response`.

pub(crate) mod body;
#[cfg(feature = "workers")]
mod bridge;
mod form_data;
pub(crate) mod headers;
pub(crate) mod mime;
pub(crate) mod request;
pub(crate) mod response;

#[cfg(feature = "workers")]
pub use bridge::exports as bridge_exports;
use trioxide_ecma::{self as js, Attributes, Call, Completion, JsString, Object};

/// "UTF-8 decode".
pub(crate) fn decoded(bytes: &[u8]) -> JsString {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    crate::buffer::decode(bytes, crate::buffer::Encoding::Utf8)
}

/// `internal/fetch`: makes the classes global.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let classes = [
            ("FormData", form_data::class()),
            ("Headers", headers::class()),
            ("Request", request::class()),
            ("Response", response::class()),
        ];
        for (name, class) in classes {
            js::define_library_global(name, &class.into(), Attributes::HIDDEN);
        }
        Object::new()
    });
    Ok(exports.into())
}
