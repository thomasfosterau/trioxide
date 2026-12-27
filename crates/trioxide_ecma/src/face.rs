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
    any::{Any, TypeId},
    cell::{Cell, RefCell},
    marker::PhantomData,
    mem::ManuallyDrop,
    ops::Deref,
    rc::Rc,
    thread::LocalKey,
};

use num_traits::ToPrimitive as _;

use crate::{
    Completion, JsString, Object, PropertyKey, Throw, Value,
    builtins::{Slots, function},
    class::class_create,
    error,
    function::{Call, Code, FunctionKind, function_behind},
    heap::{self, Header},
    instance::{Counted, Cyclic, Instance, Links, Nullable},
    key,
    list::{OptionalBoolean, OptionalNumber, OptionalString, wrong_type},
    mixed::Mixed,
    object::WeakObject,
    operations::{Operand, create_data_property_or_throw, get_element},
    properties::Shape,
    realm::intrinsics,
    site::Site,
    string::Units,
    trace::{Reference, Trace as _, Tracer},
};

/// A class whose instances can have faces.
pub trait Faced: Cyclic + Sized {
    /// Where an instance keeps its face.
    fn face(&self) -> &Face;

    /// What the faces of instances of its class have in common.
    fn class(&self) -> &'static LocalKey<FacedClass>;

    /// The value of the public field at a position in [`FacedClass`].
    fn read(this: &Instance<Self>, field: usize) -> Value;

    /// The position of the field called `name`, unless that has units above U+007F.
    fn position(&self, name: &[u8]) -> Option<usize>;

    /// Assigns to such a field. A value that isn't of the field's type is an error.
    fn write(this: &Instance<Self>, field: usize, value: Value) -> Completion<()>;

    /// Whether code that knows the class assigns to such a field of an instance that is complete.
    /// Such a field can't become read-only.
    fn is_assigned(&self, field: usize) -> bool;

    /// Which of the fields that instances only get some time it has, if the class has any.
    fn late(&self) -> Option<&Steps> {
        None
    }
}

/// The fields that an instance got after those that it always has, in that order. There is room
/// for [`Self::ROOM`] in each of the `WORDS`.
///
/// Such a field holds `undefined` from the start for code that knows the class. Its face only has
/// the property once something assigned it.
#[derive(Debug)]
pub struct Late<const WORDS: usize = 1>([Cell<u128>; WORDS]);

/// What an instance gets at some time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// This field of the struct.
    Field(u8),
    /// The fields that a class always gives it, which has as many classes above it.
    Class(u8),
}

impl<const WORDS: usize> Default for Late<WORDS> {
    fn default() -> Self {
        Self([const { Cell::new(0) }; WORDS])
    }
}

impl<const WORDS: usize> Late<WORDS> {
    /// How many steps there can be in a word.
    pub const ROOM: usize = 16;

    /// What the instance got.
    #[inline]
    #[must_use]
    pub fn steps(&self) -> &Steps {
        &self.0
    }

    /// Notes that the instance gets the fields now that a class always gives it.
    pub fn begin(&self, class: u8) {
        // Otherwise they come first anyway.
        if self.0.first().is_some_and(|it| it.get() != 0) {
            push(&self.0, CLASS | class);
        }
    }
}

/// Each byte is a step, the first of which is the highest one of a word that isn't 0. A word is
/// only used when those before it are full.
pub type Steps = [Cell<u128>];

/// Marks a step that gives an instance the fields of a class.
const CLASS: u8 = 0x80;

/// Notes that the instance has a field now. Returns whether it hadn't before.
#[inline]
fn note(steps: &Steps, field: u8) -> bool {
    const ONES: u128 = u128::MAX / 0xFF;
    let step = field + 1;
    for word in steps {
        // Is any of its bytes that step?
        let others = word.get() ^ (ONES * u128::from(step));
        if others.wrapping_sub(ONES) & !others & (ONES << 7) != 0 {
            return false;
        }
    }
    push(steps, step);
    true
}

#[cold]
fn push(steps: &Steps, step: u8) {
    if let Some(word) = steps.iter().find(|it| it.get() >> 120 == 0) {
        word.set(word.get() << 8 | u128::from(step));
    }
}

fn each(steps: &Steps) -> impl Iterator<Item = Step> {
    let bytes = steps.iter().flat_map(|it| it.get().to_be_bytes());
    bytes.filter(|it| *it != 0).map(|it| {
        if it & CLASS == 0 {
            Step::Field(it - 1)
        } else {
            Step::Class(it & !CLASS)
        }
    })
}

/// When an instance gets one of its own properties.
#[derive(Debug, Clone)]
pub struct Given {
    /// Its name.
    pub key: PropertyKey,
    /// Which field of the struct it is.
    pub field: u8,
    /// How many classes are above the one that always gives it that, if one does.
    pub class: Option<u8>,
    /// Whether it is no field but holds the method with this name, bound to the instance. Code
    /// that knows the class calls the method itself.
    pub is_bound: bool,
}

/// What faces of instances that got their fields in the same order have.
#[derive(Debug)]
struct Presence {
    steps: Box<[u128]>,
    keys: Vec<PropertyKey>,
    shape: Option<&'static Shape>,
    /// The names of the methods that they have bound.
    bound: Vec<PropertyKey>,
}

/// What a class that is a struct extends.
#[derive(Debug)]
pub enum Extends {
    /// No class.
    Nothing,
    /// Another such class.
    Struct(&'static LocalKey<FacedClass>),
    /// `EventEmitter`.
    Emitter(Value),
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
    /// When instances get each field, if they don't always have them all.
    given: Vec<Given>,
    /// What such instances had lately.
    presences: RefCell<Vec<Rc<Presence>>>,
    /// The names of the methods that an instance can have a property instead of.
    replaceable: Vec<PropertyKey>,
    /// `EventEmitter`, if the class extends that. Its constructor runs for a new face.
    emitter: Option<Object>,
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
            given: Vec::new(),
            presences: RefCell::default(),
            replaceable: Vec::new(),
            emitter: None,
        }
    }

    /// The same for a class with methods that no code calls without looking whether the instance
    /// has a property with that name, so that it can.
    #[must_use]
    pub fn with_replaceable(self, replaceable: Vec<PropertyKey>) -> Self {
        Self {
            replaceable,
            ..self
        }
    }

    /// The same for the objects that literals make.
    #[must_use]
    pub fn of_literal(fields: Vec<PropertyKey>) -> Self {
        Self::new(intrinsics().object_prototype.clone(), fields)
    }

    /// The same for a class whose instances only get some fields at some time.
    #[must_use]
    pub fn with_late(self, given: Vec<Given>) -> Self {
        Self { given, ..self }
    }

    /// The properties that an instance has, which most have in common with others.
    fn presence(&self, late: &Steps) -> Rc<Presence> {
        const MOST: usize = 16;
        let steps = || late.iter().map(Cell::get);
        let mut presences = self.presences.borrow_mut();
        if let Some(it) = presences
            .iter()
            .find(|it| it.steps.iter().copied().eq(steps()))
        {
            return it.clone();
        }
        let given = self.present(late);
        let keys: Vec<_> = given.iter().map(|it| it.key.clone()).collect();
        let bound = given.into_iter().filter(|it| it.is_bound);
        let presence = Rc::new(Presence {
            steps: steps().collect(),
            shape: Shape::of(&keys),
            keys,
            bound: bound.map(|it| it.key).collect(),
        });
        if presences.len() == MOST {
            presences.clear();
        }
        presences.push(presence.clone());
        presence
    }

    /// The properties that an instance has, in the order that it got them.
    fn present(&self, late: &Steps) -> Vec<Given> {
        let steps: Vec<Step> = each(late).collect();
        let of_class = |is_it: &dyn Fn(u8) -> bool| {
            let given = self.given.iter();
            let own = given.filter(|it| it.class.is_some_and(is_it));
            own.cloned().collect::<Vec<_>>()
        };
        let mut keys = of_class(&|class| !steps.contains(&Step::Class(class)));
        for step in steps {
            match step {
                Step::Class(class) => keys.extend(of_class(&|it| it == class)),
                Step::Field(field) => keys.extend(self.late(field).cloned()),
            }
        }
        keys
    }

    /// A property that instances get at some time.
    fn late(&self, field: u8) -> Option<&Given> {
        let mut given = self.given.iter();
        given.find(|it| it.field == field && it.class.is_none())
    }

    /// The same for a class that is a struct. `define` gives the prototype its methods.
    #[must_use]
    pub fn of_struct(
        name: &str,
        length: u32,
        extends: Extends,
        fields: Vec<PropertyKey>,
        construct: Code,
        define: impl FnOnce(&Object) -> Completion<()>,
    ) -> Self {
        let mut emitter = None;
        let (parent, extends) = match extends {
            Extends::Nothing => (None, None),
            Extends::Struct(parent) => {
                let class = parent.with(|it| {
                    emitter.clone_from(&it.emitter);
                    it.constructor.clone()
                });
                (Some(parent), class.map(Value::Object))
            }
            Extends::Emitter(class) => {
                emitter = class.as_object().cloned();
                (None, Some(class))
            }
        };
        let class = class_create(&PropertyKey::from(name), extends, length, [], construct);
        let class = class.and_then(|(constructor, prototype)| {
            define(&prototype)?;
            Ok((constructor, prototype))
        });
        match class {
            Ok((constructor, prototype)) => Self {
                constructor: Some(constructor),
                parent,
                emitter,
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

    /// Whether a value is the class itself.
    #[inline]
    #[must_use]
    pub fn is_class(&self, value: &Value) -> bool {
        match (value, &self.constructor) {
            (Value::Object(object), Some(class)) => object == class,
            _ => false,
        }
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

    /// Whether instances inherit a method or accessor with a name, from the class or one that it
    /// extends, that has to stay the one that they have.
    fn has_method(&self, key: &PropertyKey) -> bool {
        if self.replaceable.contains(key) {
            return false;
        }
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
        if tracer.is_clearing() {
            // Dropped after the borrow ends.
            let _old = self.0.take();
        } else if let Known::Held(face) = &*self.0.borrow() {
            face.trace(tracer);
        }
    }
}

/// The instance behind a face, of any class.
trait Behind: Cyclic {
    fn known_face(&self) -> &Face;
    fn position(&self, key: &PropertyKey) -> Option<usize>;
    fn read_field(self: Rc<Self>, field: usize) -> Value;
    fn write_field(self: Rc<Self>, field: usize, value: Value) -> Completion<()>;
    fn is_field_assigned(&self, field: usize) -> bool;
    fn has_method(&self, key: &PropertyKey) -> bool;
    fn late_keys(&self) -> Vec<PropertyKey>;
}

impl<T: Faced> Behind for T {
    fn known_face(&self) -> &Face {
        self.face()
    }

    fn position(&self, key: &PropertyKey) -> Option<usize> {
        if let PropertyKey::String(name) = key
            && let Units::Latin1(name) = name.text_ref().units()
            && name.is_ascii()
        {
            return T::position(self, name);
        }
        self.class().with(|class| class.position(key))
    }

    fn read_field(self: Rc<Self>, field: usize) -> Value {
        T::read(&Instance::from_rc(self), field)
    }

    fn write_field(self: Rc<Self>, field: usize, value: Value) -> Completion<()> {
        T::write(&Instance::from_rc(self), field, value)
    }

    fn is_field_assigned(&self, field: usize) -> bool {
        self.is_assigned(field)
    }

    fn has_method(&self, key: &PropertyKey) -> bool {
        self.class().with(|class| class.has_method(key))
    }

    fn late_keys(&self) -> Vec<PropertyKey> {
        self.class().with(|class| {
            let late = class.given.iter().filter(|it| it.class.is_none());
            late.map(|it| it.key.clone()).collect()
        })
    }
}

impl Counted for Rc<dyn Behind> {
    fn header(&self) -> &Header {
        (**self).header()
    }

    fn share(&self) -> Rc<dyn Cyclic> {
        self.clone()
    }

    fn is_only(&self) -> bool {
        Rc::strong_count(self) == 1
    }

    fn trace_contents(&self, tracer: &mut Tracer<'_>) {
        crate::instance::trace_contents(&**self, tracer);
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
    /// The type of its fields.
    ty: &'static TypeId,
    /// The address of what the class's faces have in common, which tells it from others.
    class: usize,
    /// How many public fields it has, which are the first of the face's own properties. [`ANY`] if
    /// it doesn't always have them all.
    count: u32,
}

/// See [`FacedInstance::count`]. The fields of an object take less room without an `Option`.
const ANY: u32 = u32::MAX;

impl FacedInstance {
    /// `count` is `None` if the instance doesn't always have all its fields.
    fn new<T: Faced>(instance: &Instance<T>, count: Option<usize>) -> Self {
        Self {
            behind: instance.clone().into_rc(),
            ty: const { &TypeId::of::<T>() },
            class: std::ptr::from_ref(instance.class()).addr(),
            count: count.and_then(|it| it.try_into().ok()).unwrap_or(ANY),
        }
    }

    /// The number of its fields, if it always has them all.
    #[inline]
    fn count(&self) -> Option<usize> {
        (self.count != ANY).then_some(self.count as usize)
    }

    /// The place among the instance's public fields of the one with a name.
    pub(crate) fn position(&self, key: &PropertyKey) -> Option<usize> {
        self.behind.position(key)
    }

    /// The place of the field that the face's own property at a position stands for, which is the
    /// same, unless some fields come later: no field can be deleted. `site` is where it is read or
    /// assigned.
    #[inline]
    pub(crate) fn field_at(&self, position: usize, site: &Site) -> Option<usize> {
        match self.count() {
            Some(count) => (position < count).then_some(position),
            None => site.field_of(self.class, || self.position(&site.key)),
        }
    }

    /// Whether the face may lack a property that stands for the field with this name.
    pub(crate) fn may_lack(&self, key: &PropertyKey) -> bool {
        self.count().is_none() && self.position(key).is_some()
    }

    /// The names of the fields that the instance may not have yet.
    pub(crate) fn late_keys(&self) -> Vec<PropertyKey> {
        self.behind.late_keys()
    }

    /// Whether code that knows the class could give the instance another property.
    pub(crate) fn may_grow(&self) -> bool {
        self.count().is_none()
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
            heap::add_candidate(Reference::instance(&self.behind));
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

impl<T: Faced> Instance<T> {
    /// Notes that the instance has a field of its struct now, which its face may have lacked.
    #[inline]
    pub fn appear(&self, field: u8) {
        if T::late(self).is_some_and(|late| note(late, field)) {
            show(self, field);
        }
    }
}

#[cold]
fn show<T: Faced>(instance: &Instance<T>, field: u8) {
    let Some(face) = T::face(instance).get() else {
        return;
    };
    let given = instance.class().with(|class| class.late(field).cloned());
    match given {
        Some(it) if it.is_bound => bind_method(&face, &it.key),
        Some(it) => face.show_property(&it.key, Value::Undefined),
        None => {}
    }
}

/// Gives a face a method of its class that the instance binds.
///
/// The function leads back to the face, which stays until the collector finds both.
fn bind_method(face: &Object, key: &PropertyKey) {
    let method = face.get_prototype_of().and_then(|it| match it {
        Some(prototype) => prototype.get(key, &face.into()),
        None => Ok(Value::Undefined),
    });
    if let Ok(Value::Object(method)) = method
        && let Ok(bound) = function::bind(&method, face.into(), Box::default())
    {
        face.show_property(key, bound.into());
    }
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

    fn share(&self) -> Rc<dyn Cyclic> {
        self.clone()
    }

    fn is_only(&self) -> bool {
        Rc::strong_count(self) == 1
    }

    fn trace_contents(&self, tracer: &mut Tracer<'_>) {
        crate::instance::trace_contents(&**self, tracer);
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
            heap::add_candidate(Reference::instance(&self.behind));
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

/// The function whose object a value is, if it is one of this kind.
#[must_use]
pub fn function_known<T: FacedFunction>(value: &Value) -> Option<Instance<T>> {
    let Slots::Function(function) = value.as_object()?.slots() else {
        return None;
    };
    let function: Rc<dyn Any> = function.behind()?.behind.clone();
    function.downcast().ok().map(Instance::from_rc)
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
    let class = instance.class();
    let mut presence = None;
    let face = class.with(|class| {
        let prototype = class.prototype.clone();
        if let Some(late) = instance.late() {
            let slots = Slots::Instance(FacedInstance::new(instance, None));
            let it = presence.insert(class.presence(late));
            return Object::face(prototype, slots, it.shape, &it.keys);
        }
        let count = Some(class.fields.len());
        let slots = Slots::Instance(FacedInstance::new(instance, count));
        Object::face(prototype, slots, class.shape, &class.fields)
    });
    let _old = known.0.replace(Known::Weak(face.downgrade()));
    for key in presence.iter().flat_map(|it| &it.bound) {
        bind_method(&face, key);
    }
    if let Some(emitter) = class.with(|it| it.emitter.clone()) {
        // It can't throw without options. The instance holds the face from now on.
        let _started = emitter.call(&(&face).into(), &[]);
    }
    face
}

/// What `{ ...instance }` copies besides the fields.
#[derive(Debug, Default)]
pub struct AddedProperties(Option<Vec<(PropertyKey, Value)>>);

impl AddedProperties {
    /// The properties that code which only sees the object of an instance added to it.
    ///
    /// # Errors
    ///
    /// If one is a getter that throws.
    #[inline]
    pub fn of<T: Faced>(instance: &Instance<T>) -> Completion<Self> {
        // Without them, the instance has no reason to hold its face.
        match &*T::face(instance).0.borrow() {
            Known::Held(_) => {}
            Known::None | Known::Weak(_) => return Ok(Self::default()),
        }
        Self::find(instance)
    }

    #[cold]
    fn find<T: Faced>(instance: &Instance<T>) -> Completion<Self> {
        let object = face(instance);
        let mut added = Vec::new();
        for key in object.own_property_keys()? {
            let is_field = instance
                .class()
                .with(|class| class.position(&key).is_some());
            if !is_field
                && object
                    .get_own_property(&key)?
                    .is_some_and(|it| it.attributes.enumerable)
            {
                let value = object.get(&key, &(&object).into())?;
                added.push((key, value));
            }
        }
        Ok(Self((!added.is_empty()).then_some(added)))
    }

    /// Gives a new instance the same.
    #[inline]
    pub fn add_to<T: Faced>(self, instance: Instance<T>) -> Completion<Instance<T>> {
        if let Some(added) = self.0 {
            Self::add(added, &instance)?;
        }
        Ok(instance)
    }

    #[cold]
    fn add<T: Faced>(added: Vec<(PropertyKey, Value)>, to: &Instance<T>) -> Completion<()> {
        let object = face(to);
        for (key, value) in added {
            create_data_property_or_throw(&object, &key, value)?;
        }
        Ok(())
    }
}

/// Does what the constructor of `EventEmitter`, a function, does for a new instance.
///
/// Without options that can wait until the instance has a face, as only that shows it.
///
/// # Errors
///
/// If the options are wrong.
pub fn start_emitter<T: Faced>(
    emitter: &Value,
    instance: &Instance<T>,
    options: Value,
) -> Completion<()> {
    if let Value::Object(emitter) = emitter
        && !options.is_undefined()
    {
        emitter.call(&face(instance).into(), &[options])?;
    }
    Ok(())
}

/// The instance that a value stands for, if it is one of this class.
#[must_use]
pub fn instance_behind<T: 'static>(value: &Value) -> Option<Instance<T>> {
    lent_instance(value).map(|it: LentInstance<'_, T>| (*it).clone())
}

/// An instance that a value stands for, without a count of its own.
pub struct LentInstance<'a, T>(ManuallyDrop<Instance<T>>, PhantomData<&'a Value>);

impl<T> Deref for LentInstance<'_, T> {
    type Target = Instance<T>;

    #[inline]
    fn deref(&self) -> &Instance<T> {
        &self.0
    }
}

/// The same as [`instance_behind`] for as long as the value stays.
#[must_use]
#[inline]
pub fn lent_instance<T: 'static>(value: &Value) -> Option<LentInstance<'_, T>> {
    let Slots::Instance(instance) = value.as_object()?.slots() else {
        return None;
    };
    if *instance.ty != TypeId::of::<T>() {
        return None;
    }
    // SAFETY: it is a `T`, and the value keeps it as long as this can be used.
    let instance = unsafe { Instance::without_count(Rc::as_ptr(&instance.behind).cast::<T>()) };
    Some(LentInstance(instance, PhantomData))
}

impl<T: 'static> Nullable<T> {
    /// The instance behind a value that the program declares to be one, `null` or `undefined`.
    ///
    /// # Errors
    ///
    /// If it is anything else.
    pub fn declared(value: &Value) -> Completion<Self> {
        match value {
            Value::Undefined => Ok(Self::UNDEFINED),
            Value::Null => Ok(Self::NULL),
            value => instance_behind(value)
                .map(Self::of)
                .ok_or_else(|| wrong_type(value, "class that is compiled to a struct")),
        }
    }
}

/// The instance that a value has to stand for, as `this` in a method that untyped code calls.
/// `is_own` says whether it is one of the method's class, as others can share its struct.
pub fn known_instance<T: Faced>(
    value: &Value,
    class: &str,
    is_own: impl Fn(&Instance<T>) -> bool,
) -> Completion<Instance<T>> {
    instance_behind(value)
        .filter(is_own)
        .ok_or_else(|| error::type_error(&format!("The value is not an instance of {class}")))
}

/// A struct for the objects that literals make, for which an object with the same properties can
/// get an instance.
pub trait Adopting: Faced {
    /// An instance whose fields have the values of an object's properties, which `own` finds.
    /// `None` if it lacks some. A value that isn't of the field's type is an error.
    fn adopt(own: &dyn Fn(&PropertyKey) -> Option<Value>) -> Completion<Option<Instance<Self>>>;
}

/// The instance that `this` stands for in a method of an object literal which untyped code calls.
///
/// That code may have copied the method to another object, as `{ ...object }` does. If that has the
/// properties of the literal, it becomes the face of an instance of its own.
pub fn method_receiver<T: Adopting>(value: &Value) -> Completion<Instance<T>> {
    match instance_behind(value) {
        Some(instance) => Ok(instance),
        None => adopted(value),
    }
}

#[cold]
fn adopted<T: Adopting>(value: &Value) -> Completion<Instance<T>> {
    let unknown = || {
        error::type_error(
            "The method is compiled for the objects of its literal, and this isn't like them",
        )
    };
    let object = value.as_object().ok_or_else(unknown)?;
    if !matches!(object.slots(), Slots::Ordinary) || !object.is_extensible()? {
        return Err(unknown());
    }
    let instance = T::adopt(&|key| object.own_plain(key))?.ok_or_else(unknown)?;
    let fields = instance.class().with(|class| class.fields.clone());
    let fields: Vec<_> = fields
        .into_iter()
        .filter(|key| object.own_plain(key).is_some())
        .collect();
    // Its properties can be in another order than the fields.
    object.become_face(
        Slots::Instance(FacedInstance::new(&instance, None)),
        &fields,
    );
    // The object may have other properties, or be a key somewhere.
    object.will_matter();
    Ok(instance)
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

/// Something that is or may be an instance with fields, whose properties a program can read by a
/// name that it calculates.
pub trait Named: Handed {
    /// The value of the field called `name`, unless it may not have that yet.
    fn named(&self, name: &JsString) -> Option<Value>;
}

impl<T: Faced + Standing> Named for Instance<T> {
    fn named(&self, name: &JsString) -> Option<Value> {
        if self.late().is_some() {
            return None;
        }
        let Units::Latin1(name) = name.units() else {
            return None;
        };
        T::position(self, name).map(|field| T::read(self, field))
    }
}

impl<T: Faced + Standing> Named for Nullable<T> {
    fn named(&self, name: &JsString) -> Option<Value> {
        self.object()?.named(name)
    }
}

/// `object[property]`, which only makes a face for the object if it has no such field.
pub fn get_named<T: Named>(object: &T, property: impl Operand) -> Completion {
    let found = property.text().and_then(|name| object.named(name));
    found.map_or_else(|| get_element(&object.handed(), property), Ok)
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

/// Fields that only hold `BigInt`s of some size.
macro_rules! fit_bigints {
    ($($kind:ty: $convert:ident),*) => {$(
        impl Fit for $kind {
            fn fit(value: &Value) -> Option<Self> {
                match value {
                    Value::BigInt(value) => value.large().$convert(),
                    _ => None,
                }
            }
        }
    )*};
}

fit_bigints!(i64: to_i64, u64: to_u64, i128: to_i128);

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

    use super::{Face, Faced, FacedClass, Standing, face, get_named, instance_behind};
    use crate::{
        Attributes, Completion, Header, Instance, JsString, Object, PropertyDescriptor, Value,
        ValueLink, error, get_v,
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

        fn position(&self, name: &[u8]) -> Option<usize> {
            match name {
                b"count" => Some(0),
                b"other" => Some(1),
                _ => None,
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

    impl Standing for Counter {
        fn object(this: &Instance<Self>) -> Object {
            face(this)
        }

        fn behind(value: &Value) -> Option<Instance<Self>> {
            instance_behind(value)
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
    fn fields_read_by_name_need_no_face() {
        let counter = counter();
        let named = |name: &str| get_named(&counter, &JsString::from(name)).unwrap();
        assert!(matches!(named("count"), Value::Number(_)));
        assert!(counter.face().get().is_none());
        assert!(matches!(named("missing"), Value::Undefined));

        let object = face(&counter);
        assert!(set(&object, "added", 2.0).unwrap());
        assert!(matches!(named("added"), Value::Number(_)));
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
