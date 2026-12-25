//! What arrives in a session.

use std::mem;

use super::{
    super::{
        frame::{self, Category, Fault, Frame, code},
        messaging::{Message, Role, Verdict},
        stream::{LARGEST_WINDOW, Priority, State},
    },
    Block, Event, Head, Input, LARGEST_HEADERS, LARGEST_ID, MOST_ACKS, MOST_CONTINUATIONS, Outcome,
    PREFACE, Session, setting,
};

impl Session {
    /// Reads until something happened that the program has to know, or nothing is left. Returns
    /// how much it read.
    pub fn receive(&mut self, input: &[u8]) -> Outcome<usize> {
        let mut rest = input;
        while self.events.is_empty() && !rest.is_empty() {
            // Nothing matters after an error.
            if self.is_ending {
                return Ok(input.len());
            }
            self.step(&mut rest)?;
        }
        Ok(input.len() - rest.len())
    }

    fn step(&mut self, rest: &mut &[u8]) -> Outcome {
        match self.input {
            Input::Preface(matched) => {
                let amount = rest.len().min(PREFACE.len() - matched);
                let (part, after) = rest.split_at(amount);
                if part != &PREFACE[matched..matched + amount] {
                    return Err(Fault::BadMagic);
                }
                *rest = after;
                self.input = if matched + amount == PREFACE.len() {
                    Input::Head
                } else {
                    Input::Preface(matched + amount)
                };
            }
            Input::Head => {
                let mut bytes = [0; frame::HEAD];
                if !self.gather(rest, frame::HEAD, |found| bytes.copy_from_slice(found)) {
                    return Ok(());
                }
                let [l0, l1, l2, kind, flags, id @ ..] = bytes;
                let head = Head {
                    length: u32::from_be_bytes([0, l0, l1, l2]) as usize,
                    kind,
                    flags,
                    id: u32::from_be_bytes(id) & LARGEST_ID,
                };
                self.begin(head)?;
            }
            Input::Payload(head) => {
                let is_whole = self.buffer.is_empty() && rest.len() >= head.length;
                if is_whole {
                    let (payload, after) = rest.split_at(head.length);
                    *rest = after;
                    self.input = Input::Head;
                    return self.finish(head, payload);
                }
                let amount = rest.len().min(head.length - self.buffer.len());
                let (part, after) = rest.split_at(amount);
                self.buffer.extend_from_slice(part);
                *rest = after;
                if self.buffer.len() == head.length {
                    let payload = mem::take(&mut self.buffer);
                    self.input = Input::Head;
                    return self.finish(head, &payload);
                }
            }
            Input::Padding(head) => {
                let padding = usize::from(rest[0]);
                *rest = &rest[1..];
                if !self.receive_window(head.id, 1) {
                    return Ok(());
                }
                self.consume(head.id, 1);
                let left = head.length - 1;
                if padding > left {
                    self.give_up(code::PROTOCOL, "DATA: invalid padding");
                    return Ok(());
                }
                let is_ignored = !self.streams.contains_key(&head.id);
                self.data(head, left, padding, is_ignored);
            }
            Input::Data {
                head,
                left,
                padding,
                is_ignored,
            } => {
                let amount = rest.len().min(left);
                let (part, after) = rest.split_at(amount);
                *rest = after;
                self.data_part(head, part, left, padding, is_ignored);
            }
        }
        Ok(())
    }

    /// Gathers bytes that may arrive in parts.
    fn gather(&mut self, rest: &mut &[u8], wanted: usize, found: impl FnOnce(&[u8])) -> bool {
        let amount = rest.len().min(wanted - self.buffer.len());
        let (part, after) = rest.split_at(amount);
        *rest = after;
        if self.buffer.is_empty() && amount == wanted {
            found(part);
            return true;
        }
        self.buffer.extend_from_slice(part);
        if self.buffer.len() < wanted {
            return false;
        }
        found(&self.buffer);
        self.buffer.clear();
        true
    }

    fn begin(&mut self, head: Head) -> Outcome {
        if head.length > self.local.max_frame_size as usize {
            self.give_up(code::FRAME_SIZE, "too large frame size");
            return Ok(());
        }
        let is_first = mem::replace(&mut self.is_first_frame, false);
        if is_first && (head.kind != frame::SETTINGS || head.has(frame::ACK)) {
            self.give_up(code::PROTOCOL, "SETTINGS expected");
            return Ok(());
        }
        if let Some(block) = &self.block {
            if head.kind != frame::CONTINUATION || head.id != block.head.id {
                self.give_up(
                    code::PROTOCOL,
                    "unexpected non-CONTINUATION frame or stream_id is invalid",
                );
                return Ok(());
            }
        } else if head.kind == frame::CONTINUATION {
            self.give_up(code::PROTOCOL, "CONTINUATION: unexpected");
            return Ok(());
        }
        if head.kind == frame::DATA {
            let Some(is_ignored) = self.admit_data(head.id) else {
                return Ok(());
            };
            if !head.has(frame::PADDED) {
                self.data(head, head.length, 0, is_ignored);
            } else if head.length == 0 {
                self.give_up(code::PROTOCOL, "DATA: insufficient padding space");
            } else {
                self.input = Input::Padding(head);
            }
            return Ok(());
        }
        let is_length_right = match head.kind {
            frame::PRIORITY => head.length == 5,
            frame::RESET | frame::WINDOW_UPDATE => head.length == 4,
            frame::SETTINGS => {
                head.length.is_multiple_of(6) && (head.length == 0 || !head.has(frame::ACK))
            }
            frame::PING => head.length == 8,
            frame::GO_AWAY => head.length >= 8,
            _ => true,
        };
        if !is_length_right {
            self.give_up(code::FRAME_SIZE, "");
            return Ok(());
        }
        if head.length == 0 {
            return self.finish(head, &[]);
        }
        self.input = Input::Payload(head);
        Ok(())
    }

    /// Handles a frame that is there as a whole.
    fn finish(&mut self, head: Head, payload: &[u8]) -> Outcome {
        self.input = Input::Head;
        match head.kind {
            frame::HEADERS | frame::PUSH_PROMISE => {
                if head.has(frame::END_HEADERS) {
                    self.headers(head, payload);
                } else {
                    self.block = Some(Block {
                        head,
                        payload: payload.to_vec(),
                        count: 0,
                    });
                }
            }
            frame::CONTINUATION => {
                let mut block = self.block.take().expect("checked at the start");
                block.payload.extend_from_slice(payload);
                block.count += 1;
                if head.has(frame::END_HEADERS) {
                    // The padding is that of the first frame, so it ends that frame's part.
                    self.headers(block.head, &block.payload);
                } else if block.count > MOST_CONTINUATIONS {
                    return Err(Fault::TooManyContinuations);
                } else {
                    self.block = Some(block);
                }
            }
            frame::RESET => self.reset_received(head.id, number(payload)),
            frame::SETTINGS => return self.settings(head, payload),
            frame::PING => return self.ping(head, payload),
            frame::GO_AWAY => self.go_away_received(head.id, payload),
            frame::WINDOW_UPDATE => self.window_update(head.id, number(payload) & LARGEST_ID),
            frame::ALTERNATIVE => self.alternative(head.id, payload),
            frame::ORIGIN => self.origin(head, payload),
            // Priorities of this kind are obsolete, and frames of extensions that this doesn't know
            // mean nothing.
            _ => {}
        }
        Ok(())
    }

    /// Says that a frame wasn't valid, and ends the session.
    fn refuse(&mut self, fault: Fault, reason: &str) {
        self.events.push_back(Event::Invalid(fault));
        self.terminate(fault.code(), reason);
    }

    /// Ends the session for something that Node only knows as an error of the protocol.
    fn give_up(&mut self, code: u32, reason: &str) {
        self.events.push_back(Event::Invalid(Fault::Protocol));
        self.terminate(code, reason);
    }

    /// Says that a frame wasn't valid, and resets its stream.
    fn refuse_stream(&mut self, id: u32, fault: Fault) {
        self.reset(id, fault.code());
        self.events.push_back(Event::Invalid(fault));
    }

    /// Whether data for a stream is ignored. `None` if it ends the session.
    fn admit_data(&mut self, id: u32) -> Option<bool> {
        let reason = if id == 0 {
            "DATA: stream_id == 0"
        } else if let Some(stream) = self.streams.get(&id) {
            if stream.is_read_shut {
                self.give_up(code::STREAM_CLOSED, "DATA: stream in half-closed(remote)");
                return None;
            }
            match stream.state {
                State::Closing => return Some(true),
                State::Reserved => "DATA: stream in reserved",
                State::Opening if self.is_mine(id) => "DATA: stream not opened",
                _ => return Some(false),
            }
        } else if self.is_idle(id) {
            "DATA: stream in idle"
        } else {
            return Some(true);
        };
        self.give_up(code::PROTOCOL, reason);
        None
    }

    fn data(&mut self, head: Head, left: usize, padding: usize, is_ignored: bool) {
        if left == 0 {
            self.data_end(head, is_ignored);
        } else {
            self.input = Input::Data {
                head,
                left,
                padding,
                is_ignored,
            };
        }
    }

    fn data_part(
        &mut self,
        head: Head,
        part: &[u8],
        left: usize,
        padding: usize,
        mut is_ignored: bool,
    ) {
        let content = &part[..part.len().min(left - padding)];
        if !self.receive_window(head.id, part.len()) {
            return;
        }
        let ignored = part.len() - if is_ignored { 0 } else { content.len() };
        if ignored > 0 {
            if is_ignored {
                self.consume_connection(ignored);
            } else {
                self.consume(head.id, ignored);
            }
        }
        if !is_ignored && !content.is_empty() {
            // The stream is gone if the program closed it, or the window wasn't kept.
            let stream = self.streams.get_mut(&head.id);
            let stream = stream.filter(|stream| stream.state != State::Closing);
            let is_gone = stream.is_none();
            if stream.is_some_and(|stream| stream.message.data(content.len())) {
                self.events.push_back(Event::Data {
                    id: head.id,
                    bytes: content.to_vec(),
                });
            } else {
                self.consume_connection(content.len());
                if !is_gone {
                    self.reset(head.id, code::PROTOCOL);
                }
                is_ignored = true;
            }
        }
        let left = left - part.len();
        if left == 0 {
            self.data_end(head, is_ignored);
        } else {
            self.input = Input::Data {
                head,
                left,
                padding: padding.min(left),
                is_ignored,
            };
        }
    }

    fn data_end(&mut self, head: Head, is_ignored: bool) {
        self.input = Input::Head;
        let ends = head.has(frame::END_STREAM);
        let Some(stream) = self.streams.get_mut(&head.id).filter(|_| !is_ignored) else {
            return;
        };
        if ends && !stream.message.end() {
            stream.is_read_shut = true;
            self.refuse_stream(head.id, Fault::InvalidMessage);
            return;
        }
        self.events.push_back(Event::DataEnd {
            id: head.id,
            is_empty: head.length == 0,
            ends,
        });
        if ends {
            self.shut_read(head.id);
        }
    }

    /// Counts data against both windows. Says whether the session goes on.
    fn receive_window(&mut self, id: u32, amount: usize) -> bool {
        if !self.flow.receive(amount) {
            self.give_up(code::FLOW_CONTROL, "");
            return false;
        }
        if let Some(stream) = self.streams.get_mut(&id)
            && !stream.is_read_shut
            && !stream.flow.receive(amount)
        {
            self.give_up(code::FLOW_CONTROL, "");
            return false;
        }
        true
    }

    fn headers(&mut self, head: Head, payload: &[u8]) {
        let is_promise = head.kind == frame::PUSH_PROMISE;
        let name = if is_promise {
            "PUSH_PROMISE"
        } else {
            "HEADERS"
        };
        let mut payload = payload;
        if head.has(frame::PADDED) {
            // The first frame's part may be followed by others.
            let Some(&padding) = payload.first() else {
                self.give_up(
                    code::PROTOCOL,
                    &format!("{name}: insufficient padding space"),
                );
                return;
            };
            let padding = usize::from(padding);
            if padding >= head.length {
                self.give_up(code::PROTOCOL, &format!("{name}: invalid padding"));
                return;
            }
            let end = head.length - padding;
            let (first, more) = (&payload[1..end], &payload[head.length..]);
            if more.is_empty() {
                payload = first;
            } else {
                let whole = [first, more].concat();
                let head = Head {
                    flags: head.flags & !frame::PADDED,
                    length: end - 1,
                    ..head
                };
                self.headers(head, &whole);
                return;
            }
        }
        let has_priority = !is_promise && head.has(frame::HAS_PRIORITY);
        let extra = if has_priority {
            5
        } else if is_promise {
            4
        } else {
            0
        };
        let Some((extra, block)) = payload.split_at_checked(extra) else {
            self.give_up(code::PROTOCOL, &format!("{name}: could not unpack"));
            return;
        };
        if is_promise {
            let promised = number(extra) & LARGEST_ID;
            if let Some(is_ignored) = self.admit_promise(head.id, promised) {
                let subject = (!is_ignored).then_some(promised);
                self.block(head, Category::Request, subject, block);
            }
            return;
        }
        let depends_on_itself = has_priority && number(&extra[..4]) & LARGEST_ID == head.id;
        if let Some((category, is_ignored)) = self.admit_headers(head.id, depends_on_itself) {
            self.block(head, category, (!is_ignored).then_some(head.id), block);
        }
    }

    /// What headers for a stream are, and whether they are ignored. `None` if they end the
    /// session.
    fn admit_headers(&mut self, id: u32, depends_on_itself: bool) -> Option<(Category, bool)> {
        if id == 0 {
            self.refuse(Fault::Protocol, "request HEADERS: stream_id == 0");
            return None;
        }
        let is_mine = self.is_mine(id);
        let Some(stream) = self.streams.get_mut(&id) else {
            return self
                .admit_request(id, depends_on_itself)
                .map(|is_ignored| (Category::Request, is_ignored));
        };
        let (state, is_shut) = (stream.state, stream.is_read_shut);
        if is_mine && state == State::Opening {
            if is_shut {
                self.refuse(Fault::StreamClosed, "response HEADERS: stream closed");
                return None;
            }
            stream.state = State::Opened;
            return Some((Category::Response, false));
        }
        if state == State::Reserved {
            if self.is_server {
                let reason = "HEADERS: no HEADERS allowed from client in reserved state";
                self.refuse(Fault::Protocol, reason);
                return None;
            }
            return self
                .admit_push_response(id)
                .map(|is_ignored| (Category::PushResponse, is_ignored));
        }
        if is_shut {
            self.refuse(Fault::StreamClosed, "HEADERS: stream closed");
            return None;
        }
        Some((Category::Headers, state == State::Closing))
    }

    fn admit_request(&mut self, id: u32, depends_on_itself: bool) -> Option<bool> {
        if !self.is_server {
            // Clients get no requests.
            if self.is_idle(id) {
                self.refuse(Fault::Protocol, "request HEADERS: client received request");
                return None;
            }
            return Some(true);
        }
        if self.is_mine(id) {
            self.refuse(Fault::Protocol, "request HEADERS: invalid stream_id");
            return None;
        }
        if id <= self.last_received {
            return Some(true);
        }
        self.last_received = id;
        if self.incoming_count >= self.local.max_concurrent_streams {
            let reason = "request HEADERS: max concurrent streams exceeded";
            self.refuse(Fault::Protocol, reason);
            return None;
        }
        if self.is_ending || self.sent_go_away {
            return Some(true);
        }
        if depends_on_itself {
            self.give_up(code::PROTOCOL, "request HEADERS: depend on itself");
            return None;
        }
        if self.incoming_count >= self.pending_concurrency {
            self.refuse_stream(id, Fault::RefusedStream);
            return Some(true);
        }
        self.open(id, State::Opening, Message::default());
        self.last_processed = id;
        Some(false)
    }

    fn admit_push_response(&mut self, id: u32) -> Option<bool> {
        if self.incoming_count >= self.local.max_concurrent_streams {
            let reason = "push response HEADERS: max concurrent streams exceeded";
            self.refuse(Fault::Protocol, reason);
            return None;
        }
        if self.is_ending || self.sent_go_away {
            return Some(true);
        }
        if self.incoming_count >= self.pending_concurrency {
            self.refuse_stream(id, Fault::RefusedStream);
            return Some(true);
        }
        self.reserved_count -= 1;
        self.incoming_count += 1;
        let stream = self.streams.get_mut(&id).expect("it is reserved");
        stream.state = State::Opened;
        stream.is_counted = true;
        Some(false)
    }

    fn admit_promise(&mut self, id: u32, promised: u32) -> Option<bool> {
        let reason = if id == 0 {
            "PUSH_PROMISE: stream_id == 0"
        } else if self.is_server || self.local.enable_push == 0 {
            "PUSH_PROMISE: push disabled"
        } else if !self.is_mine(id) {
            "PUSH_PROMISE: invalid stream_id"
        } else if self.is_ending || self.sent_go_away {
            return Some(true);
        } else if promised == 0 || self.is_mine(promised) || promised <= self.last_received {
            "PUSH_PROMISE: invalid promised_stream_id"
        } else if self.is_idle(id) {
            "PUSH_PROMISE: stream in idle"
        } else {
            ""
        };
        if !reason.is_empty() {
            self.refuse(Fault::Protocol, reason);
            return None;
        }
        self.last_received = promised;
        let stream = self.streams.get(&id);
        if stream.is_some_and(|stream| stream.is_read_shut) {
            self.refuse(Fault::StreamClosed, "PUSH_PROMISE: stream closed");
            return None;
        }
        if stream.is_none_or(|stream| stream.state == State::Closing)
            || self.reserved_count >= self.options.max_reserved_streams
        {
            self.reset(promised, code::CANCEL);
            return Some(true);
        }
        self.open(promised, State::Reserved, Message::default());
        self.last_processed = promised;
        Some(false)
    }

    /// Reads a block of headers. It has to be read even if no stream wants it, as it changes the
    /// table.
    fn block(&mut self, head: Head, category: Category, subject: Option<u32>, block: &[u8]) {
        let is_promise = head.kind == frame::PUSH_PROMISE;
        let mut stream = subject.and_then(|id| self.streams.get_mut(&id));
        let is_request = category == Category::Request;
        let role = if is_request || self.is_server {
            Role::Request {
                allows_protocol: self.is_server && self.pending_connect_protocol,
                is_pushed: is_promise,
            }
        } else {
            Role::Response
        };
        // Whether these come after the body.
        let is_trailer = category == Category::Headers
            && stream
                .as_ref()
                .is_some_and(|stream| !stream.message.awaits_final_response());
        let mut headers = Vec::new();
        let mut size = 0;
        let mut priority = None;
        let mut failure = None;
        if let Some(stream) = &mut stream {
            stream.message.begin();
        }
        let decoded = self.decoder.decode(block, |header| {
            let Some(stream) = stream.as_mut().filter(|_| failure.is_none()) else {
                return;
            };
            match stream.message.header(&header, role, is_trailer) {
                Verdict::Refuse => failure = Some(Some(Fault::InvalidHeader)),
                Verdict::Ignore => {}
                Verdict::Accept => {
                    size += header.size();
                    if headers.len() == self.options.max_header_pairs || size > LARGEST_HEADERS {
                        failure = Some(None);
                        return;
                    }
                    if &*header.name == b"priority" {
                        priority = Priority::parse(&header.value);
                    }
                    headers.push(header);
                }
            }
        });
        if decoded.is_err() {
            self.give_up(code::COMPRESSION, "");
            return;
        }
        let (Some(id), Some(stream)) = (subject, stream) else {
            return;
        };
        let ends = !is_promise && head.has(frame::END_STREAM);
        if failure.is_none() {
            let is_complete = match (category, is_trailer) {
                (Category::Request, _) => stream.message.end_request(is_promise),
                (_, true) => ends,
                _ => stream.message.end_response(),
            };
            if !is_complete || (ends && !stream.message.end()) {
                failure = Some(Some(Fault::InvalidMessage));
            }
        }
        if let Some(failure) = failure {
            stream.is_read_shut |= ends;
            if let Some(fault) = failure {
                self.refuse_stream(id, fault);
            } else {
                self.reset(id, code::ENHANCE_YOUR_CALM);
            }
            return;
        }
        if let Some(priority) = priority.filter(|_| self.is_server && is_request) {
            stream.priority = priority;
        }
        self.events.push_back(Event::Headers {
            id,
            category,
            flags: head.flags,
            headers,
        });
        if ends {
            self.shut_read(id);
        }
    }

    fn reset_received(&mut self, id: u32, code: u32) {
        if id == 0 {
            self.refuse(Fault::Protocol, "RST_STREAM: stream_id == 0");
            return;
        }
        if !self.streams.contains_key(&id) && self.is_idle(id) {
            self.refuse(Fault::Protocol, "RST_STREAM: stream in idle");
            return;
        }
        self.close(id, code);
        if self.is_server && !self.resets.take() && !self.is_ending {
            self.go_away(self.last_received, code::INTERNAL, Vec::new(), true);
        }
    }

    fn settings(&mut self, head: Head, payload: &[u8]) -> Outcome {
        if head.id != 0 {
            self.refuse(Fault::Protocol, "SETTINGS: stream_id != 0");
            return Ok(());
        }
        if head.has(frame::ACK) {
            let Some(settings) = self.unacknowledged.pop_front() else {
                self.refuse(Fault::Protocol, "SETTINGS: unexpected ACK");
                return Ok(());
            };
            self.apply_local(&settings);
            self.events.push_back(Event::Settings { is_ack: true });
            return Ok(());
        }
        let entries = payload.as_chunks::<6>().0;
        if entries.len() > self.options.max_settings {
            self.give_up(
                code::ENHANCE_YOUR_CALM,
                "SETTINGS: too many setting entries",
            );
            return Ok(());
        }
        if !mem::replace(&mut self.has_remote_settings, true) {
            self.remote.max_concurrent_streams = u32::MAX;
        }
        for &[i0, i1, v0, v1, v2, v3] in entries {
            let id = u16::from_be_bytes([i0, i1]);
            let value = u32::from_be_bytes([v0, v1, v2, v3]);
            if let Err((fault, reason)) = self.apply_remote(id, value) {
                self.refuse(fault, reason);
                return Ok(());
            }
        }
        self.acknowledge(Frame::SettingsAck)?;
        self.events.push_back(Event::Settings { is_ack: false });
        Ok(())
    }

    fn acknowledge(&mut self, frame: Frame) -> Outcome {
        if self.is_ending {
            return Ok(());
        }
        if self.urgent.len() >= MOST_ACKS {
            return Err(Fault::Flooded);
        }
        self.urgent.push_back(frame);
        Ok(())
    }

    fn apply_remote(&mut self, id: u16, value: u32) -> Result<(), (Fault, &'static str)> {
        let protocol = |reason| Err((Fault::Protocol, reason));
        match id {
            setting::HEADER_TABLE_SIZE => self.encoder.resize(value as usize),
            setting::ENABLE_PUSH if value > 1 => {
                return protocol("SETTINGS: invalid SETTINGS_ENBLE_PUSH");
            }
            setting::ENABLE_PUSH if !self.is_server && value != 0 => {
                return protocol("SETTINGS: server attempted to enable push");
            }
            setting::INITIAL_WINDOW_SIZE => {
                if i64::from(value) > LARGEST_WINDOW {
                    let reason = "SETTINGS: too large SETTINGS_INITIAL_WINDOW_SIZE";
                    return Err((Fault::FlowControl, reason));
                }
                let change = i64::from(value) - i64::from(self.remote.initial_window_size);
                let mut grown = Vec::new();
                for (&id, stream) in &mut self.streams {
                    stream.flow.send += change;
                    if stream.flow.send > LARGEST_WINDOW {
                        return Err((Fault::FlowControl, ""));
                    }
                    if stream.flow.send > 0 {
                        grown.push(id);
                    }
                }
                self.remote.initial_window_size = value;
                grown.sort_unstable();
                for id in grown {
                    self.unblock(id);
                }
            }
            setting::MAX_FRAME_SIZE if !(1 << 14..1 << 24).contains(&value) => {
                return protocol("SETTINGS: invalid SETTINGS_MAX_FRAME_SIZE");
            }
            setting::ENABLE_CONNECT_PROTOCOL => {
                if value > 1 {
                    return protocol("SETTINGS: invalid SETTINGS_ENABLE_CONNECT_PROTOCOL");
                }
                if !self.is_server && self.remote.enable_connect_protocol == 1 && value == 0 {
                    return protocol(
                        "SETTINGS: server attempted to disable SETTINGS_ENABLE_CONNECT_PROTOCOL",
                    );
                }
            }
            _ => {}
        }
        self.remote.set(id, value);
        Ok(())
    }

    /// This side's settings count once the other side knows them.
    fn apply_local(&mut self, settings: &[(u16, u32)]) {
        for &(id, value) in settings {
            if id == setting::HEADER_TABLE_SIZE {
                self.decoder.resize(value as usize);
            } else if id == setting::INITIAL_WINDOW_SIZE {
                let change = i64::from(value) - i64::from(self.local.initial_window_size);
                for stream in self.streams.values_mut() {
                    stream.flow.local += change;
                }
            }
            self.local.set(id, value);
        }
        if self.unacknowledged.is_empty() {
            self.pending_concurrency = u32::MAX;
        }
    }

    fn ping(&mut self, head: Head, payload: &[u8]) -> Outcome {
        if head.id != 0 {
            self.refuse(Fault::Protocol, "PING: stream_id != 0");
            return Ok(());
        }
        let is_ack = head.has(frame::ACK);
        let payload = payload.try_into().expect("the length was checked");
        if !is_ack {
            self.acknowledge(Frame::Ping {
                is_ack: true,
                payload,
            })?;
        }
        self.events.push_back(Event::Ping { is_ack, payload });
        Ok(())
    }

    fn go_away_received(&mut self, id: u32, payload: &[u8]) {
        if id != 0 {
            self.refuse(Fault::Protocol, "GOAWAY: stream_id != 0");
            return;
        }
        let last = number(&payload[..4]) & LARGEST_ID;
        if (last != 0 && !self.is_mine(last)) || self.remote_last < last {
            self.refuse(Fault::Protocol, "GOAWAY: invalid last_stream_id");
            return;
        }
        self.received_go_away = true;
        self.remote_last = last;
        self.events.push_back(Event::GoAway {
            last,
            code: number(&payload[4..8]),
            data: payload[8..].to_vec(),
        });
        self.close_after(last, true);
    }

    fn window_update(&mut self, id: u32, increment: u32) {
        if id == 0 {
            if increment == 0 {
                let reason = "WINDOW_UPDATE: window_size_increment == 0";
                self.refuse(Fault::Protocol, reason);
            } else if self.flow.send + i64::from(increment) > LARGEST_WINDOW {
                self.refuse(Fault::FlowControl, "");
            } else {
                self.flow.send += i64::from(increment);
            }
            return;
        }
        let is_mine = self.is_mine(id);
        let Some(stream) = self.streams.get_mut(&id) else {
            if self.is_idle(id) {
                self.refuse(Fault::Protocol, "WINDOW_UPDATE to idle stream");
            }
            return;
        };
        if stream.state == State::Reserved && !is_mine {
            self.refuse(Fault::Protocol, "WINDOW_UPADATE to reserved stream");
        } else if increment == 0 {
            let reason = "WINDOW_UPDATE: window_size_increment == 0";
            self.refuse(Fault::Protocol, reason);
        } else if stream.flow.send + i64::from(increment) > LARGEST_WINDOW {
            self.refuse(Fault::FlowControl, "WINDOW_UPDATE: window size overflow");
        } else {
            stream.flow.send += i64::from(increment);
            if stream.flow.send > 0 {
                self.unblock(id);
            }
        }
    }

    fn alternative(&mut self, id: u32, payload: &[u8]) {
        let Some((&length, rest)) = payload.split_first_chunk::<2>() else {
            return;
        };
        let length = usize::from(u16::from_be_bytes(length));
        let Some((origin, value)) = rest.split_at_checked(length) else {
            return;
        };
        // Only servers offer others, for an origin or a stream.
        if self.is_server
            || value.is_empty()
            || origin.is_empty() == (id == 0)
            || (id != 0 && !self.streams.contains_key(&id))
        {
            return;
        }
        self.events.push_back(Event::Alternative {
            id,
            origin: origin.to_vec(),
            value: value.to_vec(),
        });
    }

    fn origin(&mut self, head: Head, mut payload: &[u8]) {
        if self.is_server || head.id != 0 || head.flags & 0xf0 != 0 {
            return;
        }
        let mut origins = Vec::new();
        while let Some((&length, rest)) = payload.split_first_chunk::<2>() {
            let length = usize::from(u16::from_be_bytes(length));
            let Some((origin, after)) = rest.split_at_checked(length) else {
                self.give_up(code::FRAME_SIZE, "");
                return;
            };
            if !origin.is_empty() {
                origins.push(origin.to_vec());
            }
            payload = after;
        }
        self.events.push_back(Event::Origin(origins));
    }
}

/// The number that a frame begins with.
fn number(payload: &[u8]) -> u32 {
    payload
        .first_chunk()
        .map_or(0, |bytes| u32::from_be_bytes(*bytes))
}
