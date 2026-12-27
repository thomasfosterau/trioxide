//! One call of `fetch`, over its redirects.

use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::{Rc, Weak},
};

use trioxide_ecma::{self as js, Completion, Coroutine, JsString, Value};

use super::{
    decode::Decoder,
    errors,
    exchange::{Exchange, Incoming, Received},
    referrer::{is, is_http, is_same_origin, policy_of, referrer_for},
    schemes::{Fetched, fetch_blob, fetch_data, matches},
    timing::Timing,
};
use crate::{
    common::is_instance,
    fetch::{
        body::{Body, Origin, extract_again, read_bytes},
        headers::HeaderList,
        request::Settings,
        response::{Reply, has_null_body, is_redirect},
    },
    url::{Address, Part},
    web_streams::{
        readable::{self, Source, Stream},
        reader,
    },
};

const BLOCKED_PORTS: [u16; 82] = [
    1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95, 101, 102,
    103, 104, 109, 110, 111, 113, 115, 117, 119, 123, 135, 137, 139, 143, 161, 179, 389, 427, 465,
    512, 513, 514, 515, 526, 530, 531, 532, 540, 548, 554, 556, 563, 587, 601, 636, 989, 990, 993,
    995, 1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668,
    6669, 6679, 6697, 10080,
];
const BODY_HEADERS: [&str; 5] = [
    "content-encoding",
    "content-language",
    "content-location",
    "content-type",
    "content-length",
];
const CONDITIONAL: [&str; 5] = [
    "if-modified-since",
    "if-none-match",
    "if-unmodified-since",
    "if-match",
    "if-range",
];
const MAX_REDIRECTS: usize = 20;
const MAX_CODINGS: usize = 5;

/// The body that the program reads, for whoever can abort it.
pub(super) type Shown = Rc<OnceCell<Stream>>;

pub(super) struct Run {
    /// What it starts with, until it does.
    start: RefCell<Option<Trip>>,
    /// Set once the program doesn't want the response any more.
    reason: RefCell<Option<Value>>,
    exchange: RefCell<Option<Rc<Exchange>>>,
    /// Weak, as the stream has the run.
    shown: RefCell<Weak<OnceCell<Stream>>>,
    timing: Option<Timing>,
    first: Rc<Address>,
    /// Whether it belongs on the timeline.
    is_reportable: Cell<bool>,
}

/// What the program gets to see.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tainting {
    Basic,
    Cors,
    Opaque,
}

/// A request on its way over its redirects.
struct Trip {
    run: Weak<Run>,
    settings: Settings,
    body: Option<Body>,
    /// What the body was made of.
    origin: Option<Origin>,
    urls: Vec<Rc<Address>>,
    tainting: Tainting,
}

fn failed<T>(message: &str) -> Result<T, Value> {
    Err(errors::plain(message))
}

/// The error that something thrown is, or stands for.
fn to_error(value: Value) -> Value {
    if is_instance(&value, "Error").unwrap_or(false) {
        return value;
    }
    match js::to_string(&value) {
        Ok(_) if value.is_undefined() => errors::plain(""),
        Ok(text) => errors::plain(&text.to_string()),
        Err(throw) => throw.into_value(),
    }
}

impl Run {
    pub(super) fn new(settings: Settings, body: Option<Body>) -> Rc<Self> {
        let first = Rc::clone(&settings.url);
        let headers = &settings.headers;
        for (name, value) in [("accept", "*/*"), ("accept-language", "*")] {
            if !headers.has(name) {
                headers.append(name, value);
            }
        }
        Rc::new_cyclic(|run| Self {
            start: RefCell::new(Some(Trip {
                run: Weak::clone(run),
                settings,
                body,
                origin: None,
                urls: vec![Rc::clone(&first)],
                tainting: Tainting::Basic,
            })),
            reason: RefCell::default(),
            exchange: RefCell::default(),
            shown: RefCell::default(),
            timing: Timing::start(),
            first,
            is_reportable: Cell::default(),
        })
    }

    /// Where the run puts the body that the program reads.
    pub(super) fn shown(&self) -> Shown {
        let shown = Shown::default();
        *self.shown.borrow_mut() = Rc::downgrade(&shown);
        shown
    }

    pub(super) fn abort(&self, reason: &Value, shown: &Shown) {
        if self.is_aborted() {
            return;
        }
        *self.reason.borrow_mut() = Some(reason.clone());
        let exchange = self.exchange.borrow().clone();
        if let Some(exchange) = exchange {
            exchange.abort(reason);
        }
        if let Some(stream) = shown.get() {
            readable::fail(stream, reason.clone());
        }
    }

    fn is_aborted(&self) -> bool {
        self.reason.borrow().is_some()
    }

    /// The response to show the program, or what `fetch` fails with.
    pub(super) async fn run(self: &Rc<Self>, coroutine: &Coroutine) -> Fetched {
        let trip = self.start.take();
        let mut trip = trip.ok_or_else(|| errors::plain(""))?;
        let fetched = trip.fetch(coroutine).await;
        let shown = match fetched {
            Ok((reply, body)) => trip.show(coroutine, reply, body).await,
            Err(error) => Err(error),
        };
        // As many jobs as undici takes for what needs no connection.
        for _ in 0..3 {
            let _nothing = coroutine.await_value(Value::Undefined).await;
        }
        let reason = self.reason.borrow().clone();
        if let Some(reason) = reason {
            return Err(reason);
        }
        shown.map_err(|error| errors::caused("fetch failed", to_error(error)))
    }

    /// Adds the response to the timeline, once all of it is there.
    fn report(self: &Rc<Self>) {
        if self.timing.is_none() || !self.is_reportable.replace(false) {
            return;
        }
        let own = Rc::clone(self);
        let done = js::async_function_start(|coroutine| async move {
            coroutine.await_value(Value::Undefined).await?;
            if let Some(timing) = &own.timing {
                timing.report(own.first.get(Part::Href));
            }
            Ok(Value::Undefined)
        });
        drop(done);
    }

    /// The stream of a response's body.
    fn stream(self: &Rc<Self>, body: Decoding) -> Stream {
        let body = Rc::new(body);
        let pull = {
            let (own, body) = (Rc::clone(self), Rc::clone(&body));
            js::native_closure("", move |call| {
                let stream = readable::controlled_by(call.borrowed(0));
                let (own, body) = (Rc::clone(&own), Rc::clone(&body));
                js::async_function_start(|coroutine| async move {
                    if let Some(stream) = stream {
                        own.pull(&coroutine, &body, &stream).await?;
                    }
                    Ok(Value::Undefined)
                })
            })
        };
        let cancel = {
            let own = Rc::clone(self);
            js::native_closure("", move |call| {
                let reason = call.borrowed(0);
                own.reason
                    .borrow_mut()
                    .get_or_insert_with(|| reason.clone());
                body.exchange.abort(reason);
                Ok(Value::Undefined)
            })
        };
        let source = Source::Own { pull, cancel };
        let stream = readable::create(source, 0.0, Value::Undefined, true);
        let shown = self.shown.borrow().upgrade();
        if let Some(shown) = shown {
            let _ = shown.set(stream.clone());
        }
        stream
    }

    async fn pull(
        self: &Rc<Self>,
        coroutine: &Coroutine,
        body: &Decoding,
        stream: &Stream,
    ) -> Completion<()> {
        while !self.is_aborted() {
            let bytes = match body.next(coroutine, self.timing.as_ref()).await {
                Ok(bytes) => bytes,
                Err(error) => {
                    body.exchange.abort(&error);
                    if !self.is_aborted() {
                        readable::fail(stream, errors::caused("terminated", error));
                    }
                    return Ok(());
                }
            };
            if self.is_aborted() || !stream.is_readable() {
                return Ok(());
            }
            let Some(bytes) = bytes else {
                readable::close(stream)?;
                readable::respond_to_close(stream)?;
                self.report();
                return Ok(());
            };
            let length = js::with_bytes(&bytes, <[u8]>::len).unwrap_or_default();
            if let Some(timing) = &self.timing {
                timing.add_decoded(length);
            }
            if length > 0 {
                readable::enqueue(stream, bytes)?;
                if !stream.has_room() {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}

/// A body with the decoders that its `Content-Encoding` asks for, in the order to use them.
struct Decoding {
    exchange: Rc<Exchange>,
    incoming: Rc<Incoming>,
    decoders: RefCell<Vec<Decoder>>,
}

impl Decoding {
    /// The next bytes, or nothing at the end.
    async fn next(
        &self,
        coroutine: &Coroutine,
        timing: Option<&Timing>,
    ) -> Result<Option<Value>, Value> {
        let next = self.incoming.next(coroutine).await;
        let Some(chunk) = next.map_err(js::Throw::into_value)? else {
            return Ok(None);
        };
        if let Some(timing) = timing {
            let length = js::with_bytes(&chunk, <[u8]>::len);
            timing.add_encoded(length.unwrap_or_default());
        }
        let mut decoders = self.decoders.borrow_mut();
        if decoders.is_empty() {
            return Ok(Some(chunk));
        }
        let mut bytes = js::with_bytes(&chunk, <[u8]>::to_vec).unwrap_or_default();
        for decoder in &mut *decoders {
            let mut output = Vec::new();
            decoder
                .decode(&bytes, &mut output)
                .map_err(errors::decoding)?;
            bytes = output;
        }
        Ok(Some(js::create_uint8_array(bytes).into()))
    }
}

fn decoders_of(headers: &HeaderList) -> Result<Vec<Decoder>, Value> {
    let Some(header) = headers.get(&"content-encoding".into()) else {
        return Ok(Vec::new());
    };
    let header = header.to_string().to_lowercase();
    let codings: Vec<&str> = header.split(',').collect();
    if codings.len() > MAX_CODINGS {
        let message = format!(
            "too many content-encodings in response: {}, maximum allowed is {MAX_CODINGS}",
            codings.len()
        );
        return Err(errors::plain(&message));
    }
    let decoders = codings.iter().rev().map(|it| Decoder::of(it.trim()));
    // With one that is unknown the program gets the bytes as they are.
    Ok(decoders.collect::<Option<_>>().unwrap_or_default())
}

/// Where a redirect leads, if it says so.
fn location_of(headers: &HeaderList, from: &Address) -> Result<Option<Address>, Value> {
    let Some(mut location) = headers.get(&"location".into()) else {
        return Ok(None);
    };
    let is_plain = |unit: u16| (0x20..=0x7e).contains(&unit);
    let units = location.to_units();
    if !units.iter().all(|&unit| is_plain(unit)) {
        let bytes: Vec<u8> = units.iter().map(|&it| it.to_le_bytes()[0]).collect();
        location = crate::fetch::decoded(&bytes);
    }
    let base = from.get(Part::Href);
    let mut url = Address::parse(&location, Some(&base))
        .ok_or_else(|| crate::url::invalid(Some(&location), Some(base)).into_value())?;
    let hash = from.get(Part::Hash);
    if url.get(Part::Hash).is_empty() && !hash.is_empty() {
        url.set(Part::Hash as usize, &hash.to_string());
    }
    Ok(Some(url))
}

impl Trip {
    fn url(&self) -> Rc<Address> {
        self.urls.last().unwrap_or(&self.settings.url).clone()
    }

    fn timing(run: &Rc<Run>) -> Option<&Timing> {
        run.timing.as_ref()
    }

    /// What the program sees of a response.
    async fn show(
        &self,
        coroutine: &Coroutine,
        mut reply: Reply,
        mut body: Option<Body>,
    ) -> Fetched {
        let Some(run) = self.run.upgrade() else {
            return failed("");
        };
        reply.kind = match self.tainting {
            Tainting::Basic => "basic",
            Tainting::Cors => "cors",
            Tainting::Opaque => "opaque",
        };
        if reply.urls.is_empty() {
            reply.urls.clone_from(&self.urls);
        }
        if self.settings.is_method(&["HEAD"]) || has_null_body(reply.status) {
            body = None;
        }
        if self.tainting == Tainting::Opaque {
            body = None;
            reply = Reply {
                kind: "opaque",
                status: 0,
                ..Reply::default()
            };
        }
        let integrity = self.settings.integrity.to_string();
        if !integrity.is_empty() {
            let Some(own) = body.take() else {
                return failed("");
            };
            reader::lock(&own.stream, false).map_err(js::Throw::into_value)?;
            let bytes = read_bytes(coroutine, &own.stream).await;
            let bytes = bytes.map_err(js::Throw::into_value)?;
            if !matches(&bytes, &integrity) {
                return failed("integrity mismatch");
            }
            body = Some(Body::of_bytes(bytes, true));
        }
        let is_shown = is_http(&run.first) && self.tainting != Tainting::Opaque;
        run.is_reportable.set(is_shown);
        // A body with a hash was read already.
        if body.is_none() || !integrity.is_empty() {
            run.report();
        }
        Ok((reply, body))
    }

    /// "Main fetch", again for each redirect.
    async fn fetch(&mut self, coroutine: &Coroutine) -> Fetched {
        loop {
            let url = self.url();
            let is_http = is_http(&url);
            let port = url.get(Part::Port).to_string().parse();
            if is_http && port.is_ok_and(|port| BLOCKED_PORTS.contains(&port)) {
                return failed("bad port");
            }
            let settings = &mut self.settings;
            settings.referrer = referrer_for(&settings.referrer, settings.policy, &url);
            let is_same = is_same_origin(&url, &self.urls[0]);
            if is_same && self.tainting == Tainting::Basic || is(&url, Part::Protocol, &["data:"]) {
                self.tainting = Tainting::Basic;
            } else if settings.mode == "same-origin" {
                return failed("request mode cannot be \"same-origin\"");
            } else if settings.mode == "no-cors" {
                if settings.redirect != "follow" {
                    let message = "redirect mode cannot be \"follow\" for \"no-cors\" request";
                    return failed(message);
                }
                self.tainting = Tainting::Opaque;
            } else if is_http {
                self.tainting = Tainting::Cors;
            } else {
                return failed("URL scheme must be a HTTP(S) scheme");
            }
            match url.get(Part::Protocol).as_ascii() {
                Some("http:" | "https:") => {}
                Some("about:") => return failed("about scheme is not supported"),
                Some("blob:") => return fetch_blob(&url, &self.settings),
                Some("data:") => return fetch_data(&url),
                Some("file:") => return failed("not implemented... yet..."),
                _ => return failed("unknown scheme"),
            }
            let (reply, body, incoming) = self.exchange(coroutine).await?;
            if !is_redirect(reply.status) || self.settings.redirect == "manual" {
                return Ok((reply, body));
            }
            incoming.discard();
            if self.settings.redirect == "error" {
                return failed("unexpected redirect");
            }
            let Some(next) = location_of(&reply.headers, &url)? else {
                return Ok((reply, body));
            };
            self.follow(&reply, &url, next)?;
        }
    }

    /// "HTTP-redirect fetch", but for the next request.
    fn follow(&mut self, reply: &Reply, from: &Address, url: Address) -> Result<(), Value> {
        let settings = &mut self.settings;
        if !is_http(&url) {
            return failed("URL scheme must be a HTTP(S) scheme");
        }
        if self.urls.len() > MAX_REDIRECTS {
            return failed("redirect count exceeded");
        }
        let has_credentials =
            !url.get(Part::Username).is_empty() || !url.get(Part::Password).is_empty();
        if settings.mode == "cors" && has_credentials && !is_same_origin(&url, &self.urls[0]) {
            return failed("cross origin not allowed for request mode \"cors\"");
        }
        if self.tainting == Tainting::Cors && has_credentials {
            return failed("URL cannot contain credentials for request mode \"cors\"");
        }
        let status = reply.status;
        if status != 303 && matches!(self.origin, Some(Origin::Unknown)) {
            return failed("");
        }
        let becomes_get = match status {
            301 | 302 => settings.is_method(&["POST"]),
            303 => !settings.is_method(&["GET", "HEAD"]),
            _ => false,
        };
        if becomes_get {
            settings.method = js::text!("GET");
            self.origin = None;
            for name in BODY_HEADERS {
                settings.headers.delete(name);
            }
        }
        if !is_same_origin(from, &url) {
            for name in ["authorization", "proxy-authorization", "cookie", "host"] {
                settings.headers.delete(name);
            }
        }
        if let Some(origin) = self.origin.take() {
            self.body = extract_again(origin).map_err(js::Throw::into_value)?;
        }
        self.urls.push(Rc::new(url));
        if let Some(timing) = self.run.upgrade().as_ref().and_then(Self::timing) {
            timing.redirect();
        }
        if let Some(policy) = policy_of(&reply.headers) {
            settings.policy = policy;
        }
        Ok(())
    }

    /// The headers of the request, with those that come from its other members.
    fn headers(&self) -> HeaderList {
        let settings = &self.settings;
        let headers = HeaderList::clone(&settings.headers);
        let add = |name: &str, value: &str| {
            if !headers.has(name) {
                headers.append(name, value);
            }
        };
        match &self.body {
            Some(body) => {
                if let Some(length) = body.length {
                    headers.append("content-length", length.to_string());
                }
            }
            None if settings.is_method(&["POST", "PUT"]) => headers.append("content-length", "0"),
            None => {}
        }
        if !settings.referrer.is_empty() {
            headers.append("referer", settings.referrer.clone());
        }
        headers.set("sec-fetch-mode", settings.mode);
        add("user-agent", "node");
        let is_fresh = match settings.cache {
            "no-store" | "reload" => true,
            "default" => CONDITIONAL.iter().any(|name| headers.has(name)),
            _ => false,
        };
        if is_fresh {
            add("pragma", "no-cache");
            add("cache-control", "no-cache");
        } else if settings.cache == "no-cache" {
            add("cache-control", "max-age=0");
        }
        if headers.has("range") {
            headers.append("accept-encoding", "identity");
        }
        let is_encrypted = is(&self.url(), Part::Protocol, &["https:"]);
        let codings = if is_encrypted {
            "br, gzip, deflate"
        } else {
            "gzip, deflate"
        };
        add("accept-encoding", codings);
        headers.delete("host");
        headers
    }

    /// "HTTP-network fetch".
    async fn exchange(
        &mut self,
        coroutine: &Coroutine,
    ) -> Result<(Reply, Option<Body>, Rc<Incoming>), Value> {
        let run = self.run.upgrade().ok_or(Value::Undefined)?;
        let headers = self.headers();
        let body = self.body.take();
        self.origin = body.as_ref().map(|it| it.origin.clone());
        let on_start = {
            let run = Weak::clone(&self.run);
            Box::new(move || {
                if let Some(timing) = run.upgrade().as_ref().and_then(Self::timing) {
                    timing.start_request();
                }
            })
        };
        let method = &self.settings.method;
        let exchange = Exchange::send(self.url(), method, &headers, body, on_start)?;
        *run.exchange.borrow_mut() = Some(Rc::clone(&exchange));
        let received = exchange.response(coroutine).await;
        let received = received.map_err(js::Throw::into_value)?;
        let incoming = exchange.incoming.get().cloned().ok_or(Value::Undefined)?;
        if let Some(timing) = &run.timing {
            timing.start_response();
        }
        let reply = self.reply(received);
        let will_follow = self.settings.redirect == "follow"
            && is_redirect(reply.status)
            && reply.headers.has("location");
        if will_follow {
            return Ok((reply, None, incoming));
        }
        if self.settings.is_method(&["HEAD"]) || has_null_body(reply.status) {
            incoming.discard();
            return Ok((reply, None, incoming));
        }
        if reply.status == 407 {
            return failed("proxy authentication required");
        }
        let decoders = decoders_of(&reply.headers).inspect_err(|error| exchange.abort(error))?;
        let stream = run.stream(Decoding {
            exchange,
            incoming: Rc::clone(&incoming),
            decoders: RefCell::new(decoders),
        });
        Ok((reply, Some(Body::of(stream)), incoming))
    }

    fn reply(&self, received: Received) -> Reply {
        let headers = HeaderList::default();
        for pair in received.headers.chunks(2) {
            if let [Value::String(name), Value::String(value)] = pair {
                let name: JsString = name.to_string().to_lowercase().into();
                headers.append(name, value.clone());
            }
        }
        Reply {
            status: received.status,
            status_text: received.reason,
            headers: Rc::new(headers),
            urls: self.urls.clone(),
            ..Reply::default()
        }
    }
}
