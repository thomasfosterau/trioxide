//! HPACK, the compression of HTTP/2's headers (RFC 7541).
//!
//! What to put in the table, and which entry to use, is up to the one who writes. This decides as
//! nghttp2 does, which Node uses.

use std::{collections::VecDeque, ops::Deref, rc::Rc};

use super::huffman;

/// A name or a value. Those of the tables are shared.
#[derive(Clone, Debug)]
pub(super) enum Text {
    Static(&'static [u8]),
    Shared(Rc<[u8]>),
}

impl Deref for Text {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Self::Static(text) => text,
            Self::Shared(text) => text,
        }
    }
}

impl From<&[u8]> for Text {
    fn from(text: &[u8]) -> Self {
        Self::Shared(text.into())
    }
}

#[derive(Clone, Debug)]
pub(super) struct Header {
    pub name: Text,
    pub value: Text,
    /// Whether it says that it must never be in a table.
    pub is_sensitive: bool,
}

impl Header {
    /// What it counts for, in a table and against limits.
    pub fn size(&self) -> usize {
        self.name.len() + self.value.len() + 32
    }
}

const STATIC: [(&str, &str); 61] = [
    (":authority", ""),
    (":method", "GET"),
    (":method", "POST"),
    (":path", "/"),
    (":path", "/index.html"),
    (":scheme", "http"),
    (":scheme", "https"),
    (":status", "200"),
    (":status", "204"),
    (":status", "206"),
    (":status", "304"),
    (":status", "400"),
    (":status", "404"),
    (":status", "500"),
    ("accept-charset", ""),
    ("accept-encoding", "gzip, deflate"),
    ("accept-language", ""),
    ("accept-ranges", ""),
    ("accept", ""),
    ("access-control-allow-origin", ""),
    ("age", ""),
    ("allow", ""),
    ("authorization", ""),
    ("cache-control", ""),
    ("content-disposition", ""),
    ("content-encoding", ""),
    ("content-language", ""),
    ("content-length", ""),
    ("content-location", ""),
    ("content-range", ""),
    ("content-type", ""),
    ("cookie", ""),
    ("date", ""),
    ("etag", ""),
    ("expect", ""),
    ("expires", ""),
    ("from", ""),
    ("host", ""),
    ("if-match", ""),
    ("if-modified-since", ""),
    ("if-none-match", ""),
    ("if-range", ""),
    ("if-unmodified-since", ""),
    ("last-modified", ""),
    ("link", ""),
    ("location", ""),
    ("max-forwards", ""),
    ("proxy-authenticate", ""),
    ("proxy-authorization", ""),
    ("range", ""),
    ("referer", ""),
    ("refresh", ""),
    ("retry-after", ""),
    ("server", ""),
    ("set-cookie", ""),
    ("strict-transport-security", ""),
    ("transfer-encoding", ""),
    ("user-agent", ""),
    ("vary", ""),
    ("via", ""),
    ("www-authenticate", ""),
];

/// The size that a table may have before anyone says otherwise.
pub(super) const DEFAULT_SIZE: usize = 4096;

/// The headers that were sent before, the newest first.
struct Table {
    entries: VecDeque<Header>,
    size: usize,
    limit: usize,
}

impl Table {
    fn new() -> Self {
        Self {
            entries: VecDeque::new(),
            size: 0,
            limit: DEFAULT_SIZE,
        }
    }

    fn resize(&mut self, limit: usize) {
        self.limit = limit;
        self.make_room(0);
    }

    fn make_room(&mut self, size: usize) {
        while self.size + size > self.limit
            && let Some(entry) = self.entries.pop_back()
        {
            self.size -= entry.size();
        }
    }

    fn insert(&mut self, header: Header) {
        let size = header.size();
        self.make_room(size);
        // One that is larger than the table only empties it.
        if size <= self.limit {
            self.size += size;
            self.entries.push_front(header);
        }
    }

    fn get(&self, index: usize) -> Option<Header> {
        let index = index.checked_sub(1)?;
        if let Some((name, value)) = STATIC.get(index) {
            return Some(Header {
                name: Text::Static(name.as_bytes()),
                value: Text::Static(value.as_bytes()),
                is_sensitive: false,
            });
        }
        self.entries.get(index - STATIC.len()).cloned()
    }

    /// The index of an entry with this header's name, and whether it has its value too.
    fn find(&self, header: &Header, is_name_only: bool) -> Option<(usize, bool)> {
        let name = &*header.name;
        let first = STATIC
            .iter()
            .position(|entry| entry.0.as_bytes() == name)
            .map(|index| index + 1);
        if is_name_only && first.is_some() {
            return first.map(|index| (index, false));
        }
        if let Some(first) = first {
            let same = STATIC[first - 1..]
                .iter()
                .take_while(|entry| entry.0.as_bytes() == name)
                .position(|entry| entry.1.as_bytes() == &*header.value);
            if let Some(offset) = same {
                return Some((first + offset, true));
            }
        }
        let mut named = None;
        for (index, entry) in self.entries.iter().enumerate() {
            if *entry.name == *name {
                let index = STATIC.len() + 1 + index;
                if !is_name_only && *entry.value == *header.value {
                    return Some((index, true));
                }
                named = named.or(Some((index, false)));
            }
        }
        first.map(|index| (index, false)).or(named)
    }
}

/// Appends a number whose first byte has other bits before `prefix` bits of the number.
fn write_number(mut number: usize, first: u8, prefix: u32, out: &mut Vec<u8>) {
    let most = (1 << prefix) - 1;
    if let Some(number) = u8::try_from(number).ok().filter(|&number| number < most) {
        out.push(first | number);
        return;
    }
    out.push(first | most);
    number -= usize::from(most);
    while number >= 0x80 {
        #[expect(clippy::cast_possible_truncation, reason = "takes the low bits")]
        out.push(number as u8 | 0x80);
        number >>= 7;
    }
    out.push(u8::try_from(number).expect("less than 0x80"));
}

fn write_text(text: &[u8], out: &mut Vec<u8>) {
    let length = huffman::length(text);
    if length < text.len() {
        write_number(length, 0x80, 7, out);
        huffman::encode(text, out);
    } else {
        write_number(text.len(), 0, 7, out);
        out.extend_from_slice(text);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Indexing {
    Added,
    Without,
    Never,
}

pub(super) struct Encoder {
    table: Table,
    /// The smallest size since the last block, when the size changed.
    smallest: Option<usize>,
    /// The most that the table may have, whatever the other side allows.
    limit: usize,
}

impl Encoder {
    pub fn new(limit: usize) -> Self {
        let mut encoder = Self {
            table: Table::new(),
            smallest: None,
            limit,
        };
        if limit < DEFAULT_SIZE {
            encoder.resize(limit);
        }
        encoder
    }

    /// The other side says how large the table may be.
    pub fn resize(&mut self, size: usize) {
        let size = size.min(self.limit);
        self.smallest = Some(self.smallest.map_or(size, |smallest| smallest.min(size)));
        self.table.resize(size);
    }

    pub fn table_size(&self) -> usize {
        self.table.size
    }

    pub fn encode(&mut self, headers: &[Header], out: &mut Vec<u8>) {
        if let Some(smallest) = self.smallest.take() {
            if smallest < self.table.limit {
                write_number(smallest, 0x20, 5, out);
            }
            write_number(self.table.limit, 0x20, 5, out);
        }
        for header in headers {
            self.encode_one(header, out);
        }
    }

    fn encode_one(&mut self, header: &Header, out: &mut Vec<u8>) {
        let indexing = self.indexing(header);
        let found = self.table.find(header, indexing == Indexing::Never);
        if let Some((index, true)) = found {
            write_number(index, 0x80, 7, out);
            return;
        }
        let (first, prefix) = match indexing {
            Indexing::Added => (0x40, 6),
            Indexing::Without => (0, 4),
            Indexing::Never => (0x10, 4),
        };
        write_number(found.map_or(0, |(index, _)| index), first, prefix, out);
        if found.is_none() {
            write_text(&header.name, out);
        }
        write_text(&header.value, out);
        if indexing == Indexing::Added {
            self.table.insert(header.clone());
        }
    }

    /// What changes often isn't worth its place, and what is secret could be guessed from what
    /// the compression does with it.
    fn indexing(&self, header: &Header) -> Indexing {
        match &*header.name {
            _ if header.is_sensitive => Indexing::Never,
            b"authorization" => Indexing::Never,
            b"cookie" if header.value.len() < 20 => Indexing::Never,
            b":path" | b"age" | b"content-length" | b"etag" | b"if-modified-since"
            | b"if-none-match" | b"location" | b"set-cookie" => Indexing::Without,
            _ if header.size() > self.table.limit * 3 / 4 => Indexing::Without,
            _ => Indexing::Added,
        }
    }
}

/// A block of headers that isn't valid. The state of the table is lost with it.
#[derive(Debug, PartialEq)]
pub(super) struct Invalid;

/// No name or value may be longer.
const LONGEST: usize = 65536;

pub(super) struct Decoder {
    table: Table,
    /// The most that the other side may choose.
    limit: usize,
    /// Whether a block has to begin with a new size, as the limit is less than the size.
    needs_size: bool,
}

impl Decoder {
    pub fn new() -> Self {
        Self {
            table: Table::new(),
            limit: DEFAULT_SIZE,
            needs_size: false,
        }
    }

    pub fn resize(&mut self, limit: usize) {
        self.limit = limit;
        if self.table.limit > limit {
            self.needs_size = true;
            self.table.resize(limit);
        }
    }

    pub fn table_size(&self) -> usize {
        self.table.size
    }

    /// Reads a block, and calls a function for each header.
    pub fn decode(
        &mut self,
        mut block: &[u8],
        mut found: impl FnMut(Header),
    ) -> Result<(), Invalid> {
        let mut is_start = true;
        while let Some(&first) = block.first() {
            if first & 0xe0 == 0x20 {
                let size = read_number(&mut block, 5)?;
                if !is_start || size > self.limit {
                    return Err(Invalid);
                }
                self.needs_size = false;
                self.table.resize(size);
                continue;
            }
            if self.needs_size {
                return Err(Invalid);
            }
            is_start = false;
            if first & 0x80 != 0 {
                let index = read_number(&mut block, 7)?;
                found(self.table.get(index).ok_or(Invalid)?);
                continue;
            }
            let is_added = first & 0x40 != 0;
            let index = read_number(&mut block, if is_added { 6 } else { 4 })?;
            let name = if index == 0 {
                read_text(&mut block)?
            } else {
                self.table.get(index).ok_or(Invalid)?.name
            };
            let header = Header {
                name,
                value: read_text(&mut block)?,
                is_sensitive: first & 0xf0 == 0x10,
            };
            if is_added {
                self.table.insert(header.clone());
            }
            found(header);
        }
        Ok(())
    }
}

fn read_number(input: &mut &[u8], prefix: u32) -> Result<usize, Invalid> {
    let (&first, mut rest) = input.split_first().ok_or(Invalid)?;
    let most = (1 << prefix) - 1;
    let mut number = u32::from(first) & most;
    if number == most {
        let mut shift = 0;
        loop {
            let (&byte, after) = rest.split_first().ok_or(Invalid)?;
            rest = after;
            let part = u32::from(byte & 0x7f)
                .checked_shl(shift)
                .filter(|part| part >> shift == u32::from(byte & 0x7f))
                .ok_or(Invalid)?;
            number = number.checked_add(part).ok_or(Invalid)?;
            if byte & 0x80 == 0 {
                break;
            }
            shift += 7;
        }
    }
    *input = rest;
    usize::try_from(number).map_err(|_| Invalid)
}

fn read_text(input: &mut &[u8]) -> Result<Text, Invalid> {
    let is_huffman = input.first().ok_or(Invalid)? & 0x80 != 0;
    let length = read_number(input, 7)?;
    if length > LONGEST {
        return Err(Invalid);
    }
    let (text, rest) = input.split_at_checked(length).ok_or(Invalid)?;
    *input = rest;
    if is_huffman {
        let text = huffman::decode(text).ok_or(Invalid)?;
        Ok(Text::Shared(text.into()))
    } else {
        Ok(text.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(hex: &str) -> Vec<u8> {
        let digits: Vec<char> = hex.chars().filter(|digit| *digit != ' ').collect();
        let byte = |pair: &[char]| {
            u8::from_str_radix(&pair.iter().collect::<String>(), 16).expect("digits")
        };
        digits.chunks(2).map(byte).collect()
    }

    fn headers(list: &[(&str, &str)]) -> Vec<Header> {
        let header = |&(name, value): &(&str, &str)| Header {
            name: name.as_bytes().into(),
            value: value.as_bytes().into(),
            is_sensitive: false,
        };
        list.iter().map(header).collect()
    }

    fn decode(decoder: &mut Decoder, block: &[u8]) -> Result<Vec<(String, String)>, Invalid> {
        let mut found = Vec::new();
        decoder.decode(block, |header| {
            let text = |text: &[u8]| String::from_utf8_lossy(text).into_owned();
            found.push((text(&header.name), text(&header.value)));
        })?;
        Ok(found)
    }

    #[test]
    fn matches_the_examples_of_the_specification() {
        // RFC 7541, C.4: requests with the Huffman code. An encoder that doesn't add `:path`
        // to the table writes the same here.
        let (mut encoder, mut decoder) = (Encoder::new(DEFAULT_SIZE), Decoder::new());
        for (list, block, size) in [
            (
                &[
                    (":method", "GET"),
                    (":scheme", "http"),
                    (":path", "/"),
                    (":authority", "www.example.com"),
                ][..],
                "8286 8441 8cf1 e3c2 e5f2 3a6b a0ab 90f4 ff",
                57,
            ),
            (
                &[
                    (":method", "GET"),
                    (":scheme", "http"),
                    (":path", "/"),
                    (":authority", "www.example.com"),
                    ("cache-control", "no-cache"),
                ],
                "8286 84be 5886 a8eb 1064 9cbf",
                110,
            ),
            (
                &[
                    (":method", "GET"),
                    (":scheme", "https"),
                    (":path", "/index.html"),
                    (":authority", "www.example.com"),
                    ("custom-key", "custom-value"),
                ],
                "8287 85bf 4088 25a8 49e9 5ba9 7d7f 8925 a849 e95b b8e8 b4bf",
                164,
            ),
        ] {
            let mut out = Vec::new();
            encoder.encode(&headers(list), &mut out);
            assert_eq!(out, bytes(block));
            let found = decode(&mut decoder, &out).expect("valid");
            let found: Vec<_> = found
                .iter()
                .map(|(name, value)| (&**name, &**value))
                .collect();
            assert_eq!(found, list);
            assert_eq!((encoder.table_size(), decoder.table_size()), (size, size));
        }
    }

    #[test]
    fn forgets_the_oldest_entries() {
        let (mut encoder, mut decoder) = (Encoder::new(DEFAULT_SIZE), Decoder::new());
        encoder.resize(100);
        for round in 0..5 {
            let value = format!("value {round}");
            let list = [("first", &*value), ("second", &*value), ("first", &*value)];
            let mut out = Vec::new();
            encoder.encode(&headers(&list), &mut out);
            assert_eq!(decode(&mut decoder, &out).expect("valid")[2].1, value);
            assert_eq!(encoder.table_size(), decoder.table_size());
            assert!(encoder.table_size() <= 100);
        }
    }

    #[test]
    fn refuses_what_is_not_valid() {
        for block in [
            "80",              // index 0
            "ff ff",           // a number without its end
            "be",              // an entry that isn't there
            "ff ffffffffff7f", // a number that is too large
            "82 20",           // a new size after a header
            "3f e2 1f",        // a size over the limit
            "00 01 61",        // no value
            "00 01 61 05 62",  // half a value
        ] {
            assert_eq!(
                decode(&mut Decoder::new(), &bytes(block)),
                Err(Invalid),
                "{block}"
            );
        }
        let mut decoder = Decoder::new();
        decoder.resize(0);
        assert_eq!(decode(&mut decoder, &[0x82]), Err(Invalid));
        assert!(decode(&mut decoder, &[0x20, 0x82]).is_ok());
    }
}
