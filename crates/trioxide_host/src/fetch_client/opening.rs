//! Connecting to a host, one of its addresses after the other.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

use trioxide_ecma::{self as js, Attributes, Value};

use super::{
    connection::{CONNECT_TIMEOUT, Connection},
    errors,
};
use crate::tcp;

/// How long one of a host's addresses gets before the next is tried.
const ATTEMPT_TIMEOUT: u64 = 250;

/// A connection that isn't there yet.
pub(super) struct Opening {
    connection: Rc<Connection>,
    host: String,
    port: u16,
    is_done: Cell<bool>,
    deadline: RefCell<Value>,
    timer: RefCell<Value>,
    tried: RefCell<Vec<String>>,
    left: RefCell<VecDeque<String>>,
    errors: RefCell<Vec<Value>>,
}

/// A function of the host that does something with `own`.
pub(super) fn callback<T: 'static>(own: &Rc<T>, run: impl Fn(&Rc<T>) + 'static) -> Value {
    let own = Rc::clone(own);
    js::native_closure("", move |_| {
        run(&own);
        Ok(Value::Undefined)
    })
}

impl Opening {
    pub(super) fn start(connection: &Rc<Connection>, host: &str, port: u16) -> Rc<Self> {
        let own = Rc::new(Self {
            connection: Rc::clone(connection),
            host: host.to_owned(),
            port,
            is_done: Cell::default(),
            deadline: RefCell::default(),
            timer: RefCell::default(),
            tried: RefCell::default(),
            left: RefCell::default(),
            errors: RefCell::default(),
        });
        let on_timeout = callback(&own, |own| {
            let error = errors::connect_timeout(&own.attempted(), CONNECT_TIMEOUT);
            own.finish(Err(error));
        });
        *own.deadline.borrow_mut() = js::set_host_timer(on_timeout, CONNECT_TIMEOUT);
        if tcp::version_of(host) == 0 {
            let opening = Rc::clone(&own);
            let found = js::native_closure("", move |call| {
                if !opening.is_done.get() {
                    opening.found(call.borrowed(0));
                }
                Ok(Value::Undefined)
            });
            tcp::lookup(host.to_owned(), found);
        } else {
            own.left.borrow_mut().push_back(host.to_owned());
            own.attempt();
        }
        own
    }

    fn attempted(&self) -> String {
        let tried = self.tried.borrow();
        if tried.len() < 2 {
            return format!("address: {}:{}", self.host, self.port);
        }
        let tried: Vec<_> = tried
            .iter()
            .map(|it| format!("{it}:{}", self.port))
            .collect();
        format!("addresses: {}", tried.join(", "))
    }

    fn found(self: &Rc<Self>, addresses: &Value) {
        let addresses = js::create_list_from_array_like(addresses).unwrap_or_default();
        let addresses = addresses.iter().map(js::to_string);
        let addresses: Vec<String> = addresses.flatten().map(|it| it.to_string()).collect();
        if addresses.is_empty() {
            let reason = errors::failure("ENOTFOUND", -3008);
            let error = errors::system(&reason, "getaddrinfo", None);
            if let Value::Object(error) = &error {
                let message = format!("getaddrinfo ENOTFOUND {}", self.host);
                error.define_value("message", message, Attributes::HIDDEN);
                error.define_value("hostname", self.host.as_str(), Attributes::ALL);
            }
            self.finish(Err(error));
            return;
        }
        *self.left.borrow_mut() = alternating(addresses);
        self.attempt();
    }

    /// Tries the next address.
    fn attempt(self: &Rc<Self>) {
        let next = self.left.borrow_mut().pop_front();
        let Some(address) = next else {
            let mut all = self.errors.take();
            let error = if all.len() == 1 {
                all.remove(0)
            } else {
                combined(all)
            };
            self.finish(Err(error));
            return;
        };
        self.tried.borrow_mut().push(address.clone());
        let is_current = Rc::new(Cell::new(true));
        if !self.left.borrow().is_empty() {
            let (address, is_current) = (address.clone(), Rc::clone(&is_current));
            let on_timeout = callback(self, move |own| {
                own.failed(&is_current, &address, &errors::failure("ETIMEDOUT", -110));
            });
            *self.timer.borrow_mut() = js::set_host_timer(on_timeout, ATTEMPT_TIMEOUT);
        }
        let connected = {
            let (own, address) = (Rc::clone(self), address.clone());
            js::native_closure("", move |call| {
                let (failure, handle) = (call.borrowed(0), call.borrowed(1));
                if !failure.is_undefined() {
                    own.failed(&is_current, &address, failure);
                } else if is_current.get() {
                    own.finish(Ok(tcp::number(handle)));
                } else {
                    tcp::close_handle(tcp::number(handle), Value::Undefined);
                }
                Ok(Value::Undefined)
            })
        };
        // Only an address of this side could fail at once.
        let _attempt = tcp::connect((&address, self.port), None, connected);
    }

    fn failed(self: &Rc<Self>, is_current: &Cell<bool>, address: &str, reason: &Value) {
        if self.is_done.get() || !is_current.replace(false) {
            return;
        }
        js::clear_host_timer(&self.timer.take());
        let error = errors::system(reason, "connect", Some((address, self.port)));
        self.errors.borrow_mut().push(error);
        self.attempt();
    }

    fn finish(&self, result: Result<u32, Value>) {
        if self.is_done.get() {
            if let Ok(handle) = result {
                tcp::close_handle(handle, Value::Undefined);
            }
            return;
        }
        self.give_up();
        self.connection.opened(result);
    }

    pub(super) fn give_up(&self) {
        self.is_done.set(true);
        js::clear_host_timer(&self.timer.take());
        js::clear_host_timer(&self.deadline.take());
    }
}

/// Addresses of both versions in turn, so that a network without one of them is no problem.
fn alternating(addresses: Vec<String>) -> VecDeque<String> {
    let first = addresses.first().map(|it| tcp::version_of(it));
    let (same, others): (Vec<_>, Vec<_>) = addresses
        .into_iter()
        .partition(|it| Some(tcp::version_of(it)) == first);
    let mut others = others.into_iter();
    let mut all = VecDeque::new();
    for address in same {
        all.push_back(address);
        all.extend(others.next());
    }
    all.extend(others);
    all
}

fn combined(all: Vec<Value>) -> Value {
    let code = all.first().map(|it| js::get_v_at(it, js::site!("code")));
    let code = code.and_then(Result::ok).unwrap_or_default();
    let all = js::create_array_from_list(all).into();
    let error = js::host_global_at(js::site!("AggregateError"))
        .and_then(|class| js::evaluate_new(&class, &[all], "AggregateError"));
    match error {
        Ok(error) => {
            if let Value::Object(error) = &error {
                error.define_value("code", code, Attributes::ALL);
            }
            error
        }
        Err(throw) => throw.into_value(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn versions_take_turns() {
        let all = ["1.1.1.1", "1.1.1.2", "::1", "1.1.1.3", "::2"].map(str::to_owned);
        let expected = ["1.1.1.1", "::1", "1.1.1.2", "::2", "1.1.1.3"];
        assert_eq!(super::alternating(all.to_vec()), expected);
    }
}
