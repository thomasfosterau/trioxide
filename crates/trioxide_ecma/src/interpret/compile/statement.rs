//! Statements.

use oxc_ast::ast::{
    BindingPattern, BlockStatement, DoWhileStatement, Expression, ForInStatement, ForOfStatement,
    ForStatement, ForStatementInit, ForStatementLeft, Function, LabelIdentifier, Statement,
    SwitchStatement, TryStatement, VariableDeclaration, VariableDeclarationKind, WhileStatement,
    WithStatement,
};

use super::{
    super::{
        code::{HandlerKind, Layout, LayoutKind, Op, VariableKind},
        names::{self, Lexical},
    },
    Compiler, Exits, Found, Jumps,
    pattern::Bind,
};

/// What the resources of a scope need when it ends.
#[derive(Clone, Copy)]
struct Resources {
    is_async: bool,
}

impl<'a> Compiler<'a, '_> {
    /// The statements of a function or script, whose declarations are in place.
    pub(super) fn body(&mut self, statements: &[Statement<'a>]) {
        let resources = self.start_resources(statements);
        self.statements(statements);
        self.end_resources(resources);
    }

    fn statements(&mut self, statements: &[Statement<'a>]) {
        for statement in statements {
            self.statement(statement);
        }
    }

    fn start_resources(&mut self, statements: &[Statement<'a>]) -> Option<Resources> {
        let mut resources = None;
        for statement in statements {
            if let Statement::VariableDeclaration(it) = statement {
                match it.kind {
                    VariableDeclarationKind::Using if resources.is_none() => {
                        resources = Some(Resources { is_async: false });
                    }
                    VariableDeclarationKind::AwaitUsing => {
                        resources = Some(Resources { is_async: true });
                    }
                    _ => {}
                }
            }
        }
        if let Some(resources) = resources {
            self.keep_resources(resources);
        }
        resources
    }

    fn keep_resources(&mut self, resources: Resources) {
        self.emit(Op::StartDisposables);
        self.push_handler(if resources.is_async {
            HandlerKind::AsyncDisposables
        } else {
            HandlerKind::Disposables
        });
    }

    fn end_resources(&mut self, resources: Option<Resources>) {
        if let Some(Resources { is_async }) = resources {
            self.pop_handler();
            self.emit(Op::Dispose { is_async });
        }
    }

    /// Statements in a scope of their own.
    fn block(&mut self, statements: &[Statement<'a>]) {
        let lexical = names::lexical(statements, true);
        if !lexical.is_empty() {
            self.push_lexical(&lexical);
            self.hoist(statements);
        }
        self.body(statements);
        if !lexical.is_empty() {
            self.pop_scope();
        }
    }

    /// Creates the functions that are declared in a block.
    fn hoist(&mut self, statements: &[Statement<'a>]) {
        for function in statements.iter().filter_map(names::function_of) {
            self.hoist_function(function);
        }
    }

    fn hoist_function(&mut self, function: &Function<'a>) {
        if let Some(id) = &function.id {
            let name = id.name.as_str();
            let code = self.plain_function(function, &name.into());
            self.emit(Op::Function(code));
            self.initialize(name);
        }
    }

    /// Has the value of the script be `undefined`, unless a part of the next statement has one.
    fn reset_completion(&mut self) {
        if self.has_completion {
            self.emit(Op::Undefined);
            self.emit(Op::SetCompletion);
        }
    }

    pub(super) fn statement(&mut self, statement: &Statement<'a>) {
        self.labeled(statement, Vec::new());
    }

    fn labeled(&mut self, statement: &Statement<'a>, mut labels: Vec<&'a str>) {
        match statement {
            Statement::LabeledStatement(it) => {
                labels.push(it.label.name.as_str());
                self.labeled(&it.body, labels);
            }
            Statement::DoWhileStatement(it) => self.do_while(it, labels),
            Statement::WhileStatement(it) => self.while_loop(it, labels),
            Statement::ForStatement(it) => self.for_loop(it, labels),
            Statement::ForInStatement(it) => self.for_in(it, labels),
            Statement::ForOfStatement(it) => self.for_of(it, labels),
            Statement::SwitchStatement(it) => self.switch(it, labels),
            statement if !labels.is_empty() => {
                self.start_jumps(labels, false);
                self.statement(statement);
                self.end_jumps();
            }
            Statement::BlockStatement(it) => self.block(&it.body),
            Statement::EmptyStatement(_) | Statement::DebuggerStatement(_) => {}
            Statement::ExpressionStatement(it) => {
                if self.has_completion {
                    self.expression(&it.expression);
                    self.emit(Op::SetCompletion);
                } else {
                    self.effect(&it.expression);
                }
            }
            Statement::IfStatement(it) => {
                self.expression(&it.test);
                let otherwise = self.emit_jump(Op::JumpIfFalse);
                self.reset_completion();
                self.nested(&it.consequent);
                let end = self.emit_jump(Op::Jump);
                self.land(otherwise);
                self.reset_completion();
                if let Some(alternate) = &it.alternate {
                    self.nested(alternate);
                }
                self.land(end);
            }
            Statement::BreakStatement(it) => self.jump(it.label.as_ref(), false),
            Statement::ContinueStatement(it) => self.jump(it.label.as_ref(), true),
            Statement::ReturnStatement(it) => {
                match &it.argument {
                    Some(argument) => self.expression(argument),
                    None => self.emit(Op::Undefined),
                }
                if self.is_async && self.is_generator && it.argument.is_some() {
                    self.emit(Op::Await);
                }
                self.emit(Op::Return);
            }
            Statement::ThrowStatement(it) => {
                self.expression(&it.argument);
                self.emit(Op::Throw);
            }
            Statement::TryStatement(it) => self.try_statement(it),
            Statement::WithStatement(it) => self.with(it),
            Statement::VariableDeclaration(it) => self.declaration(it),
            Statement::FunctionDeclaration(it) => self.block_function(it),
            Statement::ClassDeclaration(it) => {
                let name = it.id.as_ref().map(|id| id.name.as_str());
                let name = name.unwrap_or_default();
                self.class(it, Some(&name.into()));
                self.initialize(name);
            }
            _ => self.unexpected(),
        }
    }

    /// The body of another statement. A function there is in a block of its own.
    fn nested(&mut self, statement: &Statement<'a>) {
        if names::function_of(statement).is_some() {
            self.block(std::slice::from_ref(statement));
        } else {
            self.statement(statement);
        }
    }

    /// A function in a block, whose name is a variable too.
    fn block_function(&mut self, function: &Function<'a>) {
        if !self.block_functions.contains(&function.span.start) {
            return;
        }
        let Some(id) = &function.id else { return };
        let name = id.name.as_str();
        self.load(name);
        if self.declares_dynamically() {
            let name = self.name(name);
            self.emit(Op::PutVariable(name));
        } else if let Found::Slot(place, _) = self.find_below(name, self.around_body) {
            self.emit(Op::SetSlot(place));
            self.emit(Op::Pop);
        }
    }

    fn declaration(&mut self, declaration: &VariableDeclaration<'a>) {
        let how = if declaration.kind == VariableDeclarationKind::Var {
            Bind::Assign
        } else {
            Bind::Initialize
        };
        for declarator in &declaration.declarations {
            let Some(init) = &declarator.init else {
                if how == Bind::Initialize
                    && let BindingPattern::BindingIdentifier(id) = &declarator.id
                {
                    self.emit(Op::Undefined);
                    self.initialize(id.name.as_str());
                }
                continue;
            };
            let name = match &declarator.id {
                BindingPattern::BindingIdentifier(id) => Some(id.name.as_str().into()),
                _ => None,
            };
            let kind = declaration.kind;
            self.bind_element(&declarator.id, how, None, |compiler| {
                match &name {
                    Some(name) => compiler.named(init, name),
                    None => compiler.expression(init),
                }
                match kind {
                    VariableDeclarationKind::Using => compiler.emit(Op::Using { is_async: false }),
                    VariableDeclarationKind::AwaitUsing => {
                        compiler.emit(Op::Using { is_async: true });
                    }
                    _ => {}
                }
            });
        }
    }

    /// Starts a statement that `break` ends.
    fn start_jumps(&mut self, labels: Vec<&'a str>, is_breakable: bool) {
        self.push_handler(HandlerKind::Mark);
        self.jumps.push(Jumps {
            labels,
            is_breakable,
            breaks: Exits {
                handler: self.handlers,
                ops: Vec::new(),
            },
            continues: None,
        });
    }

    fn end_jumps(&mut self) {
        let jumps = self.jumps.pop().expect("started before");
        self.land_all(jumps.breaks.ops);
        self.pop_handler();
    }

    /// Starts the part of a loop that `continue` ends.
    fn start_iteration(&mut self, kind: HandlerKind) {
        self.push_handler(kind);
        let handler = self.handlers;
        let jumps = self.jumps.last_mut().expect("in a loop");
        jumps.continues = Some(Exits {
            handler,
            ops: Vec::new(),
        });
    }

    fn end_iteration(&mut self) {
        let jumps = self.jumps.last_mut().expect("in a loop");
        let exits = jumps.continues.take().expect("started before");
        self.land_all(exits.ops);
        self.pop_handler();
    }

    fn jump(&mut self, label: Option<&LabelIdentifier<'a>>, is_continue: bool) {
        let label = label.map(|it| it.name.as_str());
        let found = self.jumps.iter().rposition(|it| match label {
            Some(label) => it.labels.contains(&label),
            None if is_continue => it.continues.is_some(),
            None => it.is_breakable,
        });
        let Some(found) = found else {
            return self.unexpected();
        };
        let jumps = &self.jumps[found];
        let exits = if is_continue {
            jumps.continues.as_ref()
        } else {
            Some(&jumps.breaks)
        };
        let Some(handler) = exits.map(|it| it.handler) else {
            return self.unexpected();
        };
        let jump = self.emit_jump(|target| Op::Leave(handler, target));
        let jumps = &mut self.jumps[found];
        let exits = if is_continue {
            jumps.continues.as_mut()
        } else {
            Some(&mut jumps.breaks)
        };
        if let Some(exits) = exits {
            exits.ops.push(jump);
        }
    }

    fn loop_body(&mut self, body: &Statement<'a>) {
        self.start_iteration(HandlerKind::Mark);
        self.nested(body);
        self.end_iteration();
    }

    fn do_while(&mut self, it: &DoWhileStatement<'a>, labels: Vec<&'a str>) {
        self.reset_completion();
        self.start_jumps(labels, true);
        let start = self.here();
        self.loop_body(&it.body);
        self.expression(&it.test);
        self.emit(Op::JumpIfTrue(start));
        self.end_jumps();
    }

    fn while_loop(&mut self, it: &WhileStatement<'a>, labels: Vec<&'a str>) {
        self.reset_completion();
        self.start_jumps(labels, true);
        let start = self.here();
        self.expression(&it.test);
        let end = self.emit_jump(Op::JumpIfFalse);
        self.loop_body(&it.body);
        self.emit(Op::Jump(start));
        self.land(end);
        self.end_jumps();
    }

    fn for_loop(&mut self, it: &ForStatement<'a>, labels: Vec<&'a str>) {
        self.reset_completion();
        let mut lexical = Vec::new();
        let mut resources = None;
        let before = self.ops.len();
        match &it.init {
            Some(ForStatementInit::VariableDeclaration(declaration)) => {
                names::variables_of(declaration, &mut lexical);
                if !lexical.is_empty() {
                    self.push_lexical(&lexical);
                }
                resources = self.resources_of(declaration);
                self.declaration(declaration);
            }
            Some(init) => {
                self.effect(init.to_expression());
            }
            None => {}
        }
        let is_copied = lexical.iter().any(|(_, kind)| *kind == VariableKind::Let);
        if is_copied {
            self.emit(Op::CopyScope);
        }
        self.start_jumps(labels, true);
        let start = self.here();
        let end = it.test.as_ref().map(|test| {
            self.expression(test);
            self.emit_jump(Op::JumpIfFalse)
        });
        self.loop_body(&it.body);
        if is_copied {
            self.emit(Op::CopyScope);
        }
        if let Some(update) = &it.update {
            self.effect(update);
        }
        self.emit(Op::Jump(start));
        if is_copied && !self.ops[before..].iter().any(Op::can_capture) {
            self.keep_scope(before);
        }
        if let Some(end) = end {
            self.land(end);
        }
        self.end_jumps();
        self.end_resources(resources);
        if !lexical.is_empty() {
            self.pop_scope();
        }
    }

    /// Has the iterations of a loop, which starts at this instruction, share their variables, as
    /// nothing could tell.
    fn keep_scope(&mut self, start: usize) {
        for index in start..self.ops.len() {
            if matches!(self.ops[index], Op::CopyScope) {
                #[expect(clippy::cast_possible_truncation, reason = "as for other jumps")]
                let next = index as super::Target + 1;
                self.ops[index] = Op::Jump(next);
            }
        }
    }

    fn resources_of(&mut self, declaration: &VariableDeclaration<'a>) -> Option<Resources> {
        let resources = match declaration.kind {
            VariableDeclarationKind::Using => Resources { is_async: false },
            VariableDeclarationKind::AwaitUsing => Resources { is_async: true },
            _ => return None,
        };
        self.keep_resources(resources);
        Some(resources)
    }

    /// Pushes what a loop goes through. What the loop declares has no value there.
    fn loop_head(
        &mut self,
        left: &ForStatementLeft<'a>,
        right: &Expression<'a>,
    ) -> Vec<Lexical<'a>> {
        let mut lexical = Vec::new();
        if let ForStatementLeft::VariableDeclaration(declaration) = left {
            names::variables_of(declaration, &mut lexical);
            // `for (var x = 1 in y)`.
            if declaration.kind == VariableDeclarationKind::Var {
                self.declaration(declaration);
            }
        }
        if lexical.is_empty() {
            self.expression(right);
        } else {
            self.push_lexical(&lexical);
            self.expression(right);
            self.pop_scope();
        }
        lexical
    }

    /// Gives what a loop declares or assigns the top value, and runs its body.
    fn loop_step(
        &mut self,
        left: &ForStatementLeft<'a>,
        lexical: &[Lexical<'a>],
        body: &Statement<'a>,
    ) {
        if !lexical.is_empty() {
            self.push_lexical(lexical);
        }
        let mut resources = None;
        match left {
            ForStatementLeft::VariableDeclaration(declaration) => {
                let how = if declaration.kind == VariableDeclarationKind::Var {
                    Bind::Assign
                } else {
                    Bind::Initialize
                };
                resources = self.resources_of(declaration);
                let pattern = &declaration.declarations[0].id;
                self.bind_element(pattern, how, None, |compiler| {
                    if let Some(Resources { is_async }) = resources {
                        compiler.emit(Op::Using { is_async });
                    }
                });
            }
            left => self.assign(left.to_assignment_target()),
        }
        self.nested(body);
        self.end_resources(resources);
        if !lexical.is_empty() {
            self.pop_scope();
        }
    }

    fn for_in(&mut self, it: &ForInStatement<'a>, labels: Vec<&'a str>) {
        self.reset_completion();
        let lexical = self.loop_head(&it.left, &it.right);
        self.emit(Op::Enumerate);
        self.start_jumps(labels, true);
        let start = self.here();
        let end = self.emit_jump(Op::NextKeyOr);
        self.start_iteration(HandlerKind::Step);
        self.loop_step(&it.left, &lexical, &it.body);
        self.end_iteration();
        self.emit(Op::Jump(start));
        self.land(end);
        self.end_jumps();
        self.emit(Op::PopEnumerator);
    }

    fn for_of(&mut self, it: &ForOfStatement<'a>, labels: Vec<&'a str>) {
        self.reset_completion();
        self.start_jumps(labels, true);
        let lexical = self.loop_head(&it.left, &it.right);
        let source = self.text_of(&it.right);
        if it.r#await {
            self.emit(Op::IterateAsync(source));
            let start = self.here();
            self.emit(Op::StartNext);
            self.emit(Op::Await);
            let end = self.emit_jump(Op::CompleteNext);
            self.push_handler(HandlerKind::AsyncIterator);
            self.start_iteration(HandlerKind::Step);
            self.loop_step(&it.left, &lexical, &it.body);
            self.end_iteration();
            self.pop_handler();
            self.emit(Op::Jump(start));
            self.land(end);
        } else {
            self.emit(Op::Iterate(source));
            self.push_handler(HandlerKind::Iterator);
            let start = self.here();
            let end = self.emit_jump(Op::NextOr);
            self.start_iteration(HandlerKind::Step);
            self.loop_step(&it.left, &lexical, &it.body);
            self.end_iteration();
            self.emit(Op::Jump(start));
            self.land(end);
            self.pop_handler();
        }
        // It is done.
        self.emit(Op::CloseIterator);
        self.end_jumps();
    }

    fn switch(&mut self, it: &SwitchStatement<'a>, labels: Vec<&'a str>) {
        self.expression(&it.discriminant);
        self.reset_completion();
        let mut lexical = Vec::new();
        for case in &it.cases {
            lexical.extend(names::lexical(&case.consequent, true));
        }
        // The value stays on the stack until the end.
        self.start_jumps(labels, true);
        if !lexical.is_empty() {
            self.push_lexical(&lexical);
            for case in &it.cases {
                self.hoist(&case.consequent);
            }
        }
        let mut entries = Vec::new();
        for case in &it.cases {
            entries.push(case.test.as_ref().map(|test| {
                self.emit(Op::Dup);
                self.expression(test);
                self.emit(Op::Binary(super::super::code::BinaryOp::StrictlyEqual));
                self.emit_jump(Op::JumpIfTrue)
            }));
        }
        let default = self.emit_jump(Op::Jump);
        let mut has_default = false;
        for (case, entry) in it.cases.iter().zip(entries) {
            if let Some(entry) = entry {
                self.land(entry);
            } else {
                self.land(default);
                has_default = true;
            }
            for statement in &case.consequent {
                self.statement(statement);
            }
        }
        if !has_default {
            self.land(default);
        }
        if !lexical.is_empty() {
            self.pop_scope();
        }
        self.end_jumps();
        self.emit(Op::Pop);
    }

    fn with(&mut self, it: &WithStatement<'a>) {
        self.expression(&it.object);
        let layout = self.layout(Layout::new(LayoutKind::With));
        self.emit(Op::PushWith(layout));
        self.reset_completion();
        self.nested(&it.body);
        self.pop_scope();
    }

    fn try_statement(&mut self, it: &TryStatement<'a>) {
        self.reset_completion();
        let finally = it
            .finalizer
            .as_ref()
            .map(|_| self.push_handler(HandlerKind::Finally));
        match &it.handler {
            Some(handler) => {
                let catch = self.push_handler(HandlerKind::Catch);
                self.block(&it.block.body);
                self.pop_handler();
                let end = self.emit_jump(Op::Jump);
                self.land(catch);
                if let Some(parameter) = &handler.param {
                    let mut lexical = Vec::new();
                    let kind = match parameter.pattern {
                        BindingPattern::BindingIdentifier(_) => VariableKind::Catch,
                        _ => VariableKind::Let,
                    };
                    names::bound(&parameter.pattern, &mut |name| lexical.push((name, kind)));
                    self.push_lexical(&lexical);
                    self.bind(&parameter.pattern, Bind::Initialize);
                    self.catch_body(&handler.body);
                    self.pop_scope();
                } else {
                    self.emit(Op::Pop);
                    self.catch_body(&handler.body);
                }
                self.land(end);
            }
            None => self.block(&it.block.body),
        }
        if let (Some(finally), Some(finalizer)) = (finally, &it.finalizer) {
            self.pop_handler();
            self.emit(Op::Finally);
            self.land(finally);
            self.block(&finalizer.body);
            self.emit(Op::EndFinally);
        }
    }

    fn catch_body(&mut self, body: &BlockStatement<'a>) {
        self.reset_completion();
        self.block(&body.body);
    }
}
