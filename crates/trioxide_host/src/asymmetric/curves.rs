//! The elliptic curves with points that ECDSA and ECDH use.

use getrandom::SysRng;
use pkcs8::ObjectIdentifier;
use rsa::signature::hazmat::{PrehashVerifier, RandomizedPrehashSigner};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Curve {
    P256,
    P384,
    P521,
    K256,
}

/// Evaluates an expression with the crate of a curve.
macro_rules! with_curve {
    ($curve:expr, |$crate_:ident| $body:expr) => {
        match $curve {
            Curve::P256 => {
                use p256 as $crate_;
                $body
            }
            Curve::P384 => {
                use p384 as $crate_;
                $body
            }
            Curve::P521 => {
                use p521 as $crate_;
                $body
            }
            Curve::K256 => {
                use k256 as $crate_;
                $body
            }
        }
    };
}

impl Curve {
    const ALL: [Self; 4] = [Self::P256, Self::P384, Self::P521, Self::K256];

    /// One by any of the names that OpenSSL and the web know it by.
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "prime256v1" | "P-256" | "secp256r1" => Self::P256,
            "secp384r1" | "P-384" => Self::P384,
            "secp521r1" | "P-521" => Self::P521,
            "secp256k1" => Self::K256,
            _ => return None,
        })
    }

    /// OpenSSL's name.
    pub fn name(self) -> &'static str {
        match self {
            Self::P256 => "prime256v1",
            Self::P384 => "secp384r1",
            Self::P521 => "secp521r1",
            Self::K256 => "secp256k1",
        }
    }

    pub fn oid(self) -> ObjectIdentifier {
        ObjectIdentifier::new_unwrap(match self {
            Self::P256 => "1.2.840.10045.3.1.7",
            Self::P384 => "1.3.132.0.34",
            Self::P521 => "1.3.132.0.35",
            Self::K256 => "1.3.132.0.10",
        })
    }

    pub fn of_oid(oid: ObjectIdentifier) -> Option<Self> {
        Self::ALL.into_iter().find(|curve| curve.oid() == oid)
    }

    /// How many bytes a coordinate and a secret number have.
    pub fn size(self) -> usize {
        match self {
            Self::P256 | Self::K256 => 32,
            Self::P384 => 48,
            Self::P521 => 66,
        }
    }

    /// The number of a private key at its full length, if it can be one.
    pub fn scalar(self, bytes: &[u8]) -> Option<Vec<u8>> {
        let start = bytes.iter().take_while(|&&byte| byte == 0).count();
        let bytes = &bytes[start..];
        let mut scalar = vec![0; self.size().checked_sub(bytes.len())?];
        scalar.extend_from_slice(bytes);
        with_curve!(self, |curve| curve::SecretKey::from_slice(&scalar).is_ok()).then_some(scalar)
    }

    /// A new number for a private key.
    pub fn generate(self) -> Vec<u8> {
        let mut scalar = vec![0; self.size()];
        loop {
            getrandom::fill(&mut scalar).expect("the system has random numbers");
            if self == Self::P521 {
                scalar[0] &= 1;
            }
            if let Some(scalar) = self.scalar(&scalar) {
                return scalar;
            }
        }
    }

    /// The uncompressed point that belongs to a private key.
    pub fn point_of(self, scalar: &[u8]) -> Option<Vec<u8>> {
        with_curve!(self, |curve| {
            let public = curve::SecretKey::from_slice(scalar).ok()?.public_key();
            self.point(&public.to_sec1_bytes())
        })
    }

    /// A point in any of its forms as an uncompressed one, if it's on the curve.
    pub fn point(self, bytes: &[u8]) -> Option<Vec<u8>> {
        use p256::elliptic_curve::sec1::ToSec1Point;
        let mut bytes = bytes.to_vec();
        // The hybrid form also says if Y is odd.
        if let Some(first @ (6 | 7)) = bytes.first().copied() {
            if bytes.last()? & 1 != first & 1 {
                return None;
            }
            bytes[0] = 4;
        }
        with_curve!(self, |curve| Some(
            curve::PublicKey::from_sec1_bytes(&bytes)
                .ok()?
                .to_sec1_point(false)
                .as_bytes()
                .to_vec()
        ))
    }

    /// The hash of data as the same number in at least half as many bytes as the curve's numbers
    /// have, which is the least that the crates take. As many bytes as those would lose P-521's
    /// extra bits.
    fn hash(self, hash: &[u8]) -> Vec<u8> {
        let mut padded = vec![0; self.size().div_ceil(2).saturating_sub(hash.len())];
        padded.extend_from_slice(hash);
        padded
    }

    /// ECDSA: the two numbers of a signature after each other.
    pub fn sign(self, scalar: &[u8], hash: &[u8]) -> Option<Vec<u8>> {
        with_curve!(self, |curve| {
            let key = curve::ecdsa::SigningKey::from_slice(scalar).ok()?;
            let signature: curve::ecdsa::Signature = key
                .sign_prehash_with_rng(&mut SysRng, &self.hash(hash))
                .ok()?;
            Some(signature.to_bytes().to_vec())
        })
    }

    pub fn verify(self, point: &[u8], hash: &[u8], signature: &[u8]) -> bool {
        with_curve!(self, |curve| {
            let Ok(key) = curve::ecdsa::VerifyingKey::from_sec1_bytes(point) else {
                return false;
            };
            // Of the two signatures that are as good, secp256k1's crate takes only one.
            curve::ecdsa::Signature::from_slice(signature).is_ok_and(|signature| {
                key.verify_prehash(&self.hash(hash), &signature.normalize_s())
                    .is_ok()
            })
        })
    }

    /// ECDH: the first coordinate of the shared point.
    pub fn agree(self, scalar: &[u8], point: &[u8]) -> Option<Vec<u8>> {
        with_curve!(self, |curve| {
            let public = curve::PublicKey::from_sec1_bytes(point).ok()?;
            let secret = curve::SecretKey::from_slice(scalar).ok()?;
            Some(secret.diffie_hellman(&public).raw_secret_bytes().to_vec())
        })
    }
}
