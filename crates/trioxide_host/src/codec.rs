//! What the codecs of `node:zlib` have in common: they take bytes a chunk at a time and fill the
//! space there is for output, here or on another thread.

use std::{cell::RefCell, rc::Rc};

use trioxide_ecma::{self as js, Call, Value};

use crate::{buffer, reactor};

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

    pub fn to_value(&self) -> Value {
        js::create_array_from_list([
            self.message.as_str().into(),
            self.number.into(),
            self.code.as_str().into(),
        ])
        .into()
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
type Outcome = Result<(Vec<u8>, usize), Problem>;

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

/// What turns a codec and its outcome into the value a program gets.
type Finish<C> = Box<dyn FnOnce((State<C>, Outcome)) -> Value>;

fn nothing(result: Result<(), Problem>) -> Value {
    match result {
        Ok(()) => Value::Undefined,
        Err(problem) => problem.to_value(),
    }
}

/// A function of an operation and its arguments. 0 takes input, or `undefined` to go on with
/// what is left, a way to flush, the space for output and maybe a function to call when it's
/// done on another thread; it returns the output and how much input is left. 1 starts again, and
/// 2 sets the level to its third. All return an array of three if something is wrong.
pub fn handle(codec: Result<Box<dyn Codec + Send>, Problem>) -> Value {
    with(codec, |done, mut state, flush, space, finish| {
        let work = move || {
            let outcome = state.step(flush, space);
            (state, outcome)
        };
        reactor::run(done, work, finish)
    })
}

/// [`handle`] for a codec that can't go to another thread: it works here, and calls later.
#[cfg(feature = "zstd")]
pub fn handle_here(codec: Result<Box<dyn Codec>, Problem>) -> Value {
    with(codec, |done, mut state, flush, space, finish| {
        let outcome = state.step(flush, space);
        let result = finish((state, outcome));
        if done.as_callable().is_none() {
            return result;
        }
        let done = done.clone();
        js::queue_event(move || js::call(&done, &Value::Undefined, &[result]));
        Value::Undefined
    })
}

fn with<C: Codec + ?Sized + 'static>(
    codec: Result<Box<C>, Problem>,
    run: impl Fn(&Value, State<C>, u8, usize, Finish<C>) -> Value + 'static,
) -> Value {
    let codec = match codec {
        Ok(codec) => codec,
        Err(problem) => return problem.to_value(),
    };
    let state = Rc::new(RefCell::new(Some(State {
        codec,
        input: Vec::new(),
        start: 0,
    })));
    js::native_closure("codec", move |call: &Call<'_>| {
        let operation = crate::size(call, 0, 0)?;
        let number = js::to_int32(&call.argument(2))?;
        let space = crate::size(call, 3, 0)?;
        // It is away while another thread works on it.
        let Some(mut own) = state.borrow_mut().take() else {
            return Ok(Value::Undefined);
        };
        if operation != 0 {
            let result = match operation {
                1 => own.codec.reset(),
                _ => own.codec.set_level(number),
            };
            *state.borrow_mut() = Some(own);
            return Ok(nothing(result));
        }
        if let Some(input) = js::with_bytes(&call.argument(1), <[u8]>::to_vec) {
            own.input = input;
            own.start = 0;
        }
        let flush = u8::try_from(number).unwrap_or(u8::MAX);
        let state = Rc::clone(&state);
        let finish = move |(own, outcome): (State<C>, Outcome)| {
            *state.borrow_mut() = Some(own);
            match outcome {
                Ok((output, left)) => js::create_array_from_list([
                    buffer::create(output),
                    f64::from(u32::try_from(left).unwrap_or(u32::MAX)).into(),
                ])
                .into(),
                Err(problem) => problem.to_value(),
            }
        };
        Ok(run(&call.argument(4), own, flush, space, Box::new(finish)))
    })
}
