//! The servers that the first process of a `node:cluster` has for the others.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

use trioxide_ecma::{self as js, Call, Completion, Object, Value};

use super::{primary, send};
use crate::{
    access::{call, get, is, put},
    common::{closure, object, process},
    net::{self, At},
    optional, path,
};

/// How the workers get what arrives.
enum Kind {
    /// This process listens itself, and gives each connection to the next worker that's free.
    RoundRobin {
        server: Value,
        free: RefCell<VecDeque<u32>>,
        waiting: RefCell<VecDeque<Value>>,
    },
    /// They have the socket itself, or this number of an error.
    Shared(Result<Value, Value>),
}

struct Server {
    /// Its number, by which functions find it.
    id: u32,
    key: String,
    kind: Kind,
    data: RefCell<Value>,
    /// The workers that use it, with their numbers.
    workers: RefCell<Vec<(u32, Value)>>,
}

thread_local! {
    static LAST_ID: Cell<u32> = const { Cell::new(0) };
    /// All that are open.
    static OPEN: RefCell<Vec<Rc<Server>>> = const { RefCell::new(Vec::new()) };
    /// Those that the workers find by their keys.
    static KNOWN: RefCell<Vec<Rc<Server>>> = const { RefCell::new(Vec::new()) };
}

fn known(key: &str) -> Option<Rc<Server>> {
    KNOWN.with_borrow(|known| known.iter().find(|own| own.key == key).cloned())
}

fn forget(key: &str) {
    KNOWN.with_borrow_mut(|known| known.retain(|own| own.key != key));
}

fn remember(server: &Rc<Server>) {
    forget(&server.key);
    KNOWN.with_borrow_mut(|known| known.push(server.clone()));
}

fn numbered(id: &Value) -> Completion<Option<Rc<Server>>> {
    let id = js::to_uint32(id)?;
    Ok(OPEN.with_borrow(|open| open.iter().find(|own| own.id == id).cloned()))
}

fn id_of(worker: &Value) -> Completion<u32> {
    js::to_uint32(&get!(worker, "id"))
}

impl Server {
    fn has(&self, worker: u32) -> bool {
        self.workers.borrow().iter().any(|(own, _)| *own == worker)
    }

    /// Returns whether that was the last worker, and closes the server then.
    fn remove(&self, worker: u32) -> Completion<bool> {
        if !self.has(worker) {
            return Ok(false);
        }
        self.workers.borrow_mut().retain(|(own, _)| *own != worker);
        if let Kind::RoundRobin { free, .. } = &self.kind {
            free.borrow_mut().retain(|own| *own != worker);
        }
        if !self.workers.borrow().is_empty() {
            return Ok(false);
        }
        OPEN.with_borrow_mut(|open| open.retain(|own| own.id != self.id));
        match &self.kind {
            Kind::RoundRobin {
                server, waiting, ..
            } => {
                for connection in waiting.take() {
                    call!(&connection, "close");
                }
                call!(server, "close");
            }
            Kind::Shared(Ok(own)) => {
                call!(own, "close");
            }
            Kind::Shared(Err(_)) => {}
        }
        Ok(true)
    }

    /// Gives a connection to a worker that's free, or has it wait for one.
    fn distribute(&self, connection: Value) -> Completion<()> {
        let Kind::RoundRobin { free, waiting, .. } = &self.kind else {
            return Ok(());
        };
        waiting.borrow_mut().push_back(connection);
        let next = free.borrow_mut().pop_front();
        next.map_or(Ok(()), |worker| self.hand_off(worker))
    }

    /// Gives a worker the next connection that waits, or remembers that it's free.
    fn hand_off(&self, id: u32) -> Completion<()> {
        let Kind::RoundRobin { free, waiting, .. } = &self.kind else {
            return Ok(());
        };
        let worker = {
            let workers = self.workers.borrow();
            let found = workers.iter().find(|(own, _)| *own == id);
            found.map(|(_, worker)| worker.clone())
        };
        let Some(worker) = worker else {
            return Ok(());
        };
        let next = waiting.borrow_mut().pop_front();
        let Some(connection) = next else {
            let mut free = free.borrow_mut();
            free.retain(|own| *own != id);
            free.push_back(id);
            return Ok(());
        };
        let message = object([("act", "newconn".into()), ("key", self.key.as_str().into())]);
        let answered = closure("", [&self.id.into(), &id.into(), &connection], |call| {
            let [server, worker, connection] = call.values();
            let server = numbered(server)?;
            if is!(call.borrowed(0), "accepted") {
                call!(connection, "close");
            } else if let Some(server) = &server {
                server.distribute(connection.clone())?;
            } else {
                call!(connection, "close");
            }
            if let Some(server) = server {
                server.hand_off(js::to_uint32(worker)?)?;
            }
            Ok(Value::Undefined)
        });
        send(&get!(&worker, "process"), &message, connection, answered)?;
        Ok(())
    }
}

/// Where a worker wants to listen.
struct Wanted {
    address: Value,
    port: f64,
    /// 1 if it's only for IPv6.
    flags: i32,
    /// Whether it's for UDP.
    is_packet: bool,
}

fn listen(wanted: &Wanted, message: &Value, id: u32) -> Completion<Kind> {
    let server = js::evaluate_new(&net::server()?.into(), &[], "Server")?;
    let accept = closure("", [&id.into()], |call| {
        let [server] = call.values();
        let connection = net::pass_on(call.borrowed(0))?;
        match numbered(server)? {
            Some(server) => server.distribute(connection)?,
            None => {
                call!(&connection, "close");
            }
        }
        Ok(Value::Undefined)
    });
    net::accept_by(&server, accept)?;
    let fd = get!(message, "fd");
    let options = Object::new().into();
    put!(&options, "backlog", get!(message, "backlog"));
    if matches!(&fd, Value::Number(fd) if fd.get() >= 0.0) {
        put!(&options, "fd", fd);
    } else if wanted.port >= 0.0 {
        put!(&options, "port", wanted.port);
        put!(&options, "host", wanted.address.clone());
        put!(&options, "ipv6Only", wanted.flags & 1 != 0);
    } else {
        put!(&options, "path", wanted.address.clone());
        put!(&options, "readableAll", get!(message, "readableAll"));
        put!(&options, "writableAll", get!(message, "writableAll"));
    }
    call!(&server, "listen", options);
    Ok(Kind::RoundRobin {
        server,
        free: RefCell::default(),
        waiting: RefCell::default(),
    })
}

fn open(wanted: &Wanted, message: &Value) -> Completion<Kind> {
    let fd = get!(message, "fd");
    let own = if matches!(&fd, Value::Number(fd) if fd.get() >= 0.0) {
        net::hold_descriptor(&fd, wanted.is_packet)?
    } else if wanted.is_packet {
        let datagrams = optional::part(&js::text!("dgram"));
        let address = wanted.address.clone();
        let own = call!(&datagrams, "bind", address, wanted.port, wanted.flags);
        if js::is_array(&own)? {
            Err(own)
        } else {
            Ok(own)
        }
    } else {
        let address = match &wanted.address {
            address if address.is_nullish() => None,
            address => Some(js::to_string(address)?.to_string()),
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "it's a port"
        )]
        let place = if wanted.port < 0.0 {
            let all = [get!(message, "readableAll"), get!(message, "writableAll")];
            At::Path(address.as_deref().unwrap_or_default(), all)
        } else {
            At::Port(address.as_deref(), wanted.port as u16)
        };
        net::bind(place, wanted.flags & 1 != 0)?
    };
    Ok(Kind::Shared(match own {
        Ok(own) => Ok(own),
        Err(failure) => Err(js::get_element_at(&failure, 1)?),
    }))
}

/// Finds the server that a worker asks for, or makes it, and answers.
pub(super) fn find(worker: &Value, message: &Value) -> Completion<()> {
    let mut address = get!(message, "address");
    let (kind, port) = (get!(message, "addressType"), get!(message, "port"));
    let index = if js::is_strictly_equal(&port, 0.0) {
        format!(":{}", js::to_string(&get!(message, "index"))?)
    } else {
        String::new()
    };
    let shown = |value: &Value| js::to_string(value);
    let key = format!(
        "{}:{}:{}:{}{index}",
        shown(&address)?,
        shown(&port)?,
        shown(&kind)?,
        shown(&get!(message, "fd"))?
    );
    let id = id_of(worker)?;
    let known = known(&key);
    let is_new = known.is_none();
    let server = if let Some(server) = known.filter(|known| !known.has(id)) {
        server
    } else {
        let port = js::to_number(&port)?;
        // The paths of Unix sockets have to be short.
        if port < 0.0
            && let Value::String(long) = &address
        {
            let directory = call!(&process()?, "cwd");
            let short = path::relative(&directory, &address)?;
            if short.len() <= long.len() {
                address = short.into();
            }
        }
        let wanted = Wanted {
            address,
            port,
            flags: js::to_int32(&get!(message, "flags"))?,
            is_packet: js::is_text(&kind, "udp4") || js::is_text(&kind, "udp6"),
        };
        let own_id = LAST_ID.get() + 1;
        LAST_ID.set(own_id);
        let is_shared = wanted.is_packet || !primary::is_round_robin()?;
        let kind = if is_shared {
            open(&wanted, message)?
        } else {
            listen(&wanted, message, own_id)?
        };
        let server = Rc::new(Server {
            id: own_id,
            key,
            kind,
            data: RefCell::default(),
            workers: RefCell::default(),
        });
        OPEN.with_borrow_mut(|open| open.push(server.clone()));
        if is_new {
            remember(&server);
        }
        server
    };
    if !js::to_boolean(&server.data.borrow()) {
        server.data.replace(get!(message, "data"));
    }
    server.workers.borrow_mut().push((id, worker.clone()));
    let query = Value::from(object([
        ("worker", worker.clone()),
        ("server", server.id.into()),
        ("isNew", is_new.into()),
        ("seq", get!(message, "seq")),
    ]));
    match &server.kind {
        Kind::Shared(Ok(own)) => answer(&query, &server, 0.into(), Value::Undefined, own.clone()),
        Kind::Shared(Err(number)) => answer(
            &query,
            &server,
            number.clone(),
            Value::Undefined,
            Value::Undefined,
        ),
        Kind::RoundRobin { server: own, .. } => {
            if is!(own, "listening") {
                return on_listening(&query, &server, own);
            }
            let done = closure("", [&query], |call| {
                let [query] = call.values();
                if let Some(server) = numbered(&get!(query, "server"))? {
                    on_listening(query, &server, call.this)?;
                }
                Ok(Value::Undefined)
            });
            call!(own, "once", "listening", done);
            call!(own, "once", "error", closure("", [&query], on_error));
            Ok(())
        }
    }
}

fn on_error(call: &Call<'_>) -> Completion {
    let [query] = call.values();
    if let Some(server) = numbered(&get!(query, "server"))? {
        let number = get!(call.borrowed(0), "errno");
        answer(query, &server, number, Value::Undefined, Value::Undefined)?;
    }
    Ok(Value::Undefined)
}

fn on_listening(query: &Value, server: &Rc<Server>, own: &Value) -> Completion<()> {
    let name = call!(own, "address");
    let name = if name.as_object().is_some() {
        name
    } else {
        Value::Undefined
    };
    answer(query, server, Value::Null, name, Value::Null)?;
    server.hand_off(id_of(&get!(query, "worker"))?)
}

/// Tells a worker about the server that it asked for: the number of an error, the address or a
/// socket.
fn answer(
    query: &Value,
    server: &Rc<Server>,
    number: Value,
    name: Value,
    handle: Value,
) -> Completion<()> {
    let is_failed = js::to_boolean(&number);
    if !is_failed {
        remember(server);
    }
    let data = known(&server.key).map(|own| own.data.borrow().clone());
    if is_failed && is!(query, "isNew") {
        forget(&server.key);
    }
    let message = object([
        ("errno", number),
        ("key", server.key.as_str().into()),
        ("ack", get!(query, "seq")),
        ("data", data.unwrap_or_default()),
    ]);
    if !name.is_undefined() {
        message.define_value("sockname", name, js::Attributes::ALL);
    }
    primary::tell(&get!(query, "worker"), &message, handle)?;
    Ok(())
}

/// A worker closed its server.
pub(super) fn leave(worker: &Value, key: &Value) -> Completion<()> {
    let key = js::to_string(key)?.to_string();
    if let Some(server) = known(&key)
        && server.remove(id_of(worker)?)?
    {
        forget(&key);
    }
    Ok(())
}

/// A worker is gone.
pub(super) fn remove_worker(worker: &Value) -> Completion<()> {
    let id = id_of(worker)?;
    for server in KNOWN.with_borrow(Vec::clone) {
        if server.remove(id)? {
            forget(&server.key);
        }
    }
    Ok(())
}
