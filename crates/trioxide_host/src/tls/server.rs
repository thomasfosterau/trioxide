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
use trioxide_ecma::{self as js, Call, Completion, Value};

use super::{
    Session, certificates, certified, check_scheme, complete, functions, is_authority, limit,
    mismatched, no_pem, numbers, pem, private_key, protocols, provider, provider_with, revoked,
    versions,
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
struct Clients {
    webpki: Arc<dyn ClientCertVerifier>,
    trusted: Vec<CertificateDer<'static>>,
    /// The only algorithms for the signatures of a handshake.
    schemes: Option<Vec<SignatureScheme>>,
    has_revoked: bool,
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

/// `server_context(identities, authorities, asksForCertificate, refuses, protocols, hasTls12,
/// hasTls13, suites, prefersOwn, revoked, schemes, groups, more)`: two functions. The first, `accept(identities, protocol,
/// authorities, more)`, takes a connection and returns its functions, as [`super::client_socket`] does.
/// Certificates, with the authorities that complete them, and a protocol can be given for this
/// connection alone. The second, `add(host, identities, authorities, more)`, sets the certificates of a
/// host, whose name can have `*`. `prefersOwn` is whether the order of the cipher suites counts rather
/// than the client's. Identities are certificates and keys in turn, as PEM, like the authorities that
/// a client's certificate can be of, or `undefined`. `refuses` is whether a client without a good one is
/// turned away. The lists of revoked certificates, the numbers of signature algorithms and of groups,
/// and the authorities besides the others are as in [`super::client_socket`]. A problem with the arguments is returned as its code and message.
pub fn server_context(call: &Call<'_>) -> Completion {
    let schemes = numbers::<SignatureScheme>(&call.argument(10))?;
    let extras = Extras::new(call, 1, 12, schemes.clone())?;
    let default = match identities(&call.argument(0), &extras)? {
        Ok(identities) => identities,
        Err(failure) => return Ok(failure),
    };
    let refuses = js::to_boolean(&call.argument(3));
    let clients = if js::to_boolean(&call.argument(2)) {
        let mut roots = RootCertStore::empty();
        let mut trusted = extras.authorities.unwrap_or_else(|| {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            Vec::new()
        });
        trusted.extend(extras.more);
        roots.add_parsable_certificates(trusted.iter().cloned());
        let revoked = revoked(&pem(call, 9)?.unwrap_or_default());
        let has_revoked = !revoked.is_empty();
        let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider())
            .with_crls(revoked)
            .enforce_revocation_expiration();
        match verifier.build() {
            Ok(webpki) => Some(Arc::new(Clients {
                webpki,
                trusted,
                schemes: schemes.clone(),
                has_revoked,
                is_mandatory: refuses,
            })),
            Err(_) => return Ok(no_pem()),
        }
    } else {
        None
    };
    let builder =
        ServerConfig::builder_with_provider(provider_with(&call.argument(7), &call.argument(11))?)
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
    config.ignore_client_order = js::to_boolean(&call.argument(8));
    let config = Rc::new(RefCell::new(Arc::new(config)));
    let own = config.clone();
    let own_schemes = schemes.clone();
    let accept = js::native_closure("accept", move |call| {
        let mut config = own.borrow().clone();
        if !call.argument(0).is_undefined() {
            let extras = Extras::new(call, 2, 3, own_schemes.clone())?;
            let default = match identities(&call.argument(0), &extras)? {
                Ok(identities) => identities,
                Err(failure) => return Ok(failure),
            };
            let hosts = Hosts {
                others: Vec::new(),
                default,
            };
            Arc::make_mut(&mut config).cert_resolver = Arc::new(hosts);
        }
        if !call.argument(1).is_undefined() {
            let protocol = crate::text(call, 1)?.to_string().into_bytes();
            Arc::make_mut(&mut config).alpn_protocols = vec![protocol];
        }
        let connection = ServerConnection::new(config).map(Connection::from);
        let session = Session::new(String::new(), connection);
        let clients = clients.clone();
        let refuses = refuses && clients.is_some();
        Ok(functions(&session, refuses, move |it| {
            clients.as_ref()?.judge(it)
        }))
    });
    let hosts = RefCell::new(std::mem::take(&mut hosts));
    let add = js::native_closure("add", move |call| {
        let host = crate::text(call, 0)?.to_string();
        let extras = Extras::new(call, 2, 3, schemes.clone())?;
        let identities = match identities(&call.argument(1), &extras)? {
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

/// What else matters for certificates and keys.
#[derive(Default)]
pub(super) struct Extras {
    /// The authorities that can complete a chain, if they aren't the usual ones.
    authorities: Option<Vec<CertificateDer<'static>>>,
    /// Those that can as well.
    more: Vec<CertificateDer<'static>>,
    /// The only algorithms that the keys sign with.
    schemes: Option<Vec<SignatureScheme>>,
}

impl Extras {
    /// Reads the authorities in two arguments.
    fn new(
        call: &Call<'_>,
        authorities: usize,
        more: usize,
        schemes: Option<Vec<SignatureScheme>>,
    ) -> Completion<Self> {
        Ok(Self {
            authorities: pem(call, authorities)?.map(|pem| certificates(&pem)),
            more: certificates(&pem(call, more)?.unwrap_or_default()),
            schemes,
        })
    }
}

/// `client_hello()`: a function that takes what arrived until it has seen what a client asks for. It
/// returns the name of the host and the list of protocols, each maybe `undefined`, and `undefined`
/// until it knows. A connection gets the same data afterwards, which also finds out what is wrong
/// with it.
pub fn client_hello(_call: &Call<'_>) -> Completion {
    let acceptor = RefCell::new(Acceptor::default());
    Ok(js::native_closure("read", move |call| {
        let mut acceptor = acceptor.borrow_mut();
        let read = js::with_bytes(&call.argument(0), |mut bytes| {
            while !bytes.is_empty() {
                if !matches!(acceptor.read_tls(&mut bytes), Ok(1..)) {
                    break;
                }
            }
        });
        let accepted = match (read, acceptor.accept()) {
            (Some(()), Ok(None)) => return Ok(Value::Undefined),
            (_, accepted) => accepted.ok().flatten(),
        };
        let hello = accepted.as_ref().map(Accepted::client_hello);
        let name = hello.as_ref().and_then(ClientHello::server_name);
        let protocols = hello.as_ref().and_then(ClientHello::alpn).map(|list| {
            let names = list.map(|name| Value::from(&*String::from_utf8_lossy(name)));
            js::create_array_from_list(names).into()
        });
        Ok(js::create_array_from_list([
            name.map_or(Value::Undefined, Value::from),
            protocols.unwrap_or(Value::Undefined),
        ])
        .into())
    }))
}

/// Reads certificates and keys, or returns what is wrong with them.
pub(super) fn identities(list: &Value, extras: &Extras) -> Completion<Result<Identities, Value>> {
    let mut identities = Vec::new();
    for pair in js::create_list_from_array_like(list)?.chunks(2) {
        let [chain, key] = pair else { continue };
        let mut chain = certificates(&js::to_string(chain)?.to_string());
        complete(&mut chain, extras.authorities.as_deref(), &extras.more);
        let key = private_key(&js::to_string(key)?.to_string());
        let (false, Some(key)) = (chain.is_empty(), key) else {
            return Ok(Err(no_pem()));
        };
        match certified(chain, key, extras.schemes.as_deref()) {
            Ok(identity) => identities.push(Arc::new(identity)),
            Err(error) => return Ok(Err(mismatched(&error))),
        }
    }
    Ok(Ok(identities))
}
