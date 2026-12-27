//! `lookup` and `lookupService`, by the system's resolver.

use std::{
    cell::Cell,
    net::{IpAddr, SocketAddr},
};

use dns_lookup::{AddrFamily, AddrInfoHints, LookupError, LookupErrorKind, SockType};
use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Value};

use super::{Reply, check_name, failure, family_of, ip_of, not_one_of};
use crate::{
    common::object,
    errors::{check_boolean, check_function, describe_received, invalid_type, invalid_value},
    reactor, util, warning,
};

/// The flags for the hints of `lookup`.
pub(super) const FLAGS: [(&str, i32); 3] = if cfg!(target_os = "linux") {
    [("ADDRCONFIG", 32), ("ALL", 16), ("V4MAPPED", 8)]
} else {
    [("ADDRCONFIG", 1024), ("ALL", 256), ("V4MAPPED", 2048)]
};

/// Which addresses come first.
#[derive(Clone, Copy)]
enum Order {
    Verbatim,
    Ipv4First,
    Ipv6First,
}

thread_local! {
    static DEFAULT_ORDER: Cell<Order> = const { Cell::new(Order::Verbatim) };
    static HAS_WARNED: Cell<bool> = const { Cell::new(false) };
}

impl Order {
    fn read(value: &Value, name: &str) -> Completion<Self> {
        let text = match value {
            Value::String(text) => text.to_string(),
            _ => String::new(),
        };
        match text.as_str() {
            "verbatim" => Ok(Self::Verbatim),
            "ipv4first" => Ok(Self::Ipv4First),
            "ipv6first" => Ok(Self::Ipv6First),
            _ => {
                let allowed = "'verbatim', 'ipv4first', 'ipv6first'";
                Err(not_one_of(value, name, allowed))
            }
        }
    }
}

/// `getDefaultResultOrder()`.
#[expect(
    clippy::unnecessary_wraps,
    reason = "as all functions of the program's"
)]
pub(super) fn default_order(_: &Call<'_>) -> Completion {
    let name = match DEFAULT_ORDER.get() {
        Order::Verbatim => "verbatim",
        Order::Ipv4First => "ipv4first",
        Order::Ipv6First => "ipv6first",
    };
    Ok(name.into())
}

/// `setDefaultResultOrder(order)`.
pub(super) fn set_default_order(call: &Call<'_>) -> Completion {
    DEFAULT_ORDER.set(Order::read(call.borrowed(0), "dnsOrder")?);
    Ok(Value::Undefined)
}

/// The name and the number of an error of the system's resolver.
fn code_of(error: &LookupError) -> (&'static str, i32) {
    match error.kind() {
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
    }
}

fn system_failure(error: &LookupError, syscall: &str, hostname: &str) -> Object {
    let (code, number) = code_of(error);
    failure(code, Some(number), syscall, hostname)
}

/// The options of `lookup`.
struct Options {
    /// 4, 6, or 0 for both.
    family: i32,
    hints: i32,
    is_all: bool,
    order: Order,
}

fn check_family(value: &Value, name: &str) -> Completion<i32> {
    if matches!(value, Value::Number(_))
        && let Some(family) = [0, 4, 6]
            .into_iter()
            .find(|family| js::is_strictly_equal(value, &Value::from(*family)))
    {
        return Ok(family);
    }
    Err(not_one_of(value, name, "0, 4, 6"))
}

impl Options {
    /// Reads the family, or the options. The callback form also takes the names of families.
    fn read(value: &Value, has_names: bool) -> Completion<Self> {
        let mut own = Self {
            family: 0,
            hints: 0,
            is_all: false,
            order: DEFAULT_ORDER.get(),
        };
        match value {
            Value::Number(_) => own.family = check_family(value, "family")?,
            Value::Null | Value::Undefined => {}
            Value::Object(object) if !object.is_callable() => own.read_object(value, has_names)?,
            _ => {
                let expected = "of type object or integer";
                return Err(invalid_type("options", expected, value));
            }
        }
        Ok(own)
    }

    fn read_object(&mut self, value: &Value, has_names: bool) -> Completion<()> {
        let hints = js::get_v_at(value, js::site!("hints"))?;
        if !hints.is_nullish() {
            if !matches!(hints, Value::Number(_)) {
                return Err(invalid_type("options.hints", "of type number", &hints));
            }
            self.hints = js::to_int32(&hints)?;
            let known = FLAGS.iter().fold(0, |all, (_, flag)| all | flag);
            if self.hints & !known != 0 {
                let shown = js::to_uint32(&hints)?.into();
                return Err(invalid_value("hints", &shown, "is invalid"));
            }
        }
        let family = js::get_v_at(value, js::site!("family"))?;
        if !family.is_nullish() {
            self.family = match &family {
                Value::String(name) if has_names && *name == *"IPv4" => 4,
                Value::String(name) if has_names && *name == *"IPv6" => 6,
                family => check_family(family, "options.family")?,
            };
        }
        let all = js::get_v_at(value, js::site!("all"))?;
        if !all.is_nullish() {
            self.is_all = check_boolean(&all, "options.all")?;
        }
        let verbatim = js::get_v_at(value, js::site!("verbatim"))?;
        if !verbatim.is_nullish() {
            self.order = if check_boolean(&verbatim, "options.verbatim")? {
                Order::Verbatim
            } else {
                Order::Ipv4First
            };
        }
        let order = js::get_v_at(value, js::site!("order"))?;
        if !order.is_nullish() {
            self.order = Order::read(&order, "options.order")?;
        }
        Ok(())
    }

    /// Answers with the addresses found, which are texts and families.
    fn answer(&self, reply: Reply, found: Result<Vec<(Value, i32)>, Object>) -> Completion {
        let entry =
            |(address, family)| object([("address", address), ("family", i32::into(family))]);
        if self.is_all {
            let list = found.map(|found| {
                let entries = found.into_iter().map(|own| entry(own).into());
                [js::create_array_from_list(entries.collect::<Vec<_>>()).into()]
            });
            return reply.send(list, |[list]| list);
        }
        let first = found.map(|found| {
            let none = if self.family == 6 { 6 } else { 4 };
            let first = found.into_iter().next().unwrap_or((Value::Null, none));
            [first.0, first.1.into()]
        });
        reply.send(first, |[address, family]| {
            object([("address", address), ("family", family)]).into()
        })
    }

    /// The addresses that the system's resolver finds. This waits for it.
    fn find(&self, host: &str) -> Result<Vec<IpAddr>, LookupError> {
        let hints = AddrInfoHints {
            flags: self.hints,
            address: match self.family {
                4 => AddrFamily::Inet.into(),
                6 => AddrFamily::Inet6.into(),
                _ => 0,
            },
            // Otherwise each address comes once for each kind.
            socktype: SockType::Stream.into(),
            protocol: 0,
        };
        let found = dns_lookup::getaddrinfo(Some(host), None, Some(hints))?;
        let mut found: Vec<IpAddr> = found.flatten().map(|own| own.sockaddr.ip()).collect();
        match self.order {
            Order::Ipv4First => found.sort_by_key(IpAddr::is_ipv6),
            Order::Ipv6First => found.sort_by_key(IpAddr::is_ipv4),
            Order::Verbatim => {}
        }
        Ok(found)
    }
}

/// Warns once that something that isn't a name was looked up.
fn warn(hostname: &Value) -> Completion<()> {
    if HAS_WARNED.replace(true) {
        return Ok(());
    }
    let message = format!(
        "The provided hostname \"{}\" is not a valid hostname, and is supported in the dns module \
         solely for compatibility.",
        js::to_string(hostname)?
    );
    warning::deprecated(&message.into(), &"DEP0118".into(), Value::Undefined)
}

fn look_up(hostname: &Value, options: Options, reply: Reply) -> Completion<()> {
    let known = if js::to_boolean(hostname) {
        let host = js::to_string(hostname)?.to_string();
        let Some(ip) = ip_of(&host) else {
            let asked = host.clone();
            let family = options.family;
            let shared = std::sync::Arc::new(options);
            let own = shared.clone();
            let finish = move |found: Result<Vec<IpAddr>, LookupError>| {
                let found = found.map(|found| {
                    let family = |ip| if family == 0 { family_of(ip) } else { family };
                    let entries = found.iter().map(|ip| (ip.to_string().into(), family(ip)));
                    entries.collect()
                });
                let found = found.map_err(|error| system_failure(&error, "getaddrinfo", &host));
                shared.answer(reply, found)
            };
            reactor::perform("GETADDRINFOREQWRAP", move || own.find(&asked), finish);
            return Ok(());
        };
        vec![(hostname.clone(), family_of(&ip))]
    } else {
        warn(hostname)?;
        Vec::new()
    };
    if matches!(reply, Reply::Promise(_)) {
        options.answer(reply, Ok(known))?;
    } else {
        js::next_tick(move || options.answer(reply, Ok(known)));
    }
    Ok(())
}

/// The hostname that `lookup` got, which is checked unless there is none.
fn hostname_of<'c>(call: &'c Call<'_>) -> Completion<&'c Value> {
    let hostname = call.borrowed(0);
    if js::to_boolean(hostname) {
        check_name(hostname, "hostname")?;
    }
    Ok(hostname)
}

/// `lookup(hostname, options, callback)`.
fn lookup(call: &Call<'_>) -> Completion {
    let hostname = hostname_of(call)?;
    let given = call.borrowed(1);
    let is_callback = given.as_callable().is_some();
    let is_object = given.is_null() || given.as_object().is_some();
    let callback = if is_callback || (call.arguments.len() == 2 && !is_object) {
        given
    } else {
        call.borrowed(2)
    };
    let reply = Reply::callback(callback)?;
    let options = if is_callback {
        &Value::Undefined
    } else {
        given
    };
    look_up(hostname, Options::read(options, true)?, reply)?;
    Ok(Object::new().into())
}

/// `lookup(hostname, options)` of `node:dns/promises`.
pub(super) fn lookup_promise(call: &Call<'_>) -> Completion {
    let hostname = hostname_of(call)?;
    let options = Options::read(call.borrowed(1), false)?;
    let promise = js::Deferred::new();
    look_up(hostname, options, Reply::Promise(promise.clone()))?;
    Ok(promise.promise())
}

fn check_count(call: &Call<'_>, count: usize, names: &str) -> Completion<()> {
    if call.arguments.len() == count {
        return Ok(());
    }
    let message = format!("The {names} arguments must be specified");
    Err(js::coded_error(
        ErrorKind::Type,
        "ERR_MISSING_ARGS",
        &message,
    ))
}

/// The arguments that both forms of `lookupService` have: the address as given, and with the port.
fn service_address(call: &Call<'_>) -> Completion<(String, SocketAddr)> {
    let address = call.borrowed(0);
    let text = js::to_string(address)?.to_string();
    let Some(ip) = ip_of(&text) else {
        return Err(invalid_value("address", address, "is invalid"));
    };
    let port = call.borrowed(1);
    let number = match port {
        Value::Number(port) => Some(port.get()),
        Value::String(text) if !text.to_string().trim().is_empty() => Some(js::to_number(port)?),
        _ => None,
    };
    match number {
        Some(number) if number.fract() == 0.0 && (0.0..=f64::from(u16::MAX)).contains(&number) =>
        {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "in range"
            )]
            Ok((text, SocketAddr::new(ip, number as u16)))
        }
        _ => {
            let received = describe_received(port)?;
            let message = format!("Port should be >= 0 and < 65536.{received}.");
            let kind = ErrorKind::Range;
            Err(js::coded_error(kind, "ERR_SOCKET_BAD_PORT", &message))
        }
    }
}

fn find_service((address, socket): (String, SocketAddr), reply: Reply) {
    // NI_NAMEREQD, as Node.
    let flags = if cfg!(any(windows, target_vendor = "apple")) {
        4
    } else {
        8
    };
    let finish = move |found: Result<(String, String), LookupError>| {
        let found = found.map(|(host, service)| [host.into(), service.into()]);
        let found = found.map_err(|error| system_failure(&error, "getnameinfo", &address));
        reply.send(found, |[hostname, service]| {
            object([("hostname", hostname), ("service", service)]).into()
        })
    };
    let work = move || dns_lookup::getnameinfo(&socket, flags);
    reactor::perform("GETNAMEINFOREQWRAP", work, finish);
}

/// `lookupService(address, port, callback)`.
fn lookup_service(call: &Call<'_>) -> Completion {
    check_count(call, 3, "\"address\", \"port\", and \"callback\"")?;
    let address = service_address(call)?;
    check_function(call.borrowed(2), "callback")?;
    find_service(address, Reply::Callback(call.argument(2)));
    Ok(Object::new().into())
}

/// `lookupService(address, port)` of `node:dns/promises`.
pub(super) fn service_promise(call: &Call<'_>) -> Completion {
    check_count(call, 2, "\"address\" and \"port\"")?;
    let address = service_address(call)?;
    let promise = js::Deferred::new();
    find_service(address, Reply::Promise(promise.clone()));
    Ok(promise.promise())
}

/// Defines the functions of `node:dns`, which `util.promisify` knows the results of.
pub(super) fn define(exports: &Object) {
    let functions: [(&str, js::Code, [&str; 2]); 2] = [
        ("lookup", lookup, ["address", "family"]),
        ("lookupService", lookup_service, ["hostname", "service"]),
    ];
    for (name, code, names) in functions {
        let function = js::native_method(name, 3, code);
        if let Value::Object(function) = &function {
            let names = js::create_array_from_list(names.map(Into::into));
            let key = util::promises::names_key();
            function.define_value(key, names, Attributes::NONE);
        }
        exports.define_value(name, function, Attributes::ALL);
    }
}
