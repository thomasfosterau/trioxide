//! `native:tls`: TLS as a filter between a socket and the program.
//!
//! A client trusts the certificate authorities that Mozilla does, like Node, and those in the file
//! that `NODE_EXTRA_CA_CERTS` names.

use std::{
    cell::{Cell, OnceCell, RefCell},
    io::{Read, Write},
    sync::{Arc, Mutex, PoisonError},
};

use rustls::{
    AlertDescription, CertificateError, ClientConfig, ClientConnection, Connection,
    DigitallySignedStruct, Error, OtherError, PeerIncompatible, ProtocolVersion, RootCertStore,
    SignatureScheme, SupportedProtocolVersion,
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

mod server;

pub use server::server_context;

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
/// secure by now, the code and the message of a problem, and whether the other side sends nothing
/// more. When the connection becomes secure, the version of TLS, the chosen protocol, the code of
/// what is wrong with the other side's certificate if that didn't end the handshake, and the name
/// that a client asked for follow. The third argument is whether the program sends nothing more.
pub fn client(call: &Call<'_>) -> Completion {
    let host = crate::text(call, 0)?.to_string();
    let connection = connect(&host, default_config());
    Ok(exchange(host, connection, false, |_| None))
}

fn connect(host: &str, config: Result<Arc<ClientConfig>, Error>) -> Result<Connection, Error> {
    let name = ServerName::try_from(host.to_owned())
        .map_err(|_| Error::General(format!("Invalid server name: {host}")))?;
    Ok(ClientConnection::new(config?, name)?.into())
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
    let own = pem(1)?.map(|pem| certificates(&pem));
    if own.as_ref().is_some_and(Vec::is_empty) {
        return Ok(no_pem());
    }
    let identity = match (pem(4)?, pem(5)?) {
        (Some(chain), Some(key)) => {
            let chain = certificates(&chain);
            match PrivateKeyDer::from_pem_slice(key.as_bytes()) {
                Ok(key) if !chain.is_empty() => Some((chain, key)),
                _ => return Ok(no_pem()),
            }
        }
        _ => None,
    };
    let ignored = js::to_boolean(&call.argument(2)).then(|| Arc::new(Mutex::new(None)));
    let protocols = protocols(&call.argument(3))?;
    let versions = versions(&call.argument(6), &call.argument(7));
    let config = Verifier::new(own, ignored.clone())
        .and_then(|verifier| configure(verifier, &versions, protocols, identity));
    match config {
        Ok(config) => {
            let connection = connect(&host, Ok(config));
            Ok(exchange(host, connection, false, move |_| {
                let error = ignored.as_ref()?.lock();
                error.unwrap_or_else(PoisonError::into_inner).clone()
            }))
        }
        Err(error) => Ok(mismatched(&error)),
    }
}

fn certificates(pem: &str) -> Vec<CertificateDer<'static>> {
    CertificateDer::pem_slice_iter(pem.as_bytes())
        .flatten()
        .collect()
}

fn failure(code: &str, message: &str) -> Value {
    js::create_array_from_list([code.into(), message.into()]).into()
}

fn no_pem() -> Value {
    failure(
        "ERR_OSSL_PEM_NO_START_LINE",
        "error:0480006C:PEM routines::no start line",
    )
}

/// The failure of a key that isn't its certificate's, or that can't be used.
fn mismatched(error: &Error) -> Value {
    failure("ERR_OSSL_X509_KEY_VALUES_MISMATCH", &error.to_string())
}

fn protocols(list: &Value) -> Completion<Vec<Vec<u8>>> {
    let mut protocols = Vec::new();
    for protocol in js::create_list_from_array_like(list)? {
        protocols.push(js::to_string(&protocol)?.to_string().into_bytes());
    }
    Ok(protocols)
}

fn versions(has_tls12: &Value, has_tls13: &Value) -> Vec<&'static SupportedProtocolVersion> {
    [(has_tls13, &TLS13), (has_tls12, &TLS12)]
        .into_iter()
        .filter(|(is_there, _)| js::to_boolean(is_there))
        .map(|(_, version)| version)
        .collect()
}

/// The function of a connection, see [`client`]. `judge` says what is wrong with the certificate of
/// the other side after a handshake that ignored it. If that `refuses` the connection, the program
/// gets nothing of what arrived.
fn exchange(
    host: String,
    connection: Result<Connection, Error>,
    refuses: bool,
    judge: impl Fn(&Connection) -> Option<Error> + 'static,
) -> Value {
    let connection = RefCell::new(connection);
    let is_refused = Cell::new(false);
    js::native_closure("exchange", move |call| {
        let mut connection = connection.borrow_mut();
        let connection = match &mut *connection {
            Ok(connection) => connection,
            Err(error) => {
                let (code, message) = problem(error, &host);
                let nothing = Value::Undefined;
                return Ok(js::create_array_from_list([
                    nothing.clone(),
                    nothing,
                    false.into(),
                    code.into(),
                    message.as_str().into(),
                ])
                .into());
            }
        };
        let mut sent = Vec::new();
        if !call.argument(1).is_undefined() {
            for pair in js::create_list_from_array_like(&call.argument(1))?.chunks(2) {
                if let [data, encoding] = pair {
                    buffer::append(&mut sent, data, encoding);
                }
            }
        }
        let was_secure = !connection.is_handshaking();
        let mut plain = Vec::new();
        let received = js::with_bytes(&call.argument(0), |bytes| {
            receive(connection, bytes, &mut plain)
        });
        connection.set_buffer_limit(None);
        let _ = connection.writer().write_all(&sent);
        if js::to_boolean(&call.argument(2)) {
            connection.send_close_notify();
        }
        let mut output = Vec::new();
        while connection.wants_write() && connection.write_tls(&mut output).is_ok() {}
        let received = received.unwrap_or(Ok(false));
        let has_ended = received.as_ref().is_ok_and(|&has_ended| has_ended);
        let is_secure = !connection.is_handshaking();
        let mut details = Vec::new();
        if is_secure && !was_secure {
            let version = connection.protocol_version().map(|version| match version {
                ProtocolVersion::TLSv1_2 => "TLSv1.2",
                _ => "TLSv1.3",
            });
            let protocol = connection.alpn_protocol().map(String::from_utf8_lossy);
            let verdict = judge(connection);
            is_refused.set(refuses && verdict.is_some());
            let name = match &*connection {
                Connection::Server(connection) => connection.server_name(),
                Connection::Client(_) => None,
            };
            details.extend([
                version.map_or(Value::Undefined, Value::from),
                protocol.map_or(Value::Undefined, |protocol| (&*protocol).into()),
                verdict.map_or(Value::Undefined, |error| match error {
                    Error::NoCertificatesPresented => "UNABLE_TO_GET_ISSUER_CERT".into(),
                    error => problem(&error, &host).0.into(),
                }),
                name.map_or(Value::Undefined, Value::from),
            ]);
        }
        if is_refused.get() {
            plain.clear();
        }
        let bytes = |bytes: Vec<u8>| -> Value {
            if bytes.is_empty() {
                Value::Undefined
            } else {
                js::create_uint8_array(bytes).into()
            }
        };
        let (code, message) = received.err().map(|error| problem(&error, &host)).unzip();
        let mut result = vec![
            bytes(output),
            bytes(plain),
            is_secure.into(),
            code.map_or(Value::Undefined, Value::from),
            message.map_or(Value::Undefined, |message| message.as_str().into()),
            has_ended.into(),
        ];
        result.append(&mut details);
        Ok(js::create_array_from_list(result).into())
    })
}

/// Decrypts what arrived. Returns whether the other side has said that it's done.
fn receive(
    connection: &mut Connection,
    mut bytes: &[u8],
    plain: &mut Vec<u8>,
) -> Result<bool, Error> {
    let mut has_ended = false;
    while !bytes.is_empty() {
        // Nothing more is read once the other side has said that it's done.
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
        has_ended = state.peer_has_closed();
    }
    Ok(has_ended)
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
        Error::NoCertificatesPresented => (
            "ERR_SSL_PEER_DID_NOT_RETURN_A_CERTIFICATE",
            "peer did not return a certificate",
        ),
        Error::PeerIncompatible(
            PeerIncompatible::Tls12NotOffered
            | PeerIncompatible::Tls12NotOfferedOrEnabled
            | PeerIncompatible::SupportedVersionsExtensionRequired,
        ) => ("ERR_SSL_UNSUPPORTED_PROTOCOL", "unsupported protocol"),
        // What rustls says if there's no certificate for a client.
        Error::General(message) if message.contains("certificate chain resolved") => (
            "ERR_SSL_NO_SUITABLE_SIGNATURE_ALGORITHM",
            "no suitable signature algorithm",
        ),
        Error::NoApplicationProtocol => {
            ("ERR_SSL_NO_APPLICATION_PROTOCOL", "no application protocol")
        }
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
