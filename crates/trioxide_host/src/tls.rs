//! `native:tls`: the client's side of TLS, as a filter between a socket and the program.
//!
//! It trusts the certificate authorities that Mozilla does, like Node, and those in the file
//! that `NODE_EXTRA_CA_CERTS` names.

use std::{
    cell::{OnceCell, RefCell},
    io::{Read, Write},
    sync::{Arc, Mutex, PoisonError},
};

use rustls::{
    AlertDescription, CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct,
    Error, OtherError, ProtocolVersion, RootCertStore, SignatureScheme, SupportedProtocolVersion,
    client::{
        WebPkiServerVerifier,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        verify_server_name,
    },
    crypto::CryptoProvider,
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject},
    server::ParsedCertificate,
    version::{TLS12, TLS13},
};
use trioxide_ecma::{self as js, Call, Completion, Value};

use crate::buffer;

fn provider() -> Arc<CryptoProvider> {
    #[expect(
        deprecated,
        reason = "aws-lc's post-quantum key exchange isn't worth building a C library for in every program"
    )]
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Checks a server's certificate as OpenSSL does where webpki is stricter.
#[derive(Debug)]
struct Verifier {
    webpki: Arc<WebPkiServerVerifier>,
    /// What the program or the user trusts besides Mozilla's authorities.
    trusted: Vec<CertificateDer<'static>>,
    /// Where a problem goes if the program connects in spite of it.
    ignored: Option<Arc<Mutex<Option<Error>>>>,
}

impl Verifier {
    /// Trusts Mozilla's authorities, or only these.
    fn new(
        own: Option<Vec<CertificateDer<'static>>>,
        ignored: Option<Arc<Mutex<Option<Error>>>>,
    ) -> Result<Arc<Self>, Error> {
        let mut roots = RootCertStore::empty();
        let trusted = own.unwrap_or_else(|| {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            std::env::var_os("NODE_EXTRA_CA_CERTS")
                .and_then(|path| CertificateDer::pem_file_iter(path).ok())
                .map(|certificates| certificates.flatten().collect())
                .unwrap_or_default()
        });
        roots.add_parsable_certificates(trusted.iter().cloned());
        let webpki = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider())
            .build()
            .map_err(|error| Error::General(error.to_string()))?;
        Ok(Arc::new(Self {
            webpki,
            trusted,
            ignored,
        }))
    }
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let mut result =
            self.webpki
                .verify_server_cert(certificate, intermediates, name, ocsp_response, now);
        // A certificate that is its own authority can be trusted itself. webpki has checked by
        // now that it's valid at this time, but not whose it is.
        if result.as_ref().is_err_and(is_authority) && self.trusted.contains(certificate) {
            result = ParsedCertificate::try_from(certificate)
                .and_then(|certificate| verify_server_name(&certificate, name))
                .map(|()| ServerCertVerified::assertion());
        }
        match (result, &self.ignored) {
            (Err(error), Some(ignored)) => {
                *ignored.lock().unwrap_or_else(PoisonError::into_inner) = Some(error);
                Ok(ServerCertVerified::assertion())
            }
            (result, _) => result,
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.webpki
            .verify_tls12_signature(message, certificate, signed)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.webpki
            .verify_tls13_signature(message, certificate, signed)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.webpki.supported_verify_schemes()
    }
}

/// Whether webpki refused a server's certificate because it's an authority's.
fn is_authority(error: &Error) -> bool {
    matches!(
        error,
        Error::InvalidCertificate(CertificateError::Other(OtherError(error)))
            if error.to_string().contains("CaUsedAsEndEntity")
    )
}

/// The certificates and the key that a client shows, if the server asks for them.
type Identity = (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>);

fn configure(
    verifier: Arc<Verifier>,
    versions: &[&'static SupportedProtocolVersion],
    protocols: Vec<Vec<u8>>,
    identity: Option<Identity>,
) -> Result<Arc<ClientConfig>, Error> {
    let builder = ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(versions)?
        .dangerous()
        .with_custom_certificate_verifier(verifier);
    let mut config = match identity {
        Some((certificates, key)) => builder.with_client_auth_cert(certificates, key)?,
        None => builder.with_no_client_auth(),
    };
    config.alpn_protocols = protocols;
    Ok(Arc::new(config))
}

/// The configuration of `fetch`.
fn default_config() -> Result<Arc<ClientConfig>, Error> {
    thread_local!(static CONFIG: OnceCell<Result<Arc<ClientConfig>, Error>> = const { OnceCell::new() });
    CONFIG.with(|config| {
        config
            .get_or_init(|| {
                configure(
                    Verifier::new(None, None)?,
                    &[&TLS13, &TLS12],
                    vec![b"http/1.1".to_vec()],
                    None,
                )
            })
            .clone()
    })
}

/// `client(host)`: a function for one connection to a host. It takes what arrived from the
/// socket and what the program sends, data and encodings in turn, each of them or `undefined`,
/// and returns what to send to the socket, what the program gets, whether the connection is
/// secure by now, the code and the message of a problem, the version of TLS, the protocol that the
/// server chose, and the code of what is wrong with its certificate if that doesn't matter. Its
/// third argument is whether the program sends nothing more.
pub fn client(call: &Call<'_>) -> Completion {
    let host = crate::text(call, 0)?.to_string();
    Ok(exchange(host, default_config(), None))
}

/// `client_socket(host, authorities, ignoresProblems, protocols, certificates, key, hasTls12,
/// hasTls13)`, for `node:https`: like [`client`], but its own way to connect. The authorities to
/// trust, the certificates and the key are PEM or `undefined`. Returns the code and the message of
/// a problem with the arguments instead.
pub fn client_socket(call: &Call<'_>) -> Completion {
    let host = crate::text(call, 0)?.to_string();
    let pem = |index: usize| -> Completion<Option<String>> {
        if call.argument(index).is_undefined() {
            return Ok(None);
        }
        Ok(Some(crate::text(call, index)?.to_string()))
    };
    let certificates = |pem: &str| -> Vec<CertificateDer<'static>> {
        CertificateDer::pem_slice_iter(pem.as_bytes())
            .flatten()
            .collect()
    };
    let failure = |code: &str, message: &str| {
        Ok(js::create_array_from_list([code.into(), message.into()]).into())
    };
    let no_pem = || {
        failure(
            "ERR_OSSL_PEM_NO_START_LINE",
            "error:0480006C:PEM routines::no start line",
        )
    };
    let own = pem(1)?.map(|pem| certificates(&pem));
    if own.as_ref().is_some_and(Vec::is_empty) {
        return no_pem();
    }
    let identity = match (pem(4)?, pem(5)?) {
        (Some(chain), Some(key)) => {
            let chain = certificates(&chain);
            match PrivateKeyDer::from_pem_slice(key.as_bytes()) {
                Ok(key) if !chain.is_empty() => Some((chain, key)),
                _ => return no_pem(),
            }
        }
        _ => None,
    };
    let ignored = js::to_boolean(&call.argument(2)).then(|| Arc::new(Mutex::new(None)));
    let mut protocols = Vec::new();
    for protocol in js::create_list_from_array_like(&call.argument(3))? {
        protocols.push(js::to_string(&protocol)?.to_string().into_bytes());
    }
    let versions: Vec<_> = [(7, &TLS13), (6, &TLS12)]
        .into_iter()
        .filter(|&(index, _)| js::to_boolean(&call.argument(index)))
        .map(|(_, version)| version)
        .collect();
    let config = Verifier::new(own, ignored.clone())
        .and_then(|verifier| configure(verifier, &versions, protocols, identity));
    match config {
        Ok(config) => Ok(exchange(host, Ok(config), ignored)),
        Err(error) => failure("ERR_OSSL_X509_KEY_VALUES_MISMATCH", &error.to_string()),
    }
}

/// The function of a connection. `ignored` is where a problem of the certificate is if the program
/// connects in spite of it.
fn exchange(
    host: String,
    config: Result<Arc<ClientConfig>, Error>,
    ignored: Option<Arc<Mutex<Option<Error>>>>,
) -> Value {
    let connection = ServerName::try_from(host.clone())
        .map_err(|_| Error::General(format!("Invalid server name: {host}")))
        .and_then(|name| ClientConnection::new(config?, name));
    let connection = RefCell::new(connection);
    js::native_closure("exchange", move |call| {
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
                if js::to_boolean(&call.argument(2)) {
                    connection.send_close_notify();
                }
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
        let mut result = vec![
            bytes(output),
            bytes(plain),
            is_secure.into(),
            code.map_or(Value::Undefined, Value::from),
            message.map_or(Value::Undefined, |message| message.as_str().into()),
        ];
        if let Ok(connection) = &*connection {
            let version = connection.protocol_version().map(|version| match version {
                ProtocolVersion::TLSv1_2 => "TLSv1.2",
                _ => "TLSv1.3",
            });
            let protocol = connection.alpn_protocol().map(String::from_utf8_lossy);
            let ignored = ignored.as_ref().and_then(|error| {
                let error = error.lock().unwrap_or_else(PoisonError::into_inner);
                error.as_ref().map(|error| self::problem(error, &host).0)
            });
            result.extend([
                version.map_or(Value::Undefined, Value::from),
                protocol.map_or(Value::Undefined, |protocol| (&*protocol).into()),
                ignored.map_or(Value::Undefined, Value::from),
            ]);
        }
        Ok(js::create_array_from_list(result).into())
    })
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
            _ if is_authority(&Error::InvalidCertificate(error.clone())) => {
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
        Error::AlertReceived(AlertDescription::CertificateRequired) => (
            "ERR_SSL_TLSV13_ALERT_CERTIFICATE_REQUIRED",
            "tlsv13 alert certificate required",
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
