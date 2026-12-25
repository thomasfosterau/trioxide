//! Ed448 and X448, the larger counterparts of Ed25519 and X25519.

use ed448_goldilocks::{Signature, SigningKey, VerifyingKey};

/// A key of Ed448.
pub type Signing = [u8; 57];
/// A key of X448.
pub type Exchange = [u8; 56];

fn signing_key(key: &Signing) -> SigningKey {
    SigningKey::from(ed448_goldilocks::SecretKey::from(*key))
}

pub fn signing_public(key: &Signing) -> Signing {
    signing_key(key).verifying_key().to_bytes()
}

pub fn sign(key: &Signing, data: &[u8]) -> Vec<u8> {
    signing_key(key).sign_raw(data).to_bytes().to_vec()
}

pub fn verify(key: &Signing, data: &[u8], signature: &[u8]) -> bool {
    VerifyingKey::from_bytes(key).is_ok_and(|key| {
        Signature::from_slice(signature)
            .is_ok_and(|signature| key.verify_raw(&signature, data).is_ok())
    })
}

pub fn exchange_public(key: &Exchange) -> Exchange {
    x448::x448_unchecked(*key, x448::X448_BASEPOINT_BYTES)
}

/// The shared secret, unless the public key gives the same one for every private key.
pub fn agree(private: &Exchange, public: &Exchange) -> Option<Exchange> {
    x448::x448(*private, *public)
}
