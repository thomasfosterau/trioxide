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
//! What `new Map` and `new Set` make is followed like that as well, if the program only calls their
//! methods ([`MapMethod`]), reads `size` and goes through them.
//!
//! Objects that literals make are followed like that too. Those that end up in the same place are
//! one struct, with the properties of all of them. The module can read and assign those. If it
//! names them by Strings that it calculates, they are dictionaries (`dictionaries.rs`).

mod awaiting;
mod borrowed;
mod boxing;
mod called_fields;
mod claims;
mod class_values;
mod deriving;
mod dictionaries;
mod dictionary_writes;
mod emitters;
mod errors;
mod families;
mod foreign;
mod functions;
mod generators;
mod iterables;
mod kept;
mod named_writes;
mod narrowing;
mod opened;
mod promised;
pub mod replacing;
mod settlers;
mod small;
mod split;
mod units;
mod wanted;

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

use oxc_ast::ast::{
    Argument, ArrayExpression, ArrayExpressionElement, ArrowFunctionBody, ArrowFunctionExpression,
    AssignmentExpression, AssignmentTarget, AssignmentTargetPropertyIdentifier,
    AssignmentTargetPropertyProperty, BinaryExpression, BindingPattern, BindingProperty,
    CallExpression, ChainElement, Class, ClassElement, ComputedMemberExpression,
    ConditionalExpression, Declaration, Decorator, DoWhileStatement, ExportDefaultDeclarationKind,
    ExportSpecifier, Expression, ExpressionStatement, ForInStatement, ForOfStatement, ForStatement,
    ForStatementLeft, FormalParameters, Function, IdentifierReference, IfStatement,
    LogicalExpression, MethodDefinition, NewExpression, NewTarget, ObjectExpression,
    ObjectPropertyKind, PrivateFieldExpression, PrivateInExpression, Program, PropertyKey,
    ReturnStatement, SimpleAssignmentTarget, SpreadElement, Statement, StaticMemberExpression,
    Super, SwitchStatement, TaggedTemplateExpression, TemplateLiteral, ThisExpression,
    ThrowStatement, TryStatement, UnaryExpression, UpdateExpression, VariableDeclaration,
    VariableDeclarator, WhileStatement, YieldExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{AstNodes, Scoping};
use oxc_span::{GetSpan as _, Span};
use oxc_syntax::{
    node::NodeId,
    operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator},
    scope::ScopeFlags,
    symbol::SymbolId,
};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_types::Written;

pub use self::{
    awaiting::{Maker, MappedAll, all_of, awaited_all, awaited_call, given_to_all, held},
    claims::{Claim, Uses},
    wanted::{Wanted, names_of},
    deriving::{Derived, Derives, Deriving, Handler, returns_promise},
    dictionaries::{
        INDEXES, MatchMethod, Separator, element_name, from_entries, is_bare_object, match_call,
        name_variable, object_assign, object_items, own_test, plain_name, split_call,
    },
    emitters::EMITTER,
    errors::ErrorStatement,
    families::Families,
    functions::{THIS, parameter_field},
    iterables::{
        implied_call, implied_call_at, symbol_function, symbol_in_errors, symbol_key, symbol_name,
    },
    narrowing::Narrowing,
    promised::MadePromise,
    settlers::Settler,
    split::{Splits, property_name},
};
use self::{
    boxing::Boxes,
    dictionaries::Turn,
    dictionary_writes::Dictionaries,
    errors::can_give_error,
    families::{Target, super_call},
    narrowing::Allowed,
    units::{Extent, Units},
};
pub use self::{kept::is_plain, named_writes::NamedWrites};
use crate::lower::constants::is_long_table;
use crate::{
    analysis::{Direct, FunctionPlace, Rest, Type, is_decorated},
    bigints::Width,
    bound_methods::own_method,
    class_variables::had_no_dead_zone,
    copies::is_copy,
    declared::{
        Declared, DeclaredPrimitive, DeclaredResult, DeclaredShape, declared_class, declared_object,
        tested_object,
        declared_fields, declared_primitive, has_any_receiver, holds_objects, json_parse,
        untyped_name,
    },
    globals::Pattern,
    guesses::is_guess,
    integers::Range,
    intrinsics::{Changes, native_error},
    module::Variable,
    named_callbacks,
    statics::original_name,
};

/// A class whose instances are Rust structs: an index into [`Structs::all`], and
/// [whether](Struct::is_small) they are passed by value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StructId(pub usize, bool);

impl StructId {
    /// See [`Struct::is_small`].
    pub fn is_small(self) -> bool {
        self.1
    }
}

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
    /// Whether a copy of an instance can't be told apart from it, and is as cheap as counting. So
    /// instances have no place of their own on the heap.
    pub is_small: bool,
    /// Its class and those that extend it, which have no objects, or none for a list or
    /// literals. An instance has the number of its class in here, if there are several.
    pub classes: Vec<StructClass>,
    pub form: Form,
    /// Those of the classes, or one for all elements of a list, for all keys and for all values of
    /// a `Map` or dictionary, or for all elements of a `Set`.
    pub fields: Vec<Field>,
    /// What each literal gives its objects. Empty if something else makes such objects too.
    pub shapes: Vec<Shape>,
    /// Those of the enum that has some of the fields, if there is one.
    pub variants: Vec<Variant>,
    /// Whether its instances can be part of a cycle.
    pub is_cyclic: bool,
    /// Whether closures can hold its instances.
    pub is_captured: bool,
    /// Whether `JSON.stringify` writes its instances, which has the fields in their order.
    pub is_written: bool,
    /// What stands for the calls of `toJSON` that this does, and whether that can return
    /// `undefined`.
    pub json_call: Option<(NodeId, bool)>,
    /// Whether `console` prints its instances, which has the fields in their order too.
    pub is_shown: bool,
    /// Whether `structuredClone` copies its instances.
    pub is_cloned: bool,
    /// The only function of this kind, if only typed code uses it.
    pub only: Option<NodeId>,
    /// Whether `in` looks for one of its fields by name, so that a variant says which it has.
    pub is_searched: bool,
    /// What calls pass to the only function that this stands for, if that is the one of a
    /// [`Place::Called`], which no value is.
    pub called: Option<Passed>,
    /// Whether its objects hold what the functions of such fields capture.
    pub has_captures: bool,
    /// How instances are put in objects, if they are.
    pub boxing: Option<Boxing>,
    /// Whether code that doesn't know its class can get its instances, as objects that stand for
    /// them.
    pub is_opened: bool,
    /// Whether functions that nothing is known of become ones of this kind.
    pub is_foreign: bool,
    /// Whether what each function of this kind returns is a promise. The field for that is of the
    /// type that the promise is for.
    pub settles: bool,
    /// Whether calls of functions of this kind say how many arguments they pass, for
    /// `arguments.length`.
    pub counts_arguments: bool,
    /// Whether other objects can become such objects of a literal, as untyped code can call their
    /// methods on those.
    pub is_adopting: bool,
    /// The fields of an opened object that a literal makes, in the order of the properties, if all
    /// have the same. Otherwise its variants say that.
    pub given: Vec<usize>,
    /// The field of a property that an opened object may get after the literal made it. It is
    /// `undefined` until then.
    pub late: Option<usize>,
    /// The fields that something assigns after the constructor of the instance is done, or that
    /// could, for a class.
    pub reassigned: Vec<usize>,
    /// The names that a literal gives a dictionary, in their order, if they are chosen among the
    /// texts of the program. Others can have been added or deleted.
    pub first_names: Vec<String>,
    /// Whether some names of the properties of a dictionary are Numbers.
    pub is_numbered: bool,
    /// The names that the literals give a dictionary, in their order, if they could have made
    /// objects that always have the same.
    pub turned: Vec<String>,
    /// What `object[name]` evaluates to for a name that the program calculates, if it reads some
    /// that way.
    pub by_name: Option<Type>,
}

/// The number of [`Struct::primitives`] among the kinds, and where that is in the graph.
const NONE: usize = usize::MAX;

impl Struct {
    /// What stands for the instances in unions of primitive types, like `number | null`, which
    /// have none: `js::Primitives` of the runtime.
    fn primitives() -> Self {
        Self {
            is_cloned: false,
            only: None,
            name: String::new(),
            module: NONE,
            is_shared: true,
            classes: Vec::new(),
            form: Form::Object,
            fields: Vec::new(),
            shapes: Vec::new(),
            variants: Vec::new(),
            is_cyclic: false,
            is_captured: false,
            is_written: false,
            json_call: None,
            is_shown: false,
            is_searched: false,
            called: None,
            settles: false,
            counts_arguments: false,
            has_captures: false,
            boxing: None,
            is_small: false,
            is_opened: false,
            is_foreign: false,
            is_adopting: false,
            given: Vec::new(),
            late: None,
            reassigned: Vec::new(),
            first_names: Vec::new(),
            is_numbered: false,
            turned: Vec::new(),
            by_name: None,
        }
    }

    /// Whether this is for unions that have no instances, which the runtime declares.
    pub fn is_primitives(&self) -> bool {
        self.module == NONE
    }
}

/// What an object literal gives its objects.
#[derive(Debug, Clone)]
pub struct Shape {
    /// Where its module is in the graph.
    pub module: usize,
    pub node: NodeId,
    /// The fields by their numbers, in their order in the object.
    pub fields: Vec<usize>,
    /// Those that get a text that is a literal too.
    pub texts: Vec<(usize, String)>,
}

impl Shape {
    /// The literal that it gives a field.
    pub fn text(&self, field: usize) -> Option<&str> {
        let mut texts = self.texts.iter();
        let (_, text) = texts.find(|(of, _)| *of == field)?;
        Some(text)
    }
}

/// One of the variants of the enum in a struct.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    /// The fields that its objects have, by their numbers. If `console` prints them, all of its
    /// objects have all of these in this order.
    pub given: Vec<usize>,
    /// The fields in it, by their numbers.
    pub fields: Vec<usize>,
    /// What the field that is a [`Place::Discriminant`] holds.
    pub tag: Option<String>,
}

/// Where a struct has a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Place {
    #[default]
    Struct,
    /// In some of the variants of its enum.
    Variant,
    /// Nowhere, as the variant says what it holds.
    Discriminant,
    /// Nowhere, as it is a method that the instance binds to itself.
    Bound,
    /// Nowhere, as calls pass the instance to the code of its function.
    Called,
}

/// What the function of a [`Place::Called`] gets besides `this` and its arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Passed {
    Nothing,
    /// The instance with the field, which is the `this` around it.
    Instance,
    /// The object with the field, which holds what its functions capture.
    Object,
}

/// A class whose instances are of a struct.
#[derive(Debug, Clone)]
pub struct StructClass {
    pub name: String,
    /// Where its module is in the graph.
    pub module: usize,
    /// Nothing for what classes have in common that extend nothing.
    pub node: Option<NodeId>,
    /// The one it extends, by its number.
    pub parent: Option<usize>,
    /// The language's class of errors that it extends, if it does.
    pub native: Option<&'static str>,
    /// Whether it extends the `EventEmitter` of `node:events`.
    pub is_emitter: bool,
    /// Whether it extends `Map` or `Set`.
    pub is_kept: bool,
    /// Whether anything makes instances of it, or of one that extends it.
    pub is_used: bool,
    /// Whether anything makes instances of exactly this class.
    pub is_constructed: bool,
    /// Whether the program uses the class as a value.
    pub is_value: bool,
    /// The fields that are public in the order that its instances get them, by their numbers, if
    /// that is always the same.
    pub properties: Option<Vec<usize>>,
    /// The same if some come later, when each does. Only if the struct's instances can be in any
    /// value.
    pub shown: Vec<Shown>,
    /// The names of its methods, and inherited ones, that code may replace for one instance, which
    /// all calls allow for.
    pub replaceable: Vec<String>,
    /// Whether making an instance checks that the class is declared: another module in a cycle of
    /// imports could do it before.
    pub is_checked: bool,
    /// The function of its constructor, if it has one.
    pub constructor: Option<NodeId>,
    /// That of the closest class it extends otherwise.
    pub runs: Option<FunctionPlace>,
    /// The functions of the methods that are called.
    pub methods: Vec<NodeId>,
    /// Whether any of its fields has an initialiser.
    pub has_initializers: bool,
    /// The fields that its declarations make `undefined` when something could have used the
    /// instance already, by their numbers.
    pub resets: Vec<usize>,
    /// The functions and field definitions in which `this` is an instance.
    pub frames: Vec<NodeId>,
}

/// A public field that instances of a class have, or can get.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    /// Its number.
    pub field: usize,
    /// How many classes are above the one that always gives it to them. `None` if they only get it
    /// when something assigns it.
    pub class: Option<usize>,
    /// Whether it is a method bound to the instance, which only its object has.
    pub is_bound: bool,
}

impl StructClass {
    /// The fields of the struct that the objects of instances show, by their numbers.
    pub fn fields_shown(&self) -> impl Iterator<Item = usize> {
        let shown = self.shown.iter().filter(|it| !it.is_bound);
        shown.map(|it| it.field)
    }

    /// How many classes are above it, if instances could get other fields before those that it
    /// always gives them.
    pub fn begins(&self, structure: &Struct) -> Option<usize> {
        let mut above = 0;
        let mut parent = self.parent;
        while let Some(class) = parent {
            above += 1;
            parent = structure.classes[class].parent;
        }
        let comes_later = above > 0 && self.shown.iter().any(|it| it.class.is_none());
        let gives = self.shown.iter().any(|it| it.class == Some(above));
        (comes_later && gives).then_some(above)
    }
}

impl Struct {
    /// Its number, given where it is in [`Structs::all`].
    pub fn id(&self, index: usize) -> StructId {
        StructId(index, self.is_small)
    }

    /// Whether instances only get some of their public fields at some time, and their objects have
    /// to show that.
    pub fn has_late_fields(&self) -> bool {
        let mut shown = self.classes.iter().flat_map(|it| &it.shown);
        self.late.is_some() || shown.any(|it| it.class.is_none() || it.is_bound)
    }

    /// How many words a `js::Late` needs for what instances of any of its classes can get. An
    /// assignment is also noted for one of a class that always has the field, if another class of
    /// the family doesn't.
    pub fn late_words(&self) -> usize {
        let steps = self.classes.iter().map(|class| {
            let above = class.shown.iter().filter_map(|it| it.class).max();
            let noted = class.shown.iter().filter(|it| self.is_late(it.field));
            noted.count() + above.unwrap_or(0)
        });
        steps.max().unwrap_or(0).div_ceil(opened::ROOM).max(1)
    }

    /// Whether this is such a field.
    pub fn is_late(&self, field: usize) -> bool {
        let mut shown = self.classes.iter().flat_map(|it| &it.shown);
        self.late == Some(field) || shown.any(|it| it.field == field && it.class.is_none())
    }

    /// Whether its instances can be of several classes.
    pub fn is_family(&self) -> bool {
        self.classes.len() > 1 || self.is_error() || self.is_emitter() || self.kept().is_some()
    }

    /// Whether some of its classes extend `EventEmitter`.
    pub fn is_emitter(&self) -> bool {
        self.classes.iter().any(|it| it.is_emitter)
    }

    /// Whether instances of a class have what `EventEmitter` gives them.
    pub fn is_emitter_class(&self, class: usize) -> bool {
        let line = std::iter::successors(Some(class), |class| self.classes[*class].parent);
        line.into_iter().any(|it| self.classes[it].is_emitter)
    }

    /// The field that holds the collection that instances are, if some of its classes extend `Map`
    /// or `Set`.
    pub fn kept(&self) -> Option<usize> {
        let mut classes = self.classes.iter();
        classes.any(|it| it.is_kept).then_some(())?;
        self.fields.iter().position(|it| it.name == kept::FIELD)
    }

    /// Whether instances of a class are such a collection.
    pub fn is_kept_class(&self, class: usize) -> bool {
        let line = std::iter::successors(Some(class), |class| self.classes[*class].parent);
        line.into_iter().any(|it| self.classes[it].is_kept)
    }

    /// Whether some of its classes extend one of the language's classes of errors.
    pub fn is_error(&self) -> bool {
        self.classes.iter().any(|it| it.native.is_some())
    }

    /// Whether instances of a class have what `Error` gives them.
    pub fn is_error_class(&self, class: usize) -> bool {
        let line = std::iter::successors(Some(class), |class| self.classes[*class].parent);
        line.into_iter().any(|it| self.classes[it].native.is_some())
    }

    /// The field with the message of an error.
    pub fn message(&self) -> Option<usize> {
        self.fields.iter().position(|it| it.name == errors::MESSAGE)
    }

    /// The type of the elements, for a list: instances or Numbers.
    pub fn element(&self) -> Option<Type> {
        (self.form == Form::List).then(|| self.fields[0].ty)
    }

    /// The types of the keys and values, for a `Map` or dictionary, or of the elements, for a
    /// `Set`.
    pub fn entry(&self) -> Option<(Type, Option<Type>)> {
        match self.form {
            Form::Map | Form::Record => Some((self.fields[0].ty, Some(self.fields[1].ty))),
            Form::Set => Some((self.fields[0].ty, None)),
            _ => None,
        }
    }
}

/// What the instances of a struct are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Class,
    /// Objects that literals make.
    Object,
    /// Arrays that literals make, with a field for each element.
    Tuple,
    /// Objects whose properties are of one type and have any names.
    Record,
    List,
    Map,
    Set,
    /// What function expressions make. The fields are for what it returns and is passed.
    Function,
    /// What calls of async functions make. The field is for what that returns.
    Promise,
}

/// The methods of `Map`s and `Set`s, except for those that make iterators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapMethod {
    Get,
    Has,
    Set,
    Add,
    Delete,
    Clear,
    ForEach,
}

impl MapMethod {
    pub fn named(name: &str, form: Form) -> Option<Self> {
        Some(match (name, form) {
            ("get", Form::Map) => Self::Get,
            ("set", Form::Map) => Self::Set,
            ("add", Form::Set) => Self::Add,
            ("has", Form::Map | Form::Set) => Self::Has,
            ("delete", Form::Map | Form::Set) => Self::Delete,
            ("clear", Form::Map | Form::Set) => Self::Clear,
            ("forEach", Form::Map | Form::Set) => Self::ForEach,
            _ => return None,
        })
    }

    /// How many arguments it has.
    pub fn count(self) -> usize {
        match self {
            Self::Clear => 0,
            Self::Set => 2,
            _ => 1,
        }
    }
}

/// What going through a list, `Map` or `Set` gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Items {
    /// The elements of a list.
    Elements,
    /// The keys of a `Map`, or elements of a `Set`.
    Keys,
    /// The values of a `Map`.
    Values,
    /// Arrays with a key and a value each.
    Entries,
}

impl Items {
    /// What going through a list or collection itself gives.
    pub fn of(form: Form) -> Option<Self> {
        match form {
            Form::List => Some(Self::Elements),
            Form::Map => Some(Self::Entries),
            Form::Set => Some(Self::Keys),
            Form::Class
            | Form::Object
            | Form::Tuple
            | Form::Record
            | Form::Function
            | Form::Promise => None,
        }
    }

    /// What the iterator gives that a method of a collection makes.
    pub fn named(name: &str, form: Form) -> Option<Self> {
        match (name, form) {
            ("keys", Form::Map) | ("keys" | "values", Form::Set) => Some(Self::Keys),
            ("values", Form::Map) => Some(Self::Values),
            ("entries", Form::Map) => Some(Self::Entries),
            _ => None,
        }
    }
}

/// The receiver and name of a call without arguments of a method that can make an iterator.
pub fn iterator_call<'e, 'a>(it: &'e Expression<'a>) -> Option<(&'e Expression<'a>, &'e str)> {
    let Expression::CallExpression(call) = it.get_inner_expression() else {
        return None;
    };
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return None;
    };
    let is_plain = !call.optional && !member.optional && call.arguments.is_empty();
    let name = member.property.name.as_str();
    (is_plain && matches!(name, "keys" | "values" | "entries")).then_some((&member.object, name))
}

/// The array that a loop goes through with `array.entries()` or `array.keys()`, and what the loop
/// gives its variables then. If that is something else, then this is no such loop.
pub fn numbered_loop<'e, 'a>(
    it: &'e ForOfStatement<'a>,
) -> Option<(&'e Expression<'a>, LoopVariables)> {
    let (object, name) = iterator_call(&it.right)?;
    let variables = LoopVariables::of(it)?;
    (name == variables.numbered_method()).then_some((object, variables))
}

/// The same for `collection.keys().next()`, which finds the first key, or value.
pub fn first_call<'e, 'a>(it: &'e CallExpression<'a>) -> Option<(&'e Expression<'a>, &'e str)> {
    let Expression::StaticMemberExpression(member) = &it.callee else {
        return None;
    };
    let is_plain = !it.optional && !member.optional && it.arguments.is_empty();
    let is_next = is_plain && member.property.name == "next";
    iterator_call(&member.object).filter(|(_, name)| is_next && *name != "entries")
}

/// What `Array.from(iterable)` makes an array of.
pub fn array_from<'e, 'a>(it: &'e CallExpression<'a>) -> Option<&'e Expression<'a>> {
    let Expression::StaticMemberExpression(member) = &it.callee else {
        return None;
    };
    let is_array = matches!(&member.object, Expression::Identifier(id) if id.name == "Array");
    let is_plain = !it.optional && !member.optional && member.property.name == "from";
    match &it.arguments[..] {
        [iterable] if is_array && is_plain => iterable.as_expression(),
        _ => None,
    }
}

/// What `Array.isArray(value)` is asked about. If `Array` is a variable, then this is no such call.
pub fn array_test<'e, 'a>(it: &'e CallExpression<'a>) -> Option<&'e Expression<'a>> {
    let Expression::StaticMemberExpression(member) = &it.callee else {
        return None;
    };
    let is_array = matches!(&member.object, Expression::Identifier(id) if id.name == "Array");
    let is_plain = !it.optional && !member.optional && member.property.name == "isArray";
    match &it.arguments[..] {
        [value] if is_array && is_plain => value.as_expression(),
        _ => None,
    }
}

/// What `JSON.stringify(value)` or `JSON.stringify(value, null, gap)` is given, with the text that
/// indents each level. If `JSON` is a variable, then this is no such call.
pub fn json_stringify<'e, 'a>(it: &'e CallExpression<'a>) -> Option<(&'e Expression<'a>, String)> {
    let (value, gap) = match &it.arguments[..] {
        [value] => (value, String::new()),
        [
            value,
            Argument::NullLiteral(_),
            Argument::NumericLiteral(count),
        ] => {
            let count = (1..=10_u8).rev().find(|it| f64::from(*it) <= count.value);
            (value, " ".repeat(count.unwrap_or_default().into()))
        }
        [
            value,
            Argument::NullLiteral(_),
            Argument::StringLiteral(gap),
        ] => {
            let gap = gap.value.as_str()?;
            (
                value,
                (gap.is_ascii() && gap.len() <= 10).then(|| gap.to_owned())?,
            )
        }
        _ => return None,
    };
    let value = value
        .as_expression()
        .filter(|_| is_json_call(it, "stringify"))?;
    Some((value, gap))
}

/// What `structuredClone(value)` is given, with the name. If that is a variable, then this is no
/// such call.
pub fn structured_clone<'e, 'a>(
    it: &'e CallExpression<'a>,
) -> Option<(&'e IdentifierReference<'a>, &'e Expression<'a>)> {
    let (Expression::Identifier(id), [value]) = (&it.callee, &it.arguments[..]) else {
        return None;
    };
    let value = value.as_expression()?;
    (!it.optional && id.name == "structuredClone").then_some((id, value))
}

/// The `console` of a call that prints its arguments. If that is a variable, then this is no such
/// call.
pub fn print_console<'e, 'a>(it: &'e CallExpression<'a>) -> Option<&'e IdentifierReference<'a>> {
    let Expression::StaticMemberExpression(member) = &it.callee else {
        return None;
    };
    let Expression::Identifier(console) = &member.object else {
        return None;
    };
    let is_print = !it.optional
        && !member.optional
        && console.name == "console"
        && matches!(
            member.property.name.as_str(),
            "log" | "error" | "warn" | "info" | "debug"
        );
    is_print.then_some(console)
}

pub fn is_json_call(it: &CallExpression<'_>, name: &str) -> bool {
    matches!(&it.callee, Expression::StaticMemberExpression(member)
        if !it.optional
            && !member.optional
            && member.property.name == name
            && matches!(&member.object, Expression::Identifier(id) if id.name == "JSON"))
}

/// The keys and values that `new Map([[key, value], …])` starts with.
pub fn map_entries<'e, 'a>(it: &'e Expression<'a>) -> Option<Vec<[&'e Expression<'a>; 2]>> {
    let Expression::ArrayExpression(it) = it.get_inner_expression() else {
        return None;
    };
    let entry =
        |it: &'e ArrayExpressionElement<'a>| match it.as_expression()?.get_inner_expression() {
            Expression::ArrayExpression(it) => match &it.elements[..] {
                [key, value] => Some([key.as_expression()?, value.as_expression()?]),
                _ => None,
            },
            _ => None,
        };
    it.elements.iter().map(entry).collect()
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
    LastIndexOf,
    Includes,
    Slice,
    Fill,
    Reverse,
    /// Of lists.
    Flat,
    With,
    ToReversed,
    ToSorted,
    ToSpliced,
    /// Not of instances.
    Join,
    ForEach,
    Some,
    Every,
    Find,
    FindIndex,
    FindLast,
    FindLastIndex,
    Map,
    FlatMap,
    Filter,
    Reduce,
    ReduceRight,
    Sort,
    /// Not a method, but `new Promise(…)`, which calls its function right away too.
    Settle,
    /// Not of lists, but the method of Strings.
    Replace,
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

    /// Whether it makes a list with some of the same elements.
    fn copies_elements(self) -> bool {
        matches!(
            self,
            Self::Concat
                | Self::Filter
                | Self::Slice
                | Self::ToReversed
                | Self::ToSorted
                | Self::ToSpliced
                | Self::With
        )
    }

    /// Whether its arguments are elements.
    pub fn takes_elements(self) -> bool {
        matches!(
            self,
            Self::Push
                | Self::Unshift
                | Self::Fill
                | Self::IndexOf
                | Self::LastIndexOf
                | Self::Includes
        )
    }

    /// Whether it looks for something among the elements.
    pub fn is_search(self) -> bool {
        matches!(self, Self::IndexOf | Self::LastIndexOf | Self::Includes)
    }

    /// Whether it calls its function for holes too.
    pub fn visits_holes(self) -> bool {
        matches!(
            self,
            Self::Find | Self::FindIndex | Self::FindLast | Self::FindLastIndex
        )
    }

    /// Whether it gives its function the last result, and can be given what to start with.
    pub fn is_reduction(self) -> bool {
        matches!(self, Self::Reduce | Self::ReduceRight)
    }

    /// Whether it gives its function two elements.
    pub fn is_sort(self) -> bool {
        matches!(self, Self::Sort | Self::ToSorted)
    }

    /// Whether it returns one of the elements.
    pub fn gives_element(self) -> bool {
        matches!(
            self,
            Self::At | Self::Pop | Self::Shift | Self::Find | Self::FindLast
        )
    }

    /// Those of its arguments that it adds to the list, of which some can be spread.
    pub fn items<'e, 'a>(self, arguments: &'e [Argument<'a>]) -> &'e [Argument<'a>] {
        match self {
            Self::Push | Self::Unshift => arguments,
            Self::Splice | Self::ToSpliced => arguments.get(2..).unwrap_or_default(),
            _ => &[],
        }
    }

    /// How many arguments the function it is given can take, without the array itself, and what
    /// it does with what that returns.
    pub fn callback(self) -> Option<(usize, Results)> {
        Some(match self {
            Self::ForEach | Self::Settle => (2, Results::Nothing),
            Self::Some | Self::Every | Self::Filter => (2, Results::Condition),
            _ if self.visits_holes() => (2, Results::Condition),
            Self::Map | Self::FlatMap => (2, Results::Value),
            // It depends on the pattern.
            Self::Replace => (0, Results::Value),
            _ if self.is_reduction() => (3, Results::Value),
            _ if self.is_sort() => (2, Results::Number),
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
            "lastIndexOf" => Self::LastIndexOf,
            "includes" => Self::Includes,
            "slice" => Self::Slice,
            "fill" => Self::Fill,
            "reverse" => Self::Reverse,
            "flat" => Self::Flat,
            "with" => Self::With,
            "toReversed" => Self::ToReversed,
            "toSorted" => Self::ToSorted,
            "toSpliced" => Self::ToSpliced,
            "join" => Self::Join,
            "forEach" => Self::ForEach,
            "some" => Self::Some,
            "every" => Self::Every,
            "find" => Self::Find,
            "findIndex" => Self::FindIndex,
            "findLast" => Self::FindLast,
            "findLastIndex" => Self::FindLastIndex,
            "map" => Self::Map,
            "flatMap" => Self::FlatMap,
            "filter" => Self::Filter,
            "reduce" => Self::Reduce,
            "reduceRight" => Self::ReduceRight,
            "sort" => Self::Sort,
            _ => return None,
        })
    }
}

/// A function in the source that a call passes to a method of arrays.
#[derive(Clone, Copy)]
pub struct Callback<'e, 'a> {
    pub method: ListMethod,
    /// An arrow function or a function expression, unless it is [given](Self::given).
    pub function: &'e Expression<'a>,
    /// What `reduce` starts with.
    pub initial: Option<&'e Expression<'a>>,
}

impl<'e, 'a> Callback<'e, 'a> {
    pub fn of(call: &'e CallExpression<'a>) -> Option<Self> {
        Self::any(call)
            .filter(Self::is_written)
            .or_else(|| Some(replacing::replacement(call)?.0))
    }

    /// The same for a function that isn't written there, which any expression can give.
    pub fn given(call: &'e CallExpression<'a>) -> Option<Self> {
        let it = Self::any(call).filter(|it| !it.is_written())?;
        (it.method != ListMethod::FlatMap).then_some(it)
    }

    fn is_written(&self) -> bool {
        matches!(
            self.function,
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
        )
    }

    fn any(call: &'e CallExpression<'a>) -> Option<Self> {
        let Expression::StaticMemberExpression(member) = &call.callee else {
            return None;
        };
        let method = ListMethod::named(&member.property.name)?;
        method.callback()?;
        let (function, initial) = match &call.arguments[..] {
            [function] => (function, None),
            [function, initial] if method.is_reduction() => {
                (function, Some(initial.as_expression()?))
            }
            _ => return None,
        };
        let function = function.as_expression()?;
        (!call.optional).then_some(Self {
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
    /// Whether it only ever holds texts that are literals in the program, or `undefined`, and
    /// keeps the number of one of those.
    pub is_tag: bool,
    /// Whether nothing assigns it once its object is made, or for a list, nothing adds elements.
    pub is_fixed: bool,
    /// The same, except that the collector clears it once nothing uses the object.
    pub is_lasting: bool,
    /// Whether it is fixed, but what it holds can hold others of the same kind, and so on.
    pub is_nested: bool,
    /// What it can be if it is an `i64`.
    pub range: Option<Range>,
    /// What it holds, if that is always one of what is kept as any value but has a type.
    pub kept: Option<Type>,
    /// What the program declares it to be, besides `undefined`. That is its type if what it is
    /// given could be anything.
    pub declared: Option<Primitive>,
    pub place: Place,
}

impl Field {
    /// The type of its values.
    pub fn known(&self) -> Type {
        self.kept.unwrap_or(self.ty)
    }

    /// The number of the struct whose instances it holds.
    fn held(&self) -> Option<usize> {
        self.ty.structure().map(|of| of.0)
    }
}

/// Something that gives a field a value.
#[derive(Debug, Clone, Copy)]
pub enum Assigned<'a> {
    Value(&'a Expression<'a>),
    /// `a.b += c` and so on.
    Compound(&'a AssignmentExpression<'a>),
    /// `++` and `--`.
    Update(&'a UpdateExpression<'a>),
    /// The property of an object that a literal spreads.
    Property(&'a Expression<'a>, &'a str),
    /// Something that isn't in the source, of this type.
    Known(Type),
    /// What a function of the module returns.
    Result(NodeId),
    /// What is in another field.
    Field(StructId, usize),
    Undefined,
}

/// How instances of a struct are put in objects.
#[derive(Debug, Clone)]
pub struct Boxing {
    /// Whether what the object shows can never change.
    pub is_fixed: bool,
}

/// The expressions that evaluate to instances.
#[derive(Debug, Default)]
pub struct InstanceTypes {
    all: FxHashMap<NodeId, InstanceType>,
    /// Those whose instances are put in objects right away. So they evaluate to any value.
    boxed: FxHashSet<NodeId>,
    /// Those that give any value, which has to be an object that stands for an instance.
    claimed: FxHashMap<NodeId, (Claim, InstanceType)>,
    /// The one of those of which the lowering needs the instance now, or the value.
    open: Cell<Option<NodeId>>,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "they are used as maps, together with others"
)]
impl InstanceTypes {
    pub fn get(&self, node: &NodeId) -> Option<&InstanceType> {
        let own = || self.all.get(node).filter(|_| !self.is_boxed(*node));
        self.claim(*node).map(|(_, ty)| ty).or_else(own)
    }

    /// What an expression has to be an instance of, if it gives any value.
    pub fn claim(&self, node: NodeId) -> Option<(&Claim, &InstanceType)> {
        let (claim, ty) = self.claimed.get(&node)?;
        (self.open.get() != Some(node)).then_some((claim, ty))
    }

    pub fn contains_key(&self, node: &NodeId) -> bool {
        self.get(node).is_some()
    }

    /// The type of an instance, even if it is put in an object right away.
    pub fn of_instance(&self, node: NodeId) -> Option<InstanceType> {
        self.all.get(&node).copied()
    }

    pub fn keys(&self) -> impl Iterator<Item = &NodeId> {
        self.all.keys()
    }

    fn insert(&mut self, node: NodeId, ty: InstanceType) {
        self.all.insert(node, ty);
    }

    /// Whether the instance that this evaluates to is put in an object.
    pub fn is_boxed(&self, node: NodeId) -> bool {
        self.boxed.contains(&node) && self.open.get() != Some(node)
    }

    /// Has the expression evaluate to the instance until this is called with what it returns.
    pub fn open(&self, node: Option<NodeId>) -> Option<NodeId> {
        self.open.replace(node)
    }
}

/// The results for one module.
#[derive(Debug, Default)]
pub struct Structs {
    /// Those of the whole program.
    pub all: Rc<Vec<Struct>>,
    /// The texts that are literals and may be in what holds a tag.
    pub tags: Rc<Vec<String>>,
    /// The variables and functions that only hold and return those, or `undefined`.
    pub texts: Texts,
    /// The variables of the module's classes that are structs.
    pub classes: FxHashSet<SymbolId>,
    /// For each class that is one the struct, and its number among the struct's classes.
    pub by_class: FxHashMap<NodeId, (StructId, usize)>,
    /// What each `new` makes an instance of, by the class's number.
    pub made: FxHashMap<NodeId, usize>,
    /// See [`Splits`].
    pub splits: Splits,
    /// The variant of what each object literal makes, if that is an enum.
    pub variants: FxHashMap<NodeId, usize>,
    /// The object literals whose objects hold what functions among their fields capture, with
    /// those functions.
    pub holders: FxHashMap<NodeId, Vec<NodeId>>,
    /// The constants that hold the object of a literal, whose functions among its fields get them
    /// from the call, with the literal.
    pub itselves: FxHashMap<SymbolId, NodeId>,
    /// The functions that are values and use `this`, with the struct that it is an instance of.
    pub receivers: FxHashMap<NodeId, StructId>,
    /// The `super(…)`s, with the struct and the number of the class they are in.
    pub super_calls: FxHashMap<NodeId, (StructId, usize)>,
    /// The `instanceof`s, with the numbers of the classes for which they are `true`, if the
    /// instance's class makes a difference.
    pub tests: FxHashMap<NodeId, InstanceTest>,
    /// The `instanceof`s, and the names that start inlined calls of static methods, for classes
    /// that code can use before they are declared, with the struct and number of the class.
    pub early: FxHashMap<NodeId, (StructId, usize)>,
    /// The names of classes that are used as values, with the struct and number of the class.
    pub class_values: FxHashMap<NodeId, (StructId, usize)>,
    /// The `it.constructor.name`s and `new.target.name`s of instances, with the numbers of the classes that `it` can be
    /// of and their names.
    pub class_names: FxHashMap<NodeId, Vec<(usize, String)>>,
    /// The expressions of instances of classes that extend `Map`, `Set` or `Array`, or the
    /// `super`s, of which something uses the collection, and the property that it reads to do so.
    pub kept: FxHashMap<NodeId, String>,
    /// The calls of `Object.assign` that assign fields, with the names of those that are only
    /// there in the source if they aren't `undefined`.
    pub assigns: FxHashMap<NodeId, Vec<String>>,
    /// The calls that can run several methods, with the numbers of the classes for which they
    /// run each.
    pub dispatches: FxHashMap<NodeId, Dispatch>,
    /// What those give for instances of the other classes, if they don't throw.
    pub others: FxHashMap<NodeId, Others>,
    /// The names that private fields of the module's classes have in their struct, by the numbers
    /// of their private names.
    pub private_fields: FxHashMap<usize, String>,
    /// The classes, with their variables, that nothing uses.
    pub unused: FxHashMap<NodeId, SymbolId>,
    /// The expressions that evaluate to instances.
    pub types: InstanceTypes,
    /// The expressions that evaluate to an instance or a primitive value, and those of them that
    /// the program found out not to be an instance.
    pub mixed: FxHashMap<NodeId, Type>,
    /// The expressions that evaluate to one of those too, but whose value goes where any can be.
    /// So their type is that of any value everywhere else.
    pub faced: FxHashMap<NodeId, Type>,
    /// The variables that hold instances.
    pub variables: FxHashMap<SymbolId, Type>,
    /// The functions that return instances.
    pub returns: FxHashMap<NodeId, Type>,
    /// The generators that yield instances, whose calls all need no object.
    pub yields: FxHashMap<NodeId, Type>,
    /// The calls and `new`s of the structs' methods and constructors, with the function.
    pub calls: Vec<(NodeId, FunctionPlace)>,
    /// The methods that code which doesn't know their class can call.
    pub exposed: FxHashSet<NodeId>,
    /// The Strings whose characters go to a list or `Set`, as in `[...text]`.
    pub characters: FxHashSet<NodeId>,
    /// The functions that are values without objects.
    pub functions: FxHashSet<NodeId>,
    /// Those of them that nothing calls.
    pub uncalled: FxHashSet<NodeId>,
    /// Those that return a promise which has to be an object after all.
    pub plain: FxHashSet<NodeId>,
    /// The calls of kinds of functions whose calls all [give promises](Struct::settles).
    pub settling: FxHashMap<NodeId, StructId>,
    /// The calls that make a promise without an object, with its kind.
    pub promises: FxHashMap<NodeId, StructId>,
    /// What each `new Promise(…)` makes that needs no objects.
    pub settlers: FxHashMap<NodeId, Settler>,
    /// The calls of `then` and so on whose promises need no objects.
    pub derived: FxHashMap<NodeId, Derived>,
    /// Those whose promise is what a function of such a kind returns.
    pub forwarded: FxHashSet<NodeId>,
    /// The calls of `JSON.parse` that make structs.
    pub parsed: FxHashMap<NodeId, Parsed>,
}

/// The variables and the functions of a module that only hold and return texts that are literals
/// in the program, or `undefined`.
#[derive(Debug, Default)]
pub struct Texts {
    pub variables: FxHashSet<SymbolId>,
    pub results: FxHashSet<NodeId>,
    /// All of these texts, in the first of the modules that they are in.
    pub literals: FxHashSet<String>,
}

/// What a call of `JSON.parse` makes.
#[derive(Debug, Default)]
pub struct Parsed {
    /// Its arrays and objects, by their numbers in the type that it is declared to return. Without
    /// a struct it is any value.
    pub structs: Vec<Option<StructId>>,
    /// The numbers of those that the type has in several places.
    pub shared: Vec<usize>,
    /// The properties that the program checks itself, by the number of their object.
    pub doubted: Vec<(usize, String)>,
}

/// The functions that a call can run, each with the classes of the instances for which it does.
pub type Dispatch = Vec<(Vec<usize>, FunctionPlace)>;

/// What a property is for instances of classes that have no such method or getter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Others {
    Undefined,
    /// The field of the struct.
    Field(StructId, usize),
}

/// What `instanceof` a class, or `in` with a constant name, is for the instances of a struct.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstanceTest {
    Always,
    Never,
    /// Only for the classes with these numbers.
    Classes(Vec<usize>),
    /// For values that hold an instance of the struct, of one of these classes if it has others.
    Boxed(StructId, Option<Vec<usize>>),
    /// For whether any value is an object that stands for an instance of this struct, of one of
    /// these classes if it has others.
    Faced(StructId, Option<Vec<usize>>),
    /// For whether the object of a literal has a property with this name.
    Property(String),
    /// The same, where those that have it never have `undefined` in it.
    Defined(String),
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
    /// The public names of the members of candidates.
    pub names: FxHashSet<&'a str>,
    /// Whether classes stay as they are where the program has them as values, which [`find`] finds
    /// out.
    pub has_plain_classes: bool,
    /// Whether the program uses `node:test`, whose mocks replace properties of its objects.
    pub has_mocks: bool,
    /// The assignments to other properties than members of classes, which it finds too.
    pub named_writes: NamedWrites<'a>,
    /// What [`find`] finds out about the uses of private names.
    pub claims: Uses,
    /// The same for the objects that guesses are about.
    pub wanted: Wanted,
}

/// What is known of the rest of a module.
pub struct ModuleContext<'c, 'a> {
    pub program: &'a Program<'a>,
    /// See [`crate::module::Parsed::written`].
    pub written: &'c FxHashMap<Span, Written>,
    /// See [`crate::declared::Said::lists`].
    pub lists: &'c FxHashSet<Span>,
    /// Whether it is one of the modules that come with the compiler.
    pub is_library: bool,
    pub scoping: &'c Scoping,
    /// The variables of other modules that its imports stand for, except those whose values may
    /// be used in ways that this doesn't see.
    pub imports: FxHashMap<SymbolId, Variable>,
    /// The variables whose every value is in the source, where this sees it.
    pub tracked: Box<dyn Fn(SymbolId) -> bool + 'c>,
    /// The parameters that nothing but calls and other such parameters use.
    pub only_called: FxHashSet<SymbolId>,
    /// Those that code could read before they have a value, which throws. Only a variable for
    /// instances of one kind knows that it has none yet.
    pub needs_instance: Box<dyn Fn(SymbolId) -> bool + 'c>,
    pub direct: &'c FxHashMap<NodeId, Direct>,
    pub direct_calls: &'c FxHashMap<NodeId, NodeId>,
    /// The nodes of each `await Promise.all(list.map((it) => …))`.
    pub mapped: &'c [[NodeId; 3]],
    pub imported_calls: &'c FxHashMap<NodeId, FunctionPlace>,
    /// Each `await Promise.all([…])`, and the calls in the literals of those.
    pub together: &'c FxHashSet<NodeId>,
    /// See [`Analysis::late`](crate::analysis::Analysis::late).
    pub late: &'c FxHashSet<NodeId>,
    pub nodes: &'c AstNodes<'a>,
    /// See [`held`].
    pub held: &'c FxHashMap<SymbolId, NodeId>,
    /// Whether closures share a variable.
    pub is_shared: Box<dyn Fn(SymbolId) -> bool + 'c>,
    /// Whether they share the `this` of a function or field definition.
    pub shares_this: Box<dyn Fn(NodeId) -> bool + 'c>,
    /// Whether a function can wait for something, or a variable is of one.
    pub waits: Box<dyn Fn(NodeId) -> bool + 'c>,
    pub is_waiting: Box<dyn Fn(SymbolId) -> bool + 'c>,
    /// Whether a function captures nothing besides the `this` of a field definition or of the
    /// constructor of a class that extends nothing.
    pub takes_only_this: Box<dyn Fn(NodeId) -> bool + 'c>,
    /// Whether a function captures anything other than what [`Self::itselves`] says.
    pub captures: Box<dyn Fn(NodeId) -> bool + 'c>,
    /// The constants that hold what an object literal makes, if only functions in the literal can
    /// use them before that, and those functions. By the literals.
    pub itselves: FxHashMap<NodeId, (SymbolId, Vec<NodeId>)>,
    pub private_id: Box<dyn Fn(NodeId) -> Option<usize> + 'c>,
    /// The first of these numbers in the module.
    pub first_private: usize,
    /// What an expression always evaluates to, if that is known, and whether it can be `undefined`
    /// instead.
    pub primitive: Box<FindPrimitive<'c, 'a>>,
    /// Whether a call is one of a function of `Math` with the elements of an array.
    pub is_math_spread: Box<dyn Fn(&CallExpression<'a>) -> bool + 'c>,
    /// The constants that a regular expression literal makes.
    pub regexps: FxHashMap<SymbolId, Pattern>,
    /// Whether the program only compares what a node evaluates to, or reads its properties.
    pub only_reads: Box<dyn Fn(NodeId) -> bool + 'c>,
    /// What the program finds out about its variables.
    pub narrowing: Narrowing<'a>,
}

/// A class of the right form.
#[derive(Debug, Clone)]
pub struct Candidate<'a> {
    /// Where its module is in the graph.
    module: usize,
    pub symbol: SymbolId,
    /// Nothing for one that stands for what classes have in common that extend nothing.
    class: Option<&'a Class<'a>>,
    /// The variable of the class it extends.
    extends: Option<Variable>,
    /// Whether nothing else sees an instance until the constructor is done.
    is_hidden: bool,
    /// The language's class of errors that it extends, if it does.
    native: Option<&'static str>,
    /// Whether it extends the `EventEmitter` of `node:events`.
    is_emitter: bool,
    /// The form of the collection of the language that it extends, if it does.
    keeps: Option<Form>,
    /// Whether its constructor gives instances its prototype with `Object.setPrototypeOf`.
    sets_prototype: bool,
    fields: Vec<FieldSource<'a>>,
    /// The names of fields with the types that the program declares for them.
    declared: Vec<&'a str>,
    pub constructor: Option<&'a Function<'a>>,
    methods: Vec<(Key<'a>, &'a Function<'a>)>,
    /// Whether another module in a cycle of imports could use the class before it is declared.
    pub is_checked: bool,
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
    /// The property that holds a method with this name, bound to the instance.
    Bound(&'k str),
    /// The collection that an instance is, of a class that extends `Map` or `Set`.
    Kept,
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
    key: Key<'a>,
}

impl Property<'_, '_> {
    /// The same with the key of its setter.
    fn setter(self) -> Option<Self> {
        let key = self.key.setter()?;
        Some(Self { key, ..self })
    }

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
    /// Whether its declaration gives it to an instance before anything else can see that. It can
    /// still be `undefined` then.
    is_present: bool,
}

/// Finds what an expression always evaluates to.
type FindPrimitive<'c, 'a> = dyn Fn(&Expression<'a>) -> Option<(Primitive, bool)> + 'c;

/// A literal: its module, and its node there.
type LiteralPlace = (usize, NodeId);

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
    const TRUE: Self = Self(2);
    const FALSE: Self = Self(32);
    const BOOLEAN: Self = Self(2 | 32);
    /// A String that is one of the literals in the program.
    const TEXT: Self = Self(4);
    /// Any String.
    const STRING: Self = Self(4 | 8);
    const BIGINT: Self = Self(64);
    /// Anything except an object that stands for an instance: what the program makes itself.
    const MADE: Self = Self(127);
    /// Anything.
    const ANY: Self = Self(255);
    /// What only [`Self::ANY`] and [`Self::MADE`] have.
    const UNKNOWN: Self = Self(16);
    /// An object that stands for an instance of a class.
    const FACE: Self = Self(128);

    fn has(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// Any Boolean if one of them is among these, and any String the same way.
    fn whole(self) -> Self {
        let all = [Self::BOOLEAN, Self::STRING].into_iter();
        all.filter(|it| self.has(*it)).fold(self, Self::join)
    }

    fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    fn join(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// What is left of it if `ToBoolean` of the value is `false`, as far as that is known.
    fn falsy(self) -> Self {
        if self.has(Self::UNKNOWN) || !self.has(Self::FALSE) {
            return self;
        }
        self.without(Self::TRUE)
    }

    /// The Boolean that is one of these, if only one can be.
    fn only(value: bool) -> Self {
        if value { Self::TRUE } else { Self::FALSE }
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
    /// The class that this is, or that the classes extend which this can be, if it is one of
    /// those or nullish.
    makes: Option<usize>,
}

impl Ty {
    const OTHER: Self = Self {
        undefined: false,
        null: false,
        class: None,
        is_mixed: false,
        makes: None,
        others: Kinds::ANY,
    };
    /// An object or function of the program that isn't an instance.
    const MADE: Self = Self::of(Kinds::MADE);
    const NUMBER: Self = Self::of(Kinds::NUMBER);
    const BOOLEAN: Self = Self::of(Kinds::BOOLEAN);
    const STRING: Self = Self::of(Kinds::STRING);
    const TEXT: Self = Self::of(Kinds::TEXT);
    const BIGINT: Self = Self::of(Kinds::BIGINT);
    const UNDEFINED: Self = Self {
        undefined: true,
        null: false,
        class: None,
        is_mixed: false,
        makes: None,
        others: Kinds::NONE,
    };
    const NULL: Self = Self {
        undefined: false,
        null: true,
        class: None,
        is_mixed: false,
        makes: None,
        others: Kinds::NONE,
    };

    const fn of(others: Kinds) -> Self {
        Self {
            others,
            ..Self::OTHER
        }
    }

    /// What a variable that is declared to be of a primitive type can hold.
    fn declared(it: Primitive) -> Self {
        let ty = match it {
            Primitive::Number => Self::NUMBER,
            Primitive::Boolean => Self::BOOLEAN,
            Primitive::String => Self::STRING,
        };
        ty.join(Self::UNDEFINED)
    }

    /// Any value of the primitive types in it.
    fn primitives(self) -> Self {
        Self::of(self.others.whole())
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
            Kinds::BOOLEAN | Kinds::TRUE | Kinds::FALSE => Some(Primitive::Boolean),
            Kinds::STRING | Kinds::TEXT => Some(Primitive::String),
            _ => None,
        }
    }

    /// Whether it is a String.
    fn is_string(self) -> bool {
        !self.undefined && self.primitive() == Some(Primitive::String)
    }

    /// Whether it is always a literal of the program or `undefined`.
    fn is_text(self) -> bool {
        self.others == Kinds::TEXT && self.primitive().is_some()
    }

    /// The type that a list or collection stores for it, if it isn't an instance.
    fn item_type(self) -> Type {
        match (self.primitive(), self.undefined) {
            (Some(Primitive::Number), false) => Type::Number,
            (Some(Primitive::Number), true) => Type::OptionalNumber,
            (Some(Primitive::Boolean), false) => Type::Boolean,
            (Some(Primitive::Boolean), true) => Type::OptionalBoolean,
            (Some(Primitive::String), false) => Type::String,
            (Some(Primitive::String), true) => Type::OptionalString,
            (None, false) if self == Self::BIGINT => Type::BigInt(Width::Unknown),
            (None, true) if self == Self::BIGINT.join(Self::UNDEFINED) => {
                Type::OptionalBigInt(Width::Unknown)
            }
            (None, _) => Type::Any,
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
        let makes = match (self.has_others(), other.has_others()) {
            (true, true) => self.makes.filter(|_| self.makes == other.makes),
            _ => self.makes.or(other.makes),
        };
        Self {
            makes: makes.filter(|_| !is_mixed),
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

    /// What code that leaves it to a field of this type to find what fits can assign to it: any
    /// Boolean where the program only assigns `false`, say, and anything if it only assigns `null`.
    fn assignable(self) -> Self {
        let is_nullish = self.undefined || self.null;
        if is_nullish && self.is_value() && self.others == Kinds::NONE {
            return Self::OTHER;
        }
        Self::of(self.others.whole())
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
        if operator == Some(BinaryOperator::Addition) && (left.is_string() || right.is_string()) {
            return Self::STRING;
        }
        let is_number = match operator {
            Some(BinaryOperator::ShiftRightZeroFill) => true,
            Some(BinaryOperator::Addition) => left.is_numeric() && right.is_numeric(),
            // A Number can't be mixed with a BigInt.
            _ => left.is_numeric() || right.is_numeric(),
        };
        let is_bigint = |ty: Self| ty.others == Kinds::BIGINT && ty.class.is_none() && !ty.null;
        // The same goes for a BigInt.
        let has_bigint = match operator {
            Some(BinaryOperator::Addition) => is_bigint(left) && is_bigint(right),
            _ => is_bigint(left) || is_bigint(right),
        };
        if is_number {
            Self::NUMBER
        } else if has_bigint {
            Self::BIGINT
        } else {
            Self::OTHER
        }
    }

    /// The candidate, if it is an instance of that or nullish.
    fn only(self) -> Option<usize> {
        self.class.filter(|_| !self.has_others())
    }

    /// Whether it can only be `null`, `undefined`, a Boolean, a Number or a String.
    fn is_plain(self) -> bool {
        self.class.is_none() && !self.is_mixed && self != Self::default() && self.is_closed()
    }

    /// Whether it is `null` or of one primitive type, and maybe `undefined`.
    fn is_nullable_primitive(self) -> bool {
        let of_one = [Kinds::NUMBER, Kinds::BOOLEAN, Kinds::STRING];
        self.null && self.class.is_none() && !self.is_mixed && of_one.contains(&self.others.whole())
    }

    /// Whether all that it can be besides instances is one of those.
    fn is_closed(self) -> bool {
        !self.others.has(Kinds::UNKNOWN.join(Kinds::BIGINT))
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
    /// What a generator yields, if nothing needs its object.
    Yield(FunctionPlace),
    /// The elements of a kind of list, or values of a kind of `Map`.
    Element(usize),
    /// The keys of a kind of `Map`, or elements of a kind of `Set`.
    Key(usize),
    /// Whether some objects of a kind lack a property, by the number of its name. It isn't
    /// `undefined` in those, which matters to what spreads them.
    Lacks(usize, usize),
    /// Whether anything calls the functions of a kind.
    Called(usize),
}

/// The class that isn't the program's that one extends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Native {
    Nothing,
    /// One of the language's classes of errors.
    Error(&'static str),
    Emitter,
    Collection(Form),
}

impl<'a> Candidate<'a> {
    /// The classes of the module at `place` that could be structs, going by their declarations
    /// alone. `opaque` are the variables that other modules may use as values. `is_simple_frame` says whether a method or initialiser uses nothing else of its caller than
    /// `this`.
    #[expect(
        clippy::too_many_arguments,
        reason = "they are what is known of the module"
    )]
    pub fn all(
        place: usize,
        program: &'a Program<'a>,
        opaque: &FxHashSet<SymbolId>,
        scoping: &Scoping,
        imports: &FxHashMap<SymbolId, Variable>,
        private_id: PrivateIds<'_>,
        (can_extend_errors, can_extend_collections): (bool, bool),
        is_emitter: impl Fn(SymbolId) -> bool,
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
                Statement::ExportDefaultDeclaration(it) => match &it.declaration {
                    ExportDefaultDeclarationKind::ClassDeclaration(class) => Some(class),
                    _ => None,
                },
                _ => None,
            })
            .filter(|class| !is_decorated(class))
            .filter_map(|class| {
                let (extends, native) = match &class.heritage {
                    None => (None, Native::Nothing),
                    Some(heritage) => {
                        let Expression::Identifier(id) = &heritage.expression else {
                            return None;
                        };
                        let reference = scoping.get_reference(id.reference_id.get()?);
                        match reference.symbol_id() {
                            Some(symbol) if is_emitter(symbol) => (None, Native::Emitter),
                            Some(symbol) => {
                                let imported = imports.get(&symbol).copied();
                                (Some(imported.unwrap_or((place, symbol))), Native::Nothing)
                            }
                            None => (
                                None,
                                match kept::named(&id.name) {
                                    Some(form) if can_extend_collections => {
                                        Native::Collection(form)
                                    }
                                    None if can_extend_errors => {
                                        Native::Error(native_error(&id.name)?)
                                    }
                                    _ => return None,
                                },
                            ),
                        }
                    }
                };
                Self::new(place, class, (extends, native), private_id, scoping)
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

    /// Whether it was the value of a `var` that code can use before that has it.
    pub fn is_early_variable(&self) -> bool {
        self.is_checked && self.class.is_some_and(had_no_dead_zone)
    }

    /// The fields that only a declaration without a value gives an instance that other code could
    /// have already.
    fn resets(&self) -> impl Iterator<Item = Key<'a>> {
        let fields = self.fields.iter().filter(|_| !self.is_hidden);
        let resets = fields.filter(|it| it.is_declared && !it.is_definite);
        let resets = resets.filter(|it| it.initializer.is_none());
        resets.map(|it| it.key)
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
        (extends, native): (Option<Variable>, Native),
        private_id: PrivateIds<'_>,
        scoping: &Scoping,
    ) -> Option<Self> {
        let symbol = class.id.as_ref()?.symbol_id.get()?;
        let is_emitter = native == Native::Emitter;
        let keeps = match native {
            Native::Collection(form) => Some(form),
            _ => None,
        };
        let (native, fields) = match native {
            Native::Nothing => (None, Vec::new()),
            Native::Error(name) => (Some(name), vec![Self::message()]),
            Native::Emitter => (None, Self::emitter_state().collect()),
            Native::Collection(_) => (None, vec![Self::kept()]),
        };
        let mut candidate = Self {
            module,
            symbol,
            class: Some(class),
            extends,
            native,
            is_emitter,
            keeps,
            sets_prototype: false,
            is_hidden: false,
            fields,
            declared: declared_fields(class),
            constructor: None,
            methods: Vec::new(),
            is_checked: false,
        };
        for element in &class.body.body {
            match element {
                ClassElement::MethodDefinition(it)
                    if let Some(body) = &it.value.body
                        && has_any_receiver(&body.directives) =>
                {
                    return None;
                }
                // Only a type.
                ClassElement::MethodDefinition(it) if it.value.body.is_none() => {}
                ClassElement::MethodDefinition(it) if it.kind.is_constructor() => {
                    candidate.constructor = Some(&it.value);
                }
                ClassElement::MethodDefinition(it) if it.kind.is_method() && !it.r#static => {
                    let key = static_key(&it.key, private_id).map(|(key, _)| key);
                    let key = key.or_else(|| {
                        symbol_key(&it.key, scoping).map(|(_, name)| Key::Public(name))
                    })?;
                    candidate.methods.push((key, &it.value));
                }
                ClassElement::MethodDefinition(it) if !it.r#static => {
                    let key = static_key(&it.key, private_id).map(|(key, _)| key);
                    // Only for objects.
                    let key = key.or_else(|| {
                        let (name, key) = symbol_key(&it.key, scoping)?;
                        (name == "[Symbol.toStringTag]").then_some(Key::Public(key))
                    })?;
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
                        is_present: false,
                    });
                }
                ClassElement::TSIndexSignature(_) => {}
                _ => return None,
            }
        }
        Some(candidate)
    }

    /// One that stands for what classes like `it` have in common.
    fn base(it: &Self) -> Self {
        Self {
            class: None,
            extends: None,
            native: None,
            is_emitter: false,
            keeps: None,
            sets_prototype: false,
            fields: Vec::new(),
            declared: Vec::new(),
            constructor: None,
            methods: Vec::new(),
            is_checked: false,
            ..*it
        }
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
    /// `is_error` is whether it extends one of the language's classes of errors, directly or not.
    fn find_definite(
        &mut self,
        parent: Option<&Self>,
        is_error: bool,
        private_id: PrivateIds<'_>,
        scoping: &Scoping,
    ) -> bool {
        let body = self.constructor.and_then(|it| it.body.as_ref());
        let mut statements = body.map_or(&[][..], |body| &body.statements);
        let mut is_held = false;
        let is_native = self.native.is_some() || self.is_emitter || self.keeps.is_some();
        if (parent.is_some() || is_native)
            && let Some(constructor) = self.constructor
        {
            let Some((index, _, arguments)) = super_call(constructor) else {
                return false;
            };
            // `this` doesn't exist yet there, but functions can use it later.
            let mut exposes = Exposes::new(&[], private_id);
            for statement in &statements[..index] {
                exposes.visit_statement(statement);
            }
            let (later, now): (Vec<_>, Vec<_>) = arguments
                .iter()
                .partition(|it| matches!(it, Argument::ArrowFunctionExpression(_)));
            for argument in now {
                exposes.visit_argument(argument);
            }
            if exposes.found {
                return false;
            }
            for argument in later {
                exposes.visit_argument(argument);
            }
            is_held = exposes.found;
            statements = &statements[index + 1..];
        }
        let mut definite: Vec<Definite<'a>> = Vec::new();
        if is_error {
            definite.push(Definite::new(Key::Public(errors::MESSAGE), errors::MESSAGE));
            let mut others = statements.iter();
            let others = others.by_ref();
            for it in others.filter_map(|it| ErrorStatement::of(scoping, it)) {
                match it {
                    ErrorStatement::Capture | ErrorStatement::OwnPrototype => {}
                    ErrorStatement::Prototype(symbol) if symbol == self.symbol => {
                        self.sets_prototype = true;
                    }
                    ErrorStatement::Prototype(_) => return false,
                }
            }
        }
        let is_code = |key: Key<'_>| self.has_code(key);
        let mut is_hidden = !is_held && parent.is_none_or(|it| it.is_hidden);
        let mut present = 0;
        for (index, field) in self.fields.iter().enumerate() {
            if let Some((_, initializer)) = field.initializer {
                let later = self.fields[index..].iter();
                if assigned_private(initializer, private_id)
                    .any(|key| later.clone().any(|it| it.key == key))
                {
                    // It throws, as there is no such field yet.
                    return false;
                }
                let holds_this =
                    is_hidden && is_held_function(field.key, initializer, private_id, &definite);
                is_hidden = is_hidden
                    && (holds_this || initialize(initializer, private_id, &is_code, &mut definite));
                if is_hidden {
                    definite.push(Definite {
                        key: field.key,
                        name: field.name,
                        holds_this,
                    });
                }
            }
            if !is_hidden && matches!(field.key, Key::Private(_)) {
                return false;
            }
            present += usize::from(is_hidden);
        }
        for statement in statements {
            if !is_hidden {
                break;
            }
            if is_error && ErrorStatement::of(scoping, statement).is_some() {
                continue;
            }
            is_hidden = if let Statement::ExpressionStatement(it) = statement {
                let own = own_method(&it.expression);
                if let Some(name) = own.filter(|it| is_code(Key::Public(it))) {
                    definite.push(Definite::new(Key::Bound(name), name));
                    continue;
                }
                initialize(&it.expression, private_id, &is_code, &mut definite)
            } else {
                let mut exposes = Exposes::new(&definite, private_id);
                exposes.visit_statement(statement);
                !exposes.found
            };
        }
        self.is_hidden = is_hidden;
        for field in &mut self.fields[..present] {
            field.is_present = true;
        }
        for Definite { key, name, .. } in definite {
            if is_error && key == Key::Public(errors::MESSAGE) {
                continue;
            }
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
                    is_present: false,
                }),
            }
        }
        true
    }

    /// Adds the fields that its methods assign without the class declaring them, as TypeScript
    /// leaves such declarations out for older targets. `is_inherited` says whether a class that it
    /// extends has a property.
    fn add_assigned(&mut self, is_inherited: impl Fn(Key<'_>) -> bool) {
        let mut assigned = AssignedFields(Vec::new(), Vec::new());
        for (_, method) in &self.methods {
            assigned.walk(method);
        }
        if let Some(constructor) = self.constructor {
            assigned.walk(constructor);
        }
        for (_, initializer) in self.fields.iter().filter_map(|it| it.initializer) {
            assigned.visit_expression(initializer);
        }
        for name in assigned.0 {
            let mut key = Key::Public(name);
            if self.has_code(key) {
                if !assigned.1.contains(&name) {
                    continue;
                }
                key = Key::Bound(name);
            }
            if self.field(key).is_none() && !self.has_code(key) && !is_inherited(key) {
                self.add_field(key, name);
            }
        }
    }

    /// Whether a class only assigns a field, so that a parent could have it too.
    fn is_late(&self, field: usize) -> bool {
        let it = &self.fields[field];
        !it.is_declared && it.initializer.is_none()
    }

    /// Adds a field that something may look for before it is assigned.
    fn add_field(&mut self, key: Key<'a>, name: &'a str) {
        self.fields.push(FieldSource {
            key,
            name,
            is_declared: false,
            initializer: None,
            is_definite: false,
            is_present: false,
        });
    }

    /// The variable of its class.
    fn place(&self) -> Variable {
        (self.module, self.symbol)
    }

    fn node(&self) -> Option<NodeId> {
        self.class.map(|class| class.node_id.get())
    }

    fn name(&self) -> String {
        let id = self.class.and_then(|class| class.id.as_ref());
        id.map_or_else(String::new, |id| original_name(&id.name).to_owned())
    }

    fn field(&self, key: Key<'_>) -> Option<usize> {
        self.fields.iter().position(|field| field.key == key)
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

/// The names of the properties of `this` that code of a class assigns.
///
/// Also those that it binds methods with (`own_method`).
struct AssignedFields<'a>(Vec<&'a str>, Vec<&'a str>);

impl<'a> AssignedFields<'a> {
    fn walk(&mut self, function: &Function<'a>) {
        walk::walk_function(self, function, ScopeFlags::Function);
    }
}

impl<'a> Visit<'a> for AssignedFields<'a> {
    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        if let SimpleAssignmentTarget::StaticMemberExpression(it) = it
            && matches!(it.object, Expression::ThisExpression(_))
        {
            self.0.push(it.property.name.as_str());
        }
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_expression_statement(&mut self, it: &ExpressionStatement<'a>) {
        self.1.extend(own_method(&it.expression));
        walk::walk_expression_statement(self, it);
    }

    // These have a `this` of their own.
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_class(&mut self, _: &Class<'a>) {}
}

/// A field that an instance gets before anything else can see it.
#[derive(Clone, Copy)]
struct Definite<'a> {
    key: Key<'a>,
    name: &'a str,
    /// Whether it is a function that uses `this`. What reads the field while the instance is made
    /// can call that, and so sees the instance.
    holds_this: bool,
}

impl<'a> Definite<'a> {
    fn new(key: Key<'a>, name: &'a str) -> Self {
        Self {
            key,
            name,
            holds_this: false,
        }
    }
}

/// Whether the value of a new field is a function that uses an instance that isn't complete yet.
/// Nothing calls that before something reads the field.
fn is_held_function<'a>(
    key: Key<'_>,
    value: &Expression<'a>,
    private_id: PrivateIds<'_>,
    definite: &[Definite<'a>],
) -> bool {
    let value = value.get_inner_expression();
    // Functions that use the field can be elsewhere if it had another value before.
    let is_new = definite.iter().all(|it| it.key != key);
    if !is_new || !matches!(value, Expression::ArrowFunctionExpression(_)) {
        return false;
    }
    let mut exposes = Exposes::new(definite, private_id);
    exposes.visit_expression(value);
    exposes.found
}

/// Finds out whether code of a constructor lets something else see `this`, other than fields that
/// it already has, or leaves the constructor without throwing.
struct Exposes<'d, 'a> {
    /// The fields.
    definite: &'d [Definite<'a>],
    private_id: PrivateIds<'d>,
    is_in_arrow: bool,
    found: bool,
}

impl<'d, 'a> Exposes<'d, 'a> {
    fn new(definite: &'d [Definite<'a>], private_id: PrivateIds<'d>) -> Self {
        Self {
            definite,
            private_id,
            is_in_arrow: false,
            found: false,
        }
    }

    fn is_definite(&self, object: &Expression<'_>, key: Key<'_>) -> bool {
        matches!(object, Expression::ThisExpression(_))
            && self
                .definite
                .iter()
                .any(|it| it.key == key && !it.holds_this)
    }
}

impl<'a> Visit<'a> for Exposes<'_, 'a> {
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

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let outer = std::mem::replace(&mut self.is_in_arrow, true);
        walk::walk_arrow_function_expression(self, it);
        self.is_in_arrow = outer;
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        self.found |= !self.is_in_arrow;
        walk::walk_return_statement(self, it);
    }
}

/// The private fields that `this.#a = this.b = this.#c = …` assigns.
fn assigned_private<'e>(
    expression: &'e Expression<'_>,
    private_id: PrivateIds<'e>,
) -> impl Iterator<Item = Key<'e>> {
    let assignment = |it: &'e Expression<'_>| match it {
        Expression::AssignmentExpression(it) => Some(&**it),
        _ => None,
    };
    let all = std::iter::successors(assignment(expression), move |it| assignment(&it.right));
    all.filter_map(move |it| match &it.left {
        AssignmentTarget::PrivateFieldExpression(member) => {
            private_id(member.field.node_id.get()).map(Key::Private)
        }
        _ => None,
    })
}

/// Whether an expression that runs while an instance is made only uses `this` to assign fields,
/// which are added to `definite`, and to read those. `is_code` says whether a property is a
/// method, getter or setter.
fn initialize<'a>(
    expression: &'a Expression<'a>,
    private_id: PrivateIds<'_>,
    is_code: &dyn Fn(Key<'_>) -> bool,
    definite: &mut Vec<Definite<'a>>,
) -> bool {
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
        if let Some((Expression::ThisExpression(_), key, name)) = target
            && !is_code(key)
        {
            let is_held = is_held_function(key, &it.right, private_id, definite);
            let count = definite.len();
            let is_hidden = is_held || initialize(&it.right, private_id, is_code, definite);
            // `this.a = this.b = () => this.c`
            let is_shared = definite[count..].iter().any(|it| it.holds_this);
            if is_hidden {
                definite.push(Definite {
                    key,
                    name,
                    holds_this: is_held || is_shared,
                });
            }
            return is_hidden;
        }
    }
    let mut exposes = Exposes::new(definite, private_id);
    exposes.visit_expression(expression);
    !exposes.found
}

/// `void 0`, which nothing can give another meaning.
pub fn is_void(it: &Expression<'_>) -> bool {
    matches!(it, Expression::UnaryExpression(it)
        if it.operator == UnaryOperator::Void && it.argument.is_literal())
}

/// Whether a branch of `x === undefined ? y : x` or the like is the variable that isn't
/// `undefined` there.
pub fn is_defined_part(it: &ConditionalExpression<'_>, part: &Expression<'_>) -> bool {
    let Expression::BinaryExpression(test) = &it.test else {
        return false;
    };
    let defined = match test.operator {
        BinaryOperator::StrictEquality => &it.alternate,
        BinaryOperator::StrictInequality => &it.consequent,
        _ => return false,
    };
    (is_void(&test.right) || test.right.is_undefined())
        && std::ptr::eq(defined, part)
        && matches!((&test.left, part), (Expression::Identifier(tested), Expression::Identifier(it))
            if tested.name == it.name)
}

/// The name in the struct of the field that stands for a method that instances bind.
pub fn bound_field(name: &str) -> String {
    format!("bound {name}")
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

/// The structs of the program, and what each module has of them.
pub type Found<'a> = (Vec<Struct>, Vec<(Structs, FieldValues<'a>)>);

/// What was taken to need no object, but does.
pub struct Undone {
    /// What isn't called directly after all (see [`inlined`]).
    pub inlined: Vec<FunctionPlace>,
    /// For each module the functions that return a promise which has to be an object.
    pub passed: Vec<FxHashSet<NodeId>>,
}

/// Finds the structs of the program, or else what needs objects after all. `before` is how far it got
/// when that was still taken to need none.
pub fn find<'a>(
    mut context: Context<'_, 'a>,
    before: &mut Option<Earlier<'a>>,
) -> Result<Found<'a>, Undone> {
    let classes: Vec<_> = context.candidates.iter().map(Candidate::place).collect();
    let earlier = before.take().filter(|it| it.classes == classes);
    let mut states = FxHashMap::default();
    if let Some(earlier) = earlier {
        let found = context.candidates.iter();
        let is_checked: FxHashMap<_, _> = found.map(|it| (it.place(), it.is_checked)).collect();
        context.candidates = earlier.candidates;
        context.families = earlier.families;
        for it in context
            .candidates
            .iter_mut()
            .filter(|it| it.class.is_some())
        {
            it.is_checked = is_checked[&it.place()];
        }
        states = earlier.states;
    } else {
        let candidates = std::mem::take(&mut context.candidates);
        (context.candidates, context.families) = families::find(candidates, &context.modules);
    }
    let members = context.candidates.iter().flat_map(|it| {
        let methods = it.methods.iter().map(|(key, _)| key.property());
        methods.chain(it.fields.iter().map(|field| field.key))
    });
    let names = members.filter_map(|key| match key {
        Key::Public(name) => Some(name),
        _ => None,
    });
    context.names = names.collect();
    for state in states.values() {
        // Those that it met on the way.
        context.names.extend(&state.grown);
    }
    context.named_writes = NamedWrites::find(&context.modules, &context.candidates);
    context.claims = Uses::find(&context.modules, &context.candidates);
    context.wanted = Wanted::find(&context.modules);
    context.has_plain_classes =
        class_values::stay_as_declared(&context.modules, &context.named_writes.targets);
    let mut all = Vec::new();
    let mut found = Vec::new();
    found.resize_with(context.modules.len(), Default::default);
    let mut kept = FxHashMap::default();
    let mut unserved = Vec::new();
    for modules in linked_modules(&context) {
        let mut state = states
            .remove(&modules)
            .unwrap_or_else(|| State::new(&context, &modules));
        state.fit(&context, &modules);
        unserved.extend(find_in(
            &mut context,
            &modules,
            &mut state,
            &mut all,
            &mut found,
        ));
        kept.insert(modules, state);
    }
    *before = Some(Earlier {
        classes,
        candidates: context.candidates,
        families: context.families,
        states: kept,
    });
    let passed = found
        .iter_mut()
        .map(|(it, _)| std::mem::take(&mut it.plain));
    let passed: Vec<_> = passed.collect();
    if !unserved.is_empty() || passed.iter().any(|it| !it.is_empty()) {
        return Err(Undone {
            inlined: unserved,
            passed,
        });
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
    Ok((all, found))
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
    wanted::link(&context.modules, &context.wanted, &mut linked);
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

/// How far finding structs got, for the next time with the same classes. What had to be dropped
/// has to be then too, as nothing is known better.
pub struct Earlier<'a> {
    classes: Vec<Variable>,
    candidates: Vec<Candidate<'a>>,
    families: Families<'a>,
    /// By the modules that are linked to each other.
    states: FxHashMap<Vec<usize>, State<'a>>,
}

/// What is known of the classes and literals of modules that no others are linked to.
#[derive(Default)]
struct State<'a> {
    /// How many candidates there were.
    count: usize,
    literals: Literals<'a>,
    known: Dropped,
    /// What was known before the first literal was taken for something else.
    unturned: Option<Dropped>,
    narrowed: Narrowed,
    /// The names of the properties that classes have because of literals.
    grown: Vec<&'a str>,
    /// Whether lists that are only read at constant indexes were taken for tuples.
    has_tuples: bool,
}

/// Which candidates and literals can't be structs, the properties of parsed objects that may be
/// something else than declared, and the classes that untyped code can see.
#[derive(Debug, Clone, Default)]
struct Dropped {
    kinds: Vec<bool>,
    doubted: Vec<(usize, usize)>,
    opened: BTreeSet<usize>,
}

impl<'a> State<'a> {
    fn new(context: &Context<'_, 'a>, modules: &[usize]) -> Self {
        let mut literals = Literals {
            are_collections_changed: context.changes.collections,
            wanted: context.wanted.clone(),
            ..Literals::default()
        };
        if !context.changes.arrays {
            for &module in modules {
                literals.module = module;
                literals.visit_program(context.modules[module].program);
                let own = context.candidates.iter().filter(|it| it.module == module);
                for field in own.flat_map(|it| &it.fields) {
                    literals.number(field.name);
                }
            }
        }
        let candidates = context.candidates.iter();
        let mut dropped: Vec<bool> = candidates.map(|it| !modules.contains(&it.module)).collect();
        dropped.resize(context.candidates.len() + literals.forms.len(), false);
        Self {
            count: context.candidates.len(),
            literals,
            known: Dropped {
                kinds: dropped,
                ..Dropped::default()
            },
            ..Self::default()
        }
    }

    /// Leaves out the candidates of other modules that came later, and the functions that aren't
    /// called directly any more, and adds those that can be values now.
    fn fit(&mut self, context: &Context<'_, 'a>, modules: &[usize]) {
        let first = context.candidates.len();
        for new in self.count..first {
            for it in self.unturned.iter_mut().chain([&mut self.known]) {
                it.make_room(new);
                it.kinds[new] = true;
            }
        }
        self.count = first;
        for (&(module, node), &literal) in &self.literals.by_node {
            let is_function = self.literals.forms[literal] == Form::Function;
            if is_function && !context.modules[module].direct.contains_key(&node) {
                for it in self.unturned.iter_mut().chain([&mut self.known]) {
                    it.kinds[first + literal] = true;
                }
            }
        }
        if !context.changes.arrays {
            self.add_functions(context, modules);
        }
        for it in self.unturned.iter_mut().chain([&mut self.known]) {
            it.kinds.resize(first + self.literals.forms.len(), false);
        }
    }

    /// Numbers the functions that could be values without objects and have no number yet.
    fn add_functions(&mut self, context: &Context<'_, 'a>, modules: &[usize]) {
        let literals = &mut self.literals;
        let used_this = literals.uses_this.contains(&true);
        for &module in modules {
            literals.module = module;
            literals.add_functions(context.modules[module].direct);
            literals.set_passing(context.modules[module].direct);
            if !context.changes.promises {
                literals.add_promises(context.modules[module].direct);
            }
        }
        if !used_this && literals.uses_this.contains(&true) {
            for module in &context.modules {
                literals.borrows.add(module.program, module.scoping);
            }
        }
    }
}

/// Finds the structs of modules that no others are linked to, or else what isn't called directly
/// after all (see [`inlined`]).
fn find_in<'a>(
    context: &mut Context<'_, 'a>,
    modules: &[usize],
    state: &mut State<'a>,
    all: &mut Vec<Struct>,
    found: &mut [(Structs, FieldValues<'a>)],
) -> Vec<FunctionPlace> {
    let elsewhere = opened::Writes::outside(context, modules);
    // Untyped code calls methods of what is opened, which may call functions that nothing else does.
    let mut fills_functions = false;
    // Functions that replace matches of a pattern need no structs.
    while state.known.kinds.contains(&false) || inlined(&context.modules, modules).next().is_some()
    {
        let before = state.known.clone();
        let State {
            count,
            literals,
            known,
            unturned,
            narrowed,
            grown: names,
            has_tuples,
        } = state;
        let mut walker = Walker::new(
            context,
            modules,
            literals,
            (&mut known.kinds, &mut known.doubted),
        );
        walker.narrowed.clone_from(narrowed);
        walker.fills_functions = fills_functions;
        walker.opened = std::mem::take(&mut known.opened);
        walker.add_writes(&elsewhere);
        walker.boxable = walker.find_boxable();
        walker.join_wanted();
        walker.solve();
        let plain = walker.found_plain();
        if plain != walker.literals.plain {
            // Values that were taken to be promises until then have made other types unknown.
            literals.plain = plain;
            *known = before;
            continue;
        }
        let unserved = std::mem::take(&mut walker.unserved);
        let refused = std::mem::take(&mut walker.refused);
        let changes = walker.changes(&before.opened);
        if !changes.is_empty() {
            for change in changes {
                literals.change(change);
            }
            *known = before;
            continue;
        }
        let unions = walker.tested_unions();
        known.opened.clone_from(&walker.opened);
        if !unions.is_empty() {
            narrowed.variables.extend(unions.variables);
            narrowed.fields.extend(unions.fields);
            narrowed.thrown.extend(unions.thrown);
            narrowed.inexact.extend(unions.inexact);
            *known = before;
            continue;
        }
        if std::env::var_os("TRX_DROP").is_some() {
            eprintln!("ROUND modules {modules:?} dropped {} turned {:?} met {:?} grown {:?} refused {:?} unserved {:?}", walker.has_dropped, walker.turned, walker.met.borrow(), walker.grown, refused, unserved);
            let last = context.modules.len() - 1;
            for ((module, node), literal) in &walker.literals.by_node {
                if *module == last { walker.show_literal(*node, *literal); }
            }
        }
        if !walker.has_dropped && !fills_functions {
            fills_functions = true;
            continue;
        }
        if !walker.has_dropped && !unserved.is_empty() {
            return unserved;
        }
        if !walker.has_dropped && !std::mem::replace(has_tuples, true) {
            walker.turn_pairs();
        }
        if !walker.has_dropped {
            walker.finish(all, found);
            return Vec::new();
        }
        let apart = walker.apart;
        if !walker.looked_up.is_empty() {
            // What else happened may be because they had no such property.
            literals.looked_up.extend(walker.looked_up);
            *known = before;
            continue;
        }
        let (turned, mut met, grown) = (walker.turned, walker.met.into_inner(), walker.grown);
        if met.is_empty() {
            met = walker.met_in_unknown;
        }
        if turned.is_empty() && met.is_empty() && grown.is_empty() {
            if literals.turn_back(&known.kinds[context.candidates.len()..]) {
                // What they hold may only have been dropped because of that, in any round since.
                *known = unturned.clone().unwrap_or(before);
                for literal in literals.no_dictionaries() {
                    known.kinds[context.candidates.len() + literal] = true;
                }
            } else if !refused.is_empty() {
                // What was dropped now may only be because of those.
                *known = before;
                return refused;
            }
            continue;
        }
        // What else happened may be because of what they were taken for.
        if !turned.is_empty() {
            unturned.get_or_insert_with(|| before.clone());
        }
        *known = before;
        for (one, other) in met {
            let first = context.candidates.len();
            let Context {
                candidates,
                families,
                ..
            } = context;
            // What is open has to be found out again for both.
            known.opened.remove(&families.root(one));
            known.opened.remove(&families.root(other));
            if families.unite(candidates, one, other) {
                *count += 1;
                known.make_room(first);
                if let Some(it) = unturned {
                    it.make_room(first);
                }
            }
        }
        literals.apart.extend(apart);
        for literal in turned {
            literals.turn(literal);
        }
        for (class, name) in grown {
            literals.number(name);
            names.push(name);
            context.names.insert(name);
            context.families.grow(&mut context.candidates, class, name);
        }
    }
    inlined(&context.modules, modules).collect()
}

/// The functions in some of the modules that are called directly if a method of a list gets them,
/// and the `await Promise.all(list.map((it) => …))`s that make no promises if that is a list.
fn inlined<'c>(
    all: &'c [ModuleContext<'_, '_>],
    modules: &'c [usize],
) -> impl Iterator<Item = FunctionPlace> + 'c {
    modules.iter().flat_map(|module| {
        let callbacks = all[*module]
            .direct
            .iter()
            .filter(|(_, it)| it.is_callback());
        let callbacks = callbacks.map(|(node, _)| *node);
        let nodes = callbacks.chain(all[*module].mapped.iter().map(|it| it[0]));
        nodes.map(|node| (*module, node))
    })
}

impl Dropped {
    /// Moves on what is known of literals, which come after all candidates, for a new candidate
    /// with the number `first`.
    fn make_room(&mut self, first: usize) {
        self.kinds.insert(first, false);
        for (kind, _) in &mut self.doubted {
            *kind += usize::from(*kind >= first);
        }
        let literals = self.opened.split_off(&first);
        self.opened.extend(literals.into_iter().map(|it| it + 1));
    }
}

/// Numbers the array and object literals, and other expressions that make something new, that
/// could be lists and structs.
#[derive(Default)]
struct Literals<'a> {
    /// The module this goes through.
    module: usize,
    /// Whether the program can change what `Map`s and `Set`s inherit.
    are_collections_changed: bool,
    by_node: FxHashMap<(usize, NodeId), usize>,
    /// The module of each literal.
    modules: Vec<usize>,
    forms: Vec<Form>,
    /// For each object literal the numbers of its properties' names, and `None` for others.
    records: Vec<Option<Vec<usize>>>,
    /// The properties that each gives a text that is a literal too.
    texts: Vec<Vec<(usize, &'a str)>>,
    /// Those that spread something.
    spreads: FxHashSet<usize>,
    /// The names of the properties that something assigns.
    assigned: FxHashSet<&'a str>,
    /// The fields of properties that have several, by their numbers.
    parts: FxHashMap<usize, split::Part<'a>>,
    /// Those of them that became the same as another one.
    merged: FxHashMap<usize, usize>,
    /// The literals whose properties have one field each for good.
    unsplit: FxHashSet<usize>,
    /// How many parameters each function has.
    counts: Vec<usize>,
    /// Whether each function uses `this`.
    uses_this: Vec<bool>,
    /// Whether it is a function that uses `arguments.length`.
    counts_arguments: Vec<bool>,
    /// Whether each function returns something else than a promise, as far as is known.
    plain: Vec<bool>,
    /// The calls whose value is all that a function without an object returns, with that function.
    forwards: FxHashMap<FunctionPlace, NodeId>,
    /// The literals that stand for the promises that functions return.
    promises: FxHashMap<FunctionPlace, usize>,
    /// The same by the literal of a function that is a value.
    promise_of: FxHashMap<usize, usize>,
    /// The same by the calls of functions of `Promise`.
    made_promises: FxHashMap<FunctionPlace, usize>,
    /// What stands for what each `new Promise(…)` makes.
    settlers: FxHashMap<FunctionPlace, Settler<usize>>,
    /// The literals that stand for the promises that calls of `then` and so on return.
    derived: FxHashMap<FunctionPlace, usize>,
    /// How the program can get methods to other objects, if it has functions that use `this`.
    borrows: borrowed::Borrows<'a>,
    /// What else each literal can be taken for.
    turns: Vec<Option<Turn>>,
    /// How many functions have a copy of their code for a [guess](crate::guesses), and whether
    /// this goes through one.
    guesses: usize,
    in_guess: bool,
    /// The number of the guess that this is in.
    guess: usize,
    /// The objects that guesses are about, and the literals that make them, by their names too.
    wanted: Wanted,
    guessed: FxHashSet<usize>,
    by_names: BTreeMap<String, Vec<usize>>,
    /// The object literals of those functions by where they are, which are the same in both copies.
    copied: FxHashMap<(usize, Span), Vec<usize>>,
    /// The literals that are taken for something else, with the form and names that each had.
    turned: Vec<(usize, Form, Option<Vec<usize>>)>,
    /// Those that stay structs though the program calculates names of properties that it reads.
    looked_up: BTreeSet<usize>,
    /// Those that were of one kind with others that are no dictionaries by the program's types.
    apart: BTreeSet<usize>,
    /// The literals that stand for the arrays with a key and a value in those that hold them.
    entries: FxHashMap<usize, usize>,
    /// What each call of `JSON.parse` is declared to return, and the number of the first literal
    /// that stands for a part of that.
    declared: FxHashMap<(usize, NodeId), (usize, Declared<'a>)>,
    /// The names of properties.
    names: Vec<&'a str>,
    by_name: FxHashMap<&'a str, usize>,
}

impl<'a> Literals<'a> {
    fn add(&mut self, node: NodeId, form: Form) {
        let place = (self.module, node);
        self.by_node.insert(place, self.forms.len());
        self.add_part(form);
    }

    fn add_part(&mut self, form: Form) {
        self.modules.push(self.module);
        self.forms.push(form);
        self.records.push(None);
        self.texts.push(Vec::new());
        self.counts.push(0);
        self.uses_this.push(false);
        self.counts_arguments.push(false);
        self.plain.push(true);
        self.turns.push(None);
    }

    fn add_object(&mut self, node: NodeId, record: Vec<usize>) {
        self.add(node, Form::Object);
        if let Some(last) = self.records.last_mut() {
            *last = Some(record);
        }
    }

    /// Numbers the arrays and objects that `JSON.parse` makes.
    fn add_parsed(&mut self, node: NodeId, declared: Declared<'a>) {
        let first = self.forms.len();
        for part in declared.parts() {
            match &part.shape {
                DeclaredShape::Array(..) => self.add_part(Form::List),
                DeclaredShape::Object(_, properties) => {
                    let names = properties.iter().map(|(name, _)| self.number(name));
                    let record = names.collect();
                    self.add_part(Form::Object);
                    if let Some(last) = self.records.last_mut() {
                        *last = Some(record);
                    }
                }
                _ => {}
            }
        }
        self.declared.insert((self.module, node), (first, declared));
    }

    /// The candidate or kind of the instances in a union with primitive values, or [`NONE`] in a
    /// union of a primitive type and `null`. The literals come after `count` candidates.
    fn union(&self, ty: Ty, count: usize) -> Option<usize> {
        if ty.is_nullable_primitive() {
            return Some(NONE);
        }
        let is_union = ty.has_others() && ty.is_closed();
        let is_function = |class: &usize| {
            let literal = class.checked_sub(count);
            literal.is_some_and(|literal| self.forms[literal] == Form::Function)
        };
        ty.class.filter(|class| is_union && !is_function(class))
    }

    /// The number of a property's name.
    fn number(&mut self, name: &'a str) -> usize {
        let next = self.names.len();
        let number = *self.by_name.entry(name).or_insert(next);
        if number == next {
            self.names.push(name);
        }
        number
    }

    /// The numbers of the properties' names, if they are all plain and different. What the
    /// literal spreads is left to [`Walker::walk_object`].
    fn record(&mut self, it: &ObjectExpression<'a>) -> Option<Vec<usize>> {
        let mut record = Vec::new();
        for part in parts(it)? {
            let Part::Property(name, _) = part else {
                continue;
            };
            let number = self.number(name);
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
/// The function written in a `new Promise((resolve, reject) => …)`, and the `Promise`. If that is a
/// variable, then this is no such thing.
pub fn executor<'e, 'a>(
    it: &'e NewExpression<'a>,
) -> Option<(&'e IdentifierReference<'a>, Callback<'e, 'a>)> {
    let Expression::Identifier(promise) = &it.callee else {
        return None;
    };
    let [function] = &it.arguments[..] else {
        return None;
    };
    let callback = Callback {
        method: ListMethod::Settle,
        function: function.as_expression()?,
        initial: None,
    };
    (promise.name == "Promise" && callback.is_written()).then_some((promise, callback))
}

fn is_new_array(it: &NewExpression<'_>) -> bool {
    matches!(&it.callee, Expression::Identifier(id) if id.name == "Array")
        && matches!(&it.arguments[..], [length] if length.as_expression().is_some())
}

/// What `new Map` or `new Set` makes, with the same caveat.
fn new_collection(it: &NewExpression<'_>) -> Option<Form> {
    let Expression::Identifier(callee) = &it.callee else {
        return None;
    };
    let form = match callee.name.as_str() {
        "Map" => Form::Map,
        "Set" => Form::Set,
        _ => return None,
    };
    let is_known = match &it.arguments[..] {
        [] => true,
        [entries] => entries.as_expression().is_some(),
        _ => false,
    };
    is_known.then_some(form)
}

impl<'a> Visit<'a> for Literals<'a> {
    fn visit_class(&mut self, it: &Class<'a>) {
        if let Some(form) = kept::extended(it)
            && !self.are_collections_changed
        {
            self.add(it.node_id.get(), form);
        }
        walk::walk_class(self, it);
    }

    fn visit_formal_parameters(&mut self, it: &FormalParameters<'a>) {
        if let Some(rest) = &it.rest {
            self.add(rest.node_id.get(), Form::List);
        }
        walk::walk_formal_parameters(self, it);
    }

    fn visit_array_expression(&mut self, it: &ArrayExpression<'a>) {
        if it.elements.iter().all(|it| !it.is_elision()) {
            self.add(it.node_id.get(), Form::List);
            let count = it.elements.len();
            if it.elements.iter().any(ArrayExpressionElement::is_spread) {
                self.add_entries();
            } else if (1..=INDEXES.len()).contains(&count)
                && let Some(turn) = self.turns.last_mut()
            {
                *turn = Some(Turn::Tuple(count));
            }
        }
        if !is_long_table(it) {
            walk::walk_array_expression(self, it);
        }
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        self.add_matches(&it.right);
        walk::walk_for_of_statement(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        walk::walk_variable_declarator(self, it);
        // Each variable is of the type of its element then.
        if let (BindingPattern::ArrayPattern(pattern), Some(Expression::AwaitExpression(init))) =
            (&it.id, &it.init)
            && pattern.rest.is_none()
            && let Some((_, all)) = awaited_all(init)
            && let Some(literal) = self.by_node.get(&(self.module, all.node_id.get()))
        {
            self.turn(*literal);
        }
    }

    fn visit_spread_element(&mut self, it: &SpreadElement<'a>) {
        self.add_matches(&it.argument);
        walk::walk_spread_element(self, it);
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        self.number(it.property.name.as_str());
        walk::walk_static_member_expression(self, it);
    }

    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        match it {
            SimpleAssignmentTarget::StaticMemberExpression(it) => {
                self.assigned.insert(it.property.name.as_str());
            }
            SimpleAssignmentTarget::ComputedMemberExpression(it) => {
                if let Expression::StringLiteral(name) = &it.expression {
                    self.assigned.extend(name.value.as_str());
                }
            }
            _ => {}
        }
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        if it.operator == UnaryOperator::Delete
            && let Expression::StaticMemberExpression(it) = &it.argument
        {
            self.assigned.insert(it.property.name.as_str());
        }
        walk::walk_unary_expression(self, it);
    }

    fn visit_binding_property(&mut self, it: &BindingProperty<'a>) {
        if let PropertyKey::StaticIdentifier(name) = &it.key {
            self.number(name.name.as_str());
        }
        walk::walk_binding_property(self, it);
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        if is_new_array(it) {
            self.add(it.node_id.get(), Form::List);
        } else if let Some(form) = new_collection(it)
            && !self.are_collections_changed
        {
            self.add(it.node_id.get(), form);
        } else {
            self.add_settler(it);
        }
        walk::walk_new_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        let is_map = Callback::of(it)
            .or_else(|| Callback::given(it))
            .is_some_and(|it| matches!(it.method, ListMethod::Map | ListMethod::FlatMap));
        if is_map
            || split_call(it).is_some()
            || match_call(it).is_some_and(|it| it.method != MatchMethod::MatchAll)
        {
            self.add(it.node_id.get(), Form::List);
        } else if array_from(it).is_some() || object_items(it).is_some() {
            if let Some(iterable) = array_from(it) {
                self.add_matches(iterable);
            }
            self.add(it.node_id.get(), Form::List);
            self.add_entries();
        } else if is_bare_object(it) || from_entries(it).is_some() {
            self.add(it.node_id.get(), Form::Record);
        } else if first_call(it).is_some() {
            let record = FIRST.map(|name| self.number(name)).to_vec();
            self.add_object(it.node_id.get(), record);
        } else if let Some((_, declared)) = json_parse(it) {
            self.add_parsed(it.node_id.get(), declared);
        }
        self.add_made_promise(it);
        self.add_derived(it);
        walk::walk_call_expression(self, it);
    }

    fn visit_object_expression(&mut self, it: &ObjectExpression<'a>) {
        let parts = parts(it).unwrap_or_default();
        if parts.iter().any(|it| matches!(it, Part::Computed(..))) {
            self.add(it.node_id.get(), Form::Record);
        } else if let Some(record) = self.record(it) {
            self.add_object(it.node_id.get(), record);
            let literal = self.forms.len() - 1;
            for part in &parts {
                match part {
                    Part::Property(name, value) => {
                        if let Expression::StringLiteral(text) = value.get_inner_expression()
                            && let Some(text) = text.value.as_str()
                        {
                            let name = self.number(name);
                            self.texts[literal].push((name, text));
                        }
                    }
                    Part::Computed(..) => {}
                    Part::Spread(_) => {
                        self.spreads.insert(literal);
                    }
                }
            }
            if let Some(turn) = self.turns.last_mut() {
                *turn = Some(Turn::Record);
            }
            if self.in_guess {
                let copies = self.copied.entry((self.guess, it.span)).or_default();
                copies.push(literal);
            }
            self.note_wanted(it);
        }
        walk::walk_object_expression(self, it);
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        let outer = (self.in_guess, self.guess);
        if matches!(&it.consequent, Statement::BlockStatement(it) if is_guess(it)) {
            self.guesses += 1;
            (self.in_guess, self.guess) = (true, self.guesses);
        }
        walk::walk_if_statement(self, it);
        (self.in_guess, self.guess) = outer;
    }
}

/// What calls get as values on something that nothing is known to flow to. If other code turns out to
/// give them an instance, then they may call one of its methods with a typed parameter.
#[derive(Default)]
struct Idle {
    /// Those arguments.
    arguments: FxHashSet<(usize, NodeId)>,
    /// The literals among them of objects and functions.
    new: Vec<usize>,
    /// The classes and kinds of the others.
    values: Vec<usize>,
    /// The parameters among them that can hold functions that the program knows nothing of.
    parameters: Vec<Variable>,
}

/// What gives an object properties.
#[derive(Debug, Clone, Copy)]
enum Given {
    /// By the number of its name.
    Property(usize),
    /// All those of a kind of object.
    Spread(usize),
}

/// An object literal that is evaluated.
struct Made {
    module: usize,
    node: NodeId,
    kind: usize,
    /// The numbers of the names of the properties that it can give.
    names: Vec<usize>,
    /// Whether it gives all of them for sure.
    is_certain: bool,
    order: Vec<Given>,
    /// The texts among those that are literals too.
    texts: Vec<(usize, String)>,
}

/// What `Object.assign` does for one property of its source.
struct AssignedSlot {
    /// The number of its name.
    name: usize,
    from: Slot,
    /// The field that it assigns.
    to: (usize, usize),
    /// Whether objects can lack it, which then changes nothing.
    is_lacked: bool,
}

/// Stands for the elements of a list among the names of properties.
const ELEMENTS: usize = usize::MAX;

/// The method that `JSON.stringify` calls.
const TO_JSON: &str = "toJSON";

/// The properties of what `next` of an iterator returns.
const FIRST: [&str; 2] = ["value", "done"];

/// A part of an object literal.
#[derive(Debug, Clone, Copy)]
pub enum Part<'e, 'a> {
    Property(&'a str, &'e Expression<'a>),
    /// The name and the value.
    Computed(&'e Expression<'a>, &'e Expression<'a>),
    Spread(&'e Expression<'a>),
}

/// The parts of an object literal, if they are all `name: value` with names that
/// `Object.prototype` doesn't have, `[name]: value` or `...value`.
pub fn parts<'e, 'a>(it: &'e ObjectExpression<'a>) -> Option<Vec<Part<'e, 'a>>> {
    let property = |property: &'e ObjectPropertyKind<'a>| match property {
        ObjectPropertyKind::ObjectProperty(it) => match &it.key {
            PropertyKey::StaticIdentifier(key) if !is_inherited(&key.name) => {
                Some(Part::Property(key.name.as_str(), &it.value))
            }
            // This one sets the prototype.
            PropertyKey::StringLiteral(key) if key.value == "__proto__" => None,
            key => Some(Part::Computed(key.as_expression()?, &it.value)),
        },
        ObjectPropertyKind::SpreadProperty(it) => Some(Part::Spread(&it.argument)),
        ObjectPropertyKind::MethodProperty(_) => None,
    };
    it.properties.iter().map(property).collect()
}

/// Whether every object has a property with this name.
pub fn is_inherited(name: &str) -> bool {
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

/// What a property is for instances of a class without the method or getter that others have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lacking {
    /// Calling it throws.
    Throws,
    Undefined,
    /// A field of the family.
    Field(usize),
    /// Not the same for all of them.
    Mixed,
}

/// The variables, and the properties of candidates and objects, of which tests in the program
/// matter.
#[derive(Debug, Clone, Default)]
struct Narrowed {
    variables: FxHashSet<Variable>,
    fields: FxHashSet<(usize, usize)>,
    /// The candidates whose instances the program throws.
    thrown: FxHashSet<usize>,
    /// The parameters that get functions which nothing is known of, and which calls could pass
    /// other arguments than those they have.
    inexact: FxHashSet<Variable>,
}

impl Narrowed {
    fn is_empty(&self) -> bool {
        self.variables.is_empty()
            && self.fields.is_empty()
            && self.thrown.is_empty()
            && self.inexact.is_empty()
    }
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
    /// The same for how many parameters functions have at most.
    counts: RefCell<Vec<usize>>,
    /// Whether one of the functions uses `this`, for each kind of function.
    uses_this: RefCell<Vec<bool>>,
    /// The same for `arguments.length`.
    counts_arguments: RefCell<Vec<bool>>,
    /// Whether some function of a kind returns something else than a promise.
    plain: RefCell<Vec<bool>>,
    /// Whether kinds turned out to be the same.
    has_merged: Cell<bool>,
    /// The types of member expressions and calls, which chains of them ask for again and again,
    /// as long as what they depend on doesn't change.
    known: RefCell<FxHashMap<(usize, NodeId), Ty>>,
    units: RefCell<Units>,
    extent: Extent,
    /// The kinds of the literals that are evaluated, in order.
    evaluated: Vec<usize>,
    /// In what order the literals of each kind give their objects properties.
    orders: Vec<(usize, Vec<Given>)>,
    /// The texts of the literals in the program.
    texts: RefCell<FxHashSet<String>>,
    /// The dictionaries with names of properties that aren't among those.
    named: RefCell<FxHashSet<usize>>,
    /// The dictionaries of which Numbers name properties, once the types are known.
    numbered: RefCell<FxHashSet<usize>>,
    /// The slots that are given something this knows nothing of.
    doubtful: FxHashSet<Slot>,
    /// What something that nothing is known of flows to.
    unknown: Vec<usize>,
    /// What calls on nothing that the analysis knows of get.
    idle: Idle,
    /// Whether the parameters of functions that nothing calls yet are taken for any value.
    fills_functions: bool,
    /// The object literals that are evaluated.
    objects: Vec<Made>,
    /// The kinds of objects that `next()` of an iterator makes.
    firsts: Vec<usize>,
    /// The properties of which the place among the others isn't known, by the kind and the number of the name.
    unordered: Vec<(usize, usize)>,
    /// The properties that something may add to objects without them, which puts them after all
    /// others.
    added: FxHashSet<(usize, usize)>,
    /// The properties that something assigns after a literal made the object, by the kind and the
    /// number of the name, and the lists that something adds to, with [`ELEMENTS`].
    changed: FxHashSet<(usize, usize)>,
    /// The lists of which something assigns an element, or copies the elements to another.
    moved: FxHashSet<usize>,
    /// The kinds whose instances something compares with another.
    compared: FxHashSet<usize>,
    /// The lists of which something reads an element at a constant index, and those that are used
    /// in ways which a tuple can't be.
    indexed: FxHashSet<usize>,
    listed: FxHashSet<usize>,
    /// The kinds that `JSON.stringify` writes.
    written: Vec<usize>,
    /// The kinds that `console` prints.
    shown: Vec<usize>,
    /// The kinds that `structuredClone` copies.
    cloned: Vec<usize>,
    /// The lists of what the groups of a regular expression matched.
    matches: Vec<usize>,
    /// The lists that hold both instances and something else.
    mixed: Vec<usize>,
    /// Which candidates and literals turned out not to be structs.
    dropped: &'w mut Vec<bool>,
    /// The properties of what `JSON.parse` makes that the program checks itself, instead of
    /// trusting their types, by the object's literal and the number of the name.
    doubted: &'w mut Vec<(usize, usize)>,
    /// Those that this finds, of any object.
    doubts: Vec<(usize, usize)>,
    /// The kinds of objects that `JSON.parse` makes.
    parsed: Vec<usize>,
    has_dropped: bool,
    /// The roots of the families whose instances can be in any value.
    opened: BTreeSet<usize>,
    /// The kinds of functions that untyped code gets other than as methods of their object.
    loose: BTreeSet<usize>,
    /// The expressions whose instances are values, by their module and node.
    faced: FxHashSet<(usize, NodeId)>,
    /// What code that doesn't know the object assigns to properties, by their names.
    written_names: FxHashMap<&'a str, Ty>,
    /// Those that may be given something that stands for a method.
    replacing_names: FxHashSet<&'a str>,
    /// The names that Node's modules assign, which may be of a program's objects.
    library_names: FxHashSet<&'a str>,
    /// The objects of which such code may assign any property.
    writes_any: Dictionaries,
    /// Whether it assigns one that no candidate and no literal has, or one named by a number.
    writes_others: bool,
    /// The kinds of objects and instances whose properties code copies by their known names.
    copied: BTreeSet<usize>,
    /// The fields of candidates that something else than a constructor assigns.
    reassigned: BTreeSet<(usize, usize)>,
    /// The families with instances whose fields the program makes read-only.
    frozen: BTreeSet<usize>,
    /// The names of properties that such code deletes.
    deleted: FxHashSet<String>,
    /// Those of which it deletes some whose names it calculates.
    deletes_any: Dictionaries,
    /// The callee of the call that this is in, if that is a function of `Object` or `Reflect` whose
    /// call has the names of all properties that it assigns.
    named_function: Option<NodeId>,
    /// Which properties of kinds of objects something assigns, and the literal that makes the
    /// object, if that is known.
    assigned: BTreeSet<(usize, usize, Option<LiteralPlace>)>,
    /// The literals that make what variables always hold.
    literal_in: FxHashMap<(usize, SymbolId), LiteralPlace>,
    /// The candidates whose instances code outside of the class uses, knowing what they are.
    known_uses: FxHashMap<usize, u32>,
    /// How often code reads properties by each name of objects that it doesn't know.
    unknown_uses: FxHashMap<&'a str, u32>,
    /// Where those are that count.
    counted_uses: FxHashSet<(usize, Span)>,
    /// What the target of the assignment that this goes into is given, if that is known.
    given_target: Option<Ty>,
    /// The literals that are to be taken for something else, by their number among these.
    turned: Vec<usize>,
    /// The same for those of [`Literals::looked_up`].
    looked_up: Vec<usize>,
    /// See [`Literals::apart`].
    apart: Vec<usize>,
    /// The names that literals start dictionaries with.
    first_names: Vec<(usize, Vec<&'a str>)>,
    /// Pairs of candidates that can be in one place, but extend nothing in common.
    met: RefCell<Vec<(usize, usize)>>,
    /// The same for those that are assigned to a property of the same name of unknown objects.
    met_in_unknown: Vec<(usize, usize)>,
    /// What decides which properties of objects have several fields.
    noted: RefCell<split::Noted>,
    /// The names of properties that code gives instances of a candidate, which has none like them.
    grown: Vec<(usize, &'a str)>,
    /// The candidates to drop unless something else is found out about the program first, which
    /// may give them the field that they lack.
    lacking: Vec<usize>,
    /// The lists that something puts a tuple in the place of, and the objects with a dictionary,
    /// with that.
    clashes: RefCell<Vec<(usize, usize)>>,
    by_symbol: FxHashMap<Variable, usize>,
    narrowed: Narrowed,
    /// What [`Narrowed::inexact`] lacks.
    inexact: FxHashSet<Variable>,
    /// The parameters that may be ones that [`Walker::foreign`] finds.
    foreign: BTreeSet<Variable>,
    slots: FxHashMap<Slot, Ty>,
    /// The candidates that are constructed, those that they extend too, and their methods that
    /// are called, in order.
    constructed: Vec<usize>,
    used: Vec<usize>,
    called: Vec<(usize, &'a Function<'a>)>,
    /// Whether `JSON.stringify` writes instances.
    writes_json: bool,
    /// What stands for the calls of `toJSON` for instances of these families.
    json_calls: FxHashMap<usize, NodeId>,
    has_changed: bool,
    /// Whether the type of a slot did.
    has_widened: bool,
    /// Whether the types are final, and what uses them is checked.
    is_checking: bool,
    /// The candidate whose method or initialiser this is in.
    this: Option<usize>,
    /// The same for a function that is a value.
    receiver: Option<functions::Receiver>,
    /// The function whose result callers get directly.
    function: Option<NodeId>,
    /// What those do with it.
    results: Results,
    /// Around code whose `return`s don't leave the Rust function they are in.
    is_guarded: bool,
    /// Whether the next function is a method of a class.
    is_method: bool,
    /// Whether `this` is an instance of the class around it.
    has_own_this: bool,
    is_async_generator: bool,
    /// The calls whose generators need no object, with their modules.
    generating: FxHashSet<(usize, NodeId)>,
    /// The types of expressions, by their module and node.
    types: FxHashMap<(usize, NodeId), Ty>,
    /// The calls in each module.
    calls: Vec<(usize, NodeId, FunctionPlace)>,
    /// The functions that only lists' methods call.
    callbacks: Vec<FunctionPlace>,
    /// See [`Walker::unserved`].
    unserved: Vec<FunctionPlace>,
    /// Those of them that a method of something else gets for sure.
    refused: Vec<FunctionPlace>,
    /// Each `await Promise.all(list.map((it) => f(it)))` whose list and function are known.
    mapped: Vec<(usize, NodeId)>,
    /// See [`Structs::characters`].
    characters: Vec<(usize, NodeId)>,
    /// The callees of calls of functions in fields.
    callees: FxHashSet<(usize, NodeId)>,
    /// Those that are values without objects.
    functions: Vec<FunctionPlace>,
    /// Those of them that nothing calls.
    uncalled: Vec<FunctionPlace>,
    /// The calls of kinds of functions that return promises, with those.
    settling: Vec<(FunctionPlace, usize)>,
    /// The calls that make promises of a kind, with that.
    promised: Vec<(FunctionPlace, usize)>,
    /// The `new Promise(…)`s that make no objects, with the kinds of what they make.
    settlers: Vec<(FunctionPlace, Settler<usize>)>,
    /// The calls of `then` and so on of promises that need no object.
    derived: Vec<(FunctionPlace, Derived<usize>)>,
    /// What goes from one field to another without being in the source.
    passing: Vec<deriving::Passing>,
    /// Those that use `this`, with the kind of literal that it is.
    receivers: Vec<(FunctionPlace, usize)>,
    /// What each module gives fields.
    values: Vec<(usize, usize, usize, Assigned<'a>)>,
    /// What the elements of lists are given, other than `undefined`: the module, the list and the
    /// value.
    elements: Vec<(usize, usize, Assigned<'a>)>,
    /// In each module, the classes that `new` makes instances of, and the ones `super(…)` is in.
    made: Vec<(usize, NodeId, usize)>,
    super_calls: Vec<(usize, NodeId, usize)>,
    /// The `instanceof`s in each module, with the class on the left, if any, and that on the
    /// right.
    tests: Vec<(usize, NodeId, Option<usize>, usize)>,
    /// The `it.constructor.name`s, with the module and the class of `it`.
    class_names: Vec<(usize, NodeId, usize)>,
    /// What [`Structs::early`] has, with the module and the class.
    early: Vec<(usize, NodeId, usize)>,
    /// The classes that the program gets from their instances.
    handed_out: BTreeSet<usize>,
    /// What [`Structs::class_values`] has, with the module and the class.
    class_values: Vec<(usize, NodeId, usize)>,
    /// What [`Structs::kept`] has, with the module.
    kept: Vec<(usize, NodeId, String)>,
    /// The kinds of list that a method made where the language makes an instance of a class that
    /// extends `Array`, and that class.
    species: Vec<(usize, usize)>,
    /// The kinds of list of which something tests whether they are instances of such a class.
    tested_lists: Vec<usize>,
    /// The `instanceof`s of `Map` and `Set` in each module, and whether they are `true` for all
    /// that isn't `null` or `undefined`.
    kept_tests: Vec<(usize, NodeId, bool)>,
    /// The calls of `Object.assign` that assign fields, by module, as in [`Structs::assigns`].
    assigns: Vec<(usize, NodeId, Vec<String>)>,
    /// The properties of kinds of objects that something gives `undefined`.
    undefined: FxHashSet<(usize, usize)>,
    /// The calls in each module that can run several methods.
    dispatches: Vec<(usize, NodeId, Dispatch)>,
    /// What those are for instances of other classes, with the root of the family.
    others: Vec<(usize, NodeId, usize, Lacking)>,
    /// The `in`s with a constant name, with the classes for which they are `true`.
    names_in: Vec<(usize, NodeId, Vec<usize>)>,
    /// What [`InstanceTypes::claim`] has, with the module.
    claims: Vec<(usize, NodeId, claims::Use)>,
    /// The tests that guesses made in each module, with the type of what they ask about and the
    /// kind of object that it could be, if those are structs.
    object_tests: Vec<(usize, NodeId, Ty, Option<usize>)>,
    /// Those whose values go where any value can be.
    unneeded: FxHashSet<(usize, NodeId)>,
    /// An expression that isn't taken for what the private name used on it says.
    unclaimed: Option<NodeId>,
    /// The uses of private names on what nothing is known to give a value, and those among them
    /// that [`Self::settle_claims`] has settled.
    valueless: FxHashSet<(usize, NodeId)>,
    settled: FxHashSet<(usize, NodeId)>,
    /// Those for the property of a literal's object: the module, the `in`, the kind and the name.
    searched: Vec<(usize, NodeId, usize, &'a str)>,
    /// The calls of `Object.values` and the like that list the fields of a kind of object.
    listed_fields: Vec<(usize, NodeId, usize)>,
    /// The kinds of objects of which something calculates the name of a property, with what the
    /// program's types say of that.
    by_calculated_name: BTreeMap<usize, Dictionaries>,
    /// Those of them that something doesn't only read.
    enumerated: BTreeSet<usize>,
    /// Those that it reads by other names than texts of the program.
    named_freely: BTreeSet<usize>,
    /// What the properties of the objects that literals make start with.
    held: FxHashMap<usize, Vec<Ty>>,
    /// The calls of `JSON.parse` in each module.
    parses: Vec<(usize, NodeId)>,
    /// What this finds out about instances that are used as values.
    boxes: Boxes<'a>,
    /// The roots of the families whose instances can be.
    boxable: FxHashSet<usize>,
    /// The candidate whose constructor this is in, outside of functions in there.
    constructor: Option<usize>,
}

impl<'w, 'c, 'a> Walker<'w, 'c, 'a> {
    fn new(
        context: &'w Context<'c, 'a>,
        modules: &'w [usize],
        literals: &'w Literals<'a>,
        (dropped, doubted): (&'w mut Vec<bool>, &'w mut Vec<(usize, usize)>),
    ) -> Self {
        let by_symbol = context.candidates.iter().enumerate();
        let by_symbol = by_symbol
            .filter(|(index, it)| !dropped[*index] && it.class.is_some())
            .map(|(index, it)| ((it.module, it.symbol), index))
            .collect();
        Self {
            context,
            modules,
            module: 0,
            literals,
            kinds: RefCell::new((0..literals.records.len()).collect()),
            records: RefCell::new(literals.records.clone()),
            counts: RefCell::new(literals.counts.clone()),
            uses_this: RefCell::new(literals.uses_this.clone()),
            counts_arguments: RefCell::new(literals.counts_arguments.clone()),
            plain: RefCell::new(literals.plain.clone()),
            has_merged: Cell::new(false),
            known: RefCell::default(),
            units: RefCell::default(),
            extent: Extent::All,
            evaluated: Vec::new(),
            orders: Vec::new(),
            first_names: Vec::new(),
            texts: RefCell::default(),
            named: RefCell::default(),
            numbered: RefCell::default(),
            doubtful: FxHashSet::default(),
            unknown: Vec::new(),
            idle: Idle::default(),
            fills_functions: false,
            objects: Vec::new(),
            firsts: Vec::new(),
            unordered: Vec::new(),
            added: FxHashSet::default(),
            changed: FxHashSet::default(),
            moved: FxHashSet::default(),
            compared: FxHashSet::default(),
            indexed: FxHashSet::default(),
            listed: FxHashSet::default(),
            written: Vec::new(),
            shown: Vec::new(),
            cloned: Vec::new(),
            matches: Vec::new(),
            mixed: Vec::new(),
            dropped,
            doubted,
            doubts: Vec::new(),
            parsed: Vec::new(),
            has_dropped: false,
            opened: BTreeSet::new(),
            loose: BTreeSet::new(),
            faced: FxHashSet::default(),
            written_names: FxHashMap::default(),
            replacing_names: FxHashSet::default(),
            library_names: FxHashSet::default(),
            writes_any: Dictionaries::default(),
            writes_others: false,
            copied: BTreeSet::new(),
            deleted: FxHashSet::default(),
            deletes_any: Dictionaries::default(),
            named_function: None,
            assigned: BTreeSet::new(),
            literal_in: FxHashMap::default(),
            known_uses: FxHashMap::default(),
            unknown_uses: FxHashMap::default(),
            counted_uses: FxHashSet::default(),
            reassigned: BTreeSet::new(),
            frozen: BTreeSet::new(),
            given_target: None,
            turned: Vec::new(),
            looked_up: Vec::new(),
            apart: Vec::new(),
            met: RefCell::default(),
            met_in_unknown: Vec::new(),
            noted: RefCell::default(),
            grown: Vec::new(),
            lacking: Vec::new(),
            clashes: RefCell::default(),
            by_symbol,
            narrowed: Narrowed::default(),
            inexact: FxHashSet::default(),
            foreign: BTreeSet::new(),
            slots: FxHashMap::default(),
            constructed: Vec::new(),
            used: Vec::new(),
            called: Vec::new(),
            writes_json: false,
            json_calls: FxHashMap::default(),
            has_changed: false,
            has_widened: false,
            is_checking: false,
            this: None,
            receiver: None,
            function: None,
            results: Results::Value,
            is_guarded: false,
            is_method: false,
            has_own_this: false,
            is_async_generator: false,
            generating: FxHashSet::default(),
            types: FxHashMap::default(),
            calls: Vec::new(),
            callbacks: Vec::new(),
            unserved: Vec::new(),
            refused: Vec::new(),
            mapped: Vec::new(),
            characters: Vec::new(),
            callees: FxHashSet::default(),
            functions: Vec::new(),
            uncalled: Vec::new(),
            settling: Vec::new(),
            promised: Vec::new(),
            settlers: Vec::new(),
            derived: Vec::new(),
            passing: Vec::new(),
            receivers: Vec::new(),
            values: Vec::new(),
            elements: Vec::new(),
            made: Vec::new(),
            super_calls: Vec::new(),
            tests: Vec::new(),
            class_names: Vec::new(),
            early: Vec::new(),
            handed_out: BTreeSet::new(),
            class_values: Vec::new(),
            kept: Vec::new(),
            species: Vec::new(),
            tested_lists: Vec::new(),
            kept_tests: Vec::new(),
            assigns: Vec::new(),
            undefined: FxHashSet::default(),
            dispatches: Vec::new(),
            others: Vec::new(),
            names_in: Vec::new(),
            claims: Vec::new(),
            unneeded: FxHashSet::default(),
            object_tests: Vec::new(),
            unclaimed: None,
            valueless: FxHashSet::default(),
            settled: FxHashSet::default(),
            searched: Vec::new(),
            listed_fields: Vec::new(),
            by_calculated_name: BTreeMap::new(),
            enumerated: BTreeSet::new(),
            named_freely: BTreeSet::new(),
            held: FxHashMap::default(),
            parses: Vec::new(),
            boxes: Boxes::default(),
            boxable: FxHashSet::default(),
            constructor: None,
        }
    }

    /// The module this is in.
    fn here(&self) -> &'w ModuleContext<'c, 'a> {
        &self.context.modules[self.module]
    }

    fn solve(&mut self) {
        loop {
            (self.has_changed, self.has_widened) = (false, false);
            self.pass();
            self.join_names();
            if self.has_merged.take() {
                self.merge_slots();
                self.extent = Extent::Stale;
            } else if self.has_changed || self.has_widened {
                self.extent = Extent::Stale;
            } else if self.extent == Extent::Stale {
                self.extent = Extent::All;
            } else if self.fill_empty() {
                self.extent = Extent::Stale;
            } else if !self.settle_claims() {
                break;
            }
        }
        for (literal, other) in self.clashes.take() {
            let (kind, other) = (self.kind(literal), self.kind(other));
            if self.form(other) != Form::Record || self.is_like(kind, other) {
                self.turn(kind);
            }
        }
        if self.has_dropped {
            return;
        }
        self.is_checking = true;
        self.pass();
        self.unserved = self.unserved();
        self.refused.retain(|it| self.unserved.contains(it));
        self.turn_named();
        self.check_kept();
        if !self.has_dropped {
            for class in std::mem::take(&mut self.lacking) {
                self.drop_class(Some(class));
            }
        }
        if !self.mixed.is_empty() && !self.has_dropped {
            // Without the classes that gain nothing from being structs, some aren't mixed.
            self.check_opened();
        }
        self.drop_mixed();
        self.drop_unknown();
        for (kind, name) in std::mem::take(&mut self.doubts) {
            if self.parsed.contains(&kind) && !self.is_doubted(kind, name) {
                self.doubted.push((kind, name));
                self.has_dropped = true;
            }
        }
        if !self.has_dropped {
            self.check_boxed(self.modules);
            self.check_opened();
        }
        if !self.has_dropped {
            self.check_written();
            self.drop_mixed();
        }
    }

    /// Notes a function that a method gets of something that has a type. What has none yet may turn
    /// out to be a list.
    fn note_refused(&mut self, it: &CallExpression<'a>) {
        if self.is_checking
            && let Some(callback) = Callback::of(it)
            && let Expression::StaticMemberExpression(member) = &it.callee
            && self.ty(&member.object) != Ty::default()
        {
            self.refused
                .push((self.module, callback.function.node_id()));
        }
    }

    /// See [`inlined`]. These need objects after all.
    fn unserved(&self) -> Vec<FunctionPlace> {
        let served = self.callbacks.iter().chain(&self.mapped).copied();
        let served: FxHashSet<FunctionPlace> = served.collect();
        let all = inlined(&self.context.modules, self.modules);
        all.filter(|it| !served.contains(it)).collect()
    }

    /// Whether all properties of a kind of object could be values of a dictionary.
    fn is_like(&self, object: usize, record: usize) -> bool {
        let value = self.slot(Slot::Element(record));
        let names = self.names(object).unwrap_or_default();
        let mut slots = names.into_iter().map(|it| Slot::Field(object, it));
        let form = |ty: Ty| ty.class.map(|it| self.form(it));
        let plain = |ty: Ty| Ty { class: None, ..ty };
        slots.all(|it| {
            let ty = self.slot(it);
            let is_known = ty.class.is_none() || form(ty) == form(value);
            is_known && plain(ty).join(plain(value)) == plain(value)
        })
    }

    /// Drops what something unknown flows to, unless something else changed first. More code may
    /// run then, such as methods that untyped code calls, which may give that a value.
    fn drop_unknown(&mut self) {
        if !self.has_dropped {
            for class in std::mem::take(&mut self.unknown) {
                self.drop_class(Some(class));
            }
        }
        if !self.has_dropped && self.fills_functions {
            for literal in std::mem::take(&mut self.idle.new) {
                self.has_dropped |= !std::mem::replace(&mut self.dropped[literal], true);
            }
            for class in std::mem::take(&mut self.idle.values) {
                self.let_out(class);
            }
            self.inexact.extend(self.idle.parameters.drain(..));
        }
    }

    /// Drops lists of instances and other things, unless something else is dropped first.
    fn drop_mixed(&mut self) {
        if !self.has_dropped {
            for list in std::mem::take(&mut self.mixed) {
                self.drop_literal(list);
            }
        }
    }

    /// The variables and properties that can hold an instance or something else, if the program
    /// finds out which, except for those that are known already.
    fn tested_unions(&self) -> Narrowed {
        let mut unions = Narrowed {
            inexact: self.inexact.clone(),
            ..Narrowed::default()
        };
        for (slot, ty) in &self.slots {
            let is_union = ty.class.is_some() && ty.has_others() || ty.is_nullable_primitive();
            if !is_union {
                continue;
            }
            match slot {
                Slot::Variable(variable) => {
                    let narrowing = &self.context.modules[variable.0].narrowing;
                    if narrowing.has(variable.1) && !self.narrowed.variables.contains(variable) {
                        unions.variables.insert(*variable);
                    }
                }
                Slot::Field(kind, field) => {
                    let modules = &self.context.modules;
                    if let Some(name) = self.field_name(*kind, *field)
                        && !self.narrowed.fields.contains(&(*kind, *field))
                        && modules.iter().any(|it| it.narrowing.names().contains(name))
                    {
                        // The kinds may not be one yet when the analysis starts again.
                        let same = (0..self.dropped.len()).filter(|it| self.kind(*it) == *kind);
                        unions.fields.extend(same.map(|it| (it, *field)));
                        unions.fields.insert((*kind, *field));
                    }
                }
                _ => {}
            }
        }
        let thrown = self.boxes.thrown.difference(&self.narrowed.thrown);
        unions.thrown = thrown.copied().collect();
        unions
    }

    /// The name of a property of a candidate or object that isn't private.
    fn field_name(&self, kind: usize, field: usize) -> Option<&'a str> {
        if kind >= self.context.candidates.len() {
            return self.literals.names.get(field).copied();
        }
        let families = &self.context.families;
        match families.fields(families.root(kind)).get(field)?.0 {
            Key::Public(name) => Some(name),
            _ => None,
        }
    }

    /// The type of the variable or property that an expression reads, by what the program found
    /// out there.
    fn narrow(&self, expression: NodeId, ty: Ty) -> Ty {
        let Some(facts) = self.here().narrowing.facts(expression) else {
            return ty;
        };
        if ty.is_mixed || !ty.is_closed() {
            return ty;
        }
        let is_possible = |class: &usize| {
            let form = match self.form(*class) {
                Form::List | Form::Tuple => Allowed::ARRAY,
                _ => Allowed::OBJECT,
            };
            facts.allowed.has(form) && !facts.not.iter().any(|not| self.is_always(*class, *not))
        };
        let mut others = ty.others;
        for (allowed, kinds) in [
            (Allowed::NUMBER, Kinds::NUMBER),
            (Allowed::TRUE, Kinds::TRUE),
            (Allowed::FALSE, Kinds::FALSE),
            (Allowed::STRING, Kinds::STRING),
        ] {
            if !facts.allowed.has(allowed) {
                others = others.without(kinds);
            }
        }
        Ty {
            undefined: ty.undefined && facts.allowed.has(Allowed::UNDEFINED),
            null: ty.null && facts.allowed.has(Allowed::NULL),
            class: ty.class.filter(is_possible),
            is_mixed: false,
            others,
            makes: ty.makes,
        }
    }

    /// Whether every instance of `class` is one of the class in this variable too.
    fn is_always(&self, class: usize, of: SymbolId) -> bool {
        let families = &self.context.families;
        class < self.context.candidates.len()
            && self.class_in(of).is_some_and(|of| {
                let mut all = families.below(class);
                all.all(|it| families.line(it).any(|it| it == of))
            })
    }

    /// The candidate in a variable of this module, which may import it.
    fn class_in(&self, symbol: SymbolId) -> Option<usize> {
        let imported = self.here().imports.get(&symbol).copied();
        let class = imported.unwrap_or((self.module, symbol));
        self.by_symbol.get(&class).copied()
    }

    /// The candidate or kind of an instance that something keeps as one: it is only that or
    /// nullish, or in a union with primitive values.
    fn kept(&self, ty: Ty) -> Option<usize> {
        ty.only().or_else(|| self.union(ty))
    }

    /// That of the instances in such a union.
    fn union(&self, ty: Ty) -> Option<usize> {
        self.literals.union(ty, self.context.candidates.len())
    }

    fn is_doubted(&self, kind: usize, name: usize) -> bool {
        let mut doubted = self.doubted.iter();
        doubted.any(|(of, other)| *other == name && self.kind(*of) == kind)
    }

    /// The program looks whether something isn't of the type it has.
    fn doubt(&mut self, value: &Expression<'a>) {
        if !self.is_checking {
            return;
        }
        let value = value.get_inner_expression();
        if let Some(it) = self.property(value) {
            let field = self.field(it);
            self.doubts.extend(field);
        } else if let Some(kind) = self.ty(value).only()
            && self.is_parsed(kind)
        {
            self.drop_class(Some(kind));
        }
    }

    /// The same if its type isn't nullish.
    fn doubt_nullish(&mut self, value: &Expression<'a>) {
        let is_nullish = |ty: Ty| ty.undefined || ty.null;
        let slot = self.read(value.get_inner_expression());
        if !is_nullish(self.ty(value)) && !slot.is_some_and(|slot| is_nullish(self.slot(slot))) {
            self.doubt(value);
        }
    }

    /// Whether `JSON.parse` makes lists or objects of a kind.
    fn is_parsed(&self, kind: usize) -> bool {
        let first = self.context.candidates.len();
        let mut all = self.literals.declared.values();
        all.any(|(of, declared)| {
            let numbers = declared.parts().into_iter().filter_map(Declared::number);
            numbers
                .map(|it| first + of + it)
                .any(|it| self.kind(it) == kind)
        })
    }

    /// What a call of `JSON.parse` is declared to return, and the first number for that.
    fn parsed(&self, it: &CallExpression<'a>) -> Option<&'w (usize, Declared<'a>)> {
        let declared = self
            .literals
            .declared
            .get(&(self.module, it.node_id.get()))?;
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let Expression::Identifier(json) = &member.object else {
            return None;
        };
        let is_known = self.symbol(json).is_none() && !self.context.changes.json;
        is_known.then_some(declared)
    }

    /// The kind that a part of what `JSON.parse` returns is of.
    fn part_kind(&self, first: usize, part: &Declared<'a>) -> Option<usize> {
        let literal = self.context.candidates.len() + first + part.place()?;
        (!self.dropped[literal]).then(|| self.kind(literal))
    }

    fn ty_of_part(&self, first: usize, part: &Declared<'a>) -> Ty {
        let of = |primitive: Primitive| match primitive {
            Primitive::Number => Ty::NUMBER,
            Primitive::Boolean => Ty::BOOLEAN,
            Primitive::String => Ty::STRING,
        };
        let ty = match &part.shape {
            DeclaredShape::Any => return Ty::OTHER,
            DeclaredShape::Primitive(it) => of(*it),
            DeclaredShape::Union(primitives, part) => {
                let part = self.ty_of_part(first, part);
                primitives.iter().fold(part, |ty, it| {
                    ty.join(match it {
                        DeclaredPrimitive::Any(it) => of(*it),
                        DeclaredPrimitive::Only(value) => Ty::of(Kinds::only(*value)),
                    })
                })
            }
            _ => self.part_kind(first, part).map_or(Ty::OTHER, Ty::instance),
        };
        Ty {
            undefined: part.is_optional,
            null: part.is_nullable,
            ..ty
        }
    }

    /// Goes through what `JSON.parse` returns.
    fn walk_parsed(&mut self, first: usize, declared: &'w Declared<'a>) {
        for part in declared.parts() {
            let kind = self.part_kind(first, part);
            let held = match &part.shape {
                DeclaredShape::Array(_, element) => vec![(None, &**element)],
                DeclaredShape::Object(_, properties) => {
                    let number = |name| self.literals.by_name.get(name).copied();
                    let all = properties.iter();
                    all.map(|(name, property)| (number(*name), property))
                        .collect()
                }
                _ => continue,
            };
            for (name, held) in &held {
                let ty = self.ty_of_part(first, held);
                let Some(kind) = kind else {
                    // It is any value then, with all that it holds.
                    if self.is_checking {
                        self.drop_class(ty.class);
                    }
                    continue;
                };
                self.walk_part(kind, *name, held, ty);
            }
            let Some(kind) = kind.map(|kind| self.kind(kind)) else {
                continue;
            };
            for name in self.names(kind).unwrap_or_default() {
                if !held.iter().any(|(own, _)| *own == Some(name)) {
                    self.join(Slot::Lacks(kind, name), Ty::UNDEFINED);
                    self.widen_lacking(Slot::Field(kind, name), Ty::UNDEFINED);
                    self.value(kind, name, Assigned::Undefined);
                }
            }
            if self.is_checking {
                self.parsed.push(kind);
                if self.form(kind) == Form::List {
                    self.check_items(kind);
                } else {
                    self.evaluated.push(kind);
                    // It can have others, and in any order.
                    self.unordered.push((kind, 0));
                }
            }
        }
    }

    /// Goes through a property or, without a name, the elements of what `JSON.parse` makes.
    fn walk_part(&mut self, kind: usize, name: Option<usize>, held: &Declared<'a>, ty: Ty) {
        let kind = self.kind(kind);
        let Some(name) = name else {
            self.join(Slot::Element(kind), ty);
            let kind = self.kind(kind);
            self.check_fits(ty, Slot::Element(kind), true);
            return;
        };
        let is_doubted = self.is_doubted(kind, name);
        if is_doubted && self.is_checking {
            self.drop_class(ty.class);
        }
        let ty = if is_doubted { Ty::OTHER } else { ty };
        self.join(Slot::Field(kind, name), ty);
        let kind = self.kind(kind);
        self.check_fits(ty, Slot::Field(kind, name), true);
        self.value(kind, name, Assigned::Known(ty.item_type()));
        if is_doubted || held.is_optional || held.shape == DeclaredShape::Any {
            self.join(Slot::Lacks(kind, name), Ty::UNDEFINED);
            self.widen_lacking(Slot::Field(kind, name), Ty::UNDEFINED);
            self.value(kind, name, Assigned::Undefined);
        }
    }

    /// Finds everything that `JSON.stringify` writes, and in what order. Drops what it can't.
    /// The fields that are public of the instances of exactly `class`, in the order that they get
    /// them, if they always have them all.
    fn properties(&self, class: usize) -> Option<Vec<usize>> {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        let root = families.root(class);
        let mut line: Vec<usize> = families.line(class).collect();
        line.reverse();
        let is_error = families.native(candidates, class).is_some();
        if families.emitter(candidates, class).is_some()
            || families.keeper(candidates, class).is_some()
        {
            return None;
        }
        let mut all = Vec::new();
        for candidate in line.into_iter().map(|it| &candidates[it]) {
            for field in &candidate.fields {
                let name = match field.key {
                    Key::Public(name) => name,
                    // Only an object has the function.
                    Key::Bound(_) => return None,
                    _ => continue,
                };
                // `Error` gives them that.
                if is_error && name == errors::MESSAGE {
                    continue;
                }
                let is_there = field.is_definite || field.is_present;
                if !is_there || !name.is_ascii() {
                    return None;
                }
                let field = families.slot(root, field.key)?;
                if !all.contains(&field) {
                    all.push(field);
                }
            }
        }
        Some(all)
    }

    /// What JSON and `console` need of a class and all that share its struct: everything their
    /// public fields hold. There is nothing if some have those in no fixed order.
    fn property_slots(&self, root: usize) -> Option<Vec<Slot>> {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        let members = families.members(root).iter();
        let mut made = members.filter(|it| self.constructed.contains(it));
        let mut slots = Vec::new();
        made.all(|class| {
            let name = candidates[*class].name();
            let has_name = !name.is_empty() && !name.contains('.');
            let Some(own) = self.properties(*class).filter(|_| has_name) else {
                return false;
            };
            slots.extend(own.into_iter().map(|field| Slot::Field(root, field)));
            true
        })
        .then_some(slots)
    }

    /// The `toJSON` methods of a class and all that share its struct, and whether each made class
    /// has one. There is nothing if JSON could need more than calling those with an instance.
    fn json_methods(&self, root: usize) -> Option<(Vec<Target<'a>>, bool)> {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        let key = Key::Public(TO_JSON);
        let mut targets: Vec<Target<'a>> = Vec::new();
        let mut is_all = true;
        for &class in families.members(root) {
            let mut line = families.line(class);
            let is_other = |it: usize| {
                let it = &candidates[it];
                it.field(key).is_some() || it.has_code(key) && it.method(key).is_none()
            };
            if line.any(is_other) || self.may_replace(class, key) {
                return None;
            }
            if !self.constructed.contains(&class) {
                continue;
            }
            let Some((owner, function)) = families.method(candidates, class, key) else {
                is_all = false;
                continue;
            };
            let direct = self.direct(self.place(owner, function))?;
            if direct.count() > 0 || direct.rest().is_some() || direct.is_coroutine() {
                return None;
            }
            match targets.iter_mut().find(|it| it.owner == owner) {
                Some(target) => target.classes.push(class),
                None => targets.push(Target {
                    classes: vec![class],
                    owner,
                    function,
                }),
            }
        }
        Some((targets, is_all))
    }

    /// What `JSON.stringify` needs of such classes: what their `toJSON` methods return, and what
    /// is in the public fields if some have none.
    fn written_slots(&mut self, root: usize) -> Option<Vec<Slot>> {
        let (targets, is_all) = self.json_methods(root)?;
        if targets.is_empty() {
            return self.property_slots(root);
        }
        let mut slots = Vec::new();
        for target in &targets {
            let slot = Slot::Result(self.place(target.owner, target.function));
            let result = self.slot(slot);
            // JSON doesn't call the `toJSON` of what another returns.
            let is_plain = match self.kept(result) {
                Some(held) => {
                    let held = self.context.families.root(held);
                    self.context.candidates.get(held).is_none()
                        || (self.json_methods(held)).is_some_and(|(all, _)| all.is_empty())
                }
                None => result.primitive().is_some(),
            };
            if !is_plain {
                return None;
            }
            slots.push(slot);
        }
        if !is_all {
            slots.extend(self.property_slots(root)?);
        }
        let candidates = &self.context.candidates;
        let module = candidates[root].module;
        let mut members = self.context.families.members(root).iter();
        let node = members.find_map(|it| {
            let candidate = &candidates[*it];
            candidate.node().filter(|_| candidate.module == module)
        })?;
        let call = implied_call_at(node);
        let before = std::mem::replace(&mut self.module, module);
        self.note_dispatch(call, &targets);
        self.module = before;
        self.json_calls.insert(root, call);
        Some(slots)
    }

    /// Whether `JSON.stringify` of an instance can give `undefined`, as its `toJSON` can.
    fn may_omit(&self, kind: usize) -> bool {
        let root = self.context.families.root(kind);
        if self.context.candidates.get(root).is_none() {
            return false;
        }
        let targets = self.json_methods(root).map_or(Vec::new(), |(it, _)| it);
        targets.iter().any(|it| {
            let place = self.place(it.owner, it.function);
            self.slot(Slot::Result(place)).undefined
        })
    }

    /// Notes that JSON calls the `toJSON` methods of everything that is made.
    fn call_json_methods(&mut self) {
        if !self.writes_json {
            return;
        }
        let candidates = &self.context.candidates;
        let own = |class: usize| {
            let mut methods = candidates[class].methods.iter();
            let method = methods.find(|(key, _)| *key == Key::Public(TO_JSON))?;
            Some((class, method.1))
        };
        let all: Vec<_> = (0..candidates.len())
            .filter(|class| !self.dropped[*class] && self.is_made(*class))
            .filter_map(own)
            .collect();
        for (owner, function) in all {
            self.note_called(&Target {
                classes: Vec::new(),
                owner,
                function,
            });
        }
    }

    /// Whether `%s` or `%d` in what `console` prints could call a method of an instance.
    fn has_text_method(&self, class: usize) -> bool {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        let mut classes = families.below(class).flat_map(|it| families.line(it));
        classes.any(|it| {
            candidates[it].methods.iter().any(|(key, _)| {
                matches!(key, Key::Public(name)
                    if matches!(*name, "toString" | "valueOf"))
            })
        })
    }

    fn check_written(&mut self) {
        let mut done = Vec::new();
        for kind in std::mem::take(&mut self.written) {
            self.write(kind, &mut Vec::new(), &mut done);
        }
        self.written = done;
        let mut done = Vec::new();
        for kind in std::mem::take(&mut self.shown) {
            self.show(kind, &mut done);
        }
        self.shown = done;
        let mut done = Vec::new();
        for kind in std::mem::take(&mut self.cloned) {
            self.check_cloned(kind, &mut Vec::new(), &mut done);
        }
        self.cloned = done;
        self.check_species();
        self.check_searched();
        self.check_listed();
    }

    /// Has the objects be dictionaries in which `in` looks for something, if their literals don't
    /// say for good which properties they have.
    fn check_searched(&mut self) {
        let mut all = std::mem::take(&mut self.searched);
        for (_, _, kind, name) in &mut all {
            *kind = self.kind(*kind);
            let names = self.names(*kind);
            let is_known = names.is_some_and(|names| self.has_shapes(*kind, &names))
                || self.is_declared(*kind, name);
            if !is_known && !self.turn(*kind) {
                self.drop_class(Some(*kind));
            }
        }
        self.searched = all;
    }

    /// The same for what a value of one kind leads to. `path` leads to that.
    fn write(&mut self, kind: usize, path: &mut Vec<usize>, done: &mut Vec<usize>) {
        let kind = self.context.families.root(kind);
        if done.contains(&kind) {
            return;
        }
        let names = self.names(kind);
        let slots = match (self.form(kind), &names) {
            (Form::List, _) => vec![Slot::Element(kind)],
            (Form::Class, _) if let Some(slots) = self.written_slots(kind) => slots,
            // Any value could be a function called `toJSON`.
            (Form::Record, _)
                if let element = self.slot(Slot::Element(kind))
                    && (element.primitive().is_some() || self.kept(element).is_some()) =>
            {
                vec![Slot::Element(kind)]
            }
            (Form::Object, Some(names)) => {
                names.iter().map(|name| Slot::Field(kind, *name)).collect()
            }
            // The others need more than their fields.
            _ => return self.hand_out(Ty::instance(kind)),
        };
        if let Some(start) = path.iter().position(|of| *of == kind) {
            if self.can_have_cycles(&path[start..]) {
                // Its objects could contain themselves, which is an error.
                self.hand_out(Ty::instance(kind));
            }
            return;
        }
        if let Some(names) = names {
            let mut texts = names.iter().map(|name| self.literals.names[*name]);
            let is_plain = texts.all(|name| name != "toJSON" && name.is_ascii());
            let order = self.order(kind, &mut Vec::new());
            let order = order.or_else(|| self.has_shapes(kind, &names).then_some(names));
            match order.filter(|_| is_plain) {
                Some(order) => {
                    let literal = kind - self.context.candidates.len();
                    self.records.borrow_mut()[literal] = Some(order);
                }
                None => return self.hand_out(Ty::instance(kind)),
            }
        }
        path.push(kind);
        for slot in slots {
            if let Some(held) = self.slot(slot).class {
                if self.is_opened(held) {
                    // The object that stands for it can have other properties too.
                    self.hand_out(Ty::instance(kind));
                } else {
                    self.write(held, path, done);
                }
            }
        }
        path.pop();
        done.push(kind);
    }

    /// Finds every kind that a copy of a value of this kind has. Drops those of which a copy needs
    /// more than copies of what they hold. `path` leads to this kind.
    fn check_cloned(&mut self, kind: usize, path: &mut Vec<usize>, done: &mut Vec<usize>) {
        let kind = self.kind(kind);
        if done.contains(&kind) {
            return;
        }
        let slots = match (self.form(kind), self.names(kind)) {
            (Form::Object, Some(names)) => {
                names.iter().map(|name| Slot::Field(kind, *name)).collect()
            }
            (Form::List | Form::Record | Form::Map | Form::Set, _) => self.item_slots(kind),
            // The copy of an instance of a class is a plain object, and functions have none.
            _ => return self.hand_out(Ty::instance(kind)),
        };
        // An array that a regular expression gives has more properties than its elements.
        let is_match = self.matches.iter().any(|it| self.kind(*it) == kind);
        if is_match || self.is_opened(kind) || path.contains(&kind) {
            return self.hand_out(Ty::instance(kind));
        }
        path.push(kind);
        for slot in slots {
            let ty = self.slot(slot);
            if let Some(held) = ty.only() {
                self.check_cloned(held, path, done);
            } else if !ty.is_plain() && ty != Ty::default() {
                self.hand_out(Ty::instance(kind));
            }
        }
        path.pop();
        done.push(kind);
    }

    /// Whether objects of kinds that lead to each other can contain themselves. What an object is
    /// made with is older than it, so that takes a change.
    fn can_have_cycles(&self, kinds: &[usize]) -> bool {
        let mut changed = self.changed.iter();
        kinds
            .iter()
            .any(|kind| matches!(self.form(*kind), Form::Record | Form::Class))
            || changed.any(|(of, name)| {
                let kind = self.kind(*of);
                let slot = if *name == ELEMENTS {
                    Slot::Element(kind)
                } else {
                    Slot::Field(kind, *name)
                };
                kinds.contains(&kind) && self.slot(slot).class.is_some()
            })
    }

    /// Finds everything that `console` prints of a kind, and in what order. Drops what it can't.
    fn show(&mut self, kind: usize, done: &mut Vec<usize>) {
        let kind = self.context.families.root(kind);
        if done.contains(&kind) {
            return;
        }
        done.push(kind);
        if self.matches.iter().any(|it| self.kind(*it) == kind) {
            return self.hand_out(Ty::instance(kind));
        }
        let slots = match (self.form(kind), self.names(kind)) {
            (Form::Class, _) if let Some(slots) = self.property_slots(kind) => slots,
            (Form::List | Form::Record, _) => vec![Slot::Element(kind)],
            (Form::Object, Some(names)) => {
                let mut all = names.iter();
                // It shows a property that is `undefined`, but not one that isn't there.
                let has_all = all.all(|name| self.slot(Slot::Lacks(kind, *name)) == Ty::default());
                let order = self.order(kind, &mut Vec::new()).filter(|_| has_all);
                let shapes = || self.has_shapes(kind, &names).then(|| names.clone());
                let Some(order) = order.or_else(shapes) else {
                    return self.hand_out(Ty::instance(kind));
                };
                let literal = kind - self.context.candidates.len();
                self.records.borrow_mut()[literal] = Some(order);
                names.iter().map(|name| Slot::Field(kind, *name)).collect()
            }
            _ => return self.hand_out(Ty::instance(kind)),
        };
        for slot in slots {
            if let Some(held) = self.slot(slot).class {
                if self.is_opened(held) {
                    // The object that stands for it can have other properties too.
                    self.hand_out(Ty::instance(kind));
                } else {
                    self.show(held, done);
                }
            }
        }
    }

    /// Whether the literal that makes an object says for good which of these properties it has.
    fn has_shapes(&self, kind: usize, names: &[usize]) -> bool {
        let is_kind = |of: &usize| self.kind(*of) == kind;
        let mut others = self.parsed.iter().chain(&self.firsts);
        let mut objects = self.objects.iter().filter(|it| is_kind(&it.kind));
        !others.any(is_kind)
            && objects.all(|it| {
                let mut lacking = names.iter().filter(|name| !it.names.contains(name));
                self.given(it).is_some() && !lacking.any(|name| self.may_get(it, *name))
            })
    }

    /// Whether something can assign a property to the objects of a literal.
    fn may_get(&self, made: &Made, name: usize) -> bool {
        let mut assigned = self.assigned.iter();
        assigned.any(|(of, other, literal)| {
            *other == name
                && self.kind(*of) == self.kind(made.kind)
                && literal.is_none_or(|it| it == (made.module, made.node))
        })
    }

    /// Notes that something assigns a field of `object`.
    fn note_assignment(&mut self, object: Option<&Expression<'a>>, kind: usize, name: usize) {
        self.changed.insert((kind, name));
        if kind < self.context.candidates.len() {
            return;
        }
        let variable = object.and_then(|it| match it {
            Expression::Identifier(id) => self.symbol(id),
            _ => None,
        });
        let literal = variable.and_then(|it| self.literal_in.get(&it).copied());
        self.assigned.insert((kind, name, literal));
    }

    /// Whether the type that `JSON.parse` is declared to return has this property, and nothing else
    /// gives it to an object of the kind. As a text has no `undefined`, an object has the property
    /// if that isn't what is in the field.
    fn is_declared(&self, kind: usize, name: &str) -> bool {
        let is_kind = |of: &usize| self.kind(*of) == kind;
        let Some(name) = self.literals.by_name.get(name) else {
            return false;
        };
        let mut objects = self.objects.iter().filter(|it| is_kind(&it.kind));
        let mut changed = self.changed.iter();
        self.parsed.iter().any(is_kind)
            && !self.firsts.iter().any(is_kind)
            && self.names(kind).is_some_and(|names| names.contains(name))
            && objects.all(|it| self.given(it).is_some() && !it.names.contains(name))
            && !changed.any(|(of, other)| other == name && is_kind(of))
    }

    /// The order that a literal which makes an object of a kind gives it properties in, if that is
    /// known. `path` has the kinds that this is asked for.
    fn sequence(&self, kind: usize, given: &[Given], path: &mut Vec<usize>) -> Option<Vec<usize>> {
        let mut sequence: Vec<usize> = Vec::new();
        for part in given {
            let names = match part {
                Given::Property(name) => vec![*name],
                // It has every property that comes before others.
                Given::Spread(from) if self.kind(*from) == kind => break,
                Given::Spread(from) => self.order(self.kind(*from), path)?,
            };
            for name in names {
                if !sequence.contains(&name) {
                    sequence.push(name);
                }
            }
        }
        Some(sequence)
    }

    /// The names of the properties that a literal gives, in their order, if it gives all of them
    /// for sure and nothing else gives the object others first.
    fn given(&self, made: &Made) -> Option<Vec<usize>> {
        let sequence = self.sequence(usize::MAX, &made.order, &mut Vec::new())?;
        (made.is_certain && sequence.len() == made.names.len()).then_some(sequence)
    }

    /// The order that the properties of all objects of a kind are in, if there is one.
    fn order(&self, kind: usize, path: &mut Vec<usize>) -> Option<Vec<usize>> {
        if self.form(kind) == Form::Class {
            let slots = self.spread_slots(kind)?.into_iter();
            return Some(slots.map(|(name, _)| name).collect());
        }
        let mut open = self.names(kind)?;
        if path.contains(&kind) || self.unordered.iter().any(|(of, _)| self.kind(*of) == kind) {
            return None;
        }
        path.push(kind);
        let mut sequences: Vec<Vec<usize>> = Vec::new();
        for (_, given) in self.orders.iter().filter(|(of, _)| self.kind(*of) == kind) {
            sequences.push(self.sequence(kind, given, path)?);
        }
        path.pop();
        // Two could be added in any order.
        let mut added = self.added.iter().filter(|(of, _)| self.kind(*of) == kind);
        let last = added.next().map(|it| it.1);
        let is_last = |name| {
            let mut all = sequences.iter();
            all.all(|it| !it.contains(&name) || it.last() == Some(&name))
        };
        if added.any(|it| Some(it.1) != last) || !last.is_none_or(is_last) {
            return None;
        }
        open.retain(|name| Some(*name) != last);
        let mut order = Vec::new();
        while !open.is_empty() {
            // The first that no literal has after another one that is left.
            let next = open.iter().position(|name| {
                let mut all = sequences.iter();
                all.all(|it| {
                    !it.contains(name) || it.iter().find(|it| open.contains(it)) == Some(name)
                })
            })?;
            order.push(open.remove(next));
        }
        order.extend(last);
        Some(order)
    }

    /// The kind of list or object that a call of `JSON.stringify` writes, or `None` inside if that
    /// isn't known yet.
    fn stringified<'e>(
        &self,
        it: &'e CallExpression<'a>,
    ) -> Option<(Option<usize>, &'e Expression<'a>)> {
        let (value, _) = json_stringify(it)?;
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let Expression::Identifier(json) = &member.object else {
            return None;
        };
        if self.symbol(json).is_some() || self.context.changes.json {
            return None;
        }
        let ty = self.ty(value);
        let is_known = matches!(
            ty.only().map(|kind| self.form(kind)),
            Some(Form::Class | Form::List | Form::Object | Form::Record)
        );
        let is_known = is_known && ty.class.is_none_or(|it| !self.is_opened(it));
        (is_known || ty == Ty::default()).then_some((ty.class, value))
    }

    /// The kind of list or object that a call of `structuredClone` copies, or `None` inside if that
    /// isn't known yet.
    fn cloned<'e>(
        &self,
        it: &'e CallExpression<'a>,
    ) -> Option<(Option<usize>, &'e Expression<'a>)> {
        let (id, value) = structured_clone(it)?;
        if self.symbol(id).is_some() || self.context.changes.globals {
            return None;
        }
        let ty = self.ty(value);
        let is_known = ty.only().is_some_and(|kind| {
            matches!(
                self.form(kind),
                Form::List | Form::Object | Form::Record | Form::Map | Form::Set
            ) && !self.is_opened(kind)
        });
        (is_known || ty == Ty::default()).then_some((ty.class, value))
    }

    /// Whether a call prints its arguments, and only that.
    fn is_print(&self, it: &CallExpression<'a>) -> bool {
        print_console(it)
            .is_some_and(|console| self.symbol(console).is_none() && !self.context.changes.console)
    }

    /// Has lists that are always empty be of Numbers, as any type will do.
    fn fill_empty(&mut self) -> bool {
        let first = self.context.candidates.len();
        for literal in first..self.dropped.len() {
            let kind = self.kind(literal);
            for slot in self.item_slots(kind) {
                if self.slot(slot) == Ty::default() {
                    self.join(slot, Ty::NUMBER);
                }
            }
        }
        if !self.has_changed && !self.has_widened && self.fills_functions {
            self.fill_functions();
            self.fill_promises();
        }
        self.has_changed || self.has_widened
    }

    /// The number that stands for a class or kind of literal.
    fn kind(&self, class: usize) -> usize {
        let Some(mut list) = class.checked_sub(self.context.candidates.len()) else {
            return class;
        };
        let mut kinds = self.kinds.borrow_mut();
        while kinds[list] != list {
            // Programs can have tens of thousands of lists of one kind, so the way gets shorter.
            kinds[list] = kinds[kinds[list]];
            list = kinds[list];
        }
        list + self.context.candidates.len()
    }

    fn canonical(&self, ty: Ty) -> Ty {
        Ty {
            class: ty.class.map(|class| self.kind(class)),
            makes: ty.makes.map(|class| self.kind(class)),
            ..ty
        }
    }

    /// Whether what has the type `value` stays an instance where only what has type `holds` is.
    fn fits(&self, value: Ty, holds: Ty) -> bool {
        let root = |class| self.context.families.root(class);
        value.class.map(root) == self.kept(holds).map(root)
    }

    /// The type of what is of one of two types. Lists are of the same kind then, and objects.
    /// Of two classes in a family it is the closest that they both extend.
    fn either(&self, a: Ty, b: Ty) -> Ty {
        let (a, b) = (self.canonical(a), self.canonical(b));
        if let (Some(one), Some(other)) = (a.makes, b.makes)
            && one != other
        {
            let makes = self.context.families.shared(one, other);
            return self.either(Ty { makes, ..a }, Ty { makes, ..b });
        }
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
        if let (Some(one), Some(other)) = (a.class, b.class)
            && one != other
            && one.max(other) < count
        {
            self.met.borrow_mut().push((one, other));
        }
        if let (Some(from), Some(to)) = (a.class, b.class)
            && from != to
            && from >= count
            && to >= count
            && self.form(from) == self.form(to)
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
            let mut counts = self.counts.borrow_mut();
            counts[to - count] = counts[to - count].max(counts[from - count]);
            let mut uses_this = self.uses_this.borrow_mut();
            uses_this[to - count] |= uses_this[from - count];
            let mut counting = self.counts_arguments.borrow_mut();
            counting[to - count] |= counting[from - count];
            let mut plain = self.plain.borrow_mut();
            plain[to - count] |= plain[from - count];
            self.kinds.borrow_mut()[from - count] = to - count;
            self.has_merged.set(true);
            self.known.borrow_mut().clear();
            return self.canonical(a).join(b);
        }
        if let (Some(a), Some(b)) = (a.class, b.class) {
            match (self.form(a), self.form(b)) {
                (Form::List, Form::Tuple) | (Form::Object, Form::Record) => {
                    self.clashes.borrow_mut().push((a, b));
                }
                (Form::Tuple, Form::List) | (Form::Record, Form::Object) => {
                    self.clashes.borrow_mut().push((b, a));
                }
                _ => {}
            }
        }
        a.join(b)
    }

    fn form(&self, kind: usize) -> Form {
        let literal = kind.checked_sub(self.context.candidates.len());
        literal.map_or(Form::Class, |literal| self.literals.forms[literal])
    }

    /// What holds the elements, keys and values of a kind of list or collection.
    fn item_slots(&self, kind: usize) -> Vec<Slot> {
        match self.form(kind) {
            Form::Class | Form::Object | Form::Tuple | Form::Function | Form::Promise => Vec::new(),
            Form::List => vec![Slot::Element(kind)],
            Form::Map | Form::Record => vec![Slot::Key(kind), Slot::Element(kind)],
            Form::Set => vec![Slot::Key(kind)],
        }
    }

    /// The names of the properties of a kind of object.
    fn names(&self, kind: usize) -> Option<Vec<usize>> {
        let literal = kind.checked_sub(self.context.candidates.len())?;
        self.records.borrow()[literal].clone()
    }

    /// Has the slots use the numbers that stand for kinds, after some became the same.
    fn merge_slots(&mut self) {
        for (old, ty) in std::mem::take(&mut self.slots) {
            let slot = match old {
                Slot::Element(list) => Slot::Element(self.kind(list)),
                Slot::Key(kind) => Slot::Key(self.kind(kind)),
                Slot::Field(class, field) => Slot::Field(self.kind(class), field),
                Slot::Lacks(kind, name) => Slot::Lacks(self.kind(kind), name),
                Slot::Called(kind) => Slot::Called(self.kind(kind)),
                slot => slot,
            };
            // Most stay as they are, and what reads them doesn't have to be gone through again.
            if slot == old && !self.slots.contains_key(&slot) && self.canonical(ty) == ty {
                self.slots.insert(slot, ty);
                continue;
            }
            self.units.get_mut().note_change(old);
            self.widen_lacking(slot, ty);
        }
    }

    fn pass(&mut self) {
        for &module in self.modules {
            self.module = module;
            self.walk_program(self.here().program);
        }
        let mut index = 0;
        while let Some(&class) = self.used.get(index) {
            index += 1;
            let candidate = &self.context.candidates[class];
            let root = self.context.families.root(class);
            self.module = candidate.module;
            self.this = Some(class);
            self.keep(class);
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
                self.constructor = Some(class);
                self.run(class, constructor);
                self.constructor = None;
            }
        }
        self.call_json_methods();
        let mut index = 0;
        while let Some(&(class, method)) = self.called.get(index) {
            index += 1;
            self.module = self.context.candidates[class].module;
            self.walk_unit(method.node_id.get(), |walker| walker.run(class, method));
        }
        self.expose();
        self.walk_foreign();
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
        let known = direct
            .filter(|it| self.this.is_some() || !it.needs_object)
            .filter(|it| !it.is_value());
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
        let was_async = std::mem::replace(&mut self.is_async_generator, function.r#async);
        if known.is_some_and(|it| it.can_complete) {
            self.join(Slot::Result(place), Ty::UNDEFINED);
        }
        if known.is_none() && function.generator {
            self.join(Slot::Yield(place), Ty::OTHER);
        }
        if known.is_some_and(Direct::is_generator) {
            self.join(Slot::Result(place), Ty::OTHER);
            // What it returns is for whatever goes through the generator.
            self.is_guarded = true;
        }
        self.visit_formal_parameters(&function.params);
        if let Some(body) = &function.body {
            self.visit_function_body(body);
        }
        self.function = outer;
        self.results = results;
        self.is_async_generator = was_async;
        self.is_guarded = was_guarded;
    }

    /// Adds the structs to `all`, and what each module has of them to `found`.
    fn finish(mut self, all: &mut Vec<Struct>, found: &mut [(Structs, FieldValues<'a>)]) {
        let foreign = self.foreign();
        for (variable, _) in &foreign {
            let slot = Slot::Variable(*variable);
            self.slots.insert(slot, self.slot(slot));
        }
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
        let has_promises = self.has_promises();
        let small = self.small(&roots);
        for &class in roots.iter().chain(&self.evaluated) {
            let id = StructId(all.len() + ids.len(), small.contains(&class));
            ids.insert(class, id);
        }
        let has_primitives = self.slots.values().any(|ty| ty.is_nullable_primitive())
            || self.types.values().any(|ty| ty.is_nullable_primitive());
        if has_primitives {
            ids.insert(NONE, StructId(all.len() + ids.len(), false));
        }
        let (called, itselves) = self.called_fields(&roots);
        for (module, symbol, literal) in itselves {
            found[module].0.itselves.insert(symbol, literal);
        }
        // One that is never constructed has no instances.
        let instance = |ty: Ty| {
            Some(InstanceType {
                of: *ids.get(&families.root(ty.only()?))?,
                is_nullable: ty.undefined || ty.null,
            })
        };
        let (count, literals) = (self.context.candidates.len(), self.literals);
        let kept = |ty: Ty| {
            let union = || literals.union(ty, count);
            let mixed = || Some(Type::Mixed(*ids.get(&families.root(union()?))?));
            instance(ty).map(Type::Instance).or_else(mixed)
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
                let Some(node) = candidate.node() else {
                    continue;
                };
                structs.by_class.insert(node, (ids[&root], number(class)));
                structs.classes.insert(candidate.symbol);
                for field in &candidate.fields {
                    if let (Key::Private(id), Some(slot)) =
                        (field.key, families.slot(root, field.key))
                    {
                        let id = id - self.context.modules[candidate.module].first_private;
                        let name = families.private_field(root, slot);
                        structs.private_fields.insert(id, name);
                    }
                }
            }
            all.push(self.class_struct(root, kept));
            if let Some(it) = all.last_mut() {
                it.is_small = small.contains(&root);
                for called in called.iter().filter(|it| it.of == root) {
                    it.fields[called.field].place = Place::Called;
                }
            }
            if self.opened.contains(&root) {
                for (class, function) in self.public_methods(root) {
                    let module = self.context.candidates[class].module;
                    found[module].0.exposed.insert(function.node_id.get());
                }
            }
        }
        for &(module, node, class) in &self.made {
            found[module].0.made.insert(node, number(class));
        }
        for &(module, node, class) in &self.super_calls {
            let of = (ids[&families.root(class)], number(class));
            found[module].0.super_calls.insert(node, of);
        }
        for &(module, node, right) in &self.boxes.tests {
            let root = families.root(right);
            // Nothing is one if nothing makes instances.
            let test = ids.get(&root).map(|of| {
                let is_family = families.members(root).len() > 1;
                let classes = || families.below(right).map(number).collect();
                InstanceTest::Boxed(*of, is_family.then(classes))
            });
            let test = test.unwrap_or(InstanceTest::Never);
            found[module].0.tests.insert(node, test);
        }
        for &(module, node) in &self.boxes.nodes {
            found[module].0.types.boxed.insert(node);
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
            } else if left.is_none()
                && self.is_opened(right)
                && let Some(of) = ids.get(&families.root(right))
            {
                let is_family = families.members(families.root(right)).len() > 1;
                let classes = || families.below(right).map(number).collect();
                InstanceTest::Faced(*of, is_family.then(classes))
            } else {
                InstanceTest::Never
            };
            found[module].0.tests.insert(node, test);
        }
        for &(module, node, left, kind) in &self.object_tests {
            let left = self.canonical(left);
            let test = match (kind, kind.and_then(|it| ids.get(&it))) {
                (Some(kind), Some(of)) => match self.kept(left) {
                    Some(left) if left == kind => InstanceTest::Always,
                    None if self.is_opened(kind) => InstanceTest::Faced(*of, None),
                    _ => InstanceTest::Never,
                },
                _ => InstanceTest::Never,
            };
            found[module].0.tests.insert(node, test);
        }
        for &(module, node, it) in &self.claims {
            if self.unneeded.contains(&(module, node)) {
                continue;
            }
            if let Some(&of) = ids.get(&families.root(it.class)) {
                let claim = self.claim(it, of, number);
                let ty = InstanceType {
                    of,
                    is_nullable: it.ty().undefined,
                };
                found[module].0.types.claimed.insert(node, (claim, ty));
            }
        }
        for &(module, node, class) in &self.early {
            if let Some(of) = ids.get(&families.root(class)) {
                found[module].0.early.insert(node, (*of, number(class)));
            }
        }
        for &(module, node, is_one) in &self.kept_tests {
            let test = if is_one {
                InstanceTest::Always
            } else {
                InstanceTest::Never
            };
            found[module].0.tests.insert(node, test);
        }
        for (module, node, name) in &self.kept {
            found[*module].0.kept.insert(*node, name.clone());
        }
        for &(module, node, class) in &self.class_values {
            let Some(of) = ids.get(&families.root(class)) else {
                continue;
            };
            let values = &mut found[module].0.class_values;
            values.insert(node, (*of, number(class)));
        }
        let values = self.class_values.iter().map(|(_, _, class)| *class);
        for class in values.chain(self.handed_out.iter().copied()) {
            let constructor = families.constructor(&self.context.candidates, class);
            if let Some((owner, function)) = constructor {
                let (home, function) = self.place(owner, function);
                found[home].0.exposed.insert(function);
            }
        }
        for (module, node, names) in self.split_names() {
            let splits = &mut found[module].0.splits;
            splits.entry(node).or_default().push(names);
        }
        for (module, node, names) in std::mem::take(&mut self.assigns) {
            found[module].0.assigns.insert(node, names);
        }
        for &(module, node, class) in &self.class_names {
            let name = |it: usize| (number(it), self.context.candidates[it].name());
            let names = families.below(class).map(name).collect();
            found[module].0.class_names.insert(node, names);
        }
        for (module, node, classes) in &self.names_in {
            // An instance doesn't say which class it is of if there is only one.
            let is_only = |class: &usize| families.members(families.root(*class)).len() == 1;
            let test = if classes.is_empty() {
                InstanceTest::Never
            } else if classes.iter().all(is_only) {
                InstanceTest::Always
            } else {
                InstanceTest::Classes(classes.iter().copied().map(number).collect())
            };
            found[*module].0.tests.insert(*node, test);
        }
        for &(module, node, kind, name) in &self.searched {
            let name = name.to_owned();
            let test = if self.parsed.iter().any(|it| self.kind(*it) == kind) {
                InstanceTest::Defined(name)
            } else {
                InstanceTest::Property(name)
            };
            found[module].0.tests.insert(node, test);
        }
        for (module, node, root, others) in &self.others {
            let others = match others {
                Lacking::Field(field) => Others::Field(ids[root], *field),
                _ => Others::Undefined,
            };
            found[*module].0.others.insert(*node, others);
        }
        for (module, node, targets) in std::mem::take(&mut self.dispatches) {
            let targets = targets.into_iter().map(|(classes, function)| {
                let classes = classes.into_iter().map(number).collect();
                (classes, function)
            });
            found[module].0.dispatches.insert(node, targets.collect());
        }
        let only = self.only_functions();
        let mut waiting = Vec::new();
        for &kind in &self.evaluated {
            let mut it = self.literal_struct(kind, kept);
            it.is_small = small.contains(&kind);
            if let Some(called) = called.iter().find(|it| it.kind == kind) {
                it.called = Some(called.passed);
                let function = self.direct((it.module, called.function));
                if function.is_some_and(Direct::is_async) {
                    // What waits for something holds the object.
                    waiting.push(called.of);
                }
                let name = self.field_name(called.of, called.field);
                let name = name.map_or_else(
                    || families.private_field(called.of, called.field),
                    str::to_owned,
                );
                let candidate = self.context.candidates.get(called.of);
                it.name = match candidate.map(Candidate::name) {
                    Some(class) => format!("{class}_{name}"),
                    None => format!("object_{name}"),
                };
            }
            for called in called.iter().filter(|it| it.of == kind) {
                if let Some(literal) = called.holder {
                    it.has_captures = true;
                    let holders = &mut found[it.module].0.holders;
                    holders.entry(literal).or_default().push(called.function);
                }
                let names = self.names(kind).unwrap_or_default();
                if let Some(field) = names.iter().position(|it| *it == called.field) {
                    it.fields[field].place = Place::Called;
                }
            }
            it.is_foreign = foreign.iter().any(|it| it.1 == kind);
            if let Some(&place) = only.get(&kind)
                && it.called.is_none()
                && !it.is_foreign
                && !it.is_opened
                && place.0 == it.module
                && (self.direct(place)).is_some_and(|it| !it.is_coroutine() && !it.gives_promise())
            {
                it.only = Some(place.1);
                it.has_captures = true;
                let holders = &mut found[it.module].0.holders;
                holders.entry(place.1).or_default().push(place.1);
            }
            // Any module can catch an instance.
            it.is_shared |= it.boxing.is_some() && self.context.modules.len() > 1;
            all.push(it);
        }
        for of in waiting {
            all[ids[&of].0].is_captured = true;
        }
        if has_primitives {
            all.push(Struct::primitives());
        }
        for &class in self.by_symbol.values() {
            if !ids.contains_key(&families.root(class)) {
                let candidate = &self.context.candidates[class];
                let Some(node) = candidate.node() else {
                    continue;
                };
                let structs = &mut found[candidate.module].0;
                structs.unused.insert(node, candidate.symbol);
            }
        }
        let use_in = |module: usize, of: StructId, all: &mut Vec<Struct>| {
            let it = &mut all[of.0];
            it.is_shared |= it.module != module;
        };
        if let Some(module) = self.modules.first() {
            found[*module].0.texts.literals = self.texts.take();
        }
        let is_text = |slot: &Slot| self.is_text(*slot);
        for slot in self.slots.keys().filter(|slot| is_text(slot)) {
            match slot {
                Slot::Variable((module, symbol)) => {
                    found[*module].0.texts.variables.insert(*symbol);
                }
                Slot::Result((module, function)) => {
                    found[*module].0.texts.results.insert(*function);
                }
                Slot::Yield(_)
                | Slot::Field(..)
                | Slot::Element(_)
                | Slot::Key(_)
                | Slot::Lacks(..)
                | Slot::Called(_) => {}
            }
        }
        for (slot, ty) in &self.slots {
            let Some((ty, of)) = kept(*ty).and_then(|ty| Some((ty, ty.structure()?))) else {
                continue;
            };
            match slot {
                Slot::Variable((module, symbol)) => {
                    use_in(*module, of, all);
                    let context = &self.context.modules[*module];
                    all[of.0].is_captured |= (context.is_shared)(*symbol)
                        || has_promises && (context.is_waiting)(*symbol);
                    found[*module].0.variables.insert(*symbol, ty);
                }
                Slot::Result((module, function)) => {
                    use_in(*module, of, all);
                    found[*module].0.returns.insert(*function, ty);
                }
                Slot::Yield((module, function)) => {
                    use_in(*module, of, all);
                    // Loops in other modules name it, though nothing there may keep it.
                    all[of.0].is_shared |= self.context.modules.len() > 1;
                    found[*module].0.yields.insert(*function, ty);
                }
                Slot::Field(..)
                | Slot::Element(_)
                | Slot::Key(_)
                | Slot::Lacks(..)
                | Slot::Called(_) => {}
            }
        }
        for ((module, node), ty) in std::mem::take(&mut self.types) {
            if self.faced.contains(&(module, node)) {
                if let Some(ty) = kept(ty) {
                    if let Some(of) = ty.structure() {
                        use_in(module, of, all);
                    }
                    found[module].0.faced.insert(node, ty);
                }
            } else if let Some(ty) = instance(ty) {
                use_in(module, ty.of, all);
                found[module].0.types.insert(node, ty);
            } else if let Some(ty) = kept(ty) {
                if let Some(of) = ty.structure() {
                    use_in(module, of, all);
                }
                found[module].0.mixed.insert(node, ty);
            } else {
                let ty = Some(ty.item_type())
                    .filter(|ty| !ty.is_optional() && !matches!(ty, Type::BigInt(_)));
                found[module].0.mixed.insert(node, ty.unwrap_or(Type::Any));
            }
        }
        // A call names the types of the arguments that it leaves out too.
        for (module, here) in self.context.modules.iter().enumerate() {
            for &place in here.imported_calls.values() {
                let parameters = self.direct(place).map_or(&[][..], Direct::parameters);
                for symbol in parameters {
                    let ty = self.slots.get(&Slot::Variable((place.0, *symbol)));
                    if let Some(of) = ty.and_then(|ty| kept(*ty)?.structure()) {
                        use_in(module, of, all);
                    }
                }
            }
        }
        for &(module, call, function) in &self.calls {
            found[module].0.calls.push((call, function));
        }
        for place in std::mem::take(&mut self.parses) {
            let (first, declared) = &self.literals.declared[&place];
            let mut parsed = Parsed::default();
            for part in declared.parts() {
                let kind = self.part_kind(*first, part);
                if let DeclaredShape::Object(number, properties) = &part.shape
                    && let Some(kind) = kind
                {
                    let names = properties.iter().map(|(name, _)| *name);
                    let names =
                        names.filter(|name| self.is_doubted(kind, self.literals.by_name[name]));
                    let doubted = names.map(|name| (*number, name.to_owned()));
                    parsed.doubted.extend(doubted);
                }
                if let DeclaredShape::Same(number) = part.shape {
                    parsed.shared.push(number);
                }
                if part.number().is_some() {
                    let id = kind.and_then(|kind| ids.get(&kind).copied());
                    parsed.structs.push(id);
                }
            }
            if parsed.structs.first().is_some_and(Option::is_some) {
                found[place.0].0.parsed.insert(place.1, parsed);
            }
        }
        for &(module, node) in &self.characters {
            found[module].0.characters.insert(node);
        }
        for &(module, function) in &self.functions {
            found[module].0.functions.insert(function);
        }
        for &(module, function) in &self.uncalled {
            found[module].0.uncalled.insert(function);
        }
        self.finish_settling(&ids, found);
        self.finish_promises(&ids, found);
        self.finish_settlers(&ids, found);
        self.finish_derived(&ids, all, found);
        for &((module, function), of) in &self.receivers {
            let of = ids[&self.kind(of)];
            found[module].0.receivers.insert(function, of);
            all[of.0].is_shared |= all[of.0].module != module;
            let context = &self.context.modules[module];
            all[of.0].is_captured |=
                (context.shares_this)(function) || has_promises && (context.waits)(function);
        }
        for &(module, class, field, value) in &self.values {
            let index = self
                .names(class)
                .and_then(|names| names.iter().position(|name| *name == field));
            let value = (ids[&class], index.unwrap_or(field), value);
            found[module].1.push(value);
        }
        for &(module, list, value) in &self.elements {
            if let Some(list) = ids.get(&self.kind(list)) {
                found[module].1.push((*list, 0, value));
            }
        }
    }

    /// The struct for a class and all that extend it. `instance` gives the types of instances.
    fn class_struct(&self, root: usize, instance: impl Fn(Ty) -> Option<Type>) -> Struct {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        let fields = families.fields(root).iter().enumerate();
        let fields = fields.map(|(index, (key, _))| {
            let ty = self.slots.get(&Slot::Field(root, index)).copied();
            Field {
                name: match key {
                    Key::Public(name) => (*name).to_owned(),
                    Key::Bound(name) => bound_field(name),
                    Key::Kept => kept::FIELD.to_owned(),
                    _ => families.private_field(root, index),
                },
                ty: ty.and_then(&instance).unwrap_or(Type::Unknown),
                is_link: false,
                is_tag: self.is_text(Slot::Field(root, index)),
                is_fixed: false,
                is_lasting: false,
                is_nested: false,
                range: None,
                kept: None,
                declared: self
                    .declared_field(root, *key)
                    .and_then(|(_, name)| declared_primitive(name))
                    // The program could be known to give it something else too.
                    .filter(|it| ty.and_then(Ty::primitive) == Some(*it)),
                place: if matches!(key, Key::Bound(_)) {
                    Place::Bound
                } else {
                    Place::Struct
                },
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
                native: candidate.native,
                is_emitter: candidate.is_emitter,
                is_kept: candidate.keeps.is_some(),
                is_used: self.used.contains(&class),
                is_constructed: self.constructed.contains(&class),
                is_value: self.handed_out.contains(&class)
                    || self.class_values.iter().any(|(_, _, it)| *it == class),
                properties: self.properties(class),
                shown: if self.is_opened(class) {
                    self.shown(class).unwrap_or_default()
                } else {
                    Vec::new()
                },
                replaceable: self.replaceable(class),
                is_checked: candidate.is_checked,
                constructor: candidate.constructor.map(|it| it.node_id.get()),
                runs: runs.map(|(owner, function)| self.place(owner, function)),
                methods: methods.map(|(_, method)| method.node_id.get()).collect(),
                has_initializers: candidate.initializers().next().is_some(),
                resets: candidate
                    .resets()
                    .filter_map(|key| families.slot(root, key))
                    .collect(),
                frames: candidate.frames().collect(),
                node: candidate.node(),
            }
        });
        let module = candidates[root].module;
        let mut all = members.iter().map(|class| &candidates[*class]);
        Struct {
            // That of the first one, if they have none in common.
            name: members
                .first()
                .map_or_else(String::new, |it| candidates[*it].name()),
            module,
            is_shared: all.clone().any(|it| it.module != module),
            is_small: false,
            classes: classes.collect(),
            form: Form::Class,
            fields: fields.collect(),
            shapes: Vec::new(),
            variants: Vec::new(),
            is_cyclic: false,
            is_written: self.written.contains(&root),
            json_call: self
                .json_calls
                .get(&root)
                .map(|it| (*it, self.may_omit(root))),
            is_shown: self.shown.contains(&root),
            is_cloned: false,
            only: None,
            called: None,
            has_captures: false,
            is_searched: false,
            boxing: self.boxable.contains(&root).then(|| Boxing {
                is_fixed: self.is_fixed(root),
            }),
            given: Vec::new(),
            turned: Vec::new(),
            by_name: None,
            late: None,
            is_opened: self.opened.contains(&root),
            is_foreign: false,
            settles: false,
            counts_arguments: false,
            is_adopting: false,
            first_names: Vec::new(),
            is_numbered: false,
            reassigned: self
                .reassigned
                .iter()
                .filter(|it| it.0 == root)
                .map(|it| it.1)
                .collect(),
            is_captured: all.any(|it| {
                let context = &self.context.modules[it.module];
                it.frames().any(|it| {
                    (context.shares_this)(it) || self.has_promises() && (context.waits)(it)
                })
            }),
        }
    }

    /// The struct for a kind of literal.
    fn literal_struct(&self, kind: usize, instance: impl Fn(Ty) -> Option<Type>) -> Struct {
        let form = self.form(kind);
        let field = |name: &str, slot: Slot, other: Type| Field {
            name: name.to_owned(),
            ty: instance(self.slot(slot)).unwrap_or(other),
            is_link: false,
            is_tag: self.is_text(slot),
            is_fixed: match slot {
                Slot::Field(_, name) => !self.changed.contains(&(kind, name)),
                Slot::Element(_) if form == Form::List => !self.changed.contains(&(kind, ELEMENTS)),
                _ => false,
            },
            is_lasting: false,
            is_nested: false,
            range: None,
            kept: None,
            declared: None,
            place: Place::Struct,
        };
        let names = self.names(kind);
        let reassigned = |(index, name): (usize, &usize)| {
            let mut all = self.reassigned.iter();
            all.any(|(of, other)| other == name && self.kind(*of) == kind)
                .then_some(index)
        };
        let late = self.late_property(kind);
        let late = late.and_then(|it| names.iter().flatten().position(|name| *name == it));
        let fields: Vec<Field> = if let Some(names) = &names {
            let property = |&name: &usize| {
                let slot = Slot::Field(kind, name);
                field(&self.literals.field_name(name), slot, Type::Unknown)
            };
            names.iter().map(property).collect()
        } else if form == Form::Promise {
            vec![field("", Slot::Field(kind, 0), Type::Unknown)]
        } else if form == Form::Function {
            let slots = self.function_slots(kind);
            slots.map(|slot| field("", slot, Type::Unknown)).collect()
        } else {
            let slots = self.item_slots(kind).into_iter();
            let item = |slot| {
                let name = match (slot, form) {
                    (Slot::Key(_), Form::Map | Form::Record) => "keys",
                    (_, Form::Map | Form::Record) => "values",
                    _ => "elements",
                };
                field(name, slot, self.slot(slot).item_type())
            };
            slots.map(item).collect()
        };
        Struct {
            name: format!("{form:?}"),
            module: self.literals.modules[kind - self.context.candidates.len()],
            is_shared: false,
            is_small: false,
            classes: Vec::new(),
            form,
            shapes: self.shapes(kind, &fields),
            variants: Vec::new(),
            fields,
            is_cyclic: false,
            is_captured: false,
            is_written: self.written.contains(&kind),
            json_call: None,
            is_shown: self.shown.contains(&kind),
            is_cloned: self.cloned.contains(&kind),
            only: None,
            called: None,
            has_captures: false,
            boxing: None,
            is_searched: self.searched.iter().any(|(_, _, of, _)| *of == kind),
            given: Vec::new(),
            late,
            is_opened: self.is_opened(kind),
            is_foreign: false,
            settles: form == Form::Function && self.settles(kind),
            counts_arguments: form == Form::Function && self.counts_arguments(kind),
            is_adopting: self.is_adopting(kind),
            reassigned: names
                .iter()
                .flatten()
                .enumerate()
                .filter_map(reassigned)
                .collect(),
            first_names: self.first_names(kind),
            is_numbered: self.is_numbered(kind),
            turned: self.turned_names(kind),
            by_name: self.is_looked_up(kind).then(|| {
                let ty = self.slot(Slot::Element(kind));
                instance(ty).unwrap_or_else(|| ty.item_type())
            }),
        }
    }

    /// Whether a slot only ever holds texts that are literals in the program, or `undefined`.
    fn is_text(&self, slot: Slot) -> bool {
        self.slot(slot).is_text() && !self.doubtful.contains(&slot)
    }

    /// What the literals of a kind of object give it, if nothing else makes such objects.
    fn shapes(&self, kind: usize, fields: &[Field]) -> Vec<Shape> {
        let is_kind = |of: &usize| self.kind(*of) == kind;
        if self.form(kind) != Form::Object || self.parsed.iter().chain(&self.firsts).any(is_kind) {
            return Vec::new();
        }
        let number = |name: usize| {
            let name = self.literals.field_name(name);
            fields.iter().position(|field| field.name == name)
        };
        let mut shapes: Vec<Shape> = Vec::new();
        for made in self.objects.iter().filter(|it| is_kind(&it.kind)) {
            // A callback can be gone through several times.
            if shapes
                .iter()
                .any(|it| it.module == made.module && it.node == made.node)
            {
                continue;
            }
            let names = self.given(made);
            let names = names.as_ref().unwrap_or(&made.names).iter();
            let texts = made.texts.iter();
            let texts = texts.filter_map(|(name, text)| Some((number(*name)?, text.clone())));
            shapes.push(Shape {
                module: made.module,
                node: made.node,
                fields: names.filter_map(|name| number(*name)).collect(),
                texts: texts.collect(),
            });
        }
        shapes
    }

    fn drop_class(&mut self, class: Option<usize>) {
        let Some(class) = class.map(|class| self.kind(class)) else {
            return;
        };
        self.known.borrow_mut().clear();
        let count = self.context.candidates.len();
        self.trace_drop(class);
        if class < count {
            let root = self.context.families.root(class);
            for &class in self.context.families.members(root) {
                self.has_dropped |= !self.dropped[class];
                self.dropped[class] = true;
            }
            self.dropped[root] = true;
            return;
        }
        let is_mixed = |slot: &Slot| {
            let item = self.slot(*slot);
            item.is_mixed || item.class.is_some() && item.has_others()
        };
        if self.item_slots(class).iter().any(is_mixed) {
            // It can hold any values once the instances among them are objects.
            self.mixed.push(class);
        } else {
            self.drop_literal(class);
        }
    }

    fn module_id(&self) -> &usize { &self.module }
    fn show_literal(&self, node: NodeId, literal: usize) {
        let context = self.context.modules.last().unwrap();
        struct Find(NodeId, oxc_span::Span);
        impl<'a> Visit<'a> for Find {
            fn enter_node(&mut self, kind: oxc_ast::AstKind<'a>) {
                if kind.node_id() == self.0 { self.1 = oxc_span::GetSpan::span(&kind); }
            }
        }
        let mut find = Find(node, Span::default());
        find.visit_program(context.program);
        let source = context.program.source_text;
        let text: String = source[find.1.start as usize..find.1.end as usize].chars().take(60).collect();
        let line = source[..find.1.start as usize].matches('\n').count() + 1;
        let index = literal + self.context.candidates.len();
        let kind = self.kind(index);
        eprintln!("  R{line:03} {} kind {kind} {:?} open {} result {:?} {}", if self.dropped[index] {"DROPPED"} else {"ok"}, self.form(index), self.is_opened(kind), self.slot(Slot::Element(kind)), text.split_whitespace().collect::<Vec<_>>().join(" "));
    }

    fn trace_drop(&self, class: usize) {
        let count = self.context.candidates.len();
        if std::env::var_os("TRX_DROP").is_none() || class < count {
            return;
        }
        for literal in count..self.dropped.len() {
            if self.kind(literal) != class { continue; }
            let Some(((module, node), _)) = self.literals.by_node.iter().find(|(_, it)| **it + count == literal) else { eprintln!("  part {literal}"); continue };
            let context = &self.context.modules[*module];
            struct Find(NodeId, oxc_span::Span);
            impl<'a> Visit<'a> for Find {
                fn enter_node(&mut self, kind: oxc_ast::AstKind<'a>) {
                    if kind.node_id() == self.0 { self.1 = oxc_span::GetSpan::span(&kind); }
                }
            }
            let mut find = Find(*node, Span::default());
            find.visit_program(context.program);
            let span = find.1;
            let source = context.program.source_text;
            let line = source[..span.start as usize].matches('\n').count() + 1;
            let text: String = source[span.start as usize..span.end as usize].chars().take(60).collect();
            eprintln!("LITERAL m{module}:{line} {:?} {}", self.form(literal), text.split_whitespace().collect::<Vec<_>>().join(" "));
        }
        let trace = std::backtrace::Backtrace::force_capture().to_string();
        let mut lines = trace.lines().filter(|it| it.contains("structs.rs:") || it.contains("structs/")).map(|it| it.trim().rsplit("src/").next().unwrap_or("").to_owned());
        let from: Vec<_> = lines.by_ref().skip(1).take(14).collect();
        eprintln!("  BY m{} {}", self.module, from.join(" < "));
    }

    fn drop_literal(&mut self, kind: usize) {
        self.trace_drop(kind);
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
        let ty = self.ty(expression);
        let is_nullish = ty.null || ty.undefined;
        self.list_with(expression, symbol_name(false))
            .filter(|it| !is_nullish || ty.only().map(|it| self.kind(it)) == Some(self.kind(*it)))
    }

    /// The same for `Map`s and `Set`s, and for classes that extend them, if `name` is a method or
    /// getter that they leave as it is.
    fn collection(&self, expression: &Expression<'a>, name: &str) -> Option<(usize, Form)> {
        if let Some(kept) = self.kept_by(expression, name) {
            return (kept.1 != Form::List).then_some(kept);
        }
        let class = self.ty(expression).only()?;
        let form = self.form(class);
        matches!(form, Form::Map | Form::Set).then_some((class, form))
    }

    /// The kind that `new Map` or `new Set` makes.
    fn new_collection(&self, it: &NewExpression<'a>) -> Option<(usize, Form)> {
        let form = new_collection(it)?;
        let Expression::Identifier(callee) = &it.callee else {
            return None;
        };
        let kind = self.made(it.node_id.get())?;
        self.symbol(callee).is_none().then_some((kind, form))
    }

    /// The `Map` or `Set` whose method a call calls, and that method.
    fn map_call(&self, it: &CallExpression<'a>) -> Option<(usize, MapMethod)> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let (kind, form) = self.collection(&member.object, &member.property.name)?;
        let method = MapMethod::named(&member.property.name, form)?;
        let is_known = !it.optional
            && it.arguments.len() == method.count()
            && it.arguments.iter().all(|it| !it.is_spread())
            && (method != MapMethod::ForEach || self.callback(it).is_some());
        is_known.then_some((kind, method))
    }

    /// The list or collection that an expression makes an iterator for, or is itself, with that
    /// expression, and what going through it gives.
    fn iterated<'e>(&self, it: &'e Expression<'a>) -> Option<(usize, &'e Expression<'a>, Items)> {
        if let Some(items) = self.record_items(it) {
            return Some(items);
        }
        if let Some(kind) = self.ty(it).only()
            && let Some(items) = Items::of(self.form(kind))
        {
            return Some((kind, it, items));
        }
        if let Some((kind, form)) = self.kept_by(it, symbol_name(false))
            && (form != Form::List || self.list(it).is_some())
        {
            return Some((kind, it, Items::of(form)?));
        }
        let (object, name) = iterator_call(it)?;
        let (kind, form) = self.collection(object, name)?;
        Some((kind, object, Items::named(name, form)?))
    }

    /// The collection whose first key or value `collection.keys().next()` finds.
    fn first<'e>(&self, it: &'e CallExpression<'a>) -> Option<(&'e Expression<'a>, Slot)> {
        let (object, name) = first_call(it)?;
        let (kind, form) = self.collection(object, name)?;
        Some((object, item_slot(kind, Items::named(name, form)?)?))
    }

    /// The kind of list that `Array.from(iterable)` makes, and what that goes through.
    fn list_from<'e>(&self, it: &'e CallExpression<'a>) -> Option<(usize, &'e Expression<'a>)> {
        let iterable = array_from(it)?;
        let list = self.made(it.node_id.get())?;
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let Expression::Identifier(array) = &member.object else {
            return None;
        };
        self.symbol(array).is_none().then_some((list, iterable))
    }

    /// The kind of list or object that a literal makes.
    fn made(&self, literal: NodeId) -> Option<usize> {
        self.made_in(self.module, literal)
    }

    /// The same for a literal of another module.
    fn made_in(&self, module: usize, literal: NodeId) -> Option<usize> {
        let number = self.literals.by_node.get(&(module, literal))?;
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
        let list = self.list_with(&member.object, &member.property.name)?;
        if method.is_sort() && it.arguments.is_empty() && !it.optional {
            return Some((list, method));
        }
        if method.callback().is_some() {
            let is_called = self.callback(it).is_some() || self.given_function(it).is_some();
            return is_called.then_some((list, method));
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
            ListMethod::Splice | ListMethod::ToSpliced => {
                has_right_items && !arguments.is_empty() && arguments.iter().all(is_index)
            }
            // It adds `null` and `undefined`.
            ListMethod::Concat => arguments
                .iter()
                .all(|it| self.list(it).is_none() || !self.ty(it).null),
            ListMethod::Pop | ListMethod::Shift | ListMethod::Reverse | ListMethod::ToReversed => {
                arguments.is_empty()
            }
            ListMethod::Flat => {
                let element = self.slot(Slot::Element(list));
                arguments.is_empty() && (element == Ty::default() || self.flattened(list).is_some())
            }
            ListMethod::With => arguments.len() == 2 && is_index(&arguments[0]),
            ListMethod::At => arguments.len() == 1 && arguments.iter().all(is_index),
            ListMethod::Slice => arguments.len() <= 2 && arguments.iter().all(is_index),
            ListMethod::Fill => arguments.len() == 1,
            method if method.is_search() => arguments.len() == 1,
            ListMethod::Join => {
                let is_text = |it: &Expression<'a>| matches!(it, Expression::StringLiteral(it) if it.value.as_str().is_some());
                let element = self.slot(Slot::Element(list));
                (element == Ty::default()
                    || element.is_value()
                    || self.element_texts(list).is_some())
                    && arguments.len() <= 1
                    && arguments
                        .iter()
                        .all(|it| is_text(it) || self.ty(it) == Ty::STRING)
            }
            _ => false,
        };
        (!it.optional && has_right_arguments).then_some((list, method))
    }

    /// The kind of the lists that a list holds, if it holds nothing else.
    fn flattened(&self, list: usize) -> Option<usize> {
        let element = self.slot(Slot::Element(list));
        let inner = element
            .only()
            .filter(|_| !element.null && !element.undefined);
        inner.filter(|inner| self.form(*inner) == Form::List)
    }

    /// Whether an expression evaluates to a list, or to `null` or `undefined`, or to a generator that
    /// needs no object, as far as is known.
    fn is_spreadable(&self, it: &Expression<'a>) -> bool {
        self.ty(it) == Ty::default()
            || self.list(it).is_some()
            || self.gives_characters(it)
            || self.direct_generator(it, false).is_some()
    }

    /// The function that a call passes to a method of arrays, if that can be a closure.
    fn callback<'e>(&self, it: &'e CallExpression<'a>) -> Option<Callback<'e, 'a>> {
        let callback = Callback::of(it)?;
        let direct = &self.here().direct;
        let function = direct.get(&callback.function.node_id());
        let (most, _) = callback.method.callback()?;
        // The closure isn't given the array.
        let is_plain = named_callbacks::relayed(callback.function, most).is_none_or(|call| {
            self.ty(&call.callee) == Ty::default()
                || self
                    .called_kind(call)
                    .is_some_and(|kind| self.parameter_count(kind) <= most)
        });
        // Another parameter gets the array.
        let has_array = function.is_some_and(|it| it.parameters().len() > most);
        let is_plain = is_plain
            && (!has_array
                || named_callbacks::relayed(callback.function, most).is_some()
                || self.is_own_list(it));
        (is_plain && function.is_some_and(Direct::is_callback)).then_some(callback)
    }

    /// Whether the object of a call is a list, not an instance that keeps one, as far as is known.
    fn is_own_list(&self, it: &CallExpression<'a>) -> bool {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return false;
        };
        let ty = self.ty(&member.object);
        ty == Ty::default() || ty.only().is_some_and(|kind| self.form(kind) == Form::List)
    }

    /// The list whose element, or the dictionary whose property, a member expression reads or
    /// assigns.
    fn element(&self, it: &ComputedMemberExpression<'a>) -> Option<usize> {
        if let Some(record) = self.record(&it.object) {
            return self.names_entry(record, &it.expression).then_some(record);
        }
        let list = self.list_with(&it.object, "length")?;
        let object = self.ty(&it.object);
        // Reading an element of `null` throws an error that has the index.
        if (object.null || object.undefined)
            && !it.optional
            && object.only() != Some(list)
            && !matches!(it.expression, Expression::NumericLiteral(_))
        {
            return None;
        }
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
        self.converted(slot, self.unconverted(slot))
    }

    /// The type of the values that go to a slot, before that converts them.
    fn unconverted(&self, slot: Slot) -> Ty {
        if !self.is_checking {
            self.units.borrow_mut().note_read(slot);
        }
        self.canonical(self.slots.get(&slot).copied().unwrap_or_default())
    }

    /// The type of what a slot holds, if values of a type go there. Any that isn't what the program
    /// declares throws.
    fn held(&self, slot: Slot, ty: Ty) -> Ty {
        // The test before the variable was for this.
        if let Slot::Variable((module, symbol)) = slot
            && !self.literals.by_names.is_empty()
            && let name = self.context.modules[module].scoping.symbol_name(symbol)
            && let Some(kind) = declared_object(name).and_then(|it| self.object_named(it))
        {
            return Ty::instance(kind);
        }
        if !ty.others.has(Kinds::UNKNOWN) {
            return ty;
        }
        let nullable = |class| Ty {
            undefined: true,
            null: true,
            ..Ty::instance(class)
        };
        let (module, name) = match slot {
            Slot::Variable((module, symbol)) => {
                let scoping = self.context.modules[module].scoping;
                (module, scoping.symbol_name(symbol))
            }
            Slot::Field(root, field) if root < self.context.candidates.len() => {
                let field = self.context.families.fields(root).get(field);
                match field.and_then(|(key, _)| self.declared_field(root, *key)) {
                    Some(declared) => declared,
                    None => return ty,
                }
            }
            Slot::Result(place) => {
                return match self.direct(place).and_then(|it| it.declared.as_ref()) {
                    Some(DeclaredResult::Instance(name)) => {
                        self.class_named(place.0, name).map_or(ty, nullable)
                    }
                    Some(DeclaredResult::Primitive(declared)) if ty.class.is_none() => {
                        Ty::declared(*declared)
                    }
                    _ => ty,
                };
            }
            _ => return ty,
        };
        if let Some(class) = self.declared_class(module, name) {
            return nullable(class);
        }
        if ty.class.is_some() {
            return ty;
        }
        declared_primitive(name).map_or(ty, Ty::declared)
    }

    /// The part of a union that a parameter gets if functions of its kind are called with that:
    /// what the program declares it to be. Any other value throws.
    fn declared_part(&self, (module, symbol): Variable, ty: Ty) -> Ty {
        if self.union(ty).is_none() {
            return ty;
        }
        let name = self.context.modules[module].scoping.symbol_name(symbol);
        if ty.class.is_some() && holds_objects(name) {
            return Ty {
                others: Kinds::NONE,
                ..ty
            };
        }
        declared_primitive(name).map_or(ty, Ty::declared)
    }

    /// The name with its type of a field, and a module that declares it, if every class of the
    /// family that has one, or one that it extends, declares the same.
    fn declared_field(&self, root: usize, key: Key<'_>) -> Option<(usize, &'a str)> {
        let (families, candidates) = (&self.context.families, &self.context.candidates);
        let name = match key {
            Key::Public(name) => name,
            Key::Private(_) => {
                let (_, name) = families.fields(root)[families.slot(root, key)?];
                return Some((candidates[root].module, name));
            }
            _ => return None,
        };
        let members = families.members(root).iter();
        let owners = members.filter(|it| candidates[**it].field(Key::Public(name)).is_some());
        let mut declared = owners.map(|owner| {
            families.line(*owner).find_map(|it| {
                let mut names = candidates[it].declared.iter();
                let own = names.find(|declared| untyped_name(declared) == name)?;
                Some((candidates[it].module, *own))
            })
        });
        let first = declared.next()??;
        declared
            .all(|it| it.is_some_and(|it| it.1 == first.1))
            .then_some(first)
    }

    /// The class whose instances what has a name is declared to hold, if they are structs. One in any
    /// value is its object then.
    fn declared_class(&self, module: usize, name: &str) -> Option<usize> {
        let (class, original) = declared_class(name)?;
        self.class_named(module, class)
            .or_else(|| self.class_named(module, original?))
    }

    /// The class that a module means by this name, if its instances are structs. Only classes of
    /// the same module can have the name of another, and those of a program that of one of ours.
    fn class_named(&self, module: usize, name: &str) -> Option<usize> {
        let candidates = self.context.candidates.iter().enumerate();
        let named = candidates.filter(|(_, it)| {
            it.class.is_some_and(|class| match &class.id {
                Some(id) => id.name == name,
                None => {
                    self.context.modules[it.module]
                        .scoping
                        .symbol_name(it.symbol)
                        == name
                }
            })
        });
        let is_library = |module: usize| self.context.modules[module].is_library;
        let (class, _) = named.max_by_key(|(_, it)| {
            let is_near = is_library(it.module) == is_library(module);
            (it.module == module, is_near)
        })?;
        // An instance can be of any copy.
        let home = self.context.candidates[class].module;
        let own = self
            .context
            .candidates
            .iter()
            .filter(|it| it.module == home);
        let mut ids = own.filter_map(|it| it.class?.id.as_ref());
        let has_copies = ids.any(|it| is_copy(&it.name) && original_name(&it.name) == name);
        let is_struct = !has_copies && !self.dropped[class] && !self.is_boxable(class);
        is_struct.then_some(class)
    }

    /// Something of type `ty` goes to a slot.
    fn join(&mut self, slot: Slot, ty: Ty) {
        self.widen(slot, ty);
        if let Slot::Element(kind) = slot
            && ty != Ty::UNDEFINED
        {
            self.element_value(kind, Assigned::Known(ty.item_type()));
        }
    }

    /// The same without noting it as the value of an element.
    fn widen(&mut self, slot: Slot, ty: Ty) {
        if let Slot::Field(kind, name) = slot
            && ty.undefined
        {
            self.undefined.insert((kind, name));
        }
        self.widen_lacking(slot, ty);
    }

    /// The same, but `undefined` stands for not having the property.
    fn widen_lacking(&mut self, slot: Slot, ty: Ty) {
        if matches!(slot, Slot::Field(_, split::NO_FIELD)) {
            return;
        }
        let current = self.unconverted(slot);
        // What it is held to has to come first, so that types only ever get wider.
        let mut joined = self.either(current, self.held(slot, ty));
        if let Slot::Variable((module, symbol)) = slot
            && joined != Ty::default()
            && joined
                .class
                .is_none_or(|class| joined != Ty::instance(class))
            && (self.context.modules[module].needs_instance)(symbol)
        {
            joined = joined.join(Ty::OTHER);
        }
        if joined != current {
            if let Slot::Field(kind, name) = slot
                && kind >= self.context.candidates.len()
            {
                self.note_types(kind, name, joined);
            }
            self.has_widened = true;
            self.slots.insert(slot, joined);
            self.units.get_mut().note_change(slot);
            self.note_foreign(slot, joined);
            self.known.borrow_mut().clear();
        }
    }

    /// Notes what a field that may not hold an instance is given.
    fn value(&mut self, class: usize, field: usize, value: Assigned<'a>) {
        if self.is_checking {
            self.values.push((self.module, class, field, value));
        }
    }

    /// Notes what an element of a list is given.
    fn element_value(&mut self, list: usize, value: Assigned<'a>) {
        if self.is_checking && self.form(list) == Form::List {
            self.elements.push((self.module, list, value));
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
        self.flow_as(expression, slot, ty);
    }

    /// `expression`'s value is looked for among those that `slot` holds. So any String will do for
    /// those that are literals.
    fn seek(&mut self, expression: &Expression<'a>, slot: Slot) {
        let mut ty = self.ty(expression);
        if ty.is_string() {
            ty.others = Kinds::TEXT;
        }
        self.note_compared(ty, self.slot(slot));
        self.flow_as(expression, slot, ty);
    }

    /// `expression`'s value goes to `slot`, as one of type `ty`.
    fn flow_as(&mut self, expression: &Expression<'a>, slot: Slot, ty: Ty) {
        self.widen(slot, ty);
        self.walk(expression);
        if self.is_checking {
            let holds = self.slot(slot);
            if ty.class.is_some() && !self.fits(ty, holds) {
                self.hand_out_of(expression, ty);
            }
            // Something this knows nothing of, as nothing calls what it depends on.
            if ty == Ty::default() {
                self.doubtful.insert(slot);
                // Such code never runs, so what the slot holds can stay as it is: there the value has
                // to be one of those.
            }
            if let Slot::Field(class, field) = slot {
                let expression = self.alloc(expression);
                self.value(class, field, Assigned::Value(expression));
            } else if let Slot::Element(list) = slot {
                let expression = self.alloc(expression);
                self.element_value(list, Assigned::Value(expression));
            }
        }
    }

    /// The value of `expression` is one of those that `whole`, a use as a value, can have.
    fn part(&mut self, expression: &Expression<'a>, whole: Ty) {
        self.walk(expression);
        let ty = self.ty(expression);
        if self.is_checking && ty.class.is_some() && !self.fits(ty, whole) {
            self.use_as_value(expression, ty);
        }
    }

    /// The same for one that isn't `undefined` there.
    fn defined_part(&mut self, expression: &Expression<'a>, whole: Ty) {
        self.walk(expression);
        let ty = Ty {
            undefined: false,
            ..self.ty(expression)
        };
        if self.is_checking && ty.class.is_some() && !self.fits(ty, whole) {
            self.use_as_value(expression, ty);
        }
    }

    fn public<'e>(it: &'e StaticMemberExpression<'a>) -> Property<'e, 'a> {
        Property {
            object: &it.object,
            key: Key::Public(it.property.name.as_str()),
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
            Expression::ComputedMemberExpression(it) => {
                let symbol = || {
                    let (name, key) = iterables::symbol(&it.expression, self.here().scoping)?;
                    // Its getter is only for objects.
                    (name != "[Symbol.toStringTag]").then_some(Property {
                        object: &it.object,
                        key: Key::Public(key),
                    })
                };
                self.tuple_element(it).or_else(symbol)
            }
            _ => None,
        }
    }

    /// The property that an assignment assigns.
    fn target<'e>(&self, it: &'e AssignmentTarget<'a>) -> Option<Property<'e, 'a>> {
        match it {
            AssignmentTarget::StaticMemberExpression(it) => Some(Self::public(it)),
            AssignmentTarget::PrivateFieldExpression(it) => self.private(it),
            AssignmentTarget::ComputedMemberExpression(it) => self.tuple_element(it),
            _ => None,
        }
    }

    /// The property that `++` or `--` updates.
    fn updated<'e>(&self, it: &'e SimpleAssignmentTarget<'a>) -> Option<Property<'e, 'a>> {
        match it {
            SimpleAssignmentTarget::StaticMemberExpression(it) => Some(Self::public(it)),
            SimpleAssignmentTarget::PrivateFieldExpression(it) => self.private(it),
            SimpleAssignmentTarget::ComputedMemberExpression(it) => self.tuple_element(it),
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
            let field = self.field_among(&names, class, it, name)?;
            return Some((class, field));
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
        let property = self.property(&it.callee)?;
        if it.optional && matches!(property.object, Expression::Super(_)) {
            return None;
        }
        self.targets(property, &it.arguments)
    }

    /// The getters of candidates that reading a property can run.
    fn getters(&self, it: Property<'_, 'a>) -> Option<Vec<Target<'a>>> {
        self.targets(it.getter()?, &[])
    }

    /// The setters of candidates that assigning a property can run.
    fn setters(&self, it: Property<'_, 'a>) -> Option<Vec<Target<'a>>> {
        if matches!(it.object, Expression::Super(_)) {
            return None;
        }
        self.targets(it.setter()?, &[])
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
        self.targets_in(self.ty(property.object).only()?, property.key, arguments)
    }

    /// The same for a method `key` of instances of `class`.
    fn targets_in(
        &self,
        class: usize,
        key: Key<'_>,
        arguments: &[Argument<'a>],
    ) -> Option<Vec<Target<'a>>> {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        candidates.get(class)?;
        if self.may_replace(class, key) {
            return None;
        }
        let mut targets: Vec<Target<'a>> = Vec::new();
        let mut is_method = false;
        let count = arguments.len();
        for member in families.below(class) {
            let Some((owner, function)) = families.method(candidates, member, key) else {
                // A field could be called too, and lacking a private method is another error.
                let is_called = key.property() == key;
                let is_field = is_called && candidates[member].field(key).is_some();
                if is_field || matches!(key.property(), Key::Private(_)) {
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
                Some(it) if !is_alone && it.rest().is_none() => it.count().min(count),
                _ => count,
            };
            if !self.can_pass(owner, function, &arguments[..passed]) {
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

    /// Whether the program makes instances of a class or of one that extends it.
    fn is_made(&self, class: usize) -> bool {
        let families = &self.context.families;
        let mut below = families.below(class);
        below.any(|it| self.constructed.contains(&it))
    }

    /// What reading or calling `property` does for the instances of `class` that have no such
    /// getter or method, if there are any. `is_optional` is whether `?.` follows it.
    fn lacking(&self, property: Property<'_, 'a>, is_optional: bool) -> Option<Lacking> {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        if matches!(property.object, Expression::Super(_)) {
            return None;
        }
        let class = self.ty(property.object).only()?;
        candidates.get(class)?;
        let (key, name) = (property.key, property.key.property());
        let lacking = |it: &usize| {
            self.constructed.contains(it) && families.method(candidates, *it, key).is_none()
        };
        let mut lacking = families.below(class).filter(lacking).peekable();
        lacking.peek()?;
        if key == name {
            return Some(if is_optional {
                Lacking::Undefined
            } else {
                Lacking::Throws
            });
        }
        let (mut has_field, mut has_nothing) = (false, false);
        for class in lacking {
            let mut line = families.line(class);
            let has = line.find_map(|it| match &candidates[it] {
                it if it.method(name).is_some() => Some(false),
                it => it.field(name).map(|_| true),
            });
            match has {
                Some(true) => has_field = true,
                Some(false) => return Some(Lacking::Mixed),
                None => has_nothing = true,
            }
        }
        Some(match families.slot(families.root(class), name) {
            Some(slot) if has_field && !has_nothing => Lacking::Field(slot),
            _ if has_field => Lacking::Mixed,
            _ => Lacking::Undefined,
        })
    }

    /// Whether a method or constructor of a candidate can be passed these arguments directly.
    fn can_pass(&self, class: usize, function: &Function<'a>, arguments: &[Argument<'a>]) -> bool {
        let Some(direct) = self.direct(self.place(class, function)) else {
            return false;
        };
        // Only a rest parameter can take what is spread, as it isn't known how much that is.
        let count = direct.rest().unwrap_or(arguments.len());
        let mut others = arguments.iter().take(count);
        direct.takes(arguments.len()) && others.all(|it| it.as_expression().is_some())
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
            None if families.native(&self.context.candidates, class).is_some() => {
                can_give_error(arguments)
            }
            None if families.emitter(&self.context.candidates, class).is_some() => {
                emitters::can_give(arguments)
            }
            None if families.keeper(&self.context.candidates, class).is_some() => {
                let keeper = families.keeper(&self.context.candidates, class);
                let form = keeper.and_then(|it| self.context.candidates[it].keeps);
                form.is_some_and(|form| kept::can_give(form, arguments))
            }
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

    /// The type of what `new` makes, if it isn't an instance.
    fn ty_of_object(&self, it: &NewExpression<'a>) -> Ty {
        if self.constructs_nothing(it) {
            return Ty::default();
        }
        let Expression::Identifier(id) = &it.callee else {
            return Ty::OTHER;
        };
        let is_made = match self.symbol(id) {
            // Candidates have no constructors that return something else.
            Some(symbol) => {
                let mut candidates = self.context.candidates.iter().enumerate();
                candidates
                    .any(|(class, it)| (it.module, it.symbol) == symbol && self.dropped[class])
            }
            None => matches!(
                &*id.name,
                "Array" | "Error" | "Map" | "RangeError" | "Set" | "SyntaxError" | "TypeError"
            ),
        };
        if is_made { Ty::MADE } else { Ty::OTHER }
    }

    fn ty(&self, expression: &Expression<'a>) -> Ty {
        let ty = self.own_ty(expression);
        let claim = self.claimed(expression, ty);
        claim.map_or(ty, claims::Use::ty)
    }

    /// The type of an expression, whatever code does with it.
    fn own_ty(&self, expression: &Expression<'a>) -> Ty {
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
                // What is known here can be more, too.
                Some((declared, true)) if ty.primitive() == Some(declared) => ty,
                Some((declared, true)) => Ty::declared(declared),
                Some((Primitive::Number, _)) => Ty::NUMBER,
                Some((Primitive::Boolean, _)) => Ty::BOOLEAN,
                Some((Primitive::String, _)) if ty.is_text() => Ty::TEXT,
                Some((Primitive::String, _)) => Ty::STRING,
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
        let mut ty = self.canonical(ty_of());
        if let Expression::StaticMemberExpression(it) = expression
            && let Some(field) = self.field(Self::public(it))
            && self.narrowed.fields.contains(&field)
        {
            // Reading it checks that it is what the program found, unless that is nothing. A getter
            // could have changed it.
            ty = Some(self.narrow(place.1, ty))
                .filter(|narrowed| !narrowed.is_nullish())
                .unwrap_or(ty);
        }
        self.known.borrow_mut().insert(place, ty);
        ty
    }

    /// The type of a text that is a literal in the program.
    fn text(&self, text: &str) -> Ty {
        if !text.is_ascii() {
            return Ty::STRING;
        }
        let mut texts = self.texts.borrow_mut();
        if !texts.contains(text) {
            texts.insert(text.to_owned());
        }
        Ty::TEXT
    }

    fn ty_of(&self, expression: &Expression<'a>) -> Ty {
        match expression {
            Expression::NullLiteral(_) => Ty::NULL,
            Expression::NumericLiteral(_) => Ty::NUMBER,
            Expression::BigIntLiteral(_) => Ty::BIGINT,
            Expression::StringLiteral(it) => {
                it.value.as_str().map_or(Ty::STRING, |text| self.text(text))
            }
            Expression::TemplateLiteral(_) => Ty::STRING,
            Expression::Identifier(id) => match self.symbol(id) {
                Some(symbol)
                    if let Some(class) = self.by_symbol.get(&symbol)
                        && !self.dropped[*class] =>
                {
                    Ty {
                        makes: Some(*class),
                        ..Ty::OTHER
                    }
                }
                Some(symbol) if self.is_tracked(symbol) => {
                    let ty = self.slot(Slot::Variable(symbol));
                    let ty = if self.narrowed.variables.contains(&symbol) {
                        self.narrow(id.node_id.get(), ty)
                    } else {
                        ty
                    };
                    self.unbox(id.node_id.get(), ty)
                }
                None if id.name == "undefined" => Ty::UNDEFINED,
                None if matches!(&*id.name, "NaN" | "Infinity") => Ty::NUMBER,
                _ => self.unbox(id.node_id.get(), Ty::OTHER),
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
            Expression::BooleanLiteral(it) => Ty::of(Kinds::only(it.value)),
            // The other operators compare.
            Expression::BinaryExpression(_) | Expression::PrivateInExpression(_) => Ty::BOOLEAN,
            Expression::UpdateExpression(it) => {
                let ty = self.ty_of_updated(&it.argument);
                Ty::numeric(None, ty, ty)
            }
            Expression::ThisExpression(_) => match self.receiver {
                Some(functions::Receiver::Kind(of)) => Ty::instance(self.kind(of)),
                Some(functions::Receiver::Unknown) => Ty::default(),
                None => self.this.map_or(Ty::OTHER, Ty::instance),
            },
            Expression::ParenthesizedExpression(it) => self.ty(&it.expression),
            Expression::SequenceExpression(it) => {
                it.expressions.last().map_or(Ty::OTHER, |it| self.ty(it))
            }
            Expression::ConditionalExpression(it) => {
                let ty = |part: &Expression<'a>| {
                    let ty = self.ty(part);
                    let is_defined = is_defined_part(it, part);
                    Ty {
                        undefined: ty.undefined && !is_defined,
                        ..ty
                    }
                };
                self.either(ty(&it.consequent), ty(&it.alternate))
            }
            Expression::LogicalExpression(it) => self.ty_of_logical(it),
            Expression::AssignmentExpression(it) if it.operator == AssignmentOperator::Assign => {
                self.ty(&it.right)
            }
            Expression::AssignmentExpression(it) => match it.operator.to_logical_operator() {
                Some(operator) => self.ty_of_logical_assignment(it, operator),
                None => self.ty_of_compound(it),
            },
            Expression::StaticMemberExpression(it) if self.constructor_name(it).is_some() => {
                Ty::STRING
            }
            Expression::StaticMemberExpression(_) | Expression::PrivateFieldExpression(_) => {
                self.ty_of_member(self.property(expression))
            }
            Expression::ComputedMemberExpression(it) => self.ty_of_element(it),
            Expression::ArrayExpression(it) => {
                self.made(it.node_id.get()).map_or(Ty::MADE, Ty::instance)
            }
            Expression::ObjectExpression(it) => match self.made(it.node_id.get()) {
                Some(kind) => Ty::instance(kind),
                None if self.can_borrow(it) => Ty::OTHER,
                None => Ty::MADE,
            },
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
                let kind = self.made(expression.node_id());
                kind.map_or(Ty::MADE, Ty::instance)
            }
            Expression::CallExpression(it) => self.ty_of_call(it),
            Expression::AwaitExpression(it) => {
                if let Some((_, result)) = self.awaited(it) {
                    return result;
                }
                if let Some(all) = self.awaited_all(it) {
                    let list = self.made(all.node_id.get());
                    return list.map_or(Ty::MADE, Ty::instance);
                }
                if let Some(map) = self.mapped_all(it) {
                    let list = self.made(map.node_id.get());
                    return list.map_or(Ty::MADE, Ty::instance);
                }
                if let Some(result) = self.held_result(&it.argument) {
                    return result;
                }
                // Awaiting a primitive value gives that.
                let ty = self.ty(&it.argument);
                if let Some(result) = self.awaited_promise(ty) {
                    return result;
                }
                let is_primitive = ty.class.is_none() && !ty.others.has(Kinds::UNKNOWN);
                if is_primitive { ty } else { Ty::OTHER }
            }
            Expression::NewExpression(it) => self
                .constructed(it)
                .or_else(|| self.new_list(it))
                .or_else(|| self.new_collection(it).map(|(kind, _)| kind))
                .or_else(|| self.settler(it).map(|it| it.promise))
                .map_or_else(|| self.ty_of_object(it), Ty::instance),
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
        if self.kept(left).is_none() {
            // Lowered as values, which `walk` checks that no instance becomes.
            return match it.operator {
                _ if !left.has_others() => right,
                LogicalOperator::And => {
                    let others = left.others.falsy();
                    self.either(Ty { others, ..left }, right)
                }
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

    /// Whether a property is the `length` of a list or the `size` of a `Map` or `Set`.
    fn is_count(&self, it: Property<'_, 'a>) -> bool {
        match it.key {
            Key::Public("length") => self.list_with(it.object, "length").is_some(),
            Key::Public("size") => self.collection(it.object, "size").is_some(),
            _ => false,
        }
    }

    fn ty_of_member(&self, property: Option<Property<'_, 'a>>) -> Ty {
        let Some(property) = property else {
            return Ty::OTHER;
        };
        match self.field(property) {
            Some((class, field)) => self.slot(Slot::Field(class, field)),
            None if self.is_count(property) => Ty::NUMBER,
            None if self.is_entry(property) => {
                let kind = self.record(property.object);
                let element = kind.map(|kind| self.slot(Slot::Element(kind)));
                element.unwrap_or_default().join(Ty::UNDEFINED)
            }
            None if property.key == Key::Public("length")
                && self.ty(property.object).primitive() == Some(Primitive::String) =>
            {
                Ty::NUMBER
            }
            None => match self.getters(property) {
                Some(getters) => {
                    let getter = property.getter().unwrap_or(property);
                    self.ty_of_results(getter, false, &getters)
                }
                None => self.ty_of_unknown(property.object),
            },
        }
    }

    /// The type of what one of several functions returns, or the property of an instance that has
    /// none of them.
    fn ty_of_results(
        &self,
        property: Property<'_, 'a>,
        is_optional: bool,
        targets: &[Target<'a>],
    ) -> Ty {
        let results = targets.iter();
        let results = results.map(|it| self.slot(Slot::Result(self.place(it.owner, it.function))));
        let result = results.fold(Ty::default(), |all, ty| self.either(all, ty));
        match self.lacking(property, is_optional) {
            Some(Lacking::Undefined) => result.join(Ty::UNDEFINED),
            Some(Lacking::Field(_)) => self.either(result, self.ty_of_lacking(property)),
            _ => result,
        }
    }

    /// The type of the field that some classes have instead of a getter.
    fn ty_of_lacking(&self, getter: Property<'_, 'a>) -> Ty {
        let class = self.ty(getter.object).only().unwrap_or_default();
        let families = &self.context.families;
        let root = families.root(class);
        let slot = families.slot(root, getter.key.property());
        slot.map_or(Ty::OTHER, |slot| self.slot(Slot::Field(root, slot)))
    }

    fn ty_of_element(&self, it: &ComputedMemberExpression<'a>) -> Ty {
        if let Some(element) = self.tuple_element(it) {
            return self.ty_of_member(Some(element));
        }
        match self.element(it).or_else(|| self.looked_up(it)) {
            Some(list) => self.slot(Slot::Element(list)).join(Ty::UNDEFINED),
            None if self.ty(&it.object).is_string() && !it.optional => {
                match self.ty(&it.expression) {
                    Ty::NUMBER => Ty::STRING.join(Ty::UNDEFINED),
                    index if index == Ty::default() => index,
                    _ => Ty::OTHER,
                }
            }
            None => self.ty_of_unknown(&it.object),
        }
    }

    /// The type of a property of `object`, or its result, or that of a call of it, if it isn't a
    /// candidate's: nothing, if it isn't known yet that `object` can be an object, or which
    /// properties it has.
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
        let made = self.late_all(it).map(|it| it.node_id.get());
        if let Some(node) = made.or_else(|| Some(self.late_mapped_all(it)?.node_id.get())) {
            return self.made(node).map_or(Ty::MADE, Ty::instance);
        }
        if let Some(ty) = self
            .ty_of_made_promise(it)
            .or_else(|| self.ty_of_derived(it))
        {
            return ty;
        }
        if self.async_result(it).is_some() {
            return self.joined_result(it).unwrap_or_else(|| {
                let promise = self.promise_of(it);
                promise.map_or(Ty::OTHER, Ty::instance)
            });
        }
        if let Some(targets) = self.methods(it) {
            let property = self.property(&it.callee);
            return property.map_or(Ty::OTHER, |property| {
                self.ty_of_results(property, it.optional, &targets)
            });
        }
        if let Some(ty) = self.ty_of_assign(it) {
            return ty;
        }
        if let Some(ty) = self.ty_of_global_call(it) {
            return ty;
        }
        if let Some(record) = self.bare_record(it) {
            return Ty::instance(record);
        }
        if let Some((record, _)) = self.record_from(it) {
            return Ty::instance(record);
        }
        match self.list_call(it) {
            Some((
                _,
                ListMethod::Push
                | ListMethod::Unshift
                | ListMethod::IndexOf
                | ListMethod::LastIndexOf
                | ListMethod::FindIndex
                | ListMethod::FindLastIndex,
            )) => {
                return Ty::NUMBER;
            }
            Some((list, method)) if method.gives_element() => {
                return self.slot(Slot::Element(list)).join(Ty::UNDEFINED);
            }
            Some((_, ListMethod::Includes | ListMethod::Some | ListMethod::Every)) => {
                return Ty::BOOLEAN;
            }
            Some((_, ListMethod::Join)) => return Ty::STRING,
            Some((_, ListMethod::ForEach)) => return Ty::OTHER,
            Some((list, ListMethod::Flat)) => {
                return self.flattened(list).map_or(Ty::default(), Ty::instance);
            }
            Some((_, ListMethod::Map | ListMethod::FlatMap)) => {
                return self.made(it.node_id.get()).map_or(Ty::OTHER, Ty::instance);
            }
            Some((_, ListMethod::Reduce | ListMethod::ReduceRight))
                if let Some((_, kind)) = self.given_function(it) =>
            {
                return kind.map_or(Ty::default(), |kind| {
                    self.slot(Slot::Field(kind, parameter_field(0)))
                });
            }
            Some((_, ListMethod::Reduce | ListMethod::ReduceRight)) => {
                let function = self.callback(it).map(|it| it.function.node_id());
                return function.map_or(Ty::OTHER, |function| {
                    self.slot(Slot::Result((self.module, function)))
                });
            }
            Some((_, ListMethod::Fill | ListMethod::Reverse | ListMethod::Sort)) => {
                return self.ty_of_receiver(it);
            }
            Some((list, _)) => return Ty::instance(list),
            None => {}
        }
        match self.map_call(it) {
            Some((kind, MapMethod::Get)) => {
                return self.slot(Slot::Element(kind)).join(Ty::UNDEFINED);
            }
            Some((_, MapMethod::Has | MapMethod::Delete)) => return Ty::BOOLEAN,
            Some((_, MapMethod::Set | MapMethod::Add)) => return self.ty_of_receiver(it),
            Some((_, MapMethod::Clear | MapMethod::ForEach)) => return Ty::OTHER,
            None => {}
        }
        if let Some((list, _)) = self.list_from(it) {
            return Ty::instance(list);
        }
        if let Some(ty) = self.ty_of_items(it) {
            return ty;
        }
        if let Some(list) = self.names_list(it) {
            return Ty::instance(list);
        }
        if let Some((list, _)) = self.entries_list(it) {
            return Ty::instance(list);
        }
        if let Some((ty, _)) = self.split_list(it) {
            return ty;
        }
        if let Some(matched) = self.matched(it) {
            return matched.ty;
        }
        if self
            .own_test(it)
            .is_some_and(|(object, _)| self.record(object).is_some())
        {
            return Ty::BOOLEAN;
        }
        if self.first(it).is_some() {
            return self.made(it.node_id.get()).map_or(Ty::OTHER, Ty::instance);
        }
        if let Some((first, declared)) = self.parsed(it) {
            return self.ty_of_part(*first, declared);
        }
        match self.stringified(it) {
            Some((Some(kind), value)) => {
                return Ty {
                    undefined: self.ty(value).undefined || self.may_omit(kind),
                    ..Ty::STRING
                };
            }
            Some((None, _)) => return Ty::default(),
            None => {}
        }
        if let Some((_, value)) = self.cloned(it) {
            return self.ty(value);
        }
        if let Some(ty) = self.ty_of_text_call(it) {
            return ty;
        }
        match self.function(it) {
            Some((function, _)) => self.slot(Slot::Result(function)),
            None => self.ty_of_called(it),
        }
    }

    /// Goes through an expression whose value is used in a way that instances allow.
    fn walk(&mut self, expression: &Expression<'a>) {
        if matches!(expression, Expression::Identifier(_)) {
            self.note_valueless(expression);
        }
        if let Some(claim) = self.claimed(expression, self.own_ty(expression)) {
            self.walk_claimed(expression, claim);
            return;
        }
        if self.is_checking {
            let ty = self.ty(expression);
            // `x ?? 0`, say, where `x` is in a union.
            let is_defined = matches!(expression, Expression::LogicalExpression(it)
                if !ty.undefined && ty.primitive().is_some() && self.union(self.ty(&it.left)).is_some());
            // The value of `x ? 1 : null` is made as any value where it is used as one.
            let is_made = matches!(
                expression,
                Expression::ConditionalExpression(_) | Expression::LogicalExpression(_)
            ) && self.faced.contains(&(self.module, expression.node_id()));
            if ty.class.is_some()
                || ty.is_nullable_primitive() && !is_made
                || is_defined
                || self.is_narrowed(expression)
            {
                self.types.insert((self.module, expression.node_id()), ty);
            }
        }
        if self.is_checking {
            self.doubt_parts(expression);
        }
        match expression {
            Expression::ParenthesizedExpression(it) => self.walk(&it.expression),
            Expression::SequenceExpression(it) => {
                let last = it.expressions.len().saturating_sub(1);
                for (index, expression) in it.expressions.iter().enumerate() {
                    if index == last {
                        self.walk(expression);
                    } else {
                        self.walk_discarded(expression);
                    }
                }
            }
            Expression::ConditionalExpression(it) => {
                let ty = self.ty(expression);
                self.condition(&it.test);
                for part in [&it.consequent, &it.alternate] {
                    if is_defined_part(it, part) {
                        self.defined_part(part, ty);
                    } else {
                        self.part(part, ty);
                    }
                }
            }
            Expression::LogicalExpression(it) => {
                let ty = self.ty(expression);
                let left = self.ty(&it.left);
                if left.is_nullish() && it.operator != LogicalOperator::And && ty.only().is_some() {
                    // It is always the other one.
                    self.walk(&it.left);
                    self.part(&it.right, ty);
                    return;
                } else if self.kept(left).is_none() && self.union(ty).is_none() {
                    self.visit_expression(&it.left);
                    self.visit_expression(&it.right);
                    return;
                } else if it.operator == LogicalOperator::And || self.ty(&it.left).is_plain() {
                    self.walk(&it.left);
                } else {
                    self.part(&it.left, ty);
                }
                self.part(&it.right, ty);
            }
            Expression::UnaryExpression(it) => self.walk_unary(it),
            Expression::BinaryExpression(it) if self.is_comparison(it) => {
                self.note_compared(self.ty(&it.left), self.ty(&it.right));
                self.walk(&it.left);
                self.walk(&it.right);
            }
            Expression::BinaryExpression(it)
                if it.operator == BinaryOperator::In
                    && self.ty(&it.left).is_number()
                    && self.list(&it.right).is_some() =>
            {
                self.walk(&it.left);
                self.walk_keeper(&it.right);
            }
            Expression::BinaryExpression(it)
                if it.operator == BinaryOperator::In
                    && let Some(record) = self.record(&it.right)
                    && self.names_entry(record, &it.left) =>
            {
                self.walk(&it.left);
                self.walk(&it.right);
            }
            Expression::BinaryExpression(it) if let Some((kind, name)) = self.object_with(it) => {
                self.walk(&it.right);
                if self.is_checking {
                    let test = (self.module, it.node_id.get(), kind, name);
                    self.searched.push(test);
                }
            }
            Expression::BinaryExpression(it) if let Some(classes) = self.classes_with(it) => {
                self.walk(&it.right);
                if self.is_checking {
                    let test = (self.module, it.node_id.get(), classes);
                    self.names_in.push(test);
                }
            }
            Expression::BinaryExpression(it) if let Some(is_one) = self.kept_test(it) => {
                self.walk(&it.left);
                if self.is_checking {
                    self.kept_tests
                        .push((self.module, it.node_id.get(), is_one));
                }
            }
            Expression::BinaryExpression(it) if let Some(names) = tested_object(it) => {
                self.walk(&it.left);
                if self.is_checking {
                    let left = self.ty(&it.left);
                    let test = (self.module, it.node_id.get(), left, self.object_named(names));
                    self.object_tests.push(test);
                }
            }
            Expression::BinaryExpression(it) if let Some((left, right)) = self.test(it) => {
                self.walk(&it.left);
                self.note_named(it.node_id.get(), right);
                if self.is_checking {
                    let ty = self.ty(&it.left);
                    if self.context.candidates[right].keeps == Some(Form::List) {
                        self.tested_lists.extend(ty.class);
                    }
                    if self.kept(ty).is_none() && left.is_some_and(|it| !self.is_boxable(it)) {
                        // An instance can't be something else too.
                        self.drop_class(left);
                    }
                    let is_boxed = self.is_boxable(right) && self.can_be_boxed(self.ty(&it.left));
                    if is_boxed {
                        self.boxes
                            .tests
                            .push((self.module, it.node_id.get(), right));
                    } else {
                        let test = (self.module, it.node_id.get(), left, right);
                        self.tests.push(test);
                    }
                }
            }
            Expression::AssignmentExpression(it) => self.walk_assignment(it),
            Expression::UpdateExpression(it) => self.walk_update(it),
            Expression::StaticMemberExpression(it) => {
                if let Some((object, class)) = self.constructor_name(it) {
                    if self.is_checking {
                        let node = it.node_id.get();
                        self.class_names.push((self.module, node, class));
                    }
                    if let Some(object) = object {
                        self.walk(object);
                    }
                } else if !self.walk_read(it.node_id.get(), Self::public(it)) {
                    self.note_read(it);
                    self.note_function(it);
                    walk::walk_static_member_expression(self, it);
                }
            }
            Expression::PrivateFieldExpression(it) => self.walk_private(it),
            Expression::ComputedMemberExpression(it) => self.walk_element(it),
            Expression::ArrayExpression(it) => self.walk_array(it),
            Expression::ObjectExpression(it) => self.walk_object(it),
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
                if let Some(kind) = self.made(expression.node_id()) =>
            {
                self.walk_function(expression, kind);
            }
            // Its parts are done then.
            Expression::CallExpression(it) if self.walk_assign(it) => {}
            Expression::CallExpression(it) if let Some(all) = self.late_all(it) => {
                self.walk_awaited_all(all);
            }
            Expression::CallExpression(it) if self.late_mapped_all(it).is_some() => {
                self.walk_mapped_all(it.node_id.get(), it);
            }
            Expression::CallExpression(it) if let Some(result) = self.joined_result(it) => {
                self.walk_awaited(it, result);
            }
            Expression::CallExpression(it)
                if self.walk_made_promise(it) || self.walk_derived(it) => {}
            Expression::CallExpression(it) => {
                self.make_promise(it);
                self.note_frozen(it);
                self.note_prototype(it);
                self.note_mocked(it);
                let outer = self.note_given(it);
                self.walk_call(it);
                self.named_function = outer;
            }
            Expression::AwaitExpression(it) if let Some((call, result)) = self.awaited(it) => {
                self.walk_awaited(call, result);
            }
            Expression::AwaitExpression(it) if let Some(all) = self.awaited_all(it) => {
                self.walk_awaited_all(all);
            }
            Expression::AwaitExpression(it)
                if self.mapped_all(it).is_some()
                    && let Some(call) = awaited_call(it) =>
            {
                self.walk_mapped_all(it.node_id.get(), call);
            }
            // Going through the call did all there is.
            Expression::AwaitExpression(it) if self.held_result(&it.argument).is_some() => {}
            Expression::AwaitExpression(it)
                if let Some(result) = self.awaited_promise(self.ty(&it.argument)) =>
            {
                self.walk_promised(&it.argument, result);
            }
            Expression::NewExpression(it) => self.walk_new(it),
            Expression::ChainExpression(it) => match &it.expression {
                ChainElement::StaticMemberExpression(it) => {
                    if !self.walk_read(it.node_id.get(), Self::public(it)) {
                        self.note_read(it);
                        walk::walk_static_member_expression(self, it);
                    }
                }
                ChainElement::PrivateFieldExpression(it) => self.walk_private(it),
                ChainElement::ComputedMemberExpression(it) => self.walk_element(it),
                ChainElement::CallExpression(it) => {
                    self.make_promise(it);
                    self.walk_call(it);
                }
                ChainElement::TSNonNullExpression(_) => walk::walk_expression(self, expression),
            },
            Expression::BinaryExpression(it) if it.operator == BinaryOperator::In => {
                if let Expression::StringLiteral(name) = &it.left {
                    self.boxes.read.extend(name.value.as_str());
                }
                self.note_name(&it.right, &it.left, None);
                walk::walk_expression(self, expression);
            }
            _ => walk::walk_expression(self, expression),
        }
    }

    /// Whether this reads a variable or property that holds a union, where the program found out
    /// that it isn't an instance.
    fn is_narrowed(&self, expression: &Expression<'a>) -> bool {
        let is_narrowed = match self.read(expression) {
            Some(Slot::Variable(variable)) => self.narrowed.variables.contains(&variable),
            Some(Slot::Field(kind, name)) => self.narrowed.fields.contains(&(kind, name)),
            _ => false,
        };
        // It may hold only instances by now, but the program can still look for something else.
        let slot = self.read(expression);
        is_narrowed && slot.is_some_and(|slot| self.kept(self.slot(slot)).is_some())
    }

    /// The variable or property that an expression reads.
    fn read(&self, expression: &Expression<'a>) -> Option<Slot> {
        match expression {
            Expression::Identifier(id) => self
                .symbol(id)
                .filter(|it| self.is_tracked(*it))
                .map(Slot::Variable),
            Expression::StaticMemberExpression(it) => self
                .field(Self::public(it))
                .map(|(kind, name)| Slot::Field(kind, name)),
            _ => None,
        }
    }

    /// Whether the variable or property that an expression reads can hold a union, whatever the
    /// program found out about it here.
    fn reads_union(&self, expression: &Expression<'a>) -> bool {
        let slot = self.read(expression);
        slot.is_some_and(|slot| self.union(self.slot(slot)).is_some())
    }

    /// Goes through an expression whose value nothing uses.
    fn walk_discarded(&mut self, expression: &Expression<'a>) {
        if let Expression::Identifier(id) = expression
            && let Some(symbol) = self.symbol(id)
            && let Some(class) = self.by_symbol.get(&symbol)
        {
            // Inlined calls of static methods start with the class.
            self.note_named(id.node_id.get(), *class);
            return;
        }
        self.walk(expression);
    }

    /// Notes that an expression throws if it runs before a class is declared.
    fn note_named(&mut self, node: NodeId, class: usize) {
        if self.is_checking && self.context.candidates[class].is_checked {
            self.early.push((self.module, node, class));
        }
    }

    /// Finds what an expression only makes sense for if it isn't of the type it has.
    fn doubt_parts(&mut self, expression: &Expression<'a>) {
        let is_nullish = |it: &Expression<'a>| {
            matches!(it, Expression::NullLiteral(_)) || it.is_void_0() || it.is_undefined()
        };
        match expression {
            Expression::BinaryExpression(it) if it.operator.is_equality() => {
                if is_nullish(&it.right) {
                    self.doubt_nullish(&it.left);
                } else if is_nullish(&it.left) {
                    self.doubt_nullish(&it.right);
                }
            }
            Expression::LogicalExpression(it) if it.operator == LogicalOperator::Coalesce => {
                self.doubt_nullish(&it.left);
            }
            Expression::ChainExpression(it) => match &it.expression {
                ChainElement::StaticMemberExpression(it) if it.optional => {
                    self.doubt_nullish(&it.object);
                }
                ChainElement::ComputedMemberExpression(it) if it.optional => {
                    self.doubt_nullish(&it.object);
                }
                _ => {}
            },
            _ => {}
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

    /// Goes through an expression whose value something converts to a Boolean, not to branch.
    fn walk_negated(&mut self, it: &Expression<'a>) {
        // Which looks whether it is missing, except for a Boolean.
        if self.ty(it).item_type() != Type::Boolean && !self.reads_union(it) {
            self.doubt_nullish(it);
        }
        self.condition(it);
    }

    fn walk_unary(&mut self, it: &UnaryExpression<'a>) {
        match it.operator {
            UnaryOperator::LogicalNot => self.walk_negated(&it.argument),
            UnaryOperator::Typeof => {
                if !self.reads_union(it.argument.get_inner_expression()) {
                    self.doubt(&it.argument);
                }
                if self.kept(self.ty(&it.argument)).is_some() {
                    self.walk(&it.argument);
                } else {
                    walk::walk_unary_expression(self, it);
                }
            }
            UnaryOperator::Void => self.walk(&it.argument),
            UnaryOperator::Delete
                if let Expression::ComputedMemberExpression(member) = &it.argument
                    && let Some(record) = self.record(&member.object)
                    && self.names_entry(record, &member.expression) =>
            {
                self.walk_element(member);
            }
            UnaryOperator::Delete
                if let Some(member) = self.property(&it.argument)
                    && self.is_entry(member) =>
            {
                self.walk(member.object);
            }
            UnaryOperator::Delete => {
                if let Expression::StaticMemberExpression(member) = &it.argument {
                    self.boxes.assigned.insert(member.property.name.as_str());
                }
                if let Expression::ComputedMemberExpression(member) = &it.argument {
                    self.note_name(&member.object, &member.expression, self.dictionary(member));
                }
                self.note_deleted(&it.argument);
                self.uses_receiver(&it.argument);
                self.visit_expression(&it.argument);
            }
            // The others calculate.
            _ => self.visit_primitive(&it.argument, false),
        }
    }

    /// Whether this compares instances of one class, or one with `null` or `undefined`.
    fn is_comparison(&self, it: &BinaryExpression<'a>) -> bool {
        let (left, right) = (self.ty(&it.left), self.ty(&it.right));
        let is_known = |ty: Ty| ty.only().is_some() || ty.is_nullish();
        if self.union(left).is_some() || self.union(right).is_some() {
            let is_strict = matches!(
                it.operator,
                BinaryOperator::StrictEquality | BinaryOperator::StrictInequality
            );
            let is_known = |ty: Ty| self.kept(ty).is_some() || ty.is_plain();
            return is_known(left)
                && is_known(right)
                && self.kept(self.either(left, right)).is_some()
                && (is_strict
                    || it.operator.is_equality() && (left.is_nullish() || right.is_nullish()));
        }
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
        Some((left.class.filter(|_| self.kept(left).is_some()), right))
    }

    /// The kind of literal whose objects an `in` with a constant name is for, and the name.
    fn object_with(&self, it: &BinaryExpression<'a>) -> Option<(usize, &'a str)> {
        let Expression::StringLiteral(name) = &it.left else {
            return None;
        };
        let name = name.value.as_str()?;
        let kind = self.ty(&it.right).only()?;
        // All objects inherit some.
        let is_own = it.operator == BinaryOperator::In && !is_inherited(name);
        (is_own && self.form(kind) == Form::Object).then_some((kind, name))
    }

    /// The object and class of `it` in `it.constructor.name`, if all classes it can be of have a
    /// name. In a constructor, `new.target.name` is that of `this`, without an object.
    fn constructor_name<'e>(
        &self,
        it: &'e StaticMemberExpression<'a>,
    ) -> Option<(Option<&'e Expression<'a>>, usize)> {
        if let Expression::NewTarget(_) = &it.object {
            let class = self.this.filter(|_| self.constructor.is_some())?;
            let is_name = it.property.name == "name" && !it.optional;
            return (is_name && self.has_names(class)).then_some((None, class));
        }
        let Expression::StaticMemberExpression(constructor) = &it.object else {
            return None;
        };
        let is_name = it.property.name == "name"
            && constructor.property.name == "constructor"
            && !it.optional
            && !constructor.optional;
        if !is_name {
            return None;
        }
        let candidates = &self.context.candidates;
        let class = self.ty(&constructor.object).only();
        let class = class.filter(|class| *class < candidates.len())?;
        self.has_names(class)
            .then_some((Some(&constructor.object), class))
    }

    /// Whether `class` and all that extend it have a name.
    fn has_names(&self, class: usize) -> bool {
        // The name of a default export is another than that of its variable.
        self.context.families.below(class).all(|it| {
            let name = self.context.candidates[it].name();
            !name.is_empty() && !name.contains('.')
        })
    }

    /// The classes whose instances have the property that an `in` with a constant name is for.
    fn classes_with(&self, it: &BinaryExpression<'a>) -> Option<Vec<usize>> {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        let Expression::StringLiteral(name) = &it.left else {
            return None;
        };
        let name = name.value.as_str()?;
        let key = Key::Public(name);
        let ty = self.ty(&it.right);
        let class = ty.only().filter(|class| *class < candidates.len())?;
        // All objects inherit some.
        if it.operator != BinaryOperator::In
            || is_inherited(name)
            || matches!(
                it.right.get_inner_expression(),
                Expression::ThisExpression(_)
            )
        {
            return None;
        }
        if families.emitter(candidates, class).is_some()
            || families.keeper(candidates, class).is_some()
        {
            return None;
        }
        let mut below = families.below(class);
        if matches!(name, errors::MESSAGE | "name" | "stack" | "cause")
            && below.any(|it| families.native(candidates, it).is_some())
        {
            return None;
        }
        let mut classes = Vec::new();
        for class in families.below(class) {
            let line = families.line(class).map(|it| &candidates[it]);
            for candidate in line {
                let field = candidate.field(key).map(|field| &candidate.fields[field]);
                // It could be looked for before the instance has it.
                if field.is_some_and(|it| !(it.is_definite || it.is_present)) {
                    return None;
                }
                if field.is_some() || candidate.has_code(key) {
                    classes.push(class);
                    break;
                }
            }
        }
        // Code that doesn't know the class could give the others such a property.
        let all_have_it = classes.len() == families.below(class).count();
        (all_have_it || !self.is_opened(class)).then_some(classes)
    }

    /// Goes through a property of a candidate, list or object that is read, and returns whether
    /// it is one. `node` is the member expression.
    fn walk_read(&mut self, node: NodeId, it: Property<'_, 'a>) -> bool {
        let Some(getters) = self.getters(it) else {
            if matches!(it.key, Key::Public("constructor")) {
                self.hand_out_class(node, it.object);
            }
            return self.walk_member(it);
        };
        let getter = it.getter().unwrap_or(it);
        self.walk_method_call((node, false), getter, &[], &getters);
        true
    }

    /// Goes through a property of a candidate, list or object, and returns whether it is one.
    fn walk_member(&mut self, it: Property<'_, 'a>) -> bool {
        if matches!(it.object, Expression::Super(_)) && self.is_count(it) {
            self.walk_keeper(it.object);
            return true;
        }
        let class = self.ty(it.object).only();
        if class.is_none() {
            return false;
        }
        match it.key {
            Key::Public(name) if self.is_count(it) => self.walk_keeper_of(it.object, name),
            _ => self.walk(it.object),
        }
        self.may_lack(it);
        self.note_property(it);
        let is_known = self.is_count(it) || self.is_entry(it) || self.field(it).is_some();
        if is_known {
            self.note_known_use(it.object);
        }
        if self.is_checking && !is_known {
            let ty = self.ty(it.object);
            if let Key::Public(name) = it.key {
                self.boxes.read.insert(name);
                self.use_as_value(it.object, ty);
            } else {
                // It is a private method, which only objects with it hand out.
                self.drop_class(ty.class);
            }
        }
        true
    }

    fn walk_private(&mut self, it: &PrivateFieldExpression<'a>) {
        let node = it.node_id.get();
        let is_known = self.private(it).is_some_and(|it| self.walk_read(node, it));
        if !is_known {
            self.note_valueless(&it.object);
            self.checks_private(&it.field);
            walk::walk_private_field_expression(self, it);
        }
    }

    fn walk_element(&mut self, it: &ComputedMemberExpression<'a>) {
        if let Some(element) = self.tuple_element(it) {
            self.walk_member(element);
            return;
        }
        if self.walk_looked_up(it) {
            return;
        }
        if self.element(it).is_none() {
            self.note_read_name(it);
            walk::walk_computed_member_expression(self, it);
            return;
        }
        let name = match &it.expression {
            Expression::NumericLiteral(it) => it.value.to_string(),
            _ => String::new(),
        };
        self.walk_keeper_of(&it.object, &name);
        self.visit_expression(&it.expression);
    }

    fn walk_array(&mut self, it: &ArrayExpression<'a>) {
        let Some(list) = self.made(it.node_id.get()) else {
            walk::walk_array_expression(self, it);
            return;
        };
        if self.form(list) == Form::Tuple {
            for (name, element) in INDEXES.iter().zip(&it.elements) {
                if let Some(element) = element.as_expression() {
                    let name = self.literals.by_name[name];
                    self.flow(element, Slot::Field(self.kind(list), name));
                }
            }
            self.finish_tuple(self.kind(list), it.elements.len());
            return;
        }
        for element in &it.elements {
            match element {
                ArrayExpressionElement::SpreadElement(spread) => {
                    let to = Slot::Element(self.kind(list));
                    self.walk_items(it.node_id.get(), &spread.argument, to);
                }
                element => {
                    if let Some(element) = element.as_expression() {
                        self.flow(element, Slot::Element(list));
                    }
                }
            }
        }
        if self.is_checking {
            self.check_items(list);
        }
    }

    /// Goes through `from`, of which `to` gets what going through its value gives. `literal` makes
    /// what `to` is part of.
    fn walk_items(&mut self, literal: NodeId, from: &Expression<'a>, to: Slot) {
        let (Slot::Element(target) | Slot::Key(target)) = to else {
            return;
        };
        if self.walk_characters(from, to) {
            return;
        }
        let Some((kind, object, items)) = self.iterated(from) else {
            if self.form(target) != Form::List
                || !self.walk_declared_list(from, target)
                    && !self.walk_generated_items(from, target)
            {
                self.walk_unknown(from, target);
            }
            return;
        };
        if items == Items::Elements && self.form(target) == Form::List {
            self.walk_spread(from, target);
            return;
        }
        self.walk_entries(literal, object, (kind, items), to);
    }

    /// The same if only a declaration says that `from` is an array, for a list.
    fn walk_declared_list(&mut self, from: &Expression<'a>, list: usize) -> bool {
        let lists = self.context.modules[self.module].lists;
        if !lists.contains(&from.span()) || !self.ty(from).is_value() {
            return false;
        }
        self.join(Slot::Element(list), Ty::OTHER);
        self.element_value(list, Assigned::Known(Type::Any));
        self.visit_expression(from);
        true
    }

    /// Something this knows nothing of, or that isn't what `to` can get items of.
    fn walk_unknown(&mut self, from: &Expression<'a>, to: usize) {
        self.visit_iterable(from, false);
        if self.is_checking {
            self.drop_class(Some(to));
        }
    }

    /// Drops `to`, which is made from what `from` gives, if that can be `null` or `undefined`.
    fn check_iterable(&mut self, from: &Expression<'a>, to: usize) {
        let ty = self.ty(from);
        if self.is_checking && (ty.null || ty.undefined) {
            self.drop_class(Some(to));
        }
    }

    /// The same for what the constructor of a collection gets, which can look at a variable twice.
    fn check_entries(&mut self, from: &Expression<'a>, to: usize) {
        if !is_plain(from) {
            self.check_iterable(from, to);
        }
    }

    /// Goes through `new Map` or `new Set`.
    fn walk_new_collection(
        &mut self,
        node: NodeId,
        from: Option<&Expression<'a>>,
        kind: usize,
        form: Form,
    ) {
        match from {
            None => {}
            Some(from) if form == Form::Set => {
                self.walk_items(node, from, Slot::Key(kind));
                self.check_entries(from, kind);
            }
            Some(from) => {
                if let Some(entries) = map_entries(from) {
                    for [key, value] in entries {
                        self.flow(key, Slot::Key(self.kind(kind)));
                        self.flow(value, Slot::Element(self.kind(kind)));
                    }
                } else if let Some((other, object, Items::Entries)) = self.iterated(from)
                    && self.form(other) == Form::Map
                {
                    self.walk_keeper(object);
                    // They are of the same kind then.
                    self.either(Ty::instance(other), Ty::instance(kind));
                    self.check_entries(from, kind);
                } else if let Some((record, object, Items::Entries)) = self.record_items(from) {
                    self.walk(object);
                    let slots = [Slot::Key(record), Slot::Element(record)];
                    self.join_entries(kind, slots.map(|slot| self.slot(slot)));
                } else if let Some(list) = self.list(from)
                    && let Some(entry) = self.entry_of(list)
                {
                    self.walk_keeper(from);
                    self.join_entries(kind, entry.map(|(ty, _)| ty));
                    self.check_entries(from, kind);
                } else {
                    self.walk_unknown(from, kind);
                }
            }
        }
        if self.is_checking {
            self.check_items(self.kind(kind));
        }
    }

    /// Things of these types become the keys and values of a kind of `Map`.
    fn join_entries(&mut self, kind: usize, entry: [Ty; 2]) {
        for (ty, to) in entry
            .into_iter()
            .zip([Slot::Key as fn(usize) -> Slot, Slot::Element])
        {
            self.join(to(self.kind(kind)), ty);
            self.check_fits(ty, to(self.kind(kind)), true);
        }
    }

    /// Goes through a call of a method of a `Map` or `Set`.
    fn walk_map_call(&mut self, it: &CallExpression<'a>, kind: usize, method: MapMethod) {
        if let Expression::StaticMemberExpression(member) = &it.callee {
            self.walk_keeper(&member.object);
        }
        if let Some(callback) = self.callback(it) {
            let key = self.slot(Slot::Key(kind));
            let value = match self.form(kind) {
                Form::Set => key,
                _ => self.slot(Slot::Element(kind)),
            };
            self.give(callback.function.node_id(), &[value, key]);
            self.enter_callback(callback.function, ListMethod::ForEach);
            return;
        }
        let slots = match method {
            MapMethod::Set => vec![Slot::Key(kind), Slot::Element(kind)],
            _ => vec![Slot::Key(kind)],
        };
        for (argument, slot) in it.arguments.iter().zip(slots) {
            match (argument.as_expression(), method) {
                (Some(argument), MapMethod::Set | MapMethod::Add) => self.flow(argument, slot),
                (Some(argument), _) => self.seek(argument, slot),
                (None, _) => {}
            }
        }
    }

    /// Goes through `collection.keys().next()`, which makes an object like a literal does.
    fn walk_first(&mut self, call: NodeId, object: &Expression<'a>, slot: Slot) {
        let Some(kind) = self.made(call) else {
            // Whatever the iterator is given to has the collection too.
            self.visit_expression(object);
            return;
        };
        self.walk_keeper(object);
        let item = self.slot(slot).join(Ty::UNDEFINED);
        for (name, ty) in FIRST.into_iter().zip([item, Ty::BOOLEAN]) {
            let name = self.literals.by_name[name];
            let field = Slot::Field(self.kind(kind), name);
            self.join(field, ty);
            self.check_fits(ty, field, true);
            self.value(self.kind(kind), name, Assigned::Known(ty.item_type()));
        }
        if self.is_checking {
            self.evaluated.push(self.kind(kind));
            let names = FIRST.map(|name| Given::Property(self.literals.by_name[name]));
            self.orders.push((self.kind(kind), names.to_vec()));
            self.firsts.push(kind);
        }
    }

    /// The elements of a list go to another one, so they are of the same kind.
    fn walk_spread(&mut self, from: &Expression<'a>, to: usize) {
        if self.walk_characters(from, Slot::Element(to)) {
            return;
        }
        let Some(list) = self.list(from) else {
            if !self.walk_generated_items(from, to) {
                self.walk_unknown(from, to);
            }
            return;
        };
        self.moved.insert(list);
        self.walk_keeper(from);
        self.either(Ty::instance(list), Ty::instance(to));
    }

    /// Notes that a list or collection is made, and checks what it holds.
    fn check_items(&mut self, kind: usize) {
        self.evaluated.push(kind);
        for slot in self.item_slots(kind) {
            let item = self.slot(slot);
            let is_uniform = item.only().is_some() || item.primitive().is_some();
            if self.form(kind) == Form::List && !is_uniform && self.turn(kind) {
                return;
            }
            if item == Ty::default() {
                self.drop_class(Some(kind));
            } else if self.kept(item).is_none()
                && item.class.is_some_and(|it| {
                    it < self.context.candidates.len() || self.can_open_literal(it)
                })
            {
                // It holds any value, and the objects that stand for its instances.
                self.hand_out(item);
            } else if self.kept(item).is_none() && !item.is_value() {
                // Its instances then go into an ordinary array, which hands them out.
                self.drop_class(Some(kind));
            }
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
                self.check_items(list);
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
        if self.form(kind) == Form::Record {
            self.walk_record(it, kind);
            return;
        }
        let literal = self.literals.by_node[&(self.module, it.node_id.get())];
        // The properties it has by then, and whether that is certain.
        let mut given: Vec<(usize, bool)> = Vec::new();
        let mut order = Vec::new();
        let mut texts: Vec<(usize, String)> = Vec::new();
        let mut held = Vec::new();
        // Whether something is spread whose type isn't known yet.
        let mut is_early = false;
        for part in parts {
            match part {
                Part::Property(name, value) => {
                    let name = self.literals.by_name[name];
                    let name = self.literals.field_of(literal, name);
                    texts.retain(|(other, _)| *other != name);
                    if let Expression::StringLiteral(it) = value.get_inner_expression() {
                        texts.extend(it.value.as_str().map(|text| (name, text.to_owned())));
                    }
                    held.push(self.ty(value));
                    // What a value contains can make kinds the same.
                    self.flow(value, Slot::Field(self.kind(kind), name));
                    if given.contains(&(name, false)) {
                        self.unordered.push((kind, name));
                    }
                    given.retain(|(other, _)| *other != name);
                    given.push((name, true));
                    order.push(Given::Property(name));
                }
                // These are dictionaries.
                Part::Computed(..) => {}
                Part::Spread(from) => {
                    let ty = self.ty(from);
                    is_early |= !self.is_checking && ty.class.is_none() && !ty.has_others();
                    if self.is_checking && std::env::var_os("DBGG").is_some() { eprintln!("SPREAD lit {literal} kind {kind} {ty:?} guessed {} unk {} only {:?} from {:?}", self.is_guessed(literal), self.spreads_unknown(literal, ty), ty.only(), if let Expression::Identifier(i) = from { i.name.as_str() } else {"-"}); } // DBG
                    if self.is_checking && self.spreads_unknown(literal, ty) {
                        self.visit_expression(from);
                        self.has_dropped = true;
                        self.dropped[self.context.candidates.len() + literal] = true;
                        continue;
                    }
                    self.walk_spread_object(from, kind, &mut given);
                    if let Some(from) = self.ty(from).class {
                        let names = self.names(self.kind(from)).unwrap_or_default();
                        texts.retain(|(name, _)| !names.contains(name));
                    }
                    order.extend(self.ty(from).class.map(Given::Spread));
                }
            }
        }
        let kind = self.kind(kind);
        let names = self.names(kind).filter(|_| !is_early);
        for name in names.unwrap_or_default() {
            let is_given = given.iter().find(|(other, _)| *other == name);
            if is_given.is_none_or(|(_, is_certain)| !is_certain) {
                self.join(Slot::Lacks(kind, name), Ty::UNDEFINED);
            }
            if is_given.is_none() {
                self.widen_lacking(Slot::Field(kind, name), Ty::UNDEFINED);
                self.value(kind, name, Assigned::Undefined);
            }
        }
        if self.is_checking {
            self.evaluated.push(kind);
            if let Some(literal) = self.literals.by_node.get(&(self.module, it.node_id.get())) {
                self.held.insert(*literal, held);
            }
            self.orders.push((kind, order.clone()));
            self.objects.push(Made {
                order,
                module: self.module,
                node: it.node_id.get(),
                kind,
                names: given.iter().map(|(name, _)| *name).collect(),
                is_certain: given.iter().all(|(_, is_certain)| *is_certain),
                texts,
            });
        }
    }

    /// The names that spreading an object or instance gives, by their numbers, and what holds them.
    fn spread_slots(&self, source: usize) -> Option<Vec<(usize, Slot)>> {
        if let Some(names) = self.names(source) {
            self.unsplit(source);
            let slots = names.into_iter().map(|it| (it, Slot::Field(source, it)));
            return Some(slots.collect());
        }
        let families = &self.context.families;
        if self.form(source) != Form::Class || families.below(source).count() != 1 {
            return None;
        }
        let root = families.root(source);
        let own = self.properties(source)?.into_iter().map(|field| {
            let (_, name) = families.fields(root)[field];
            Some((*self.literals.by_name.get(name)?, Slot::Field(root, field)))
        });
        own.collect()
    }

    /// What `Object.assign` reads of an object of type `from`, with the fields that it assigns
    /// of one of type `to` and whether the first can lack them. `None` if some are no fields.
    fn assigned_slots(&self, to: Ty, from: Ty) -> Option<Vec<AssignedSlot>> {
        let to = to.only().filter(|_| !to.undefined && !to.null)?;
        let to = self.kind(to);
        self.unsplit(to);
        let properties = self.spread_slots(from.only()?)?.into_iter();
        let slots = properties.map(|(name, from)| {
            let field = if let Some(names) = self.names(to) {
                names.contains(&name).then_some((to, name))?
            } else {
                let (families, candidates) = (&self.context.families, &self.context.candidates);
                candidates.get(to)?;
                let key = Key::Public(self.literals.names[name]);
                let mut all = families.line(to).chain(families.below(to));
                if all.any(|it| candidates[it].has_code(key)) {
                    return None;
                }
                let (field, may_lack) = families.field(candidates, to, key)?;
                (!may_lack).then_some((families.root(to), field))?
            };
            let is_lacked = match from {
                Slot::Field(kind, name) if kind >= self.context.candidates.len() => {
                    let is_lacked = self.slot(Slot::Lacks(kind, name)) != Ty::default();
                    let mut undefined = self.undefined.iter();
                    if is_lacked
                        && undefined.any(|it| self.kind(it.0) == self.kind(kind) && it.1 == name)
                    {
                        // Nothing tells whether it is lacked or `undefined`.
                        return None;
                    }
                    is_lacked
                }
                _ => false,
            };
            Some(AssignedSlot {
                name,
                from,
                to: field,
                is_lacked,
            })
        });
        slots.collect()
    }

    /// The type of `Object.assign(target, source)`, if that assigns fields.
    fn ty_of_assign(&self, it: &CallExpression<'a>) -> Option<Ty> {
        let (target, source) = object_assign(it)
            .filter(|_| self.is_global_call(it) && !self.context.changes.globals)?;
        let (to, from) = (self.ty(target), self.ty(source));
        if !self.is_checking && (to == Ty::default() || from == Ty::default()) {
            return Some(Ty::default());
        }
        self.assigned_slots(to, from).map(|_| to)
    }

    /// Goes through `Object.assign(target, source)`, if that assigns fields.
    fn walk_assign(&mut self, call: &CallExpression<'a>) -> bool {
        let Some((target, source)) = object_assign(call)
            .filter(|_| self.is_global_call(call) && !self.context.changes.globals)
        else {
            return false;
        };
        let (to, from) = (self.ty(target), self.ty(source));
        if !self.is_checking && (to == Ty::default() || from == Ty::default()) {
            self.walk(target);
            self.walk(source);
            return true;
        }
        let Some(slots) = self.assigned_slots(to, from) else {
            return false;
        };
        self.walk(target);
        self.walk(source);
        self.copied.extend(from.class);
        for it in &slots {
            let (kind, field) = (self.kind(it.to.0), it.to.1);
            self.note_assignment(None, kind, field);
            self.reassigned.insert((kind, field));
            if self.slot(Slot::Lacks(kind, field)) != Ty::default() {
                self.added.insert((kind, field));
            }
            let value = self.slot(it.from);
            self.join(Slot::Field(kind, field), value);
            if self.is_checking {
                if !self.fits(value, self.slot(Slot::Field(kind, field))) {
                    self.hand_out(value);
                }
                let expression = self.alloc(source);
                let property = Assigned::Property(expression, self.literals.names[it.name]);
                self.value(kind, field, property);
            }
        }
        if self.is_checking {
            let lacked = slots.iter().filter(|it| it.is_lacked);
            let names = lacked.map(|it| self.literals.names[it.name].to_owned());
            let names = names.collect();
            self.assigns.push((self.module, call.node_id.get(), names));
        }
        true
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
        let found = ty.only().and_then(|it| Some((it, self.spread_slots(it)?)));
        let Some((source, properties)) = found else {
            // Something this knows nothing of, or that isn't such an object.
            if self.is_checking {
                self.visit_expression(from);
                if ty == Ty::default() {
                    self.unknown.push(to);
                } else if self.record(from).is_none() || !self.turn(self.kind(to)) {
                    self.drop_class(Some(to));
                }
            } else {
                self.walk(from);
            }
            return;
        };
        self.walk(from);
        // `AddedProperties` copies what else an object of the same kind has.
        let is_same = given.is_empty() && !may_be_nothing && self.kind(source) == self.kind(to);
        if self.is_checking && !(is_same && self.form(source) == Form::Object) {
            self.copied.insert(source);
        }
        for (name, from_slot) in properties {
            let to = self.kind(to);
            self.has_property(to, name);
            let value = self.slot(from_slot);
            self.join(Slot::Field(to, name), value);
            // An instance has all of them.
            let is_lacked = match from_slot {
                Slot::Field(source, name) if source >= self.context.candidates.len() => {
                    self.slot(Slot::Lacks(source, name)) != Ty::default()
                }
                _ => false,
            };
            let may_lack = may_be_nothing || is_lacked;
            if may_be_nothing {
                self.join(Slot::Field(to, name), Ty::UNDEFINED);
                self.value(to, name, Assigned::Undefined);
            }
            let before = given.iter().position(|(other, _)| *other == name);
            if self.is_checking {
                if !self.fits(value, self.slot(Slot::Field(to, name))) {
                    self.hand_out(value);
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

    /// Adds a property that is read or assigned to a kind of object. None of its objects may have
    /// that so far, as with an option that no caller gives.
    fn note_property(&mut self, it: Property<'_, 'a>) {
        let count = self.context.candidates.len();
        let Key::Public(name) = it.key else {
            return;
        };
        let Some(&number) = self.literals.by_name.get(name) else {
            return;
        };
        let kind = self.ty(it.object).only().filter(|kind| *kind >= count);
        let Some(kind) = kind.filter(|kind| self.form(*kind) == Form::Object) else {
            return;
        };
        if self.is_split(kind) && self.field(it).is_some() {
            return;
        }
        // A parsed one can have properties that aren't declared.
        let mut parsed = self
            .literals
            .declared
            .values()
            .flat_map(|(first, declared)| {
                let parts = declared.parts().into_iter();
                parts.filter_map(|part| self.part_kind(*first, part))
            });
        if !is_inherited(name) && !parsed.any(|it| it == kind) {
            self.has_property(kind, number);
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
        self.note_idle(it);
        self.note_refused(it);
        if matches!(it.callee, Expression::Super(_)) {
            self.walk_super(it);
        } else if let Some(targets) = self.methods(it) {
            if let Some(property) = self.property(&it.callee) {
                let call = (it.node_id.get(), it.optional);
                self.walk_method_call(call, property, &it.arguments, &targets);
            }
        } else if let Some((kind, method)) = self.map_call(it) {
            self.walk_map_call(it, kind, method);
        } else if let Some((object, slot)) = self.first(it) {
            self.walk_first(it.node_id.get(), object, slot);
        } else if let Some((list, iterable)) = self.list_from(it) {
            self.walk_items(it.node_id.get(), iterable, Slot::Element(list));
            self.check_iterable(iterable, list);
            if self.is_checking {
                self.check_items(self.kind(list));
            }
        } else if self.ty_of_items(it).is_some() {
            self.walk_object_items(it);
        } else if let Some(list) = self.names_list(it) {
            walk::walk_call_expression(self, it);
            self.join(Slot::Element(list), Ty::STRING);
            if self.is_checking {
                self.check_items(self.kind(list));
            }
        } else if let Some((_, tuple)) = self.entries_list(it) {
            self.walk_entries_list(it, tuple);
        } else if let Some((ty, has_groups)) = self.split_list(it) {
            walk::walk_call_expression(self, it);
            let Some(list) = ty.class.or_else(|| self.made(it.node_id.get())) else {
                return;
            };
            self.join(Slot::Element(list), Ty::STRING);
            if ty.class.is_none() {
                return;
            }
            if has_groups {
                self.join(Slot::Element(list), Ty::UNDEFINED);
            }
            if self.is_checking {
                self.check_items(self.kind(list));
            }
        } else if let Some(matched) = self.matched(it) {
            self.walk_matched(it, &matched);
        } else if let Some((object, name)) = self.own_test(it)
            && let Some(record) = self.record(object)
            && self.names_entry(record, name)
        {
            self.walk(object);
            self.visit_expression(name);
        } else if self.walk_replacement(it) {
            // That goes through all of it.
        } else if let Some((list, method)) = self.list_call(it) {
            if let Expression::StaticMemberExpression(member) = &it.callee {
                match member.object.get_inner_expression() {
                    // No hole is left.
                    Expression::NewExpression(new)
                        if method == ListMethod::Fill && self.new_list(new).is_some() =>
                    {
                        self.walk_new_list(new, true);
                    }
                    _ => self.walk_keeper_of(&member.object, &member.property.name),
                }
            }
            self.note_species(it, method);
            if method.copies_elements() {
                self.moved.insert(list);
            }
            if let Some(callback) = self.callback(it) {
                self.walk_callback(it.node_id.get(), list, callback);
                return;
            }
            if let Some((callback, kind)) = self.given_function(it) {
                self.walk_given(it.node_id.get(), list, callback, kind);
                return;
            }
            if method == ListMethod::Join
                && let Some(targets) = self.element_texts(list)
            {
                self.walk_texts(it.node_id.get(), list, &targets);
            }
            if method.is_sort() && self.is_checking {
                // Instances have no text to sort by.
                let element = self.slot(Slot::Element(list));
                if !element.is_value() {
                    self.drop_class(element.class);
                    self.drop_class(Some(list));
                }
            }
            if method == ListMethod::Fill || !method.items(&it.arguments).is_empty() {
                self.changed.insert((list, ELEMENTS));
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
                        } else if method.is_search() {
                            self.seek(argument, Slot::Element(list));
                        } else if method.takes_elements()
                            || method == ListMethod::Concat
                            || method == ListMethod::With && index == 1
                            || index >= first_item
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
            self.walk_keeper(&argument.argument);
        } else if let Some((function, _)) = self.function(it) {
            self.note_generator(it.node_id.get(), function);
            self.pass_arguments(function, &it.arguments);
        } else if let Some((first, declared)) = self.parsed(it) {
            if let Some(text) = it.arguments.first().and_then(|it| it.as_expression()) {
                self.visit_expression(text);
            }
            self.walk_parsed(*first, declared);
            if self.is_checking {
                let node = it.node_id.get();
                self.parses.push((self.module, node));
            }
        } else if let Some((Some(kind), value)) = self.stringified(it) {
            self.walk(value);
            self.has_changed |= !std::mem::replace(&mut self.writes_json, true);
            if self.is_checking {
                self.written.push(kind);
            }
        } else if let Some((Some(kind), value)) = self.cloned(it) {
            self.walk(value);
            if self.is_checking {
                self.cloned.push(kind);
            }
        } else if self.is_print(it) {
            let first = it.arguments.first().and_then(Argument::as_expression);
            let is_format = match first {
                Some(Expression::StringLiteral(it)) => {
                    it.value.as_str().is_none_or(|it| it.contains('%'))
                }
                Some(it) => self.ty(it).only().is_none(),
                None => true,
            };
            for argument in &it.arguments {
                let Some(value) = argument.as_expression() else {
                    self.visit_argument(argument);
                    continue;
                };
                let kind = self.ty(value).only();
                match kind.map(|kind| (kind, self.form(kind))) {
                    // The value has everything that is printed.
                    Some((kind, _)) if self.is_boxable(kind) => self.visit_expression(value),
                    Some((kind, form))
                        if matches!(form, Form::List | Form::Record)
                            || form == Form::Object && !self.is_opened(kind)
                            || form == Form::Class
                                && !self.is_opened(kind)
                                && !(is_format && self.has_text_method(kind)) =>
                    {
                        self.walk(value);
                        if self.is_checking {
                            self.shown.push(kind);
                        }
                    }
                    _ => self.visit_expression(value),
                }
            }
        } else if let Some(argument) = array_test(it)
            && self.kept(self.ty(argument)).is_some()
            && self.is_global(&it.callee)
            && let Some(is_array) = self.has_form(argument, Form::List)
        {
            self.walk(argument);
            if self.is_checking {
                self.kept_tests
                    .push((self.module, it.node_id.get(), is_array));
            }
        } else if let Some(kind) = self.called_kind(it) {
            self.walk_function_call(it, kind);
        } else if let Some(record) = self.bare_record(it) {
            self.join(Slot::Key(record), Ty::TEXT);
            if self.is_checking {
                self.check_items(self.kind(record));
            }
        } else if let Some((record, from)) = self.record_from(it) {
            self.walk_record_from(record, from);
        } else if let Some((from, value)) = self.loose_entries(it) {
            self.walk_keeper(from);
            if self.is_checking {
                self.hand_out(value);
            }
        } else if self.walk_iterating_call(it) || self.walk_text_call(it) {
            // Those go through their arguments.
        } else {
            if let Some((object, name)) = self.own_test(it) {
                self.note_name(object, name, None);
            }
            self.uses_receiver(&it.callee);
            if self.is_fresh_assign(it) {
                for argument in &it.arguments {
                    self.visit_argument(argument);
                }
                return;
            }
            walk::walk_call_expression(self, it);
        }
    }

    /// Whether this is a member of what a global holds, not a variable.
    fn is_global(&self, it: &Expression<'a>) -> bool {
        matches!(it, Expression::StaticMemberExpression(member)
            if matches!(&member.object, Expression::Identifier(id) if self.symbol(id).is_none()))
    }

    /// The kind of list that a function returns whose results `flatMap` joins.
    fn flat_result(&self, value: Ty) -> Option<usize> {
        let is_nullish = value.null || value.undefined;
        let list = value.only().filter(|_| !is_nullish);
        list.filter(|list| self.form(*list) == Form::List)
    }

    /// Goes through a function that a method of a list calls.
    fn walk_callback(&mut self, call: NodeId, list: usize, callback: Callback<'_, 'a>) {
        let Callback {
            method, function, ..
        } = callback;
        let place = (self.module, function.node_id());
        let result = Slot::Result(place);
        let element = self.slot(Slot::Element(list));
        if method.is_reduction() {
            match callback.initial {
                Some(initial) => self.flow(initial, result),
                None => self.join(result, element),
            }
            self.check_fits(element, result, callback.initial.is_none());
        }
        let given = self.given_by(method, list, self.slot(result));
        self.give(function.node_id(), &given);
        self.enter_callback(function, method);
        let value = self.slot(result);
        let value = self.awaited_from(function, value);
        if method == ListMethod::FlatMap {
            match (self.made(call), self.flat_result(value)) {
                (Some(mapped), Some(list)) => {
                    self.either(Ty::instance(list), Ty::instance(mapped));
                    if self.is_checking {
                        self.check_items(self.kind(mapped));
                    }
                }
                (mapped, _) if self.is_checking => {
                    self.drop_class(mapped);
                    self.drop_class(value.class);
                }
                _ => {}
            }
            return;
        }
        if method != ListMethod::Map {
            return;
        }
        if let Some(mapped) = self.made(call) {
            self.widen(Slot::Element(mapped), value);
            let given = match function {
                Expression::ArrowFunctionExpression(it) => it.body.as_expression(),
                _ => None,
            };
            let given = match given {
                Some(it) => Assigned::Value(self.alloc(it)),
                None => Assigned::Known(value.item_type()),
            };
            self.element_value(mapped, given);
            let mapped = self.kind(mapped);
            self.check_fits(value, Slot::Element(mapped), true);
            if self.is_checking {
                self.check_items(mapped);
            }
        } else if self.is_checking {
            // The array holds any values.
            self.hand_out(value);
        }
    }

    /// What a method of a list passes to its function. `last` is what `reduce` has so far.
    fn given_by(&self, method: ListMethod, list: usize, last: Ty) -> Vec<Ty> {
        let element = self.slot(Slot::Element(list));
        match method {
            method if method.is_sort() => vec![element, element],
            method if method.is_reduction() => {
                vec![last, element, Ty::NUMBER, Ty::instance(list)]
            }
            method if method.visits_holes() => {
                vec![element.join(Ty::UNDEFINED), Ty::NUMBER, Ty::instance(list)]
            }
            _ => vec![element, Ty::NUMBER, Ty::instance(list)],
        }
    }

    /// Gives the parameters of a function that only a list's or collection's method calls values of
    /// these types.
    fn give(&mut self, function: NodeId, given: &[Ty]) {
        let place = (self.module, function);
        if self.is_checking {
            self.callbacks.push(place);
        }
        let parameters = self.direct(place).map_or(&[][..], Direct::parameters);
        for (parameter, ty) in parameters.iter().zip(given.iter().copied()) {
            let variable = (self.module, *parameter);
            let slot = Slot::Variable(variable);
            if self.is_tracked(variable) {
                self.join(slot, ty);
            }
            self.check_fits(ty, slot, true);
        }
    }

    /// If `is_given`, checks that what has type `ty` stays an instance in `slot`.
    fn check_fits(&mut self, ty: Ty, slot: Slot, is_given: bool) {
        if is_given {
            self.check_fits_in(ty, self.slot(slot));
        }
    }

    /// The same for something that isn't in a slot but has type `to`.
    fn check_fits_in(&mut self, ty: Ty, to: Ty) {
        if self.is_checking && !self.fits(ty, to) {
            if self.kept(ty).is_none() {
                // It is any value already.
                self.hand_out(ty);
            } else {
                self.drop_class(ty.class);
            }
        }
    }

    /// Goes through the body of a function that a method of a list calls.
    fn enter_callback(&mut self, it: &Expression<'a>, method: ListMethod) {
        let results = method.callback().map_or(Results::Value, |(_, it)| it);
        self.enter_closure(it, results);
    }

    /// Goes through the body of a function without an object, which doesn't use its own `this`.
    /// Its caller does `results` with what it returns.
    fn enter_closure(&mut self, it: &Expression<'a>, results: Results) {
        let id = it.node_id();
        let function = self.function.replace(id);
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
        // A direct function keeps the result while it leaves statements that are closures.
        let function = own.filter(|place| {
            let direct = self.direct(*place);
            !self.is_guarded || direct.is_some_and(Direct::keeps_result)
        });
        match (function, argument) {
            (Some(function), Some(argument))
                if !self.is_guarded
                    && self.direct(function).is_some_and(Direct::is_async)
                    && let Some(result) = self.awaited_promise(self.ty(argument)) =>
            {
                // It waits for the promise.
                self.widen(Slot::Result(function), result);
                self.walk_promised(argument, result);
                self.check_fits(result, Slot::Result(function), true);
            }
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

    /// Goes through a call that runs one of several methods of candidates, and may be an
    /// optional one.
    fn walk_method_call(
        &mut self,
        (call, is_optional): (NodeId, bool),
        property: Property<'_, 'a>,
        arguments: &[Argument<'a>],
        targets: &[Target<'a>],
    ) {
        if !matches!(property.object, Expression::Super(_)) {
            self.walk(property.object);
        }
        self.run_methods((call, is_optional), property, arguments, targets);
    }

    /// The same without the object.
    fn run_methods(
        &mut self,
        (call, is_optional): (NodeId, bool),
        property: Property<'_, 'a>,
        arguments: &[Argument<'a>],
        targets: &[Target<'a>],
    ) {
        let ty = self.canonical(self.ty_of_results(property, is_optional, targets));
        self.note_known_use(property.object);
        // Calling them directly isn't enough then.
        let mut is_dispatched = targets.len() > 1;
        if self.is_checking && !matches!(property.object, Expression::Super(_)) {
            let class = self.ty(property.object).only();
            let lacking = self.lacking(property, is_optional);
            is_dispatched |= lacking.is_some();
            let is_wrong = match lacking {
                Some(Lacking::Mixed) => true,
                Some(Lacking::Field(_)) => {
                    let field = self.ty_of_lacking(property);
                    field.class.is_some() && !self.fits(field, ty)
                }
                _ => false,
            };
            // No instance gets there if nothing makes one.
            let is_dead = class.is_some_and(|it| !self.is_made(it));
            is_dispatched |= targets.is_empty();
            if targets.is_empty() && !is_dead || is_wrong {
                self.drop_class(class);
            }
            if let (Some(class), Some(lacking)) = (class, lacking)
                && lacking != Lacking::Throws
            {
                let root = self.context.families.root(class);
                self.others.push((self.module, call, root, lacking));
            }
        }
        for target in targets {
            let place = self.place(target.owner, target.function);
            self.note_called(target);
            self.note_generator(call, place);
            self.pass_arguments(place, arguments);
            let count = self.direct(place).map_or(0, Direct::count);
            let has_rest = self.direct(place).is_some_and(|it| it.rest().is_some());
            let others = if has_rest { arguments.len() } else { count };
            for argument in arguments.iter().skip(others) {
                is_dispatched = true;
                match argument {
                    Argument::SpreadElement(it) => self.visit_spread_element(it),
                    it => self.walk(it.to_expression()),
                }
            }
            self.note_call(call, place);
            let result = self.slot(Slot::Result(place));
            // What some of the methods return can be an instance where others return something else.
            if self.is_checking && result.class.is_some() && !self.fits(result, ty) {
                if self.kept(ty).is_some() {
                    self.drop_class(result.class);
                } else {
                    self.hand_out(result);
                }
            }
        }
        if targets.is_empty() {
            for argument in arguments.iter().filter_map(|it| it.as_expression()) {
                self.visit_expression(argument);
            }
        }
        if self.is_checking && is_dispatched {
            self.note_dispatch(call, targets);
        }
    }

    /// Notes that something calls a method.
    fn note_called(&mut self, target: &Target<'a>) {
        let place = self.place(target.owner, target.function);
        let mut called = self.called.iter();
        if !called.any(|(class, it)| self.place(*class, it) == place) {
            self.called.push((target.owner, target.function));
            self.has_changed = true;
        }
    }

    fn note_dispatch(&mut self, call: NodeId, targets: &[Target<'a>]) {
        let targets = targets.iter();
        let targets = targets
            .map(|it| (it.classes.clone(), self.place(it.owner, it.function)))
            .collect();
        self.dispatches.push((self.module, call, targets));
    }

    /// Goes through a `super(…)`, which only a constructor's first statement can be.
    fn walk_super(&mut self, it: &CallExpression<'a>) {
        let families = &self.context.families;
        let class = self.this.filter(|class| {
            let constructor = self.context.candidates[*class].constructor;
            let call = constructor.and_then(super_call);
            call.is_some_and(|(_, call, _)| call == it.node_id.get())
        });
        if let Some(class) = class
            && self.context.candidates[class].native.is_some()
        {
            if can_give_error(&it.arguments) {
                self.give_error(class, &it.arguments);
                if self.is_checking {
                    let call = (self.module, it.node_id.get(), class);
                    self.super_calls.push(call);
                }
            } else {
                if self.is_checking {
                    self.drop_class(Some(class));
                }
                walk::walk_arguments(self, &it.arguments);
            }
            return;
        }
        if let Some(class) = class
            && self.context.candidates[class].is_emitter
            && emitters::can_give(&it.arguments)
        {
            self.give_emitter(
                class,
                it.arguments.first().and_then(Argument::as_expression),
            );
            if self.is_checking {
                let call = (self.module, it.node_id.get(), class);
                self.super_calls.push(call);
            }
            return;
        }
        if let Some(class) = class
            && let Some(form) = self.context.candidates[class].keeps
            && kept::can_give(form, &it.arguments)
        {
            self.give_kept(it.node_id.get(), class, &it.arguments);
            if self.is_checking {
                let call = (self.module, it.node_id.get(), class);
                self.super_calls.push(call);
            }
            return;
        }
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
        } else if self
            .context
            .families
            .emitter(&self.context.candidates, class)
            .is_some()
        {
            self.give_emitter(class, arguments.first().and_then(Argument::as_expression));
        } else if self
            .context
            .families
            .keeper(&self.context.candidates, class)
            .is_some()
        {
            self.give_kept(call, class, arguments);
        } else {
            self.give_error(class, arguments);
        }
    }

    /// Goes through what `Error` gets for an instance of `class`.
    fn give_error(&mut self, class: usize, arguments: &[Argument<'a>]) {
        for argument in arguments.iter().filter_map(Argument::as_expression) {
            self.visit_expression(argument);
        }
        let families = &self.context.families;
        let root = families.root(class);
        let is_error = families.native(&self.context.candidates, class).is_some();
        let message = families.slot(root, Key::Public(errors::MESSAGE));
        if let Some(message) = message.filter(|_| is_error) {
            self.join(Slot::Field(root, message), Ty::STRING);
            self.value(root, message, Assigned::Known(Type::String));
        }
    }

    /// Something gets the object of a member expression, not only the property.
    fn uses_receiver(&mut self, expression: &Expression<'a>) {
        let object = match expression.get_inner_expression() {
            Expression::ChainExpression(it) => match &it.expression {
                ChainElement::StaticMemberExpression(it) => &it.object,
                ChainElement::ComputedMemberExpression(it) => &it.object,
                ChainElement::PrivateFieldExpression(it) => {
                    self.checks_private(&it.field);
                    &it.object
                }
                _ => return,
            },
            Expression::StaticMemberExpression(it) => &it.object,
            Expression::ComputedMemberExpression(it) => &it.object,
            Expression::PrivateFieldExpression(it) => {
                if !self.is_field_of_opened(it) {
                    self.checks_private(&it.field);
                }
                &it.object
            }
            _ => return,
        };
        if self.is_checking {
            self.use_as_value(object, self.ty(object));
        }
    }

    fn walk_new(&mut self, it: &NewExpression<'a>) {
        let Some(class) = self.constructed(it) else {
            if self.constructs_nothing(it) {
                self.valueless.insert((self.module, it.node_id.get()));
            }
            match self.new_collection(it) {
                Some((kind, form)) => {
                    let from = it.arguments.first().and_then(|it| it.as_expression());
                    self.walk_new_collection(it.node_id.get(), from, kind, form);
                }
                None if self.walk_iterating_new(it) || self.walk_executor(it) => {}
                None => self.walk_new_list(it, false),
            }
            return;
        };
        self.note_constructed(class);
        if self.is_checking && self.has_other_prototype(class) {
            self.drop_class(Some(class));
        }
        if self.is_checking {
            self.made.push((self.module, it.node_id.get(), class));
        }
        self.run_constructor(it.node_id.get(), class, &it.arguments);
    }

    /// Goes through a `new Promise(…)` whose function needs no object. Returns whether it is one.
    fn walk_executor(&mut self, it: &NewExpression<'a>) -> bool {
        let Some((_, callback)) = executor(it) else {
            return false;
        };
        let id = callback.function.node_id();
        if !self
            .direct((self.module, id))
            .is_some_and(Direct::is_callback)
        {
            return false;
        }
        if self.walk_settler(it) {
            return true;
        }
        self.give(id, &[Ty::OTHER, Ty::OTHER]);
        self.enter_callback(callback.function, callback.method);
        true
    }

    /// Something makes instances of a class.
    fn note_constructed(&mut self, class: usize) {
        if self.constructed.contains(&class) {
            return;
        }
        self.constructed.push(class);
        self.has_changed = true;
        self.known.borrow_mut().clear();
        if self
            .context
            .families
            .emitter(&self.context.candidates, class)
            .is_some()
            && !self.open(class)
        {
            self.drop_class(Some(class));
        }
        for class in self.context.families.line(class) {
            if !self.used.contains(&class) {
                self.used.push(class);
            }
        }
    }

    fn note_call(&mut self, call: NodeId, function: FunctionPlace) {
        if self.is_checking {
            self.calls.push((self.module, call, function));
        }
    }

    fn pass_arguments(&mut self, function: FunctionPlace, arguments: &[Argument<'a>]) {
        let direct = self.direct(function);
        let parameters = direct.map_or(&[][..], Direct::parameters);
        for (index, parameter) in parameters.iter().enumerate() {
            let slot = Slot::Variable((function.0, *parameter));
            if let Some(rest) = direct.and_then(Direct::made_rest)
                && index + 1 == parameters.len()
            {
                let others = arguments.get(index..).unwrap_or_default();
                if let Some(list) = self.made_in(function.0, rest.list) {
                    self.pass_rest(list, rest, others);
                    self.join(slot, Ty::instance(list));
                    continue;
                }
                // These go into an ordinary array.
                for argument in arguments.iter().skip(index) {
                    self.visit_argument(argument);
                }
                self.join(slot, Ty::OTHER);
                continue;
            }
            match arguments.get(index).and_then(|it| it.as_expression()) {
                Some(argument) => self.flow(argument, slot),
                None => self.join(slot, Ty::UNDEFINED),
            }
        }
    }

    /// Goes through the arguments that a call gives a rest parameter, which are the elements of
    /// `list`.
    fn pass_rest(&mut self, list: usize, rest: Rest, arguments: &[Argument<'a>]) {
        for argument in arguments {
            match argument {
                Argument::SpreadElement(it) if self.list(&it.argument).is_some() => {
                    self.walk_spread(&it.argument, list);
                }
                Argument::SpreadElement(it) => self.walk_unknown(&it.argument, list),
                it => self.flow(it.to_expression(), Slot::Element(list)),
            }
        }
        if self.is_checking {
            let element = self.slot(Slot::Element(self.kind(list)));
            let is_kept = self.kept(element).is_some();
            // Without instances an array does as well, and none is better still.
            if is_kept || element.primitive().is_some() && !rest.is_slice {
                self.check_items(self.kind(list));
            } else {
                self.drop_class(Some(list));
            }
        }
    }

    /// Goes through an assignment or update `call` of a property that has setters. `read` is the
    /// member expression, if that is read too. `value` is what is assigned, if that is an
    /// expression, and its type otherwise.
    fn walk_setters(
        &mut self,
        (call, read): (NodeId, Option<NodeId>),
        member: Property<'_, 'a>,
        setters: &[Target<'a>],
        value: Result<&Expression<'a>, Ty>,
    ) {
        let class = self.ty(member.object).only();
        match read.map(|read| (read, self.getters(member))) {
            Some((read, Some(getters))) => {
                let getter = member.getter().unwrap_or(member);
                self.walk_method_call((read, false), getter, &[], &getters);
            }
            Some((_, None)) => {
                self.drop_class(class);
                return;
            }
            None => self.walk(member.object),
        }
        for target in setters {
            let place = self.place(target.owner, target.function);
            self.note_called(target);
            let parameters = self.direct(place).map_or(&[][..], Direct::parameters);
            if let Some(parameter) = parameters.first() {
                let slot = Slot::Variable((place.0, *parameter));
                match value {
                    Ok(value) => self.flow(value, slot),
                    Err(ty) => self.join(slot, ty),
                }
            }
            self.note_call(call, place);
        }
        if !self.is_checking {
            return;
        }
        let setter = member.setter().unwrap_or(member);
        if setters.is_empty() || self.lacking(setter, false).is_some() {
            self.drop_class(class);
        }
        if setters.len() > 1 {
            self.note_dispatch(call, setters);
        }
    }

    fn walk_assignment(&mut self, it: &AssignmentExpression<'a>) {
        // The logical ones assign the right side or nothing.
        let is_plain = it.operator == AssignmentOperator::Assign || it.operator.is_logical();
        if let Some(member) = self.target(&it.left)
            && let Some(setters) = self.setters(member)
        {
            if self.is_checking && it.operator.is_logical() {
                // Not lowered for what a getter returns.
                let left = it.left.as_simple_assignment_target();
                let left = left.map_or(Ty::OTHER, |left| self.ty_of_updated(left));
                if self.union(left).is_some() {
                    self.drop_class(left.class);
                }
            }
            let is_read = it.operator != AssignmentOperator::Assign;
            let nodes = (it.node_id.get(), is_read.then(|| it.left.node_id()));
            if is_plain {
                self.walk_setters(nodes, member, &setters, Ok(&it.right));
            } else {
                let ty = self.ty_of_compound(it);
                self.walk_setters(nodes, member, &setters, Err(ty));
                self.visit_expression(&it.right);
            }
            return;
        }
        if let Some(member) = self.target(&it.left)
            && self.walk_member(member)
        {
            if let Some((class, field)) = self.field(member) {
                self.note_changed(member, class);
                self.note_assignment(Some(member.object), class, field);
                self.note_reassigned(member, class, field);
                if self.slot(Slot::Lacks(class, field)) != Ty::default() {
                    self.added.insert((class, field));
                }
            }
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
                None if let Some(record) = self.record(member.object)
                    && self.is_entry(member) =>
                {
                    self.assign_element(it, record, is_plain);
                }
                None if it.operator == AssignmentOperator::Assign
                    && member.key == Key::Public("length")
                    && let Some(list) = self.list_with(member.object, "length") =>
                {
                    self.assign_length(&it.right, list);
                }
                None => {
                    let given = if is_plain {
                        self.ty(&it.right)
                    } else {
                        self.ty_of_compound(it)
                    };
                    self.assigns_other(member, given);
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
                    self.assign_element(it, list, true);
                }
            }
            AssignmentTarget::ComputedMemberExpression(member)
                if !is_plain && let Some(list) = self.updates(member) =>
            {
                self.walk_element(member);
                self.assign_element(it, list, false);
            }
            _ => {
                let right = if is_plain {
                    self.ty(&it.right)
                } else {
                    self.ty_of_compound(it)
                };
                self.given_target = Some(right);
                walk::walk_assignment_expression(self, it);
            }
        }
    }

    /// An assignment gives a list or dictionary an element.
    fn assign_element(&mut self, it: &AssignmentExpression<'a>, list: usize, is_plain: bool) {
        let slot = Slot::Element(list);
        self.changed.insert((list, ELEMENTS));
        self.moved.insert(list);
        self.may_leave_holes(list);
        if is_plain {
            self.flow(&it.right, slot);
            return;
        }
        let ty = self.ty_of_compound(it);
        self.widen(slot, ty);
        let assignment = self.alloc(it);
        self.element_value(list, Assigned::Compound(assignment));
        self.visit_expression(&it.right);
        if self.is_checking && !self.slot(slot).is_value() {
            self.drop_class(Some(list));
        }
    }

    /// An assignment gives a list a length.
    fn assign_length(&mut self, length: &Expression<'a>, list: usize) {
        self.changed.insert((list, ELEMENTS));
        if !matches!(length, Expression::NumericLiteral(it) if it.value == 0.0) {
            self.may_leave_holes(list);
        }
        self.visit_expression(length);
        if self.is_checking && self.ty(length) != Ty::NUMBER {
            self.drop_class(Some(list));
        }
    }

    fn may_leave_holes(&mut self, list: usize) {
        if self.form(list) == Form::List {
            self.join(Slot::Element(list), Ty::UNDEFINED);
        }
    }

    /// The list of Numbers or values of which something reads and assigns an element.
    fn updates(&self, it: &ComputedMemberExpression<'a>) -> Option<usize> {
        let list = self.element(it)?;
        let element = self.slot(Slot::Element(list));
        (element == Ty::default() || element.is_value()).then_some(list)
    }

    /// Whether a property that something gives an instance could be a field, as if the class
    /// assigned it. TypeScript leaves out `source?: Node;` for targets before ES2022.
    fn can_grow(&self, class: usize, name: &str) -> bool {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        let key = Key::Public(name);
        class < candidates.len()
            && candidates[class].class.is_some()
            && families.native(candidates, class).is_none()
            && !self.inherits_from_emitter(class, name)
            && families
                .keeper(candidates, class)
                .and_then(|it| candidates[it].keeps)
                .is_none_or(|form| !kept::is_inherited(form, name))
            && !is_inherited(name)
            && !self.context.named_writes.may_be_inherited(name)
            && families
                .line(class)
                .all(|it| !candidates[it].has_code(key) && candidates[it].field(key).is_none())
            && families.below(class).all(|it| {
                !candidates[it].has_code(key)
                    && candidates[it]
                        .field(key)
                        .is_none_or(|field| candidates[it].is_late(field))
            })
    }

    /// Starts again, with a field `name` in `class`.
    fn grow(&mut self, class: usize, name: &'a str) {
        self.grown.push((class, name));
        self.has_dropped = true;
    }

    /// Something assigns a property that isn't a field, like `length`.
    fn assigns_other(&mut self, it: Property<'_, 'a>, given: Ty) {
        if let Key::Public(name) = it.key {
            if let Some(class) = self.ty(it.object).only()
                && self.can_grow(class, name)
            {
                if self.is_checking {
                    self.grow(class, name);
                }
                return;
            }
            self.note_written(name, given);
        }
        if self.is_checking {
            let ty = self.ty(it.object);
            if let Key::Public(name) = it.key {
                self.note_assigned(it.object, name);
                self.use_as_value(it.object, ty);
            } else {
                // It is one of a private method, which throws.
                self.drop_class(ty.class);
            }
        }
    }

    fn walk_update(&mut self, it: &UpdateExpression<'a>) {
        let ty = self.ty_of_updated(&it.argument);
        let ty = Ty::numeric(None, ty, ty);
        if let Some(member) = self.updated(&it.argument)
            && let Some(setters) = self.setters(member)
        {
            let nodes = (it.node_id.get(), Some(it.argument.node_id()));
            self.walk_setters(nodes, member, &setters, Err(ty));
            return;
        }
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &it.argument {
            if let Some(symbol) = self.symbol(id) {
                self.join(Slot::Variable(symbol), ty);
            }
        } else if let SimpleAssignmentTarget::ComputedMemberExpression(member) = &it.argument
            && let Some(list) = self.updates(member)
        {
            self.walk_element(member);
            self.changed.insert((list, ELEMENTS));
            self.may_leave_holes(list);
            self.join(Slot::Element(list), ty);
        } else if let Some(member) = self.updated(&it.argument)
            && self.walk_member(member)
        {
            if let Some((class, field)) = self.field(member) {
                self.note_changed(member, class);
                self.note_assignment(Some(member.object), class, field);
                self.note_reassigned(member, class, field);
                if self.slot(Slot::Lacks(class, field)) != Ty::default() {
                    self.added.insert((class, field));
                }
                self.join(Slot::Field(class, field), ty);
                let update = self.alloc(it);
                self.value(class, field, Assigned::Update(update));
            } else if let Some(record) = self.record(member.object)
                && self.is_entry(member)
            {
                self.join(Slot::Element(record), ty);
                if self.is_checking && !self.slot(Slot::Element(record)).is_value() {
                    self.drop_class(Some(record));
                }
            } else {
                self.assigns_other(member, ty);
            }
        } else {
            self.given_target = Some(ty);
            walk::walk_update_expression(self, it);
        }
    }

    /// Goes through a declaration whose pattern gives variables the properties of `object`.
    fn take_apart(&mut self, taken: &[Taken<'_, 'a>], object: &Expression<'a>, is_array: bool) {
        let ty = self.ty(object);
        let class = ty.only();
        if is_array {
            self.take_elements(taken, object, ty);
            return;
        }
        if class.is_some() {
            self.walk(object);
        } else {
            self.visit_expression(object);
        }
        for it in taken {
            self.boxes.read.insert(it.name);
            let slot = Slot::Variable((self.module, it.symbol));
            let is_tracked = self.is_tracked((self.module, it.symbol));
            let property = Property {
                object,
                key: Key::Public(it.name),
            };
            self.note_property(property);
            if it.default.is_none()
                && let Some(getters) = self.getters(property)
            {
                let getter = property.getter().unwrap_or(property);
                let value = self.ty_of_results(getter, false, &getters);
                if is_tracked {
                    self.join(slot, value);
                }
                self.run_methods((it.node, false), getter, &[], &getters);
                let is_same = is_tracked && self.fits(value, self.slot(slot));
                if self.is_checking && !is_same {
                    self.hand_out(value);
                }
            } else if let Some((class, field)) = self.field(property) {
                let mut value = self.slot(Slot::Field(class, field));
                if it.default.is_some() && self.is_checking && !value.undefined {
                    self.doubts.push((class, field));
                }
                if it.default.is_some() {
                    value.undefined = false;
                }
                if is_tracked {
                    self.join(slot, value);
                }
                self.may_lack(property);
                let is_same = is_tracked && self.fits(value, self.slot(slot));
                if self.is_checking && !is_same {
                    self.hand_out(value);
                }
            } else if self.is_entry(property) {
                let mut value = self.ty_of_member(Some(property));
                if it.default.is_some() {
                    value.undefined = false;
                }
                if is_tracked {
                    self.join(slot, value);
                }
                let is_same = is_tracked && self.fits(value, self.slot(slot));
                if self.is_checking && !is_same {
                    self.hand_out(value);
                }
            } else if let Some(class) = class {
                if self.is_checking {
                    self.lacking.push(class);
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

    /// The same for a pattern of an array.
    fn take_elements(&mut self, taken: &[Taken<'_, 'a>], object: &Expression<'a>, ty: Ty) {
        if self.array_kind(ty).is_some() {
            self.walk(object);
        } else {
            self.visit_iterable(object, false);
        }
        self.give_elements(taken, ty);
    }

    /// The kind of list or tuple that values of this type are.
    fn array_kind(&self, ty: Ty) -> Option<usize> {
        ty.only()
            .filter(|kind| matches!(self.form(*kind), Form::List | Form::Tuple))
    }

    /// Gives variables the elements of an array of this type.
    fn give_elements(&mut self, taken: &[Taken<'_, 'a>], ty: Ty) {
        let kind = self.array_kind(ty);
        self.indexed.extend(kind);
        for it in taken {
            if it.rest.is_some() {
                self.listed.extend(kind);
            }
            let variable = (self.module, it.symbol);
            let slot = Slot::Variable(variable);
            let index = INDEXES.iter().position(|name| *name == it.name);
            let element = kind.zip(index);
            let element = match it.rest {
                // It is another list of the same kind.
                Some(_) => kind
                    .filter(|kind| self.form(*kind) == Form::List)
                    .map(|kind| (Ty::instance(kind), Slot::Element(kind))),
                None => element.and_then(|(kind, index)| self.element_of(kind, index)),
            };
            if let Some((mut value, from)) = element {
                if it.default.is_some() {
                    value.undefined = false;
                }
                let is_tracked = self.is_tracked(variable);
                if is_tracked {
                    self.join(slot, value);
                }
                let is_same = is_tracked && self.fits(value, self.slot(slot));
                if self.is_checking && !is_same {
                    self.hand_out(value);
                }
                debug_assert!(!matches!(from, Slot::Variable(_)));
            } else if ty != Ty::default() {
                if self.is_checking {
                    self.drop_class(kind);
                }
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
            self.use_as_value(it, self.ty(it));
        }
        self.walk(it);
    }

    fn visit_throw_statement(&mut self, it: &ThrowStatement<'a>) {
        let count = self.context.candidates.len();
        let class = self.ty(&it.argument).only();
        self.boxes
            .thrown
            .extend(class.filter(|class| *class < count));
        walk::walk_throw_statement(self, it);
    }

    fn visit_switch_statement(&mut self, it: &SwitchStatement<'a>) {
        let ty = self.ty(&it.discriminant);
        self.note_compared(ty, ty);
        walk::walk_switch_statement(self, it);
    }

    /// Something in a pattern or an update.
    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        let given = self.given_target.take().unwrap_or(Ty::OTHER);
        self.note_target(it, given);
        if let SimpleAssignmentTarget::StaticMemberExpression(it) = it {
            self.note_assigned(&it.object, it.property.name.as_str());
        }
        walk::walk_simple_assignment_target(self, it);
    }

    /// Whatever the pattern takes apart may hold an instance.
    fn visit_binding_property(&mut self, it: &BindingProperty<'a>) {
        if let PropertyKey::StaticIdentifier(it) = &it.key {
            self.boxes.read.insert(it.name.as_str());
        }
        walk::walk_binding_property(self, it);
    }

    fn visit_assignment_target_property_property(
        &mut self,
        it: &AssignmentTargetPropertyProperty<'a>,
    ) {
        if let PropertyKey::StaticIdentifier(it) = &it.name {
            self.boxes.read.insert(it.name.as_str());
        }
        walk::walk_assignment_target_property_property(self, it);
    }

    fn visit_assignment_target_property_identifier(
        &mut self,
        it: &AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.boxes.read.insert(it.binding.name.as_str());
        walk::walk_assignment_target_property_identifier(self, it);
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if let Some(symbol) = self.symbol(it)
            && let Some(class) = self.by_symbol.get(&symbol)
        {
            self.use_class(it.node_id.get(), *class);
        }
    }

    fn visit_super(&mut self, _: &Super) {
        if self.is_checking {
            self.drop_class(self.this);
        }
    }

    /// One in an array or a list of arguments, which goes through the value.
    fn visit_spread_element(&mut self, it: &SpreadElement<'a>) {
        self.visit_iterable(&it.argument, false);
    }

    fn visit_object_property_kind(&mut self, it: &ObjectPropertyKind<'a>) {
        match it {
            ObjectPropertyKind::SpreadProperty(it) => self.visit_expression(&it.argument),
            it => walk::walk_object_property_kind(self, it),
        }
    }

    fn visit_yield_expression(&mut self, it: &YieldExpression<'a>) {
        match &it.argument {
            Some(argument) if it.delegate => self.walk_delegated(argument),
            argument => self.walk_yielded(argument.as_ref()),
        }
    }

    /// Exporting a variable doesn't use its value.
    fn visit_export_specifier(&mut self, _: &ExportSpecifier<'a>) {}

    fn visit_private_in_expression(&mut self, it: &PrivateInExpression<'a>) {
        self.checks_private(&it.left);
        walk::walk_private_in_expression(self, it);
    }

    fn visit_decorator(&mut self, it: &Decorator<'a>) {
        self.uses_receiver(&it.expression);
        walk::walk_decorator(self, it);
    }

    fn visit_tagged_template_expression(&mut self, it: &TaggedTemplateExpression<'a>) {
        self.uses_receiver(&it.tag);
        self.visit_expression(&it.tag);
        for value in &it.quasi.expressions {
            self.visit_expression(value);
        }
    }

    fn visit_template_literal(&mut self, it: &TemplateLiteral<'a>) {
        for value in &it.expressions {
            self.visit_primitive(value, true);
        }
    }

    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        let operator = it.operator;
        if operator.is_arithmetic() || operator.is_bitwise() || operator.is_compare() {
            self.visit_primitive(&it.left, false);
            self.visit_primitive(&it.right, false);
        } else {
            walk::walk_binary_expression(self, it);
        }
    }

    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        self.note_name(&it.object, &it.expression, self.dictionary(it));
        walk::walk_computed_member_expression(self, it);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        let symbol = it.id.as_ref().and_then(|id| id.symbol_id.get());
        let is_candidate = |symbol| self.by_symbol.contains_key(&(self.module, symbol));
        if symbol.is_some_and(is_candidate) {
            // `pass` goes through what is used of it.
            return;
        }
        if self.is_checking
            && let Some(heritage) = &it.heritage
            && let Expression::Identifier(id) = &heritage.expression
            && let Some(symbol) = self.symbol(id)
        {
            // Its instances are objects, so those of the class that it extends have to be too.
            self.drop_class(self.by_symbol.get(&symbol).copied());
        }
        let this = self.this.take();
        let receiver = self.receiver.take();
        let function = self.function.take();
        let results = std::mem::replace(&mut self.results, Results::Value);
        walk::walk_class(self, it);
        self.receiver = receiver;
        self.this = this;
        self.function = function;
        self.results = results;
    }

    /// Of a struct, only a constructor knows it, by the class of `this`.
    fn visit_new_target(&mut self, _: &NewTarget) {
        self.drop_class(self.this);
    }

    fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
        self.is_method = true;
        walk::walk_method_definition(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, _: ScopeFlags) {
        let this = self.this.take();
        let receiver = self.receiver.take();
        let is_method = std::mem::take(&mut self.is_method);
        let has_own_this = std::mem::replace(&mut self.has_own_this, is_method);
        self.enter(it);
        self.has_own_this = has_own_this;
        self.receiver = receiver;
        self.this = this;
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let id = it.node_id.get();
        let direct = self.here().direct.get(&id);
        if let Some(direct) = direct.filter(|it| it.is_value() || it.needs_object) {
            // It has an object, which anything can call.
            for parameter in direct.parameters() {
                self.join(Slot::Variable((self.module, *parameter)), Ty::OTHER);
            }
        }
        let direct = direct.filter(|it| !it.is_callback() && !it.is_value() && !it.needs_object);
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

    fn visit_private_field_expression(&mut self, it: &PrivateFieldExpression<'a>) {
        // A target whose object isn't known to be a struct.
        self.checks_private(&it.field);
        walk::walk_private_field_expression(self, it);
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
            let is_array = matches!(it.id, BindingPattern::ArrayPattern(_));
            self.take_apart(&taken, init, is_array);
            return;
        }
        if let BindingPattern::BindingIdentifier(id) = &it.id
            && let Some(init) = &it.init
            && let Some(symbol) = id.symbol_id.get()
        {
            if let Expression::ObjectExpression(literal) = init
                && !self.here().scoping.symbol_is_mutated(symbol)
            {
                let place = (self.module, literal.node_id.get());
                self.literal_in.insert((self.module, symbol), place);
            }
            self.flow(init, Slot::Variable((self.module, symbol)));
        } else {
            if let BindingPattern::BindingIdentifier(id) = &it.id
                && let Some(symbol) = id.symbol_id.get()
            {
                self.join(Slot::Variable((self.module, symbol)), Ty::UNDEFINED);
            }
            self.visit_binding_pattern(&it.id);
            match &it.init {
                Some(init) if matches!(it.id, BindingPattern::ArrayPattern(_)) => {
                    self.visit_iterable(init, false);
                }
                Some(init) => self.visit_expression(init),
                None => {}
            }
        }
    }

    fn visit_expression_statement(&mut self, it: &ExpressionStatement<'a>) {
        if let Some(class) = self.this
            && let Some(name) = own_method(&it.expression)
            && self.context.candidates[class].has_code(Key::Public(name))
        {
            // Calling the method does the same without this.
            return;
        }
        self.walk_discarded(&it.expression);
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        self.returned(it.argument.as_ref());
    }

    fn visit_statement(&mut self, it: &Statement<'a>) {
        if !self.walk_error_statement(it) {
            walk::walk_statement(self, it);
        }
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
        if self.walk_generated(it) {
            return;
        }
        let ty = self.ty(&it.right);
        let variables = LoopVariables::of(it);
        if let Some((kind, object, items)) = self.iterated(&it.right)
            && let Some(variables) = variables.filter(|it| it.fit(items))
        {
            self.walk_keeper(object);
            let slots = match item_slot(kind, items) {
                Some(slot) => vec![slot],
                None => vec![Slot::Key(kind), Slot::Element(kind)],
            };
            for (variable, item) in variables.symbols().zip(slots) {
                let Some(symbol) = variable.map(|symbol| (self.module, symbol)) else {
                    continue;
                };
                let (item, slot) = (self.slot(item), Slot::Variable(symbol));
                if self.is_tracked(symbol) {
                    self.join(slot, item);
                }
                self.check_fits(item, slot, true);
            }
            self.visit_statement(&it.body);
            return;
        }
        if let Some((object, variables)) = numbered_loop(it)
            && let name = variables.numbered_method()
            && let Some(list) = self.list_with(object, name)
        {
            self.walk_keeper_of(object, name);
            let items = [Ty::NUMBER, self.slot(Slot::Element(list))];
            for (variable, item) in variables.symbols().zip(items) {
                let Some(symbol) = variable.map(|symbol| (self.module, symbol)) else {
                    continue;
                };
                let slot = Slot::Variable(symbol);
                if self.is_tracked(symbol) {
                    self.join(slot, item);
                }
                self.check_fits(item, slot, true);
            }
            self.visit_statement(&it.body);
            return;
        }
        // Arrays with a key and a value.
        if let Some(list) = self.list(&it.right)
            && let Some(variables) = variables
        {
            let items = match variables {
                LoopVariables::Item(_) => {
                    let element = Slot::Element(list);
                    Some(vec![(self.slot(element), element)])
                }
                LoopVariables::Entry(_) => self.entry_of(list).map(Vec::from),
            };
            if let Some(items) = items {
                self.walk_keeper(&it.right);
                for (variable, (item, _)) in variables.symbols().zip(items) {
                    let Some(symbol) = variable.map(|symbol| (self.module, symbol)) else {
                        continue;
                    };
                    let slot = Slot::Variable(symbol);
                    if self.is_tracked(symbol) {
                        self.join(slot, item);
                    }
                    self.check_fits(item, slot, true);
                }
                self.visit_statement(&it.body);
                return;
            }
        }
        self.walk_loop(it, ty, variables);
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        if self.walk_names(it) {
            return;
        }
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
    /// Stands for the property where a getter is called for it.
    pub node: NodeId,
    pub name: &'a str,
    pub symbol: SymbolId,
    pub default: Option<&'e Expression<'a>>,
    /// The index of the first of the elements that `...` gives it, all in an array.
    pub rest: Option<usize>,
}

/// What a pattern takes from an object, if that is only properties with fixed names, or elements
/// of an array, which it gives to variables.
pub fn taken_apart<'e, 'a>(pattern: &'e BindingPattern<'a>) -> Option<Vec<Taken<'e, 'a>>> {
    let taken = |name: &'a str, pattern: &'e BindingPattern<'a>| {
        let (variable, default) = match pattern {
            BindingPattern::AssignmentPattern(it) => (&it.left, Some(&it.right)),
            variable => (variable, None),
        };
        let BindingPattern::BindingIdentifier(id) = variable else {
            return None;
        };
        Some(Taken {
            node: id.node_id.get(),
            name,
            symbol: id.symbol_id.get()?,
            default,
            rest: None,
        })
    };
    let pattern = match pattern {
        BindingPattern::ObjectPattern(pattern) => pattern,
        BindingPattern::ArrayPattern(pattern) => {
            if pattern.elements.len() > INDEXES.len() {
                return None;
            }
            let rest = pattern.rest.as_ref().map(|it| {
                let taken = taken("", &it.argument)?;
                Some(Taken {
                    rest: Some(pattern.elements.len()),
                    ..taken
                })
            });
            let elements = INDEXES.into_iter().zip(&pattern.elements);
            let elements =
                elements.filter_map(|(name, it)| Some(taken(name, it.as_binding_pattern()?)));
            let all: Option<Vec<_>> = elements.chain(rest).collect();
            return all.filter(|all| !all.is_empty());
        }
        _ => return None,
    };
    if pattern.rest.is_some() || pattern.properties.is_empty() {
        return None;
    }
    let all = pattern.properties.iter().map(|property| {
        let PropertyKey::StaticIdentifier(key) = &property.key else {
            return None;
        };
        taken(key.name.as_str(), &property.value)
    });
    all.collect()
}

/// The `let`s or `const`s that a loop gives what it goes through, if that is all it does with it.
#[derive(Debug, Clone, Copy)]
pub enum LoopVariables {
    Item(SymbolId),
    /// `[key, value]`, of which one can be left out.
    Entry([Option<SymbolId>; 2]),
}

impl LoopVariables {
    pub fn of(it: &ForOfStatement<'_>) -> Option<Self> {
        (!it.r#await).then(|| Self::of_any(it)).flatten()
    }

    /// The same for a loop that may be a `for await`.
    fn of_any(it: &ForOfStatement<'_>) -> Option<Self> {
        let ForStatementLeft::VariableDeclaration(declaration) = &it.left else {
            return None;
        };
        let kind = declaration.kind;
        if kind.is_var() || kind.is_using() {
            return None;
        }
        match &declaration.declarations.first()?.id {
            BindingPattern::BindingIdentifier(id) => id.symbol_id.get().map(Self::Item),
            BindingPattern::ArrayPattern(pattern) if pattern.rest.is_none() => {
                let mut symbols = [None; 2];
                if pattern.elements.len() > symbols.len() {
                    return None;
                }
                for (symbol, element) in symbols.iter_mut().zip(&pattern.elements) {
                    *symbol = match element.as_binding_pattern() {
                        None => None,
                        Some(BindingPattern::BindingIdentifier(id)) => Some(id.symbol_id.get()?),
                        Some(_) => return None,
                    };
                }
                Some(Self::Entry(symbols))
            }
            _ => None,
        }
    }

    /// The method of arrays that makes an iterator over the indexes, or with the elements too, for
    /// these.
    pub fn numbered_method(self) -> &'static str {
        match self {
            Self::Item(_) => "keys",
            Self::Entry(_) => "entries",
        }
    }

    /// Whether they can be given these.
    pub fn fit(self, items: Items) -> bool {
        matches!(self, Self::Entry(_)) == (items == Items::Entries)
    }

    /// Those for the item, or for the key and value.
    pub fn symbols(&self) -> impl Iterator<Item = Option<SymbolId>> + use<> {
        let symbols = match *self {
            Self::Item(symbol) => [Some(symbol), None],
            Self::Entry(symbols) => symbols,
        };
        symbols.into_iter()
    }
}

/// The array pattern whose `let`s or `const`s a loop gives elements of each item, if that is all it
/// does with it.
pub fn loop_elements<'e, 'a>(left: &'e ForStatementLeft<'a>) -> Option<Vec<Taken<'e, 'a>>> {
    let ForStatementLeft::VariableDeclaration(declaration) = left else {
        return None;
    };
    let pattern = &declaration.declarations.first()?.id;
    let is_array = matches!(pattern, BindingPattern::ArrayPattern(_));
    (is_array && !declaration.kind.is_var())
        .then(|| taken_apart(pattern))
        .flatten()
}

/// What holds the items that going through a list or collection of this kind gives, unless they
/// are arrays with a key and a value.
fn item_slot(kind: usize, items: Items) -> Option<Slot> {
    match items {
        Items::Elements | Items::Values => Some(Slot::Element(kind)),
        Items::Keys => Some(Slot::Key(kind)),
        Items::Entries => None,
    }
}

impl Structs {
    /// What a `new`, literal, call or assignment itself evaluates to, wherever its value goes, if
    /// that is an instance.
    pub fn own(&self, node: NodeId) -> Option<InstanceType> {
        let faced = || match self.faced.get(&node) {
            Some(Type::Instance(ty)) => Some(*ty),
            _ => None,
        };
        self.types.of_instance(node).or_else(faced)
    }

    /// Whether a variable is that of a class that has no object.
    pub fn is_class(&self, symbol: SymbolId) -> bool {
        self.classes.contains(&symbol) || self.unused.values().any(|unused| *unused == symbol)
    }
}

/// Finds the fields that can lead back to their instance, once all have their types.
///
/// What a fixed field holds is older than its object. So a cycle needs a field, list or variable
/// that something changes, and objects without any of those between them are never in one.
pub fn find_cycles(structs: &mut [Struct]) {
    // Values can lead to closures, and those to what they hold.
    let values = structs.len();
    let target = |field: &Field| match field.ty {
        _ if field.place == Place::Called => None,
        Type::Instance(InstanceType { of, .. }) | Type::Mixed(of) => Some(of.0),
        Type::Any | Type::Numbers(_) | Type::Unknown | Type::Undefined => Some(values),
        Type::Number
        | Type::BuiltIn(_)
        | Type::OptionalNumber
        | Type::Boolean
        | Type::OptionalBoolean
        | Type::String
        | Type::OptionalString
        | Type::Tag
        | Type::OptionalTag
        | Type::Integer
        | Type::OptionalInteger
        | Type::BigInt(_)
        | Type::OptionalBigInt(_) => None,
    };
    let captured = structs.iter().enumerate();
    let captured = captured.filter(|(_, it)| it.is_captured || it.is_opened);
    let captured = captured.map(|(index, _)| index).collect();
    let targets: Vec<Vec<usize>> = structs
        .iter()
        .map(|it| {
            // What a function holds is what it captured, and objects that stand for instances can
            // have other properties.
            let holds_any = matches!(it.form, Form::Function | Form::Promise)
                || it.is_opened
                || it.has_captures;
            let any = holds_any.then_some(values);
            it.fields.iter().filter_map(target).chain(any).collect()
        })
        .chain([captured])
        .collect();
    let mut found = Vec::new();
    found.resize_with(targets.len(), OnceCell::new);
    let reaches = |from: usize, to: usize| {
        let reached: &Vec<bool> = found[from].get_or_init(|| {
            let mut seen = vec![false; targets.len()];
            let mut open = vec![from];
            while let Some(next) = open.pop() {
                if !std::mem::replace(&mut seen[next], true) {
                    open.extend(&targets[next]);
                }
            }
            seen
        });
        reached[to]
    };
    // From where to where something leads that can change, if that is part of a cycle of kinds.
    let mut changing = Vec::new();
    for (from, targets) in targets.iter().enumerate() {
        let of = structs.get(from);
        let of = of.filter(|it| !matches!(it.form, Form::Function | Form::Promise));
        let changes = |to: &usize| {
            of.is_none_or(|it| {
                let mut fields = it.fields.iter();
                (it.is_opened || it.has_captures) && *to == values
                    || fields.any(|field| !field.is_fixed && target(field) == Some(*to))
            })
        };
        let to = targets.iter().filter(|to| changes(to));
        changing.extend(to.filter(|to| reaches(**to, from)).map(|to| (from, *to)));
    }
    let is_in_cycle = |index: usize| {
        let mut changing = changing.iter();
        changing.any(|(from, to)| reaches(index, *from) && reaches(*to, index))
    };
    let are_cyclic: Vec<bool> = (0..structs.len()).map(is_in_cycle).collect();
    for (index, it) in structs.iter_mut().enumerate() {
        // The object that stands for an instance refers to it, and it can refer to that.
        it.is_cyclic = are_cyclic[index] || it.is_opened || it.form == Form::Promise;
        if matches!(it.form, Form::Function | Form::Promise) {
            continue;
        }
        for field in &mut it.fields {
            let is_nested = target(field).is_some_and(|target| reaches(target, index));
            field.is_link = is_nested && it.is_cyclic;
            field.is_nested = is_nested && !it.is_cyclic;
            field.is_lasting = field.is_fixed;
            // The collector has to clear those.
            field.is_fixed &= !field.is_link;
        }
    }
}
