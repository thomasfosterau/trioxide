//! JSON Web Keys.

use trioxide_ecma::{self as js, Completion, ErrorKind, JsString, Throw, Value};

use crate::{
    asymmetric::{Public, curves::Curve, from_parts, parts},
    buffer::{Encoding, encode},
    common::get,
    crypto::{
        common::crypto_error,
        keys::{Key, KeyKind, to_url},
    },
    errors::{check_object, check_string, invalid_value},
};

const RSA_PARTS: [&str; 8] = ["n", "e", "d", "p", "q", "dp", "dq", "qi"];

/// The members of a key.
pub(crate) fn members(key: &Key) -> Completion<Vec<(&'static str, Value)>> {
    let public = key.public();
    let parts = parts(key).unwrap_or_default();
    let part = |index: usize| parts.get(index).map(|part| to_url(part));
    let only_coordinate = |curve: &str| {
        let mut members = vec![("crv", curve.into())];
        members.extend(part(1).map(|own| ("d", own)));
        members.extend(part(0).map(|own| ("x", own)));
        members.push(("kty", "OKP".into()));
        members
    };
    Ok(match public.as_deref() {
        Some(Public::Rsa(_)) => {
            let mut members = vec![("kty", "RSA".into())];
            let numbers = parts.iter().map(|part| to_url(part));
            members.extend(RSA_PARTS.into_iter().zip(numbers));
            members
        }
        Some(Public::Ec(curve, point)) => {
            let (x, y) = point[1..].split_at(point.len() / 2);
            let curve = match curve {
                Curve::P256 => "P-256",
                Curve::P384 => "P-384",
                Curve::P521 => "P-521",
                Curve::K256 => "secp256k1",
            };
            let mut members = vec![
                ("kty", "EC".into()),
                ("x", to_url(x)),
                ("y", to_url(y)),
                ("crv", curve.into()),
            ];
            members.extend(part(1).map(|own| ("d", own)));
            members
        }
        Some(Public::Ed25519(_)) => only_coordinate("Ed25519"),
        Some(Public::X25519(_)) => only_coordinate("X25519"),
        Some(Public::Ed448(_)) => only_coordinate("Ed448"),
        Some(Public::X448(_)) => only_coordinate("X448"),
        _ => {
            let code = "JWK_UNSUPPORTED_KEY_TYPE";
            return Err(crypto_error(code, "Unsupported JWK Key Type."));
        }
    })
}

/// The key whose members `member` returns the text of, or nothing.
pub(crate) fn key_of(member: impl Fn(&str) -> Option<JsString>, is_private: bool) -> Option<Key> {
    let bytes = |name: &str| Some(encode(&member(name)?, Encoding::Base64));
    let kind = if is_private {
        KeyKind::Private
    } else {
        KeyKind::Public
    };
    let r#type = member("kty")?;
    if r#type == *"RSA" {
        let names = &RSA_PARTS[..if is_private { 5 } else { 2 }];
        let parts: Option<Vec<_>> = names.iter().map(|name| bytes(name)).collect();
        return from_parts("rsa", kind, &parts?);
    }
    let curve = member("crv")?.to_string();
    if r#type == *"EC" {
        let mut point = vec![4];
        point.extend(bytes("x")?);
        point.extend(bytes("y")?);
        let public = from_parts(&curve, KeyKind::Public, &[point])?;
        if !is_private {
            return Some(public);
        }
        let key = from_parts(&curve, kind, &[bytes("d")?])?;
        return (key.to_public()?.bytes == public.bytes).then_some(key);
    }
    let own = bytes(if is_private { "d" } else { "x" })?;
    from_parts(&curve.to_lowercase(), kind, &[own])
}

fn check_one_of(value: &Value, name: &str, allowed: &[&str]) -> Completion<JsString> {
    if let Value::String(own) = value
        && allowed.iter().any(|allowed| *own == **allowed)
    {
        return Ok(own.clone());
    }
    let allowed: Vec<String> = allowed.iter().map(|one| format!("'{one}'")).collect();
    let reason = format!("must be one of: {}", allowed.join(", "));
    Err(invalid_value(name, value, &reason))
}

fn invalid(message: &str) -> Throw {
    js::coded_error(ErrorKind::Type, "ERR_CRYPTO_INVALID_JWK", message)
}

/// The key that an argument of `node:crypto` has.
pub(super) fn read(jwk: &Value, is_private: bool) -> Completion<Key> {
    check_object(jwk, "key")?;
    let mut members: Vec<(&str, JsString)> = Vec::new();
    let kind = check_one_of(&get(jwk, "kty")?, "key.kty", &["RSA", "EC", "OKP"])?;
    let mut check = |names: &[&'static str]| {
        for name in names {
            let value = get(jwk, name)?;
            let text = check_string(&value, &format!("key.{name}"))?;
            members.push((name, text.clone()));
        }
        Completion::Ok(())
    };
    if kind == *"RSA" {
        check(&RSA_PARTS[..if is_private { 8 } else { 2 }])?;
    } else {
        check(&["crv"])?;
        let curves: &[&str] = if kind == *"EC" {
            &["P-256", "secp256k1", "P-384", "P-521"]
        } else {
            &["Ed25519", "Ed448", "X25519", "X448"]
        };
        check_one_of(&get(jwk, "crv")?, "key.crv", curves)?;
        check(&["x"])?;
        if kind == *"EC" {
            check(&["y"])?;
        }
        if is_private {
            check(&["d"])?;
        }
    }
    let message = if kind == *"OKP" {
        "Invalid JWK data".to_owned()
    } else {
        format!("Invalid JWK {kind} key")
    };
    members.push(("kty", kind));
    let member = |name: &str| {
        let found = members.iter().find(|(own, _)| *own == name);
        found.map(|(_, text)| text.clone())
    };
    key_of(member, is_private).ok_or_else(|| invalid(&message))
}
