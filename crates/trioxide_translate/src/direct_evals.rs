//! Direct calls of `eval`, whose code uses the variables around the call.
//!
//! `eval(code)` becomes
//!
//! ```js
//! .eval(eval(code), "scope", "let x", () => x, (.value) => x = .value, "function", …)
//! ```
//!
//! so everything after this sees functions that may run at any time, which read and assign every
//! variable around the call. `trioxide_ecma`'s `evaluate_in_scopes` says what the texts mean; the
//! interpreter there runs the code. The variables that sloppy code declares go to an object that the
//! function around the call has, `.scope0`, where [`crate::with_statements`] has the names in
//! the function looked up, as in the object of a `with`.

use std::fmt::Write as _;

use oxc_allocator::{Allocator, ArenaVec, TakeIn as _};
use oxc_ast::{
    AstKind,
    ast::{
        Argument, BindingIdentifier, CallExpression, ClassElement, Expression, IdentifierReference,
        MethodDefinitionKind, Program, PropertyKey,
    },
};
use oxc_ast_visit::{Visit, VisitMut};
use oxc_parser::Parser;
use oxc_semantic::{AstNodes, Scoping};
use oxc_span::{GetSpan, SPAN, SourceType, Span};
use oxc_str::Ident;
use oxc_syntax::{node::NodeId, scope::ScopeId, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::parameter_scopes::is_in_parameters;

/// The function that a direct `eval` becomes a call of.
pub const EVAL: &str = ".eval";

/// The function that makes the object for what `eval` declares, and the start of the names of the
/// variables for those.
pub const SCOPE: &str = ".scope";

/// The call that a direct `eval` was, and its scopes.
pub fn parts<'e, 'a>(
    it: &'e CallExpression<'a>,
) -> Option<(&'e CallExpression<'a>, &'e [Argument<'a>])> {
    match (&it.callee, it.arguments.as_slice()) {
        (Expression::Identifier(id), [Argument::CallExpression(call), scopes @ ..])
            if id.name == EVAL =>
        {
            Some((call, scopes))
        }
        _ => None,
    }
}

/// Whether this makes the object for what `eval` declares.
pub fn makes_scope(it: &CallExpression<'_>) -> bool {
    matches!(&it.callee, Expression::Identifier(id) if id.name == SCOPE)
}

/// Whether a call may be a direct `eval`.
pub fn is_direct(it: &CallExpression<'_>) -> bool {
    !it.optional && matches!(&it.callee, Expression::Identifier(id) if id.name == "eval")
}

/// Finds out whether there is a direct `eval`.
#[derive(Default)]
pub struct HasEval(pub bool);

impl<'a> Visit<'a> for HasEval {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        self.0 |= is_direct(it);
        oxc_ast_visit::walk::walk_call_expression(self, it);
    }
}

/// Whether there is a direct `eval`, before [`crate::with_statements`] lowers them.
pub fn is_in(program: &Program<'_>) -> bool {
    let mut found = HasEval::default();
    found.visit_program(program);
    found.0
}

/// One in the program.
#[derive(Debug)]
pub struct DirectEval {
    pub node: NodeId,
    /// The scope that its variables go to, if it is sloppy and that isn't the global one.
    pub home: Option<ScopeId>,
    /// Whether it is in the parameters of that scope's function.
    pub is_in_parameters: bool,
}

/// Finds the direct `eval`s of a program.
pub fn find(
    scoping: &Scoping,
    nodes: &AstNodes<'_>,
    scripts: &FxHashSet<ScopeId>,
) -> Vec<DirectEval> {
    let calls = nodes
        .iter()
        .filter(|node| matches!(node.kind(), AstKind::CallExpression(it) if is_direct(it)));
    let found = calls.map(|node| {
        let mut around = scoping.scope_ancestors(node.scope_id());
        let is_sloppy = !scoping.scope_flags(node.scope_id()).is_strict_mode();
        let home = around.find(|it| scoping.scope_flags(*it).is_var());
        let home = home.filter(|it| is_sloppy && !scripts.contains(it));
        DirectEval {
            node: node.id(),
            home,
            is_in_parameters: home
                .is_some_and(|it| is_in_parameters(nodes, node.id(), scoping.get_node_id(it))),
        }
    });
    found.collect()
}

/// Describes the scopes around calls.
pub struct Scopes<'s, 'n, 'a> {
    pub scoping: &'s Scoping,
    pub nodes: &'s AstNodes<'n>,
    /// The variables for the objects of `with`s and of functions around `eval`s, by scope.
    pub names: &'s FxHashMap<ScopeId, Ident<'a>>,
    /// Those for `eval`s in the parameters of functions.
    pub parameter_names: &'s FxHashMap<ScopeId, Ident<'a>>,
    /// Those of the functions that hold scripts.
    pub scripts: &'s FxHashSet<ScopeId>,
    /// What none of the program's names starts with.
    pub prefix: &'s str,
}

/// Writes the arguments for one call.
struct Writer<'e> {
    text: String,
    prefix: &'e str,
    /// The code, if it is known: only names in it matter.
    code: Option<&'e str>,
    /// Whether the call is in a function that has its own `this` and `arguments`, so that those of
    /// the functions around it can't be used.
    has_function: bool,
}

impl Writer<'_> {
    fn label(&mut self, label: &str) {
        let _ = write!(self.text, ", {label:?}");
    }

    fn matters(&self, name: &str) -> bool {
        self.code
            .is_none_or(|code| code.contains("eval") || code.contains('\\') || code.contains(name))
    }

    fn variable(&mut self, kind: &str, name: &str) {
        if !self.matters(name) {
            return;
        }
        let prefix = self.prefix;
        self.label(&format!("{kind} {name}"));
        let _ = write!(self.text, ", () => {name}, ");
        let _ = if matches!(kind, "const" | "name") {
            write!(self.text, "null")
        } else {
            write!(self.text, "({prefix}value) => {{ {name} = {prefix}value }}")
        };
    }

    fn constant(&mut self, name: &str, value: &str) {
        let is_used = match name {
            "%this" => self.matters("this") || self.matters("super"),
            "%target" => self.matters("target"),
            "%function" | "%construct" => self.matters("super"),
            _ => self.matters(name),
        };
        if is_used {
            self.label(&format!("const {name}"));
            let _ = write!(self.text, ", {value}, null");
        }
    }

    fn accessors(&mut self, name: &str, functions: &str) {
        self.constant(name, &format!("() => [{functions}]"));
    }

    /// An object that names are looked up in, if there is one.
    fn object(&mut self, label: &str, name: Option<&Ident<'_>>) {
        if let Some(name) = name {
            self.label(label);
            let name = name.trim_start_matches('.');
            let _ = write!(self.text, ", {}{name}", self.prefix);
        }
    }

    fn super_property(&mut self) {
        let p = self.prefix;
        self.accessors(
            "%function",
            &format!(
                "({p}key) => super[{p}key], ({p}key, {p}value) => {{ super[{p}key] = {p}value }}"
            ),
        );
    }
}

impl Scopes<'_, '_, '_> {
    /// The text of a call that has everything but its first argument.
    pub fn describe(&self, eval: &DirectEval) -> String {
        let AstKind::CallExpression(call) = self.nodes.kind(eval.node) else {
            return String::new();
        };
        let code = match call.arguments.as_slice() {
            [Argument::StringLiteral(it)] => it.value.as_str(),
            _ => None,
        };
        let prefix = self.prefix;
        let mut out = Writer {
            text: format!("{prefix}eval(0"),
            prefix,
            code,
            has_function: false,
        };
        let mut scope = Some(self.nodes.get_node(eval.node).scope_id());
        let mut inner = eval.node;
        for node in self.nodes.ancestor_ids(eval.node) {
            // The scopes between two nodes are those of the outer one.
            let around = self.nodes.get_node(node).scope_id();
            self.field(node, inner, &mut out);
            while let Some(own) = scope
                && (own != around || node == NodeId::ROOT)
            {
                self.scope(own, node, eval, &mut out);
                scope = self.scoping.scope_parent_id(own);
            }
            inner = node;
        }
        out.text.push(')');
        out.text
    }

    /// The function that evaluates the initialiser of a field, if the call is in one.
    fn field(&self, node: NodeId, inner: NodeId, out: &mut Writer<'_>) {
        let AstKind::PropertyDefinition(it) = self.nodes.kind(node) else {
            return;
        };
        let inner = self.nodes.kind(inner).span();
        if it.value.as_ref().is_some_and(|value| value.span() == inner) {
            if out.has_function {
                out.label("function");
                return;
            }
            out.label("function target super initializer");
            out.constant("%this", "() => this");
            out.constant("%target", "() => undefined");
            out.super_property();
            out.has_function = true;
        }
    }

    fn scope(&self, scope: ScopeId, node: NodeId, eval: &DirectEval, out: &mut Writer<'_>) {
        let kind = self.nodes.kind(node);
        match kind {
            AstKind::WithStatement(_) => {
                out.object("with", self.names.get(&scope));
                return;
            }
            AstKind::Class(class) => {
                out.label("scope");
                self.variables(scope, node, |_, _| true, out);
                for element in &class.body.body {
                    private_name(element, out);
                }
                return;
            }
            _ => {}
        }
        if !self.scoping.scope_flags(scope).is_var() {
            out.label("scope");
            self.variables(scope, node, |_, _| true, out);
            return;
        }
        let sees_parameters = is_in_parameters(self.nodes, eval.node, node);
        out.label("scope");
        if sees_parameters {
            // The body's variables don't exist yet.
            self.variables(
                scope,
                node,
                |symbol, _| {
                    let mut declarations = self.scoping.symbol_declarations(symbol);
                    declarations.any(|it| is_in_parameters(self.nodes, it, node))
                },
                out,
            );
            if matches!(kind, AstKind::Function(_)) && !out.has_function {
                out.variable("let", "arguments");
            }
            if eval.home == Some(scope) {
                out.object("parameters", self.parameter_names.get(&scope));
            } else {
                out.object("evaluated", self.parameter_names.get(&scope));
            }
        } else {
            self.variables(scope, node, |_, kind| !is_variable(kind), out);
            out.object("evaluated", self.names.get(&scope));
        }
        self.function(kind, node, out);
        if !sees_parameters {
            self.variables(scope, node, |_, kind| is_variable(kind), out);
            out.object("evaluated", self.parameter_names.get(&scope));
        }
    }

    /// What isn't a variable of a function.
    fn function(&self, kind: AstKind<'_>, node: NodeId, out: &mut Writer<'_>) {
        let is_arrow = matches!(kind, AstKind::ArrowFunctionExpression(_));
        if out.has_function {
            out.label(if is_arrow {
                "function arrow"
            } else {
                "function"
            });
            return;
        }
        out.has_function = !is_arrow;
        match kind {
            // A script has none of what a function has.
            AstKind::Function(function)
                if let Some(scope) = function.scope_id.get()
                    && self.scripts.contains(&scope) =>
            {
                out.label("function");
                out.constant("%this", "() => this");
            }
            AstKind::Function(function) => {
                let (has_super, is_derived) = self.method(node);
                let mut label = "function target".to_owned();
                if has_super {
                    label.push_str(" super");
                }
                if is_derived {
                    label.push_str(" derived");
                }
                out.label(&label);
                out.constant("%this", "() => this");
                out.constant("%target", "() => new.target");
                if has_super {
                    out.super_property();
                }
                if is_derived {
                    let p = out.prefix;
                    let call = format!("(...{p}list) => super(...{p}list)");
                    out.constant("%construct", &format!("() => {call}"));
                }
                let scope = function.scope_id.get();
                let is_replaced = scope.is_some_and(|scope| {
                    self.scoping
                        .get_binding(scope, "arguments".into())
                        .is_some()
                });
                if !is_replaced {
                    let is_strict =
                        scope.is_some_and(|it| self.scoping.scope_flags(it).is_strict_mode());
                    // Strict code can't assign it.
                    out.variable(if is_strict { "const" } else { "var" }, "arguments");
                }
            }
            AstKind::StaticBlock(_) => {
                out.label("function target super initializer");
                out.constant("%this", "() => this");
                out.constant("%target", "() => undefined");
                out.super_property();
            }
            AstKind::Program(_) => {
                out.label("function");
                out.constant("%this", "() => undefined");
            }
            _ => out.label("function arrow"),
        }
    }

    /// Whether a function can use `super.x`, and `super()`.
    fn method(&self, node: NodeId) -> (bool, bool) {
        match self.nodes.parent_kind(node) {
            AstKind::MethodDefinition(it) => {
                let is_constructor = it.kind == MethodDefinitionKind::Constructor;
                let mut around = self.nodes.ancestor_kinds(node);
                let class = around.find_map(|it| match it {
                    AstKind::Class(it) => Some(it),
                    _ => None,
                });
                let is_derived = class.is_some_and(|it| it.heritage.is_some());
                (true, is_constructor && is_derived)
            }
            AstKind::ObjectMethodProperty(_) => (true, false),
            _ => (false, false),
        }
    }

    /// The variables of a scope that `wanted` takes.
    fn variables(
        &self,
        scope: ScopeId,
        node: NodeId,
        wanted: impl Fn(SymbolId, &str) -> bool,
        out: &mut Writer<'_>,
    ) {
        for (name, symbol) in self.scoping.get_bindings(scope) {
            let flags = self.scoping.symbol_flags(*symbol);
            if !flags.is_value() && !flags.is_import() || name.starts_with('.') {
                continue;
            }
            let kind = if self.is_own_name(*symbol, node) {
                if matches!(self.nodes.kind(node), AstKind::Class(_)) {
                    "const"
                } else {
                    "name"
                }
            } else if flags.is_catch_variable() {
                let declaration = self.scoping.symbol_declaration(*symbol);
                match self.nodes.kind(declaration) {
                    AstKind::CatchParameter(it) if it.pattern.is_binding_identifier() => "catch",
                    _ => "let",
                }
            } else if flags.is_const_variable() || flags.is_import() {
                "const"
            } else if flags.is_function_scoped_declaration()
                || flags.is_function() && self.scoping.scope_flags(scope).is_var()
            {
                "var"
            } else {
                "let"
            };
            if wanted(*symbol, kind) {
                out.variable(kind, name);
            }
        }
    }

    /// Whether this is the name of a function or class expression inside of it.
    fn is_own_name(&self, symbol: SymbolId, node: NodeId) -> bool {
        let is_symbol = |id: &Option<BindingIdentifier<'_>>| {
            id.as_ref().and_then(|id| id.symbol_id.get()) == Some(symbol)
        };
        match self.nodes.kind(node) {
            AstKind::Function(it) => is_symbol(&it.id),
            AstKind::Class(it) => is_symbol(&it.id),
            _ => false,
        }
    }
}

fn is_variable(kind: &str) -> bool {
    matches!(kind, "var" | "name")
}

/// Functions that use a private name of a class.
fn private_name(element: &ClassElement<'_>, out: &mut Writer<'_>) {
    let key = match element {
        ClassElement::MethodDefinition(it) => &it.key,
        ClassElement::PropertyDefinition(it) => &it.key,
        ClassElement::AccessorProperty(it) => &it.key,
        _ => return,
    };
    let PropertyKey::PrivateIdentifier(id) = key else {
        return;
    };
    let p = out.prefix;
    let name = &id.name;
    out.accessors(
        &format!("#{name}"),
        &format!(
            "({p}of) => {p}of.#{name}, ({p}of, {p}value) => {{ {p}of.#{name} = {p}value }}, \
             ({p}of) => #{name} in {p}of"
        ),
    );
}

/// The arguments that describe the variables of a script, which are a `let`, a `const` or the like
/// and a name.
pub fn script_variables<'a>(
    allocator: &'a Allocator,
    variables: &[(&str, &str)],
    prefix: &str,
) -> Option<ArenaVec<'a, Argument<'a>>> {
    let mut out = Writer {
        text: format!("{prefix}share(\"scope\""),
        prefix,
        code: None,
        has_function: false,
    };
    for (kind, name) in variables {
        out.variable(kind, name);
    }
    out.text.push(')');
    arguments(allocator, &out.text, prefix)
}

/// What none of the names in a source text starts with.
pub fn free_prefix(source: &str) -> String {
    let candidates = (0..).map(|index| format!("$own{index}_"));
    let mut free = candidates.filter(|it| !source.contains(it.as_str()));
    free.next().unwrap_or_default()
}

/// Parses what [`Scopes::describe`] wrote. Its names with the prefix start with a dot instead.
pub fn arguments<'a>(
    allocator: &'a Allocator,
    text: &str,
    prefix: &str,
) -> Option<ArenaVec<'a, Argument<'a>>> {
    /// Gives the names their dots, and takes away the places in a text that isn't the program's.
    struct Fix<'p, 'a> {
        allocator: &'a Allocator,
        prefix: &'p str,
    }

    impl<'a> Fix<'_, 'a> {
        fn name(&self, name: &mut Ident<'a>) {
            if let Some(rest) = name.strip_prefix(self.prefix) {
                *name = Ident::from_str_in(&format!(".{rest}"), &self.allocator);
            }
        }
    }

    impl<'a> VisitMut<'a> for Fix<'_, 'a> {
        fn visit_span(&mut self, it: &mut Span) {
            *it = SPAN;
        }

        fn visit_identifier_reference(&mut self, it: &mut IdentifierReference<'a>) {
            it.span = SPAN;
            self.name(&mut it.name);
        }

        fn visit_binding_identifier(&mut self, it: &mut BindingIdentifier<'a>) {
            it.span = SPAN;
            self.name(&mut it.name);
        }
    }

    /// Finds the call.
    struct Find<'p, 'a> {
        fix: Fix<'p, 'a>,
        found: Option<ArenaVec<'a, Argument<'a>>>,
    }

    impl<'a> VisitMut<'a> for Find<'_, 'a> {
        fn visit_call_expression(&mut self, it: &mut CallExpression<'a>) {
            self.fix.visit_arguments(&mut it.arguments);
            self.found = Some(it.arguments.take_in(&self.fix.allocator));
        }
    }

    // `super` and `new.target` are only allowed in methods. What isn't allowed there either, such as
    // `super()`, is where the text goes, and the errors about it are ignored.
    let text = allocator.alloc_str(&format!("({{ m() {{ {text} }} }})"));
    let mut parsed = Parser::new(allocator, text, SourceType::script()).parse();
    let mut find = Find {
        fix: Fix { allocator, prefix },
        found: None,
    };
    find.visit_program(&mut parsed.program);
    find.found.filter(|_| !parsed.fatal_error)
}
