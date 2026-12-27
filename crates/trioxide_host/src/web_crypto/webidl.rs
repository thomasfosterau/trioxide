//! The conversions of Web IDL that `crypto.subtle` uses, and the algorithms it knows with their
//! parameters.

use trioxide_ecma::{self as js, Completion, ErrorKind, JsString, Object, Throw, Value};

use super::{Format, failure};
use crate::{
    common::get,
    crypto::web_key::{HASHES, USAGES, WebKey, known},
};

/// Where a value comes from, for the messages of errors.
#[derive(Default)]
pub(super) struct Prefix(String);

impl Prefix {
    pub(super) fn of_method(method: &str) -> Self {
        Self(format!("Failed to execute '{method}' on 'SubtleCrypto'"))
    }

    /// `argument` is what to call the value.
    #[cold]
    fn failure(&self, argument: &str, message: &str, code: &str) -> Throw {
        let separator = if argument.is_empty() { "" } else { " " };
        let place = if self.0.is_empty() { "" } else { ": " };
        let message = format!("{}{place}{argument}{separator}{message}", self.0);
        js::coded_error(ErrorKind::Type, code, &message)
    }

    #[cold]
    fn invalid(&self, argument: &str, message: &str) -> Throw {
        self.failure(argument, message, "ERR_INVALID_ARG_TYPE")
    }

    pub(super) fn require(&self, length: usize, least: usize) -> Completion<()> {
        if length >= least {
            return Ok(());
        }
        let plural = if least == 1 { "" } else { "s" };
        let message = format!("{least} argument{plural} required, but only {length} present.");
        Err(self.failure("", &message, "ERR_MISSING_ARGS"))
    }

    fn string(&self, value: &Value, argument: &str) -> Completion<JsString> {
        if matches!(value, Value::Symbol(_)) {
            let message = "is a Symbol and cannot be converted to a string.";
            return Err(self.invalid(argument, message));
        }
        js::to_string(value)
    }

    /// An algorithm: an object, or a name as a string.
    pub(super) fn identifier(&self, value: &Value, argument: &str) -> Completion {
        if value.as_object().is_some() {
            return Ok(value.clone());
        }
        Ok(self.string(value, argument)?.into())
    }

    fn number(&self, value: &Value, argument: &str) -> Completion<f64> {
        let kind = match value {
            Value::BigInt(_) => "BigInt",
            Value::Symbol(_) => "Symbol",
            value => return js::to_number(value),
        };
        let message = format!("is a {kind} and cannot be converted to a number.");
        Err(self.invalid(argument, &message))
    }

    /// An integer with that many bits, which has to be in their range.
    fn integer(&self, value: &Value, argument: &str, bits: u32) -> Completion<u32> {
        let most = f64::from(u32::MAX >> (32 - bits));
        let number = self.number(value, argument)?;
        if !number.is_finite() {
            return Err(self.invalid(argument, "is not a finite number."));
        }
        let whole = number.trunc();
        if whole < 0.0 || whole > most {
            let message = format!("is outside the expected range of 0 to {most}.");
            return Err(self.failure(argument, &message, "ERR_OUT_OF_RANGE"));
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "it was just checked"
        )]
        Ok(whole as u32)
    }

    /// An `unsigned long`, which starts from zero again when it's too large.
    pub(super) fn unsigned_long(&self, value: &Value, argument: &str) -> Completion<u32> {
        js::to_uint32(&self.number(value, argument)?.into())
    }

    /// The bytes of a buffer or a view of one.
    pub(super) fn bytes(&self, value: &Value, argument: &str) -> Completion<Vec<u8>> {
        let is_shared = |value: &Value| js::object_kind(value) == Some("SharedArrayBuffer");
        if let Some(bytes) = js::with_bytes(value, <[u8]>::to_vec)
            && !is_shared(value)
        {
            if is_shared(&js::get_v_at(value, js::site!("buffer"))?) {
                let message = "is a view on a SharedArrayBuffer, which is not allowed.";
                return Err(self.invalid(argument, message));
            }
            return Ok(bytes);
        }
        let message = "is not instance of ArrayBuffer, Buffer, TypedArray, or DataView.";
        Err(self.invalid(argument, message))
    }

    pub(super) fn key<'v>(&self, value: &'v Value, argument: &str) -> Completion<&'v WebKey> {
        js::host_data(value).ok_or_else(|| self.invalid(argument, "is not of type CryptoKey."))
    }

    fn not_one(&self, text: &str, name: &str, argument: &str) -> Throw {
        let message = format!("value '{text}' is not a valid enum value of type {name}.");
        self.failure(argument, &message, "ERR_INVALID_ARG_VALUE")
    }

    pub(super) fn format(&self, value: &Value, argument: &str) -> Completion<Format> {
        let text = js::to_string(value)?.to_string();
        let found = Format::ALL.into_iter().find(|(name, _)| *name == text);
        let found = found.ok_or_else(|| self.not_one(&text, "KeyFormat", argument))?;
        Ok(found.1)
    }

    fn sequence<T>(
        &self,
        value: &Value,
        argument: &str,
        convert: impl Fn(&Value, &str) -> Completion<T>,
    ) -> Completion<Vec<T>> {
        let is_iterable = value.as_object().is_some()
            && !js::get_v(value, &js::Symbol::iterator().into())?.is_nullish();
        if !is_iterable {
            return Err(self.invalid(argument, "can not be converted to sequence."));
        }
        let values = js::iterable_to_list(value, "value")?;
        let values = values.iter().enumerate();
        values
            .map(|(index, value)| convert(value, &format!("{argument}, index {index}")))
            .collect()
    }

    pub(super) fn usages(&self, value: &Value, argument: &str) -> Completion<Vec<&'static str>> {
        self.sequence(value, argument, |value, argument| {
            let text = js::to_string(value)?.to_string();
            known(&USAGES, &text).ok_or_else(|| self.not_one(&text, "KeyUsage", argument))
        })
    }

    fn check_dictionary(&self, value: &Value, argument: &str) -> Completion<()> {
        if value.is_nullish() || value.as_object().is_some() {
            return Ok(());
        }
        Err(self.invalid(argument, "can not be converted to a dictionary"))
    }

    pub(super) fn jwk(&self, value: &Value, argument: &str) -> Completion<Jwk> {
        const MEMBERS: [&str; 17] = [
            "alg", "crv", "d", "dp", "dq", "e", "ext", "k", "key_ops", "kty", "n", "p", "q", "qi",
            "use", "x", "y",
        ];
        self.check_dictionary(value, argument)?;
        let mut jwk = Jwk::default();
        if value.is_nullish() {
            return Ok(jwk);
        }
        for name in MEMBERS {
            let member = get(value, name)?;
            if member.is_undefined() {
                continue;
            }
            let argument = format!("'{name}' of 'JsonWebKey' ({argument})");
            match name {
                "ext" => jwk.is_extractable = Some(js::to_boolean(&member)),
                "key_ops" => {
                    let operations = self.sequence(&member, &argument, |value, argument| {
                        Ok(self.string(value, argument)?.to_string())
                    })?;
                    jwk.operations = Some(operations);
                }
                name => jwk.members.push((name, self.string(&member, &argument)?)),
            }
        }
        Ok(jwk)
    }
}

/// A JSON Web Key.
#[derive(Default)]
pub(super) struct Jwk {
    members: Vec<(&'static str, JsString)>,
    pub is_extractable: Option<bool>,
    pub operations: Option<Vec<String>>,
}

impl Jwk {
    pub(super) fn get(&self, name: &str) -> Option<JsString> {
        let found = self.members.iter().find(|(own, _)| *own == name);
        found.map(|(_, member)| member.clone())
    }
}

/// The key that was wrapped as JSON.
pub(super) fn parse_jwk(data: Vec<u8>) -> Completion<Jwk> {
    let parse = || {
        let text = String::from_utf8(data).ok()?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let json = js::host_global_at(js::site!("JSON")).ok()?;
        let parse = js::Method::member(&json, js::site!("parse")).ok()?;
        parse.call(&[text.into()], "JSON.parse").ok()
    };
    let jwk = parse().ok_or_else(|| failure("Invalid wrapped JWK key", "DataError"))?;
    Prefix::of_method("importKey").jwk(&jwk, "2nd argument")
}

/// What a key is given as.
pub(super) enum KeyData {
    Bytes(Vec<u8>),
    Jwk(Jwk),
}

/// An algorithm with the parameters it has.
#[derive(Default)]
pub(super) struct Normalized {
    pub name: &'static str,
    pub hash: Option<&'static str>,
    pub length: Option<u32>,
    /// The initialization vector, or the counter.
    pub iv: Vec<u8>,
    pub additional: Vec<u8>,
    /// In bits.
    pub tag_length: Option<u32>,
    pub salt: Vec<u8>,
    pub info: Vec<u8>,
    pub iterations: u32,
    #[cfg(feature = "web_keys")]
    pub curve: Option<&'static str>,
    #[cfg(feature = "web_keys")]
    pub modulus_length: u32,
    #[cfg(feature = "web_keys")]
    pub exponent: Vec<u8>,
    #[cfg(feature = "web_keys")]
    pub salt_length: u32,
    #[cfg(feature = "web_keys")]
    pub label: Vec<u8>,
    /// The key of the other side.
    #[cfg(feature = "web_keys")]
    pub public: Value,
}

/// A member of a dictionary being converted.
pub(super) struct Member<'m> {
    pub value: &'m Value,
    argument: String,
    prefix: &'m Prefix,
    /// All of the dictionary.
    #[cfg(feature = "web_keys")]
    pub whole: &'m Value,
}

impl Member<'_> {
    pub(super) fn bytes(&self) -> Completion<Vec<u8>> {
        self.prefix.bytes(self.value, &self.argument)
    }

    pub(super) fn long(&self) -> Completion<u32> {
        self.prefix.integer(self.value, &self.argument, 32)
    }

    fn octet(&self) -> Completion<u32> {
        self.prefix.integer(self.value, &self.argument, 8)
    }

    fn short(&self) -> Completion<u32> {
        self.prefix.integer(self.value, &self.argument, 16)
    }

    #[cfg(feature = "web_keys")]
    pub(super) fn string(&self) -> Completion<String> {
        Ok(self.prefix.string(self.value, &self.argument)?.to_string())
    }

    #[cfg(feature = "web_keys")]
    pub(super) fn key(&self) -> Completion<&WebKey> {
        self.prefix.key(self.value, &self.argument)
    }
}

type Read = fn(&Member<'_>, &mut Normalized) -> Completion<()>;

/// A parameter: its key, whether there has to be one, and what reads it.
pub(super) type Parameter = (&'static str, bool, Read);
/// The parameters of an algorithm in some operation, if it has any.
pub(super) type Parameters = Option<&'static Dictionary>;

/// The parameters of an algorithm: a name, and by key in the order of the alphabet.
pub(super) struct Dictionary {
    pub name: &'static str,
    pub members: &'static [Parameter],
}

/// The name is known already.
pub(super) const NAME: Parameter = ("name", true, |_, _| Ok(()));
/// What the hash is depends on all others, so [`normalize`] reads it.
pub(super) const HASH: Parameter = ("hash", true, |member, _| {
    member.prefix.identifier(member.value, &member.argument)?;
    Ok(())
});

fn check_block(bytes: Vec<u8>, name: &str) -> Completion<Vec<u8>> {
    if bytes.len() == 16 {
        return Ok(bytes);
    }
    let message = format!("{name} must contain exactly 16 bytes");
    Err(failure(&message, "OperationError"))
}

const AES_LENGTH: Parameter = ("length", true, |member, own| {
    let length = member.short()?;
    if !matches!(length, 128 | 192 | 256) {
        let message = "AES key length must be 128, 192, or 256 bits";
        return Err(failure(message, "OperationError"));
    }
    own.length = Some(length);
    Ok(())
});

const HMAC_LENGTH: Parameter = ("length", false, |member, own| {
    let length = member.long()?;
    if length == 0 {
        return Err(failure("Zero-length key is not supported", "DataError"));
    }
    if length % 8 != 0 {
        return Err(failure("Unsupported algorithm.length", "NotSupportedError"));
    }
    own.length = Some(length);
    Ok(())
});

const SALT: Parameter = ("salt", true, |member, own| {
    own.salt = member.bytes()?;
    Ok(())
});

const AES_CBC: Dictionary = Dictionary {
    name: "AesCbcParams",
    members: &[
        ("iv", true, |member, own| {
            own.iv = check_block(member.bytes()?, "algorithm.iv")?;
            Ok(())
        }),
        NAME,
    ],
};
const AES_CTR: Dictionary = Dictionary {
    name: "AesCtrParams",
    members: &[
        ("counter", true, |member, own| {
            own.iv = check_block(member.bytes()?, "algorithm.counter")?;
            Ok(())
        }),
        ("length", true, |member, own| {
            let length = member.octet()?;
            if !(1..=128).contains(&length) {
                let message = "AES-CTR algorithm.length must be between 1 and 128";
                return Err(failure(message, "OperationError"));
            }
            own.length = Some(length);
            Ok(())
        }),
        NAME,
    ],
};
const AES_GCM: Dictionary = Dictionary {
    name: "AesGcmParams",
    members: &[
        ("additionalData", false, |member, own| {
            own.additional = member.bytes()?;
            Ok(())
        }),
        ("iv", true, |member, own| {
            own.iv = member.bytes()?;
            Ok(())
        }),
        NAME,
        ("tagLength", false, |member, own| {
            let length = member.octet()?;
            if !matches!(length, 32 | 64 | 96 | 104 | 112 | 120 | 128) {
                let message = format!("{length} is not a valid AES-GCM tag length");
                return Err(failure(&message, "OperationError"));
            }
            own.tag_length = Some(length);
            Ok(())
        }),
    ],
};
const AES_DERIVED: Dictionary = Dictionary {
    name: "AesDerivedKeyParams",
    members: &[AES_LENGTH, NAME],
};
const AES_NEW: Dictionary = Dictionary {
    name: "AesKeyGenParams",
    members: &[AES_LENGTH, NAME],
};
const HKDF: Dictionary = Dictionary {
    name: "HkdfParams",
    members: &[
        HASH,
        ("info", true, |member, own| {
            own.info = member.bytes()?;
            Ok(())
        }),
        NAME,
        SALT,
    ],
};
const HMAC_IMPORT: Dictionary = Dictionary {
    name: "HmacImportParams",
    members: &[HASH, HMAC_LENGTH, NAME],
};
const HMAC_NEW: Dictionary = Dictionary {
    name: "HmacKeyGenParams",
    members: &[HASH, HMAC_LENGTH, NAME],
};
const PBKDF2: Dictionary = Dictionary {
    name: "Pbkdf2Params",
    members: &[
        HASH,
        ("iterations", true, |member, own| {
            own.iterations = member.long()?;
            if own.iterations == 0 {
                return Err(failure("iterations cannot be zero", "OperationError"));
            }
            Ok(())
        }),
        NAME,
        SALT,
    ],
};

/// The algorithms with a secret key.
const SYMMETRIC: [&str; 7] = [
    "AES-CBC", "AES-CTR", "AES-GCM", "AES-KW", "HKDF", "HMAC", "PBKDF2",
];

pub(super) fn is_symmetric(name: &str) -> bool {
    SYMMETRIC.contains(&name)
}

/// The parameters of an algorithm in an operation, if any, or nothing if it isn't for that.
fn parameters(name: &str, operation: &str) -> Option<Parameters> {
    #[cfg(feature = "web_keys")]
    if super::keys::is_known(name) {
        return super::keys::parameters(name, operation);
    }
    let is_aes = name.starts_with("AES");
    Some(match (operation, name) {
        ("generateKey", _) if is_aes => Some(&AES_NEW),
        ("generateKey", "HMAC") => Some(&HMAC_NEW),
        ("importKey" | "get key length", "HMAC") => Some(&HMAC_IMPORT),
        ("get key length", _) if is_aes => Some(&AES_DERIVED),
        ("importKey" | "get key length", _)
        | ("sign", "HMAC")
        | ("wrapKey" | "unwrapKey", "AES-KW") => None,
        ("deriveBits", "HKDF") => Some(&HKDF),
        ("deriveBits", "PBKDF2") => Some(&PBKDF2),
        ("encrypt", "AES-CBC") => Some(&AES_CBC),
        ("encrypt", "AES-CTR") => Some(&AES_CTR),
        ("encrypt", "AES-GCM") => Some(&AES_GCM),
        _ => return None,
    })
}

/// The name of a hash function that something says.
fn normalize_hash(given: &Value) -> Completion<&'static str> {
    let name = name_of(given)?;
    let found = HASHES.iter().find(|own| own.eq_ignore_ascii_case(&name));
    found.copied().ok_or_else(unrecognized)
}

fn unrecognized() -> Throw {
    failure("Unrecognized algorithm name", "NotSupportedError")
}

const CONTEXT: &str = "passed algorithm";

fn prefix() -> Prefix {
    Prefix("Failed to normalize algorithm".to_owned())
}

/// The name of an algorithm, which is all of it if it's a string.
fn name_of(given: &Value) -> Completion<String> {
    if let Value::String(name) = given {
        return Ok(name.to_string());
    }
    let prefix = prefix();
    let name = get(given, "name")?;
    if name.is_undefined() {
        return Err(missing(&prefix, "name", "Algorithm"));
    }
    let argument = format!("'name' of 'Algorithm' ({CONTEXT})");
    Ok(prefix.string(&name, &argument)?.to_string())
}

fn missing(prefix: &Prefix, key: &str, dictionary: &str) -> Throw {
    let message = format!(
        "can not be converted to '{dictionary}' because '{key}' is required in '{dictionary}'."
    );
    prefix.failure(CONTEXT, &message, "ERR_MISSING_OPTION")
}

/// Normalizes an algorithm (§18.4.4).
pub(super) fn normalize(given: &Value, operation: &str) -> Completion<Normalized> {
    if operation == "digest" {
        let name = normalize_hash(given)?;
        return Ok(Normalized {
            name,
            ..Normalized::default()
        });
    }
    let name = name_of(given)?;
    #[cfg(feature = "web_keys")]
    let others = super::keys::NAMES;
    #[cfg(not(feature = "web_keys"))]
    let others: [&str; 0] = [];
    let mut names = SYMMETRIC.into_iter().chain(others);
    let name = names.find(|own| own.eq_ignore_ascii_case(&name));
    let name = name.ok_or_else(unrecognized)?;
    let dictionary = parameters(name, operation).ok_or_else(unrecognized)?;
    let mut own = Normalized {
        name,
        ..Normalized::default()
    };
    let Some(dictionary) = dictionary else {
        return Ok(own);
    };
    let prefix = prefix();
    let as_object;
    let given = if given.as_object().is_some() {
        given
    } else {
        let object = Object::new();
        object.define_value("name", given.clone(), js::Attributes::ALL);
        as_object = Value::from(object);
        &as_object
    };
    let mut hash = None;
    for (key, is_required, read) in dictionary.members {
        let value = get(given, key)?;
        if value.is_undefined() {
            if *is_required {
                return Err(missing(&prefix, key, dictionary.name));
            }
            continue;
        }
        let member = Member {
            value: &value,
            argument: format!("'{key}' of '{}' ({CONTEXT})", dictionary.name),
            prefix: &prefix,
            #[cfg(feature = "web_keys")]
            whole: given,
        };
        read(&member, &mut own)?;
        if *key == "hash" {
            hash = Some(prefix.identifier(&value, "")?);
        }
    }
    own.hash = hash.as_ref().map(normalize_hash).transpose()?;
    Ok(own)
}

/// Wrapping a key can use an algorithm that is only for that, or any that encrypts.
pub(super) fn normalize_wrapping(given: &Value, operation: &str) -> Completion<Normalized> {
    normalize(given, operation).or_else(|_| normalize(given, "encrypt"))
}
