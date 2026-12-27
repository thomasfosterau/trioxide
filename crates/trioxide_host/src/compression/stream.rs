//! The streams of `node:zlib`, whatever they compress with.

use std::{cell::Cell, rc::Rc};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, FunctionKind, Method, Symbol, Value,
};

use super::{
    formats::{check_level, check_strategy},
    own_handle, process_now,
};
use crate::{
    buffer,
    codec::{Handle, Outcome},
    common::{closure, is_function, process},
    streams::finished_any,
};

const SYNC_FLUSH: i32 = 2;

/// How strong each of zlib's ways to flush is.
const STRENGTH: [u8; 6] = [0, 2, 3, 4, 5, 1];

thread_local! {
    pub(super) static ERROR: Symbol = Symbol::new(Some("kError".into()));
    /// Empty chunks that tell a stream to flush, among those that it's given.
    static FLUSHES: [Value; 6] = std::array::from_fn(|_| buffer::create(Vec::new()));
}

macro_rules! read {
    ($stream:expr, $name:literal) => {
        js::get_v_at($stream, js::site!($name))?
    };
}

macro_rules! read_number {
    ($stream:expr, $name:literal) => {
        js::to_number(&read!($stream, $name))?
    };
}

macro_rules! write {
    ($stream:expr, $name:literal, $value:expr) => {
        js::put_value_at($stream, js::site!($name), $value.into())?
    };
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it stays in range"
)]
fn flag(number: &Value) -> Completion<u8> {
    Ok(js::to_number(number)? as u8)
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it stays in range"
)]
fn to_size(number: f64) -> usize {
    number as usize
}

/// Calls something in the next tick, which has to be a function.
fn call_later(callback: &Value) -> Completion<()> {
    let process = process()?;
    let next_tick = Method::member(&process, js::site!("nextTick"))?;
    next_tick.call(std::slice::from_ref(callback), "process.nextTick")?;
    Ok(())
}

fn call_back(callback: &Value, values: &[Value]) -> Completion {
    js::call(callback, &Value::Undefined, values)
}

fn is_destroyed(stream: &Value) -> Completion<bool> {
    Ok(js::to_boolean(&read!(stream, "destroyed")))
}

fn destroy_with(stream: &Value, error: Value) -> Completion<()> {
    Method::member(stream, js::site!("destroy"))?.call(&[error], "stream.destroy")?;
    Ok(())
}

/// Programs may have replaced its `close`.
fn close_handle(stream: &Value) -> Completion<()> {
    let handle = read!(stream, "_handle");
    if !handle.is_nullish() {
        Method::member(&handle, js::site!("close"))?.call(&[], "handle.close")?;
    }
    write!(stream, "_handle", Value::Null);
    Ok(())
}

/// Gives a stream's codec the last chunk, without its events.
pub(super) fn finish_now(stream: &Value, chunk: &Value, flush: u8) -> Completion {
    thread_local!(static IGNORE: Value = js::native_method("", 1, |_| Ok(Value::Undefined)));
    let on = Method::member(stream, js::site!("on"))?;
    on.call(
        &[js::string!("error"), IGNORE.with(Clone::clone)],
        "stream.on",
    )?;
    let run = || {
        let space = to_size(read_number!(stream, "_chunkSize"));
        let most = read_number!(stream, "_maxOutputLength");
        let handle = own_handle(stream)?;
        process_now(&handle, chunk, flush, space, most)
    };
    let result = run();
    let closed = close_handle(stream);
    let (output, read) = result?;
    closed?;
    #[expect(clippy::cast_precision_loss, reason = "there is less memory")]
    let read = read as f64;
    write!(stream, "bytesWritten", read);
    Ok(buffer::create(output))
}

/// A chunk on its way through a codec.
struct Step {
    stream: Value,
    handle: Rc<Handle>,
    flush: u8,
    callback: Value,
    /// How much of the chunk is left.
    available: usize,
}

impl Step {
    fn run(self, input: Option<Vec<u8>>) -> Completion<()> {
        let size = read_number!(&self.stream, "_chunkSize");
        let space = to_size(size - read_number!(&self.stream, "_outOffset"));
        let (handle, flush) = (self.handle.clone(), self.flush);
        handle.process(input, flush, space, move |outcome| {
            self.finish(outcome, space)
        })
    }

    fn finish(mut self, outcome: Outcome, space: usize) -> Completion {
        let stream = self.stream.clone();
        if is_destroyed(&stream)? {
            return call_back(&self.callback, &[]);
        }
        let (output, left) = match outcome {
            Ok(progress) => progress,
            Err(problem) => {
                let error = problem.into_error().into_value();
                destroy_with(&stream, error.clone())?;
                js::put_value(&stream, &ERROR.with(Clone::clone).into(), error)?;
                return Ok(Value::Undefined);
            }
        };
        let written = output.len();
        #[expect(clippy::cast_precision_loss, reason = "there is less memory")]
        let [read, written_number] = [(self.available - left) as f64, written as f64];
        write!(
            &stream,
            "bytesWritten",
            read_number!(&stream, "bytesWritten") + read
        );
        self.available = left;
        let mut is_full = false;
        if written > 0 {
            let offset = read_number!(&stream, "_outOffset") + written_number;
            write!(&stream, "_outOffset", offset);
            let push = Method::member(&stream, js::site!("push"))?;
            is_full = !js::to_boolean(&push.call(&[buffer::create(output)], "stream.push")?);
        }
        if is_destroyed(&stream)? {
            return call_back(&self.callback, &[]);
        }
        if read_number!(&stream, "_outOffset") >= read_number!(&stream, "_chunkSize") {
            write!(&stream, "_outOffset", 0);
        }
        if written == space {
            if is_full {
                self.wait_for_reader()?;
            } else {
                self.run(None)?;
            }
            return Ok(Value::Undefined);
        }
        if left > 0 {
            // The data has ended before the input.
            if js::to_boolean(&read!(&stream, "_rejectGarbageAfterEnd")) {
                let error = js::coded_error(
                    ErrorKind::Type,
                    "ERR_TRAILING_JUNK_AFTER_STREAM_END",
                    "Trailing junk found after the end of the compressed stream",
                )
                .into_value();
                destroy_with(&stream, error.clone())?;
                return call_back(&self.callback, &[error]);
            }
            Method::member(&stream, js::site!("push"))?.call(&[Value::Null], "stream.push")?;
        }
        call_back(&self.callback, &[])
    }

    /// The rest waits until someone reads: until then, `_read` is a function that goes on.
    fn wait_for_reader(self) -> Completion<()> {
        /// What isn't a value of the program's.
        type Rest = (Rc<Handle>, Cell<u8>, Cell<usize>);
        let read = read!(&self.stream, "_read");
        let rest: Box<Rest> = Box::new((
            self.handle,
            Cell::new(self.flush),
            Cell::new(self.available),
        ));
        let rest = js::host_object(&Value::Null, rest).into();
        let captured = js::captured([], [&self.stream, &self.callback, &read, &rest], []);
        let next = js::function_create(
            FunctionKind::Method,
            &js::key!("_read"),
            1,
            captured,
            |call| {
                let [stream, callback, read, rest] = call.values();
                let rest: &Rest = js::host_data(rest).expect("it was made with it");
                write!(stream, "_read", read.clone());
                let step = Step {
                    stream: stream.clone(),
                    handle: rest.0.clone(),
                    flush: rest.1.get(),
                    callback: callback.clone(),
                    available: rest.2.get(),
                };
                step.run(None)?;
                let read = Method::member(stream, js::site!("_read"))?;
                read.call(&[call.argument(0)], "stream._read")?;
                Ok(Value::Undefined)
            },
        );
        write!(&self.stream, "_read", next);
        Ok(())
    }
}

fn process_chunk(stream: &Value, chunk: &Value, flush: u8, callback: &Value) -> Completion {
    let handle = read!(stream, "_handle");
    if !js::to_boolean(&handle) {
        call_later(callback)?;
        return Ok(Value::Undefined);
    }
    let input = js::with_bytes(chunk, <[u8]>::to_vec).unwrap_or_default();
    let step = Step {
        stream: stream.clone(),
        handle: own_handle(stream)?,
        flush,
        callback: callback.clone(),
        available: input.len(),
    };
    step.run(Some(input))?;
    Ok(Value::Undefined)
}

fn transform(call: &Call<'_>) -> Completion {
    let (stream, chunk) = (call.this, call.borrowed(0));
    let length = js::with_bytes(chunk, <[u8]>::len).unwrap_or(0);
    let mut flush = None;
    if length == 0 {
        flush = FLUSHES.with(|all| all.iter().position(|own| js::is_strictly_equal(own, chunk)));
    }
    let mut flush = match flush.and_then(|flush| u8::try_from(flush).ok()) {
        Some(flush) => flush,
        None => flag(&read!(stream, "_defaultFlushFlag"))?,
    };
    #[expect(clippy::cast_precision_loss, reason = "there is less memory")]
    if js::to_boolean(&read!(stream, "writableEnded"))
        && js::is_strictly_equal(&read!(stream, "writableLength"), length as f64)
    {
        let last = flag(&read!(stream, "_finishFlushFlag"))?;
        let strength = |flush: u8| STRENGTH.get(usize::from(flush)).copied();
        if strength(flush) <= strength(last) {
            flush = last;
        }
    }
    process_chunk(stream, chunk, flush, call.borrowed(2))
}

fn flush(call: &Call<'_>) -> Completion {
    let (stream, mut kind, mut callback) = (call.this, call.argument(0), call.argument(1));
    if is_function(&kind) || (kind.is_undefined() && !js::to_boolean(&callback)) {
        callback = kind;
        kind = read!(stream, "_defaultFullFlushFlag");
    }
    if js::to_boolean(&read!(stream, "writableFinished")) {
        if js::to_boolean(&callback) {
            call_later(&callback)?;
        }
    } else if js::to_boolean(&read!(stream, "writableEnded")) {
        if js::to_boolean(&callback) {
            let once = Method::member(stream, js::site!("once"))?;
            once.call(&[js::string!("end"), callback], "stream.once")?;
        }
    } else {
        let kind = usize::from(flag(&kind)?);
        let chunk = FLUSHES.with(|all| all.get(kind).cloned().unwrap_or_default());
        let write = Method::member(stream, js::site!("write"))?;
        write.call(&[chunk, js::string!(""), callback], "stream.write")?;
    }
    Ok(Value::Undefined)
}

fn reset(call: &Call<'_>) -> Completion {
    let handle = read!(call.this, "_handle");
    if !js::to_boolean(&handle) {
        let code = "ERR_INTERNAL_ASSERTION";
        let kind = ErrorKind::Error;
        return Err(js::coded_error(kind, code, "zlib binding closed"));
    }
    Method::member(&handle, js::site!("reset"))?.call(&[], "handle.reset")
}

fn close(call: &Call<'_>) -> Completion {
    let callback = call.borrowed(0);
    if js::to_boolean(callback) {
        finished_any(call.this, &Value::Undefined, callback)?;
    }
    Method::member(call.this, js::site!("destroy"))?.call(&[], "stream.destroy")?;
    Ok(Value::Undefined)
}

pub(super) const METHODS: [(&str, u32, js::Code); 8] = [
    ("reset", 0, reset),
    ("_flush", 1, |call| {
        let empty = buffer::create(Vec::new());
        let transform = Method::member(call.this, js::site!("_transform"))?;
        let arguments = [empty, js::string!(""), call.argument(0)];
        transform.call(&arguments, "stream._transform")?;
        Ok(Value::Undefined)
    }),
    ("_final", 1, |call| {
        call_back(call.borrowed(0), &[])?;
        Ok(Value::Undefined)
    }),
    ("flush", 2, flush),
    ("close", 1, close),
    ("_destroy", 2, |call| {
        close_handle(call.this)?;
        call_back(call.borrowed(1), &[call.argument(0)])?;
        Ok(Value::Undefined)
    }),
    ("_transform", 3, transform),
    ("_processChunk", 3, |call| {
        let (chunk, flush) = (call.borrowed(0), flag(call.borrowed(1))?);
        let callback = call.borrowed(2);
        if is_function(callback) {
            process_chunk(call.this, chunk, flush, callback)
        } else {
            finish_now(call.this, chunk, flush)
        }
    }),
];

/// Names that are properties, how to read each, and how to set it.
pub(super) const ACCESSORS: [(&str, js::Code, Option<js::Code>); 2] = [
    (
        "_closed",
        |call| Ok((!js::to_boolean(&read!(call.this, "_handle"))).into()),
        None,
    ),
    (
        "bytesRead",
        |call| js::get_v_at(call.this, js::site!("bytesWritten")),
        Some(|call| {
            write!(call.this, "bytesWritten", call.argument(0));
            Ok(Value::Undefined)
        }),
    ),
];

/// `params(level, strategy, callback)`
pub(super) fn set_parameters(call: &Call<'_>) -> Completion {
    let (stream, level, strategy) = (call.this, call.borrowed(0), call.borrowed(1));
    let callback = call.borrowed(2);
    check_level(level, "level")?;
    check_strategy(strategy, "strategy")?;
    if js::is_strictly_equal(&read!(stream, "_level"), level)
        && js::is_strictly_equal(&read!(stream, "_strategy"), strategy)
    {
        call_later(callback)?;
        return Ok(Value::Undefined);
    }
    // What was written before still has the old ones.
    let done = closure("", [stream, level, strategy, callback], |call| {
        let [stream, level, strategy, callback] = call.values();
        let error = call.borrowed(0);
        let handle = read!(stream, "_handle");
        if !js::to_boolean(error) && !is_destroyed(stream)? && js::to_boolean(&handle) {
            let params = Method::member(&handle, js::site!("params"))?;
            params.call(&[level.clone(), strategy.clone()], "handle.params")?;
            write!(stream, "_level", level.clone());
            write!(stream, "_strategy", strategy.clone());
        }
        if !callback.is_nullish() {
            call_back(callback, std::slice::from_ref(error))?;
        }
        Ok(Value::Undefined)
    });
    let flush = Method::member(stream, js::site!("flush"))?;
    flush.call(&[SYNC_FLUSH.into(), done], "stream.flush")?;
    Ok(Value::Undefined)
}

/// What `_handle` can do.
pub(super) const HANDLE_METHODS: [(&str, u32, js::Code); 3] = [
    ("close", 0, |call| {
        super::handle_of(call.this)?.close();
        Ok(Value::Undefined)
    }),
    ("params", 1, |call| {
        super::handle_of(call.this)?.set_level(js::to_int32(call.borrowed(0))?)?;
        Ok(Value::Undefined)
    }),
    ("reset", 0, |call| {
        super::handle_of(call.this)?.reset()?;
        Ok(Value::Undefined)
    }),
];

pub(super) fn define_all(prototype: &js::Object) {
    for (name, get, set) in ACCESSORS {
        let shown = Attributes {
            writable: false,
            ..Attributes::ALL
        };
        prototype.define_accessor(name, get, set, shown);
    }
    prototype.define_functions(&METHODS);
}
