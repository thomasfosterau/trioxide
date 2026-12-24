//! What RSA does with its keys.

use getrandom::SysRng;
use pkcs8::ObjectIdentifier;
use rsa::{
    BoxedUint, Oaep, Pkcs1v15Encrypt, Pkcs1v15Sign, PrivateKey as RsaPrivateKey, Pss,
    PublicKey as RsaPublicKey,
    hazmat::{rsa_decrypt_and_check, rsa_encrypt},
    traits::{PublicKeyParts, SignatureScheme},
};

use crate::crypto::digests::{Algorithm, with_types};

/// What fills up the numbers, by OpenSSL's numbers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Padding {
    Pkcs1,
    None,
    Oaep,
    Pss,
}

impl Padding {
    pub fn numbered(number: i32) -> Option<Self> {
        Some(match number {
            1 => Self::Pkcs1,
            3 => Self::None,
            4 => Self::Oaep,
            6 => Self::Pss,
            _ => return None,
        })
    }
}

/// How long the salt of PSS is: these, or a number of bytes.
const AS_THE_HASH: i32 = -1;
const AS_LONG_AS_FITS: i32 = -2;

/// The hash functions that PKCS #1 v1.5 has a prefix for.
fn oid(algorithm: Algorithm) -> Option<ObjectIdentifier> {
    Some(ObjectIdentifier::new_unwrap(match algorithm {
        Algorithm::Md5 => "1.2.840.113549.2.5",
        Algorithm::Ripemd160 => "1.3.36.3.2.1",
        Algorithm::Sha1 => "1.3.14.3.2.26",
        Algorithm::Sha224 => "2.16.840.1.101.3.4.2.4",
        Algorithm::Sha256 => "2.16.840.1.101.3.4.2.1",
        Algorithm::Sha384 => "2.16.840.1.101.3.4.2.2",
        Algorithm::Sha512 => "2.16.840.1.101.3.4.2.3",
        Algorithm::Sha512_224 => "2.16.840.1.101.3.4.2.5",
        Algorithm::Sha512_256 => "2.16.840.1.101.3.4.2.6",
        Algorithm::Sha3_224 => "2.16.840.1.101.3.4.2.7",
        Algorithm::Sha3_256 => "2.16.840.1.101.3.4.2.8",
        Algorithm::Sha3_384 => "2.16.840.1.101.3.4.2.9",
        Algorithm::Sha3_512 => "2.16.840.1.101.3.4.2.10",
        _ => return None,
    }))
}

/// PKCS #1 v1.5 with the start of a `DigestInfo`, which the hash completes.
fn pkcs1(algorithm: Algorithm) -> Option<Pkcs1v15Sign> {
    let oid = oid(algorithm)?;
    let oid = oid.as_bytes();
    let own = u8::try_from(oid.len()).ok()?;
    let size = u8::try_from(algorithm.size()).ok()?;
    let mut prefix = vec![0x30, 8 + own + size, 0x30, 4 + own, 0x06, own];
    prefix.extend_from_slice(oid);
    prefix.extend_from_slice(&[0x05, 0, 0x04, size]);
    Some(Pkcs1v15Sign {
        hash_len: Some(algorithm.size()),
        prefix: prefix.into(),
    })
}

/// The most bytes that a salt can have.
fn longest_salt(key: &impl PublicKeyParts, algorithm: Algorithm) -> Option<usize> {
    let encoded = (key.n().bit_width_vartime() as usize - 1).div_ceil(8);
    encoded.checked_sub(algorithm.size() + 2)
}

/// Signs a hash.
pub fn sign(
    key: &RsaPrivateKey,
    algorithm: Algorithm,
    hash: &[u8],
    padding: Padding,
    salt: i32,
) -> Option<Vec<u8>> {
    let mut random = SysRng;
    match padding {
        Padding::Pkcs1 => key.sign_with_rng(&mut random, pkcs1(algorithm)?, hash).ok(),
        Padding::Pss => {
            let most = longest_salt(key, algorithm)?;
            let salt = match salt {
                AS_THE_HASH => algorithm.size(),
                AS_LONG_AS_FITS => most,
                length => usize::try_from(length).ok()?,
            };
            if salt > most {
                return None;
            }
            with_types!(
                algorithm,
                |Hash, _Mac| Pss::<Hash>::new_blinded_with_salt(salt)
                    .sign(Some(&mut random), key, hash)
                    .ok(),
                None
            )
        }
        Padding::None | Padding::Oaep => None,
    }
}

/// Whether a signature is of a hash. Nothing if the padding isn't for signatures.
pub fn verify(
    key: &RsaPublicKey,
    algorithm: Algorithm,
    hash: &[u8],
    padding: Padding,
    salt: i32,
    signature: &[u8],
) -> Option<bool> {
    Some(match padding {
        Padding::Pkcs1 => key.verify(pkcs1(algorithm)?, hash, signature).is_ok(),
        Padding::Pss => {
            let salt_len = match salt {
                AS_THE_HASH => Some(algorithm.size()),
                AS_LONG_AS_FITS => None,
                length => Some(usize::try_from(length).ok()?),
            };
            with_types!(
                algorithm,
                |Hash, _Mac| {
                    let mut scheme = Pss::<Hash>::new();
                    scheme.salt_len = salt_len;
                    scheme.verify(key, hash, signature).is_ok()
                },
                return None
            )
        }
        Padding::None | Padding::Oaep => return None,
    })
}

/// Encrypts with the public key.
pub fn encrypt(
    key: &RsaPublicKey,
    data: &[u8],
    padding: Padding,
    algorithm: Algorithm,
    label: Vec<u8>,
) -> Option<Vec<u8>> {
    let mut random = SysRng;
    match padding {
        Padding::Pkcs1 => key.encrypt(&mut random, Pkcs1v15Encrypt, data).ok(),
        Padding::Oaep => with_types!(
            algorithm,
            |Hash, _Mac| key
                .encrypt(&mut random, Oaep::<Hash>::new_with_label(label), data)
                .ok(),
            None
        ),
        Padding::None => {
            let bytes = rsa_encrypt(key, &number(key, data)?).ok()?;
            Some(sized(key, &bytes))
        }
        Padding::Pss => None,
    }
}

/// Decrypts with the private key.
pub fn decrypt(
    key: &RsaPrivateKey,
    data: &[u8],
    padding: Padding,
    algorithm: Algorithm,
    label: Vec<u8>,
) -> Option<Vec<u8>> {
    let mut random = SysRng;
    match padding {
        Padding::Pkcs1 => key.decrypt_blinded(&mut random, Pkcs1v15Encrypt, data).ok(),
        Padding::Oaep => with_types!(
            algorithm,
            |Hash, _Mac| key
                .decrypt_blinded(&mut random, Oaep::<Hash>::new_with_label(label), data)
                .ok(),
            None
        ),
        Padding::None => raw(key, data),
        Padding::Pss => None,
    }
}

/// `privateEncrypt`: signs data that needn't be a hash.
pub fn sign_data(key: &RsaPrivateKey, data: &[u8], padding: Padding) -> Option<Vec<u8>> {
    match padding {
        Padding::Pkcs1 => key
            .sign_with_rng(&mut SysRng, Pkcs1v15Sign::new_unprefixed(), data)
            .ok(),
        Padding::None => raw(key, data),
        Padding::Oaep | Padding::Pss => None,
    }
}

/// `publicDecrypt`: what `sign_data` signed.
pub fn recover_data(key: &RsaPublicKey, data: &[u8], padding: Padding) -> Option<Vec<u8>> {
    let bytes = sized(key, &rsa_encrypt(key, &number(key, data)?).ok()?);
    match padding {
        Padding::None => Some(bytes),
        Padding::Pkcs1 => {
            let rest = bytes.strip_prefix(&[0, 1])?;
            let filled = rest.iter().take_while(|&&byte| byte == 0xff).count();
            let (&0, data) = rest[filled..].split_first()? else {
                return None;
            };
            (filled >= 8).then(|| data.to_vec())
        }
        Padding::Oaep | Padding::Pss => None,
    }
}

fn raw(key: &RsaPrivateKey, data: &[u8]) -> Option<Vec<u8>> {
    let number = rsa_decrypt_and_check(key, Some(&mut SysRng), &number(key, data)?).ok()?;
    Some(sized(key, &number))
}

/// Data that is as long as the modulus and less than it.
fn number(key: &impl PublicKeyParts, data: &[u8]) -> Option<BoxedUint> {
    if data.len() != key.size() {
        return None;
    }
    let number = BoxedUint::from_be_slice(data, key.n_bits_precision()).ok()?;
    (number < *key.n().as_ref()).then_some(number)
}

fn sized(key: &impl PublicKeyParts, number: &BoxedUint) -> Vec<u8> {
    let bytes = number.to_be_bytes();
    bytes[bytes.len() - key.size()..].to_vec()
}
