//! `FileHandle`: the open files of `node:fs/promises`.

use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Deferred, ErrorKind, FunctionKind, Object, Symbol,
    Throw, Value,
};

use super::{
    arguments,
    operation::{Operation, at, rejected},
    prepare,
};
use crate::{
    common::{closure, object},
    errors::{check_boolean, check_object},
    optional::required_part,
};

struct Handle {
    /// The descriptor, or -1 once it is closed.
    descriptor: Cell<i32>,
    /// Closing waits for what still uses it.
    uses: Cell<usize>,
    /// The promise of `close` while it closes.
    closing: RefCell<Option<Deferred>>,
    is_locked: Cell<bool>,
}

/// Keeps a file open.
struct Hold(Rc<Handle>);

struct Classes {
    parent: Value,
    prototype: Object,
    lines: Object,
}

thread_local! {
    static CLASSES: OnceCell<Classes> = const { OnceCell::new() };
}

/// Makes the class, given `EventEmitter`.
pub(super) fn define(parent: &Value) -> Completion<()> {
    let (_, prototype) = js::native_class("FileHandle", 1, parent.as_object(), construct_nothing)?;
    let shape = Attributes::CONFIGURABLE;
    let fd = |call: &Call<'_>| Ok(this(call.this)?.descriptor.get().into());
    prototype.define_accessor("fd", fd, None, shape);
    prototype.define_methods(&[
        ("hold", 0, |call| {
            let held = Hold::of(&this(call.this)?);
            Ok(holding(held))
        }),
        ("appendFile", 2, |call| {
            write_whole(call.this, call.arguments)
        }),
        ("chmod", 1, |call| using(call, "fchmod", prepare::fchmod)),
        ("chown", 2, |call| using(call, "fchown", prepare::fchown)),
        ("datasync", 0, |call| {
            using(call, "fdatasync", prepare::fdatasync)
        }),
        ("sync", 0, |call| using(call, "fsync", prepare::fsync)),
        ("read", 4, read),
        ("readv", 2, readv),
        ("readFile", 1, |call| read_whole(call.this, call.arguments)),
        ("readLines", 0, |call| {
            let stream = stream(call, "ReadStream", "`readLines`")?;
            let prototype = CLASSES.with(|own| own.get().map(|own| own.lines.clone()));
            let lines = js::host_object(&prototype.map_or(Value::Null, Into::into), Box::new(()));
            lines.define_value(stream_key(), stream, Attributes::HIDDEN);
            Ok(lines.into())
        }),
        ("stat", 1, |call| using(call, "fstat", prepare::fstat)),
        ("truncate", 0, |call| {
            using(call, "ftruncate", prepare::ftruncate)
        }),
        ("utimes", 2, |call| using(call, "futimes", prepare::futimes)),
        ("write", 4, write),
        ("writev", 2, writev),
        ("writeFile", 2, |call| {
            write_whole(call.this, call.arguments)
        }),
        ("readableWebStream", 0, readable_web_stream),
        ("createReadStream", 0, |call| {
            stream(call, "ReadStream", "`createReadStream`")
        }),
        ("createWriteStream", 0, |call| {
            stream(call, "WriteStream", "`createWriteStream`")
        }),
    ]);
    prototype.define_symbol_method(Symbol::async_dispose(), 0, |call| {
        let handle = call.this.clone();
        js::async_function_start(|own| async move {
            let closed = js::Method::member(&handle, js::site!("close"))?;
            own.await_value(closed.call(&[], "this.close")?).await?;
            Ok(Value::Undefined)
        })
    });
    let classes = Classes {
        parent: parent.clone(),
        prototype,
        lines: lines()?,
    };
    // A program has one `node:fs/promises`.
    let _ = CLASSES.with(|own| own.set(classes));
    Ok(())
}

fn construct_nothing(_: &Call<'_>) -> Completion {
    Err(js::type_error("Illegal constructor"))
}

/// The `FileHandle` of a descriptor that was just opened.
pub(super) fn create(descriptor: &Value) -> Completion {
    let handle = Handle {
        descriptor: Cell::new(arguments::descriptor(descriptor, "fd")?),
        uses: Cell::new(1),
        closing: RefCell::default(),
        is_locked: Cell::new(false),
    };
    let (parent, prototype) = CLASSES.with(|own| {
        let own = own.get().expect("`define` came before");
        (own.parent.clone(), own.prototype.clone())
    });
    let own = js::host_object(&prototype.into(), Box::new(Rc::new(handle)));
    let value = Value::from(&own);
    js::call(&parent, &value, &[])?;
    // As in Node it needs no `this`.
    let captures = js::captured([], [&value], []);
    let close = js::function_create(
        FunctionKind::Method,
        &js::key!("close"),
        0,
        captures,
        |call| close(&call.values::<1>()[0]),
    );
    own.define_value("close", close, Attributes::ALL);
    Ok(value)
}

fn get(value: &Value) -> Option<Rc<Handle>> {
    js::host_data::<Rc<Handle>>(value).cloned()
}

pub(super) fn is_handle(value: &Value) -> bool {
    get(value).is_some()
}

fn this(value: &Value) -> Completion<Rc<Handle>> {
    get(value).ok_or_else(|| js::type_error("Receiver must be an instance of class FileHandle"))
}

impl Hold {
    fn of(handle: &Rc<Handle>) -> Self {
        handle.uses.update(|count| count + 1);
        Self(handle.clone())
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.0.release();
    }
}

impl Handle {
    /// Nothing uses it any more after the last one, and then it closes.
    fn release(self: &Rc<Self>) {
        self.uses.update(|count| count - 1);
        if self.uses.get() > 0 {
            return;
        }
        let own = self.clone();
        let done = Box::new(move |result| {
            if let Some(closing) = own.closing.take() {
                closing.settle(result);
            }
            Ok(Value::Undefined)
        });
        let closing = prepare::closing(self.descriptor.replace(-1));
        closing.later(done).expect("it has no signal");
    }

    /// Does something with the descriptor, and makes a promise of what comes of it.
    #[expect(clippy::unnecessary_wraps, reason = "it is what methods return")]
    fn using(
        self: &Rc<Self>,
        call: &'static str,
        prepare: impl FnOnce(i32) -> Completion<Operation>,
    ) -> Completion {
        let descriptor = self.descriptor.get();
        if descriptor == -1 {
            let error = js::error_object(ErrorKind::Error, "file closed");
            error.define_value("code", "EBADF", Attributes::ALL);
            error.define_value("syscall", call, Attributes::ALL);
            return Ok(rejected(Throw::new(error.into())));
        }
        let hold = Hold::of(self);
        let deferred = Deferred::new();
        let promise = deferred.promise();
        let own = deferred.clone();
        let started = prepare(descriptor).and_then(|operation| {
            operation.later(Box::new(move |result| {
                drop(hold);
                own.settle(result);
                Ok(Value::Undefined)
            }))
        });
        if let Err(error) = started {
            deferred.reject(error.into_value());
        }
        Ok(promise)
    }
}

/// A function that lets go of a file, once.
fn holding(hold: Hold) -> Value {
    let hold = js::host_object(&Value::Null, Box::new(Cell::new(Some(hold))));
    closure("release", [&hold.into()], |call| {
        release(&call.values::<1>()[0]);
        Ok(Value::Undefined)
    })
}

fn release(hold: &Value) {
    if let Some(hold) = js::host_data::<Cell<Option<Hold>>>(hold) {
        hold.take();
    }
}

fn close(value: &Value) -> Completion {
    let own = this(value)?;
    if let Some(closing) = own.closing.borrow().as_ref() {
        return Ok(closing.promise());
    }
    let closing = Deferred::new();
    let promise = closing.promise();
    if own.descriptor.get() == -1 {
        closing.resolve(Value::Undefined);
        return Ok(promise);
    }
    own.closing.replace(Some(closing));
    own.release();
    js::Method::member(value, js::site!("emit"))?.call(&["close".into()], "this.emit")?;
    Ok(promise)
}

/// A method that does with the descriptor what a function of `node:fs` does.
fn using(
    call: &Call<'_>,
    name: &'static str,
    prepare: fn(&[Value]) -> Completion<Operation>,
) -> Completion {
    this(call.this)?.using(name, |descriptor| {
        let mut given = vec![descriptor.into()];
        given.extend_from_slice(call.arguments);
        prepare(&given)
    })
}

/// `readFile(options)`, also for the function with that name.
pub(super) fn read_whole(handle: &Value, given: &[Value]) -> Completion {
    this(handle)?.using("readFile", |descriptor| {
        prepare::read_file(&[descriptor.into(), at(given, 0).clone()])
    })
}

/// `writeFile(data, options)`, also for the function with that name.
pub(super) fn write_whole(handle: &Value, given: &[Value]) -> Completion {
    this(handle)?.using("writeFile", |descriptor| {
        prepare::write_all(descriptor, at(given, 0), at(given, 1))
    })
}

/// What reading and writing result in: a count, and what was read or written.
fn counted(name: &'static str, own: &'static str, data: Value) -> impl FnOnce(Value) -> Completion {
    move |count| {
        let result = Object::create(None);
        result.define_value(name, count, Attributes::ALL);
        result.define_value(own, data, Attributes::ALL);
        Ok(result.into())
    }
}

/// An operation for which there is nothing to do.
fn nothing() -> Operation {
    Operation::starting(|done| match done {
        Some(done) => done(Ok(0.into())),
        None => Ok(0.into()),
    })
}

fn read(call: &Call<'_>) -> Completion {
    this(call.this)?.using("read", |descriptor| {
        let (view, place) = prepare::split_reading(call.arguments)?;
        let operation = prepare::read_into(descriptor, &view, &place)?;
        let operation = operation.unwrap_or_else(nothing);
        Ok(operation.map(counted("bytesRead", "buffer", view)))
    })
}

fn readv(call: &Call<'_>) -> Completion {
    this(call.this)?.using("readv", |descriptor| {
        let operation = prepare::read_vectors(descriptor, call.arguments)?;
        Ok(operation.map(counted("bytesRead", "buffers", call.argument(0))))
    })
}

fn write(call: &Call<'_>) -> Completion {
    this(call.this)?.using("write", |descriptor| {
        let data = call.argument(0);
        let is_empty = crate::util::types::is_view(&data) && arguments::length_of(&data) == 0;
        let operation = if is_empty {
            nothing()
        } else {
            let place = call.arguments.get(1..).unwrap_or_default();
            prepare::write_from(descriptor, &data, place)?
        };
        Ok(operation.map(counted("bytesWritten", "buffer", data)))
    })
}

fn writev(call: &Call<'_>) -> Completion {
    this(call.this)?.using("writev", |descriptor| {
        let operation = prepare::write_vectors(descriptor, call.arguments)?;
        Ok(operation.map(counted("bytesWritten", "buffers", call.argument(0))))
    })
}

/// A stream of `node:fs` that reads or writes the file.
fn stream(call: &Call<'_>, class: &'static str, api: &str) -> Completion {
    let streams = required_part(&"streams".into(), api)?;
    let options = Object::new();
    if !call.borrowed(0).is_nullish() {
        js::copy_data_properties(&options, call.borrowed(0), &[])?;
    }
    options.define_value("fd", call.this.clone(), Attributes::ALL);
    let class_value = crate::common::get(&streams, class)?;
    js::evaluate_new(&class_value, &[Value::Undefined, options.into()], class)
}

fn invalid_state(message: &str) -> Throw {
    let message = format!("Invalid state: {message}");
    js::coded_error(ErrorKind::Error, "ERR_INVALID_STATE", &message)
}

fn readable_web_stream(call: &Call<'_>) -> Completion {
    let own = this(call.this)?;
    if own.descriptor.get() == -1 {
        return Err(invalid_state("The FileHandle is closed"));
    }
    if own.closing.borrow().is_some() {
        return Err(invalid_state("The FileHandle is closing"));
    }
    if own.is_locked.get() {
        return Err(invalid_state("The FileHandle is locked"));
    }
    let options = call.borrowed(0);
    let mut closes = false;
    if !options.is_undefined() {
        check_object(options, "options")?;
        let own = js::get_v_at(options, js::site!("autoClose"))?;
        closes = !own.is_undefined() && check_boolean(&own, "options.autoClose")?;
    }
    let class = js::get_v_at(&js::host_global(), js::site!("ReadableStream"))?;
    if class.is_undefined() {
        required_part(&"web".into(), "`readableWebStream`")?;
    }
    own.is_locked.set(true);
    let hold = js::host_object(&Value::Null, Box::new(Cell::new(Some(Hold::of(&own)))));
    let values = [call.this, &hold.into(), &closes.into()];
    let source = object([
        ("type", "bytes".into()),
        ("autoAllocateChunkSize", 16384.into()),
        ("pull", closure("pull", values, pull)),
        (
            "cancel",
            closure("cancel", values, |call| {
                let values = call.values::<3>().clone();
                js::async_function_start(|own| async move {
                    end(&own, &values).await?;
                    Ok(Value::Undefined)
                })
            }),
        ),
    ]);
    js::evaluate_new(&class, &[source.into()], "ReadableStream")
}

/// Lets go of the file at the end of a web stream, and closes it if it should be.
async fn end(own: &js::Coroutine, values: &[Value]) -> Completion<()> {
    release(&values[1]);
    if js::to_boolean(&values[2]) {
        let closed = js::Method::member(&values[0], js::site!("close"))?;
        own.await_value(closed.call(&[], "file.close")?).await?;
    }
    Ok(())
}

fn pull(call: &Call<'_>) -> Completion {
    let (values, controller) = (call.values::<3>().clone(), call.argument(0));
    js::async_function_start(|own| async move {
        let request = js::get_v_at(&controller, js::site!("byobRequest"))?;
        let view = js::get_v_at(&request, js::site!("view"))?;
        let length = arguments::length_of(&view);
        let given = [view, 0.into(), length.into()];
        let read = js::Method::member(&values[0], js::site!("read"))?;
        let result = own.await_value(read.call(&given, "file.read")?).await?;
        let count = js::get_v_at(&result, js::site!("bytesRead"))?;
        if js::is_strictly_equal(&count, &Value::from(0)) {
            js::Method::member(&controller, js::site!("close"))?.call(&[], "controller.close")?;
            end(&own, &values).await?;
        }
        let respond = js::Method::member(&request, js::site!("respond"))?;
        respond.call(&[count], "request.respond")?;
        Ok(Value::Undefined)
    })
}

// Lines

fn stream_key() -> Symbol {
    thread_local! {
        static KEY: Symbol = Symbol::new(Some("stream".into()));
    }
    KEY.with(Clone::clone)
}

/// The prototype of what `readLines` returns: the lines of a stream, as far as an interface of
/// `node:readline` has them.
fn lines() -> Completion<Object> {
    let (_, prototype) = js::native_class("Interface", 0, None, construct_nothing)?;
    prototype.define_methods(&[("close", 0, |call| {
        let stream = js::get_v(call.this, &stream_key().into())?;
        js::Method::member(&stream, js::site!("destroy"))?.call(&[], "stream.destroy")?;
        Ok(Value::Undefined)
    })]);
    prototype.define_symbol_method(Symbol::async_iterator(), 0, |call| {
        let stream = js::get_v(call.this, &stream_key().into())?;
        js::async_generator(|own| async move {
            let mut chunks = js::get_async_iterator(&stream, "stream")?;
            let mut rest = Vec::new();
            loop {
                let next = own.await_value(chunks.start_next()?).await?;
                let Some(chunk) = chunks.complete_next(&next)? else {
                    break;
                };
                match &chunk {
                    Value::String(text) => rest.extend_from_slice(text.to_string().as_bytes()),
                    view => {
                        js::with_bytes(view, |bytes| rest.extend_from_slice(bytes));
                    }
                }
                for line in split_lines(&mut rest) {
                    if let Err(abrupt) = own.async_yield_value(line.into()).await {
                        chunks.close_after_async(&own, Err(abrupt)).await?;
                    }
                }
            }
            if !rest.is_empty() {
                let last = rest.strip_suffix(b"\r").unwrap_or(&rest);
                let last = String::from_utf8_lossy(last).into_owned();
                own.async_yield_value(last.into()).await?;
            }
            Ok(Value::Undefined)
        })
    });
    Ok(prototype)
}

/// Takes the lines that are complete. What comes next may be the rest of `\r\n`.
fn split_lines(rest: &mut Vec<u8>) -> Vec<String> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut at = 0;
    while let Some(&byte) = rest.get(at) {
        let length = match (byte, rest.get(at + 1)) {
            (b'\r', None) => break,
            (b'\r', Some(b'\n')) => 2,
            (b'\r' | b'\n', _) => 1,
            _ => 0,
        };
        if length > 0 {
            lines.push(String::from_utf8_lossy(&rest[start..at]).into_owned());
            start = at + length;
        }
        at += length.max(1);
    }
    rest.drain(..start);
    lines
}

#[cfg(test)]
mod tests {
    use super::split_lines;

    #[test]
    fn a_line_waits_for_the_rest_of_its_end() {
        let mut rest = b"a\nb\r\nc\rd\r".to_vec();
        assert_eq!(split_lines(&mut rest), ["a", "b", "c"]);
        assert_eq!(rest, b"d\r");
        rest.extend_from_slice(b"\n\n");
        assert_eq!(split_lines(&mut rest), ["d", ""]);
        assert_eq!(rest, b"");
    }
}
