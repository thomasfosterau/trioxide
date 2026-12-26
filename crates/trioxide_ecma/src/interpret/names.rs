//! What statements declare (`VarDeclaredNames`, `LexicallyScopedDeclarations` and so on).

use oxc_ast::ast::{
    BindingPattern, Declaration, ForStatementInit, ForStatementLeft, Function, Statement,
    VariableDeclaration, VariableDeclarationKind,
};

use super::code::VariableKind;

/// Calls `found` for each name that a pattern binds.
pub(super) fn bound<'a>(pattern: &BindingPattern<'a>, found: &mut impl FnMut(&'a str)) {
    match pattern {
        BindingPattern::BindingIdentifier(id) => found(id.name.as_str()),
        BindingPattern::ObjectPattern(object) => {
            for property in &object.properties {
                bound(&property.value, found);
            }
            if let Some(rest) = &object.rest {
                bound(&rest.argument, found);
            }
        }
        BindingPattern::ArrayPattern(array) => {
            for element in array
                .elements
                .iter()
                .filter_map(|it| it.as_binding_pattern())
            {
                bound(element, found);
            }
            if let Some(rest) = &array.rest {
                bound(&rest.argument, found);
            }
        }
        BindingPattern::AssignmentPattern(assignment) => bound(&assignment.left, found),
    }
}

/// The names of a list, each once.
#[derive(Debug, Default)]
pub(super) struct Names<'a>(pub(super) Vec<&'a str>);

impl<'a> Names<'a> {
    pub(super) fn add(&mut self, name: &'a str) {
        if !self.0.contains(&name) {
            self.0.push(name);
        }
    }

    pub(super) fn contains(&self, name: &str) -> bool {
        self.0.contains(&name)
    }
}

/// What the body of a function or script declares outside of its lexical scope.
#[derive(Debug, Default)]
pub(super) struct Variables<'a, 'p> {
    pub(super) names: Names<'a>,
    /// The functions at its top. The last one with a name counts.
    pub(super) functions: Vec<&'p Function<'a>>,
    /// The names of functions in blocks, and where those are, in sloppy code. They are variables
    /// too (ECMA-262 §B.3.2), unless that would be an error if they were declared with `var`.
    pub(super) block_functions: Vec<(&'a str, u32)>,
}

/// A name that a scope declares with `let` and the like.
pub(super) type Lexical<'a> = (&'a str, VariableKind);

/// What a list of statements declares in its own scope. Functions count in a block, but not at
/// the top of a function or script.
pub(super) fn lexical<'a>(statements: &[Statement<'a>], in_block: bool) -> Vec<Lexical<'a>> {
    let mut found = Vec::new();
    for statement in statements {
        lexical_of(statement, in_block, &mut found);
    }
    found
}

fn lexical_of<'a>(statement: &Statement<'a>, in_block: bool, found: &mut Vec<Lexical<'a>>) {
    match statement {
        Statement::VariableDeclaration(declaration) => variables_of(declaration, found),
        Statement::ClassDeclaration(class) => {
            if let Some(id) = &class.id {
                found.push((id.name.as_str(), VariableKind::Let));
            }
        }
        Statement::FunctionDeclaration(function) if in_block => {
            if let Some(id) = &function.id {
                let entry = (id.name.as_str(), VariableKind::Let);
                if !found.contains(&entry) {
                    found.push(entry);
                }
            }
        }
        Statement::LabeledStatement(labeled) if in_block => {
            lexical_of(&labeled.body, in_block, found);
        }
        _ => {}
    }
}

/// What a declaration with `let`, `const` or `using` declares.
pub(super) fn variables_of<'a>(
    declaration: &VariableDeclaration<'a>,
    found: &mut Vec<Lexical<'a>>,
) {
    let kind = match declaration.kind {
        VariableDeclarationKind::Var => return,
        VariableDeclarationKind::Let => VariableKind::Let,
        _ => VariableKind::Const,
    };
    for declarator in &declaration.declarations {
        bound(&declarator.id, &mut |name| found.push((name, kind)));
    }
}

/// Finds the variables of a body. `parameters` can't be replaced by functions in blocks.
pub(super) fn variables<'a, 'p>(
    statements: &'p [Statement<'a>],
    is_strict: bool,
    parameters: &Names<'a>,
) -> Variables<'a, 'p> {
    let mut finder = Finder {
        found: Variables::default(),
        around: vec![lexical(statements, false)],
        is_strict,
        parameters,
    };
    for statement in statements {
        finder.top(statement);
    }
    finder.found
}

struct Finder<'a, 'p, 'n> {
    found: Variables<'a, 'p>,
    /// What the scopes around a statement declare.
    around: Vec<Vec<Lexical<'a>>>,
    is_strict: bool,
    parameters: &'n Names<'a>,
}

impl<'a, 'p> Finder<'a, 'p, '_> {
    fn top(&mut self, statement: &'p Statement<'a>) {
        match statement {
            Statement::FunctionDeclaration(function) => {
                if let Some(id) = &function.id {
                    self.found.names.add(id.name.as_str());
                    self.found.functions.push(function);
                }
            }
            Statement::LabeledStatement(labeled) => self.top(&labeled.body),
            statement => self.statement(statement),
        }
    }

    fn declaration(&mut self, declaration: &VariableDeclaration<'a>) {
        if declaration.kind == VariableDeclarationKind::Var {
            for declarator in &declaration.declarations {
                bound(&declarator.id, &mut |name| self.found.names.add(name));
            }
        }
    }

    fn within(&mut self, scope: Vec<Lexical<'a>>, visit: impl FnOnce(&mut Self)) {
        self.around.push(scope);
        visit(self);
        self.around.pop();
    }

    fn block(&mut self, statements: &'p [Statement<'a>]) {
        self.within(lexical(statements, true), |finder| {
            for statement in statements {
                finder.statement(statement);
            }
        });
    }

    /// The body of a statement: a function there is in a block of its own.
    fn body(&mut self, statement: &'p Statement<'a>) {
        let mut declared = Vec::new();
        lexical_of(statement, true, &mut declared);
        self.within(declared, |finder| finder.statement(statement));
    }

    fn statement(&mut self, statement: &'p Statement<'a>) {
        match statement {
            Statement::FunctionDeclaration(function) => self.block_function(function),
            Statement::VariableDeclaration(declaration) => self.declaration(declaration),
            Statement::BlockStatement(block) => self.block(&block.body),
            Statement::IfStatement(it) => {
                self.body(&it.consequent);
                if let Some(alternate) = &it.alternate {
                    self.body(alternate);
                }
            }
            Statement::DoWhileStatement(it) => self.body(&it.body),
            Statement::WhileStatement(it) => self.body(&it.body),
            Statement::WithStatement(it) => self.body(&it.body),
            Statement::LabeledStatement(it) => self.statement(&it.body),
            Statement::ForStatement(it) => {
                let mut declared = Vec::new();
                if let Some(ForStatementInit::VariableDeclaration(declaration)) = &it.init {
                    self.declaration(declaration);
                    variables_of(declaration, &mut declared);
                }
                self.within(declared, |finder| finder.body(&it.body));
            }
            Statement::ForInStatement(it) => self.loop_over(&it.left, &it.body),
            Statement::ForOfStatement(it) => self.loop_over(&it.left, &it.body),
            Statement::SwitchStatement(it) => {
                let mut declared = Vec::new();
                for case in &it.cases {
                    for statement in &case.consequent {
                        lexical_of(statement, true, &mut declared);
                    }
                }
                self.within(declared, |finder| {
                    for statement in it.cases.iter().flat_map(|case| &case.consequent) {
                        finder.statement(statement);
                    }
                });
            }
            Statement::TryStatement(it) => {
                self.block(&it.block.body);
                if let Some(handler) = &it.handler {
                    let mut declared = Vec::new();
                    // A `var` can have the name of a plain parameter.
                    if let Some(parameter) = &handler.param
                        && !matches!(parameter.pattern, BindingPattern::BindingIdentifier(_))
                    {
                        bound(&parameter.pattern, &mut |name| {
                            declared.push((name, VariableKind::Let));
                        });
                    }
                    self.within(declared, |finder| finder.block(&handler.body.body));
                }
                if let Some(finalizer) = &it.finalizer {
                    self.block(&finalizer.body);
                }
            }
            _ => {}
        }
    }

    fn loop_over(&mut self, left: &ForStatementLeft<'a>, body: &'p Statement<'a>) {
        let mut declared = Vec::new();
        if let ForStatementLeft::VariableDeclaration(declaration) = left {
            self.declaration(declaration);
            variables_of(declaration, &mut declared);
        }
        self.within(declared, |finder| finder.body(body));
    }

    fn block_function(&mut self, function: &'p Function<'a>) {
        let Some(id) = &function.id else { return };
        let name = id.name.as_str();
        // The innermost scope is the one that declares the function.
        let (_, around) = self.around.split_last().expect("the body has a scope");
        let is_shadowed = around.iter().flatten().any(|(own, _)| *own == name);
        if self.is_strict
            || function.r#async
            || function.generator
            || is_shadowed
            || self.parameters.contains(name)
        {
            return;
        }
        self.found.block_functions.push((name, function.span.start));
    }
}

/// The function that a statement declares, behind any labels.
pub(super) fn function_of<'a, 'p>(statement: &'p Statement<'a>) -> Option<&'p Function<'a>> {
    match statement {
        Statement::LabeledStatement(labeled) => function_of(&labeled.body),
        statement => match statement.as_declaration() {
            Some(Declaration::FunctionDeclaration(function)) => Some(function),
            _ => None,
        },
    }
}
