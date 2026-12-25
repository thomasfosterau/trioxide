//! `native:http2`: the protocol of HTTP/2, for `node:http2`.
//!
//! Sessions are numbers here, and don't know their sockets: the module gives them what arrives,
//! asks what happened, and sends what they write.

mod frame;
mod hpack;
mod huffman;
mod messaging;
mod session;
mod stream;

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use frame::{After, Fault};
use hpack::Header;
use session::{Event, Options, Padding, Session, Settings, setting};
use trioxide_ecma::{self as js, Call, Completion, Value};

use crate::buffer;

type Shared = Rc<RefCell<Session>>;

thread_local! {
    static SESSIONS: RefCell<HashMap<u32, Shared>> = RefCell::default();
    static LAST_ID: Cell<u32> = const { Cell::new(0) };
}

/// The session that the first argument names, as long as it is there.
fn session(call: &Call<'_>) -> Completion<Option<Shared>> {
    let id = number(call, 0)?;
    Ok(SESSIONS.with_borrow(|sessions| sessions.get(&id).cloned()))
}

fn number(call: &Call<'_>, index: usize) -> Completion<u32> {
    js::to_uint32(&call.argument(index))
}

fn bytes(call: &Call<'_>, index: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    buffer::append(&mut bytes, &call.argument(index), &"latin1".into());
    bytes
}

fn list(values: impl IntoIterator<Item = Value>) -> Value {
    js::create_array_from_list(values).into()
}

/// What a function that can fail returns: a number that isn't negative, or what is wrong.
fn result(outcome: Result<u32, Fault>) -> Value {
    match outcome {
        Ok(number) => number.into(),
        Err(fault) => (fault as i32).into(),
    }
}

/// `create(isServer, ...options)`: a new session's number.
pub fn create(call: &Call<'_>) -> Completion {
    let options = Options {
        max_deflate_table_size: number(call, 1)? as usize,
        peer_max_concurrent_streams: number(call, 2)?,
        max_send_header_block_length: number(call, 3)? as usize,
        max_settings: number(call, 4)? as usize,
        padding: match number(call, 5)? {
            0 => Padding::None,
            1 => Padding::Aligned,
            _ => Padding::Most,
        },
        reset_burst: number(call, 6)?.into(),
        reset_rate: number(call, 7)?.into(),
        max_header_pairs: number(call, 8)? as usize,
        allows_blanks: js::to_boolean(&call.argument(9)),
        max_reserved_streams: number(call, 10)?,
    };
    let session = Session::new(js::to_boolean(&call.argument(0)), options);
    let id = LAST_ID.get() + 1;
    LAST_ID.set(id);
    SESSIONS.with_borrow_mut(|sessions| {
        sessions.insert(id, Rc::new(RefCell::new(session)));
    });
    Ok(id.into())
}

/// `forget(session)`.
pub fn forget(call: &Call<'_>) -> Completion {
    let id = number(call, 0)?;
    SESSIONS.with_borrow_mut(|sessions| sessions.remove(&id));
    Ok(Value::Undefined)
}

/// `receive(session, bytes, start)`: reads until something happened, or to the end. Returns how
/// much it read, or what is wrong.
pub fn receive(call: &Call<'_>) -> Completion {
    let start = number(call, 2)? as usize;
    let Some(session) = session(call)? else {
        return Ok(0.into());
    };
    let outcome = js::with_bytes(&call.argument(1), |bytes| {
        session
            .borrow_mut()
            .receive(&bytes[start.min(bytes.len())..])
    });
    let outcome = outcome.unwrap_or(Ok(0));
    Ok(result(
        outcome.map(|amount| u32::try_from(amount).unwrap_or(u32::MAX)),
    ))
}

/// `next_event(session)`: what happened next, as an array that starts with the event's name.
pub fn next_event(call: &Call<'_>) -> Completion {
    let event = session(call)?.and_then(|session| session.borrow_mut().events.pop_front());
    let Some(event) = event else {
        return Ok(Value::Undefined);
    };
    let values = match event {
        Event::Headers {
            id,
            category,
            flags,
            headers,
        } => {
            let sensitive: Vec<Value> = headers
                .iter()
                .filter(|header| header.is_sensitive)
                .map(|header| buffer::latin1(&header.name).into())
                .collect();
            let headers = headers.iter().flat_map(|header| {
                [
                    Value::from(buffer::latin1(&header.name)),
                    buffer::latin1(&header.value).into(),
                ]
            });
            vec![
                "headers".into(),
                id.into(),
                (category as u32).into(),
                u32::from(flags).into(),
                list(headers),
                list(sensitive),
            ]
        }
        Event::Data { id, bytes } => vec!["data".into(), id.into(), buffer::create(bytes)],
        Event::DataEnd { id, is_empty, ends } => {
            vec!["dataEnd".into(), id.into(), is_empty.into(), ends.into()]
        }
        Event::Settings { is_ack } => vec!["settings".into(), is_ack.into()],
        Event::Ping { is_ack, payload } => {
            vec![
                "ping".into(),
                is_ack.into(),
                buffer::create(payload.to_vec()),
            ]
        }
        Event::GoAway { last, code, data } => {
            let data = if data.is_empty() {
                Value::Undefined
            } else {
                buffer::create(data)
            };
            vec!["goaway".into(), code.into(), last.into(), data]
        }
        Event::Alternative { id, origin, value } => vec![
            "altsvc".into(),
            id.into(),
            buffer::latin1(&origin).into(),
            buffer::latin1(&value).into(),
        ],
        Event::Origin(origins) => {
            let origins = origins.iter().map(|origin| buffer::latin1(origin).into());
            vec!["origin".into(), list(origins)]
        }
        Event::Invalid(fault) => vec!["invalid".into(), (fault as i32).into()],
        Event::StreamClosed { id, code } => vec!["close".into(), id.into(), code.into()],
        Event::NotSent { id, kind, fault } => vec![
            "notSent".into(),
            id.into(),
            u32::from(kind).into(),
            (fault as i32).into(),
        ],
        Event::WantsTrailers(id) => vec!["trailers".into(), id.into()],
        Event::Written(write) => vec!["written".into(), write.into()],
    };
    Ok(list(values))
}

/// `send(session)`: adds the next frame to the output. Says whether there may be more.
pub fn send(call: &Call<'_>) -> Completion {
    Ok(session(call)?
        .is_some_and(|session| session.borrow_mut().send())
        .into())
}

/// `take_output(session)`: what is to be sent, and the numbers of the writes that are done once it
/// is. `undefined` if there is nothing.
pub fn take_output(call: &Call<'_>) -> Completion {
    let Some(session) = session(call)? else {
        return Ok(Value::Undefined);
    };
    let (output, writes) = {
        let mut session = session.borrow_mut();
        (
            std::mem::take(&mut session.output),
            std::mem::take(&mut session.writes),
        )
    };
    if output.is_empty() {
        return Ok(Value::Undefined);
    }
    let writes = list(writes.into_iter().map(Value::from));
    Ok(list([buffer::create(output), writes]))
}

/// `output_length(session)`: how much waits for `take_output`.
pub fn output_length(call: &Call<'_>) -> Completion {
    let length = session(call)?.map_or(0, |session| session.borrow().output.len());
    Ok(length.into())
}

/// `wants_read(session)`.
pub fn wants_read(call: &Call<'_>) -> Completion {
    Ok(session(call)?
        .is_some_and(|session| session.borrow().wants_read())
        .into())
}

/// `wants_write(session)`.
pub fn wants_write(call: &Call<'_>) -> Completion {
    Ok(session(call)?
        .is_some_and(|session| session.borrow().wants_write())
        .into())
}

/// `has_events(session)`: whether something happened that `next_event` didn't tell.
pub fn has_events(call: &Call<'_>) -> Completion {
    Ok(session(call)?
        .is_some_and(|session| !session.borrow().events.is_empty())
        .into())
}

/// Headers as the module writes them: name, value and a byte with flags, each value followed by
/// a zero byte.
fn headers(call: &Call<'_>, index: usize) -> Vec<Header> {
    let text = bytes(call, index);
    let mut headers = Vec::new();
    let mut rest = &text[..];
    while let Some(end) = rest.iter().position(|&byte| byte == 0) {
        let (name, after) = (&rest[..end], &rest[end + 1..]);
        let Some(end) = after.iter().position(|&byte| byte == 0) else {
            break;
        };
        headers.push(Header {
            name: name.into(),
            value: after[..end].into(),
            is_sensitive: after.get(end + 1) == Some(&1),
        });
        rest = after.get(end + 2..).unwrap_or(&[]);
    }
    headers
}

/// What comes after headers: `0` for nothing, `1` for a body, or `2` for more headers.
fn after(call: &Call<'_>, index: usize) -> Completion<After> {
    Ok(match number(call, index)? {
        0 => After::End,
        1 => After::Body,
        _ => After::Headers,
    })
}

/// `request(session, headers, after)`: the new stream's number, or what is wrong.
pub fn request(call: &Call<'_>) -> Completion {
    let (headers, after) = (headers(call, 1), after(call, 2)?);
    let Some(session) = session(call)? else {
        return Ok((Fault::SessionClosing as i32).into());
    };
    Ok(result(session.borrow_mut().request(headers, after)))
}

/// `send_headers(session, stream, headers, after)`.
pub fn send_headers(call: &Call<'_>) -> Completion {
    let (id, headers, after) = (number(call, 1)?, headers(call, 2), after(call, 3)?);
    if let Some(session) = session(call)? {
        session.borrow_mut().send_headers(id, headers, after);
    }
    Ok(Value::Undefined)
}

/// `push(session, stream, headers)`: the promised stream's number, or what is wrong.
pub fn push(call: &Call<'_>) -> Completion {
    let (id, headers) = (number(call, 1)?, headers(call, 2));
    let Some(session) = session(call)? else {
        return Ok((Fault::SessionClosing as i32).into());
    };
    Ok(result(session.borrow_mut().push(id, headers)))
}

/// Pairs of a setting's number and its value.
fn settings(call: &Call<'_>, index: usize) -> Completion<Vec<(u16, u32)>> {
    let numbers = js::create_list_from_array_like(&call.argument(index))?;
    let mut settings = Vec::new();
    for [id, value] in numbers.as_chunks::<2>().0 {
        #[expect(clippy::cast_possible_truncation, reason = "the module checks it")]
        settings.push((js::to_uint32(id)? as u16, js::to_uint32(value)?));
    }
    Ok(settings)
}

/// `send_settings(session, settings)`.
pub fn send_settings(call: &Call<'_>) -> Completion {
    let settings = settings(call, 1)?;
    if let Some(session) = session(call)? {
        session.borrow_mut().send_settings(settings);
    }
    Ok(Value::Undefined)
}

/// `pack_settings(settings)`: settings as they are sent.
pub fn pack_settings(call: &Call<'_>) -> Completion {
    let mut packed = Vec::new();
    frame::write_settings(&settings(call, 0)?, &mut packed);
    Ok(buffer::create(packed))
}

/// `send_ping(session, payload)`.
pub fn send_ping(call: &Call<'_>) -> Completion {
    let payload = bytes(call, 1);
    if let (Some(session), Ok(payload)) = (session(call)?, payload.try_into()) {
        session.borrow_mut().send_ping(payload);
    }
    Ok(Value::Undefined)
}

/// `go_away(session, code, last, data)`. A `last` of 0 stands for the last stream there was.
pub fn go_away(call: &Call<'_>) -> Completion {
    let (code, last, data) = (number(call, 1)?, number(call, 2)?, bytes(call, 3));
    if let Some(session) = session(call)? {
        let mut session = session.borrow_mut();
        let last = if last == 0 {
            session.last_processed
        } else {
            last
        };
        session.go_away(last, code, data, false);
    }
    Ok(Value::Undefined)
}

/// `terminate(session, code)`: says why the session ends, after which it does nothing.
pub fn terminate(call: &Call<'_>) -> Completion {
    let code = number(call, 1)?;
    if let Some(session) = session(call)? {
        session.borrow_mut().terminate(code, "");
    }
    Ok(Value::Undefined)
}

/// `reset(session, stream, code)`.
pub fn reset(call: &Call<'_>) -> Completion {
    let (id, code) = (number(call, 1)?, number(call, 2)?);
    if let Some(session) = session(call)? {
        session.borrow_mut().reset(id, code);
    }
    Ok(Value::Undefined)
}

/// `resize_window(session, size)`.
pub fn resize_window(call: &Call<'_>) -> Completion {
    let size = number(call, 1)?;
    if let Some(session) = session(call)? {
        session.borrow_mut().resize_window(size);
    }
    Ok(Value::Undefined)
}

/// `send_altsvc(session, stream, origin, value)`.
pub fn send_altsvc(call: &Call<'_>) -> Completion {
    let (id, origin, value) = (number(call, 1)?, bytes(call, 2), bytes(call, 3));
    if let Some(session) = session(call)? {
        session.borrow_mut().send_alternative(id, origin, value);
    }
    Ok(Value::Undefined)
}

/// `send_origins(session, origins)`.
pub fn send_origins(call: &Call<'_>) -> Completion {
    let origins = js::create_list_from_array_like(&call.argument(1))?;
    let origins = origins.iter().map(|origin| {
        let mut bytes = Vec::new();
        buffer::append(&mut bytes, origin, &"latin1".into());
        bytes
    });
    let origins = origins.collect();
    if let Some(session) = session(call)? {
        session.borrow_mut().send_origins(origins);
    }
    Ok(Value::Undefined)
}

/// `set_next_id(session, id)`. Says whether the number is right.
pub fn set_next_id(call: &Call<'_>) -> Completion {
    let id = number(call, 1)?;
    let Some(session) = session(call)? else {
        return Ok(false.into());
    };
    let mut session = session.borrow_mut();
    let is_right = id >= session.next_id && id % 2 == session.next_id % 2 && id < 1 << 31;
    if is_right {
        session.next_id = id;
    }
    Ok(is_right.into())
}

/// `write(session, stream, chunks, write)`, where `chunks` has data and encodings in turn. Once
/// they are sent, `take_output` has the number `write`. Returns how many bytes they are.
pub fn write(call: &Call<'_>) -> Completion {
    let (id, write) = (number(call, 1)?, number(call, 3)?);
    let mut bytes = Vec::new();
    for pair in js::create_list_from_array_like(&call.argument(2))?.chunks(2) {
        if let [data, encoding] = pair {
            buffer::append(&mut bytes, data, encoding);
        }
    }
    let length = bytes.len();
    if let Some(session) = session(call)? {
        session.borrow_mut().write(id, bytes, Some(write));
    }
    Ok(length.into())
}

/// `available(session, stream)`: how much a stream has to send.
pub fn available(call: &Call<'_>) -> Completion {
    let id = number(call, 1)?;
    let available = session(call)?.map_or(0, |session| session.borrow_mut().body(id).available);
    Ok(available.into())
}

/// `wait_for_trailers(session, stream)`: the end of the body isn't that of the stream.
pub fn wait_for_trailers(call: &Call<'_>) -> Completion {
    let id = number(call, 1)?;
    if let Some(session) = session(call)? {
        session.borrow_mut().body(id).has_trailers = true;
    }
    Ok(Value::Undefined)
}

/// `end_body(session, stream)`: nothing more is written.
pub fn end_body(call: &Call<'_>) -> Completion {
    let id = number(call, 1)?;
    if let Some(session) = session(call)? {
        session.borrow_mut().end_body(id);
    }
    Ok(Value::Undefined)
}

/// `send_end(session, stream)`: ends a stream whose body was sent. Returns 0 or what is wrong.
pub fn send_end(call: &Call<'_>) -> Completion {
    let id = number(call, 1)?;
    let Some(session) = session(call)? else {
        return Ok(0.into());
    };
    Ok(result(session.borrow_mut().send_end(id).map(|()| 0)))
}

/// `drop_body(session, stream)`: the numbers of the writes that never will be done.
pub fn drop_body(call: &Call<'_>) -> Completion {
    let id = number(call, 1)?;
    let writes = session(call)?.map(|session| session.borrow_mut().drop_body(id));
    Ok(list(writes.into_iter().flatten().map(Value::from)))
}

/// `consume(session, stream, amount)`: the program used what arrived, in a stream or, with 0, in
/// the connection, so more may.
pub fn consume(call: &Call<'_>) -> Completion {
    let (id, amount) = (number(call, 1)?, number(call, 2)? as usize);
    if let Some(session) = session(call)? {
        let mut session = session.borrow_mut();
        if id == 0 {
            session.consume_connection(amount);
        } else {
            session.consume_stream(id, amount);
        }
    }
    Ok(Value::Undefined)
}

/// `settings_of(session, isLocal)`: the values that count now, in the order of their numbers.
pub fn settings_of(call: &Call<'_>) -> Completion {
    let Some(session) = session(call)? else {
        return Ok(Value::Undefined);
    };
    let session = session.borrow();
    let Settings {
        header_table_size,
        enable_push,
        max_concurrent_streams,
        initial_window_size,
        max_frame_size,
        max_header_list_size,
        enable_connect_protocol,
        custom,
    } = if js::to_boolean(&call.argument(1)) {
        &session.local
    } else {
        &session.remote
    };
    let pairs = [
        (setting::HEADER_TABLE_SIZE, header_table_size),
        (setting::ENABLE_PUSH, enable_push),
        (setting::MAX_CONCURRENT_STREAMS, max_concurrent_streams),
        (setting::INITIAL_WINDOW_SIZE, initial_window_size),
        (setting::MAX_FRAME_SIZE, max_frame_size),
        (setting::MAX_HEADER_LIST_SIZE, max_header_list_size),
        (setting::ENABLE_CONNECT_PROTOCOL, enable_connect_protocol),
    ];
    let pairs = pairs
        .into_iter()
        .chain(custom.iter().map(|(&id, value)| (id, value)));
    Ok(list(pairs.flat_map(|(id, value)| {
        [Value::from(u32::from(id)), (*value).into()]
    })))
}

#[expect(clippy::cast_precision_loss, reason = "windows are smaller")]
fn window(size: i64) -> Value {
    (size as f64).into()
}

/// `state(session)`: the numbers of `http2session.state`, in its order.
pub fn state(call: &Call<'_>) -> Completion {
    let Some(session) = session(call)? else {
        return Ok(Value::Undefined);
    };
    let session = session.borrow();
    let (deflate, inflate) = session.table_sizes();
    Ok(list([
        window(session.flow.local),
        window(session.flow.received),
        session.next_id.into(),
        window(session.flow.local),
        session.last_processed.into(),
        window(session.flow.send),
        session.queue_length().into(),
        deflate.into(),
        inflate.into(),
    ]))
}

/// `stream_state(session, stream)`: the numbers of `http2stream.state` that change, or `undefined`
/// if it is closed.
pub fn stream_state(call: &Call<'_>) -> Completion {
    let id = number(call, 1)?;
    let Some(session) = session(call)? else {
        return Ok(Value::Undefined);
    };
    let session = session.borrow();
    let Some(stream) = session.stream(id) else {
        return Ok(Value::Undefined);
    };
    Ok(list([
        stream.number(id % 2 == session.next_id % 2).into(),
        stream.is_write_shut.into(),
        stream.is_read_shut.into(),
        window(stream.flow.local),
    ]))
}

/// `run(function)`: calls a function as the event loop would, with the jobs and ticks that it
/// causes. Only what the event loop called may do this.
pub fn run(call: &Call<'_>) -> Completion {
    let function = call.argument(0);
    js::run_now(move || js::call(&function, &Value::Undefined, &[]));
    Ok(Value::Undefined)
}
