//! The older API of `node:url`: `Url`, `parse`, `resolve` and `format`.

use std::cell::Cell;

use trioxide_ecma::{
    self as js, Call, Completion, ErrorKind, JsString, Object, PropertyKey, Throw, Value,
};

use crate::{
    bytes::{Bytes, decode, encode},
    errors, warning,
};

/// The properties of a `Url`, in order.
const PARTS: [&str; 12] = [
    "protocol", "slashes", "auth", "host", "port", "hostname", "hash", "search", "query",
    "pathname", "path", "href",
];
const HOST_LIMIT: usize = 255;

/// The schemes whose URLs have `//`.
fn is_slashed(protocol: &[u8]) -> bool {
    matches!(
        protocol.strip_suffix(b":").unwrap_or(protocol),
        b"http" | b"https" | b"ftp" | b"gopher" | b"file" | b"ws" | b"wss"
    )
}

/// The scheme whose URLs have no host.
fn is_script(protocol: &[u8]) -> bool {
    protocol.strip_suffix(b":").unwrap_or(protocol) == b"javascript"
}

fn is_ipv6(hostname: &[u8]) -> bool {
    hostname.starts_with(b"[") && hostname.ends_with(b"]")
}

fn find(text: &[u8], byte: u8) -> Option<usize> {
    text.iter().position(|it| *it == byte)
}

/// An object with the parts of a URL, not always a `Url`.
struct Parts<'v>(&'v Value);

impl Parts<'_> {
    fn get(&self, name: &str) -> Completion {
        js::get_v(self.0, &name.into())
    }

    fn is_set(&self, name: &str) -> Completion<bool> {
        Ok(js::to_boolean(&self.get(name)?))
    }

    /// A part as text, which is empty for all values that are false in conditions.
    fn text(&self, name: &str) -> Completion<Vec<u8>> {
        text_or_empty(&self.get(name)?)
    }

    fn set(&self, name: &str, value: Value) -> Completion<()> {
        js::put_value(self.0, &name.into(), value)
    }

    fn set_text(&self, name: &str, text: &[u8]) -> Completion<()> {
        self.set(name, decode(text).into())
    }

    fn copy(&self, name: &str, from: &Self) -> Completion<()> {
        self.set(name, from.get(name)?)
    }

    fn call(&self, name: &'static js::Site, arguments: &[Value], source: &str) -> Completion {
        js::Method::member(self.0, name)?.call(arguments, source)
    }

    /// `path`, from the others.
    fn set_path(&self) -> Completion<()> {
        let mut path = self.text("pathname")?;
        path.extend(self.text("search")?);
        self.set_text("path", &path)
    }

    /// `href`, which comes last.
    fn finish(self) -> Completion {
        let href = self.call(js::site!("format"), &[], "this.format")?;
        self.set("href", href)?;
        Ok(self.0.clone())
    }
}

fn text_or_empty(value: &Value) -> Completion<Vec<u8>> {
    if !js::to_boolean(value) {
        return Ok(Vec::new());
    }
    Ok(Bytes::of(&js::to_string(value)?).to_vec())
}

/// `Url()`, which programs can call on their own objects.
fn construct(call: &Call<'_>) -> Completion {
    let Some(_) = call.new_target else {
        for name in PARTS {
            js::put_value(call.this, &name.into(), Value::Null)?;
        }
        return Ok(Value::Undefined);
    };
    let prototype = super::legacy_class().1;
    Ok(empty(js::prototype_for(call, &prototype)?).into())
}

fn empty(prototype: Object) -> Object {
    let url = Object::create(Some(prototype));
    for name in PARTS {
        url.literal_property(name.into(), Value::Null);
    }
    url
}

fn new_url() -> Value {
    empty(super::legacy_class().1).into()
}

/// `Url` and its prototype.
pub(super) fn make_class() -> Completion<(Object, Object)> {
    let (class, prototype) = js::native_class("Url", 0, None, construct)?;
    prototype.define_functions(&[
        ("parse", 3, parse_method),
        ("format", 0, |call| format_parts(call.this)),
        ("resolve", 1, resolve_method),
        ("resolveObject", 1, |call| {
            resolve_object(call.this, call.borrowed(0))
        }),
        ("parseHost", 0, |call| {
            parse_host(&Parts(call.this))?;
            Ok(Value::Undefined)
        }),
    ]);
    Ok((class, prototype))
}

/// `parse(url, parseQueryString, slashesDenoteHost)`.
pub(super) fn parse(call: &Call<'_>) -> Completion {
    parsed(call.borrowed(0), &[call.argument(1), call.argument(2)])
}

fn parsed(url: &Value, options: &[Value; 2]) -> Completion {
    let class = super::legacy_class().0.into();
    if js::instanceof_operator(url, &class)? {
        return Ok(url.clone());
    }
    let made = new_url();
    let [parse_query, slashes] = options.clone();
    Parts(&made).call(
        js::site!("parse"),
        &[url.clone(), parse_query, slashes],
        "parse",
    )?;
    Ok(made)
}

/// `parse` of a URL alone.
pub(super) fn parse_one(url: &Value) -> Completion {
    parsed(url, &[Value::Undefined, Value::Undefined])
}

/// The same for the arguments of `resolve`.
fn parsed_relative(url: &Value) -> Completion {
    parsed(url, &[false.into(), true.into()])
}

/// `resolve(from, to)`.
pub(super) fn resolve(call: &Call<'_>) -> Completion {
    let from = parsed_relative(call.borrowed(0))?;
    Parts(&from).call(js::site!("resolve"), &[call.argument(1)], "resolve")
}

/// `resolveObject(from, to)`.
pub(super) fn resolve_objects(call: &Call<'_>) -> Completion {
    if !js::to_boolean(call.borrowed(0)) {
        return Ok(call.argument(1));
    }
    let from = parsed_relative(call.borrowed(0))?;
    Parts(&from).call(
        js::site!("resolveObject"),
        &[call.argument(1)],
        "resolveObject",
    )
}

fn resolve_method(call: &Call<'_>) -> Completion {
    let relative = parsed_relative(call.borrowed(0))?;
    let resolved =
        Parts(call.this).call(js::site!("resolveObject"), &[relative], "resolveObject")?;
    Parts(&resolved).call(js::site!("format"), &[], "format")
}

/// `format()` of the parts that an object has.
pub(super) fn format_parts(value: &Value) -> Completion {
    let parts = Parts(value);
    let mut auth = Vec::new();
    if parts.is_set("auth")? {
        let own = js::encode_uri_component(&js::to_string(&parts.get("auth")?)?);
        let own =
            own.map_err(|_| js::coded_error(ErrorKind::Uri, "ERR_INVALID_URI", "URI malformed"))?;
        auth = format!("{}@", own.to_string().replace("%3A", ":")).into_bytes();
    }
    let mut protocol = parts.text("protocol")?;
    if !protocol.is_empty() && !protocol.ends_with(b":") {
        protocol.push(b':');
    }
    let mut pathname = replaced(parts.text("pathname")?, &[(b'#', "%23"), (b'?', "%3F")]);
    let mut hash = parts.text("hash")?;
    let own_host = parts.text("host")?;
    let hostname = parts.text("hostname")?;
    let mut host = Vec::new();
    if !own_host.is_empty() {
        host = [auth, own_host].concat();
    } else if !hostname.is_empty() {
        host = auth;
        if hostname.contains(&b':') && !is_ipv6(&hostname) {
            host.push(b'[');
            host.extend(hostname);
            host.push(b']');
        } else {
            host.extend(hostname);
        }
        if parts.is_set("port")? {
            host.push(b':');
            host.extend(parts.text("port")?);
        }
    }
    let mut search = parts.text("search")?;
    let query = parts.get("query")?;
    if query.as_object().is_some_and(|it| !it.is_callable()) {
        let query = crate::querystring::call("stringify", &[query])?;
        let query = text_or_empty(&query)?;
        if search.is_empty() && !query.is_empty() {
            search = [b"?", &*query].concat();
        }
    }
    let mut search = replaced(search, &[(b'#', "%23")]);
    let has_slashes = parts.is_set("slashes")?;
    if has_slashes || (protocol.ends_with(b":") && is_slashed(&protocol)) {
        if has_slashes || !host.is_empty() {
            if !pathname.is_empty() && !pathname.starts_with(b"/") {
                pathname.insert(0, b'/');
            }
            host.splice(0..0, *b"//");
        } else if protocol.starts_with(b"file") {
            host = b"//".to_vec();
        }
    }
    if !hash.is_empty() && !hash.starts_with(b"#") {
        hash.insert(0, b'#');
    }
    if !search.is_empty() && !search.starts_with(b"?") {
        search.insert(0, b'?');
    }
    let all = [protocol, host, pathname, search, hash].concat();
    Ok(decode(&all).into())
}

fn replaced(text: Vec<u8>, others: &[(u8, &str)]) -> Vec<u8> {
    if !text
        .iter()
        .any(|it| others.iter().any(|other| other.0 == *it))
    {
        return text;
    }
    let mut out = Vec::with_capacity(text.len() + 8);
    for byte in text {
        match others.iter().find(|other| other.0 == byte) {
            Some((_, other)) => out.extend_from_slice(other.as_bytes()),
            None => out.push(byte),
        }
    }
    out
}

/// A URL without the white space around it, and with slashes for backslashes before its query.
fn normalized(url: &JsString) -> Vec<u8> {
    let mut units = url.to_units();
    let is_space = |unit: &u16| matches!(unit, 0..=0x20 | 0xa0 | 0xfeff);
    let end = units
        .iter()
        .rposition(|it| !is_space(it))
        .map_or(0, |it| it + 1);
    let start = units.iter().position(|it| !is_space(it)).unwrap_or(end);
    let units = &mut units[start..end];
    for unit in units.iter_mut() {
        match u8::try_from(*unit) {
            Ok(b'#' | b'?') => break,
            Ok(b'\\') => *unit = b'/'.into(),
            _ => {}
        }
    }
    encode(units)
}

/// Whether text is only a path and maybe a query, without white space.
fn is_simple(text: &[u8]) -> bool {
    let is_path = text.starts_with(b"/") && !text.starts_with(b"///");
    let has_space = || {
        let units = decode(text).to_units();
        units.iter().any(|&unit| {
            char::from_u32(unit.into()).is_some_and(|it| it.is_whitespace() && it != '\u{85}')
                || unit == 0xfeff
        })
    };
    is_path && !has_space()
}

/// How long the scheme at the start is, with its colon.
fn protocol_length(text: &[u8]) -> Option<usize> {
    let end = find(text, b':').filter(|&end| end > 0)?;
    let is_valid = |byte: &u8| byte.is_ascii_alphanumeric() || b".+-".contains(byte);
    text[..end].iter().all(is_valid).then_some(end + 1)
}

/// Whether it starts like `//user@host`.
fn starts_with_user(text: &[u8]) -> bool {
    let Some(rest) = text.strip_prefix(b"//") else {
        return false;
    };
    let is_end = |byte: &u8| b"@/".contains(byte);
    let end = rest.iter().position(is_end);
    end.is_some_and(|end| {
        end > 0 && rest[end] == b'@' && rest.get(end + 1).is_some_and(|byte| !is_end(byte))
    })
}

fn empty_query() -> Value {
    Object::create(None).into()
}

fn query_of(text: &[u8], parses: bool) -> Completion {
    let text = decode(text).into();
    if parses {
        return crate::querystring::call("parse", &[text]);
    }
    Ok(text)
}

fn parse_method(call: &Call<'_>) -> Completion {
    let this = Parts(call.this);
    let input = errors::check_string(call.borrowed(0), "url")?;
    let parses_query = js::to_boolean(call.borrowed(1));
    let slashes_denote_host = js::to_boolean(call.borrowed(2));
    let text = normalized(input);
    let mut rest = &*text;
    let has_user = rest[..find(rest, b'?').unwrap_or(rest.len())].contains(&b'@');
    if !slashes_denote_host && !rest.contains(&b'#') && !has_user && is_simple(rest) {
        this.set_text("path", rest)?;
        this.set_text("href", rest)?;
        let end = find(rest, b'?');
        this.set_text("pathname", &rest[..end.unwrap_or(rest.len())])?;
        if let Some(end) = end {
            this.set_text("search", &rest[end..])?;
            this.set("query", query_of(&rest[end + 1..], parses_query)?)?;
        } else if parses_query {
            this.set("search", Value::Null)?;
            this.set("query", empty_query())?;
        }
        return Ok(call.this.clone());
    }

    let (protocol, after) = rest.split_at(protocol_length(rest).unwrap_or(0));
    let lower = protocol.to_ascii_lowercase();
    if !protocol.is_empty() {
        this.set_text("protocol", &lower)?;
        rest = after;
    }
    let is_script = is_script(&lower);
    let mut has_slashes = false;
    if slashes_denote_host || !protocol.is_empty() || starts_with_user(rest) {
        has_slashes = rest.starts_with(b"//");
        if has_slashes && !is_script {
            rest = &rest[2..];
            this.set("slashes", true.into())?;
        }
    }
    let has_host = has_slashes || (!protocol.is_empty() && !is_slashed(protocol));
    let mut own = if !is_script && has_host {
        parse_authority(&this, rest, input)?
    } else {
        rest.to_vec()
    };
    if !is_script {
        own = escaped(&own);
    }

    let hash = find(&own, b'#').unwrap_or(own.len());
    let query = find(&own[..hash], b'?');
    if hash < own.len() {
        this.set_text("hash", &own[hash..])?;
    }
    if let Some(query) = query {
        this.set_text("search", &own[query..hash])?;
        this.set("query", query_of(&own[query + 1..hash], parses_query)?)?;
    } else if parses_query {
        this.set("search", Value::Null)?;
        this.set("query", empty_query())?;
    }
    let pathname = &own[..query.unwrap_or(hash)];
    if !pathname.is_empty() {
        this.set_text("pathname", pathname)?;
    }
    if is_slashed(&lower) && this.is_set("hostname")? && !this.is_set("pathname")? {
        this.set("pathname", "/".into())?;
    }
    // For `http.request`
    if this.is_set("pathname")? || this.is_set("search")? {
        this.set_path()?;
    }
    this.finish()
}

/// Escapes what a URL can't have.
fn escaped(text: &[u8]) -> Vec<u8> {
    const ESCAPED: &[u8] = b"\t\n\r \"'<>\\^`{|}";
    let mut out = Vec::with_capacity(text.len());
    for &byte in text {
        if ESCAPED.contains(&byte) {
            out.extend(format!("%{byte:02X}").into_bytes());
        } else {
            out.push(byte);
        }
    }
    out
}

#[cold]
fn invalid_url(input: &JsString) -> Throw {
    let error = js::error_object(ErrorKind::Type, "Invalid URL");
    if let Err(error) = js::set_error_code(&error, "ERR_INVALID_URL") {
        return error;
    }
    error.define_value("input", input.clone(), js::Attributes::ALL);
    Throw::new(error.into())
}

/// Reads the user, the host and the port, and returns what comes after them.
fn parse_authority(this: &Parts<'_>, text: &[u8], input: &JsString) -> Completion<Vec<u8>> {
    let end = text.iter().position(|it| b"#/?".contains(it));
    let (authority, after) = text.split_at(end.unwrap_or(text.len()));
    let mut authority = authority.to_vec();
    authority.retain(|it| !b"\t\n\r".contains(it));
    // What is before the last `@` belongs to the user.
    let mut start = 0;
    if let Some(at) = authority.iter().rposition(|it| *it == b'@') {
        let auth = js::decode_uri_component(&decode(&authority[..at]))?;
        this.set("auth", auth.into())?;
        start = at + 1;
    }
    let stop = authority[start..]
        .iter()
        .position(|it| b" \"%';<>\\^`{|}".contains(it))
        .map_or(authority.len(), |stop| start + stop);
    this.set_text("host", &authority[start..stop])?;
    let mut rest = [&authority[stop..], after].concat();
    this.call(js::site!("parseHost"), &[], "this.parseHost")?;

    let hostname = match this.get("hostname")? {
        Value::String(hostname) => hostname,
        _ => JsString::empty(),
    };
    let mut hostname = Bytes::of(&hostname).to_vec();
    let has_ipv6 = is_ipv6(&hostname);
    if !has_ipv6 && let Some(end) = hostname.iter().position(|it| b"#/:?\\".contains(it)) {
        if hostname[end] == b':' {
            warn_of_port(input)?;
        }
        rest = [b"/", &hostname[end..], &*rest].concat();
        hostname.truncate(end);
    }
    let name = decode(&hostname);
    let mut name = if name.len() > HOST_LIMIT {
        JsString::empty()
    } else {
        name.to_lower_case()
    };
    if !name.is_empty() {
        if !has_ipv6 {
            name = to_ascii(name);
        }
        // These would let one host look like another.
        let forbidden: &[u8] = if has_ipv6 {
            b"\0\t\n\r #%/<>?@\\^|"
        } else {
            b"\0\t\n\r #%/:<>?@[\\]^|"
        };
        if name.is_empty() || Bytes::of(&name).iter().any(|it| forbidden.contains(it)) {
            return Err(invalid_url(input));
        }
    }
    let mut hostname = Bytes::of(&name).to_vec();
    let mut host = hostname.clone();
    if this.is_set("port")? {
        host.push(b':');
        host.extend(this.text("port")?);
    }
    this.set_text("host", &host)?;
    if has_ipv6 {
        hostname = hostname[1..hostname.len() - 1].to_vec();
        if !rest.starts_with(b"/") {
            rest.insert(0, b'/');
        }
    }
    this.set_text("hostname", &hostname)?;
    Ok(rest)
}

fn to_ascii(hostname: JsString) -> JsString {
    if hostname.as_ascii().is_some() {
        return hostname;
    }
    super::domain_to_ascii(&hostname)
}

fn warn_of_port(url: &JsString) -> Completion<()> {
    thread_local!(static HAS_WARNED: Cell<bool> = const { Cell::new(false) });
    if HAS_WARNED.replace(true) {
        return Ok(());
    }
    let message =
        format!("The URL {url} is invalid. Future versions of Node.js will throw an error.");
    warning::deprecated(&message.into(), &"DEP0170".into(), Value::Undefined)
}

/// `parseHost()`: `hostname` and `port` from `host`.
fn parse_host(this: &Parts<'_>) -> Completion<()> {
    let host = Bytes::of(&js::to_string(&this.get("host")?)?).to_vec();
    let mut hostname = &*host;
    if let Some(at) = host.iter().rposition(|it| *it == b':')
        && host[at + 1..].iter().all(u8::is_ascii_digit)
    {
        if at + 1 < host.len() {
            this.set_text("port", &host[at + 1..])?;
        }
        hostname = &host[..at];
    }
    if !hostname.is_empty() {
        this.set_text("hostname", hostname)?;
    }
    Ok(())
}

/// `Object.assign(target, source)`, but for a property.
fn assign(target: &Value, source: &Value, without: Option<&str>) -> Completion<()> {
    let Value::Object(_) = source else {
        return Ok(());
    };
    let without = without.map(PropertyKey::from);
    for name in js::object_names(source)? {
        let key = js::to_property_key(&name)?;
        if Some(&key) != without.as_ref() {
            js::put_value(target, &key, js::get_v(source, &key)?)?;
        }
    }
    Ok(())
}

type Segments = Vec<Vec<u8>>;

fn segments(path: &[u8]) -> Segments {
    if path.is_empty() {
        return Vec::new();
    }
    path.split(|it| *it == b'/').map(<[u8]>::to_vec).collect()
}

fn is_absolute(path: &[u8]) -> bool {
    path.starts_with(b"/")
}

/// Makes the host the first part of a path.
fn add_host(parts: &mut Segments, host: Vec<u8>) {
    match parts.first_mut() {
        Some(first) if first.is_empty() => *first = host,
        _ => parts.insert(0, host),
    }
}

/// The first part of a path becomes the host. A host such as `user@host` has a user, which only
/// URLs like those of `mailto:` have.
fn take_host(result: &Parts<'_>, host: Option<Vec<u8>>) -> Completion<()> {
    let Some(mut host) = host else {
        result.set("host", Value::Undefined)?;
        return result.set("hostname", Value::Undefined);
    };
    if find(&host, b'@').is_some_and(|at| at > 0) {
        let mut parts = host.split(|it| *it == b'@');
        let (auth, own) = (parts.next(), parts.next());
        result.set_text("auth", auth.unwrap_or_default())?;
        host = own.unwrap_or_default().to_vec();
    }
    result.set_text("host", &host)?;
    result.set_text("hostname", &host)
}

/// A relative URL with a protocol that isn't the base's.
fn change_protocol(result: Parts<'_>, relative: &Parts<'_>) -> Completion {
    let protocol = relative.text("protocol")?;
    if !is_slashed(&protocol) {
        assign(result.0, relative.0, None)?;
        return result.finish();
    }
    result.copy("protocol", relative)?;
    let is_file = matches!(&*protocol, b"file" | b"file:");
    if relative.is_set("host")? || is_file {
        result.copy("pathname", relative)?;
    } else {
        // The first part of the path is the host.
        let pathname = relative.text("pathname")?;
        let mut parts = pathname.split(|it| *it == b'/').map(<[u8]>::to_vec);
        let host = parts.find(|it| !it.is_empty());
        let mut parts: Segments = parts.collect();
        relative.set_text("host", &host.unwrap_or_default())?;
        if !relative.is_set("hostname")? {
            relative.set("hostname", JsString::empty().into())?;
        }
        if parts.first().is_none_or(|it| !it.is_empty()) {
            parts.insert(0, Vec::new());
        }
        if parts.len() < 2 {
            parts.insert(0, Vec::new());
        }
        result.set_text("pathname", &parts.join(&b'/'))?;
    }
    result.copy("search", relative)?;
    result.copy("query", relative)?;
    result.set_text("host", &relative.text("host")?)?;
    result.copy("auth", relative)?;
    let has_name = relative.is_set("hostname")?;
    let name = relative.get(if has_name { "hostname" } else { "host" })?;
    result.set("hostname", name)?;
    result.copy("port", relative)?;
    if result.is_set("pathname")? || result.is_set("search")? {
        result.set_path()?;
    }
    if !result.is_set("slashes")? {
        result.copy("slashes", relative)?;
    }
    result.finish()
}

/// Resolves `.` and `..`, and returns how many `..` are left over.
fn remove_dots(parts: &mut Segments) -> usize {
    let mut up = 0;
    for index in (0..parts.len()).rev() {
        match &*parts[index] {
            b"." => {}
            b".." => up += 1,
            _ if up == 0 => continue,
            _ => up -= 1,
        }
        parts.remove(index);
    }
    up
}

/// `resolveObject(relative)`.
fn resolve_object(base: &Value, relative: &Value) -> Completion {
    let made;
    let relative = if let Value::String(_) = relative {
        made = new_url();
        let arguments = [relative.clone(), false.into(), true.into()];
        Parts(&made).call(js::site!("parse"), &arguments, "rel.parse")?;
        Parts(&made)
    } else {
        Parts(relative)
    };
    let made = new_url();
    let result = Parts(&made);
    assign(&made, base, None)?;
    result.copy("hash", &relative)?;
    if matches!(relative.get("href")?, Value::String(href) if href.is_empty()) {
        return result.finish();
    }
    if relative.is_set("slashes")? && !relative.is_set("protocol")? {
        assign(&made, relative.0, Some("protocol"))?;
        if is_slashed(&result.text("protocol")?)
            && result.is_set("hostname")?
            && !result.is_set("pathname")?
        {
            result.set("pathname", "/".into())?;
            result.set("path", "/".into())?;
        }
        return result.finish();
    }
    if relative.is_set("protocol")?
        && !js::is_strictly_equal(&relative.get("protocol")?, &result.get("protocol")?)
    {
        return change_protocol(result, &relative);
    }
    resolve_path(result, &relative)
}

fn resolve_path(result: Parts<'_>, relative: &Parts<'_>) -> Completion {
    let (own_path, relative_path) = (result.text("pathname")?, relative.text("pathname")?);
    let is_relative_absolute = relative.is_set("host")? || is_absolute(&relative_path);
    let must_drop_dots = is_relative_absolute
        || is_absolute(&own_path)
        || (result.is_set("host")? && !relative_path.is_empty());
    let mut must_be_absolute = must_drop_dots;
    let mut parts = segments(&own_path);
    let mut relative_parts = segments(&relative_path);
    // `..` can go up to the host of a URL without slashes, so it's a part of the path here.
    let protocol = result.text("protocol")?;
    let has_host_in_path = !protocol.is_empty() && !is_slashed(&protocol);
    if has_host_in_path {
        result.set("hostname", JsString::empty().into())?;
        result.set("port", Value::Null)?;
        if result.is_set("host")? {
            add_host(&mut parts, result.text("host")?);
        }
        result.set("host", JsString::empty().into())?;
        if relative.is_set("protocol")? {
            relative.set("hostname", Value::Null)?;
            relative.set("port", Value::Null)?;
            result.set("auth", Value::Null)?;
            if relative.is_set("host")? {
                add_host(&mut relative_parts, relative.text("host")?);
            }
            relative.set("host", Value::Null)?;
        }
        let starts_empty = |parts: &Segments| parts.first().is_some_and(Vec::is_empty);
        must_be_absolute &= starts_empty(&relative_parts) || starts_empty(&parts);
    }

    let copy_query = || {
        result.copy("search", relative)?;
        result.copy("query", relative)
    };
    if is_relative_absolute {
        for name in ["host", "hostname"] {
            let own = relative.get(name)?;
            if !js::to_boolean(&own) && !matches!(own, Value::String(_)) {
                continue;
            }
            if !js::is_strictly_equal(&own, &result.get(name)?) {
                result.set("auth", Value::Null)?;
            }
            result.set(name, own)?;
            if name == "host" {
                result.copy("port", relative)?;
            }
        }
        copy_query()?;
        parts = relative_parts;
    } else if !relative_parts.is_empty() {
        parts.pop();
        parts.append(&mut relative_parts);
        copy_query()?;
    } else if !relative.get("search")?.is_nullish() {
        if has_host_in_path {
            let host = (!parts.is_empty()).then(|| parts.remove(0));
            take_host(&result, host)?;
        }
        copy_query()?;
        set_known_path(&result)?;
        return result.finish();
    }
    if parts.is_empty() {
        result.set("pathname", Value::Null)?;
        if result.is_set("search")? {
            let search = result.text("search")?;
            result.set_text("path", &[b"/", &*search].concat())?;
        } else {
            result.set("path", Value::Null)?;
        }
        return result.finish();
    }

    let last = parts.last().map_or(&[][..], |it| it);
    let ends_in_slash = last.is_empty()
        || (matches!(last, b"." | b"..")
            && (parts.len() > 1 || result.is_set("host")? || relative.is_set("host")?));
    let up = remove_dots(&mut parts);
    if !must_be_absolute && !must_drop_dots {
        parts.splice(0..0, std::iter::repeat_n(b"..".to_vec(), up));
    }
    if must_be_absolute && parts.first().is_none_or(|it| !it.is_empty()) {
        parts.insert(0, Vec::new());
    }
    if ends_in_slash && !parts.join(&b'/').ends_with(b"/") {
        parts.push(Vec::new());
    }
    let is_result_absolute = parts.first().is_some_and(Vec::is_empty);
    if has_host_in_path {
        let host = if is_result_absolute || parts.is_empty() {
            Vec::new()
        } else {
            parts.remove(0)
        };
        take_host(&result, Some(host))?;
    }
    must_be_absolute |= result.is_set("host")? && !parts.is_empty();
    if must_be_absolute && !is_result_absolute {
        parts.insert(0, Vec::new());
    }
    if parts.is_empty() {
        result.set("pathname", Value::Null)?;
        result.set("path", Value::Null)?;
    } else {
        result.set_text("pathname", &parts.join(&b'/'))?;
    }
    set_known_path(&result)?;
    if relative.is_set("auth")? {
        result.copy("auth", relative)?;
    }
    if !result.is_set("slashes")? {
        result.copy("slashes", relative)?;
    }
    result.finish()
}

fn set_known_path(result: &Parts<'_>) -> Completion<()> {
    let is_null = |name| Ok(matches!(result.get(name)?, Value::Null));
    if is_null("pathname")? && is_null("search")? {
        return Ok(());
    }
    result.set_path()
}
