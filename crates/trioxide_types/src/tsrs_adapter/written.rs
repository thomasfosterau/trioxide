//! What an assignment of a property whose name is calculated can reach, in TypeScript's types.

use tsrs_ast::{self as ast, Node};
use tsrs_checker::{LiteralValue, MappedType, ObjectFlags, Type as TsType, TypeFlags};
use tsrs_compiler::Checker;
use tsrs_core::P;

use crate::{Sorts, Written, is_primitive_property};

/// How many type parameters are followed to what they extend.
const MAX_DEPTH: usize = 4;

/// What `member`, an `object[key]`, can stand for.
pub fn written(checker: &mut Checker, member: P<Node>) -> Option<Written> {
    if !ast::is_element_access_expression(member) {
        return None;
    }
    let object = member.expression()?;
    let key = member.as_element_access_expression().argument_expression();
    let key = checker.get_type_at_location(key);
    let key = extended(checker, key, MAX_DEPTH);
    let keys = members(key);
    if keys
        .iter()
        .all(|it| it.flags().intersects(TypeFlags::NumberLike))
    {
        return Some(Written::Numbered);
    }
    let names: Option<Vec<String>> = keys
        .iter()
        .map(|it| {
            if !it.flags().intersects(TypeFlags::StringLiteral) {
                return None;
            }
            match it.as_literal_type().value()? {
                LiteralValue::String(name) => Some(name.to_owned()),
                _ => None,
            }
        })
        .collect();
    if let Some(names) = names {
        return Some(Written::Named(names));
    }
    let object = checker.get_type_at_location(object);
    let mut sorts = Sorts::NONE;
    for value in values(checker, object, MAX_DEPTH)? {
        sorts = sorts.join(sorts_of(checker, value, MAX_DEPTH)?);
    }
    (sorts != Sorts::NONE).then_some(Written::Dictionary(sorts))
}

/// The properties that `member`, an `object[key]`, can be, if its object is declared to have them
/// and no others that only the running program knows.
pub fn chosen(checker: &mut Checker, member: P<Node>) -> Option<Vec<String>> {
    let Written::Named(names) = written(checker, member)? else {
        return None;
    };
    let object = checker.get_type_at_location(member.expression()?);
    let object = extended(checker, object, MAX_DEPTH);
    let [object] = members(object)[..] else {
        return None;
    };
    if !object.flags().intersects(TypeFlags::Object)
        || checker.is_array_like_type_exported(object)
        || !checker.get_index_infos_of_type_exported(object).is_empty()
    {
        return None;
    }
    let properties = checker.get_properties_of_type_exported(object);
    let has = |name: &String| properties.iter().any(|it| it.name() == name);
    names.iter().all(has).then_some(names)
}

/// The types that a union is made of, without `null` and `undefined`.
fn members(ty: P<TsType>) -> Vec<P<TsType>> {
    let all = if ty.flags().intersects(TypeFlags::Union) {
        ty.types().to_vec()
    } else {
        vec![ty]
    };
    let nullish = TypeFlags::Null | TypeFlags::Undefined;
    let others = all.into_iter().filter(|it| !it.flags().intersects(nullish));
    others.collect()
}

/// What a type parameter, or what is made of one, extends.
fn extended(checker: &mut Checker, ty: P<TsType>, depth: usize) -> P<TsType> {
    if depth == 0 || !ty.flags().intersects(TypeFlags::Instantiable) {
        return ty;
    }
    match checker.get_base_constraint_of_type_exported(ty) {
        Some(constraint) if constraint != ty => extended(checker, constraint, depth - 1),
        _ => ty,
    }
}

/// The types that the properties of a dictionary have. `None` if a type has a property with a name
/// of its own, or has none at all.
fn values(checker: &mut Checker, ty: P<TsType>, depth: usize) -> Option<Vec<P<TsType>>> {
    let depth = depth.checked_sub(1)?;
    let mut found = Vec::new();
    for it in members(ty) {
        if it.flags().intersects(TypeFlags::Instantiable) {
            let constraint = extended(checker, it, 1);
            if constraint == it {
                return None;
            }
            found.extend(values(checker, constraint, depth)?);
            continue;
        }
        if !it.flags().intersects(TypeFlags::Object)
            || checker.is_array_like_type_exported(it)
            || !checker.get_properties_of_type_exported(it).is_empty()
            || checker.type_has_call_or_construct_signatures_exported(it)
        {
            return None;
        }
        if it.object_flags().intersects(ObjectFlags::Mapped) {
            MappedType::resolve_components(checker, it);
            found.push(it.as_mapped_type().template_type()?);
        } else {
            let infos = checker.get_index_infos_of_type_exported(it);
            if infos.is_empty() {
                return None;
            }
            found.extend(infos.iter().map(|it| it.value_type()));
        }
    }
    Some(found)
}

/// The sorts of values of a type. `None` if it can be anything.
fn sorts_of(checker: &mut Checker, ty: P<TsType>, depth: usize) -> Option<Sorts> {
    let mut found = Sorts::NONE;
    for member in members(ty) {
        found = found.join(sort(checker, member, depth)?);
    }
    Some(found)
}

fn sort(checker: &mut Checker, ty: P<TsType>, depth: usize) -> Option<Sorts> {
    let flags = ty.flags();
    let primitives = [
        (TypeFlags::StringLike, Sorts::STRINGS),
        (TypeFlags::NumberLike, Sorts::NUMBERS),
        (TypeFlags::BooleanLike, Sorts::BOOLEANS),
        (TypeFlags::BigIntLike, Sorts::BIGINTS),
    ];
    // A member of an enum is of one of these too.
    let mut found = primitives.iter().filter(|(it, _)| flags.intersects(*it));
    if let Some((_, sort)) = found.next() {
        return Some(*sort);
    }
    if flags.intersects(TypeFlags::Instantiable) {
        let constraint = extended(checker, ty, 1);
        return (constraint != ty && depth > 0)
            .then(|| sorts_of(checker, constraint, depth - 1))
            .flatten();
    }
    if flags.intersects(TypeFlags::Intersection) {
        // A `string & { brand: … }` is a String.
        let depth = depth.checked_sub(1)?;
        let parts = ty.types().to_vec().into_iter();
        let parts: Vec<Sorts> = parts.filter_map(|it| sort(checker, it, depth)).collect();
        let primitive = parts.iter().find(|it| **it != Sorts::OBJECTS);
        return primitive.or(parts.first()).copied();
    }
    if flags.intersects(TypeFlags::NonPrimitive) {
        return Some(Sorts::OBJECTS);
    }
    let is_object = flags.intersects(TypeFlags::Object)
        && (checker.is_array_like_type_exported(ty)
            || checker.type_has_call_or_construct_signatures_exported(ty)
            || !checker.get_index_infos_of_type_exported(ty).is_empty()
            // A String can go to `{ length: number }`.
            || checker
                .get_properties_of_type_exported(ty)
                .iter()
                .any(|it| !is_primitive_property(it.name())));
    is_object.then_some(Sorts::OBJECTS)
}
