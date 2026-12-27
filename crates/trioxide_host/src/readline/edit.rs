//! What keys do to the line of an interface in a terminal.

use std::cell::{Cell, RefCell};

use trioxide_ecma::{self as js, Call, Completion, Face, Header, JsString, Object, Value};

use super::{
    get,
    interface::{lines_of, now, position, without_escapes},
    keys::{length_at, length_before},
    put, run,
};
use crate::{
    common::{closure, is_function, process},
    cursor::{clear_screen_down, cursor_to, move_cursor},
    errors::abort_error_saying,
    hidden::state,
};

const MOST_KILLED: usize = 32;
const MOST_UNDONE: usize = 2048;

/// A line and where the cursor was in it.
type Version = (JsString, usize);

/// What the keys changed.
#[derive(Default)]
pub(crate) struct Editor {
    header: Header,
    face: Face,
    undone: RefCell<Vec<Version>>,
    redone: RefCell<Vec<Version>>,
    /// What was taken out of lines, for `Ctrl+Y`.
    killed: RefCell<Vec<JsString>>,
    /// Which of those is next.
    next_killed: Cell<usize>,
    is_yanking: Cell<bool>,
}

state!(Editor, EDITOR, EDITORS, [], |_this, _links| {});

/// What the keys changed in the line of an interface.
macro_rules! editor {
    ($reader:expr) => {
        js::instance_behind::<$crate::readline::edit::Editor>(&js::get_v_at(
            $reader,
            js::site!(symbol $crate::readline::edit::EDITOR.with(Clone::clone)),
        )?)
        .ok_or_else(|| js::type_error("The value is not a readline.Interface"))?
    };
}

pub(super) fn line_of(reader: &Value) -> Completion<JsString> {
    js::to_string(&get!(reader, "line"))
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it's in the line"
)]
pub(super) fn cursor_of(reader: &Value) -> Completion<usize> {
    Ok(js::to_number(&get!(reader, "cursor"))? as usize)
}

fn set_line(reader: &Value, line: JsString, cursor: usize) -> Completion<()> {
    put!(reader, "line", line);
    put!(reader, "cursor", cursor);
    Ok(())
}

/// The line before and after the cursor.
fn halves(reader: &Value) -> Completion<[JsString; 2]> {
    let (line, cursor) = (line_of(reader)?, cursor_of(reader)?);
    let cursor = cursor.min(line.len());
    Ok([
        line.substring(0, cursor),
        line.substring(cursor, line.len()),
    ])
}

/// Remembers the line for `_undo`.
fn keep(reader: &Value) -> Completion<()> {
    let version = (line_of(reader)?, cursor_of(reader)?);
    let editor = editor!(reader);
    let mut undone = editor.undone.borrow_mut();
    undone.push(version);
    if undone.len() > MOST_UNDONE {
        undone.remove(0);
    }
    Ok(())
}

/// Goes back or forth between what was undone and what can be.
fn travel(reader: &Value, is_back: bool) -> Completion<()> {
    let editor = editor!(reader);
    let (from, to) = if is_back {
        (&editor.undone, &editor.redone)
    } else {
        (&editor.redone, &editor.undone)
    };
    let version = from.borrow_mut().pop();
    if let Some((line, cursor)) = version {
        to.borrow_mut().push((line_of(reader)?, cursor_of(reader)?));
        set_line(reader, line, cursor)?;
        run!(reader, "_refreshLine");
    }
    Ok(())
}

/// Takes out what is around the cursor.
fn remove(reader: &Value, before: usize, after: usize) -> Completion<()> {
    keep(reader)?;
    let [head, rest] = halves(reader)?;
    let start = head.len().saturating_sub(before);
    let rest = rest.substring(after.min(rest.len()), rest.len());
    set_line(reader, head.substring(0, start).concat(&rest), start)?;
    run!(reader, "_refreshLine");
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Space,
    Word,
    Other,
}

fn kind_of(unit: u16) -> Kind {
    let character = char::from_u32(unit.into()).unwrap_or(char::REPLACEMENT_CHARACTER);
    if character == '\u{feff}' || (character.is_whitespace() && character != '\u{85}') {
        Kind::Space
    } else if character == '_' || character.is_ascii_alphanumeric() {
        Kind::Word
    } else {
        Kind::Other
    }
}

/// How many of them come first.
fn count(kinds: &[Kind], is_wanted: impl Fn(Kind) -> bool) -> usize {
    let first_other = kinds.iter().position(|kind| !is_wanted(*kind));
    first_other.unwrap_or(kinds.len())
}

fn kinds_of(text: &JsString) -> Vec<Kind> {
    text.to_units().into_iter().map(kind_of).collect()
}

/// How far back the word before the end of a text starts.
fn word_before(text: &JsString) -> usize {
    let mut kinds = kinds_of(text);
    kinds.reverse();
    let spaces = count(&kinds, |kind| kind == Kind::Space);
    let word = kinds.get(spaces).copied();
    spaces + count(&kinds[spaces..], |kind| Some(kind) == word)
}

/// How long the word is that a text starts with, and the space after it.
fn word_after(text: &JsString, joins_spaces: bool) -> usize {
    let kinds = kinds_of(text);
    let first = kinds.first().copied();
    let word = count(&kinds, |kind| {
        Some(kind) == first || (joins_spaces && first == Some(Kind::Other) && kind == Kind::Space)
    });
    word + count(&kinds[word..], |kind| kind == Kind::Space)
}

fn move_by(reader: &Value, distance: f64) -> Completion<()> {
    run!(reader, "_moveCursor", distance.into());
    Ok(())
}

#[expect(clippy::cast_precision_loss, reason = "no line is that long")]
fn go_left(reader: &Value, distance: usize) -> Completion<()> {
    move_by(reader, -(distance as f64))
}

#[expect(clippy::cast_precision_loss, reason = "no line is that long")]
fn go_right(reader: &Value, distance: usize) -> Completion<()> {
    move_by(reader, distance as f64)
}

/// `_moveCursor(distance)`.
#[expect(clippy::cast_precision_loss, reason = "no line is that long")]
fn move_within(call: &Call<'_>) -> Completion {
    let distance = js::to_number(call.borrowed(0))?;
    if distance == 0.0 {
        return Ok(Value::Undefined);
    }
    let (columns, rows) = position(&run!(call.this, "getCursorPos"))?;
    let cursor = js::to_number(&get!(call.this, "cursor"))? + distance;
    let most = line_of(call.this)?.len() as f64;
    put!(call.this, "cursor", cursor.max(0.0).min(most));
    let (new_columns, new_rows) = position(&run!(call.this, "getCursorPos"))?;
    if (rows - new_rows).abs() < 1.0 {
        let output = get!(call.this, "output");
        let across = (new_columns - columns).into();
        move_cursor(&output, [&across, &0.into(), &Value::Undefined])?;
    } else {
        run!(call.this, "_refreshLine");
    }
    Ok(Value::Undefined)
}

/// `_insertString(text)`.
fn insert(call: &Call<'_>) -> Completion {
    let reader = call.this;
    keep(reader)?;
    let text = js::to_string(call.borrowed(0))?;
    let [head, rest] = halves(reader)?;
    let (_, rows) = position(&run!(reader, "getCursorPos"))?;
    let head = head.concat(&text);
    set_line(reader, head.concat(&rest), head.len())?;
    let is_pasted = !js::to_boolean(&get!(reader, "isCompletionEnabled"));
    let is_shown =
        is_pasted || (rest.is_empty() && rows >= position(&run!(reader, "getCursorPos"))?.1);
    if is_shown {
        run!(reader, "_writeToOutput", text.into());
    } else {
        run!(reader, "_refreshLine");
    }
    Ok(Value::Undefined)
}

/// `_tabComplete(wasTab)` of `node:readline/promises`: the completer may return a promise.
#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn complete(call: &Call<'_>) -> Completion {
    let done = js::Deferred::new();
    let promise = done.promise();
    if let Err(error) = start_completing(call, &done) {
        done.reject(error.into_value());
    }
    Ok(promise)
}

fn start_completing(call: &Call<'_>, done: &js::Deferred) -> Completion<()> {
    let reader = call.this;
    run!(reader, "pause");
    let [head, _] = halves(reader)?;
    let completed = js::Method::member(reader, js::site!("completer"))
        .and_then(|completer| completer.call(&[head.into()], "this.completer"))
        .and_then(|completed| {
            let promises = js::host_global_at(js::site!("Promise"))?;
            Ok(run!(&promises, "resolve", completed))
        });
    let promise = match completed {
        Ok(promise) => promise,
        Err(error) => {
            fail_completing(reader, &error.into_value())?;
            done.resolve(Value::Undefined);
            return Ok(());
        }
    };
    let succeed = closure("", [reader, call.borrowed(0)], |call| {
        let [reader, was_tab] = call.values();
        run!(reader, "resume");
        run!(reader, "_tabCompleter", was_tab.clone(), call.argument(0));
        Ok(Value::Undefined)
    });
    let fail = closure("", [reader], |call| {
        let [reader] = call.values();
        fail_completing(reader, call.borrowed(0))?;
        Ok(Value::Undefined)
    });
    let last = run!(&promise, "then", succeed, fail);
    done.resolve(last);
    Ok(())
}

fn fail_completing(reader: &Value, error: &Value) -> Completion<()> {
    let text = format!("Tab completion error: {}", js::inspect(error));
    run!(reader, "_writeToOutput", text.into());
    run!(reader, "resume");
    Ok(())
}

/// The start that all of the texts have.
fn common_prefix(texts: &[JsString]) -> JsString {
    let (Some(first), Some(last)) = (
        texts.iter().min_by_key(|text| text.to_units()),
        texts.iter().max_by_key(|text| text.to_units()),
    ) else {
        return JsString::empty();
    };
    let (first_units, last_units) = (first.to_units(), last.to_units());
    let pairs = first_units.iter().zip(&last_units);
    first.substring(0, pairs.take_while(|(own, other)| own == other).count())
}

/// `_tabCompleter(wasTab, [completions, completed])`.
fn use_completions(call: &Call<'_>) -> Completion {
    let (reader, given) = (call.this, call.borrowed(1));
    let completions = js::get_element_at(given, 0)?;
    if !js::to_boolean(&completions) {
        return Ok(Value::Undefined);
    }
    let completions = js::create_list_from_array_like(&completions)?;
    let completions: Vec<_> = completions
        .iter()
        .map(js::to_string)
        .collect::<Completion<_>>()?;
    if completions.is_empty() {
        return Ok(Value::Undefined);
    }
    let completed = js::to_string(&js::get_element_at(given, 1)?)?;
    let texts: Vec<_> = completions
        .iter()
        .filter(|text| !text.is_empty())
        .cloned()
        .collect();
    let prefix = common_prefix(&texts);
    if prefix.len() > completed.len() && prefix.has_at(&completed, 0) {
        let rest = prefix.substring(completed.len(), prefix.len());
        run!(reader, "_insertString", rest.into());
        return Ok(Value::Undefined);
    }
    if !completed.has_at(&prefix, 0) {
        let [head, rest] = halves(reader)?;
        let start = head.len().saturating_sub(completed.len());
        let head = head.substring(0, start).concat(&prefix);
        set_line(reader, head.concat(&rest), head.len())?;
        run!(reader, "_refreshLine");
        return Ok(Value::Undefined);
    }
    // The second tab shows them all.
    if js::to_boolean(call.borrowed(0)) {
        keep(reader)?;
        let columns = js::to_number(&get!(reader, "columns"))?;
        run!(
            reader,
            "_writeToOutput",
            shown(&completions, columns).into()
        );
        run!(reader, "_refreshLine");
    }
    Ok(Value::Undefined)
}

/// Completions in as many columns as fit.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "terminals aren't that wide"
)]
fn shown(completions: &[JsString], columns: f64) -> JsString {
    let width_of = |text: &JsString| {
        js::string_width(&String::from_utf16_lossy(&without_escapes(text))) as usize
    };
    let widths: Vec<_> = completions.iter().map(width_of).collect();
    let width = widths.iter().max().copied().unwrap_or(0) + 2;
    let across = if columns.is_finite() {
        ((columns / width as f64) as usize).max(1)
    } else {
        1
    };
    let mut shown = js::StringBuilder::default();
    shown.push_str("\r\n");
    let (mut column, mut gap) = (0, 0);
    for (text, own) in completions.iter().zip(widths) {
        if text.is_empty() || column == across {
            shown.push_str("\r\n");
            (column, gap) = (0, 0);
        } else {
            shown.push_str(&" ".repeat(gap));
        }
        if text.is_empty() {
            shown.push_str("\r\n");
        } else {
            shown.push(text);
            gap = width - own;
            column += 1;
        }
    }
    if column != 0 {
        shown.push_str("\r\n\r\n");
    }
    shown.finish()
}

fn kill(reader: &Value, removed: &JsString) -> Completion<()> {
    let editor = editor!(reader);
    let mut killed = editor.killed.borrow_mut();
    if !removed.is_empty() && killed.first() != Some(removed) {
        killed.insert(0, removed.clone());
        killed.truncate(MOST_KILLED);
        editor.next_killed.set(0);
    }
    Ok(())
}

fn yank(call: &Call<'_>) -> Completion {
    let editor = editor!(call.this);
    let last = editor
        .killed
        .borrow()
        .get(editor.next_killed.get())
        .cloned();
    if let Some(last) = last {
        editor.is_yanking.set(true);
        run!(call.this, "_insertString", last.into());
    }
    Ok(Value::Undefined)
}

/// Puts what was taken out before in the place of what `_yank` inserted.
fn yank_other(call: &Call<'_>) -> Completion {
    let editor = editor!(call.this);
    let killed = editor.killed.borrow().clone();
    if !editor.is_yanking.get() || killed.len() < 2 {
        return Ok(Value::Undefined);
    }
    let last = &killed[editor.next_killed.get()];
    editor
        .next_killed
        .update(|index| (index + 1) % killed.len());
    let [head, rest] = halves(call.this)?;
    let start = head.len().saturating_sub(last.len());
    let head = head
        .substring(0, start)
        .concat(&killed[editor.next_killed.get()]);
    set_line(call.this, head.concat(&rest), head.len())?;
    run!(call.this, "_refreshLine");
    Ok(Value::Undefined)
}

fn clear_line(call: &Call<'_>) -> Completion {
    move_by(call.this, f64::INFINITY)?;
    run!(call.this, "_writeToOutput", "\r\n".into());
    set_line(call.this, JsString::empty(), 0)?;
    put!(call.this, "prevRows", 0);
    Ok(Value::Undefined)
}

/// `_line()`: the line is over.
fn finish_line(call: &Call<'_>) -> Completion {
    let line = run!(call.this, "_addHistory");
    let editor = editor!(call.this);
    editor.undone.take();
    editor.redone.take();
    run!(call.this, "clearLine");
    run!(call.this, "_onLine", line);
    Ok(Value::Undefined)
}

fn add_history(call: &Call<'_>) -> Completion {
    let reader = call.this;
    let line = get!(reader, "line");
    let text = js::to_string(&line)?;
    let is_blank = count(&kinds_of(&text), |kind| kind == Kind::Space) == text.len();
    let most = js::to_number(&get!(reader, "historySize"))?;
    if is_blank || most == 0.0 {
        return Ok(line);
    }
    let history = get!(reader, "history");
    if !js::is_strictly_equal(&js::get_element_at(&history, 0)?, &line) {
        if js::to_boolean(&get!(reader, "removeHistoryDuplicates")) {
            let same = run!(&history, "indexOf", line.clone());
            if !js::is_strictly_equal(&same, -1.0) {
                run!(&history, "splice", same, 1.into());
            }
        }
        run!(&history, "unshift", line);
        if js::to_number(&get!(&history, "length"))? > most {
            run!(&history, "pop");
        }
    }
    put!(reader, "historyIndex", -1);
    // A listener may take the line out, a password say.
    let first = js::get_element_at(&history, 0)?;
    run!(reader, "emit", js::string!("history"), history);
    Ok(first)
}

/// Shows the nearest line of the history that starts with what is searched for, in a direction.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "no history is that long"
)]
fn search(reader: &Value, step: i32) -> Completion<()> {
    let wanted = get!(reader, "_substringSearch");
    let wanted = if wanted.is_nullish() {
        JsString::empty()
    } else {
        js::to_string(&wanted)?
    };
    let line = line_of(reader)?;
    let history = js::create_list_from_array_like(&get!(reader, "history"))?;
    let mut index = js::to_int32(&get!(reader, "historyIndex"))? + step;
    let mut found = None;
    while let Some(own) = usize::try_from(index).ok().and_then(|at| history.get(at)) {
        let own = js::to_string(own)?;
        if own.has_at(&wanted, 0) && own != line {
            found = Some(own);
            break;
        }
        index += step;
    }
    keep(reader)?;
    index = index.min(history.len() as i32);
    let line = found.unwrap_or(wanted);
    put!(reader, "historyIndex", index);
    let cursor = line.len();
    set_line(reader, line, cursor)?;
    run!(reader, "_refreshLine");
    Ok(())
}

fn abandon(reader: &Value, reason: &str) -> Completion<()> {
    run!(reader, "close");
    if !get!(reader, "_questionReject").is_nullish() {
        run!(reader, "_questionReject", abort_error_saying(reason)?);
    }
    Ok(())
}

fn has_listeners(reader: &Value, event: &Value) -> Completion<bool> {
    let count = run!(reader, "listenerCount", event.clone());
    js::is_greater_than(&count, 0.0)
}

/// Stops the program until the shell has it go on.
fn suspend(reader: &Value) -> Completion<()> {
    if cfg!(windows) {
        return Ok(());
    }
    let stop = js::string!("SIGTSTP");
    if has_listeners(reader, &stop)? {
        run!(reader, "emit", stop);
        return Ok(());
    }
    let process = process()?;
    let go_on = closure("", [reader], |call| {
        let [reader] = call.values();
        if !js::to_boolean(&get!(reader, "paused")) {
            run!(reader, "pause");
            run!(reader, "emit", js::string!("SIGCONT"));
        }
        run!(reader, "_setRawMode", true.into());
        run!(reader, "_refreshLine");
        Ok(Value::Undefined)
    });
    run!(&process, "once", js::string!("SIGCONT"), go_on);
    run!(reader, "_setRawMode", false.into());
    run!(&process, "kill", get!(&process, "pid"), stop);
    Ok(())
}

/// Goes over the character before the cursor.
fn step_left(reader: &Value) -> Completion<()> {
    go_left(reader, length_before(&line_of(reader)?, cursor_of(reader)?))
}

fn step_right(reader: &Value) -> Completion<()> {
    go_right(reader, length_at(&line_of(reader)?, cursor_of(reader)?))
}

fn press_with_control(reader: &Value, name: &str) -> Completion<()> {
    match name {
        "c" => {
            let interrupt = js::string!("SIGINT");
            if has_listeners(reader, &interrupt)? {
                run!(reader, "emit", interrupt);
            } else {
                abandon(reader, "Aborted with Ctrl+C")?;
            }
        }
        "h" => drop(run!(reader, "_deleteLeft")),
        "d" => {
            let (length, cursor) = (line_of(reader)?.len(), cursor_of(reader)?);
            if cursor == 0 && length == 0 {
                abandon(reader, "Aborted with Ctrl+D")?;
            } else if cursor < length {
                run!(reader, "_deleteRight");
            }
        }
        "u" => drop(run!(reader, "_deleteLineLeft")),
        "k" => drop(run!(reader, "_deleteLineRight")),
        "a" => move_by(reader, f64::NEG_INFINITY)?,
        "e" => move_by(reader, f64::INFINITY)?,
        "b" => step_left(reader)?,
        "f" => step_right(reader)?,
        "l" => {
            let output = get!(reader, "output");
            cursor_to(&output, [&0.into(), &0.into(), &Value::Undefined])?;
            clear_screen_down(&output, &Value::Undefined)?;
            run!(reader, "_refreshLine");
        }
        "n" => drop(run!(reader, "_historyNext")),
        "p" => drop(run!(reader, "_historyPrev")),
        "y" => drop(run!(reader, "_yank")),
        "z" => suspend(reader)?,
        "w" | "backspace" => drop(run!(reader, "_deleteWordLeft")),
        "delete" => drop(run!(reader, "_deleteWordRight")),
        "left" => drop(run!(reader, "_wordLeft")),
        "right" => drop(run!(reader, "_wordRight")),
        _ => {}
    }
    Ok(())
}

fn press_with_meta(reader: &Value, name: &str) -> Completion<()> {
    match name {
        "b" => drop(run!(reader, "_wordLeft")),
        "f" => drop(run!(reader, "_wordRight")),
        "d" | "delete" => drop(run!(reader, "_deleteWordRight")),
        "backspace" => drop(run!(reader, "_deleteWordLeft")),
        "y" => drop(run!(reader, "_yankPop")),
        _ => {}
    }
    Ok(())
}

/// Does what a key does that is pressed alone. Returns whether it does something.
fn press_alone(reader: &Value, name: &str) -> Completion<bool> {
    match name {
        "return" => {
            put!(reader, "_sawReturnAt", now());
            run!(reader, "_line");
        }
        "enter" => press_enter(reader)?,
        "backspace" => drop(run!(reader, "_deleteLeft")),
        "delete" => drop(run!(reader, "_deleteRight")),
        "left" => step_left(reader)?,
        "right" => step_right(reader)?,
        "home" => move_by(reader, f64::NEG_INFINITY)?,
        "end" => move_by(reader, f64::INFINITY)?,
        "up" => drop(run!(reader, "_historyPrev")),
        "down" => drop(run!(reader, "_historyNext")),
        _ => return Ok(false),
    }
    Ok(true)
}

/// Ends the line, unless this only follows a return that did.
pub(super) fn press_enter(reader: &Value) -> Completion<()> {
    let returned_at = js::to_number(&get!(reader, "_sawReturnAt"))?;
    let delay = js::to_number(&get!(reader, "crlfDelay"))?;
    if returned_at == 0.0 || now() - returned_at > delay {
        run!(reader, "_line");
    }
    put!(reader, "_sawReturnAt", 0);
    Ok(())
}

/// The name of a key and whether Ctrl, Meta and Shift were pressed.
pub(super) fn parts_of(key: &Value) -> Completion<(String, [bool; 3])> {
    if key.is_nullish() {
        return Ok((String::new(), [false; 3]));
    }
    let name = match get!(key, "name") {
        Value::String(name) => name.to_string(),
        _ => String::new(),
    };
    let modifiers = [get!(key, "ctrl"), get!(key, "meta"), get!(key, "shift")];
    Ok((name, modifiers.map(|own| js::to_boolean(&own))))
}

/// `_ttyWrite(text, key)`: a key was pressed.
fn press(call: &Call<'_>) -> Completion {
    let (reader, text) = (call.this, call.borrowed(0));
    let made;
    let key = if js::to_boolean(call.borrowed(1)) {
        call.borrowed(1)
    } else {
        made = Object::new().into();
        &made
    };
    let previous = get!(reader, "_previousKey");
    put!(reader, "_previousKey", key.clone());
    let (name, [has_ctrl, has_meta, has_shift]) = parts_of(key)?;
    if !has_meta || name != "y" {
        editor!(reader).is_yanking.set(false);
    }
    let is_plain = !has_ctrl && !has_meta;
    let searched = get!(reader, "_substringSearch");
    if matches!(&*name, "up" | "down") && is_plain && !has_shift {
        if searched.is_nullish() {
            let [head, _] = halves(reader)?;
            put!(reader, "_substringSearch", head);
        }
    } else if !searched.is_null() {
        put!(reader, "_substringSearch", Value::Null);
        let history = get!(reader, "history");
        let index = get!(reader, "historyIndex");
        if js::is_strictly_equal(&get!(&history, "length"), &index) {
            put!(reader, "historyIndex", -1);
        }
    }
    if let Value::String(sequence) = get!(key, "sequence") {
        match sequence.code_unit_at(0) {
            Some(0x1f) => return Ok(run!(reader, "_undo")),
            Some(0x1e) => return Ok(run!(reader, "_redo")),
            _ => {}
        }
    }
    if name == "escape" {
    } else if has_ctrl && has_shift {
        match &*name {
            "backspace" => drop(run!(reader, "_deleteLineLeft")),
            "delete" => drop(run!(reader, "_deleteLineRight")),
            _ => {}
        }
    } else if has_ctrl {
        press_with_control(reader, &name)?;
    } else if has_meta {
        press_with_meta(reader, &name)?;
    } else {
        if name != "enter" {
            put!(reader, "_sawReturnAt", 0);
        }
        if !press_alone(reader, &name)? {
            write_text(reader, text, name == "tab", &previous)?;
        }
    }
    Ok(Value::Undefined)
}

fn write_text(reader: &Value, text: &Value, is_tab: bool, previous: &Value) -> Completion<()> {
    if is_tab
        && is_function(&get!(reader, "completer"))
        && js::to_boolean(&get!(reader, "isCompletionEnabled"))
    {
        let was_tab = parts_of(previous)?.0 == "tab";
        run!(reader, "_tabComplete", was_tab.into());
    } else if let Value::String(text) = text
        && !text.is_empty()
    {
        let mut lines = lines_of(text);
        let last = lines.pop().unwrap_or_else(JsString::empty);
        for line in lines {
            run!(reader, "_insertString", line.into());
            run!(reader, "_line");
        }
        run!(reader, "_insertString", last.into());
    }
    Ok(())
}

fn delete_left(call: &Call<'_>) -> Completion {
    let (line, cursor) = (line_of(call.this)?, cursor_of(call.this)?);
    if cursor > 0 {
        remove(call.this, length_before(&line, cursor), 0)?;
    }
    Ok(Value::Undefined)
}

fn delete_right(call: &Call<'_>) -> Completion {
    let (line, cursor) = (line_of(call.this)?, cursor_of(call.this)?);
    if cursor < line.len() {
        remove(call.this, 0, length_at(&line, cursor))?;
    }
    Ok(Value::Undefined)
}

/// A method that does something with the halves of the line, unless the one it is about is empty.
fn with_half(
    call: &Call<'_>,
    is_left: bool,
    act: impl FnOnce(&Value, &JsString) -> Completion<()>,
) -> Completion {
    let [head, rest] = halves(call.this)?;
    let half = if is_left { head } else { rest };
    if !half.is_empty() {
        act(call.this, &half)?;
    }
    Ok(Value::Undefined)
}

/// Defines the methods for keys.
pub(super) fn define(prototype: &Object) {
    prototype.define_methods(&[
        ("_addHistory", 0, add_history),
        ("_insertString", 1, insert),
        ("_tabComplete", 1, complete),
        ("_tabCompleter", 2, use_completions),
        ("_wordLeft", 0, |call| {
            with_half(call, true, |reader, half| {
                go_left(reader, word_before(half))
            })
        }),
        ("_wordRight", 0, |call| {
            with_half(call, false, |reader, half| {
                go_right(reader, word_after(half, false))
            })
        }),
        ("_deleteLeft", 0, delete_left),
        ("_deleteRight", 0, delete_right),
        ("_deleteWordLeft", 0, |call| {
            with_half(call, true, |reader, half| {
                remove(reader, word_before(half), 0)
            })
        }),
        ("_deleteWordRight", 0, |call| {
            with_half(call, false, |reader, half| {
                remove(reader, 0, word_after(half, true))
            })
        }),
        ("_deleteLineLeft", 0, |call| {
            let [removed, _] = halves(call.this)?;
            kill(call.this, &removed)?;
            remove(call.this, removed.len(), 0)?;
            Ok(Value::Undefined)
        }),
        ("_deleteLineRight", 0, |call| {
            let [_, removed] = halves(call.this)?;
            kill(call.this, &removed)?;
            remove(call.this, 0, removed.len())?;
            Ok(Value::Undefined)
        }),
        ("_yank", 0, yank),
        ("_yankPop", 0, yank_other),
        ("clearLine", 0, clear_line),
        ("_line", 0, finish_line),
        ("_undo", 0, |call| {
            travel(call.this, true)?;
            Ok(Value::Undefined)
        }),
        ("_redo", 0, |call| {
            travel(call.this, false)?;
            Ok(Value::Undefined)
        }),
        ("_historyNext", 0, |call| {
            if js::to_number(&get!(call.this, "historyIndex"))? >= 0.0 {
                search(call.this, -1)?;
            }
            Ok(Value::Undefined)
        }),
        ("_historyPrev", 0, |call| {
            let history = get!(call.this, "history");
            let length = js::to_number(&get!(&history, "length"))?;
            let index = js::to_number(&get!(call.this, "historyIndex"))?;
            if length > 0.0 && index < length {
                search(call.this, 1)?;
            }
            Ok(Value::Undefined)
        }),
        ("_moveCursor", 1, move_within),
        ("_ttyWrite", 2, press),
    ]);
}
