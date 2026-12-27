//! The Diffie-Hellman key exchange of `node:crypto`, in groups of numbers modulo a prime. It does
//! what OpenSSL does, also with parameters that aren't good.
//!
//! Numbers are bytes with the largest first, without the zeros they start with.

use std::cell::{OnceCell, RefCell};

use crypto_bigint::{BoxedUint, NonZero};
use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Throw, Value};

use crate::{
    buffer::{Encoding, encode},
    common::get,
    crypto::common::{INT32, crypto_error, encoded, fill, is_buffer, openssl_error, to_bytes},
    errors::{check_integer, check_string, invalid_type},
    optional::provide_part,
    primes::{is_prime, new_prime, padded, power_of},
    util::types::is_view,
};

/// The digits of pi after the first two bits, which the primes of RFC 2409 and RFC 3526 have in
/// their middle.
const PI: &str = "yQ/aoiFowjTExmKLgNwc0SkCTgiKZ8x0Agu+pjsTmyJRSgh5jjQE3e+VGbPNOkMbMCsKbfJfFDdP4TVtbVHCReSFtXZiXn7G\
    9ExC6aY37WsL/1y29Aa37e44a/taiZ+lrp8kEXxLH+ZJKGZR7ORbPcIAfLihY78FmNpINhxV05ppFj+o/STPX4NlXSPco62W\
    HGLzViCFUrue1SkHcJaWbWcMNU5KvJgE8XRsCMoYIXwykF5GLjbOO+OedywYDoYDmyeDouwHoo+1xV3wb0xSyd4ry/aVWBcY\
    OZVJfOqVauUV0iYYmPoFEBVyjlqKqsQtrTMXDQRQejOoVSGr3xy6ZOz7hQRY2+8KiupxV10GDH2zlw+FpuHkx6v1rozbCTPX\
    HoyU4EolYZ3O49ImGtLua/Ev+gbZighk2HYCcz7IamRSHysYF3sgDLvhF1d6YV1sdwmIwLrZRuII4k+gdOWrMUPbW/zg/RCO\
    S4LRIKkhCAEacjwSp4fm14hxmhC9ulsmmcMnGGr04jwalGg0thUL2iWD6coq1Ezo27vC2wTejvkujvwUH77Kpih8WUdOa8Bd\
    mbKWT6CQw6IjO6GGUVvn7R9hKXDO4tevuBvddiFwSBzQBpEn1bBaqZO06piNj93Bhv+33JCmwI9N9DXJNAKEkjbD+rTSfHAm\
    wdTcsmAmRt7JdR52Pbo3vfj/lAatnlMO5ds4L0EwAa6walPtkCfYMReXJ7CGWokY2j7b68+bFO1Ezmy6ztS7G9t/FEfmzCVL\
    MyBRUSvXr0JvuPQBN4zSv1mDygHGS5Ls8DLqFdFyHQP0gtfObnT+9tVecC9GmAyCtahAMZALHJ5Z58l/vsfo8yOpen42zIi+\
    Dx1Ft/9YWsVL1AeyK0FUqsyPbX6/SOHYFMxe0g+AN+CnlxXu8pvjKAah1Yu3xdp29VCqPYofv/DrGcyxoxPVXNpWyewu8pYy\
    OH/o1248BGgEPo9mP0hg7hK/LVsLdHTW5pT5Hm2+EVl0o5JvEv7l5Dh3fLapMt+M2L7E0HO5Mbo7yDK2jZ3TAHQfp7+K/Eft\
    JXb2k2ukJGY6q2OcWuT1aDQjtHQr8cl4I48Wy+OdZS3j/bi+/ISK2SIiLgSkA3wHE+tXqBoj8Mc0c/xkbOowa0vLyIYvg4Xd\
    +p1Lf6LAh+h5aDMD7VvdOgYrPPWzonimbSoT+D9E+C3fMQ7gdKtqNkWX6JmgJV3BZPMcxQhGhR35q0gZXe1+obHVEL1+501z\
    +vNrwx7Pomg1kEb064efkkAJQ4tIHGzXiJoALtXuOCvJGQ2m/AJuR5VY5EdWd+mqnjBQ4nZWlN/IH1bogLlucWDJgN2YpXPq";

/// The primes' names, bits and what is added to the digits.
const GROUPS: [(&str, u32, u64); 8] = [
    ("modp1", 768, 149_686),
    ("modp2", 1024, 129_093),
    ("modp5", 1536, 741_804),
    ("modp14", 2048, 124_476),
    ("modp15", 3072, 1_690_314),
    ("modp16", 4096, 240_904),
    ("modp17", 6144, 929_484),
    ("modp18", 8192, 4_743_158),
];

/// How many bits private keys have in the groups that OpenSSL knows by their prime.
const KEY_BITS: [(u32, u32); 6] = [
    (1536, 200),
    (2048, 225),
    (3072, 275),
    (4096, 325),
    (6144, 375),
    (8192, 400),
];

/// The generator of all known groups.
const TWO: &[u8] = &[2];
const LEAST_BITS: u32 = 512;
const MOST_BITS: u32 = 10_000;

fn number(bytes: &[u8]) -> BoxedUint {
    BoxedUint::from_be_slice_vartime(bytes)
}

fn trimmed(mut bytes: Vec<u8>) -> Vec<u8> {
    let zeros = bytes.iter().take_while(|byte| **byte == 0).count();
    bytes.drain(..zeros);
    bytes
}

fn bits_of(bytes: &[u8]) -> u32 {
    let Some(first) = bytes.first() else {
        return 0;
    };
    let bits = u32::try_from(bytes.len() * 8).unwrap_or(u32::MAX);
    bits - first.leading_zeros()
}

fn is_odd(bytes: &[u8]) -> bool {
    bytes.last().is_some_and(|last| last % 2 == 1)
}

/// The digits of pi and what is added to them, between 64 bits that are set on either side.
fn group_prime(bits: u32, added: u64) -> Vec<u8> {
    let digits = encode(&PI.into(), Encoding::Base64);
    let mut prime = vec![0xff; 8];
    prime.extend_from_slice(&digits[..bits as usize / 8 - 16]);
    let mut carry = added - 1;
    for byte in prime.iter_mut().rev() {
        carry += u64::from(*byte);
        *byte = carry.to_le_bytes()[0];
        carry >>= 8;
    }
    prime.extend_from_slice(&[0xff; 8]);
    prime
}

fn group_named(name: &str) -> Completion<Vec<u8>> {
    let name = name.to_lowercase();
    let group = GROUPS.iter().find(|(own, ..)| *own == name);
    let group = group.ok_or_else(|| crypto_error("UNKNOWN_DH_GROUP", "Unknown DH group"))?;
    Ok(group_prime(group.1, group.2))
}

/// The bits of private keys if a prime is one that OpenSSL knows.
fn known_key_bits(prime: &[u8]) -> Option<u32> {
    let bits = bits_of(prime);
    let key = KEY_BITS.iter().find(|(own, _)| *own == bits)?.1;
    let group = GROUPS.iter().find(|(_, own, _)| *own == bits)?;
    (group_prime(group.1, group.2) == prime).then_some(key)
}

/// What is wrong with parameters, as a set of flags.
fn problems_of(prime: &[u8], generator: &[u8]) -> Completion<i32> {
    const NOT_PRIME: i32 = 1;
    const NOT_SAFE_PRIME: i32 = 2;
    const BAD_GENERATOR: i32 = 8;
    const TOO_SMALL: i32 = 128;
    const TOO_LARGE: i32 = 256;
    let bits = bits_of(prime);
    if bits > 32_768 {
        return Err(failed("Checking DH parameters failed"));
    }
    if generator == TWO && known_key_bits(prime).is_some() {
        return Ok(0);
    }
    let [p, g] = [prime, generator].map(number);
    let mut problems = 0;
    if !is_odd(prime) {
        problems |= NOT_PRIME;
    }
    if g < BoxedUint::from(2_u32) || p.is_zero().into() || g >= less_one(&p) {
        problems |= BAD_GENERATOR;
    }
    if bits < LEAST_BITS {
        problems |= TOO_SMALL;
    }
    if bits > MOST_BITS {
        problems |= TOO_LARGE;
    }
    let half = p.unbounded_shr_vartime(1);
    if !is_prime(p, 0) {
        problems |= NOT_PRIME;
    } else if !is_prime(half, 0) {
        problems |= NOT_SAFE_PRIME;
    }
    Ok(problems)
}

fn less_one(number: &BoxedUint) -> BoxedUint {
    number.wrapping_sub(BoxedUint::one())
}

fn failed(message: &str) -> Throw {
    crypto_error("OPERATION_FAILED", message)
}

fn routines(number: &str, reason: &str) -> Throw {
    openssl_error(number, "Diffie-Hellman routines", reason)
}

fn bad_generator() -> Throw {
    routines("02800065", "bad generator")
}

/// How many bits private keys have if the prime is new, by how hard it is to undo the power.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it's a few hundred"
)]
fn key_bits(bits: u32) -> u32 {
    let strength = match bits {
        2048 => 112,
        3072 => 128,
        4096 => 152,
        6144 => 176,
        7680 => 192,
        8192 => 200,
        bits => {
            let size = f64::from(bits) * std::f64::consts::LN_2;
            let log = size.ln();
            let strength = 1.923_f64.mul_add((size * log * log).cbrt(), -4.69);
            let strength = strength / std::f64::consts::LN_2;
            ((strength + 4.0) / 8.0) as u32 * 8
        }
    };
    (2 * strength).next_multiple_of(25)
}

/// A new prime of that many bits, for which the generator makes many numbers.
fn prime_for(bits: u32, generator: f64) -> Vec<u8> {
    let (add, rem) = if generator.total_cmp(&2.0).is_eq() {
        (24_u32, 23_u32)
    } else if generator.total_cmp(&5.0).is_eq() {
        (60, 59)
    } else {
        (12, 11)
    };
    let add = NonZero::new(BoxedUint::from(add)).into_option();
    let prime = new_prime(bits, true, add.as_ref(), &BoxedUint::from(rem));
    trimmed(prime.unwrap_or_default())
}

/// The bytes of an integer.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it is one and isn't negative"
)]
fn integer_bytes(integer: f64) -> Vec<u8> {
    trimmed((integer as u64).to_be_bytes().to_vec())
}

/// The parameters and keys. One that is zero has no bytes, and only making keys uses it.
struct Exchange {
    prime: Vec<u8>,
    generator: Vec<u8>,
    /// Those of a prime that is new.
    key_bits: Option<u32>,
    private: Option<Vec<u8>>,
    public: Option<Vec<u8>>,
}

impl Exchange {
    fn new(prime: Vec<u8>, generator: Vec<u8>, key_bits: Option<u32>) -> Self {
        Self {
            prime,
            generator,
            key_bits,
            private: None,
            public: None,
        }
    }

    fn power(&self, base: &[u8], exponent: &BoxedUint) -> Option<Vec<u8>> {
        let power = power_of(&number(base), exponent, &number(&self.prime))?;
        Some(padded(&power, self.prime.len()))
    }

    /// A new private key.
    fn new_private(&self) -> Vec<u8> {
        // Whether the highest bit is always set.
        let (bits, is_highest_set) = match self.key_bits {
            Some(bits) => (bits, true),
            None => match known_key_bits(&self.prime).filter(|_| self.generator == TWO) {
                Some(bits) => (bits, false),
                None => (bits_of(&self.prime) - 2, true),
            },
        };
        let highest = 1_u8 << ((bits - 1) % 8);
        loop {
            let mut bytes = vec![0; bits.div_ceil(8) as usize];
            fill(&mut bytes);
            bytes[0] &= highest | (highest - 1);
            if is_highest_set {
                bytes[0] |= highest;
            }
            let key = trimmed(bytes);
            if !key.is_empty() {
                return key;
            }
        }
    }

    /// Makes the keys, of which the private one stays if there is one.
    fn generate(&mut self) -> Result<Vec<u8>, &'static str> {
        const FAILED: &str = "Key generation failed";
        if !(LEAST_BITS..=MOST_BITS).contains(&bits_of(&self.prime)) || !is_odd(&self.prime) {
            return Err(FAILED);
        }
        let private = match self.private.take() {
            Some(private) => private,
            None => self.new_private(),
        };
        let public = self.power(&self.generator, &number(&private));
        self.private = Some(private);
        let public = trimmed(public.ok_or(FAILED)?);
        self.public = Some(public.clone());
        Ok(public)
    }

    fn check(&self, key: &[u8]) -> Completion<()> {
        let [other, prime] = [key, self.prime.as_slice()].map(number);
        if other <= BoxedUint::one() {
            return Err(js::coded_error(
                ErrorKind::Range,
                "ERR_CRYPTO_INVALID_KEYLEN",
                "Supplied key is too small",
            ));
        }
        let is_fine = !bool::from(prime.is_zero())
            && other < less_one(&prime)
            && (known_key_bits(&self.prime).is_none()
                || self
                    .power(key, &prime.unbounded_shr_vartime(1))
                    .is_some_and(|power| trimmed(power) == [1]));
        if is_fine {
            return Ok(());
        }
        Err(js::coded_error(
            ErrorKind::Range,
            "ERR_CRYPTO_INVALID_KEYTYPE",
            "Unspecified validation error",
        ))
    }

    fn compute(&self, key: &[u8]) -> Completion<Vec<u8>> {
        self.check(key)?;
        // OpenSSL fails for all of these, which Node doesn't tell.
        let bits = bits_of(&self.prime);
        if bits < LEAST_BITS {
            return Ok(vec![0; self.prime.len()]);
        }
        let Some(private) = &self.private else {
            return Ok(Vec::new());
        };
        if bits > MOST_BITS || !is_odd(&self.prime) {
            return Ok(Vec::new());
        }
        let secret = self.power(key, &number(private)).unwrap_or_default();
        let own = number(&secret);
        let is_bad = own <= BoxedUint::one() || own == less_one(&number(&self.prime));
        Ok(if is_bad { Vec::new() } else { secret })
    }
}

type Own = RefCell<Exchange>;

fn this(this: &Value) -> Completion<&Own> {
    js::host_data(this).ok_or_else(|| {
        js::type_error("Cannot read properties of undefined (reading 'Symbol(kHandle)')")
    })
}

fn create(prototype: &Object, exchange: Exchange, problems: i32) -> Value {
    let object = js::host_object(&prototype.into(), Box::new(RefCell::new(exchange)));
    object.define_value("verifyError", problems, Attributes::ENUMERABLE);
    object.into()
}

thread_local! {
    static CLASSES: OnceCell<[(Object, Object); 2]> = const { OnceCell::new() };
}

/// `DiffieHellman` and `DiffieHellmanGroup`.
fn class(index: usize) -> Completion<(Object, Object)> {
    if let Some(classes) = CLASSES.with(|own| own.get().cloned()) {
        return Ok(classes[index].clone());
    }
    let free = js::native_class("DiffieHellman", 4, None, |call| {
        let (exchange, problems) = of_parameters(call)?;
        construct(call, 0, exchange, problems)
    })?;
    let group = js::native_class("DiffieHellmanGroup", 1, None, |call| {
        construct(call, 1, of_group(call)?, 0)
    })?;
    let methods: [(&str, &str, u32, js::Code); 6] = [
        ("generateKeys", "dhGenerateKeys", 1, |call| {
            let public = this(call.this)?.borrow_mut().generate();
            encoded(public.map_err(failed)?, call.borrowed(0))
        }),
        ("computeSecret", "dhComputeSecret", 3, |call| {
            let own = this(call.this)?;
            let key = to_bytes(call.borrowed(0), "key", call.borrowed(1))?;
            let secret = own.borrow().compute(&trimmed(key))?;
            encoded(secret, call.borrowed(2))
        }),
        ("getPrime", "dhGetPrime", 1, |call| {
            let prime = this(call.this)?.borrow().prime.clone();
            if prime.is_empty() {
                return Err(crypto_error("INVALID_STATE", "p is null"));
            }
            encoded(prime, call.borrowed(0))
        }),
        ("getGenerator", "dhGetGenerator", 1, |call| {
            encoded(
                this(call.this)?.borrow().generator.clone(),
                call.borrowed(0),
            )
        }),
        ("getPublicKey", "dhGetPublicKey", 1, |call| {
            shown_key(this(call.this)?.borrow().public.as_ref(), "public", call)
        }),
        ("getPrivateKey", "dhGetPrivateKey", 1, |call| {
            shown_key(this(call.this)?.borrow().private.as_ref(), "private", call)
        }),
    ];
    for (name, own_name, length, code) in methods {
        let method = js::native_method(own_name, length, code);
        for (_, prototype) in [&free, &group] {
            prototype.define_value(name, method.clone(), Attributes::ALL);
        }
    }
    free.1.define_functions(&[
        ("setPublicKey", 2, |call| {
            let key = trimmed(to_bytes(call.borrowed(0), "key", call.borrowed(1))?);
            this(call.this)?.borrow_mut().public = Some(key);
            Ok(call.this.clone())
        }),
        ("setPrivateKey", 2, |call| {
            let key = trimmed(to_bytes(call.borrowed(0), "key", call.borrowed(1))?);
            this(call.this)?.borrow_mut().private = Some(key);
            Ok(call.this.clone())
        }),
    ]);
    Ok(CLASSES.with(|own| own.get_or_init(|| [free, group])[index].clone()))
}

fn shown_key(key: Option<&Vec<u8>>, kind: &str, call: &Call<'_>) -> Completion {
    match key {
        Some(key) if !key.is_empty() => encoded(key.clone(), call.borrowed(0)),
        _ => {
            let message = format!("No {kind} key - did you forget to generate one?");
            Err(crypto_error("INVALID_STATE", &message))
        }
    }
}

fn construct(call: &Call<'_>, index: usize, exchange: Exchange, problems: i32) -> Completion {
    let prototype = class(index)?.1;
    let prototype = match call.new_target {
        Some(_) => js::prototype_for(call, &prototype)?,
        None => prototype,
    };
    Ok(create(&prototype, exchange, problems))
}

fn check_kind(value: &Value, name: &str) -> Completion<()> {
    if matches!(value, Value::String(_)) || is_buffer(value) {
        return Ok(());
    }
    let expected = "one of type number or string or an instance of ArrayBuffer, Buffer, \
                    TypedArray, or DataView";
    Err(invalid_type(name, expected, value))
}

fn is_encoding(value: &Value) -> bool {
    let Value::String(name) = value else {
        return false;
    };
    *name == *"buffer" || (!name.is_empty() && Encoding::named(name).is_some())
}

/// The arguments `(sizeOrKey, keyEncoding, generator, genEncoding)`, of which the second can be
/// left out.
fn of_parameters(call: &Call<'_>) -> Completion<(Exchange, i32)> {
    let [key, mut encoding, mut generator, mut generator_encoding] =
        [0, 1, 2, 3].map(|index| call.borrowed(index));
    let size = match key {
        Value::Number(_) => Some(check_integer(key, "sizeOrKey", -INT32 - 1.0, INT32)?),
        key => {
            check_kind(key, "sizeOrKey")?;
            None
        }
    };
    if js::to_boolean(encoding) && !is_encoding(encoding) {
        (generator_encoding, generator, encoding) = (generator, encoding, &Value::Undefined);
    }
    let prime = match size {
        None => trimmed(to_bytes(key, "sizeOrKey", encoding)?),
        Some(_) => Vec::new(),
    };
    let (root, small_root) = if js::to_boolean(generator) {
        if let Value::Number(_) = generator {
            let own = check_integer(generator, "generator", -INT32 - 1.0, INT32)?;
            (integer_bytes(own.max(0.0)), Some(own))
        } else {
            check_kind(generator, "generator")?;
            let own = to_bytes(generator, "generator", generator_encoding)?;
            (trimmed(own), None)
        }
    } else {
        (TWO.to_vec(), Some(2.0))
    };
    if let Some(size) = size {
        if size < 2.0 {
            return Err(routines("0280007E", "modulus too small"));
        }
        if small_root.is_none() {
            let message = "Second argument must be an int32";
            return Err(js::coded_error(
                ErrorKind::Type,
                "ERR_INVALID_ARG_TYPE",
                message,
            ));
        }
    }
    if root.is_empty() || root == [1] {
        return Err(bad_generator());
    }
    let (Some(size), Some(generator)) = (size, small_root) else {
        let problems = problems_of(&prime, &root)?;
        return Ok((Exchange::new(prime, root, None), problems));
    };
    if !(f64::from(LEAST_BITS)..=f64::from(MOST_BITS)).contains(&size) {
        let message = "Invalid DH parameters";
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_INVALID_ARG_VALUE",
            message,
        ));
    }
    let bits = js::to_uint32(&size.into())?;
    let prime = prime_for(bits, generator);
    Ok((Exchange::new(prime, root, Some(key_bits(bits))), 0))
}

fn of_group(call: &Call<'_>) -> Completion<Exchange> {
    let Value::String(name) = call.borrowed(0) else {
        let message = "Group name must be a string";
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_INVALID_ARG_TYPE",
            message,
        ));
    };
    let prime = group_named(&name.to_string())?;
    Ok(Exchange::new(prime, TWO.to_vec(), None))
}

/// The prime, the generator and the private number of a new key, or why there is none.
pub(crate) type NewKey = Result<[Vec<u8>; 3], &'static str>;

const TOO_SMALL: &str = "error:0280007E:Diffie-Hellman routines::modulus too small";
const TOO_LARGE: &str = "error:02800067:Diffie-Hellman routines::modulus too large";

fn check_size(bits: f64) -> Result<(), &'static str> {
    if bits < f64::from(LEAST_BITS) {
        return Err(TOO_SMALL);
    }
    if bits > f64::from(MOST_BITS) {
        return Err(TOO_LARGE);
    }
    Ok(())
}

fn new_key(mut exchange: Exchange) -> NewKey {
    if !is_odd(&exchange.prime) {
        return Err("error:0180006C:bignum routines::no inverse");
    }
    exchange.generate()?;
    let Exchange {
        prime,
        generator,
        private,
        ..
    } = exchange;
    Ok([prime, generator, private.unwrap_or_default()])
}

fn incompatible(first: &str, second: &str) -> Throw {
    let message =
        format!("Option \"{first}\" cannot be used in combination with option \"{second}\"");
    js::coded_error(ErrorKind::Type, "ERR_INCOMPATIBLE_OPTION_PAIR", &message)
}

/// Checks the options of a new key of the type `dh`, and returns the function that makes it.
pub(crate) fn key_maker(options: &Value) -> Completion<Box<dyn FnOnce() -> NewKey + Send>> {
    let [group, length, prime, generator] = [
        get(options, "group")?,
        get(options, "primeLength")?,
        get(options, "prime")?,
        get(options, "generator")?,
    ];
    if !group.is_nullish() {
        for (name, other) in [
            ("prime", &prime),
            ("primeLength", &length),
            ("generator", &generator),
        ] {
            if !other.is_nullish() {
                return Err(incompatible("group", name));
            }
        }
        let prime = group_named(&check_string(&group, "options.group")?.to_string())?;
        return Ok(Box::new(move || {
            new_key(Exchange::new(prime, TWO.to_vec(), None))
        }));
    }
    let mut bits = 0.0;
    if !prime.is_nullish() {
        if !length.is_nullish() {
            return Err(incompatible("prime", "primeLength"));
        }
        if !is_view(&prime) {
            let expected = "an instance of Buffer, TypedArray, or DataView";
            return Err(invalid_type("options.prime", expected, &prime));
        }
    } else if !length.is_nullish() {
        bits = check_integer(&length, "options.primeLength", 0.0, INT32)?;
    } else {
        let message = "At least one of the group, prime, or primeLength options is required";
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_MISSING_OPTION",
            message,
        ));
    }
    let root = if generator.is_nullish() {
        2.0
    } else {
        check_integer(&generator, "options.generator", 0.0, INT32)?
    };
    let base = integer_bytes(root);
    if !prime.is_nullish() {
        let prime = trimmed(js::with_bytes(&prime, <[u8]>::to_vec).unwrap_or_default());
        return Ok(Box::new(move || {
            check_size(f64::from(bits_of(&prime)))?;
            new_key(Exchange::new(prime, base, None))
        }));
    }
    let bits_wanted = js::to_uint32(&bits.into())?;
    Ok(Box::new(move || {
        check_size(bits)?;
        if root < 2.0 {
            return Err("error:02800065:Diffie-Hellman routines::bad generator");
        }
        let prime = prime_for(bits_wanted, root);
        new_key(Exchange::new(prime, base, Some(key_bits(bits_wanted))))
    }))
}

fn make_exports() -> Completion<Object> {
    let exports = Object::new();
    for (index, name) in ["DiffieHellman", "DiffieHellmanGroup"]
        .into_iter()
        .enumerate()
    {
        exports.define_value(name, class(index)?.0, Attributes::ALL);
    }
    exports.define_functions(&[
        ("createDiffieHellman", 4, |call| {
            let (exchange, problems) = of_parameters(call)?;
            Ok(create(&class(0)?.1, exchange, problems))
        }),
        ("createDiffieHellmanGroup", 1, |call| {
            Ok(create(&class(1)?.1, of_group(call)?, 0))
        }),
    ]);
    provide_part("diffieHellman".into(), (&exports).into());
    Ok(exports)
}

/// The functions and classes of `node:crypto` for the exchange, which are part of it from then on.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(crate::exports!(make_exports()?).into())
}
