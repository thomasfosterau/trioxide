//! `Response` (Fetch Standard §5.5).

use std::{cell::RefCell, rc::Rc};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Face, Header, Instance, JsString, Link, Nullable,
    Object, Value, ValueLink,
};

use super::{
    body::{self, Bodied, Body, Slot, clone_body, extract, set_body, to_body_init},
    headers::{self, HeaderList, Headers, HeadersInit, fill, to_headers_init},
};
use crate::{
    access::{call, get, is},
    http::is_value,
    url::{Address, Part, address_of},
    web_streams::common::{Class, Member, check_new, constructed, faces, record},
    webidl::{
        failure, require_arguments, require_dictionary, show_as, this, to_byte_string, to_integer,
        to_usv_string,
    },
};

const NULL_BODY: [u16; 4] = [101, 204, 205, 304];
const REDIRECTS: [u16; 5] = [301, 302, 303, 307, 308];

pub(crate) fn has_null_body(status: u16) -> bool {
    NULL_BODY.contains(&status)
}

pub(crate) fn is_redirect(status: u16) -> bool {
    REDIRECTS.contains(&status)
}

/// What a response says.
#[derive(Clone)]
pub(crate) struct Reply {
    pub(crate) kind: &'static str,
    pub(crate) status: u16,
    pub(crate) status_text: JsString,
    pub(crate) headers: Rc<HeaderList>,
    pub(crate) urls: Vec<Rc<Address>>,
}

impl Default for Reply {
    fn default() -> Self {
        Self {
            kind: "default",
            status: 200,
            status_text: JsString::empty(),
            headers: Rc::default(),
            urls: Vec::new(),
        }
    }
}

/// What stands behind a `Response`.
pub(crate) struct Response {
    header: Header,
    face: Face,
    reply: Reply,
    /// Whether its headers can't be changed.
    is_immutable: bool,
    /// Its `headers`, once something asks for them.
    headers: Link<Headers>,
    /// What the options that only the target has say, if it has any.
    extension: ValueLink,
    body: Slot,
}

record!(Response, |_own| &FACES, [extension], |this, links| {
    links.link(&this.headers);
    this.body.trace(links);
});

impl Bodied for Response {
    fn slot(&self) -> &Slot {
        &self.body
    }

    fn header_list(&self) -> &HeaderList {
        &self.reply.headers
    }
}

const NAME: &str = "Response";

thread_local! {
    static CLASS: Class = make_class();
    /// `(init, status)`: returns what a target's own options for a response say.
    static EXTEND: RefCell<Option<Value>> = const { RefCell::new(None) };
}

faces! { CLASS = FACES }

macro_rules! getter {
    ($name:literal, |$own:ident| $value:expr) => {
        Member::Get($name, |call| {
            let $own = this::<Response>(call)?;
            Ok($value.into())
        })
    };
}

const SHOWN: [&str; 9] = [
    "status",
    "statusText",
    "headers",
    "body",
    "bodyUsed",
    "ok",
    "redirected",
    "type",
    "url",
];

fn make_class() -> Class {
    let mut members = vec![
        getter!("type", |own| own.reply.kind),
        getter!("url", |own| own.reply.url()),
        getter!("redirected", |own| own.reply.urls.len() > 1),
        getter!("status", |own| i32::from(own.reply.status)),
        getter!("ok", |own| (200..300).contains(&own.reply.status)),
        getter!("statusText", |own| own.reply.status_text.clone()),
        getter!("headers", |own| js::face(&headers_of(&own))),
        Member::Get("body", |call| Ok(this::<Response>(call)?.body.stream())),
        getter!("bodyUsed", |own| own.body.is_read()),
        Member::Method("clone", 0, clone),
    ];
    members.extend(body::members::<Response>());
    let class = Class::new(NAME, 0, construct, &members, |call| {
        let properties = Object::new();
        for name in SHOWN {
            let value = js::get_v(call.this, &name.into())?;
            properties.define_value(name, value, Attributes::ALL);
        }
        show_as(call, NAME, &properties, Some(2.0))
    });
    class.constructor.define_functions(&[
        ("error", 0, |_| {
            let reply = Reply {
                kind: "error",
                status: 0,
                ..Reply::default()
            };
            Ok(js::face(&create(reply, true, None)).into())
        }),
        ("json", 1, json),
        ("redirect", 1, redirect),
    ]);
    js::set_clone_steps(&class.prototype, Value::Null);
    class.tagged(NAME)
}

pub(crate) fn class() -> Object {
    CLASS.with(|it| it.constructor.clone())
}

impl Reply {
    /// The last URL without its hash.
    fn url(&self) -> JsString {
        let Some(url) = self.urls.last() else {
            return JsString::empty();
        };
        let href = url.get(Part::Href);
        let end = href.len() - url.get(Part::Hash).len();
        let has_sign = end > 0 && href.code_unit_at(end - 1) == Some(b'#'.into());
        href.substring(0, end - usize::from(has_sign))
    }
}

fn headers_of(own: &Instance<Response>) -> Instance<Headers> {
    if let Some(headers) = own.headers.get().object() {
        return headers.clone();
    }
    let headers = headers::create(Rc::clone(&own.reply.headers), own.is_immutable);
    own.link(|it| &it.headers, Nullable::of(headers.clone()));
    headers
}

/// What stands behind a response.
pub(crate) fn create(reply: Reply, is_immutable: bool, body: Option<Body>) -> Instance<Response> {
    let own = Instance::new(Response {
        header: Header::new(),
        face: Face::default(),
        reply,
        is_immutable,
        headers: Link::default(),
        extension: ValueLink::default(),
        body: Slot::default(),
    });
    if body.is_some() {
        set_body(&own, body);
    }
    own
}

/// Web IDL's `ResponseInit`.
struct Init {
    headers: Option<HeadersInit>,
    status: f64,
    status_text: JsString,
    extension: Value,
}

fn to_init(init: &Value) -> Completion<Init> {
    let mut own = Init {
        headers: None,
        status: 200.0,
        status_text: JsString::empty(),
        extension: Value::Undefined,
    };
    if init.is_nullish() {
        return Ok(own);
    }
    require_dictionary(init, "undefined")?;
    let headers = get!(init, "headers");
    if !headers.is_undefined() {
        own.headers = Some(to_headers_init(&headers, "undefined", "undefined.headers")?);
    }
    let status = get!(init, "status");
    if !status.is_undefined() {
        own.status = to_integer(&status, 16)?;
    }
    let text = get!(init, "statusText");
    if !text.is_undefined() {
        own.status_text = to_byte_string(&text, "undefined", "undefined.statusText")?;
    }
    let extend = EXTEND.with_borrow(Clone::clone);
    if let Some(extend) = extend {
        let arguments = [init.clone(), own.status.into()];
        own.extension = js::call(&extend, &Value::Undefined, &arguments)?;
    }
    Ok(own)
}

/// "Initialize a response".
fn initialize(
    init: Init,
    content: Option<(Body, Option<JsString>)>,
) -> Completion<Instance<Response>> {
    #[expect(clippy::float_cmp, reason = "it is an integer")]
    let is_upgrade =
        !init.extension.is_undefined() && is!(&init.extension, "webSocket") && init.status == 101.0;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it is within the range"
    )]
    let status = match init.status {
        status if is_upgrade || (200.0..=599.0).contains(&status) => status as u16,
        _ => {
            let message = "init[\"status\"] must be in the range of 200 to 599, inclusive.";
            return Err(js::range_error(message));
        }
    };
    if !is_value(&init.status_text) {
        return Err(js::type_error("Invalid statusText"));
    }
    let reply = Reply {
        status,
        status_text: init.status_text,
        ..Reply::default()
    };
    if let Some(headers) = init.headers {
        fill(&reply.headers, headers)?;
    }
    let mut body = None;
    if let Some((own, kind)) = content {
        if has_null_body(status) {
            let message = format!("Invalid response status code {status}");
            return Err(failure("Response constructor", &message));
        }
        if let Some(kind) = kind
            && !reply.headers.has("content-type")
        {
            reply.headers.append("content-type", kind);
        }
        body = Some(own);
    }
    let own = create(reply, false, body);
    own.start_link_value(|it| &it.extension, init.extension);
    Ok(own)
}

fn construct(call: &Call<'_>) -> Completion {
    check_new(call, NAME)?;
    let content = match call.borrowed(0) {
        Value::Undefined | Value::Null => None,
        body => Some(to_body_init(body, "undefined", "undefined")?),
    };
    let init = to_init(call.borrowed(1))?;
    let content = content.map(|it| extract(it, false, true)).transpose()?;
    let own = initialize(init, content)?;
    CLASS.with(|class| constructed(call, &own, &class.prototype))
}

fn json(call: &Call<'_>) -> Completion {
    require_arguments(call, 1, "Response.json")?;
    let init = call.borrowed(1);
    let own = to_init(init)?;
    let json = js::host_global_at(js::site!("JSON"))?;
    let Value::String(text) = call!(&json, "stringify", call.argument(0)) else {
        return Err(js::type_error("Value is not JSON serializable"));
    };
    if matches!(init, Value::Null) {
        let message = "Cannot read properties of null (reading 'status')";
        return Err(js::type_error(message));
    }
    let body = Body::of_bytes(text.to_utf8().into_owned(), true);
    let content = (body, Some("application/json".into()));
    Ok(js::face(&initialize(own, Some(content))?).into())
}

fn redirect(call: &Call<'_>) -> Completion {
    require_arguments(call, 1, "Response.redirect")?;
    let text = to_usv_string(call.borrowed(0))?;
    let code = match call.borrowed(1) {
        Value::Undefined => 302.0,
        status => to_integer(status, 16)?,
    };
    let location = address_of(&text, || format!("Failed to parse URL from {text}"))?;
    #[expect(clippy::float_cmp, reason = "it is an integer")]
    let status = REDIRECTS.into_iter().find(|it| f64::from(*it) == code);
    let Some(status) = status else {
        let message = format!("Invalid status code {}", js::to_string(&code.into())?);
        return Err(js::range_error(&message));
    };
    let reply = Reply {
        status,
        ..Reply::default()
    };
    reply.headers.append("location", location.get(Part::Href));
    Ok(js::face(&create(reply, true, None)).into())
}

fn clone(call: &Call<'_>) -> Completion {
    let own = this::<Response>(call)?;
    if own.body.is_unusable() {
        return Err(failure("Response.clone", "Body has already been consumed."));
    }
    let body = clone_body(&own)?;
    let reply = Reply {
        headers: Rc::new(HeaderList::clone(&own.reply.headers)),
        ..own.reply.clone()
    };
    let copy = create(reply, own.is_immutable, body);
    copy.start_link_value(|it| &it.extension, own.extension.get());
    Ok(js::face(&copy).into())
}

/// `setExtension(callback)`.
#[cfg(feature = "workers")]
pub(crate) fn set_extension(callback: Value) {
    let _old = EXTEND.replace(Some(callback));
}

/// A response that the target made, with what it says of its own.
#[cfg(feature = "workers")]
pub(crate) fn create_extended(reply: Reply, body: Option<Body>, extension: Value) -> Value {
    let own = create(reply, true, body);
    own.start_link_value(|it| &it.extension, extension);
    js::face(&own).into()
}

#[cfg(feature = "workers")]
impl Response {
    pub(crate) fn reply(&self) -> &Reply {
        &self.reply
    }

    pub(crate) fn extension(&self) -> Value {
        self.extension.get()
    }
}
