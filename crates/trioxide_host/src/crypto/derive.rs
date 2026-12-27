//! The functions that make keys of passwords and of other keys.

use trioxide_ecma::{self as js, Call, Completion, ErrorKind, Object, Throw, Value};

use super::{
    common::{
        INT32, UINT32, bytes_of, crypto_error, is_buffer, openssl_error, plain_error, to_bytes,
        unsupported_digest, work,
    },
    digests::Algorithm,
    hash::algorithm,
    keys::{KeyKind, invalid_key_kind, key_of},
};
use crate::{
    buffer,
    common::get,
    errors::{
        MAX_SAFE_INTEGER, check_function, check_integer, check_string, invalid_type, out_of_range,
    },
};

pub(super) fn define(exports: &Object) {
    exports.define_functions(&[
        ("pbkdf2", 6, |call| {
            let digest = call.borrowed(4);
            let (digest, callback) = if digest.as_callable().is_some() {
                (&Value::Undefined, digest)
            } else {
                (digest, call.borrowed(5))
            };
            pbkdf2(call, digest, Some(callback))
        }),
        ("pbkdf2Sync", 5, |call| pbkdf2(call, call.borrowed(4), None)),
        ("scrypt", 5, |call| {
            let (options, callback) = match call.borrowed(4) {
                Value::Undefined => (&Value::Undefined, call.borrowed(3)),
                callback => (call.borrowed(3), callback),
            };
            scrypt(call, options, Some(callback))
        }),
        ("scryptSync", 4, |call| scrypt(call, call.borrowed(3), None)),
        ("hkdf", 6, |call| hkdf(call, Some(call.borrowed(5)))),
        ("hkdfSync", 5, |call| hkdf(call, None)),
    ]);
}

fn failed() -> Throw {
    plain_error("Deriving bits failed")
}

/// Does the work in one of the two forms that each function has.
fn derive(
    kind: &str,
    callback: Option<&Value>,
    derive: impl FnOnce() -> Option<Vec<u8>> + Send + 'static,
    finish: impl FnOnce(Vec<u8>) -> Value + 'static,
) -> Completion {
    if let Some(callback) = callback {
        check_function(callback, "callback")?;
    }
    work(kind, callback, derive, |bytes| {
        Ok(finish(bytes.ok_or_else(failed)?))
    })
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "saturates"
)]
fn size(number: f64) -> usize {
    number as usize
}

fn count(number: f64) -> u32 {
    u32::try_from(size(number)).unwrap_or(u32::MAX)
}

fn pbkdf2(call: &Call<'_>, digest: &Value, callback: Option<&Value>) -> Completion {
    let digest = check_string(digest, "digest")?;
    let password = to_bytes(call.borrowed(0), "password", &Value::Undefined)?;
    let salt = to_bytes(call.borrowed(1), "salt", &Value::Undefined)?;
    let rounds = count(check_integer(call.borrowed(2), "iterations", 1.0, INT32)?);
    let length = size(check_integer(call.borrowed(3), "keylen", 0.0, INT32)?);
    let algorithm = algorithm(digest).ok_or_else(|| unsupported_digest(digest))?;
    let work = move || pbkdf2_with(algorithm, &password, &salt, rounds, length);
    derive("PBKDF2REQUEST", callback, work, buffer::create)
}

pub(crate) fn pbkdf2_with(
    algorithm: Algorithm,
    password: &[u8],
    salt: &[u8],
    rounds: u32,
    length: usize,
) -> Option<Vec<u8>> {
    let mut output = vec![0; length];
    algorithm.pbkdf2(password, salt, rounds, &mut output)?;
    Some(output).filter(|output| !output.is_empty())
}

/// An option of scrypt's, which has two names.
fn cost(options: &Value, short: &str, long: &str, otherwise: f64) -> Completion<f64> {
    if options.is_nullish() {
        return Ok(otherwise);
    }
    let mut found = None;
    for name in [short, long] {
        let value = get(options, name)?;
        if value.is_undefined() {
            continue;
        }
        if found.is_some() {
            return Err(crypto_error(
                "SCRYPT_INVALID_PARAMETER",
                "Invalid scrypt parameter",
            ));
        }
        found = Some(check_integer(&value, name, 0.0, UINT32)?);
    }
    Ok(found.filter(|it| *it > 0.0).unwrap_or(otherwise))
}

fn invalid_scrypt(reason: &str) -> Throw {
    let message = format!("Invalid scrypt params{reason}");
    let code = "ERR_CRYPTO_INVALID_SCRYPT_PARAMS";
    js::coded_error(ErrorKind::Range, code, &message)
}

fn scrypt(call: &Call<'_>, options: &Value, callback: Option<&Value>) -> Completion {
    let password = to_bytes(call.borrowed(0), "password", &Value::Undefined)?;
    let salt = to_bytes(call.borrowed(1), "salt", &Value::Undefined)?;
    let length = size(check_integer(call.borrowed(2), "keylen", 0.0, INT32)?);
    let options = if js::to_boolean(options) {
        options
    } else {
        &Value::Undefined
    };
    let n = cost(options, "N", "cost", 16384.0)?;
    let r = cost(options, "r", "blockSize", 8.0)?;
    let p = cost(options, "p", "parallelization", 1.0)?;
    let mut most = f64::from(32 << 20);
    if !options.is_undefined() {
        let own = get(options, "maxmem")?;
        if !own.is_undefined() {
            let own = check_integer(&own, "maxmem", 0.0, MAX_SAFE_INTEGER)?;
            most = if own > 0.0 { own } else { most };
        }
    }
    let log = n.log2();
    if n < 2.0 || log.fract() != 0.0 || p * r > f64::from((1 << 30) - 1) || log >= 16.0 * r {
        return Err(invalid_scrypt(""));
    }
    if 128.0 * r * (n + 2.0 + p) > most {
        let error = openssl_error(
            "030000AC",
            "digital envelope routines",
            "memory limit exceeded",
        );
        let reason = js::to_string(&get(&error.into_value(), "message")?)?;
        return Err(invalid_scrypt(&format!(": {reason}")));
    }
    let log = u8::try_from(count(log)).unwrap_or(u8::MAX);
    let parameters = scrypt::Params::new(log, count(r), count(p));
    let work = move || {
        let mut output = vec![0; length];
        if length > 0 {
            scrypt::scrypt(&password, &salt, &parameters.ok()?, &mut output).ok()?;
        }
        Some(output)
    };
    derive("SCRYPTREQUEST", callback, work, buffer::create)
}

fn source(value: &Value, name: &str) -> Completion<Vec<u8>> {
    if !matches!(value, Value::String(_)) && !is_buffer(value) {
        let expected =
            "of type string or an instance of ArrayBuffer, TypedArray, DataView, or Buffer";
        return Err(invalid_type(name, expected, value));
    }
    to_bytes(value, name, &Value::Undefined)
}

fn hkdf(call: &Call<'_>, callback: Option<&Value>) -> Completion {
    let digest = check_string(call.borrowed(0), "digest")?;
    let key = call.borrowed(1);
    let own_key = match key_of(key) {
        Some(own) if own.kind == KeyKind::Secret => own.bytes.to_vec(),
        // Node aborts here.
        Some(own) => return Err(invalid_key_kind(own.kind, "secret")),
        None => match key {
            Value::String(_) => to_bytes(key, "ikm", &Value::Undefined)?,
            _ => bytes_of(key).ok_or_else(|| {
                let expected = "of type string or an instance of SecretKeyObject, ArrayBuffer, \
                                TypedArray, DataView, or Buffer";
                invalid_type("ikm", expected, key)
            })?,
        },
    };
    let salt = source(call.borrowed(2), "salt")?;
    let info = source(call.borrowed(3), "info")?;
    let length = check_integer(call.borrowed(4), "length", 0.0, MAX_SAFE_INTEGER)?;
    let length = size(length);
    if info.len() > 1024 {
        let size = i32::try_from(info.len()).unwrap_or(i32::MAX);
        let range = "must not contain more than 1024 bytes";
        return Err(out_of_range("info", range, &size.into()));
    }
    let algorithm = algorithm(digest).ok_or_else(|| unsupported_digest(digest))?;
    if length > 255 * algorithm.size() {
        let code = "ERR_CRYPTO_INVALID_KEYLEN";
        return Err(js::coded_error(
            ErrorKind::Range,
            code,
            "Invalid key length",
        ));
    }
    let work = move || hkdf_with(algorithm, &own_key, &salt, &info, length);
    derive("HKDFREQUEST", callback, work, array_buffer)
}

pub(crate) fn hkdf_with(
    algorithm: Algorithm,
    key: &[u8],
    salt: &[u8],
    info: &[u8],
    length: usize,
) -> Option<Vec<u8>> {
    let mut output = vec![0; length];
    algorithm.hkdf(key, salt, info, &mut output)?;
    Some(output).filter(|output| !output.is_empty())
}

/// Bytes as an `ArrayBuffer`.
pub(crate) fn array_buffer(bytes: Vec<u8>) -> Value {
    let view = js::create_uint8_array(bytes).into();
    js::get_v_at(&view, js::site!("buffer")).unwrap_or_default()
}
