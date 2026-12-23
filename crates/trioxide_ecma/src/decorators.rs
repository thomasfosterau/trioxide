//! Decorators (the ECMAScript decorators proposal, stage 3) and TypeScript's older
//! `experimentalDecorators`.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use crate::{
    Attributes, Call, Callee, Completion, Object, Property, PropertyDescriptor, PropertyKey,
    PropertyValue, Site, Symbol, Value,
    class::{
        ElementName, PrivateElement, PrivateName, private_get, private_in,
        private_method_or_accessor_add, private_set,
    },
    error,
    function::{closure, named_closure},
    key, site,
    trace::{Trace, Tracer},
};

/// What `addInitializer` was called with for some elements, and what field decorators returned.
#[derive(Debug, Clone, Default)]
pub struct ElementInitializers(Rc<Initializers>);

#[derive(Debug, Default)]
struct Initializers {
    /// `[[Initializers]]`: each maps a field's initial value.
    values: RefCell<Vec<Value>>,
    /// `[[ExtraInitializers]]`: these run once the element is there.
    extra: RefCell<Vec<Value>>,
}

impl Trace for ElementInitializers {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        // An `addInitializer` function that is still around shares them.
        if Rc::strong_count(&self.0) == 1 {
            tracer.cell(&self.0.values);
            tracer.cell(&self.0.extra);
        }
    }
}

impl ElementInitializers {
    /// The field's initial value, after its decorators' initialisers.
    pub(crate) fn initial_value(&self, receiver: &Object, mut value: Value) -> Completion {
        let initializers = self.0.values.borrow().clone();
        for initializer in initializers {
            value = crate::call(&initializer, &receiver.into(), &[value])?;
        }
        Ok(value)
    }

    /// Calls what `addInitializer` was given, with `receiver` as `this`.
    pub fn run(&self, receiver: &Object) -> Completion<()> {
        let initializers = self.0.extra.borrow().clone();
        for initializer in initializers {
            crate::call(&initializer, &receiver.into(), &[])?;
        }
        Ok(())
    }
}

/// The kinds of class elements that can be decorated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementKind {
    /// A method.
    Method,
    /// A getter.
    Getter,
    /// A setter.
    Setter,
    /// An `accessor` field.
    Accessor,
    /// A field.
    Field,
}

impl ElementKind {
    fn name(self) -> &'static str {
        match self {
            Self::Method => "method",
            Self::Getter => "getter",
            Self::Setter => "setter",
            Self::Accessor => "accessor",
            Self::Field => "field",
        }
    }

    fn is_readable(self) -> bool {
        self != Self::Setter
    }

    fn is_writable(self) -> bool {
        matches!(self, Self::Setter | Self::Accessor | Self::Field)
    }
}

/// A class element with decorators that haven't been applied.
struct Element {
    kind: ElementKind,
    is_static: bool,
    name: ElementName,
    decorators: Vec<Callee>,
    initializers: ElementInitializers,
}

/// The decorated elements of a class that is being defined.
pub struct ClassDecoration {
    constructor: Object,
    prototype: Object,
    metadata: Object,
    elements: Vec<Element>,
    private_methods: Vec<(PrivateName, PrivateElement)>,
    static_private_methods: Vec<(PrivateName, PrivateElement)>,
    static_initializers: ElementInitializers,
    instance_initializers: ElementInitializers,
}

impl std::fmt::Debug for ClassDecoration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClassDecoration").finish_non_exhaustive()
    }
}

impl ClassDecoration {
    /// Starts decorating a class. Its metadata inherits from its superclass's.
    pub fn new(constructor: &Object, prototype: &Object) -> Completion<Self> {
        let parent = match constructor.get_prototype_of()? {
            Some(parent) => parent.get(&Symbol::metadata().into(), &(&parent).into())?,
            None => Value::Undefined,
        };
        Ok(Self {
            constructor: constructor.clone(),
            prototype: prototype.clone(),
            metadata: Object::create(parent.as_object().cloned()),
            elements: Vec::new(),
            private_methods: Vec::new(),
            static_private_methods: Vec::new(),
            static_initializers: ElementInitializers::default(),
            instance_initializers: ElementInitializers::default(),
        })
    }

    fn add(
        &mut self,
        kind: ElementKind,
        is_static: bool,
        name: ElementName,
        decorators: Vec<Callee>,
    ) -> ElementInitializers {
        let initializers = match kind {
            ElementKind::Field | ElementKind::Accessor => ElementInitializers::default(),
            _ if is_static => self.static_initializers.clone(),
            _ => self.instance_initializers.clone(),
        };
        self.elements.push(Element {
            kind,
            is_static,
            name,
            decorators,
            initializers: initializers.clone(),
        });
        initializers
    }

    /// Adds a decorated element with a property key. All but fields are defined already.
    pub fn element(
        &mut self,
        kind: ElementKind,
        is_static: bool,
        key: &PropertyKey,
        decorators: Vec<Callee>,
    ) -> ElementInitializers {
        self.add(
            kind,
            is_static,
            ElementName::Property(key.clone()),
            decorators,
        )
    }

    /// Adds a decorated element with a private name. All but fields were given to
    /// [`private_method`](Self::private_method).
    pub fn private_element(
        &mut self,
        kind: ElementKind,
        is_static: bool,
        name: &PrivateName,
        decorators: Vec<Callee>,
    ) -> ElementInitializers {
        self.add(
            kind,
            is_static,
            ElementName::Private(name.clone()),
            decorators,
        )
    }

    /// Adds a private method or accessor of the class, decorated or not.
    pub fn private_method(&mut self, is_static: bool, name: &PrivateName, method: PrivateElement) {
        self.private_methods_mut(is_static)
            .push((name.clone(), method));
    }

    fn private_methods_mut(&mut self, is_static: bool) -> &mut Vec<(PrivateName, PrivateElement)> {
        if is_static {
            &mut self.static_private_methods
        } else {
            &mut self.private_methods
        }
    }

    /// Applies every element's decorators: static methods and accessors first, then the
    /// instances', then static fields, then the instances'.
    pub fn apply(&mut self) -> Completion<()> {
        let elements = std::mem::take(&mut self.elements);
        for is_field in [false, true] {
            for is_static in [true, false] {
                for element in &elements {
                    if (element.kind == ElementKind::Field) == is_field
                        && element.is_static == is_static
                    {
                        self.apply_element(element)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// `ApplyDecoratorsToElementDefinition`.
    fn apply_element(&mut self, element: &Element) -> Completion<()> {
        let target = if element.is_static {
            self.constructor.clone()
        } else {
            self.prototype.clone()
        };
        let mut current = match &element.name {
            _ if element.kind == ElementKind::Field => PrivateElement::Field(Value::Undefined),
            ElementName::Property(key) => match target.get_own_property(key)? {
                Some(Property {
                    value: PropertyValue::Accessor(getter, setter),
                    ..
                }) => PrivateElement::Accessor(getter, setter),
                Some(Property {
                    value: PropertyValue::Data(value),
                    ..
                }) => PrivateElement::Method(value),
                None => PrivateElement::Method(Value::Undefined),
            },
            ElementName::Private(name) => self
                .private_methods_mut(element.is_static)
                .iter()
                .find(|(own, _)| own == name)
                .map_or(PrivateElement::Method(Value::Undefined), |(_, method)| {
                    method.clone()
                }),
        };
        for decorator in element.decorators.iter().rev() {
            let context = Context {
                kind: element.kind.name(),
                metadata: &self.metadata,
                initializers: &element.initializers,
            };
            let argument = match (&current, element.kind) {
                (PrivateElement::Accessor(getter, setter), ElementKind::Accessor) => {
                    crate::object_literal(
                        crate::literal![key!("get"), key!("set")],
                        [getter.clone(), setter.clone()],
                    )
                    .into()
                }
                (PrivateElement::Accessor(getter, _), ElementKind::Getter) => getter.clone(),
                (PrivateElement::Accessor(_, setter), ElementKind::Setter) => setter.clone(),
                (PrivateElement::Method(value) | PrivateElement::Field(value), _) => value.clone(),
                (PrivateElement::Accessor(..), _) => Value::Undefined,
            };
            let result = context.call(decorator, argument, |context| {
                describe_element(context, element);
            })?;
            replace(&mut current, element, &result)?;
        }
        match (&element.name, current) {
            (_, PrivateElement::Field(_)) => Ok(()),
            (ElementName::Private(name), current) => {
                for (own, method) in self.private_methods_mut(element.is_static) {
                    if own == name {
                        method.clone_from(&current);
                    }
                }
                Ok(())
            }
            (ElementName::Property(key), PrivateElement::Method(value)) => {
                crate::define_property_or_throw(&target, key, PropertyDescriptor::value(value))
            }
            (ElementName::Property(key), PrivateElement::Accessor(getter, setter)) => {
                crate::define_property_or_throw(
                    &target,
                    key,
                    PropertyDescriptor {
                        get: Some(getter),
                        set: Some(setter),
                        ..PropertyDescriptor::default()
                    },
                )
            }
        }
    }

    /// What the class's instances get before their fields: its private methods, and the
    /// initialisers of decorated methods.
    pub(crate) fn instance_methods(
        &mut self,
    ) -> (Vec<(PrivateName, PrivateElement)>, ElementInitializers) {
        (
            std::mem::take(&mut self.private_methods),
            self.instance_initializers.clone(),
        )
    }

    /// `ApplyDecoratorsToClassDefinition`: gives the class to use, which has the metadata and
    /// the static private methods, and what to run once it is complete.
    pub fn apply_to_class(
        &mut self,
        name: &PropertyKey,
        decorators: &[Callee],
    ) -> Completion<(Object, ElementInitializers)> {
        let mut class = self.constructor.clone();
        let initializers = ElementInitializers::default();
        for decorator in decorators.iter().rev() {
            let context = Context {
                kind: "class",
                metadata: &self.metadata,
                initializers: &initializers,
            };
            let result = context.call(decorator, (&class).into(), |context| {
                context.literal_property(key!("name"), name.to_value());
            })?;
            if let Some(Value::Object(replacement)) = callable(result)? {
                class = replacement;
            }
        }
        crate::define_property_or_throw(
            &class,
            &Symbol::metadata().into(),
            PropertyDescriptor::data((&self.metadata).into(), Attributes::ALL),
        )?;
        for (name, method) in std::mem::take(&mut self.static_private_methods) {
            private_method_or_accessor_add(&class, &name, method)?;
        }
        Ok((class, initializers))
    }

    /// Runs what the decorators of static methods passed to `addInitializer`.
    pub fn initialize_static_methods(&self, class: &Object) -> Completion<()> {
        self.static_initializers.run(class)
    }
}

/// Uses what a decorator of `element` returned.
fn replace(current: &mut PrivateElement, element: &Element, result: &Value) -> Completion<()> {
    if element.kind != ElementKind::Accessor {
        let Some(result) = callable(result.clone())? else {
            return Ok(());
        };
        match (current, element.kind) {
            (PrivateElement::Field(_), _) => {
                element.initializers.0.values.borrow_mut().insert(0, result);
            }
            (PrivateElement::Accessor(getter, _), ElementKind::Getter) => *getter = result,
            (PrivateElement::Accessor(_, setter), ElementKind::Setter) => *setter = result,
            (current, _) => *current = PrivateElement::Method(result),
        }
        return Ok(());
    }
    let result = match result {
        Value::Undefined => return Ok(()),
        Value::Object(result) => result,
        _ => return Err(error::type_error("Object expected")),
    };
    let part = |key| callable(result.get(&key, &result.into())?);
    if let PrivateElement::Accessor(getter, setter) = current {
        if let Some(get) = part(key!("get"))? {
            *getter = get;
        }
        if let Some(set) = part(key!("set"))? {
            *setter = set;
        }
    }
    if let Some(init) = part(key!("init"))? {
        element.initializers.0.values.borrow_mut().insert(0, init);
    }
    Ok(())
}

/// A function a decorator gave, or nothing for `undefined`.
fn callable(value: Value) -> Completion<Option<Value>> {
    match value {
        Value::Undefined => Ok(None),
        value if value.as_callable().is_some() => Ok(Some(value)),
        _ => Err(error::type_error("Function expected")),
    }
}

/// What a decorator's context object is made from (`CreateDecoratorContextObject`).
struct Context<'d> {
    kind: &'static str,
    metadata: &'d Object,
    initializers: &'d ElementInitializers,
}

impl Context<'_> {
    /// Calls a decorator with a new context object, which `describe` adds properties to.
    fn call(&self, decorator: &Callee, value: Value, describe: impl FnOnce(&Object)) -> Completion {
        let context = Object::new();
        context.literal_property(key!("kind"), self.kind.into());
        describe(&context);
        context.literal_property(key!("metadata"), self.metadata.into());
        let is_finished = Rc::new(Cell::new(false));
        let add = {
            let is_finished = is_finished.clone();
            let initializers = self.initializers.clone();
            named_closure(key!("addInitializer"), 1, move |call| {
                if is_finished.get() {
                    return Err(error::type_error(
                        "Cannot add initializers after decoration has completed",
                    ));
                }
                let initializer = call.argument(0);
                if initializer.as_callable().is_none() {
                    return Err(error::type_error("Function expected"));
                }
                initializers.0.extra.borrow_mut().push(initializer);
                Ok(Value::Undefined)
            })
        };
        context.literal_property(key!("addInitializer"), add.into());
        let result = crate::call(
            &decorator.function,
            &decorator.this,
            &[value, context.into()],
        );
        is_finished.set(true);
        result
    }
}

/// The parts of a context object only class elements have.
fn describe_element(context: &Object, element: &Element) {
    let (name, is_private) = match &element.name {
        ElementName::Property(key) => (key.to_value(), false),
        ElementName::Private(name) => (name.text().as_str().into(), true),
    };
    context.literal_property(key!("name"), name);
    context.literal_property(key!("static"), element.is_static.into());
    context.literal_property(key!("private"), is_private.into());
    context.literal_property(
        key!("access"),
        access_object(element.kind, &element.name).into(),
    );
}

/// The code of a function of an access object.
type Access = fn(&Call<'_>, &ElementName) -> Completion;

/// `CreateDecoratorAccessObject`.
fn access_object(kind: ElementKind, name: &ElementName) -> Object {
    let access = Object::new();
    let define = |key: PropertyKey, length, code: Access| {
        let name = name.clone();
        let function = named_closure(key.clone(), length, move |call| code(call, &name));
        access.literal_property(key, function.into());
    };
    define(key!("has"), 1, |call, name| {
        let object = call.argument(0);
        Ok(match name {
            ElementName::Property(key) => crate::has_property(&object, &key.to_value())?,
            ElementName::Private(name) => private_in(name, &object)?,
        }
        .into())
    });
    if kind.is_readable() {
        define(key!("get"), 1, |call, name| match name {
            ElementName::Property(key) => crate::get_v(&call.argument(0), key),
            ElementName::Private(name) => private_get(&call.argument(0), name),
        });
    }
    if kind.is_writable() {
        define(key!("set"), 2, |call, name| {
            let (object, value) = (call.argument(0), call.argument(1));
            match name {
                ElementName::Property(key) => crate::put_value(&object, key, value)?,
                ElementName::Private(name) => private_set(&object, name, value)?,
            }
            Ok(Value::Undefined)
        });
    }
    access
}

/// The function `Reflect[name]`, which `reflect-metadata` adds.
fn reflect(name: &'static Site) -> Completion<Option<Callee>> {
    let reflect = crate::get_global(&key!("Reflect"))?;
    let callee = Callee::member(reflect, name)?;
    Ok(callee.function.as_callable().is_some().then_some(callee))
}

/// The function TypeScript's `experimentalDecorators` compile to: applies decorators to a
/// class, or to the member `key` of `target`.
pub fn legacy_decorate() -> Value {
    closure(4, |call| {
        let [decorators, target, key, descriptor] = [0, 1, 2, 3].map(|index| call.argument(index));
        if let Some(callee) = reflect(site!("decorate"))? {
            let result = crate::call(&callee.function, &callee.this, call.arguments)?;
            return define_decorated(call, result);
        }
        let mut result = match (call.arguments.len(), &descriptor) {
            (..3, _) => target.clone(),
            (_, Value::Null) => {
                let descriptor = Callee::member(
                    crate::get_global(&key!("Object"))?,
                    site!("getOwnPropertyDescriptor"),
                )?;
                crate::call(
                    &descriptor.function,
                    &descriptor.this,
                    &[target.clone(), key.clone()],
                )?
            }
            _ => descriptor,
        };
        let decorators = crate::create_list_from_array_like(&decorators)?;
        for decorator in decorators.iter().rev() {
            if !crate::to_boolean(decorator) {
                continue;
            }
            let returned = match call.arguments.len() {
                ..3 => crate::call(decorator, &Value::Undefined, &[result.clone()])?,
                3 => crate::call(decorator, &Value::Undefined, &[target.clone(), key.clone()])?,
                _ => crate::call(
                    decorator,
                    &Value::Undefined,
                    &[target.clone(), key.clone(), result.clone()],
                )?,
            };
            if crate::to_boolean(&returned) {
                result = returned;
            }
        }
        define_decorated(call, result)
    })
    .into()
}

/// Redefines a member with the descriptor its decorators left.
fn define_decorated(call: &Call<'_>, result: Value) -> Completion {
    if call.arguments.len() > 3 && crate::to_boolean(&result) {
        let define = Callee::member(crate::get_global(&key!("Object"))?, site!("defineProperty"))?;
        let arguments = [call.argument(1), call.argument(2), result.clone()];
        crate::call(&define.function, &define.this, &arguments)?;
    }
    Ok(result)
}

/// The function that applies a parameter's decorator as a decorator of its method.
pub fn legacy_decorate_param() -> Value {
    closure(2, |call| {
        let (index, decorator) = (call.argument(0), call.argument(1));
        Ok(closure(2, move |call| {
            let arguments = [call.argument(0), call.argument(1), index.clone()];
            crate::call(&decorator, &Value::Undefined, &arguments)?;
            Ok(Value::Undefined)
        })
        .into())
    })
    .into()
}

/// The function `emitDecoratorMetadata` compiles to: a decorator from `Reflect.metadata`, if
/// the program has it.
pub fn legacy_decorate_metadata() -> Value {
    closure(2, |call| match reflect(site!("metadata"))? {
        Some(callee) => crate::call(&callee.function, &callee.this, call.arguments),
        None => Ok(Value::Undefined),
    })
    .into()
}
