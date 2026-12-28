//! What is between the protocol, a session's connection and its classes: when to read, when to
//! write, and whom to tell what happened.

use std::mem;

use trioxide_ecma::{self as js, Completion, Object, Value};

use super::{
    errors,
    protocol::{
        frame::{self, After, Fault},
        hpack::Header,
        session::{Event, Options, Padding, Session as Protocol},
    },
    state::{Session, Stream, Waiting, later},
};
use crate::{
    access::{call, get, is},
    buffer, common,
    errors::failed_call,
    functions::closure,
    net,
};

const CANCEL: u32 = 8;
const ENHANCE_YOUR_CALM: u32 = 11;

/// How much may wait to be sent while something arrives.
const MOST_WAITING: usize = 4096;

/// How long what clients begin with is.
const PREFACE_LENGTH: usize = 24;

/// Why a session can't go on after something that arrived.
enum Failure {
    TooManyStreams,
    TooManyInvalid,
}

/// An option that is a number, but not less than `least`.
fn number(options: &Value, name: &str, otherwise: u32, least: f64) -> Completion<u32> {
    let value = common::get(options, name)?;
    let Value::Number(number) = value else {
        return Ok(otherwise);
    };
    js::to_uint32(&number.get().max(least).into())
}

/// An option that is a number which fits.
fn count(options: &Value, name: &str, otherwise: u32) -> Completion<u32> {
    let value = common::get(options, name)?;
    let number = js::to_uint32(&value)?;
    Ok(if js::is_strictly_equal(&value, f64::from(number)) {
        number
    } else {
        otherwise
    })
}

fn protocol_with(options: &Value, is_server: bool) -> Completion<Protocol> {
    let whole = |name, otherwise, least| number(options, name, otherwise, least);
    let least_pairs = if is_server { 4.0 } else { 1.0 };
    let is_strict = get!(options, "strictFieldWhitespaceValidation");
    let options = Options {
        max_deflate_table_size: whole("maxDeflateDynamicTableSize", 4096, 0.0)? as usize,
        peer_max_concurrent_streams: whole("peerMaxConcurrentStreams", 100, 0.0)?,
        max_send_header_block_length: whole("maxSendHeaderBlockLength", 65536, 0.0)? as usize,
        max_settings: whole("maxSettings", 32, 1.0)? as usize,
        padding: match whole("paddingStrategy", 0, 0.0)? {
            0 => Padding::None,
            1 => Padding::Aligned,
            _ => Padding::Most,
        },
        reset_burst: whole("streamResetBurst", 1000, 1.0)?.into(),
        reset_rate: whole("streamResetRate", 33, 1.0)?.into(),
        max_header_pairs: whole("maxHeaderListPairs", 128, least_pairs)? as usize,
        allows_blanks: js::is_strictly_equal(&is_strict, false),
        max_reserved_streams: whole("maxReservedRemoteStreams", 200, 0.0)?,
    };
    Ok(Protocol::new(is_server, options))
}

/// The error of writes that never will be done.
fn write_error(code: &str, errno: i32) -> Completion {
    let failure = js::create_array_from_list([code.into(), errno.into()]).into();
    failed_call(&failure, "write", Value::Undefined, Value::Undefined)
}

// Reading
impl Session {
    /// What the protocol does, or nothing if there is none any more.
    pub(super) fn protocol<R: Default>(&self, action: impl FnOnce(&mut Protocol) -> R) -> R {
        let mut protocol = self.state.protocol.borrow_mut();
        protocol.as_mut().map_or_else(R::default, action)
    }

    /// Starts the protocol on the session's socket.
    pub(super) fn open(&self) -> Completion<()> {
        let (state, options) = (&self.state, &self.state.options.get());
        let most_pings = number(options, "maxOutstandingPings", 10, 0.0)?;
        state.most_pings.set(most_pings as usize);
        let most_settings = number(options, "maxOutstandingSettings", 10, 1.0)?;
        state.most_settings.set(most_settings as usize);
        let most_invalid = count(options, "maxSessionInvalidFrames", 1000)?;
        state.most_invalid.set(most_invalid);
        let most_rejected = count(options, "maxSessionRejectedStreams", 100)?;
        state.most_rejected.set(most_rejected);
        let protocol = protocol_with(options, state.is_server.get())?;
        *state.protocol.borrow_mut() = Some(protocol);
        state.is_open.set(true);
        let on_sent = closure([&self.object], |call| {
            let [session] = call.values();
            if let Some(session) = Session::of(session)? {
                session.on_sent(call.borrowed(0))?;
            }
            Ok(Value::Undefined)
        });
        state.link_value(|it| &it.on_sent, on_sent);
        let socket = &state.socket.get();
        let is_direct = net::can_consume(socket)?;
        state.is_direct.set(is_direct);
        if is_direct {
            let receive = closure([&self.object], |call| {
                let [session] = call.values();
                if let Some(session) = Session::of(session)? {
                    session.at_loop(|| session.receive(call.argument(0)))?;
                }
                Ok(Value::Undefined)
            });
            net::consume_with(socket, receive)?;
            return net::read_on(socket);
        }
        let receive = closure([&self.object], |call| {
            let [session] = call.values();
            if let Some(session) = Session::of(session)? {
                session.receive(call.argument(0))?;
            }
            Ok(Value::Undefined)
        });
        call!(socket, "on", js::string!("data"), receive);
        let on_end = closure([socket], |call| {
            let [socket] = call.values();
            let destroy = closure([socket], |call| {
                let [socket] = call.values();
                Ok(call!(socket, "destroy"))
            });
            Ok(call!(socket, "end", destroy))
        });
        call!(socket, "on", js::string!("end"), on_end);
        Ok(())
    }

    fn start_reading(&self) -> Completion<()> {
        let socket = &self.state.socket.get();
        if self.state.is_direct.get() {
            return net::read_on(socket);
        }
        call!(socket, "resume");
        Ok(())
    }

    fn stop_reading(&self) -> Completion<()> {
        self.state.is_paused.set(true);
        let socket = &self.state.socket.get();
        if self.state.is_direct.get() {
            return net::stop_reading(socket);
        }
        call!(socket, "pause");
        Ok(())
    }

    /// Takes bytes that arrived.
    pub(super) fn receive(&self, bytes: Value) -> Completion<()> {
        let state = &self.state;
        if state.is_over.get() {
            return Ok(());
        }
        state.note(&bytes);
        state.input.borrow_mut().push_back(bytes);
        if state.is_reading.get() {
            return Ok(());
        }
        self.read()
    }

    fn read(&self) -> Completion<()> {
        let state = &self.state;
        state.is_reading.set(true);
        state.depth.update(|depth| depth + 1);
        let result = self.read_all();
        state.is_reading.set(false);
        state.depth.update(|depth| depth - 1);
        self.schedule();
        result
    }

    fn read_all(&self) -> Completion<()> {
        let state = &self.state;
        while !state.is_over.get() {
            let Some(bytes) = state.input.borrow().front().cloned() else {
                break;
            };
            let start = state.offset.get();
            let (outcome, length) = js::with_bytes(&bytes, |bytes| {
                let rest = &bytes[start.min(bytes.len())..];
                let mut protocol = state.protocol.borrow_mut();
                let outcome = protocol.as_mut().map_or(Ok(0), |it| it.receive(rest));
                (outcome, bytes.len())
            })
            .unwrap_or((Ok(0), 0));
            let offset = start + outcome.unwrap_or(0);
            state.offset.set(offset);
            let (has_data, failure) = self.dispatch()?;
            if outcome.is_err() || failure.is_some() {
                state.input.take();
                state.offset.set(0);
                if state.is_over.get() {
                    return Ok(());
                }
                let fault = outcome.err().unwrap_or(Fault::CallbackFailed);
                let error = match failure {
                    Some(Failure::TooManyInvalid) => errors::too_many_invalid_frames(fault)?,
                    _ => errors::fault(fault)?,
                };
                return self.tell(move |session| session.destroy(error, None));
            }
            if offset >= length {
                state.input.borrow_mut().pop_front();
                state.offset.set(0);
            }
            // The rest waits until this side can answer.
            if has_data && state.is_writing.get() {
                return Ok(());
            }
        }
        if state.is_over.get() {
            state.input.take();
        } else {
            self.send()?;
        }
        Ok(())
    }
}

// Telling
impl Session {
    /// Does what the event loop asked for.
    fn at_loop(&self, action: impl FnOnce() -> Completion<()>) -> Completion<()> {
        self.state.is_at_loop.set(true);
        let result = action();
        self.state.is_at_loop.set(false);
        result
    }

    /// Calls something of the program. What the event loop calls has its ticks and jobs right
    /// after.
    fn tell(&self, action: impl FnOnce(&Self) -> Completion<()> + 'static) -> Completion<()> {
        if !self.state.is_at_loop.replace(false) {
            return action(self);
        }
        let own = self.clone();
        js::run_now(move || {
            action(&own)?;
            Ok(Value::Undefined)
        });
        self.state.is_at_loop.set(true);
        Ok(())
    }

    pub(super) fn stream(&self, id: u32) -> Completion<Option<Stream>> {
        let stream = self.state.streams.borrow().get(&id).cloned();
        stream.map_or(Ok(None), |stream| Stream::of(&stream))
    }

    /// Tells what happened. Returns whether there was data, and why the session can't go on if so.
    fn dispatch(&self) -> Completion<(bool, Option<Failure>)> {
        let mut has_data = false;
        let mut failure = None;
        while let Some(event) = self.protocol(|protocol| protocol.events.pop_front()) {
            if self.state.is_over.get() && !matches!(event, Event::Written(_)) {
                continue;
            }
            has_data |= matches!(event, Event::Data { .. });
            if failure.is_none() {
                failure = self.on_event(event)?;
            }
        }
        Ok((has_data, failure))
    }

    fn on_event(&self, event: Event) -> Completion<Option<Failure>> {
        match event {
            Event::Headers {
                id,
                category,
                flags,
                headers,
            } => {
                if !self.state.streams.borrow().contains_key(&id) && self.is_full() {
                    let count = self.state.rejected_count.get();
                    self.state.rejected_count.set(count + 1);
                    if count > self.state.most_rejected.get() {
                        return Ok(Some(Failure::TooManyStreams));
                    }
                    self.protocol(|protocol| protocol.reset(id, ENHANCE_YOUR_CALM));
                    return Ok(None);
                }
                self.tell(move |session| session.on_headers(id, category, flags, &headers))?;
            }
            Event::Data { id, bytes } => self.on_data(id, bytes)?,
            Event::DataEnd { id, ends: true, .. } => {
                if let Some(stream) = self.stream(id)? {
                    self.tell(move |_| stream.on_end())?;
                }
            }
            Event::DataEnd { is_empty: true, .. } if self.is_too_invalid() => {
                return Ok(Some(Failure::TooManyInvalid));
            }
            Event::Settings { is_ack: false } => self.tell(Self::on_settings)?,
            Event::Settings { is_ack: true } => {
                let asked = self.state.settings.borrow_mut().pop_front();
                let Some((callback, since)) = asked else {
                    self.fail_with(Fault::Protocol)?;
                    return Ok(None);
                };
                let duration = js::now() - since;
                self.tell(move |session| session.on_acknowledged(&callback, duration))?;
            }
            Event::Ping {
                is_ack: false,
                payload,
            } => {
                let payload = buffer::create(payload.to_vec());
                self.tell(move |session| session.on_ping(&payload))?;
            }
            Event::Ping {
                is_ack: true,
                payload,
            } => {
                let asked = self.state.pings.borrow_mut().pop_front();
                let Some((callback, since)) = asked else {
                    self.fail_with(Fault::Protocol)?;
                    return Ok(None);
                };
                let answer = [
                    Value::Null,
                    (js::now() - since).into(),
                    buffer::create(payload.to_vec()),
                ];
                self.tell(move |_| {
                    js::call(&callback, &Value::Undefined, &answer)?;
                    Ok(())
                })?;
            }
            Event::GoAway { last, code, data } => {
                let data = if data.is_empty() {
                    Value::Undefined
                } else {
                    buffer::create(data)
                };
                self.tell(move |session| session.on_goaway(code, last, data))?;
            }
            Event::Alternative { id, origin, value } => {
                let (origin, value) = (buffer::latin1(&origin), buffer::latin1(&value));
                self.tell(move |session| {
                    session.on_alternative([value.into(), origin.into(), id.into()])
                })?;
            }
            Event::Origin(origins) => {
                let origins: Vec<_> = origins.iter().map(|it| buffer::latin1(it)).collect();
                self.tell(move |session| session.on_origins(&origins))?;
            }
            Event::Invalid(fault) => {
                if self.is_too_invalid() {
                    return Ok(Some(Failure::TooManyInvalid));
                }
                if matches!(
                    fault,
                    Fault::Protocol | Fault::StreamClosed | Fault::FlowControl
                ) {
                    self.fail_with(fault)?;
                }
            }
            Event::StreamClosed { id, code } => self.on_stream_closed(id, code)?,
            // These are for frames of streams that ended meanwhile.
            Event::NotSent {
                fault: Fault::SessionClosing | Fault::StreamClosed | Fault::StreamClosing,
                ..
            }
            | Event::DataEnd { .. } => {}
            Event::NotSent { id, kind, fault } => {
                self.tell(move |session| session.on_frame_error(id, kind, fault as i32))?;
            }
            Event::WantsTrailers(id) => {
                if let Some(stream) = self.stream(id)? {
                    self.tell(move |_| stream.on_trailers_ready())?;
                }
            }
            Event::Written(write) => self.finish(write, None)?,
        }
        Ok(None)
    }

    /// Whether the other side opened as many streams as it may.
    fn is_full(&self) -> bool {
        let most = self.protocol(|protocol| protocol.local.max_concurrent_streams);
        let is_full = self.state.streams.borrow().len() >= most as usize;
        if !is_full {
            self.state.rejected_count.set(0);
        }
        is_full
    }

    /// Counts a frame that isn't valid.
    fn is_too_invalid(&self) -> bool {
        let count = self.state.invalid_count.get();
        self.state.invalid_count.set(count + 1);
        count > self.state.most_invalid.get()
    }

    fn fail_with(&self, fault: Fault) -> Completion<()> {
        let error = errors::fault(fault)?;
        self.tell(move |session| session.destroy(error, None))
    }

    fn on_data(&self, id: u32, bytes: Vec<u8>) -> Completion<()> {
        let length = bytes.len();
        // The connection doesn't wait for the program, only the stream does.
        self.protocol(|protocol| protocol.consume_connection(length));
        let Some(stream) = self.stream(id)? else {
            return Ok(());
        };
        let own = stream.clone();
        self.tell(move |_| own.on_data(bytes))?;
        if stream.state.is_reading.get() {
            self.protocol(|protocol| protocol.consume_stream(id, length));
        } else {
            stream.state.unconsumed.update(|amount| amount + length);
        }
        let is_much = self.protocol(|protocol| {
            protocol.output.len() > MOST_WAITING || protocol.body(id).available > MOST_WAITING
        });
        if is_much {
            self.send()?;
        }
        Ok(())
    }

    fn on_stream_closed(&self, id: u32, code: u32) -> Completion<()> {
        let Some(stream) = self.stream(id)? else {
            return Ok(());
        };
        if code == 0 && self.protocol(|protocol| protocol.wants_write()) {
            // Its trailers may not be sent yet.
            let own = self.clone();
            later(move || {
                if own.state.is_over.get() {
                    return Ok(());
                }
                own.on_stream_closed(id, code)
            });
            return Ok(());
        }
        self.tell(move |_| stream.on_close(code))
    }
}

// Writing
impl Session {
    /// Sends what there is, unless something is being sent. Returns whether it could.
    fn send(&self) -> Completion<bool> {
        let state = &self.state;
        if state.is_sending.replace(true) {
            return Ok(false);
        }
        state.is_scheduled.set(false);
        state.depth.update(|depth| depth + 1);
        let result = self.send_all();
        state.depth.update(|depth| depth - 1);
        self.schedule();
        result?;
        Ok(true)
    }

    fn send_all(&self) -> Completion<()> {
        self.dispatch()?;
        while self.protocol(Protocol::send) {
            self.dispatch()?;
        }
        self.dispatch()?;
        let (output, writes) = self.protocol(|protocol| {
            (
                mem::take(&mut protocol.output),
                mem::take(&mut protocol.writes),
            )
        });
        let socket = &self.state.socket.get();
        if output.is_empty() || socket.is_undefined() || is!(socket, "destroyed") {
            return self.after_output(&writes, None);
        }
        self.write_output(socket, output, writes)
    }

    fn write_output(&self, socket: &Value, bytes: Vec<u8>, writes: Vec<u32>) -> Completion<()> {
        let state = &self.state;
        state.sent_count.update(|count| count + 1);
        state.is_writing.set(true);
        state.is_calling.set(true);
        *state.in_flight.borrow_mut() = writes;
        let done = state.on_sent.get();
        if state.is_direct.get() {
            call!(
                socket,
                "_write",
                buffer::create(bytes),
                Value::Undefined,
                done
            );
        } else {
            let mut pieces = pieces_of(&bytes);
            let last = pieces.pop().unwrap_or_default();
            call!(socket, "cork");
            for piece in pieces {
                call!(socket, "write", buffer::create(piece.to_vec()));
            }
            call!(socket, "write", buffer::create(last.to_vec()), done);
            call!(socket, "uncork");
        }
        state.is_calling.set(false);
        if state.is_writing.get() && !state.is_over.get() {
            self.stop_reading()?;
        }
        Ok(())
    }

    /// The socket took what it was given, or couldn't.
    fn on_sent(&self, error: &Value) -> Completion<()> {
        self.state.is_writing.set(false);
        let writes = self.state.in_flight.take();
        let error = js::to_boolean(error).then_some(error);
        if self.state.is_calling.get() {
            self.after_output(&writes, error)
        } else if self.state.is_direct.get() {
            self.at_loop(|| self.after_write(&writes, error))
        } else {
            self.after_write(&writes, error)
        }
    }

    fn after_output(&self, writes: &[u32], error: Option<&Value>) -> Completion<()> {
        let state = &self.state;
        state.is_sending.set(false);
        for write in writes {
            self.finish(*write, error)?;
        }
        let resets = state.resets.take();
        if !resets.is_empty() {
            self.send()?;
            for stream in resets {
                if let Some(stream) = Stream::of(&stream)? {
                    self.flush_reset(&stream);
                }
            }
        }
        if state.is_closing.get()
            && !state.is_over.get()
            && !self.has_pending()
            && !self.protocol(|protocol| protocol.wants_read())
        {
            self.tell(Self::maybe_destroy)?;
        }
        Ok(())
    }

    fn after_write(&self, writes: &[u32], error: Option<&Value>) -> Completion<()> {
        let state = &self.state;
        self.after_output(writes, error)?;
        if state.is_over.get() {
            return self.tell(Self::finish_ending);
        }
        if state.is_paused.get()
            && !state.is_writing.get()
            && self.protocol(|protocol| protocol.wants_read())
        {
            state.is_paused.set(false);
            self.start_reading()?;
        }
        if !state.input.borrow().is_empty() && !state.is_reading.get() {
            self.read()?;
        }
        self.schedule();
        Ok(())
    }

    /// Sends soon, after the program did what it does now.
    pub(super) fn schedule(&self) {
        let state = &self.state;
        if state.is_scheduled.get() || state.depth.get() > 0 || state.is_over.get() {
            return;
        }
        let has_more =
            self.protocol(|protocol| protocol.wants_write() || !protocol.events.is_empty());
        if !has_more {
            return;
        }
        state.is_scheduled.set(true);
        let own = self.clone();
        later(move || {
            if own.state.is_scheduled.replace(false) && !own.state.is_over.get() {
                own.send()?;
            }
            Ok(())
        });
    }

    fn finish(&self, write: u32, error: Option<&Value>) -> Completion<()> {
        let waiting = self.state.writes.borrow_mut().remove(&write);
        let Some(waiting) = waiting else {
            return Ok(());
        };
        let error = error.cloned();
        self.tell(move |_| match waiting {
            Waiting::Stream(stream) => match Stream::of(&stream)? {
                Some(stream) => stream.on_written(error),
                None => Ok(()),
            },
            Waiting::Function(callback) => {
                js::call(&callback, &Value::Undefined, &[error.unwrap_or_default()])?;
                Ok(())
            }
        })
    }

    pub(super) fn has_pending(&self) -> bool {
        self.state.is_writing.get() || self.protocol(|protocol| protocol.wants_write())
    }
}

// What the classes ask for
impl Session {
    /// Lets the protocol do something, and then sends what comes of it.
    pub(super) fn with<R: Default>(&self, action: impl FnOnce(&mut Protocol) -> R) -> R {
        let result = self.protocol(action);
        self.schedule();
        result
    }

    /// Gives a new stream a number for its request.
    pub(crate) fn request(
        &self,
        headers: Vec<Header>,
        is_empty: bool,
        has_trailers: bool,
    ) -> Result<u32, Fault> {
        let after = if is_empty { After::End } else { After::Body };
        let id = self.protocol(|protocol| {
            let id = protocol.request(headers, after);
            if let (Ok(id), true) = (id, has_trailers) {
                protocol.body(id).has_trailers = true;
            }
            Some(id)
        });
        let id = id.unwrap_or(Err(Fault::SessionClosing))?;
        self.schedule();
        Ok(id)
    }

    /// Sends settings. Returns whether it may.
    pub(super) fn ask_settings(&self, pairs: Vec<(u16, u32)>, callback: Value) -> bool {
        let state = &self.state;
        if state.settings.borrow().len() >= state.most_settings.get() {
            return false;
        }
        state.note(&callback);
        let mut asked = state.settings.borrow_mut();
        asked.push_back((callback, js::now()));
        drop(asked);
        self.with(|protocol| protocol.send_settings(pairs));
        true
    }

    pub(super) fn ask_ping(&self, payload: Option<[u8; 8]>, callback: &Value) -> Completion<bool> {
        let state = &self.state;
        if state.pings.borrow().len() >= state.most_pings.get() {
            cancel_ping(callback)?;
            return Ok(false);
        }
        let now = js::now();
        state.note(callback);
        state.pings.borrow_mut().push_back((callback.clone(), now));
        let payload = payload.unwrap_or_else(|| now.to_le_bytes());
        self.with(|protocol| protocol.send_ping(payload));
        Ok(true)
    }

    /// Ends the protocol, telling the other side why unless the connection is closed. The session
    /// is closed once nothing is being sent.
    pub(super) fn end(&self, code: u32, is_socket_closed: bool) -> Completion<()> {
        let state = &self.state;
        self.stop_reading()?;
        if !is_socket_closed {
            self.protocol(|protocol| protocol.terminate(code, ""));
            self.send()?;
        }
        state.is_over.set(true);
        state.is_finishing.set(true);
        if !state.is_writing.get() {
            let own = self.clone();
            later(move || own.finish_ending());
        }
        let own = self.clone();
        later(move || {
            for (callback, _) in own.state.pings.take() {
                cancel_ping(&callback)?;
            }
            Ok(())
        });
        Ok(())
    }

    fn finish_ending(&self) -> Completion<()> {
        let state = &self.state;
        if !state.is_finishing.replace(false) {
            return Ok(());
        }
        if state.is_direct.get() {
            net::consume_with(&state.socket.get(), Value::Null)?;
        }
        // Streams tell their writes that they won't be done before that.
        let own = self.clone();
        later(move || {
            let _old = own.state.protocol.take();
            Ok(())
        });
        self.finish_close()
    }
}

/// Tells a program that nobody will answer its ping.
pub(super) fn cancel_ping(callback: &Value) -> Completion<()> {
    let error = errors::ping_cancelled().into_value();
    js::call(callback, &Value::Undefined, &[error])?;
    Ok(())
}

// What streams ask for
impl Session {
    fn write(&self, id: u32, bytes: Vec<u8>, waiting: Waiting) {
        let state = &self.state;
        let write = state.last_write.get().wrapping_add(1);
        state.last_write.set(write);
        state.note(waiting.value());
        state.writes.borrow_mut().insert(write, waiting);
        self.with(|protocol| protocol.write(id, bytes, Some(write)));
    }

    fn reset(&self, stream: &Stream, id: u32, code: u32) -> Completion<()> {
        let is_within = self.state.depth.get() > 0;
        let has_more = !is_within || self.protocol(|protocol| protocol.body(id).available) > 0;
        // What waits is sent before it, for the protocol would forget it.
        if (is_within && code == CANCEL) || (has_more && !self.send()?) {
            self.state.note(&stream.object);
            self.state.resets.borrow_mut().push(stream.object.clone());
        } else {
            self.flush_reset(stream);
        }
        Ok(())
    }

    fn flush_reset(&self, stream: &Stream) {
        if let Some(id) = stream.open_id() {
            let code = stream.state.reset_code.get();
            self.with(|protocol| protocol.reset(id, code));
        }
    }

    /// Refuses a stream that the other side opens.
    pub(super) fn refuse(&self, id: u32, code: u32) {
        self.with(|protocol| protocol.reset(id, code));
        self.drop_body(id);
    }

    /// Forgets a stream that the program is done with.
    pub(super) fn forget(&self, stream: &Stream) {
        let Some(id) = stream.open_id() else {
            return;
        };
        let is_same = |it: &Value| js::is_strictly_equal(it, &stream.object);
        let is_waiting = self.state.resets.borrow().iter().any(is_same);
        if is_waiting {
            self.flush_reset(stream);
        }
        let _old = self.state.streams.borrow_mut().remove(&id);
        stream.state.is_open.set(false);
        self.drop_body(id);
    }

    fn drop_body(&self, id: u32) {
        let own = self.clone();
        later(move || {
            let writes = own.protocol(|protocol| protocol.drop_body(id));
            if writes.is_empty() {
                return Ok(());
            }
            let error = write_error("ECANCELED", -125)?;
            for write in writes {
                own.finish(write, Some(&error))?;
            }
            Ok(())
        });
    }
}

impl Stream {
    /// Its number, as long as the protocol knows of it.
    pub(super) fn open_id(&self) -> Option<u32> {
        self.state.id.get().filter(|_| self.state.is_open.get())
    }

    /// Its session and its number, as long as the protocol knows of it.
    fn opened(&self) -> Completion<Option<(Session, u32)>> {
        let Some(id) = self.open_id() else {
            return Ok(None);
        };
        Ok(self.session()?.map(|session| (session, id)))
    }

    /// The program takes what arrives, also what did already.
    pub(super) fn start_reading(&self) -> Completion<()> {
        let Some((session, id)) = self.opened()? else {
            return Ok(());
        };
        self.state.is_reading.set(true);
        let amount = self.state.unconsumed.take();
        if amount > 0 {
            session.with(|protocol| protocol.consume_stream(id, amount));
        }
        Ok(())
    }

    /// Sends the headers of a response.
    pub(crate) fn send_response(
        &self,
        headers: Vec<Header>,
        is_empty: bool,
        has_trailers: bool,
    ) -> Completion<()> {
        let Some((session, id)) = self.opened()? else {
            return Ok(());
        };
        let after = if is_empty || self.state.is_shut.get() {
            After::End
        } else {
            After::Body
        };
        session.with(|protocol| {
            if has_trailers {
                protocol.body(id).has_trailers = true;
            }
            protocol.send_headers(id, headers, after);
        });
        Ok(())
    }

    /// Sends headers before those of the response.
    pub(super) fn send_info(&self, headers: Vec<Header>) -> Completion<()> {
        if let Some((session, id)) = self.opened()? {
            session.with(|protocol| protocol.send_headers(id, headers, After::Headers));
        }
        Ok(())
    }

    pub(super) fn send_last(&self, headers: Vec<Header>) -> Completion<Result<(), Fault>> {
        let Some((session, id)) = self.opened()? else {
            return Ok(Ok(()));
        };
        let result = session.with(|protocol| {
            // Some browsers can't read empty trailers.
            if headers.is_empty() {
                return Some(protocol.send_end(id));
            }
            protocol.send_headers(id, headers, After::End);
            None
        });
        Ok(result.unwrap_or(Ok(())))
    }

    /// Writes bytes, and says how many, which are none if nothing can be written any more.
    pub(crate) fn write_bytes(&self, bytes: Vec<u8>, waiting: Waiting) -> Completion<f64> {
        let opened = self.opened()?.filter(|_| !self.state.is_shut.get());
        let Some((session, id)) = opened else {
            let error = write_error("EOF", -4095)?;
            match waiting {
                Waiting::Stream(_) => self.on_written(Some(error))?,
                Waiting::Function(callback) => {
                    js::call(&callback, &Value::Undefined, &[error])?;
                }
            }
            return Ok(0.0);
        };
        #[expect(clippy::cast_precision_loss, reason = "no chunk is that long")]
        let length = bytes.len() as f64;
        session.write(id, bytes, waiting);
        Ok(length)
    }

    /// Nothing more is written.
    pub(crate) fn shut_down(&self) -> Completion<()> {
        if let Some((session, id)) = self.opened()? {
            self.state.is_shut.set(true);
            session.with(|protocol| protocol.end_body(id));
        }
        Ok(())
    }

    pub(super) fn reset(&self, code: u32) -> Completion<()> {
        if let Some((session, id)) = self.opened()? {
            self.state.reset_code.set(code);
            session.reset(self, id, code)?;
        }
        Ok(())
    }

    /// The numbers of `http2stream.state` that change, once it has some.
    pub(super) fn numbers(&self) -> Completion<Option<Object>> {
        let Some((session, id)) = self.opened()? else {
            return Ok(None);
        };
        let numbers = session.protocol(|protocol| {
            let is_mine = id % 2 == protocol.next_id % 2;
            protocol.stream(id).map(|stream| {
                (
                    stream.number(is_mine),
                    stream.is_write_shut,
                    stream.is_read_shut,
                    stream.flow.local,
                )
            })
        });
        let (state, is_write_shut, is_read_shut, window) = numbers.unwrap_or((1, false, false, 0));
        Ok(Some(common::object([
            ("state", state.into()),
            ("weight", 16.into()),
            ("sumDependencyWeight", 0.into()),
            ("localClose", i32::from(is_write_shut).into()),
            ("remoteClose", i32::from(is_read_shut).into()),
            ("localWindowSize", window_size(window)),
        ])))
    }
}

#[expect(clippy::cast_precision_loss, reason = "windows are smaller")]
pub(super) fn window_size(size: i64) -> Value {
    (size as f64).into()
}

/// What to write to streams that aren't connections: one after another, so that what the other side
/// does about each frame comes before the next.
fn pieces_of(bytes: &[u8]) -> Vec<&[u8]> {
    let mut pieces = Vec::new();
    let mut rest = bytes;
    let mut take = |length: usize| {
        let (piece, more) = rest.split_at(length.min(rest.len()));
        rest = more;
        if !piece.is_empty() {
            pieces.push(piece);
        }
        rest
    };
    // No frame is so long that it starts with the `P` of what clients start with.
    let mut left = if bytes.first() == Some(&b'P') {
        take(PREFACE_LENGTH)
    } else {
        bytes
    };
    while let [high, middle, low, kind, ..] = *left {
        let length = u32::from_be_bytes([0, high, middle, low]) as usize;
        left = if kind == frame::DATA {
            take(frame::HEAD);
            take(length)
        } else {
            take(frame::HEAD + length)
        };
    }
    pieces
}
