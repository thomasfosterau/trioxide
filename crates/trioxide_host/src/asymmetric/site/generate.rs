//! `generateKeyPair`.

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Throw, Value};

use super::{create, encodings::Encoding, invalid_curve, invalid_key, new_private, option};
use crate::{
    asymmetric::{Limits, NewKey, Private, curves::Curve, generate, groups},
    common::{get, object},
    crypto::{
        common::{INT32, UINT32, call_back, crypto_error, plain_error},
        digests::Algorithm,
        hash::algorithm,
        keys::Key,
    },
    errors::{check_function, check_integer, check_object, check_string, invalid_value},
    exchange, reactor,
    warning::deprecated,
};

type Make = Box<dyn FnOnce() -> Result<Vec<u8>, &'static str> + Send>;

pub(super) fn define(exports: &Object) {
    let with_callback = js::native_method("generateKeyPair", 3, generate_pair);
    if let Some(function) = with_callback.as_object() {
        let custom = js::shared_symbol("nodejs.util.promisify.custom");
        let promised = js::native_method("generateKeyPair", 2, |call| Ok(generate_promised(call)));
        function.define_value(custom, promised, Attributes::CONFIGURABLE);
    }
    exports.define_value("generateKeyPair", with_callback, Attributes::ALL);
    exports.define_functions(&[("generateKeyPairSync", 2, |call| {
        let [kind, options] = [0, 1].map(|index| call.borrowed(index));
        let (make, shown) = check(kind, options)?;
        let [public, private] = shown.show(make())?;
        Ok(object([("publicKey", public), ("privateKey", private)]).into())
    })]);
}

fn check(kind: &Value, options: &Value) -> Completion<(Make, Shown)> {
    let name = check_string(kind, "type")?.to_string();
    let shown = Shown::of(&name, options)?;
    Ok((maker(kind, &name, options)?, shown))
}

fn generate_pair(call: &Call<'_>) -> Completion {
    let (options, callback) = match call.borrowed(1) {
        options if options.as_callable().is_some() => (&Value::Undefined, options),
        options => (options, call.borrowed(2)),
    };
    check_function(callback, "callback")?;
    let (make, shown) = check(call.borrowed(0), options)?;
    let callback = callback.clone();
    reactor::perform("KEYPAIRGENREQUEST", make, move |made| {
        call_back(&callback, shown.show(made).map(Vec::from))
    });
    Ok(Value::Undefined)
}

/// What `util.promisify` makes of `generateKeyPair`.
fn generate_promised(call: &Call<'_>) -> Value {
    let deferred = js::Deferred::new();
    let promise = deferred.promise();
    let [kind, options] = [0, 1].map(|index| call.borrowed(index));
    let (make, shown) = match check(kind, options) {
        Ok(checked) => checked,
        Err(error) => {
            deferred.reject(error.into_value());
            return promise;
        }
    };
    reactor::perform("KEYPAIRGENREQUEST", make, move |made| {
        deferred.settle(shown.show(made).map(|[public, private]| {
            object([("publicKey", public), ("privateKey", private)]).into()
        }));
        Ok(Value::Undefined)
    });
    promise
}

/// How a new pair is to be returned: the public and the private key.
struct Shown([Option<Encoding>; 2]);

impl Shown {
    fn of(kind: &str, options: &Value) -> Completion<Self> {
        let encoding = |name: &str, is_public: bool| {
            let encoding = option(options, name)?;
            if encoding.is_nullish() {
                return Ok(None);
            }
            if encoding.as_object().is_none() || encoding.as_callable().is_some() {
                let name = format!("options.{name}");
                return Err(invalid_value(&name, &encoding, "is invalid"));
            }
            Encoding::of(&encoding, Some(kind), Some(is_public), Some(name)).map(Some)
        };
        Ok(Self([
            encoding("publicKeyEncoding", true)?,
            encoding("privateKeyEncoding", false)?,
        ]))
    }

    fn show(&self, made: Result<Vec<u8>, &'static str>) -> Completion<[Value; 2]> {
        let private = new_private(made.map_err(plain_error)?);
        let public = private.to_public();
        let public = public.ok_or_else(|| invalid_key("Key generation failed"))?;
        let show = |key: Key, encoding: &Option<Encoding>| match encoding {
            Some(encoding) => encoding.show(&key),
            None => create(key),
        };
        Ok([show(public, &self.0[0])?, show(private, &self.0[1])?])
    }
}

fn warn(old: &str, name: &str) -> Completion<()> {
    let message = format!("\"options.{old}\" is deprecated, use \"options.{name}\" instead.");
    deprecated(&message.into(), &"DEP0154".into(), Value::Undefined)
}

fn invalid_digest(kind: &str, name: &js::JsString) -> Throw {
    let message = format!("Invalid {kind}: {name}");
    js::coded_error(ErrorKind::Type, "ERR_CRYPTO_INVALID_DIGEST", &message)
}

/// What the options say about the signatures of a new key for PSS.
fn limits(options: &Value) -> Completion<Option<Limits>> {
    let salt = get(options, "saltLength")?;
    let salt = if salt.is_undefined() {
        None
    } else {
        Some(check_integer(&salt, "options.saltLength", 0.0, INT32)?)
    };
    let names = [("hash", "hashAlgorithm"), ("mgf1Hash", "mgf1HashAlgorithm")];
    let mut values = Vec::new();
    for (_, name) in names {
        let value = get(options, name)?;
        if !value.is_undefined() {
            check_string(&value, &format!("options.{name}"))?;
        }
        values.push(value);
    }
    for ((old, name), value) in names.into_iter().zip(&mut values) {
        let own = get(options, old)?;
        if own.is_undefined() {
            continue;
        }
        warn(old, name)?;
        let shown = format!("options.{old}");
        let text = check_string(&own, &shown)?;
        if js::to_boolean(value) && !matches!(value, Value::String(other) if other == text) {
            return Err(invalid_value(&shown, &own, "is invalid"));
        }
        if !js::to_boolean(value) {
            *value = own;
        }
    }
    let known = |value: &Value, kind: &str| match value {
        Value::String(name) => {
            let own = algorithm(name).ok_or_else(|| invalid_digest(kind, name))?;
            Ok(Some(own))
        }
        _ => Ok(None),
    };
    let hash = known(&values[0], "digest")?;
    let mask = known(&values[1], "MGF1 digest")?;
    if hash.is_none() && mask.is_none() && salt.is_none() {
        return Ok(None);
    }
    let hash = hash.unwrap_or(Algorithm::Sha1);
    let salt = salt.map_or(hash.size() as u64, |salt| integer(salt) as u64);
    let salt = u8::try_from(salt).map_err(|_| {
        let message = format!(
            "Compiled programs can only make keys whose salts have up to 255 bytes, not {salt}"
        );
        crypto_error("UNSUPPORTED_OPERATION", &message)
    })?;
    Ok(Some(Limits {
        hash,
        mask: mask.unwrap_or(hash),
        salt,
    }))
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it was checked to be an integer"
)]
fn integer(number: f64) -> usize {
    number as usize
}

/// Checks the options of a new key, and returns the function that makes it.
fn maker(kind: &Value, name: &str, options: &Value) -> Completion<Make> {
    if !options.is_undefined() {
        check_object(options, "options")?;
    }
    let simple = |key: NewKey| -> Completion<Make> { Ok(Box::new(move || generate(key))) };
    match name {
        "rsa" | "rsa-pss" => {
            check_object(options, "options")?;
            let bits = get(options, "modulusLength")?;
            let bits = check_integer(&bits, "options.modulusLength", 0.0, UINT32)?;
            let exponent = match get(options, "publicExponent")? {
                exponent if exponent.is_nullish() => 65_537.0,
                exponent => check_integer(&exponent, "options.publicExponent", 0.0, UINT32)?,
            };
            let limits = if name == "rsa" {
                None
            } else {
                limits(options)?
            };
            if exponent < 3.0 || exponent % 2.0 == 0.0 {
                let message = "error:020000B2:rsa routines::pub exponent out of range";
                return Err(plain_error(message));
            }
            if !(1024.0..=8192.0).contains(&bits) {
                let reason = if bits < 512.0 {
                    "too small"
                } else {
                    "not supported in compiled programs"
                };
                let message = format!("error:1C8000AB:Provider routines::key size {reason}");
                return Err(plain_error(&message));
            }
            let (bits, exponent) = (integer(bits), integer(exponent) as u64);
            simple(if name == "rsa" {
                NewKey::Rsa { bits, exponent }
            } else {
                NewKey::RsaPss {
                    bits,
                    exponent,
                    limits,
                }
            })
        }
        "dsa" => {
            check_object(options, "options")?;
            let bits = get(options, "modulusLength")?;
            let bits = check_integer(&bits, "options.modulusLength", 0.0, UINT32)?;
            let divisor = match get(options, "divisorLength")? {
                divisor if divisor.is_nullish() => 224.0,
                divisor => check_integer(&divisor, "options.divisorLength", 0.0, INT32)?,
            };
            simple(NewKey::Dsa(integer(bits), integer(divisor)))
        }
        "ec" => {
            check_object(options, "options")?;
            let curve = get(options, "namedCurve")?;
            let curve = check_string(&curve, "options.namedCurve")?;
            let encoding = get(options, "paramEncoding")?;
            if !encoding.is_nullish() && !matches!(&encoding, Value::String(it) if *it == *"named")
            {
                let name = "options.paramEncoding";
                return Err(invalid_value(name, &encoding, "is invalid"));
            }
            simple(NewKey::Ec(
                Curve::named(&curve.to_string()).ok_or_else(invalid_curve)?,
            ))
        }
        "ed25519" => simple(NewKey::Ed25519),
        "x25519" => simple(NewKey::X25519),
        "ed448" => simple(NewKey::Ed448),
        "x448" => simple(NewKey::X448),
        "dh" => {
            check_object(options, "options")?;
            let make = exchange::key_maker(options)?;
            Ok(Box::new(move || {
                let [prime, generator, key] = make()?;
                let parameters = groups::sequence(&[&prime, &generator]);
                parameters
                    .and_then(|parameters| Private::in_group(false, parameters, key)?.to_der())
                    .ok_or("Key generation failed")
            }))
        }
        _ => Err(invalid_value("type", kind, "must be a supported key type")),
    }
}
