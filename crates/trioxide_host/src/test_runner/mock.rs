//! Functions, methods and properties that note how they are used, after
//! `lib/internal/test_runner/mock` of Node's. Modules can't be mocked: a compiled program has them
//! built in.

use std::{
    cell::{OnceCell, RefCell},
    collections::BTreeMap,
    rc::Rc,
};

use trioxide_ecma::{
    self as js, Attributes, Call, Code, Completion, FunctionKind, Object, Property,
    PropertyDescriptor, PropertyKey, Value,
};

use super::stream::plain;
use crate::{
    access::{call, get},
    common::{get, illegal_constructor, is_function, is_object},
    errors::{
        MAX_SAFE_INTEGER, check_boolean, check_function, check_integer, check_object, invalid_type,
        invalid_value,
    },
    optional,
};

/// What is used instead for one call or access, by its index.
type Once = RefCell<BTreeMap<u64, Value>>;

fn check_key(value: &Value, name: &str) -> Completion<PropertyKey> {
    match value {
        Value::String(_) | Value::Symbol(_) => js::to_property_key(value),
        _ => Err(invalid_type(name, "one of type string or symbol", value)),
    }
}

/// The option `times`, which is how many calls are mocked.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it was checked"
)]
fn times_of(options: &Value) -> Completion<Option<usize>> {
    match get!(options, "times") {
        Value::Undefined => Ok(None),
        Value::Number(times) if times.get() == f64::INFINITY => Ok(None),
        times => {
            let times = check_integer(&times, "options.times", 1.0, MAX_SAFE_INTEGER)?;
            Ok(Some(times as usize))
        }
    }
}

/// The index of a call or access that is given, or the next one.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "it was checked"
)]
fn index_of(value: &Value, name: &str, next: usize) -> Completion<u64> {
    if value.is_nullish() {
        return Ok(next as u64);
    }
    Ok(check_integer(value, name, next as f64, MAX_SAFE_INTEGER)? as u64)
}

/// `new Error()`, whose stack tells where something was used.
fn stack_error() -> Completion {
    js::evaluate_new(&js::host_global_at(js::site!("Error"))?, &[], "Error")
}

/// What a mock replaced.
enum Original {
    Function(Value),
    /// The object, the name and the property that it had.
    Method(Object, PropertyKey, Property),
}

/// `mock` of a function that is mocked.
struct FunctionContext {
    calls: RefCell<Vec<Value>>,
    once: Once,
    implementation: RefCell<Value>,
    original: Original,
    /// How many calls are mocked, if not all.
    times: Option<usize>,
}

impl FunctionContext {
    /// What the mock stands for in the call that starts.
    fn next(&self) -> Completion {
        let index = self.calls.borrow().len();
        let once = self.once.borrow_mut().remove(&(index as u64));
        let implementation = once.unwrap_or_else(|| self.implementation.borrow().clone());
        if Some(index + 1) == self.times {
            self.restore()?;
        }
        Ok(implementation)
    }

    fn restore(&self) -> Completion<()> {
        match &self.original {
            Original::Function(own) => {
                self.implementation.replace(own.clone());
            }
            Original::Method(object, name, property) if !name.is_symbol() => {
                js::define_property_or_throw(object, name, property.clone().into())?;
            }
            // Node only restores methods that have a string for a name.
            Original::Method(..) => {
                self.implementation.replace(Value::Undefined);
            }
        }
        Ok(())
    }
}

/// `mock` of a property that is mocked.
struct PropertyContext {
    object: Object,
    name: PropertyKey,
    shown_name: Value,
    value: RefCell<Value>,
    original: Value,
    property: Property,
    accesses: RefCell<Vec<Value>>,
    once: Once,
}

impl PropertyContext {
    fn access(&self, kind: &str, value: Value) -> Completion {
        let index = self.accesses.borrow().len() as u64;
        let once = self.once.borrow_mut().remove(&index);
        let value = once.unwrap_or(value);
        let access = plain([
            ("type", kind.into()),
            ("value", value.clone()),
            ("stack", stack_error()?),
        ]);
        self.accesses.borrow_mut().push(access.into());
        Ok(value)
    }

    fn set(&self, value: Value) -> Completion {
        if !self.property.attributes.writable {
            let name = &self.shown_name;
            return Err(invalid_value("propertyName", name, "cannot be set"));
        }
        let value = self.access("set", value)?;
        self.value.replace(value);
        Ok(Value::Undefined)
    }

    fn restore(&self) -> Completion<()> {
        let mut descriptor = PropertyDescriptor::from(self.property.clone());
        if descriptor.is_accessor() {
            return Err(js::type_error(
                "Invalid property descriptor. Cannot both specify accessors and a value or \
                 writable attribute",
            ));
        }
        descriptor.value = Some(self.original.clone());
        js::define_property_or_throw(&self.object, &self.name, descriptor)
    }
}

fn wrong_receiver() -> js::Throw {
    js::type_error("Value of \"this\" must be the context of a mock")
}

fn function_context<'c>(call: &'c Call<'_>) -> Completion<&'c Rc<FunctionContext>> {
    js::host_data(call.this).ok_or_else(wrong_receiver)
}

fn property_context<'c>(call: &'c Call<'_>) -> Completion<&'c Rc<PropertyContext>> {
    js::host_data(call.this).ok_or_else(wrong_receiver)
}

fn list(values: &RefCell<Vec<Value>>) -> Value {
    js::create_array_from_list(values.borrow().iter().cloned()).into()
}

#[expect(clippy::cast_precision_loss, reason = "there aren't as many")]
fn count(values: &RefCell<Vec<Value>>) -> Value {
    (values.borrow().len() as f64).into()
}

fn make_class(name: &str, methods: &[(&str, u32, Code)]) -> Completion<Object> {
    let (_, prototype) = js::native_class(name, 0, None, |_| Err(illegal_constructor()))?;
    prototype.define_methods(methods);
    Ok(prototype)
}

fn function_context_class() -> Completion<Object> {
    let prototype = make_class(
        "MockFunctionContext",
        &[
            ("callCount", 0, |call| {
                Ok(count(&function_context(call)?.calls))
            }),
            ("mockImplementation", 1, |call| {
                let context = function_context(call)?;
                check_function(call.borrowed(0), "implementation")?;
                context.implementation.replace(call.argument(0));
                Ok(Value::Undefined)
            }),
            ("mockImplementationOnce", 2, |call| {
                let context = function_context(call)?;
                check_function(call.borrowed(0), "implementation")?;
                let next = context.calls.borrow().len();
                let index = index_of(call.borrowed(1), "onCall", next)?;
                context.once.borrow_mut().insert(index, call.argument(0));
                Ok(Value::Undefined)
            }),
            ("restore", 0, |call| {
                function_context(call)?.restore()?;
                Ok(Value::Undefined)
            }),
            ("resetCalls", 0, |call| {
                function_context(call)?.calls.borrow_mut().clear();
                Ok(Value::Undefined)
            }),
        ],
    )?;
    let calls: Code = |call| Ok(list(&function_context(call)?.calls));
    prototype.define_accessor("calls", calls, None, Attributes::CONFIGURABLE);
    Ok(prototype)
}

fn property_context_class() -> Completion<Object> {
    let prototype = make_class(
        "MockPropertyContext",
        &[
            ("accessCount", 0, |call| {
                Ok(count(&property_context(call)?.accesses))
            }),
            ("mockImplementation", 1, |call| {
                property_context(call)?.set(call.argument(0))
            }),
            ("mockImplementationOnce", 2, |call| {
                let context = property_context(call)?;
                let next = context.accesses.borrow().len();
                let index = index_of(call.borrowed(1), "onAccess", next)?;
                context.once.borrow_mut().insert(index, call.argument(0));
                Ok(Value::Undefined)
            }),
            ("resetAccesses", 0, |call| {
                property_context(call)?.accesses.borrow_mut().clear();
                Ok(Value::Undefined)
            }),
            ("restore", 0, |call| {
                property_context(call)?.restore()?;
                Ok(Value::Undefined)
            }),
        ],
    )?;
    let accesses: Code = |call| Ok(list(&property_context(call)?.accesses));
    prototype.define_accessor("accesses", accesses, None, Attributes::CONFIGURABLE);
    Ok(prototype)
}

fn find_property(object: &Value, name: &PropertyKey) -> Completion<Option<Property>> {
    let mut next = object.as_object().cloned();
    while let Some(object) = next {
        if let Some(property) = object.get_own_property(name)? {
            return Ok(Some(property));
        }
        next = object.get_prototype_of()?;
    }
    Ok(None)
}

/// `new Proxy(target, handler)`, where `handler` also gives `mock` besides what the target has.
fn proxy(target: &Value, context: &Object, traps: Option<[Value; 2]>) -> Completion {
    let handler = Object::create(None);
    let context: Value = context.into();
    let get = js::native_closure("get", move |call| {
        let [target, property, receiver] = [0, 1, 2].map(|index| call.borrowed(index));
        if js::is_text(property, "mock") {
            return Ok(context.clone());
        }
        match target {
            Value::Object(target) => target.get(&js::to_property_key(property)?, receiver),
            _ => Ok(Value::Undefined),
        }
    });
    handler.define_value("get", get, Attributes::ALL);
    if let Some([apply, construct]) = traps {
        handler.define_value("apply", apply, Attributes::ALL);
        handler.define_value("construct", construct, Attributes::ALL);
    }
    let class = js::host_global_at(js::site!("Proxy"))?;
    js::evaluate_new(&class, &[target.clone(), handler.into()], "Proxy")
}

enum Mock {
    Function(Rc<FunctionContext>),
    Property(Rc<PropertyContext>),
}

/// What makes mocks, and takes them back: `mock` and `t.mock`.
pub(super) struct Tracker {
    mocks: RefCell<Vec<Mock>>,
    timers: OnceCell<Value>,
    object: OnceCell<js::WeakReference>,
}

fn tracker<'c>(call: &'c Call<'_>) -> Completion<&'c Rc<Tracker>> {
    js::host_data(call.this)
        .ok_or_else(|| js::type_error("Value of \"this\" must be a MockTracker"))
}

/// A function that does nothing, which is mocked if none is given.
fn empty_function() -> Value {
    let captures = js::captured([], [], []);
    let name = js::key!("original");
    let code: Code = |_| Ok(Value::Undefined);
    js::function_create(FunctionKind::Normal, &name, 0, captures, code).into()
}

/// The options after a function, which may take its place.
fn after_function(call: &Call<'_>, index: usize) -> Completion<(Option<Value>, Value)> {
    let [mut function, mut options] = [call.argument(index), call.argument(index + 1)];
    if is_object(&function) {
        options = std::mem::take(&mut function);
    }
    if options.is_undefined() {
        options = Object::new().into();
    }
    if !function.is_undefined() {
        check_function(&function, "implementation")?;
    }
    check_object(&options, "options")?;
    Ok((Some(function).filter(|it| !it.is_undefined()), options))
}

impl Tracker {
    pub(super) fn create() -> Completion<Rc<Self>> {
        // Its methods are looked up now, so that nothing can fail later.
        class()?;
        Ok(Rc::new(Self {
            mocks: RefCell::default(),
            timers: OnceCell::new(),
            object: OnceCell::new(),
        }))
    }

    /// Notes a mock, and returns the function that notes how it is used.
    fn mock(&self, context: FunctionContext, target: &Value) -> Completion {
        let context = Rc::new(context);
        let class = crate::exports!(function_context_class()?);
        let shown = js::host_object(&class.into(), Box::new(context.clone()));
        let own = context.clone();
        let apply = js::native_closure("apply", move |call| {
            let receiver = call.borrowed(1);
            let run =
                |function: &Value, arguments: &[Value]| js::call(function, receiver, arguments);
            observe(&own, call.borrowed(2), run, |_| {
                (Value::Undefined, receiver.clone())
            })
        });
        let own = context.clone();
        let construct = js::native_closure("construct", move |call| {
            let run = |function: &Value, arguments: &[Value]| construct(function, arguments, call);
            observe(&own, call.borrowed(1), run, |result| {
                (call.argument(0), result.clone())
            })
        });
        let mock = proxy(target, &shown, Some([apply, construct]))?;
        self.mocks.borrow_mut().push(Mock::Function(context));
        Ok(mock)
    }

    /// `mock.fn(original, implementation, options)`.
    fn function(&self, call: &Call<'_>) -> Completion {
        let first = call.argument(0);
        let (target, implementation, options) = if is_object(&first) {
            (empty_function(), None, first)
        } else {
            let target = if first.is_undefined() {
                empty_function()
            } else {
                first
            };
            check_function(&target, "original")?;
            let (implementation, options) = after_function(call, 1)?;
            (target, implementation, options)
        };
        let context = FunctionContext {
            calls: RefCell::default(),
            once: Once::default(),
            implementation: RefCell::new(implementation.unwrap_or_else(|| target.clone())),
            times: times_of(&options)?,
            original: Original::Function(target.clone()),
        };
        self.mock(context, &target)
    }

    /// `mock.method(object, methodName, implementation, options)`.
    fn method(
        &self,
        object: &Value,
        method_name: &Value,
        implementation: Option<Value>,
        options: &Value,
        accessor: Option<&str>,
    ) -> Completion {
        let name = check_key(method_name, "methodName")?;
        if !is_function(object) {
            check_object(object, "object")?;
        }
        let option = |name: &str| -> Completion<bool> {
            match get(options, name)? {
                _ if accessor == Some(name) => Ok(true),
                Value::Undefined => Ok(false),
                value => check_boolean(&value, &format!("options.{name}")),
            }
        };
        let [getter, setter] = [option("getter")?, option("setter")?];
        let times = times_of(options)?;
        if setter && getter {
            let reason = "cannot be used with 'options.getter'";
            return Err(invalid_value("options.setter", &true.into(), reason));
        }
        let property = find_property(object, &name)?;
        let descriptor = property.clone().map(PropertyDescriptor::from);
        let own = descriptor.as_ref().and_then(|own| {
            match (getter, setter) {
                (true, _) => &own.get,
                (_, true) => &own.set,
                _ => &own.value,
            }
            .clone()
        });
        let (Some(own), Some(mut descriptor), Some(property), Value::Object(object)) = (
            own.clone().filter(is_function),
            descriptor,
            property,
            object,
        ) else {
            let own = own.unwrap_or_default();
            return Err(invalid_value("methodName", &own, "must be a method"));
        };
        let context = FunctionContext {
            calls: RefCell::default(),
            once: Once::default(),
            implementation: RefCell::new(implementation.unwrap_or_else(|| own.clone())),
            original: Original::Method(object.clone(), name.clone(), property),
            times,
        };
        let mock = self.mock(context, &own)?;
        let place = if getter {
            &mut descriptor.get
        } else if setter {
            &mut descriptor.set
        } else {
            &mut descriptor.value
        };
        *place = Some(mock.clone());
        js::define_property_or_throw(object, &name, descriptor)?;
        Ok(mock)
    }

    /// `mock.getter` and `mock.setter`.
    fn accessor(&self, call: &Call<'_>, kind: &str) -> Completion {
        let [mut implementation, mut options] = [call.argument(2), call.argument(3)];
        if is_object(&implementation) {
            options = std::mem::take(&mut implementation);
        } else if !options.is_undefined() {
            check_object(&options, "options")?;
        }
        if options.is_undefined() {
            options = Object::new().into();
        }
        match get(&options, kind)? {
            Value::Undefined => {}
            Value::Boolean(is_on) if !is_on.get() => {
                let name = format!("options.{kind}");
                return Err(invalid_value(&name, &false.into(), "cannot be false"));
            }
            is_on => {
                check_boolean(&is_on, &format!("options.{kind}"))?;
            }
        }
        if !implementation.is_undefined() {
            check_function(&implementation, "implementation")?;
        }
        let implementation = Some(implementation).filter(|it| !it.is_undefined());
        let (object, name) = (call.borrowed(0), call.borrowed(1));
        self.method(object, name, implementation, &options, Some(kind))
    }

    /// `mock.property(object, propertyName, value)`.
    fn property(&self, call: &Call<'_>) -> Completion {
        let (target, shown_name) = (call.borrowed(0), call.argument(1));
        check_object(target, "object")?;
        let name = check_key(&shown_name, "propertyName")?;
        let Value::Object(object) = target else {
            return Ok(Value::Undefined);
        };
        let original = js::get_v(target, &name)?;
        let Some(property) = object.get_own_property(&name)? else {
            let reason = "is not a property of the object";
            return Err(invalid_value("propertyName", &shown_name, reason));
        };
        let attributes = property.attributes;
        let value = call.arguments.get(2).unwrap_or(&original).clone();
        let context = Rc::new(PropertyContext {
            object: object.clone(),
            name: name.clone(),
            shown_name,
            value: RefCell::new(value),
            original,
            property,
            accesses: RefCell::default(),
            once: Once::default(),
        });
        let [own, other] = [context.clone(), context.clone()];
        let descriptor = PropertyDescriptor {
            get: Some(js::native_closure("get", move |_| {
                let value = own.value.borrow().clone();
                own.access("get", value)
            })),
            set: Some(js::native_closure(
                "bound mockImplementation",
                move |call| other.set(call.argument(0)),
            )),
            configurable: Some(attributes.configurable),
            enumerable: Some(attributes.enumerable),
            ..PropertyDescriptor::default()
        };
        js::define_property_or_throw(object, &name, descriptor)?;
        let class = crate::exports!(property_context_class()?);
        let shown = js::host_object(&class.into(), Box::new(context.clone()));
        self.mocks.borrow_mut().push(Mock::Property(context));
        proxy(target, &shown, None)
    }

    fn timers(&self) -> Completion {
        if let Some(timers) = self.timers.get() {
            return Ok(timers.clone());
        }
        let create = optional::required_part(&"test/timers".into(), "`mock.timers`")?;
        let timers = js::call(&create, &Value::Undefined, &[])?;
        Ok(self.timers.get_or_init(|| timers).clone())
    }

    fn restore_all(&self) -> Completion<()> {
        let mut index = 0;
        loop {
            let context = match self.mocks.borrow().get(index) {
                Some(Mock::Function(context)) => Ok(context.clone()),
                Some(Mock::Property(context)) => Err(context.clone()),
                None => return Ok(()),
            };
            match context {
                Ok(context) => context.restore()?,
                Err(context) => context.restore()?,
            }
            index += 1;
        }
    }

    pub(super) fn reset(&self) -> Completion<()> {
        self.restore_all()?;
        if let Some(timers) = self.timers.get() {
            call!(timers, "reset");
        }
        self.mocks.borrow_mut().clear();
        Ok(())
    }

    /// The object that programs have for it.
    pub(super) fn object(self: &Rc<Self>) -> Completion {
        if let Some(object) = self.object.get().and_then(js::WeakReference::get) {
            return Ok(object.into());
        }
        let object = js::host_object(&class()?.into(), Box::new(self.clone()));
        let _ = self.object.set(js::WeakReference::new(&object));
        Ok(object.into())
    }
}

/// Runs what a mock stands for now, and notes the call.
fn observe(
    context: &FunctionContext,
    given: &Value,
    run: impl FnOnce(&Value, &[Value]) -> Completion,
    describe: impl FnOnce(&Value) -> (Value, Value),
) -> Completion {
    let implementation = context.next()?;
    let arguments = js::create_list_from_array_like(given)?;
    let outcome = run(&implementation, &arguments);
    let (error, result) = match &outcome {
        Ok(result) => (Value::Undefined, result.clone()),
        Err(error) => (error.clone().into_value(), Value::Undefined),
    };
    let (target, this) = describe(&result);
    let note = plain([
        ("arguments", given.clone()),
        ("error", error),
        ("result", result),
        ("stack", stack_error()?),
        ("target", target),
        ("this", this),
    ]);
    context.calls.borrow_mut().push(note.into());
    outcome
}

/// `Reflect.construct(function, arguments, newTarget)`, in the trap of a proxy.
fn construct(function: &Value, arguments: &[Value], call: &Call<'_>) -> Completion {
    match (function, call.borrowed(2)) {
        (Value::Object(own), Value::Object(target)) if own.is_constructor() => {
            Ok(own.construct(arguments, target)?.into())
        }
        _ => {
            let shown = js::describe(function);
            Err(js::type_error(&format!("{shown} is not a constructor")))
        }
    }
}

fn class() -> Completion<Object> {
    Ok(crate::exports!({
        let prototype = make_class(
            "MockTracker",
            &[
                ("fn", 0, |call| tracker(call)?.function(call)),
                ("method", 2, |call| {
                    let tracker = tracker(call)?;
                    check_key(call.borrowed(1), "methodName")?;
                    let object = call.borrowed(0);
                    if !is_function(object) {
                        check_object(object, "object")?;
                    }
                    let (implementation, options) = after_function(call, 2)?;
                    tracker.method(object, call.borrowed(1), implementation, &options, None)
                }),
                ("getter", 2, |call| tracker(call)?.accessor(call, "getter")),
                ("setter", 2, |call| tracker(call)?.accessor(call, "setter")),
                ("property", 2, |call| tracker(call)?.property(call)),
                ("reset", 0, |call| {
                    tracker(call)?.reset()?;
                    Ok(Value::Undefined)
                }),
                ("restoreAll", 0, |call| {
                    tracker(call)?.restore_all()?;
                    Ok(Value::Undefined)
                }),
            ],
        )?;
        let timers: Code = |call| tracker(call)?.timers();
        prototype.define_accessor("timers", timers, None, Attributes::CONFIGURABLE);
        prototype
    }))
}
