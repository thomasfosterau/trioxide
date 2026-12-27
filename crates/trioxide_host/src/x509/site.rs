//! `X509Certificate`.

use std::cell::OnceCell;

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Throw, Value};

use super::{Certificate, canonical_ip, from_pem, list, to_pem};
use crate::{
    asymmetric::{self, Form, site::is_signed_by},
    buffer::{Encoding, encode},
    common::{get, needs_new, object, show_as},
    crypto::{
        common::{crypto_error, openssl_error},
        digests::Algorithm,
        keys::{self, Key, KeyKind},
        web_key::custom,
    },
    errors::{check_object, check_string, invalid_type, invalid_value},
    optional::provide_part,
    util::types::is_view,
};

struct Own {
    certificate: Certificate,
    public_key: OnceCell<Value>,
}

/// The digest of a signature by its algorithm.
fn digest_of(algorithm: &str) -> Option<Algorithm> {
    Some(match algorithm {
        "1.2.840.113549.1.1.4" => Algorithm::Md5,
        "1.2.840.113549.1.1.5" | "1.2.840.10045.4.1" => Algorithm::Sha1,
        "1.2.840.113549.1.1.11" | "1.2.840.10045.4.3.2" => Algorithm::Sha256,
        "1.2.840.113549.1.1.12" | "1.2.840.10045.4.3.3" => Algorithm::Sha384,
        "1.2.840.113549.1.1.13" | "1.2.840.10045.4.3.4" => Algorithm::Sha512,
        "1.2.840.113549.1.1.14" | "1.2.840.10045.4.3.1" => Algorithm::Sha224,
        _ => return None,
    })
}

fn read(bytes: &[u8]) -> Completion<Certificate> {
    let text: String = bytes.iter().copied().map(char::from).collect();
    let der = from_pem(&text).into_iter().next();
    Certificate::read(der.as_deref().unwrap_or(bytes)).ok_or_else(|| {
        if der.is_none() {
            openssl_error("0480006C", "PEM routines", "no start line")
        } else {
            openssl_error("068000A8", "asn1 encoding routines", "wrong tag")
        }
    })
}

fn construct(call: &Call<'_>) -> Completion {
    needs_new(call, "X509Certificate")?;
    let source = call.borrowed(0);
    let bytes = match source {
        Value::String(text) => encode(text, Encoding::Utf8),
        source if is_view(source) => js::with_bytes(source, <[u8]>::to_vec).unwrap_or_default(),
        source => {
            let expected = "of type string or an instance of Buffer, TypedArray, or DataView";
            return Err(invalid_type("buffer", expected, source));
        }
    };
    let own = Own {
        certificate: read(&bytes)?,
        public_key: OnceCell::new(),
    };
    let prototype = js::prototype_for(call, &class()?.1)?;
    Ok(js::host_object(&prototype.into(), Box::new(own)).into())
}

/// One of a certificate in DER.
#[cfg(feature = "tls")]
pub(crate) fn create(der: &[u8]) -> Completion {
    let own = Own {
        certificate: read(der)?,
        public_key: OnceCell::new(),
    };
    Ok(js::host_object(&(&class()?.1).into(), Box::new(own)).into())
}

fn own(value: &Value) -> Completion<&Own> {
    js::host_data(value).ok_or_else(|| {
        js::type_error(
            "Cannot read private member #own from an object whose class did not declare it",
        )
    })
}

fn this<'c>(call: &'c Call<'_>) -> Completion<&'c Certificate> {
    Ok(&own(call.this)?.certificate)
}

fn text(text: &str) -> Value {
    text.into()
}

fn maybe(text: Option<&String>) -> Value {
    text.map_or(Value::Undefined, |text| text.as_str().into())
}

fn date(text: &str) -> Completion {
    js::evaluate_new(
        &js::host_global_at(js::site!("Date"))?,
        &[text.into()],
        "Date",
    )
}

fn public_key(own: &Own) -> Completion {
    if let Some(key) = own.public_key.get() {
        return Ok(key.clone());
    }
    let key = asymmetric::import(Form::Any, KeyKind::Public, &own.certificate.public_key);
    let key =
        key.ok_or_else(|| crate::crypto::common::plain_error("Failed to read asymmetric key"))?;
    let key = keys::create(key)?;
    Ok(own.public_key.get_or_init(|| key).clone())
}

const GETTERS: [(&str, js::Code); 17] = [
    ("subject", |call| Ok(text(&this(call)?.subject.lines))),
    ("subjectAltName", |call| {
        Ok(maybe(this(call)?.other_names.as_ref()))
    }),
    ("issuer", |call| Ok(text(&this(call)?.issuer.lines))),
    ("issuerCertificate", |call| {
        this(call)?;
        Ok(Value::Undefined)
    }),
    ("infoAccess", |call| Ok(maybe(this(call)?.access.as_ref()))),
    ("validFrom", |call| Ok(text(&this(call)?.valid_from))),
    ("validTo", |call| Ok(text(&this(call)?.valid_to))),
    ("validFromDate", |call| date(&this(call)?.valid_from)),
    ("validToDate", |call| date(&this(call)?.valid_to)),
    ("fingerprint", |call| Ok(text(&this(call)?.fingerprints[0]))),
    ("fingerprint256", |call| {
        Ok(text(&this(call)?.fingerprints[1]))
    }),
    ("fingerprint512", |call| {
        Ok(text(&this(call)?.fingerprints[2]))
    }),
    ("keyUsage", |call| {
        let purposes = this(call)?.purposes.as_deref();
        Ok(purposes.map_or(Value::Undefined, list))
    }),
    ("serialNumber", |call| Ok(text(&this(call)?.serial_number))),
    ("raw", |call| {
        Ok(crate::buffer::create(this(call)?.raw.clone()))
    }),
    ("publicKey", |call| public_key(own(call.this)?)),
    ("ca", |call| Ok(this(call)?.is_authority.into())),
];

/// What `util.inspect` shows, in this order.
const SHOWN: [&str; 13] = [
    "subject",
    "subjectAltName",
    "issuer",
    "infoAccess",
    "validFrom",
    "validTo",
    "validFromDate",
    "validToDate",
    "fingerprint",
    "fingerprint256",
    "fingerprint512",
    "keyUsage",
    "serialNumber",
];

fn show(call: &Call<'_>) -> Completion {
    if js::to_number(call.borrowed(0))? < 0.0 {
        return Ok(call.this.clone());
    }
    let shown = Object::new();
    for name in SHOWN {
        shown.define_value(name, get(call.this, name)?, Attributes::ALL);
    }
    show_as("X509Certificate", &shown, call)
}

fn class() -> Completion<(Object, Object)> {
    thread_local! {
        static CLASS: OnceCell<(Object, Object)> = const { OnceCell::new() };
    }
    if let Some(own) = CLASS.with(|own| own.get().cloned()) {
        return Ok(own);
    }
    let made = js::native_class("X509Certificate", 1, None, construct)?;
    let prototype = &made.1;
    for (name, get) in GETTERS {
        prototype.define_accessor(name, get, None, Attributes::CONFIGURABLE);
    }
    prototype.define_symbol_method(custom(), 2, show);
    prototype.define_methods(&[
        ("toString", 0, |call| Ok(to_pem(&this(call)?.raw).into())),
        ("toJSON", 0, |call| Ok(to_pem(&this(call)?.raw).into())),
        ("toLegacyObject", 0, |call| {
            Ok(this(call)?.to_legacy().into())
        }),
        ("checkHost", 2, check_host),
        ("checkEmail", 2, check_email),
        ("checkIP", 2, check_ip),
        ("checkIssued", 1, |call| {
            let other = call.borrowed(0);
            let Some(other) = js::host_data::<Own>(other) else {
                let expected = "an instance of X509Certificate";
                return Err(invalid_type("otherCert", expected, other));
            };
            Ok(this(call)?.is_issued_by(&other.certificate).into())
        }),
        ("checkPrivateKey", 1, |call| {
            let key = checked_key(call.borrowed(0), KeyKind::Private)?;
            let own = &this(call)?.public_key;
            let own = asymmetric::import(Form::Any, KeyKind::Public, own);
            let public = key.to_public();
            Ok(match (public, own) {
                (Some(key), Some(own)) => key.bytes == own.bytes,
                _ => false,
            }
            .into())
        }),
        ("verify", 1, verify),
    ]);
    Ok(CLASS.with(|own| own.get_or_init(|| made).clone()))
}

fn checked_key(value: &Value, kind: KeyKind) -> Completion<&Key> {
    let Some(key) = keys::key_of(value) else {
        return Err(invalid_type("pkey", "an instance of KeyObject", value));
    };
    if key.kind != kind {
        return Err(invalid_value("pkey", value, "is invalid"));
    }
    Ok(key)
}

fn verify(call: &Call<'_>) -> Completion {
    let key = checked_key(call.borrowed(0), KeyKind::Public)?;
    let own = this(call)?;
    let Some(algorithm) = &own.algorithm else {
        return Ok(false.into());
    };
    let digest = digest_of(algorithm);
    // Ed25519 has none.
    if digest.is_none() && algorithm != "1.3.101.112" {
        let message =
            format!("Compiled programs can't verify signatures of the algorithm {algorithm}");
        return Err(crypto_error("UNSUPPORTED_OPERATION", &message));
    }
    let is_valid = key
        .public()
        .is_some_and(|key| is_signed_by(&key, digest, own.signed.clone(), &own.signature));
    Ok(is_valid.into())
}

fn invalid(message: &str) -> Throw {
    js::coded_error(ErrorKind::Type, "ERR_INVALID_ARG_VALUE", message)
}

fn checked_name(value: &Value, name: &str) -> Completion<String> {
    let text = check_string(value, name)?.to_string();
    if text.contains('\0') {
        return Err(invalid("Invalid name"));
    }
    Ok(text)
}

/// When the name of the subject counts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Subject {
    Default,
    Always,
    Never,
}

struct Rules {
    subject: Subject,
    wildcards: bool,
    partial_wildcards: bool,
    multi_label_wildcards: bool,
    single_label_subdomains: bool,
}

impl Rules {
    fn of(options: &Value) -> Completion<Self> {
        let none = Value::from(Object::new());
        let options = if options.is_undefined() {
            &none
        } else {
            options
        };
        check_object(options, "options")?;
        let subject = get(options, "subject")?;
        let flag = |name: &str, otherwise: bool| match get(options, name)? {
            Value::Undefined => Ok(otherwise),
            value @ Value::Boolean(_) => Ok(js::to_boolean(&value)),
            value => {
                let name = format!("options.{name}");
                Err(invalid_type(&name, "of type boolean", &value))
            }
        };
        if !subject.is_undefined() {
            check_string(&subject, "options.subject")?;
        }
        let own = Self {
            subject: Subject::Default,
            wildcards: flag("wildcards", true)?,
            partial_wildcards: flag("partialWildcards", true)?,
            multi_label_wildcards: flag("multiLabelWildcards", false)?,
            single_label_subdomains: flag("singleLabelSubdomains", false)?,
        };
        let subject = match &subject {
            Value::Undefined => Subject::Default,
            Value::String(name) if *name == *"default" => Subject::Default,
            Value::String(name) if *name == *"always" => Subject::Always,
            Value::String(name) if *name == *"never" => Subject::Never,
            subject => return Err(invalid_value("options.subject", subject, "is invalid")),
        };
        Ok(Self { subject, ..own })
    }

    /// Whether a host's name is one that a certificate has, by the rules of OpenSSL.
    fn matches(&self, pattern: &str, host: &str) -> bool {
        let [own, name] = [pattern, host].map(str::to_lowercase);
        if name.starts_with('.') && name.len() > 1 {
            // Any name in the domain.
            return match own.strip_suffix(&name) {
                None | Some("") => false,
                Some(start) => !self.single_label_subdomains || !start.contains('.'),
            };
        }
        if own == name {
            return true;
        }
        let Some((label, rest)) = own.split_once('.') else {
            return false;
        };
        let Some((before, after)) = label.split_once('*') else {
            return false;
        };
        if !self.wildcards
            || after.contains('*')
            || rest.contains('*')
            || !rest.contains('.')
            || rest.split('.').any(str::is_empty)
        {
            return false;
        }
        let is_whole = label == "*";
        if !is_whole && (!self.partial_wildcards || label.starts_with("xn--")) {
            return false;
        }
        let middle = name.strip_prefix(before);
        let middle = middle.and_then(|name| name.strip_suffix(rest)?.strip_suffix('.'));
        let Some(middle) = middle.and_then(|name| name.strip_suffix(after)) else {
            return false;
        };
        if is_whole && middle.is_empty() || !is_whole && name.starts_with("xn--") {
            return false;
        }
        let has_dots = is_whole && self.multi_label_wildcards;
        middle.bytes().all(|byte| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || byte == b'-'
                || (has_dots && byte == b'.')
        })
    }
}

/// The names of a certificate to check: those of a kind, or the subject's if there are none.
fn candidates<'c>(
    own: &'c Certificate,
    kind: &str,
    in_subject: &str,
    when: Subject,
) -> Vec<&'c str> {
    let pairs = own.plain_names.as_chunks().0.iter();
    let mut names: Vec<&str> = pairs
        .filter(|[own, _]| own == kind)
        .map(|[_, value]| value.as_str())
        .collect();
    if when == Subject::Always || (when == Subject::Default && names.is_empty()) {
        let parts = own.subject.parts.iter();
        let parts = parts.filter(|(own, _)| own == in_subject);
        names.extend(parts.map(|(_, value)| value.as_str()));
    }
    names
}

fn check_host(call: &Call<'_>) -> Completion {
    let name = checked_name(call.borrowed(0), "name")?;
    let rules = Rules::of(call.borrowed(1))?;
    let names = candidates(this(call)?, "DNS", "CN", rules.subject);
    let found = names.into_iter().find(|own| rules.matches(own, &name));
    Ok(found.map_or(Value::Undefined, Value::from))
}

fn check_email(call: &Call<'_>) -> Completion {
    let email = checked_name(call.borrowed(0), "email")?;
    let rules = Rules::of(call.borrowed(1))?;
    // Only the domain can be in any case.
    let split = |email: &str| {
        let (user, domain) = email.rsplit_once('@').unwrap_or(("", email));
        (user.to_owned(), domain.to_lowercase())
    };
    let names = candidates(this(call)?, "email", "emailAddress", rules.subject);
    let is_one = names.into_iter().any(|own| split(own) == split(&email));
    Ok(if is_one {
        call.argument(0)
    } else {
        Value::Undefined
    })
}

fn check_ip(call: &Call<'_>) -> Completion {
    let ip = check_string(call.borrowed(0), "ip")?.to_string();
    Rules::of(call.borrowed(1))?;
    let ip = canonical_ip(&ip).ok_or_else(|| invalid("Invalid IP"))?;
    let names = candidates(this(call)?, "IP", "", Subject::Never);
    Ok(if names.contains(&ip.as_str()) {
        call.argument(0)
    } else {
        Value::Undefined
    })
}

/// The part of `node:crypto` that is about certificates, which it has from then on.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let class = class()?.0;
        provide_part("X509Certificate".into(), (&class).into());
        let exports = object([("X509Certificate", class.into())]);
        provide_part("x509".into(), (&exports).into());
        exports
    });
    Ok(exports.into())
}
