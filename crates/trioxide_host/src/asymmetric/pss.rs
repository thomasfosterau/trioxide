//! RSASSA-PSS: signatures with RSA that have a random salt, and what a key says about its own.

use pkcs1::{ObjectIdentifier, RsaPssParams};
use pkcs8::{
    AlgorithmIdentifierRef,
    der::{Any, Decode, Encode, asn1::AnyRef},
    spki::AlgorithmIdentifier,
};
use rsa::{
    PrivateKey as RsaPrivateKey, PublicKey as RsaPublicKey, hazmat::rsa_encrypt,
    traits::PublicKeyParts,
};
use subtle::ConstantTimeEq;

use super::rsa::{algorithm_of, number, oid, raw, sized};
use crate::crypto::digests::Algorithm;

const MGF1: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.8");

const TOO_LARGE: &str = "data too large for key size";

/// How long a salt is: these, or a number of bytes.
const AS_THE_HASH: i32 = -1;
pub const AS_LONG_AS_FITS: i32 = -2;
const LONGEST: i32 = -3;
const AS_THE_HASH_AT_MOST: i32 = -4;

/// What the only signatures that a key makes are like.
#[derive(Clone, Copy)]
pub struct Limits {
    pub hash: Algorithm,
    /// The hash function that makes the mask.
    pub mask: Algorithm,
    /// The least bytes that a salt has.
    pub salt: u8,
}

impl Limits {
    pub fn from_der(der: &[u8]) -> Option<Self> {
        let parameters: RsaPssParams<Any> = RsaPssParams::from_der(der).ok()?;
        (parameters.mask_gen.oid == MGF1).then_some(())?;
        Some(Self {
            hash: algorithm_of(parameters.hash.oid)?,
            mask: algorithm_of(parameters.mask_gen.parameters?.oid)?,
            salt: parameters.salt_len,
        })
    }

    pub fn to_der(self) -> Option<Vec<u8>> {
        let identifier = |algorithm| {
            Some(AlgorithmIdentifierRef {
                oid: oid(algorithm)?,
                parameters: Some(AnyRef::NULL),
            })
        };
        let parameters = RsaPssParams {
            hash: identifier(self.hash)?,
            mask_gen: AlgorithmIdentifier {
                oid: MGF1,
                parameters: Some(identifier(self.mask)?),
            },
            salt_len: self.salt,
            trailer_field: pkcs1::TrailerField::default(),
        };
        parameters.to_der().ok()
    }
}

/// What a key of RSA is for.
#[derive(Clone, Copy)]
pub enum Purpose {
    Any,
    /// Only signatures with PSS, which the key may say something about.
    Pss(Option<Limits>),
}

/// How a signature is made.
#[derive(Clone, Copy)]
pub struct Scheme {
    hash: Algorithm,
    mask: Algorithm,
    /// As OpenSSL counts it.
    salt: i32,
}

impl Scheme {
    /// What a key with those limits makes, given what the program asks for.
    pub fn new(
        hash: Option<Algorithm>,
        salt: Option<i32>,
        limits: Option<Limits>,
        is_signing: bool,
    ) -> Result<Self, &'static str> {
        let hash = hash
            .or(limits.map(|limits| limits.hash))
            .unwrap_or(Algorithm::Sha256);
        if oid(hash).is_none() || limits.is_some_and(|limits| limits.hash != hash) {
            return Err("digest not allowed");
        }
        let least = limits.map(|limits| i32::from(limits.salt));
        let salt = salt.or(least).unwrap_or(AS_LONG_AS_FITS);
        let is_any = matches!(salt, AS_LONG_AS_FITS | AS_THE_HASH_AT_MOST);
        if salt < AS_THE_HASH_AT_MOST || (is_any && is_signing && least.is_some()) {
            return Err("invalid salt length");
        }
        let given = if salt == AS_THE_HASH {
            i32::try_from(hash.size()).unwrap_or(i32::MAX)
        } else {
            salt
        };
        if given >= 0 && least.is_some_and(|least| given < least) {
            return Err("pss saltlen too small");
        }
        Ok(Self {
            hash,
            mask: limits.map_or(hash, |limits| limits.mask),
            salt: given,
        })
    }

    fn digest(self, parts: &[&[u8]]) -> Vec<u8> {
        digest(self.hash, parts)
    }

    /// The hash of the data and the salt (§9.1.1, steps 5 and 6).
    fn salted(self, data: &[u8], salt: &[u8]) -> Vec<u8> {
        self.digest(&[&[0; 8], &self.digest(&[data]), salt])
    }

    /// Adds the mask of a hash, or takes it away (MGF1, §B.2.1).
    fn mask(self, seed: &[u8], bytes: &mut [u8]) {
        for (counter, block) in (0_u32..).zip(bytes.chunks_mut(self.mask.size())) {
            let mask = digest(self.mask, &[seed, &counter.to_be_bytes()]);
            for (byte, mask) in block.iter_mut().zip(mask) {
                *byte ^= mask;
            }
        }
    }

    pub fn sign(self, key: &RsaPrivateKey, data: &[u8]) -> Result<Vec<u8>, &'static str> {
        let (length, first) = encoded_length(key);
        let most = length.checked_sub(self.hash.size() + 2).ok_or(TOO_LARGE)?;
        let size = match self.salt {
            AS_LONG_AS_FITS | LONGEST => most,
            AS_THE_HASH_AT_MOST => most.min(self.hash.size()),
            size => usize::try_from(size).unwrap_or(usize::MAX),
        };
        if size > most {
            return Err(TOO_LARGE);
        }
        let mut salt = vec![0; size];
        getrandom::fill(&mut salt).map_err(|_| TOO_LARGE)?;
        let hash = self.salted(data, &salt);
        let mut encoded = vec![0; most - size];
        encoded.push(1);
        encoded.extend(salt);
        self.mask(&hash, &mut encoded);
        encoded[0] &= first;
        encoded.extend(hash);
        encoded.push(0xbc);
        encoded.splice(0..0, vec![0; key.size() - length]);
        raw(key, &encoded).ok_or(TOO_LARGE)
    }

    pub fn verify(self, key: &RsaPublicKey, data: &[u8], signature: &[u8]) -> bool {
        self.check(key, data, signature).is_some()
    }

    /// Something if the signature is valid (§9.1.2).
    fn check(self, key: &RsaPublicKey, data: &[u8], signature: &[u8]) -> Option<()> {
        let (length, first) = encoded_length(key);
        let encoded = sized(key, &rsa_encrypt(key, &number(key, signature)?).ok()?);
        let (zeros, encoded) = encoded.split_at(key.size() - length);
        let (&0xbc, encoded) = encoded.split_last()? else {
            return None;
        };
        let (masked, hash) =
            encoded.split_at_checked(encoded.len().checked_sub(self.hash.size())?)?;
        if zeros.iter().any(|&byte| byte != 0) || masked.first()? & !first != 0 {
            return None;
        }
        let mut block = masked.to_vec();
        self.mask(hash, &mut block);
        block[0] &= first;
        let start = block.iter().position(|&byte| byte != 0)?;
        let salt = &block[start + 1..];
        let is_as_long = match self.salt {
            AS_LONG_AS_FITS | AS_THE_HASH_AT_MOST => true,
            LONGEST => start == 0,
            size => usize::try_from(size).is_ok_and(|size| size == salt.len()),
        };
        let is_same = bool::from(self.salted(data, salt).ct_eq(hash));
        (block[start] == 1 && is_as_long && is_same).then_some(())
    }
}

fn digest(algorithm: Algorithm, parts: &[&[u8]]) -> Vec<u8> {
    let mut hash = algorithm.hash();
    for part in parts {
        hash.update(part);
    }
    hash.finish(algorithm.size())
}

/// How many bytes what is signed has, which is one bit less than the key, and which bits of the
/// first one it can have.
fn encoded_length(key: &impl PublicKeyParts) -> (usize, u8) {
    let bits = key.n().bit_width_vartime() as usize - 1;
    let length = bits.div_ceil(8);
    (length, 0xff >> (length * 8 - bits))
}
