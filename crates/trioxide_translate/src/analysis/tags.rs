//! Finds what only ever holds texts that are literals in the program, or `undefined`, as the
//! values of `'asc' | 'desc'` or of `kind` in `{ kind: 'circle', … } | { kind: 'square', … }` do.
//! Those can hold a small number instead of a String.
//!
//! What flows where is known from the structs. This picks what the translation can store as a
//! number, which nothing else depends on: a String is there again wherever something needs one.

use std::rc::Rc;

use rustc_hash::FxHashSet;

use super::{Analysis, Type, tag_type};
use crate::structs::{Form, parameter_field};

fn is_string(ty: Type) -> bool {
    matches!(ty, Type::String | Type::OptionalString)
}

/// Marks the fields, variables and functions, and gives each analysis the texts.
pub(super) fn find(analyses: &mut [Analysis]) {
    let Some(first) = analyses.first() else {
        return;
    };
    let mut has_tags = false;
    let mut all = Rc::clone(&first.structs.all);
    for structure in Rc::make_mut(&mut all) {
        let is_field = matches!(structure.form, Form::Class | Form::Object | Form::Tuple);
        let is_item = matches!(
            structure.form,
            Form::List | Form::Map | Form::Set | Form::Record
        );
        let is_function = structure.form == Form::Function;
        for (index, field) in structure.fields.iter_mut().enumerate() {
            let is_parameter = is_function && index >= parameter_field(0);
            field.is_tag &= (is_field || is_item || is_parameter) && is_string(field.ty);
            has_tags |= field.is_tag;
            if field.is_tag && (is_item || is_parameter) {
                field.ty = tag_type(field.ty);
            }
        }
    }
    let mut texts = FxHashSet::default();
    for analysis in &mut *analyses {
        let found = std::mem::take(&mut analysis.structs.texts);
        for symbol in &found.variables {
            if let Some(variable) = analysis.variables.get_mut(symbol) {
                variable.is_tag = is_string(variable.ty) && !variable.is_checked;
                has_tags |= variable.is_tag;
            }
        }
        for function in &found.results {
            if let Some(function) = analysis.direct.get_mut(function) {
                function.is_tag = is_string(function.returns)
                    && !function.is_callback()
                    && !function.is_value()
                    && !function.is_async();
                has_tags |= function.is_tag;
            }
        }
        texts.extend(found.literals);
    }
    let mut texts: Vec<String> = texts.into_iter().filter(|_| has_tags).collect();
    texts.sort_unstable();
    let texts = Rc::new(texts);
    for analysis in analyses {
        analysis.structs.all = Rc::clone(&all);
        analysis.structs.tags = Rc::clone(&texts);
    }
}
