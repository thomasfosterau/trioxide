//! The bytes of a blob, some of which can still be somewhere else.

use std::{ops::Range, rc::Rc, sync::Arc};

use trioxide_ecma::{self as js, Completion, Value};

/// What reading a [`Source`] gives: the bytes, or a promise of them.
pub(crate) enum Read {
    Bytes(Vec<u8>),
    Later(Value),
}

/// Bytes that aren't in memory.
pub(crate) trait Source {
    fn len(&self) -> usize;
    fn slice(&self, from: usize, to: usize) -> Completion<Rc<dyn Source>>;
    fn read(&self) -> Completion<Read>;
    /// What it is of the engine around a program, if it is from there.
    #[cfg(feature = "workers")]
    fn foreign(&self) -> Option<&dyn std::any::Any> {
        None
    }
}

/// A part of bytes that blobs of all threads share.
#[derive(Clone)]
pub(super) struct Sent {
    bytes: Arc<Vec<u8>>,
    range: Range<usize>,
}

impl Sent {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self {
            range: 0..bytes.len(),
            bytes: Arc::new(bytes),
        }
    }

    pub fn get(&self) -> &[u8] {
        &self.bytes[self.range.clone()]
    }
}

#[derive(Clone)]
pub(super) enum Part {
    Bytes(Sent),
    Source(Rc<dyn Source>),
}

impl Part {
    pub fn len(&self) -> usize {
        match self {
            Self::Bytes(own) => own.range.len(),
            Self::Source(own) => own.len(),
        }
    }

    pub fn slice(&self, from: usize, to: usize) -> Completion<Self> {
        Ok(match self {
            Self::Bytes(own) => {
                let start = own.range.start;
                Self::Bytes(Sent {
                    bytes: own.bytes.clone(),
                    range: start + from..start + to,
                })
            }
            Self::Source(own) => Self::Source(own.slice(from, to)?),
        })
    }

    pub fn read(&self) -> Completion<Read> {
        match self {
            Self::Bytes(own) => Ok(Read::Bytes(own.get().to_vec())),
            Self::Source(own) => own.read(),
        }
    }

    pub const fn is_in_memory(&self) -> bool {
        matches!(self, Self::Bytes(_))
    }

    pub fn sent(&self) -> Option<Sent> {
        match self {
            Self::Bytes(own) => Some(own.clone()),
            Self::Source(_) => None,
        }
    }
}

#[expect(clippy::cast_precision_loss, reason = "no blob is that large")]
pub(super) const fn number(length: usize) -> f64 {
    length as f64
}

/// `new Uint8Array` of these bytes.
pub(super) fn uint8_array(bytes: Vec<u8>) -> Value {
    let length = bytes.len();
    js::uint8_part(&js::array_buffer(bytes), 0, length)
}

/// Adds what the constructor got: a blob, bytes, or anything else as text.
pub(super) fn add(
    parts: &mut Vec<Part>,
    source: &Value,
    uses_native_endings: bool,
) -> Completion<()> {
    if let Some(blob) = super::blob_behind(source) {
        parts.extend(blob.parts.iter().cloned());
        return Ok(());
    }
    let buffer = js::viewed_part(source).map(|(buffer, ..)| buffer.into());
    let buffer = buffer.as_ref().unwrap_or(source);
    if js::object_kind(buffer) == Some("ArrayBuffer") && js::buffer_length(buffer).is_none() {
        let message = "Cannot perform Construct on a detached ArrayBuffer";
        return Err(js::type_error(message));
    }
    let bytes = if let Some(bytes) = js::with_bytes(source, <[u8]>::to_vec) {
        bytes
    } else {
        let mut text = js::to_string(source)?.to_string();
        if uses_native_endings {
            text = text.replace("\r\n", "\n");
        }
        text.into_bytes()
    };
    if !bytes.is_empty() {
        parts.push(Part::Bytes(Sent::new(bytes)));
    }
    Ok(())
}
