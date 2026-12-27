//! `node:v8`: V8's format for values, and what programs ask of the memory. There is no V8 here, so
//! what only it knows is zero, and its flags change nothing.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, Method, Object, Throw, Value, WireHooks,
    WireReader, WireSource, WireWriter,
};

use crate::{
    buffer,
    common::{closure, get, needs_new, object},
    errors::{check_integer, check_string, invalid_value},
    usage,
};

/// The classes of views by the numbers that Node writes for them, where that at `BUFFER` stands for
/// `Buffer`.
const VIEWS: [&str; 14] = [
    "Int8Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "Int16Array",
    "Uint16Array",
    "Int32Array",
    "Uint32Array",
    "Float32Array",
    "Float64Array",
    "DataView",
    "Buffer",
    "BigInt64Array",
    "BigUint64Array",
    "Float16Array",
];
const BUFFER: usize = 10;

/// `Date.now()`.
fn date_now() -> f64 {
    let since = js::clock::SystemTime::now().duration_since(js::clock::UNIX_EPOCH);
    since.map_or(0.0, |since| (since.as_secs_f64() * 1000.0).floor())
}

fn plain_error(message: &str) -> Throw {
    Throw::new(js::error_object(ErrorKind::Error, message).into())
}

fn invalid_argument(message: &str) -> Throw {
    js::coded_error(ErrorKind::Type, "ERR_INVALID_ARG_TYPE", message)
}

fn own<'c, T: 'static>(call: &'c Call<'_>) -> Completion<&'c T> {
    js::host_data(call.this).ok_or_else(|| js::type_error("Illegal invocation"))
}

fn is_buffer_of_bytes(value: &Value) -> bool {
    value.as_object().is_some() && js::with_bytes(value, |_| ()).is_some() && !is_view(value)
}

fn is_view(value: &Value) -> bool {
    js::viewed_part(value).is_some()
}

/// `Serializer` and `Deserializer` are functions there, not classes, which has another error.
fn needs_new_code(call: &Call<'_>, name: &str) -> Completion<()> {
    if call.new_target.is_some() {
        return Ok(());
    }
    let message = format!("Class constructor {name} cannot be invoked without 'new'");
    let code = "ERR_CONSTRUCT_CALL_REQUIRED";
    Err(js::coded_error(ErrorKind::Type, code, &message))
}

/// The classes for a thread.
struct Classes {
    serializer: (Object, Object),
    deserializer: (Object, Object),
    default_serializer: (Object, Object),
    default_deserializer: (Object, Object),
}

fn with_classes<T>(read: impl FnOnce(&Classes) -> T) -> Completion<T> {
    thread_local!(static CLASSES: RefCell<Option<Rc<Classes>>> = const { RefCell::new(None) });
    if let Some(classes) = CLASSES.with_borrow(Clone::clone) {
        return Ok(read(&classes));
    }
    let classes = Rc::new(make_classes()?);
    CLASSES.with_borrow_mut(|own| *own = Some(classes.clone()));
    Ok(read(&classes))
}

/// What the object that has a writer does while it writes.
struct Hooks<'c>(&'c Value);

impl WireHooks for Hooks<'_> {
    fn data_clone_error(&self, message: &str) -> Throw {
        let make = || {
            let class = js::get_v_at(self.0, js::site!("_getDataCloneError"))?;
            js::call(&class, self.0, &[message.into()])
        };
        make().map_or_else(|error| error, Throw::new)
    }

    fn write_view(&self, view: &Value) -> Completion<bool> {
        let write = js::get_v_at(self.0, js::site!("_writeHostObject"))?;
        if write.as_callable().is_none() {
            // This one doesn't ask `_getDataCloneError`.
            let message = format!("{} could not be cloned.", js::describe(view));
            return Err(Throw::new(
                js::error_object(ErrorKind::Error, &message).into(),
            ));
        }
        js::call(&write, self.0, std::slice::from_ref(view))?;
        Ok(true)
    }

    fn shared_id(&self, buffer: &Value) -> Completion<Option<u32>> {
        let find = js::get_v_at(self.0, js::site!("_getSharedArrayBufferId"))?;
        if find.as_callable().is_none() {
            return Ok(None);
        }
        let id = js::call(&find, self.0, std::slice::from_ref(buffer))?;
        js::to_uint32(&id).map(Some)
    }
}

/// What the object that has a reader does while it reads.
struct Reading<'c>(&'c Value);

impl WireSource for Reading<'_> {
    fn read_view(&self) -> Completion<Option<Object>> {
        let read = js::get_v_at(self.0, js::site!("_readHostObject"))?;
        if read.as_callable().is_none() {
            return Ok(None);
        }
        match js::call(&read, self.0, &[])? {
            Value::Object(object) => Ok(Some(object)),
            _ => Err(js::type_error("readHostObject must return an object")),
        }
    }

    fn shared_buffer(&self, id: u32) -> Completion<Option<Object>> {
        let find = js::get_v_at(self.0, js::site!("_getSharedArrayBufferFromId"))?;
        if find.as_callable().is_none() {
            return Ok(None);
        }
        let buffer = js::call(&find, self.0, &[f64::from(id).into()])?;
        Ok(buffer.as_object().cloned())
    }
}

const WRITING: &[(&str, u32, js::Code)] = &[
    ("writeHeader", 0, |call| {
        own::<WireWriter>(call)?.write_header();
        Ok(Value::Undefined)
    }),
    ("writeValue", 0, |call| {
        own::<WireWriter>(call)?.write_value(call.borrowed(0), &Hooks(call.this))?;
        Ok(true.into())
    }),
    ("releaseBuffer", 0, |call| {
        Ok(buffer::create(own::<WireWriter>(call)?.release()))
    }),
    ("transferArrayBuffer", 0, |call| {
        let writer = own::<WireWriter>(call)?;
        let (id, buffer) = transferred(call, "arrayBuffer must be an ArrayBuffer")?;
        writer.transfer(id, buffer);
        Ok(Value::Undefined)
    }),
    ("writeUint32", 0, |call| {
        let writer = own::<WireWriter>(call)?;
        writer.write_varint(js::to_uint32(call.borrowed(0))?.into());
        Ok(Value::Undefined)
    }),
    ("writeUint64", 0, |call| {
        let writer = own::<WireWriter>(call)?;
        let high = js::to_uint32(call.borrowed(0))?;
        let low = js::to_uint32(call.borrowed(1))?;
        writer.write_varint(u64::from(high) << 32 | u64::from(low));
        Ok(Value::Undefined)
    }),
    ("writeDouble", 0, |call| {
        let writer = own::<WireWriter>(call)?;
        writer.write_double(js::to_number(call.borrowed(0))?);
        Ok(Value::Undefined)
    }),
    ("writeRawBytes", 0, |call| {
        let writer = own::<WireWriter>(call)?;
        let source = call.borrowed(0);
        if !is_view(source) {
            let message = "source must be a TypedArray or a DataView";
            return Err(invalid_argument(message));
        }
        js::with_bytes(source, |bytes| writer.write_bytes(bytes));
        Ok(Value::Undefined)
    }),
    ("_setTreatArrayBufferViewsAsHostObjects", 0, |call| {
        let has_host_views = js::to_boolean(call.borrowed(0));
        own::<WireWriter>(call)?.set_has_host_views(has_host_views);
        Ok(Value::Undefined)
    }),
];

/// The arguments of `transferArrayBuffer`.
fn transferred<'c>(call: &'c Call<'_>, message: &str) -> Completion<(u32, &'c Object)> {
    let id = js::to_uint32(call.borrowed(0))?;
    let buffer = call.borrowed(1);
    match buffer {
        Value::Object(object) if is_buffer_of_bytes(buffer) => Ok((id, object)),
        _ => Err(invalid_argument(message)),
    }
}

fn failed(name: &str) -> Throw {
    plain_error(&format!("{name}() failed"))
}

const READING: &[(&str, u32, js::Code)] = &[
    ("readHeader", 0, |call| {
        if own::<WireReader>(call)?.read_header() {
            Ok(true.into())
        } else {
            let message =
                "Unable to deserialize cloned data due to invalid or unsupported version.";
            Err(plain_error(message))
        }
    }),
    ("readValue", 0, |call| {
        own::<WireReader>(call)?.read_value(&Reading(call.this))
    }),
    ("getWireFormatVersion", 0, |call| {
        Ok(f64::from(own::<WireReader>(call)?.version()).into())
    }),
    ("transferArrayBuffer", 0, |call| {
        let reader = own::<WireReader>(call)?;
        let message = "arrayBuffer must be an ArrayBuffer or SharedArrayBuffer";
        let (id, buffer) = transferred(call, message)?;
        reader.transfer(id, buffer);
        Ok(Value::Undefined)
    }),
    ("readUint32", 0, |call| {
        let value = own::<WireReader>(call)?.read_varint();
        let value = value.ok_or_else(|| failed("ReadUint32"))?;
        Ok(f64::from(low_bits(value)).into())
    }),
    ("readUint64", 0, |call| {
        let value = own::<WireReader>(call)?.read_varint();
        let value = value.ok_or_else(|| failed("ReadUint64"))?;
        let parts = [low_bits(value >> 32), low_bits(value)];
        let parts = parts.map(|part| f64::from(part).into());
        Ok(js::create_array_from_list(parts).into())
    }),
    ("readDouble", 0, |call| {
        let value = own::<WireReader>(call)?.read_double();
        Ok(value.ok_or_else(|| failed("ReadDouble"))?.into())
    }),
    ("_readRawBytes", 0, |call| {
        let reader = own::<WireReader>(call)?;
        let length = js::to_integer_or_infinity(call.borrowed(0))?;
        let start = (length >= 0.0).then(|| reader.skip(to_length(length)));
        let start = start.flatten().ok_or_else(|| failed("ReadRawBytes"))?;
        Ok(from_length(start).into())
    }),
];

#[expect(clippy::cast_possible_truncation, reason = "it takes the lowest bits")]
const fn low_bits(value: u64) -> u32 {
    value as u32
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "saturates"
)]
const fn to_length(value: f64) -> usize {
    value as usize
}

#[expect(clippy::cast_precision_loss, reason = "no memory is that large")]
const fn from_length(length: usize) -> f64 {
    length as f64
}

/// `readRawBytes(length)`, which returns a part of the buffer that is read.
fn read_raw_bytes(call: &Call<'_>) -> Completion {
    let length = call.borrowed(0);
    let read = Method::member(call.this, js::site!("_readRawBytes"))?;
    let offset = read.call(std::slice::from_ref(length), "this._readRawBytes")?;
    let offset = js::to_integer_or_infinity(&offset)?;
    let bytes = js::get_v_at(call.this, js::site!("buffer"))?;
    let part = js::viewed_part(&bytes).and_then(|(buffer, start, _)| {
        let start = start + to_length(offset);
        let all = js::with_bytes(&Value::from(&buffer), <[u8]>::len)?;
        // Without a length, it is all that follows.
        let length = match length {
            Value::Undefined => all.checked_sub(start)?,
            length => to_length(js::to_integer_or_infinity(length).ok()?),
        };
        let is_inside = start.checked_add(length)? <= all;
        is_inside.then(|| js::uint8_view(buffer, start, length, buffer::prototype()))
    });
    match part {
        Some(part) => Ok(part.into()),
        None => Err(js::range_error("Invalid typed array length")),
    }
}

/// Calls a method of an object with numbers or bytes, as Node's own subclasses do.
fn write_part(this: &Value, site: &'static js::Site, part: Value, source: &str) -> Completion<()> {
    Method::member(this, site)?.call(&[part], source)?;
    Ok(())
}

/// `_writeHostObject(view)` of `DefaultSerializer`: the number of its class, and only the bytes it
/// shows.
fn write_view(call: &Call<'_>) -> Completion {
    let (this, view) = (call.this, call.borrowed(0));
    let class = js::get_v_at(view, js::site!("constructor"))?;
    let index = if class.as_object() == Some(&buffer::constructor()) {
        Some(BUFFER)
    } else {
        let tag = js::object_to_string(view)?.to_string();
        VIEWS.iter().enumerate().position(|(index, name)| {
            index != BUFFER && tag.strip_prefix("[object ") == Some(&format!("{name}]"))
        })
    };
    let part = index.and_then(|index| Some((index, js::viewed_part(view)?)));
    let Some((index, (bytes, start, length))) = part else {
        let class = js::get_v_at(this, js::site!("_getDataCloneError"))?;
        let message = format!("Unserializable host object: {}", js::inspect(view));
        let source = "this._getDataCloneError";
        let error = js::evaluate_new(&class, &[message.into()], source)?;
        return Err(Throw::new(error));
    };
    let source = "this.writeUint32";
    write_part(
        this,
        js::site!("writeUint32"),
        from_length(index).into(),
        source,
    )?;
    write_part(
        this,
        js::site!("writeUint32"),
        from_length(length).into(),
        source,
    )?;
    let class = js::get_v_at(
        &js::uint8_array_constructor().into(),
        js::site!("prototype"),
    )?;
    let prototype = class.as_object().cloned().unwrap_or_default();
    let bytes = js::uint8_view(bytes, start, length, prototype);
    write_part(
        this,
        js::site!("writeRawBytes"),
        bytes.into(),
        "this.writeRawBytes",
    )?;
    Ok(Value::Undefined)
}

/// `_readHostObject()` of `DefaultDeserializer`.
fn read_view(call: &Call<'_>) -> Completion {
    let this = call.this;
    let number = |site| -> Completion<usize> {
        let value = Method::member(this, site)?.call(&[], "this.readUint32")?;
        Ok(to_length(js::to_number(&value)?))
    };
    let index = number(js::site!("readUint32"))?;
    let class = match VIEWS.get(index) {
        Some(_) if index == BUFFER => buffer::constructor().into(),
        Some(name) => get(&js::host_global(), name)?,
        None => Value::Undefined,
    };
    let length = number(js::site!("readUint32"))?;
    let read = Method::member(this, js::site!("_readRawBytes"))?;
    let offset = read.call(&[from_length(length).into()], "this._readRawBytes")?;
    let offset = to_length(js::to_number(&offset)?);
    let size = js::get_v_at(&class, js::site!("BYTES_PER_ELEMENT"))?;
    let size = match to_length(js::to_number(&size)?) {
        0 => 1,
        size => size,
    };
    let source = js::get_v_at(this, js::site!("buffer"))?;
    let Some((bytes, start, _)) = js::viewed_part(&source) else {
        return Err(js::type_error("this.buffer is not a view"));
    };
    let start = start + offset;
    if index == BUFFER {
        return Ok(js::uint8_view(bytes, start, length, buffer::prototype()).into());
    }
    let new_view = |buffer: Value, start: usize| {
        let length = from_length(length) / from_length(size);
        let start = from_length(start);
        js::evaluate_new(&class, &[buffer, start.into(), length.into()], "ctor")
    };
    if start.is_multiple_of(size) {
        return new_view(bytes.into(), start);
    }
    let copy = js::with_bytes(&source, |bytes| {
        let part = bytes.get(offset..offset + length);
        part.unwrap_or_default().to_vec()
    });
    let copy = js::create_uint8_array(copy.unwrap_or_default());
    match js::viewed_part(&copy.into()) {
        Some((copy, ..)) => new_view(copy.into(), 0),
        None => Ok(Value::Undefined),
    }
}

fn new_writer(call: &Call<'_>, prototype: &Object) -> Completion<Object> {
    let prototype = js::prototype_for(call, prototype)?;
    let writer = Box::new(WireWriter::default());
    Ok(js::host_object(&prototype.into(), writer))
}

fn new_reader(call: &Call<'_>, prototype: &Object) -> Completion {
    let bytes = call.borrowed(0);
    let reader = WireReader::new(bytes)
        .ok_or_else(|| invalid_argument("buffer must be a TypedArray or a DataView"))?;
    let prototype = js::prototype_for(call, prototype)?;
    let object = js::host_object(&prototype.into(), Box::new(reader));
    object.define_value("buffer", bytes.clone(), Attributes::ALL);
    Ok(object.into())
}

fn make_classes() -> Completion<Classes> {
    let serializer = js::native_class("Serializer", 0, None, |call| {
        needs_new_code(call, "Serializer")?;
        let prototype = with_classes(|classes| classes.serializer.1.clone())?;
        Ok(new_writer(call, &prototype)?.into())
    })?;
    serializer.1.define_functions(WRITING);
    let error = js::host_global_at(js::site!("Error"))?;
    let data_clone_error = "_getDataCloneError";
    serializer
        .1
        .define_value(data_clone_error, error, Attributes::ALL);

    let deserializer = js::native_class("Deserializer", 1, None, |call| {
        needs_new_code(call, "Deserializer")?;
        new_reader(
            call,
            &with_classes(|classes| classes.deserializer.1.clone())?,
        )
    })?;
    deserializer.1.define_functions(READING);
    deserializer
        .1
        .define_functions(&[("readRawBytes", 1, read_raw_bytes)]);

    let default_serializer =
        js::native_class("DefaultSerializer", 0, Some(&serializer.0), |call| {
            needs_new(call, "DefaultSerializer")?;
            let prototype = with_classes(|classes| classes.default_serializer.1.clone())?;
            let object = Value::from(new_writer(call, &prototype)?);
            let site = js::site!("_setTreatArrayBufferViewsAsHostObjects");
            let source = "this._setTreatArrayBufferViewsAsHostObjects";
            write_part(&object, site, true.into(), source)?;
            Ok(object)
        })?;
    default_serializer
        .1
        .define_methods(&[("_writeHostObject", 1, write_view)]);

    let default_deserializer =
        js::native_class("DefaultDeserializer", 0, Some(&deserializer.0), |call| {
            needs_new(call, "DefaultDeserializer")?;
            let prototype = with_classes(|classes| classes.default_deserializer.1.clone())?;
            new_reader(call, &prototype)
        })?;
    default_deserializer
        .1
        .define_methods(&[("_readHostObject", 0, read_view)]);
    Ok(Classes {
        serializer,
        deserializer,
        default_serializer,
        default_deserializer,
    })
}

fn serialize(call: &Call<'_>) -> Completion {
    let class = with_classes(|classes| classes.default_serializer.0.clone())?;
    let writer = js::evaluate_new(&class.into(), &[], "DefaultSerializer")?;
    Method::member(&writer, js::site!("writeHeader"))?.call(&[], "ser.writeHeader")?;
    let value = call.argument(0);
    write_part(&writer, js::site!("writeValue"), value, "ser.writeValue")?;
    Method::member(&writer, js::site!("releaseBuffer"))?.call(&[], "ser.releaseBuffer")
}

fn deserialize(call: &Call<'_>) -> Completion {
    let class = with_classes(|classes| classes.default_deserializer.0.clone())?;
    let class = Value::from(class);
    let reader = js::evaluate_new(&class, &[call.argument(0)], "DefaultDeserializer")?;
    Method::member(&reader, js::site!("readHeader"))?.call(&[], "der.readHeader")?;
    Method::member(&reader, js::site!("readValue"))?.call(&[], "der.readValue")
}

fn heap_statistics() -> Value {
    thread_local!(static MOST: Cell<f64> = const { Cell::new(0.0) });
    let [total, used] = usage::heap_bytes();
    let [limit, available] = usage::memory_limits();
    let most = MOST.get().max(total);
    MOST.set(most);
    let limit = if limit.is_finite() && limit > 0.0 {
        limit
    } else {
        total + available
    };
    let statistics = [
        ("total_heap_size", total),
        ("total_heap_size_executable", 0.0),
        ("total_physical_size", total),
        ("total_available_size", available),
        ("used_heap_size", used),
        ("heap_size_limit", limit),
        ("malloced_memory", total),
        ("peak_malloced_memory", most),
        ("does_zap_garbage", 0.0),
        ("number_of_native_contexts", 1.0),
        ("number_of_detached_contexts", 0.0),
        ("total_global_handles_size", 0.0),
        ("used_global_handles_size", 0.0),
        ("external_memory", 0.0),
    ];
    object(statistics.map(|(name, value)| (name, value.into()))).into()
}

const SPACES: [&str; 11] = [
    "read_only_space",
    "new_space",
    "old_space",
    "code_space",
    "shared_space",
    "trusted_space",
    "new_large_object_space",
    "large_object_space",
    "code_large_object_space",
    "shared_large_object_space",
    "trusted_large_object_space",
];

/// Every object is in what is the old space there.
fn heap_space_statistics() -> Value {
    let [total, used] = usage::heap_bytes();
    let spaces = SPACES.map(|name| {
        let is_old = name == "old_space";
        let of = |size: f64| Value::from(if is_old { size } else { 0.0 });
        let space = object([
            ("space_name", name.into()),
            ("space_size", of(total)),
            ("space_used_size", of(used)),
            ("space_available_size", of(total - used)),
            ("physical_space_size", of(total)),
        ]);
        Value::from(space)
    });
    js::create_array_from_list(spaces).into()
}

fn heap_code_statistics() -> Value {
    let names = [
        "code_and_metadata_size",
        "bytecode_and_metadata_size",
        "external_script_source_size",
        "cpu_profiler_metadata_size",
    ];
    object(names.map(|name| (name, 0.0.into()))).into()
}

fn cpp_heap_statistics(call: &Call<'_>) -> Completion {
    let kind = match call.argument(0) {
        Value::Undefined => "detailed".into(),
        kind => kind,
    };
    let is_known = matches!(&kind, Value::String(own) if *own == *"brief" || *own == *"detailed");
    if !is_known {
        let reason = "must be one of: 'brief', 'detailed'";
        return Err(invalid_value("type", &kind, reason));
    }
    let list = || Value::from(js::create_array_from_list([]));
    let statistics = object([
        ("committed_size_bytes", 0.0.into()),
        ("resident_size_bytes", 0.0.into()),
        ("used_size_bytes", 0.0.into()),
        ("space_statistics", list()),
        ("type_names", list()),
        ("detail_level", kind),
    ]);
    Ok(statistics.into())
}

/// The class `GCProfiler`, which there is nothing to say for: `stop` only has the times.
fn profiler_class() -> Completion<Object> {
    /// When it started.
    #[derive(Default)]
    struct Profiler(Cell<Option<f64>>);

    let (constructor, prototype) = js::native_class("GCProfiler", 0, None, |call| {
        needs_new(call, "GCProfiler")?;
        let class = js::get_v_at(&call.function.into(), js::site!("prototype"))?;
        let default = class.as_object().cloned().unwrap_or_default();
        let prototype = js::prototype_for(call, &default)?;
        let profiler = Box::new(Profiler::default());
        Ok(js::host_object(&prototype.into(), profiler).into())
    })?;
    prototype.define_methods(&[
        ("start", 0, |call| {
            let Profiler(start) = own(call)?;
            start.set(start.get().or_else(|| Some(date_now())));
            Ok(Value::Undefined)
        }),
        ("stop", 0, |call| {
            let Profiler(start) = own(call)?;
            let Some(start) = start.take() else {
                return Ok(Value::Undefined);
            };
            let profile = object([
                ("version", 1.0.into()),
                ("startTime", start.into()),
                ("statistics", js::create_array_from_list([]).into()),
                ("endTime", date_now().into()),
            ]);
            Ok(profile.into())
        }),
    ]);
    Ok(constructor)
}

fn startup_snapshot() -> Object {
    let not_building = |name: &str| {
        closure(name, [], |_| {
            let message = "Operation cannot be invoked when not building startup snapshot";
            let code = "ERR_NOT_BUILDING_SNAPSHOT";
            Err(js::coded_error(ErrorKind::Error, code, message))
        })
    };
    object(
        [
            "addDeserializeCallback",
            "addSerializeCallback",
            "setDeserializeMainFunction",
        ]
        .map(|name| (name, not_building(name))),
    )
}

/// `node:v8`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        exports.define_functions(&[
            ("cachedDataVersionTag", 0, |_| Ok(0.0.into())),
            ("getHeapStatistics", 0, |_| Ok(heap_statistics())),
            ("getHeapSpaceStatistics", 0, |_| Ok(heap_space_statistics())),
            ("getHeapCodeStatistics", 0, |_| Ok(heap_code_statistics())),
            ("getCppHeapStatistics", 0, cpp_heap_statistics),
            ("setFlagsFromString", 1, |call| {
                check_string(call.borrowed(0), "flags")?;
                Ok(Value::Undefined)
            }),
        ]);
        let classes = with_classes(|classes| {
            [
                ("Serializer", &classes.serializer),
                ("Deserializer", &classes.deserializer),
                ("DefaultSerializer", &classes.default_serializer),
                ("DefaultDeserializer", &classes.default_deserializer),
            ]
            .map(|(name, class)| (name, class.0.clone()))
        })?;
        for (name, class) in classes {
            exports.define_value(name, class, Attributes::ALL);
        }
        exports.define_functions(&[
            ("deserialize", 1, deserialize),
            ("takeCoverage", 0, |_| Ok(Value::Undefined)),
            ("stopCoverage", 0, |_| Ok(Value::Undefined)),
            ("serialize", 1, serialize),
        ]);
        let snapshot = startup_snapshot();
        snapshot.define_functions(&[("isBuildingSnapshot", 0, |_| Ok(false.into()))]);
        exports.define_value("startupSnapshot", snapshot, Attributes::ALL);
        exports.define_functions(&[("setHeapSnapshotNearHeapLimit", 1, |call| {
            check_integer(call.borrowed(0), "limit", 1.0, f64::from(u32::MAX))?;
            Ok(Value::Undefined)
        })]);
        exports.define_value("GCProfiler", profiler_class()?, Attributes::ALL);
        exports.define_functions(&[("isStringOneByteRepresentation", 1, |call| {
            let content = check_string(call.borrowed(0), "content")?;
            Ok(content.is_one_byte().into())
        })]);
        exports
    });
    Ok(exports.into())
}
