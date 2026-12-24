//! Sessions that a client keeps to resume them on another connection.
//!
//! rustls doesn't write sessions down, so what a program gets of one is a random name for what is
//! kept here, for all threads. A session is only used for a connection that trusts the same and
//! shows the same certificate as the one that it comes from.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError},
};

use rustls::{
    Error, NamedGroup,
    client::{
        ClientSessionStore, ResolvesClientCert, Tls12ClientSessionValue, Tls13ClientSessionValue,
        danger::ServerCertVerifier,
    },
    pki_types::{CertificateDer, ServerName},
};

use super::Trust;

/// How many sessions are kept. The oldest go first.
const MOST: usize = 1024;
/// How many tickets of one connection are kept. Each is for one use.
const MOST_TICKETS: usize = 8;

/// The name that a program has for a session.
pub(super) type Name = [u8; 32];

/// What two connections need to have in common, so that one can resume the other's session.
#[derive(Debug, Clone)]
pub(super) struct Common {
    pub(super) trust: Trust,
    pub(super) shown: Vec<CertificateDer<'static>>,
    pub(super) verifier: Arc<dyn ServerCertVerifier>,
    pub(super) resolver: Arc<dyn ResolvesClientCert>,
}

/// A session of an earlier connection.
#[derive(Debug)]
pub(super) struct Kept {
    pub(super) common: Common,
    /// What was wrong with the server's certificate.
    pub(super) problem: Option<Error>,
    tickets: Arc<Tickets>,
}

#[derive(Default)]
struct Sessions {
    all: HashMap<Name, Arc<Kept>>,
    names: VecDeque<Name>,
}

static SESSIONS: LazyLock<Mutex<Sessions>> = LazyLock::new(Mutex::default);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The session with a name, if a connection that trusts and shows this can resume it.
pub(super) fn find(name: &[u8], trust: &Trust, shown: &[CertificateDer<'_>]) -> Option<Arc<Kept>> {
    let kept = lock(&SESSIONS).all.get(name)?.clone();
    (kept.common.trust == *trust && kept.common.shown == shown).then_some(kept)
}

/// The tickets that servers gave for one session.
#[derive(Debug, Default)]
struct Tickets {
    tls12: Mutex<Option<(ServerName<'static>, Tls12ClientSessionValue)>>,
    tls13: Mutex<VecDeque<(ServerName<'static>, Tls13ClientSessionValue)>>,
}

/// Where rustls gets the tickets for a connection, and where it puts the new ones.
#[derive(Debug)]
pub(super) struct Store {
    old: Option<Arc<Tickets>>,
    own: Arc<Tickets>,
    has_new: Mutex<bool>,
    common: Common,
    name: Mutex<Option<Name>>,
}

impl Store {
    pub(super) fn new(common: Common, old: Option<&Kept>) -> Arc<Self> {
        Arc::new(Self {
            old: old.map(|kept| kept.tickets.clone()),
            own: Arc::default(),
            has_new: Mutex::default(),
            common,
            name: Mutex::default(),
        })
    }

    /// The name of the connection's session, if the server gave tickets for it since the last call.
    /// `problem` is what was wrong with its certificate.
    pub(super) fn take_new(&self, problem: Option<&Error>) -> Option<Name> {
        if !std::mem::take(&mut *lock(&self.has_new)) {
            return None;
        }
        let mut own = lock(&self.name);
        if own.is_none() {
            let mut name = Name::default();
            getrandom::fill(&mut name).ok()?;
            let kept = Kept {
                common: self.common.clone(),
                problem: problem.cloned(),
                tickets: self.own.clone(),
            };
            let mut sessions = lock(&SESSIONS);
            if sessions.names.len() == MOST
                && let Some(oldest) = sessions.names.pop_front()
            {
                sessions.all.remove(&oldest);
            }
            sessions.names.push_back(name);
            sessions.all.insert(name, Arc::new(kept));
            *own = Some(name);
        }
        *own
    }
}

impl ClientSessionStore for Store {
    fn set_kx_hint(&self, _server_name: ServerName<'static>, _group: NamedGroup) {}

    fn kx_hint(&self, _server_name: &ServerName<'_>) -> Option<NamedGroup> {
        None
    }

    fn set_tls12_session(&self, server_name: ServerName<'static>, value: Tls12ClientSessionValue) {
        *lock(&self.own.tls12) = Some((server_name, value));
        *lock(&self.has_new) = true;
    }

    fn tls12_session(&self, server_name: &ServerName<'_>) -> Option<Tls12ClientSessionValue> {
        let session = lock(&self.old.as_ref()?.tls12);
        let (_, value) = session.as_ref().filter(|(name, _)| name == server_name)?;
        Some(value.clone())
    }

    fn remove_tls12_session(&self, _server_name: &ServerName<'static>) {
        if let Some(old) = &self.old {
            lock(&old.tls12).take();
        }
    }

    fn insert_tls13_ticket(
        &self,
        server_name: ServerName<'static>,
        value: Tls13ClientSessionValue,
    ) {
        let mut tickets = lock(&self.own.tls13);
        if tickets.len() == MOST_TICKETS {
            tickets.pop_front();
        }
        tickets.push_back((server_name, value));
        *lock(&self.has_new) = true;
    }

    fn take_tls13_ticket(
        &self,
        server_name: &ServerName<'static>,
    ) -> Option<Tls13ClientSessionValue> {
        let mut tickets = lock(&self.old.as_ref()?.tls13);
        let index = tickets.iter().rposition(|(name, _)| name == server_name)?;
        tickets.remove(index).map(|(_, value)| value)
    }
}
