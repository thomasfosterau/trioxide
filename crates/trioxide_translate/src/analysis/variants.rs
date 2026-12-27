//! Finds the objects that are Rust enums: those of one kind whose literals give them different
//! properties, such as `{ kind: 'num', value: 1 }` and `{ kind: 'op', op: '+' }`.
//!
//! The object is still one struct, so whatever refers to it stays the same. The fields that all
//! have are in the struct itself, and so is what something changes. The others are in the variants
//! of an enum. Reading one of those from an object of another variant gives `undefined`, as it
//! does in JavaScript, so nothing has to prove which variant an object is.

use std::rc::Rc;

use super::{Analysis, Type};
use crate::structs::{Place, Shape, Struct, Variant};

/// How many variants an enum has at most. More are rather optional properties.
const MOST: usize = 32;

/// Finds them, once it is known which fields are tags, and tells each literal its variant.
pub(super) fn find(analyses: &mut [Analysis]) {
    let Some(first) = analyses.first() else {
        return;
    };
    let mut all = Rc::clone(&first.structs.all);
    for structure in Rc::make_mut(&mut all) {
        let shapes = structure.shapes.clone();
        if structure.is_opened
            && let Some(first) = shapes.first()
        {
            structure.given.clone_from(&first.fields);
        }
        // Its few fields are no larger next to each other.
        if structure.is_small {
            continue;
        }
        let Some((variants, numbers, tag)) = variants(structure, &shapes) else {
            continue;
        };
        for variant in &variants {
            for &field in &variant.fields {
                structure.fields[field].place = Place::Variant;
            }
        }
        if let Some(tag) = tag {
            structure.fields[tag].place = Place::Discriminant;
        }
        structure.variants = variants;
        for (shape, number) in shapes.iter().zip(numbers) {
            let variants = &mut analyses[shape.module].structs.variants;
            variants.insert(shape.node, number);
        }
    }
    for analysis in analyses {
        analysis.structs.all = Rc::clone(&all);
    }
}

/// The variants, that of each literal, and the field that they stand for, if an enum is no larger
/// than all fields next to each other.
fn variants(
    structure: &Struct,
    shapes: &[Shape],
) -> Option<(Vec<Variant>, Vec<usize>, Option<usize>)> {
    let is_varied = |index: usize| {
        structure.fields[index].is_fixed && shapes.iter().any(|it| !it.fields.contains(&index))
    };
    let varied = (0..structure.fields.len()).filter(|index| is_varied(*index));
    let varied: Vec<usize> = varied.collect();
    let is_ordered = shapes.iter().all(|it| it.fields.is_sorted());
    let mut fields = 0..structure.fields.len();
    let has_all = fields.all(|index| shapes.iter().all(|it| it.fields.contains(&index)));
    // `console` shows which properties an object has, and `in` finds out. The order matters to
    // `console` and `JSON.stringify`.
    let is_exact = (structure.is_shown || structure.is_searched) && !has_all
        || (structure.is_shown || structure.is_written) && !is_ordered
        // Neither says anything about what other code gets.
        || structure.is_opened && shapes.windows(2).any(|it| it[0].fields != it[1].fields);
    if varied.is_empty() && !is_exact {
        return None;
    }
    let size = |fields: &[usize]| -> usize {
        let fields = fields.iter().map(|index| size(structure, *index));
        fields.sum()
    };
    let largest = |variants: &[Variant]| {
        let sizes = variants.iter().map(|it| size(&it.fields));
        sizes.max().unwrap_or_default()
    };
    // The one that makes for the smallest enum.
    let tag = (0..structure.fields.len())
        .filter(|index| {
            let field = &structure.fields[*index];
            let has_text = |it: &Shape| it.text(*index).is_some();
            field.is_fixed && field.is_tag && shapes.iter().all(has_text)
        })
        .map(|tag| (tag, group(shapes, &varied, Some(tag))))
        .filter(|(_, (variants, numbers))| {
            let mut all = shapes.iter().zip(numbers);
            let has_same =
                |(shape, number): (&Shape, &usize)| variants[*number].given == shape.fields;
            variants.len() <= MOST && (!is_exact || all.all(has_same))
        })
        .min_by_key(|(_, (variants, _))| (largest(variants), variants.len()));
    let apart = size(&varied);
    if let Some((tag, (variants, numbers))) = tag
        && (is_exact || largest(&variants) <= apart)
    {
        return Some((variants, numbers, Some(tag)));
    }
    let (variants, numbers) = group(shapes, &varied, None);
    // The enum has to say which variant it is.
    let is_small = is_exact || variants.len() <= MOST && largest(&variants) + 8 < apart;
    is_small.then_some((variants, numbers, None))
}

/// The variants with those of the fields in `varied` that literals give, and the number of that of
/// each literal. There is one for each text of `tag`, or else for each set of fields.
fn group(shapes: &[Shape], varied: &[usize], tag: Option<usize>) -> (Vec<Variant>, Vec<usize>) {
    let mut variants: Vec<Variant> = Vec::new();
    let mut numbers = Vec::new();
    for shape in shapes {
        let fields = varied.iter().copied();
        let fields: Vec<usize> = fields.filter(|it| shape.fields.contains(it)).collect();
        let given = shape.fields.clone();
        let text = tag.and_then(|tag| shape.text(tag)).map(str::to_owned);
        let is_same = |it: &Variant| match tag {
            Some(_) => it.tag == text,
            None => it.fields == fields && it.given == given,
        };
        let place = variants.iter().position(is_same);
        numbers.push(place.unwrap_or(variants.len()));
        if let Some(place) = place {
            let variant = &mut variants[place];
            for (all, more) in [(&mut variant.fields, fields), (&mut variant.given, given)] {
                if *all != more {
                    all.extend(more);
                    all.sort_unstable();
                    all.dedup();
                }
            }
        } else {
            variants.push(Variant {
                given,
                fields,
                tag: text,
            });
        }
    }
    (variants, numbers)
}

/// About how many bytes a field takes.
fn size(structure: &Struct, index: usize) -> usize {
    let field = &structure.fields[index];
    match field.ty {
        Type::Any | Type::Unknown | Type::Undefined => 16,
        Type::Boolean | Type::OptionalBoolean => 1,
        _ if field.is_tag => 4,
        _ => 8,
    }
}
