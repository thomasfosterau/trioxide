//! The options of TLS that both sides have, and `tls.SecureContext`, which keeps them.

use std::{cell::OnceCell, rc::Rc};

use rustls::{
    NamedGroup, SignatureScheme, SupportedProtocolVersion,
    pki_types::{CertificateDer, CertificateRevocationListDer, PrivateKeyDer},
    version::{TLS12, TLS13},
};
use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, Face, Header, Object, Throw, Value,
};

use super::{certificates, check_revoked, no_pem, private_key, revoked, server, thrown};
use crate::{
    access::get,
    errors::{check_integer, check_string, invalid_type, invalid_value},
    hidden::state,
    streams::{Class, constructed_by},
};

pub(super) fn unsupported(what: &str) -> Throw {
    js::coded_error(
        ErrorKind::Error,
        "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM",
        &format!("{what} isn't supported by trioxide yet"),
    )
}

/// The cipher suites in the order that Node prefers: their names in OpenSSL and in the standard.
pub(super) const SUITES: [(&str, &str); 9] = [
    ("TLS_AES_256_GCM_SHA384", "TLS_AES_256_GCM_SHA384"),
    (
        "TLS_CHACHA20_POLY1305_SHA256",
        "TLS_CHACHA20_POLY1305_SHA256",
    ),
    ("TLS_AES_128_GCM_SHA256", "TLS_AES_128_GCM_SHA256"),
    (
        "ECDHE-RSA-AES128-GCM-SHA256",
        "TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256",
    ),
    (
        "ECDHE-ECDSA-AES128-GCM-SHA256",
        "TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256",
    ),
    (
        "ECDHE-RSA-AES256-GCM-SHA384",
        "TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384",
    ),
    (
        "ECDHE-ECDSA-AES256-GCM-SHA384",
        "TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384",
    ),
    (
        "ECDHE-ECDSA-CHACHA20-POLY1305",
        "TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256",
    ),
    (
        "ECDHE-RSA-CHACHA20-POLY1305",
        "TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256",
    ),
];

pub(super) const DEFAULT_CIPHERS: &str = "TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:\
    TLS_AES_128_GCM_SHA256:ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES128-GCM-SHA256:\
    ECDHE-RSA-AES256-GCM-SHA384:ECDHE-ECDSA-AES256-GCM-SHA384:DHE-RSA-AES128-GCM-SHA256:\
    ECDHE-RSA-AES128-SHA256:DHE-RSA-AES128-SHA256:ECDHE-RSA-AES256-SHA384:DHE-RSA-AES256-SHA384:\
    ECDHE-RSA-AES256-SHA256:DHE-RSA-AES256-SHA256:\
    HIGH:!aNULL:!eNULL:!EXPORT:!DES:!RC4:!MD5:!PSK:!SRP:!CAMELLIA";

fn is_tls13(name: &str) -> bool {
    name.starts_with("TLS_")
}

/// Whether a word of OpenSSL's cipher lists means a suite.
fn means(word: &str, name: &str) -> bool {
    match word {
        "ALL" | "DEFAULT" | "HIGH" | "TLSv1.2" | "ECDHE" | "kECDHE" | "EECDH" | "kEECDH" => true,
        "COMPLEMENTOFALL" | "RSA" | "SHA256" | "SHA384" => false,
        "FIPS" => !name.contains("CHACHA20"),
        "aRSA" => name.contains("RSA"),
        "aECDSA" | "ECDSA" => name.contains("ECDSA"),
        "AES" | "AES128" | "AES256" | "CHACHA20" => name.contains(word),
        "AESGCM" => name.contains("GCM"),
        word => word == name,
    }
}

/// The suites for TLS 1.2 that a list of OpenSSL's means, in its order.
fn choose(words: &[&str]) -> Vec<&'static str> {
    let mut chosen = Vec::new();
    let mut removed = Vec::new();
    let all = SUITES.iter().map(|(name, _)| *name);
    let all: Vec<_> = all.filter(|name| !is_tls13(name)).collect();
    for word in words {
        let sign = word.chars().next().filter(|it| "!+-".contains(*it));
        let parts = word.trim_start_matches(|it| sign == Some(it));
        let is_meant = |name: &&&str| parts.split('+').all(|part| means(part, name));
        let meant: Vec<_> = all.iter().filter(is_meant).copied().collect();
        if sign.is_none() {
            for name in meant {
                if !chosen.contains(&name) && !removed.contains(&name) {
                    chosen.push(name);
                }
            }
            continue;
        }
        let (moved, kept): (Vec<_>, Vec<_>) =
            chosen.into_iter().partition(|name| meant.contains(name));
        chosen = kept;
        match sign {
            Some('+') => chosen.extend(moved),
            Some('!') => removed.extend(meant),
            _ => {}
        }
    }
    chosen
}

/// The standard names of the suites that `options.ciphers` allows, and whether it says something
/// of those for TLS 1.2.
fn suites(ciphers: &Value) -> Completion<(Vec<&'static str>, bool)> {
    let given = if ciphers.is_nullish() {
        String::new()
    } else {
        check_string(ciphers, "options.ciphers")?.to_string()
    };
    let list = if given.is_empty() {
        DEFAULT_CIPHERS
    } else {
        &given
    };
    let words: Vec<_> = list
        .split([':', ',', ' '])
        .filter(|word| !word.is_empty())
        .collect();
    let is_new = |word: &str| is_tls13(word.strip_prefix('!').unwrap_or(word));
    let (new, others): (Vec<&str>, Vec<_>) = words.iter().partition(|word| is_new(word));
    let others: Vec<_> = others
        .into_iter()
        .filter(|word| !word.starts_with('@'))
        .collect();
    if new.is_empty() && others.is_empty() {
        let shown = if words.is_empty() {
            given.split(':').collect()
        } else {
            words
        };
        let shown = js::create_array_from_list(shown.into_iter().map(Value::from)).into();
        return Err(invalid_value("options.ciphers", &shown, "is invalid"));
    }
    let names = || {
        SUITES
            .iter()
            .map(|(name, _)| *name)
            .filter(|it| is_tls13(it))
    };
    let mut chosen: Vec<_> = if new.is_empty() {
        names().collect()
    } else {
        let find = |word: &&str| names().find(|name| name == word);
        new.iter().filter_map(find).collect()
    };
    let own = choose(&others);
    if chosen.is_empty() || (!others.is_empty() && own.is_empty()) {
        let (library, reason) = ("SSL routines", "no cipher match");
        let message = format!("error:0A0000B9:{library}::{reason}");
        let error = js::error_object(ErrorKind::Error, &message);
        error.define_value("library", library, Attributes::ALL);
        error.define_value("reason", reason, Attributes::ALL);
        error.define_value("code", "ERR_SSL_NO_CIPHER_MATCH", Attributes::ALL);
        return Err(Throw::new(error.into()));
    }
    chosen.extend(own);
    let standard = |name: &str| SUITES.iter().find(|(own, _)| *own == name);
    let chosen = chosen.into_iter().filter_map(standard);
    Ok((chosen.map(|(_, name)| *name).collect(), !others.is_empty()))
}

/// The number of an algorithm for signatures by its name in the standard or in OpenSSL.
fn scheme_of(name: &str) -> Option<u16> {
    let own = match name {
        "ecdsa_secp256r1_sha256" => 0x0403,
        "ecdsa_secp384r1_sha384" => 0x0503,
        "ecdsa_secp521r1_sha512" => 0x0603,
        "ed25519" => 0x0807,
        "ed448" => 0x0808,
        _ => {
            let (kind, hash) = name.rsplit_once(['+', '_'])?;
            let is_short = name.contains('+');
            let hash = if is_short && hash.starts_with("SHA") {
                hash.to_ascii_lowercase()
            } else if is_short {
                return None;
            } else {
                hash.to_owned()
            };
            let (ecdsa, pss, pkcs1) = match &*hash {
                "sha1" => (0x0203, None, 0x0201),
                "sha224" => (0x0303, None, 0x0301),
                "sha256" => (0x0403, Some(0x0804), 0x0401),
                "sha384" => (0x0503, Some(0x0805), 0x0501),
                "sha512" => (0x0603, Some(0x0806), 0x0601),
                _ => return None,
            };
            match (is_short, kind) {
                (true, "ECDSA") => ecdsa,
                (true, "RSA") | (false, "rsa_pkcs1") => pkcs1,
                (true, "RSA-PSS" | "PSS") | (false, "rsa_pss_rsae") => pss?,
                (false, "rsa_pss_pss") => pss? + 5,
                _ => return None,
            }
        }
    };
    Some(own)
}

/// The algorithms for signatures that `options.sigalgs` allows.
fn schemes(list: &Value) -> Completion<Option<Vec<SignatureScheme>>> {
    if list.is_nullish() {
        return Ok(None);
    }
    let text = check_string(list, "options.sigalgs")?;
    if text.is_empty() {
        return Err(invalid_value("options.sigalgs", list, "is invalid"));
    }
    let schemes = text
        .to_string()
        .split(':')
        .map(|name| scheme_of(name).map(SignatureScheme::from))
        .collect::<Option<_>>();
    schemes.map(Some).ok_or_else(|| {
        let message = "error:00000000:lib(0)::reason(0)";
        Throw::new(js::error_object(ErrorKind::Error, message).into())
    })
}

/// The groups for exchanging keys that `options.ecdhCurve` allows.
fn groups(curves: &Value) -> Completion<Option<Vec<NamedGroup>>> {
    if curves.is_nullish() {
        return Ok(None);
    }
    let curves = check_string(curves, "options.ecdhCurve")?.to_string();
    if curves.is_empty() || curves == "auto" {
        return Ok(None);
    }
    let mut known = Vec::new();
    for name in curves.split(':') {
        match &*name.to_ascii_lowercase() {
            "p-256" | "prime256v1" | "secp256r1" => known.push(NamedGroup::secp256r1),
            "p-384" | "secp384r1" => known.push(NamedGroup::secp384r1),
            "x25519" => known.push(NamedGroup::X25519),
            // OpenSSL has these besides.
            "p-521" | "secp521r1" | "x448" | "ffdhe2048" | "ffdhe3072" | "ffdhe4096"
            | "ffdhe6144" | "ffdhe8192" | "x25519mlkem768" | "secp256r1mlkem768"
            | "secp384r1mlkem1024" => {}
            _ => {
                return Err(js::coded_error(
                    ErrorKind::Error,
                    "ERR_CRYPTO_OPERATION_FAILED",
                    "Failed to set ECDH curve",
                ));
            }
        }
    }
    if known.is_empty() {
        return Err(unsupported(&format!("The curve \"{curves}\"")));
    }
    Ok(Some(known))
}

/// Refuses what changes whom a connection trusts, as ignoring it would be worse than an error.
fn check_supported(options: &Value) -> Completion<()> {
    macro_rules! check {
        ($($name:literal),*) => {$(
            if !get!(options, $name).is_nullish() {
                return Err(unsupported(concat!("The TLS option \"", $name, "\"")));
            }
        )*};
    }
    check!(
        "clientCertEngine",
        "privateKeyEngine",
        "pskCallback",
        "secureProtocol"
    );
    Ok(())
}

/// Checks what makes no difference here.
fn check_ignored(options: &Value) -> Completion<()> {
    let own = get!(options, "sessionIdContext");
    if !own.is_nullish() {
        check_string(&own, "options.sessionIdContext")?;
    }
    let keys = get!(options, "ticketKeys");
    if !keys.is_nullish() {
        if !is_view(&keys) {
            let expected = "an instance of Buffer, TypedArray, or DataView";
            return Err(invalid_type("options.ticketKeys", expected, &keys));
        }
        let length = js::with_bytes(&keys, <[u8]>::len).unwrap_or_default();
        if length != 48 {
            let message = format!(
                "The property 'options.ticketKeys' must be exactly 48 bytes. Received {length}"
            );
            let code = "ERR_INVALID_ARG_VALUE";
            return Err(js::coded_error(ErrorKind::Type, code, &message));
        }
    }
    let timeout = get!(options, "sessionTimeout");
    if !timeout.is_nullish() {
        check_integer(&timeout, "options.sessionTimeout", 0.0, f64::from(i32::MAX))?;
    }
    Ok(())
}

/// Whether a value is a view of bytes.
pub(crate) fn is_view(value: &Value) -> bool {
    let is_buffer = matches!(
        js::object_kind(value),
        Some("ArrayBuffer" | "SharedArrayBuffer")
    );
    !is_buffer && js::with_bytes(value, |_| ()).is_some()
}

pub(super) fn text_of(value: &Value, name: &str) -> Completion<String> {
    if let Value::String(text) = value {
        return Ok(text.to_string());
    }
    let text = js::with_bytes(value, |bytes| String::from_utf8_lossy(bytes).into_owned());
    text.filter(|_| is_view(value)).ok_or_else(|| {
        let expected = "of type string or an instance of Buffer, TypedArray, or DataView";
        invalid_type(name, expected, value)
    })
}

/// A list, or one value as one.
pub(super) fn listed(value: &Value) -> Completion<Vec<Value>> {
    if js::is_array(value)? {
        js::create_list_from_array_like(value)
    } else {
        Ok(vec![value.clone()])
    }
}

/// Certificates, which can be a list, as one text.
fn pem(value: &Value, name: &str) -> Completion<Option<String>> {
    if !js::to_boolean(value) {
        return Ok(None);
    }
    let mut texts = Vec::new();
    for value in listed(value)? {
        texts.push(text_of(&value, name)?);
    }
    Ok(Some(texts.join("\n")))
}

/// Certificates and their key, both as PEM.
type Pair = (String, String);

/// The certificate and key in a file, and the other certificates.
#[cfg(feature = "tls_pfx")]
fn opened(file: &[u8], passphrase: &str) -> Completion<(Pair, Vec<String>)> {
    use crate::asymmetric::site::encodings::to_pem;

    let found = super::pfx::open(file, passphrase)?;
    let certificate = |der: &[u8]| to_pem("CERTIFICATE", der, "");
    let key = to_pem("PRIVATE KEY", &found.key, "");
    let others = found.others.iter().map(|it| certificate(it)).collect();
    Ok(((certificate(&found.certificate), key), others))
}

#[cfg(not(feature = "tls_pfx"))]
fn opened(_file: &[u8], _passphrase: &str) -> Completion<(Pair, Vec<String>)> {
    Err(crate::optional::missing("The TLS option \"pfx\""))
}

/// What the files of `options.pfx` have, each a certificate with its key, and the other
/// certificates.
fn files(options: &Value) -> Completion<(Vec<Pair>, Vec<String>)> {
    let (mut pairs, mut others) = (Vec::new(), Vec::new());
    let pfx = get!(options, "pfx");
    if !js::to_boolean(&pfx) {
        return Ok((pairs, others));
    }
    let shared = get!(options, "passphrase");
    for file in listed(&pfx)? {
        let part = |site| {
            if file.is_nullish() {
                return Ok(Value::Undefined);
            }
            js::get_v_at(&file, site)
        };
        let inner = part(js::site!("buf"))?;
        let own = if js::to_boolean(&inner) {
            inner
        } else {
            file.clone()
        };
        let secret = part(js::site!("passphrase"))?;
        let secret = if js::to_boolean(&secret) {
            secret
        } else {
            shared.clone()
        };
        if !secret.is_nullish() && !matches!(secret, Value::String(_)) && !is_view(&secret) {
            return Err(js::coded_error(
                ErrorKind::Type,
                "ERR_INVALID_ARG_TYPE",
                "Pass phrase must be a buffer",
            ));
        }
        let bytes = match &own {
            Value::String(text) => Some(text.to_string().into_bytes()),
            own => js::with_bytes(own, <[u8]>::to_vec).filter(|_| is_view(own)),
        };
        let Some(bytes) = bytes else {
            return Err(js::coded_error(
                ErrorKind::Error,
                "ERR_CRYPTO_OPERATION_FAILED",
                "Unable to load PFX certificate",
            ));
        };
        let secret = if secret.is_nullish() {
            String::new()
        } else {
            text_of(&secret, "options.passphrase")?
        };
        let (pair, more) = opened(&bytes, &secret)?;
        pairs.push(pair);
        others.extend(more);
    }
    Ok((pairs, others))
}

/// A key without its encryption.
fn decrypted(key: String, passphrase: &Value) -> Completion<String> {
    if passphrase.is_nullish() || !key.contains("ENCRYPTED") {
        return Ok(key);
    }
    check_string(passphrase, "options.passphrase")?;
    #[cfg(feature = "tls_passphrase")]
    return super::passphrase::decrypt(&key, passphrase);
    // Whoever gives a passphrase names it, so this isn't reached.
    #[cfg(not(feature = "tls_passphrase"))]
    Err(crate::optional::missing("The TLS option \"passphrase\""))
}

/// Certificates with their keys. There can be several, of different algorithms.
fn identities(options: &Value) -> Completion<Vec<Pair>> {
    let (cert, key) = (get!(options, "cert"), get!(options, "key"));
    let certificates = if js::to_boolean(&cert) {
        listed(&cert)?
    } else {
        Vec::new()
    };
    let text = |value: &Value| Ok(pem(value, "options.cert")?.unwrap_or_default());
    for certificate in &certificates {
        if super::certificates(&text(certificate)?).is_empty() {
            return Err(thrown(&no_pem()));
        }
    }
    if !js::to_boolean(&key) {
        return Ok(Vec::new());
    }
    let shared = get!(options, "passphrase");
    let mut keys = Vec::new();
    for own in listed(&key)? {
        let (mut text, mut passphrase) = (Value::Undefined, Value::Undefined);
        if !own.is_nullish() {
            text = get!(&own, "pem");
            passphrase = get!(&own, "passphrase");
        }
        let text = text_of(if text.is_nullish() { &own } else { &text }, "options.key")?;
        let passphrase = if passphrase.is_nullish() {
            &shared
        } else {
            &passphrase
        };
        let key = decrypted(text, passphrase)?;
        if private_key(&key).is_none() {
            let message = "error:1E08010C:DECODER routines::unsupported";
            return Err(thrown(&("ERR_OSSL_UNSUPPORTED", message.to_owned())));
        }
        keys.push(key);
    }
    if certificates.is_empty() {
        return Ok(Vec::new());
    }
    // Several certificates with one key are a chain.
    if keys.len() != certificates.len() {
        return Ok(vec![(text(&cert)?, keys.join("\n"))]);
    }
    let mut pairs = Vec::new();
    for (certificate, key) in certificates.iter().zip(keys) {
        pairs.push((text(certificate)?, key));
    }
    Ok(pairs)
}

const VERSIONS: [&str; 4] = ["TLSv1", "TLSv1.1", "TLSv1.2", "TLSv1.3"];

fn version(own: &Value, kind: &str, otherwise: usize) -> Completion<usize> {
    if !js::to_boolean(own) {
        return Ok(otherwise);
    }
    let found = VERSIONS.iter().position(|name| js::is_text(own, name));
    found.ok_or_else(|| {
        let shown = match own {
            Value::String(text) => format!("{:?}", text.to_string()),
            own => js::inspect(own),
        };
        js::coded_error(
            ErrorKind::Type,
            "ERR_TLS_INVALID_PROTOCOL_VERSION",
            &format!("{shown} is not a valid {kind} TLS protocol version"),
        )
    })
}

/// Those of TLS 1.3 and 1.2 that can be used.
fn versions(
    options: &Value,
    has_old_suites: bool,
) -> Completion<Vec<&'static SupportedProtocolVersion>> {
    let least = version(&get!(options, "minVersion"), "minimum", 2)?;
    let most = version(&get!(options, "maxVersion"), "maximum", 3)?;
    let allows = |index| least <= index && index <= most;
    let mut own: Vec<&'static SupportedProtocolVersion> = Vec::new();
    if allows(3) {
        own.push(&TLS13);
    }
    if allows(2) && (has_old_suites || own.is_empty()) {
        own.push(&TLS12);
    }
    if own.is_empty() {
        return Err(js::coded_error(
            ErrorKind::Error,
            "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM",
            "TLS below 1.2 isn't supported by trioxide",
        ));
    }
    Ok(own)
}

/// The certificates and the settings of several connections, checked.
pub(super) struct Context {
    pub(super) versions: Vec<&'static SupportedProtocolVersion>,
    /// The standard names of its cipher suites.
    pub(super) suites: Vec<&'static str>,
    /// The authorities to trust instead of the usual ones, as the program gave them.
    pub(super) ca: Option<String>,
    pub(super) authorities: Option<Vec<CertificateDer<'static>>>,
    /// Authorities besides those.
    pub(super) more: Vec<CertificateDer<'static>>,
    pub(super) revoked: Vec<CertificateRevocationListDer<'static>>,
    pub(super) schemes: Option<Vec<SignatureScheme>>,
    pub(super) groups: Option<Vec<NamedGroup>>,
    pub(super) identities: Vec<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)>,
    /// Whether the order of its cipher suites counts rather than the client's.
    pub(super) prefers_own: bool,
}

impl Context {
    pub(super) fn new(options: &Value, prefers_own: bool) -> Completion<Rc<Self>> {
        if options.as_object().is_none() {
            return Err(invalid_type("options", "of type object", options));
        }
        check_supported(options)?;
        check_ignored(options)?;
        let (opened, others) = files(options)?;
        let (suites, has_old_suites) = suites(&get!(options, "ciphers"))?;
        let versions = versions(options, has_old_suites)?;
        let ca = pem(&get!(options, "ca"), "options.ca")?;
        let crl = pem(&get!(options, "crl"), "options.crl")?;
        let schemes = schemes(&get!(options, "sigalgs"))?;
        let groups = groups(&get!(options, "ecdhCurve"))?;
        let mut pairs = Vec::new();
        for (chain, key) in identities(options)?.into_iter().chain(opened) {
            let chain = certificates(&chain);
            let key = private_key(&key).filter(|_| !chain.is_empty());
            pairs.push((chain, key.ok_or_else(|| thrown(&no_pem()))?));
        }
        let own = Self {
            versions,
            suites,
            authorities: ca.as_deref().map(certificates),
            ca,
            more: certificates(&others.join("\n")),
            revoked: crl.as_deref().map(revoked).unwrap_or_default(),
            schemes,
            groups,
            identities: pairs,
            prefers_own,
        };
        server::identities(&own, None).map_err(|failure| thrown(&failure))?;
        if own.authorities.as_ref().is_some_and(Vec::is_empty) {
            return Err(thrown(&no_pem()));
        }
        if crl.is_some() {
            check_revoked(&own.revoked).map_err(|failure| thrown(&failure))?;
        }
        Ok(Rc::new(own))
    }
}

/// How a `SecureContext`, or its `context`, keeps its settings.
#[derive(Default)]
pub(super) struct ContextState {
    header: Header,
    face: Face,
    own: OnceCell<Rc<Context>>,
}

state!(ContextState, CONTEXT, CONTEXTS, [], |_this, links| {});

/// `new SecureContext(options)`.
fn construct(call: &Call<'_>) -> Completion {
    constructed_by(call, &super::socket::classes()?.context, |made, options| {
        let prefers_own = options.as_object().is_some() && prefers_own(options)?;
        let own = Context::new(options, prefers_own)?;
        let context = Value::from(Object::new());
        for owner in [made, &context] {
            let state = ContextState::default();
            let _ = state.own.set(own.clone());
            state.put_into(owner);
        }
        js::put_value_at(made, js::site!("context"), context)
    })
}

pub(super) fn make_class() -> Completion<Class> {
    let (constructor, prototype) = js::native_class("SecureContext", 1, None, construct)?;
    Ok(Class {
        constructor,
        prototype,
    })
}

/// What a `SecureContext`, or its `context`, keeps.
pub(super) fn held(context: &Value) -> Completion<Rc<Context>> {
    let state = if context.is_nullish() {
        None
    } else {
        let site = js::site!(symbol CONTEXT.with(Clone::clone));
        js::instance_behind::<ContextState>(&js::get_v_at(context, site)?)
    };
    let own = state.and_then(|state| state.own.get().cloned());
    own.ok_or_else(|| {
        js::coded_error(
            ErrorKind::Type,
            "ERR_TLS_INVALID_CONTEXT",
            "context must be a SecureContext",
        )
    })
}

/// The settings that some options have, which can be in a context already.
pub(super) fn context_of(options: &Value) -> Completion<Rc<Context>> {
    let given = get!(options, "secureContext");
    if js::to_boolean(&given) {
        return held(&given);
    }
    Context::new(options, prefers_own(options)?)
}

fn prefers_own(options: &Value) -> Completion<bool> {
    Ok(js::to_boolean(&get!(options, "honorCipherOrder")))
}

/// `createSecureContext(options)`.
pub(super) fn create(call: &Call<'_>) -> Completion {
    let class = (&super::socket::classes()?.context.constructor).into();
    let options = if js::to_boolean(call.borrowed(0)) {
        call.argument(0)
    } else {
        Object::new().into()
    };
    js::evaluate_new(&class, &[options], "SecureContext")
}

/// `ALPNProtocols` as a list, whatever it is given as.
pub(super) fn protocols_of(protocols: &Value) -> Completion<Vec<Vec<u8>>> {
    if js::is_array(protocols)? {
        let mut list = Vec::new();
        for protocol in js::create_list_from_array_like(protocols)? {
            list.push(js::to_string(&protocol)?.to_string().into_bytes());
        }
        return Ok(list);
    }
    let list = js::with_bytes(protocols, |mut bytes| {
        let mut list = Vec::new();
        while let Some((&length, rest)) = bytes.split_first() {
            let (name, others) = rest.split_at(rest.len().min(length.into()));
            list.push(name.to_vec());
            bytes = others;
        }
        list
    });
    Ok(list.filter(|_| is_view(protocols)).unwrap_or_default())
}
