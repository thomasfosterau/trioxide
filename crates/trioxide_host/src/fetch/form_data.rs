//! `FormData` (`XMLHttpRequest` Standard §4.3), and `multipart/form-data` (RFC 7578).

use std::cell::RefCell;

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Face, Header, Instance, JsString, Object, Value,
};

use super::decoded;
use crate::{
    access::get,
    blob,
    buffer::{self, Encoding, latin1},
    http::is_token,
    web_streams::common::{Class, Member, check_new, constructed, faces, record},
    webidl::{
        define_iterable, for_each, not_convertible, require_arguments, show_as, this, to_usv_string,
    },
};

/// What stands behind a form: names, and texts or files.
pub(crate) struct FormData {
    header: Header,
    face: Face,
    entries: RefCell<Vec<(JsString, Value)>>,
}

record!(FormData, |_own| &FACES, [], |this, links| {
    for (_, value) in &*this.entries.borrow() {
        links.any(value);
    }
});

const NAME: &str = "FormData";

thread_local! {
    static CLASS: Class = make_class();
    static ITERATORS: js::PairIterators = {
        let prototype = Object::create(Some(js::iterator_prototype()));
        let iterators = js::PairIterators::new(prototype.clone(), NAME);
        prototype.to_string_tag("FormData Iterator");
        iterators
    };
}

faces! { CLASS = FACES }

fn make_class() -> Class {
    let class = Class::new(
        NAME,
        1,
        construct,
        &[
            Member::Method("append", 2, |call| {
                let form = this::<FormData>(call)?;
                let (name, value) = to_entry(call, "append")?;
                form.append(name, value);
                Ok(Value::Undefined)
            }),
            Member::Method("delete", 1, |call| {
                let (form, name) = named(call, "FormData.delete")?;
                let kept = form.others(&name);
                let _old = form.entries.replace(kept);
                Ok(Value::Undefined)
            }),
            Member::Method("get", 1, |call| {
                let (form, name) = named(call, "FormData.get")?;
                let first = form.values(&name).into_iter().next();
                Ok(first.unwrap_or(Value::Null))
            }),
            Member::Method("getAll", 1, |call| {
                let (form, name) = named(call, "FormData.getAll")?;
                Ok(js::create_array_from_list(form.values(&name)).into())
            }),
            Member::Method("has", 1, |call| {
                let (form, name) = named(call, "FormData.has")?;
                let entries = form.entries.borrow();
                Ok(entries.iter().any(|(own, _)| *own == name).into())
            }),
            Member::Method("set", 2, set),
        ],
        show,
    );
    let methods: [js::Code; 4] = [
        |call| iterate(call, 0),
        |call| iterate(call, 1),
        |call| iterate(call, 2),
        |call| {
            let form = this::<FormData>(call)?;
            for_each(call, NAME, |index| form.at(index))
        },
    ];
    define_iterable(&class.prototype, methods);
    js::set_clone_steps(&class.prototype, Value::Null);
    class.tagged(NAME)
}

pub(super) fn class() -> Object {
    CLASS.with(|it| it.constructor.clone())
}

/// An empty form.
pub(crate) fn create() -> Instance<FormData> {
    Instance::new(FormData {
        header: Header::new(),
        face: Face::default(),
        entries: RefCell::default(),
    })
}

fn construct(call: &Call<'_>) -> Completion {
    check_new(call, NAME)?;
    if !call.borrowed(0).is_undefined() {
        let prefix = "FormData constructor";
        return Err(not_convertible(prefix, "Argument 1", &["undefined"]));
    }
    CLASS.with(|class| constructed(call, &create(), &class.prototype))
}

#[cfg(feature = "workers")]
impl FormData {
    pub(crate) fn all(&self) -> Vec<(JsString, Value)> {
        self.entries.borrow().clone()
    }
}

/// The form and the name that a call has.
fn named(call: &Call<'_>, prefix: &str) -> Completion<(Instance<FormData>, JsString)> {
    let form = this(call)?;
    require_arguments(call, 1, prefix)?;
    Ok((form, to_usv_string(call.borrowed(0))?))
}

fn iterate(call: &Call<'_>, part: u32) -> Completion {
    let form = this::<FormData>(call)?;
    Ok(ITERATORS.with(|it| it.over(part, move |index| form.at(index))))
}

/// The entry that a call has as arguments.
fn to_entry(call: &Call<'_>, method: &str) -> Completion<(JsString, Value)> {
    require_arguments(call, 2, &format!("FormData.{method}"))?;
    let value = call.borrowed(1);
    let has_filename = call.arguments.len() == 3;
    if !blob::is_blob(value) {
        if has_filename {
            let message = format!(
                "Failed to execute '{method}' on 'FormData': parameter 2 is not of type 'Blob'"
            );
            return Err(js::type_error(&message));
        }
        let name = to_usv_string(call.borrowed(0))?;
        return Ok((name, to_usv_string(value)?.into()));
    }
    let mut file = value.clone();
    if !blob::is_file(value) {
        let kind = js::to_string(&get!(value, "type"))?;
        file = blob::create_file(value, "blob".into(), &kind.to_string(), None);
    }
    if has_filename {
        let name = to_usv_string(call.borrowed(2))?;
        let kind = js::to_string(&get!(&file, "type"))?;
        let last_modified = js::to_number(&get!(&file, "lastModified"))?;
        file = blob::create_file(&file, name, &kind.to_string(), Some(last_modified));
    }
    Ok((to_usv_string(call.borrowed(0))?, file))
}

fn set(call: &Call<'_>) -> Completion {
    let form = this::<FormData>(call)?;
    let (name, value) = to_entry(call, "set")?;
    form.note(&value);
    let mut entries = form.entries.borrow_mut();
    let first = entries.iter().position(|(own, _)| *own == name);
    let Some(first) = first else {
        entries.push((name, value));
        return Ok(Value::Undefined);
    };
    let mut index = 0;
    let removed: Vec<_> = entries
        .extract_if(.., |(own, _)| {
            index += 1;
            index - 1 > first && *own == name
        })
        .collect();
    let old = std::mem::replace(&mut entries[first].1, value);
    // Dropping a value may run code.
    drop(entries);
    drop((removed, old));
    Ok(Value::Undefined)
}

fn show(call: &Call<'_>) -> Completion {
    let form = this::<FormData>(call)?;
    let state = Object::new();
    let mut names: Vec<JsString> = Vec::new();
    for (name, _) in &*form.entries.borrow() {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    for name in names {
        let mut values = form.values(&name);
        let shown = if values.len() == 1 {
            values.remove(0)
        } else {
            js::create_array_from_list(values).into()
        };
        state.define_value(&name, shown, Attributes::ALL);
    }
    show_as(call, NAME, &state, None)
}

impl FormData {
    fn at(&self, index: usize) -> Option<(Value, Value)> {
        let entries = self.entries.borrow();
        let (name, value) = entries.get(index)?;
        Some((name.clone().into(), value.clone()))
    }

    fn values(&self, name: &JsString) -> Vec<Value> {
        let entries = self.entries.borrow();
        let own = entries.iter().filter(|(own, _)| own == name);
        own.map(|(_, value)| value.clone()).collect()
    }

    /// The entries with other names.
    fn others(&self, name: &JsString) -> Vec<(JsString, Value)> {
        let entries = self.entries.borrow();
        let others = entries.iter().filter(|(own, _)| own != name);
        others.cloned().collect()
    }
}

/// Adding to a form.
pub(crate) trait Append {
    /// Adds a text or a file.
    fn append(&self, name: JsString, value: Value);
}

impl Append for Instance<FormData> {
    fn append(&self, name: JsString, value: Value) {
        self.note(&value);
        self.entries.borrow_mut().push((name, value));
    }
}

/// A part of a body: bytes or a file.
pub(super) enum Part {
    Bytes(Vec<u8>),
    File(Value),
}

fn escape(text: &str) -> String {
    text.replace('\n', "%0A")
        .replace('\r', "%0D")
        .replace('"', "%22")
}

fn with_line_feeds(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n")
}

/// The parts of the body that a form is, and its type.
pub(super) fn to_multipart(form: &FormData) -> Completion<(Vec<Part>, String)> {
    let random = js::host_global_at(js::site!("Math"))?;
    let random = js::Method::member(&random, js::site!("random"))?.call(&[], "Math.random")?;
    let boundary = format!(
        "----formdata-undici-0{:011}",
        (js::to_number(&random)? * 1e11).floor()
    );
    let prefix = format!("--{boundary}\r\nContent-Disposition: form-data");
    let mut parts = Vec::new();
    let entries = form.entries.borrow().clone();
    for (name, value) in entries {
        let start = format!(
            "{prefix}; name=\"{}\"",
            escape(&with_line_feeds(&name.to_string()))
        );
        if let Value::String(text) = &value {
            let text = with_line_feeds(&text.to_string());
            parts.push(Part::Bytes(format!("{start}\r\n\r\n{text}\r\n").into()));
            continue;
        }
        let filename = js::to_string(&get!(&value, "name"))?.to_string();
        let filename = if filename.is_empty() {
            filename
        } else {
            format!("; filename=\"{}\"", escape(&filename))
        };
        let mut kind = js::to_string(&get!(&value, "type"))?.to_string();
        if kind.is_empty() {
            kind.push_str("application/octet-stream");
        }
        let head = format!("{start}{filename}\r\nContent-Type: {kind}\r\n\r\n");
        parts.push(Part::Bytes(head.into()));
        parts.push(Part::File(value));
        parts.push(Part::Bytes(b"\r\n".to_vec()));
    }
    parts.push(Part::Bytes(format!("--{boundary}--\r\n").into()));
    Ok((parts, format!("multipart/form-data; boundary={boundary}")))
}

fn find(bytes: &[u8], search: &[u8], from: usize) -> Option<usize> {
    let rest = bytes.get(from..)?;
    let mut windows = rest.windows(search.len());
    windows.position(|it| it == search).map(|at| from + at)
}

/// Parses a body, or returns nothing if it is malformed.
pub(super) fn parse_multipart(
    bytes: &[u8],
    boundary: &str,
) -> Completion<Option<Instance<FormData>>> {
    let delimiter = format!("--{boundary}").into_bytes();
    let end_of_part = [b"\r\n", &*delimiter].concat();
    let mut text = bytes;
    while let Some(rest) = text.strip_suffix(b"\r\n") {
        text = rest;
    }
    let form = create();
    let mut at = 0;
    let starts = |at: usize, with: &[u8]| text.get(at..).is_some_and(|it| it.starts_with(with));
    while starts(at, b"\r\n") {
        at += 2;
    }
    loop {
        if !starts(at, &delimiter) {
            return Ok(None);
        }
        at += delimiter.len();
        if at + 2 == text.len() && text.ends_with(b"--") {
            return Ok(Some(form));
        }
        if !starts(at, b"\r\n") {
            return Ok(None);
        }
        let Some(part) = Head::parse(text, at + 2) else {
            return Ok(None);
        };
        let Some(end) = find(text, &end_of_part, part.end) else {
            return Ok(None);
        };
        let mut content = text[part.end..end].to_vec();
        if part.is_base64 {
            content = buffer::encode(&latin1(&content), Encoding::Base64);
        }
        let value = match part.filename {
            None => decoded(&content).into(),
            Some(filename) => {
                let kind = part.kind.unwrap_or_else(|| "text/plain".into());
                let content = blob::of_bytes(content, "");
                blob::create_file(&content, filename, &kind.to_string(), None)
            }
        };
        form.append(part.name, value);
        at = end + 2;
    }
}

/// The headers of a part.
struct Head {
    name: JsString,
    filename: Option<JsString>,
    kind: Option<JsString>,
    is_base64: bool,
    /// Where the content starts.
    end: usize,
}

impl Head {
    fn parse(text: &[u8], start: usize) -> Option<Self> {
        let mut names = None;
        let (mut kind, mut is_base64) = (None, false);
        let mut at = start;
        loop {
            let end = find(text, b"\r\n", at)?;
            if end == at {
                break;
            }
            let line = &text[at..end];
            let colon = line.iter().position(|byte| *byte == b':')?;
            let (name, value) = (trim(&line[..colon]), trim(&line[colon + 1..]));
            let name = std::str::from_utf8(name).ok().filter(|it| is_token(it))?;
            match name.to_ascii_lowercase().as_str() {
                "content-disposition" => names = Some(read_disposition(value)?),
                "content-type" => kind = Some(latin1(value)),
                "content-transfer-encoding" => is_base64 = value == b"base64",
                _ => {}
            }
            at = end + 2;
        }
        let (name, filename) = names?;
        Some(Self {
            name,
            filename,
            kind,
            is_base64,
            end: at + 2,
        })
    }
}

/// The name and the name of the file that a part has.
fn read_disposition(value: &[u8]) -> Option<(JsString, Option<JsString>)> {
    let quoted = |text: &[u8]| {
        let end = text.iter().position(|byte| *byte == b'"')?;
        Some((unescape(&text[..end]), end + 1))
    };
    let rest = value.strip_prefix(b"form-data; name=\"")?;
    let (name, length) = quoted(rest)?;
    let Some(rest) = rest[length..].strip_prefix(b"; filename") else {
        return Some((name, None));
    };
    let rest = rest.strip_prefix(b"*").unwrap_or(rest);
    let (filename, _) = quoted(rest.strip_prefix(b"=\"")?)?;
    Some((name, Some(filename)))
}

fn trim(text: &[u8]) -> &[u8] {
    let is_other = |byte: &u8| !matches!(byte, b'\t' | b' ');
    let Some(start) = text.iter().position(is_other) else {
        return &[];
    };
    let end = text.iter().rposition(is_other).map_or(0, |end| end + 1);
    &text[start..end]
}

fn unescape(text: &[u8]) -> JsString {
    let text = decoded(text);
    if !text.to_units().contains(&u16::from(b'%')) {
        return text;
    }
    let mut text = text.to_string();
    for (code, char) in [
        ("%0A", "\n"),
        ("%0a", "\n"),
        ("%0D", "\r"),
        ("%0d", "\r"),
        ("%22", "\""),
    ] {
        text = text.replace(code, char);
    }
    text.into()
}
