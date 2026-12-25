//! Keys in groups of numbers modulo a prime: those of DSA and of the Diffie-Hellman key exchange.

use crypto_bigint::{BoxedUint, Integer, Resize};
use dsa::{Components, Signature, SigningKey, VerifyingKey};
use getrandom::SysRng;
use pkcs8::der::{Decode, Encode, asn1::UintRef};
use rsa::signature::hazmat::{PrehashVerifier, RandomizedPrehashSigner};

use crate::{
    crypto::digests::Algorithm,
    primes::{padded, power_of, prime_among},
};

fn number(bytes: &[u8]) -> BoxedUint {
    BoxedUint::from_be_slice_vartime(bytes)
}

fn bytes(number: &BoxedUint) -> Vec<u8> {
    padded(
        number,
        number.bit_width_vartime().div_ceil(8).max(1) as usize,
    )
}

/// Numbers in a sequence in DER.
pub fn sequence(numbers: &[&[u8]]) -> Option<Vec<u8>> {
    let numbers: Result<Vec<_>, _> = numbers.iter().map(|number| UintRef::new(number)).collect();
    numbers.ok()?.to_der().ok()
}

/// One number in DER.
pub fn integer(number: &[u8]) -> Option<Vec<u8>> {
    UintRef::new(number).ok()?.to_der().ok()
}

/// The bytes of a number in DER.
pub fn from_integer(der: &[u8]) -> Option<Vec<u8>> {
    Some(UintRef::from_der(der).ok()?.as_bytes().to_vec())
}

/// The parameters of a key, and its public or its private number.
pub struct GroupKey {
    /// The parameters in DER, which may say more than what is used here.
    pub parameters: Vec<u8>,
    pub number: Vec<u8>,
    prime: BoxedUint,
    /// What the order of the group is, which only DSA needs.
    divisor: Option<BoxedUint>,
    generator: BoxedUint,
}

impl GroupKey {
    fn new(parameters: Vec<u8>, key: Vec<u8>, has_divisor: bool) -> Option<Self> {
        let numbers = Vec::<UintRef<'_>>::from_der(&parameters).ok()?;
        let mut numbers = numbers.iter().map(|one| number(one.as_bytes()));
        let prime = numbers.next()?;
        let divisor = if has_divisor {
            Some(numbers.next()?)
        } else {
            None
        };
        let generator = numbers.next()?;
        let is_odd = bool::from(prime.is_odd());
        (is_odd && (512..=16_384).contains(&prime.bit_width_vartime())).then_some(Self {
            parameters,
            number: key,
            prime,
            divisor,
            generator,
        })
    }

    /// A key of DSA, whose parameters are a prime, a divisor of the number below it and a
    /// generator.
    pub fn dsa(parameters: Vec<u8>, key: Vec<u8>) -> Option<Self> {
        let key = Self::new(parameters, key, true)?;
        matches!(key.divisor.as_ref()?.bit_width_vartime(), 160 | 224 | 256).then_some(key)
    }

    /// A key of the Diffie-Hellman key exchange, whose parameters are a prime and a generator.
    pub fn dh(parameters: Vec<u8>, key: Vec<u8>) -> Option<Self> {
        Self::new(parameters, key, false)
    }

    /// The public key of a private one.
    pub fn public(&self) -> Option<Self> {
        let power = power_of(&self.generator, &number(&self.number), &self.prime)?;
        Some(Self {
            parameters: self.parameters.clone(),
            number: bytes(&power),
            prime: self.prime.clone(),
            divisor: self.divisor.clone(),
            generator: self.generator.clone(),
        })
    }

    /// How many bits the prime and the divisor have.
    pub fn bits(&self) -> [u32; 2] {
        let divisor = self.divisor.as_ref();
        [
            self.prime.bit_width_vartime(),
            divisor.map_or(0, BoxedUint::bit_width_vartime),
        ]
    }

    /// The secret that this private key shares with a public one, as long as the prime.
    pub fn agree(&self, public: &Self) -> Result<Vec<u8>, &'static str> {
        const FAILED: &str = "failed during derivation";
        if self.prime != public.prime || self.generator != public.generator {
            return Err("mismatching domain parameters");
        }
        let other = number(&public.number);
        let one = BoxedUint::one();
        let last = self.prime.wrapping_sub(&one);
        let is_trivial = |number: &BoxedUint| *number <= one || *number >= last;
        if is_trivial(&other) {
            return Err(FAILED);
        }
        let secret = power_of(&other, &number(&self.number), &self.prime).ok_or(FAILED)?;
        if is_trivial(&secret) {
            return Err(FAILED);
        }
        Ok(padded(
            &secret,
            self.prime.bit_width_vartime().div_ceil(8) as usize,
        ))
    }

    fn divisor_size(&self) -> usize {
        self.bits()[1].div_ceil(8) as usize
    }

    fn verifying(&self, public: &[u8]) -> Option<VerifyingKey> {
        let components = Components::from_components_unchecked(
            self.prime.clone(),
            self.divisor.clone()?,
            self.generator.clone(),
        );
        VerifyingKey::from_components(components.ok()?, number(public)).ok()
    }

    /// Signs a hash with DSA: the two numbers of the signature after each other.
    pub fn sign(&self, hash: &[u8]) -> Option<Vec<u8>> {
        let verifying = self.verifying(&self.public()?.number)?;
        let key = SigningKey::from_components(verifying, number(&self.number)).ok()?;
        let signature: Signature = key.sign_prehash_with_rng(&mut SysRng, hash).ok()?;
        let size = self.divisor_size();
        let mut bytes = padded(signature.r(), size);
        bytes.extend(padded(signature.s(), size));
        Some(bytes)
    }

    /// Whether a signature is of a hash. Its numbers are in DER or after each other.
    pub fn verify(&self, hash: &[u8], signature: &[u8], is_der: bool) -> bool {
        let size = self.divisor_size();
        let signature = if is_der {
            super::signature_from_der(signature, size)
        } else {
            (signature.len() == size * 2).then(|| signature.to_vec())
        };
        signature.is_some_and(|signature| {
            let (first, second) = signature.split_at(size);
            Signature::from_components(number(first), number(second)).is_some_and(|signature| {
                self.verifying(&self.number)
                    .is_some_and(|key| key.verify_prehash(hash, &signature).is_ok())
            })
        })
    }

    /// A new private key of DSA. The error is what OpenSSL says about sizes that it doesn't have.
    pub fn generate_dsa(bits: usize, divisor_bits: usize) -> Result<Self, &'static str> {
        const FAILED: &str = "error:030000E9:digital envelope routines::provider keymgmt failure";
        let divisor_bits = match divisor_bits {
            0 if bits >= 2048 => 256,
            0 => 160,
            bits @ (160 | 224 | 256) => bits,
            _ => return Err(FAILED),
        };
        if !(512..=10_000).contains(&bits) {
            return Err(FAILED);
        }
        // OpenSSL makes primes of whole blocks of 64 bits.
        let bits = bits.next_multiple_of(64);
        if bits < 1024 {
            return Err("error:05000072:dsa routines::bad ffc parameters");
        }
        let [bits, divisor_bits] =
            [bits, divisor_bits].map(|bits| u32::try_from(bits).unwrap_or(0));
        Self::generate_with(bits, divisor_bits).ok_or(FAILED)
    }

    fn generate_with(bits: u32, divisor_bits: u32) -> Option<Self> {
        let one = BoxedUint::one();
        let any = one.clone();
        let divisor = prime_among(divisor_bits, false, &any.to_nz().into_option()?, &one);
        let twice = divisor.concatenating_add(&divisor).to_nz().into_option()?;
        let prime = prime_among(bits, false, &twice, &one);
        let last = prime.wrapping_sub(&one);
        let exponent = last.wrapping_div_vartime(
            &divisor
                .clone()
                .resize(last.bits_precision())
                .to_nz()
                .into_option()?,
        );
        let mut base = 2_u64;
        let generator = loop {
            let power = power_of(&BoxedUint::from(base), &exponent, &prime)?;
            if power > one {
                break power;
            }
            base += 1;
        };
        // More bits than the divisor has, so that no number is more likely than another.
        let mut random = vec![0; divisor_bits.div_ceil(8) as usize + 8];
        getrandom::fill(&mut random).ok()?;
        let below = divisor.wrapping_sub(&one).to_nz().into_option()?;
        let private = number(&random).rem(&below).wrapping_add(&one);
        let parameters = sequence(
            &[&prime, &divisor, &generator]
                .map(bytes)
                .each_ref()
                .map(Vec::as_slice),
        )?;
        Self::dsa(parameters, bytes(&private))
    }
}

/// Whether OpenSSL signs hashes of this function with DSA.
pub fn is_allowed(algorithm: Algorithm) -> bool {
    !matches!(
        algorithm,
        Algorithm::Blake2b512
            | Algorithm::Blake2s256
            | Algorithm::Md5
            | Algorithm::Ripemd160
            | Algorithm::Shake128
            | Algorithm::Shake256
    )
}
