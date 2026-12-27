//! What a request says of where it comes from (Referrer Policy §8).

use trioxide_ecma::JsString;

use crate::{
    fetch::{headers::HeaderList, request::POLICIES},
    url::{Address, Part},
};

pub(super) fn is(url: &Address, part: Part, texts: &[&str]) -> bool {
    let own = url.get(part);
    own.as_ascii().is_some_and(|own| texts.contains(&own))
}

pub(super) fn is_http(url: &Address) -> bool {
    is(url, Part::Protocol, &["http:", "https:"])
}

pub(super) fn is_same_origin(one: &Address, other: &Address) -> bool {
    one.get(Part::Protocol) == other.get(Part::Protocol)
        && one.get(Part::Host) == other.get(Part::Host)
}

/// "Determine request's referrer". It is empty if there is none.
pub(super) fn referrer_for(referrer: &JsString, policy: &str, url: &Address) -> JsString {
    let source = Address::parse(referrer, None).filter(is_http);
    let Some(source) = source else {
        return JsString::empty();
    };
    let origin = format!("{}/", source.get(Part::Origin));
    let full = format!(
        "{}//{}{}{}",
        source.get(Part::Protocol),
        source.get(Part::Host),
        source.get(Part::Pathname),
        source.get(Part::Search),
    );
    let full = if full.len() > 4096 {
        origin.clone()
    } else {
        full
    };
    let is_same = is_same_origin(&source, url);
    let is_downgrade = is_trustworthy(&source) && !is_trustworthy(url);
    let shown = match policy {
        "no-referrer" => None,
        "no-referrer-when-downgrade" => (!is_downgrade).then_some(full),
        "same-origin" => is_same.then_some(full),
        "origin" => Some(origin),
        "strict-origin" => (!is_downgrade).then_some(origin),
        "origin-when-cross-origin" => Some(if is_same { full } else { origin }),
        "unsafe-url" => Some(full),
        _ if is_same => Some(full),
        _ => (!is_downgrade).then_some(origin),
    };
    shown.unwrap_or_default().into()
}

fn is_trustworthy(url: &Address) -> bool {
    if is(url, Part::Protocol, &["https:", "data:"]) {
        return true;
    }
    let host = url.get(Part::Hostname).to_string();
    // The parser made any address of version 4 four numbers.
    let is_loopback = || {
        host.parse()
            .is_ok_and(|it: std::net::Ipv4Addr| it.octets()[0] == 127)
    };
    host == "localhost" || host.ends_with(".localhost") || host == "[::1]" || is_loopback()
}

/// The policy that a response sets for the requests after it.
pub(super) fn policy_of(headers: &HeaderList) -> Option<&'static str> {
    let header = headers.get(&"referrer-policy".into())?;
    let header = header.to_string().to_lowercase();
    header.rsplit(',').find_map(|policy| {
        let policy = policy.trim();
        let mut known = POLICIES.iter().filter(|it| !it.is_empty());
        known.find(|it| **it == policy).copied()
    })
}

#[cfg(test)]
mod tests {
    use trioxide_ecma::JsString;

    use super::{Address, referrer_for};

    #[test]
    fn referrers_follow_their_policy() {
        let shown = |policy: &str, to: &str| {
            let to = Address::parse(&JsString::from(to), None);
            let from = "https://user@a.test/path?x#y".into();
            to.map(|to| referrer_for(&from, policy, &to).to_string())
        };
        let full = Some("https://a.test/path?x".to_owned());
        let origin = Some("https://a.test/".to_owned());
        assert_eq!(shown("", "https://a.test/other"), full);
        assert_eq!(shown("", "https://b.test/"), origin);
        assert_eq!(shown("", "http://b.test/"), Some(String::new()));
        assert_eq!(shown("strict-origin", "http://127.0.0.1/"), origin);
        assert_eq!(shown("unsafe-url", "http://b.test/"), full);
    }
}
