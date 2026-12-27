//! Class definitions and private names (ECMA-262 §15.7, §7.3.27-7.3.34).

use std::rc::Rc;

use crate::{
    Attributes, Call, Capturing, ClassDecoration, Code, Completion, ElementInitializers, Faced,
    FunctionKind, Instance, JsString, Nullable, Object, Property, PropertyDescriptor, PropertyKey,
    PropertyValue, Symbol, Throw, Value,
    builtins::Slots,
    environment::{DerivedThis, OwnThis},
    error,
    function::function_create_here,
    instance_behind, key, make_method,
    properties::Shape,
    realm::intrinsics,
    trace::{Trace, Tracer},
};

/// A Private Name: equal only to itself.
#[derive(Debug, Clone)]
#[repr(transparent)]
pub struct PrivateName(Symbol);

impl PrivateName {
    /// A new name, different from every other. `description` starts with `#`.
    pub fn new(description: &str) -> Self {
        Self(Symbol::new(Some(description.into())))
    }

    /// The name of a private method or accessor. Errors call an object that has it `receiver`.
    pub fn method(description: &str, receiver: &str) -> Self {
        Self::new(&format!("{description}\0{receiver}"))
    }

    /// What an object needs to be to have this method.
    fn receiver(&self) -> Option<String> {
        let text = self.0.description()?.to_string();
        Some(text.split_once('\0')?.1.to_owned())
    }

    /// As a value a [`Binding`] can hold, which programs never see.
    pub fn to_value(&self) -> Value {
        Value::Symbol(self.0.clone())
    }

    /// The name in a binding made with [`to_value`](Self::to_value).
    #[inline]
    pub(crate) fn of_value(value: &Value) -> &Self {
        match value {
            // SAFETY: a private name has the layout of its symbol.
            Value::Symbol(name) => unsafe { &*std::ptr::from_ref(name).cast() },
            _ => unreachable!("compiled code resolves private names"),
        }
    }

    /// Its description as the program writes it.
    pub(crate) fn text(&self) -> String {
        let text = self.0.description().map(ToString::to_string);
        let text = text.unwrap_or_default();
        text.split('\0').next().unwrap_or_default().to_owned()
    }
}

impl PartialEq for PrivateName {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

/// A `PrivateElement`.
#[derive(Debug, Clone)]
pub enum PrivateElement {
    /// A private field's value.
    Field(Value),
    /// A private method.
    Method(Value),
    /// A private accessor: its getter and setter, each a function or `undefined`.
    Accessor(Value, Value),
}

/// A class field to define on each instance.
#[derive(Debug, Clone)]
pub struct FieldDefinition {
    name: ElementName,
    initializer: Option<Object>,
    /// Its value without an initialiser.
    start: Start,
    /// What its decorators added.
    decorated: Option<ElementInitializers>,
}

/// What a field without an initialiser starts with.
#[derive(Debug, Clone)]
enum Start {
    /// A primitive: `undefined` unless the program says more.
    Constant(Value),
    EmptyArray,
}

impl Start {
    fn value(&self) -> Value {
        match self {
            Self::Constant(value) => value.clone(),
            Self::EmptyArray => crate::create_array_from_list([]).into(),
        }
    }
}

/// A class element's name.
#[derive(Debug, Clone)]
pub(crate) enum ElementName {
    /// A property's key.
    Property(PropertyKey),
    /// A `#name`.
    Private(PrivateName),
}

impl FieldDefinition {
    /// A public field. The initialiser is a method that returns the value.
    pub fn new(name: PropertyKey, initializer: Option<Object>) -> Self {
        Self {
            name: ElementName::Property(name),
            initializer,
            start: Start::Constant(Value::Undefined),
            decorated: None,
        }
    }

    /// A private field.
    pub fn private(name: &PrivateName, initializer: Option<Object>) -> Self {
        Self {
            name: ElementName::Private(name.clone()),
            initializer,
            start: Start::Constant(Value::Undefined),
            decorated: None,
        }
    }

    /// The value of a field whose initialiser is a literal, so that nothing has to be called.
    #[must_use]
    pub fn constant(mut self, value: Value) -> Self {
        debug_assert!(!matches!(value, Value::Object(_)), "nothing traces it");
        self.start = Start::Constant(value);
        self
    }

    /// A field whose initialiser is `[]`.
    #[must_use]
    pub fn empty_array(mut self) -> Self {
        self.start = Start::EmptyArray;
        self
    }

    /// Adds what the field's decorators return and pass to `addInitializer`.
    #[must_use]
    pub fn decorated(mut self, initializers: &ElementInitializers) -> Self {
        self.decorated = Some(initializers.clone());
        self
    }

    /// `DefineField`, or `InitializeFieldOrAccessor` for a decorated one.
    pub fn define(&self, receiver: &Object) -> Completion<()> {
        let value = match &self.initializer {
            Some(initializer) => initializer.call(&receiver.into(), &[])?,
            None => self.start.value(),
        };
        let value = match &self.decorated {
            Some(decorated) => decorated.initial_value(receiver, value)?,
            None => value,
        };
        match &self.name {
            ElementName::Property(key) => {
                check_static(receiver, key)?;
                crate::create_data_property_or_throw(receiver, key, value)?;
            }
            ElementName::Private(name) => private_field_add(receiver, name, value)?,
        }
        match &self.decorated {
            Some(decorated) => decorated.run(receiver),
            None => Ok(()),
        }
    }
}

/// A class's `[[Fields]]` and `[[PrivateMethods]]`.
#[derive(Debug, Default)]
pub(crate) struct ClassFields {
    fields: Vec<FieldDefinition>,
    private_methods: Vec<(PrivateName, PrivateElement)>,
    /// What the decorators of its methods passed to `addInitializer`.
    initializers: Option<ElementInitializers>,
    /// The fields instances are made with.
    layout: Option<InstanceLayout>,
}

/// The first fields of a class, as nothing has to run to know their values.
#[derive(Debug)]
struct InstanceLayout {
    shape: &'static Shape,
    properties: Vec<Start>,
    private_names: Vec<PrivateName>,
    private_values: Vec<Start>,
}

impl InstanceLayout {
    fn new(fields: &[FieldDefinition]) -> Option<Self> {
        let (mut keys, mut properties) = (Vec::new(), Vec::new());
        let (mut private_names, mut private_values) = (Vec::new(), Vec::new());
        let fields = fields
            .iter()
            .take_while(|it| it.initializer.is_none() && it.decorated.is_none());
        for field in fields {
            let start = field.start.clone();
            match &field.name {
                ElementName::Property(key) => {
                    keys.push(key.clone());
                    properties.push(start);
                }
                ElementName::Private(name) => {
                    private_names.push(name.clone());
                    private_values.push(start);
                }
            }
        }
        Some(Self {
            shape: Shape::of(&keys)?,
            properties,
            private_names,
            private_values,
        })
    }

    fn len(&self) -> usize {
        self.properties.len() + self.private_names.len()
    }
}

/// The private elements that an object got from the class that made it, whose names and methods
/// are the class's.
pub(crate) struct ClassElements {
    class: Rc<ClassFields>,
    /// Keeps what `class` refers to alive, and tells the collector so.
    constructor: Object,
    values: Box<[Value]>,
}

impl ClassElements {
    fn position(&self, name: &PrivateName) -> Option<usize> {
        let layout = self.class.layout.as_ref()?;
        layout.private_names.iter().position(|own| own == name)
    }

    pub(crate) fn field(&self, name: &PrivateName) -> Option<&Value> {
        Some(&self.values[self.position(name)?])
    }

    pub(crate) fn field_mut(&mut self, name: &PrivateName) -> Option<&mut Value> {
        let position = self.position(name)?;
        Some(&mut self.values[position])
    }

    pub(crate) fn element(&self, name: &PrivateName) -> Option<PrivateElement> {
        if let Some(value) = self.field(name) {
            return Some(PrivateElement::Field(value.clone()));
        }
        let mut methods = self.class.private_methods.iter();
        let (_, method) = methods.find(|(own, _)| own == name)?;
        Some(method.clone())
    }
}

impl Trace for ClassElements {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        self.constructor.trace(tracer);
        for value in &self.values {
            value.trace(tracer);
        }
    }
}

impl Trace for ClassFields {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        for field in &self.fields {
            field.initializer.trace(tracer);
            field.decorated.trace(tracer);
        }
        for (_, method) in &self.private_methods {
            method.trace(tracer);
        }
        self.initializers.trace(tracer);
    }
}

/// Only the class has it, apart from an instance that is being made.
impl Trace for Rc<ClassFields> {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        (**self).trace(tracer);
    }
}

impl Trace for PrivateElement {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        match self {
            Self::Field(value) | Self::Method(value) => value.trace(tracer),
            Self::Accessor(get, set) => {
                get.trace(tracer);
                set.trace(tracer);
            }
        }
    }
}

/// The start of `ClassDefinitionEvaluation`: a class's constructor and prototype objects.
/// `superclass` is what `extends` evaluated to.
pub fn class_create(
    name: &PropertyKey,
    superclass: Option<Value>,
    length: u32,
    captures: impl Capturing,
    code: Code,
) -> Completion<(Object, Object)> {
    let intrinsics = intrinsics();
    let (kind, prototype_parent, constructor_parent) = match superclass {
        None => (
            FunctionKind::Class,
            Some(intrinsics.object_prototype.clone()),
            None,
        ),
        Some(Value::Null) => (FunctionKind::DerivedClass, None, None),
        Some(value) => {
            let Some(superclass) = value.as_constructor() else {
                return Err(error::type_error(&format!(
                    "Class extends value {} is not a constructor or null",
                    crate::inspect::inspect(&value)
                )));
            };
            let prototype = match superclass.get(&key!("prototype"), &value)? {
                Value::Object(prototype) => Some(prototype),
                Value::Null => None,
                other => {
                    return Err(error::type_error(&format!(
                        "Class extends value does not have valid prototype property {}",
                        crate::inspect::inspect(&other)
                    )));
                }
            };
            (
                FunctionKind::DerivedClass,
                prototype,
                Some(superclass.clone()),
            )
        }
    };
    let prototype = Object::create(prototype_parent);
    let constructor = function_create_here(kind, name, length, captures, code);
    if constructor_parent.is_some() {
        constructor.set_prototype_of(constructor_parent)?;
    }
    link(&constructor, &prototype);
    Ok((constructor, prototype))
}

/// [`class_create`] for a class without `extends` and fields whose constructor
/// [makes](crate::make_instance) the object.
pub fn maker_class_create(
    name: &PropertyKey,
    length: u32,
    captures: impl Capturing,
    code: Code,
) -> (Object, Object) {
    let prototype = Object::new();
    let constructor = function_create_here(FunctionKind::MakerClass, name, length, captures, code);
    link(&constructor, &prototype);
    (constructor, prototype)
}

/// Gives a class its prototype.
fn link(constructor: &Object, prototype: &Object) {
    make_method(constructor, prototype);
    constructor.define(key!("prototype"), prototype.into(), Attributes::NONE);
    prototype.define(key!("constructor"), constructor.into(), Attributes::HIDDEN);
}

/// Sets the fields and private methods `initialize_instance_elements` adds.
pub fn set_class_elements(
    constructor: &Object,
    fields: Vec<FieldDefinition>,
    private_methods: Vec<(PrivateName, PrivateElement)>,
) {
    if let Slots::Function(function) = constructor.slots() {
        constructor.add_candidate();
        *function.class.borrow_mut() = Some(Rc::new(ClassFields {
            layout: InstanceLayout::new(&fields),
            fields,
            private_methods,
            initializers: None,
        }));
    }
}

/// Sets what instances of a class with decorators get.
pub fn set_decorated_elements(
    constructor: &Object,
    fields: Vec<FieldDefinition>,
    decoration: &mut ClassDecoration,
) {
    let (private_methods, initializers) = decoration.instance_methods();
    if let Slots::Function(function) = constructor.slots() {
        constructor.add_candidate();
        *function.class.borrow_mut() = Some(Rc::new(ClassFields {
            fields,
            private_methods,
            initializers: Some(initializers),
            layout: None,
        }));
    }
}

/// `OrdinaryCreateFromConstructor` and `InitializeInstanceElements` for a class without
/// `extends`.
pub(crate) fn create_instance(prototype: Object, constructor: &Object) -> Completion<Object> {
    let Slots::Function(function) = constructor.slots() else {
        return Ok(Object::create(Some(prototype)));
    };
    let Some(class) = function.class.borrow().clone() else {
        return Ok(Object::create(Some(prototype)));
    };
    let Some(layout) = &class.layout else {
        let object = Object::create(Some(prototype));
        initialize_instance_elements(&object, constructor)?;
        return Ok(object);
    };
    let properties = layout.properties.iter().map(Start::value);
    let private =
        (!class.private_methods.is_empty() || !layout.private_names.is_empty()).then(|| {
            ClassElements {
                class: class.clone(),
                constructor: constructor.clone(),
                values: layout.private_values.iter().map(Start::value).collect(),
            }
        });
    let object = Object::instance(prototype, layout.shape, properties, private);
    for field in &class.fields[layout.len()..] {
        field.define(&object)?;
    }
    Ok(object)
}

/// `[[Construct]]` of a class without `extends`, whose constructor is `run` and doesn't return
/// an object. The compiler proved that `class` is that class.
pub fn construct_with(class: &Value, run: impl FnOnce(&Value) -> Completion) -> Completion {
    let Value::Object(class) = class else {
        unreachable!("the compiler proved that this is a class");
    };
    let prototype =
        crate::function::get_prototype_from_constructor(class, &intrinsics().object_prototype)?;
    let this = Value::Object(create_instance(prototype, class)?);
    run(&this)?;
    Ok(this)
}

/// `InitializeInstanceElements`.
pub fn initialize_instance_elements(object: &Object, constructor: &Object) -> Completion<()> {
    let Slots::Function(function) = constructor.slots() else {
        return Ok(());
    };
    let Some(class) = function.class.borrow().clone() else {
        return Ok(());
    };
    for (name, method) in &class.private_methods {
        private_method_or_accessor_add(object, name, method.clone())?;
    }
    if let Some(initializers) = &class.initializers {
        initializers.run(object)?;
    }
    for field in &class.fields {
        field.define(object)?;
    }
    Ok(())
}

/// `GetSuperConstructor`, which comes before the arguments of `super(…)`. `constructor` is the
/// running constructor.
pub fn super_constructor(constructor: &Value) -> Completion {
    match constructor {
        Value::Object(constructor) => Ok(constructor.get_prototype_of()?.into()),
        _ => Err(error::type_error("super is only valid in a constructor")),
    }
}

/// Constructs `parent`, the superclass of `constructor`.
pub(crate) fn super_call(
    constructor: &Value,
    parent: &Value,
    arguments: &[Value],
    new_target: &Value,
) -> Completion {
    let (Value::Object(constructor), Value::Object(new_target)) = (constructor, new_target) else {
        return Err(error::type_error("super is only valid in a constructor"));
    };
    let Some(parent) = parent.as_constructor() else {
        let name = crate::function::function_name(constructor);
        let class = if name.is_empty() {
            "anonymous class".to_owned()
        } else {
            format!("class '{name}'")
        };
        return Err(error::type_error(&format!(
            "Super constructor {} of {class} is not a constructor",
            // The parent of `class extends null`.
            if parent.as_object() == Some(&intrinsics().function_prototype) {
                "null".into()
            } else {
                error::describe(parent)
            }
        )));
    };
    Ok(parent.construct(arguments, new_target)?.into())
}

/// `SuperProperty`'s base: the prototype of the home object.
pub fn super_base(home_object: &Value) -> Completion {
    match home_object {
        Value::Object(home) => Ok(home.get_prototype_of()?.map_or(Value::Null, Value::Object)),
        _ => Ok(Value::Undefined),
    }
}

/// Throws for a static element that would replace the prototype of its class.
fn check_static(object: &Object, key: &PropertyKey) -> Completion<()> {
    let is_class = matches!(object.slots(), Slots::Function(function)
        if matches!(function.kind(), Some(FunctionKind::Class | FunctionKind::DerivedClass)));
    if is_class && *key == key!("prototype") {
        return Err(error::type_error(
            "Classes may not have a static property named 'prototype'",
        ));
    }
    Ok(())
}

/// Defines a method on a class or object literal, and makes it a method of that object.
pub fn define_method(
    object: &Object,
    key: &PropertyKey,
    method: &Object,
    enumerable: bool,
) -> Completion<()> {
    check_static(object, key)?;
    make_method(method, object);
    crate::define_property_or_throw(
        object,
        key,
        PropertyDescriptor::data(
            method.into(),
            Attributes {
                enumerable,
                ..Attributes::HIDDEN
            },
        ),
    )
}

/// Gives a class the property for a static member that the compiler keeps in a variable. Assigning
/// to it throws, as nothing would assign the variable.
pub fn show_static(
    class: &Value,
    key: &PropertyKey,
    value: Value,
    enumerable: bool,
) -> Completion<()> {
    let Value::Object(class) = class else {
        return Ok(());
    };
    let attributes = Attributes {
        enumerable,
        writable: false,
        configurable: false,
    };
    crate::define_property_or_throw(class, key, PropertyDescriptor::data(value, attributes))
}

/// Defines a getter, as [`define_method`] does a method.
pub fn define_getter(
    object: &Object,
    key: &PropertyKey,
    getter: &Object,
    enumerable: bool,
) -> Completion<()> {
    check_static(object, key)?;
    make_method(getter, object);
    crate::define_property_or_throw(
        object,
        key,
        PropertyDescriptor {
            get: Some(getter.into()),
            enumerable: Some(enumerable),
            configurable: Some(true),
            ..PropertyDescriptor::default()
        },
    )
}

/// Defines a setter, as [`define_method`] does a method.
pub fn define_setter(
    object: &Object,
    key: &PropertyKey,
    setter: &Object,
    enumerable: bool,
) -> Completion<()> {
    check_static(object, key)?;
    make_method(setter, object);
    crate::define_property_or_throw(
        object,
        key,
        PropertyDescriptor {
            set: Some(setter.into()),
            enumerable: Some(enumerable),
            configurable: Some(true),
            ..PropertyDescriptor::default()
        },
    )
}

/// `PrivateFieldAdd`.
fn private_field_add(object: &Object, name: &PrivateName, value: Value) -> Completion<()> {
    if object.private_element(name).is_some() {
        return Err(error::type_error(&format!(
            "Cannot initialize {} twice on the same object",
            name.text()
        )));
    }
    check_extensible(object)?;
    object.set_private_element(name, PrivateElement::Field(value));
    Ok(())
}

/// Objects that aren't extensible don't get private members either.
fn check_extensible(object: &Object) -> Completion<()> {
    if object.is_extensible()? {
        return Ok(());
    }
    Err(error::type_error(
        "Cannot define private member, object is not extensible",
    ))
}

/// `PrivateMethodOrAccessorAdd`.
pub fn private_method_or_accessor_add(
    object: &Object,
    name: &PrivateName,
    method: PrivateElement,
) -> Completion<()> {
    if object.private_element(name).is_some() {
        return Err(error::type_error(
            "Cannot initialize private methods twice on the same object",
        ));
    }
    check_extensible(object)?;
    object.set_private_element(name, method);
    Ok(())
}

fn find_private(
    value: &Value,
    name: &PrivateName,
    action: &str,
) -> Completion<(Object, PrivateElement)> {
    value
        .as_object()
        .and_then(|object| Some((object.clone(), object.private_element(name)?)))
        .ok_or_else(|| lacks_private(value, name, action))
}

/// The error for a use of a private name on a value that doesn't have it.
#[cold]
fn lacks_private(value: &Value, name: &PrivateName, action: &str) -> Throw {
    let receiver = name.receiver();
    // V8 finds methods by a property that is called like the class.
    let class = receiver
        .as_deref()
        .map(|it| it.strip_prefix("an instance of class "));
    if value.is_nullish()
        && let Some(key) = class.unwrap_or(Some(&name.text()))
    {
        let value = error::describe(value);
        return error::type_error(&if action == "write" && receiver.is_none() {
            format!("Cannot set properties of {value} (setting '{key}')")
        } else {
            format!("Cannot read properties of {value} (reading '{key}')")
        });
    }
    if let Some(receiver) = receiver {
        return error::type_error(&format!("Receiver must be {receiver}"));
    }
    let preposition = if action == "write" { "to" } else { "from" };
    error::type_error(&format!(
        "Cannot {action} private member {} {preposition} an object whose class did not declare it",
        name.text()
    ))
}

/// The instance of a class that is a struct and declares a private name, where code uses that on
/// any value. `has_name` is whether the class of an instance does.
#[inline]
pub fn instance_with<T: Faced>(
    value: &Value,
    name: &PrivateName,
    action: &str,
    has_name: impl FnOnce(&T) -> bool,
) -> Completion<Instance<T>> {
    match instance_behind::<T>(value).filter(|it| has_name(it)) {
        Some(instance) => Ok(instance),
        None => Err(lacks_private(value, name, action)),
    }
}

/// The same where `?.` precedes the name.
pub fn nullable_with<T: Faced>(
    value: &Value,
    name: &PrivateName,
    action: &str,
    has_name: impl FnOnce(&T) -> bool,
) -> Completion<Nullable<T>> {
    if value.is_nullish() {
        return Ok(Nullable::UNDEFINED);
    }
    instance_with(value, name, action, has_name).map(Nullable::of)
}

/// `PrivateGet`.
pub fn private_get(value: &Value, name: &PrivateName) -> Completion {
    if let Value::Object(object) = value
        && let Some(field) = object.private_field(name)
    {
        return Ok(field);
    }
    match find_private(value, name, "read")?.1 {
        PrivateElement::Field(value) | PrivateElement::Method(value) => Ok(value),
        PrivateElement::Accessor(Value::Undefined, _) => Err(error::type_error(&format!(
            "'{}' was defined without a getter",
            name.text()
        ))),
        PrivateElement::Accessor(getter, _) => crate::call(&getter, value, &[]),
    }
}

/// `PrivateSet`.
pub fn private_set(target: &Value, name: &PrivateName, value: Value) -> Completion<()> {
    let value = match target {
        Value::Object(object) => match object.replace_private_field(name, value) {
            Ok(()) => return Ok(()),
            Err(value) => value,
        },
        _ => value,
    };
    let (object, element) = find_private(target, name, "write")?;
    match element {
        PrivateElement::Field(_) => {
            object.set_private_element(name, PrivateElement::Field(value));
            Ok(())
        }
        PrivateElement::Method(_) => Err(error::type_error(&format!(
            "Private method '{}' is not writable",
            name.text()
        ))),
        PrivateElement::Accessor(_, Value::Undefined) => Err(error::type_error(&format!(
            "'{}' was defined without a setter",
            name.text()
        ))),
        PrivateElement::Accessor(_, setter) => {
            crate::call(&setter, target, &[value])?;
            Ok(())
        }
    }
}

/// `#name in value`.
pub fn private_in(name: &PrivateName, value: &Value) -> Completion<bool> {
    match value {
        Value::Object(object) => {
            Ok(object.peek_private_field(name).is_some() || object.private_element(name).is_some())
        }
        _ => Err(error::type_error(&format!(
            "Cannot use 'in' operator to search for '{}' in {}",
            name.text(),
            error::describe(value)
        ))),
    }
}

/// `__proto__: value` in an object literal.
pub fn set_literal_prototype(object: &Object, value: &Value) -> Completion<()> {
    match value {
        Value::Object(prototype) => object.set_prototype_of(Some(prototype.clone()))?,
        Value::Null => object.set_prototype_of(None)?,
        _ => true,
    };
    Ok(())
}

/// The template object of a tagged template (`GetTemplateObject`): `cooked` strings, `None`
/// for invalid escapes, with a frozen `raw`.
pub fn template_object(strings: &[(Option<JsString>, &str)]) -> Value {
    let strings = strings.iter();
    template_object_of(strings.map(|(cooked, raw)| (cooked.clone(), (*raw).into())))
}

/// [`template_object`] of any strings.
pub(crate) fn template_object_of(
    strings: impl IntoIterator<Item = (Option<JsString>, JsString)>,
) -> Value {
    let (cooked, raw): (Vec<_>, Vec<_>) = strings.into_iter().unzip();
    let freeze = |array: &Object| {
        crate::set_integrity_level(array, true).expect("arrays can be frozen");
    };
    let raw = crate::create_array_from_list(raw.into_iter().map(Value::from));
    freeze(&raw);
    let template = crate::create_array_from_list(cooked.into_iter().map(Value::from));
    template.store(
        &key!("raw"),
        Property {
            value: PropertyValue::Data(raw.into()),
            attributes: Attributes::NONE,
        },
    );
    freeze(&template);
    template.into()
}

/// `SuperCall`: constructs the superclass, binds `this` and initialises the class's fields.
/// `constructor` is the running constructor, and `parent` its `super_constructor`.
pub fn evaluate_super_call(
    constructor: &Value,
    parent: &Value,
    arguments: &[Value],
    new_target: &Value,
    this: &impl DerivedThis,
) -> Completion {
    let result = this.bind_this(super_call(constructor, parent, arguments, new_target)?)?;
    if let (Value::Object(object), Value::Object(constructor)) = (&result, constructor) {
        initialize_instance_elements(object, constructor)?;
    }
    Ok(result)
}

/// The constructor of a class that doesn't declare one.
pub fn default_constructor(_: &Call<'_>) -> Completion {
    Ok(Value::Undefined)
}

/// The constructor of a derived class that doesn't declare one: passes everything on.
pub fn default_derived_constructor(call: &Call<'_>) -> Completion {
    let constructor = call.function.into();
    evaluate_super_call(
        &constructor,
        &super_constructor(&constructor)?,
        call.arguments,
        &call.new_target(),
        &OwnThis::new(),
    )
}

/// The getter and setter of an `accessor` field named `key`, whose value is in the private field
/// `storage`.
pub fn field_accessor(key: &PropertyKey, storage: &PrivateName) -> (Object, Object) {
    let name = storage.clone();
    let getter = crate::function::named_closure(key.prefixed("get"), 0, move |call| {
        private_get(call.this, &name)
    });
    let name = storage.clone();
    let setter = crate::function::named_closure(key.prefixed("set"), 1, move |call| {
        private_set(call.this, &name, call.argument(0))?;
        Ok(Value::Undefined)
    });
    (getter, setter)
}

/// Defines the getter and setter of an `accessor` field with a property key.
pub fn define_field_accessor(
    object: &Object,
    key: &PropertyKey,
    storage: &PrivateName,
) -> Completion<()> {
    let (getter, setter) = field_accessor(key, storage);
    define_getter(object, key, &getter, false)?;
    define_setter(object, key, &setter, false)
}
