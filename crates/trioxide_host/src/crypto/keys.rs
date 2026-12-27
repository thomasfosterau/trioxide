//! `KeyObject`, and the kind that holds secret keys. The others are in `asymmetric`.

use std::{
    cell::{Cell, OnceCell},
    rc::Rc,
};

use subtle::ConstantTimeEq;
use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, Object, Symbol, Throw, Value,
};

use super::{
    common::{INT32, bytes_of, is_buffer, random, to_bytes},
    web_key::WebKey,
};
use crate::{
    buffer::{self, Encoding, decode},
    common::{get, needs_new, object},
    errors::{
        check_function, check_integer, check_object, check_string, invalid_type, invalid_value,
    },
    optional::provide_part,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyKind {
    Secret,
    Public,
    Private,
}

impl KeyKind {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Secret => "secret",
            Self::Public => "public",
            Self::Private => "private",
        }
    }

    pub(crate) fn named(name: &Value) -> Option<Self> {
        let Value::String(name) = name else {
            return None;
        };
        let kinds = [Self::Secret, Self::Public, Self::Private];
        kinds.into_iter().find(|kind| *name == *kind.name())
    }
}

/// What a `KeyObject` or a `CryptoKey` holds. A private key is in PKCS#8, and a public one in
/// `SubjectPublicKeyInfo`.
#[derive(Clone)]
pub(crate) struct Key {
    pub kind: KeyKind,
    pub bytes: Rc<[u8]>,
    /// What `asymmetric` read from the bytes, once it has.
    #[cfg(feature = "asymmetric")]
    pub read: Rc<OnceCell<crate::asymmetric::Read>>,
}

impl Key {
    pub(crate) fn new(kind: KeyKind, bytes: Vec<u8>) -> Self {
        Self {
            kind,
            bytes: bytes.into(),
            #[cfg(feature = "asymmetric")]
            read: Rc::default(),
        }
    }

    pub(crate) fn is_private(&self) -> bool {
        self.kind == KeyKind::Private
    }
}

type Create = fn(Key) -> Completion;

struct Classes {
    parent: (Object, Object),
    secret: Object,
}

thread_local! {
    static CLASSES: OnceCell<Classes> = const { OnceCell::new() };
    /// Makes a `KeyObject` of a key that isn't secret, if the program has these.
    static OTHERS: Cell<Option<Create>> = const { Cell::new(None) };
    /// What makes a key of Web Crypto of one, if the program has that.
    static TO_WEB: Cell<Option<js::Code>> = const { Cell::new(None) };
}

/// `toCryptoKey(algorithm, extractable, usages)`, for programs that name it.
pub(crate) fn to_crypto_key(call: &Call<'_>) -> Completion {
    let Some(convert) = TO_WEB.get() else {
        return crate::optional::required_part(&"subtle".into(), "toCryptoKey");
    };
    convert(call)
}

/// Sets what `toCryptoKey` does.
#[cfg(feature = "web_crypto")]
pub(crate) fn provide_to_web(convert: js::Code) {
    TO_WEB.set(Some(convert));
}

/// Sets what makes a `KeyObject` of a key that isn't secret.
#[cfg(feature = "asymmetric")]
pub(crate) fn provide_others(create: Create) {
    OTHERS.set(Some(create));
}

fn with_classes<T>(read: impl FnOnce(&Classes) -> T) -> Completion<T> {
    if CLASSES.with(|own| own.get().is_none()) {
        let made = make_classes()?;
        let _ = CLASSES.with(|own| own.set(made));
    }
    Ok(CLASSES.with(|own| read(own.get().expect("they were just made"))))
}

/// `KeyObject` and its prototype.
pub(crate) fn class() -> Completion<(Object, Object)> {
    with_classes(|classes| classes.parent.clone())
}

/// The class of one kind of keys, which only the library makes objects of.
pub(crate) fn define_kind(name: &str, parent: &Object) -> Completion<(Object, Object)> {
    js::native_class(name, 1, Some(parent), |_| {
        Err(js::type_error("Illegal constructor"))
    })
}

fn make_classes() -> Completion<Classes> {
    let (class, prototype) = js::native_class("KeyObject", 2, None, construct)?;
    class.define_methods(&[("from", 1, from)]);
    prototype.define_accessor(
        "type",
        |call| Ok(this(call.this)?.kind.name().into()),
        None,
        Attributes::CONFIGURABLE,
    );
    prototype.define_methods(&[("equals", 1, equals)]);
    let tag = Symbol::to_string_tag();
    prototype.define_value(tag, "KeyObject", Attributes::CONFIGURABLE);
    let steps = object([("name", "KeyObject".into())]);
    steps.define_functions(&[
        ("clone", 1, |call| Ok(call.argument(0))),
        ("send", 1, send),
        ("receive", 1, receive),
    ]);
    js::set_clone_steps(&prototype, steps.into());
    provide_part(
        "isKeyObject".into(),
        js::native_method("isKeyObject", 1, |call| {
            Ok(key_of(call.borrowed(0)).is_some().into())
        }),
    );

    let (_, secret) = define_kind("SecretKeyObject", &class)?;
    secret.define_accessor(
        "symmetricKeySize",
        |call| Ok(size_of(this(call.this)?).into()),
        None,
        Attributes::CONFIGURABLE,
    );
    secret.define_methods(&[("export", 1, export), ("toCryptoKey", 3, to_crypto_key)]);
    Ok(Classes {
        parent: (class, prototype),
        secret,
    })
}

#[expect(clippy::cast_precision_loss, reason = "no key is that long")]
fn size_of(key: &Key) -> f64 {
    key.bytes.len() as f64
}

pub(super) fn define(exports: &Object) -> Completion<()> {
    exports.define_value("KeyObject", class()?.0, Attributes::ALL);
    exports.define_functions(&[
        ("createSecretKey", 2, create_secret_key),
        ("generateKeySync", 2, |call| {
            create(generate(call.borrowed(0), call.borrowed(1))?)
        }),
        ("generateKey", 3, generate_key),
    ]);
    Ok(())
}

/// The key of a `KeyObject`, or nothing for any other value.
pub(crate) fn key_of(value: &Value) -> Option<&Key> {
    js::host_data(value)
}

/// The key of a `KeyObject` or a `CryptoKey`.
pub(crate) fn held(value: &Value) -> Option<&Key> {
    key_of(value).or_else(|| Some(&js::host_data::<WebKey>(value)?.key))
}

pub(crate) fn this(this: &Value) -> Completion<&Key> {
    key_of(this).ok_or_else(|| {
        js::type_error(
            "Cannot read private member #type from an object whose class did not declare it",
        )
    })
}

/// A new `KeyObject`.
pub(crate) fn create(key: Key) -> Completion {
    if key.kind == KeyKind::Secret {
        let prototype = with_classes(|classes| classes.secret.clone())?;
        return Ok(js::host_object(&prototype.into(), Box::new(key)).into());
    }
    if let Some(create) = OTHERS.get() {
        return create(key);
    }
    let api = format!("{} keys", key.kind.name());
    crate::optional::required_part(&"keyObject".into(), &api)
}

fn construct(call: &Call<'_>) -> Completion {
    needs_new(call, "KeyObject")?;
    let kind = call.borrowed(0);
    if KeyKind::named(kind).is_none() {
        return Err(invalid_value("type", kind, "is invalid"));
    }
    Err(invalid_type("handle", "of type object", call.borrowed(1)))
}

fn from(call: &Call<'_>) -> Completion {
    let value = call.borrowed(0);
    let Some(own) = js::host_data::<WebKey>(value) else {
        return Err(invalid_type("key", "an instance of CryptoKey", value));
    };
    create(own.key.clone())
}

fn equals(call: &Call<'_>) -> Completion {
    let other = call.borrowed(0);
    let Some(other) = key_of(other) else {
        let expected = "an instance of KeyObject";
        return Err(invalid_type("otherKeyObject", expected, other));
    };
    let own = this(call.this)?;
    Ok((own.kind == other.kind && bool::from(own.bytes.ct_eq(&other.bytes))).into())
}

fn send(call: &Call<'_>) -> Completion {
    let key = this(call.borrowed(0))?;
    let bytes = js::create_uint8_array(key.bytes.to_vec());
    let parts = [key.kind.name().into(), bytes.into()];
    Ok(js::create_array_from_list(parts).into())
}

fn receive(call: &Call<'_>) -> Completion {
    let parts = js::create_list_from_array_like(call.borrowed(0))?;
    let [kind, bytes] = parts.as_slice() else {
        return Ok(Value::Undefined);
    };
    let kind = KeyKind::named(kind).unwrap_or(KeyKind::Secret);
    create(Key::new(kind, bytes_of(bytes).unwrap_or_default()))
}

/// The part of a secret key in a JSON Web Key.
pub(crate) fn to_url(bytes: &[u8]) -> Value {
    decode(bytes, Encoding::Base64Url).into()
}

/// `export(options)` of a secret key.
fn export(call: &Call<'_>) -> Completion {
    let key = this(call.this)?;
    let options = call.borrowed(0);
    if !options.is_undefined() {
        check_object(options, "options")?;
        let format = get(options, "format")?;
        match &format {
            Value::Undefined => {}
            Value::String(name) if *name == *"buffer" => {}
            Value::String(name) if *name == *"jwk" => {
                let jwk = object([("kty", "oct".into()), ("k", to_url(&key.bytes))]);
                return Ok(jwk.into());
            }
            format => {
                let reason = "must be one of: undefined, 'buffer', 'jwk'";
                return Err(invalid_value("options.format", format, reason));
            }
        }
    }
    Ok(buffer::create(key.bytes.to_vec()))
}

pub(crate) const VIEWS: &str = "ArrayBuffer, Buffer, TypedArray, or DataView";
pub(crate) const KEYS: &str = "ArrayBuffer, Buffer, TypedArray, DataView, KeyObject, or CryptoKey";

/// Whether a value is text or has bytes.
pub(crate) fn is_bytes(value: &Value) -> bool {
    matches!(value, Value::String(_)) || is_buffer(value)
}

/// `ERR_CRYPTO_INVALID_KEY_OBJECT_TYPE`.
#[cold]
pub(crate) fn invalid_key_kind(kind: KeyKind, expected: &str) -> Throw {
    let message = format!(
        "Invalid key object type {}, expected {expected}.",
        kind.name()
    );
    let code = "ERR_CRYPTO_INVALID_KEY_OBJECT_TYPE";
    js::coded_error(ErrorKind::Type, code, &message)
}

/// The bytes of whatever can be the key of an HMAC or a cipher.
pub(crate) fn secret_bytes(key: &Value, encoding: &Value) -> Completion<Vec<u8>> {
    if let Some(own) = held(key) {
        if own.kind != KeyKind::Secret {
            return Err(invalid_key_kind(own.kind, "secret"));
        }
        return Ok(own.bytes.to_vec());
    }
    if !is_bytes(key) {
        let expected = format!("of type string or an instance of {KEYS}");
        return Err(invalid_type("key", &expected, key));
    }
    to_bytes(key, "key", encoding)
}

fn create_secret_key(call: &Call<'_>) -> Completion {
    let key = call.borrowed(0);
    if !is_bytes(key) {
        // Node leaves out that it can be a string.
        let expected = format!("an instance of {VIEWS}");
        return Err(invalid_type("key", &expected, key));
    }
    let bytes = to_bytes(key, "key", call.borrowed(1))?;
    create(Key::new(KeyKind::Secret, bytes))
}

fn generate(kind: &Value, options: &Value) -> Completion<Key> {
    let name = check_string(kind, "type")?;
    check_object(options, "options")?;
    let length = get(options, "length")?;
    let bits = if *name == *"hmac" {
        check_integer(&length, "options.length", 8.0, INT32)?
    } else if *name == *"aes" {
        match &length {
            Value::Number(bits) if [128.0, 192.0, 256.0].contains(&bits.get()) => bits.get(),
            length => {
                let reason = "must be one of: 128, 192, 256";
                return Err(invalid_value("options.length", length, reason));
            }
        }
    } else {
        return Err(invalid_value("type", kind, "must be a supported key type"));
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it was just checked"
    )]
    let bytes = random(bits as usize / 8);
    Ok(Key::new(KeyKind::Secret, bytes))
}

fn generate_key(call: &Call<'_>) -> Completion {
    let (options, callback) = match call.borrowed(1) {
        options if options.as_callable().is_some() => (&Value::Undefined, options),
        options => (options, call.borrowed(2)),
    };
    check_function(callback, "callback")?;
    let key = create(generate(call.borrowed(0), options)?)?;
    let callback = callback.clone();
    // The first argument isn't `null`, as it is of other functions.
    js::queue_event(js::bind_task("KEYGENREQUEST", move || {
        js::call(&callback, &Value::Undefined, &[Value::Undefined, key])
    }));
    Ok(Value::Undefined)
}
