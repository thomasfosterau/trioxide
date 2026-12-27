//! Secrets that two keys share: `diffieHellman` and `ECDH`.

use std::cell::{OnceCell, RefCell};

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Throw, Value};

use super::{invalid_curve, invalid_key, new_private};
use crate::{
    asymmetric::{NewKey, Public, agree, curves::Curve, from_parts, generate, parts},
    buffer,
    common::get,
    crypto::{
        common::{crypto_error, encoded, openssl_error, to_bytes},
        keys::{Key, KeyKind, invalid_key_kind, key_of},
    },
    errors::{check_object, check_string, invalid_value},
};

fn diffie_hellman(call: &Call<'_>) -> Completion {
    let options = call.borrowed(0);
    check_object(options, "options")?;
    let private = get(options, "privateKey")?;
    let public = get(options, "publicKey")?;
    let key = |value, name| key_of(value).ok_or_else(|| invalid_value(name, value, "is invalid"));
    let own = key(&private, "options.privateKey")?;
    let other = key(&public, "options.publicKey")?;
    if own.kind != KeyKind::Private {
        return Err(invalid_key_kind(own.kind, "private"));
    }
    if other.kind == KeyKind::Secret {
        return Err(invalid_key_kind(other.kind, "private or public"));
    }
    let theirs = super::public_of(other)?;
    let names = [super::public_of(own)?.name(), theirs.name()];
    if names[0] != names[1] || !["dh", "ec", "x25519", "x448"].contains(&names[0]) {
        let names = names.join(" and ");
        let message = format!("Incompatible key types for Diffie-Hellman: {names}");
        return Err(crypto_error("INCOMPATIBLE_KEY", &message));
    }
    match secret(own, &theirs) {
        Ok(secret) => Ok(buffer::create(secret)),
        Err(reason) => {
            let number = if reason.starts_with("mismatching") {
                "1C8000CB"
            } else {
                "1C8000A4"
            };
            Err(openssl_error(number, "Provider routines", reason))
        }
    }
}

fn secret(own: &Key, other: &Public) -> Result<Vec<u8>, &'static str> {
    let own = own.private().ok_or("failed during derivation")?;
    agree(&own, other)
}

fn failed(message: &str) -> Throw {
    crypto_error("OPERATION_FAILED", message)
}

struct Ecdh {
    curve: Curve,
    private: RefCell<Option<Key>>,
    public: RefCell<Option<Key>>,
}

fn this(this: &Value) -> Completion<&Ecdh> {
    js::host_data(this).ok_or_else(|| {
        js::type_error("Cannot read properties of undefined (reading 'Symbol(kHandle)')")
    })
}

fn curve_of(value: &Value) -> Completion<Curve> {
    let name = check_string(value, "curve")?;
    Curve::named(&name.to_string()).ok_or_else(invalid_curve)
}

/// An uncompressed point in one of its forms.
fn formed(point: &[u8], format: &Value) -> Completion<Vec<u8>> {
    if !js::to_boolean(format) || matches!(format, Value::String(it) if *it == *"uncompressed") {
        return Ok(point.to_vec());
    }
    let parity = point.last().map_or(0, |last| last & 1);
    if matches!(format, Value::String(it) if *it == *"compressed") {
        let mut formed = vec![2 + parity];
        formed.extend_from_slice(&point[1..=point.len() / 2]);
        return Ok(formed);
    }
    if matches!(format, Value::String(it) if *it == *"hybrid") {
        let mut formed = vec![6 + parity];
        formed.extend_from_slice(&point[1..]);
        return Ok(formed);
    }
    let message = format!("Invalid ECDH format: {}", js::to_string(format)?);
    let code = "ERR_CRYPTO_ECDH_INVALID_FORMAT";
    Err(js::coded_error(ErrorKind::Type, code, &message))
}

/// A public key as programs want it.
fn shown(key: &Key, format: &Value, encoding: &Value) -> Completion {
    let parts = parts(key).unwrap_or_default();
    let point = parts.first().map_or(&[4][..], Vec::as_slice);
    encoded(formed(point, format)?, encoding)
}

fn show_public(own: &Ecdh, encoding: &Value, format: &Value) -> Completion {
    match &*own.public.borrow() {
        Some(key) => shown(key, format, encoding),
        None => Err(failed("Failed to get ECDH public key")),
    }
}

fn generate_keys(call: &Call<'_>) -> Completion {
    let own = this(call.this)?;
    let key = new_private(generate(NewKey::Ec(own.curve)).map_err(invalid_key)?);
    own.public.replace(key.to_public());
    own.private.replace(Some(key));
    show_public(own, call.borrowed(0), call.borrowed(1))
}

fn compute_secret(call: &Call<'_>) -> Completion {
    let own = this(call.this)?;
    let key = to_bytes(call.borrowed(0), "key", call.borrowed(1))?;
    let private = own.private.borrow();
    let Some(private) = &*private else {
        return Err(js::coded_error(
            ErrorKind::Range,
            "ERR_CRYPTO_INVALID_KEYPAIR",
            "Invalid key pair",
        ));
    };
    let Some(point) = own.curve.point(&key) else {
        let message = "Public key is not valid for specified curve";
        return Err(crypto_error("ECDH_INVALID_PUBLIC_KEY", message));
    };
    let secret = secret(private, &Public::Ec(own.curve, point));
    encoded(secret.map_err(failed)?, call.borrowed(2))
}

fn get_private_key(call: &Call<'_>) -> Completion {
    let own = this(call.this)?;
    let private = own.private.borrow();
    let number = private.as_ref().and_then(|key| parts(key)?.pop());
    let number = number.ok_or_else(|| failed("Failed to get ECDH private key"))?;
    // OpenSSL has the number without the zeros it starts with.
    let zeros = number.iter().take_while(|byte| **byte == 0).count();
    encoded(number[zeros..].to_vec(), call.borrowed(0))
}

fn set_private_key(call: &Call<'_>) -> Completion {
    let own = this(call.this)?;
    let key = to_bytes(call.borrowed(0), "key", call.borrowed(1))?;
    let key = from_parts(own.curve.name(), KeyKind::Private, &[key]).ok_or_else(|| {
        let message = "Private key is not valid for specified curve.";
        js::coded_error(ErrorKind::Range, "ERR_CRYPTO_INVALID_KEYTYPE", message)
    })?;
    own.public.replace(key.to_public());
    own.private.replace(Some(key));
    Ok(call.this.clone())
}

fn to_point(curve: Curve, bytes: Vec<u8>) -> Completion<Key> {
    let key = from_parts(curve.name(), KeyKind::Public, &[bytes]);
    key.ok_or_else(|| failed("Failed to convert Buffer to EC_POINT"))
}

fn set_public_key(call: &Call<'_>) -> Completion {
    let own = this(call.this)?;
    let key = to_bytes(call.borrowed(0), "key", call.borrowed(1))?;
    own.public.replace(Some(to_point(own.curve, key)?));
    Ok(call.this.clone())
}

/// `ECDH.convertKey(key, curve, inputEncoding, outputEncoding, format)`.
fn convert_key(call: &Call<'_>) -> Completion {
    check_string(call.borrowed(1), "curve")?;
    let key = to_bytes(call.borrowed(0), "key", call.borrowed(2))?;
    let key = to_point(curve_of(call.borrowed(1))?, key)?;
    shown(&key, call.borrowed(4), call.borrowed(3))
}

fn class() -> Completion<(Object, Object)> {
    thread_local! {
        static CLASS: OnceCell<(Object, Object)> = const { OnceCell::new() };
    }
    if let Some(own) = CLASS.with(|own| own.get().cloned()) {
        return Ok(own);
    }
    let made = js::native_class("ECDH", 1, None, |call| {
        let prototype = class()?.1;
        let prototype = match call.new_target {
            Some(_) => js::prototype_for(call, &prototype)?,
            None => prototype,
        };
        create(&prototype, call.borrowed(0))
    })?;
    made.0.define_functions(&[("convertKey", 5, convert_key)]);
    made.1.define_functions(&[
        ("computeSecret", 3, compute_secret),
        ("setPrivateKey", 2, set_private_key),
        ("setPublicKey", 2, set_public_key),
        ("getPrivateKey", 1, get_private_key),
        ("generateKeys", 2, generate_keys),
        ("getPublicKey", 2, |call| {
            show_public(this(call.this)?, call.borrowed(0), call.borrowed(1))
        }),
    ]);
    Ok(CLASS.with(|own| own.get_or_init(|| made).clone()))
}

fn create(prototype: &Object, curve: &Value) -> Completion {
    let own = Ecdh {
        curve: curve_of(curve)?,
        private: RefCell::default(),
        public: RefCell::default(),
    };
    Ok(js::host_object(&prototype.into(), Box::new(own)).into())
}

pub(super) fn define(exports: &Object) -> Completion<()> {
    exports.define_value("ECDH", class()?.0, Attributes::ALL);
    exports.define_functions(&[
        ("createECDH", 1, |call| {
            create(&class()?.1, call.borrowed(0))
        }),
        ("diffieHellman", 1, diffie_hellman),
    ]);
    Ok(())
}
