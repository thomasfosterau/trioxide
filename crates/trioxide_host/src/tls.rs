//! `native:tls`: TLS as a filter between a socket and the program.
//!
//! A client trusts the certificate authorities that Mozilla does, like Node, and those in the file
//! that `NODE_EXTRA_CA_CERTS` names.

use std::{
    cell::{Cell, OnceCell, RefCell},
    io::{Read, Write},
    rc::Rc,
    sync::Arc,
};

use rustls::{
    AlertDescription, CertificateError, ClientConfig, ClientConnection, Connection,
    DigitallySignedStruct, Error, HandshakeKind, NamedGroup, OtherError, PeerIncompatible,
    PeerMisbehaved, ProtocolVersion, RootCertStore, SignatureAlgorithm, SignatureScheme,
    SupportedCipherSuite, SupportedProtocolVersion,
    client::{
        ResolvesClientCert, Resumption, WebPkiServerVerifier,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        verify_server_name,
    },
    crypto::CryptoProvider,
    pki_types::{
        CertificateDer, CertificateRevocationListDer, PrivateKeyDer, ServerName, UnixTime,
        pem::PemObject,
    },
    server::ParsedCertificate,
    sign::{CertifiedKey, Signer, SigningKey, SingleCertAndKey},
    version::{TLS12, TLS13},
};
use trioxide_ecma::{self as js, Call, Completion, Value};

use crate::buffer;

mod server;
mod sessions;

pub use server::{client_hello, server_context};

fn provider() -> Arc<CryptoProvider> {
    #[expect(
        deprecated,
        reason = "aws-lc's post-quantum key exchange isn't worth building a C library for in every program"
    )]
    Arc::new(rustls::crypto::ring::default_provider())
}

/// The numbers in a list, or `None` for `undefined`.
fn numbers<T: From<u16>>(list: &Value) -> Completion<Option<Vec<T>>> {
    if list.is_undefined() {
        return Ok(None);
    }
    let mut numbers = Vec::new();
    for number in js::create_list_from_array_like(list)? {
        numbers.push(T::from(
            u16::try_from(js::to_uint32(&number)?).unwrap_or_default(),
        ));
    }
    Ok(Some(numbers))
}

/// The provider with only these cipher suites, by name, and these groups for exchanging keys, by
/// number, the preferred ones first.
fn provider_with(suites: &Value, groups: &Value) -> Completion<Arc<CryptoProvider>> {
    let mut own = provider();
    if let Some(groups) = numbers::<NamedGroup>(groups)? {
        let own = Arc::make_mut(&mut own);
        let all = std::mem::take(&mut own.kx_groups);
        for group in groups {
            own.kx_groups
                .extend(all.iter().find(|it| it.name() == group));
        }
    }
    if suites.is_undefined() {
        return Ok(own);
    }
    let mut chosen = Vec::new();
    for name in js::create_list_from_array_like(suites)? {
        let name = js::to_string(&name)?.to_string();
        let mut all = own.cipher_suites.iter();
        chosen.extend(all.find(|suite| suite_name(**suite) == name));
    }
    Arc::make_mut(&mut own).cipher_suites = chosen;
    Ok(own)
}

/// The standard name of a cipher suite.
fn suite_name(suite: SupportedCipherSuite) -> String {
    let name = suite.suite().as_str().unwrap_or_default();
    name.replacen("TLS13_", "TLS_", 1)
}

/// Whose certificates a client believes, and what it checks of them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Trust {
    /// The authorities instead of Mozilla's and the user's.
    authorities: Option<Vec<CertificateDer<'static>>>,
    /// Authorities besides those.
    more: Vec<CertificateDer<'static>>,
    /// Lists of certificates that were revoked. If there are any, all certificates need one.
    revoked: Vec<CertificateRevocationListDer<'static>>,
    /// The only algorithms for the signatures of a handshake.
    schemes: Option<Vec<SignatureScheme>>,
    /// Whether the certificate has to be the host's. The program may check that itself.
    checks_name: bool,
}

thread_local! {
    /// What was found out about the certificate that this thread checked last, until its connection
    /// takes it.
    static VERDICT: Cell<Option<Result<(), Error>>> = const { Cell::new(None) };
}

/// Checks a server's certificate as OpenSSL does where webpki is stricter.
#[derive(Debug)]
struct Verifier {
    webpki: Arc<WebPkiServerVerifier>,
    trust: Trust,
    /// What the program or the user trusts besides Mozilla's authorities.
    trusted: Vec<CertificateDer<'static>>,
    /// Whether a problem only becomes the [`VERDICT`] and the connection goes on.
    is_lenient: bool,
}

impl Verifier {
    fn new(trust: Trust, is_lenient: bool) -> Result<Arc<Self>, Error> {
        let mut roots = RootCertStore::empty();
        let mut trusted = trust.authorities.clone().unwrap_or_else(|| {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            extra_authorities()
        });
        trusted.extend(trust.more.iter().cloned());
        roots.add_parsable_certificates(trusted.iter().cloned());
        let webpki = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider())
            .with_crls(trust.revoked.iter().cloned())
            .enforce_revocation_expiration()
            .build()
            .map_err(|error| Error::General(error.to_string()))?;
        Ok(Arc::new(Self {
            webpki,
            trust,
            trusted,
            is_lenient,
        }))
    }
}

/// Fails if a handshake is signed with an algorithm that isn't among these.
fn check_scheme(schemes: Option<&[SignatureScheme]>, own: SignatureScheme) -> Result<(), Error> {
    match schemes {
        Some(schemes) if !schemes.contains(&own) => {
            Err(PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme.into())
        }
        _ => Ok(()),
    }
}

/// Those of the algorithms that are among these.
fn limit(mut all: Vec<SignatureScheme>, own: Option<&[SignatureScheme]>) -> Vec<SignatureScheme> {
    if let Some(own) = own {
        all.retain(|scheme| own.contains(scheme));
    }
    all
}

/// A key that signs only with some algorithms.
#[derive(Debug)]
struct LimitedKey {
    key: Arc<dyn SigningKey>,
    schemes: Vec<SignatureScheme>,
}

impl SigningKey for LimitedKey {
    fn choose_scheme(&self, offered: &[SignatureScheme]) -> Option<Box<dyn Signer>> {
        self.key
            .choose_scheme(&limit(offered.to_vec(), Some(&self.schemes)))
    }

    fn algorithm(&self) -> SignatureAlgorithm {
        self.key.algorithm()
    }
}

/// Certificates with their key, which signs only with these algorithms if there are any.
fn certified(
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
    schemes: Option<&[SignatureScheme]>,
) -> Result<CertifiedKey, Error> {
    let mut identity = CertifiedKey::from_der(chain, key, &provider())?;
    if let Some(schemes) = schemes {
        identity.key = Arc::new(LimitedKey {
            key: identity.key,
            schemes: schemes.to_vec(),
        });
    }
    Ok(identity)
}

/// The certificates that `NODE_EXTRA_CA_CERTS` adds.
fn extra_authorities() -> Vec<CertificateDer<'static>> {
    std::env::var_os("NODE_EXTRA_CA_CERTS")
        .and_then(|path| CertificateDer::pem_file_iter(path).ok())
        .map(|certificates| certificates.flatten().collect())
        .unwrap_or_default()
}

/// The encoded names of a certificate's issuer and of its subject.
fn names<'a>(certificate: &'a CertificateDer<'_>) -> Option<(&'a [u8], &'a [u8])> {
    /// The first element of a DER sequence: its tag, its content, and what follows it.
    fn next(der: &[u8]) -> Option<(u8, &[u8], &[u8])> {
        let (&tag, &first) = (der.first()?, der.get(1)?);
        let (start, length) = if first < 0x80 {
            (2, usize::from(first))
        } else {
            let count = usize::from(first & 0x7f);
            let digits = der.get(2..2 + count).filter(|_| count <= 4)?;
            let length = digits
                .iter()
                .fold(0, |sum, &it| (sum << 8) | usize::from(it));
            (2 + count, length)
        };
        let end = start.checked_add(length)?;
        Some((tag, der.get(start..end)?, &der[end..]))
    }
    let (_, certificate, _) = next(certificate)?;
    let (_, body, _) = next(certificate)?;
    let (tag, _, rest) = next(body)?;
    // The version comes first unless it's the oldest.
    let after_serial = if tag == 0xa0 { next(rest)?.2 } else { rest };
    let (.., after_algorithm) = next(after_serial)?;
    let (_, issuer, after_issuer) = next(after_algorithm)?;
    let (.., after_validity) = next(after_issuer)?;
    let (_, subject, _) = next(after_validity)?;
    Some((issuer, subject))
}

/// Whether a certificate names itself as its issuer.
fn is_own_issuer(certificate: &CertificateDer<'_>) -> bool {
    names(certificate).is_some_and(|(issuer, subject)| issuer == subject)
}

/// Adds the issuers to a certificate that comes without any, as OpenSSL does, if they are among
/// the authorities of the program or, without those, the user's.
fn complete(
    chain: &mut Vec<CertificateDer<'static>>,
    own: Option<&[CertificateDer<'static>]>,
    more: &[CertificateDer<'static>],
) {
    if chain.len() != 1 {
        return;
    }
    let extra = own.is_none().then(extra_authorities);
    let known = own.or(extra.as_deref()).unwrap_or_default();
    while let Some(last) = chain.last().filter(|it| !is_own_issuer(it)) {
        let issuer = names(last).and_then(|(issuer, _)| {
            let mut known = known.iter().chain(more);
            known.find(|it| names(it).is_some_and(|(_, subject)| subject == issuer))
        });
        match issuer {
            Some(issuer) if !chain.contains(issuer) => chain.push(issuer.clone()),
            _ => break,
        }
    }
}

/// What OpenSSL says of a chain that leads to nobody known.
fn unknown_issuer(chain: &[CertificateDer<'_>]) -> (&'static str, &'static str) {
    match chain {
        [] | [_] => (
            "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
            "unable to verify the first certificate",
        ),
        [.., last] if is_own_issuer(last) => (
            "SELF_SIGNED_CERT_IN_CHAIN",
            "self-signed certificate in certificate chain",
        ),
        _ => (
            "UNABLE_TO_GET_ISSUER_CERT_LOCALLY",
            "unable to get local issuer certificate",
        ),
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
        if result.as_ref().is_err_and(is_authority)
            && self.trusted.contains(certificate)
            && self.trust.revoked.is_empty()
        {
            result = ParsedCertificate::try_from(certificate)
                .and_then(|certificate| verify_server_name(&certificate, name))
                .map(|()| ServerCertVerified::assertion());
        }
        // webpki looks at the name last, once everything else is right.
        if !self.trust.checks_name && result.as_ref().is_err_and(is_mismatch) {
            result = Ok(ServerCertVerified::assertion());
        }
        if !self.is_lenient {
            return result;
        }
        VERDICT.set(Some(result.map(|_| ())));
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        check_scheme(self.trust.schemes.as_deref(), signed.scheme)?;
        self.webpki
            .verify_tls12_signature(message, certificate, signed)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        check_scheme(self.trust.schemes.as_deref(), signed.scheme)?;
        self.webpki
            .verify_tls13_signature(message, certificate, signed)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        let all = self.webpki.supported_verify_schemes();
        limit(all, self.trust.schemes.as_deref())
    }
}

/// Whether a certificate is right but another host's.
fn is_mismatch(error: &Error) -> bool {
    matches!(
        error,
        Error::InvalidCertificate(
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. }
        )
    )
}

/// Whether webpki refused a server's certificate because it's an authority's.
fn is_authority(error: &Error) -> bool {
    matches!(
        error,
        Error::InvalidCertificate(CertificateError::Other(OtherError(error)))
            if error.to_string().contains("CaUsedAsEndEntity")
    )
}

fn configure(
    provider: Arc<CryptoProvider>,
    verifier: Arc<dyn ServerCertVerifier>,
    versions: &[&'static SupportedProtocolVersion],
    protocols: Vec<Vec<u8>>,
    resolver: Option<Arc<dyn ResolvesClientCert>>,
) -> Result<ClientConfig, Error> {
    let builder = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(versions)?
        .dangerous()
        .with_custom_certificate_verifier(verifier);
    let mut config = match resolver {
        Some(resolver) => builder.with_client_cert_resolver(resolver),
        None => builder.with_no_client_auth(),
    };
    config.alpn_protocols = protocols;
    Ok(config)
}

/// The configuration of `fetch`.
fn default_config() -> Result<Arc<ClientConfig>, Error> {
    thread_local!(static CONFIG: OnceCell<Result<Arc<ClientConfig>, Error>> = const { OnceCell::new() });
    CONFIG.with(|config| {
        config
            .get_or_init(|| {
                let trust = Trust {
                    authorities: None,
                    more: Vec::new(),
                    revoked: Vec::new(),
                    schemes: None,
                    checks_name: true,
                };
                let config = configure(
                    provider(),
                    Verifier::new(trust, false)?,
                    &[&TLS13, &TLS12],
                    vec![b"http/1.1".to_vec()],
                    None,
                )?;
                Ok(Arc::new(config))
            })
            .clone()
    })
}

/// `client(host)`: a function for one connection to a host. It takes what arrived from the
/// socket and what the program sends, data and encodings in turn, each of them or `undefined`,
/// and returns what to send to the socket, what the program gets, whether the connection is
/// secure by now, the code and the message of a problem, and whether the other side sends nothing
/// more. The name of the session follows if it became possible to resume it, or `undefined`. When the
/// connection becomes secure, the version of TLS, the chosen protocol, the code of
/// what is wrong with the other side's certificate if that didn't end the handshake, the name that a
/// client asked for, and the message of that code follow. The third argument is whether the program sends nothing more.
pub fn client(call: &Call<'_>) -> Completion {
    let host = crate::text(call, 0)?.to_string();
    let connection = connect(&host, default_config());
    let session = Session::new(host, connection);
    Ok(exchange(session, false, |_| None))
}

/// A connection and what its functions need to know of it.
struct Session {
    host: String,
    connection: RefCell<Result<Connection, Error>>,
    /// The certificates that this side has.
    own: RefCell<Vec<CertificateDer<'static>>>,
    /// What is wrong with a server's certificate if that doesn't end the handshake.
    problem: RefCell<Option<Error>>,
    /// Where the sessions go that a client can resume.
    store: Option<Arc<sessions::Store>>,
}

impl Session {
    fn new(host: String, connection: Result<Connection, Error>) -> Rc<Self> {
        Rc::new(Self {
            host,
            connection: RefCell::new(connection),
            own: RefCell::default(),
            problem: RefCell::default(),
            store: None,
        })
    }
}

fn connect(host: &str, config: Result<Arc<ClientConfig>, Error>) -> Result<Connection, Error> {
    let name = ServerName::try_from(host.to_owned())
        .map_err(|_| Error::General(format!("Invalid server name: {host}")))?;
    Ok(ClientConnection::new(config?, name)?.into())
}

/// `client_socket(host, authorities, protocols, certificates, key, hasTls12, hasTls13, checksName,
/// suites, sendsName, revoked, schemes, groups, more, session)`, for `node:tls`: like [`client`], but a
/// problem with the server's certificate doesn't end the handshake. The authorities to trust, `more`
/// that are trusted besides those or the usual ones, the lists of revoked certificates, the
/// certificates and the key are PEM or `undefined`. So can the names of cipher suites be, and the
/// numbers of signature algorithms and of groups for exchanging keys. Returns that function and the
/// one of [`about`], or the code and the message of a problem with the arguments. `sendsName` is
/// whether the server learns which host is meant, and `session` the name of one to resume.
pub fn client_socket(call: &Call<'_>) -> Completion {
    let host = crate::text(call, 0)?.to_string();
    let own = pem(call, 1)?.map(|pem| certificates(&pem));
    if own.as_ref().is_some_and(Vec::is_empty) {
        return Ok(no_pem());
    }
    let trust = Trust {
        authorities: own,
        more: certificates(&pem(call, 13)?.unwrap_or_default()),
        revoked: revoked(&pem(call, 10)?.unwrap_or_default()),
        schemes: numbers(&call.argument(11))?,
        checks_name: js::to_boolean(&call.argument(7)),
    };
    let mut shown = Vec::new();
    let mut identity = None;
    if let (Some(chain), Some(key)) = (pem(call, 3)?, pem(call, 4)?) {
        shown = certificates(&chain);
        complete(&mut shown, trust.authorities.as_deref(), &trust.more);
        let Some(key) = private_key(&key).filter(|_| !shown.is_empty()) else {
            return Ok(no_pem());
        };
        match certified(shown.clone(), key, trust.schemes.as_deref()) {
            Ok(own) => identity = Some(own),
            Err(error) => return Ok(mismatched(&error)),
        }
    }
    let protocols = protocols(&call.argument(2))?;
    let versions = versions(&call.argument(5), &call.argument(6));
    let provider = provider_with(&call.argument(8), &call.argument(12))?;
    let old = js::with_bytes(&call.argument(14), |name| {
        sessions::find(name, &trust, &shown)
    });
    let old = old.flatten();
    let configured = || {
        let common = match &old {
            Some(old) => old.common.clone(),
            None => sessions::Common {
                verifier: Verifier::new(trust.clone(), true)?,
                resolver: match identity {
                    Some(identity) => Arc::new(SingleCertAndKey::from(identity)),
                    None => Arc::new(NoIdentity),
                },
                trust,
                shown: shown.clone(),
            },
        };
        let (verifier, resolver) = (common.verifier.clone(), common.resolver.clone());
        let mut config = configure(provider, verifier, &versions, protocols, Some(resolver))?;
        let store = sessions::Store::new(common, old.as_deref());
        config.resumption = Resumption::store(store.clone());
        config.enable_sni = js::to_boolean(&call.argument(9));
        Ok((config, store))
    };
    match configured() {
        Ok((config, store)) => {
            let connection = connect(&host, Ok(Arc::new(config)));
            let problem = old.as_ref().and_then(|old| old.problem.clone());
            let session = Rc::new(Session {
                host,
                connection: RefCell::new(connection),
                own: RefCell::new(shown),
                problem: RefCell::new(problem),
                store: Some(store),
            });
            Ok(functions(&session, false, |_| None))
        }
        Err(error) => Ok(mismatched(&error)),
    }
}

/// A client that has no certificate.
#[derive(Debug)]
struct NoIdentity;

impl ResolvesClientCert for NoIdentity {
    fn resolve(
        &self,
        _root_hint_subjects: &[&[u8]],
        _schemes: &[SignatureScheme],
    ) -> Option<Arc<CertifiedKey>> {
        None
    }

    fn has_certs(&self) -> bool {
        false
    }
}

/// PEM in an argument, unless it's `undefined`.
fn pem(call: &Call<'_>, index: usize) -> Completion<Option<String>> {
    if call.argument(index).is_undefined() {
        return Ok(None);
    }
    Ok(Some(crate::text(call, index)?.to_string()))
}

fn private_key(pem: &str) -> Option<PrivateKeyDer<'static>> {
    PrivateKeyDer::from_pem_slice(pem.as_bytes()).ok()
}

/// Lists of revoked certificates.
fn revoked(pem: &str) -> Vec<CertificateRevocationListDer<'static>> {
    CertificateRevocationListDer::pem_slice_iter(pem.as_bytes())
        .flatten()
        .collect()
}

/// `check(identities, authorities, revoked)`: the code and the message of what is wrong with certificates and
/// keys, as [`server_context`] takes them, or `undefined`.
pub fn check(call: &Call<'_>) -> Completion {
    if let Err(failure) = server::identities(&call.argument(0), &server::Extras::default())? {
        return Ok(failure);
    }
    let authorities = &call.argument(1);
    if !authorities.is_undefined() && certificates(&crate::text(call, 1)?.to_string()).is_empty() {
        return Ok(no_pem());
    }
    if let Some(pem) = pem(call, 2)? {
        let lists = revoked(&pem);
        // Building a verifier reads them.
        let verifier = WebPkiServerVerifier::builder_with_provider(any_root(), provider())
            .with_crls(lists.iter().cloned())
            .build();
        if lists.is_empty() || verifier.is_err() {
            return Ok(failure(
                "ERR_CRYPTO_OPERATION_FAILED",
                "Failed to parse CRL",
            ));
        }
    }
    Ok(Value::Undefined)
}

fn any_root() -> Arc<RootCertStore> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().take(1).cloned());
    Arc::new(roots)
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
    let message = match error {
        Error::InconsistentKeys(_) => {
            "error:05800074:x509 certificate routines::key values mismatch".to_owned()
        }
        error => error.to_string(),
    };
    failure("ERR_OSSL_X509_KEY_VALUES_MISMATCH", &message)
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

/// The two functions of a connection, see [`exchange`] and [`about`].
fn functions(
    session: &Rc<Session>,
    refuses: bool,
    judge: impl Fn(&Connection) -> Option<Error> + 'static,
) -> Value {
    let exchange = exchange(session.clone(), refuses, judge);
    js::create_array_from_list([exchange, about(session.clone())]).into()
}

/// The function that tells more of a connection: the certificates of the other side and of this
/// one, the cipher suite, the group of the key exchange, and whether it resumed an earlier one. With
/// a length, a label and maybe a context, it returns key material of the connection instead, or
/// `undefined` if there is none.
fn about(session: Rc<Session>) -> Value {
    js::native_closure("about", move |call| {
        let mut connection = session.connection.borrow_mut();
        let Ok(connection) = &mut *connection else {
            return Ok(Value::Undefined);
        };
        if !call.argument(0).is_undefined() {
            let length = crate::size(call, 0, 0)?;
            let label = crate::text(call, 1)?.to_string();
            let context = js::with_bytes(&call.argument(2), <[u8]>::to_vec);
            let output = vec![0; length];
            let material =
                connection.export_keying_material(output, label.as_bytes(), context.as_deref());
            return Ok(material.map_or(Value::Undefined, buffer::create));
        }
        let list = |chain: &[CertificateDer<'_>]| -> Value {
            let chain = chain.iter().map(|it| buffer::create(it.to_vec()));
            js::create_array_from_list(chain).into()
        };
        let suite = connection.negotiated_cipher_suite().map(suite_name);
        let group = connection.negotiated_key_exchange_group();
        let group = group.and_then(|group| group.name().as_str());
        Ok(js::create_array_from_list([
            list(connection.peer_certificates().unwrap_or_default()),
            list(&session.own.borrow()),
            suite.map_or(Value::Undefined, |suite| suite.as_str().into()),
            group.map_or(Value::Undefined, Value::from),
            (connection.handshake_kind() == Some(HandshakeKind::Resumed)).into(),
        ])
        .into())
    })
}

/// The function of a connection, see [`client`]. `judge` says what is wrong with the certificate of
/// the other side after a handshake that ignored it. If that `refuses` the connection, the program
/// gets nothing of what arrived.
fn exchange(
    session: Rc<Session>,
    refuses: bool,
    judge: impl Fn(&Connection) -> Option<Error> + 'static,
) -> Value {
    let is_refused = Cell::new(false);
    js::native_closure("exchange", move |call| {
        let host = &session.host;
        let mut connection = session.connection.borrow_mut();
        let connection = match &mut *connection {
            Ok(connection) => connection,
            Err(error) => {
                let (code, message) = problem(error, host, &[]);
                return Ok(js::create_array_from_list([
                    Value::Undefined,
                    Value::Undefined,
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
        if let Some(verdict) = VERDICT.take() {
            session.problem.replace(verdict.err());
        }
        let resumable = session.store.as_ref().and_then(|store| {
            let name = store.take_new(session.problem.borrow().as_ref())?;
            Some(buffer::create(name.to_vec()))
        });
        if let Some(shown) = server::take_shown() {
            session.own.replace(shown);
        }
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
            let verdict = judge(connection).or_else(|| session.problem.borrow().clone());
            is_refused.set(refuses && verdict.is_some());
            let name = match &*connection {
                Connection::Server(connection) => connection.server_name(),
                Connection::Client(_) => None,
            };
            let chain = connection.peer_certificates().unwrap_or_default();
            let (code, message) = verdict
                .map(|error| match error {
                    Error::NoCertificatesPresented => ("UNABLE_TO_GET_ISSUER_CERT", String::new()),
                    error => problem(&error, host, chain),
                })
                .unzip();
            details.extend([
                version.map_or(Value::Undefined, Value::from),
                protocol.map_or(Value::Undefined, |protocol| (&*protocol).into()),
                code.map_or(Value::Undefined, Value::from),
                name.map_or(Value::Undefined, Value::from),
                message.map_or(Value::Undefined, |message| message.as_str().into()),
            ]);
        }
        if is_refused.get() {
            plain.clear();
        }
        let (code, message) = received
            .err()
            .map(|error| problem(&error, host, &[]))
            .unzip();
        let mut result = vec![
            bytes(output),
            bytes(plain),
            is_secure.into(),
            code.map_or(Value::Undefined, Value::from),
            message.map_or(Value::Undefined, |message| message.as_str().into()),
            has_ended.into(),
            resumable.unwrap_or(Value::Undefined),
        ];
        result.append(&mut details);
        Ok(js::create_array_from_list(result).into())
    })
}

/// Bytes, or `undefined` if there are none.
fn bytes(bytes: Vec<u8>) -> Value {
    if bytes.is_empty() {
        Value::Undefined
    } else {
        js::create_uint8_array(bytes).into()
    }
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

/// The code and the message that Node has for a problem, as far as it has one. `chain` are the
/// certificates that it's about.
fn problem(error: &Error, host: &str, chain: &[CertificateDer<'_>]) -> (&'static str, String) {
    let (code, message) = match error {
        Error::InvalidCertificate(error) => match error {
            CertificateError::Expired | CertificateError::ExpiredContext { .. } => {
                ("CERT_HAS_EXPIRED", "certificate has expired")
            }
            CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. } => {
                ("CERT_NOT_YET_VALID", "certificate is not yet valid")
            }
            CertificateError::UnknownRevocationStatus => {
                ("UNABLE_TO_GET_CRL", "unable to get certificate CRL")
            }
            CertificateError::ExpiredRevocationList
            | CertificateError::ExpiredRevocationListContext { .. } => {
                ("CRL_HAS_EXPIRED", "CRL has expired")
            }
            CertificateError::Revoked => ("CERT_REVOKED", "certificate revoked"),
            CertificateError::UnknownIssuer => unknown_issuer(chain),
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
            "ERR_SSL_SSL/TLS_ALERT_HANDSHAKE_FAILURE",
            "ssl/tls alert handshake failure",
        ),
        Error::AlertReceived(AlertDescription::ProtocolVersion) => (
            "ERR_SSL_TLSV1_ALERT_PROTOCOL_VERSION",
            "tlsv1 alert protocol version",
        ),
        Error::AlertReceived(AlertDescription::CertificateRequired) => (
            "ERR_SSL_TLSV13_ALERT_CERTIFICATE_REQUIRED",
            "tlsv13 alert certificate required",
        ),
        Error::AlertReceived(AlertDescription::NoApplicationProtocol) => (
            "ERR_SSL_TLSV1_ALERT_NO_APPLICATION_PROTOCOL",
            "tlsv1 alert no application protocol",
        ),
        Error::PeerIncompatible(PeerIncompatible::NoCipherSuitesInCommon) => {
            ("ERR_SSL_NO_SHARED_CIPHER", "no shared cipher")
        }
        Error::PeerIncompatible(PeerIncompatible::NoKxGroupsInCommon) => {
            ("ERR_SSL_NO_SUITABLE_KEY_SHARE", "no suitable key share")
        }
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
