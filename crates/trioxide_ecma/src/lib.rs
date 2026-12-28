//! ECMA-262 as a Rust library, for the programs trioxide compiles.
//!
//! Compiled code reads like the specification: each step of a program's semantics is a call to
//! the abstract operation the specification names, in snake case (`GetV` is [`get_v`],
//! `ToNumber` is [`to_number`]). Completion Records are [`Completion`], so `?` is the
//! specification's `?`. Its types are here too: [`Value`], [`Object`] with the internal methods,
//! [`PropertyKey`], [`PropertyDescriptor`] and so on.
//!
//! Memory is reference counted, and freed as soon as nothing refers to it. The compiler keeps
//! what it can on the stack, and only variables that closures share are counted [`Binding`]s.
//! Objects that refer to each other in a cycle are found from time to time (`heap.rs`), by
//! looking only at those that could be part of one.
//!
//! A program has one agent per thread (`thread.rs`), which starts with one realm (`realm.rs`).

#![expect(
    clippy::format_push_string,
    reason = "texts built this way are short, and `write!` would need its result handled"
)]

mod allocator;
mod array;
mod bigint;
mod boxed;
mod builtins;
mod called;
#[cfg(feature = "callers")]
mod callers;
mod class;
pub mod clock;
mod closure;
mod completion;
mod console;
mod context;
mod copy;
mod coroutine;
mod decorators;
mod disposable;
mod environment;
mod error;
mod face;
mod function;
mod heap;
mod hooks;
mod host;
mod html_dda;
mod index_key;
mod inspect;
mod instance;
#[cfg(feature = "interpret")]
mod interpret;
mod items;
mod js_value;
mod json;
mod keeping;
mod key;
mod lasting;
mod library;
mod list;
mod literal;
mod loop_body;
mod mixed;
mod module;
mod name;
mod object;
mod operations;
mod parallel;
mod passed;
mod path;
mod promise;
mod properties;
mod proxy;
mod realm;
mod record;
mod renewed;
mod replicas;
mod site;
mod small;
mod string;
mod table;
mod tag;
mod task;
mod text;
mod text_writer;
mod texts;
mod thin;
mod thread;
mod trace;
mod typed_clone;
mod value;

/// Programs create and free objects all the time, which this does faster than most systems.
#[global_allocator]
static ALLOCATOR: allocator::Allocator = allocator::Allocator;

/// `Math`'s functions on `f64`s, for calls the compiler resolves.
pub use allocator::{MemoryUsage, memory_usage};
#[cfg(feature = "source")]
pub use function::with_source;
#[cfg(feature = "html-dda")]
pub use html_dda::emulate_undefined;
#[cfg(feature = "interpret")]
pub use interpret::{evaluate_in_scopes, evaluate_script, share_script_scope};
pub use trioxide_rt::math;

pub use self::js_value::{JsObject, JsValue};
pub use self::{
    array::{create_array_from_list, create_array_from_literal},
    bigint::BigInt,
    boxed::{
        BoxStruct, BoxedClass, Carrier, ErrorPart, Parent, ShownError, error_message,
        known_unboxed, unboxed,
    },
    builtins::{
        collections::{map_delete, map_from, map_get, map_with, set_from},
        common::CommonMethod,
        direct::{
            call_has_own_property, count_object_names, has_own_property, is_object_of,
            object_create, object_entries, object_from_pairs, object_has_own, object_is,
            object_keys, object_names, object_own_names, object_own_symbols, object_pairs,
            object_prototype, object_prototype_of, object_tag, object_to_string, object_values,
        },
        events::{self, abort_reason, abort_signal, is_abort_signal, new_abort_signal},
        global::{decode_uri_component, encode_uri_component, parse_float, parse_int},
        iterator::PairIterators,
        json::constants,
        known_date::Date,
        math::random,
        message::{Message, pack},
        number::{number_to_radix, to_fixed},
        own_date::OwnDate,
        regexp::{
            Matcher, RegExp, Replaced, is_at_edge, position_of, regexp_create, regexp_exec_in,
            regexp_is_match_in, regexp_literal, regexp_match_all_in, regexp_match_in,
            regexp_split_in, regexp_test_in, unit_table,
        },
        structured_clone::{is_marked, mark, set_clone_steps, structured_clone},
        typed_array::{
            ViewBytes, ViewMethod, array_buffer, buffer_length, from_bytes as create_uint8_array,
            is_uint8_array, put_view_bytes, transfer_buffer, uint8_array, uint8_array_constructor,
            uint8_part, uint8_view, view_bytes, view_number, viewed_part, with_bytes,
            with_bytes_mut,
        },
        typed_element::{
            Clamped, Holder, TypedValue, TypedView, get_typed_element, get_typed_word,
            put_typed_element,
        },
        visit::{Visited, VisitedArray, Visitor, VisitorCode},
        web::forgiving_base64,
        wire::{WireHooks, WireReader, WireSource, WireWriter},
    },
    called::CalledAs,
    class::{
        FieldDefinition, PrivateElement, PrivateName, class_create, construct_with,
        default_constructor, default_derived_constructor, define_field_accessor, define_getter,
        define_method, define_setter, evaluate_super_call, field_accessor,
        initialize_instance_elements, instance_with, maker_class_create, nullable_with,
        private_get, private_in, private_method_or_accessor_add, private_set, set_class_elements,
        set_decorated_elements, set_literal_prototype, show_static, super_base, super_constructor,
        template_object,
    },
    closure::{Captures, Kept, OwnCaptures},
    completion::{Abrupt, Completion, StatementCompletion, Throw, function_result},
    console::{format_duration, format_table, set_console_streams},
    context::{async_context, bind_async_context, enter_async_context, set_async_context},
    copy::{Copied, Copies, CopyStruct, copy_elements},
    coroutine::{
        AsyncGeneration, Called, Coroutine, Generation, Yields, async_function_run,
        async_function_start, async_generator, async_generator_start, generated, generated_as,
        generator, generator_start,
    },
    decorators::{
        ClassDecoration, ElementInitializers, ElementKind, legacy_decorate,
        legacy_decorate_metadata, legacy_decorate_param,
    },
    disposable::Disposables,
    environment::{
        Binding, DerivedThis, ModuleBinding, OwnThis, assign_to_constant, check_declared,
    },
    error::{range_error, reference_error, syntax_error, type_error},
    face::{
        Adopting, Extends, Face, Faced, FacedClass, FacedFunction, FunctionAbout, Given, Late,
        Standing, Steps, check_constructed, face, fitting, function_face, function_known,
        get_named, handed, instance_behind, known_instance, method_receiver, start_emitter,
        unwritable,
    },
    function::{
        AllCaptured, Call, Capturing, Code, Depth, FunctionKind, Later, Lent, LentText, OwnedCall,
        Passing, bindings, captured, derived_constructor_result, function_create, later,
        lend_bindings, lend_values, lent, make_instance, make_method, make_or_assign,
        make_or_start, native_closure, native_function, passing, shared_closure,
    },
    heap::{Header, collect_garbage},
    hooks::{
        AsyncHooks, AsyncOperation, bind_async_operation, end_operation, set_async_hooks,
        set_hears_promises,
    },
    host::{
        Embedder, EventSource, LoopTimes, begin_with_ticks, bind_task, clear_host_timer, embed,
        enter, flush_output, has_events, keep_running, loop_times, next_tick, now,
        queue_background_event, queue_closing, queue_event, refresh_host_timer, run, run_now,
        run_timer, set_event_source, set_exit_action, set_host_timer, set_immediate,
        set_process_events, write_standard,
    },
    index_key::IndexKey,
    inspect::{
        format, format_with_options, inspect, inspect_with_options, object_kind,
        set_inspect_defaults, set_inspect_function, string_width,
    },
    instance::{
        Cyclic, Field, Instance, InstanceVariable, Link, Links, MixedLink, MixedVariable, Nested,
        Nests, Nullable, ValueLink, ValuePlace,
    },
    items::Items,
    json::{
        JsonKind, JsonRead, JsonSource, JsonWriter, ToJson, ToJsonStruct, json_list, json_parse,
        json_stringify, write_elements,
    },
    keeping::{Report, ReportNothing, Variable, keeping},
    key::{Atom, Attributes, Property, PropertyKey, PropertyValue},
    lasting::Made,
    library::{
        Deferred, ErrorKind, WeakReference, WeakValues, async_iterator_prototype, coded_error,
        create_proxy, describe, dom_exception, error_object, freeze, iterator_prototype,
        native_class, native_method, prototype_for, set_error_code, shared_symbol,
    },
    list::{
        Elements, List, ListIteration, ListKey, ListPart, ListView, Local, OptionalBigInt,
        OptionalBoolean, OptionalInteger, OptionalNumber, OptionalString, Viewed, added,
        array_length, is_at_least, is_at_most, is_greater, is_less, is_newer, is_newer_value,
        limit_below, limit_up_to, spread_into,
    },
    literal::{Literal, extend_literal, object_literal},
    loop_body::{Iterations, LoopBody, delegated, run_all, run_values},
    mixed::{Mixed, Primitives, is_newer_mixed},
    module::{
        KnownModule, ModuleEvaluation, ModuleRecord, ModuleRequest, evaluate_module,
        has_process_module, import_call, import_deferred_module, import_meta, import_module,
        import_module_source, process_module, register_modules, require_async_module,
        require_module,
    },
    object::{
        Object, PropertyDescriptor, create_unmapped_arguments_object, deferred_namespace_create,
        module_namespace_create,
    },
    operations::*,
    parallel::{Rounds, Span, count_rounds, share_rounds, use_one_thread},
    passed::{Callable, Passed, PassedCall, passed},
    path::Path,
    promise::{
        StepCode, promise_of, promise_resolved_by, promise_with, set_handled, when_done,
        when_settled,
    },
    realm::{Realm, define_library_global, hide_globals, host_global},
    record::missing,
    renewed::empties,
    replicas::{
        allow_replicas, end_replicas, has_replicas, hear_replica, replica_count, start_replicas,
    },
    site::{
        InstanceSite, ReadRun, Run, Site, add_values_at, get_length, get_number_at,
        get_numbers_length, get_v_at, get_values_at, has_property_at, put_number_at, put_value_at,
        put_values_at,
    },
    small::{NullableSmall, Small, SmallVariable},
    string::{JsString, StackText, StaticText, StringBuilder, Units, case_text},
    table::{Collection, Table},
    tag::{Tag, name_tags},
    task::{Derive, Element, Group, Pass, Promised, Reports, Results, Task, Tasks},
    text::{
        AsText, Characters, GrowingText, Part, TextPlace, append, append_to, appended, concat,
        concatenation_is, concatenation_length, grow, grow_value, into_string, is_concatenation,
        is_string, known_string, owned_string_of, owned_to_string, owned_to_text, string_of,
        surround, to_text, unit_of,
    },
    text_writer::{TextWriter, append_written},
    texts::{ObjectNames, Parts, Texts, names_of},
    thread::{
        Inbox, Owner, Workers, has_workers, inbox, run_with_workers, set_waker, start_agent,
        start_worker,
    },
    typed_clone::{CloneStruct, Clones, TypedClone, clone_collection, clone_list, typed_clone},
    value::{Boolean, Number, Symbol, Value, bigint_literal},
};
