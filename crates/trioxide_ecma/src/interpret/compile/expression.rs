//! Expressions.

use oxc_ast::ast::{
    Argument, ArrayExpressionElement, AssignmentExpression, AssignmentTarget, CallExpression,
    ChainElement, Expression, MemberExpression, ObjectExpression, ObjectMethodKind,
    ObjectPropertyKind, TaggedTemplateExpression, TemplateLiteral, UnaryExpression,
    UpdateExpression,
};
use oxc_syntax::operator::{
    AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator, UpdateOperator,
};

use super::{
    super::code::{BinaryOp, Literal, MethodKind, Op, Prefix, SuperBase, Template},
    CONSTRUCT, Compiler, FUNCTION, Found, NEW_TARGET, THIS,
    pattern::Target,
};
use crate::{JsString, PropertyKey, builtins::regexp::RegExp, error};

impl<'a> Compiler<'a, '_> {
    /// Pushes the value of an expression.
    pub(super) fn expression(&mut self, expression: &Expression<'a>) {
        match expression {
            Expression::BooleanLiteral(it) => self.emit(Op::Boolean(it.value)),
            Expression::NullLiteral(_) => self.emit(Op::Null),
            Expression::NumericLiteral(it) => self.emit(Op::Number(it.value)),
            Expression::BigIntLiteral(it) => {
                let value = self.value(crate::bigint_literal(it.value.as_str()));
                self.emit(Op::Value(value));
            }
            Expression::StringLiteral(it) => self.string(it),
            Expression::RegExpLiteral(it) => {
                let pattern = self.source.string(it.regex.pattern.text.as_str());
                match RegExp::compile(&pattern, &(&*it.regex.flags.to_string()).into()) {
                    Ok(regexp) => {
                        self.regexps.push(regexp);
                        #[expect(
                            clippy::cast_possible_truncation,
                            reason = "code has fewer literals"
                        )]
                        self.emit(Op::RegExp(self.regexps.len() as u32 - 1));
                    }
                    Err(throw) => self.error = Some(throw),
                }
            }
            Expression::TemplateLiteral(it) => self.template(it),
            Expression::Identifier(it) => self.load(it.name.as_str()),
            Expression::ArrayExpression(it) => {
                self.emit(Op::StartList);
                for element in &it.elements {
                    match element {
                        ArrayExpressionElement::SpreadElement(it) => self.spread(&it.argument),
                        ArrayExpressionElement::Elision(_) => self.emit(Op::PushHole),
                        element => {
                            self.expression(element.to_expression());
                            self.emit(Op::PushItem);
                        }
                    }
                }
                self.emit(Op::ArrayFromList);
            }
            Expression::ObjectExpression(it) => self.object(it),
            Expression::ArrowFunctionExpression(_)
            | Expression::FunctionExpression(_)
            | Expression::ClassExpression(_) => self.named(expression, &"".into()),
            Expression::AssignmentExpression(it) => self.assignment(it),
            Expression::AwaitExpression(it) => {
                self.expression(&it.argument);
                self.emit(Op::Await);
            }
            Expression::BinaryExpression(it) => {
                self.expression(&it.left);
                self.expression(&it.right);
                self.emit(Op::Binary(binary(it.operator)));
            }
            Expression::LogicalExpression(it) => {
                self.expression(&it.left);
                let jump = self.emit_jump(match it.operator {
                    LogicalOperator::Or => Op::JumpKeepTrue,
                    LogicalOperator::And => Op::JumpKeepFalse,
                    LogicalOperator::Coalesce => Op::JumpKeepDefined,
                });
                self.expression(&it.right);
                self.land(jump);
            }
            Expression::ConditionalExpression(it) => {
                self.expression(&it.test);
                let otherwise = self.emit_jump(Op::JumpIfFalse);
                self.expression(&it.consequent);
                let end = self.emit_jump(Op::Jump);
                self.land(otherwise);
                self.expression(&it.alternate);
                self.land(end);
            }
            Expression::SequenceExpression(it) => {
                for (index, expression) in it.expressions.iter().enumerate() {
                    if index > 0 {
                        self.emit(Op::Pop);
                    }
                    self.expression(expression);
                }
            }
            Expression::ParenthesizedExpression(it) => self.expression(&it.expression),
            Expression::ThisExpression(_) => self.this(),
            Expression::NewTarget(_) => match self.context(NEW_TARGET) {
                Some(place) => self.emit(Op::GetSlot(place)),
                None => self.emit(Op::Undefined),
            },
            Expression::UnaryExpression(it) => self.unary(it),
            Expression::UpdateExpression(it) => self.update(it, it.prefix),
            Expression::YieldExpression(it) => {
                match &it.argument {
                    Some(argument) => self.expression(argument),
                    None => self.emit(Op::Undefined),
                }
                self.emit(if it.delegate {
                    Op::YieldDelegate
                } else {
                    Op::Yield
                });
            }
            Expression::PrivateInExpression(it) => {
                self.private_name(it.left.name.as_str());
                self.expression(&it.right);
                self.emit(Op::InPrivate);
            }
            Expression::CallExpression(it) => self.call(it),
            Expression::NewExpression(it) => {
                self.expression(&it.callee);
                let source = self.text_of(&it.callee);
                match self.arguments(&it.arguments) {
                    Some(count) => self.emit(Op::New(count, source)),
                    None => self.emit(Op::NewList(source)),
                }
            }
            Expression::ChainExpression(it) => {
                self.chains.push(Vec::new());
                self.chain_element(&it.expression);
                self.end_chain(1);
            }
            Expression::TaggedTemplateExpression(it) => self.tagged_template(it),
            Expression::ImportExpression(it) => {
                self.expression(&it.source);
                if let Some(options) = &it.options {
                    self.expression(options);
                }
                self.emit(Op::Import {
                    has_options: it.options.is_some(),
                });
            }
            expression => match expression.as_member_expression() {
                Some(member) => self.member(member),
                // `import.meta`, which the parser only allows in modules, and other languages.
                None => self.unsupported(),
            },
        }
    }

    /// Something that isn't JavaScript, or that the parser should have refused.
    pub(super) fn unsupported(&mut self) {
        self.unexpected();
        self.emit(Op::Undefined);
    }

    /// The same where no value is needed.
    pub(super) fn unexpected(&mut self) {
        self.error = Some(error::syntax_error("Invalid or unexpected token"));
    }

    /// Pushes the value of an expression. If it is a function or class without a name, it gets
    /// this one.
    pub(super) fn named(&mut self, expression: &Expression<'a>, name: &PropertyKey) {
        match expression {
            Expression::ParenthesizedExpression(it) => self.named(&it.expression, name),
            Expression::ArrowFunctionExpression(it) => {
                let function = self.arrow(it, name);
                self.emit(Op::Function(function));
            }
            Expression::FunctionExpression(it) => self.function_expression(it, name),
            Expression::ClassExpression(it) => self.class(it, Some(name)),
            expression => self.expression(expression),
        }
    }

    /// Whether an expression is a function or class that takes the name of what it is assigned to.
    pub(super) fn is_anonymous(expression: &Expression<'a>) -> bool {
        match expression.without_parentheses() {
            Expression::ArrowFunctionExpression(_) => true,
            Expression::FunctionExpression(it) => it.id.is_none(),
            Expression::ClassExpression(it) => it.id.is_none(),
            _ => false,
        }
    }

    pub(super) fn this(&mut self) {
        match self.context(THIS) {
            Some(place) => self.emit(Op::ThisSlot(place)),
            None => self.emit(Op::GlobalThis),
        }
    }

    /// Pushes `this`, the base of `super` and a key.
    pub(super) fn super_reference(&mut self, key: impl FnOnce(&mut Self)) -> SuperBase {
        self.this();
        key(self);
        if let Some(place) = self.outside(FUNCTION) {
            self.emit(Op::GetSlot(place));
            self.emit(Op::Pull(1));
            return SuperBase::Outside;
        }
        match self.context(FUNCTION) {
            Some(place) => self.emit(Op::GetSlot(place)),
            None => self.emit(Op::Undefined),
        }
        self.emit(Op::SuperBase);
        self.emit(Op::Pull(1));
        SuperBase::Object
    }

    pub(super) fn private_name(&mut self, name: &str) {
        let place = self.find_hidden(&format!("#{name}"));
        match place {
            Some(place) => self.emit(Op::GetSlot(place)),
            None => self.unsupported(),
        }
    }

    fn spread(&mut self, argument: &Expression<'a>) {
        self.expression(argument);
        let source = self.text_of(argument);
        self.emit(Op::PushSpread(source));
    }

    fn template(&mut self, it: &TemplateLiteral<'a>) {
        let mut count = 0;
        for (index, quasi) in it.quasis.iter().enumerate() {
            let text = quasi
                .value
                .cooked
                .map_or_else(JsString::empty, |it| self.js_string(it));
            let value = self.value(text.into());
            self.emit(Op::Value(value));
            count += 1;
            if let Some(expression) = it.expressions.get(index) {
                self.expression(expression);
                self.emit(Op::ToText);
                count += 1;
            }
        }
        self.emit(Op::Concatenate(count));
    }

    fn tagged_template(&mut self, it: &TaggedTemplateExpression<'a>) {
        self.callee(&it.tag);
        let strings = it.quasi.quasis.iter().map(|quasi| {
            let cooked = quasi.value.cooked.map(|it| self.js_string(it));
            (cooked, self.source.string(quasi.value.raw.as_str()))
        });
        self.templates.push(Template {
            strings: strings.collect(),
            object: None.into(),
        });
        #[expect(clippy::cast_possible_truncation, reason = "code has fewer templates")]
        self.emit(Op::Template(self.templates.len() as u32 - 1));
        for expression in &it.quasi.expressions {
            self.expression(expression);
        }
        let source = self.text_of(&it.tag);
        let count = super::index(it.quasi.expressions.len() + 1);
        self.emit(Op::Call(count, source));
    }

    /// The keys of an object literal whose properties are all plain values with fixed names.
    fn fixed_keys(&self, it: &ObjectExpression<'a>) -> Option<Vec<PropertyKey>> {
        let keys = it.properties.iter().map(|property| match property {
            ObjectPropertyKind::ObjectProperty(it) => self
                .static_key(&it.key)
                .filter(|key| *key != "__proto__".into()),
            _ => None,
        });
        keys.collect()
    }

    fn object(&mut self, it: &ObjectExpression<'a>) {
        if let Some(keys) = self.fixed_keys(it)
            && !keys.is_empty()
        {
            for (property, key) in it.properties.iter().zip(&keys) {
                if let ObjectPropertyKind::ObjectProperty(it) = property {
                    self.named(&it.value, key);
                }
            }
            self.literals.push(Literal::new(keys));
            #[expect(clippy::cast_possible_truncation, reason = "code has fewer literals")]
            self.emit(Op::Literal(self.literals.len() as u32 - 1));
            return;
        }
        self.emit(Op::NewObject);
        for property in &it.properties {
            match property {
                ObjectPropertyKind::SpreadProperty(it) => {
                    self.expression(&it.argument);
                    self.emit(Op::CopyProperties);
                }
                ObjectPropertyKind::MethodProperty(it) => {
                    let (kind, prefix) = match it.kind {
                        ObjectMethodKind::Method => (MethodKind::Method, Prefix::None),
                        ObjectMethodKind::Get => (MethodKind::Getter, Prefix::Get),
                        ObjectMethodKind::Set => (MethodKind::Setter, Prefix::Set),
                    };
                    self.property_key(&it.key);
                    let function = self.method(&it.value, it.span, false);
                    self.emit(Op::FunctionForKey(function, prefix));
                    self.emit(Op::DefineMethod(kind, true));
                }
                ObjectPropertyKind::ObjectProperty(it) => {
                    let key = self.static_key(&it.key);
                    match key {
                        Some(key) if key == "__proto__".into() && !it.shorthand => {
                            self.expression(&it.value);
                            self.emit(Op::SetPrototype);
                        }
                        Some(key) => {
                            self.named(&it.value, &key);
                            let key = self.key(key);
                            self.emit(Op::DefineNamed(key));
                        }
                        None => {
                            self.property_key(&it.key);
                            self.named_by_key(&it.value);
                            self.emit(Op::DefineElement);
                        }
                    }
                }
            }
        }
    }

    /// Pushes a value. If it is a function or class without a name, it is named by the key at the
    /// top, which stays there.
    pub(super) fn named_by_key(&mut self, value: &Expression<'a>) {
        if !Self::is_anonymous(value) {
            return self.expression(value);
        }
        match value.without_parentheses() {
            Expression::ArrowFunctionExpression(it) => {
                let function = self.arrow(it, &"".into());
                self.emit(Op::FunctionForKey(function, Prefix::None));
            }
            Expression::FunctionExpression(it) => {
                let function = self.plain_function(it, &"".into());
                self.emit(Op::FunctionForKey(function, Prefix::None));
            }
            Expression::ClassExpression(it) => self.class(it, None),
            _ => unreachable!("it is anonymous"),
        }
    }

    fn assignment(&mut self, it: &AssignmentExpression<'a>) {
        let simple = match &it.left {
            AssignmentTarget::ArrayAssignmentTarget(_)
            | AssignmentTarget::ObjectAssignmentTarget(_) => None,
            target => target.as_simple_assignment_target(),
        };
        let Some(simple) = simple else {
            self.expression(&it.right);
            self.emit(Op::Dup);
            self.assign(&it.left);
            return;
        };
        let name = match &it.left {
            AssignmentTarget::AssignmentTargetIdentifier(id) if it.span.start == id.span.start => {
                Some(PropertyKey::from(id.name.as_str()))
            }
            _ => None,
        };
        let value = |compiler: &mut Self| match &name {
            Some(name) => compiler.named(&it.right, name),
            None => compiler.expression(&it.right),
        };
        let target = self.simple_target(simple);
        if it.operator == AssignmentOperator::Assign {
            value(self);
            self.put(target);
            return;
        }
        self.peek(target);
        let short: Option<fn(u32) -> Op> = match it.operator {
            AssignmentOperator::LogicalOr => Some(Op::JumpKeepTrue),
            AssignmentOperator::LogicalAnd => Some(Op::JumpKeepFalse),
            AssignmentOperator::LogicalNullish => Some(Op::JumpKeepDefined),
            _ => None,
        };
        let Some(short) = short else {
            self.expression(&it.right);
            self.emit(Op::Binary(compound(it.operator)));
            self.put(target);
            return;
        };
        let skip = self.emit_jump(short);
        value(self);
        self.put(target);
        let end = self.emit_jump(Op::Jump);
        self.land(skip);
        if target.values() > 0 {
            self.emit(Op::Push(target.values()));
            for _ in 0..target.values() {
                self.emit(Op::Pop);
            }
        }
        if matches!(target, Target::Reference) {
            self.emit(Op::PopReference);
        }
        self.land(end);
    }

    /// An expression whose value nothing uses.
    pub(super) fn effect(&mut self, it: &Expression<'a>) {
        match it.without_parentheses() {
            // The old value needn't be kept.
            Expression::UpdateExpression(it) => self.update(it, true),
            _ => self.expression(it),
        }
        self.emit(Op::Pop);
    }

    fn update(&mut self, it: &UpdateExpression<'a>, gives_new: bool) {
        let target = self.simple_target(&it.argument);
        self.peek(target);
        self.emit(Op::ToNumeric);
        if !gives_new {
            self.emit(Op::Dup);
            self.emit(Op::Push(target.values() + 1));
        }
        self.emit(match it.operator {
            UpdateOperator::Increment => Op::Increment,
            UpdateOperator::Decrement => Op::Decrement,
        });
        self.put(target);
        if !gives_new {
            self.emit(Op::Pop);
        }
    }

    fn unary(&mut self, it: &UnaryExpression<'a>) {
        match it.operator {
            UnaryOperator::Delete => return self.delete(&it.argument),
            UnaryOperator::Typeof => {
                if let Expression::Identifier(id) = it.argument.without_parentheses()
                    && let Found::Dynamic = self.find(id.name.as_str())
                {
                    let name = self.name(id.name.as_str());
                    self.emit(Op::Resolve(name));
                    self.emit(Op::TypeofReference);
                    return;
                }
            }
            _ => {}
        }
        self.expression(&it.argument);
        match it.operator {
            UnaryOperator::UnaryPlus => self.emit(Op::Plus),
            UnaryOperator::UnaryNegation => self.emit(Op::Minus),
            UnaryOperator::LogicalNot => self.emit(Op::Not),
            UnaryOperator::BitwiseNot => self.emit(Op::BitwiseNot),
            UnaryOperator::Typeof => self.emit(Op::Typeof),
            UnaryOperator::Void | UnaryOperator::Delete => {
                self.emit(Op::Pop);
                self.emit(Op::Undefined);
            }
        }
    }

    fn delete(&mut self, argument: &Expression<'a>) {
        match argument.without_parentheses() {
            Expression::Identifier(id) => match self.find(id.name.as_str()) {
                Found::Slot(..) => self.emit(Op::Boolean(false)),
                Found::Dynamic => {
                    let name = self.name(id.name.as_str());
                    self.emit(Op::Resolve(name));
                    self.emit(Op::DeleteReference);
                }
            },
            Expression::ChainExpression(chain) => match chain.expression.as_member_expression() {
                Some(member) => {
                    self.chains.push(Vec::new());
                    self.delete_member(member);
                    let end = self.emit_jump(Op::Jump);
                    let jumps = self.chains.pop().unwrap_or_default();
                    self.land_all(jumps);
                    self.emit(Op::Boolean(true));
                    self.land(end);
                }
                None => self.delete_value(argument),
            },
            argument => match argument.as_member_expression() {
                Some(member) => self.delete_member(member),
                None => self.delete_value(argument),
            },
        }
    }

    fn delete_value(&mut self, argument: &Expression<'a>) {
        self.expression(argument);
        self.emit(Op::Pop);
        self.emit(Op::Boolean(true));
    }

    fn delete_member(&mut self, member: &MemberExpression<'a>) {
        if matches!(member.object(), Expression::Super(_)) {
            self.this();
            if let MemberExpression::ComputedMemberExpression(it) = member {
                self.expression(&it.expression);
            }
            self.emit(Op::DeleteSuper);
            return;
        }
        self.expression(member.object());
        self.short_circuit(member.optional(), 1);
        match member {
            MemberExpression::StaticMemberExpression(it) => {
                let key = self.name(it.property.name.as_str());
                self.emit(Op::Key(key));
            }
            MemberExpression::ComputedMemberExpression(it) => self.expression(&it.expression),
            MemberExpression::PrivateFieldExpression(_) => self.unsupported(),
        }
        self.emit(Op::Delete);
    }

    /// The key that a text between brackets is, unless that is an array index.
    pub(super) fn text_key(&mut self, expression: &Expression<'a>) -> Option<u32> {
        let Expression::StringLiteral(text) = expression else {
            return None;
        };
        let key = PropertyKey::from(&self.js_string(text.value));
        (!matches!(key, PropertyKey::Index(_))).then(|| self.key(key))
    }

    /// Leaves the chain if the top is `null` or `undefined`, with that many values.
    fn short_circuit(&mut self, optional: bool, values: u8) {
        if optional {
            let jump = self.emit_jump(|target| Op::ShortCircuit(values, target));
            match self.chains.last_mut() {
                Some(chain) => chain.push(jump),
                None => unreachable!("`?.` is in a chain"),
            }
        }
    }

    /// Ends a chain, which pushes that many times `undefined` where it stopped.
    fn end_chain(&mut self, values: u8) {
        let jumps = self.chains.pop().unwrap_or_default();
        let end = self.emit_jump(Op::Jump);
        self.land_all(jumps);
        for _ in 0..values {
            self.emit(Op::Undefined);
        }
        self.land(end);
    }

    fn chain_element(&mut self, element: &ChainElement<'a>) {
        match element {
            ChainElement::CallExpression(it) => self.call(it),
            element => match element.as_member_expression() {
                Some(member) => self.member(member),
                None => self.unsupported(),
            },
        }
    }

    fn member(&mut self, member: &MemberExpression<'a>) {
        if matches!(member.object(), Expression::Super(_)) {
            if let Target::Super(base) = self.member_target(member) {
                self.emit(Op::GetSuper(base));
            }
            return;
        }
        self.expression(member.object());
        self.short_circuit(member.optional(), 1);
        self.property(member);
    }

    /// Reads a property of the object at the top.
    fn property(&mut self, member: &MemberExpression<'a>) {
        match member {
            MemberExpression::StaticMemberExpression(it) => {
                let key = self.name(it.property.name.as_str());
                self.get_named(key);
            }
            MemberExpression::ComputedMemberExpression(it) => {
                if let Some(key) = self.text_key(&it.expression) {
                    return self.get_named(key);
                }
                self.expression(&it.expression);
                self.emit(Op::GetElement);
            }
            MemberExpression::PrivateFieldExpression(it) => {
                self.private_name(it.field.name.as_str());
                self.emit(Op::GetPrivate);
            }
        }
    }

    /// Pushes the `this` value for a call and the function.
    fn callee(&mut self, callee: &Expression<'a>) {
        match callee {
            Expression::ParenthesizedExpression(it) => match &it.expression {
                Expression::ChainExpression(chain) => {
                    self.chains.push(Vec::new());
                    if let Some(member) = chain.expression.as_member_expression() {
                        self.method_callee(member);
                    } else {
                        self.emit(Op::Undefined);
                        self.chain_element(&chain.expression);
                        // The value of a call has no `this`, but `undefined` is below it.
                        let jumps = self.chains.pop().unwrap_or_default();
                        let end = self.emit_jump(Op::Jump);
                        self.land_all(jumps);
                        self.emit(Op::Undefined);
                        self.land(end);
                        return;
                    }
                    self.end_chain(2);
                }
                inner => {
                    let is_reference = matches!(
                        inner,
                        Expression::ParenthesizedExpression(_) | Expression::Identifier(_)
                    ) || inner.is_member_expression();
                    if is_reference {
                        self.callee(inner);
                    } else {
                        self.emit(Op::Undefined);
                        self.expression(inner);
                    }
                }
            },
            Expression::Identifier(id) => match self.find(id.name.as_str()) {
                Found::Slot(place, _) => {
                    self.emit(Op::Undefined);
                    self.emit(Op::GetSlot(place));
                }
                Found::Dynamic => {
                    let name = self.name(id.name.as_str());
                    self.emit(Op::Resolve(name));
                    self.emit(Op::CallReference);
                }
            },
            callee => {
                if let Some(member) = callee.as_member_expression() {
                    self.method_callee(member);
                } else {
                    self.emit(Op::Undefined);
                    self.expression(callee);
                }
            }
        }
    }

    fn method_callee(&mut self, member: &MemberExpression<'a>) {
        if matches!(member.object(), Expression::Super(_)) {
            self.this();
            self.member(member);
            return;
        }
        self.expression(member.object());
        self.short_circuit(member.optional(), 1);
        self.emit(Op::Dup);
        self.property(member);
    }

    /// Pushes arguments and returns their number, or makes a list if that isn't known.
    fn arguments(&mut self, arguments: &[Argument<'a>]) -> Option<u16> {
        if !arguments
            .iter()
            .any(|it| matches!(it, Argument::SpreadElement(_)))
        {
            for argument in arguments {
                self.expression(argument.to_expression());
            }
            return Some(super::index(arguments.len()));
        }
        self.argument_list(arguments);
        None
    }

    fn argument_list(&mut self, arguments: &[Argument<'a>]) {
        self.emit(Op::StartList);
        for argument in arguments {
            match argument {
                Argument::SpreadElement(it) => self.spread(&it.argument),
                argument => {
                    self.expression(argument.to_expression());
                    self.emit(Op::PushItem);
                }
            }
        }
    }

    fn call(&mut self, it: &CallExpression<'a>) {
        if matches!(it.callee, Expression::Super(_)) {
            if let Some(place) = self.outside(CONSTRUCT) {
                self.emit(Op::Undefined);
                self.emit(Op::GetSlot(place));
                self.argument_list(&it.arguments);
                let source = self.text_of(&it.callee);
                self.emit(Op::CallList(source));
                return;
            }
            let places = [FUNCTION, NEW_TARGET, THIS].map(|name| self.context(name));
            let [Some(function), Some(target), Some(this)] = places else {
                return self.unsupported();
            };
            self.emit(Op::GetSlot(function));
            self.emit(Op::SuperConstructor);
            self.emit(Op::GetSlot(target));
            self.argument_list(&it.arguments);
            self.emit(Op::SuperCall(this));
            return;
        }
        self.callee(&it.callee);
        self.short_circuit(it.optional, 2);
        let source = self.text_of(&it.callee);
        let is_eval = !it.optional
            && matches!(it.callee.without_parentheses(), Expression::Identifier(id) if id.name == "eval");
        let count = self.arguments(&it.arguments);
        self.emit(match (count, is_eval) {
            (Some(count), false) => Op::Call(count, source),
            (None, false) => Op::CallList(source),
            (Some(count), true) => Op::Evaluate(count, source),
            (None, true) => Op::EvaluateList(source),
        });
    }
}

fn binary(operator: BinaryOperator) -> BinaryOp {
    match operator {
        BinaryOperator::Equality => BinaryOp::LooselyEqual,
        BinaryOperator::Inequality => BinaryOp::LooselyUnequal,
        BinaryOperator::StrictEquality => BinaryOp::StrictlyEqual,
        BinaryOperator::StrictInequality => BinaryOp::StrictlyUnequal,
        BinaryOperator::LessThan => BinaryOp::Less,
        BinaryOperator::LessEqualThan => BinaryOp::LessOrEqual,
        BinaryOperator::GreaterThan => BinaryOp::Greater,
        BinaryOperator::GreaterEqualThan => BinaryOp::GreaterOrEqual,
        BinaryOperator::Addition => BinaryOp::Add,
        BinaryOperator::Subtraction => BinaryOp::Subtract,
        BinaryOperator::Multiplication => BinaryOp::Multiply,
        BinaryOperator::Division => BinaryOp::Divide,
        BinaryOperator::Remainder => BinaryOp::Remainder,
        BinaryOperator::Exponential => BinaryOp::Exponentiate,
        BinaryOperator::ShiftLeft => BinaryOp::ShiftLeft,
        BinaryOperator::ShiftRight => BinaryOp::ShiftRight,
        BinaryOperator::ShiftRightZeroFill => BinaryOp::ShiftRightUnsigned,
        BinaryOperator::BitwiseOR => BinaryOp::Or,
        BinaryOperator::BitwiseXOR => BinaryOp::Xor,
        BinaryOperator::BitwiseAnd => BinaryOp::And,
        BinaryOperator::In => BinaryOp::In,
        BinaryOperator::Instanceof => BinaryOp::Instanceof,
    }
}

/// The operator of `x op= y`.
fn compound(operator: AssignmentOperator) -> BinaryOp {
    let operator = operator.to_binary_operator();
    binary(operator.expect("logical operators are handled before"))
}
