//! Takes out tests of types that always have the same result, with the code that never runs.
//!
//! ```js
//! function parts(path) {
//!     if (Array.isArray(path)) return [...path];
//!     if (typeof path !== "string") throw new Error("Path must be a string.");
//!     const found = [];
//! ```
//!
//! Libraries ask what they got, as anything can call them. Where the analysis found that `path` is
//! always a String, because all calls pass one or this is a copy for those that do, that first
//! `return` never happens. But it would still count for the type of what `parts` returns. So the
//! program is analysed again without it.

use oxc_allocator::{Allocator, ArenaVec, CloneIn as _, TakeIn as _};
use oxc_ast::{
    AstKind,
    ast::{
        AssignmentExpression, BinaryExpression, BindingIdentifier, CallExpression, Expression,
        Function, IdentifierReference, NewExpression, RegExpLiteral, ReturnStatement, Statement,
        ThrowStatement, VariableDeclaration, VariableDeclarationKind, YieldExpression,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_span::GetSpan as _;
use oxc_syntax::{
    operator::{BinaryOperator, LogicalOperator, UnaryOperator},
    reference::ReferenceId,
    scope::ScopeFlags,
    symbol::SymbolId,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    analysis::{Analysis, Type},
    copies::{Analyse, Changed, Parse, install},
    held_patterns,
    module::{Graph, Module},
    structs::Form,
};

/// Changes `graph` so that such tests aren't there, and returns what it is then. `None` if there are
/// none.
pub fn settle<'a>(
    allocator: &'a Allocator,
    graph: &mut Graph<'a>,
    analyses: &[Analysis],
    analyse: &Analyse<'_>,
    parse: &Parse<'_, 'a>,
) -> Option<Vec<Analysis>> {
    let mut changed = Vec::new();
    for (place, (module, analysis)) in graph.0.iter().zip(analyses).enumerate() {
        if module.is_library || module.runs_code {
            continue;
        }
        let mut finder = Finder {
            module,
            analysis,
            found: FxHashMap::default(),
        };
        finder.visit_program(module.program);
        let found = finder.found;
        let patterns = held_patterns::passed(module, analysis);
        if found.is_empty() && patterns.is_empty() {
            continue;
        }
        let program = allocator.alloc(module.program.clone_in_with_semantic_ids(allocator));
        let ast = AstBuilder::from_program(allocator, program);
        let mut rebuilder = Rebuilder {
            ast,
            allocator,
            module,
            found,
            matters: !patterns.is_empty(),
            patterns,
        };
        rebuilder.visit_program(program);
        // Analysing again takes long, and rustc also finds what a constant decides.
        if !rebuilder.matters {
            continue;
        }
        changed.push(Changed {
            place,
            program,
            requests: Vec::new(),
            exports: Vec::new(),
        });
    }
    if changed.is_empty() {
        return None;
    }
    let places: Vec<usize> = changed.iter().map(|it| it.place).collect();
    install(graph, changed, parse)?;
    Some(analyse(graph, &places))
}

/// Finds the tests, by the variable that each is about.
struct Finder<'s, 'a> {
    module: &'s Module<'a>,
    analysis: &'s Analysis,
    found: FxHashMap<ReferenceId, bool>,
}

impl Finder<'_, '_> {
    /// What `typeof` may give for a variable, if that is known.
    fn type_names(&self, it: &Expression<'_>) -> Option<&'static [&'static str]> {
        let Expression::Identifier(id) = it else {
            return None;
        };
        if !self.has_value(id) {
            return None;
        }
        Some(match self.analysis.type_of(&self.module.scoping, it) {
            Type::Number | Type::Integer => &["number"],
            Type::OptionalNumber | Type::OptionalInteger => &["number", "undefined"],
            Type::Boolean => &["boolean"],
            Type::OptionalBoolean => &["boolean", "undefined"],
            Type::String | Type::Tag => &["string"],
            Type::OptionalString | Type::OptionalTag => &["string", "undefined"],
            Type::BigInt(_) => &["bigint"],
            Type::OptionalBigInt(_) => &["bigint", "undefined"],
            Type::Instance(it) => {
                let is_function = self.analysis.structs.all[it.of.0].form == Form::Function;
                match (is_function, it.is_nullable) {
                    (true, false) => &["function"],
                    (true, true) => &["function", "object", "undefined"],
                    (false, false) => &["object"],
                    (false, true) => &["object", "undefined"],
                }
            }
            _ => return None,
        })
    }

    /// Whether a variable has its value wherever this is. Before a `let` that isn't so, and then
    /// the test throws.
    fn has_value(&self, id: &IdentifierReference<'_>) -> bool {
        let scoping = &self.module.scoping;
        let Some(reference) = id.reference_id.get() else {
            return false;
        };
        let reference = scoping.get_reference(reference);
        let Some(symbol) = reference.symbol_id() else {
            return false;
        };
        if !scoping.symbol_redeclarations(symbol).is_empty() {
            return false;
        }
        let nodes = &self.module.nodes;
        let (declaration, used) = (scoping.symbol_declaration(symbol), reference.node_id());
        // Another default of the parameters, or its own.
        if used < declaration || nodes.ancestor_ids(used).any(|it| it == declaration) {
            return false;
        }
        match nodes.kind(declaration) {
            AstKind::FormalParameter(_) => true,
            AstKind::VariableDeclarator(_) => {
                let declared = scoping.symbol_scope_id(symbol);
                let flags = scoping.symbol_flags(symbol);
                // A `case` may be skipped, and a function may be called before.
                let is_in_switch = matches!(
                    nodes.kind(scoping.get_node_id(declared)),
                    AstKind::SwitchStatement(_)
                );
                let scopes = scoping.scope_ancestors(reference.scope_id());
                let mut between = scopes.take_while(|it| *it != declared);
                flags.is_block_scoped()
                    && !is_in_switch
                    && between.all(|it| !scoping.scope_flags(it).is_function())
            }
            _ => false,
        }
    }
}

/// The variable in `typeof variable === "string"`, that text, and whether the operator is a negated
/// one.
fn type_test<'e, 'a>(it: &'e BinaryExpression<'a>) -> Option<(&'e Expression<'a>, &'e str, bool)> {
    let is_negated = match it.operator {
        BinaryOperator::StrictEquality | BinaryOperator::Equality => false,
        BinaryOperator::StrictInequality | BinaryOperator::Inequality => true,
        _ => return None,
    };
    let ((Expression::UnaryExpression(test), Expression::StringLiteral(text))
    | (Expression::StringLiteral(text), Expression::UnaryExpression(test))) = (&it.left, &it.right)
    else {
        return None;
    };
    let text = text
        .value
        .as_str()
        .filter(|_| test.operator == UnaryOperator::Typeof)?;
    Some((test.argument.without_parentheses(), text, is_negated))
}

/// The variable in `Array.isArray(variable)`.
fn array_test<'e, 'a>(it: &'e CallExpression<'a>) -> Option<&'e Expression<'a>> {
    match it.arguments.as_slice() {
        [argument] => argument.as_expression(),
        _ => None,
    }
}

fn reference(it: &Expression<'_>) -> Option<ReferenceId> {
    match it {
        Expression::Identifier(id) => id.reference_id.get(),
        _ => None,
    }
}

impl<'a> Visit<'a> for Finder<'_, 'a> {
    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        if let Some((variable, text, is_negated)) = type_test(it)
            && let Some(names) = self.type_names(variable)
            && (names == [text] || !names.contains(&text))
            && let Some(reference) = reference(variable)
        {
            self.found
                .insert(reference, (names == [text]) != is_negated);
        }
        walk::walk_binary_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Some(variable) = array_test(it)
            && let Some(names) = self.type_names(variable)
            && !names.contains(&"object")
            && let Some(reference) = reference(variable)
            && let Some(function) = self.analysis.built_in(&self.module.scoping, it)
            && function.rust == "is_array"
        {
            self.found.insert(reference, false);
        }
        walk::walk_call_expression(self, it);
    }
}

struct Rebuilder<'s, 'a> {
    ast: AstBuilder<'a>,
    allocator: &'a Allocator,
    module: &'s Module<'a>,
    found: FxHashMap<ReferenceId, bool>,
    /// The constants that are passed where a literal does better.
    patterns: FxHashMap<ReferenceId, &'s RegExpLiteral<'a>>,
    /// Whether something that is gone may have been why another type isn't known.
    matters: bool,
}

/// Whether statements give something to other code, unless they throw.
#[derive(Default)]
struct Gives(bool);

impl<'a> Visit<'a> for Gives {
    fn visit_throw_statement(&mut self, _: &ThrowStatement<'a>) {}

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        self.0 |= it.argument.is_some();
    }

    fn visit_call_expression(&mut self, _: &CallExpression<'a>) {
        self.0 = true;
    }

    fn visit_new_expression(&mut self, _: &NewExpression<'a>) {
        self.0 = true;
    }

    fn visit_assignment_expression(&mut self, _: &AssignmentExpression<'a>) {
        self.0 = true;
    }

    fn visit_yield_expression(&mut self, _: &YieldExpression<'a>) {
        self.0 = true;
    }
}

impl<'a> Rebuilder<'_, 'a> {
    /// Notes what won't be there any more.
    fn drops(&mut self, statements: &[Statement<'a>]) {
        let mut gives = Gives::default();
        for statement in statements {
            gives.visit_statement(statement);
        }
        self.matters |= gives.0;
    }

    /// The result of a test that always has the same.
    fn result(&self, it: &Expression<'a>) -> Option<bool> {
        let variable = match it {
            Expression::BinaryExpression(it) => type_test(it)?.0,
            Expression::CallExpression(it) => array_test(it)?,
            _ => return None,
        };
        self.found.get(&reference(variable)?).copied()
    }

    /// Whether other code can do without statements that never run: they declare nothing that it
    /// uses.
    fn can_go(&self, statements: &[Statement<'a>]) -> bool {
        let mut names = Declared::default();
        for statement in statements {
            names.visit_statement(statement);
        }
        !names.is_hoisted
            && names.symbols.iter().all(|symbol| {
                let mut all = self
                    .module
                    .scoping
                    .get_resolved_reference_ids(*symbol)
                    .iter();
                all.all(|it| names.references.contains(it))
            })
    }
}

/// What statements declare and use.
#[derive(Default)]
struct Declared {
    /// Whether the function around them has some of it too.
    is_hoisted: bool,
    symbols: Vec<SymbolId>,
    references: FxHashSet<ReferenceId>,
}

impl<'a> Visit<'a> for Declared {
    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        self.is_hoisted |= it.kind == VariableDeclarationKind::Var;
        walk::walk_variable_declaration(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.is_hoisted |= it.is_declaration();
        walk::walk_function(self, it, flags);
    }

    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        self.symbols.extend(it.symbol_id.get());
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.references.extend(it.reference_id.get());
    }
}

fn boolean(it: &Expression<'_>) -> Option<bool> {
    match it.without_parentheses() {
        Expression::BooleanLiteral(it) => Some(it.value),
        _ => None,
    }
}

/// Whether nothing after a statement in its block runs.
fn leaves(it: &Statement<'_>) -> bool {
    match it {
        Statement::ReturnStatement(_) | Statement::ThrowStatement(_) => true,
        Statement::BlockStatement(it) => it.body.last().is_some_and(leaves),
        _ => false,
    }
}

impl<'a> Rebuilder<'_, 'a> {
    /// Goes through what is called or deleted: `(true && list.at)(0)` has no `this`, so it isn't
    /// `list.at(0)`.
    fn visit_place(&mut self, it: &mut Expression<'a>) {
        match it {
            Expression::ParenthesizedExpression(it) => self.visit_place(&mut it.expression),
            Expression::LogicalExpression(_) | Expression::ConditionalExpression(_) => {
                walk_mut::walk_expression(self, it);
            }
            _ => self.visit_expression(it),
        }
    }
}

impl<'a> VisitMut<'a> for Rebuilder<'_, 'a> {
    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        if let Some(result) = self.result(it) {
            *it = Expression::new_boolean_literal(it.span(), result, &self.ast);
            return;
        }
        if let Some(reference) = reference(it)
            && let Some(literal) = self.patterns.get(&reference)
        {
            let mut literal = literal.clone_in(self.allocator);
            literal.span = it.span();
            *it = Expression::RegExpLiteral(oxc_allocator::ArenaBox::new_in(
                literal,
                &self.allocator,
            ));
            return;
        }
        match it {
            Expression::CallExpression(it) => {
                self.visit_place(&mut it.callee);
                self.visit_arguments(&mut it.arguments);
                return;
            }
            Expression::TaggedTemplateExpression(it) => {
                self.visit_place(&mut it.tag);
                self.visit_template_literal(&mut it.quasi);
                return;
            }
            Expression::UnaryExpression(it)
                if matches!(it.operator, UnaryOperator::Delete | UnaryOperator::Typeof) =>
            {
                self.visit_place(&mut it.argument);
                return;
            }
            _ => walk_mut::walk_expression(self, it),
        }
        if let Expression::UnaryExpression(not) = it {
            if not.operator == UnaryOperator::LogicalNot
                && let Some(result) = boolean(&not.argument)
            {
                *it = Expression::new_boolean_literal(not.span, !result, &self.ast);
            }
            return;
        }
        let left = match it {
            Expression::LogicalExpression(both) => match (both.operator, boolean(&both.left)) {
                (LogicalOperator::And, Some(true)) | (LogicalOperator::Or, Some(false)) => {
                    &mut both.right
                }
                (LogicalOperator::And | LogicalOperator::Or, Some(_)) => &mut both.left,
                _ => return,
            },
            Expression::ConditionalExpression(either) => match boolean(&either.test) {
                Some(true) => &mut either.consequent,
                Some(false) => &mut either.alternate,
                None => return,
            },
            _ => return,
        };
        // A function would get the name of what it is put in.
        if matches!(
            left.without_parentheses(),
            Expression::FunctionExpression(_)
                | Expression::ArrowFunctionExpression(_)
                | Expression::ClassExpression(_)
        ) {
            return;
        }
        let left = left.take_in(&self.ast);
        self.matters |= !matches!(left, Expression::BooleanLiteral(_));
        *it = left;
    }

    fn visit_statement(&mut self, it: &mut Statement<'a>) {
        walk_mut::walk_statement(self, it);
        let Statement::IfStatement(test) = it else {
            return;
        };
        let new = match boolean(&test.test) {
            Some(true) if self.can_go(test.alternate.as_slice()) => {
                self.drops(test.alternate.as_slice());
                test.consequent.take_in(&self.ast)
            }
            Some(false) if self.can_go(std::slice::from_ref(&test.consequent)) => {
                self.drops(std::slice::from_ref(&test.consequent));
                match test.alternate.take() {
                    Some(it) => it,
                    None => Statement::new_empty_statement(test.span, &self.ast),
                }
            }
            _ => return,
        };
        *it = new;
    }

    fn visit_statements(&mut self, it: &mut ArenaVec<'a, Statement<'a>>) {
        // What came after a `return` before did so for a reason that isn't known here.
        let before = it.iter().position(leaves);
        walk_mut::walk_statements(self, it);
        let last = it.iter().position(leaves);
        if let Some(last) = last.filter(|_| last != before)
            && self.can_go(&it[last + 1..])
        {
            self.drops(&it[last + 1..]);
            it.truncate(last + 1);
        }
        it.retain(|it| !matches!(it, Statement::EmptyStatement(_)));
    }
}
