//! `native:dns`: the system's resolver, and one that asks name servers itself, for `node:dns`.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    fmt::Write as _,
    io::{self, ErrorKind},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::Duration,
};

use dns_lookup::{AddrInfoHints, LookupError, LookupErrorKind};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpSocket, UdpSocket},
    task::AbortHandle,
    time::timeout,
};
use trioxide_ecma::{self as js, Call, Completion, Value};

use crate::{
    buffer,
    reactor::{self, reactor},
};

/// What the system's resolver found, or its error: the name of it and the number.
fn system_error(error: &LookupError) -> Value {
    let (code, number) = match error.kind() {
        LookupErrorKind::Again => ("EAI_AGAIN", -3001),
        LookupErrorKind::Badflags => ("EAI_BADFLAGS", -3002),
        LookupErrorKind::Fail => ("EAI_FAIL", -3004),
        LookupErrorKind::Family => ("EAI_FAMILY", -3005),
        LookupErrorKind::Memory => ("EAI_MEMORY", -3006),
        LookupErrorKind::NoData => ("ENOTFOUND", -3007),
        LookupErrorKind::NoName => ("ENOTFOUND", -3008),
        LookupErrorKind::Service => ("EAI_SERVICE", -3010),
        LookupErrorKind::Socktype => ("EAI_SOCKTYPE", -3011),
        _ => ("EIO", -5),
    };
    js::create_array_from_list([Value::Undefined, code.into(), number.into()]).into()
}

/// `get_addresses(host, family, hints, order, done)`: calls `done` with a list of the host's
/// addresses, or `undefined`, the name of an error and its number. `order` is the family that
/// comes first, or 0.
pub fn get_addresses(call: &Call<'_>) -> Completion {
    let host = crate::text(call, 0)?.to_string();
    let family = js::to_int32(&call.argument(1))?;
    let flags = js::to_int32(&call.argument(2))?;
    let first = js::to_int32(&call.argument(3))?;
    let work = move || {
        let hints = AddrInfoHints {
            flags,
            address: match family {
                4 => dns_lookup::AddrFamily::Inet.into(),
                6 => dns_lookup::AddrFamily::Inet6.into(),
                _ => 0,
            },
            // Otherwise each address comes once for each kind.
            socktype: dns_lookup::SockType::Stream.into(),
            protocol: 0,
        };
        let found = dns_lookup::getaddrinfo(Some(&host), None, Some(hints))?;
        let mut found: Vec<IpAddr> = found.flatten().map(|own| own.sockaddr.ip()).collect();
        match first {
            4 => found.sort_by_key(IpAddr::is_ipv6),
            6 => found.sort_by_key(IpAddr::is_ipv4),
            _ => {}
        }
        Ok(found)
    };
    let finish = |found: Result<Vec<IpAddr>, LookupError>| match found {
        Ok(found) => {
            let list = found.into_iter().map(|ip| ip.to_string().into());
            let list = js::create_array_from_list(list.collect::<Vec<_>>());
            js::create_array_from_list([list.into()]).into()
        }
        Err(error) => system_error(&error),
    };
    Ok(reactor::run(&call.argument(4), work, finish))
}

/// `get_name(address, port, done)`: calls `done` with the name of a host and of a service, or
/// `undefined`, the name of an error and its number.
pub fn get_name(call: &Call<'_>) -> Completion {
    let ip = crate::text(call, 0)?.to_string().parse::<IpAddr>();
    let port = u16::try_from(crate::size(call, 1, 0)?).unwrap_or_default();
    let address = SocketAddr::new(ip.unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST)), port);
    // NI_NAMEREQD, as Node.
    let flags = if cfg!(any(windows, target_vendor = "apple")) {
        4
    } else {
        8
    };
    let finish = |found: Result<(String, String), LookupError>| match found {
        Ok((host, service)) => js::create_array_from_list([host.into(), service.into()]).into(),
        Err(error) => system_error(&error),
    };
    let work = move || dns_lookup::getnameinfo(&address, flags);
    Ok(reactor::run(&call.argument(2), work, finish))
}

/// `servers()`: the addresses of the system's name servers.
pub fn servers(_: &Call<'_>) -> Completion {
    let configuration = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
    let mut found: Vec<String> = Vec::new();
    for line in configuration.lines() {
        let mut words = line.split_ascii_whitespace();
        if words.next() == Some("nameserver")
            && let Some(address) = words.next()
            && let Some(ip) = address.split('%').next()
            && ip.parse::<IpAddr>().is_ok()
        {
            found.push(address.to_owned());
        }
    }
    if found.is_empty() {
        found.push("127.0.0.1".to_owned());
    }
    Ok(js::create_array_from_list(found.into_iter().map(Value::from)).into())
}

/// `hosts(address)`: the names that the system's file of hosts has for an address.
pub fn hosts(call: &Call<'_>) -> Completion {
    let ip = crate::text(call, 0)?.to_string().parse::<IpAddr>().ok();
    let file = std::fs::read_to_string("/etc/hosts").unwrap_or_default();
    let names = file.lines().flat_map(|line| {
        let line = line.split('#').next().unwrap_or_default();
        let mut words = line.split_ascii_whitespace();
        let own = words.next().and_then(|own| own.parse::<IpAddr>().ok());
        words.filter(move |_| ip.is_some() && own == ip)
    });
    Ok(js::create_array_from_list(names.map(Value::from).collect::<Vec<_>>()).into())
}

thread_local! {
    static QUERIES: RefCell<HashMap<u32, AbortHandle>> = RefCell::default();
    static LAST_ID: Cell<u32> = const { Cell::new(0) };
}

/// What a query needs besides its question.
struct Asking {
    servers: Vec<SocketAddr>,
    timeout: Duration,
    /// The most that a timeout grows to, or zero.
    longest: Duration,
    tries: usize,
    /// The addresses to ask from.
    from: [IpAddr; 2],
}

/// `query(name, type, servers, timeout, tries, longest, from4, from6, done)`: asks the servers,
/// which are addresses and ports in turn, and calls `done` with the records that they answer with, or
/// `undefined` and the name of an error. A record is a list: its type, how long it's valid and
/// its parts. Returns the query's number.
pub fn query(call: &Call<'_>) -> Completion {
    let name = crate::text(call, 0)?.to_string();
    let kind = u16::try_from(crate::size(call, 1, 1)?).unwrap_or(1);
    let mut servers = Vec::new();
    for pair in js::create_list_from_array_like(&call.argument(2))?.chunks(2) {
        if let [ip, port] = pair
            && let Ok(ip) = js::to_string(ip)?.to_string().parse::<IpAddr>()
        {
            #[expect(clippy::cast_possible_truncation, reason = "it is checked")]
            servers.push(SocketAddr::new(ip, js::to_uint32(port)? as u16));
        }
    }
    let from4 = crate::text(call, 6)?.to_string().parse();
    let from6 = crate::text(call, 7)?.to_string().parse();
    let asking = Asking {
        servers,
        timeout: Duration::from_millis(crate::size(call, 3, 2000)? as u64),
        tries: crate::size(call, 4, 4)?,
        longest: Duration::from_millis(crate::size(call, 5, 0)? as u64),
        from: [
            from4.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
            from6.unwrap_or(IpAddr::V6(Ipv6Addr::UNSPECIFIED)),
        ],
    };
    let done = js::bind_async_operation(call.argument(8), "QUERYWRAP", true);
    let id = LAST_ID.get() + 1;
    LAST_ID.set(id);
    let reactor = reactor();
    reactor.pending.update(|count| count + 1);
    let task = reactor.tasks.spawn_local(async move {
        let answer = ask(&name, kind, &asking).await;
        QUERIES.with_borrow_mut(|queries| queries.remove(&id));
        let reactor = self::reactor();
        reactor.pending.update(|count| count - 1);
        reactor.emit(&done, move || match answer {
            Ok(records) => {
                let records = records.into_iter().map(js::Object::into);
                vec![js::create_array_from_list(records.collect::<Vec<_>>()).into()]
            }
            Err(error) => vec![Value::Undefined, error.into()],
        });
    });
    QUERIES.with_borrow_mut(|queries| queries.insert(id, task.abort_handle()));
    Ok(id.into())
}

/// `cancel(query)`: stops a query, which then never calls back. Returns whether it still ran.
pub fn cancel(call: &Call<'_>) -> Completion {
    let id = js::to_uint32(&call.argument(0))?;
    let task = QUERIES.with_borrow_mut(|queries| queries.remove(&id));
    let is_running = task.is_some();
    if let Some(task) = task {
        task.abort();
        reactor().pending.update(|count| count - 1);
    }
    Ok(is_running.into())
}

/// Asks one server after the other, each a few times.
async fn ask(name: &str, kind: u16, asking: &Asking) -> Result<Vec<js::Object>, &'static str> {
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

    fn number(&mut self) -> Option<u32> {
        self.short().map(u32::from)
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
fn read_answer(message: &[u8], wanted: u16) -> Option<Vec<js::Object>> {
    const ANY: u16 = 255;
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
        let own = [u32::from(kind).into(), ttl.into()]
            .into_iter()
            .chain(read_record(kind, data)?);
        records.push(js::create_array_from_list(own.collect::<Vec<_>>()));
    }
    Some(records)
}

fn text(bytes: &[u8]) -> Value {
    String::from_utf8_lossy(bytes).into_owned().into()
}

/// The parts of a record, whose data the reader is at and ends with.
fn read_record(kind: u16, mut data: Reader<'_>) -> Option<Vec<Value>> {
    let end = data.message.len();
    Some(match kind {
        1 => {
            let bytes: [u8; 4] = data.take(4)?.try_into().ok()?;
            vec![Ipv4Addr::from(bytes).to_string().into()]
        }
        28 => {
            let bytes: [u8; 16] = data.take(16)?.try_into().ok()?;
            vec![Ipv6Addr::from(bytes).to_string().into()]
        }
        // NS, CNAME and PTR.
        2 | 5 | 12 => vec![data.name()?.into()],
        // SOA
        6 => {
            let mut parts = vec![data.name()?.into(), data.name()?.into()];
            for _ in 0..5 {
                parts.push(data.long()?.into());
            }
            parts
        }
        // MX
        15 => vec![data.number()?.into(), data.name()?.into()],
        // TXT
        16 => {
            let mut parts = Vec::new();
            while data.at < end {
                parts.push(text(data.string()?));
            }
            parts
        }
        // SRV
        33 => {
            let [priority, weight, port] = [data.number()?, data.number()?, data.number()?];
            vec![
                priority.into(),
                weight.into(),
                port.into(),
                data.name()?.into(),
            ]
        }
        // NAPTR
        35 => vec![
            data.number()?.into(),
            data.number()?.into(),
            text(data.string()?),
            text(data.string()?),
            text(data.string()?),
            data.name()?.into(),
        ],
        // TLSA
        52 => {
            let head = [data.byte()?, data.byte()?, data.byte()?].map(u32::from);
            let mut parts: Vec<Value> = head.map(Value::from).into();
            parts.push(buffer::create(data.take(end - data.at)?.to_vec()));
            parts
        }
        // CAA
        257 => {
            let flags = u32::from(data.byte()?);
            let tag = text(data.string()?);
            vec![flags.into(), tag, text(data.take(end - data.at)?)]
        }
        _ => return None,
    })
}
