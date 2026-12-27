//! `SourceMap` of `node:module`, for source maps of version 3.

use std::cell::RefCell;

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Face, Header, Instance, Object, Value, ValueLink,
};

use crate::{
    access::get,
    common::{made_by, needs_new, object},
    errors::check_object,
    hidden::state,
    optional,
};

/// Where a position came from.
struct Origin {
    source: Value,
    line: f64,
    column: f64,
    name: Value,
}

struct Mapping {
    line: f64,
    column: f64,
    origin: Option<Origin>,
}

/// What a source map keeps.
#[derive(Default)]
struct Map {
    header: Header,
    face: Face,
    payload: ValueLink,
    line_lengths: ValueLink,
    mappings: RefCell<Vec<Mapping>>,
}

state!(
    Map,
    SOURCE_MAP,
    SOURCE_MAPS,
    [payload, line_lengths],
    |_this, _links| {}
);

fn map_of(value: &Value) -> Completion<Instance<Map>> {
    let key = js::site!(symbol SOURCE_MAP.with(Clone::clone));
    js::instance_behind::<Map>(&js::get_v_at(value, key)?)
        .ok_or_else(|| js::type_error("Illegal invocation"))
}

fn copy_of_list(list: &Value) -> Completion {
    let list = js::create_list_from_array_like(list)?;
    Ok(js::create_array_from_list(list).into())
}

/// A copy whose lists the program can't change in the original.
fn copy(payload: &Value) -> Completion {
    let own = Object::new();
    js::copy_data_properties(&own, payload, &[])?;
    for key in own.own_property_keys()? {
        let value = js::get_v(&own.clone().into(), &key)?;
        if js::is_array(&value)? {
            own.define_value(key, copy_of_list(&value)?, Attributes::ALL);
        }
    }
    Ok(own.into())
}

fn digit(digit: u8) -> i32 {
    match digit {
        b'A'..=b'Z' => i32::from(digit - b'A'),
        b'a'..=b'z' => i32::from(digit - b'a') + 26,
        b'0'..=b'9' => i32::from(digit - b'0') + 52,
        b'+' => 62,
        b'/' => 63,
        // As Node, which looks it up in a list that doesn't have it.
        _ => -1,
    }
}

/// The numbers of one mapping: five bits a digit, of which the sixth says that more follow.
fn numbers_of(segment: &str) -> Vec<i32> {
    let mut numbers = Vec::with_capacity(5);
    let (mut value, mut shift) = (0_i32, 0_u32);
    for own in segment.bytes() {
        let bits = digit(own);
        value = value.wrapping_add((bits & 31).wrapping_shl(shift));
        shift += 5;
        if bits & 32 != 0 {
            continue;
        }
        let size = (value.cast_unsigned() >> 1).cast_signed();
        // With the sign's bit set, as 0 may be negative too.
        numbers.push(if value & 1 == 0 {
            size
        } else {
            -size | i32::MIN
        });
        (value, shift) = (0, 0);
    }
    numbers
}

fn element(list: &Value, index: f64) -> Completion {
    if list.is_nullish() {
        return Ok(Value::Undefined);
    }
    js::get_element(list, index)
}

fn add_mappings(mappings: &mut Vec<Mapping>, map: &Value, start: (f64, f64)) -> Completion<()> {
    let [names, sources, all] = [
        get!(map, "names"),
        get!(map, "sources"),
        get!(map, "mappings"),
    ];
    let Value::String(all) = &all else {
        return Err(js::type_error("map.mappings.split is not a function"));
    };
    let all = all.to_string();
    let (mut line, mut column) = start;
    let mut origin = [0.0; 4];
    let last_line = all.matches(';').count();
    for (index, segments) in all.split(';').enumerate() {
        if index > 0 {
            line += 1.0;
            column = 0.0;
        }
        let last = segments.matches(',').count();
        for (at, segment) in segments.split(',').enumerate() {
            if segment.is_empty() {
                continue;
            }
            let mut numbers = numbers_of(segment);
            // Node reads on past the end, which it takes for zeros.
            if index == last_line && at == last && numbers.len() < 5 {
                numbers.resize(5, 0);
            }
            let Some((&first, rest)) = numbers.split_first() else {
                continue;
            };
            column += f64::from(first);
            for (own, change) in origin.iter_mut().zip(rest) {
                *own += f64::from(*change);
            }
            let from = if rest.is_empty() {
                None
            } else {
                let [source, line, column, name] = origin;
                Some(Origin {
                    source: element(&sources, source)?,
                    line,
                    column,
                    name: if rest.len() > 3 {
                        element(&names, name)?
                    } else {
                        Value::Undefined
                    },
                })
            };
            mappings.push(Mapping {
                line,
                column,
                origin: from,
            });
        }
    }
    Ok(())
}

/// `new SourceMap(payload, { lineLengths })`.
fn construct(call: &Call<'_>) -> Completion {
    needs_new(call, "SourceMap")?;
    let source_map = made_by(call, call.function)?;
    let line_lengths = match call.borrowed(1) {
        Value::Undefined => Value::Undefined,
        options => get!(options, "lineLengths"),
    };
    check_object(call.borrowed(0), "payload")?;
    let payload = copy(call.borrowed(0))?;
    let mut mappings = Vec::new();
    let sections = get!(&payload, "sections");
    if js::to_boolean(&sections) {
        for section in js::iterable_to_list(&sections, "sections")? {
            let offset = get!(&section, "offset");
            let line = js::to_number(&get!(&offset, "line"))?;
            let column = js::to_number(&get!(&offset, "column"))?;
            add_mappings(&mut mappings, &get!(&section, "map"), (line, column))?;
        }
    } else {
        add_mappings(&mut mappings, &payload, (0.0, 0.0))?;
    }
    mappings.sort_by(|a, b| {
        let order = a.line.total_cmp(&b.line);
        order.then(a.column.total_cmp(&b.column))
    });
    let state = Map {
        mappings: RefCell::new(mappings),
        ..Map::default()
    };
    let state = state.put_into(&source_map);
    state.link_value(|it| &it.payload, payload);
    if js::is_array(&line_lengths)? && js::to_number(&get!(&line_lengths, "length"))? > 0.0 {
        state.link_value(|it| &it.line_lengths, line_lengths);
    }
    Ok(source_map)
}

fn is_after(mapping: &Mapping, line: f64, column: f64) -> bool {
    line < mapping.line || (line.total_cmp(&mapping.line).is_eq() && column < mapping.column)
}

/// The place of the last mapping at or before a position, both counted from 0.
fn find(mappings: &[Mapping], line: f64, column: f64) -> Option<&Mapping> {
    let mut first = 0;
    let mut count = mappings.len();
    while count > 1 {
        let step = count >> 1;
        if is_after(&mappings[first + step], line, column) {
            count = step;
        } else {
            first += step;
            count -= step;
        }
    }
    let found = mappings.get(first)?;
    (first > 0 || !is_after(found, line, column)).then_some(found)
}

fn find_entry(call: &Call<'_>) -> Completion {
    let map = map_of(call.this)?;
    let line = js::to_number(call.borrowed(0))?;
    let column = js::to_number(call.borrowed(1))?;
    let mappings = map.mappings.borrow();
    let Some(found) = find(&mappings, line, column) else {
        return Ok(Object::new().into());
    };
    let origin = found.origin.as_ref();
    let or = |value: Option<Value>| value.unwrap_or_default();
    let entry = object([
        ("generatedLine", found.line.into()),
        ("generatedColumn", found.column.into()),
        ("originalSource", or(origin.map(|it| it.source.clone()))),
        ("originalLine", or(origin.map(|it| it.line.into()))),
        ("originalColumn", or(origin.map(|it| it.column.into()))),
        ("name", or(origin.map(|it| it.name.clone()))),
    ]);
    Ok(entry.into())
}

/// `findOrigin(line, column)`: where a position came from, both counted from 1.
fn find_origin(call: &Call<'_>) -> Completion {
    let map = map_of(call.this)?;
    let line = js::to_number(call.borrowed(0))?;
    let column = js::to_number(call.borrowed(1))?;
    let mappings = map.mappings.borrow();
    let found = find(&mappings, line - 1.0, column - 1.0);
    let Some((found, origin)) = found.and_then(|found| Some((found, found.origin.as_ref()?)))
    else {
        return Ok(Object::new().into());
    };
    if origin.source.is_undefined() {
        return Ok(Object::new().into());
    }
    let origin = object([
        ("name", origin.name.clone()),
        ("fileName", origin.source.clone()),
        ("lineNumber", (origin.line + line - found.line).into()),
        (
            "columnNumber",
            (origin.column + column - found.column).into(),
        ),
    ]);
    Ok(origin.into())
}

/// Adds the class to `node:module`.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        let (class, prototype) = js::native_class("SourceMap", 1, None, construct)?;
        prototype.define_accessor(
            "payload",
            |call| copy(&map_of(call.this)?.payload.get()),
            None,
            Attributes::CONFIGURABLE,
        );
        prototype.define_accessor(
            "lineLengths",
            |call| match map_of(call.this)?.line_lengths.get() {
                Value::Undefined => Ok(Value::Undefined),
                lengths => copy_of_list(&lengths),
            },
            None,
            Attributes::CONFIGURABLE,
        );
        prototype.define_methods(&[("findEntry", 2, find_entry), ("findOrigin", 2, find_origin)]);
        optional::provide_part("module/sourceMap".into(), class.into());
        Object::new()
    });
    Ok(made.into())
}

#[cfg(test)]
mod tests {
    use super::numbers_of;

    #[test]
    fn digits_hold_five_bits_each() {
        assert_eq!(numbers_of("AAAA"), [0, 0, 0, 0]);
        assert_eq!(numbers_of("CDgB"), [1, -1, 16]);
        assert_eq!(numbers_of("B"), [i32::MIN]);
    }
}
