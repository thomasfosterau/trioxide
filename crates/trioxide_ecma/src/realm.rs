//! Realms: the built-in objects (ECMA-262 §9.3, §6.1.7.4).
//!
//! A thread starts with one, which all compiled code belongs to. A program that makes more pays
//! for them, and others don't: functions of another realm say so in what they do when they are
//! called, and while one runs, every call of a function finds out by the check of the stack's
//! limit that it may have to go back to the first realm.

use std::cell::{Cell, OnceCell, RefCell};

use crate::{
    Attributes, JsString, Object, Property, PropertyKey, PropertyValue, Symbol, Value, array,
    builtins::{self, Slots},
    function, key,
};

/// Declares [`Intrinsics`]: the prototypes that exist from the start, and the functions that
/// are set up after them.
macro_rules! intrinsics {
    (
        roots { $object_prototype:ident $function_prototype:ident }
        ordinary { $($name:ident: $parent:ident,)* }
        functions { $($function:ident,)* }
    ) => {
        /// The intrinsic objects the runtime itself refers to.
        pub(crate) struct Intrinsics {
            pub(crate) object_prototype: Object,
            pub(crate) function_prototype: Object,
            pub(crate) array_prototype: Object,
            pub(crate) boolean_prototype: Object,
            pub(crate) number_prototype: Object,
            pub(crate) string_prototype: Object,
            $(pub(crate) $name: Object,)*
            pub(crate) global: Object,
            /// Where the realm is, unless it is the thread's first.
            place: Option<Place>,
            /// The original functions that fast paths look for.
            pub(crate) originals: Originals,
            /// What `RegExp.$1` and the like are about.
            pub(crate) legacy_regexp: builtins::regexp::Legacy,
            /// Each element type's prototype and constructor.
            pub(crate) typed_arrays: OnceCell<Vec<(Object, Object)>>,
            #[cfg(feature = "intl")]
            pub(crate) intl: OnceCell<Box<builtins::intl::Prototypes>>,
            #[cfg(feature = "temporal")]
            pub(crate) temporal: OnceCell<Box<builtins::temporal::Prototypes>>,
            /// The library's global object, if it has globals that the program doesn't.
            host_global: OnceCell<HostGlobal>,
            pub(crate) throw_type_error: Object,
            #[cfg(feature = "interpret")]
            pub(crate) script_scope: crate::interpret::ScriptScope,
            $($function: OnceCell<Object>,)*
        }

        impl Intrinsics {
            fn create(place: Option<Place>) -> Self {
                let $object_prototype = Object::create(None);
                let $function_prototype = function::function_prototype($object_prototype.clone(), place);
                let array_prototype = array::array_prototype($object_prototype.clone());
                $(let $name = Object::create(Some($parent.clone()));)*
                let primitive = |slots| Object::with_slots(Some($object_prototype.clone()), slots);
                Self {
                    place,
                    originals: Originals::default(),
                    legacy_regexp: builtins::regexp::Legacy::default(),
                    typed_arrays: OnceCell::new(),
                    #[cfg(feature = "intl")]
                    intl: OnceCell::new(),
                    #[cfg(feature = "temporal")]
                    temporal: OnceCell::new(),
                    boolean_prototype: primitive(Slots::Boolean(false)),
                    number_prototype: primitive(Slots::Number(0.0)),
                    string_prototype: primitive(Slots::String(JsString::empty())),
                    global: Object::create(Some($object_prototype.clone())),
                    host_global: OnceCell::new(),
                    throw_type_error: Object::with_slots(
                        Some($function_prototype.clone()),
                        function::throw_type_error(place),
                    ),
                    #[cfg(feature = "interpret")]
                    script_scope: crate::interpret::ScriptScope::default(),
                    $object_prototype,
                    $function_prototype,
                    array_prototype,
                    $($name,)*
                    $($function: OnceCell::new(),)*
                }
            }

            $(
                #[allow(dead_code, reason = "some are only used with optional features")]
                pub(crate) fn $function(&self) -> Object {
                    self.$function.get().expect("set up with the realm").clone()
                }
            )*
        }

        impl Intrinsics {
            /// The objects that the realm refers to, where the program may not.
            fn objects(&self) -> Vec<&Object> {
                let functions = [$(self.$function.get(),)*];
                let mut objects = vec![
                    self.host_global(),
                    &self.global,
                    &self.object_prototype,
                    &self.function_prototype,
                    &self.array_prototype,
                    $(&self.$name,)*
                ];
                objects.extend(functions.into_iter().flatten());
                objects
            }

            /// The prototypes that constructors give their objects, in the same order in every
            /// realm.
            fn prototypes(&self) -> Vec<&Object> {
                let mut prototypes = vec![
                    &self.object_prototype,
                    &self.function_prototype,
                    &self.array_prototype,
                    &self.boolean_prototype,
                    &self.number_prototype,
                    &self.string_prototype,
                    $(&self.$name,)*
                ];
                let typed_arrays = self.typed_arrays.get().into_iter().flatten();
                prototypes.extend(typed_arrays.map(|(prototype, _)| prototype));
                #[cfg(feature = "temporal")]
                prototypes.extend(self.temporal.get().into_iter().flat_map(|it| it.all()));
                #[cfg(feature = "intl")]
                prototypes.extend(self.intl.get().into_iter().flat_map(|it| it.all()));
                prototypes
            }
        }

        /// Sets the intrinsic functions, as their built-ins are set up.
        #[derive(Debug, Clone, Copy)]
        #[expect(non_camel_case_types, reason = "named as the fields are")]
        pub(crate) enum IntrinsicFunction { $($function,)* }

        impl Intrinsics {
            pub(crate) fn set_function(&self, which: IntrinsicFunction, function: Object) {
                let cell = match which { $(IntrinsicFunction::$function => &self.$function,)* };
                assert!(cell.set(function).is_ok(), "set up once");
            }
        }
    };
}

intrinsics! {
    roots { object_prototype function_prototype }
    ordinary {
        symbol_prototype: object_prototype,
        bigint_prototype: object_prototype,
        error_prototype: object_prototype,
        dom_exception_prototype: error_prototype,
        event_prototype: object_prototype,
        custom_event_prototype: event_prototype,
        event_target_prototype: object_prototype,
        abort_signal_prototype: event_target_prototype,
        abort_controller_prototype: object_prototype,
        aggregate_error_prototype: error_prototype,
        eval_error_prototype: error_prototype,
        range_error_prototype: error_prototype,
        reference_error_prototype: error_prototype,
        suppressed_error_prototype: error_prototype,
        syntax_error_prototype: error_prototype,
        type_error_prototype: error_prototype,
        uri_error_prototype: error_prototype,
        iterator_prototype: object_prototype,
        async_iterator_prototype: object_prototype,
        array_iterator_prototype: iterator_prototype,
        string_iterator_prototype: iterator_prototype,
        map_iterator_prototype: iterator_prototype,
        set_iterator_prototype: iterator_prototype,
        regexp_string_iterator_prototype: iterator_prototype,
        iterator_helper_prototype: iterator_prototype,
        wrap_for_valid_iterator_prototype: iterator_prototype,
        async_from_sync_iterator_prototype: async_iterator_prototype,
        map_prototype: object_prototype,
        set_prototype: object_prototype,
        weak_map_prototype: object_prototype,
        weak_set_prototype: object_prototype,
        weak_ref_prototype: object_prototype,
        finalization_registry_prototype: object_prototype,
        promise_prototype: object_prototype,
        async_function_prototype: function_prototype,
        generator_function_prototype: function_prototype,
        async_generator_function_prototype: function_prototype,
        generator_prototype: iterator_prototype,
        async_generator_prototype: async_iterator_prototype,
        direct_generator_prototype: generator_prototype,
        direct_async_generator_prototype: async_generator_prototype,
        date_prototype: object_prototype,
        regexp_prototype: object_prototype,
        text_encoder_prototype: object_prototype,
        text_decoder_prototype: object_prototype,
        array_buffer_prototype: object_prototype,
        shared_array_buffer_prototype: object_prototype,
        data_view_prototype: object_prototype,
        typed_array_prototype: object_prototype,
        disposable_stack_prototype: object_prototype,
        async_disposable_stack_prototype: object_prototype,
        shadow_realm_prototype: object_prototype,
    }
    functions {
        array_values,
        array,
        date,
        eval,
        promise,
        regexp,
    }
}

/// The global object of the library, whose modules need what the environment may lack.
struct HostGlobal {
    object: Object,
    hidden: &'static [&'static str],
}

/// Where a realm that isn't the thread's first will be, once it is set up. Its functions refer to
/// this.
pub(crate) type Place = &'static OnceCell<Intrinsics>;

/// The original functions that fast paths look for, which only do so in the realm that is
/// current: they are never wrong about others, only slower.
#[derive(Default)]
pub(crate) struct Originals {
    /// `next` of the built-in iterators, by their [`Brand`](builtins::iterator::Brand).
    pub(crate) iterators: [OnceCell<Object>; builtins::iterator::Brand::COUNT],
    /// `next` of generators.
    pub(crate) generator_next: OnceCell<Object>,
    /// `Function.prototype.apply`.
    pub(crate) apply: OnceCell<Object>,
    /// `Function.prototype.call`.
    pub(crate) call: OnceCell<Object>,
    /// `Function.prototype[Symbol.hasInstance]`.
    pub(crate) has_instance: OnceCell<Object>,
    /// `RegExp.prototype.exec`.
    pub(crate) exec: OnceCell<Object>,
    /// The getter that every typed array inherits its `length` from.
    pub(crate) typed_array_length: OnceCell<Object>,
}

/// Whether a value is the function that [`Originals`] has in a field.
#[inline]
pub(crate) fn is_original(function: &OnceCell<Object>, value: &Value) -> bool {
    matches!(value, Value::Object(object) if function.get() == Some(object))
}

thread_local! {
    /// The current realm.
    static REALM: Cell<Option<&'static Intrinsics>> = const { Cell::new(None) };
    /// The thread's first realm.
    static FIRST: Cell<Option<&'static Intrinsics>> = const { Cell::new(None) };
    /// The others.
    static OTHERS: RefCell<Vec<&'static Intrinsics>> = const { RefCell::new(Vec::new()) };
}

/// The current realm's intrinsics, set up at the first use.
#[inline]
pub(crate) fn intrinsics() -> &'static Intrinsics {
    REALM.get().unwrap_or_else(initialize)
}

/// `InitializeHostDefinedRealm`. The realm lives as long as its thread.
#[cold]
fn initialize() -> &'static Intrinsics {
    let intrinsics = crate::heap::outside(|| {
        let intrinsics: &'static Intrinsics = Box::leak(Box::new(Intrinsics::create(None)));
        REALM.set(Some(intrinsics));
        FIRST.set(Some(intrinsics));
        intrinsics.set_up();
        intrinsics
    });
    crate::heap::start();
    intrinsics
}

/// Another realm of this thread, with the same globals as the first except for the ones that the
/// library's modules and the program define.
#[derive(Debug, Clone, Copy)]
pub struct Realm(&'static Intrinsics);

impl Realm {
    /// `InitializeHostDefinedRealm`. The realm lives as long as the thread.
    #[expect(clippy::new_without_default, reason = "it is never freed")]
    pub fn new() -> Self {
        let place: Place = Box::leak(Box::default());
        let realm = crate::heap::outside(|| {
            let realm = place.get_or_init(|| Intrinsics::create(Some(place)));
            let _entered = Entered::new(realm);
            realm.set_up();
            realm
        });
        for name in hidden_globals() {
            let deleted = realm.global.delete(&(*name).into());
            deleted.expect("the global object is ordinary");
        }
        OTHERS.with_borrow_mut(|others| others.push(realm));
        Self(realm)
    }

    /// The realm with these intrinsics.
    #[cfg(feature = "interpret")]
    pub(crate) fn of(intrinsics: &'static Intrinsics) -> Self {
        Self(intrinsics)
    }

    /// The current realm.
    pub fn current() -> Self {
        Self(intrinsics())
    }

    /// The realm's global object.
    pub fn global(self) -> Value {
        (&self.0.global).into()
    }

    /// Runs code of the runtime with this as the current realm.
    pub fn run<T>(self, run: impl FnOnce() -> T) -> T {
        let _entered = Entered::new(self.0);
        run()
    }
}

/// The thread's first realm, which compiled code belongs to.
pub(crate) fn first() -> &'static Intrinsics {
    FIRST.get().unwrap_or_else(initialize)
}

/// Another realm is current until this is dropped.
pub(crate) struct Entered {
    before: Option<&'static Intrinsics>,
}

impl Entered {
    #[cold]
    pub(crate) fn new(realm: &'static Intrinsics) -> Self {
        let before = REALM.replace(Some(realm));
        crate::heap::check_calls(!realm.is_first());
        Self { before }
    }

    /// Goes back to the first realm, for compiled code that isn't called as a function is.
    #[inline]
    pub(crate) fn first() -> Option<Self> {
        (!intrinsics().is_first()).then(|| Self::new(first()))
    }
}

impl Drop for Entered {
    fn drop(&mut self) {
        REALM.set(self.before);
        crate::heap::check_calls(self.before.is_some_and(|realm| !realm.is_first()));
    }
}

impl std::fmt::Debug for Intrinsics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Intrinsics").finish_non_exhaustive()
    }
}

impl Intrinsics {
    fn set_up(&'static self) {
        builtins::set_up(self);
        for object in self.objects() {
            object.settle();
        }
        self.string_prototype.settle();
    }

    /// Whether this is the thread's first realm.
    #[inline]
    pub(crate) fn is_first(&self) -> bool {
        self.place.is_none()
    }

    /// Where the realm is, unless it is the thread's first.
    #[inline]
    pub(crate) fn place(&self) -> Option<Place> {
        self.place
    }

    /// What this realm has in the place of a prototype that the current one gives objects.
    pub(crate) fn counterpart(&self, prototype: &Object) -> Object {
        #[cfg(feature = "intl")]
        builtins::intl::prototypes_of(self);
        let current = intrinsics().prototypes();
        let position = current.iter().position(|own| *own == prototype);
        let own = position.and_then(|position| self.prototypes().get(position).copied());
        own.unwrap_or(prototype).clone()
    }
}

/// Whether some realm's intrinsic object, which `select` chooses, is this one.
#[inline]
pub(crate) fn is_intrinsic(object: &Object, select: impl Fn(&Intrinsics) -> &Object) -> bool {
    select(intrinsics()) == object || is_intrinsic_elsewhere(object, select)
}

#[inline(never)]
fn is_intrinsic_elsewhere(object: &Object, select: impl Fn(&Intrinsics) -> &Object) -> bool {
    OTHERS.with_borrow(|others| {
        let realms = others.iter().copied().chain(FIRST.get());
        !others.is_empty() && realms.into_iter().any(|realm| select(realm) == object)
    })
}

/// Frees the objects of a thread that ends. None can be used afterwards.
pub(crate) fn tear_down() {
    let others = OTHERS.with_borrow(Clone::clone);
    let realms = std::iter::once(first()).chain(others);
    let objects: Vec<_> = realms.flat_map(Intrinsics::objects).collect();
    crate::heap::tear_down(&objects);
}

/// Takes globals away from the program, before any of it runs. The library's modules, which use
/// [`host_global`], keep them.
pub fn hide_globals(names: &'static [&'static str]) {
    let realm = intrinsics();
    let object = Object::create(Some(realm.object_prototype.clone()));
    let keys = realm.global.own_property_keys();
    for key in keys.expect("the global object is ordinary") {
        if let Ok(Some(property)) = realm.global.get_own_property(&key) {
            object.store(&key, property);
        }
    }
    for name in names {
        realm
            .global
            .delete(&(*name).into())
            .expect("the global object is ordinary");
    }
    let host = HostGlobal {
        object,
        hidden: names,
    };
    assert!(realm.host_global.set(host).is_ok(), "called once");
}

/// The globals that the environment of this thread's program lacks.
pub(crate) fn hidden_globals() -> &'static [&'static str] {
    first().host_global.get().map_or(&[], |it| it.hidden)
}

/// The global object for the library's modules. Its `globalThis` is the program's.
pub fn host_global() -> Value {
    intrinsics().host_global().into()
}

/// Defines a global that a module of the library provides, where it is available.
pub fn define_library_global(name: &str, value: &Value, attributes: Attributes) {
    let realm = intrinsics();
    let define = |global: &Object| {
        let property = Property {
            value: PropertyValue::Data(value.clone()),
            attributes,
        };
        global.store(&name.into(), property);
    };
    if let Some(host) = realm.host_global.get() {
        define(&host.object);
        if host.hidden.contains(&name) {
            return;
        }
    }
    define(&realm.global);
}

impl Intrinsics {
    /// The global object with everything there is.
    pub(crate) fn host_global(&self) -> &Object {
        let host = self.host_global.get();
        host.map_or(&self.global, |host| &host.object)
    }

    /// Whether iterating an array with `method` visits its elements in order, because neither
    /// `Array.prototype[Symbol.iterator]` nor the array iterator's `next` was replaced.
    pub(crate) fn is_unpatched_array_iteration(&self, method: &Object) -> bool {
        self.array_values.get() == Some(method)
            && (self.array_iterator_prototype.is_as_set_up() || self.has_original_array_next())
    }

    /// Whether nothing changed what arrays and their iterators inherit, so that an array that has
    /// no iterator of its own gives its elements in order.
    pub(crate) fn iterates_arrays_as_set_up(&self) -> bool {
        self.array_prototype.is_as_set_up() && self.array_iterator_prototype.is_as_set_up()
    }

    #[cold]
    fn has_original_array_next(&self) -> bool {
        matches!(
                self.array_iterator_prototype.get_own_property(&key!("next")),
                Ok(Some(Property { value: PropertyValue::Data(Value::Object(next)), .. }))
                    if builtins::iterator::Brand::Array.is_original_next(&next)
        )
    }
}

/// Setting up built-in objects.
impl Object {
    /// Defines built-in methods, with their names, lengths and code.
    pub(crate) fn methods(&self, methods: &[(&str, u32, function::Code)]) {
        for (name, length, code) in methods {
            let method = function::builtin(*name, *length, *code);
            self.define(*name, method.into(), Attributes::HIDDEN);
        }
    }

    /// Defines a built-in method under a symbol.
    pub(crate) fn symbol_method(&self, symbol: Symbol, length: u32, code: function::Code) {
        let method = function::builtin(symbol.clone(), length, code);
        self.define(symbol, method.into(), Attributes::HIDDEN);
    }

    /// Defines a built-in getter.
    pub(crate) fn getter(&self, key: impl Into<PropertyKey>, code: function::Code) {
        self.accessor(key, code, None);
    }

    /// Defines a built-in getter and setter.
    pub(crate) fn accessor(
        &self,
        key: impl Into<PropertyKey>,
        get: function::Code,
        set: Option<function::Code>,
    ) {
        let key = key.into();
        let name = |prefix: &str| {
            let text = match &key {
                PropertyKey::Symbol(symbol) => format!(
                    "[{}]",
                    symbol
                        .description()
                        .map(ToString::to_string)
                        .unwrap_or_default()
                ),
                key => key.to_js_string().to_string(),
            };
            PropertyKey::from(format!("{prefix} {text}").as_str())
        };
        let getter = function::builtin(name("get"), 0, get);
        let setter = set.map(|set| function::builtin(name("set"), 1, set));
        self.store(
            &key,
            Property {
                value: PropertyValue::Accessor(getter.into(), setter.into()),
                attributes: Attributes::CONFIGURABLE,
            },
        );
    }

    /// Makes properties enumerable, as those of the web's interfaces are.
    pub(crate) fn enumerate(&self, names: &[&str]) {
        for name in names {
            let descriptor = crate::PropertyDescriptor {
                enumerable: Some(true),
                ..crate::PropertyDescriptor::default()
            };
            self.define_own_property(&(*name).into(), descriptor)
                .expect("built-in objects are ordinary");
        }
    }

    /// Defines `[Symbol.toStringTag]`.
    pub fn to_string_tag(&self, tag: &str) {
        self.define(
            Symbol::to_string_tag(),
            tag.into(),
            Attributes::CONFIGURABLE,
        );
    }
}

impl Intrinsics {
    /// Creates a built-in constructor, ties it to its prototype and makes it a global.
    pub(crate) fn constructor(
        &self,
        name: &str,
        length: u32,
        prototype: &Object,
        code: function::Code,
    ) -> Object {
        let constructor = function::builtin_constructor(name, length, code);
        constructor.define(key!("prototype"), prototype.into(), Attributes::NONE);
        prototype.define(
            key!("constructor"),
            (&constructor).into(),
            Attributes::HIDDEN,
        );
        self.define_global(name, (&constructor).into());
        constructor
    }

    /// Defines a property of the global object.
    pub(crate) fn define_global(&self, name: &str, value: Value) {
        self.global.define(name, value, Attributes::HIDDEN);
    }
}

#[cfg(test)]
mod tests {
    use super::{Realm, intrinsics};
    use crate::{Completion, FunctionKind, Object, Value, call, function_create, get_v, heap};

    fn global(realm: Realm, name: &str) -> Value {
        get_v(&realm.global(), &name.into()).unwrap()
    }

    /// `Function.prototype.call` of another realm runs there, and what it calls in its own.
    #[test]
    fn functions_run_in_their_realm() {
        heap::set_stack_start();
        let first = Realm::current();
        let other = Realm::new();
        let compiled = function_create(
            FunctionKind::Method,
            &"f".into(),
            0,
            [],
            |_| -> Completion { Ok(intrinsics().is_first().into()) },
        );
        let map = get_v(&global(other, "Array"), &"prototype".into()).unwrap();
        let map = get_v(&map, &"map".into()).unwrap();
        let list = crate::create_array_from_list([Value::Null]).into();
        let result = call(&map, &list, &[(&compiled).into()]).unwrap();
        assert!(matches!(
            get_v(&result, &0.0.to_string().as_str().into()).unwrap(),
            Value::Boolean(is_first) if is_first.get()
        ));
        let error = call(&map, &list, &[]).unwrap_err().into_value();
        assert!(is_instance_of(&error, &global(other, "TypeError")));
        assert!(!is_instance_of(&error, &global(first, "TypeError")));
        assert!(intrinsics().is_first() && !heap::is_stack_full());
    }

    fn is_instance_of(error: &Value, constructor: &Value) -> bool {
        crate::instanceof_operator(error, constructor).unwrap()
    }

    /// A constructor without a `prototype` that is an object gives its own realm's.
    #[test]
    fn prototypes_come_from_the_constructors_realm() {
        let other = Realm::new();
        let map = global(Realm::current(), "Map");
        let target = global(other, "Function");
        let bound = get_v(&target, &"bind".into()).unwrap();
        let new_target = call(&bound, &global(other, "Map"), &[]).unwrap();
        let (Value::Object(map), Value::Object(new_target)) = (map, new_target) else {
            unreachable!("both are functions");
        };
        let created: Object = map.construct(&[], &new_target).unwrap();
        assert!(created.inherits_from(&other.0.map_prototype));
    }
}
