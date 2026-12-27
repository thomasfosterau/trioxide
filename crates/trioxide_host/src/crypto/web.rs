//! The globals of [Web Crypto](https://w3c.github.io/webcrypto). What `crypto.subtle` does is in
//! `crate::web_crypto`, for the programs that name it.

use std::cell::OnceCell;

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Value};

use super::{
    random::{get_random_values, random_uuid},
    web_key,
};
use crate::common::{get, illegal_constructor, invalid_this, name_interface, needs_new, object};

thread_local! {
    /// The object `crypto`, and what `subtle` returns.
    static CRYPTO: OnceCell<(Object, Value)> = const { OnceCell::new() };
}

fn check(call: &Call<'_>) -> Completion<()> {
    let is_crypto = CRYPTO.with(|own| {
        let own = own.get();
        own.is_some_and(|(crypto, _)| call.this.as_object() == Some(crypto))
    });
    if is_crypto {
        Ok(())
    } else {
        Err(invalid_this("Crypto"))
    }
}

/// `crypto`, its class and the global classes, which are globals from then on.
pub(crate) fn exports_object() -> Completion<Object> {
    Ok(crate::exports!(make()?))
}

fn make() -> Completion<Object> {
    let (class, prototype) = js::native_class("Crypto", 0, None, |call| {
        needs_new(call, "Crypto")?;
        Err(illegal_constructor())
    })?;
    prototype.define_accessor(
        "subtle",
        |call| {
            check(call)?;
            let subtle = CRYPTO.with(|own| own.get().map(|(_, subtle)| subtle.clone()));
            Ok(subtle.unwrap_or_default())
        },
        None,
        Attributes::ALL,
    );
    prototype.define_functions(&[
        ("getRandomValues", 1, |call| {
            check(call)?;
            if call.arguments.is_empty() {
                let message = "Failed to execute 'getRandomValues' on 'Crypto': 1 argument \
                               required, but only 0 present.";
                return Err(js::coded_error(
                    ErrorKind::Type,
                    "ERR_MISSING_ARGS",
                    message,
                ));
            }
            get_random_values(call)
        }),
        ("randomUUID", 0, |call| {
            check(call)?;
            random_uuid(call)
        }),
    ]);
    name_interface(&prototype, "Crypto");

    let provided = crate::optional::part(&"subtle".into());
    let (subtle_class, subtle) = if provided.is_undefined() {
        let class = js::native_class("SubtleCrypto", 0, None, |_| Err(illegal_constructor()))?;
        (class.0.into(), Value::Undefined)
    } else {
        (get(&provided, "SubtleCrypto")?, get(&provided, "subtle")?)
    };
    let crypto = Object::create(Some(prototype));
    let _ = CRYPTO.with(|own| own.set((crypto.clone(), subtle)));
    for (name, value) in [
        ("Crypto", (&class).into()),
        ("CryptoKey", web_key::class()?.0.into()),
        ("SubtleCrypto", subtle_class),
    ] {
        js::define_library_global(name, &value, Attributes::HIDDEN);
    }
    let value = Value::from(&crypto);
    js::define_library_global("crypto", &value, Attributes::ALL);
    Ok(object([("Crypto", class.into()), ("crypto", value)]))
}
