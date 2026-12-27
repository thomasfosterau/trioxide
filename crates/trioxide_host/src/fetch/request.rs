//! `Request` (Fetch Standard §5.4).

use std::rc::Rc;

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Face, Header, Instance, JsString, Link, Nullable,
    Object, Value, ValueLink,
};

use super::{
    body::{self, Bodied, Body, Origin, Slot, clone_body, extract, set_body, to_body_init},
    headers::{self, HeaderList, Headers, fill, to_headers_init},
};
use crate::{
    access::{call, get, put},
    functions::{closure, is_function},
    http::is_name,
    url::{Address, Part, address_of},
    web_streams::{
        common::{Class, Member, check_new, constructed, faces, record},
        pipe::{self, Prevented},
        transform,
    },
    webidl::{
        failure, require_allowed, require_arguments, require_dictionary, show_as, this,
        to_byte_string, to_dom_string, to_usv_string,
    },
};

const NORMALIZED: [&str; 6] = ["DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT"];
const FORBIDDEN: [&str; 3] = ["CONNECT", "TRACE", "TRACK"];

/// What a request says about its referrer.
pub(crate) const POLICIES: &[&str] = &[
    "",
    "no-referrer",
    "no-referrer-when-downgrade",
    "same-origin",
    "origin",
    "strict-origin",
    "origin-when-cross-origin",
    "strict-origin-when-cross-origin",
    "unsafe-url",
];
const MODES: &[&str] = &["navigate", "same-origin", "no-cors", "cors"];
const CREDENTIALS: &[&str] = &["omit", "same-origin", "include"];
const CACHES: &[&str] = &[
    "default",
    "no-store",
    "reload",
    "no-cache",
    "force-cache",
    "only-if-cached",
];
const REDIRECTS: &[&str] = &["follow", "manual", "error"];
const DUPLEXES: &[&str] = &["half"];

const NAME: &str = "Request";
const PREFIX: &str = "Request constructor";
const CLIENT: &str = "about:client";

/// What a request says, but for its signal and its body.
pub(crate) struct Settings {
    pub(crate) method: JsString,
    pub(crate) url: Rc<Address>,
    pub(crate) headers: Rc<HeaderList>,
    pub(crate) referrer: JsString,
    pub(crate) policy: &'static str,
    pub(crate) mode: &'static str,
    credentials: &'static str,
    pub(crate) cache: &'static str,
    pub(crate) redirect: &'static str,
    pub(crate) integrity: JsString,
    keepalive: bool,
}

impl Clone for Settings {
    /// A copy with headers of its own.
    fn clone(&self) -> Self {
        Self {
            method: self.method.clone(),
            url: Rc::clone(&self.url),
            headers: Rc::new(HeaderList::clone(&self.headers)),
            referrer: self.referrer.clone(),
            integrity: self.integrity.clone(),
            ..*self
        }
    }
}

impl Settings {
    fn new(url: Rc<Address>) -> Self {
        Self {
            method: js::text!("GET"),
            url,
            headers: Rc::default(),
            referrer: js::text!("about:client"),
            policy: "",
            mode: "cors",
            credentials: "same-origin",
            cache: "default",
            redirect: "follow",
            integrity: JsString::empty(),
            keepalive: false,
        }
    }

    pub(crate) fn is_method(&self, names: &[&str]) -> bool {
        let method = self.method.as_ascii();
        method.is_some_and(|method| names.contains(&method))
    }
}

/// What stands behind a `Request`.
pub(crate) struct Request {
    header: Header,
    face: Face,
    pub(crate) settings: Settings,
    /// Whether its headers can't be changed.
    is_immutable: bool,
    /// Its `headers`, once something asks for them.
    headers: Link<Headers>,
    /// Its signal, which is made once something asks for it if it follows no other.
    signal: ValueLink,
    pub(crate) body: Slot,
}

record!(Request, |_own| &FACES, [signal], |this, links| {
    links.link(&this.headers);
    this.body.trace(links);
});

impl Bodied for Request {
    fn slot(&self) -> &Slot {
        &self.body
    }

    fn header_list(&self) -> &HeaderList {
        &self.settings.headers
    }
}

thread_local! {
    static CLASS: Class = make_class();
    /// The method of the library, which programs can replace.
    static ADD_LISTENER: Value = js::host_global_at(js::site!("EventTarget"))
        .and_then(|class| Ok(get!(&get!(&class, "prototype"), "addEventListener")))
        .unwrap_or_default();
}

faces! { CLASS = FACES }

macro_rules! getter {
    ($name:literal, |$own:ident| $value:expr) => {
        Member::Get($name, |call| {
            let $own = this::<Request>(call)?;
            Ok($value.into())
        })
    };
}

const SHOWN: [&str; 15] = [
    "method",
    "url",
    "headers",
    "destination",
    "referrer",
    "referrerPolicy",
    "mode",
    "credentials",
    "cache",
    "redirect",
    "integrity",
    "keepalive",
    "isReloadNavigation",
    "isHistoryNavigation",
    "signal",
];

fn make_class() -> Class {
    let mut members = vec![
        getter!("method", |own| own.settings.method.clone()),
        getter!("url", |own| own.settings.url.get(Part::Href)),
        getter!("headers", |own| js::face(&headers_of(&own))),
        getter!("destination", |_own| ""),
        getter!("referrer", |own| own.settings.referrer.clone()),
        getter!("referrerPolicy", |own| own.settings.policy),
        getter!("mode", |own| own.settings.mode),
        getter!("credentials", |own| own.settings.credentials),
        getter!("cache", |own| own.settings.cache),
        getter!("redirect", |own| own.settings.redirect),
        getter!("integrity", |own| own.settings.integrity.clone()),
        getter!("keepalive", |own| own.settings.keepalive),
        getter!("isReloadNavigation", |_own| false),
        getter!("isHistoryNavigation", |_own| false),
        Member::Get("signal", |call| Ok(signal_of(&this(call)?))),
        Member::Get("body", |call| Ok(this::<Request>(call)?.body.stream())),
        getter!("bodyUsed", |own| own.body.is_read()),
        getter!("duplex", |_own| "half"),
        Member::Method("clone", 0, clone),
    ];
    members.extend(body::members::<Request>());
    // Before a program can replace it.
    ADD_LISTENER.with(|_| ());
    let class = Class::new(NAME, 1, construct, &members, |call| {
        let properties = Object::new();
        for name in SHOWN {
            let value = js::get_v(call.this, &name.into())?;
            properties.define_value(name, value, Attributes::ALL);
        }
        show_as(call, NAME, &properties, Some(2.0))
    });
    js::set_clone_steps(&class.prototype, Value::Null);
    class.tagged(NAME)
}

pub(super) fn class() -> Object {
    CLASS.with(|it| it.constructor.clone())
}

fn headers_of(own: &Instance<Request>) -> Instance<Headers> {
    if let Some(headers) = own.headers.get().object() {
        return headers.clone();
    }
    let headers = headers::create(Rc::clone(&own.settings.headers), own.is_immutable);
    own.link(|it| &it.headers, Nullable::of(headers.clone()));
    headers
}

pub(crate) fn signal_of(own: &Instance<Request>) -> Value {
    if own.signal.get().is_undefined() {
        own.link_value(|it| &it.signal, js::new_abort_signal());
    }
    own.signal.get()
}

impl Request {
    /// Its signal, or `undefined` if nothing can abort it.
    #[cfg(feature = "fetch_client")]
    pub(crate) fn own_signal(&self) -> Value {
        self.signal.get()
    }
}

/// Web IDL's `RequestInit`.
#[derive(Default)]
struct Init {
    method: Option<JsString>,
    headers: Option<headers::HeadersInit>,
    body: Option<body::BodyInit>,
    referrer: Option<JsString>,
    policy: Option<&'static str>,
    mode: Option<&'static str>,
    credentials: Option<&'static str>,
    cache: Option<&'static str>,
    redirect: Option<&'static str>,
    integrity: Option<JsString>,
    keepalive: Option<bool>,
    signal: Value,
    window: Value,
    duplex: Option<&'static str>,
    /// Whether it has any member.
    has_any: bool,
}

/// A member of a dictionary, if it is there.
macro_rules! member {
    ($init:expr, $has_any:ident, $name:literal, |$value:ident| $convert:expr) => {{
        let $value = get!($init, $name);
        if $value.is_undefined() {
            None
        } else {
            $has_any = true;
            Some($convert)
        }
    }};
}

/// Reads and converts each member before the next.
fn to_init(init: &Value) -> Completion<Init> {
    if init.is_nullish() {
        return Ok(Init::default());
    }
    require_dictionary(init, PREFIX)?;
    let one_of = |value: &Value, allowed: &'static [&'static str], name: &str| {
        require_allowed(&to_dom_string(value, PREFIX, name)?, allowed, PREFIX)
    };
    let mut has_any = false;
    Ok(Init {
        method: member!(init, has_any, "method", |it| {
            to_byte_string(&it, PREFIX, "init.method")?
        }),
        headers: member!(init, has_any, "headers", |it| {
            to_headers_init(&it, PREFIX, "init.headers")?
        }),
        body: member!(init, has_any, "body", |it| match it {
            Value::Null => None,
            it => Some(to_body_init(&it, PREFIX, "init.body")?),
        })
        .flatten(),
        referrer: member!(init, has_any, "referrer", |it| to_usv_string(&it)?),
        policy: member!(init, has_any, "referrerPolicy", |it| {
            one_of(&it, POLICIES, "init.referrerPolicy")?
        }),
        mode: member!(init, has_any, "mode", |it| one_of(&it, MODES, "init.mode")?),
        credentials: member!(init, has_any, "credentials", |it| {
            one_of(&it, CREDENTIALS, "init.credentials")?
        }),
        cache: member!(init, has_any, "cache", |it| {
            one_of(&it, CACHES, "init.cache")?
        }),
        redirect: member!(init, has_any, "redirect", |it| {
            one_of(&it, REDIRECTS, "init.redirect")?
        }),
        integrity: member!(init, has_any, "integrity", |it| {
            to_dom_string(&it, PREFIX, "init.integrity")?
        }),
        keepalive: member!(init, has_any, "keepalive", |it| js::to_boolean(&it)),
        signal: member!(init, has_any, "signal", |it| it).unwrap_or_default(),
        window: member!(init, has_any, "window", |it| it).unwrap_or_default(),
        duplex: member!(init, has_any, "duplex", |it| {
            one_of(&it, DUPLEXES, "init.duplex")?
        }),
        has_any,
    })
}

fn construct(call: &Call<'_>) -> Completion {
    check_new(call, NAME)?;
    require_arguments(call, 1, PREFIX)?;
    let own = create_from(call)?;
    CLASS.with(|class| constructed(call, &own, &class.prototype))
}

/// The request that `new Request(input, init)` makes, for the arguments of a call.
pub(crate) fn create_from(call: &Call<'_>) -> Completion<Instance<Request>> {
    let input = call.borrowed(0);
    let other = js::instance_behind::<Request>(input);
    let text = match other {
        Some(_) => None,
        None => Some(to_usv_string(input)?),
    };
    let mut init = to_init(call.borrowed(1))?;
    let mut settings = match (&other, text) {
        (Some(other), _) => other.settings.clone(),
        (None, text) => Settings::new(checked_url(&text.unwrap_or_else(JsString::empty))?),
    };
    if !init.window.is_nullish() {
        return Err(js::type_error("'window' option 'client' must be null"));
    }
    if init.has_any {
        settings.referrer = js::text!("about:client");
        settings.policy = "";
    }
    apply(&mut settings, &init)?;
    let signal = match (&init.signal, &other) {
        (Value::Undefined, Some(other)) => signal_of(other),
        (signal, _) => signal.clone(),
    };
    let signal = if signal.is_nullish() {
        Value::Undefined
    } else {
        follow(&signal)?
    };
    if init.mode == Some("no-cors") && !settings.is_method(&["GET", "HEAD", "POST"]) {
        let message = format!("'{} is unsupported in no-cors mode.", settings.method);
        return Err(js::type_error(&message));
    }
    if let Some(headers) = init.headers.take() {
        settings.headers.clear();
        fill(&settings.headers, headers)?;
    }
    let body = body_from(&settings, &mut init, other.as_ref())?;
    Ok(create(settings, false, signal, body))
}

/// What stands behind a request that has been checked.
fn create(
    settings: Settings,
    is_immutable: bool,
    signal: Value,
    body: Option<Body>,
) -> Instance<Request> {
    let own = Instance::new(Request {
        header: Header::new(),
        face: Face::default(),
        settings,
        is_immutable,
        headers: Link::default(),
        signal: ValueLink::default(),
        body: Slot::default(),
    });
    own.start_link_value(|it| &it.signal, signal);
    if body.is_some() {
        set_body(&own, body);
    }
    own
}

/// A request that something else has checked, whose headers can't be changed.
pub(super) fn create_checked(
    method: JsString,
    url: Address,
    headers: HeaderList,
    redirect: &JsString,
    body: Option<Body>,
) -> Instance<Request> {
    let settings = Settings {
        method,
        headers: Rc::new(headers),
        redirect: require_allowed(redirect, REDIRECTS, PREFIX).unwrap_or("follow"),
        ..Settings::new(Rc::new(url))
    };
    create(settings, true, Value::Undefined, body)
}

fn body_from(
    settings: &Settings,
    init: &mut Init,
    other: Option<&Instance<Request>>,
) -> Completion<Option<Body>> {
    let inherited = other.and_then(|it| it.body.get());
    let given = init.body.take();
    if (given.is_some() || inherited.is_some()) && settings.is_method(&["GET", "HEAD"]) {
        let message = "Request with GET/HEAD method cannot have body.";
        return Err(js::type_error(message));
    }
    let mut own = None;
    if let Some(given) = given {
        let (body, kind) = extract(given, settings.keepalive, false)?;
        own = Some(body);
        if let Some(kind) = kind
            && !settings.headers.has("content-type")
        {
            settings.headers.append("content-type", kind);
        }
    }
    let either = own.as_ref().or(inherited.as_ref());
    if either.is_some_and(|it| matches!(it.origin, Origin::Unknown)) {
        if own.is_some() && init.duplex.is_none() {
            let message = "RequestInit: duplex option is required when sending a body.";
            return Err(js::type_error(message));
        }
        if settings.mode != "same-origin" && settings.mode != "cors" {
            return Err(js::type_error(
                "If request is made from ReadableStream, mode should be \"same-origin\" or \"cors\"",
            ));
        }
    }
    let Some(inherited) = inherited.filter(|_| own.is_none()) else {
        return Ok(own);
    };
    if inherited.is_unusable() {
        return Err(js::type_error(
            "Cannot construct a Request with a Request object that has already been used.",
        ));
    }
    let identity = transform::identity()?;
    let undefined = Value::Undefined;
    let pipe = pipe::pipe(
        &inherited.stream,
        &identity.writable(),
        Prevented::default(),
        &undefined,
    )?;
    js::set_handled(&pipe);
    Ok(Some(Body {
        stream: identity.readable(),
        ..inherited
    }))
}

fn clone(call: &Call<'_>) -> Completion {
    let own = this::<Request>(call)?;
    if own.body.is_unusable() {
        return Err(js::type_error("unusable"));
    }
    let settings = own.settings.clone();
    let body = clone_body(&own)?;
    let signal = follow(&signal_of(&own))?;
    let copy = create(settings, own.is_immutable, signal, body);
    Ok(js::face(&copy).into())
}

fn checked_url(text: &JsString) -> Completion<Rc<Address>> {
    let url = address_of(text, || format!("Failed to parse URL from {text}"))?;
    if !url.get(Part::Username).is_empty() || !url.get(Part::Password).is_empty() {
        let message =
            format!("Request cannot be constructed from a URL that includes credentials: {text}");
        return Err(js::type_error(&message));
    }
    Ok(Rc::new(url))
}

fn apply(settings: &mut Settings, init: &Init) -> Completion<()> {
    if let Some(referrer) = &init.referrer {
        settings.referrer = to_referrer(referrer)?;
    }
    if init.mode == Some("navigate") {
        return Err(failure(PREFIX, "invalid request mode navigate."));
    }
    settings.policy = init.policy.unwrap_or(settings.policy);
    settings.mode = init.mode.unwrap_or(settings.mode);
    settings.credentials = init.credentials.unwrap_or(settings.credentials);
    settings.cache = init.cache.unwrap_or(settings.cache);
    if settings.cache == "only-if-cached" && settings.mode != "same-origin" {
        let message = "'only-if-cached' can be set only with 'same-origin' mode";
        return Err(js::type_error(message));
    }
    settings.redirect = init.redirect.unwrap_or(settings.redirect);
    if let Some(integrity) = &init.integrity {
        settings.integrity = integrity.clone();
    }
    settings.keepalive = init.keepalive.unwrap_or(settings.keepalive);
    if let Some(method) = &init.method {
        settings.method = checked_method(method)?;
    }
    Ok(())
}

fn to_referrer(referrer: &JsString) -> Completion<JsString> {
    if referrer.is_empty() {
        return Ok(JsString::empty());
    }
    let message = || format!("Referrer \"{referrer}\" is not a valid URL.");
    let url = address_of(referrer, message)?;
    let is_client = url.get(Part::Protocol).as_ascii() == Some("about:")
        && url.get(Part::Hostname).as_ascii() == Some("client");
    Ok(if is_client {
        CLIENT.into()
    } else {
        url.get(Part::Href)
    })
}

fn checked_method(method: &JsString) -> Completion<JsString> {
    if !is_name(method) {
        let message = format!("'{method}' is not a valid HTTP method.");
        return Err(js::type_error(&message));
    }
    let is = |name: &&&str| {
        method
            .as_ascii()
            .is_some_and(|own| own.eq_ignore_ascii_case(name))
    };
    if FORBIDDEN.iter().any(|name| is(&name)) {
        let message = format!("'{method}' HTTP method is unsupported.");
        return Err(js::type_error(&message));
    }
    let normalized = NORMALIZED.iter().find(is);
    Ok(normalized.map_or_else(|| method.clone(), |name| (*name).into()))
}

/// A signal that aborts once another one does, which keeps it alive only while something listens to
/// it.
fn follow(signal: &Value) -> Completion {
    let aborted = get!(signal, "aborted");
    let add = get!(signal, "addEventListener");
    let Value::Boolean(is_aborted) = aborted.clone() else {
        return Err(not_a_signal());
    };
    if !is_function(&add) {
        return Err(not_a_signal());
    }
    let own = js::new_abort_signal();
    if is_aborted.get() {
        js::abort_signal(&own, get!(signal, "reason"));
        return Ok(own);
    }
    if ADD_LISTENER.with(|it| js::is_strictly_equal(it, &add))
        && let Some(own) = js::events::follow_signal(signal)
    {
        return Ok(own);
    }
    // `kept` has the new signal while something listens to that.
    let kept = Object::create(None).into();
    let class = js::host_global_at(js::site!("WeakRef"))?;
    let weak = js::evaluate_new(&class, std::slice::from_ref(&own), "WeakRef")?;
    let observer = closure([&kept, &weak], |call| {
        let [kept, weak] = call.values();
        if matches!(call.borrowed(0), Value::String(it) if it.as_ascii() == Some("abort")) {
            let is_heard = js::to_number(call.borrowed(1))? > 0.0;
            let own = if is_heard {
                call!(weak, "deref")
            } else {
                Value::Undefined
            };
            put!(kept, "signal", own);
        }
        Ok(Value::Undefined)
    });
    js::events::observe(&own, observer)?;
    let listener = closure([signal, &kept, &weak], |call| {
        let [signal, kept, weak] = call.values();
        let mut own = get!(kept, "signal");
        if own.is_undefined() {
            own = call!(weak, "deref");
        }
        if !own.is_undefined() {
            js::abort_signal(&own, get!(signal, "reason"));
        }
        Ok(Value::Undefined)
    });
    let options = js::object_literal(js::literal![js::key!("once")], [true.into()]);
    call!(signal, "addEventListener", "abort", listener, options);
    Ok(own)
}

fn not_a_signal() -> js::Throw {
    js::type_error("Failed to construct 'Request': member signal is not of type AbortSignal.")
}
