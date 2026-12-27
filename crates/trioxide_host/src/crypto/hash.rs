//! `Hash` and `Hmac`.

use std::cell::{OnceCell, RefCell};

use trioxide_ecma::{self as js, Attributes, Call, Completion, JsString, Object, Throw, Value};

use super::{
    common::{
        UINT32, crypto_error, encoded, openssl_error, plain_error, push, start_stream,
        stream_class, string_option, unsupported_digest, with_chunk,
    },
    digests::{Algorithm, Digest},
    keys::secret_bytes,
};
use crate::{
    buffer::{self, Encoding, decode},
    common::get,
    errors::{check_integer, check_string, invalid_value},
};

struct Hash {
    algorithm: Algorithm,
    length: usize,
    /// Nothing once the digest is taken.
    state: RefCell<Option<Box<dyn Digest>>>,
}

struct Hmac(RefCell<Option<Box<dyn Digest>>>);

thread_local! {
    static CLASSES: OnceCell<[(Object, Object); 2]> = const { OnceCell::new() };
}

fn class(index: usize) -> Completion<(Object, Object)> {
    if let Some(classes) = CLASSES.with(|own| own.get().cloned()) {
        return Ok(classes[index].clone());
    }
    let hash = stream_class("Hash", 2, "Transform", construct_hash)?;
    hash.1.define_functions(&[
        ("copy", 1, copy),
        ("_transform", 3, transform),
        ("_flush", 1, |call| {
            let own = this_hash(call.this)?;
            let bytes = take(&own.state)?.finish(own.length);
            push(call.this, buffer::create(bytes))?;
            js::call(call.borrowed(0), &Value::Undefined, &[])
        }),
        ("update", 2, update),
        ("digest", 1, |call| {
            let own = this_hash(call.this)?;
            let bytes = take(&own.state)?.finish(own.length);
            shown(bytes, call.borrowed(0))
        }),
    ]);
    let hmac = stream_class("Hmac", 3, "Transform", construct_hmac)?;
    hmac.1.define_functions(&[
        ("update", 2, update),
        ("digest", 1, |call| {
            let state = this_hmac(call.this)?.0.take();
            let bytes = state.map(|state| state.finish(0)).unwrap_or_default();
            shown(bytes, call.borrowed(0))
        }),
        ("_flush", 1, |call| {
            let bytes = take(&this_hmac(call.this)?.0)?.finish(0);
            push(call.this, buffer::create(bytes))?;
            js::call(call.borrowed(0), &Value::Undefined, &[])
        }),
        ("_transform", 3, transform),
    ]);
    Ok(CLASSES.with(|own| own.get_or_init(|| [hash, hmac])[index].clone()))
}

pub(super) fn define(exports: &Object) -> Completion<()> {
    for (index, name) in ["Hash", "Hmac"].into_iter().enumerate() {
        exports.define_value(name, class(index)?.0, Attributes::ALL);
    }
    exports.define_functions(&[
        ("createHash", 2, |call| {
            let own = Hash::of(call.borrowed(0), call.borrowed(1))?;
            new_hash(&class(0)?.1, own, call.borrowed(1))
        }),
        ("createHmac", 3, |call| {
            let own = Hmac::of(call)?;
            new_hmac(&class(1)?.1, own, call.borrowed(2))
        }),
        ("hash", 2, hash),
        ("getHashes", 0, |_| Ok(super::common::names(HASHES))),
    ]);
    Ok(())
}

const HASHES: [&str; 32] = [
    "RSA-MD5",
    "RSA-RIPEMD160",
    "RSA-SHA1",
    "RSA-SHA224",
    "RSA-SHA256",
    "RSA-SHA3-224",
    "RSA-SHA3-256",
    "RSA-SHA3-384",
    "RSA-SHA3-512",
    "RSA-SHA384",
    "RSA-SHA512",
    "RSA-SHA512/224",
    "RSA-SHA512/256",
    "blake2b512",
    "blake2s256",
    "md5",
    "ripemd",
    "ripemd160",
    "rmd160",
    "sha1",
    "sha224",
    "sha256",
    "sha3-224",
    "sha3-256",
    "sha3-384",
    "sha3-512",
    "sha384",
    "sha512",
    "sha512-224",
    "sha512-256",
    "shake128",
    "shake256",
];

fn finalized() -> Throw {
    crypto_error("HASH_FINALIZED", "Digest already called")
}

fn take(state: &RefCell<Option<Box<dyn Digest>>>) -> Completion<Box<dyn Digest>> {
    state.take().ok_or_else(finalized)
}

fn not_a_hash() -> Throw {
    js::type_error("Cannot read properties of undefined (reading 'Symbol(kFinalized)')")
}

fn this_hash(this: &Value) -> Completion<&Hash> {
    js::host_data(this).ok_or_else(not_a_hash)
}

fn this_hmac(this: &Value) -> Completion<&Hmac> {
    js::host_data(this).ok_or_else(not_a_hash)
}

/// The state of either, which share these methods.
fn state_of(this: &Value) -> Completion<&RefCell<Option<Box<dyn Digest>>>> {
    match js::host_data::<Hash>(this) {
        Some(hash) => Ok(&hash.state),
        None => Ok(&this_hmac(this)?.0),
    }
}

/// A digest as text if it is to be in a known encoding.
fn shown(bytes: Vec<u8>, encoding: &Value) -> Completion {
    if js::to_boolean(encoding)
        && let Some(encoding) = Encoding::named(&js::to_string(encoding)?)
    {
        return Ok(decode(&bytes, encoding).into());
    }
    Ok(buffer::create(bytes))
}

fn add(this: &Value, data: &Value, encoding: &Value) -> Completion<()> {
    let state = state_of(this)?;
    if state.borrow().is_none() {
        return Err(finalized());
    }
    with_chunk(data, encoding, "data", |bytes| {
        if let Some(state) = &mut *state.borrow_mut() {
            state.update(bytes);
        }
    })
}

fn update(call: &Call<'_>) -> Completion {
    add(call.this, call.borrowed(0), call.borrowed(1))?;
    Ok(call.this.clone())
}

fn transform(call: &Call<'_>) -> Completion {
    add(call.this, call.borrowed(0), call.borrowed(1))?;
    js::call(call.borrowed(2), &Value::Undefined, &[])
}

/// The hash function that a name stands for.
pub(crate) fn algorithm(name: &JsString) -> Option<Algorithm> {
    name.as_ascii().and_then(Algorithm::named)
}

/// The option for how long the digest is.
fn wanted_length(options: &Value) -> Completion<Option<usize>> {
    if !crate::common::is_object(options) {
        return Ok(None);
    }
    let length = get(options, "outputLength")?;
    if length.is_undefined() {
        return Ok(None);
    }
    let length = check_integer(&length, "options.outputLength", 0.0, UINT32)?;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it was just checked"
    )]
    Ok(Some(length as usize))
}

/// The length of a digest, which only some algorithms can choose.
fn length_of(algorithm: Algorithm, wanted: Option<usize>) -> Completion<usize> {
    let length = algorithm.size();
    match wanted {
        Some(wanted) if wanted != length && !algorithm.is_extendable() => Err(openssl_error(
            "030000B2",
            "digital envelope routines",
            "not XOF or invalid length",
        )),
        wanted => Ok(wanted.unwrap_or(length)),
    }
}

impl Hash {
    fn of(name: &Value, options: &Value) -> Completion<Self> {
        let name = check_string(name, "algorithm")?;
        let wanted = wanted_length(options)?;
        let algorithm =
            algorithm(name).ok_or_else(|| plain_error("Digest method not supported"))?;
        Ok(Self {
            algorithm,
            length: length_of(algorithm, wanted)?,
            state: RefCell::new(Some(algorithm.hash())),
        })
    }
}

fn new_hash(prototype: &Object, own: Hash, options: &Value) -> Completion {
    let object = js::host_object(&prototype.into(), Box::new(own));
    start_stream(&object, "Transform", options)?;
    Ok(object.into())
}

fn construct_hash(call: &Call<'_>) -> Completion {
    let own = Hash::of(call.borrowed(0), call.borrowed(1))?;
    let prototype = class(0)?.1;
    let prototype = match call.new_target {
        Some(_) => js::prototype_for(call, &prototype)?,
        None => prototype,
    };
    new_hash(&prototype, own, call.borrowed(1))
}

fn copy(call: &Call<'_>) -> Completion {
    let own = this_hash(call.this)?;
    let state = own.state.borrow().as_ref().map(|state| state.copy());
    let state = state.ok_or_else(finalized)?;
    let options = call.borrowed(0);
    let wanted = wanted_length(options)?;
    let copy = Hash {
        algorithm: own.algorithm,
        length: length_of(own.algorithm, wanted)?,
        state: RefCell::new(Some(state)),
    };
    new_hash(&class(0)?.1, copy, options)
}

impl Hmac {
    fn of(call: &Call<'_>) -> Completion<Self> {
        let name = check_string(call.borrowed(0), "hmac")?;
        let encoding = string_option(call.borrowed(2), "encoding")?;
        let key = secret_bytes(call.borrowed(1), &encoding)?;
        let algorithm = algorithm(name).ok_or_else(|| unsupported_digest(name))?;
        let state = algorithm.hmac(&key);
        let state = state.ok_or_else(|| plain_error("error:00000000:lib(0)::reason(0)"))?;
        Ok(Self(RefCell::new(Some(state))))
    }
}

fn new_hmac(prototype: &Object, own: Hmac, options: &Value) -> Completion {
    let object = js::host_object(&prototype.into(), Box::new(own));
    start_stream(&object, "Transform", options)?;
    Ok(object.into())
}

fn construct_hmac(call: &Call<'_>) -> Completion {
    let own = Hmac::of(call)?;
    let prototype = class(1)?.1;
    let prototype = match call.new_target {
        Some(_) => js::prototype_for(call, &prototype)?,
        None => prototype,
    };
    new_hmac(&prototype, own, call.borrowed(2))
}

/// `hash(algorithm, input, outputEncoding)`.
fn hash(call: &Call<'_>) -> Completion {
    let name = check_string(call.borrowed(0), "algorithm")?;
    let hex = Value::from("hex");
    let encoding = match call.borrowed(2) {
        Value::Undefined => &hex,
        encoding => encoding,
    };
    let input = call.borrowed(1);
    let algorithm = algorithm(name);
    let digest = with_chunk(input, &Value::Undefined, "input", |bytes| {
        let algorithm = algorithm?;
        let mut hash = algorithm.hash();
        hash.update(bytes);
        Some(hash.finish(algorithm.size()))
    })?;
    let label = check_string(encoding, "outputEncoding")?;
    let is_buffer = label.to_string().eq_ignore_ascii_case("buffer");
    if !is_buffer && Encoding::named(label).is_none() {
        return Err(invalid_value("outputEncoding", encoding, "is invalid"));
    }
    let Some(digest) = digest else {
        let message = format!("Digest method {name} is not supported");
        return Err(plain_error(&message));
    };
    if is_buffer {
        return Ok(buffer::create(digest));
    }
    encoded(digest, encoding)
}
