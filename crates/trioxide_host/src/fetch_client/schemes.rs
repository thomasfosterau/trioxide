//! What `fetch` gets without a connection: `data:` and `blob:` URLs. And the hashes of responses.

use std::rc::Rc;

use trioxide_ecma::{self as js, Completion, JsString, Value};

use super::{digest::hash, errors};
use crate::{
    access::{call, get},
    buffer::{self, Encoding},
    fetch::{
        body::{Body, BodyInit, extract},
        headers::HeaderList,
        mime::Mime,
        request::Settings,
        response::Reply,
    },
    optional::part,
    url::{Address, Part},
};

/// A response, or why there is none.
pub(super) type Fetched = Result<(Reply, Option<Body>), Value>;

const fn is_space(char: char) -> bool {
    matches!(char, '\t' | '\n' | '\x0c' | '\r' | ' ')
}

/// The bytes of a text, whose percent signs can start an encoded one.
fn percent_decoded(text: &str) -> Vec<u8> {
    let input = text.as_bytes();
    let digit = |at: usize| char::from(*input.get(at)?).to_digit(16);
    let mut output = Vec::with_capacity(input.len());
    let mut at = 0;
    while let Some(&byte) = input.get(at) {
        let encoded = (byte == b'%').then(|| digit(at + 1).zip(digit(at + 2)));
        if let Some((high, low)) = encoded.flatten() {
            output.extend(u8::try_from(high * 16 + low));
            at += 3;
        } else {
            output.push(byte);
            at += 1;
        }
    }
    output
}

/// The type of a `data:` URL and its bytes (Fetch Standard §6), or nothing if it's malformed.
fn read_data(text: &str) -> Option<(String, Vec<u8>)> {
    let (kind, data) = text.split_once(',')?;
    let mut kind = kind.trim_matches(is_space);
    let mut bytes = percent_decoded(data);
    let (start, end) = kind
        .split_at_checked(kind.len().wrapping_sub(6))
        .unwrap_or((kind, ""));
    if end.eq_ignore_ascii_case("base64")
        && let Some(start) = start.trim_end_matches(' ').strip_suffix(';')
    {
        let text = buffer::decode(&bytes, Encoding::Latin1).to_string();
        bytes = js::forgiving_base64(&text).ok()?;
        kind = start;
    }
    let full = if kind.starts_with(';') {
        format!("text/plain{kind}")
    } else {
        kind.to_owned()
    };
    let kind = Mime::parse(&full).map(|it| it.serialize());
    let default = || "text/plain;charset=US-ASCII".to_owned();
    Some((kind.unwrap_or_else(default), bytes))
}

pub(super) fn fetch_data(url: &Address) -> Fetched {
    let href = url.get(Part::Href).to_string();
    let hash = url.get(Part::Hash).to_string();
    let text = href.strip_suffix(&hash).unwrap_or(&href);
    let text = text.strip_prefix("data:").unwrap_or(text);
    let text = if hash.is_empty() {
        text.strip_suffix('#').unwrap_or(text)
    } else {
        text
    };
    let Some((kind, bytes)) = read_data(text) else {
        return Err(errors::plain("failed to fetch the data URL"));
    };
    let headers = HeaderList::default();
    headers.append("content-type", kind);
    let reply = Reply {
        status_text: js::text!("OK"),
        headers: Rc::new(headers),
        ..Reply::default()
    };
    Ok((reply, Some(Body::of_bytes(bytes, true))))
}

/// The first and last byte that a header `Range` asks for, each if it says so.
fn range_of(header: &str) -> Option<(Option<f64>, Option<f64>)> {
    let is_space = |char: char| matches!(char, '\t' | ' ');
    let rest = header.strip_prefix("bytes")?.trim_start_matches(is_space);
    let rest = rest.strip_prefix('=')?.trim_start_matches(is_space);
    let (first, last) = rest.split_once('-')?;
    let read = |text: &str| {
        let is_number = text.bytes().all(|it| it.is_ascii_digit());
        is_number.then(|| text.parse().ok())
    };
    let first = read(first.trim_end_matches(is_space))?;
    let last = read(last.trim_start_matches(is_space))?;
    (first.is_some() || last.is_some()).then_some((first, last))
}

/// The response that a `blob:` URL is (Fetch Standard §4.2).
pub(super) fn fetch_blob(url: &Address, settings: &Settings) -> Fetched {
    let thrown = |throw: js::Throw| throw.into_value();
    if !url.get(Part::Search).is_empty() {
        let message = "NetworkError when attempting to fetch resource.";
        return Err(errors::plain(message));
    }
    let blob = blob_at(url).map_err(thrown)?;
    if blob.is_undefined() || !settings.is_method(&["GET"]) {
        return Err(errors::plain("invalid method"));
    }
    let malformed = || errors::plain("failed to fetch the data URL");
    let range = settings.headers.get(&"range".into());
    let range = match range {
        Some(range) => Some(range_of(&range.to_string()).ok_or_else(malformed)?),
        None => None,
    };
    let size = get_size(&blob).map_err(thrown)?;
    let headers = HeaderList::default();
    let mut reply = Reply {
        status_text: js::text!("OK"),
        ..Reply::default()
    };
    let mut part = blob.clone();
    if let Some((first, last)) = range {
        let (start, end) = match (first, last) {
            (Some(first), Some(last)) if first > last.min(size - 1.0) && first < size => {
                return Err(malformed());
            }
            (Some(first), last) => (first, last.map_or(size - 1.0, |last| last.min(size - 1.0))),
            (None, last) => ((size - last.unwrap_or_default()).max(0.0), size - 1.0),
        };
        if start >= size {
            let message = "Range start is greater than the blob's size.";
            return Err(errors::plain(message));
        }
        headers.set("content-range", format!("bytes {start}-{end}/{size}"));
        part = slice(&blob, start, end + 1.0).map_err(thrown)?;
        reply.status = 206;
        reply.status_text = js::text!("Partial Content");
    }
    let (body, kind) = extract(BodyInit::Blob(part), false, false).map_err(thrown)?;
    headers.set(
        "content-length",
        body.length.unwrap_or_default().to_string(),
    );
    headers.set("content-type", kind.unwrap_or_else(JsString::empty));
    reply.headers = Rc::new(headers);
    Ok((reply, Some(body)))
}

/// The blob that a URL stands for, or `undefined`.
fn blob_at(url: &Address) -> Completion {
    let urls = part(&js::text!("objectUrls"));
    if urls.is_undefined() {
        return Ok(Value::Undefined);
    }
    Ok(call!(&urls, "resolve", url.get(Part::Href)))
}

fn get_size(blob: &Value) -> Completion<f64> {
    js::to_number(&get!(blob, "size"))
}

fn slice(blob: &Value, start: f64, end: f64) -> Completion {
    Ok(call!(blob, "slice", start, end, get!(blob, "type")))
}

/// A hash that a program expects: its algorithm, and the hash in Base64 without padding.
fn expected_hash(token: &str) -> Option<(String, String)> {
    let (algorithm, rest) = token.split_once('-')?;
    let algorithm = algorithm.to_ascii_lowercase();
    if !matches!(algorithm.as_str(), "sha256" | "sha384" | "sha512") {
        return None;
    }
    let (hash, options) = rest.split_once('?').unwrap_or((rest, ""));
    let digits = hash.trim_end_matches('=');
    let is_digit =
        |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'-' | b'_');
    let is_valid = !digits.is_empty()
        && hash.len() - digits.len() <= 2
        && digits.bytes().all(is_digit)
        && options.bytes().all(|byte| byte.is_ascii_graphic());
    is_valid.then(|| (algorithm, digits.replace('-', "+").replace('_', "/")))
}

/// Whether bytes have one of the hashes of `integrity`, the strongest that it lists
/// (Subresource Integrity §3.3).
pub(super) fn matches(bytes: &[u8], integrity: &str) -> bool {
    let hashes: Vec<_> = integrity
        .split(is_space)
        .filter_map(expected_hash)
        .collect();
    let Some(strongest) = hashes.iter().map(|(algorithm, _)| algorithm).max() else {
        return true;
    };
    let actual = hash(strongest, bytes).unwrap_or_default();
    let actual = buffer::decode(&actual, Encoding::Base64).to_string();
    let actual = actual.trim_end_matches('=');
    let mut hashes = hashes.iter();
    hashes.any(|(algorithm, hash)| algorithm == strongest && hash == actual)
}

#[cfg(test)]
mod tests {
    use super::{matches, range_of, read_data};

    #[test]
    fn data_urls_have_types() {
        let read = |text| read_data(text).map(|(kind, bytes)| (kind, bytes.len()));
        let ascii = "text/plain;charset=US-ASCII".to_owned();
        assert_eq!(read(",a%20b%2"), Some((ascii.clone(), 5)));
        assert_eq!(read("a/b; base64,YWI="), Some(("a/b".to_owned(), 2)));
        let utf8 = "text/plain;charset=utf-8".to_owned();
        assert_eq!(read(";charset=utf-8;BASE64,YQ"), Some((utf8, 1)));
        assert_eq!(read("x,"), Some((ascii, 0)));
        assert_eq!(read("a/b;base64,Y"), None);
        assert_eq!(read("text/plain"), None);
    }

    #[test]
    fn ranges_may_leave_out_one_end() {
        assert_eq!(range_of("bytes = 1 - 4"), Some((Some(1.0), Some(4.0))));
        assert_eq!(range_of("bytes=-4"), Some((None, Some(4.0))));
        assert_eq!(range_of("bytes=-"), None);
        assert_eq!(range_of("bytes=1-4,6-7"), None);
    }

    #[test]
    fn the_strongest_hash_counts() {
        let sha256 = "sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=";
        assert!(matches(b"abc", sha256));
        assert!(matches(b"abc", "md5-x unknown"));
        assert!(!matches(b"abd", sha256));
        assert!(!matches(b"abc", &format!("{sha256} sha512-AAAA")));
    }
}
