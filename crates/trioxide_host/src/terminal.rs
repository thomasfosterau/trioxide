//! `node:tty`: streams of terminals.

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Value};

use crate::{
    common::made_by,
    cursor::{clear_line, clear_screen_down, cursor_to, move_cursor},
    errors::failed_call,
    net, tcp,
    tty::{system, write_data},
    util,
};

/// The error of a call of the system, by its number.
fn failure(number: i32, syscall: &str) -> Completion {
    let code = match number {
        5 => "EIO",
        9 => "EBADF",
        25 => "ENOTTY",
        _ => "EINVAL",
    };
    let failure = js::create_array_from_list([code.into(), (-number).into()]).into();
    failed_call(&failure, syscall, Value::Undefined, Value::Undefined)
}

fn emit(stream: &Value, given: &[Value]) -> Completion<()> {
    js::Method::member(stream, js::site!("emit"))?.call(given, "stream.emit")?;
    Ok(())
}

fn descriptor_of(value: &Value) -> Option<i32> {
    let Value::Number(number) = value else {
        return None;
    };
    let number = number.get();
    #[expect(clippy::cast_possible_truncation, reason = "it's in the range")]
    let own = number as i32;
    (number.fract() == 0.0 && (0.0..=f64::from(i32::MAX)).contains(&number)).then_some(own)
}

/// `isatty(fd)`.
#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn is_terminal(call: &Call<'_>) -> Completion {
    let descriptor = descriptor_of(call.borrowed(0));
    Ok(descriptor.is_some_and(system::is_terminal).into())
}

/// The descriptor of a terminal.
fn check(value: &Value) -> Completion<i32> {
    let Some(descriptor) = descriptor_of(value) else {
        let shown = js::to_string(value)?;
        return Err(js::coded_error(
            ErrorKind::Range,
            "ERR_INVALID_FD",
            &format!("\"fd\" must be a positive integer: {shown}"),
        ));
    };
    if system::is_terminal(descriptor) {
        return Ok(descriptor);
    }
    let message = "TTY initialization failed: uv_tty_init returned EINVAL (invalid argument)";
    let error = js::coded_error(ErrorKind::Error, "ERR_TTY_INIT_FAILED", message).into_value();
    if let Value::Object(error) = &error {
        let info = Object::new();
        for (name, value) in [
            ("errno", Value::from(-22)),
            ("message", "invalid argument".into()),
            ("code", "EINVAL".into()),
            ("syscall", "uv_tty_init".into()),
        ] {
            info.define_value(name, value, Attributes::ALL);
        }
        for (name, value) in [
            ("name", "SystemError".into()),
            ("info", info.into()),
            ("errno", Value::from(-22)),
            ("syscall", "uv_tty_init".into()),
        ] {
            error.define_value(name, value, Attributes::ALL);
        }
    }
    Err(js::Throw::new(error))
}

fn keep_descriptor(stream: &Value, descriptor: i32) {
    if let Value::Object(stream) = stream {
        stream.define_value("_fd", descriptor, Attributes::NONE);
    }
}

/// The descriptor of a stream of a terminal.
fn own_descriptor(stream: &Value) -> Completion<i32> {
    js::to_int32(&js::get_v_at(stream, js::site!("_fd"))?)
}

/// `new ReadStream(fd, options)`.
fn construct_input(call: &Call<'_>) -> Completion {
    let stream = made_by(call, &input_class()?)?;
    let descriptor = check(call.borrowed(0))?;
    let options = Object::new();
    for (name, value) in [
        ("readableHighWaterMark", 0.into()),
        ("handle", tcp::open_descriptor(descriptor)),
        ("pauseOnCreate", true.into()),
    ] {
        options.define_value(name, value, Attributes::ALL);
    }
    js::copy_data_properties(&options, call.borrowed(1), &[])?;
    net::socket::start(&stream, &options.into())?;
    keep_descriptor(&stream, descriptor);
    js::put_value_at(&stream, js::site!("isRaw"), false.into())?;
    js::put_value_at(&stream, js::site!("isTTY"), true.into())?;
    Ok(stream)
}

/// `setRawMode(isRaw)`.
fn set_raw_mode(call: &Call<'_>) -> Completion {
    let is_raw = js::to_boolean(call.borrowed(0));
    match system::set_raw(own_descriptor(call.this)?, is_raw) {
        0 => js::put_value_at(call.this, js::site!("isRaw"), is_raw.into())?,
        failed => {
            let error = failure(failed, "setRawMode")?;
            emit(call.this, &[js::string!("error"), error])?;
        }
    }
    Ok(call.this.clone())
}

pub(crate) fn input_class() -> Completion<Object> {
    Ok(crate::exports!({
        let parent = net::socket()?;
        let (class, prototype) = js::native_class("ReadStream", 2, Some(&parent), construct_input)?;
        prototype.define_functions(&[("setRawMode", 1, set_raw_mode)]);
        class
    }))
}

/// `new WriteStream(fd)`.
fn construct_output(call: &Call<'_>) -> Completion {
    let stream = made_by(call, &output_class()?)?;
    let descriptor = check(call.borrowed(0))?;
    let keys = js::literal![js::key!("readableHighWaterMark"), js::key!("readable")];
    let options = js::object_literal(keys, [0.into(), false.into()]);
    net::socket::start(&stream, &options.into())?;
    keep_descriptor(&stream, descriptor);
    if let Some(size) = system::window_size(descriptor) {
        set_size(&stream, size)?;
    }
    Ok(stream)
}

fn set_size(stream: &Value, (columns, rows): (u32, u32)) -> Completion<()> {
    js::put_value_at(stream, js::site!("columns"), columns.into())?;
    js::put_value_at(stream, js::site!("rows"), rows.into())
}

/// `_write(chunk, encoding, callback)`. Each write is over when it returns, so nothing is lost or
/// comes too late when the program ends.
fn write(call: &Call<'_>) -> Completion {
    let descriptor = own_descriptor(call.this)?;
    let (size, failed) = write_data(descriptor, call.borrowed(0), call.borrowed(1));
    let count = js::site!("_bytesDispatched");
    #[expect(clippy::cast_precision_loss, reason = "no chunk is that long")]
    let written = js::to_number(&js::get_v_at(call.this, count)?)? + size as f64;
    js::put_value_at(call.this, js::site!("_bytesDispatched"), written.into())?;
    let error = if failed == 0 {
        Value::Undefined
    } else {
        failure(failed, "write")?
    };
    js::call(call.borrowed(2), &Value::Undefined, &[error])?;
    Ok(Value::Undefined)
}

/// `_refreshSize()`: tells of a new size of the terminal.
fn refresh_size(call: &Call<'_>) -> Completion {
    let stream = call.this;
    let Some((columns, rows)) = system::window_size(own_descriptor(stream)?) else {
        let error = failure(25, "getWindowSize")?;
        emit(stream, &[js::string!("error"), error])?;
        return Ok(Value::Undefined);
    };
    let is_same =
        js::is_strictly_equal(
            &js::get_v_at(stream, js::site!("columns"))?,
            f64::from(columns),
        ) && js::is_strictly_equal(&js::get_v_at(stream, js::site!("rows"))?, f64::from(rows));
    if !is_same {
        set_size(stream, (columns, rows))?;
        emit(stream, &[js::string!("resize")])?;
    }
    Ok(Value::Undefined)
}

fn window_size(call: &Call<'_>) -> Completion {
    let size = [
        js::get_v_at(call.this, js::site!("columns"))?,
        js::get_v_at(call.this, js::site!("rows"))?,
    ];
    Ok(js::create_array_from_list(size).into())
}

pub(crate) fn output_class() -> Completion<Object> {
    Ok(crate::exports!({
        let parent = net::socket()?;
        let (class, prototype) =
            js::native_class("WriteStream", 1, Some(&parent), construct_output)?;
        prototype.define_functions(&[
            ("_write", 3, write),
            ("_final", 1, |call| {
                js::call(call.borrowed(0), &Value::Undefined, &[])
            }),
            ("_read", 0, |_| Ok(Value::Undefined)),
            ("_refreshSize", 0, refresh_size),
            ("cursorTo", 3, |call| {
                cursor_to(call.this, [0, 1, 2].map(|index| call.borrowed(index)))
            }),
            ("moveCursor", 3, |call| {
                move_cursor(call.this, [0, 1, 2].map(|index| call.borrowed(index)))
            }),
            ("clearLine", 2, |call| {
                clear_line(call.this, [call.borrowed(0), call.borrowed(1)])
            }),
            ("clearScreenDown", 1, |call| {
                clear_screen_down(call.this, call.borrowed(0))
            }),
            ("getWindowSize", 0, window_size),
        ]);
        prototype.define_value("_writev", Value::Undefined, Attributes::ALL);
        prototype.define_value("isTTY", true, Attributes::ALL);
        util::define_depths(&prototype);
        class
    }))
}

/// `node:tty`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        exports.define_functions(&[("isatty", 1, is_terminal)]);
        exports.define_value("ReadStream", input_class()?, Attributes::ALL);
        exports.define_value("WriteStream", output_class()?, Attributes::ALL);
        exports
    });
    Ok(exports.into())
}
