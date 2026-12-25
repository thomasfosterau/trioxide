//! Object patterns in loops and parameters, as declarations of their own.
//!
//! `for (const { a } of list) …` becomes `for (const it of list) { const { a } = it; … }`, and
//! `({ a }) => …` becomes `(it) => { const { a } = it; … }`, so that only declarations take
//! objects apart. This is only done where nothing can tell the difference.

use oxc_allocator::{Allocator, ArenaVec, GetAllocator as _, TakeIn as _};
use oxc_ast::{
    ast::{
        ArrowFunctionBody, ArrowFunctionExpression, BindingPattern, Class, Expression,
        ForOfStatement, ForStatementLeft, FormalParameters, Function, FunctionBody,
        IdentifierReference, MethodDefinition, Program, Statement, VariableDeclaration,
        VariableDeclarationKind, VariableDeclarator,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_span::SPAN;
use oxc_str::Ident;
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::FxHashSet;

/// What V8 calls the value of a loop in its errors. No variable of the program has this name.
const ELEMENT: &str = ".for";

/// The start of the names of parameters that had patterns, which V8 has no name for either.
const PARAMETER: &str = ".parameter";

/// How errors refer to a variable, if this made it.
pub fn name_in_errors(variable: &str) -> &str {
    if variable.starts_with(PARAMETER) {
        ""
    } else {
        variable
    }
}

/// Moves the patterns of a program into declarations.
pub fn lower<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    let mut lowering = Lowering {
        ast: AstBuilder::from_program(allocator, program),
        is_derived: false,
    };
    lowering.visit_program(program);
}

struct Lowering<'a> {
    ast: AstBuilder<'a>,
    /// Whether the class around has a superclass.
    is_derived: bool,
}

impl<'a> Lowering<'a> {
    /// `kind pattern = name;`
    fn declaration(
        &self,
        kind: VariableDeclarationKind,
        pattern: BindingPattern<'a>,
        name: Ident<'a>,
    ) -> Statement<'a> {
        let value = Expression::new_identifier(SPAN, name, &self.ast);
        let declarator =
            VariableDeclarator::new(SPAN, pattern, None, Some(value), false, &self.ast);
        Statement::new_variable_declaration(SPAN, kind, [declarator], false, &self.ast)
    }

    fn name(&self, name: &str) -> Ident<'a> {
        Ident::from_str_in(name, &self.ast)
    }

    /// Replaces the patterns of parameters by variables, and returns the declarations that take
    /// their values apart.
    fn parameters(&self, it: &mut FormalParameters<'a>) -> Vec<Statement<'a>> {
        let mut declarations = Vec::new();
        for (index, item) in it.items.iter_mut().enumerate() {
            if !matches!(item.pattern, BindingPattern::ObjectPattern(_)) {
                continue;
            }
            let name = self.name(&format!("{PARAMETER}{index}"));
            let variable = BindingPattern::new_binding_identifier(SPAN, name, &self.ast);
            let pattern = std::mem::replace(&mut item.pattern, variable);
            declarations.push(self.declaration(VariableDeclarationKind::Let, pattern, name));
        }
        declarations
    }

    fn prepend(&self, declarations: Vec<Statement<'a>>, body: &mut FunctionBody<'a>) {
        let statements = body.statements.take_in(&self.ast);
        let all = declarations.into_iter().chain(statements);
        body.statements = ArenaVec::from_iter_in(all, &self.ast.allocator());
    }
}

/// Whether the patterns among the parameters can be moved. All others have to be plain, and
/// what a pattern evaluates can only see parameters that are initialised by then.
fn can_move(it: &FormalParameters<'_>) -> bool {
    let is_pattern =
        |pattern: &BindingPattern<'_>| matches!(pattern, BindingPattern::ObjectPattern(_));
    let last = it.items.len().saturating_sub(1);
    let mut items = it.items.iter().enumerate();
    it.items.iter().any(|item| is_pattern(&item.pattern))
        && it.rest.is_none()
        && items.all(|(index, item)| {
            let is_plain = matches!(item.pattern, BindingPattern::BindingIdentifier(_));
            let is_simple = is_pattern(&item.pattern)
                && (index == last || {
                    let mut finder = Evaluates(false);
                    finder.visit_binding_pattern(&item.pattern);
                    !finder.0
                });
            item.initializer.is_none() && item.decorators.is_empty() && (is_plain || is_simple)
        })
}

/// Finds out whether a pattern has code of the program: computed names or default values.
struct Evaluates(bool);

impl<'a> Visit<'a> for Evaluates {
    fn visit_expression(&mut self, it: &Expression<'a>) {
        self.0 |= !it.is_literal();
    }
}

/// Finds out whether a function's body has something that sees how its parameters are declared:
/// `arguments`, `eval`, or a `var` or function with the name of one.
struct Body<'n> {
    names: &'n FxHashSet<String>,
    depth: usize,
    found: bool,
}

impl<'a> Visit<'a> for Body<'_> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.found |= matches!(it.name.as_str(), "arguments" | "eval");
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        if self.depth == 0 && it.kind.is_var() {
            let mut declarations = it.declarations.iter();
            self.found |= declarations.any(|it| {
                let mut ids = it.id.get_binding_identifiers().into_iter();
                ids.any(|id| self.names.contains(id.name.as_str()))
            });
        }
        walk::walk_variable_declaration(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        let id = it.id.as_ref().filter(|_| it.is_declaration());
        self.found |= id.is_some_and(|id| self.names.contains(id.name.as_str()));
        self.depth += 1;
        walk::walk_function(self, it, flags);
        self.depth -= 1;
    }
}

fn is_hidden_from(it: &FormalParameters<'_>, visit: impl FnOnce(&mut Body<'_>)) -> bool {
    let ids = it.items.iter();
    let names = ids
        .flat_map(|item| item.pattern.get_binding_identifiers())
        .map(|id| id.name.to_string())
        .collect();
    let mut body = Body {
        names: &names,
        depth: 0,
        found: false,
    };
    for item in &it.items {
        body.visit_binding_pattern(&item.pattern);
    }
    visit(&mut body);
    !body.found
}

impl<'a> VisitMut<'a> for Lowering<'a> {
    fn visit_for_of_statement(&mut self, it: &mut ForOfStatement<'a>) {
        walk_mut::walk_for_of_statement(self, it);
        let ForStatementLeft::VariableDeclaration(left) = &mut it.left else {
            return;
        };
        let kind = left.kind;
        if !matches!(
            kind,
            VariableDeclarationKind::Let | VariableDeclarationKind::Const
        ) {
            return;
        }
        let [declarator] = &mut left.declarations[..] else {
            return;
        };
        if !matches!(declarator.id, BindingPattern::ObjectPattern(_)) {
            return;
        }
        let name = self.name(ELEMENT);
        let variable = BindingPattern::new_binding_identifier(SPAN, name, &self.ast);
        let pattern = std::mem::replace(&mut declarator.id, variable);
        let declaration = self.declaration(kind, pattern, name);
        let body = it.body.take_in(&self.ast);
        it.body = Statement::new_block_statement(SPAN, [declaration, body], &self.ast);
    }

    fn visit_class(&mut self, it: &mut Class<'a>) {
        let outer = std::mem::replace(&mut self.is_derived, it.heritage.is_some());
        walk_mut::walk_class(self, it);
        self.is_derived = outer;
    }

    fn visit_method_definition(&mut self, it: &mut MethodDefinition<'a>) {
        if it.kind.is_constructor() && self.is_derived {
            // It has to start with the `super(…)`.
            walk_mut::walk_function(self, &mut it.value, ScopeFlags::Function);
            return;
        }
        walk_mut::walk_method_definition(self, it);
    }

    fn visit_function(&mut self, it: &mut Function<'a>, flags: ScopeFlags) {
        walk_mut::walk_function(self, it, flags);
        // Calling a generator evaluates its patterns, but not its body.
        if it.generator || !can_move(&it.params) {
            return;
        }
        let Some(body) = &mut it.body else { return };
        if is_hidden_from(&it.params, |found| found.visit_function_body(body)) {
            let declarations = self.parameters(&mut it.params);
            self.prepend(declarations, body);
        }
    }

    fn visit_arrow_function_expression(&mut self, it: &mut ArrowFunctionExpression<'a>) {
        walk_mut::walk_arrow_function_expression(self, it);
        if !can_move(&it.params)
            || !is_hidden_from(&it.params, |found| {
                found.visit_arrow_function_body(&it.body);
            })
        {
            return;
        }
        let declarations = self.parameters(&mut it.params);
        if let ArrowFunctionBody::FunctionBody(body) = &mut it.body {
            self.prepend(declarations, body);
            return;
        }
        let value = it.body.take_in(&self.ast).into_expression();
        let result = Statement::new_return_statement(SPAN, Some(value), &self.ast);
        let statements = declarations.into_iter().chain([result]);
        it.body = ArrowFunctionBody::FunctionBody(FunctionBody::boxed(
            SPAN,
            ArenaVec::new_in(&self.ast.allocator()),
            ArenaVec::from_iter_in(statements, &self.ast.allocator()),
            &self.ast,
        ));
    }
}
