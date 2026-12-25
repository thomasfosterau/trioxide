//! `native:primes`: large primes and powers modulo one, for the primes and the Diffie-Hellman key
//! exchange of `node:crypto`.
//!
//! Numbers are bytes, with the largest first.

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
use trioxide_ecma::{self as js, Call, Completion, Value};

use crate::{buffer, reactor};

/// The number in the argument at `index`.
fn number(call: &Call<'_>, index: usize) -> BoxedUint {
    js::with_bytes(&call.argument(index), BoxedUint::from_be_slice_vartime)
        .unwrap_or_else(BoxedUint::zero)
}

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

/// `generate_prime(bits, isSafe, add, rem, done)`: a random prime of that many bits. The two
/// highest are set, unless the prime should be `rem` more than a multiple of `add`. Half of a
/// safe prime is prime too.
pub fn generate_prime(call: &Call<'_>) -> Completion {
    let bits = u32::try_from(crate::size(call, 0, 0)?).unwrap_or(u32::MAX);
    let is_safe = js::to_boolean(&call.argument(1));
    let add = NonZero::new(number(call, 2)).into_option();
    let rem = number(call, 3);
    let work = move || {
        let prime = if let Some(add) = add {
            prime_among(bits, is_safe, &add, &rem)
        } else {
            let mut random = UnwrapErr(SysRng);
            let flavor = flavor(is_safe);
            let sieve = SmallFactorsSieveFactory::new(flavor, bits, SetBits::TwoMsb).ok()?;
            let is_prime = |_: &mut _, candidate: &BoxedUint| passes(flavor, candidate);
            sieve_and_find(&mut random, sieve, is_prime).ok()??
        };
        Some(padded(&prime, bits.div_ceil(8) as usize))
    };
    Ok(reactor::run(&call.argument(4), work, |prime| {
        prime.map_or(Value::Undefined, buffer::create)
    }))
}

/// `is_prime(number, checks, done)`: whether a number is prime, for all that is known. `checks`
/// adds rounds with random numbers to those that always run.
pub fn is_prime(call: &Call<'_>) -> Completion {
    let candidate = number(call, 0);
    let checks = crate::size(call, 1, 0)?;
    let work = move || {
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
    };
    Ok(reactor::run(&call.argument(2), work, Value::from))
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

/// `power(base, exponent, modulus)`: with as many bytes as the modulus, which is odd.
pub fn power(call: &Call<'_>) -> Completion {
    let modulus = number(call, 2);
    let length = modulus.bit_width_vartime().div_ceil(8) as usize;
    let power = power_of(&number(call, 0), &number(call, 1), &modulus);
    Ok(power.map_or(Value::Undefined, |power| {
        buffer::create(padded(&power, length))
    }))
}
