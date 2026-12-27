//! Whether to write in colour, and how many colours a terminal has.

use trioxide_ecma::{self as js, Call, Completion, Object, Value};

use crate::{
    common::{get, is_function, object, process},
    errors,
};

const NONE: u32 = 1;
const SOME: u32 = 4;
const MANY: u32 = 8;
const ALL: u32 = 24;

/// The environment, `process.env` if none is given.
fn environment(given: &Value) -> Completion {
    if given.is_undefined() {
        return js::get_v_at(&process()?, js::site!("env"));
    }
    Ok(given.clone())
}

/// A variable of the environment as text.
fn variable(env: &Value, name: &str) -> Completion<Option<String>> {
    Ok(match get(env, name)? {
        Value::Undefined => None,
        value => Some(js::to_string(&value)?.to_string()),
    })
}

/// How many bits of colour the environment asks for, if it does.
fn forced_depth(env: &Value) -> Completion<Option<u32>> {
    Ok(
        variable(env, "FORCE_COLOR")?.map(|asked| match asked.as_str() {
            "" | "1" | "true" => SOME,
            "2" => MANY,
            "3" => ALL,
            _ => NONE,
        }),
    )
}

/// Whether to write to a stream in colour.
pub(crate) fn has_colors(stream: &Value) -> Completion<bool> {
    if let Some(forced) = forced_depth(&environment(&Value::Undefined)?)? {
        return Ok(forced > 2);
    }
    if stream.is_nullish() || !js::to_boolean(&get(stream, "isTTY")?) {
        return Ok(false);
    }
    let depth = get(stream, "getColorDepth")?;
    Ok(!is_function(&depth) || js::to_number(&js::call(&depth, stream, &[])?)? > 2.0)
}

/// `palette(isColored)`: the codes that messages use, which are empty where there is no colour.
#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn palette(call: &Call<'_>) -> Completion {
    let is_colored = js::to_boolean(call.borrowed(0));
    let code = |number: u32| -> Value {
        if is_colored {
            format!("\x1b[{number}m").into()
        } else {
            "".into()
        }
    };
    let codes = [
        ("blue", code(34)),
        ("gray", code(90)),
        ("green", code(32)),
        ("red", code(31)),
        ("white", code(39)),
    ];
    Ok(object(codes).into())
}

/// `internal/util/colors`.
pub fn colors(_: &Call<'_>) -> Completion {
    Ok(crate::exports!({
        let own = Object::new();
        own.define_functions(&[
            ("hasColors", 1, |call| {
                Ok(has_colors(call.borrowed(0))?.into())
            }),
            ("palette", 1, palette),
        ]);
        own
    })
    .into())
}

fn warn_of_ignored(env: &Value) -> Completion<()> {
    thread_local!(static HAS_WARNED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    let mut ignored = Vec::new();
    for name in ["NODE_DISABLE_COLORS", "NO_COLOR"] {
        if !get(env, name)?.is_undefined() {
            ignored.push(name);
        }
    }
    if ignored.is_empty() || HAS_WARNED.replace(true) {
        return Ok(());
    }
    let message = format!(
        "The '{}' env is ignored due to the 'FORCE_COLOR' env being set.",
        ignored.join("' and '")
    );
    js::Method::member(&process()?, js::site!("emitWarning"))?
        .call(&[message.into()], "process.emitWarning")?;
    Ok(())
}

fn service_depth(env: &Value) -> Completion<u32> {
    let services = [
        ("APPVEYOR", MANY),
        ("BUILDKITE", MANY),
        ("CIRCLECI", ALL),
        ("DRONE", MANY),
        ("GITEA_ACTIONS", ALL),
        ("GITHUB_ACTIONS", ALL),
        ("GITLAB_CI", MANY),
        ("TRAVIS", MANY),
    ];
    for (name, depth) in services {
        if has(env, name)? {
            return Ok(depth);
        }
    }
    let is_known = variable(env, "CI_NAME")?.is_some_and(|name| name == "codeship");
    Ok(if is_known { MANY } else { NONE })
}

fn has(env: &Value, name: &str) -> Completion<bool> {
    js::has_property(env, &Value::from(name))
}

fn program_depth(env: &Value) -> Completion<Option<u32>> {
    Ok(match variable(env, "TERM_PROGRAM")?.as_deref() {
        Some("iTerm.app") => {
            let version = variable(env, "TERM_PROGRAM_VERSION")?.unwrap_or_default();
            let is_old = version.starts_with(['0', '1', '2']) && version[1..].starts_with('.');
            Some(if version.is_empty() || is_old {
                MANY
            } else {
                ALL
            })
        }
        Some("HyperTerm" | "MacTerm") => Some(ALL),
        Some("Apple_Terminal") => Some(MANY),
        _ => None,
    })
}

/// What `TERM` says, in lower case.
fn terminal_depth(name: &str) -> Option<u32> {
    match name {
        "eterm" | "cons25" | "console" | "cygwin" | "dtterm" | "gnome" | "hurd" | "jfbterm"
        | "konsole" | "kterm" | "mlterm" | "putty" | "st" => return Some(SOME),
        "mosh" | "rxvt-unicode-24bit" | "terminator" | "xterm-kitty" => return Some(ALL),
        _ => {}
    }
    let is_like_ansi = ["ansi", "color", "linux", "direct"]
        .iter()
        .any(|part| name.contains(part))
        || ["rxvt", "screen", "xterm", "vt100", "vt220"]
            .iter()
            .any(|start| name.starts_with(start))
        || is_console(name);
    is_like_ansi.then_some(SOME)
}

/// `con`, a number, `x` and another number.
fn is_console(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("con") else {
        return false;
    };
    let rest = rest.trim_start_matches(|it: char| it.is_ascii_digit());
    let rows = rest.strip_prefix('x').unwrap_or_default();
    rows.starts_with(|it: char| it.is_ascii_digit())
}

/// Whether a version of `TeamCity` is at least 9.1.
fn is_colored_team_city(version: &str) -> bool {
    let Some((major, rest)) = version.split_once('.') else {
        return false;
    };
    if !major.bytes().all(|it| it.is_ascii_digit()) {
        return false;
    }
    let minor = rest.split_once('.').map_or("", |(minor, _)| minor);
    let is_number = !minor.is_empty() && minor.bytes().all(|it| it.is_ascii_digit());
    major.len() >= 2 || (major == "9" && is_number && minor.bytes().any(|it| it != b'0'))
}

fn color_depth(env: &Value) -> Completion<u32> {
    if let Some(forced) = forced_depth(env)? {
        if forced > NONE {
            warn_of_ignored(env)?;
        }
        return Ok(forced);
    }
    let terminal = variable(env, "TERM")?;
    let is_set = |name: &str| Ok(!get(env, name)?.is_undefined());
    if is_set("NODE_DISABLE_COLORS")? || is_set("NO_COLOR")? || terminal.as_deref() == Some("dumb")
    {
        return Ok(NONE);
    }
    // Every Windows that Rust's programs run on.
    if cfg!(windows) || js::to_boolean(&get(env, "TMUX")?) {
        return Ok(ALL);
    }
    if has(env, "TF_BUILD")? && has(env, "AGENT_NAME")? {
        return Ok(SOME);
    }
    if has(env, "CI")? {
        return service_depth(env);
    }
    if has(env, "TEAMCITY_VERSION")? {
        let version = variable(env, "TEAMCITY_VERSION")?.unwrap_or_default();
        return Ok(if is_colored_team_city(&version) {
            SOME
        } else {
            NONE
        });
    }
    if let Some(depth) = program_depth(env)? {
        return Ok(depth);
    }
    let color = variable(env, "COLORTERM")?;
    if matches!(color.as_deref(), Some("truecolor" | "24bit")) {
        return Ok(ALL);
    }
    if let Some(name) = terminal.filter(|it| !it.is_empty()) {
        if name.contains("truecolor") {
            return Ok(ALL);
        }
        if name.starts_with("xterm-256") {
            return Ok(MANY);
        }
        if let Some(depth) = terminal_depth(&name.to_lowercase()) {
            return Ok(depth);
        }
    }
    let is_colored = color.is_some_and(|it| !it.is_empty());
    Ok(if is_colored { SOME } else { NONE })
}

/// `hasColors(count, env)` of terminals.
fn has_so_many(call: &Call<'_>) -> Completion {
    let (count, env) = (call.borrowed(0), call.borrowed(1));
    let is_left_out = count.is_undefined() || count.as_object().is_some();
    let (count, env) = if env.is_undefined() && is_left_out {
        (16.0, count)
    } else {
        let most = errors::MAX_SAFE_INTEGER;
        (errors::check_integer(count, "count", 2.0, most)?, env)
    };
    let depth = color_depth(&environment(env)?)?;
    Ok((count <= f64::from(1_u32 << depth)).into())
}

/// `internal/util/color_depth`: what streams of terminals have.
pub fn color_depths(_: &Call<'_>) -> Completion {
    Ok(crate::exports!({
        let own = Object::new();
        own.define_functions(&[
            ("getColorDepth", 0, |call| {
                Ok(color_depth(&environment(call.borrowed(0))?)?.into())
            }),
            ("hasColors", 2, has_so_many),
        ]);
        own
    })
    .into())
}
