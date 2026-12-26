//! Expressions.

use std::fmt::Write as _;

use oxc_ast::ast::{
    Argument, ArrayExpressionElement, BinaryExpression, CallExpression, Expression,
    IdentifierReference, LogicalExpression, NewExpression, ObjectExpression, ObjectPropertyKind,
    PropertyKey, StaticMemberExpression, TemplateLiteral, UnaryExpression,
};
use oxc_span::GetSpan as _;
use oxc_str::JSStr;
use oxc_syntax::operator::{BinaryOperator, LogicalOperator, UnaryOperator};
use rustc_hash::FxHashSet;
use trioxide_common::Span;
use trioxide_wasm::AbiType;

use super::{Binding, Builtin, Lowered, Lowerer, NumericFn, unsupported};
use crate::value::{Format, Nullish, Precedence, Type, Value, quote};

/// Response headers that change how a message is framed or the connection is used, which the
/// runtime decides.
const CONNECTION_HEADERS: &[&str] = &[
    "connection",
    "date",
    "keep-alive",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

impl<'a> Lowerer<'a> {
    pub(super) fn expression(&mut self, expression: &'a Expression<'a>) -> Lowered<Value> {
        // Assertions (`!`, `as`) change nothing: types come from what the code does.
        match expression.get_inner_expression() {
            Expression::NumericLiteral(literal) => Ok(number(literal.value)),
            Expression::BooleanLiteral(literal) => {
                Ok(Value::new(literal.value.to_string(), Type::Boolean))
            }
            Expression::StringLiteral(literal) => match literal.value.as_str() {
                Some(text) => Ok(Value::string_literal(text)),
                None => unsupported(literal.span, "lone surrogates aren't supported"),
            },
            Expression::TemplateLiteral(template) => self.template(template),
            Expression::Identifier(id) => self.identifier(id),
            Expression::BinaryExpression(binary) => self.binary_expression(binary),
            Expression::LogicalExpression(logical) => self.logical(logical),
            Expression::UnaryExpression(unary) => self.unary(unary),
            Expression::ConditionalExpression(conditional) => {
                let test = self.condition(&conditional.test)?;
                let consequent = self.expression(&conditional.consequent)?;
                let alternate = self.expression(&conditional.alternate)?;
                if consequent.ty != alternate.ty {
                    return unsupported(
                        conditional.span,
                        format!(
                            "this is either {} or {}; both must have the same type",
                            consequent.ty.js(),
                            alternate.ty.js()
                        ),
                    );
                }
                Ok(Value::with(
                    format!(
                        "if {} {{ {} }} else {{ {} }}",
                        test.operand(Precedence::Block),
                        consequent.owned(),
                        alternate.owned()
                    ),
                    consequent.ty,
                    Precedence::Block,
                ))
            }
            Expression::StaticMemberExpression(member) => self.member(member),
            Expression::CallExpression(call) => self.call(call, false),
            Expression::NewExpression(new) => self.new_url(new),
            Expression::AwaitExpression(awaited) => {
                if !self.context.is_async {
                    return unsupported(awaited.span, "top-level await isn't supported");
                }
                match awaited.argument.get_inner_expression() {
                    Expression::CallExpression(call) => self.call(call, true),
                    other => unsupported(other.span(), "only a call can be awaited"),
                }
            }
            Expression::ChainExpression(chain) => {
                unsupported(chain.span, "optional chaining isn't supported")
            }
            Expression::NullLiteral(literal) => unsupported(
                literal.span,
                "`null` is only supported in comparisons with `===` and `!==`",
            ),
            Expression::ObjectExpression(object) => unsupported(
                object.span,
                "objects are only supported as the argument of `JSON.stringify` and the headers \
                 of `writeHead`",
            ),
            Expression::AssignmentExpression(_) | Expression::UpdateExpression(_) => unsupported(
                expression.span(),
                "assignments are only supported as statements",
            ),
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
                unsupported(
                    expression.span(),
                    "functions are only supported as declarations and as the arguments of \
                     `createServer` and `listen`",
                )
            }
            other => unsupported(other.span(), "this expression isn't supported"),
        }
    }

    /// An expression that must have type `ty`.
    pub(super) fn typed(&mut self, expression: &'a Expression<'a>, ty: Type) -> Lowered<Value> {
        let value = self.expression(expression)?;
        if value.ty == ty {
            return Ok(value);
        }
        let hint = match (value.ty, ty) {
            (Type::MaybeString(_), Type::String) => "; give a default with `??`",
            (Type::String, Type::Number) => "; convert it with `Number(…)`",
            (_, Type::String) => "; convert it with `String(…)`",
            _ => "",
        };
        unsupported(
            expression.span(),
            format!("this is {}, not {}{hint}", value.ty.js(), ty.js()),
        )
    }

    /// `ToBoolean` of an expression.
    pub(super) fn condition(&mut self, expression: &'a Expression<'a>) -> Lowered<Value> {
        match expression.get_inner_expression() {
            Expression::LogicalExpression(logical)
                if logical.operator != LogicalOperator::Coalesce =>
            {
                let left = self.condition(&logical.left)?;
                let right = self.condition(&logical.right)?;
                return Ok(connect(logical.operator, &left, &right));
            }
            Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::LogicalNot => {
                let operand = self.condition(&unary.argument)?;
                return Ok(not(&operand));
            }
            _ => {}
        }
        let value = self.expression(expression)?;
        Ok(match value.ty {
            Type::Boolean => value,
            Type::Number => Value::new(
                format!("node::truthy_number({})", value.owned()),
                Type::Boolean,
            ),
            Type::String => Value::with(
                format!("!{}.is_empty()", value.receiver()),
                Type::Boolean,
                Precedence::Unary,
            ),
            Type::MaybeString(_) => Value::new(
                format!(
                    "{}.as_deref().is_some_and(|it| !it.is_empty())",
                    value.receiver()
                ),
                Type::Boolean,
            ),
            Type::Void => return unsupported(expression.span(), "this has no value"),
            Type::Request | Type::Response | Type::Url | Type::Chunk => {
                return unsupported(expression.span(), "this is always true");
            }
        })
    }

    pub(super) fn identifier(&self, id: &IdentifierReference<'a>) -> Lowered<Value> {
        if self.symbol(id.reference_id.get()).is_none() {
            return match id.name.as_str() {
                "NaN" => Ok(Value::new("f64::NAN", Type::Number)),
                "Infinity" => Ok(Value::new("f64::INFINITY", Type::Number)),
                "undefined" => unsupported(
                    id.span,
                    "`undefined` is only supported in comparisons with `===` and `!==`",
                ),
                name => unsupported(id.span, format!("`{name}` isn't supported here")),
            };
        }
        match self.binding(id.reference_id.get()) {
            Some(Binding::Local { name, ty, .. }) => Ok(Value::place(name, *ty)),
            Some(Binding::Global { name, js, ty, .. }) => Ok(Value::new(
                format!("{name}.with(|it| it.get({}))", quote(js)),
                *ty,
            )),
            Some(Binding::Unusable(why)) => unsupported(id.span, why.clone()),
            Some(
                Binding::Function(_)
                | Binding::Numeric(_)
                | Binding::Builtin(_)
                | Binding::Server { .. },
            ) => unsupported(id.span, format!("`{}` can't be used as a value", id.name)),
            None => unsupported(
                id.span,
                format!(
                    "`{}` is used before its declaration, or its declaration isn't supported",
                    id.name
                ),
            ),
        }
    }

    fn template(&mut self, template: &'a TemplateLiteral<'a>) -> Lowered<Value> {
        let mut format = Format::default();
        for (index, quasi) in template.quasis.iter().enumerate() {
            let Some(text) = quasi.value.cooked.and_then(JSStr::as_str) else {
                return unsupported(quasi.span, "lone surrogates aren't supported");
            };
            format.text(text);
            if let Some(expression) = template.expressions.get(index) {
                format.arg(self.text_of(expression)?);
            }
        }
        if template.expressions.is_empty() {
            let text = template.quasis[0].value.cooked.and_then(JSStr::as_str);
            return Ok(Value::string_literal(text.unwrap_or_default()));
        }
        Ok(format.finish())
    }

    /// `ToString` of an expression, as something `Display`.
    fn text_of(&mut self, expression: &'a Expression<'a>) -> Lowered<String> {
        let value = self.expression(expression)?;
        value.display().map_or_else(
            || {
                unsupported(
                    expression.span(),
                    format!("{} can't be converted to a string", value.ty.js()),
                )
            },
            Ok,
        )
    }

    fn binary_expression(&mut self, binary: &'a BinaryExpression<'a>) -> Lowered<Value> {
        let negated = match binary.operator {
            BinaryOperator::StrictEquality | BinaryOperator::Equality => Some(false),
            BinaryOperator::StrictInequality | BinaryOperator::Inequality => Some(true),
            _ => None,
        };
        if let Some(negated) = negated {
            for (value, other) in [(&binary.left, &binary.right), (&binary.right, &binary.left)] {
                if let Some(nullish) = self.nullish(other) {
                    let value = self.expression(value)?;
                    // `==` doesn't tell null and undefined apart.
                    let loose = matches!(
                        binary.operator,
                        BinaryOperator::Equality | BinaryOperator::Inequality
                    );
                    return match value.ty {
                        Type::MaybeString(missing) if loose || missing == nullish => {
                            Ok(Value::new(
                                format!(
                                    "{}.{}()",
                                    value.receiver(),
                                    if negated { "is_some" } else { "is_none" }
                                ),
                                Type::Boolean,
                            ))
                        }
                        ty => unsupported(
                            binary.span,
                            format!("this is {}, so it is never {}", ty.js(), nullish.text()),
                        ),
                    };
                }
            }
        }
        let left = self.expression(&binary.left)?;
        let right = self.expression(&binary.right)?;
        self.binary(binary.span, binary.operator, &left, &right)
    }

    /// Whether `expression` is `null` or `undefined`.
    fn nullish(&self, expression: &Expression<'a>) -> Option<Nullish> {
        match expression.get_inner_expression() {
            Expression::NullLiteral(_) => Some(Nullish::Null),
            Expression::Identifier(id)
                if id.name == "undefined" && self.symbol(id.reference_id.get()).is_none() =>
            {
                Some(Nullish::Undefined)
            }
            _ => None,
        }
    }

    #[expect(clippy::unused_self, reason = "every lowering step is a method")]
    pub(super) fn binary(
        &self,
        span: Span,
        operator: BinaryOperator,
        left: &Value,
        right: &Value,
    ) -> Lowered<Value> {
        let numbers = left.ty == Type::Number && right.ty == Type::Number;
        let (symbol, precedence, ty) = match operator {
            BinaryOperator::Addition if !numbers => {
                let has_string = |value: &Value| matches!(value.ty, Type::String | Type::Chunk);
                return match (left.display(), right.display()) {
                    (Some(a), Some(b)) if has_string(left) || has_string(right) => {
                        let mut format = Format::default();
                        format.arg(a);
                        format.arg(b);
                        Ok(format.finish())
                    }
                    _ => unsupported(
                        span,
                        format!("{} + {} isn't supported", left.ty.js(), right.ty.js()),
                    ),
                };
            }
            BinaryOperator::StrictEquality
            | BinaryOperator::StrictInequality
            | BinaryOperator::Equality
            | BinaryOperator::Inequality => {
                let symbol = match operator {
                    BinaryOperator::StrictEquality | BinaryOperator::Equality => "==",
                    _ => "!=",
                };
                return equality(span, symbol, left, right);
            }
            BinaryOperator::Addition => ("+", Precedence::Add, Type::Number),
            BinaryOperator::Subtraction => ("-", Precedence::Add, Type::Number),
            BinaryOperator::Multiplication => ("*", Precedence::Multiply, Type::Number),
            BinaryOperator::Division => ("/", Precedence::Multiply, Type::Number),
            BinaryOperator::Remainder => ("%", Precedence::Multiply, Type::Number),
            BinaryOperator::LessThan => ("<", Precedence::Compare, Type::Boolean),
            BinaryOperator::LessEqualThan => ("<=", Precedence::Compare, Type::Boolean),
            BinaryOperator::GreaterThan => (">", Precedence::Compare, Type::Boolean),
            BinaryOperator::GreaterEqualThan => (">=", Precedence::Compare, Type::Boolean),
            _ => return unsupported(span, "this operator isn't supported in server code"),
        };
        if !numbers {
            return unsupported(
                span,
                format!(
                    "`{symbol}` is only supported on numbers, and this is {} and {}",
                    left.ty.js(),
                    right.ty.js()
                ),
            );
        }
        // Comparisons don't chain in Rust.
        let left_min = if ty == Type::Boolean {
            Precedence::Add
        } else {
            precedence
        };
        Ok(Value::with(
            format!(
                "{} {symbol} {}",
                left.operand(left_min),
                right.operand(tighter(precedence))
            ),
            ty,
            precedence,
        ))
    }

    fn logical(&mut self, logical: &'a LogicalExpression<'a>) -> Lowered<Value> {
        let left = self.expression(&logical.left)?;
        if logical.operator != LogicalOperator::Coalesce {
            let right = self.expression(&logical.right)?;
            if left.ty != Type::Boolean || right.ty != Type::Boolean {
                return unsupported(
                    logical.span,
                    "outside a condition, `&&` and `||` are only supported on booleans; use `??` \
                     for defaults",
                );
            }
            return Ok(connect(logical.operator, &left, &right));
        }
        let right = self.typed(&logical.right, Type::String)?;
        match left.ty {
            // `req.url` is declared as possibly undefined, but a server's request always has it.
            Type::String => Ok(left),
            Type::MaybeString(_) => Ok(Value::with(
                // Not a closure, which couldn't await.
                format!(
                    "match {} {{ Some(it) => it, None => {} }}",
                    left.owned(),
                    right.owned()
                ),
                Type::String,
                Precedence::Block,
            )),
            ty => unsupported(
                logical.left.span(),
                format!("this is {}, so the default is never used", ty.js()),
            ),
        }
    }

    fn unary(&mut self, unary: &'a UnaryExpression<'a>) -> Lowered<Value> {
        match unary.operator {
            UnaryOperator::LogicalNot => {
                let operand = self.condition(&unary.argument)?;
                Ok(not(&operand))
            }
            UnaryOperator::UnaryNegation => {
                let operand = self.typed(&unary.argument, Type::Number)?;
                Ok(Value::with(
                    format!("-{}", operand.operand(Precedence::Unary)),
                    Type::Number,
                    Precedence::Unary,
                ))
            }
            _ => unsupported(unary.span, "this operator isn't supported in server code"),
        }
    }

    fn member(&mut self, member: &'a StaticMemberExpression<'a>) -> Lowered<Value> {
        let property = member.property.name.as_str();
        // `process.env.NAME`
        if let Expression::StaticMemberExpression(env) = member.object.get_inner_expression()
            && env.property.name == "env"
            && self.global(&env.object) == Some("process")
        {
            return Ok(Value::new(
                format!("node::env({})", quote(property)),
                Type::MaybeString(Nullish::Undefined),
            ));
        }
        let object = self.expression(&member.object)?;
        let receiver = object.receiver();
        Ok(match (object.ty, property) {
            (Type::Request, "method") => Value::new(format!("{receiver}.method()"), Type::String),
            (Type::Request, "url") => Value::new(format!("{receiver}.url()"), Type::String),
            (Type::Url, "pathname") => Value::new(format!("{receiver}.pathname()"), Type::String),
            (Type::Url, "search") => Value::new(format!("{receiver}.search()"), Type::String),
            (Type::String, "length") => Value::new(
                format!("node::string_length({})", object.borrowed()),
                Type::Number,
            ),
            (ty, _) => {
                return unsupported(
                    member.span,
                    format!("`{property}` of {} isn't supported", ty.js()),
                );
            }
        })
    }

    /// The name of the JS global `expression` is, if it is one.
    fn global(&self, expression: &'a Expression<'a>) -> Option<&'a str> {
        match expression.get_inner_expression() {
            Expression::Identifier(id) if self.symbol(id.reference_id.get()).is_none() => {
                Some(id.name.as_str())
            }
            _ => None,
        }
    }

    fn new_url(&mut self, new: &'a NewExpression<'a>) -> Lowered<Value> {
        if self.global(&new.callee) != Some("URL") {
            return unsupported(new.span, "only `new URL(…)` is supported");
        }
        let arguments = arguments(new.span, &new.arguments, 1..=2)?;
        let input = self.typed(arguments[0], Type::String)?;
        let base = match arguments.get(1) {
            Some(base) => format!("Some({})", self.typed(base, Type::String)?.borrowed()),
            None => "None".into(),
        };
        Ok(Value::new(
            format!("node::Url::new({}, {base})", input.borrowed()),
            Type::Url,
        ))
    }

    fn call(&mut self, call: &'a CallExpression<'a>, awaited: bool) -> Lowered<Value> {
        match call.callee.get_inner_expression() {
            Expression::Identifier(id) => {
                let binding = self.binding(id.reference_id.get()).cloned();
                match binding {
                    Some(Binding::Builtin(Builtin::Sleep)) => {
                        let arguments = arguments(call.span, &call.arguments, 1..=1)?;
                        let milliseconds = self.typed(arguments[0], Type::Number)?;
                        if !awaited {
                            return unsupported(call.span, "this promise must be awaited");
                        }
                        return Ok(Value::new(
                            format!("node::sleep({}).await", milliseconds.owned()),
                            Type::Void,
                        ));
                    }
                    Some(Binding::Function(function)) => {
                        let expected = function.params.len();
                        let passed = arguments(call.span, &call.arguments, expected..=expected)?;
                        let mut code = String::new();
                        for (argument, ty) in passed.into_iter().zip(&function.params) {
                            let value = self.typed(argument, *ty)?;
                            let _ = write!(code, "{}, ", value.owned());
                        }
                        let code = format!("{}({code})", function.name);
                        if function.is_async != awaited {
                            return unsupported(
                                call.span,
                                if awaited {
                                    "this isn't a promise, so awaiting it isn't supported"
                                } else {
                                    "this promise must be awaited"
                                },
                            );
                        }
                        // A future can't contain itself. Every cycle of calls has one that
                        // doesn't go forward.
                        let backward = self
                            .context
                            .index
                            .is_some_and(|caller| function.index <= caller);
                        let code = match (function.is_async, backward) {
                            (false, _) => code,
                            (true, false) => format!("{code}.await"),
                            (true, true) => format!("Box::pin({code}).await"),
                        };
                        return Ok(Value::new(code, function.ret));
                    }
                    _ => {}
                }
                if awaited {
                    return unsupported(
                        call.span,
                        "this isn't a promise, so awaiting it isn't supported",
                    );
                }
                match binding {
                    Some(Binding::Numeric(function)) => {
                        return self.numeric_call(call, &function);
                    }
                    Some(Binding::Builtin(Builtin::CreateServer)) => {
                        return unsupported(
                            call.span,
                            "a server can only be created by a top-level `const`, or where \
                             `listen` is called on it at the top level",
                        );
                    }
                    Some(Binding::Unusable(why)) => return unsupported(id.span, why),
                    Some(_) => {
                        return unsupported(id.span, format!("`{}` can't be called", id.name));
                    }
                    None => {}
                }
                self.global_call(call, id)
            }
            _ if awaited => unsupported(
                call.span,
                "only async functions of this module and `setTimeout` can be awaited",
            ),
            Expression::StaticMemberExpression(member) => self.method_call(call, member),
            other => unsupported(other.span(), "this can't be called"),
        }
    }

    /// Calls a function the islands' backend compiled.
    fn numeric_call(
        &mut self,
        call: &'a CallExpression<'a>,
        function: &NumericFn,
    ) -> Lowered<Value> {
        let expected = function.params.len();
        let passed = arguments(call.span, &call.arguments, expected..=expected)?;
        let mut code = String::new();
        for (argument, ty) in passed.into_iter().zip(&function.params) {
            let converted = match ty {
                AbiType::Bool => format!(
                    "i32::from({})",
                    self.typed(argument, Type::Boolean)?.owned()
                ),
                // The analysis proved the value is one, so the cast is exact.
                AbiType::I32 | AbiType::U32 => {
                    let value = self.typed(argument, Type::Number)?;
                    let rust = if *ty == AbiType::I32 { "i32" } else { "u32" };
                    format!("{} as {rust}", value.receiver())
                }
                AbiType::F64 => self.typed(argument, Type::Number)?.owned(),
                _ => {
                    return unsupported(
                        argument.span(),
                        "only numbers and booleans can be passed to a numeric function",
                    );
                }
            };
            let _ = write!(code, "{converted}, ");
        }
        let code = format!("{}({code})", function.path);
        Ok(match &function.ret {
            None => Value::new(code, Type::Void),
            Some(AbiType::F64) => Value::new(code, Type::Number),
            Some(AbiType::I32 | AbiType::U32) => {
                Value::new(format!("f64::from({code})"), Type::Number)
            }
            Some(AbiType::Bool) => {
                Value::with(format!("{code} != 0"), Type::Boolean, Precedence::Compare)
            }
            Some(_) => {
                return unsupported(
                    call.span,
                    "a numeric function must return a number or boolean",
                );
            }
        })
    }

    /// Calls a global function.
    fn global_call(
        &mut self,
        call: &'a CallExpression<'a>,
        id: &IdentifierReference<'a>,
    ) -> Lowered<Value> {
        match id.name.as_str() {
            "Number" => {
                let argument = arguments(call.span, &call.arguments, 1..=1)?[0];
                let value = self.expression(argument)?;
                match value.ty {
                    Type::Number => Ok(value),
                    Type::String => Ok(Value::new(
                        format!("node::number_from_string({})", value.borrowed()),
                        Type::Number,
                    )),
                    Type::MaybeString(missing) => {
                        let default = match missing {
                            Nullish::Null => "0.0",
                            Nullish::Undefined => "f64::NAN",
                        };
                        Ok(Value::new(
                            format!(
                                "{}.as_deref().map_or({default}, node::number_from_string)",
                                value.receiver()
                            ),
                            Type::Number,
                        ))
                    }
                    _ => self.typed(argument, Type::String),
                }
            }
            "String" => {
                let argument = arguments(call.span, &call.arguments, 1..=1)?[0];
                let text = self.text_of(argument)?;
                Ok(Value::new(
                    format!(
                        "{}.to_string()",
                        Value::with(text, Type::String, Precedence::Block).receiver()
                    ),
                    Type::String,
                ))
            }
            name => unsupported(id.span, format!("`{name}` isn't supported in server code")),
        }
    }

    fn method_call(
        &mut self,
        call: &'a CallExpression<'a>,
        member: &'a StaticMemberExpression<'a>,
    ) -> Lowered<Value> {
        let method = member.property.name.as_str();
        if let Some(global) = self.global(&member.object) {
            return self.global_method(call, global, method);
        }
        // `url.searchParams.get(name)`
        if let Expression::StaticMemberExpression(params) = member.object.get_inner_expression()
            && params.property.name == "searchParams"
            && method == "get"
        {
            let url = self.typed(&params.object, Type::Url)?;
            let name = arguments(call.span, &call.arguments, 1..=1)?[0];
            let name = self.typed(name, Type::String)?;
            return Ok(Value::new(
                format!("{}.search_param({})", url.receiver(), name.borrowed()),
                Type::MaybeString(Nullish::Null),
            ));
        }
        if let Expression::Identifier(id) = member.object.get_inner_expression()
            && let Some(Binding::Server { .. } | Binding::Builtin(_)) =
                self.binding(id.reference_id.get())
        {
            return unsupported(
                call.span,
                "servers can only be created and told to `listen` by top-level statements",
            );
        }
        let object = self.expression(&member.object)?;
        let receiver = object.receiver();
        match (object.ty, method) {
            (Type::Response, "end") => {
                let text = match arguments(call.span, &call.arguments, 0..=1)?.first() {
                    Some(text) => format!("Some({})", self.typed(text, Type::String)?.owned()),
                    None => "None".into(),
                };
                Ok(Value::new(format!("{receiver}.end({text})"), Type::Void))
            }
            (Type::Response, "write") => {
                let text = arguments(call.span, &call.arguments, 1..=1)?[0];
                let text = self.typed(text, Type::String)?.owned();
                Ok(Value::new(format!("{receiver}.write({text})"), Type::Void))
            }
            (Type::Response, "setHeader") => {
                let passed = arguments(call.span, &call.arguments, 2..=2)?;
                let Expression::StringLiteral(name) = passed[0].get_inner_expression() else {
                    return unsupported(passed[0].span(), "a header's name must be a literal");
                };
                let name = header_name(name.span, name.value.as_str())?;
                let value = self.header_value(passed[1])?;
                Ok(Value::new(
                    format!("{receiver}.set_header({}, &{value})", quote(&name)),
                    Type::Void,
                ))
            }
            (Type::Response, "writeHead") => {
                let passed = arguments(call.span, &call.arguments, 1..=2)?;
                let status = self.typed(passed[0], Type::Number)?.owned();
                let headers = match passed.get(1).map(|e| e.get_inner_expression()) {
                    None => String::new(),
                    Some(Expression::ObjectExpression(object)) => self.headers(object)?,
                    Some(other) => {
                        return unsupported(other.span(), "headers must be an object literal");
                    }
                };
                Ok(Value::new(
                    format!("{receiver}.write_head({status}, &[{headers}])"),
                    Type::Void,
                ))
            }
            (Type::String, "startsWith" | "endsWith" | "includes") => {
                let text = arguments(call.span, &call.arguments, 1..=1)?[0];
                let text = self.typed(text, Type::String)?;
                let method = match method {
                    "startsWith" => "starts_with",
                    "endsWith" => "ends_with",
                    _ => "contains",
                };
                Ok(Value::new(
                    format!("{receiver}.{method}({}.as_str())", text.owned()),
                    Type::Boolean,
                ))
            }
            (Type::Chunk | Type::String | Type::Number | Type::Boolean, "toString") => {
                arguments(call.span, &call.arguments, 0..=0)?;
                let text = object.display().unwrap_or_default();
                Ok(Value::new(
                    format!(
                        "{}.to_string()",
                        Value::with(text, Type::String, Precedence::Block).receiver()
                    ),
                    Type::String,
                ))
            }
            (ty, _) => unsupported(
                call.span,
                format!("`{method}` of {} isn't supported", ty.js()),
            ),
        }
    }

    fn global_method(
        &mut self,
        call: &'a CallExpression<'a>,
        global: &str,
        method: &str,
    ) -> Lowered<Value> {
        match (global, method) {
            ("console", "log") => return self.console_log(call),
            ("JSON", "stringify") => {
                let value = arguments(call.span, &call.arguments, 1..=1)?[0];
                let mut format = Format::default();
                self.json(value, &mut format)?;
                return Ok(format.finish());
            }
            ("Buffer", "byteLength") => {
                let text = arguments(call.span, &call.arguments, 1..=1)?[0];
                let text = self.typed(text, Type::String)?;
                return Ok(Value::with(
                    format!("{}.len() as f64", text.receiver()),
                    Type::Number,
                    // Like a comparison: `x.len() as f64 < y` doesn't parse.
                    Precedence::Block,
                ));
            }
            _ => {}
        }
        let rust = match (global, method) {
            ("Math", "floor" | "ceil" | "trunc" | "abs" | "sqrt") => method,
            ("Number", "isNaN") => "is_nan",
            ("Number", "isFinite") => "is_finite",
            ("Number", "isInteger") => "fract",
            _ => {
                return unsupported(
                    call.span,
                    format!("`{global}.{method}` isn't supported in server code"),
                );
            }
        };
        let argument = arguments(call.span, &call.arguments, 1..=1)?[0];
        let value = self.typed(argument, Type::Number)?;
        // A literal's float type would be ambiguous.
        let code = format!("f64::{rust}({})", value.owned());
        Ok(match method {
            // The fraction of an infinity is NaN.
            "isInteger" => {
                Value::with(format!("{code} == 0.0"), Type::Boolean, Precedence::Compare)
            }
            "isNaN" | "isFinite" => Value::new(code, Type::Boolean),
            _ => Value::new(code, Type::Number),
        })
    }

    fn console_log(&mut self, call: &'a CallExpression<'a>) -> Lowered<Value> {
        let passed = arguments(call.span, &call.arguments, 0..=usize::MAX)?;
        if !self.context.module && !self.context.listening {
            self.share(call.span, "requests print, and the order could change");
        }
        let mut format = Format::default();
        for (index, argument) in passed.iter().enumerate() {
            let value = self.expression(argument)?;
            // `console.log` treats a first string as a format when there are more arguments.
            let literal = match argument.get_inner_expression() {
                Expression::StringLiteral(text) => text.value.as_str(),
                _ => None,
            };
            if index == 0
                && passed.len() > 1
                && matches!(value.ty, Type::String | Type::MaybeString(_))
                && literal.is_none_or(|text| text.contains('%'))
            {
                return unsupported(
                    argument.span(),
                    "this could be a `console.log` format; use one template literal",
                );
            }
            if index > 0 {
                format.text(" ");
            }
            let text = match value.ty {
                // It prints -0, which `String` doesn't.
                Type::Number => Some(format!("node::inspect_number({})", value.owned())),
                Type::Chunk => None,
                _ => value.display(),
            };
            let Some(text) = text else {
                return unsupported(
                    argument.span(),
                    format!("printing {} isn't supported", value.ty.js()),
                );
            };
            format.arg(text);
        }
        Ok(Value::new(
            format!("node::console_log(&{})", format.finish().owned()),
            Type::Void,
        ))
    }

    /// `JSON.stringify(expression)`.
    fn json(&mut self, expression: &'a Expression<'a>, out: &mut Format) -> Lowered<()> {
        match expression.get_inner_expression() {
            Expression::ObjectExpression(object) => {
                out.text("{");
                let mut keys = FxHashSet::default();
                for (index, property) in object.properties.iter().enumerate() {
                    let (key, span, value) = property_entry(property)?;
                    // JS puts integer keys first, and `__proto__` isn't a property.
                    if key.bytes().all(|b| b.is_ascii_digit()) || key == "__proto__" {
                        return unsupported(span, format!("the key `{key}` isn't supported"));
                    }
                    if !keys.insert(key.clone()) {
                        return unsupported(span, format!("`{key}` is here twice"));
                    }
                    if index > 0 {
                        out.text(",");
                    }
                    if key
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_- ".contains(&b))
                    {
                        out.text(&format!("\"{key}\":"));
                    } else {
                        out.arg(format!("node::json_string({})", quote(&key)));
                        out.text(":");
                    }
                    self.json(value, out)?;
                }
                out.text("}");
            }
            Expression::ArrayExpression(array) => {
                out.text("[");
                for (index, element) in array.elements.iter().enumerate() {
                    if index > 0 {
                        out.text(",");
                    }
                    match element {
                        ArrayExpressionElement::SpreadElement(_)
                        | ArrayExpressionElement::Elision(_) => {
                            return unsupported(element.span(), "this element isn't supported");
                        }
                        element => {
                            self.json(element.as_expression().expect("the other cases"), out)?;
                        }
                    }
                }
                out.text("]");
            }
            Expression::NullLiteral(_) => out.text("null"),
            _ => {
                let value = self.expression(expression)?;
                match value.ty {
                    Type::Number => out.arg(format!("node::json_number({})", value.owned())),
                    Type::Boolean => out.arg(value.owned()),
                    Type::String => out.arg(format!("node::json_string({})", value.borrowed())),
                    Type::MaybeString(Nullish::Null) => out.arg(format!(
                        "{}.as_deref().map_or_else(|| \"null\".to_string(), node::json_string)",
                        value.receiver()
                    )),
                    ty => {
                        return unsupported(
                            expression.span(),
                            format!("{} isn't supported in JSON", ty.js()),
                        );
                    }
                }
            }
        }
        Ok(())
    }

    /// The headers of `writeHead`, as the elements of a slice.
    fn headers(&mut self, object: &'a ObjectExpression<'a>) -> Lowered<String> {
        let mut out = String::new();
        let mut names = FxHashSet::default();
        for property in &object.properties {
            let (name, span, value) = property_entry(property)?;
            let name = header_name(span, Some(&name))?;
            if !names.insert(name.clone()) {
                return unsupported(span, format!("the header `{name}` is here twice"));
            }
            let value = self.header_value(value)?;
            let _ = write!(out, "({}, {value}), ", quote(&name));
        }
        Ok(out)
    }

    /// A header's value as a `String`. Text must be known: Node throws for some characters
    /// and encodes others depending on the body.
    fn header_value(&mut self, expression: &'a Expression<'a>) -> Lowered<String> {
        let value = self.expression(expression)?;
        let literal = match expression.get_inner_expression() {
            Expression::StringLiteral(text) => text.value.as_str(),
            _ => None,
        };
        match (value.ty, literal) {
            (Type::Number, _) => Ok(value.display().unwrap_or_default()),
            (_, Some(text)) if text.bytes().all(|b| (b' '..=b'~').contains(&b)) => {
                Ok(value.owned())
            }
            _ => unsupported(
                expression.span(),
                "a header's value must be an ASCII string literal or a number",
            ),
        }
    }

    /// `createServer(handler)` or `http.createServer(handler)`, if `expression` is that.
    pub(super) fn create_server(
        &mut self,
        expression: &'a Expression<'a>,
    ) -> Lowered<Option<String>> {
        let Expression::CallExpression(call) = expression.get_inner_expression() else {
            return Ok(None);
        };
        let creates = match call.callee.get_inner_expression() {
            Expression::Identifier(id) => matches!(
                self.binding(id.reference_id.get()),
                Some(Binding::Builtin(Builtin::CreateServer))
            ),
            Expression::StaticMemberExpression(member) => {
                member.property.name == "createServer"
                    && matches!(member.object.get_inner_expression(), Expression::Identifier(id)
                    if matches!(
                        self.binding(id.reference_id.get()),
                        Some(Binding::Builtin(Builtin::Http))
                    ))
            }
            _ => false,
        };
        if !creates {
            return Ok(None);
        }
        let handler = arguments(call.span, &call.arguments, 1..=1)?[0];
        let (name, is_async) = self.callback(
            handler,
            vec![Type::Request, Type::Response],
            "handle_request",
        )?;
        Ok(Some(if is_async {
            format!("node::Server::new({name})")
        } else {
            format!("node::Server::new(|req, res| async move {{ {name}(req, res); }})")
        }))
    }

    /// `server.listen(port, host?, callback?)`, if `expression` is that.
    pub(super) fn listen(
        &mut self,
        expression: &'a Expression<'a>,
        out: &mut String,
    ) -> Lowered<bool> {
        let Expression::CallExpression(call) = expression else {
            return Ok(false);
        };
        let Expression::StaticMemberExpression(member) = call.callee.get_inner_expression() else {
            return Ok(false);
        };
        if member.property.name != "listen" {
            return Ok(false);
        }
        let named = match member.object.get_inner_expression() {
            Expression::Identifier(id) => match self.binding(id.reference_id.get()) {
                Some(Binding::Server { name }) => Some(name.clone()),
                _ => None,
            },
            _ => None,
        };
        let server = match named {
            Some(name) => name,
            None => match self.create_server(&member.object)? {
                Some(server) => server,
                None => return Ok(false),
            },
        };
        let mut passed = arguments(call.span, &call.arguments, 1..=3)?;
        let port = self.typed(passed.remove(0), Type::Number)?.owned();
        let mut host = "None".to_string();
        if let Some(first) = passed.first()
            && !is_function(first)
        {
            host = format!(
                "Some({})",
                self.typed(passed.remove(0), Type::String)?.owned()
            );
        }
        let callback = match passed.first() {
            None => "|| {}".to_string(),
            Some(callback) => match self.callback(callback, Vec::new(), "on_listening")? {
                (name, false) => name,
                (_, true) => {
                    return unsupported(callback.span(), "this callback can't be async");
                }
            },
        };
        let _ = writeln!(out, "{server}.listen({port}, {host}, {callback});");
        Ok(true)
    }
}

fn is_function(expression: &Expression<'_>) -> bool {
    matches!(
        expression.get_inner_expression(),
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
    )
}

fn number(value: f64) -> Value {
    if value.is_infinite() {
        Value::new("f64::INFINITY", Type::Number)
    } else {
        Value::new(format!("{value:?}"), Type::Number)
    }
}

fn not(operand: &Value) -> Value {
    Value::with(
        format!("!{}", operand.operand(Precedence::Unary)),
        Type::Boolean,
        Precedence::Unary,
    )
}

fn connect(operator: LogicalOperator, left: &Value, right: &Value) -> Value {
    let (symbol, precedence) = match operator {
        LogicalOperator::And => ("&&", Precedence::And),
        _ => ("||", Precedence::Or),
    };
    Value::with(
        format!(
            "{} {symbol} {}",
            left.operand(precedence),
            right.operand(tighter(precedence))
        ),
        Type::Boolean,
        precedence,
    )
}

fn equality(span: Span, symbol: &str, left: &Value, right: &Value) -> Lowered<Value> {
    let optional = |value: &Value, other: &Value| {
        format!(
            "{}.as_deref() {symbol} Some({})",
            value.receiver(),
            other.borrowed()
        )
    };
    let code = match (left.ty, right.ty) {
        (Type::Number, Type::Number)
        | (Type::Boolean, Type::Boolean)
        | (Type::String, Type::String) => format!(
            "{} {symbol} {}",
            left.operand(Precedence::Add),
            right.operand(Precedence::Add)
        ),
        (Type::MaybeString(_), Type::String) => optional(left, right),
        // `left` is evaluated second, but neither side has effects the other can see.
        (Type::String, Type::MaybeString(_)) => optional(right, left),
        (a, b) => {
            return unsupported(
                span,
                format!("comparing {} with {} isn't supported", a.js(), b.js()),
            );
        }
    };
    Ok(Value::with(code, Type::Boolean, Precedence::Compare))
}

/// The next tighter precedence, for the right operand of a left-associative operator.
fn tighter(precedence: Precedence) -> Precedence {
    match precedence {
        Precedence::Block => Precedence::Or,
        Precedence::Or => Precedence::And,
        Precedence::And => Precedence::Compare,
        Precedence::Compare => Precedence::Add,
        Precedence::Add => Precedence::Multiply,
        Precedence::Multiply => Precedence::Unary,
        Precedence::Unary | Precedence::Atom => Precedence::Atom,
    }
}

fn arguments<'a>(
    span: Span,
    arguments: &'a [Argument<'a>],
    count: std::ops::RangeInclusive<usize>,
) -> Lowered<Vec<&'a Expression<'a>>> {
    let mut out = Vec::new();
    for argument in arguments {
        match argument.as_expression() {
            Some(expression) => out.push(expression),
            None => return unsupported(argument.span(), "spread arguments aren't supported"),
        }
    }
    if count.contains(&out.len()) {
        Ok(out)
    } else if count.start() == count.end() {
        unsupported(span, format!("this must have {} arguments", count.start()))
    } else {
        unsupported(
            span,
            format!(
                "this must have {} to {} arguments",
                count.start(),
                count.end()
            ),
        )
    }
}

/// An object literal's property: its key, the key's span and its value.
fn property_entry<'a>(
    property: &'a ObjectPropertyKind<'a>,
) -> Lowered<(String, Span, &'a Expression<'a>)> {
    let ObjectPropertyKind::ObjectProperty(property) = property else {
        return unsupported(property.span(), "only plain properties are supported");
    };
    let key = match &property.key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
        PropertyKey::StaticStringLiteral(text) => text.value.as_str(),
        _ => None,
    };
    match key {
        Some(key) => Ok((key.to_string(), property.key.span(), &property.value)),
        None => unsupported(property.key.span(), "this key isn't supported"),
    }
}

/// A header's name, lowercase.
fn header_name(span: Span, name: Option<&str>) -> Lowered<String> {
    let name = name.unwrap_or_default().to_ascii_lowercase();
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
    {
        return unsupported(span, "this isn't a valid header name");
    }
    if CONNECTION_HEADERS.contains(&name.as_str()) {
        return unsupported(span, format!("the server sets `{name}` itself"));
    }
    Ok(name)
}
