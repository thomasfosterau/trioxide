//! Hash functions, and what is made of them.

use hkdf::GenericHkdf;
use hmac::KeyInit;
use sha2::digest::{ExtendableOutput, FixedOutput, Update};

/// A computation that takes bytes and ends with some.
pub trait Digest {
    /// Adds to the input.
    fn update(&mut self, bytes: &[u8]);
    /// The first bytes of the output, of which those of a fixed length have no more.
    fn finish(self: Box<Self>, length: usize) -> Vec<u8>;
    /// Another that starts with the same input.
    fn copy(&self) -> Box<dyn Digest>;
}

#[derive(Clone)]
struct Fixed<D>(D);

impl<D: Update + FixedOutput + Clone + 'static> Digest for Fixed<D> {
    fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    fn finish(self: Box<Self>, _length: usize) -> Vec<u8> {
        self.0.finalize_fixed().to_vec()
    }

    fn copy(&self) -> Box<dyn Digest> {
        Box::new(self.clone())
    }
}

#[derive(Clone)]
struct Extendable<D>(D);

impl<D: Update + ExtendableOutput + Clone + 'static> Digest for Extendable<D> {
    fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    fn finish(self: Box<Self>, length: usize) -> Vec<u8> {
        let mut output = vec![0; length];
        self.0.finalize_xof_into(&mut output);
        output
    }

    fn copy(&self) -> Box<dyn Digest> {
        Box::new(self.clone())
    }
}

/// A hash function that OpenSSL has too.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Algorithm {
    Blake2b512,
    Blake2s256,
    Md5,
    Ripemd160,
    Sha1,
    Sha224,
    Sha256,
    Sha384,
    Sha512,
    Sha512_224,
    Sha512_256,
    Sha3_224,
    Sha3_256,
    Sha3_384,
    Sha3_512,
    Shake128,
    Shake256,
}

/// Evaluates an expression with the types of an algorithm of a fixed length and its HMAC.
macro_rules! with_types {
    ($algorithm:expr, |$hash:ident, $hmac:ident| $body:expr, $otherwise:expr) => {
        with_types!(@ $algorithm, $hash, $hmac, $body, $otherwise,
            [Md5 hmac::Hmac md5::Md5]
            [Ripemd160 hmac::Hmac ripemd::Ripemd160]
            [Sha1 hmac::Hmac sha1::Sha1]
            [Sha224 hmac::Hmac sha2::Sha224]
            [Sha256 hmac::Hmac sha2::Sha256]
            [Sha384 hmac::Hmac sha2::Sha384]
            [Sha512 hmac::Hmac sha2::Sha512]
            [Sha512_224 hmac::Hmac sha2::Sha512_224]
            [Sha512_256 hmac::Hmac sha2::Sha512_256]
            [Blake2b512 hmac::SimpleHmac blake2::Blake2b512]
            [Blake2s256 hmac::SimpleHmac blake2::Blake2s256]
            [Sha3_224 hmac::SimpleHmac sha3::Sha3_224]
            [Sha3_256 hmac::SimpleHmac sha3::Sha3_256]
            [Sha3_384 hmac::SimpleHmac sha3::Sha3_384]
            [Sha3_512 hmac::SimpleHmac sha3::Sha3_512])
    };
    (@ $algorithm:expr, $hash:ident, $hmac:ident, $body:expr, $otherwise:expr,
        $([$name:ident $mac:ident :: $code:ident $type:ty])*) => {
        match $algorithm {
            $($crate::crypto::digests::Algorithm::$name => {
                #[allow(dead_code, reason = "not every use needs both")]
                type $hash = $type;
                #[allow(dead_code, reason = "not every use needs both")]
                type $hmac = $mac::$code<$type>;
                $body
            })*
            $crate::crypto::digests::Algorithm::Shake128
            | $crate::crypto::digests::Algorithm::Shake256 => $otherwise,
        }
    };
}

#[cfg(feature = "asymmetric")]
pub(crate) use with_types;

impl Algorithm {
    /// One by any of the names that OpenSSL knows it by.
    pub fn named(name: &str) -> Option<Self> {
        let name = name.to_ascii_lowercase();
        let name = name.strip_prefix("rsa-").unwrap_or(&name);
        let name = name.strip_suffix("withrsaencryption").unwrap_or(name);
        Some(match name {
            "blake2b512" | "blake2b-512" => Self::Blake2b512,
            "blake2s256" | "blake2s-256" => Self::Blake2s256,
            "md5" | "ssl3-md5" => Self::Md5,
            "ripemd" | "ripemd160" | "ripemd-160" | "rmd160" => Self::Ripemd160,
            "sha1" | "sha-1" | "ssl3-sha1" => Self::Sha1,
            "sha224" | "sha-224" | "sha2-224" => Self::Sha224,
            "sha256" | "sha-256" | "sha2-256" => Self::Sha256,
            "sha384" | "sha-384" | "sha2-384" => Self::Sha384,
            "sha512" | "sha-512" | "sha2-512" => Self::Sha512,
            "sha512-224" | "sha512/224" | "sha-512/224" | "sha2-512/224" => Self::Sha512_224,
            "sha512-256" | "sha512/256" | "sha-512/256" | "sha2-512/256" => Self::Sha512_256,
            "sha3-224" => Self::Sha3_224,
            "sha3-256" => Self::Sha3_256,
            "sha3-384" => Self::Sha3_384,
            "sha3-512" => Self::Sha3_512,
            "shake128" | "shake-128" => Self::Shake128,
            "shake256" | "shake-256" => Self::Shake256,
            _ => return None,
        })
    }

    /// Node's name of a function that a key can say it uses.
    #[cfg(feature = "asymmetric")]
    pub fn name(self) -> &'static str {
        match self {
            Self::Blake2b512 => "blake2b512",
            Self::Blake2s256 => "blake2s256",
            Self::Md5 => "md5",
            Self::Ripemd160 => "ripemd160",
            Self::Sha1 => "sha1",
            Self::Sha224 => "sha224",
            Self::Sha256 => "sha256",
            Self::Sha384 => "sha384",
            Self::Sha512 => "sha512",
            Self::Sha512_224 => "sha512-224",
            Self::Sha512_256 => "sha512-256",
            Self::Sha3_224 => "sha3-224",
            Self::Sha3_256 => "sha3-256",
            Self::Sha3_384 => "sha3-384",
            Self::Sha3_512 => "sha3-512",
            Self::Shake128 => "shake128",
            Self::Shake256 => "shake256",
        }
    }

    /// How long the output is, unless something else is asked for.
    pub fn size(self) -> usize {
        with_types!(
            self,
            |Hash, _Mac| <Hash as sha2::Digest>::output_size(),
            if self == Self::Shake128 { 16 } else { 32 }
        )
    }

    /// Whether the output can have any length.
    pub fn is_extendable(self) -> bool {
        matches!(self, Self::Shake128 | Self::Shake256)
    }

    pub fn hash(self) -> Box<dyn Digest> {
        with_types!(
            self,
            |Hash, _Mac| Box::new(Fixed(Hash::default())),
            if self == Self::Shake128 {
                Box::new(Extendable(shake::Shake128::default()))
            } else {
                Box::new(Extendable(shake::Shake256::default()))
            }
        )
    }

    /// HMAC, which there is none of with an extendable function.
    pub fn hmac(self, key: &[u8]) -> Option<Box<dyn Digest>> {
        with_types!(
            self,
            |_Hash, Mac| Some(Box::new(Fixed(Mac::new_from_slice(key).ok()?))),
            None
        )
    }

    /// PBKDF2 with HMAC.
    pub fn pbkdf2(
        self,
        password: &[u8],
        salt: &[u8],
        rounds: u32,
        output: &mut [u8],
    ) -> Option<()> {
        with_types!(
            self,
            |_Hash, Mac| pbkdf2::pbkdf2::<Mac>(password, salt, rounds, output).ok(),
            None
        )
    }

    /// HKDF with HMAC.
    pub fn hkdf(self, key: &[u8], salt: &[u8], info: &[u8], output: &mut [u8]) -> Option<()> {
        with_types!(
            self,
            |_Hash, Mac| GenericHkdf::<Mac>::new(Some(salt), key)
                .expand(info, output)
                .ok(),
            None
        )
    }
}
