//! Scripts, whose variables and functions are properties of the global object.
//!
//! No file of a program is a script, but Test262's tests are. Such code is in a function that is
//! passed to `$script` ([`trioxide_common::sloppy`]). There
//!
//! ```js
//! let a; var b = 1; function f() {} { function g() {} }
//! ```
//!
//! becomes
//!
//! ```js
//! .instantiate(["a"], ["b", "g"], ["f"], function () {}, () => f = .value);
//! let a; b = 1; ; { function g() {} .publish("g", g); }
//! ```
//!
//! so that nothing after this knows of such variables, and their names mean global ones as any
//! that a program doesn't declare. The call is `GlobalDeclarationInstantiation` (ECMA-262
//! §16.1.7); the arrow functions tell the analyses which globals it assigns. Functions in blocks of
//! sloppy code assign a global variable too (§B.3.2.2).
//!
//! Where code may be evaluated while the program runs, `.share` follows, which tells the runtime how
//! to read and assign `a`.

use oxc_allocator::{Allocator, ArenaVec, GetAllocator as _, TakeIn as _};
use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrayExpressionElement, CallExpression, Expression, Function, FunctionType,
        Program, Statement,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{VisitMut, walk_mut};
use oxc_semantic::{AstNodes, Scoping, SemanticBuilder, SymbolFlags};
use oxc_span::SPAN;
use oxc_str::Ident;
use oxc_syntax::{node::NodeId, scope::ScopeId};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_common::sloppy::SCRIPT;

use crate::{block_functions, direct_evals, with_statements};

const INSTANTIATE: &str = ".instantiate";
const PUBLISH: &str = ".publish";
const SHARE: &str = ".share";

/// What a call that was made here does.
#[derive(Debug)]
pub enum ScriptCall<'e, 'a> {
    Instantiate {
        /// The names of `let`s, `const`s and classes.
        lexical: Vec<&'e str>,
        /// The names of `var`s.
        variables: Vec<&'e str>,
        functions: Vec<(&'e str, &'e Expression<'a>)>,
    },
    /// Lets code that is evaluated use the `let`s, `const`s and classes.
    Share(&'e [Argument<'a>]),
    /// Assigns the function of a block to the global variable with its name.
    Publish(&'e str, &'e Expression<'a>),
}

impl<'e, 'a> ScriptCall<'e, 'a> {
    pub fn of(it: &'e CallExpression<'a>) -> Option<Self> {
        let Expression::Identifier(callee) = &it.callee else {
            return None;
        };
        let mut arguments = it.arguments.iter().filter_map(Argument::as_expression);
        match callee.name.as_str() {
            SHARE => Some(Self::Share(&it.arguments)),
            PUBLISH => Some(Self::Publish(text(arguments.next()?)?, arguments.next()?)),
            INSTANTIATE => {
                let [lexical, variables, functions] =
                    [arguments.next()?, arguments.next()?, arguments.next()?].map(names);
                Some(Self::Instantiate {
                    lexical,
                    variables,
                    functions: functions.into_iter().zip(arguments).collect(),
                })
            }
            _ => None,
        }
    }
}

fn text<'e>(it: &'e Expression<'_>) -> Option<&'e str> {
    match it {
        Expression::StringLiteral(it) => it.value.as_str(),
        _ => None,
    }
}

fn names<'e>(it: &'e Expression<'_>) -> Vec<&'e str> {
    let Expression::ArrayExpression(it) = it else {
        return Vec::new();
    };
    let elements = it.elements.iter();
    let elements = elements.filter_map(ArrayExpressionElement::as_expression);
    elements.filter_map(text).collect()
}

/// The function that holds a script, if this call runs one.
pub fn script<'e, 'a>(it: &'e CallExpression<'a>) -> Option<&'e Function<'a>> {
    if !matches!(&it.callee, Expression::Identifier(id) if id.name == SCRIPT) {
        return None;
    }
    match it.arguments.first()? {
        Argument::FunctionExpression(function) => Some(function),
        _ => None,
    }
}

/// The scopes of the functions that hold scripts.
pub fn scopes(nodes: &AstNodes<'_>) -> FxHashSet<ScopeId> {
    let functions = nodes.iter().filter_map(|it| match it.kind() {
        AstKind::CallExpression(it) => script(it),
        _ => None,
    });
    functions.filter_map(|it| it.scope_id.get()).collect()
}

/// What a script declares.
#[derive(Debug, Default)]
struct Declared<'a> {
    lexical: Vec<Ident<'a>>,
    /// Those of them that are constant.
    constant: FxHashSet<Ident<'a>>,
    variables: Vec<Ident<'a>>,
}

/// Has the scripts of a program declare global variables. `source` is its text.
pub fn lower<'a>(allocator: &'a Allocator, program: &mut Program<'a>, source: &str) {
    let built = SemanticBuilder::new().with_build_nodes(true).build(program);
    let (mut scoping, nodes) = built.semantic.into_scoping_and_nodes();
    let scopes = scopes(&nodes);
    let mut scripts: FxHashMap<ScopeId, Declared<'a>> = scopes
        .iter()
        .map(|scope| (*scope, Declared::default()))
        .collect();
    let copy = |name: &str| Ident::from_str_in(name, &allocator);
    for symbol in scoping.symbol_ids() {
        if let Some(script) = scripts.get_mut(&scoping.symbol_scope_id(symbol)) {
            let flags = scoping.symbol_flags(symbol);
            let is_lexical = flags.intersects(
                SymbolFlags::BlockScopedVariable | SymbolFlags::ConstVariable | SymbolFlags::Class,
            );
            if is_lexical && !flags.is_function() {
                let name = copy(scoping.symbol_name(symbol));
                script.lexical.push(name);
                if flags.is_const_variable() {
                    script.constant.insert(name);
                }
            }
        }
    }
    let mut declarations = FxHashSet::default();
    let mut functions = FxHashSet::default();
    for node in nodes.iter() {
        match node.kind() {
            AstKind::VariableDeclaration(it) if it.kind.is_var() => {
                let mut around = scoping.scope_ancestors(node.scope_id());
                let home = around.find(|it| scoping.scope_flags(*it).is_var());
                let Some(script) = home.and_then(|it| scripts.get_mut(&it)) else {
                    continue;
                };
                declarations.insert(node.id());
                let ids = it.declarations.iter();
                let ids = ids.flat_map(|it| it.id.get_binding_identifiers());
                script.variables.extend(ids.map(|it| copy(&it.name)));
            }
            AstKind::Function(it)
                if it.is_declaration() && is_at_top(&scoping, &nodes, node.id(), &scopes) =>
            {
                functions.insert(node.id());
            }
            _ => {}
        }
    }
    let mut published = FxHashSet::default();
    for (node, variable) in block_functions::find(&mut scoping, &nodes, &FxHashSet::default()) {
        if let Some(script) = scripts.get_mut(&scoping.symbol_scope_id(variable)) {
            script.variables.push(copy(scoping.symbol_name(variable)));
            published.insert(node);
        }
    }
    drop(nodes);
    drop(scoping);
    with_statements::assign_variables(allocator, program, declarations);
    let mut lowering = Lowering {
        ast: AstBuilder::from_program(allocator, program),
        scripts,
        functions,
        published,
        found: Vec::new(),
        prefix: evaluates(source).then(|| direct_evals::free_prefix(source)),
    };
    lowering.visit_program(program);
}

/// Whether a program may run code that it only gets while it runs.
fn evaluates(source: &str) -> bool {
    ["eval", "Function", "constructor"]
        .iter()
        .any(|it| source.contains(it))
}

/// Whether a function is declared in a script and not in a block of it.
fn is_at_top(
    scoping: &Scoping,
    nodes: &AstNodes<'_>,
    function: NodeId,
    scripts: &FxHashSet<ScopeId>,
) -> bool {
    let mut parents = nodes.ancestor_kinds(function);
    let parent = parents.find(|it| !matches!(it, AstKind::LabeledStatement(_)));
    let mut around = scoping.scope_ancestors(nodes.get_node(function).scope_id());
    matches!(parent, Some(AstKind::FunctionBody(_)))
        && around.next().is_some_and(|it| scripts.contains(&it))
}

struct Lowering<'a> {
    ast: AstBuilder<'a>,
    scripts: FxHashMap<ScopeId, Declared<'a>>,
    /// The functions that scripts declare.
    functions: FxHashSet<NodeId>,
    /// Those in blocks that assign global variables.
    published: FxHashSet<NodeId>,
    /// The functions of the script.
    found: Vec<(Ident<'a>, Expression<'a>)>,
    /// What no name starts with, if code that is evaluated may use the scripts' variables.
    prefix: Option<String>,
}

impl<'a> Lowering<'a> {
    fn text(&self, name: Ident<'a>) -> Expression<'a> {
        Expression::new_string_literal(SPAN, name.as_str(), None, &self.ast)
    }

    fn call(&self, name: &'static str, arguments: Vec<Expression<'a>>) -> Statement<'a> {
        let ast = &self.ast;
        let arguments = arguments.into_iter().map(Argument::from);
        self.call_with(name, ArenaVec::from_iter_in(arguments, ast))
    }

    fn call_with(
        &self,
        name: &'static str,
        arguments: ArenaVec<'a, Argument<'a>>,
    ) -> Statement<'a> {
        let ast = &self.ast;
        let call = Expression::new_call_expression(
            SPAN,
            Expression::new_identifier(SPAN, name, ast),
            None,
            arguments,
            false,
            ast,
        );
        Statement::new_expression_statement(SPAN, call, ast)
    }

    fn instantiate(
        &self,
        declared: &Declared<'a>,
        functions: Vec<(Ident<'a>, Expression<'a>)>,
    ) -> Statement<'a> {
        let list = |names: &[Ident<'a>]| {
            let mut seen = FxHashSet::default();
            let names = names.iter().filter(|name| seen.insert(name.as_str()));
            let names = names.map(|name| ArrayExpressionElement::from(self.text(*name)));
            let names = ArenaVec::from_iter_in(names, &self.ast);
            Expression::new_array_expression(SPAN, names, &self.ast)
        };
        let names: Vec<Ident<'a>> = functions.iter().map(|(name, _)| *name).collect();
        let is_variable = |name: &Ident<'a>| !names.contains(name);
        let variables = declared.variables.iter().copied().filter(is_variable);
        let variables: Vec<Ident<'a>> = variables.collect();
        let mut arguments = vec![list(&declared.lexical), list(&variables), list(&names)];
        arguments.extend(functions.into_iter().map(|(_, function)| function));
        let assigned = names.iter().chain(&variables);
        arguments.extend(assigned.map(|name| with_statements::assigner(*name, &self.ast)));
        self.call(INSTANTIATE, arguments)
    }

    /// The statement that lets code that is evaluated use a script's variables.
    fn share(&self, declared: &Declared<'a>) -> Option<Statement<'a>> {
        let prefix = self.prefix.as_ref()?;
        let kind = |name| {
            if declared.constant.contains(name) {
                "const"
            } else {
                "let"
            }
        };
        let names = declared.lexical.iter();
        let variables: Vec<_> = names.map(|name| (kind(name), name.as_str())).collect();
        if variables.is_empty() {
            return None;
        }
        let arguments = direct_evals::script_variables(self.ast.allocator(), &variables, prefix)?;
        Some(self.call_with(SHARE, arguments))
    }

    /// The statement that assigns a function in a block to a global variable.
    fn publish(&self, it: &Statement<'a>) -> Option<Statement<'a>> {
        let mut it = it;
        while let Statement::LabeledStatement(labelled) = it {
            it = &labelled.body;
        }
        let Statement::FunctionDeclaration(function) = it else {
            return None;
        };
        let name = function.id.as_ref()?.name;
        let value = Expression::new_identifier(SPAN, name, &self.ast);
        self.published
            .contains(&function.node_id.get())
            .then(|| self.call(PUBLISH, vec![self.text(name), value]))
    }
}

impl<'a> VisitMut<'a> for Lowering<'a> {
    fn visit_call_expression(&mut self, it: &mut CallExpression<'a>) {
        let scope = script(it).and_then(|it| it.scope_id.get());
        let outer = std::mem::take(&mut self.found);
        walk_mut::walk_call_expression(self, it);
        let found = std::mem::replace(&mut self.found, outer);
        let declared = scope.and_then(|it| self.scripts.remove(&it));
        let Some(declared) = declared else {
            self.found.extend(found);
            return;
        };
        // Of functions with the same name only the last counts.
        let mut functions: Vec<(Ident<'a>, Expression<'a>)> = Vec::new();
        for (name, function) in found {
            functions.retain(|(other, _)| *other != name);
            functions.push((name, function));
        }
        let first = self.instantiate(&declared, functions);
        let share = self.share(&declared);
        if let Some(Argument::FunctionExpression(function)) = it.arguments.first_mut()
            && let Some(body) = &mut function.body
        {
            let rest = body.statements.take_in(&self.ast);
            let all = std::iter::once(first).chain(share).chain(rest);
            body.statements = ArenaVec::from_iter_in(all, &self.ast);
        }
    }

    fn visit_statements(&mut self, it: &mut ArenaVec<'a, Statement<'a>>) {
        walk_mut::walk_statements(self, it);
        if it.iter().any(|it| self.publish(it).is_some()) {
            let mut all = Vec::new();
            for statement in it.take_in(&self.ast) {
                let publish = self.publish(&statement);
                all.push(statement);
                all.extend(publish);
            }
            *it = ArenaVec::from_iter_in(all, &self.ast);
        }
    }

    fn visit_statement(&mut self, it: &mut Statement<'a>) {
        walk_mut::walk_statement(self, it);
        match it {
            Statement::FunctionDeclaration(function)
                if self.functions.contains(&function.node_id.get()) =>
            {
                let Some(name) = function.id.take().map(|it| it.name) else {
                    return;
                };
                let empty = Statement::new_empty_statement(SPAN, &self.ast);
                if let Statement::FunctionDeclaration(mut function) = std::mem::replace(it, empty) {
                    function.r#type = FunctionType::FunctionExpression;
                    self.found
                        .push((name, Expression::FunctionExpression(function)));
                }
            }
            Statement::IfStatement(it) => {
                let it = &mut **it;
                for branch in std::iter::once(&mut it.consequent).chain(&mut it.alternate) {
                    if let Some(publish) = self.publish(branch) {
                        let function = branch.take_in(&self.ast);
                        *branch =
                            Statement::new_block_statement(SPAN, [function, publish], &self.ast);
                    }
                }
            }
            _ => {}
        }
    }
}
