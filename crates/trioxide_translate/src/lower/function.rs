//! Function definitions (ECMA-262 §15) and declaration instantiation (§10.2.11).

use std::fmt::Write as _;

use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionBody, ArrowFunctionExpression, Declaration, ExportDefaultDeclarationKind,
        Expression, FormalParameter, FormalParameters, Function, Statement,
    },
};
use oxc_semantic::SymbolFlags;
use oxc_span::{GetSpan as _, Span};
use oxc_syntax::{node::NodeId, symbol::SymbolId};

use rustc_hash::FxHashMap;

use super::{
    Body, Destructured, Ex, Jump, Kind, Lowerer, Maker, expression::returned, quote,
    writers::MISSING,
};
use crate::{
    analysis::{
        Analysis, Capture, Direct, FrameId, FrameKind, FunctionPlace, PROGRAM, Storage, Type,
        Variable, is_var, nameless,
    },
    arguments,
    bound_methods::bound_name,
    class_variables::had_no_dead_zone,
    declared::untyped_code,
    names::Names,
    scripts,
    statics::function_name,
};

/// How many bytes of Rust are too many for a closure.
const LONG_CODE: usize = 4000;

/// The frame, kind, name, parameters and code of a function.
type VisitingCode<'e, 'a> = (
    FrameId,
    &'static str,
    String,
    &'e FormalParameters<'a>,
    String,
);

/// What a function runs.
#[derive(Clone, Copy)]
pub(super) enum Code<'l, 'a> {
    Statements(&'l [Statement<'a>]),
    /// An arrow function's expression.
    Value(&'l Expression<'a>),
}

impl<'l, 'a> Code<'l, 'a> {
    /// That of an arrow function or function expression.
    pub(super) fn of(function: &'l Expression<'a>) -> Option<Self> {
        Some(match function {
            Expression::ArrowFunctionExpression(it) => match &it.body {
                ArrowFunctionBody::FunctionBody(body) => Self::Statements(&body.statements),
                body => Self::Value(body.to_expression()),
            },
            Expression::FunctionExpression(it) => {
                let body = it.body.as_ref();
                Self::Statements(body.map_or(&[][..], |body| &body.statements))
            }
            _ => return None,
        })
    }
}

/// The parts of the lowerer's state that belong to one function.
struct Saved {
    frame: FrameId,
    body: Body,
    jumps: Vec<Jump>,
    patterns: Vec<String>,
    generated: Names,
    next_id: u32,
    kept: super::Kept,
}

/// Which Rust function is made of a function that direct calls call.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CopyKind {
    Plain,
    /// It adds what it returns to a text. See [`super::writers`].
    Writer,
    /// A generator that calls the body of a loop.
    Loop,
}

impl<'g, 'a> Lowerer<'g, 'a> {
    /// Lowers `lower`'s code as part of another function.
    pub(super) fn in_function<T>(
        &mut self,
        frame: FrameId,
        body: Body,
        lower: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let saved = Saved {
            frame: std::mem::replace(&mut self.frame, frame),
            body: std::mem::replace(&mut self.body, body),
            jumps: std::mem::take(&mut self.jumps),
            patterns: std::mem::take(&mut self.patterns),
            generated: std::mem::take(&mut self.generated),
            next_id: std::mem::replace(&mut self.next_id, 0),
            kept: std::mem::take(&mut self.kept),
        };
        let result = lower(self);
        self.frame = saved.frame;
        self.body = saved.body;
        self.jumps = saved.jumps;
        self.patterns = saved.patterns;
        self.generated = saved.generated;
        self.next_id = saved.next_id;
        self.kept = saved.kept;
        result
    }

    /// Lowers a function or method to a `js::Object`. `key` is code for its name.
    pub(super) fn function(&mut self, it: &Function<'a>, key: &str, is_method: bool) -> String {
        let key = match &it.id {
            Some(id) => format!("js::key!({})", quote(function_name(&id.name))),
            None => key.to_owned(),
        };
        let id = it.node_id.get();
        if let Some(function) = self.module.analysis.direct.get(&id) {
            self.direct_function(it, function, Type::Any);
            return self.direct_object(it, function, &key);
        }
        if self.is_on_stack(id) {
            let around = self.captured_around(id);
            let (_, code) = self.function_code(it, false);
            return format!("js::passed(|call| {{ {around} {code} }})");
        }
        let kind = self.constructor_kind(it, function_kind(it, is_method));
        let (frame, code) = self.function_code(it, false);
        let code = self.compiled_code(&code);
        let is_script = matches!(self.module.nodes.parent_kind(it.node_id.get()),
            AstKind::CallExpression(call) if scripts::script(call).is_some());
        // Nothing is a function whose code is a script's, so nothing's `caller` is.
        let kind = if is_script { "Method" } else { kind };
        let function = self.create(frame, kind, &key, &it.params, &code);
        self.with_source(function, self.function_span(it.node_id.get(), it.span))
    }

    /// The kind of a function that is lowered next, if it is otherwise of `kind`: whether it
    /// [makes](Self::makes) the object.
    fn constructor_kind(&mut self, it: &Function<'a>, kind: &'static str) -> &'static str {
        if kind != "Normal" || !self.makes(it, None) {
            return kind;
        }
        self.makers.insert(it.node_id.get(), Maker::Function);
        "Maker"
    }

    /// Gives code for a function object that function's source text, if the module keeps those.
    pub(super) fn with_source(&self, function: String, span: Span) -> String {
        if !self.module.keeps_source || span.is_empty() {
            return function;
        }
        let printed = span.source_text(self.module.source);
        let text = untyped_code(printed);
        if let Some(text) = self.module.texts.get(&*text) {
            return format!("js::with_source({function}, {text:?})");
        }
        if *text != *printed {
            return format!("js::with_source({function}, {text:?})");
        }
        format!(
            "js::with_source({function}, &SOURCE[{}..{}])",
            span.start, span.end
        )
    }

    /// Where a function's text is. That of a method includes its name.
    fn function_span(&self, id: NodeId, span: Span) -> Span {
        let source = self.module.source;
        let between = |start: u32, end: u32| source.get(start as usize..end as usize);
        let parent = self.module.nodes.parent_kind(id);
        let key = match parent {
            AstKind::ObjectMethodProperty(it) => Some(&it.key),
            AstKind::MethodDefinition(it) => Some(&it.key),
            AstKind::ObjectProperty(it) => Some(&it.key),
            _ => None,
        };
        // The function of `{ [() => {}]() {} }` that gives the name.
        if key.is_some_and(|it| it.span().contains_inclusive(span)) {
            return span;
        }
        match parent {
            AstKind::ObjectMethodProperty(method) => method.span,
            AstKind::MethodDefinition(method) => {
                let decorators = method.decorators.last();
                let start = decorators.map_or(method.span.start, |it| it.span.end);
                let key = method.key.span().start;
                let text = between(start, key).unwrap_or_default().trim_start();
                let text = match text.strip_prefix("static") {
                    Some(rest) if method.r#static => rest.trim_start(),
                    _ => text,
                };
                let before_key = u32::try_from(text.len()).unwrap_or_default();
                Span::new(key - before_key, method.span.end)
            }
            // [`crate::methods`] makes methods ordinary properties, which have a `:`.
            AstKind::ObjectProperty(property)
                if between(property.key.span().end, span.start)
                    .is_some_and(|text| !text.contains(':')) =>
            {
                property.span
            }
            _ => span,
        }
    }

    /// What a function object gets for its code: a closure, or the name of a Rust function if the
    /// code is long. rustc checks a function together with all closures in it, which for a whole
    /// bundle takes more memory than there is.
    pub(super) fn compiled_code(&mut self, code: &str) -> String {
        if code.len() < LONG_CODE {
            return format!("|call| {{ {code} }}");
        }
        let rest = format!("(call: &js::Call<'_>) -> js::Completion {{ {code} }}");
        if self.is_copying
            && let Some((before, _)) = self.items.split_once(&rest)
            && let Some((_, name)) = before.rsplit_once("fn ")
        {
            return format!("self::{name}");
        }
        let name = self.item_names.unique("code".to_owned());
        let _ = writeln!(self.items, "\nfn {name}{rest}");
        format!("self::{name}")
    }

    /// Whether a function expression is passed to a parameter that is only called.
    pub(super) fn is_on_stack(&self, function: NodeId) -> bool {
        self.module.analysis.on_stack.functions.contains(&function)
    }

    /// Has a function on the stack refer to the variables around it that it uses.
    pub(super) fn captured_around(&mut self, function: NodeId) -> String {
        let analysis = &self.module.analysis;
        let frame = analysis.frame_of[&function];
        let captures = &analysis.frames[frame.0].captures;
        if captures.is_empty() {
            return String::new();
        }
        let values = self.passed_captures((self.place, function)).join(", ");
        let (names, types): (Vec<String>, Vec<String>) =
            self.in_function(frame, Body::PLAIN, |this| {
                let captures = captures.iter();
                captures
                    .map(|it| {
                        let on_stack = &this.module.analysis.on_stack.parameters;
                        // A variable can't have the type `impl Fn()`.
                        let is_function =
                            matches!(it, Capture::Symbol(it) if on_stack.contains(it));
                        let ty = if is_function {
                            "&_".to_owned()
                        } else {
                            this.captured_type(*it)
                        };
                        (this.captured_name(*it), ty)
                    })
                    .unzip()
            });
        let (names, types) = (names.join(", "), types.join(", "));
        format!("let ({names},): ({types},) = ({values},);")
    }

    /// The Rust type that a function which is called directly has a captured variable as.
    fn captured_type(&self, capture: Capture) -> String {
        let variable = match capture {
            Capture::Symbol(symbol)
                if self.module.analysis.on_stack.parameters.contains(&symbol) =>
            {
                let ty = self.variable(symbol).map_or(Type::Any, |it| it.ty);
                return self.callable_type(self.place, symbol, ty);
            }
            Capture::This if self.is_fixed(capture) => {
                let receiver = self.receiver_of(self.own_frame());
                let ty = receiver.map_or(Type::Any, Type::Instance);
                return format!("&{}", self.representation(ty));
            }
            Capture::Symbol(symbol) => self.variable(symbol),
            _ => None,
        };
        match variable {
            Some(it) if it.is_held() => self.parameter_type(it.stored(), !it.stored().is_copied()),
            Some(it) if it.storage == Storage::Cell => {
                format!("&::std::cell::Cell<{}>", self.representation(it.stored()))
            }
            _ if self.is_fixed(capture) => "&js::Value".to_owned(),
            _ => "&js::Binding".to_owned(),
        }
    }

    /// The captured variables of a function are only in its frame, so this comes last.
    pub(super) fn create(
        &self,
        frame: FrameId,
        kind: &str,
        key: &str,
        params: &FormalParameters<'a>,
        code: &str,
    ) -> String {
        self.create_as("function_create", frame, kind, key, params, code)
    }

    /// The same with another function of the runtime.
    fn create_as(
        &self,
        create: &str,
        frame: FrameId,
        kind: &str,
        key: &str,
        params: &FormalParameters<'a>,
        code: &str,
    ) -> String {
        let frame = &self.module.analysis.frames[frame.0];
        let captures = &frame.captures;
        let kind = sloppy_kind(frame.is_sloppy, kind);
        format!(
            "js::{create}(js::FunctionKind::{kind}, &{key}, {}, {}, {code})",
            length(params),
            self.captures(captures)
        )
    }

    /// Whether an argument is a function that only a method of the language may ever see.
    pub(super) fn can_visit(&self, it: &Expression<'a>) -> bool {
        let id = match it.get_inner_expression() {
            Expression::ArrowFunctionExpression(it) if !it.r#async => it.node_id.get(),
            Expression::FunctionExpression(it) if !it.r#async && !it.generator => it.node_id.get(),
            _ => return false,
        };
        !self.module.keeps_source && !self.module.analysis.direct.contains_key(&id)
    }

    /// Lowers a function for which [`Self::can_visit`] is true to a `js::Visitor` and its code. If that
    /// needs the function's object, that is the error.
    pub(super) fn visitor(&mut self, it: &Expression<'a>) -> Result<String, String> {
        let (frame, kind, key, params, code) = self.visiting_code(it)?;
        let frame = &self.module.analysis.frames[frame.0];
        let captures = &frame.captures;
        let kind = sloppy_kind(frame.is_sloppy, kind);
        let lend = |of: &str, list: &str| match list {
            "" => "&[]".to_owned(),
            list => format!("&js::{of}([{list}])"),
        };
        let bindings = self.captured_bindings(captures);
        let instances = self.captured_instances(captures).join(", ");
        Ok(format!(
            "js::Visitor {{ kind: js::FunctionKind::{kind}, name: &{key}, length: {}, captures: {}, values: {}, instances: &[{instances}] }}, {code}",
            length(params),
            lend("lend_bindings", bindings.trim_matches(['[', ']'])),
            lend("lend_values", &self.captured_values(captures).join(", ")),
        ))
    }

    /// The same to a `js::Later`, for a function that something calls after it was passed.
    pub(super) fn later(&mut self, it: &Expression<'a>) -> Result<String, String> {
        let (frame, kind, key, params, code) = self.visiting_code(it)?;
        Ok(self.create_as("later", frame, kind, &key, params, &code))
    }

    /// The frame, kind, name, parameters and code of a function that needs no object, or else the
    /// function with one.
    fn visiting_code<'e>(
        &mut self,
        it: &'e Expression<'a>,
    ) -> Result<VisitingCode<'e, 'a>, String> {
        let (kind, frame, name, params, code) = match it.get_inner_expression() {
            Expression::ArrowFunctionExpression(it) => {
                let frame = self.module.analysis.frame_of[&it.node_id.get()];
                let code = match &it.body {
                    ArrowFunctionBody::FunctionBody(body) => Code::Statements(&body.statements),
                    body => Code::Value(body.to_expression()),
                };
                let code = self.in_function(frame, Body::PLAIN, |this| {
                    this.code(None, Some(&it.params), code)
                });
                ("Method", frame, bound_name(it), &it.params, code)
            }
            Expression::FunctionExpression(it) => {
                let (frame, code) = self.function_code(it, false);
                let name = it.id.as_ref().map(|id| function_name(&id.name).to_owned());
                ("Normal", frame, name, &it.params, code)
            }
            _ => unreachable!("only functions can visit"),
        };
        let key = format!("js::key!({})", quote(name.as_deref().unwrap_or_default()));
        let needs_object = code.contains("call.function") || code.contains("call.home_object");
        let code = self.compiled_code(&code);
        if needs_object {
            return Err(self.create(frame, kind, &key, params, &code));
        }
        Ok((frame, kind, key, params, code))
    }

    /// Lowers a function's code, which uses a variable `call`.
    pub(super) fn function_code(
        &mut self,
        it: &Function<'a>,
        is_derived_constructor: bool,
    ) -> (FrameId, String) {
        let frame = self.module.analysis.frame_of[&it.node_id.get()];
        let body = Body {
            is_async: it.r#async,
            is_generator: it.generator,
            is_derived_constructor,
            is_passed: self.is_on_stack(it.node_id.get()),
            makes: self.makers.get(&it.node_id.get()).copied(),
            ..Body::PLAIN
        };
        let own_name = it
            .id
            .as_ref()
            .filter(|_| it.is_expression())
            .and_then(|id| id.symbol_id.get());
        let statements = it.body.as_ref().map_or(&[][..], |body| &body.statements);
        let code = self.in_function(frame, body, |this| {
            this.code(own_name, Some(&it.params), Code::Statements(statements))
        });
        (frame, code)
    }

    /// Lowers an arrow function to a `js::Object`.
    pub(super) fn arrow(&mut self, it: &ArrowFunctionExpression<'a>, key: &str) -> String {
        let id = it.node_id.get();
        let frame = self.module.analysis.frame_of[&id];
        let body = Body {
            is_async: it.r#async,
            is_passed: self.is_on_stack(id),
            ..Body::PLAIN
        };
        let code = match &it.body {
            ArrowFunctionBody::FunctionBody(body) => Code::Statements(&body.statements),
            body => Code::Value(body.to_expression()),
        };
        let direct = self.module.analysis.direct.get(&id);
        let code = if let Some(function) = direct.filter(|it| it.needs_object) {
            // A constant of the module holds it.
            self.direct_code(id, code, function, Type::Any);
            format!(
                "|call| {}",
                self.direct_object_code(id, function, "call.this")
            )
        } else if self.is_on_stack(id) {
            let around = self.captured_around(id);
            let code =
                self.in_function(frame, body, |this| this.code(None, Some(&it.params), code));
            return format!("js::passed(|call| {{ {around} {code} }})");
        } else {
            let code =
                self.in_function(frame, body, |this| this.code(None, Some(&it.params), code));
            self.compiled_code(&code)
        };
        let kind = if it.r#async { "Async" } else { "Method" };
        let name = bound_name(it).map(|name| format!("js::key!({})", quote(&name)));
        let function = self.create(
            frame,
            kind,
            name.as_deref().unwrap_or(key),
            &it.params,
            &code,
        );
        self.with_source(function, self.function_span(id, it.span))
    }

    /// A function that evaluates a field's initialiser, or runs a static block.
    pub(super) fn class_element_code(
        &mut self,
        frame: FrameId,
        initializer: Result<(&Expression<'a>, &str), &[Statement<'a>]>,
    ) -> String {
        let code = self.in_function(frame, Body::PLAIN, |this| match initializer {
            Ok((expression, key)) => {
                let mut out = String::new();
                this.prologue(None, &mut out);
                let value = this.named(expression, key).owned();
                format!("{out} Ok({value})")
            }
            Err(statements) => this.code(None, None, Code::Statements(statements)),
        });
        let code = self.compiled_code(&code);
        let captures = &self.module.analysis.frames[frame.0].captures;
        format!(
            "js::function_create(js::FunctionKind::Method, &js::key!(\"\"), 0, {}, {code})",
            self.captures(captures)
        )
    }

    pub(super) fn code(
        &mut self,
        own_name: Option<SymbolId>,
        params: Option<&FormalParameters<'a>>,
        code: Code<'_, 'a>,
    ) -> String {
        let mut start = String::new();
        let is_coroutine = self.body.is_async || self.body.is_generator;
        if is_coroutine && !self.body.is_direct && !self.body.is_started {
            self.kept.names.push("own_call".to_owned());
            if let Some(symbol) = self.module.analysis.frames[self.frame.0].itself {
                let name = self.captured_name(Capture::Symbol(symbol));
                self.kept.names.push(self.own_function(&name));
            }
        }
        self.prologue(own_name, &mut start);
        // Parameters with expressions can use `arguments`, and aren't tied to it.
        let has_expressions = params.is_some_and(|it| {
            let is_plain = |it: &FormalParameter<'a>| {
                it.initializer.is_none() && it.pattern.is_binding_identifier()
            };
            it.rest.is_some() || !it.items.iter().all(is_plain)
        });
        if has_expressions {
            self.create_arguments(&mut start);
        }
        let mut code = code;
        if let Code::Statements(statements) = code {
            // Parameters with expressions use these too.
            let is_first = |it: &&Statement<'a>| {
                arguments::makes_scope(it) || has_expressions && arguments::makes_own(it)
            };
            let made = statements.iter().take_while(is_first).count();
            let (scopes, rest) = statements.split_at(made);
            if !scopes.is_empty() {
                self.hoist_block(scopes, &mut start, None);
                self.scoped_statements(scopes, &mut start);
                code = Code::Statements(rest);
            }
        }
        if let Some(params) = params {
            self.parameters(params, &mut start);
        }
        if !has_expressions {
            self.create_arguments(&mut start);
        }
        let mut run = String::new();
        self.hoist_variables(&mut run, None);
        match code {
            Code::Value(expression) if self.body.passes_on => {
                let call = super::awaits::called_kind(&self.module.analysis, expression);
                let call = call.and_then(|(it, _)| self.call_of_kind(it, "caller"));
                let _ = write!(run, "Ok({})", call.unwrap_or_default());
            }
            Code::Value(expression) => {
                let value = self.result(expression, &mut run);
                let _ = write!(run, "Ok({value})");
            }
            Code::Statements(statements) => {
                let is_maker = self.body.makes.is_some();
                self.hoist_block(statements, &mut run, None);
                self.scoped_statements(statements, &mut run);
                let is_left = Self::is_left(statements) || is_maker && !self.body.has_made;
                if let Type::Instance(ty) = self.body.returns
                    && ty.is_nullable
                {
                    if !is_left {
                        let _ = write!(run, "Ok({}::UNDEFINED)", ty.of.nullable());
                    }
                } else if matches!(self.body.returns, Type::Mixed(_)) {
                    if !is_left {
                        run.push_str("Ok(js::Mixed::Undefined)");
                    }
                } else if self.body.returns.is_optional() || self.body.returns == Type::OptionalTag
                {
                    if !is_left && self.body.is_writer {
                        let _ = write!(run, "{MISSING}; Ok(())");
                    } else if !is_left {
                        let _ = write!(run, "Ok({})", super::undefined(self.body.returns));
                    }
                } else if self.body.returns != Type::Any {
                    // Types say that this can't be reached, but Rust may not see that.
                    if !is_left {
                        run.push_str("unreachable!()");
                    }
                } else if self.body.has_made {
                    // Without `new` it returns nothing.
                    run.push_str(match self.body.receiver {
                        _ if is_left => "",
                        Some(_) => "Ok(this.clone())",
                        None => "Ok(call.made())",
                    });
                } else if !is_left {
                    run.push_str(if self.body.is_derived_constructor {
                        "js::derived_constructor_result(js::Value::Undefined, &this)"
                    } else {
                        "Ok(js::Value::Undefined)"
                    });
                }
            }
        }
        match (self.body.is_async, self.body.is_generator) {
            _ if self.body.is_direct || self.body.is_started => start + &run,
            (false, false) => format!("{start}{run}"),
            // An error in an async function's parameters rejects its promise.
            (true, false) => format!(
                "let own_call = call.to_owned(); js::async_function_start(move |coroutine| async move {{ let call = own_call.borrow(); {start}{run} }})"
            ),
            (is_async, true) => {
                let begin = if is_async {
                    "async_generator_start"
                } else {
                    "generator_start"
                };
                let captures = self.capture_list() + &self.own_this();
                format!(
                    "{start} js::{begin}(call, {{ let own_call = call.to_owned(); move |coroutine| async move {{ let call = own_call.borrow(); {captures}{run} }} }})"
                )
            }
        }
    }

    /// Whether a function's statements obviously don't complete normally.
    pub(super) fn is_left(statements: &[Statement<'a>]) -> bool {
        let last = statements.last();
        let leaves = |it: &_| {
            matches!(
                it,
                Statement::ReturnStatement(_) | Statement::ThrowStatement(_)
            ) || crate::tail_calls::is_loop(it)
        };
        last.is_some_and(leaves) && !Self::has_using(statements)
    }

    /// The bindings, values and instances among what a function made here captures.
    fn captured_parts(&self, captures: &[Capture]) -> [Vec<Capture>; 3] {
        let (instances, others): (Vec<Capture>, Vec<Capture>) = captures
            .iter()
            .partition(|capture| self.captured_instance(**capture).is_some());
        let (values, bindings) = others
            .into_iter()
            .partition(|capture| self.is_fixed(*capture));
        [bindings, values, instances]
    }

    /// The Rust variable that holds the active function, whose own variable has this name.
    fn own_function(&self, name: &str) -> String {
        self.temporary(&format!("itself_{name}"))
    }

    /// `let [a, b] = call.captures();`
    fn capture_list(&self) -> String {
        let frame = &self.module.analysis.frames[self.frame.0];
        let captures = &frame.captures;
        let mut list = String::new();
        if let Some(symbol) = frame.itself {
            let name = self.captured_name(Capture::Symbol(symbol));
            let own = self.own_function(&name);
            let _ = writeln!(
                list,
                "let {own} = js::Value::from(call.function); let {name} = &{own};"
            );
        }
        // A function on the stack finds them there.
        if captures.is_empty() || self.body.is_direct || self.body.is_passed {
            return list;
        }
        if let Some(of) = self.holders.get(&self.frame) {
            for capture in captures.iter().filter(|it| self.is_itself(**it, *of)) {
                let _ = writeln!(list, "let {} = call;", self.captured_name(*capture));
            }
            let held = self.held[of].iter();
            for it in held.filter(|it| captures.contains(&it.capture)) {
                let name = self.captured_name(it.capture);
                let reference = if it.is_copied { "" } else { "&" };
                let _ = writeln!(list, "let {name} = {reference}call.{};", it.field);
            }
            return list;
        }
        let parts = self.captured_parts(captures);
        for (all, method) in parts.into_iter().zip(["captures", "values", "instances"]) {
            if !all.is_empty() {
                let names = all.into_iter().map(|it| self.captured_name(it));
                let names: Vec<String> = names.collect();
                let _ = writeln!(list, "let [{}] = call.{method}();", names.join(", "));
            }
        }
        for capture in captures {
            if let Some(ty) = self.captured_instance(*capture) {
                let name = self.captured_name(*capture);
                let method = if ty.is_nullable {
                    "nullable"
                } else {
                    "instance"
                };
                let of = self.type_name(ty.of);
                let _ = writeln!(list, "let {name} = &*{name}.{method}::<{of}>();");
                continue;
            }
            if let Capture::Symbol(symbol) = capture
                && let Some(variable) = self.variable(*symbol)
                && variable.storage == Storage::Fixed
                && variable.ty != Type::Any
            {
                let name = self.captured_name(*capture);
                let value = match variable.ty {
                    Type::Number => format!("js::known_number({name})"),
                    Type::Boolean => format!("js::known_boolean({name})"),
                    Type::String => format!("js::known_string({name})"),
                    ty @ (Type::OptionalString | Type::BuiltIn(_)) => {
                        format!("&{}", Ex::reference(name.clone()).represented_as(ty))
                    }
                    ty => Ex::reference(name.clone()).represented_as(ty),
                };
                let _ = writeln!(list, "let {name} = {value};");
            }
        }
        list
    }

    /// The variable for `this`, if functions capture its value.
    pub(super) fn own_this(&self) -> String {
        let frame = &self.module.analysis.frames[self.frame.0];
        // It is a parameter of a method that is called directly.
        let is_used = frame.lends_this || frame.shared.contains(&Capture::This);
        let has_own = is_used && self.body.receiver.is_none();
        if has_own && self.is_fixed(Capture::This) {
            "let this = call.this;\n".to_owned()
        } else {
            String::new()
        }
    }

    /// What a function sets up before its parameters.
    fn prologue(&mut self, own_name: Option<SymbolId>, out: &mut String) {
        let frame = &self.module.analysis.frames[self.frame.0];
        if frame.is_sloppy && frame.uses_this && frame.kind != FrameKind::Arrow {
            out.push_str(
                "let own_this = js::sloppy::this_value(call.this); let call = &call.with_this(&own_this);\n",
            );
        }
        out.push_str(&self.capture_list());
        if frame.is_derived_constructor && self.body.receiver.is_none() {
            let kind = if frame.shared.contains(&Capture::This) {
                "Binding::uninitialized"
            } else {
                "OwnThis::new"
            };
            let _ = writeln!(out, "let this = js::{kind}();");
        }
        if frame.uses_argument_count && !self.body.is_counted {
            out.push_str("let argument_count = call.argument_count();\n");
        }
        out.push_str(&self.own_this());
        for shared in &frame.shared {
            let (name, value) = match shared {
                Capture::This if self.is_fixed(Capture::This) => continue,
                Capture::This if self.receiver_of(self.frame).is_some() => {
                    // Functions among the arguments of `super(…)` can hold it already.
                    out.push_str("let own_this = this; let this = js::Binding::uninitialized();\n");
                    continue;
                }
                Capture::NewTarget => ("new_target", "call.new_target()"),
                Capture::HomeObject => ("home_object", "call.home_object()"),
                Capture::ActiveFunction => ("active_function", "call.function.into()"),
                _ => continue,
            };
            let _ = writeln!(out, "let {name} = js::Binding::new({value});");
        }
        if let Some(symbol) = own_name
            && !self.module.scoping.symbol_is_unused(symbol)
        {
            let name = self.name(Capture::Symbol(symbol));
            let _ = match self.variable(symbol).map(|variable| variable.storage) {
                Some(Storage::Shared) => {
                    writeln!(out, "let {name} = js::Binding::new(call.function.into());")
                }
                _ => writeln!(out, "let {name} = js::Value::from(call.function);"),
            };
        }
    }

    /// `arguments`, which sloppy code ties to the parameters.
    fn create_arguments(&self, out: &mut String) {
        let frame = &self.module.analysis.frames[self.frame.0];
        if !frame.uses_arguments {
            return;
        }
        let object = self.arguments_object();
        let _ = if frame.shared.contains(&Capture::Arguments) {
            writeln!(out, "let arguments = js::Binding::new({object}.into());")
        } else {
            writeln!(out, "let arguments = js::Value::Object({object});")
        };
    }

    /// Code that makes the object.
    pub(super) fn arguments_object(&self) -> String {
        let frame = &self.module.analysis.frames[self.frame.0];
        if frame.is_sloppy && frame.has_simple_parameters {
            let mapped = frame.mapped.iter().map(|symbol| match symbol {
                Some(symbol) => format!("Some(&{})", self.name(Capture::Symbol(*symbol))),
                None => "None".to_owned(),
            });
            format!(
                "js::sloppy::create_mapped_arguments_object(call.function, call.arguments, &[{}])",
                mapped.collect::<Vec<_>>().join(", ")
            )
        } else {
            "js::create_unmapped_arguments_object(call.arguments)".to_owned()
        }
    }

    fn parameters(&mut self, params: &FormalParameters<'a>, out: &mut String) {
        let rest = params.rest.iter().map(|rest| &rest.rest.argument);
        for pattern in params
            .items
            .iter()
            .map(|item| &item.pattern)
            .chain(rest.clone())
        {
            for id in pattern.get_binding_identifiers() {
                if let Some(symbol) = id.symbol_id.get() {
                    self.declare_early(symbol, out);
                }
            }
        }
        for (index, item) in params.items.iter().enumerate() {
            let mut value = Ex::value(format!("call.argument({index})"));
            if let oxc_ast::ast::BindingPattern::BindingIdentifier(id) = &item.pattern {
                if item.initializer.is_none()
                    && id
                        .symbol_id
                        .get()
                        .is_some_and(|symbol| self.module.scoping.symbol_is_unused(symbol))
                {
                    continue;
                }
                if item.initializer.is_none()
                    && let Some(symbol) = id.symbol_id.get()
                    && self.is_borrowed_parameter(symbol)
                {
                    self.borrowed.insert(symbol);
                    let name = self.name(Capture::Symbol(symbol));
                    let _ = writeln!(out, "let {name} = call.borrowed({index});");
                    continue;
                }
                value = Ex::reference(format!("call.borrowed({index})"));
                if let Some(default) = &item.initializer {
                    let key = format!("js::key!({})", quote(&id.name));
                    value = self.with_default(&value, default, &key);
                }
            } else if let Some(default) = &item.initializer {
                value = self.with_default(&value, default, "js::key!(\"\")");
            }
            self.destructured = Destructured::Parameter;
            self.bind(&item.pattern, &value, out);
        }
        for rest in rest {
            if let Some(name) = self.rest_slice(rest) {
                let _ = writeln!(out, "let {name} = call.rest_slice({});", params.items.len());
                continue;
            }
            let value = Ex::value(format!("call.rest({})", params.items.len()));
            self.bind(rest, &value, out);
        }
    }

    /// The name of a rest parameter that is a reference to the arguments, see `slices`.
    fn rest_slice(&self, rest: &oxc_ast::ast::BindingPattern<'a>) -> Option<String> {
        let symbol = rest.get_binding_identifier()?.symbol_id.get()?;
        let is_slice = self.module.analysis.slices.contains(&symbol);
        is_slice.then(|| self.name(Capture::Symbol(symbol)))
    }

    /// Whether a parameter can be a reference to the argument, which lasts as long as the call.
    fn is_borrowed_parameter(&self, symbol: SymbolId) -> bool {
        let scoping = &self.module.scoping;
        self.variable(symbol)
            .is_some_and(|it| it.is_held() && it.stored() == Type::Any && !it.is_checked)
            // A generator's body runs after the call.
            && !self.body.is_generator
            && !scoping.symbol_is_mutated(symbol)
            && scoping.symbol_redeclarations(symbol).is_empty()
    }

    /// Makes a binding that functions use before its declaration runs.
    pub(super) fn declare_early(&self, symbol: SymbolId, out: &mut String) {
        if self
            .variable(symbol)
            .is_some_and(|variable| variable.is_early && variable.storage == Storage::Shared)
            && !self.is_slot(symbol)
        {
            let name = self.name(Capture::Symbol(symbol));
            let _ = writeln!(out, "let {name} = js::Binding::uninitialized();");
        }
    }

    /// Gives the variable of a class that was a `var` its first value, if anything may read that.
    fn start_as_undefined(&self, symbol: SymbolId, out: &mut String, statics: Option<&mut String>) {
        let Some(variable) = self.variable(symbol) else {
            return;
        };
        if !variable.is_checked && !self.cyclic.contains(&self.module.id) {
            return;
        }
        let name = self.name(Capture::Symbol(symbol));
        let out = match variable.storage {
            Storage::Static => statics.unwrap_or(out),
            Storage::Shared => out,
            _ => return,
        };
        let _ = writeln!(out, "{name}.initialize(js::Value::Undefined);");
    }

    /// Makes the binding that several of the function's variables share.
    fn make_scope(&self, out: &mut String) {
        let Analysis {
            slots, variables, ..
        } = &self.module.analysis;
        let is_own = |symbol: &&SymbolId| variables[*symbol].frame == self.frame;
        let own: Vec<SymbolId> = slots.keys().filter(is_own).copied().collect();
        if own.is_empty() {
            return;
        }
        let scoping = &self.module.scoping;
        let is_var = |symbol: &&SymbolId| is_var(scoping.symbol_flags(**symbol));
        let vars = own.iter().filter(is_var).count();
        let name = self.name(Capture::Scope(self.frame));
        let all = own.len();
        let _ = writeln!(out, "let {name} = js::Binding::scope({vars}, {all});");
    }

    /// Declares a function's or module's `var`s. `statics` gets the code for top-level ones.
    pub(super) fn hoist_variables(&mut self, out: &mut String, statics: Option<&mut String>) {
        let mut symbols: Vec<SymbolId> = self
            .module
            .analysis
            .variables
            .iter()
            .filter(|(symbol, variable)| {
                variable.frame == self.frame && self.is_hoisted_variable(**symbol)
            })
            .map(|(symbol, _)| *symbol)
            .collect();
        symbols.sort_unstable();
        let mut unused = String::new();
        self.make_scope(out);
        let statics = statics.unwrap_or(&mut unused);
        for symbol in symbols {
            let Some(variable) = self.variable(symbol) else {
                continue;
            };
            let name = self.name(Capture::Symbol(symbol));
            if variable.storage != Storage::Fixed {
                self.kept.symbols.push(symbol);
            }
            let _ = match (variable.storage, variable.ty) {
                // One for instances is empty until its first declaration, which runs before
                // anything uses it.
                (Storage::Constant | Storage::Cell | Storage::StaticCell | Storage::Fixed, _)
                | (Storage::Static, Type::Instance(_) | Type::Mixed(_)) => Ok(()),
                (Storage::Shared, _) if self.is_slot(symbol) => Ok(()),
                (Storage::Static, _) => {
                    writeln!(statics, "{name}.initialize(js::Value::Undefined);")
                }
                (Storage::Shared, Type::Instance(_) | Type::Mixed(_)) => {
                    writeln!(out, "let {name} = js::Binding::uninitialized();")
                }
                (Storage::Shared, _) => {
                    writeln!(out, "let {name} = js::Binding::new(js::Value::Undefined);")
                }
                (Storage::Local, _) if variable.is_tag => {
                    writeln!(out, "let mut {name} = js::Tag::UNDEFINED;")
                }
                (Storage::Local, ty) if ty.is_optional() || ty.is_copied() => {
                    writeln!(out, "let mut {name} = {};", super::blank(variable.stored()))
                }
                (Storage::Local, Type::String) => {
                    writeln!(out, "let mut {name} = js::JsString::empty();")
                }
                // Its first declaration always runs before anything uses it.
                (Storage::Local, ty @ (Type::Instance(_) | Type::Mixed(_))) => {
                    writeln!(out, "let mut {name}: {};", self.representation(ty))
                }
                (Storage::Local, ty) => writeln!(out, "let mut {name} = {};", super::undefined(ty)),
            };
        }
    }

    /// Whether a variable is a `var` that is neither a parameter nor a function.
    fn is_hoisted_variable(&self, symbol: SymbolId) -> bool {
        !self
            .module
            .scoping
            .symbol_flags(symbol)
            .intersects(SymbolFlags::Function)
            && self.is_hoisted(symbol)
    }

    /// Hoists a module's variables and declarations.
    pub(super) fn hoist(
        &mut self,
        statements: &[Statement<'a>],
        out: &mut String,
        instantiate: &mut String,
    ) {
        self.hoist_variables(out, Some(instantiate));
        self.hoist_block(statements, out, Some(instantiate));
    }

    /// `BlockDeclarationInstantiation`: creates a block's functions, and the bindings they
    /// need.
    pub(super) fn hoist_block(
        &mut self,
        statements: &[Statement<'a>],
        out: &mut String,
        mut statics: Option<&mut String>,
    ) {
        let mut functions: Vec<&Function<'a>> = Vec::new();
        let mut variables = Vec::new();
        for mut statement in statements {
            while let Statement::LabeledStatement(it) = statement {
                statement = &it.body;
            }
            let mut ids = Vec::new();
            let declaration = match statement {
                Statement::ExportDeclaration(it) => Some(&it.declaration),
                statement => statement.as_declaration(),
            };
            match declaration {
                Some(Declaration::VariableDeclaration(it)) => {
                    for declarator in &it.declarations {
                        ids.extend(declarator.id.get_binding_identifiers());
                    }
                    // Some of a `var` may be as those of a `let`.
                    let is_let = |symbol| {
                        let flags = self.module.scoping.symbol_flags(symbol);
                        !flags.contains(SymbolFlags::FunctionScopedVariable)
                    };
                    ids.retain(|id| !it.kind.is_var() || id.symbol_id.get().is_some_and(is_let));
                }
                Some(Declaration::ClassDeclaration(it)) => {
                    ids.extend(&it.id);
                    let structs = &self.module.analysis.structs;
                    let class = &it.node_id.get();
                    let is_struct =
                        structs.by_class.contains_key(class) || structs.unused.contains_key(class);
                    if had_no_dead_zone(it) && !is_struct {
                        variables.extend(it.id.as_ref().and_then(|id| id.symbol_id.get()));
                    }
                }
                Some(Declaration::FunctionDeclaration(it)) => functions.push(it),
                _ => {}
            }
            if let Statement::ExportDefaultDeclaration(it) = statement {
                match &it.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(it) => functions.push(it),
                    ExportDefaultDeclarationKind::ClassDeclaration(it) => ids.extend(&it.id),
                    _ => {}
                }
            }
            for id in ids {
                if let Some(symbol) = id.symbol_id.get() {
                    self.declare_early(symbol, out);
                }
            }
        }
        for symbol in variables {
            self.start_as_undefined(symbol, out, statics.as_deref_mut());
        }
        for function in &functions {
            if let Some(symbol) = function.id.as_ref().and_then(|id| id.symbol_id.get())
                && self
                    .variable(symbol)
                    .is_some_and(|variable| variable.storage == Storage::Shared)
                && !self.is_slot(symbol)
                && self.module.analysis.needs_object(symbol)
            {
                let name = self.name(Capture::Symbol(symbol));
                let _ = writeln!(out, "let {name} = js::Binding::uninitialized();");
            }
        }
        for function in functions {
            if self.first_use(function, statements).is_none() {
                self.hoisted_function(function, out, statics.as_deref_mut());
            }
        }
    }

    /// The statement among those around a function declaration that its object is made before, if
    /// it isn't at their start.
    fn first_use(&self, it: &Function<'a>, statements: &[Statement<'a>]) -> Option<NodeId> {
        let analysis = &self.module.analysis;
        let symbol = it.id.as_ref()?.symbol_id.get()?;
        let first = *analysis.late_functions.get(&symbol)?;
        let is_here = statements.iter().any(|it| it.node_id() == first);
        (is_here && analysis.needs_object(symbol)).then_some(first)
    }

    /// The functions declared among `statements` that are made before one of them, with that.
    pub(super) fn late_functions<'s>(
        &self,
        statements: &'s [Statement<'a>],
    ) -> Vec<(NodeId, &'s Function<'a>)> {
        let functions = statements.iter().filter_map(|it| match it {
            Statement::FunctionDeclaration(it) => Some(&**it),
            _ => None,
        });
        functions
            .filter_map(|it| Some((self.first_use(it, statements)?, it)))
            .collect()
    }

    /// Creates the object of a function declaration, if it needs one.
    pub(super) fn hoisted_function(
        &mut self,
        function: &Function<'a>,
        out: &mut String,
        statics: Option<&mut String>,
    ) {
        if function.body.is_none() {
            return;
        }
        let symbol = function.id.as_ref().and_then(|id| id.symbol_id.get());
        let Some(object) = self.function_declaration(function) else {
            return;
        };
        let Some(symbol) = symbol else {
            if let Some(statics) = statics {
                let _ = writeln!(statics, "DEFAULT.initialize({object}.into());");
            }
            return;
        };
        let name = self.name(Capture::Symbol(symbol));
        let scoping = &self.module.scoping;
        let _ = match self.variable(symbol).map(|variable| variable.storage) {
            Some(Storage::Static) => {
                let out = statics.unwrap_or(&mut *out);
                writeln!(out, "{name}.initialize({object}.into());")
            }
            Some(Storage::Shared) => writeln!(out, "{name}.initialize({object}.into());"),
            // A `var` with its name could assign it.
            _ if scoping.symbol_is_unused(symbol)
                && scoping.symbol_redeclarations(symbol).is_empty() =>
            {
                Ok(())
            }
            _ => {
                self.kept.symbols.push(symbol);
                writeln!(out, "let mut {name} = js::Value::Object({object});")
            }
        };
    }

    /// The function that a call or `new` calls directly.
    pub(super) fn called(&self, call: NodeId) -> Option<(FunctionPlace, &'g Direct)> {
        let place = self.module.analysis.called(self.place, call)?;
        let function = self.graph.0[place.0].analysis.direct.get(&place.1)?;
        Some((place, function))
    }

    /// The path of an item of the module at `place`.
    pub(super) fn item(&self, place: usize, name: &str) -> String {
        if place == self.place {
            return format!("self::{name}");
        }
        format!("crate::{}::{name}", self.graph.0[place].name)
    }

    /// Code for what a direct call passes of the variables that the function captures.
    pub(super) fn passed_captures(&mut self, (place, function): FunctionPlace) -> Vec<String> {
        let analysis = &self.graph.0[place].analysis;
        let captures = &analysis.frames[analysis.frame_of[&function].0].captures;
        let mut passed = Vec::new();
        for capture in captures {
            passed.push(match capture {
                Capture::Symbol(symbol)
                    if self.variable(*symbol).is_some_and(Variable::is_held) =>
                {
                    let value = self.read(*symbol);
                    let ty = self.variable(*symbol).map_or(value.ty, Variable::stored);
                    if ty.is_copied() {
                        value.represented_as(ty)
                    } else if matches!(value.ty, Type::String | Type::OptionalString) {
                        value.string_ref()
                    } else if matches!(value.ty, Type::BuiltIn(_)) {
                        value.own_ref()
                    } else {
                        value.by_ref()
                    }
                }
                // The function has its value, and a binding that is initialised has it here.
                Capture::Symbol(symbol)
                    if analysis
                        .values
                        .contains(&(analysis.frame_of[&function], *symbol)) =>
                {
                    format!("{}.lasting()", self.captured_name(*capture))
                }
                _ if self.is_fixed(*capture) => self.captured_name(*capture),
                _ => format!("&{}", self.captured_name(*capture)),
            });
        }
        passed
    }

    /// Code for all arguments of a direct call of a function in the module at `place`.
    pub(super) fn all_passed(
        &self,
        place: usize,
        function: &Direct,
        operands: &[Ex],
    ) -> Vec<String> {
        (0..function.count())
            .map(|index| {
                let argument = if function.rest() == Some(index) {
                    let rest = operands.get(index..).unwrap_or_default();
                    let list = self.temporary("rest");
                    if self.takes_slice(place, function, index) {
                        return rest_list(rest, &list);
                    }
                    match self.graph.0[place].analysis.parameter(function, index).1 {
                        Type::Instance(ty) => self.rest_instance(ty, rest, &list),
                        _ => rest_array(rest, &list),
                    }
                } else {
                    operands.get(index).cloned().unwrap_or_else(Ex::undefined)
                };
                self.passed_to(place, function, index, &argument)
            })
            .collect()
    }

    /// Whether the parameter at `index` of a function in the module at `place` is a reference to
    /// the arguments, see `slices`.
    fn takes_slice(&self, place: usize, function: &Direct, index: usize) -> bool {
        let analysis = &self.graph.0[place].analysis;
        let symbol = function.parameters()[index];
        analysis.slices.contains(&symbol)
    }

    /// Code for an argument of a direct call of a function in the module at `place`.
    pub(super) fn passed_to(
        &self,
        place: usize,
        function: &Direct,
        index: usize,
        argument: &Ex,
    ) -> String {
        let analysis = &self.graph.0[place].analysis;
        let (symbol, ty) = analysis.parameter(function, index);
        let source = || {
            let name = self.graph.0[place].scoping.symbol_name(symbol);
            quote(crate::declared::untyped_name(name))
        };
        if let Type::Instance(to) = ty
            && analysis.on_stack.parameters.contains(&symbol)
        {
            let name = self.type_name(to.of);
            return match argument.ty {
                _ if argument.is_closure => argument.by_ref(),
                Type::Instance(it) if it.is_nullable => {
                    format!("&{name}::called({}, {})", argument.by_ref(), source())
                }
                Type::Instance(_) => format!("&{}.closure()", argument.operand()),
                _ if self.structure(to.of).0.is_foreign => {
                    format!(
                        "&{name}::foreign_closure({}, {})",
                        argument.by_ref(),
                        source()
                    )
                }
                _ => {
                    let argument = argument.represented_as(ty);
                    format!("&{name}::called(&{argument}, {})", source())
                }
            };
        }
        let argument = &self.as_function(argument, ty);
        if analysis.by_reference.contains(&symbol) {
            match (ty, argument.ty) {
                (Type::Instance(to), Type::Instance(from)) if to == from => argument.by_ref(),
                (Type::Mixed(to), Type::Mixed(from)) if to == from => argument.by_ref(),
                (Type::BuiltIn(to), Type::BuiltIn(from)) if to == from => argument.own_ref(),
                (Type::Instance(to), Type::Instance(_))
                    if argument.kind != Kind::Owned && !(to.is_nullable && to.of.is_small()) =>
                {
                    let convert = if to.is_nullable {
                        "as_nullable"
                    } else {
                        "known_ref"
                    };
                    format!("{}.{convert}()", argument.operand())
                }
                (Type::String, Type::String)
                    if place == self.place
                        && !function.is_coroutine()
                        && self.looks_only_at(symbol) =>
                {
                    argument.looked_ref()
                }
                (Type::String, Type::String) | (Type::OptionalString, Type::OptionalString) => {
                    argument.string_ref()
                }
                (
                    Type::Instance(_) | Type::Mixed(_) | Type::OptionalString | Type::BuiltIn(_),
                    _,
                ) => {
                    format!("&{}", argument.represented_as(ty))
                }
                (Type::String, _) => {
                    format!(
                        "js::known_string({})",
                        argument.clone().mixed_handed().by_ref()
                    )
                }
                _ => argument.clone().mixed_handed().by_ref(),
            }
        } else {
            argument.represented_as(ty)
        }
    }

    /// The Rust type of a direct function's parameter.
    fn parameter_type(&self, ty: Type, is_reference: bool) -> String {
        let reference = if is_reference { "&" } else { "" };
        format!("{reference}{}", self.representation(ty))
    }

    /// The Rust types of a direct function's parameters.
    pub(super) fn parameter_types(&self, function: &Direct) -> Vec<String> {
        self.parameter_types_of(self.place, function)
    }

    /// The Rust types of the parameters of a direct function in the module at `place`.
    pub(super) fn parameter_types_of(&self, place: usize, function: &Direct) -> Vec<String> {
        let analysis = &self.graph.0[place].analysis;
        (0..function.count())
            .map(|index| {
                if self.takes_slice(place, function, index) {
                    return SLICE.to_owned();
                }
                let (symbol, ty) = analysis.parameter(function, index);
                if analysis.on_stack.parameters.contains(&symbol) {
                    return self.callable_type(place, symbol, ty);
                }
                self.parameter_type(ty, analysis.by_reference.contains(&symbol))
            })
            .collect()
    }

    /// Lowers a function that direct calls call.
    /// `receiver` is the type of a method's `this`.
    pub(super) fn direct_function(&mut self, it: &Function<'a>, function: &Direct, receiver: Type) {
        let statements = it.body.as_ref().map_or(&[][..], |body| &body.statements);
        let code = Code::Statements(statements);
        self.direct_code(it.node_id.get(), code, function, receiver);
    }

    /// Lowers the function that a variable is declared with, if that is only called directly.
    pub(super) fn local_function(&mut self, it: &Expression<'a>) -> bool {
        let it = nameless(it);
        let id = it.node_id();
        let function = self.module.analysis.direct.get(&id);
        let function = function.filter(|it| !it.is_value() && !it.needs_object);
        let (Some(function), Some(code)) = (function, Code::of(it)) else {
            return false;
        };
        self.direct_code(id, code, function, Type::Any);
        true
    }

    fn direct_code(&mut self, id: NodeId, code: Code<'_, 'a>, function: &Direct, receiver: Type) {
        if self.is_copying {
            return;
        }
        let place = (self.place, id);
        let generators = &self.names.generators;
        let runs_loop = generators.running.contains(&place);
        if runs_loop {
            self.direct_copy(id, code, function, receiver, CopyKind::Loop);
        }
        // One that nothing uses has code too, for the errors in it.
        let is_plain = !runs_loop || generators.suspending.contains(&place);
        let names = self.names;
        let Some(writer) = names.writers[self.place].get(&id) else {
            if is_plain {
                self.direct_copy(id, code, function, receiver, CopyKind::Plain);
            }
            return;
        };
        // How its variables are held is found out anew.
        let (borrowed, units) = (self.borrowed.clone(), self.units.clone());
        self.direct_copy(id, code, function, receiver, CopyKind::Plain);
        (self.borrowed, self.units) = (borrowed, units);
        self.text_variables.clone_from(&writer.variables);
        self.is_copying = true;
        self.direct_copy(id, code, function, receiver, CopyKind::Writer);
        self.is_copying = false;
        self.text_variables.clear();
    }

    /// Lowers one that direct calls call.
    fn direct_copy(
        &mut self,
        id: NodeId,
        code: Code<'_, 'a>,
        function: &Direct,
        receiver: Type,
        kind: CopyKind,
    ) {
        let is_writer = kind == CopyKind::Writer;
        let runs_loop = kind == CopyKind::Loop;
        let analysis = &self.module.analysis;
        let frame = analysis.frame_of[&id];
        let body = Body {
            returns: function.result(),
            is_async: function.is_async() || function.is_async_generator(),
            is_generator: function.is_generator(),
            gives_task: function.passes().is_some(),
            yields: if runs_loop {
                self.given((self.place, id), function)
            } else {
                function.yields()
            },
            runs_loop,
            is_recursive: runs_loop && self.names.recursive.contains(&(self.place, id)),
            receiver: function.is_method().then_some(receiver),
            is_direct: true,
            makes: self.makers.get(&id).copied(),
            is_joined: is_writer,
            is_writer,
            ..Body::PLAIN
        };
        let mut signature = Vec::new();
        let mut types = Vec::new();
        let earlier_items = self.items.len();
        if function.is_method() {
            types.push(format!("&{}", self.representation(receiver)));
            signature.push(format!("this: {}", types[0]));
        }
        let code = self.in_function(frame, body, |this| {
            let mut out = String::new();
            for capture in &analysis.frames[frame.0].captures {
                let name = this.captured_name(*capture);
                let ty = this.captured_type(*capture);
                signature.push(format!("{name}: {ty}"));
                types.push(ty);
            }
            for index in 0..function.count() {
                let (symbol, ty) = analysis.parameter(function, index);
                if this.takes_slice(this.place, function, index) {
                    let name = this.name(Capture::Symbol(symbol));
                    signature.push(format!("{name}: {SLICE}"));
                    types.push(SLICE.to_owned());
                    continue;
                }
                let is_reference = analysis.by_reference.contains(&symbol);
                let representation = if analysis.on_stack.parameters.contains(&symbol) {
                    this.callable_type(this.place, symbol, ty)
                } else {
                    this.parameter_type(ty, is_reference)
                };
                types.push(representation.clone());
                let is_local = this.variable(symbol).is_some_and(Variable::is_held);
                if is_local {
                    let name = this.name(Capture::Symbol(symbol));
                    let mutable = if this.module.scoping.symbol_is_mutated(symbol) {
                        "mut "
                    } else {
                        ""
                    };
                    signature.push(format!("{mutable}{name}: {representation}"));
                    this.kept.symbols.push(symbol);
                    continue;
                }
                let name = this.temporary(&format!("argument_{index}"));
                let value = if is_reference {
                    Ex::reference(name.clone())
                } else {
                    Ex::value(name.clone())
                };
                let value = match ty {
                    Type::Integer | Type::OptionalInteger | Type::Tag | Type::OptionalTag => {
                        returned(ty, name.clone())
                    }
                    _ => Ex { ty, ..value },
                };
                this.declare_early(symbol, &mut out);
                this.declare(symbol, &value, &mut out);
                signature.push(format!("{name}: {representation}"));
            }
            let code = this.code(None, None, code);
            if code.contains("returned = Some(") {
                let ty = this.representation(function.result());
                let _ = write!(out, "let mut returned: ::std::option::Option<{ty}> = None;");
            }
            out.push_str(&code);
            out
        });
        let name = self.names.direct[self.place][&id].clone();
        let returns = match function.result() {
            _ if function.passes().is_some() => {
                let ty = self.task_type((self.place, id));
                format!("<js::Task<{}>>", self.representation(ty))
            }
            Type::Any | Type::Unknown => String::new(),
            ty => format!("<{}>", self.representation(ty)),
        };
        let place = (self.place, id);
        let public = if self.names.shared.contains(&place) {
            "pub "
        } else {
            ""
        };
        if function.is_coroutine() {
            let signature = signature.join(", ");
            if runs_loop {
                let is_recursive = self.names.recursive.contains(&place);
                let ty = self.given(place, function);
                self.loop_function((&name, public), ty, is_recursive, (&signature, &code));
                return;
            }
            let yields = self.yields_parameter(function, "");
            // One that is told to return completes with that.
            let completion = if function.is_generator() {
                "js::StatementCompletion<js::Value>".to_owned()
            } else {
                format!("js::Completion{returns}")
            };
            let _ = write!(
                self.items,
                "\n{public}async fn {name}(coroutine: &js::Coroutine, {yields}{signature}) -> {completion} {{ {code} }}\n",
            );
            let suspends = code.contains("coroutine");
            self.starting_function(id, &name, public, &types, function, suspends);
            return;
        }
        if is_writer {
            // Its closures and objects have the functions that the first copy made.
            let items = self.items.split_off(earlier_items);
            let is_whole = self.items.contains(&items)
                // It returns from a Rust closure, or keeps what it returns.
                && !code.contains("js::Abrupt")
                && !code.contains("returned");
            self.writer_function(id, &signature, public, is_whole.then_some(code));
            return;
        }
        if function.passes().is_some() {
            self.object_function((self.place, id), &name, public, &types);
        }
        // `infallible` takes the check away where the function can't run again.
        let depth = "let _depth = js::Depth::enter()?;";
        let _ = write!(
            self.items,
            "\n{public}fn {name}({}) -> js::Completion{returns} {{ {depth} {code} }}\n",
            signature.join(", ")
        );
    }

    /// The copy of a function that adds what it returns to a text.
    fn writer_function(
        &mut self,
        id: NodeId,
        signature: &[String],
        public: &str,
        code: Option<String>,
    ) {
        let writer = &self.names.writers[self.place][&id].name;
        let mut code = code.unwrap_or_else(|| {
            let names = signature.iter().filter_map(|it| it.split_once(':'));
            let names = names.map(|(name, _)| name.trim_start_matches("mut "));
            let arguments: Vec<&str> = names.collect();
            let result = self.module.analysis.direct[&id].result();
            let part = if result == Type::String {
                "text"
            } else {
                "optional"
            };
            format!(
                "let text = self::{}({})?; joined_text.concat(&[js::Part::{part}(&text)]); Ok(())",
                self.names.direct[self.place][&id],
                arguments.join(", ")
            )
        });
        if code.contains("text_start") {
            code.insert_str(0, "let text_start = joined_text.mark(); ");
        }
        let depth = "let _depth = js::Depth::enter()?;";
        let mut signature = signature.to_vec();
        signature.push("joined_text: &mut js::TextWriter".to_owned());
        let _ = write!(
            self.items,
            "\n{public}fn {writer}({}) -> js::Completion<()> {{ {depth} {code} }}\n",
            signature.join(", ")
        );
    }

    /// Lowers a function that makes an instance of a class and calls its constructor directly.
    pub(super) fn direct_new_function(&mut self, id: NodeId, function: &Direct) {
        let mut signature = vec!["class: &js::Value".to_owned()];
        let mut arguments = vec!["this".to_owned()];
        for (index, representation) in self.parameter_types(function).into_iter().enumerate() {
            signature.push(format!("argument_{index}: {representation}"));
            arguments.push(format!("argument_{index}"));
        }
        let (name, constructor) = (&self.new_names[&id], &self.names.direct[self.place][&id]);
        let code = if self.makers.contains_key(&id) {
            "class".clone_into(&mut arguments[0]);
            format!("self::{constructor}({})", arguments.join(", "))
        } else {
            let arguments = arguments.join(", ");
            format!("js::construct_with(class, |this| self::{constructor}({arguments}))")
        };
        let _ = write!(
            self.items,
            "\nfn {name}({}) -> js::Completion {{ {code} }}\n",
            signature.join(", ")
        );
    }

    /// What the code of a function's object passes to the function that direct calls call.
    pub(super) fn passed_from_call(&self, place: usize, function: &Direct, index: usize) -> String {
        if self.takes_slice(place, function, index) {
            return format!("call.rest_slice({index})");
        }
        let argument = if function.rest() == Some(index) {
            match self.graph.0[place].analysis.parameter(function, index).1 {
                Type::Instance(ty) => self.rest_from_call(ty, index),
                _ => Ex::value(format!("call.rest({index})")),
            }
        } else {
            Ex::reference(format!("call.borrowed({index})"))
        };
        self.passed_to(place, function, index, &argument)
    }

    /// The body of the object of a function that direct calls call too.
    /// `this` is code for the argument that a method gets for that.
    pub(super) fn direct_object_code(&self, id: NodeId, function: &Direct, this: &str) -> String {
        let name = &self.names.direct[self.place][&id];
        let mut arguments = Vec::new();
        if function.is_method() {
            arguments.push(this.to_owned());
        }
        for index in 0..function.count() {
            arguments.push(self.passed_from_call(self.place, function, index));
        }
        let arguments = arguments.join(", ");
        if function.is_coroutine() || function.passes().is_some() {
            return format!("self::{name}_start({arguments})");
        }
        let call = format!("self::{name}({arguments})");
        match function.result() {
            Type::Any | Type::Unknown => call,
            ty => format!("Ok({})", returned(ty, format!("{call}?")).handed().owned()),
        }
    }

    /// Code for the object of a function that direct calls call too. `key` is code for its name.
    fn direct_object(&mut self, it: &Function<'a>, function: &Direct, key: &str) -> String {
        let id = it.node_id.get();
        let call = self.direct_object_code(id, function, "call.this");
        let function = self.create(
            self.module.analysis.frame_of[&id],
            function_kind(it, function.is_method()),
            key,
            &it.params,
            &format!("|call| {call}"),
        );
        self.with_source(function, self.function_span(it.node_id.get(), it.span))
    }

    /// Lowers a function declaration. A top-level one becomes a Rust function. Returns code for
    /// its object, if something needs that.
    fn function_declaration(&mut self, it: &Function<'a>) -> Option<String> {
        if let Some(function) = self.module.analysis.direct.get(&it.node_id.get()) {
            self.direct_function(it, function, Type::Any);
            let key = format!("js::key!({})", quote(function_name(&function.name)));
            return function
                .needs_object
                .then(|| self.direct_object(it, function, &key));
        }
        if self.frame != PROGRAM {
            return Some(self.function(it, "js::key!(\"default\")", false));
        }
        let (js_name, key) = match &it.id {
            Some(id) => {
                let name = quote(function_name(&id.name));
                (id.name.as_str(), format!("js::key!({name})"))
            }
            None => ("default", "js::key!(\"default\")".to_owned()),
        };
        let name = self.item_names.variable(js_name);
        let kind = self.constructor_kind(it, function_kind(it, false));
        let (frame, code) = self.function_code(it, false);
        let _ = write!(
            self.items,
            "\nfn {name}(call: &js::Call<'_>) -> js::Completion {{ {code} }}\n"
        );
        // A variable of a block can have the same name where it is created.
        let mut variables = self.module.analysis.frames[PROGRAM.0].names.values();
        let code = if variables.any(|variable| *variable == name) {
            format!("self::{name}")
        } else {
            name
        };
        let function = self.create(frame, kind, &key, &it.params, &code);
        Some(self.with_source(function, it.span))
    }
}

/// The Rust type of a rest parameter that is a reference to the arguments.
const SLICE: &str = "&[js::Value]";

pub(super) fn function_kind(it: &Function<'_>, is_method: bool) -> &'static str {
    match (it.r#async, it.generator) {
        (true, true) => "AsyncGenerator",
        (true, false) => "Async",
        (false, true) => "Generator",
        (false, false) if is_method => "Method",
        (false, false) => "Normal",
    }
}

/// `ExpectedArgumentCount`: the function's `length`.
pub(super) fn length(params: &FormalParameters<'_>) -> usize {
    params
        .items
        .iter()
        .take_while(|item| {
            item.initializer.is_none()
                && !crate::patterns::had_default(&item.pattern)
                && !crate::forwards::is_forwarded(&item.pattern)
        })
        .count()
}

/// The names of the Rust functions that direct calls call, and of those that make an instance
/// and call its constructor. `names` are the module's, without any so far.
pub(super) fn direct_names(
    analysis: &Analysis,
    names: &mut Names,
) -> (FxHashMap<NodeId, String>, FxHashMap<NodeId, String>) {
    let functions = analysis.direct.iter();
    let mut functions: Vec<_> = functions
        .filter(|(_, it)| !it.is_callback() && !it.is_value())
        .collect();
    functions.sort_unstable_by_key(|(id, _)| **id);
    let (mut direct, mut new) = (FxHashMap::default(), FxHashMap::default());
    for (id, function) in functions {
        let name = names.variable(&format!("{}_direct", function.name));
        if function.is_coroutine() || function.passes().is_some() {
            names.variable(&format!("{name}_start"));
        }
        direct.insert(*id, name);
        if function.is_constructor {
            let class = function.name.trim_end_matches(" constructor");
            new.insert(*id, names.variable(&format!("{class}_new")));
        }
    }
    (direct, new)
}

/// The array for a rest parameter. `list` is a name for a temporary.
fn rest_array(operands: &[Ex], list: &str) -> Ex {
    if let [operand] = operands
        && operand.is_spread
        && !operand.is_slice
    {
        return operand.clone();
    }
    let values = operands.iter().map(|it| it.clone().handed().owned());
    if !operands.iter().any(|it| it.is_spread) {
        let values: Vec<_> = values.collect();
        let values = values.join(", ");
        return Ex::value(format!(
            "js::Value::Object(js::create_array_from_list([{values}]))"
        ));
    }
    let list = extended(operands, list);
    Ex::value(format!(
        "js::Value::Object(js::create_array_from_list({list}))"
    ))
}

/// The arguments for a rest parameter that is a reference to them.
fn rest_list(operands: &[Ex], list: &str) -> String {
    match operands {
        [operand] if operand.is_slice => operand.code.clone(),
        [] => "&[]".to_owned(),
        _ if operands.iter().any(|it| it.is_spread) => {
            format!("&{}", extended(operands, list))
        }
        _ => {
            let values = operands.iter().map(|it| it.clone().handed().by_ref());
            let values: Vec<_> = values.collect();
            format!("&js::Lent::new([{}])", values.join(", "))
        }
    }
}

/// A `Vec` of values of which some are spread.
fn extended(operands: &[Ex], list: &str) -> String {
    let mut code = format!("{{ let mut {list} = ::std::vec::Vec::new();");
    for operand in operands {
        let value = operand.clone().handed().owned();
        let _ = if operand.is_slice {
            write!(code, "{list}.extend({value}.iter().cloned());")
        } else if operand.is_spread {
            write!(
                code,
                "{list}.extend(js::create_list_from_array_like(&{value})?);"
            )
        } else {
            write!(code, "{list}.push({value});")
        };
    }
    let _ = write!(code, "{list} }}");
    code
}

/// The kind of a function, where sloppy code has one of its own.
fn sloppy_kind(is_sloppy: bool, kind: &str) -> &str {
    if is_sloppy && kind == "Normal" {
        "Sloppy"
    } else {
        kind
    }
}
