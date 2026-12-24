//! The Object type and its internal methods (ECMA-262 §6.1.7.2, §10).
//!
//! Every object has the ordinary internal methods; the exotic ones differ by [`Slots`], the
//! object's internal slots.

use std::{
    cell::{Cell, RefCell},
    fmt,
    rc::{Rc, Weak},
};

use rustc_hash::FxHashMap;

use crate::{
    Attributes, Binding, Call, Completion, JsString, Property, PropertyKey, PropertyValue, Symbol,
    Value,
    array::{Array, Elements},
    builtins::Slots,
    class::{PrivateElement, PrivateName},
    error,
    heap::{self, Header},
    key,
    properties::{Properties, Shape, Slot},
    proxy,
    site::{Found, Site},
    trace::{Reference, Trace, Tracer},
    value::length_to_number,
};

/// An object. Clones refer to the same object.
#[derive(Clone)]
pub struct Object(Rc<Data>);

pub(crate) struct Data {
    header: Header,
    /// `[[Prototype]]`.
    prototype: RefCell<Option<Object>>,
    /// `[[Extensible]]`.
    extensible: Cell<bool>,
    properties: RefCell<Properties>,
    rare: RefCell<Option<Box<Rare>>>,
    slots: Slots,
}

/// Frees long chains of objects without recursing as deep as they are long.
impl Drop for Data {
    #[inline]
    fn drop(&mut self) {
        if heap::is_stack_deep() {
            heap::free_later(heap::Freed::Contents(Contents {
                _prototype: self.prototype.take(),
                _properties: self.properties.take(),
                _rare: self.rare.take(),
                _slots: std::mem::replace(&mut self.slots, Slots::Ordinary),
            }));
        }
    }
}

/// What a freed object referred to.
pub(crate) struct Contents {
    _prototype: Option<Object>,
    _properties: Properties,
    _rare: Option<Box<Rare>>,
    _slots: Slots,
}

/// What few objects have.
#[derive(Default)]
struct Rare {
    /// `[[PrivateElements]]`.
    private: Vec<(PrivateName, PrivateElement)>,
    /// The values weak maps (by id) hold for this object as their key. Kept here so that they
    /// go when the object does.
    weak: FxHashMap<u64, Value>,
}

impl Trace for Rare {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        for (_, element) in &self.private {
            element.trace(tracer);
        }
        for value in self.weak.values() {
            value.trace(tracer);
        }
    }
}

/// A reference that doesn't keep its object alive.
#[derive(Debug, Clone)]
pub(crate) struct WeakObject(Weak<Data>);

impl WeakObject {
    pub(crate) fn upgrade(&self) -> Option<Object> {
        self.0.upgrade().map(Object)
    }
}

impl fmt::Debug for Object {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Object({:p})", Rc::as_ptr(&self.0))
    }
}

/// Object identity.
impl PartialEq for Object {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Object {}

/// A Property Descriptor (ECMA-262 §6.2.6), whose fields may be absent.
#[derive(Debug, Clone, Default)]
pub struct PropertyDescriptor {
    /// `[[Value]]`.
    pub value: Option<Value>,
    /// `[[Writable]]`.
    pub writable: Option<bool>,
    /// `[[Get]]`.
    pub get: Option<Value>,
    /// `[[Set]]`.
    pub set: Option<Value>,
    /// `[[Enumerable]]`.
    pub enumerable: Option<bool>,
    /// `[[Configurable]]`.
    pub configurable: Option<bool>,
}

impl PropertyDescriptor {
    /// `IsAccessorDescriptor`.
    pub fn is_accessor(&self) -> bool {
        self.get.is_some() || self.set.is_some()
    }

    /// `IsDataDescriptor`.
    pub fn is_data(&self) -> bool {
        self.value.is_some() || self.writable.is_some()
    }

    /// A data descriptor with every field.
    pub fn data(value: Value, attributes: Attributes) -> Self {
        Self {
            value: Some(value),
            writable: Some(attributes.writable),
            enumerable: Some(attributes.enumerable),
            configurable: Some(attributes.configurable),
            ..Self::default()
        }
    }

    /// A descriptor with only a value.
    pub fn value(value: Value) -> Self {
        Self {
            value: Some(value),
            ..Self::default()
        }
    }
}

impl From<Property> for PropertyDescriptor {
    fn from(property: Property) -> Self {
        let attributes = property.attributes;
        match property.value {
            PropertyValue::Data(value) => Self::data(value, attributes),
            PropertyValue::Accessor(get, set) => Self {
                get: Some(get),
                set: Some(set),
                enumerable: Some(attributes.enumerable),
                configurable: Some(attributes.configurable),
                ..Self::default()
            },
        }
    }
}

/// `ValidateAndApplyPropertyDescriptor`, up to storing it: the property that results from
/// applying `descriptor`, or `None` if that isn't allowed.
pub(crate) fn validate_descriptor(
    extensible: bool,
    descriptor: PropertyDescriptor,
    current: Option<&Property>,
) -> Option<Property> {
    let Some(current) = current else {
        if !extensible {
            return None;
        }
        let value = if descriptor.is_accessor() {
            PropertyValue::Accessor(
                descriptor.get.unwrap_or_default(),
                descriptor.set.unwrap_or_default(),
            )
        } else {
            PropertyValue::Data(descriptor.value.unwrap_or_default())
        };
        return Some(Property {
            value,
            attributes: Attributes {
                writable: descriptor.writable.unwrap_or(false),
                enumerable: descriptor.enumerable.unwrap_or(false),
                configurable: descriptor.configurable.unwrap_or(false),
            },
        });
    };
    let own = current.attributes;
    let was_accessor = matches!(current.value, PropertyValue::Accessor(..));
    if !own.configurable {
        if descriptor.configurable == Some(true)
            || descriptor.enumerable.is_some_and(|e| e != own.enumerable)
            || descriptor.is_accessor() && !was_accessor
            || descriptor.is_data() && was_accessor
        {
            return None;
        }
        let changes = |new: &Option<Value>, old: &Value| {
            new.as_ref().is_some_and(|new| !crate::same_value(new, old))
        };
        match &current.value {
            PropertyValue::Accessor(get, set) => {
                if changes(&descriptor.get, get) || changes(&descriptor.set, set) {
                    return None;
                }
            }
            PropertyValue::Data(value) => {
                if !own.writable
                    && (descriptor.writable == Some(true) || changes(&descriptor.value, value))
                {
                    return None;
                }
            }
        }
    }
    let mut writable = descriptor.writable.unwrap_or(own.writable);
    let value = if descriptor.is_accessor() {
        writable = false;
        let (get, set) = match &current.value {
            PropertyValue::Accessor(get, set) => (get.clone(), set.clone()),
            PropertyValue::Data(_) => Default::default(),
        };
        PropertyValue::Accessor(descriptor.get.unwrap_or(get), descriptor.set.unwrap_or(set))
    } else if descriptor.is_data() {
        let value = match &current.value {
            PropertyValue::Data(value) => value.clone(),
            PropertyValue::Accessor(..) => {
                writable = descriptor.writable.unwrap_or(false);
                Value::Undefined
            }
        };
        PropertyValue::Data(descriptor.value.unwrap_or(value))
    } else {
        current.value.clone()
    };
    Some(Property {
        value,
        attributes: Attributes {
            writable,
            enumerable: descriptor.enumerable.unwrap_or(own.enumerable),
            configurable: descriptor.configurable.unwrap_or(own.configurable),
        },
    })
}

/// Creating objects, and what the runtime keeps in them.
impl Object {
    /// `MakeBasicObject`, with internal slots.
    pub(crate) fn with_slots(prototype: Option<Self>, slots: Slots) -> Self {
        // Collections get their contents later, and don't know the object they belong to.
        let is_collection = matches!(
            slots,
            Slots::Map(_)
                | Slots::Set(_)
                | Slots::WeakMap(_)
                | Slots::WeakSet(_)
                | Slots::DisposableStack(_)
        );
        let object = Self(Rc::new(Data {
            header: Header::new(),
            prototype: RefCell::new(prototype),
            extensible: Cell::new(true),
            properties: RefCell::new(Properties::new()),
            rare: RefCell::new(None),
            slots,
        }));
        if is_collection {
            object.add_candidate();
        }
        object
    }

    /// `OrdinaryObjectCreate`.
    pub fn create(prototype: Option<Self>) -> Self {
        Self::with_slots(prototype, Slots::Ordinary)
    }

    /// An object literal's object: ordinary, inheriting from `%Object.prototype%`.
    pub fn new() -> Self {
        Self::create(Some(crate::realm::intrinsics().object_prototype.clone()))
    }

    /// An object literal's object with the properties of `shape`, which are plain values.
    #[inline]
    pub(crate) fn with_shape<const N: usize>(shape: &'static Shape, values: [Value; N]) -> Self {
        Self(Rc::new(Data {
            header: Header::new(),
            prototype: RefCell::new(Some(crate::realm::intrinsics().object_prototype.clone())),
            extensible: Cell::new(true),
            properties: RefCell::new(Properties::with_shape(shape, values)),
            rare: RefCell::new(None),
            slots: Slots::Ordinary,
        }))
    }

    /// `OrdinaryObjectCreate` of an object that starts with the properties of `shape`.
    pub(crate) fn with_values(prototype: Self, shape: &'static Shape, values: &[Value]) -> Self {
        Self(Rc::new(Data {
            header: Header::new(),
            prototype: RefCell::new(Some(prototype)),
            extensible: Cell::new(true),
            properties: RefCell::new(Properties::with_values(shape, values)),
            rare: RefCell::new(None),
            slots: Slots::Ordinary,
        }))
    }

    /// The shape, if the object shares its keys and has `count`.
    pub(crate) fn shape_with(&self, count: usize) -> Option<&'static Shape> {
        let shape = self.0.properties.borrow().shape()?;
        (shape.len() == count).then_some(shape)
    }

    pub(crate) fn header(&self) -> &Header {
        &self.0.header
    }

    /// Notes that the object may be part of a cycle.
    pub(crate) fn add_candidate(&self) {
        heap::add_candidate(Reference::Object(self));
    }

    /// Has to be called whenever the object starts to refer to `value`.
    #[inline]
    pub(crate) fn will_hold(&self, value: &Value) {
        if self.0.header.is_older_than(value) {
            self.add_candidate();
        }
    }

    fn will_hold_property(&self, property: &Property) {
        match &property.value {
            PropertyValue::Data(value) => self.will_hold(value),
            PropertyValue::Accessor(get, set) => {
                self.will_hold(get);
                self.will_hold(set);
            }
        }
    }

    pub(crate) fn slots(&self) -> &Slots {
        &self.0.slots
    }

    pub(crate) fn downgrade(&self) -> WeakObject {
        WeakObject(Rc::downgrade(&self.0))
    }

    /// The object's address, unique while it lives.
    pub(crate) fn address(&self) -> usize {
        Rc::as_ptr(&self.0).addr()
    }

    /// How many counted references there are to the object.
    pub(crate) fn strong_count(&self) -> usize {
        Rc::strong_count(&self.0)
    }

    /// Traces what the object refers to.
    pub(crate) fn trace_contents(&self, tracer: &mut Tracer<'_>) {
        tracer.cell(&self.0.prototype);
        tracer.cell(&self.0.properties);
        tracer.cell(&self.0.rare);
        self.0.slots.trace(tracer);
    }

    /// Whether the object has a `[[Call]]` internal method.
    pub fn is_callable(&self) -> bool {
        match self.slots() {
            Slots::Function(_) | Slots::BoundFunction(_) => true,
            Slots::Proxy(proxy) => proxy.callable,
            _ => false,
        }
    }

    /// Whether the object has a `[[Construct]]` internal method.
    pub fn is_constructor(&self) -> bool {
        match self.slots() {
            Slots::Function(function) => function.is_constructor(),
            Slots::BoundFunction(bound) => bound.target.is_constructor(),
            Slots::Proxy(proxy) => proxy.constructor,
            _ => false,
        }
    }

    pub(crate) fn as_array(&self) -> Option<&Array> {
        match self.slots() {
            Slots::Array(array) => Some(array),
            _ => None,
        }
    }

    /// Whether defining `key` comes down to storing it.
    #[inline]
    pub(crate) fn is_ordinary_without(&self, key: &PropertyKey) -> bool {
        matches!(self.slots(), Slots::Ordinary)
            && self.0.extensible.get()
            && self.0.properties.borrow().slot(key).is_none()
    }

    /// Stores a property without any checks.
    pub(crate) fn store(&self, key: &PropertyKey, property: Property) {
        self.will_hold_property(&property);
        if let (Some(array), PropertyKey::Index(index)) = (self.as_array(), key) {
            if let PropertyValue::Data(value) = &property.value
                && property.attributes == Attributes::ALL
                && array.store(*index, value.clone())
            {
                return;
            }
            self.make_sparse(array);
            array.grow_to(*index);
        }
        let _old = self.0.properties.borrow_mut().insert(key, property);
    }

    /// Moves an array's elements to its properties, where they can have any attributes.
    fn make_sparse(&self, array: &Array) {
        let mut elements = array.elements.borrow_mut();
        if let Elements::Dense(dense) = &mut *elements {
            let length = u32::try_from(dense.len()).unwrap_or(u32::MAX);
            let mut properties = self.0.properties.borrow_mut();
            for (index, value) in (0..).zip(std::mem::take(dense)) {
                if let Some(value) = value {
                    properties.insert(
                        &PropertyKey::Index(index),
                        Property::data(value, Attributes::ALL),
                    );
                }
            }
            *elements = Elements::Sparse(length);
        }
    }

    /// Defines a property on an object being set up, which nothing can observe yet.
    pub(crate) fn define(&self, key: impl Into<PropertyKey>, value: Value, attributes: Attributes) {
        self.materialize();
        self.store(&key.into(), Property::data(value, attributes));
    }

    /// Functions get their own properties when something first looks at them.
    fn materialize(&self) {
        if let Slots::Function(function) = self.slots() {
            function.materialize(self);
        }
    }

    /// Adds a property an object literal declares.
    pub fn literal_property(&self, key: PropertyKey, value: Value) {
        if self.strong_count() == 1 && self.0.header.is_older_than(&value) {
            // Nothing else can refer to the literal yet.
            self.0.header.renew();
        }
        self.define(key, value, Attributes::ALL);
    }

    pub(crate) fn define_on_map(&self, key: &PropertyKey, property: Property) {
        self.will_hold_property(&property);
        let _old = self.0.properties.borrow_mut().insert(key, property);
    }

    pub(crate) fn weak_entry(&self, map: u64) -> Option<Value> {
        self.0.rare.borrow().as_ref()?.weak.get(&map).cloned()
    }

    pub(crate) fn set_weak_entry(&self, map: u64, value: Value) {
        self.will_hold(&value);
        self.rare_mut(|rare| rare.weak.insert(map, value));
    }

    pub(crate) fn remove_weak_entry(&self, map: u64) -> bool {
        self.rare_mut(|rare| rare.weak.remove(&map).is_some())
    }

    fn rare_mut<R>(&self, change: impl FnOnce(&mut Rare) -> R) -> R {
        change(self.0.rare.borrow_mut().get_or_insert_default())
    }

    /// `PrivateElementFind`.
    pub(crate) fn private_element(&self, name: &PrivateName) -> Option<PrivateElement> {
        self.0
            .rare
            .borrow()
            .as_ref()?
            .private
            .iter()
            .find(|(own, _)| own == name)
            .map(|(_, element)| element.clone())
    }

    /// Adds or replaces an element of `[[PrivateElements]]`.
    pub(crate) fn set_private_element(&self, name: &PrivateName, element: PrivateElement) {
        match &element {
            PrivateElement::Field(value) | PrivateElement::Method(value) => self.will_hold(value),
            PrivateElement::Accessor(get, set) => {
                self.will_hold(get);
                self.will_hold(set);
            }
        }
        self.rare_mut(
            |rare| match rare.private.iter_mut().find(|(own, _)| own == name) {
                Some((_, own)) => *own = element,
                None => rare.private.push((name.clone(), element)),
            },
        );
    }

    /// The array's elements, if it is an array without holes, accessors or changed attributes.
    pub(crate) fn dense_elements(&self) -> Option<Vec<Value>> {
        match &*self.as_array()?.elements.borrow() {
            Elements::Dense(elements) => elements.iter().cloned().collect(),
            Elements::Sparse(_) => None,
        }
    }
}

impl Default for Object {
    fn default() -> Self {
        Self::new()
    }
}

/// What an own property lookup finds, without the attributes.
enum Own {
    Missing,
    Data(Value),
    Getter(Value),
}

/// The internal methods.
impl Object {
    /// `[[GetPrototypeOf]]`.
    pub fn get_prototype_of(&self) -> Completion<Option<Self>> {
        if let Slots::Proxy(proxy) = self.slots() {
            return proxy::get_prototype_of(proxy);
        }
        Ok(self.0.prototype.borrow().clone())
    }

    /// `[[SetPrototypeOf]]`.
    pub fn set_prototype_of(&self, prototype: Option<Self>) -> Completion<bool> {
        if let Slots::Proxy(proxy) = self.slots() {
            return proxy::set_prototype_of(proxy, prototype);
        }
        if *self.0.prototype.borrow() == prototype {
            return Ok(true);
        }
        let immutable = *self == crate::realm::intrinsics().object_prototype
            || matches!(self.slots(), Slots::Namespace(_));
        if immutable || !self.0.extensible.get() {
            return Ok(false);
        }
        let mut ancestor = prototype.clone();
        while let Some(object) = ancestor {
            if object == *self {
                return Ok(false);
            }
            if matches!(object.slots(), Slots::Proxy(_)) {
                break;
            }
            let next = object.0.prototype.borrow().clone();
            ancestor = next;
        }
        self.will_hold(&prototype.as_ref().into());
        *self.0.prototype.borrow_mut() = prototype;
        Ok(true)
    }

    /// `[[IsExtensible]]`.
    pub fn is_extensible(&self) -> Completion<bool> {
        match self.slots() {
            Slots::Proxy(proxy) => proxy::is_extensible(proxy),
            Slots::Namespace(_) => Ok(false),
            _ => Ok(self.0.extensible.get()),
        }
    }

    /// `[[PreventExtensions]]`.
    pub fn prevent_extensions(&self) -> Completion<bool> {
        if let Slots::Proxy(proxy) = self.slots() {
            return proxy::prevent_extensions(proxy);
        }
        self.materialize();
        if let Some(array) = self.as_array() {
            self.make_sparse(array);
        }
        self.0.extensible.set(false);
        Ok(true)
    }

    /// `[[GetOwnProperty]]`.
    pub fn get_own_property(&self, key: &PropertyKey) -> Completion<Option<Property>> {
        self.materialize();
        match self.slots() {
            Slots::Proxy(proxy) => return proxy::get_own_property(proxy, key),
            Slots::Array(array) => {
                if let PropertyKey::Index(index) = key {
                    if let Some(value) = array.get(*index) {
                        return Ok(Some(Property::data(value, Attributes::ALL)));
                    }
                } else if *key == key!("length") {
                    return Ok(Some(Property::data(
                        array.length().into(),
                        Attributes {
                            writable: array.length_writable.get(),
                            ..Attributes::NONE
                        },
                    )));
                }
            }
            Slots::String(text) => {
                if let Some(property) = string_own_property(text, key) {
                    return Ok(Some(property));
                }
            }
            Slots::Namespace(exports) => {
                if !key.is_symbol() {
                    let Some(binding) = exports.get(key) else {
                        return Ok(None);
                    };
                    return Ok(Some(Property::data(
                        binding.get(&key.to_js_string().to_string())?,
                        Attributes {
                            configurable: false,
                            ..Attributes::ALL
                        },
                    )));
                }
            }
            Slots::TypedArray(array) => {
                if let Some(index) = crate::builtins::typed_array::numeric_index(key) {
                    return Ok(array
                        .get(index)
                        .map(|value| Property::data(value, Attributes::ALL)));
                }
            }
            _ => {}
        }
        Ok(self.0.properties.borrow().get(key))
    }

    /// `[[DefineOwnProperty]]`.
    pub fn define_own_property(
        &self,
        key: &PropertyKey,
        descriptor: PropertyDescriptor,
    ) -> Completion<bool> {
        match self.slots() {
            Slots::Proxy(proxy) => return proxy::define_own_property(proxy, key, descriptor),
            Slots::Array(array) => {
                if let PropertyKey::Index(index) = key {
                    if *index >= array.length() && !array.length_writable.get() {
                        return Ok(false);
                    }
                } else if *key == key!("length") {
                    return self.array_set_length(array, descriptor);
                }
            }
            Slots::Namespace(_) if !key.is_symbol() => {
                let Some(current) = self.get_own_property(key)? else {
                    return Ok(false);
                };
                let PropertyValue::Data(value) = &current.value else {
                    return Ok(false);
                };
                return Ok(descriptor.configurable != Some(true)
                    && descriptor.enumerable != Some(false)
                    && !descriptor.is_accessor()
                    && descriptor.writable != Some(false)
                    && descriptor
                        .value
                        .is_none_or(|new| crate::same_value(&new, value)));
            }
            Slots::TypedArray(array) => {
                if let Some(index) = crate::builtins::typed_array::numeric_index(key) {
                    if array.get(index).is_none()
                        || descriptor.configurable == Some(false)
                        || descriptor.enumerable == Some(false)
                        || descriptor.is_accessor()
                        || descriptor.writable == Some(false)
                    {
                        return Ok(false);
                    }
                    if let Some(value) = descriptor.value {
                        array.set(index, &value)?;
                    }
                    return Ok(true);
                }
            }
            _ => {}
        }
        let current = self.get_own_property(key)?;
        match validate_descriptor(self.0.extensible.get(), descriptor, current.as_ref()) {
            Some(property) => {
                self.store(key, property);
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// `ArraySetLength`.
    fn array_set_length(&self, array: &Array, descriptor: PropertyDescriptor) -> Completion<bool> {
        let current = Property::data(
            array.length().into(),
            Attributes {
                writable: array.length_writable.get(),
                ..Attributes::NONE
            },
        );
        let writable = descriptor.writable;
        let Some(value) = &descriptor.value else {
            let allowed = validate_descriptor(true, descriptor, Some(&current)).is_some();
            if allowed && writable == Some(false) {
                array.length_writable.set(false);
            }
            return Ok(allowed);
        };
        let length = crate::to_uint32(value)?;
        #[expect(clippy::float_cmp, reason = "the specification compares exactly")]
        if f64::from(length) != crate::to_number(value)? {
            return Err(error::range_error("Invalid array length"));
        }
        let descriptor = PropertyDescriptor {
            value: Some(length.into()),
            ..descriptor
        };
        if validate_descriptor(true, descriptor, Some(&current)).is_none() {
            return Ok(false);
        }
        let mut deleted_all = true;
        if !array.set_dense_length(length) {
            self.make_sparse(array);
            let mut last = length;
            if length < array.length() {
                let mut properties = self.0.properties.borrow_mut();
                for key in properties.keys().into_iter().rev() {
                    let PropertyKey::Index(index) = key else {
                        continue;
                    };
                    if index < length {
                        break;
                    }
                    let configurable = properties
                        .get(&key)
                        .is_some_and(|property| property.attributes.configurable);
                    if !configurable {
                        last = index + 1;
                        deleted_all = false;
                        break;
                    }
                    properties.remove(&key);
                }
            }
            *array.elements.borrow_mut() = Elements::Sparse(last);
        }
        if writable == Some(false) {
            array.length_writable.set(false);
        }
        Ok(deleted_all)
    }

    /// `[[HasProperty]]`.
    pub fn has_property(&self, key: &PropertyKey) -> Completion<bool> {
        let mut object = self.clone();
        loop {
            match object.slots() {
                Slots::Proxy(proxy) => return proxy::has_property(proxy, key),
                Slots::Namespace(exports) if !key.is_symbol() => {
                    return Ok(exports.contains_key(key));
                }
                Slots::TypedArray(array) => {
                    if let Some(index) = crate::builtins::typed_array::numeric_index(key) {
                        return Ok(array.get(index).is_some());
                    }
                }
                _ => {}
            }
            if object.get_own_property(key)?.is_some() {
                return Ok(true);
            }
            let Some(parent) = object.0.prototype.borrow().clone() else {
                return Ok(false);
            };
            object = parent;
        }
    }

    fn own(&self, key: &PropertyKey) -> Completion<Own> {
        let is_plain = match self.slots() {
            Slots::Ordinary => true,
            // Arrays inherit their methods from an array.
            Slots::Array(_) => !matches!(key, PropertyKey::Index(_)) && *key != key!("length"),
            _ => false,
        };
        if is_plain {
            return Ok(match self.0.properties.borrow().slot(key) {
                None => Own::Missing,
                Some(Slot::Data(value)) => Own::Data(value.clone()),
                Some(Slot::Accessor(accessor)) => Own::Getter(accessor.0.clone()),
            });
        }
        Ok(match self.get_own_property(key)?.map(|own| own.value) {
            None => Own::Missing,
            Some(PropertyValue::Data(value)) => Own::Data(value),
            Some(PropertyValue::Accessor(get, _)) => Own::Getter(get),
        })
    }

    /// The value of a data property where `site` expects it, or finds it now. `None` leaves it
    /// to `[[Get]]`.
    #[inline]
    pub(crate) fn get_at(&self, site: &Site) -> Option<Value> {
        let is_plain = match self.slots() {
            Slots::Ordinary
            | Slots::Map(_)
            | Slots::Set(_)
            | Slots::Promise(_)
            | Slots::Date(_) => true,
            // Only its indices and `length` are special, and a site's key is no index.
            Slots::Array(_) => !site.is_length,
            _ => false,
        };
        if !is_plain {
            return None;
        }
        let properties = self.0.properties.borrow();
        let shape = properties.shape()?;
        let Some(found) = site.found.get().filter(|it| std::ptr::eq(it.shape, shape)) else {
            drop(properties);
            return self.find_at(site, shape);
        };
        let Some(holder) = found.holder else {
            return properties.value_at(found.position).cloned();
        };
        let prototype = self.0.prototype.borrow();
        let prototype = prototype.as_ref()?;
        let inherited = prototype.0.properties.borrow();
        if inherited.layout() != holder {
            drop(inherited);
            return self.find_at(site, shape);
        }
        inherited.value_at(found.position).cloned()
    }

    /// The object's own property at a site that has seen its shape, if that is a Number.
    #[inline]
    pub(crate) fn number_at(&self, site: &Site) -> Option<f64> {
        let found = site.found.get()?;
        if !matches!(self.slots(), Slots::Ordinary) || found.holder.is_some() {
            return None;
        }
        let properties = self.0.properties.borrow();
        if !std::ptr::eq(properties.shape()?, found.shape) {
            return None;
        }
        match properties.value_at(found.position)? {
            Value::Number(number) => Some(*number),
            _ => None,
        }
    }

    /// Overwrites a Number that [`number_at`](Self::number_at) would find with another, or
    /// returns false. Neither is something the collector has to know of.
    #[inline]
    pub(crate) fn set_number_at(&self, site: &Site, new: f64) -> bool {
        let Some(found) = site.found.get().filter(|found| found.is_writable) else {
            return false;
        };
        if !matches!(self.slots(), Slots::Ordinary) || found.holder.is_some() {
            return false;
        }
        let mut properties = self.0.properties.borrow_mut();
        if !properties
            .shape()
            .is_some_and(|shape| std::ptr::eq(shape, found.shape))
        {
            return false;
        }
        match properties.value_at_mut(found.position) {
            Some(Value::Number(number)) => {
                *number = new;
                true
            }
            _ => false,
        }
    }

    /// Looks for the property itself, and notes where it is.
    fn find_at(&self, site: &Site, shape: &'static Shape) -> Option<Value> {
        if let Some(position) = shape.position(&site.key) {
            site.found.set(Some(Found {
                shape,
                holder: None,
                position,
                is_writable: shape.is_writable(position),
            }));
            return self.0.properties.borrow().value_at(position).cloned();
        }
        let prototype = self.0.prototype.borrow();
        let prototype = prototype.as_ref()?;
        // `Array.prototype` is an array.
        let is_plain = matches!(prototype.slots(), Slots::Ordinary | Slots::Array(_));
        if !is_plain || site.is_length {
            return None;
        }
        let inherited = prototype.0.properties.borrow();
        let position = inherited.position(&site.key)?;
        site.found.set(Some(Found {
            shape,
            holder: Some(inherited.layout()),
            position,
            is_writable: false,
        }));
        inherited.value_at(position).cloned()
    }

    /// Assigns an own data property where `site` expects it, or finds it now. An error gives the
    /// value back, and leaves it to `[[Set]]`.
    #[inline]
    pub(crate) fn set_at(&self, site: &Site, value: Value) -> Result<(), Value> {
        if !matches!(self.slots(), Slots::Ordinary) {
            return Err(value);
        }
        let Some(shape) = self.0.properties.borrow().shape() else {
            return Err(value);
        };
        let position = match site.found.get() {
            Some(found) if found.is_writable && std::ptr::eq(found.shape, shape) => found.position,
            _ => match shape.position(&site.key) {
                Some(position) if shape.is_writable(position) => {
                    site.found.set(Some(Found {
                        shape,
                        holder: None,
                        position,
                        is_writable: true,
                    }));
                    position
                }
                _ => return Err(value),
            },
        };
        self.will_hold(&value);
        let mut properties = self.0.properties.borrow_mut();
        let Some(own) = properties.value_at_mut(position) else {
            return Err(value);
        };
        let old = std::mem::replace(own, value);
        // Freeing the old value can run into this object again.
        drop(properties);
        drop(old);
        Ok(())
    }

    /// `[[Get]]`.
    pub fn get(&self, key: &PropertyKey, receiver: &Value) -> Completion {
        let mut parent;
        let mut object = self;
        loop {
            match object.slots() {
                Slots::Proxy(proxy) => return proxy::get(proxy, key, receiver),
                Slots::TypedArray(array) => {
                    if let Some(index) = crate::builtins::typed_array::numeric_index(key) {
                        return Ok(array.get(index).unwrap_or_default());
                    }
                }
                _ => {}
            }
            match object.own(key)? {
                Own::Data(value) => return Ok(value),
                Own::Getter(Value::Undefined) => return Ok(Value::Undefined),
                Own::Getter(getter) => return crate::call(&getter, receiver, &[]),
                Own::Missing => {}
            }
            let next = object.0.prototype.borrow().clone();
            let Some(next) = next else {
                return Ok(Value::Undefined);
            };
            parent = next;
            object = &parent;
        }
    }

    /// `[[Set]]`.
    pub fn set(&self, key: &PropertyKey, value: Value, receiver: &Value) -> Completion<bool> {
        let own_receiver = matches!(receiver, Value::Object(object) if object == self);
        if own_receiver {
            self.will_hold(&value);
            match (self.slots(), key) {
                (Slots::Ordinary, _) => {
                    let mut properties = self.0.properties.borrow_mut();
                    if let Some(own) = properties.writable(key) {
                        let old = std::mem::replace(own, value);
                        // Freeing the old value can run into this object again.
                        drop(properties);
                        drop(old);
                        return Ok(true);
                    }
                }
                (Slots::Array(array), PropertyKey::Index(index))
                    if array.replace(*index, &value) =>
                {
                    return Ok(true);
                }
                _ => {}
            }
        }
        let mut object = self.clone();
        loop {
            match object.slots() {
                Slots::Proxy(proxy) => return proxy::set(proxy, key, value, receiver),
                Slots::Namespace(_) => return Ok(false),
                Slots::TypedArray(array) => {
                    if let Some(index) = crate::builtins::typed_array::numeric_index(key) {
                        if matches!(receiver, Value::Object(r) if *r == object) {
                            array.set(index, &value)?;
                            return Ok(true);
                        }
                        if array.get(index).is_none() {
                            return Ok(true);
                        }
                    }
                }
                _ => {}
            }
            if let Some(property) = object.get_own_property(key)? {
                match property.value {
                    PropertyValue::Accessor(_, Value::Undefined) => return Ok(false),
                    PropertyValue::Accessor(_, setter) => {
                        crate::call(&setter, receiver, &[value])?;
                        return Ok(true);
                    }
                    PropertyValue::Data(_) if !property.attributes.writable => return Ok(false),
                    PropertyValue::Data(_) => break,
                }
            }
            let Some(parent) = object.0.prototype.borrow().clone() else {
                break;
            };
            object = parent;
        }
        let Value::Object(receiver) = receiver else {
            return Ok(false);
        };
        if own_receiver && self.is_ordinary_without(key) {
            self.store(key, Property::data(value, Attributes::ALL));
            return Ok(true);
        }
        match receiver.get_own_property(key)? {
            Some(existing) => {
                if matches!(existing.value, PropertyValue::Accessor(..))
                    || !existing.attributes.writable
                {
                    return Ok(false);
                }
                receiver.define_own_property(key, PropertyDescriptor::value(value))
            }
            None => {
                receiver.define_own_property(key, PropertyDescriptor::data(value, Attributes::ALL))
            }
        }
    }

    /// `[[Delete]]`.
    pub fn delete(&self, key: &PropertyKey) -> Completion<bool> {
        match self.slots() {
            Slots::Proxy(proxy) => return proxy::delete(proxy, key),
            Slots::Namespace(exports) if !key.is_symbol() => {
                return Ok(!exports.contains_key(key));
            }
            Slots::Array(array) => {
                if let PropertyKey::Index(index) = key
                    && array.remove(*index)
                {
                    return Ok(true);
                }
            }
            _ => {}
        }
        let Some(property) = self.get_own_property(key)? else {
            return Ok(true);
        };
        let is_element = matches!(self.slots(), Slots::TypedArray(_))
            && crate::builtins::typed_array::numeric_index(key).is_some();
        if is_element || !property.attributes.configurable {
            return Ok(false);
        }
        let _old = self.0.properties.borrow_mut().remove(key);
        Ok(true)
    }

    /// `[[OwnPropertyKeys]]`.
    pub fn own_property_keys(&self) -> Completion<Vec<PropertyKey>> {
        self.materialize();
        let mut keys = match self.slots() {
            Slots::Proxy(proxy) => return proxy::own_property_keys(proxy),
            Slots::Array(array) => {
                let mut keys = array.indices();
                let own = self.0.properties.borrow().keys();
                let split = own
                    .iter()
                    .position(|key| !matches!(key, PropertyKey::Index(_)))
                    .unwrap_or(own.len());
                keys.extend_from_slice(&own[..split]);
                keys.push(key!("length"));
                keys.extend_from_slice(&own[split..]);
                return Ok(keys);
            }
            Slots::String(text) => {
                let mut keys: Vec<_> = (0..text.len()).map(PropertyKey::from_index).collect();
                let own = self.0.properties.borrow().keys();
                let split = own
                    .iter()
                    .position(|key| !matches!(key, PropertyKey::Index(_)))
                    .unwrap_or(own.len());
                keys.extend_from_slice(&own[..split]);
                keys.push(key!("length"));
                keys.extend_from_slice(&own[split..]);
                return Ok(keys);
            }
            Slots::Namespace(exports) => {
                let mut keys: Vec<_> = exports.keys().cloned().collect();
                keys.sort_by_key(PropertyKey::to_js_string);
                keys
            }
            Slots::TypedArray(array) => (0..array.length().unwrap_or(0))
                .map(PropertyKey::from_index)
                .collect(),
            _ => Vec::new(),
        };
        keys.extend(self.0.properties.borrow().keys());
        Ok(keys)
    }

    /// `[[Call]]`.
    pub fn call(&self, this: &Value, arguments: &[Value]) -> Completion {
        match self.slots() {
            Slots::Function(function) => function.call(&Call {
                function: self,
                this,
                arguments,
                new_target: None,
            }),
            Slots::BoundFunction(bound) => {
                let arguments = [&*bound.arguments, arguments].concat();
                bound.target.call(&bound.this, &arguments)
            }
            Slots::Proxy(proxy) => proxy::call_proxy(proxy, this, arguments),
            _ => Err(error::type_error("object is not a function")),
        }
    }

    /// `[[Construct]]`.
    pub fn construct(&self, arguments: &[Value], new_target: &Self) -> Completion<Self> {
        match self.slots() {
            Slots::Function(function) => function.construct(self, arguments, new_target),
            Slots::BoundFunction(bound) => {
                let arguments = [&*bound.arguments, arguments].concat();
                let new_target = if new_target == self {
                    &bound.target
                } else {
                    new_target
                };
                bound.target.construct(&arguments, new_target)
            }
            Slots::Proxy(proxy) => proxy::construct(proxy, arguments, new_target),
            _ => Err(error::type_error("object is not a constructor")),
        }
    }
}

/// `StringGetOwnProperty`, with `length`.
fn string_own_property(text: &JsString, key: &PropertyKey) -> Option<Property> {
    match key {
        PropertyKey::Index(index) => text.code_unit_at(*index as usize).map(|unit| {
            Property::data(
                JsString::from_unit(unit).into(),
                Attributes {
                    enumerable: true,
                    ..Attributes::NONE
                },
            )
        }),
        _ if *key == key!("length") => Some(Property::data(
            length_to_number(text.len()).into(),
            Attributes::NONE,
        )),
        _ => None,
    }
}

/// `ModuleNamespaceCreate`, with each export's name and binding.
pub fn module_namespace_create(
    exports: impl IntoIterator<Item = (PropertyKey, Binding)>,
) -> Object {
    let namespace = Object::with_slots(None, Slots::Namespace(exports.into_iter().collect()));
    namespace.define(Symbol::to_string_tag(), "Module".into(), Attributes::NONE);
    namespace
}

/// `CreateUnmappedArgumentsObject`: `arguments` in strict code.
pub fn create_arguments_object(arguments: &[Value]) -> Object {
    let object = Object::with_slots(
        Some(crate::realm::intrinsics().object_prototype.clone()),
        Slots::Arguments,
    );
    object.define("length", arguments.len().into(), Attributes::HIDDEN);
    for (index, value) in arguments.iter().enumerate() {
        object.define(
            PropertyKey::from_index(index),
            value.clone(),
            Attributes::ALL,
        );
    }
    object.define(
        Symbol::iterator(),
        crate::realm::intrinsics().array_values().into(),
        Attributes::HIDDEN,
    );
    let thrower = Value::from(&crate::realm::intrinsics().throw_type_error);
    object.store(
        &key!("callee"),
        Property {
            value: PropertyValue::Accessor(thrower.clone(), thrower),
            attributes: Attributes::NONE,
        },
    );
    object
}
