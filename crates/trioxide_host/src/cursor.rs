//! The escape sequences that move a terminal's cursor, for `node:readline` and `node:tty`.

use trioxide_ecma::{self as js, Call, Completion, ErrorKind, Object, Value};

use crate::errors::{check_function, invalid_value};

pub(crate) const CLEAR_DOWN: &str = "\x1b[0J";

fn shown(number: f64) -> String {
    js::number_to_string(number).to_string()
}

pub(crate) fn to_column(x: f64) -> String {
    format!("\x1b[{}G", shown(x + 1.0))
}

pub(crate) fn to_position(x: f64, y: f64) -> String {
    format!("\x1b[{};{}H", shown(y + 1.0), shown(x + 1.0))
}

pub(crate) fn clearing_line(direction: f64) -> &'static str {
    if direction < 0.0 {
        "\x1b[1K"
    } else if direction > 0.0 {
        "\x1b[0K"
    } else {
        "\x1b[2K"
    }
}

pub(crate) fn moving(dx: f64, dy: f64) -> String {
    let part = |distance: f64, [back, forward]: [char; 2]| {
        if distance < 0.0 {
            format!("\x1b[{}{back}", shown(-distance))
        } else if distance > 0.0 {
            format!("\x1b[{}{forward}", shown(distance))
        } else {
            String::new()
        }
    };
    part(dx, ['D', 'C']) + &part(dy, ['A', 'B'])
}

/// Writes a sequence, or only calls back if there is nothing to write or nowhere to.
pub(crate) fn send(stream: &Value, sequence: &str, callback: &Value) -> Completion {
    if !stream.is_nullish() && !sequence.is_empty() {
        let given = [sequence.into(), callback.clone()];
        return js::Method::member(stream, js::site!("write"))?.call(&given, "stream.write");
    }
    if callback.as_callable().is_some() {
        let callback = callback.clone();
        js::next_tick(move || js::call(&callback, &Value::Undefined, &[Value::Null]));
    }
    Ok(true.into())
}

fn check_callback(callback: &Value) -> Completion<()> {
    if callback.is_undefined() {
        return Ok(());
    }
    check_function(callback, "callback")
}

fn number_of(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => Some(number.get()),
        _ => None,
    }
}

/// `cursorTo(stream, x, y, callback)`.
pub(crate) fn cursor_to(stream: &Value, [x, y, callback]: [&Value; 3]) -> Completion {
    check_callback(callback)?;
    let is_done = y.as_callable().is_some();
    let (row, done) = if is_done {
        (&Value::Undefined, y)
    } else {
        (y, callback)
    };
    let (column, line) = (number_of(x), number_of(row));
    for (name, value, number) in [("x", x, column), ("y", row, line)] {
        if number.is_some_and(f64::is_nan) {
            return Err(invalid_value(name, value, "is invalid"));
        }
    }
    let sequence = match (column, line) {
        (None, None) => String::new(),
        _ if stream.is_nullish() => String::new(),
        (Some(x), Some(y)) => to_position(x, y),
        (Some(x), None) => to_column(x),
        (None, Some(_)) => {
            return Err(js::coded_error(
                ErrorKind::Type,
                "ERR_INVALID_CURSOR_POS",
                "Cannot set cursor row without setting its column",
            ));
        }
    };
    send(stream, &sequence, done)
}

/// `moveCursor(stream, dx, dy, callback)`.
pub(crate) fn move_cursor(stream: &Value, [dx, dy, callback]: [&Value; 3]) -> Completion {
    check_callback(callback)?;
    let sequence = moving(js::to_number(dx)?, js::to_number(dy)?);
    send(stream, &sequence, callback)
}

/// `clearLine(stream, direction, callback)`.
pub(crate) fn clear_line(stream: &Value, [direction, callback]: [&Value; 2]) -> Completion {
    check_callback(callback)?;
    send(stream, clearing_line(js::to_number(direction)?), callback)
}

/// `clearScreenDown(stream, callback)`.
pub(crate) fn clear_screen_down(stream: &Value, callback: &Value) -> Completion {
    check_callback(callback)?;
    send(stream, CLEAR_DOWN, callback)
}

/// Defines these as functions that take a stream.
pub(crate) fn define(exports: &Object) {
    fn after(call: &Call<'_>, act: impl FnOnce(&Value, [&Value; 3]) -> Completion) -> Completion {
        let rest = [1, 2, 3].map(|index| call.borrowed(index));
        act(call.borrowed(0), rest)
    }
    exports.define_functions(&[
        ("cursorTo", 4, |call| after(call, cursor_to)),
        ("moveCursor", 4, |call| after(call, move_cursor)),
        ("clearLine", 3, |call| {
            after(call, |stream, [direction, callback, _]| {
                clear_line(stream, [direction, callback])
            })
        }),
        ("clearScreenDown", 2, |call| {
            clear_screen_down(call.borrowed(0), call.borrowed(1))
        }),
    ]);
}
