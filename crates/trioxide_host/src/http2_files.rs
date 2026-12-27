//! Responses of `node:http2` that are files: `respondWithFile` and `respondWithFD`.

use std::cell::Cell;

use trioxide_ecma::{
    self as js, Call, Completion, Cyclic, Header, Instance, Links, Object, Throw, Value, ValueLink,
};

use crate::{
    access::{call, get, is, put},
    buffer,
    errors::invalid_type,
    functions::{closure, function_of, is_function},
    http2::{
        errors::{self, plain},
        headers::{Purpose, write_headers},
        server::prepare_file,
        state::{Stream, Waiting},
        stream::INTERNAL_ERROR,
    },
};

plain! {
    send_directory = Error, "SEND_FILE", "Directories cannot be sent";
    send_unseekable = Error, "SEND_FILE_NOSEEK", "Offset or length can only be specified for regular files";
}

const PIECE: f64 = 65536.0;

/// Calls `node:fs`, whose functions programs may replace.
macro_rules! fs {
    ($call:expr, $name:literal $(, $argument:expr)* $(,)?) => {
        call!(&crate::fs::exports($call)?, $name $(, $argument)*)
    };
}

fn number(value: &Value) -> Completion<f64> {
    js::to_number(value)
}

/// A part of a file, as an object that `statCheck` may change. A negative length stands for all of
/// it, and a negative offset for where the file is.
fn part_of(options: &Value) -> Completion {
    let or = |value: Value, otherwise: i32| {
        if value.is_undefined() {
            otherwise.into()
        } else {
            value
        }
    };
    let literal = js::literal![js::key!("offset"), js::key!("length")];
    let part = [
        or(get!(options, "offset"), 0),
        or(get!(options, "length"), -1),
    ];
    Ok(js::object_literal(literal, part).into())
}

/// What is left to send of a file.
struct Sending {
    header: Header,
    stream: ValueLink,
    fd: ValueLink,
    /// The bytes that are being read.
    piece: ValueLink,
    /// What lets go of the file.
    done: ValueLink,
    position: Cell<f64>,
    left: Cell<f64>,
}

impl Cyclic for Sending {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.value(&self.stream);
        links.value(&self.fd);
        links.value(&self.piece);
        links.value(&self.done);
    }
}

impl Sending {
    fn finish(&self) -> Completion<()> {
        js::call(self.done.peek(), &Value::Undefined, &[])?;
        Ok(())
    }

    fn stream(&self) -> Completion<Stream> {
        Stream::this(self.stream.peek())
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a piece is small"
    )]
    fn read(this: &Instance<Self>, call: &Call<'_>) -> Completion<()> {
        let left = this.left.get();
        if left <= 0.0 {
            this.stream()?.shut_down()?;
            return this.finish();
        }
        let size = left.min(PIECE);
        let piece = buffer::create(vec![0; size as usize]);
        this.link_value(|it| &it.piece, piece.clone());
        let position = this.position.get();
        let position = if position < 0.0 {
            Value::Null
        } else {
            position.into()
        };
        let on_read = function_of(&js::key!(""), 2, this, |call| {
            let [this] = call.instances();
            let this: &Instance<Self> = this.instance();
            Self::on_read(this, call)?;
            Ok(Value::Undefined)
        });
        fs!(
            call,
            "read",
            this.fd.get(),
            piece,
            0,
            size,
            position,
            on_read
        );
        Ok(())
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a piece is small"
    )]
    fn on_read(this: &Instance<Self>, call: &Call<'_>) -> Completion<()> {
        let stream = this.stream()?;
        let is_destroyed = is!(&stream.object, "destroyed");
        if js::to_boolean(call.borrowed(0)) || is_destroyed {
            this.finish()?;
            if !is_destroyed {
                stream.close(INTERNAL_ERROR)?;
            }
            return Ok(());
        }
        let amount = number(call.borrowed(1))?;
        if amount == 0.0 {
            this.left.set(0.0);
            return Self::read(this, call);
        }
        this.left.update(|left| left - amount);
        if this.position.get() >= 0.0 {
            this.position.update(|position| position + amount);
        }
        let bytes = js::with_bytes(this.piece.peek(), |piece| piece[..amount as usize].to_vec());
        let on_written = function_of(&js::key!(""), 1, this, |call| {
            let [this] = call.instances();
            let this: &Instance<Self> = this.instance();
            if js::to_boolean(call.borrowed(0)) {
                this.finish()?;
            } else {
                Self::read(this, call)?;
            }
            Ok(Value::Undefined)
        });
        stream.write_bytes(bytes.unwrap_or_default(), Waiting::Function(on_written))?;
        Ok(())
    }
}

/// Answers with a part of an open file. `done` lets go of it.
fn send(
    call: &Call<'_>,
    stream: &Stream,
    fd: &Value,
    [headers, options, part, done]: [&Value; 4],
) -> Completion<()> {
    let state = &stream.state;
    state.are_headers_sent.set(true);
    let written = match write_headers(headers, Purpose::Response) {
        Ok(written) => written,
        Err(error) => {
            js::call(done, &Value::Undefined, &[])?;
            return stream.destroy(error.into_value());
        }
    };
    state.link_value(|it| &it.sent_headers, headers.clone());
    // The program can write nothing else, and the end is that of the file.
    put!(&stream.object, "_final", Value::Null);
    call!(&stream.object, "end");
    stream.send_response(written, false, is!(options, "waitForTrailers"))?;
    stream.track_write(1.0)?;
    let length = number(&get!(part, "length"))?;
    let sending = Instance::new(Sending {
        header: Header::default(),
        stream: ValueLink::new(stream.object.clone()),
        fd: ValueLink::new(fd.clone()),
        piece: ValueLink::default(),
        done: ValueLink::new(done.clone()),
        position: Cell::new(number(&get!(part, "offset"))?),
        left: Cell::new(if length < 0.0 { f64::INFINITY } else { length }),
    });
    Sending::read(&sending, call)
}

/// Whether `statCheck` lets the file be sent.
fn agrees(stream: &Stream, options: &Value, arguments: &[Value]) -> Completion<bool> {
    let check = get!(options, "statCheck");
    if is_function(&check) {
        let answer = js::call(&check, &stream.object, arguments)?;
        if js::is_strictly_equal(&answer, false) {
            return Ok(false);
        }
    }
    Ok(!stream.state.are_headers_sent.get())
}

/// `respondWithFD(fd, headers, options)`.
fn respond_with_fd(call: &Call<'_>) -> Completion {
    let (stream, given) = (Stream::this(call.this)?, call.borrowed(0));
    let (options, headers) = prepare_file(&stream, call.borrowed(1), call.borrowed(2))?;
    let is_handle = given.as_object().is_some() && is_function(&get!(given, "hold"));
    let (fd, release) = if is_handle {
        (get!(given, "fd"), call!(given, "hold"))
    } else if let Value::Number(_) = given {
        let nothing = js::native_method("", 0, |_| Ok(Value::Undefined));
        (given.clone(), nothing)
    } else {
        let expected = "of type number or an instance of FileHandle";
        return Err(invalid_type("fd", expected, given));
    };
    if get!(&options, "statCheck").is_undefined() {
        let part = part_of(&options)?;
        send(call, &stream, &fd, [&headers, &options, &part, &release])?;
        return Ok(Value::Undefined);
    }
    let values = [call.this, &fd, &options, &headers, &release];
    let on_stat = closure(values, |call| {
        let ([stream, fd, options, headers, release], error) = (call.values(), call.borrowed(0));
        let stream = &Stream::this(stream)?;
        let part = part_of(options)?;
        if js::to_boolean(error) {
            stream.destroy(error.clone())?;
        } else if stream.is_over()? {
            stream.destroy(errors::invalid_stream().into_value())?;
        } else {
            let arguments = [call.argument(1), headers.clone(), part.clone()];
            if agrees(stream, options, &arguments)? {
                send(call, stream, fd, [headers, options, &part, release])?;
                return Ok(Value::Undefined);
            }
        }
        js::call(release, &Value::Undefined, &[])
    });
    fs!(call, "fstat", fd, on_stat);
    Ok(Value::Undefined)
}

/// Tells the program that a file can't be sent.
fn fail(stream: &Stream, options: &Value, error: Value) -> Completion<()> {
    let on_error = get!(options, "onError");
    if js::to_boolean(&on_error) {
        js::call(&on_error, options, &[error])?;
        return Ok(());
    }
    stream.destroy(error)
}

/// `respondWithFile(path, headers, options)`.
fn respond_with_file(call: &Call<'_>) -> Completion {
    let stream = Stream::this(call.this)?;
    let (options, headers) = prepare_file(&stream, call.borrowed(1), call.borrowed(2))?;
    let on_open = closure([call.this, &options, &headers], |call| {
        let ([object, options, headers], error) = (call.values(), call.borrowed(0));
        let stream = Stream::this(object)?;
        if js::to_boolean(error) {
            fail(&stream, options, error.clone())?;
            return Ok(Value::Undefined);
        }
        let fd = call.borrowed(1);
        let done = closure([fd], |call| {
            let [fd] = call.values();
            let on_close = js::native_method("", 1, |call| {
                if js::to_boolean(call.borrowed(0)) {
                    return Err(Throw::new(call.argument(0)));
                }
                Ok(Value::Undefined)
            });
            Ok(fs!(call, "close", fd.clone(), on_close))
        });
        if stream.is_over()? {
            return js::call(&done, &Value::Undefined, &[]);
        }
        let on_stat = closure([object, options, headers, fd, &done], on_file_stat);
        Ok(fs!(call, "fstat", fd.clone(), on_stat))
    });
    fs!(call, "open", call.argument(0), js::string!("r"), on_open);
    Ok(Value::Undefined)
}

fn on_file_stat(call: &Call<'_>) -> Completion {
    let [stream, options, headers, fd, done] = call.values();
    let stream = &Stream::this(stream)?;
    let (error, stat) = (call.borrowed(0), call.borrowed(1));
    let part = part_of(options)?;
    let mut is_file = false;
    let failure = if js::to_boolean(error) {
        Some(error.clone())
    } else {
        is_file = js::to_boolean(&call!(stat, "isFile"));
        let is_part =
            !get!(options, "offset").is_undefined() || !get!(options, "length").is_undefined();
        if js::to_boolean(&call!(stat, "isDirectory")) {
            Some(send_directory().into_value())
        } else if !is_file && is_part {
            Some(send_unseekable().into_value())
        } else {
            None
        }
    };
    let finish = || js::call(done, &Value::Undefined, &[]);
    if let Some(failure) = failure {
        finish()?;
        fail(stream, options, failure)?;
    } else if stream.is_over()? {
        finish()?;
        stream.destroy(errors::invalid_stream().into_value())?;
    } else if !agrees(stream, options, &[stat.clone(), headers.clone()])? {
        finish()?;
    } else {
        if is_file {
            let rest = number(&get!(stat, "size"))? - number(&get!(&part, "offset"))?;
            let length = number(&get!(&part, "length"))?;
            let length = if length < 0.0 { rest } else { rest.min(length) };
            put!(&part, "length", length);
            put!(headers, "content-length", length);
        } else {
            put!(&part, "offset", -1);
        }
        send(call, stream, fd, [headers, options, &part, done])?;
    }
    Ok(Value::Undefined)
}

/// `internal/http2/files`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        exports.define_functions(&[
            ("respondWithFD", 3, respond_with_fd),
            ("respondWithFile", 3, respond_with_file),
        ]);
        crate::optional::provide_part(js::text!("http2Files"), exports.clone().into());
        exports
    });
    Ok(exports.into())
}
