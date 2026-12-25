//! `native:asymmetric`: keys with a public and a private part, and what they do, for
//! `node:crypto` and `crypto.subtle`.
//!
//! JavaScript has a key as its bytes in the encodings that hold any kind, PKCS#8 and
//! `SubjectPublicKeyInfo`, so that it can go to another thread. The functions that take long end
//! with `done`, as in `native:crypto`, and none has a result if it fails.

mod curve448;
mod curves;
mod groups;
mod keys;
mod pss;
mod rsa;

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
use trioxide_ecma::{self as js, Call, Completion, Value};

use self::{
    curves::Curve,
    groups::GroupKey,
    keys::{Private, Public},
    pss::{Limits, Purpose},
    rsa::Padding,
};
use crate::{buffer, crypto::digests::Algorithm, reactor};

fn bytes(call: &Call<'_>, index: usize) -> Vec<u8> {
    js::with_bytes(&call.argument(index), <[u8]>::to_vec).unwrap_or_default()
}

fn name(call: &Call<'_>, index: usize) -> Completion<String> {
    let text = crate::text(call, index)?;
    Ok(text.as_ascii().unwrap_or_default().to_owned())
}

#[expect(clippy::cast_possible_truncation, reason = "saturates")]
fn integer(call: &Call<'_>, index: usize) -> Completion<i32> {
    Ok(js::to_number(&call.argument(index))? as i32)
}

fn buffer_or_nothing(bytes: Option<Vec<u8>>) -> Value {
    bytes.map_or(Value::Undefined, buffer::create)
}

fn list(values: impl IntoIterator<Item = Value>) -> Value {
    js::create_array_from_list(values).into()
}

/// `import_key(encoding, isPrivate, bytes)`: a key that is in `pkcs1`, `sec1`, `dsa`, `pkcs8`
/// or `spki`.
pub fn import_key(call: &Call<'_>) -> Completion {
    let encoding = name(call, 0)?;
    let bytes = bytes(call, 2);
    Ok(buffer_or_nothing(if js::to_boolean(&call.argument(1)) {
        match encoding.as_str() {
            "pkcs1" => Private::from_pkcs1(&bytes),
            "sec1" => Private::from_sec1(&bytes, None),
            "dsa" => Private::from_dsa(&bytes),
            _ => Private::from_der(&bytes),
        }
        .and_then(|key| key.to_der())
    } else {
        match encoding.as_str() {
            "pkcs1" => Public::from_pkcs1(&bytes),
            _ => Public::from_der(&bytes),
        }
        .and_then(|key| key.to_der())
    }))
}

/// `export_key(encoding, isPrivate, key)`.
pub fn export_key(call: &Call<'_>) -> Completion {
    let encoding = name(call, 0)?;
    let key = bytes(call, 2);
    Ok(buffer_or_nothing(if js::to_boolean(&call.argument(1)) {
        Private::from_der(&key).and_then(|key| match encoding.as_str() {
            "pkcs1" => key.to_pkcs1(),
            "sec1" => key.to_sec1(),
            _ => key.to_der(),
        })
    } else {
        Public::from_der(&key).and_then(|key| match encoding.as_str() {
            "pkcs1" => key.to_pkcs1(),
            _ => key.to_der(),
        })
    }))
}

/// `decrypt_key(bytes, passphrase)`: the PKCS#8 in an encrypted one.
pub fn decrypt_key(call: &Call<'_>) -> Completion {
    Ok(buffer_or_nothing(Private::decrypt(
        &bytes(call, 0),
        &bytes(call, 1),
    )))
}

/// `encrypt_key(key, bits, passphrase)`: PKCS#8 encrypted with AES in CBC mode.
pub fn encrypt_key(call: &Call<'_>) -> Completion {
    /// As many as OpenSSL's.
    const ROUNDS: u32 = 2048;
    let key = bytes(call, 0);
    let bits = integer(call, 1)?;
    let passphrase = bytes(call, 2);
    let encrypt = || {
        let mut salt = [0; 16];
        let mut iv = [0; 16];
        getrandom::fill(&mut salt).ok()?;
        getrandom::fill(&mut iv).ok()?;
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
        let info = PrivateKeyInfoRef::from_der(&key).ok()?;
        let encrypted = info.encrypt_with_params(parameters, &passphrase).ok()?;
        Some(encrypted.as_bytes().to_vec())
    };
    Ok(buffer_or_nothing(encrypt()))
}

/// `public_key(key)`: the public part of a private key.
pub fn public_key(call: &Call<'_>) -> Completion {
    let key = Private::from_der(&bytes(call, 0));
    Ok(buffer_or_nothing(
        key.and_then(|key| key.public()?.to_der()),
    ))
}

fn public_of(is_private: bool, key: &[u8]) -> Option<Public> {
    if is_private {
        Private::from_der(key)?.public()
    } else {
        Public::from_der(key)
    }
}

/// `key_details(isPrivate, key)`: `[type, curve]` or `["rsa", bits, exponent]`. After the same,
/// a key for PSS may have what its signatures are like: the hash function, that of the mask and
/// the least length of a salt. One of DSA has the bits of the prime and of the divisor.
pub fn key_details(call: &Call<'_>) -> Completion {
    let key = public_of(js::to_boolean(&call.argument(0)), &bytes(call, 1));
    let of_rsa = |kind: &'static str, key: &RsaPublicKey| {
        vec![
            kind.into(),
            f64::from(key.n().bit_width_vartime()).into(),
            buffer::create(key.e_bytes().into()),
        ]
    };
    let Some(key) = key else {
        return Ok(Value::Undefined);
    };
    Ok(list(match key {
        Public::Rsa(key) => of_rsa("rsa", &key),
        Public::RsaPss(key, limits) => {
            let mut details = of_rsa("rsa-pss", &key);
            if let Some(limits) = limits {
                details.extend([
                    limits.hash.name().into(),
                    limits.mask.name().into(),
                    f64::from(limits.salt).into(),
                ]);
            }
            details
        }
        Public::Dsa(key) => {
            let [prime, divisor] = key.bits().map(f64::from);
            vec!["dsa".into(), prime.into(), divisor.into()]
        }
        Public::Dh(_) => vec!["dh".into()],
        Public::Ec(curve, _) => vec!["ec".into(), curve.name().into()],
        Public::Ed25519(_) => vec!["ed25519".into()],
        Public::X25519(_) => vec!["x25519".into()],
        Public::Ed448(_) => vec!["ed448".into()],
        Public::X448(_) => vec!["x448".into()],
    }))
}

/// `key_parts(isPrivate, key)`: the numbers of a key. RSA's are `n`, `e`, `d`, `p`, `q`, `dp`,
/// `dq` and `qi`, those of a curve with points a point and a number, and those of the others the
/// public and the private key. Those of DSA, `dh` and `rsa-pss` have none.
pub fn key_parts(call: &Call<'_>) -> Completion {
    let bytes = bytes(call, 1);
    let private = js::to_boolean(&call.argument(0)).then(|| Private::from_der(&bytes));
    let public = match &private {
        None => Public::from_der(&bytes),
        Some(private) => private.as_ref().and_then(Private::public),
    };
    let Some(public) = public else {
        return Ok(Value::Undefined);
    };
    let mut parts: Vec<Vec<u8>> = match public {
        Public::Rsa(key) => vec![key.n_bytes().into(), key.e_bytes().into()],
        Public::Ec(_, point) => vec![point],
        Public::Ed25519(key) | Public::X25519(key) => vec![key.to_vec()],
        Public::Ed448(key) => vec![key.to_vec()],
        Public::X448(key) => vec![key.to_vec()],
        Public::RsaPss(..) | Public::Dsa(_) | Public::Dh(_) => return Ok(Value::Undefined),
    };
    match private.flatten() {
        None | Some(Private::RsaPss(..) | Private::Dsa(_) | Private::Dh(_)) => {}
        Some(Private::Rsa(key)) => parts.extend(private_parts(&key)),
        Some(Private::Ec(_, scalar)) => parts.push(scalar),
        Some(Private::Ed25519(key) | Private::X25519(key)) => parts.push(key.to_vec()),
        Some(Private::Ed448(key)) => parts.push(key.to_vec()),
        Some(Private::X448(key)) => parts.push(key.to_vec()),
    }
    Ok(list(parts.into_iter().map(buffer::create)))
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

/// `key_from_parts(kind, isPrivate, …)`: a key of the numbers that `key_parts` returns, of which
/// a private key needs `n`, `e`, `d`, `p` and `q` or the private one only. One of the kind `dh`
/// needs the prime, the generator and its own number. The other kinds are `rsa`, `ed25519`,
/// `x25519`, `ed448`, `x448` or the name of a curve.
pub fn key_from_parts(call: &Call<'_>) -> Completion {
    let kind = name(call, 0)?;
    let is_private = js::to_boolean(&call.argument(1));
    let part = |index: usize| bytes(call, index + 2);
    let number = |index: usize| {
        let bytes = part(index);
        let bits = u32::try_from(bytes.len() * 8).ok()?;
        BoxedUint::from_be_slice(&bytes, bits.max(8)).ok()
    };
    let private = || match kind.as_str() {
        "rsa" => {
            let primes = vec![number(3)?, number(4)?];
            let key = RsaPrivateKey::from_components(number(0)?, number(1)?, number(2)?, primes);
            Some(Private::Rsa(Box::new(key.ok()?)))
        }
        "ed25519" => Some(Private::Ed25519(part(0).try_into().ok()?)),
        "x25519" => Some(Private::X25519(part(0).try_into().ok()?)),
        "ed448" => Some(Private::Ed448(part(0).try_into().ok()?)),
        "x448" => Some(Private::X448(part(0).try_into().ok()?)),
        "dh" => Private::in_group(false, groups::sequence(&[&part(0), &part(1)])?, part(2)),
        curve => {
            let curve = Curve::named(curve)?;
            Some(Private::Ec(curve, curve.scalar(&part(0))?))
        }
    };
    let public = || match kind.as_str() {
        "rsa" => Some(Public::Rsa(Box::new(
            RsaPublicKey::new(number(0)?, number(1)?).ok()?,
        ))),
        "ed25519" => Some(Public::Ed25519(part(0).try_into().ok()?)),
        "x25519" => Some(Public::X25519(part(0).try_into().ok()?)),
        "ed448" => Some(Public::Ed448(part(0).try_into().ok()?)),
        "x448" => Some(Public::X448(part(0).try_into().ok()?)),
        "dh" => Public::in_group(false, groups::sequence(&[&part(0), &part(1)])?, part(2)),
        curve => {
            let curve = Curve::named(curve)?;
            Some(Public::Ec(curve, curve.point(&part(0))?))
        }
    };
    Ok(buffer_or_nothing(if is_private {
        private().and_then(|key| key.to_der())
    } else {
        public().and_then(|key| key.to_der())
    }))
}

/// `curve_name(name)`: OpenSSL's name of a curve with points, or `undefined`.
pub fn curve_name(call: &Call<'_>) -> Completion {
    Ok(Curve::named(&name(call, 0)?).map_or(Value::Undefined, |curve| curve.name().into()))
}

/// `generate_key(kind, size, detail, limits, done)`: a new private key, or a string that says why
/// there is none. RSA has the bits and the exponent, and DSA the bits of the prime and of the
/// divisor. The limits are the hash function, that of the mask and the length of the salt that a
/// key for PSS has, if any.
pub fn generate_key(call: &Call<'_>) -> Completion {
    let kind = name(call, 0)?;
    let size = crate::size(call, 1, 0)?;
    let detail = crate::size(call, 2, 0)?;
    let limits = limits(&call.argument(3))?;
    let generate = move || -> Result<Vec<u8>, &'static str> {
        const FAILED: &str = "Key generation failed";
        let key = match kind.as_str() {
            "rsa" | "rsa-pss" => {
                let exponent = BoxedUint::from(detail as u64);
                let key = RsaPrivateKey::new_with_exp(&mut SysRng, size, exponent);
                let key = Box::new(key.map_err(|_| FAILED)?);
                if kind == "rsa" {
                    Private::Rsa(key)
                } else {
                    Private::RsaPss(key, limits)
                }
            }
            "dsa" => Private::Dsa(Box::new(GroupKey::generate_dsa(size, detail)?)),
            "ed25519" => Private::Ed25519(random()),
            "x25519" => Private::X25519(random()),
            "ed448" => Private::Ed448(random()),
            "x448" => Private::X448(random()),
            curve => {
                let curve = Curve::named(curve).ok_or(FAILED)?;
                Private::Ec(curve, curve.generate())
            }
        };
        key.to_der().ok_or("Failed to encode private key")
    };
    Ok(reactor::run(&call.argument(4), generate, buffer_or_reason))
}

fn random<const SIZE: usize>() -> [u8; SIZE] {
    let mut key = [0; SIZE];
    getrandom::fill(&mut key).expect("the system has random numbers");
    key
}

fn limits(value: &Value) -> Completion<Option<Limits>> {
    if matches!(value, Value::Undefined) {
        return Ok(None);
    }
    let algorithm = |index: f64| {
        let name = js::to_string(&js::get_v(value, &js::to_property_key(&index.into())?)?)?;
        Completion::Ok(Algorithm::named(name.as_ascii().unwrap_or_default()))
    };
    let salt = js::to_number(&js::get_v(value, &js::to_property_key(&2.0.into())?)?)?;
    let [Some(hash), Some(mask)] = [algorithm(0.0)?, algorithm(1.0)?] else {
        return Ok(None);
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked before"
    )]
    let salt = salt as u8;
    Ok(Some(Limits { hash, mask, salt }))
}

fn buffer_or_reason(result: Result<Vec<u8>, &'static str>) -> Value {
    result.map_or_else(Value::from, buffer::create)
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
struct Scheme {
    algorithm: Option<Algorithm>,
    data: Vec<u8>,
    /// Zero for what the key has.
    padding: i32,
    salt: Option<i32>,
    /// Whether the numbers of a signature with two are in DER.
    is_der: bool,
}

const NO_SIGNATURES: &str = "operation not supported for this keytype";
const NOT_ALLOWED: &str = "digest not allowed";
const NO_SUCH_PADDING: &str = "illegal or unsupported padding mode";
const FAILED: &str = "Signing failed";

impl Scheme {
    /// The arguments from the second on.
    fn of(call: &Call<'_>) -> Completion<Self> {
        let salt = match call.argument(4) {
            Value::Undefined => None,
            _ => Some(integer(call, 4)?),
        };
        Ok(Self {
            algorithm: Algorithm::named(&name(call, 1)?),
            data: bytes(call, 2),
            padding: integer(call, 3)?,
            salt,
            is_der: js::to_boolean(&call.argument(5)),
        })
    }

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

/// `sign(key, algorithm, data, padding, salt, isDer, done)`: a signature, or a string that says
/// why there is none.
pub fn sign(call: &Call<'_>) -> Completion {
    let key = bytes(call, 0);
    let scheme = Scheme::of(call)?;
    let sign = move || match Private::from_der(&key).ok_or(FAILED)? {
        Private::Rsa(key) => scheme.sign_with_rsa(&key, Purpose::Any),
        Private::RsaPss(key, limits) => scheme.sign_with_rsa(&key, Purpose::Pss(limits)),
        Private::Ec(curve, scalar) => {
            let signature = curve.sign(&scalar, &scheme.curve_hash()?);
            signature
                .and_then(|signature| scheme.encoded(signature))
                .ok_or(FAILED)
        }
        Private::Dsa(key) => {
            let signature = key.sign(&scheme.group_hash()?);
            signature
                .and_then(|signature| scheme.encoded(signature))
                .ok_or(FAILED)
        }
        Private::Ed25519(key) => {
            use ed25519_dalek::Signer;
            let key = ed25519_dalek::SigningKey::from_bytes(&key);
            Ok(key.sign(&scheme.data).to_bytes().to_vec())
        }
        Private::Ed448(key) => Ok(curve448::sign(&key, &scheme.data)),
        Private::X25519(_) | Private::X448(_) | Private::Dh(_) => Err(NO_SIGNATURES),
    };
    Ok(reactor::run(&call.argument(6), sign, buffer_or_reason))
}

/// `verify(key, algorithm, data, padding, salt, isDer, signature, done)`: whether the signature
/// is valid, or a string that says why it can't be known.
pub fn verify(call: &Call<'_>) -> Completion {
    let key = bytes(call, 0);
    let scheme = Scheme::of(call)?;
    let signature = bytes(call, 6);
    let verify = move || {
        Ok(match Public::from_der(&key).ok_or(FAILED)? {
            Public::Rsa(key) => return scheme.verify_with_rsa(&key, Purpose::Any, &signature),
            Public::RsaPss(key, limits) => {
                return scheme.verify_with_rsa(&key, Purpose::Pss(limits), &signature);
            }
            Public::Ec(curve, point) => {
                let hash = scheme.curve_hash()?;
                let signature = if scheme.is_der {
                    signature_from_der(&signature, curve.size())
                } else {
                    Some(signature)
                };
                signature.is_some_and(|signature| curve.verify(&point, &hash, &signature))
            }
            Public::Dsa(key) => key.verify(&scheme.group_hash()?, &signature, scheme.is_der),
            Public::Ed25519(key) => {
                use ed25519_dalek::Verifier;
                let signature = ed25519_dalek::Signature::from_slice(&signature);
                let key = ed25519_dalek::VerifyingKey::from_bytes(&key);
                key.is_ok_and(|key| {
                    signature.is_ok_and(|signature| key.verify(&scheme.data, &signature).is_ok())
                })
            }
            Public::Ed448(key) => curve448::verify(&key, &scheme.data, &signature),
            Public::X25519(_) | Public::X448(_) | Public::Dh(_) => return Err(NO_SIGNATURES),
        })
    };
    let result = |result: Result<bool, &'static str>| result.map_or_else(Value::from, Value::from);
    Ok(reactor::run(&call.argument(7), verify, result))
}

/// `rsa_cipher(operation, key, data, padding, algorithm, label, done)`: 0 encrypts with a public
/// key and 1 decrypts that with the private one. 2 encrypts with a private key and 3 decrypts
/// that with the public one.
pub fn rsa_cipher(call: &Call<'_>) -> Completion {
    let operation = crate::size(call, 0, 0)?;
    let [key, data] = [1, 2].map(|index| bytes(call, index));
    let padding = Padding::numbered(integer(call, 3)?);
    let algorithm = Algorithm::named(&name(call, 4)?);
    let label = bytes(call, 5);
    let work = move || {
        let padding = padding?;
        if operation == 0 || operation == 3 {
            let Public::Rsa(key) = Public::from_der(&key)? else {
                return None;
            };
            if operation == 0 {
                rsa::encrypt(&key, &data, padding, algorithm?, label)
            } else {
                rsa::recover_data(&key, &data, padding)
            }
        } else {
            let Private::Rsa(key) = Private::from_der(&key)? else {
                return None;
            };
            if operation == 1 {
                rsa::decrypt(&key, &data, padding, algorithm?, label)
            } else {
                rsa::sign_data(&key, &data, padding)
            }
        }
    };
    Ok(reactor::run(&call.argument(6), work, buffer_or_nothing))
}

/// `agree(privateKey, publicKey, done)`: the secret that two keys of the same kind share, or a
/// string that says why there is none.
pub fn agree(call: &Call<'_>) -> Completion {
    const FAILED: &str = "failed during derivation";
    let [private, public] = [0, 1].map(|index| bytes(call, index));
    let agree = move || {
        let private = Private::from_der(&private).ok_or(FAILED)?;
        let public = Public::from_der(&public).ok_or(FAILED)?;
        match (private, public) {
            (Private::Ec(curve, scalar), Public::Ec(other, point)) if curve == other => {
                curve.agree(&scalar, &point).ok_or(FAILED)
            }
            (Private::X25519(private), Public::X25519(public)) => {
                let private = x25519_dalek::StaticSecret::from(private);
                let secret = private.diffie_hellman(&x25519_dalek::PublicKey::from(public));
                // Some public keys give the same secret for every private one.
                if secret.was_contributory() {
                    Ok(secret.as_bytes().to_vec())
                } else {
                    Err(FAILED)
                }
            }
            (Private::X448(private), Public::X448(public)) => curve448::agree(&private, &public)
                .map(Vec::from)
                .ok_or(FAILED),
            (Private::Dh(private), Public::Dh(public)) => private.agree(&public),
            _ => Err("mismatching domain parameters"),
        }
    };
    Ok(reactor::run(&call.argument(2), agree, buffer_or_reason))
}
