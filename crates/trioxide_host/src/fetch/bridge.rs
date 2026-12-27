//! `internal/fetch/bridge`: what `internal/workers/bridge` needs to pass requests and responses
//! between a program that runs as a Cloudflare Worker and the engine around it.

use std::rc::Rc;

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Value};

use super::{
    body::{Bodied, Body, Origin},
    form_data::{self, FormData},
    headers::{self, HeaderList, Headers},
    request::{self, Request},
    response::{self, Reply, Response},
};
use crate::{
    url::{Address, Part, address_of},
    web_streams::reader,
    webidl::illegal_invocation,
};

/// Adds the headers of a list, which has names and values in turn.
fn fill(list: &HeaderList, headers: &Value) -> Completion<()> {
    for pair in js::create_list_from_array_like(headers)?.chunks(2) {
        if let [name, value] = pair {
            list.append(js::to_string(name)?, js::to_string(value)?);
        }
    }
    Ok(())
}

fn list_of(headers: &Value) -> Completion<HeaderList> {
    let list = HeaderList::default();
    fill(&list, headers)?;
    Ok(list)
}

fn pairs_of(list: &HeaderList) -> Value {
    let pairs = list.separated().into_iter();
    let pairs = pairs.map(|pair| js::create_array_from_list(pair.map(Value::String)).into());
    js::create_array_from_list(pairs).into()
}

fn url_of(value: &Value) -> Completion<Address> {
    address_of(&js::to_string(value)?, || "Invalid URL".into())
}

fn body_of(stream: &Value) -> Option<Body> {
    js::instance_behind(stream).map(Body::of)
}

/// The body of a request or response, which nothing can use again.
fn take_body(own: &dyn Bodied) -> Completion {
    let Some(body) = own.slot().get() else {
        return Ok(Value::Null);
    };
    if body.is_unusable() {
        return Err(js::type_error(
            "Body has already been used. It can only be used once. Use tee() first if you need to \
             read it twice.",
        ));
    }
    let taken = Object::new();
    if let Origin::Bytes(bytes) = &body.origin {
        reader::lock(&body.stream, false)?;
        let bytes = js::create_uint8_array(bytes.take());
        taken.define_value("bytes", bytes, Attributes::ALL);
    } else {
        let length = body.length.map_or(Value::Null, Value::from);
        taken.define_value("stream", js::face(&body.stream), Attributes::ALL);
        taken.define_value("length", length, Attributes::ALL);
    }
    Ok(taken.into())
}

fn create_request(call: &Call<'_>) -> Completion {
    let request = request::create_checked(
        js::to_string(call.borrowed(0))?,
        url_of(call.borrowed(1))?,
        list_of(call.borrowed(2))?,
        &js::to_string(call.borrowed(3))?,
        body_of(call.borrowed(4)),
    );
    Ok(js::face(&request).into())
}

/// `createResponse(status, statusText, headers, url, isRedirected, stream, extension)`.
fn create_response(call: &Call<'_>) -> Completion {
    let status = js::to_number(call.borrowed(0))?;
    let url = js::to_string(call.borrowed(3))?;
    let mut urls = Vec::new();
    if !url.is_empty() {
        let url = Rc::new(url_of(&url.into())?);
        if js::to_boolean(call.borrowed(4)) {
            urls.push(Rc::clone(&url));
        }
        urls.push(url);
    }
    #[expect(clippy::float_cmp, reason = "a status is an integer")]
    let reply = Reply {
        status: (0..600).find(|it| f64::from(*it) == status).unwrap_or(0),
        status_text: js::to_string(call.borrowed(1))?,
        headers: Rc::new(list_of(call.borrowed(2))?),
        urls,
        ..Reply::default()
    };
    let body = body_of(call.borrowed(5));
    Ok(response::create_extended(reply, body, call.argument(6)))
}

fn request_state(call: &Call<'_>) -> Completion {
    let own = js::instance_behind::<Request>(call.borrowed(0)).ok_or_else(illegal_invocation)?;
    let settings = &own.settings;
    Ok(crate::common::object([
        ("method", settings.method.clone().into()),
        ("url", settings.url.get(Part::Href).into()),
        ("headers", pairs_of(&settings.headers)),
        ("redirect", settings.redirect.into()),
        ("signal", request::signal_of(&own)),
    ])
    .into())
}

fn response_state(call: &Call<'_>) -> Completion {
    let own = js::instance_behind::<Response>(call.borrowed(0)).ok_or_else(illegal_invocation)?;
    let extension = own.extension();
    let extended = |name: &str| match &extension {
        Value::Undefined => Ok(Value::Undefined),
        extension => js::get_v(extension, &name.into()),
    };
    let reply = own.reply();
    Ok(crate::common::object([
        ("status", i32::from(reply.status).into()),
        ("statusText", reply.status_text.clone().into()),
        ("headers", pairs_of(&reply.headers)),
        ("cf", extended("cf")?),
        ("encodeBody", extended("encodeBody")?),
        ("webSocket", extended("webSocket")?),
    ])
    .into())
}

/// Gives an object of `Headers` other headers, unless it can't be changed.
fn replace_headers(call: &Call<'_>) -> Completion {
    if let Some(own) = js::instance_behind::<Headers>(call.borrowed(0))
        && !own.is_immutable
    {
        own.list.clear();
        fill(&own.list, call.borrowed(1))?;
    }
    Ok(Value::Undefined)
}

/// These functions, and the classes.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        let classes = [
            ("FormData", form_data::class()),
            ("Headers", headers::class()),
            ("Request", request::class()),
            ("Response", response::class()),
        ];
        for (name, class) in classes {
            exports.define_value(name, class, Attributes::ALL);
        }
        exports.define_functions(&[
            ("createHeaders", 1, |call| {
                let list = Rc::new(list_of(call.borrowed(0))?);
                Ok(js::face(&headers::create(list, false)).into())
            }),
            ("createRequest", 5, create_request),
            ("createResponse", 7, create_response),
            ("headerPairs", 1, |call| {
                let own = js::instance_behind::<Headers>(call.borrowed(0));
                Ok(pairs_of(&own.ok_or_else(illegal_invocation)?.list))
            }),
            ("isFormData", 1, |call| {
                let form = js::instance_behind::<FormData>(call.borrowed(0));
                Ok(form.is_some().into())
            }),
            ("replaceHeaders", 2, replace_headers),
            ("requestState", 1, request_state),
            ("responseState", 1, response_state),
            ("setExtension", 1, |call| {
                response::set_extension(call.argument(0));
                Ok(Value::Undefined)
            }),
            ("takeBody", 1, |call| {
                let value = call.borrowed(0);
                if let Some(own) = js::instance_behind::<Request>(value) {
                    return take_body(&*own);
                }
                let own = js::instance_behind::<Response>(value);
                take_body(&*own.ok_or_else(illegal_invocation)?)
            }),
        ]);
        exports
    });
    Ok(exports.into())
}
