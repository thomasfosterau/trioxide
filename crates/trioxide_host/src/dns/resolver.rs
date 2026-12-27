//! The `Resolver` classes, which ask name servers themselves.

use std::{
    cell::{Cell, OnceCell, RefCell},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    rc::Rc,
    time::Duration,
};

use tokio::task::AbortHandle;
use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Value};

use super::{
    Reply, check_name, failure, family_of, ip_of,
    query::{self, ANY, Asking, Data, Record},
};
use crate::{
    common::{needs_new, object},
    errors::{check_array, check_integer, check_string, invalid_type, invalid_value},
    reactor::{Reactor, reactor},
    url,
};

const PORT: u16 = 53;

/// The type that stands for a search for the names of an address.
const REVERSE: u16 = 0;

const INT32: f64 = 2_147_483_647.0;

/// The types of records: the name, the number, the method that asks for them, and what Node calls
/// that.
const TYPES: [(&str, u16, &str, &str); 14] = [
    ("ANY", ANY, "resolveAny", "queryAny"),
    ("A", 1, "resolve4", "queryA"),
    ("AAAA", 28, "resolve6", "queryAaaa"),
    ("CAA", 257, "resolveCaa", "queryCaa"),
    ("CNAME", 5, "resolveCname", "queryCname"),
    ("MX", 15, "resolveMx", "queryMx"),
    ("NS", 2, "resolveNs", "queryNs"),
    ("TLSA", 52, "resolveTlsa", "queryTlsa"),
    ("TXT", 16, "resolveTxt", "queryTxt"),
    ("SRV", 33, "resolveSrv", "querySrv"),
    ("PTR", 12, "resolvePtr", "queryPtr"),
    ("NAPTR", 35, "resolveNaptr", "queryNaptr"),
    ("SOA", 6, "resolveSoa", "querySoa"),
    ("", REVERSE, "reverse", "getHostByAddr"),
];

/// The order of the types in what `resolveAny` finds.
const ORDER: [u16; 12] = [1, 5, 28, 15, 2, 16, 33, 12, 35, 6, 52, 257];

fn strings(texts: Vec<String>) -> Value {
    let texts = texts.into_iter().map(Value::from);
    js::create_array_from_list(texts.collect::<Vec<_>>()).into()
}

impl Data {
    /// What the methods for one type give the program.
    fn into_value(self) -> Value {
        match self {
            Self::Address(ip) => ip.to_string().into(),
            Self::Name(name) => name.into(),
            Self::Mx { priority, exchange } => object([
                ("exchange", exchange.into()),
                ("priority", u32::from(priority).into()),
            ])
            .into(),
            Self::Txt(entries) => strings(entries),
            Self::Soa {
                nsname,
                hostmaster,
                numbers: [serial, refresh, retry, expire, minttl],
            } => object([
                ("nsname", nsname.into()),
                ("hostmaster", hostmaster.into()),
                ("serial", serial.into()),
                ("refresh", refresh.into()),
                ("retry", retry.into()),
                ("expire", expire.into()),
                ("minttl", minttl.into()),
            ])
            .into(),
            Self::Srv { numbers, name } => {
                let [priority, weight, port] = numbers.map(|own| u32::from(own).into());
                object([
                    ("name", name.into()),
                    ("port", port),
                    ("priority", priority),
                    ("weight", weight),
                ])
                .into()
            }
            Self::Naptr {
                order,
                preference,
                texts,
                replacement,
            } => {
                let [flags, service, regexp] = texts.map(Value::from);
                object([
                    ("flags", flags),
                    ("service", service),
                    ("regexp", regexp),
                    ("replacement", replacement.into()),
                    ("order", u32::from(order).into()),
                    ("preference", u32::from(preference).into()),
                ])
                .into()
            }
            Self::Tlsa { numbers, data } => {
                let [usage, selector, matching] = numbers.map(|own| u32::from(own).into());
                let view = js::create_uint8_array(data).into();
                let data = js::get_v_at(&view, js::site!("buffer")).unwrap_or_default();
                object([
                    ("certUsage", usage),
                    ("selector", selector),
                    ("match", matching),
                    ("data", data),
                ])
                .into()
            }
            Self::Caa {
                critical,
                tag,
                value,
            } => {
                let own = object([("critical", u32::from(critical).into())]);
                own.define_value(tag.as_str(), value, Attributes::ALL);
                own.into()
            }
        }
    }
}

/// An address and how long it's valid.
fn with_time(address: Value, ttl: u32) -> Object {
    object([("address", address), ("ttl", ttl.into())])
}

impl Record {
    /// A record as `resolveAny` has it, which says its type.
    fn described(self) -> Value {
        let kind = TYPES.iter().find(|(_, number, ..)| *number == self.kind);
        let own = match self.data {
            Data::Address(ip) => with_time(ip.to_string().into(), self.ttl),
            Data::Txt(entries) => object([("entries", strings(entries))]),
            Data::Name(name) => object([("value", name.into())]),
            data => match data.into_value() {
                Value::Object(own) => own,
                value => object([("value", value)]),
            },
        };
        let kind = kind.map_or("", |(name, ..)| name);
        own.define_value("type", kind, Attributes::ALL);
        own.into()
    }
}

/// What the program gets for the records of a type.
fn answer(mut records: Vec<Record>, kind: u16, has_times: bool) -> Value {
    if kind == 6 {
        // A name has only one.
        let first = records.into_iter().next();
        return first.map_or(Value::Undefined, |record| record.data.into_value());
    }
    if kind == ANY {
        records.sort_by_key(|record| ORDER.iter().position(|kind| *kind == record.kind));
    }
    let values = records.into_iter().map(|record| match kind {
        ANY => record.described(),
        1 | 28 if has_times => with_time(record.data.into_value(), record.ttl).into(),
        _ => record.data.into_value(),
    });
    js::create_array_from_list(values.collect::<Vec<_>>()).into()
}

/// The name that has the names of an address.
fn reverse_name(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, d] = ip.octets();
            format!("{d}.{c}.{b}.{a}.in-addr.arpa")
        }
        IpAddr::V6(ip) => {
            let digits = ip.octets().into_iter().rev();
            let digits = digits.map(|own| format!("{:x}.{:x}.", own & 15, own >> 4));
            digits.collect::<String>() + "ip6.arpa"
        }
    }
}

/// The names that the system's file of hosts has for an address.
fn names_in_file(ip: IpAddr) -> Vec<String> {
    let file = std::fs::read_to_string("/etc/hosts").unwrap_or_default();
    let names = file.lines().flat_map(|line| {
        let line = line.split('#').next().unwrap_or_default();
        let mut words = line.split_ascii_whitespace();
        let own = words.next().and_then(|own| own.parse::<IpAddr>().ok());
        words.filter(move |_| own == Some(ip)).map(str::to_owned)
    });
    names.collect()
}

/// A name server, with its address as the program sees it.
struct Server {
    address: String,
    ip: IpAddr,
    port: u16,
}

impl Server {
    fn new(address: &str, port: u16) -> Option<Self> {
        let ip = ip_of(address)?;
        let address = match address.split_once('%') {
            Some((_, interface)) => format!("{ip}%{interface}"),
            None => ip.to_string(),
        };
        Some(Self { address, ip, port })
    }

    /// The one that a text names: an address, which can have a port.
    fn parse(text: &str) -> Option<Self> {
        if let Some(own) = Self::new(text, PORT) {
            return Some(own);
        }
        let digits = |port: &&str| !port.is_empty() && port.bytes().all(|it| it.is_ascii_digit());
        let (host, port) = match text.rsplit_once(':') {
            Some((host, port)) if digits(&port) => (host, Some(port)),
            _ => (text, None),
        };
        // It's checked when the server is asked.
        #[expect(clippy::cast_possible_truncation, reason = "as in Node")]
        let port = port.map(|port| port.parse::<u64>().unwrap_or(0) as u16);
        let inner = text.strip_prefix('[').and_then(|text| text.split_once(']'));
        if let Some((inner, _)) = inner
            && let Some(own) = Self::new(inner, port.filter(|port| *port != 0).unwrap_or(PORT))
        {
            return Some(own);
        }
        Self::new(host, port.unwrap_or(PORT))
    }

    fn shown(&self) -> String {
        match (self.port, self.ip) {
            (PORT, _) => self.address.clone(),
            (port, IpAddr::V4(_)) => format!("{}:{port}", self.address),
            (port, IpAddr::V6(_)) => format!("[{}]:{port}", self.address),
        }
    }

    /// Those that the system asks.
    fn system() -> Vec<Self> {
        let configuration = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
        let mut found: Vec<Self> = Vec::new();
        for line in configuration.lines() {
            let mut words = line.split_ascii_whitespace();
            if words.next() == Some("nameserver") {
                found.extend(words.next().and_then(|own| Self::new(own, PORT)));
            }
        }
        if found.is_empty() {
            found.extend(Self::new("127.0.0.1", PORT));
        }
        found
    }
}

type Answer = Result<Vec<Record>, &'static str>;

/// A question that has no answer yet.
struct Pending {
    id: u32,
    task: Option<AbortHandle>,
    answer: Rc<Cell<Option<Answer>>>,
    /// Tells the program of the answer.
    tell: Box<dyn FnOnce() -> Completion>,
}

impl Pending {
    fn finish(self, reactor: &Reactor, answer: Answer) {
        reactor.pending.update(|count| count - 1);
        self.answer.set(Some(answer));
        reactor.queue(self.tell);
    }
}

/// What an object of the classes has.
struct Resolver {
    timeout: Duration,
    longest: Duration,
    tries: usize,
    /// The system's, until something needs them.
    servers: OnceCell<RefCell<Vec<Server>>>,
    /// The addresses to ask from.
    from: Cell<[Option<IpAddr>; 2]>,
    pending: RefCell<Vec<Pending>>,
    last_id: Cell<u32>,
}

impl Resolver {
    fn new(options: &Value) -> Completion<Self> {
        // As `{ ...options }`, which takes anything.
        let own = Object::new();
        js::copy_data_properties(&own, options, &[])?;
        let own = own.into();
        let read = |value: Value, name: &str, default: f64, least: f64, most: f64| match value {
            Value::Undefined => Ok(default),
            value => check_integer(&value, name, least, most),
        };
        let timeout = js::get_v_at(&own, js::site!("timeout"))?;
        let timeout = read(timeout, "options.timeout", -1.0, -1.0, INT32)?;
        let tries = js::get_v_at(&own, js::site!("tries"))?;
        let tries = read(tries, "options.tries", 4.0, 1.0, INT32)?;
        let longest = js::get_v_at(&own, js::site!("maxTimeout"))?;
        let longest = read(longest, "options.maxTimeout", 0.0, 0.0, f64::from(u32::MAX))?;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "they are integers in range"
        )]
        let [timeout, longest, tries] =
            [if timeout < 0.0 { 2000.0 } else { timeout }, longest, tries].map(|own| own as u64);
        Ok(Self {
            timeout: Duration::from_millis(timeout),
            longest: Duration::from_millis(longest),
            tries: usize::try_from(tries).unwrap_or(usize::MAX),
            servers: OnceCell::new(),
            from: Cell::default(),
            pending: RefCell::default(),
            last_id: Cell::default(),
        })
    }

    fn servers(&self) -> &RefCell<Vec<Server>> {
        self.servers.get_or_init(|| Server::system().into())
    }

    fn set_servers(&self, servers: &Value) -> Completion<()> {
        check_array(servers, "servers")?;
        let mut own = Vec::new();
        for (index, server) in js::create_list_from_array_like(servers)?.iter().enumerate() {
            let text = check_string(server, &format!("servers[{index}]"))?.to_string();
            own.push(Server::parse(&text).ok_or_else(|| {
                let message = format!("Invalid IP address: {text}");
                js::coded_error(ErrorKind::Type, "ERR_INVALID_IP_ADDRESS", &message)
            })?);
        }
        if !self.pending.borrow().is_empty() {
            let options = object([("depth", 0.into())]).into();
            let shown = js::inspect_with_options(servers, &options)?;
            let message =
                format!("c-ares failed to set servers: \"There are pending queries.\" [{shown}]");
            let kind = ErrorKind::Error;
            return Err(js::coded_error(
                kind,
                "ERR_DNS_SET_SERVERS_FAILED",
                &message,
            ));
        }
        self.servers().replace(own);
        Ok(())
    }

    /// Asks for the records of a type. `finish` gets them, or the name of an error, later.
    fn ask(
        self: &Rc<Self>,
        name: String,
        kind: u16,
        finish: impl FnOnce(Answer) -> Completion + 'static,
    ) {
        let [ipv4, ipv6] = self.from.get();
        let servers = self.servers().borrow();
        let servers = servers.iter().map(|own| SocketAddr::new(own.ip, own.port));
        let asking = Asking {
            servers: servers.collect(),
            timeout: self.timeout,
            tries: self.tries,
            longest: self.longest,
            from: [
                ipv4.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
                ipv6.unwrap_or(IpAddr::V6(Ipv6Addr::UNSPECIFIED)),
            ],
        };
        let id = self.last_id.get().wrapping_add(1);
        self.last_id.set(id);
        let answer = Rc::new(Cell::new(None));
        let filled = answer.clone();
        let tell = js::bind_task("QUERYWRAP", move || match filled.take() {
            Some(answer) => finish(answer),
            None => Ok(Value::Undefined),
        });
        self.pending.borrow_mut().push(Pending {
            id,
            task: None,
            answer,
            tell,
        });
        let reactor = reactor();
        reactor.pending.update(|count| count + 1);
        let own = self.clone();
        let task = reactor.tasks.spawn_local(async move {
            let answer = query::ask(&name, kind, &asking).await;
            if let Some(pending) = own.take(id) {
                pending.finish(&self::reactor(), answer);
            }
        });
        // The task runs only when the event loop waits.
        if let Some(pending) = self.pending.borrow_mut().last_mut() {
            pending.task = Some(task.abort_handle());
        }
    }

    fn take(&self, id: u32) -> Option<Pending> {
        let mut pending = self.pending.borrow_mut();
        let index = pending.iter().position(|own| own.id == id)?;
        Some(pending.remove(index))
    }

    fn cancel(&self) {
        let reactor = reactor();
        for pending in self.pending.take() {
            if let Some(task) = &pending.task {
                task.abort();
            }
            pending.finish(&reactor, Err("ECANCELLED"));
        }
    }

    /// Answers a call of one of the methods.
    fn resolve(
        self: &Rc<Self>,
        kind: u16,
        name: &str,
        options: &Value,
        reply: Reply,
    ) -> Completion<()> {
        let has_times =
            !options.is_nullish() && js::to_boolean(&js::get_v_at(options, js::site!("ttl"))?);
        if kind == REVERSE {
            return self.reverse(name, reply);
        }
        let asked = url::domain_to_ascii(&name.into()).to_string();
        let asked = if asked.is_empty() {
            name.to_owned()
        } else {
            asked
        };
        let hostname = name.to_owned();
        self.ask(asked, kind, move |found| {
            let found = found.map(|records| [answer(records, kind, has_times)]);
            let found = found.map_err(|code| failure(code, None, syscall_of(kind), &hostname));
            reply.send(found, |[list]| list)
        });
        Ok(())
    }

    fn reverse(self: &Rc<Self>, name: &str, reply: Reply) -> Completion<()> {
        let syscall = syscall_of(REVERSE);
        let Some(ip) = ip_of(name) else {
            // A name that isn't an address has none.
            let error = failure("EINVAL", Some(-22), syscall, name);
            return match reply {
                Reply::Callback(_) => Err(js::Throw::new(error.into())),
                Reply::Promise(promise) => {
                    promise.reject(error.into());
                    Ok(())
                }
            };
        };
        let known = names_in_file(ip);
        if !known.is_empty() {
            let names = strings(known.into_iter().skip(1).collect());
            js::next_tick(move || reply.send(Ok([names]), |[list]| list));
            return Ok(());
        }
        let hostname = name.to_owned();
        self.ask(reverse_name(ip), 12, move |found| {
            let found = found.map(|records| [answer(records, 12, false)]);
            let found = found.map_err(|code| failure(code, None, syscall, &hostname));
            reply.send(found, |[list]| list)
        });
        Ok(())
    }
}

fn syscall_of(kind: u16) -> &'static str {
    let found = TYPES.iter().find(|(_, number, ..)| *number == kind);
    found.map_or("", |(.., syscall)| syscall)
}

thread_local! {
    /// The one that the functions of the modules use.
    static DEFAULT: RefCell<Option<Rc<Resolver>>> = const { RefCell::new(None) };
}

fn default_resolver() -> Completion<Rc<Resolver>> {
    if let Some(own) = DEFAULT.with_borrow(Clone::clone) {
        return Ok(own);
    }
    let own = Rc::new(Resolver::new(&Value::Undefined)?);
    DEFAULT.with_borrow_mut(|default| *default = Some(own.clone()));
    Ok(own)
}

/// `setServers(servers)` of the modules. Questions that have no answer yet keep their resolver.
pub(super) fn set_default_servers(call: &Call<'_>) -> Completion {
    let own = Resolver::new(&Value::Undefined)?;
    own.set_servers(call.borrowed(0))?;
    DEFAULT.with_borrow_mut(|default| *default = Some(Rc::new(own)));
    Ok(Value::Undefined)
}

/// The resolver that a function uses: that of the modules, or that of the object it's called on.
fn resolver_of<const IS_SHARED: bool>(call: &Call<'_>) -> Completion<Rc<Resolver>> {
    if IS_SHARED {
        return default_resolver();
    }
    js::host_data::<Rc<Resolver>>(call.this)
        .cloned()
        .ok_or_else(|| js::type_error("The value of \"this\" is not a Resolver"))
}

/// Asks for the records of a type, for a promise or a callback.
fn start<const IS_PROMISE: bool>(
    resolver: &Rc<Resolver>,
    kind: u16,
    name: &Value,
    options: &Value,
    callback: &Value,
) -> Completion {
    let name = check_name(name, "name")?;
    if IS_PROMISE {
        let promise = js::Deferred::new();
        let reply = Reply::Promise(promise.clone());
        resolver.resolve(kind, &name, options, reply)?;
        return Ok(promise.promise());
    }
    let reply = Reply::callback(callback)?;
    resolver.resolve(kind, &name, options, reply)?;
    Ok(Object::new().into())
}

/// The method for a type.
fn method<const KIND: u16, const IS_PROMISE: bool, const IS_SHARED: bool>(
    call: &Call<'_>,
) -> Completion {
    let resolver = resolver_of::<IS_SHARED>(call)?;
    let [name, options, callback] = [0, 1, 2].map(|index| call.borrowed(index));
    if IS_PROMISE || call.arguments.len() > 2 {
        start::<IS_PROMISE>(&resolver, KIND, name, options, callback)
    } else {
        start::<IS_PROMISE>(&resolver, KIND, name, &Value::Undefined, options)
    }
}

/// `resolve(hostname, type, callback)`, or `resolve(hostname, type)` with promises.
fn resolve<const IS_PROMISE: bool, const IS_SHARED: bool>(call: &Call<'_>) -> Completion {
    let resolver = resolver_of::<IS_SHARED>(call)?;
    let [name, kind, callback] = [0, 1, 2].map(|index| call.borrowed(index));
    let kind = match kind {
        Value::String(text) => {
            let text = text.to_string();
            let own = TYPES
                .iter()
                .find(|(own, ..)| *own == text && !text.is_empty());
            let own = own.ok_or_else(|| invalid_value("rrtype", kind, "is invalid"))?;
            own.1
        }
        Value::Undefined if IS_PROMISE => 1,
        kind if !IS_PROMISE && kind.as_callable().is_some() => {
            return start::<false>(&resolver, 1, name, &Value::Undefined, kind);
        }
        kind => return Err(invalid_type("rrtype", "of type string", kind)),
    };
    start::<IS_PROMISE>(&resolver, kind, name, &Value::Undefined, callback)
}

fn codes<const IS_PROMISE: bool, const IS_SHARED: bool>() -> [js::Code; 14] {
    [
        method::<ANY, IS_PROMISE, IS_SHARED>,
        method::<1, IS_PROMISE, IS_SHARED>,
        method::<28, IS_PROMISE, IS_SHARED>,
        method::<257, IS_PROMISE, IS_SHARED>,
        method::<5, IS_PROMISE, IS_SHARED>,
        method::<15, IS_PROMISE, IS_SHARED>,
        method::<2, IS_PROMISE, IS_SHARED>,
        method::<52, IS_PROMISE, IS_SHARED>,
        method::<16, IS_PROMISE, IS_SHARED>,
        method::<33, IS_PROMISE, IS_SHARED>,
        method::<12, IS_PROMISE, IS_SHARED>,
        method::<35, IS_PROMISE, IS_SHARED>,
        method::<6, IS_PROMISE, IS_SHARED>,
        method::<REVERSE, IS_PROMISE, IS_SHARED>,
    ]
}

fn get_servers<const IS_SHARED: bool>(call: &Call<'_>) -> Completion {
    let resolver = resolver_of::<IS_SHARED>(call)?;
    let servers = resolver.servers().borrow();
    Ok(strings(servers.iter().map(Server::shown).collect()))
}

/// `setLocalAddress(ipv4, ipv6)`.
fn set_local_address(call: &Call<'_>) -> Completion {
    let resolver = resolver_of::<false>(call)?;
    let mut own = [None; 2];
    for (index, name) in ["ipv4", "ipv6"].into_iter().enumerate() {
        let address = call.borrowed(index);
        if index == 1 && address.is_undefined() {
            continue;
        }
        let invalid =
            |message: &str| js::coded_error(ErrorKind::Type, "ERR_INVALID_ARG_VALUE", message);
        let Some(ip) = ip_of(&check_name(address, name)?) else {
            return Err(invalid("Invalid IP address."));
        };
        let place = &mut own[usize::from(ip.is_ipv6())];
        if place.replace(ip).is_some() {
            let version = family_of(&ip);
            return Err(invalid(&format!(
                "Cannot specify two IPv{version} addresses."
            )));
        }
    }
    resolver.from.set(own);
    Ok(Value::Undefined)
}

/// The class that both `Resolver`s extend.
fn base_class() -> Completion<Object> {
    Ok(crate::exports!({
        let (constructor, prototype) = js::native_class("ResolverBase", 0, None, |_| {
            Err(js::type_error("Illegal constructor"))
        })?;
        prototype.define_methods(&[
            ("cancel", 0, |call| {
                resolver_of::<false>(call)?.cancel();
                Ok(Value::Undefined)
            }),
            ("getServers", 0, get_servers::<false>),
            ("setServers", 1, |call| {
                resolver_of::<false>(call)?.set_servers(call.borrowed(0))?;
                Ok(Value::Undefined)
            }),
            ("setLocalAddress", 2, set_local_address),
        ]);
        constructor
    }))
}

/// The `Resolver` of a module.
pub(super) fn class<const IS_PROMISE: bool>() -> Completion<Object> {
    let base = base_class()?;
    let (constructor, prototype) = js::native_class("Resolver", 0, Some(&base), |call| {
        needs_new(call, "Resolver")?;
        let own = Rc::new(Resolver::new(call.borrowed(0))?);
        let default = js::get_v_at(&call.function.into(), js::site!("prototype"))?;
        let Value::Object(default) = default else {
            return Err(js::type_error("Resolver has no prototype"));
        };
        let prototype = js::prototype_for(call, &default)?;
        Ok(js::host_object(&prototype.into(), Box::new(own)).into())
    })?;
    for ((.., name, syscall), code) in TYPES.into_iter().zip(codes::<IS_PROMISE, false>()) {
        let own = js::native_method(syscall, 2, code);
        prototype.define_value(name, own, Attributes::ALL);
    }
    let length = if IS_PROMISE { 2 } else { 3 };
    let own = js::native_method("resolve", length, resolve::<IS_PROMISE, false>);
    prototype.define_value("resolve", own, Attributes::ALL);
    Ok(constructor)
}

/// Defines the functions of a module that use the resolver that all share.
pub(super) fn define_shared<const IS_PROMISE: bool>(exports: &Object) {
    let length = if IS_PROMISE { 2 } else { 3 };
    let mut functions: Vec<(&str, &str, u32, js::Code)> = vec![
        ("getServers", "getServers", 0, get_servers::<true>),
        ("resolve", "resolve", length, resolve::<IS_PROMISE, true>),
    ];
    let methods = TYPES.into_iter().zip(codes::<IS_PROMISE, true>());
    functions.extend(methods.map(|((.., name, syscall), code)| (name, syscall, 2, code)));
    // Node sorts them, and `reverse` is the last.
    functions.sort_by_key(|(name, ..)| *name);
    for (name, syscall, length, code) in functions {
        let own = js::native_method(format!("bound {syscall}").as_str(), length, code);
        exports.define_value(name, own, Attributes::ALL);
    }
}
