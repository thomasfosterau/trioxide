//! PKCS#12, for the option `pfx` of `node:tls`: a key with its certificates in one encrypted file.
//!
//! Only what is encrypted with AES can be read, as OpenSSL 3 and Windows write it by default. Node
//! refuses most older files too, because their certificates are encrypted with RC2.

use trioxide_ecma::{Call, Completion, Object, Throw};

use crate::crypto::{
    cipher::checked,
    ciphers::{Cipher, Mode},
    common::{crypto_error, plain_error},
    derive::pbkdf2_with,
    digests::Algorithm,
};

const INTEGER: u8 = 0x02;
const OCTETS: u8 = 0x04;
const IDENTIFIER: u8 = 0x06;
const SEQUENCE: u8 = 0x30;
const CONTENT: u8 = 0xa0;

/// Object identifiers, as they are encoded.
const DATA: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x07\x01";
const ENCRYPTED_DATA: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x07\x06";
const PBES2: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x05\x0d";
const LOCAL_KEY_ID: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x15";
/// What the kinds of bags start with.
const BAGS: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x0c\x0a\x01";
/// What HMACs start with.
const HMACS: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x02";
/// What the SHA-2 of the newest kind start with, and AES.
const SHA2: &[u8] = b"\x60\x86\x48\x01\x65\x03\x04\x02";
const AES: &[u8] = b"\x60\x86\x48\x01\x65\x03\x04\x01";

fn unsupported() -> Throw {
    crypto_error("UNSUPPORTED_OPERATION", "Unsupported PKCS12 PFX data")
}

fn failed(message: &str) -> Throw {
    crypto_error("OPERATION_FAILED", message)
}

/// The hash function that an identifier names.
fn digest(id: &[u8]) -> Completion<Algorithm> {
    let found = match id.strip_prefix(SHA2) {
        Some([1]) => Some(Algorithm::Sha256),
        Some([2]) => Some(Algorithm::Sha384),
        Some([3]) => Some(Algorithm::Sha512),
        Some([4]) => Some(Algorithm::Sha224),
        _ => (id == b"\x2b\x0e\x03\x02\x1a").then_some(Algorithm::Sha1),
    };
    found.ok_or_else(unsupported)
}

/// The hash function of the HMAC that an identifier names.
fn hmac(id: &[u8]) -> Completion<Algorithm> {
    Ok(match id.strip_prefix(HMACS) {
        Some([7]) => Algorithm::Sha1,
        Some([8]) => Algorithm::Sha224,
        Some([9]) => Algorithm::Sha256,
        Some([10]) => Algorithm::Sha384,
        Some([11]) => Algorithm::Sha512,
        _ => return Err(unsupported()),
    })
}

/// An element of DER.
#[derive(Clone, Copy)]
struct Element<'a> {
    tag: u8,
    body: &'a [u8],
    /// With its tag and its length.
    whole: &'a [u8],
}

/// The elements one after the other.
fn elements(bytes: &[u8]) -> Completion<Vec<Element<'_>>> {
    let mut list = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        let (element, after) = split(rest).ok_or_else(|| plain_error("not enough data"))?;
        list.push(element);
        rest = after;
    }
    Ok(list)
}

/// The first element, and what is after it.
fn split(bytes: &[u8]) -> Option<(Element<'_>, &[u8])> {
    let (&[tag, first], rest) = bytes.split_first_chunk()?;
    let (length, rest) = if first < 0x80 {
        (usize::from(first), rest)
    } else {
        let count = usize::from(first & 0x7f);
        let (digits, rest) = rest.split_at_checked(count)?;
        if !(1..=4).contains(&count) {
            return None;
        }
        let length = digits
            .iter()
            .fold(0, |all, &digit| all << 8 | usize::from(digit));
        (length, rest)
    };
    let (body, after) = rest.split_at_checked(length)?;
    let whole = &bytes[..bytes.len() - after.len()];
    Some((Element { tag, body, whole }, after))
}

/// What is in an element, which has to have this tag.
fn body<'a>(element: Option<&Element<'a>>, tag: u8) -> Completion<&'a [u8]> {
    let element = element.ok_or_else(|| plain_error("field missing"))?;
    if element.tag != tag {
        return Err(plain_error("wrong tag"));
    }
    Ok(element.body)
}

fn sequence<'a>(element: Option<&Element<'a>>) -> Completion<Vec<Element<'a>>> {
    elements(body(element, SEQUENCE)?)
}

fn id<'a>(element: Option<&Element<'a>>) -> Completion<&'a [u8]> {
    body(element, IDENTIFIER)
}

fn number(element: Option<&Element<'_>>) -> Completion<u32> {
    let bytes = body(element, INTEGER)?;
    let digits = bytes.iter().skip_while(|&&digit| digit == 0);
    digits
        .copied()
        .try_fold(0_u32, |all, digit| {
            all.checked_mul(256)?.checked_add(digit.into())
        })
        .ok_or_else(unsupported)
}

/// Decrypts what an algorithm and its parameters have encrypted.
fn decrypt(algorithm: &[Element<'_>], encrypted: &[u8], passphrase: &[u8]) -> Completion<Vec<u8>> {
    if id(algorithm.first())? != PBES2 {
        return Err(unsupported());
    }
    let parameters = sequence(algorithm.get(1))?;
    let derivation = sequence(parameters.first())?;
    let encryption = sequence(parameters.get(1))?;
    let derivation = sequence(derivation.get(1))?;
    let mut others = derivation.iter().skip(2);
    let algorithm = match others.find(|it| it.tag == SEQUENCE) {
        None => Algorithm::Sha1,
        some => hmac(id(sequence(some)?.first())?)?,
    };
    let length = match id(encryption.first())?.strip_prefix(AES) {
        Some([0x02]) => 16,
        Some([0x16]) => 24,
        Some([0x2a]) => 32,
        _ => return Err(unsupported()),
    };
    let salt = body(derivation.first(), OCTETS)?;
    let rounds = number(derivation.get(1))?;
    let key = Some(rounds).filter(|&rounds| rounds > 0);
    let key = key.and_then(|rounds| pbkdf2_with(algorithm, passphrase, salt, rounds, length));
    let iv = body(encryption.get(1), OCTETS)?;
    let cipher = key.and_then(|key| Cipher::new(Mode::Cbc, &key, iv, false));
    let mut cipher = cipher.ok_or_else(unsupported)?;
    let mut output = checked(cipher.update(encrypted), "update")?;
    output.extend(checked(cipher.finish(), "final")?);
    Ok(output)
}

/// The key for the check of a file, as appendix B of RFC 7292 derives it.
fn check_key(algorithm: Algorithm, password: &[u8], salt: &[u8], rounds: u32) -> Vec<u8> {
    let is_long = matches!(algorithm, Algorithm::Sha384 | Algorithm::Sha512);
    let size = if is_long { 128 } else { 64 };
    let mut hash = algorithm.hash();
    hash.update(&vec![3; size]);
    for part in [salt, password] {
        let length = part.len().next_multiple_of(size);
        let filled: Vec<u8> = part.iter().copied().cycle().take(length).collect();
        hash.update(&filled);
    }
    let mut key = hash.finish(algorithm.size());
    for _ in 1..rounds {
        let mut hash = algorithm.hash();
        hash.update(&key);
        key = hash.finish(algorithm.size());
    }
    key
}

fn check(content: &[u8], data: &Element<'_>, passphrase: &str) -> Completion<()> {
    let data = sequence(Some(data))?;
    let info = sequence(data.first())?;
    let algorithm = digest(id(sequence(info.first())?.first())?)?;
    let expected = body(info.get(1), OCTETS)?;
    let salt = body(data.get(1), OCTETS)?;
    let rounds = match data.get(2) {
        None => 1,
        rounds => number(rounds)?,
    };
    let units = passphrase.encode_utf16().chain([0]);
    let password: Vec<u8> = units.flat_map(u16::to_be_bytes).collect();
    let is_right = |password: &[u8]| {
        let key = check_key(algorithm, password, salt, rounds);
        algorithm.hmac(&key).is_some_and(|mut mac| {
            mac.update(content);
            mac.finish(algorithm.size()) == expected
        })
    };
    // No passphrase at all isn't an empty one.
    if passphrase.is_empty() && is_right(&[]) || is_right(&password) {
        return Ok(());
    }
    Err(plain_error("mac verify failure"))
}

/// The content of a part of the file.
fn open_part(part: Option<&Element<'_>>, passphrase: &[u8]) -> Completion<Vec<u8>> {
    let part = sequence(part)?;
    let kind = id(part.first())?;
    let inner = elements(body(part.get(1), CONTENT)?)?;
    if kind == DATA {
        return Ok(body(inner.first(), OCTETS)?.to_vec());
    }
    if kind != ENCRYPTED_DATA {
        return Err(unsupported());
    }
    let info = sequence(sequence(inner.first())?.get(1))?;
    let algorithm = sequence(info.get(1))?;
    let encrypted = info.get(2).ok_or_else(|| plain_error("field missing"))?;
    decrypt(&algorithm, encrypted.body, passphrase)
}

/// A key or a certificate with the identifier that those which belong together share.
struct Item {
    id: Option<Vec<u8>>,
    bytes: Vec<u8>,
}

#[derive(Default)]
struct Items {
    keys: Vec<Item>,
    certificates: Vec<Item>,
}

/// The identifier in the attributes of a bag.
fn local_id(attributes: Option<&Element<'_>>) -> Completion<Option<Vec<u8>>> {
    let Some(attributes) = attributes else {
        return Ok(None);
    };
    for attribute in elements(attributes.body)? {
        let attribute = sequence(Some(&attribute))?;
        if id(attribute.first())? == LOCAL_KEY_ID {
            return Ok(attribute.get(1).map(|value| value.body.to_vec()));
        }
    }
    Ok(None)
}

/// Collects the keys and certificates in a part.
fn collect(content: &[u8], passphrase: &[u8], found: &mut Items) -> Completion<()> {
    for bag in sequence(elements(content)?.first())? {
        let bag = sequence(Some(&bag))?;
        let kind = id(bag.first())?;
        let value = elements(body(bag.get(1), CONTENT)?)?;
        let inner = value.first();
        let id = local_id(bag.get(2))?;
        match kind.strip_prefix(BAGS) {
            Some([1]) => {
                let bytes = inner.map(|it| it.whole.to_vec()).unwrap_or_default();
                found.keys.push(Item { id, bytes });
            }
            Some([2]) => {
                let inner = sequence(inner)?;
                let encrypted = body(inner.get(1), OCTETS)?;
                let bytes = decrypt(&sequence(inner.first())?, encrypted, passphrase)?;
                found.keys.push(Item { id, bytes });
            }
            Some([3]) => {
                let certificate = elements(body(sequence(inner)?.get(1), CONTENT)?)?;
                let bytes = body(certificate.first(), OCTETS)?.to_vec();
                found.certificates.push(Item { id, bytes });
            }
            Some([6]) => {
                collect(inner.map_or(&[], |it| it.whole), passphrase, found)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// What a file has, as DER.
pub(super) struct Opened {
    pub(super) certificate: Vec<u8>,
    pub(super) key: Vec<u8>,
    pub(super) others: Vec<Vec<u8>>,
}

/// The certificate and its key in a file, and the other certificates.
pub(super) fn open(bytes: &[u8], passphrase: &str) -> Completion<Opened> {
    let secret = passphrase.as_bytes();
    let file = sequence(elements(bytes)?.first())?;
    let content = open_part(file.get(1), &[])?;
    if let Some(data) = file.get(2) {
        check(&content, data, passphrase)?;
    }
    let mut found = Items::default();
    for part in sequence(elements(&content)?.first())? {
        collect(&open_part(Some(&part), secret)?, secret, &mut found)?;
    }
    let Items { keys, certificates } = &mut found;
    if keys.is_empty() {
        return Err(failed("Unable to load private key from PFX data"));
    }
    let key = keys.swap_remove(0);
    if certificates.is_empty() {
        return Err(failed("Unable to load PFX certificate"));
    }
    let mut ids = certificates.iter().map(|it| &it.id);
    let index = ids.position(|id| id.is_some() && *id == key.id);
    let own = certificates.remove(index.unwrap_or_default());
    Ok(Opened {
        certificate: own.bytes,
        key: key.bytes,
        others: found.certificates.into_iter().map(|it| it.bytes).collect(),
    })
}

/// `internal/tls/pfx`, which programs have that use the option.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(Object::new().into())
}
