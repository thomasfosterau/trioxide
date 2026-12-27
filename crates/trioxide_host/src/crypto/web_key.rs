//! `CryptoKey`, whose bytes only the library sees.

use std::cell::OnceCell;

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Symbol, Value};

use super::{
    common::{bytes_of, names},
    keys::{Key, KeyKind},
};
use crate::{
    common::{get, illegal_constructor, invalid_this, name_interface, object, show_as},
    optional::provide_part,
};

/// The algorithms that keys of Web Crypto can be for.
pub(crate) const NAMES: [&str; 16] = [
    "AES-CBC",
    "AES-CTR",
    "AES-GCM",
    "AES-KW",
    "HKDF",
    "HMAC",
    "PBKDF2",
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
pub(crate) const HASHES: [&str; 4] = ["SHA-1", "SHA-256", "SHA-384", "SHA-512"];
pub(crate) const CURVES: [&str; 3] = ["P-256", "P-384", "P-521"];
pub(crate) const USAGES: [&str; 8] = [
    "encrypt",
    "decrypt",
    "sign",
    "verify",
    "deriveKey",
    "deriveBits",
    "wrapKey",
    "unwrapKey",
];

/// The one of these names that text is.
pub(crate) fn known(names: &[&'static str], text: &str) -> Option<&'static str> {
    names.iter().find(|name| **name == text).copied()
}

/// What the algorithm of a key says besides its name.
#[derive(Clone)]
pub(crate) enum Details {
    None,
    Length(u32),
    /// Keys that are generated show the length first.
    Hmac {
        length: u32,
        hash: &'static str,
        is_generated: bool,
    },
    Rsa {
        length: f64,
        exponent: Vec<u8>,
        hash: &'static str,
    },
    Curve(&'static str),
}

pub(crate) struct WebKey {
    pub key: Key,
    pub is_extractable: bool,
    pub name: &'static str,
    pub details: Details,
    pub usages: Vec<&'static str>,
    /// The objects of `algorithm` and `usages`.
    pub shown: OnceCell<[Object; 2]>,
}

impl WebKey {
    /// The name of the hash function that the key is for.
    pub(crate) fn hash(&self) -> Option<&'static str> {
        match self.details {
            Details::Hmac { hash, .. } | Details::Rsa { hash, .. } => Some(hash),
            _ => None,
        }
    }

    pub(crate) fn curve(&self) -> Option<&'static str> {
        match self.details {
            Details::Curve(curve) => Some(curve),
            _ => None,
        }
    }

    fn shown(&self) -> &[Object; 2] {
        self.shown.get_or_init(|| {
            let algorithm = object([("name", self.name.into())]);
            let add = |name: &str, value: Value| {
                algorithm.define_value(name, value, Attributes::ALL);
            };
            let hash = |name: &str| object([("name", name.into())]).into();
            match &self.details {
                Details::None => {}
                Details::Length(length) => add("length", (*length).into()),
                Details::Hmac {
                    length,
                    hash: own,
                    is_generated: true,
                } => {
                    add("length", (*length).into());
                    add("hash", hash(own));
                }
                Details::Hmac {
                    length, hash: own, ..
                } => {
                    add("hash", hash(own));
                    add("length", (*length).into());
                }
                Details::Rsa {
                    length,
                    exponent,
                    hash: own,
                } => {
                    add("modulusLength", (*length).into());
                    let exponent = js::create_uint8_array(exponent.clone());
                    add("publicExponent", exponent.into());
                    add("hash", hash(own));
                }
                Details::Curve(curve) => add("namedCurve", (*curve).into()),
            }
            let usages = names(&self.usages);
            [algorithm, usages.as_object().cloned().unwrap_or_default()]
        })
    }

    /// The list that `usages` is.
    #[cfg(feature = "web_crypto")]
    pub(crate) fn shown_usages(&self) -> Value {
        (&self.shown()[1]).into()
    }

    pub(crate) fn create(self) -> Completion {
        let prototype = class()?.1;
        Ok(js::host_object(&prototype.into(), Box::new(self)).into())
    }
}

fn this(this: &Value) -> Completion<&WebKey> {
    js::host_data(this).ok_or_else(|| invalid_this("CryptoKey"))
}

/// `CryptoKey` and its prototype.
pub(crate) fn class() -> Completion<(Object, Object)> {
    thread_local! {
        static CLASS: OnceCell<(Object, Object)> = const { OnceCell::new() };
    }
    if let Some(own) = CLASS.with(|own| own.get().cloned()) {
        return Ok(own);
    }
    let made = js::native_class("CryptoKey", 0, None, |_| Err(illegal_constructor()))?;
    let prototype = &made.1;
    let accessors: [(&str, js::Code); 4] = [
        ("type", |call| Ok(this(call.this)?.key.kind.name().into())),
        ("extractable", |call| {
            Ok(this(call.this)?.is_extractable.into())
        }),
        (
            "algorithm",
            |call| Ok((&this(call.this)?.shown()[0]).into()),
        ),
        ("usages", |call| Ok((&this(call.this)?.shown()[1]).into())),
    ];
    for (name, get) in accessors {
        prototype.define_accessor(name, get, None, Attributes::ALL);
    }
    prototype.define_symbol_method(custom(), 3, show);
    name_interface(prototype, "CryptoKey");
    // Keys never change, so nothing can tell a copy from the key.
    let steps = object([("name", "CryptoKey".into())]);
    steps.define_functions(&[
        ("clone", 1, |call| Ok(call.argument(0))),
        ("send", 1, send),
        ("receive", 1, receive),
    ]);
    js::set_clone_steps(prototype, steps.into());
    provide_part(
        "isCryptoKey".into(),
        js::native_method("isCryptoKey", 1, |call| {
            Ok(js::host_data::<WebKey>(call.borrowed(0)).is_some().into())
        }),
    );
    Ok(CLASS.with(|own| own.get_or_init(|| made).clone()))
}

fn show(call: &Call<'_>) -> Completion {
    if js::to_number(call.borrowed(0))? < 0.0 {
        return Ok(call.this.clone());
    }
    let own = this(call.this)?;
    let [algorithm, usages] = own.shown();
    let properties = object([
        ("type", own.key.kind.name().into()),
        ("extractable", own.is_extractable.into()),
        ("algorithm", algorithm.into()),
        ("usages", usages.into()),
    ]);
    show_as("CryptoKey", &properties, call)
}

fn send(call: &Call<'_>) -> Completion {
    let own = this(call.borrowed(0))?;
    let [algorithm, usages] = own.shown();
    let sent = object([
        ("type", own.key.kind.name().into()),
        ("extractable", own.is_extractable.into()),
        ("algorithm", algorithm.into()),
        ("usages", usages.into()),
        ("key", js::create_uint8_array(own.key.bytes.to_vec()).into()),
    ]);
    Ok(sent.into())
}

fn receive(call: &Call<'_>) -> Completion {
    let sent = call.borrowed(0);
    let algorithm = get(sent, "algorithm")?;
    let text = |value: &Value, name: &str| Ok(js::to_string(&get(value, name)?)?.to_string());
    let hash = || {
        let hash = get(&algorithm, "hash")?;
        Completion::Ok(known(&HASHES, &text(&hash, "name")?).unwrap_or("SHA-1"))
    };
    let length = || js::to_uint32(&get(&algorithm, "length")?);
    let name: String = text(&algorithm, "name")?;
    let details = if name == "HMAC" {
        Details::Hmac {
            length: length()?,
            hash: hash()?,
            is_generated: false,
        }
    } else if name.starts_with("AES") {
        Details::Length(length()?)
    } else if name.starts_with("RSA") {
        Details::Rsa {
            length: js::to_number(&get(&algorithm, "modulusLength")?)?,
            exponent: bytes_of(&get(&algorithm, "publicExponent")?).unwrap_or_default(),
            hash: hash()?,
        }
    } else if name.starts_with("EC") {
        let curve: String = text(&algorithm, "namedCurve")?;
        Details::Curve(known(&CURVES, &curve).unwrap_or("P-256"))
    } else {
        Details::None
    };
    let mut usages = Vec::new();
    for usage in js::create_list_from_array_like(&get(sent, "usages")?)? {
        usages.extend(known(&USAGES, &js::to_string(&usage)?.to_string()));
    }
    let kind = KeyKind::named(&get(sent, "type")?).unwrap_or(KeyKind::Secret);
    WebKey {
        key: Key::new(kind, bytes_of(&get(sent, "key")?).unwrap_or_default()),
        is_extractable: js::to_boolean(&get(sent, "extractable")?),
        name: known(&NAMES, &name).unwrap_or_default(),
        details,
        usages,
        shown: OnceCell::new(),
    }
    .create()
}

/// The symbol by which `util.inspect` finds the method that shows an object.
pub(crate) fn custom() -> Symbol {
    js::shared_symbol("nodejs.util.inspect.custom")
}
