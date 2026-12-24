//! Keys and their encodings: PKCS#8 and `SubjectPublicKeyInfo`, which hold any kind, and those
//! of one kind only, PKCS#1 and SEC 1.

use pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey, EncodeRsaPrivateKey, EncodeRsaPublicKey};
use pkcs8::{
    AlgorithmIdentifierRef, EncryptedPrivateKeyInfoRef, ObjectIdentifier, PrivateKeyInfoRef,
    SubjectPublicKeyInfoRef,
    der::{
        Decode, Encode,
        asn1::{AnyRef, BitStringRef, OctetStringRef},
    },
};
use rsa::{PrivateKey as RsaPrivateKey, PublicKey as RsaPublicKey};
use sec1::{EcParameters, EcPrivateKey};

use super::curves::Curve;

const RSA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1");
const EC: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.2.1");
const ED25519: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.101.112");
const X25519: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.101.110");

pub type Raw = [u8; 32];

pub enum Private {
    Rsa(Box<RsaPrivateKey>),
    /// A number at its full length.
    Ec(Curve, Vec<u8>),
    Ed25519(Raw),
    X25519(Raw),
}

pub enum Public {
    Rsa(Box<RsaPublicKey>),
    /// An uncompressed point.
    Ec(Curve, Vec<u8>),
    Ed25519(Raw),
    X25519(Raw),
}

fn curve_of(algorithm: &AlgorithmIdentifierRef<'_>) -> Option<Curve> {
    Curve::of_oid(algorithm.parameters_oid().ok()?)
}

impl Private {
    /// Reads PKCS#8.
    pub fn from_der(der: &[u8]) -> Option<Self> {
        let info = PrivateKeyInfoRef::from_der(der).ok()?;
        let key = info.private_key.as_bytes();
        let raw = || {
            <&OctetStringRef>::from_der(key)
                .ok()?
                .as_bytes()
                .try_into()
                .ok()
        };
        Some(match info.algorithm.oid {
            RSA => return Self::from_pkcs1(key),
            EC => return Self::from_sec1(key, curve_of(&info.algorithm)),
            ED25519 => Self::Ed25519(raw()?),
            X25519 => Self::X25519(raw()?),
            _ => return None,
        })
    }

    /// Reads encrypted PKCS#8 as such without encryption.
    pub fn decrypt(der: &[u8], passphrase: &[u8]) -> Option<Vec<u8>> {
        let encrypted = EncryptedPrivateKeyInfoRef::from_der(der).ok()?;
        Some(encrypted.decrypt(passphrase).ok()?.as_bytes().to_vec())
    }

    pub fn from_pkcs1(der: &[u8]) -> Option<Self> {
        Some(Self::Rsa(Box::new(
            RsaPrivateKey::from_pkcs1_der(der).ok()?,
        )))
    }

    /// Reads SEC 1, which may not say what curve it is for.
    pub fn from_sec1(der: &[u8], curve: Option<Curve>) -> Option<Self> {
        let key = EcPrivateKey::from_der(der).ok()?;
        let own = key
            .parameters
            .and_then(|parameters| Curve::of_oid(parameters.named_curve()?));
        let curve = curve.or(own)?;
        Some(Self::Ec(curve, curve.scalar(key.private_key)?))
    }

    /// Writes PKCS#8.
    pub fn to_der(&self) -> Option<Vec<u8>> {
        let raw = |oid, key: &Raw| {
            let key = OctetStringRef::new(key).ok()?.to_der().ok()?;
            pkcs8(oid, None, &key)
        };
        match self {
            Self::Rsa(_) => pkcs8(RSA, Some(AnyRef::NULL), &self.to_pkcs1()?),
            Self::Ec(curve, _) => pkcs8(EC, Some((&curve.oid()).into()), &self.sec1(false)?),
            Self::Ed25519(key) => raw(ED25519, key),
            Self::X25519(key) => raw(X25519, key),
        }
    }

    pub fn to_pkcs1(&self) -> Option<Vec<u8>> {
        let Self::Rsa(key) = self else { return None };
        Some(key.to_pkcs1_der().ok()?.as_bytes().to_vec())
    }

    pub fn to_sec1(&self) -> Option<Vec<u8>> {
        self.sec1(true)
    }

    fn sec1(&self, names_curve: bool) -> Option<Vec<u8>> {
        let Self::Ec(curve, scalar) = self else {
            return None;
        };
        let parameters = names_curve.then(|| EcParameters::NamedCurve(curve.oid()));
        let key = EcPrivateKey {
            private_key: scalar,
            parameters,
            public_key: Some(&curve.point_of(scalar)?),
        };
        key.to_der().ok()
    }

    pub fn public(&self) -> Option<Public> {
        Some(match self {
            Self::Rsa(key) => Public::Rsa(Box::new(key.to_public_key())),
            Self::Ec(curve, scalar) => Public::Ec(*curve, curve.point_of(scalar)?),
            Self::Ed25519(key) => Public::Ed25519(
                ed25519_dalek::SigningKey::from_bytes(key)
                    .verifying_key()
                    .to_bytes(),
            ),
            Self::X25519(key) => {
                let key = x25519_dalek::StaticSecret::from(*key);
                Public::X25519(x25519_dalek::PublicKey::from(&key).to_bytes())
            }
        })
    }
}

fn pkcs8(oid: ObjectIdentifier, parameters: Option<AnyRef<'_>>, key: &[u8]) -> Option<Vec<u8>> {
    let algorithm = AlgorithmIdentifierRef { oid, parameters };
    let info = PrivateKeyInfoRef::new(algorithm, OctetStringRef::new(key).ok()?);
    info.to_der().ok()
}

impl Public {
    /// Reads `SubjectPublicKeyInfo`.
    pub fn from_der(der: &[u8]) -> Option<Self> {
        let info = SubjectPublicKeyInfoRef::from_der(der).ok()?;
        let key = info.subject_public_key.as_bytes()?;
        Some(match info.algorithm.oid {
            RSA => return Self::from_pkcs1(key),
            EC => {
                let curve = curve_of(&info.algorithm)?;
                Self::Ec(curve, curve.point(key)?)
            }
            ED25519 => Self::Ed25519(key.try_into().ok()?),
            X25519 => Self::X25519(key.try_into().ok()?),
            _ => return None,
        })
    }

    pub fn from_pkcs1(der: &[u8]) -> Option<Self> {
        Some(Self::Rsa(Box::new(RsaPublicKey::from_pkcs1_der(der).ok()?)))
    }

    /// Writes `SubjectPublicKeyInfo`.
    pub fn to_der(&self) -> Option<Vec<u8>> {
        match self {
            Self::Rsa(_) => spki(RSA, Some(AnyRef::NULL), &self.to_pkcs1()?),
            Self::Ec(curve, point) => spki(EC, Some((&curve.oid()).into()), point),
            Self::Ed25519(key) => spki(ED25519, None, key),
            Self::X25519(key) => spki(X25519, None, key),
        }
    }

    pub fn to_pkcs1(&self) -> Option<Vec<u8>> {
        let Self::Rsa(key) = self else { return None };
        Some(key.to_pkcs1_der().ok()?.as_bytes().to_vec())
    }
}

fn spki(oid: ObjectIdentifier, parameters: Option<AnyRef<'_>>, key: &[u8]) -> Option<Vec<u8>> {
    let info = SubjectPublicKeyInfoRef {
        algorithm: AlgorithmIdentifierRef { oid, parameters },
        subject_public_key: BitStringRef::from_bytes(key).ok()?,
    };
    info.to_der().ok()
}
