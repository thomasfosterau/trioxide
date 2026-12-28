//! V8's format for values, which `node:v8` reads and writes: a tag for each value, then its parts.
//! Others store it, so it has to be exactly the same.
//!
//! What a [`WireHooks`] or a [`WireSource`] runs can use the same writer or reader, so nothing is
//! borrowed while it does.

use std::cell::{Cell, RefCell};

use num_bigint::{BigInt as Large, Sign};
use rustc_hash::FxHashMap;

use super::{
    Slots,
    collections::Table,
    date,
    regexp::{self, RegExp},
    typed_array::{self, Buffer, Element},
};
use crate::{
    Attributes, BigInt, Completion, JsString, Object, PropertyKey, PropertyValue, Throw, Value,
    array::{Array, array_create},
    create_data_property_or_throw, error,
    function::Depth,
    get_v_at, key,
    realm::intrinsics,
    site,
    string::Units,
    to_property_key, to_string,
};

const VERSION: u32 = 15;

/// The flags of a regular expression by their bits. The one that is `-` is V8's own.
const FLAGS: &[u8; 9] = b"gimyus-dv";

/// Of a view: that its length changes with that of its buffer.
const IS_TRACKING: u32 = 1;
/// Of a view: that its buffer can change its length.
const IS_RESIZABLE: u32 = 2;

/// What a program does while a value is written.
pub trait WireHooks {
    /// The error for something that can't be written.
    fn data_clone_error(&self, message: &str) -> Throw;

    /// Writes a view of an `ArrayBuffer`, if [`WireWriter::set_has_host_views`] says so. Returns
    /// false if there is nothing that does.
    fn write_view(&self, view: &Value) -> Completion<bool>;

    /// What a `SharedArrayBuffer` is written as.
    fn shared_id(&self, buffer: &Value) -> Completion<Option<u32>>;
}

/// What a program does while a value is read.
pub trait WireSource {
    /// Reads what [`WireHooks::write_view`] wrote.
    fn read_view(&self) -> Completion<Option<Object>>;

    /// The `SharedArrayBuffer` that was written as `id`.
    fn shared_buffer(&self, id: u32) -> Completion<Option<Object>>;
}

/// The objects that were written, by their addresses.
#[derive(Default)]
struct Written {
    ids: FxHashMap<usize, u32>,
    /// Keeps them, so that nothing else gets their addresses.
    objects: Vec<Object>,
}

/// Writes values.
#[derive(Default)]
pub struct WireWriter {
    bytes: RefCell<Vec<u8>>,
    written: RefCell<Written>,
    transferred: RefCell<Vec<(Object, u32)>>,
    has_host_views: Cell<bool>,
}

fn as_int32(number: f64) -> Option<i32> {
    #[expect(clippy::cast_possible_truncation, reason = "it is compared")]
    let integer = number as i32;
    (f64::from(integer).to_bits() == number.to_bits()).then_some(integer)
}

fn push_varint(bytes: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        bytes.push(value.to_le_bytes()[0] | 0x80);
        value >>= 7;
    }
    bytes.push(value.to_le_bytes()[0]);
}

fn push_number(bytes: &mut Vec<u8>, number: f64) {
    if let Some(integer) = as_int32(number) {
        bytes.push(b'I');
        push_varint(
            bytes,
            ((integer << 1) ^ (integer >> 31)).cast_unsigned().into(),
        );
    } else {
        push_double(bytes, b'N', number);
    }
}

fn push_double(bytes: &mut Vec<u8>, tag: u8, number: f64) {
    bytes.push(tag);
    bytes.extend(number.to_le_bytes());
}

fn push_string(bytes: &mut Vec<u8>, text: &JsString) {
    let latin1: Vec<u8>;
    let units = match text.units() {
        Units::Utf16(units) if !Units::Utf16(units).is_wide() => {
            latin1 = units.iter().map(|unit| unit.to_le_bytes()[0]).collect();
            Units::Latin1(&latin1)
        }
        units => units,
    };
    match units {
        Units::Latin1(units) => {
            bytes.push(b'"');
            push_varint(bytes, units.len() as u64);
            bytes.extend(units);
        }
        Units::Utf16(units) => {
            let length = units.len() * 2;
            let width = (length.ilog2() / 7 + 1) as usize;
            // The text starts at an even place, so that it can be used where it is.
            if (bytes.len() + 1 + width) % 2 == 1 {
                bytes.push(0);
            }
            bytes.push(b'c');
            push_varint(bytes, length as u64);
            bytes.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
        }
    }
}

fn push_bigint(bytes: &mut Vec<u8>, number: &BigInt) {
    let large = number.large();
    let digits = large.iter_u64_digits();
    let sign = u64::from(number.is_negative());
    push_varint(bytes, digits.len() as u64 * 16 + sign);
    bytes.extend(digits.flat_map(u64::to_le_bytes));
}

const fn view_tag(element: Option<Element>) -> u8 {
    match element {
        None => b'?',
        Some(Element::Int8) => b'b',
        Some(Element::Uint8) => b'B',
        Some(Element::Uint8Clamped) => b'C',
        Some(Element::Int16) => b'w',
        Some(Element::Uint16) => b'W',
        Some(Element::Int32) => b'd',
        Some(Element::Uint32) => b'D',
        Some(Element::Float16) => b'h',
        Some(Element::Float32) => b'f',
        Some(Element::Float64) => b'F',
        Some(Element::BigInt64) => b'q',
        Some(Element::BigUint64) => b'Q',
    }
}

impl WireWriter {
    fn tag(&self, tag: u8) {
        self.bytes.borrow_mut().push(tag);
    }

    /// Writes what says which version of the format it is.
    pub fn write_header(&self) {
        self.tag(0xff);
        self.write_varint(VERSION.into());
    }

    /// Writes an integer, whose smaller values take fewer bytes.
    pub fn write_varint(&self, value: u64) {
        push_varint(&mut self.bytes.borrow_mut(), value);
    }

    /// Writes the 8 bytes of a number.
    pub fn write_double(&self, value: f64) {
        self.write_bytes(&value.to_le_bytes());
    }

    /// Writes bytes as they are.
    pub fn write_bytes(&self, bytes: &[u8]) {
        self.bytes.borrow_mut().extend(bytes);
    }

    /// Takes the bytes written so far.
    pub fn release(&self) -> Vec<u8> {
        self.bytes.take()
    }

    /// Has an `ArrayBuffer` written as only this number.
    pub fn transfer(&self, id: u32, buffer: &Object) {
        self.transferred.borrow_mut().push((buffer.clone(), id));
    }

    /// Sets whether views of an `ArrayBuffer` are written by [`WireHooks::write_view`].
    pub fn set_has_host_views(&self, has_host_views: bool) {
        self.has_host_views.set(has_host_views);
    }

    /// Writes a value.
    pub fn write_value(&self, value: &Value, hooks: &dyn WireHooks) -> Completion<()> {
        let mut bytes = self.bytes.borrow_mut();
        match value {
            Value::Undefined => bytes.push(b'_'),
            Value::Null => bytes.push(b'0'),
            Value::Boolean(own) => bytes.push(if own.get() { b'T' } else { b'F' }),
            Value::Number(own) => push_number(&mut bytes, own.get()),
            Value::BigInt(own) => {
                bytes.push(b'Z');
                push_bigint(&mut bytes, own);
            }
            Value::String(own) => push_string(&mut bytes, own),
            Value::Symbol(_) => {
                drop(bytes);
                return Err(cannot_write(value, hooks));
            }
            Value::Object(object) => {
                drop(bytes);
                let _depth = Depth::enter()?;
                return self.write_object(object, value, hooks);
            }
        }
        Ok(())
    }

    fn write_object(
        &self,
        object: &Object,
        value: &Value,
        hooks: &dyn WireHooks,
    ) -> Completion<()> {
        if object.is_callable() {
            return Err(cannot_write(value, hooks));
        }
        let is_new = !self.write_known(object);
        if !is_new {
            return Ok(());
        }
        if !self.has_host_views.get()
            && let Some(buffer) = typed_array::buffer_of(object)
        {
            self.write_value(&buffer.into(), hooks)?;
        }
        self.remember(object);
        match object.slots() {
            Slots::Array(array) => self.write_array(object, array, value, hooks),
            Slots::TypedArray(_) | Slots::DataView(_) => self.write_view(object, value, hooks),
            Slots::ArrayBuffer(buffer) => self.write_buffer(object, buffer, value, hooks),
            Slots::Map(table) => {
                self.tag(b';');
                let entries = table.entries();
                for (key, value) in &entries {
                    self.write_value(key, hooks)?;
                    self.write_value(value, hooks)?;
                }
                self.write_end(b':', entries.len() as u64 * 2);
                Ok(())
            }
            Slots::Set(table) => {
                self.tag(b'\'');
                let entries = table.entries();
                for (value, _) in &entries {
                    self.write_value(value, hooks)?;
                }
                self.write_end(b',', entries.len() as u64);
                Ok(())
            }
            _ if object.is_error() => self.write_error(object, value, hooks),
            _ if self.write_simple(object) => Ok(()),
            slots if is_plain(object, slots) => {
                self.tag(b'o');
                let keys = object.own_property_keys()?;
                let count = self.write_properties(object, value, &keys, hooks)?;
                self.write_end(b'{', count);
                Ok(())
            }
            _ => Err(cannot_write(value, hooks)),
        }
    }

    /// Writes where an object is, if it was written before.
    fn write_known(&self, object: &Object) -> bool {
        let known = self.written.borrow().ids.get(&object.address()).copied();
        if let Some(id) = known {
            self.write_end(b'^', id.into());
        }
        known.is_some()
    }

    fn remember(&self, object: &Object) {
        let mut written = self.written.borrow_mut();
        let id = u32::try_from(written.objects.len()).unwrap_or(u32::MAX);
        written.ids.insert(object.address(), id);
        written.objects.push(object.clone());
    }

    fn write_end(&self, tag: u8, count: u64) {
        let mut bytes = self.bytes.borrow_mut();
        bytes.push(tag);
        push_varint(&mut bytes, count);
    }

    /// Writes an object that has no others in it, if it is one.
    fn write_simple(&self, object: &Object) -> bool {
        let bytes = &mut *self.bytes.borrow_mut();
        match object.slots() {
            Slots::Date(time) => push_double(bytes, b'D', time.get()),
            Slots::Boolean(own) => bytes.push(if *own { b'y' } else { b'x' }),
            Slots::Number(own) => push_double(bytes, b'n', *own),
            Slots::BigInt(own) => {
                bytes.push(b'z');
                push_bigint(bytes, own);
            }
            Slots::String(own) => {
                bytes.push(b's');
                push_string(bytes, own);
            }
            Slots::RegExp(regexp, _) => {
                let regexp = regexp.borrow();
                bytes.push(b'R');
                push_string(bytes, &regexp.source);
                let flags = regexp.flags.to_string();
                let bits = FLAGS.iter().enumerate();
                let bits = bits.filter(|(_, flag)| flags.as_bytes().contains(flag));
                push_varint(bytes, bits.map(|(index, _)| 1 << index).sum());
            }
            _ => return false,
        }
        true
    }

    /// Writes the enumerable properties that are still there when it's their turn, and returns how
    /// many.
    fn write_properties(
        &self,
        object: &Object,
        value: &Value,
        keys: &[PropertyKey],
        hooks: &dyn WireHooks,
    ) -> Completion<u64> {
        let mut count = 0;
        for key in keys {
            if matches!(key, PropertyKey::Symbol(_)) {
                continue;
            }
            let Some(own) = object.get_own_property(key)? else {
                continue;
            };
            if !own.attributes.enumerable {
                continue;
            }
            match key {
                PropertyKey::Index(index) => {
                    push_number(&mut self.bytes.borrow_mut(), f64::from(*index));
                }
                key => push_string(&mut self.bytes.borrow_mut(), &key.to_js_string()),
            }
            let part = match own.value {
                PropertyValue::Data(part) => part,
                PropertyValue::Accessor(..) => object.get(key, value)?,
            };
            self.write_value(&part, hooks)?;
            count += 1;
        }
        Ok(count)
    }

    fn write_array(
        &self,
        object: &Object,
        array: &Array,
        value: &Value,
        hooks: &dyn WireHooks,
    ) -> Completion<()> {
        let length = array.length();
        let here = |array: &Array| {
            let elements = array.elements.borrow();
            elements.here().map(|elements| {
                elements.len() == length as usize && elements.iter().all(Option::is_some)
            })
        };
        let is_dense = if let Some(is_dense) = here(array) {
            is_dense
        } else {
            // V8 keeps those with accessors as sparse ones.
            let mut is_dense = true;
            for index in 0..length {
                let own = object.get_own_property(&PropertyKey::Index(index))?;
                is_dense = own.is_some_and(|own| matches!(own.value, PropertyValue::Data(_)));
                if !is_dense {
                    break;
                }
            }
            is_dense
        };
        let keys = object.own_property_keys()?;
        if !is_dense {
            self.write_end(b'a', length.into());
            let count = self.write_properties(object, value, &keys, hooks)?;
            self.write_end(b'@', count);
            self.write_varint(length.into());
            return Ok(());
        }
        self.write_end(b'A', length.into());
        if !self.write_numbers(array) {
            for index in 0..length {
                let key = PropertyKey::Index(index);
                let element = if let Some(element) = array.get(index) {
                    Some(element)
                } else if index < array.length() && object.has_own(&key)? {
                    Some(object.get(&key, value)?)
                } else {
                    None
                };
                match element {
                    Some(element) => self.write_value(&element, hooks)?,
                    None => self.tag(b'-'),
                }
            }
        }
        let keys = keys.get(length as usize..).unwrap_or_default();
        let count = self.write_properties(object, value, keys, hooks)?;
        self.write_end(b'$', count);
        self.write_varint(length.into());
        Ok(())
    }

    /// Writes the elements of an array if they all are numbers. V8 keeps them as doubles if one of
    /// them has to be one, and writes them so.
    fn write_numbers(&self, array: &Array) -> bool {
        let elements = array.elements.borrow();
        let number = |element: &Option<Value>| match element {
            Some(Value::Number(own)) => Some(own.get()),
            _ => None,
        };
        let Some(elements) = elements.here() else {
            return false;
        };
        let Some(numbers) = elements.iter().map(number).collect::<Option<Vec<f64>>>() else {
            return false;
        };
        let bytes = &mut *self.bytes.borrow_mut();
        if numbers.iter().all(|own| as_int32(*own).is_some()) {
            for own in numbers {
                push_number(bytes, own);
            }
        } else {
            for own in numbers {
                push_double(bytes, b'N', own);
            }
        }
        true
    }

    fn write_buffer(
        &self,
        object: &Object,
        buffer: &Buffer,
        value: &Value,
        hooks: &dyn WireHooks,
    ) -> Completion<()> {
        if buffer.is_shared() {
            let id = hooks.shared_id(value)?;
            let id = id.ok_or_else(|| cannot_write(value, hooks))?;
            self.write_end(b'u', id.into());
            return Ok(());
        }
        let transferred = self.transferred.borrow();
        let id = transferred.iter().rev().find(|(own, _)| own == object);
        if let Some((_, id)) = id {
            self.write_end(b't', (*id).into());
            return Ok(());
        }
        drop(transferred);
        let Some(length) = buffer.len() else {
            let message = "An ArrayBuffer is detached and could not be cloned.";
            return Err(hooks.data_clone_error(message));
        };
        let most = buffer.max_length();
        self.write_end(if most.is_some() { b'~' } else { b'B' }, length as u64);
        if let Some(most) = most {
            self.write_varint(most as u64);
        }
        typed_array::with_bytes(value, |bytes| self.write_bytes(bytes));
        Ok(())
    }

    fn write_view(&self, object: &Object, value: &Value, hooks: &dyn WireHooks) -> Completion<()> {
        if self.has_host_views.get() {
            self.tag(b'\\');
            return if hooks.write_view(value)? {
                Ok(())
            } else {
                Err(cannot_write(value, hooks))
            };
        }
        let (element, _, length) = typed_array::view_parts(object).expect("it is a view");
        let (buffer, offset, shown) = typed_array::viewed_part(value).expect("it is a view");
        let is_resizable = matches!(buffer.slots(), Slots::ArrayBuffer(own)
            if own.max_length().is_some() && !own.is_shared());
        let mut flags = 0;
        if length.is_none() {
            flags |= IS_TRACKING;
        }
        if is_resizable {
            flags |= IS_RESIZABLE;
        }
        self.tag(b'V');
        self.write_end(view_tag(element), offset as u64);
        // One that tracks the length of its buffer has none of its own.
        self.write_varint(length.map_or(0, |_| shown as u64));
        self.write_varint(flags.into());
        Ok(())
    }

    fn write_error(&self, error: &Object, value: &Value, hooks: &dyn WireHooks) -> Completion<()> {
        self.tag(b'r');
        let name = to_string(&get_v_at(value, site!("name"))?)?;
        if let Some((tag, _)) = ERRORS.iter().find(|(_, own)| name == **own) {
            self.tag(*tag);
        }
        if let Some(message) = error.get_own_property(&key!("message"))? {
            let message = match message.value {
                PropertyValue::Data(message) => to_string(&message)?,
                PropertyValue::Accessor(..) => "undefined".into(),
            };
            self.tag(b'm');
            push_string(&mut self.bytes.borrow_mut(), &message);
        }
        if let Value::String(stack) = get_v_at(value, site!("stack"))? {
            self.tag(b's');
            push_string(&mut self.bytes.borrow_mut(), &stack);
        }
        if error.get_own_property(&key!("cause"))?.is_some() {
            self.tag(b'c');
            self.write_value(&get_v_at(value, site!("cause"))?, hooks)?;
        }
        self.tag(b'.');
        Ok(())
    }
}

/// The tags of errors that aren't a plain `Error`.
const ERRORS: [(u8, &str); 6] = [
    (b'E', "EvalError"),
    (b'R', "RangeError"),
    (b'F', "ReferenceError"),
    (b'S', "SyntaxError"),
    (b'T', "TypeError"),
    (b'U', "URIError"),
];

fn cannot_write(value: &Value, hooks: &dyn WireHooks) -> Throw {
    hooks.data_clone_error(&format!("{} could not be cloned.", error::describe(value)))
}

/// Whether an object is written as its properties.
fn is_plain(object: &Object, slots: &Slots) -> bool {
    match slots {
        Slots::Ordinary(_) => *object != intrinsics().global,
        Slots::Boxed(_)
        | Slots::Instance(_)
        | Slots::Event(_)
        | Slots::EventTarget(_)
        | Slots::AbortController(_)
        | Slots::Host(_)
        | Slots::TextDecoder(_) => true,
        // To Node, those of a host are objects like others.
        Slots::Iterator(iterator) => iterator.is_of_host(),
        _ => false,
    }
}

/// Where a reader's bytes are.
enum Source {
    /// The program can change them.
    View(Value),
    /// Shared memory would be copied each time that something is read.
    Copy(Vec<u8>),
}

/// Reads what a [`WireWriter`] or V8 wrote.
pub struct WireReader {
    source: Source,
    position: Cell<usize>,
    version: Cell<u32>,
    objects: RefCell<Vec<Option<Object>>>,
    transferred: RefCell<FxHashMap<u32, Object>>,
}

#[cold]
fn damaged() -> Throw {
    error::error("Unable to deserialize cloned data.")
}

impl WireReader {
    /// A reader of the bytes that a view shows, unless `value` is none.
    pub fn new(value: &Value) -> Option<Self> {
        let (buffer, ..) = typed_array::viewed_part(value)?;
        let is_shared = matches!(buffer.slots(), Slots::ArrayBuffer(own) if own.is_shared());
        Some(Self {
            source: if is_shared {
                Source::Copy(typed_array::with_bytes(value, <[u8]>::to_vec)?)
            } else {
                Source::View(value.clone())
            },
            position: Cell::default(),
            version: Cell::default(),
            objects: RefCell::default(),
            transferred: RefCell::default(),
        })
    }

    /// Reads from the bytes that are left. `read` says how many it used too.
    fn next<T>(&self, read: impl FnOnce(&[u8]) -> Option<(T, usize)>) -> Option<T> {
        let start = self.position.get();
        let read = |bytes: &[u8]| read(bytes.get(start..)?);
        let (value, used) = match &self.source {
            Source::View(view) => typed_array::with_bytes(view, read)??,
            Source::Copy(bytes) => read(bytes)?,
        };
        self.position.set(start + used);
        Some(value)
    }

    /// Reads the next tag, which there can be zeros before.
    fn tag(&self) -> Option<u8> {
        self.next(|bytes| {
            let index = bytes.iter().position(|byte| *byte != 0)?;
            Some((bytes[index], index + 1))
        })
    }

    /// Reads a tag if it is the next one.
    fn has(&self, tag: u8) -> bool {
        let start = self.position.get();
        let is_next = self.tag() == Some(tag);
        if !is_next {
            self.position.set(start);
        }
        is_next
    }

    /// Reads what [`WireWriter::write_varint`] wrote, or its lowest 64 bits.
    pub fn read_varint(&self) -> Option<u64> {
        self.next(|bytes| {
            let mut value = 0;
            for (index, byte) in bytes.iter().enumerate() {
                if index < 10 {
                    value |= u64::from(byte & 0x7f) << (index * 7);
                }
                if *byte < 0x80 {
                    return Some((value, index + 1));
                }
            }
            None
        })
    }

    fn uint32(&self) -> Option<u32> {
        #[expect(clippy::cast_possible_truncation, reason = "V8 takes the lowest bits")]
        self.read_varint().map(|value| value as u32)
    }

    fn length(&self) -> Option<usize> {
        self.uint32().map(|value| value as usize)
    }

    /// Reads what [`WireWriter::write_double`] wrote.
    pub fn read_double(&self) -> Option<f64> {
        self.next(|bytes| Some((f64::from_le_bytes(*bytes.first_chunk()?), 8)))
    }

    /// Goes past this many bytes, and returns where they start.
    pub fn skip(&self, length: usize) -> Option<usize> {
        let start = self.position.get();
        self.next(|bytes| (length <= bytes.len()).then_some((start, length)))
    }

    fn take<T>(&self, length: usize, read: impl FnOnce(&[u8]) -> T) -> Option<T> {
        self.next(|bytes| Some((read(bytes.get(..length)?), length)))
    }

    /// Whether there are this many bytes.
    fn has_room(&self, length: usize) -> bool {
        self.next(|bytes| Some((bytes.len() >= length, 0)))
            .unwrap_or(false)
    }

    /// Reads what [`WireWriter::write_header`] wrote, and returns whether the version is one that
    /// can be read.
    pub fn read_header(&self) -> bool {
        let is_there = self.next(|bytes| (bytes.first() == Some(&0xff)).then_some(((), 1)));
        if is_there.is_some() {
            self.version.set(self.uint32().unwrap_or(0));
        }
        (1..=VERSION).contains(&self.version.get())
    }

    /// The version that the header has, or 0.
    pub fn version(&self) -> u32 {
        self.version.get()
    }

    /// Sets the buffer that [`WireWriter::transfer`] had the number of.
    pub fn transfer(&self, id: u32, buffer: &Object) {
        let before = self.transferred.borrow_mut().insert(id, buffer.clone());
        drop(before);
    }

    fn transferred(&self, id: u32) -> Option<Object> {
        self.transferred.borrow().get(&id).cloned()
    }

    /// Reads a value.
    pub fn read_value(&self, source: &dyn WireSource) -> Completion {
        let value = self.plain_value(source)?;
        if let Value::Object(buffer) = &value
            && matches!(buffer.slots(), Slots::ArrayBuffer(_))
            && self.has(b'V')
        {
            return Ok(self.view(buffer).ok_or_else(damaged)?.into());
        }
        Ok(value)
    }

    fn plain_value(&self, source: &dyn WireSource) -> Completion {
        let tag = self.tag().ok_or_else(damaged)?;
        let value = match tag {
            b'?' => {
                self.uint32().ok_or_else(damaged)?;
                let _depth = Depth::enter()?;
                return self.read_value(source);
            }
            b'_' => Some(Value::Undefined),
            b'0' => Some(Value::Null),
            b'T' => Some(true.into()),
            b'F' => Some(false.into()),
            b'I' => self.uint32().map(|value| {
                let value = (value >> 1).cast_signed() ^ -(value & 1).cast_signed();
                f64::from(value).into()
            }),
            b'U' => self.uint32().map(|value| f64::from(value).into()),
            b'N' => self.read_double().map(Value::from),
            b'Z' => self.bigint().map(Value::from),
            b'S' | b'"' | b'c' => self.string_of(tag).map(Value::from),
            b'^' => self.length().and_then(|id| {
                let objects = self.objects.borrow();
                Some(objects.get(id)?.as_ref()?.into())
            }),
            _ => {
                let _depth = Depth::enter()?;
                return self.object(tag, source).map(Value::from);
            }
        };
        value.ok_or_else(damaged)
    }

    fn string(&self) -> Option<JsString> {
        let tag = self.tag()?;
        self.string_of(tag)
    }

    fn string_of(&self, tag: u8) -> Option<JsString> {
        if !matches!(tag, b'S' | b'"' | b'c') {
            return None;
        }
        let length = self.length()?;
        if tag == b'c' && length % 2 == 1 {
            return None;
        }
        self.take(length, |bytes| match tag {
            b'S' => String::from_utf8_lossy(bytes).as_ref().into(),
            b'"' => JsString::from_latin1(&[bytes]),
            _ => {
                let units = bytes.as_chunks().0.iter();
                let units: Vec<u16> = units.map(|unit| u16::from_le_bytes(*unit)).collect();
                JsString::from_utf16(&units)
            }
        })
    }

    fn bigint(&self) -> Option<BigInt> {
        let field = self.length()?;
        let sign = if field & 1 == 1 {
            Sign::Minus
        } else {
            Sign::Plus
        };
        self.take(field >> 1, |bytes| Large::from_bytes_le(sign, bytes).into())
    }

    /// Reads an object that has no others in it, if the tag is of one.
    fn simple(&self, tag: u8) -> Completion<Option<Object>> {
        let realm = intrinsics();
        let with = |prototype: &Object, slots| Object::with_slots(Some(prototype.clone()), slots);
        let object = match tag {
            b'D' => self
                .read_double()
                .map(|it| date::create(date::time_clip(it))),
            b'y' | b'x' => Some(with(&realm.boolean_prototype, Slots::Boolean(tag == b'y'))),
            b'n' => self
                .read_double()
                .map(|it| with(&realm.number_prototype, Slots::Number(it))),
            b'z' => self
                .bigint()
                .map(|it| with(&realm.bigint_prototype, Slots::BigInt(it))),
            b's' => self
                .string()
                .map(|it| with(&realm.string_prototype, Slots::String(it))),
            b'R' => self.regexp(),
            b'B' | b'~' => self.buffer(tag == b'~'),
            b't' => self.uint32().and_then(|id| self.transferred(id)),
            _ => return Ok(None),
        };
        object.ok_or_else(damaged).map(Some)
    }

    fn regexp(&self) -> Option<Object> {
        let source = self.string()?;
        let bits = self.uint32()?;
        if bits >> FLAGS.len() != 0 {
            return None;
        }
        let flags = FLAGS.iter().enumerate();
        let flags = flags.filter(|(index, _)| bits & (1 << index) != 0);
        let flags: String = flags.map(|(_, flag)| char::from(*flag)).collect();
        // Not valid if there is a `-`.
        let regexp = RegExp::compile(&source, &flags.into()).ok()?;
        regexp::regexp_create(&regexp).as_object().cloned()
    }

    fn buffer(&self, is_resizable: bool) -> Option<Object> {
        let length = self.length()?;
        let most = if is_resizable {
            Some(self.length()?)
        } else {
            None
        };
        if most.is_some_and(|most| most < length) {
            return None;
        }
        let bytes = self.take(length, <[u8]>::to_vec)?;
        Some(typed_array::create_buffer(bytes, most))
    }

    /// Reads a view of a buffer, which is before it.
    fn view(&self, object: &Object) -> Option<Object> {
        let Slots::ArrayBuffer(buffer) = object.slots() else {
            return None;
        };
        let tag = self.tag()?;
        let element = if tag == b'?' {
            None
        } else {
            let mut elements = Element::ALL.into_iter();
            Some(elements.find(|own| view_tag(Some(*own)) == tag)?)
        };
        let offset = self.length()?;
        let length = self.length()?;
        let flags = if self.version.get() >= 14 {
            self.uint32()?
        } else {
            0
        };
        let size = element.map_or(1, Element::size);
        let is_inside = offset + length <= buffer.len()?;
        let is_resizable = buffer.max_length().is_some();
        if !is_inside
            || offset % size != 0
            || length % size != 0
            || (flags != 0 && !is_resizable)
            || (flags & IS_RESIZABLE != 0 && buffer.is_shared())
        {
            return None;
        }
        let length = (flags & IS_TRACKING == 0).then_some(length);
        let view = typed_array::create_view(element, offset, length, object.clone());
        self.objects.borrow_mut().push(Some(view.clone()));
        Some(view)
    }

    fn set(&self, id: usize, object: &Object) {
        self.objects.borrow_mut()[id] = Some(object.clone());
    }

    fn object(&self, tag: u8, source: &dyn WireSource) -> Completion<Object> {
        let id = self.objects.borrow().len();
        self.objects.borrow_mut().push(None);
        if let Some(object) = self.simple(tag)? {
            self.set(id, &object);
            return Ok(object);
        }
        let realm = intrinsics();
        let with = |prototype: &Object, slots| {
            let object = Object::with_slots(Some(prototype.clone()), slots);
            self.set(id, &object);
            object
        };
        Ok(match tag {
            b'o' => {
                let object = Object::new();
                self.set(id, &object);
                self.properties(&object, b'{', source)?;
                object
            }
            b'a' | b'A' => {
                let length = self.uint32().ok_or_else(damaged)?;
                if tag == b'A' && !self.has_room(length as usize) {
                    return Err(damaged());
                }
                let array = array_create(length.into(), None)?;
                self.set(id, &array);
                if tag == b'A' {
                    for index in 0..length {
                        if !self.has(b'-') {
                            let element = self.read_value(source)?;
                            let key = PropertyKey::Index(index);
                            create_data_property_or_throw(&array, &key, element)?;
                        }
                    }
                }
                self.properties(&array, if tag == b'A' { b'$' } else { b'@' }, source)?;
                if self.uint32() != Some(length) {
                    return Err(damaged());
                }
                array
            }
            b';' => {
                let map = with(&realm.map_prototype, Slots::Map(Table::default()));
                self.entries(&map, true, source)?;
                map
            }
            b'\'' => {
                let set = with(&realm.set_prototype, Slots::Set(Table::default()));
                self.entries(&set, false, source)?;
                set
            }
            b'u' => {
                let shared = self.uint32().ok_or_else(damaged)?;
                let buffer = source.shared_buffer(shared)?;
                let buffer = buffer.or_else(|| self.transferred(shared));
                let buffer = buffer.ok_or_else(damaged)?;
                self.set(id, &buffer);
                buffer
            }
            b'r' => {
                let error = error::without_message(realm.error_prototype.clone());
                self.set(id, &error);
                self.error(&error, source)?;
                error
            }
            b'\\' => {
                let view = source.read_view()?.ok_or_else(damaged)?;
                self.set(id, &view);
                view
            }
            _ => return Err(damaged()),
        })
    }

    fn entries(&self, object: &Object, is_map: bool, source: &dyn WireSource) -> Completion<()> {
        let (Slots::Map(table) | Slots::Set(table)) = object.slots() else {
            unreachable!("it was just made");
        };
        let end = if is_map { b':' } else { b',' };
        let mut count = 0;
        while !self.has(end) {
            let key = match self.read_value(source)? {
                Value::Number(own) => (own.get() + 0.0).into(),
                key => key,
            };
            let value = if is_map {
                self.read_value(source)?
            } else {
                Value::Undefined
            };
            table.set(key, value);
            count += if is_map { 2 } else { 1 };
        }
        if self.uint32() == Some(count) {
            Ok(())
        } else {
            Err(damaged())
        }
    }

    /// Reads properties and how many there are.
    fn properties(&self, object: &Object, end: u8, source: &dyn WireSource) -> Completion<()> {
        let mut count = 0;
        while !self.has(end) {
            let key = self.read_value(source)?;
            if !matches!(key, Value::String(_) | Value::Number(_)) {
                return Err(damaged());
            }
            let value = self.read_value(source)?;
            create_data_property_or_throw(object, &to_property_key(&key)?, value)?;
            count += 1;
        }
        if self.uint32() == Some(count) {
            Ok(())
        } else {
            Err(damaged())
        }
    }

    fn error(&self, error: &Object, source: &dyn WireSource) -> Completion<()> {
        let realm = intrinsics();
        let mut stack = None;
        loop {
            let tag = self.tag().ok_or_else(damaged)?;
            let prototype = match tag {
                b'E' => &realm.eval_error_prototype,
                b'R' => &realm.range_error_prototype,
                b'F' => &realm.reference_error_prototype,
                b'S' => &realm.syntax_error_prototype,
                b'T' => &realm.type_error_prototype,
                b'U' => &realm.uri_error_prototype,
                b'm' => {
                    let message = self.string().ok_or_else(damaged)?;
                    error.define("message", message.into(), Attributes::HIDDEN);
                    continue;
                }
                b'c' => {
                    let cause = self.read_value(source)?;
                    error.define("cause", cause, Attributes::HIDDEN);
                    continue;
                }
                b's' => {
                    stack = Some(self.string().ok_or_else(damaged)?);
                    continue;
                }
                b'.' => break,
                _ => return Err(damaged()),
            };
            error.set_prototype_of(Some(prototype.clone()))?;
        }
        match stack {
            Some(stack) => error::set_stack(error, stack),
            None => error.define("stack", Value::Undefined, Attributes::HIDDEN),
        }
        Ok(())
    }
}
