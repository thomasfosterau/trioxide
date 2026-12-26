//! `var`s that share their name with the variable of a `catch` around them.
//!
//! `catch (e) { for (var e = 1; …; e++); }` declares a variable of the function, but gives values to
//! that of the `catch` (ECMA-262 §B.3.4). It becomes
//! `{ var e; try { … } catch (e) { for (e = 1; …; e++); } }`.
//!
//! `for (var a = 1 in b)` of sloppy code (§B.3.5) becomes `a = 1; { var a; for (a in b); }`.

use oxc_allocator::{Allocator, ArenaVec, TakeIn as _};
use oxc_ast::{
    ast::{
        ArrowFunctionExpression, BindingPattern, CatchClause, ForInStatement, ForStatementLeft,
        Function, Program, Statement, TryStatement, VariableDeclaration, VariableDeclarationKind,
        VariableDeclarator,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_semantic::SemanticBuilder;
use oxc_span::SPAN;
use oxc_str::Ident;
use oxc_syntax::{node::NodeId, scope::ScopeFlags};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::with_statements;

/// Makes assignments of those declarations.
pub fn lower<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    if Finder::find(program).declarations.is_empty() {
        return;
    }
    // Gives every node an id.
    drop(SemanticBuilder::new().build(program));
    let found = Finder::find(program);
    with_statements::assign_variables(allocator, program, found.declarations);
    Declaring {
        ast: AstBuilder::from_program(allocator, program),
        names: found.names,
    }
    .visit_program(program);
}

#[derive(Default)]
struct Finder<'a> {
    declarations: FxHashSet<NodeId>,
    /// The names they have, by the outermost `try` around them, or the loop.
    names: FxHashMap<NodeId, Vec<Ident<'a>>>,
    /// The variables of `catch`es around the code.
    around: Vec<Ident<'a>>,
    /// The outermost `try` with such a `catch`.
    outermost: Option<NodeId>,
}

impl<'a> Finder<'a> {
    fn find(program: &Program<'a>) -> Self {
        let mut finder = Self::default();
        finder.visit_program(program);
        finder
    }

    fn in_function(&mut self, visit: impl FnOnce(&mut Self)) {
        let around = std::mem::take(&mut self.around);
        let outermost = self.outermost.take();
        visit(self);
        self.around = around;
        self.outermost = outermost;
    }
}

impl<'a> Visit<'a> for Finder<'a> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.in_function(|this| walk::walk_function(this, it, flags));
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.in_function(|this| walk::walk_arrow_function_expression(this, it));
    }

    fn visit_try_statement(&mut self, it: &TryStatement<'a>) {
        let outer = self.outermost;
        if self.around.is_empty() {
            self.outermost = Some(it.node_id.get());
        }
        walk::walk_try_statement(self, it);
        self.outermost = outer;
    }

    fn visit_catch_clause(&mut self, it: &CatchClause<'a>) {
        let name = it.param.as_ref().and_then(|it| match &it.pattern {
            BindingPattern::BindingIdentifier(id) => Some(id.name),
            _ => None,
        });
        let length = self.around.len();
        self.around.extend(name);
        walk::walk_catch_clause(self, it);
        self.around.truncate(length);
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        if let ForStatementLeft::VariableDeclaration(declaration) = &it.left
            && let [declarator] = declaration.declarations.as_slice()
            && declarator.init.is_some()
            && let BindingPattern::BindingIdentifier(id) = &declarator.id
        {
            self.declarations.insert(declaration.node_id.get());
            self.names.insert(it.node_id.get(), vec![id.name]);
        }
        walk::walk_for_in_statement(self, it);
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        if let Some(outermost) = self.outermost
            && it.kind.is_var()
        {
            let ids = it.declarations.iter();
            let ids = ids.flat_map(|it| it.id.get_binding_identifiers());
            let names: Vec<_> = ids.map(|id| id.name).collect();
            if names.iter().any(|it| self.around.contains(it)) {
                self.declarations.insert(it.node_id.get());
                self.names.entry(outermost).or_default().extend(names);
            }
        }
        walk::walk_variable_declaration(self, it);
    }
}

struct Declaring<'a> {
    ast: AstBuilder<'a>,
    names: FxHashMap<NodeId, Vec<Ident<'a>>>,
}

impl<'a> VisitMut<'a> for Declaring<'a> {
    fn visit_statement(&mut self, it: &mut Statement<'a>) {
        walk_mut::walk_statement(self, it);
        let id = match it {
            Statement::TryStatement(it) => it.node_id.get(),
            Statement::ForInStatement(it) => it.node_id.get(),
            _ => return,
        };
        let Some(mut names) = self.names.remove(&id) else {
            return;
        };
        let mut known = FxHashSet::default();
        names.retain(|it| known.insert(*it));
        let ast = &self.ast;
        let declarators = names.into_iter().map(|name| {
            let name = BindingPattern::new_binding_identifier(SPAN, name, ast);
            VariableDeclarator::new(SPAN, name, None, None, false, ast)
        });
        let declarators = ArenaVec::from_iter_in(declarators, ast);
        let kind = VariableDeclarationKind::Var;
        let declaration = Statement::new_variable_declaration(SPAN, kind, declarators, false, ast);
        let body = ArenaVec::from_iter_in([declaration, it.take_in(ast)], ast);
        *it = Statement::new_block_statement(SPAN, body, ast);
    }
}
