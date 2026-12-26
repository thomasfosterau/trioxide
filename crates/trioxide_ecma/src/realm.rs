//! The realm: the built-in objects (ECMA-262 §9.3, §6.1.7.4). There is one per thread.

use std::cell::{Cell, OnceCell};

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
            /// The library's global object, if it has globals that the program doesn't.
            host_global: OnceCell<HostGlobal>,
            pub(crate) throw_type_error: Object,
            #[cfg(feature = "interpret")]
            pub(crate) script_scope: crate::interpret::ScriptScope,
            $($function: OnceCell<Object>,)*
        }

        impl Intrinsics {
            fn create() -> Self {
                let $object_prototype = Object::create(None);
                let $function_prototype = function::function_prototype($object_prototype.clone());
                let array_prototype = array::array_prototype($object_prototype.clone());
                $(let $name = Object::create(Some($parent.clone()));)*
                let primitive = |slots| Object::with_slots(Some($object_prototype.clone()), slots);
                Self {
                    boolean_prototype: primitive(Slots::Boolean(false)),
                    number_prototype: primitive(Slots::Number(0.0)),
                    string_prototype: primitive(Slots::String(JsString::empty())),
                    global: Object::create(Some($object_prototype.clone())),
                    host_global: OnceCell::new(),
                    throw_type_error: Object::with_slots(
                        Some($function_prototype.clone()),
                        function::throw_type_error(),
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
                    &self.function_prototype,
                    &self.array_prototype,
                    $(&self.$name,)*
                ];
                objects.extend(functions.into_iter().flatten());
                objects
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
    }
    functions {
        array_values,
        array,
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

thread_local!(static REALM: Cell<Option<&'static Intrinsics>> = const { Cell::new(None) });

/// The current realm's intrinsics, set up at the first use.
#[inline]
pub(crate) fn intrinsics() -> &'static Intrinsics {
    REALM.get().unwrap_or_else(initialize)
}

/// `InitializeHostDefinedRealm`. The realm lives as long as its thread.
#[cold]
fn initialize() -> &'static Intrinsics {
    let intrinsics: &'static Intrinsics = Box::leak(Box::new(Intrinsics::create()));
    REALM.set(Some(intrinsics));
    builtins::set_up(intrinsics);
    for object in intrinsics.objects() {
        object.settle();
    }
    crate::heap::start();
    intrinsics
}

/// Frees the objects of a thread that ends. None can be used afterwards.
pub(crate) fn tear_down() {
    crate::heap::tear_down(&intrinsics().objects());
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
    pub(crate) fn to_string_tag(&self, tag: &str) {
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
