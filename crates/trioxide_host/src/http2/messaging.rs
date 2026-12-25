//! What HTTP demands of the headers and the body of a request or a response (RFC 9113, 8).

use super::hpack::Header;

/// What is known about the message that a stream receives.
#[derive(Default)]
pub(super) struct Message {
    /// Whether values may begin and end with blanks.
    pub allows_blanks: bool,
    has: Fields,
    /// Whether an ordinary header was there, after which pseudo-headers can't come.
    is_past_pseudo: bool,
    is_connect: bool,
    is_head: bool,
    is_options: bool,
    is_http: bool,
    has_regular_path: bool,
    has_asterisk_path: bool,
    status: Option<u16>,
    awaits_final_response: bool,
    length: Option<u64>,
    received: u64,
}

#[derive(Default)]
struct Fields {
    authority: bool,
    host: bool,
    method: bool,
    path: bool,
    protocol: bool,
    scheme: bool,
    status: bool,
}

/// What to do with a header.
#[derive(Debug, PartialEq)]
pub(super) enum Verdict {
    Accept,
    /// It is as if it weren't there.
    Ignore,
    /// The message isn't valid.
    Refuse,
}

/// What a block of headers is.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Role {
    Request {
        allows_protocol: bool,
        is_pushed: bool,
    },
    Response,
}

impl Message {
    /// The message that answers a request which this side sends.
    pub fn answer_to(method: &[u8]) -> Self {
        Self {
            is_connect: method == b"CONNECT",
            is_head: method == b"HEAD",
            ..Self::default()
        }
    }

    pub fn awaits_final_response(&self) -> bool {
        self.awaits_final_response
    }

    /// Begins a block of headers.
    pub fn begin(&mut self) {
        self.is_past_pseudo = false;
    }

    pub fn header(&mut self, header: &Header, role: Role, is_trailer: bool) -> Verdict {
        let (name, value) = (&*header.name, &*header.value);
        let is_pseudo = name.first() == Some(&b':');
        if !is_valid_name(name) {
            // The bad names of some old servers do no harm.
            if is_pseudo || name.iter().any(u8::is_ascii_uppercase) {
                return Verdict::Refuse;
            }
            self.is_past_pseudo = true;
            return Verdict::Ignore;
        }
        let is_request = matches!(role, Role::Request { .. });
        let is_valid = match name {
            b":method" => !value.is_empty() && value.iter().all(|&byte| is_token(byte)),
            b":scheme" => is_scheme(value),
            b":authority" | b"host" if is_request => value.iter().all(|&byte| is_authority(byte)),
            b":path" => value.iter().all(|&byte| is_path(byte)),
            _ => is_valid_value(value, self.allows_blanks),
        };
        if !is_valid {
            if is_pseudo {
                return Verdict::Refuse;
            }
            self.is_past_pseudo = true;
            return Verdict::Ignore;
        }
        if is_pseudo && (is_trailer || self.is_past_pseudo) {
            return Verdict::Refuse;
        }
        let verdict = match role {
            Role::Request {
                allows_protocol,
                is_pushed,
            } => self.request_header(name, value, allows_protocol, is_pushed),
            Role::Response => self.response_header(name, value),
        };
        if !is_pseudo && verdict != Verdict::Refuse {
            self.is_past_pseudo = true;
        }
        verdict
    }

    fn request_header(
        &mut self,
        name: &[u8],
        value: &[u8],
        allows_protocol: bool,
        is_pushed: bool,
    ) -> Verdict {
        let has = &mut self.has;
        let is_first = match name {
            b":authority" => first(&mut has.authority, value),
            b":method" => {
                self.is_head = value == b"HEAD";
                self.is_options = value == b"OPTIONS";
                self.is_connect = value == b"CONNECT";
                first(&mut has.method, value) && !(self.is_connect && is_pushed)
            }
            b":path" => {
                self.has_regular_path = value.starts_with(b"/");
                self.has_asterisk_path = value == b"*";
                first(&mut has.path, value)
            }
            b":scheme" => {
                self.is_http =
                    value.eq_ignore_ascii_case(b"http") || value.eq_ignore_ascii_case(b"https");
                first(&mut has.scheme, value)
            }
            b":protocol" => allows_protocol && first(&mut has.protocol, value),
            b"host" => first(&mut has.host, value),
            b"content-length" => {
                let is_first = self.length.is_none();
                self.length = number(value);
                is_first && self.length.is_some()
            }
            _ => is_allowed(name, value),
        };
        if is_first {
            Verdict::Accept
        } else {
            Verdict::Refuse
        }
    }

    fn response_header(&mut self, name: &[u8], value: &[u8]) -> Verdict {
        let is_right = match name {
            b":status" => {
                self.status = number(value)
                    .filter(|_| value.len() == 3)
                    .and_then(|status| u16::try_from(status).ok());
                first(&mut self.has.status, value)
                    && self.status.is_some_and(|status| status != 101)
            }
            b"content-length" => match self.status {
                // Some servers send it where it isn't allowed. It says nothing then, though the
                // one of a 204 has to be 0.
                Some(204) => {
                    self.length = Some(0);
                    return if value == b"0" {
                        Verdict::Ignore
                    } else {
                        Verdict::Refuse
                    };
                }
                Some(100..200) => false,
                Some(200..300) if self.is_connect => return Verdict::Ignore,
                _ => {
                    let is_first = self.length.is_none();
                    self.length = number(value);
                    is_first && self.length.is_some()
                }
            },
            _ => is_allowed(name, value),
        };
        if is_right {
            Verdict::Accept
        } else {
            Verdict::Refuse
        }
    }

    /// Ends the headers of a request. Says whether they are complete.
    pub fn end_request(&mut self, is_pushed: bool) -> bool {
        let has = &self.has;
        if self.is_connect && !has.protocol {
            if has.scheme || has.path || !has.authority {
                return false;
            }
            self.length = None;
        } else {
            let is_path_right = !self.is_http
                || self.has_regular_path
                || (self.is_options && self.has_asterisk_path);
            if !(has.method && has.path && has.scheme)
                || !(has.authority || has.host)
                || (has.protocol && !(self.is_connect && has.authority))
                || !is_path_right
            {
                return false;
            }
        }
        if is_pushed {
            // What comes next is the response.
            *self = Self {
                is_connect: self.is_connect,
                is_head: self.is_head,
                allows_blanks: self.allows_blanks,
                ..Self::default()
            };
        }
        true
    }

    /// Ends the headers of a response. Says whether they are complete.
    pub fn end_response(&mut self) -> bool {
        let Some(status) = self.status.filter(|_| self.has.status) else {
            return false;
        };
        self.awaits_final_response = status < 200;
        if self.awaits_final_response {
            self.has.status = false;
            self.status = None;
            self.length = None;
        } else if self.is_head || matches!(status, 304 | 204) {
            self.length = Some(0);
        } else if self.is_connect {
            self.length = None;
        }
        true
    }

    /// Some of the body arrived. Says whether it may.
    pub fn data(&mut self, amount: usize) -> bool {
        self.received += amount as u64;
        !self.awaits_final_response && self.length.is_none_or(|length| self.received <= length)
    }

    /// The body ended. Says whether it was as long as the headers said.
    pub fn end(&self) -> bool {
        !self.awaits_final_response && self.length.is_none_or(|length| self.received == length)
    }
}

/// A pseudo-header is there once, with a value.
fn first(seen: &mut bool, value: &[u8]) -> bool {
    !std::mem::replace(seen, true) && value.iter().any(|byte| !matches!(byte, b' ' | b'\t'))
}

/// Headers about the connection mean nothing here.
fn is_allowed(name: &[u8], value: &[u8]) -> bool {
    match name {
        b"connection" | b"keep-alive" | b"proxy-connection" | b"transfer-encoding" | b"upgrade" => {
            false
        }
        b"te" => value.eq_ignore_ascii_case(b"trailers"),
        _ => name.first() != Some(&b':'),
    }
}

fn number(value: &[u8]) -> Option<u64> {
    if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let number: u64 = std::str::from_utf8(value).ok()?.parse().ok()?;
    i64::try_from(number).is_ok().then_some(number)
}

fn is_token(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

fn is_valid_name(name: &[u8]) -> bool {
    let name = name.strip_prefix(b":").unwrap_or(name);
    !name.is_empty()
        && name
            .iter()
            .all(|&byte| is_token(byte) && !byte.is_ascii_uppercase())
}

fn is_valid_value(value: &[u8], allows_blanks: bool) -> bool {
    let is_blank = |byte: Option<&u8>| !allows_blanks && matches!(byte, Some(b' ' | b'\t'));
    !is_blank(value.first())
        && !is_blank(value.last())
        && value
            .iter()
            .all(|&byte| byte == b'\t' || (byte >= b' ' && byte != 0x7f))
}

fn is_scheme(value: &[u8]) -> bool {
    value.first().is_some_and(u8::is_ascii_alphabetic)
        && value
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(byte))
}

fn is_authority(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!$%&'()*+,-.:;=@[]_~".contains(&byte)
}

fn is_path(byte: u8) -> bool {
    byte > b' ' && byte != 0x7f
}

#[cfg(test)]
mod tests {
    use super::*;

    const REQUEST: Role = Role::Request {
        allows_protocol: false,
        is_pushed: false,
    };

    fn read(role: Role, list: &[(&str, &str)]) -> (Message, Vec<Verdict>) {
        let mut message = Message::default();
        let verdicts = list.iter().map(|&(name, value)| {
            let header = Header {
                name: name.as_bytes().into(),
                value: value.as_bytes().into(),
                is_sensitive: false,
            };
            message.header(&header, role, false)
        });
        let verdicts = verdicts.collect();
        (message, verdicts)
    }

    const GET: [(&str, &str); 4] = [
        (":method", "GET"),
        (":scheme", "https"),
        (":path", "/"),
        (":authority", "example.org"),
    ];

    #[test]
    fn wants_whole_requests() {
        let (mut message, verdicts) = read(REQUEST, &GET);
        assert!(verdicts.iter().all(|verdict| *verdict == Verdict::Accept));
        assert!(message.end_request(false));
        for missing in 0..GET.len() {
            let mut list = GET.to_vec();
            list.remove(missing);
            assert!(!read(REQUEST, &list).0.end_request(false), "{list:?}");
        }
        let connect = [(":method", "CONNECT"), (":authority", "example.org:443")];
        assert!(read(REQUEST, &connect).0.end_request(false));
    }

    #[test]
    fn refuses_or_ignores_bad_headers() {
        for (header, verdict) in [
            (("a", "b"), Verdict::Accept),
            (("te", "trailers"), Verdict::Accept),
            (("te", "gzip"), Verdict::Refuse),
            (("connection", "close"), Verdict::Refuse),
            (("Upper", "b"), Verdict::Refuse),
            ((":unknown", "b"), Verdict::Refuse),
            ((":protocol", "websocket"), Verdict::Refuse),
            (("a b", "c"), Verdict::Ignore),
            (("a", "b\n"), Verdict::Ignore),
            (("content-length", "x"), Verdict::Refuse),
        ] {
            assert_eq!(read(REQUEST, &[header]).1, [verdict], "{header:?}");
        }
        // A pseudo-header twice, and one after others
        let twice = [(":method", "GET"), (":method", "GET")];
        assert_eq!(read(REQUEST, &twice).1[1], Verdict::Refuse);
        let late = [("a", "b"), (":method", "GET")];
        assert_eq!(read(REQUEST, &late).1[1], Verdict::Refuse);
    }

    #[test]
    fn counts_the_body() {
        let list = [(":status", "200"), ("content-length", "5")];
        let (mut message, _) = read(Role::Response, &list);
        assert!(message.end_response());
        assert!(message.data(3) && !message.end());
        assert!(message.data(2) && message.end());
        assert!(!message.data(1));
    }

    #[test]
    fn waits_for_the_final_response() {
        let (mut message, _) = read(Role::Response, &[(":status", "103"), ("link", "x")]);
        assert!(message.end_response() && message.awaits_final_response());
        assert!(!message.data(1) && !message.end());
        assert!(!read(Role::Response, &[("a", "b")]).0.end_response());
        assert_eq!(
            read(Role::Response, &[(":status", "101")]).1,
            [Verdict::Refuse]
        );
    }
}
