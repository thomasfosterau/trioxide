//! The shortest way from one list to another (Myers' algorithm), for `util.diff` and the messages of
//! `node:assert`.

use trioxide_ecma::{self as js, Call, Completion, JsString, Value};

use crate::errors;

/// What a step does with its item: only the first list has it, only the second, or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Edit {
    Insert = 1,
    Delete = -1,
    Keep = 0,
}

/// How far each diagonal (`x - y`) reaches into the first list, for diagonals from `-middle` on.
struct Reach {
    ends: Vec<isize>,
    middle: isize,
}

impl Reach {
    fn at(&self, diagonal: isize) -> isize {
        let index = usize::try_from(self.middle + diagonal);
        index
            .ok()
            .and_then(|it| self.ends.get(it))
            .copied()
            .unwrap_or(0)
    }

    /// Whether the way to a diagonal after so many edits comes from the one above.
    fn comes_from_above(&self, diagonal: isize, edits: isize) -> bool {
        diagonal == -edits || (diagonal != edits && self.at(diagonal - 1) < self.at(diagonal + 1))
    }
}

/// The steps that make `actual` of `expected`, from the first to the last. Lines of an inspected
/// value may differ in a comma at the end.
pub(crate) fn shortest_edit(
    actual: &[JsString],
    expected: &[JsString],
    ignores_commas: bool,
) -> Vec<(Edit, JsString)> {
    let comma = u16::from(b',');
    let ends_with_comma =
        |text: &JsString| !text.is_empty() && text.code_unit_at(text.len() - 1) == Some(comma);
    let is_with_comma = |long: &JsString, short: &JsString| {
        long.len() == short.len() + 1 && ends_with_comma(long) && long.has_at(short, 0)
    };
    let are_equal = |a: &JsString, b: &JsString| {
        a == b || (ignores_commas && (is_with_comma(a, b) || is_with_comma(b, a)))
    };
    let (own, other) = (actual.len().cast_signed(), expected.len().cast_signed());
    let most = own + other;
    let mut history: Vec<Reach> = Vec::new();
    let mut reach = Reach {
        ends: vec![0; actual.len() * 2 + expected.len() * 2 + 3],
        middle: most + 1,
    };
    'search: for edits in 0..=most {
        let range = (most - edits).cast_unsigned()..(most + edits + 3).cast_unsigned();
        history.push(Reach {
            ends: reach.ends[range].to_vec(),
            middle: edits + 1,
        });
        for diagonal in (-edits..=edits).step_by(2) {
            let mut x = if reach.comes_from_above(diagonal, edits) {
                reach.at(diagonal + 1)
            } else {
                reach.at(diagonal - 1) + 1
            };
            while x < own
                && x - diagonal < other
                && are_equal(
                    &actual[x.cast_unsigned()],
                    &expected[(x - diagonal).cast_unsigned()],
                )
            {
                x += 1;
            }
            reach.ends[(most + 1 + diagonal).cast_unsigned()] = x;
            if x >= own && x - diagonal >= other {
                break 'search;
            }
        }
    }

    let mut steps = Vec::new();
    let (mut x, mut y) = (own, other);
    for (edits, reach) in history.iter().enumerate().rev() {
        let diagonal = x - y;
        let previous = if reach.comes_from_above(diagonal, edits.cast_signed()) {
            diagonal + 1
        } else {
            diagonal - 1
        };
        let previous_x = reach.at(previous);
        let previous_y = previous_x - previous;
        while x > previous_x && y > previous_y {
            (x, y) = (x - 1, y - 1);
            let item = &actual[x.cast_unsigned()];
            let shown = if ignores_commas && !ends_with_comma(item) {
                &expected[y.cast_unsigned()]
            } else {
                item
            };
            steps.push((Edit::Keep, shown.clone()));
        }
        if edits == 0 {
            break;
        }
        if x > previous_x {
            x -= 1;
            steps.push((Edit::Insert, actual[x.cast_unsigned()].clone()));
        } else {
            y -= 1;
            steps.push((Edit::Delete, expected[y.cast_unsigned()].clone()));
        }
    }
    steps.reverse();
    steps
}

/// The items of an argument of `diff`: strings, or the code units of one.
fn items(value: &Value, name: &str) -> Completion<Vec<JsString>> {
    if let Value::String(text) = value {
        return Ok(text
            .to_units()
            .into_iter()
            .map(JsString::from_unit)
            .collect());
    }
    if !js::is_array(value)? {
        return Err(errors::invalid_type(name, "of type string", value));
    }
    let list = js::create_list_from_array_like(value)?;
    let text = |(index, item)| errors::check_string(item, &format!("{name}[{index}]")).cloned();
    list.iter().enumerate().map(text).collect()
}

/// `util.diff(actual, expected)`.
pub(super) fn diff(call: &Call<'_>) -> Completion {
    let (actual, expected) = (call.borrowed(0), call.borrowed(1));
    if js::is_strictly_equal(actual, expected) {
        return Ok(js::create_array_from_list([]).into());
    }
    let steps = shortest_edit(
        &items(actual, "actual")?,
        &items(expected, "expected")?,
        false,
    );
    let steps = steps
        .into_iter()
        .map(|(edit, item)| js::create_array_from_list([(edit as i32).into(), item.into()]).into());
    Ok(js::create_array_from_list(steps).into())
}
