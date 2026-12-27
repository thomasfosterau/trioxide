//! When the functions of a module could first run.
//!
//! ```js
//! class Long {
//!   negate() { return this.equals(MIN_VALUE) ? MIN_VALUE : … }
//! }
//! var ZERO = fromInt(0);
//! var MIN_VALUE = fromBits(0, 0x80000000 | 0);
//! ```
//!
//! Until `MIN_VALUE` has its value only `fromInt`, `fromBits` and the constructor run, so `negate`
//! never sees it without one. This follows what each statement of a module may run: functions that
//! are called by name, methods by the name of the property that is called, and with calls of
//! anything else all functions that were values by then.

use std::rc::Rc;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrayAssignmentTarget, ArrayPattern, ArrowFunctionExpression,
        AssignmentExpression, AssignmentTarget, AwaitExpression, BinaryExpression, BindingPattern,
        CallExpression, Class, ClassElement, ComputedMemberExpression, Expression, ForOfStatement,
        Function, IdentifierReference, ImportExpression, MethodDefinitionKind, NewExpression,
        ObjectAssignmentTarget, ObjectExpression, ObjectMethodKind, ObjectPattern,
        ObjectPropertyKind, PrivateFieldExpression, PropertyKey, SimpleAssignmentTarget,
        SpreadElement, Statement, StaticMemberExpression, TaggedTemplateExpression,
        TemplateLiteral, UnaryExpression, UpdateExpression, VariableDeclaration, WithStatement,
        YieldExpression,
    },
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{AstNodes, Scoping, SymbolFlags};
use oxc_syntax::{
    node::NodeId,
    operator::{BinaryOperator, UnaryOperator},
    scope::ScopeFlags,
    symbol::SymbolId,
};
use rustc_hash::{FxHashMap, FxHashSet};

/// How many functions this looks at in all for the statements of a module. All others could run
/// from the first statement on that needs more.
const MOST_WORK: usize = 100_000;

/// How far this follows variables to find out whether they only hold primitives.
const DEPTH: usize = 12;

/// The names of methods that the language and its functions call.
const IMPLICIT: [&str; 8] = [
    "toString",
    "valueOf",
    "toJSON",
    "then",
    "next",
    "return",
    "throw",
    "constructor",
];

/// Methods of built-in objects that call nothing by themselves.
const HARMLESS: [&str; 16] = [
    "add",
    "bind",
    "charAt",
    "charCodeAt",
    "clear",
    "delete",
    "get",
    "has",
    "pop",
    "push",
    "set",
    "shift",
    "slice",
    "splice",
    "startsWith",
    "unshift",
];

/// Global functions that return primitives and only have methods of what they get called.
const CONVERSIONS: [&str; 7] = [
    "BigInt",
    "Number",
    "String",
    "isFinite",
    "isNaN",
    "parseFloat",
    "parseInt",
];

/// Constructors that only go through what they get.
const COLLECTIONS: [&str; 7] = [
    "Array",
    "Float64Array",
    "Map",
    "Set",
    "Uint8Array",
    "WeakMap",
    "WeakSet",
];

/// For each function that some statement may run, the ordinal of the first such statement.
/// `statements` has the ordinals before the module's top-level statements, and their indices. Code that
/// isn't in the result doesn't run before the module's end. Nothing if it isn't known.
pub(super) fn first_runs(
    scoping: &Scoping,
    nodes: &AstNodes<'_>,
    statements: &[(u32, usize)],
) -> FirstRuns {
    let mut runs = Runs {
        scoping,
        nodes,
        summaries: FxHashMap::default(),
        values: FxHashSet::default(),
        named: FxHashMap::default(),
        accessors: Vec::new(),
        unnamed: Vec::new(),
        evaluated: FxHashSet::default(),
        has_late_accessors: false,
        work: 0,
    };
    let mut found = FirstRuns {
        functions: FxHashMap::default(),
        anything: u32::MAX,
    };
    let body = &nodes.program().body;
    for &(ordinal, index) in statements {
        let Some(ran) = body.get(index).and_then(|it| runs.run(it)) else {
            found.anything = ordinal;
            break;
        };
        for function in ran {
            found.functions.entry(function).or_insert(ordinal);
        }
    }
    found
}

/// What [`first_runs`] finds.
pub(super) struct FirstRuns {
    functions: FxHashMap<NodeId, u32>,
    /// From where on any function could run.
    anything: u32,
}

impl FirstRuns {
    /// The ordinal before which a function doesn't run.
    pub(super) fn of(&self, function: NodeId) -> u32 {
        let found = self.functions.get(&function);
        found.copied().unwrap_or(u32::MAX).min(self.anything)
    }
}

/// A function, or a class for what `new` runs, and which of its parameters only get primitives, as
/// bits.
type Called = (NodeId, u64);

/// What some code does itself, without the functions that it calls.
#[derive(Default)]
struct Summary {
    calls: Vec<Called>,
    /// The functions that it has as values.
    values: Vec<NodeId>,
    /// The classes and object literals that it evaluates.
    evaluated: Vec<NodeId>,
    /// The names of properties that it calls.
    invoked: FxHashSet<String>,
    /// The same of its own `this`.
    own_invoked: FxHashSet<String>,
    /// The names of those that it reads or sets.
    used: FxHashSet<String>,
    does: Does,
}

/// What else code may do.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "they are independent")]
struct Does {
    /// Calls a value that isn't known.
    calls_value: bool,
    /// Uses properties whose names aren't known.
    uses_any: bool,
    /// Has the language call methods, such as `toString`.
    calls_implicit: bool,
    /// Has it call methods with calculated names, such as `[Symbol.hasInstance]`.
    calls_unnamed: bool,
    /// Gives any object to code that isn't known.
    calls_any: bool,
    /// Makes getters or setters of functions.
    defines_accessors: bool,
    /// Runs code that this can't see at all.
    is_unknown: bool,
}

impl Does {
    fn add(&mut self, other: Self) {
        self.calls_value |= other.calls_value;
        self.uses_any |= other.uses_any;
        self.calls_implicit |= other.calls_implicit;
        self.calls_unnamed |= other.calls_unnamed;
        self.calls_any |= other.calls_any;
        self.defines_accessors |= other.defines_accessors;
        self.is_unknown |= other.is_unknown;
    }
}

struct Runs<'s, 'a> {
    scoping: &'s Scoping,
    nodes: &'s AstNodes<'a>,
    summaries: FxHashMap<Called, Rc<Summary>>,
    /// The functions that code which isn't known may have by now.
    values: FxHashSet<NodeId>,
    /// The methods of the classes and object literals so far.
    named: FxHashMap<String, Vec<NodeId>>,
    accessors: Vec<(Option<String>, NodeId)>,
    /// Methods with calculated names.
    unnamed: Vec<NodeId>,
    evaluated: FxHashSet<NodeId>,
    /// Whether any function can be a getter or setter by now.
    has_late_accessors: bool,
    work: usize,
}

impl<'a> Runs<'_, 'a> {
    /// The functions that a statement may run, or nothing if that may be any.
    fn run(&mut self, statement: &Statement<'a>) -> Option<FxHashSet<NodeId>> {
        let mut ran: FxHashSet<Called> = FxHashSet::default();
        let mut waiting: Vec<Called> = Vec::new();
        let mut own = Code::new(self.scoping, self.nodes, FxHashSet::default());
        own.visit_statement(statement);
        let Summary {
            calls,
            values,
            evaluated,
            mut invoked,
            mut used,
            mut own_invoked,
            mut does,
        } = own.summary;
        if does.is_unknown {
            return None;
        }
        waiting.extend(calls);
        self.values.extend(values);
        for node in evaluated {
            self.evaluate(node);
        }
        loop {
            while let Some(called) = waiting.pop() {
                if !ran.insert(called) {
                    continue;
                }
                self.work += 1;
                if self.work > MOST_WORK {
                    return None;
                }
                let summary = self.summary(called);
                does.add(summary.does);
                if does.is_unknown {
                    return None;
                }
                invoked.extend(summary.invoked.iter().cloned());
                used.extend(summary.used.iter().cloned());
                own_invoked.extend(summary.own_invoked.iter().cloned());
                self.values.extend(&summary.values);
                for node in &summary.evaluated {
                    self.evaluate(*node);
                }
                waiting.extend(&summary.calls);
            }
            // Others can be of a class that the program doesn't have.
            does.calls_any |= own_invoked.iter().any(|it| !self.named.contains_key(it));
            self.has_late_accessors |= does.defines_accessors;
            let uses = does.uses_any || !used.is_empty() || !invoked.is_empty();
            let runs_values = does.calls_value
                || does.calls_any
                || does.calls_implicit
                || !invoked.is_empty()
                || !own_invoked.is_empty()
                || self.has_late_accessors && uses;
            let mut add = |function: NodeId| {
                let called = (function, 0);
                if !ran.contains(&called) {
                    waiting.push(called);
                }
            };
            // Code can call what it reads from an object.
            if does.uses_any {
                self.values.extend(self.named.values().flatten());
            }
            for name in &used {
                self.values
                    .extend(self.named.get(name).into_iter().flatten());
            }
            for (name, function) in &self.accessors {
                let is_used = name
                    .as_ref()
                    .is_none_or(|it| used.contains(it) || invoked.contains(it));
                if is_used || does.uses_any || does.calls_any {
                    add(*function);
                }
            }
            for name in invoked.iter().chain(&own_invoked) {
                self.named
                    .get(name)
                    .into_iter()
                    .flatten()
                    .for_each(|it| add(*it));
            }
            if does.calls_implicit || does.calls_any {
                let named = IMPLICIT.iter().filter_map(|it| self.named.get(*it));
                named.flatten().for_each(|it| add(*it));
            }
            if does.calls_unnamed || does.calls_implicit || does.calls_any {
                self.unnamed.iter().for_each(|it| add(*it));
            }
            if does.calls_any {
                self.named.values().flatten().for_each(|it| add(*it));
            }
            if runs_values {
                self.values.iter().for_each(|it| add(*it));
            }
            // Descriptors of properties, `{ get: () => … }`.
            if self.has_late_accessors && uses {
                let named = ["get", "set"].iter().filter_map(|it| self.named.get(*it));
                named.flatten().for_each(|it| add(*it));
            }
            if waiting.is_empty() {
                return Some(ran.into_iter().map(|(function, _)| function).collect());
            }
        }
    }

    /// Notes the methods of a class or object literal, which there are instances of from now on.
    fn evaluate(&mut self, node: NodeId) {
        if !self.evaluated.insert(node) {
            return;
        }
        match self.nodes.kind(node) {
            AstKind::Class(class) => {
                // Anything that has the class can construct it.
                self.values.insert(node);
                for element in &class.body.body {
                    let ClassElement::MethodDefinition(it) = element else {
                        continue;
                    };
                    let name = name_of(&it.key);
                    let function = it.value.node_id.get();
                    match it.kind {
                        MethodDefinitionKind::Constructor => {}
                        MethodDefinitionKind::Method => self.add_method(name, function),
                        _ => self.accessors.push((name, function)),
                    }
                }
            }
            AstKind::ObjectExpression(object) => {
                for property in &object.properties {
                    let (key, function, is_accessor) = match property {
                        ObjectPropertyKind::ObjectProperty(it) => {
                            let Some(function) = function_of(&it.value) else {
                                continue;
                            };
                            (&it.key, function, false)
                        }
                        ObjectPropertyKind::MethodProperty(it) => {
                            let is_accessor = it.kind != ObjectMethodKind::Method;
                            (&it.key, it.value.node_id.get(), is_accessor)
                        }
                        ObjectPropertyKind::SpreadProperty(_) => continue,
                    };
                    let name = name_of(key);
                    if is_accessor {
                        self.accessors.push((name, function));
                    } else {
                        self.add_method(name, function);
                    }
                }
            }
            _ => {}
        }
    }

    fn add_method(&mut self, name: Option<String>, function: NodeId) {
        if let Some(name) = name {
            self.named.entry(name).or_default().push(function);
        } else {
            self.unnamed.push(function);
            self.values.insert(function);
        }
    }
}

/// The name that a method can be called by, if that isn't calculated.
fn name_of(key: &PropertyKey<'_>) -> Option<String> {
    if let PropertyKey::PrivateIdentifier(it) = key {
        return Some(private_name(&it.name));
    }
    Some(key.static_name()?.as_str()?.to_owned())
}

fn private_name(name: &str) -> String {
    format!("#{name}")
}

/// The function that this expression makes.
fn function_of(it: &Expression<'_>) -> Option<NodeId> {
    match it.get_inner_expression() {
        Expression::FunctionExpression(it) => Some(it.node_id.get()),
        Expression::ArrowFunctionExpression(it) => Some(it.node_id.get()),
        _ => None,
    }
}

impl Runs<'_, '_> {
    /// What a function does, or `new` with a class.
    fn summary(&mut self, called: Called) -> Rc<Summary> {
        if let Some(found) = self.summaries.get(&called) {
            return Rc::clone(found);
        }
        let (node, primitives) = called;
        let is_primitive = |index: usize| index < 64 && primitives & (1 << index) != 0;
        let params = match self.nodes.kind(node) {
            AstKind::Function(it) => Some(&it.params),
            AstKind::ArrowFunctionExpression(it) => Some(&it.params),
            _ => None,
        };
        let names = params
            .into_iter()
            .flat_map(|it| it.items.iter().enumerate());
        let names = names.filter_map(|(index, it)| match &it.pattern {
            BindingPattern::BindingIdentifier(id)
                if is_primitive(index) && it.initializer.is_none() =>
            {
                id.symbol_id.get()
            }
            _ => None,
        });
        let mut code = Code::new(self.scoping, self.nodes, names.collect());
        match self.nodes.kind(node) {
            AstKind::Function(it) => {
                code.visit_formal_parameters(&it.params);
                if let Some(body) = &it.body {
                    code.visit_function_body(body);
                }
            }
            AstKind::ArrowFunctionExpression(it) => {
                code.visit_formal_parameters(&it.params);
                code.visit_arrow_function_body(&it.body);
            }
            AstKind::Class(it) => code.construct(it, primitives),
            _ => code.summary.does.is_unknown = true,
        }
        let found = Rc::new(code.summary);
        self.summaries.insert(called, Rc::clone(&found));
        found
    }
}

/// Goes through code, but not through functions in it.
struct Code<'s, 'a> {
    scoping: &'s Scoping,
    nodes: &'s AstNodes<'a>,
    /// The parameters of the function that only get primitives.
    primitives: FxHashSet<SymbolId>,
    summary: Summary,
}

impl<'s, 'a> Code<'s, 'a> {
    fn new(scoping: &'s Scoping, nodes: &'s AstNodes<'a>, primitives: FxHashSet<SymbolId>) -> Self {
        Self {
            scoping,
            nodes,
            primitives,
            summary: Summary::default(),
        }
    }

    fn symbol(&self, it: &IdentifierReference<'_>) -> Option<SymbolId> {
        let reference = it.reference_id.get()?;
        self.scoping.get_reference(reference).symbol_id()
    }

    /// The function or class that a variable always holds.
    fn held(&self, symbol: SymbolId) -> Option<NodeId> {
        if self.scoping.symbol_is_mutated(symbol)
            || !self.scoping.symbol_redeclarations(symbol).is_empty()
        {
            return None;
        }
        let declaration = self.scoping.symbol_declaration(symbol);
        match self.nodes.kind(declaration) {
            AstKind::Function(_) | AstKind::Class(_) => Some(declaration),
            AstKind::VariableDeclarator(it) if it.id.is_binding_identifier() => {
                match it.init.as_ref()?.get_inner_expression() {
                    Expression::ClassExpression(it) => Some(it.node_id.get()),
                    init => function_of(init),
                }
            }
            _ => None,
        }
    }

    /// Whether a function expression is what [`Self::held`] finds for its variable.
    fn is_held(&self, function: NodeId) -> bool {
        let mut parents = self.nodes.ancestor_kinds(function);
        let declarator = parents.find(|it| !matches!(it, AstKind::ParenthesizedExpression(_)));
        let Some(AstKind::VariableDeclarator(it)) = declarator else {
            return false;
        };
        let symbol = it
            .id
            .get_binding_identifier()
            .and_then(|it| it.symbol_id.get());
        symbol.is_some_and(|it| self.held(it) == Some(function))
    }

    /// What `new` runs: the initialisers of fields, and the constructor.
    fn construct(&mut self, class: &'s Class<'a>, primitives: u64) {
        let mut constructor = None;
        for element in &class.body.body {
            match element {
                ClassElement::MethodDefinition(it) if it.kind.is_constructor() => {
                    constructor = Some(it.value.node_id.get());
                }
                ClassElement::PropertyDefinition(it) if !it.r#static => {
                    it.value.iter().for_each(|it| self.visit_expression(it));
                }
                ClassElement::AccessorProperty(it) if !it.r#static => {
                    it.value.iter().for_each(|it| self.visit_expression(it));
                }
                _ => {}
            }
        }
        if let Some(heritage) = &class.heritage {
            let parent = match heritage.expression.get_inner_expression() {
                Expression::Identifier(it) => {
                    if let Some(symbol) = self.symbol(it) {
                        self.held(symbol)
                    } else {
                        // An error makes a String of what it gets.
                        self.summary.does.calls_implicit = true;
                        self.summary.does.calls_any |= !it.name.ends_with("Error");
                        Some(NodeId::DUMMY)
                    }
                }
                _ => None,
            };
            match parent {
                Some(NodeId::DUMMY) => {}
                Some(parent) => {
                    let primitives = if constructor.is_some() { 0 } else { primitives };
                    self.summary.calls.push((parent, primitives));
                }
                None => self.summary.does.calls_any = true,
            }
        }
        if let Some(constructor) = constructor {
            self.summary.calls.push((constructor, primitives));
        }
    }

    /// Whether an expression gives a primitive, or a new object that has nothing of the program.
    fn is_inert(&self, it: &Expression<'a>) -> bool {
        match it.get_inner_expression() {
            Expression::RegExpLiteral(_) => true,
            Expression::ArrayExpression(it) => it.elements.iter().all(|it| {
                it.is_elision() || it.as_expression().is_some_and(|it| self.is_inert(it))
            }),
            Expression::ObjectExpression(it) => it.properties.iter().all(|it| {
                matches!(it, ObjectPropertyKind::ObjectProperty(it)
                    if !it.key.is_computed() && self.is_inert(&it.value))
            }),
            Expression::NewExpression(it) => {
                let mut arguments = it.arguments.iter();
                self.global(&it.callee).is_some()
                    && arguments.all(|it| it.as_expression().is_some_and(|it| self.is_inert(it)))
            }
            it => self.is_primitive(it),
        }
    }

    /// The global that this is, or a property of which it is.
    fn global<'e>(&self, it: &'e Expression<'a>) -> Option<(&'e str, Option<&'e str>)> {
        match it.get_inner_expression() {
            Expression::Identifier(id) => self
                .symbol(id)
                .is_none()
                .then_some((id.name.as_str(), None)),
            Expression::StaticMemberExpression(member) => match self.global(&member.object)? {
                (name, None) => Some((name, Some(member.property.name.as_str()))),
                _ => None,
            },
            _ => None,
        }
    }

    /// Goes through arguments. Returns which are primitives, and whether all are or have at least
    /// nothing of the program.
    fn arguments(&mut self, arguments: &[Argument<'a>]) -> (u64, bool) {
        let (mut found, mut are_all) = (u64::MAX, true);
        for (index, argument) in arguments.iter().enumerate() {
            self.visit_argument(argument);
            let value = argument.as_expression();
            if value.is_none_or(|it| !self.is_primitive(it)) {
                are_all &= value.is_some_and(|it| self.is_inert(it));
                found &= match value {
                    Some(_) if index < 64 => !(1 << index),
                    Some(_) => found,
                    // It isn't known how many it is.
                    None => 0,
                };
            }
        }
        (found, are_all)
    }

    fn is_primitive(&self, it: &Expression<'a>) -> bool {
        self.is_plain(it, &mut vec![])
    }

    /// Whether an expression can only give a primitive. `open` are the variables around whose values
    /// it is.
    fn is_plain(&self, it: &Expression<'a>, open: &mut Vec<SymbolId>) -> bool {
        match it.get_inner_expression() {
            Expression::RegExpLiteral(_) => false,
            Expression::TemplateLiteral(_)
            | Expression::UnaryExpression(_)
            | Expression::BinaryExpression(_)
            | Expression::UpdateExpression(_) => true,
            Expression::LogicalExpression(it) => {
                self.is_plain(&it.left, open) && self.is_plain(&it.right, open)
            }
            Expression::ConditionalExpression(it) => {
                self.is_plain(&it.consequent, open) && self.is_plain(&it.alternate, open)
            }
            Expression::SequenceExpression(it) => it
                .expressions
                .last()
                .is_some_and(|it| self.is_plain(it, open)),
            Expression::AssignmentExpression(it) => {
                it.operator.is_arithmetic()
                    || it.operator.is_bitwise()
                    || it.operator.is_assign() && self.is_plain(&it.right, open)
            }
            Expression::Identifier(it) => match self.symbol(it) {
                Some(symbol) => self.is_plain_variable(symbol, open),
                None => matches!(&*it.name, "undefined" | "NaN" | "Infinity"),
            },
            Expression::CallExpression(it) => match it.callee.get_inner_expression() {
                Expression::Identifier(id) => {
                    self.symbol(id).is_none() && CONVERSIONS.contains(&&*id.name)
                }
                Expression::StaticMemberExpression(member) => {
                    matches!(&member.object, Expression::Identifier(id)
                        if id.name == "Math" && self.symbol(id).is_none())
                }
                _ => false,
            },
            it => it.is_literal(),
        }
    }

    fn is_plain_variable(&self, symbol: SymbolId, open: &mut Vec<SymbolId>) -> bool {
        if open.contains(&symbol) {
            return true;
        }
        if open.len() >= DEPTH || !self.scoping.symbol_redeclarations(symbol).is_empty() {
            return false;
        }
        open.push(symbol);
        let starts_plain = self.primitives.contains(&symbol) || {
            let declaration = self.scoping.symbol_declaration(symbol);
            let is_loop = matches!(
                self.nodes.ancestor_kinds(declaration).nth(1),
                Some(AstKind::ForInStatement(_) | AstKind::ForOfStatement(_))
            );
            !is_loop
                && matches!(self.nodes.kind(declaration), AstKind::VariableDeclarator(it)
                    if it.id.is_binding_identifier()
                        && it.init.as_ref().is_none_or(|it| self.is_plain(it, open)))
        };
        let is_plain = starts_plain
            && self
                .scoping
                .get_resolved_references(symbol)
                .filter(|it| it.is_write())
                .all(|it| match self.nodes.parent_kind(it.node_id()) {
                    AstKind::UpdateExpression(_) => true,
                    AstKind::AssignmentExpression(it) => {
                        it.operator.is_arithmetic()
                            || it.operator.is_bitwise()
                            || self.is_plain(&it.right, open)
                    }
                    _ => false,
                });
        // It stays among those that are looked at, so that this ends soon. If it isn't plain, then
        // neither is what has it.
        is_plain
    }

    fn use_property(&mut self, name: String) {
        self.summary.used.insert(name);
    }

    /// Notes what a call of a global function or one of its properties may do.
    fn call_global(&mut self, name: &str, property: Option<&str>, arguments: &[Argument<'a>]) {
        let (_, are_inert) = self.arguments(arguments);
        let does = &mut self.summary.does;
        match (name, property) {
            ("Object", Some("defineProperty")) => {
                let descriptor = arguments.get(2).and_then(Argument::as_expression);
                does.defines_accessors |= !descriptor.is_some_and(is_plain_descriptor);
                let key = arguments.get(1).and_then(Argument::as_expression);
                if key.is_none_or(|it| !self.is_primitive(it)) {
                    self.summary.does.calls_implicit = true;
                }
            }
            ("Object", Some("defineProperties" | "create")) if arguments.len() > 1 => {
                does.defines_accessors = true;
                does.uses_any = true;
            }
            ("Object", Some("assign")) => does.uses_any = true,
            (
                "Object",
                Some("create" | "freeze" | "getPrototypeOf" | "keys" | "seal" | "setPrototypeOf"),
            ) => {}
            ("Reflect", _) => {
                does.defines_accessors = true;
                does.calls_any = true;
            }
            (name, None) if CONVERSIONS.contains(&name) && !are_inert => {
                does.calls_implicit = true;
            }
            _ => {
                does.calls_value = true;
                does.calls_any |= !are_inert;
            }
        }
    }
}

/// Whether what `Object.defineProperty` gets makes no getter or setter.
fn is_plain_descriptor(it: &Expression<'_>) -> bool {
    let Expression::ObjectExpression(object) = it.get_inner_expression() else {
        return false;
    };
    object.properties.iter().all(|property| {
        matches!(property, ObjectPropertyKind::ObjectProperty(it)
            if name_of(&it.key).is_some_and(|it| it != "get" && it != "set"))
    })
}

impl<'a> Visit<'a> for Code<'_, 'a> {
    fn visit_function(&mut self, it: &Function<'a>, _: ScopeFlags) {
        let id = it.node_id.get();
        if it.is_expression() && !self.is_held(id) {
            self.summary.values.push(id);
        }
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let id = it.node_id.get();
        if !self.is_held(id) {
            self.summary.values.push(id);
        }
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if let Some(symbol) = self.symbol(it) {
            self.summary.values.extend(self.held(symbol));
        } else {
            let is_unknown = matches!(&*it.name, "eval" | "Function" | "Proxy");
            self.summary.does.is_unknown |= is_unknown;
        }
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        if !it.decorators.is_empty() {
            self.summary.does.calls_any = true;
        }
        self.summary.evaluated.push(it.node_id.get());
        if let Some(heritage) = &it.heritage {
            self.visit_expression(&heritage.expression);
        }
        for element in &it.body.body {
            let (key, value) = match element {
                ClassElement::MethodDefinition(it) => (&it.key, None),
                ClassElement::PropertyDefinition(it) => {
                    (&it.key, it.value.as_ref().filter(|_| it.r#static))
                }
                ClassElement::AccessorProperty(it) => {
                    (&it.key, it.value.as_ref().filter(|_| it.r#static))
                }
                ClassElement::StaticBlock(it) => {
                    self.visit_static_block(it);
                    continue;
                }
                ClassElement::TSIndexSignature(_) => continue,
            };
            self.visit_key(key);
            if let Some(value) = value {
                self.visit_expression(value);
            }
        }
    }

    fn visit_object_expression(&mut self, it: &ObjectExpression<'a>) {
        self.summary.evaluated.push(it.node_id.get());
        for property in &it.properties {
            match property {
                ObjectPropertyKind::ObjectProperty(it) => {
                    self.visit_key(&it.key);
                    if function_of(&it.value).is_none() {
                        self.visit_expression(&it.value);
                    }
                }
                ObjectPropertyKind::MethodProperty(it) => self.visit_key(&it.key),
                ObjectPropertyKind::SpreadProperty(it) => {
                    self.summary.does.uses_any = true;
                    self.visit_expression(&it.argument);
                }
            }
        }
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        match it.callee.get_inner_expression() {
            Expression::Super(_) => {
                self.arguments(&it.arguments);
            }
            callee if let Some(function) = function_of(callee) => {
                let (primitives, _) = self.arguments(&it.arguments);
                self.summary.calls.push((function, primitives));
            }
            Expression::Identifier(id) => {
                let Some(symbol) = self.symbol(id) else {
                    self.visit_identifier_reference(id);
                    self.call_global(&id.name, None, &it.arguments);
                    return;
                };
                let (primitives, are_inert) = self.arguments(&it.arguments);
                if let Some(function) = self.held(symbol) {
                    self.summary.calls.push((function, primitives));
                    return;
                }
                let is_import = self
                    .scoping
                    .symbol_flags(symbol)
                    .intersects(SymbolFlags::Import);
                let does = &mut self.summary.does;
                does.calls_value = true;
                does.calls_any |= is_import || !are_inert;
            }
            Expression::StaticMemberExpression(member) => {
                let name = member.property.name.as_str();
                match member.object.get_inner_expression() {
                    Expression::Identifier(id) if self.symbol(id).is_none() => {
                        self.visit_identifier_reference(id);
                        self.call_global(&id.name, Some(name), &it.arguments);
                    }
                    Expression::ThisExpression(_) | Expression::Super(_) => {
                        self.arguments(&it.arguments);
                        self.summary.own_invoked.insert(name.to_owned());
                    }
                    object => {
                        self.visit_expression(object);
                        self.arguments(&it.arguments);
                        self.summary.invoked.insert(name.to_owned());
                        let does = &mut self.summary.does;
                        does.calls_any |= !HARMLESS.contains(&name);
                        does.defines_accessors |= name.starts_with("__define");
                    }
                }
            }
            Expression::PrivateFieldExpression(member) => {
                self.visit_expression(&member.object);
                self.arguments(&it.arguments);
                let name = private_name(&member.field.name);
                self.summary.own_invoked.insert(name);
            }
            callee => {
                self.visit_expression(callee);
                self.arguments(&it.arguments);
                self.summary.does.calls_any = true;
            }
        }
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        let (primitives, are_inert) = self.arguments(&it.arguments);
        if let Expression::Identifier(id) = it.callee.get_inner_expression() {
            let Some(symbol) = self.symbol(id) else {
                self.visit_identifier_reference(id);
                let does = &mut self.summary.does;
                if COLLECTIONS.contains(&&*id.name) {
                    does.calls_implicit |= !are_inert;
                } else {
                    does.calls_value = true;
                    does.calls_any |= !are_inert;
                }
                return;
            };
            if let Some(class) = self.held(symbol) {
                self.summary.calls.push((class, primitives));
                return;
            }
        } else if self.global(&it.callee).is_some() {
            self.visit_expression(&it.callee);
            self.summary.does.calls_value = true;
            self.summary.does.calls_any |= !are_inert;
            return;
        } else {
            self.visit_expression(&it.callee);
        }
        self.summary.does.calls_any = true;
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        self.visit_expression(&it.object);
        self.use_property(it.property.name.to_string());
    }

    fn visit_private_field_expression(&mut self, it: &PrivateFieldExpression<'a>) {
        self.visit_expression(&it.object);
        self.use_property(private_name(&it.field.name));
    }

    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        self.visit_expression(&it.object);
        match it.expression.get_inner_expression() {
            Expression::StringLiteral(name) if let Some(name) = name.value.as_str() => {
                self.use_property(name.to_owned());
            }
            Expression::NumericLiteral(_) => {}
            key => {
                self.visit_expression(key);
                self.summary.does.uses_any = true;
                self.summary.does.calls_implicit |= !self.is_primitive(key);
            }
        }
    }

    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        if it.operator.is_arithmetic() || it.operator.is_bitwise() {
            let is_plain = matches!(&it.left, AssignmentTarget::AssignmentTargetIdentifier(id)
                if self.symbol(id).is_some_and(|it| self.is_plain_variable(it, &mut vec![])));
            self.summary.does.calls_implicit |= !is_plain || !self.is_primitive(&it.right);
        }
        walk::walk_assignment_expression(self, it);
    }

    fn visit_update_expression(&mut self, it: &UpdateExpression<'a>) {
        let is_plain = matches!(&it.argument, SimpleAssignmentTarget::AssignmentTargetIdentifier(id)
            if self.symbol(id).is_some_and(|it| self.is_plain_variable(it, &mut vec![])));
        self.summary.does.calls_implicit |= !is_plain;
        walk::walk_update_expression(self, it);
    }

    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        let does = match it.operator {
            BinaryOperator::StrictEquality | BinaryOperator::StrictInequality => false,
            BinaryOperator::Instanceof => {
                self.summary.does.calls_unnamed = true;
                false
            }
            BinaryOperator::In => !self.is_primitive(&it.left),
            BinaryOperator::Equality | BinaryOperator::Inequality
                if it.left.is_null() || it.right.is_null() =>
            {
                false
            }
            _ => !(self.is_primitive(&it.left) && self.is_primitive(&it.right)),
        };
        self.summary.does.calls_implicit |= does;
        walk::walk_binary_expression(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        let converts = matches!(
            it.operator,
            UnaryOperator::UnaryPlus | UnaryOperator::UnaryNegation | UnaryOperator::BitwiseNot
        );
        self.summary.does.calls_implicit |= converts && !self.is_primitive(&it.argument);
        walk::walk_unary_expression(self, it);
    }

    fn visit_template_literal(&mut self, it: &TemplateLiteral<'a>) {
        let are_plain = it.expressions.iter().all(|it| self.is_primitive(it));
        self.summary.does.calls_implicit |= !are_plain;
        walk::walk_template_literal(self, it);
    }

    fn visit_tagged_template_expression(&mut self, it: &TaggedTemplateExpression<'a>) {
        self.summary.does.calls_any = true;
        walk::walk_tagged_template_expression(self, it);
    }

    fn visit_object_pattern(&mut self, it: &ObjectPattern<'a>) {
        self.summary.does.uses_any = true;
        walk::walk_object_pattern(self, it);
    }

    fn visit_array_pattern(&mut self, it: &ArrayPattern<'a>) {
        self.summary.does.calls_implicit = true;
        walk::walk_array_pattern(self, it);
    }

    fn visit_object_assignment_target(&mut self, it: &ObjectAssignmentTarget<'a>) {
        self.summary.does.uses_any = true;
        walk::walk_object_assignment_target(self, it);
    }

    fn visit_array_assignment_target(&mut self, it: &ArrayAssignmentTarget<'a>) {
        self.summary.does.calls_implicit = true;
        walk::walk_array_assignment_target(self, it);
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        self.summary.does.calls_implicit = true;
        self.summary.does.calls_any |= it.r#await;
        walk::walk_for_of_statement(self, it);
    }

    fn visit_spread_element(&mut self, it: &SpreadElement<'a>) {
        self.summary.does.calls_implicit = true;
        walk::walk_spread_element(self, it);
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        self.summary.does.calls_implicit |= it.kind.is_using();
        self.summary.does.calls_any |= it.kind.is_await_using();
        walk::walk_variable_declaration(self, it);
    }

    fn visit_yield_expression(&mut self, it: &YieldExpression<'a>) {
        self.summary.does.calls_implicit |= it.delegate;
        walk::walk_yield_expression(self, it);
    }

    fn visit_await_expression(&mut self, it: &AwaitExpression<'a>) {
        self.summary.does.calls_any = true;
        walk::walk_await_expression(self, it);
    }

    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
        self.summary.does.calls_any = true;
        walk::walk_import_expression(self, it);
    }

    fn visit_with_statement(&mut self, _: &WithStatement<'a>) {
        self.summary.does.is_unknown = true;
    }
}

impl<'a> Code<'_, 'a> {
    fn visit_key(&mut self, key: &PropertyKey<'a>) {
        if let Some(key) = key.as_expression() {
            self.summary.does.calls_implicit |= !self.is_primitive(key);
            self.visit_expression(key);
        }
    }
}
