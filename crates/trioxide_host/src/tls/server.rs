//! The server's side of TLS.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use rustls::{
    Connection, DigitallySignedStruct, DistinguishedName, Error, RootCertStore, ServerConfig,
    ServerConnection, SignatureScheme,
    client::danger::HandshakeSignatureValid,
    pki_types::{CertificateDer, UnixTime},
    server::{
        Accepted, Acceptor, ClientHello, ResolvesServerCert, WebPkiClientVerifier,
        danger::{ClientCertVerified, ClientCertVerifier},
    },
    sign::CertifiedKey,
};

use super::{
    Failure, Session, certified, check_scheme, complete, is_authority, limit, mismatched, no_pem,
    options::Context, provider, provider_with,
};

/// The certificates of a host, of different algorithms.
type Identities = Vec<Arc<CertifiedKey>>;

/// Which certificates a server shows for which host names, from the last to the first.
#[derive(Debug, Clone, Default)]
struct Hosts {
    others: Vec<(String, Identities)>,
    default: Identities,
}

impl Hosts {
    fn choose(&self, hello: &ClientHello<'_>) -> Option<&Arc<CertifiedKey>> {
        let own = hello.server_name().and_then(|name| {
            let mut others = self.others.iter().rev();
            others.find(|(pattern, _)| matches(pattern.as_bytes(), name.as_bytes()))
        });
        let identities = own.map_or(&self.default, |(_, identities)| identities);
        // The client says which algorithms it prefers.
        hello.signature_schemes().iter().find_map(|&scheme| {
            let mut identities = identities.iter();
            identities.find(|it| it.key.choose_scheme(&[scheme]).is_some())
        })
    }
}

thread_local! {
    /// The certificates that were chosen last, until their connection takes them.
    static SHOWN: RefCell<Option<Arc<CertifiedKey>>> = const { RefCell::new(None) };
}

/// The certificates of the server that were chosen while a connection got data.
pub(super) fn take_shown() -> Option<Vec<CertificateDer<'static>>> {
    SHOWN.take().map(|identity| identity.cert.clone())
}

impl ResolvesServerCert for Hosts {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let identity = self.choose(&hello).cloned();
        SHOWN.set(identity.clone());
        identity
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
pub(super) struct Clients {
    webpki: Arc<dyn ClientCertVerifier>,
    trusted: Vec<CertificateDer<'static>>,
    /// The only algorithms for the signatures of a handshake.
    schemes: Option<Vec<SignatureScheme>>,
    has_revoked: bool,
    /// Whether a client without a certificate is refused.
    pub(super) is_mandatory: bool,
}

impl Clients {
    pub(super) fn judge(&self, connection: &Connection) -> Option<Error> {
        let Some([certificate, intermediates @ ..]) = connection.peer_certificates() else {
            return Some(Error::NoCertificatesPresented);
        };
        let now = UnixTime::now();
        let error = self
            .webpki
            .verify_client_cert(certificate, intermediates, now)
            .err()?;
        // As for servers, a certificate can be trusted itself once webpki has checked its dates.
        let is_trusted = is_authority(&error) && self.trusted.contains(certificate);
        (!is_trusted || self.has_revoked).then_some(error)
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
        check_scheme(self.schemes.as_deref(), signed.scheme)?;
        self.webpki
            .verify_tls12_signature(message, certificate, signed)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        check_scheme(self.schemes.as_deref(), signed.scheme)?;
        self.webpki
            .verify_tls13_signature(message, certificate, signed)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        let all = self.webpki.supported_verify_schemes();
        limit(all, self.schemes.as_deref())
    }
}

/// What a server accepts its connections with.
pub(super) struct Acceptance {
    config: RefCell<Arc<ServerConfig>>,
    clients: Option<Arc<Clients>>,
    /// The only algorithms that the keys sign with.
    schemes: Option<Vec<SignatureScheme>>,
    hosts: RefCell<Hosts>,
}

impl Acceptance {
    /// `asks` is whether clients should have a certificate, and `is_mandatory` whether one without
    /// a good one is turned away.
    pub(super) fn new(
        context: &Context,
        asks: bool,
        is_mandatory: bool,
        protocols: Vec<Vec<u8>>,
    ) -> Result<Rc<Self>, Failure> {
        let schemes = context.schemes.clone();
        let default = identities(context, schemes.as_deref())?;
        let clients = asks.then(|| Clients::new(context, is_mandatory));
        let clients = clients.transpose()?.map(Arc::new);
        let builder = ServerConfig::builder_with_provider(provider_with(context))
            .with_protocol_versions(&context.versions)
            .map_err(|error| mismatched(&error))?;
        let builder = match &clients {
            Some(clients) => builder.with_client_cert_verifier(clients.clone()),
            None => builder.with_no_client_auth(),
        };
        let hosts = Hosts {
            others: Vec::new(),
            default,
        };
        let mut config = builder.with_cert_resolver(Arc::new(hosts.clone()));
        config.alpn_protocols = protocols;
        config.ignore_client_order = context.prefers_own;
        Ok(Rc::new(Self {
            config: RefCell::new(Arc::new(config)),
            clients,
            schemes,
            hosts: RefCell::new(hosts),
        }))
    }

    /// Takes a connection. The certificates of a context and a protocol can be for it alone.
    pub(super) fn accept(
        &self,
        context: Option<&Context>,
        protocol: Option<String>,
    ) -> Result<Rc<Session>, Failure> {
        let mut config = self.config.borrow().clone();
        if let Some(context) = context {
            let hosts = Hosts {
                others: Vec::new(),
                default: identities(context, self.schemes.as_deref())?,
            };
            Arc::make_mut(&mut config).cert_resolver = Arc::new(hosts);
        }
        if let Some(protocol) = protocol {
            Arc::make_mut(&mut config).alpn_protocols = vec![protocol.into_bytes()];
        }
        let connection = ServerConnection::new(config).map(Connection::from);
        Ok(Rc::new(Session {
            clients: self.clients.clone(),
            ..Session::of(String::new(), connection)
        }))
    }

    /// Sets the certificates of a host, whose name can have `*`.
    pub(super) fn add(&self, host: String, context: &Context) -> Result<(), Failure> {
        let identities = identities(context, self.schemes.as_deref())?;
        let mut hosts = self.hosts.borrow_mut();
        hosts.others.push((host, identities));
        let mut changed = ServerConfig::clone(&self.config.borrow());
        changed.cert_resolver = Arc::new(hosts.clone());
        self.config.replace(Arc::new(changed));
        Ok(())
    }
}

impl Clients {
    fn new(context: &Context, is_mandatory: bool) -> Result<Self, Failure> {
        let mut roots = RootCertStore::empty();
        let mut trusted = context.authorities.clone().unwrap_or_else(|| {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            Vec::new()
        });
        trusted.extend(context.more.iter().cloned());
        roots.add_parsable_certificates(trusted.iter().cloned());
        let webpki = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider())
            .with_crls(context.revoked.iter().cloned())
            .enforce_revocation_expiration()
            .build()
            .map_err(|_| no_pem())?;
        Ok(Self {
            webpki,
            trusted,
            schemes: context.schemes.clone(),
            has_revoked: !context.revoked.is_empty(),
            is_mandatory,
        })
    }
}

/// What a client asks for: the name of a host and its protocols.
#[derive(Debug, Clone, Default)]
pub(super) struct Wish {
    pub(super) name: Option<String>,
    pub(super) protocols: Option<Vec<String>>,
}

/// Reads what a client sends until it has seen what it asks for. The connection gets the same data
/// afterwards, which also finds out what is wrong with it.
#[derive(Default)]
pub(super) struct Greeting(Acceptor);

impl Greeting {
    /// `None` until it knows.
    pub(super) fn read(&mut self, mut bytes: &[u8]) -> Option<Wish> {
        while !bytes.is_empty() {
            if !matches!(self.0.read_tls(&mut bytes), Ok(1..)) {
                break;
            }
        }
        let accepted = match self.0.accept() {
            Ok(None) => return None,
            accepted => accepted.ok().flatten(),
        };
        let hello = accepted.as_ref().map(Accepted::client_hello);
        let name = hello.as_ref().and_then(ClientHello::server_name);
        let protocols = hello.as_ref().and_then(ClientHello::alpn);
        Some(Wish {
            name: name.map(str::to_owned),
            protocols: protocols.map(|list| {
                list.map(|name| String::from_utf8_lossy(name).into_owned())
                    .collect()
            }),
        })
    }
}

/// The certificates of a context, completed with its authorities. Their keys sign only with these
/// algorithms if there are any.
pub(super) fn identities(
    context: &Context,
    schemes: Option<&[SignatureScheme]>,
) -> Result<Identities, Failure> {
    let mut identities = Vec::new();
    for (chain, key) in &context.identities {
        let mut chain = chain.clone();
        complete(&mut chain, context.authorities.as_deref(), &context.more);
        let identity = certified(chain, key.clone_key(), schemes);
        identities.push(Arc::new(identity.map_err(|error| mismatched(&error))?));
    }
    Ok(identities)
}
