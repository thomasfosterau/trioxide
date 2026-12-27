//! `util.parseEnv`, which reads the format of `.env` files.

use trioxide_ecma::{Attributes, Call, Completion, Object};

use crate::errors::check_string;

/// The names and values that a file sets, some of them more than once.
pub(crate) fn variables(content: &str) -> Vec<(String, String)> {
    let content = content.replace('\r', "");
    let mut found = Vec::new();
    let mut rest = content.as_str();
    let after_line = |rest: &'_ str| rest.find('\n').map_or(rest.len(), |end| end + 1);
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return found;
        }
        let line = rest.lines().next().unwrap_or_default();
        let equals = line.find('=').filter(|_| !rest.starts_with('#'));
        let Some(equals) = equals else {
            rest = &rest[after_line(rest)..];
            continue;
        };
        let name = rest[..equals].trim();
        let name = name.strip_prefix("export ").unwrap_or(name).trim();
        let is_space = |it: char| it.is_whitespace() && it != '\n';
        rest = rest[equals + 1..].trim_start_matches(is_space);
        if name.is_empty() {
            rest = &rest[after_line(rest)..];
            continue;
        }
        let quote = rest.chars().next().filter(|it| "\"'`".contains(*it));
        let close = quote.and_then(|quote| Some((quote, rest[1..].find(quote)? + 1)));
        let value = if let Some((quote, close)) = close {
            // Quoted values may go over several lines.
            let value = &rest[1..close];
            rest = &rest[close + 1..];
            if quote == '"' {
                value.replace("\\n", "\n")
            } else {
                value.to_owned()
            }
        } else {
            let line = rest.split('\n').next().unwrap_or_default();
            line.split('#').next().unwrap_or_default().trim().to_owned()
        };
        found.push((name.to_owned(), value));
        rest = &rest[after_line(rest)..];
    }
}

/// `parseEnv(content)`.
pub(super) fn parse_env(call: &Call<'_>) -> Completion {
    let content = check_string(call.borrowed(0), "content")?.to_string();
    let result = Object::new();
    for (name, value) in variables(&content) {
        result.define_value(name.as_str(), value, Attributes::ALL);
    }
    Ok(result.into())
}

/// `internal/util/parse_env`.
pub fn parse_envs(_: &Call<'_>) -> Completion {
    Ok(crate::exports!({
        let own = Object::new();
        own.define_functions(&[("parseEnv", 1, parse_env)]);
        own
    })
    .into())
}
