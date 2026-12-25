//! What a session sends.

use super::{
    super::{
        frame::{self, After, Fault, Frame, code},
        hpack::Header,
        messaging::Message,
        stream::State,
    },
    Event, Outcome, Padding, Session,
};

impl Session {
    /// Adds the next frame to the output. Says whether there may be more.
    pub fn send(&mut self) -> bool {
        if self.has_ended {
            return false;
        }
        let frame = self
            .urgent
            .pop_front()
            .or_else(|| self.regular.pop_front())
            .or_else(|| {
                if self.is_full() {
                    None
                } else {
                    self.openings.pop_front()
                }
            });
        if let Some(frame) = frame {
            self.send_frame(frame);
            return true;
        }
        if self.flow.send <= 0 {
            return false;
        }
        let Some(id) = self.schedule.next() else {
            return false;
        };
        self.send_data(id);
        true
    }

    fn send_frame(&mut self, frame: Frame) {
        // A session that ends doesn't send these any more.
        let is_dropped = self.is_ending
            && matches!(
                frame,
                Frame::Reset { .. }
                    | Frame::Settings(_)
                    | Frame::SettingsAck
                    | Frame::Ping { .. }
                    | Frame::Alternative { .. }
                    | Frame::Origin(_)
            );
        if is_dropped {
            return;
        }
        let out = &mut self.output;
        match frame {
            Frame::Headers {
                id,
                is_request,
                headers,
                after,
            } => {
                if let Err(fault) = self.write_headers(id, is_request, &headers, after) {
                    self.events.push_back(Event::NotSent {
                        id,
                        kind: frame::HEADERS,
                        fault,
                    });
                    if is_request {
                        self.events.push_back(Event::StreamClosed {
                            id,
                            code: code::INTERNAL,
                        });
                    }
                }
            }
            Frame::Reset { id, code } => {
                frame::head(out, 4, frame::RESET, 0, id);
                out.extend_from_slice(&code.to_be_bytes());
                self.close(id, code);
            }
            Frame::Settings(settings) => {
                frame::head(out, settings.len() * 6, frame::SETTINGS, 0, 0);
                frame::write_settings(&settings, out);
            }
            Frame::SettingsAck => frame::head(out, 0, frame::SETTINGS, frame::ACK, 0),
            Frame::PushPromise {
                id,
                promised,
                headers,
            } => {
                if let Err(fault) = self.write_promise(id, promised, &headers) {
                    self.events.push_back(Event::NotSent {
                        id,
                        kind: frame::PUSH_PROMISE,
                        fault,
                    });
                    self.close(promised, code::INTERNAL);
                }
            }
            Frame::Ping { is_ack, payload } => {
                let flags = if is_ack { frame::ACK } else { 0 };
                frame::head(out, 8, frame::PING, flags, 0);
                out.extend_from_slice(&payload);
            }
            Frame::GoAway {
                last,
                code,
                data,
                is_final,
            } => {
                let last = last.min(self.local_last);
                self.local_last = last;
                frame::head(out, 8 + data.len(), frame::GO_AWAY, 0, 0);
                out.extend_from_slice(&last.to_be_bytes());
                out.extend_from_slice(&code.to_be_bytes());
                out.extend_from_slice(&data);
                self.sent_go_away = true;
                self.has_ended |= is_final;
                self.close_after(last, false);
            }
            Frame::WindowUpdate { id, increment } => self.write_window_update(id, increment),
            Frame::Alternative { id, origin, value } => {
                if id != 0 && !self.streams.contains_key(&id) {
                    return;
                }
                let length = 2 + origin.len() + value.len();
                frame::head(out, length, frame::ALTERNATIVE, 0, id);
                write_length(origin.len(), out);
                out.extend_from_slice(&origin);
                out.extend_from_slice(&value);
            }
            Frame::Origin(origins) => {
                let length = origins.iter().map(|origin| origin.len() + 2).sum();
                frame::head(out, length, frame::ORIGIN, 0, 0);
                for origin in &origins {
                    write_length(origin.len(), out);
                    out.extend_from_slice(origin);
                }
            }
        }
    }

    fn write_window_update(&mut self, id: u32, increment: u32) {
        let flow = if id == 0 {
            &mut self.flow
        } else {
            let stream = self.streams.get_mut(&id);
            let Some(stream) = stream.filter(|stream| stream.state != State::Closing) else {
                return;
            };
            // Nothing arrives any more.
            if stream.is_read_shut {
                return;
            }
            &mut stream.flow
        };
        flow.is_updating = false;
        frame::head(&mut self.output, 4, frame::WINDOW_UPDATE, 0, id);
        self.output.extend_from_slice(&increment.to_be_bytes());
        // More may have been used in the meantime.
        if id == 0 {
            self.consume_connection(0);
        } else {
            self.consume_stream(id, 0);
        }
    }

    /// Whether headers may be sent now.
    fn check_headers(&self, id: u32, is_request: bool) -> Outcome {
        if is_request {
            return if self.received_go_away {
                Err(Fault::StartNotAllowed)
            } else if self.is_ending {
                Err(Fault::SessionClosing)
            } else {
                Ok(())
            };
        }
        let stream = self.streams.get(&id).ok_or(Fault::StreamClosed)?;
        if self.is_ending {
            Err(Fault::SessionClosing)
        } else if stream.is_write_shut {
            Err(Fault::StreamShut)
        } else if stream.state == State::Closing {
            Err(Fault::StreamClosing)
        } else {
            Ok(())
        }
    }

    /// A block of headers, in the compressed form.
    fn encode(&mut self, headers: &[Header]) -> Outcome<Vec<u8>> {
        let bound: usize = headers
            .iter()
            .map(|header| header.name.len() + header.value.len() + 12)
            .sum();
        if bound + 12 > self.options.max_send_header_block_length {
            return Err(Fault::FrameSize);
        }
        let mut block = Vec::with_capacity(bound);
        self.encoder.encode(headers, &mut block);
        Ok(block)
    }

    fn write_headers(
        &mut self,
        id: u32,
        is_request: bool,
        headers: &[Header],
        after: After,
    ) -> Outcome {
        self.check_headers(id, is_request)?;
        let block = self.encode(headers)?;
        if is_request {
            let method = headers.iter().find(|header| &*header.name == b":method");
            let message = Message::answer_to(method.map_or(b"GET", |header| &*header.value));
            self.open(id, State::Opening, message);
        }
        let ends = after == After::End;
        let flags = if ends { frame::END_STREAM } else { 0 };
        self.write_block(frame::HEADERS, flags, id, &[], &block);
        let stream = self.streams.get_mut(&id).expect("it was checked");
        if stream.state == State::Reserved {
            stream.is_counted = true;
            self.outgoing_count += 1;
        }
        if !is_request {
            stream.state = State::Opened;
        }
        match after {
            After::End => self.shut_write(id),
            After::Body => self.attach(id),
            After::Headers => {}
        }
        Ok(())
    }

    fn write_promise(&mut self, id: u32, promised: u32, headers: &[Header]) -> Outcome {
        self.check_headers(id, false)?;
        if self.remote.enable_push == 0 {
            return Err(Fault::PushDisabled);
        }
        if self.received_go_away {
            return Err(Fault::StartNotAllowed);
        }
        let block = self.encode(headers)?;
        let promised = promised.to_be_bytes();
        self.write_block(frame::PUSH_PROMISE, 0, id, &promised, &block);
        Ok(())
    }

    /// Writes a block of headers in as many frames as it takes.
    fn write_block(&mut self, kind: u8, flags: u8, id: u32, extra: &[u8], block: &[u8]) {
        let amount = block.len().min(frame::LONGEST - extra.len());
        let (first, mut rest) = block.split_at(amount);
        let length = extra.len() + first.len();
        let padding = if rest.is_empty() {
            self.padding(length, frame::LONGEST)
        } else {
            0
        };
        let end = |rest: &[u8]| {
            if rest.is_empty() {
                frame::END_HEADERS
            } else {
                0
            }
        };
        let out = &mut self.output;
        begin_padded(out, length, padding, kind, flags | end(rest), id);
        out.extend_from_slice(extra);
        out.extend_from_slice(first);
        end_padded(out, padding);
        while !rest.is_empty() {
            let (part, after) = rest.split_at(rest.len().min(frame::LONGEST));
            rest = after;
            frame::head(out, part.len(), frame::CONTINUATION, end(rest), id);
            out.extend_from_slice(part);
        }
    }

    /// How much longer to make a frame.
    fn padding(&self, length: usize, most: usize) -> usize {
        let most = most.min(length + 256);
        let padded = match self.options.padding {
            Padding::None => length,
            Padding::Aligned => match (length + frame::HEAD) % 8 {
                0 => length,
                over => most.min(length + 8 - over),
            },
            Padding::Most => most,
        };
        padded - length
    }

    fn send_data(&mut self, id: u32) {
        let (Some(stream), Some(body)) = (self.streams.get_mut(&id), self.bodies.get_mut(&id))
        else {
            self.schedule.remove(id);
            return;
        };
        if stream.is_write_shut || stream.state == State::Closing {
            self.schedule.remove(id);
            body.is_attached = false;
            return;
        }
        if stream.flow.send <= 0 {
            body.is_blocked = true;
            self.schedule.remove(id);
            return;
        }
        // Writes of nothing are done when it is their turn.
        while body.position == 0
            && let Some(chunk) = body.chunks.front()
            && chunk.bytes.is_empty()
        {
            self.events.extend(chunk.write.map(Event::Written));
            body.chunks.pop_front();
        }
        if body.available == 0 && !body.is_ended {
            self.schedule.remove(id);
            return;
        }
        if body.available == 0 && body.has_trailers {
            body.is_attached = false;
            self.schedule.remove(id);
            self.events.push_back(Event::WantsTrailers(id));
            return;
        }
        let window = self.flow.send.min(stream.flow.send);
        let most = usize::try_from(window)
            .unwrap_or(usize::MAX)
            .min(frame::LONGEST);
        let amount = body.available.min(most);
        let is_done = body.is_ended && amount == body.available;
        let ends = is_done && !body.has_trailers;
        let priority = stream.priority;
        let padding = self.padding(amount, most);
        let flags = if ends { frame::END_STREAM } else { 0 };
        let body = self.bodies.get_mut(&id).expect("it was there");
        let start = self.output.len();
        begin_padded(&mut self.output, amount, padding, frame::DATA, flags, id);
        body.take(amount, &mut self.output, &mut self.writes);
        end_padded(&mut self.output, padding);
        let sent = self.output.len() - start - frame::HEAD;
        let used = i64::try_from(sent).expect("no frame is that long");
        self.flow.send -= used;
        let stream = self.streams.get_mut(&id).expect("it was there");
        stream.flow.send -= used;
        if is_done {
            body.is_attached = false;
            self.schedule.remove(id);
            if ends {
                self.shut_write(id);
            } else {
                self.events.push_back(Event::WantsTrailers(id));
            }
        } else {
            self.schedule.rotate(id, priority, sent);
        }
    }
}

/// Starts a frame. Padding has its length before the content.
fn begin_padded(out: &mut Vec<u8>, length: usize, padding: usize, kind: u8, flags: u8, id: u32) {
    let flags = flags | if padding > 0 { frame::PADDED } else { 0 };
    frame::head(out, length + padding, kind, flags, id);
    if padding > 0 {
        out.push(u8::try_from(padding - 1).expect("at most 256"));
    }
}

fn end_padded(out: &mut Vec<u8>, padding: usize) {
    out.extend(std::iter::repeat_n(0, padding.saturating_sub(1)));
}

fn write_length(length: usize, out: &mut Vec<u8>) {
    let length = u16::try_from(length).expect("the program checks it");
    out.extend_from_slice(&length.to_be_bytes());
}
