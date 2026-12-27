//! The algorithms of `crypto.subtle` that have a secret key.

use subtle::ConstantTimeEq;
use trioxide_ecma::{Attributes, Completion};

use super::{
    Exported, Format, Outcome, Wanted, algorithm, check_jwk, check_usages, distinct, failure,
    jwk_about, web_key,
    webidl::{Jwk, KeyData, Normalized},
};
use crate::{
    buffer::{Encoding, encode},
    crypto::{
        ciphers::{self, Cipher, Mode},
        common::random,
        derive::{hkdf_with, pbkdf2_with},
        keys::{Key, KeyKind, to_url},
        web_key::{Details, WebKey},
    },
};

const HMAC_USAGES: [&str; 2] = ["sign", "verify"];
const BAD_HMAC_USAGE: &str = "Unsupported key usage for an HMAC key";

fn check_aes(name: &str, usages: &[&str]) -> Completion<()> {
    let allowed = ["encrypt", "decrypt", "wrapKey", "unwrapKey"];
    let allowed = if name == "AES-KW" {
        &allowed[2..]
    } else {
        &allowed
    };
    check_usages(usages, allowed, "Unsupported key usage for an AES key")
}

/// How many bits a hash function takes at once, which is what a new key for HMAC has.
fn block_length(hash: Option<&str>) -> u32 {
    if matches!(hash, Some("SHA-384" | "SHA-512")) {
        1024
    } else {
        512
    }
}

/// What the algorithm of a key is called in a JSON Web Key.
fn jwk_name(name: &str, hash: Option<&str>, length: u32) -> String {
    match hash {
        Some(hash) => format!("HS{}", hash.trim_start_matches("SHA-")),
        None => format!("A{length}{}", name.trim_start_matches("AES-")),
    }
}

fn bits_of(bytes: &[u8]) -> u32 {
    u32::try_from(bytes.len() * 8).unwrap_or(u32::MAX)
}

pub(super) fn generate(own: &Normalized, wanted: Wanted) -> Completion<WebKey> {
    let Wanted {
        usages,
        is_extractable,
    } = wanted;
    let (length, details) = if let Some(hash) = own.hash {
        check_usages(&usages, &HMAC_USAGES, BAD_HMAC_USAGE)?;
        let length = own.length.unwrap_or_else(|| block_length(own.hash));
        let details = Details::Hmac {
            length,
            hash,
            is_generated: true,
        };
        (length, details)
    } else {
        check_aes(own.name, &usages)?;
        let length = own.length.unwrap_or(128);
        (length, Details::Length(length))
    };
    let key = Key::new(KeyKind::Secret, random(length as usize / 8));
    let usages = distinct(&usages);
    Ok(web_key(key, own.name, details, usages, is_extractable))
}

/// The key of a JSON Web Key, which `name` has to be right for, given its length.
fn from_jwk(
    jwk: &Jwk,
    wanted: &Wanted,
    for_use: &str,
    name: impl Fn(u32) -> Completion<String>,
) -> Completion<Vec<u8>> {
    let invalid = || failure("Invalid keyData", "DataError");
    let kind = jwk.get("kty").filter(|kind| !kind.is_empty());
    if kind.ok_or_else(invalid)? != *"oct" {
        return Err(failure("Invalid JWK \"kty\" Parameter", "DataError"));
    }
    check_jwk(jwk, &wanted.usages, wanted.is_extractable, for_use)?;
    let key = encode(&jwk.get("k").ok_or_else(invalid)?, Encoding::Base64Url);
    if let Some(own) = jwk.get("alg")
        && own != *name(bits_of(&key))?.as_str()
    {
        let message = "JWK \"alg\" does not match the requested algorithm";
        return Err(failure(message, "DataError"));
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
    if matches!(name, "HKDF" | "PBKDF2") {
        if wanted.is_extractable {
            let message = format!("{name} keys are not extractable");
            return Err(failure(&message, "SyntaxError"));
        }
        let message = format!("Unsupported key usage for a {name} key");
        check_usages(&wanted.usages, &["deriveKey", "deriveBits"], &message)?;
        let (Format::Raw, KeyData::Bytes(bytes)) = (format, data) else {
            return Ok(None);
        };
        let key = Key::new(KeyKind::Secret, bytes.clone());
        return Ok(Some(web_key(
            key,
            name,
            Details::None,
            wanted.usages,
            false,
        )));
    }
    let invalid_length = || failure("Invalid key length", "DataError");
    let check_length = |length: u32| {
        if own.hash.is_none() && !matches!(length, 128 | 192 | 256) {
            return Err(invalid_length());
        }
        Ok(())
    };
    match own.hash {
        Some(_) => check_usages(&wanted.usages, &HMAC_USAGES, BAD_HMAC_USAGE)?,
        None => check_aes(name, &wanted.usages)?,
    }
    let bytes = match (format, data) {
        (Format::Raw, KeyData::Bytes(bytes)) => bytes.clone(),
        (Format::Jwk, KeyData::Jwk(jwk)) => {
            let for_use = if own.hash.is_some() { "sig" } else { "enc" };
            from_jwk(jwk, &wanted, for_use, |length| {
                check_length(length)?;
                Ok(jwk_name(name, own.hash, length))
            })?
        }
        _ => return Ok(None),
    };
    let length = bits_of(&bytes);
    check_length(length)?;
    let details = match own.hash {
        None => Details::Length(length),
        Some(hash) => {
            if length == 0 {
                return Err(failure("Zero-length key is not supported", "DataError"));
            }
            if own.length.is_some_and(|wanted| wanted != length) {
                return Err(invalid_length());
            }
            Details::Hmac {
                length,
                hash,
                is_generated: false,
            }
        }
    };
    let key = Key::new(KeyKind::Secret, bytes);
    let Wanted {
        usages,
        is_extractable,
    } = wanted;
    Ok(Some(web_key(key, name, details, usages, is_extractable)))
}

pub(super) fn export(key: &WebKey, format: Format) -> Option<Exported> {
    let bytes = &key.key.bytes;
    match format {
        Format::Raw => Some(Exported::Bytes(bytes.to_vec())),
        Format::Jwk => {
            let name = jwk_name(key.name, key.hash(), bits_of(bytes));
            let jwk = jwk_about(key, Some(name));
            jwk.define_value("kty", "oct", Attributes::ALL);
            jwk.define_value("k", to_url(bytes), Attributes::ALL);
            Some(Exported::Jwk(jwk.into()))
        }
        Format::Pkcs8 | Format::Spki => None,
    }
}

pub(super) fn cipher(
    encrypts: bool,
    own: Normalized,
    key: &WebKey,
    data: Vec<u8>,
) -> Completion<Outcome> {
    let tag_length = own.tag_length.unwrap_or(128) as usize / 8;
    if own.name == "AES-GCM" && !encrypts && data.len() < tag_length {
        return Err(failure("The provided data is too small.", "OperationError"));
    }
    let key = key.key.bytes.to_vec();
    Ok(Outcome::buffer("CIPHERREQUEST", move || match own.name {
        "AES-CBC" => {
            let mut cipher = Cipher::new(Mode::Cbc, &key, &own.iv, encrypts)?;
            let mut output = cipher.update(&data).ok()?;
            output.extend(cipher.finish().ok()?);
            Some(output)
        }
        "AES-CTR" => {
            let mut data = data;
            ciphers::count(&key, own.iv.try_into().ok()?, own.length?, &mut data)?;
            Some(data)
        }
        "AES-GCM" => {
            let mut cipher = Cipher::new(Mode::Gcm, &key, &own.iv, encrypts)?;
            cipher.add(&own.additional).ok()?;
            let (data, tag) = data.split_at(if encrypts {
                data.len()
            } else {
                data.len() - tag_length
            });
            if !encrypts {
                cipher.expect(tag).ok()?;
            }
            let mut output = cipher.update(data).ok()?;
            output.extend(cipher.finish().ok()?);
            if encrypts {
                output.extend_from_slice(cipher.tag()?.get(..tag_length)?);
            }
            Some(output)
        }
        _ => ciphers::wrap(&key, &data, encrypts),
    }))
}

fn authenticate(key: &WebKey, data: Vec<u8>) -> impl FnOnce() -> Option<Vec<u8>> + Send + 'static {
    let algorithm = algorithm(key.hash().unwrap_or_default());
    let key = key.key.bytes.to_vec();
    move || {
        let mut hash = algorithm.hmac(&key)?;
        hash.update(&data);
        Some(hash.finish(algorithm.size()))
    }
}

pub(super) fn sign(key: &WebKey, data: Vec<u8>) -> Outcome {
    Outcome::buffer("SIGNREQUEST", authenticate(key, data))
}

pub(super) fn verify(key: &WebKey, data: Vec<u8>, signature: Vec<u8>) -> Outcome {
    let expected = authenticate(key, data);
    Outcome::Check(Box::new(move || Some(expected()?.ct_eq(&signature).into())))
}

/// How long a derived key is, in bits.
pub(super) fn derived_length(own: &Normalized) -> Option<u32> {
    if matches!(own.name, "HKDF" | "PBKDF2") {
        return None;
    }
    Some(own.length.unwrap_or_else(|| block_length(own.hash)))
}

pub(super) fn derive(own: Normalized, key: &WebKey, length: Option<u32>) -> Completion<Outcome> {
    let length = length.ok_or_else(|| failure("length cannot be null", "OperationError"))?;
    if length % 8 != 0 {
        return Err(failure("length must be a multiple of 8", "OperationError"));
    }
    let length = length as usize / 8;
    let key = key.key.bytes.to_vec();
    let algorithm = algorithm(own.hash.unwrap_or_default());
    Ok(Outcome::buffer("DERIVEBITSREQUEST", move || {
        if length == 0 {
            return Some(Vec::new());
        }
        if own.name == "HKDF" {
            if length > 255 * algorithm.size() {
                return None;
            }
            hkdf_with(algorithm, &key, &own.salt, &own.info, length)
        } else {
            pbkdf2_with(algorithm, &key, &own.salt, own.iterations, length)
        }
    }))
}
