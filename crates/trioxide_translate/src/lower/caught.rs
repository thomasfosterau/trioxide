//! Properties of what a `catch` caught.
//!
//! TypeScript has no types for what is thrown. But the program shows which of its own classes it
//! throws, so where it reads `error.line` without looking at the class first, those with such a
//! field come first, whose structs have it. Anything else has its property found by name.

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, Expression, StaticMemberExpression},
};
use oxc_semantic::{SymbolFlags, SymbolId};

use super::{Ex, Lowerer, structs::numbers};
use crate::{analysis::Type, structs::StructId};

/// How many structs to look for at most.
const MOST: usize = 4;

impl<'a> Lowerer<'_, 'a> {
    /// `error.name` of what a `catch` caught, if instances of the program's classes could have
    /// that property. `value` is the code that finds any property.
    pub(super) fn caught_property(
        &self,
        it: &StaticMemberExpression<'a>,
        object: &Ex,
        value: &Ex,
    ) -> Option<Ex> {
        let Expression::Identifier(id) = &it.object else {
            return None;
        };
        if it.optional || object.ty != Type::Any || !self.is_caught(self.symbol(id)?) {
            return None;
        }
        let structs = &self.module.analysis.structs;
        let found: Vec<(String, String)> = (0..structs.all.len())
            .filter_map(|id| self.caught_field(structs.all[id].id(id), &it.property.name))
            .collect();
        if found.is_empty() || found.len() > MOST {
            return None;
        }
        let object = object.by_ref();
        let mut code = value.owned();
        for (name, arm) in found.iter().rev() {
            code = format!("match js::unboxed::<{name}>({object}) {{ {arm} _ => {code} }}");
        }
        Some(Ex::value(code))
    }

    /// The name of a struct whose instances are thrown, and the arm of a `match` that reads this
    /// public field of those that always have it. Only for fields without instances.
    fn caught_field(&self, id: StructId, name: &str) -> Option<(String, String)> {
        let structure = self.structure(id).0;
        structure.boxing.as_ref()?;
        // Copies are no objects that an `unboxed` one could be.
        let is_reachable = structure.module == self.place || structure.is_shared;
        if id.is_small() || !is_reachable {
            return None;
        }
        let index = structure.fields.iter().position(|it| it.name == name)?;
        let field = self.field_access(id, index);
        let is_plain = matches!(
            field.ty,
            Type::Any
                | Type::Number
                | Type::Boolean
                | Type::String
                | Type::OptionalNumber
                | Type::OptionalBoolean
                | Type::OptionalString
        );
        if !is_plain || field.late.is_some() {
            return None;
        }
        let classes = structure.classes.iter().enumerate();
        let classes = classes.filter(|(class, it)| {
            let has_message =
                structure.message() == Some(index) && structure.is_error_class(*class);
            let properties = it.properties.as_ref();
            has_message || properties.is_some_and(|it| it.contains(&index))
        });
        let classes: Vec<usize> = classes.map(|(class, _)| class).collect();
        if classes.is_empty() {
            return None;
        }
        let test = if structure.is_family() {
            format!("if matches!(it.class, {})", numbers(&classes))
        } else {
            String::new()
        };
        let value = field.get("it").owned();
        let arm = format!("::std::option::Option::Some(it) {test} => {value},");
        Some((self.type_name(id), arm))
    }

    /// Whether a variable holds what a `catch` caught, or a constant the same as such a variable.
    fn is_caught(&self, symbol: SymbolId) -> bool {
        let scoping = &self.module.scoping;
        let flags = scoping.symbol_flags(symbol);
        if flags.intersects(SymbolFlags::CatchVariable) {
            return true;
        }
        let declaration = scoping.symbol_declaration(symbol);
        flags.is_const_variable()
            && matches!(self.module.nodes.kind(declaration), AstKind::VariableDeclarator(it)
                if matches!(it.id, BindingPattern::BindingIdentifier(_))
                    && matches!(&it.init, Some(Expression::Identifier(from))
                        if self.symbol(from).is_some_and(|it| self.is_caught(it))))
    }
}
