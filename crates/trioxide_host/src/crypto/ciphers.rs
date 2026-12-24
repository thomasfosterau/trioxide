//! AES in its modes and ChaCha20-Poly1305, a chunk at a time.

use aes::{
    Aes128, Aes192, Aes256,
    cipher::{
        Array, Block, BlockModeDecrypt, BlockModeEncrypt, KeyInit, KeyIvInit, StreamCipher,
        consts::U16,
    },
};
use aes_kw::AesKw;
use chacha20::ChaCha20;
use ghash::{GHash, universal_hash::UniversalHash};
use poly1305::Poly1305;
use subtle::ConstantTimeEq;

pub const BLOCK: usize = 16;

/// What `node:crypto` has an error for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The input isn't as long as whole blocks.
    Length,
    /// The padding isn't as it should be.
    Padding,
    /// The data isn't what the tag was made for.
    Tag,
    /// It's too early or too late for the operation, or it isn't one of this cipher's.
    State,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Ecb,
    Cbc,
    Ctr,
    Gcm,
    ChaCha20Poly1305,
}

type AesBlock = Array<u8, U16>;

trait Blocks {
    fn apply(&mut self, blocks: &mut [AesBlock]);
}

struct Encryptor<M>(M);
struct Decryptor<M>(M);

impl<M: BlockModeEncrypt<BlockSize = U16>> Blocks for Encryptor<M> {
    fn apply(&mut self, blocks: &mut [Block<M>]) {
        self.0.encrypt_blocks(blocks);
    }
}

impl<M: BlockModeDecrypt<BlockSize = U16>> Blocks for Decryptor<M> {
    fn apply(&mut self, blocks: &mut [Block<M>]) {
        self.0.decrypt_blocks(blocks);
    }
}

/// Evaluates an expression with the AES of a key's length.
macro_rules! with_aes {
    ($key:expr, |$aes:ident| $body:expr) => {
        match $key.len() {
            16 => {
                type $aes = Aes128;
                $body
            }
            24 => {
                type $aes = Aes192;
                $body
            }
            32 => {
                type $aes = Aes256;
                $body
            }
            _ => None,
        }
    };
}

/// The stream of a block cipher that counts, in all of the block or its last 32 bits.
fn counter(key: &[u8], start: &[u8; BLOCK], is_short: bool) -> Option<Box<dyn StreamCipher>> {
    with_aes!(key, |Aes| Some(if is_short {
        Box::new(ctr::Ctr32BE::<Aes>::new_from_slices(key, start).ok()?) as Box<dyn StreamCipher>
    } else {
        Box::new(ctr::Ctr128BE::<Aes>::new_from_slices(key, start).ok()?)
    }))
}

enum Hash {
    Galois(Box<GHash>),
    Poly1305(Box<Poly1305>),
}

/// What makes the tag, of the additional data and the encrypted data.
struct Authenticator {
    hash: Hash,
    /// The start of a block.
    partial: Vec<u8>,
    /// Is added to the hash.
    mask: [u8; BLOCK],
    additional: u64,
    data: u64,
}

impl Authenticator {
    fn blocks(&mut self, bytes: &[u8]) {
        match &mut self.hash {
            Hash::Galois(hash) => hash.update_padded(bytes),
            Hash::Poly1305(hash) => hash.update_padded(bytes),
        }
    }

    fn update(&mut self, mut bytes: &[u8]) {
        if !self.partial.is_empty() {
            let added = bytes.len().min(BLOCK - self.partial.len());
            self.partial.extend_from_slice(&bytes[..added]);
            bytes = &bytes[added..];
            if self.partial.len() < BLOCK {
                return;
            }
            self.pad();
        }
        let whole = bytes.len() - bytes.len() % BLOCK;
        self.blocks(&bytes[..whole]);
        self.partial.extend_from_slice(&bytes[whole..]);
    }

    /// Ends a block with zeros, if one was started.
    fn pad(&mut self) {
        let partial = std::mem::take(&mut self.partial);
        self.blocks(&partial);
    }

    fn tag(mut self) -> [u8; BLOCK] {
        self.pad();
        let mut lengths = [0; BLOCK];
        let (first, second) = lengths.split_at_mut(BLOCK / 2);
        let is_galois = matches!(self.hash, Hash::Galois(_));
        for (place, length) in [(first, self.additional), (second, self.data)] {
            place.copy_from_slice(&if is_galois {
                (length * 8).to_be_bytes()
            } else {
                length.to_le_bytes()
            });
        }
        self.blocks(&lengths);
        let mut tag: [u8; BLOCK] = match self.hash {
            Hash::Galois(hash) => hash.finalize().into(),
            Hash::Poly1305(hash) => hash.finalize().into(),
        };
        for (byte, mask) in tag.iter_mut().zip(self.mask) {
            *byte ^= mask;
        }
        tag
    }
}

enum Engine {
    /// The input that isn't a whole block yet, and whether the end is padded.
    Blocks(Box<dyn Blocks>, Vec<u8>, bool),
    Stream(Box<dyn StreamCipher>, Option<Authenticator>),
    Done,
}

/// A cipher that is encrypting or decrypting.
pub struct Cipher {
    engine: Engine,
    encrypts: bool,
    has_data: bool,
    /// The tag that was made, or that the data should have.
    tag: Option<Vec<u8>>,
}

impl Cipher {
    /// Returns nothing if the length of the key or the initialization vector isn't right.
    pub fn new(mode: Mode, key: &[u8], iv: &[u8], encrypts: bool) -> Option<Self> {
        let blocks = |blocks| Engine::Blocks(blocks, Vec::new(), true);
        let engine = match mode {
            Mode::Ecb if !iv.is_empty() => return None,
            Mode::Ecb => blocks(with_aes!(key, |Aes| Some(if encrypts {
                Box::new(Encryptor(ecb::Encryptor::<Aes>::new_from_slice(key).ok()?))
                    as Box<dyn Blocks>
            } else {
                Box::new(Decryptor(ecb::Decryptor::<Aes>::new_from_slice(key).ok()?))
            }))?),
            Mode::Cbc => blocks(with_aes!(key, |Aes| Some(if encrypts {
                Box::new(Encryptor(
                    cbc::Encryptor::<Aes>::new_from_slices(key, iv).ok()?,
                )) as Box<dyn Blocks>
            } else {
                Box::new(Decryptor(
                    cbc::Decryptor::<Aes>::new_from_slices(key, iv).ok()?,
                ))
            }))?),
            Mode::Ctr => Engine::Stream(counter(key, iv.try_into().ok()?, false)?, None),
            Mode::Gcm => galois(key, iv)?,
            Mode::ChaCha20Poly1305 => {
                let mut stream = ChaCha20::new_from_slices(key, iv).ok()?;
                // The first block is the authenticator's key, of which it needs half.
                let mut first = [0; 64];
                stream.apply_keystream(&mut first);
                let hash = Poly1305::new_from_slice(&first[..32]).ok()?;
                authenticated(Box::new(stream), Hash::Poly1305(Box::new(hash)), [0; BLOCK])
            }
        };
        Some(Self {
            engine,
            encrypts,
            has_data: false,
            tag: None,
        })
    }

    fn is_authenticated(&self) -> bool {
        matches!(self.engine, Engine::Stream(_, Some(_)))
    }

    /// Adds data that is authenticated only, which comes first.
    pub fn add(&mut self, bytes: &[u8]) -> Result<(), Problem> {
        match &mut self.engine {
            Engine::Stream(_, Some(authenticator)) if !self.has_data => {
                authenticator.additional += bytes.len() as u64;
                authenticator.update(bytes);
                Ok(())
            }
            _ => Err(Problem::State),
        }
    }

    /// Encrypts or decrypts what it can of the data so far.
    pub fn update(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Problem> {
        match &mut self.engine {
            Engine::Blocks(blocks, input, pads) => {
                input.extend_from_slice(bytes);
                // What may be the padding waits for the end.
                let available = if *pads && !self.encrypts {
                    input.len().saturating_sub(1)
                } else {
                    input.len()
                };
                let rest = input.split_off(available - available % BLOCK);
                let mut output = std::mem::replace(input, rest);
                blocks.apply(Array::slice_as_chunks_mut(&mut output).0);
                Ok(output)
            }
            Engine::Stream(stream, authenticator) => {
                let mut output = bytes.to_vec();
                if let Some(authenticator) = authenticator {
                    if !self.has_data {
                        self.has_data = true;
                        authenticator.pad();
                    }
                    authenticator.data += bytes.len() as u64;
                    if !self.encrypts {
                        authenticator.update(bytes);
                    }
                }
                stream.apply_keystream(&mut output);
                if let Some(authenticator) = authenticator
                    && self.encrypts
                {
                    authenticator.update(&output);
                }
                Ok(output)
            }
            Engine::Done => Err(Problem::State),
        }
    }

    /// The end of the output.
    pub fn finish(&mut self) -> Result<Vec<u8>, Problem> {
        match std::mem::replace(&mut self.engine, Engine::Done) {
            Engine::Blocks(_, input, false) if input.is_empty() => Ok(input),
            Engine::Blocks(_, _, false) => Err(Problem::Length),
            Engine::Blocks(mut blocks, mut input, true) if self.encrypts => {
                let missing = BLOCK - input.len();
                input.resize(BLOCK, u8::try_from(missing).expect("at most a block"));
                blocks.apply(Array::slice_as_chunks_mut(&mut input).0);
                Ok(input)
            }
            Engine::Blocks(mut blocks, mut input, true) => {
                if input.len() != BLOCK {
                    return Err(Problem::Length);
                }
                blocks.apply(Array::slice_as_chunks_mut(&mut input).0);
                let padding = input[BLOCK - 1];
                let length = usize::from(padding);
                if !(1..=BLOCK).contains(&length)
                    || input[BLOCK - length..].iter().any(|&byte| byte != padding)
                {
                    return Err(Problem::Padding);
                }
                input.truncate(BLOCK - length);
                Ok(input)
            }
            Engine::Stream(_, None) => Ok(Vec::new()),
            Engine::Stream(_, Some(mut authenticator)) => {
                authenticator.pad();
                let tag = authenticator.tag();
                if self.encrypts {
                    self.tag = Some(tag.to_vec());
                    return Ok(Vec::new());
                }
                match &self.tag {
                    Some(expected) if bool::from(tag[..expected.len()].ct_eq(expected)) => {
                        Ok(Vec::new())
                    }
                    _ => Err(Problem::Tag),
                }
            }
            Engine::Done => Err(Problem::State),
        }
    }

    /// Sets the tag that the data should have, which is at most a block.
    pub fn expect(&mut self, tag: &[u8]) -> Result<(), Problem> {
        if self.encrypts || !self.is_authenticated() || self.tag.is_some() {
            return Err(Problem::State);
        }
        self.tag = Some(tag[..tag.len().min(BLOCK)].to_vec());
        Ok(())
    }

    /// The tag of what was encrypted.
    pub fn tag(&self) -> Option<&[u8]> {
        self.tag.as_deref().filter(|_| self.encrypts)
    }

    /// Sets whether the end is padded to a whole block.
    pub fn set_padding(&mut self, pads: bool) -> Result<(), Problem> {
        match &mut self.engine {
            Engine::Blocks(_, _, own) => *own = pads,
            Engine::Stream(..) => {}
            Engine::Done => return Err(Problem::State),
        }
        Ok(())
    }
}

fn authenticated(stream: Box<dyn StreamCipher>, hash: Hash, mask: [u8; BLOCK]) -> Engine {
    Engine::Stream(
        stream,
        Some(Authenticator {
            hash,
            partial: Vec::new(),
            mask,
            additional: 0,
            data: 0,
        }),
    )
}

/// AES-GCM (NIST SP 800-38D).
fn galois(key: &[u8], iv: &[u8]) -> Option<Engine> {
    if iv.is_empty() {
        return None;
    }
    let mut hash_key = [0; BLOCK];
    counter(key, &[0; BLOCK], true)?.apply_keystream(&mut hash_key);
    let hash = GHash::new_from_slice(&hash_key).ok()?;
    let mut start = [0; BLOCK];
    if iv.len() == 12 {
        start[..12].copy_from_slice(iv);
        start[BLOCK - 1] = 1;
    } else {
        let mut hash = hash.clone();
        hash.update_padded(iv);
        let mut length = [0; BLOCK];
        length[8..].copy_from_slice(&(iv.len() as u64 * 8).to_be_bytes());
        hash.update_padded(&length);
        start = hash.finalize().into();
    }
    let mut stream = counter(key, &start, true)?;
    let mut mask = [0; BLOCK];
    stream.apply_keystream(&mut mask);
    Some(authenticated(stream, Hash::Galois(Box::new(hash)), mask))
}

/// AES-CTR as in Web Crypto, where only some of the block's last bits count. Returns nothing if
/// there aren't enough of them for the data.
pub fn count(key: &[u8], start: [u8; BLOCK], bits: u32, data: &mut [u8]) -> Option<()> {
    let first = u128::from_be_bytes(start);
    let mask = u128::MAX.checked_shr(128 - bits).unwrap_or(0);
    let blocks = data.len().div_ceil(BLOCK) as u128;
    // The blocks until the counter is zero again, if there can be as many.
    let until = (mask - (first & mask)).saturating_add(1);
    if blocks > mask.saturating_add(1) {
        return None;
    }
    let split = usize::try_from(until)
        .ok()
        .and_then(|until| until.checked_mul(BLOCK))
        .map_or(data.len(), |split| split.min(data.len()));
    let (before, after) = data.split_at_mut(split);
    counter(key, &start, false)?.apply_keystream(before);
    if !after.is_empty() {
        counter(key, &(first & !mask).to_be_bytes(), false)?.apply_keystream(after);
    }
    Some(())
}

/// Wraps a key with another one, or takes it out again (RFC 3394).
pub fn wrap(key: &[u8], data: &[u8], wraps: bool) -> Option<Vec<u8>> {
    let mut output = vec![0; data.len() + BLOCK / 2];
    let length = with_aes!(key, |Aes| {
        let own = AesKw::<Aes>::new_from_slice(key).ok()?;
        let result = if wraps {
            own.wrap_key(data, &mut output)
        } else {
            own.unwrap_key(data, &mut output)
        };
        result.ok().map(<[u8]>::len)
    })?;
    output.truncate(length);
    Some(output)
}
