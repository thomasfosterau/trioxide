//! Large primes and powers modulo one, for the primes and the Diffie-Hellman key exchange of
//! `node:crypto`.
//!
//! Numbers are bytes, with the largest first.

use std::fmt::Write as _;

use crypto_bigint::{
    BoxedUint, Limb, NonZero, Odd, RandomBits,
    modular::{BoxedMontyForm, BoxedMontyParams},
};
use crypto_primes::{
    Flavor,
    hazmat::{MillerRabin, SetBits, SmallFactorsSieveFactory},
    is_prime as passes, sieve_and_find,
};
use getrandom::{SysRng, rand_core::UnwrapErr};
use trioxide_ecma::{self as js, Call, Completion, ErrorKind, Object, Throw, Value};

use crate::{
    common::get,
    crypto::{
        common::{INT32, call_back_later, plain_error},
        derive::array_buffer,
    },
    errors::{
        check_boolean, check_function, check_integer, check_object, invalid_type, out_of_range,
    },
    optional::provide_part,
    reactor,
};

/// The bytes of a number that has at most `length` of them.
pub(crate) fn padded(number: &BoxedUint, length: usize) -> Vec<u8> {
    let own = number.to_be_bytes();
    let mut bytes = vec![0; length.saturating_sub(own.len())];
    bytes.extend_from_slice(&own[own.len().saturating_sub(length)..]);
    bytes
}

const fn flavor(is_safe: bool) -> Flavor {
    if is_safe { Flavor::Safe } else { Flavor::Any }
}

/// The odd primes that divide most numbers which aren't prime, without a long division.
fn small_primes() -> Vec<u32> {
    let mut primes: Vec<u32> = Vec::new();
    for candidate in (3..8192).step_by(2) {
        if primes.iter().all(|prime| candidate % prime != 0) {
            primes.push(candidate);
        }
    }
    primes
}

/// What is left of a number after each of the small primes is taken away as often as it can be.
fn residues(number: &BoxedUint, primes: &[u32]) -> Vec<u32> {
    let residue = |&prime: &u32| {
        let prime = NonZero::new(Limb::from(prime)).expect("primes aren't zero");
        u32::try_from(number.rem_limb(prime).0).expect("it is less than the prime")
    };
    primes.iter().map(residue).collect()
}

/// A prime that is `rem` more than a multiple of `add`. As in OpenSSL, this looks for ever if
/// there is none.
pub(crate) fn prime_among(
    bits: u32,
    is_safe: bool,
    add: &NonZero<BoxedUint>,
    rem: &BoxedUint,
) -> BoxedUint {
    let mut random = UnwrapErr(SysRng);
    let precision = bits.max(add.bits_precision()) + Limb::BITS;
    let primes = small_primes();
    let steps = residues(add, &primes);
    let most = bits.div_ceil(8) * 8;
    loop {
        let start = BoxedUint::random_bits_with_precision(&mut random, bits, precision);
        let start = start | (BoxedUint::one_with_precision(precision) << (bits - 1));
        let left = start.rem_vartime(add);
        let mut candidate = start.wrapping_sub(&left).wrapping_add(rem);
        if candidate.bit_width_vartime() < bits {
            candidate.wrapping_add_assign(add.as_ref());
        }
        let mut current = residues(&candidate, &primes);
        // Whether a small prime divides the number, or half of it. The number may be that prime.
        while candidate.bit_width_vartime() > 26
            && current
                .iter()
                .any(|&left| left == 0 || (is_safe && left == 1))
            && candidate.bit_width_vartime() <= most
        {
            candidate.wrapping_add_assign(add.as_ref());
            for ((left, step), prime) in current.iter_mut().zip(&steps).zip(&primes) {
                *left = (*left + step) % prime;
            }
        }
        if candidate.bit_width_vartime() <= most && passes(flavor(is_safe), &candidate) {
            return candidate;
        }
    }
}

/// A random prime of that many bits. The two highest are set, unless the prime should be `rem`
/// more than a multiple of `add`. Half of a safe prime is prime too.
pub(crate) fn new_prime(
    bits: u32,
    is_safe: bool,
    add: Option<&NonZero<BoxedUint>>,
    rem: &BoxedUint,
) -> Option<Vec<u8>> {
    let prime = if let Some(add) = add {
        prime_among(bits, is_safe, add, rem)
    } else {
        let mut random = UnwrapErr(SysRng);
        let flavor = flavor(is_safe);
        let sieve = SmallFactorsSieveFactory::new(flavor, bits, SetBits::TwoMsb).ok()?;
        let is_prime = |_: &mut _, candidate: &BoxedUint| passes(flavor, candidate);
        sieve_and_find(&mut random, sieve, is_prime).ok()??
    };
    Some(padded(&prime, bits.div_ceil(8) as usize))
}

/// Whether a number is prime, for all that is known. `checks` adds rounds with random numbers to
/// those that always run.
pub(crate) fn is_prime(candidate: BoxedUint, checks: usize) -> bool {
    if !passes(Flavor::Any, &candidate) {
        return false;
    }
    let Some(candidate) = Odd::new(candidate).into_option() else {
        return true;
    };
    // What always runs is proven to be right below this.
    if candidate.bit_width_vartime() <= 64 {
        return true;
    }
    let rounds = MillerRabin::new(candidate);
    let mut random = UnwrapErr(SysRng);
    (0..checks).all(|_| rounds.test_random_base(&mut random).is_probably_prime())
}

/// A power modulo an odd number, in a time that only depends on the length of the numbers.
pub(crate) fn power_of(
    base: &BoxedUint,
    exponent: &BoxedUint,
    modulus: &BoxedUint,
) -> Option<BoxedUint> {
    let modulus = Odd::new(modulus.clone()).into_option()?;
    let base = base.rem_vartime(modulus.as_nz_ref());
    let base = BoxedMontyForm::new(base, &BoxedMontyParams::new_vartime(modulus));
    Some(base.pow(exponent).retrieve())
}

const EXPECTED: &str =
    "of type bigint or an instance of ArrayBuffer, TypedArray, Buffer, or DataView";

/// A number that may also be a bigint.
fn number_of(value: &Value, name: &str) -> Completion<BoxedUint> {
    if let Value::BigInt(number) = value {
        if number.is_negative() {
            return Err(out_of_range(name, ">= 0", value));
        }
        let digits = number.to_text(16);
        let digit = |digit: u8| match digit {
            b'0'..=b'9' => digit - b'0',
            digit => digit - b'a' + 10,
        };
        let bytes: Vec<u8> = digits
            .as_bytes()
            .rchunks(2)
            .rev()
            .map(|pair| pair.iter().fold(0, |byte, &own| byte << 4 | digit(own)))
            .collect();
        return Ok(BoxedUint::from_be_slice_vartime(&bytes));
    }
    js::with_bytes(value, BoxedUint::from_be_slice_vartime)
        .ok_or_else(|| invalid_type(name, EXPECTED, value))
}

/// The bigint that bytes are, with the largest first.
pub(crate) fn to_bigint(bytes: &[u8]) -> Completion {
    let mut text = String::from("0x0");
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    Ok(js::to_bigint(&text.into())?.into())
}

/// What a new prime should be like.
struct Wanted {
    bits: u32,
    is_safe: bool,
    as_bigint: bool,
    add: Option<BoxedUint>,
    rem: BoxedUint,
}

fn small_range_error(message: &str) -> Throw {
    js::coded_error(ErrorKind::Range, "ERR_OUT_OF_RANGE", message)
}

impl Wanted {
    fn of(size: f64, options: &Value) -> Completion<Self> {
        check_object(options, "options")?;
        let flag = |key: &str| match get(options, key)? {
            Value::Undefined => Ok(false),
            value => check_boolean(&value, &format!("options.{key}")),
        };
        let is_safe = flag("safe")?;
        let as_bigint = flag("bigint")?;
        let number = |key: &str| match get(options, key)? {
            Value::Undefined => Ok(None),
            value => number_of(&value, &format!("options.{key}")).map(Some),
        };
        let add = number("add")?;
        let rem = number("rem")?;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "it was checked"
        )]
        let bits = size as u32;
        if let Some(add) = &add {
            if add.bit_width_vartime() > bits {
                return Err(small_range_error("invalid options.add"));
            }
            if rem.as_ref().is_some_and(|rem| add <= rem) {
                return Err(small_range_error("invalid options.rem"));
            }
        }
        let rem = rem.unwrap_or_else(|| BoxedUint::from(if is_safe { 3_u32 } else { 1 }));
        Ok(Self {
            bits,
            is_safe,
            as_bigint,
            add,
            rem,
        })
    }

    /// The function that finds the prime.
    fn finder(self) -> Completion<impl FnOnce() -> Option<Vec<u8>> + Send + 'static> {
        let Self {
            bits, is_safe, add, ..
        } = self;
        // OpenSSL sets the two highest bits, which leaves out the safe primes 5, 11 and 23.
        if bits < 2 || (add.is_none() && is_safe && bits < 6 && bits != 3) {
            return Err(plain_error(
                "error:01800076:bignum routines::bits too small",
            ));
        }
        let add = match add.map(NonZero::new) {
            None => None,
            Some(add) => Some(
                add.into_option()
                    .ok_or_else(|| plain_error("error:01800067:bignum routines::div by zero"))?,
            ),
        };
        Ok(move || new_prime(bits, is_safe, add.as_ref(), &self.rem))
    }
}

fn shown(prime: Option<Vec<u8>>, as_bigint: bool) -> Completion {
    let prime = prime.unwrap_or_default();
    if as_bigint {
        to_bigint(&prime)
    } else {
        Ok(array_buffer(prime))
    }
}

/// Calls back with `undefined` and a value.
fn succeed(callback: &Value, value: Value) -> Completion {
    js::call(callback, &Value::Undefined, &[Value::Undefined, value])
}

fn generate_prime(call: &Call<'_>) -> Completion {
    let size = check_integer(call.borrowed(0), "size", 1.0, INT32)?;
    let none = Value::from(Object::new());
    let (options, callback) = match call.borrowed(1) {
        options if options.as_callable().is_some() => (&none, options),
        options => (options, call.borrowed(2)),
    };
    check_function(callback, "callback")?;
    let wanted = Wanted::of(size, options)?;
    let as_bigint = wanted.as_bigint;
    let callback = callback.clone();
    match wanted.finder() {
        Ok(find) => reactor::perform("RANDOMPRIMEREQUEST", find, move |prime| {
            succeed(&callback, shown(prime, as_bigint)?)
        }),
        Err(error) => call_back_later("RANDOMPRIMEREQUEST", &callback, Err(error)),
    }
    Ok(Value::Undefined)
}

fn generate_prime_sync(call: &Call<'_>) -> Completion {
    let size = check_integer(call.borrowed(0), "size", 1.0, INT32)?;
    let none = Value::from(Object::new());
    let options = match call.borrowed(1) {
        Value::Undefined => &none,
        options => options,
    };
    let wanted = Wanted::of(size, options)?;
    let as_bigint = wanted.as_bigint;
    shown(wanted.finder()?(), as_bigint)
}

fn checks_of(options: &Value) -> Completion<usize> {
    if options.is_undefined() {
        return Ok(0);
    }
    check_object(options, "options")?;
    let checks = get(options, "checks")?;
    if checks.is_undefined() {
        return Ok(0);
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it was checked"
    )]
    let checks = check_integer(&checks, "options.checks", 0.0, INT32)? as usize;
    Ok(checks)
}

fn check_prime(call: &Call<'_>) -> Completion {
    let candidate = number_of(call.borrowed(0), "candidate")?;
    let (options, callback) = match call.borrowed(1) {
        options if options.as_callable().is_some() => (&Value::Undefined, options),
        options => (options, call.borrowed(2)),
    };
    check_function(callback, "callback")?;
    let checks = checks_of(options)?;
    let callback = callback.clone();
    reactor::perform(
        "CHECKPRIMEREQUEST",
        move || is_prime(candidate, checks),
        move |is_prime| succeed(&callback, is_prime.into()),
    );
    Ok(Value::Undefined)
}

/// The functions of `node:crypto` for primes, which are part of it from then on.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        exports.define_functions(&[
            ("checkPrime", 1, check_prime),
            ("checkPrimeSync", 1, |call| {
                let candidate = number_of(call.borrowed(0), "candidate")?;
                Ok(is_prime(candidate, checks_of(call.borrowed(1))?).into())
            }),
            ("generatePrime", 3, generate_prime),
            ("generatePrimeSync", 1, generate_prime_sync),
        ]);
        provide_part("primes".into(), (&exports).into());
        exports
    });
    Ok(exports.into())
}
