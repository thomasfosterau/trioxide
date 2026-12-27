//! Hash functions of `fetch`.

use sha2::{Digest, Sha256, Sha384, Sha512};

/// The hash of some bytes, unless the algorithm is unknown.
pub(crate) fn hash(algorithm: &str, bytes: &[u8]) -> Option<Vec<u8>> {
    Some(match algorithm {
        "sha256" => Sha256::digest(bytes).to_vec(),
        "sha384" => Sha384::digest(bytes).to_vec(),
        "sha512" => Sha512::digest(bytes).to_vec(),
        _ => return None,
    })
}
