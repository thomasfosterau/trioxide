//! `console`, as Node implements it.

use std::{cell::RefCell, time::Instant};

use rustc_hash::FxHashMap;

use crate::{
    Attributes, Call, Completion, Object, PropertyKey, Value,
    builtins::Slots,
    error, get_v,
    host::{write_error, write_output},
    inspect::{Options, enumerable_keys, format, inspect_with, width},
    key,
    realm::Intrinsics,
    to_string,
};

thread_local! {
    static GROUP: RefCell<String> = const { RefCell::new(String::new()) };
    static COUNTS: RefCell<FxHashMap<String, u32>> = RefCell::default();
    static CLOCKS: RefCell<FxHashMap<String, Instant>> = RefCell::default();
}

/// A line of console output, indented by the open groups.
fn grouped(text: &str) -> String {
    GROUP.with_borrow(|indentation| {
        if indentation.is_empty() {
            format!("{text}\n")
        } else {
            let text = text.replace('\n', &format!("\n{indentation}"));
            format!("{indentation}{text}\n")
        }
    })
}

fn log(call: &Call<'_>) -> Completion {
    write_output(&grouped(&format(call.arguments)?));
    Ok(Value::Undefined)
}

fn log_error(call: &Call<'_>) -> Completion {
    write_error(grouped(&format(call.arguments)?).trim_end_matches('\n'));
    Ok(Value::Undefined)
}

fn label(call: &Call<'_>) -> Completion<String> {
    match call.argument(0) {
        Value::Undefined => Ok("default".into()),
        label => Ok(to_string(&label)?.to_string()),
    }
}

fn clock(call: &Call<'_>, stop: bool) -> Completion {
    let label = label(call)?;
    let started = CLOCKS.with_borrow_mut(|clocks| {
        if stop {
            clocks.remove(&label)
        } else {
            clocks.get(&label).copied()
        }
    });
    if let Some(started) = started {
        let milliseconds = started.elapsed().as_secs_f64() * 1000.0;
        write_output(&grouped(&format!("{label}: {milliseconds:.3}ms")));
    }
    Ok(Value::Undefined)
}

pub(crate) fn set_up(realm: &Intrinsics) {
    let console = Object::create(Some(realm.object_prototype.clone()));
    console.methods(&[
        ("log", 0, log),
        ("info", 0, log),
        ("debug", 0, log),
        ("error", 0, log_error),
        ("warn", 0, log_error),
        ("trace", 0, |call| {
            write_error(&grouped(&format!("Trace: {}", format(call.arguments)?)));
            Ok(Value::Undefined)
        }),
        ("dir", 0, |call| {
            let options = Options::from_object(&call.argument(1))?;
            write_output(&grouped(&inspect_with(&call.argument(0), options)));
            Ok(Value::Undefined)
        }),
        ("dirxml", 0, log),
        ("table", 1, table),
        ("assert", 0, |call| {
            if !crate::to_boolean(&call.argument(0)) {
                let rest = call.arguments.get(1..).unwrap_or(&[]);
                write_error(&if rest.is_empty() {
                    "Assertion failed".into()
                } else {
                    format!("Assertion failed: {}", format(rest)?)
                });
            }
            Ok(Value::Undefined)
        }),
        ("group", 0, |call| {
            if !call.arguments.is_empty() {
                log(call)?;
            }
            GROUP.with_borrow_mut(|indentation| indentation.push_str("  "));
            Ok(Value::Undefined)
        }),
        ("groupEnd", 0, |_| {
            GROUP.with_borrow_mut(|indentation| {
                indentation.truncate(indentation.len().saturating_sub(2));
            });
            Ok(Value::Undefined)
        }),
        ("count", 0, |call| {
            let label = label(call)?;
            let count = COUNTS.with_borrow_mut(|counts| {
                let count = counts.entry(label.clone()).or_default();
                *count += 1;
                *count
            });
            write_output(&grouped(&format!("{label}: {count}")));
            Ok(Value::Undefined)
        }),
        ("countReset", 0, |call| {
            let label = label(call)?;
            COUNTS.with_borrow_mut(|counts| counts.remove(&label));
            Ok(Value::Undefined)
        }),
        ("time", 0, |call| {
            let label = label(call)?;
            CLOCKS.with_borrow_mut(|clocks| clocks.insert(label, Instant::now()));
            Ok(Value::Undefined)
        }),
        ("timeEnd", 0, |call| clock(call, true)),
        ("timeLog", 0, |call| clock(call, false)),
    ]);
    let grouped = get_v(&(&console).into(), &key!("group")).expect("just defined");
    console.define("groupCollapsed", grouped, Attributes::HIDDEN);
    console.to_string_tag("console");
    realm.define_global("console", console.into());
}

/// A value in a cell of `console.table`.
fn cell(value: &Value) -> String {
    let is_large = matches!(value, Value::Object(object)
        if !object.is_callable()
            && !matches!(object.slots(), Slots::Array(_))
            && enumerable_keys(object, true).len() > 2);
    inspect_with(
        value,
        Options {
            depth: Some(if is_large { -1 } else { 0 }),
            break_length: usize::MAX,
            max_array_length: 3,
            ..Options::default()
        },
    )
}

fn table(call: &Call<'_>) -> Completion {
    let Value::Object(data) = call.argument(0) else {
        return log(call);
    };
    let filter = match call.argument(1) {
        Value::Undefined => None,
        filter @ Value::Object(_) => Some(
            crate::iterable_to_list(&filter, "")?
                .iter()
                .map(crate::to_property_key)
                .collect::<Completion<Vec<_>>>()?,
        ),
        _ => {
            return Err(error::type_error(
                "The \"properties\" argument must be an instance of Array",
            ));
        }
    };
    let cells = |values: &[Value]| values.iter().map(cell).collect::<Vec<_>>();
    let numbered = |length: usize| (0..length).map(|index| index.to_string()).collect();
    let by_iteration = "(iteration index)".to_owned();
    let columns: Vec<(String, Vec<String>)> = match data.slots() {
        Slots::Map(table) => {
            let (keys, values): (Vec<_>, Vec<_>) = table.entries().into_iter().unzip();
            vec![
                (by_iteration, numbered(keys.len())),
                ("Key".into(), cells(&keys)),
                ("Values".into(), cells(&values)),
            ]
        }
        Slots::Set(table) => {
            let values: Vec<_> = table
                .entries()
                .into_iter()
                .map(|(value, _)| value)
                .collect();
            vec![
                (by_iteration, numbered(values.len())),
                ("Values".into(), cells(&values)),
            ]
        }
        _ => {
            let rows = enumerable_keys(&data, true);
            let mut columns: Vec<(PropertyKey, Vec<String>)> = Vec::new();
            let mut primitives = Vec::new();
            for (row, index) in rows.iter().enumerate() {
                let item = data.get(index, &(&data).into())?;
                let Value::Object(object) = &item else {
                    primitives.resize(row, String::new());
                    primitives.push(cell(&item));
                    continue;
                };
                let keys = filter
                    .clone()
                    .unwrap_or_else(|| enumerable_keys(object, true));
                for key in keys {
                    let position = columns.iter().position(|(own, _)| *own == key);
                    let position = position.unwrap_or_else(|| {
                        columns.push((key.clone(), Vec::new()));
                        columns.len() - 1
                    });
                    let column = &mut columns[position].1;
                    column.resize(row, String::new());
                    column.push(if object.get_own_property(&key)?.is_some() {
                        cell(&object.get(&key, &item)?)
                    } else {
                        String::new()
                    });
                }
            }
            // The columns are the keys of an object, so integers go first.
            columns.sort_by_key(|(key, _)| match key {
                PropertyKey::Index(index) => (0, *index),
                _ => (1, 0),
            });
            let name = |key: &PropertyKey| key.to_js_string().to_string();
            let mut all = vec![("(index)".to_owned(), rows.iter().map(name).collect())];
            all.extend(
                columns
                    .iter()
                    .map(|(key, cells)| (name(key), cells.clone())),
            );
            if !primitives.is_empty() {
                all.push(("Values".into(), primitives));
            }
            all
        }
    };
    write_output(&grouped(&draw_table(&columns)));
    Ok(Value::Undefined)
}

fn draw_table(columns: &[(String, Vec<String>)]) -> String {
    let widths: Vec<_> = columns
        .iter()
        .map(|(name, cells)| {
            let cells = cells.iter().map(|cell| width(cell)).max().unwrap_or(0);
            cells.max(width(name)) + 2
        })
        .collect();
    let rule = |left: &str, middle: &str, right: &str| {
        let lines: Vec<_> = widths.iter().map(|width| "─".repeat(*width)).collect();
        format!("{left}{}{right}", lines.join(middle))
    };
    let row = |cells: Vec<&str>| {
        let cells: Vec<_> = cells
            .iter()
            .zip(&widths)
            .map(|(cell, own)| format!(" {cell}{}", " ".repeat(own - 1 - width(cell))))
            .collect();
        format!("│{}│", cells.join("│"))
    };
    let length = columns
        .iter()
        .map(|(_, cells)| cells.len())
        .max()
        .unwrap_or(0);
    let mut lines = vec![
        rule("┌", "┬", "┐"),
        row(columns.iter().map(|(name, _)| name.as_str()).collect()),
        rule("├", "┼", "┤"),
    ];
    lines.extend((0..length).map(|index| {
        row(columns
            .iter()
            .map(|(_, cells)| cells.get(index).map_or("", String::as_str))
            .collect())
    }));
    lines.push(rule("└", "┴", "┘"));
    lines.join("\n")
}
