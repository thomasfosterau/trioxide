//! What a module's functions and variables need at run time.
//!
//! The specification gives every scope an Environment Record of bindings that are checked for
//! initialisation on every use. This decides, for each variable, how little of that is needed:
//! whether it can be a plain Rust variable, whether it can be an unboxed `f64` or `bool`, and
//! whether its uses need the check.

mod borrows;
mod data_views;
mod math_names;
mod only_called;
mod passed;
mod ranges;
mod set_first;
mod tags;
mod variants;

pub use data_views::ViewRead;
use std::{
    cell::{Cell, RefCell},
    collections::hash_map::Entry,
    path::Path,
    rc::Rc,
    sync::Arc,
};

use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrayExpression, ArrowFunctionBody, ArrowFunctionExpression,
        AssignmentExpression, AssignmentPattern, AssignmentTarget, AssignmentTargetWithDefault,
        AwaitExpression, BinaryExpression, BindingIdentifier, BindingPattern, CallExpression,
        ChainElement, Class, ClassElement, ComputedMemberExpression, ExportSpecifier, Expression,
        ForInStatement, ForOfStatement, ForStatementInit, ForStatementLeft, FormalParameters,
        Function, IdentifierReference, NewExpression, NewTarget, ObjectPropertyKind,
        PrivateFieldExpression, PrivateIdentifier, PropertyDefinition, ReturnStatement,
        SimpleAssignmentTarget, Statement, StaticBlock, StaticMemberExpression, Super, SwitchCase,
        SwitchStatement, TaggedTemplateExpression, ThisExpression, UnaryExpression,
        UpdateExpression, VariableDeclarationKind, VariableDeclarator, YieldExpression,
    },
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{AstNodes, Scoping, SymbolFlags};
use oxc_span::GetSpan as _;
use oxc_syntax::{
    node::NodeId,
    operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator},
    scope::{ScopeFlags, ScopeId},
    symbol::SymbolId,
};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_analysis::first_uses;
use trioxide_types::{BuiltInClass, TypedArrayKind};

use crate::reads::Reads;
use crate::{
    bigints::Width,
    bounds,
    declared::{
        DeclaredResult, declared_built_in, declared_elements, declared_primitive, declared_result,
    },
    direct_evals,
    facts::Known,
    globals::{self, Pattern},
    held_patterns::{self, HeldPattern},
    integers::{Range, Source},
    intrinsics::Changes,
    module::{Graph, Links, Module},
    names::Names,
    slices, stack,
    statics::is_member,
    strings::StringMethod,
    structs::replacing::{Groups, replacement},
    structs::{
        self, Callback, Candidate, FieldValues, Form, InstanceType, Items, ListMethod,
        LoopVariables, MapMethod, NamedWrites, Others, Primitive, Results, Struct, StructId,
        Structs,
    },
};

/// A function, or something else whose code runs by itself: an index into
/// [`Analysis::frames`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameId(pub usize);

/// The module's top-level code.
pub const PROGRAM: FrameId = FrameId(0);

/// What kind of code a frame is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    Program,
    Function,
    Arrow,
    /// A field initialiser or static block, which has its own `this`.
    ClassElement,
}

/// Something an inner function uses of an outer one, through a shared binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Capture {
    Symbol(SymbolId),
    /// A private name: an index into [`Analysis::private_names`].
    Private(usize),
    This,
    Arguments,
    NewTarget,
    HomeObject,
    /// The constructor, for `super(…)` in an arrow function.
    ActiveFunction,
    /// The variables of a frame that share a binding.
    Scope(FrameId),
}

/// How many captured variables of a function get a binding for all of them. Every function that
/// uses one of them then keeps all alive, and can be part of more cycles, so it takes several.
const SCOPE: usize = 8;

/// One frame.
#[derive(Debug)]
pub struct Frame {
    pub parent: Option<FrameId>,
    pub kind: FrameKind,
    /// The constructor of a class with `extends`.
    pub is_derived_constructor: bool,
    /// The function declaration's variable, if it is one.
    hoisted: Option<SymbolId>,
    created: u32,
    /// The variable whose first value is this function, or a new object or list that has it. Nothing
    /// can call the function before the variable has that value.
    value_of: Option<SymbolId>,
    /// What it takes from outer frames.
    pub captures: Vec<Capture>,
    /// The constant that always holds this very function while its code runs. It finds itself in
    /// the call, as holding its own variable would be a reference cycle.
    pub itself: Option<SymbolId>,
    /// Which of its own `this`, `arguments` and so on inner arrow functions use.
    pub shared: Vec<Capture>,
    /// Whether it uses `arguments` at all, other than to read its length.
    pub uses_arguments: bool,
    /// Whether it reads `arguments.length`.
    pub uses_argument_count: bool,
    /// Whether it uses more of a call than that, besides arguments and `this`.
    uses_more_of_call: bool,
    /// Whether it reads elements of `arguments` or passes them on with `apply`, without the
    /// object unless [`uses_arguments`](Self::uses_arguments) is set.
    reads_arguments: bool,
    /// Whether its code isn't strict.
    pub is_sloppy: bool,
    /// Whether its parameters are only names. The `arguments` of others is as in strict code.
    pub has_simple_parameters: bool,
    /// Whether its code is a script, where `arguments` is a global variable.
    pub is_script: bool,
    /// Whether something else may change its `arguments`, or see changes of its parameters there.
    shares_arguments: bool,
    /// The parameters that sloppy code ties to the elements of `arguments`. Empty if that makes
    /// no difference.
    pub mapped: Vec<Option<SymbolId>>,
    /// Whether it uses `this`.
    pub uses_this: bool,
    /// Whether it uses `arguments` or anything else a caller passes besides arguments and `this`.
    uses_call: bool,
    /// Whether it uses `super` or `new.target`, for which only structs don't need the caller.
    pub uses_super: bool,
    /// Whether it is a closure that only a list's method calls, whose code uses variables like
    /// that around it. Those of its own belong to the frame around it.
    is_inlined: bool,
    /// Whether it is a function inside another one, or in a constant, that is only called
    /// directly. What it captures is passed with the arguments.
    is_called: bool,
    /// Whether functions that are only called refer to its `this`.
    pub lends_this: bool,
    /// Its `return` statements.
    returns: Vec<NodeId>,
    /// Rust names of what it declares and captures.
    pub names: FxHashMap<Capture, String>,
    /// The names in use in it.
    pub used: Names,
}

/// The frame whose Rust function the code of a frame is in.
pub(crate) fn home(frames: &[Frame], mut frame: FrameId) -> FrameId {
    while frames[frame.0].is_inlined {
        frame = frames[frame.0].parent.unwrap_or(PROGRAM);
    }
    frame
}

/// Whether a function can wait for something.
fn can_wait(nodes: &AstNodes<'_>, function: NodeId) -> bool {
    match nodes.kind(function) {
        AstKind::Function(it) => it.r#async || it.generator,
        AstKind::ArrowFunctionExpression(it) => it.r#async,
        _ => false,
    }
}

/// The frame around that.
fn parent(frames: &[Frame], frame: FrameId) -> Option<FrameId> {
    frames[frame.0].parent.map(|parent| home(frames, parent))
}

impl Type {
    /// Whether Rust has a value of this type for before the first one, or this can still get one.
    fn has_blank(self) -> bool {
        matches!(
            self,
            Self::Unknown | Self::Number | Self::Boolean | Self::BigInt(_)
        )
    }

    /// Whether values of this type are passed as copies.
    pub fn is_copied(self) -> bool {
        matches!(
            self,
            Self::Number
                | Self::Integer
                | Self::Tag
                | Self::OptionalTag
                | Self::Boolean
                | Self::OptionalNumber
                | Self::OptionalInteger
                | Self::OptionalBoolean
                | Self::BigInt(_)
                | Self::OptionalBigInt(_)
        )
    }
}

/// Whether all functions between one frame and another one around it are only called directly.
fn is_through_calls(frames: &[Frame], from: FrameId, to: FrameId) -> bool {
    let mut frame = from;
    while frame != to {
        if !frames[frame.0].is_called {
            return false;
        }
        let Some(parent) = parent(frames, frame) else {
            break;
        };
        frame = parent;
    }
    true
}

/// Where a variable lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Storage {
    /// In a Rust `const`.
    Constant,
    /// On the stack.
    Local,
    /// On the stack, in a `Cell`: a Number or Boolean that functions which are only called change.
    Cell,
    /// On the stack, and closures hold its value too, which doesn't change after they are made.
    Fixed,
    /// In a counted binding closures share.
    Shared,
    /// In a static: a top-level variable that functions or other modules use.
    Static,
    /// In a `Cell` in a static: such a variable of only this module that holds a Number, a
    /// Boolean or a `BigInt` as Rust does.
    StaticCell,
}

impl Storage {
    /// Whether it is an item of the module, which functions don't capture.
    pub fn is_static(self) -> bool {
        matches!(self, Self::Constant | Self::Static | Self::StaticCell)
    }

    /// Whether it is read and written with the methods of a `Cell`.
    pub fn is_cell(self) -> bool {
        matches!(self, Self::Cell | Self::StaticCell)
    }
}

/// The type of a value, as far as it matters to its representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Type {
    /// Nothing known yet, while types are inferred.
    Unknown,
    Number,
    Boolean,
    String,
    /// Only `undefined`, while types are inferred. In the end, that is any value.
    Undefined,
    /// A Number or `undefined`, like an element of a list of Numbers.
    OptionalNumber,
    /// A Boolean or `undefined`.
    OptionalBoolean,
    /// A String or `undefined`.
    OptionalString,
    /// An instance of a class that is a Rust struct.
    Instance(InstanceType),
    /// A `BigInt` that a Rust integer of this width holds. While types are inferred, any `BigInt`.
    BigInt(Width),
    /// A typed array whose elements are Numbers. What holds one keeps it as any value.
    Numbers(Elements),
    /// An instance of one of the language's classes, `null` or `undefined`, in a Rust type of its
    /// own, such as `js::OwnDate`. Bindings, lists and statics keep it as any value.
    BuiltIn(BuiltInClass),
    /// An instance of this struct, `null`, `undefined`, a Boolean, a Number or a String.
    Mixed(StructId),
    /// Any ECMAScript language value.
    Any,
    /// How what only holds texts that are literals keeps a String. No value has this type.
    Tag,
    /// The same for a String or `undefined`.
    OptionalTag,
    /// How variables, fields and so on that only hold integers keep a Number. No value has this type.
    Integer,
    /// The same for a Number or `undefined`: how lists and variables keep integers of 32 bits.
    /// Only the elements of lists have this type.
    OptionalInteger,
    /// A `BigInt` or `undefined`.
    OptionalBigInt(Width),
}

/// Which typed array of Numbers a value is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Elements {
    One(TypedArrayKind),
    /// One of several.
    Several,
}

impl Elements {
    /// Whether they are `BigInt`s.
    pub fn are_bigints(self) -> bool {
        self.bigint_range().is_some()
    }

    /// The range of those that are `BigInt`s.
    pub fn bigint_range(self) -> Option<Range> {
        match self {
            Self::One(TypedArrayKind::BigInt64) => Some(Range::I64),
            Self::One(TypedArrayKind::BigUint64) => Some(Range::U64),
            _ => None,
        }
    }

    /// The type that they have in Rust, if there is one.
    pub fn representation(self) -> Option<&'static str> {
        let Self::One(kind) = self else {
            return None;
        };
        Some(match kind {
            TypedArrayKind::Int8 => "i8",
            TypedArrayKind::Uint8 => "u8",
            TypedArrayKind::Uint8Clamped => "js::Clamped",
            TypedArrayKind::Int16 => "i16",
            TypedArrayKind::Uint16 => "u16",
            TypedArrayKind::Int32 => "i32",
            TypedArrayKind::Uint32 => "u32",
            TypedArrayKind::Float32 => "f32",
            TypedArrayKind::Float64 => "f64",
            TypedArrayKind::BigInt64 => "i64",
            TypedArrayKind::BigUint64 => "u64",
        })
    }

    /// The range of those that are integers of at most 16 bits.
    pub fn small_range(self) -> Option<Range> {
        match self {
            Self::One(
                kind @ (TypedArrayKind::Int8
                | TypedArrayKind::Uint8
                | TypedArrayKind::Uint8Clamped
                | TypedArrayKind::Int16
                | TypedArrayKind::Uint16),
            ) => {
                let range = kind.element()?.range;
                Range::between(range.min, range.max)
            }
            _ => None,
        }
    }
}

impl Type {
    pub fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unknown, ty) | (ty, Self::Unknown) => ty,
            (a, b) if a == b => a,
            (Self::BigInt(_), Self::BigInt(_)) => Self::BigInt(Width::Unknown),
            (
                Self::BigInt(_) | Self::OptionalBigInt(_),
                Self::BigInt(_) | Self::OptionalBigInt(_),
            ) => Self::OptionalBigInt(Width::Unknown),
            (Self::Numbers(a), Self::Numbers(b)) if !a.are_bigints() && !b.are_bigints() => {
                Self::Numbers(Elements::Several)
            }
            (Self::Undefined, ty) | (ty, Self::Undefined) => ty.or_undefined(),
            (a, b) if a.is_optional() && a == b.or_undefined() => a,
            (a, b) if b.is_optional() && b == a.or_undefined() => b,
            _ => Self::Any,
        }
    }

    /// The type of one of these or `undefined`.
    pub fn or_undefined(self) -> Self {
        match self {
            Self::Unknown | Self::Undefined => Self::Undefined,
            Self::Number | Self::OptionalNumber | Self::OptionalInteger => Self::OptionalNumber,
            Self::Boolean | Self::OptionalBoolean => Self::OptionalBoolean,
            Self::String | Self::OptionalString | Self::Tag | Self::OptionalTag => {
                Self::OptionalString
            }
            Self::BigInt(width) | Self::OptionalBigInt(width) => Self::OptionalBigInt(width),
            Self::BuiltIn(class) => Self::BuiltIn(class),
            Self::Instance(_) | Self::Mixed(_) | Self::Numbers(_) | Self::Any | Self::Integer => {
                Self::Any
            }
        }
    }

    /// The type of what isn't among the instances and unions that finding the structs found, so
    /// that it can be anything, though one of the values that go there is of such a type.
    fn unless_found(self) -> Self {
        match self {
            Self::Mixed(_) => Self::Any,
            ty => ty,
        }
    }

    /// The struct of the instances that it has.
    pub fn structure(self) -> Option<StructId> {
        match self {
            Self::Instance(InstanceType { of, .. }) | Self::Mixed(of) => Some(of),
            _ => None,
        }
    }

    /// The type of the values that this is a representation of.
    pub fn plain(self) -> Self {
        match self {
            Self::Tag => Self::String,
            Self::OptionalTag => Self::OptionalString,
            ty => ty,
        }
    }

    /// Whether it is a primitive value of one type, or `undefined`.
    pub fn is_optional(self) -> bool {
        matches!(
            self,
            Self::OptionalNumber
                | Self::OptionalInteger
                | Self::OptionalBoolean
                | Self::OptionalString
                | Self::OptionalBigInt(_)
        )
    }

    /// The type of one that isn't `undefined`.
    pub fn defined(self) -> Self {
        match self {
            Self::OptionalNumber | Self::OptionalInteger => Self::Number,
            Self::OptionalBoolean => Self::Boolean,
            Self::OptionalString => Self::String,
            Self::OptionalBigInt(width) => Self::BigInt(width),
            Self::Undefined => Self::Unknown,
            ty => ty,
        }
    }
}

/// One variable.
#[derive(Debug, Clone, Copy)]
pub struct Variable {
    /// The frame that declares it.
    pub frame: FrameId,
    pub storage: Storage,
    pub ty: Type,
    /// Whether uses must check that it is initialised.
    pub is_checked: bool,
    /// Whether the binding must exist before its declaration runs, because a function that
    /// uses it is made earlier.
    pub is_early: bool,
    /// What it can be if it is an `i64`.
    pub range: Option<Range>,
    /// What it holds, if that is always one of what is kept as any value but has a type.
    kept: Option<Type>,
    /// Whether it only ever holds texts that are literals in the program, or `undefined`.
    pub is_tag: bool,
    /// Whether only code of other modules in a cycle of imports could use it uninitialised.
    /// That throws, so no program does it that works.
    is_only_early_in_cycle: bool,
    /// Whether a function could read this `var` while it is still `undefined`.
    is_read_early: bool,
    /// Whether it has no first value, but gets one before anything reads it.
    is_set_first: bool,
    declared: u32,
}

impl Variable {
    /// The type of its values.
    fn known(self) -> Type {
        self.kept.unwrap_or(self.ty)
    }

    /// Whether it is a Rust variable that holds the value itself.
    pub fn is_held(self) -> bool {
        matches!(self.storage, Storage::Local | Storage::Fixed)
    }

    /// The variable for functions that have its value, see [`Analysis::values`].
    pub fn as_value(self) -> Self {
        Self {
            storage: Storage::Fixed,
            is_checked: false,
            is_early: false,
            ..self
        }
    }

    /// Whether its declaration gives it a value only for Rust.
    pub fn starts_blank(self) -> bool {
        self.is_set_first && self.ty.has_blank()
    }

    /// The type of what the Rust variable holds.
    pub fn stored(self) -> Type {
        match self.storage {
            Storage::Local | Storage::Cell | Storage::StaticCell if self.range.is_some() => {
                match self.ty {
                    Type::Number => Type::Integer,
                    Type::OptionalNumber => Type::OptionalInteger,
                    ty => ty,
                }
            }
            Storage::Local | Storage::Cell | Storage::StaticCell if self.is_tag => {
                tag_type(self.ty)
            }
            _ => self.ty,
        }
    }
}

/// How what holds a value of type `ty` holds the number of a text.
pub(crate) fn tag_type(ty: Type) -> Type {
    if ty == Type::String {
        Type::Tag
    } else {
        Type::OptionalTag
    }
}

/// A `#name` of a class.
#[derive(Debug)]
pub struct PrivateNameInfo {
    pub name: String,
    pub frame: FrameId,
    /// Whether it is in a static rather than a shared binding.
    pub is_static: bool,
}

/// A rest parameter.
#[derive(Debug, Clone, Copy)]
pub struct Rest {
    /// Stands for the list that each call makes.
    pub list: NodeId,
    /// Whether it needs no array, see [`slices`].
    pub is_slice: bool,
}

/// A top-level function, or a method or the constructor of a top-level class, that Rust code can
/// call directly, instead of through its object. Or one that is passed to a list's method, which
/// is a closure.
#[derive(Debug, Clone)]
pub struct Direct {
    /// What to name it after.
    pub name: String,
    /// The variable of a function. Methods and constructors have none.
    symbol: Option<SymbolId>,
    parameters: Vec<SymbolId>,
    /// The last of these, if it is a rest parameter, which is an array of the other arguments.
    rest: Option<Rest>,
    /// Whether anything needs its object: it is exported, or used other than by a direct call.
    pub needs_object: bool,
    /// The type of what it returns.
    pub returns: Type,
    /// What it is declared to return.
    pub declared: Option<DeclaredResult>,
    /// What it can return if that is an `i64`.
    pub range: Option<Range>,
    /// Whether it only ever returns texts that are literals in the program, or `undefined`.
    pub is_tag: bool,
    return_statements: Vec<NodeId>,
    /// Whether it may complete without a `return`, as far as that is obvious.
    pub can_complete: bool,
    /// Whether it is a constructor, which nothing uses the result of.
    pub is_constructor: bool,
    /// The method that calls it, if it is a closure, and the call of that.
    callback: Option<(ListMethod, NodeId)>,
    /// Whether it is a value without an object, which calls find in variables, fields and so on.
    is_value: bool,
    /// Whether it is such a value that uses the `this` it is called with.
    pub uses_this: bool,
    /// Whether it is such a value that uses `arguments.length`.
    pub counts_arguments: bool,
    is_async: bool,
    /// The call whose promise it returns, if it isn't async and all that call it await that promise.
    /// It then returns a `js::Task`.
    passes: Option<NodeId>,
    /// The call of an unknown function whose value is all that it returns, if it is a value itself.
    forwards: Option<NodeId>,
    /// What it returns is always the generator, whose code comes later.
    is_generator: bool,
    /// What it yields, if that is an instance.
    yields: Option<Type>,
    /// Whether it is what a constant at the top of a module holds. If something needs the object,
    /// that calls the function that direct calls call too.
    is_constant: bool,
    /// Whether another module could call it before that constant has its value.
    is_called_early: bool,
}

/// A function of the module at this place in the [`Graph`].
pub type FunctionPlace = (usize, NodeId);

/// A function of another module that is called directly.
#[derive(Debug, Clone, Copy)]
pub struct ImportedFunction {
    /// Where its module is in the [`Graph`].
    pub module: usize,
    pub function: NodeId,
    pub returns: Type,
    pub range: Option<Range>,
    pub is_async: bool,
}

/// The results for one module.
#[derive(Debug, Default)]
pub struct Analysis {
    /// The calls and `new`s that call functions of other modules directly.
    pub imported_calls: FxHashMap<NodeId, ImportedFunction>,
    /// The calls that run one of several methods, with the numbers of the classes, among those
    /// of the struct, whose instances have each.
    pub dispatches: FxHashMap<NodeId, Vec<(Vec<usize>, ImportedFunction)>>,
    /// Functions that can be called directly.
    pub direct: FxHashMap<NodeId, Direct>,
    /// The calls of them that do.
    direct_calls: FxHashMap<NodeId, NodeId>,
    /// The calls that `await` gets the result of, with the frame that awaits it.
    pub awaited: FxHashMap<NodeId, FrameId>,
    /// Each `await Promise.all([…])`, and the calls in the literals of those.
    pub together: FxHashSet<NodeId>,
    /// The calls whose promise an async function returns, where it runs nothing else after that.
    /// Those of async functions are in `together`, too.
    pub late: FxHashSet<NodeId>,
    /// The constants that hold the promise of a call which only `await`s use, with the calls. Those
    /// are in `together`, too.
    pub held: FxHashMap<SymbolId, NodeId>,
    /// The calls whose generator a loop, `yield*`, `...` or `Array.from` goes through right away, or
    /// would if they are of one, with the frame that does.
    pub generating: FxHashMap<NodeId, FrameId>,
    /// Parameters of them that are passed as a `&js::Value`.
    pub by_reference: FxHashSet<SymbolId>,
    pub frames: Vec<Frame>,
    pub frame_of: FxHashMap<NodeId, FrameId>,
    pub variables: FxHashMap<SymbolId, Variable>,
    /// Those that share a binding with others of the same frame, with their places in it.
    pub slots: FxHashMap<SymbolId, usize>,
    pub private_names: Vec<PrivateNameInfo>,
    /// The private names each class declares.
    pub class_private_names: FxHashMap<NodeId, Vec<usize>>,
    /// What each `#name` refers to.
    pub private_references: FxHashMap<NodeId, usize>,
    /// Names of statics and constants, and of functions' items.
    pub statics: FxHashMap<Capture, String>,
    pub items: Names,
    /// Whether `Math.x` can't have been changed by the program.
    pub math_is_intrinsic: bool,
    /// The constants that hold a function of `Math`.
    math_names: FxHashMap<SymbolId, MathFunction>,
    /// What the program can change of the language.
    pub changes: Changes,
    /// Whether it is known how large integers get, so that `BigInt`s have a width.
    has_ranges: bool,
    /// The constants that hold a regular expression that is only used for `test`.
    pub patterns: FxHashMap<SymbolId, Pattern>,
    /// The constants that hold a regular expression whose object nothing sees.
    pub held_patterns: FxHashMap<SymbolId, HeldPattern>,
    /// The constants whose array can be on the stack.
    pub arrays: FxHashSet<SymbolId>,
    /// The constants whose array changes, but which only the function that made it uses.
    pub local_lists: FxHashSet<SymbolId>,
    /// The rest parameters that need no array, which are references to the arguments.
    pub slices: FxHashSet<SymbolId>,
    /// The `arguments.length` that need no object.
    pub argument_counts: FxHashSet<NodeId>,
    /// The `arguments[…]` and `….apply(…, arguments)` that need no object for `arguments`.
    pub argument_reads: FxHashSet<NodeId>,
    /// Nodes that contain `yield` or `await` of their own frame.
    pub suspending: FxHashSet<NodeId>,
    /// See [`bounds::find`].
    pub inside: FxHashSet<NodeId>,
    /// The member expressions whose value nothing changes where it is stored while the program uses
    /// it, and the `for`-`of` loops that don't change the list they go through.
    pub unchanged: FxHashSet<NodeId>,
    /// The calls of functions of the program that run nothing but the program's own code, which
    /// can be seen as a whole, and don't wait for anything, with the numbers of the functions.
    pub quiet: FxHashMap<NodeId, Vec<usize>>,
    /// What functions change, by those numbers.
    pub function_changes: Arc<borrows::Changes>,
    /// The parameters that are only called, and the functions without an object that they get.
    pub on_stack: passed::Passed,
    /// Where functions have the value of a variable whose binding others share, which are the
    /// frames in and below which nothing changes it.
    pub values: FxHashSet<(FrameId, SymbolId)>,
    /// The function declarations whose objects only this statement next to them needs first.
    pub late_functions: FxHashMap<SymbolId, NodeId>,
    /// What the whole-program analysis proved.
    pub known: Known,
    /// The classes that are Rust structs.
    pub structs: Structs,
}

#[derive(Clone, Copy)]
pub(crate) struct Reference {
    pub(crate) symbol: SymbolId,
    pub(crate) frame: FrameId,
    ordinal: u32,
    /// In the same `case` as the declaration, if that is directly in a `switch`.
    is_ordered: bool,
}

/// Assignments whose types matter, by node.
pub(crate) enum Assigned {
    Declarator(NodeId),
    Assignment(NodeId),
    Update(NodeId),
    /// A parameter that is given the argument at this index of each of these calls.
    Arguments(usize, Vec<NodeId>),
    /// The parameter at this index of a closure.
    Callback(usize, NodeId),
    /// The same for a function that is a value without an object.
    Passed(usize, NodeId),
    /// A declaration without a value.
    Undefined,
    /// The `let` or `const` of this `for`-`of` loop, which is given what it goes through.
    Element(NodeId),
    /// Of an entry in that, the key or else the value.
    Entry(NodeId, bool),
    /// A property of what this declarator takes apart.
    Property(NodeId),
    /// The `let` or `const` of a `for`-`in` loop.
    Name,
    Anything,
}

/// How many parameters a function has, and the index of its rest parameter.
type Counts = (usize, Option<usize>);

/// A call of a variable's or a property's value.
struct Call {
    node: NodeId,
    callee: Callee,
    /// How many arguments it has, if that is known.
    arguments: Option<usize>,
    /// How many are left without those at the end that evaluating does nothing for.
    needed: usize,
    /// The index of the first that is spread.
    spread: Option<usize>,
}

impl Call {
    /// Whether a function with this many parameters can be called directly. If it has fewer than
    /// there are arguments, those are left out. A rest parameter takes any number of them.
    fn fits(&self, (count, rest): Counts) -> bool {
        match rest {
            Some(rest) => self.spread.is_none_or(|index| index >= rest),
            None => self
                .arguments
                .is_some_and(|arguments| arguments <= count || self.needed <= count),
        }
    }
}

#[derive(Clone, Copy)]
enum Callee {
    Variable(SymbolId),
    /// The member expression.
    Member(NodeId),
    /// What a `new` expression constructs.
    New,
}

pub(crate) struct Collector<'s, 'a> {
    pub(crate) scoping: &'s Scoping,
    pub(crate) nodes: &'s AstNodes<'a>,
    pub(crate) frames: Vec<Frame>,
    /// The scopes of the functions that hold scripts.
    scripts: FxHashSet<ScopeId>,
    frame_of: FxHashMap<NodeId, FrameId>,
    current: FrameId,
    ordinal: u32,
    scopes: Vec<ScopeId>,
    scope_frames: FxHashMap<ScopeId, FrameId>,
    declared: FxHashMap<SymbolId, u32>,
    pub(crate) references: Vec<Reference>,
    pub(crate) assigned: FxHashMap<SymbolId, Vec<Assigned>>,
    cases: Vec<(ScopeId, usize)>,
    case_of: FxHashMap<SymbolId, usize>,
    private_names: Vec<PrivateNameInfo>,
    class_private_names: FxHashMap<NodeId, Vec<usize>>,
    private_scopes: Vec<FxHashMap<String, usize>>,
    /// The private names of the classes at the top level, as moved static members have them.
    private_members: FxHashMap<String, usize>,
    private_references: FxHashMap<NodeId, usize>,
    private_uses: Vec<(usize, FrameId)>,
    math_is_intrinsic: bool,
    /// The variables that the declarations of functions in blocks assign.
    block_assignments: &'s FxHashMap<NodeId, SymbolId>,
    /// See [`Analysis::slices`].
    slices: FxHashSet<SymbolId>,
    argument_counts: FxHashMap<NodeId, FrameId>,
    /// The same for [`Analysis::argument_reads`].
    argument_reads: FxHashMap<NodeId, FrameId>,
    suspending: FxHashSet<NodeId>,
    awaited: FxHashMap<NodeId, FrameId>,
    /// See [`Analysis::together`].
    together: FxHashSet<NodeId>,
    /// See [`Analysis::late`].
    late: FxHashSet<NodeId>,
    /// The functions that could return a promise as a `js::Task`.
    passing: Vec<Passing>,
    /// See [`Analysis::held`].
    held: FxHashMap<SymbolId, NodeId>,
    /// Each `await Promise.all(list.map((it) => f(it)))` there, with `list.map(…)` and what makes
    /// the promises.
    mapped: Vec<[NodeId; 3]>,
    generating: FxHashMap<NodeId, FrameId>,
    nodes_open: Vec<(NodeId, FrameId)>,
    hoisted_in_same_frame: Vec<SymbolId>,
    parameters: FxHashSet<SymbolId>,
    calls: Vec<Call>,
    direct: FxHashMap<NodeId, (FrameId, Direct)>,
    /// The functions that could be closures.
    callbacks: FxHashMap<NodeId, (FrameId, Direct)>,
    /// The functions inside others, and those in constants, that could be called directly.
    locals: FxHashMap<NodeId, (FrameId, Direct)>,
    /// The function expressions that could be values without objects.
    functions: FxHashMap<NodeId, Direct>,
    /// What code uses of the function it is in, with its frame.
    own_uses: Vec<(Capture, FrameId)>,
    /// The constructors of classes that have one.
    constructors: FxHashMap<NodeId, NodeId>,
    /// The functions that are only called directly for structs: private methods, constructors of
    /// classes that extend others, and methods that use `super`.
    only_for_structs: Vec<NodeId>,
    /// The ordinals before and after each top-level statement that calls nothing.
    quiet: Vec<(u32, u32)>,
}

/// A function that isn't async and returns the value of a call.
struct Passing {
    function: NodeId,
    call: NodeId,
    /// The nodes in the call that are in [`Collector::together`], if it is a `Promise.all(…)`.
    parts: Option<Vec<NodeId>>,
}

impl Passing {
    /// Has the call make a promise with an object.
    fn forget(&self, draft: &mut Draft<'_, '_>) {
        let (collector, direct) = (&mut draft.collector, &mut draft.direct);
        if let Some(function) = direct.get_mut(&self.function) {
            function.passes = None;
        }
        if collector.late.remove(&self.call) {
            collector.together.remove(&self.call);
        }
        for part in self.parts.iter().flatten() {
            collector.together.remove(part);
        }
        collector.mapped.retain(|nodes| {
            let is_kept = nodes[0] != self.call;
            if !is_kept {
                direct.remove(&nodes[2]);
            }
            is_kept
        });
    }
}

/// `IsSimpleParameterList`.
fn is_simple(params: &FormalParameters<'_>) -> bool {
    params.rest.is_none()
        && params.items.iter().all(|it| {
            it.initializer.is_none() && matches!(it.pattern, BindingPattern::BindingIdentifier(_))
        })
}

impl<'a> Collector<'_, 'a> {
    /// Whether this is of a `let` that gives its variable `undefined`, not one that a `for`-`in`
    /// or `for`-`of` loop gives its values.
    fn is_undefined_let(&self, declarator: NodeId) -> bool {
        let mut parents = self.nodes.ancestor_kinds(declarator);
        let declaration = parents.next();
        matches!(
            declaration,
            Some(AstKind::VariableDeclaration(it)) if it.kind == VariableDeclarationKind::Let
        ) && !matches!(
            parents.next(),
            Some(AstKind::ForInStatement(_) | AstKind::ForOfStatement(_))
        )
    }

    /// The `for`-`of` loop whose `let` or `const` this is of.
    fn element_loop(&self, declarator: NodeId) -> Option<NodeId> {
        let mut parents = self.nodes.ancestor_kinds(declarator);
        match (parents.next()?, parents.next()?) {
            (AstKind::VariableDeclaration(it), AstKind::ForOfStatement(of))
                if !it.kind.is_var() && !it.kind.is_using() =>
            {
                Some(of.node_id.get())
            }
            _ => None,
        }
    }

    /// Whether this is the `let` or `const` of a `for`-`in` loop, whose values are Strings.
    fn is_name(&self, declarator: NodeId) -> bool {
        let mut parents = self.nodes.ancestor_kinds(declarator);
        matches!(parents.next(), Some(AstKind::VariableDeclaration(it)) if !it.kind.is_var())
            && matches!(parents.next(), Some(AstKind::ForInStatement(_)))
    }

    /// The variable whose first value is `function`, or an object or list literal that has it.
    fn variable_with(&self, function: NodeId) -> Option<SymbolId> {
        let mut inner = self.nodes.kind(function).span();
        for parent in self.nodes.ancestor_kinds(function) {
            match parent {
                AstKind::ObjectProperty(it) if it.value.span().contains_inclusive(inner) => {}
                AstKind::ObjectMethodProperty(it) if !it.key.span().contains_inclusive(inner) => {}
                AstKind::ObjectExpression(_)
                | AstKind::ArrayExpression(_)
                | AstKind::ParenthesizedExpression(_) => {}
                AstKind::VariableDeclarator(it) => {
                    return match &it.id {
                        BindingPattern::BindingIdentifier(id) => id.symbol_id.get(),
                        _ => None,
                    };
                }
                _ => return None,
            }
            inner = parent.span();
        }
        None
    }

    fn tick(&mut self) -> u32 {
        self.ordinal += 1;
        self.ordinal
    }

    fn in_frame(
        &mut self,
        node: NodeId,
        kind: FrameKind,
        hoisted: Option<SymbolId>,
        visit: impl FnOnce(&mut Self),
    ) {
        let created = self.tick();
        let id = FrameId(self.frames.len());
        self.frames.push(Frame {
            parent: Some(self.current),
            kind,
            is_derived_constructor: false,
            hoisted,
            created,
            value_of: self.variable_with(node),
            captures: Vec::new(),
            shared: Vec::new(),
            uses_arguments: false,
            uses_argument_count: false,
            uses_more_of_call: false,
            reads_arguments: false,
            is_sloppy: false,
            has_simple_parameters: false,
            is_script: false,
            shares_arguments: false,
            mapped: Vec::new(),
            uses_this: false,
            uses_call: false,
            uses_super: false,
            is_inlined: false,
            is_called: false,
            itself: None,
            lends_this: false,
            returns: Vec::new(),
            names: FxHashMap::default(),
            used: Names::default(),
        });
        self.frame_of.insert(node, id);
        let outer = std::mem::replace(&mut self.current, id);
        visit(self);
        self.current = outer;
    }

    fn note_strictness(&mut self, scope: Option<ScopeId>) {
        let is_strict = scope.is_none_or(|it| self.scoping.scope_flags(it).is_strict_mode());
        let is_script = scope.is_some_and(|it| self.scripts.contains(&it));
        let frame = &mut self.frames[self.current.0];
        frame.is_sloppy = !is_strict;
        frame.is_script = is_script;
    }

    /// Notes a use of the `this`, `arguments` and so on of the function this is in.
    fn use_own(&mut self, what: Capture) {
        self.use_for(what, false);
    }

    /// The function whose `this` and `arguments` the code has.
    fn owner(&self) -> FrameId {
        let mut frame = self.current;
        while self.frames[frame.0].kind == FrameKind::Arrow {
            frame = self.frames[frame.0].parent.unwrap_or(PROGRAM);
        }
        frame
    }

    /// Whether this use of `Math` only takes functions out of it, by their names.
    fn is_taken_apart(&self, it: &IdentifierReference<'a>) -> bool {
        matches!(self.nodes.parent_kind(it.node_id()), AstKind::VariableDeclarator(declarator)
            if math_names::takes_from_math(self.scoping, declarator))
    }

    /// Whether this use of `arguments` only reads its elements, so that it doesn't matter
    /// whether they are tied to parameters that nothing assigns.
    fn only_reads_arguments(&self, it: &IdentifierReference<'a>) -> bool {
        let mut parents = self.nodes.ancestor_kinds(it.node_id.get());
        let is_method = |callee: &Expression<'_>, name: &str| matches!(callee, Expression::StaticMemberExpression(it) if it.property.name == name);
        let member = match parents.next() {
            Some(AstKind::SpreadElement(_)) => return true,
            Some(AstKind::CallExpression(call)) => {
                let index = call.arguments.iter().position(|own| own.span() == it.span);
                return match &call.callee {
                    // `f.apply(this, arguments)` and `Array.prototype.slice.call(arguments)`
                    callee if is_method(callee, "apply") => index == Some(1),
                    Expression::StaticMemberExpression(callee)
                        if callee.property.name == "call" =>
                    {
                        index == Some(0) && is_method(&callee.object, "slice")
                    }
                    _ => false,
                };
            }
            Some(AstKind::StaticMemberExpression(member)) => member.span,
            Some(AstKind::ComputedMemberExpression(member)) if member.object.span() == it.span => {
                member.span
            }
            _ => return false,
        };
        match parents.next() {
            Some(AstKind::AssignmentExpression(it)) => it.left.span() != member,
            Some(AstKind::CallExpression(it)) => it.callee.span() != member,
            Some(AstKind::ForInStatement(it)) => it.left.span() != member,
            Some(AstKind::ForOfStatement(it)) => it.left.span() != member,
            Some(AstKind::UnaryExpression(it)) => it.operator != UnaryOperator::Delete,
            Some(
                AstKind::UpdateExpression(_)
                | AstKind::TaggedTemplateExpression(_)
                | AstKind::ArrayAssignmentTarget(_)
                | AstKind::AssignmentTargetWithDefault(_)
                | AstKind::AssignmentTargetPropertyProperty(_)
                | AstKind::AssignmentTargetRest(_),
            )
            | None => false,
            Some(_) => true,
        }
    }

    /// The parameters of a function whose body was visited that are tied to its `arguments`.
    fn mapped_parameters(
        &self,
        frame: FrameId,
        params: &FormalParameters<'a>,
    ) -> Vec<Option<SymbolId>> {
        let frame = &self.frames[frame.0];
        if !frame.is_sloppy || !frame.uses_arguments || !is_simple(params) {
            return Vec::new();
        }
        let ids = params.items.iter();
        let ids = ids.flat_map(|it| it.pattern.get_binding_identifiers());
        let mut mapped: Vec<_> = ids.map(|id| id.symbol_id.get()).collect();
        let is_mutated =
            |it: &Option<SymbolId>| it.is_some_and(|it| self.scoping.symbol_is_mutated(it));
        if !frame.shares_arguments && !mapped.iter().any(is_mutated) {
            return Vec::new();
        }
        // The last parameter with a name is the one that the name stands for.
        for index in 0..mapped.len() {
            let is_unused = mapped[index].is_some_and(|it| self.scoping.symbol_is_unused(it));
            if is_unused || mapped[index + 1..].contains(&mapped[index]) {
                mapped[index] = None;
            }
        }
        mapped
    }

    /// `is_super` is whether this is for a `super` or `new.target`.
    fn use_for(&mut self, what: Capture, is_super: bool) {
        self.own_uses.push((what, self.current));
        let frame = self.owner();
        if self.frames[frame.0].kind == FrameKind::Program {
            return;
        }
        if what == Capture::This {
            self.frames[frame.0].uses_this = true;
        } else if is_super {
            self.frames[frame.0].uses_super = true;
        } else {
            self.frames[frame.0].uses_call = true;
            self.frames[frame.0].uses_more_of_call = true;
        }
        if what == Capture::Arguments {
            self.frames[frame.0].uses_arguments = true;
        }
    }

    /// Whether this reads how many arguments the function it is in got.
    fn is_argument_count(&self, it: &StaticMemberExpression<'a>) -> bool {
        let kind = self.frames[self.current.0].kind;
        !it.optional
            && it.property.name == "length"
            && matches!(&it.object, Expression::Identifier(id)
                if id.name == "arguments" && self.symbol(id).is_none())
            && !matches!(kind, FrameKind::Arrow | FrameKind::Program)
            && self.has_arguments()
    }

    /// Notes that what uses this member needs its object too.
    fn needs_object(&mut self, member: &Expression<'a>) {
        if let Expression::StaticMemberExpression(it) = member
            && self.argument_counts.remove(&it.node_id.get()).is_some()
        {
            self.use_own(Capture::Arguments);
        }
    }

    /// The `arguments.length` in functions that do nothing else with `arguments`, so that
    /// nothing changes it.
    fn lasting_argument_counts(&mut self) -> FxHashSet<NodeId> {
        for frame in &mut self.frames {
            frame.uses_argument_count &= !frame.uses_arguments;
        }
        let counts = self.argument_counts.iter();
        let lasting = counts.filter(|(_, frame)| self.frames[frame.0].uses_argument_count);
        lasting.map(|(node, _)| *node).collect()
    }

    /// The same for the other uses that don't need the object.
    fn lasting_argument_reads(&self) -> FxHashSet<NodeId> {
        let reads = self.argument_reads.iter();
        let lasting = reads.filter(|(_, frame)| !self.frames[frame.0].uses_arguments);
        lasting.map(|(node, _)| *node).collect()
    }

    /// Whether an expression is the `arguments` of the function it is in.
    fn is_own_arguments(&self, it: &Expression<'a>) -> bool {
        let kind = self.frames[self.current.0].kind;
        matches!(it, Expression::Identifier(id)
            if id.name == "arguments" && self.symbol(id).is_none())
            && !matches!(kind, FrameKind::Arrow | FrameKind::Program)
            && self.has_arguments()
    }

    /// Whether `arguments` is a function's here, if no variable has the name.
    fn has_arguments(&self) -> bool {
        !self.frames[self.owner().0].is_script
    }

    /// Notes a use of `arguments` that only needs what was passed.
    fn read_arguments(&mut self, node: NodeId) {
        self.argument_reads.insert(node, self.current);
        let frame = &mut self.frames[self.current.0];
        frame.reads_arguments = true;
        frame.uses_call = true;
        frame.uses_more_of_call = true;
    }

    /// Has a function use the object if reading `arguments` could give what was assigned to a
    /// parameter.
    fn settle_arguments(&mut self, params: &FormalParameters<'a>) {
        let frame = &self.frames[self.current.0];
        if !frame.is_sloppy || !frame.reads_arguments || frame.uses_arguments {
            return;
        }
        let patterns = params.items.iter().map(|it| &it.pattern);
        let mut ids = patterns.flat_map(|it| it.get_binding_identifiers());
        if ids.any(|id| {
            let symbol = id.symbol_id.get();
            symbol.is_some_and(|it| self.scoping.symbol_is_mutated(it))
        }) {
            self.use_own(Capture::Arguments);
        }
    }

    /// The arrow functions that use the `arguments` and so on of the function around them, and the
    /// functions that use private names of classes inside functions.
    fn uses_of_others(&self) -> FxHashSet<FrameId> {
        let mut found = FxHashSet::default();
        for &(what, mut frame) in &self.own_uses {
            if what == Capture::This && !self.frames[self.owner_of(frame).0].is_derived_constructor
            {
                continue;
            }
            while self.frames[frame.0].kind == FrameKind::Arrow {
                found.insert(frame);
                frame = self.frames[frame.0].parent.unwrap_or(PROGRAM);
            }
        }
        for &(name, from) in &self.private_uses {
            let mut frame = (!self.private_names[name].is_static).then_some(from);
            while let Some(next) = frame {
                found.insert(next);
                frame = self.frames[next.0].parent;
            }
        }
        found
    }

    /// The arrow functions that use the `this` of the function around them.
    fn uses_of_this(&self) -> FxHashSet<FrameId> {
        let mut found = FxHashSet::default();
        for &(what, mut frame) in &self.own_uses {
            while what == Capture::This && self.frames[frame.0].kind == FrameKind::Arrow {
                found.insert(frame);
                frame = self.frames[frame.0].parent.unwrap_or(PROGRAM);
            }
        }
        found
    }

    /// The function whose `this` code in a frame uses.
    fn owner_of(&self, mut frame: FrameId) -> FrameId {
        while self.frames[frame.0].kind == FrameKind::Arrow {
            frame = self.frames[frame.0].parent.unwrap_or(PROGRAM);
        }
        frame
    }

    /// Finds which `this`, `arguments` and so on closures share. Functions that are only called
    /// refer to the `this` around them.
    fn share_own(&mut self) {
        let frames = &mut self.frames;
        for frame in frames.iter_mut() {
            frame.captures.clear();
            frame.shared.clear();
            frame.lends_this = false;
        }
        for &(what, from) in &self.own_uses {
            let mut frame = home(frames, from);
            let mut passed = Vec::new();
            while frames[frame.0].kind == FrameKind::Arrow {
                passed.push(frame);
                frame = parent(frames, frame).unwrap_or(PROGRAM);
            }
            if passed.is_empty() || frames[frame.0].kind == FrameKind::Program {
                continue;
            }
            let is_lent = what == Capture::This
                && !frames[frame.0].is_derived_constructor
                && passed.iter().all(|it| frames[it.0].is_called);
            if is_lent {
                frames[frame.0].lends_this = true;
            } else {
                add(&mut frames[frame.0].shared, what);
            }
            for frame in passed {
                add(&mut frames[frame.0].captures, what);
            }
        }
    }

    fn assigns(&mut self, target: &AssignmentTarget<'a>, how: Assigned) {
        match target {
            AssignmentTarget::AssignmentTargetIdentifier(id) => self.assigns_reference(id, how),
            AssignmentTarget::ArrayAssignmentTarget(_)
            | AssignmentTarget::ObjectAssignmentTarget(_) => {
                TargetNames(self).visit_assignment_target(target);
            }
            _ => {}
        }
    }

    fn assigns_reference(&mut self, id: &IdentifierReference<'a>, how: Assigned) {
        if let Some(symbol) = self.symbol(id) {
            self.assigned.entry(symbol).or_default().push(how);
        }
    }

    fn symbol(&self, id: &IdentifierReference<'a>) -> Option<SymbolId> {
        self.scoping
            .get_reference(id.reference_id.get()?)
            .symbol_id()
    }

    /// How many arguments there are without the last ones that evaluating does nothing for.
    fn needed_arguments(&self, arguments: &[Argument<'a>]) -> usize {
        let is_needed = |it: &Argument<'a>| {
            it.as_expression().is_none_or(|it| match it {
                Expression::Identifier(id) => {
                    !self.symbol(id).is_some_and(|it| self.has_value(id, it))
                }
                it => !it.is_literal(),
            })
        };
        arguments.iter().rposition(is_needed).map_or(0, |it| it + 1)
    }

    /// Whether a variable surely has a value where this reads it.
    fn has_value(&self, id: &IdentifierReference<'a>, symbol: SymbolId) -> bool {
        let declaration = self.scoping.symbol_declaration(symbol);
        // Those of a loop over something have none in what that is.
        let mut around = self.nodes.ancestor_kinds(declaration).skip(1);
        let end = match around.next() {
            Some(AstKind::ForOfStatement(it)) => it.right.span().end,
            Some(AstKind::ForInStatement(it)) => it.right.span().end,
            _ => self.nodes.kind(declaration).span().end,
        };
        let is_before = end <= id.span.start;
        let function = |node: NodeId| {
            let mut around = self.nodes.ancestor_ids(node);
            around.find(|it| self.nodes.kind(*it).is_function_like())
        };
        let is_in_case = |node: NodeId| {
            let mut around = self.nodes.ancestor_kinds(node);
            around.any(|it| matches!(it, AstKind::SwitchCase(_)))
        };
        is_before && function(declaration) == function(id.node_id.get()) && !is_in_case(declaration)
    }

    /// Notes that something goes through what an iterator of `it` gives, right away.
    fn goes_through(&mut self, it: &Expression<'a>) {
        if let Expression::CallExpression(call) = it.get_inner_expression() {
            self.generating.insert(call.node_id.get(), self.current);
        }
        self.generating
            .insert(structs::implied_call(it), self.current);
    }

    /// Notes what is in a `Promise.all(…)` whose promise only an expression sees, whose node is `id`.
    /// Returns the nodes that are in `together` because of that, if this is one.
    fn note_all(&mut self, id: NodeId, call: &CallExpression<'a>) -> Option<Vec<NodeId>> {
        if let Some((promise, all)) = structs::all_of(call)
            && self.symbol(promise).is_none()
        {
            let elements = all.elements.iter().filter_map(|it| it.as_expression());
            let calls = elements.filter_map(|it| match it {
                Expression::CallExpression(call) => Some(call.node_id.get()),
                _ => None,
            });
            let calls: Vec<_> = calls.collect();
            self.together.extend(&calls);
            return Some(calls);
        }
        if let Some(all) = structs::MappedAll::of(call)
            && self.symbol(all.promise).is_none()
        {
            let nodes = [id, all.map.node_id.get(), all.maker.node_id()];
            self.together.extend(&nodes[1..]);
            self.mapped.push(nodes);
            return Some(nodes[1..].to_vec());
        }
        None
    }

    /// Notes the calls whose promises an async function returns with `value`.
    fn note_late(&mut self, value: &Expression<'a>) {
        match value.get_inner_expression() {
            Expression::CallExpression(call) => {
                let id = call.node_id.get();
                if self.note_all(id, call).is_none() {
                    self.together.insert(id);
                }
                self.late.insert(id);
            }
            Expression::ConditionalExpression(it) => {
                self.note_late(&it.consequent);
                self.note_late(&it.alternate);
            }
            Expression::LogicalExpression(it) => self.note_late(&it.right),
            Expression::SequenceExpression(it) => {
                if let Some(last) = it.expressions.last() {
                    self.note_late(last);
                }
            }
            _ => {}
        }
    }

    /// Notes the call that a function returns the value of, which isn't async.
    fn note_passing(&mut self, function: NodeId, value: &Expression<'a>) {
        if let Expression::CallExpression(call) = value.get_inner_expression() {
            let call_id = call.node_id.get();
            let parts = self.note_all(call_id, call);
            self.passing.push(Passing {
                function,
                call: call_id,
                parts,
            });
        }
    }

    /// The function that ends with this `return` without running anything else after it, and whether
    /// it is async.
    fn ended_by(&self, node: NodeId) -> Option<(NodeId, bool)> {
        let has_using = |statements: &[Statement<'_>]| {
            let mut declared = statements.iter().filter_map(|it| match it {
                Statement::VariableDeclaration(it) => Some(it.kind),
                _ => None,
            });
            declared.any(VariableDeclarationKind::is_using)
        };
        for around in self.nodes.ancestor_kinds(node) {
            match around {
                AstKind::Function(it) => {
                    return (!it.generator).then_some((it.node_id.get(), it.r#async));
                }
                AstKind::ArrowFunctionExpression(it) => {
                    return Some((it.node_id.get(), it.r#async));
                }
                AstKind::FunctionBody(it) if !has_using(&it.statements) => {}
                AstKind::BlockStatement(it) if !has_using(&it.body) => {}
                AstKind::IfStatement(_)
                | AstKind::WhileStatement(_)
                | AstKind::DoWhileStatement(_)
                | AstKind::LabeledStatement(_) => {}
                // It could close an iterator, for example.
                _ => return None,
            }
        }
        None
    }

    fn suspend(&mut self) {
        for (node, frame) in self.nodes_open.iter().rev() {
            if *frame != self.current {
                break;
            }
            self.suspending.insert(*node);
        }
    }

    fn uses_private(&mut self, id: &PrivateIdentifier<'a>) {
        let name = self
            .private_scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(&*id.name))
            .or_else(|| self.private_members.get(&*id.name));
        if let Some(&name) = name {
            self.private_references.insert(id.node_id.get(), name);
            self.private_uses.push((name, self.current));
        }
    }
}

/// Marks every identifier an assignment pattern assigns, without visiting expressions.
struct TargetNames<'c, 's, 'a>(&'c mut Collector<'s, 'a>);

impl<'a> Visit<'a> for TargetNames<'_, '_, 'a> {
    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = it {
            self.0.assigns_reference(id, Assigned::Anything);
        }
    }

    fn visit_assignment_target_property_identifier(
        &mut self,
        it: &oxc_ast::ast::AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.0.assigns_reference(&it.binding, Assigned::Anything);
    }

    fn visit_expression(&mut self, _: &Expression<'a>) {}
}

fn add<T: PartialEq>(list: &mut Vec<T>, item: T) {
    if !list.contains(&item) {
        list.push(item);
    }
}

impl<'a> Visit<'a> for Collector<'_, 'a> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        self.nodes_open.push((kind.node_id(), self.current));
    }

    fn leave_node(&mut self, _: AstKind<'a>) {
        self.nodes_open.pop();
    }

    fn enter_scope(&mut self, _: ScopeFlags, scope: &Cell<Option<ScopeId>>) {
        if let Some(scope) = scope.get() {
            self.scopes.push(scope);
            self.scope_frames.insert(scope, self.current);
        }
    }

    fn leave_scope(&mut self) {
        self.scopes.pop();
    }

    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        let ordinal = self.tick();
        if let Some(symbol) = it.symbol_id.get() {
            self.declared.entry(symbol).or_insert(ordinal);
            let scope = self.scoping.symbol_scope_id(symbol);
            if let Some((_, case)) = self.cases.iter().rev().find(|(switch, _)| *switch == scope) {
                self.case_of.insert(symbol, *case);
            }
        }
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        let ordinal = self.tick();
        let Some(symbol) = self.symbol(it) else {
            match &*it.name {
                "arguments" if self.has_arguments() => {
                    self.use_own(Capture::Arguments);
                    if !self.only_reads_arguments(it) {
                        let owner = self.owner();
                        self.frames[owner.0].shares_arguments = true;
                    }
                }
                // Reads of `Math.x` skip this, see `visit_static_member_expression`.
                "Math" if self.is_taken_apart(it) => {}
                "Math" | "globalThis" | "global" => self.math_is_intrinsic = false,
                _ => {}
            }
            return;
        };
        let scope = self.scoping.symbol_scope_id(symbol);
        let case = self.cases.iter().rev().find(|(switch, _)| *switch == scope);
        let is_ordered =
            case.is_none_or(|(_, case)| self.case_of.get(&symbol).is_some_and(|of| of == case));
        self.references.push(Reference {
            symbol,
            frame: self.current,
            ordinal,
            is_ordered,
        });
    }

    /// Exporting a variable doesn't use its value.
    fn visit_export_specifier(&mut self, _: &ExportSpecifier<'a>) {
        self.tick();
    }

    fn visit_statement(&mut self, it: &Statement<'a>) {
        let start = self.ordinal;
        walk::walk_statement(self, it);
        if self.current != FrameId(0)
            || !matches!(self.nodes.parent_kind(it.node_id()), AstKind::Program(_))
        {
            return;
        }
        if is_quiet(self.scoping, it) {
            self.quiet.push((start, self.ordinal));
        } else {
            // Keeps the statements around it apart, even if it has no references.
            self.ordinal += 1;
        }
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        if let Expression::Identifier(id) = &it.object
            && matches!(&*id.name, "Math" | "globalThis")
            && self.symbol(id).is_none()
            && !(id.name == "globalThis" && it.property.name == "Math")
        {
            return;
        }
        if self.is_argument_count(it) {
            self.argument_counts.insert(it.node_id.get(), self.current);
            let frame = &mut self.frames[self.current.0];
            frame.uses_argument_count = true;
            frame.uses_call = true;
            return;
        }
        walk::walk_static_member_expression(self, it);
    }

    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        if !it.optional
            && self.is_own_arguments(&it.object)
            && let Expression::Identifier(id) = &it.object
            && self.only_reads_arguments(id)
        {
            self.read_arguments(it.node_id.get());
            self.visit_expression(&it.expression);
            return;
        }
        walk::walk_computed_member_expression(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        walk::walk_unary_expression(self, it);
        if it.operator == UnaryOperator::Delete {
            self.needs_object(&it.argument);
        }
    }

    fn visit_tagged_template_expression(&mut self, it: &TaggedTemplateExpression<'a>) {
        walk::walk_tagged_template_expression(self, it);
        self.needs_object(&it.tag);
    }

    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        if let SimpleAssignmentTarget::StaticMemberExpression(member) = it
            && let Expression::Identifier(id) = &member.object
        {
            // `Math.x = …` changes it.
            self.visit_identifier_reference(id);
            return;
        }
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        // The initialiser runs before the variables are initialised.
        self.nodes_open.push((it.node_id.get(), self.current));
        if let Some(init) = &it.init {
            self.visit_expression(init);
        }
        self.visit_binding_pattern(&it.id);
        self.nodes_open.pop();
        self.constant_may_be_local(it);
        if let BindingPattern::BindingIdentifier(id) = &it.id
            && let Some(symbol) = id.symbol_id.get()
        {
            let how = if it.init.is_some() {
                Assigned::Declarator(it.node_id.get())
            } else if self.is_undefined_let(it.node_id.get()) {
                Assigned::Undefined
            } else if let Some(of) = self.element_loop(it.node_id.get()) {
                Assigned::Element(of)
            } else if self.is_name(it.node_id.get()) {
                Assigned::Name
            } else {
                Assigned::Anything
            };
            self.assigned.entry(symbol).or_default().push(how);
        } else if it.init.is_some()
            && let Some(taken) = structs::taken_apart(&it.id)
        {
            for taken in taken {
                let how = Assigned::Property(it.node_id.get());
                self.assigned.entry(taken.symbol).or_default().push(how);
            }
        } else {
            let of = self.element_loop(it.node_id.get());
            let variables = of.and_then(|of| match self.nodes.kind(of) {
                AstKind::ForOfStatement(it) => Some((of, LoopVariables::of(it)?)),
                _ => None,
            });
            if let Some((of, variables)) = variables {
                for (symbol, is_key) in variables.symbols().zip([true, false]) {
                    if let Some(symbol) = symbol {
                        let how = Assigned::Entry(of, is_key);
                        self.assigned.entry(symbol).or_default().push(how);
                    }
                }
                return;
            }
            for id in it.id.get_binding_identifiers() {
                if let Some(symbol) = id.symbol_id.get() {
                    self.assigned
                        .entry(symbol)
                        .or_default()
                        .push(Assigned::Anything);
                }
            }
        }
    }

    fn visit_assignment_pattern(&mut self, it: &AssignmentPattern<'a>) {
        self.visit_expression(&it.right);
        self.visit_binding_pattern(&it.left);
    }

    fn visit_formal_parameter(&mut self, it: &oxc_ast::ast::FormalParameter<'a>) {
        if let Some(initializer) = &it.initializer {
            self.visit_expression(initializer);
        }
        self.visit_binding_pattern(&it.pattern);
    }

    fn visit_formal_parameters(&mut self, it: &FormalParameters<'a>) {
        walk::walk_formal_parameters(self, it);
        let rest = it.rest.iter().map(|rest| &rest.rest.argument);
        for pattern in it.items.iter().map(|item| &item.pattern).chain(rest) {
            for id in pattern.get_binding_identifiers() {
                if let Some(symbol) = id.symbol_id.get() {
                    self.parameters.insert(symbol);
                    self.assigned
                        .entry(symbol)
                        .or_default()
                        .push(Assigned::Anything);
                }
            }
        }
    }

    fn visit_catch_parameter(&mut self, it: &oxc_ast::ast::CatchParameter<'a>) {
        walk::walk_catch_parameter(self, it);
        for id in it.pattern.get_binding_identifiers() {
            if let Some(symbol) = id.symbol_id.get() {
                self.assigned
                    .entry(symbol)
                    .or_default()
                    .push(Assigned::Anything);
            }
        }
    }

    fn visit_assignment_target_with_default(&mut self, it: &AssignmentTargetWithDefault<'a>) {
        self.visit_expression(&it.init);
        self.visit_assignment_target(&it.binding);
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        let kind = AstKind::ForInStatement(self.alloc(it));
        self.enter_node(kind);
        self.enter_scope(ScopeFlags::empty(), &it.scope_id);
        self.visit_expression(&it.right);
        self.visit_for_statement_left(&it.left);
        self.for_left(&it.left);
        self.visit_statement(&it.body);
        self.leave_scope();
        self.leave_node(kind);
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        let kind = AstKind::ForOfStatement(self.alloc(it));
        self.enter_node(kind);
        self.enter_scope(ScopeFlags::empty(), &it.scope_id);
        self.goes_through(&it.right);
        self.visit_expression(&it.right);
        self.visit_for_statement_left(&it.left);
        self.for_left(&it.left);
        self.visit_statement(&it.body);
        if it.r#await {
            self.suspend();
        }
        self.leave_scope();
        self.leave_node(kind);
    }

    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        self.assigns(&it.left, Assigned::Assignment(it.node_id.get()));
        walk::walk_assignment_expression(self, it);
    }

    fn visit_update_expression(&mut self, it: &UpdateExpression<'a>) {
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &it.argument {
            self.assigns_reference(id, Assigned::Update(it.node_id.get()));
        }
        walk::walk_update_expression(self, it);
    }

    fn visit_switch_statement(&mut self, it: &SwitchStatement<'a>) {
        let kind = AstKind::SwitchStatement(self.alloc(it));
        self.enter_node(kind);
        self.visit_expression(&it.discriminant);
        self.enter_scope(ScopeFlags::empty(), &it.scope_id);
        let scope = it.scope_id.get();
        for (index, case) in it.cases.iter().enumerate() {
            self.cases.extend(scope.map(|scope| (scope, index)));
            self.visit_switch_case(case);
            if scope.is_some() {
                self.cases.pop();
            }
        }
        self.leave_scope();
        self.leave_node(kind);
    }

    fn visit_switch_case(&mut self, it: &SwitchCase<'a>) {
        walk::walk_switch_case(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        let hoisted = it
            .is_declaration()
            .then(|| it.id.as_ref()?.symbol_id.get())
            .flatten();
        if let Some(symbol) = hoisted {
            self.declared.insert(symbol, 0);
            self.assigned
                .entry(symbol)
                .or_default()
                .push(Assigned::Anything);
            self.hoisted_in_same_frame.push(symbol);
        }
        if hoisted.is_none()
            && let Some(name) = it.id.as_ref().and_then(|id| id.symbol_id.get())
            && self.scoping.symbol_is_mutated(name)
        {
            // Assignments to its own name throw or, in sloppy code, do nothing.
            self.assigned
                .entry(name)
                .or_default()
                .push(Assigned::Anything);
        }
        let is_top_level = self.current == PROGRAM && self.scopes.len() == 1;
        self.in_frame(it.node_id.get(), FrameKind::Function, hoisted, |this| {
            this.note_strictness(it.scope_id.get());
            walk::walk_function(this, it, flags);
            this.settle_arguments(&it.params);
            this.frames[this.current.0].has_simple_parameters = is_simple(&it.params);
            this.frames[this.current.0].mapped = this.mapped_parameters(this.current, &it.params);
        });
        if let Some(variable) = self.block_assignments.get(&it.node_id.get()) {
            let assigned = self.assigned.entry(*variable).or_default();
            assigned.push(Assigned::Anything);
            return;
        }
        if let Some(symbol) = hoisted
            && is_top_level
            && !self.scoping.symbol_is_mutated(symbol)
        {
            self.may_be_direct(
                it,
                self.scoping.symbol_name(symbol).to_owned(),
                Some(symbol),
            );
        } else if let Some(symbol) = hoisted
            && !is_top_level
            && let Some(body) = &it.body
        {
            let is_plain = !it.r#async && !it.generator && self.uses_no_caller(it.node_id.get());
            if is_plain {
                self.may_be_local(it.node_id.get(), symbol, &it.params, Some(&body.statements));
            }
        }
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        self.frames[self.current.0].returns.push(it.node_id.get());
        if let Some(value) = &it.argument {
            match self.ended_by(it.node_id.get()) {
                Some((_, true)) => self.note_late(value),
                Some((function, false)) => self.note_passing(function, value),
                None => {}
            }
        }
        walk::walk_return_statement(self, it);
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.in_frame(it.node_id.get(), FrameKind::Arrow, None, |this| {
            this.note_strictness(it.scope_id.get());
            match it.body.as_expression() {
                Some(value) if it.r#async => this.note_late(value),
                Some(value) => this.note_passing(it.node_id.get(), value),
                None => {}
            }
            walk::walk_arrow_function_expression(this, it);
        });
    }

    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        self.visit_decorators(&it.decorators);
        self.visit_property_key(&it.key);
        if let Some(value) = &it.value {
            self.in_frame(it.node_id.get(), FrameKind::ClassElement, None, |this| {
                this.visit_expression(value);
            });
        }
    }

    fn visit_accessor_property(&mut self, it: &oxc_ast::ast::AccessorProperty<'a>) {
        self.visit_decorators(&it.decorators);
        self.visit_property_key(&it.key);
        if let Some(value) = &it.value {
            self.in_frame(it.node_id.get(), FrameKind::ClassElement, None, |this| {
                this.visit_expression(value);
            });
        }
    }

    fn visit_static_block(&mut self, it: &StaticBlock<'a>) {
        self.in_frame(it.node_id.get(), FrameKind::ClassElement, None, |this| {
            walk::walk_static_block(this, it);
        });
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        let is_top_level = self.current == PROGRAM && self.scopes.len() <= 1;
        let mut names: FxHashMap<String, usize> = FxHashMap::default();
        let mut declared = Vec::new();
        let mut declare = |this: &mut Self, name: String| {
            if let Entry::Vacant(entry) = names.entry(name) {
                let id = this.private_names.len();
                this.private_names.push(PrivateNameInfo {
                    name: entry.key().clone(),
                    frame: this.current,
                    is_static: is_top_level,
                });
                entry.insert(id);
                declared.push(id);
            }
        };
        for element in &it.body.body {
            let key = match element {
                ClassElement::MethodDefinition(method) => &method.key,
                ClassElement::PropertyDefinition(property) => &property.key,
                ClassElement::AccessorProperty(property) => {
                    // Its value is in a private field nothing else can name.
                    declare(self, accessor_storage(property.node_id.get()));
                    &property.key
                }
                _ => continue,
            };
            if let oxc_ast::ast::PropertyKey::PrivateIdentifier(id) = key {
                declare(self, id.name.to_string());
            }
        }
        for element in &it.body.body {
            if let ClassElement::AccessorProperty(property) = element {
                let id = names[&accessor_storage(property.node_id.get())];
                self.private_references.insert(property.node_id.get(), id);
            }
        }
        self.class_private_names.insert(it.node_id.get(), declared);
        if is_top_level && let Some(class) = &it.id {
            let members = names.iter();
            let members = members.map(|(name, id)| (format!("{}.{name}", class.name), *id));
            self.private_members.extend(members);
        }
        self.private_scopes.push(names);
        let first_frame = self.frames.len();
        walk::walk_class(self, it);
        self.private_scopes.pop();
        if it.heritage.is_some() {
            for element in &it.body.body {
                if let ClassElement::MethodDefinition(method) = element
                    && method.kind.is_constructor()
                {
                    let frame = self.frame_of[&method.value.node_id.get()];
                    self.frames[frame.0].is_derived_constructor = true;
                }
            }
        }
        if is_top_level && !is_decorated(it) {
            let class = it.id.as_ref().map_or("class", |id| id.name.as_str());
            for element in &it.body.body {
                let ClassElement::MethodDefinition(method) = element else {
                    continue;
                };
                let name = match &method.key {
                    oxc_ast::ast::PropertyKey::StaticIdentifier(name) => Some(name.name.as_str()),
                    oxc_ast::ast::PropertyKey::PrivateIdentifier(name) => {
                        self.only_for_structs.push(method.value.node_id.get());
                        Some(name.name.as_str())
                    }
                    key => {
                        self.only_for_structs.push(method.value.node_id.get());
                        structs::symbol_key(key, self.scoping).map(|(name, _)| name)
                    }
                };
                if method.kind.is_get() || method.kind.is_set() || method.value.generator {
                    self.only_for_structs.push(method.value.node_id.get());
                }
                if !method.kind.is_constructor()
                    && let Some(name) = name
                {
                    let name = format!("{class} {name}");
                    self.may_be_direct(&method.value, name, None);
                }
                if method.kind.is_constructor() && method.value.body.is_some() {
                    self.constructor_may_be_direct(it, &method.value, class);
                }
            }
        }
        if let Some(symbol) = it.id.as_ref().and_then(|id| id.symbol_id.get()) {
            // Its elements only run once it is initialised; anything else in the class (the
            // heritage and computed keys) runs before. Decorators can call them earlier.
            let is_decorated = is_decorated(it);
            for reference in &mut self.references {
                if !is_decorated && reference.symbol == symbol && reference.frame.0 >= first_frame {
                    let mut frame = reference.frame;
                    while let Some(parent) = self.frames[frame.0].parent
                        && parent.0 >= first_frame
                    {
                        frame = parent;
                    }
                    let is_element = self.frames[frame.0].kind != FrameKind::Arrow;
                    if is_element {
                        reference.ordinal = u32::MAX;
                    }
                }
            }
            let declared = self.tick();
            self.declared.insert(symbol, declared);
            self.assigned
                .entry(symbol)
                .or_default()
                .push(Assigned::Anything);
        }
    }

    fn visit_private_identifier(&mut self, it: &PrivateIdentifier<'a>) {
        self.uses_private(it);
    }

    fn visit_this_expression(&mut self, _: &ThisExpression) {
        self.use_own(Capture::This);
    }

    fn visit_new_target(&mut self, _: &NewTarget) {
        self.use_for(Capture::NewTarget, true);
    }

    fn visit_super(&mut self, _: &Super) {
        self.use_for(Capture::HomeObject, true);
        self.use_for(Capture::This, true);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if matches!(it.callee, Expression::Super(_)) {
            for what in [Capture::ActiveFunction, Capture::NewTarget, Capture::This] {
                self.use_for(what, true);
            }
            for argument in &it.arguments {
                self.visit_argument(argument);
            }
            return;
        }
        if let Some(iterable) = structs::array_from(it) {
            self.goes_through(iterable);
        }
        let callee = match &it.callee {
            Expression::Identifier(id) => self.symbol(id).map(Callee::Variable),
            Expression::StaticMemberExpression(member) if !member.optional => {
                Some(Callee::Member(member.node_id.get()))
            }
            _ => None,
        };
        if !it.optional
            && let Some(callee) = callee
        {
            self.calls.push(Call {
                node: it.node_id.get(),
                callee,
                arguments: argument_count(&it.arguments),
                needed: self.needed_arguments(&it.arguments),
                spread: it.arguments.iter().position(Argument::is_spread),
            });
        }
        if let Some((method, [this, list])) = applied(it)
            && self.is_own_arguments(list)
        {
            self.read_arguments(it.node_id.get());
            self.visit_expression(&method.object);
            self.visit_expression(this);
            return;
        }
        walk::walk_call_expression(self, it);
        self.needs_object(&it.callee);
        if let Some(callback) = Callback::of(it) {
            self.may_be_callback(it.node_id.get(), callback);
        }
    }

    fn visit_expression(&mut self, it: &Expression<'a>) {
        walk::walk_expression(self, it);
        if matches!(
            it,
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
        ) {
            self.may_be_value(it);
        }
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        self.calls.push(Call {
            node: it.node_id.get(),
            callee: Callee::New,
            arguments: argument_count(&it.arguments),
            needed: it.arguments.len(),
            spread: it.arguments.iter().position(Argument::is_spread),
        });
        walk::walk_new_expression(self, it);
        if let Some((promise, callback)) = structs::executor(it)
            && self.symbol(promise).is_none()
        {
            self.may_be_callback(it.node_id.get(), callback);
        }
    }

    fn visit_await_expression(&mut self, it: &AwaitExpression<'a>) {
        self.suspend();
        if let Expression::CallExpression(call) = it.argument.get_inner_expression() {
            self.awaited.insert(call.node_id.get(), self.current);
        }
        if let Some(call) = structs::awaited_call(it) {
            let id = it.node_id.get();
            if self.note_all(id, call).is_some() {
                self.together.insert(id);
            }
        }
        walk::walk_await_expression(self, it);
    }

    fn visit_spread_element(&mut self, it: &oxc_ast::ast::SpreadElement<'a>) {
        self.goes_through(&it.argument);
        walk::walk_spread_element(self, it);
    }

    fn visit_yield_expression(&mut self, it: &YieldExpression<'a>) {
        self.suspend();
        if let Some(argument) = it.argument.as_ref().filter(|_| it.delegate) {
            self.goes_through(argument);
        }
        walk::walk_yield_expression(self, it);
    }

    fn visit_variable_declaration(&mut self, it: &oxc_ast::ast::VariableDeclaration<'a>) {
        if it.kind.is_await_using() {
            self.suspend();
        }
        walk::walk_variable_declaration(self, it);
    }
}

/// The function in `(0, () => …)`, which gives it no name.
pub(crate) fn nameless<'e, 'a>(value: &'e Expression<'a>) -> &'e Expression<'a> {
    match value.get_inner_expression() {
        Expression::SequenceExpression(it) => match &it.expressions[..] {
            [Expression::NumericLiteral(_), function] => function,
            _ => value,
        },
        _ => value,
    }
}

/// How many arguments a call passes, unless it spreads some.
fn argument_count(arguments: &[Argument<'_>]) -> Option<usize> {
    let has_spread = arguments
        .iter()
        .any(|argument| matches!(argument, Argument::SpreadElement(_)));
    (!has_spread).then_some(arguments.len())
}

/// Whether a class or anything in it has decorators.
pub fn is_decorated(class: &Class<'_>) -> bool {
    !class.decorators.is_empty()
        || class.body.body.iter().any(|element| match element {
            ClassElement::MethodDefinition(it) => !it.decorators.is_empty(),
            ClassElement::PropertyDefinition(it) => !it.decorators.is_empty(),
            ClassElement::AccessorProperty(it) => !it.decorators.is_empty(),
            _ => false,
        })
}

/// The key of an `accessor` property's storage among its class's private names.
fn accessor_storage(node: NodeId) -> String {
    format!("accessor {}", node.index())
}

impl<'a> Collector<'_, 'a> {
    /// Notes a function that could be called directly, if nothing in it needs its object.
    fn may_be_direct(&mut self, it: &Function<'a>, name: String, symbol: Option<SymbolId>) {
        // A method can have a rest parameter. Functions with one take a list, see `rests`, or the
        // arguments as they are.
        let rest = it.params.rest.as_ref();
        let is_slice = |it: &BindingPattern<'_>| {
            let id = it.get_binding_identifier();
            let symbol = id.and_then(|it| it.symbol_id.get());
            symbol.is_some_and(|it| self.slices.contains(&it))
        };
        let rest = rest.filter(|it| {
            it.decorators.is_empty() && (symbol.is_none() || is_slice(&it.rest.argument))
        });
        let made = rest.map(|it| Rest {
            list: it.node_id.get(),
            is_slice: is_slice(&it.rest.argument),
        });
        let rest = match rest.map(|it| &it.rest.argument) {
            Some(BindingPattern::BindingIdentifier(id)) => id.symbol_id.get(),
            Some(_) => return,
            None if it.params.rest.is_some() => return,
            None => None,
        };
        let (Some(mut parameters), Some(body)) = (plain_items(&it.params), &it.body) else {
            return;
        };
        parameters.extend(rest);
        let frame = self.frame_of[&it.node_id.get()];
        let mut return_statements = std::mem::take(&mut self.frames[frame.0].returns);
        return_statements.sort_unstable();
        let can_complete = !it.generator && !always_leaves(&body.statements);
        let direct = Direct {
            name,
            symbol,
            parameters,
            rest: made.filter(|_| rest.is_some()),
            needs_object: symbol.is_none(),
            returns: if it.generator {
                return_statements.clear();
                Type::Any
            } else if can_complete {
                Type::Undefined
            } else {
                Type::Unknown
            },
            declared: self.declared_result(it.node_id.get()),
            range: None,
            is_tag: false,
            return_statements,
            can_complete,
            is_constructor: false,
            callback: None,
            is_value: false,
            uses_this: false,
            counts_arguments: false,
            is_async: it.r#async,
            passes: None,
            forwards: None,
            is_generator: it.generator,
            yields: None,
            is_constant: false,
            is_called_early: false,
        };
        self.direct.insert(it.node_id.get(), (frame, direct));
    }

    /// Whether a function uses nothing that its caller passes besides arguments.
    fn uses_no_caller(&self, function: NodeId) -> bool {
        let frame = &self.frames[self.frame_of[&function].0];
        !(frame.uses_this || frame.uses_call || frame.uses_super)
    }

    /// The parameters and statements of a function that needs no object of its own. An arrow
    /// function can be an expression instead. Those that are values may use `this` and
    /// `arguments.length`, and be async.
    fn code_of<'e>(
        &self,
        function: &'e Expression<'a>,
        is_value: bool,
    ) -> Option<(&'e FormalParameters<'a>, Option<&'e [Statement<'a>]>)> {
        match function {
            Expression::ArrowFunctionExpression(it) if is_value || !it.r#async => {
                let body = match &it.body {
                    ArrowFunctionBody::FunctionBody(body) => Some(&body.statements[..]),
                    _ => None,
                };
                Some((&it.params, body))
            }
            Expression::FunctionExpression(it) if (is_value || !it.r#async) && !it.generator => {
                let name = it.id.as_ref().and_then(|id| id.symbol_id.get());
                let is_named = name.is_some_and(|name| !self.scoping.symbol_is_unused(name));
                let body = &it.body.as_ref()?.statements[..];
                let id = it.node_id.get();
                let frame = &self.frames[self.frame_of[&id].0];
                let uses_only_this = is_value && !(frame.uses_more_of_call || frame.uses_super);
                let is_plain = !is_named && (uses_only_this || self.uses_no_caller(id));
                is_plain.then_some((&it.params, Some(body)))
            }
            _ => None,
        }
    }

    /// What a function is declared to return.
    fn declared_result(&self, function: NodeId) -> Option<DeclaredResult> {
        let body = match self.nodes.kind(function) {
            AstKind::Function(it) => it.body.as_ref()?,
            AstKind::ArrowFunctionExpression(it) => match &it.body {
                ArrowFunctionBody::FunctionBody(body) => body,
                _ => return None,
            },
            _ => return None,
        };
        declared_result(&body.directives)
    }

    /// What is known of a function with these parameters and statements.
    fn describe(
        &self,
        function: NodeId,
        params: &FormalParameters<'a>,
        body: Option<&[Statement<'a>]>,
    ) -> Option<(FrameId, Direct)> {
        let parameters = plain_parameters(params)?;
        let frame = self.frame_of[&function];
        let mut return_statements = self.frames[frame.0].returns.clone();
        return_statements.sort_unstable();
        if body.is_none() {
            // The value of an arrow function.
            return_statements.push(function);
        }
        let can_complete = body.is_some_and(|body| !always_leaves(body));
        let direct = Direct {
            name: "callback".to_owned(),
            symbol: None,
            parameters,
            rest: None,
            needs_object: false,
            returns: if can_complete {
                Type::Undefined
            } else {
                Type::Unknown
            },
            declared: self.declared_result(function),
            range: None,
            is_tag: false,
            return_statements,
            can_complete,
            is_constructor: false,
            callback: None,
            is_value: false,
            uses_this: false,
            counts_arguments: false,
            is_async: false,
            passes: None,
            forwards: None,
            is_generator: false,
            yields: None,
            is_constant: false,
            is_called_early: false,
        };
        Some((frame, direct))
    }

    /// Notes the function of a constant that could be called directly.
    fn constant_may_be_local(&mut self, it: &VariableDeclarator<'a>) {
        let (BindingPattern::BindingIdentifier(id), Some(init)) = (&it.id, &it.init) else {
            return;
        };
        let Some(symbol) = id.symbol_id.get() else {
            return;
        };
        let mut parents = self.nodes.ancestor_kinds(it.node_id.get());
        let is_lexical = matches!(
            parents.next(),
            Some(AstKind::VariableDeclaration(it)) if !it.kind.is_var() && !it.kind.is_using()
        );
        let mut parent = parents.next();
        if let Some(AstKind::ExportDeclaration(_)) = parent {
            parent = parents.next();
        }
        let is_statement = matches!(
            parent,
            Some(
                AstKind::Program(_)
                    | AstKind::FunctionBody(_)
                    | AstKind::BlockStatement(_)
                    | AstKind::SwitchCase(_)
            )
        );
        if is_lexical
            && is_statement
            && let function = nameless(init)
            && let Some((params, body)) = self.code_of(function, false)
        {
            self.may_be_local(function.node_id(), symbol, params, body);
            // The object would have the name of the constant.
            if function.node_id() != init.node_id()
                && let Some((_, direct)) = self.locals.get_mut(&function.node_id())
            {
                direct.is_constant = false;
            }
        }
    }

    /// Notes a function that is the only value of a variable.
    fn may_be_local(
        &mut self,
        function: NodeId,
        symbol: SymbolId,
        params: &FormalParameters<'a>,
        body: Option<&[Statement<'a>]>,
    ) {
        if self.scoping.symbol_is_mutated(symbol)
            || !self.scoping.symbol_redeclarations(symbol).is_empty()
        {
            return;
        }
        if let Some((frame, direct)) = self.describe(function, params, body) {
            let is_top_level = self.scoping.symbol_scope_id(symbol) == self.scoping.root_scope_id();
            let direct = Direct {
                name: self.scoping.symbol_name(symbol).to_owned(),
                symbol: Some(symbol),
                is_constant: is_top_level && !self.scoping.symbol_flags(symbol).is_function(),
                ..direct
            };
            self.locals.insert(function, (frame, direct));
        }
    }

    /// Notes a function that could be a closure, if it is passed to a method of a list.
    fn may_be_callback(&mut self, call: NodeId, callback: Callback<'_, 'a>) {
        let Callback {
            method, function, ..
        } = callback;
        let id = function.node_id();
        let is_async = self.together.contains(&id);
        let Some((params, body)) = self.code_of(function, is_async) else {
            return;
        };
        let most = match self.nodes.kind(call) {
            AstKind::CallExpression(it) if method == ListMethod::Replace => {
                replacement(it).map_or(0, |(_, pattern)| Groups::of(pattern).arguments())
            }
            _ => method.callback().map_or(0, |(count, _)| count),
        };
        // The last can be the array.
        let gets_list =
            !method.is_sort() && !matches!(method, ListMethod::Settle | ListMethod::Replace);
        if params.items.len() > most + usize::from(gets_list) {
            return;
        }
        let Some((frame, direct)) = self.describe(id, params, body) else {
            return;
        };
        let uses_arguments =
            self.frames[frame.0].uses_argument_count || self.frames[frame.0].reads_arguments;
        if is_async && uses_arguments {
            return;
        }
        let direct = Direct {
            callback: Some((method, call)),
            is_async,
            ..direct
        };
        self.callbacks.insert(id, (frame, direct));
    }

    /// Notes a function that could be a value without an object.
    fn may_be_value(&mut self, function: &Expression<'a>) {
        let id = function.node_id();
        let Some((params, body)) = self.code_of(function, true) else {
            return;
        };
        if let Some((frame, direct)) = self.describe(id, params, body) {
            let is_async = match function {
                Expression::ArrowFunctionExpression(it) => it.r#async,
                Expression::FunctionExpression(it) => it.r#async,
                _ => false,
            };
            let counts_arguments = self.frames[frame.0].uses_argument_count;
            if is_async && counts_arguments {
                return;
            }
            let direct = Direct {
                name: "function".to_owned(),
                is_value: true,
                is_async,
                uses_this: matches!(function, Expression::FunctionExpression(_))
                    && self.frames[frame.0].uses_this,
                counts_arguments,
                ..direct
            };
            self.functions.insert(id, direct);
        }
    }

    /// Notes a constructor that could be called directly. It must not return another object.
    fn constructor_may_be_direct(&mut self, class: &Class<'a>, it: &Function<'a>, name: &str) {
        let function = it.node_id.get();
        self.may_be_direct(it, format!("{name} constructor"), None);
        let Some((_, direct)) = self.direct.get_mut(&function) else {
            return;
        };
        let nodes = self.nodes;
        let returns_value = direct.return_statements.iter().any(|statement| {
            matches!(nodes.kind(*statement), AstKind::ReturnStatement(it) if it.argument.is_some())
        });
        if returns_value {
            self.direct.remove(&function);
            return;
        }
        direct.is_constructor = true;
        direct.returns = Type::Any;
        if class.heritage.is_some() {
            // It makes its object itself, unless that is an instance of a struct.
            self.only_for_structs.push(function);
        } else {
            self.constructors.insert(class.node_id.get(), function);
        }
    }

    /// The variables of a loop's head get values that aren't in the source.
    fn for_left(&mut self, left: &ForStatementLeft<'a>) {
        if let Some(target) = left.as_assignment_target() {
            self.assigns(target, Assigned::Anything);
        }
    }
}

/// Goes through a module whose TypeScript is stripped.
fn collect<'s, 'a>(module: &'s Module<'a>, slices: FxHashSet<SymbolId>) -> Collector<'s, 'a> {
    let (scoping, nodes) = (&module.scoping, &module.nodes);
    let mut collector = Collector {
        scoping,
        nodes,
        frames: vec![Frame {
            parent: None,
            kind: FrameKind::Program,
            is_derived_constructor: false,
            hoisted: None,
            created: 0,
            value_of: None,
            captures: Vec::new(),
            shared: Vec::new(),
            uses_arguments: false,
            uses_argument_count: false,
            uses_more_of_call: false,
            reads_arguments: false,
            is_sloppy: false,
            has_simple_parameters: false,
            is_script: false,
            shares_arguments: false,
            mapped: Vec::new(),
            uses_this: false,
            uses_call: false,
            uses_super: false,
            is_inlined: false,
            is_called: false,
            itself: None,
            lends_this: false,
            returns: Vec::new(),
            names: FxHashMap::default(),
            used: Names::default(),
        }],
        frame_of: FxHashMap::default(),
        scripts: crate::scripts::scopes(nodes),
        current: PROGRAM,
        ordinal: 0,
        scopes: Vec::new(),
        scope_frames: FxHashMap::default(),
        declared: FxHashMap::default(),
        references: Vec::new(),
        assigned: FxHashMap::default(),
        cases: Vec::new(),
        case_of: FxHashMap::default(),
        private_names: Vec::new(),
        class_private_names: FxHashMap::default(),
        private_scopes: Vec::new(),
        private_members: FxHashMap::default(),
        private_references: FxHashMap::default(),
        private_uses: Vec::new(),
        math_is_intrinsic: true,
        block_assignments: &module.block_assignments,
        slices,
        argument_counts: FxHashMap::default(),
        argument_reads: FxHashMap::default(),
        suspending: FxHashSet::default(),
        awaited: FxHashMap::default(),
        together: FxHashSet::default(),
        late: FxHashSet::default(),
        passing: Vec::new(),
        held: FxHashMap::default(),
        mapped: Vec::new(),
        generating: FxHashMap::default(),
        nodes_open: Vec::new(),
        hoisted_in_same_frame: Vec::new(),
        parameters: FxHashSet::default(),
        calls: Vec::new(),
        direct: FxHashMap::default(),
        callbacks: FxHashMap::default(),
        locals: FxHashMap::default(),
        functions: FxHashMap::default(),
        own_uses: Vec::new(),
        constructors: FxHashMap::default(),
        only_for_structs: Vec::new(),
        quiet: Vec::new(),
    };
    collector.visit_program(module.program);
    collector.held = structs::held(scoping, nodes, &mut collector.together, &collector.late);
    if module.tracks_calls {
        // The runtime only sees the calls of functions that are objects.
        collector.direct.clear();
        collector.callbacks.clear();
        collector.functions.clear();
        collector.locals.clear();
    }
    collector
}

/// Analyses every module. `links` and `known` are in the order of the modules, and
/// `changes` says what the program may change of what arrays and strings inherit.
pub fn analyse(
    graph: &Graph<'_>,
    links: &[Links],
    mut known: Vec<Known>,
    changes: Changes,
) -> Vec<Analysis> {
    if changes.strings {
        known.iter_mut().for_each(Known::forget_strings);
    }
    let mut drafts: Vec<Draft<'_, '_>> = graph
        .0
        .iter()
        .zip(links)
        .zip(known)
        .map(|((module, links), known)| {
            let slices = if changes.arrays {
                FxHashSet::default()
            } else {
                slices::find(module, links)
            };
            let mut collector = collect(module, slices);
            if changes.promises {
                collector.together.clear();
                collector.late.clear();
                collector.passing.clear();
                collector.held.clear();
                collector.mapped.clear();
                collector
                    .callbacks
                    .retain(|_, (_, it)| !it.is_async && !it.is_executor());
            }
            Draft::new(collector, links, known)
        })
        .collect();
    call_directly(&mut drafts);
    let called: FxHashSet<FunctionPlace> = drafts
        .iter()
        .flat_map(|draft| draft.imported_calls.values().copied())
        .collect();
    for place in 0..drafts.len() {
        drafts[place].drop_uncalled_constants(|function| called.contains(&(place, function)));
        let (_, dropped) = drafts[place].drop_locals(|it| it.needs_object);
        forget_calls(&mut drafts, place, &dropped);
        drafts[place].inline_callbacks();
    }
    let mut before = None;
    let (structs, found) = loop {
        for place in 0..drafts.len() {
            drafts[place].find_variables();
            // A call before the declaration of a constant throws.
            loop {
                let (is_changed, dropped) = drafts[place].drop_early_locals();
                if !is_changed {
                    break;
                }
                forget_calls(&mut drafts, place, &dropped);
                drafts[place].find_variables();
            }
        }
        drafts.iter_mut().for_each(Draft::add_values);
        find_passing(&mut drafts);
        match find_structs(graph, &drafts, changes, &mut before) {
            Ok(found) => break found,
            // Those need objects after all.
            Err(undone) => {
                for (place, node) in undone.inlined {
                    drafts[place].drop_inlined(node);
                }
                for (draft, functions) in drafts.iter_mut().zip(&undone.passed) {
                    draft.drop_passed(functions);
                }
            }
        }
    };
    for (place, draft) in drafts.iter_mut().enumerate() {
        for (function, direct) in &mut draft.direct {
            direct.is_called_early =
                draft.links.is_cyclic && direct.is_constant && called.contains(&(place, *function));
        }
    }
    for (draft, (structs, _)) in drafts.iter_mut().zip(&found) {
        let functions = &structs.functions;
        draft
            .direct
            .retain(|function, it| !it.is_value || functions.contains(function));
    }
    use_structs(&mut drafts, &found);
    for (draft, (structs, _)) in drafts.iter_mut().zip(&found) {
        for symbol in structs.itselves.keys() {
            if let Some(variable) = draft.variables.get_mut(symbol) {
                variable.storage = Storage::Fixed;
                variable.is_checked = false;
                variable.is_early = false;
                variable.is_read_early = false;
            }
        }
        for (literal, functions) in &structs.holders {
            draft.move_variables(*literal, functions);
        }
    }
    let mut parts = Vec::new();
    let mut analyses = Vec::new();
    for (draft, (structs, values)) in drafts.into_iter().zip(found) {
        let (mut analysis, rest) = draft.analysis(structs, values);
        analysis.changes = changes;
        analyses.push(analysis);
        parts.push(rest);
    }
    infer_types(&mut analyses, structs, &parts);
    let passed = passed::find(&analyses, &parts);
    for ((analysis, parts), passed) in analyses.iter_mut().zip(&mut parts).zip(passed) {
        analysis.pass(passed, parts);
    }
    tags::find(&mut analyses);
    ranges::find(&mut analyses, &parts);
    variants::find(&mut analyses);
    borrows::find(&mut analyses, &parts);
    for ((analysis, parts), links) in analyses.iter_mut().zip(parts).zip(links) {
        analysis.finish(parts, &links.exported);
    }
    analyses
}

/// Has no module call these functions of the module at `place` directly.
fn forget_calls(drafts: &mut [Draft<'_, '_>], place: usize, functions: &[NodeId]) {
    if functions.is_empty() {
        return;
    }
    for draft in drafts {
        let calls = &mut draft.imported_calls;
        calls.retain(|_, (home, function)| *home != place || !functions.contains(function));
    }
}

/// What is known of a module before the structs are.
struct Draft<'s, 'a> {
    collector: Collector<'s, 'a>,
    links: &'s Links,
    known: Known,
    /// How often each variable is used, other than by exporting it.
    uses: FxHashMap<SymbolId, usize>,
    direct: FxHashMap<NodeId, Direct>,
    direct_calls: FxHashMap<NodeId, NodeId>,
    /// The calls of other modules' functions.
    imported_calls: FxHashMap<NodeId, FunctionPlace>,
    variables: FxHashMap<SymbolId, Variable>,
    /// See [`Analysis::late_functions`].
    late_functions: FxHashMap<SymbolId, NodeId>,
    /// The uses of variables that calls of functions inside others imply.
    passed: Vec<Reference>,
}

/// What types are inferred from, and what is only needed after that.
struct Parts<'s, 'a> {
    collector: Collector<'s, 'a>,
    /// See [`Draft::passed`].
    passed: Vec<Reference>,
    /// The variables whose types are inferred.
    candidates: Vec<SymbolId>,
    field_values: FieldValues<'a>,
}

impl<'s, 'a> Draft<'s, 'a> {
    fn new(mut collector: Collector<'s, 'a>, links: &'s Links, known: Known) -> Self {
        let (uses, mut direct) = direct_functions(&mut collector);
        let own = collector.uses_of_others();
        let of_this = collector.uses_of_this();
        // What calls them has to have the same `this`.
        let mut called_inside: FxHashSet<SymbolId> = FxHashSet::default();
        for reference in &collector.references {
            let scope = collector.scoping.symbol_scope_id(reference.symbol);
            if collector.scope_frames.get(&scope) != Some(&reference.frame) {
                called_inside.insert(reference.symbol);
            }
        }
        for (function, (frame, it)) in std::mem::take(&mut collector.locals) {
            let is_opaque = it.symbol.is_some_and(|it| links.opaque.contains(&it));
            let has_this = !of_this.contains(&frame)
                || it.symbol.is_some_and(|it| !called_inside.contains(&it));
            if !own.contains(&frame) && has_this && (!is_opaque || it.is_constant) {
                collector.frames[frame.0].is_called = !is_opaque;
                direct.insert(function, it);
            }
        }
        Self {
            collector,
            links,
            known,
            uses,
            direct,
            direct_calls: FxHashMap::default(),
            imported_calls: FxHashMap::default(),
            variables: FxHashMap::default(),
            late_functions: FxHashMap::default(),
            passed: Vec::new(),
        }
    }

    /// Has constants whose functions nothing calls directly be like other variables.
    fn drop_uncalled_constants(&mut self, is_called_elsewhere: impl Fn(NodeId) -> bool) {
        let called: FxHashSet<NodeId> = self.direct_calls.values().copied().collect();
        for (function, direct) in &mut self.direct {
            direct.is_constant &= called.contains(function) || is_called_elsewhere(*function);
        }
    }

    /// Has those functions inside others that need an object not be called directly. Returns
    /// whether there were functions that need one, and these. Constants of the module have both,
    /// but generator functions never do, as those have a `prototype` of their own.
    fn drop_locals(&mut self, needs_object: impl Fn(&Direct) -> bool) -> (bool, Vec<NodeId>) {
        let frame_of = &self.collector.frame_of;
        let frames = &self.collector.frames;
        let found: Vec<NodeId> = self
            .direct
            .iter()
            .filter(|(id, it)| {
                let is_function = it.is_generator && it.symbol.is_some();
                (is_function || frames[frame_of[*id].0].is_called) && needs_object(it)
            })
            .map(|(id, _)| *id)
            .collect();
        let is_changed = !found.is_empty();
        let mut dropped = Vec::new();
        for function in found {
            let frame = self.collector.frame_of[&function];
            self.collector.frames[frame.0].is_called = false;
            let Some(direct) = self.direct.get_mut(&function) else {
                continue;
            };
            direct.note_first(&mut self.collector.assigned, |_| Assigned::Anything);
            direct.needs_object = true;
            if !direct.is_constant {
                self.direct.remove(&function);
                self.direct_calls.retain(|_, called| *called != function);
                dropped.push(function);
            }
        }
        (is_changed, dropped)
    }

    fn drop_early_locals(&mut self) -> (bool, Vec<NodeId>) {
        let checked = self.variables.iter().filter(|(_, it)| it.is_checked);
        let checked: FxHashSet<SymbolId> = checked.map(|(symbol, _)| *symbol).collect();
        self.drop_locals(|it| it.symbol.is_some_and(|symbol| checked.contains(&symbol)))
    }

    /// Finds the uses of variables that calls of functions inside others imply, as those are
    /// passed what they capture.
    fn find_passed(&mut self) {
        let collector = &self.collector;
        let (scoping, frames) = (collector.scoping, &collector.frames);
        let functions = self.direct.iter();
        let functions = functions.filter_map(|(id, it)| Some((it.symbol?, collector.frame_of[id])));
        let functions: FxHashMap<SymbolId, FrameId> = functions
            .filter(|(_, frame)| frames[frame.0].is_called)
            .collect();
        let mut calls: FxHashMap<FrameId, Vec<Reference>> = FxHashMap::default();
        for reference in &collector.references {
            if let Some(function) = functions.get(&reference.symbol) {
                calls.entry(*function).or_default().push(*reference);
            }
        }
        self.passed.clear();
        if functions.is_empty() {
            return;
        }
        let mut captured: FxHashSet<(FrameId, SymbolId)> = FxHashSet::default();
        let mut next = 0;
        while let Some(&reference) = collector
            .references
            .get(next)
            .or_else(|| self.passed.get(next - collector.references.len()))
        {
            next += 1;
            let symbol = reference.symbol;
            let scope = scoping.symbol_scope_id(symbol);
            if scope == scoping.root_scope_id() {
                continue;
            }
            let to = collector.scope_frames.get(&scope).copied();
            let to = home(frames, to.unwrap_or(PROGRAM));
            let mut frame = home(frames, reference.frame);
            while frame != to {
                if frames[frame.0].is_called && captured.insert((frame, symbol)) {
                    let calls = calls.get(&frame).into_iter().flatten();
                    self.passed.extend(calls.map(|call| Reference {
                        symbol,
                        is_ordered: call.is_ordered && !collector.case_of.contains_key(&symbol),
                        ..*call
                    }));
                }
                let Some(parent) = parent(frames, frame) else {
                    break;
                };
                frame = parent;
            }
        }
    }

    /// Has every function that could be a closure be one.
    fn inline_callbacks(&mut self) {
        let collector = &mut self.collector;
        let scoping = collector.scoping;
        // The `var`s of closures would need one for each call.
        let has_variables: FxHashSet<FrameId> = scoping
            .symbol_ids()
            .filter(|symbol| {
                let flags = scoping.symbol_flags(*symbol);
                flags.intersects(SymbolFlags::FunctionScopedVariable)
                    && !flags.is_function()
                    && !collector.parameters.contains(symbol)
            })
            .filter_map(|symbol| collector.scope_frames.get(&scoping.symbol_scope_id(symbol)))
            .copied()
            .collect();
        for (function, (frame, direct)) in std::mem::take(&mut collector.callbacks) {
            if direct.is_async {
                // It goes on later, so it is a function of its own.
                self.direct.insert(function, direct);
            } else if !has_variables.contains(&frame) {
                collector.frames[frame.0].is_inlined = true;
                self.direct.insert(function, direct);
            }
        }
    }

    /// Has the function expressions that nothing else is known of be values without objects, until
    /// the structs are known.
    fn add_values(&mut self) {
        for (function, it) in &self.collector.functions {
            if !self.direct.contains_key(function) {
                self.direct.insert(*function, it.clone());
            }
        }
    }

    /// Has what the method of a list doesn't get be a function of its own, or a call with the
    /// functions in it make promises.
    fn drop_inlined(&mut self, node: NodeId) {
        let Collector {
            mapped,
            together,
            late,
            passing,
            frame_of,
            frames,
            ..
        } = &mut self.collector;
        let direct = &mut self.direct;
        if let Some(index) = mapped.iter().position(|nodes| nodes[0] == node) {
            let nodes = mapped.swap_remove(index);
            together.retain(|it| !nodes.contains(it));
            late.remove(&node);
            passing.retain(|it| {
                let is_kept = it.call != node;
                if !is_kept && let Some(function) = direct.get_mut(&it.function) {
                    function.passes = None;
                }
                is_kept
            });
            direct.remove(&nodes[2]);
        } else if direct.remove(&node).is_some() {
            frames[frame_of[&node].0].is_inlined = false;
        }
    }

    /// Has these functions make objects for the promises that they return.
    fn drop_passed(&mut self, functions: &FxHashSet<NodeId>) {
        let passing = std::mem::take(&mut self.collector.passing);
        let (dropped, kept): (Vec<_>, _) = passing
            .into_iter()
            .partition(|it| functions.contains(&it.function));
        self.collector.passing = kept;
        for it in &dropped {
            it.forget(self);
        }
    }

    /// Finds where each variable lives, and which need checks that they are initialised.
    fn find_variables(&mut self) {
        self.collector.share_own();
        self.find_passed();
        let Links {
            exported,
            is_cyclic,
            ..
        } = self.links;
        let is_cyclic = *is_cyclic;
        let collector = &self.collector;
        let Collector {
            scoping,
            frames,
            scope_frames,
            declared,
            references,
            ..
        } = collector;
        let frame_of_symbol = |symbol: SymbolId| {
            let frame = scope_frames.get(&scoping.symbol_scope_id(symbol));
            home(frames, frame.copied().unwrap_or(PROGRAM))
        };
        // The function between a reference and the frame of its variable that is made last.
        let outermost = |frames: &[Frame], from: FrameId, to: FrameId| {
            let mut frame = from;
            while let Some(parent) = parent(frames, frame)
                && parent != to
            {
                frame = parent;
            }
            frame
        };

        // When each function declaration could first run, and other functions of the top level.
        let first_runs = |is_cyclic: bool| {
            let mut first_use: FxHashMap<SymbolId, u32> = collector
                .hoisted_in_same_frame
                .iter()
                .map(|symbol| {
                    let ordinal = if is_cyclic && exported.contains(symbol) {
                        0
                    } else {
                        u32::MAX
                    };
                    (*symbol, ordinal)
                })
                .collect();
            // A function can run no earlier than the first statement after it that calls anything.
            // Other modules can call those of a cyclic one before. Only for top-level variables.
            let quiet = if is_cyclic {
                &[][..]
            } else {
                &collector.quiet[..]
            };
            let first_run = |created: u32| {
                quiet.iter().fold(
                    created,
                    |runs, &(start, end)| {
                        if start <= runs { runs.max(end) } else { runs }
                    },
                )
            };
            loop {
                let mut changed = false;
                for reference in references {
                    let Some(&current) = first_use.get(&reference.symbol) else {
                        continue;
                    };
                    let from = home(frames, reference.frame);
                    let home = frame_of_symbol(reference.symbol);
                    let used = if from == home && home == PROGRAM {
                        // A quiet statement only keeps it.
                        first_run(reference.ordinal)
                    } else if from == home {
                        reference.ordinal
                    } else {
                        let function = &frames[outermost(frames, from, home).0];
                        match function.hoisted.and_then(|symbol| first_use.get(&symbol)) {
                            Some(&first) => first,
                            None if home == PROGRAM => first_run(function.created),
                            None => function.created,
                        }
                    };
                    if used < current {
                        first_use.insert(reference.symbol, used);
                        changed = true;
                    }
                }
                if !changed {
                    break;
                }
            }
            (first_use, first_run)
        };
        let (first_use, first_run) = first_runs(is_cyclic);
        let without_cycle = is_cyclic.then(|| first_runs(false));

        let mut variables: FxHashMap<SymbolId, Variable> = scoping
            .symbol_ids()
            .filter(|symbol| {
                !scoping
                    .symbol_flags(*symbol)
                    .intersects(SymbolFlags::Import)
            })
            .map(|symbol| {
                let is_exported = exported.contains(&symbol);
                let variable = Variable {
                    frame: frame_of_symbol(symbol),
                    storage: if is_exported {
                        Storage::Static
                    } else {
                        Storage::Local
                    },
                    ty: Type::Any,
                    is_checked: false,
                    range: None,
                    kept: None,
                    is_tag: false,
                    is_only_early_in_cycle: false,
                    is_read_early: false,
                    is_set_first: false,
                    is_early: false,
                    declared: declared.get(&symbol).copied().unwrap_or(0),
                };
                (symbol, variable)
            })
            .collect();

        let functions = self.direct.iter();
        let functions = functions.filter_map(|(id, it)| Some((it.symbol?, collector.frame_of[id])));
        let functions: FxHashMap<SymbolId, FrameId> = functions.collect();
        let late: FxHashMap<SymbolId, NodeId> = collector
            .hoisted_in_same_frame
            .iter()
            .filter_map(|symbol| {
                let declaration = scoping.symbol_declaration(*symbol);
                let statement = first_uses::first_use(scoping, collector.nodes, declaration)?;
                Some((*symbol, statement))
            })
            .collect();
        for reference in references.iter().chain(&self.passed) {
            let Some(variable) = variables.get_mut(&reference.symbol) else {
                continue;
            };
            let flags = scoping.symbol_flags(reference.symbol);
            // Everything but `var`s and functions starts uninitialised.
            let has_dead_zone = (!flags.intersects(SymbolFlags::FunctionScopedVariable)
                || collector.parameters.contains(&reference.symbol))
                && !flags.is_function()
                && variable.declared > 0;
            let from = home(frames, reference.frame);
            let is_variable = flags.intersects(SymbolFlags::FunctionScopedVariable)
                && !flags.is_function()
                && !collector.parameters.contains(&reference.symbol);
            if from == variable.frame {
                variable.is_read_early |= is_variable && reference.ordinal < variable.declared;
                if has_dead_zone && (reference.ordinal < variable.declared || !reference.is_ordered)
                {
                    variable.is_checked = true;
                    variable.is_only_early_in_cycle = false;
                    variable.is_early = true;
                }
                continue;
            }
            let is_top_level = scoping.symbol_scope_id(reference.symbol) == scoping.root_scope_id();
            let function = &frames[outermost(frames, from, variable.frame).0];
            let is_passed =
                !is_top_level && !is_variable && is_through_calls(frames, from, variable.frame);
            if is_passed
                && variable.storage == Storage::Local
                && scoping.symbol_is_mutated(reference.symbol)
            {
                variable.storage = if flags.intersects(SymbolFlags::Class | SymbolFlags::Function) {
                    Storage::Shared
                } else {
                    Storage::Cell
                };
            }
            if variable.storage != Storage::Static && !is_passed {
                variable.storage = if is_top_level {
                    Storage::Static
                } else {
                    Storage::Shared
                };
            }
            let is_recursive = |function: &FrameId| {
                let mut frame = Some(from);
                while let Some(next) = frame.filter(|next| next != function) {
                    frame = parent(frames, next);
                }
                frame.is_some()
            };
            let own = functions.get(&reference.symbol);
            if own.is_some_and(is_recursive) || function.is_called && !is_top_level {
                // It is the calls that have to come later.
                continue;
            }
            if has_dead_zone && function.value_of == Some(reference.symbol) {
                variable.is_early = true;
                continue;
            }
            let runs = if reference.ordinal == u32::MAX {
                u32::MAX
            } else if let Some(&first) = function.hoisted.and_then(|symbol| first_use.get(&symbol))
            {
                // One that is made late finds what is declared before.
                let declaration = scoping.symbol_declaration(reference.symbol);
                let made = function.hoisted.and_then(|it| late.get(&it));
                variable.is_early |= made.is_none_or(|made| *made <= declaration);
                first
            } else {
                variable.is_early |= function.created < variable.declared;
                if variable.frame == PROGRAM {
                    first_run(function.created)
                } else {
                    function.created
                }
            };
            variable.is_read_early |= is_variable && runs < variable.declared;
            if has_dead_zone && (runs < variable.declared || !reference.is_ordered) {
                let is_only_in_cycle = reference.is_ordered
                    && variable.frame == PROGRAM
                    && without_cycle
                        .as_ref()
                        .is_some_and(|(first_use, first_run)| {
                            let hoisted = function.hoisted.and_then(|it| first_use.get(&it));
                            let runs =
                                hoisted.map_or_else(|| first_run(function.created), |it| *it);
                            runs >= variable.declared
                        });
                variable.is_only_early_in_cycle =
                    is_only_in_cycle && (!variable.is_checked || variable.is_only_early_in_cycle);
                variable.is_checked = true;
                variable.is_early = true;
            }
        }
        for (symbol, variable) in &mut variables {
            if variable.is_checked && variable.storage == Storage::Local
                || variable.is_early && variable.storage == Storage::Cell
            {
                variable.storage = Storage::Shared;
            }
            let flags = scoping.symbol_flags(*symbol);
            let declaration = scoping.symbol_declaration(*symbol);
            // The name of a function expression in itself has its value from the start.
            let is_own_name = matches!(collector.nodes.kind(declaration), AstKind::Function(it)
                if it.is_expression());
            // `var`s start as `undefined`, and functions and classes can use themselves.
            let is_declared_once = (is_own_name || !flags.is_function())
                && !flags.intersects(SymbolFlags::Class)
                && (!flags.intersects(SymbolFlags::FunctionScopedVariable)
                    || flags.intersects(SymbolFlags::CatchVariable)
                    || collector.parameters.contains(symbol));
            if variable.storage == Storage::Shared
                && !variable.is_checked
                && !variable.is_early
                && is_declared_once
                && (!scoping.symbol_is_mutated(*symbol)
                    || changes_between_rounds(*symbol, scoping, collector.nodes))
                && scoping.symbol_redeclarations(*symbol).is_empty()
            {
                variable.storage = Storage::Fixed;
            }
        }
        // These are changed without an assignment to them.
        let mapped = frames.iter().flat_map(|frame| &frame.mapped).flatten();
        for symbol in mapped {
            if let Some(variable) = variables.get_mut(symbol) {
                variable.storage = Storage::Shared;
            }
        }

        self.variables = variables;
        self.late_functions = late;
    }

    /// Has the object of a literal hold variables themselves, and not references to them. Those
    /// are the variables that only `functions` use once the literal made its only object, which
    /// get them from the object.
    fn move_variables(&mut self, literal: NodeId, functions: &[NodeId]) {
        let Collector {
            scoping,
            nodes,
            frames,
            ..
        } = &self.collector;
        let around = |node: NodeId| {
            let mut ancestors = nodes.ancestors(node);
            let found = ancestors
                .find(|it| it.kind().is_function_like() || matches!(it.kind(), AstKind::Class(_)));
            found.map(oxc_semantic::AstNode::id)
        };
        let start = nodes.kind(literal).span();
        let own = around(literal);
        let loops = nodes.ancestor_kinds(literal);
        let loops = loops.take_while(|it| !it.is_function_like());
        let bodies = loops.filter_map(|it| match it {
            AstKind::ForStatement(it) => Some(it.body.span()),
            AstKind::ForInStatement(it) => Some(it.body.span()),
            AstKind::ForOfStatement(it) => Some(it.body.span()),
            AstKind::WhileStatement(it) => Some(it.body.span()),
            AstKind::DoWhileStatement(it) => Some(it.body.span()),
            _ => None,
        });
        let bodies: Vec<_> = bodies.collect();
        let is_moved = |symbol: SymbolId| {
            let flags = scoping.symbol_flags(symbol);
            let is_mapped = |it: &Frame| it.mapped.iter().flatten().any(|it| *it == symbol);
            let mut uses = scoping.get_resolved_references(symbol);
            // Each round of a loop has its own.
            let declared = scoping.symbol_span(symbol);
            (flags.intersects(SymbolFlags::BlockScopedVariable)
                || self.collector.parameters.contains(&symbol))
                && !flags.intersects(SymbolFlags::Class | SymbolFlags::Function)
                && scoping.symbol_redeclarations(symbol).is_empty()
                && around(scoping.symbol_declaration(symbol)) == own
                && bodies.iter().all(|it| it.contains_inclusive(declared))
                && !frames.iter().any(is_mapped)
                && uses.all(|it| {
                    let function = around(it.node_id());
                    function.is_some_and(|it| functions.contains(&it))
                        || function == own && nodes.kind(it.node_id()).span().end <= start.start
                })
        };
        for (symbol, variable) in &mut self.variables {
            if variable.storage == Storage::Shared
                && !variable.is_checked
                && !variable.is_early
                && is_moved(*symbol)
            {
                variable.storage = Storage::Cell;
            }
        }
    }

    /// The constants that hold what an object literal makes, if only functions in the literal can
    /// use them before that, with those functions. By the literals.
    fn itselves(&self) -> FxHashMap<NodeId, (SymbolId, Vec<NodeId>)> {
        let Collector { scoping, nodes, .. } = &self.collector;
        let mut found = FxHashMap::default();
        for (&symbol, variable) in &self.variables {
            if variable.storage != Storage::Shared
                || !scoping.symbol_flags(symbol).is_const_variable()
            {
                continue;
            }
            let declaration = scoping.symbol_declaration(symbol);
            let AstKind::VariableDeclarator(declarator) = nodes.kind(declaration) else {
                continue;
            };
            let init = declarator
                .init
                .as_ref()
                .map(Expression::get_inner_expression);
            let Some(Expression::ObjectExpression(literal)) = init else {
                continue;
            };
            let is_name = matches!(declarator.id, BindingPattern::BindingIdentifier(_));
            let mut around = nodes.ancestor_kinds(declaration);
            let is_const = matches!(around.next(), Some(AstKind::VariableDeclaration(it))
                if it.kind == VariableDeclarationKind::Const);
            // Another `case` can run without the declaration.
            let is_in_case = matches!(around.next(), Some(AstKind::SwitchCase(_)));
            if !is_name || !is_const || is_in_case {
                continue;
            }
            let home = scoping.get_node_id(scoping.symbol_scope_id(symbol));
            let mut functions = Vec::new();
            let is_later = scoping.get_resolved_references(symbol).all(|it| {
                let node = it.node_id();
                let is_inside = literal.span.contains_inclusive(nodes.kind(node).span());
                let mut outermost = None;
                for it in nodes.ancestors(node) {
                    if it.id() == literal.node_id.get() || it.id() == home {
                        break;
                    }
                    let is_hoisted = matches!(it.kind(), AstKind::Function(it)
                        if it.is_declaration());
                    if is_hoisted && !is_inside {
                        return false;
                    }
                    if it.kind().is_function_like() || matches!(it.kind(), AstKind::Class(_)) {
                        outermost = Some(it.id());
                    }
                }
                if is_inside {
                    functions.extend(outermost.filter(|it| !functions.contains(it)));
                    outermost.is_some()
                } else {
                    nodes.kind(node).span().start >= literal.span.end
                }
            });
            if is_later && !functions.is_empty() {
                found.insert(literal.node_id.get(), (symbol, functions));
            }
        }
        found
    }

    /// The functions that may use something of the code around them which isn't static, besides
    /// what [`Self::itselves`] found.
    fn capturing(
        &self,
        itselves: &FxHashMap<NodeId, (SymbolId, Vec<NodeId>)>,
    ) -> FxHashSet<FrameId> {
        let frames = &self.collector.frames;
        let own = frames.iter().enumerate();
        let own = own.filter(|(_, it)| !it.captures.is_empty());
        let mut found: FxHashSet<_> = own.map(|(frame, _)| FrameId(frame)).collect();
        let itself = itselves.values().map(|(symbol, it)| (*symbol, it));
        let itself: FxHashMap<_, _> = itself.collect();
        let variables = self.collector.references.iter().chain(&self.passed);
        let variables = variables.filter_map(|it| {
            let variable = self.variables.get(&it.symbol)?;
            let is_itself = |frame: FrameId| {
                let functions = itself.get(&it.symbol).into_iter().copied().flatten();
                let mut functions = functions.filter_map(|it| self.collector.frame_of.get(it));
                functions.any(|it| *it == frame)
            };
            if variable.storage.is_static() || is_itself(home(frames, it.frame)) {
                return None;
            }
            Some((it.frame, variable.frame))
        });
        let names = self.collector.private_uses.iter();
        let names = names.map(|&(id, frame)| (frame, self.collector.private_names[id].frame));
        for (from, to) in variables.chain(names) {
            let (mut frame, to) = (home(frames, from), home(frames, to));
            while frame != to {
                found.insert(frame);
                let Some(parent) = parent(frames, frame) else {
                    break;
                };
                frame = parent;
            }
        }
        found
    }

    /// The analysis without its types, and what those are inferred from.
    fn analysis(
        self,
        structs: Structs,
        field_values: FieldValues<'a>,
    ) -> (Analysis, Parts<'s, 'a>) {
        let mut collector = self.collector;
        let imported = self.imported_calls.into_iter();
        let imported = imported.map(|(call, (module, function))| {
            let function = ImportedFunction {
                module,
                function,
                returns: Type::Unknown,
                range: None,
                is_async: false,
            };
            (call, function)
        });
        let mut structs = structs;
        let dispatches = std::mem::take(&mut structs.dispatches).into_iter();
        let dispatches = dispatches.map(|(call, targets)| {
            let targets = targets.into_iter().map(|(classes, (module, function))| {
                let function = ImportedFunction {
                    module,
                    function,
                    returns: Type::Unknown,
                    range: None,
                    is_async: false,
                };
                (classes, function)
            });
            (call, targets.collect())
        });
        let mut analysis = Analysis {
            imported_calls: imported.collect(),
            dispatches: dispatches.collect(),
            structs,
            direct: self.direct,
            direct_calls: self.direct_calls,
            by_reference: FxHashSet::default(),
            frames: Vec::new(),
            frame_of: std::mem::take(&mut collector.frame_of),
            variables: self.variables,
            slots: FxHashMap::default(),
            private_names: std::mem::take(&mut collector.private_names),
            class_private_names: std::mem::take(&mut collector.class_private_names),
            private_references: std::mem::take(&mut collector.private_references),
            statics: FxHashMap::default(),
            items: Names::default(),
            math_is_intrinsic: collector.math_is_intrinsic,
            math_names: math_names::find(collector.scoping, collector.nodes),
            changes: Changes::default(),
            has_ranges: false,
            patterns: FxHashMap::default(),
            held_patterns: FxHashMap::default(),
            arrays: stack::arrays(&collector),
            local_lists: stack::lists(&collector),
            slices: std::mem::take(&mut collector.slices),
            argument_counts: collector.lasting_argument_counts(),
            argument_reads: collector.lasting_argument_reads(),
            suspending: std::mem::take(&mut collector.suspending),
            awaited: std::mem::take(&mut collector.awaited),
            together: std::mem::take(&mut collector.together),
            late: std::mem::take(&mut collector.late),
            held: std::mem::take(&mut collector.held),
            generating: std::mem::take(&mut collector.generating),
            inside: bounds::find(
                collector.nodes.program(),
                collector.scoping,
                collector.nodes,
            ),
            unchanged: FxHashSet::default(),
            quiet: FxHashMap::default(),
            function_changes: Arc::default(),
            on_stack: passed::Passed::default(),
            values: FxHashSet::default(),
            late_functions: self.late_functions,
            known: self.known,
        };
        let is_constant = |symbol| {
            !self.links.exported.contains(&symbol)
                && analysis
                    .variables
                    .get(&symbol)
                    .is_some_and(|it| !it.is_checked)
        };
        let patterns = globals::patterns(&collector, is_constant);
        if !analysis.changes.patterns {
            analysis.held_patterns = held_patterns::find(
                &collector,
                |symbol| {
                    // Functions that share it could need it before its declaration, or a binding.
                    is_constant(symbol)
                        && !patterns.contains_key(&symbol)
                        && !matches!(
                            analysis.variables[&symbol].storage,
                            Storage::Shared | Storage::Cell | Storage::Fixed
                        )
                },
                |it| analysis.type_of(collector.scoping, it) == Type::Number,
            );
        }
        analysis.patterns = patterns;
        analysis.find_constants(&collector, &self.links.exported);
        let candidates = analysis.untyped(&collector, &self.passed);
        let parts = Parts {
            collector,
            passed: self.passed,
            candidates,
            field_values,
        };
        (analysis, parts)
    }
}

impl Analysis {
    /// Finds what depends on the types.
    fn finish(&mut self, parts: Parts<'_, '_>, exported: &FxHashSet<SymbolId>) {
        let collector = parts.collector;
        let scoping = collector.scoping;
        for (symbol, variable) in &mut self.variables {
            let is_shared = match variable.storage {
                Storage::Cell => !variable.stored().is_copied(),
                Storage::Fixed => matches!(variable.ty, Type::Mixed(_)),
                _ => false,
            };
            if is_shared {
                variable.storage = Storage::Shared;
            }
            if variable.storage == Storage::Static
                && !variable.is_checked
                && !exported.contains(symbol)
                && variable.stored().is_copied()
            {
                variable.storage = Storage::StaticCell;
            }
        }
        let functions = self.direct.values().filter(|it| !it.is_inlined());
        for symbol in functions.flat_map(|direct| &direct.parameters) {
            if matches!(
                self.variables[symbol].stored(),
                Type::Any
                    | Type::String
                    | Type::OptionalString
                    | Type::Instance(_)
                    | Type::Mixed(_)
            ) && !scoping.symbol_is_mutated(*symbol)
                && scoping.symbol_redeclarations(*symbol).is_empty()
            {
                self.by_reference.insert(*symbol);
            }
        }
        // Those that hold a typed list need none of this.
        let variables = &self.variables;
        self.slices.retain(|symbol| {
            let variable = variables.get(symbol);
            variable.is_some_and(|it| it.is_held() && it.stored() == Type::Any)
        });
        let itselves = self.find_itselves(&collector, &parts.passed);
        self.slots = self.shared_slots(&collector, &itselves);
        let mut frames = collector.frames;
        for name in &mut self.private_names {
            name.frame = home(&frames, name.frame);
        }

        // What each function captures. Those that are only called have no object to capture.
        let functions = self.direct.iter();
        let called = functions.filter(|(id, _)| frames[self.frame_of[*id].0].is_called);
        let called: FxHashSet<_> = called.filter_map(|(_, it)| it.symbol).collect();
        let captured = collector
            .references
            .iter()
            .chain(&parts.passed)
            .filter(|reference| !called.contains(&reference.symbol))
            .filter(|reference| {
                self.variables
                    .get(&reference.symbol)
                    .is_some_and(|variable| match variable.storage {
                        Storage::Shared => true,
                        Storage::Local | Storage::Cell | Storage::Fixed => {
                            variable.frame != home(&frames, reference.frame)
                        }
                        Storage::Static | Storage::StaticCell | Storage::Constant => false,
                    })
            })
            .map(|reference| {
                let home = self.variables[&reference.symbol].frame;
                let capture = if self.slots.contains_key(&reference.symbol) {
                    Capture::Scope(home)
                } else {
                    Capture::Symbol(reference.symbol)
                };
                (capture, reference.frame, home)
            })
            .chain(collector.private_uses.iter().filter_map(|&(id, frame)| {
                let name = &self.private_names[id];
                (!name.is_static).then_some((Capture::Private(id), frame, name.frame))
            }));
        let captured: Vec<_> = captured.collect();
        for (capture, frame, to) in captured {
            let mut frame = home(&frames, frame);
            while frame != to {
                add(&mut frames[frame.0].captures, capture);
                let Some(parent) = parent(&frames, frame) else {
                    break;
                };
                frame = parent;
            }
        }
        self.frames = frames;
        self.hold_values(&itselves);
        self.name(scoping);
    }

    /// The constants whose value is a function that uses them, with its frame.
    fn find_itselves(
        &self,
        collector: &Collector<'_, '_>,
        passed: &[Reference],
    ) -> FxHashMap<SymbolId, FrameId> {
        let (scoping, nodes, frames) = (collector.scoping, collector.nodes, &collector.frames);
        let mut itselves = FxHashMap::default();
        for reference in collector.references.iter().chain(passed) {
            let symbol = reference.symbol;
            let Some(variable) = self.variables.get(&symbol) else {
                continue;
            };
            let from = home(frames, reference.frame);
            if variable.storage != Storage::Shared
                || variable.ty != Type::Any
                || from == variable.frame
                || itselves.contains_key(&symbol)
                || scoping.symbol_is_mutated(symbol)
                || !scoping.symbol_redeclarations(symbol).is_empty()
            {
                continue;
            }
            let declaration = scoping.symbol_declaration(symbol);
            let function = match nodes.kind(declaration) {
                AstKind::Function(it) if it.is_declaration() => {
                    // Sloppy code can have another variable with its name around the block.
                    let is_in_block = frames[variable.frame.0].is_sloppy
                        && !matches!(nodes.parent_kind(declaration), AstKind::FunctionBody(_));
                    if is_in_block {
                        continue;
                    }
                    it.node_id.get()
                }
                AstKind::VariableDeclarator(it)
                    if scoping
                        .symbol_flags(symbol)
                        .intersects(SymbolFlags::BlockScopedVariable)
                        && it.id.is_binding_identifier() =>
                {
                    match &it.init {
                        Some(Expression::FunctionExpression(it)) => it.node_id.get(),
                        Some(Expression::ArrowFunctionExpression(it)) => it.node_id.get(),
                        _ => continue,
                    }
                }
                _ => continue,
            };
            let Some(&own) = self.frame_of.get(&function) else {
                continue;
            };
            // Others have no object, or no call to find it in.
            let has_call = !frames[own.0].is_called
                && !frames[own.0].is_inlined
                && !self.direct.contains_key(&function)
                && !self.on_stack.functions.contains(&function)
                && !self.structs.types.contains_key(&function);
            let is_inside = || {
                let mut frame = Some(from);
                while let Some(next) = frame.filter(|next| *next != own) {
                    frame = parent(frames, next);
                }
                frame.is_some()
            };
            if has_call && is_inside() {
                itselves.insert(symbol, own);
            }
        }
        itselves
    }

    /// Has functions use the value of such constants, and not a binding, where they always have
    /// one: in the function itself, and in those that are only called.
    fn hold_values(&mut self, itselves: &FxHashMap<SymbolId, FrameId>) {
        for (&symbol, &own) in itselves {
            let capture = Capture::Symbol(symbol);
            let Some(variable) = self.variables.get_mut(&symbol) else {
                continue;
            };
            let frames = &mut self.frames;
            let is_called = |it: &Frame| it.is_called && it.captures.contains(&capture);
            if variable.is_checked && frames.iter().any(is_called) {
                continue;
            }
            frames[own.0].captures.retain(|it| *it != capture);
            frames[own.0].itself = Some(symbol);
            let mut is_shared = variable.is_checked;
            for index in 0..frames.len() {
                let mut frame = Some(home(frames, FrameId(index)));
                let has_value = loop {
                    match frame {
                        Some(it) if it == variable.frame => break false,
                        Some(it) if it == own || frames[it.0].is_called => break true,
                        Some(it) => frame = parent(frames, it),
                        None => break false,
                    }
                };
                if has_value {
                    self.values.insert((FrameId(index), symbol));
                } else {
                    is_shared |= frames[index].captures.contains(&capture);
                }
            }
            if !is_shared {
                variable.storage = Storage::Local;
            }
        }
    }

    /// Whether the binding of a variable is made once in a call of the function with this frame.
    fn is_declared_once(
        &self,
        symbol: SymbolId,
        frame: FrameId,
        (scoping, nodes): (&Scoping, &AstNodes<'_>),
    ) -> bool {
        let flags = scoping.symbol_flags(symbol);
        if flags.intersects(SymbolFlags::Class | SymbolFlags::CatchVariable) {
            return false;
        }
        let declaration = scoping.symbol_declaration(symbol);
        if matches!(nodes.kind(declaration), AstKind::Function(it) if it.is_expression()) {
            return false;
        }
        for kind in nodes.ancestor_kinds(declaration) {
            if kind.is_iteration_statement() && !is_var(flags) {
                return false;
            }
            if kind.is_function_like() || matches!(kind, AstKind::StaticBlock(_)) {
                // The code of some callbacks is in the function around them.
                return self.frame_of.get(&kind.node_id()) == Some(&frame);
            }
        }
        false
    }

    /// The places of the variables that share a binding with others of the same function. `var`s
    /// come first, as they start as `undefined`.
    fn shared_slots(
        &self,
        collector: &Collector<'_, '_>,
        itselves: &FxHashMap<SymbolId, FrameId>,
    ) -> FxHashMap<SymbolId, usize> {
        let mapped: FxHashSet<SymbolId> = collector
            .frames
            .iter()
            .flat_map(|frame| frame.mapped.iter().flatten().copied())
            .collect();
        let mut scopes: FxHashMap<FrameId, Vec<(bool, SymbolId)>> = FxHashMap::default();
        for (symbol, variable) in &self.variables {
            if variable.storage == Storage::Shared
                && variable.frame != PROGRAM
                && !matches!(variable.ty, Type::Instance(_) | Type::Mixed(_))
                && !mapped.contains(symbol)
                && !itselves.contains_key(symbol)
                && !collector.parameters.contains(symbol)
                // Parameters use it, before the others exist.
                && !collector.scoping.symbol_name(*symbol).starts_with(direct_evals::SCOPE)
                && self.is_declared_once(
                    *symbol,
                    variable.frame,
                    (collector.scoping, collector.nodes),
                )
            {
                let is_var = is_var(collector.scoping.symbol_flags(*symbol));
                let scope = scopes.entry(variable.frame).or_default();
                scope.push((!is_var, *symbol));
            }
        }
        let mut slots = FxHashMap::default();
        for scope in scopes.values_mut().filter(|scope| scope.len() >= SCOPE) {
            scope.sort_unstable();
            for (slot, (_, symbol)) in scope.iter().enumerate() {
                slots.insert(*symbol, slot);
            }
        }
        slots
    }
}

/// The method and arguments of an `f.apply(…, …)`.
pub(crate) fn applied<'e, 'a>(
    it: &'e CallExpression<'a>,
) -> Option<(&'e StaticMemberExpression<'a>, [&'e Expression<'a>; 2])> {
    let Expression::StaticMemberExpression(method) = &it.callee else {
        return None;
    };
    let [this, list] = it.arguments.as_slice() else {
        return None;
    };
    let is_plain = method.property.name == "apply" && !method.optional && !it.optional;
    let is_super = matches!(method.object, Expression::Super(_));
    (is_plain && !is_super)
        .then(|| Some((&**method, [this.as_expression()?, list.as_expression()?])))
        .flatten()
}

/// Whether a variable is one of a `for` loop that only the loop's head changes, and that only the
/// body has functions use. Each round has its own copy, so to those functions it never changes.
fn changes_between_rounds(symbol: SymbolId, scoping: &Scoping, nodes: &AstNodes<'_>) -> bool {
    let declaration = scoping.symbol_declaration(symbol);
    let mut parents = nodes.ancestor_kinds(declaration);
    let Some(AstKind::VariableDeclaration(declaration)) = parents
        .find(|kind| !matches!(kind, AstKind::VariableDeclarator(_)) && !is_in_pattern(*kind))
    else {
        return false;
    };
    let Some(AstKind::ForStatement(it)) = parents.next() else {
        return false;
    };
    let is_of_head = matches!(&it.init, Some(ForStatementInit::VariableDeclaration(init))
        if init.span == declaration.span);
    let body = it.body.span();
    is_of_head
        && scoping.get_resolved_references(symbol).all(|reference| {
            let node = reference.node_id();
            if body.contains_inclusive(nodes.kind(node).span()) {
                return !reference.is_write();
            }
            nodes
                .ancestor_kinds(node)
                .take_while(|kind| !matches!(kind, AstKind::ForStatement(of) if of.span == it.span))
                .all(|kind| !kind.is_function_like() && !matches!(kind, AstKind::Class(_)))
        })
}

/// Whether this is a part of a pattern that declares variables.
fn is_in_pattern(kind: AstKind<'_>) -> bool {
    matches!(
        kind,
        AstKind::ObjectPattern(_)
            | AstKind::ArrayPattern(_)
            | AstKind::BindingProperty(_)
            | AstKind::AssignmentPattern(_)
            | AstKind::BindingRestElement(_)
    )
}

/// Whether these are the flags of a `var`.
pub(crate) fn is_var(flags: SymbolFlags) -> bool {
    flags.intersects(SymbolFlags::FunctionScopedVariable) && !flags.is_function()
}

/// Finds the structs of the program, and what each module has of them.
fn find_structs<'a>(
    graph: &Graph<'a>,
    drafts: &[Draft<'_, 'a>],
    changes: Changes,
    before: &mut Option<structs::Earlier<'a>>,
) -> Result<structs::Found<'a>, structs::Undone> {
    let mut candidates = Vec::new();
    let mut modules = Vec::new();
    let mut private_names = 0;
    let mut only_called = only_called::find(drafts, graph);
    for (place, (draft, module)) in drafts.iter().zip(&graph.0).enumerate() {
        let Draft {
            collector,
            links,
            variables,
            ..
        } = draft;
        // The numbers of private names are unique in the program.
        let first = private_names;
        private_names += collector.private_names.len();
        let private_id = move |node| {
            let id = collector.private_references.get(&node)?;
            Some(first + id)
        };
        let frame = |node: NodeId| &collector.frames[collector.frame_of[&node].0];
        let itselves = draft.itselves();
        let capturing = draft.capturing(&itselves);
        let imports = links.imports.iter().map(|(local, it)| (*local, *it));
        let imports: FxHashMap<_, _> = imports
            .filter(|(_, (home, symbol))| !drafts[*home].links.opaque.contains(symbol))
            .collect();
        let found = Candidate::all(
            place,
            module.program,
            &links.opaque,
            collector.scoping,
            &imports,
            &private_id,
            (!changes.errors, !changes.collections && !changes.arrays),
            |symbol| {
                let home = links.imports.get(&symbol);
                home.is_some_and(|(home, symbol)| {
                    let module = &graph.0[*home];
                    module.is_library
                        && module.path == Path::new("node:events")
                        && module.scoping.symbol_name(*symbol) == structs::EMITTER
                })
            },
            |function| {
                let frame = frame(function);
                let shared = &frame.shared;
                !frame.uses_call && shared.iter().all(|it| *it == Capture::This)
            },
        );
        candidates.extend(found.into_iter().filter_map(|mut it| {
            let variable = &variables[&it.symbol];
            it.is_checked = variable.is_checked;
            let constructor = it.constructor.map(|it| it.node_id.get());
            let is_direct = constructor.is_none_or(|it| draft.direct.contains_key(&it));
            // It is `undefined` before it runs, where the name of a struct's class throws.
            let is_undefined = it.is_early_variable() && !variable.is_only_early_in_cycle;
            (is_direct && !is_undefined).then_some(it)
        }));
        let names = math_names::find(collector.scoping, collector.nodes);
        let waiting: FxHashSet<FrameId> = collector
            .frame_of
            .iter()
            .filter(|(node, _)| can_wait(collector.nodes, **node))
            .map(|(_, frame)| *frame)
            .collect();
        modules.push(structs::ModuleContext {
            program: module.program,
            written: &module.said.written,
            lists: &module.said.lists,
            is_library: module.is_library,
            scoping: collector.scoping,
            imports,
            tracked: Box::new(tracked(draft)),
            only_called: std::mem::take(&mut only_called[place]),
            needs_instance: Box::new(|symbol| {
                let variable = variables.get(&symbol);
                variable.is_some_and(|it| {
                    let is_static = matches!(it.storage, Storage::Static | Storage::StaticCell);
                    let is_member = is_static && is_member(collector.scoping.symbol_name(symbol));
                    let is_only_in_cycle = is_static && it.is_only_early_in_cycle;
                    it.is_checked && !is_only_in_cycle && !is_member
                })
            }),
            direct: &draft.direct,
            direct_calls: &draft.direct_calls,
            mapped: &collector.mapped,
            imported_calls: &draft.imported_calls,
            together: &collector.together,
            late: &collector.late,
            nodes: collector.nodes,
            held: &collector.held,
            is_shared: Box::new(|symbol| {
                matches!(
                    variables[&symbol].storage,
                    Storage::Shared | Storage::Cell | Storage::Fixed
                )
            }),
            only_reads: Box::new(move |node| {
                let reads = Reads {
                    nodes: collector.nodes,
                    scoping: collector.scoping,
                    can_read_members: true,
                    can_read_name: true,
                    can_be_key: false,
                };
                reads.only_reads(node)
            }),
            shares_this: Box::new(move |node| frame(node).shared.contains(&Capture::This)),
            waits: Box::new(move |node| can_wait(collector.nodes, node)),
            is_waiting: Box::new(move |symbol| {
                variables
                    .get(&symbol)
                    .is_some_and(|it| waiting.contains(&home(&collector.frames, it.frame)))
            }),
            captures: Box::new(move |node| capturing.contains(&collector.frame_of[&node])),
            itselves,
            takes_only_this: Box::new(move |node| {
                let it = frame(node);
                let outer = it.parent.map(|parent| &collector.frames[parent.0]);
                !it.uses_call
                    && !it.uses_super
                    && it.captures.iter().all(|it| *it == Capture::This)
                    && outer.is_some_and(|it| !it.is_derived_constructor)
            }),
            primitive: Box::new(move |expression| {
                let is_intrinsic = collector.math_is_intrinsic;
                if matches!(expression, Expression::CallExpression(it)
                    if math_call(is_intrinsic, &names, collector.scoping, it).is_some())
                {
                    return Some((Primitive::Number, false));
                }
                if let Expression::CallExpression(it) = expression
                    && let Some(function) = globals::global_call(&changes, collector.scoping, it)
                {
                    return match function.returns() {
                        Type::Number => Some((Primitive::Number, false)),
                        Type::Boolean => Some((Primitive::Boolean, false)),
                        Type::String => Some((Primitive::String, false)),
                        _ => None,
                    };
                }
                draft.known.primitive(expression.node_id())
            }),
            is_math_spread: Box::new(|call| {
                math_spread(collector.math_is_intrinsic, collector.scoping, call).is_some()
            }),
            regexps: globals::regexps(collector),
            narrowing: structs::Narrowing::find(module.program, collector.scoping),
            private_id: Box::new(private_id),
            first_private: first,
        });
    }
    let mut own = modules.iter().filter(|it| !it.is_library);
    let has_mocks = own.any(|it| it.program.source_text.contains("node:test"));
    let context = structs::Context {
        modules,
        candidates,
        families: structs::Families::default(),
        changes,
        names: FxHashSet::default(),
        has_plain_classes: false,
        has_mocks,
        named_writes: NamedWrites::default(),
        claims: structs::Uses::default(),
    };
    structs::find(context, before)
}

/// Says which variables get no value but those in the source.
fn tracked<'r>(draft: &'r Draft<'_, '_>) -> impl Fn(SymbolId) -> bool + 'r {
    let Draft {
        collector,
        links,
        variables,
        direct,
        ..
    } = draft;
    let Collector {
        scoping,
        nodes,
        assigned,
        references,
        ..
    } = collector;
    let opaque = &links.opaque;
    // Uses of others before their declaration are checked.
    let early: FxHashSet<SymbolId> = references
        .iter()
        .filter(|reference| {
            let flags = scoping.symbol_flags(reference.symbol);
            flags.intersects(SymbolFlags::FunctionScopedVariable)
                && variables
                    .get(&reference.symbol)
                    .is_some_and(|variable| reference.ordinal < variable.declared)
        })
        .map(|reference| reference.symbol)
        .collect();
    let parameters: FxHashSet<SymbolId> = direct
        .values()
        .flat_map(|direct| direct.parameters.iter().copied())
        .collect();
    let is_tracked = move |symbol| {
        let is_parameter = parameters.contains(&symbol);
        let Some(assignments) = assigned.get(&symbol) else {
            return false;
        };
        // What a parameter starts with is noted first.
        let rest = &assignments[usize::from(is_parameter)..];
        variables
            .get(&symbol)
            .is_some_and(|variable| match variable.storage {
                Storage::Local | Storage::Cell | Storage::Fixed => true,
                Storage::Shared => {
                    !variable.is_checked || is_set_once(symbol, scoping, nodes, assignments)
                }
                // The variable of an instance says itself if it has none yet.
                Storage::Static | Storage::StaticCell => {
                    (!variable.is_checked
                        || is_set_once(symbol, scoping, nodes, assignments)
                        || variable.is_only_early_in_cycle
                        || is_member(scoping.symbol_name(symbol)))
                        && !opaque.contains(&symbol)
                }
                Storage::Constant => false,
            })
            && !early.contains(&symbol)
            && !rest.iter().any(|how| matches!(how, Assigned::Anything))
            && (is_parameter || is_always_initialised(symbol, scoping, nodes, assignments))
    };
    // The solver asks for the same ones very often.
    let known = RefCell::new(FxHashMap::default());
    move |symbol| {
        let found = known.borrow().get(&symbol).copied();
        found.unwrap_or_else(|| {
            let found = is_tracked(symbol);
            known.borrow_mut().insert(symbol, found);
            found
        })
    }
}

impl Draft<'_, '_> {
    /// Forgets what functions that nothing calls assign and pass: `structs` hasn't seen it either.
    fn forget_uncalled(&mut self, uncalled: &FxHashSet<NodeId>) {
        if uncalled.is_empty() {
            return;
        }
        let nodes = self.collector.nodes;
        let can_run = |node: &NodeId| nodes.ancestor_ids(*node).all(|it| !uncalled.contains(&it));
        for assigned in self.collector.assigned.values_mut() {
            assigned.retain_mut(|how| match how {
                Assigned::Arguments(_, calls) => {
                    calls.retain(can_run);
                    true
                }
                Assigned::Assignment(node) | Assigned::Update(node) => can_run(node),
                _ => true,
            });
        }
        self.imported_calls.retain(|call, _| can_run(call));
    }
}

/// Gives the structs' variables and functions their types, and has their methods called directly.
fn use_structs(drafts: &mut [Draft<'_, '_>], found: &[(Structs, FieldValues<'_>)]) {
    // The functions of each module, with the calls in the same module.
    let mut calls_of: Vec<FxHashMap<NodeId, Vec<NodeId>>> = Vec::new();
    calls_of.resize_with(drafts.len(), FxHashMap::default);
    for (place, (structs, _)) in found.iter().enumerate() {
        for &(call, (home, function)) in &structs.calls {
            let calls = calls_of[home].entry(function).or_default();
            if structs.dispatches.contains_key(&call) {
                // What it passes is noted like what other modules do.
            } else if home == place {
                calls.push(call);
            } else {
                let imported = &mut drafts[place].imported_calls;
                imported.insert(call, (home, function));
            }
        }
    }
    for ((draft, (structs, _)), calls_of) in drafts.iter_mut().zip(found).zip(calls_of) {
        // Code that doesn't know them calls those too, with any arguments.
        let exposed = &structs.exposed;
        // Any other calls are in code that never runs, whose values have no type, or have an
        // object that stands for the instance.
        draft
            .direct_calls
            .retain(|_, it| !calls_of.contains_key(it) && !exposed.contains(it));
        for function in &draft.collector.only_for_structs {
            if !calls_of.contains_key(function) && !exposed.contains(function) {
                draft.direct.remove(function);
            }
        }
        for function in exposed {
            if let Some(direct) = draft.direct.get_mut(function) {
                direct.needs_object = false;
            }
        }
        for (function, calls) in calls_of {
            let direct_calls = calls.iter().map(|call| (*call, function));
            draft.direct_calls.extend(direct_calls);
            if let Some(direct) = draft.direct.get_mut(&function) {
                direct.needs_object = false;
                if !exposed.contains(&function) {
                    direct.note_arguments(&mut draft.collector.assigned, &calls);
                }
            }
        }
        for (function, direct) in &draft.direct {
            if direct.callback.is_some() {
                let assigned = &mut draft.collector.assigned;
                direct.note_first(assigned, |index| Assigned::Callback(index, *function));
            }
            if direct.is_value {
                let assigned = &mut draft.collector.assigned;
                direct.note_first(assigned, |index| Assigned::Passed(index, *function));
            }
        }
        draft.forget_uncalled(&structs.uncalled);
        for (symbol, ty) in &structs.variables {
            if let Some(variable) = draft.variables.get_mut(symbol) {
                variable.ty = *ty;
            }
        }
        for (function, ty) in &structs.returns {
            if let Some(direct) = draft.direct.get_mut(function) {
                direct.returns = *ty;
            }
        }
        for (function, ty) in &structs.yields {
            if let Some(direct) = draft.direct.get_mut(function) {
                direct.yields = Some(*ty);
            }
        }
    }
}

/// How often each variable is used, and the functions that calls could call directly.
fn direct_functions(
    collector: &mut Collector<'_, '_>,
) -> (FxHashMap<SymbolId, usize>, FxHashMap<NodeId, Direct>) {
    let found = std::mem::take(&mut collector.direct);
    let (scoping, frames) = (collector.scoping, &collector.frames);
    let mut uses: FxHashMap<SymbolId, usize> = FxHashMap::default();
    let mut capturing: FxHashSet<FrameId> = FxHashSet::default();
    for reference in &collector.references {
        *uses.entry(reference.symbol).or_default() += 1;
        // What a function captures is passed to it with the call.
        let scope = scoping.symbol_scope_id(reference.symbol);
        if scope != scoping.root_scope_id()
            && let Some(&home) = collector.scope_frames.get(&scope)
        {
            let mut frame = reference.frame;
            while frame != home {
                capturing.insert(frame);
                let Some(parent) = frames[frame.0].parent else {
                    break;
                };
                frame = parent;
            }
        }
    }
    let direct = found.into_iter().filter(|(_, (frame, direct))| {
        let is_method = direct.symbol.is_none();
        let code = &frames[frame.0];
        !code.uses_call && (is_method || !code.uses_this) && !capturing.contains(frame)
    });
    let direct: FxHashMap<_, _> = direct
        .map(|(function, (frame, direct))| {
            if frames[frame.0].uses_super {
                collector.only_for_structs.push(function);
            }
            (function, direct)
        })
        .collect();
    (uses, direct)
}

/// Decides which functions return a promise as a `js::Task`. Of those that a former call chose, some
/// can be none any more.
fn find_passing(drafts: &mut [Draft<'_, '_>]) {
    let mut awaited = Awaited::of(drafts);
    let mut candidates: FxHashMap<FunctionPlace, Passing> = FxHashMap::default();
    for (place, draft) in drafts.iter_mut().enumerate() {
        for it in std::mem::take(&mut draft.collector.passing) {
            if awaited.contains(draft, place, it.function) {
                candidates.insert((place, it.function), it);
            } else {
                it.forget(draft);
            }
        }
    }
    let called = |drafts: &[Draft<'_, '_>], place: usize, call: NodeId| {
        let draft = &drafts[place];
        let own = draft.direct_calls.get(&call).map(|it| (place, *it));
        own.or_else(|| draft.imported_calls.get(&call).copied())
    };
    // What each returns depends on the others.
    let mut found: FxHashSet<FunctionPlace> = FxHashSet::default();
    loop {
        let gives_promise = |(place, _): &FunctionPlace, it: &Passing| {
            it.parts.is_some()
                || called(drafts, *place, it.call).is_some_and(|of| {
                    let direct = drafts[of.0].direct.get(&of.1);
                    found.contains(&of) || direct.is_some_and(|it| it.is_async() && !it.is_value)
                })
        };
        let all = candidates.iter();
        let all = all.filter(|(place, it)| !found.contains(place) && gives_promise(place, it));
        let next: Vec<_> = all.map(|(place, _)| *place).collect();
        if !next.is_empty() {
            found.extend(next);
            continue;
        }
        let names = candidates.keys().filter(|it| !found.contains(it));
        let names = names.filter_map(|it| method_name(drafts[it.0].collector.nodes, it.1));
        let known = awaited.others.len();
        awaited.others.extend(names);
        if awaited.others.len() == known {
            break;
        }
        // Methods with those names can't be any either.
        let dropped = candidates.extract_if(|(place, function), _| {
            !awaited.contains(&drafts[*place], *place, *function)
        });
        let dropped: Vec<_> = dropped.collect();
        for ((place, _), it) in dropped {
            it.forget(&mut drafts[place]);
        }
        found.clear();
    }
    for (place, it) in candidates {
        let draft = &mut drafts[place.0];
        if !found.contains(&place) {
            it.forget(draft);
            if it.parts.is_none()
                && let Some(direct) = draft.direct.get_mut(&place.1)
            {
                direct.forwards = direct.is_value.then_some(it.call);
            }
            continue;
        }
        draft.collector.late.insert(it.call);
        if it.parts.is_none() {
            draft.collector.together.insert(it.call);
        }
        if let Some(direct) = draft.direct.get_mut(&place.1) {
            direct.passes = Some(it.call);
        }
        draft.collector.passing.push(it);
    }
}

/// The functions whose promise some code only awaits, so that it needs no object there.
struct Awaited {
    functions: FxHashSet<FunctionPlace>,
    /// The names of such methods.
    methods: FxHashSet<String>,
    /// The names of methods that never return a promise as a `js::Task`. All that a call can run have
    /// to be alike.
    others: FxHashSet<String>,
}

impl Awaited {
    fn of(drafts: &[Draft<'_, '_>]) -> Self {
        let mut found = Self {
            functions: FxHashSet::default(),
            methods: FxHashSet::default(),
            others: FxHashSet::default(),
        };
        for (place, draft) in drafts.iter().enumerate() {
            let collector = &draft.collector;
            let returned: FxHashSet<NodeId> = collector.passing.iter().map(|it| it.call).collect();
            let is_awaited = |call: &NodeId| {
                collector.awaited.contains_key(call)
                    || collector.together.contains(call)
                    || returned.contains(call)
            };
            let own = draft.direct_calls.iter();
            let own = own.map(|(call, function)| (call, (place, *function)));
            let imported = draft.imported_calls.iter().map(|(call, it)| (call, *it));
            let calls = own.chain(imported).filter(|(call, _)| is_awaited(call));
            found.functions.extend(calls.map(|(_, it)| it));
            for call in collector.calls.iter().filter(|it| is_awaited(&it.node)) {
                if let Callee::Member(member) = call.callee
                    && let AstKind::StaticMemberExpression(it) = collector.nodes.kind(member)
                {
                    found.methods.insert(it.property.name.to_string());
                }
            }
            let could_pass: FxHashSet<NodeId> =
                collector.passing.iter().map(|it| it.function).collect();
            for (function, direct) in &draft.direct {
                if !direct.is_async
                    && !direct.is_value
                    && !could_pass.contains(function)
                    && let Some(name) = method_name(collector.nodes, *function)
                {
                    found.others.insert(name);
                }
            }
        }
        found
    }

    fn contains(&self, draft: &Draft<'_, '_>, place: usize, function: NodeId) -> bool {
        let Some(direct) = draft.direct.get(&function) else {
            return false;
        };
        let is_plain = !direct.is_async && !direct.is_callback();
        if !is_plain || direct.can_complete || direct.return_statements.len() != 1 {
            return false;
        }
        if direct.is_value {
            // That depends on the others of its kind.
            return true;
        }
        if direct.symbol.is_some() {
            return self.functions.contains(&(place, function));
        }
        method_name(draft.collector.nodes, function)
            .is_some_and(|it| self.methods.contains(&it) && !self.others.contains(&it))
    }
}

/// The name of a method that isn't private and is no getter, setter or constructor.
fn method_name(nodes: &AstNodes<'_>, function: NodeId) -> Option<String> {
    let (key, is_method) = match nodes.parent_kind(function) {
        AstKind::MethodDefinition(it) => (&it.key, it.kind.is_method() && !it.r#static),
        AstKind::ObjectMethodProperty(it) => {
            (&it.key, it.kind == oxc_ast::ast::ObjectMethodKind::Method)
        }
        AstKind::ObjectProperty(it) => (&it.key, true),
        _ => return None,
    };
    let name = key.static_name().filter(|_| is_method)?;
    name.as_str().map(str::to_owned)
}

/// Finds the calls that call functions directly. Notes what those pass.
fn call_directly(drafts: &mut [Draft<'_, '_>]) {
    let by_symbol: Vec<FxHashMap<SymbolId, (NodeId, Counts)>> = drafts
        .iter()
        .map(|draft| {
            let functions = draft.direct.iter();
            functions
                .filter_map(|(function, it)| {
                    Some((it.symbol?, (*function, (it.count(), it.rest()))))
                })
                .collect()
        })
        .collect();
    // The variables of functions whose objects other modules use.
    let mut used: Vec<FxHashSet<SymbolId>> = Vec::new();
    used.extend(drafts.iter().map(|draft| draft.links.opaque.clone()));
    for draft in drafts.iter_mut() {
        let mut calls: FxHashMap<SymbolId, usize> = FxHashMap::default();
        for call in &draft.collector.calls {
            let Callee::Variable(local) = call.callee else {
                continue;
            };
            if let Some(&(module, symbol)) = draft.links.imports.get(&local)
                && let Some(&(function, count)) = by_symbol[module].get(&symbol)
                && call.fits(count)
            {
                draft.imported_calls.insert(call.node, (module, function));
                *calls.entry(local).or_default() += 1;
            }
        }
        for (local, &(module, symbol)) in &draft.links.imports {
            if draft.uses.get(local) != calls.get(local) {
                used[module].insert(symbol);
            }
        }
    }
    for ((draft, by_symbol), used) in drafts.iter_mut().zip(by_symbol).zip(used) {
        let mut calls_of: FxHashMap<NodeId, Vec<NodeId>> = FxHashMap::default();
        for call in &draft.collector.calls {
            let (direct, known) = (&draft.direct, &draft.known);
            let callee = match call.callee {
                Callee::Variable(symbol) => by_symbol.get(&symbol).map(|(function, _)| *function),
                Callee::Member(member) => known
                    .function(member)
                    .filter(|function| direct.get(function).is_some_and(Direct::is_method))
                    .filter(|function| !draft.collector.only_for_structs.contains(function)),
                Callee::New => known
                    .constructed(call.node)
                    .and_then(|class| draft.collector.constructors.get(&class).copied())
                    .filter(|function| direct.contains_key(function)),
            };
            let fits = |function: &Direct| match call.callee {
                Callee::Variable(_) => call.fits((function.count(), function.rest())),
                _ => call.arguments.is_some_and(|count| function.takes(count)),
            };
            if let Some(callee) = callee
                && fits(&direct[&callee])
            {
                calls_of.entry(callee).or_default().push(call.node);
            }
        }
        for (function, direct) in &mut draft.direct {
            let Some(symbol) = direct.symbol else {
                continue;
            };
            let calls = calls_of.get(function).map_or(&[][..], Vec::as_slice);
            direct.needs_object = used.contains(&symbol)
                || draft.uses.get(&symbol).copied().unwrap_or(0) != calls.len();
            if !direct.needs_object {
                direct.note_arguments(&mut draft.collector.assigned, calls);
            }
        }
        let calls = calls_of.into_iter();
        let calls =
            calls.flat_map(|(function, calls)| calls.into_iter().map(move |call| (call, function)));
        draft.direct_calls = calls.collect();
    }
}

/// Whether running a top-level statement calls nothing, not even implicitly.
fn is_quiet(scoping: &Scoping, statement: &Statement<'_>) -> bool {
    let is_class = |expression: &Expression<'_>| {
        matches!(expression, Expression::Identifier(id)
        if id.reference_id.get().is_some_and(|reference| {
            let symbol = scoping.get_reference(reference).symbol_id();
            symbol.is_some_and(|symbol| {
                scoping.symbol_flags(symbol).is_class() && !scoping.symbol_is_mutated(symbol)
            })
        }))
    };
    let is_quiet_class = |class: &Class<'_>| {
        !is_decorated(class)
            && class
                .heritage
                .as_ref()
                .is_none_or(|it| is_class(&it.expression))
            && class.body.body.iter().all(|element| match element {
                ClassElement::MethodDefinition(it) => !it.key.is_computed(),
                ClassElement::PropertyDefinition(it) => {
                    let value = it.value.as_ref().filter(|_| it.r#static);
                    !it.key.is_computed() && value.is_none_or(|it| is_quiet_value(scoping, it))
                }
                ClassElement::TSIndexSignature(_) => true,
                ClassElement::StaticBlock(_) | ClassElement::AccessorProperty(_) => false,
            })
    };
    let is_quiet_variable = |it: &oxc_ast::ast::VariableDeclaration<'_>| {
        !it.kind.is_using()
            && it.declarations.iter().all(|it| {
                matches!(it.id, BindingPattern::BindingIdentifier(_))
                    && it
                        .init
                        .as_ref()
                        .is_none_or(|init| is_quiet_value(scoping, init))
            })
    };
    match statement {
        Statement::EmptyStatement(_) | Statement::FunctionDeclaration(_) => true,
        Statement::ClassDeclaration(it) => is_quiet_class(it),
        Statement::VariableDeclaration(it) => is_quiet_variable(it),
        Statement::ExportDeclaration(it) => match &it.declaration {
            oxc_ast::ast::Declaration::FunctionDeclaration(_) => true,
            oxc_ast::ast::Declaration::ClassDeclaration(it) => is_quiet_class(it),
            oxc_ast::ast::Declaration::VariableDeclaration(it) => is_quiet_variable(it),
            _ => false,
        },
        Statement::ExpressionStatement(it) => is_quiet_namespace(scoping, &it.expression),
        _ => false,
    }
}

/// Whether evaluating an expression runs no code of the program, and can't throw.
fn is_quiet_value(scoping: &Scoping, it: &Expression<'_>) -> bool {
    match it {
        Expression::ObjectExpression(it) => it.properties.iter().all(|property| {
            matches!(property, ObjectPropertyKind::ObjectProperty(it)
                if !it.key.is_computed() && is_quiet_value(scoping, &it.value))
        }),
        Expression::ArrayExpression(it) => it.elements.iter().all(|element| {
            let value = element.as_expression();
            value.is_some_and(|it| is_quiet_value(scoping, it))
        }),
        Expression::Identifier(it) => {
            let symbol = it.reference_id.get();
            let symbol = symbol.and_then(|it| scoping.get_reference(it).symbol_id());
            symbol.is_some_and(|it| scoping.symbol_flags(it).is_function())
        }
        it => it.is_literal() || it.is_function(),
    }
}

/// Whether this is what TypeScript makes of a namespace that has nothing but functions:
/// `(function(N) { function f() { … } N.f = f; })(N || (N = {}))`.
fn is_quiet_namespace(scoping: &Scoping, it: &Expression<'_>) -> bool {
    let Expression::CallExpression(call) = it else {
        return false;
    };
    let Expression::FunctionExpression(function) = call.callee.get_inner_expression() else {
        return false;
    };
    let [BindingPattern::BindingIdentifier(parameter)] = &function
        .params
        .items
        .iter()
        .map(|it| &it.pattern)
        .collect::<Vec<_>>()[..]
    else {
        return false;
    };
    let [Argument::LogicalExpression(argument)] = &call.arguments[..] else {
        return false;
    };
    let Expression::AssignmentExpression(new) = argument.right.get_inner_expression() else {
        return false;
    };
    // An object that this makes has no setters.
    let is_new = argument.operator == LogicalOperator::Or
        && matches!(&argument.left, Expression::Identifier(id)
        if id.reference_id.get().is_some_and(|it| {
            let symbol = scoping.get_reference(it).symbol_id();
            symbol.is_some_and(|it| {
                let flags = scoping.symbol_flags(it);
                !flags.is_class() && !flags.is_function()
            })
        }))
        && matches!(new.left, AssignmentTarget::AssignmentTargetIdentifier(_))
        && matches!(&new.right, Expression::ObjectExpression(it) if it.properties.is_empty());
    let is_export = |it: &Statement<'_>| {
        let Statement::ExpressionStatement(it) = it else {
            return matches!(it, Statement::FunctionDeclaration(_));
        };
        matches!(&it.expression, Expression::AssignmentExpression(it)
            if it.operator.is_assign()
                && is_quiet_value(scoping, &it.right)
                && matches!(&it.left, AssignmentTarget::StaticMemberExpression(member)
                    if matches!(&member.object, Expression::Identifier(id)
                        if id.name == parameter.name)))
    };
    let body = function.body.as_ref();
    is_new
        && !function.r#async
        && !function.generator
        && body.is_some_and(|body| body.statements.iter().all(is_export))
}

/// The parameters of a function whose parameters are all just names.
fn plain_parameters(params: &FormalParameters<'_>) -> Option<Vec<SymbolId>> {
    if params.rest.is_some() {
        return None;
    }
    plain_items(params)
}

/// The same without looking at a rest parameter.
fn plain_items(params: &FormalParameters<'_>) -> Option<Vec<SymbolId>> {
    let mut found = Vec::with_capacity(params.items.len());
    for item in &params.items {
        let BindingPattern::BindingIdentifier(id) = &item.pattern else {
            return None;
        };
        let symbol = id.symbol_id.get()?;
        // Sloppy code can have two with the same name.
        if item.initializer.is_some() || found.contains(&symbol) {
            return None;
        }
        found.push(symbol);
    }
    Some(found)
}

/// Whether statements never complete normally. False where that isn't obvious.
fn always_leaves(statements: &[Statement<'_>]) -> bool {
    statements.last().is_some_and(|statement| match statement {
        Statement::ReturnStatement(_) | Statement::ThrowStatement(_) => true,
        Statement::BlockStatement(it) => always_leaves(&it.body),
        Statement::IfStatement(it) => it.alternate.as_ref().is_some_and(|alternate| {
            always_leaves(std::slice::from_ref(&it.consequent))
                && always_leaves(std::slice::from_ref(alternate))
        }),
        _ => crate::tail_calls::is_loop(statement),
    })
}

impl Direct {
    /// Whether it is a method or constructor, which takes the value of `this` first.
    pub fn is_method(&self) -> bool {
        self.symbol.is_none() && self.callback.is_none() && !self.is_value
    }

    /// Whether it is a value without an object.
    pub fn is_value(&self) -> bool {
        self.is_value
    }

    /// The constant that holds it, if code has a binding for that.
    pub fn constant(&self) -> Option<SymbolId> {
        self.symbol
            .filter(|_| self.is_constant && (self.needs_object || self.is_called_early))
    }

    /// The type of what the Rust function returns.
    pub fn result(&self) -> Type {
        match (self.range, self.returns) {
            (Some(_), Type::Number) => Type::Integer,
            (Some(_), Type::OptionalNumber) => Type::OptionalInteger,
            _ if self.is_tag => tag_type(self.returns),
            _ => self.returns,
        }
    }

    /// Whether the Rust function has a variable for what it returns, which code that is in a
    /// closure sets before the function leaves it.
    pub fn keeps_result(&self) -> bool {
        !self.is_callback() && !self.is_value() && !self.is_generator()
    }

    /// What its caller does with what it returns.
    pub fn results(&self) -> Results {
        let results = self.callback.and_then(|(method, _)| method.callback());
        results.map_or(Results::Value, |(_, results)| results)
    }

    /// Whether it is the function of a `new Promise(…)` and becomes a Rust closure there.
    fn is_executor(&self) -> bool {
        matches!(self.callback, Some((ListMethod::Settle, _)))
    }

    /// Whether it is a closure, which has no name.
    pub fn is_callback(&self) -> bool {
        self.callback.is_some()
    }

    /// Whether it is a closure that is done before the code around it goes on.
    pub fn is_inlined(&self) -> bool {
        self.is_callback() && !self.is_async
    }

    /// Whether it is an async function. What it returns is then what its promise is for.
    pub fn is_async(&self) -> bool {
        self.is_async && !self.is_generator
    }

    /// The call whose promise it returns as a `js::Task`, without being async.
    pub fn passes(&self) -> Option<NodeId> {
        self.passes
    }

    /// The call of a function that isn't known whose value it returns, if it is a value itself.
    pub fn forwards(&self) -> Option<NodeId> {
        self.forwards
    }

    /// Whether what a call gives is a promise for what it returns.
    pub fn gives_promise(&self) -> bool {
        self.is_async() || self.passes.is_some()
    }

    pub fn is_generator(&self) -> bool {
        self.is_generator
    }

    /// What it yields, if that is an instance. No call of it needs an object then.
    pub fn yields(&self) -> Option<Type> {
        self.yields
    }

    /// Whether it is an async generator.
    pub fn is_async_generator(&self) -> bool {
        self.is_async && self.is_generator
    }

    /// Whether its code can suspend, and another function starts it.
    pub fn is_coroutine(&self) -> bool {
        self.is_async || self.is_generator
    }

    /// The class of a method.
    pub fn class_name(&self) -> &str {
        self.name.split(' ').next().unwrap_or_default()
    }

    /// The symbol that names a method, as errors show it.
    pub fn symbol_name(&self) -> &'static str {
        let name = self.name.split_once(' ').map_or("", |(_, name)| name);
        structs::symbol_in_errors(name)
    }

    /// The variables of its parameters.
    pub fn parameters(&self) -> &[SymbolId] {
        &self.parameters
    }

    /// How many parameters it has.
    pub fn count(&self) -> usize {
        self.parameters.len()
    }

    /// Whether a call can pass it that many arguments directly.
    pub fn takes(&self, count: usize) -> bool {
        self.rest.is_some() || count <= self.count()
    }

    /// The index of its rest parameter, if it has one.
    pub fn rest(&self) -> Option<usize> {
        self.rest.map(|_| self.parameters.len() - 1)
    }

    /// The list that each call makes for its rest parameter.
    pub fn made_rest(&self) -> Option<Rest> {
        self.rest
    }

    /// Notes that its parameters only start with what direct calls pass, of which `calls` are
    /// those in the same module.
    fn note_arguments(&self, assigned: &mut FxHashMap<SymbolId, Vec<Assigned>>, calls: &[NodeId]) {
        self.note_first(assigned, |index| Assigned::Arguments(index, calls.to_vec()));
    }

    fn note_first(
        &self,
        assigned: &mut FxHashMap<SymbolId, Vec<Assigned>>,
        how: impl Fn(usize) -> Assigned,
    ) {
        for (index, parameter) in self.parameters.iter().enumerate() {
            if self.rest() == Some(index) {
                continue;
            }
            // What a parameter starts with is noted before what is assigned to it.
            if let Some(first) = assigned.get_mut(parameter).and_then(|all| all.first_mut()) {
                *first = how(index);
            }
        }
    }
}

/// The type of a variable that the program declares to be a primitive value or `undefined`, a typed
/// array, or an instance of one of the language's classes.
fn declared_type(scoping: &Scoping, symbol: SymbolId) -> Option<Type> {
    if let Some(elements) = declared_elements(scoping.symbol_name(symbol)) {
        return Some(Type::Numbers(elements));
    }
    if let Some(class) = declared_built_in(scoping.symbol_name(symbol)) {
        return Some(Type::BuiltIn(class));
    }
    declared_primitive(scoping.symbol_name(symbol)).map(optional)
}

/// The type of a primitive value or `undefined`.
pub fn optional(it: Primitive) -> Type {
    match it {
        Primitive::Number => Type::OptionalNumber,
        Primitive::Boolean => Type::OptionalBoolean,
        Primitive::String => Type::OptionalString,
    }
}

/// Makes the type of what is kept as any value that of any value, and returns it.
fn take_kept(ty: &mut Type) -> Option<Type> {
    let is_kept = matches!(ty, Type::Numbers(_) | Type::BuiltIn(BuiltInClass::DataView));
    is_kept.then(|| std::mem::replace(ty, Type::Any))
}

/// Finds the variables, results and fields that only ever hold Numbers, or only Booleans.
fn infer_types(analyses: &mut [Analysis], structs: Vec<Struct>, parts: &[Parts<'_, '_>]) {
    let settle = |ty: &mut Type| {
        if matches!(ty, Type::Unknown | Type::Undefined) {
            *ty = Type::Any;
        }
    };
    let mut structs = Rc::new(structs);
    let mut passed: Vec<FxHashMap<SymbolId, Type>> = Vec::new();
    passed.resize_with(analyses.len(), FxHashMap::default);
    loop {
        let mut has_changed = false;
        for place in 0..analyses.len() {
            has_changed |= update_results(analyses, place);
            let (analysis, parts) = (&mut analyses[place], &parts[place]);
            std::mem::swap(&mut structs, &mut analysis.structs.all);
            has_changed |= analysis.infer(parts, &passed[place]);
            let analysis = &analyses[place];
            let Collector { scoping, nodes, .. } = &parts.collector;
            let dispatches = analysis.dispatches.iter();
            let dispatches =
                dispatches.flat_map(|(call, all)| all.iter().map(move |(_, it)| (call, it)));
            for (call, it) in analysis.imported_calls.iter().chain(dispatches) {
                let parameters = &analyses[it.module].direct[&it.function].parameters;
                for (index, parameter) in parameters.iter().enumerate() {
                    let ty = analysis.type_of_argument(scoping, nodes, *call, index);
                    let current = passed[it.module].entry(*parameter).or_insert(Type::Unknown);
                    let joined = current.join(ty);
                    has_changed |= joined != *current;
                    *current = joined;
                }
            }
            std::mem::swap(&mut structs, &mut analyses[place].structs.all);
        }
        if !has_changed {
            break;
        }
    }
    let all = Rc::make_mut(&mut structs);
    for structure in all.iter_mut() {
        let is_known = structure.form == Form::Object
            && !structure.is_opened
            && !structure.is_adopting
            && structure.json_call.is_none();
        for field in &mut structure.fields {
            // Like an option that no call gives. Any type that has `undefined` is right, and that of
            // a Number is the smallest.
            if is_known && matches!(field.ty, Type::Unknown | Type::Undefined) {
                field.ty = Type::OptionalNumber;
            }
            field.kept = take_kept(&mut field.ty);
            settle(&mut field.ty);
        }
    }
    structs::find_cycles(all);
    for (analysis, parts) in analyses.iter_mut().zip(parts) {
        for function in analysis.direct.values_mut() {
            take_kept(&mut function.returns);
            settle(&mut function.returns);
        }
        for variable in analysis.variables.values_mut() {
            variable.kept = take_kept(&mut variable.ty);
            // Bindings and statics hold any value.
            if matches!(variable.ty, Type::BuiltIn(_)) && !variable.is_held() {
                variable.kept = Some(std::mem::replace(&mut variable.ty, Type::Any));
            }
        }
        for symbol in &parts.candidates {
            if let Some(variable) = analysis.variables.get_mut(symbol) {
                settle(&mut variable.ty);
            }
        }
        analysis.structs.all = Rc::clone(&structs);
    }
    for place in 0..analyses.len() {
        update_results(analyses, place);
    }
}

/// Gives a module the types of what functions of others return, and returns whether they were
/// different.
fn update_results(analyses: &mut [Analysis], place: usize) -> bool {
    let mut has_changed = false;
    let mut calls = std::mem::take(&mut analyses[place].imported_calls);
    let mut dispatches = std::mem::take(&mut analyses[place].dispatches);
    let targets = dispatches.values_mut().flatten().map(|(_, it)| it);
    for it in calls.values_mut().chain(targets) {
        let function = &analyses[it.module].direct[&it.function];
        let returns = function.returns;
        it.is_async = function.gives_promise();
        has_changed |= it.returns != returns;
        it.returns = returns;
    }
    analyses[place].imported_calls = calls;
    analyses[place].dispatches = dispatches;
    has_changed
}

impl Analysis {
    /// Where the function is that a call or `new` in this module, the one at `place`, calls
    /// directly.
    pub fn called(&self, place: usize, call: NodeId) -> Option<FunctionPlace> {
        if let Some(function) = self.direct_calls.get(&call) {
            return Some((place, *function));
        }
        let imported = self.imported_calls.get(&call)?;
        Some((imported.module, imported.function))
    }

    /// The calls and `new`s that call functions directly, in the module at `place`, and these.
    pub fn calls(&self, place: usize) -> impl Iterator<Item = (NodeId, FunctionPlace)> {
        let own = self.direct_calls.iter();
        let imported = self.imported_calls.iter();
        own.map(move |(call, it)| (*call, (place, *it)))
            .chain(imported.map(|(call, it)| (*call, (it.module, it.function))))
    }

    /// The function that `call` can call directly.
    pub fn direct_call(&self, call: &CallExpression<'_>) -> Option<(NodeId, &Direct)> {
        let function = self.direct_calls.get(&call.node_id.get())?;
        Some((*function, self.direct.get(function)?))
    }

    /// The constructor that `new` can call directly.
    pub fn direct_new(&self, new: &NewExpression<'_>) -> Option<(NodeId, &Direct)> {
        let function = self.direct_calls.get(&new.node_id.get())?;
        Some((*function, self.direct.get(function)?))
    }

    /// Whether a function's variable has to hold its object.
    pub fn needs_object(&self, symbol: SymbolId) -> bool {
        self.direct
            .values()
            .find(|function| !function.is_callback() && function.symbol == Some(symbol))
            .is_none_or(|function| function.needs_object)
    }

    /// Whether a variable only holds a function that needs no object, but other modules could call
    /// it before the variable has its value.
    pub fn is_called_early(&self, symbol: SymbolId) -> bool {
        self.direct
            .values()
            .any(|function| function.constant() == Some(symbol) && !function.needs_object)
    }

    /// The type of the parameter at `index` of a function.
    pub fn parameter(&self, function: &Direct, index: usize) -> (SymbolId, Type) {
        let symbol = function.parameters[index];
        (symbol, self.variables[&symbol].stored())
    }

    /// The variable that an expression reads, if that is one of [`slices`](Self::slices).
    pub fn slice(&self, scoping: &Scoping, expression: &Expression<'_>) -> Option<SymbolId> {
        let Expression::Identifier(id) = expression else {
            return None;
        };
        let reference = scoping.get_reference(id.reference_id.get()?);
        reference
            .symbol_id()
            .filter(|symbol| self.slices.contains(symbol))
    }

    /// Turns `const`s with numeric values into Rust constants.
    fn find_constants(&mut self, collector: &Collector<'_, '_>, exported: &FxHashSet<SymbolId>) {
        let Collector {
            scoping,
            nodes,
            assigned,
            ..
        } = collector;
        // Functions that are only called are outside the function around them in Rust, so they are
        // passed its constants.
        let mut is_passed: FxHashSet<SymbolId> = FxHashSet::default();
        for reference in &collector.references {
            let Some(variable) = self.variables.get(&reference.symbol) else {
                continue;
            };
            let mut frame = home(&collector.frames, reference.frame);
            while frame != variable.frame && variable.frame != PROGRAM {
                if collector.frames[frame.0].is_called {
                    is_passed.insert(reference.symbol);
                }
                let Some(parent) = parent(&collector.frames, frame) else {
                    break;
                };
                frame = parent;
            }
        }
        loop {
            let mut found = Vec::new();
            for (symbol, assignments) in assigned {
                let Some(variable) = self.variables.get(symbol) else {
                    continue;
                };
                let [Assigned::Declarator(node)] = &**assignments else {
                    continue;
                };
                if variable.is_checked
                    || variable.storage == Storage::Constant
                    || is_passed.contains(symbol)
                    || exported.contains(symbol)
                    || !scoping
                        .symbol_flags(*symbol)
                        .intersects(SymbolFlags::ConstVariable)
                {
                    continue;
                }
                // `using` still has to look for the value's method.
                let is_const = matches!(nodes.parent_kind(*node), AstKind::VariableDeclaration(it)
                    if it.kind == VariableDeclarationKind::Const);
                if is_const
                    && let AstKind::VariableDeclarator(declarator) = nodes.kind(*node)
                    && let Some(init) = &declarator.init
                    && let Some(ty) = self.constant_type(scoping, init)
                {
                    found.push((*symbol, ty));
                }
            }
            if found.is_empty() {
                return;
            }
            for (symbol, ty) in found {
                if let Some(variable) = self.variables.get_mut(&symbol) {
                    variable.storage = Storage::Constant;
                    variable.ty = ty;
                }
            }
        }
    }

    /// The type of an expression Rust can evaluate at compile time.
    fn constant_type(&self, scoping: &Scoping, expression: &Expression<'_>) -> Option<Type> {
        match expression {
            Expression::NumericLiteral(_) => Some(Type::Number),
            Expression::BooleanLiteral(_) => Some(Type::Boolean),
            Expression::UnaryExpression(unary)
                if unary.operator == UnaryOperator::UnaryNegation =>
            {
                self.constant_type(scoping, &unary.argument)
                    .filter(|ty| *ty == Type::Number)
            }
            Expression::BinaryExpression(binary)
                if matches!(
                    binary.operator,
                    BinaryOperator::Addition
                        | BinaryOperator::Subtraction
                        | BinaryOperator::Multiplication
                        | BinaryOperator::Division
                        | BinaryOperator::Remainder
                ) =>
            {
                let left = self.constant_type(scoping, &binary.left)?;
                let right = self.constant_type(scoping, &binary.right)?;
                (left == Type::Number && right == Type::Number).then_some(Type::Number)
            }
            Expression::Identifier(id) => {
                let symbol = scoping.get_reference(id.reference_id.get()?).symbol_id()?;
                let variable = self.variables.get(&symbol)?;
                (variable.storage == Storage::Constant).then_some(variable.ty)
            }
            _ => None,
        }
    }

    /// Finds the stack variables whose types are inferred from what they are given, and gives
    /// them those that are known. `passed` are the variables that calls pass on.
    fn untyped(&mut self, collector: &Collector<'_, '_>, passed: &[Reference]) -> Vec<SymbolId> {
        let Collector {
            scoping,
            nodes,
            assigned,
            references,
            parameters,
            ..
        } = collector;
        // These are changed without an assignment to them.
        let frames = collector.frames.iter();
        let mapped: FxHashSet<SymbolId> = frames
            .flat_map(|frame| frame.mapped.iter().copied().flatten())
            .collect();
        let mut candidates: Vec<SymbolId> = assigned
            .iter()
            .filter(|(symbol, assignments)| {
                self.variables.get(*symbol).is_some_and(|variable| {
                    let can_be_typed = match variable.storage {
                        Storage::Local | Storage::Cell | Storage::Fixed => true,
                        Storage::Shared | Storage::Static | Storage::StaticCell => {
                            !variable.is_checked
                                && !parameters.contains(*symbol)
                                && !mapped.contains(*symbol)
                        }
                        Storage::Constant => false,
                    };
                    can_be_typed && variable.ty.structure().is_none()
                }) && (self.known.symbol(**symbol) != Type::Any
                    || declared_type(scoping, **symbol).is_some()
                    || !assignments
                        .iter()
                        .any(|how| matches!(how, Assigned::Anything)))
                    && (parameters.contains(*symbol)
                        || is_always_initialised(**symbol, scoping, nodes, assignments))
            })
            .map(|(symbol, _)| *symbol)
            .collect();
        for reference in references.iter().chain(passed) {
            if self
                .variables
                .get(&reference.symbol)
                .is_some_and(|variable| {
                    let is_same = home(&collector.frames, reference.frame) == variable.frame;
                    variable.is_read_early || is_same && reference.ordinal < variable.declared
                })
            {
                candidates.retain(|symbol| *symbol != reference.symbol);
            }
        }
        candidates.sort_unstable();
        for symbol in &candidates {
            if let Some(variable) = self.variables.get_mut(symbol) {
                variable.is_set_first = variable.storage == Storage::Local
                    && assigned[symbol]
                        .iter()
                        .any(|how| matches!(how, Assigned::Undefined))
                    && set_first::is_set_first(*symbol, scoping, nodes);
                variable.ty = match self.known.symbol(*symbol) {
                    Type::Any => Type::Unknown,
                    // Perhaps it never is `undefined`.
                    ty if ty.is_optional() => Type::Unknown,
                    ty => ty,
                };
            }
        }
        candidates.retain(|symbol| self.variables[symbol].ty == Type::Unknown);
        candidates
    }

    /// Infers types from what is known so far, and returns whether that found out more.
    /// `passed` are the types of what other modules pass to parameters.
    fn infer(&mut self, parts: &Parts<'_, '_>, passed: &FxHashMap<SymbolId, Type>) -> bool {
        let Collector {
            scoping,
            nodes,
            assigned,
            ..
        } = &parts.collector;
        let mut has_changed = false;
        loop {
            let mut changed = false;
            for symbol in &parts.candidates {
                let Variable {
                    ty: current,
                    is_set_first,
                    ..
                } = self.variables[symbol];
                let passed = passed.get(symbol).copied().unwrap_or(Type::Unknown);
                let start = current.join(passed);
                let ty = assigned[symbol].iter().fold(start, |ty, how| {
                    ty.join(match how {
                        Assigned::Arguments(index, calls) => {
                            calls.iter().fold(Type::Unknown, |ty, call| {
                                ty.join(self.type_of_argument(scoping, nodes, *call, *index))
                            })
                        }
                        Assigned::Callback(index, function) => {
                            self.type_of_given(nodes, *function, *index)
                        }
                        Assigned::Passed(index, function) => self.type_of_passed(*function, *index),
                        Assigned::Declarator(node) => match nodes.kind(*node) {
                            AstKind::VariableDeclarator(declarator) => declarator
                                .init
                                .as_ref()
                                .map_or(Type::Any, |init| self.type_of(scoping, init)),
                            _ => Type::Any,
                        },
                        Assigned::Assignment(node) => match nodes.kind(*node) {
                            AstKind::AssignmentExpression(assignment) => {
                                self.type_of_assignment(scoping, assignment)
                            }
                            _ => Type::Any,
                        },
                        Assigned::Property(node) => match nodes.kind(*node) {
                            AstKind::VariableDeclarator(declarator) => {
                                self.type_of_taken(scoping, declarator, *symbol)
                            }
                            _ => Type::Any,
                        },
                        Assigned::Update(_)
                            if matches!(
                                current,
                                Type::Number | Type::BigInt(_) | Type::Unknown
                            ) =>
                        {
                            current
                        }
                        Assigned::Element(node) => match nodes.kind(*node) {
                            // Only of async generators, which `structs` knows.
                            AstKind::ForOfStatement(of) if of.r#await => Type::Any,
                            AstKind::ForOfStatement(of) if self.numbered_loop(of).is_some() => {
                                Type::Number
                            }
                            AstKind::ForOfStatement(of) => match self.type_of_items(&of.right) {
                                Some(ty) => ty,
                                None if self.iterates_text(scoping, of) => Type::String,
                                None if self.type_of(scoping, &of.right) == Type::Unknown => {
                                    Type::Unknown
                                }
                                None => Type::Any,
                            },
                            _ => Type::Any,
                        },
                        Assigned::Entry(node, is_key) => match nodes.kind(*node) {
                            AstKind::ForOfStatement(of)
                                if let Some((_, element, ..)) = self.numbered_loop(of) =>
                            {
                                if *is_key {
                                    Type::Number
                                } else {
                                    element.plain()
                                }
                            }
                            AstKind::ForOfStatement(of)
                                if let Some((_, _, Items::Entries)) = self.iterated(&of.right) =>
                            {
                                self.type_of_entry(&of.right, *is_key)
                            }
                            AstKind::ForOfStatement(of) => {
                                self.type_of_pair(&of.right, *is_key).unwrap_or(Type::Any)
                            }
                            _ => Type::Any,
                        },
                        Assigned::Undefined if is_set_first => Type::Unknown,
                        Assigned::Undefined => Type::Undefined,
                        Assigned::Name => Type::String,
                        Assigned::Update(_) | Assigned::Anything => Type::Any,
                    })
                });
                let ty = match ty {
                    Type::Any if self.known.symbol(*symbol) != Type::Any => {
                        self.known.symbol(*symbol)
                    }
                    // Any other part of a union throws.
                    Type::Any | Type::Mixed(_) => declared_type(scoping, *symbol).unwrap_or(ty),
                    // Of others, Rust has no value to start with.
                    ty if is_set_first && !ty.has_blank() => ty.join(Type::Undefined),
                    ty => ty,
                };
                if ty != current {
                    changed = true;
                    if let Some(variable) = self.variables.get_mut(symbol) {
                        variable.ty = ty;
                    }
                }
            }
            let results: Vec<(NodeId, Type)> = self
                .direct
                .iter()
                .filter(|(_, function)| {
                    function.returns != Type::Any && function.returns.structure().is_none()
                })
                .map(|(id, function)| {
                    let value = |it: &Expression<'_>| {
                        let ty = self.type_of(scoping, it);
                        // An async function waits for a promise that it returns.
                        let promised = self.promised(ty).filter(|_| function.is_async);
                        promised.unwrap_or(ty)
                    };
                    let ty = |node: &NodeId| match nodes.kind(*node) {
                        AstKind::ReturnStatement(statement) => {
                            statement.argument.as_ref().map_or(Type::Undefined, value)
                        }
                        AstKind::ArrowFunctionExpression(it) => {
                            it.body.as_expression().map_or(Type::Any, value)
                        }
                        _ => Type::Any,
                    };
                    let returns = function.return_statements.iter().map(ty);
                    let first = self.type_of_first(scoping, nodes, function);
                    let ty = returns.fold(function.returns.join(first), Type::join);
                    let ty = match function.declared {
                        Some(DeclaredResult::Primitive(declared)) if ty == Type::Any => {
                            optional(declared)
                        }
                        _ => ty.unless_found(),
                    };
                    (*id, ty)
                })
                .collect();
            for (id, ty) in results {
                if let Some(function) = self.direct.get_mut(&id)
                    && function.returns != ty
                {
                    function.returns = ty;
                    changed = true;
                }
            }
            for &(of, field, value) in &parts.field_values {
                let current = self.structs.all[of.0].fields[field].ty;
                // Finding the structs found that of elements.
                if self.structs.all[of.0].form == Form::List
                    || current == Type::Any
                    || current.structure().is_some()
                {
                    continue;
                }
                let ty = current.join(match value {
                    structs::Assigned::Value(it) => self.type_of(scoping, it),
                    structs::Assigned::Compound(it) => {
                        // Read before it is assigned.
                        let right = self.type_of(scoping, &it.right);
                        it.operator
                            .to_binary_operator()
                            .map_or(Type::Any, |operator| binary_type(operator, current, right))
                    }
                    structs::Assigned::Update(_) => match current {
                        Type::Number | Type::BigInt(_) | Type::Unknown => current,
                        // `undefined` becomes `NaN`.
                        Type::Undefined | Type::OptionalNumber => Type::OptionalNumber,
                        _ => Type::Any,
                    },
                    structs::Assigned::Property(object, name) => self
                        .struct_field(object, name)
                        .map_or(Type::Any, |(_, field)| field.ty),
                    structs::Assigned::Known(ty) => ty,
                    structs::Assigned::Result(function) => self
                        .direct
                        .get(&function)
                        .map_or(Type::Any, |it| it.returns),
                    structs::Assigned::Field(of, index) => self.structs.all[of.0].fields[index].ty,
                    structs::Assigned::Undefined => Type::Undefined,
                });
                let ty = ty.unless_found();
                let declared = self.structs.all[of.0].fields[field].declared;
                let ty = match declared {
                    Some(declared) if ty == Type::Any => optional(declared),
                    _ => ty,
                };
                if ty != current {
                    changed = true;
                    Rc::make_mut(&mut self.structs.all)[of.0].fields[field].ty = ty;
                }
            }
            if !changed {
                return has_changed;
            }
            has_changed = true;
        }
    }

    /// The elements of the list that calls a closure, the method, and what `reduce` starts with.
    fn callback<'n, 'a>(
        &self,
        nodes: &'n AstNodes<'a>,
        function: &Direct,
    ) -> Option<(ListMethod, Type, Option<&'n Expression<'a>>)> {
        let (method, call) = function.callback?;
        let AstKind::CallExpression(call) = nodes.kind(call) else {
            return None;
        };
        let Expression::StaticMemberExpression(member) = &call.callee else {
            return None;
        };
        let element = match self.list(&member.object) {
            Some((_, element)) => element.plain(),
            None => self.type_of_entry(&member.object, false),
        };
        Some((method, element, Callback::of(call)?.initial))
    }

    /// The list whose method calls a closure.
    fn list_of_callback(&self, nodes: &AstNodes<'_>, function: &Direct) -> Option<InstanceType> {
        let AstKind::CallExpression(call) = nodes.kind(function.callback?.1) else {
            return None;
        };
        let Expression::StaticMemberExpression(member) = &call.callee else {
            return None;
        };
        Some(self.list(&member.object)?.0)
    }

    /// The type of what a list's method passes to a parameter of a closure.
    fn type_of_given(&self, nodes: &AstNodes<'_>, function: NodeId, index: usize) -> Type {
        let function = &self.direct[&function];
        if let Some((ListMethod::Replace, call)) = function.callback
            && let AstKind::CallExpression(call) = nodes.kind(call)
        {
            return replacement(call).map_or(Type::Any, |(_, pattern)| {
                Groups::of(pattern).argument(index)
            });
        }
        let Some((method, element, _)) = self.callback(nodes, function) else {
            return Type::Any;
        };
        match (method, index) {
            (ListMethod::ForEach, 1) if let Some(key) = self.key_of_callback(nodes, function) => {
                key
            }
            (method, 0) if method.is_reduction() => function.returns,
            (method, _) if method.callback().is_some_and(|(most, _)| index == most) => self
                .list_of_callback(nodes, function)
                .map_or(Type::Any, Type::Instance),
            // They go through holes too.
            (method, 0) if method.visits_holes() && element.or_undefined() != Type::Any => {
                element.or_undefined()
            }
            (method, 1) if method.is_reduction() || method.is_sort() => element,
            (_, 0) => element,
            _ => Type::Number,
        }
    }

    /// The type of what calls pass to a parameter of a function that is a value.
    fn type_of_passed(&self, function: NodeId, index: usize) -> Type {
        let kind = self.structs.types.get(&function);
        kind.map_or(Type::Any, |kind| {
            let fields = &self.structs.all[kind.of.0].fields;
            fields[structs::parameter_field(index)].ty
        })
    }

    /// The type of what a call of a function without an object that is a value returns.
    pub fn called_value(&self, it: &CallExpression<'_>) -> Option<(InstanceType, Type)> {
        let kind = *self.structs.types.get(&it.callee.node_id())?;
        let function = &self.structs.all[kind.of.0];
        (function.form == Form::Function).then(|| (kind, function.fields[0].ty))
    }

    /// The function without an object that a call gives to a method of a list, unless it is written
    /// there.
    pub fn given_function<'e, 'a>(
        &self,
        it: &'e CallExpression<'a>,
    ) -> Option<(Callback<'e, 'a>, InstanceType)> {
        let callback = Callback::given(it)?;
        let kind = *self.structs.types.get(&callback.function.node_id())?;
        (self.structs.all[kind.of.0].form == Form::Function).then_some((callback, kind))
    }

    /// The type of the keys of the `Map` or `Set` whose `forEach` calls a closure.
    fn key_of_callback(&self, nodes: &AstNodes<'_>, function: &Direct) -> Option<Type> {
        let AstKind::CallExpression(call) = nodes.kind(function.callback?.1) else {
            return None;
        };
        let Expression::StaticMemberExpression(member) = &call.callee else {
            return None;
        };
        let (_, key, _) = self.collection(&member.object)?;
        Some(key.plain())
    }

    /// The type of what the first call of a closure for `reduce` is given as the last result.
    fn type_of_first(&self, scoping: &Scoping, nodes: &AstNodes<'_>, function: &Direct) -> Type {
        match self.callback(nodes, function) {
            Some((method, element, initial)) if method.is_reduction() => {
                initial.map_or(element, |it| self.type_of(scoping, it))
            }
            _ => Type::Unknown,
        }
    }

    /// The type of the argument at `index` of a call or `new`.
    fn type_of_argument(
        &self,
        scoping: &Scoping,
        nodes: &AstNodes<'_>,
        call: NodeId,
        index: usize,
    ) -> Type {
        let arguments = match nodes.kind(call) {
            AstKind::CallExpression(call) => &call.arguments[..],
            AstKind::NewExpression(new) => &new.arguments[..],
            // What a setter gets.
            AstKind::AssignmentExpression(it) if it.operator.is_logical() => {
                return self.type_of(scoping, &it.right);
            }
            AstKind::AssignmentExpression(it) => return self.type_of_assignment(scoping, it),
            AstKind::UpdateExpression(it) => {
                let target = it.argument.node_id();
                let before = self.type_of_getter(target);
                let before = before.unwrap_or_else(|| self.known.node(target));
                return numeric_type(before, before);
            }
            _ => &[],
        };
        if index >= arguments.len() && !arguments.iter().any(Argument::is_spread) {
            return Type::Undefined;
        }
        let argument = arguments.get(index).and_then(Argument::as_expression);
        argument.map_or(Type::Any, |it| self.type_of(scoping, it))
    }

    fn type_of_assignment(&self, scoping: &Scoping, it: &AssignmentExpression<'_>) -> Type {
        let right = self.type_of(scoping, &it.right);
        if it.operator == AssignmentOperator::Assign {
            return right;
        }
        let left = match &it.left {
            AssignmentTarget::AssignmentTargetIdentifier(id) => self.type_of_reference(scoping, id),
            AssignmentTarget::ComputedMemberExpression(it) => self.type_of_item(scoping, it),
            AssignmentTarget::StaticMemberExpression(it) => {
                self.type_of_named(it).unwrap_or(Type::Any)
            }
            _ => Type::Any,
        };
        let left = match left {
            Type::Any => {
                let node = it.left.node_id();
                let getter = self.type_of_getter(node);
                getter.unwrap_or_else(|| self.known.node(node))
            }
            ty => ty,
        };
        match it.operator.to_binary_operator() {
            Some(operator) => binary_type(operator, left, right),
            None => left.join(right),
        }
    }

    fn type_of_reference(&self, scoping: &Scoping, id: &IdentifierReference<'_>) -> Type {
        let symbol = id
            .reference_id
            .get()
            .and_then(|reference| scoping.get_reference(reference).symbol_id());
        match symbol {
            Some(symbol) => self
                .variables
                .get(&symbol)
                .map_or(Type::Any, |variable| variable.known()),
            None if matches!(&*id.name, "NaN" | "Infinity") => Type::Number,
            None if id.name == "undefined" => Type::Undefined,
            None => Type::Any,
        }
    }

    /// The type of an expression's value.
    pub fn type_of(&self, scoping: &Scoping, expression: &Expression<'_>) -> Type {
        if self.structs.types.is_boxed(expression.node_id()) {
            return Type::Any;
        }
        if let Some(ty) = self.structs.types.get(&expression.node_id()) {
            return Type::Instance(*ty);
        }
        if self.structs.faced.contains_key(&expression.node_id()) {
            return Type::Any;
        }
        if self.structs.class_names.contains_key(&expression.node_id()) {
            return Type::String;
        }
        if let Some(ty) = self.structs.mixed.get(&expression.node_id()) {
            return *ty;
        }
        match self.type_of_syntax(scoping, expression) {
            Type::Any => self.known.node(expression.node_id()),
            // The program may have found out that it isn't `undefined`.
            ty if ty.is_optional() && self.known.node(expression.node_id()) == ty.defined() => {
                ty.defined()
            }
            Type::BigInt(_) if self.has_ranges => self
                .bigint_range(scoping, expression)
                .map_or(Type::Any, |range| Type::BigInt(Width::of(range))),
            Type::OptionalBigInt(_) if self.has_ranges => self
                .bigint_range(scoping, expression)
                .map_or(Type::Any, |range| {
                    Type::OptionalBigInt(Width::of_optional(range))
                }),
            ty => ty,
        }
    }

    /// The type of what a call or getter gives that calls functions directly.
    pub fn type_of_called(&self, call: NodeId) -> Option<Type> {
        let (ty, is_async) = self.called_function(call)?;
        (!is_async).then_some(ty)
    }

    /// The call that an `await` is of, if that calls an async function directly.
    pub fn awaited_call<'e, 'a>(
        &self,
        it: &'e AwaitExpression<'a>,
    ) -> Option<&'e CallExpression<'a>> {
        let Expression::CallExpression(call) = it.argument.get_inner_expression() else {
            return None;
        };
        self.is_async_call(call.node_id.get()).then_some(call)
    }

    /// The call whose promise a constant holds without an object, if this reads such a constant.
    pub fn held_call(&self, scoping: &Scoping, it: &Expression<'_>) -> Option<NodeId> {
        let Expression::Identifier(id) = it.get_inner_expression() else {
            return None;
        };
        let symbol = scoping.get_reference(id.reference_id.get()?).symbol_id()?;
        self.held_by(symbol)
    }

    /// The same for the constant itself.
    pub fn held_by(&self, symbol: SymbolId) -> Option<NodeId> {
        let call = self.held.get(&symbol).copied();
        call.filter(|it| self.gives_task(*it))
    }

    /// The literal of an `await Promise.all([…])`, which stands for what that gives.
    pub fn awaited_all<'e, 'a>(
        &self,
        it: &'e AwaitExpression<'a>,
    ) -> Option<&'e ArrayExpression<'a>> {
        let is_known = self.together.contains(&it.node_id.get());
        let all = structs::awaited_all(it).filter(|_| is_known)?;
        Some(all.1)
    }

    /// The call of `map` in an `await Promise.all(list.map((it) => f(it)))`, which stands for what
    /// that gives.
    pub fn mapped_all<'e, 'a>(
        &self,
        it: &'e AwaitExpression<'a>,
    ) -> Option<&'e CallExpression<'a>> {
        let is_known = self.together.contains(&it.node_id.get());
        let all = structs::awaited_call(it).and_then(structs::MappedAll::of);
        all.filter(|_| is_known).map(|it| it.map)
    }

    /// The literal of a `Promise.all([…])` that an async function returns, which stands for what that
    /// gives.
    pub fn late_all<'e, 'a>(&self, it: &'e CallExpression<'a>) -> Option<&'e ArrayExpression<'a>> {
        let is_known = self.late.contains(&it.node_id.get());
        Some(structs::all_of(it).filter(|_| is_known)?.1)
    }

    /// The same for the call of `map` in a `Promise.all(list.map((it) => f(it)))`.
    pub fn late_mapped_all<'e, 'a>(
        &self,
        it: &'e CallExpression<'a>,
    ) -> Option<&'e CallExpression<'a>> {
        let is_known = self.late.contains(&it.node_id.get());
        let all = structs::MappedAll::of(it).filter(|_| is_known)?;
        Some(all.map)
    }

    /// Whether this is the function given to `map` in such an `await`.
    pub fn gives_tasks(&self, function: &Expression<'_>) -> bool {
        structs::Maker::of(function).is_some_and(|it| match it {
            structs::Maker::Call(it) => self.gives_task(it.node_id.get()),
            structs::Maker::Function(it) => self
                .direct
                .get(&it.node_id.get())
                .is_some_and(|it| it.is_async && it.is_callback()),
        })
    }

    /// Whether this is a call of an async function whose promise only such an `await` sees.
    pub fn is_joined(&self, call: NodeId) -> bool {
        let is_kept = self.together.contains(&call) && !self.dispatches.contains_key(&call);
        (is_kept || self.structs.forwarded.contains(&call)) && self.is_async_call(call)
            || self.structs.promises.contains_key(&call)
    }

    /// The same, unless the promise is a value of the program.
    pub fn gives_task(&self, call: NodeId) -> bool {
        self.is_joined(call) && !self.structs.promises.contains_key(&call)
    }

    /// Whether a call calls an async function directly.
    fn is_async_call(&self, call: NodeId) -> bool {
        self.called_function(call)
            .is_some_and(|(_, is_async)| is_async)
    }

    /// What the functions return that a call or getter calls directly, and whether they are async.
    fn called_function(&self, call: NodeId) -> Option<(Type, bool)> {
        if let Some(kind) = self.structs.settling.get(&call) {
            return Some((self.structs.all[kind.0].fields[0].ty, true));
        }
        if let Some(targets) = self.dispatches.get(&call) {
            let is_async = targets.iter().any(|(_, it)| it.is_async);
            return Some((self.type_of_dispatch(call)?, is_async));
        }
        if let Some(function) = self.imported_calls.get(&call) {
            return Some((function.returns, function.is_async));
        }
        let function = self.direct.get(self.direct_calls.get(&call)?)?;
        Some((function.returns, function.gives_promise()))
    }

    fn type_of_syntax(&self, scoping: &Scoping, expression: &Expression<'_>) -> Type {
        let ty = |expression: &Expression<'_>| self.type_of(scoping, expression);
        match expression {
            Expression::StaticMemberExpression(it)
                if self.argument_counts.contains(&it.node_id.get()) =>
            {
                Type::Number
            }
            Expression::StaticMemberExpression(it)
                if it.property.name == "length" && self.slice(scoping, &it.object).is_some() =>
            {
                Type::Number
            }
            // Nothing else is assigned to its `lastIndex`.
            Expression::StaticMemberExpression(it)
                if self.held_pattern(scoping, &it.object).is_some() =>
            {
                Type::Number
            }
            Expression::NumericLiteral(_) => Type::Number,
            Expression::BigIntLiteral(_) => Type::BigInt(Width::Unknown),
            Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => Type::String,
            Expression::BooleanLiteral(_) | Expression::PrivateInExpression(_) => Type::Boolean,
            Expression::Identifier(id) => self.type_of_reference(scoping, id),
            Expression::ParenthesizedExpression(it) => ty(&it.expression),
            Expression::UnaryExpression(it) => match it.operator {
                UnaryOperator::UnaryPlus => Type::Number,
                UnaryOperator::UnaryNegation | UnaryOperator::BitwiseNot => {
                    numeric_type(ty(&it.argument), ty(&it.argument))
                }
                UnaryOperator::LogicalNot | UnaryOperator::Delete => Type::Boolean,
                UnaryOperator::Typeof => Type::Any,
                UnaryOperator::Void => Type::Undefined,
            },
            Expression::BinaryExpression(it) => self.type_of_binary(scoping, it),
            Expression::LogicalExpression(it) => match it.operator {
                LogicalOperator::And => ty(&it.left).join(ty(&it.right)),
                _ => ty(&it.left).defined().join(ty(&it.right)),
            },
            Expression::ConditionalExpression(it) => {
                let ty = |part| match ty(part) {
                    ty if structs::is_defined_part(it, part) => ty.defined(),
                    ty => ty,
                };
                ty(&it.consequent).join(ty(&it.alternate))
            }
            Expression::SequenceExpression(it) => it.expressions.last().map_or(Type::Any, ty),
            Expression::AssignmentExpression(it) => self.type_of_assignment(scoping, it),
            Expression::UpdateExpression(it) => match &it.argument {
                SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                    match self.type_of_reference(scoping, id) {
                        ty @ (Type::Number | Type::BigInt(_) | Type::Unknown) => ty,
                        _ => self.known.node(id.node_id.get()),
                    }
                }
                SimpleAssignmentTarget::ComputedMemberExpression(it)
                    if self.type_of_element(it) == Type::OptionalNumber =>
                {
                    Type::Number
                }
                SimpleAssignmentTarget::StaticMemberExpression(it)
                    if self.type_of_named(it) == Some(Type::OptionalNumber)
                        || self.is_number_field(&it.object, &it.property.name) =>
                {
                    Type::Number
                }
                SimpleAssignmentTarget::PrivateFieldExpression(it)
                    if self.is_number_field(&it.object, &self.private_field(&it.field)) =>
                {
                    Type::Number
                }
                target => self.known.node(target.node_id()),
            },
            Expression::AwaitExpression(it) => match self.awaited_call(it) {
                Some(call) => {
                    let function = self.called_function(call.node_id.get());
                    function.map_or(Type::Any, |(returns, _)| returns)
                }
                None if let Some(call) = self.held_call(scoping, &it.argument) => {
                    let function = self.called_function(call);
                    function.map_or(Type::Any, |(returns, _)| returns)
                }
                None if let Some(result) = self.promised(ty(&it.argument)) => result,
                // Awaiting a primitive value gives that.
                None => match ty(&it.argument) {
                    Type::Instance(_) | Type::Mixed(_) => Type::Any,
                    ty => ty,
                },
            },
            Expression::CallExpression(it) => self.type_of_call(scoping, it),
            Expression::NewExpression(it)
                if let Some(class) = globals::new_built_in(scoping, it) =>
            {
                Type::BuiltIn(class)
            }
            Expression::ComputedMemberExpression(it) if !it.optional => {
                self.type_of_item(scoping, it)
            }
            Expression::ComputedMemberExpression(it) => self.type_of_element(it),
            Expression::StaticMemberExpression(it) => self.type_of_static(scoping, it),
            Expression::PrivateFieldExpression(it) => self.type_of_private(it),
            // It is `undefined` if something in the chain is.
            Expression::ChainExpression(it) => {
                let element = match &it.expression {
                    ChainElement::CallExpression(it) => self.type_of_call(scoping, it),
                    ChainElement::StaticMemberExpression(it) => self.type_of_static(scoping, it),
                    ChainElement::PrivateFieldExpression(it) => self.type_of_private(it),
                    _ => Type::Any,
                };
                element.join(Type::Undefined)
            }
            _ => Type::Any,
        }
    }

    /// The type of what awaiting a promise without an object gives, if `ty` is that of one.
    pub fn promised(&self, ty: Type) -> Option<Type> {
        let Type::Instance(ty) = ty else {
            return None;
        };
        let promise = &self.structs.all[ty.of.0];
        let result = promise.fields.first().map(|it| it.ty);
        let result = result.filter(|_| promise.form == Form::Promise)?;
        Some(match result {
            Type::Unknown => Type::Unknown,
            Type::Instance(result) => Type::Instance(InstanceType {
                is_nullable: result.is_nullable || ty.is_nullable,
                ..result
            }),
            Type::Undefined => Type::Any,
            _ if ty.is_nullable => Type::Any,
            result => result,
        })
    }

    /// The type of what a call returns.
    fn type_of_call(&self, scoping: &Scoping, it: &CallExpression<'_>) -> Type {
        let ty = |expression: &Expression<'_>| self.type_of(scoping, expression);
        match it {
            it if self.is_joined(it.node_id.get()) => {
                let function = self.called_function(it.node_id.get());
                function.map_or(Type::Any, |(returns, _)| returns)
            }
            // That makes a promise.
            it if self.is_async_call(it.node_id.get()) => Type::Any,
            it if self.math_call(scoping, it).is_some()
                || self.math_spread(scoping, it).is_some() =>
            {
                Type::Number
            }
            it if let Some((_, ty)) = self.view_method(scoping, it) => match ty {
                Type::Unknown => Type::Unknown,
                _ => Type::Number,
            },
            it if self.pattern_test(scoping, it).is_some() || self.own_test(it).is_some() => {
                Type::Boolean
            }
            it if let Some(call) = self.date_call(scoping, it) => call.returns,
            it if let Some(function) = self.global_call(scoping, it) => function.returns(),
            it if self.bigint_call(scoping, it).is_some() => Type::BigInt(Width::Unknown),
            it if let Some(function) = self.built_in(scoping, it) => function.returns,
            it if self.to_fixed(scoping, it).is_some() || self.to_radix(scoping, it).is_some() => {
                Type::String
            }
            it if let Some((list, method)) = self.list_call(it) => {
                match method {
                    ListMethod::Push
                    | ListMethod::Unshift
                    | ListMethod::IndexOf
                    | ListMethod::LastIndexOf
                    | ListMethod::FindIndex
                    | ListMethod::FindLastIndex => Type::Number,
                    ListMethod::Includes | ListMethod::Some | ListMethod::Every => Type::Boolean,
                    ListMethod::Join => Type::String,
                    ListMethod::ForEach | ListMethod::Map | ListMethod::FlatMap => Type::Any,
                    ListMethod::Reduce | ListMethod::ReduceRight
                        if let Some((_, kind)) = self.given_function(it) =>
                    {
                        let fields = &self.structs.all[kind.of.0].fields;
                        fields[structs::parameter_field(0)].ty
                    }
                    ListMethod::Reduce | ListMethod::ReduceRight => Callback::of(it)
                        .and_then(|it| self.direct.get(&it.function.node_id()))
                        .map_or(Type::Any, |function| function.returns),
                    // Instances and lists have a type of their own.
                    _ => self.structs.all[list.of.0]
                        .element()
                        .map_or(Type::Any, Type::or_undefined),
                }
            }
            it if let Some((map, method)) = self.map_call(it) => {
                match method {
                    MapMethod::Get => map.1.or_undefined(),
                    MapMethod::Has | MapMethod::Delete => Type::Boolean,
                    // The others return it, which has a type of its own.
                    _ => Type::Any,
                }
            }
            it if let Some(ty) = self.type_of_dispatch(it.node_id.get()) => ty,
            it if self.replacing(it).is_some() => Type::String,
            it if let Some(call) = self.pattern_replace(scoping, it) => match call.ty {
                Type::Unknown => Type::Unknown,
                Type::String | Type::OptionalString => Type::String,
                _ => Type::Any,
            },
            it if let Some((object, method)) = self.string_call(scoping, it)
                && has_string_methods(ty(object)) =>
            {
                let arguments = it.arguments.iter();
                let arguments = arguments.map(|it| it.as_expression().map_or(Type::Any, ty));
                match ty(object) {
                    Type::Unknown => Type::Unknown,
                    _ => method.returns(&arguments.collect::<Vec<_>>()),
                }
            }
            it if let Some(value) = self.stringified(it) => {
                if self.may_omit(value) {
                    Type::OptionalString
                } else {
                    Type::String
                }
            }
            it => match self.imported_calls.get(&it.node_id.get()) {
                Some(function) => function.returns,
                None => match self.direct_call(it) {
                    Some((_, function)) => function.returns,
                    None => self
                        .called_value(it)
                        .map_or(Type::Any, |(_, returns)| returns),
                },
            },
        }
    }

    /// The type of `object.name`.
    fn type_of_static(&self, scoping: &Scoping, it: &StaticMemberExpression<'_>) -> Type {
        if let Some(ty) = self.type_of_dispatch(it.node_id.get()) {
            return ty;
        }
        if let Some(returns) = self.getter_result(it.node_id.get()) {
            return returns;
        }
        let ty = |expression: &Expression<'_>| self.type_of(scoping, expression);
        match it {
            it if self.is_math(scoping, &it.object)
                && math_constant(&it.property.name).is_some() =>
            {
                Type::Number
            }
            it if it.property.name == "length" && self.list(&it.object).is_some() => Type::Number,
            it if self.string_length(it).is_some() => Type::Number,
            it if it.property.name == "size" && self.collection(&it.object).is_some() => {
                Type::Number
            }
            it if it.property.name == "length"
                && !it.optional
                && (has_string_methods(ty(&it.object))
                    || matches!(ty(&it.object), Type::Numbers(_))) =>
            {
                match ty(&it.object) {
                    Type::Unknown => Type::Unknown,
                    _ => Type::Number,
                }
            }
            it if let Some(ty) = self.type_of_named(it) => ty,
            it => self
                .struct_field(&it.object, &it.property.name)
                .map_or(Type::Any, |(_, field)| field.known()),
        }
    }

    /// The type of a call or property that runs one of several methods or getters.
    pub fn type_of_dispatch(&self, node: NodeId) -> Option<Type> {
        let targets = self.dispatches.get(&node)?.iter();
        let results = targets.map(|(_, it)| it.returns);
        Some(self.with_others(node, results.fold(Type::Unknown, Type::join)))
    }

    /// The type `result` of what they return, joined with what the property is for instances
    /// that have none of them.
    pub fn with_others(&self, node: NodeId, result: Type) -> Type {
        match self.structs.others.get(&node) {
            Some(Others::Undefined) => result.join(Type::Undefined),
            Some(Others::Field(of, field)) => result.join(self.structs.all[of.0].fields[*field].ty),
            None => result,
        }
    }

    /// The name in structs of the private field that a name is for.
    pub fn private_field(&self, it: &PrivateIdentifier<'_>) -> String {
        let name = self.private_references.get(&it.node_id.get());
        let name = name.and_then(|id| self.structs.private_fields.get(id));
        name.map_or_else(|| format!("#{}", it.name), Clone::clone)
    }

    /// The type of `object.#name`.
    fn type_of_private(&self, it: &PrivateFieldExpression<'_>) -> Type {
        if let Some(ty) = self.type_of_dispatch(it.node_id.get()) {
            return ty;
        }
        if let Some(returns) = self.getter_result(it.node_id.get()) {
            return returns;
        }
        self.struct_field(&it.object, &self.private_field(&it.field))
            .map_or(Type::Any, |(_, field)| field.known())
    }

    /// The type of what a call of `JSON.stringify` writes, if that is an instance.
    pub fn stringified(&self, it: &CallExpression<'_>) -> Option<InstanceType> {
        let (value, _) = structs::json_stringify(it)?;
        let ty = *self.structs.types.get(&value.node_id())?;
        self.structs.all[ty.of.0].is_written.then_some(ty)
    }

    /// Whether `JSON.stringify` can return `undefined` for a value of this type.
    pub fn may_omit(&self, ty: InstanceType) -> bool {
        let call = self.structs.all[ty.of.0].json_call;
        ty.is_nullable || call.is_some_and(|(_, may_omit)| may_omit)
    }

    /// The type of a member expression that calls getters.
    pub fn type_of_getter(&self, member: NodeId) -> Option<Type> {
        self.type_of_dispatch(member)
            .or_else(|| self.getter_result(member))
    }

    /// What the getter returns that a member expression calls directly.
    fn getter_result(&self, member: NodeId) -> Option<Type> {
        if let Some(function) = self.imported_calls.get(&member) {
            return Some(function.returns);
        }
        let function = self.direct_calls.get(&member)?;
        Some(self.direct.get(function)?.returns)
    }

    /// The receiver and the method of a call that calls one of `String.prototype` if the
    /// receiver is a String.
    pub fn string_call<'e, 'a>(
        &self,
        scoping: &Scoping,
        it: &'e CallExpression<'a>,
    ) -> Option<(&'e Expression<'a>, StringMethod)> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let is_plain = !self.changes.strings
            && !it.optional
            && !member.optional
            && !matches!(member.object, Expression::Super(_))
            && !self.direct_calls.contains_key(&it.node_id.get())
            && !self.imported_calls.contains_key(&it.node_id.get());
        let method = StringMethod::named(&member.property.name).filter(|_| is_plain)?;
        let ty = self.type_of(scoping, &member.object);
        has_string_methods(ty).then_some((&member.object, method))
    }

    /// The element of a list of Strings whose `length` a member expression reads.
    pub fn string_length<'e, 'a>(
        &self,
        it: &'e StaticMemberExpression<'a>,
    ) -> Option<&'e ComputedMemberExpression<'a>> {
        let Expression::ComputedMemberExpression(element) = it.object.get_inner_expression() else {
            return None;
        };
        let is_length = it.property.name == "length" && !it.optional && !element.optional;
        let (_, ty) = self.list(&element.object).filter(|_| is_length)?;
        matches!(ty.plain(), Type::String | Type::OptionalString).then_some(element)
    }

    /// The elements of a typed array of Numbers that an expression evaluates to.
    pub fn elements(&self, scoping: &Scoping, expression: &Expression<'_>) -> Option<Elements> {
        match self.type_of(scoping, expression) {
            Type::Numbers(elements) => Some(elements),
            _ => None,
        }
    }

    /// The range of `array[index]` for a typed array of small integers.
    pub fn typed_element_range(
        &self,
        scoping: &Scoping,
        it: &ComputedMemberExpression<'_>,
    ) -> Option<Range> {
        if it.optional || self.type_of(scoping, &it.expression).defined() != Type::Number {
            return None;
        }
        self.elements(scoping, &it.object)?.small_range()
    }

    /// The range of `array[index]` for a typed array of `BigInt`s.
    pub fn typed_bigint_range(
        &self,
        scoping: &Scoping,
        it: &ComputedMemberExpression<'_>,
    ) -> Option<Range> {
        if it.optional || self.type_of(scoping, &it.expression) != Type::Number {
            return None;
        }
        self.elements(scoping, &it.object)?.bigint_range()
    }

    /// The type of `object[index]`, for one that isn't an instance.
    fn type_of_item(&self, scoping: &Scoping, it: &ComputedMemberExpression<'_>) -> Type {
        let types = [&it.object, &it.expression].map(|it| self.type_of(scoping, it));
        match types {
            [Type::Unknown, _] | [Type::String | Type::Numbers(_), Type::Unknown] => Type::Unknown,
            [Type::String, Type::Number] => Type::OptionalString,
            [Type::OptionalString, Type::Number] if !it.optional => Type::OptionalString,
            [Type::Numbers(elements), Type::Number] if elements.are_bigints() => {
                Type::OptionalBigInt(Width::Unknown)
            }
            // The program says that the index is there, so `undefined` isn't a name here.
            [Type::Numbers(elements), Type::OptionalNumber] if elements.are_bigints() => {
                self.type_of_element(it)
            }
            [Type::Numbers(_), Type::Number | Type::OptionalNumber] => Type::OptionalNumber,
            _ => self.type_of_element(it),
        }
    }

    /// The type of `list[index]` for a list of primitive values. Others have one of their own.
    fn type_of_element(&self, it: &ComputedMemberExpression<'_>) -> Type {
        if let Some(name) = structs::element_name(it)
            && let Some((_, field)) = self.struct_field(&it.object, name)
        {
            return field.ty;
        }
        if let Some((_, ty)) = self.looked_up(it) {
            return ty.or_undefined();
        }
        match self.list(&it.object).or_else(|| self.record(&it.object)) {
            Some((_, element)) => element.or_undefined(),
            None => Type::Any,
        }
    }

    /// The type of an expression that evaluates to a list, and that of its elements.
    pub fn list(&self, expression: &Expression<'_>) -> Option<(InstanceType, Type)> {
        let list = self.kept(expression)?;
        Some((list, self.structs.all[list.of.0].element()?))
    }

    /// The type of an expression that evaluates to a `Map` or `Set`, that of its keys, and that of
    /// its values, for a `Map`.
    pub fn collection(
        &self,
        expression: &Expression<'_>,
    ) -> Option<(InstanceType, Type, Option<Type>)> {
        let ty = self.kept(expression)?;
        let structure = &self.structs.all[ty.of.0];
        let (key, value) = structure.entry()?;
        (structure.form != Form::Record).then_some((ty, key, value))
    }

    /// The type of the instance that an expression evaluates to, or that of its collection if the
    /// class extends one and this is what something uses.
    pub fn kept(&self, expression: &Expression<'_>) -> Option<InstanceType> {
        let node = expression.node_id();
        let ty = *self.structs.types.get(&node)?;
        if !self.structs.kept.contains_key(&node) {
            return Some(ty);
        }
        let structure = &self.structs.all[ty.of.0];
        match structure.fields[structure.kept()?].ty {
            Type::Instance(kept) => Some(kept),
            _ => None,
        }
    }

    /// The struct of an object whose fields `Object.values(object)` and the like list. Of one that
    /// other code can get, that takes the object that stands for it.
    pub fn listed_object(&self, it: &Expression<'_>) -> Option<StructId> {
        let ty = self.structs.types.get(&it.node_id())?;
        let structure = &self.structs.all[ty.of.0];
        let is_known = structure.form == Form::Object && !structure.is_opened && !ty.is_nullable;
        is_known.then_some(ty.of)
    }

    /// The type of the object of `object[name]` if that is a struct whose field the name chooses
    /// when the program runs, and what all of them can be.
    pub fn looked_up(&self, it: &ComputedMemberExpression<'_>) -> Option<(InstanceType, Type)> {
        let ty = *self.structs.types.get(&it.object.node_id())?;
        let structure = &self.structs.all[ty.of.0];
        Some((ty, structure.by_name?))
    }

    /// The type of an expression that evaluates to a dictionary, and that of its properties.
    pub fn record(&self, expression: &Expression<'_>) -> Option<(InstanceType, Type)> {
        let ty = *self.structs.types.get(&expression.node_id())?;
        let structure = &self.structs.all[ty.of.0];
        let (_, value) = structure.entry()?;
        (structure.form == Form::Record).then_some((ty, value?))
    }

    /// The type of `record.name`, where it isn't an instance.
    fn type_of_named(&self, it: &StaticMemberExpression<'_>) -> Option<Type> {
        structs::plain_name(it)?;
        let (_, ty) = self.record(&it.object)?;
        Some(ty.or_undefined())
    }

    /// The types of the keys and values of the `Map` or `Set` whose method a call calls, and that
    /// method.
    pub fn map_call(&self, it: &CallExpression<'_>) -> Option<((Type, Type), MapMethod)> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let (ty, key, value) = self.collection(&member.object)?;
        let form = self.structs.all[ty.of.0].form;
        let method = MapMethod::named(&member.property.name, form)?;
        Some(((key, value.unwrap_or(key)), method))
    }

    /// The list or collection that an expression makes an iterator for, or is itself, and what
    /// going through it gives.
    pub fn iterated<'e, 'a>(
        &self,
        it: &'e Expression<'a>,
    ) -> Option<(InstanceType, &'e Expression<'a>, Items)> {
        let form = |ty: InstanceType| self.structs.all[ty.of.0].form;
        if let Some(ty) = self.structs.types.get(&it.node_id()) {
            let ty = self.kept(it).unwrap_or(*ty);
            return Some((ty, it, Items::of(form(ty))?));
        }
        if let Expression::CallExpression(call) = it.get_inner_expression()
            && let Some((object, items)) = structs::object_items(call)
            && let Some((ty, _)) = self.record(object)
        {
            return Some((ty, object, items));
        }
        let (object, name) = structs::iterator_call(it)?;
        let (ty, ..) = self.collection(object)?;
        Some((ty, object, Items::named(name, form(ty))?))
    }

    /// The list that a loop goes through with `list.entries()` or `list.keys()`, the type of its
    /// elements, and what the loop gives its variables.
    pub fn numbered_loop<'e, 'a>(
        &self,
        it: &'e ForOfStatement<'a>,
    ) -> Option<(InstanceType, Type, &'e Expression<'a>, LoopVariables)> {
        let (object, variables) = structs::numbered_loop(it)?;
        let (list, element) = self.list(object)?;
        Some((list, element, object, variables))
    }

    /// Whether a loop goes through the characters of a String, or perhaps `undefined`, each for a
    /// variable of its own.
    pub fn iterates_text(&self, scoping: &Scoping, it: &ForOfStatement<'_>) -> bool {
        let ForStatementLeft::VariableDeclaration(left) = &it.left else {
            return false;
        };
        let is_plain = left
            .declarations
            .first()
            .is_some_and(|it| matches!(it.id, BindingPattern::BindingIdentifier(_)));
        is_plain
            && !it.r#await
            && !left.kind.is_using()
            && !self.changes.strings
            && matches!(
                self.type_of(scoping, &it.right),
                Type::String | Type::OptionalString
            )
    }

    /// The type of the items that an expression gives, unless they are arrays with a key and a
    /// value.
    pub fn type_of_items(&self, it: &Expression<'_>) -> Option<Type> {
        let (ty, _, items) = self.iterated(it)?;
        let fields = &self.structs.all[ty.of.0].fields;
        match items {
            Items::Elements | Items::Keys => Some(fields[0].ty.plain()),
            Items::Values => Some(fields[1].ty.plain()),
            Items::Entries => None,
        }
    }

    /// The type of the keys, or of the values, of the `Map` or `Set` that an expression goes
    /// through or evaluates to. The values of a `Set` are its keys.
    fn type_of_entry(&self, it: &Expression<'_>, is_key: bool) -> Type {
        let ty = self.iterated(it).map(|(ty, ..)| ty);
        match ty.and_then(|ty| self.structs.all[ty.of.0].entry()) {
            Some((key, value)) if !is_key => value.unwrap_or(key).plain(),
            Some((key, _)) => key.plain(),
            None => Type::Any,
        }
    }

    /// The types of the first two elements of the arrays that a list holds.
    fn type_of_pair(&self, it: &Expression<'_>, is_first: bool) -> Option<Type> {
        let (_, element) = self.list(it)?;
        let Type::Instance(entry) = element else {
            return None;
        };
        let entry = &self.structs.all[entry.of.0];
        let index = usize::from(!is_first);
        match entry.form {
            Form::Tuple => Some(entry.fields.get(index)?.ty),
            Form::List => Some(entry.fields[0].ty.or_undefined()),
            _ => None,
        }
    }

    /// The list whose method a call calls, and that method.
    pub fn list_call(&self, it: &CallExpression<'_>) -> Option<(InstanceType, ListMethod)> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let (list, _) = self.list(&member.object)?;
        Some((list, ListMethod::named(&member.property.name)?))
    }

    /// The dictionary and name in `Object.hasOwn(record, name)` and the like.
    pub fn own_test<'e, 'a>(
        &self,
        it: &'e CallExpression<'a>,
    ) -> Option<(&'e Expression<'a>, &'e Expression<'a>)> {
        structs::own_test(it).filter(|(object, _)| self.record(object).is_some())
    }

    /// The field called `name`, with its `#` if it is private, of a struct that `object`
    /// evaluates to, and the type of the object.
    pub fn struct_field(
        &self,
        object: &Expression<'_>,
        name: &str,
    ) -> Option<(InstanceType, &structs::Field)> {
        let name = self.field_name(object.node_id(), name);
        let object = *self.structs.types.get(&object.node_id())?;
        let fields = &self.structs.all[object.of.0].fields;
        let field = fields.iter().find(|field| field.name == name)?;
        Some((object, field))
    }

    /// Whether that is a field that only holds Numbers, or `undefined`.
    fn is_number_field(&self, object: &Expression<'_>, name: &str) -> bool {
        self.struct_field(object, name)
            .is_some_and(|(_, field)| field.known().defined() == Type::Number)
    }

    /// The struct and the number of that field.
    pub fn field_place(&self, object: &Expression<'_>, name: &str) -> Option<(StructId, usize)> {
        let of = self.structs.types.get(&object.node_id())?.of;
        let fields = &self.structs.all[of.0].fields;
        let name = self.field_name(object.node_id(), name);
        let index = fields.iter().position(|field| field.name == name)?;
        Some((of, index))
    }

    /// The name of the field that holds the property `name` of what `object`, an expression or a
    /// literal, evaluates to.
    pub fn field_name<'n>(&'n self, object: NodeId, name: &'n str) -> &'n str {
        let mut splits = self.structs.splits.get(&object).into_iter().flatten();
        splits
            .find(|(property, _)| property == name)
            .map_or(name, |(_, field)| field)
    }

    /// Whether a call or getter calls one function or several directly.
    pub fn calls_directly(&self, call: NodeId) -> bool {
        self.dispatches.contains_key(&call)
            || self.imported_calls.contains_key(&call)
            || self.direct_calls.contains_key(&call)
    }

    /// The range of what a variable and so on keeps, or gives.
    pub fn source_range(&self, source: Source) -> Option<Range> {
        match source {
            Source::Variable(symbol) => self.variables[&symbol].range,
            Source::Field(of, index) => self.structs.all[of.0].fields[index].range,
            Source::Call(call) => match self.imported_calls.get(&call) {
                Some(function) => function.range,
                None => self.direct.get(self.direct_calls.get(&call)?)?.range,
            },
        }
    }

    /// The type of what a declarator's pattern gives a variable.
    fn type_of_taken(
        &self,
        scoping: &Scoping,
        it: &VariableDeclarator<'_>,
        symbol: SymbolId,
    ) -> Type {
        let taken = structs::taken_apart(&it.id).unwrap_or_default();
        let taken = taken.iter().find(|taken| taken.symbol == symbol);
        let (Some(taken), Some(init)) = (taken, &it.init) else {
            return Type::Any;
        };
        if taken.rest.is_some() {
            return self
                .list(init)
                .map_or(Type::Any, |(list, _)| Type::Instance(list));
        }
        let ty = match (self.struct_field(init, taken.name), self.list(init)) {
            (Some((_, field)), _) => field.ty,
            (_, Some((_, element))) if matches!(it.id, BindingPattern::ArrayPattern(_)) => {
                element.or_undefined()
            }
            _ if !structs::is_inherited(taken.name)
                && let Some((_, ty)) = self.record(init) =>
            {
                ty.or_undefined()
            }
            _ => return self.type_of_getter(taken.node).unwrap_or(Type::Any),
        };
        match taken.default {
            Some(default) => ty.join(self.type_of(scoping, default)),
            None => ty,
        }
    }

    fn type_of_binary(&self, scoping: &Scoping, it: &BinaryExpression<'_>) -> Type {
        binary_type(
            it.operator,
            self.type_of(scoping, &it.left),
            self.type_of(scoping, &it.right),
        )
    }

    /// Whether an expression is the untouched global `Math`.
    pub fn is_math(&self, scoping: &Scoping, expression: &Expression<'_>) -> bool {
        self.math_is_intrinsic && is_math(scoping, expression)
    }

    /// The `Math` function a call can call directly.
    pub fn math_call(&self, scoping: &Scoping, call: &CallExpression<'_>) -> Option<MathFunction> {
        if let Expression::Identifier(id) = &call.callee {
            // One that isn't initialised yet throws.
            let symbol = scoping.get_reference(id.reference_id.get()?).symbol_id()?;
            self.variables.get(&symbol).filter(|it| !it.is_checked)?;
        }
        math_call(self.math_is_intrinsic, &self.math_names, scoping, call)
    }

    /// The function of `Math` that a call passes the elements of a list to, and the list.
    pub fn math_spread<'e, 'a>(
        &self,
        scoping: &Scoping,
        call: &'e CallExpression<'a>,
    ) -> Option<(MathFunction, &'e Expression<'a>)> {
        let found = math_spread(self.math_is_intrinsic, scoping, call)?;
        self.list(found.1).map(|_| found)
    }

    /// Chooses a Rust name for everything.
    fn name(&mut self, scoping: &Scoping) {
        let mut statics: Vec<(SymbolId, Variable)> = self
            .variables
            .iter()
            .map(|(symbol, variable)| (*symbol, *variable))
            .collect();
        statics.sort_unstable_by_key(|(symbol, _)| *symbol);
        for (symbol, variable) in &statics {
            if variable.storage.is_static() {
                let name = self.items.constant(scoping.symbol_name(*symbol));
                self.statics.insert(Capture::Symbol(*symbol), name);
            }
        }
        for (id, name) in self.private_names.iter().enumerate() {
            if name.is_static {
                let text = private_name_text(&name.name);
                let name = self.items.constant(text);
                self.statics.insert(Capture::Private(id), name);
            }
        }
        for index in 0..self.frames.len() {
            let captures = self.frames[index].captures.clone();
            let own = statics
                .iter()
                .filter(|(_, variable)| variable.frame.0 == index && !variable.storage.is_static());
            let private = self
                .private_names
                .iter()
                .enumerate()
                .filter(|(_, name)| !name.is_static && name.frame.0 == index)
                .map(|(id, _)| Capture::Private(id));
            let itself = self.frames[index].itself.map(Capture::Symbol);
            let mut all: Vec<Capture> = captures
                .into_iter()
                .chain(itself)
                .chain(own.map(|(symbol, _)| Capture::Symbol(*symbol)))
                .chain(private)
                .collect();
            let is_scope = |symbol: &SymbolId| self.variables[symbol].frame.0 == index;
            if self.slots.keys().any(is_scope) {
                all.push(Capture::Scope(FrameId(index)));
            }
            all.retain(|capture| {
                !matches!(capture, Capture::Symbol(symbol) if self.slots.contains_key(symbol))
            });
            for capture in all {
                let text = match capture {
                    Capture::Scope(_) => "scope",
                    Capture::Symbol(symbol) => scoping.symbol_name(symbol),
                    Capture::Private(id) => private_name_text(&self.private_names[id].name),
                    _ => continue,
                };
                let frame = &mut self.frames[index];
                let name = frame.used.variable(text);
                frame.names.insert(capture, name);
            }
        }
    }
}

fn private_name_text(name: &str) -> &str {
    if name.starts_with("accessor ") {
        "accessor_storage"
    } else {
        name
    }
}

/// Whether a variable is a constant that its declaration gives a value. If that is an instance,
/// reading it throws before that, and gives the instance after.
fn is_set_once(
    symbol: SymbolId,
    scoping: &Scoping,
    nodes: &AstNodes<'_>,
    assignments: &[Assigned],
) -> bool {
    let [Assigned::Declarator(node) | Assigned::Property(node)] = assignments else {
        return false;
    };
    let flags = scoping.symbol_flags(symbol);
    flags.intersects(SymbolFlags::ConstVariable)
        && matches!(nodes.kind(*node), AstKind::VariableDeclarator(it) if it.init.is_some())
}

/// Whether a variable never holds `undefined` because its declaration hasn't run yet.
fn is_always_initialised(
    symbol: SymbolId,
    scoping: &Scoping,
    nodes: &AstNodes<'_>,
    assignments: &[Assigned],
) -> bool {
    let is_var = scoping
        .symbol_flags(symbol)
        .intersects(SymbolFlags::FunctionScopedVariable);
    let is_argument = |how: &Assigned| matches!(how, Assigned::Arguments(..));
    if !is_var || assignments.iter().any(is_argument) {
        return true;
    }
    // A `var`: its first declaration has to be something the function always runs, before
    // any use (which the caller checks).
    let Some(Assigned::Declarator(node)) = assignments.first() else {
        return false;
    };
    let mut parents = nodes.ancestor_kinds(*node).filter(|kind| {
        !matches!(
            kind,
            AstKind::VariableDeclaration(_) | AstKind::ExportDeclaration(_)
        )
    });
    match parents.next() {
        Some(AstKind::Program(_) | AstKind::FunctionBody(_)) => true,
        // Not `for (…) var last = …;`, whose body may never run.
        Some(AstKind::ForStatement(it)) if it.body.node_id() != nodes.parent_id(*node) => matches!(
            parents.next(),
            Some(AstKind::Program(_) | AstKind::FunctionBody(_))
        ),
        _ => false,
    }
}

/// Whether the methods of a value of this type are those of Strings, or may be.
fn has_string_methods(ty: Type) -> bool {
    matches!(ty, Type::String | Type::OptionalString | Type::Unknown)
}

fn numeric_type(left: Type, right: Type) -> Type {
    match (left.defined(), right.defined()) {
        (Type::Number, _) | (_, Type::Number) => Type::Number,
        // They can't be mixed with others.
        (Type::BigInt(_), _) | (_, Type::BigInt(_)) => Type::BigInt(Width::Unknown),
        (Type::Unknown, _) | (_, Type::Unknown) => Type::Unknown,
        _ => Type::Any,
    }
}

/// The type of `left operator right`.
pub fn binary_type(operator: BinaryOperator, left: Type, right: Type) -> Type {
    match operator {
        BinaryOperator::Addition => match (left.defined(), right.defined()) {
            (Type::Number, Type::Number) => Type::Number,
            (Type::String, _) | (_, Type::String) => Type::String,
            (Type::BigInt(_), Type::BigInt(_)) => Type::BigInt(Width::Unknown),
            (Type::Unknown | Type::Number, Type::Unknown | Type::Number)
            | (Type::Unknown, Type::BigInt(_))
            | (Type::BigInt(_), Type::Unknown) => Type::Unknown,
            _ => Type::Any,
        },
        BinaryOperator::ShiftRightZeroFill => Type::Number,
        operator if operator.is_arithmetic() || operator.is_bitwise() => numeric_type(left, right),
        _ => Type::Boolean,
    }
}

/// Whether an expression is the global `Math`.
fn is_math(scoping: &Scoping, expression: &Expression<'_>) -> bool {
    matches!(expression, Expression::Identifier(id)
    if id.name == "Math"
        && id.reference_id.get().is_some_and(|reference| {
            scoping.get_reference(reference).symbol_id().is_none()
        }))
}

/// The function of `Math` that a call passes the elements of only one iterable to.
fn math_spread<'e, 'a>(
    is_intrinsic: bool,
    scoping: &Scoping,
    call: &'e CallExpression<'a>,
) -> Option<(MathFunction, &'e Expression<'a>)> {
    let (Expression::StaticMemberExpression(member), [Argument::SpreadElement(argument)]) =
        (&call.callee, &call.arguments[..])
    else {
        return None;
    };
    if member.optional || call.optional || !is_intrinsic || !is_math(scoping, &member.object) {
        return None;
    }
    let function = MathFunction::named(&member.property.name)?;
    matches!(function, MathFunction::List(_)).then_some((function, &argument.argument))
}

/// The `Math` function a call can call directly, if the program doesn't change `Math`. `names` are
/// the constants that hold one.
fn math_call(
    is_intrinsic: bool,
    names: &FxHashMap<SymbolId, MathFunction>,
    scoping: &Scoping,
    call: &CallExpression<'_>,
) -> Option<MathFunction> {
    if !is_intrinsic || call.optional || call.arguments.iter().any(Argument::is_spread) {
        return None;
    }
    let function = match &call.callee {
        Expression::StaticMemberExpression(member)
            if !member.optional && is_math(scoping, &member.object) =>
        {
            MathFunction::named(&member.property.name)?
        }
        Expression::Identifier(id) => {
            let symbol = scoping.get_reference(id.reference_id.get()?).symbol_id()?;
            *names.get(&symbol)?
        }
        _ => return None,
    };
    let count = call.arguments.len();
    match function {
        MathFunction::Function(_) => count == 1,
        MathFunction::Function2(_) => count == 2,
        MathFunction::List(_) => true,
        MathFunction::Random => count == 0,
    }
    .then_some(function)
}

/// How to call a function of `Math` from Rust.
#[derive(Debug, Clone, Copy)]
pub enum MathFunction {
    /// A function of the runtime's `math` module.
    Function(&'static str),
    /// One with two parameters.
    Function2(&'static str),
    /// One that takes a slice.
    List(&'static str),
    /// `random`, the only one that gives something else each time.
    Random,
}

impl MathFunction {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "abs" => Self::Function("abs"),
            "ceil" => Self::Function("ceil"),
            "floor" => Self::Function("floor"),
            "trunc" => Self::Function("trunc"),
            "round" => Self::Function("round"),
            "sign" => Self::Function("sign"),
            "sqrt" => Self::Function("sqrt"),
            "cbrt" => Self::Function("cbrt"),
            "fround" => Self::Function("fround"),
            "clz32" => Self::Function("clz32"),
            "tan" => Self::Function("tan"),
            "asin" => Self::Function("asin"),
            "acos" => Self::Function("acos"),
            "atan" => Self::Function("atan"),
            "log2" => Self::Function("log2"),
            "log10" => Self::Function("log10"),
            "sin" => Self::Function("sin"),
            "cos" => Self::Function("cos"),
            "exp" => Self::Function("exp"),
            "expm1" => Self::Function("expm1"),
            "log" => Self::Function("log"),
            "log1p" => Self::Function("log1p"),
            "sinh" => Self::Function("sinh"),
            "cosh" => Self::Function("cosh"),
            "tanh" => Self::Function("tanh"),
            "asinh" => Self::Function("asinh"),
            "acosh" => Self::Function("acosh"),
            "atanh" => Self::Function("atanh"),
            "atan2" => Self::Function2("atan2"),
            "imul" => Self::Function2("imul"),
            "pow" => Self::Function2("pow"),
            "max" => Self::List("max_of"),
            "min" => Self::List("min_of"),
            "hypot" => Self::List("hypot"),
            "random" => Self::Random,
            _ => return None,
        })
    }
}

/// The Rust constant for a constant of `Math`.
pub fn math_constant(name: &str) -> Option<&'static str> {
    Some(match name {
        "E" => "::std::f64::consts::E",
        "LN10" => "::std::f64::consts::LN_10",
        "LN2" => "::std::f64::consts::LN_2",
        "LOG10E" => "::std::f64::consts::LOG10_E",
        "LOG2E" => "::std::f64::consts::LOG2_E",
        "PI" => "::std::f64::consts::PI",
        "SQRT1_2" => "::std::f64::consts::FRAC_1_SQRT_2",
        "SQRT2" => "::std::f64::consts::SQRT_2",
        _ => return None,
    })
}
