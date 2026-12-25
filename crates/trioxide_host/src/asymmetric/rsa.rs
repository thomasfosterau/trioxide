//! What RSA does with its keys.

use getrandom::SysRng;
use pkcs8::ObjectIdentifier;
use rsa::{
    BoxedUint, Oaep, Pkcs1v15Encrypt, Pkcs1v15Sign, PrivateKey as RsaPrivateKey,
    PublicKey as RsaPublicKey,
    hazmat::{rsa_decrypt_and_check, rsa_encrypt},
    traits::PublicKeyParts,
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

/// The hash functions that signatures can name.
pub fn oid(algorithm: Algorithm) -> Option<ObjectIdentifier> {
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

/// The hash function that an encoding names.
pub fn algorithm_of(name: ObjectIdentifier) -> Option<Algorithm> {
    const ALL: [Algorithm; 9] = [
        Algorithm::Md5,
        Algorithm::Ripemd160,
        Algorithm::Sha1,
        Algorithm::Sha224,
        Algorithm::Sha256,
        Algorithm::Sha384,
        Algorithm::Sha512,
        Algorithm::Sha512_224,
        Algorithm::Sha512_256,
    ];
    ALL.into_iter()
        .find(|algorithm| oid(*algorithm) == Some(name))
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

/// Signs a hash with PKCS #1 v1.5.
pub fn sign(
    key: &RsaPrivateKey,
    algorithm: Algorithm,
    hash: &[u8],
) -> Result<Vec<u8>, &'static str> {
    let scheme = pkcs1(algorithm).ok_or("digest not allowed")?;
    key.sign_with_rng(&mut SysRng, scheme, hash)
        .map_err(|_| "data too large for key size")
}

/// Whether a signature is of a hash.
pub fn verify(
    key: &RsaPublicKey,
    algorithm: Algorithm,
    hash: &[u8],
    signature: &[u8],
) -> Result<bool, &'static str> {
    let scheme = pkcs1(algorithm).ok_or("digest not allowed")?;
    Ok(key.verify(scheme, hash, signature).is_ok())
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

pub fn raw(key: &RsaPrivateKey, data: &[u8]) -> Option<Vec<u8>> {
    let number = rsa_decrypt_and_check(key, Some(&mut SysRng), &number(key, data)?).ok()?;
    Some(sized(key, &number))
}

/// Data that is as long as the modulus and less than it.
pub fn number(key: &impl PublicKeyParts, data: &[u8]) -> Option<BoxedUint> {
    if data.len() != key.size() {
        return None;
    }
    let number = BoxedUint::from_be_slice(data, key.n_bits_precision()).ok()?;
    (number < *key.n().as_ref()).then_some(number)
}

pub fn sized(key: &impl PublicKeyParts, number: &BoxedUint) -> Vec<u8> {
    let bytes = number.to_be_bytes();
    bytes[bytes.len() - key.size()..].to_vec()
}
