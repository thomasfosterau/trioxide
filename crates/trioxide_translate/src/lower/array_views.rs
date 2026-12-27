//! Typed arrays and `DataView`s that a loop uses. Before the loop, the generated code finds out once where the
//! elements are and how many there are. That can only change when other code runs, so it is only
//! done for loops that run none, except functions of the program that are known to do no such thing
//! ([`crate::analysis::Analysis::quiet`]).

use std::fmt::Write as _;

use oxc_ast::ast::{
    Argument, AssignmentExpression, AssignmentOperator, AssignmentTarget, BinaryExpression,
    BindingPattern, Expression, ForStatementInit, IdentifierReference, MemberExpression,
    SimpleAssignmentTarget, Statement, VariableDeclaration,
};
use oxc_syntax::{
    operator::{BinaryOperator, UnaryOperator},
    symbol::SymbolId,
};

use super::{
    Ex, Lowerer, holder_of,
    list_views::{Index, ListUse},
};
use crate::{
    analysis::{Elements, FrameId, Type},
    bigints::Width,
    structs::StructId,
};

/// What holds a typed array.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Home {
    Variable(SymbolId),
    /// A field of what this variable holds, or of `this`.
    Field(Option<SymbolId>, String),
    /// An element of the list that this holds, which is one of this kind.
    Row(Box<Self>, Index, StructId),
}

/// A variable for the elements of a typed array, or the bytes of a `DataView`.
pub(super) struct ArrayView {
    home: Home,
    frame: FrameId,
    name: String,
}

/// The elements of a typed array.
#[derive(Debug, Clone)]
pub(super) struct Items {
    pub(super) elements: Elements,
    /// The variable that says where they are.
    pub(super) view: Option<String>,
}

/// What a loop does, if it runs no code but its own.
#[derive(Default)]
pub(super) struct Uses<'e, 'a> {
    /// The typed arrays whose elements or length it uses, and the `DataView`s, which have none.
    arrays: Vec<(Home, &'e Expression<'a>, Option<Elements>)>,
    /// The numbers of the functions of the program that it calls ([`Analysis::quiet`]).
    ///
    /// [`Analysis::quiet`]: crate::analysis::Analysis::quiet
    pub(super) called: Vec<usize>,
    /// The variables that it declares or assigns.
    pub(super) written: Vec<SymbolId>,
    /// The names of the fields that it assigns.
    pub(super) fields: Vec<String>,
    /// The elements of lists that it uses.
    pub(super) lists: Vec<ListUse<'e, 'a>>,
}

impl<'a> Lowerer<'_, 'a> {
    /// The elements of a typed array that an expression evaluates to.
    pub(super) fn items(&self, array: &Expression<'a>) -> Option<Items> {
        let elements = self.elements(array)?;
        let view = self.home(array).and_then(|home| {
            let mut views = self.array_views.iter();
            let view = views.find(|it| it.home == home && it.frame == self.frame)?;
            Some(view.name.clone())
        });
        Some(Items { elements, view })
    }

    /// The variable that says where the bytes are of the `DataView` that a variable holds.
    pub(super) fn view_bytes(&self, view: &Expression<'a>) -> Option<&str> {
        let home = self.home(view)?;
        let mut views = self.array_views.iter();
        let view = views.find(|it| it.home == home && it.frame == self.frame)?;
        Some(&view.name)
    }

    /// Opens a block that has the elements of the typed arrays at hand which a loop uses that runs
    /// no code but its own, and returns how many arrays there are.
    pub(super) fn view_arrays(&mut self, uses: Uses<'_, 'a>, out: &mut String) -> Option<usize> {
        let Uses {
            mut arrays,
            called,
            written,
            fields,
            ..
        } = uses;
        let has_calls = !called.is_empty();
        let is_kept = |home: &Home| match home {
            // A function could assign them.
            Home::Variable(symbol) if has_calls => {
                let scoping = &self.module.scoping;
                let mut references = scoping.get_resolved_references(*symbol);
                !written.contains(symbol) && !references.any(oxc_semantic::Reference::is_write)
            }
            Home::Field(..) if has_calls => false,
            Home::Variable(symbol) => !written.contains(symbol),
            Home::Field(object, name) => {
                object.is_none_or(|object| !written.contains(&object)) && !fields.contains(name)
            }
            Home::Row(..) => false,
        };
        if !arrays.iter().all(|(home, ..)| is_kept(home)) {
            return None;
        }
        arrays.retain(|(home, ..)| {
            let mut views = self.array_views.iter();
            !views.any(|it| it.home == *home && it.frame == self.frame)
        });
        if arrays.is_empty() {
            return None;
        }
        let mut names = Vec::new();
        out.push_str("{ ");
        for (home, array, elements) in &arrays {
            let array = self.expression(array).by_ref();
            let name = if let Some(elements) = elements {
                let element = elements.representation()?;
                let (name, array) = (self.unique("elements"), holder_of(&array));
                let _ = write!(
                    out,
                    "let mut {name} = js::TypedView::<{element}>::of({array}, js::site!(\"length\")); "
                );
                name
            } else {
                let name = self.unique("bytes");
                let _ = write!(out, "let mut {name} = js::ViewBytes::of({array}); ");
                name
            };
            self.array_views.push(ArrayView {
                home: home.clone(),
                frame: self.frame,
                name: name.clone(),
            });
            names.push(name);
        }
        // An array that isn't what it is declared to be can run code of the program.
        if let [first, others @ ..] = &names[..]
            && !others.is_empty()
        {
            let mut are_known = format!("{first}.is_known()");
            for name in others {
                let _ = write!(are_known, " && {name}.is_known()");
            }
            let _ = write!(out, "if !({are_known}) {{ ");
            for name in &names {
                let _ = write!(out, "{name}.forget(); ");
            }
            out.push_str("} ");
        }
        Some(arrays.len())
    }

    /// `index < array.length`, of a typed array whose elements are at hand.
    pub(super) fn is_below_length(&mut self, it: &BinaryExpression<'a>) -> Option<Ex> {
        let (index, length) = match it.operator {
            BinaryOperator::LessThan => (&it.left, &it.right),
            BinaryOperator::GreaterThan => (&it.right, &it.left),
            _ => return None,
        };
        let Expression::StaticMemberExpression(length) = length.get_inner_expression() else {
            return None;
        };
        if length.property.name != "length" || length.optional {
            return None;
        }
        let view = self.items(&length.object)?.view?;
        // Which of the two is evaluated first makes no difference for a variable.
        let Expression::Identifier(_) = index.get_inner_expression() else {
            return None;
        };
        let index = self.expression(index);
        if index.ty != Type::Number || !index.is_whole() {
            return None;
        }
        let array = holder_of(&self.expression(&length.object).by_ref());
        let index = index.index();
        let test = format!("{view}.is_longer({array}, {index})?");
        Some(Ex::boolean(test).simple())
    }

    /// What holds the typed array that an expression evaluates to.
    pub(super) fn home(&self, array: &Expression<'a>) -> Option<Home> {
        let (object, name) = match array.get_inner_expression() {
            Expression::Identifier(id) => return self.settled(id).map(Home::Variable),
            Expression::StaticMemberExpression(it) if !it.optional => {
                (&it.object, it.property.name.to_string())
            }
            Expression::PrivateFieldExpression(it) if !it.optional => {
                (&it.object, self.module.analysis.private_field(&it.field))
            }
            _ => return None,
        };
        if self.instance_field(object, &name)?.object.is_nullable {
            return None;
        }
        match object.get_inner_expression() {
            Expression::ThisExpression(_) => Some(Home::Field(None, name)),
            Expression::Identifier(id) => Some(Home::Field(Some(self.settled(id)?), name)),
            _ => None,
        }
    }

    /// The variable that this reads, if it surely has a value by then.
    pub(super) fn settled(&self, id: &IdentifierReference<'a>) -> Option<SymbolId> {
        let symbol = self.symbol(id)?;
        let variable = self.variable(symbol)?;
        (!variable.is_checked).then_some(symbol)
    }

    /// Whether converting this to a Number or a String runs no code.
    fn is_primitive(&self, it: &Expression<'a>) -> bool {
        is_primitive(self.type_of(it))
    }

    /// Whether a statement runs no code but its own, or only as the last thing in the loop. Notes
    /// what it uses.
    pub(super) fn runs_alone<'e>(&self, it: &'e Statement<'a>, uses: &mut Uses<'e, 'a>) -> bool {
        let expression = |it: &'e Expression<'a>, uses: &mut _| self.calculates(it, uses);
        match it {
            Statement::EmptyStatement(_)
            | Statement::BreakStatement(_)
            | Statement::ContinueStatement(_) => true,
            Statement::ExpressionStatement(it) => expression(&it.expression, uses),
            Statement::VariableDeclaration(it) => self.declares_alone(it, uses),
            Statement::BlockStatement(it) => it.body.iter().all(|it| self.runs_alone(it, uses)),
            Statement::IfStatement(it) => {
                expression(&it.test, uses)
                    && self.runs_alone(&it.consequent, uses)
                    && it.alternate.iter().all(|it| self.runs_alone(it, uses))
            }
            Statement::WhileStatement(it) => {
                expression(&it.test, uses) && self.runs_alone(&it.body, uses)
            }
            Statement::DoWhileStatement(it) => {
                expression(&it.test, uses) && self.runs_alone(&it.body, uses)
            }
            Statement::ForStatement(it) => {
                let init = match &it.init {
                    None => true,
                    Some(ForStatementInit::VariableDeclaration(it)) => {
                        self.declares_alone(it, uses)
                    }
                    Some(init) => init.as_expression().is_some_and(|it| expression(it, uses)),
                };
                init && it.test.iter().all(|it| expression(it, uses))
                    && it.update.iter().all(|it| expression(it, uses))
                    && self.runs_alone(&it.body, uses)
            }
            Statement::LabeledStatement(it) => self.runs_alone(&it.body, uses),
            Statement::ReturnStatement(it) => {
                it.argument.iter().all(|it| self.calculates_last(it, uses))
            }
            Statement::ThrowStatement(it) => self.calculates_last(&it.argument, uses),
            _ => false,
        }
    }

    fn declares_alone<'e>(&self, it: &'e VariableDeclaration<'a>, uses: &mut Uses<'e, 'a>) -> bool {
        !it.kind.is_using()
            && it.declarations.iter().all(|it| {
                let BindingPattern::BindingIdentifier(id) = &it.id else {
                    return false;
                };
                uses.written.extend(id.symbol_id.get());
                it.init.iter().all(|it| self.calculates(it, uses))
            })
    }

    /// The same for the last expression that a loop evaluates, which can be a call.
    fn calculates_last<'e>(&self, it: &'e Expression<'a>, uses: &mut Uses<'e, 'a>) -> bool {
        let (callee, arguments) = match it.get_inner_expression() {
            Expression::CallExpression(it) => (&it.callee, &it.arguments),
            Expression::NewExpression(it) => (&it.callee, &it.arguments),
            _ => return self.calculates(it, uses),
        };
        matches!(callee, Expression::Identifier(_))
            && arguments.iter().all(|it| {
                it.as_expression()
                    .is_some_and(|it| self.calculates(it, uses))
            })
    }

    /// Whether an expression runs no code of the program and changes no typed array's length.
    pub(super) fn calculates<'e>(&self, it: &'e Expression<'a>, uses: &mut Uses<'e, 'a>) -> bool {
        let expression = it.get_inner_expression();
        match expression {
            Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::ThisExpression(_) => true,
            Expression::Identifier(id) => {
                self.symbol(id).is_some() || matches!(&*id.name, "undefined" | "NaN" | "Infinity")
            }
            Expression::UnaryExpression(it) => {
                let converts = match it.operator {
                    UnaryOperator::Delete => return false,
                    UnaryOperator::LogicalNot | UnaryOperator::Void | UnaryOperator::Typeof => {
                        false
                    }
                    _ => true,
                };
                (!converts || self.is_primitive(&it.argument))
                    && self.calculates(&it.argument, uses)
            }
            Expression::BinaryExpression(it) => {
                let is_harmless = match it.operator {
                    BinaryOperator::In | BinaryOperator::Instanceof => return false,
                    BinaryOperator::StrictEquality | BinaryOperator::StrictInequality => true,
                    _ => self.is_primitive(&it.left) && self.is_primitive(&it.right),
                };
                is_harmless && self.calculates(&it.left, uses) && self.calculates(&it.right, uses)
            }
            Expression::LogicalExpression(it) => {
                self.calculates(&it.left, uses) && self.calculates(&it.right, uses)
            }
            Expression::ConditionalExpression(it) => [&it.test, &it.consequent, &it.alternate]
                .into_iter()
                .all(|it| self.calculates(it, uses)),
            Expression::SequenceExpression(it) => {
                it.expressions.iter().all(|it| self.calculates(it, uses))
            }
            Expression::AssignmentExpression(it) => self.assigns_alone(it, uses),
            Expression::UpdateExpression(it) => match &it.argument {
                SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                    let symbol = self.symbol(id);
                    uses.written.extend(symbol);
                    let variable = symbol.and_then(|symbol| self.variable(symbol));
                    variable.is_some_and(|it| it.ty == Type::Number)
                }
                target => target
                    .as_member_expression()
                    .and_then(|it| self.reached(it, uses, true))
                    .is_some_and(is_primitive),
            },
            Expression::CallExpression(it)
                if let Some(called) = self.module.analysis.quiet.get(&it.node_id.get()) =>
            {
                uses.called.extend(called);
                let finds_callee = match &it.callee {
                    Expression::Identifier(_) => true,
                    Expression::StaticMemberExpression(member) => {
                        !member.optional && self.calculates(&member.object, uses)
                    }
                    _ => false,
                };
                finds_callee
                    && !it.optional
                    && it.arguments.iter().all(|it| {
                        it.as_expression()
                            .is_some_and(|it| self.calculates(it, uses))
                    })
            }
            Expression::CallExpression(it)
                if (self.module.analysis)
                    .view_read(&self.module.scoping, it)
                    .is_some() =>
            {
                let Expression::StaticMemberExpression(member) = &it.callee else {
                    return false;
                };
                let Some(home) = self.home(&member.object) else {
                    return false;
                };
                if uses.arrays.iter().all(|(other, ..)| *other != home) {
                    uses.arrays.push((home, &member.object, None));
                }
                it.arguments.iter().all(|it| {
                    it.as_expression()
                        .is_some_and(|it| self.is_primitive(it) && self.calculates(it, uses))
                })
            }
            Expression::CallExpression(it) => {
                let is_math = !it.optional
                    && self
                        .module
                        .analysis
                        .math_call(&self.module.scoping, it)
                        .is_some();
                let is_unit = matches!(
                    &it.callee,
                    Expression::StaticMemberExpression(member)
                        if member.property.name == "charCodeAt"
                            && !member.optional
                            && self.type_of(&member.object) == Type::String
                            && self.calculates(&member.object, uses)
                );
                let (analysis, scoping) = (&self.module.analysis, &self.module.scoping);
                let is_bigint = analysis.bigint_call(scoping, it).is_some()
                    && matches!(analysis.type_of(scoping, expression), Type::BigInt(_));
                (is_math || is_unit || is_bigint)
                    && it.arguments.iter().all(|it| {
                        !matches!(it, Argument::SpreadElement(_))
                            && it.as_expression().is_some_and(|it| {
                                self.is_primitive(it) && self.calculates(it, uses)
                            })
                    })
            }
            it => it
                .as_member_expression()
                .is_some_and(|it| self.reached(it, uses, false).is_some()),
        }
    }

    fn assigns_alone<'e>(&self, it: &'e AssignmentExpression<'a>, uses: &mut Uses<'e, 'a>) -> bool {
        if !self.calculates(&it.right, uses) {
            return false;
        }
        let new = self.type_of(&it.right);
        let (before, is_item) = match &it.left {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                let symbol = self.symbol(id);
                uses.written.extend(symbol);
                let variable = symbol.and_then(|symbol| self.variable(symbol));
                (variable.map(|it| it.ty), false)
            }
            target => {
                let member = target
                    .as_simple_assignment_target()
                    .and_then(SimpleAssignmentTarget::as_member_expression);
                let is_item = member
                    .is_some_and(|it| it.is_computed() && self.elements(it.object()).is_some());
                let before = member.and_then(|it| self.reached(it, uses, true));
                (before, is_item)
            }
        };
        let Some(before) = before else {
            return false;
        };
        let is_plain = it.operator == AssignmentOperator::Assign || it.operator.is_logical();
        (is_plain || (is_primitive(before) && is_primitive(new)))
            && (!is_item
                || match before {
                    Type::BigInt(_) => {
                        matches!(new.defined(), Type::BigInt(width) if width != Width::Unknown)
                    }
                    _ => new.defined() == Type::Number,
                })
    }

    /// The type of a property or an element that can be read, or assigned, without running code.
    fn reached<'e>(
        &self,
        it: &'e MemberExpression<'a>,
        uses: &mut Uses<'e, 'a>,
        is_assigned: bool,
    ) -> Option<Type> {
        if it.optional() {
            return None;
        }
        let object = it.object();
        let name = match it {
            MemberExpression::ComputedMemberExpression(it) => {
                let index = self.type_of(&it.expression).defined();
                if index != Type::Number || !self.calculates(&it.expression, uses) {
                    return None;
                }
                if self.elements(object).is_some() {
                    return self.uses_array(object, uses, false);
                }
                let item = match self.type_of(object) {
                    Type::String if !is_assigned => Type::OptionalString,
                    _ => {
                        self.uses_list(object, &it.expression, uses, is_assigned)?;
                        self.module.analysis.list(object)?.1
                    }
                };
                return self.calculates(object, uses).then_some(item);
            }
            MemberExpression::StaticMemberExpression(it) => it.property.name.to_string(),
            MemberExpression::PrivateFieldExpression(it) => {
                self.module.analysis.private_field(&it.field)
            }
        };
        if name == "length" && !is_assigned {
            if self.elements(object).is_some() {
                return self.uses_array(object, uses, true);
            }
            let has_length =
                self.type_of(object) == Type::String || self.module.analysis.list(object).is_some();
            if has_length {
                return self.calculates(object, uses).then_some(Type::Number);
            }
        }
        let field = self.instance_field(object, &name)?;
        if is_assigned {
            uses.fields.push(name);
        }
        self.calculates(object, uses).then_some(field.ty)
    }

    /// Notes that a loop uses the elements or the length of a typed array, and returns their type.
    fn uses_array<'e>(
        &self,
        it: &'e Expression<'a>,
        uses: &mut Uses<'e, 'a>,
        is_length: bool,
    ) -> Option<Type> {
        let elements = self.elements(it)?;
        elements.representation()?;
        let home = self.home(it)?;
        if uses.arrays.iter().all(|(other, ..)| *other != home) {
            uses.arrays.push((home, it, Some(elements)));
        }
        Some(if is_length || !elements.are_bigints() {
            Type::Number
        } else {
            Type::BigInt(Width::Wide)
        })
    }
}

/// Whether converting a value of this type to a Number or a String runs no code.
fn is_primitive(ty: Type) -> bool {
    ty.is_optional()
        || matches!(
            ty,
            Type::Number | Type::Boolean | Type::String | Type::BigInt(_)
        )
}
