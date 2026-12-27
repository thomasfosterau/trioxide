//! `node:sea`, about what Node itself makes of a program and its files. This isn't one of those.

use trioxide_ecma::{self as js, Call, Completion, ErrorKind, Object};

use crate::errors::check_string;

#[cold]
fn fail(_: &Call<'_>) -> Completion {
    Err(js::coded_error(
        ErrorKind::Error,
        "ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION",
        "Operation cannot be invoked when not in a single-executable application",
    ))
}

fn raw_asset(call: &Call<'_>) -> Completion {
    check_string(call.borrowed(0), "key")?;
    fail(call)
}

fn asset(call: &Call<'_>) -> Completion {
    let encoding = call.borrowed(1);
    if !encoding.is_undefined() {
        check_string(encoding, "encoding")?;
    }
    raw_asset(call)
}

/// `node:sea`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let own = Object::new();
        own.define_functions(&[
            ("isSea", 0, |_| Ok(false.into())),
            ("getAsset", 2, asset),
            ("getRawAsset", 1, raw_asset),
            ("getAssetAsBlob", 1, raw_asset),
            ("getAssetKeys", 0, fail),
        ]);
        own
    });
    Ok(exports.into())
}
