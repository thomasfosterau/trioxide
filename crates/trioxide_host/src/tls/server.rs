//! The server's side of TLS.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use rustls::{
    Connection, DigitallySignedStruct, DistinguishedName, Error, RootCertStore, ServerConfig,
    ServerConnection, SignatureScheme,
    client::danger::HandshakeSignatureValid,
    pki_types::{CertificateDer, PrivateKeyDer, UnixTime, pem::PemObject},
    server::{
        ClientHello, ResolvesServerCert, WebPkiClientVerifier,
        danger::{ClientCertVerified, ClientCertVerifier},
    },
    sign::CertifiedKey,
};
use trioxide_ecma::{self as js, Call, Completion, Value};

use super::{
    certificates, exchange, is_authority, mismatched, no_pem, protocols, provider, versions,
};

/// The certificates of a host, of different algorithms.
type Identities = Vec<Arc<CertifiedKey>>;

/// Which certificates a server shows for which host names, from the last to the first.
#[derive(Debug, Clone, Default)]
struct Hosts {
    others: Vec<(String, Identities)>,
    default: Identities,
}

impl ResolvesServerCert for Hosts {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let own = hello.server_name().and_then(|name| {
            let mut others = self.others.iter().rev();
            others.find(|(pattern, _)| matches(pattern.as_bytes(), name.as_bytes()))
        });
        let identities = own.map_or(&self.default, |(_, identities)| identities);
        // The client says which algorithms it prefers.
        hello.signature_schemes().iter().find_map(|&scheme| {
            let mut identities = identities.iter();
            identities
                .find(|it| it.key.choose_scheme(&[scheme]).is_some())
                .cloned()
        })
    }
}

/// Whether a host's name is one of a pattern's, whose `*` stand for anything without a dot.
fn matches(pattern: &[u8], name: &[u8]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some((b'*', rest)) => {
            let longest = name
                .iter()
                .position(|&byte| byte == b'.')
                .unwrap_or(name.len());
            (0..=longest).any(|length| matches(rest, &name[length..]))
        }
        Some((first, rest)) => name
            .split_first()
            .is_some_and(|(own, others)| own.eq_ignore_ascii_case(first) && matches(rest, others)),
    }
}

/// Asks clients for a certificate, but leaves it to [`Clients::judge`] what to think of it.
#[derive(Debug)]
struct Clients {
    webpki: Arc<dyn ClientCertVerifier>,
    trusted: Vec<CertificateDer<'static>>,
    /// Whether a client without a certificate is refused.
    is_mandatory: bool,
}

impl Clients {
    fn judge(&self, connection: &Connection) -> Option<Error> {
        let Some([certificate, intermediates @ ..]) = connection.peer_certificates() else {
            return Some(Error::NoCertificatesPresented);
        };
        let now = UnixTime::now();
        let error = self
            .webpki
            .verify_client_cert(certificate, intermediates, now)
            .err()?;
        // As for servers, a certificate can be trusted itself once webpki has checked its dates.
        (!is_authority(&error) || !self.trusted.contains(certificate)).then_some(error)
    }
}

impl ClientCertVerifier for Clients {
    fn client_auth_mandatory(&self) -> bool {
        self.is_mandatory
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        self.webpki.root_hint_subjects()
    }

    fn verify_client_cert(
        &self,
        _certificate: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        Ok(ClientCertVerified::assertion())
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

/// `server_context(identities, authorities, asksForCertificate, refuses, protocols, hasTls12,
/// hasTls13)`: two functions. The first takes a connection and returns what [`super::client`]
/// does. The second, `add(host, identities)`, sets the certificates of a host, whose name can have
/// `*`. Identities are certificates and keys in turn, as PEM, like the authorities that a client's
/// certificate can be of, or `undefined`. `refuses` is whether a client without a good one is
/// turned away. A problem with the arguments is returned as its code and message.
pub fn server_context(call: &Call<'_>) -> Completion {
    let default = match identities(&call.argument(0))? {
        Ok(identities) => identities,
        Err(failure) => return Ok(failure),
    };
    let refuses = js::to_boolean(&call.argument(3));
    let clients = if js::to_boolean(&call.argument(2)) {
        let mut roots = RootCertStore::empty();
        let mut trusted = Vec::new();
        if call.argument(1).is_undefined() {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        } else {
            trusted = certificates(&crate::text(call, 1)?.to_string());
            roots.add_parsable_certificates(trusted.iter().cloned());
        }
        let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider());
        match verifier.build() {
            Ok(webpki) => Some(Arc::new(Clients {
                webpki,
                trusted,
                is_mandatory: refuses,
            })),
            Err(_) => return Ok(no_pem()),
        }
    } else {
        None
    };
    let builder = ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&versions(&call.argument(5), &call.argument(6)));
    let builder = match builder {
        Ok(builder) => builder,
        Err(error) => return Ok(mismatched(&error)),
    };
    let builder = match &clients {
        Some(clients) => builder.with_client_cert_verifier(clients.clone()),
        None => builder.with_no_client_auth(),
    };
    let mut hosts = Hosts {
        others: Vec::new(),
        default,
    };
    let mut config = builder.with_cert_resolver(Arc::new(hosts.clone()));
    config.alpn_protocols = protocols(&call.argument(4))?;
    let config = Rc::new(RefCell::new(Arc::new(config)));
    let own = config.clone();
    let accept = js::native_closure("accept", move |_| {
        let connection = ServerConnection::new(own.borrow().clone()).map(Connection::from);
        let clients = clients.clone();
        let refuses = refuses && clients.is_some();
        Ok(exchange(String::new(), connection, refuses, move |it| {
            clients.as_ref()?.judge(it)
        }))
    });
    let hosts = RefCell::new(std::mem::take(&mut hosts));
    let add = js::native_closure("add", move |call| {
        let host = crate::text(call, 0)?.to_string();
        let identities = match identities(&call.argument(1))? {
            Ok(identities) => identities,
            Err(failure) => return Ok(failure),
        };
        let mut hosts = hosts.borrow_mut();
        hosts.others.push((host, identities));
        let mut changed = ServerConfig::clone(&config.borrow());
        changed.cert_resolver = Arc::new(hosts.clone());
        config.replace(Arc::new(changed));
        Ok(Value::Undefined)
    });
    Ok(js::create_array_from_list([accept, add]).into())
}

/// Reads certificates and keys, or returns what is wrong with them.
fn identities(list: &Value) -> Completion<Result<Identities, Value>> {
    let mut identities = Vec::new();
    for pair in js::create_list_from_array_like(list)?.chunks(2) {
        let [chain, key] = pair else { continue };
        let chain = certificates(&js::to_string(chain)?.to_string());
        let key = PrivateKeyDer::from_pem_slice(js::to_string(key)?.to_string().as_bytes());
        let (false, Ok(key)) = (chain.is_empty(), key) else {
            return Ok(Err(no_pem()));
        };
        match CertifiedKey::from_der(chain, key, &provider()) {
            Ok(identity) => identities.push(Arc::new(identity)),
            Err(error) => return Ok(Err(mismatched(&error))),
        }
    }
    Ok(Ok(identities))
}
