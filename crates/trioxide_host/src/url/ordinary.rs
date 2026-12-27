//! URLs that are as the URL Standard writes them already, which most are: their parts are parts of
//! the text.

use std::ops::Range;

/// Where the parts of a URL are, which has no user, password or fragment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Places {
    /// Where the host starts, after `http://`.
    host: usize,
    /// Where the host's name ends, before `:` if there is a port.
    name_end: usize,
    /// Where the path starts.
    path: usize,
    /// Where the path ends, before `?` if there is a query.
    path_end: usize,
    end: usize,
}

const NAME: u8 = 1;
const PATH: u8 = 2;
const QUERY: u8 = 4;

/// Where each byte can stand without being changed. That leaves out what is only right in some
/// places.
const USES: [u8; 256] = {
    let mut uses = [0; 256];
    let mut byte = 0;
    while byte < 128 {
        #[expect(clippy::cast_possible_truncation, reason = "it is less than 128")]
        let it = byte as u8;
        if it.is_ascii_lowercase() || it.is_ascii_digit() || matches!(it, b'-' | b'.') {
            uses[byte] |= NAME;
        }
        if it.is_ascii_alphanumeric()
            || matches!(
                it,
                b'-' | b'.' | b'_' | b'~' | b'!' | b'$' | b'&' | b'(' | b')'
            )
            || matches!(
                it,
                b'*' | b'+' | b',' | b';' | b'=' | b':' | b'@' | b'/' | b'%'
            )
        {
            uses[byte] |= PATH | QUERY;
        }
        if it == b'?' {
            uses[byte] |= QUERY;
        }
        byte += 1;
    }
    uses
};

impl Places {
    /// The parts of an `http:` or `https:` URL that parsing doesn't change, or `None` if it may.
    pub(super) fn of(url: &str) -> Option<Self> {
        let bytes = url.as_bytes();
        let (host, default_port) = if bytes.starts_with(b"http://") {
            (7, "80")
        } else if bytes.starts_with(b"https://") {
            (8, "443")
        } else {
            return None;
        };
        let name_end = end_of(bytes, host, NAME);
        if !is_plain_name(&bytes[host..name_end]) {
            return None;
        }
        let mut path = name_end;
        if bytes.get(path) == Some(&b':') {
            let digits = bytes[path + 1..].iter();
            path += 1 + digits.take_while(|it| it.is_ascii_digit()).count();
            let port = &url[name_end + 1..path];
            if port.starts_with('0') || port == default_port || port.parse::<u16>().is_err() {
                return None;
            }
        }
        if bytes.get(path) != Some(&b'/') {
            return None;
        }
        let path_end = end_of(bytes, path, PATH);
        // `.` and `..` can also be written as `%2e`.
        let has_dots = bytes[path..path_end]
            .windows(2)
            .any(|it| it[0] == b'/' && matches!(it[1], b'.' | b'%'));
        if has_dots {
            return None;
        }
        let end = match bytes.get(path_end) {
            Some(b'?') => end_of(bytes, path_end, QUERY),
            _ => path_end,
        };
        // Without a query, `?` isn't one either.
        (end == bytes.len() && end != path_end + 1).then_some(Self {
            host,
            name_end,
            path,
            path_end,
            end,
        })
    }

    /// The parts in the order that `node:url` keeps them, after the first, the whole.
    pub(super) fn parts(&self) -> [Range<usize>; 10] {
        let port = (self.name_end + 1).min(self.path);
        [
            0..self.path,
            0..self.host - 2,
            0..0,
            0..0,
            self.host..self.path,
            self.host..self.name_end,
            port..self.path,
            self.path..self.path_end,
            self.path_end..self.end,
            0..0,
        ]
    }

    /// Where the origin ends and the path starts.
    pub(super) fn origin_end(&self) -> usize {
        self.path
    }
}

/// Where the bytes from `start` on stop having this use.
fn end_of(bytes: &[u8], start: usize, a_use: u8) -> usize {
    let rest = bytes[start..].iter();
    start
        + rest
            .take_while(|&&it| USES[usize::from(it)] & a_use != 0)
            .count()
}

/// Whether a host of letters, digits, `-` and `.` is one that nothing changes: no IPv4 address
/// that could be written otherwise, and no name in Punycode.
fn is_plain_name(name: &[u8]) -> bool {
    let is_sparse = |it: &[u8]| it != b".." && it != b"--";
    let last = name.rsplit(|&it| it == b'.').next();
    name.len() <= 253
        && name.windows(2).all(is_sparse)
        && !name.starts_with(b".")
        && last.is_some_and(|it| it.first().is_some_and(u8::is_ascii_lowercase))
        || is_address(name)
}

/// Whether it is an IPv4 address, written as usual.
fn is_address(name: &[u8]) -> bool {
    let is_byte = |it: &[u8]| {
        let text = str::from_utf8(it).unwrap_or_default();
        (it == b"0" || !it.starts_with(b"0")) && text.parse::<u8>().is_ok()
    };
    let parts = name.split(|&it| it == b'.');
    parts.clone().count() == 4 && parts.into_iter().all(is_byte)
}

#[cfg(test)]
mod tests {
    use super::Places;
    use url::{Url, quirks};

    fn check(text: &str) -> bool {
        let Some(places) = Places::of(text) else {
            return false;
        };
        let url = Url::parse(text).expect(text);
        let parts = places.parts().map(|it| &text[it]);
        let origin = quirks::origin(&url);
        let expected = [
            &origin,
            quirks::protocol(&url),
            quirks::username(&url),
            quirks::password(&url),
            quirks::host(&url),
            quirks::hostname(&url),
            quirks::port(&url),
            quirks::pathname(&url),
            quirks::search(&url),
            quirks::hash(&url),
        ];
        assert_eq!((quirks::href(&url), parts), (text, expected), "{text}");
        true
    }

    #[test]
    fn ordinary_urls_are_taken_apart_where_they_are() {
        for text in [
            "http://localhost:3000/",
            "https://example.com/a/b.html?q=1&r=a%20b",
            "http://127.0.0.1/x",
            "https://a-b.example.co.uk:8443/@scope/name;v=1?x?y",
        ] {
            assert!(check(text), "{text}");
        }
    }

    #[test]
    fn they_have_the_parts_that_the_parser_gives() {
        let pieces = [
            "http://",
            "https://",
            "http:",
            "/",
            "//",
            "a",
            "b1",
            "example",
            ".com",
            ".",
            "..",
            "%2e",
            "%",
            "-",
            "--",
            "xn--",
            ":",
            ":80",
            ":443",
            ":8080",
            ":0",
            ":65535",
            ":65536",
            ":08",
            "?",
            "?a=b",
            "&",
            "'",
            "\"",
            " ",
            "\t",
            "#",
            "#x",
            "@",
            "u:p@",
            "\\",
            "|",
            "^",
            "[::1]",
            "{",
            "~",
            "1",
            "0",
            "0x7f",
            "127.0.0.1",
            "256",
            "1.2.3",
            "é",
            "A",
            "_",
            "*",
            "(",
            ";",
            "=",
            "+",
            ",",
        ];
        let mut state = 1_u64;
        let mut taken = 0;
        for _ in 0..400_000 {
            let mut next = || {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                usize::try_from(state >> 33).unwrap_or_default()
            };
            let starts = [
                "",
                "a",
                "example.com",
                "127.0.0.1/",
                "a-b.c1/x",
                "localhost:1/a?b",
            ];
            let mut text = pieces[next() % 2].to_owned() + starts[next() % starts.len()];
            for _ in 0..next() % 8 {
                text += pieces[next() % pieces.len()];
            }
            taken += usize::from(check(&text));
        }
        assert!(taken > 4_000, "{taken}");
    }
}
