//! What `node:readline` and `node:readline/promises` share: lines from a stream, and an editor for
//! them in a terminal. Its methods whose names start with `_` are Node's, which programs override.

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, Symbol, Value,
};

use super::{
    edit::{self, Editor},
    get,
    keys::{ESCAPE_CODE_TIMEOUT, emit_keys},
    put, run,
};
use crate::{
    common::{closure, is_function, made_by, process},
    cursor::{clear_screen_down, cursor_to, move_cursor},
    errors::{check_integer, check_number, check_string, invalid_type, invalid_value},
    events::{self, dispose, on_abort, waiting::check_signal},
    string_decoder,
};

const LEAST_CRLF_DELAY: f64 = 100.0;

/// The time in milliseconds, as `Date.now()`.
pub(super) fn now() -> f64 {
    let since = js::clock::SystemTime::now().duration_since(js::clock::UNIX_EPOCH);
    since.map_or(0.0, |since| (since.as_secs_f64() * 1000.0).floor())
}

pub(super) fn is_dumb() -> Completion<bool> {
    let env = js::get_v_at(&process()?, js::site!("env"))?;
    let terminal = js::get_v_at(&env, js::site!("TERM"))?;
    Ok(js::is_strictly_equal(&terminal, &js::string!("dumb")))
}

/// A text without the escape sequences that style it.
pub(super) fn without_escapes(text: &JsString) -> Vec<u16> {
    let units = text.to_units();
    let mut out = Vec::with_capacity(units.len());
    let mut at = 0;
    while at < units.len() {
        if let Some(length) = escape_length(&units[at..]) {
            at += length;
        } else {
            out.push(units[at]);
            at += 1;
        }
    }
    out
}

/// The length of the escape sequence that a text starts with.
fn escape_length(units: &[u16]) -> Option<usize> {
    let bytes = units.iter().map(|unit| u8::try_from(*unit).unwrap_or(0));
    let mut bytes = bytes.enumerate();
    if bytes.next()?.1 != 0x1b || bytes.next()?.1 != b'[' {
        return None;
    }
    let mut rest = bytes.skip_while(|(_, it)| matches!(it, b'0'..=b'9' | b';' | b'?'));
    let (at, last) = rest.find(|(_, it)| !matches!(it, b' '..=b'/'))?;
    matches!(last, b'@'..=b'~').then_some(at + 1)
}

/// The interface that a listener is of.
fn listener(reader: &Value, code: js::Code) -> Value {
    closure("", [reader], code)
}

fn listen(emitter: &Value, event: &Value, listener: &Value) -> Completion<()> {
    js::Method::member(emitter, js::site!("on"))?
        .call(&[event.clone(), listener.clone()], "stream.on")?;
    Ok(())
}

fn once_closed(reader: &Value, act: Value) -> Completion<()> {
    run!(reader, "once", js::string!("close"), act);
    Ok(())
}

/// Does what the constructor does for a new interface.
pub(super) fn start(reader: &Value, given: [&Value; 4]) -> Completion<()> {
    let [input, output, completer, terminal] = given;
    put!(reader, "_sawReturnAt", 0);
    put!(reader, "isCompletionEnabled", true);
    put!(reader, "_sawKeyPress", false);
    put!(reader, "_previousKey", Value::Null);
    put!(reader, "escapeCodeTimeout", ESCAPE_CODE_TIMEOUT);
    put!(reader, "tabSize", 8);
    events::start(reader, &Value::Undefined)?;
    let made;
    let options = if !input.is_nullish() && js::to_boolean(&get!(input, "input")) {
        input
    } else {
        made = js::object_literal(
            js::literal![
                js::key!("input"),
                js::key!("output"),
                js::key!("completer"),
                js::key!("terminal")
            ],
            [input, output, completer, terminal].map(Clone::clone),
        )
        .into();
        &made
    };
    let signal = take_options(reader, options)?;
    if js::to_boolean(&get!(reader, "terminal")) {
        start_terminal(reader)?;
    } else {
        let decoder = string_decoder::decoder(&js::string!("utf8"))?;
        put!(reader, "_decoder", decoder);
        let on_data = listener(reader, |call| {
            let [reader] = call.values();
            Ok(run!(reader, "_normalWrite", call.argument(0)))
        });
        let on_end = listener(reader, |call| {
            let [reader] = call.values();
            end(reader, &get!(reader, "_line_buffer"))
        });
        take_input(reader, [("data", on_data), ("end", on_end)])?;
    }
    if js::to_boolean(&signal) {
        let on_aborted = listener(reader, |call| {
            let [reader] = call.values();
            Ok(run!(reader, "close"))
        });
        if js::to_boolean(&get!(&signal, "aborted")) {
            js::next_tick(move || js::call(&on_aborted, &Value::Undefined, &[]));
        } else {
            let listening = on_abort(&signal, on_aborted)?;
            let stop = closure("", [&listening], |call| {
                let [listening] = call.values();
                dispose(listening)
            });
            once_closed(reader, stop)?;
        }
    }
    let input = get!(reader, "input");
    run!(&input, "resume");
    Ok(())
}

/// Checks the options and keeps them. Returns the signal.
fn take_options(reader: &Value, options: &Value) -> Completion {
    let delay = get!(options, "crlfDelay");
    let mut history = get!(options, "history");
    let mut history_size = get!(options, "historySize");
    let signal = get!(options, "signal");
    let tab_size = get!(options, "tabSize");
    if !tab_size.is_undefined() {
        check_integer(&tab_size, "tabSize", 1.0, f64::from(u32::MAX))?;
        put!(reader, "tabSize", tab_size);
    }
    let timeout = get!(options, "escapeCodeTimeout");
    if !timeout.is_undefined() {
        if !matches!(&timeout, Value::Number(it) if it.get().is_finite()) {
            let own = get!(reader, "escapeCodeTimeout");
            let name = "input.escapeCodeTimeout";
            return Err(invalid_value(name, &own, "is invalid"));
        }
        put!(reader, "escapeCodeTimeout", timeout);
    }
    if js::to_boolean(&signal) {
        check_signal(&signal, "options.signal")?;
    }
    let completer = get!(options, "completer");
    if !completer.is_undefined() && !is_function(&completer) {
        return Err(invalid_value("completer", &completer, "is invalid"));
    }
    if history.is_undefined() {
        history = js::create_array_from_list([]).into();
    } else if !js::is_array(&history)? {
        return Err(invalid_type("history", "an instance of Array", &history));
    }
    if history_size.is_undefined() {
        history_size = 30.into();
    }
    check_number(&history_size, "historySize", 0.0, f64::INFINITY)?;

    Editor::default().put_into(reader);
    put!(reader, "line", "");
    put!(reader, "_substringSearch", Value::Null);
    let output = get!(options, "output");
    put!(reader, "output", output.clone());
    put!(reader, "input", get!(options, "input"));
    put!(reader, "history", history);
    put!(reader, "historySize", history_size);
    let is_unique = js::to_boolean(&get!(options, "removeHistoryDuplicates"));
    put!(reader, "removeHistoryDuplicates", is_unique);
    let delay = if js::to_boolean(&delay) {
        js::to_number(&delay)?.max(LEAST_CRLF_DELAY)
    } else {
        LEAST_CRLF_DELAY
    };
    put!(reader, "crlfDelay", delay);
    put!(reader, "completer", completer);
    let mut prompt = get!(options, "prompt");
    if prompt.is_nullish() {
        prompt = "> ".into();
    }
    run!(reader, "setPrompt", prompt);
    let mut terminal = get!(options, "terminal");
    if terminal.is_nullish() && !output.is_nullish() {
        terminal = get!(&output, "isTTY");
    }
    put!(reader, "terminal", js::to_boolean(&terminal));
    Ok(signal)
}

/// Tells of the last line, if nothing ended it, and closes.
fn end(reader: &Value, rest: &Value) -> Completion {
    if matches!(rest, Value::String(line) if !line.is_empty()) {
        run!(reader, "emit", js::string!("line"), rest.clone());
    }
    Ok(run!(reader, "close"))
}

fn start_terminal(reader: &Value) -> Completion<()> {
    emit_keys(&get!(reader, "input"), reader)?;
    let on_key = listener(reader, |call| {
        let [reader] = call.values();
        let key = call.borrowed(1);
        run!(reader, "_ttyWrite", call.argument(0), key.clone());
        // Half of a pair alone would show as something else.
        if let Value::Object(_) = key
            && let Value::String(sequence) = get!(key, "sequence")
            && let Some((0xd800..=0xdfff, _)) = sequence.code_point_at(0)
        {
            run!(reader, "_refreshLine");
        }
        Ok(Value::Undefined)
    });
    let on_end = listener(reader, |call| {
        let [reader] = call.values();
        end(reader, &get!(reader, "line"))
    });
    run!(reader, "_setRawMode", true.into());
    put!(reader, "cursor", 0);
    put!(reader, "historyIndex", -1);
    let output = get!(reader, "output");
    if !output.is_nullish() {
        let on_resize = listener(reader, |call| {
            let [reader] = call.values();
            Ok(run!(reader, "_refreshLine"))
        });
        let resize = js::string!("resize");
        listen(&output, &resize, &on_resize)?;
        let stop = closure("", [reader, &on_resize], |call| {
            let [reader, on_resize] = call.values();
            let output = get!(reader, "output");
            if !output.is_nullish() {
                let resize = js::string!("resize");
                run!(&output, "removeListener", resize, on_resize.clone());
            }
            Ok(Value::Undefined)
        });
        once_closed(reader, stop)?;
    }
    take_input(reader, [("keypress", on_key), ("end", on_end)])
}

/// Listens to the input until the interface is closed.
fn take_input(reader: &Value, listeners: [(&'static str, Value); 2]) -> Completion<()> {
    let on_error = listener(reader, |call| {
        let [reader] = call.values();
        Ok(run!(reader, "emit", js::string!("error"), call.argument(0)))
    });
    let input = get!(reader, "input");
    let mut all = Vec::new();
    for (event, listener) in [("error", on_error)].into_iter().chain(listeners) {
        let event = event.into();
        listen(&input, &event, &listener)?;
        all.extend([event, listener]);
    }
    let all = js::create_array_from_list(all).into();
    let stop = closure("", [reader, &all], |call| {
        let [reader, all] = call.values();
        let input = get!(reader, "input");
        let all = js::create_list_from_array_like(all)?;
        for [event, listener] in all.as_chunks().0 {
            run!(&input, "removeListener", event.clone(), listener.clone());
        }
        Ok(Value::Undefined)
    });
    once_closed(reader, stop)
}

fn columns(call: &Call<'_>) -> Completion {
    let output = get!(call.this, "output");
    if !output.is_nullish() {
        let columns = get!(&output, "columns");
        if js::to_boolean(&columns) {
            return Ok(columns);
        }
    }
    Ok(f64::INFINITY.into())
}

fn set_prompt(call: &Call<'_>) -> Completion {
    put!(call.this, "_prompt", call.argument(0));
    Ok(Value::Undefined)
}

fn set_raw_mode(call: &Call<'_>) -> Completion {
    let input = get!(call.this, "input");
    let was_raw = get!(&input, "isRaw");
    if is_function(&get!(&input, "setRawMode")) {
        run!(&input, "setRawMode", call.argument(0));
    }
    Ok(was_raw)
}

fn is_true(value: &Value) -> bool {
    js::to_boolean(value)
}

fn prompt(call: &Call<'_>) -> Completion {
    if is_true(&get!(call.this, "paused")) {
        run!(call.this, "resume");
    }
    if is_true(&get!(call.this, "terminal")) && !is_dumb()? {
        if !is_true(call.borrowed(0)) {
            put!(call.this, "cursor", 0);
        }
        run!(call.this, "_refreshLine");
    } else {
        run!(call.this, "_writeToOutput", get!(call.this, "_prompt"));
    }
    Ok(Value::Undefined)
}

/// `_question(query, callback)`.
fn question(call: &Call<'_>) -> Completion {
    let reader = call.this;
    if is_true(&get!(reader, "closed")) {
        return Err(js::coded_error(
            ErrorKind::Error,
            "ERR_USE_AFTER_CLOSE",
            "readline was closed",
        ));
    }
    if !is_true(&get!(reader, "_questionCallback")) {
        put!(reader, "_oldPrompt", get!(reader, "_prompt"));
        run!(reader, "setPrompt", call.argument(0));
        put!(reader, "_questionCallback", call.argument(1));
    }
    run!(reader, "prompt");
    Ok(Value::Undefined)
}

fn on_line(call: &Call<'_>) -> Completion {
    let callback = get!(call.this, "_questionCallback");
    if is_true(&callback) {
        put!(call.this, "_questionCallback", Value::Null);
        run!(call.this, "setPrompt", get!(call.this, "_oldPrompt"));
        js::call(&callback, &Value::Undefined, &[call.argument(0)])?;
    } else {
        run!(call.this, "emit", js::string!("line"), call.argument(0));
    }
    Ok(Value::Undefined)
}

fn cancel_question(call: &Call<'_>) -> Completion {
    if is_true(&get!(call.this, "_questionCallback")) {
        put!(call.this, "_questionCallback", Value::Null);
        run!(call.this, "setPrompt", get!(call.this, "_oldPrompt"));
        run!(call.this, "clearLine");
    }
    Ok(Value::Undefined)
}

fn write_to_output(call: &Call<'_>) -> Completion {
    check_string(call.borrowed(0), "stringToWrite")?;
    let output = get!(call.this, "output");
    if !output.is_nullish() {
        run!(&output, "write", call.argument(0));
    }
    Ok(Value::Undefined)
}

/// Writes the prompt and the line again.
fn refresh_line(call: &Call<'_>) -> Completion {
    let reader = call.this;
    let prompt = js::to_string(&get!(reader, "_prompt"))?;
    let text: Value = prompt.concat(&edit::line_of(reader)?).into();
    let (end_columns, end_rows) = position(&run!(reader, "_getDisplayPos", text.clone()))?;
    let (columns, rows) = position(&run!(reader, "getCursorPos"))?;
    let output = get!(reader, "output");
    let nothing = &Value::Undefined;
    let above = get!(reader, "prevRows");
    if js::is_greater_than(&above, 0.0)? {
        let up = (-js::to_number(&above)?).into();
        move_cursor(&output, [&0.into(), &up, nothing])?;
    }
    cursor_to(&output, [&0.into(), nothing, nothing])?;
    clear_screen_down(&output, nothing)?;
    run!(reader, "_writeToOutput", text);
    // Makes the terminal start the next line.
    if end_columns == 0.0 {
        run!(reader, "_writeToOutput", " ".into());
    }
    cursor_to(&output, [&columns.into(), nothing, nothing])?;
    if end_rows > rows {
        let up = (rows - end_rows).into();
        move_cursor(&output, [&0.into(), &up, nothing])?;
    }
    put!(reader, "prevRows", rows);
    Ok(Value::Undefined)
}

/// The column and row of what `getCursorPos` returned.
pub(super) fn position(place: &Value) -> Completion<(f64, f64)> {
    let columns = js::to_number(&get!(place, "cols"))?;
    Ok((columns, js::to_number(&get!(place, "rows"))?))
}

fn close(call: &Call<'_>) -> Completion {
    let reader = call.this;
    if !is_true(&get!(reader, "closed")) {
        run!(reader, "pause");
        if is_true(&get!(reader, "terminal")) {
            run!(reader, "_setRawMode", false.into());
        }
        put!(reader, "closed", true);
        run!(reader, "emit", js::string!("close"));
    }
    Ok(Value::Undefined)
}

fn pause(call: &Call<'_>) -> Completion {
    if is_true(&get!(call.this, "paused")) {
        return Ok(Value::Undefined);
    }
    let input = get!(call.this, "input");
    run!(&input, "pause");
    put!(call.this, "paused", true);
    run!(call.this, "emit", js::string!("pause"));
    Ok(call.this.clone())
}

fn resume(call: &Call<'_>) -> Completion {
    if !is_true(&get!(call.this, "paused")) {
        return Ok(Value::Undefined);
    }
    let input = get!(call.this, "input");
    run!(&input, "resume");
    put!(call.this, "paused", false);
    run!(call.this, "emit", js::string!("resume"));
    Ok(call.this.clone())
}

fn write(call: &Call<'_>) -> Completion {
    if is_true(&get!(call.this, "paused")) {
        run!(call.this, "resume");
    }
    if is_true(&get!(call.this, "terminal")) {
        run!(call.this, "_ttyWrite", call.argument(0), call.argument(1));
    } else {
        run!(call.this, "_normalWrite", call.argument(0));
    }
    Ok(Value::Undefined)
}

/// Splits a text where lines end: at `\r\n`, `\n` and `\r`.
pub(super) fn lines_of(text: &JsString) -> Vec<JsString> {
    let units = text.to_units();
    let mut lines = Vec::new();
    let mut start = 0;
    for (at, unit) in units.iter().enumerate() {
        let is_pair = at > 0 && units[at - 1] == 0x0d;
        if *unit == 0x0a && is_pair {
            start = at + 1;
        } else if matches!(unit, 0x0a | 0x0d) {
            lines.push(text.substring(start, at));
            start = at + 1;
        }
    }
    lines.push(text.substring(start, units.len()));
    lines
}

/// Takes data of an input that isn't a terminal.
fn write_normally(call: &Call<'_>) -> Completion {
    let reader = call.this;
    if call.borrowed(0).is_undefined() {
        return Ok(Value::Undefined);
    }
    let decoder = get!(reader, "_decoder");
    let mut text = js::to_string(&run!(&decoder, "write", call.argument(0)))?;
    let returned_at = js::to_number(&get!(reader, "_sawReturnAt"))?;
    let delay = js::to_number(&get!(reader, "crlfDelay"))?;
    if returned_at > 0.0 && now() - returned_at <= delay {
        if text.code_unit_at(0) == Some(0x0a) {
            text = text.substring(1, text.len());
        }
        put!(reader, "_sawReturnAt", 0);
    }
    if text.is_empty() {
        return Ok(Value::Undefined);
    }
    let rest = get!(reader, "_line_buffer");
    let mut lines = lines_of(&text);
    if is_true(&rest) {
        lines[0] = js::to_string(&rest)?.concat(&lines[0]);
    }
    let last = lines.pop().unwrap_or_else(JsString::empty);
    if !lines.is_empty() {
        let is_return = text.code_unit_at(text.len() - 1) == Some(0x0d);
        put!(reader, "_sawReturnAt", if is_return { now() } else { 0.0 });
    }
    put!(reader, "_line_buffer", last);
    for line in lines {
        run!(reader, "_onLine", line.into());
    }
    Ok(Value::Undefined)
}

/// Where the end of a text shows, for its rows and columns.
fn display_position(call: &Call<'_>) -> Completion {
    let columns = js::to_number(&get!(call.this, "columns"))?;
    let tab_size = js::to_number(&get!(call.this, "tabSize"))?;
    let (mut offset, mut rows) = (0.0, 0.0);
    let text = without_escapes(&js::to_string(call.borrowed(0))?);
    for character in char::decode_utf16(text) {
        match character.unwrap_or(char::REPLACEMENT_CHARACTER) {
            '\n' => {
                rows += f64::max((offset / columns).ceil(), 1.0);
                offset = 0.0;
            }
            '\t' => offset += tab_size - offset % tab_size,
            character => {
                let width: f64 = js::to_number(&js::string_width(&character.to_string()).into())?;
                // A wide character doesn't fit in the last column.
                if width > 1.0 && (offset + 1.0) % columns == 0.0 {
                    offset += 1.0;
                }
                offset += width;
            }
        }
    }
    let rest = offset % columns;
    let keys = js::literal![js::key!("cols"), js::key!("rows")];
    let rows = rows + (offset - rest) / columns;
    Ok(js::object_literal(keys, [rest.into(), rows.into()]).into())
}

fn cursor_position(call: &Call<'_>) -> Completion {
    let prompt = js::to_string(&get!(call.this, "_prompt"))?;
    let line = edit::line_of(call.this)?;
    let before = line.substring(0, edit::cursor_of(call.this)?.min(line.len()));
    Ok(run!(
        call.this,
        "_getDisplayPos",
        prompt.concat(&before).into()
    ))
}

/// The lines, of events that have one each.
fn lines(call: &Call<'_>) -> Completion {
    let known = get!(call.this, "_lines");
    if !known.is_nullish() {
        return Ok(known);
    }
    let close = js::create_array_from_list([js::string!("close")]).into();
    let options = js::object_literal(
        js::literal![js::key!("close"), js::key!("highWaterMark")],
        [close, 1024.into()],
    );
    let emitters = events::class()?.into();
    let given = [call.this.clone(), js::string!("line"), options.into()];
    let events = js::Method::member(&emitters, js::site!("on"))?.call(&given, "events.on")?;
    let lines = Object::new();
    let next = closure("next", [&events], |call| {
        let [events] = call.values();
        let event = run!(events, "next");
        let only = js::native_method("", 1, |call| {
            let result = call.borrowed(0);
            let mut line = get!(result, "value");
            if !line.is_nullish() {
                line = js::get_element_at(&line, 0)?;
            }
            let is_done = js::to_boolean(&get!(result, "done"));
            Ok(js::create_iter_result_object(line, is_done))
        });
        Ok(run!(&event, "then", only))
    });
    let stop = closure("return", [&events], |call| {
        let [events] = call.values();
        Ok(run!(events, "return"))
    });
    let fail = closure("throw", [&events], |call| {
        let [events] = call.values();
        Ok(run!(events, "throw", call.argument(0)))
    });
    for (name, method) in [("next", next), ("return", stop), ("throw", fail)] {
        lines.define_value(name, method, Attributes::ALL);
    }
    let own = js::native_method("[Symbol.asyncIterator]", 0, |call| Ok(call.this.clone()));
    lines.define_value(Symbol::async_iterator(), own, Attributes::ALL);
    put!(call.this, "_lines", &lines);
    Ok(lines.into())
}

/// The class that both modules extend.
pub(super) fn class() -> Completion<Object> {
    Ok(crate::exports!({
        let parent = events::class()?;
        let name = "InterfaceConstructor";
        let (class, prototype) = js::native_class(name, 4, Some(&parent), |call| {
            let made = made_by(call, &class()?)?;
            start(&made, [0, 1, 2, 3].map(|index| call.borrowed(index)))?;
            Ok(made)
        })?;
        let hidden = Attributes {
            enumerable: false,
            ..Attributes::ALL
        };
        prototype.define_accessor("columns", columns, None, hidden);
        prototype.define_methods(&[
            ("setPrompt", 1, set_prompt),
            ("getPrompt", 0, |call| Ok(get!(call.this, "_prompt"))),
            ("_setRawMode", 1, set_raw_mode),
            ("prompt", 1, prompt),
            ("_question", 2, question),
            ("_onLine", 1, on_line),
            ("_questionCancel", 0, cancel_question),
            ("_writeToOutput", 1, write_to_output),
            ("_refreshLine", 0, refresh_line),
            ("close", 0, close),
            ("pause", 0, pause),
            ("resume", 0, resume),
            ("write", 2, write),
            ("_normalWrite", 1, write_normally),
            ("_getDisplayPos", 1, display_position),
            ("getCursorPos", 0, cursor_position),
            ("_getCursorPos", 0, |call| {
                Ok(run!(call.this, "getCursorPos"))
            }),
        ]);
        edit::define(&prototype);
        prototype.define_symbol_method(Symbol::async_iterator(), 0, lines);
        prototype.define_symbol_method(Symbol::dispose(), 0, |call| {
            run!(call.this, "close");
            Ok(Value::Undefined)
        });
        class
    }))
}
