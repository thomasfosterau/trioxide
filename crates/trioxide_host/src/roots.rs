//! `internal/tls/roots`: the certificates of the authorities that a program trusts, for
//! `tls.rootCertificates`. Connections only need what `webpki-roots` has of them.

use trioxide_ecma::{self as js, Call, Completion, Object, Value};

use crate::x509::to_pem;

/// A frozen list of certificates in PEM.
fn list<'a>(certificates: impl Iterator<Item = &'a [u8]>) -> Completion<Object> {
    let texts = certificates.map(|der| Value::from(to_pem(der).trim_end()));
    let list = js::create_array_from_list(texts);
    js::freeze(&list)?;
    Ok(list)
}

/// Mozilla's authorities.
pub(crate) fn bundled() -> Completion<Object> {
    let roots = webpki_root_certs::TLS_SERVER_ROOT_CERTS;
    Ok(crate::exports!(list(roots.iter().map(|it| &**it))?))
}

/// Those in the file that `NODE_EXTRA_CA_CERTS` names.
pub(crate) fn extra() -> Completion<Object> {
    let roots = crate::tls::extra_authorities();
    Ok(crate::exports!(list(roots.iter().map(|it| &**it))?))
}

/// `internal/tls/roots`, which programs have that use them.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(Object::new().into())
}
