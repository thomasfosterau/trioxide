//! `node:dns` and `node:dns/promises`: the system's resolver, and one that asks name servers itself.

mod query;
mod resolver;
mod system;

use std::net::IpAddr;

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Throw, Value};

use crate::errors::{check_function, check_string, invalid_value};

const CODES: [(&str, &str); 24] = [
    ("NODATA", "ENODATA"),
    ("FORMERR", "EFORMERR"),
    ("SERVFAIL", "ESERVFAIL"),
    ("NOTFOUND", "ENOTFOUND"),
    ("NOTIMP", "ENOTIMP"),
    ("REFUSED", "EREFUSED"),
    ("BADQUERY", "EBADQUERY"),
    ("BADNAME", "EBADNAME"),
    ("BADFAMILY", "EBADFAMILY"),
    ("BADRESP", "EBADRESP"),
    ("CONNREFUSED", "ECONNREFUSED"),
    ("TIMEOUT", "ETIMEOUT"),
    ("EOF", "EOF"),
    ("FILE", "EFILE"),
    ("NOMEM", "ENOMEM"),
    ("DESTRUCTION", "EDESTRUCTION"),
    ("BADSTR", "EBADSTR"),
    ("BADFLAGS", "EBADFLAGS"),
    ("NONAME", "ENONAME"),
    ("BADHINTS", "EBADHINTS"),
    ("NOTINITIALIZED", "ENOTINITIALIZED"),
    ("LOADIPHLPAPI", "ELOADIPHLPAPI"),
    ("ADDRGETNETWORKPARAMS", "EADDRGETNETWORKPARAMS"),
    ("CANCELLED", "ECANCELLED"),
];

/// How the program hears of an answer.
enum Reply {
    Callback(Value),
    Promise(js::Deferred),
}

impl Reply {
    /// A checked callback.
    fn callback(function: &Value) -> Completion<Self> {
        check_function(function, "callback")?;
        Ok(Self::Callback(function.clone()))
    }

    /// Tells of an error, or of what a callback gets after `null` and a promise is resolved with.
    fn send<const N: usize>(
        self,
        outcome: Result<[Value; N], Object>,
        joined: impl FnOnce([Value; N]) -> Value,
    ) -> Completion {
        match (self, outcome) {
            (Self::Callback(function), Err(error)) => {
                js::call(&function, &Value::Undefined, &[error.into()])
            }
            (Self::Callback(function), Ok(values)) => {
                let values: Vec<_> = [Value::Null].into_iter().chain(values).collect();
                js::call(&function, &Value::Undefined, &values)
            }
            (Self::Promise(promise), outcome) => {
                match outcome {
                    Ok(values) => promise.resolve(joined(values)),
                    Err(error) => promise.reject(error.into()),
                }
                Ok(Value::Undefined)
            }
        }
    }
}

/// What a question ended with. The resolver of this module has no numbers for its errors.
fn failure(code: &str, errno: Option<i32>, syscall: &str, hostname: &str) -> Object {
    let mut message = format!("{syscall} {code}");
    if !hostname.is_empty() {
        message = format!("{message} {hostname}");
    }
    let error = js::error_object(ErrorKind::Error, &message);
    let errno = errno.map_or(Value::Undefined, Value::from);
    error.define_value("errno", errno, Attributes::ALL);
    error.define_value("code", code, Attributes::ALL);
    error.define_value("syscall", syscall, Attributes::ALL);
    if !hostname.is_empty() {
        error.define_value("hostname", hostname, Attributes::ALL);
    }
    error
}

/// The IP address that a text is, which may name the interface of an IPv6 one.
fn ip_of(text: &str) -> Option<IpAddr> {
    match text.split_once('%') {
        Some((ip, _)) => ip.parse().ok().filter(IpAddr::is_ipv6),
        None => text.parse().ok(),
    }
}

fn family_of(ip: &IpAddr) -> i32 {
    if ip.is_ipv4() { 4 } else { 6 }
}

/// An argument that has to be a String without null bytes.
fn check_name(value: &Value, name: &str) -> Completion<String> {
    let text = check_string(value, name)?.to_string();
    if text.contains('\0') {
        let reason = "must be a string without null bytes";
        return Err(invalid_value(name, value, reason));
    }
    Ok(text)
}

/// `ERR_INVALID_ARG_VALUE` for a value that is none of those listed.
fn not_one_of(value: &Value, name: &str, allowed: &str) -> Throw {
    invalid_value(name, value, &format!("must be one of: {allowed}"))
}

/// What both modules have besides `Resolver`.
fn define_common(exports: &Object) {
    exports.define_functions(&[
        ("getDefaultResultOrder", 0, system::default_order),
        ("setDefaultResultOrder", 1, system::set_default_order),
    ]);
    let own = js::native_method(
        "defaultResolverSetServers",
        1,
        resolver::set_default_servers,
    );
    exports.define_value("setServers", own, Attributes::ALL);
}

fn define_codes(exports: &Object) {
    for (name, code) in CODES {
        exports.define_value(name, code, Attributes::ALL);
    }
}

fn promises_object() -> Completion<Object> {
    Ok(crate::exports!({
        let exports = Object::new();
        exports.define_functions(&[
            ("lookup", 2, system::lookup_promise),
            ("lookupService", 2, system::service_promise),
        ]);
        exports.define_value("Resolver", resolver::class::<true>()?, Attributes::ALL);
        define_common(&exports);
        define_codes(&exports);
        resolver::define_shared::<true>(&exports);
        exports
    }))
}

/// `node:dns/promises`.
pub fn promises(_: &Call<'_>) -> Completion {
    Ok(promises_object()?.into())
}

/// `node:dns`.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(exports_object()?.into())
}

pub(crate) fn exports_object() -> Completion<Object> {
    Ok(crate::exports!({
        let exports = Object::new();
        system::define(&exports);
        exports.define_value("Resolver", resolver::class::<false>()?, Attributes::ALL);
        define_common(&exports);
        for (name, flag) in system::FLAGS {
            exports.define_value(name, flag, Attributes::ALL);
        }
        define_codes(&exports);
        resolver::define_shared::<false>(&exports);
        exports.define_value("promises", promises_object()?, Attributes::ALL);
        exports
    }))
}
