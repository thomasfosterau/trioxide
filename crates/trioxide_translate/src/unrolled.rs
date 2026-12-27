//! Writes out what programs do for each property of an object.
//!
//! ```js
//! Object.keys(result).some((key) => result[key] !== previous[key])
//! ```
//!
//! That is how programs find out whether an object has changed. With names that only the running
//! program knows, the objects would have to be dictionaries, whose properties can be anything. But
//! where all the objects that `result` can be have the same properties, those names are known, and
//! this is `result.data !== previous.data || result.error !== previous.error`.
//!
//! `Object.is(a, b)`, which such code often calls, is `a === b` unless both can be numbers. A call
//! could do anything with the objects that it gets.
//!
//! The names come from the analysis, which finds none as long as such code is there. So the program
//! is analysed without it first, and what this writes has to give the same names again.

use oxc_allocator::{Allocator, ArenaVec, CloneIn as _};
use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrowFunctionExpression, BinaryExpression, BindingPattern, BreakStatement,
        CallExpression, Class, Expression, ExpressionStatement, ForInStatement, ForOfStatement,
        ForStatementLeft, Function, IdentifierName, LabelIdentifier, ObjectProperty, Program,
        ReturnStatement, Statement, VariableDeclaration, VariableDeclarationKind,
        VariableDeclarator,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_semantic::Scoping;
use oxc_span::{GetSpan as _, SPAN, Span};
use oxc_str::Ident;
use oxc_syntax::{
    identifier::is_identifier_name,
    node::NodeId,
    operator::{BinaryOperator, LogicalOperator, UnaryOperator},
    reference::ReferenceId,
    scope::ScopeFlags,
    symbol::SymbolId,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    analysis::{Analysis, Type},
    copies::{Analyse, Changed, Parse, install},
    module::{Graph, Module},
    structs::{Form, Struct},
};

/// The most properties that something is written out for.
const MOST_PROPERTIES: usize = 24;

/// How long all copies of a loop can be together.
const MOST_TEXT: usize = 6_000;

/// How often it is tried with fewer loops, if the objects of some turned out not to be known.
const ROUNDS: usize = 4;

/// Changes `graph` so that such code is written out, and returns what it is then. `None` if there
/// is none.
pub fn settle<'a>(
    allocator: &'a Allocator,
    graph: &mut Graph<'a>,
    analyses: &[Analysis],
    analyse: &Analyse<'_>,
    parse: &Parse<'_, 'a>,
) -> Option<Vec<Analysis>> {
    let mut plans: Vec<(usize, Plan)> = Vec::new();
    for (place, (module, analysis)) in graph.0.iter().zip(analyses).enumerate() {
        let changes = &analysis.changes;
        if module.is_library || module.runs_code || changes.globals || changes.arrays {
            continue;
        }
        let mut finder = Finder {
            module,
            analysis,
            loops: Vec::new(),
            comparisons: FxHashSet::default(),
        };
        finder.visit_program(module.program);
        if !finder.loops.is_empty() || !finder.comparisons.is_empty() {
            let plan = Plan::new(module, finder.loops, finder.comparisons);
            plans.push((place, plan));
        }
    }
    let mut is_probe = plans.iter().any(|it| !it.1.loops.is_empty());
    for _ in 0..ROUNDS {
        if plans.is_empty() {
            return None;
        }
        let mut changed = Vec::new();
        let mut compared = Vec::new();
        for (place, plan) in &plans {
            let (program, written) = plan.rebuild(allocator, &graph.0[*place], is_probe);
            compared.push(written);
            changed.push(Changed {
                place: *place,
                program,
                requests: Vec::new(),
                exports: Vec::new(),
            });
        }
        let originals = install(graph, changed, parse)?;
        let places: Vec<usize> = plans.iter().map(|it| it.0).collect();
        let analyses = analyse(graph, &places);
        let mut is_known = !is_probe;
        for ((place, plan), compared) in plans.iter_mut().zip(compared) {
            let (module, analysis) = (&graph.0[*place], &analyses[*place]);
            is_known &= plan.learn(module, analysis);
            // Without the loops, less is known.
            is_known &= is_probe || plan.check(module, analysis, compared);
        }
        if is_known {
            return Some(analyses);
        }
        for (place, original) in originals {
            graph.0[place].replace(original);
        }
        graph.resolve_required();
        plans.retain(|(_, plan)| !plan.loops.is_empty() || plan.compares_any());
        is_probe = false;
    }
    None
}

/// What is written out in a module.
struct Plan {
    loops: Vec<Loop>,
    objects: FxHashMap<SymbolId, Object>,
    /// The calls of `Object.is`.
    comparisons: FxHashSet<NodeId>,
    /// Those that can have two numbers.
    numbers: FxHashSet<Compared>,
}

/// A call of `Object.is`, with the names that the loops around it are written for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Compared(NodeId, Vec<String>);

/// A variable with an object.
struct Object {
    place: Place,
    /// The properties of the object, if those are known.
    names: Option<Vec<String>>,
    /// The properties that always are numbers.
    numbers: Vec<String>,
}

/// Where a variable is declared, which is the same after other parts of the program have changed.
/// Copies of functions have the same spans, but stay in their order.
#[derive(PartialEq, Eq, Clone, Copy)]
struct Place {
    span: Span,
    /// How many before this have the same span, and how many there are.
    order: (usize, usize),
}

/// The variables of a module by where they are declared.
fn places(module: &Module<'_>) -> FxHashMap<Span, Vec<SymbolId>> {
    let mut all: FxHashMap<Span, Vec<SymbolId>> = FxHashMap::default();
    for symbol in module.scoping.symbol_ids() {
        let span = module.scoping.symbol_span(symbol);
        all.entry(span).or_default().push(symbol);
    }
    all
}

/// Something that code does for each property.
struct Loop {
    /// The call or the statement.
    node: NodeId,
    how: How,
    /// The variable with the object whose properties this goes through.
    source: SymbolId,
    /// The size of what is done for each.
    size: usize,
    /// The uses of the variable that has the name.
    keys: FxHashSet<ReferenceId>,
    /// The calls that ask whether an object has the property.
    tests: Vec<(NodeId, SymbolId)>,
    /// The `Object.keys(object).length` and so on of objects that this reads.
    lengths: Vec<(NodeId, SymbolId)>,
    /// The constant whose names this goes through.
    list: Option<SymbolId>,
    /// The constants with the names of such objects, and how many loops go through each.
    lists: Vec<(SymbolId, SymbolId, usize)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    Some,
    Every,
    /// A statement.
    Each,
}

/// The names of the properties that all objects of a struct have, as far as its literals say.
fn names_of(it: &Struct) -> Option<Vec<String>> {
    let names = match it.form {
        Form::Record => it.turned.clone(),
        Form::Object => {
            let mut shapes = it.shapes.iter().map(|it| &it.fields);
            let first = shapes.next()?;
            let is_same = shapes.all(|it| it == first) && it.late.is_none();
            let names = first.iter().map(|field| it.fields[*field].name.clone());
            is_same.then(|| names.collect())?
        }
        _ => return None,
    };
    let is_known = (1..=MOST_PROPERTIES).contains(&names.len())
        && names
            .iter()
            .all(|it| is_identifier_name(it) && it != "__proto__");
    is_known.then_some(names)
}

impl Plan {
    fn new(module: &Module<'_>, loops: Vec<Loop>, comparisons: FxHashSet<NodeId>) -> Self {
        let places = places(module);
        let symbols = loops.iter().flat_map(|it| {
            let tested = it.tests.iter().chain(&it.lengths).map(|it| it.1);
            std::iter::once(it.source).chain(tested)
        });
        let objects = symbols.map(|symbol| {
            let span = module.scoping.symbol_span(symbol);
            let same = &places[&span];
            let index = same.iter().position(|it| *it == symbol);
            let order = (index.unwrap_or_default(), same.len());
            let place = Place { span, order };
            let object = Object {
                place,
                names: None,
                numbers: Vec::new(),
            };
            (symbol, object)
        });
        Self {
            objects: objects.collect(),
            loops,
            comparisons,
            numbers: FxHashSet::default(),
        }
    }

    /// Whether some calls of `Object.is` can still be `===`.
    fn compares_any(&self) -> bool {
        let is_known = |it: &NodeId| !self.numbers.contains(&Compared(*it, Vec::new()));
        self.comparisons.iter().any(is_known)
    }

    /// Finds which `===` that were written could have numbers. Returns whether there are none.
    fn check(
        &mut self,
        module: &Module<'_>,
        analysis: &Analysis,
        compared: Vec<(Span, Compared)>,
    ) -> bool {
        let mut checker = Checker {
            module,
            analysis,
            spans: compared.iter().map(|it| it.0).collect(),
            found: Vec::new(),
        };
        checker.visit_program(module.program);
        let is_complete = checker.found.len() == compared.len();
        let known = checker.found.into_iter().map(|it| it && is_complete);
        let known = known.chain(std::iter::repeat(false));
        let wrong = compared.into_iter().zip(known);
        let before = self.numbers.len();
        self.numbers
            .extend(wrong.filter(|it| !it.1).map(|it| it.0.1));
        self.numbers.len() == before
    }

    /// Takes the names of the properties from what the analysis found this time. Returns whether
    /// they are what they were.
    fn learn(&mut self, module: &Module<'_>, analysis: &Analysis) -> bool {
        let places = places(module);
        let mut is_same = true;
        for object in self.objects.values_mut() {
            let (index, count) = object.place.order;
            let same = places.get(&object.place.span);
            let symbol = same.filter(|it| it.len() == count).map(|it| it[index]);
            let ty = symbol
                .and_then(|it| analysis.variables.get(&it))
                .map(|it| it.ty);
            let names = match ty {
                Some(Type::Instance(it)) => {
                    let of = &analysis.structs.all[it.of.0];
                    // Untyped code could add properties to those.
                    let is_exact = of.form == Form::Object && !of.is_opened;
                    let numbers = of.fields.iter().filter(|it| it.ty == Type::Number);
                    object.numbers = numbers.map(|it| it.name.clone()).collect();
                    names_of(of).filter(|_| is_exact)
                }
                _ => None,
            };
            is_same &= names == object.names;
            object.names = names;
        }
        let objects = &self.objects;
        self.loops.retain(|it| {
            let names = objects[&it.source].names.as_ref();
            names.is_some_and(|names| names.len() * it.size <= MOST_TEXT)
        });
        is_same
    }

    /// The names that a loop goes through. None while they aren't known.
    fn names(&self, it: &Loop) -> &[String] {
        self.objects[&it.source]
            .names
            .as_deref()
            .unwrap_or_default()
    }

    /// Whether an object is known to have all properties that a loop goes through.
    fn has_all(&self, it: &Loop, object: SymbolId) -> bool {
        let names = self.objects[&object].names.as_ref();
        names.is_some_and(|names| self.names(it).iter().all(|it| names.contains(it)))
    }

    /// The program with everything written out, or for `is_probe`, without it.
    fn rebuild<'a>(
        &self,
        allocator: &'a Allocator,
        module: &Module<'a>,
        is_probe: bool,
    ) -> (&'a Program<'a>, Vec<(Span, Compared)>) {
        let program = allocator.alloc(module.program.clone_in_with_semantic_ids(allocator));
        let count = |object: SymbolId| {
            let names = self.objects[&object].names.as_ref().map(Vec::len);
            names.or(is_probe.then_some(0))
        };
        let lengths = self.loops.iter().flat_map(|it| &it.lengths);
        let lengths = lengths.filter_map(|(node, object)| Some((*node, count(*object)?)));
        let lists = self.loops.iter().flat_map(|it| &it.lists);
        let unused = lists.filter(|(list, object, loops)| {
            let gone = self.loops.iter().filter(|it| it.list == Some(*list));
            count(*object).is_some() && gone.count() == *loops
        });
        let tests = self.loops.iter().flat_map(|it| {
            let known = it.tests.iter().filter(|test| self.has_all(it, test.1));
            known.map(|it| it.0)
        });
        let mut rebuilder = Rebuilder {
            ast: AstBuilder::from_program(allocator, program),
            allocator,
            scoping: &module.scoping,
            plan: self,
            loops: self.loops.iter().map(|it| (it.node, it)).collect(),
            lengths: lengths.collect(),
            unused: unused.map(|it| it.0).collect(),
            tests: tests.collect(),
            names: Vec::new(),
            jumps: Vec::new(),
            compared: Vec::new(),
        };
        rebuilder.visit_program(program);
        (program, rebuilder.compared)
    }
}

/// Looks whether what was written instead of `Object.is` never compares two numbers.
struct Checker<'s, 'a> {
    module: &'s Module<'a>,
    analysis: &'s Analysis,
    spans: FxHashSet<Span>,
    /// In the order of the program.
    found: Vec<bool>,
}

impl<'a> Visit<'a> for Checker<'_, 'a> {
    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        if it.operator == BinaryOperator::StrictEquality && self.spans.contains(&it.span) {
            let scoping = &self.module.scoping;
            let mut both = [&it.left, &it.right].into_iter();
            let is_known = both.any(|it| {
                matches!(it, Expression::NullLiteral(_))
                    || it.is_undefined()
                    || it.is_void_0()
                    || is_no_number(self.analysis.type_of(scoping, it))
            });
            self.found.push(is_known);
        }
        walk::walk_binary_expression(self, it);
    }
}

/// Whether no value of a type is a Number.
fn is_no_number(it: Type) -> bool {
    matches!(
        it,
        Type::String
            | Type::OptionalString
            | Type::Boolean
            | Type::OptionalBoolean
            | Type::Instance(_)
            | Type::BuiltIn(_)
    )
}

struct Finder<'s, 'a> {
    module: &'s Module<'a>,
    analysis: &'s Analysis,
    loops: Vec<Loop>,
    comparisons: FxHashSet<NodeId>,
}

impl<'a> Finder<'_, 'a> {
    fn symbol(&self, it: &Expression<'_>) -> Option<SymbolId> {
        let Expression::Identifier(id) = it.without_parentheses() else {
            return None;
        };
        let reference = self.module.scoping.get_reference(id.reference_id.get()?);
        reference.symbol_id()
    }

    /// Whether this is a global that nothing changes.
    fn is_global(&self, it: &Expression<'_>, name: &str) -> bool {
        matches!(it, Expression::Identifier(id) if id.name == name) && self.symbol(it).is_none()
    }

    /// The variable in `Object.keys(variable)`.
    fn listed(&self, it: &CallExpression<'a>) -> Option<SymbolId> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let is_keys = member.property.name == "keys"
            && !member.optional
            && !it.optional
            && self.is_global(&member.object, "Object");
        let [argument] = it.arguments.as_slice() else {
            return None;
        };
        self.symbol(argument.as_expression().filter(|_| is_keys)?)
    }

    /// The object whose names an expression lists, `Object.keys(object)`, or a constant with that.
    fn source(&self, it: &Expression<'a>) -> Option<(SymbolId, Option<SymbolId>)> {
        if let Expression::CallExpression(it) = it.without_parentheses() {
            return Some((self.listed(it)?, None));
        }
        let list = self.symbol(it)?;
        Some((self.kept_names(list)?, Some(list)))
    }

    /// The object whose names a constant has, if the program only goes through those or counts them.
    fn kept_names(&self, list: SymbolId) -> Option<SymbolId> {
        let scoping = &self.module.scoping;
        let nodes = &self.module.nodes;
        let AstKind::VariableDeclarator(declarator) = nodes.kind(scoping.symbol_declaration(list))
        else {
            return None;
        };
        let is_constant = !scoping.symbol_is_mutated(list)
            && scoping.symbol_flags(list).is_block_scoped()
            && matches!(declarator.id, BindingPattern::BindingIdentifier(_));
        let init = declarator.init.as_ref().filter(|_| is_constant)?;
        let Expression::CallExpression(init) = init.without_parentheses() else {
            return None;
        };
        let object = self.listed(init)?;
        let mut uses = scoping.get_resolved_references(list);
        let is_only_read = uses.all(|it| {
            let span = nodes.kind(it.node_id()).span();
            match nodes.parent_kind(it.node_id()) {
                AstKind::StaticMemberExpression(it) => match it.property.name.as_str() {
                    "length" => true,
                    "some" | "every" | "forEach" => {
                        let call = nodes.parent_id(it.node_id.get());
                        matches!(nodes.kind(call), AstKind::CallExpression(call)
                            if call.callee.span() == it.span)
                    }
                    _ => false,
                },
                AstKind::ForOfStatement(it) => it.right.span() == span,
                _ => false,
            }
        });
        is_only_read.then_some(object)
    }

    /// Whether `Object.is` of values with these types could be `===`.
    fn could_be_same(&self, types: [Type; 2]) -> bool {
        !types.contains(&Type::Number)
            && (self.module.is_typescript || types.into_iter().any(is_no_number))
    }

    /// Whether the objects that a variable has could always have the same properties.
    fn could_be_known(&self, object: SymbolId) -> bool {
        let is_dictionary = |it: &Struct| match it.form {
            Form::Record => it.turned.is_empty(),
            form => form != Form::Object,
        };
        let is_object = match self.analysis.variables.get(&object).map(|it| it.ty) {
            Some(Type::Instance(it)) => !is_dictionary(&self.analysis.structs.all[it.of.0]),
            // Nothing says what that is in JavaScript, and to look costs an analysis.
            Some(Type::Any) => self.module.is_typescript,
            _ => false,
        };
        is_object && !self.module.scoping.symbol_is_mutated(object)
    }

    /// What it takes to write out `body`, for which `key` is each of the names of `source`.
    fn unroll(
        &self,
        (node, how): (NodeId, How),
        (source, list): (SymbolId, Option<SymbolId>),
        key: SymbolId,
        body: Span,
    ) -> Option<Loop> {
        let scoping = &self.module.scoping;
        let size = body.size() as usize;
        if scoping.symbol_is_mutated(key) || size > MOST_TEXT || !self.could_be_known(source) {
            return None;
        }
        let nodes = &self.module.nodes;
        let mut found = Loop {
            node,
            how,
            source,
            size,
            keys: FxHashSet::default(),
            tests: Vec::new(),
            lengths: Vec::new(),
            list,
            lists: Vec::new(),
        };
        // The variables with objects of which something has a property of that name.
        let mut objects = FxHashSet::default();
        for reference in scoping.get_resolved_references(key) {
            let node = reference.node_id();
            let AstKind::IdentifierReference(it) = nodes.kind(node) else {
                return None;
            };
            found.keys.insert(it.reference_id.get()?);
            match nodes.parent_kind(node) {
                AstKind::ComputedMemberExpression(member)
                    if member.expression.span() == it.span =>
                {
                    objects.extend(self.symbol(&member.object));
                }
                AstKind::CallExpression(call) => {
                    let object = self.tested(call, it.span);
                    if let Some(object) = object.filter(|it| self.could_be_known(*it)) {
                        found.tests.push((call.node_id.get(), object));
                    }
                }
                _ => {}
            }
        }
        // Otherwise it isn't about what the object has.
        if !objects.contains(&source) {
            return None;
        }
        for object in objects {
            if self.could_be_known(object) {
                self.note_lengths(object, &mut found);
            }
        }
        Some(found)
    }

    /// Finds what counts the properties of an object.
    fn note_lengths(&self, object: SymbolId, found: &mut Loop) {
        let nodes = &self.module.nodes;
        for reference in self.module.scoping.get_resolved_references(object) {
            let call = nodes.parent_id(reference.node_id());
            let is_list = matches!(nodes.kind(call), AstKind::CallExpression(it)
                if self.listed(it) == Some(object));
            if !is_list {
                continue;
            }
            match nodes.parent_kind(call) {
                AstKind::StaticMemberExpression(it) if it.property.name == "length" => {
                    found.lengths.push((it.node_id.get(), object));
                }
                AstKind::VariableDeclarator(it) => {
                    let BindingPattern::BindingIdentifier(id) = &it.id else {
                        continue;
                    };
                    let list = id.symbol_id.get();
                    let Some(list) = list.filter(|it| self.kept_names(*it) == Some(object)) else {
                        continue;
                    };
                    let scoping = &self.module.scoping;
                    let mut loops = scoping.get_resolved_reference_ids(list).len();
                    for it in scoping.get_resolved_references(list) {
                        if let AstKind::StaticMemberExpression(it) = nodes.parent_kind(it.node_id())
                            && it.property.name == "length"
                        {
                            found.lengths.push((it.node_id.get(), object));
                            loops -= 1;
                        }
                    }
                    found.lists.push((list, object, loops));
                }
                _ => {}
            }
        }
    }

    /// The variable in `Object.prototype.hasOwnProperty.call(variable, key)` and the like, if the
    /// key is at `key`.
    fn tested(&self, it: &CallExpression<'a>, key: Span) -> Option<SymbolId> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        if it.optional || member.optional {
            return None;
        }
        let (object, name) = match (member.property.name.as_str(), it.arguments.as_slice()) {
            ("hasOwn", [object, name]) if self.is_global(&member.object, "Object") => {
                (object.as_expression()?, name)
            }
            ("hasOwnProperty", [name]) => (&member.object, name),
            ("call", [object, name])
                if matches!(&member.object, Expression::StaticMemberExpression(it)
                    if it.property.name == "hasOwnProperty"
                        && self.analysis.is_object_prototype(&self.module.scoping, &it.object)) =>
            {
                (object.as_expression()?, name)
            }
            _ => return None,
        };
        self.symbol(object).filter(|_| name.span() == key)
    }

    /// `Object.keys(object).some((key) => …)`, or `forEach` if nothing uses its value.
    fn called(&self, it: &CallExpression<'a>, is_statement: bool) -> Option<Loop> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let how = match member.property.name.as_str() {
            "some" => How::Some,
            "every" => How::Every,
            "forEach" if is_statement => How::Each,
            _ => return None,
        };
        let [Argument::ArrowFunctionExpression(callback)] = it.arguments.as_slice() else {
            return None;
        };
        let [parameter] = callback.params.items.as_slice() else {
            return None;
        };
        let BindingPattern::BindingIdentifier(key) = &parameter.pattern else {
            return None;
        };
        let is_plain = !it.optional
            && !member.optional
            && !callback.r#async
            && callback.params.rest.is_none()
            && parameter.initializer.is_none();
        let body = if how == How::Each {
            let mut body = Body::default();
            body.visit_arrow_function_body(&callback.body);
            let is_plain = is_plain && !body.has_others && !body.returns;
            callback.body.as_function_body().filter(|_| is_plain)?.span
        } else {
            returned(callback).filter(|_| is_plain)?.span()
        };
        let source = self.source(&member.object)?;
        let place = (it.node_id.get(), how);
        self.unroll(place, source, key.symbol_id.get()?, body)
    }

    /// `for (const key of Object.keys(object)) …` or `for (const key in object) …`.
    fn looped(
        &self,
        node: NodeId,
        left: &ForStatementLeft<'a>,
        source: (SymbolId, Option<SymbolId>),
        body: &Statement<'a>,
    ) -> Option<Loop> {
        let ForStatementLeft::VariableDeclaration(declaration) = left else {
            return None;
        };
        let [declarator] = declaration.declarations.as_slice() else {
            return None;
        };
        let BindingPattern::BindingIdentifier(key) = &declarator.id else {
            return None;
        };
        // A `continue` in the loop could name its label.
        let parent = self.module.nodes.parent_kind(node);
        let is_labelled = matches!(parent, AstKind::LabeledStatement(_));
        if declaration.kind == VariableDeclarationKind::Var || is_labelled {
            return None;
        }
        let mut parts = Body::default();
        parts.visit_statement(body);
        if parts.has_others {
            return None;
        }
        let place = (node, How::Each);
        self.unroll(place, source, key.symbol_id.get()?, body.span())
    }
}

/// What an arrow function returns, if it does nothing else.
fn returned<'e, 'a>(it: &'e ArrowFunctionExpression<'a>) -> Option<&'e Expression<'a>> {
    if let Some(value) = it.body.as_expression() {
        return Some(value);
    }
    match it.body.as_function_body()?.statements.as_slice() {
        [Statement::ReturnStatement(it)] => it.argument.as_ref(),
        _ => None,
    }
}

/// What is in statements that are written several times.
#[derive(Default)]
struct Body {
    /// Whether something is declared for the whole function.
    has_others: bool,
    returns: bool,
}

impl<'a> Visit<'a> for Body {
    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        self.has_others |= it.kind == VariableDeclarationKind::Var;
        walk::walk_variable_declaration(self, it);
    }

    fn visit_return_statement(&mut self, _: &ReturnStatement<'a>) {
        self.returns = true;
    }

    fn visit_function(&mut self, it: &Function<'a>, _: ScopeFlags) {
        self.has_others |= it.is_declaration();
    }

    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}

    fn visit_class(&mut self, _: &Class<'a>) {
        // Each would be another one, as it was. But then none could be a struct.
        self.has_others = true;
    }
}

impl<'a> Visit<'a> for Finder<'_, 'a> {
    fn visit_expression_statement(&mut self, it: &ExpressionStatement<'a>) {
        if let Expression::CallExpression(it) = &it.expression {
            let found = self.called(it, true);
            self.loops.extend(found);
            walk::walk_call_expression(self, it);
            return;
        }
        walk::walk_expression_statement(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        let scoping = &self.module.scoping;
        if let [a, b] = it.arguments.as_slice()
            && self.analysis.is_same_value(scoping, it)
            && let (Some(a), Some(b)) = (a.as_expression(), b.as_expression())
            && self.could_be_same([a, b].map(|it| self.analysis.type_of(scoping, it)))
        {
            self.comparisons.insert(it.node_id.get());
        }
        let found = self.called(it, false);
        self.loops.extend(found);
        walk::walk_call_expression(self, it);
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        if !it.r#await
            && let Some(source) = self.source(&it.right)
        {
            let found = self.looped(it.node_id.get(), &it.left, source, &it.body);
            self.loops.extend(found);
        }
        walk::walk_for_of_statement(self, it);
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        if let Some(source) = self.symbol(&it.right) {
            let found = self.looped(it.node_id.get(), &it.left, (source, None), &it.body);
            self.loops.extend(found);
        }
        walk::walk_for_in_statement(self, it);
    }
}

/// The labels that a `continue` and a `break` without one go to instead.
#[derive(Default, Clone)]
struct Jumps {
    next: Option<String>,
    end: Option<String>,
}

struct Rebuilder<'s, 'a> {
    ast: AstBuilder<'a>,
    allocator: &'a Allocator,
    scoping: &'s Scoping,
    plan: &'s Plan,
    loops: FxHashMap<NodeId, &'s Loop>,
    lengths: FxHashMap<NodeId, usize>,
    unused: FxHashSet<SymbolId>,
    tests: FxHashSet<NodeId>,
    /// The loops around this, with the name that it is written for.
    names: Vec<(&'s Loop, &'s str)>,
    jumps: Vec<Jumps>,
    /// Where there is `===` instead of `Object.is`, in the order of the program.
    compared: Vec<(Span, Compared)>,
}

impl<'s, 'a> Rebuilder<'s, 'a> {
    /// The name that a use of a variable stands for.
    fn name(&self, it: &Expression<'_>) -> Option<&'s str> {
        let Expression::Identifier(id) = it.without_parentheses() else {
            return None;
        };
        let reference = id.reference_id.get()?;
        let mut names = self.names.iter();
        let (_, name) = names.find(|(of, _)| of.keys.contains(&reference))?;
        Some(name)
    }

    /// `body` for each of the names, joined by `||` or `&&`.
    fn tests(&mut self, it: &'s Loop, body: &Expression<'a>) -> Expression<'a> {
        let is_boolean = match body.without_parentheses() {
            Expression::BinaryExpression(it) => {
                it.operator.is_equality() || it.operator.is_compare()
            }
            Expression::UnaryExpression(it) => it.operator.is_not(),
            _ => false,
        };
        let operator = match it.how {
            How::Every => LogicalOperator::And,
            _ => LogicalOperator::Or,
        };
        let mut all: Option<Expression<'a>> = None;
        for name in self.plan.names(it) {
            self.names.push((it, name));
            let mut test = body.clone_in_with_semantic_ids(self.allocator);
            self.visit_expression(&mut test);
            self.names.pop();
            for _ in 0..if is_boolean { 0 } else { 2 } {
                let not = UnaryOperator::LogicalNot;
                test = Expression::new_unary_expression(SPAN, not, test, &self.ast);
            }
            all = Some(match all {
                Some(before) => {
                    Expression::new_logical_expression(SPAN, before, operator, test, &self.ast)
                }
                None => test,
            });
        }
        all.unwrap_or_else(|| {
            Expression::new_boolean_literal(SPAN, it.how == How::Every, &self.ast)
        })
    }

    /// `a === b` instead of `Object.is(a, b)`, unless both can be numbers.
    fn comparison(&mut self, it: &CallExpression<'a>) -> Option<Expression<'a>> {
        let node = it.node_id.get();
        if !self.plan.comparisons.contains(&node) {
            return None;
        }
        let names = self.names.iter().map(|it| it.1.to_owned());
        let compared = Compared(node, names.collect());
        let [a, b] = it.arguments.as_slice() else {
            return None;
        };
        let (a, b) = (a.as_expression()?, b.as_expression()?);
        if self.plan.numbers.contains(&compared) || self.is_number(a) || self.is_number(b) {
            return None;
        }
        self.compared.push((it.span, compared));
        let [mut a, mut b] = [a, b].map(|it| it.clone_in_with_semantic_ids(self.allocator));
        self.visit_expression(&mut a);
        self.visit_expression(&mut b);
        let same = BinaryOperator::StrictEquality;
        let same = Expression::new_binary_expression(it.span, a, same, b, &self.ast);
        Some(same)
    }

    /// Whether this is `object[key]` for a property that always is a number.
    fn is_number(&self, it: &Expression<'a>) -> bool {
        let Expression::ComputedMemberExpression(member) = it.without_parentheses() else {
            return false;
        };
        let (Some(name), Expression::Identifier(id)) =
            (self.name(&member.expression), &member.object)
        else {
            return false;
        };
        let symbol = id.reference_id.get();
        let symbol = symbol.and_then(|it| self.scoping.get_reference(it).symbol_id());
        let object = symbol.and_then(|it| self.plan.objects.get(&it));
        object.is_some_and(|it| it.numbers.iter().any(|it| it == name))
    }

    fn label(&self, it: &str) -> LabelIdentifier<'a> {
        LabelIdentifier::new(SPAN, Ident::from_str_in(it, &self.ast), &self.ast)
    }

    /// A block with a label, if something in it goes to that.
    fn labelled(&self, label: &str, is_used: bool, it: Statement<'a>) -> Statement<'a> {
        if !is_used {
            return it;
        }
        Statement::new_labeled_statement(SPAN, self.label(label), it, &self.ast)
    }

    /// A statement for each of the names.
    fn statements(&mut self, it: &'s Loop, span: Span, body: &Statement<'a>) -> Statement<'a> {
        let depth = self.names.len();
        let (next, end) = (
            format!("trioxide_next_{depth}"),
            format!("trioxide_end_{depth}"),
        );
        let mut jumps = Unlabelled::default();
        jumps.visit_statement(body);
        let mut all = ArenaVec::new_in(&self.ast);
        for name in self.plan.names(it) {
            self.names.push((it, name));
            self.jumps.push(Jumps {
                next: Some(next.clone()),
                end: Some(end.clone()),
            });
            let mut body = body.clone_in_with_semantic_ids(self.allocator);
            self.visit_statement(&mut body);
            self.jumps.pop();
            self.names.pop();
            all.push(self.labelled(&next, jumps.goes_on, body));
        }
        let all = Statement::new_block_statement(span, all, &self.ast);
        self.labelled(&end, jumps.stops, all)
    }

    /// Goes through something with jumps of its own.
    fn inside(&mut self, jumps: Jumps, visit: impl FnOnce(&mut Self)) {
        self.jumps.push(jumps);
        visit(self);
        self.jumps.pop();
    }
}

/// Finds a `break` or `continue` without a label that is for the loop around the statements.
#[derive(Default)]
struct Unlabelled {
    goes_on: bool,
    stops: bool,
}

impl<'a> Visit<'a> for Unlabelled {
    fn visit_statement(&mut self, it: &Statement<'a>) {
        match it {
            Statement::BreakStatement(it) => self.stops |= it.label.is_none(),
            Statement::ContinueStatement(it) => self.goes_on |= it.label.is_none(),
            Statement::SwitchStatement(it) => {
                let stops = self.stops;
                walk::walk_switch_statement(self, it);
                self.stops = stops;
            }
            it if it.is_iteration_statement() => {}
            it => walk::walk_statement(self, it),
        }
    }

    fn visit_expression(&mut self, _: &Expression<'a>) {}
}

impl<'a> VisitMut<'a> for Rebuilder<'_, 'a> {
    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        match it {
            Expression::CallExpression(call) => {
                let node = call.node_id.get();
                if self.tests.contains(&node) {
                    *it = Expression::new_boolean_literal(call.span, true, &self.ast);
                    return;
                }
                if let Some(same) = self.comparison(call) {
                    *it = same;
                    return;
                }
                if let Some(of) = self.loops.get(&node).copied()
                    && of.how != How::Each
                    && let [Argument::ArrowFunctionExpression(callback)] = call.arguments.as_slice()
                    && let Some(body) = returned(callback)
                {
                    *it = self.tests(of, body);
                    return;
                }
            }
            Expression::StaticMemberExpression(member) => {
                if let Some(count) = self.lengths.get(&member.node_id.get()) {
                    let count = f64::from(u32::try_from(*count).unwrap_or(u32::MAX));
                    *it = Expression::new_numeric_literal(member.span, count, None, &self.ast);
                    return;
                }
            }
            Expression::ComputedMemberExpression(member) => {
                if let Some(name) = self.name(&member.expression) {
                    let object = member.object.clone_in_with_semantic_ids(self.allocator);
                    let name = Ident::from_str_in(name, &self.ast);
                    let name = IdentifierName::new(SPAN, name, &self.ast);
                    let (span, optional) = (member.span, member.optional);
                    *it = Expression::new_static_member_expression(
                        span, object, name, optional, &self.ast,
                    );
                }
            }
            Expression::Identifier(_) => {
                if let Some(name) = self.name(it) {
                    let text = Ident::from_str_in(name, &self.ast);
                    *it = Expression::new_string_literal(SPAN, text.as_str(), None, &self.ast);
                }
                return;
            }
            _ => {}
        }
        walk_mut::walk_expression(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &mut VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &it.id
            && id
                .symbol_id
                .get()
                .is_some_and(|it| self.unused.contains(&it))
        {
            it.type_annotation = None;
            it.init = Some(Expression::new_numeric_literal(SPAN, 0.0, None, &self.ast));
            return;
        }
        walk_mut::walk_variable_declarator(self, it);
    }

    fn visit_object_property(&mut self, it: &mut ObjectProperty<'a>) {
        if it.shorthand && self.name(&it.value).is_some() {
            it.shorthand = false;
        }
        walk_mut::walk_object_property(self, it);
    }

    fn visit_statement(&mut self, it: &mut Statement<'a>) {
        let found = match it {
            Statement::ForOfStatement(it) => Some((it.node_id.get(), it.span)),
            Statement::ForInStatement(it) => Some((it.node_id.get(), it.span)),
            Statement::ExpressionStatement(it) => match &it.expression {
                Expression::CallExpression(call) => Some((call.node_id.get(), it.span)),
                _ => None,
            },
            _ => None,
        };
        if let Some((node, span)) = found
            && let Some(of) = self.loops.get(&node).copied()
            && of.how == How::Each
        {
            let block;
            let body = match it {
                Statement::ForOfStatement(it) => &it.body,
                Statement::ForInStatement(it) => &it.body,
                Statement::ExpressionStatement(it) => {
                    let Expression::CallExpression(call) = &it.expression else {
                        return;
                    };
                    let Some(Argument::ArrowFunctionExpression(callback)) = call.arguments.first()
                    else {
                        return;
                    };
                    let Some(body) = callback.body.as_function_body() else {
                        return;
                    };
                    let statements = body.statements.clone_in_with_semantic_ids(self.allocator);
                    block = Statement::new_block_statement(span, statements, &self.ast);
                    &block
                }
                _ => return,
            };
            *it = self.statements(of, span, body);
            return;
        }
        match it {
            Statement::ContinueStatement(next) if next.label.is_none() => {
                if let Some(label) = self.jumps.last().and_then(|it| it.next.as_deref()) {
                    let label = Some(self.label(label));
                    *it = Statement::new_break_statement(next.span, label, &self.ast);
                }
            }
            Statement::SwitchStatement(it) => {
                let next = self.jumps.last().and_then(|it| it.next.clone());
                let jumps = Jumps { next, end: None };
                self.inside(jumps, |this| walk_mut::walk_switch_statement(this, it));
            }
            it if it.is_iteration_statement() => {
                self.inside(Jumps::default(), |this| walk_mut::walk_statement(this, it));
            }
            it => walk_mut::walk_statement(self, it),
        }
    }

    fn visit_break_statement(&mut self, it: &mut BreakStatement<'a>) {
        let end = self.jumps.last().and_then(|it| it.end.as_deref());
        if let (None, Some(end)) = (&it.label, end) {
            it.label = Some(self.label(end));
        }
    }

    fn visit_function(&mut self, it: &mut Function<'a>, flags: ScopeFlags) {
        self.inside(Jumps::default(), |this| {
            walk_mut::walk_function(this, it, flags);
        });
    }

    fn visit_arrow_function_expression(&mut self, it: &mut ArrowFunctionExpression<'a>) {
        self.inside(Jumps::default(), |this| {
            walk_mut::walk_arrow_function_expression(this, it);
        });
    }
}
