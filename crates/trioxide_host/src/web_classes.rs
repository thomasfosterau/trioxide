//! `node:stream/web`: all classes of web streams, which are also globals. Those for text and
//! compression are here, and so are the strategies.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, Face, Header, Instance, Link, Nullable,
    Object, Throw, Value, ValueLink,
};

use crate::{
    access::{call, get},
    errors::invalid_type,
    web_streams::{
        self,
        common::{Class, Member, check_new, constructed, faces, record, show_as, this},
        transform::{self, Native, Transform},
    },
    zlib::{Compressor, Decompressor},
};

/// What stands behind a strategy.
struct Strategy {
    header: Header,
    face: Face,
    is_of_bytes: bool,
    mark: f64,
}

record!(
    Strategy,
    |own| if own.is_of_bytes {
        &BYTE_LENGTH_FACES
    } else {
        &COUNT_FACES
    },
    [],
    |_this, _links| {}
);

const BYTE_LENGTH: &str = "ByteLengthQueuingStrategy";
const COUNT: &str = "CountQueuingStrategy";
const ENCODER: &str = "TextEncoderStream";
const DECODER: &str = "TextDecoderStream";
const COMPRESSION: &str = "CompressionStream";
const DECOMPRESSION: &str = "DecompressionStream";

thread_local! {
    static BYTE_LENGTHS: Class = Class::new(
        BYTE_LENGTH,
        1,
        |call| construct_strategy(call, true),
        &[
            Member::Get("highWaterMark", |call| Ok(strategy(call, true)?.mark.into())),
            Member::Get("size", |call| {
                strategy(call, true)?;
                Ok(SIZES.with(|it| it[0].clone()))
            }),
        ],
        |call| {
            let mark = strategy(call, true)?.mark.into();
            show_as(call, BYTE_LENGTH, [("highWaterMark", mark)])
        },
    )
    .tagged(BYTE_LENGTH);
    static COUNTS: Class = Class::new(
        COUNT,
        1,
        |call| construct_strategy(call, false),
        &[
            Member::Get("highWaterMark", |call| Ok(strategy(call, false)?.mark.into())),
            Member::Get("size", |call| {
                strategy(call, false)?;
                Ok(SIZES.with(|it| it[1].clone()))
            }),
        ],
        |call| {
            let mark = strategy(call, false)?.mark.into();
            show_as(call, COUNT, [("highWaterMark", mark)])
        },
    )
    .tagged(COUNT);
    /// The functions that all strategies of a kind have.
    static SIZES: [Value; 2] = [
        js::native_method("size", 1, |call| Ok(get!(call.borrowed(0), "byteLength"))),
        js::native_method("size", 0, |_| Ok(1.into())),
    ];
    static ENCODERS: Class = Class::new(
        ENCODER,
        0,
        |call| {
            check_new(call, ENCODER)?;
            let encoder = Rc::new(Encoder { half: Cell::default() });
            coder(call, Kind::Encoder, encoder, Value::Undefined)
        },
        &[
            Member::Get("encoding", |call| {
                coded(call, Kind::Encoder)?;
                Ok("utf-8".into())
            }),
            Member::Get("readable", |call| Ok(coded(call, Kind::Encoder)?.readable())),
            Member::Get("writable", |call| Ok(coded(call, Kind::Encoder)?.writable())),
        ],
        |call| {
            let own = coded(call, Kind::Encoder)?;
            let properties = [
                ("encoding", "utf-8".into()),
                ("readable", own.readable()),
                ("writable", own.writable()),
            ];
            show_as(call, ENCODER, properties)
        },
    );
    static DECODERS: Class = Class::new(
        DECODER,
        0,
        construct_decoder,
        &[
            Member::Get("encoding", |call| {
                Ok(get!(&coded(call, Kind::Decoder)?.decoder.get(), "encoding"))
            }),
            Member::Get("fatal", |call| {
                Ok(get!(&coded(call, Kind::Decoder)?.decoder.get(), "fatal"))
            }),
            Member::Get("ignoreBOM", |call| {
                Ok(get!(&coded(call, Kind::Decoder)?.decoder.get(), "ignoreBOM"))
            }),
            Member::Get("readable", |call| Ok(coded(call, Kind::Decoder)?.readable())),
            Member::Get("writable", |call| Ok(coded(call, Kind::Decoder)?.writable())),
        ],
        |call| {
            let own = coded(call, Kind::Decoder)?;
            let decoder = own.decoder.get();
            let properties = [
                ("encoding", get!(&decoder, "encoding")),
                ("fatal", get!(&decoder, "fatal")),
                ("ignoreBOM", get!(&decoder, "ignoreBOM")),
                ("readable", own.readable()),
                ("writable", own.writable()),
            ];
            show_as(call, DECODER, properties)
        },
    );
    static COMPRESSIONS: Class = Class::new(
        COMPRESSION,
        1,
        |call| {
            check_new(call, COMPRESSION)?;
            let format = format_of(call, COMPRESSION)?;
            let compressor = Rc::new(RefCell::new(Compressor::new(&format)));
            coder(call, Kind::Compression, compressor, Value::Undefined)
        },
        &[
            Member::Get("readable", |call| Ok(coded(call, Kind::Compression)?.readable())),
            Member::Get("writable", |call| Ok(coded(call, Kind::Compression)?.writable())),
        ],
        |call| show_sides(call, Kind::Compression, COMPRESSION),
    )
    .tagged(COMPRESSION);
    static DECOMPRESSIONS: Class = Class::new(
        DECOMPRESSION,
        1,
        |call| {
            check_new(call, DECOMPRESSION)?;
            let format = format_of(call, DECOMPRESSION)?;
            let decompressor = Rc::new(RefCell::new(Decompressor::new(&format)));
            coder(call, Kind::Decompression, decompressor, Value::Undefined)
        },
        &[
            Member::Get("readable", |call| Ok(coded(call, Kind::Decompression)?.readable())),
            Member::Get("writable", |call| Ok(coded(call, Kind::Decompression)?.writable())),
        ],
        |call| show_sides(call, Kind::Decompression, DECOMPRESSION),
    )
    .tagged(DECOMPRESSION);
}

faces! {
    BYTE_LENGTHS = BYTE_LENGTH_FACES,
    COUNTS = COUNT_FACES,
    ENCODERS = ENCODER_FACES,
    DECODERS = DECODER_FACES,
    COMPRESSIONS = COMPRESSION_FACES,
    DECOMPRESSIONS = DECOMPRESSION_FACES,
}

fn strategy(call: &Call<'_>, is_of_bytes: bool) -> Completion<Instance<Strategy>> {
    let name = if is_of_bytes { BYTE_LENGTH } else { COUNT };
    let own = this::<Strategy>(call, name)?;
    if own.is_of_bytes == is_of_bytes {
        Ok(own)
    } else {
        Err(web_streams::common::invalid_this(name))
    }
}

fn construct_strategy(call: &Call<'_>, is_of_bytes: bool) -> Completion {
    let (name, classes) = if is_of_bytes {
        (BYTE_LENGTH, &BYTE_LENGTHS)
    } else {
        (COUNT, &COUNTS)
    };
    check_new(call, name)?;
    let init = call.borrowed(0);
    if !matches!(init, Value::Object(it) if !it.is_callable()) {
        return Err(invalid_type("init", "of type object", init));
    }
    let mark = get!(init, "highWaterMark");
    if mark.is_undefined() {
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_MISSING_OPTION",
            "init.highWaterMark is required",
        ));
    }
    let own = Instance::new(Strategy {
        header: Header::new(),
        face: Face::default(),
        is_of_bytes,
        mark: js::to_number(&mark)?,
    });
    classes.with(|class| constructed(call, &own, &class.prototype))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Encoder,
    Decoder,
    Compression,
    Decompression,
}

/// What stands behind a stream that encodes, decodes, compresses or decompresses.
struct Coder {
    header: Header,
    face: Face,
    kind: Kind,
    transform: Link<Transform>,
    /// The `TextDecoder` of one that decodes.
    decoder: ValueLink,
}

record!(
    Coder,
    |own| match own.kind {
        Kind::Encoder => &ENCODER_FACES,
        Kind::Decoder => &DECODER_FACES,
        Kind::Compression => &COMPRESSION_FACES,
        Kind::Decompression => &DECOMPRESSION_FACES,
    },
    [decoder],
    |this, links| {
        links.link(&this.transform);
    }
);

impl Coder {
    fn readable(&self) -> Value {
        self.transform.get().known().readable_object()
    }

    fn writable(&self) -> Value {
        self.transform.get().known().writable_object()
    }
}

fn coder(call: &Call<'_>, kind: Kind, native: Rc<dyn Native>, decoder: Value) -> Completion {
    let own = Instance::new(Coder {
        header: Header::new(),
        face: Face::default(),
        kind,
        transform: Link::default(),
        decoder: ValueLink::default(),
    });
    own.start_link(|it| &it.transform, Nullable::of(transform::native(native)?));
    own.start_link_value(|it| &it.decoder, decoder);
    let classes = match kind {
        Kind::Encoder => &ENCODERS,
        Kind::Decoder => &DECODERS,
        Kind::Compression => &COMPRESSIONS,
        Kind::Decompression => &DECOMPRESSIONS,
    };
    classes.with(|class| constructed(call, &own, &class.prototype))
}

fn coded(call: &Call<'_>, kind: Kind) -> Completion<Instance<Coder>> {
    let name = match kind {
        Kind::Encoder => ENCODER,
        Kind::Decoder => DECODER,
        Kind::Compression => COMPRESSION,
        Kind::Decompression => DECOMPRESSION,
    };
    this::<Coder>(call, name).and_then(|own| {
        if own.kind == kind {
            Ok(own)
        } else {
            Err(web_streams::common::invalid_this(name))
        }
    })
}

fn show_sides(call: &Call<'_>, kind: Kind, name: &str) -> Completion {
    let own = coded(call, kind)?;
    let properties = [("readable", own.readable()), ("writable", own.writable())];
    show_as(call, name, properties)
}

/// Gives a stream some bytes, unless there are none.
fn give(stream: &Instance<Transform>, bytes: Vec<u8>) -> Completion<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    transform::enqueue(stream, js::create_uint8_array(bytes).into())
}

/// Encodes text as UTF-8.
struct Encoder {
    /// The first half of a surrogate pair, whose second may come in the next chunk.
    half: Cell<Option<u16>>,
}

impl Native for Encoder {
    fn transform(&self, stream: &Instance<Transform>, chunk: Value) -> Completion<()> {
        let mut units: Vec<u16> = self.half.take().into_iter().collect();
        units.extend(js::to_string(&chunk)?.to_units());
        if let Some(last) = units.pop_if(|last| matches!(last, 0xD800..=0xDBFF)) {
            self.half.set(Some(last));
        }
        give(stream, String::from_utf16_lossy(&units).into_bytes())
    }

    fn flush(&self, stream: &Instance<Transform>) -> Completion<()> {
        match self.half.take() {
            Some(_) => give(stream, "\u{FFFD}".into()),
            None => Ok(()),
        }
    }
}

/// Decodes text with a `TextDecoder`, which only the program sees change.
struct Decoder(Value);

impl Native for Decoder {
    fn transform(&self, stream: &Instance<Transform>, chunk: Value) -> Completion<()> {
        if chunk.is_undefined() {
            return Err(invalid_type("chunk", "of type string", &chunk));
        }
        let options = js::object_literal(js::literal![js::key!("stream")], [true.into()]);
        give_text(stream, call!(&self.0, "decode", chunk, options))
    }

    fn flush(&self, stream: &Instance<Transform>) -> Completion<()> {
        give_text(stream, call!(&self.0, "decode"))?;
        transform::terminate(stream)
    }
}

fn give_text(stream: &Instance<Transform>, text: Value) -> Completion<()> {
    if js::to_boolean(&text) {
        transform::enqueue(stream, text)
    } else {
        Ok(())
    }
}

fn construct_decoder(call: &Call<'_>) -> Completion {
    check_new(call, DECODER)?;
    let encoding = match call.argument(0) {
        Value::Undefined => "utf-8".into(),
        encoding => encoding,
    };
    let options = match call.argument(1) {
        Value::Undefined => Object::new().into(),
        options => options,
    };
    let class = js::host_global_at(js::site!("TextDecoder"))?;
    let decoder = js::evaluate_new(&class, &[encoding, options], "TextDecoder")?;
    coder(
        call,
        Kind::Decoder,
        Rc::new(Decoder(decoder.clone())),
        decoder,
    )
}

/// The format that a constructor was called with.
fn format_of(call: &Call<'_>, name: &str) -> Completion<String> {
    let format = js::to_string(call.borrowed(0))?.to_string();
    if matches!(&*format, "gzip" | "deflate" | "deflate-raw") {
        return Ok(format);
    }
    let message = format!(
        "Failed to construct '{name}': 1st argument value '{format}' is not a valid enum value of \
         type CompressionFormat."
    );
    Err(js::coded_error(
        ErrorKind::Type,
        "ERR_INVALID_ARG_VALUE",
        &message,
    ))
}

/// Uses the bytes of a chunk. Node takes text too, which the standard doesn't.
fn with_chunk<T>(chunk: &Value, read: impl FnOnce(&[u8]) -> T) -> Completion<T> {
    match chunk {
        Value::String(text) => Ok(read(text.to_string().as_bytes())),
        Value::Null => Err(js::coded_error(
            ErrorKind::Type,
            "ERR_STREAM_NULL_VALUES",
            "May not write null values to stream",
        )),
        chunk => js::with_bytes(chunk, read).ok_or_else(|| {
            let expected = "of type string or an instance of Buffer, TypedArray, or DataView";
            invalid_type("chunk", expected, chunk)
        }),
    }
}

impl Native for RefCell<Compressor> {
    fn transform(&self, stream: &Instance<Transform>, chunk: Value) -> Completion<()> {
        let bytes = with_chunk(&chunk, |bytes| self.borrow_mut().compress(bytes))?;
        give(stream, bytes)
    }

    fn flush(&self, stream: &Instance<Transform>) -> Completion<()> {
        let bytes = self.borrow_mut().finish();
        give(stream, bytes)
    }
}

/// Node's error for data that can't be decompressed.
fn zlib_error(message: &str) -> Throw {
    let is_cut = message == crate::zlib::END;
    let (number, code) = if is_cut {
        (-5, "Z_BUF_ERROR")
    } else {
        (-3, "Z_DATA_ERROR")
    };
    let cause = js::error_object(ErrorKind::Error, message);
    cause.define_value("errno", number, Attributes::ALL);
    cause.define_value("code", code, Attributes::ALL);
    let options = Object::new();
    options.define_value("cause", cause, Attributes::ALL);
    let made = js::host_global_at(js::site!("TypeError")).and_then(|class| {
        js::evaluate_new(&class, &[Value::Undefined, options.into()], "TypeError")
    });
    match made {
        Ok(error) => {
            if let Value::Object(error) = &error {
                error.define_value("code", code, Attributes::ALL);
            }
            Throw::new(error)
        }
        Err(throw) => throw,
    }
}

impl Native for RefCell<Decompressor> {
    fn transform(&self, stream: &Instance<Transform>, chunk: Value) -> Completion<()> {
        let mut output = Vec::new();
        let result = with_chunk(&chunk, |bytes| {
            self.borrow_mut().decompress(bytes, &mut output)
        })?;
        let has_more = result.map_err(zlib_error)?;
        give(stream, output)?;
        if has_more {
            return Err(js::coded_error(
                ErrorKind::Type,
                "ERR_TRAILING_JUNK_AFTER_STREAM_END",
                "Trailing junk found after the end of the compressed stream",
            ));
        }
        Ok(())
    }

    fn flush(&self, _: &Instance<Transform>) -> Completion<()> {
        if self.borrow().is_complete() {
            Ok(())
        } else {
            Err(zlib_error(crate::zlib::END))
        }
    }
}

/// The exports of `node:stream/web`, which also defines its classes as globals.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        let of =
            |class: &'static std::thread::LocalKey<Class>| class.with(|it| it.constructor.clone());
        let own = [
            (BYTE_LENGTH, of(&BYTE_LENGTHS)),
            (COUNT, of(&COUNTS)),
            (ENCODER, of(&ENCODERS)),
            (DECODER, of(&DECODERS)),
            (COMPRESSION, of(&COMPRESSIONS)),
            (DECOMPRESSION, of(&DECOMPRESSIONS)),
        ];
        for (name, class) in web_streams::classes().into_iter().chain(own) {
            js::define_library_global(name, &(&class).into(), Attributes::HIDDEN);
            exports.define_value(name, class, Attributes::ALL);
        }
        exports
    });
    Ok(exports.into())
}
