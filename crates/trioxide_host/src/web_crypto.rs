//! `crypto.subtle` (<https://w3c.github.io/webcrypto>), for the programs that name it. The
//! messages of errors are Node's.
//!
//! The algorithms that have a public key are in `keys`, for the programs that name one.

#[cfg(feature = "web_keys")]
pub mod keys;
mod symmetric;
mod webidl;

use std::cell::OnceCell;

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Throw, Value};

use self::webidl::{
    Jwk, KeyData, Normalized, Prefix, is_symmetric, normalize, normalize_wrapping, parse_jwk,
};
use crate::{
    common::{illegal_constructor, invalid_this, name_interface, object},
    crypto::{
        derive::array_buffer,
        digests::Algorithm,
        keys::{Key, KeyKind, provide_to_web, this as this_key},
        web_key::{Details, WebKey},
    },
    optional::provide_part,
    reactor,
};

/// A `DOMException`, whose message comes first as in its constructor.
#[cold]
fn failure(message: &str, name: &str) -> Throw {
    js::dom_exception(name, message)
}

const FAILED: &str = "The operation failed for an operation-specific reason";

fn operation_failed() -> Throw {
    failure(FAILED, "OperationError")
}

type Then = Box<dyn FnOnce(Vec<u8>) -> Completion>;

/// What an operation comes to: it is known already, or it takes work on another thread.
enum Outcome {
    Known(Value),
    /// The name that `async_hooks` has for the work, what gives the bytes, or nothing if that
    /// fails, and what becomes of them.
    Bytes(
        &'static str,
        Box<dyn FnOnce() -> Option<Vec<u8>> + Send>,
        Then,
    ),
    /// The secret that two keys share, of which only a part may be wanted.
    #[cfg(feature = "web_keys")]
    Derived(
        Box<dyn FnOnce() -> Option<Vec<u8>> + Send>,
        Box<dyn FnOnce(Vec<u8>) -> Completion<Vec<u8>>>,
    ),
    /// The same for whether a signature is valid.
    Check(Box<dyn FnOnce() -> Option<bool> + Send>),
}

impl Outcome {
    fn bytes(
        kind: &'static str,
        work: impl FnOnce() -> Option<Vec<u8>> + Send + 'static,
        then: impl FnOnce(Vec<u8>) -> Completion + 'static,
    ) -> Self {
        Self::Bytes(kind, Box::new(work), Box::new(then))
    }

    /// Work whose bytes are the result.
    fn buffer(kind: &'static str, work: impl FnOnce() -> Option<Vec<u8>> + Send + 'static) -> Self {
        Self::bytes(kind, work, |bytes| Ok(array_buffer(bytes)))
    }

    /// Work whose bytes are used for something else than the result.
    fn then(self, then: impl FnOnce(Vec<u8>) -> Completion + 'static) -> Self {
        match self {
            Self::Bytes(kind, work, _) => Self::Bytes(kind, work, Box::new(then)),
            #[cfg(feature = "web_keys")]
            Self::Derived(work, shorten) => Self::Bytes(
                "DERIVEBITSREQUEST",
                work,
                Box::new(|bits| then(shorten(bits)?)),
            ),
            own => own,
        }
    }

    fn promise(outcome: Completion<Self>) -> Value {
        #[cfg(feature = "web_keys")]
        let outcome = outcome.map(|outcome| match outcome {
            Self::Derived(..) => outcome.then(|bits| Ok(array_buffer(bits))),
            outcome => outcome,
        });
        let deferred = js::Deferred::new();
        let promise = deferred.promise();
        match outcome {
            Err(error) => deferred.reject(error.into_value()),
            Ok(Self::Known(value)) => deferred.resolve(value),
            Ok(Self::Bytes(kind, work, then)) => reactor::perform(kind, work, move |bytes| {
                deferred.settle(bytes.ok_or_else(operation_failed).and_then(then));
                Ok(Value::Undefined)
            }),
            #[cfg(feature = "web_keys")]
            Ok(Self::Derived(..)) => {}
            Ok(Self::Check(work)) => reactor::perform("SIGNREQUEST", work, move |is_valid| {
                let is_valid = is_valid.ok_or_else(operation_failed);
                deferred.settle(is_valid.map(Value::from));
                Ok(Value::Undefined)
            }),
        }
        promise
    }
}

fn algorithm(name: &str) -> Algorithm {
    Algorithm::named(name).unwrap_or(Algorithm::Sha1)
}

fn check_usages(usages: &[&str], allowed: &[&str], message: &str) -> Completion<()> {
    if usages.iter().all(|usage| allowed.contains(usage)) {
        return Ok(());
    }
    Err(failure(message, "SyntaxError"))
}

/// Usages without those that are there twice.
fn distinct(usages: &[&'static str]) -> Vec<&'static str> {
    let mut own: Vec<&str> = Vec::new();
    for usage in usages {
        if !own.contains(usage) {
            own.push(usage);
        }
    }
    own
}

/// Checks what a JSON Web Key says it's for.
fn check_jwk(jwk: &Jwk, usages: &[&str], is_extractable: bool, for_use: &str) -> Completion<()> {
    if !usages.is_empty() && jwk.get("use").is_some_and(|own| own != *for_use) {
        return Err(failure("Invalid JWK \"use\" Parameter", "DataError"));
    }
    if let Some(operations) = &jwk.operations {
        for (index, operation) in operations.iter().enumerate() {
            if operations[..index].contains(operation) {
                return Err(failure("Duplicate key operation", "DataError"));
            }
        }
        let has = |usage: &&str| operations.iter().any(|own| own == usage);
        if !usages.iter().all(has) {
            return Err(failure("Key operations and usage mismatch", "DataError"));
        }
    }
    if jwk.is_extractable == Some(false) && is_extractable {
        let message = "JWK \"ext\" Parameter and extractable mismatch";
        return Err(failure(message, "DataError"));
    }
    Ok(())
}

fn web_key(
    key: Key,
    name: &'static str,
    details: Details,
    usages: Vec<&'static str>,
    is_extractable: bool,
) -> WebKey {
    WebKey {
        key,
        is_extractable,
        name,
        details,
        usages,
        shown: OnceCell::new(),
    }
}

/// How a key is given or wanted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Raw,
    Pkcs8,
    Spki,
    Jwk,
}

impl Format {
    const ALL: [(&str, Self); 4] = [
        ("raw", Self::Raw),
        ("pkcs8", Self::Pkcs8),
        ("spki", Self::Spki),
        ("jwk", Self::Jwk),
    ];

    fn name(self) -> &'static str {
        let own = Self::ALL.into_iter().find(|(_, own)| *own == self);
        own.map_or("", |(name, _)| name)
    }
}

/// What a new key is for.
struct Wanted {
    usages: Vec<&'static str>,
    is_extractable: bool,
}

fn import_key(
    format: Format,
    data: &KeyData,
    algorithm: &Normalized,
    wanted: Wanted,
) -> Completion {
    let name = algorithm.name;
    #[cfg(feature = "web_keys")]
    let key = if keys::is_known(name) {
        keys::import(algorithm, format, data, wanted)?
    } else {
        symmetric::import(algorithm, format, data, wanted)?
    };
    #[cfg(not(feature = "web_keys"))]
    let key = symmetric::import(algorithm, format, data, wanted)?;
    let Some(key) = key else {
        let message = format!("Unable to import {name} using {} format", format.name());
        return Err(failure(&message, "NotSupportedError"));
    };
    if key.usages.is_empty() && key.key.kind != KeyKind::Public {
        let kind = key.key.kind.name();
        let message = format!("Usages cannot be empty when importing a {kind} key.");
        return Err(failure(&message, "SyntaxError"));
    }
    key.create()
}

/// `keyObject.toCryptoKey(algorithm, extractable, usages)`.
fn of_key_object(call: &Call<'_>) -> Completion {
    let key = this_key(call.this)?;
    let prefix = Prefix::default();
    let own = prefix.identifier(call.borrowed(0), "Value")?;
    let algorithm = normalize(&own, "importKey")?;
    let wanted = Wanted {
        is_extractable: js::to_boolean(call.borrowed(1)),
        usages: prefix.usages(call.borrowed(2), "Value")?,
    };
    if is_symmetric(algorithm.name) != (key.kind == KeyKind::Secret) {
        return Err(failure("Unrecognized algorithm name", "NotSupportedError"));
    }
    let format = match key.kind {
        KeyKind::Secret => Format::Raw,
        KeyKind::Public => Format::Spki,
        KeyKind::Private => Format::Pkcs8,
    };
    import_key(
        format,
        &KeyData::Bytes(key.bytes.to_vec()),
        &algorithm,
        wanted,
    )
}

/// A key as bytes or as a JSON Web Key.
enum Exported {
    Bytes(Vec<u8>),
    Jwk(Value),
}

fn export_key(format: Format, key: &WebKey) -> Completion<Exported> {
    let name = key.name;
    if matches!(name, "HKDF" | "PBKDF2") {
        let message = format!("{name} key export is not supported");
        return Err(failure(&message, "NotSupportedError"));
    }
    if !key.is_extractable {
        return Err(failure("key is not extractable", "InvalidAccessException"));
    }
    #[cfg(feature = "web_keys")]
    let exported = if keys::is_known(name) {
        keys::export(key, format)?
    } else {
        symmetric::export(key, format)
    };
    #[cfg(not(feature = "web_keys"))]
    let exported = symmetric::export(key, format);
    exported.ok_or_else(|| {
        let (kind, format) = (key.key.kind.name(), format.name());
        let message = format!("Unable to export {name} {kind} key using {format} format");
        failure(&message, "NotSupportedError")
    })
}

/// Encrypts or decrypts, also as part of wrapping a key.
fn cipher(
    encrypts: bool,
    algorithm: Normalized,
    key: &WebKey,
    data: Vec<u8>,
    usage: &str,
) -> Completion<Outcome> {
    if key.name != algorithm.name || !key.usages.contains(&usage) {
        let message = "The requested operation is not valid for the provided key";
        return Err(failure(message, "InvalidAccessError"));
    }
    #[cfg(feature = "web_keys")]
    if keys::is_known(key.name) {
        return keys::cipher(encrypts, algorithm, key, data);
    }
    symmetric::cipher(encrypts, algorithm, key, data)
}

fn check_signing(algorithm: &Normalized, key: &WebKey, usage: &str) -> Completion<()> {
    if key.usages.contains(&usage) && algorithm.name == key.name {
        return Ok(());
    }
    let message = format!("Unable to use this key to {usage}");
    Err(failure(&message, "InvalidAccessError"))
}

fn check_deriving(algorithm: &Normalized, key: &WebKey, usage: &str) -> Completion<()> {
    if !key.usages.contains(&usage) {
        let message = format!("baseKey does not have {usage} usage");
        return Err(failure(&message, "InvalidAccessError"));
    }
    if key.name != algorithm.name {
        return Err(failure("Key algorithm mismatch", "InvalidAccessError"));
    }
    Ok(())
}

/// Bits that a key gives, of which there are as many as it has without a length.
fn derive_bits(algorithm: Normalized, key: &WebKey, length: Option<u32>) -> Completion<Outcome> {
    #[cfg(feature = "web_keys")]
    if keys::is_known(key.name) {
        return keys::derive(&algorithm, key, length);
    }
    symmetric::derive(algorithm, key, length)
}

thread_local! {
    static SUBTLE: OnceCell<Object> = const { OnceCell::new() };
}

/// Starts a method: checks what it's called on and the number of arguments.
fn start(call: &Call<'_>, method: &str, least: usize) -> Completion<Prefix> {
    let is_subtle = SUBTLE.with(|own| own.get().is_some() && own.get() == call.this.as_object());
    if !is_subtle {
        return Err(invalid_this("SubtleCrypto"));
    }
    let prefix = Prefix::of_method(method);
    prefix.require(call.arguments.len(), least)?;
    Ok(prefix)
}

fn encrypt(call: &Call<'_>, encrypts: bool) -> Completion<Outcome> {
    let method = if encrypts { "encrypt" } else { "decrypt" };
    let prefix = start(call, method, 3)?;
    let own = prefix.identifier(call.borrowed(0), "1st argument")?;
    let key = prefix.key(call.borrowed(1), "2nd argument")?;
    let data = prefix.bytes(call.borrowed(2), "3rd argument")?;
    cipher(encrypts, normalize(&own, "encrypt")?, key, data, method)
}

fn sign(call: &Call<'_>) -> Completion<Outcome> {
    let prefix = start(call, "sign", 3)?;
    let own = prefix.identifier(call.borrowed(0), "1st argument")?;
    let key = prefix.key(call.borrowed(1), "2nd argument")?;
    let data = prefix.bytes(call.borrowed(2), "3rd argument")?;
    let algorithm = normalize(&own, "sign")?;
    check_signing(&algorithm, key, "sign")?;
    #[cfg(feature = "web_keys")]
    if keys::is_known(key.name) {
        return keys::sign(&algorithm, key, data);
    }
    Ok(symmetric::sign(key, data))
}

fn verify(call: &Call<'_>) -> Completion<Outcome> {
    let prefix = start(call, "verify", 4)?;
    let own = prefix.identifier(call.borrowed(0), "1st argument")?;
    let key = prefix.key(call.borrowed(1), "2nd argument")?;
    let signature = prefix.bytes(call.borrowed(2), "3rd argument")?;
    let data = prefix.bytes(call.borrowed(3), "4th argument")?;
    let algorithm = normalize(&own, "sign")?;
    check_signing(&algorithm, key, "verify")?;
    #[cfg(feature = "web_keys")]
    if keys::is_known(key.name) {
        return keys::verify(&algorithm, key, data, signature);
    }
    Ok(symmetric::verify(key, data, signature))
}

fn digest(call: &Call<'_>) -> Completion<Outcome> {
    let prefix = start(call, "digest", 2)?;
    let own = prefix.identifier(call.borrowed(0), "1st argument")?;
    let data = prefix.bytes(call.borrowed(1), "2nd argument")?;
    let algorithm = algorithm(normalize(&own, "digest")?.name);
    Ok(Outcome::buffer("HASHREQUEST", move || {
        let mut hash = algorithm.hash();
        hash.update(&data);
        Some(hash.finish(algorithm.size()))
    }))
}

fn no_usages() -> Throw {
    let message = "Usages cannot be empty when creating a key.";
    failure(message, "SyntaxError")
}

fn generate_key(call: &Call<'_>) -> Completion<Outcome> {
    let prefix = start(call, "generateKey", 3)?;
    let own = prefix.identifier(call.borrowed(0), "1st argument")?;
    let usages = prefix.usages(call.borrowed(2), "3rd argument")?;
    let algorithm = normalize(&own, "generateKey")?;
    let wanted = Wanted {
        usages,
        is_extractable: js::to_boolean(call.borrowed(1)),
    };
    #[cfg(feature = "web_keys")]
    if keys::is_known(algorithm.name) {
        return keys::generate(algorithm, wanted);
    }
    let key = symmetric::generate(&algorithm, wanted)?;
    if key.usages.is_empty() {
        return Err(no_usages());
    }
    key.create().map(Outcome::Known)
}

fn derive_key(call: &Call<'_>) -> Completion<Outcome> {
    let prefix = start(call, "deriveKey", 5)?;
    let own = prefix.identifier(call.borrowed(0), "1st argument")?;
    let key = prefix.key(call.borrowed(1), "2nd argument")?;
    let derived = prefix.identifier(call.borrowed(2), "3rd argument")?;
    let usages = prefix.usages(call.borrowed(4), "5th argument")?;
    let algorithm = normalize(&own, "deriveBits")?;
    let importing = normalize(&derived, "importKey")?;
    check_deriving(&algorithm, key, "deriveKey")?;
    let length = symmetric::derived_length(&normalize(&derived, "get key length")?);
    let wanted = Wanted {
        usages,
        is_extractable: js::to_boolean(call.borrowed(3)),
    };
    let bits = derive_bits(algorithm, key, length)?;
    Ok(bits.then(move |bits| import_key(Format::Raw, &KeyData::Bytes(bits), &importing, wanted)))
}

fn derive_some_bits(call: &Call<'_>) -> Completion<Outcome> {
    let prefix = start(call, "deriveBits", 2)?;
    let own = prefix.identifier(call.borrowed(0), "1st argument")?;
    let key = prefix.key(call.borrowed(1), "2nd argument")?;
    let length = match call.borrowed(2) {
        length if length.is_nullish() => None,
        length => Some(prefix.unsigned_long(length, "3rd argument")?),
    };
    let algorithm = normalize(&own, "deriveBits")?;
    check_deriving(&algorithm, key, "deriveBits")?;
    derive_bits(algorithm, key, length)
}

fn import(call: &Call<'_>) -> Completion<Outcome> {
    let prefix = start(call, "importKey", 4)?;
    let format = prefix.format(call.borrowed(0), "1st argument")?;
    let data = call.borrowed(1);
    let data = if format == Format::Jwk {
        KeyData::Jwk(prefix.jwk(data, "2nd argument")?)
    } else {
        KeyData::Bytes(prefix.bytes(data, "2nd argument")?)
    };
    let own = prefix.identifier(call.borrowed(2), "3rd argument")?;
    let usages = prefix.usages(call.borrowed(4), "5th argument")?;
    let wanted = Wanted {
        usages,
        is_extractable: js::to_boolean(call.borrowed(3)),
    };
    import_key(format, &data, &normalize(&own, "importKey")?, wanted).map(Outcome::Known)
}

fn export(call: &Call<'_>) -> Completion<Outcome> {
    let prefix = start(call, "exportKey", 2)?;
    let format = prefix.format(call.borrowed(0), "1st argument")?;
    let key = prefix.key(call.borrowed(1), "2nd argument")?;
    Ok(Outcome::Known(match export_key(format, key)? {
        Exported::Bytes(bytes) => array_buffer(bytes),
        Exported::Jwk(jwk) => jwk,
    }))
}

fn wrap(call: &Call<'_>) -> Completion<Outcome> {
    let prefix = start(call, "wrapKey", 4)?;
    let format = prefix.format(call.borrowed(0), "1st argument")?;
    let wrapped = prefix.key(call.borrowed(1), "2nd argument")?;
    let wrapping = prefix.key(call.borrowed(2), "3rd argument")?;
    let own = prefix.identifier(call.borrowed(3), "4th argument")?;
    let algorithm = normalize_wrapping(&own, "wrapKey")?;
    let data = match export_key(format, wrapped)? {
        Exported::Bytes(bytes) => bytes,
        Exported::Jwk(jwk) => {
            let json = js::host_global_at(js::site!("JSON"))?;
            let text = js::Method::member(&json, js::site!("stringify"))?
                .call(&[jwk], "JSON.stringify")?;
            let mut data = js::to_string(&text)?.to_string().into_bytes();
            // AES-KW only takes whole blocks.
            if algorithm.name == "AES-KW" {
                data.resize(data.len().next_multiple_of(8), b' ');
            }
            data
        }
    };
    cipher(true, algorithm, wrapping, data, "wrapKey")
}

fn unwrap(call: &Call<'_>) -> Completion<Outcome> {
    let prefix = start(call, "unwrapKey", 7)?;
    let format = prefix.format(call.borrowed(0), "1st argument")?;
    let wrapped = prefix.bytes(call.borrowed(1), "2nd argument")?;
    let unwrapping = prefix.key(call.borrowed(2), "3rd argument")?;
    let own = prefix.identifier(call.borrowed(3), "4th argument")?;
    let importing = prefix.identifier(call.borrowed(4), "5th argument")?;
    let usages = prefix.usages(call.borrowed(6), "7th argument")?;
    let algorithm = normalize_wrapping(&own, "unwrapKey")?;
    let wanted = Wanted {
        usages,
        is_extractable: js::to_boolean(call.borrowed(5)),
    };
    let data = cipher(false, algorithm, unwrapping, wrapped, "unwrapKey")?;
    Ok(data.then(move |data| {
        let data = if format == Format::Jwk {
            KeyData::Jwk(parse_jwk(data)?)
        } else {
            KeyData::Bytes(data)
        };
        import_key(format, &data, &normalize(&importing, "importKey")?, wanted)
    }))
}

fn make_exports() -> Completion<Object> {
    let (class, prototype) =
        js::native_class("SubtleCrypto", 0, None, |_| Err(illegal_constructor()))?;
    prototype.define_functions(&[
        ("encrypt", 3, |call| {
            Ok(Outcome::promise(encrypt(call, true)))
        }),
        ("decrypt", 3, |call| {
            Ok(Outcome::promise(encrypt(call, false)))
        }),
        ("sign", 3, |call| Ok(Outcome::promise(sign(call)))),
        ("verify", 4, |call| Ok(Outcome::promise(verify(call)))),
        ("digest", 2, |call| Ok(Outcome::promise(digest(call)))),
        ("generateKey", 3, |call| {
            Ok(Outcome::promise(generate_key(call)))
        }),
        ("deriveKey", 5, |call| {
            Ok(Outcome::promise(derive_key(call)))
        }),
        ("deriveBits", 2, |call| {
            Ok(Outcome::promise(derive_some_bits(call)))
        }),
        ("importKey", 5, |call| Ok(Outcome::promise(import(call)))),
        ("exportKey", 2, |call| Ok(Outcome::promise(export(call)))),
        ("wrapKey", 4, |call| Ok(Outcome::promise(wrap(call)))),
        ("unwrapKey", 7, |call| Ok(Outcome::promise(unwrap(call)))),
    ]);
    name_interface(&prototype, "SubtleCrypto");
    let subtle = Object::create(Some(prototype));
    provide_to_web(of_key_object);
    let _ = SUBTLE.with(|own| own.set(subtle.clone()));
    let exports = object([("SubtleCrypto", class.into()), ("subtle", subtle.into())]);
    provide_part("subtle".into(), (&exports).into());
    Ok(exports)
}

/// `crypto.subtle` and its class, which `crypto` has from then on.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(crate::exports!(make_exports()?).into())
}

/// The object that says what a JSON Web Key is for, to which its members are added.
fn jwk_about(key: &WebKey, algorithm: Option<String>) -> Object {
    let about = object([
        ("key_ops", key.shown_usages()),
        ("ext", key.is_extractable.into()),
    ]);
    if let Some(algorithm) = algorithm {
        about.define_value("alg", algorithm, Attributes::ALL);
    }
    about
}
