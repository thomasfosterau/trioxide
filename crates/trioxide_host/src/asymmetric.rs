//! Keys with a public and a private part, and what they do, for `node:crypto` and
//! `crypto.subtle`.
//!
//! `site` is what programs see of this. A key is kept as its bytes in the encodings that hold any
//! kind, PKCS#8 and `SubjectPublicKeyInfo`, so that it can go to another thread.

mod curve448;
pub(crate) mod curves;
mod groups;
mod keys;
mod pss;
mod rsa;
pub(crate) mod site;

use std::sync::Arc;

use ::rsa::{
    BoxedUint, PrivateKey as RsaPrivateKey, PublicKey as RsaPublicKey,
    traits::{PrivateKeyParts, PublicKeyParts},
};
use getrandom::SysRng;
use pkcs8::{
    PrivateKeyInfoRef,
    der::{Decode, Encode, asn1::UintRef},
    pkcs5::pbes2,
};

use self::{
    curves::Curve,
    groups::GroupKey,
    pss::{Limits, Purpose},
    rsa::Padding,
};
use crate::crypto::{
    digests::Algorithm,
    keys::{Key, KeyKind},
};

pub(crate) use self::keys::{Private, Public};
pub use self::site::exports;

/// What the bytes of a key say.
#[derive(Default)]
pub(crate) struct Read {
    private: Option<Arc<Private>>,
    public: Option<Arc<Public>>,
}

impl Key {
    fn read(&self) -> &Read {
        self.read.get_or_init(|| match self.kind {
            KeyKind::Secret => Read::default(),
            KeyKind::Private => {
                let private = Private::from_der(&self.bytes).map(Arc::new);
                let public = private.as_ref().and_then(|key| key.public());
                Read {
                    private,
                    public: public.map(Arc::new),
                }
            }
            KeyKind::Public => Read {
                private: None,
                public: Public::from_der(&self.bytes).map(Arc::new),
            },
        })
    }

    pub(crate) fn private(&self) -> Option<Arc<Private>> {
        self.read().private.clone()
    }

    /// The public part of a key, which can be all it has.
    pub(crate) fn public(&self) -> Option<Arc<Public>> {
        self.read().public.clone()
    }

    /// A public key as it is, or that of a private one.
    pub(crate) fn to_public(&self) -> Option<Self> {
        if self.kind == KeyKind::Public {
            return Some(self.clone());
        }
        let bytes = self.read().public.as_ref()?.to_der()?;
        Some(Self::new(KeyKind::Public, bytes))
    }
}

/// How a key is encoded, if it isn't in the encoding that holds any kind.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Form {
    Any,
    Pkcs1,
    Sec1,
    Dsa,
}

/// The bytes of a key in another form in that which holds any kind.
pub(crate) fn import(form: Form, kind: KeyKind, bytes: &[u8]) -> Option<Key> {
    let bytes = if kind == KeyKind::Private {
        match form {
            Form::Pkcs1 => Private::from_pkcs1(bytes),
            Form::Sec1 => Private::from_sec1(bytes, None),
            Form::Dsa => Private::from_dsa(bytes),
            Form::Any => Private::from_der(bytes),
        }?
        .to_der()
    } else {
        match form {
            Form::Pkcs1 => Public::from_pkcs1(bytes),
            _ => Public::from_der(bytes),
        }?
        .to_der()
    };
    Some(Key::new(kind, bytes?))
}

/// The bytes of a key in a form.
pub(crate) fn export(form: Form, key: &Key) -> Option<Vec<u8>> {
    if let Some(private) = key.private() {
        match form {
            Form::Pkcs1 => private.to_pkcs1(),
            Form::Sec1 => private.to_sec1(),
            _ => private.to_der(),
        }
    } else {
        let public = key.public()?;
        match form {
            Form::Pkcs1 => public.to_pkcs1(),
            _ => public.to_der(),
        }
    }
}

/// PKCS#8 encrypted with AES in CBC mode, whose key has that many bits.
fn encrypt(key: &[u8], bits: u32, passphrase: &[u8]) -> Option<Vec<u8>> {
    /// As many as OpenSSL's.
    const ROUNDS: u32 = 2048;
    let salt: [u8; 16] = random();
    let iv: [u8; 16] = random();
    let kdf = pbes2::Pbkdf2Params::hmac_sha256(ROUNDS, &salt).ok()?;
    let encryption = match bits {
        128 => pbes2::EncryptionScheme::Aes128Cbc { iv },
        192 => pbes2::EncryptionScheme::Aes192Cbc { iv },
        _ => pbes2::EncryptionScheme::Aes256Cbc { iv },
    };
    let parameters = pbes2::Parameters {
        kdf: kdf.into(),
        encryption,
    };
    let info = PrivateKeyInfoRef::from_der(key).ok()?;
    let encrypted = info.encrypt_with_params(parameters, passphrase).ok()?;
    Some(encrypted.as_bytes().to_vec())
}

impl Public {
    /// Node's name for this kind of keys.
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Rsa(_) => "rsa",
            Self::RsaPss(..) => "rsa-pss",
            Self::Dsa(_) => "dsa",
            Self::Dh(_) => "dh",
            Self::Ec(..) => "ec",
            Self::Ed25519(_) => "ed25519",
            Self::X25519(_) => "x25519",
            Self::Ed448(_) => "ed448",
            Self::X448(_) => "x448",
        }
    }

    /// Whether a signature isn't one of a hash of the data, but of the data itself.
    pub(crate) fn signs_data(&self) -> bool {
        matches!(self, Self::Ed25519(_) | Self::Ed448(_))
    }
}

/// The numbers of a key. RSA's are `n`, `e`, `d`, `p`, `q`, `dp`, `dq` and `qi`, those of a curve
/// with points a point and a number, and those of the others the public and the private key.
/// Those of DSA, `dh` and `rsa-pss` have none.
pub(crate) fn parts(key: &Key) -> Option<Vec<Vec<u8>>> {
    let mut parts: Vec<Vec<u8>> = match &*key.public()? {
        Public::Rsa(key) => vec![key.n_bytes().into(), key.e_bytes().into()],
        Public::Ec(_, point) => vec![point.clone()],
        Public::Ed25519(key) | Public::X25519(key) => vec![key.to_vec()],
        Public::Ed448(key) => vec![key.to_vec()],
        Public::X448(key) => vec![key.to_vec()],
        Public::RsaPss(..) | Public::Dsa(_) | Public::Dh(_) => return None,
    };
    match key.private().as_deref() {
        None | Some(Private::RsaPss(..) | Private::Dsa(_) | Private::Dh(_)) => {}
        Some(Private::Rsa(key)) => parts.extend(private_parts(key)),
        Some(Private::Ec(_, scalar)) => parts.push(scalar.clone()),
        Some(Private::Ed25519(key) | Private::X25519(key)) => parts.push(key.to_vec()),
        Some(Private::Ed448(key)) => parts.push(key.to_vec()),
        Some(Private::X448(key)) => parts.push(key.to_vec()),
    }
    Some(parts)
}

fn private_parts(key: &RsaPrivateKey) -> Vec<Vec<u8>> {
    let half = key.size().div_ceil(2);
    let sized = |number: &BoxedUint, size: usize| {
        let bytes = number.to_be_bytes();
        let start = bytes.len().saturating_sub(size);
        let mut sized = vec![0; size.saturating_sub(bytes.len())];
        sized.extend_from_slice(&bytes[start..]);
        sized
    };
    let mut parts = vec![sized(key.d(), key.size())];
    parts.extend(key.primes().iter().map(|prime| sized(prime, half)));
    parts.extend(
        [key.dp(), key.dq()]
            .into_iter()
            .flatten()
            .map(|number| sized(number, half)),
    );
    parts.extend(key.crt_coefficient().map(|number| sized(&number, half)));
    parts
}

/// A key of the numbers that [`parts`] returns, of which a private key needs `n`, `e`, `d`, `p`
/// and `q` or the private one only. One of the kind `dh` needs the prime, the generator and its
/// own number. The other kinds are `rsa`, `ed25519`, `x25519`, `ed448`, `x448` or the name of a
/// curve.
pub(crate) fn from_parts(kind: &str, is_private: KeyKind, parts: &[Vec<u8>]) -> Option<Key> {
    let part = |index: usize| parts.get(index).map(Vec::as_slice);
    let number = |index: usize| {
        let bytes = part(index)?;
        let bits = u32::try_from(bytes.len() * 8).ok()?;
        BoxedUint::from_be_slice(bytes, bits.max(8)).ok()
    };
    let bytes = if is_private == KeyKind::Private {
        match kind {
            "rsa" => {
                let primes = vec![number(3)?, number(4)?];
                let key =
                    RsaPrivateKey::from_components(number(0)?, number(1)?, number(2)?, primes);
                Private::Rsa(Box::new(key.ok()?))
            }
            "ed25519" => Private::Ed25519(part(0)?.try_into().ok()?),
            "x25519" => Private::X25519(part(0)?.try_into().ok()?),
            "ed448" => Private::Ed448(part(0)?.try_into().ok()?),
            "x448" => Private::X448(part(0)?.try_into().ok()?),
            "dh" => {
                let parameters = groups::sequence(&[part(0)?, part(1)?])?;
                Private::in_group(false, parameters, part(2)?.to_vec())?
            }
            curve => {
                let curve = Curve::named(curve)?;
                Private::Ec(curve, curve.scalar(part(0)?)?)
            }
        }
        .to_der()
    } else {
        match kind {
            "rsa" => Public::Rsa(Box::new(RsaPublicKey::new(number(0)?, number(1)?).ok()?)),
            "ed25519" => Public::Ed25519(part(0)?.try_into().ok()?),
            "x25519" => Public::X25519(part(0)?.try_into().ok()?),
            "ed448" => Public::Ed448(part(0)?.try_into().ok()?),
            "x448" => Public::X448(part(0)?.try_into().ok()?),
            curve => {
                let curve = Curve::named(curve)?;
                Public::Ec(curve, curve.point(part(0)?)?)
            }
        }
        .to_der()
    };
    Some(Key::new(is_private, bytes?))
}

/// The kinds of new keys, with what they need to know.
#[derive(Clone, Copy)]
pub(crate) enum NewKey {
    Rsa {
        bits: usize,
        exponent: u64,
    },
    RsaPss {
        bits: usize,
        exponent: u64,
        limits: Option<Limits>,
    },
    /// The bits of the prime and of the divisor.
    Dsa(usize, usize),
    Ec(Curve),
    Ed25519,
    X25519,
    Ed448,
    X448,
}

/// The bytes of a new private key, or why there is none.
pub(crate) fn generate(kind: NewKey) -> Result<Vec<u8>, &'static str> {
    const FAILED: &str = "Key generation failed";
    let rsa = |bits: usize, exponent: u64| -> Result<_, &'static str> {
        let exponent = BoxedUint::from(exponent);
        let key = RsaPrivateKey::new_with_exp(&mut SysRng, bits, exponent);
        Ok(Box::new(key.map_err(|_| FAILED)?))
    };
    let key = match kind {
        NewKey::Rsa { bits, exponent } => Private::Rsa(rsa(bits, exponent)?),
        NewKey::RsaPss {
            bits,
            exponent,
            limits,
        } => Private::RsaPss(rsa(bits, exponent)?, limits),
        NewKey::Dsa(bits, divisor) => {
            Private::Dsa(Box::new(GroupKey::generate_dsa(bits, divisor)?))
        }
        NewKey::Ed25519 => Private::Ed25519(random()),
        NewKey::X25519 => Private::X25519(random()),
        NewKey::Ed448 => Private::Ed448(random()),
        NewKey::X448 => Private::X448(random()),
        NewKey::Ec(curve) => Private::Ec(curve, curve.generate()),
    };
    key.to_der().ok_or("Failed to encode private key")
}

fn random<const SIZE: usize>() -> [u8; SIZE] {
    let mut key = [0; SIZE];
    getrandom::fill(&mut key).expect("the system has random numbers");
    key
}

/// An ECDSA signature as OpenSSL writes it, from its two numbers.
fn signature_to_der(signature: &[u8]) -> Option<Vec<u8>> {
    let (first, second) = signature.split_at(signature.len() / 2);
    let numbers = [UintRef::new(first).ok()?, UintRef::new(second).ok()?];
    numbers.to_vec().to_der().ok()
}

fn signature_from_der(der: &[u8], size: usize) -> Option<Vec<u8>> {
    let numbers = Vec::<UintRef<'_>>::from_der(der).ok()?;
    if numbers.len() != 2 {
        return None;
    }
    let mut signature = Vec::with_capacity(size * 2);
    for number in numbers {
        let number = number.as_bytes();
        signature.resize(signature.len() + size.checked_sub(number.len())?, 0);
        signature.extend_from_slice(number);
    }
    Some(signature)
}

/// What a signature is made with besides the key.
pub(crate) struct Scheme {
    pub algorithm: Option<Algorithm>,
    pub data: Vec<u8>,
    /// Zero for what the key has.
    pub padding: i32,
    pub salt: Option<i32>,
    /// Whether the numbers of a signature with two are in DER.
    pub is_der: bool,
}

const NO_SIGNATURES: &str = "operation not supported for this keytype";
pub(crate) const NOT_ALLOWED: &str = "digest not allowed";
const NO_SUCH_PADDING: &str = "illegal or unsupported padding mode";
const FAILED: &str = "Signing failed";

impl Scheme {
    /// The hash function, which is SHA-256 unless the program says so.
    fn algorithm(&self) -> Algorithm {
        self.algorithm.unwrap_or(Algorithm::Sha256)
    }

    fn hash(&self) -> Vec<u8> {
        let algorithm = self.algorithm();
        let mut hash = algorithm.hash();
        hash.update(&self.data);
        hash.finish(algorithm.size())
    }

    /// The hash that a curve signs.
    fn curve_hash(&self) -> Result<Vec<u8>, &'static str> {
        if self.algorithm().is_extendable() {
            return Err("invalid digest");
        }
        Ok(self.hash())
    }

    /// The hash that DSA signs.
    fn group_hash(&self) -> Result<Vec<u8>, &'static str> {
        if groups::is_allowed(self.algorithm()) {
            Ok(self.hash())
        } else {
            Err(NOT_ALLOWED)
        }
    }

    /// How a key of RSA signs with PSS, or nothing if it's with PKCS #1 v1.5.
    fn pss(&self, purpose: Purpose, is_signing: bool) -> Result<Option<pss::Scheme>, &'static str> {
        let (is_only, limits) = match purpose {
            Purpose::Any => (false, None),
            Purpose::Pss(limits) => (true, limits),
        };
        let default = if is_only {
            Padding::Pss
        } else {
            Padding::Pkcs1
        };
        let padding = match self.padding {
            0 => Some(default),
            number => Padding::numbered(number),
        };
        if padding == Some(Padding::Pkcs1) && !is_only {
            return Ok(None);
        }
        let salt = if padding == Some(Padding::Pss) {
            // Only without a padding does the key decide this too.
            self.salt
                .or((self.padding != 0).then_some(pss::AS_LONG_AS_FITS))
        } else {
            None
        };
        let scheme = pss::Scheme::new(self.algorithm, salt, limits, is_signing);
        if padding == Some(Padding::Pss) || scheme.is_err() {
            return scheme.map(Some);
        }
        Err(if padding == Some(Padding::None) && !is_only {
            "invalid padding mode"
        } else {
            NO_SUCH_PADDING
        })
    }

    fn sign_with_rsa(
        &self,
        key: &RsaPrivateKey,
        purpose: Purpose,
    ) -> Result<Vec<u8>, &'static str> {
        match self.pss(purpose, true)? {
            Some(scheme) => scheme.sign(key, &self.data),
            None => rsa::sign(key, self.algorithm(), &self.hash()),
        }
    }

    fn verify_with_rsa(
        &self,
        key: &RsaPublicKey,
        purpose: Purpose,
        signature: &[u8],
    ) -> Result<bool, &'static str> {
        match self.pss(purpose, false)? {
            Some(scheme) => Ok(scheme.verify(key, &self.data, signature)),
            None => rsa::verify(key, self.algorithm(), &self.hash(), signature),
        }
    }

    /// The numbers of a signature that are after each other, as the program wants them.
    fn encoded(&self, signature: Vec<u8>) -> Option<Vec<u8>> {
        if self.is_der {
            signature_to_der(&signature)
        } else {
            Some(signature)
        }
    }
}

/// A signature, or why there is none.
pub(crate) fn sign(key: &Private, scheme: &Scheme) -> Result<Vec<u8>, &'static str> {
    let encoded = |signature: Option<Vec<u8>>| {
        let signature = signature.and_then(|signature| scheme.encoded(signature));
        signature.ok_or(FAILED)
    };
    match key {
        Private::Rsa(key) => scheme.sign_with_rsa(key, Purpose::Any),
        Private::RsaPss(key, limits) => scheme.sign_with_rsa(key, Purpose::Pss(*limits)),
        Private::Ec(curve, scalar) => encoded(curve.sign(scalar, &scheme.curve_hash()?)),
        Private::Dsa(key) => encoded(key.sign(&scheme.group_hash()?)),
        Private::Ed25519(key) => {
            use ed25519_dalek::Signer;
            let key = ed25519_dalek::SigningKey::from_bytes(key);
            Ok(key.sign(&scheme.data).to_bytes().to_vec())
        }
        Private::Ed448(key) => Ok(curve448::sign(key, &scheme.data)),
        Private::X25519(_) | Private::X448(_) | Private::Dh(_) => Err(NO_SIGNATURES),
    }
}

/// Whether a signature is valid, or why that can't be known.
pub(crate) fn verify(
    key: &Public,
    scheme: &Scheme,
    signature: &[u8],
) -> Result<bool, &'static str> {
    Ok(match key {
        Public::Rsa(key) => return scheme.verify_with_rsa(key, Purpose::Any, signature),
        Public::RsaPss(key, limits) => {
            return scheme.verify_with_rsa(key, Purpose::Pss(*limits), signature);
        }
        Public::Ec(curve, point) => {
            let hash = scheme.curve_hash()?;
            if scheme.is_der {
                signature_from_der(signature, curve.size())
                    .is_some_and(|signature| curve.verify(point, &hash, &signature))
            } else {
                curve.verify(point, &hash, signature)
            }
        }
        Public::Dsa(key) => key.verify(&scheme.group_hash()?, signature, scheme.is_der),
        Public::Ed25519(key) => {
            use ed25519_dalek::Verifier;
            let signature = ed25519_dalek::Signature::from_slice(signature);
            let key = ed25519_dalek::VerifyingKey::from_bytes(key);
            key.is_ok_and(|key| {
                signature.is_ok_and(|signature| key.verify(&scheme.data, &signature).is_ok())
            })
        }
        Public::Ed448(key) => curve448::verify(key, &scheme.data, signature),
        Public::X25519(_) | Public::X448(_) | Public::Dh(_) => return Err(NO_SIGNATURES),
    })
}

/// What RSA does with data itself.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operation {
    /// With a public key.
    Encrypt,
    /// That with the private one.
    Decrypt,
    /// Encrypts with a private key.
    Sign,
    /// Decrypts that with the public one.
    Recover,
}

impl Operation {
    pub(crate) fn is_private(self) -> bool {
        matches!(self, Self::Decrypt | Self::Sign)
    }
}

/// What RSA makes of data, or nothing if it can't.
pub(crate) fn rsa_cipher(
    operation: Operation,
    key: &Key,
    data: &[u8],
    padding: i32,
    algorithm: Algorithm,
    label: Vec<u8>,
) -> Option<Vec<u8>> {
    let padding = Padding::numbered(padding)?;
    if operation.is_private() {
        let key = key.private()?;
        let Private::Rsa(key) = &*key else {
            return None;
        };
        if operation == Operation::Decrypt {
            rsa::decrypt(key, data, padding, algorithm, label)
        } else {
            rsa::sign_data(key, data, padding)
        }
    } else {
        let key = key.public()?;
        let Public::Rsa(key) = &*key else {
            return None;
        };
        if operation == Operation::Encrypt {
            rsa::encrypt(key, data, padding, algorithm, label)
        } else {
            rsa::recover_data(key, data, padding)
        }
    }
}

/// The secret that two keys of the same kind share, or why there is none.
pub(crate) fn agree(private: &Private, public: &Public) -> Result<Vec<u8>, &'static str> {
    const FAILED: &str = "failed during derivation";
    match (private, public) {
        (Private::Ec(curve, scalar), Public::Ec(other, point)) if curve == other => {
            curve.agree(scalar, point).ok_or(FAILED)
        }
        (Private::X25519(private), Public::X25519(public)) => {
            let private = x25519_dalek::StaticSecret::from(*private);
            let secret = private.diffie_hellman(&x25519_dalek::PublicKey::from(*public));
            // Some public keys give the same secret for every private one.
            if secret.was_contributory() {
                Ok(secret.as_bytes().to_vec())
            } else {
                Err(FAILED)
            }
        }
        (Private::X448(private), Public::X448(public)) => curve448::agree(private, public)
            .map(Vec::from)
            .ok_or(FAILED),
        (Private::Dh(private), Public::Dh(public)) => private.agree(public),
        _ => Err("mismatching domain parameters"),
    }
}
