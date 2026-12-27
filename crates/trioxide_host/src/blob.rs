//! `Blob` and `File` (<https://w3c.github.io/FileAPI>), whose bytes are in parts, as they were
//! given. `node:buffer` has them too, if a program asks it for them, so programs that only use
//! Buffer don't get streams with it.

#[cfg(feature = "fs_blob")]
pub mod files;
mod parts;
mod reading;
#[cfg(feature = "object_urls")]
pub mod urls;

use std::rc::Rc;

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, Face, Header, Instance, JsString, Object,
    Throw, Value,
};

#[cfg(any(feature = "fs_blob", feature = "workers"))]
pub(crate) use self::parts::{Read, Source};
use self::{
    parts::{Part, Sent, number, uint8_array},
    reading::{Finish, Reading},
};
use crate::{
    errors::invalid_type,
    web_streams::common::{
        Class, Member, check_new, constructed, faces, invalid_state, invalid_this, invalid_value,
        promised, record, show_as, this,
    },
};

/// What a `File` has besides its bytes.
struct Named {
    name: JsString,
    last_modified: f64,
}

/// What stands behind a `Blob` or a `File`.
pub(crate) struct Blob {
    header: Header,
    face: Face,
    parts: Vec<Part>,
    size: usize,
    kind: JsString,
    file: Option<Named>,
}

record!(
    Blob,
    |own| if own.file.is_some() {
        &FILE_FACES
    } else {
        &BLOB_FACES
    },
    [],
    |_this, _links| {}
);

const BLOB: &str = "Blob";
const FILE: &str = "File";

thread_local! {
    static BLOBS: Class = blob_class();
    static FILES: Class = file_class();
}

faces! {
    BLOBS = BLOB_FACES,
    FILES = FILE_FACES,
}

impl Blob {
    fn new(parts: Vec<Part>, kind: JsString, file: Option<Named>) -> Instance<Self> {
        Instance::new(Self {
            header: Header::new(),
            face: Face::default(),
            size: parts.iter().map(Part::len).sum(),
            parts,
            kind,
            file,
        })
    }

    fn size(&self) -> Value {
        number(self.size).into()
    }

    fn check_cloneable(&self) -> Completion<()> {
        if self.parts.iter().all(Part::is_in_memory) {
            return Ok(());
        }
        Err(invalid_state("File-backed Blobs are not cloneable"))
    }

    /// A blob that shares its bytes. A copy of a file is only a blob, as in Node.
    fn copy(&self) -> Completion<Instance<Self>> {
        self.check_cloneable()?;
        Ok(Self::new(self.parts.clone(), self.kind.clone(), None))
    }
}

/// A blob of parts, as an object.
fn create(parts: Vec<Part>, kind: JsString) -> Value {
    js::face(&Blob::new(parts, kind, None)).into()
}

/// A blob whose bytes something else has.
#[cfg(any(feature = "fs_blob", feature = "workers"))]
pub(crate) fn of_source(source: Option<Rc<dyn Source>>, kind: JsString) -> Value {
    create(source.into_iter().map(Part::Source).collect(), kind)
}

/// `new Blob([bytes], { type })`.
#[cfg(feature = "fetch")]
pub(crate) fn of_bytes(bytes: Vec<u8>, kind: &str) -> Value {
    create(vec![Part::Bytes(Sent::new(bytes))], normal_type(kind))
}

/// The bytes of a blob, or where they are.
#[cfg(feature = "workers")]
pub(crate) enum Content<'b> {
    Bytes(&'b [u8]),
    Source(&'b dyn Source),
}

/// What a blob is made of: its type, and the name and time of a `File`.
#[cfg(feature = "workers")]
pub(crate) struct Taken<T> {
    pub(crate) parts: Vec<T>,
    pub(crate) kind: JsString,
    pub(crate) file: Option<(JsString, f64)>,
}

/// Takes a blob apart, unless `value` isn't one.
#[cfg(feature = "workers")]
pub(crate) fn take_apart<T>(
    value: &Value,
    convert: impl Fn(Content<'_>) -> Completion<T>,
) -> Completion<Option<Taken<T>>> {
    let Some(blob) = blob_behind(value) else {
        return Ok(None);
    };
    let parts = blob.parts.iter().map(|part| {
        convert(match part {
            Part::Bytes(own) => Content::Bytes(own.get()),
            Part::Source(own) => Content::Source(&**own),
        })
    });
    Ok(Some(Taken {
        parts: parts.collect::<Completion<_>>()?,
        kind: blob.kind.clone(),
        file: blob
            .file
            .as_ref()
            .map(|it| (it.name.clone(), it.last_modified)),
    }))
}

/// Whether a value is a `Blob`.
#[cfg(feature = "fetch")]
pub(crate) fn is_blob(value: &Value) -> bool {
    blob_behind(value).is_some()
}

/// Whether a value is a `File`.
#[cfg(feature = "fetch")]
pub(crate) fn is_file(value: &Value) -> bool {
    blob_behind(value).is_some_and(|it| it.file.is_some())
}

/// `new File([content], name, { type, lastModified })`, where `content` is a blob, and without
/// `last_modified` that is now.
#[cfg(feature = "fetch")]
pub(crate) fn create_file(
    content: &Value,
    name: JsString,
    kind: &str,
    last_modified: Option<f64>,
) -> Value {
    let parts = blob_behind(content).map_or_else(Vec::new, |it| it.parts.clone());
    let file = Named {
        name,
        last_modified: last_modified.unwrap_or_else(js::now),
    };
    js::face(&Blob::new(parts, normal_type(kind), Some(file))).into()
}

fn blob_behind(value: &Value) -> Option<Instance<Blob>> {
    js::instance_behind(value)
}

fn this_blob(call: &Call<'_>) -> Completion<Instance<Blob>> {
    this(call, BLOB)
}

/// The result of a method that reads all bytes.
fn read_all(call: &Call<'_>, finish: Option<Finish>) -> Completion {
    promised(this_blob(call).map(|blob| reading::read_all(&blob.parts, blob.size, finish)))
}

/// The type of a blob, which is nothing if it has other characters than those of ASCII that show.
fn checked_type(value: &Value) -> Completion<JsString> {
    Ok(normal_type(&js::to_string(value)?.to_string()))
}

fn normal_type(text: &str) -> JsString {
    let is_shown = text.bytes().all(|it| matches!(it, 0x20..=0x7e));
    if is_shown {
        text.to_ascii_lowercase().into()
    } else {
        "".into()
    }
}

/// Web IDL's conversion to `long long`, and what that is of a blob of `size` bytes.
fn place(value: &Value, size: usize) -> Completion<usize> {
    let own = js::to_number(value)?.trunc();
    let size = number(size);
    let place = if !own.is_finite() {
        0.0
    } else if own < 0.0 {
        (size + own).max(0.0)
    } else {
        own.min(size)
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it is a whole number within the blob"
    )]
    Ok(place as usize)
}

fn slice(call: &Call<'_>) -> Completion {
    let blob = this_blob(call)?;
    let first = match call.borrowed(0) {
        Value::Undefined => 0,
        start => place(start, blob.size)?,
    };
    let last = match call.borrowed(1) {
        Value::Undefined => blob.size,
        end => place(end, blob.size)?,
    };
    let kind = match call.borrowed(2) {
        Value::Undefined => "".into(),
        kind => checked_type(kind)?,
    };
    let mut taken = Vec::new();
    let mut at = 0;
    for part in &blob.parts {
        let from = first.saturating_sub(at);
        let to = last.saturating_sub(at).min(part.len());
        if from < to {
            taken.push(part.slice(from, to)?);
        }
        at += part.len();
    }
    Ok(create(taken, kind))
}

fn is_too_deep(call: &Call<'_>) -> bool {
    matches!(call.borrowed(0), Value::Number(depth) if depth.get() < 0.0)
}

fn show_blob(call: &Call<'_>) -> Completion {
    if is_too_deep(call) {
        return Ok("[Blob]".into());
    }
    let blob = this_blob(call)?;
    let properties = [("size", blob.size()), ("type", blob.kind.clone().into())];
    show_as(call, BLOB, properties)
}

/// The parts and the type that the arguments of a constructor say.
fn parse(sources: &Value, options: &Value) -> Completion<(Vec<Part>, JsString)> {
    let is_iterable = match sources {
        Value::Undefined => true,
        Value::Null | Value::String(_) => false,
        sources => {
            let method = js::get_v(sources, &js::Symbol::iterator().into())?;
            method.as_object().is_some_and(Object::is_callable)
        }
    };
    if !is_iterable {
        return Err(invalid_type("sources", "a sequence", sources));
    }
    if !options.is_nullish() && options.as_object().is_none() {
        return Err(invalid_type("options", "a dictionary", options));
    }
    let option = |name: &str| {
        if options.is_nullish() {
            Ok(Value::Undefined)
        } else {
            js::get_v(options, &name.into())
        }
    };
    let kind = option("type")?;
    let endings = option("endings")?;
    let uses_native_endings = if endings.is_undefined() {
        false
    } else {
        let endings = Value::from(js::to_string(&endings)?);
        if js::is_text(&endings, "transparent") {
            false
        } else if js::is_text(&endings, "native") {
            true
        } else {
            let what = "property 'options.endings'";
            return Err(invalid_value(ErrorKind::Type, what, &endings, "is invalid"));
        }
    };
    let mut parts = Vec::new();
    if !sources.is_undefined() {
        let mut sources = js::iterate(sources, "sources")?;
        while let Some(source) = sources.step_value()? {
            parts::add(&mut parts, &source, uses_native_endings)?;
        }
    }
    let kind = match kind {
        Value::Undefined => "".into(),
        kind => checked_type(&kind)?,
    };
    Ok((parts, kind))
}

fn construct_blob(call: &Call<'_>) -> Completion {
    check_new(call, BLOB)?;
    let (parts, kind) = parse(call.borrowed(0), call.borrowed(1))?;
    let blob = Blob::new(parts, kind, None);
    constructed(call, &blob, &BLOBS.with(|it| it.prototype.clone()))
}

fn blob_class() -> Class {
    let class = Class::new(
        BLOB,
        0,
        construct_blob,
        &[
            Member::Get("type", |call| Ok(this_blob(call)?.kind.clone().into())),
            Member::Get("size", |call| Ok(this_blob(call)?.size())),
            Member::Method("slice", 0, slice),
            Member::Method("arrayBuffer", 0, |call| read_all(call, None)),
            Member::Method("text", 0, |call| {
                read_all(
                    call,
                    Some(|bytes| {
                        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
                        String::from_utf8_lossy(bytes).into_owned().into()
                    }),
                )
            }),
            Member::Method("bytes", 0, |call| read_all(call, Some(uint8_array))),
            Member::Method("stream", 0, |call| {
                Ok(Reading::stream(&this_blob(call)?.parts))
            }),
        ],
        show_blob,
    )
    .tagged(BLOB);
    let steps = Object::new();
    steps.define_value("name", BLOB, Attributes::ALL);
    steps.define_functions(&[
        ("clone", 1, |call| match blob_behind(call.borrowed(0)) {
            Some(blob) => Ok(js::face(&blob.copy()?).into()),
            None => Ok(Object::new().into()),
        }),
        // Threads share the bytes. A function that another thread can call makes the object there.
        ("send", 1, |call| {
            let Some(blob) = blob_behind(call.borrowed(0)) else {
                return Err(invalid_this(BLOB));
            };
            blob.check_cloneable()?;
            let parts: Vec<Sent> = blob.parts.iter().filter_map(Part::sent).collect();
            let kind = blob.kind.to_string();
            Ok(js::shared_closure(move |_| {
                let parts = parts.iter().cloned().map(Part::Bytes).collect();
                Ok(create(parts, kind.as_str().into()))
            }))
        }),
        ("receive", 1, |call| {
            js::call(call.borrowed(0), &Value::Undefined, &[])
        }),
    ]);
    js::set_clone_steps(&class.prototype, steps.into());
    class
}

#[cold]
fn not_a_file(name: &str) -> Throw {
    js::type_error(&format!(
        "Cannot read private member #{name} from an object whose class did not declare it"
    ))
}

/// What `read` gets of the file that is `this`.
fn of_file(call: &Call<'_>, member: &str, read: fn(&Named) -> Value) -> Completion {
    let blob = blob_behind(call.this);
    let value = blob.and_then(|it| it.file.as_ref().map(read));
    value.ok_or_else(|| not_a_file(member))
}

fn show_file(call: &Call<'_>) -> Completion {
    if is_too_deep(call) {
        return Ok("[File]".into());
    }
    let get = |name: &str| js::get_v(call.this, &name.into());
    let properties = [
        ("size", get("size")?),
        ("type", get("type")?),
        ("name", get("name")?),
        ("lastModified", get("lastModified")?),
    ];
    show_as(call, FILE, properties)
}

fn construct_file(call: &Call<'_>) -> Completion {
    check_new(call, FILE)?;
    if call.arguments.len() < 2 {
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_MISSING_ARGS",
            "The \"fileBits\" and \"fileName\" arguments must be specified",
        ));
    }
    let options = call.borrowed(2);
    let (parts, kind) = parse(call.borrowed(0), options)?;
    let last_modified = if options.is_nullish() {
        Value::Undefined
    } else {
        js::get_v_at(options, js::site!("lastModified"))?
    };
    let last_modified = if last_modified.is_undefined() {
        js::now()
    } else {
        let number = js::to_number(&last_modified)?;
        if number.is_nan() { 0.0 } else { number }
    };
    let named = Named {
        // Half characters become the one that stands for any other.
        name: js::to_string(call.borrowed(1))?.to_string().into(),
        last_modified,
    };
    let file = Blob::new(parts, kind, Some(named));
    constructed(call, &file, &FILES.with(|it| it.prototype.clone()))
}

fn file_class() -> Class {
    let parent = BLOBS.with(|it| it.constructor.clone());
    Class::extending(
        Some(&parent),
        FILE,
        2,
        construct_file,
        &[
            Member::Get("name", |call| {
                of_file(call, "name", |it| it.name.clone().into())
            }),
            Member::Get("lastModified", |call| {
                of_file(call, "lastModified", |it| it.last_modified.into())
            }),
        ],
        show_file,
    )
    .tagged(FILE)
}

/// `internal/blob`: the classes.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        for (name, class) in [(BLOB, &BLOBS), (FILE, &FILES)] {
            let constructor = class.with(|it| it.constructor.clone());
            js::define_library_global(name, &(&constructor).into(), Attributes::HIDDEN);
            exports.define_value(name, constructor, Attributes::ALL);
        }
        exports
    });
    Ok(exports.into())
}
