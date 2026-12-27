//! Strings whose type is known, which are `js::JsString`s.

use std::collections::BTreeSet;

use oxc_ast::ast::{
    CallExpression, ComputedMemberExpression, Expression, SimpleAssignmentTarget,
    StaticMemberExpression, TemplateLiteral,
};
use oxc_semantic::SymbolFlags;
use oxc_syntax::{node::NodeId, operator::BinaryOperator, symbol::SymbolId};

use super::{
    Cut, Ex, Integer, Kind, Lowerer, Stored, Unit,
    assign::Place,
    expression::returned,
    quote, tag_of,
    writers::{TextPart, codes, is_written, written},
};
use crate::analysis::{Capture, Storage, Type};

impl Ex {
    /// A `js::JsString` that nothing else owns.
    pub(super) fn string(code: impl Into<String>) -> Self {
        Self {
            ty: Type::String,
            ..Self::value(code)
        }
    }

    /// The concatenation of code for `js::Part`s, evaluated in order.
    pub(super) fn concatenation(parts: Vec<TextPart>) -> Self {
        let code = if is_written(&parts) {
            format!(
                "({{ let joined_text = &mut js::TextWriter::new(); {} joined_text.finish()? }})",
                written(&parts)
            )
        } else {
            format!("js::concat(&[{}])?", codes(&parts))
        };
        Self {
            parts: Some(parts),
            ..Self::string(code)
        }
    }

    /// `ToString` of a Number.
    pub(super) fn number_text(number: &str) -> Self {
        Self {
            parts: Some(vec![format!("js::Part::number({number})").into()]),
            ..Self::string(format!("js::number_to_string({number})"))
        }
    }

    /// The code for what this adds to the end of the String that `held` is the code of, if it
    /// only does that.
    pub(super) fn added_to(&self, held: &Self) -> Option<String> {
        let (first, rest) = self.parts.as_ref()?.split_first()?;
        (held.parts.is_none() && codes(&held.string_parts("to_text")) == first.code)
            .then(|| codes(rest))
    }

    /// The code for what this adds to the end of the variable `name`, if it only does that.
    pub(super) fn added_to_variable(&self, name: &str) -> Option<&[TextPart]> {
        let rest = self.parts_after(name)?;
        (!has_word(&codes(rest), name)).then_some(rest)
    }

    /// The parts after the variable `name`, if this starts with that.
    pub(super) fn parts_after(&self, name: &str) -> Option<&[TextPart]> {
        let (first, rest) = self.parts.as_ref()?.split_first()?;
        let is_first = [
            format!("js::Part::text(&{name})"),
            format!("js::Part::optional(&{name})"),
        ]
        .contains(&first.code);
        is_first.then_some(rest)
    }

    /// The code for what this adds before and after the String of the variable `name`, if it only
    /// does that.
    pub(super) fn added_around_variable(&self, name: &str) -> Option<(String, String)> {
        let parts = self.parts.as_ref()?;
        let (text, optional) = (
            format!("js::Part::text(&{name})"),
            format!("js::Part::optional(&{name})"),
        );
        let index = parts
            .iter()
            .position(|part| part.code == text || part.code == optional)?;
        let (before, after) = (codes(&parts[..index]), codes(&parts[index + 1..]));
        (!has_word(&before, name) && !has_word(&after, name)).then_some((before, after))
    }

    /// Whether this concatenation is the same as `other`, or the other way around, without making
    /// a String of it.
    pub(super) fn concatenation_is(&self, other: &Self, is_first: bool) -> Option<String> {
        let parts = codes(self.parts.as_ref()?);
        if !matches!(other.ty, Type::String | Type::OptionalString) || other.text.is_some() {
            return None;
        }
        let other = other.looked_ref();
        Some(if is_first {
            format!("js::concatenation_is(&[{parts}], {other})?")
        } else {
            format!("js::is_concatenation({other}, &[{parts}])?")
        })
    }

    /// A String as a `&js::JsString`.
    pub(super) fn string_ref(&self) -> String {
        match self.kind {
            Kind::Reference => self.code.clone(),
            _ => format!("&{}", self.operand()),
        }
    }

    /// A String as a `&js::JsString` for something that only looks at it, which lasts until the end
    /// of the Rust statement.
    pub(super) fn looked_ref(&self) -> String {
        self.looked_at().unwrap_or_else(|| self.string_ref())
    }

    /// The same for one that would be allocated otherwise.
    pub(super) fn looked_at(&self) -> Option<String> {
        if self.ty != Type::String || self.kind != Kind::Owned || self.unit.is_some() {
            return None;
        }
        if let Some(cut) = &self.cut {
            let (method, text, arguments) = (cut.method, &cut.looked_at, &cut.arguments);
            return Some(format!(
                "js::StackText::new().{method}({text}, {arguments})"
            ));
        }
        let parts = self.parts.as_ref().filter(|it| !is_written(it))?;
        let parts = codes(parts);
        Some(format!("js::StackText::new().concat(&[{parts}])?"))
    }

    /// A String as an owned `js::JsString`.
    pub(super) fn string_owned(&self) -> String {
        match self.kind {
            Kind::Owned => self.code.clone(),
            _ if let Some(value) = self.boxed.as_ref().and_then(|it| it.taken()) => {
                format!("js::into_string({value})")
            }
            _ => format!("{}.clone()", self.operand()),
        }
    }

    /// What a reference refers to, or a value as it is, for comparisons.
    pub(super) fn string_place(&self) -> String {
        match self.kind {
            Kind::Reference => format!("*{}", self.operand()),
            _ => match self.looked_at() {
                Some(text) => format!("*{text}"),
                None => self.operand(),
            },
        }
    }

    /// This String compared with a literal, whose Rust code is `text`.
    pub(super) fn compared_with(&self, operator: BinaryOperator, text: &str) -> Option<Self> {
        use BinaryOperator as Op;
        let (is_equality, is_negated) = match operator {
            Op::StrictEquality | Op::Equality => (true, false),
            Op::StrictInequality | Op::Inequality => (true, true),
            _ => (false, false),
        };
        let not = if is_negated { "!" } else { "" };
        if is_equality && let Some(tag) = &self.tag {
            let symbol = if is_negated { "!=" } else { "==" };
            return Some(Self::boolean(format!("{tag} {symbol} {}", tag_of(text))));
        }
        if let Some(unit) = &self.unit
            && let Some(literal) = single_unit(text)
        {
            let code = &unit.code;
            let symbol = match operator {
                _ if is_negated => "!=",
                _ if is_equality => "==",
                Op::LessThan => "<",
                Op::LessEqualThan => "<=",
                Op::GreaterThan => ">",
                Op::GreaterEqualThan => ">=",
                _ => return None,
            };
            return Some(Self::boolean(if is_equality {
                format!("{code} {symbol} ::std::option::Option::Some({literal})")
            } else {
                // The empty String is before all others, and `undefined` compares with none.
                let is_before = matches!(operator, Op::LessThan | Op::LessEqualThan);
                let test = if unit.or_empty && is_before {
                    "is_none_or"
                } else {
                    "is_some_and"
                };
                format!("{code}.{test}(|it| it {symbol} {literal})")
            }));
        }
        if is_equality
            && let Some(value) = self.code.strip_prefix("js::object_to_string(")
            && let Some(value) = value.strip_suffix(")?")
            && text.starts_with("\"[object ")
            && text.ends_with("]\"")
        {
            return Some(Self::boolean(format!(
                "{not}js::is_object_of({value}, {text})?"
            )));
        }
        let around = self.place();
        let place = &around.place;
        let code = if is_equality {
            format!("{not}{}", around.wrap(&format!("{place}.is({text})")))
        } else {
            let test = match operator {
                Op::LessThan => "is_lt",
                Op::LessEqualThan => "is_le",
                Op::GreaterThan => "is_gt",
                Op::GreaterEqualThan => "is_ge",
                _ => return None,
            };
            let order = around.wrap(&format!("{place}.order({text})"));
            format!("{order}.is_some_and(::std::cmp::Ordering::{test})")
        };
        Some(Self::boolean(code))
    }

    /// The code of a `js::Value` that is made here and that nothing else has.
    fn taken(&self) -> Option<&str> {
        let is_taken = self.kind == Kind::Owned
            && self.boxed.is_none()
            && matches!(self.ty, Type::Any | Type::Unknown);
        is_taken.then_some(self.code.as_str())
    }

    /// What `convert`, a function of the runtime, makes a String of this. One that it already is
    /// isn't counted if nothing else has the value.
    pub(super) fn converted(&self, convert: &str) -> String {
        if matches!(self.ty, Type::Mixed(_)) {
            return format!("js::{convert}({})?", self.clone().handed().by_ref());
        }
        match self.taken() {
            Some(value) => format!("js::owned_{convert}({value})?"),
            None => format!("js::{convert}({})?", self.by_ref()),
        }
    }

    /// The `js::Part`s that this adds to a String. `convert` is what converts a value that
    /// isn't primitive.
    pub(super) fn string_parts(&self, convert: &str) -> Vec<TextPart> {
        if let Some(parts) = &self.parts {
            return parts.clone();
        }
        if let Some(text) = &self.text {
            return vec![format!("js::Part::ascii({text})").into()];
        }
        if let Some(unit) = &self.unit {
            let otherwise = if unit.or_empty { "" } else { "undefined" };
            return vec![format!("js::Part::unit({}, {otherwise:?})", unit.code).into()];
        }
        let code = match self.ty {
            Type::String => format!("js::Part::text({})", self.string_ref()),
            Type::Number => format!("js::Part::number({})", self.code),
            Type::Boolean => format!("js::Part::boolean({})", self.code),
            Type::OptionalString => format!("js::Part::optional({})", self.string_ref()),
            _ => format!("js::Part::text(&{})", self.converted(convert)),
        };
        vec![TextPart {
            code,
            written: self.written.as_deref().map(str::to_owned),
        }]
    }
}

/// Whether Rust code is only a variable, or a reference to one.
fn is_variable(code: &str) -> bool {
    let name = code.strip_prefix('&').unwrap_or(code);
    name.bytes()
        .all(|it| it.is_ascii_alphanumeric() || it == b'_')
}

/// Whether Rust code can use the variable `name`.
fn has_word(code: &str, name: &str) -> bool {
    code.split(|it: char| !it.is_alphanumeric() && it != '_')
        .any(|word| word == name)
}

/// The String, or what may be `undefined`, that `unit`, an `Option<u16>`, stands for.
pub(super) fn unit_as(ty: Type, unit: String, or_empty: bool) -> Ex {
    let method = if or_empty {
        "of_unit_or_empty"
    } else {
        "of_unit"
    };
    let code = format!("js::JsString::{method}({unit})");
    Ex {
        unit: Some(Unit {
            code: unit,
            or_empty,
        }),
        ..match (ty, or_empty) {
            (Type::String, _) => Ex::string(code),
            (_, true) => Ex::optional(ty, format!("js::OptionalString::from({code})")),
            (_, false) => Ex::optional(ty, code),
        }
    }
}

/// The code unit that a literal, given as Rust code, is, if it is only one.
fn single_unit(text: &str) -> Option<String> {
    let inner = text.strip_prefix('"')?.strip_suffix('"')?;
    let is_single = inner.len() == 1 || inner.len() == 2 && inner.starts_with('\\');
    // `'"'` needs no escape, and `'\''` does.
    let inner = if inner == "'" { "\\'" } else { inner };
    is_single.then(|| format!("u16::from(b'{inner}')"))
}

impl<'a> Lowerer<'_, 'a> {
    /// The variable that a concatenation starts with.
    pub(super) fn first_of(&self, mut it: &Expression<'a>) -> Option<SymbolId> {
        loop {
            it = match it.without_parentheses() {
                Expression::BinaryExpression(sum) if sum.operator == BinaryOperator::Addition => {
                    &sum.left
                }
                Expression::TemplateLiteral(template)
                    if template.quasis.first()?.value.raw.is_empty() =>
                {
                    template.expressions.first()?
                }
                Expression::Identifier(id) => return self.symbol(id),
                _ => return None,
            }
        }
    }

    /// Whether `one` or `other` adds to the String that the variable has.
    pub(super) fn is_growing(
        &self,
        symbol: SymbolId,
        one: &Expression<'a>,
        other: &Expression<'a>,
    ) -> bool {
        let is_text = self
            .variable(symbol)
            .is_some_and(|it| matches!(it.ty, Type::String | Type::OptionalString));
        is_text
            && [one, other]
                .map(|it| self.first_of(it))
                .contains(&Some(symbol))
    }

    /// Remembers which uses of the function's own variables in `returned` are their last: as its
    /// value, and in front of a concatenation that is its value.
    pub(super) fn consume(&mut self, returned: &Expression<'a>) {
        let node = match returned.without_parentheses() {
            Expression::BinaryExpression(it) => it.node_id.get(),
            Expression::TemplateLiteral(it) => it.node_id.get(),
            Expression::ConditionalExpression(it) => {
                self.consume(&it.consequent);
                return self.consume(&it.alternate);
            }
            Expression::LogicalExpression(it) => return self.consume(&it.right),
            Expression::ArrayExpression(_) | Expression::ObjectExpression(_) => {
                return self.renew_returned(returned);
            }
            Expression::Identifier(it) => {
                if let Some(symbol) = self.symbol(it)
                    && let Some(variable) = self.variable(symbol)
                    && matches!(variable.ty, Type::Any | Type::Unknown | Type::String)
                    && variable.storage == Storage::Local
                    && variable.frame == self.frame
                    && !variable.is_checked
                    && self.is_of_function(symbol, it.node_id.get())
                {
                    self.consumed.push((it.node_id.get(), symbol));
                }
                return;
            }
            _ => return,
        };
        if let Some(symbol) = self.first_of(returned)
            && let Some(variable) = self.variable(symbol)
            && variable.ty == Type::String
            && variable.storage == Storage::Local
            && variable.frame == self.frame
            && !variable.is_checked
            && self.is_of_function(symbol, returned.node_id())
        {
            self.consumed.push((node, symbol));
        }
    }

    /// Whether a variable is one of the innermost function around a node. A closure can run several
    /// times for one variable of the function around it.
    pub(super) fn is_of_function(&self, symbol: SymbolId, node: NodeId) -> bool {
        let scoping = &self.module.scoping;
        let function = |scope| {
            let mut around = scoping.scope_ancestors(scope);
            around.find(|it| scoping.scope_flags(*it).is_function())
        };
        function(scoping.symbol_scope_id(symbol))
            == function(self.module.nodes.get_node(node).scope_id())
    }

    /// What a variable holds, given away if this is its last use.
    pub(super) fn last_use(&self, node: NodeId, value: Ex) -> Ex {
        let is_owned = matches!(value.kind, Kind::Variable(Some(_))) && value.borrows.is_none();
        if is_owned && self.consumed.iter().any(|(it, _)| *it == node) {
            Ex {
                kind: Kind::Owned,
                ..value
            }
        } else {
            value
        }
    }

    /// The value of a concatenation, which grows in the memory of the variable that it starts
    /// with if that is consumed.
    pub(super) fn consuming(&self, node: NodeId, value: Ex) -> Ex {
        let Some((_, symbol)) = self.consumed.iter().find(|(it, _)| *it == node) else {
            return value;
        };
        let name = self.name(Capture::Symbol(*symbol));
        match value.added_to_variable(&name) {
            Some(added) => {
                let added = codes(added);
                Ex::string(format!("js::appended({name}, &[{added}])?"))
            }
            None => value,
        }
    }

    /// `place += …` as a statement, where a field or a variable that other functions have holds
    /// a String. It can then grow in place.
    pub(super) fn grow(&mut self, place: &Place, value: &Ex) -> Option<String> {
        let parts = value.parts.as_ref()?;
        let is_simple = |part: &TextPart| {
            let part = &part.code;
            let is_plain =
                |inner: &str| is_variable(inner.strip_suffix(".known_text()").unwrap_or(inner));
            part.starts_with("js::Part::ascii(")
                || part
                    .split_once('(')
                    .and_then(|(_, inner)| inner.strip_suffix(')'))
                    .is_some_and(is_plain)
        };
        // Then nothing can change what the place holds meanwhile.
        let are_simple = parts.iter().skip(1).all(is_simple);
        if let Place::Field(object, field) = place
            && let Some(cell) = field.value_cell(object)
        {
            // Whatever it holds, all of this is a String.
            let added = value.added_to(&field.get(object)).filter(|_| are_simple)?;
            return Some(format!("js::grow_value({cell}, &[{added}])?;"));
        }
        let (held, cell) = match place {
            Place::Field(object, field) => (field.get(object), field.text_cell(object)?),
            Place::Variable(symbol) => {
                let variable = self.variable(*symbol)?;
                let is_binding = matches!(variable.storage, Storage::Shared | Storage::Static)
                    && variable.ty == Type::String
                    && !variable.is_checked;
                let flags = self.module.scoping.symbol_flags(*symbol);
                if !is_binding
                    || flags.intersects(SymbolFlags::ConstVariable | SymbolFlags::Import)
                    || flags.is_function()
                {
                    return None;
                }
                let name = self.name(Capture::Symbol(*symbol));
                (self.read(*symbol), format!("&{name}"))
            }
            _ => return None,
        };
        let added = value.added_to(&held)?;
        if are_simple {
            return Some(format!("js::grow({cell}, &[{added}])?;"));
        }
        let held = held.string_owned();
        // The program sees what the place held before the rest was evaluated.
        Some(format!("js::append_to({cell}, {held}, &[{added}])?;"))
    }

    /// `left + right`, where one is a String.
    pub(super) fn added(&self, left: &Ex, right: &Ex) -> Ex {
        let is_primitive = !matches!(left.ty.defined(), Type::Any | Type::Unknown);
        // Both are evaluated before the left one is converted.
        if !is_primitive && !right.is_pure && !matches!(right.kind, Kind::Variable(_)) {
            let (x, y) = (self.temporary("left"), self.temporary("right"));
            let bound = Ex {
                ty: right.ty,
                kind: Kind::Variable(None),
                ..Ex::value(y.clone())
            };
            return Ex::string(format!(
                "{{ let {x} = {}; let {y} = {}; js::concat(&[js::Part::text(&js::to_text(&{x})?), {}])? }}",
                left.owned(),
                right.represented_as(right.ty),
                codes(&bound.string_parts("to_text"))
            ));
        }
        let mut parts = left.string_parts("to_text");
        parts.extend(right.string_parts("to_text"));
        Ex::concatenation(parts)
    }

    /// A template without a tag, which has expressions.
    pub(super) fn template_parts(&mut self, it: &TemplateLiteral<'a>) -> Ex {
        let mut parts = Vec::new();
        for (index, quasi) in it.quasis.iter().enumerate() {
            if let Some(cooked) = quasi.value.cooked
                && !cooked.is_empty()
            {
                let part = match cooked.as_str() {
                    Some(text) if text.is_ascii() => format!("js::Part::ascii({})", quote(text)),
                    Some(text) => format!("js::Part::text(&js::text!({}))", quote(text)),
                    None => format!("js::Part::text(&{})", super::units(cooked)),
                };
                parts.push(part.into());
            }
            if let Some(expression) = it.expressions.get(index) {
                let mut value = self.primitive(expression);
                let later: Vec<&Expression<'a>> = it.expressions.iter().skip(index + 1).collect();
                self.keep(&mut value, &later);
                parts.extend(value.string_parts("to_string"));
            }
        }
        Ex::concatenation(parts)
    }

    /// `text[index]`, for a String or one that may be `undefined`, and a Number.
    pub(super) fn string_element(&mut self, it: &ComputedMemberExpression<'a>) -> Option<Ex> {
        let is_optional = self.type_of(&it.object) == Type::OptionalString;
        let is_known = !it.optional
            && (is_optional || self.type_of(&it.object) == Type::String)
            && self.type_of(&it.expression) == Type::Number;
        if !is_known {
            return None;
        }
        let operands = self.operands(&[&it.object, &it.expression]);
        let around = match self.view(&it.object) {
            Some(view) => view,
            None => self.text_place(&operands[0], &[&it.expression]),
        };
        let index = operands[1].index();
        let text = &around.place;
        // Which throws for `undefined`.
        let [unit, element] = if is_optional {
            ["reading_unit", "reading_element"].map(|it| format!("{text}.{it}({index})?"))
        } else {
            ["unit", "element"].map(|it| format!("{text}.{it}({index})"))
        };
        Some(Ex {
            unit: Some(Unit {
                code: around.wrap(&unit),
                or_empty: false,
            }),
            ..returned(Type::OptionalString, around.wrap(&element))
        })
    }

    /// Whether this is a variable whose value never changes, so that a reference to it is valid
    /// as long as what is in scope now.
    fn is_unchanged(&self, it: &Expression<'a>) -> bool {
        let Expression::Identifier(id) = it.without_parentheses() else {
            return false;
        };
        self.symbol(id).is_some_and(|symbol| {
            let Some(variable) = self.variable(symbol) else {
                return false;
            };
            let is_held = variable.is_held() && !self.module.scoping.symbol_is_mutated(symbol);
            is_held || !variable.is_checked && self.is_lasting_binding(self.module, symbol)
        })
    }

    /// Where a String is that something is done with, and the value itself if evaluating
    /// `others`, which happens in between, could do more than calculate.
    fn text_place(&self, text: &Ex, others: &[&Expression<'a>]) -> Stored {
        if others.iter().all(|it| self.is_quiet(it)) {
            return text.place();
        }
        Stored {
            place: text.operand(),
            ..Stored::default()
        }
    }

    /// Whether evaluating this runs no other code of the program, and changes only Numbers.
    pub(super) fn is_quiet(&self, whole: &Expression<'a>) -> bool {
        let analysis = &self.module.analysis;
        match whole.without_parentheses() {
            Expression::Identifier(it) => self.symbol(it).is_some(),
            Expression::NumericLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::ThisExpression(_) => true,
            Expression::BinaryExpression(it) => {
                it.operator.is_arithmetic()
                    && [&it.left, &it.right]
                        .iter()
                        .all(|it| self.type_of(it).defined() == Type::Number && self.is_quiet(it))
            }
            Expression::StaticMemberExpression(it) => {
                let is_length = it.property.name == "length"
                    && (analysis.list(&it.object).is_some()
                        || self.type_of(&it.object) == Type::String);
                let is_field = || {
                    analysis
                        .struct_field(&it.object, &it.property.name)
                        .is_some()
                };
                (is_length || is_field()) && self.is_quiet(&it.object)
            }
            Expression::UpdateExpression(it) => {
                self.type_of(whole) == Type::Number
                    && match &it.argument {
                        SimpleAssignmentTarget::AssignmentTargetIdentifier(_) => true,
                        SimpleAssignmentTarget::StaticMemberExpression(it) => {
                            analysis
                                .struct_field(&it.object, &it.property.name)
                                .is_some_and(|(_, field)| field.ty == Type::Number)
                                && self.is_quiet(&it.object)
                        }
                        _ => false,
                    }
            }
            _ => false,
        }
    }

    /// `text.length`, of a String or one that may be `undefined`.
    pub(super) fn string_length(&mut self, it: &StaticMemberExpression<'a>) -> Option<Ex> {
        if it.property.name != "length" || it.optional {
            return None;
        }
        let check = match self.type_of(&it.object) {
            Type::String => "",
            Type::OptionalString => ".reading(\"length\")?",
            _ => return None,
        };
        let object = self.expression(&it.object);
        if check.is_empty()
            && let Some(parts) = &object.parts
        {
            let length = format!("js::concatenation_length(&[{}])?", codes(parts));
            return Some(Ex::integer(Integer::Unsigned(length)));
        }
        let around = self.view(&it.object).unwrap_or_else(|| object.place());
        let length = around.wrap(&format!("{}{check}.length()", around.place));
        Some(Ex::integer(Integer::Unsigned(length)))
    }

    /// A call of a method of a String that nothing can have changed.
    pub(super) fn string_call(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let analysis = &self.module.analysis;
        let (object, method) = analysis.string_call(&self.module.scoping, it)?;
        let is_optional = self.type_of(object) == Type::OptionalString;
        if !is_optional && self.type_of(object) != Type::String {
            return None;
        }
        let expressions: Option<Vec<_>> =
            it.arguments.iter().map(|it| it.as_expression()).collect();
        let expressions = expressions?;
        let types = expressions.iter().enumerate().map(|(index, it)| {
            // `undefined` is a text there.
            match self.type_of(it) {
                Type::OptionalString if index < method.required.len() => Type::String,
                ty => ty,
            }
        });
        let types: Vec<Type> = types.collect();
        if !method.accepts(&types) {
            return None;
        }
        let mut all = vec![object];
        all.extend(&expressions);
        let operands = self.operands(&all);
        if let ("includes", Type::String, [_, sought]) =
            (method.rust, self.type_of(object), &operands[..])
            && let Some(unit) = &sought.unit
            && let Expression::StringLiteral(text) = object.without_parentheses()
            && let Some(text) = text.value.as_str()
            && let Some(code) = is_unit_among(unit, text)
        {
            return Some(Ex::boolean(code));
        }
        if let ("includes", Type::String, [text, sought]) =
            (method.rust, self.type_of(object), &operands[..])
            && let Some(unit) = sought.unit.as_ref().filter(|it| !it.or_empty)
        {
            let around = self.text_place(text, &expressions);
            let code = format!("{}.includes_unit({})", around.place, unit.code);
            return Some(Ex::boolean(around.wrap(&code)));
        }
        let count = method.required.len() + method.optional.len();
        let arguments: Vec<String> = (0..count)
            .map(|index| {
                let Some(value) = operands.get(index + 1) else {
                    return "::std::option::Option::None".to_owned();
                };
                let code = match value.ty {
                    Type::String => value.looked_ref(),
                    Type::OptionalString => format!("&{}.or_undefined()", value.operand()),
                    _ => value.to_number(),
                };
                if index < method.required.len() {
                    code
                } else {
                    format!("::std::option::Option::Some({code})")
                }
            })
            .collect();
        let check = if method.throws { "?" } else { "" };
        let around = self.text_place(&operands[0], &expressions);
        let text = if is_optional {
            let name = match &it.callee {
                Expression::StaticMemberExpression(member) => member.property.name.as_str(),
                _ => return None,
            };
            format!("{}.reading({})?", around.place, quote(name))
        } else {
            around.place.clone()
        };
        // An index such as `1.9` isn't one.
        let is_index = operands
            .get(1)
            .is_some_and(|it| it.integer.is_some() && (it.is_counted() || it.whole().is_some()));
        if method.rust == "char_code_at" && is_index {
            let view = self.view(object).filter(|_| !is_optional);
            let text = view.map_or(text, |view| view.place);
            let index = operands[1].index();
            if analysis.is_code_inside(&self.module.scoping, it) {
                let code = around.wrap(&format!("{text}.known_code_at({index})"));
                return Some(Ex::integer(Integer::Unsigned(code)));
            }
            let code = format!("{text}.code_at({index})");
            return Some(returned(Type::Number, around.wrap(&code)));
        }
        if method.rust == "point_at" && is_index && !is_optional {
            let view = self.view(object).map_or(text, |view| view.place);
            let point = around.wrap(&format!("{view}.point({})", operands[1].index()));
            return Some(returned(Type::OptionalNumber, point));
        }
        if method.rust == "char_at" && is_index && !is_optional {
            let view = self.view(object).map_or(text, |view| view.place);
            let unit = around.wrap(&format!("{view}.unit({})", operands[1].index()));
            return Some(unit_as(Type::String, unit, true));
        }
        let code = format!("{text}.{}({}){check}", method.rust, arguments.join(", "));
        let is_cut = !is_optional
            && matches!(
                method.rust,
                "slice" | "between" | "trim" | "trim_start" | "trim_end"
            );
        let is_unchanged = is_cut && self.is_unchanged(object);
        let cut = is_cut.then(|| {
            // Not a String that is made where this is, as of a `js::Tag`.
            let is_lasting = is_unchanged && operands[0].kind != Kind::Owned;
            Box::new(Cut {
                text: if is_lasting {
                    operands[0].string_ref()
                } else {
                    operands[0].string_owned()
                },
                looked_at: operands[0].looked_ref(),
                is_lasting,
                method: method.rust,
                arguments: arguments.join(", "),
            })
        });
        Some(Ex {
            parts: cut.as_ref().filter(|_| is_unchanged).map(|it| {
                let (method, text) = (it.method, operands[0].string_ref());
                vec![format!("js::Part::{method}({text}, {})", it.arguments).into()]
            }),
            cut,
            ..returned(method.returns(&types), around.wrap(&code))
        })
    }
}

/// Whether a character, or `undefined` or an empty String, is in a short text of the program.
fn is_unit_among(unit: &Unit, text: &str) -> Option<String> {
    const MOST: usize = 64;
    let units: BTreeSet<u16> = text.encode_utf16().collect();
    // `undefined` is sought as a text.
    if units.is_empty() || units.len() > MOST || text.contains("undefined") {
        return None;
    }
    let units: Vec<String> = units.iter().map(u16::to_string).collect();
    let (code, mut found) = (&unit.code, units.join(" | "));
    found = format!("::std::option::Option::Some({found})");
    if unit.or_empty {
        found.push_str(" | ::std::option::Option::None");
    }
    Some(format!("::std::matches!({code}, {found})"))
}
