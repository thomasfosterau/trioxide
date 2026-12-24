//! `native:roots`: the certificates of the authorities that a program trusts, for
//! `tls.rootCertificates`. Connections only need what `webpki-roots` has of them.

use rustls::pki_types::{CertificateDer, pem::PemObject};
use trioxide_ecma::{self as js, Call, Completion, Value};

fn list<'a>(certificates: impl IntoIterator<Item = CertificateDer<'a>>) -> Value {
    let certificates = certificates.into_iter();
    js::create_array_from_list(
        certificates.map(|certificate| js::create_uint8_array(certificate.to_vec()).into()),
    )
    .into()
}

/// `bundled()`: Mozilla's authorities, as DER.
pub fn bundled(_call: &Call<'_>) -> Completion {
    Ok(list(
        webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().cloned(),
    ))
}

/// `extra()`: those in the file that `NODE_EXTRA_CA_CERTS` names.
pub fn extra(_call: &Call<'_>) -> Completion {
    let certificates = std::env::var_os("NODE_EXTRA_CA_CERTS")
        .and_then(|path| CertificateDer::pem_file_iter(path).ok());
    Ok(list(certificates.into_iter().flatten().flatten()))
}
