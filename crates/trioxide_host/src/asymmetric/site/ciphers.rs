//! Encryption with RSA.

use trioxide_ecma::{self as js, Call, Completion, Object, Throw, Value};

use super::{
    encodings::{private_key_of, public_key_of},
    option,
};
use crate::{
    asymmetric::{Operation, Public, rsa_cipher},
    buffer,
    crypto::{
        common::{openssl_error, plain_error, to_bytes},
        digests::Algorithm,
        hash::algorithm,
        keys::Key,
    },
    errors::check_string,
};

const PKCS1: i32 = 1;
const NO_PADDING: i32 = 3;
const OAEP: i32 = 4;

/// Why RSA didn't do something.
fn reason(operation: Operation, key: &Key, length: usize, padding: i32) -> Throw {
    const RSA: &str = "rsa routines";
    const PROVIDER: &str = "Provider routines";
    const NOT_SUPPORTED: &str = "operation not supported for this keytype";
    let public = key.public();
    let Some(public) = public.as_deref() else {
        return plain_error("Failed to read asymmetric key");
    };
    let size = match public {
        Public::RsaPss(..) if operation == Operation::Sign => {
            let reason = "illegal or unsupported padding mode";
            return openssl_error("1C8000A5", PROVIDER, reason);
        }
        Public::RsaPss(..) => return openssl_error("1C8000B2", PROVIDER, NOT_SUPPORTED),
        Public::Rsa(key) => rsa::traits::PublicKeyParts::size(&**key),
        key => {
            const ENVELOPE: &str = "digital envelope routines";
            let signs = key.signs_data() || matches!(key, Public::Ec(..) | Public::Dsa(_));
            return match operation {
                Operation::Sign if signs => plain_error("error:00000000:lib(0)::reason(0)"),
                Operation::Recover if signs => {
                    openssl_error("030000ED", ENVELOPE, "provider signature not supported")
                }
                _ => openssl_error("03000096", ENVELOPE, NOT_SUPPORTED),
            };
        }
    };
    let is_for_others = matches!(operation, Operation::Encrypt | Operation::Decrypt);
    if ![PKCS1, NO_PADDING, OAEP].contains(&padding) || (padding == OAEP && !is_for_others) {
        return openssl_error("02000076", RSA, "unknown padding type");
    }
    if operation == Operation::Decrypt && padding == OAEP {
        return openssl_error("02000079", RSA, "oaep decoding error");
    }
    if length > size || padding != NO_PADDING {
        return if operation == Operation::Recover {
            openssl_error("0200008A", RSA, "invalid padding")
        } else {
            openssl_error("0200006E", RSA, "data too large for key size")
        };
    }
    if length < size {
        openssl_error("0200007A", RSA, "data too small for key size")
    } else {
        openssl_error("02000084", RSA, "data too large for modulus")
    }
}

fn cipher(call: &Call<'_>, operation: Operation, default_padding: i32) -> Completion {
    let options = call.borrowed(0);
    let key = if operation.is_private() {
        private_key_of(options)?
    } else {
        public_key_of(options)?
    };
    let padding = match option(options, "padding")? {
        padding if js::to_boolean(&padding) => js::to_int32(&padding)?,
        _ => default_padding,
    };
    let hash = option(options, "oaepHash")?;
    let label = option(options, "oaepLabel")?;
    let encoding = option(options, "encoding")?;
    if !hash.is_undefined() {
        check_string(&hash, "key.oaepHash")?;
    }
    let label = if label.is_undefined() {
        Vec::new()
    } else {
        to_bytes(&label, "key.oaepLabel", &encoding)?
    };
    let data = to_bytes(call.borrowed(1), "buffer", &encoding)?;
    let hash = match &hash {
        Value::String(name) => algorithm(name).ok_or_else(|| {
            let kind = js::ErrorKind::Error;
            js::coded_error(kind, "ERR_OSSL_EVP_INVALID_DIGEST", "Invalid digest used")
        })?,
        _ => Algorithm::Sha1,
    };
    rsa_cipher(operation, &key, &data, padding, hash, label)
        .map(buffer::create)
        .ok_or_else(|| reason(operation, &key, data.len(), padding))
}

pub(super) fn define(exports: &Object) {
    exports.define_functions(&[
        ("privateDecrypt", 2, |call| {
            cipher(call, Operation::Decrypt, OAEP)
        }),
        ("privateEncrypt", 2, |call| {
            cipher(call, Operation::Sign, PKCS1)
        }),
        ("publicDecrypt", 2, |call| {
            cipher(call, Operation::Recover, PKCS1)
        }),
        ("publicEncrypt", 2, |call| {
            cipher(call, Operation::Encrypt, OAEP)
        }),
    ]);
}
