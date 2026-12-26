//! Objects that stand for instances of classes that are Rust structs.
//!
//! Most code of a program knows such a class and uses its fields. Code that doesn't, such as a
//! function that takes `any` or `Object.keys`, needs an object, and gets the instance's *face*:
//! an exotic object whose properties are the instance's public fields. Reading one reads the
//! field, and assigning to it assigns to the field, so both sides see the same state.
//!
//! An instance has at most one face at a time, so values that are the same instance are the same
//! object. The face holds the instance. The instance only knows its face, which goes when no
//! value refers to it any more, unless that would lose something the instance doesn't have: a
//! property that was added, say, or an entry of a `WeakMap`. Then the instance holds it too.

use std::{
    any::Any,
    cell::{Cell, RefCell},
    rc::Rc,
    thread::LocalKey,
};

use crate::{
    Completion, JsString, Object, PropertyKey, Throw, Value,
    builtins::Slots,
    class::class_create,
    error,
    function::{Call, Code, FunctionKind, function_behind},
    heap::{self, Header},
    instance::{Counted, Cyclic, Instance, Links, Nullable},
    key,
    list::{OptionalBoolean, OptionalNumber, OptionalString},
    mixed::Mixed,
    object::WeakObject,
    properties::Shape,
    realm::intrinsics,
    trace::{Reference, Tracer},
};

/// A class whose instances can have faces.
pub trait Faced: Cyclic + Sized {
    /// Where an instance keeps its face.
    fn face(&self) -> &Face;

    /// What the faces of instances of its class have in common.
    fn class(&self) -> &'static LocalKey<FacedClass>;

    /// The value of the public field at a position in [`FacedClass`].
    fn read(this: &Instance<Self>, field: usize) -> Value;

    /// Assigns to such a field. A value that isn't of the field's type is an error.
    fn write(this: &Instance<Self>, field: usize, value: Value) -> Completion<()>;

    /// Whether the instance has the property that it may get later, whose field comes after those of
    /// the others.
    fn has_late(&self) -> bool {
        false
    }

    /// Whether code that knows the class assigns to such a field of an instance that is complete.
    /// Such a field can't become read-only.
    fn is_assigned(&self, field: usize) -> bool;
}

/// What the faces of a class's instances have in common.
#[derive(Debug)]
pub struct FacedClass {
    prototype: Object,
    /// Of a class that is a struct.
    constructor: Option<Object>,
    /// What the class extends.
    parent: Option<&'static LocalKey<Self>>,
    fields: Vec<PropertyKey>,
    shape: Option<&'static Shape>,
    /// A property that instances don't have at first, and the shape with that.
    late: Option<(PropertyKey, Option<&'static Shape>)>,
}

impl FacedClass {
    /// `fields` are the names of the public fields, in the order of the properties.
    #[must_use]
    pub fn new(prototype: Object, fields: Vec<PropertyKey>) -> Self {
        let shape = Shape::of(&fields);
        Self {
            prototype,
            constructor: None,
            parent: None,
            fields,
            shape,
            late: None,
        }
    }

    /// The same with a property that instances may get later, which comes after the others.
    #[must_use]
    pub fn with_late(self, key: PropertyKey) -> Self {
        let all: Vec<PropertyKey> = self.fields.iter().chain([&key]).cloned().collect();
        Self {
            late: Some((key, Shape::of(&all))),
            ..self
        }
    }

    /// The same for the objects that literals make.
    #[must_use]
    pub fn of_literal(fields: Vec<PropertyKey>) -> Self {
        Self::new(intrinsics().object_prototype.clone(), fields)
    }

    /// The same for a class that is a struct. `define` gives the prototype its methods, `parent`
    /// is for the class that it extends.
    #[must_use]
    pub fn of_struct(
        name: &str,
        length: u32,
        parent: Option<&'static LocalKey<Self>>,
        fields: Vec<PropertyKey>,
        construct: Code,
        define: impl FnOnce(&Object) -> Completion<()>,
    ) -> Self {
        let extends = parent.and_then(|it| it.with(|it| it.constructor.clone()));
        let class = class_create(
            &PropertyKey::from(name),
            extends.map(Value::Object),
            length,
            [],
            construct,
        );
        let class = class.and_then(|(constructor, prototype)| {
            define(&prototype)?;
            Ok((constructor, prototype))
        });
        match class {
            Ok((constructor, prototype)) => Self {
                constructor: Some(constructor),
                parent,
                ..Self::new(prototype, fields)
            },
            Err(_) => unreachable!("a new object can have any property"),
        }
    }

    /// The code of a class that the program doesn't use as a value.
    ///
    /// # Errors
    ///
    /// Always.
    pub fn construct_nothing(_: &Call<'_>) -> Completion {
        Err(error::type_error(
            "The class is compiled to a struct, so only its name can construct instances",
        ))
    }

    /// The class itself, if it is a struct.
    #[must_use]
    pub fn class(&self) -> Value {
        self.constructor.as_ref().into()
    }

    /// The class's `prototype`.
    #[must_use]
    pub fn prototype(&self) -> &Object {
        &self.prototype
    }

    /// Whether instances inherit a method or accessor with a name from the class or one that it
    /// extends.
    fn has_method(&self, key: &PropertyKey) -> bool {
        let method = self.prototype.get_own_property(key);
        method.is_ok_and(|it| it.is_some()) && *key != key!("constructor")
            || self
                .parent
                .is_some_and(|parent| parent.with(|it| it.has_method(key)))
    }

    fn position(&self, key: &PropertyKey) -> Option<usize> {
        match self.shape {
            Some(shape) => shape.position(key),
            None => self.fields.iter().position(|it| it == key),
        }
    }
}

/// The face of an instance, if it has one.
#[derive(Debug, Default)]
pub struct Face(RefCell<Known>);

#[derive(Debug, Default)]
enum Known {
    #[default]
    None,
    Weak(WeakObject),
    Held(Object),
}

impl Face {
    fn get(&self) -> Option<Object> {
        match &*self.0.borrow() {
            Known::None => None,
            Known::Weak(face) => face.upgrade(),
            Known::Held(face) => Some(face.clone()),
        }
    }

    /// Has the instance hold its face, and returns whether it didn't yet.
    fn keep(&self, face: &Object) -> bool {
        if matches!(*self.0.borrow(), Known::Held(_)) {
            return false;
        }
        *self.0.borrow_mut() = Known::Held(face.clone());
        true
    }

    /// Frees the memory of a face that is gone, which a weak reference keeps.
    fn forget(&self) {
        let is_gone = matches!(&*self.0.borrow(), Known::Weak(face) if face.upgrade().is_none());
        if is_gone {
            let _face = self.0.take();
        }
    }

    /// Reports the face if the instance holds it, or lets go of it.
    pub(crate) fn trace(&self, tracer: &mut Tracer<'_>) {
        if let Tracer::Visit(visit) = tracer {
            if let Known::Held(face) = &*self.0.borrow() {
                visit(Reference::Object(face));
            }
        } else {
            // Dropped after the borrow ends.
            let _old = self.0.take();
        }
    }
}

/// The instance behind a face, of any class.
trait Behind: Cyclic {
    fn known_face(&self) -> &Face;
    fn position(&self, key: &PropertyKey) -> Option<usize>;
    fn read_field(self: Rc<Self>, field: usize) -> Value;
    fn write_field(self: Rc<Self>, field: usize, value: Value) -> Completion<()>;
    fn is_late(&self, key: &PropertyKey) -> bool;
    fn is_field_assigned(&self, field: usize) -> bool;
    fn has_method(&self, key: &PropertyKey) -> bool;
}

impl<T: Faced> Behind for T {
    fn known_face(&self) -> &Face {
        self.face()
    }

    fn position(&self, key: &PropertyKey) -> Option<usize> {
        self.class().with(|class| class.position(key))
    }

    fn read_field(self: Rc<Self>, field: usize) -> Value {
        T::read(&Instance::from_rc(self), field)
    }

    fn write_field(self: Rc<Self>, field: usize, value: Value) -> Completion<()> {
        T::write(&Instance::from_rc(self), field, value)
    }

    fn is_late(&self, key: &PropertyKey) -> bool {
        let is_late = |class: &FacedClass| class.late.as_ref().is_some_and(|(it, _)| it == key);
        self.class().with(is_late)
    }

    fn is_field_assigned(&self, field: usize) -> bool {
        self.is_assigned(field)
    }

    fn has_method(&self, key: &PropertyKey) -> bool {
        self.class().with(|class| class.has_method(key))
    }
}

impl Counted for Rc<dyn Behind> {
    fn header(&self) -> &Header {
        (**self).header()
    }

    fn strong_count(&self) -> usize {
        Rc::strong_count(self)
    }

    fn share(&self) -> Rc<dyn Cyclic> {
        self.clone()
    }
}

impl std::fmt::Debug for dyn Behind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Instance")
    }
}

/// What a face keeps of its instance.
#[derive(Debug)]
pub(crate) struct FacedInstance {
    behind: Rc<dyn Behind>,
    /// How many public fields it has, which are the first of the face's own properties.
    count: usize,
    /// Where among those the one is that the instance got later.
    late: Cell<Option<usize>>,
}

impl FacedInstance {
    /// The place among the instance's public fields of the one with a name.
    pub(crate) fn position(&self, key: &PropertyKey) -> Option<usize> {
        let field = self.behind.position(key);
        field.or_else(|| {
            self.late
                .get()
                .filter(|_| self.behind.is_late(key))
                .map(|_| self.count)
        })
    }

    /// The place of the field that the face's own property at a position stands for, which is the
    /// same: no field can be deleted.
    #[inline]
    pub(crate) fn field_at(&self, position: usize) -> Option<usize> {
        if position < self.count {
            return Some(position);
        }
        (self.late.get() == Some(position)).then_some(self.count)
    }

    pub(crate) fn read(&self, field: usize) -> Value {
        self.behind.clone().read_field(field)
    }

    pub(crate) fn write(&self, field: usize, value: Value) -> Completion<()> {
        self.behind.clone().write_field(field, value)
    }

    pub(crate) fn is_assigned(&self, field: usize) -> bool {
        self.behind.is_field_assigned(field)
    }

    /// Whether the class has a method or accessor with a name, which code that knows the class
    /// calls whatever the face has.
    pub(crate) fn has_method(&self, key: &PropertyKey) -> bool {
        self.behind.has_method(key)
    }

    /// Makes the instance hold its face, which now has something that the instance doesn't.
    pub(crate) fn hold(&self, face: &Object) {
        if self.behind.known_face().keep(face) {
            // The face is newer than the instance.
            heap::add_candidate(Reference::Instance(&self.behind));
        }
    }

    pub(crate) fn trace(&self, tracer: &mut Tracer<'_>) {
        tracer.instance(&self.behind);
    }
}

impl Drop for FacedInstance {
    fn drop(&mut self) {
        self.behind.known_face().forget();
    }
}

impl Links<'_, '_> {
    /// Reports the face that an instance holds, or lets go of it.
    pub fn face(&mut self, face: &Face) {
        face.trace(self.tracer());
    }
}

/// Checks that a class that is a struct constructs an instance of its own.
///
/// # Errors
///
/// If something else is the `new.target`.
pub fn check_constructed(call: &Call<'_>) -> Completion<()> {
    if matches!(call.new_target(), Value::Object(it) if it == *call.function) {
        return Ok(());
    }
    Err(error::type_error(
        "The class is compiled to a struct, so only the class itself can be its new.target",
    ))
}

/// A kind of function without objects, whose functions can have faces: those are the objects of the
/// functions.
pub trait FacedFunction: Cyclic + Sized {
    /// Where a function keeps its face.
    fn face(&self) -> &Face;

    /// What the function object is made with.
    fn about(&self) -> &'static FunctionAbout;

    /// Calls the function as untyped code does.
    fn call(this: &Instance<Self>, call: &Call<'_>) -> Completion;
}

/// What all functions that one expression makes have in common.
#[derive(Debug)]
pub struct FunctionAbout {
    /// Whether it is an arrow function, a method or an ordinary function.
    pub kind: FunctionKind,
    /// Makes the value of its property `name`.
    pub name: fn() -> PropertyKey,
    /// The value of its property `length`.
    pub length: u32,
}

/// The function behind a face, of any kind.
trait Callable: Cyclic {
    fn known_face(&self) -> &Face;
    fn call(self: Rc<Self>, call: &Call<'_>) -> Completion;
}

impl<T: FacedFunction> Callable for T {
    fn known_face(&self) -> &Face {
        self.face()
    }

    fn call(self: Rc<Self>, call: &Call<'_>) -> Completion {
        T::call(&Instance::from_rc(self), call)
    }
}

impl Counted for Rc<dyn Callable> {
    fn header(&self) -> &Header {
        (**self).header()
    }

    fn strong_count(&self) -> usize {
        Rc::strong_count(self)
    }

    fn share(&self) -> Rc<dyn Cyclic> {
        self.clone()
    }
}

/// What a function object that is a face keeps of its function.
pub(crate) struct FunctionBehind {
    behind: Rc<dyn Callable>,
    pub(crate) kind: FunctionKind,
}

impl FunctionBehind {
    pub(crate) fn call(&self, call: &Call<'_>) -> Completion {
        self.behind.clone().call(call)
    }

    /// See [`FacedInstance::hold`].
    pub(crate) fn hold(&self, face: &Object) {
        if self.behind.known_face().keep(face) {
            heap::add_candidate(Reference::Instance(&self.behind));
        }
    }

    pub(crate) fn trace(&self, tracer: &mut Tracer<'_>) {
        tracer.instance(&self.behind);
    }
}

impl Drop for FunctionBehind {
    fn drop(&mut self) {
        self.behind.known_face().forget();
    }
}

/// The object of a function that has none of its own.
#[must_use]
pub fn function_face<T: FacedFunction>(function: &Instance<T>) -> Object {
    let known = T::face(function);
    if let Some(face) = known.get() {
        return face;
    }
    let about = function.about();
    let behind = FunctionBehind {
        behind: function.clone().into_rc(),
        kind: about.kind,
    };
    let face = function_behind(behind, (about.name)(), about.length);
    let _old = known.0.replace(Known::Weak(face.downgrade()));
    face
}

/// A struct whose instances have objects that stand for them.
pub trait Standing: Cyclic + Sized {
    /// That object.
    fn object(this: &Instance<Self>) -> Object;

    /// The instance that a value stands for, if it is one of this struct.
    fn behind(value: &Value) -> Option<Instance<Self>>;
}

/// The object that stands for an instance.
#[must_use]
pub fn face<T: Faced>(instance: &Instance<T>) -> Object {
    let known = T::face(instance);
    if let Some(face) = known.get() {
        return face;
    }
    let behind = instance.clone().into_rc();
    let class = instance.class();
    let has_late = instance.has_late();
    let face = class.with(|class| {
        let count = class.fields.len();
        let late = class.late.as_ref().filter(|_| has_late);
        let slots = Slots::Instance(FacedInstance {
            behind,
            count,
            late: Cell::new(late.map(|_| count)),
        });
        let prototype = class.prototype.clone();
        match late {
            Some((key, shape)) => {
                let fields: Vec<PropertyKey> = class.fields.iter().chain([key]).cloned().collect();
                Object::face(prototype, slots, *shape, &fields)
            }
            None => Object::face(prototype, slots, class.shape, &class.fields),
        }
    });
    let _old = known.0.replace(Known::Weak(face.downgrade()));
    face
}

impl<T: Faced> Instance<T> {
    /// Has to be called after code that knows the instance gave it the property that it didn't have
    /// at first.
    pub fn got_late(&self) {
        let Some(face) = T::face(self).get() else {
            return;
        };
        let Slots::Instance(instance) = face.slots() else {
            return;
        };
        if instance.late.get().is_none()
            && let Some((key, _)) = self.class().with(|class| class.late.clone())
        {
            let position = face.append(&key);
            instance.late.set(Some(position));
        }
    }
}

/// The instance that a value stands for, if it is one of this class.
#[must_use]
pub fn instance_behind<T: Faced>(value: &Value) -> Option<Instance<T>> {
    let Slots::Instance(instance) = value.as_object()?.slots() else {
        return None;
    };
    let instance: Rc<dyn Any> = instance.behind.clone();
    instance.downcast().ok().map(Instance::from_rc)
}

/// The instance that a value has to stand for, as `this` in a method that untyped code calls.
pub fn known_instance<T: Faced>(value: &Value, class: &str) -> Completion<Instance<T>> {
    instance_behind(value)
        .ok_or_else(|| error::type_error(&format!("The value is not an instance of {class}")))
}

/// Something in the representation of a type that the compiler knows, which can be made a value.
pub trait Handed {
    /// The value. That of an instance is its face.
    fn handed(&self) -> Value;
}

impl<T: Standing> Handed for Instance<T> {
    #[inline]
    fn handed(&self) -> Value {
        T::object(self).into()
    }
}

impl<T: Standing> Handed for Nullable<T> {
    #[inline]
    fn handed(&self) -> Value {
        self.object().map_or_else(|| self.nullish(), Handed::handed)
    }
}

impl<T: Standing> Handed for Mixed<T> {
    #[inline]
    fn handed(&self) -> Value {
        match self {
            Self::Object(instance) => instance.handed(),
            _ => self.value(),
        }
    }
}

/// The value of something that is or may be an instance.
#[inline]
pub fn handed<T: Handed>(it: &T) -> Value {
    it.handed()
}

/// A type that a value may have to be of, as one that untyped code assigns to a field.
pub trait Fit: Sized {
    /// The value as one of this type, if it is one.
    fn fit(value: &Value) -> Option<Self>;
}

impl Fit for Value {
    fn fit(value: &Value) -> Option<Self> {
        Some(value.clone())
    }
}

impl Fit for f64 {
    fn fit(value: &Value) -> Option<Self> {
        match value {
            Value::Number(number) => Some(number.get()),
            _ => None,
        }
    }
}

impl Fit for bool {
    fn fit(value: &Value) -> Option<Self> {
        match value {
            Value::Boolean(value) => Some(value.get()),
            _ => None,
        }
    }
}

impl Fit for JsString {
    fn fit(value: &Value) -> Option<Self> {
        match value {
            Value::String(text) => Some(text.clone()),
            _ => None,
        }
    }
}

impl Fit for OptionalNumber {
    fn fit(value: &Value) -> Option<Self> {
        Self::declared(value).ok()
    }
}

impl Fit for OptionalBoolean {
    fn fit(value: &Value) -> Option<Self> {
        Self::declared(value).ok()
    }
}

impl Fit for OptionalString {
    fn fit(value: &Value) -> Option<Self> {
        Self::declared(value.clone()).ok()
    }
}

impl<T: Standing> Fit for Instance<T> {
    fn fit(value: &Value) -> Option<Self> {
        T::behind(value)
    }
}

impl<T: Standing> Fit for Nullable<T> {
    fn fit(value: &Value) -> Option<Self> {
        match value {
            Value::Undefined => Some(Self::UNDEFINED),
            Value::Null => Some(Self::NULL),
            value => T::behind(value).map(Self::of),
        }
    }
}

impl<T: Standing> Fit for Mixed<T> {
    fn fit(value: &Value) -> Option<Self> {
        match value {
            Value::Object(_) => T::behind(value).map(Self::Object),
            Value::Symbol(_) | Value::BigInt(_) => None,
            value => Some(value.clone().into()),
        }
    }
}

/// A value that untyped code assigns to the field `name` of a class, whose type is `T`.
pub fn fitting<T: Fit>(value: &Value, name: &str) -> Completion<T> {
    T::fit(value).ok_or_else(|| {
        error::type_error(&format!(
            "Property '{name}' never holds such a value where its type is known"
        ))
    })
}

/// The error for a value that untyped code assigns to the field `name`, which the compiler found
/// that nothing assigns.
#[cold]
pub fn unwritable(name: &str) -> Throw {
    error::type_error(&format!(
        "Property '{name}' is never assigned where its type is known"
    ))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::{Face, Faced, FacedClass, face, instance_behind};
    use crate::{
        Attributes, Completion, Header, Instance, Object, PropertyDescriptor, Value, ValueLink,
        error, get_v,
        heap::{self, collect},
        instance::{Cyclic, Links},
        key,
    };

    /// `class Counter { count = 0; other: any; #secret }`
    struct Counter {
        header: Header,
        face: Face,
        count: Cell<f64>,
        other: ValueLink,
    }

    impl Cyclic for Counter {
        fn header(&self) -> &Header {
            &self.header
        }

        fn trace(&self, links: &mut Links<'_, '_>) {
            links.face(&self.face);
            links.value(&self.other);
        }
    }

    thread_local! {
        static CLASS: FacedClass = FacedClass::new(
            Object::new(),
            vec![key!("count"), key!("other")],
        );
    }

    impl Faced for Counter {
        fn face(&self) -> &Face {
            &self.face
        }

        fn class(&self) -> &'static std::thread::LocalKey<FacedClass> {
            &CLASS
        }

        fn read(this: &Instance<Self>, field: usize) -> Value {
            match field {
                0 => this.count.get().into(),
                _ => this.other.get(),
            }
        }

        fn write(this: &Instance<Self>, field: usize, value: Value) -> Completion<()> {
            match (field, value) {
                (0, Value::Number(count)) => this.count.set(count.get()),
                (0, _) => return Err(error::type_error("count is a number")),
                (_, value) => this.link_value(|it| &it.other, value),
            }
            Ok(())
        }

        fn is_assigned(&self, field: usize) -> bool {
            field == 0
        }
    }

    fn counter() -> Instance<Counter> {
        Instance::new(Counter {
            header: Header::new(),
            face: Face::default(),
            count: Cell::new(1.0),
            other: ValueLink::default(),
        })
    }

    fn number(object: &Object, name: &str) -> Option<f64> {
        match get_v(&object.into(), &name.into()).unwrap() {
            Value::Number(value) => Some(value.get()),
            _ => None,
        }
    }

    fn set(object: &Object, name: &str, value: impl Into<Value>) -> Completion<bool> {
        object.set(&name.into(), value.into(), &object.into())
    }

    #[test]
    fn both_sides_see_the_same_fields() {
        let counter = counter();
        let object = face(&counter);
        assert!(face(&counter) == object, "one instance has one face");
        counter.count.set(2.0);
        assert_eq!(number(&object, "count"), Some(2.0));
        assert!(set(&object, "count", 3.0).unwrap());
        assert_eq!(counter.count.get().to_bits(), 3_f64.to_bits());
        let keys = object.own_property_keys().unwrap();
        assert_eq!(keys, [key!("count"), key!("other")]);
        let behind = instance_behind::<Counter>(&(&object).into());
        assert!(behind.is_some_and(|it| it == counter));
        assert!(instance_behind::<Counter>(&Object::new().into()).is_none());
    }

    #[test]
    fn what_a_field_cannot_be_is_an_error() {
        let counter = counter();
        let object = face(&counter);
        assert!(set(&object, "count", "text").is_err());
        assert!(object.delete(&key!("count")).is_err());
        let read_only = PropertyDescriptor {
            writable: Some(false),
            ..PropertyDescriptor::default()
        };
        assert!(
            object
                .define_own_property(&key!("count"), read_only.clone())
                .is_err()
        );
        assert!(
            object
                .define_own_property(&key!("other"), read_only)
                .unwrap()
        );
        assert!(!set(&object, "other", 1.0).unwrap());
        assert_eq!(counter.count.get().to_bits(), 1_f64.to_bits());
    }

    #[test]
    fn a_face_stays_only_while_it_matters() {
        heap::start();
        let counter = counter();
        let first = face(&counter).downgrade();
        assert!(first.upgrade().is_none());
        assert_eq!(counter.strong_count(), 1);
        let object = face(&counter);
        assert!(set(&object, "added", 1.0).unwrap());
        drop(object);
        assert_eq!(number(&face(&counter), "added"), Some(1.0));
        let weak = std::rc::Rc::downgrade(&counter.clone().into_rc());
        drop(counter);
        collect(true);
        assert!(
            weak.upgrade().is_none(),
            "an instance and its face are freed"
        );
    }

    #[test]
    fn cycles_through_a_face_are_freed() {
        heap::start();
        let counter = counter();
        let object = Object::new();
        object.define("counter", face(&counter).into(), Attributes::ALL);
        counter.link_value(|it| &it.other, (&object).into());
        let weak = object.downgrade();
        drop(object);
        collect(true);
        assert!(weak.upgrade().is_some(), "still in use");
        drop(counter);
        collect(true);
        assert!(weak.upgrade().is_none());
    }
}
