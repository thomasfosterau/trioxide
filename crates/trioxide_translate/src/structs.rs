//! Which classes can be Rust structs.
//!
//! This follows the instances of a class through the program. If they only ever go where their
//! type is known (variables, parameters and results of functions that are only
//! called directly, and fields of other such classes), and the program only reads and assigns
//! their declared fields, calls their methods and compares them, then nothing can tell that
//! they aren't objects.
//!
//! It starts from the assumption that every class of the right form qualifies, and drops those
//! for which something else happens, until none is dropped. What isn't listed here counts as
//! something else, so a use that this doesn't know keeps the class's objects.
//!
//! Arrays of such instances are followed in the same way, from the array literals that make
//! them. All literals that end up in the same place are one kind of list. What the module can do
//! with a list is read and assign elements by number, read `length`, call the [`ListMethod`]s,
//! ask with `in` for an index, and go through it with `for`-`of`. `new Array(length)` makes a list
//! like a literal does.
//!
//! Objects that literals make are followed like that too. Those that end up in the same place are
//! one struct, with the properties of all of them. The module can read and assign those.

mod families;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use oxc_ast::ast::{
    Argument, ArrayExpression, ArrayExpressionElement, ArrowFunctionBody, ArrowFunctionExpression,
    AssignmentExpression, AssignmentTarget, BinaryExpression, BindingPattern, CallExpression,
    ChainElement, Class, ClassElement, ComputedMemberExpression, Declaration, DoWhileStatement,
    ExportSpecifier, Expression, ExpressionStatement, ForInStatement, ForOfStatement, ForStatement,
    ForStatementLeft, Function, IdentifierReference, IfStatement, LogicalExpression, NewExpression,
    ObjectExpression, ObjectPropertyKind, PrivateFieldExpression, Program, PropertyKey,
    ReturnStatement, SimpleAssignmentTarget, Statement, StaticMemberExpression, Super,
    TaggedTemplateExpression, ThisExpression, TryStatement, UnaryExpression, UpdateExpression,
    VariableDeclaration, VariableDeclarator, WhileStatement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Scoping;
use oxc_syntax::{
    node::NodeId,
    operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator},
    scope::ScopeFlags,
    symbol::SymbolId,
};
use rustc_hash::{FxHashMap, FxHashSet};

pub use self::families::Families;
use self::families::{Target, super_call};
use crate::{
    analysis::{Direct, FunctionPlace, Type, is_decorated},
    intrinsics::Changes,
    module::Variable,
};

/// A class whose instances are Rust structs: an index into [`Structs::all`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StructId(pub usize);

/// The type of a value that is an instance of a struct.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstanceType {
    pub of: StructId,
    /// Whether it can also be `null` or `undefined`.
    pub is_nullable: bool,
}

#[derive(Debug, Clone)]
pub struct Struct {
    pub name: String,
    /// Where the module that declares it is in the graph.
    pub module: usize,
    /// Whether other modules use it.
    pub is_shared: bool,
    /// Its class and those that extend it, which have no objects, or none for a list or
    /// literals. An instance has the number of its class in here, if there are several.
    pub classes: Vec<StructClass>,
    /// Whether it is a list.
    pub is_list: bool,
    /// Those of the classes, or for a list one for all elements.
    pub fields: Vec<Field>,
    /// Whether its instances can be part of a cycle.
    pub is_cyclic: bool,
    /// Whether closures can hold its instances.
    pub is_captured: bool,
}

/// A class whose instances are of a struct.
#[derive(Debug, Clone)]
pub struct StructClass {
    pub name: String,
    /// Where its module is in the graph.
    pub module: usize,
    /// The one it extends, by its number.
    pub parent: Option<usize>,
    /// Whether anything makes instances of it, or of one that extends it.
    pub is_used: bool,
    /// Whether anything makes instances of exactly this class.
    pub is_constructed: bool,
    /// The function of its constructor, if it has one.
    pub constructor: Option<NodeId>,
    /// That of the closest class it extends otherwise.
    pub runs: Option<FunctionPlace>,
    /// The functions of the methods that are called.
    pub methods: Vec<NodeId>,
    /// Whether any of its fields has an initialiser.
    pub has_initializers: bool,
    /// The functions and field definitions in which `this` is an instance.
    pub frames: Vec<NodeId>,
}

impl Struct {
    /// Whether its instances can be of several classes.
    pub fn is_family(&self) -> bool {
        self.classes.len() > 1
    }

    /// The type of the elements, for a list: instances or Numbers.
    pub fn element(&self) -> Option<Type> {
        self.is_list.then(|| self.fields[0].ty)
    }
}

/// The methods of arrays that lists have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListMethod {
    Push,
    Pop,
    Shift,
    Unshift,
    Splice,
    Concat,
    At,
    IndexOf,
    Includes,
    Slice,
    Fill,
    Reverse,
    /// Not of instances.
    Join,
    ForEach,
    Some,
    Every,
    Find,
    FindIndex,
    Map,
    Filter,
    Reduce,
    Sort,
}

/// What a method does with what its callback returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Results {
    Value,
    /// `ToBoolean`.
    Condition,
    /// `ToNumber`.
    Number,
    Nothing,
}

impl ListMethod {
    /// Whether its arguments are indexes.
    pub fn takes_indexes(self) -> bool {
        matches!(self, Self::At | Self::Slice)
    }

    /// Whether its arguments are elements.
    pub fn takes_elements(self) -> bool {
        matches!(
            self,
            Self::Push | Self::Unshift | Self::Fill | Self::IndexOf | Self::Includes
        )
    }

    /// Those of its arguments that it adds to the list, of which some can be spread.
    pub fn items<'e, 'a>(self, arguments: &'e [Argument<'a>]) -> &'e [Argument<'a>] {
        match self {
            Self::Push | Self::Unshift => arguments,
            Self::Splice => arguments.get(2..).unwrap_or_default(),
            _ => &[],
        }
    }

    /// How many arguments the function it is given can take, without the array itself, and what
    /// it does with what that returns.
    pub fn callback(self) -> Option<(usize, Results)> {
        Some(match self {
            Self::ForEach => (2, Results::Nothing),
            Self::Some | Self::Every | Self::Find | Self::FindIndex | Self::Filter => {
                (2, Results::Condition)
            }
            Self::Map => (2, Results::Value),
            Self::Reduce => (3, Results::Value),
            Self::Sort => (2, Results::Number),
            _ => return None,
        })
    }

    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "push" => Self::Push,
            "pop" => Self::Pop,
            "shift" => Self::Shift,
            "unshift" => Self::Unshift,
            "splice" => Self::Splice,
            "concat" => Self::Concat,
            "at" => Self::At,
            "indexOf" => Self::IndexOf,
            "includes" => Self::Includes,
            "slice" => Self::Slice,
            "fill" => Self::Fill,
            "reverse" => Self::Reverse,
            "join" => Self::Join,
            "forEach" => Self::ForEach,
            "some" => Self::Some,
            "every" => Self::Every,
            "find" => Self::Find,
            "findIndex" => Self::FindIndex,
            "map" => Self::Map,
            "filter" => Self::Filter,
            "reduce" => Self::Reduce,
            "sort" => Self::Sort,
            _ => return None,
        })
    }
}

/// A function in the source that a call passes to a method of arrays.
#[derive(Clone, Copy)]
pub struct Callback<'e, 'a> {
    pub method: ListMethod,
    /// An arrow function or a function expression.
    pub function: &'e Expression<'a>,
    /// What `reduce` starts with.
    pub initial: Option<&'e Expression<'a>>,
}

impl<'e, 'a> Callback<'e, 'a> {
    pub fn of(call: &'e CallExpression<'a>) -> Option<Self> {
        let Expression::StaticMemberExpression(member) = &call.callee else {
            return None;
        };
        let method = ListMethod::named(&member.property.name)?;
        method.callback()?;
        let (function, initial) = match &call.arguments[..] {
            [function] => (function, None),
            [function, initial] if method == ListMethod::Reduce => {
                (function, Some(initial.as_expression()?))
            }
            _ => return None,
        };
        let function = function.as_expression()?;
        let is_function = matches!(
            function,
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
        );
        (!call.optional && is_function).then_some(Self {
            method,
            function,
            initial,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    pub ty: Type,
    /// Whether it can lead back to the instance it is in.
    pub is_link: bool,
}

impl Field {
    /// The number of the struct whose instances it holds.
    fn held(&self) -> Option<usize> {
        match self.ty {
            Type::Instance(ty) => Some(ty.of.0),
            _ => None,
        }
    }
}

/// Something that gives a field a value.
#[derive(Debug, Clone, Copy)]
pub enum Assigned<'a> {
    Value(&'a Expression<'a>),
    /// `a.b += c` and so on.
    Compound(&'a AssignmentExpression<'a>),
    /// `++` and `--`.
    Update,
    /// The property of an object that a literal spreads.
    Property(&'a Expression<'a>, &'a str),
    Undefined,
}

/// The results for one module.
#[derive(Debug, Default)]
pub struct Structs {
    /// Those of the whole program.
    pub all: Rc<Vec<Struct>>,
    /// The variables of the module's classes that are structs.
    pub classes: FxHashSet<SymbolId>,
    /// For each class that is one the struct, and its number among the struct's classes.
    pub by_class: FxHashMap<NodeId, (StructId, usize)>,
    /// What each `new` makes an instance of, by the class's number.
    pub made: FxHashMap<NodeId, usize>,
    /// The `super(…)`s, with the struct and the number of the class they are in.
    pub super_calls: FxHashMap<NodeId, (StructId, usize)>,
    /// The `instanceof`s, with the numbers of the classes for which they are `true`, if the
    /// instance's class makes a difference.
    pub tests: FxHashMap<NodeId, InstanceTest>,
    /// The calls that can run several methods, with the numbers of the classes for which they
    /// run each.
    pub dispatches: FxHashMap<NodeId, Dispatch>,
    /// The classes, with their variables, that nothing uses.
    pub unused: FxHashMap<NodeId, SymbolId>,
    /// The expressions that evaluate to instances.
    pub types: FxHashMap<NodeId, InstanceType>,
    /// The variables that hold instances.
    pub variables: FxHashMap<SymbolId, InstanceType>,
    /// The functions that return instances.
    pub returns: FxHashMap<NodeId, InstanceType>,
    /// The calls and `new`s of the structs' methods and constructors, with the function.
    pub calls: Vec<(NodeId, FunctionPlace)>,
    /// The functions that only lists' methods call.
    pub callbacks: FxHashSet<NodeId>,
}

/// The functions that a call can run, each with the classes of the instances for which it does.
pub type Dispatch = Vec<(Vec<usize>, FunctionPlace)>;

/// What `instanceof` a class is for the instances of a struct.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstanceTest {
    Always,
    Never,
    /// Only for the classes with these numbers.
    Classes(Vec<usize>),
}

/// What code of a module gives each field of the structs that isn't an instance, by the struct
/// and its index.
pub type FieldValues<'a> = Vec<(StructId, usize, Assigned<'a>)>;

/// What is known of the rest of the program.
pub struct Context<'c, 'a> {
    /// In the order of the graph.
    pub modules: Vec<ModuleContext<'c, 'a>>,
    pub candidates: Vec<Candidate<'a>>,
    /// What [`find`] finds out about those that extend each other.
    pub families: Families<'a>,
    /// Whether the program may change what arrays and other objects inherit.
    pub changes: Changes,
}

/// What is known of the rest of a module.
pub struct ModuleContext<'c, 'a> {
    pub program: &'a Program<'a>,
    pub scoping: &'c Scoping,
    /// The variables of other modules that its imports stand for, except those whose values may
    /// be used in ways that this doesn't see.
    pub imports: FxHashMap<SymbolId, Variable>,
    /// The variables whose every value is in the source, where this sees it.
    pub tracked: Box<dyn Fn(SymbolId) -> bool + 'c>,
    pub direct: &'c FxHashMap<NodeId, Direct>,
    pub direct_calls: &'c FxHashMap<NodeId, NodeId>,
    pub imported_calls: &'c FxHashMap<NodeId, FunctionPlace>,
    /// Whether closures share a variable.
    pub is_shared: Box<dyn Fn(SymbolId) -> bool + 'c>,
    /// Whether they share the `this` of a function or field definition.
    pub shares_this: Box<dyn Fn(NodeId) -> bool + 'c>,
    pub private_id: Box<dyn Fn(NodeId) -> Option<usize> + 'c>,
    /// What an expression always evaluates to, if that is known.
    pub primitive: Box<FindPrimitive<'c, 'a>>,
    /// Whether a call is one of a function of `Math` with the elements of an array.
    pub is_math_spread: Box<dyn Fn(&CallExpression<'a>) -> bool + 'c>,
}

/// A class of the right form.
#[derive(Debug, Clone)]
pub struct Candidate<'a> {
    /// Where its module is in the graph.
    module: usize,
    pub symbol: SymbolId,
    class: &'a Class<'a>,
    /// The variable of the class it extends.
    extends: Option<Variable>,
    /// Whether nothing else sees an instance until the constructor is done.
    is_hidden: bool,
    fields: Vec<FieldSource<'a>>,
    pub constructor: Option<&'a Function<'a>>,
    methods: Vec<(Key<'a>, &'a Function<'a>)>,
}

/// The name of a property, or the number of a private name, which is unique in the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key<'k> {
    Public(&'k str),
    Private(usize),
    /// The function that reading a public property calls.
    Getter(&'k str),
    PrivateGetter(usize),
    /// The function that assigning a public property calls.
    Setter(&'k str),
    PrivateSetter(usize),
}

impl Key<'_> {
    /// That of the getter of the property.
    fn getter(self) -> Option<Self> {
        match self {
            Self::Public(name) => Some(Self::Getter(name)),
            Self::Private(id) => Some(Self::PrivateGetter(id)),
            _ => None,
        }
    }

    /// That of the setter of the property.
    fn setter(self) -> Option<Self> {
        match self {
            Self::Public(name) => Some(Self::Setter(name)),
            Self::Private(id) => Some(Self::PrivateSetter(id)),
            _ => None,
        }
    }

    /// That of the property itself.
    fn property(self) -> Self {
        match self {
            Self::Getter(name) | Self::Setter(name) => Self::Public(name),
            Self::PrivateGetter(id) | Self::PrivateSetter(id) => Self::Private(id),
            key => key,
        }
    }
}

/// A property that an expression names: `object.key` or `object.#key`.
#[derive(Clone, Copy)]
struct Property<'e, 'a> {
    object: &'e Expression<'a>,
    key: Key<'e>,
}

impl Property<'_, '_> {
    /// The same with the key of its getter.
    fn getter(self) -> Option<Self> {
        let key = self.key.getter()?;
        Some(Self { key, ..self })
    }
}

/// Finds the numbers of private names, by the node of the identifier.
type PrivateIds<'c> = &'c dyn Fn(NodeId) -> Option<usize>;

#[derive(Debug, Clone)]
struct FieldSource<'a> {
    key: Key<'a>,
    /// Its name, without the `#` of a private one.
    name: &'a str,
    /// Whether the class declares it, instead of only assigning it.
    is_declared: bool,
    /// Its definition and initialiser.
    initializer: Option<(NodeId, &'a Expression<'a>)>,
    /// Whether nothing can read it before it is assigned.
    is_definite: bool,
}

/// Finds what an expression always evaluates to.
type FindPrimitive<'c, 'a> = dyn Fn(&Expression<'a>) -> Option<Primitive> + 'c;

/// A type of primitive values that lists store as a Rust type of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Primitive {
    Number,
    Boolean,
    String,
}

/// What a value that is neither nullish nor an instance can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Kinds(u8);

impl Kinds {
    const NONE: Self = Self(0);
    const NUMBER: Self = Self(1);
    const BOOLEAN: Self = Self(2);
    const STRING: Self = Self(4);
    /// Anything.
    const ANY: Self = Self(15);

    fn join(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// What a value can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Ty {
    undefined: bool,
    null: bool,
    /// An instance of this candidate, or a list or object of the kind with this number.
    class: Option<usize>,
    /// Instances of different candidates, which are something else too. Another instance doesn't
    /// change that, so that a type only ever becomes wider.
    is_mixed: bool,
    /// Anything else.
    others: Kinds,
}

impl Ty {
    const OTHER: Self = Self {
        undefined: false,
        null: false,
        class: None,
        is_mixed: false,
        others: Kinds::ANY,
    };
    const NUMBER: Self = Self::of(Kinds::NUMBER);
    const BOOLEAN: Self = Self::of(Kinds::BOOLEAN);
    const STRING: Self = Self::of(Kinds::STRING);
    const UNDEFINED: Self = Self {
        undefined: true,
        null: false,
        class: None,
        is_mixed: false,
        others: Kinds::NONE,
    };
    const NULL: Self = Self {
        undefined: false,
        null: true,
        class: None,
        is_mixed: false,
        others: Kinds::NONE,
    };

    const fn of(others: Kinds) -> Self {
        Self {
            others,
            ..Self::OTHER
        }
    }

    /// Whether it can be neither nullish nor an instance.
    fn has_others(self) -> bool {
        self.others != Kinds::NONE
    }

    /// Whether it can be something else than a Number, an instance or nullish.
    fn is_unknown(self) -> bool {
        self.others.join(Kinds::NUMBER) != Kinds::NUMBER
    }

    /// The type of all it can be, except for `undefined`.
    fn primitive(self) -> Option<Primitive> {
        if self.class.is_some() || self.null {
            return None;
        }
        match self.others {
            Kinds::NUMBER => Some(Primitive::Number),
            Kinds::BOOLEAN => Some(Primitive::Boolean),
            Kinds::STRING => Some(Primitive::String),
            _ => None,
        }
    }

    fn instance(class: usize) -> Self {
        Self {
            class: Some(class),
            ..Self::default()
        }
    }

    fn join(self, other: Self) -> Self {
        let differs = self.class.is_some() && other.class.is_some() && self.class != other.class;
        let is_mixed = self.is_mixed || other.is_mixed || differs;
        Self {
            undefined: self.undefined || other.undefined,
            null: self.null || other.null,
            class: if is_mixed {
                None
            } else {
                self.class.or(other.class)
            },
            is_mixed,
            others: if is_mixed {
                Kinds::ANY
            } else {
                self.others.join(other.others)
            },
        }
    }

    /// Whether `ToNumber` of it can't have an effect or result in a `BigInt`, going by what is
    /// known so far.
    fn is_numeric(self) -> bool {
        self.class.is_none() && !self.is_unknown() && !self.null
    }

    /// Whether it is a Number or `undefined`.
    fn is_number(self) -> bool {
        self.is_numeric() && self.has_others()
    }

    /// Whether something is known of it, and it can't be an instance.
    fn is_value(self) -> bool {
        self.class.is_none() && !self.is_mixed && self != Self::default()
    }

    /// The type of `left operator right`, or of a unary operator's result.
    fn numeric(operator: Option<BinaryOperator>, left: Self, right: Self) -> Self {
        if left == Self::default() || right == Self::default() {
            return Self::default();
        }
        if operator == Some(BinaryOperator::Addition) && [left, right].contains(&Self::STRING) {
            return Self::STRING;
        }
        let is_number = match operator {
            Some(BinaryOperator::ShiftRightZeroFill) => true,
            Some(BinaryOperator::Addition) => left.is_numeric() && right.is_numeric(),
            // A Number can't be mixed with a BigInt.
            _ => left.is_numeric() || right.is_numeric(),
        };
        if is_number { Self::NUMBER } else { Self::OTHER }
    }

    /// The candidate, if it is an instance of that or nullish.
    fn only(self) -> Option<usize> {
        self.class.filter(|_| !self.has_others())
    }

    fn is_nullish(self) -> bool {
        (self.undefined || self.null) && self.class.is_none() && !self.has_others()
    }

    fn nullish_part(self) -> Self {
        Self {
            class: None,
            ..self
        }
    }

    fn object_part(self) -> Self {
        Self {
            undefined: false,
            null: false,
            ..self
        }
    }
}

/// Something that holds values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Slot {
    Variable(Variable),
    /// A field of a candidate, or a property of a kind of object by the number of its name.
    Field(usize, usize),
    /// What a function returns.
    Result(FunctionPlace),
    /// The elements of a kind of list.
    Element(usize),
    /// Whether some objects of a kind lack a property, by the number of its name. It isn't
    /// `undefined` in those, which matters to what spreads them.
    Lacks(usize, usize),
}

impl<'a> Candidate<'a> {
    /// The classes of the module at `place` that could be structs, going by their declarations
    /// alone. `opaque` are the variables that other modules may use as values. `is_simple_frame` says whether a method or initialiser uses nothing else of its caller than
    /// `this`.
    pub fn all(
        place: usize,
        program: &'a Program<'a>,
        opaque: &FxHashSet<SymbolId>,
        scoping: &Scoping,
        imports: &FxHashMap<SymbolId, Variable>,
        private_id: PrivateIds<'_>,
        is_simple_frame: impl Fn(NodeId) -> bool,
    ) -> Vec<Self> {
        program
            .body
            .iter()
            .filter_map(|statement| match statement {
                Statement::ClassDeclaration(class) => Some(class),
                Statement::ExportDeclaration(it) => match &it.declaration {
                    Declaration::ClassDeclaration(class) => Some(class),
                    _ => None,
                },
                _ => None,
            })
            .filter(|class| !is_decorated(class))
            .filter_map(|class| {
                let extends = match &class.heritage {
                    None => None,
                    Some(heritage) => {
                        let Expression::Identifier(id) = &heritage.expression else {
                            return None;
                        };
                        let reference = scoping.get_reference(id.reference_id.get()?);
                        let symbol = reference.symbol_id()?;
                        let imported = imports.get(&symbol).copied();
                        Some(imported.unwrap_or((place, symbol)))
                    }
                };
                Self::new(place, class, extends, private_id)
            })
            .filter(|it| {
                !opaque.contains(&it.symbol)
                    && !scoping.symbol_is_mutated(it.symbol)
                    && it.frames().all(&is_simple_frame)
            })
            .collect()
    }

    /// The functions and field definitions in which `this` is an instance.
    fn frames(&self) -> impl Iterator<Item = NodeId> {
        self.methods
            .iter()
            .map(|(_, function)| *function)
            .chain(self.constructor)
            .map(|function| function.node_id.get())
            .chain(self.initializers().map(|(_, definition, _)| definition))
    }

    /// The initialisers of its fields, with the field's index and definition.
    fn initializers(&self) -> impl Iterator<Item = (usize, NodeId, &'a Expression<'a>)> {
        self.fields.iter().enumerate().filter_map(|(index, field)| {
            let (definition, initializer) = field.initializer?;
            Some((index, definition, initializer))
        })
    }

    fn new(
        module: usize,
        class: &'a Class<'a>,
        extends: Option<Variable>,
        private_id: PrivateIds<'_>,
    ) -> Option<Self> {
        let symbol = class.id.as_ref()?.symbol_id.get()?;
        let mut candidate = Self {
            module,
            symbol,
            class,
            extends,
            is_hidden: false,
            fields: Vec::new(),
            constructor: None,
            methods: Vec::new(),
        };
        for element in &class.body.body {
            match element {
                // Only a type.
                ClassElement::MethodDefinition(it) if it.value.body.is_none() => {}
                ClassElement::MethodDefinition(it) if it.kind.is_constructor() => {
                    candidate.constructor = Some(&it.value);
                }
                ClassElement::MethodDefinition(it) if it.kind.is_method() && !it.r#static => {
                    let (key, _) = static_key(&it.key, private_id)?;
                    candidate.methods.push((key, &it.value));
                }
                ClassElement::MethodDefinition(it) if !it.r#static => {
                    let (key, _) = static_key(&it.key, private_id)?;
                    let key = if it.kind.is_get() {
                        key.getter()
                    } else {
                        key.setter()
                    };
                    candidate.methods.push((key?, &it.value));
                }
                ClassElement::PropertyDefinition(it) if !it.r#static => {
                    let (key, name) = static_key(&it.key, private_id)?;
                    candidate.fields.push(FieldSource {
                        key,
                        name,
                        is_declared: true,
                        initializer: it.value.as_ref().map(|value| (it.node_id.get(), value)),
                        is_definite: false,
                    });
                }
                ClassElement::TSIndexSignature(_) => {}
                _ => return None,
            }
        }
        Some(candidate)
    }

    /// Whether its properties have different names that aren't special.
    fn has_plain_keys(&self) -> bool {
        let mut keys = FxHashSet::default();
        let methods = self.methods.iter().map(|(key, _)| *key);
        let mut all = methods.chain(self.fields.iter().map(|field| field.key));
        let is_plain =
            |key: Key<'_>| !matches!(key.property(), Key::Public("constructor" | "__proto__"));
        all.all(|key| is_plain(key) && keys.insert(key))
            // Only a getter and a setter can share a name.
            && keys.iter().all(|key| *key == key.property() || !keys.contains(&key.property()))
    }

    /// Finds the fields that are assigned before anything else can see the instance, and those
    /// the class doesn't declare. `parent` is the class it extends. Returns whether nothing can
    /// read a private field before the instance has it, which throws, and a constructor calls
    /// that of `parent` first.
    fn find_definite(&mut self, parent: Option<&Self>, private_id: PrivateIds<'_>) -> bool {
        let body = self.constructor.and_then(|it| it.body.as_ref());
        let mut statements = body.map_or(&[][..], |body| &body.statements);
        if parent.is_some()
            && let Some(constructor) = self.constructor
        {
            let Some((_, arguments)) = super_call(constructor) else {
                return false;
            };
            // `this` doesn't exist yet there.
            let mut arguments = arguments.iter();
            let has_no_this = arguments.all(|argument| {
                let argument = argument.as_expression();
                argument.is_some_and(|it| initialize(it, private_id, &mut Vec::new()))
            });
            if !has_no_this {
                return false;
            }
            statements = &statements[1..];
        }
        let mut definite: Vec<(Key<'a>, &'a str)> = Vec::new();
        let mut is_hidden = parent.is_none_or(|it| it.is_hidden);
        for field in &self.fields {
            if let Some((_, initializer)) = field.initializer {
                is_hidden = is_hidden && initialize(initializer, private_id, &mut definite);
                if is_hidden {
                    definite.push((field.key, field.name));
                }
            }
            if !is_hidden && matches!(field.key, Key::Private(_)) {
                return false;
            }
        }
        for statement in statements {
            if !is_hidden {
                break;
            }
            is_hidden = matches!(statement, Statement::ExpressionStatement(it)
                if initialize(&it.expression, private_id, &mut definite));
        }
        self.is_hidden = is_hidden;
        for (key, name) in definite {
            match self.fields.iter_mut().find(|field| field.key == key) {
                Some(field) => field.is_definite = true,
                // Assigning an undeclared private name, like that of a method, throws.
                None if matches!(key, Key::Private(_)) => return false,
                None => self.fields.push(FieldSource {
                    key,
                    name,
                    is_declared: false,
                    initializer: None,
                    is_definite: true,
                }),
            }
        }
        true
    }

    fn name(&self) -> String {
        let id = self.class.id.as_ref();
        id.map_or_else(String::new, |id| id.name.to_string())
    }

    fn field(&self, key: Key<'_>) -> Option<usize> {
        self.fields.iter().position(|field| field.key == key)
    }

    /// Whether it has both a getter and a setter of a property.
    fn has_accessors(&self, key: Key<'_>) -> bool {
        let has = |key: Option<Key<'_>>| key.is_some_and(|key| self.method(key).is_some());
        has(key.getter()) && has(key.setter())
    }

    /// Whether it has a method, getter or setter called `key`.
    fn has_code(&self, key: Key<'_>) -> bool {
        let mut methods = self.methods.iter();
        methods.any(|(method, _)| method.property() == key.property())
    }

    fn method(&self, key: Key<'_>) -> Option<&'a Function<'a>> {
        self.methods
            .iter()
            .find_map(|(method, function)| (*method == key).then_some(*function))
    }
}

/// Whether an expression that runs while an instance is made only uses `this` to assign fields,
/// which are added to `definite`, and to read those.
fn initialize<'a>(
    expression: &'a Expression<'a>,
    private_id: PrivateIds<'_>,
    definite: &mut Vec<(Key<'a>, &'a str)>,
) -> bool {
    struct Uses<'d, 'a> {
        definite: &'d [(Key<'a>, &'a str)],
        private_id: PrivateIds<'d>,
        found: bool,
    }
    impl Uses<'_, '_> {
        fn is_definite(&self, object: &Expression<'_>, key: Key<'_>) -> bool {
            matches!(object, Expression::ThisExpression(_))
                && self.definite.iter().any(|(other, _)| *other == key)
        }
    }
    impl<'a> Visit<'a> for Uses<'_, 'a> {
        fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
            if !self.is_definite(&it.object, Key::Public(&it.property.name)) {
                walk::walk_static_member_expression(self, it);
            }
        }

        fn visit_private_field_expression(&mut self, it: &PrivateFieldExpression<'a>) {
            let key = (self.private_id)(it.field.node_id.get()).map(Key::Private);
            if !key.is_some_and(|key| self.is_definite(&it.object, key)) {
                walk::walk_private_field_expression(self, it);
            }
        }

        fn visit_this_expression(&mut self, _: &ThisExpression) {
            self.found = true;
        }

        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    }
    if let Expression::AssignmentExpression(it) = expression
        && it.operator == AssignmentOperator::Assign
    {
        let target = match &it.left {
            AssignmentTarget::StaticMemberExpression(member) => {
                let name = member.property.name.as_str();
                Some((&member.object, Key::Public(name), name))
            }
            AssignmentTarget::PrivateFieldExpression(member) => {
                let id = private_id(member.field.node_id.get());
                id.map(|id| (&member.object, Key::Private(id), member.field.name.as_str()))
            }
            _ => None,
        };
        if let Some((Expression::ThisExpression(_), key, name)) = target {
            let is_hidden = initialize(&it.right, private_id, definite);
            if is_hidden {
                definite.push((key, name));
            }
            return is_hidden;
        }
    }
    let mut uses = Uses {
        definite,
        private_id,
        found: false,
    };
    uses.visit_expression(expression);
    !uses.found
}

/// The key that a class element's name is, and its text.
fn static_key<'a>(
    key: &'a PropertyKey<'a>,
    private_id: PrivateIds<'_>,
) -> Option<(Key<'a>, &'a str)> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some((Key::Public(&id.name), &id.name)),
        PropertyKey::PrivateIdentifier(id) => {
            Some((Key::Private(private_id(id.node_id.get())?), &id.name))
        }
        _ => None,
    }
}

/// Finds the structs of the program, and what each module has of them.
pub fn find<'a>(mut context: Context<'_, 'a>) -> (Vec<Struct>, Vec<(Structs, FieldValues<'a>)>) {
    let candidates = std::mem::take(&mut context.candidates);
    (context.candidates, context.families) = families::find(candidates, &context.modules);
    let context = &context;
    let mut all = Vec::new();
    let mut found = Vec::new();
    found.resize_with(context.modules.len(), Default::default);
    for modules in linked_modules(context) {
        find_in(context, &modules, &mut all, &mut found);
    }
    let mut open: Vec<usize> = (0..all.len()).collect();
    // What a shared one holds is as public as it is.
    while let Some(index) = open.pop() {
        let it: &Struct = &all[index];
        let (module, is_shared) = (it.module, it.is_shared);
        let held: Vec<usize> = it.fields.iter().filter_map(Field::held).collect();
        for held in held {
            let it = &mut all[held];
            if !it.is_shared && (is_shared || it.module != module) {
                it.is_shared = true;
                open.push(held);
            }
        }
    }
    (all, found)
}

/// Divides the modules into those that use variables of each other.
fn linked_modules(context: &Context<'_, '_>) -> Vec<Vec<usize>> {
    let count = context.modules.len();
    let mut linked = vec![Vec::new(); count];
    for (place, module) in context.modules.iter().enumerate() {
        for &(other, _) in module.imports.values() {
            linked[place].push(other);
            linked[other].push(place);
        }
    }
    let mut seen = vec![false; count];
    let mut groups = Vec::new();
    for start in 0..count {
        let mut group = Vec::new();
        let mut open = vec![start];
        while let Some(next) = open.pop() {
            if !std::mem::replace(&mut seen[next], true) {
                group.push(next);
                open.extend(&linked[next]);
            }
        }
        if !group.is_empty() {
            group.sort_unstable();
            groups.push(group);
        }
    }
    groups
}

/// Finds the structs of modules that no others are linked to.
fn find_in<'a>(
    context: &Context<'_, 'a>,
    modules: &[usize],
    all: &mut Vec<Struct>,
    found: &mut [(Structs, FieldValues<'a>)],
) {
    let count = context.candidates.len();
    let mut literals = Literals::default();
    if !context.changes.arrays {
        for &module in modules {
            literals.module = module;
            literals.visit_program(context.modules[module].program);
        }
    }
    let candidates = context.candidates.iter();
    let mut dropped: Vec<bool> = candidates.map(|it| !modules.contains(&it.module)).collect();
    dropped.resize(count + literals.records.len(), false);
    while dropped.contains(&false) {
        let mut walker = Walker::new(context, modules, &literals, &mut dropped);
        walker.solve();
        if !walker.has_dropped {
            walker.finish(all, found);
            return;
        }
    }
}

/// Numbers the array and object literals that could be lists and structs.
#[derive(Default)]
struct Literals<'a> {
    /// The module this goes through.
    module: usize,
    by_node: FxHashMap<(usize, NodeId), usize>,
    /// The module of each literal.
    modules: Vec<usize>,
    /// For each object literal the numbers of its properties' names, and `None` for arrays.
    records: Vec<Option<Vec<usize>>>,
    /// The names of properties.
    names: Vec<&'a str>,
    by_name: FxHashMap<&'a str, usize>,
}

impl<'a> Literals<'a> {
    fn add(&mut self, node: NodeId, record: Option<Vec<usize>>) {
        let place = (self.module, node);
        self.by_node.insert(place, self.records.len());
        self.modules.push(self.module);
        self.records.push(record);
    }

    /// The numbers of the properties' names, if they are all plain and different. What the
    /// literal spreads is left to [`Walker::walk_object`].
    fn record(&mut self, it: &ObjectExpression<'a>) -> Option<Vec<usize>> {
        let mut record = Vec::new();
        for part in parts(it)? {
            let Part::Property(name, _) = part else {
                continue;
            };
            let next = self.names.len();
            let number = *self.by_name.entry(name).or_insert(next);
            if number == next {
                self.names.push(name);
            }
            if record.contains(&number) {
                return None;
            }
            record.push(number);
        }
        Some(record)
    }
}

/// Whether this can be `new Array(length)`. If `Array` is a variable, then what it holds is no
/// global, which [`Walker::made`] checks.
fn is_new_array(it: &NewExpression<'_>) -> bool {
    matches!(&it.callee, Expression::Identifier(id) if id.name == "Array")
        && matches!(&it.arguments[..], [length] if length.as_expression().is_some())
}

impl<'a> Visit<'a> for Literals<'a> {
    fn visit_array_expression(&mut self, it: &ArrayExpression<'a>) {
        if it.elements.iter().all(|it| !it.is_elision()) {
            self.add(it.node_id.get(), None);
        }
        walk::walk_array_expression(self, it);
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        if is_new_array(it) {
            self.add(it.node_id.get(), None);
        }
        walk::walk_new_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if Callback::of(it).is_some_and(|it| it.method == ListMethod::Map) {
            self.add(it.node_id.get(), None);
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_object_expression(&mut self, it: &ObjectExpression<'a>) {
        if let Some(record) = self.record(it) {
            self.add(it.node_id.get(), Some(record));
        }
        walk::walk_object_expression(self, it);
    }
}

/// A part of an object literal.
#[derive(Debug, Clone, Copy)]
pub enum Part<'e, 'a> {
    Property(&'a str, &'e Expression<'a>),
    Spread(&'e Expression<'a>),
}

/// The parts of an object literal, if they are all `name: value` with names that
/// `Object.prototype` doesn't have, or `...value`.
pub fn parts<'e, 'a>(it: &'e ObjectExpression<'a>) -> Option<Vec<Part<'e, 'a>>> {
    let property = |property: &'e ObjectPropertyKind<'a>| match property {
        ObjectPropertyKind::ObjectProperty(it) => match &it.key {
            PropertyKey::StaticIdentifier(key) if !is_inherited(&key.name) => {
                Some(Part::Property(key.name.as_str(), &it.value))
            }
            _ => None,
        },
        ObjectPropertyKind::SpreadProperty(it) => Some(Part::Spread(&it.argument)),
        ObjectPropertyKind::MethodProperty(_) => None,
    };
    it.properties.iter().map(property).collect()
}

/// Whether every object has a property with this name.
fn is_inherited(name: &str) -> bool {
    name.starts_with("__")
        || matches!(
            name,
            "constructor"
                | "hasOwnProperty"
                | "isPrototypeOf"
                | "propertyIsEnumerable"
                | "toLocaleString"
                | "toString"
                | "valueOf"
        )
}

/// Goes through modules, repeatedly, and through those functions of the candidates that they
/// call.
struct Walker<'w, 'c, 'a> {
    context: &'w Context<'c, 'a>,
    /// The modules it goes through.
    modules: &'w [usize],
    /// The one this is in.
    module: usize,
    /// The array and object literals. Their numbers follow those of the candidates.
    literals: &'w Literals<'a>,
    /// For each literal, one of the same kind, or itself if it stands for the kind.
    kinds: RefCell<Vec<usize>>,
    /// The properties of all objects of a kind, by the literal that stands for it.
    records: RefCell<Vec<Option<Vec<usize>>>>,
    /// Whether kinds turned out to be the same.
    has_merged: Cell<bool>,
    /// The types of member expressions and calls, which chains of them ask for again and again,
    /// as long as what they depend on doesn't change.
    known: RefCell<FxHashMap<(usize, NodeId), Ty>>,
    /// The kinds of the literals that are evaluated, in order.
    evaluated: Vec<usize>,
    /// The lists that hold both instances and something else.
    mixed: Vec<usize>,
    /// Which candidates and literals turned out not to be structs.
    dropped: &'w mut Vec<bool>,
    has_dropped: bool,
    by_symbol: FxHashMap<Variable, usize>,
    slots: FxHashMap<Slot, Ty>,
    /// The candidates that are constructed, those that they extend too, and their methods that
    /// are called, in order.
    constructed: Vec<usize>,
    used: Vec<usize>,
    called: Vec<(usize, &'a Function<'a>)>,
    has_changed: bool,
    /// Whether the types are final, and what uses them is checked.
    is_checking: bool,
    /// The candidate whose method or initialiser this is in.
    this: Option<usize>,
    /// The function whose result callers get directly.
    function: Option<NodeId>,
    /// What those do with it.
    results: Results,
    /// Around code whose `return`s don't leave the Rust function they are in.
    is_guarded: bool,
    /// The types of expressions, by their module and node.
    types: FxHashMap<(usize, NodeId), Ty>,
    /// The calls in each module.
    calls: Vec<(usize, NodeId, FunctionPlace)>,
    /// The functions that only lists' methods call.
    callbacks: Vec<FunctionPlace>,
    /// What each module gives fields.
    values: Vec<(usize, usize, usize, Assigned<'a>)>,
    /// In each module, the classes that `new` makes instances of, and the ones `super(…)` is in.
    made: Vec<(usize, NodeId, usize)>,
    super_calls: Vec<(usize, NodeId, usize)>,
    /// The `instanceof`s in each module, with the class on the left, if any, and that on the
    /// right.
    tests: Vec<(usize, NodeId, Option<usize>, usize)>,
    /// The calls in each module that can run several methods.
    dispatches: Vec<(usize, NodeId, Dispatch)>,
}

impl<'w, 'c, 'a> Walker<'w, 'c, 'a> {
    fn new(
        context: &'w Context<'c, 'a>,
        modules: &'w [usize],
        literals: &'w Literals<'a>,
        dropped: &'w mut Vec<bool>,
    ) -> Self {
        let by_symbol = context.candidates.iter().enumerate();
        let by_symbol = by_symbol
            .filter(|(index, _)| !dropped[*index])
            .map(|(index, it)| ((it.module, it.symbol), index))
            .collect();
        Self {
            context,
            modules,
            module: 0,
            literals,
            kinds: RefCell::new((0..literals.records.len()).collect()),
            records: RefCell::new(literals.records.clone()),
            has_merged: Cell::new(false),
            known: RefCell::default(),
            evaluated: Vec::new(),
            mixed: Vec::new(),
            dropped,
            has_dropped: false,
            by_symbol,
            slots: FxHashMap::default(),
            constructed: Vec::new(),
            used: Vec::new(),
            called: Vec::new(),
            has_changed: false,
            is_checking: false,
            this: None,
            function: None,
            results: Results::Value,
            is_guarded: false,
            types: FxHashMap::default(),
            calls: Vec::new(),
            callbacks: Vec::new(),
            values: Vec::new(),
            made: Vec::new(),
            super_calls: Vec::new(),
            tests: Vec::new(),
            dispatches: Vec::new(),
        }
    }

    /// The module this is in.
    fn here(&self) -> &'w ModuleContext<'c, 'a> {
        &self.context.modules[self.module]
    }

    fn solve(&mut self) {
        loop {
            self.has_changed = false;
            self.pass();
            if self.has_merged.take() {
                self.merge_slots();
            } else if !self.has_changed && !self.fill_empty() {
                break;
            }
        }
        self.is_checking = true;
        self.pass();
        if !self.has_dropped {
            for list in std::mem::take(&mut self.mixed) {
                self.drop_literal(list);
            }
        }
    }

    /// Has lists that are always empty be of Numbers, as any type will do.
    fn fill_empty(&mut self) -> bool {
        let first = self.context.candidates.len();
        for literal in first..self.dropped.len() {
            let list = self.kind(literal);
            if self.is_list(list) && self.slot(Slot::Element(list)) == Ty::default() {
                self.join(Slot::Element(list), Ty::NUMBER);
            }
        }
        self.has_changed
    }

    /// The number that stands for a class or kind of literal.
    fn kind(&self, class: usize) -> usize {
        let Some(mut list) = class.checked_sub(self.context.candidates.len()) else {
            return class;
        };
        let kinds = self.kinds.borrow();
        while kinds[list] != list {
            list = kinds[list];
        }
        list + self.context.candidates.len()
    }

    fn canonical(&self, ty: Ty) -> Ty {
        Ty {
            class: ty.class.map(|class| self.kind(class)),
            ..ty
        }
    }

    /// Whether what has the type `value` stays an instance where only what has type `holds` is.
    fn fits(&self, value: Ty, holds: Ty) -> bool {
        let root = |class| self.context.families.root(class);
        value.class.map(root) == holds.only().map(root)
    }

    /// The type of what is of one of two types. Lists are of the same kind then, and objects.
    /// Of two classes in a family it is the closest that they both extend.
    fn either(&self, a: Ty, b: Ty) -> Ty {
        let (a, b) = (self.canonical(a), self.canonical(b));
        let count = self.context.candidates.len();
        if let (Some(one), Some(other)) = (a.class, b.class)
            && one != other
            && one < count
            && other < count
            && let Some(class) = self.context.families.shared(one, other)
        {
            let class = Some(class);
            return Ty { class, ..a }.join(Ty { class, ..b });
        }
        if let (Some(from), Some(to)) = (a.class, b.class)
            && from != to
            && from >= count
            && to >= count
            && self.is_list(from) == self.is_list(to)
        {
            let mut records = self.records.borrow_mut();
            if let Some(names) = records[from - count].take()
                && let Some(all) = &mut records[to - count]
            {
                all.extend(
                    names
                        .into_iter()
                        .filter(|name| !all.contains(name))
                        .collect::<Vec<_>>(),
                );
            }
            self.kinds.borrow_mut()[from - count] = to - count;
            self.has_merged.set(true);
            self.known.borrow_mut().clear();
            return self.canonical(a).join(b);
        }
        a.join(b)
    }

    /// Whether the kind with this number is one of lists, not of objects.
    fn is_list(&self, kind: usize) -> bool {
        let literal = kind.checked_sub(self.context.candidates.len());
        literal.is_some_and(|literal| self.literals.records[literal].is_none())
    }

    /// The names of the properties of a kind of object.
    fn names(&self, kind: usize) -> Option<Vec<usize>> {
        let literal = kind.checked_sub(self.context.candidates.len())?;
        self.records.borrow()[literal].clone()
    }

    /// Has the slots use the numbers that stand for kinds, after some became the same.
    fn merge_slots(&mut self) {
        for (slot, ty) in std::mem::take(&mut self.slots) {
            let slot = match slot {
                Slot::Element(list) => Slot::Element(self.kind(list)),
                Slot::Field(class, field) => Slot::Field(self.kind(class), field),
                Slot::Lacks(kind, name) => Slot::Lacks(self.kind(kind), name),
                slot => slot,
            };
            self.join(slot, ty);
        }
    }

    fn pass(&mut self) {
        for &module in self.modules {
            self.module = module;
            self.visit_program(self.here().program);
        }
        let mut index = 0;
        while let Some(&class) = self.used.get(index) {
            index += 1;
            let candidate = &self.context.candidates[class];
            let root = self.context.families.root(class);
            self.module = candidate.module;
            self.this = Some(class);
            for field in &candidate.fields {
                let Some(slot) = self.context.families.slot(root, field.key) else {
                    continue;
                };
                if !field.is_definite {
                    self.join(Slot::Field(root, slot), Ty::UNDEFINED);
                    self.value(root, slot, Assigned::Undefined);
                }
                if let Some((_, initializer)) = field.initializer {
                    self.flow(initializer, Slot::Field(root, slot));
                }
            }
            self.this = None;
            if let Some(constructor) = candidate.constructor {
                self.run(class, constructor);
            }
        }
        let mut index = 0;
        while let Some(&(class, method)) = self.called.get(index) {
            index += 1;
            self.run(class, method);
        }
    }

    /// Goes through a method or constructor.
    fn run(&mut self, class: usize, function: &'a Function<'a>) {
        self.module = self.context.candidates[class].module;
        self.this = Some(class);
        self.enter(function);
        self.this = None;
    }

    /// Goes through a function's body.
    fn enter(&mut self, function: &Function<'a>) {
        let id = function.node_id.get();
        let place = (self.module, id);
        let direct = self.here().direct.get(&id);
        // Methods of other classes are called through their objects.
        let known = direct.filter(|it| self.this.is_some() || !it.needs_object);
        if let Some(direct) = direct
            && known.is_none()
        {
            for parameter in direct.parameters() {
                self.join(Slot::Variable((self.module, *parameter)), Ty::OTHER);
            }
        }
        let outer = std::mem::replace(&mut self.function, known.map(|_| id));
        let results = std::mem::replace(&mut self.results, Results::Value);
        let was_guarded = std::mem::replace(&mut self.is_guarded, false);
        if known.is_some_and(|it| it.can_complete) {
            self.join(Slot::Result(place), Ty::UNDEFINED);
        }
        self.visit_formal_parameters(&function.params);
        if let Some(body) = &function.body {
            self.visit_function_body(body);
        }
        self.function = outer;
        self.results = results;
        self.is_guarded = was_guarded;
    }

    /// Adds the structs to `all`, and what each module has of them to `found`.
    fn finish(mut self, all: &mut Vec<Struct>, found: &mut [(Structs, FieldValues<'a>)]) {
        let mut ids: FxHashMap<usize, StructId> = FxHashMap::default();
        self.evaluated.sort_unstable();
        self.evaluated.dedup();
        let families = &self.context.families;
        let mut roots = Vec::new();
        for class in &self.constructed {
            let root = families.root(*class);
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        for &class in roots.iter().chain(&self.evaluated) {
            ids.insert(class, StructId(all.len() + ids.len()));
        }
        // One that is never constructed has no instances.
        let instance = |ty: Ty| {
            Some(InstanceType {
                of: *ids.get(&families.root(ty.only()?))?,
                is_nullable: ty.undefined || ty.null,
            })
        };
        // The number of a class among those of its struct.
        let number = |class: usize| {
            let mut members = families.members(families.root(class)).iter();
            members.position(|it| *it == class).unwrap_or_default()
        };
        for &root in &roots {
            for &class in families.members(root) {
                let candidate = &self.context.candidates[class];
                let structs = &mut found[candidate.module].0;
                let node = candidate.class.node_id.get();
                structs.by_class.insert(node, (ids[&root], number(class)));
                structs.classes.insert(candidate.symbol);
            }
            all.push(self.class_struct(root, instance));
        }
        for &(module, node, class) in &self.made {
            found[module].0.made.insert(node, number(class));
        }
        for &(module, node, class) in &self.super_calls {
            let of = (ids[&families.root(class)], number(class));
            found[module].0.super_calls.insert(node, of);
        }
        for &(module, node, left, right) in &self.tests {
            let is_known = |left: &usize| families.root(*left) == families.root(right);
            let test = if let Some(left) = left.filter(is_known) {
                let mut all = families.below(left);
                if all.all(|it| families.line(it).any(|it| it == right)) {
                    InstanceTest::Always
                } else {
                    InstanceTest::Classes(families.below(right).map(number).collect())
                }
            } else {
                InstanceTest::Never
            };
            found[module].0.tests.insert(node, test);
        }
        for (module, node, targets) in std::mem::take(&mut self.dispatches) {
            let targets = targets.into_iter().map(|(classes, function)| {
                let classes = classes.into_iter().map(number).collect();
                (classes, function)
            });
            found[module].0.dispatches.insert(node, targets.collect());
        }
        for &kind in &self.evaluated {
            all.push(self.literal_struct(kind, instance));
        }
        for &class in self.by_symbol.values() {
            if !ids.contains_key(&families.root(class)) {
                let candidate = &self.context.candidates[class];
                let node = candidate.class.node_id.get();
                let structs = &mut found[candidate.module].0;
                structs.unused.insert(node, candidate.symbol);
            }
        }
        let use_in = |module: usize, ty: InstanceType, all: &mut Vec<Struct>| {
            let it = &mut all[ty.of.0];
            it.is_shared |= it.module != module;
        };
        for (slot, ty) in &self.slots {
            let Some(ty) = instance(*ty) else { continue };
            match slot {
                Slot::Variable((module, symbol)) => {
                    use_in(*module, ty, all);
                    let is_shared = &self.context.modules[*module].is_shared;
                    all[ty.of.0].is_captured |= is_shared(*symbol);
                    found[*module].0.variables.insert(*symbol, ty);
                }
                Slot::Result((module, function)) => {
                    use_in(*module, ty, all);
                    found[*module].0.returns.insert(*function, ty);
                }
                Slot::Field(..) | Slot::Element(_) | Slot::Lacks(..) => {}
            }
        }
        for ((module, node), ty) in std::mem::take(&mut self.types) {
            if let Some(ty) = instance(ty) {
                use_in(module, ty, all);
                found[module].0.types.insert(node, ty);
            }
        }
        for &(module, call, function) in &self.calls {
            found[module].0.calls.push((call, function));
        }
        for &(module, function) in &self.callbacks {
            found[module].0.callbacks.insert(function);
        }
        for &(module, class, field, value) in &self.values {
            let index = self
                .names(class)
                .and_then(|names| names.iter().position(|name| *name == field));
            let value = (ids[&class], index.unwrap_or(field), value);
            found[module].1.push(value);
        }
    }

    /// The struct for a class and all that extend it. `instance` gives the types of instances.
    fn class_struct(&self, root: usize, instance: impl Fn(Ty) -> Option<InstanceType>) -> Struct {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        let fields = families.fields(root).iter().enumerate();
        let fields = fields.map(|(index, (key, name))| {
            let ty = self.slots.get(&Slot::Field(root, index)).copied();
            Field {
                name: match key {
                    Key::Public(name) => (*name).to_owned(),
                    _ => format!("#{name}"),
                },
                ty: ty.and_then(&instance).map_or(Type::Unknown, Type::Instance),
                is_link: false,
            }
        });
        let members = families.members(root);
        let classes = members.iter().map(|&class| {
            let candidate = &candidates[class];
            let methods = self.called.iter().filter(|(of, _)| *of == class);
            let parent = families.parent(class);
            let runs = families.constructor(candidates, class);
            StructClass {
                name: candidate.name(),
                module: candidate.module,
                parent: parent.and_then(|it| members.iter().position(|other| *other == it)),
                is_used: self.used.contains(&class),
                is_constructed: self.constructed.contains(&class),
                constructor: candidate.constructor.map(|it| it.node_id.get()),
                runs: runs.map(|(owner, function)| self.place(owner, function)),
                methods: methods.map(|(_, method)| method.node_id.get()).collect(),
                has_initializers: candidate.initializers().next().is_some(),
                frames: candidate.frames().collect(),
            }
        });
        let module = candidates[root].module;
        let mut all = members.iter().map(|class| &candidates[*class]);
        Struct {
            name: candidates[root].name(),
            module,
            is_shared: all.clone().any(|it| it.module != module),
            classes: classes.collect(),
            is_list: false,
            fields: fields.collect(),
            is_cyclic: false,
            is_captured: all.any(|it| {
                let shares_this = &self.context.modules[it.module].shares_this;
                it.frames().any(shares_this)
            }),
        }
    }

    /// The struct for a kind of literal.
    fn literal_struct(&self, kind: usize, instance: impl Fn(Ty) -> Option<InstanceType>) -> Struct {
        let field = |name: &str, slot: Slot, other: Type| Field {
            name: name.to_owned(),
            ty: instance(self.slot(slot)).map_or(other, Type::Instance),
            is_link: false,
        };
        let names = self.names(kind);
        let fields = if let Some(names) = &names {
            let property = |&name: &usize| {
                let slot = Slot::Field(kind, name);
                field(self.literals.names[name], slot, Type::Unknown)
            };
            names.iter().map(property).collect()
        } else {
            let slot = Slot::Element(kind);
            let element = self.slot(slot);
            let others = match (element.primitive(), element.undefined) {
                (Some(Primitive::Number), false) => Type::Number,
                (Some(Primitive::Number), true) => Type::OptionalNumber,
                (Some(Primitive::Boolean), false) => Type::Boolean,
                (Some(Primitive::Boolean), true) => Type::OptionalBoolean,
                (Some(Primitive::String), false) => Type::String,
                (Some(Primitive::String), true) => Type::OptionalString,
                (None, _) => Type::Any,
            };
            vec![field("elements", slot, others)]
        };
        Struct {
            name: if names.is_some() { "Object" } else { "List" }.to_owned(),
            module: self.literals.modules[kind - self.context.candidates.len()],
            is_shared: false,
            classes: Vec::new(),
            is_list: names.is_none(),
            fields,
            is_cyclic: false,
            is_captured: false,
        }
    }

    fn drop_class(&mut self, class: Option<usize>) {
        let Some(class) = class.map(|class| self.kind(class)) else {
            return;
        };
        self.known.borrow_mut().clear();
        let count = self.context.candidates.len();
        if class < count {
            for &class in self
                .context
                .families
                .members(self.context.families.root(class))
            {
                self.has_dropped |= !self.dropped[class];
                self.dropped[class] = true;
            }
            return;
        }
        let element = self.slot(Slot::Element(class));
        if element.is_mixed || element.class.is_some() && element.has_others() {
            // It can hold any values once the instances among them are objects.
            self.mixed.push(class);
        } else {
            self.drop_literal(class);
        }
    }

    fn drop_literal(&mut self, kind: usize) {
        for literal in self.context.candidates.len()..self.dropped.len() {
            if self.kind(literal) == kind {
                self.has_dropped |= !self.dropped[literal];
                self.dropped[literal] = true;
            }
        }
    }

    /// The kind of list that is all that an expression can evaluate to besides `null` and
    /// `undefined`.
    fn list(&self, expression: &Expression<'a>) -> Option<usize> {
        let class = self.ty(expression).only()?;
        self.is_list(class).then_some(class)
    }

    /// The kind of list or object that a literal makes.
    fn made(&self, literal: NodeId) -> Option<usize> {
        let number = self.literals.by_node.get(&(self.module, literal))?;
        let literal = self.context.candidates.len() + number;
        (!self.dropped[literal]).then(|| self.kind(literal))
    }

    /// The kind of list that `new Array(length)` makes.
    fn new_list(&self, it: &NewExpression<'a>) -> Option<usize> {
        let Expression::Identifier(callee) = &it.callee else {
            return None;
        };
        let list = self.made(it.node_id.get())?;
        let length = self.ty(it.arguments.first()?.as_expression()?);
        let is_number = length == Ty::NUMBER || length == Ty::default();
        (self.symbol(callee).is_none() && is_number).then_some(list)
    }

    /// The list whose method a call calls, and that method.
    fn list_call(&self, it: &CallExpression<'a>) -> Option<(usize, ListMethod)> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let method = ListMethod::named(&member.property.name)?;
        let list = self.list(&member.object)?;
        if method == ListMethod::Sort && it.arguments.is_empty() && !it.optional {
            return Some((list, method));
        }
        if method.callback().is_some() {
            return self.callback(it).map(|_| (list, method));
        }
        let items = method.items(&it.arguments);
        let has_right_items = items.iter().all(|it| match it {
            Argument::SpreadElement(it) => self.is_spreadable(&it.argument),
            _ => true,
        });
        let others = it.arguments.len() - items.len();
        let others = it.arguments[..others].iter();
        let arguments: Option<Vec<_>> = others.map(|it| it.as_expression()).collect();
        let arguments = arguments?;
        let is_index = |it: &&Expression<'a>| {
            let ty = self.ty(it);
            ty.is_number() || ty == Ty::default()
        };
        let has_right_arguments = match method {
            ListMethod::Push | ListMethod::Unshift => has_right_items,
            ListMethod::Splice => {
                has_right_items && !arguments.is_empty() && arguments.iter().all(is_index)
            }
            // It adds `null` and `undefined`.
            ListMethod::Concat => arguments
                .iter()
                .all(|it| self.list(it).is_none() || !self.ty(it).null),
            ListMethod::Pop | ListMethod::Shift | ListMethod::Reverse => arguments.is_empty(),
            ListMethod::At => arguments.len() == 1 && arguments.iter().all(is_index),
            ListMethod::Slice => arguments.len() <= 2 && arguments.iter().all(is_index),
            ListMethod::Fill | ListMethod::IndexOf | ListMethod::Includes => arguments.len() == 1,
            ListMethod::Join => {
                let is_text = |it: &Expression<'a>| matches!(it, Expression::StringLiteral(it) if it.value.as_str().is_some());
                let element = self.slot(Slot::Element(list));
                (element == Ty::default() || element.is_value())
                    && arguments.len() <= 1
                    && arguments.iter().all(|it| is_text(it))
            }
            _ => false,
        };
        (!it.optional && has_right_arguments).then_some((list, method))
    }

    /// Whether an expression evaluates to a list, or to `null` or `undefined`, as far as is known.
    fn is_spreadable(&self, it: &Expression<'a>) -> bool {
        self.ty(it) == Ty::default() || self.list(it).is_some()
    }

    /// The function that a call passes to a method of arrays, if that can be a closure.
    fn callback<'e>(&self, it: &'e CallExpression<'a>) -> Option<Callback<'e, 'a>> {
        let callback = Callback::of(it)?;
        let direct = &self.here().direct;
        direct
            .contains_key(&callback.function.node_id())
            .then_some(callback)
    }

    /// The list whose element a member expression reads or assigns.
    fn element(&self, it: &ComputedMemberExpression<'a>) -> Option<usize> {
        let list = self.list(&it.object)?;
        let index = self.ty(&it.expression);
        (index.is_number() || index == Ty::default()).then_some(list)
    }

    /// The variable that an identifier refers to, which can be another module's.
    fn symbol(&self, id: &IdentifierReference<'a>) -> Option<Variable> {
        let here = self.here();
        let reference = here.scoping.get_reference(id.reference_id.get()?);
        let symbol = reference.symbol_id()?;
        let imported = here.imports.get(&symbol).copied();
        Some(imported.unwrap_or((self.module, symbol)))
    }

    /// Whether every value of a variable is in the source, where this sees it.
    fn is_tracked(&self, (module, symbol): Variable) -> bool {
        (self.context.modules[module].tracked)(symbol)
    }

    fn slot(&self, slot: Slot) -> Ty {
        self.canonical(self.slots.get(&slot).copied().unwrap_or_default())
    }

    fn join(&mut self, slot: Slot, ty: Ty) {
        let current = self.slot(slot);
        let joined = self.either(current, ty);
        if joined != current {
            self.has_changed = true;
            self.slots.insert(slot, joined);
            self.known.borrow_mut().clear();
        }
    }

    /// Notes what a field that may not hold an instance is given.
    fn value(&mut self, class: usize, field: usize, value: Assigned<'a>) {
        if self.is_checking {
            self.values.push((self.module, class, field, value));
        }
    }

    /// `expression`'s value goes to `slot`.
    fn flow(&mut self, expression: &Expression<'a>, slot: Slot) {
        let is_tracked = match slot {
            Slot::Variable(variable) => self.is_tracked(variable),
            _ => true,
        };
        if !is_tracked {
            self.visit_expression(expression);
            return;
        }
        let ty = self.ty(expression);
        self.join(slot, ty);
        self.walk(expression);
        if self.is_checking {
            let holds = self.slot(slot);
            if ty.class.is_some() && !self.fits(ty, holds) {
                self.drop_class(ty.class);
            }
            // Something this knows nothing of, as nothing calls what it depends on.
            if ty == Ty::default() {
                self.drop_class(holds.class);
                if let Slot::Element(list) = slot {
                    self.drop_class(Some(list));
                }
            }
            if let Slot::Field(class, field) = slot {
                let expression = self.alloc(expression);
                self.value(class, field, Assigned::Value(expression));
            }
        }
    }

    /// The value of `expression` is one of those that `whole`, a use as a value, can have.
    fn part(&mut self, expression: &Expression<'a>, whole: Ty) {
        self.walk(expression);
        let ty = self.ty(expression);
        if self.is_checking && ty.class.is_some() && !self.fits(ty, whole) {
            self.drop_class(ty.class);
        }
    }

    fn public<'e>(it: &'e StaticMemberExpression<'a>) -> Property<'e, 'a> {
        Property {
            object: &it.object,
            key: Key::Public(&it.property.name),
        }
    }

    fn private<'e>(&self, it: &'e PrivateFieldExpression<'a>) -> Option<Property<'e, 'a>> {
        Some(Property {
            object: &it.object,
            key: Key::Private((self.here().private_id)(it.field.node_id.get())?),
        })
    }

    /// The property that a member expression reads.
    fn property<'e>(&self, it: &'e Expression<'a>) -> Option<Property<'e, 'a>> {
        match it {
            Expression::StaticMemberExpression(it) => Some(Self::public(it)),
            Expression::PrivateFieldExpression(it) => self.private(it),
            _ => None,
        }
    }

    /// The property that an assignment assigns.
    fn target<'e>(&self, it: &'e AssignmentTarget<'a>) -> Option<Property<'e, 'a>> {
        match it {
            AssignmentTarget::StaticMemberExpression(it) => Some(Self::public(it)),
            AssignmentTarget::PrivateFieldExpression(it) => self.private(it),
            _ => None,
        }
    }

    /// The property that `++` or `--` updates.
    fn updated<'e>(&self, it: &'e SimpleAssignmentTarget<'a>) -> Option<Property<'e, 'a>> {
        match it {
            SimpleAssignmentTarget::StaticMemberExpression(it) => Some(Self::public(it)),
            SimpleAssignmentTarget::PrivateFieldExpression(it) => self.private(it),
            _ => None,
        }
    }

    /// A field of a candidate or kind of object, or `None` for other properties.
    fn field(&self, it: Property<'_, 'a>) -> Option<(usize, usize)> {
        let class = self.ty(it.object).only()?;
        if let Some(names) = self.names(class) {
            let Key::Public(name) = it.key else {
                return None;
            };
            let name = *self.literals.by_name.get(name)?;
            return names.contains(&name).then_some((class, name));
        }
        let families = &self.context.families;
        self.context.candidates.get(class)?;
        let (field, _) = families.field(&self.context.candidates, class, it.key)?;
        Some((families.root(class), field))
    }

    /// Notes that a property is `undefined` if only some of the classes that `it.object` can be
    /// an instance of have it.
    fn may_lack(&mut self, it: Property<'_, 'a>) {
        let candidates = &self.context.candidates;
        if let Some(class) = self.ty(it.object).only()
            && class < candidates.len()
            && let Some((field, true)) = self.context.families.field(candidates, class, it.key)
        {
            let root = self.context.families.root(class);
            self.join(Slot::Field(root, field), Ty::UNDEFINED);
            self.value(root, field, Assigned::Undefined);
        }
    }

    /// The methods of candidates that a call can run, by the class of the instance. Classes that
    /// nothing makes instances of aren't among them.
    fn methods(&self, it: &CallExpression<'a>) -> Option<Vec<Target<'a>>> {
        if it.optional {
            return None;
        }
        self.targets(self.property(&it.callee)?, &it.arguments)
    }

    /// The getters of candidates that reading a property can run.
    fn getters(&self, it: Property<'_, 'a>) -> Option<Vec<Target<'a>>> {
        self.targets(it.getter()?, &[])
    }

    fn targets(
        &self,
        property: Property<'_, 'a>,
        arguments: &[Argument<'a>],
    ) -> Option<Vec<Target<'a>>> {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        if matches!(property.object, Expression::Super(_)) {
            let parent = families.parent(self.this?)?;
            let (owner, function) = families.method(candidates, parent, property.key)?;
            let target = Target {
                classes: vec![parent],
                owner,
                function,
            };
            return self
                .can_pass(owner, function, arguments)
                .then(|| vec![target]);
        }
        let class = self.ty(property.object).only()?;
        candidates.get(class)?;
        let mut targets: Vec<Target<'a>> = Vec::new();
        let mut is_method = false;
        let count = arguments.len();
        let has_spread = arguments.iter().any(|it| it.as_expression().is_none());
        for member in families.below(class) {
            let Some((owner, function)) = families.method(candidates, member, property.key) else {
                // A field could be called too, and lacking a private method is another error.
                let is_field = candidates[member].field(property.key).is_some();
                if is_field || matches!(property.key.property(), Key::Private(_)) {
                    return None;
                }
                continue;
            };
            is_method = true;
            // A class on its own can only have instances that something makes.
            let is_alone = families.members(families.root(class)).len() == 1;
            if !is_alone && !self.constructed.contains(&member) {
                continue;
            }
            // One can have fewer parameters than what it overrides.
            let passed = match self.direct(self.place(owner, function)) {
                Some(it) if !is_alone => it.count().min(count),
                _ => count,
            };
            if !self.can_pass(owner, function, &arguments[..passed]) || has_spread {
                return None;
            }
            match targets.iter_mut().find(|target| target.owner == owner) {
                Some(target) => target.classes.push(member),
                None => targets.push(Target {
                    classes: vec![member],
                    owner,
                    function,
                }),
            }
        }
        is_method.then_some(targets)
    }

    /// Whether some instances of `class` have no method `key`, so that calling it throws.
    fn may_lack_method(&self, class: usize, key: Key<'_>) -> bool {
        let families = &self.context.families;
        let mut made = families
            .below(class)
            .filter(|it| self.constructed.contains(it));
        made.any(|it| families.method(&self.context.candidates, it, key).is_none())
    }

    /// Whether a method or constructor of a candidate can be passed these arguments directly.
    fn can_pass(&self, class: usize, function: &Function<'a>, arguments: &[Argument<'a>]) -> bool {
        let direct = self.direct(self.place(class, function));
        direct.is_some_and(|it| arguments.len() <= it.count())
            && arguments.iter().all(|it| it.as_expression().is_some())
    }

    fn direct(&self, (module, function): FunctionPlace) -> Option<&'c Direct> {
        self.context.modules[module].direct.get(&function)
    }

    /// The function a call calls directly, if all its callers do.
    fn function(&self, it: &CallExpression<'a>) -> Option<(FunctionPlace, &'c Direct)> {
        let (here, call) = (self.here(), it.node_id.get());
        let function = match here.direct_calls.get(&call) {
            Some(function) => (self.module, *function),
            None => *here.imported_calls.get(&call)?,
        };
        let direct = self.direct(function)?;
        (!direct.needs_object).then_some((function, direct))
    }

    /// Whether the constructor of a candidate can be passed these arguments directly.
    fn can_construct(&self, class: usize, arguments: &[Argument<'a>]) -> bool {
        let families = &self.context.families;
        match families.constructor(&self.context.candidates, class) {
            Some((owner, constructor)) => self.can_pass(owner, constructor, arguments),
            None => arguments.is_empty(),
        }
    }

    /// What a `new` constructs.
    fn constructed(&self, it: &NewExpression<'a>) -> Option<usize> {
        let Expression::Identifier(id) = &it.callee else {
            return None;
        };
        let class = *self.by_symbol.get(&self.symbol(id)?)?;
        self.can_construct(class, &it.arguments).then_some(class)
    }

    fn ty(&self, expression: &Expression<'a>) -> Ty {
        let is_chain = matches!(
            expression,
            Expression::StaticMemberExpression(_)
                | Expression::PrivateFieldExpression(_)
                | Expression::ComputedMemberExpression(_)
                | Expression::CallExpression(_)
                | Expression::ChainExpression(_)
                | Expression::LogicalExpression(_)
                | Expression::ConditionalExpression(_)
                | Expression::BinaryExpression(_)
                | Expression::AssignmentExpression(_)
        );
        // What the analysis of the whole program knows can be more.
        let ty_of = || {
            let ty = self.ty_of(expression);
            if !ty.is_unknown() || ty.class.is_some() {
                return ty;
            }
            match (self.here().primitive)(expression) {
                Some(Primitive::Number) => Ty::NUMBER,
                Some(Primitive::Boolean) => Ty::BOOLEAN,
                Some(Primitive::String) => Ty::STRING,
                None => ty,
            }
        };
        if !is_chain {
            return ty_of();
        }
        let place = (self.module, expression.node_id());
        if let Some(ty) = self.known.borrow().get(&place) {
            return *ty;
        }
        let ty = self.canonical(ty_of());
        self.known.borrow_mut().insert(place, ty);
        ty
    }

    fn ty_of(&self, expression: &Expression<'a>) -> Ty {
        match expression {
            Expression::NullLiteral(_) => Ty::NULL,
            Expression::NumericLiteral(_) => Ty::NUMBER,
            Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => Ty::STRING,
            Expression::Identifier(id) => match self.symbol(id) {
                Some(symbol) if self.is_tracked(symbol) => self.slot(Slot::Variable(symbol)),
                None if id.name == "undefined" => Ty::UNDEFINED,
                _ => Ty::OTHER,
            },
            Expression::UnaryExpression(it)
                if it.operator == UnaryOperator::Void && it.argument.is_literal() =>
            {
                Ty::UNDEFINED
            }
            Expression::UnaryExpression(it) => match it.operator {
                UnaryOperator::UnaryPlus => Ty::NUMBER,
                UnaryOperator::UnaryNegation | UnaryOperator::BitwiseNot => {
                    let ty = self.ty(&it.argument);
                    Ty::numeric(None, ty, ty)
                }
                UnaryOperator::LogicalNot | UnaryOperator::Delete => Ty::BOOLEAN,
                UnaryOperator::Typeof => Ty::STRING,
                UnaryOperator::Void => Ty::OTHER,
            },
            Expression::BinaryExpression(it)
                if it.operator.is_arithmetic() || it.operator.is_bitwise() =>
            {
                Ty::numeric(Some(it.operator), self.ty(&it.left), self.ty(&it.right))
            }
            // The other operators compare.
            Expression::BinaryExpression(_)
            | Expression::BooleanLiteral(_)
            | Expression::PrivateInExpression(_) => Ty::BOOLEAN,
            Expression::UpdateExpression(it) => {
                let ty = self.ty_of_updated(&it.argument);
                Ty::numeric(None, ty, ty)
            }
            Expression::ThisExpression(_) => self.this.map_or(Ty::OTHER, Ty::instance),
            Expression::ParenthesizedExpression(it) => self.ty(&it.expression),
            Expression::SequenceExpression(it) => {
                it.expressions.last().map_or(Ty::OTHER, |it| self.ty(it))
            }
            Expression::ConditionalExpression(it) => {
                self.either(self.ty(&it.consequent), self.ty(&it.alternate))
            }
            Expression::LogicalExpression(it) => self.ty_of_logical(it),
            Expression::AssignmentExpression(it) if it.operator == AssignmentOperator::Assign => {
                self.ty(&it.right)
            }
            Expression::AssignmentExpression(it) => match it.operator.to_logical_operator() {
                Some(operator) => self.ty_of_logical_assignment(it, operator),
                None => self.ty_of_compound(it),
            },
            Expression::StaticMemberExpression(_) | Expression::PrivateFieldExpression(_) => {
                self.ty_of_member(self.property(expression))
            }
            Expression::ComputedMemberExpression(it) => self.ty_of_element(it),
            Expression::ArrayExpression(it) => {
                self.made(it.node_id.get()).map_or(Ty::OTHER, Ty::instance)
            }
            Expression::ObjectExpression(it) => {
                self.made(it.node_id.get()).map_or(Ty::OTHER, Ty::instance)
            }
            Expression::CallExpression(it) => self.ty_of_call(it),
            Expression::NewExpression(it) => self
                .constructed(it)
                .or_else(|| self.new_list(it))
                .map_or(Ty::OTHER, Ty::instance),
            Expression::ChainExpression(it) => match &it.expression {
                ChainElement::StaticMemberExpression(it) => {
                    self.ty_of_member(Some(Self::public(it)))
                }
                ChainElement::PrivateFieldExpression(it) => self.ty_of_member(self.private(it)),
                ChainElement::ComputedMemberExpression(it) => self.ty_of_element(it),
                ChainElement::CallExpression(it) => self.ty_of_call(it),
                ChainElement::TSNonNullExpression(_) => Ty::OTHER,
            }
            .join(Ty::UNDEFINED),
            _ => Ty::OTHER,
        }
    }

    fn ty_of_logical(&self, it: &LogicalExpression<'a>) -> Ty {
        let (left, right) = (self.ty(&it.left), self.ty(&it.right));
        if left.only().is_none() {
            // Lowered as values, which `walk` checks that no instance becomes.
            return match it.operator {
                _ if !left.has_others() => right,
                LogicalOperator::And => self.either(left, right),
                _ => self.either(left.object_part(), right),
            };
        }
        let left = match it.operator {
            LogicalOperator::And => left.nullish_part(),
            LogicalOperator::Or | LogicalOperator::Coalesce => left.object_part(),
        };
        self.either(left, right)
    }

    /// The type of what a compound assignment or an update reads.
    fn ty_of_updated(&self, target: &SimpleAssignmentTarget<'a>) -> Ty {
        match target {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => match self.symbol(id) {
                Some(symbol) if self.is_tracked(symbol) => self.slot(Slot::Variable(symbol)),
                _ => Ty::OTHER,
            },
            SimpleAssignmentTarget::ComputedMemberExpression(it) => self.ty_of_element(it),
            target => self.ty_of_member(self.updated(target)),
        }
    }

    /// The type of what a compound assignment assigns.
    fn ty_of_compound(&self, it: &AssignmentExpression<'a>) -> Ty {
        let left = it.left.as_simple_assignment_target();
        let left = left.map_or(Ty::OTHER, |left| self.ty_of_updated(left));
        Ty::numeric(it.operator.to_binary_operator(), left, self.ty(&it.right))
    }

    fn ty_of_logical_assignment(
        &self,
        it: &AssignmentExpression<'a>,
        operator: LogicalOperator,
    ) -> Ty {
        let left = match &it.left {
            AssignmentTarget::AssignmentTargetIdentifier(id) => match self.symbol(id) {
                Some(symbol) if self.is_tracked(symbol) => self.slot(Slot::Variable(symbol)),
                _ => Ty::OTHER,
            },
            AssignmentTarget::ComputedMemberExpression(it) => self.ty_of_element(it),
            target => self.ty_of_member(self.target(target)),
        };
        let left = match operator {
            _ if left.has_others() => left,
            LogicalOperator::And => left.nullish_part(),
            LogicalOperator::Or | LogicalOperator::Coalesce => left.object_part(),
        };
        self.either(left, self.ty(&it.right))
    }

    fn ty_of_member(&self, property: Option<Property<'_, 'a>>) -> Ty {
        let Some(property) = property else {
            return Ty::OTHER;
        };
        match self.field(property) {
            Some((class, field)) => self.slot(Slot::Field(class, field)),
            None if property.key == Key::Public("length")
                && self.list(property.object).is_some() =>
            {
                Ty::NUMBER
            }
            None if property.key == Key::Public("length")
                && self.ty(property.object).primitive() == Some(Primitive::String) =>
            {
                Ty::NUMBER
            }
            None => match self.getters(property) {
                Some(getters) => self.ty_of_results(&getters),
                None => self.ty_of_unknown(property.object),
            },
        }
    }

    /// The type of what one of several functions returns.
    fn ty_of_results(&self, targets: &[Target<'a>]) -> Ty {
        let results = targets.iter();
        let results = results.map(|it| self.slot(Slot::Result(self.place(it.owner, it.function))));
        results.fold(Ty::default(), |all, ty| self.either(all, ty))
    }

    fn ty_of_element(&self, it: &ComputedMemberExpression<'a>) -> Ty {
        match self.element(it) {
            Some(list) => self.slot(Slot::Element(list)).join(Ty::UNDEFINED),
            None => self.ty_of_unknown(&it.object),
        }
    }

    /// The type of a property of `object`, or its result, if it isn't a candidate's: nothing, if
    /// isn't known yet that `object` can be an object, or which properties it has.
    fn ty_of_unknown(&self, object: &Expression<'a>) -> Ty {
        let object = self.ty(object);
        if object.only().is_some_and(|kind| self.names(kind).is_some()) {
            return Ty::default();
        }
        if object.class.is_some() || object.has_others() {
            Ty::OTHER
        } else {
            Ty::default()
        }
    }

    /// Where a function of a candidate is.
    fn place(&self, class: usize, function: &Function<'a>) -> FunctionPlace {
        let module = self.context.candidates[class].module;
        (module, function.node_id.get())
    }

    fn ty_of_call(&self, it: &CallExpression<'a>) -> Ty {
        if let Some(targets) = self.methods(it) {
            return self.ty_of_results(&targets);
        }
        match self.list_call(it) {
            Some((
                _,
                ListMethod::Push
                | ListMethod::Unshift
                | ListMethod::IndexOf
                | ListMethod::FindIndex,
            )) => {
                return Ty::NUMBER;
            }
            Some((
                list,
                ListMethod::Pop | ListMethod::Shift | ListMethod::At | ListMethod::Find,
            )) => {
                return self.slot(Slot::Element(list)).join(Ty::UNDEFINED);
            }
            Some((_, ListMethod::Includes | ListMethod::Some | ListMethod::Every)) => {
                return Ty::BOOLEAN;
            }
            Some((_, ListMethod::Join)) => return Ty::STRING,
            Some((_, ListMethod::ForEach)) => return Ty::OTHER,
            Some((_, ListMethod::Map)) => {
                return self.made(it.node_id.get()).map_or(Ty::OTHER, Ty::instance);
            }
            Some((_, ListMethod::Reduce)) => {
                let function = self.callback(it).map(|it| it.function.node_id());
                return function.map_or(Ty::OTHER, |function| {
                    self.slot(Slot::Result((self.module, function)))
                });
            }
            Some((list, _)) => return Ty::instance(list),
            None => {}
        }
        match self.function(it) {
            Some((function, _)) => self.slot(Slot::Result(function)),
            None => self
                .property(&it.callee)
                .map_or(Ty::OTHER, |property| self.ty_of_unknown(property.object)),
        }
    }

    /// Goes through an expression whose value is used in a way that instances allow.
    fn walk(&mut self, expression: &Expression<'a>) {
        if self.is_checking {
            let ty = self.ty(expression);
            if ty.class.is_some() {
                self.types.insert((self.module, expression.node_id()), ty);
            }
        }
        match expression {
            Expression::ParenthesizedExpression(it) => self.walk(&it.expression),
            Expression::SequenceExpression(it) => {
                for expression in &it.expressions {
                    self.walk(expression);
                }
            }
            Expression::ConditionalExpression(it) => {
                let ty = self.ty(expression);
                self.condition(&it.test);
                self.part(&it.consequent, ty);
                self.part(&it.alternate, ty);
            }
            Expression::LogicalExpression(it) => {
                let ty = self.ty(expression);
                if self.ty(&it.left).only().is_none() {
                    self.visit_expression(&it.left);
                    self.visit_expression(&it.right);
                    return;
                } else if it.operator == LogicalOperator::And {
                    self.walk(&it.left);
                } else {
                    self.part(&it.left, ty);
                }
                self.part(&it.right, ty);
            }
            Expression::UnaryExpression(it) => self.walk_unary(it),
            Expression::BinaryExpression(it) if self.is_comparison(it) => {
                self.walk(&it.left);
                self.walk(&it.right);
            }
            Expression::BinaryExpression(it)
                if it.operator == BinaryOperator::In
                    && self.ty(&it.left).is_number()
                    && self.list(&it.right).is_some() =>
            {
                self.walk(&it.left);
                self.walk(&it.right);
            }
            Expression::BinaryExpression(it) if let Some((left, right)) = self.test(it) => {
                self.walk(&it.left);
                if self.is_checking {
                    let test = (self.module, it.node_id.get(), left, right);
                    self.tests.push(test);
                }
            }
            Expression::AssignmentExpression(it) => self.walk_assignment(it),
            Expression::UpdateExpression(it) => self.walk_update(it),
            Expression::StaticMemberExpression(it) => {
                if !self.walk_read(it.node_id.get(), Self::public(it)) {
                    walk::walk_static_member_expression(self, it);
                }
            }
            Expression::PrivateFieldExpression(it) => self.walk_private(it),
            Expression::ComputedMemberExpression(it) => self.walk_element(it),
            Expression::ArrayExpression(it) => self.walk_array(it),
            Expression::ObjectExpression(it) => self.walk_object(it),
            Expression::CallExpression(it) => self.walk_call(it),
            Expression::NewExpression(it) => self.walk_new(it),
            Expression::ChainExpression(it) => match &it.expression {
                ChainElement::StaticMemberExpression(it) => {
                    if !self.walk_read(it.node_id.get(), Self::public(it)) {
                        walk::walk_static_member_expression(self, it);
                    }
                }
                ChainElement::PrivateFieldExpression(it) => self.walk_private(it),
                ChainElement::ComputedMemberExpression(it) => self.walk_element(it),
                ChainElement::CallExpression(it) => self.walk_call(it),
                ChainElement::TSNonNullExpression(_) => walk::walk_expression(self, expression),
            },
            _ => walk::walk_expression(self, expression),
        }
    }

    /// Goes through an expression of which only `ToBoolean` matters.
    fn condition(&mut self, expression: &Expression<'a>) {
        match expression {
            Expression::ParenthesizedExpression(it) => self.condition(&it.expression),
            Expression::LogicalExpression(it) if it.operator != LogicalOperator::Coalesce => {
                self.condition(&it.left);
                self.condition(&it.right);
            }
            expression => self.walk(expression),
        }
    }

    fn walk_unary(&mut self, it: &UnaryExpression<'a>) {
        match it.operator {
            UnaryOperator::LogicalNot => self.condition(&it.argument),
            UnaryOperator::Void => self.walk(&it.argument),
            UnaryOperator::Delete => {
                self.uses_receiver(&it.argument);
                self.visit_expression(&it.argument);
            }
            _ => walk::walk_unary_expression(self, it),
        }
    }

    /// Whether this compares instances of one class, or one with `null` or `undefined`.
    fn is_comparison(&self, it: &BinaryExpression<'a>) -> bool {
        let (left, right) = (self.ty(&it.left), self.ty(&it.right));
        let is_known = |ty: Ty| ty.only().is_some() || ty.is_nullish();
        it.operator.is_equality()
            && is_known(left)
            && is_known(right)
            && self.either(left, right).only().is_some()
    }

    /// The classes of the operands of an `instanceof` a candidate. Other values than instances
    /// have none, and can't be instances of it.
    fn test(&self, it: &BinaryExpression<'a>) -> Option<(Option<usize>, usize)> {
        if it.operator != BinaryOperator::Instanceof {
            return None;
        }
        let Expression::Identifier(right) = &it.right else {
            return None;
        };
        let right = *self.by_symbol.get(&self.symbol(right)?)?;
        let left = self.ty(&it.left);
        (left.class.is_none() || left.only().is_some()).then_some((left.class, right))
    }

    /// Goes through a property of a candidate, list or object that is read, and returns whether
    /// it is one. `node` is the member expression.
    fn walk_read(&mut self, node: NodeId, it: Property<'_, 'a>) -> bool {
        let Some(getters) = self.getters(it) else {
            return self.walk_member(it);
        };
        let getter = it.getter().unwrap_or(it);
        if self.is_checking {
            // Reading it gives `undefined` for those without.
            let class = self.ty(it.object).only();
            if class.is_some_and(|class| self.may_lack_method(class, getter.key)) {
                self.drop_class(class);
            }
        }
        self.walk_method_call(node, getter, &[], &getters);
        true
    }

    /// Goes through a property of a candidate, list or object, and returns whether it is one.
    fn walk_member(&mut self, it: Property<'_, 'a>) -> bool {
        let class = self.ty(it.object).only();
        if class.is_none() {
            return false;
        }
        self.walk(it.object);
        self.may_lack(it);
        let is_length = it.key == Key::Public("length") && self.list(it.object).is_some();
        if self.is_checking && !is_length && self.field(it).is_none() {
            self.drop_class(class);
        }
        true
    }

    fn walk_private(&mut self, it: &PrivateFieldExpression<'a>) {
        let node = it.node_id.get();
        let is_known = self.private(it).is_some_and(|it| self.walk_read(node, it));
        if !is_known {
            walk::walk_private_field_expression(self, it);
        }
    }

    fn walk_element(&mut self, it: &ComputedMemberExpression<'a>) {
        if self.element(it).is_none() {
            walk::walk_computed_member_expression(self, it);
            return;
        }
        self.walk(&it.object);
        self.visit_expression(&it.expression);
    }

    fn walk_array(&mut self, it: &ArrayExpression<'a>) {
        let Some(list) = self.made(it.node_id.get()) else {
            walk::walk_array_expression(self, it);
            return;
        };
        for element in &it.elements {
            match element {
                ArrayExpressionElement::SpreadElement(it) => self.walk_spread(&it.argument, list),
                element => {
                    if let Some(element) = element.as_expression() {
                        self.flow(element, Slot::Element(list));
                    }
                }
            }
        }
        if self.is_checking {
            self.check_list(list);
        }
    }

    /// The elements of a list go to another one, so they are of the same kind.
    fn walk_spread(&mut self, from: &Expression<'a>, to: usize) {
        let Some(list) = self.list(from) else {
            // Something this knows nothing of, or that isn't a list.
            if self.is_checking {
                self.visit_expression(from);
                self.drop_class(Some(to));
            } else {
                self.walk(from);
            }
            return;
        };
        self.walk(from);
        self.either(Ty::instance(list), Ty::instance(to));
    }

    /// Notes that a list is made, and checks what it holds.
    fn check_list(&mut self, list: usize) {
        self.evaluated.push(list);
        let element = self.slot(Slot::Element(list));
        if element == Ty::default() {
            self.drop_class(Some(list));
        } else if element.only().is_none() && !element.is_value() {
            self.drop_class(element.class);
            self.drop_class(Some(list));
        }
    }

    /// Goes through `new Array(length)`, or what else isn't a candidate.
    fn walk_new_list(&mut self, it: &NewExpression<'a>, is_filled: bool) {
        let list = self.new_list(it);
        if let Some(list) = list {
            if !is_filled {
                self.join(Slot::Element(list), Ty::UNDEFINED);
            }
            if self.is_checking {
                let length = it.arguments.first().and_then(|it| it.as_expression());
                self.types
                    .insert((self.module, it.node_id.get()), Ty::instance(list));
                if length.is_none_or(|length| self.ty(length) != Ty::NUMBER) {
                    self.drop_class(Some(list));
                }
                self.check_list(list);
            }
        } else if let Some(list) = self.made(it.node_id.get()) {
            self.drop_class(Some(list));
        }
        walk::walk_new_expression(self, it);
    }

    fn walk_object(&mut self, it: &ObjectExpression<'a>) {
        let (Some(kind), Some(parts)) = (self.made(it.node_id.get()), parts(it)) else {
            walk::walk_object_expression(self, it);
            return;
        };
        // The properties it has by then, and whether that is certain.
        let mut given: Vec<(usize, bool)> = Vec::new();
        for part in parts {
            match part {
                Part::Property(name, value) => {
                    let name = self.literals.by_name[name];
                    // What a value contains can make kinds the same.
                    self.flow(value, Slot::Field(self.kind(kind), name));
                    given.retain(|(other, _)| *other != name);
                    given.push((name, true));
                }
                Part::Spread(from) => self.walk_spread_object(from, kind, &mut given),
            }
        }
        let kind = self.kind(kind);
        for name in self.names(kind).unwrap_or_default() {
            let is_given = given.iter().find(|(other, _)| *other == name);
            if is_given.is_none_or(|(_, is_certain)| !is_certain) {
                self.join(Slot::Lacks(kind, name), Ty::UNDEFINED);
            }
            if is_given.is_none() {
                self.join(Slot::Field(kind, name), Ty::UNDEFINED);
                self.value(kind, name, Assigned::Undefined);
            }
        }
        if self.is_checking {
            self.evaluated.push(kind);
        }
    }

    /// Goes through `...from` in a literal of the kind `to`, which gets its properties.
    fn walk_spread_object(
        &mut self,
        from: &Expression<'a>,
        to: usize,
        given: &mut Vec<(usize, bool)>,
    ) {
        let ty = self.ty(from);
        // Spreading those gives no properties.
        let may_be_nothing = ty.undefined || ty.null;
        let Some((source, names)) = ty.only().and_then(|source| {
            let names = self.names(source)?;
            Some((source, names))
        }) else {
            // Something this knows nothing of, or that isn't such an object.
            if self.is_checking {
                self.visit_expression(from);
                self.drop_class(Some(to));
            } else {
                self.walk(from);
            }
            return;
        };
        self.walk(from);
        for name in names {
            let to = self.kind(to);
            self.has_property(to, name);
            let value = self.slot(Slot::Field(source, name));
            self.join(Slot::Field(to, name), value);
            let may_lack = may_be_nothing || self.slot(Slot::Lacks(source, name)) != Ty::default();
            if may_be_nothing {
                self.join(Slot::Field(to, name), Ty::UNDEFINED);
                self.value(to, name, Assigned::Undefined);
            }
            let before = given.iter().position(|(other, _)| *other == name);
            if self.is_checking {
                if !self.fits(value, self.slot(Slot::Field(to, name))) {
                    self.drop_class(value.class);
                }
                if may_lack && before.is_some() {
                    // Which of the two values it gets isn't known.
                    self.drop_class(Some(to));
                }
                let expression = self.alloc(from);
                let property = Assigned::Property(expression, self.literals.names[name]);
                self.value(to, name, property);
            }
            match before {
                Some(before) => given[before].1 |= !may_lack,
                None => given.push((name, !may_lack)),
            }
        }
    }

    /// Adds a property to a kind of object.
    fn has_property(&mut self, kind: usize, name: usize) {
        let literal = kind - self.context.candidates.len();
        if let Some(names) = &mut self.records.borrow_mut()[literal]
            && !names.contains(&name)
        {
            names.push(name);
            self.has_changed = true;
            self.known.borrow_mut().clear();
        }
    }

    fn walk_call(&mut self, it: &CallExpression<'a>) {
        if matches!(it.callee, Expression::Super(_)) {
            self.walk_super(it);
        } else if let Some(targets) = self.methods(it) {
            if let Some(property) = self.property(&it.callee) {
                self.walk_method_call(it.node_id.get(), property, &it.arguments, &targets);
            }
        } else if let Some((list, method)) = self.list_call(it) {
            if let Expression::StaticMemberExpression(member) = &it.callee {
                match member.object.get_inner_expression() {
                    // No hole is left.
                    Expression::NewExpression(new)
                        if method == ListMethod::Fill && self.new_list(new).is_some() =>
                    {
                        self.walk_new_list(new, true);
                    }
                    _ => self.walk(&member.object),
                }
            }
            if let Some(callback) = self.callback(it) {
                self.walk_callback(it.node_id.get(), list, callback);
                return;
            }
            if method == ListMethod::Sort && self.is_checking {
                // Instances have no text to sort by.
                let element = self.slot(Slot::Element(list));
                if !element.is_value() {
                    self.drop_class(element.class);
                    self.drop_class(Some(list));
                }
            }
            let first_item = it.arguments.len() - method.items(&it.arguments).len();
            for (index, argument) in it.arguments.iter().enumerate() {
                match argument {
                    Argument::SpreadElement(it) => self.walk_spread(&it.argument, list),
                    argument => {
                        let argument = argument.to_expression();
                        if method == ListMethod::Concat && self.list(argument).is_some() {
                            self.walk_spread(argument, list);
                            if self.ty(argument).undefined {
                                self.join(Slot::Element(list), Ty::UNDEFINED);
                            }
                        } else if method.takes_elements()
                            || method == ListMethod::Concat
                            || method == ListMethod::Splice && index >= first_item
                        {
                            self.flow(argument, Slot::Element(list));
                        } else {
                            self.walk(argument);
                        }
                    }
                }
            }
        } else if let [Argument::SpreadElement(argument)] = &it.arguments[..]
            && let Some(list) = self.list(&argument.argument)
            && self.slot(Slot::Element(list)).is_numeric()
            && (self.here().is_math_spread)(it)
        {
            self.walk(&argument.argument);
        } else if let Some((function, _)) = self.function(it) {
            self.pass_arguments(function, &it.arguments);
        } else {
            self.uses_receiver(&it.callee);
            walk::walk_call_expression(self, it);
        }
    }

    /// Goes through a function that a method of a list calls.
    fn walk_callback(&mut self, call: NodeId, list: usize, callback: Callback<'_, 'a>) {
        let Callback {
            method, function, ..
        } = callback;
        let place = (self.module, function.node_id());
        let result = Slot::Result(place);
        if self.is_checking {
            self.callbacks.push(place);
        }
        let element = self.slot(Slot::Element(list));
        if method == ListMethod::Reduce {
            match callback.initial {
                Some(initial) => self.flow(initial, result),
                None => self.join(result, element),
            }
            self.check_fits(element, result, callback.initial.is_none());
        }
        let given = match method {
            ListMethod::Sort => [element, element, Ty::default()],
            ListMethod::Reduce => [self.slot(result), element, Ty::NUMBER],
            // These don't leave out holes.
            ListMethod::Find | ListMethod::FindIndex => {
                [element.join(Ty::UNDEFINED), Ty::NUMBER, Ty::default()]
            }
            _ => [element, Ty::NUMBER, Ty::default()],
        };
        let parameters = self.direct(place).map_or(&[][..], Direct::parameters);
        for (parameter, ty) in parameters.iter().zip(given) {
            let variable = (self.module, *parameter);
            let slot = Slot::Variable(variable);
            if self.is_tracked(variable) {
                self.join(slot, ty);
            }
            self.check_fits(ty, slot, true);
        }
        self.enter_callback(function, method);
        if method != ListMethod::Map {
            return;
        }
        let value = self.slot(result);
        if let Some(mapped) = self.made(call) {
            self.join(Slot::Element(mapped), value);
            let mapped = self.kind(mapped);
            self.check_fits(value, Slot::Element(mapped), true);
            if self.is_checking {
                self.check_list(mapped);
            }
        } else if self.is_checking {
            self.drop_class(value.class);
        }
    }

    /// If `is_given`, checks that what has type `ty` stays an instance in `slot`.
    fn check_fits(&mut self, ty: Ty, slot: Slot, is_given: bool) {
        if is_given && self.is_checking && !self.fits(ty, self.slot(slot)) {
            self.drop_class(ty.class);
        }
    }

    /// Goes through the body of a function that a method of a list calls.
    fn enter_callback(&mut self, it: &Expression<'a>, method: ListMethod) {
        let id = it.node_id();
        let function = self.function.replace(id);
        let results = method.callback().map_or(Results::Value, |(_, it)| it);
        let results = std::mem::replace(&mut self.results, results);
        let was_guarded = std::mem::replace(&mut self.is_guarded, false);
        let can_complete = self
            .direct((self.module, id))
            .is_some_and(|it| it.can_complete);
        if can_complete && self.results == Results::Value {
            self.join(Slot::Result((self.module, id)), Ty::UNDEFINED);
        }
        match it {
            Expression::ArrowFunctionExpression(it) => match &it.body {
                ArrowFunctionBody::FunctionBody(body) => self.visit_function_body(body),
                body => self.returned(Some(body.to_expression())),
            },
            Expression::FunctionExpression(it) => {
                // Its own `this` isn't used.
                if let Some(body) = &it.body {
                    self.visit_function_body(body);
                }
            }
            _ => {}
        }
        self.function = function;
        self.results = results;
        self.is_guarded = was_guarded;
    }

    /// Goes through what a function returns.
    fn returned(&mut self, argument: Option<&Expression<'a>>) {
        match (self.results, argument) {
            (Results::Nothing, Some(argument)) => return self.walk(argument),
            (Results::Condition, Some(argument)) if !self.is_guarded => {
                return self.condition(argument);
            }
            (Results::Condition | Results::Number, Some(argument)) => {
                return self.visit_expression(argument);
            }
            (Results::Nothing | Results::Condition | Results::Number, None) => return,
            (Results::Value, _) => {}
        }
        let own = self.function.map(|function| (self.module, function));
        let function = own.filter(|_| !self.is_guarded);
        match (function, argument) {
            (Some(function), Some(argument)) => self.flow(argument, Slot::Result(function)),
            (Some(function), None) => self.join(Slot::Result(function), Ty::UNDEFINED),
            (None, argument) => {
                if let Some(argument) = argument {
                    self.visit_expression(argument);
                }
                if let Some(function) = own {
                    self.join(Slot::Result(function), Ty::OTHER);
                }
            }
        }
    }

    /// Goes through a call that runs one of several methods of candidates.
    fn walk_method_call(
        &mut self,
        call: NodeId,
        property: Property<'_, 'a>,
        arguments: &[Argument<'a>],
        targets: &[Target<'a>],
    ) {
        let ty = self.canonical(self.ty_of_results(targets));
        // Calling them directly isn't enough then.
        let mut is_dispatched = targets.len() > 1;
        if !matches!(property.object, Expression::Super(_)) {
            self.walk(property.object);
            if self.is_checking {
                let class = self.ty(property.object).only();
                is_dispatched |= class.is_some_and(|it| self.may_lack_method(it, property.key));
                if targets.is_empty() {
                    self.drop_class(class);
                }
            }
        }
        for target in targets {
            let place = self.place(target.owner, target.function);
            let mut called = self.called.iter();
            if !called.any(|(class, it)| self.place(*class, it) == place) {
                self.called.push((target.owner, target.function));
                self.has_changed = true;
            }
            self.pass_arguments(place, arguments);
            let count = self.direct(place).map_or(0, Direct::count);
            for argument in arguments.iter().skip(count) {
                is_dispatched = true;
                if let Some(argument) = argument.as_expression() {
                    self.walk(argument);
                }
            }
            self.note_call(call, place);
            let result = self.slot(Slot::Result(place));
            if self.is_checking && result.class.is_some() && !self.fits(result, ty) {
                self.drop_class(result.class);
            }
        }
        if targets.is_empty() {
            for argument in arguments.iter().filter_map(|it| it.as_expression()) {
                self.visit_expression(argument);
            }
        }
        if self.is_checking && is_dispatched {
            let targets = targets.iter();
            let targets = targets
                .map(|it| (it.classes.clone(), self.place(it.owner, it.function)))
                .collect();
            self.dispatches.push((self.module, call, targets));
        }
    }

    /// Goes through a `super(…)`, which only a constructor's first statement can be.
    fn walk_super(&mut self, it: &CallExpression<'a>) {
        let families = &self.context.families;
        let class = self.this.filter(|class| {
            let constructor = self.context.candidates[*class].constructor;
            let call = constructor.and_then(super_call);
            call.is_some_and(|(call, _)| call == it.node_id.get())
        });
        let parent = class.and_then(|class| families.parent(class));
        let (Some(class), Some(parent)) = (class, parent) else {
            if self.is_checking {
                self.drop_class(self.this);
            }
            walk::walk_arguments(self, &it.arguments);
            return;
        };
        if !self.can_construct(parent, &it.arguments) {
            if self.is_checking {
                self.drop_class(Some(class));
            }
            walk::walk_arguments(self, &it.arguments);
            return;
        }
        self.run_constructor(it.node_id.get(), parent, &it.arguments);
        if self.is_checking {
            let call = (self.module, it.node_id.get(), class);
            self.super_calls.push(call);
        }
    }

    /// Goes through the arguments that a `new` or `super(…)` passes to a class.
    fn run_constructor(&mut self, call: NodeId, class: usize, arguments: &[Argument<'a>]) {
        let constructor = self
            .context
            .families
            .constructor(&self.context.candidates, class);
        if let Some((owner, constructor)) = constructor {
            let place = self.place(owner, constructor);
            self.pass_arguments(place, arguments);
            self.note_call(call, place);
        }
    }

    /// Something gets the object of a member expression, not only the property.
    fn uses_receiver(&mut self, expression: &Expression<'a>) {
        let object = match expression.get_inner_expression() {
            Expression::ChainExpression(it) => match &it.expression {
                ChainElement::StaticMemberExpression(it) => &it.object,
                ChainElement::ComputedMemberExpression(it) => &it.object,
                ChainElement::PrivateFieldExpression(it) => &it.object,
                _ => return,
            },
            Expression::StaticMemberExpression(it) => &it.object,
            Expression::ComputedMemberExpression(it) => &it.object,
            Expression::PrivateFieldExpression(it) => &it.object,
            _ => return,
        };
        if self.is_checking {
            self.drop_class(self.ty(object).class);
        }
    }

    fn walk_new(&mut self, it: &NewExpression<'a>) {
        let Some(class) = self.constructed(it) else {
            self.walk_new_list(it, false);
            return;
        };
        if !self.constructed.contains(&class) {
            self.constructed.push(class);
            self.has_changed = true;
            self.known.borrow_mut().clear();
            for class in self.context.families.line(class) {
                if !self.used.contains(&class) {
                    self.used.push(class);
                }
            }
        }
        if self.is_checking {
            self.made.push((self.module, it.node_id.get(), class));
        }
        self.run_constructor(it.node_id.get(), class, &it.arguments);
    }

    fn note_call(&mut self, call: NodeId, function: FunctionPlace) {
        if self.is_checking {
            self.calls.push((self.module, call, function));
        }
    }

    fn pass_arguments(&mut self, function: FunctionPlace, arguments: &[Argument<'a>]) {
        let parameters = self.direct(function).map_or(&[][..], Direct::parameters);
        for (index, parameter) in parameters.iter().enumerate() {
            let slot = Slot::Variable((function.0, *parameter));
            match arguments.get(index).and_then(|it| it.as_expression()) {
                Some(argument) => self.flow(argument, slot),
                None => self.join(slot, Ty::UNDEFINED),
            }
        }
    }

    fn walk_assignment(&mut self, it: &AssignmentExpression<'a>) {
        // The logical ones assign the right side or nothing.
        let is_plain = it.operator == AssignmentOperator::Assign || it.operator.is_logical();
        if let Some(member) = self.target(&it.left)
            && self.walk_member(member)
        {
            match self.field(member) {
                Some((class, field)) if is_plain => {
                    self.flow(&it.right, Slot::Field(class, field));
                }
                Some((class, field)) => {
                    let ty = self.ty_of_compound(it);
                    self.join(Slot::Field(class, field), ty);
                    self.visit_expression(&it.right);
                    let assignment = self.alloc(it);
                    self.value(class, field, Assigned::Compound(assignment));
                }
                None => {
                    self.assigns_other(member);
                    self.visit_expression(&it.right);
                }
            }
            return;
        }
        match &it.left {
            AssignmentTarget::AssignmentTargetIdentifier(id) => match self.symbol(id) {
                Some(symbol) if is_plain => self.flow(&it.right, Slot::Variable(symbol)),
                symbol => {
                    if let Some(symbol) = symbol {
                        let ty = self.ty_of_compound(it);
                        self.join(Slot::Variable(symbol), ty);
                    }
                    self.visit_expression(&it.right);
                }
            },
            AssignmentTarget::ComputedMemberExpression(member)
                if is_plain && self.element(member).is_some() =>
            {
                self.walk_element(member);
                if let Some(list) = self.element(member) {
                    // It can leave holes.
                    self.join(Slot::Element(list), Ty::UNDEFINED);
                    self.flow(&it.right, Slot::Element(list));
                }
            }
            AssignmentTarget::ComputedMemberExpression(member)
                if !is_plain && let Some(list) = self.updates(member) =>
            {
                self.walk_element(member);
                self.join(Slot::Element(list), Ty::UNDEFINED);
                let ty = self.ty_of_compound(it);
                self.join(Slot::Element(list), ty);
                self.visit_expression(&it.right);
            }
            _ => walk::walk_assignment_expression(self, it),
        }
    }

    /// The list of Numbers or values of which something reads and assigns an element.
    fn updates(&self, it: &ComputedMemberExpression<'a>) -> Option<usize> {
        let list = self.element(it)?;
        let element = self.slot(Slot::Element(list));
        (element == Ty::default() || element.is_value()).then_some(list)
    }

    /// Something assigns a property that isn't a field, like `length`.
    fn assigns_other(&mut self, it: Property<'_, 'a>) {
        if self.is_checking {
            self.drop_class(self.ty(it.object).class);
        }
    }

    fn walk_update(&mut self, it: &UpdateExpression<'a>) {
        let ty = self.ty_of_updated(&it.argument);
        let ty = Ty::numeric(None, ty, ty);
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &it.argument {
            if let Some(symbol) = self.symbol(id) {
                self.join(Slot::Variable(symbol), ty);
            }
        } else if let SimpleAssignmentTarget::ComputedMemberExpression(member) = &it.argument
            && let Some(list) = self.updates(member)
        {
            self.walk_element(member);
            self.join(Slot::Element(list), Ty::UNDEFINED);
            self.join(Slot::Element(list), ty);
        } else if let Some(member) = self.updated(&it.argument)
            && self.walk_member(member)
        {
            if let Some((class, field)) = self.field(member) {
                self.join(Slot::Field(class, field), ty);
                self.value(class, field, Assigned::Update);
            } else {
                self.assigns_other(member);
            }
        } else {
            walk::walk_update_expression(self, it);
        }
    }

    /// Goes through a declaration whose pattern gives variables the properties of `object`.
    fn take_apart(&mut self, taken: &[Taken<'_, 'a>], object: &Expression<'a>) {
        let ty = self.ty(object);
        let class = ty.only();
        if class.is_some() {
            self.walk(object);
        } else {
            self.visit_expression(object);
        }
        for it in taken {
            let slot = Slot::Variable((self.module, it.symbol));
            let is_tracked = self.is_tracked((self.module, it.symbol));
            let property = Property {
                object,
                key: Key::Public(it.name),
            };
            if let Some((class, field)) = self.field(property) {
                let mut value = self.slot(Slot::Field(class, field));
                if it.default.is_some() {
                    value.undefined = false;
                }
                if is_tracked {
                    self.join(slot, value);
                }
                self.may_lack(property);
                if self.is_checking && !(is_tracked && self.fits(value, self.slot(slot))) {
                    self.drop_class(value.class);
                }
            } else if class.is_some() {
                if self.is_checking {
                    self.drop_class(class);
                }
            } else if ty.has_others() {
                self.join(slot, Ty::OTHER);
            } else if self.is_checking {
                self.drop_class(self.slot(slot).class);
            }
            if let Some(default) = it.default {
                self.flow(default, slot);
            }
        }
    }

    /// Goes through code whose `return`s are values.
    fn guarded(&mut self, visit: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.is_guarded, true);
        visit(self);
        self.is_guarded = outer;
    }
}

/// Whatever isn't handled above ends up here, with each expression as a value.
impl<'a> Visit<'a> for Walker<'_, '_, 'a> {
    fn visit_expression(&mut self, it: &Expression<'a>) {
        if self.is_checking {
            self.drop_class(self.ty(it).class);
        }
        self.walk(it);
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if self.is_checking
            && let Some(symbol) = self.symbol(it)
        {
            // Its class is used as an object.
            self.drop_class(self.by_symbol.get(&symbol).copied());
        }
    }

    fn visit_super(&mut self, _: &Super) {
        if self.is_checking {
            self.drop_class(self.this);
        }
    }

    /// Exporting a variable doesn't use its value.
    fn visit_export_specifier(&mut self, _: &ExportSpecifier<'a>) {}

    fn visit_tagged_template_expression(&mut self, it: &TaggedTemplateExpression<'a>) {
        self.uses_receiver(&it.tag);
        walk::walk_tagged_template_expression(self, it);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        let symbol = it.id.as_ref().and_then(|id| id.symbol_id.get());
        let is_candidate = |symbol| self.by_symbol.contains_key(&(self.module, symbol));
        if symbol.is_some_and(is_candidate) {
            // `pass` goes through what is used of it.
            return;
        }
        let this = self.this.take();
        let function = self.function.take();
        let results = std::mem::replace(&mut self.results, Results::Value);
        walk::walk_class(self, it);
        self.this = this;
        self.function = function;
        self.results = results;
    }

    fn visit_function(&mut self, it: &Function<'a>, _: ScopeFlags) {
        let this = self.this.take();
        self.enter(it);
        self.this = this;
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let id = it.node_id.get();
        let direct = self.here().direct.get(&id).filter(|it| !it.is_callback());
        let function = std::mem::replace(&mut self.function, direct.map(|_| id));
        let results = std::mem::replace(&mut self.results, Results::Value);
        let was_guarded = std::mem::replace(&mut self.is_guarded, false);
        if direct.is_some_and(|it| it.can_complete) {
            self.join(Slot::Result((self.module, id)), Ty::UNDEFINED);
        }
        self.visit_formal_parameters(&it.params);
        match &it.body {
            ArrowFunctionBody::FunctionBody(body) => self.visit_function_body(body),
            body => self.returned(Some(body.to_expression())),
        }
        self.function = function;
        self.results = results;
        self.is_guarded = was_guarded;
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        if it.kind.is_using() {
            for declarator in &it.declarations {
                walk::walk_variable_declarator(self, declarator);
            }
            return;
        }
        walk::walk_variable_declaration(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let (Some(taken), Some(init)) = (taken_apart(&it.id), &it.init) {
            self.take_apart(&taken, init);
            return;
        }
        if let BindingPattern::BindingIdentifier(id) = &it.id
            && let Some(init) = &it.init
            && let Some(symbol) = id.symbol_id.get()
        {
            self.flow(init, Slot::Variable((self.module, symbol)));
        } else {
            if let BindingPattern::BindingIdentifier(id) = &it.id
                && let Some(symbol) = id.symbol_id.get()
            {
                self.join(Slot::Variable((self.module, symbol)), Ty::UNDEFINED);
            }
            walk::walk_variable_declarator(self, it);
        }
    }

    fn visit_expression_statement(&mut self, it: &ExpressionStatement<'a>) {
        self.walk(&it.expression);
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        self.returned(it.argument.as_ref());
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        self.condition(&it.test);
        self.visit_statement(&it.consequent);
        if let Some(alternate) = &it.alternate {
            self.visit_statement(alternate);
        }
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        self.condition(&it.test);
        self.visit_statement(&it.body);
    }

    fn visit_do_while_statement(&mut self, it: &DoWhileStatement<'a>) {
        self.visit_statement(&it.body);
        self.condition(&it.test);
    }

    fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
        if let Some(init) = &it.init {
            match init.as_expression() {
                Some(init) => self.walk(init),
                None => self.visit_for_statement_init(init),
            }
        }
        if let Some(test) = &it.test {
            self.condition(test);
        }
        if let Some(update) = &it.update {
            self.walk(update);
        }
        self.visit_statement(&it.body);
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        let variable = element_variable(it).map(|symbol| (self.module, symbol));
        let ty = self.ty(&it.right);
        if let (Some(symbol), Some(list)) = (variable, self.list(&it.right)) {
            self.walk(&it.right);
            let element = self.slot(Slot::Element(list));
            let slot = Slot::Variable(symbol);
            if self.is_tracked(symbol) {
                self.join(slot, element);
            }
            if self.is_checking && !self.fits(element, self.slot(slot)) {
                self.drop_class(element.class);
            }
            self.visit_statement(&it.body);
            return;
        }
        if let Some(symbol) = variable {
            if ty == Ty::STRING && !self.context.changes.strings {
                self.join(Slot::Variable(symbol), ty);
            } else if ty.class.is_some() || ty.has_others() {
                self.join(Slot::Variable(symbol), Ty::OTHER);
            } else if self.is_checking {
                self.drop_class(self.slot(Slot::Variable(symbol)).class);
            }
        }
        self.guarded(|this| walk::walk_for_of_statement(this, it));
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        if let ForStatementLeft::VariableDeclaration(declaration) = &it.left {
            for id in declaration
                .declarations
                .iter()
                .flat_map(|it| it.id.get_binding_identifiers())
            {
                if let Some(symbol) = id.symbol_id.get() {
                    self.join(Slot::Variable((self.module, symbol)), Ty::OTHER);
                }
            }
        }
        self.guarded(|this| walk::walk_for_in_statement(this, it));
    }

    fn visit_try_statement(&mut self, it: &TryStatement<'a>) {
        self.guarded(|this| walk::walk_try_statement(this, it));
    }

    fn visit_statements(&mut self, it: &oxc_allocator::Vec<'a, Statement<'a>>) {
        let has_using = it.iter().any(|statement| {
            matches!(statement, Statement::VariableDeclaration(it) if it.kind.is_using())
        });
        if has_using {
            self.guarded(|this| walk::walk_statements(this, it));
        } else {
            walk::walk_statements(self, it);
        }
    }
}

/// A variable that a pattern gives a property.
pub struct Taken<'e, 'a> {
    pub name: &'e str,
    pub symbol: SymbolId,
    pub default: Option<&'e Expression<'a>>,
}

/// What a pattern takes from an object, if that is only properties with fixed names, which it
/// gives to variables.
pub fn taken_apart<'e, 'a>(pattern: &'e BindingPattern<'a>) -> Option<Vec<Taken<'e, 'a>>> {
    let BindingPattern::ObjectPattern(pattern) = pattern else {
        return None;
    };
    if pattern.rest.is_some() || pattern.properties.is_empty() {
        return None;
    }
    let taken = pattern.properties.iter().map(|property| {
        let PropertyKey::StaticIdentifier(key) = &property.key else {
            return None;
        };
        let (variable, default) = match &property.value {
            BindingPattern::AssignmentPattern(it) => (&it.left, Some(&it.right)),
            variable => (variable, None),
        };
        let BindingPattern::BindingIdentifier(id) = variable else {
            return None;
        };
        Some(Taken {
            name: &key.name,
            symbol: id.symbol_id.get()?,
            default,
        })
    });
    taken.collect()
}

/// The `let` or `const` that a loop gives the elements, if that is all it does with them.
pub fn element_variable(it: &ForOfStatement<'_>) -> Option<SymbolId> {
    let ForStatementLeft::VariableDeclaration(declaration) = &it.left else {
        return None;
    };
    let BindingPattern::BindingIdentifier(id) = &declaration.declarations.first()?.id else {
        return None;
    };
    let kind = declaration.kind;
    (!it.r#await && !kind.is_var() && !kind.is_using())
        .then(|| id.symbol_id.get())
        .flatten()
}

impl Structs {
    /// Whether a variable is that of a class that has no object.
    pub fn is_class(&self, symbol: SymbolId) -> bool {
        self.classes.contains(&symbol) || self.unused.values().any(|unused| *unused == symbol)
    }
}

/// Finds the fields that can lead back to their instance, once all have their types.
pub fn find_cycles(structs: &mut [Struct]) {
    // Values can lead to closures, and those to what they hold.
    let values = structs.len();
    let target = |field: &Field| match field.ty {
        Type::Instance(ty) => Some(ty.of.0),
        Type::Any | Type::Unknown | Type::Undefined => Some(values),
        Type::Number
        | Type::OptionalNumber
        | Type::Boolean
        | Type::OptionalBoolean
        | Type::String
        | Type::OptionalString => None,
    };
    let captured = structs.iter().enumerate();
    let captured = captured.filter(|(_, it)| it.is_captured);
    let captured = captured.map(|(index, _)| index).collect();
    let targets: Vec<Vec<usize>> = structs
        .iter()
        .map(|it| it.fields.iter().filter_map(target).collect())
        .chain([captured])
        .collect();
    let reaches = |from: usize, to: usize| {
        let mut seen = vec![false; targets.len()];
        let mut open = vec![from];
        while let Some(next) = open.pop() {
            if next == to {
                return true;
            }
            if !std::mem::replace(&mut seen[next], true) {
                open.extend(&targets[next]);
            }
        }
        false
    };
    for (index, it) in structs.iter_mut().enumerate() {
        for field in &mut it.fields {
            field.is_link = target(field).is_some_and(|target| reaches(target, index));
            it.is_cyclic |= field.is_link;
        }
    }
}
