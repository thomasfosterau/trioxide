//! What keys were pressed, by the characters that a terminal sends.

use std::cell::RefCell;

use trioxide_ecma::{
    self as js, Call, Completion, Face, Header, Instance, Object, Value, ValueLink,
};

use crate::{functions::function_of, hidden::state, string_decoder};

pub(super) const ESCAPE_CODE_TIMEOUT: u32 = 500;

const ESCAPE: u32 = 0x1b;
/// What comes instead of a character once nothing followed an escape in time.
const NOTHING: u32 = u32::MAX;

/// What waits for the rest of a stream's characters.
#[derive(Default)]
pub(crate) struct Keys {
    header: Header,
    face: Face,
    stream: ValueLink,
    /// The interface that reads the stream, or an object with some of its properties.
    reader: ValueLink,
    decoder: ValueLink,
    timer: ValueLink,
    on_data: ValueLink,
    on_new_listener: ValueLink,
    /// The characters of a key so far.
    characters: RefCell<Vec<u32>>,
}

state!(
    Keys,
    KEYS,
    KEYS_CLASS,
    [stream, reader, decoder, timer, on_data, on_new_listener],
    |_this, _links| {}
);

macro_rules! keys_of {
    ($call:expr) => {{
        let [keys] = $call.instances();
        let keys: &Instance<Keys> = keys.instance();
        keys
    }};
}

/// A key that was pressed.
#[derive(Debug, Default, PartialEq, Eq)]
struct Key {
    sequence: Vec<u16>,
    name: Option<String>,
    code: Option<String>,
    is_escaped: bool,
    has_ctrl: bool,
    has_meta: bool,
    has_shift: bool,
}

/// The characters of a key, one by one.
struct Characters<'t> {
    rest: std::slice::Iter<'t, u32>,
    sequence: Vec<u16>,
}

impl Characters<'_> {
    /// Returns nothing if the character isn't there yet.
    fn next(&mut self) -> Option<u32> {
        let character = *self.rest.next()?;
        if character != NOTHING {
            push(&mut self.sequence, character);
        }
        Some(character)
    }
}

fn push(units: &mut Vec<u16>, character: u32) {
    if let Some(character) = char::from_u32(character) {
        units.extend_from_slice(character.encode_utf16(&mut [0; 2]));
    } else if let Ok(half) = u16::try_from(character) {
        units.push(half);
    }
}

fn digit_of(character: u32) -> Option<i32> {
    let digit = char::from_u32(character)?.to_digit(10)?;
    i32::try_from(digit).ok()
}

/// The arrows and what else sends a letter.
fn lettered(letter: &str) -> Option<&'static str> {
    Some(match letter {
        "A" => "up",
        "B" => "down",
        "C" => "right",
        "D" => "left",
        "E" => "clear",
        "F" => "end",
        "H" => "home",
        "P" => "f1",
        "Q" => "f2",
        "R" => "f3",
        "S" => "f4",
        _ => return None,
    })
}

fn numbered(number: &str) -> Option<&'static str> {
    Some(match number {
        "1" | "7" => "home",
        "2" => "insert",
        "3" => "delete",
        "4" | "8" => "end",
        "5" => "pageup",
        "6" => "pagedown",
        "11" => "f1",
        "12" => "f2",
        "13" => "f3",
        "14" => "f4",
        "15" => "f5",
        "17" => "f6",
        "18" => "f7",
        "19" => "f8",
        "20" => "f9",
        "21" => "f10",
        "23" => "f11",
        "24" => "f12",
        "200" => "paste-start",
        "201" => "paste-end",
        _ => return None,
    })
}

/// The name of a key that sends an escape and this.
fn name_of(code: &str) -> Option<&'static str> {
    match code {
        "[Z" => return Some("tab"),
        "[[A" => return Some("f1"),
        "[[B" => return Some("f2"),
        "[[C" => return Some("f3"),
        "[[D" => return Some("f4"),
        "[[E" => return Some("f5"),
        "[[5~" => return Some("pageup"),
        "[[6~" => return Some("pagedown"),
        _ => {}
    }
    if let Some(letter) = code.strip_prefix(['[', 'O'])
        && let Some(name) = lettered(letter)
    {
        return Some(name);
    }
    numbered(code.strip_prefix('[')?.strip_suffix('~')?)
}

/// The same for what rxvt sends for keys with Shift.
fn shifted(code: &str) -> Option<&'static str> {
    let rest = code.strip_prefix('[')?;
    match rest {
        "Z" => Some("tab"),
        "a" | "b" | "c" | "d" | "e" => lettered(&rest.to_uppercase()),
        _ => numbered_by_rxvt(rest.strip_suffix('$')?),
    }
}

/// And for keys with Ctrl.
fn controlled(code: &str) -> Option<&'static str> {
    if let Some(letter @ ("a" | "b" | "c" | "d" | "e")) = code.strip_prefix('O') {
        return lettered(&letter.to_uppercase());
    }
    numbered_by_rxvt(code.strip_prefix('[')?.strip_suffix('^')?)
}

fn numbered_by_rxvt(number: &str) -> Option<&'static str> {
    let is_known = matches!(number, "2" | "3" | "5" | "6" | "7" | "8");
    is_known.then(|| numbered(number)).flatten()
}

/// What follows `ESC [`, without its modifier, and that.
fn command_of(command: &str) -> (String, i32) {
    let modifier = |digit: Option<&str>| digit.map_or(0, |it| it.parse().unwrap_or(1) - 1);
    let digits = command.bytes().take_while(u8::is_ascii_digit).count();
    let (number, rest) = command.split_at(digits);
    let (extra, last) = match rest.strip_prefix(';') {
        Some(rest) if rest.starts_with(|it: char| it.is_ascii_digit()) => {
            (Some(&rest[..1]), &rest[1..])
        }
        _ => (None, rest),
    };
    let is_letter = last.len() == 1 && last.bytes().all(|it| it.is_ascii_alphabetic());
    match (digits, extra) {
        (1 | 2, extra) if matches!(last, "~" | "^" | "$") => {
            (format!("{number}{last}"), modifier(extra))
        }
        (0, None) if is_letter => (last.to_owned(), 0),
        (1, None) if is_letter => (last.to_owned(), modifier(Some(number))),
        (1, extra @ Some(_)) if is_letter => (last.to_owned(), modifier(extra)),
        _ => (command.to_owned(), 0),
    }
}

/// The key that characters are of, unless more have to come.
fn read(characters: &[u32]) -> Option<Key> {
    let mut all = Characters {
        rest: characters.iter(),
        sequence: Vec::new(),
    };
    let mut key = Key::default();
    let mut character = all.next()?;
    if character == ESCAPE {
        key.is_escaped = true;
        character = all.next()?;
        if character == ESCAPE {
            character = all.next()?;
        }
    }
    let first = char::from_u32(character).unwrap_or('\0');
    if key.is_escaped && matches!(first, 'O' | '[') {
        let (code, modifier) = read_code(&mut all, first)?;
        key.has_ctrl = modifier & 4 != 0 || controlled(&code).is_some();
        key.has_meta = modifier & 0b1010 != 0;
        key.has_shift = modifier & 1 != 0 || shifted(&code).is_some();
        let name = name_of(&code).or_else(|| shifted(&code));
        let name = name.or_else(|| controlled(&code));
        key.name = Some(name.unwrap_or("undefined").to_owned());
        key.code = Some(code);
    } else {
        let name = match first {
            _ if character == NOTHING => None,
            '\r' => Some("return"),
            '\n' => Some("enter"),
            '\t' => Some("tab"),
            ' ' => Some("space"),
            '\x08' | '\x7f' => Some("backspace"),
            '\x1b' => Some("escape"),
            _ => None,
        };
        if let Some(name) = name {
            key.name = Some(name.to_owned());
            key.has_meta = key.is_escaped;
        } else if !key.is_escaped && character <= 0x1a {
            key.name = char::from_u32(character + 96).map(String::from);
            key.has_ctrl = true;
        } else if first.is_ascii_alphanumeric() {
            key.name = Some(first.to_ascii_lowercase().to_string());
            key.has_shift = first.is_ascii_uppercase();
            key.has_meta = key.is_escaped;
        } else if key.is_escaped {
            key.name = (character == NOTHING).then(|| "escape".to_owned());
            key.has_meta = true;
        }
    }
    key.sequence = all.sequence;
    Some(key)
}

/// What follows an escape and `first`, without its modifier, and that.
fn read_code(all: &mut Characters<'_>, first: char) -> Option<(String, i32)> {
    let mut code = String::from(first);
    let mut character = all.next()?;
    if first == 'O' {
        let mut modifier = 0;
        if let Some(digit) = digit_of(character) {
            modifier = digit - 1;
            character = all.next()?;
        }
        code.extend(char::from_u32(character));
        return Some((code, modifier));
    }
    if character == u32::from(b'[') {
        code.push('[');
        character = all.next()?;
    }
    let start = all.sequence.len() - 1;
    for _ in 0..3 {
        if digit_of(character).is_some() {
            character = all.next()?;
        }
    }
    if character == u32::from(b';') {
        character = all.next()?;
        if digit_of(character).is_some() {
            all.next()?;
        }
    }
    let (rest, modifier) = command_of(&String::from_utf16_lossy(&all.sequence[start..]));
    code.push_str(&rest);
    Some((code, modifier))
}

impl Key {
    fn object(&self) -> Object {
        let name = self.name.as_deref();
        let object = js::object_literal(
            js::literal![
                js::key!("sequence"),
                js::key!("name"),
                js::key!("ctrl"),
                js::key!("meta"),
                js::key!("shift")
            ],
            [
                js::JsString::from_utf16(&self.sequence).into(),
                name.map(Value::from).unwrap_or_default(),
                self.has_ctrl.into(),
                self.has_meta.into(),
                self.has_shift.into(),
            ],
        );
        if let Some(code) = &self.code {
            object.define_value("code", code.as_str(), js::Attributes::ALL);
        }
        object
    }
}

/// How many units the character before a position takes.
pub(super) fn length_before(text: &js::JsString, at: usize) -> usize {
    match at {
        0 => 0,
        1 => 1,
        _ if text
            .code_point_at(at - 2)
            .is_some_and(|(it, _)| it > 0xffff) =>
        {
            2
        }
        _ => 1,
    }
}

/// How many the one at a position takes. Past the end, a move to the right shows that there is
/// nothing more.
pub(super) fn length_at(text: &js::JsString, at: usize) -> usize {
    text.code_point_at(at).map_or(1, |(_, length)| length)
}

fn listener_count(stream: &Value) -> Completion<f64> {
    let given = [js::string!("keypress")];
    let count = js::Method::member(stream, js::site!("listenerCount"))?
        .call(&given, "stream.listenerCount")?;
    js::to_number(&count)
}

fn on(stream: &Value, event: Value, listener: Value) -> Completion<()> {
    js::Method::member(stream, js::site!("on"))?.call(&[event, listener], "stream.on")?;
    Ok(())
}

fn remove(stream: &Value, event: Value, listener: Value) -> Completion<()> {
    js::Method::member(stream, js::site!("removeListener"))?
        .call(&[event, listener], "stream.removeListener")?;
    Ok(())
}

impl Keys {
    /// Adds a character, and tells of a key if that is all of it.
    fn take(&self, character: u32) -> Completion<()> {
        let mut characters = self.characters.borrow_mut();
        characters.push(character);
        let Some(key) = read(&characters) else {
            return Ok(());
        };
        characters.clear();
        drop(characters);
        let sequence = js::JsString::from_utf16(&key.sequence);
        let is_key = key.name.is_some() || key.is_escaped;
        if !is_key && length_at(&sequence, 0) != sequence.len() {
            return Ok(());
        }
        let text = if key.is_escaped {
            Value::Undefined
        } else {
            sequence.into()
        };
        let given = [js::string!("keypress"), text, key.object().into()];
        js::Method::member(&self.stream.get(), js::site!("emit"))?.call(&given, "stream.emit")?;
        Ok(())
    }

    fn receive(this: &Instance<Self>, data: &Value) -> Completion<()> {
        let stream = this.stream.get();
        if listener_count(&stream)? == 0.0 {
            remove(&stream, js::string!("data"), this.on_data.get())?;
            return on(
                &stream,
                js::string!("newListener"),
                this.on_new_listener.get(),
            );
        }
        let text = js::Method::member(&this.decoder.get(), js::site!("write"))?
            .call(std::slice::from_ref(data), "decoder.write")?;
        let text = js::to_string(&text)?;
        if text.is_empty() {
            return Ok(());
        }
        let timer = this.timer.get();
        if !timer.is_undefined() {
            let clear = js::host_global_at(js::site!("clearTimeout"))?;
            js::call(&clear, &Value::Undefined, &[timer])?;
        }
        let reader = this.reader.get();
        let is_one = length_at(&text, 0) == text.len();
        js::put_value_at(&reader, js::site!("_sawKeyPress"), is_one.into())?;
        // Only a tab that was typed completes, not one in the middle of what was pasted.
        js::put_value_at(&reader, js::site!("isCompletionEnabled"), false.into())?;
        let mut at = 0;
        while let Some((character, length)) = text.code_point_at(at) {
            at += length;
            let is_last = at == text.len();
            if is_last {
                js::put_value_at(&reader, js::site!("isCompletionEnabled"), true.into())?;
            }
            this.take(character)?;
            if is_last && character == ESCAPE {
                Self::wait(this, &reader)?;
            }
        }
        Ok(())
    }

    /// Takes an escape for the key once nothing follows it for some time.
    fn wait(this: &Instance<Self>, reader: &Value) -> Completion<()> {
        let mut delay = js::get_v_at(reader, js::site!("escapeCodeTimeout"))?;
        if delay.is_undefined() {
            delay = ESCAPE_CODE_TIMEOUT.into();
        }
        let is_over = function_of(&js::key!(""), 0, this, |call| {
            let keys = keys_of!(call);
            // Without the start of a key, this is nothing.
            if !keys.characters.borrow().is_empty() {
                keys.take(NOTHING)?;
            }
            Ok(Value::Undefined)
        });
        let set = js::host_global_at(js::site!("setTimeout"))?;
        let timer = js::call(&set, &Value::Undefined, &[is_over, delay])?;
        this.link_value(|it| &it.timer, timer);
        Ok(())
    }
}

/// Makes a stream emit `keypress` while something listens to that.
pub(super) fn emit_keys(stream: &Value, reader: &Value) -> Completion<()> {
    let key = js::site!(symbol KEYS.with(Clone::clone));
    if !js::get_v_at(stream, key)?.is_undefined() {
        return Ok(());
    }
    let keys = Keys::default().put_into(stream);
    keys.link_value(|it| &it.stream, stream.clone());
    keys.link_value(|it| &it.reader, reader.clone());
    let decoder = string_decoder::decoder(&js::string!("utf8"))?;
    keys.link_value(|it| &it.decoder, decoder);
    let on_data = function_of(&js::key!("onData"), 1, &keys, |call| {
        Keys::receive(keys_of!(call), call.borrowed(0))?;
        Ok(Value::Undefined)
    });
    let on_new_listener = function_of(&js::key!("onNewListener"), 1, &keys, |call| {
        let keys = keys_of!(call);
        if js::is_strictly_equal(call.borrowed(0), &js::string!("keypress")) {
            let stream = keys.stream.get();
            on(&stream, js::string!("data"), keys.on_data.get())?;
            let listener = keys.on_new_listener.get();
            remove(&stream, js::string!("newListener"), listener)?;
        }
        Ok(Value::Undefined)
    });
    keys.link_value(|it| &it.on_data, on_data.clone());
    keys.link_value(|it| &it.on_new_listener, on_new_listener.clone());
    if listener_count(stream)? > 0.0 {
        on(stream, js::string!("data"), on_data)
    } else {
        on(stream, js::string!("newListener"), on_new_listener)
    }
}

/// `emitKeypressEvents(stream, interface)`.
pub(super) fn emit_keypress_events(call: &Call<'_>) -> Completion {
    let made;
    let reader = match call.borrowed(1) {
        Value::Undefined => {
            made = Object::new().into();
            &made
        }
        reader => reader,
    };
    emit_keys(call.borrowed(0), reader)?;
    Ok(Value::Undefined)
}
