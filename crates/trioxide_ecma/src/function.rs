//! ECMAScript and built-in function objects (ECMA-262 §10.2-10.4).

use std::{
    cell::{Cell, RefCell},
    fmt,
    marker::PhantomData,
    mem::ManuallyDrop,
    ops::Deref,
    rc::Rc,
    sync::Arc,
};

use crate::{
    Attributes, Binding, Completion, JsString, Object, Property, PropertyKey, Throw, Value,
    builtins::{Slots, visit::Visitor},
    class::ClassFields,
    closure::Kept,
    environment::DerivedThis,
    error,
    face::FunctionBehind,
    heap,
    instance::Links,
    key,
    promise::{reject_promise, resolve_promise, turn, use_turn},
    realm::{self, Entered, Intrinsics, Place, intrinsics},
    site,
    site::Run,
    trace::{Trace, Tracer},
};

/// A call in progress: the arguments of `[[Call]]` or `[[Construct]]`.
#[derive(Debug)]
pub struct Call<'a> {
    /// The active function.
    pub function: &'a Object,
    /// The `this` value.
    pub this: &'a Value,
    /// The arguments.
    pub arguments: &'a [Value],
    /// `new.target`, for `[[Construct]]`.
    pub new_target: Option<&'a Object>,
    /// The active function, if it has no object.
    pub(crate) visitor: Option<&'a Visitor<'a>>,
}

impl<'a> Call<'a> {
    /// That of a getter.
    #[inline]
    pub(crate) const fn getter(function: &'a Object, this: &'a Value) -> Self {
        Self {
            function,
            this,
            arguments: &[],
            new_target: None,
            visitor: None,
        }
    }
}

impl Call<'_> {
    /// How many arguments there are: `arguments.length`.
    #[inline]
    pub fn argument_count(&self) -> f64 {
        crate::value::length_to_number(self.arguments.len())
    }

    /// The argument at `index`, or `undefined`.
    #[inline]
    pub fn argument(&self, index: usize) -> Value {
        self.arguments.get(index).cloned().unwrap_or_default()
    }

    /// The argument at `index` where it is, or `undefined`.
    #[inline]
    pub fn borrowed(&self, index: usize) -> &Value {
        const UNDEFINED: &Value = &Value::Undefined;
        self.arguments.get(index).unwrap_or(UNDEFINED)
    }

    /// The arguments from `index` on, for a rest parameter.
    pub fn rest(&self, index: usize) -> Value {
        crate::create_array_from_list(self.arguments.iter().skip(index).cloned()).into()
    }

    /// The same for one that needs no array.
    pub fn rest_slice(&self, index: usize) -> &[Value] {
        self.arguments.get(index..).unwrap_or_default()
    }

    /// The bindings the function captured, in the order it was created with.
    pub fn captures<const N: usize>(&self) -> &[Binding; N] {
        match self.function.slots() {
            _ if let Some(visitor) = self.visitor => visitor.captures.try_into().ok(),
            Slots::Function(function) => function.captured.bindings().try_into().ok(),
            _ => None,
        }
        .expect("compiled code knows what it captured")
    }

    /// The values the function captured, in the order it was created with.
    #[inline]
    pub fn values<const N: usize>(&self) -> &[Value; N] {
        match self.function.slots() {
            _ if let Some(visitor) = self.visitor => visitor.values.try_into().ok(),
            Slots::Function(function) => function.captured.values().try_into().ok(),
            _ => None,
        }
        .expect("compiled code knows what it captured")
    }

    /// The instances the function captured, in the order that [`captured`] got them.
    #[inline]
    pub fn instances<const N: usize>(&self) -> &[Kept; N] {
        match self.function.slots() {
            _ if let Some(visitor) = self.visitor => visitor.instances.try_into().ok(),
            Slots::Function(function) => function.captured.instances().try_into().ok(),
            _ => None,
        }
        .expect("compiled code knows what it captured")
    }

    /// The call with another `this`.
    #[must_use]
    pub fn with_this<'c>(&'c self, this: &'c Value) -> Call<'c> {
        Call { this, ..*self }
    }

    /// What a constructor returns that [made](make_or_assign) the object, now its `this`.
    #[inline]
    pub fn made(&self) -> Value {
        match self.new_target {
            Some(_) => self.this.clone(),
            None => Value::Undefined,
        }
    }

    /// A copy that outlives the call, for a body that can suspend.
    pub fn to_owned(&self) -> OwnedCall {
        OwnedCall {
            function: self.function.clone(),
            this: self.this.clone(),
            arguments: self.arguments.into(),
            new_target: self.new_target.cloned(),
        }
    }

    /// The value of `new.target`.
    pub fn new_target(&self) -> Value {
        self.new_target.into()
    }

    /// The function's `[[HomeObject]]`, which `super` starts from.
    pub fn home_object(&self) -> Value {
        home_object(self.function)
    }
}

/// The object that `super` in a function starts from.
pub(crate) fn home_object(function: &Object) -> Value {
    match function.slots() {
        Slots::Function(function) => function.home_object.borrow().as_ref().into(),
        _ => Value::Undefined,
    }
}

/// Arguments that stay the caller's: values where they are stored, side by side as a function
/// takes them, without counting other references to them.
#[derive(Debug)]
pub struct Lent<'v, const N: usize, T = Value> {
    values: [ManuallyDrop<T>; N],
    lender: PhantomData<&'v T>,
}

impl<'v, const N: usize, T> Lent<'v, N, T> {
    /// Lends these values.
    #[inline]
    pub fn new(values: [&'v T; N]) -> Self {
        Self {
            // SAFETY: nothing drops or changes the copies, and for as long as they are lent, the
            // originals stay where they are.
            values: values.map(|value| ManuallyDrop::new(unsafe { std::ptr::read(value) })),
            lender: PhantomData,
        }
    }
}

impl<const N: usize, T> Deref for Lent<'_, N, T> {
    type Target = [T];

    #[inline]
    fn deref(&self) -> &[T] {
        // SAFETY: `ManuallyDrop<T>` has the layout of `T`.
        unsafe { std::slice::from_raw_parts(self.values.as_ptr().cast(), N) }
    }
}

/// Lends the bindings that a [`Visitor`] captures.
#[inline]
pub fn lend_bindings<const N: usize>(bindings: [&Binding; N]) -> Lent<'_, N, Binding> {
    Lent::new(bindings)
}

/// Lends the values that a [`Visitor`] captures.
#[inline]
pub fn lend_values<const N: usize>(values: [&Value; N]) -> Lent<'_, N> {
    Lent::new(values)
}

/// A String as a value, without counting another reference to it.
#[derive(Debug)]
pub struct LentText<'v>(ManuallyDrop<Value>, PhantomData<&'v JsString>);

/// Lends a String for as long as it stays where it is.
#[inline]
pub fn lent(text: &JsString) -> LentText<'_> {
    // SAFETY: as in `Lent::new`.
    let text = unsafe { std::ptr::read(text) };
    LentText(ManuallyDrop::new(Value::String(text)), PhantomData)
}

impl LentText<'_> {
    /// `undefined`, which is what else an optional String can be.
    pub(crate) const UNDEFINED: Self = Self(ManuallyDrop::new(Value::Undefined), PhantomData);
}

impl Deref for LentText<'_> {
    type Target = Value;

    #[inline]
    fn deref(&self) -> &Value {
        &self.0
    }
}

/// A value that code only looks at and then drops.
///
/// Code for dropping any value is too large to be part of all code that does, so that is a call,
/// and the value has to be in memory for it. This asks first whether there is anything to do.
#[derive(Debug)]
pub struct Passing(ManuallyDrop<Value>);

/// Keeps a value for as long as code looks at it.
#[inline]
pub fn passing(value: Value) -> Passing {
    Passing(ManuallyDrop::new(value))
}

impl Deref for Passing {
    type Target = Value;

    #[inline]
    fn deref(&self) -> &Value {
        &self.0
    }
}

impl Drop for Passing {
    #[inline]
    fn drop(&mut self) {
        if matches!(
            *self.0,
            Value::Undefined | Value::Null | Value::Boolean(_) | Value::Number(_)
        ) {
            return;
        }
        // SAFETY: nothing uses the value after this.
        drop_counted(unsafe { ManuallyDrop::take(&mut self.0) });
    }
}

#[inline(never)]
fn drop_counted(value: Value) {
    drop(value);
}

/// A [`Call`] of a function whose body can suspend.
#[derive(Debug, Clone)]
pub struct OwnedCall {
    function: Object,
    this: Value,
    arguments: Box<[Value]>,
    new_target: Option<Object>,
}

impl OwnedCall {
    /// The call.
    pub fn borrow(&self) -> Call<'_> {
        Call {
            function: &self.function,
            this: &self.this,
            arguments: &self.arguments,
            new_target: self.new_target.as_ref(),
            visitor: None,
        }
    }

    pub(crate) fn report(&self, links: &mut Links<'_, '_>) {
        let tracer = links.tracer();
        self.function.trace(tracer);
        self.this.trace(tracer);
        self.arguments.trace(tracer);
        self.new_target.trace(tracer);
    }
}

/// A function's compiled code.
pub type Code = fn(&Call<'_>) -> Completion;

/// The kinds of ECMAScript function objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FunctionKind {
    // Calls tell the classes, the last ones, apart with one comparison.
    /// A `function`, which is also a constructor.
    Normal,
    /// A `function` in sloppy code.
    Sloppy,
    /// An arrow function, method or accessor.
    Method,
    /// An `async` function, arrow function or method.
    Async,
    /// A generator function or method.
    Generator,
    /// An async generator function or method.
    AsyncGenerator,
    /// A [`Normal`](Self::Normal) one that starts by assigning properties of `this`. `new` gives
    /// it `new.target` as `this`, and it returns the object, which it [makes](make_instance).
    Maker,
    /// The same for a class without `extends`.
    MakerClass,
    /// A class without `extends`.
    Class,
    /// A class with `extends`.
    DerivedClass,
}

impl FunctionKind {
    /// The kind that the program can tell apart.
    fn visible(self) -> Self {
        match self {
            Self::Maker => Self::Normal,
            Self::MakerClass => Self::Class,
            kind => kind,
        }
    }
}

enum Behaviour {
    Compiled(FunctionKind, Code),
    /// A built-in function; constructors handle `new_target` themselves.
    Builtin {
        code: Code,
        constructor: bool,
    },
    /// A built-in function the runtime makes with state.
    Closure(Box<dyn Fn(&Call<'_>) -> Completion>),
    /// One whose state other threads can have too.
    Shared(SharedCode),
    /// One that code which knows it calls without an object.
    Faced(FunctionBehind),
    /// One of the two functions that resolve and reject a promise.
    Settling {
        promise: Object,
        turn: u32,
        rejects: bool,
    },
    /// A function of a realm that isn't the thread's first.
    Elsewhere(Box<(Place, Behaviour)>),
}

impl Behaviour {
    /// That of a function made now.
    #[inline]
    fn here(self) -> Self {
        self.at(intrinsics().place())
    }

    #[inline]
    fn at(self, place: Option<Place>) -> Self {
        match place {
            None => self,
            Some(place) => Self::Elsewhere(Box::new((place, self))),
        }
    }

    /// What the function does in its own realm.
    fn own(&self) -> &Self {
        match self {
            Self::Elsewhere(elsewhere) => &elsewhere.1,
            own => own,
        }
    }

    /// `[[Realm]]`.
    fn realm(&self) -> &'static Intrinsics {
        match self {
            Self::Elsewhere(elsewhere) => elsewhere.0.get().expect("set up"),
            _ => realm::first(),
        }
    }
}

/// The code of a function that threads share.
#[derive(Clone)]
pub(crate) struct SharedCode(Arc<dyn Fn(&Call<'_>) -> Completion + Send + Sync>);

impl fmt::Debug for SharedCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedCode").finish_non_exhaustive()
    }
}

/// What a function captures: the bindings of variables, and the values of those that keep the one
/// they have when the function is made, of which instances are apart.
struct Captured<const N: usize, const M: usize, const K: usize> {
    bindings: [Binding; N],
    values: [Value; M],
    instances: [Kept; K],
}

/// What [`function_create`] can take as what a function captures.
pub trait Capturing {
    /// Puts it into the function with the rest of its slots.
    #[doc(hidden)]
    fn put_into(self, rest: Rest) -> FunctionSlots;

    /// Keeps it for a function without an object.
    #[doc(hidden)]
    fn keep(self) -> KeptCaptures;
}

/// What a function without an object captured.
#[doc(hidden)]
pub struct KeptCaptures(Box<dyn AnyCaptured>);

impl fmt::Debug for KeptCaptures {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeptCaptures").finish_non_exhaustive()
    }
}

/// The internal slots of a function that captures something.
#[doc(hidden)]
#[derive(Debug)]
pub struct FunctionSlots(Box<Function>);

/// Those that all functions have.
#[doc(hidden)]
pub struct Rest(Function<Captured<0, 0, 0>>);

impl fmt::Debug for Rest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl<const N: usize> Capturing for [&Binding; N] {
    #[inline]
    fn put_into(self, rest: Rest) -> FunctionSlots {
        captured(self, [], []).put_into(rest)
    }

    #[inline]
    fn keep(self) -> KeptCaptures {
        captured(self, [], []).keep()
    }
}

/// What a function captures, if that is only bindings. References to references to them become
/// references here.
#[inline]
pub fn bindings<const N: usize>(bindings: [&Binding; N]) -> [&Binding; N] {
    bindings
}

/// What [`captured`] returns.
#[derive(Debug)]
pub struct AllCaptured<'a, const N: usize, const M: usize, const K: usize> {
    bindings: [&'a Binding; N],
    values: [&'a Value; M],
    instances: [Kept; K],
}

/// What a function captures, if that includes values or instances.
#[inline]
pub fn captured<'a, const N: usize, const M: usize, const K: usize>(
    bindings: [&'a Binding; N],
    values: [&'a Value; M],
    instances: [Kept; K],
) -> AllCaptured<'a, N, M, K> {
    AllCaptured {
        bindings,
        values,
        instances,
    }
}

impl<const N: usize, const M: usize, const K: usize> AllCaptured<'_, N, M, K> {
    fn copy(self) -> Captured<N, M, K> {
        Captured {
            bindings: self.bindings.map(Binding::clone),
            values: self.values.map(Value::clone),
            instances: self.instances,
        }
    }
}

impl<const N: usize, const M: usize, const K: usize> Capturing for AllCaptured<'_, N, M, K> {
    fn put_into(self, Rest(rest): Rest) -> FunctionSlots {
        FunctionSlots(Box::new(Function {
            entry: rest.entry,
            behaviour: rest.behaviour,
            home_object: rest.home_object,
            class: rest.class,
            initial: rest.initial,
            #[cfg(feature = "source")]
            source: rest.source,
            captured: self.copy(),
        }))
    }

    fn keep(self) -> KeptCaptures {
        KeptCaptures(Box::new(self.copy()))
    }
}

/// Those of an interpreted function, which has as many as there are scopes around it.
#[cfg(feature = "interpret")]
impl Capturing for Box<[Binding]> {
    fn put_into(self, Rest(rest): Rest) -> FunctionSlots {
        FunctionSlots(Box::new(Function {
            entry: rest.entry,
            behaviour: rest.behaviour,
            home_object: rest.home_object,
            class: rest.class,
            initial: rest.initial,
            source: rest.source,
            captured: self,
        }))
    }

    fn keep(self) -> KeptCaptures {
        KeptCaptures(Box::new(self))
    }
}

#[cfg(feature = "interpret")]
impl AnyCaptured for Box<[Binding]> {
    fn bindings(&self) -> &[Binding] {
        self
    }

    fn values(&self) -> &[Value] {
        &[]
    }

    fn instances(&self) -> &[Kept] {
        &[]
    }
}

/// What a [`Visitor`] captures, once it needs an object.
struct CopiedCaptures {
    bindings: Box<[Binding]>,
    values: Box<[Value]>,
    instances: Box<[Kept]>,
}

impl Capturing for CopiedCaptures {
    fn put_into(self, Rest(rest): Rest) -> FunctionSlots {
        FunctionSlots(Box::new(Function {
            entry: rest.entry,
            behaviour: rest.behaviour,
            home_object: rest.home_object,
            class: rest.class,
            initial: rest.initial,
            #[cfg(feature = "source")]
            source: rest.source,
            captured: self,
        }))
    }

    fn keep(self) -> KeptCaptures {
        KeptCaptures(Box::new(self))
    }
}

impl AnyCaptured for CopiedCaptures {
    fn bindings(&self) -> &[Binding] {
        &self.bindings
    }

    fn values(&self) -> &[Value] {
        &self.values
    }

    fn instances(&self) -> &[Kept] {
        &self.instances
    }
}

/// [`Captured`] of any size.
pub(crate) trait AnyCaptured {
    fn bindings(&self) -> &[Binding];

    fn values(&self) -> &[Value];

    fn instances(&self) -> &[Kept];
}

impl<const N: usize, const M: usize, const K: usize> AnyCaptured for Captured<N, M, K> {
    #[inline]
    fn bindings(&self) -> &[Binding] {
        &self.bindings
    }

    #[inline]
    fn values(&self) -> &[Value] {
        &self.values
    }

    #[inline]
    fn instances(&self) -> &[Kept] {
        &self.instances
    }
}

/// A function's internal slots.
pub(crate) struct Function<C: ?Sized = dyn AnyCaptured> {
    /// Entry point for `[[Call]]` in the first realm, bypassing `Behaviour` dispatch for
    /// compiled functions and built-ins.
    entry: Code,
    behaviour: Behaviour,
    pub(crate) home_object: RefCell<Option<Object>>,
    /// `[[Fields]]` and `[[PrivateMethods]]`.
    pub(crate) class: RefCell<Option<Rc<ClassFields>>>,
    /// The name and length, until they become properties.
    initial: Cell<Option<(PropertyKey, u32)>>,
    /// `[[SourceText]]`, if the program keeps it.
    #[cfg(feature = "source")]
    source: Cell<Option<&'static str>>,
    /// In the same allocation, so that a closure takes no more.
    captured: C,
}

impl<C: ?Sized> fmt::Debug for Function<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Function").finish_non_exhaustive()
    }
}

impl Trace for Function {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        // What a `Behaviour::Closure` captured can't be looked into.
        match self.behaviour.own() {
            Behaviour::Settling { promise, .. } => promise.trace(tracer),
            Behaviour::Faced(behind) => behind.trace(tracer),
            _ => {}
        }
        self.captured.bindings().trace(tracer);
        self.captured.values().trace(tracer);
        for instance in self.captured.instances() {
            instance.trace(tracer);
        }
        tracer.cell(&self.home_object);
        tracer.cell(&self.class);
    }
}

/// A check that the stack has room for a call.
#[derive(Debug)]
pub struct Depth(());

impl Depth {
    /// Throws if calls are nested too deeply. This only compares an address, as every call that
    /// makes others pays for it.
    #[inline]
    pub fn enter() -> Completion<Self> {
        if heap::is_stack_full() && heap::has_no_room() {
            return Err(too_deep());
        }
        Ok(Self(()))
    }
}

#[cold]
pub(crate) fn too_deep() -> Throw {
    error::range_error("Maximum call stack size exceeded")
}

#[cfg(feature = "callers")]
use crate::callers::Activation;

/// What the `arguments` and the `caller` of functions are in programs where calls change them. V8 says
/// that they aren't configurable, but the value of such a property can't change (ECMA-262 §6.1.7.3).
pub(crate) const CHANGING: Attributes = Attributes::CONFIGURABLE;

/// The `name` of a function that is under `key`.
fn initial_name(key: &PropertyKey) -> JsString {
    match key {
        PropertyKey::Symbol(symbol) => symbol
            .description()
            .map_or_else(JsString::empty, |text| JsString::from(format!("[{text}]"))),
        key => key.to_js_string(),
    }
}

const fn entry_of(behaviour: &Behaviour) -> Code {
    match behaviour {
        Behaviour::Compiled(
            FunctionKind::Normal
            | FunctionKind::Sloppy
            | FunctionKind::Method
            | FunctionKind::Async
            | FunctionKind::Generator
            | FunctionKind::AsyncGenerator
            | FunctionKind::Maker,
            code,
        )
        | Behaviour::Builtin { code, .. } => *code,
        Behaviour::Compiled(
            FunctionKind::Class | FunctionKind::DerivedClass | FunctionKind::MakerClass,
            _,
        )
        | Behaviour::Closure(_)
        | Behaviour::Shared(_)
        | Behaviour::Faced(_)
        | Behaviour::Settling { .. }
        | Behaviour::Elsewhere(_) => call_other,
    }
}

#[inline(never)]
fn call_other(call: &Call<'_>) -> Completion {
    let Slots::Function(function) = call.function.slots() else {
        unreachable!("`Function::entry` is only called on a function object");
    };
    function.run_other(&function.behaviour, call)
}

impl Function<Captured<0, 0, 0>> {
    /// One that captures nothing.
    const fn new(behaviour: Behaviour, name: PropertyKey, length: u32) -> Self {
        Self {
            entry: entry_of(&behaviour),
            behaviour,
            home_object: RefCell::new(None),
            class: RefCell::new(None),
            initial: Cell::new(Some((name, length))),
            #[cfg(feature = "source")]
            source: Cell::new(None),
            captured: Captured {
                bindings: [],
                values: [],
                instances: [],
            },
        }
    }
}

impl Function {
    pub(crate) fn kind(&self) -> Option<FunctionKind> {
        match self.behaviour.own() {
            Behaviour::Compiled(kind, _) => Some(kind.visible()),
            Behaviour::Faced(behind) => Some(behind.kind),
            _ => None,
        }
    }

    /// What the object stands for, if that is a function which code calls without an object.
    #[inline]
    pub(crate) fn behind(&self) -> Option<&FunctionBehind> {
        match self.behaviour.own() {
            Behaviour::Faced(behind) => Some(behind),
            _ => None,
        }
    }

    pub(crate) fn is_constructor(&self) -> bool {
        match self.behaviour.own() {
            Behaviour::Compiled(kind, _) => matches!(
                kind,
                FunctionKind::Normal
                    | FunctionKind::Sloppy
                    | FunctionKind::Class
                    | FunctionKind::DerivedClass
                    | FunctionKind::Maker
                    | FunctionKind::MakerClass
            ),
            Behaviour::Faced(behind) => behind.kind == FunctionKind::Normal,
            Behaviour::Builtin { constructor, .. } => *constructor,
            Behaviour::Closure(_)
            | Behaviour::Shared(_)
            | Behaviour::Settling { .. }
            | Behaviour::Elsewhere(_) => false,
        }
    }

    /// The function's `name` and `length`, if nothing looked at its properties yet.
    pub(crate) fn first_name_and_length(&self) -> Option<(JsString, u32)> {
        let initial = self.initial.take()?;
        let found = (initial_name(&initial.0), initial.1);
        self.initial.set(Some(initial));
        Some(found)
    }

    /// `SetFunctionLength`, `SetFunctionName` and `MakeConstructor`.
    pub(crate) fn materialize(&self, object: &Object) {
        let Some((name, length)) = self.initial.take() else {
            return;
        };
        let is_elsewhere = matches!(self.behaviour, Behaviour::Elsewhere(_));
        let _entered = is_elsewhere.then(|| Entered::new(self.behaviour.realm()));
        object.define_length_and_name(length, initial_name(&name));
        let define = |key, value, attributes| {
            object.define_on_map(&key, Property::data(value, attributes));
        };
        let writable = Attributes {
            writable: true,
            ..Attributes::NONE
        };
        match self.kind() {
            Some(kind @ (FunctionKind::Normal | FunctionKind::Sloppy)) => {
                if kind == FunctionKind::Sloppy {
                    // As in V8, though what they are during a call isn't known without the feature.
                    let attributes = if cfg!(feature = "callers") {
                        CHANGING
                    } else {
                        Attributes::NONE
                    };
                    define(key!("arguments"), Value::Null, attributes);
                    define(key!("caller"), Value::Null, attributes);
                }
                let prototype = Object::new();
                prototype.define(key!("constructor"), object.into(), Attributes::HIDDEN);
                define(key!("prototype"), prototype.into(), writable);
            }
            Some(kind @ (FunctionKind::Generator | FunctionKind::AsyncGenerator)) => {
                let parent = if kind == FunctionKind::Generator {
                    &intrinsics().generator_prototype
                } else {
                    &intrinsics().async_generator_prototype
                };
                let prototype = Object::create(Some(parent.clone()));
                define(key!("prototype"), prototype.into(), writable);
            }
            _ => {}
        }
    }

    #[inline]
    pub(crate) fn call(&self, call: &Call<'_>) -> Completion {
        if heap::is_stack_full() {
            return self.call_from_elsewhere(
                call,
                #[cfg(feature = "callers")]
                true,
            );
        }
        #[cfg(feature = "callers")]
        let _activation = Activation::enter(call);
        (self.entry)(call)
    }

    /// The code of a built-in function, if nothing else is needed to call it.
    #[inline]
    pub(crate) fn builtin_code(&self) -> Option<Code> {
        match self.behaviour {
            Behaviour::Builtin { code, .. }
                if !cfg!(feature = "callers") && !heap::is_stack_full() =>
            {
                Some(code)
            }
            _ => None,
        }
    }

    /// Calls the function while a function of another realm than the first runs, or throws
    /// because the stack is full.
    #[cold]
    fn call_from_elsewhere(
        &self,
        call: &Call<'_>,
        #[cfg(feature = "callers")] enter_activation: bool,
    ) -> Completion {
        let _depth = Depth::enter()?;
        let _entered = Entered::new(self.behaviour.realm());
        #[cfg(feature = "callers")]
        let _activation = enter_activation.then(|| Activation::enter(call));
        self.run_in_realm(self.behaviour.own(), call)
    }

    /// Calls a function inside its own realm after entering it; never dispatches via `self.entry`
    /// so `Behaviour::Elsewhere` cannot recurse.
    #[inline]
    fn run_in_realm(&self, behaviour: &Behaviour, call: &Call<'_>) -> Completion {
        match behaviour {
            Behaviour::Compiled(
                FunctionKind::Normal
                | FunctionKind::Sloppy
                | FunctionKind::Method
                | FunctionKind::Async
                | FunctionKind::Generator
                | FunctionKind::AsyncGenerator
                | FunctionKind::Maker,
                code,
            )
            | Behaviour::Builtin { code, .. } => code(call),
            _ => self.run_other(behaviour, call),
        }
    }

    /// The same for what isn't a function of the program. This is apart so that calls of those
    /// save no registers for it.
    #[inline(never)]
    fn run_other(&self, behaviour: &Behaviour, call: &Call<'_>) -> Completion {
        match behaviour {
            Behaviour::Compiled(
                FunctionKind::Class | FunctionKind::DerivedClass | FunctionKind::MakerClass,
                _,
            ) => Err(error::type_error(&format!(
                "Class constructor {} cannot be invoked without 'new'",
                function_name(call.function)
            ))),
            Behaviour::Compiled(_, code) | Behaviour::Builtin { code, .. } => code(call),
            Behaviour::Closure(code) => code(call),
            Behaviour::Shared(code) => (code.0)(call),
            Behaviour::Faced(behind) => behind.call(call),
            Behaviour::Settling {
                promise,
                turn,
                rejects,
            } => {
                if use_turn(promise, *turn) {
                    let settle = if *rejects {
                        reject_promise
                    } else {
                        resolve_promise
                    };
                    settle(promise, call.argument(0));
                }
                Ok(Value::Undefined)
            }
            Behaviour::Elsewhere(_) => self.call_from_elsewhere(
                call,
                #[cfg(feature = "callers")]
                false,
            ),
        }
    }

    pub(crate) fn construct(
        &self,
        function: &Object,
        arguments: &[Value],
        new_target: &Object,
    ) -> Completion<Object> {
        if heap::is_stack_full() {
            return self.construct_from_elsewhere(function, arguments, new_target);
        }
        let result = self.run_constructor(&self.behaviour, function, arguments, new_target);
        result?.map_err(wrong_result)
    }

    /// [`call_from_elsewhere`](Self::call_from_elsewhere) for `[[Construct]]`.
    #[cold]
    fn construct_from_elsewhere(
        &self,
        function: &Object,
        arguments: &[Value],
        new_target: &Object,
    ) -> Completion<Object> {
        let _depth = Depth::enter()?;
        let entered = Entered::new(self.behaviour.realm());
        let result = self.run_constructor(self.behaviour.own(), function, arguments, new_target);
        drop(entered);
        // These errors are those of the realm that made the call.
        result?.map_err(wrong_result)
    }

    /// The object, or what a derived class's constructor returned instead.
    fn run_constructor(
        &self,
        behaviour: &Behaviour,
        function: &Object,
        arguments: &[Value],
        new_target: &Object,
    ) -> Completion<Result<Object, Value>> {
        let code_behind: Code = |call| match call.function.slots() {
            Slots::Function(it) => it.behind().map_or(Ok(Value::Undefined), |it| it.call(call)),
            _ => Ok(Value::Undefined),
        };
        let (this, code) = match behaviour {
            Behaviour::Faced(_) => {
                let prototype =
                    get_prototype_from_constructor(new_target, &intrinsics().object_prototype)?;
                (Object::create(Some(prototype)).into(), &code_behind)
            }
            Behaviour::Compiled(
                kind @ (FunctionKind::Normal | FunctionKind::Sloppy | FunctionKind::Class),
                code,
            ) => {
                let prototype =
                    get_prototype_from_constructor(new_target, &intrinsics().object_prototype)?;
                let object = if *kind == FunctionKind::Class {
                    crate::class::create_instance(prototype, function)?
                } else {
                    Object::create(Some(prototype))
                };
                (Value::Object(object), code)
            }
            Behaviour::Compiled(FunctionKind::Maker | FunctionKind::MakerClass, code) => {
                (Value::Object(new_target.clone()), code)
            }
            // The compiled constructor binds `this` when `super(…)` returns, and returns it.
            Behaviour::Compiled(_, code) | Behaviour::Builtin { code, .. } => {
                (Value::Undefined, code)
            }
            Behaviour::Elsewhere(_) => {
                return self
                    .construct_from_elsewhere(function, arguments, new_target)
                    .map(Ok);
            }
            Behaviour::Closure(_) | Behaviour::Shared(_) | Behaviour::Settling { .. } => {
                return Err(error::type_error("not a constructor"));
            }
        };
        let call = Call {
            function,
            this: &this,
            arguments,
            new_target: Some(new_target),
            visitor: None,
        };
        #[cfg(feature = "callers")]
        let _activation = Activation::enter(&call);
        let result = code(&call)?;
        Ok(match (result, this) {
            (Value::Object(object), _) | (_, Value::Object(object)) => Ok(object),
            (other, _) => Err(other),
        })
    }
}

/// `new` of a function that makes the object itself, which needs nothing before or after.
#[inline]
pub(crate) fn make(constructor: &Value, arguments: &[Value]) -> Option<Completion> {
    let Value::Object(function) = constructor else {
        return None;
    };
    let Slots::Function(slots) = function.slots() else {
        return None;
    };
    let Behaviour::Compiled(FunctionKind::Maker | FunctionKind::MakerClass, code) =
        &slots.behaviour
    else {
        return None;
    };
    if heap::is_stack_full() {
        return None;
    }
    let call = Call {
        function,
        this: constructor,
        arguments,
        new_target: Some(function),
        visitor: None,
    };
    #[cfg(feature = "callers")]
    let _activation = Activation::enter(&call);
    Some(code(&call))
}

/// The error for a derived class's constructor that returned this and has no `this`.
#[cold]
fn wrong_result(result: Value) -> Throw {
    let this = Binding::uninitialized();
    match derived_constructor_result(result, &this) {
        Err(throw) => throw,
        Ok(_) => unreachable!("neither is an object"),
    }
}

/// What a derived class's constructor returns: `result` if it is an object, else `this`.
pub fn derived_constructor_result(result: Value, this: &impl DerivedThis) -> Completion {
    match result {
        Value::Object(_) => Ok(result),
        Value::Undefined => this.this_value(),
        _ => Err(error::type_error(
            "Derived constructors may only return object or undefined",
        )),
    }
}

/// `OrdinaryFunctionCreate`, with `SetFunctionName`: a function whose `code` can use what is in
/// `captures`.
pub fn function_create(
    kind: FunctionKind,
    name: &PropertyKey,
    length: u32,
    captures: impl Capturing,
    code: Code,
) -> Object {
    let rest = Function::new(Behaviour::Compiled(kind, code), name.clone(), length);
    compiled_function(kind, captures.put_into(Rest(rest)))
}

/// A function that a method of promises gets, which needs no object if that is the language's own.
#[derive(Debug)]
pub struct Later<C> {
    kind: FunctionKind,
    name: PropertyKey,
    length: u32,
    captures: C,
    code: Code,
}

/// The same as [`function_create`] for a [`Later`].
#[inline]
pub fn later<C: Capturing>(
    kind: FunctionKind,
    name: &PropertyKey,
    length: u32,
    captures: C,
    code: Code,
) -> Later<C> {
    Later {
        kind,
        name: name.clone(),
        length,
        captures,
        code,
    }
}

impl<C: Capturing> Later<C> {
    /// The function with an object.
    pub(crate) fn object(self) -> Object {
        function_create(self.kind, &self.name, self.length, self.captures, self.code)
    }

    /// The function without one.
    pub(crate) fn job(self) -> JobCode {
        JobCode {
            captures: self.captures.keep(),
            code: self.code,
        }
    }
}

/// A function without an object that a job calls.
#[derive(Debug)]
pub(crate) struct JobCode {
    captures: KeptCaptures,
    code: Code,
}

impl JobCode {
    pub(crate) fn call(&self, arguments: &[Value]) -> Completion {
        let _depth = Depth::enter()?;
        let captures = &*self.captures.0;
        (self.code)(&Call {
            // Code that needs its function has an object.
            function: &intrinsics().function_prototype,
            this: &Value::Undefined,
            arguments,
            new_target: None,
            visitor: Some(&Visitor {
                kind: FunctionKind::Method,
                name: &key!(""),
                length: 0,
                captures: captures.bindings(),
                values: captures.values(),
                instances: captures.instances(),
            }),
        })
    }
}

impl Trace for JobCode {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        let captures = &*self.captures.0;
        captures.bindings().trace(tracer);
        captures.values().trace(tracer);
        for instance in captures.instances() {
            instance.trace(tracer);
        }
    }
}

/// [`function_create`] for a function that turned out to need its object.
#[cold]
pub(crate) fn function_for(visitor: &Visitor<'_>, code: Code) -> Object {
    let captures = CopiedCaptures {
        bindings: visitor.captures.into(),
        values: visitor.values.into(),
        instances: visitor.instances.into(),
    };
    function_create(visitor.kind, visitor.name, visitor.length, captures, code)
}

/// [`function_create`] in the realm that runs, for code that others than the program's can run in.
pub(crate) fn function_create_here(
    kind: FunctionKind,
    name: &PropertyKey,
    length: u32,
    captures: impl Capturing,
    code: Code,
) -> Object {
    let behaviour = Behaviour::Compiled(kind, code).here();
    let rest = Function::new(behaviour, name.clone(), length);
    compiled_function(kind, captures.put_into(Rest(rest)))
}

fn compiled_function(kind: FunctionKind, FunctionSlots(function): FunctionSlots) -> Object {
    let intrinsics = intrinsics();
    let prototype = match kind {
        FunctionKind::Async => &intrinsics.async_function_prototype,
        FunctionKind::Generator => &intrinsics.generator_function_prototype,
        FunctionKind::AsyncGenerator => &intrinsics.async_generator_function_prototype,
        _ => &intrinsics.function_prototype,
    };
    Object::with_slots(Some(prototype.clone()), Slots::Function(function))
}

/// The object of a function that code which knows it calls without one.
pub(crate) fn function_behind(behind: FunctionBehind, name: PropertyKey, length: u32) -> Object {
    let prototype = match behind.kind {
        FunctionKind::Async => &intrinsics().async_function_prototype,
        _ => &intrinsics().function_prototype,
    };
    let prototype = prototype.clone();
    let function = Function::new(Behaviour::Faced(behind), name, length);
    Object::with_slots(Some(prototype), Slots::Function(Box::new(function)))
}

/// Gives a function that was just made its `[[SourceText]]`.
#[cfg(feature = "source")]
pub fn with_source(function: Object, source: &'static str) -> Object {
    if let Slots::Function(slots) = function.slots() {
        slots.source.set(Some(source));
    }
    function
}

/// `CreateBuiltinFunction`.
pub(crate) fn builtin(name: impl Into<PropertyKey>, length: u32, code: Code) -> Object {
    let behaviour = Behaviour::Builtin {
        code,
        constructor: false,
    };
    Object::with_slots(
        Some(intrinsics().function_prototype.clone()),
        Slots::Function(Box::new(Function::new(
            behaviour.here(),
            name.into(),
            length,
        ))),
    )
}

/// `CreateBuiltinFunction`, for the functions of a host.
pub fn native_function(name: &str, code: Code) -> Value {
    builtin(name, 0, code).into()
}

/// `CreateBuiltinFunction`, for a function of a host that keeps state.
pub fn native_closure(name: &str, code: impl Fn(&Call<'_>) -> Completion + 'static) -> Value {
    named_closure(name, 0, code).into()
}

/// `CreateBuiltinFunction`, for a function of a host whose state it shares with the copies of it that
/// other threads get.
pub fn shared_closure(code: impl Fn(&Call<'_>) -> Completion + Send + Sync + 'static) -> Value {
    SharedCode(Arc::new(code)).into_function().into()
}

impl SharedCode {
    /// The code of a function that [`shared_closure`] made.
    pub(crate) fn of(function: &Function) -> Option<Self> {
        match function.behaviour.own() {
            Behaviour::Shared(code) => Some(code.clone()),
            _ => None,
        }
    }

    pub(crate) fn into_function(self) -> Object {
        let function = Function::new(Behaviour::Shared(self).here(), key!(""), 0);
        Object::with_slots(
            Some(intrinsics().function_prototype.clone()),
            Slots::Function(Box::new(function)),
        )
    }
}

/// `CreateBuiltinFunction`, for a constructor.
pub(crate) fn builtin_constructor(name: &str, length: u32, code: Code) -> Object {
    let behaviour = Behaviour::Builtin {
        code,
        constructor: true,
    };
    Object::with_slots(
        Some(intrinsics().function_prototype.clone()),
        Slots::Function(Box::new(Function::new(
            behaviour.here(),
            name.into(),
            length,
        ))),
    )
}

/// `CreateBuiltinFunction`, for an abstract closure.
pub(crate) fn closure(length: u32, code: impl Fn(&Call<'_>) -> Completion + 'static) -> Object {
    named_closure(key!(""), length, code)
}

/// `CreateResolvingFunctions`: the functions that resolve and reject `promise`, of which only the
/// first call counts.
pub(crate) fn create_resolving_functions(promise: &Object) -> (Object, Object) {
    let resolve = create_resolving_function(promise, false);
    (resolve, create_resolving_function(promise, true))
}

/// One of the two.
pub(crate) fn create_resolving_function(promise: &Object, rejects: bool) -> Object {
    let behaviour = Behaviour::Settling {
        promise: promise.clone(),
        turn: turn(promise),
        rejects,
    };
    Object::with_slots(
        Some(intrinsics().function_prototype.clone()),
        Slots::Function(Box::new(Function::new(behaviour.here(), key!(""), 1))),
    )
}

/// `CreateBuiltinFunction`, for an abstract closure with a name.
pub(crate) fn named_closure(
    name: impl Into<PropertyKey>,
    length: u32,
    code: impl Fn(&Call<'_>) -> Completion + 'static,
) -> Object {
    let behaviour = Behaviour::Closure(Box::new(code));
    Object::with_slots(
        Some(intrinsics().function_prototype.clone()),
        Slots::Function(Box::new(Function::new(
            behaviour.here(),
            name.into(),
            length,
        ))),
    )
}

/// `%Function.prototype%`, a function itself.
pub(crate) fn function_prototype(object_prototype: Object, place: Option<Place>) -> Object {
    let behaviour = Behaviour::Builtin {
        code: |_| Ok(Value::Undefined),
        constructor: false,
    };
    Object::with_slots(
        Some(object_prototype),
        Slots::Function(Box::new(Function::new(behaviour.at(place), "".into(), 0))),
    )
}

/// What a compiled function captured.
#[cfg(feature = "interpret")]
pub(crate) fn captures_of(function: &Object) -> Option<&[Binding]> {
    match function.slots() {
        Slots::Function(function) if function.kind().is_some() => {
            Some(function.captured.bindings())
        }
        _ => None,
    }
}

/// `MakeMethod`: gives a function the object `super` starts from.
pub fn make_method(function: &Object, home_object: &Object) {
    if let Slots::Function(slots) = function.slots() {
        function.will_hold(&home_object.into());
        *slots.home_object.borrow_mut() = Some(home_object.clone());
    }
}

/// A bound function's internal slots.
pub(crate) struct BoundFunction {
    pub(crate) target: Object,
    pub(crate) this: Value,
    pub(crate) arguments: Box<[Value]>,
    /// The target's name and the own length, until they become properties.
    pub(crate) initial: Cell<Option<(JsString, f64)>>,
}

impl fmt::Debug for BoundFunction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoundFunction").finish_non_exhaustive()
    }
}

impl BoundFunction {
    /// `SetFunctionLength` and `SetFunctionName`.
    pub(crate) fn materialize(&self, object: &Object) {
        let Some((name, length)) = self.initial.take() else {
            return;
        };
        object.define_length_and_name(length, JsString::from(format!("bound {name}")));
    }
}

impl Trace for BoundFunction {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        self.target.trace(tracer);
        self.this.trace(tracer);
        self.arguments.trace(tracer);
    }
}

/// `GetPrototypeFromConstructor`.
pub(crate) fn get_prototype_from_constructor(
    constructor: &Object,
    default: &Object,
) -> Completion<Object> {
    if let Slots::Function(function) = constructor.slots()
        && let Behaviour::Compiled(
            FunctionKind::Class | FunctionKind::DerivedClass | FunctionKind::MakerClass,
            _,
        ) = function.behaviour
        && let Some(prototype) = &*function.home_object.borrow()
    {
        // A class's `prototype` can't be changed.
        return Ok(prototype.clone());
    }
    Ok(match constructor.read(site!("prototype"))? {
        Value::Object(prototype) => prototype,
        _ => default_prototype(constructor, default)?,
    })
}

/// What `new` of a class of [`FunctionKind::MakerClass`] gives: an object with the properties that
/// the assignments of `run` give it. `new_target` is what the constructor gets as `this`.
#[inline]
pub fn make_instance<const N: usize>(
    new_target: &Value,
    run: &'static Run<N>,
    values: [Value; N],
) -> Completion {
    let Value::Object(new_target) = new_target else {
        unreachable!("`new` gives a constructor its target");
    };
    let prototype = get_prototype_from_constructor(new_target, &intrinsics().object_prototype)?;
    Object::made(prototype, run, values).map(Value::Object)
}

/// The same for a `function` of [`FunctionKind::Maker`], which can also be called without `new`.
#[inline]
pub fn make_or_assign<const N: usize>(
    call: &Call<'_>,
    run: &'static Run<N>,
    values: [Value; N],
) -> Completion {
    if call.new_target.is_some() {
        return make_instance(call.this, run, values);
    }
    crate::put_values_at(call.this, run, values)?;
    Ok(Value::Undefined)
}

/// The same for one that goes on with the object, or with the `this` it was called with.
#[inline]
pub fn make_or_start<const N: usize>(
    call: &Call<'_>,
    run: &'static Run<N>,
    values: [Value; N],
) -> Completion {
    if call.new_target.is_some() {
        return make_instance(call.this, run, values);
    }
    crate::put_values_at(call.this, run, values)?;
    Ok(call.this.clone())
}

/// The prototype that `constructor`'s own realm has in the place of `default`.
#[cold]
fn default_prototype(constructor: &Object, default: &Object) -> Completion<Object> {
    let realm = function_realm(constructor)?;
    Ok(if std::ptr::eq(realm, intrinsics()) {
        default.clone()
    } else {
        realm.counterpart(default)
    })
}

/// `GetFunctionRealm`.
pub(crate) fn function_realm(object: &Object) -> Completion<&'static Intrinsics> {
    match object.slots() {
        Slots::Function(function) => Ok(function.behaviour.realm()),
        Slots::BoundFunction(function) => function_realm(&function.target),
        Slots::Proxy(proxy) => match proxy.target() {
            Some(target) => function_realm(&target),
            None => Err(error::type_error(
                "Cannot perform 'get' on a proxy that has been revoked",
            )),
        },
        _ => Ok(intrinsics()),
    }
}

/// The function's own `name`, for messages.
pub(crate) fn function_name(function: &Object) -> String {
    match function.get_own_property(&key!("name")) {
        Ok(Some(Property {
            value: crate::PropertyValue::Data(Value::String(name)),
            ..
        })) => name.to_string(),
        _ => String::new(),
    }
}

/// `Function.prototype.toString`. The source text is only available
/// (`HostHasSourceTextAvailable`) in programs that seem to ask for it.
pub(crate) fn function_to_string(function: &Object) -> JsString {
    #[cfg(feature = "interpret")]
    if let Some(source) = crate::interpret::source_of(function) {
        return source;
    }
    #[cfg(feature = "source")]
    {
        if let Slots::Function(slots) = function.slots()
            && let Some(source) = slots.source.get()
        {
            return source.into();
        }
    }
    let name = function_name(function);
    let name = if is_native_name(&name) { &name } else { "" };
    format!("function {name}() {{ [native code] }}").into()
}

/// Whether `NativeFunction` allows a name: `get size` and `[Symbol.iterator]`, but not `#field`.
fn is_native_name(name: &str) -> bool {
    let accessed = ["get ", "set "].iter().find_map(|it| name.strip_prefix(it));
    let name = accessed.unwrap_or(name);
    let symbol = name.strip_prefix("[Symbol.");
    let name = symbol.and_then(|it| it.strip_suffix(']')).unwrap_or(name);
    let is_part = |it: char| it.is_alphanumeric() || matches!(it, '_' | '$');
    name.chars().all(is_part) && !name.starts_with(|it: char| it.is_numeric())
}

/// `%ThrowTypeError%`'s internal slots.
pub(crate) fn throw_type_error(place: Option<Place>) -> Slots {
    let behaviour = Behaviour::Builtin {
        code: |_| {
            Err(error::type_error(
                "'caller', 'callee', and 'arguments' properties may not be accessed on strict mode functions or the arguments objects for calls to them",
            ))
        },
        constructor: false,
    };
    Slots::Function(Box::new(Function::new(behaviour.at(place), "".into(), 0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::realm::Realm;

    #[expect(clippy::unnecessary_wraps, reason = "matches Code signature")]
    fn echo(call: &Call<'_>) -> Completion {
        Ok(call.argument(0))
    }

    #[test]
    fn entry_dispatches_compiled_and_builtin_directly() {
        let compiled = function_create(FunctionKind::Normal, &"f".into(), 1, [], echo);
        let built_in = builtin("b", 1, echo);
        let class = function_create(FunctionKind::Class, &"C".into(), 0, [], echo);

        for object in [&compiled, &built_in] {
            let Slots::Function(slots) = object.slots() else {
                unreachable!("expected function");
            };
            assert!(std::ptr::fn_addr_eq(slots.entry, echo as Code));
            let result = object.call(&Value::Undefined, &[Value::from(7)]).unwrap();
            assert!(crate::is_strictly_equal(&result, 7.0));
        }

        let Slots::Function(class_slots) = class.slots() else {
            unreachable!("expected function");
        };
        assert!(std::ptr::fn_addr_eq(class_slots.entry, call_other as Code));
        assert!(class.call(&Value::Undefined, &[]).is_err());
    }

    #[test]
    fn elsewhere_builtin_and_compiled_do_not_recurse() {
        heap::set_stack_start();
        let other = Realm::new();
        let (other_builtin, other_compiled) = other.run(|| {
            let other_builtin = builtin("ob", 0, |_| Ok(intrinsics().is_first().into()));
            let other_compiled =
                function_create_here(FunctionKind::Method, &"oc".into(), 0, [], |_| {
                    Ok(intrinsics().is_first().into())
                });
            (other_builtin, other_compiled)
        });

        for object in [&other_builtin, &other_compiled] {
            let Slots::Function(slots) = object.slots() else {
                unreachable!("expected function");
            };
            assert!(std::ptr::fn_addr_eq(slots.entry, call_other as Code));
            let result = object.call(&Value::Undefined, &[]).unwrap();
            assert!(crate::is_strictly_equal(&result, false));
        }
    }
}
