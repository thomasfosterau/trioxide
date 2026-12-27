//! The clients of `node:http2`: `connect`, and what opens streams.

use std::{cell::OnceCell, rc::Rc};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, Object, Symbol, Throw, Value,
};

use crate::{
    access::{call, get, is, put},
    common,
    errors::{abort_error, check_boolean, check_number, invalid_type},
    events,
    functions::{closure, is_function},
    http1::lower,
    http2::{
        classes as shared,
        errors::{self, check_optional, check_optional_array, check_optional_object, plain},
        headers::{Purpose, SENSITIVE, authority_of, sensitive_of, write_headers},
        protocol::frame::Fault,
        state::{Session, Stream, copy_of},
        stream::check_priority,
        take_custom_ids,
    },
    net,
    streams::{Class, emit},
    tls,
    util::deprecate::deprecate,
};

plain! {
    went_away = Error, "GOAWAY_SESSION", "New streams cannot be created after receiving a GOAWAY";
    connect_authority = Error, "CONNECT_AUTHORITY", ":authority header is required for CONNECT requests";
    connect_path = Error, "CONNECT_PATH", "The :path header is forbidden for CONNECT requests";
    connect_scheme = Error, "CONNECT_SCHEME", "The :scheme header is forbidden for CONNECT requests";
}

#[cold]
fn unsupported_protocol(protocol: &Value) -> Completion<Throw> {
    let message = format!("protocol \"{}\" is unsupported.", js::to_string(protocol)?);
    let code = "ERR_HTTP2_UNSUPPORTED_PROTOCOL";
    Ok(js::coded_error(ErrorKind::Error, code, &message))
}

struct Classes {
    session: Class,
    stream: Class,
    on_headers: Value,
    /// Runs a function in the async context of a request.
    run: Value,
    warn_of_weight: Value,
}

fn classes() -> Completion<Rc<Classes>> {
    thread_local!(static CLASSES: OnceCell<Rc<Classes>> = const { OnceCell::new() });
    if let Some(classes) = CLASSES.with(|own| own.get().cloned()) {
        return Ok(classes);
    }
    let shared = shared()?;
    let class = |name: &str, parent: &Class| -> Completion<Class> {
        let parent = Some(&parent.constructor);
        let (constructor, prototype) =
            js::native_class(name, 0, parent, |_| Err(common::illegal_constructor()))?;
        Ok(Class {
            constructor,
            prototype,
        })
    };
    let session = class("ClientHttp2Session", &shared.session)?;
    session.prototype.define_methods(&[("request", 2, request)]);
    let made = Rc::new(Classes {
        session,
        stream: class("ClientHttp2Stream", &shared.stream)?,
        on_headers: js::native_method("", 1, |call| {
            if js::is_strictly_equal(&get!(call.borrowed(0), ":status"), 100.0) {
                emit!(call.this, "continue")?;
            }
            Ok(Value::Undefined)
        }),
        run: js::native_method("", 1, |call| {
            js::call(call.borrowed(0), &Value::Undefined, &[])
        }),
        warn_of_weight: deprecate(
            &js::native_method("", 0, |_| Ok(Value::Undefined)),
            &"Priority signaling has been deprecated as of RFC 9113.".into(),
            &"DEP0194".into(),
        )?,
    });
    Ok(CLASSES.with(|own| own.get_or_init(|| made).clone()))
}

fn new_stream(session: &Session, id: Option<u32>) -> Completion<Stream> {
    let classes = classes()?;
    let stream = Stream::new(&classes.stream, session, id)?;
    stream.state.are_headers_sent.set(true);
    let on_headers = classes.on_headers.clone();
    call!(&stream.object, "on", js::string!("headers"), on_headers);
    Ok(stream)
}

/// Makes the object of a stream that the server promised.
pub(crate) fn accept(session: &Session, id: u32, is_end: bool) -> Completion<Stream> {
    let stream = new_stream(session, Some(id))?;
    if is_end {
        call!(&stream.object, "push", Value::Null);
    }
    call!(&stream.object, "end");
    Ok(stream)
}

/// Opens a stream, once the session can.
fn open(stream: &Stream) -> Completion<()> {
    let Some(session) = stream.session()? else {
        return Ok(());
    };
    let Some((headers, is_empty)) = stream.state.opening.take() else {
        return Ok(());
    };
    if is!(&session.object, "destroyed") {
        return Ok(());
    }
    if is!(&session.object, "closed") {
        return stream.destroy(went_away().into_value());
    }
    match session.request(headers, is_empty, stream.state.has_trailers.get()) {
        Ok(id) => stream.start(&session, id),
        Err(Fault::NoStreamId) => stream.destroy(errors::out_of_streams().into_value()),
        Err(fault) => session.destroy(errors::fault(fault)?, None),
    }
}

/// Opens a stream in the async context that its request was made in.
fn open_in_scope(stream: &Stream) -> Completion<()> {
    let open = closure([&stream.object], |call| {
        let [stream] = call.values();
        open(&Stream::this(stream)?)?;
        Ok(Value::Undefined)
    });
    js::call(&stream.state.scope.get(), &Value::Undefined, &[open])?;
    Ok(())
}

/// Completes the headers of a request. Returns them, and an object with the pseudo-headers.
fn request_headers(given: &Value, session: &Session) -> Completion<(Value, Value)> {
    let is_list = js::is_array(given)?;
    let own = Value::from(Object::create(None));
    let mut list = Vec::new();
    if is_list {
        list = js::create_list_from_array_like(given)?;
        for pair in list.chunks(2) {
            let name = js::to_string(&pair[0])?;
            if name.as_ascii().is_some_and(|name| name.starts_with(':')) {
                let value = pair.get(1).cloned().unwrap_or_default();
                js::put_element(&own, &Value::from(lower(&name)), value)?;
            }
        }
    } else if let Value::Object(own) = &own {
        js::copy_data_properties(own, given, &[])?;
    }
    let mut added = Vec::new();
    macro_rules! fill {
        ($name:literal, $value:expr) => {{
            let value = Value::from($value);
            added.extend([js::string!($name), value.clone()]);
            put!(&own, $name, value);
        }};
    }
    if get!(&own, ":method").is_undefined() {
        fill!(":method", js::string!("GET"));
    }
    if js::is_text(&get!(&own, ":method"), "CONNECT") && get!(&own, ":protocol").is_undefined() {
        if get!(&own, ":authority").is_undefined() {
            return Err(connect_authority());
        }
        if !get!(&own, ":scheme").is_undefined() {
            return Err(connect_scheme());
        }
        if !get!(&own, ":path").is_undefined() {
            return Err(connect_path());
        }
    } else {
        if authority_of(&own)?.is_undefined() {
            fill!(":authority", session.state.authority.get());
        }
        if get!(&own, ":scheme").is_undefined() {
            let protocol = js::to_string(&session.state.scheme.get())?.to_string();
            fill!(":scheme", protocol.trim_end_matches(':'));
        }
        if get!(&own, ":path").is_undefined() {
            fill!(":path", js::string!("/"));
        }
    }
    if !is_list {
        return Ok((own.clone(), own));
    }
    if added.is_empty() {
        return Ok((given.clone(), own));
    }
    added.extend(list);
    let headers = js::create_array_from_list(added);
    let sensitive = sensitive_of(given)?;
    if !sensitive.is_undefined() {
        headers.define_value(SENSITIVE.with(Clone::clone), sensitive, Attributes::ALL);
    }
    Ok((headers.into(), own))
}

/// Destroys a stream once a signal aborts.
fn listen_for_abort(stream: &Value, signal: &Value) -> Completion<()> {
    let abort = closure([stream, signal], |call| {
        let [stream, signal] = call.values();
        let error = abort_error(Some(&get!(signal, "reason")))?;
        Ok(call!(stream, "destroy", error))
    });
    let events = events::class()?.into();
    let listening = call!(&events, "addAbortListener", signal.clone(), abort);
    let forget = closure([&listening], |call| {
        let [listening] = call.values();
        let dispose = js::get_v_at(listening, js::site!(symbol Symbol::dispose()))?;
        js::call(&dispose, listening, &[])
    });
    call!(stream, "once", js::string!("close"), forget);
    Ok(())
}

/// `request(headers, options)`.
fn request(call: &Call<'_>) -> Completion {
    let (session, given) = (Session::this(call.this)?, call.borrowed(0));
    if is!(call.this, "destroyed") {
        return Err(errors::invalid_session());
    }
    if is!(call.this, "closed") {
        return Err(went_away());
    }
    session.refresh();
    if !given.is_undefined() && !common::is_object(given) {
        let expected = "an instance of Array or Object";
        return Err(invalid_type("headers", expected, given));
    }
    let (headers, own) = request_headers(given, &session)?;
    let written = write_headers(&headers, Purpose::Request)?;
    check_optional_object(call.borrowed(1), "options")?;
    let options = &Value::from(copy_of(call.borrowed(1))?);
    let classes = classes()?;
    if !get!(options, "weight").is_undefined() {
        js::call(&classes.warn_of_weight, &Value::Undefined, &[])?;
    }
    check_priority(options)?;
    let method = get!(&own, ":method");
    let is_empty = match get!(options, "endStream") {
        // These have no body, unless the program says so.
        ends if ends.is_nullish() => {
            matches!(&method, Value::String(method)
                if matches!(method.as_ascii(), Some("DELETE" | "GET" | "HEAD")))
        }
        ends => check_boolean(&ends, "options.endStream")?,
    };

    let stream = new_stream(&session, None)?;
    let state = &stream.state;
    if js::is_array(given)? {
        state.link_value(|it| &it.raw_headers, headers);
    } else {
        state.link_value(|it| &it.sent_headers, headers);
    }
    let origin = format!(
        "{}://{}",
        js::to_string(&get!(&own, ":scheme"))?,
        js::to_string(&authority_of(&own)?)?
    );
    state.link_value(|it| &it.origin, origin.into());
    let scope = js::bind_async_operation(classes.run.clone(), "PendingRequest", false);
    state.link_value(|it| &it.scope, scope);
    if is_empty {
        call!(&stream.object, "end");
    }
    if is!(options, "waitForTrailers") {
        state.has_trailers.set(true);
    }
    let signal = get!(options, "signal");
    if js::to_boolean(&signal) {
        listen_for_abort(&stream.object, &signal)?;
    }
    state.opening.replace(Some((written, is_empty)));
    if !is!(call.this, "connecting") {
        open_in_scope(&stream)?;
        return Ok(stream.object);
    }
    session.state.note(&stream.object);
    let is_first = session.state.requests.borrow().is_empty();
    let mut requests = session.state.requests.borrow_mut();
    requests.push(stream.object.clone());
    drop(requests);
    if is_first {
        let open_all = closure([call.this], |call| {
            let [session] = call.values();
            let state = Session::this(session)?.state;
            let requests = state.requests.take();
            for stream in requests {
                open_in_scope(&Stream::this(&stream)?)?;
            }
            Ok(Value::Undefined)
        });
        call!(call.this, "once", js::string!("connect"), open_all);
    }
    Ok(stream.object)
}

/// The first of some values that is true, or the last.
fn first_of(values: impl IntoIterator<Item = Value>) -> Value {
    let mut last = Value::Undefined;
    for value in values {
        last = value;
        if js::to_boolean(&last) {
            break;
        }
    }
    last
}

/// `connect(authority, options, listener)`.
fn connect(call: &Call<'_>) -> Completion {
    let (given, listener) = if is_function(call.borrowed(1)) {
        (&Value::Undefined, call.borrowed(1))
    } else {
        (call.borrowed(1), call.borrowed(2))
    };
    connect_to(call, call.borrowed(0), given, listener)
}

fn connect_to(call: &Call<'_>, to: &Value, given: &Value, listener: &Value) -> Completion {
    check_optional_object(given, "options")?;
    let own = copy_of(given)?;
    let options = &Value::from(&own);
    let most_origins = match get!(options, "maxOriginSetSize") {
        most if most.is_nullish() => 128.0,
        most => {
            let name = "options.maxOriginSetSize";
            check_number(&most, name, f64::NEG_INFINITY, f64::INFINITY)?
        }
    };
    let custom = get!(options, "remoteCustomSettings");
    check_optional_array(&custom, "options.remoteCustomSettings")?;
    take_custom_ids(&own)?;

    let authority = if matches!(to, Value::String(_)) {
        let class = get!(&crate::url::exports(call)?, "URL");
        js::evaluate_new(&class, std::slice::from_ref(to), "URL")?
    } else {
        to.clone()
    };
    let expected = "of type string or an instance of URL or Object";
    check_optional(&authority, "authority", expected)?;
    let authority = &authority;
    let protocol = first_of([
        get!(authority, "protocol"),
        get!(options, "protocol"),
        js::string!("https:"),
    ]);
    let port = match get!(authority, "port") {
        port if js::is_text(&port, "") => {
            if js::is_text(&get!(authority, "protocol"), "http:") {
                js::string!("80")
            } else {
                js::string!("443")
            }
        }
        port => js::to_string(&port)?.into(),
    };
    let host = first_of([
        get!(authority, "hostname"),
        get!(authority, "host"),
        js::string!("localhost"),
    ]);
    let host = js::to_string(&host)?.to_string();
    let inner = host.strip_prefix('[').and_then(|it| it.strip_suffix(']'));
    let host = inner.unwrap_or(&host);

    let create = get!(options, "createConnection");
    let socket = if is_function(&create) {
        js::call(&create, options, &[authority.clone(), options.clone()])?
    } else if js::is_text(&protocol, "http:") {
        let own = common::object([("port", port.clone()), ("host", host.into())]);
        js::copy_data_properties(&own, options, &[])?;
        net::connect_by(&[own.into()])?
    } else if js::is_text(&protocol, "https:") {
        let own = Value::from(copy_of(options)?);
        let protocols = js::create_array_from_list([js::string!("h2")]);
        put!(&own, "ALPNProtocols", protocols);
        if !is!(&own, "servername") && !net::is_address(host) {
            put!(&own, "servername", host);
        }
        tls::connect_with(&[port.clone(), host.into(), own])?
    } else {
        return Err(unsupported_protocol(&protocol)?);
    };

    let session = Session::new(&classes()?.session, false, options.clone(), &socket)?;
    let state = &session.state;
    let name = first_of([get!(options, "servername"), host.into()]);
    let authority = format!("{}:{}", js::to_string(&name)?, js::to_string(&port)?);
    state.link_value(|it| &it.authority, authority.into());
    state.link_value(|it| &it.scheme, protocol);
    state.most_origins.set(most_origins);
    if is_function(listener) {
        let name = js::string!("connect");
        call!(&session.object, "once", name, listener.clone());
    }
    Ok(session.object)
}

/// What `util.promisify` makes of `connect`.
fn connect_promised(call: &Call<'_>) -> Completion {
    let deferred = js::Deferred::new();
    let promise = deferred.promise();
    let reject = closure([&promise], |call| {
        let [promise] = call.values();
        js::Deferred::of(promise).reject(call.argument(0));
        Ok(Value::Undefined)
    });
    let on_connect = closure([&promise, &reject], |call| {
        let [promise, reject] = call.values();
        call!(
            call.this,
            "removeListener",
            js::string!("error"),
            reject.clone()
        );
        js::Deferred::of(promise).resolve(call.this.clone());
        Ok(Value::Undefined)
    });
    let made = connect_to(call, call.borrowed(0), call.borrowed(1), &on_connect);
    match made {
        Ok(session) => {
            call!(&session, "once", js::string!("error"), reject);
        }
        Err(error) => deferred.reject(error.into_value()),
    }
    Ok(promise)
}

/// `internal/http2/client`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        let connect = js::native_method("connect", 1, connect);
        if let Value::Object(connect) = &connect {
            let custom = js::shared_symbol("nodejs.util.promisify.custom");
            let promised = js::native_method("connect", 2, connect_promised);
            connect.define_value(custom, promised, Attributes::NONE);
        }
        exports.define_value("connect", connect, Attributes::ALL);
        crate::optional::provide_part(js::text!("http2Client"), exports.clone().into());
        exports
    });
    Ok(exports.into())
}
