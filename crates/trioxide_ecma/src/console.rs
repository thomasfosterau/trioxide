//! `console`, as Node implements it.

use std::{cell::RefCell, io::IsTerminal, sync::OnceLock};

use rustc_hash::FxHashMap;

use crate::{
    Attributes, Call, Completion, Object, PropertyKey, Value,
    builtins::Slots,
    clock::Instant,
    error, get_v_at,
    host::write_standard,
    inspect::{Options, enumerable_keys, format_with, inspect_with, string_width},
    realm::Intrinsics,
    site, to_string,
};

thread_local! {
    static GROUP: RefCell<String> = const { RefCell::new(String::new()) };
    static COUNTS: RefCell<FxHashMap<String, u32>> = RefCell::default();
    static CLOCKS: RefCell<FxHashMap<String, Instant>> = RefCell::default();
    /// The streams to write to, each with the method that it had for that.
    static STREAMS: RefCell<Option<[(Object, Value); 2]>> = const { RefCell::new(None) };
}

/// Makes `console` write to `process.stdout` and `process.stderr` as streams.
pub fn set_console_streams(stdout: &Value, stderr: &Value) -> Completion<()> {
    let of = |stream: &Value| {
        let write = get_v_at(stream, site!("write"))?;
        Ok(stream.as_object().cloned().map(|stream| (stream, write)))
    };
    let streams = of(stdout)?.zip(of(stderr)?);
    STREAMS.set(streams.map(|(stdout, stderr)| [stdout, stderr]));
    Ok(())
}

/// Writes a line of the console's. Programs that replace the method of a stream get it instead.
fn put(is_error: bool, text: &str) {
    let text = grouped(text);
    let own = STREAMS.with_borrow(|own| own.as_ref().map(|all| all[usize::from(is_error)].clone()));
    if let Some((stream, original)) = own {
        let stream = Value::from(&stream);
        let write = get_v_at(&stream, site!("write")).unwrap_or_default();
        if !crate::is_strictly_equal(&write, &original) {
            // As in Node, an error there is not the concern of who logs.
            let _ = crate::call(&write, &stream, &[text.into()]);
            return;
        }
    }
    write_standard(is_error, text.as_bytes());
}

/// What Node warns of through `process`.
fn warn(message: &str) {
    write_standard(
        true,
        format!("(node:{}) Warning: {message}\n", crate::host::process_id()).as_bytes(),
    );
}

/// A time as `console.timeEnd` shows it.
pub fn format_duration(milliseconds: f64) -> String {
    let seconds = milliseconds / 1000.0;
    if seconds < 1.0 {
        let shown = format!("{milliseconds:.3}");
        return format!("{}ms", shown.trim_end_matches('0').trim_end_matches('.'));
    }
    if seconds < 60.0 {
        return format!("{seconds:.3}s");
    }
    let (hours, minutes) = (
        (seconds / 3600.0).floor(),
        (seconds % 3600.0 / 60.0).floor(),
    );
    let rest = format!("{:06.3}", seconds % 60.0);
    if hours > 0.0 {
        format!("{hours}:{minutes:02}:{rest} (h:mm:ss.mmm)")
    } else {
        format!("{minutes}:{rest} (m:ss.mmm)")
    }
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

/// How values are shown, which is in colour in a terminal.
fn options(is_error: bool) -> Options {
    let mut options = Options::default();
    options.colors |= has_colors(is_error);
    options
}

fn format(is_error: bool, arguments: &[Value]) -> Completion<String> {
    match arguments {
        // The options have no say in this.
        [Value::String(text)] => Ok(text.to_string()),
        _ => format_with(&options(is_error), arguments),
    }
}

/// Whether a standard stream shows colours, by what the environment says, as in Node.
fn has_colors(is_error: bool) -> bool {
    static KNOWN: OnceLock<[bool; 2]> = OnceLock::new();
    KNOWN.get_or_init(|| {
        let forced = std::env::var("FORCE_COLOR").ok();
        [
            std::io::stdout().is_terminal(),
            std::io::stderr().is_terminal(),
        ]
        .map(|is_terminal| match forced.as_deref() {
            Some(forced) => matches!(forced, "" | "1" | "true" | "2" | "3"),
            None => is_terminal && has_colored_terminal(),
        })
    })[usize::from(is_error)]
}

/// Whether the environment tells of a terminal with colours. `getColorDepth` in `node:tty` says how
/// many it has.
fn has_colored_terminal() -> bool {
    const SERVICES: [&str; 8] = [
        "APPVEYOR",
        "BUILDKITE",
        "CIRCLECI",
        "DRONE",
        "GITEA_ACTIONS",
        "GITHUB_ACTIONS",
        "GITLAB_CI",
        "TRAVIS",
    ];
    const TERMINALS: [&str; 17] = [
        "cons25",
        "console",
        "cygwin",
        "dtterm",
        "eterm",
        "gnome",
        "hurd",
        "jfbterm",
        "konsole",
        "kterm",
        "mlterm",
        "mosh",
        "putty",
        "rxvt-unicode-24bit",
        "st",
        "terminator",
        "xterm-kitty",
    ];
    let has = |name: &str| std::env::var_os(name).is_some();
    let get = |name: &str| std::env::var(name).unwrap_or_default();
    let terminal = get("TERM").to_lowercase();
    if has("NODE_DISABLE_COLORS") || has("NO_COLOR") || terminal == "dumb" {
        return false;
    }
    if cfg!(windows) || !get("TMUX").is_empty() || (has("TF_BUILD") && has("AGENT_NAME")) {
        return true;
    }
    if has("CI") {
        return SERVICES.iter().any(|name| has(name)) || get("CI_NAME") == "codeship";
    }
    if has("TEAMCITY_VERSION") {
        let version = get("TEAMCITY_VERSION");
        let mut parts = version.split('.');
        let major = parts.next().and_then(|own| own.parse::<u32>().ok());
        let minor = parts.next().and_then(|own| own.parse::<u32>().ok());
        return major.is_some_and(|major| major > 9 || (major == 9 && minor > Some(0)));
    }
    let program = get("TERM_PROGRAM");
    matches!(
        &*program,
        "iTerm.app" | "HyperTerm" | "MacTerm" | "Apple_Terminal"
    ) || !get("COLORTERM").is_empty()
        || TERMINALS.contains(&&*terminal)
        || ["ansi", "color", "linux", "direct"]
            .iter()
            .any(|part| terminal.contains(part))
        || ["rxvt", "screen", "xterm", "vt100", "vt220"]
            .iter()
            .any(|start| terminal.starts_with(start))
}

fn log(call: &Call<'_>) -> Completion {
    put(false, &format(false, call.arguments)?);
    Ok(Value::Undefined)
}

fn log_error(call: &Call<'_>) -> Completion {
    put(true, &format(true, call.arguments)?);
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
    let Some(started) = started else {
        let method = if stop { "timeEnd" } else { "timeLog" };
        warn(&format!("No such label '{label}' for console.{method}()"));
        return Ok(Value::Undefined);
    };
    let mut text = format!(
        "{label}: {}",
        format_duration(started.elapsed().as_secs_f64() * 1000.0)
    );
    if let Some(rest @ [_, ..]) = call.arguments.get(1..)
        && !stop
    {
        text.push(' ');
        text.push_str(&format(false, rest)?);
    }
    put(false, &text);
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
            put(true, &format!("Trace: {}", format(true, call.arguments)?));
            Ok(Value::Undefined)
        }),
        ("dir", 0, |call| {
            let options = options(false).with_object(call.borrowed(1))?;
            put(false, &inspect_with(call.borrowed(0), options));
            Ok(Value::Undefined)
        }),
        ("dirxml", 0, log),
        ("table", 1, table),
        ("assert", 0, |call| {
            if !crate::to_boolean(call.borrowed(0)) {
                let rest = call.arguments.get(1..).unwrap_or(&[]);
                let separator = match rest {
                    [] => "",
                    [Value::String(_), ..] => ": ",
                    _ => " ",
                };
                put(
                    true,
                    &format!("Assertion failed{separator}{}", format(true, rest)?),
                );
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
            put(false, &format!("{label}: {count}"));
            Ok(Value::Undefined)
        }),
        ("countReset", 0, |call| {
            let label = label(call)?;
            if COUNTS
                .with_borrow_mut(|counts| counts.remove(&label))
                .is_none()
            {
                warn(&format!("Count for '{label}' does not exist"));
            }
            Ok(Value::Undefined)
        }),
        ("time", 0, |call| {
            let label = label(call)?;
            let is_running = CLOCKS.with_borrow(|clocks| clocks.contains_key(&label));
            if is_running {
                warn(&format!(
                    "Label '{label}' already exists for console.time()"
                ));
            } else {
                CLOCKS.with_borrow_mut(|clocks| clocks.insert(label, Instant::now()));
            }
            Ok(Value::Undefined)
        }),
        ("clear", 0, |_| {
            if std::io::stdout().is_terminal()
                && std::env::var("TERM").is_ok_and(|own| own != "dumb")
            {
                write_standard(false, b"\x1b[1;1H\x1b[0J");
            }
            Ok(Value::Undefined)
        }),
        ("timeEnd", 0, |call| clock(call, true)),
        ("timeLog", 0, |call| clock(call, false)),
    ]);
    let grouped = get_v_at(&(&console).into(), site!("group")).expect("just defined");
    console.define("groupCollapsed", grouped, Attributes::HIDDEN);
    console.to_string_tag("console");
    realm.define_global("console", console.into());
}

/// A value in a cell of `console.table`.
fn cell(value: &Value, options: &Options) -> String {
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
            ..options.clone()
        },
    )
}

fn table(call: &Call<'_>) -> Completion {
    match call.argument(0) {
        data @ Value::Object(_) => {
            put(
                false,
                &table_text(&data, &call.argument(1), &options(false))?,
            );
            Ok(Value::Undefined)
        }
        _ => log(call),
    }
}

/// What `console.table` shows of an object, with only these columns if there are any.
pub fn format_table(data: &Value, columns: &Value, options: &Value) -> Completion<String> {
    table_text(data, columns, &Options::from_object(options)?)
}

fn table_text(data: &Value, columns: &Value, options: &Options) -> Completion<String> {
    let Value::Object(data) = data else {
        return Ok(String::new());
    };
    let cell = |value: &Value| cell(value, options);
    let filter = match columns {
        Value::Undefined => None,
        filter @ Value::Object(_) => Some(
            crate::iterable_to_list(filter, "")?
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
            let rows = enumerable_keys(data, true);
            let mut columns: Vec<(PropertyKey, Vec<String>)> = Vec::new();
            let mut primitives = Vec::new();
            for (row, index) in rows.iter().enumerate() {
                let item = data.get(index, &data.into())?;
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
    Ok(draw_table(&columns))
}

fn draw_table(columns: &[(String, Vec<String>)]) -> String {
    let widths: Vec<_> = columns
        .iter()
        .map(|(name, cells)| {
            let cells = cells
                .iter()
                .map(|cell| string_width(cell))
                .max()
                .unwrap_or(0);
            cells.max(string_width(name)) + 2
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
            .map(|(cell, own)| format!(" {cell}{}", " ".repeat(own - 1 - string_width(cell))))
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
