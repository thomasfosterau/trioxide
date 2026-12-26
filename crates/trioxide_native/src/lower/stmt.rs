//! Statements.

use std::fmt::Write as _;

use oxc_ast::ast::{
    AssignmentExpression, AssignmentTarget, BindingPattern, Expression, ForOfStatement,
    ForStatementLeft, IdentifierReference, SimpleAssignmentTarget, Statement, VariableDeclaration,
};
use oxc_span::GetSpan as _;
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, UpdateOperator};
use trioxide_common::Span;

use super::{Binding, Lowered, Lowerer, check_kind, rust_name, unsupported};
use crate::value::{Precedence, Type, Value};

impl<'a> Lowerer<'a> {
    /// Lowers what it can, recording an error for each statement it can't.
    pub(super) fn statements(&mut self, statements: &'a [Statement<'a>], out: &mut String) {
        for statement in statements {
            let result = self.statement(statement, out);
            self.record(result);
        }
    }

    /// The contents of a block the caller writes.
    fn body(&mut self, statement: &'a Statement<'a>, out: &mut String) {
        match statement {
            Statement::BlockStatement(block) => self.statements(&block.body, out),
            statement => self.statements(std::slice::from_ref(statement), out),
        }
    }

    pub(super) fn statement(
        &mut self,
        statement: &'a Statement<'a>,
        out: &mut String,
    ) -> Lowered<()> {
        match statement {
            Statement::EmptyStatement(_)
            | Statement::TSTypeAliasDeclaration(_)
            | Statement::TSInterfaceDeclaration(_) => Ok(()),
            Statement::BlockStatement(block) => {
                out.push('{');
                self.statements(&block.body, out);
                out.push('}');
                Ok(())
            }
            Statement::VariableDeclaration(variables) => self.variables(variables, out),
            Statement::ExpressionStatement(statement) => self.discard(&statement.expression, out),
            Statement::IfStatement(branch) => {
                let test = self.condition(&branch.test)?;
                let _ = write!(out, "if {} {{", test.operand(Precedence::Block));
                self.body(&branch.consequent, out);
                out.push('}');
                if let Some(alternate) = &branch.alternate {
                    out.push_str(" else ");
                    if let Statement::IfStatement(_) = alternate {
                        // Failing after `else` would leave half a statement, but then nothing
                        // is generated.
                        self.statements(std::slice::from_ref(alternate), out);
                    } else {
                        out.push('{');
                        self.body(alternate, out);
                        out.push('}');
                    }
                }
                out.push('\n');
                Ok(())
            }
            Statement::ReturnStatement(statement) => {
                self.return_statement(statement.span, statement.argument.as_ref(), out)
            }
            Statement::ForOfStatement(each) if each.r#await => self.for_await(each, out),
            other => unsupported(
                other.span(),
                "this statement isn't supported in server code (a numeric function can have loops)",
            ),
        }
    }

    fn return_statement(
        &mut self,
        span: Span,
        argument: Option<&'a Expression<'a>>,
        out: &mut String,
    ) -> Lowered<()> {
        if self.context.reading_body {
            return unsupported(
                span,
                "leaving a loop over a request early closes the connection in Node, which \
                 isn't supported",
            );
        }
        match (self.context.ret, argument) {
            (None | Some(Type::Void), None) => out.push_str("return;"),
            // Nothing sees the result.
            (None | Some(Type::Void), Some(argument)) => {
                self.discard(argument, out)?;
                out.push_str("return;");
            }
            (Some(ret), None) => {
                return unsupported(span, format!("this must return {}", ret.js()));
            }
            (Some(ret), Some(argument)) => {
                let value = self.typed(argument, ret)?;
                let _ = writeln!(out, "return {};", value.owned());
            }
        }
        Ok(())
    }

    fn variables(
        &mut self,
        variables: &'a VariableDeclaration<'a>,
        out: &mut String,
    ) -> Lowered<()> {
        let constant = check_kind(variables)?;
        for declarator in &variables.declarations {
            let Some(init) = &declarator.init else {
                return unsupported(declarator.span, "this variable needs an initial value");
            };
            // If this fails, the uses of the variable shouldn't be errors too.
            let symbol = declarator
                .id
                .get_binding_identifier()
                .and_then(|id| id.symbol_id.get());
            let value = match self.expression(init) {
                Ok(value) => value,
                Err(error) => {
                    self.bindings
                        .extend(symbol.map(|symbol| (symbol, Binding::Unusable(String::new()))));
                    return Err(error);
                }
            };
            if value.ty == Type::Void {
                return unsupported(init.span(), "this has no value");
            }
            let pattern = self.local(&declarator.id, value.ty, constant)?;
            let _ = writeln!(out, "let {pattern} = {};", value.owned());
        }
        Ok(())
    }

    /// Declares a local variable and returns its Rust pattern. Rust's block scoping and
    /// shadowing are JS's, so it keeps its name; a use before the declaration, which would
    /// find an outer variable in Rust, has no binding yet and is an error.
    pub(super) fn local(
        &mut self,
        pattern: &'a BindingPattern<'a>,
        ty: Type,
        constant: bool,
    ) -> Lowered<String> {
        let BindingPattern::BindingIdentifier(id) = pattern else {
            return unsupported(pattern.span(), "destructuring isn't supported");
        };
        let name = rust_name(id.name.as_str(), id.span)?;
        let mut written = false;
        if let Some(symbol) = id.symbol_id.get() {
            written = self
                .semantic
                .scoping()
                .get_resolved_references(symbol)
                .any(oxc_semantic::Reference::is_write);
            self.bindings.insert(
                symbol,
                Binding::Local {
                    name: name.clone(),
                    ty,
                    constant,
                },
            );
        }
        Ok(if written { format!("mut {name}") } else { name })
    }

    /// Lowers an expression whose value is unused.
    pub(super) fn discard(
        &mut self,
        expression: &'a Expression<'a>,
        out: &mut String,
    ) -> Lowered<()> {
        match expression.get_inner_expression() {
            Expression::AssignmentExpression(assignment) => self.assignment(assignment, out),
            Expression::UpdateExpression(update) => {
                let SimpleAssignmentTarget::AssignmentTargetIdentifier(target) = &update.argument
                else {
                    return unsupported(update.span, "only variables can be updated");
                };
                let one = Value::new("1.0", Type::Number);
                let operator = match update.operator {
                    UpdateOperator::Increment => BinaryOperator::Addition,
                    UpdateOperator::Decrement => BinaryOperator::Subtraction,
                };
                self.assign(update.span, target, Some(operator), &one, out)
            }
            inner @ (Expression::CallExpression(_) | Expression::AwaitExpression(_)) => {
                if self.context.module && self.listen(inner, out)? {
                    return Ok(());
                }
                let value = self.expression(inner)?;
                let _ = writeln!(out, "{};", value.receiver());
                Ok(())
            }
            other => unsupported(other.span(), "this isn't supported as a statement"),
        }
    }

    fn assignment(
        &mut self,
        assignment: &'a AssignmentExpression<'a>,
        out: &mut String,
    ) -> Lowered<()> {
        match &assignment.left {
            AssignmentTarget::AssignmentTargetIdentifier(target) => {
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
                let value = self.expression(&assignment.right)?;
                self.assign(assignment.span, target, operator, &value, out)
            }
            AssignmentTarget::StaticMemberExpression(member)
                if assignment.operator == AssignmentOperator::Assign
                    && member.property.name == "statusCode" =>
            {
                let response = self.typed(&member.object, Type::Response)?;
                let status = self.typed(&assignment.right, Type::Number)?;
                let _ = writeln!(
                    out,
                    "{}.set_status({});",
                    response.receiver(),
                    status.owned()
                );
                Ok(())
            }
            other => unsupported(
                other.span(),
                "only variables and `res.statusCode` can be assigned",
            ),
        }
    }

    /// `target = value`, or `target operator= value`.
    fn assign(
        &mut self,
        span: Span,
        target: &IdentifierReference<'a>,
        operator: Option<BinaryOperator>,
        value: &Value,
        out: &mut String,
    ) -> Lowered<()> {
        let current = self.identifier(target)?;
        let binding = self.binding(target.reference_id.get()).cloned();
        let Some(Binding::Local { ty, constant, .. } | Binding::Global { ty, constant, .. }) =
            &binding
        else {
            return unsupported(span, "only variables can be assigned");
        };
        if *constant {
            return unsupported(span, format!("`{}` is a constant", target.name));
        }
        // Appending in place keeps building a string linear.
        if let (Some(BinaryOperator::Addition), Some(Binding::Local { name, .. }), Type::String) =
            (operator, &binding, ty)
        {
            let appended = value.display().filter(|_| value.ty != Type::String);
            let _ = match (appended, value.ty) {
                (_, Type::String) => writeln!(out, "{name}.push_str({});", value.borrowed()),
                (Some(text), _) => writeln!(out, "{name}.push_str(&{text}.to_string());"),
                (None, _) => {
                    return unsupported(span, format!("{} can't be appended", value.ty.js()));
                }
            };
            return Ok(());
        }
        let result = match operator {
            Some(operator) => self.binary(span, operator, &current, value)?,
            None => value.clone(),
        };
        if result.ty != *ty {
            return unsupported(
                span,
                format!(
                    "`{}` is {}, so it can't become {}",
                    target.name,
                    ty.js(),
                    result.ty.js()
                ),
            );
        }
        if matches!(binding, Some(Binding::Global { .. })) && !self.context.module {
            self.share(span, format!("`{}` changes after the start", target.name));
        }
        let _ = match &binding {
            // Evaluated first: it may await, and a closure can't.
            Some(Binding::Global { name, .. }) => writeln!(
                out,
                "{{ let it = {}; {name}.with(|global| global.set(it)); }}",
                result.owned()
            ),
            Some(Binding::Local { name, .. }) => writeln!(out, "{name} = {};", result.owned()),
            _ => Ok(()),
        };
        Ok(())
    }

    /// `for await (const chunk of req)`.
    fn for_await(&mut self, each: &'a ForOfStatement<'a>, out: &mut String) -> Lowered<()> {
        if !self.context.is_async {
            return unsupported(each.span, "top-level await isn't supported");
        }
        let request = self.typed(&each.right, Type::Request)?;
        let ForStatementLeft::VariableDeclaration(variables) = &each.left else {
            return unsupported(each.left.span(), "declare the chunk here, with `const`");
        };
        let constant = check_kind(variables)?;
        let chunk = self.local(&variables.declarations[0].id, Type::Chunk, constant)?;
        let body = self.fresh("chunks");
        let _ = writeln!(
            out,
            "let mut {body} = {}.body(); while let Some({chunk}) = {body}.next().await {{",
            request.receiver()
        );
        let outer = std::mem::replace(&mut self.context.reading_body, true);
        self.body(&each.body, out);
        self.context.reading_body = outer;
        out.push_str("}\n");
        Ok(())
    }
}
