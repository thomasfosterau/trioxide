//! What a function does with the lists that a function it gets returns.
//!
//! ```ts
//! function memo<T extends unknown[], R>(getDeps: () => [...T], fn: (...args: T) => R): () => R {
//!     let deps: unknown[] = [];
//!     let result: R;
//!     return () => {
//!         const next = getDeps();
//!         if (next.length === deps.length && next.every((it, index) => it === deps[index])) {
//!             return result;
//!         }
//!         deps = next;
//!         return (result = fn(...next));
//!     };
//! }
//! const total = memo(() => [cart.lines, prices], (lines, prices) => …);
//! ```
//!
//! Each call has lists of another length, whose elements have types of their own. Compiled as it is,
//! all of them would be lists of any values. The call becomes one of `memo$list_0n2`, a copy that
//! knows there are two: `next.every(…)` becomes `next[0] === deps?.[0] && next[1] === deps?.[1]`,
//! and `fn(...next)` becomes `fn(next[0], next[1])`. Such lists are structs. `named_keys` finds the
//! functions and makes the copies.

use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrayExpression, ArrayExpressionElement, AssignmentTarget, BindingPattern,
        CallExpression, Expression, FunctionBody, ReturnStatement, Statement, VariableDeclarator,
    },
};
use oxc_ast_visit::Visit;
use oxc_semantic::Semantic;
use oxc_span::{GetSpan, Span};
use oxc_syntax::{node::NodeId, scope::ScopeFlags, symbol::SymbolId};
use trioxide_project::Module;

use crate::text_edits::{Edit, apply};

/// The longest list that a copy is made for.
const MOST_ELEMENTS: usize = 8;

/// Whether a program can have what this looks for.
pub(crate) fn has_any(modules: &[Module]) -> bool {
    let mut sources = modules.iter().map(|it| &*it.source);
    let is_candidate =
        |it: &str| it.contains("...") && (it.contains(".some(") || it.contains(".every("));
    sources.any(is_candidate) && !modules.iter().any(|it| changes_arrays(&it.source))
}

/// Whether a source could give arrays other methods: it uses `Array.prototype` for something else
/// than to read a method.
fn changes_arrays(source: &str) -> bool {
    let mut uses = source.split("Array.prototype");
    uses.next();
    uses.any(|rest| {
        let Some(rest) = rest.strip_prefix('.') else {
            return true;
        };
        let is_name = |it: char| it.is_alphanumeric() || it == '_' || it == '$';
        let rest = rest.trim_start_matches(is_name).trim_start();
        rest.starts_with('=') && !rest.starts_with("==")
    })
}

/// How many elements each list has that a function returns, if it always returns new ones that are
/// equally long.
pub(crate) fn returned_count(it: &Argument<'_>) -> Option<usize> {
    let function = it.as_expression()?.get_inner_expression();
    let count = match function {
        Expression::ArrowFunctionExpression(it) if !it.r#async => match it.body.as_expression() {
            Some(value) => count_of(value),
            None => count_in(it.body.as_function_body()?),
        },
        Expression::FunctionExpression(it) if !it.r#async && !it.generator => {
            count_in(it.body.as_ref()?)
        }
        _ => None,
    };
    count.filter(|count| (1..=MOST_ELEMENTS).contains(count))
}

fn count_of(it: &Expression<'_>) -> Option<usize> {
    let Expression::ArrayExpression(it) = it.get_inner_expression() else {
        return None;
    };
    let is_value = |it: &ArrayExpressionElement<'_>| it.as_expression().is_some();
    it.elements
        .iter()
        .all(is_value)
        .then_some(it.elements.len())
}

fn count_in(body: &FunctionBody<'_>) -> Option<usize> {
    if !matches!(body.statements.last(), Some(Statement::ReturnStatement(_))) {
        return None;
    }
    let mut returns = Returns(Vec::new());
    returns.visit_function_body(body);
    let first = (*returns.0.first()?)?;
    returns
        .0
        .iter()
        .all(|it| *it == Some(first))
        .then_some(first)
}

/// Collects how many elements the lists have that a function returns.
struct Returns(Vec<Option<usize>>);

impl<'a> Visit<'a> for Returns {
    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        self.0.push(it.argument.as_ref().and_then(count_of));
    }

    fn visit_function(&mut self, _: &oxc_ast::ast::Function<'a>, _: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _: &oxc_ast::ast::ArrowFunctionExpression<'a>) {}
}

/// A part of a function that says something else once it is known how long the lists are.
#[derive(Debug)]
pub(crate) struct Change {
    span: Span,
    form: Form,
}

#[derive(Debug)]
enum Form {
    /// `next.length`
    Length,
    /// `deps.length`, of the variable with this name that starts without a list.
    HeldLength(String),
    /// `...next`, of the variable with this name.
    Spread(String),
    /// `deps[0]`
    HeldElement,
    /// `= []`, with the type before it.
    Start,
    /// `next.some(…)` or `next.every(…)`
    Test(Test),
}

#[derive(Debug)]
struct Test {
    is_every: bool,
    /// What the callback returns.
    source: String,
    /// Whether that is always a Boolean.
    is_boolean: bool,
    list: String,
    /// The uses of the callback's parameters and of the lists from before in `source`.
    elements: Vec<Span>,
    indexes: Vec<Span>,
    held: Vec<u32>,
}

impl Test {
    /// The same for each of the elements.
    fn text(&self, count: usize) -> String {
        let all: Vec<String> = (0..count)
            .map(|index| {
                let elements = self.elements.iter().map(|span| Edit {
                    span: *span,
                    text: format!("{}[{index}]", self.list),
                });
                let indexes = self.indexes.iter().map(|span| Edit {
                    span: *span,
                    text: index.to_string(),
                });
                let held = self.held.iter().map(|at| Edit::insert(*at, "?.".into()));
                let edits = elements.chain(indexes).chain(held).collect();
                let whole = Span::new(0, u32::try_from(self.source.len()).unwrap_or(u32::MAX));
                let text = apply(&self.source, whole, edits);
                let start = if self.is_boolean { "" } else { "!!" };
                format!("{start}({text})")
            })
            .collect();
        format!(
            "({})",
            all.join(if self.is_every { " && " } else { " || " })
        )
    }
}

impl Change {
    /// What a copy for lists of `count` elements has there.
    pub(crate) fn edit(&self, count: usize) -> Edit {
        let text = match &self.form {
            Form::Length => count.to_string(),
            Form::HeldLength(name) => format!("({name} === undefined ? 0 : {count})"),
            Form::Spread(name) => {
                let all: Vec<_> = (0..count).map(|it| format!("{name}[{it}]")).collect();
                all.join(", ")
            }
            Form::HeldElement => return Edit::insert(self.span.start, "?.".into()),
            Form::Start => String::new(),
            Form::Test(test) => test.text(count),
        };
        Edit {
            span: self.span,
            text,
        }
    }
}

/// What changes in a function (`whole`) of which a parameter returns lists, if all it does with
/// them is known.
pub(crate) fn changes(
    semantic: &Semantic<'_>,
    source: &str,
    parameter: SymbolId,
    whole: Span,
) -> Option<Vec<Change>> {
    let mut finder = Finder {
        semantic,
        source,
        whole,
        lists: Vec::new(),
        held: Vec::new(),
        changes: Vec::new(),
        in_tests: Vec::new(),
    };
    finder.find(parameter)?;
    let has_gain = |it: &Change| matches!(it.form, Form::Spread(_) | Form::Test(_));
    finder
        .changes
        .iter()
        .any(has_gain)
        .then_some(finder.changes)
}

struct Finder<'s, 'a> {
    semantic: &'s Semantic<'a>,
    source: &'s str,
    whole: Span,
    /// The variables with what the parameter returns.
    lists: Vec<SymbolId>,
    /// Those that keep such a list for later.
    held: Vec<SymbolId>,
    changes: Vec<Change>,
    /// The uses that tests of all elements have already.
    in_tests: Vec<NodeId>,
}

impl<'a> Finder<'_, 'a> {
    /// The nodes that read or write a variable, if all of those are in values.
    fn uses(&self, symbol: SymbolId) -> Option<Vec<NodeId>> {
        let references = self.semantic.scoping().get_resolved_references(symbol);
        references
            .map(|it| {
                let is_value =
                    !it.is_type() && self.whole.contains_inclusive(self.span(it.node_id()));
                is_value.then(|| it.node_id())
            })
            .collect()
    }

    fn span(&self, node: NodeId) -> Span {
        self.semantic.nodes().kind(node).span()
    }

    fn name(&self, symbol: SymbolId) -> String {
        self.semantic.scoping().symbol_name(symbol).to_owned()
    }

    fn symbol(&self, it: &Expression<'_>) -> Option<SymbolId> {
        let Expression::Identifier(id) = it else {
            return None;
        };
        let reference = self
            .semantic
            .scoping()
            .get_reference(id.reference_id.get()?);
        reference.symbol_id()
    }

    fn find(&mut self, parameter: SymbolId) -> Option<()> {
        let nodes = self.semantic.nodes();
        for node in self.uses(parameter)? {
            let call = nodes.parent_node(node);
            let AstKind::CallExpression(it) = call.kind() else {
                return None;
            };
            if it.optional || it.callee.span() != self.span(node) {
                return None;
            }
            let AstKind::VariableDeclarator(declarator) = nodes.parent_kind(call.id()) else {
                return None;
            };
            let list = declared(declarator)?;
            if self.semantic.scoping().symbol_is_mutated(list) || !self.is_only_one(list) {
                return None;
            }
            self.lists.push(list);
        }
        // Which variables keep lists has to be known first.
        for list in self.lists.clone() {
            for node in self.uses(list)? {
                if let AstKind::AssignmentExpression(it) = nodes.parent_kind(node)
                    && it.right.span() == self.span(node)
                {
                    self.add_held(it)?;
                }
            }
        }
        for list in self.lists.clone() {
            for node in self.uses(list)? {
                self.add_use(list, node)?;
            }
        }
        for held in self.held.clone() {
            for node in self.uses(held)? {
                if !self.in_tests.contains(&node) {
                    self.add_held_use(held, node)?;
                }
            }
        }
        // Tests in tests would be written with each other's changes.
        let tests = self.changes.iter();
        let tests: Vec<Span> = tests
            .filter(|it| matches!(it.form, Form::Test(_)))
            .map(|it| it.span)
            .collect();
        let is_inside = |it: &Change| {
            let mut tests = tests.iter();
            tests.any(|test| *test != it.span && test.contains_inclusive(it.span))
        };
        (!self.changes.iter().any(is_inside)).then_some(())
    }

    fn is_only_one(&self, symbol: SymbolId) -> bool {
        let scoping = self.semantic.scoping();
        scoping.symbol_redeclarations(symbol).is_empty()
    }

    /// `deps = next;`, where that starts with an empty list and never gets another one.
    fn add_held(&mut self, it: &oxc_ast::ast::AssignmentExpression<'a>) -> Option<()> {
        let nodes = self.semantic.nodes();
        let AssignmentTarget::AssignmentTargetIdentifier(id) = &it.left else {
            return None;
        };
        let scoping = self.semantic.scoping();
        let symbol = scoping.get_reference(id.reference_id.get()?).symbol_id()?;
        let is_statement = matches!(
            nodes.parent_kind(it.node_id.get()),
            AstKind::ExpressionStatement(_)
        );
        if !it.operator.is_assign() || !is_statement {
            return None;
        }
        if self.held.contains(&symbol) {
            return Some(());
        }
        let AstKind::VariableDeclarator(declarator) =
            nodes.kind(scoping.symbol_declaration(symbol))
        else {
            return None;
        };
        let is_empty = |it: &ArrayExpression<'_>| it.elements.is_empty();
        let starts_empty = matches!(
            declarator.init.as_ref().map(Expression::get_inner_expression),
            Some(Expression::ArrayExpression(it)) if is_empty(it)
        );
        if declared(declarator) != Some(symbol)
            || !starts_empty
            || !self.is_only_one(symbol)
            || !self.whole.contains_inclusive(declarator.span)
        {
            return None;
        }
        self.held.push(symbol);
        self.changes.push(Change {
            span: Span::new(declarator.id.span().end, declarator.span.end),
            form: Form::Start,
        });
        Some(())
    }

    fn add(&mut self, span: Span, form: Form) {
        self.changes.push(Change { span, form });
    }

    /// What a list that the parameter returned is used for.
    fn add_use(&mut self, list: SymbolId, node: NodeId) -> Option<()> {
        let nodes = self.semantic.nodes();
        let parent = nodes.parent_node(node);
        let name = self.name(list);
        match parent.kind() {
            AstKind::AssignmentExpression(it) if it.right.span() == self.span(node) => Some(()),
            AstKind::ComputedMemberExpression(it) => is_place(&it.expression).then_some(()),
            AstKind::StaticMemberExpression(it) if it.optional => None,
            AstKind::StaticMemberExpression(it) if it.property.name == "length" => {
                self.add(it.span, Form::Length);
                Some(())
            }
            AstKind::StaticMemberExpression(it) => {
                let is_every = match it.property.name.as_str() {
                    "some" => false,
                    "every" => true,
                    _ => return None,
                };
                let AstKind::CallExpression(call) = nodes.parent_kind(parent.id()) else {
                    return None;
                };
                if call.callee.span() != it.span || call.optional {
                    return None;
                }
                let test = self.test(call, name, is_every)?;
                self.add(call.span, Form::Test(test));
                Some(())
            }
            AstKind::SpreadElement(it) => match nodes.parent_kind(parent.id()) {
                AstKind::CallExpression(call)
                    if call.arguments.last().map(GetSpan::span) == Some(it.span) =>
                {
                    self.add(it.span, Form::Spread(name));
                    Some(())
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// What a variable that keeps a list for later is used for.
    fn add_held_use(&mut self, held: SymbolId, node: NodeId) -> Option<()> {
        let nodes = self.semantic.nodes();
        match nodes.parent_kind(node) {
            AstKind::AssignmentExpression(it) if it.left.span() == self.span(node) => {
                let from = self.symbol(&it.right)?;
                self.lists.contains(&from).then_some(())
            }
            AstKind::StaticMemberExpression(it) if it.property.name == "length" && !it.optional => {
                self.add(it.span, Form::HeldLength(self.name(held)));
                Some(())
            }
            AstKind::ComputedMemberExpression(it)
                if it.object.span() == self.span(node)
                    && !it.optional
                    && is_place(&it.expression)
                    && self.is_read(it.node_id.get()) =>
            {
                self.add(Span::empty(it.object.span().end), Form::HeldElement);
                Some(())
            }
            _ => None,
        }
    }

    /// Whether a property is only read, and nothing reads or calls a property of it in turn.
    fn is_read(&self, node: NodeId) -> bool {
        matches!(
            self.semantic.nodes().parent_kind(node),
            AstKind::BinaryExpression(_)
                | AstKind::CallExpression(_)
                | AstKind::VariableDeclarator(_)
                | AstKind::ReturnStatement(_)
        )
    }

    /// `list.some((it, index) => …)`
    fn test(&mut self, call: &CallExpression<'a>, list: String, is_every: bool) -> Option<Test> {
        let [Argument::ArrowFunctionExpression(callback)] = call.arguments.as_slice() else {
            return None;
        };
        let body = callback.body.as_expression()?;
        let parameters = &callback.params;
        if callback.r#async || parameters.rest.is_some() || parameters.items.len() > 2 {
            return None;
        }
        let mut uses = [Vec::new(), Vec::new()];
        let mut held = Vec::new();
        let start = body.span().start;
        let inside = |it: Span| Span::new(it.start - start, it.end - start);
        for (parameter, uses) in parameters.items.iter().zip(&mut uses) {
            let BindingPattern::BindingIdentifier(id) = &parameter.pattern else {
                return None;
            };
            if parameter.initializer.is_some() {
                return None;
            }
            let symbol = id.symbol_id.get()?;
            if self.semantic.scoping().symbol_is_mutated(symbol) {
                return None;
            }
            for node in self.uses(symbol)? {
                match self.semantic.nodes().parent_kind(node) {
                    AstKind::ObjectProperty(it) if it.shorthand => return None,
                    // `it(…)` has no `this`, which `next[0](…)` would.
                    AstKind::CallExpression(it) if it.callee.span() == self.span(node) => {
                        return None;
                    }
                    AstKind::ComputedMemberExpression(it)
                        if self
                            .symbol(&it.object)
                            .is_some_and(|it| self.held.contains(&it)) =>
                    {
                        let is_index = parameters
                            .items
                            .get(1)
                            .is_some_and(|it| it.span == parameter.span);
                        if !is_index || it.optional || !self.is_read(it.node_id.get()) {
                            return None;
                        }
                        held.push(it.object.span().end - start);
                        if let Expression::Identifier(id) = &it.object {
                            self.in_tests.push(id.node_id.get());
                        }
                    }
                    _ => {}
                }
                uses.push(inside(self.span(node)));
            }
        }
        let is_boolean = match body.get_inner_expression() {
            Expression::BinaryExpression(it) => {
                it.operator.is_equality() || it.operator.is_compare()
            }
            Expression::UnaryExpression(it) => it.operator.is_not(),
            _ => false,
        };
        let [elements, indexes] = uses;
        Some(Test {
            is_every,
            source: body.span().source_text(self.source).to_owned(),
            is_boolean,
            list,
            elements,
            indexes,
            held,
        })
    }
}

/// The variable that a declarator declares.
fn declared(it: &VariableDeclarator<'_>) -> Option<SymbolId> {
    match &it.id {
        BindingPattern::BindingIdentifier(id) => id.symbol_id.get(),
        _ => None,
    }
}

/// Whether this is a whole number, as in `list[0]`.
fn is_place(it: &Expression<'_>) -> bool {
    matches!(it, Expression::NumericLiteral(it)
        if it.value >= 0.0 && it.value.fract() == 0.0)
}
