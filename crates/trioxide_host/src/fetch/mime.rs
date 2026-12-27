//! MIME types (<https://mimesniff.spec.whatwg.org>).

use trioxide_ecma::JsString;

use super::headers::HeaderList;
use crate::http::is_token;

/// A type and its parameters.
#[derive(Clone)]
pub(crate) struct Mime {
    pub(crate) essence: String,
    parameters: Vec<(String, String)>,
}

const fn is_space(char: char) -> bool {
    matches!(char, '\t' | '\n' | '\r' | ' ')
}

/// What a quoted string says that starts at the start of `text`, and how long it is there.
fn read_quoted(text: &str) -> (String, usize) {
    let mut value = String::new();
    let mut chars = text.char_indices().skip(1);
    while let Some((at, char)) = chars.next() {
        match char {
            '"' => return (value, at + 1),
            '\\' => value.push(chars.next().map_or('\\', |(_, char)| char)),
            _ => value.push(char),
        }
    }
    (value, text.len())
}

impl Mime {
    /// `None` if a type is malformed.
    pub(crate) fn parse(input: &str) -> Option<Self> {
        let text = input.trim_matches(is_space);
        let (kind, rest) = text.split_once('/')?;
        let (subtype, mut rest) = split_at_semicolon(rest);
        let subtype = subtype.trim_end_matches(is_space);
        if !is_token(kind) || !is_token(subtype) {
            return None;
        }
        let mut own = Self {
            essence: format!("{kind}/{subtype}").to_ascii_lowercase(),
            parameters: Vec::new(),
        };
        while let Some(after) = rest.strip_prefix(';') {
            let after = after.trim_start_matches(is_space);
            let Some(end) = after.find([';', '=']) else {
                break;
            };
            let name = after[..end].to_lowercase();
            rest = &after[end..];
            let Some(after) = rest.strip_prefix('=') else {
                continue;
            };
            let value = if after.starts_with('"') {
                let (value, length) = read_quoted(after);
                rest = split_at_semicolon(&after[length..]).1;
                value
            } else {
                let (value, others) = split_at_semicolon(after);
                rest = others;
                let value = value.trim_end_matches(is_space);
                if value.is_empty() {
                    continue;
                }
                value.to_owned()
            };
            if is_token(&name) && value.chars().all(is_quotable) && own.parameter(&name).is_none() {
                own.parameters.push((name, value));
            }
        }
        Some(own)
    }

    pub(crate) fn parameter(&self, name: &str) -> Option<&str> {
        let mut parameters = self.parameters.iter();
        parameters
            .find(|(own, _)| own == name)
            .map(|(_, value)| value.as_str())
    }

    pub(crate) fn serialize(&self) -> String {
        let mut text = self.essence.clone();
        for (name, value) in &self.parameters {
            text.push(';');
            text.push_str(name);
            text.push('=');
            if is_token(value) {
                text.push_str(value);
            } else {
                text.push('"');
                for char in value.chars() {
                    if matches!(char, '"' | '\\') {
                        text.push('\\');
                    }
                    text.push(char);
                }
                text.push('"');
            }
        }
        text
    }

    /// "Extract a MIME type" from a header list (Fetch Standard §2.2.2).
    pub(crate) fn of(headers: &HeaderList) -> Option<Self> {
        let header = headers.get(&JsString::from("content-type"))?.to_string();
        let mut charset: Option<String> = None;
        let mut essence = String::new();
        let mut last = None;
        for value in split_value(&header) {
            let Some(mut own) = Self::parse(value) else {
                continue;
            };
            if own.essence == "*/*" {
                continue;
            }
            if own.essence != essence {
                charset = own.parameter("charset").map(str::to_owned);
                essence.clone_from(&own.essence);
            } else if let Some(charset) = &charset
                && own.parameter("charset").is_none()
            {
                own.parameters.push(("charset".into(), charset.clone()));
            }
            last = Some(own);
        }
        last
    }
}

/// What comes before the next semicolon, and the rest with it.
fn split_at_semicolon(text: &str) -> (&str, &str) {
    text.split_at(text.find(';').unwrap_or(text.len()))
}

const fn is_quotable(char: char) -> bool {
    matches!(char, '\t' | ' '..='~' | '\u{80}'..='\u{ff}')
}

/// Splits the value of a header at its commas, but for those in quotes.
fn split_value(text: &str) -> Vec<&str> {
    let mut values = Vec::new();
    let (mut start, mut at) = (0, 0);
    while let Some(next) = text[at..].find([',', '"']) {
        at += next;
        if text[at..].starts_with('"') {
            at += read_quoted(&text[at..]).1;
        } else {
            values.push(&text[start..at]);
            at += 1;
            start = at;
        }
    }
    if start < text.len() {
        values.push(&text[start..]);
    }
    let trimmed = values.into_iter().map(|it| it.trim_matches(['\t', ' ']));
    trimmed.collect()
}

#[cfg(test)]
mod tests {
    use super::Mime;

    #[test]
    fn types_are_normalised() {
        let shown = |text: &str| Mime::parse(text).map(|it| it.serialize());
        assert_eq!(
            shown(" Text/HTML ; Charset=\"a\\\"b\" x; q=1").as_deref(),
            Some("text/html;charset=\"a\\\"b\";q=1")
        );
        assert_eq!(
            shown("a/b;c;d=;e=\"\";c=2;c=3").as_deref(),
            Some("a/b;e=\"\";c=2")
        );
        assert_eq!(shown("a b/c"), None);
        assert_eq!(shown("text"), None);
    }
}
