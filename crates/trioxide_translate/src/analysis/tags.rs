//! Finds the fields that tell the kinds of a union apart, such as `kind` in
//! `{ kind: 'circle', … } | { kind: 'square', … }`. What they hold is always one of a few literals,
//! so they can hold a small number instead of a String.

use std::rc::Rc;

use oxc_ast::ast::{Expression, LogicalOperator};
use oxc_semantic::Scoping;
use rustc_hash::FxHashSet;

use super::{Analysis, Parts, Type};
use crate::structs::{Assigned, Form, StructId};

type Tags = FxHashSet<(StructId, usize)>;

/// Marks the fields, and gives each analysis the texts.
pub(super) fn find(analyses: &mut [Analysis], parts: &[Parts<'_, '_>]) {
    let Some(first) = analyses.first() else {
        return;
    };
    let mut all = Rc::clone(&first.structs.all);
    let mut tags = Tags::default();
    for (id, structure) in all.iter().enumerate() {
        if !matches!(structure.form, Form::Class | Form::Object) {
            continue;
        }
        for (index, field) in structure.fields.iter().enumerate() {
            if matches!(field.ty, Type::String | Type::OptionalString) {
                tags.insert((StructId(id), index));
            }
        }
    }
    // A field that is copied from another is a tag only if that is.
    loop {
        let count = tags.len();
        for (analysis, parts) in analyses.iter().zip(parts) {
            for &(of, index, value) in &parts.field_values {
                if tags.contains(&(of, index))
                    && !analysis.is_tag(parts.collector.scoping, &tags, value)
                {
                    tags.remove(&(of, index));
                }
            }
        }
        if tags.len() == count {
            break;
        }
    }
    let mut texts = Vec::new();
    for parts in parts {
        for (of, index, value) in &parts.field_values {
            if tags.contains(&(*of, *index))
                && let Assigned::Value(it) = value
            {
                add_texts(it, &mut texts);
            }
        }
    }
    texts.sort_unstable();
    texts.dedup();
    if texts.is_empty() {
        return;
    }
    let texts = Rc::new(texts);
    let structs = Rc::make_mut(&mut all);
    for (of, index) in tags {
        structs[of.0].fields[index].is_tag = true;
    }
    for analysis in analyses {
        analysis.structs.all = Rc::clone(&all);
        analysis.structs.tags = Rc::clone(&texts);
    }
}

impl Analysis {
    fn is_tag(&self, scoping: &Scoping, tags: &Tags, value: Assigned<'_>) -> bool {
        match value {
            Assigned::Value(it) => self.is_tag_value(scoping, tags, it),
            Assigned::Property(object, name) => self.is_tag_field(tags, object, name),
            Assigned::Undefined => true,
            Assigned::Compound(_)
            | Assigned::Update(_)
            | Assigned::Known(_)
            | Assigned::Result(_) => false,
        }
    }

    fn is_tag_value(&self, scoping: &Scoping, tags: &Tags, it: &Expression<'_>) -> bool {
        match it.get_inner_expression() {
            Expression::StringLiteral(it) => it.value.as_str().is_some_and(str::is_ascii),
            Expression::ConditionalExpression(it) => {
                self.is_tag_value(scoping, tags, &it.consequent)
                    && self.is_tag_value(scoping, tags, &it.alternate)
            }
            Expression::LogicalExpression(it) => {
                it.operator != LogicalOperator::And
                    && self.is_tag_value(scoping, tags, &it.left)
                    && self.is_tag_value(scoping, tags, &it.right)
            }
            Expression::StaticMemberExpression(it) => {
                self.is_tag_field(tags, &it.object, &it.property.name)
            }
            Expression::Identifier(it) => {
                it.name == "undefined" && self.type_of_reference(scoping, it) == Type::Undefined
            }
            _ => false,
        }
    }

    fn is_tag_field(&self, tags: &Tags, object: &Expression<'_>, name: &str) -> bool {
        self.struct_field(object, name).is_some_and(|(object, _)| {
            let fields = &self.structs.all[object.of.0].fields;
            let index = fields.iter().position(|field| field.name == name);
            index.is_some_and(|index| tags.contains(&(object.of, index)))
        })
    }
}

/// Adds the literals that a value can be.
fn add_texts(it: &Expression<'_>, texts: &mut Vec<String>) {
    match it.get_inner_expression() {
        Expression::StringLiteral(it) => texts.extend(it.value.as_str().map(str::to_owned)),
        Expression::ConditionalExpression(it) => {
            add_texts(&it.consequent, texts);
            add_texts(&it.alternate, texts);
        }
        Expression::LogicalExpression(it) => {
            add_texts(&it.left, texts);
            add_texts(&it.right, texts);
        }
        _ => {}
    }
}
