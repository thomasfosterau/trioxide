//! What is in a certificate, for `node:crypto` and `node:tls`.

#[cfg(feature = "certificate")]
pub mod site;

use std::{
    fmt::Write as _,
    net::{Ipv4Addr, Ipv6Addr},
};

use sha1::{Digest as _, Sha1};
use sha2::{Sha256, Sha512};
use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Value};

use crate::{
    buffer::{self, Encoding, decode, encode},
    common::object,
};

const BOOLEAN: u8 = 1;
const INTEGER: u8 = 2;
const BIT_STRING: u8 = 3;
const OCTET_STRING: u8 = 4;
const OBJECT_IDENTIFIER: u8 = 6;
const BMP_STRING: u8 = 30;
const UNIVERSAL_STRING: u8 = 28;
const T61_STRING: u8 = 20;
const GENERALIZED_TIME: u8 = 24;
const SEQUENCE: u8 = 0x30;

/// A value in DER.
#[derive(Clone, Copy)]
struct Item<'a> {
    tag: u8,
    content: &'a [u8],
    /// The tag, the length and the content.
    whole: &'a [u8],
}

impl<'a> Item<'a> {
    fn items(self) -> Items<'a> {
        Items(self.content)
    }

    /// The bytes of a bit string that has whole ones.
    fn bits(self) -> Option<&'a [u8]> {
        match self.content {
            [0, bytes @ ..] if self.tag == BIT_STRING => Some(bytes),
            _ => None,
        }
    }
}

/// The values that follow each other in DER. It ends early if they aren't well-formed.
struct Items<'a>(&'a [u8]);

impl<'a> Items<'a> {
    fn expect(&mut self, tag: u8) -> Option<Item<'a>> {
        self.next_if(tag)
    }

    fn next_if(&mut self, tag: u8) -> Option<Item<'a>> {
        (self.0.first() == Some(&tag)).then(|| self.next())?
    }
}

impl<'a> Iterator for Items<'a> {
    type Item = Item<'a>;

    fn next(&mut self) -> Option<Item<'a>> {
        let whole = self.0;
        let (&tag, rest) = whole.split_first()?;
        let (&first, mut rest) = rest.split_first()?;
        let mut length = usize::from(first);
        if first & 0x80 != 0 {
            let (bytes, others) = rest.split_at_checked(usize::from(first & 0x7f))?;
            if bytes.is_empty() || bytes.len() > 4 {
                return None;
            }
            length = bytes
                .iter()
                .fold(0, |length, &byte| length << 8 | usize::from(byte));
            rest = others;
        }
        let (content, rest) = rest.split_at_checked(length)?;
        self.0 = rest;
        Some(Item {
            tag,
            content,
            whole: &whole[..whole.len() - rest.len()],
        })
    }
}

/// An object identifier with dots.
fn dotted(identifier: &[u8]) -> String {
    let mut text = String::new();
    let mut value = 0_u128;
    for &byte in identifier {
        value = value << 7 | u128::from(byte & 0x7f);
        if byte & 0x80 != 0 {
            continue;
        }
        if text.is_empty() {
            let first = (value / 40).min(2);
            let _ = write!(text, "{first}.{}", value - first * 40);
        } else {
            let _ = write!(text, ".{value}");
        }
        value = 0;
    }
    text
}

/// The short names that OpenSSL has for what is in a name.
fn attribute(identifier: &[u8]) -> String {
    let dotted = dotted(identifier);
    let name = match dotted.as_str() {
        "2.5.4.3" => "CN",
        "2.5.4.4" => "SN",
        "2.5.4.5" => "serialNumber",
        "2.5.4.6" => "C",
        "2.5.4.7" => "L",
        "2.5.4.8" => "ST",
        "2.5.4.9" => "street",
        "2.5.4.10" => "O",
        "2.5.4.11" => "OU",
        "2.5.4.12" => "title",
        "2.5.4.13" => "description",
        "2.5.4.15" => "businessCategory",
        "2.5.4.16" => "postalAddress",
        "2.5.4.17" => "postalCode",
        "2.5.4.18" => "postOfficeBox",
        "2.5.4.20" => "telephoneNumber",
        "2.5.4.41" => "name",
        "2.5.4.42" => "GN",
        "2.5.4.43" => "initials",
        "2.5.4.44" => "generationQualifier",
        "2.5.4.45" => "x500UniqueIdentifier",
        "2.5.4.46" => "dnQualifier",
        "2.5.4.65" => "pseudonym",
        "2.5.4.72" => "role",
        "2.5.4.97" => "organizationIdentifier",
        "0.9.2342.19200300.100.1.1" => "UID",
        "0.9.2342.19200300.100.1.25" => "DC",
        "1.2.840.113549.1.9.1" => "emailAddress",
        "1.2.840.113549.1.9.2" => "unstructuredName",
        "1.3.6.1.4.1.311.60.2.1.1" => "jurisdictionL",
        "1.3.6.1.4.1.311.60.2.1.2" => "jurisdictionST",
        "1.3.6.1.4.1.311.60.2.1.3" => "jurisdictionC",
        _ => return dotted,
    };
    name.to_owned()
}

fn string(item: Item<'_>) -> String {
    match item.tag {
        BMP_STRING => {
            let units = item.content.as_chunks().0.iter();
            char::decode_utf16(units.map(|&unit| u16::from_be_bytes(unit)))
                .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect()
        }
        UNIVERSAL_STRING => {
            let units = item.content.as_chunks().0.iter();
            units
                .map(|&unit| u32::from_be_bytes(unit))
                .map(|unit| char::from_u32(unit).unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect()
        }
        T61_STRING => item.content.iter().map(|&byte| char::from(byte)).collect(),
        _ => String::from_utf8_lossy(item.content).into_owned(),
    }
}

/// The parts of a name: what each is, its value, and whether it belongs to the one before.
fn attributes(name: Item<'_>) -> Vec<(String, String, bool)> {
    let mut attributes = Vec::new();
    for set in name.items() {
        for (index, pair) in set.items().enumerate() {
            let mut pair = pair.items();
            if let (Some(kind), Some(value)) = (pair.expect(OBJECT_IDENTIFIER), pair.next()) {
                attributes.push((attribute(kind.content), string(value), index > 0));
            }
        }
    }
    attributes
}

/// Escapes a value in a name as RFC 2253 says.
fn escape(value: &str) -> String {
    let mut text = String::new();
    let last = value.chars().count().saturating_sub(1);
    for (index, c) in value.chars().enumerate() {
        let is_special = matches!(c, ',' | '+' | '"' | '\\' | '<' | '>' | ';')
            || (index == 0 && matches!(c, ' ' | '#'))
            || (index == last && c == ' ');
        if c.is_ascii_control() {
            let _ = write!(text, "\\{:02X}", u32::from(c));
            continue;
        }
        if is_special {
            text.push('\\');
        }
        text.push(c);
    }
    text
}

/// A name as a list of lines, as `X509Certificate` has it.
fn lines(name: Item<'_>) -> String {
    let mut text = String::new();
    for (index, (kind, value, is_same)) in attributes(name).into_iter().enumerate() {
        if index > 0 {
            text.push_str(if is_same { " + " } else { "\n" });
        }
        let _ = write!(text, "{kind}={}", escape(&value));
    }
    text
}

/// A name in the other names of a certificate, where the last part comes first.
fn directory(name: Item<'_>) -> String {
    let mut sets: Vec<_> = name.items().collect();
    sets.reverse();
    let sets = sets.into_iter().map(|set| {
        let one = Item {
            content: set.whole,
            ..set
        };
        lines(one).replace(" + ", "+")
    });
    sets.collect::<Vec<_>>().join(",")
}

/// Text that could be taken for something else is in quotes, as in JSON.
fn quoted(kind: &str, value: &str, is_utf8: bool) -> String {
    let is_plain = |c: char| {
        !matches!(c, '"' | '\\' | ',' | '\'')
            && (matches!(c, ' '..='~') || (is_utf8 && !c.is_ascii()))
    };
    if value.chars().all(is_plain) {
        return format!("{kind}:{value}");
    }
    let mut text = format!("{kind}:\"");
    for c in value.chars() {
        match c {
            '"' | '\\' => text.extend(['\\', c]),
            ',' | '\0'..='\x1f' | '\x7f' => {
                let _ = write!(text, "\\u{:04x}", u32::from(c));
            }
            c if c.is_ascii() || is_utf8 => text.push(c),
            c => {
                let _ = write!(text, "\\u{:04x}", u32::from(c));
            }
        }
    }
    text + "\""
}

fn address(bytes: &[u8]) -> String {
    let parts: Vec<String> = match bytes.len() {
        4 => {
            return bytes
                .iter()
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join(".");
        }
        16 => bytes
            .as_chunks()
            .0
            .iter()
            .map(|&pair| format!("{:X}", u16::from_be_bytes(pair)))
            .collect(),
        length => return format!("<invalid length={length}>"),
    };
    parts.join(":")
}

fn general_name(name: Item<'_>) -> String {
    // They are ASCII. Anything else stays the bytes it is.
    let latin1 = || -> String { name.content.iter().map(|&byte| char::from(byte)).collect() };
    match name.tag & 0x1f {
        0 => "othername:<unsupported>".to_owned(),
        1 => quoted("email", &latin1(), false),
        2 => quoted("DNS", &latin1(), false),
        3 => "X400Name:<unsupported>".to_owned(),
        4 => name.items().next().map_or_else(String::new, |name| {
            quoted("DirName", &directory(name), true)
        }),
        5 => "EdiPartyName:<unsupported>".to_owned(),
        6 => quoted("URI", &latin1(), false),
        7 => format!("IP Address:{}", address(name.content)),
        _ => format!("Registered ID:{}", dotted(name.content)),
    }
}

/// The kind and the value of a name that programs can ask for.
#[cfg(feature = "certificate")]
fn plain_name(name: Item<'_>) -> Option<[String; 2]> {
    let (kind, value) = match name.tag & 0x1f {
        1 => ("email", string(name)),
        2 => ("DNS", string(name)),
        7 => ("IP", address(name.content)),
        _ => return None,
    };
    Some([kind.to_owned(), value])
}

/// Where to find out more about who made a certificate.
fn access(descriptions: Item<'_>) -> String {
    let lines = descriptions.items().filter_map(|description| {
        let mut description = description.items();
        let method = dotted(description.expect(OBJECT_IDENTIFIER)?.content);
        let method = match method.as_str() {
            "1.3.6.1.5.5.7.48.1" => "OCSP",
            "1.3.6.1.5.5.7.48.2" => "CA Issuers",
            "1.3.6.1.5.5.7.48.3" => "AD Time Stamping",
            "1.3.6.1.5.5.7.48.5" => "CA Repository",
            method => method,
        };
        Some(format!("{method} - {}", general_name(description.next()?)))
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// A time as OpenSSL prints it.
fn time(item: Item<'_>) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let text = std::str::from_utf8(item.content).ok()?;
    let (year, rest) = if item.tag == GENERALIZED_TIME {
        text.split_at_checked(4)?
    } else {
        text.split_at_checked(2)?
    };
    let mut year: u32 = year.parse().ok()?;
    if item.tag != GENERALIZED_TIME {
        year += if year < 50 { 2000 } else { 1900 };
    }
    let part = |index: usize| rest.get(index * 2..index * 2 + 2);
    let month = MONTHS.get(part(0)?.parse::<usize>().ok()?.checked_sub(1)?)?;
    let day: u32 = part(1)?.parse().ok()?;
    let (hour, minute, second) = (part(2)?, part(3)?, part(4)?);
    Some(format!(
        "{month} {day:2} {hour}:{minute}:{second} {year} GMT"
    ))
}

fn hexadecimal(bytes: &[u8], separator: &str) -> String {
    let bytes: Vec<_> = bytes.iter().map(|byte| format!("{byte:02X}")).collect();
    bytes.join(separator)
}

/// An integer without the zeros before it.
fn magnitude(bytes: &[u8]) -> &[u8] {
    let start = bytes.iter().position(|&byte| byte != 0);
    &bytes[start.unwrap_or(bytes.len().saturating_sub(1))..]
}

fn serial_number(bytes: &[u8]) -> String {
    if bytes.first().is_none_or(|first| first & 0x80 == 0) {
        return match magnitude(bytes) {
            [] | [0] => "0".to_owned(),
            bytes => hexadecimal(bytes, ""),
        };
    }
    let mut bytes: Vec<u8> = bytes.iter().map(|byte| !byte).collect();
    for byte in bytes.iter_mut().rev() {
        let (sum, has_overflowed) = byte.overflowing_add(1);
        *byte = sum;
        if !has_overflowed {
            break;
        }
    }
    format!("-{}", hexadecimal(magnitude(&bytes), ""))
}

/// What the extensions of a certificate say.
#[derive(Default)]
struct Extensions<'a> {
    names: Option<String>,
    /// The names that can be checked: kinds and values in turn.
    #[cfg(feature = "certificate")]
    plain_names: Vec<String>,
    access: Option<String>,
    purposes: Option<Vec<String>>,
    is_authority: bool,
    /// Whether the key can sign certificates.
    signs: Option<bool>,
    own_key: Option<&'a [u8]>,
    issuer_key: Option<&'a [u8]>,
}

impl<'a> Extensions<'a> {
    fn read(list: Item<'a>) -> Self {
        let mut own = Self::default();
        for extension in list.items() {
            own.add(extension.items());
        }
        own
    }

    fn add(&mut self, mut extension: Items<'a>) -> Option<()> {
        let identifier = dotted(extension.expect(OBJECT_IDENTIFIER)?.content);
        extension.next_if(BOOLEAN);
        let value = Items(extension.expect(OCTET_STRING)?.content).next()?;
        match identifier.as_str() {
            "2.5.29.14" => self.own_key = Some(value.content),
            "2.5.29.15" => {
                let bits = value.content.get(1).copied().unwrap_or_default();
                self.signs = Some(bits & 0b100 != 0);
            }
            "2.5.29.17" => {
                let names: Vec<_> = value.items().map(general_name).collect();
                self.names = Some(names.join(", "));
                #[cfg(feature = "certificate")]
                {
                    self.plain_names = value.items().filter_map(plain_name).flatten().collect();
                }
            }
            "2.5.29.19" => {
                let flag = value.items().next_if(BOOLEAN);
                self.is_authority = flag.is_some_and(|flag| flag.content != [0]);
            }
            "2.5.29.35" => self.issuer_key = value.items().next_if(0x80).map(|key| key.content),
            "2.5.29.37" => {
                let purposes = value.items().map(|purpose| dotted(purpose.content));
                self.purposes = Some(purposes.collect());
            }
            "1.3.6.1.5.5.7.1.1" => self.access = Some(access(value)),
            _ => {}
        }
        Some(())
    }
}

/// A name: as lines, and the kinds and values of its parts.
pub(crate) struct Name {
    pub lines: String,
    pub parts: Vec<(String, String)>,
}

impl Name {
    fn read(name: Item<'_>) -> Self {
        let parts = attributes(name).into_iter();
        Self {
            lines: lines(name),
            parts: parts.map(|(kind, value, _)| (kind, value)).collect(),
        }
    }
}

/// The key of a certificate as Node shows it.
pub(crate) enum KeyInfo {
    Rsa {
        bits: u32,
        modulus: String,
        exponent: String,
        /// The whole key.
        bytes: Vec<u8>,
    },
    Curve {
        name: &'static str,
        bits: u32,
        point: Vec<u8>,
    },
}

impl KeyInfo {
    fn read(whole: Item<'_>) -> Option<Self> {
        let mut key = whole.items();
        let mut algorithm = key.expect(SEQUENCE)?.items();
        let bits = key.next()?.bits()?;
        let kind = algorithm.next()?;
        Some(match dotted(kind.content).as_str() {
            "1.2.840.113549.1.1.1" | "1.2.840.113549.1.1.10" => {
                let mut numbers = Items(bits).next()?.items();
                let modulus = magnitude(numbers.expect(INTEGER)?.content);
                let exponent = hexadecimal(magnitude(numbers.expect(INTEGER)?.content), "");
                let size = modulus.len() * 8 - modulus.first()?.leading_zeros() as usize;
                let exponent = exponent.trim_start_matches('0').to_lowercase();
                Self::Rsa {
                    bits: u32::try_from(size).ok()?,
                    modulus: hexadecimal(modulus, ""),
                    exponent: format!("0x{exponent}"),
                    bytes: whole.whole.to_vec(),
                }
            }
            "1.2.840.10045.2.1" => {
                let curve = dotted(algorithm.expect(OBJECT_IDENTIFIER)?.content);
                let (name, size) = match curve.as_str() {
                    "1.2.840.10045.3.1.7" => ("prime256v1", 256),
                    "1.3.132.0.34" => ("secp384r1", 384),
                    "1.3.132.0.35" => ("secp521r1", 521),
                    "1.3.132.0.10" => ("secp256k1", 256),
                    "1.3.132.0.33" => ("secp224r1", 224),
                    "1.2.840.10045.3.1.1" => ("prime192v1", 192),
                    _ => return None,
                };
                Self::Curve {
                    name,
                    bits: size,
                    point: bits.to_vec(),
                }
            }
            _ => return None,
        })
    }
}

/// What is in a certificate.
pub(crate) struct Certificate {
    /// All of it in DER.
    pub raw: Vec<u8>,
    pub subject: Name,
    pub issuer: Name,
    pub other_names: Option<String>,
    /// Where to find out more about the issuer, in lines.
    pub access: Option<String>,
    pub valid_from: String,
    pub valid_to: String,
    pub serial_number: String,
    /// Those of SHA-1, SHA-256 and SHA-512.
    pub fingerprints: [String; 3],
    pub purposes: Option<Vec<String>>,
    pub is_authority: bool,
    pub key: Option<KeyInfo>,
    #[cfg(feature = "certificate")]
    pub public_key: Vec<u8>,
    /// What it's signed with, unless there are two algorithms.
    #[cfg(feature = "certificate")]
    pub algorithm: Option<String>,
    #[cfg(feature = "certificate")]
    pub signed: Vec<u8>,
    #[cfg(feature = "certificate")]
    pub signature: Vec<u8>,
    /// The identifiers of its own key and of the issuer's.
    own_key: Option<Vec<u8>>,
    issuer_key: Option<Vec<u8>>,
    /// Whether the key may sign certificates.
    signs: bool,
    /// The names that can be checked, kinds and values in turn.
    #[cfg(feature = "certificate")]
    pub plain_names: Vec<String>,
}

impl Certificate {
    /// Reads DER.
    pub(crate) fn read(der: &[u8]) -> Option<Self> {
        let certificate = Items(der).expect(SEQUENCE)?;
        let mut parts = certificate.items();
        let signed = parts.expect(SEQUENCE)?;
        let algorithm = parts.expect(SEQUENCE)?;
        let signature = parts.next()?.bits()?;

        let mut parts = signed.items();
        parts.next_if(0xa0);
        let serial = parts.expect(INTEGER)?;
        let signed_algorithm = parts.expect(SEQUENCE)?;
        let issuer = parts.expect(SEQUENCE)?;
        let mut validity = parts.expect(SEQUENCE)?.items();
        let subject = parts.expect(SEQUENCE)?;
        let key = parts.expect(SEQUENCE)?;
        let extensions = parts
            .find(|part| part.tag == 0xa3)
            .and_then(|part| part.items().next())
            .map(Extensions::read)
            .unwrap_or_default();
        let whole = certificate.whole;
        #[cfg(not(feature = "certificate"))]
        let _ = (signature, algorithm, signed_algorithm);
        Some(Self {
            raw: der.to_vec(),
            subject: Name::read(subject),
            issuer: Name::read(issuer),
            other_names: extensions.names,
            access: extensions.access,
            valid_from: time(validity.next()?)?,
            valid_to: time(validity.next()?)?,
            serial_number: serial_number(serial.content),
            fingerprints: [
                hexadecimal(&Sha1::digest(whole), ":"),
                hexadecimal(&Sha256::digest(whole), ":"),
                hexadecimal(&Sha512::digest(whole), ":"),
            ],
            purposes: extensions.purposes,
            is_authority: extensions.is_authority && extensions.signs != Some(false),
            key: KeyInfo::read(key),
            #[cfg(feature = "certificate")]
            public_key: key.whole.to_vec(),
            #[cfg(feature = "certificate")]
            algorithm: (algorithm.whole == signed_algorithm.whole).then(|| {
                let kind = algorithm.items().next();
                kind.map_or_else(String::new, |kind| dotted(kind.content))
            }),
            #[cfg(feature = "certificate")]
            signed: signed.whole.to_vec(),
            #[cfg(feature = "certificate")]
            signature: signature.to_vec(),
            own_key: extensions.own_key.map(<[u8]>::to_vec),
            issuer_key: extensions.issuer_key.map(<[u8]>::to_vec),
            signs: extensions.signs != Some(false),
            #[cfg(feature = "certificate")]
            plain_names: extensions.plain_names,
        })
    }

    /// Whether this says that another one is its issuer's. The signature can still be wrong.
    pub(crate) fn is_issued_by(&self, other: &Self) -> bool {
        let is_key = match (&self.issuer_key, &other.own_key) {
            (Some(issuer), Some(own)) => issuer == own,
            _ => true,
        };
        self.issuer.lines == other.subject.lines && other.signs && is_key
    }

    /// The object that `getPeerCertificate()` returns, with Node's names in its order.
    pub(crate) fn to_legacy(&self) -> Object {
        let legacy = object([
            ("subject", group(&self.subject.parts).into()),
            ("issuer", group(&self.issuer.parts).into()),
        ]);
        let add = |name: &str, value: Value| {
            legacy.define_value(name, value, Attributes::ALL);
        };
        if let Some(names) = &self.other_names {
            add("subjectaltname", names.as_str().into());
        }
        if let Some(access) = &self.access {
            add("infoAccess", access_of(access).into());
        }
        add("ca", self.is_authority.into());
        match &self.key {
            None => {}
            Some(KeyInfo::Rsa {
                bits,
                modulus,
                exponent,
                bytes,
            }) => {
                add("modulus", modulus.as_str().into());
                add("bits", (*bits).into());
                add("exponent", exponent.as_str().into());
                add("pubkey", buffer::create(bytes.clone()));
            }
            Some(KeyInfo::Curve { name, bits, point }) => {
                add("bits", (*bits).into());
                add("pubkey", buffer::create(point.clone()));
                add("asn1Curve", (*name).into());
                let own = match *name {
                    "prime256v1" => Some("P-256"),
                    "secp384r1" => Some("P-384"),
                    "secp521r1" => Some("P-521"),
                    _ => None,
                };
                if let Some(own) = own {
                    add("nistCurve", own.into());
                }
            }
        }
        add("valid_from", self.valid_from.as_str().into());
        add("valid_to", self.valid_to.as_str().into());
        let names = ["fingerprint", "fingerprint256", "fingerprint512"];
        for (name, own) in names.into_iter().zip(&self.fingerprints) {
            add(name, own.as_str().into());
        }
        if let Some(purposes) = &self.purposes {
            add("ext_key_usage", list(purposes));
        }
        add("serialNumber", self.serial_number.as_str().into());
        add("raw", buffer::create(self.raw.clone()));
        legacy
    }
}

pub(crate) fn list(texts: &[String]) -> Value {
    js::create_array_from_list(texts.iter().map(|text| text.as_str().into())).into()
}

/// Values by their kinds. What is there several times is a list.
fn group(parts: &[(String, String)]) -> Object {
    let groups = Object::create(None);
    for (index, (kind, _)) in parts.iter().enumerate() {
        if parts[..index].iter().any(|(other, _)| other == kind) {
            continue;
        }
        let values = parts.iter().filter(|(own, _)| own == kind);
        let values: Vec<String> = values.map(|(_, value)| value.clone()).collect();
        let value = match values.as_slice() {
            [value] => value.as_str().into(),
            values => list(values),
        };
        groups.define_value(kind.as_str(), value, Attributes::ALL);
    }
    groups
}

/// The lines of where to find out more as lists by the method.
fn access_of(text: &str) -> Object {
    let mut parts: Vec<(&str, Vec<String>)> = Vec::new();
    for line in text.split('\n') {
        let (method, value) = line.split_once(':').unwrap_or((line, line));
        let value = unquoted(value);
        match parts.iter_mut().find(|(own, _)| *own == method) {
            Some((_, values)) => values.push(value),
            None => parts.push((method, vec![value])),
        }
    }
    let access = Object::create(None);
    for (method, values) in parts {
        access.define_value(method, list(&values), Attributes::ALL);
    }
    access
}

/// What [`quoted`] made of a value.
fn unquoted(text: &str) -> String {
    let inner = text
        .strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'));
    let Some(inner) = inner else {
        return text.to_owned();
    };
    let mut value = String::new();
    let mut characters = inner.chars();
    while let Some(c) = characters.next() {
        if c != '\\' {
            value.push(c);
            continue;
        }
        match characters.next() {
            Some('u') => {
                let digits: String = characters.by_ref().take(4).collect();
                let code = u32::from_str_radix(&digits, 16).unwrap_or_default();
                value.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
            }
            escaped => value.extend(escaped),
        }
    }
    value
}

/// The certificates in PEM, as DER.
pub(crate) fn from_pem(text: &str) -> Vec<Vec<u8>> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some((_, start)) = rest.split_once("-----BEGIN ") {
        rest = start;
        let labels = ["X509 CERTIFICATE", "TRUSTED CERTIFICATE", "CERTIFICATE"];
        let label = labels.iter().find(|label| start.starts_with(**label));
        let body = label.and_then(|label| start[label.len()..].strip_prefix("-----"));
        let Some(body) = body else {
            continue;
        };
        let ends = labels.iter().filter_map(|label| {
            let end = format!("-----END {label}-----");
            body.find(&end).map(|index| (index, end.len()))
        });
        let Some((end, length)) = ends.min() else {
            continue;
        };
        found.push(encode(&body[..end].into(), Encoding::Base64));
        rest = &body[end + length..];
    }
    found
}

/// A certificate in PEM, in lines of 64 characters.
pub(crate) fn to_pem(der: &[u8]) -> String {
    let text = decode(der, Encoding::Base64).to_string();
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in text.as_bytes().chunks(64) {
        pem.extend(line.iter().copied().map(char::from));
        pem.push('\n');
    }
    pem + "-----END CERTIFICATE-----\n"
}

/// An IP address in the one way that certificates have it.
pub(crate) fn canonical_ip(text: &str) -> Option<String> {
    if let Ok(ip) = text.parse::<Ipv4Addr>() {
        return Some(ip.to_string());
    }
    let ip: Ipv6Addr = text.parse().ok()?;
    let groups = ip.segments().map(|group| format!("{group:X}"));
    Some(groups.join(":"))
}

fn make_exports() -> Object {
    let exports = Object::new();
    exports.define_functions(&[
        ("canonicalIp", 1, |call| {
            let ip = canonical_ip(&js::to_string(call.borrowed(0))?.to_string());
            Ok(ip.map_or(Value::Undefined, Value::from))
        }),
        ("fromPem", 1, |call| {
            let found = from_pem(&js::to_string(call.borrowed(0))?.to_string());
            Ok(js::create_array_from_list(found.into_iter().map(buffer::create)).into())
        }),
        ("isIssuedBy", 2, |call| {
            Ok(certificate(call.borrowed(0))?
                .is_issued_by(certificate(call.borrowed(1))?)
                .into())
        }),
        ("read", 1, |call| {
            let own = js::with_bytes(call.borrowed(0), Certificate::read).flatten();
            Ok(own.map_or(Value::Undefined, |own| {
                js::host_object(&Value::Null, Box::new(own)).into()
            }))
        }),
        ("toLegacy", 1, |call| {
            Ok(certificate(call.borrowed(0))?.to_legacy().into())
        }),
        ("toPem", 1, |call| {
            let pem = js::with_bytes(call.borrowed(0), to_pem);
            Ok(pem.map_or(Value::Undefined, Value::from))
        }),
    ]);
    exports
}

fn certificate(value: &Value) -> Completion<&Certificate> {
    js::host_data(value).ok_or_else(|| js::type_error("Not a certificate"))
}

/// What `node:tls` needs of certificates.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(crate::exports!(make_exports()).into())
}

/// The whole key in a certificate in DER.
#[cfg(feature = "asymmetric")]
pub(crate) fn key_in(der: &[u8]) -> Option<Vec<u8>> {
    let mut parts = Items(der).expect(SEQUENCE)?.items();
    let mut parts = parts.expect(SEQUENCE)?.items();
    parts.next_if(0xa0);
    parts.expect(INTEGER)?;
    // The algorithm, the issuer, the time and the subject.
    let key = parts.nth(4)?;
    (key.tag == SEQUENCE).then(|| key.whole.to_vec())
}
