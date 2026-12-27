//! The algorithms of `crypto.subtle` that have a public and a private key.

use std::sync::Arc;

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Throw};

use super::{
    Exported, FAILED, Format, Outcome, Wanted, algorithm, check_jwk, check_usages, failure,
    jwk_about, no_usages, operation_failed, web_key,
    webidl::{Dictionary, HASH, Jwk, KeyData, NAME, Normalized, Parameter, Parameters},
};
use crate::{
    asymmetric::{
        self, Form, NewKey, Operation, Private, Public, Scheme, agree, curves::Curve, from_parts,
        parts, site::jwk,
    },
    crypto::{
        digests::Algorithm,
        keys::{Key, KeyKind},
        web_key::{CURVES, Details, WebKey, known},
    },
};

const PKCS1: i32 = 1;
const OAEP: i32 = 4;
const PSS: i32 = 6;

pub(super) const NAMES: [&str; 9] = [
    "RSASSA-PKCS1-v1_5",
    "RSA-PSS",
    "RSA-OAEP",
    "ECDSA",
    "ECDH",
    "Ed25519",
    "X25519",
    "Ed448",
    "X448",
];

pub(super) fn is_known(name: &str) -> bool {
    NAMES.contains(&name)
}

/// What the public and the private key can do.
fn operations(name: &str) -> [&'static [&'static str]; 2] {
    match name {
        "RSA-OAEP" => [&["encrypt", "wrapKey"], &["decrypt", "unwrapKey"]],
        "ECDH" | "X25519" | "X448" => [&[], &["deriveKey", "deriveBits"]],
        _ => [&["verify"], &["sign"]],
    }
}

fn is_rsa(name: &str) -> bool {
    name.starts_with("RSA")
}

fn is_curve(name: &str) -> bool {
    name.starts_with("EC")
}

fn signs_data(name: &str) -> bool {
    name.starts_with("Ed")
}

/// How many bytes the public keys of the curves that have only one coordinate have.
fn size_of(name: &str) -> usize {
    match name {
        "Ed448" => 57,
        "X448" => 56,
        _ => 32,
    }
}

/// What an algorithm is called in a JSON Web Key, given its hash.
fn jwk_name(name: &str, hash: Option<&str>) -> Option<String> {
    if signs_data(name) {
        return Some(name.to_owned());
    }
    let bits = hash?.trim_start_matches("SHA-");
    Some(match name {
        "RSASSA-PKCS1-v1_5" => format!("RS{bits}"),
        "RSA-PSS" => format!("PS{bits}"),
        "RSA-OAEP" if bits == "1" => name.to_owned(),
        "RSA-OAEP" => format!("RSA-OAEP-{bits}"),
        _ => return None,
    })
}

/// The number that a big integer is, if it has 32 bits.
fn small_number(bytes: &[u8]) -> Option<u32> {
    let start = bytes.iter().position(|byte| *byte != 0);
    let bytes = &bytes[start.unwrap_or(bytes.len())..];
    (bytes.len() <= 4).then(|| {
        let digits = bytes.iter();
        digits.fold(0, |number, byte| number << 8 | u32::from(*byte))
    })
}

pub(super) fn generate(own: Normalized, wanted: Wanted) -> Completion<Outcome> {
    let name = own.name;
    let mut details = Details::None;
    let mut exponent = 0;
    if is_rsa(name) {
        exponent = small_number(&own.exponent).ok_or_else(|| {
            let message = "The publicExponent must be equivalent to an unsigned 32-bit value";
            failure(message, "OperationError")
        })?;
        details = Details::Rsa {
            length: f64::from(own.modulus_length),
            exponent: own.exponent,
            hash: own.hash.unwrap_or_default(),
        };
    } else if let Some(curve) = own.curve {
        details = Details::Curve(curve);
    }
    let allowed = operations(name);
    let article = match name {
        name if is_rsa(name) => "a RSA".to_owned(),
        name => format!("an {name}"),
    };
    let message = format!("Unsupported key usage for {article} key");
    check_usages(&wanted.usages, &allowed.concat(), &message)?;
    let kind = match name {
        "Ed25519" => NewKey::Ed25519,
        "X25519" => NewKey::X25519,
        "Ed448" => NewKey::Ed448,
        "X448" => NewKey::X448,
        _ => match own.curve.and_then(Curve::named) {
            Some(curve) => NewKey::Ec(curve),
            None if exponent < 3 || exponent % 2 == 0 => return Err(operation_failed()),
            None => NewKey::Rsa {
                bits: own.modulus_length as usize,
                exponent: exponent.into(),
            },
        },
    };
    let Wanted {
        usages,
        is_extractable,
    } = wanted;
    let work = move || asymmetric::generate(kind).ok();
    Ok(Outcome::bytes("KEYPAIRGENREQUEST", work, move |bytes| {
        let [for_public, for_private] = allowed.map(|allowed| {
            let allowed = allowed.iter().copied();
            allowed
                .filter(|usage| usages.contains(usage))
                .collect::<Vec<_>>()
        });
        let is_empty = for_private.is_empty();
        let key = Key::new(KeyKind::Private, bytes);
        let public = key.to_public().ok_or_else(operation_failed)?;
        let public = web_key(public, name, details.clone(), for_public, true).create()?;
        let private = web_key(key, name, details, for_private, is_extractable).create()?;
        if is_empty {
            return Err(no_usages());
        }
        let pair = Object::create(None);
        let mut keys = [("publicKey", public), ("privateKey", private)];
        if !is_rsa(name) && !is_curve(name) {
            keys.reverse();
        }
        for (name, key) in keys {
            pair.define_value(name, key, Attributes::ALL);
        }
        Ok(pair.into())
    }))
}

fn invalid_data() -> Throw {
    failure("Invalid keyData", "DataError")
}

/// The key of a JSON Web Key. `check` checks the usages of a private or a public one.
fn from_jwk(
    given: &Jwk,
    own: &Normalized,
    wanted: &Wanted,
    check: impl Fn(bool) -> Completion<()>,
) -> Completion<Key> {
    let data_error = |message: &str| failure(message, "DataError");
    let name = own.name;
    let is_private = given.get("d").is_some();
    let kind = given.get("kty").filter(|kind| !kind.is_empty());
    let kind = kind.ok_or_else(invalid_data)?;
    let expected = if is_rsa(name) {
        "RSA"
    } else if is_curve(name) {
        "EC"
    } else {
        "OKP"
    };
    if kind != *expected {
        return Err(data_error("Invalid JWK \"kty\" Parameter"));
    }
    let curve = given.get("crv");
    let is_curve_right = |wanted: &str| curve.as_ref().is_some_and(|own| *own == *wanted);
    if expected == "EC" && !own.curve.is_some_and(is_curve_right) {
        return Err(data_error(
            "JWK \"crv\" does not match the requested algorithm",
        ));
    }
    if expected == "OKP" && !is_curve_right(name) {
        return Err(data_error(
            "JWK \"crv\" Parameter and algorithm name mismatch",
        ));
    }
    if expected != "OKP" {
        check(is_private)?;
    }
    let is_for_encryption = matches!(name, "RSA-OAEP" | "ECDH" | "X25519" | "X448");
    let for_use = if is_for_encryption { "enc" } else { "sig" };
    check_jwk(given, &wanted.usages, wanted.is_extractable, for_use)?;
    if let Some(algorithm) = given.get("alg") {
        let algorithm = algorithm.to_string();
        let is_right = match name {
            name if is_rsa(name) => jwk_name(name, own.hash).as_ref() == Some(&algorithm),
            name if signs_data(name) => algorithm == name || algorithm == "EdDSA",
            "ECDSA" => {
                let curve = match algorithm.as_str() {
                    "ES256" => Some("P-256"),
                    "ES384" => Some("P-384"),
                    "ES512" => Some("P-521"),
                    _ => None,
                };
                curve == own.curve
            }
            _ => true,
        };
        if !is_right {
            return Err(data_error(
                "JWK \"alg\" does not match the requested algorithm",
            ));
        }
    }
    if expected == "OKP" {
        if is_private && given.get("x").is_none() {
            return Err(data_error("Invalid JWK"));
        }
        check(is_private)?;
    }
    let names: &[&str] = match expected {
        "RSA" if is_private => &["n", "e", "p", "q", "dp", "dq", "qi"],
        "RSA" => &["n", "e"],
        "EC" => &["x", "y"],
        _ => &["x"],
    };
    if names.iter().any(|member| given.get(member).is_none()) {
        return Err(invalid_data());
    }
    let key = jwk::key_of(|name| given.get(name), is_private).ok_or_else(invalid_data)?;
    if expected == "OKP" && is_private {
        let public = jwk::key_of(|name| given.get(name), false);
        let own = key.to_public();
        let is_same = matches!((public, own), (Some(a), Some(b)) if a.bytes == b.bytes);
        if !is_same {
            return Err(invalid_data());
        }
    }
    Ok(key)
}

/// The key, or nothing if it can't have that format.
pub(super) fn import(
    own: &Normalized,
    format: Format,
    data: &KeyData,
    wanted: Wanted,
) -> Completion<Option<WebKey>> {
    let name = own.name;
    let check = |is_private: bool| {
        let allowed = operations(name)[usize::from(is_private)];
        let article = if is_rsa(name) { "an" } else { "a" };
        let message = format!("Unsupported key usage for {article} {name} key");
        check_usages(&wanted.usages, allowed, &message)
    };
    let key = match (format, data) {
        (Format::Jwk, KeyData::Jwk(jwk)) => Some(from_jwk(jwk, own, &wanted, check)?),
        (Format::Spki | Format::Pkcs8, KeyData::Bytes(bytes)) => {
            let kind = if format == Format::Pkcs8 {
                KeyKind::Private
            } else {
                KeyKind::Public
            };
            check(kind == KeyKind::Private)?;
            asymmetric::import(Form::Any, kind, bytes)
        }
        (Format::Raw, KeyData::Bytes(bytes)) if !is_rsa(name) => {
            check(false)?;
            let size = size_of(name);
            if !is_curve(name) && bytes.len() != size {
                let message = format!("{name} raw keys must be exactly {size}-bytes");
                return Err(failure(&message, "DataError"));
            }
            let kind = own.curve.map_or_else(|| name.to_lowercase(), str::to_owned);
            from_parts(&kind, KeyKind::Public, std::slice::from_ref(bytes))
        }
        _ => return Ok(None),
    };
    let key = key.ok_or_else(invalid_data)?;
    let public = key.public().ok_or_else(invalid_data)?;
    let details = match &*public {
        Public::Rsa(key) if is_rsa(name) => {
            use rsa::traits::PublicKeyParts;
            Details::Rsa {
                length: f64::from(key.n().bit_width_vartime()),
                exponent: key.e_bytes().into(),
                hash: own.hash.unwrap_or_default(),
            }
        }
        Public::Ec(curve, _) if is_curve(name) => {
            if own.curve.and_then(Curve::named) != Some(*curve) {
                return Err(failure("Named curve mismatch", "DataError"));
            }
            Details::Curve(own.curve.unwrap_or_default())
        }
        key if key.name() == name.to_lowercase() => Details::None,
        _ => return Err(failure("Invalid key type", "DataError")),
    };
    let Wanted {
        usages,
        is_extractable,
    } = wanted;
    Ok(Some(web_key(key, name, details, usages, is_extractable)))
}

/// The key in a format, or nothing if it can't have that one.
pub(super) fn export(key: &WebKey, format: Format) -> Completion<Option<Exported>> {
    let is_public = key.key.kind == KeyKind::Public;
    Ok(match format {
        Format::Jwk => {
            let jwk = jwk_about(key, jwk_name(key.name, key.hash()));
            for (name, value) in jwk::members(&key.key)? {
                jwk.define_value(name, value, Attributes::ALL);
            }
            Some(Exported::Jwk(jwk.into()))
        }
        Format::Raw if is_public && !is_rsa(key.name) => parts(&key.key)
            .and_then(|parts| parts.into_iter().next())
            .map(Exported::Bytes),
        Format::Raw => None,
        format => {
            ((format == Format::Spki) == is_public).then(|| Exported::Bytes(key.key.bytes.to_vec()))
        }
    })
}

fn private_of(key: &WebKey) -> Completion<Arc<Private>> {
    key.key
        .private()
        .ok_or_else(|| failure("Key must be a private key", "InvalidAccessError"))
}

fn scheme(own: &Normalized, key: &WebKey, data: Vec<u8>) -> Completion<Scheme> {
    let hash = own.hash.or(key.hash()).map(algorithm);
    let mut padding = PKCS1;
    let mut salt = 0;
    if key.name == "RSA-PSS" {
        let bits = match &key.details {
            Details::Rsa { length, .. } => *length,
            _ => 0.0,
        };
        let size = hash.map_or(0, Algorithm::size);
        let most = ((bits - 1.0) / 8.0).ceil() - f64::from(u32::try_from(size).unwrap_or(0)) - 2.0;
        if f64::from(own.salt_length) > most {
            return Err(failure(FAILED, "OperationError"));
        }
        padding = PSS;
        salt = i32::try_from(own.salt_length).unwrap_or(i32::MAX);
    }
    Ok(Scheme {
        algorithm: hash,
        data,
        padding,
        salt: Some(salt),
        is_der: false,
    })
}

pub(super) fn sign(own: &Normalized, key: &WebKey, data: Vec<u8>) -> Completion<Outcome> {
    let private = private_of(key)?;
    let scheme = scheme(own, key, data)?;
    Ok(Outcome::buffer("SIGNREQUEST", move || {
        asymmetric::sign(&private, &scheme).ok()
    }))
}

pub(super) fn verify(
    own: &Normalized,
    key: &WebKey,
    data: Vec<u8>,
    signature: Vec<u8>,
) -> Completion<Outcome> {
    if key.key.kind != KeyKind::Public {
        return Err(failure("Key must be a public key", "InvalidAccessError"));
    }
    let public = key.key.public().ok_or_else(operation_failed)?;
    let scheme = scheme(own, key, data)?;
    Ok(Outcome::Check(Box::new(move || {
        asymmetric::verify(&public, &scheme, &signature).ok()
    })))
}

pub(super) fn cipher(
    encrypts: bool,
    own: Normalized,
    key: &WebKey,
    data: Vec<u8>,
) -> Completion<Outcome> {
    let (kind, operation) = if encrypts {
        (KeyKind::Public, Operation::Encrypt)
    } else {
        (KeyKind::Private, Operation::Decrypt)
    };
    if key.key.kind != kind {
        let message = "The requested operation is not valid for the provided key";
        return Err(failure(message, "InvalidAccessError"));
    }
    let hash = algorithm(key.hash().unwrap_or_default());
    let bytes = key.key.bytes.to_vec();
    Ok(Outcome::buffer("CIPHERREQUEST", move || {
        let key = Key::new(kind, bytes);
        asymmetric::rsa_cipher(operation, &key, &data, OAEP, hash, own.label)
    }))
}

pub(super) fn derive(own: &Normalized, key: &WebKey, length: Option<u32>) -> Completion<Outcome> {
    let refused = |message: &str| failure(message, "InvalidAccessError");
    let Some(other) = js::host_data::<WebKey>(&own.public) else {
        return Err(operation_failed());
    };
    let private = key.key.private();
    let private = private.ok_or_else(|| refused("baseKey must be a private key"))?;
    if key.name != other.name {
        return Err(refused(
            "The public and private keys must be of the same type",
        ));
    }
    if key.curve() != other.curve() {
        return Err(refused("Named curve mismatch"));
    }
    let public = other.key.public().ok_or_else(operation_failed)?;
    let shorten = move |mut bits: Vec<u8>| {
        let Some(length) = length else {
            return Ok(bits);
        };
        let size = length.div_ceil(8) as usize;
        if bits.len() < size {
            return Err(failure("derived bit length is too small", "OperationError"));
        }
        bits.truncate(size);
        if length % 8 != 0
            && let Some(last) = bits.last_mut()
        {
            *last &= 0xff << (8 - length % 8);
        }
        Ok(bits)
    };
    Ok(Outcome::Derived(
        Box::new(move || agree(&private, &public).ok()),
        Box::new(shorten),
    ))
}

const NAMED_CURVE: Parameter = ("namedCurve", true, |member, own| {
    let curve = known(&CURVES, &member.string()?);
    if curve.is_none() {
        return Err(failure("Unrecognized namedCurve", "NotSupportedError"));
    }
    own.curve = curve;
    Ok(())
});

const RSA_NEW: Dictionary = Dictionary {
    name: "RsaHashedKeyGenParams",
    members: &[
        HASH,
        ("modulusLength", true, |member, own| {
            own.modulus_length = member.long()?;
            Ok(())
        }),
        NAME,
        ("publicExponent", true, |member, own| {
            own.exponent = member.bytes()?;
            Ok(())
        }),
    ],
};
const RSA_IMPORT: Dictionary = Dictionary {
    name: "RsaHashedImportParams",
    members: &[HASH, NAME],
};
const RSA_PSS: Dictionary = Dictionary {
    name: "RsaPssParams",
    members: &[
        NAME,
        ("saltLength", true, |member, own| {
            own.salt_length = member.long()?;
            Ok(())
        }),
    ],
};
const RSA_OAEP: Dictionary = Dictionary {
    name: "RsaOaepParams",
    members: &[
        ("label", false, |member, own| {
            own.label = member.bytes()?;
            Ok(())
        }),
        NAME,
    ],
};
const ECDSA: Dictionary = Dictionary {
    name: "EcdsaParams",
    members: &[HASH, NAME],
};
const EC_NEW: Dictionary = Dictionary {
    name: "EcKeyGenParams",
    members: &[NAME, NAMED_CURVE],
};
const EC_IMPORT: Dictionary = Dictionary {
    name: "EcKeyImportParams",
    members: &[NAME, NAMED_CURVE],
};
const DERIVE: Dictionary = Dictionary {
    name: "EcdhKeyDeriveParams",
    members: &[
        NAME,
        ("public", true, |member, own| {
            let key = member.key()?;
            let refused = |message: &str| failure(message, "InvalidAccessError");
            if key.key.kind != KeyKind::Public {
                return Err(refused("algorithm.public must be a public key"));
            }
            let name = js::to_string(&crate::common::get(member.whole, "name")?)?;
            let name = name.to_string().to_uppercase();
            if key.name.to_uppercase() != name {
                return Err(refused(&format!("algorithm.public must be an {name} key")));
            }
            own.public = member.value.clone();
            Ok(())
        }),
    ],
};
const ED448: Dictionary = Dictionary {
    name: "Ed448Params",
    members: &[
        ("context", false, |member, _| {
            if member.bytes()?.is_empty() {
                return Ok(());
            }
            let message = "Non zero-length context is not supported.";
            Err(failure(message, "NotSupportedError"))
        }),
        NAME,
    ],
};

/// The parameters of an algorithm in an operation, if any, or nothing if it isn't for that.
pub(super) fn parameters(name: &str, operation: &str) -> Option<Parameters> {
    let derives = matches!(name, "ECDH" | "X25519" | "X448");
    Some(match operation {
        "generateKey" if is_rsa(name) => Some(&RSA_NEW),
        "generateKey" if is_curve(name) => Some(&EC_NEW),
        "importKey" if is_rsa(name) => Some(&RSA_IMPORT),
        "importKey" if is_curve(name) => Some(&EC_IMPORT),
        "generateKey" | "importKey" => None,
        "deriveBits" if derives => Some(&DERIVE),
        "encrypt" if name == "RSA-OAEP" => Some(&RSA_OAEP),
        "sign" if !derives && name != "RSA-OAEP" => match name {
            "RSA-PSS" => Some(&RSA_PSS),
            "ECDSA" => Some(&ECDSA),
            "Ed448" => Some(&ED448),
            _ => None,
        },
        _ => return None,
    })
}

/// The algorithms are there in programs with this module, which exports nothing. Programs can make
/// a `KeyObject` of their keys.
pub fn exports(call: &Call<'_>) -> Completion {
    asymmetric::exports(call)?;
    Ok(Object::new().into())
}
