//! Assignment targets and patterns.

use oxc_ast::ast::{
    ArrayAssignmentTarget, ArrayPattern, AssignmentTarget, AssignmentTargetMaybeDefault,
    AssignmentTargetProperty, BindingPattern, Expression, MemberExpression, ObjectAssignmentTarget,
    ObjectPattern, SimpleAssignmentTarget,
};

use super::{
    super::code::{HandlerKind, Op, SuperBase, VariableKind},
    Compiler, Found,
};

/// Something to assign, after what it needs is on the stack.
#[derive(Debug, Clone, Copy)]
pub(super) enum Target {
    Slot(super::Place, VariableKind),
    Reference,
    Named(u32),
    Element,
    Super(SuperBase),
    Private,
}

impl Target {
    /// How many values it has on the stack.
    pub(super) fn values(self) -> u8 {
        match self {
            Self::Slot(..) | Self::Reference => 0,
            Self::Named(_) => 1,
            Self::Element | Self::Private => 2,
            Self::Super(_) => 3,
        }
    }
}

/// How the names of a pattern get their values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Bind {
    /// `var`: by assigning them.
    Assign,
    /// `let`, `const` and parameters.
    Initialize,
}

impl<'a> Compiler<'a, '_> {
    pub(super) fn variable_target(&mut self, name: &str) -> Target {
        match self.find(name) {
            Found::Slot(place, kind) => Target::Slot(place, kind),
            Found::Dynamic => {
                let name = self.name(name);
                self.emit(Op::Resolve(name));
                Target::Reference
            }
        }
    }

    pub(super) fn member_target(&mut self, member: &MemberExpression<'a>) -> Target {
        match member {
            MemberExpression::StaticMemberExpression(it) => {
                let key = self.name(it.property.name.as_str());
                if matches!(it.object, Expression::Super(_)) {
                    let base = self.super_reference(|compiler| compiler.emit(Op::Key(key)));
                    return Target::Super(base);
                }
                self.expression(&it.object);
                Target::Named(key)
            }
            MemberExpression::ComputedMemberExpression(it) => {
                if matches!(it.object, Expression::Super(_)) {
                    let base = self.super_reference(|compiler| compiler.expression(&it.expression));
                    return Target::Super(base);
                }
                self.expression(&it.object);
                if let Some(key) = self.text_key(&it.expression) {
                    return Target::Named(key);
                }
                self.expression(&it.expression);
                Target::Element
            }
            MemberExpression::PrivateFieldExpression(it) => {
                self.expression(&it.object);
                self.private_name(it.field.name.as_str());
                Target::Private
            }
        }
    }

    pub(super) fn simple_target(&mut self, target: &SimpleAssignmentTarget<'a>) -> Target {
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = target {
            return self.variable_target(id.name.as_str());
        }
        let member = target.as_member_expression();
        self.member_target(member.expect("only JavaScript is parsed"))
    }

    /// Assigns the top value, and leaves it there.
    pub(super) fn put(&mut self, target: Target) {
        match target {
            Target::Slot(_, VariableKind::FunctionName) if !self.is_strict => {}
            Target::Slot(place, VariableKind::Const | VariableKind::FunctionName) => {
                self.emit(Op::AssignConstant(place));
            }
            Target::Slot(place, _) => self.emit(Op::SetSlot(place)),
            Target::Reference => self.emit(Op::PutReference),
            Target::Named(key) => self.put_named(key),
            Target::Element => self.emit(Op::PutElement),
            Target::Super(base) => self.emit(Op::PutSuper(base)),
            Target::Private => self.emit(Op::PutPrivate),
        }
    }

    /// Pushes the value of a target that is assigned later.
    pub(super) fn peek(&mut self, target: Target) {
        match target {
            Target::Slot(place, _) => self.emit(Op::GetSlot(place)),
            Target::Reference => self.emit(Op::PeekReference),
            Target::Named(key) => {
                self.emit(Op::Dup);
                self.get_named(key);
            }
            Target::Element => {
                self.emit(Op::ToElementKey);
                self.emit(Op::Pick(1));
                self.emit(Op::Pick(1));
                self.emit(Op::GetElement);
            }
            Target::Super(base) => {
                self.emit(Op::ToPropertyKey);
                for _ in 0..3 {
                    self.emit(Op::Pick(2));
                }
                self.emit(Op::GetSuper(base));
            }
            Target::Private => {
                self.emit(Op::Pick(1));
                self.emit(Op::Pick(1));
                self.emit(Op::GetPrivate);
            }
        }
    }

    /// Assigns the value below what `target` pushed, and takes it.
    pub(super) fn assign_below(&mut self, target: Target) {
        if target.values() > 0 {
            self.emit(Op::Pull(target.values()));
        }
        self.put(target);
        self.emit(Op::Pop);
    }

    /// Assigns the top value to a target or pattern, and takes it.
    pub(super) fn assign(&mut self, target: &AssignmentTarget<'a>) {
        match target {
            AssignmentTarget::ArrayAssignmentTarget(array) => self.assign_array(array),
            AssignmentTarget::ObjectAssignmentTarget(object) => self.assign_object(object),
            target => {
                let target = target.as_simple_assignment_target();
                let target = self.simple_target(target.expect("it isn't a pattern"));
                self.assign_below(target);
            }
        }
    }

    /// Replaces the top value by a default if it is `undefined`.
    fn default(&mut self, value: &Expression<'a>, name: Option<&str>) {
        let jump = self.emit_jump(Op::JumpUnlessUndefined);
        match name {
            Some(name) => self.named(value, &name.into()),
            None => self.expression(value),
        }
        self.land(jump);
    }

    /// Assigns what `get` pushes to one element of a pattern. What the element's target needs
    /// comes first.
    fn assign_element(
        &mut self,
        element: &AssignmentTargetMaybeDefault<'a>,
        get: impl FnOnce(&mut Self, u8),
    ) {
        let (target, default) = match element {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(it) => {
                (&it.binding, Some(&it.init))
            }
            it => (it.as_assignment_target().expect("no default"), None),
        };
        let name = match target {
            AssignmentTarget::AssignmentTargetIdentifier(id) => Some(id.name.as_str()),
            _ => None,
        };
        let simple = target.as_simple_assignment_target();
        let simple = simple.map(|target| self.simple_target(target));
        get(self, simple.map_or(0, Target::values));
        if let Some(default) = default {
            self.default(default, name);
        }
        match simple {
            Some(simple) => {
                self.put(simple);
                self.emit(Op::Pop);
            }
            None => self.assign(target),
        }
    }

    fn start_array(&mut self) {
        let text = self.value("".into());
        self.emit(Op::Iterate(text));
        self.push_handler(HandlerKind::Iterator);
    }

    fn end_array(&mut self) {
        self.pop_handler();
        self.emit(Op::CloseIterator);
    }

    fn skip_element(&mut self) {
        self.emit(Op::NextOrUndefined);
        self.emit(Op::Pop);
    }

    fn assign_array(&mut self, array: &ArrayAssignmentTarget<'a>) {
        self.start_array();
        for element in &array.elements {
            match element.as_assignment_target_maybe_default() {
                Some(element) => {
                    self.assign_element(element, |it, _| it.emit(Op::NextOrUndefined));
                }
                None => self.skip_element(),
            }
        }
        if let Some(rest) = &array.rest {
            let simple = rest.target.as_simple_assignment_target();
            if let Some(simple) = simple {
                let target = self.simple_target(simple);
                self.emit(Op::RestItems);
                self.put(target);
                self.emit(Op::Pop);
            } else {
                self.emit(Op::RestItems);
                self.assign(&rest.target);
            }
        }
        self.end_array();
    }

    fn require_coercible(&mut self) {
        let text = self.value("".into());
        self.emit(Op::RequireCoercible(text));
    }

    /// Reads a property for a pattern, whose key is on the stack above its source and below
    /// `values` others.
    fn pattern_property(&mut self, values: u8) {
        self.emit(Op::Pick(values + 1));
        self.emit(Op::Pick(values + 1));
        self.emit(Op::GetElement);
    }

    fn assign_object(&mut self, object: &ObjectAssignmentTarget<'a>) {
        self.require_coercible();
        let has_rest = object.rest.is_some();
        if has_rest {
            self.emit(Op::StartList);
        }
        for property in &object.properties {
            match property {
                AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(it) => {
                    let name = it.binding.name.as_str();
                    self.excluded_key(has_rest, |compiler| {
                        let key = compiler.name(name);
                        compiler.emit(Op::Key(key));
                    });
                    let target = self.variable_target(name);
                    self.pattern_property(0);
                    if let Some(default) = &it.init {
                        self.default(default, Some(name));
                    }
                    self.put(target);
                    self.emit(Op::Pop);
                }
                AssignmentTargetProperty::AssignmentTargetPropertyProperty(it) => {
                    self.excluded_key(has_rest, |compiler| compiler.property_key(&it.name));
                    self.assign_element(&it.binding, Self::pattern_property);
                }
            }
            self.emit(Op::Pop);
        }
        match &object.rest {
            Some(rest) => {
                let simple = rest.target.as_simple_assignment_target();
                if let Some(simple) = simple {
                    let target = self.simple_target(simple);
                    self.emit(Op::Pull(target.values()));
                    self.emit(Op::RestObject);
                    self.put(target);
                    self.emit(Op::Pop);
                } else {
                    self.emit(Op::RestObject);
                    self.assign(&rest.target);
                }
            }
            None => self.emit(Op::Pop),
        }
    }

    /// Pushes a key, and adds it to those that a rest element leaves out.
    fn excluded_key(&mut self, has_rest: bool, key: impl FnOnce(&mut Self)) {
        key(self);
        if has_rest {
            self.emit(Op::Dup);
            self.emit(Op::PushItem);
        }
    }

    /// Gives the names of a pattern the top value, and takes it.
    pub(super) fn bind(&mut self, pattern: &BindingPattern<'a>, how: Bind) {
        self.bind_element(pattern, how, None, |_| {});
    }

    /// The same with a default, for what `get` pushes. A variable is found first.
    pub(super) fn bind_element(
        &mut self,
        pattern: &BindingPattern<'a>,
        how: Bind,
        default: Option<&Expression<'a>>,
        get: impl FnOnce(&mut Self),
    ) {
        match pattern {
            BindingPattern::AssignmentPattern(it) => {
                self.bind_element(&it.left, how, Some(&it.right), get);
            }
            BindingPattern::BindingIdentifier(id) => {
                let name = id.name.as_str();
                let target = (how == Bind::Assign).then(|| self.variable_target(name));
                get(self);
                if let Some(default) = default {
                    self.default(default, Some(name));
                }
                match target {
                    Some(target) => {
                        self.put(target);
                        self.emit(Op::Pop);
                    }
                    None => self.initialize(name),
                }
            }
            pattern => {
                get(self);
                if let Some(default) = default {
                    self.default(default, None);
                }
                match pattern {
                    BindingPattern::ArrayPattern(array) => self.bind_array(array, how),
                    BindingPattern::ObjectPattern(object) => self.bind_object(object, how),
                    _ => unreachable!("matched before"),
                }
            }
        }
    }

    fn bind_array(&mut self, array: &ArrayPattern<'a>, how: Bind) {
        self.start_array();
        for element in &array.elements {
            match element.as_binding_pattern() {
                Some(element) => {
                    self.bind_element(element, how, None, |it| it.emit(Op::NextOrUndefined));
                }
                None => self.skip_element(),
            }
        }
        if let Some(rest) = &array.rest {
            self.bind_element(&rest.argument, how, None, |it| it.emit(Op::RestItems));
        }
        self.end_array();
    }

    fn bind_object(&mut self, object: &ObjectPattern<'a>, how: Bind) {
        self.require_coercible();
        let has_rest = object.rest.is_some();
        if has_rest {
            self.emit(Op::StartList);
        }
        for property in &object.properties {
            self.excluded_key(has_rest, |compiler| compiler.property_key(&property.key));
            self.bind_element(&property.value, how, None, |it| it.pattern_property(0));
            self.emit(Op::Pop);
        }
        match &object.rest {
            Some(rest) => {
                self.bind_element(&rest.argument, how, None, |it| it.emit(Op::RestObject));
            }
            None => self.emit(Op::Pop),
        }
    }
}
