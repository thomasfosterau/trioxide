//! Encrypted keys for `node:tls`.

use trioxide_ecma::{self as js, Call, Completion, Object, Value};

use crate::{
    asymmetric::{
        Form, export,
        site::encodings::{prepare, to_pem},
    },
    crypto::common::plain_error,
};

/// A key in PEM without its encryption.
pub(super) fn decrypt(key: &str, passphrase: &Value) -> Completion<String> {
    let names = js::literal![js::key!("key"), js::key!("passphrase")];
    let options = js::object_literal(names, [key.into(), passphrase.clone()]);
    let key = export(Form::Any, &prepare(&options.into(), true, true)?);
    let key = key.ok_or_else(|| plain_error("Failed to export the key"))?;
    Ok(to_pem("PRIVATE KEY", &key, ""))
}

/// `internal/tls/passphrase`, which programs have that use the option.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(Object::new().into())
}
