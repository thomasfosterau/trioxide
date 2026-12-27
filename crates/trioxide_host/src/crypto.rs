//! `node:crypto` and the global `crypto`: random bytes, hash functions, ciphers and secret keys.
//!
//! What has to do with asymmetric keys, primes and certificates is in other modules, for the
//! programs that name something of them.

pub(crate) mod cipher;
pub(crate) mod ciphers;
pub(crate) mod common;
pub(crate) mod derive;
pub(crate) mod digests;
pub(crate) mod hash;
pub(crate) mod keys;
pub(crate) mod random;
#[cfg(feature = "crypto_streams")]
pub mod streams;
mod web;
pub(crate) mod web_key;

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Value};

use self::common::{crypto_error, names};
use crate::{
    common::{get, object},
    errors::check_string,
    optional::{part, required_part},
};

/// The functions and classes of `node:crypto` that only some programs have, by their parts. The
/// classes are those whose names start with a large letter.
const PARTS: [(&str, &[&str]); 4] = [
    (
        "asymmetric",
        &[
            "ECDH",
            "Sign",
            "Verify",
            "createECDH",
            "createPrivateKey",
            "createPublicKey",
            "createSign",
            "createVerify",
            "diffieHellman",
            "generateKeyPair",
            "generateKeyPairSync",
            "privateDecrypt",
            "privateEncrypt",
            "publicDecrypt",
            "publicEncrypt",
            "sign",
            "verify",
        ],
    ),
    (
        "primes",
        &[
            "checkPrime",
            "checkPrimeSync",
            "generatePrime",
            "generatePrimeSync",
        ],
    ),
    (
        "diffieHellman",
        &[
            "DiffieHellman",
            "DiffieHellmanGroup",
            "createDiffieHellman",
            "createDiffieHellmanGroup",
        ],
    ),
    ("x509", &["X509Certificate"]),
];

/// `globals()`: the module that defines the globals.
pub fn globals(_: &Call<'_>) -> Completion {
    Ok(web::exports_object()?.into())
}

/// The exports of `node:crypto`.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(crate::exports!(make_exports()?).into())
}

fn define_common(exports: &Object) -> Completion<()> {
    cipher::define(exports)?;
    hash::define(exports)?;
    keys::define(exports)?;
    derive::define(exports);
    random::define(exports);
    Ok(())
}

/// What other modules use, without what only some programs have.
pub fn common_exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        define_common(&exports)?;
        exports
    });
    Ok(exports.into())
}

/// The class of the keys of Web Crypto, for threads that may be sent one.
pub fn key_exports(_: &Call<'_>) -> Completion {
    Ok(crate::exports!(object([("CryptoKey", web_key::class()?.0.into())])).into())
}

/// What a part that the program doesn't have throws.
fn missing(call: &Call<'_>) -> Completion {
    let name = js::to_string(&get(&call.function.into(), "name")?)?;
    required_part(&"".into(), &format!("{name} of node:crypto"))
}

fn make_exports() -> Completion<Object> {
    let exports = Object::new();
    define_common(&exports)?;
    for (name, members) in PARTS {
        let own = part(&name.into());
        for &name in members {
            let member = if !own.is_undefined() {
                get(&own, name)?
            } else if name.starts_with(|first: char| first.is_ascii_uppercase()) {
                js::native_class(name, 0, None, missing)?.0.into()
            } else {
                js::native_method(name, 0, missing)
            };
            exports.define_value(name, member, Attributes::ALL);
        }
    }
    let group = get(&(&exports).into(), "createDiffieHellmanGroup")?;
    exports.define_value("getDiffieHellman", group, Attributes::ALL);
    exports.define_value("constants", constants(), Attributes::ALL);
    let web = get(&web::exports_object()?.into(), "crypto")?;
    exports.define_value("subtle", get(&web, "subtle")?, Attributes::ALL);
    exports.define_value("webcrypto", web, Attributes::ALL);
    exports.define_functions(&[
        ("getCurves", 0, |_| {
            let curves = ["prime256v1", "secp256k1", "secp384r1", "secp521r1"];
            Ok(names(curves))
        }),
        ("getFips", 0, |_| Ok(0.into())),
        ("setFips", 1, |call| {
            // The algorithms aren't a validated module.
            if js::to_boolean(call.borrowed(0)) {
                let message = "Cannot set FIPS mode in a non-FIPS build.";
                return Err(crypto_error("FIPS_UNAVAILABLE", message));
            }
            Ok(Value::Undefined)
        }),
        ("setEngine", 2, |call| {
            // Engines are libraries for OpenSSL.
            let id = check_string(call.borrowed(0), "id")?;
            let message = format!("Engine \"{id}\" was not found");
            Err(crypto_error("ENGINE_UNKNOWN", &message))
        }),
        ("secureHeapUsed", 0, |_| {
            let names = ["total", "used", "utilization", "min"];
            Ok(object(names.map(|name| (name, 0.into()))).into())
        }),
    ]);
    Ok(exports)
}

fn constants() -> Object {
    let constants = Object::create(None);
    for (name, value) in CONSTANTS {
        if *name == "TLS1_VERSION" {
            constants.define_value("defaultCoreCipherList", CIPHERS, Attributes::ALL);
        }
        constants.define_value(*name, *value, Attributes::ALL);
    }
    constants.define_value("defaultCipherList", CIPHERS, Attributes::ALL);
    constants
}

/// The ciphers for TLS that Node starts with.
const CIPHERS: &str = "TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES128-GCM-SHA256:ECDHE-RSA-AES256-GCM-SHA384:ECDHE-ECDSA-AES256-GCM-SHA384:DHE-RSA-AES128-GCM-SHA256\
    :ECDHE-RSA-AES128-SHA256:DHE-RSA-AES128-SHA256:ECDHE-RSA-AES256-SHA384\
    :DHE-RSA-AES256-SHA384:ECDHE-RSA-AES256-SHA256:DHE-RSA-AES256-SHA256:HIGH:!aNULL:!eNULL:!EXPORT:!DES:!RC4:!MD5:!PSK:!SRP:!CAMELLIA";

/// The numbers in `constants`, which are OpenSSL's.
const CONSTANTS: &[(&str, f64)] = &[
    ("OPENSSL_VERSION_NUMBER", 810_549_408.0),
    ("SSL_OP_ALL", 2_147_485_776.0),
    ("SSL_OP_ALLOW_NO_DHE_KEX", 1_024.0),
    ("SSL_OP_ALLOW_UNSAFE_LEGACY_RENEGOTIATION", 262_144.0),
    ("SSL_OP_CIPHER_SERVER_PREFERENCE", 4_194_304.0),
    ("SSL_OP_CISCO_ANYCONNECT", 32_768.0),
    ("SSL_OP_COOKIE_EXCHANGE", 8_192.0),
    ("SSL_OP_CRYPTOPRO_TLSEXT_BUG", 2_147_483_648.0),
    ("SSL_OP_DONT_INSERT_EMPTY_FRAGMENTS", 2_048.0),
    ("SSL_OP_LEGACY_SERVER_CONNECT", 4.0),
    ("SSL_OP_NO_COMPRESSION", 131_072.0),
    ("SSL_OP_NO_ENCRYPT_THEN_MAC", 524_288.0),
    ("SSL_OP_NO_QUERY_MTU", 4_096.0),
    ("SSL_OP_NO_RENEGOTIATION", 1_073_741_824.0),
    ("SSL_OP_NO_SESSION_RESUMPTION_ON_RENEGOTIATION", 65_536.0),
    ("SSL_OP_NO_SSLv2", 0.0),
    ("SSL_OP_NO_SSLv3", 33_554_432.0),
    ("SSL_OP_NO_TICKET", 16_384.0),
    ("SSL_OP_NO_TLSv1", 67_108_864.0),
    ("SSL_OP_NO_TLSv1_1", 268_435_456.0),
    ("SSL_OP_NO_TLSv1_2", 134_217_728.0),
    ("SSL_OP_NO_TLSv1_3", 536_870_912.0),
    ("SSL_OP_PRIORITIZE_CHACHA", 2_097_152.0),
    ("SSL_OP_TLS_ROLLBACK_BUG", 8_388_608.0),
    ("ENGINE_METHOD_RSA", 1.0),
    ("ENGINE_METHOD_DSA", 2.0),
    ("ENGINE_METHOD_DH", 4.0),
    ("ENGINE_METHOD_RAND", 8.0),
    ("ENGINE_METHOD_EC", 2_048.0),
    ("ENGINE_METHOD_CIPHERS", 64.0),
    ("ENGINE_METHOD_DIGESTS", 128.0),
    ("ENGINE_METHOD_PKEY_METHS", 512.0),
    ("ENGINE_METHOD_PKEY_ASN1_METHS", 1_024.0),
    ("ENGINE_METHOD_ALL", 65_535.0),
    ("ENGINE_METHOD_NONE", 0.0),
    ("DH_CHECK_P_NOT_SAFE_PRIME", 2.0),
    ("DH_CHECK_P_NOT_PRIME", 1.0),
    ("DH_UNABLE_TO_CHECK_GENERATOR", 4.0),
    ("DH_NOT_SUITABLE_GENERATOR", 8.0),
    ("RSA_PKCS1_PADDING", 1.0),
    ("RSA_NO_PADDING", 3.0),
    ("RSA_PKCS1_OAEP_PADDING", 4.0),
    ("RSA_X931_PADDING", 5.0),
    ("RSA_PKCS1_PSS_PADDING", 6.0),
    ("RSA_PSS_SALTLEN_DIGEST", -1.0),
    ("RSA_PSS_SALTLEN_MAX_SIGN", -2.0),
    ("RSA_PSS_SALTLEN_AUTO", -2.0),
    ("TLS1_VERSION", 769.0),
    ("TLS1_1_VERSION", 770.0),
    ("TLS1_2_VERSION", 771.0),
    ("TLS1_3_VERSION", 772.0),
    ("POINT_CONVERSION_COMPRESSED", 2.0),
    ("POINT_CONVERSION_UNCOMPRESSED", 4.0),
    ("POINT_CONVERSION_HYBRID", 6.0),
];
