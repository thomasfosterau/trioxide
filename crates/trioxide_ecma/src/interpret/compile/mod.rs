//! Compiles syntax to instructions.

mod class;
mod expression;
mod function;
mod pattern;
mod statement;

use std::rc::Rc;

use oxc_ast::ast::{
    Expression, NumericLiteral, PropertyKey as AstPropertyKey, Statement, StringLiteral,
};
use oxc_span::{GetSpan, Span};
use rustc_hash::FxHashMap;

use super::{
    code::{
        Access, Code, Compiled, Context, HandlerKind, Layout, LayoutKind, Literal, Op, Place,
        Target, Template, VariableKind, index,
    },
    declarations::Destination,
    names::{Lexical, Variables},
    text::SourceText,
};
use crate::{
    FunctionKind, JsString, PropertyKey, Throw, Value, builtins::regexp::RegExp, number_to_string,
};

/// The names of a function's own `this`, `new.target` and function object, among the variables
/// of its first scope.
pub(super) const THIS: &str = "%this";
pub(super) const NEW_TARGET: &str = "%target";
pub(super) const FUNCTION: &str = "%function";

/// A function of compiled code that calls the parent's constructor.
pub(super) const CONSTRUCT: &str = "%construct";

/// Compiles one function, script or `eval`.
pub(super) struct Compiler<'a, 's> {
    source: &'s SourceText,
    ops: Vec<Op>,
    keys: Vec<PropertyKey>,
    accesses: Vec<Access>,
    key_indices: FxHashMap<PropertyKey, u32>,
    values: Vec<Value>,
    literals: Vec<Literal>,
    functions: Vec<Compiled>,
    layouts: Vec<Rc<Layout>>,
    regexps: Vec<Rc<RegExp>>,
    templates: Vec<Template>,
    /// The scopes around the current place, outermost first.
    scopes: Vec<Rc<Layout>>,
    /// How many of those are outside of this code.
    outer: usize,
    /// How many scopes there are around the body's lexical scope.
    around_body: usize,
    is_strict: bool,
    is_arrow: bool,
    is_async: bool,
    is_generator: bool,
    is_derived: bool,
    /// Whether the value of each statement matters, as for `eval`.
    has_completion: bool,
    destination: Destination,
    /// Where functions in blocks are that are variables too.
    block_functions: Vec<u32>,
    handlers: u16,
    jumps: Vec<Jumps<'a>>,
    /// The jumps out of the optional chains around the current place.
    chains: Vec<Vec<usize>>,
    unique: u32,
    /// An error in the source text that the parser doesn't report.
    error: Option<Throw>,
}

/// A statement that `break` or `continue` go to.
struct Jumps<'a> {
    labels: Vec<&'a str>,
    /// Whether a `break` without a label ends it.
    is_breakable: bool,
    breaks: Exits,
    continues: Option<Exits>,
}

/// Jumps whose target isn't known yet.
struct Exits {
    /// The handler that marks the place, counted from 1.
    handler: u16,
    ops: Vec<usize>,
}

/// What a script or `eval` starts with.
pub(super) struct Start<'a, 'p> {
    pub(super) statements: &'p [Statement<'a>],
    pub(super) directives: &'p [oxc_ast::ast::Directive<'a>],
    pub(super) variables: Variables<'a, 'p>,
    pub(super) lexical: Vec<Lexical<'a>>,
    pub(super) destination: Destination,
    pub(super) is_strict: bool,
    /// Whether `let` and the like are declared for other scripts too, which was done before.
    pub(super) is_script: bool,
    /// The scopes around the code.
    pub(super) outer: Rc<[Rc<Layout>]>,
}

/// Compiles a script or `eval`.
pub(super) fn script(source: &SourceText, start: &Start<'_, '_>) -> Result<Rc<Code>, Throw> {
    let mut compiler = Compiler::new(source, start.outer.to_vec());
    compiler.is_strict = start.is_strict;
    compiler.is_arrow = true;
    compiler.has_completion = true;
    compiler.destination = start.destination;
    compiler.block_functions = positions(&start.variables);
    if start.destination == Destination::Own {
        let layout = Layout {
            starts_variables: true,
            ..Layout::new(LayoutKind::Slots)
        };
        for name in &start.variables.names.0 {
            layout.declare(name, VariableKind::Var);
        }
        compiler.push_scope(layout);
    }
    compiler.around_body = compiler.scopes.len();
    if !start.is_script && !start.lexical.is_empty() {
        compiler.push_lexical(&start.lexical);
    }
    compiler.declare_functions(&start.variables);
    if start.destination != Destination::Own {
        for name in &start.variables.names.0 {
            let name = compiler.key((*name).into());
            compiler.emit(Op::DeclareVariable(name));
        }
        for (name, _) in &start.variables.block_functions {
            let name = compiler.key((*name).into());
            compiler.emit(Op::DeclareVariable(name));
        }
    }
    for directive in start.directives {
        compiler.string(&directive.expression);
        compiler.emit(Op::SetCompletion);
    }
    compiler.body(start.statements);
    compiler.emit(Op::GetCompletion);
    compiler.emit(Op::Return);
    let code = compiler.finish(&"".into(), FunctionKind::Method, 0, Span::empty(0))?;
    Ok(Rc::new(code))
}

/// Compiles a function on its own, outside of any scope.
pub(super) fn function(
    source: &SourceText,
    function: &oxc_ast::ast::Function<'_>,
    text: &str,
) -> Result<Compiled, Throw> {
    let mut compiler = Compiler::new(source, Vec::new());
    let name = PropertyKey::from("anonymous");
    let mut code = compiler.function_code(function, &name, function.span);
    if let Some(error) = compiler.error {
        return Err(error);
    }
    code.source = source.string(text);
    Ok(Compiled::new(code))
}

/// Where the functions are that are in blocks.
fn positions(variables: &Variables<'_, '_>) -> Vec<u32> {
    let functions = variables.block_functions.iter();
    functions.map(|(_, position)| *position).collect()
}

/// Where a variable is.
#[derive(Debug, Clone, Copy)]
enum Found {
    Slot(Place, VariableKind),
    /// It has to be looked for by its name.
    Dynamic,
}

impl<'a, 's> Compiler<'a, 's> {
    fn new(source: &'s SourceText, scopes: Vec<Rc<Layout>>) -> Self {
        Self {
            source,
            ops: Vec::new(),
            keys: Vec::new(),
            accesses: Vec::new(),
            key_indices: FxHashMap::default(),
            values: Vec::new(),
            literals: Vec::new(),
            functions: Vec::new(),
            layouts: Vec::new(),
            regexps: Vec::new(),
            templates: Vec::new(),
            outer: scopes.len(),
            around_body: scopes.len(),
            scopes,
            is_strict: false,
            is_arrow: false,
            is_async: false,
            is_generator: false,
            is_derived: false,
            has_completion: false,
            destination: Destination::Own,
            block_functions: Vec::new(),
            handlers: 0,
            jumps: Vec::new(),
            chains: Vec::new(),
            unique: 0,
            error: None,
        }
    }

    fn finish(
        self,
        name: &PropertyKey,
        kind: FunctionKind,
        length: u32,
        span: Span,
    ) -> Result<Code, Throw> {
        if let Some(error) = self.error {
            return Err(error);
        }
        let context = match self.layouts.first() {
            Some(first) if first.function.is_some() => Context {
                this: first.position(THIS).map(|(slot, _)| slot),
                new_target: first.position(NEW_TARGET).map(|(slot, _)| slot),
                function: first.position(FUNCTION).map(|(slot, _)| slot),
            },
            _ => Context::default(),
        };
        Ok(Code {
            name: name.clone(),
            kind: if kind == FunctionKind::Normal && !self.is_strict {
                FunctionKind::Sloppy
            } else {
                kind
            },
            length,
            is_strict: self.is_strict,
            is_arrow: self.is_arrow,
            is_async: self.is_async,
            is_generator: self.is_generator,
            source: self.source.string(text(self.source, span)),
            ops: self.ops,
            keys: self.keys,
            accesses: self.accesses,
            values: self.values,
            literals: self.literals,
            functions: self.functions,
            layouts: self.layouts,
            regexps: self.regexps,
            templates: self.templates,
            outer: self.scopes[..self.outer].into(),
            context,
            destination: self.destination,
        })
    }

    fn emit(&mut self, op: Op) {
        self.ops.push(op);
    }

    /// Emits a jump to a place that comes later.
    fn emit_jump(&mut self, op: impl FnOnce(Target) -> Op) -> usize {
        self.ops.push(op(Target::MAX));
        self.ops.len() - 1
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "code has fewer instructions"
    )]
    fn here(&self) -> Target {
        self.ops.len() as Target
    }

    /// Has a jump go to the current place.
    fn land(&mut self, jump: usize) {
        let here = self.here();
        match &mut self.ops[jump] {
            Op::Jump(target)
            | Op::JumpIfTrue(target)
            | Op::JumpIfFalse(target)
            | Op::JumpKeepTrue(target)
            | Op::JumpKeepFalse(target)
            | Op::JumpKeepDefined(target)
            | Op::JumpUnlessUndefined(target)
            | Op::ShortCircuit(_, target)
            | Op::NextOr(target)
            | Op::CompleteNext(target)
            | Op::NextKeyOr(target)
            | Op::PushHandler(_, target)
            | Op::Leave(_, target) => *target = here,
            _ => unreachable!("only jumps have a target"),
        }
    }

    fn land_all(&mut self, jumps: Vec<usize>) {
        for jump in jumps {
            self.land(jump);
        }
    }

    fn key(&mut self, key: PropertyKey) -> u32 {
        #[expect(clippy::cast_possible_truncation, reason = "code has fewer names")]
        let next = self.keys.len() as u32;
        if let Some(index) = self.key_indices.get(&key) {
            return *index;
        }
        self.key_indices.insert(key.clone(), next);
        self.keys.push(key);
        next
    }

    /// An access to the property with the key at this index.
    fn access(&mut self, key: u32) -> u32 {
        #[expect(clippy::cast_possible_truncation, reason = "as for names")]
        let next = self.accesses.len() as u32;
        self.accesses.push(Access::new(key));
        next
    }

    fn get_named(&mut self, key: u32) {
        let access = self.access(key);
        self.emit(Op::GetNamed(access));
    }

    fn put_named(&mut self, key: u32) {
        let access = self.access(key);
        self.emit(Op::PutNamed(access));
    }

    fn name(&mut self, name: &str) -> u32 {
        self.key(PropertyKey::from(name))
    }

    #[expect(clippy::cast_possible_truncation, reason = "code has fewer constants")]
    fn value(&mut self, value: Value) -> u32 {
        self.values.push(value);
        self.values.len() as u32 - 1
    }

    /// The source text of an expression, for errors about it.
    fn text_of(&mut self, expression: &Expression<'_>) -> u32 {
        let text = text(self.source, expression.span());
        let shown = match expression.without_parentheses() {
            Expression::Identifier(_)
            | Expression::StaticMemberExpression(_)
            | Expression::ThisExpression(_) => text,
            _ if text.len() <= 40 => text,
            _ => "(intermediate value)",
        };
        self.value(shown.into())
    }

    /// Whether a part of the source text may have an identifier.
    fn mentions(&self, span: Span, names: &[&str]) -> bool {
        let text = text(self.source, span);
        text.contains("\\u") || names.iter().any(|name| text.contains(name))
    }

    fn push_handler(&mut self, kind: HandlerKind) -> usize {
        self.handlers += 1;
        self.emit_jump(|target| Op::PushHandler(kind, target))
    }

    fn pop_handler(&mut self) {
        self.handlers -= 1;
        self.emit(Op::PopHandler);
    }

    fn layout(&mut self, layout: Layout) -> u32 {
        let layout = Rc::new(layout);
        self.layouts.push(layout.clone());
        self.scopes.push(layout);
        #[expect(clippy::cast_possible_truncation, reason = "code has fewer scopes")]
        let index = self.layouts.len() as u32 - 1;
        index
    }

    fn push_scope(&mut self, layout: Layout) {
        let index = self.layout(layout);
        self.emit(Op::PushScope(index));
    }

    fn push_lexical(&mut self, lexical: &[Lexical<'_>]) {
        let layout = Layout::new(LayoutKind::Slots);
        for (name, kind) in lexical {
            layout.declare(name, *kind);
        }
        self.push_scope(layout);
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
        self.emit(Op::PopScope);
    }

    fn find(&self, name: &str) -> Found {
        self.find_below(name, self.scopes.len())
    }

    /// Looks for a variable in the outermost `end` scopes.
    fn find_below(&self, name: &str, end: usize) -> Found {
        for (scope, layout) in self.scopes[..end].iter().enumerate().rev() {
            match layout.kind {
                LayoutKind::Slots | LayoutKind::Single | LayoutKind::Outside => {
                    if let Some((slot, kind)) = layout.position(name) {
                        let scope = index(scope);
                        return Found::Slot(Place { scope, slot }, kind);
                    }
                }
                _ => return Found::Dynamic,
            }
        }
        Found::Dynamic
    }

    /// Finds a name that programs can't write, wherever it is.
    fn find_hidden(&self, name: &str) -> Option<Place> {
        let mut scopes = self.scopes.iter().enumerate().rev();
        scopes.find_map(|(scope, layout)| {
            let (slot, _) = layout.position(name)?;
            Some(Place {
                scope: index(scope),
                slot,
            })
        })
    }

    /// Where the function around the code keeps something, if there is such a function.
    fn context(&self, name: &str) -> Option<Place> {
        let mut scopes = self.scopes.iter().enumerate().rev();
        let (scope, layout) = scopes.find(|(_, layout)| layout.function.is_some())?;
        let slot = match layout.kind {
            LayoutKind::Outside => layout.position(name)?.0,
            // A scope that exists already has it, as there is an `eval` in its function.
            _ => layout.declare(name, VariableKind::Let),
        };
        Some(Place {
            scope: index(scope),
            slot,
        })
    }

    /// The same if that function is a compiled one.
    fn outside(&self, name: &str) -> Option<Place> {
        let mut layouts = self.scopes.iter().rev();
        let layout = layouts.find(|layout| layout.function.is_some())?;
        (layout.kind == LayoutKind::Outside).then(|| self.context(name))?
    }

    fn load(&mut self, name: &str) {
        match self.find(name) {
            Found::Slot(place, _) => self.emit(Op::GetSlot(place)),
            Found::Dynamic => {
                let name = self.name(name);
                self.emit(Op::Resolve(name));
                self.emit(Op::GetReference);
            }
        }
    }

    /// Initialises what `let`, a class or a parameter declares with the top value.
    fn initialize(&mut self, name: &str) {
        match self.find(name) {
            Found::Slot(place, _) => self.emit(Op::InitializeSlot(place)),
            Found::Dynamic => {
                let name = self.name(name);
                self.emit(Op::InitializeScript(name));
            }
        }
    }

    fn string(&mut self, literal: &StringLiteral<'_>) {
        let value = self.value(self.js_string(literal.value).into());
        self.emit(Op::Value(value));
    }

    /// The key that a property name is, if it isn't computed.
    fn static_key(&self, key: &AstPropertyKey<'_>) -> Option<PropertyKey> {
        Some(match key {
            AstPropertyKey::StaticIdentifier(id) => id.name.as_str().into(),
            AstPropertyKey::StaticStringLiteral(text) => (&self.js_string(text.value)).into(),
            AstPropertyKey::StaticNumericLiteral(number) => number_key(number),
            AstPropertyKey::StaticBigIntLiteral(digits) => digits.value.as_str().into(),
            _ => return None,
        })
    }

    /// Pushes a property name's key.
    fn property_key(&mut self, key: &AstPropertyKey<'a>) {
        if let Some(key) = self.static_key(key) {
            let key = self.key(key);
            self.emit(Op::Key(key));
        } else if let Some(expression) = key.as_expression() {
            self.expression(expression);
            self.emit(Op::ToPropertyKey);
        }
    }

    fn js_string(&self, value: oxc_str::JSStr<'_>) -> JsString {
        match value.as_str() {
            Some(text) => self.source.string(text),
            None => JsString::from_utf16(&value.encode_utf16().collect::<Vec<_>>()),
        }
    }

    fn unique(&mut self, name: &str) -> String {
        self.unique += 1;
        format!("%{name}{}", self.unique)
    }
}

fn number_key(number: &NumericLiteral<'_>) -> PropertyKey {
    (&number_to_string(number.value)).into()
}

fn text(source: &SourceText, span: Span) -> &str {
    source
        .text
        .get(span.start as usize..span.end as usize)
        .unwrap_or_default()
}
