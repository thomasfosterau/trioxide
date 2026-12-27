//! `node:zlib`. Brotli and Zstandard are parts that programs have if they take one of their exports.
//!
//! The streams are made of `Transform` as in Node, whose code calls their methods and reads their
//! properties by name, since other libraries replace some.

mod constants;
mod formats;
mod one_step;
mod stream;

use std::{cell::RefCell, rc::Rc};

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Value};
use zlib_rs::crc32::crc32 as add_to_crc32;

use self::formats::{Deflate, DeflateRaw, Gunzip, Gzip, Inflate, InflateRaw, Unzip};
use crate::{
    codec::{AnyCodec, Handle, Problem, too_large},
    common::{closure, get, needs_new},
    errors::{MAX_SAFE_INTEGER, invalid_type, out_of_range},
    optional::{part, required_part},
    streams::{Class, constructed_by, start_transform, transform},
};

const CHUNK: f64 = 16384.0;
const LEAST_CHUNK: f64 = 64.0;

/// The ways to flush of a kind of codec, in its library's numbers.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Flushes {
    /// The greatest.
    pub(crate) most: u8,
    /// What it uses for a chunk, for the last and to flush all.
    pub(crate) usual: u8,
    pub(crate) finish: u8,
    pub(crate) full: u8,
}

/// Something to compress to, or to decompress.
pub(crate) trait Format: 'static {
    /// The name of its class.
    const NAME: &'static str;
    /// Its place among all of them.
    const INDEX: usize;
    const FLUSHES: Flushes;
    /// Whether that only makes objects with `new`.
    const IS_CLASS: bool = false;

    /// Makes a codec from the options of the program.
    fn create(options: &Value) -> Completion<Made>;
}

/// A codec, and what a stream shows of its options.
pub(crate) struct Made {
    handle: Rc<Handle>,
    /// The level, the strategy and the number of the format, for zlib's own.
    settings: Option<(f64, f64, u32)>,
}

impl Made {
    pub(crate) fn new(codec: Result<AnyCodec, Problem>) -> Completion<Self> {
        let codec = codec.map_err(|problem| {
            let code = "ERR_ZLIB_INITIALIZATION_FAILED";
            js::coded_error(ErrorKind::Error, code, &problem.message)
        })?;
        Ok(Self {
            handle: Handle::new(codec),
            settings: None,
        })
    }

    fn with_settings(self, level: f64, strategy: f64, mode: u32) -> Self {
        let settings = Some((level, strategy, mode));
        Self { settings, ..self }
    }
}

/// An option, or `undefined`.
fn option(options: &Value, name: &str) -> Completion {
    if options.is_nullish() {
        return Ok(Value::Undefined);
    }
    get(options, name)
}

/// A number of the options', or what it is if it's left out.
fn optional_number(
    value: &Value,
    name: &str,
    least: f64,
    most: f64,
    otherwise: f64,
) -> Completion<f64> {
    let number = match value {
        Value::Undefined => return Ok(otherwise),
        Value::Number(number) => number.get(),
        _ => return Err(invalid_type(name, "of type number", value)),
    };
    if number.is_nan() {
        return Ok(otherwise);
    }
    if number.is_infinite() {
        return Err(out_of_range(name, "a finite number", value));
    }
    if number < least || number > most {
        let bound = |it| js::number_to_string(it);
        let range = format!(">= {} and <= {}", bound(least), bound(most));
        return Err(out_of_range(name, &range, value));
    }
    Ok(number)
}

/// The options that all formats have.
struct Options {
    chunk_size: usize,
    flush: u8,
    finish: u8,
    most: f64,
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the numbers are in range"
)]
fn read_options<F: Format>(options: &Value) -> Completion<Options> {
    let Flushes {
        most,
        usual,
        finish,
        ..
    } = F::FLUSHES;
    if !js::to_boolean(options) {
        return Ok(Options {
            chunk_size: CHUNK as usize,
            flush: usual,
            finish,
            most: MAX_SAFE_INTEGER,
        });
    }
    let (name, any) = ("options.chunkSize", f64::INFINITY);
    let given = js::get_v_at(options, js::site!("chunkSize"))?;
    let chunk_size = optional_number(&given, name, -any, any, CHUNK)?;
    if chunk_size < LEAST_CHUNK {
        return Err(out_of_range(name, ">= 64", &given));
    }
    let flag = |name: &str, otherwise: u8| -> Completion<u8> {
        let (value, name) = (get(options, name)?, format!("options.{name}"));
        Ok(optional_number(&value, &name, 0.0, most.into(), otherwise.into())? as u8)
    };
    let (flush, finish) = (flag("flush", usual)?, flag("finishFlush", finish)?);
    let most = js::get_v_at(options, js::site!("maxOutputLength"))?;
    let name = "options.maxOutputLength";
    let most = optional_number(&most, name, 1.0, MAX_SAFE_INTEGER, MAX_SAFE_INTEGER)?;
    Ok(Options {
        chunk_size: chunk_size as usize,
        flush,
        finish,
        most,
    })
}

/// Gives a codec everything at once, for its output and how much it read.
fn process_now(
    handle: &Handle,
    chunk: &Value,
    flush: u8,
    space: usize,
    most: f64,
) -> Completion<(Vec<u8>, usize)> {
    let run = |bytes: &[u8]| handle.process_all(bytes, flush, space, most);
    js::with_bytes(chunk, run).unwrap_or_else(|| run(&[]))
}

fn handle_of(value: &Value) -> Completion<Rc<Handle>> {
    let handle = js::host_data::<Rc<Handle>>(value);
    handle.cloned().ok_or_else(|| {
        let code = "ERR_INTERNAL_ASSERTION";
        js::coded_error(ErrorKind::Error, code, "zlib binding closed")
    })
}

/// The codec of a stream.
fn own_handle(stream: &Value) -> Completion<Rc<Handle>> {
    handle_of(&js::get_v_at(stream, js::site!("_handle"))?)
}

/// The classes that the others extend, and those that were used.
struct Classes {
    handle: Object,
    zlib: Class,
    brotli: Class,
    zstd: Class,
    made: RefCell<[Option<Rc<Class>>; 11]>,
}

fn abstract_class(name: &str, parent: &Object) -> Completion<Class> {
    let (constructor, prototype) = js::native_class(name, 2, Some(parent), |_| {
        Err(js::type_error("Illegal constructor"))
    })?;
    Ok(Class {
        constructor,
        prototype,
    })
}

fn make_classes() -> Completion<Classes> {
    let handle = js::native_class("Zlib", 0, None, |_| {
        Err(js::type_error("Illegal constructor"))
    })?;
    handle.1.define_methods(&stream::HANDLE_METHODS);
    let zlib_base = abstract_class("ZlibBase", &transform()?)?;
    stream::define_all(&zlib_base.prototype);
    let zlib = abstract_class("Zlib", &zlib_base.constructor)?;
    let own = [("params", 3, stream::set_parameters as js::Code)];
    zlib.prototype.define_functions(&own);
    Ok(Classes {
        handle: handle.1,
        brotli: abstract_class("Brotli", &zlib.constructor)?,
        zstd: abstract_class("Zstd", &zlib_base.constructor)?,
        zlib,
        made: RefCell::default(),
    })
}

fn classes() -> Completion<Rc<Classes>> {
    thread_local!(static CLASSES: RefCell<Option<Rc<Classes>>> = const { RefCell::new(None) });
    if let Some(classes) = CLASSES.with_borrow(Clone::clone) {
        return Ok(classes);
    }
    let made = Rc::new(make_classes()?);
    CLASSES.set(Some(made.clone()));
    Ok(made)
}

fn class_of<F: Format>() -> Completion<Rc<Class>> {
    let classes = classes()?;
    if let Some(class) = &classes.made.borrow()[F::INDEX] {
        return Ok(class.clone());
    }
    let parent = match F::INDEX {
        0..=6 => &classes.zlib,
        7 | 8 => &classes.brotli,
        _ => &classes.zstd,
    };
    let parent = Some(&parent.constructor);
    let (constructor, prototype) = js::native_class(F::NAME, 1, parent, construct::<F>)?;
    let class = Rc::new(Class {
        constructor,
        prototype,
    });
    classes.made.borrow_mut()[F::INDEX] = Some(class.clone());
    Ok(class)
}

fn construct<F: Format>(call: &Call<'_>) -> Completion {
    if F::IS_CLASS {
        needs_new(call, F::NAME)?;
    }
    constructed_by(call, &*class_of::<F>()?, start::<F>)
}

/// `new Class(options)`
fn create_stream<F: Format>(options: &Value) -> Completion {
    let made = Object::create(Some(class_of::<F>()?.prototype.clone())).into();
    start::<F>(&made, options)?;
    Ok(made)
}

/// The options for `Transform`: these streams are always of bytes.
fn stream_options(options: &Value) -> Completion {
    let own = Object::new();
    own.define_value("autoDestroy", true, Attributes::ALL);
    js::copy_data_properties(&own, options, &[])?;
    let is_set = |name| Ok(js::to_boolean(&option(options, name)?));
    if is_set("encoding")? || is_set("objectMode")? || is_set("writableObjectMode")? {
        own.define_value("encoding", Value::Null, Attributes::ALL);
        own.define_value("objectMode", false, Attributes::ALL);
        own.define_value("writableObjectMode", false, Attributes::ALL);
    }
    Ok(own.into())
}

fn start<F: Format>(stream: &Value, options: &Value) -> Completion<()> {
    let made = F::create(options)?;
    let own = read_options::<F>(options)?;
    start_transform(stream, &stream_options(options)?)?;
    let handle = Value::from(&classes()?.handle);
    let handle = js::host_object(&handle, Box::new(made.handle)).into();
    let error = stream::ERROR.with(Clone::clone);
    js::put_value(stream, &error.into(), Value::Null)?;
    let refuses_garbage = js::is_strictly_equal(&option(options, "rejectGarbageAfterEnd")?, true);
    #[expect(clippy::cast_precision_loss, reason = "it was such a number")]
    let chunk_size = own.chunk_size as f64;
    for (site, value) in [
        (js::site!("bytesWritten"), 0.into()),
        (js::site!("_handle"), handle),
        (js::site!("_outOffset"), 0.into()),
        (js::site!("_chunkSize"), chunk_size.into()),
        (js::site!("_defaultFlushFlag"), i32::from(own.flush).into()),
        (js::site!("_finishFlushFlag"), i32::from(own.finish).into()),
        (
            js::site!("_defaultFullFlushFlag"),
            i32::from(F::FLUSHES.full).into(),
        ),
        (js::site!("_info"), option(options, "info")?),
        (js::site!("_maxOutputLength"), own.most.into()),
        (js::site!("_rejectGarbageAfterEnd"), refuses_garbage.into()),
    ] {
        js::put_value_at(stream, site, value)?;
    }
    if let Some((level, strategy, mode)) = made.settings {
        js::put_value_at(stream, js::site!("_level"), level.into())?;
        js::put_value_at(stream, js::site!("_strategy"), strategy.into())?;
        js::put_value_at(stream, js::site!("_mode"), mode.into())?;
    }
    Ok(())
}

/// Reads `options.params`, whose keys are numbers up to `most`.
#[cfg(any(feature = "brotli", feature = "zstd"))]
pub(crate) fn read_parameters(
    options: &Value,
    most: u32,
    code: &str,
    library: &str,
) -> Completion<Vec<(u32, i32)>> {
    let given = option(options, "params")?;
    let mut parameters = Vec::new();
    if given.is_nullish() {
        return Ok(parameters);
    }
    for key in js::create_list_from_array_like(&js::object_keys(&given)?)? {
        let number = js::to_number(&key)?;
        if !(0.0..=f64::from(most)).contains(&number) {
            let message = format!(
                "{} is not a valid {library} parameter",
                js::to_string(&key)?
            );
            return Err(js::coded_error(ErrorKind::Range, code, &message));
        }
        let value = js::get_v(&given, &js::to_property_key(&key)?)?;
        if !matches!(value, Value::Number(_) | Value::Boolean(_)) {
            return Err(invalid_type(
                "options.params[key]",
                "of type number",
                &value,
            ));
        }
        parameters.push((js::to_uint32(&key)?, js::to_int32(&value)?));
    }
    Ok(parameters)
}

/// Adds the part of a library, with two classes and the functions of each.
#[cfg(any(feature = "brotli", feature = "zstd"))]
pub(crate) fn provide_formats<C: Format, D: Format>(
    name: &str,
    compress: [&str; 2],
    decompress: [&str; 2],
) -> Completion {
    let own = Object::new();
    add_class::<C>(&own)?;
    add_class::<D>(&own)?;
    one_step::define::<C>(&own, compress);
    one_step::define::<D>(&own, decompress);
    crate::optional::provide_part(name.into(), (&own).into());
    Ok(own.into())
}

fn add_class<F: Format>(object: &Object) -> Completion<()> {
    let class = class_of::<F>()?.constructor.clone();
    object.define_value(F::NAME, class, Attributes::ALL);
    Ok(())
}

/// Adds the exports of a part, or functions that say that the program doesn't have it.
fn add_part<const COUNT: usize>(
    object: &Object,
    name: &'static str,
    exports: [&'static str; COUNT],
) -> Completion<()> {
    let own = part(&name.into());
    for export in exports {
        let value = if own.is_undefined() {
            js::native_closure(export, move |_| {
                required_part(&name.into(), &format!("zlib.{export}"))
            })
        } else {
            get(&own, export)?
        };
        object.define_value(export, value, Attributes::ALL);
    }
    Ok(())
}

/// `crc32(data, value)`
fn crc32(call: &Call<'_>) -> Completion {
    let (data, start) = (call.borrowed(0), call.borrowed(1));
    let is_buffer = |name| crate::common::is_instance(data, name);
    let is_text = matches!(data, Value::String(_));
    if !is_text
        && (js::with_bytes(data, |_| ()).is_none()
            || is_buffer("ArrayBuffer")?
            || is_buffer("SharedArrayBuffer")?)
    {
        let expected = "of type string or an instance of Buffer, TypedArray, or DataView";
        return Err(invalid_type("data", expected, data));
    }
    if !start.is_undefined() {
        crate::errors::check_integer(start, "value", 0.0, f64::from(u32::MAX))?;
    }
    let start = js::to_uint32(&if start.is_undefined() {
        0.into()
    } else {
        start.clone()
    })?;
    let sum = match data {
        Value::String(text) => add_to_crc32(start, text.to_string().as_bytes()),
        _ => js::with_bytes(data, |bytes| add_to_crc32(start, bytes)).unwrap_or(start),
    };
    Ok(sum.into())
}

/// The numbers of zlib's results and their names, both ways.
fn codes(constants: &[(String, f64)]) -> Completion<Object> {
    const NAMES: [&str; 9] = [
        "Z_OK",
        "Z_STREAM_END",
        "Z_NEED_DICT",
        "Z_ERRNO",
        "Z_STREAM_ERROR",
        "Z_DATA_ERROR",
        "Z_MEM_ERROR",
        "Z_BUF_ERROR",
        "Z_VERSION_ERROR",
    ];
    let codes = Object::new();
    let numbers = NAMES.map(|name| {
        let found = constants.iter().find(|(own, _)| own == name);
        found.map_or(0.0, |(_, number)| *number)
    });
    for (name, number) in NAMES.into_iter().zip(numbers) {
        codes.define_value(name, number, Attributes::ENUMERABLE);
    }
    for (name, number) in NAMES.into_iter().zip(numbers) {
        let key = js::to_property_key(&Value::from(number))?;
        codes.define_value(key, name, Attributes::ENUMERABLE);
    }
    codes.prevent_extensions()?;
    Ok(codes)
}

fn make_exports() -> Completion<Object> {
    let own = Object::new();
    own.define_functions(&[("crc32", 1, crc32)]);
    add_class::<Deflate>(&own)?;
    add_class::<Inflate>(&own)?;
    add_class::<Gzip>(&own)?;
    add_class::<Gunzip>(&own)?;
    add_class::<DeflateRaw>(&own)?;
    add_class::<InflateRaw>(&own)?;
    add_class::<Unzip>(&own)?;
    add_part(&own, "brotli", ["BrotliCompress", "BrotliDecompress"])?;
    add_part(&own, "zstd", ["ZstdCompress", "ZstdDecompress"])?;
    one_step::define::<Deflate>(&own, ["deflate", "deflateSync"]);
    one_step::define::<Gzip>(&own, ["gzip", "gzipSync"]);
    one_step::define::<DeflateRaw>(&own, ["deflateRaw", "deflateRawSync"]);
    one_step::define::<Unzip>(&own, ["unzip", "unzipSync"]);
    one_step::define::<Inflate>(&own, ["inflate", "inflateSync"]);
    one_step::define::<Gunzip>(&own, ["gunzip", "gunzipSync"]);
    one_step::define::<InflateRaw>(&own, ["inflateRaw", "inflateRawSync"]);
    let functions = [
        "brotliCompress",
        "brotliCompressSync",
        "brotliDecompress",
        "brotliDecompressSync",
    ];
    add_part(&own, "brotli", functions)?;
    let functions = [
        "zstdCompress",
        "zstdCompressSync",
        "zstdDecompress",
        "zstdDecompressSync",
    ];
    add_part(&own, "zstd", functions)?;
    let value = Value::from(&own);
    for name in [
        "Deflate",
        "Inflate",
        "DeflateRaw",
        "InflateRaw",
        "Gzip",
        "Gunzip",
        "Unzip",
        "BrotliCompress",
        "BrotliDecompress",
        "ZstdCompress",
        "ZstdDecompress",
    ] {
        let create = closure("", [&get(&value, name)?], |call| {
            let [class] = call.values();
            if class.as_constructor().is_none() {
                // It says what is missing.
                return js::call(class, &Value::Undefined, &[]);
            }
            js::evaluate_new(class, &[call.argument(0)], "Class")
        });
        own.define_value(format!("create{name}").as_str(), create, Attributes::ALL);
    }
    let all = constants::constants();
    let constants = Object::create(None);
    for (name, number) in &all {
        constants.define_value(name.as_str(), *number, Attributes::ALL);
    }
    own.define_value("constants", constants, Attributes::ENUMERABLE);
    own.define_value("codes", codes(&all)?, Attributes::ENUMERABLE);
    // Old programs find the constants here too.
    for (name, number) in &all {
        if !name.starts_with("BROTLI") {
            own.define_value(name.as_str(), *number, Attributes::NONE);
        }
    }
    Ok(own)
}

/// `node:zlib`.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(crate::exports!(make_exports()?).into())
}
