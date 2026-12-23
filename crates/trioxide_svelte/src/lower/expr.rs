//! Expressions.

use std::fmt::Write as _;

use oxc_ast::ast::{
    Argument, ArrayExpressionElement, ArrowFunctionBody, ArrowFunctionExpression, BinaryExpression,
    CallExpression, Expression, IdentifierReference, LogicalExpression, ObjectExpression,
    ObjectPropertyKind, PropertyKey, StaticMemberExpression, TemplateLiteral,
};
use oxc_span::GetSpan as _;
use oxc_str::JSStr;
use oxc_syntax::operator::{BinaryOperator, LogicalOperator, UnaryOperator};
use trioxide_common::Span;
use trioxide_native::numeric::NumericFn;
use trioxide_wasm::AbiType;

use super::{Binding, Lowered, Lowerer, Return, rust_name, types::unify, unsupported};
use crate::types::{Format, Nullish, Type, Value};

impl<'a> Lowerer<'a> {
    /// Lowers an expression. `expected` helps with those that don't say what they are, such as
    /// `[]`; the result may still have another type.
    pub(super) fn expression(
        &mut self,
        expression: &'a Expression<'a>,
        expected: Option<&Type>,
    ) -> Lowered<Value> {
        // What a place that also takes `null` expects of anything else.
        let inner = match expected {
            Some(Type::Maybe(ty, _)) => Some(&**ty),
            expected => expected,
        };
        // Assertions (`!`, `as`) change nothing: types come from what the code does.
        match expression.get_inner_expression() {
            Expression::NumericLiteral(literal) => Ok(Value::number(literal.value)),
            Expression::BooleanLiteral(literal) => {
                Ok(Value::atom(literal.value.to_string(), Type::Boolean))
            }
            Expression::StringLiteral(literal) => match literal.value.as_str() {
                Some(text) => Ok(Value::string_literal(text)),
                None => unsupported(literal.span, "lone surrogates aren't supported"),
            },
            Expression::NullLiteral(_) => Ok(Value::atom("None", Type::Missing(Nullish::Null))),
            Expression::TemplateLiteral(template) => self.template(template),
            Expression::Identifier(id) => self.identifier(id, inner),
            Expression::BinaryExpression(binary) => self.binary_expression(binary),
            Expression::LogicalExpression(logical) => self.logical(logical, expected),
            Expression::UnaryExpression(unary) => match unary.operator {
                UnaryOperator::LogicalNot => {
                    let operand = self.condition(&unary.argument)?;
                    Ok(Value::compound(
                        format!("!{}", operand.operand()),
                        Type::Boolean,
                    ))
                }
                UnaryOperator::UnaryNegation => {
                    let operand = self.typed(&unary.argument, &Type::Number)?;
                    Ok(Value::compound(
                        format!("-{}", operand.operand()),
                        Type::Number,
                    ))
                }
                _ => unsupported(unary.span, "this operator isn't supported here"),
            },
            Expression::ConditionalExpression(conditional) => {
                let test = self.condition(&conditional.test)?;
                let consequent = self.expression(&conditional.consequent, expected)?;
                let alternate = self.expression(&conditional.alternate, expected)?;
                let Some(ty) = unify(&consequent.ty, &alternate.ty) else {
                    return unsupported(
                        conditional.span,
                        format!(
                            "this is either {} or {}; both must have the same type",
                            consequent.ty.js(),
                            alternate.ty.js()
                        ),
                    );
                };
                let consequent = Self::coerce(consequent, &ty, conditional.consequent.span())?;
                let alternate = Self::coerce(alternate, &ty, conditional.alternate.span())?;
                Ok(Value::compound(
                    format!(
                        "if {} {{ {} }} else {{ {} }}",
                        test.owned(),
                        consequent.owned(),
                        alternate.owned()
                    ),
                    ty,
                ))
            }
            Expression::StaticMemberExpression(member) => self.member(member),
            Expression::ComputedMemberExpression(member) => {
                let array = self.expression(&member.object, None)?;
                let Type::Array(item) = &array.ty else {
                    return unsupported(member.span, "only arrays can be indexed");
                };
                let index = self.typed(&member.expression, &Type::Number)?;
                // Whatever TypeScript says, it may be out of bounds.
                Ok(Value::atom(
                    format!("{}.index({})", array.operand(), index.owned()),
                    item.as_ref().clone().maybe(Nullish::Undefined),
                ))
            }
            Expression::CallExpression(call) => self.call(call),
            Expression::UpdateExpression(update) => self.update_value(update),
            Expression::ArrayExpression(array) => self.array(expression, &array.elements, inner),
            Expression::ObjectExpression(object) => self.object_literal(object, inner),
            Expression::ArrowFunctionExpression(arrow) => match inner {
                Some(ty @ Type::Function(..)) => self.function_value(arrow, ty),
                _ => unsupported(
                    arrow.span,
                    "a function is only supported as an event handler, a prop or the argument of \
                     an array method; declare others with `function`",
                ),
            },
            Expression::ChainExpression(chain) => {
                unsupported(chain.span, "optional chaining isn't supported")
            }
            Expression::AssignmentExpression(assignment) => unsupported(
                assignment.span,
                "assignments are only supported as statements",
            ),
            other => unsupported(other.span(), "this expression isn't supported"),
        }
    }

    /// An expression that must have type `ty`.
    pub(super) fn typed(&mut self, expression: &'a Expression<'a>, ty: &Type) -> Lowered<Value> {
        let value = self.expression(expression, Some(ty))?;
        Self::coerce(value, ty, expression.span())
    }

    /// `value` as the annotated type, if there is an annotation.
    pub(super) fn annotated(value: Value, annotation: Option<Type>, span: Span) -> Lowered<Value> {
        match annotation {
            Some(ty) => Self::coerce(value, &ty, span),
            None => Ok(value),
        }
    }

    /// `value` as `ty`, which may allow `null` or `undefined` where `value` can't be it.
    pub(super) fn coerce(value: Value, ty: &Type, span: Span) -> Lowered<Value> {
        if value.ty == *ty {
            return Ok(value);
        }
        if let Type::Maybe(inner, nullish) = ty {
            if value.ty == Type::Missing(*nullish) {
                return Ok(Value::atom("None", ty.clone()));
            }
            if value.ty == **inner {
                return Ok(Value::atom(format!("Some({})", value.owned()), ty.clone()));
            }
        }
        let hint = match (&value.ty, ty) {
            (Type::Maybe(inner, _), ty) if **inner == *ty => "; give a default with `??`",
            (Type::String, Type::Number) => "; convert it with `Number(…)`",
            (Type::Number | Type::Boolean, Type::String) => "; convert it with `String(…)`",
            (Type::Object(_), Type::Object(_)) => " with the same properties",
            _ => "",
        };
        unsupported(
            span,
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
                return Ok(Value::compound(
                    format!("!{}", operand.operand()),
                    Type::Boolean,
                ));
            }
            _ => {}
        }
        let value = self.expression(expression, None)?;
        match Self::truthy(&value) {
            Some(value) => Ok(value),
            None => unsupported(
                expression.span(),
                format!(
                    "this is {}, which isn't supported as a condition",
                    value.ty.js()
                ),
            ),
        }
    }

    fn truthy(value: &Value) -> Option<Value> {
        Some(match &value.ty {
            Type::Boolean => value.clone(),
            Type::Number => Value::atom(
                format!("ui::truthy_number({})", value.owned()),
                Type::Boolean,
            ),
            Type::String => {
                Value::compound(format!("!{}.is_empty()", value.operand()), Type::Boolean)
            }
            Type::Maybe(ty, _) => match **ty {
                Type::Object(_) | Type::Array(_) | Type::Function(..) => {
                    Value::atom(format!("{}.is_some()", value.operand()), Type::Boolean)
                }
                _ => {
                    let inner = Self::truthy(&Value::place("it", (**ty).clone()))?;
                    Value::atom(
                        format!(
                            "{}.is_some_and(|it| {})",
                            owned_operand(value),
                            inner.owned()
                        ),
                        Type::Boolean,
                    )
                }
            },
            _ => return None,
        })
    }

    fn identifier(
        &mut self,
        id: &IdentifierReference<'a>,
        expected: Option<&Type>,
    ) -> Lowered<Value> {
        let name = id.name.as_str();
        let Some(binding) = self.binding(name, id.span)? else {
            return match name {
                "NaN" => Ok(Value::atom("f64::NAN", Type::Number)),
                "Infinity" => Ok(Value::atom("f64::INFINITY", Type::Number)),
                "undefined" => Ok(Value::atom("None", Type::Missing(Nullish::Undefined))),
                name => unsupported(
                    id.span,
                    format!("`{name}` isn't supported here, or is only declared further down"),
                ),
            };
        };
        Ok(match binding {
            Binding::Local {
                name,
                ty,
                constant,
                depth,
            } => {
                if !constant && self.closures[depth..].contains(&true) {
                    return unsupported(
                        id.span,
                        "a function that is called later can't use a `let` of the function \
                         around it; use a `const`",
                    );
                }
                Value::place(&name, ty)
            }
            Binding::Slot { name, js, ty, .. } | Binding::Derived { name, js, ty } => Value::atom(
                format!("this.{name}.read({})", trioxide_native::quote(&js)),
                ty,
            ),
            Binding::Prop { name, ty } if ty != Type::Children => {
                Value::atom(format!("(this.{name})()"), ty)
            }
            Binding::Item { name, ty } => Value::atom(format!("{name}.get()"), ty),
            Binding::Constant(value) => value,
            Binding::Method(_) | Binding::Function(_) if expected.is_some() => {
                let Some(ty @ Type::Function(params, ret)) = expected else {
                    return unsupported(id.span, "a function can't be used here");
                };
                let names: Vec<String> = (0..params.len()).map(|i| format!("__{i}")).collect();
                let arguments = names
                    .iter()
                    .zip(params)
                    .map(|(name, ty)| Value::place(name, ty.clone()))
                    .collect();
                let call = Self::invoke(&binding, arguments, id.span, true)?;
                let body = if **ret == Type::Void {
                    format!("{};", call.owned())
                } else {
                    Self::coerce(call, ret, id.span)?.owned()
                };
                let closure = self.closure(&names.join(", "), &body);
                return Ok(self.function_from(&closure, ty));
            }
            Binding::Unusable(why) => return unsupported(id.span, why),
            _ => return unsupported(id.span, format!("`{name}` can't be used as a value")),
        })
    }

    fn template(&mut self, template: &'a TemplateLiteral<'a>) -> Lowered<Value> {
        let mut format = Format::default();
        for (index, quasi) in template.quasis.iter().enumerate() {
            let Some(text) = quasi.value.cooked.and_then(JSStr::as_str) else {
                return unsupported(quasi.span, "lone surrogates aren't supported");
            };
            if template.expressions.is_empty() {
                return Ok(Value::string_literal(text));
            }
            format.text(text);
            if let Some(expression) = template.expressions.get(index) {
                format.arg(self.text_of(expression, None)?);
            }
        }
        Ok(Value::atom(format.finish(), Type::String))
    }

    /// An expression as text, as something `Display`, with `missing` for `null` and
    /// `undefined` if it isn't their name.
    pub(super) fn text_of(
        &mut self,
        expression: &'a Expression<'a>,
        missing: Option<&str>,
    ) -> Lowered<String> {
        let value = self.expression(expression, None)?;
        match value.display(missing) {
            Some(text) => Ok(text),
            None => unsupported(
                expression.span(),
                format!("{} can't be converted to a string", value.ty.js()),
            ),
        }
    }

    fn binary_expression(&mut self, binary: &'a BinaryExpression<'a>) -> Lowered<Value> {
        let left = self.expression(&binary.left, None)?;
        let right = self.expression(&binary.right, None)?;
        Self::binary(binary.span, binary.operator, &left, &right)
    }

    pub(super) fn binary(
        span: Span,
        operator: BinaryOperator,
        left: &Value,
        right: &Value,
    ) -> Lowered<Value> {
        let numbers = left.ty == Type::Number && right.ty == Type::Number;
        let (symbol, ty) = match operator {
            BinaryOperator::StrictEquality | BinaryOperator::Equality => {
                return Self::equality(span, operator, "", left, right);
            }
            BinaryOperator::StrictInequality | BinaryOperator::Inequality => {
                return Self::equality(span, operator, "!", left, right);
            }
            BinaryOperator::Addition if !numbers => {
                return match (left.display(None), right.display(None)) {
                    (Some(a), Some(b)) if left.ty == Type::String || right.ty == Type::String => {
                        let mut format = Format::default();
                        format.arg(a);
                        format.arg(b);
                        Ok(Value::atom(format.finish(), Type::String))
                    }
                    _ => unsupported(
                        span,
                        format!("{} + {} isn't supported", left.ty.js(), right.ty.js()),
                    ),
                };
            }
            BinaryOperator::Addition => ("+", Type::Number),
            BinaryOperator::Subtraction => ("-", Type::Number),
            BinaryOperator::Multiplication => ("*", Type::Number),
            BinaryOperator::Division => ("/", Type::Number),
            BinaryOperator::Remainder => ("%", Type::Number),
            BinaryOperator::LessThan => ("<", Type::Boolean),
            BinaryOperator::LessEqualThan => ("<=", Type::Boolean),
            BinaryOperator::GreaterThan => (">", Type::Boolean),
            BinaryOperator::GreaterEqualThan => (">=", Type::Boolean),
            _ => return unsupported(span, "this operator isn't supported here"),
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
        Ok(Value::compound(
            format!("{} {symbol} {}", left.operand(), right.operand()),
            ty,
        ))
    }

    fn equality(
        span: Span,
        operator: BinaryOperator,
        not: &str,
        left: &Value,
        right: &Value,
    ) -> Lowered<Value> {
        let loose = matches!(
            operator,
            BinaryOperator::Equality | BinaryOperator::Inequality
        );
        for (value, other) in [(left, right), (right, left)] {
            if let Type::Missing(missing) = other.ty {
                return match &value.ty {
                    // `==` doesn't tell null and undefined apart.
                    Type::Maybe(_, nullish) if loose || *nullish == missing => Ok(Value::compound(
                        format!("{not}{}.is_none()", value.operand()),
                        Type::Boolean,
                    )),
                    ty => unsupported(span, format!("this is {}, so it is never that", ty.js())),
                };
            }
        }
        let primitive = |ty: &Type| matches!(ty, Type::Number | Type::String | Type::Boolean);
        if left.ty == right.ty && primitive(&left.ty) {
            let symbol = if not.is_empty() { "==" } else { "!=" };
            return Ok(Value::compound(
                format!("{} {symbol} {}", left.operand(), right.operand()),
                Type::Boolean,
            ));
        }
        let ty = unify(&left.ty, &right.ty).filter(|ty| match ty {
            Type::Maybe(ty, _) => primitive(ty) || matches!(**ty, Type::Object(_)),
            ty => matches!(ty, Type::Object(_) | Type::Array(_)),
        });
        let Some(ty) = ty else {
            return unsupported(
                span,
                format!(
                    "comparing {} with {} isn't supported",
                    left.ty.js(),
                    right.ty.js()
                ),
            );
        };
        let left = Self::coerce(left.clone(), &ty, span)?;
        let right = Self::coerce(right.clone(), &ty, span)?;
        Ok(Value::compound(
            format!(
                "{not}ui::Data::same({}, {})",
                left.borrowed(),
                right.borrowed()
            ),
            Type::Boolean,
        ))
    }

    fn logical(
        &mut self,
        logical: &'a LogicalExpression<'a>,
        expected: Option<&Type>,
    ) -> Lowered<Value> {
        let left = self.expression(&logical.left, expected)?;
        if logical.operator == LogicalOperator::Coalesce {
            let Type::Maybe(ty, _) = &left.ty else {
                return unsupported(
                    logical.left.span(),
                    format!("this is {}, so the default is never used", left.ty.js()),
                );
            };
            let right = self.typed(&logical.right, ty)?;
            return Ok(Value::compound(
                format!(
                    "match {} {{ Some(it) => it, None => {} }}",
                    left.owned(),
                    right.owned()
                ),
                (**ty).clone(),
            ));
        }
        let right = self.expression(&logical.right, expected)?;
        if left.ty != right.ty || !matches!(left.ty, Type::Boolean | Type::String | Type::Number) {
            return unsupported(
                logical.span,
                format!(
                    "`&&` and `||` of {} and {} is only supported as a condition",
                    left.ty.js(),
                    right.ty.js()
                ),
            );
        }
        if left.ty == Type::Boolean {
            return Ok(connect(logical.operator, &left, &right));
        }
        let truthy = Self::truthy(&Value::place("__left", left.ty.clone()));
        let truthy = truthy.expect("primitives have one").owned();
        let (then, otherwise) = match logical.operator {
            LogicalOperator::And => (right.owned(), "__left".to_string()),
            _ => ("__left".to_string(), right.owned()),
        };
        Ok(Value::compound(
            format!(
                "{{ let __left = {}; if {truthy} {{ {then} }} else {{ {otherwise} }} }}",
                left.owned()
            ),
            left.ty,
        ))
    }

    fn member(&mut self, member: &'a StaticMemberExpression<'a>) -> Lowered<Value> {
        let property = member.property.name.as_str();
        if member.optional {
            return unsupported(member.span, "optional chaining isn't supported");
        }
        match member.object.get_inner_expression() {
            Expression::Identifier(id) => match self.binding(&id.name, id.span)? {
                Some(Binding::Params(names)) => {
                    return match names.iter().position(|name| name == property) {
                        Some(index) => Ok(Value::atom(
                            format!("params[{index}].clone()"),
                            Type::String,
                        )),
                        None => unsupported(
                            member.span,
                            format!("this route has no parameter `{property}`"),
                        ),
                    };
                }
                Some(Binding::Page) => {
                    return unsupported(
                        member.span,
                        "of `page`, only `page.url.pathname` is supported",
                    );
                }
                _ => {}
            },
            Expression::StaticMemberExpression(url) if property == "pathname" => {
                if let Expression::Identifier(id) = url.object.get_inner_expression()
                    && url.property.name == "url"
                    && matches!(self.binding(&id.name, id.span)?, Some(Binding::Page))
                {
                    return Ok(Value::atom("ui::pathname()", Type::String));
                }
            }
            _ => {}
        }
        let object = self.expression(&member.object, None)?;
        match (&object.ty, property) {
            (Type::Object(index), _) => {
                let Some(ty) = self.objects.field(*index, property) else {
                    return unsupported(member.span, format!("this object has no `{property}`"));
                };
                Ok(Value::atom(
                    format!(
                        "{}.{}.get()",
                        object.operand(),
                        rust_name(property, member.span)?
                    ),
                    ty.clone(),
                ))
            }
            (Type::String, "length") => Ok(Value::atom(
                format!("ui::string_length({})", object.borrowed()),
                Type::Number,
            )),
            (Type::Array(_), "length") => Ok(Value::atom(
                format!("{}.length()", object.operand()),
                Type::Number,
            )),
            (Type::Event, "key") => Ok(Value::atom(
                format!("{}.key()", object.operand()),
                Type::String,
            )),
            (Type::Maybe(ty, nullish), _) if matches!(**ty, Type::Object(_)) => unsupported(
                member.span,
                format!(
                    "this may be {}, which isn't ruled out by checking it first; give a default \
                     with `??`",
                    nullish.text()
                ),
            ),
            (ty, _) => unsupported(
                member.span,
                format!("`{property}` of {} isn't supported", ty.js()),
            ),
        }
    }

    fn array(
        &mut self,
        array: &'a Expression<'a>,
        elements: &'a [ArrayExpressionElement<'a>],
        expected: Option<&Type>,
    ) -> Lowered<Value> {
        let mut item = match expected {
            Some(Type::Array(item)) => Some((**item).clone()),
            _ => None,
        };
        let mut steps = Vec::new();
        for element in elements {
            match element {
                ArrayExpressionElement::SpreadElement(spread) => {
                    let ty = item.clone().map(|item| Type::Array(Box::new(item)));
                    let value = self.expression(&spread.argument, ty.as_ref())?;
                    let Type::Array(inner) = &value.ty else {
                        return unsupported(spread.span, "only arrays can be spread here");
                    };
                    if item.get_or_insert_with(|| (**inner).clone()) != &**inner {
                        return unsupported(spread.span, "the elements must have the same type");
                    }
                    steps.push((true, format!("{}.to_vec()", value.operand())));
                }
                ArrayExpressionElement::Elision(hole) => {
                    return unsupported(hole.span, "holes aren't supported");
                }
                element => {
                    let element = element.as_expression().expect("the other cases");
                    let value = self.expression(element, item.as_ref())?;
                    let ty = item.get_or_insert_with(|| value.ty.clone());
                    let value = Self::coerce(value, ty, element.span())?;
                    steps.push((false, value.owned()));
                }
            }
        }
        let Some(item) = item else {
            return unsupported(
                array.span(),
                "what this array holds isn't known; annotate it, as in `$state<string[]>([])`",
            );
        };
        Self::check_data(&item, array)?;
        let code = if steps.iter().any(|(spread, _)| *spread) {
            let mut code = "{ let mut __items = Vec::new(); ".to_string();
            for (spread, value) in steps {
                let method = if spread { "extend" } else { "push" };
                let _ = write!(code, "__items.{method}({value}); ");
            }
            code.push_str("ui::List::new(__items) }");
            code
        } else {
            let values: Vec<String> = steps.into_iter().map(|(_, value)| value).collect();
            format!("ui::List::new(vec![{}])", values.join(", "))
        };
        Ok(Value::compound(code, Type::Array(Box::new(item))))
    }

    fn object_literal(
        &mut self,
        object: &'a ObjectExpression<'a>,
        expected: Option<&Type>,
    ) -> Lowered<Value> {
        let expected = match expected {
            Some(Type::Object(index)) => Some(*index),
            _ => None,
        };
        let mut values: Vec<(String, Value)> = Vec::new();
        for property in &object.properties {
            let ObjectPropertyKind::ObjectProperty(property) = property else {
                return unsupported(
                    property.span(),
                    "methods and spreads aren't supported in objects",
                );
            };
            let PropertyKey::StaticIdentifier(key) = &property.key else {
                return unsupported(property.key.span(), "this key isn't supported");
            };
            let key = key.name.to_string();
            if values.iter().any(|(name, _)| *name == key) {
                return unsupported(property.span, format!("`{key}` is here twice"));
            }
            let value = if let Some(object) = expected {
                let Some(ty) = self.objects.field(object, &key).cloned() else {
                    return unsupported(
                        property.span,
                        format!("this object's type has no `{key}`"),
                    );
                };
                self.typed(&property.value, &ty)?
            } else {
                let value = self.expression(&property.value, None)?;
                Self::check_data(&value.ty, &property.value)?;
                value
            };
            values.push((key, value));
        }
        let ty = if let Some(index) = expected {
            Type::Object(index)
        } else {
            let fields = values
                .iter()
                .map(|(name, value)| (name.clone(), value.ty.clone()))
                .collect();
            self.objects.intern("Object", fields)
        };
        let Type::Object(index) = ty else {
            unreachable!("objects have object types")
        };
        let declared = &self.objects.all[index];
        // Evaluated as written, passed as declared.
        let ordered = values
            .iter()
            .map(|(name, _)| name)
            .eq(declared.fields.iter().map(|(name, _)| name));
        let mut arguments = String::new();
        for (name, ty) in &declared.fields {
            let position = values.iter().position(|(key, _)| key == name);
            let _ = match (position, ty) {
                (Some(position), _) if ordered => {
                    write!(arguments, "{}, ", values[position].1.owned())
                }
                (Some(position), _) => write!(arguments, "__{position}, "),
                (None, Type::Maybe(_, Nullish::Undefined)) => write!(arguments, "None, "),
                (None, _) => return unsupported(object.span, format!("this needs a `{name}`")),
            };
        }
        let mut code = format!("{}::new({arguments})", declared.name);
        if !ordered {
            let mut block = "{ ".to_string();
            for (position, (_, value)) in values.iter().enumerate() {
                let _ = write!(block, "let __{position} = {}; ", value.owned());
            }
            code = format!("{block}{code} }}");
        }
        Ok(Value::compound(code, ty))
    }

    fn call(&mut self, call: &'a CallExpression<'a>) -> Lowered<Value> {
        if call.optional {
            return unsupported(call.span, "optional chaining isn't supported");
        }
        match call.callee.get_inner_expression() {
            Expression::Identifier(id) => {
                let Some(binding) = self.binding(&id.name, id.span)? else {
                    return self.global_call(call, id);
                };
                let types = match &binding {
                    Binding::Method(function) | Binding::Function(function) => {
                        function.params.clone()
                    }
                    Binding::Numeric(function) => function
                        .params
                        .iter()
                        .map(|ty| match ty {
                            AbiType::Bool => Type::Boolean,
                            _ => Type::Number,
                        })
                        .collect(),
                    Binding::Prop {
                        ty: Type::Function(params, _),
                        ..
                    } => params.clone(),
                    Binding::Unusable(why) => return unsupported(id.span, why.clone()),
                    Binding::Error => {
                        return unsupported(
                            id.span,
                            "`error` can only be called as a statement of `load`",
                        );
                    }
                    _ => return unsupported(id.span, format!("`{}` can't be called", id.name)),
                };
                let count = types.len();
                let mut values = Vec::new();
                for (argument, ty) in arguments(call.span, &call.arguments, count..=count)?
                    .into_iter()
                    .zip(&types)
                {
                    values.push(self.typed(argument, ty)?);
                }
                Self::invoke(&binding, values, call.span, false)
            }
            Expression::StaticMemberExpression(member) => self.method_call(call, member),
            other => unsupported(other.span(), "this can't be called"),
        }
    }

    /// Calls a function. With `extra`, `arguments` may be more than it takes, as in JS.
    fn invoke(
        function: &Binding,
        mut arguments: Vec<Value>,
        span: Span,
        extra: bool,
    ) -> Lowered<Value> {
        let (callee, params, ret, first) = match function {
            Binding::Method(function) => (
                format!("Self::{}", function.name),
                &function.params,
                &function.ret,
                "&this, ",
            ),
            Binding::Function(function) => {
                (function.name.clone(), &function.params, &function.ret, "")
            }
            Binding::Prop {
                name,
                ty: Type::Function(params, ret),
            } => (format!("(this.{name})()"), params, &**ret, ""),
            Binding::Numeric(function) => return Self::numeric_call(function, &arguments, span),
            _ => return unsupported(span, "this can't be called"),
        };
        if extra {
            arguments.truncate(params.len());
        }
        if arguments.len() != params.len() {
            return unsupported(
                span,
                "this function takes parameters that aren't passed here",
            );
        }
        let mut code = first.to_string();
        for (value, ty) in arguments.into_iter().zip(params) {
            let _ = write!(code, "{}, ", Self::coerce(value, ty, span)?.owned());
        }
        Ok(Value::atom(format!("{callee}({code})"), ret.clone()))
    }

    /// Calls a function the islands' backend compiled.
    fn numeric_call(function: &NumericFn, arguments: &[Value], span: Span) -> Lowered<Value> {
        let mut code = String::new();
        for (value, ty) in arguments.iter().zip(&function.params) {
            let converted = match ty {
                AbiType::Bool => format!("i32::from({})", value.owned()),
                // The analysis proved that the value is one, so the cast is exact.
                AbiType::I32 => format!("{} as i32", value.operand()),
                AbiType::U32 => format!("{} as u32", value.operand()),
                AbiType::F64 => value.owned(),
                _ => return unsupported(span, "this function takes more than numbers"),
            };
            let _ = write!(code, "{converted}, ");
        }
        let code = format!("{}({code})", function.path);
        Ok(match &function.ret {
            None => Value::atom(code, Type::Void),
            Some(AbiType::F64) => Value::atom(code, Type::Number),
            Some(AbiType::I32 | AbiType::U32) => {
                Value::atom(format!("f64::from({code})"), Type::Number)
            }
            Some(AbiType::Bool) => Value::compound(format!("{code} != 0"), Type::Boolean),
            Some(_) => return unsupported(span, "this function returns more than a number"),
        })
    }

    fn global_call(
        &mut self,
        call: &'a CallExpression<'a>,
        id: &IdentifierReference<'a>,
    ) -> Lowered<Value> {
        let argument = |count| arguments(call.span, &call.arguments, count);
        match id.name.as_str() {
            "Number" => {
                let value = self.expression(argument(1..=1)?[0], None)?;
                match &value.ty {
                    Type::Number => Ok(value),
                    Type::String => Ok(Value::atom(
                        format!("ui::number_from_string({})", value.borrowed()),
                        Type::Number,
                    )),
                    ty => unsupported(
                        call.span,
                        format!("converting {} to a number isn't supported", ty.js()),
                    ),
                }
            }
            "String" => {
                let text = self.text_of(argument(1..=1)?[0], None)?;
                Ok(Value::atom(format!("({text}).to_string()"), Type::String))
            }
            name if name.starts_with('$') => {
                unsupported(call.span, format!("`{name}` isn't supported, or not here"))
            }
            name => unsupported(id.span, format!("`{name}` isn't supported")),
        }
    }

    fn method_call(
        &mut self,
        call: &'a CallExpression<'a>,
        member: &'a StaticMemberExpression<'a>,
    ) -> Lowered<Value> {
        let method = member.property.name.as_str();
        if member.optional {
            return unsupported(member.span, "optional chaining isn't supported");
        }
        if let Expression::Identifier(id) = member.object.get_inner_expression()
            && self.binding(&id.name, id.span)?.is_none()
        {
            return self.global_method(call, &id.name, method);
        }
        let object = self.expression(&member.object, None)?;
        let receiver = object.operand();
        match (&object.ty, method) {
            (Type::Array(item), _) => self.array_method(call, &object, item, method),
            (Type::Event, "preventDefault") => {
                arguments(call.span, &call.arguments, 0..=0)?;
                Ok(Value::atom(
                    format!("{receiver}.prevent_default()"),
                    Type::Void,
                ))
            }
            (Type::String, "trim") => {
                arguments(call.span, &call.arguments, 0..=0)?;
                Ok(Value::atom(
                    format!("ui::js_trim({})", object.borrowed()),
                    Type::String,
                ))
            }
            (Type::String, "toUpperCase" | "toLowerCase") => {
                arguments(call.span, &call.arguments, 0..=0)?;
                let rust = if method == "toUpperCase" {
                    "to_uppercase"
                } else {
                    "to_lowercase"
                };
                Ok(Value::atom(format!("{receiver}.{rust}()"), Type::String))
            }
            (Type::String, "startsWith" | "endsWith" | "includes") => {
                let text = arguments(call.span, &call.arguments, 1..=1)?[0];
                let text = self.typed(text, &Type::String)?;
                let rust = match method {
                    "startsWith" => "starts_with",
                    "endsWith" => "ends_with",
                    _ => "contains",
                };
                Ok(Value::atom(
                    format!("{receiver}.{rust}(({}).as_str())", text.owned()),
                    Type::Boolean,
                ))
            }
            (Type::String | Type::Number | Type::Boolean, "toString") => {
                arguments(call.span, &call.arguments, 0..=0)?;
                let text = object.display(None).unwrap_or_default();
                Ok(Value::atom(format!("({text}).to_string()"), Type::String))
            }
            (ty, _) => unsupported(
                call.span,
                format!("`{method}` of {} isn't supported", ty.js()),
            ),
        }
    }

    fn array_method(
        &mut self,
        call: &'a CallExpression<'a>,
        array: &Value,
        item: &Type,
        method: &str,
    ) -> Lowered<Value> {
        let argument = |count| arguments(call.span, &call.arguments, count);
        let receiver = array.operand();
        match method {
            "push" => {
                let value = self.typed(argument(1..=1)?[0], item)?;
                Ok(Value::atom(
                    format!("{receiver}.push({})", value.owned()),
                    Type::Number,
                ))
            }
            "filter" | "some" | "every" => {
                let callback = argument(1..=1)?[0];
                let (callback, _) = self.callback(callback, item, Some(&Type::Boolean))?;
                let ty = if method == "filter" {
                    array.ty.clone()
                } else {
                    Type::Boolean
                };
                Ok(Value::atom(format!("{receiver}.{method}({callback})"), ty))
            }
            "map" => {
                let (callback, ty) = self.callback(argument(1..=1)?[0], item, None)?;
                Ok(Value::atom(
                    format!("{receiver}.map({callback})"),
                    Type::Array(Box::new(ty)),
                ))
            }
            "includes" if matches!(item, Type::Number | Type::String | Type::Boolean) => {
                let value = self.typed(argument(1..=1)?[0], item)?;
                // `includes` finds NaN, which isn't `===` itself.
                if *item == Type::Number {
                    return unsupported(call.span, "`includes` of numbers isn't supported");
                }
                Ok(Value::atom(
                    format!("{receiver}.to_vec().contains(&{})", value.owned()),
                    Type::Boolean,
                ))
            }
            "join" if *item == Type::String => {
                let separator = self.typed(argument(1..=1)?[0], &Type::String)?;
                Ok(Value::atom(
                    format!("{receiver}.to_vec().join(({}).as_str())", separator.owned()),
                    Type::String,
                ))
            }
            _ => unsupported(
                call.span,
                format!("`{method}` of this array isn't supported"),
            ),
        }
    }

    /// The function given to an array method, which calls it at once. `ret` is what it must
    /// return.
    fn callback(
        &mut self,
        expression: &'a Expression<'a>,
        item: &Type,
        ret: Option<&Type>,
    ) -> Lowered<(String, Type)> {
        let Expression::ArrowFunctionExpression(arrow) = expression.get_inner_expression() else {
            return unsupported(expression.span(), "this must be an arrow function");
        };
        self.closures.push(false);
        let result = self.arrow(arrow, std::slice::from_ref(item), ret);
        self.closures.pop();
        let (params, body, ty) = result?;
        Self::check_data(&ty, expression)?;
        Ok((format!("|{}| {{ {body} }}", params.join(", ")), ty))
    }

    /// An arrow function's parameters, body and the type it returns.
    fn arrow(
        &mut self,
        arrow: &'a ArrowFunctionExpression<'a>,
        types: &[Type],
        ret: Option<&Type>,
    ) -> Lowered<(Vec<String>, String, Type)> {
        if arrow.r#async {
            return unsupported(arrow.span, "async functions aren't supported");
        }
        self.scoped(|this| {
            let params = this.params(&arrow.params, types)?;
            for (param, ty) in arrow.params.items.iter().zip(types) {
                if let Some(annotation) = &param.type_annotation
                    && this.resolve(&annotation.type_annotation)? != *ty
                {
                    return unsupported(param.span, format!("this parameter is {} here", ty.js()));
                }
            }
            let (body, ty) = match (&arrow.body, ret) {
                (ArrowFunctionBody::FunctionBody(body), Some(ret)) => {
                    let outer = std::mem::replace(&mut this.ret, Return::Value(ret.clone()));
                    let code = this.body(&body.statements, body.span);
                    this.ret = outer;
                    (code?, ret.clone())
                }
                (ArrowFunctionBody::FunctionBody(body), None) => {
                    return unsupported(body.span, "this function must be a single expression");
                }
                (body, ret) => {
                    let expression = body.as_expression().expect("the other case");
                    match ret {
                        Some(Type::Void) => (format!("{};", this.discard(expression)?), Type::Void),
                        Some(ret) => (this.typed(expression, ret)?.owned(), ret.clone()),
                        None => {
                            let value = this.expression(expression, None)?;
                            (value.owned(), value.ty)
                        }
                    }
                }
            };
            Ok((params, body, ty))
        })
    }

    /// An arrow function as a value that outlives the current code.
    fn function_value(
        &mut self,
        arrow: &'a ArrowFunctionExpression<'a>,
        ty: &Type,
    ) -> Lowered<Value> {
        let closure = self.arrow_closure(arrow, ty)?;
        Ok(self.function_from(&closure, ty))
    }

    /// An arrow function of type `ty` as a closure that outlives the current code.
    pub(super) fn arrow_closure(
        &mut self,
        arrow: &'a ArrowFunctionExpression<'a>,
        ty: &Type,
    ) -> Lowered<String> {
        let Type::Function(params, ret) = ty else {
            unreachable!("only for function types")
        };
        self.closures.push(true);
        let result = self.arrow(arrow, params, Some(ret));
        self.closures.pop();
        let (names, body, _) = result?;
        Ok(self.closure(&names.join(", "), &body))
    }

    fn function_from(&self, closure: &str, ty: &Type) -> Value {
        Value::atom(
            format!(
                "ui::Function::<{}>(Rc::new({closure}))",
                self.objects.signature(ty)
            ),
            ty.clone(),
        )
    }

    /// What `$derived.by` computes, and its type.
    pub(super) fn computation(
        &mut self,
        function: &'a Expression<'a>,
        annotation: Option<Type>,
    ) -> Lowered<(String, Type)> {
        let Expression::ArrowFunctionExpression(arrow) = function.get_inner_expression() else {
            return unsupported(function.span(), "this must be an arrow function");
        };
        let annotation = match (&arrow.return_type, annotation) {
            (Some(ty), None) => Some(self.resolve(&ty.type_annotation)?),
            (_, annotation) => annotation,
        };
        if annotation.is_none() && matches!(arrow.body, ArrowFunctionBody::FunctionBody(_)) {
            return unsupported(function.span(), "annotate what this function returns");
        }
        self.closures.push(true);
        let result = self.arrow(arrow, &[], annotation.as_ref());
        self.closures.pop();
        let (_, body, ty) = result?;
        Ok((self.closure("", &body), ty))
    }

    /// A Rust closure that owns copies of what it uses.
    pub(super) fn closure(&self, params: &str, body: &str) -> String {
        let words: std::collections::BTreeSet<&str> = body
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .collect();
        let mut out = String::new();
        if words.contains("this") {
            out.push_str("let this = Rc::clone(&this); ");
        }
        let mut names = std::collections::BTreeSet::new();
        for binding in self.scopes.iter().flat_map(|scope| scope.values()) {
            match binding {
                Binding::Local { name, ty, .. } if !ty.is_copy() => {
                    names.insert(name);
                }
                Binding::Item { name, .. } => {
                    names.insert(name);
                }
                _ => {}
            }
        }
        for name in names {
            if words.contains(name.strip_prefix("r#").unwrap_or(name)) {
                let _ = write!(out, "let {name} = {name}.clone(); ");
            }
        }
        if out.is_empty() {
            format!("move |{params}| {{ {body} }}")
        } else {
            format!("{{ {out} move |{params}| {{ {body} }} }}")
        }
    }

    fn global_method(
        &mut self,
        call: &'a CallExpression<'a>,
        global: &str,
        method: &str,
    ) -> Lowered<Value> {
        if (global, method) == ("console", "log") {
            return self.console_log(call);
        }
        let rust = match (global, method) {
            ("Math", "floor" | "ceil" | "trunc" | "abs" | "sqrt") => format!("f64::{method}"),
            ("Math", "round") => "ui::round".into(),
            ("Number", "isNaN") => "f64::is_nan".into(),
            ("Number", "isFinite") => "f64::is_finite".into(),
            ("Number", "isInteger") => "f64::fract".into(),
            _ => {
                return unsupported(call.span, format!("`{global}.{method}` isn't supported"));
            }
        };
        let argument = arguments(call.span, &call.arguments, 1..=1)?[0];
        let value = self.typed(argument, &Type::Number)?;
        let code = format!("{rust}({})", value.owned());
        Ok(match method {
            // The fraction of an infinity is NaN.
            "isInteger" => Value::compound(format!("{code} == 0.0"), Type::Boolean),
            "isNaN" | "isFinite" => Value::atom(code, Type::Boolean),
            _ => Value::atom(code, Type::Number),
        })
    }

    fn console_log(&mut self, call: &'a CallExpression<'a>) -> Lowered<Value> {
        // More arguments could make the first a format.
        let argument = arguments(call.span, &call.arguments, 1..=1)?[0];
        let value = self.expression(argument, None)?;
        let text = match value.ty {
            // It prints -0, which `String` doesn't.
            Type::Number => format!("ui::inspect_number({})", value.owned()),
            Type::String | Type::Boolean => value.display(None).unwrap_or_default(),
            _ => {
                return unsupported(
                    argument.span(),
                    format!("printing {} isn't supported", value.ty.js()),
                );
            }
        };
        Ok(Value::atom(
            format!("ui::console_log(&({text}).to_string())"),
            Type::Void,
        ))
    }
}

/// A value as an operand that can be used up.
fn owned_operand(value: &Value) -> String {
    let owned = value.owned();
    if owned == value.operand() {
        owned
    } else {
        format!("({owned})")
    }
}

fn connect(operator: LogicalOperator, left: &Value, right: &Value) -> Value {
    let symbol = match operator {
        LogicalOperator::And => "&&",
        _ => "||",
    };
    Value::compound(
        format!("{} {symbol} {}", left.operand(), right.operand()),
        Type::Boolean,
    )
}

pub(super) fn arguments<'a>(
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
    } else {
        let count = count.start();
        let plural = if *count == 1 { "" } else { "s" };
        unsupported(span, format!("this must have {count} argument{plural}"))
    }
}
