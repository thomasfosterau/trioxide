//! The encodings of keys: PEM and DER, what options say about them, and what arguments can be
//! keys.

use trioxide_ecma::{self as js, Call, Completion, ErrorKind, Throw, Value};

use super::{jwk, option};
use crate::{
    asymmetric::{Form, Private, encrypt, export, import},
    buffer::{self, Encoding as TextEncoding, decode, encode},
    common::{get, object},
    crypto::{
        ciphers::{Cipher, Mode},
        common::{crypto_error, openssl_error, plain_error, random, to_bytes},
        digests::Algorithm,
        keys::{self, KEYS, Key, KeyKind, VIEWS, held, invalid_key_kind, is_bytes},
    },
    errors::{check_object, invalid_type, invalid_value},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Pem,
    Der,
    Jwk,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Type {
    Pkcs1,
    Pkcs8,
    Sec1,
    Spki,
}

impl Type {
    fn form(self) -> Form {
        match self {
            Self::Pkcs1 => Form::Pkcs1,
            Self::Sec1 => Form::Sec1,
            Self::Pkcs8 | Self::Spki => Form::Any,
        }
    }

    /// Its name, and the only kind of keys that it holds.
    fn single(self) -> Option<(&'static str, &'static str, &'static str)> {
        match self {
            Self::Pkcs1 => Some(("pkcs1", "rsa", "RSA")),
            Self::Sec1 => Some(("sec1", "ec", "EC")),
            Self::Pkcs8 | Self::Spki => None,
        }
    }
}

/// What options say about how a key is encoded.
pub(super) struct Encoding {
    format: Format,
    kind: Option<Type>,
    cipher: Option<String>,
    passphrase: Option<Vec<u8>>,
}

fn incompatible(kind: &str, message: &str) -> Throw {
    let message = format!("The selected key encoding {kind} {message}.");
    crypto_error("INCOMPATIBLE_KEY_OPTIONS", &message)
}

impl Encoding {
    /// Checks the options for a key that is `is_public` or for one that can be either. Without
    /// the kind of the key (`rsa`) they are for reading one. `within` is the option that they
    /// are in.
    pub(super) fn of(
        options: &Value,
        key: Option<&str>,
        is_public: Option<bool>,
        within: Option<&str>,
    ) -> Completion<Self> {
        check_object(options, "options")?;
        let invalid = |name: &str, value: &Value| {
            let within = within.map_or(String::new(), |within| format!("{within}."));
            invalid_value(&format!("options.{within}{name}"), value, "is invalid")
        };
        let given = get(options, "format")?;
        let format = match &given {
            Value::Undefined if key.is_none() => Format::Pem,
            Value::String(name) if *name == *"pem" => Format::Pem,
            Value::String(name) if *name == *"der" => Format::Der,
            Value::String(name) if *name == *"jwk" => Format::Jwk,
            given => return Err(invalid("format", given)),
        };
        let given = get(options, "type")?;
        let mut kind = None;
        if !given.is_undefined()
            || ((key.is_some() || format == Format::Der) && format != Format::Jwk)
        {
            let known = match &given {
                Value::String(name) if *name == *"pkcs1" => Some(Type::Pkcs1),
                Value::String(name) if *name == *"spki" && is_public != Some(false) => {
                    Some(Type::Spki)
                }
                Value::String(name) if *name == *"pkcs8" && is_public != Some(true) => {
                    Some(Type::Pkcs8)
                }
                Value::String(name) if *name == *"sec1" && is_public != Some(true) => {
                    Some(Type::Sec1)
                }
                _ => None,
            };
            let known = known.ok_or_else(|| invalid("type", &given))?;
            if let (Some((name, own, shown)), Some(key)) = (known.single(), key)
                && own != key
            {
                let message = format!("can only be used for {shown} keys");
                return Err(incompatible(name, &message));
            }
            kind = Some(known);
        }
        let mut encoding = Self {
            format,
            kind,
            cipher: None,
            passphrase: None,
        };
        if is_public == Some(true) {
            return Ok(encoding);
        }
        let cipher = get(options, "cipher")?;
        let passphrase = get(options, "passphrase")?;
        if key.is_some() {
            if let Value::String(name) = &cipher {
                if format == Format::Der
                    && let Some((kind, ..)) = kind.and_then(Type::single)
                {
                    return Err(incompatible(kind, "does not support encryption"));
                }
                encoding.cipher = Some(name.to_string());
            } else if !cipher.is_nullish() || !passphrase.is_undefined() {
                return Err(invalid("cipher", &cipher));
            }
        }
        let needs_passphrase = match key {
            None => !passphrase.is_undefined(),
            Some(_) => encoding.cipher.is_some(),
        };
        if needs_passphrase && !is_bytes(&passphrase) {
            return Err(invalid("passphrase", &passphrase));
        }
        if !passphrase.is_undefined() {
            let bytes = to_bytes(&passphrase, "key.passphrase", &get(options, "encoding")?)?;
            encoding.passphrase = Some(bytes);
        }
        Ok(encoding)
    }

    /// A key in this encoding.
    pub(super) fn show(&self, key: &Key) -> Completion {
        let kind = match (self.format, self.kind) {
            (Format::Jwk, _) | (_, None) => {
                let shown = object([]);
                for (name, value) in jwk::members(key)? {
                    shown.define_value(name, value, js::Attributes::ALL);
                }
                return Ok(shown.into());
            }
            (_, Some(kind)) => kind,
        };
        let mut bytes = export(kind.form(), key).unwrap_or_default();
        let mut label = match (kind, key.is_private()) {
            (Type::Pkcs1, true) => "RSA PRIVATE KEY",
            (Type::Pkcs1, false) => "RSA PUBLIC KEY",
            (Type::Sec1, _) => "EC PRIVATE KEY",
            (_, true) => "PRIVATE KEY",
            (_, false) => "PUBLIC KEY",
        };
        if let Some(cipher) = &self.cipher {
            let bits = cipher_bits(cipher)
                .ok_or_else(|| crypto_error("UNKNOWN_CIPHER", "Unknown cipher"))?;
            let passphrase = self.passphrase.as_deref().unwrap_or_default();
            if kind != Type::Pkcs8 {
                return Ok(encrypted_pem(label, &bytes, bits, passphrase));
            }
            bytes = encrypt(&bytes, bits, passphrase).unwrap_or_default();
            label = "ENCRYPTED PRIVATE KEY";
        }
        Ok(if self.format == Format::Pem {
            to_pem(label, &bytes, "").into()
        } else {
            buffer::create(bytes)
        })
    }
}

/// The bits of the key of AES in CBC mode, which is all that keys are encrypted with.
fn cipher_bits(name: &str) -> Option<u32> {
    let name = name.to_ascii_lowercase();
    let bits = match name.strip_suffix("-cbc") {
        Some(name) => {
            let name = name.strip_prefix("id-").unwrap_or(name);
            let bits = name.strip_prefix("aes")?;
            bits.strip_prefix('-').unwrap_or(bits)
        }
        None => name.strip_prefix("aes")?,
    };
    ["128", "192", "256"]
        .contains(&bits)
        .then(|| bits.parse().ok())?
}

/// Bytes in PEM, in lines of 64 characters.
pub(crate) fn to_pem(label: &str, bytes: &[u8], header: &str) -> String {
    let text = decode(bytes, TextEncoding::Base64).to_string();
    let mut pem = format!("-----BEGIN {label}-----\n{header}");
    for line in text.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(line).unwrap_or_default());
        pem.push('\n');
    }
    pem.push_str("-----END ");
    pem.push_str(label);
    pem.push_str("-----\n");
    pem
}

/// The key that PEM makes of a passphrase, for which it only has MD5.
fn pem_key(passphrase: &[u8], iv: &[u8], bits: u32) -> Vec<u8> {
    let length = bits as usize / 8;
    let mut key = Vec::new();
    let mut block = Vec::new();
    while key.len() < length {
        let mut hash = Algorithm::Md5.hash();
        for part in [&block, passphrase, &iv[..8]] {
            hash.update(part);
        }
        block = hash.finish(16);
        key.extend_from_slice(&block);
    }
    key.truncate(length);
    key
}

/// What AES makes of all of some bytes, or nothing if a key is wrong.
fn with_aes(
    bytes: &[u8],
    passphrase: &[u8],
    iv: &[u8],
    bits: u32,
    encrypts: bool,
) -> Option<Vec<u8>> {
    let key = pem_key(passphrase, iv, bits);
    let mut cipher = Cipher::new(Mode::Cbc, &key, iv, encrypts)?;
    let mut output = cipher.update(bytes).ok()?;
    output.extend(cipher.finish().ok()?);
    Some(output)
}

/// PEM that itself is encrypted, rather than the key in it.
fn encrypted_pem(label: &str, bytes: &[u8], bits: u32, passphrase: &[u8]) -> Value {
    let iv = random(16);
    let digits = decode(&iv, TextEncoding::Hex).to_string().to_uppercase();
    let header = format!("Proc-Type: 4,ENCRYPTED\nDEK-Info: AES-{bits}-CBC,{digits}\n\n");
    let encrypted = with_aes(bytes, passphrase, &iv, bits, true).unwrap_or_default();
    to_pem(label, &encrypted, &header).into()
}

fn bad_decrypt() -> Throw {
    openssl_error("1C800064", "Provider routines", "bad decrypt")
}

fn interrupted() -> Throw {
    let library = "common libcrypto routines";
    openssl_error("07880109", library, "interrupted or cancelled")
}

fn unsupported() -> Throw {
    openssl_error("1E08010C", "DECODER routines", "unsupported")
}

fn from_base64(text: &str) -> Vec<u8> {
    encode(&text.into(), TextEncoding::Base64)
}

/// The bytes in encrypted PEM.
fn decrypt_pem(body: &str, passphrase: Option<&[u8]>) -> Completion<Vec<u8>> {
    let error = |number, reason| openssl_error(number, "PEM routines", reason);
    let found = body.split_once("DEK-Info:");
    let found = found.and_then(|(_, rest)| rest.trim_start_matches(' ').split_once('\n'));
    let (about, data) = found.unwrap_or_default();
    let about = about.strip_suffix('\r').unwrap_or(about);
    let (name, digits) = about.split_once(',').unwrap_or((about, ""));
    let bits = match name {
        "AES-128-CBC" => 128,
        "AES-192-CBC" => 192,
        "AES-256-CBC" => 256,
        _ => return Err(error("04800072", "unsupported encryption")),
    };
    if digits.len() != 32 || !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return Err(error("04800067", "bad iv chars"));
    }
    let passphrase = passphrase.ok_or_else(interrupted)?;
    let iv = encode(&digits.into(), TextEncoding::Hex);
    let bytes = with_aes(&from_base64(data), passphrase, &iv, bits, false);
    bytes.ok_or_else(bad_decrypt)
}

/// The labels and the contents in PEM.
pub(crate) fn sections(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = text;
    std::iter::from_fn(move || {
        loop {
            let (_, start) = rest.split_once("-----BEGIN ")?;
            rest = start;
            let Some((label, body)) = start.split_once("-----") else {
                continue;
            };
            let is_label =
                |byte: u8| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b' ';
            if label.is_empty() || !label.bytes().all(is_label) {
                continue;
            }
            if let Some((body, after)) = body.split_once(&format!("-----END {label}-----")) {
                rest = after;
                return Some((label, body));
            }
        }
    })
}

/// Reads the first key in PEM, which has to be private if `wants_private`.
fn from_pem(data: &[u8], passphrase: Option<&[u8]>, wants_private: bool) -> Completion<Key> {
    let text: String = data.iter().copied().map(char::from).collect();
    for (label, body) in sections(&text) {
        let (form, kind) = match label {
            "PRIVATE KEY" | "ENCRYPTED PRIVATE KEY" => (Form::Any, KeyKind::Private),
            "RSA PRIVATE KEY" => (Form::Pkcs1, KeyKind::Private),
            "EC PRIVATE KEY" => (Form::Sec1, KeyKind::Private),
            "DSA PRIVATE KEY" => (Form::Dsa, KeyKind::Private),
            "PUBLIC KEY" | "CERTIFICATE" => (Form::Any, KeyKind::Public),
            "RSA PUBLIC KEY" => (Form::Pkcs1, KeyKind::Public),
            _ => continue,
        };
        if wants_private && kind == KeyKind::Public {
            continue;
        }
        let mut bytes = if body.contains("ENCRYPTED") {
            decrypt_pem(body, passphrase)?
        } else {
            from_base64(body)
        };
        if label.starts_with("ENCRYPTED") {
            let passphrase = passphrase.ok_or_else(interrupted)?;
            bytes = Private::decrypt(&bytes, passphrase).ok_or_else(bad_decrypt)?;
        } else if label == "CERTIFICATE" {
            bytes = crate::x509::key_in(&bytes).ok_or_else(unsupported)?;
        }
        return import(form, kind, &bytes).ok_or_else(unsupported);
    }
    Err(unsupported())
}

/// An encrypted key starts with an algorithm, and any other with a version.
fn is_encrypted(data: &[u8]) -> bool {
    let length = match data.get(1) {
        Some(&length) if length >= 0x80 => usize::from(length & 0x7f),
        _ => 0,
    };
    data.first() == Some(&0x30) && data.get(2 + length) == Some(&0x30)
}

/// What is wrong with a private key.
fn problem_of(data: &[u8], kind: Type) -> Throw {
    let library = "asn1 encoding routines";
    let has_header = match data {
        [] => return plain_error("Failed to read private key"),
        [_, length, rest @ ..] if *length < 0x80 => rest.len() >= usize::from(*length),
        [_, length, rest @ ..] => {
            let size = usize::from(length & 0x7f);
            let digits = rest.get(..size.min(size_of::<usize>()));
            let length = digits.map(|digits| {
                let digits = digits.iter();
                digits.fold(0, |length, digit| length << 8 | usize::from(*digit))
            });
            length.is_some_and(|length| rest.len() - size >= length)
        }
        [_] => false,
    };
    if !has_header {
        return openssl_error("0680008E", library, "not enough data");
    }
    match kind {
        Type::Pkcs8 if data[0] == 0x30 => openssl_error("06800079", library, "field missing"),
        Type::Pkcs8 => openssl_error("068000A8", library, "wrong tag"),
        _ => unsupported(),
    }
}

fn from_der(
    data: &[u8],
    kind: Type,
    passphrase: Option<&[u8]>,
    wants_private: bool,
) -> Completion<Key> {
    let failed = || plain_error("Failed to read asymmetric key");
    if kind == Type::Spki || (kind == Type::Pkcs1 && !wants_private) {
        if let Some(key) = import(kind.form(), KeyKind::Public, data) {
            return Ok(key);
        }
        if kind == Type::Spki {
            return Err(failed());
        }
    }
    let mut key = import(kind.form(), KeyKind::Private, data);
    if key.is_none() && kind == Type::Pkcs8 && is_encrypted(data) {
        let Some(passphrase) = passphrase else {
            return Err(js::coded_error(
                ErrorKind::Type,
                "ERR_MISSING_PASSPHRASE",
                "Passphrase required for encrypted key",
            ));
        };
        let bytes = Private::decrypt(data, passphrase).ok_or_else(bad_decrypt)?;
        key = import(Form::Any, KeyKind::Private, &bytes);
    }
    match key {
        Some(key) => Ok(key),
        None if wants_private => Err(problem_of(data, kind)),
        None => Err(failed()),
    }
}

/// The private key that something is, or a public one unless `wants_private`. A key that is to be
/// created can't be one already, unless it's a public one of a private one.
pub(super) fn prepare(value: &Value, wants_private: bool, creates: bool) -> Completion<Key> {
    let makes_private = creates && wants_private;
    let expected = || {
        let kinds = if makes_private { VIEWS } else { KEYS };
        format!("of type string or an instance of {kinds}")
    };
    let is_object =
        value.as_object().is_some() && value.as_callable().is_none() && !is_bytes(value);
    let is_wrapped = is_object && held(value).is_none();
    let wrapped = if is_wrapped {
        get(value, "key")?
    } else {
        Value::Undefined
    };
    let key = if is_wrapped { &wrapped } else { value };
    if let Some(own) = held(key) {
        if makes_private {
            return Err(invalid_type("key", &expected(), key));
        }
        if own.is_private() {
            return Ok(own.clone());
        }
        if wants_private || creates {
            return Err(invalid_key_kind(own.kind, "private"));
        }
        if own.kind != KeyKind::Public {
            return Err(invalid_key_kind(own.kind, "private or public"));
        }
        return Ok(own.clone());
    }
    if !is_object && !is_bytes(value) {
        return Err(invalid_type("key", &expected(), value));
    }
    if is_wrapped && matches!(get(value, "format")?, Value::String(name) if name == *"jwk") {
        check_object(key, "key.key")?;
        return jwk::read(key, wants_private);
    }
    if !is_bytes(key) {
        return Err(invalid_type("key.key", &expected(), key));
    }
    if !is_wrapped {
        let data = to_bytes(key, "key", &Value::Undefined)?;
        return from_pem(&data, None, wants_private);
    }
    let data = to_bytes(key, "key", &get(value, "encoding")?)?;
    let options = Encoding::of(value, None, wants_private.then_some(false), None)?;
    let passphrase = options.passphrase.as_deref();
    match options.kind {
        Some(kind) if options.format == Format::Der => {
            from_der(&data, kind, passphrase, wants_private)
        }
        _ => from_pem(&data, passphrase, wants_private),
    }
}

/// The private key that an argument has.
pub(super) fn private_key_of(value: &Value) -> Completion<Key> {
    prepare(value, true, false)
}

/// The public key that an argument has, or has a private key of.
pub(super) fn public_key_of(value: &Value) -> Completion<Key> {
    prepare(value, false, false)
}

fn show(call: &Call<'_>, is_public: bool) -> Completion {
    let key = keys::this(call.this)?;
    let options = call.borrowed(0);
    if matches!(option(options, "format")?, Value::String(name) if name == *"jwk") {
        if !is_public && !get(options, "passphrase")?.is_undefined() {
            return Err(incompatible("jwk", "does not support encryption"));
        }
        let encoding = Encoding {
            format: Format::Jwk,
            kind: None,
            cipher: None,
            passphrase: None,
        };
        return encoding.show(key);
    }
    let public = super::public_of(key)?;
    Encoding::of(options, Some(public.name()), Some(is_public), None)?.show(key)
}

pub(super) fn export_public(call: &Call<'_>) -> Completion {
    show(call, true)
}

pub(super) fn export_private(call: &Call<'_>) -> Completion {
    show(call, false)
}
