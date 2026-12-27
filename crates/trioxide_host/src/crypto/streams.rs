//! What makes streams of hashes and ciphers, in the programs that use them so.

use trioxide_ecma::{Call, Completion, Object};

use crate::{optional, streams};

/// `internal/crypto/streams`.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        optional::provide_part("Transform".into(), streams::transform()?.into());
        optional::provide_part("Writable".into(), streams::writable_class()?.into());
        Object::new()
    });
    Ok(made.into())
}
