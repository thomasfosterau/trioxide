//! Messages between threads. What a message is of was cloned already, on the thread that sends
//! it: this takes that copy apart into something that another thread can have, and puts it
//! together again there.

use std::sync::Arc;

use rustc_hash::FxHashMap;

use crate::{
    Attributes, BigInt, Completion, JsString, Object, PropertyKey, Value,
    builtins::{
        Slots,
        collections::Table,
        date, dom_exception,
        regexp::{RegExp, regexp_create},
        shared_memory::SharedBlock,
        structured_clone::{self, data_clone_error},
        typed_array::{self, Element},
    },
    call, create_data_property_or_throw,
    function::SharedCode,
    get_v, get_v_at, key,
    realm::{Intrinsics, intrinsics},
    site,
    string::Flat,
};

/// A value on its way to another thread.
#[derive(Debug, Clone)]
pub struct Message {
    root: Part,
    objects: Vec<Packed>,
}

#[derive(Debug, Clone)]
enum Part {
    Undefined,
    Null,
    Boolean(bool),
    Number(f64),
    String(Flat),
    BigInt(num_bigint::BigInt),
    /// The index of an object.
    Object(usize),
}

#[derive(Debug, Clone)]
enum Packed {
    /// One that isn't complete yet.
    Pending,
    Ordinary(Vec<(Flat, Part)>),
    /// An array without holes or other properties.
    List(Vec<Part>),
    Array(f64, Vec<(Flat, Part)>),
    Map(Vec<(Part, Part)>),
    Set(Vec<Part>),
    /// The object of a primitive value.
    Primitive(Part),
    Date(f64),
    RegExp(Flat, Flat),
    Error {
        /// Which of [`error_prototypes`] it has.
        kind: usize,
        stack: Part,
        message: Option<Part>,
        cause: Option<Part>,
    },
    Exception(Flat, Flat),
    Buffer(Vec<u8>, Option<usize>),
    ImmutableBuffer(Vec<u8>),
    Shared(Arc<SharedBlock>, Option<usize>),
    View {
        /// `None` for a `DataView`.
        element: Option<Element>,
        offset: usize,
        length: Option<usize>,
        buffer: Part,
    },
    /// A function that threads share, which only the library sends.
    Function(SharedCode),
    /// An object of a class of the library, with what its steps say about it.
    Named(String, Part),
}

fn error_prototypes(realm: &Intrinsics) -> [&Object; 7] {
    [
        &realm.error_prototype,
        &realm.eval_error_prototype,
        &realm.range_error_prototype,
        &realm.reference_error_prototype,
        &realm.syntax_error_prototype,
        &realm.type_error_prototype,
        &realm.uri_error_prototype,
    ]
}

/// Packs what `structured_clone` returned. Nothing else may use it any more.
pub fn pack(value: &Value) -> Completion<Message> {
    let mut packer = Packer {
        places: FxHashMap::default(),
        sent: Vec::new(),
        objects: Vec::new(),
    };
    let root = packer.part(value)?;
    Ok(Message {
        root,
        objects: packer.objects,
    })
}

struct Packer {
    /// Where each object is, by its address.
    places: FxHashMap<usize, usize>,
    /// Keeps what `send` steps returned, so that nothing else gets its address.
    sent: Vec<Value>,
    objects: Vec<Packed>,
}

impl Packer {
    fn part(&mut self, value: &Value) -> Completion<Part> {
        Ok(match value {
            Value::Undefined => Part::Undefined,
            Value::Null => Part::Null,
            Value::Boolean(own) => Part::Boolean(own.get()),
            Value::Number(own) => Part::Number(own.get()),
            Value::String(own) => Part::String(own.to_flat()),
            Value::BigInt(own) => Part::BigInt(own.large().into_owned()),
            Value::Symbol(_) => unreachable!("symbols can't be cloned"),
            Value::Object(object) => {
                if let Some(place) = self.places.get(&object.address()) {
                    return Ok(Part::Object(*place));
                }
                let place = self.objects.len();
                self.places.insert(object.address(), place);
                self.objects.push(Packed::Pending);
                self.objects[place] = self.object(object, value)?;
                Part::Object(place)
            }
        })
    }

    fn object(&mut self, object: &Object, value: &Value) -> Completion<Packed> {
        if let Some(steps) = structured_clone::steps_of(object) {
            return self.named(&steps, value);
        }
        Ok(match object.slots() {
            Slots::Array(array) => match object.dense_elements() {
                Some(elements) if object.own_property_keys()?.len() == elements.len() + 1 => {
                    let parts = elements.iter().map(|element| self.part(element));
                    Packed::List(parts.collect::<Completion<_>>()?)
                }
                _ => Packed::Array(array.length().into(), self.properties(object, value)?),
            },
            Slots::Map(table) => {
                let entries = table.entries();
                let pairs = entries
                    .iter()
                    .map(|(key, value)| Ok((self.part(key)?, self.part(value)?)));
                Packed::Map(pairs.collect::<Completion<_>>()?)
            }
            Slots::Set(table) => {
                let entries = table.entries();
                let keys = entries.iter().map(|(key, _)| self.part(key));
                Packed::Set(keys.collect::<Completion<_>>()?)
            }
            Slots::Boolean(own) => Packed::Primitive(Part::Boolean(*own)),
            Slots::Number(own) => Packed::Primitive(Part::Number(*own)),
            Slots::String(own) => Packed::Primitive(Part::String(own.to_flat())),
            Slots::BigInt(own) => Packed::Primitive(Part::BigInt(own.large().into_owned())),
            Slots::Date(time) => Packed::Date(time.get()),
            Slots::RegExp(regexp, _) => {
                let regexp = regexp.borrow();
                Packed::RegExp(regexp.source.to_flat(), regexp.flags.to_flat())
            }
            _ if object.is_error() => self.error(object, value)?,
            Slots::ArrayBuffer(buffer) => {
                if let Some((block, max_length)) = typed_array::shared_block(buffer) {
                    Packed::Shared(block, max_length)
                } else {
                    let (bytes, max_length) = typed_array::take_buffer(buffer);
                    if buffer.is_immutable() {
                        Packed::ImmutableBuffer(bytes)
                    } else {
                        Packed::Buffer(bytes, max_length)
                    }
                }
            }
            Slots::TypedArray(_) | Slots::DataView(_) => {
                let buffer = typed_array::buffer_of(object).expect("it is a view");
                let (element, offset, length) =
                    typed_array::view_parts(object).expect("it is a view");
                Packed::View {
                    element,
                    offset,
                    length,
                    buffer: self.part(&buffer.into())?,
                }
            }
            Slots::Function(function) if let Some(code) = SharedCode::of(function) => {
                Packed::Function(code)
            }
            _ => Packed::Ordinary(self.properties(object, value)?),
        })
    }

    fn named(&mut self, steps: &Value, value: &Value) -> Completion<Packed> {
        let cannot = || data_clone_error("Cannot send this object to another thread.");
        let step = get_v_at(steps, site!("send"))?;
        let Value::String(name) = get_v_at(steps, site!("name"))? else {
            return Err(cannot());
        };
        let data = call(&step, steps, std::slice::from_ref(value))?;
        let part = self.part(&data)?;
        self.sent.push(data);
        Ok(Packed::Named(name.to_string(), part))
    }

    fn error(&mut self, object: &Object, value: &Value) -> Completion<Packed> {
        if let Some((name, message)) = dom_exception::parts(object) {
            return Ok(Packed::Exception(name.to_flat(), message.to_flat()));
        }
        let prototype = object.get_prototype_of()?;
        let kind = error_prototypes(intrinsics())
            .iter()
            .position(|own| prototype.as_ref() == Some(own));
        let stack = self.part(&get_v(value, &key!("stack"))?)?;
        let mut own = |name: PropertyKey| {
            Ok(match object.get_own_property(&name)? {
                Some(_) => Some(self.part(&get_v(value, &name)?)?),
                None => None,
            })
        };
        Ok(Packed::Error {
            kind: kind.unwrap_or(0),
            stack,
            message: own(key!("message"))?,
            cause: own(key!("cause"))?,
        })
    }

    fn properties(&mut self, object: &Object, value: &Value) -> Completion<Vec<(Flat, Part)>> {
        let mut properties = Vec::new();
        for key in object.own_property_keys()? {
            if matches!(object.get_own_property(&key)?, Some(own) if own.attributes.enumerable) {
                let part = self.part(&object.get(&key, value)?)?;
                properties.push((key.to_js_string().to_flat(), part));
            }
        }
        Ok(properties)
    }
}

impl Message {
    /// Makes the value on this thread.
    pub fn unpack(self) -> Completion {
        let made = vec![None; self.objects.len()];
        let mut unpacker = Unpacker {
            objects: self.objects,
            made,
        };
        unpacker.value(self.root)
    }
}

fn text(flat: Flat) -> JsString {
    JsString::from_flat(flat)
}

struct Unpacker {
    objects: Vec<Packed>,
    made: Vec<Option<Object>>,
}

impl Unpacker {
    fn value(&mut self, part: Part) -> Completion {
        Ok(match part {
            Part::Undefined => Value::Undefined,
            Part::Null => Value::Null,
            Part::Boolean(own) => own.into(),
            Part::Number(own) => own.into(),
            Part::String(own) => text(own).into(),
            Part::BigInt(own) => BigInt::from(own).into(),
            Part::Object(place) => match &self.made[place] {
                Some(object) => object.into(),
                None => self.object(place)?.into(),
            },
        })
    }

    /// Makes an object before what it refers to, which can refer to it.
    fn object(&mut self, place: usize) -> Completion<Object> {
        let realm = intrinsics();
        let packed = std::mem::replace(&mut self.objects[place], Packed::Pending);
        let mut note = |object: Object| {
            self.made[place] = Some(object.clone());
            object
        };
        let with = |prototype: &Object, slots| Object::with_slots(Some(prototype.clone()), slots);
        Ok(match packed {
            Packed::Pending => unreachable!("an object is made once"),
            Packed::Ordinary(properties) => {
                let object = note(Object::new());
                self.define_all(&object, properties)?;
                object
            }
            Packed::List(elements) => {
                let array = note(crate::array::array_create(0.0, None)?);
                for (index, element) in elements.into_iter().enumerate() {
                    let element = self.value(element)?;
                    create_data_property_or_throw(
                        &array,
                        &PropertyKey::from_index(index),
                        element,
                    )?;
                }
                array
            }
            Packed::Array(length, properties) => {
                let array = note(crate::array::array_create(length, None)?);
                self.define_all(&array, properties)?;
                array
            }
            Packed::Map(entries) => {
                let map = note(with(&realm.map_prototype, Slots::Map(Table::default())));
                if let Slots::Map(table) = map.slots() {
                    for (key, value) in entries {
                        let key = self.value(key)?;
                        table.set(key, self.value(value)?);
                    }
                }
                map
            }
            Packed::Set(keys) => {
                let set = note(with(&realm.set_prototype, Slots::Set(Table::default())));
                if let Slots::Set(table) = set.slots() {
                    for key in keys {
                        table.set(self.value(key)?, Value::Undefined);
                    }
                }
                set
            }
            Packed::Primitive(part) => note(crate::to_object(&match part {
                Part::Boolean(own) => own.into(),
                Part::Number(own) => own.into(),
                Part::BigInt(own) => BigInt::from(own).into(),
                Part::String(own) => text(own).into(),
                _ => unreachable!("the others have no objects"),
            })?),
            Packed::Date(time) => note(date::create(time)),
            Packed::RegExp(source, flags) => {
                let regexp = RegExp::compile(&text(source), &text(flags))?;
                match regexp_create(&regexp) {
                    Value::Object(regexp) => note(regexp),
                    _ => unreachable!("RegExpCreate returns an object"),
                }
            }
            Packed::Error {
                kind,
                stack,
                message,
                cause,
            } => {
                let prototype = error_prototypes(realm)[kind];
                let error = note(with(prototype, Slots::Error(std::cell::RefCell::default())));
                let parts = [("message", message), ("cause", cause)];
                if let Value::String(stack) = self.value(stack)? {
                    crate::error::set_stack(&error, stack);
                }
                for (name, part) in parts {
                    if let Some(part) = part {
                        error.define(name, self.value(part)?, Attributes::HIDDEN);
                    }
                }
                error
            }
            Packed::Exception(name, message) => {
                note(dom_exception::from_parts(text(name), text(message)))
            }
            Packed::Buffer(bytes, max_length) => {
                note(typed_array::create_buffer(bytes, max_length))
            }
            Packed::ImmutableBuffer(bytes) => note(typed_array::immutable_buffer(bytes)),
            Packed::Shared(block, max_length) => {
                note(typed_array::create_shared_buffer(block, max_length))
            }
            Packed::View {
                element,
                offset,
                length,
                buffer,
            } => match self.value(buffer)? {
                Value::Object(buffer) => {
                    let view = typed_array::create_view(element, offset, length, buffer);
                    self.made[place] = Some(view.clone());
                    view
                }
                _ => unreachable!("views are over buffers"),
            },
            Packed::Function(code) => note(code.into_function()),
            Packed::Named(name, data) => {
                let steps = structured_clone::named_steps(&name)
                    .ok_or_else(|| data_clone_error(&format!("This thread doesn't use {name}.")))?;
                let data = self.value(data)?;
                match call(&get_v_at(&steps, site!("receive"))?, &steps, &[data])? {
                    Value::Object(object) => {
                        self.made[place] = Some(object.clone());
                        object
                    }
                    _ => return Err(data_clone_error("The message can't be received.")),
                }
            }
        })
    }

    fn define_all(&mut self, object: &Object, properties: Vec<(Flat, Part)>) -> Completion<()> {
        for (name, part) in properties {
            let value = self.value(part)?;
            create_data_property_or_throw(object, &PropertyKey::from(&text(name)), value)?;
        }
        Ok(())
    }
}
