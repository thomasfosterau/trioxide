//! `native:digest`: hash functions.

use sha2::{Digest, Sha256, Sha384, Sha512};
use trioxide_ecma::{self as js, Call, Completion, Value};

/// `digest(algorithm, bytes)`: the hash, or `undefined` for an unknown algorithm.
pub fn digest(call: &Call<'_>) -> Completion {
    let algorithm = crate::text(call, 0)?;
    let hash = js::with_bytes(&call.argument(1), |bytes| {
        Some(match algorithm.as_ascii()? {
            "sha256" => Sha256::digest(bytes).to_vec(),
            "sha384" => Sha384::digest(bytes).to_vec(),
            "sha512" => Sha512::digest(bytes).to_vec(),
            _ => return None,
        })
    });
    Ok(match hash.flatten() {
        Some(hash) => js::create_uint8_array(hash).into(),
        None => Value::Undefined,
    })
}
