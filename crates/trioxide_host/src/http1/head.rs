//! The heads of messages: their headers, and what those say of how a message is sent.

use std::fmt::Write as _;

use trioxide_ecma::{self as js, Completion, ErrorKind, Instance, JsString, Value};

use super::{lower, outgoing, state::OutgoingState};
use crate::{
    access::{get, is, put},
    errors::invalid_value,
    http,
};

/// Whether a text has `word`, which is in lower case, as a word of its own.
pub(crate) fn has_word(text: &Value, word: &str) -> Completion<bool> {
    let text = js::to_string(text)?.to_string().to_ascii_lowercase();
    let is_of_word = |it: char| it.is_ascii_alphanumeric() || it == '_';
    let mut found = text.match_indices(word);
    Ok(found.any(|(at, _)| {
        !text[..at].ends_with(is_of_word) && !text[at + word.len()..].starts_with(is_of_word)
    }))
}

fn invalid_token(text: &str) -> js::Throw {
    js::coded_error(ErrorKind::Type, "ERR_INVALID_HTTP_TOKEN", text)
}

/// `validateHeaderName(name, label)`.
pub(crate) fn check_name(name: &Value, label: &str) -> Completion<()> {
    if let Value::String(own) = name
        && http::is_name(own)
    {
        return Ok(());
    }
    let name = js::to_string(name)?;
    Err(invalid_token(&format!(
        "{label} must be a valid HTTP token [\"{name}\"]"
    )))
}

/// `validateHeaderValue(name, value)`.
pub(crate) fn check_value(name: &Value, value: &Value) -> Completion<()> {
    check_content(name, value, "header")
}

/// The same for a header or a trailer.
pub(crate) fn check_content(name: &Value, value: &Value, kind: &str) -> Completion<()> {
    let is_valid = match value {
        Value::Undefined => {
            let name = js::to_string(name)?;
            let message = format!("Invalid value \"undefined\" for header \"{name}\"");
            return Err(js::coded_error(
                ErrorKind::Type,
                "ERR_HTTP_INVALID_HEADER_VALUE",
                &message,
            ));
        }
        Value::String(value) => http::is_value(value),
        value => http::is_value(&js::to_string(value)?),
    };
    if is_valid {
        return Ok(());
    }
    let name = js::to_string(name)?;
    Err(js::coded_error(
        ErrorKind::Type,
        "ERR_INVALID_CHAR",
        &format!("Invalid character in {kind} content [\"{name}\"]"),
    ))
}

/// The headers for a head that is written.
pub(crate) enum Given<'v> {
    /// Those that the message has.
    Own,
    /// Those that a program gave: a list with names and values in turn, a list of pairs, or an
    /// object.
    Others(&'v Value),
}

/// A head being written, and what its headers say.
#[derive(Default)]
struct Head {
    text: String,
    has_connection: bool,
    has_coding: bool,
    has_length: bool,
    has_date: bool,
    has_expect: bool,
    has_trailer: bool,
}

fn push(text: &mut String, part: &JsString) {
    match part.as_ascii() {
        Some(part) => text.push_str(part),
        None => text.push_str(&part.to_string()),
    }
}

impl Head {
    /// Adds a header, and notes what it means for the message.
    fn store(
        &mut self,
        (message, state): (&Value, &OutgoingState),
        name: &Value,
        value: &Value,
        is_checked: bool,
    ) -> Completion<()> {
        if !is_checked {
            check_name(name, "Header name")?;
        }
        let shown = js::to_string(name)?;
        let key = lower(&shown);
        let key = key.as_ascii().unwrap_or_default();
        if matches!(value, Value::Object(_)) && js::is_array(value)? {
            let values = js::create_list_from_array_like(value)?;
            if key == "cookie" && values.len() > 1 {
                let texts = values.iter().map(|it| Ok(js::to_string(it)?.to_string()));
                let all = texts.collect::<Completion<Vec<_>>>()?.join("; ");
                return self.store((message, state), name, &all.into(), is_checked);
            }
            for own in &values {
                self.store((message, state), name, own, is_checked)?;
            }
            return Ok(());
        }
        if !is_checked {
            check_value(name, value)?;
        }
        push(&mut self.text, &shown);
        self.text.push_str(": ");
        match value {
            Value::String(value) => push(&mut self.text, value),
            value => push(&mut self.text, &js::to_string(value)?),
        }
        self.text.push_str("\r\n");
        match key {
            "connection" => {
                self.has_connection = true;
                state.is_connection_removed.set(false);
                if has_word(value, "close")? {
                    state.is_last.set(true);
                } else {
                    put!(message, "shouldKeepAlive", true);
                }
            }
            "transfer-encoding" => {
                self.has_coding = true;
                state.is_coding_removed.set(false);
                if has_word(value, "chunked")? {
                    put!(message, "chunkedEncoding", true);
                }
            }
            "content-length" => {
                self.has_length = true;
                state.content_length.set(Some(js::to_number(value)?));
                state.is_length_removed.set(false);
            }
            "date" => self.has_date = true,
            "expect" => self.has_expect = true,
            "trailer" => self.has_trailer = true,
            "keep-alive" => state.has_keep_alive.set(true),
            _ => {}
        }
        Ok(())
    }

    fn store_all(&mut self, it: (&Value, &OutgoingState), headers: &Given<'_>) -> Completion<()> {
        let given = match headers {
            Given::Own => {
                let count = it.1.headers.borrow().as_ref().map_or(0, Vec::len);
                for index in 0..count {
                    let own = it.1.headers.borrow();
                    let own = own.as_ref().and_then(|own| own.get(index)).cloned();
                    if let Some(header) = own {
                        self.store(it, &header.name, &header.value, true)?;
                    }
                }
                return Ok(());
            }
            Given::Others(given) => *given,
        };
        if js::is_array(given)? {
            let list = js::create_list_from_array_like(given)?;
            if let Some(first) = list.first()
                && js::is_array(first)?
            {
                for pair in &list {
                    let name = js::get_element_at(pair, 0)?;
                    self.store(it, &name, &js::get_element_at(pair, 1)?, false)?;
                }
                return Ok(());
            }
            let (pairs, []) = list.as_chunks::<2>() else {
                return Err(invalid_value("headers", given, "is invalid"));
            };
            for [name, value] in pairs {
                self.store(it, name, value, false)?;
            }
            return Ok(());
        }
        for (name, value) in super::entries(given)? {
            self.store(it, &name.into(), &value, false)?;
        }
        Ok(())
    }
}

/// Writes the head: its first line, the program's headers and those left to `node:http`.
pub(crate) fn store_head(
    message: &Value,
    state: &Instance<OutgoingState>,
    first_line: String,
    headers: &Given<'_>,
) -> Completion<()> {
    let mut head = Head {
        text: first_line,
        ..Head::default()
    };
    head.text.reserve(256);
    head.store_all((message, state), headers)?;
    if !head.has_date && is!(message, "sendDate") {
        head.text.push_str("Date: ");
        push(&mut head.text, &http::date_now());
        head.text.push_str("\r\n");
    }
    let mut is_chunked = is!(message, "chunkedEncoding");
    let mut keeps_alive = is!(message, "shouldKeepAlive");
    if is_chunked {
        let status = get!(message, "statusCode");
        if [204.0, 304.0]
            .iter()
            .any(|own| js::is_strictly_equal(&status, *own))
        {
            (is_chunked, keeps_alive) = (false, false);
            put!(message, "chunkedEncoding", false);
            put!(message, "shouldKeepAlive", false);
        }
    }
    let uses_chunks = is!(message, "useChunkedEncodingByDefault");
    if state.is_connection_removed.get() {
        state.is_last.set(!keeps_alive);
    } else if !head.has_connection {
        keeps_alive = keeps_alive && (head.has_length || uses_chunks || is!(message, "agent"));
        if keeps_alive && is!(message, "maxRequestsOnConnectionReached") {
            head.text.push_str("Connection: close\r\n");
        } else if keeps_alive {
            head.text.push_str("Connection: keep-alive\r\n");
            let timeout = state.keep_alive_timeout.get();
            if timeout != 0.0 && !timeout.is_nan() && !state.has_keep_alive.get() {
                let seconds = (timeout / 1000.0).floor();
                let _ = write!(head.text, "Keep-Alive: timeout={seconds}");
                let most = state.max_requests.get().trunc();
                if most > 0.0 {
                    let _ = write!(head.text, ", max={most}");
                }
                head.text.push_str("\r\n");
            }
        } else {
            state.is_last.set(true);
            head.text.push_str("Connection: close\r\n");
        }
    }
    if !head.has_length && !head.has_coding {
        let length = state.content_length.get();
        if state.is_bodyless.get() {
            is_chunked = false;
            put!(message, "chunkedEncoding", false);
        } else if !uses_chunks {
            state.is_last.set(true);
        } else if let Some(length) = length
            && !head.has_trailer
            && !state.is_length_removed.get()
        {
            let _ = write!(head.text, "Content-Length: {length}\r\n");
        } else if state.is_coding_removed.get() {
            state.is_last.set(true);
        } else {
            head.text.push_str("Transfer-Encoding: chunked\r\n");
            is_chunked = true;
            put!(message, "chunkedEncoding", true);
        }
    }
    if !is_chunked && head.has_trailer {
        return Err(js::coded_error(
            ErrorKind::Error,
            "ERR_HTTP_TRAILER_INVALID",
            "Trailers are invalid with this transfer encoding",
        ));
    }
    head.text.push_str("\r\n");
    put!(message, "_header", head.text);
    state.is_head_sent.set(false);
    if head.has_expect {
        outgoing::send(
            message,
            state,
            [js::string!(""), Value::Undefined, Value::Undefined],
        )?;
    }
    Ok(())
}
