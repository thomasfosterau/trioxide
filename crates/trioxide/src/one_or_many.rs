//! A copy of functions that take values of several kinds for each kind.
//!
//! ```ts
//! add(items: Item | Item[]) {
//!     if (Array.isArray(items)) this.items.push(...items);
//!     else this.items.push(items);
//! }
//! ```
//!
//! Compiled as it is, `items` would hold any value, so every `Item` would be an object. TypeScript
//! knows for most calls whether they pass an array, though. Those call `add$kind_l` or
//! `add$kind_L` instead, two copies in which the test is `true` or `false`. This comes before the
//! JS passes, which remove the types and then the branches that never run.
//!
//! The same goes for `typeof it === "string"`, `it instanceof Item`, `it === undefined` and others,
//! and for functions with several signatures. A function that only passes a parameter on to such a
//! function is copied too.
//!
//! A method is only copied if no other object can stand in for one of its class.

use std::collections::BTreeMap;

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrowFunctionExpression, AssignmentTarget, BinaryExpression, BindingPattern,
        CallExpression, Class, ClassElement, ConditionalExpression, Declaration, DoWhileStatement,
        ExportAllDeclaration, Expression, ForInStatement, ForOfStatement, ForStatement,
        FormalParameters, Function, IdentifierReference, IfStatement, ImportDeclaration,
        ImportDeclarationSpecifier, ImportExpression, MethodDefinition, MethodDefinitionKind,
        MethodDefinitionType, ModuleExportName, ObjectProperty, ObjectPropertyKind, PropertyKey,
        Statement, TSAccessibility, TSType, UnaryExpression, VariableDeclaration,
        VariableDeclarationKind, WhileStatement,
    },
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_semantic::{AstNodes, Scoping, Semantic, SemanticBuilder};
use oxc_span::{GetSpan as _, Span};
use oxc_syntax::{
    operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator},
    scope::ScopeFlags,
    symbol::{SymbolFlags, SymbolId},
};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_common::ModuleId;
use trioxide_project::{ImportTarget, Module};
use trioxide_types::{ClassId, Type, TypeOracle};

use crate::{
    kinds::{Kinds, is_of_built_ins},
    text_edits::{Edit, apply},
};

/// What separates the name of a function from what its copy is for: the kinds of each parameter
/// that is tested. `copies.rs` in `trioxide_translate` looks for this too.
const COPY: &str = "$kind_";

/// How large all copies can be together.
const MOST_TEXT: usize = 400_000;

/// The sources of the modules that change, by their places.
pub(crate) fn split(oracle: &mut dyn TypeOracle, modules: &[Module]) -> Vec<(usize, String)> {
    let is_known = modules.iter().any(|it| it.source_type.is_typescript());
    if !is_known || modules.iter().any(|it| it.source.contains(COPY)) {
        return Vec::new();
    }
    let mut program = Program::default();
    for (place, module) in modules.iter().enumerate() {
        program.read(place, module);
    }
    program.leave_out();
    program.plan(oracle, modules)
}

/// Where the name of a function or class is declared.
type Name = (ModuleId, Span);

/// A function that may test its parameters.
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
    /// The type that it is declared to return.
    returns: Option<Span>,
    /// The other signatures: the name and the type that each returns, if that has no type
    /// parameters.
    signatures: Vec<Signature>,
}

/// One of several signatures of a function: its name, and what it returns.
type Signature = (Span, Option<Span>);

/// A parameter.
#[derive(Debug)]
struct Parameter {
    index: usize,
    symbol: SymbolId,
    /// Its type, if that can be narrowed.
    ty: Option<Span>,
    /// The `?` after its name.
    optional: Option<Span>,
    /// Whether something assigns it. It still has what calls pass where it is tested.
    is_assigned: bool,
    tests: Vec<(Span, Test)>,
    /// What it is tested for here, or by what gets it from here.
    tested: Vec<Test>,
}

/// What a test says of values, by their kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Test {
    /// The kinds for which it is `true`.
    holds: Kinds,
    /// Those for which it is `false`.
    fails: Kinds,
    /// Whether it asks for `undefined`. Types leave that out where they shouldn't, as for
    /// `list[index]`.
    is_strict: bool,
}

impl Test {
    /// One that is `true` for these kinds and `false` for the others.
    fn of(holds: Kinds) -> Self {
        Self {
            holds,
            fails: holds.others(),
            is_strict: Kinds::UNDEFINED.is_in(holds) && holds.is_in(Kinds::NULLISH),
        }
    }

    fn not(self) -> Self {
        Self {
            holds: self.fails,
            fails: self.holds,
            ..self
        }
    }

    /// Whether a value is `true` as a condition.
    fn truth() -> Self {
        let holds = Kinds::SYMBOL
            .or(Kinds::FUNCTION)
            .or(Kinds::ARRAY)
            .or(Kinds::OBJECT);
        Self {
            holds,
            fails: Kinds::NULLISH,
            is_strict: true,
        }
    }

    /// What it is for a value, if that is certain.
    fn result(self, value: Value) -> Option<bool> {
        let mut kinds = value.kinds;
        if self.is_strict && !value.is_sure {
            kinds = kinds.or(Kinds::UNDEFINED);
        }
        if kinds.is_in(self.holds) {
            return Some(true);
        }
        kinds.is_in(self.fails).then_some(false)
    }
}

/// What is known of a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Value {
    kinds: Kinds,
    /// Whether it is certain that it isn't `undefined`, if `kinds` says that.
    is_sure: bool,
}

impl Value {
    const UNKNOWN: Self = Self {
        kinds: Kinds::ANY,
        is_sure: true,
    };

    const fn sure(kinds: Kinds) -> Self {
        Self {
            kinds,
            is_sure: true,
        }
    }

    /// As much of this as tests can tell.
    fn as_tested(self, tests: &[Test]) -> Self {
        let mut kinds = Kinds::ANY;
        let mut is_sure = true;
        for test in tests {
            match test.result(self) {
                Some(true) => kinds = kinds.and(test.fails.others()),
                Some(false) => kinds = kinds.and(test.holds.others()),
                None if test.is_strict => is_sure &= self.is_sure,
                None => {}
            }
        }
        if kinds == Kinds::ANY {
            return Self::UNKNOWN;
        }
        Self { kinds, is_sure }
    }
}

/// What a copy is for: each parameter that is tested, and the signature if that says more of the
/// result.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Copied {
    values: Vec<Value>,
    signature: Option<usize>,
}

impl Copied {
    fn name(&self) -> String {
        let values = self.values.iter().map(|it| {
            if *it == Value::UNKNOWN {
                return String::new();
            }
            let maybe = if it.is_sure { "" } else { "$" };
            format!("{}{maybe}", it.kinds.letters())
        });
        let mut name = format!("{COPY}{}", values.collect::<Vec<_>>().join("_"));
        if let Some(signature) = self.signature {
            name.push_str(&format!("${signature}"));
        }
        name
    }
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

#[derive(Debug, Clone, Copy)]
enum Passed {
    /// What the syntax says.
    Known(Kinds),
    /// It is or comes after `...values`.
    Unknown,
    /// An expression.
    At {
        span: Span,
        /// The variable that it is.
        symbol: Option<SymbolId>,
        lack: Lack,
    },
}

/// Whether an expression can be `undefined` although its type says otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lack {
    No,
    Maybe,
    /// It is an element.
    Likely,
}

/// What tells whether something else could be an instance of a class.
#[derive(Debug)]
struct ClassInfo {
    members: Vec<String>,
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
    /// The names of properties that the program gives functions.
    of_functions: FxHashSet<String>,
    /// Whether it gives them others too.
    has_other_functions: bool,
    /// Whether the program can see which methods an object has.
    sees_methods: bool,
    /// The names that each import of a module imports, with their own ones, and where to add more.
    imports: Vec<(usize, Span, String, String)>,
    /// Where modules get an object with all exports of another one.
    namespaces: Vec<(usize, Span)>,
    /// `export * from "…"`.
    stars: Vec<(usize, Span)>,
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
                let mut members = Vec::new();
                for it in &it.body.body {
                    if let ClassElement::MethodDefinition(it) = it
                        && it.kind == MethodDefinitionKind::Constructor
                    {
                        // `constructor(readonly name: string)` declares a property.
                        let parameters = it.value.params.items.iter();
                        let declared =
                            parameters.filter(|it| it.accessibility.is_some() || it.readonly);
                        let names = declared.filter_map(|it| it.pattern.get_identifier_name());
                        members.extend(names.map(|it| it.to_string()));
                        continue;
                    }
                    let Some(key) = it.property_key() else {
                        continue;
                    };
                    // Nothing else has a private member.
                    let name = key.static_name();
                    let name = name.as_ref().map_or("#", |it| it.as_str().unwrap_or("#"));
                    if key.is_private_identifier() || !it.r#static() {
                        members.push(name.to_owned());
                    } else {
                        self.of_functions.insert(name.to_owned());
                    }
                }
                self.classes.insert(id, ClassInfo { members, heritage });
                if let Some(name) = &it.id {
                    self.class_names.insert((module.id, name.span), id);
                }
            }
        }
        self.read_functions(&semantic);
        let mut reader = Reader {
            place,
            module: module.id,
            scoping: semantic.scoping(),
            nodes: semantic.nodes(),
            is_typescript: module.source_type.is_typescript(),
            program: self,
            class: None,
            overloaded: FxHashMap::default(),
            signatures: Vec::new(),
            is_declared: false,
            is_exported: false,
            depth: 0,
        };
        reader.visit_program(&parsed.program);
    }

    /// Finds the properties that a module gives functions.
    fn read_functions(&mut self, semantic: &Semantic<'_>) {
        let (nodes, scoping) = (semantic.nodes(), semantic.scoping());
        let is_function = |it: &Expression<'_>| match it.get_inner_expression() {
            Expression::Identifier(id) => {
                let symbol = id
                    .reference_id
                    .get()
                    .and_then(|it| scoping.get_reference(it).symbol_id());
                symbol.is_some_and(|it| match nodes.kind(scoping.symbol_declaration(it)) {
                    AstKind::VariableDeclarator(it) => it.init.as_ref().is_some_and(|it| {
                        let it = it.get_inner_expression();
                        it.is_function() || matches!(it, Expression::CallExpression(_))
                    }),
                    it => !matches!(it, AstKind::Class(_) | AstKind::FormalParameter(_)),
                })
            }
            it => it.is_function(),
        };
        for node in nodes.iter() {
            match node.kind() {
                AstKind::AssignmentExpression(it) => match &it.left {
                    AssignmentTarget::StaticMemberExpression(it) if is_function(&it.object) => {
                        self.of_functions.insert(it.property.name.to_string());
                    }
                    AssignmentTarget::ComputedMemberExpression(it) if is_function(&it.object) => {
                        self.has_other_functions = true;
                    }
                    _ => {}
                },
                // `Object.assign(function, { … })`, or `defineProperty`.
                AstKind::CallExpression(it) => {
                    let mut arguments = it.arguments.iter().filter_map(Argument::as_expression);
                    let is_of_object = matches!(&it.callee, Expression::StaticMemberExpression(it)
                        if matches!(&it.object, Expression::Identifier(id) if id.name == "Object")
                            && matches!(it.property.name.as_str(),
                                "assign" | "defineProperty" | "defineProperties" | "setPrototypeOf"));
                    if is_of_object && arguments.next().is_some_and(is_function) {
                        for it in arguments {
                            let Expression::ObjectExpression(it) = it else {
                                self.has_other_functions = true;
                                continue;
                            };
                            for it in &it.properties {
                                let name = match it {
                                    ObjectPropertyKind::ObjectProperty(it) => it.key.static_name(),
                                    ObjectPropertyKind::SpreadProperty(_) => None,
                                };
                                match name.as_ref().and_then(|it| it.as_str()) {
                                    Some(name) => {
                                        self.of_functions.insert(name.to_owned());
                                    }
                                    None => self.has_other_functions = true,
                                }
                            }
                        }
                    }
                }
                AstKind::TSNamespaceDeclaration(_) => self.has_other_functions = true,
                _ => {}
            }
        }
    }

    /// Whether only objects made for it have a property with this name.
    fn is_own(&self, name: &str) -> bool {
        !is_of_built_ins(name) && !self.has_other_functions && !self.of_functions.contains(name)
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

    /// The kinds that values of a type can be of.
    fn kinds(&self, oracle: &mut dyn TypeOracle, ty: &Type) -> Kinds {
        match ty {
            Type::Unknown | Type::Never => Kinds::ANY,
            Type::Number(_) => Kinds::NUMBER,
            Type::Boolean => Kinds::BOOLEAN,
            Type::String => Kinds::STRING,
            Type::BigInt => Kinds::BIGINT,
            Type::Symbol => Kinds::SYMBOL,
            Type::Null => Kinds::NULL,
            Type::Undefined => Kinds::UNDEFINED,
            Type::Array(_) | Type::Tuple(_) => Kinds::ARRAY,
            Type::Function(..) => Kinds::FUNCTION,
            Type::TypedArray(_) | Type::BuiltIn(_) => Kinds::OBJECT,
            Type::Union(all) => all
                .iter()
                .fold(Kinds::NONE, |kinds, it| kinds.or(self.kinds(oracle, it))),
            // A string has every type whose properties it has.
            Type::Object(shape) => {
                let mut names = shape.properties.iter();
                if names.any(|(name, _)| self.is_own(name)) {
                    Kinds::OBJECT
                } else {
                    Kinds::ANY
                }
            }
            Type::Instance(class) => {
                if self.is_nothing_else(oracle, *class) {
                    Kinds::OBJECT
                } else {
                    Kinds::ANY
                }
            }
        }
    }

    /// Whether all values with the type of a class are objects that aren't arrays.
    fn is_nothing_else(&self, oracle: &mut dyn TypeOracle, class: ClassId) -> bool {
        let mut class = class;
        let mut has_own = false;
        for _ in 0..64 {
            let Some(info) = self.classes.get(&class) else {
                return false;
            };
            has_own |= info.members.iter().any(|it| self.is_own(it));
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
    fn resolve(&mut self, oracle: &mut dyn TypeOracle, modules: &[Module]) -> Vec<Resolved> {
        let mut by_name: FxHashMap<Name, (usize, Option<usize>)> = FxHashMap::default();
        for (index, it) in self.tested.iter().enumerate() {
            by_name.insert(it.at, (index, None));
            for (place, (name, returns)) in it.signatures.iter().enumerate() {
                let place = returns.is_some().then_some(place);
                by_name.insert((it.at.0, *name), (index, place));
            }
        }
        let mut found = Vec::new();
        let mut names: FxHashSet<String> = FxHashSet::default();
        let mut seen: FxHashSet<usize> = FxHashSet::default();
        loop {
            let count = names.len();
            let tested = self.tested.iter();
            let tested = tested.filter(|it| it.parameters.iter().any(Parameter::is_tested));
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
                if let Some(&(callee, signature)) =
                    callee.filter(|it| is_method(it.0) == call.is_method)
                {
                    found.push(Resolved {
                        call: index,
                        callee,
                        signature,
                    });
                }
            }
            loop {
                let mut passed: FxHashMap<(usize, SymbolId), Vec<Test>> = FxHashMap::default();
                for it in &found {
                    let call = &self.calls[it.call];
                    let parameters = self.tested[it.callee].parameters.iter();
                    for it in parameters.filter(|it| it.is_tested()) {
                        if let Some(Passed::At {
                            symbol: Some(symbol),
                            ..
                        }) = call.arguments.get(it.index)
                        {
                            let tests = passed.entry((call.place, *symbol)).or_default();
                            tests.extend(&it.tested);
                        }
                    }
                }
                let mut has_more = false;
                for tested in &mut self.tested {
                    for it in tested.parameters.iter_mut().filter(|it| !it.is_assigned) {
                        for test in passed.get(&(tested.place, it.symbol)).into_iter().flatten() {
                            if !it.tested.contains(test) {
                                it.tested.push(*test);
                                has_more = true;
                            }
                        }
                    }
                }
                if !has_more {
                    break;
                }
            }
        }
    }

    /// What a call passes for each tested parameter, where `known` says it for variables.
    fn copied(
        &self,
        oracle: &mut dyn TypeOracle,
        module: ModuleId,
        call: Resolved,
        known: &FxHashMap<SymbolId, Value>,
    ) -> Option<Copied> {
        let arguments = &self.calls[call.call].arguments;
        let has_all = !arguments.iter().any(|it| matches!(it, Passed::Unknown));
        let tested = &self.tested[call.callee];
        let mut values = Vec::new();
        for it in tested.parameters.iter().filter(|it| it.is_tested()) {
            let value = match arguments.get(it.index) {
                Some(Passed::Known(kinds)) => Value::sure(*kinds),
                Some(Passed::At { span, symbol, lack }) => {
                    let ty = oracle.type_at(module, *span);
                    let kinds = ty.map_or(Kinds::ANY, |it| self.kinds(oracle, &it));
                    let is_element = *lack == Lack::Likely
                        && it.tested.iter().any(|it| *it != Test::of(Kinds::ARRAY));
                    let kinds = if is_element {
                        kinds.or(Kinds::UNDEFINED)
                    } else {
                        kinds
                    };
                    match symbol.and_then(|it| known.get(&it)) {
                        Some(known) => Value {
                            kinds: kinds.and(known.kinds),
                            is_sure: known.is_sure && !Kinds::UNDEFINED.is_in(known.kinds)
                                || *lack == Lack::No,
                        },
                        None => Value {
                            kinds,
                            is_sure: *lack == Lack::No,
                        },
                    }
                }
                None if has_all => Value::sure(Kinds::UNDEFINED),
                _ => Value::UNKNOWN,
            };
            values.push(value.as_tested(&it.tested));
        }
        let is_known = values.iter().any(|it| *it != Value::UNKNOWN);
        is_known.then_some(Copied {
            values,
            signature: call.signature,
        })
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

    fn plan(&mut self, oracle: &mut dyn TypeOracle, modules: &[Module]) -> Vec<(usize, String)> {
        let calls = self.resolve(oracle, modules);
        let mut plan = Plan::default();
        // What the calls become, in the program and in the copies that say nothing else of them.
        let mut plain: Vec<(usize, Edit)> = Vec::new();
        for &it in &calls {
            let module = modules[self.calls[it.call].place].id;
            if let Some(copied) = self.copied(oracle, module, it, &FxHashMap::default())
                && let Some(edit) = plan.rename(self, modules, it, &copied)
            {
                plain.push((it.call, edit));
            }
        }
        let mut edits: Vec<(usize, Edit)> = plain
            .iter()
            .map(|(call, edit)| (self.calls[*call].place, edit.clone()))
            .collect();
        let mut texts = Vec::new();
        let mut size = 0;
        let mut next = 0;
        while let Some((function, copied)) = plan.copies.get(next).cloned() {
            next += 1;
            let tested = &self.tested[function];
            size += tested.whole.size() as usize;
            if size > MOST_TEXT {
                return Vec::new();
            }
            let is_inside =
                |it: &Call| it.place == tested.place && tested.whole.contains_inclusive(it.callee);
            let inside = plain.iter().filter(|it| is_inside(&self.calls[it.0]));
            let mut own: FxHashMap<usize, Edit> = inside.cloned().collect();
            let parameters = tested.parameters.iter().filter(|it| it.is_tested());
            let parameters: Vec<(&Parameter, Value)> = parameters
                .zip(copied.values.iter().copied())
                .filter(|(_, value)| *value != Value::UNKNOWN)
                .collect();
            let known = parameters
                .iter()
                .filter(|(it, _)| !it.is_assigned)
                .map(|(it, value)| (it.symbol, *value))
                .collect();
            for &it in &calls {
                let call = &self.calls[it.call];
                if is_inside(call)
                    && let Some(copied) = self.copied(oracle, modules[call.place].id, it, &known)
                    && let Some(edit) = plan.rename(self, modules, it, &copied)
                {
                    own.insert(it.call, edit);
                }
            }
            let mut own: Vec<Edit> = own.into_values().collect();
            let source = &modules[tested.place].source;
            own.push(Edit::insert(tested.at.1.end, copied.name()));
            for (it, value) in parameters {
                own.extend(it.narrowed(oracle, &modules[tested.place], value));
                own.extend(it.tests.iter().filter_map(|(span, test)| {
                    Some(Edit {
                        span: *span,
                        text: test.result(value)?.to_string(),
                    })
                }));
            }
            let signature = copied.signature.and_then(|it| tested.signatures[it].1);
            if let (Some(returns), Some(signature)) = (tested.returns, signature) {
                own.push(Edit {
                    span: returns,
                    text: signature.source_text(source).to_owned(),
                });
            }
            let text = apply(source, tested.whole, own);
            texts.push(((function, copied), text));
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
        changed.collect()
    }
}

/// A call of a function that is known, with the signature that it uses.
#[derive(Debug, Clone, Copy)]
struct Resolved {
    call: usize,
    callee: usize,
    signature: Option<usize>,
}

impl Parameter {
    fn is_tested(&self) -> bool {
        !self.tested.is_empty()
    }

    /// Gives it the type that it has in a copy.
    fn narrowed(&self, oracle: &mut dyn TypeOracle, module: &Module, value: Value) -> Vec<Edit> {
        let mut edits = Vec::new();
        let kinds = if value.is_sure {
            value.kinds
        } else {
            value.kinds.or(Kinds::UNDEFINED)
        };
        if self.is_assigned {
            return edits;
        }
        if let Some(ty) = self.ty {
            let flags = oracle.type_flags_at(module.id, ty);
            let text = ty.source_text(&module.source);
            let is_known = !matches!(text, "any" | "unknown" | "{}" | "object")
                && !flags.is_some_and(|it| it.any || it.unknown);
            if let Some(text) = kinds.narrowed(text, is_known) {
                edits.push(Edit { span: ty, text });
            }
        }
        if let Some(span) = self.optional
            && kinds.and(Kinds::UNDEFINED) == Kinds::NONE
        {
            edits.push(Edit {
                span,
                text: String::new(),
            });
        }
        edits
    }
}

/// The copies that a program gets.
#[derive(Default)]
struct Plan {
    /// Which function each is of, and for what.
    copies: Vec<(usize, Copied)>,
    /// Those that other modules import.
    exported: FxHashSet<(usize, Copied)>,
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
        resolved: Resolved,
        copied: &Copied,
    ) -> Option<Edit> {
        let (call, callee) = (&program.calls[resolved.call], resolved.callee);
        let name = copied.name();
        let copy = (callee, copied.clone());
        if program.tested[callee].place != call.place && !call.is_method {
            let specifier = program.import(modules, call, callee)?;
            self.exported.insert(copy.clone());
            if self.imported.insert((call.place, specifier, name.clone())) {
                let local = call.callee.source_text(&modules[call.place].source);
                let imported = &program.tested[callee].name;
                let text = format!(", {imported}{name} as {local}{name}");
                let edit = Edit::insert(specifier.end, text);
                self.imports.push((call.place, edit));
            }
        }
        if !self.copies.contains(&copy) {
            self.copies.push(copy);
        }
        Some(Edit::insert(call.callee.end, name))
    }
}

/// Collects what a module declares and calls.
struct Reader<'s, 'p> {
    place: usize,
    module: ModuleId,
    scoping: &'s Scoping,
    nodes: &'s AstNodes<'s>,
    is_typescript: bool,
    program: &'p mut Program,
    /// Whether the class that this is in has private members, another class or a decorator, and
    /// whether it has type parameters.
    class: Option<(bool, bool)>,
    /// The signatures of the functions with several, which come before the function.
    overloaded: FxHashMap<String, Vec<Signature>>,
    /// The same for the method that comes next.
    signatures: Vec<(String, Signature)>,
    /// Whether the class that this is in is only declared.
    is_declared: bool,
    is_exported: bool,
    /// How many functions this is in.
    depth: usize,
}

/// Finds the tests of parameters.
struct Tests<'s> {
    scoping: &'s Scoping,
    symbols: Vec<SymbolId>,
    /// Where each is first assigned.
    assigned: Vec<Option<u32>>,
    found: Vec<Vec<(Span, Test)>>,
    /// The loops and functions that this is in.
    around: Vec<Span>,
}

impl Tests<'_> {
    /// Notes a test of a variable.
    fn add(&mut self, id: &IdentifierReference<'_>, span: Span, test: Test) {
        let symbol = symbol_of(self.scoping, id);
        let index = symbol.and_then(|it| self.symbols.iter().position(|own| *own == it));
        let Some(index) = index else { return };
        let is_first = self.assigned[index]
            .is_none_or(|at| span.end <= at && !self.around.iter().any(|it| it.end > at));
        if is_first {
            self.found[index].push((span, test));
        }
    }

    /// Notes whether an expression that only matters as a condition is a variable.
    fn condition(&mut self, it: &Expression<'_>) {
        match it {
            Expression::Identifier(id) => self.add(id, id.span, Test::truth()),
            Expression::LogicalExpression(it) if it.operator != LogicalOperator::Coalesce => {
                self.condition(&it.left);
                self.condition(&it.right);
            }
            Expression::ParenthesizedExpression(it) => self.condition(&it.expression),
            _ => {}
        }
    }

    fn around(&mut self, span: Span, visit: impl FnOnce(&mut Self)) {
        self.around.push(span);
        visit(self);
        self.around.pop();
    }
}

fn symbol_of(scoping: &Scoping, it: &IdentifierReference<'_>) -> Option<SymbolId> {
    let reference = it.reference_id.get()?;
    scoping.get_reference(reference).symbol_id()
}

impl<'a> Visit<'a> for Tests<'_> {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(member) = &it.callee
            && member.property.name == "isArray"
            && !it.optional
            && !member.optional
            && let Expression::Identifier(object) = &member.object
            && object.name == "Array"
            && let [Argument::Identifier(argument)] = &it.arguments[..]
            && is_global(self.scoping, object)
        {
            self.add(argument, it.span, Test::of(Kinds::ARRAY));
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        let is_other = match it.operator {
            BinaryOperator::StrictEquality | BinaryOperator::Equality => Some(false),
            BinaryOperator::StrictInequality | BinaryOperator::Inequality => Some(true),
            _ => None,
        };
        let is_loose = matches!(
            it.operator,
            BinaryOperator::Equality | BinaryOperator::Inequality
        );
        if let Some(is_other) = is_other {
            for (value, to) in [(&it.left, &it.right), (&it.right, &it.left)] {
                let (id, test) = match (value, to) {
                    (Expression::UnaryExpression(of), Expression::StringLiteral(name))
                        if of.operator == UnaryOperator::Typeof =>
                    {
                        let Expression::Identifier(id) = &of.argument else {
                            continue;
                        };
                        (
                            id,
                            name.value.as_str().and_then(Kinds::of_name).map(Test::of),
                        )
                    }
                    (Expression::Identifier(id), Expression::NullLiteral(_)) => {
                        let kinds = if is_loose {
                            Kinds::NULLISH
                        } else {
                            Kinds::NULL
                        };
                        (id, Some(Test::of(kinds)))
                    }
                    (Expression::Identifier(id), Expression::Identifier(of))
                        if of.name == "undefined" && is_global(self.scoping, of) =>
                    {
                        let kinds = if is_loose {
                            Kinds::NULLISH
                        } else {
                            Kinds::UNDEFINED
                        };
                        (id, Some(Test::of(kinds)))
                    }
                    _ => continue,
                };
                if let Some(test) = test {
                    self.add(id, it.span, if is_other { test.not() } else { test });
                }
            }
        }
        if it.operator == BinaryOperator::Instanceof
            && let (Expression::Identifier(id), Expression::Identifier(_)) = (&it.left, &it.right)
        {
            let objects = Kinds::FUNCTION.or(Kinds::ARRAY).or(Kinds::OBJECT);
            let test = Test {
                holds: Kinds::NONE,
                fails: objects.others(),
                is_strict: false,
            };
            self.add(id, it.span, test);
        }
        walk::walk_binary_expression(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        if it.operator == UnaryOperator::LogicalNot {
            self.condition(&it.argument);
        }
        walk::walk_unary_expression(self, it);
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        self.condition(&it.test);
        walk::walk_if_statement(self, it);
    }

    fn visit_conditional_expression(&mut self, it: &ConditionalExpression<'a>) {
        self.condition(&it.test);
        walk::walk_conditional_expression(self, it);
    }

    fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
        self.around(it.span, |this| walk::walk_for_statement(this, it));
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        self.around(it.span, |this| walk::walk_for_in_statement(this, it));
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        self.around(it.span, |this| walk::walk_for_of_statement(this, it));
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        self.around(it.span, |this| walk::walk_while_statement(this, it));
    }

    fn visit_do_while_statement(&mut self, it: &DoWhileStatement<'a>) {
        self.around(it.span, |this| walk::walk_do_while_statement(this, it));
    }

    // These can run after anything else.
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        let whole = Span::new(it.span.start, u32::MAX);
        self.around(whole, |this| walk::walk_function(this, it, flags));
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let whole = Span::new(it.span.start, u32::MAX);
        self.around(whole, |this| {
            walk::walk_arrow_function_expression(this, it);
        });
    }
}

/// One of several signatures.
fn signature(name: Span, it: &Function<'_>) -> Signature {
    let returns = it.type_parameters.is_none().then(|| returned(it));
    (name, returns.flatten())
}

/// The type that a function is declared to return.
fn returned(it: &Function<'_>) -> Option<Span> {
    let ty = &it.return_type.as_ref()?.type_annotation;
    // `this is Item` is about a parameter.
    (!matches!(ty, TSType::TSTypePredicate(_))).then(|| ty.span())
}

fn is_global(scoping: &Scoping, it: &IdentifierReference<'_>) -> bool {
    let reference = it.reference_id.get();
    reference.is_some_and(|it| scoping.get_reference(it).symbol_id().is_none())
}

impl Reader<'_, '_> {
    /// What a call passes.
    fn passed(&self, it: &Expression<'_>) -> Passed {
        match it {
            Expression::ArrayExpression(_) => Passed::Known(Kinds::ARRAY),
            Expression::ObjectExpression(_) => Passed::Known(Kinds::OBJECT),
            it if it.is_function() => Passed::Known(Kinds::FUNCTION),
            Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => {
                Passed::Known(Kinds::STRING)
            }
            Expression::NumericLiteral(_) => Passed::Known(Kinds::NUMBER),
            Expression::BooleanLiteral(_) => Passed::Known(Kinds::BOOLEAN),
            Expression::NullLiteral(_) => Passed::Known(Kinds::NULL),
            it => Passed::At {
                span: it.span(),
                symbol: match it {
                    Expression::Identifier(id) => symbol_of(self.scoping, id),
                    _ => None,
                },
                lack: self.lack(it, 0),
            },
        }
    }

    /// Whether an expression can be `undefined` although its type says otherwise.
    fn lack(&self, it: &Expression<'_>, depth: usize) -> Lack {
        match it {
            Expression::ComputedMemberExpression(_) => Lack::Likely,
            Expression::ParenthesizedExpression(it) => self.lack(&it.expression, depth),
            Expression::TSNonNullExpression(it) => self.lack(&it.expression, depth),
            Expression::TSAsExpression(it) => self.lack(&it.expression, depth),
            Expression::Identifier(id) if depth < 8 => {
                let Some(symbol) = symbol_of(self.scoping, id) else {
                    return Lack::Maybe;
                };
                let declaration = self.scoping.symbol_declaration(symbol);
                let AstKind::VariableDeclarator(it) = self.nodes.kind(declaration) else {
                    let is_code = self.scoping.symbol_flags(symbol);
                    let is_code = is_code.intersects(SymbolFlags::Function | SymbolFlags::Class);
                    return if is_code { Lack::No } else { Lack::Maybe };
                };
                let (BindingPattern::BindingIdentifier(_), Some(first)) = (&it.id, &it.init) else {
                    return Lack::Maybe;
                };
                // `index++` and `sum += 1` give a value.
                let mut writes = self.scoping.get_resolved_references(symbol);
                let is_plain = !writes.any(|it| {
                    let is_other = |node| match self.nodes.parent_kind(node) {
                        AstKind::UpdateExpression(_) => false,
                        AstKind::AssignmentExpression(it) => {
                            matches!(it.operator, AssignmentOperator::Assign)
                                || it.operator.is_logical()
                        }
                        _ => true,
                    };
                    it.is_write() && is_other(it.node_id())
                });
                match self.lack(first, depth + 1) {
                    Lack::No if !is_plain => Lack::Maybe,
                    lack => lack,
                }
            }
            Expression::BinaryExpression(_)
            | Expression::NewExpression(_)
            | Expression::TemplateLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::ArrayExpression(_)
            | Expression::ObjectExpression(_)
            | Expression::RegExpLiteral(_)
            | Expression::ThisExpression(_)
            | Expression::UpdateExpression(_) => Lack::No,
            Expression::UnaryExpression(it) if it.operator != UnaryOperator::Void => Lack::No,
            it if it.is_function() => Lack::No,
            _ => Lack::Maybe,
        }
    }

    /// Adds a function that could test parameters.
    fn add(
        &mut self,
        (name, at): (&str, Span),
        whole: Span,
        parameters: &FormalParameters<'_>,
        can_narrow: bool,
        method: Option<bool>,
        (returns, signatures): (Option<Span>, Vec<Signature>),
        visit: impl FnOnce(&mut Tests<'_>),
    ) {
        // A function in another one would need a copy in each copy of that.
        if !self.is_typescript || self.depth > 0 {
            return;
        }
        let mut symbols = Vec::new();
        let mut assigned = Vec::new();
        let mut places = Vec::new();
        for (index, it) in parameters.items.iter().enumerate() {
            let is_plain = it.initializer.is_none() && it.decorators.is_empty();
            if let BindingPattern::BindingIdentifier(id) = &it.pattern
                && is_plain
                && let Some(symbol) = id.symbol_id.get()
            {
                symbols.push(symbol);
                let references = self.scoping.get_resolved_references(symbol);
                let written = references.filter(|it| it.is_write());
                let first = written
                    .map(|it| self.nodes.kind(it.node_id()).span().start)
                    .min();
                assigned.push(first);
                let ty = it.type_annotation.as_ref().filter(|_| can_narrow);
                places.push(Parameter {
                    index,
                    symbol,
                    ty: ty.map(|it| it.type_annotation.span()),
                    // Only spaces and comments can come before it.
                    optional: it.optional.then(|| Span::new(id.span.end, id.span.end)),
                    is_assigned: first.is_some(),
                    tests: Vec::new(),
                    tested: Vec::new(),
                });
            }
        }
        let mut tests = Tests {
            scoping: self.scoping,
            found: symbols.iter().map(|_| Vec::new()).collect(),
            symbols,
            assigned,
            around: Vec::new(),
        };
        visit(&mut tests);
        let parameters: Vec<Parameter> = places
            .into_iter()
            .zip(tests.found)
            .map(|(it, tests)| {
                let mut tested: Vec<Test> = Vec::new();
                for (_, test) in &tests {
                    if !tested.contains(test) {
                        tested.push(*test);
                    }
                }
                Parameter {
                    tests,
                    tested,
                    ..it
                }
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
                returns,
                signatures,
            });
        }
    }

    fn add_function(&mut self, it: &Function<'_>, whole: Span) {
        let Some(id) = &it.id else { return };
        if self.depth > 0 {
            return;
        }
        if it.body.is_none() {
            let signature = signature(id.span, it);
            let signatures = self.overloaded.entry(id.name.to_string()).or_default();
            signatures.push(signature);
        } else {
            let signatures = self.overloaded.remove(id.name.as_str());
            self.add(
                (&id.name, id.span),
                whole,
                &it.params,
                it.type_parameters.is_none(),
                None,
                (returned(it), signatures.unwrap_or_default()),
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
        let none = (None, Vec::new());
        match &declarator.init {
            Some(Expression::ArrowFunctionExpression(it)) => {
                let can_narrow = it.type_parameters.is_none();
                self.add(name, whole, &it.params, can_narrow, None, none, |tests| {
                    tests.visit_arrow_function_body(&it.body);
                });
            }
            Some(Expression::FunctionExpression(it)) if it.id.is_none() => {
                if let Some(body) = &it.body {
                    let can_narrow = it.type_parameters.is_none();
                    self.add(name, whole, &it.params, can_narrow, None, none, |tests| {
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
        let is_abstract = it.r#type == MethodDefinitionType::TSAbstractMethodDefinition;
        let Some(body) = &it.value.body else {
            if is_abstract || it.optional || self.is_declared {
                self.program.defined.insert(key.name.to_string());
            } else {
                let signature = signature(key.span, &it.value);
                self.signatures.push((key.name.to_string(), signature));
            }
            return;
        };
        let signatures = std::mem::take(&mut self.signatures).into_iter();
        let signatures = signatures.filter(|(name, _)| *name == *key.name.as_str());
        let signatures = signatures.map(|it| it.1).collect();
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
            (returned(&it.value), signatures),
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
        self.is_declared = it.declare;
        self.signatures.clear();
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
                match it.as_expression() {
                    Some(it) if !is_spread => self.passed(it),
                    _ => Passed::Unknown,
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
