//! What the codecs of `node:zlib` have in common: they take bytes a chunk at a time and fill the
//! space there is for output, here or on another thread.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use trioxide_ecma::{self as js, Attributes, Completion, ErrorKind, Throw};

use crate::reactor;

/// What went wrong, as the `message`, `errno` and `code` of an error.
#[derive(Debug, Clone)]
pub struct Problem {
    pub message: String,
    pub number: i32,
    pub code: String,
}

impl Problem {
    pub fn new(message: impl Into<String>, number: i32, code: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            number,
            code: code.into(),
        }
    }

    /// The data ends too early.
    pub fn end() -> Self {
        Self::new("unexpected end of file", -5, "Z_BUF_ERROR")
    }

    /// The error that a program gets.
    #[cold]
    pub fn into_error(self) -> Throw {
        let error = js::error_object(ErrorKind::Error, &self.message);
        error.define_value("errno", self.number, Attributes::ALL);
        error.define_value("code", self.code, Attributes::ALL);
        Throw::new(error.into())
    }
}

/// How far a codec came: the bytes it wrote, and those of the input it left.
pub struct Progress {
    pub written: usize,
    pub left: usize,
}

/// Something that compresses or decompresses.
pub trait Codec {
    /// Takes input and fills the output as far as it can. `flush` is how much of what it holds
    /// back it has to write, in its own library's numbers.
    fn process(&mut self, input: &[u8], output: &mut [u8], flush: u8) -> Result<Progress, Problem>;

    /// Starts again with the same options.
    fn reset(&mut self) -> Result<(), Problem>;

    /// Sets the level of the data that follows.
    fn set_level(&mut self, _level: i32) -> Result<(), Problem> {
        Ok(())
    }
}

/// A codec with the input it's at.
struct State<C: ?Sized> {
    codec: Box<C>,
    input: Vec<u8>,
    /// Where what the codec hasn't taken starts.
    start: usize,
}

/// The next output and how much of the input is left.
pub type Outcome = Result<(Vec<u8>, usize), Problem>;

impl<C: Codec + ?Sized> State<C> {
    fn step(&mut self, flush: u8, space: usize) -> Outcome {
        let input = &self.input[self.start..];
        let mut output = vec![0; space];
        let Progress { written, left } = self.codec.process(input, &mut output, flush)?;
        output.truncate(written);
        if written < space / 2 {
            output.shrink_to_fit();
        }
        self.start = self.input.len() - left;
        Ok((output, left))
    }
}

/// A codec, by where it can work.
pub enum AnyCodec {
    Anywhere(Box<dyn Codec + Send>),
    /// It has to stay on its thread.
    #[cfg(feature = "zstd")]
    Here(Box<dyn Codec>),
}

enum Work {
    Anywhere(State<dyn Codec + Send>),
    #[cfg(feature = "zstd")]
    Here(State<dyn Codec>),
}

impl Work {
    fn codec(&mut self) -> &mut dyn Codec {
        match self {
            Self::Anywhere(state) => &mut *state.codec,
            #[cfg(feature = "zstd")]
            Self::Here(state) => &mut *state.codec,
        }
    }
}

/// A codec that a program uses, which only does one thing at a time.
pub struct Handle {
    /// Nothing while another thread works with it, and once it's closed.
    work: RefCell<Option<Work>>,
    is_closed: Cell<bool>,
}

fn state<C: ?Sized>(codec: Box<C>) -> State<C> {
    State {
        codec,
        input: Vec::new(),
        start: 0,
    }
}

#[cold]
fn closed() -> Throw {
    let code = "ERR_INTERNAL_ASSERTION";
    js::coded_error(ErrorKind::Error, code, "zlib binding closed")
}

/// `ERR_BUFFER_TOO_LARGE`.
#[cold]
pub fn too_large(most: f64) -> Throw {
    let most = js::number_to_string(most);
    let message = format!("Cannot create a Buffer larger than {most} bytes");
    js::coded_error(ErrorKind::Range, "ERR_BUFFER_TOO_LARGE", &message)
}

impl Handle {
    pub fn new(codec: AnyCodec) -> Rc<Self> {
        let work = match codec {
            AnyCodec::Anywhere(codec) => Work::Anywhere(state(codec)),
            #[cfg(feature = "zstd")]
            AnyCodec::Here(codec) => Work::Here(state(codec)),
        };
        Rc::new(Self {
            work: RefCell::new(Some(work)),
            is_closed: Cell::new(false),
        })
    }

    fn with_codec<T>(&self, run: impl FnOnce(&mut dyn Codec) -> T) -> Completion<T> {
        let mut work = self.work.borrow_mut();
        Ok(run(work.as_mut().ok_or_else(closed)?.codec()))
    }

    /// Gives it everything at once, for what that makes and how much of the input it read. The
    /// output has space for `space` bytes at a time, and may have `most` of them.
    pub fn process_all(
        &self,
        input: &[u8],
        flush: u8,
        space: usize,
        most: f64,
    ) -> Completion<(Vec<u8>, usize)> {
        self.with_codec(|codec| {
            let (mut output, mut rest) = (Vec::new(), input);
            loop {
                let start = output.len();
                output.resize(start + space, 0);
                let progress = codec.process(rest, &mut output[start..], flush);
                let Progress { written, left } = progress.map_err(Problem::into_error)?;
                output.truncate(start + written);
                rest = &rest[rest.len() - left..];
                #[expect(clippy::cast_precision_loss, reason = "there is less memory")]
                if output.len() as f64 > most {
                    return Err(too_large(most));
                }
                if written < space {
                    output.shrink_to_fit();
                    return Ok((output, input.len() - left));
                }
            }
        })?
    }

    /// Takes input, or goes on with what is left of it if there is none, where it doesn't keep the
    /// program waiting. `finish` runs in a later turn of the event loop.
    pub fn process(
        self: &Rc<Self>,
        input: Option<Vec<u8>>,
        flush: u8,
        space: usize,
        finish: impl FnOnce(Outcome) -> Completion + 'static,
    ) -> Completion<()> {
        fn take<C: ?Sized>(state: &mut State<C>, input: Option<Vec<u8>>) {
            if let Some(input) = input {
                state.input = input;
                state.start = 0;
            }
        }
        let work = self.work.borrow_mut().take().ok_or_else(closed)?;
        let own = self.clone();
        match work {
            Work::Anywhere(mut state) => {
                take(&mut state, input);
                let step = move || {
                    let outcome = state.step(flush, space);
                    (state, outcome)
                };
                reactor::perform("ZLIB", step, move |(state, outcome)| {
                    own.put_back(Work::Anywhere(state));
                    finish(outcome)
                });
            }
            #[cfg(feature = "zstd")]
            Work::Here(mut state) => {
                take(&mut state, input);
                let outcome = state.step(flush, space);
                own.put_back(Work::Here(state));
                js::queue_event(js::bind_task("ZLIB", move || finish(outcome)));
            }
        }
        Ok(())
    }

    fn put_back(&self, work: Work) {
        if !self.is_closed.get() {
            *self.work.borrow_mut() = Some(work);
        }
    }

    pub fn reset(&self) -> Completion<()> {
        let result = self.with_codec(|codec| codec.reset())?;
        result.map_err(Problem::into_error)
    }

    /// Sets the level of the data that follows.
    pub fn set_level(&self, level: i32) -> Completion<()> {
        let result = self.with_codec(|codec| codec.set_level(level))?;
        result.map_err(Problem::into_error)
    }

    pub fn close(&self) {
        self.is_closed.set(true);
        self.work.borrow_mut().take();
    }
}
