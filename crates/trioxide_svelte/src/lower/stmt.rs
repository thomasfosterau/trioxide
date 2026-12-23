//! Statements.

use std::fmt::Write as _;

use oxc_ast::ast::{
    AssignmentTarget, BindingPattern, CallExpression, Expression, ForOfStatement, ForStatementLeft,
    FormalParameters, SimpleAssignmentTarget, Statement, VariableDeclaration,
    VariableDeclarationKind,
};
use oxc_span::GetSpan as _;
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, UpdateOperator};
use trioxide_common::Span;

use super::{Binding, Lowered, Lowerer, Return, rust_name, unsupported};
use crate::types::{Type, Value};

/// Something that can be assigned to.
pub(super) struct Place {
    ty: Type,
    /// The variable's Rust name, or an expression for its slot.
    code: String,
    /// Its value.
    read: String,
    kind: PlaceKind,
}

#[derive(PartialEq)]
enum PlaceKind {
    Local,
    /// `code` names the slot.
    Slot,
    /// `code` evaluates to an object's slot.
    Field,
}

impl<'a> Lowerer<'a> {
    /// A function's statements, which must return if it has to return a value.
    pub(super) fn body(&mut self, statements: &'a [Statement<'a>], span: Span) -> Lowered<String> {
        let mut code = String::new();
        self.scoped(|this| this.statements(statements, &mut code));
        let needs_return = !matches!(&self.ret, Return::Value(Type::Void) | Return::None);
        if needs_return
            && !statements
                .last()
                .is_some_and(|last| self.always_returns(last))
        {
            return unsupported(
                Span::new(span.end - 1, span.end),
                "this function can end without returning a value",
            );
        }
        Ok(code)
    }

    /// Lowers what it can, recording an error for each statement it can't.
    fn statements(&mut self, statements: &'a [Statement<'a>], out: &mut String) {
        for statement in statements {
            let result = self.statement(statement, out);
            self.record(result);
        }
    }

    fn block_statement(&mut self, statement: &'a Statement<'a>, out: &mut String) {
        out.push('{');
        self.scoped(|this| match statement {
            Statement::BlockStatement(block) => this.statements(&block.body, out),
            statement => this.statements(std::slice::from_ref(statement), out),
        });
        out.push('}');
    }

    pub(super) fn statement(
        &mut self,
        statement: &'a Statement<'a>,
        out: &mut String,
    ) -> Lowered<()> {
        match statement {
            Statement::EmptyStatement(_) => Ok(()),
            Statement::BlockStatement(_) => {
                self.block_statement(statement, out);
                Ok(())
            }
            Statement::VariableDeclaration(variables) => self.variables(variables, out),
            Statement::ExpressionStatement(statement) => {
                if let Expression::CallExpression(call) = &statement.expression
                    && self.is_error(call)
                {
                    return self.http_error(call, out);
                }
                let code = self.discard(&statement.expression)?;
                let _ = writeln!(out, "{code};");
                Ok(())
            }
            Statement::IfStatement(branch) => {
                let test = self.condition(&branch.test)?;
                let _ = write!(out, "if {} ", test.owned());
                self.block_statement(&branch.consequent, out);
                if let Some(alternate) = &branch.alternate {
                    out.push_str(" else ");
                    self.block_statement(alternate, out);
                }
                out.push('\n');
                Ok(())
            }
            Statement::ReturnStatement(statement) => {
                let argument = statement.argument.as_ref();
                self.return_statement(statement.span, argument, out)
            }
            Statement::ForOfStatement(each) if !each.r#await => self.for_of(each, out),
            Statement::BreakStatement(jump) if jump.label.is_none() => {
                out.push_str("break;");
                Ok(())
            }
            Statement::ContinueStatement(jump) if jump.label.is_none() => {
                out.push_str("continue;");
                Ok(())
            }
            other => unsupported(
                other.span(),
                "this statement isn't supported here (a function of a module that only computes \
                 with numbers can have any loop)",
            ),
        }
    }

    fn return_statement(
        &mut self,
        span: Span,
        argument: Option<&'a Expression<'a>>,
        out: &mut String,
    ) -> Lowered<()> {
        match (self.ret.clone(), argument) {
            (Return::Value(Type::Void), None) => out.push_str("return;"),
            (Return::Value(Type::Void), Some(argument)) => {
                return unsupported(
                    argument.span(),
                    "annotate the function's return type to return a value",
                );
            }
            (Return::Value(ty), Some(argument)) => {
                let value = self.typed(argument, &ty)?;
                let _ = writeln!(out, "return {};", value.owned());
            }
            (Return::Load(expected), Some(argument)) => {
                let value = match &expected {
                    Some(ty) => self.typed(argument, ty)?,
                    None => self.expression(argument, None)?,
                };
                if !matches!(value.ty, Type::Object(_)) {
                    return unsupported(argument.span(), "`load` must return an object");
                }
                let _ = writeln!(out, "return Ok({});", value.owned());
                self.ret = Return::Load(Some(value.ty));
            }
            (Return::Value(_) | Return::Load(_), None) => {
                return unsupported(span, "this must return a value");
            }
            (Return::None, _) => return unsupported(span, "there is nothing to return from"),
        }
        Ok(())
    }

    fn is_error(&mut self, call: &CallExpression<'a>) -> bool {
        let Expression::Identifier(id) = &call.callee else {
            return false;
        };
        matches!(self.binding(&id.name, id.span), Ok(Some(Binding::Error)))
    }

    /// `error(status, message)`.
    fn http_error(&mut self, call: &'a CallExpression<'a>, out: &mut String) -> Lowered<()> {
        if !matches!(self.ret, Return::Load(_)) || !self.closures.is_empty() {
            return unsupported(call.span, "`error` can only be called directly in `load`");
        }
        let passed = super::expr::arguments(call.span, &call.arguments, 2..=2)?;
        match passed[0].get_inner_expression() {
            Expression::NumericLiteral(status) if (400.0..=599.0).contains(&status.value) => {}
            other => return unsupported(other.span(), "the status must be a number, 400 to 599"),
        }
        let status = self.typed(passed[0], &Type::Number)?;
        let message = self.typed(passed[1], &Type::String)?;
        let _ = writeln!(
            out,
            "return Err(ui::HttpError {{ status: {}, message: {} }});",
            status.owned(),
            message.owned()
        );
        Ok(())
    }

    fn always_returns(&mut self, statement: &Statement<'a>) -> bool {
        match statement {
            Statement::ReturnStatement(_) => true,
            Statement::BlockStatement(block) => block
                .body
                .last()
                .is_some_and(|last| self.always_returns(last)),
            Statement::IfStatement(branch) => {
                self.always_returns(&branch.consequent)
                    && branch
                        .alternate
                        .as_ref()
                        .is_some_and(|alternate| self.always_returns(alternate))
            }
            Statement::ExpressionStatement(statement) => match &statement.expression {
                Expression::CallExpression(call) => self.is_error(call),
                _ => false,
            },
            _ => false,
        }
    }

    fn variables(
        &mut self,
        variables: &'a VariableDeclaration<'a>,
        out: &mut String,
    ) -> Lowered<()> {
        let constant = match variables.kind {
            VariableDeclarationKind::Const => true,
            VariableDeclarationKind::Let => false,
            _ => return unsupported(variables.span, "only `let` and `const` are supported"),
        };
        for declarator in &variables.declarations {
            if let BindingPattern::BindingIdentifier(id) = &declarator.id {
                self.bind(&id.name, Binding::Unusable(String::new()));
            }
            let Some(init) = &declarator.init else {
                return unsupported(declarator.span, "this variable needs an initial value");
            };
            let annotation = match &declarator.type_annotation {
                Some(annotation) => Some(self.resolve(&annotation.type_annotation)?),
                None => None,
            };
            let value = self.expression(init, annotation.as_ref())?;
            let value = Self::annotated(value, annotation, init.span())?;
            Self::check_data(&value.ty, init)?;
            let name = self.local(&declarator.id, value.ty.clone(), constant)?;
            let _ = writeln!(
                out,
                "let {} {name} = {};",
                if constant { "" } else { "mut" },
                value.owned()
            );
        }
        Ok(())
    }

    /// Declares a local variable and returns its Rust name. Rust's block scoping and shadowing
    /// are JS's, so it keeps its name.
    pub(super) fn local(
        &mut self,
        pattern: &'a BindingPattern<'a>,
        ty: Type,
        constant: bool,
    ) -> Lowered<String> {
        let BindingPattern::BindingIdentifier(id) = pattern else {
            return unsupported(pattern.span(), "destructuring isn't supported here");
        };
        let name = rust_name(&id.name, id.span)?;
        let binding = Binding::Local {
            name: name.clone(),
            ty,
            constant,
            depth: self.closures.len(),
        };
        self.bind(&id.name, binding);
        Ok(name)
    }

    /// Declares a function's parameters and returns their Rust names. `types` may be more than
    /// it takes.
    pub(super) fn params(
        &mut self,
        params: &'a FormalParameters<'a>,
        types: &[Type],
    ) -> Lowered<Vec<String>> {
        if let Some(rest) = &params.rest {
            return unsupported(rest.span, "rest parameters aren't supported");
        }
        if let Some(extra) = params.items.get(types.len()) {
            return unsupported(extra.span, "nothing is passed for this parameter");
        }
        let mut names = Vec::new();
        for (index, ty) in types.iter().enumerate() {
            let Some(param) = params.items.get(index) else {
                names.push("_".into());
                continue;
            };
            if param.initializer.is_some() || param.optional {
                return unsupported(param.span, "optional parameters aren't supported");
            }
            names.push(self.local(&param.pattern, ty.clone(), true)?);
        }
        Ok(names)
    }

    /// `for (const item of array)`: as in JS, it sees elements the loop adds.
    fn for_of(&mut self, each: &'a ForOfStatement<'a>, out: &mut String) -> Lowered<()> {
        let array = self.expression(&each.right, None)?;
        let Type::Array(item) = &array.ty else {
            return unsupported(each.right.span(), "only arrays can be iterated");
        };
        let ForStatementLeft::VariableDeclaration(variables) = &each.left else {
            return unsupported(each.left.span(), "declare the variable here, with `const`");
        };
        if variables.kind != VariableDeclarationKind::Const {
            return unsupported(variables.span, "declare the variable with `const`");
        }
        let _ = write!(
            out,
            "{{ let __array = {}; let mut __next = 0; while let Some(__item) = __array.at(__next) \
             {{ __next += 1; ",
            array.owned()
        );
        let (item, id) = ((**item).clone(), &variables.declarations[0].id);
        self.scoped(|this| {
            let name = this.local(id, item, true)?;
            let _ = write!(out, "let {name} = __item; ");
            this.block_statement(&each.body, out);
            Ok(())
        })?;
        out.push_str("} }\n");
        Ok(())
    }

    /// Lowers an expression whose value is unused.
    pub(super) fn discard(&mut self, expression: &'a Expression<'a>) -> Lowered<String> {
        match expression.get_inner_expression() {
            Expression::AssignmentExpression(assignment) => {
                let operator = match assignment.operator {
                    AssignmentOperator::Assign => None,
                    operator => match operator.to_binary_operator() {
                        Some(operator) => Some(operator),
                        None => {
                            return unsupported(
                                assignment.span,
                                "logical assignment isn't supported",
                            );
                        }
                    },
                };
                let place = match &assignment.left {
                    AssignmentTarget::AssignmentTargetIdentifier(id) => {
                        self.variable(&id.name, id.span)?
                    }
                    AssignmentTarget::StaticMemberExpression(member) => {
                        self.field(&member.object, &member.property.name, member.span)?
                    }
                    other => {
                        return unsupported(
                            other.span(),
                            "only variables and properties can be assigned",
                        );
                    }
                };
                let Some(operator) = operator else {
                    let value = self.typed(&assignment.right, &place.ty)?;
                    return Ok(set(&place, &value));
                };
                self.change(assignment.span, &place, operator, Some(&assignment.right))
            }
            Expression::UpdateExpression(update) => {
                let (place, operator) = self.update(update)?;
                self.change(update.span, &place, operator, None)
            }
            inner @ Expression::CallExpression(_) => {
                let value = self.expression(inner, None)?;
                Ok(value.operand())
            }
            other => unsupported(other.span(), "this isn't supported as a statement"),
        }
    }

    fn update(
        &mut self,
        update: &'a oxc_ast::ast::UpdateExpression<'a>,
    ) -> Lowered<(Place, BinaryOperator)> {
        let place = match &update.argument {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                self.variable(&id.name, id.span)?
            }
            SimpleAssignmentTarget::StaticMemberExpression(member) => {
                self.field(&member.object, &member.property.name, member.span)?
            }
            other => {
                return unsupported(other.span(), "only variables and properties can be updated");
            }
        };
        if place.ty != Type::Number {
            return unsupported(update.span, "only numbers can be updated");
        }
        let operator = match update.operator {
            UpdateOperator::Increment => BinaryOperator::Addition,
            UpdateOperator::Decrement => BinaryOperator::Subtraction,
        };
        Ok((place, operator))
    }

    /// `place++` and the like as an expression.
    pub(super) fn update_value(
        &mut self,
        update: &'a oxc_ast::ast::UpdateExpression<'a>,
    ) -> Lowered<Value> {
        let (place, operator) = self.update(update)?;
        let symbol = symbol(operator);
        let (get, set) = match place.kind {
            PlaceKind::Local => (place.code.clone(), format!("{} = __new;", place.code)),
            PlaceKind::Slot => (place.read.clone(), format!("{}.set(__new);", place.code)),
            PlaceKind::Field => ("__slot.get()".into(), "__slot.set(__new);".into()),
        };
        let slot = if place.kind == PlaceKind::Field {
            format!("let __slot = {}.clone(); ", place.code)
        } else {
            String::new()
        };
        let result = if update.prefix { "__new" } else { "__old" };
        Ok(Value::compound(
            format!(
                "{{ {slot}let __old = {get}; let __new = __old {symbol} 1.0; {set} {result} }}"
            ),
            Type::Number,
        ))
    }

    /// `place operator= right`; without `right`, by one.
    fn change(
        &mut self,
        span: Span,
        place: &Place,
        operator: BinaryOperator,
        right: Option<&'a Expression<'a>>,
    ) -> Lowered<String> {
        let right = match right {
            Some(right) => self.expression(right, None)?,
            None => Value::number(1.0),
        };
        // Its object is evaluated once.
        let (before, place, after) = if place.kind == PlaceKind::Field {
            (
                format!("{{ let __field = {}.clone(); ", place.code),
                &Place {
                    ty: place.ty.clone(),
                    code: "__field".into(),
                    read: "__field.get()".into(),
                    kind: PlaceKind::Slot,
                },
                " }",
            )
        } else {
            (String::new(), place, "")
        };
        let current = match place.kind {
            PlaceKind::Local => Value::place(&place.code, place.ty.clone()),
            _ => Value::atom(place.read.clone(), place.ty.clone()),
        };
        let result = Self::binary(span, operator, &current, &right)?;
        let result = Self::coerce(result, &place.ty, span)?;
        Ok(format!("{before}{}{after}", set(place, &result)))
    }

    fn variable(&mut self, name: &str, span: Span) -> Lowered<Place> {
        let constant = |constant: bool| {
            if constant {
                unsupported(span, format!("`{name}` is a constant or a parameter"))
            } else {
                Ok(())
            }
        };
        match self.binding(name, span)? {
            Some(Binding::Local {
                name,
                ty,
                constant: is_constant,
                depth,
            }) => {
                constant(is_constant)?;
                if depth < self.closures.len() {
                    return unsupported(
                        span,
                        "a function can't assign a local variable of the function around it",
                    );
                }
                Ok(Place {
                    ty,
                    read: name.clone(),
                    code: name,
                    kind: PlaceKind::Local,
                })
            }
            Some(Binding::Slot {
                name,
                js,
                ty,
                constant: is_constant,
            }) => {
                constant(is_constant)?;
                Ok(Place {
                    ty,
                    read: format!("this.{name}.read({})", trioxide_native::quote(&js)),
                    code: format!("this.{name}"),
                    kind: PlaceKind::Slot,
                })
            }
            Some(Binding::Unusable(why)) => unsupported(span, why),
            Some(Binding::Prop { .. }) => unsupported(
                span,
                "props can't be assigned; call a function prop instead",
            ),
            Some(_) => unsupported(span, format!("`{name}` can't be assigned")),
            None => unsupported(
                span,
                format!("`{name}` isn't declared, or only further down"),
            ),
        }
    }

    fn field(&mut self, object: &'a Expression<'a>, name: &str, span: Span) -> Lowered<Place> {
        let object = self.expression(object, None)?;
        let Type::Object(index) = object.ty else {
            return unsupported(span, "only the properties of objects can be assigned");
        };
        let Some(ty) = self.objects.field(index, name) else {
            return unsupported(span, format!("this object has no `{name}`"));
        };
        let code = format!("{}.{}", object.operand(), rust_name(name, span)?);
        Ok(Place {
            ty: ty.clone(),
            read: format!("{code}.get()"),
            code,
            kind: PlaceKind::Field,
        })
    }

    /// The place `bind:` refers to, as its slot's code.
    pub(super) fn bindable(&mut self, expression: &'a Expression<'a>) -> Lowered<(String, Type)> {
        let place = match expression.get_inner_expression() {
            Expression::Identifier(id) => self.variable(&id.name, id.span)?,
            Expression::StaticMemberExpression(member) => {
                self.field(&member.object, &member.property.name, member.span)?
            }
            other => {
                return unsupported(other.span(), "only a variable or property can be bound");
            }
        };
        Ok((place.code, place.ty))
    }
}

fn symbol(operator: BinaryOperator) -> &'static str {
    if operator == BinaryOperator::Addition {
        "+"
    } else {
        "-"
    }
}

fn set(place: &Place, value: &Value) -> String {
    match place.kind {
        PlaceKind::Local => format!("{} = {}", place.code, value.owned()),
        PlaceKind::Slot | PlaceKind::Field => format!("{}.set({})", place.code, value.owned()),
    }
}
