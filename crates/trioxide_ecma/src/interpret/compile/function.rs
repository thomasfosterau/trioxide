//! Functions.

use oxc_ast::ast::{
    ArrowFunctionBody, ArrowFunctionExpression, BindingPattern, Expression, FormalParameters,
    Function, FunctionBody, Statement,
};
use oxc_span::Span;

use super::{
    super::{
        code::{Code, Compiled, FunctionScope, Layout, LayoutKind, Op, VariableKind, index},
        names::{self, Names, Variables},
    },
    Compiler, FUNCTION, NEW_TARGET, THIS,
    pattern::Bind,
    positions,
};
use crate::{FunctionKind, PropertyKey};

/// What has to be in the text of a function that can use `eval` directly.
const EVAL: &str = "eval";

/// What a function's syntax says about it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Shape {
    pub(super) kind: FunctionKind,
    pub(super) is_arrow: bool,
    pub(super) is_async: bool,
    pub(super) is_generator: bool,
    pub(super) scope: FunctionScope,
    /// All of its source text.
    pub(super) span: Span,
}

impl<'a> Compiler<'a, '_> {
    fn add(&mut self, code: Code) -> u32 {
        self.functions.push(Compiled::new(code));
        #[expect(clippy::cast_possible_truncation, reason = "code has fewer functions")]
        let index = self.functions.len() as u32 - 1;
        index
    }

    pub(super) fn arrow(&mut self, it: &ArrowFunctionExpression<'a>, name: &PropertyKey) -> u32 {
        let shape = Shape {
            kind: if it.r#async {
                FunctionKind::Async
            } else {
                FunctionKind::Method
            },
            is_arrow: true,
            is_async: it.r#async,
            is_generator: false,
            scope: FunctionScope::default(),
            span: it.span,
        };
        let code = match &it.body {
            ArrowFunctionBody::FunctionBody(body) => {
                self.code(shape, name, &it.params, Body::Statements(body))
            }
            body => self.code(
                shape,
                name,
                &it.params,
                Body::Expression(body.to_expression()),
            ),
        };
        self.add(code)
    }

    /// The code of a `function`, declared or not.
    pub(super) fn function_code(
        &mut self,
        it: &Function<'a>,
        name: &PropertyKey,
        span: Span,
    ) -> Code {
        let shape = Shape {
            kind: match (it.r#async, it.generator) {
                (false, false) if self.is_sloppy(it) => FunctionKind::Sloppy,
                (false, false) => FunctionKind::Normal,
                (true, false) => FunctionKind::Async,
                (false, true) => FunctionKind::Generator,
                (true, true) => FunctionKind::AsyncGenerator,
            },
            is_arrow: false,
            is_async: it.r#async,
            is_generator: it.generator,
            scope: FunctionScope {
                has_target: true,
                ..FunctionScope::default()
            },
            span,
        };
        self.code(shape, name, &it.params, Body::of(it))
    }

    fn is_sloppy(&self, it: &Function<'a>) -> bool {
        let directives = it.body.as_ref().map(|it| &it.directives[..]);
        !self.is_strict
            && directives.is_none_or(|it| it.iter().all(|it| it.directive != "use strict"))
    }

    pub(super) fn plain_function(&mut self, it: &Function<'a>, name: &PropertyKey) -> u32 {
        let code = self.function_code(it, name, it.span);
        self.add(code)
    }

    pub(super) fn function_expression(&mut self, it: &Function<'a>, name: &PropertyKey) {
        let Some(id) = &it.id else {
            let function = self.plain_function(it, name);
            self.emit(Op::Function(function));
            return;
        };
        let name = id.name.as_str();
        let layout = Layout::new(LayoutKind::Slots);
        layout.declare(name, VariableKind::FunctionName);
        self.push_scope(layout);
        let function = self.plain_function(it, &name.into());
        self.emit(Op::Function(function));
        self.emit(Op::Dup);
        self.initialize(name);
        self.pop_scope();
    }

    /// A method, getter or setter. Its name comes from its key.
    pub(super) fn method(&mut self, it: &Function<'a>, span: Span, is_strict: bool) -> u32 {
        let shape = Shape {
            kind: match (it.r#async, it.generator) {
                (false, false) => FunctionKind::Method,
                (true, false) => FunctionKind::Async,
                (false, true) => FunctionKind::Generator,
                (true, true) => FunctionKind::AsyncGenerator,
            },
            is_arrow: false,
            is_async: it.r#async,
            is_generator: it.generator,
            scope: FunctionScope {
                has_target: true,
                has_super: true,
                ..FunctionScope::default()
            },
            span,
        };
        debug_assert!(!is_strict || self.is_strict, "classes are strict");
        let code = self.code(shape, &"".into(), &it.params, Body::of(it));
        self.add(code)
    }

    /// The constructor of a class.
    pub(super) fn constructor(
        &mut self,
        it: Option<&Function<'a>>,
        is_derived: bool,
        name: &PropertyKey,
        span: Span,
    ) -> u32 {
        let shape = Shape {
            kind: if is_derived {
                FunctionKind::DerivedClass
            } else {
                FunctionKind::Class
            },
            is_arrow: false,
            is_async: false,
            is_generator: false,
            scope: FunctionScope {
                has_target: true,
                has_super: true,
                is_derived,
                is_initializer: false,
            },
            span,
        };
        let code = if let Some(it) = it {
            self.code(shape, name, &it.params, Body::of(it))
        } else {
            let mut compiler = self.inner(shape);
            let layout = Layout {
                function: Some(shape.scope),
                ..Layout::new(LayoutKind::Slots)
            };
            compiler.push_scope(layout);
            compiler.emit(Op::KeepContext);
            if is_derived {
                compiler.pass_on();
            }
            compiler.emit(Op::Undefined);
            compiler.emit(Op::Return);
            self.finish_inner(compiler, name, shape, 0)
        };
        self.add(code)
    }

    /// Calls the parent's constructor with all arguments.
    fn pass_on(&mut self) {
        let places = [FUNCTION, NEW_TARGET, THIS].map(|name| self.context(name));
        let [Some(function), Some(target), Some(this)] = places else {
            unreachable!("in a function");
        };
        self.emit(Op::GetSlot(function));
        self.emit(Op::SuperConstructor);
        self.emit(Op::GetSlot(target));
        self.emit(Op::StartList);
        self.emit(Op::PushArguments);
        self.emit(Op::SuperCall(this));
        self.emit(Op::Pop);
    }

    /// A function that evaluates a field's initialiser, or runs a static block.
    pub(super) fn initializer(&mut self, body: Initializer<'a, '_>, span: Span) -> u32 {
        let shape = Shape {
            kind: FunctionKind::Method,
            is_arrow: false,
            is_async: false,
            is_generator: false,
            scope: FunctionScope {
                has_target: true,
                has_super: true,
                is_derived: false,
                is_initializer: true,
            },
            span,
        };
        let mut compiler = self.inner(shape);
        compiler.function_scope(shape, span, &[]);
        match body {
            Initializer::Named(value, name) => compiler.named(value, name),
            Initializer::NamedByKey(value, key) => {
                let key = compiler.find_hidden(key).expect("the class keeps it");
                compiler.emit(Op::GetSlot(key));
                compiler.named_by_key(value);
                compiler.emit(Op::Push(1));
                compiler.emit(Op::Pop);
            }
            Initializer::Block(statements) => {
                let variables = names::variables(statements, true, &Names::default());
                compiler.variables(&variables);
                compiler.function_body(statements, &variables);
                compiler.emit(Op::Undefined);
            }
        }
        compiler.emit(Op::Return);
        let code = self.finish_inner(compiler, &"".into(), shape, 0);
        self.add(code)
    }

    /// A compiler for a function at the current place.
    fn inner(&self, shape: Shape) -> Self {
        let mut compiler = Self::new(self.source, self.scopes.clone());
        compiler.is_strict = self.is_strict;
        compiler.is_arrow = shape.is_arrow;
        compiler.is_async = shape.is_async;
        compiler.is_generator = shape.is_generator;
        compiler.is_derived = shape.scope.is_derived;
        compiler
    }

    fn finish_inner(
        &mut self,
        compiler: Self,
        name: &PropertyKey,
        shape: Shape,
        length: u32,
    ) -> Code {
        match compiler.finish(name, shape.kind, length, shape.span) {
            Ok(code) => code,
            Err(error) => {
                self.error = Some(error);
                let empty = Compiler::new(self.source, Vec::new());
                let code = empty.finish(name, shape.kind, length, Span::empty(0));
                code.unwrap_or_else(|_| unreachable!("there is nothing in it"))
            }
        }
    }

    /// Starts a function's first scope.
    fn function_scope(&mut self, shape: Shape, span: Span, names: &[(&str, VariableKind)]) {
        let layout = Layout {
            function: (!shape.is_arrow).then_some(shape.scope),
            starts_variables: true,
            ..Layout::new(LayoutKind::Slots)
        };
        if !shape.is_arrow {
            if shape.kind == FunctionKind::DerivedClass || self.mentions(span, &[EVAL]) {
                layout.declare(THIS, VariableKind::Let);
            }
            if self.mentions(span, &[EVAL]) {
                layout.declare(NEW_TARGET, VariableKind::Let);
                layout.declare(FUNCTION, VariableKind::Let);
            }
        }
        for (name, kind) in names {
            layout.declare(name, *kind);
        }
        self.push_scope(layout);
        if !shape.is_arrow {
            self.emit(Op::KeepContext);
        }
    }

    fn code(
        &mut self,
        shape: Shape,
        name: &PropertyKey,
        parameters: &FormalParameters<'a>,
        body: Body<'a, '_>,
    ) -> Code {
        let mut compiler = self.inner(shape);
        let (statements, directives) = match body {
            Body::Statements(body) => (body.statements.as_slice(), body.directives.as_slice()),
            Body::Expression(_) => (&[][..], &[][..]),
        };
        compiler.is_strict |= directives.iter().any(|it| it.directive == "use strict");
        compiler.function(shape, parameters, statements, body);
        let length = parameters
            .items
            .iter()
            .take_while(|it| {
                it.initializer.is_none()
                    && !matches!(it.pattern, BindingPattern::AssignmentPattern(_))
            })
            .count();
        self.finish_inner(compiler, name, shape, index(length).into())
    }

    /// `FunctionDeclarationInstantiation` and the body.
    fn function(
        &mut self,
        shape: Shape,
        parameters: &FormalParameters<'a>,
        statements: &[Statement<'a>],
        body: Body<'a, '_>,
    ) {
        let mut names = Names::default();
        let mut has_duplicates = false;
        let mut add = |name| {
            has_duplicates |= names.contains(name);
            names.add(name);
        };
        for item in &parameters.items {
            names::bound(&item.pattern, &mut add);
        }
        if let Some(rest) = &parameters.rest {
            names::bound(&rest.rest.argument, &mut add);
        }
        let is_plain =
            |pattern: &BindingPattern<'_>| matches!(pattern, BindingPattern::BindingIdentifier(_));
        let is_simple = parameters.rest.is_none()
            && parameters
                .items
                .iter()
                .all(|it| it.initializer.is_none() && is_plain(&it.pattern));
        // Patterns can have computed keys and defaults.
        let has_expressions = parameters
            .items
            .iter()
            .any(|it| it.initializer.is_some() || !is_plain(&it.pattern))
            || parameters
                .rest
                .as_ref()
                .is_some_and(|it| !is_plain(&it.rest.argument));

        let is_sloppy = !self.is_strict;
        let evaluates = self.mentions(shape.span, &[EVAL]);
        let variables = names::variables(statements, self.is_strict, &names);
        let lexical = names::lexical(statements, false);
        let is_arguments_replaced = names.contains("arguments")
            || !has_expressions
                && (variables
                    .functions
                    .iter()
                    .any(|it| it.id.as_ref().is_some_and(|id| id.name == "arguments"))
                    || lexical.iter().any(|(name, _)| *name == "arguments"));
        let has_arguments = !shape.is_arrow
            && !is_arguments_replaced
            && self.mentions(shape.span, &["arguments", EVAL]);
        let is_mapped = has_arguments && is_sloppy && is_simple;

        // The first scope also has the parameters and variables, unless something keeps them apart.
        let mut first = Vec::new();
        let parameters_apart = has_expressions && is_sloppy && evaluates;
        let parameter_kind = if is_simple {
            VariableKind::Var
        } else {
            VariableKind::Let
        };
        let mut declared: Vec<_> = names.0.iter().map(|name| (*name, parameter_kind)).collect();
        if has_arguments {
            declared.push(("arguments", VariableKind::Var));
        }
        if !parameters_apart && !is_mapped {
            first.clone_from(&declared);
        } else if is_mapped {
            first.push(("arguments", VariableKind::Var));
        }
        if !has_expressions {
            let own = variables.names.0.iter();
            first.extend(
                own.filter(|name| !names.contains(name))
                    .map(|name| (*name, VariableKind::Var)),
            );
            let blocks = variables.block_functions.iter();
            first.extend(
                blocks
                    .filter(|(name, _)| !names.contains(name))
                    .map(|(name, _)| (*name, VariableKind::Var)),
            );
        }
        self.function_scope(shape, shape.span, &first);
        if parameters_apart {
            let layout = self.layout(Layout::new(LayoutKind::EvaluatedParameters));
            self.emit(Op::PushEvaluated(layout));
            self.push_lexical(&declared);
        }
        if is_mapped {
            self.mapped_parameters(parameters);
        } else {
            if has_arguments {
                self.emit(Op::Arguments {
                    mapped: false,
                    first: 0,
                    count: 0,
                });
                self.initialize("arguments");
            }
            self.parameters(parameters);
        }
        if has_expressions {
            let mut own = Names::default();
            for name in &variables.names.0 {
                own.add(name);
            }
            for (name, _) in &variables.block_functions {
                own.add(name);
            }
            let layout = Layout {
                starts_variables: true,
                ..Layout::new(LayoutKind::Slots)
            };
            for name in &own.0 {
                layout.declare(name, VariableKind::Var);
            }
            // Variables that are also parameters start with their values.
            let shared: Vec<_> = own
                .0
                .iter()
                .filter(|name| names.contains(name) || has_arguments && **name == "arguments")
                .copied()
                .collect();
            for name in &shared {
                self.load(name);
            }
            self.push_scope(layout);
            for name in shared.iter().rev() {
                self.initialize(name);
            }
        }
        self.around_body = self.scopes.len();
        self.block_functions = positions(&variables);
        if is_sloppy && evaluates {
            let layout = self.layout(Layout::new(LayoutKind::Evaluated));
            self.emit(Op::PushEvaluated(layout));
        }
        if self.is_generator {
            self.emit(Op::Start);
        }
        match body {
            Body::Expression(expression) => {
                self.expression(expression);
                self.emit(Op::Return);
            }
            Body::Statements(_) => {
                self.function_body(statements, &variables);
                self.emit(Op::Undefined);
                self.emit(Op::Return);
            }
        }
        debug_assert!(!has_duplicates || is_simple || self.error.is_some());
    }

    /// The scope of variables for a static block.
    fn variables(&mut self, variables: &Variables<'a, '_>) {
        let layout = Layout {
            starts_variables: true,
            ..Layout::new(LayoutKind::Slots)
        };
        for name in &variables.names.0 {
            layout.declare(name, VariableKind::Var);
        }
        self.push_scope(layout);
        self.around_body = self.scopes.len();
    }

    /// The statements of a function, in a scope for what they declare.
    fn function_body(&mut self, statements: &[Statement<'a>], variables: &Variables<'a, '_>) {
        let lexical = names::lexical(statements, false);
        if !lexical.is_empty() {
            self.push_lexical(&lexical);
        }
        self.declare_functions(variables);
        self.body(statements);
    }

    /// Creates the functions at the top of a body.
    pub(super) fn declare_functions(&mut self, variables: &Variables<'a, '_>) {
        for (index, function) in variables.functions.iter().enumerate() {
            let Some(id) = &function.id else { continue };
            let name = id.name.as_str();
            let is_replaced = variables.functions[index + 1..]
                .iter()
                .any(|it| it.id.as_ref().is_some_and(|id| id.name == name));
            if is_replaced {
                continue;
            }
            let code = self.plain_function(function, &name.into());
            self.emit(Op::Function(code));
            match self.find_below(name, self.around_body) {
                super::Found::Slot(place, _) if !self.declares_dynamically() => {
                    self.emit(Op::InitializeSlot(place));
                }
                _ => {
                    let name = self.name(name);
                    self.emit(Op::DeclareFunction(name));
                }
            }
        }
    }

    /// Whether this is a script or `eval` whose variables aren't in a scope of its own.
    pub(super) fn declares_dynamically(&self) -> bool {
        self.has_completion && self.destination != super::Destination::Own
    }

    fn parameters(&mut self, parameters: &FormalParameters<'a>) {
        for (position, item) in parameters.items.iter().enumerate() {
            let position = index(position);
            self.bind_element(
                &item.pattern,
                Bind::Initialize,
                item.initializer.as_deref(),
                |compiler| compiler.emit(Op::Argument(position)),
            );
        }
        if let Some(rest) = &parameters.rest {
            let from = index(parameters.items.len());
            self.bind_element(&rest.rest.argument, Bind::Initialize, None, |compiler| {
                compiler.emit(Op::RestArguments(from));
            });
        }
    }

    /// Parameters that change with `arguments`: each has a binding of its own.
    fn mapped_parameters(&mut self, parameters: &FormalParameters<'a>) {
        let first = index(self.scopes.len());
        for (position, item) in parameters.items.iter().enumerate() {
            let BindingPattern::BindingIdentifier(id) = &item.pattern else {
                unreachable!("they are simple");
            };
            self.emit(Op::Argument(index(position)));
            let layout = Layout::new(LayoutKind::Single);
            layout.declare(id.name.as_str(), VariableKind::Var);
            let layout = self.layout(layout);
            self.emit(Op::PushSingle(layout));
        }
        self.emit(Op::Arguments {
            mapped: true,
            first,
            count: index(parameters.items.len()),
        });
        self.initialize("arguments");
    }
}

/// What a function runs.
#[derive(Clone, Copy)]
enum Body<'a, 'p> {
    Statements(&'p FunctionBody<'a>),
    Expression(&'p Expression<'a>),
}

impl<'a, 'p> Body<'a, 'p> {
    fn of(function: &'p Function<'a>) -> Self {
        match &function.body {
            Some(body) => Self::Statements(body),
            None => unreachable!("only TypeScript has functions without a body"),
        }
    }
}

/// What a class runs for an element.
#[derive(Clone, Copy)]
pub(super) enum Initializer<'a, 'p> {
    Named(&'p Expression<'a>, &'p PropertyKey),
    /// The name is the key that the class keeps under this name.
    NamedByKey(&'p Expression<'a>, &'p str),
    Block(&'p [Statement<'a>]),
}
