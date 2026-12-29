//! How a socket gets its connection: it finds the addresses of a host and tries them.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Cyclic, ErrorKind, FunctionKind, Header, Instance,
    Kept, Links, Nullable, Value, ValueLink,
};

use super::{
    socket,
    state::{SocketState, state_of},
};
use crate::{
    errors::{check_boolean, check_function, check_integer, failed_call, invalid_type},
    functions::function_of,
    optional,
    streams::emit,
    tcp,
};

const ADDRCONFIG: i32 = if cfg!(target_os = "linux") { 32 } else { 1024 };
const LEAST_ATTEMPT_TIMEOUT: f64 = 10.0;

thread_local! {
    /// What sockets do that don't say.
    pub(super) static SELECTS_FAMILY: Cell<bool> = const { Cell::new(true) };
    pub(super) static ATTEMPT_TIMEOUT: Cell<f64> = const { Cell::new(250.0) };
}

pub(super) fn check_attempt_timeout(value: &Value, name: &str) -> Completion<f64> {
    let own = check_integer(value, name, 1.0, f64::from(i32::MAX))?;
    Ok(own.max(LEAST_ATTEMPT_TIMEOUT))
}

fn version_of(ip: &Value) -> u32 {
    match ip {
        Value::String(ip) => tcp::version_of(&ip.to_string()).into(),
        _ => 0,
    }
}

fn invalid_ip(ip: &Value) -> Completion {
    let message = format!("Invalid IP address: {}", js::to_string(ip)?);
    Ok(js::coded_error(ErrorKind::Type, "ERR_INVALID_IP_ADDRESS", &message).into_value())
}

fn is_connecting(socket: &Value) -> Completion<bool> {
    let own = js::get_v_at(socket, js::site!("connecting"))?;
    Ok(js::to_boolean(&own))
}

fn destroy(socket: &Value, error: Value) -> Completion<()> {
    js::Method::member(socket, js::site!("destroy"))?.call(&[error], "socket.destroy")?;
    Ok(())
}

fn destroy_later(socket: &Value, error: Value) {
    let socket = socket.clone();
    js::next_tick(move || destroy(&socket, error).map(|()| Value::Undefined));
}

/// Stops the attempt to connect of a socket that is destroyed.
pub(super) fn stop(state: &Instance<SocketState>) {
    let attempt = state.attempt.replace(0);
    if attempt != 0 {
        js::clear_host_timer(state.attempt_timer.peek());
        state.link_value(|it| &it.attempt_timer, Value::Undefined);
        tcp::cancel(attempt);
    }
}

/// The addresses that a socket tries, one after the other. The last ones have as long as they need.
#[derive(Default)]
struct Attempts {
    header: Header,
    socket: ValueLink,
    host: String,
    port: u16,
    local_address: Option<String>,
    local_port: Option<f64>,
    addresses: RefCell<VecDeque<String>>,
    errors: RefCell<Vec<Value>>,
    /// How long each has, if there are several.
    timeout: Cell<Option<u64>>,
}

impl Cyclic for Attempts {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.value(&self.socket);
        if links.is_visiting() {
            self.errors.borrow().iter().for_each(|it| links.any(it));
        } else {
            let _old = self.errors.take();
        }
    }
}

impl Attempts {
    fn add_error(this: &Instance<Self>, error: Value) {
        this.note(&error);
        this.errors.borrow_mut().push(error);
    }

    fn try_all(
        this: &Instance<Self>,
        addresses: impl IntoIterator<Item = String>,
    ) -> Completion<()> {
        this.addresses.borrow_mut().extend(addresses);
        Self::next(this)
    }

    fn next(this: &Instance<Self>) -> Completion<()> {
        let socket = &this.socket.get();
        loop {
            let Some(address) = this.addresses.borrow_mut().pop_front() else {
                let error = this.final_error()?;
                return destroy(socket, error);
            };
            let family = tcp::version_of(&address).into();
            if !is_blocked(socket, &address, family)? {
                return Self::begin(this, &address, family);
            }
            let message = format!("IP({address}) is blocked by net.BlockList");
            let error = js::coded_error(ErrorKind::Error, "ERR_IP_BLOCKED", &message).into_value();
            Self::add_error(this, error.clone());
            if this.timeout.get().is_some() {
                this.tell_failed(&address, family, error)?;
            }
        }
    }

    fn tell_failed(&self, address: &str, family: u32, error: Value) -> Completion<()> {
        let socket = &self.socket.get();
        emit!(
            socket,
            "connectionAttemptFailed",
            address.into(),
            u32::from(self.port).into(),
            family.into(),
            error
        )?;
        Ok(())
    }

    fn final_error(&self) -> Completion {
        let errors = self.errors.borrow().clone();
        if let [error] = &errors[..] {
            return Ok(error.clone());
        }
        let code = match errors.first() {
            Some(error) => js::get_v_at(error, js::site!("code"))?,
            None => Value::Undefined,
        };
        let class = js::host_global_at(js::site!("AggregateError"))?;
        let errors = js::create_array_from_list(errors).into();
        let error = js::evaluate_new(&class, &[errors], "AggregateError")?;
        js::put_value_at(&error, js::site!("code"), code)?;
        Ok(error)
    }

    /// Notes that an attempt failed, and goes on with the next address.
    fn fail(this: &Instance<Self>, address: &str, family: u32, error: Value) -> Completion<()> {
        let syscall = js::get_v_at(&error, js::site!("syscall"))?;
        if this.timeout.get().is_none() || js::is_text(&syscall, "connect") {
            this.tell_failed(address, family, error.clone())?;
        }
        Self::add_error(this, error);
        Self::next(this)
    }

    fn begin(this: &Instance<Self>, address: &str, family: u32) -> Completion<()> {
        let socket = &this.socket.get();
        let Some(state) = state_of!(socket) else {
            return Ok(());
        };
        let any = if family == 4 { "0.0.0.0" } else { "::" };
        let from = match (&this.local_address, this.local_port) {
            (Some(own), port) => Some((&**own, port)),
            (None, Some(port)) => Some((any, Some(port))),
            (None, None) => None,
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "saturates"
        )]
        let from = from.map(|(own, port)| (own, port.unwrap_or(0.0) as u16));
        let kept = Kept::of_cyclic(&Nullable::of(this.clone()));
        let on_done = js::function_create(
            FunctionKind::Method,
            &js::key!(""),
            2,
            js::captured([], [&address.into(), &js::now().into()], [kept]),
            |call| {
                let [address, start] = call.values();
                let [attempts] = call.instances();
                Self::on_done(attempts.instance(), address, start, call)?;
                Ok(Value::Undefined)
            },
        );
        let id = match tcp::connect((address, this.port), from, on_done.into()) {
            Ok(id) => id,
            Err(failure) => {
                let from = from.map(|(own, _)| own.into()).unwrap_or_default();
                let port = this.local_port.map(Value::from).unwrap_or_default();
                let error = failed_call(&failure, "bind", from, port)?;
                if this.timeout.get().is_some() {
                    return Self::fail(this, address, family, error);
                }
                destroy_later(socket, error);
                return Ok(());
            }
        };
        if this.timeout.get().is_some() {
            let tried = js::get_v_at(socket, js::site!("autoSelectFamilyAttemptedAddresses"))?;
            let shown = format!("{address}:{}", this.port).into();
            js::Method::member(&tried, js::site!("push"))?.call(&[shown], "push")?;
        }
        state.attempt.set(id);
        emit!(
            socket,
            "connectionAttempt",
            address.into(),
            u32::from(this.port).into(),
            family.into()
        )?;
        let Some(timeout) = this.timeout.get() else {
            return Ok(());
        };
        if this.addresses.borrow().is_empty() || state.attempt.get() != id {
            return Ok(());
        }
        let kept = Kept::of_cyclic(&Nullable::of(this.clone()));
        let on_timeout = js::function_create(
            FunctionKind::Method,
            &js::key!(""),
            0,
            js::captured([], [&address.into()], [kept]),
            |call| {
                let [address] = call.values();
                let [attempts] = call.instances();
                Self::on_timeout(attempts.instance(), address)?;
                Ok(Value::Undefined)
            },
        );
        let timer = js::set_host_timer(on_timeout.into(), timeout);
        state.link_value(|it| &it.attempt_timer, timer);
        Ok(())
    }

    fn on_timeout(this: &Instance<Self>, address: &Value) -> Completion<()> {
        let socket = &this.socket.get();
        if let Some(state) = state_of!(socket) {
            stop(&state);
        }
        emit!(
            socket,
            "connectionAttemptTimeout",
            address.clone(),
            u32::from(this.port).into(),
            version_of(address).into()
        )?;
        let reason = js::create_array_from_list(["ETIMEDOUT".into(), (-110).into()]);
        let error = this.failure(&reason.into(), address)?;
        Self::add_error(this, error);
        if is_connecting(socket)? {
            Self::next(this)?;
        }
        Ok(())
    }

    fn on_done(
        this: &Instance<Self>,
        address: &Value,
        start: &Value,
        call: &Call<'_>,
    ) -> Completion<()> {
        let socket = &this.socket.get();
        if !is_wanted(socket, call)? {
            return Ok(());
        }
        let failure = call.borrowed(0);
        if failure.is_undefined() {
            socket::on_connect(socket, tcp::number(call.borrowed(1)))?;
            return observe(start, address, u32::from(this.port).into());
        }
        let error = this.failure(failure, address)?;
        let family = version_of(address);
        Self::fail(this, &js::to_string(address)?.to_string(), family, error)
    }

    fn failure(&self, reason: &Value, address: &Value) -> Completion {
        let error = failed_call(
            reason,
            "connect",
            address.clone(),
            u32::from(self.port).into(),
        )?;
        if let (Some(own), Some(port)) = (&self.local_address, self.local_port) {
            let port = Value::from(port);
            let shown = format!(" - Local ({own}:{})", js::to_string(&port)?);
            add_to_message(&error, &shown)?;
            js::put_value_at(&error, js::site!("localAddress"), (&**own).into())?;
            js::put_value_at(&error, js::site!("localPort"), port)?;
        }
        Ok(error)
    }
}

fn add_to_message(error: &Value, more: &str) -> Completion<()> {
    let message = js::to_string(&js::get_v_at(error, js::site!("message"))?)?;
    let message = format!("{message}{more}").into();
    js::put_value_at(error, js::site!("message"), message)
}

fn is_blocked(socket: &Value, address: &str, family: u32) -> Completion<bool> {
    let list = js::get_v_at(socket, js::site!("blockList"))?;
    if list.is_nullish() {
        return Ok(false);
    }
    let family = format!("ipv{family}").into();
    let is_in = js::Method::member(&list, js::site!("check"))?
        .call(&[address.into(), family], "blockList.check")?;
    Ok(js::to_boolean(&is_in))
}

/// Whether an attempt that is over is still the one of the socket, as that can be destroyed since, or
/// try another. `call` has what [`tcp::connect`] gives.
fn is_wanted(socket: &Value, call: &Call<'_>) -> Completion<bool> {
    let (handle, attempt) = (call.borrowed(1), tcp::number(call.borrowed(2)));
    if let Some(state) = state_of!(socket)
        && state.attempt.get() == attempt
    {
        stop(&state);
        return Ok(true);
    }
    if !handle.is_undefined() {
        tcp::close_handle(tcp::number(handle), Value::Undefined);
    }
    Ok(false)
}

/// The addresses to try, of each family in turn.
fn in_turn(found: &[(Value, Value)]) -> Completion<Vec<String>> {
    let mut families: Vec<(f64, Vec<String>)> = Vec::new();
    for (address, family) in found {
        let Value::Number(family) = family else {
            continue;
        };
        #[expect(clippy::float_cmp, reason = "they are integers")]
        let is_known = family.get() == 4.0 || family.get() == 6.0;
        if version_of(address) == 0 || !is_known {
            continue;
        }
        let address = js::to_string(address)?.to_string();
        #[expect(clippy::float_cmp, reason = "they are integers")]
        let own = families.iter_mut().find(|(own, _)| *own == family.get());
        match own {
            Some((_, own)) if own.contains(&address) => {}
            Some((_, own)) => own.push(address),
            None => families.push((family.get(), vec![address])),
        }
    }
    let mut families = families.into_iter().map(|(_, own)| own.into_iter());
    let mut first = families.next().unwrap_or_default();
    let mut second = families.next().unwrap_or_default();
    let mut list = Vec::new();
    loop {
        let next = (first.next(), second.next());
        if next == (None, None) {
            return Ok(list);
        }
        list.extend(next.0);
        list.extend(next.1);
    }
}

fn not_found(host: &str) -> Completion {
    let reason = js::create_array_from_list(["ENOTFOUND".into(), (-3008).into()]);
    let error = failed_call(
        &reason.into(),
        "getaddrinfo",
        Value::Undefined,
        Value::Undefined,
    )?;
    add_to_message(&error, &format!(" {host}"))?;
    js::put_value_at(&error, js::site!("hostname"), host.into())?;
    Ok(error)
}

/// Finds the addresses of a host for a server.
pub(super) fn first_address(
    host: &str,
    found: impl Fn(Result<String, Value>) -> Completion<()> + 'static,
) {
    let name = host.to_owned();
    let on_found = js::native_closure("", move |call| {
        let addresses = call.borrowed(0);
        let first = if addresses.is_undefined() {
            Err(not_found(&name)?)
        } else {
            Ok(js::to_string(&js::get_element_at(addresses, 0)?)?.to_string())
        };
        found(first)?;
        Ok(Value::Undefined)
    });
    tcp::lookup(host.to_owned(), on_found);
}

/// What a socket wants of its connection, beside a host and a port.
struct Wanted {
    lookup: Value,
    family: Value,
    hints: f64,
    selects_family: bool,
    timeout: f64,
}

impl Wanted {
    fn is_fixed(&self) -> bool {
        js::is_strictly_equal(&self.family, 4.0) || js::is_strictly_equal(&self.family, 6.0)
    }
}

/// Connects a socket to a port of a host.
pub(super) fn connect_to(socket: &Value, host: &str, port: u16, options: &Value) -> Completion<()> {
    let local_address = js::get_v_at(options, js::site!("localAddress"))?;
    let has_local = js::to_boolean(&local_address);
    if has_local && version_of(&local_address) == 0 {
        return Err(js::Throw::new(invalid_ip(&local_address)?));
    }
    let local_port = match js::get_v_at(options, js::site!("localPort"))? {
        own if !js::to_boolean(&own) => None,
        Value::Number(own) => Some(own.get()),
        own => return Err(invalid_type("options.localPort", "of type number", &own)),
    };
    let selects = js::get_v_at(options, js::site!("autoSelectFamily"))?;
    if !selects.is_nullish() {
        check_boolean(&selects, "options.autoSelectFamily")?;
    }
    let timeout = js::get_v_at(options, js::site!("autoSelectFamilyAttemptTimeout"))?;
    let timeout = if timeout.is_nullish() {
        ATTEMPT_TIMEOUT.get()
    } else {
        check_attempt_timeout(&timeout, "options.autoSelectFamilyAttemptTimeout")?
    };
    let attempts = Instance::new(Attempts {
        host: host.to_owned(),
        port,
        local_address: has_local
            .then(|| js::to_string(&local_address).map(|it| it.to_string()))
            .transpose()?,
        local_port,
        ..Attempts::default()
    });
    attempts.link_value(|it| &it.socket, socket.clone());
    if tcp::version_of(host) != 0 {
        js::next_tick(move || {
            if is_connecting(&attempts.socket.get())? {
                Attempts::try_all(&attempts, [attempts.host.clone()])?;
            }
            Ok(Value::Undefined)
        });
        return Ok(());
    }
    let lookup = js::get_v_at(options, js::site!("lookup"))?;
    if !lookup.is_nullish() {
        check_function(&lookup, "options.lookup")?;
    }
    js::put_value_at(socket, js::site!("_host"), host.into())?;
    let family = match js::get_v_at(options, js::site!("family"))? {
        own if js::is_text(&own, "IPv4") => 4.into(),
        own if js::is_text(&own, "IPv6") => 6.into(),
        own => own,
    };
    let mut wanted = Wanted {
        lookup,
        family,
        hints: 0.0,
        selects_family: false,
        timeout,
    };
    let hints = js::get_v_at(options, js::site!("hints"))?;
    if js::to_boolean(&hints) {
        wanted.hints = js::to_number(&hints)?;
    } else if !cfg!(windows) && !wanted.is_fixed() {
        wanted.hints = ADDRCONFIG.into();
    }
    let selects = if selects.is_nullish() {
        SELECTS_FAMILY.get()
    } else {
        js::to_boolean(&selects)
    };
    wanted.selects_family = !wanted.is_fixed() && !has_local && selects;
    find(&attempts, &wanted)
}

/// Finds the addresses of a host as `dns.lookup` does, or with the program's function.
fn find(attempts: &Instance<Attempts>, wanted: &Wanted) -> Completion<()> {
    if wanted.selects_family {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "it was checked"
        )]
        attempts.timeout.set(Some(wanted.timeout as u64));
    }
    if wanted.lookup.is_nullish() {
        let kept = Kept::of_cyclic(&Nullable::of(attempts.clone()));
        let selects = wanted.selects_family.into();
        let values = [&wanted.family, &selects];
        let captured = js::captured([], values, [kept]);
        let on_found =
            js::function_create(FunctionKind::Method, &js::key!(""), 1, captured, |call| {
                let [family, selects] = call.values();
                let [attempts] = call.instances();
                on_found_by_system(attempts.instance(), family, js::to_boolean(selects), call)
            });
        tcp::lookup(attempts.host.clone(), on_found.into());
        return Ok(());
    }
    let query = js::object_literal(
        js::literal![js::key!("family"), js::key!("hints")],
        [wanted.family.clone(), wanted.hints.into()],
    );
    let callback = if wanted.selects_family {
        query.define_value("all", true, Attributes::ALL);
        function_of(&js::key!(""), 2, attempts, |call| {
            let [attempts] = call.instances();
            on_found_all_by_program(attempts.instance(), call)
        })
    } else {
        function_of(&js::key!(""), 3, attempts, |call| {
            let [attempts] = call.instances();
            let (address, family) = (call.borrowed(1), call.borrowed(2));
            on_found_one(attempts.instance(), call.argument(0), address, family)
        })
    };
    let arguments = [(&*attempts.host).into(), query.into(), callback];
    js::call(&wanted.lookup, &Value::Undefined, &arguments)?;
    Ok(())
}

fn on_found_by_system(
    attempts: &Instance<Attempts>,
    family: &Value,
    is_all: bool,
    call: &Call<'_>,
) -> Completion {
    let addresses = match call.borrowed(0) {
        Value::Undefined => Vec::new(),
        addresses => js::create_list_from_array_like(addresses)?,
    };
    let found = addresses.into_iter().map(|address| {
        let family = version_of(&address);
        (address, Value::from(family))
    });
    let found: Vec<_> = found
        .filter(|(_, own)| !js::to_boolean(family) || js::is_strictly_equal(own, family))
        .collect();
    if is_all {
        let error = if found.is_empty() {
            not_found(&attempts.host)?
        } else {
            Value::Null
        };
        return on_found_all(attempts, &error, &found);
    }
    if let Some((address, family)) = found.first() {
        return on_found_one(attempts, Value::Null, address, family);
    }
    let error = not_found(&attempts.host)?;
    on_found_one(attempts, error, &Value::Undefined, &Value::Undefined)
}

fn on_found_all_by_program(attempts: &Instance<Attempts>, call: &Call<'_>) -> Completion {
    let error = call.borrowed(0);
    let mut found = Vec::new();
    if !js::to_boolean(error) && is_connecting(&attempts.socket.get())? {
        for own in js::create_list_from_array_like(call.borrowed(1))? {
            let address = js::get_v_at(&own, js::site!("address"))?;
            found.push((address, js::get_v_at(&own, js::site!("family"))?));
        }
    }
    on_found_all(attempts, error, &found)
}

fn on_found_all(
    attempts: &Instance<Attempts>,
    error: &Value,
    found: &[(Value, Value)],
) -> Completion {
    let socket = &attempts.socket.get();
    if !is_connecting(socket)? {
        return Ok(Value::Undefined);
    }
    let host = Value::from(&*attempts.host);
    if js::to_boolean(error) {
        emit!(
            socket,
            "lookup",
            error.clone(),
            Value::Undefined,
            Value::Undefined,
            host
        )?;
        destroy_later(socket, error.clone());
        return Ok(Value::Undefined);
    }
    for (address, family) in found {
        emit!(
            socket,
            "lookup",
            error.clone(),
            address.clone(),
            family.clone(),
            host.clone()
        )?;
        if !is_connecting(socket)? {
            return Ok(Value::Undefined);
        }
    }
    let list = in_turn(found)?;
    if list.is_empty() {
        let (address, family) = found.first().cloned().unwrap_or_default();
        let error = if version_of(&address) == 0 {
            invalid_ip(&address)?
        } else {
            invalid_family(attempts, &family)?
        };
        destroy_later(socket, error);
        return Ok(Value::Undefined);
    }
    if list.len() > 1 {
        let tried = js::create_array_from_list([]).into();
        js::put_value_at(
            socket,
            js::site!("autoSelectFamilyAttemptedAddresses"),
            tried,
        )?;
    } else {
        attempts.timeout.set(None);
    }
    Attempts::try_all(attempts, list)?;
    Ok(Value::Undefined)
}

fn on_found_one(
    attempts: &Instance<Attempts>,
    error: Value,
    address: &Value,
    family: &Value,
) -> Completion {
    let socket = &attempts.socket.get();
    emit!(
        socket,
        "lookup",
        error.clone(),
        address.clone(),
        family.clone(),
        (&*attempts.host).into()
    )?;
    if !is_connecting(socket)? {
        return Ok(Value::Undefined);
    }
    let is_known = js::is_strictly_equal(family, 4.0) || js::is_strictly_equal(family, 6.0);
    if js::to_boolean(&error) {
        destroy_later(socket, error);
    } else if version_of(address) == 0 {
        destroy_later(socket, invalid_ip(address)?);
    } else if !is_known {
        destroy_later(socket, invalid_family(attempts, family)?);
    } else {
        Attempts::try_all(attempts, [js::to_string(address)?.to_string()])?;
    }
    Ok(Value::Undefined)
}

fn invalid_family(attempts: &Attempts, family: &Value) -> Completion {
    let (host, port) = (&*attempts.host, attempts.port);
    let family = js::to_string(family)?;
    let message = format!("Invalid address family: {family} {host}:{port}");
    let error = js::coded_error(ErrorKind::Range, "ERR_INVALID_ADDRESS_FAMILY", &message);
    let error = error.into_value();
    js::put_value_at(&error, js::site!("host"), host.into())?;
    js::put_value_at(&error, js::site!("port"), u32::from(port).into())?;
    Ok(error)
}

/// Connects a socket to a Unix socket.
pub(super) fn connect_to_path(
    socket: &Value,
    state: &Instance<SocketState>,
    path: &Value,
) -> Completion<()> {
    let start = js::now().into();
    let captured = js::captured([], [socket, path, &start], []);
    let on_done = js::function_create(FunctionKind::Method, &js::key!(""), 2, captured, |call| {
        let [socket, path, start] = call.values();
        if !is_wanted(socket, call)? {
            return Ok(Value::Undefined);
        }
        let failure = call.borrowed(0);
        if failure.is_undefined() {
            socket::on_connect(socket, tcp::number(call.borrowed(1)))?;
            observe(start, path, Value::Undefined)?;
            return Ok(Value::Undefined);
        }
        let error = failed_call(failure, "connect", path.clone(), Value::Undefined)?;
        emit!(
            socket,
            "connectionAttemptFailed",
            path.clone(),
            Value::Undefined,
            Value::Undefined,
            error.clone()
        )?;
        destroy(socket, error)?;
        Ok(Value::Undefined)
    });
    let id = tcp::connect_to(&js::to_string(path)?.to_string(), on_done.into());
    state.attempt.set(id);
    Ok(())
}

/// Tells `node:perf_hooks` of a connection, if something observes that.
fn observe(start: &Value, host: &Value, port: Value) -> Completion<()> {
    if !optional::has_timeline_observers() {
        return Ok(());
    }
    let timeline = optional::part(&js::text!("timeline"));
    if timeline.is_undefined() {
        return Ok(());
    }
    let is_observed = js::Method::member(&timeline, js::site!("isObserved"))?
        .call(&[js::string!("net")], "isObserved")?;
    if js::to_boolean(&is_observed) {
        let keys = js::literal![js::key!("host"), js::key!("port")];
        let detail = js::object_literal(keys, [host.clone(), port]);
        js::Method::member(&timeline, js::site!("finish"))?.call(
            &[
                js::string!("connect"),
                js::string!("net"),
                start.clone(),
                detail.into(),
            ],
            "finish",
        )?;
    }
    Ok(())
}
