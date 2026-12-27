//! `sign` and `verify`, also as streams.

use std::{
    cell::{OnceCell, RefCell},
    sync::Arc,
};

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Throw, Value};

use super::{
    encodings::{private_key_of, public_key_of},
    invalid_key, option,
};
use crate::{
    asymmetric::{NOT_ALLOWED, Private, Public, Scheme, sign, verify},
    buffer,
    crypto::{
        common::{
            call_back, call_back_later, crypto_error, encoded, openssl_error, plain_error,
            start_stream, stream_class, to_bytes, unsupported_digest, with_chunk,
        },
        digests::Algorithm,
        hash::algorithm,
        keys::Key,
    },
    errors::{check_function, check_string, invalid_type, invalid_value},
    reactor,
    util::types::is_view,
};

/// The error for a reason why there is no signature.
fn reason_for(reason: &str) -> Throw {
    let (number, library) = match reason {
        "data too large for key size" => ("0200006E", "rsa routines"),
        "digest not allowed" => ("1C8000AE", "Provider routines"),
        "illegal or unsupported padding mode" => ("1C8000A5", "Provider routines"),
        "invalid digest" => ("1C80007A", "Provider routines"),
        "invalid padding mode" => ("1C8000A8", "Provider routines"),
        "invalid salt length" => ("1C800070", "Provider routines"),
        "operation not supported for this keytype" => ("03000096", "digital envelope routines"),
        "pss saltlen too small" => ("1C8000AC", "Provider routines"),
        reason => return plain_error(reason),
    };
    openssl_error(number, library, reason)
}

fn integer_option(options: &Value, name: &str) -> Completion<Option<i32>> {
    let value = option(options, name)?;
    match &value {
        Value::Undefined => Ok(None),
        Value::Number(number)
            if js::is_integer(number.get())
                && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&number.get()) =>
        {
            js::to_int32(&value).map(Some)
        }
        value => Err(invalid_value(
            &format!("options.{name}"),
            value,
            "is invalid",
        )),
    }
}

/// What the options of a signature say besides the key: the padding, the length of the salt and
/// whether two numbers are in DER. Without them the key decides.
struct Options {
    padding: i32,
    salt: Option<i32>,
    is_der: bool,
}

impl Options {
    fn of(options: &Value) -> Completion<Self> {
        let padding = integer_option(options, "padding")?;
        let salt = integer_option(options, "saltLength")?;
        let encoding = if options.as_object().is_some() {
            option(options, "dsaEncoding")?
        } else {
            Value::Undefined
        };
        let is_der = match &encoding {
            Value::Undefined => true,
            Value::String(name) if *name == *"der" => true,
            Value::String(name) if *name == *"ieee-p1363" => false,
            encoding => {
                let name = "options.dsaEncoding";
                return Err(invalid_value(name, encoding, "is invalid"));
            }
        };
        Ok(Self {
            padding: padding.unwrap_or(0),
            salt,
            is_der,
        })
    }

    fn scheme(self, algorithm: Option<Algorithm>, data: Vec<u8>) -> Scheme {
        Scheme {
            algorithm,
            data,
            padding: self.padding,
            salt: self.salt,
            is_der: self.is_der,
        }
    }
}

fn key_required() -> Throw {
    crypto_error("SIGN_KEY_REQUIRED", "No key provided to sign")
}

fn private_of(key: &Key) -> Completion<Arc<Private>> {
    key.private().ok_or_else(|| invalid_key("Signing failed"))
}

/// Calls back with what comes of the work, or throws or returns it. What the check found is known
/// already.
fn perform<T: Send + 'static>(
    callback: Option<&Value>,
    problem: Option<&'static str>,
    work: impl FnOnce() -> Result<T, &'static str> + Send + 'static,
    show: fn(T) -> Value,
) -> Completion {
    let Some(callback) = callback else {
        let result = problem.map_or_else(work, Err);
        return result.map(show).map_err(reason_for);
    };
    if let Some(problem) = problem {
        call_back_later("SIGNREQUEST", callback, Err(reason_for(problem)));
        return Ok(Value::Undefined);
    }
    let callback = callback.clone();
    reactor::perform("SIGNREQUEST", work, move |result| {
        let result = result.map(|result| vec![show(result)]);
        call_back(&callback, result.map_err(reason_for))
    });
    Ok(Value::Undefined)
}

/// Checks the first argument and the callback.
fn check_one_shot<'c>(call: &'c Call<'_>, last: usize) -> Completion<Option<&'c Value>> {
    let algorithm = call.borrowed(0);
    if !algorithm.is_nullish() {
        check_string(algorithm, "algorithm")?;
    }
    let callback = call.borrowed(last);
    if callback.is_undefined() {
        return Ok(None);
    }
    check_function(callback, "callback")?;
    Ok(Some(callback))
}

/// The hash function, and what is wrong with one for a key that has its own.
fn check_algorithm(
    name: &Value,
    key: Option<&Public>,
) -> Completion<(Option<Algorithm>, Option<&'static str>)> {
    let Value::String(name) = name else {
        return Ok((None, None));
    };
    let algorithm = algorithm(name).ok_or_else(|| unsupported_digest(name))?;
    let problem = key
        .is_some_and(Public::signs_data)
        .then_some("invalid digest");
    Ok((Some(algorithm), problem))
}

/// `sign(algorithm, data, key, callback)`.
fn sign_once(call: &Call<'_>) -> Completion {
    let callback = check_one_shot(call, 3)?;
    let data = to_bytes(call.borrowed(1), "data", &Value::Undefined)?;
    let options = call.borrowed(2);
    if !js::to_boolean(options) {
        return Err(key_required());
    }
    let own = Options::of(options)?;
    let key = private_key_of(options)?;
    let (algorithm, problem) = check_algorithm(call.borrowed(0), key.public().as_deref())?;
    let scheme = own.scheme(algorithm, data);
    let key = private_of(&key)?;
    perform(
        callback,
        problem,
        move || sign(&key, &scheme),
        buffer::create,
    )
}

/// `verify(algorithm, data, key, signature, callback)`.
fn verify_once(call: &Call<'_>) -> Completion {
    let callback = check_one_shot(call, 4)?;
    let data = to_bytes(call.borrowed(1), "data", &Value::Undefined)?;
    let options = call.borrowed(2);
    let own = Options::of(options)?;
    let signature = call.borrowed(3);
    if !is_view(signature) {
        let expected = "an instance of Buffer, TypedArray, or DataView";
        return Err(invalid_type("signature", expected, signature));
    }
    let signature = js::with_bytes(signature, <[u8]>::to_vec).unwrap_or_default();
    let key = super::public_of(&public_key_of(options)?)?;
    let (algorithm, problem) = check_algorithm(call.borrowed(0), Some(&key))?;
    let scheme = own.scheme(algorithm, data);
    let work = move || verify(&key, &scheme, &signature);
    perform(callback, problem, work, Value::from)
}

/// Whether a signature of data by the algorithm of a certificate is right.
#[cfg(feature = "certificate")]
pub(crate) fn is_signed_by(
    key: &Public,
    algorithm: Option<Algorithm>,
    data: Vec<u8>,
    signature: &[u8],
) -> bool {
    if algorithm.is_some() && key.signs_data() {
        return false;
    }
    let options = Options {
        padding: 0,
        salt: None,
        is_der: true,
    };
    verify(key, &options.scheme(algorithm, data), signature).unwrap_or(false)
}

/// What `Sign` and `Verify` share: the data comes in chunks, until there is a signature.
struct Signer {
    algorithm: Algorithm,
    data: RefCell<Option<Vec<u8>>>,
}

impl Signer {
    fn of(name: &Value) -> Completion<Self> {
        let name = check_string(name, "algorithm")?;
        let algorithm = algorithm(name).ok_or_else(|| {
            let code = "ERR_CRYPTO_INVALID_DIGEST";
            js::coded_error(ErrorKind::Type, code, "Invalid digest")
        })?;
        Ok(Self {
            algorithm,
            data: RefCell::new(Some(Vec::new())),
        })
    }

    fn add(&self, data: &Value, encoding: &Value) -> Completion<()> {
        let is_added = with_chunk(data, encoding, "data", |bytes| {
            let mut data = self.data.borrow_mut();
            data.as_mut().map(|data| data.extend_from_slice(bytes))
        })?;
        is_added.ok_or_else(not_initialised)
    }

    fn take(&self) -> Completion<Vec<u8>> {
        self.data.take().ok_or_else(not_initialised)
    }
}

fn not_initialised() -> Throw {
    crypto_error("INVALID_STATE", "Not initialised")
}

fn this(this: &Value) -> Completion<&Signer> {
    js::host_data(this).ok_or_else(|| {
        js::type_error("Cannot read properties of undefined (reading 'Symbol(kHandle)')")
    })
}

thread_local! {
    static CLASSES: OnceCell<[(Object, Object); 2]> = const { OnceCell::new() };
}

fn class(index: usize) -> Completion<(Object, Object)> {
    if let Some(classes) = CLASSES.with(|own| own.get().cloned()) {
        return Ok(classes[index].clone());
    }
    let sign = stream_class("Sign", 2, "Writable", |call| construct(call, 0))?;
    let verify = stream_class("Verify", 2, "Writable", |call| construct(call, 1))?;
    for (_, prototype) in [&sign, &verify] {
        prototype.define_functions(&[
            ("_write", 3, |call| {
                this(call.this)?.add(call.borrowed(0), call.borrowed(1))?;
                js::call(call.borrowed(2), &Value::Undefined, &[])
            }),
            ("update", 2, |call| {
                this(call.this)?.add(call.borrowed(0), call.borrowed(1))?;
                Ok(call.this.clone())
            }),
        ]);
    }
    sign.1.define_functions(&[("sign", 2, finish_signature)]);
    verify.1.define_functions(&[("verify", 3, check_signature)]);
    Ok(CLASSES.with(|own| own.get_or_init(|| [sign, verify])[index].clone()))
}

fn create(prototype: Object, call: &Call<'_>) -> Completion {
    let own = Signer::of(call.borrowed(0))?;
    let object = js::host_object(&prototype.into(), Box::new(own));
    start_stream(&object, "Writable", call.borrowed(1))?;
    Ok(object.into())
}

fn construct(call: &Call<'_>, index: usize) -> Completion {
    let prototype = class(index)?.1;
    let prototype = match call.new_target {
        Some(_) => js::prototype_for(call, &prototype)?,
        None => prototype,
    };
    create(prototype, call)
}

fn check_kind(key: &Public) -> Completion<()> {
    if key.signs_data() {
        let message = "Unsupported crypto operation";
        return Err(crypto_error("UNSUPPORTED_OPERATION", message));
    }
    Ok(())
}

/// `sign.sign(key, encoding)`.
fn finish_signature(call: &Call<'_>) -> Completion {
    let options = call.borrowed(0);
    if !js::to_boolean(options) {
        return Err(key_required());
    }
    let key = private_key_of(options)?;
    let own = Options::of(options)?;
    let signer = this(call.this)?;
    let scheme = own.scheme(Some(signer.algorithm), signer.take()?);
    check_kind(&*super::public_of(&key)?)?;
    let signature = sign(&*private_of(&key)?, &scheme).map_err(reason_for)?;
    encoded(signature, call.borrowed(1))
}

/// `verify.verify(key, signature, encoding)`.
fn check_signature(call: &Call<'_>) -> Completion {
    let options = call.borrowed(0);
    let key = super::public_of(&public_key_of(options)?)?;
    let own = Options::of(options)?;
    let signature = to_bytes(call.borrowed(1), "signature", call.borrowed(2))?;
    let signer = this(call.this)?;
    let scheme = own.scheme(Some(signer.algorithm), signer.take()?);
    check_kind(&key)?;
    match verify(&key, &scheme, &signature) {
        Ok(is_valid) => Ok(is_valid.into()),
        Err(NOT_ALLOWED) => Ok(false.into()),
        Err(reason) => Err(reason_for(reason)),
    }
}

pub(super) fn define(exports: &Object) -> Completion<()> {
    exports.define_value("Sign", class(0)?.0, Attributes::ALL);
    exports.define_value("Verify", class(1)?.0, Attributes::ALL);
    exports.define_functions(&[
        ("createSign", 2, |call| create(class(0)?.1, call)),
        ("createVerify", 2, |call| create(class(1)?.1, call)),
        ("sign", 4, sign_once),
        ("verify", 5, verify_once),
    ]);
    Ok(())
}
