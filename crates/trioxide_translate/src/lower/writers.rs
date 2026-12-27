//! Functions that add the text they return to one of their caller.
//!
//! Next to the Rust function that direct calls call, a function whose value is a new String has a
//! copy that gets a `js::TextWriter`. Templates, `+` and `+=` call that for their parts, so that
//! only the whole text needs memory.

use std::fmt::Write as _;

use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionBody, ArrowFunctionExpression, AssignmentOperator, AssignmentTarget,
        BinaryOperator, Class, Expression, ForStatementInit, Function, ReturnStatement,
        TryStatement, VariableDeclaration, VariableDeclarationKind,
    },
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::AstNode;
use oxc_span::GetSpan as _;
use oxc_syntax::{node::NodeId, scope::ScopeFlags, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Capture, Ex, Lowerer};
use crate::{
    analysis::{FunctionPlace, Storage, Type},
    module::{Graph, Module},
};

/// A part of a String.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TextPart {
    /// Code for the `js::Part`.
    pub code: String,
    /// Code that adds it to `joined_text`, a `&mut js::TextWriter`, and makes no String for that.
    pub written: Option<String>,
}

impl From<String> for TextPart {
    fn from(code: String) -> Self {
        Self {
            code,
            written: None,
        }
    }
}

/// Code for the `js::Part`s.
pub(super) fn codes(parts: &[TextPart]) -> String {
    let codes: Vec<&str> = parts.iter().map(|it| it.code.as_str()).collect();
    codes.join(", ")
}

/// Code that adds all parts to `joined_text`.
pub(super) fn written(parts: &[TextPart]) -> String {
    let mut out = String::new();
    let mut rest = parts;
    while let Some(first) = rest.first() {
        if let Some(code) = &first.written {
            let _ = write!(out, "{code}; ");
            rest = &rest[1..];
            continue;
        }
        let count = rest.iter().take_while(|it| it.written.is_none()).count();
        let _ = write!(out, "joined_text.concat(&[{}]); ", codes(&rest[..count]));
        rest = &rest[count..];
    }
    out
}

/// Whether some part makes no String only if it is added to a text.
pub(super) fn is_written(parts: &[TextPart]) -> bool {
    parts.iter().any(|it| it.written.is_some())
}

/// A function that has such a copy.
#[derive(Debug)]
pub(super) struct Writer {
    pub name: String,
    /// The variables that the text it returns starts with. What is added to them can be added to
    /// the caller's text at once.
    pub variables: Vec<SymbolId>,
}

/// The functions of each module that have such a copy, with the variables of that.
pub(super) fn find(graph: &Graph<'_>) -> Vec<FxHashMap<NodeId, Vec<SymbolId>>> {
    let mut waiting: Vec<(FunctionPlace, Vec<FunctionPlace>)> = Vec::new();
    let mut found: FxHashSet<FunctionPlace> = FxHashSet::default();
    let mut all: Vec<FxHashMap<NodeId, Vec<SymbolId>>> = Vec::new();
    for (place, module) in graph.0.iter().enumerate() {
        let mut variables = FxHashMap::default();
        for (id, function) in &module.analysis.direct {
            let is_plain = function.result() == Type::String
                && !function.is_callback()
                && !function.is_value()
                && !function.is_coroutine()
                && !function.is_constructor
                && function.passes().is_none();
            if !is_plain {
                continue;
            }
            let mut returned = Returned::new(module, place);
            returned.look_into(*id);
            if returned.is_odd {
                continue;
            }
            variables.insert(*id, returned.variables(*id));
            if returned.is_made {
                found.insert((place, *id));
            } else {
                waiting.push(((place, *id), returned.calls));
            }
        }
        all.push(variables);
    }
    loop {
        let count = found.len();
        for (function, calls) in &waiting {
            if calls.iter().any(|it| found.contains(it)) {
                found.insert(*function);
            }
        }
        if found.len() == count {
            break;
        }
    }
    for (place, functions) in all.iter_mut().enumerate() {
        functions.retain(|function, _| found.contains(&(place, *function)));
    }
    all
}

/// What a function returns.
struct Returned<'g, 'a> {
    module: &'g Module<'a>,
    place: usize,
    /// Whether it makes a String to return that.
    is_made: bool,
    /// The functions whose Strings it returns.
    calls: Vec<FunctionPlace>,
    /// The variables that it declares with a value.
    declared: Vec<SymbolId>,
    /// Those of them that start as empty Strings.
    empty: Vec<SymbolId>,
    /// Whether it has a `try`, or functions of its own that are Rust functions. Or it often returns
    /// a String that it got, as functions do that escape characters, and that needs no copy.
    is_odd: bool,
}

impl<'g, 'a> Returned<'g, 'a> {
    fn new(module: &'g Module<'a>, place: usize) -> Self {
        Self {
            module,
            place,
            is_made: false,
            calls: Vec::new(),
            declared: Vec::new(),
            empty: Vec::new(),
            is_odd: false,
        }
    }

    fn look_into(&mut self, function: NodeId) {
        match self.module.nodes.kind(function) {
            AstKind::Function(it) => {
                if let Some(body) = &it.body {
                    self.visit_function_body(body);
                }
            }
            AstKind::ArrowFunctionExpression(it) => match &it.body {
                ArrowFunctionBody::FunctionBody(body) => self.visit_function_body(body),
                body => {
                    self.add(body.to_expression());
                    self.visit_expression(body.to_expression());
                }
            },
            _ => self.is_odd = true,
        }
    }

    fn add(&mut self, value: &Expression<'a>) {
        match value.without_parentheses() {
            Expression::TemplateLiteral(it) => self.is_made |= !it.expressions.is_empty(),
            Expression::BinaryExpression(it) => {
                self.is_made |= it.operator == BinaryOperator::Addition;
                self.is_odd |= self.starts_empty(&it.left) && is_cut(&it.right);
            }
            Expression::ConditionalExpression(it) => {
                self.add(&it.consequent);
                self.add(&it.alternate);
            }
            Expression::CallExpression(it) => {
                let called = self.module.analysis.called(self.place, it.node_id.get());
                self.calls.extend(called);
            }
            _ => {}
        }
    }

    /// Whether an expression is a variable that is an empty String until something is added.
    fn starts_empty(&self, value: &Expression<'a>) -> bool {
        let Expression::Identifier(id) = value.without_parentheses() else {
            return false;
        };
        let reference = self.module.scoping.get_reference(id.reference_id());
        let symbol = reference.symbol_id();
        symbol.is_some_and(|it| self.empty.contains(&it))
    }

    /// See [`Writer::variables`].
    fn variables(&self, function: NodeId) -> Vec<SymbolId> {
        let scoping = &self.module.scoping;
        let mut chosen: Vec<SymbolId> = Vec::new();
        for &symbol in &self.declared {
            let is_text = self
                .module
                .analysis
                .variables
                .get(&symbol)
                .is_some_and(|it| {
                    it.ty == Type::String && it.storage == Storage::Local && !it.is_checked
                });
            let scope = scoping.symbol_scope_id(symbol);
            let is_apart = chosen.iter().all(|it| {
                let other = scoping.symbol_scope_id(*it);
                !scoping.scope_ancestors(scope).any(|it| it == other)
                    && !scoping.scope_ancestors(other).any(|it| it == scope)
            });
            if is_text && is_apart && self.is_only_added_to(symbol, function) {
                chosen.push(symbol);
            }
        }
        chosen
    }

    /// Whether a function only adds to a variable, and only reads it to return a text that starts
    /// with it.
    fn is_only_added_to(&self, symbol: SymbolId, function: NodeId) -> bool {
        let nodes = &self.module.nodes;
        let mut is_changed = false;
        let mut references = self.module.scoping.get_resolved_references(symbol);
        let fits = references.all(|reference| {
            let node = reference.node_id();
            let around = nodes
                .ancestors(node)
                .find(|it| it.kind().is_function_like());
            if around.map(AstNode::id) != Some(function) {
                return false;
            }
            if reference.is_write() {
                is_changed = true;
                let mut above = nodes.ancestor_kinds(node);
                return matches!(above.next(), Some(AstKind::AssignmentExpression(it))
                    if it.operator == AssignmentOperator::Addition
                        && it.left.span() == nodes.kind(node).span())
                    && matches!(above.next(), Some(AstKind::ExpressionStatement(_)));
            }
            let mut inner = nodes.kind(node).span();
            for kind in nodes.ancestor_kinds(node) {
                let leads = match kind {
                    AstKind::ReturnStatement(_) => return true,
                    AstKind::ParenthesizedExpression(_) => true,
                    AstKind::BinaryExpression(it) => {
                        it.operator == BinaryOperator::Addition && it.left.span() == inner
                    }
                    AstKind::TemplateLiteral(it) => {
                        it.quasis[0].value.raw.is_empty()
                            && it.expressions[0].span() == inner
                            && !matches!(
                                nodes.parent_kind(it.node_id.get()),
                                AstKind::TaggedTemplateExpression(_)
                            )
                    }
                    _ => false,
                };
                if !leads {
                    return false;
                }
                inner = kind.span();
            }
            false
        });
        fits && is_changed
    }
}

/// Whether an expression is `name.substring(…)` or the like.
fn is_cut(value: &Expression<'_>) -> bool {
    let Expression::CallExpression(call) = value.without_parentheses() else {
        return false;
    };
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return false;
    };
    matches!(member.object, Expression::Identifier(_))
        && matches!(&*member.property.name, "slice" | "substring" | "substr")
}

impl<'a> Visit<'a> for Returned<'_, 'a> {
    fn visit_function(&mut self, it: &Function<'a>, _: ScopeFlags) {
        self.is_odd |= self.is_item(it.node_id.get());
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.is_odd |= self.is_item(it.node_id.get());
    }

    fn visit_class(&mut self, _: &Class<'a>) {
        self.is_odd = true;
    }

    fn visit_try_statement(&mut self, _: &TryStatement<'a>) {
        self.is_odd = true;
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        if let Some(value) = &it.argument {
            self.add(value);
        }
        walk::walk_return_statement(self, it);
    }

    fn visit_for_statement_init(&mut self, it: &ForStatementInit<'a>) {
        if let ForStatementInit::VariableDeclaration(it) = it {
            for init in it.declarations.iter().filter_map(|it| it.init.as_ref()) {
                self.visit_expression(init);
            }
            return;
        }
        walk::walk_for_statement_init(self, it);
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        self.is_odd |= it.kind.is_using();
        if it.kind == VariableDeclarationKind::Let {
            for declared in &it.declarations {
                let id = declared.id.get_binding_identifier();
                let symbol = id.and_then(|it| it.symbol_id.get());
                let (Some(symbol), Some(value)) = (symbol, &declared.init) else {
                    continue;
                };
                self.declared.push(symbol);
                if matches!(value, Expression::StringLiteral(it) if it.value.is_empty()) {
                    self.empty.push(symbol);
                }
            }
        }
        walk::walk_variable_declaration(self, it);
    }
}

impl Returned<'_, '_> {
    /// Whether a function in this one could be a Rust function, which can only be there once.
    fn is_item(&self, function: NodeId) -> bool {
        let direct = self.module.analysis.direct.get(&function);
        direct.is_none_or(|it| !it.is_callback() && !it.is_value())
    }
}

impl<'a> Lowerer<'_, 'a> {
    /// Whether a variable is a part of the text that this function adds to.
    pub(super) fn is_in_text(&self, symbol: SymbolId) -> bool {
        self.body.is_writer && self.text_variables.contains(&symbol)
    }

    /// Code for `text += value`, if that is such a variable.
    pub(super) fn add_to_text(&mut self, it: &Expression<'a>) -> Option<String> {
        let Expression::AssignmentExpression(it) = it else {
            return None;
        };
        let AssignmentTarget::AssignmentTargetIdentifier(id) = &it.left else {
            return None;
        };
        let symbol = self.symbol(id)?;
        self.is_in_text(symbol).then(|| {
            let value = self.primitive(&it.right);
            written(&value.string_parts("to_text"))
        })
    }

    /// Code that starts such a variable.
    pub(super) fn start_text(&mut self, value: &Expression<'a>) -> String {
        let value = self.primitive(value);
        let value = written(&value.string_parts("to_text"));
        format!("joined_text.cut(text_start); {value}")
    }

    /// Code that adds what this function returns, if that starts with such a variable.
    pub(super) fn rest_of_text(&mut self, value: &Expression<'a>) -> Option<String> {
        if !self.body.is_writer {
            return None;
        }
        let symbol = self.first_of(value)?;
        if !self.is_in_text(symbol) {
            return None;
        }
        let value = self.expression(value);
        let name = self.name(Capture::Symbol(symbol));
        // Rust says so if the text doesn't start with it, as there is no such variable.
        Some(match value.parts_after(&name) {
            Some(rest) => written(rest),
            None if value.code == name => String::new(),
            None => written(&value.string_parts("to_text")),
        })
    }
}

impl Ex {
    /// Code that adds this String to `joined_text`, if that saves making it.
    pub(super) fn written_whole(&self) -> Option<String> {
        if self.text.is_some() || self.unit.is_some() {
            return None;
        }
        let is_worth_it = self.parts.is_some() || self.written.is_some();
        is_worth_it.then(|| written(&self.string_parts("to_text")))
    }
}
