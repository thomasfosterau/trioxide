//! `native:tls`: the client's side of TLS, as a filter between a socket and the program.
//!
//! It trusts the certificate authorities that Mozilla does, like Node, and those in the file
//! that `NODE_EXTRA_CA_CERTS` names.

use std::{
    cell::{OnceCell, RefCell},
    io::{Read, Write},
    sync::Arc,
};

use rustls::{
    AlertDescription, CertificateError, ClientConfig, ClientConnection, Error, OtherError,
    RootCertStore,
    crypto::CryptoProvider,
    pki_types::{CertificateDer, ServerName, pem::PemObject},
};
use trioxide_ecma::{self as js, Call, Completion, Value};

use crate::buffer;

/// The cryptography, if there is any for this processor. graviola is made for 64-bit x86 with AVX2
/// and for 64-bit Arm with the AES instructions, and panics without them.
fn provider() -> Option<CryptoProvider> {
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    if graviola::util::is_cpu_supported() {
        return Some(rustls_graviola::default_provider());
    }
    None
}

fn config() -> Result<Arc<ClientConfig>, Error> {
    thread_local!(static CONFIG: OnceCell<Result<Arc<ClientConfig>, Error>> = const { OnceCell::new() });
    CONFIG.with(|config| {
        config
            .get_or_init(|| {
                let provider = provider().ok_or_else(|| {
                    Error::General("this processor lacks the instructions that TLS needs".into())
                })?;
                let mut roots =
                    RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
                if let Some(path) = std::env::var_os("NODE_EXTRA_CA_CERTS")
                    && let Ok(certificates) = CertificateDer::pem_file_iter(path)
                {
                    roots.add_parsable_certificates(certificates.flatten());
                }
                let mut config = ClientConfig::builder_with_provider(Arc::new(provider))
                    .with_safe_default_protocol_versions()?
                    .with_root_certificates(roots)
                    .with_no_client_auth();
                config.alpn_protocols = vec![b"http/1.1".to_vec()];
                Ok(Arc::new(config))
            })
            .clone()
    })
}

/// `client(host)`: a function for one connection to a host. It takes what arrived from the
/// socket and what the program sends, data and encodings in turn, each of them or `undefined`,
/// and returns what to send to the socket, what the program gets, whether the connection is
/// secure by now, and the code and the message of a problem.
pub fn client(call: &Call<'_>) -> Completion {
    let host = crate::text(call, 0)?.to_string();
    let connection = ServerName::try_from(host.clone())
        .map_err(|_| Error::General(format!("Invalid server name: {host}")))
        .and_then(|name| ClientConnection::new(config()?, name));
    let connection = RefCell::new(connection);
    Ok(js::native_closure("exchange", move |call| {
        let mut sent = Vec::new();
        if !call.argument(1).is_undefined() {
            for pair in js::create_list_from_array_like(&call.argument(1))?.chunks(2) {
                if let [data, encoding] = pair {
                    buffer::append(&mut sent, data, encoding);
                }
            }
        }
        let mut output = Vec::new();
        let mut plain = Vec::new();
        let mut connection = connection.borrow_mut();
        let (is_secure, problem) = match &mut *connection {
            Ok(connection) => {
                let received = js::with_bytes(&call.argument(0), |bytes| {
                    receive(connection, bytes, &mut plain)
                });
                connection.set_buffer_limit(None);
                let _ = connection.writer().write_all(&sent);
                while connection.wants_write() && connection.write_tls(&mut output).is_ok() {}
                (
                    !connection.is_handshaking(),
                    received
                        .and_then(Result::err)
                        .map(|error| problem(&error, &host)),
                )
            }
            Err(error) => (false, Some(problem(error, &host))),
        };
        let bytes = |bytes: Vec<u8>| -> Value {
            if bytes.is_empty() {
                Value::Undefined
            } else {
                js::create_uint8_array(bytes).into()
            }
        };
        let (code, message) = problem.unzip();
        Ok(js::create_array_from_list([
            bytes(output),
            bytes(plain),
            is_secure.into(),
            code.map_or(Value::Undefined, Value::from),
            message.map_or(Value::Undefined, |message| message.as_str().into()),
        ])
        .into())
    }))
}

fn receive(
    connection: &mut ClientConnection,
    mut bytes: &[u8],
    plain: &mut Vec<u8>,
) -> Result<(), Error> {
    while !bytes.is_empty() {
        // Nothing more is read once the server has said that it's done.
        if !matches!(connection.read_tls(&mut bytes), Ok(1..)) {
            break;
        }
        let state = connection.process_new_packets()?;
        let start = plain.len();
        plain.resize(start + state.plaintext_bytes_to_read(), 0);
        connection
            .reader()
            .read_exact(&mut plain[start..])
            .map_err(|error| Error::General(error.to_string()))?;
    }
    Ok(())
}

/// The code and the message that Node has for a problem, as far as it has one.
fn problem(error: &Error, host: &str) -> (&'static str, String) {
    let (code, message) = match error {
        Error::InvalidCertificate(error) => match error {
            CertificateError::Expired | CertificateError::ExpiredContext { .. } => {
                ("CERT_HAS_EXPIRED", "certificate has expired")
            }
            CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. } => {
                ("CERT_NOT_YET_VALID", "certificate is not yet valid")
            }
            CertificateError::Revoked => ("CERT_REVOKED", "certificate revoked"),
            CertificateError::UnknownIssuer => (
                "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
                "unable to verify the first certificate",
            ),
            CertificateError::BadSignature => {
                ("CERT_SIGNATURE_FAILURE", "certificate signature failure")
            }
            CertificateError::NotValidForName => {
                return ("ERR_TLS_CERT_ALTNAME_INVALID", mismatch(host, None));
            }
            CertificateError::NotValidForNameContext { presented, .. } => {
                // Each is a kind and a name in quotes.
                let names: Vec<_> = presented
                    .iter()
                    .filter_map(|name| Some(format!("DNS:{}", name.split('"').nth(1)?)))
                    .collect();
                let names = names.join(", ");
                return ("ERR_TLS_CERT_ALTNAME_INVALID", mismatch(host, Some(&names)));
            }
            // What tools make for tests: a certificate that is its own authority.
            CertificateError::Other(OtherError(error))
                if error.to_string().contains("CaUsedAsEndEntity") =>
            {
                ("DEPTH_ZERO_SELF_SIGNED_CERT", "self-signed certificate")
            }
            _ => return ("CERT_REJECTED", error.to_string()),
        },
        Error::InvalidMessage(_) => ("ERR_SSL_WRONG_VERSION_NUMBER", "wrong version number"),
        Error::AlertReceived(AlertDescription::HandshakeFailure) => (
            "ERR_SSL_SSLV3_ALERT_HANDSHAKE_FAILURE",
            "sslv3 alert handshake failure",
        ),
        Error::AlertReceived(AlertDescription::ProtocolVersion) => (
            "ERR_SSL_TLSV1_ALERT_PROTOCOL_VERSION",
            "tlsv1 alert protocol version",
        ),
        _ => return ("ERR_SSL_PROTOCOL_ERROR", error.to_string()),
    };
    (code, message.to_owned())
}

fn mismatch(host: &str, names: Option<&str>) -> String {
    let start = "Hostname/IP does not match certificate's altnames";
    if host.parse::<std::net::IpAddr>().is_ok() {
        return format!("{start}: IP: {host} is not in the cert's list: ");
    }
    format!(
        "{start}: Host: {host}. is not in the cert's altnames: {}",
        names.unwrap_or_default()
    )
}
