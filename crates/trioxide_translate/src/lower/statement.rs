//! Statements (ECMA-262 §14).

use std::fmt::Write as _;

use rustc_hash::FxHashSet;

use oxc_ast::ast::{
    BindingPattern, BlockStatement, Declaration, ExportDefaultDeclarationKind, Expression,
    ForInStatement, ForOfStatement, ForStatement, ForStatementInit, ForStatementLeft,
    ModuleDeclaration, Statement, SwitchStatement, TryStatement, VariableDeclaration,
    VariableDeclarationKind,
};
use oxc_span::GetSpan as _;

use super::{
    Destructured, Ex, Exits, Jump, Kind, Lender, Lowerer,
    collections::Iteration,
    expression::returned,
    generators::Runs,
    list_views::Opened,
    quote,
    shared_rounds::SharedRounds,
    strings::unit_as,
    structs::{lent, tag_as},
};
use crate::{
    analysis::{Capture, Storage, Type},
    bound_methods::own_method,
    patterns,
    statics::function_name,
    structs::{LoopVariables, bound_field, loop_elements},
};

/// What leaves a statement early.
#[derive(Debug, Clone, Copy)]
enum Leave<'c> {
    /// `return`, with code for the value.
    Return(&'c str),
    Break(u32),
    Continue(u32),
}

/// How many cases that are Strings are told apart at once.
const TEXTS: usize = 4;

/// What a `switch` compares its cases with.
struct Subject {
    discriminant: Ex,
    /// The variable with the index of the case it starts at.
    chosen: Option<String>,
}

impl<'a> Lowerer<'_, 'a> {
    pub(super) fn statements(&mut self, statements: &[Statement<'a>], out: &mut String) {
        let late = self.late_functions(statements);
        let mut rest = statements;
        while let [statement, others @ ..] = rest {
            for (_, function) in late.iter().filter(|(it, _)| *it == statement.node_id()) {
                self.hoisted_function(function, out, None);
            }
            let is_apart = |it: &Statement<'a>| late.iter().any(|(at, _)| *at == it.node_id());
            let together = others.iter().take_while(|it| !is_apart(it)).count();
            let count = self.assign_together(&rest[..=together], out);
            if count > 0 {
                rest = &rest[count..];
            } else {
                self.statement(statement, out);
                rest = others;
            }
        }
    }

    /// Lowers the statements of a block, disposing of its resources at the end.
    pub(super) fn scoped_statements(&mut self, statements: &[Statement<'a>], out: &mut String) {
        if Self::has_using(statements) {
            let is_async = statements.iter().any(|statement| {
                matches!(statement, Statement::VariableDeclaration(it) if it.kind.is_await_using())
            });
            self.disposing(is_async, out, |this, out| this.statements(statements, out));
        } else {
            self.statements(statements, out);
        }
    }

    /// Runs `body` with a list of resources, and disposes of them.
    fn disposing(
        &mut self,
        is_async: bool,
        out: &mut String,
        body: impl FnOnce(&mut Self, &mut String),
    ) {
        let name = self.unique("disposables");
        let _ = writeln!(out, "let {name} = js::Disposables::new();");
        self.disposables.push(name.clone());
        let (completion, exits) = self.boundary(None, true, body);
        self.disposables.pop();
        let completion = if is_async {
            format!("{name}.dispose_async(&coroutine, {completion}).await")
        } else {
            format!("{name}.dispose({completion})")
        };
        self.propagate(&completion, &exits, true, None, out);
    }

    fn block(&mut self, it: &BlockStatement<'a>, out: &mut String) {
        if let Some(swap) = self.swapped_elements(it) {
            out.push_str(&swap);
            return;
        }
        self.hoist_block(&it.body, out, None);
        self.scoped_statements(&it.body, out);
    }

    pub(super) fn statement(&mut self, statement: &Statement<'a>, out: &mut String) {
        self.labelled(statement, Vec::new(), out);
    }

    fn labelled(&mut self, statement: &Statement<'a>, mut labels: Vec<String>, out: &mut String) {
        let strings = self.view_strings(statement, out);
        let Opened { arrays, lists } = self.view_elements(statement, out);
        if strings.is_some() || arrays.is_some() || lists.is_some() {
            self.unviewed(statement, labels, out);
            if let Some(count) = arrays {
                self.array_views.truncate(self.array_views.len() - count);
                out.push_str("}\n");
            }
            if let Some(count) = lists {
                self.list_views.truncate(self.list_views.len() - count);
                out.push_str("}\n");
            }
            if let Some(count) = strings {
                self.views.truncate(self.views.len() - count);
                out.push_str("}\n");
            }
            return;
        }
        if let Statement::LabeledStatement(it) = statement {
            labels.push(it.label.name.to_string());
            self.labelled(&it.body, labels, out);
            return;
        }
        self.unviewed(statement, labels, out);
    }

    /// Lowers a statement whose strings and typed arrays have been looked at.
    fn unviewed(&mut self, statement: &Statement<'a>, labels: Vec<String>, out: &mut String) {
        match statement {
            Statement::EmptyStatement(_) | Statement::DebuggerStatement(_) => {}
            Statement::WhileStatement(it) => {
                let id = self.id();
                let mut covers = String::new();
                let covered = self.cover_rounds(&it.test, None, &it.body, &mut covers);
                let test = match &covered {
                    Some(covered) => covered.test.clone(),
                    None => self.condition(&it.test),
                };
                let (body, is_labelled) = self.loop_body(id, labels, None, |this, out| {
                    this.statement(&it.body, out);
                });
                let label = label(id, is_labelled);
                let code = if test == "true" {
                    format!("{label}loop {{ {body} }}\n")
                } else {
                    format!("{label}while {test} {{ {body} }}\n")
                };
                let is_covered = covered.is_some();
                let code = self.covered_loop(covered.as_ref(), code);
                let _ = if is_covered {
                    writeln!(out, "{{ {covers} {code} }}")
                } else {
                    write!(out, "{code}")
                };
            }
            Statement::DoWhileStatement(it) => {
                let id = self.id();
                let (body, is_labelled) = self.loop_body(id, labels, Some(id), |this, out| {
                    this.statement(&it.body, out);
                });
                let test = self.condition(&it.test);
                let label = label(id, is_labelled);
                let _ = writeln!(out, "{label}loop {{ {body} if !({test}) {{ break; }} }}");
            }
            Statement::ForStatement(it) => self.for_statement(it, labels, out),
            Statement::ForInStatement(it) => self.for_in(it, labels, out),
            Statement::ForOfStatement(it) => self.for_of(it, labels, out),
            Statement::SwitchStatement(it) => self.switch(it, labels, out),
            statement if !labels.is_empty() => {
                let id = self.id();
                self.jumps.push(Jump::Target {
                    id,
                    labels,
                    is_loop: false,
                    is_breakable: false,
                    iterator: None,
                    continue_block: false,
                    is_broken: false,
                    is_continued: false,
                });
                let mut body = String::new();
                self.statement(statement, &mut body);
                let _ = if self.pop_target().0 {
                    writeln!(out, "'s{id}: {{ {body} }}")
                } else {
                    writeln!(out, "{{ {body} }}")
                };
            }
            Statement::BlockStatement(it) => {
                out.push_str("{ ");
                self.block(it, out);
                out.push_str("}\n");
            }
            Statement::ExpressionStatement(_) | Statement::IfStatement(_)
                if self.is_error_statement(statement) => {}
            Statement::ExpressionStatement(it)
                if let Some(code) = self.add_to_text(&it.expression) =>
            {
                let _ = writeln!(out, "{code}");
            }
            Statement::ExpressionStatement(it)
                if let Some(name) = own_method(&it.expression)
                    && let Some(receiver) = self.receiver_of(self.frame) =>
            {
                let (structure, _) = self.structure(receiver.of);
                let name = bound_field(name);
                let field = structure.fields.iter().position(|it| it.name == name);
                if let Some(field) = field.filter(|it| structure.is_late(*it)) {
                    let this = self.this().operand();
                    let _ = writeln!(out, "{this}.appear({field});");
                }
            }
            Statement::ExpressionStatement(it) => self.discard(&it.expression, out),
            Statement::IfStatement(it) => {
                let test = self.lent_instance(it);
                let test = test.unwrap_or_else(|| self.condition(&it.test));
                let _ = write!(out, "if {test} {{ ");
                self.nested(&it.consequent, out);
                out.push('}');
                if let Some(alternate) = &it.alternate {
                    out.push_str(" else ");
                    if let Statement::IfStatement(_) = alternate {
                        self.statement(alternate, out);
                    } else {
                        out.push_str("{ ");
                        self.nested(alternate, out);
                        out.push('}');
                    }
                }
                out.push('\n');
            }
            Statement::ReturnStatement(it) => {
                let mut value = match &it.argument {
                    Some(argument) => self.result(argument, out),
                    None if self.is_in_boundary() && self.keeps_result() => {
                        let value = Ex::undefined().represented_as(self.body.returns);
                        let _ = write!(out, "returned = Some({value});");
                        "js::Value::Undefined".to_owned()
                    }
                    None if self.is_in_boundary() => "js::Value::Undefined".to_owned(),
                    None => self.no_result(),
                };
                if self.body.is_async && self.body.is_generator && it.argument.is_some() {
                    value = format!("coroutine.await_value({value}).await?");
                }
                self.leave(Leave::Return(&value), out);
            }
            Statement::ThrowStatement(it) => {
                let value = self.expression(&it.argument).owned();
                let _ = writeln!(out, "return Err(js::Throw::new({value}).into());");
            }
            Statement::BreakStatement(it) => {
                let label = it.label.as_ref().map(|label| label.name.as_str());
                if let Some(id) = self.jump_target(label, false) {
                    self.leave(Leave::Break(id), out);
                }
            }
            Statement::ContinueStatement(it) => {
                let label = it.label.as_ref().map(|label| label.name.as_str());
                if let Some(id) = self.jump_target(label, true) {
                    self.leave(Leave::Continue(id), out);
                }
            }
            Statement::TryStatement(it) => self.try_statement(it, out),
            statement => {
                if let Some(declaration) = statement.as_declaration() {
                    self.declaration(declaration, out);
                } else if let Some(declaration) = statement.as_module_declaration() {
                    self.module_declaration(declaration, out);
                } else {
                    self.unsupported(statement.span(), "this syntax can't be compiled to Rust");
                }
            }
        }
    }

    /// A statement that already has a Rust block to itself.
    fn nested(&mut self, statement: &Statement<'a>, out: &mut String) {
        if let Statement::BlockStatement(it) = statement {
            self.block(it, out);
        } else {
            // Sloppy code can have a function there.
            self.hoist_block(std::slice::from_ref(statement), out, None);
            self.statement(statement, out);
        }
    }

    fn declaration(&mut self, declaration: &Declaration<'a>, out: &mut String) {
        match declaration {
            Declaration::VariableDeclaration(it) => self.variable_declaration(it, out),
            // Hoisted.
            Declaration::FunctionDeclaration(it) => {
                if let Some(variable) = self.module.block_assignments.get(&it.node_id.get())
                    && let Some(own) = it.id.as_ref().and_then(|id| id.symbol_id.get())
                {
                    let value = self.read(own);
                    out.push_str(&self.write(*variable, &value));
                    out.push('\n');
                }
            }
            Declaration::ClassDeclaration(it) => self.class_declaration(it, out),
            other => {
                self.unsupported(
                    other.span(),
                    "this TypeScript syntax can't be compiled to Rust",
                );
            }
        }
    }

    fn module_declaration(&mut self, declaration: &ModuleDeclaration<'a>, out: &mut String) {
        match declaration {
            ModuleDeclaration::ExportDeclaration(it) => self.declaration(&it.declaration, out),
            ModuleDeclaration::ExportDefaultDeclaration(it) => match &it.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(_) => {}
                ExportDefaultDeclarationKind::ClassDeclaration(class) if class.id.is_some() => {
                    self.class_declaration(class, out);
                }
                ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                    let value = self.class(class, "js::key!(\"default\")").owned();
                    let _ = writeln!(out, "DEFAULT.initialize({value});");
                }
                declaration => {
                    if let Some(expression) = declaration.as_expression() {
                        let value = self.named(expression, "js::key!(\"default\")").owned();
                        let _ = writeln!(out, "DEFAULT.initialize({value});");
                    }
                }
            },
            _ => {}
        }
    }

    fn variable_declaration(&mut self, it: &VariableDeclaration<'a>, out: &mut String) {
        for declarator in &it.declarations {
            let id = match &declarator.id {
                BindingPattern::BindingIdentifier(id) => id.symbol_id.get(),
                _ => None,
            };
            if declarator
                .init
                .as_ref()
                .is_some_and(|it| self.local_function(it))
            {
                if let Some(symbol) = id
                    && self.module.analysis.is_called_early(symbol)
                {
                    let name = self.name(Capture::Symbol(symbol));
                    let _ = writeln!(out, "{name}.initialize(js::Value::Undefined);");
                }
                continue;
            }
            let Some(init) = &declarator.init else {
                if let Some(symbol) = id
                    && it.kind != VariableDeclarationKind::Var
                {
                    self.declare(symbol, &Ex::undefined(), out);
                }
                continue;
            };
            if let Some(symbol) = id
                && let Some(instance) = self.lent.remove(&symbol)
            {
                if self.is_private(symbol) {
                    self.borrowed.insert(symbol);
                    self.kept.symbols.push(symbol);
                    let name = self.name(Capture::Symbol(symbol));
                    let _ = writeln!(out, "let {name} = {};", instance.code);
                } else {
                    self.declare(symbol, &instance, out);
                }
                continue;
            }
            if let Some(symbol) = id
                && self.is_in_text(symbol)
            {
                let code = self.start_text(init);
                let _ = writeln!(out, "{code}");
                continue;
            }
            if let Some(symbol) = id
                && let Some(variable) = self.variable(symbol)
                && variable.storage == Storage::Constant
            {
                let value = self.expression(init).code;
                let name = self.name(Capture::Symbol(symbol));
                let ty = if variable.ty == Type::Number {
                    "f64"
                } else {
                    "bool"
                };
                // Functions that use it can be items too.
                if self.constants.insert(symbol) {
                    let _ = writeln!(self.items, "const {name}: {ty} = {value};");
                }
                continue;
            }
            if let Some(symbol) = id
                && self.module.analysis.held_by(symbol).is_some()
            {
                let task = self.expression(init);
                self.tasks.insert(symbol, task.ty);
                self.kept.symbols.push(symbol);
                let name = self.name(Capture::Symbol(symbol));
                let _ = writeln!(out, "let {name} = {};", task.code);
                continue;
            }
            if !it.kind.is_using() && self.take_apart(&declarator.id, init, out) {
                continue;
            }
            let mut value = match &declarator.id {
                BindingPattern::BindingIdentifier(id) => self.named(
                    init,
                    &format!("js::key!({})", quote(function_name(&id.name))),
                ),
                BindingPattern::ArrayPattern(_) => self.iterable(init, false),
                _ => self.expression(init),
            };
            if it.kind.is_using()
                && let Some(disposables) = self.disposables.last().cloned()
            {
                let resource = self.unique("resource");
                let method = if it.kind.is_await_using() {
                    "await_using"
                } else {
                    "using"
                };
                let _ = writeln!(
                    out,
                    "let {resource} = {}; {disposables}.{method}(&{resource})?;",
                    value.owned()
                );
                value = Ex {
                    kind: Kind::Variable(None),
                    ..Ex::value(resource)
                };
            }
            if let Some(init) = &declarator.init {
                // Not every pattern before this one took its name.
                self.destructured = if patterns::is_nested(init) {
                    Destructured::Nested
                } else {
                    Destructured::Named(self.describe(init))
                };
            }
            self.bind(&declarator.id, &value, out);
        }
    }

    /// Lowers a loop's body, and says whether the loop needs its label. If the body is
    /// followed by more code in the loop, `continue_block` is its number.
    fn loop_body(
        &mut self,
        id: u32,
        labels: Vec<String>,
        continue_block: Option<u32>,
        lower: impl FnOnce(&mut Self, &mut String),
    ) -> (String, bool) {
        self.jumps.push(Jump::Target {
            id,
            labels,
            is_loop: true,
            is_breakable: true,
            iterator: None,
            continue_block: continue_block.is_some(),
            is_broken: false,
            is_continued: false,
        });
        let mut body = String::new();
        lower(self, &mut body);
        let (is_broken, is_continued) = self.pop_target();
        if continue_block.is_some() && is_continued {
            return (format!("'next{id}: {{ {body} }}"), is_broken);
        }
        (body, is_broken || is_continued)
    }

    /// Whether the statement was left with `break`, and with `continue`.
    pub(super) fn pop_target(&mut self) -> (bool, bool) {
        match self.jumps.pop() {
            Some(Jump::Target {
                is_broken,
                is_continued,
                ..
            }) => (is_broken, is_continued),
            _ => (false, false),
        }
    }

    fn for_statement(&mut self, it: &ForStatement<'a>, labels: Vec<String>, out: &mut String) {
        if let Some(ForStatementInit::VariableDeclaration(declaration)) = &it.init
            && declaration.kind.is_using()
        {
            out.push_str("{ ");
            self.disposing(declaration.kind.is_await_using(), out, |this, out| {
                this.variable_declaration(declaration, out);
                this.for_loop(it, Vec::new(), &[], out);
            });
            out.push_str("}\n");
            return;
        }
        let mut init = String::new();
        let mut shared = Vec::new();
        match &it.init {
            Some(ForStatementInit::VariableDeclaration(declaration)) => {
                if !declaration.kind.is_var() {
                    for declarator in &declaration.declarations {
                        for id in declarator.id.get_binding_identifiers() {
                            if let Some(symbol) = id.symbol_id.get()
                                && self
                                    .variable(symbol)
                                    .is_some_and(|variable| variable.storage == Storage::Shared)
                            {
                                if self.module.scoping.symbol_is_mutated(symbol) {
                                    shared.push(self.name(Capture::Symbol(symbol)));
                                }
                                if self.variable(symbol).is_some_and(|it| it.is_early) {
                                    let _ = writeln!(
                                        init,
                                        "let {} = js::Binding::uninitialized();",
                                        self.name(Capture::Symbol(symbol))
                                    );
                                }
                            }
                        }
                    }
                }
                self.variable_declaration(declaration, &mut init);
            }
            Some(other) => {
                if let Some(expression) = other.as_expression() {
                    self.discard(expression, &mut init);
                }
            }
            None => {}
        }
        // Each iteration has its own copy of the variables that closures share.
        for name in &shared {
            let _ = writeln!(init, "let mut {name} = {name}.copy();");
        }
        let _ = write!(out, "{{ {init}");
        self.for_loop(it, labels, &shared, out);
        out.push_str("}\n");
    }

    fn for_loop(
        &mut self,
        it: &ForStatement<'a>,
        labels: Vec<String>,
        shared: &[String],
        out: &mut String,
    ) {
        // If other threads help with a loop, those in it are too small for that.
        let rounds = self.shared_rounds(it);
        let is_shared = self.is_shared;
        self.is_shared |= rounds.is_some();
        let id = self.id();
        let covered = it
            .test
            .as_ref()
            .and_then(|test| self.cover_rounds(test, it.update.as_ref(), &it.body, out));
        let test = match &covered {
            Some(covered) => Some(covered.test.clone()),
            None => it.test.as_ref().map(|test| self.condition(test)),
        };
        let mut update = String::new();
        for name in shared {
            let _ = writeln!(update, "{name} = {name}.copy();");
        }
        if let Some(expression) = &it.update {
            self.discard(expression, &mut update);
        }
        let more = (!update.is_empty()).then_some(id);
        let (body, is_labelled) = self.loop_body(id, labels, more, |this, out| {
            this.nested(&it.body, out);
        });
        let body = if update.is_empty() || body.starts_with('\'') {
            body
        } else {
            format!("{{ {body} }}")
        };
        let label = label(id, is_labelled);
        let mut on_one_thread = String::new();
        let _ = match test {
            Some(test) => {
                writeln!(on_one_thread, "{label}while {test} {{ {body} {update} }}")
            }
            None => writeln!(on_one_thread, "{label}loop {{ {body} {update} }}"),
        };
        self.is_shared = is_shared;
        let on_one_thread = self.covered_loop(covered.as_ref(), on_one_thread);
        match rounds {
            Some(SharedRounds {
                open,
                variable,
                end,
            }) => {
                let _ = writeln!(
                    out,
                    "if !{open} {label}while {variable} < {end} {{ {body} {update} }} Ok(()) }}) }}) \
                     {{ {on_one_thread} }}"
                );
            }
            None => out.push_str(&on_one_thread),
        }
    }

    /// Declares the variables of a loop's head that something uses before they have a value,
    /// which includes the expression the loop is over.
    fn uninitialized_head(&self, left: &ForStatementLeft<'a>) -> String {
        let mut code = String::new();
        if let ForStatementLeft::VariableDeclaration(declaration) = left
            && !declaration.kind.is_var()
        {
            for id in declaration
                .declarations
                .iter()
                .flat_map(|it| it.id.get_binding_identifiers())
            {
                if let Some(symbol) = id.symbol_id.get() {
                    self.declare_early(symbol, &mut code);
                }
            }
        }
        code
    }

    /// Gives a loop's variable its next value. Returns the pattern for `Some(…)`, and adds
    /// what else is needed to `out`.
    fn for_left(&mut self, left: &ForStatementLeft<'a>, out: &mut String) -> String {
        if let ForStatementLeft::VariableDeclaration(declaration) = left
            && let Some(declarator) = declaration.declarations.first()
        {
            if let BindingPattern::BindingIdentifier(id) = &declarator.id
                && !declaration.kind.is_using()
                && let Some(symbol) = id.symbol_id.get()
                && self.variable(symbol).is_some_and(|variable| {
                    variable.storage == Storage::Local && variable.ty == Type::Any
                })
                && !self.is_hoisted(symbol)
            {
                let name = self.name(Capture::Symbol(symbol));
                self.kept.symbols.push(symbol);
                return if self.module.scoping.symbol_is_mutated(symbol) {
                    format!("mut {name}")
                } else {
                    name
                };
            }
            let value = self.unique("value");
            let bound = Ex {
                kind: Kind::Variable(None),
                ..Ex::value(value.clone())
            };
            out.push_str(&self.uninitialized_head(left));
            if declaration.kind.is_using()
                && let Some(disposables) = self.disposables.last()
            {
                let method = if declaration.kind.is_await_using() {
                    "await_using"
                } else {
                    "using"
                };
                let _ = writeln!(out, "{disposables}.{method}(&{value})?;");
            }
            self.destructured = Destructured::Named(".for".into());
            self.bind(&declarator.id, &bound, out);
            return value;
        }
        let value = self.unique("value");
        if let Some(target) = left.as_assignment_target() {
            let bound = Ex {
                kind: Kind::Variable(None),
                ..Ex::value(value.clone())
            };
            self.destructured = Destructured::Named(".for".into());
            self.assign_target(target, &bound, out);
        }
        value
    }

    fn for_in(&mut self, it: &ForInStatement<'a>, labels: Vec<String>, out: &mut String) {
        let id = self.id();
        let head = self.uninitialized_head(&it.left);
        let name = self.unique("name");
        if let Some((start, names, exists)) = self.names_loop(it, &name) {
            let names_name = self.unique("names");
            let bound = self.name_bound(it, &name);
            let (body, is_labelled) = self.loop_body(id, labels, None, |this, out| {
                if let ForStatementLeft::VariableDeclaration(declaration) = &it.left {
                    out.push_str(&this.uninitialized_head(&it.left));
                    this.bind(&declaration.declarations[0].id, &bound, out);
                }
                this.nested(&it.body, out);
            });
            let label = label(id, is_labelled);
            let _ = writeln!(
                out,
                "{{ {head} {start} let mut {names_name} = {names};
                {label}while let Some({name}) = {names_name}.next() {{
                    if !{exists} {{ continue; }}
                    {body}
                }} }}"
            );
            return;
        }
        let object = self.expression(&it.right).by_ref();
        let keys = self.unique("keys");
        let _ = write!(
            out,
            "{{ {head} let mut {keys} = js::enumerate_object_properties({object})?;"
        );
        let mut pattern = String::new();
        let (body, is_labelled) = self.loop_body(id, labels, None, |this, out| {
            pattern = this.for_left(&it.left, out);
            this.nested(&it.body, out);
        });
        let label = label(id, is_labelled);
        let _ = writeln!(
            out,
            "{label}while let Some({pattern}) = {keys}.step_value()? {{ {body} }} }}"
        );
    }

    fn for_of(&mut self, it: &ForOfStatement<'a>, labels: Vec<String>, out: &mut String) {
        let analysis = &self.module.analysis;
        if analysis.iterated(&it.right).is_some()
            || analysis.numbered_loop(it).is_some()
            || analysis.iterates_text(&self.module.scoping, it)
        {
            self.for_of_items(it, labels, out);
            return;
        }
        let head = self.uninitialized_head(&it.left);
        if self.for_of_running(it, &labels, &head, out) {
            return;
        }
        let id = self.id();
        let suspends = self.module.analysis.suspending.contains(&it.node_id.get());
        let entries = if suspends {
            None
        } else {
            self.entries_of(&it.right)
        };
        // The code of an async generator suspends together with the code here.
        let coroutine = if it.r#await {
            "coroutine".to_owned()
        } else {
            self.unique("channel")
        };
        let generator = self.unique("generator");
        let yields = self.unique("yields");
        let generating = if entries.is_some() {
            None
        } else {
            let runs = Runs::With(coroutine.clone(), yields.clone());
            self.generating(&it.right, it.r#await, runs)
        };
        let has_iterator = generating.is_none();
        let start = if generating.is_some() {
            let make = match (it.r#await, suspends) {
                (true, _) => "AsyncGeneration::new",
                (false, true) => "Generation::suspending",
                (false, false) => "Generation::new",
            };
            format!("js::{make}(&{coroutine}, {generator})")
        } else if let Some(object) = entries {
            format!("js::iterate_entries({object})?")
        } else {
            let get = match (suspends, it.r#await) {
                (false, _) => "iterate",
                (true, false) => "get_iterator",
                (true, true) => "get_async_iterator",
            };
            let iterable = self.iterable(&it.right, it.r#await).by_ref();
            format!(
                "js::{get}({iterable}, {})?",
                quote(&self.describe(&it.right))
            )
        };
        let iterator = self.unique("iterator");
        let _ = write!(out, "{{ {head}");
        let mut yielded = None;
        if let Some((body, ty)) = generating {
            yielded = ty;
            if let Some(ty) = ty {
                let ty = self.representation(ty);
                let _ = write!(out, "let {yields} = js::Yields::<{ty}>::default();");
            }
            if !it.r#await {
                let _ = write!(out, "let {coroutine} = js::Coroutine::default();");
            }
            let _ = write!(out, "let {generator} = ::std::pin::pin!({body});");
        }
        let _ = write!(out, " let mut {iterator} = {start};");
        let using = match &it.left {
            ForStatementLeft::VariableDeclaration(it) if it.kind.is_using() => {
                Some(it.kind.is_await_using())
            }
            _ => None,
        };
        let mut pattern = String::new();
        let elements = if suspends || yielded.is_some() {
            None
        } else {
            plain_elements(&it.left)
        };
        let step = match &elements {
            Some(elements) => format!("step_elements::<{}>()?", elements.len()),
            None if yielded.is_some() => format!("step_into(&{yields})?"),
            None => "step_value()?".to_owned(),
        };
        let mut body = |this: &mut Self, out: &mut String| {
            let body = |this: &mut Self, out: &mut String| {
                let left = match &elements {
                    Some(elements) => this.for_elements(&it.left, elements, out),
                    None => match (yielded, loop_variable(&it.left)) {
                        (Some(ty), Some(id)) => this.yielded_item(it, id, ty, out),
                        _ => this.for_left(&it.left, out),
                    },
                };
                this.nested(&it.body, out);
                left
            };
            match using {
                Some(is_async) => {
                    this.disposing(is_async, out, |this, out| pattern = body(this, out));
                }
                None => pattern = body(this, out),
            }
        };
        if !suspends {
            // The iterator closes itself if an error leaves the loop.
            self.jumps.push(Jump::Target {
                id,
                labels,
                is_loop: true,
                is_breakable: true,
                iterator: Some(iterator.clone()),
                continue_block: false,
                is_broken: false,
                is_continued: false,
            });
            let mut code = String::new();
            body(self, &mut code);
            let (is_broken, is_continued) = self.pop_target();
            let label = label(id, is_broken || is_continued);
            let _ = writeln!(
                out,
                "{label}while let Some({pattern}) = {iterator}.{step} {{ {code} }} }}"
            );
            return;
        }
        self.jumps.push(Jump::Target {
            id,
            labels,
            is_loop: true,
            is_breakable: true,
            iterator: None,
            continue_block: false,
            is_broken: false,
            is_continued: false,
        });
        // It has the variables of an async generator too.
        let is_kept = has_iterator || it.r#await;
        if is_kept {
            self.kept.names.push(iterator.clone());
        }
        let (completion, exits) = self.boundary(Some(id), true, &mut body);
        if is_kept {
            self.kept.names.pop();
        }
        let step = if it.r#await && !has_iterator {
            let next = match yielded {
                Some(_) => format!("{iterator}.step_into(&{yields})"),
                None => format!("{iterator}.step_value()"),
            };
            let next = self.keeping_with(it.node_id.get(), &next, std::slice::from_ref(&iterator));
            format!("{next}.await?")
        } else if it.r#await {
            let next = format!("coroutine.await_value({iterator}.start_next()?)");
            let next = self.keeping_with(it.node_id.get(), &next, std::slice::from_ref(&iterator));
            format!("{{ let result = {next}.await?; {iterator}.complete_next(&result)? }}")
        } else {
            format!("{iterator}.{step}")
        };
        let close = if it.r#await {
            format!("{iterator}.close_after_async(&coroutine, {completion}).await")
        } else {
            format!("{iterator}.close_after({completion})")
        };
        let mut code = String::new();
        self.propagate(&close, &exits, true, None, &mut code);
        let (is_broken, is_continued) = self.pop_target();
        let label = label(id, is_broken || is_continued);
        let _ = writeln!(
            out,
            "{label}while let Some({pattern}) = {step} {{ {code} }} }}"
        );
    }

    /// Declares the variables of a pattern with [`plain_elements`], and returns the Rust pattern
    /// for the elements.
    fn for_elements(
        &mut self,
        left: &ForStatementLeft<'a>,
        elements: &[Option<&BindingPattern<'a>>],
        out: &mut String,
    ) -> String {
        out.push_str(&self.uninitialized_head(left));
        let mut names = Vec::new();
        for element in elements {
            let Some(element) = element else {
                names.push("_".to_owned());
                continue;
            };
            let value = self.unique("value");
            let bound = Ex::value(value.clone());
            // A variable takes the element, and nothing else reads it.
            let bound = if matches!(element, BindingPattern::BindingIdentifier(_)) {
                bound
            } else {
                Ex {
                    kind: Kind::Variable(None),
                    ..bound
                }
            };
            self.bind(element, &bound, out);
            names.push(value);
        }
        format!("[{}]", names.join(", "))
    }

    /// A `for`-`of` loop over a list or collection, which has no iterator to close.
    fn for_of_items(&mut self, it: &ForOfStatement<'a>, labels: Vec<String>, out: &mut String) {
        let id = self.id();
        let head = self.uninitialized_head(&it.left);
        let is_text = self.module.analysis.iterates_text(&self.module.scoping, it);
        let iterator = self.unique("iterator");
        let numbered = self.module.analysis.numbered_loop(it);
        let numbered = numbered.map(|(.., object, variables)| (object, variables));
        let lent = if is_text { None } else { self.lent_list(it) };
        let is_copied = matches!(&lent, Some((it, _)) if it.items[0].is_copied());
        let is_lent = lent.is_some() && !is_copied;
        let items = if let Some((Iteration { code, items }, check)) = lent {
            let list = self.unique("list");
            let _ = write!(
                out,
                "{{ {head} let {list} = {code}; let mut {iterator} = {list}{check}.lend(){}",
                if is_copied { ".copied()" } else { "" }
            );
            if numbered.is_some() {
                let _ = write!(
                    out,
                    ".zip(0_u32..).map(|(it, index)| (f64::from(index), it))"
                );
                out.push(';');
                [Type::Number].into_iter().chain(items).collect()
            } else {
                out.push(';');
                items
            }
        } else {
            let iteration = if is_text {
                let text = self.expression(&it.right);
                let code = if text.ty == Type::OptionalString {
                    let (text, name) = (text.operand(), quote(&self.describe(&it.right)));
                    format!("js::Characters::of(&{text}, {name})?")
                } else {
                    format!("js::Characters::new({})", text.string_owned())
                };
                Some(Iteration {
                    code,
                    items: vec![Type::String],
                })
            } else if let Some((object, variables)) = numbered {
                self.numbered_iteration(object, variables)
            } else {
                self.iteration(&it.right)
            };
            let Some(Iteration { code, items }) = iteration else {
                return;
            };
            let _ = write!(out, "{{ {head} let mut {iterator} = {code};");
            items
        };
        let analysis = &self.module.analysis;
        let item = if is_text {
            Some(Type::String)
        } else {
            match numbered {
                Some((_, LoopVariables::Item(_))) => Some(Type::Number),
                Some(_) => None,
                None => analysis.type_of_items(&it.right),
            }
        };
        self.jumps.push(Jump::Target {
            id,
            labels,
            is_loop: true,
            is_breakable: true,
            iterator: None,
            continue_block: false,
            is_broken: false,
            is_continued: false,
        });
        let mut code = self.uninitialized_head(&it.left);
        let pattern = if let ForStatementLeft::VariableDeclaration(declaration) = &it.left
            && let Some(declarator) = declaration.declarations.first()
        {
            match (&declarator.id, item) {
                (BindingPattern::ArrayPattern(pattern), None) => {
                    let mut names = Vec::new();
                    for (index, item) in items.iter().enumerate() {
                        let element = pattern
                            .elements
                            .get(index)
                            .and_then(|it| it.as_binding_pattern());
                        // Only elements of a list are lent, not their indexes.
                        let is_lent = is_lent && index == 1;
                        names.push(self.loop_item(element, *item, false, is_lent, &mut code));
                    }
                    format!("({})", names.join(", "))
                }
                (BindingPattern::ArrayPattern(pattern), Some(_)) => {
                    let entry = self.unique("entry");
                    let Type::Instance(ty) = items[0] else {
                        return;
                    };
                    let known = if is_lent { "known_ref" } else { "known" };
                    let _ = write!(code, "let {entry} = {entry}.{known}();");
                    for (index, element) in pattern.elements.iter().enumerate() {
                        if let Some(variable) = element.as_binding_pattern() {
                            let value = self.element_of(ty, &entry, index);
                            self.bind(variable, &value, &mut code);
                        }
                    }
                    entry
                }
                (id, item) => {
                    let is_defined = matches!(item, Some(Type::Number | Type::String));
                    self.loop_item(Some(id), items[0], is_defined, is_lent, &mut code)
                }
            }
        } else {
            "_".to_owned()
        };
        self.nested(&it.body, &mut code);
        let (is_broken, is_continued) = self.pop_target();
        let label = label(id, is_broken || is_continued);
        let _ = writeln!(
            out,
            "{label}while let Some({pattern}) = {iterator}.next() {{ {code} }} }}"
        );
    }

    /// Declares the variable that a loop gives an item, stored as `ty`, and returns its Rust name.
    /// `is_defined` is whether a Number or String can't be `undefined`, and `is_lent` whether the
    /// loop gets a reference to the item in its list.
    fn loop_item(
        &mut self,
        variable: Option<&BindingPattern<'a>>,
        ty: Type,
        is_defined: bool,
        is_lent: bool,
        out: &mut String,
    ) -> String {
        let Some(variable) = variable else {
            return "_".to_owned();
        };
        let value = self.unique("value");
        let bound = match ty {
            ty if is_lent => Ex {
                borrows: Some(Lender::Scope),
                ..lent(if is_defined { ty.defined() } else { ty }, value.clone())
            },
            Type::OptionalString if is_defined => {
                Ex::string(format!("{value}.known_string()")).pure()
            }
            ty if is_defined => returned(ty, value.clone()).pure().defined(),
            ty => returned(ty, value.clone()).pure(),
        };
        self.bind(variable, &bound, out);
        value
    }

    /// Lowers the body of a loop over a generator for something that calls it with each value.
    /// Returns the Rust pattern for that. `yielded` is the type of instances.
    pub(super) fn iteration_of_generator(
        &mut self,
        it: &ForOfStatement<'a>,
        yielded: Option<Type>,
        out: &mut String,
    ) -> String {
        let using = match &it.left {
            ForStatementLeft::VariableDeclaration(it) if it.kind.is_using() => {
                Some(it.kind.is_await_using())
            }
            _ => None,
        };
        let mut pattern = String::new();
        let mut body = |this: &mut Self, out: &mut String| {
            pattern = match (yielded, loop_variable(&it.left)) {
                (Some(ty), Some(id)) => this.yielded_item(it, id, ty, out),
                _ => match plain_elements(&it.left) {
                    Some(elements) if yielded.is_none() => {
                        let entry = this.unique("entry");
                        let mut code = String::new();
                        let names = this.for_elements(&it.left, &elements, &mut code);
                        let _ = write!(out, "let {names} = js::take_elements(&{entry})?; {code}");
                        entry
                    }
                    _ => this.for_left(&it.left, out),
                },
            };
            this.nested(&it.body, out);
        };
        match using {
            Some(is_async) => self.disposing(is_async, out, body),
            None => body(self, out),
        }
        pattern
    }

    /// The same for an instance that a generator yields, which a pattern can take apart.
    fn yielded_item(
        &mut self,
        it: &ForOfStatement<'a>,
        variable: &BindingPattern<'a>,
        ty: Type,
        out: &mut String,
    ) -> String {
        match (loop_elements(&it.left), ty) {
            (Some(taken), Type::Instance(ty)) => {
                let source = self.unique("source");
                self.take_elements(&taken, ty, &source, out);
                source
            }
            _ => self.loop_item(Some(variable), ty, false, false, out),
        }
    }

    fn switch(&mut self, it: &SwitchStatement<'a>, labels: Vec<String>, out: &mut String) {
        let id = self.id();
        let discriminant = self.expression(&it.discriminant);
        let name = self.unique("discriminant");
        let ty = discriminant.ty;
        let discriminant = if let Some(tag) = &discriminant.tag {
            let _ = write!(out, "{{ let {name} = {tag};");
            tag_as(ty, name)
        } else if let Some(unit) = &discriminant.unit {
            let _ = write!(out, "{{ let {name} = {};", unit.code);
            unit_as(ty, name, unit.or_empty)
        } else if self.is_lasting(&discriminant) {
            let _ = write!(out, "{{ let {name} = {};", discriminant.code);
            Ex {
                code: name,
                ..discriminant
            }
        } else {
            let _ = write!(out, "{{ let {name} = {};", discriminant.represented_as(ty));
            Ex {
                ty,
                kind: Kind::Variable(None),
                ..Ex::value(name)
            }
        };
        let chosen = self.chosen_text(it, &discriminant, out);
        let subject = Subject {
            discriminant,
            chosen,
        };
        for case in &it.cases {
            self.hoist_block(&case.consequent, out, None);
        }
        self.jumps.push(Jump::Target {
            id,
            labels,
            is_loop: false,
            is_breakable: true,
            iterator: None,
            continue_block: false,
            is_broken: false,
            is_continued: false,
        });
        let code = self
            .switch_without_fallthrough(it, &subject)
            .unwrap_or_else(|| self.switch_with_fallthrough(it, &subject));
        let is_broken = self.pop_target().0;
        let _ = if is_broken {
            writeln!(out, "'s{id}: {{ {code} }} }}")
        } else {
            writeln!(out, "{code} }}")
        };
    }

    /// Finds the case of a `switch` over many Strings, which then is an index in a variable.
    fn chosen_text(
        &mut self,
        it: &SwitchStatement<'a>,
        discriminant: &Ex,
        out: &mut String,
    ) -> Option<String> {
        let text = match discriminant.ty {
            _ if discriminant.tag.is_some() || discriminant.unit.is_some() => return None,
            Type::Any => format!("js::case_text({})", discriminant.by_ref()),
            Type::String => format!("{}.case_text()", discriminant.string_ref()),
            _ => return None,
        };
        let tests = it.cases.iter().enumerate();
        let tests = tests.filter_map(|(index, case)| Some((index, case.test.as_ref()?)));
        let mut arms = String::new();
        let mut seen = FxHashSet::default();
        for (index, test) in tests {
            let Expression::StringLiteral(text) = test else {
                return None;
            };
            let text = text.value.as_str().filter(|it| it.is_ascii())?;
            if seen.insert(text) {
                let text = text.as_bytes().escape_ascii();
                let _ = write!(arms, "Some(b\"{text}\") => {index}, ");
            }
        }
        if seen.len() < TEXTS {
            return None;
        }
        let name = self.unique("case");
        let none = it.cases.len();
        let _ = writeln!(
            out,
            "let {name}: usize = match {text}.as_deref() {{ {arms} _ => {none} }};"
        );
        Some(name)
    }

    /// Whether a `switch` starts at this case.
    fn case_test(&mut self, subject: &Subject, index: usize, test: &Expression<'a>) -> String {
        if let Some(chosen) = &subject.chosen {
            return format!("{chosen} == {index}");
        }
        let test = self.expression(test);
        self.binary_operator(
            oxc_syntax::operator::BinaryOperator::StrictEquality,
            &subject.discriminant,
            &test,
        )
        .code
    }

    /// `if … else if … else …`, when no case runs into the next and `default` is last.
    fn switch_without_fallthrough(
        &mut self,
        it: &SwitchStatement<'a>,
        subject: &Subject,
    ) -> Option<String> {
        let count = it.cases.len();
        for (index, case) in it.cases.iter().enumerate() {
            let is_last = index + 1 == count;
            if case.test.is_none() && !is_last {
                return None;
            }
            let ends = case.consequent.is_empty() && case.test.is_some()
                || is_last
                || matches!(
                    last_statement(&case.consequent),
                    Some(
                        Statement::BreakStatement(_)
                            | Statement::ReturnStatement(_)
                            | Statement::ThrowStatement(_)
                            | Statement::ContinueStatement(_)
                    )
                );
            if !ends {
                return None;
            }
        }
        // `case 1: case 2: default:` needs no tests, but they still run.
        let default_shares = it.cases.last().is_some_and(|case| case.test.is_none())
            && count > 1
            && it.cases[count - 2].consequent.is_empty();
        if default_shares {
            return None;
        }
        let mut code = String::new();
        let mut tests: Vec<String> = Vec::new();
        for (index, case) in it.cases.iter().enumerate() {
            if let Some(test) = &case.test {
                tests.push(self.case_test(subject, index, test));
            }
            if case.consequent.is_empty() && index + 1 < count {
                continue;
            }
            if !code.is_empty() {
                code.push_str(" else ");
            }
            if case.test.is_some() {
                let test = tests.join(" || ");
                tests.clear();
                let test = if super::is_block(&test) {
                    format!("({test})")
                } else {
                    test
                };
                let _ = write!(code, "if {test} ");
            }
            let mut statements = &case.consequent[..];
            if let Some((Statement::BreakStatement(last), rest)) = statements.split_last()
                && last.label.is_none()
            {
                statements = rest;
            }
            code.push_str("{ ");
            if let [Statement::BlockStatement(block)] = statements
                && let Some((Statement::BreakStatement(last), rest)) = block.body.split_last()
                && last.label.is_none()
                && !Self::has_using(&block.body)
            {
                self.hoist_block(&block.body, &mut code, None);
                self.statements(rest, &mut code);
            } else {
                self.statements(statements, &mut code);
            }
            code.push('}');
        }
        Some(code)
    }

    fn switch_with_fallthrough(&mut self, it: &SwitchStatement<'a>, subject: &Subject) -> String {
        let name = self.unique("case");
        let count = it.cases.len();
        let default = it
            .cases
            .iter()
            .position(|case| case.test.is_none())
            .unwrap_or(count);
        let mut code = format!("let {name} = ");
        for (index, case) in it.cases.iter().enumerate() {
            if let Some(test) = &case.test {
                let test = self.case_test(subject, index, test);
                let test = if super::is_block(&test) {
                    format!("({test})")
                } else {
                    test
                };
                let _ = write!(code, "if {test} {{ {index} }} else ");
            }
        }
        let _ = write!(code, "{{ {default} }};");
        for (index, case) in it.cases.iter().enumerate() {
            if case.consequent.is_empty() {
                continue;
            }
            let _ = write!(code, "if {name} <= {index} {{ ");
            self.statements(&case.consequent, &mut code);
            code.push_str("}\n");
        }
        code
    }

    fn try_statement(&mut self, it: &TryStatement<'a>, out: &mut String) {
        let Some(finalizer) = &it.finalizer else {
            self.try_catch(it, out);
            return;
        };
        let (completion, exits) = self.boundary(None, false, |this, out| {
            if it.handler.is_some() {
                this.try_catch(it, out);
            } else {
                this.block(&it.block, out);
            }
        });
        let name = self.unique("completion");
        let is_full = self.is_full(&exits);
        let _ = write!(out, "let {name} = {completion}; {{ ");
        self.block(finalizer, out);
        out.push_str("}\n");
        self.propagate(&name, &exits, is_full, None, out);
    }

    /// `try` and `catch`, without `finally`.
    fn try_catch(&mut self, it: &TryStatement<'a>, out: &mut String) {
        let Some(handler) = &it.handler else {
            return;
        };
        let (completion, exits) = self.boundary(None, false, |this, out| {
            this.block(&it.block, out);
        });
        let error = self.unique("error");
        let mut code = String::new();
        if let Some(param) = &handler.param {
            let bound = Ex::value(error.clone());
            self.bind(&param.pattern, &bound, &mut code);
        }
        self.block(&handler.body, &mut code);
        let is_full = self.is_full(&exits);
        self.propagate(&completion, &exits, is_full, Some((&error, &code)), out);
    }

    /// Whether a boundary's completion has to be a `StatementCompletion`.
    fn is_full(&self, exits: &Exits) -> bool {
        !exits.is_empty() || self.body.is_generator
    }

    /// Lowers `body` so that whatever leaves it is kept as a completion: the code of a
    /// `js::StatementCompletion`, or a `js::Completion<()>` if it can only throw and
    /// `is_full` isn't set.
    fn boundary(
        &mut self,
        iteration_of: Option<u32>,
        is_full: bool,
        body: impl FnOnce(&mut Self, &mut String),
    ) -> (String, Exits) {
        self.jumps.push(Jump::Boundary {
            exits: Exits::default(),
            iteration_of,
        });
        let mut code = String::new();
        body(self, &mut code);
        let exits = match self.jumps.pop() {
            Some(Jump::Boundary { exits, .. }) => exits,
            _ => Exits::default(),
        };
        let is_full = is_full || self.is_full(&exits);
        let code = if self.body.suspends() {
            let error = if is_full { "js::Abrupt" } else { "js::Throw" };
            format!("async {{ {code} Ok::<(), {error}>(()) }}.await")
        } else {
            let ty = if is_full {
                "js::StatementCompletion"
            } else {
                "js::Completion<()>"
            };
            format!("(|| -> {ty} {{ {code} Ok(()) }})()")
        };
        (code, exits)
    }

    /// Goes on with a completion a boundary kept: leaves the statement the way it says.
    /// `catch` is the variable and code of a `catch` clause.
    pub(super) fn propagate(
        &mut self,
        completion: &str,
        exits: &Exits,
        is_full: bool,
        catch: Option<(&str, &str)>,
        out: &mut String,
    ) {
        if !is_full {
            let _ = match catch {
                Some((error, code)) => writeln!(
                    out,
                    "if let Err(throw) = {completion} {{ let {error} = throw.into_value(); {code} }}"
                ),
                None => writeln!(out, "{completion}?;"),
            };
            return;
        }
        let _ = write!(out, "match {completion} {{ Ok(()) => {{}}");
        let _ = match catch {
            Some((error, code)) => {
                write!(out, "Err(js::Abrupt::Throw({error})) => {{ {code} }}")
            }
            None => write!(
                out,
                "Err(js::Abrupt::Throw(error)) => return Err(js::Throw::new(error).into()),"
            ),
        };
        if exits.returns || self.body.is_generator {
            out.push_str("Err(js::Abrupt::Return(result)) => { ");
            let result = Ex {
                kind: Kind::Variable(None),
                ..Ex::value("result")
            };
            // A boundary keeps a `js::Value`, or the function what it returns.
            let result = match self.body.returns {
                _ if self.body.is_joined && !self.is_in_boundary() => {
                    format!("{{ {} }}", self.joined_element(&result))
                }
                _ if self.keeps_result() && !self.is_in_boundary() => {
                    "returned.take().unwrap()".to_owned()
                }
                ty if !matches!(ty, Type::Any | Type::Instance(_)) && !self.is_in_boundary() => {
                    result.represented_as(self.body.returns)
                }
                _ => result.code,
            };
            self.leave(Leave::Return(&result), out);
            out.push('}');
        }
        for &id in &exits.breaks {
            let _ = write!(out, "Err(js::Abrupt::Break({id})) => {{ ");
            self.leave(Leave::Break(id), out);
            out.push('}');
        }
        for &id in &exits.continues {
            let _ = write!(out, "Err(js::Abrupt::Continue({id})) => {{ ");
            self.leave(Leave::Continue(id), out);
            out.push('}');
        }
        out.push_str("Err(_) => unreachable!(), }\n");
    }

    /// Whether the variable `returned` holds what the function returns while it leaves boundaries.
    pub(super) fn keeps_result(&self) -> bool {
        self.body.is_direct
            && !self.body.is_generator
            && !matches!(self.body.returns, Type::Any | Type::Unknown)
    }

    pub(super) fn is_in_boundary(&self) -> bool {
        self.jumps
            .iter()
            .any(|jump| matches!(jump, Jump::Boundary { .. }))
    }

    /// The statement a `break` or `continue` is for.
    fn jump_target(&self, label: Option<&str>, is_continue: bool) -> Option<u32> {
        self.jumps.iter().rev().find_map(|jump| match jump {
            Jump::Target {
                id,
                labels,
                is_loop,
                is_breakable,
                ..
            } => match label {
                Some(label) => labels.iter().any(|known| known == label),
                None if is_continue => *is_loop,
                None => *is_breakable,
            }
            .then_some(*id),
            Jump::Boundary { .. } => None,
        })
    }

    /// `break`, `continue` and `return`: closes the iterators of the loops it leaves, and
    /// goes there, or to the nearest boundary.
    fn leave(&mut self, how: Leave<'_>, out: &mut String) {
        let mut closes = String::new();
        let mut jump = None;
        for entry in self.jumps.iter_mut().rev() {
            match entry {
                Jump::Boundary {
                    exits,
                    iteration_of,
                } => {
                    jump = Some(match how {
                        Leave::Return(_) => {
                            exits.returns = true;
                            "return Err(js::Abrupt::Return({}));".to_owned()
                        }
                        Leave::Break(id) => {
                            if !exits.breaks.contains(&id) {
                                exits.breaks.push(id);
                            }
                            format!("return Err(js::Abrupt::Break({id}));")
                        }
                        Leave::Continue(id) if *iteration_of == Some(id) => {
                            "return Ok(());".to_owned()
                        }
                        Leave::Continue(id) => {
                            if !exits.continues.contains(&id) {
                                exits.continues.push(id);
                            }
                            format!("return Err(js::Abrupt::Continue({id}));")
                        }
                    });
                    break;
                }
                Jump::Target {
                    id,
                    iterator,
                    is_loop,
                    continue_block,
                    is_broken,
                    is_continued,
                    ..
                } => {
                    let close = iterator
                        .as_ref()
                        .map(|iterator| format!("{iterator}.close()?;"))
                        .unwrap_or_default();
                    match how {
                        Leave::Break(target) if target == *id => {
                            closes.push_str(&close);
                            *is_broken = true;
                            let label = if *is_loop { 'l' } else { 's' };
                            jump = Some(format!("break '{label}{id};"));
                            break;
                        }
                        Leave::Continue(target) if target == *id => {
                            *is_continued = true;
                            jump = Some(if *continue_block {
                                format!("break 'next{id};")
                            } else {
                                format!("continue 'l{id};")
                            });
                            break;
                        }
                        _ => closes.push_str(&close),
                    }
                }
            }
        }
        let jump = jump.unwrap_or_else(|| {
            if self.body.is_derived_constructor {
                "return js::derived_constructor_result({}, &this);".to_owned()
            } else {
                "return Ok({});".to_owned()
            }
        });
        let _ = match how {
            Leave::Return(value) if closes.is_empty() => {
                writeln!(out, "{}", jump.replace("{}", value))
            }
            Leave::Return(value) => {
                let result = self.temporary("result");
                writeln!(
                    out,
                    "{{ let {result} = {value}; {closes} {} }}",
                    jump.replace("{}", &result)
                )
            }
            _ => writeln!(out, "{closes} {jump}"),
        };
    }
}

pub(super) fn label(id: u32, is_used: bool) -> String {
    if is_used {
        format!("'l{id}: ")
    } else {
        String::new()
    }
}

/// The statement a list ends with, looking into a block that is all there is.
fn last_statement<'s, 'a>(statements: &'s [Statement<'a>]) -> Option<&'s Statement<'a>> {
    match statements {
        [Statement::BlockStatement(block)] => block.body.last(),
        statements => statements.last(),
    }
}

/// The one or two elements of the pattern that a loop declares, if it only names them. Nothing can
/// tell then if they are taken at once.
fn plain_elements<'e, 'a>(
    left: &'e ForStatementLeft<'a>,
) -> Option<Vec<Option<&'e BindingPattern<'a>>>> {
    let ForStatementLeft::VariableDeclaration(declaration) = left else {
        return None;
    };
    let BindingPattern::ArrayPattern(pattern) = &declaration.declarations.first()?.id else {
        return None;
    };
    let is_plain = pattern.rest.is_none()
        && (1..=2).contains(&pattern.elements.len())
        && pattern.elements.iter().all(|it| {
            it.as_binding_pattern()
                .is_none_or(|it| matches!(it, BindingPattern::BindingIdentifier(_)))
        });
    let elements = pattern.elements.iter().map(|it| it.as_binding_pattern());
    is_plain.then(|| elements.collect())
}

/// The variable that a loop declares.
fn loop_variable<'e, 'a>(left: &'e ForStatementLeft<'a>) -> Option<&'e BindingPattern<'a>> {
    match left {
        ForStatementLeft::VariableDeclaration(it) => Some(&it.declarations.first()?.id),
        _ => None,
    }
}
