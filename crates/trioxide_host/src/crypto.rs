//! `native:crypto`: random bytes, hash functions and ciphers, for `node:crypto` and the global
//! `crypto`.
//!
//! The functions that take long end with a parameter `done`. With a function there, the work
//! happens on another thread and what comes of it is an event that calls `done`; without one, the
//! program waits. They have no result if they fail.

mod ciphers;
pub(crate) mod digests;

use std::cell::RefCell;

use subtle::ConstantTimeEq;
use trioxide_ecma::{self as js, Call, Completion, Value};

use self::{
    ciphers::{BLOCK, Cipher, Mode, Problem},
    digests::Algorithm,
};
use crate::{buffer, reactor};

fn bytes(call: &Call<'_>, index: usize) -> Vec<u8> {
    js::with_bytes(&call.argument(index), <[u8]>::to_vec).unwrap_or_default()
}

fn algorithm(call: &Call<'_>) -> Completion<Option<Algorithm>> {
    Ok(crate::text(call, 0)?.as_ascii().and_then(Algorithm::named))
}

/// The number at `index`, which is known to be one.
fn count(call: &Call<'_>, index: usize) -> Completion<u32> {
    Ok(u32::try_from(crate::size(call, index, 0)?).unwrap_or(u32::MAX))
}

/// Does the work here, or on another thread if the argument at `done` is a function.
fn run(
    call: &Call<'_>,
    done: usize,
    work: impl FnOnce() -> Option<Vec<u8>> + Send + 'static,
) -> Value {
    reactor::run(&call.argument(done), work, |output| {
        output.map_or(Value::Undefined, buffer::create)
    })
}

/// `fill_random(view, start, length)`: random bytes from the system, in all of the view if the
/// rest is left out.
pub fn fill_random(call: &Call<'_>) -> Completion {
    let start = crate::size(call, 1, 0)?;
    let length = crate::size(call, 2, usize::MAX)?;
    js::with_bytes_mut(&call.argument(0), |bytes| {
        let end = start.saturating_add(length).min(bytes.len());
        getrandom::fill(&mut bytes[start.min(end)..end]).expect("the system has random numbers");
    });
    Ok(Value::Undefined)
}

/// `equal(first, second)`: whether the bytes are the same, in a time that doesn't tell where
/// they differ.
pub fn equal(call: &Call<'_>) -> Completion {
    let first = bytes(call, 0);
    let is_equal = js::with_bytes(&call.argument(1), |second| {
        bool::from(first.as_slice().ct_eq(second))
    });
    Ok(is_equal.unwrap_or(false).into())
}

/// `digest_length(algorithm)`: how many bytes a hash has, below zero if it can also have any
/// other number. `undefined` for an unknown algorithm.
#[expect(clippy::cast_precision_loss, reason = "it is at most 64")]
pub fn digest_length(call: &Call<'_>) -> Completion {
    Ok(algorithm(call)?.map_or(Value::Undefined, |algorithm| {
        let size = algorithm.size() as f64;
        Value::from(if algorithm.is_extendable() {
            -size
        } else {
            size
        })
    }))
}

/// `hash(algorithm, bytes, length)`.
pub fn hash(call: &Call<'_>) -> Completion {
    let length = crate::size(call, 2, 0)?;
    Ok(algorithm(call)?.map_or(Value::Undefined, |algorithm| {
        let mut hash = algorithm.hash();
        js::with_bytes(&call.argument(1), |bytes| hash.update(bytes));
        buffer::create(hash.finish(length))
    }))
}

/// `hasher(algorithm, key)`: a hash of what comes a chunk at a time, or an HMAC if there is a
/// key. `undefined` if there is none. It is a function of an operation and its argument: 0 adds
/// bytes, 1 ends with a hash of some length and 2 makes another one with the same state.
pub fn hasher(call: &Call<'_>) -> Completion {
    let Some(algorithm) = algorithm(call)? else {
        return Ok(Value::Undefined);
    };
    let hash = match call.argument(1) {
        Value::Undefined => Some(algorithm.hash()),
        key => js::with_bytes(&key, |key| algorithm.hmac(key)).flatten(),
    };
    Ok(hash.map_or(Value::Undefined, hasher_of))
}

fn hasher_of(hash: Box<dyn digests::Digest>) -> Value {
    let state = RefCell::new(Some(hash));
    js::native_closure("hasher", move |call| {
        let mut state = state.borrow_mut();
        Ok(match crate::size(call, 0, 0)? {
            0 => {
                if let Some(hash) = &mut *state {
                    js::with_bytes(&call.argument(1), |bytes| hash.update(bytes));
                }
                Value::Undefined
            }
            1 => {
                let length = crate::size(call, 1, 0)?;
                state
                    .take()
                    .map_or(Value::Undefined, |hash| buffer::create(hash.finish(length)))
            }
            _ => state
                .as_ref()
                .map_or(Value::Undefined, |hash| hasher_of(hash.copy())),
        })
    })
}

/// `digest(algorithm, bytes, done)`.
pub fn digest(call: &Call<'_>) -> Completion {
    let algorithm = algorithm(call)?;
    let input = bytes(call, 1);
    Ok(run(call, 2, move || {
        let algorithm = algorithm?;
        let mut hash = algorithm.hash();
        hash.update(&input);
        Some(hash.finish(algorithm.size()))
    }))
}

/// `hmac(algorithm, key, bytes, expected, done)`: the code, or whether it is the expected one if
/// there is one.
pub fn hmac(call: &Call<'_>) -> Completion {
    let algorithm = algorithm(call)?;
    let key = bytes(call, 1);
    let input = bytes(call, 2);
    let expected = js::with_bytes(&call.argument(3), <[u8]>::to_vec);
    let code = move || {
        let mut code = algorithm?.hmac(&key)?;
        code.update(&input);
        Some(code.finish(0))
    };
    Ok(match expected {
        None => run(call, 4, code),
        Some(expected) => reactor::run(
            &call.argument(4),
            move || code().is_some_and(|code| code.ct_eq(&expected).into()),
            Value::from,
        ),
    })
}

/// `pbkdf2(algorithm, password, salt, iterations, length, done)`.
pub fn pbkdf2(call: &Call<'_>) -> Completion {
    let algorithm = algorithm(call)?;
    let [password, salt] = [1, 2].map(|index| bytes(call, index));
    let rounds = count(call, 3)?;
    let length = crate::size(call, 4, 0)?;
    Ok(run(call, 5, move || {
        let mut output = vec![0; length];
        algorithm?.pbkdf2(&password, &salt, rounds, &mut output)?;
        Some(output).filter(|output| !output.is_empty())
    }))
}

/// `hkdf(algorithm, key, salt, info, length, done)`.
pub fn hkdf(call: &Call<'_>) -> Completion {
    let algorithm = algorithm(call)?;
    let [key, salt, info] = [1, 2, 3].map(|index| bytes(call, index));
    let length = crate::size(call, 4, 0)?;
    Ok(run(call, 5, move || {
        let mut output = vec![0; length];
        algorithm?.hkdf(&key, &salt, &info, &mut output)?;
        Some(output).filter(|output| !output.is_empty())
    }))
}

/// `scrypt(password, salt, log2(N), r, p, length, done)`.
pub fn scrypt(call: &Call<'_>) -> Completion {
    let [password, salt] = [0, 1].map(|index| bytes(call, index));
    let cost = u8::try_from(count(call, 2)?).unwrap_or(u8::MAX);
    let parameters = scrypt::Params::new(cost, count(call, 3)?, count(call, 4)?);
    let length = crate::size(call, 5, 0)?;
    Ok(run(call, 6, move || {
        let mut output = vec![0; length];
        scrypt::scrypt(&password, &salt, &parameters.ok()?, &mut output).ok()?;
        Some(output)
    }))
}

fn problem(problem: Problem) -> Value {
    match problem {
        Problem::Length => "length",
        Problem::Padding => "padding",
        Problem::Tag => "tag",
        Problem::State => "state",
    }
    .into()
}

/// `cipher(mode, key, iv, encrypts)`: a cipher for what comes a chunk at a time, or `undefined`
/// if the key or the initialization vector doesn't fit. It is a function of an operation and its
/// argument, which returns a string if something is wrong: 0 adds data, 1 ends it, 2 adds data
/// that is only authenticated, 3 sets the tag to expect, 4 returns the tag and 5 sets whether
/// the end is padded.
pub fn cipher(call: &Call<'_>) -> Completion {
    let mode = match crate::text(call, 0)?.as_ascii() {
        Some("ecb") => Mode::Ecb,
        Some("cbc") => Mode::Cbc,
        Some("ctr") => Mode::Ctr,
        Some("gcm") => Mode::Gcm,
        Some("stream") => Mode::ChaCha20Poly1305,
        _ => return Ok(Value::Undefined),
    };
    let encrypts = js::to_boolean(&call.argument(3));
    let Some(cipher) = Cipher::new(mode, &bytes(call, 1), &bytes(call, 2), encrypts) else {
        return Ok(Value::Undefined);
    };
    let state = RefCell::new(cipher);
    Ok(js::native_closure("cipher", move |call| {
        let mut cipher = state.borrow_mut();
        let argument = call.argument(1);
        let nothing = |()| Value::Undefined;
        let result = match crate::size(call, 0, 0)? {
            0 => js::with_bytes(&argument, |bytes| cipher.update(bytes))
                .unwrap_or(Err(Problem::State))
                .map(buffer::create),
            1 => cipher.finish().map(buffer::create),
            2 => js::with_bytes(&argument, |bytes| cipher.add(bytes))
                .unwrap_or(Ok(()))
                .map(nothing),
            3 => js::with_bytes(&argument, |bytes| cipher.expect(bytes))
                .unwrap_or(Ok(()))
                .map(nothing),
            4 => Ok(cipher
                .tag()
                .map_or(Value::Undefined, |tag| buffer::create(tag.to_vec()))),
            _ => cipher.set_padding(js::to_boolean(&argument)).map(nothing),
        };
        Ok(result.unwrap_or_else(problem))
    }))
}

/// `aes(name, encrypts, key, data, iv, additional, length, done)`: what Web Crypto does with an
/// algorithm. The length is that of the tag for `AES-GCM`, in bytes, and that of the counter for
/// `AES-CTR`, in bits.
pub fn aes(call: &Call<'_>) -> Completion {
    let name = crate::text(call, 0)?;
    let name = name.as_ascii().unwrap_or_default().to_owned();
    let encrypts = js::to_boolean(&call.argument(1));
    let [key, data, iv, additional] = [2, 3, 4, 5].map(|index| bytes(call, index));
    let length = count(call, 6)?;
    Ok(run(call, 7, move || match name.as_str() {
        "AES-CBC" => {
            let mut cipher = Cipher::new(Mode::Cbc, &key, &iv, encrypts)?;
            let mut output = cipher.update(&data).ok()?;
            output.extend(cipher.finish().ok()?);
            Some(output)
        }
        "AES-CTR" => {
            let mut data = data;
            let start: [u8; BLOCK] = iv.try_into().ok()?;
            ciphers::count(&key, start, length, &mut data)?;
            Some(data)
        }
        "AES-GCM" => {
            let length = usize::try_from(length).ok()?;
            let mut cipher = Cipher::new(Mode::Gcm, &key, &iv, encrypts)?;
            cipher.add(&additional).ok()?;
            let (data, tag) = data.split_at(if encrypts {
                data.len()
            } else {
                data.len().checked_sub(length)?
            });
            if !encrypts {
                cipher.expect(tag).ok()?;
            }
            let mut output = cipher.update(data).ok()?;
            output.extend(cipher.finish().ok()?);
            if encrypts {
                output.extend_from_slice(cipher.tag()?.get(..length)?);
            }
            Some(output)
        }
        "AES-KW" => ciphers::wrap(&key, &data, encrypts),
        _ => None,
    }))
}
