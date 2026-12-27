//! `Cipheriv` and `Decipheriv`: AES with ECB, CBC, CTR and GCM, and ChaCha20-Poly1305.

use std::cell::{OnceCell, RefCell};

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Throw, Value};

use super::{
    ciphers::{self, Mode, Problem},
    common::{
        INT32, call_back, crypto_error, invalid_state, names, openssl_error, plain_error, push,
        start_stream, stream_class, string_option, to_bytes, with_chunk,
    },
    keys::secret_bytes,
};
use crate::{
    buffer::{self, checked_encoding},
    common::{get, object},
    errors::{check_integer, check_object, check_string, invalid_type, invalid_value},
    string_decoder::Decoder,
};

/// What is known about a cipher.
#[derive(Clone, Copy)]
struct Info {
    mode: Mode,
    name: &'static str,
    /// OpenSSL's number.
    nid: f64,
    /// How many bytes the key has.
    key: usize,
}

impl Info {
    fn mode_name(self) -> &'static str {
        match self.mode {
            Mode::Ecb => "ecb",
            Mode::Cbc => "cbc",
            Mode::Ctr => "ctr",
            Mode::Gcm => "gcm",
            Mode::ChaCha20Poly1305 => "stream",
        }
    }

    /// How many bytes the initialization vector has, if it isn't another one.
    fn iv(self) -> usize {
        match self.mode {
            Mode::Ecb => 0,
            Mode::Cbc | Mode::Ctr => 16,
            Mode::Gcm | Mode::ChaCha20Poly1305 => 12,
        }
    }

    fn block(self) -> Option<i32> {
        match self.mode {
            Mode::Ecb | Mode::Cbc => Some(16),
            Mode::Ctr | Mode::Gcm => Some(1),
            Mode::ChaCha20Poly1305 => None,
        }
    }
}

/// The names of all ciphers in order, several of which stand for the same one, with its number
/// and the bytes of its key.
const CIPHERS: [(&str, Mode, &str, f64, usize); 19] = [
    ("aes-128-cbc", Mode::Cbc, "aes-128-cbc", 419.0, 16),
    ("aes-128-ctr", Mode::Ctr, "aes-128-ctr", 904.0, 16),
    ("aes-128-ecb", Mode::Ecb, "aes-128-ecb", 418.0, 16),
    ("aes-128-gcm", Mode::Gcm, "id-aes128-gcm", 895.0, 16),
    ("aes-192-cbc", Mode::Cbc, "aes-192-cbc", 423.0, 24),
    ("aes-192-ctr", Mode::Ctr, "aes-192-ctr", 905.0, 24),
    ("aes-192-ecb", Mode::Ecb, "aes-192-ecb", 422.0, 24),
    ("aes-192-gcm", Mode::Gcm, "id-aes192-gcm", 898.0, 24),
    ("aes-256-cbc", Mode::Cbc, "aes-256-cbc", 427.0, 32),
    ("aes-256-ctr", Mode::Ctr, "aes-256-ctr", 906.0, 32),
    ("aes-256-ecb", Mode::Ecb, "aes-256-ecb", 426.0, 32),
    ("aes-256-gcm", Mode::Gcm, "id-aes256-gcm", 901.0, 32),
    ("aes128", Mode::Cbc, "aes-128-cbc", 419.0, 16),
    ("aes192", Mode::Cbc, "aes-192-cbc", 423.0, 24),
    ("aes256", Mode::Cbc, "aes-256-cbc", 427.0, 32),
    (
        "chacha20-poly1305",
        Mode::ChaCha20Poly1305,
        "chacha20-poly1305",
        1018.0,
        32,
    ),
    ("id-aes128-gcm", Mode::Gcm, "id-aes128-gcm", 895.0, 16),
    ("id-aes192-gcm", Mode::Gcm, "id-aes192-gcm", 898.0, 24),
    ("id-aes256-gcm", Mode::Gcm, "id-aes256-gcm", 901.0, 32),
];

fn find(is_it: impl Fn(&str, f64) -> bool) -> Option<Info> {
    let found = CIPHERS.iter().find(|(own, _, _, nid, _)| is_it(own, *nid));
    found.map(|&(_, mode, name, nid, key)| Info {
        mode,
        name,
        nid,
        key,
    })
}

/// The longest initialization vector that OpenSSL takes for GCM.
const MOST_IV: usize = 128;

struct Cipher {
    state: RefCell<ciphers::Cipher>,
    mode: Mode,
    tag_length: Option<usize>,
    decoder: RefCell<Option<Decoder>>,
}

thread_local! {
    static CLASSES: OnceCell<[(Object, Object); 2]> = const { OnceCell::new() };
}

fn class(encrypts: bool) -> Completion<(Object, Object)> {
    let index = usize::from(!encrypts);
    if let Some(classes) = CLASSES.with(|own| own.get().cloned()) {
        return Ok(classes[index].clone());
    }
    let cipher = stream_class("Cipheriv", 4, "Transform", |call| construct(call, true))?;
    let decipher = stream_class("Decipheriv", 4, "Transform", |call| construct(call, false))?;
    for (_, prototype) in [&cipher, &decipher] {
        prototype.define_functions(&[
            ("_transform", 3, transform),
            ("_flush", 1, flush),
            ("update", 3, update),
            ("final", 1, |call| finish(call.this, call.borrowed(0))),
            ("setAutoPadding", 1, set_auto_padding),
        ]);
    }
    let (first, second) = (&cipher.1, &decipher.1);
    first.define_functions(&[("getAuthTag", 0, get_auth_tag)]);
    second.define_functions(&[("setAuthTag", 2, set_auth_tag)]);
    for prototype in [first, second] {
        prototype.define_functions(&[("setAAD", 2, set_additional_data)]);
    }
    Ok(CLASSES.with(|own| own.get_or_init(|| [cipher, decipher])[index].clone()))
}

pub(super) fn define(exports: &Object) -> Completion<()> {
    exports.define_value("Cipheriv", class(true)?.0, Attributes::ALL);
    exports.define_value("Decipheriv", class(false)?.0, Attributes::ALL);
    exports.define_functions(&[
        ("createCipheriv", 4, |call| make(call, true, None)),
        ("createDecipheriv", 4, |call| make(call, false, None)),
        ("getCipherInfo", 2, get_cipher_info),
        ("getCiphers", 0, |_| {
            Ok(names(CIPHERS.iter().map(|(name, ..)| name)))
        }),
    ]);
    Ok(())
}

fn length_option(options: &Value, key: &str) -> Completion<Option<f64>> {
    let value = match options {
        Value::Undefined => Value::Undefined,
        options => get(options, key)?,
    };
    if value.is_undefined() {
        return Ok(None);
    }
    check_integer(&value, &format!("options.{key}"), -INT32 - 1.0, INT32).map(Some)
}

/// `getCipherInfo(nameOrNid, options)`.
fn get_cipher_info(call: &Call<'_>) -> Completion {
    let wanted = call.borrowed(0);
    let info = match wanted {
        Value::String(name) => {
            let name = name.to_string().to_lowercase();
            find(|own, _| own == name)
        }
        Value::Number(_) => {
            let number = check_integer(wanted, "nameOrNid", -INT32 - 1.0, INT32)?;
            find(|_, own| own.total_cmp(&number).is_eq())
        }
        wanted => {
            let expected = "one of type string or number";
            return Err(invalid_type("nameOrNid", expected, wanted));
        }
    };
    let options = call.borrowed(1);
    if !options.is_undefined() {
        check_object(options, "options")?;
    }
    let key = length_option(options, "keyLength")?;
    let iv = length_option(options, "ivLength")?;
    let Some(info) = info else {
        return Ok(Value::Undefined);
    };
    let is_other = |wanted: Option<f64>, own: usize| {
        wanted.is_some_and(|wanted| wanted.total_cmp(&number(own)).is_ne())
    };
    if is_other(key, info.key) {
        return Ok(Value::Undefined);
    }
    let mut own_iv = number(info.iv());
    if is_other(iv, info.iv()) {
        match iv {
            Some(iv) if info.mode == Mode::Gcm && (1.0..=number(MOST_IV)).contains(&iv) => {
                own_iv = iv;
            }
            _ => return Ok(Value::Undefined),
        }
    }
    let own = object([
        ("mode", info.mode_name().into()),
        ("name", info.name.into()),
        ("nid", info.nid.into()),
    ]);
    if let Some(block) = info.block() {
        own.define_value("blockSize", block, Attributes::ALL);
    }
    if own_iv > 0.0 {
        own.define_value("ivLength", own_iv, Attributes::ALL);
    }
    own.define_value("keyLength", number(info.key), Attributes::ALL);
    Ok(own.into())
}

#[expect(clippy::cast_precision_loss, reason = "they are small")]
fn number(length: usize) -> f64 {
    length as f64
}

fn is_tag_length(mode: Mode, length: usize) -> bool {
    if mode == Mode::Gcm {
        matches!(length, 4 | 8 | 12..=16)
    } else {
        (1..=16).contains(&length)
    }
}

#[cold]
fn invalid_tag(length: usize) -> Throw {
    let message = format!("Invalid authentication tag length: {length}");
    js::coded_error(ErrorKind::Type, "ERR_CRYPTO_INVALID_AUTH_TAG", &message)
}

/// An option that is a length, if there is one.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it is checked to be one"
)]
fn unsigned_option(options: &Value, key: &str) -> Completion<Option<usize>> {
    if options.is_nullish() {
        return Ok(None);
    }
    match get(options, key)? {
        value if value.is_nullish() => Ok(None),
        Value::Number(number)
            if number.get() >= 0.0
                && number.get() <= super::common::UINT32
                && js::is_integer(number.get()) =>
        {
            Ok(Some(number.get() as usize))
        }
        value => Err(invalid_value(
            &format!("options.{key}"),
            &value,
            "is invalid",
        )),
    }
}

impl Cipher {
    fn of(call: &Call<'_>, encrypts: bool) -> Completion<Self> {
        let options = call.borrowed(3);
        let tag_length = unsigned_option(options, "authTagLength")?;
        let name = check_string(call.borrowed(0), "cipher")?;
        let key = secret_bytes(call.borrowed(1), &string_option(options, "encoding")?)?;
        let iv = match call.borrowed(2) {
            Value::Null => None,
            iv => Some(to_bytes(iv, "iv", &Value::Undefined)?),
        };
        let name = name.to_string().to_lowercase();
        let info = find(|own, _| own == name);
        let info = info.ok_or_else(|| crypto_error("UNKNOWN_CIPHER", "Unknown cipher"))?;
        if key.len() != info.key {
            let code = "ERR_CRYPTO_INVALID_KEYLEN";
            return Err(js::coded_error(
                ErrorKind::Range,
                code,
                "Invalid key length",
            ));
        }
        let length = iv.as_ref().map(Vec::len);
        let mode = info.mode;
        let is_right = match length {
            None => mode == Mode::Ecb,
            Some(length) if mode == Mode::Gcm => (1..=MOST_IV).contains(&length),
            Some(length) => length == info.iv(),
        };
        let iv = iv.unwrap_or_default();
        let wrong_iv = || {
            let code = "ERR_CRYPTO_INVALID_IV";
            js::coded_error(ErrorKind::Type, code, "Invalid initialization vector")
        };
        if !is_right {
            return Err(wrong_iv());
        }
        let mut own_length = None;
        if matches!(mode, Mode::Gcm | Mode::ChaCha20Poly1305) {
            if let Some(length) = tag_length
                && !is_tag_length(mode, length)
            {
                return Err(invalid_tag(length));
            }
            let is_open = mode == Mode::Gcm && !encrypts;
            own_length = tag_length.or((!is_open).then_some(16));
        }
        let state = ciphers::Cipher::new(mode, &key, &iv, encrypts).ok_or_else(wrong_iv)?;
        Ok(Self {
            state: RefCell::new(state),
            mode,
            tag_length: own_length,
            decoder: RefCell::default(),
        })
    }

    fn shown(&self, bytes: Vec<u8>, encoding: &Value, is_end: bool) -> Completion {
        if !js::to_boolean(encoding) || matches!(encoding, Value::String(it) if *it == *"buffer") {
            return Ok(buffer::create(bytes));
        }
        let encoding = checked_encoding(encoding)?;
        let mut decoder = self.decoder.borrow_mut();
        let decoder = decoder.get_or_insert_with(|| Decoder::new(encoding));
        if decoder.encoding() != encoding {
            return Err(js::coded_error(
                ErrorKind::Error,
                "ERR_INTERNAL_ASSERTION",
                "Cannot change encoding",
            ));
        }
        decoder.decode(&bytes, is_end)
    }

    fn add(&self, data: &Value, encoding: &Value) -> Completion<Vec<u8>> {
        let result = with_chunk(data, encoding, "data", |bytes| {
            self.state.borrow_mut().update(bytes)
        })?;
        checked(result, "update")
    }
}

/// Throws the error for what is wrong.
pub(crate) fn checked<T>(result: Result<T, Problem>, operation: &str) -> Completion<T> {
    result.map_err(|problem| match problem {
        Problem::Length => {
            openssl_error("1C80006B", "Provider routines", "wrong final block length")
        }
        Problem::Padding => openssl_error("1C800064", "Provider routines", "bad decrypt"),
        Problem::Tag => plain_error("Unsupported state or unable to authenticate data"),
        Problem::State if operation == "update" => {
            plain_error("Trying to add data in unsupported state")
        }
        Problem::State => invalid_state((!operation.is_empty()).then_some(operation)),
    })
}

fn this(this: &Value) -> Completion<&Cipher> {
    js::host_data(this).ok_or_else(|| {
        js::type_error("Cannot read properties of undefined (reading 'Symbol(kHandle)')")
    })
}

fn make(call: &Call<'_>, encrypts: bool, prototype: Option<Object>) -> Completion {
    let own = Cipher::of(call, encrypts)?;
    let prototype = match prototype {
        Some(prototype) => prototype,
        None => class(encrypts)?.1,
    };
    let object = js::host_object(&prototype.into(), Box::new(own));
    start_stream(&object, "Transform", call.borrowed(3))?;
    Ok(object.into())
}

fn construct(call: &Call<'_>, encrypts: bool) -> Completion {
    let prototype = class(encrypts)?.1;
    let prototype = match call.new_target {
        Some(_) => js::prototype_for(call, &prototype)?,
        None => prototype,
    };
    make(call, encrypts, Some(prototype))
}

fn update(call: &Call<'_>) -> Completion {
    let own = this(call.this)?;
    let bytes = own.add(call.borrowed(0), call.borrowed(1))?;
    own.shown(bytes, call.borrowed(2), false)
}

fn finish(cipher: &Value, encoding: &Value) -> Completion {
    let own = this(cipher)?;
    let bytes = own.state.borrow_mut().finish();
    own.shown(checked(bytes, "")?, encoding, true)
}

fn set_auto_padding(call: &Call<'_>) -> Completion {
    let pads = match call.borrowed(0) {
        Value::Undefined if call.arguments.is_empty() => false,
        pads => js::to_boolean(pads),
    };
    let result = this(call.this)?.state.borrow_mut().set_padding(pads);
    checked(result, "setAutoPadding")?;
    Ok(call.this.clone())
}

fn set_additional_data(call: &Call<'_>) -> Completion {
    let own = this(call.this)?;
    let options = call.borrowed(1);
    let encoding = string_option(options, "encoding")?;
    unsigned_option(options, "plaintextLength")?;
    let bytes = to_bytes(call.borrowed(0), "aadbuf", &encoding)?;
    checked(own.state.borrow_mut().add(&bytes), "setAAD")?;
    Ok(call.this.clone())
}

fn get_auth_tag(call: &Call<'_>) -> Completion {
    let own = this(call.this)?;
    let state = own.state.borrow();
    let tag = state.tag();
    let tag = tag.ok_or_else(|| invalid_state(Some("getAuthTag")))?;
    let length = own.tag_length.unwrap_or(tag.len()).min(tag.len());
    Ok(buffer::create(tag[..length].to_vec()))
}

fn set_auth_tag(call: &Call<'_>) -> Completion {
    let own = this(call.this)?;
    let tag = to_bytes(call.borrowed(0), "buffer", call.borrowed(1))?;
    if own.tag_length.is_none() && own.mode != Mode::Gcm {
        return Err(invalid_state(Some("setAuthTag")));
    }
    let is_right = own.tag_length.is_none_or(|length| length == tag.len());
    if !is_right || !is_tag_length(own.mode, tag.len()) {
        return Err(invalid_tag(tag.len()));
    }
    checked(own.state.borrow_mut().expect(&tag), "setAuthTag")?;
    Ok(call.this.clone())
}

fn transform(call: &Call<'_>) -> Completion {
    let bytes = this(call.this)?.add(call.borrowed(0), call.borrowed(1))?;
    push(call.this, buffer::create(bytes))?;
    js::call(call.borrowed(2), &Value::Undefined, &[])
}

fn flush(call: &Call<'_>) -> Completion {
    let result = finish(call.this, &Value::Undefined).and_then(|bytes| push(call.this, bytes));
    match result {
        Ok(_) => js::call(call.borrowed(0), &Value::Undefined, &[]),
        Err(error) => call_back(call.borrowed(0), Err(error)),
    }
}
