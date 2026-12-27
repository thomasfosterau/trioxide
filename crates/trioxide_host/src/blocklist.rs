//! `SocketAddress` and `BlockList` of `node:net`.

use std::{
    cell::RefCell,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
};

use trioxide_ecma::{
    self as js, Attributes, Call, Code, Completion, ErrorKind, Method, Object, Throw, Value,
};
use url::Url;

use crate::{
    common::{needs_new, object, show_as},
    errors::{
        check_integer, check_object, check_string, describe_received, invalid_type, invalid_value,
    },
    optional::provide_part,
};

/// What a `SocketAddress` has.
#[derive(Debug, Clone, Copy)]
struct Address {
    ip: IpAddr,
    port: u16,
    flow_label: f64,
}

/// The IPv6 address for one of IPv4, which counts as the same.
fn wide(ip: IpAddr) -> u128 {
    match ip {
        IpAddr::V4(ip) => ip.to_ipv6_mapped().to_bits(),
        IpAddr::V6(ip) => ip.to_bits(),
    }
}

/// Whether one address can be before another: of two families, only those that IPv6 has of IPv4.
fn is_comparable(one: IpAddr, other: IpAddr) -> bool {
    let is_mapped = |ip: Ipv6Addr| ip.to_ipv4_mapped().is_some();
    match (one, other) {
        (IpAddr::V4(_), IpAddr::V6(ip)) | (IpAddr::V6(ip), IpAddr::V4(_)) => is_mapped(ip),
        _ => true,
    }
}

/// An address as `inet_ntop` gives it.
fn text_of(ip: IpAddr) -> String {
    match ip {
        // The addresses that were once meant for those of IPv4.
        IpAddr::V6(ip) if (1 << 16..1 << 32).contains(&ip.to_bits()) => {
            let [.., a, b, c, d] = ip.octets();
            format!("::{}", Ipv4Addr::new(a, b, c, d))
        }
        ip => ip.to_string(),
    }
}

const fn family_of(ip: IpAddr) -> &'static str {
    match ip {
        IpAddr::V4(_) => "ipv4",
        IpAddr::V6(_) => "ipv6",
    }
}

/// Reads an address of a family. That of an interface can name it, which isn't kept.
fn parse(text: &str, is_v6: bool) -> Option<IpAddr> {
    if is_v6 {
        let text = text.split('%').next().unwrap_or("");
        text.parse().ok().map(IpAddr::V6)
    } else {
        text.parse().ok().map(IpAddr::V4)
    }
}

/// What a `BlockList` blocks.
#[derive(Debug, Clone, Copy)]
enum Rule {
    Address(IpAddr),
    Range(IpAddr, IpAddr),
    Subnet(IpAddr, u32),
}

impl Rule {
    fn blocks(self, ip: IpAddr) -> bool {
        match self {
            Self::Address(own) => is_comparable(ip, own) && wide(ip) == wide(own),
            Self::Range(from, to) => {
                is_comparable(ip, from)
                    && wide(ip) >= wide(from)
                    && is_comparable(ip, to)
                    && wide(ip) <= wide(to)
            }
            Self::Subnet(network, prefix) => {
                if network.is_ipv4() && !is_comparable(ip, network) {
                    return false;
                }
                let bits = if network.is_ipv4() { 32 } else { 128 };
                let start = |ip| wide(ip).unbounded_shr(bits - prefix);
                start(ip) == start(network)
            }
        }
    }

    fn describe(self) -> String {
        let label = |ip: IpAddr| {
            let family = if ip.is_ipv4() { "IPv4" } else { "IPv6" };
            format!("{family} {}", text_of(ip))
        };
        match self {
            Self::Address(own) => format!("Address: {}", label(own)),
            Self::Range(from, to) => format!("Range: {}-{}", label(from), text_of(to)),
            Self::Subnet(network, prefix) => format!("Subnet: {}/{prefix}", label(network)),
        }
    }

    /// Finds a rule in a text that [`describe`](Self::describe) can have made.
    fn read(text: &str) -> Option<Self> {
        let kinds = ["Address", "Range", "Subnet"];
        let find = |kind: &str| Some((text.find(&format!("{kind}: IPv"))?, kind.len()));
        let (start, length) = kinds.into_iter().filter_map(find).min()?;
        let (kind, rest) = text[start..].split_at(length);
        let rest = rest.strip_prefix(": IPv")?;
        let is_v6 = rest.starts_with('6');
        let rest = rest.strip_prefix(['4', '6'])?.strip_prefix(' ')?;
        let is_address = |c: char| c.is_ascii_hexdigit() || c == ':' || c == '.';
        let split = |text| -> (&str, &str) {
            let end = str::find(text, |c| !is_address(c)).unwrap_or(text.len());
            text.split_at(end)
        };
        let (first, rest) = split(rest);
        let first = parse(first, is_v6)?;
        match kind {
            "Address" => Some(Self::Address(first)),
            "Range" => {
                let last = split(rest.strip_prefix('-')?).0;
                Some(Self::Range(first, parse(last, is_v6)?))
            }
            _ => {
                let rest = rest.strip_prefix('/')?;
                let digits = rest.bytes().take(3).take_while(u8::is_ascii_digit).count();
                Some(Self::Subnet(first, rest[..digits].parse().ok()?))
            }
        }
    }
}

type Rules = RefCell<Vec<Rule>>;

/// The two classes for a thread, with their prototypes.
struct Classes {
    address: (Object, Object),
    list: (Object, Object),
}

fn with_classes<T>(read: impl FnOnce(&Classes) -> T) -> T {
    thread_local!(static CLASSES: Classes = make_classes().expect("they extend nothing"));
    CLASSES.with(read)
}

fn invalid_receiver() -> Throw {
    js::type_error("Illegal invocation")
}

fn address<'c>(call: &'c Call<'_>) -> Completion<&'c Address> {
    js::host_data(call.this).ok_or_else(invalid_receiver)
}

fn rules<'c>(call: &'c Call<'_>) -> Completion<&'c Rules> {
    js::host_data(call.this).ok_or_else(invalid_receiver)
}

fn check_port(port: &Value, name: &str) -> Completion<u16> {
    let number = match port {
        Value::Number(number) => Some(number.get()),
        Value::String(text) if !text.to_string().trim().is_empty() => Some(js::to_number(port)?),
        _ => None,
    };
    if let Some(number) = number
        && js::is_integer(number)
        && let Ok(port) = u16::try_from(js::to_uint32(&number.into())?)
        && f64::from(port).total_cmp(&(number + 0.0)).is_eq()
    {
        return Ok(port);
    }
    let received = describe_received(port)?;
    let message = format!("{name} should be >= 0 and < 65536.{received}.");
    Err(js::coded_error(
        ErrorKind::Range,
        "ERR_SOCKET_BAD_PORT",
        &message,
    ))
}

/// An option, or `undefined` if there are none.
fn option(options: &Value, name: &str) -> Completion {
    if options.is_undefined() {
        return Ok(Value::Undefined);
    }
    js::get_v(options, &name.into())
}

/// The address of a text and a family, as the program gives them.
fn read_address(text: &Value, family: &Value) -> Completion<IpAddr> {
    let is_v6 = match family {
        Value::Undefined => false,
        Value::String(name) => match name.to_string().to_lowercase().as_str() {
            "ipv4" => false,
            "ipv6" => true,
            _ => return Err(invalid_value("options.family", family, "is invalid")),
        },
        _ => return Err(invalid_value("options.family", family, "is invalid")),
    };
    if text.is_undefined() {
        return Ok(if is_v6 {
            Ipv6Addr::UNSPECIFIED.into()
        } else {
            Ipv4Addr::LOCALHOST.into()
        });
    }
    let text = check_string(text, "options.address")?.to_string();
    parse(&text, is_v6).ok_or_else(|| {
        js::coded_error(
            ErrorKind::Error,
            "ERR_INVALID_ADDRESS",
            "Invalid socket address",
        )
    })
}

fn construct_address(call: &Call<'_>) -> Completion {
    needs_new(call, "SocketAddress")?;
    let options = call.borrowed(0);
    if !options.is_undefined() {
        check_object(options, "options")?;
    }
    let (family, text) = (option(options, "family")?, option(options, "address")?);
    let (port, flow_label) = (option(options, "port")?, option(options, "flowlabel")?);
    // Of several mistakes, the one in the address comes last, but for its family and type.
    let ip = read_address(&text, &family);
    if let Err(error) = &ip
        && !matches!(text, Value::String(_))
    {
        return Err(error.clone());
    }
    let port = match &port {
        Value::Undefined => 0,
        port => check_port(port, "options.port")?,
    };
    let flow_label = match &flow_label {
        Value::Undefined => 0.0,
        label => check_integer(label, "options.flowlabel", 0.0, f64::from(u32::MAX))?,
    };
    let own = Address {
        ip: ip?,
        port,
        flow_label,
    };
    let prototype = js::prototype_for(call, &with_classes(|classes| classes.address.1.clone()))?;
    Ok(js::host_object(&prototype.into(), Box::new(own)).into())
}

fn is_deep(call: &Call<'_>) -> Completion<bool> {
    Ok(js::to_number(call.borrowed(0))? < 0.0)
}

fn custom() -> js::Symbol {
    js::shared_symbol("nodejs.util.inspect.custom")
}

const PROPERTIES: [(&str, Code); 4] = [
    ("address", |call| Ok(text_of(address(call)?.ip).into())),
    ("port", |call| Ok(f64::from(address(call)?.port).into())),
    ("family", |call| Ok(family_of(address(call)?.ip).into())),
    ("flowlabel", |call| {
        let own = address(call)?;
        Ok(if own.ip.is_ipv6() {
            own.flow_label
        } else {
            0.0
        }
        .into())
    }),
];

fn address_object(call: &Call<'_>) -> Completion<Object> {
    let shown = Object::new();
    for (name, _) in PROPERTIES {
        let value = js::get_v(call.this, &name.into())?;
        shown.define_value(name, value, Attributes::ALL);
    }
    Ok(shown)
}

fn make_address_class() -> Completion<(Object, Object)> {
    let made = js::native_class("SocketAddress", 0, None, construct_address)?;
    let (class, prototype) = &made;
    class.define_methods(&[
        ("isSocketAddress", 1, |call| {
            Ok(js::host_data::<Address>(call.borrowed(0)).is_some().into())
        }),
        ("parse", 1, parse_address),
    ]);
    for (name, get) in PROPERTIES {
        prototype.define_accessor(name, get, None, Attributes::CONFIGURABLE);
    }
    prototype.define_methods(&[("toJSON", 0, |call| Ok(address_object(call)?.into()))]);
    prototype.define_symbol_method(custom(), 3, |call| {
        if is_deep(call)? {
            return Ok("[SocketAddress]".into());
        }
        show_as("SocketAddress", &address_object(call)?, call)
    });
    Ok(made)
}

fn create_address(own: Address) -> Value {
    let prototype = with_classes(|classes| Value::from(&classes.address.1));
    js::host_object(&prototype, Box::new(own)).into()
}

/// `SocketAddress.parse(input)`
fn parse_address(call: &Call<'_>) -> Completion {
    let input = check_string(call.borrowed(0), "input")?;
    let Ok(url) = Url::parse(&format!("http://{input}")) else {
        return Ok(Value::Undefined);
    };
    let ip = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.into(),
        Some(url::Host::Ipv6(ip)) => ip.into(),
        _ => return Ok(Value::Undefined),
    };
    Ok(create_address(Address {
        ip,
        port: url.port().unwrap_or(0),
        flow_label: 0.0,
    }))
}

/// An address that is a `SocketAddress`, or a text with a family.
fn to_address(address: &Value, family: &Value, name: &str) -> Completion<IpAddr> {
    if let Some(own) = js::host_data::<Address>(address) {
        return Ok(own.ip);
    }
    check_string(address, name)?;
    if !family.is_undefined() {
        check_string(family, "family")?;
    }
    read_address(address, family)
}

/// Adds a rule, before the others.
fn add(call: &Call<'_>, rule: Rule) -> Completion {
    rules(call)?.borrow_mut().insert(0, rule);
    Ok(Value::Undefined)
}

fn new_range(from: IpAddr, to: IpAddr, start: &Value) -> Completion<Rule> {
    if is_comparable(from, to) && wide(from) > wide(to) {
        let start = match js::host_data::<Address>(start) {
            Some(_) => start.clone(),
            None => create_address(Address {
                ip: from,
                port: 0,
                flow_label: 0.0,
            }),
        };
        return Err(invalid_value("start", &start, "must come before end"));
    }
    Ok(Rule::Range(from, to))
}

fn new_subnet(network: IpAddr, prefix: &Value) -> Completion<Rule> {
    let most = if network.is_ipv4() { 32.0 } else { 128.0 };
    check_integer(prefix, "prefix", 0.0, most)?;
    Ok(Rule::Subnet(network, js::to_uint32(prefix)?))
}

fn check(call: &Call<'_>) -> Completion {
    let own = rules(call)?;
    let address = call.borrowed(0);
    let ip = if let Some(address) = js::host_data::<Address>(address) {
        address.ip
    } else {
        let text = check_string(address, "address")?.to_string();
        let family = match call.borrowed(1) {
            Value::Undefined => "ipv4".to_owned(),
            family => check_string(family, "family")?.to_string().to_lowercase(),
        };
        let ip = match family.as_str() {
            "ipv4" => parse(&text, false),
            "ipv6" => parse(&text, true),
            _ => None,
        };
        let Some(ip) = ip else {
            return Ok(false.into());
        };
        ip
    };
    let is_blocked = own.borrow().iter().any(|rule| rule.blocks(ip));
    Ok(is_blocked.into())
}

fn described(call: &Call<'_>) -> Completion {
    let all: Vec<Value> = {
        let rules = rules(call)?.borrow();
        rules.iter().map(|rule| rule.describe().into()).collect()
    };
    Ok(js::create_array_from_list(all).into())
}

/// `fromJSON(data)`: adds the rules of a list of texts, or of one that is JSON.
fn from_json(call: &Call<'_>) -> Completion {
    let data = match call.borrowed(0) {
        text @ Value::String(_) => {
            let json = js::host_global_at(js::site!("JSON"))?;
            Method::member(&json, js::site!("parse"))?
                .call(std::slice::from_ref(text), "JSON.parse")?
        }
        data => data.clone(),
    };
    let all = if js::is_array(&data)? {
        js::iterable_to_list(&data, "data")?
    } else {
        vec![Value::Undefined]
    };
    if !all.iter().all(|item| matches!(item, Value::String(_))) {
        return Err(invalid_type("data", "of type string or string[]", &data));
    }
    for item in &all {
        let Some(rule) = Rule::read(&js::to_string(item)?.to_string()) else {
            continue;
        };
        // They have to be right, as those that the methods get.
        let rule = match rule {
            Rule::Address(_) => rule,
            Rule::Range(from, to) => new_range(from, to, &Value::Undefined)?,
            Rule::Subnet(network, prefix) => new_subnet(network, &prefix.into())?,
        };
        add(call, rule)?;
    }
    Ok(Value::Undefined)
}

fn make_list_class() -> Completion<(Object, Object)> {
    let made = js::native_class("BlockList", 0, None, |call| {
        needs_new(call, "BlockList")?;
        let default = with_classes(|classes| classes.list.1.clone());
        let prototype = js::prototype_for(call, &default)?;
        Ok(js::host_object(&prototype.into(), Box::new(Rules::default())).into())
    })?;
    let (class, prototype) = &made;
    class.define_methods(&[("isBlockList", 1, |call| {
        Ok(js::host_data::<Rules>(call.borrowed(0)).is_some().into())
    })]);
    prototype.define_methods(&[
        ("addAddress", 1, |call| {
            let ip = to_address(call.borrowed(0), call.borrowed(1), "address")?;
            add(call, Rule::Address(ip))
        }),
        ("addRange", 2, |call| {
            let start = call.borrowed(0);
            let from = to_address(start, call.borrowed(2), "start")?;
            let to = to_address(call.borrowed(1), call.borrowed(2), "end")?;
            add(call, new_range(from, to, start)?)
        }),
        ("addSubnet", 2, |call| {
            let network = to_address(call.borrowed(0), call.borrowed(2), "network")?;
            add(call, new_subnet(network, call.borrowed(1))?)
        }),
        ("check", 1, check),
        ("toJSON", 0, |call| js::get_v(call.this, &js::key!("rules"))),
        ("fromJSON", 1, from_json),
    ]);
    prototype.define_accessor("rules", described, None, Attributes::CONFIGURABLE);
    prototype.define_symbol_method(custom(), 3, |call| {
        if is_deep(call)? {
            return Ok("[BlockList]".into());
        }
        let rules = js::get_v(call.this, &js::key!("rules"))?;
        show_as("BlockList", &object([("rules", rules)]), call)
    });
    Ok(made)
}

fn make_classes() -> Completion<Classes> {
    Ok(Classes {
        address: make_address_class()?,
        list: make_list_class()?,
    })
}

/// The part of `node:net` with these classes.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        let part = with_classes(|classes| {
            object([
                ("BlockList", (&classes.list.0).into()),
                ("SocketAddress", (&classes.address.0).into()),
            ])
        });
        provide_part("blocklist".into(), (&part).into());
        part
    });
    Ok(made.into())
}
