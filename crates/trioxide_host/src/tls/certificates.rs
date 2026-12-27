//! What the certificates of a connection say, for the programs that ask.

use rustls::pki_types::CertificateDer;
use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Throw, Value};

use super::options::{held, is_view, listed, text_of};
use crate::{
    access::{call, get},
    x509::{Certificate, canonical_ip, from_pem},
};

/// The certificates in the options that a connection trusts, which are in the option `ca` or in a
/// secure context.
fn authorities(own: &Value) -> Completion<Vec<Certificate>> {
    let mut found = Vec::new();
    if js::to_boolean(own) {
        let is_context = !js::is_array(own)? && !matches!(own, Value::String(_)) && !is_view(own);
        if is_context {
            found = from_pem(held(own)?.ca.as_deref().unwrap_or_default());
        } else {
            for it in listed(own)? {
                found.extend(from_pem(&text_of(&it, "options.ca")?));
            }
        }
    }
    let found = found.iter();
    Ok(found.filter_map(|der| Certificate::read(der)).collect())
}

/// The first certificate of a chain as an object, with those of its issuers if it's to be
/// detailed.
pub(super) fn describe(
    chain: &[CertificateDer<'_>],
    known: &Value,
    is_detailed: bool,
) -> Completion<Object> {
    let mut chain = chain.iter();
    let Some(mut own) = chain.next().and_then(|der| Certificate::read(der)) else {
        return Ok(Object::new());
    };
    let first = own.to_legacy();
    if !is_detailed {
        return Ok(first);
    }
    let mut others: Vec<_> = chain.filter_map(|der| Certificate::read(der)).collect();
    others.extend(authorities(known)?);
    let mut shown = first.clone();
    loop {
        let (issuer, next) = if own.is_issued_by(&own) {
            (shown.clone(), None)
        } else if let Some(index) = others.iter().position(|it| own.is_issued_by(it)) {
            let issuer = others.remove(index);
            (issuer.to_legacy(), Some(issuer))
        } else {
            return Ok(first);
        };
        shown.define_value("issuerCertificate", issuer.clone(), Attributes::ALL);
        let Some(next) = next else {
            return Ok(first);
        };
        (own, shown) = (next, issuer);
    }
}

fn without_dot(host: &str) -> &str {
    host.strip_suffix('.').unwrap_or(host)
}

/// Whether a name of a certificate, maybe with a `*` in its first label, is a host's.
fn matches(host: &str, pattern: &str) -> bool {
    let [host, pattern] = [host, pattern].map(|it| without_dot(it).to_ascii_lowercase());
    let own: Vec<_> = host.split('.').collect();
    let parts: Vec<_> = pattern.split('.').collect();
    let is_name = |part: &&str| !part.is_empty() && part.bytes().all(|it| it.is_ascii_graphic());
    if own.len() != parts.len() || !parts.iter().all(is_name) || own[1..] != parts[1..] {
        return false;
    }
    let (first, start) = (own[0], parts[0]);
    let Some((before, after)) = start.split_once('*').filter(|_| !start.contains("xn--")) else {
        return first == start;
    };
    if after.contains('*') || parts.len() <= 2 {
        return false;
    }
    let rest = first.strip_prefix(before);
    rest.is_some_and(|rest| rest.ends_with(after))
}

fn invalid_names() -> Throw {
    js::coded_error(
        ErrorKind::Syntax,
        "ERR_TLS_CERT_ALTNAME_FORMAT",
        "Invalid subject alternative name string",
    )
}

/// The names of a certificate, some of them in quotes as in JSON.
fn alternatives(text: &str) -> Completion<Vec<String>> {
    let mut names = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let mut name = String::new();
        loop {
            let end = rest.find([',', '"']).unwrap_or(rest.len());
            name.push_str(&rest[..end]);
            rest = &rest[end..];
            if !rest.starts_with('"') {
                break;
            }
            let mut is_escaped = true;
            let end = rest.find(|it| {
                let ends = it == '"' && !is_escaped;
                is_escaped = it == '\\' && !is_escaped;
                ends
            });
            let (quoted, after) = rest.split_at(end.ok_or_else(invalid_names)? + 1);
            let json = js::host_global_at(js::site!("JSON"))?;
            let parse = || Ok(call!(&json, "parse", quoted));
            let parsed = parse().map_err(|_: Throw| invalid_names())?;
            name.push_str(&js::to_string(&parsed)?.to_string());
            rest = after;
        }
        names.push(name);
        // The comma and what is after it, which is a space.
        let mut after = rest.chars();
        after.by_ref().take(2).for_each(drop);
        rest = after.as_str();
    }
    Ok(names)
}

/// An IP address as it's usually written, with the longest zeros left out.
fn shorten(address: &str) -> String {
    let Some(ip) = canonical_ip(address) else {
        return address.to_owned();
    };
    let ip = ip.to_ascii_lowercase();
    let groups: Vec<_> = ip.split(':').collect();
    let mut longest = 0..1;
    let mut start = 0;
    for run in groups.chunk_by(|a, b| *a == "0" && *b == "0") {
        if run[0] == "0" && run.len() > longest.len() {
            longest = start..start + run.len();
        }
        start += run.len();
    }
    if longest.len() < 2 {
        return ip;
    }
    let (before, after) = (&groups[..longest.start], &groups[longest.end..]);
    format!("{}::{}", before.join(":"), after.join(":"))
}

/// Why a certificate, as `getPeerCertificate()` returns it, isn't a host's, if it isn't.
fn mismatch(host: &str, cert: &Value) -> Completion<Option<String>> {
    let subject = get!(cert, "subject");
    let shown = get!(cert, "subjectaltname");
    let (shown, names) = if js::to_boolean(&shown) {
        let shown = js::to_string(&shown)?.to_string();
        let names = alternatives(&shown)?;
        (shown, names)
    } else {
        (String::new(), Vec::new())
    };
    let of_kind = |kind| -> Vec<&str> {
        let names = names.iter();
        names.filter_map(|name| name.strip_prefix(kind)).collect()
    };
    let bracketed = host.strip_prefix('[').and_then(|it| it.strip_suffix(']'));
    let bracketed = bracketed.filter(|it| it.contains(':'));
    if let Some(ip) = canonical_ip(bracketed.unwrap_or(host)) {
        let ips = of_kind("IP Address:");
        let has_it = ips.iter().any(|it| canonical_ip(it).as_ref() == Some(&ip));
        return Ok((!has_it).then(|| {
            let ips: Vec<_> = ips.into_iter().map(shorten).collect();
            format!("IP: {host} is not in the cert's list: {}", ips.join(", "))
        }));
    }
    let hosts = of_kind("DNS:");
    if !hosts.is_empty() {
        let has_it = hosts.iter().any(|name| matches(host, name));
        return Ok(
            (!has_it).then(|| format!("Host: {host}. is not in the cert's altnames: {shown}"))
        );
    }
    // The name of the subject only counts without others.
    let common = if subject.is_nullish() {
        Value::Undefined
    } else {
        get!(&subject, "CN")
    };
    if !js::to_boolean(&common) {
        return Ok(Some("Cert does not contain a DNS name".to_owned()));
    }
    for name in listed(&common)? {
        if js::to_boolean(&name) && matches(host, &js::to_string(&name)?.to_string()) {
            return Ok(None);
        }
    }
    let common = js::to_string(&common)?;
    Ok(Some(format!("Host: {host}. is not cert's CN: {common}")))
}

/// The error if a certificate isn't a host's.
fn check_server_identity(call: &Call<'_>) -> Completion {
    let cert = call.borrowed(1);
    let host = js::to_string(call.borrowed(0))?.to_string();
    let host = without_dot(&host);
    let Some(reason) = mismatch(host, cert)? else {
        return Ok(Value::Undefined);
    };
    let message = format!("Hostname/IP does not match certificate's altnames: {reason}");
    let code = "ERR_TLS_CERT_ALTNAME_INVALID";
    let error = js::coded_error(ErrorKind::Error, code, &message).into_value();
    if let Some(error) = error.as_object() {
        error.define_value("reason", reason, Attributes::ALL);
        error.define_value("host", host, Attributes::ALL);
        error.define_value("cert", cert.clone(), Attributes::ALL);
    }
    Ok(error)
}

/// `internal/tls/certificates`.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(own().into())
}

fn own() -> Object {
    crate::exports!({
        let exports = Object::new();
        exports.define_functions(&[("checkServerIdentity", 2, check_server_identity)]);
        exports
    })
}

/// `tls.checkServerIdentity`.
pub(super) fn identity_check() -> Completion {
    Ok(get!(&own().into(), "checkServerIdentity"))
}

#[cfg(test)]
mod tests {
    use super::{matches, shorten};

    #[test]
    fn a_star_is_for_a_part_of_the_first_label() {
        for (host, pattern, expected) in [
            ("a.example.com", "*.EXAMPLE.com.", true),
            ("a.b.example.com", "*.example.com", false),
            ("example.com", "*.com", false),
            ("foobar.example.com", "f*r.example.com", true),
            ("ab.example.com", "ab*b.example.com", false),
            ("a.example.com", "**.example.com", false),
            ("xn--a.example.com", "xn--*.example.com", false),
            ("a.example.com", "", false),
        ] {
            assert_eq!(matches(host, pattern), expected, "{host} {pattern}");
        }
    }

    #[test]
    fn addresses_leave_out_the_first_of_the_longest_zeros() {
        for (address, expected) in [
            ("127.0.0.1", "127.0.0.1"),
            ("0:0:0:0:0:0:0:1", "::1"),
            ("FE80:0:0:0:0:0:0:0", "fe80::"),
            ("1:0:0:2:0:0:3:4", "1::2:0:0:3:4"),
            ("1:0:2:3:4:5:6:7", "1:0:2:3:4:5:6:7"),
            ("no address", "no address"),
        ] {
            assert_eq!(shorten(address), expected);
        }
    }
}
