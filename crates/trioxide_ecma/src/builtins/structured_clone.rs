//! `structuredClone` of the HTML standard, which is also how messages are copied. Errors are
//! Node's.
//!
//! Classes of the library say how their objects are cloned with [`set_clone_steps`].

use std::cell::{Cell, RefCell};

use rustc_hash::FxHashMap;

use crate::{
    Attributes, Call, Completion, Object, PrivateElement, PrivateName, PropertyKey, Throw, Value,
    builtins::{Slots, collections::Table, date, dom_exception, regexp, typed_array},
    call, create_data_property_or_throw, error, get_v_at, iterable_to_list, key,
    realm::{Intrinsics, intrinsics},
    site,
    site::symbol_site,
    to_string,
};

thread_local! {
    /// Of a prototype: the clone steps of the objects of its class.
    static STEPS: PrivateName = PrivateName::new("cloneSteps");
    /// The clone steps of the classes whose objects can go to other threads, by their names.
    static NAMED: RefCell<FxHashMap<String, Value>> = RefCell::default();
    /// Of an object: that the program doesn't let it be transferred, or cloned.
    static MARKS: [PrivateName; 2] =
        [PrivateName::new("untransferable"), PrivateName::new("uncloneable")];
    /// Whether there are any uncloneable objects.
    static HAS_UNCLONEABLE: Cell<bool> = const { Cell::new(false) };
}

/// Sets how the objects that inherit from `prototype` are cloned, to an object whose methods all
/// are optional:
///
/// - `clone(object)` returns the copy of one that isn't transferred.
/// - `transfer(object)` returns the empty object that a transferred one will move to.
/// - `move(object, copy)` moves it there, once everything is cloned.
///
/// - `send(object)` returns something that can be cloned and says all about the object, which no
///   one uses any more. Another thread makes one like it with `receive(data)`, given to the class
///   with the same `name`.
///
/// Without any, they can't be cloned.
pub fn set_clone_steps(prototype: &Object, steps: Value) {
    if !steps.is_nullish()
        && let Ok(Value::String(name)) = get_v_at(&steps, site!("name"))
    {
        NAMED.with_borrow_mut(|named| named.insert(name.to_string(), steps.clone()));
    }
    STEPS.with(|name| prototype.set_private_element(name, PrivateElement::Field(steps)));
}

/// The clone steps of the class with this name, if this thread has it.
pub(crate) fn named_steps(name: &str) -> Option<Value> {
    NAMED.with_borrow(|named| named.get(name).cloned())
}

/// `markAsUntransferable` and `markAsUncloneable`.
pub fn mark(object: &Object, is_uncloneable: bool) {
    MARKS.with(|marks| {
        let name = &marks[usize::from(is_uncloneable)];
        object.set_private_element(name, PrivateElement::Field(true.into()));
    });
    if is_uncloneable {
        HAS_UNCLONEABLE.set(true);
    }
}

/// Whether [`mark`] was called with an object.
pub fn is_marked(object: &Object, is_uncloneable: bool) -> bool {
    MARKS.with(|marks| {
        let mark = object.private_element(&marks[usize::from(is_uncloneable)]);
        mark.is_some()
    })
}

/// The clone steps for an object, if its class has any.
pub(crate) fn steps_of(object: &Object) -> Option<Value> {
    let has_steps = matches!(
        object.slots(),
        Slots::Event(_) | Slots::EventTarget(_) | Slots::Host(_)
    );
    if !has_steps && !object.is_ordinary() {
        return None;
    }
    let mut prototype = object.get_prototype_of().ok()?;
    while let Some(own) = prototype {
        if let Some(PrivateElement::Field(steps)) = STEPS.with(|name| own.private_element(name)) {
            return Some(steps);
        }
        if matches!(own.slots(), Slots::Proxy(_)) {
            break;
        }
        prototype = own.get_prototype_of().ok()?;
    }
    None
}

/// Something that moves instead of being copied, and where it moves to.
struct Transfer {
    object: Object,
    copy: Object,
    /// Unless it is an `ArrayBuffer`.
    steps: Option<Value>,
}

/// Clones a value for `structuredClone` or a message from the port `source`, and returns what
/// the objects in `transfer` became too. Nothing is moved if it fails.
pub fn structured_clone(
    value: &Value,
    transfer: &[Value],
    source: Option<&Value>,
) -> Completion<(Value, Vec<Value>)> {
    let mut transfers: Vec<Transfer> = Vec::new();
    for value in transfer {
        transfers.push(prepare(value, &transfers, source)?);
    }
    let mut cloner = Cloner {
        copies: transfers
            .iter()
            .map(|it| (it.object.address(), it.copy.clone()))
            .collect(),
        originals: Vec::new(),
    };
    let copy = cloner.clone(value)?;
    for Transfer {
        object,
        copy,
        steps,
    } in &transfers
    {
        match steps {
            Some(steps) => {
                let step = get_v_at(steps, site!("move"))?;
                call(&step, steps, &[object.into(), copy.into()])?;
            }
            None => typed_array::move_buffer(object, copy),
        }
    }
    let moved = transfers.into_iter().map(|it| it.copy.into()).collect();
    Ok((copy, moved))
}

/// Checks that something can be transferred.
fn prepare(value: &Value, before: &[Transfer], source: Option<&Value>) -> Completion<Transfer> {
    let invalid = || data_clone_error("Found invalid value in transferList.");
    let object = value.as_object().ok_or_else(invalid)?;
    if is_marked(object, false) {
        return Err(data_clone_error(
            "Cannot transfer object of unsupported type.",
        ));
    }
    let is_buffer = matches!(object.slots(), Slots::ArrayBuffer(buffer) if !buffer.is_shared());
    let steps = steps_of(object);
    let step = match &steps {
        Some(steps) if !steps.is_nullish() => get_v_at(steps, site!("transfer"))?,
        _ => Value::Undefined,
    };
    if !is_buffer && step.is_undefined() {
        return Err(invalid());
    }
    if before.iter().any(|it| it.object == *object) {
        let name = crate::inspect::constructor_name(object).unwrap_or_default();
        let message = format!("Transfer list contains duplicate {name}");
        return Err(data_clone_error(&message));
    }
    if source.and_then(Value::as_object) == Some(object) {
        return Err(data_clone_error("Transfer list contains source port"));
    }
    if is_buffer {
        let copy = typed_array::empty_copy(object)
            .ok_or_else(|| data_clone_error("Cannot transfer object of unsupported type."))?;
        return Ok(Transfer {
            object: object.clone(),
            copy,
            steps: None,
        });
    }
    let steps = steps.unwrap_or_default();
    match call(&step, &steps, std::slice::from_ref(value))? {
        Value::Object(copy) => Ok(Transfer {
            object: object.clone(),
            copy,
            steps: Some(steps),
        }),
        _ => Err(invalid()),
    }
}

/// What was cloned so far, by the address of the original.
struct Cloner {
    copies: FxHashMap<usize, Object>,
    /// Keeps the originals, so that nothing else gets their addresses: a getter can return
    /// something that only it knows.
    originals: Vec<Object>,
}

impl Cloner {
    fn remember(&mut self, object: &Object, copy: &Object) {
        self.copies.insert(object.address(), copy.clone());
        self.originals.push(object.clone());
    }

    fn clone(&mut self, value: &Value) -> Completion {
        let Value::Object(object) = value else {
            if matches!(value, Value::Symbol(_)) {
                return Err(cannot_clone(value));
            }
            return Ok(value.clone());
        };
        if let Some(copy) = self.copies.get(&object.address()) {
            return Ok(copy.into());
        }
        // As in Node, only plain objects and those of its own classes can be marked.
        if HAS_UNCLONEABLE.get() && object.is_ordinary() && is_marked(object, true) {
            return Err(data_clone_error("Cannot clone object of unsupported type."));
        }
        if let Some(steps) = steps_of(object) {
            let copy = clone_with(&steps, value)?;
            if let Value::Object(copy) = &copy {
                self.remember(object, copy);
            }
            return Ok(copy);
        }
        let copy = self.empty_copy(object, value)?;
        self.remember(object, &copy);
        self.copy_contents(object, value, &copy)?;
        Ok(copy.into())
    }

    /// The copy of an object without what other objects can be in.
    fn empty_copy(&mut self, object: &Object, value: &Value) -> Completion<Object> {
        let realm = intrinsics();
        let with = |prototype: &Object, slots| Object::with_slots(Some(prototype.clone()), slots);
        Ok(match object.slots() {
            Slots::Array(_) => {
                let length = crate::length_of_array_like(object)?;
                crate::array::array_create(crate::value::length_to_number(length), None)?
            }
            Slots::Map(_) => with(&realm.map_prototype, Slots::Map(Table::default())),
            Slots::Set(_) => with(&realm.set_prototype, Slots::Set(Table::default())),
            Slots::Boolean(own) => with(&realm.boolean_prototype, Slots::Boolean(*own)),
            Slots::Number(own) => with(&realm.number_prototype, Slots::Number(*own)),
            Slots::String(own) => with(&realm.string_prototype, Slots::String(own.clone())),
            Slots::BigInt(own) => with(&realm.bigint_prototype, Slots::BigInt(own.clone())),
            Slots::Date(time) => date::create(time.get()),
            Slots::RegExp(regexp, _) => match regexp::regexp_create(&regexp.borrow()) {
                Value::Object(copy) => copy,
                _ => unreachable!("RegExpCreate returns an object"),
            },
            _ if object.is_error() => empty_error(object, value)?,
            Slots::ArrayBuffer(buffer) => match typed_array::shared_block(buffer) {
                Some((block, max_length)) => typed_array::create_shared_buffer(block, max_length),
                None => typed_array::copy_buffer(object).ok_or_else(|| {
                    data_clone_error("An ArrayBuffer is detached and could not be cloned.")
                })?,
            },
            Slots::TypedArray(_) | Slots::DataView(_) => {
                let buffer = typed_array::buffer_of(object).expect("it is a view");
                match self.clone(&buffer.into())? {
                    Value::Object(buffer) => {
                        let (element, offset, length) =
                            typed_array::view_parts(object).expect("it is a view");
                        typed_array::create_view(element, offset, length, buffer)
                    }
                    _ => unreachable!("a buffer's copy is one"),
                }
            }
            Slots::Ordinary(_)
            | Slots::Boxed(_)
            | Slots::Instance(_)
            | Slots::Event(_)
            | Slots::EventTarget(_)
            | Slots::AbortController(_)
            | Slots::TextDecoder(_)
            | Slots::Timer(_) => Object::new(),
            // To Node, those of a host are objects like others.
            Slots::Iterator(iterator) if iterator.is_of_host() => Object::new(),
            _ => return Err(cannot_clone(value)),
        })
    }

    fn copy_contents(&mut self, object: &Object, value: &Value, copy: &Object) -> Completion<()> {
        match (object.slots(), copy.slots()) {
            (Slots::Map(table), Slots::Map(target)) => {
                for (key, value) in table.entries() {
                    let key = self.clone(&key)?;
                    target.set(key, self.clone(&value)?);
                }
            }
            (Slots::Set(table), Slots::Set(target)) => {
                for (key, _) in table.entries() {
                    target.set(self.clone(&key)?, Value::Undefined);
                }
            }
            _ if object.is_error() => {
                if !dom_exception::is_exception(object)
                    && object.get_own_property(&key!("cause"))?.is_some()
                {
                    let cause = self.clone(&get_v_at(value, site!("cause"))?)?;
                    copy.define("cause", cause, Attributes::HIDDEN);
                }
            }
            (Slots::Array(_), _) | (_, Slots::Ordinary(_)) => {
                self.copy_properties(object, value, copy)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn copy_properties(&mut self, object: &Object, value: &Value, copy: &Object) -> Completion<()> {
        for key in object.own_property_keys()? {
            let is_enumerable = matches!(
                object.get_own_property(&key)?, Some(own) if own.attributes.enumerable
            );
            if matches!(key, PropertyKey::Symbol(_)) || !is_enumerable {
                continue;
            }
            let value = self.clone(&object.get(&key, value)?)?;
            create_data_property_or_throw(copy, &key, value)?;
        }
        Ok(())
    }
}

fn clone_with(steps: &Value, value: &Value) -> Completion {
    if steps.is_nullish() {
        return Err(data_clone_error("Cannot clone object of unsupported type."));
    }
    let step = get_v_at(steps, site!("clone"))?;
    if step.is_undefined() {
        return Err(data_clone_error(
            "Object that needs transfer was found in message but not listed in transferList",
        ));
    }
    call(&step, steps, std::slice::from_ref(value))
}

/// The copy of an error, without its cause.
fn empty_error(error: &Object, value: &Value) -> Completion<Object> {
    if let Some(copy) = dom_exception::copy(error) {
        return Ok(copy);
    }
    let realm = intrinsics();
    let name = to_string(&get_v_at(value, site!("name"))?)?;
    let prototype = match name.to_string().as_str() {
        "EvalError" => &realm.eval_error_prototype,
        "RangeError" => &realm.range_error_prototype,
        "ReferenceError" => &realm.reference_error_prototype,
        "SyntaxError" => &realm.syntax_error_prototype,
        "TypeError" => &realm.type_error_prototype,
        "URIError" => &realm.uri_error_prototype,
        _ => &realm.error_prototype,
    };
    let copy = Object::with_slots(Some(prototype.clone()), Slots::Error(RefCell::default()));
    if let Value::String(stack) = get_v_at(value, site!("stack"))? {
        error::set_stack(&copy, stack);
    }
    if object_has(error, &key!("message"))? {
        let message = to_string(&get_v_at(value, site!("message"))?)?;
        copy.define("message", message.into(), Attributes::HIDDEN);
    }
    Ok(copy)
}

fn object_has(object: &Object, key: &PropertyKey) -> Completion<bool> {
    Ok(object.get_own_property(key)?.is_some())
}

fn cannot_clone(value: &Value) -> Throw {
    data_clone_error(&format!("{} could not be cloned.", error::describe(value)))
}

/// A `DataCloneError`, which is a `DOMException`.
pub(crate) fn data_clone_error(message: &str) -> Throw {
    dom_exception::throw("DataCloneError", message)
}

pub(super) fn set_up(realm: &Intrinsics) {
    realm.global.methods(&[("structuredClone", 2, |call| {
        if call.arguments.is_empty() {
            return Err(dom_exception::type_error(
                "ERR_MISSING_ARGS",
                "The \"The value argument must be specified\" argument must be specified",
            ));
        }
        let transfer = transfer_option(call)?;
        Ok(structured_clone(call.borrowed(0), &transfer, None)?.0)
    })]);
}

/// The `transfer` of the options of `structuredClone`.
fn transfer_option(call: &Call<'_>) -> Completion<Vec<Value>> {
    let failed = |what: &str| {
        let message = format!("Failed to execute 'structuredClone': {what}");
        dom_exception::type_error("ERR_INVALID_ARG_TYPE", &message)
    };
    let options = call.argument(1);
    if options.is_nullish() {
        return Ok(Vec::new());
    }
    if options.as_object().is_none() {
        return Err(failed("Options cannot be converted to a dictionary"));
    }
    let transfer = get_v_at(&options, site!("transfer"))?;
    if transfer.is_undefined() {
        return Ok(Vec::new());
    }
    let is_iterable = transfer.as_object().is_some()
        && get_v_at(&transfer, symbol_site!(iterator))?
            .as_callable()
            .is_some();
    if !is_iterable {
        return Err(failed(
            "transfer in Options can not be converted to sequence.",
        ));
    }
    let transfer = iterable_to_list(&transfer, "")?;
    if transfer.iter().any(|value| value.as_object().is_none()) {
        return Err(dom_exception::type_error(
            "ERR_INVALID_ARG_TYPE",
            "Value is not an object",
        ));
    }
    Ok(transfer)
}
