//! `native:url`: the WHATWG URL Standard, by the `url` crate.

use trioxide_ecma::{self as js, Call, Completion, Value};
use url::{Url, form_urlencoded, quirks};

/// The parts of a URL in the order `node:url` keeps them.
fn parts(url: &Url) -> Value {
    js::create_array_from_list([
        quirks::href(url).into(),
        quirks::origin(url).into(),
        quirks::protocol(url).into(),
        quirks::username(url).into(),
        quirks::password(url).into(),
        quirks::host(url).into(),
        quirks::hostname(url).into(),
        quirks::port(url).into(),
        quirks::pathname(url).into(),
        quirks::search(url).into(),
        quirks::hash(url).into(),
    ])
    .into()
}

/// `parse(input, base?)`: the parts, or `undefined` if it isn't a URL.
pub fn parse(call: &Call<'_>) -> Completion {
    let input = crate::text(call, 0)?.to_string();
    let url = match call.argument(1) {
        Value::Undefined => Url::parse(&input),
        base => Url::parse(&js::to_string(&base)?.to_string()).and_then(|base| base.join(&input)),
    };
    Ok(url.as_ref().map_or(Value::Undefined, parts))
}

/// `update(href, part, value)`: the parts after one is set. A value it can't have is ignored.
pub fn update(call: &Call<'_>) -> Completion {
    let href = crate::text(call, 0)?.to_string();
    let Ok(mut url) = Url::parse(&href) else {
        return Ok(Value::Undefined);
    };
    let value = crate::text(call, 2)?.to_string();
    let _ = match crate::text(call, 1)?.to_string().as_str() {
        "protocol" => quirks::set_protocol(&mut url, &value),
        "username" => quirks::set_username(&mut url, &value),
        "password" => quirks::set_password(&mut url, &value),
        "host" => quirks::set_host(&mut url, &value),
        "hostname" => quirks::set_hostname(&mut url, &value),
        "port" => quirks::set_port(&mut url, &value),
        "pathname" => {
            quirks::set_pathname(&mut url, &value);
            Ok(())
        }
        "search" => {
            quirks::set_search(&mut url, &value);
            Ok(())
        }
        "hash" => {
            quirks::set_hash(&mut url, &value);
            Ok(())
        }
        _ => Err(()),
    };
    Ok(parts(&url))
}

/// `parse_query(text)`: names and values in turn.
pub fn parse_query(call: &Call<'_>) -> Completion {
    let query = crate::text(call, 0)?.to_string();
    let pairs = form_urlencoded::parse(query.as_bytes());
    Ok(js::create_array_from_list(
        pairs.flat_map(|(name, value)| [Value::from(name.into_owned()), value.into_owned().into()]),
    )
    .into())
}

/// `serialize_query(names and values in turn)`.
pub fn serialize_query(call: &Call<'_>) -> Completion {
    let list = js::create_list_from_array_like(&call.argument(0))?;
    let mut out = form_urlencoded::Serializer::new(String::new());
    for pair in list.chunks(2) {
        let [name, value] = pair else { break };
        out.append_pair(
            &js::to_string(name)?.to_string(),
            &js::to_string(value)?.to_string(),
        );
    }
    Ok(out.finish().into())
}
