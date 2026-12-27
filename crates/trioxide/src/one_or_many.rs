//! A copy of functions that take one value or an array of them for each of both, of functions that
//! take an `Iterable` for arrays and sets, of methods that take the name of a property for each
//! name, and of functions that take anything for each type.
//!
//! ```ts
//! add(items: Item | Item[]) {
//!     if (Array.isArray(items)) this.items.push(...items);
//!     else this.items.push(items);
//! }
//! ```
//!
//! Compiled as it is, `items` would hold any value, so every `Item` would be an object. TypeScript
//! knows for most calls whether they pass an array, though. Those call `add$array_l` or
//! `add$array_o` instead, two copies in which the test is `true` or `false`. This comes before the
//! JS passes, which remove the types and then the branches that never run.
//!
//! ```ts
//! emit<K extends keyof Events>(name: K, event: Events[K]) {
//!     for (const listener of this.listeners[name] ?? []) listener(event);
//! }
//! ```
//!
//! Likewise `emitter.emit("move", { x, y })` calls `emit$array_n4move`, which reads
//! `this.listeners["move"]`. So the listeners of each event keep the type of theirs. That is only
//! done if all calls say a name.
//!
//! ```ts
//! send(data: unknown) {
//!     this.body = JSON.stringify(data);
//! }
//! ```
//!
//! `reply.send(orders)` and `reply.send(user)` call a copy each, `send$array_t0` and
//! `send$array_t1`. Otherwise `data` could be either, and all orders and users would be objects.
//!
//! ```ts
//! function sum(values: Iterable<number>): number {
//!     let sum = 0;
//!     for (const value of values) sum += value;
//!     return sum;
//! }
//! ```
//!
//! `sum(list)` calls `sum$array_l`, whose parameter is a `readonly number[]`. An array that a
//! function gets as an `Iterable` would have to be an object wherever the program uses it.
//!
//! A function that only passes a parameter on to such a function is copied too.
//!
//! A method is only copied if no other object can stand in for one of its class.

use std::{cell::RefCell, collections::BTreeMap};

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrowFunctionExpression, AssignmentTarget, BindingPattern, CallExpression, Class,
        ClassElement, ComputedMemberExpression, Declaration, ExportAllDeclaration, Expression,
        FormalParameters, Function, IdentifierReference, ImportDeclaration,
        ImportDeclarationSpecifier, ImportExpression, MethodDefinition, MethodDefinitionKind,
        ModuleExportName, ObjectProperty, PropertyKey, Statement, TSAccessibility, TSType,
        TSTypeName, VariableDeclaration, VariableDeclarationKind,
    },
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan as _, Span};
use oxc_syntax::{scope::ScopeFlags, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_common::ModuleId;
use trioxide_project::{ImportTarget, Module};
use trioxide_types::{ClassId, Type, TypeOracle};

use crate::{
    generics::has_any,
    iterator_methods::is_single,
    text_edits::{Edit, apply},
};

/// What separates the name of a function from what its copy is for: `l` for an array, `s` for a set
/// and `o` for anything else, for each parameter that is tested or an `Iterable`, `n` and its
/// length before a name, `t` before the number of a type, or `_` if that isn't known.
const COPY: &str = "$array_";

/// The type of what a loop can go through.
const ITERABLE: &str = "Iterable<";

/// How many names a method can be copied for. More are probably no events.
const MOST_NAMES: usize = 24;

/// How many types a function can be copied for.
const MOST_TYPES: usize = 24;

/// How large all copies can be together.
const MOST_TEXT: usize = 200_000;

/// The sources of the modules that change, by their places.
pub(crate) fn split(oracle: &mut dyn TypeOracle, modules: &[Module]) -> Vec<(usize, String)> {
    let words = ["isArray", "keyof", "unknown", "any", ITERABLE];
    let is_known = modules.iter().any(|it| {
        it.source_type.is_typescript() && words.iter().any(|word| it.source.contains(word))
    });
    if !is_known || modules.iter().any(|it| it.source.contains(COPY)) {
        return Vec::new();
    }
    let mut program = Program::default();
    for (place, module) in modules.iter().enumerate() {
        program.read(place, module);
    }
    program.leave_out();
    let calls = program.resolve(oracle, modules);
    program.leave_out_names(&calls);
    program
        .plan(oracle, modules, &calls)
        .or_else(|| {
            // Without copies for types they may be small enough.
            let parameters = program.tested.iter_mut().flat_map(|it| &mut it.parameters);
            parameters.for_each(|it| it.is_loose = false);
            program.plan(oracle, modules, &calls)
        })
        .unwrap_or_default()
}

/// Where the name of a function or class is declared.
type Name = (ModuleId, Span);

/// A function that may test parameters with `Array.isArray`.
#[derive(Debug)]
struct Tested {
    place: usize,
    name: String,
    at: Name,
    /// The declaration, which a copy repeats.
    whole: Span,
    parameters: Vec<Parameter>,
    /// For a method, whether its class has private members.
    method: Option<bool>,
    is_exported: bool,
}

/// A parameter that nothing assigns.
#[derive(Debug)]
struct Parameter {
    index: usize,
    symbol: SymbolId,
    /// Its type, if that can be narrowed.
    ty: Option<Span>,
    /// If it is declared as an `Iterable` and not tested, that type and the one of the elements.
    iterable: Option<(Span, Span)>,
    tests: Vec<Span>,
    /// Where it is the name of a property of what a field of `this` holds.
    names: Vec<Span>,
    /// Whether it is tested here, or by what gets it from here. If it isn't, it may be the name of
    /// a property.
    is_tested: bool,
    is_name: bool,
    /// Whether it is declared to be or hold anything.
    is_loose: bool,
}

/// A call of something with a name.
#[derive(Debug)]
struct Call {
    place: usize,
    /// The name that it calls.
    callee: Span,
    is_method: bool,
    arguments: Vec<Passed>,
}

/// What a call passes for a parameter.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Kind {
    Array,
    /// Of an `Iterable`.
    Set,
    Other,
    Name(String),
    /// One of [`Program::types`].
    Type(usize),
    Unknown,
}

impl std::fmt::Display for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Array => f.write_str("l"),
            Self::Set => f.write_str("s"),
            Self::Other => f.write_str("o"),
            Self::Name(name) => write!(f, "n{}{name}", name.len()),
            Self::Type(number) => write!(f, "t{number}"),
            Self::Unknown => f.write_str("_"),
        }
    }
}

/// What a copy of a function is for, for each parameter that matters.
type Kinds = Vec<Kind>;

/// What the name of a copy ends in.
fn suffix(kinds: &[Kind]) -> String {
    let kinds: String = kinds.iter().map(ToString::to_string).collect();
    format!("{COPY}{kinds}")
}

impl Parameter {
    fn matters(&self) -> bool {
        self.is_tested || self.is_name || self.is_loose || self.iterable.is_some()
    }
}

#[derive(Debug, Clone)]
enum Passed {
    /// An array literal.
    Array(Span),
    /// A String that could be the name of a variable.
    Name(String),
    /// It is or comes after `...values`.
    Unknown,
    /// An expression, and the variable that it is.
    At(Span, Option<SymbolId>),
}

/// What tells whether an array could be an instance of a class.
#[derive(Debug)]
struct ClassInfo {
    /// Whether it has a member that no array has.
    has_own: bool,
    heritage: Option<(ModuleId, Span, String)>,
}

#[derive(Default)]
struct Program {
    tested: Vec<Tested>,
    calls: Vec<Call>,
    classes: FxHashMap<ClassId, ClassInfo>,
    class_names: FxHashMap<Name, ClassId>,
    /// The names of properties that something other than a class without a parent defines.
    defined: FxHashSet<String>,
    /// How many classes have a member of each name.
    members: FxHashMap<String, usize>,
    /// Whether the program can see which methods an object has.
    sees_methods: bool,
    /// The names that each import of a module imports, with their own ones, and where to add more.
    imports: Vec<(usize, Span, String, String)>,
    /// Where modules get an object with all exports of another one.
    namespaces: Vec<(usize, Span)>,
    /// `export * from "…"`.
    stars: Vec<(usize, Span)>,
    /// The types that functions have copies for.
    types: RefCell<Vec<Type>>,
}

impl Program {
    fn read(&mut self, place: usize, module: &Module) {
        let source = &module.source;
        self.sees_methods |= [
            "getOwnPropertyNames",
            "getOwnPropertyDescriptor",
            "ownKeys",
            "Proxy",
        ]
        .iter()
        .any(|it| source.contains(it));
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, source, module.source_type).parse();
        // These settings give nodes the ids that types use.
        let semantic = SemanticBuilder::new()
            .with_enum_eval(true)
            .with_build_nodes(true)
            .build(&parsed.program)
            .semantic;
        for node in semantic.nodes().iter() {
            if let AstKind::Class(it) = node.kind() {
                let id = ClassId {
                    module: module.id,
                    node: node.id(),
                };
                let heritage = it.heritage.as_ref().map(|it| {
                    let span = it.expression.span();
                    (module.id, span, span.source_text(source).to_owned())
                });
                let mut members = it.body.body.iter();
                let has_own = members.any(|it| match it {
                    // `constructor(readonly name: string)` declares a property.
                    ClassElement::MethodDefinition(it)
                        if it.kind == MethodDefinitionKind::Constructor =>
                    {
                        let mut parameters = it.value.params.items.iter();
                        parameters.any(|it| {
                            let name = it.pattern.get_identifier_name();
                            (it.accessibility.is_some() || it.readonly)
                                && name.is_some_and(|it| !is_of_arrays(&it))
                        })
                    }
                    it => it.property_key().is_some_and(|it| {
                        it.static_name()
                            .is_some_and(|name| !name.as_str().is_some_and(is_of_arrays))
                    }),
                });
                self.classes.insert(id, ClassInfo { has_own, heritage });
                if let Some(name) = &it.id {
                    self.class_names.insert((module.id, name.span), id);
                }
            }
        }
        let mut reader = Reader {
            place,
            module: module.id,
            scoping: semantic.scoping(),
            is_typescript: module.source_type.is_typescript(),
            program: self,
            class: None,
            overloaded: FxHashSet::default(),
            is_exported: false,
            depth: 0,
        };
        reader.visit_program(&parsed.program);
    }

    /// Leaves out the methods that something else could stand in for.
    fn leave_out(&mut self) {
        let Self {
            tested,
            defined,
            members,
            sees_methods,
            ..
        } = self;
        tested.retain(|it| {
            it.method.is_none_or(|is_private| {
                let is_only = members.get(&it.name).is_none_or(|count| *count == 1);
                !*sees_methods && !defined.contains(&it.name) && (is_private || is_only)
            })
        });
    }

    /// Whether a value of a type is an array, if that is certain.
    fn is_array(&self, oracle: &mut dyn TypeOracle, ty: &Type) -> Option<bool> {
        match ty {
            Type::Unknown | Type::Never => None,
            Type::Array(_) | Type::Tuple(_) => Some(true),
            Type::Union(all) => {
                let first = self.is_array(oracle, all.first()?)?;
                let mut rest = all[1..].iter();
                rest.all(|it| self.is_array(oracle, it) == Some(first))
                    .then_some(first)
            }
            // An array has every type whose properties it has.
            Type::Object(shape) => {
                let mut names = shape.properties.iter();
                names.any(|(name, _)| !is_of_arrays(name)).then_some(false)
            }
            Type::Instance(class) => self.is_no_array(oracle, *class).then_some(false),
            _ => Some(false),
        }
    }

    fn is_no_array(&self, oracle: &mut dyn TypeOracle, class: ClassId) -> bool {
        let mut class = class;
        let mut has_own = false;
        for _ in 0..64 {
            let Some(info) = self.classes.get(&class) else {
                return false;
            };
            has_own |= info.has_own;
            let Some((module, span, name)) = &info.heritage else {
                return has_own;
            };
            let parent = oracle.declaration_of(*module, *span);
            match parent.and_then(|it| self.class_names.get(&it)) {
                Some(parent) => class = *parent,
                None => {
                    return has_own && matches!(&**name, "Map" | "Set" | "Error" | "EventEmitter");
                }
            }
        }
        false
    }

    /// The function that each call calls, by the places of both. Adds the parameters that functions
    /// only pass on to what they test.
    fn resolve(&mut self, oracle: &mut dyn TypeOracle, modules: &[Module]) -> Vec<(usize, usize)> {
        let by_name: FxHashMap<Name, usize> = self.tested.iter().map(|it| it.at).zip(0..).collect();
        let mut found = Vec::new();
        let mut names: FxHashSet<String> = FxHashSet::default();
        let mut seen: FxHashSet<usize> = FxHashSet::default();
        loop {
            let count = names.len();
            let tested = self.tested.iter();
            let tested = tested.filter(|it| it.parameters.iter().any(Parameter::matters));
            names.extend(tested.map(|it| it.name.clone()));
            if names.len() == count {
                return found;
            }
            for (_, _, name, local) in &self.imports {
                if names.contains(name) {
                    names.insert(local.clone());
                }
            }
            for (index, call) in self.calls.iter().enumerate() {
                let module = &modules[call.place];
                let name = call.callee.source_text(&module.source);
                if !names.contains(name) || !seen.insert(index) {
                    continue;
                }
                let declared = oracle.declaration_of(module.id, call.callee);
                let callee = declared.and_then(|it| by_name.get(&it));
                let is_method = |it: usize| self.tested[it].method.is_some();
                if let Some(&callee) = callee.filter(|it| is_method(**it) == call.is_method) {
                    found.push((index, callee));
                }
            }
            loop {
                let mut passed: FxHashMap<(usize, SymbolId), bool> = FxHashMap::default();
                for (call, callee) in &found {
                    let call = &self.calls[*call];
                    let parameters = self.tested[*callee].parameters.iter();
                    // One that passes an array on as an `Iterable` says that it is one.
                    for it in parameters.filter(|it| it.is_tested || it.is_name) {
                        if let Some(Passed::At(_, Some(symbol))) = call.arguments.get(it.index) {
                            *passed.entry((call.place, *symbol)).or_default() |= it.is_tested;
                        }
                    }
                }
                let mut has_more = false;
                for tested in &mut self.tested {
                    for it in &mut tested.parameters {
                        match passed.get(&(tested.place, it.symbol)) {
                            Some(true) if !it.is_tested => {
                                it.is_tested = true;
                                it.is_name = false;
                                it.iterable = None;
                            }
                            Some(false) if !it.is_tested && !it.is_name => it.is_name = true,
                            _ => continue,
                        }
                        has_more = true;
                    }
                }
                if !has_more {
                    break;
                }
            }
        }
    }

    /// Leaves out the names of properties in modules whose methods also get some that aren't known.
    fn leave_out_names(&mut self, calls: &[(usize, usize)]) {
        let mut names: FxHashSet<(usize, SymbolId)> = FxHashSet::default();
        for tested in &self.tested {
            let parameters = tested.parameters.iter().filter(|it| it.is_name);
            names.extend(parameters.map(|it| (tested.place, it.symbol)));
        }
        let mut unknown: FxHashSet<usize> = FxHashSet::default();
        let mut found: FxHashMap<usize, FxHashSet<&str>> = FxHashMap::default();
        for (call, callee) in calls {
            let call = &self.calls[*call];
            let tested = &self.tested[*callee];
            for it in tested.parameters.iter().filter(|it| it.is_name) {
                match call.arguments.get(it.index) {
                    Some(Passed::Name(name)) => {
                        let found = found.entry(tested.place).or_default();
                        found.insert(name);
                    }
                    Some(Passed::At(_, Some(symbol))) if names.contains(&(call.place, *symbol)) => {
                    }
                    _ => {
                        unknown.insert(tested.place);
                    }
                }
            }
        }
        let many = found.iter().filter(|(_, it)| it.len() > MOST_NAMES);
        unknown.extend(many.map(|(place, _)| *place));
        for tested in &mut self.tested {
            if unknown.contains(&tested.place) {
                for it in &mut tested.parameters {
                    it.is_name = false;
                }
            }
        }
    }

    /// The number of a type that objects have, if a copy for it is of use.
    fn number(&self, ty: &Type) -> Option<usize> {
        let ty = match ty {
            Type::Union(all) => {
                let is_there = |it: &&Type| !matches!(it, Type::Null | Type::Undefined);
                let mut all = all.iter().filter(is_there);
                all.next().filter(|_| all.next().is_none())?
            }
            ty => ty,
        };
        if !matches!(
            ty,
            Type::Array(_) | Type::Tuple(_) | Type::Object(_) | Type::Instance(_)
        ) {
            return None;
        }
        let mut types = self.types.borrow_mut();
        let known = types.iter().position(|it| it == ty);
        Some(known.unwrap_or_else(|| {
            types.push(ty.clone());
            types.len() - 1
        }))
    }

    /// What a call passes for each parameter that matters, where `known` says it for variables.
    fn kind(
        &self,
        oracle: &mut dyn TypeOracle,
        module: ModuleId,
        call: &Call,
        callee: usize,
        known: &FxHashMap<SymbolId, Kind>,
    ) -> Option<Kinds> {
        let mut kinds = Kinds::new();
        let parameters = self.tested[callee].parameters.iter();
        for it in parameters.filter(|it| it.matters()) {
            let passed = call.arguments.get(it.index);
            if it.is_name {
                kinds.push(match passed {
                    Some(Passed::Name(name)) => Kind::Name(name.clone()),
                    Some(Passed::At(_, Some(symbol))) => {
                        known.get(symbol).cloned().unwrap_or(Kind::Unknown)
                    }
                    _ => Kind::Unknown,
                });
                continue;
            }
            if it.iterable.is_some() {
                kinds.push(match passed {
                    Some(Passed::Array(_)) => Kind::Array,
                    Some(Passed::At(span, symbol)) => symbol
                        .and_then(|it| known.get(&it).cloned())
                        .unwrap_or_else(|| iterable_kind(oracle, module, *span)),
                    _ => Kind::Unknown,
                });
                continue;
            }
            if !it.is_tested {
                let (span, symbol) = match passed {
                    Some(Passed::At(span, symbol)) => (span, *symbol),
                    Some(Passed::Array(span)) => (span, None),
                    _ => {
                        kinds.push(Kind::Unknown);
                        continue;
                    }
                };
                let known = symbol.and_then(|it| known.get(&it));
                let number = |ty: Type| self.number(&ty).map(Kind::Type);
                let found = known.cloned();
                let found = found.or_else(|| oracle.type_at(module, *span).and_then(number));
                kinds.push(found.unwrap_or(Kind::Unknown));
                continue;
            }
            let is_array = match passed {
                Some(Passed::Array(_)) => Some(true),
                Some(Passed::Name(_)) => Some(false),
                Some(Passed::At(span, symbol)) => {
                    let ty = oracle.type_at(module, *span);
                    let is_array = ty.and_then(|it| self.is_array(oracle, &it));
                    let known = symbol.and_then(|it| known.get(&it));
                    let known = known.and_then(|it| match it {
                        Kind::Type(number) => self.is_array(oracle, &self.types.borrow()[*number]),
                        it => Some(*it == Kind::Array),
                    });
                    is_array.or(known)
                }
                None if call
                    .arguments
                    .iter()
                    .all(|it| !matches!(it, Passed::Unknown)) =>
                {
                    Some(false)
                }
                _ => None,
            };
            kinds.push(match is_array {
                Some(true) => Kind::Array,
                Some(false) => Kind::Other,
                None => Kind::Unknown,
            });
        }
        kinds.iter().any(|it| *it != Kind::Unknown).then_some(kinds)
    }

    /// The specifier that a call in another module imports the function with, if a copy can be
    /// imported like that.
    fn import(&self, modules: &[Module], call: &Call, callee: usize) -> Option<Span> {
        let tested = &self.tested[callee];
        let module = &modules[call.place];
        let name = call.callee.source_text(&module.source);
        let mut imports = self.imports.iter().filter(|it| it.0 == call.place);
        let (_, specifier, ..) =
            imports.find(|(_, _, imported, local)| *imported == tested.name && local == name)?;
        let mut targets = module.imports.iter();
        // The first module after the specifier is the one that it is imported from.
        let from = targets.find(|it| it.span.start >= specifier.end)?;
        let is_direct = matches!(from.target, ImportTarget::Module(id) if id == tested.at.0);
        let can_export = tested.is_exported && !self.is_shown(modules, tested.at.0);
        (is_direct && can_export).then_some(*specifier)
    }

    /// Whether the program can list the exports of a module.
    fn is_shown(&self, modules: &[Module], module: ModuleId) -> bool {
        let leads_to = |(place, span): &(usize, Span)| {
            let mut imports = modules[*place].imports.iter();
            imports.any(|it| {
                let is_same = matches!(it.target, ImportTarget::Module(id) if id == module);
                is_same && span.contains_inclusive(it.span)
            })
        };
        self.namespaces.iter().any(leads_to)
            || !self.namespaces.is_empty() && self.stars.iter().any(leads_to)
    }

    /// The sources of the modules that change, unless the copies are too large.
    fn plan(
        &self,
        oracle: &mut dyn TypeOracle,
        modules: &[Module],
        calls: &[(usize, usize)],
    ) -> Option<Vec<(usize, String)>> {
        let mut plan = Plan::default();
        // What the calls become, in the program and in the copies that say nothing else of them.
        let mut plain: Vec<(usize, Edit)> = Vec::new();
        for &(index, callee) in calls {
            let call = &self.calls[index];
            let module = modules[call.place].id;
            if let Some(kind) = self.kind(oracle, module, call, callee, &FxHashMap::default())
                && let Some(edit) = plan.rename(self, modules, call, callee, &kind)
            {
                plain.push((index, edit));
            }
        }
        let mut edits: Vec<(usize, Edit)> = plain
            .iter()
            .map(|(call, edit)| (self.calls[*call].place, edit.clone()))
            .collect();
        let mut texts = Vec::new();
        let mut size = 0;
        let mut next = 0;
        while let Some((function, kind)) = plan.copies.get(next).cloned() {
            next += 1;
            let tested = &self.tested[function];
            size += tested.whole.size() as usize;
            if size > MOST_TEXT {
                return None;
            }
            let is_inside =
                |it: &Call| it.place == tested.place && tested.whole.contains_inclusive(it.callee);
            let inside = plain.iter().filter(|it| is_inside(&self.calls[it.0]));
            let mut own: FxHashMap<usize, Edit> = inside.cloned().collect();
            let parameters = tested.parameters.iter().filter(|it| it.matters());
            let parameters: Vec<(&Parameter, &Kind)> = parameters
                .zip(&kind)
                .filter(|(_, kind)| **kind != Kind::Unknown)
                .collect();
            let known = parameters
                .iter()
                .map(|(it, kind)| (it.symbol, (*kind).clone()))
                .collect();
            for &(index, callee) in calls {
                let call = &self.calls[index];
                if is_inside(call)
                    && let Some(kind) =
                        self.kind(oracle, modules[call.place].id, call, callee, &known)
                    && let Some(edit) = plan.rename(self, modules, call, callee, &kind)
                {
                    own.insert(index, edit);
                }
            }
            let mut own: Vec<Edit> = own.into_values().collect();
            own.push(Edit::insert(tested.at.1.end, suffix(&kind)));
            for (it, kind) in parameters {
                if let Kind::Name(name) = kind {
                    own.extend(it.names.iter().map(|it| Edit {
                        span: *it,
                        text: format!("\"{name}\""),
                    }));
                    continue;
                }
                if let Some((whole, element)) = it.iterable {
                    let [start, end] = match kind {
                        Kind::Array => ["readonly (", ")[]"],
                        _ => ["ReadonlySet<", ">"],
                    };
                    own.push(Edit {
                        span: Span::new(whole.start, element.start),
                        text: start.to_owned(),
                    });
                    own.push(Edit {
                        span: Span::new(element.end, whole.end),
                        text: end.to_owned(),
                    });
                    continue;
                }
                if let Kind::Type(_) = kind {
                    continue;
                }
                let (utility, test) = if *kind == Kind::Array {
                    ("Extract", "true")
                } else {
                    ("Exclude", "false")
                };
                if let Some(ty) = it.ty {
                    own.push(Edit::insert(ty.start, format!("{utility}<")));
                    own.push(Edit::insert(ty.end, ", readonly any[]>".to_owned()));
                }
                own.extend(it.tests.iter().map(|it| Edit {
                    span: *it,
                    text: test.to_owned(),
                }));
            }
            let text = apply(&modules[tested.place].source, tested.whole, own);
            texts.push(((function, kind), text));
        }
        for (copy, text) in texts {
            let tested = &self.tested[copy.0];
            let is_imported = plan.exported.contains(&copy);
            let export = if is_imported { "export " } else { "" };
            let text = format!("\n{export}{text}");
            edits.push((tested.place, Edit::insert(tested.whole.end, text)));
        }
        edits.append(&mut plan.imports);
        let mut changed: BTreeMap<usize, Vec<Edit>> = BTreeMap::new();
        for (place, edit) in edits {
            changed.entry(place).or_default().push(edit);
        }
        let changed = changed.into_iter().map(|(place, edits)| {
            let source = &modules[place].source;
            let whole = Span::new(0, u32::try_from(source.len()).unwrap_or(u32::MAX));
            (place, apply(source, whole, edits))
        });
        Some(changed.collect())
    }
}

/// The copies that a program gets.
#[derive(Default)]
struct Plan {
    /// Which function each is of, and for what.
    copies: Vec<(usize, Kinds)>,
    /// Those that other modules import.
    exported: FxHashSet<(usize, Kinds)>,
    imported: FxHashSet<(usize, Span, String)>,
    /// What imports the copies, by the modules that do.
    imports: Vec<(usize, Edit)>,
}

impl Plan {
    /// Makes a call one of a copy, if that can be used there.
    fn rename(
        &mut self,
        program: &Program,
        modules: &[Module],
        call: &Call,
        callee: usize,
        kinds: &[Kind],
    ) -> Option<Edit> {
        let copy = (callee, kinds.to_vec());
        let is_of_type = kinds.iter().any(|it| matches!(it, Kind::Type(_)));
        if is_of_type && !self.copies.contains(&copy) {
            let count = self.copies.iter().filter(|it| it.0 == callee).count();
            if count >= MOST_TYPES {
                return None;
            }
        }
        let suffix = suffix(kinds);
        if program.tested[callee].place != call.place && !call.is_method {
            let specifier = program.import(modules, call, callee)?;
            self.exported.insert(copy.clone());
            if self
                .imported
                .insert((call.place, specifier, suffix.clone()))
            {
                let local = call.callee.source_text(&modules[call.place].source);
                let name = &program.tested[callee].name;
                let text = format!(", {name}{suffix} as {local}{suffix}");
                let edit = Edit::insert(specifier.end, text);
                self.imports.push((call.place, edit));
            }
        }
        if !self.copies.contains(&copy) {
            self.copies.push(copy);
        }
        Some(Edit::insert(call.callee.end, suffix))
    }
}

/// What a call passes for an `Iterable`.
fn iterable_kind(oracle: &mut dyn TypeOracle, module: ModuleId, span: Span) -> Kind {
    if let Some(Type::Array(_) | Type::Tuple(_)) = oracle.type_at(module, span) {
        return Kind::Array;
    }
    let ty = oracle.type_string_at(module, span);
    if ty.is_some_and(|it| is_single(&it, &["Set", "ReadonlySet"])) {
        Kind::Set
    } else {
        Kind::Unknown
    }
}

/// The type `Iterable<T>` and `T`.
fn iterable(scoping: &Scoping, it: &TSType<'_>) -> Option<(Span, Span)> {
    let TSType::TSTypeReference(it) = it else {
        return None;
    };
    let TSTypeName::IdentifierReference(name) = &it.type_name else {
        return None;
    };
    let element = it.type_arguments.as_ref()?.params.first()?;
    (name.name == "Iterable" && is_global(scoping, name)).then(|| (it.span, element.span()))
}

/// Whether arrays have a property of a name.
fn is_of_arrays(name: &str) -> bool {
    matches!(
        name,
        "length"
            | "at"
            | "concat"
            | "copyWithin"
            | "entries"
            | "every"
            | "fill"
            | "filter"
            | "find"
            | "findIndex"
            | "findLast"
            | "findLastIndex"
            | "flat"
            | "flatMap"
            | "forEach"
            | "includes"
            | "indexOf"
            | "join"
            | "keys"
            | "lastIndexOf"
            | "map"
            | "pop"
            | "push"
            | "reduce"
            | "reduceRight"
            | "reverse"
            | "shift"
            | "slice"
            | "some"
            | "sort"
            | "splice"
            | "toLocaleString"
            | "toReversed"
            | "toSorted"
            | "toSpliced"
            | "toString"
            | "unshift"
            | "values"
            | "with"
            | "constructor"
            | "valueOf"
            | "hasOwnProperty"
            | "isPrototypeOf"
            | "propertyIsEnumerable"
    ) || name.bytes().all(|it| it.is_ascii_digit())
}

/// Collects what a module declares and calls.
struct Reader<'s, 'p> {
    place: usize,
    module: ModuleId,
    scoping: &'s Scoping,
    is_typescript: bool,
    program: &'p mut Program,
    /// Whether the class that this is in has private members, another class or a decorator, and
    /// whether it has type parameters.
    class: Option<(bool, bool)>,
    /// The names of the functions with several signatures.
    overloaded: FxHashSet<String>,
    is_exported: bool,
    /// How many functions this is in.
    depth: usize,
}

/// Finds the tests of parameters.
struct Tests<'s> {
    scoping: &'s Scoping,
    symbols: Vec<SymbolId>,
    found: Vec<Vec<Span>>,
    /// Where they are names of properties, in methods.
    names: Vec<Vec<Span>>,
}

impl Tests<'_> {
    /// Which of the parameters an identifier is.
    fn index(&self, it: &IdentifierReference<'_>) -> Option<usize> {
        let reference = it.reference_id.get()?;
        let symbol = self.scoping.get_reference(reference).symbol_id()?;
        self.symbols.iter().position(|own| *own == symbol)
    }
}

impl<'a> Visit<'a> for Tests<'_> {
    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        let is_field = match &it.object {
            Expression::StaticMemberExpression(it) => {
                matches!(it.object, Expression::ThisExpression(_))
            }
            Expression::PrivateFieldExpression(it) => {
                matches!(it.object, Expression::ThisExpression(_))
            }
            _ => false,
        };
        if let Expression::Identifier(id) = &it.expression
            && is_field
            && let Some(index) = self.index(id)
        {
            self.names[index].push(id.span);
        }
        walk::walk_computed_member_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(member) = &it.callee
            && member.property.name == "isArray"
            && !it.optional
            && !member.optional
            && let Expression::Identifier(object) = &member.object
            && object.name == "Array"
            && let [Argument::Identifier(argument)] = &it.arguments[..]
            && is_global(self.scoping, object)
            && let Some(index) = self.index(argument)
        {
            self.found[index].push(it.span);
        }
        walk::walk_call_expression(self, it);
    }
}

/// Whether the name of a copy can have a String in it.
fn can_be_name(it: &str) -> bool {
    let is_part = |it: u8| it.is_ascii_alphanumeric() || matches!(it, b'_' | b'$');
    !it.is_empty() && it.len() <= 40 && it.bytes().all(is_part)
}

fn is_global(scoping: &Scoping, it: &IdentifierReference<'_>) -> bool {
    let reference = it.reference_id.get();
    reference.is_some_and(|it| scoping.get_reference(it).symbol_id().is_none())
}

impl Reader<'_, '_> {
    /// Adds a function that could test parameters.
    fn add(
        &mut self,
        (name, at): (&str, Span),
        whole: Span,
        parameters: &FormalParameters<'_>,
        can_narrow: bool,
        method: Option<bool>,
        visit: impl FnOnce(&mut Tests<'_>),
    ) {
        // A function in another one would need a copy in each copy of that.
        if !self.is_typescript || self.depth > 0 {
            return;
        }
        let mut symbols = Vec::new();
        let mut places = Vec::new();
        for (index, it) in parameters.items.iter().enumerate() {
            let is_plain = it.initializer.is_none() && it.decorators.is_empty();
            if let BindingPattern::BindingIdentifier(id) = &it.pattern
                && is_plain
                && let Some(symbol) = id.symbol_id.get()
                && !self.scoping.symbol_is_mutated(symbol)
            {
                symbols.push(symbol);
                let ty = it.type_annotation.as_ref().filter(|_| can_narrow);
                places.push(Parameter {
                    index,
                    symbol,
                    ty: ty.map(|it| it.type_annotation.span()),
                    iterable: it
                        .type_annotation
                        .as_ref()
                        .and_then(|it| iterable(self.scoping, &it.type_annotation)),
                    tests: Vec::new(),
                    names: Vec::new(),
                    is_tested: false,
                    is_name: false,
                    // Functions of all types become one kind of closure anyway.
                    is_loose: ty.is_some_and(|it| {
                        !matches!(it.type_annotation, TSType::TSFunctionType(_))
                            && has_any(&it.type_annotation)
                    }),
                });
            }
        }
        let mut tests = Tests {
            scoping: self.scoping,
            found: symbols.iter().map(|_| Vec::new()).collect(),
            names: symbols.iter().map(|_| Vec::new()).collect(),
            symbols,
        };
        visit(&mut tests);
        let parameters: Vec<Parameter> = places
            .into_iter()
            .zip(tests.found.into_iter().zip(tests.names))
            .map(|(it, (tests, names))| Parameter {
                iterable: it.iterable.filter(|_| tests.is_empty()),
                is_tested: !tests.is_empty(),
                is_name: tests.is_empty() && !names.is_empty() && method.is_some(),
                tests,
                names,
                ..it
            })
            .collect();
        if !parameters.is_empty() {
            self.program.tested.push(Tested {
                place: self.place,
                name: name.to_owned(),
                at: (self.module, at),
                whole,
                parameters,
                method,
                is_exported: self.is_exported,
            });
        }
    }

    fn add_function(&mut self, it: &Function<'_>, whole: Span) {
        let Some(id) = &it.id else { return };
        if it.body.is_none() {
            self.overloaded.insert(id.name.to_string());
        } else if !self.overloaded.contains(id.name.as_str()) {
            self.add(
                (&id.name, id.span),
                whole,
                &it.params,
                it.type_parameters.is_none(),
                None,
                |tests| tests.visit_function_body(it.body.as_ref().expect("it has one")),
            );
        }
    }

    fn add_variable(&mut self, it: &VariableDeclaration<'_>, whole: Span) {
        let [declarator] = it.declarations.as_slice() else {
            return;
        };
        let BindingPattern::BindingIdentifier(id) = &declarator.id else {
            return;
        };
        if it.kind != VariableDeclarationKind::Const || declarator.type_annotation.is_some() {
            return;
        }
        let name = (id.name.as_str(), id.span);
        match &declarator.init {
            Some(Expression::ArrowFunctionExpression(it)) => {
                let can_narrow = it.type_parameters.is_none();
                self.add(name, whole, &it.params, can_narrow, None, |tests| {
                    tests.visit_arrow_function_body(&it.body);
                });
            }
            Some(Expression::FunctionExpression(it)) if it.id.is_none() => {
                if let Some(body) = &it.body {
                    let can_narrow = it.type_parameters.is_none();
                    self.add(name, whole, &it.params, can_narrow, None, |tests| {
                        tests.visit_function_body(body);
                    });
                }
            }
            _ => {}
        }
    }

    fn add_method(&mut self, it: &MethodDefinition<'_>, has_parent: bool) {
        let Some((is_private, is_generic)) = self.class else {
            return;
        };
        let PropertyKey::StaticIdentifier(key) = &it.key else {
            return;
        };
        let Some(body) = &it.value.body else {
            self.program.defined.insert(key.name.to_string());
            return;
        };
        let is_plain = it.kind == MethodDefinitionKind::Method
            && !it.r#static
            && !it.optional
            && !it.r#override
            && it.decorators.is_empty();
        if has_parent || !is_plain {
            // Another method that this one is instead of can't be told apart.
            self.program.defined.insert(key.name.to_string());
            return;
        }
        let can_narrow = !is_generic && it.value.type_parameters.is_none();
        self.add(
            (&key.name, key.span),
            it.span,
            &it.value.params,
            can_narrow,
            Some(is_private),
            |tests| tests.visit_function_body(body),
        );
    }
}

impl<'a> Visit<'a> for Reader<'_, '_> {
    fn visit_statement(&mut self, it: &Statement<'a>) {
        match it {
            Statement::FunctionDeclaration(function) => {
                self.add_function(function, function.span);
            }
            Statement::VariableDeclaration(it) => self.add_variable(it, it.span),
            Statement::ExportDeclaration(it) => {
                self.is_exported = true;
                match &it.declaration {
                    Declaration::FunctionDeclaration(function) => {
                        self.add_function(function, function.span);
                    }
                    Declaration::VariableDeclaration(variable) => {
                        self.add_variable(variable, variable.span);
                    }
                    _ => {}
                }
                self.is_exported = false;
            }
            _ => {}
        }
        walk::walk_statement(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.depth += 1;
        walk::walk_function(self, it, flags);
        self.depth -= 1;
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.depth += 1;
        walk::walk_arrow_function_expression(self, it);
        self.depth -= 1;
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        let is_private = it.body.body.iter().any(|it| {
            let is_named = matches!(it.property_key(), Some(PropertyKey::PrivateIdentifier(_)));
            let accessibility = match it {
                ClassElement::MethodDefinition(it) => it.accessibility,
                ClassElement::PropertyDefinition(it) => it.accessibility,
                _ => None,
            };
            is_named
                || matches!(
                    accessibility,
                    Some(TSAccessibility::Private | TSAccessibility::Protected)
                )
        });
        let outer = self
            .class
            .replace((is_private, it.type_parameters.is_some()));
        let mut names: FxHashSet<String> = FxHashSet::default();
        for element in &it.body.body {
            if let Some(name) = element.property_key().and_then(PropertyKey::static_name) {
                names.extend(name.as_str().map(str::to_owned));
            }
            if let ClassElement::MethodDefinition(method) = element {
                self.add_method(method, it.heritage.is_some());
            } else if let Some(name) = element.property_key().and_then(PropertyKey::static_name) {
                self.program
                    .defined
                    .extend(name.as_str().map(str::to_owned));
            }
        }
        for name in names {
            *self.program.members.entry(name).or_default() += 1;
        }
        walk::walk_class(self, it);
        self.class = outer;
    }

    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        let name = it.key.static_name();
        self.program
            .defined
            .extend(name.and_then(|it| it.as_str().map(str::to_owned)));
        walk::walk_object_property(self, it);
    }

    fn visit_assignment_target(&mut self, it: &AssignmentTarget<'a>) {
        if let AssignmentTarget::StaticMemberExpression(it) = it {
            self.program.defined.insert(it.property.name.to_string());
        }
        walk::walk_assignment_target(self, it);
    }

    fn visit_import_declaration(&mut self, it: &ImportDeclaration<'a>) {
        for specifier in it.specifiers.iter().flatten() {
            if let ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) = specifier {
                self.program.namespaces.push((self.place, it.span));
            }
            if let ImportDeclarationSpecifier::ImportSpecifier(it) = specifier
                && let ModuleExportName::IdentifierName(imported) = &it.imported
            {
                self.program.imports.push((
                    self.place,
                    it.span,
                    imported.name.to_string(),
                    it.local.name.to_string(),
                ));
            }
        }
    }

    fn visit_export_all_declaration(&mut self, it: &ExportAllDeclaration<'a>) {
        let found = if it.exported.is_some() {
            &mut self.program.namespaces
        } else {
            &mut self.program.stars
        };
        found.push((self.place, it.span));
    }

    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
        self.program.namespaces.push((self.place, it.span));
        walk::walk_import_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        let callee = match &it.callee {
            Expression::Identifier(id) => Some((id.span, false)),
            Expression::StaticMemberExpression(member) => Some((member.property.span, true)),
            _ => None,
        };
        if let Some((callee, is_method)) = callee.filter(|_| self.is_typescript) {
            let mut is_spread = false;
            let arguments = it.arguments.iter().map(|it| {
                is_spread |= it.is_spread();
                match it {
                    _ if is_spread => Passed::Unknown,
                    Argument::ArrayExpression(it) => Passed::Array(it.span),
                    Argument::StringLiteral(it) => match it.value.as_str() {
                        Some(name) if can_be_name(name) => Passed::Name(name.to_owned()),
                        _ => Passed::At(it.span, None),
                    },
                    Argument::Identifier(id) => {
                        let symbol = id
                            .reference_id
                            .get()
                            .and_then(|it| self.scoping.get_reference(it).symbol_id());
                        Passed::At(id.span, symbol)
                    }
                    it => Passed::At(it.span(), None),
                }
            });
            let arguments = arguments.collect();
            self.program.calls.push(Call {
                place: self.place,
                callee,
                is_method,
                arguments,
            });
        }
        walk::walk_call_expression(self, it);
    }
}
