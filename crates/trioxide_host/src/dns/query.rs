//! Asking name servers, as RFC 1035 has it.

use std::{
    fmt::Write as _,
    io::{self, ErrorKind},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::Duration,
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpSocket, UdpSocket},
    time::timeout,
};

/// The type of a query for records of all types.
pub(super) const ANY: u16 = 255;

/// A record of a name.
pub(super) struct Record {
    pub kind: u16,
    /// How long it's valid, in seconds.
    pub ttl: u32,
    pub data: Data,
}

/// What a record says.
pub(super) enum Data {
    Address(IpAddr),
    /// Of an NS, CNAME or PTR record.
    Name(String),
    Mx {
        priority: u16,
        exchange: String,
    },
    Txt(Vec<String>),
    Soa {
        nsname: String,
        hostmaster: String,
        /// The serial number, and when to refresh, to retry, to expire, and the least TTL.
        numbers: [u32; 5],
    },
    Srv {
        /// The priority, the weight and the port.
        numbers: [u16; 3],
        name: String,
    },
    Naptr {
        order: u16,
        preference: u16,
        /// The flags, the service and the regular expression.
        texts: [String; 3],
        replacement: String,
    },
    Tlsa {
        /// The usage, the selector and the matching type.
        numbers: [u8; 3],
        data: Vec<u8>,
    },
    Caa {
        critical: u8,
        tag: String,
        value: String,
    },
}

/// What a query needs besides its question.
pub(super) struct Asking {
    pub servers: Vec<SocketAddr>,
    pub timeout: Duration,
    /// The most that a timeout grows to, or zero.
    pub longest: Duration,
    pub tries: usize,
    /// The addresses to ask from.
    pub from: [IpAddr; 2],
}

/// Asks one server after the other, each a few times.
pub(super) async fn ask(
    name: &str,
    kind: u16,
    asking: &Asking,
) -> Result<Vec<Record>, &'static str> {
    let mut last = "ETIMEOUT";
    for attempt in 0..asking.tries * asking.servers.len() {
        let server = asking.servers[attempt % asking.servers.len()];
        let doublings = u32::try_from(attempt / asking.servers.len()).unwrap_or(0);
        let mut patience = asking.timeout.saturating_mul(1 << doublings.min(16));
        if !asking.longest.is_zero() {
            patience = patience.min(asking.longest);
        }
        let mut number = [0; 2];
        getrandom::fill(&mut number).map_err(|_| "ESERVFAIL")?;
        let question = question(name, kind, number).ok_or("EBADNAME")?;
        let from = asking.from[usize::from(server.is_ipv6())];
        let answer = match timeout(patience, exchange(&question, server, from)).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(error)) => {
                last = match error.kind() {
                    ErrorKind::InvalidData => "EBADRESP",
                    _ => "ECONNREFUSED",
                };
                continue;
            }
            Err(_) => {
                last = "ETIMEOUT";
                continue;
            }
        };
        match answer[3] & 15 {
            0 => {
                let records = read_answer(&answer, kind).ok_or("EBADRESP")?;
                return if records.is_empty() {
                    Err("ENODATA")
                } else {
                    Ok(records)
                };
            }
            1 => return Err("EFORMERR"),
            3 => return Err("ENOTFOUND"),
            // Another server may know.
            2 => last = "ESERVFAIL",
            4 => last = "ENOTIMP",
            5 => last = "EREFUSED",
            _ => return Err("EBADRESP"),
        }
    }
    Err(last)
}

/// The message that asks for the records of a name, if that is one.
fn question(name: &str, kind: u16, number: [u8; 2]) -> Option<Vec<u8>> {
    let mut message = number.to_vec();
    // Recursion is desired, and there is one question.
    message.extend([1, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    let name = name.strip_suffix('.').unwrap_or(name);
    for label in name.split('.').filter(|_| !name.is_empty()) {
        let length = u8::try_from(label.len()).ok();
        let length = length.filter(|length| (1..=63).contains(length))?;
        message.push(length);
        message.extend(label.bytes());
    }
    message.push(0);
    // The header has 12 bytes, and a name no more than 255.
    if message.len() > 12 + 255 {
        return None;
    }
    message.extend(kind.to_be_bytes());
    message.extend([0, 1]);
    Some(message)
}

/// Whether a message answers a question: with its number and the same question, in any case.
fn is_answer(message: &[u8], question: &[u8]) -> bool {
    message.len() >= question.len()
        && message[..2] == question[..2]
        && message[2] & 0x80 != 0
        && message[4..6] == [0, 1]
        && message[12..question.len()].eq_ignore_ascii_case(&question[12..])
}

/// Sends a question and waits for its answer, over TCP if that doesn't fit in a packet.
async fn exchange(question: &[u8], server: SocketAddr, from: IpAddr) -> io::Result<Vec<u8>> {
    let socket = UdpSocket::bind((from, 0)).await?;
    socket.connect(server).await?;
    socket.send(question).await?;
    let mut buffer = vec![0; 1 << 16];
    let answer = loop {
        let length = socket.recv(&mut buffer).await?;
        if is_answer(&buffer[..length], question) {
            break &buffer[..length];
        }
    };
    if answer[2] & 2 == 0 {
        return Ok(answer.to_vec());
    }
    let socket = if server.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    socket.bind((from, 0).into())?;
    let mut stream = socket.connect(server).await?;
    let length = u16::try_from(question.len()).map_err(|_| ErrorKind::InvalidInput)?;
    let mut request = length.to_be_bytes().to_vec();
    request.extend(question);
    stream.write_all(&request).await?;
    let mut length = [0; 2];
    stream.read_exact(&mut length).await?;
    let mut answer = vec![0; u16::from_be_bytes(length).into()];
    stream.read_exact(&mut answer).await?;
    if is_answer(&answer, question) {
        Ok(answer)
    } else {
        Err(ErrorKind::InvalidData.into())
    }
}

/// Where something is read in a message.
#[derive(Clone, Copy)]
struct Reader<'m> {
    message: &'m [u8],
    at: usize,
}

impl<'m> Reader<'m> {
    fn take(&mut self, length: usize) -> Option<&'m [u8]> {
        let bytes = self.message.get(self.at..self.at.checked_add(length)?)?;
        self.at += length;
        Some(bytes)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|own| own[0])
    }

    fn short(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }

    fn long(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }

    /// Text after its length.
    fn string(&mut self) -> Option<&'m [u8]> {
        let length = self.byte()?;
        self.take(length.into())
    }

    /// A name, parts of which may be elsewhere in the message.
    fn name(&mut self) -> Option<String> {
        let mut name = String::new();
        let mut inner = *self;
        let mut has_jumped = false;
        // Each jump goes back, so there can't be more than this.
        for _ in 0..self.message.len() {
            let length = inner.byte()?;
            match length {
                0 => {
                    if !has_jumped {
                        self.at = inner.at;
                    }
                    return Some(name);
                }
                1..=63 => {
                    if !name.is_empty() {
                        name.push('.');
                    }
                    for &byte in inner.take(length.into())? {
                        match byte {
                            b'.' | b'\\' => name.extend(['\\', byte.into()]),
                            b'!'..=b'~' => name.push(byte.into()),
                            _ => {
                                let _ = write!(name, "\\{byte:03}");
                            }
                        }
                    }
                }
                0xc0.. => {
                    let target = usize::from(length & 0x3f) << 8 | usize::from(inner.byte()?);
                    if !has_jumped {
                        self.at = inner.at;
                        has_jumped = true;
                    }
                    if target >= inner.at {
                        return None;
                    }
                    inner.at = target;
                }
                _ => return None,
            }
        }
        None
    }
}

/// The records of an answer that have the type that was asked for.
fn read_answer(message: &[u8], wanted: u16) -> Option<Vec<Record>> {
    let mut reader = Reader { message, at: 6 };
    let count = reader.short()?;
    reader.at = 12;
    reader.name()?;
    reader.take(4)?;
    let mut records = Vec::new();
    for _ in 0..count {
        reader.name()?;
        let kind = reader.short()?;
        let class = reader.short()?;
        let ttl = reader.long()?;
        let length = reader.short()?;
        let mut data = reader;
        let end = reader.at + usize::from(length);
        reader.take(length.into())?;
        // Node leaves out the types it doesn't know.
        let is_known = matches!(kind, 1 | 2 | 5 | 6 | 12 | 15 | 16 | 28 | 33 | 35 | 52 | 257);
        if class != 1 || !is_known || (wanted != ANY && kind != wanted) {
            continue;
        }
        data.message = &message[..end];
        let data = read_record(kind, data)?;
        records.push(Record { kind, ttl, data });
    }
    Some(records)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// What a record says, whose data the reader is at and ends with.
fn read_record(kind: u16, mut data: Reader<'_>) -> Option<Data> {
    let end = data.message.len();
    Some(match kind {
        1 => {
            let bytes: [u8; 4] = data.take(4)?.try_into().ok()?;
            Data::Address(Ipv4Addr::from(bytes).into())
        }
        28 => {
            let bytes: [u8; 16] = data.take(16)?.try_into().ok()?;
            Data::Address(Ipv6Addr::from(bytes).into())
        }
        2 | 5 | 12 => Data::Name(data.name()?),
        6 => {
            let (nsname, hostmaster) = (data.name()?, data.name()?);
            let mut numbers = [0; 5];
            for number in &mut numbers {
                *number = data.long()?;
            }
            Data::Soa {
                nsname,
                hostmaster,
                numbers,
            }
        }
        15 => Data::Mx {
            priority: data.short()?,
            exchange: data.name()?,
        },
        16 => {
            let mut parts = Vec::new();
            while data.at < end {
                parts.push(text(data.string()?));
            }
            Data::Txt(parts)
        }
        33 => Data::Srv {
            numbers: [data.short()?, data.short()?, data.short()?],
            name: data.name()?,
        },
        35 => Data::Naptr {
            order: data.short()?,
            preference: data.short()?,
            texts: [
                text(data.string()?),
                text(data.string()?),
                text(data.string()?),
            ],
            replacement: data.name()?,
        },
        52 => Data::Tlsa {
            numbers: [data.byte()?, data.byte()?, data.byte()?],
            data: data.take(end - data.at)?.to_vec(),
        },
        257 => Data::Caa {
            critical: data.byte()?,
            tag: text(data.string()?),
            value: text(data.take(end - data.at)?),
        },
        _ => return None,
    })
}
