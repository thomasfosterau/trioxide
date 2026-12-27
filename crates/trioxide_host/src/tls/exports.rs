//! What `node:tls` exports, and what other modules of the library need of it.

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Value};

use super::{
    connect::connect,
    listener::initialize,
    options::{self, DEFAULT_CIPHERS, SUITES, is_view, show_held, unsupported},
    socket::classes,
};
use crate::{
    access::{call, get, put},
    buffer,
    errors::{check_string, invalid_value},
    optional,
};

fn ciphers() -> Value {
    let mut names: Vec<_> = SUITES
        .iter()
        .map(|(name, _)| name.to_ascii_lowercase())
        .collect();
    names.sort();
    js::create_array_from_list(names.into_iter().map(Value::from)).into()
}

/// Mozilla's authorities, and those that the user adds with `NODE_EXTRA_CA_CERTS`.
fn certificates(call: &Call<'_>) -> Completion {
    let kind = match call.borrowed(0) {
        Value::Undefined => "default".to_owned(),
        kind => check_string(kind, "type")?.to_string(),
    };
    let roots = optional::required_part(&js::text!("rootCertificates"), "tls.rootCertificates")?;
    let extra = || Ok(call!(&roots, "extra"));
    match &*kind {
        "default" => {
            let mut all = js::create_list_from_array_like(&get!(&roots, "bundled"))?;
            all.extend(js::create_list_from_array_like(&extra()?)?);
            let object = js::host_global_at(js::site!("Object"))?;
            Ok(call!(&object, "freeze", js::create_array_from_list(all)))
        }
        "bundled" => Ok(get!(&roots, "bundled")),
        "extra" => extra(),
        "system" => Err(unsupported("tls.getCACertificates('system')")),
        _ => Err(invalid_value("type", call.borrowed(0), "is invalid")),
    }
}

/// `convertALPNProtocols(protocols, out)`: sets `out.ALPNProtocols` to protocols as TLS has them,
/// each after its length.
fn convert_protocols(call: &Call<'_>) -> Completion {
    let (protocols, out) = (call.borrowed(0), call.borrowed(1));
    let bytes = if js::is_array(protocols)? {
        let mut bytes = Vec::new();
        let list = js::create_list_from_array_like(protocols)?;
        for (index, protocol) in list.iter().enumerate() {
            let name = match js::with_bytes(protocol, <[u8]>::to_vec) {
                Some(name) => name,
                None => js::to_string(protocol)?.to_string().into_bytes(),
            };
            let Ok(length) = u8::try_from(name.len()) else {
                let message = format!(
                    "The byte length of the protocol at index {index} exceeds the maximum length. It must be <= 255. Received {}",
                    name.len()
                );
                return Err(js::coded_error(
                    js::ErrorKind::Range,
                    "ERR_OUT_OF_RANGE",
                    &message,
                ));
            };
            bytes.push(length);
            bytes.extend(name);
        }
        Some(bytes)
    } else {
        js::with_bytes(protocols, <[u8]>::to_vec).filter(|_| is_view(protocols))
    };
    if let Some(bytes) = bytes {
        put!(out, "ALPNProtocols", buffer::create(bytes));
    }
    Ok(Value::Undefined)
}

fn check_identity(call: &Call<'_>) -> Completion {
    let part = optional::required_part(&js::text!("certificates"), "tls.checkServerIdentity")?;
    Ok(call!(
        &part,
        "checkServerIdentity",
        call.argument(0),
        call.argument(1)
    ))
}

fn create_server(call: &Call<'_>) -> Completion {
    let class = (&classes()?.server.constructor).into();
    js::evaluate_new(&class, &[call.argument(0), call.argument(1)], "Server")
}

/// `node:tls`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        exports.define_value("CLIENT_RENEG_LIMIT", 3, Attributes::ALL);
        exports.define_value("CLIENT_RENEG_WINDOW", 600, Attributes::ALL);
        exports.define_value("DEFAULT_CIPHERS", DEFAULT_CIPHERS, Attributes::ALL);
        exports.define_value("DEFAULT_ECDH_CURVE", "auto", Attributes::ALL);
        exports.define_value("DEFAULT_MIN_VERSION", "TLSv1.2", Attributes::ALL);
        exports.define_value("DEFAULT_MAX_VERSION", "TLSv1.3", Attributes::ALL);
        exports.define_functions(&[("getCiphers", 0, |_| Ok(ciphers()))]);
        let roots = optional::part(&js::text!("rootCertificates"));
        let roots = if roots.is_undefined() {
            roots
        } else {
            get!(&roots, "bundled")
        };
        exports.define_value("rootCertificates", roots, Attributes::ALL);
        exports.define_functions(&[
            ("getCACertificates", 0, certificates),
            ("setDefaultCACertificates", 1, |_| {
                Err(unsupported("tls.setDefaultCACertificates()"))
            }),
            ("convertALPNProtocols", 2, convert_protocols),
        ]);
        let part = optional::part(&js::text!("certificates"));
        let check = if part.is_undefined() {
            js::native_method("checkServerIdentity", 2, check_identity)
        } else {
            get!(&part, "checkServerIdentity")
        };
        exports.define_value("checkServerIdentity", check, Attributes::ALL);
        exports.define_functions(&[("createSecureContext", 1, options::create)]);
        let classes = classes()?;
        for (name, class) in [
            ("SecureContext", &classes.context),
            ("TLSSocket", &classes.socket),
            ("Server", &classes.server),
        ] {
            exports.define_value(name, &class.constructor, Attributes::ALL);
        }
        exports.define_functions(&[("createServer", 2, create_server), ("connect", 0, connect)]);
        exports
    });
    Ok(exports.into())
}

/// `internal/tls/client`.
pub fn client_exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        exports.define_functions(&[("connect", 0, connect)]);
        exports
    });
    Ok(exports.into())
}

/// `internal/tls/options`.
pub fn option_exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        exports.define_functions(&[("held", 1, show_held)]);
        exports
    });
    Ok(exports.into())
}

/// `internal/tls/server`.
pub fn server_exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        let server = &classes()?.server.constructor;
        exports.define_value("Server", server, Attributes::ALL);
        exports.define_functions(&[("initialize", 2, initialize)]);
        exports
    });
    Ok(exports.into())
}
