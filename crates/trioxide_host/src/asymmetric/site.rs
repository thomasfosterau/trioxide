//! What programs see of keys with a public and a private part: the part of `node:crypto` that
//! only some programs have.

mod ciphers;
pub(crate) mod encodings;
mod exchange;
mod generate;
pub(crate) mod jwk;
mod signatures;

#[cfg(feature = "certificate")]
pub(crate) use self::signatures::is_signed_by;

use std::cell::OnceCell;

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Throw, Value};

use super::Public;
use crate::{
    common::{get, object},
    crypto::{
        common::crypto_error,
        keys::{self, Key, KeyKind},
    },
    optional::provide_part,
    primes::to_bigint,
};

thread_local! {
    /// The prototypes of public and of private keys.
    static PROTOTYPES: OnceCell<[Object; 2]> = const { OnceCell::new() };
}

fn make_prototypes() -> Completion<[Object; 2]> {
    let (parent, prototype) = keys::define_kind("AsymmetricKeyObject", &keys::class()?.0)?;
    prototype.define_accessor(
        "asymmetricKeyType",
        |call| Ok(public_of(keys::this(call.this)?)?.name().into()),
        None,
        Attributes::CONFIGURABLE,
    );
    prototype.define_accessor(
        "asymmetricKeyDetails",
        details,
        None,
        Attributes::CONFIGURABLE,
    );
    prototype.define_methods(&[("toCryptoKey", 3, keys::to_crypto_key)]);
    let (_, public) = keys::define_kind("PublicKeyObject", &parent)?;
    public.define_methods(&[("export", 1, encodings::export_public)]);
    let (_, private) = keys::define_kind("PrivateKeyObject", &parent)?;
    private.define_methods(&[("export", 1, encodings::export_private)]);
    Ok([public, private])
}

/// A new `KeyObject` of a key that isn't secret.
fn create(key: Key) -> Completion {
    let index = usize::from(key.is_private());
    let prototype = PROTOTYPES.with(|own| own.get().map(|own| own[index].clone()));
    let prototype = if let Some(prototype) = prototype {
        prototype
    } else {
        let made = make_prototypes()?;
        PROTOTYPES.with(|own| own.get_or_init(|| made)[index].clone())
    };
    Ok(js::host_object(&prototype.into(), Box::new(key)).into())
}

/// The public part of a key, which was read before.
fn public_of(key: &Key) -> Completion<std::sync::Arc<Public>> {
    key.public()
        .ok_or_else(|| invalid_key("Failed to read asymmetric key"))
}

fn invalid_key(message: &str) -> Throw {
    crypto_error("OPERATION_FAILED", message)
}

fn details(call: &Call<'_>) -> Completion {
    let of_rsa = |key: &rsa::PublicKey| {
        use rsa::traits::PublicKeyParts;
        let length = f64::from(key.n().bit_width_vartime());
        Completion::Ok(object([
            ("modulusLength", length.into()),
            ("publicExponent", to_bigint(&key.e_bytes())?),
        ]))
    };
    let details = match &*public_of(keys::this(call.this)?)? {
        Public::Rsa(key) => of_rsa(key)?,
        Public::RsaPss(key, limits) => {
            let details = of_rsa(key)?;
            if let Some(limits) = limits {
                for (name, value) in [
                    ("hashAlgorithm", limits.hash.name().into()),
                    ("mgf1HashAlgorithm", limits.mask.name().into()),
                    ("saltLength", Value::from(i32::from(limits.salt))),
                ] {
                    details.define_value(name, value, Attributes::ALL);
                }
            }
            details
        }
        Public::Dsa(key) => {
            let [prime, divisor] = key.bits().map(f64::from);
            object([
                ("modulusLength", prime.into()),
                ("divisorLength", divisor.into()),
            ])
        }
        Public::Ec(curve, _) => object([("namedCurve", curve.name().into())]),
        _ => Object::new(),
    };
    Ok(details.into())
}

fn create_private_key(call: &Call<'_>) -> Completion {
    create(encodings::prepare(call.borrowed(0), true, true)?)
}

fn create_public_key(call: &Call<'_>) -> Completion {
    let key = encodings::prepare(call.borrowed(0), false, true)?;
    let key = key.to_public();
    create(key.ok_or_else(|| invalid_key("Failed to read asymmetric key"))?)
}

/// `ERR_CRYPTO_INVALID_CURVE`.
fn invalid_curve() -> Throw {
    let code = "ERR_CRYPTO_INVALID_CURVE";
    js::coded_error(ErrorKind::Type, code, "Invalid EC curve name")
}

fn make_exports() -> Completion<Object> {
    keys::provide_others(create);
    let exports = Object::new();
    exchange::define(&exports)?;
    signatures::define(&exports)?;
    ciphers::define(&exports);
    generate::define(&exports);
    exports.define_functions(&[
        ("createPrivateKey", 1, create_private_key),
        ("createPublicKey", 1, create_public_key),
    ]);
    provide_part("asymmetric".into(), (&exports).into());
    Ok(exports)
}

/// The functions and classes of `node:crypto` for keys with two parts, which are part of it from
/// then on.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(crate::exports!(make_exports()?).into())
}

/// The bytes of a private key with the kind it has, as `KeyKind` says.
fn new_private(bytes: Vec<u8>) -> Key {
    Key::new(KeyKind::Private, bytes)
}

/// An option of an object, or of anything else that has properties.
fn option(options: &Value, key: &str) -> Completion {
    if options.is_nullish() {
        return Ok(Value::Undefined);
    }
    get(options, key)
}
