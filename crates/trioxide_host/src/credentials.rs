//! Whom the program runs as, and what else only POSIX systems have.

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Throw, Value};

use crate::{
    access::{call, get},
    common::process,
    errors::{check_array, check_integer, check_object, check_string, invalid_type, invalid_value},
    optional,
};

/// What setting something returned: nothing, which argument is of nobody, or an error with its
/// code, its number and its description.
enum Done {
    Yes,
    Unknown(usize),
    Failed(&'static str, i32, String),
}

#[cfg(unix)]
mod system {
    use nix::{
        errno::Errno,
        unistd::{
            Gid, Group, Uid, User, getegid, geteuid, getgid, getgroups, getuid, initgroups,
            setegid, seteuid, setgid, setgroups, setuid,
        },
    };
    use trioxide_ecma::{self as js, Completion, Value};

    use super::Done;

    /// The user, the effective user, the group and the effective group.
    pub fn ids() -> [u32; 4] {
        [
            getuid().as_raw(),
            geteuid().as_raw(),
            getgid().as_raw(),
            getegid().as_raw(),
        ]
    }

    pub fn groups() -> Vec<u32> {
        let groups = getgroups().unwrap_or_default();
        groups.into_iter().map(Gid::as_raw).collect()
    }

    /// What someone is known by.
    enum Id {
        Number(u32),
        Name(String),
    }

    fn id(value: &Value) -> Completion<Id> {
        Ok(match value {
            Value::String(name) => Id::Name(name.to_string()),
            value => Id::Number(js::to_uint32(value)?),
        })
    }

    fn user(value: &Value) -> Completion<Option<Uid>> {
        Ok(match id(value)? {
            Id::Number(number) => Some(Uid::from_raw(number)),
            Id::Name(name) => User::from_name(&name).ok().flatten().map(|user| user.uid),
        })
    }

    fn group(value: &Value) -> Completion<Option<Gid>> {
        Ok(match id(value)? {
            Id::Number(number) => Some(Gid::from_raw(number)),
            Id::Name(name) => Group::from_name(&name)
                .ok()
                .flatten()
                .map(|group| group.gid),
        })
    }

    fn done(result: Result<(), Errno>) -> Done {
        match result {
            Ok(()) => Done::Yes,
            Err(error) => {
                let code = match error {
                    Errno::EPERM => "EPERM",
                    Errno::EAGAIN => "EAGAIN",
                    Errno::ENOMEM => "ENOMEM",
                    _ => "EINVAL",
                };
                // The standard library adds the number to the system's own words.
                let words = std::io::Error::from(error).to_string();
                let words = words.split(" (os error").next().unwrap_or_default();
                Done::Failed(code, error as i32, words.to_owned())
            }
        }
    }

    pub fn set_user(id: &Value, is_effective: bool) -> Completion<Done> {
        let Some(user) = user(id)? else {
            return Ok(Done::Unknown(0));
        };
        Ok(done(if is_effective {
            seteuid(user)
        } else {
            setuid(user)
        }))
    }

    pub fn set_group(id: &Value, is_effective: bool) -> Completion<Done> {
        let Some(group) = group(id)? else {
            return Ok(Done::Unknown(0));
        };
        Ok(done(if is_effective {
            setegid(group)
        } else {
            setgid(group)
        }))
    }

    pub fn set_groups(all: &[Value]) -> Completion<Done> {
        let mut groups = Vec::with_capacity(all.len());
        for (index, value) in all.iter().enumerate() {
            let Some(group) = group(value)? else {
                return Ok(Done::Unknown(index));
            };
            groups.push(group);
        }
        Ok(done(setgroups(&groups)))
    }

    /// The groups that a user is in, and another.
    pub fn initialise_groups(user: &Value, extra: &Value) -> Completion<Done> {
        let name = match id(user)? {
            Id::Name(name) => Some(name),
            Id::Number(number) => {
                let user = User::from_uid(Uid::from_raw(number)).ok().flatten();
                user.map(|user| user.name)
            }
        };
        let Some(name) = name.and_then(|name| std::ffi::CString::new(name).ok()) else {
            return Ok(Done::Unknown(0));
        };
        let Some(group) = group(extra)? else {
            return Ok(Done::Unknown(1));
        };
        Ok(done(initgroups(&name, group)))
    }

    /// Runs another program in the place of this one, which only returns if it can't.
    pub fn execute(path: &str, arguments: &[String], environment: &[(String, String)]) -> i32 {
        use std::os::unix::process::CommandExt;

        js::flush_output();
        let error = std::process::Command::new(path)
            .args(arguments)
            .env_clear()
            .envs(environment.iter().map(|(name, value)| (name, value)))
            .exec();
        error.raw_os_error().unwrap_or_default()
    }

    /// The code of the error of `execute`.
    pub fn code_of(number: i32) -> &'static str {
        match done(Err(Errno::from_raw(number))) {
            Done::Failed(code, ..) => code,
            _ => "",
        }
    }

    /// Sets the permissions that new files don't get, or leaves them if there is no mode, and
    /// returns what they were.
    pub fn mask(mode: Option<u32>) -> u32 {
        use rustix::{fs::Mode, process::umask};

        let own = if let Some(mode) = mode {
            umask(Mode::from_bits_truncate(mode))
        } else {
            let old = umask(Mode::empty());
            umask(old);
            old
        };
        own.bits()
    }
}

#[cfg(not(unix))]
mod system {
    use trioxide_ecma::{Completion, Value};

    use super::Done;

    pub const fn ids() -> [u32; 4] {
        [0; 4]
    }

    pub const fn groups() -> Vec<u32> {
        Vec::new()
    }

    pub const fn set_user(_: &Value, _: bool) -> Completion<Done> {
        Ok(Done::Yes)
    }

    pub const fn set_group(_: &Value, _: bool) -> Completion<Done> {
        Ok(Done::Yes)
    }

    pub const fn set_groups(_: &[Value]) -> Completion<Done> {
        Ok(Done::Yes)
    }

    pub const fn initialise_groups(_: &Value, _: &Value) -> Completion<Done> {
        Ok(Done::Yes)
    }

    pub const fn execute(_: &str, _: &[String], _: &[(String, String)]) -> i32 {
        0
    }

    pub const fn code_of(_: i32) -> &'static str {
        ""
    }

    pub fn mask(mode: Option<u32>) -> u32 {
        mode.unwrap_or_default()
    }
}

fn check_id(id: &Value, name: &str) -> Completion<()> {
    match id {
        Value::Number(_) => check_integer(id, name, 0.0, f64::from(u32::MAX)).map(|_| ()),
        Value::String(_) => Ok(()),
        _ => Err(invalid_type(name, "one of type number or string", id)),
    }
}

/// Throws what the system said, or that an argument is of nobody: the kinds and the arguments are
/// in `given`.
fn finish(done: Done, syscall: &str, given: &[(&str, &Value)]) -> Completion {
    match done {
        Done::Yes => Ok(Value::Undefined),
        Done::Unknown(index) => {
            let (kind, id) = given[index];
            let message = format!("{kind} identifier does not exist: {}", js::to_string(id)?);
            let code = "ERR_UNKNOWN_CREDENTIAL";
            Err(js::coded_error(ErrorKind::Error, code, &message))
        }
        Done::Failed(code, number, words) => {
            let error = js::error_object(ErrorKind::Error, &format!("{code}, {words}"));
            error.define_value("errno", number, Attributes::ALL);
            error.define_value("code", code, Attributes::ALL);
            error.define_value("syscall", syscall, Attributes::ALL);
            Err(Throw::new(error.into()))
        }
    }
}

type Set = fn(&Value, bool) -> Completion<Done>;

fn set(call: &Call<'_>, kind: &str, set: Set, is_effective: bool, syscall: &str) -> Completion {
    let id = call.borrowed(0);
    check_id(id, "id")?;
    finish(set(id, is_effective)?, syscall, &[(kind, id)])
}

#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn groups(_: &Call<'_>) -> Completion {
    let mut all = system::groups();
    let own = system::ids()[3];
    if !all.contains(&own) {
        all.push(own);
    }
    Ok(js::create_array_from_list(all.into_iter().map(Value::from)).into())
}

fn initialise_groups(call: &Call<'_>) -> Completion {
    let (user, extra) = (call.borrowed(0), call.borrowed(1));
    check_id(user, "user")?;
    check_id(extra, "extraGroup")?;
    let done = system::initialise_groups(user, extra)?;
    finish(done, "initgroups", &[("User", user), ("Group", extra)])
}

fn set_groups(call: &Call<'_>) -> Completion {
    check_array(call.borrowed(0), "groups")?;
    let all: Vec<_> = js::create_list_from_array_like(call.borrowed(0))?
        .into_iter()
        .collect();
    for (index, group) in all.iter().enumerate() {
        check_id(group, &format!("groups[{index}]"))?;
    }
    let given: Vec<_> = all.iter().map(|group| ("Group", group)).collect();
    finish(system::set_groups(&all)?, "setgroups", &given)
}

/// `umask(mask)`.
fn mask(call: &Call<'_>) -> Completion {
    let given = call.borrowed(0);
    let mode = match given {
        Value::Undefined => return Ok(system::mask(None).into()),
        Value::String(text) => {
            let text = text.to_string();
            if text.is_empty() || !text.bytes().all(|it| (b'0'..=b'7').contains(&it)) {
                let reason = "must be a 32-bit unsigned integer or an octal string";
                return Err(invalid_value("mask", given, reason));
            }
            let digits = text.bytes().map(|it| f64::from(it - b'0'));
            digits.fold(0.0, |all, digit| all * 8.0 + digit).into()
        }
        given => given.clone(),
    };
    check_integer(&mode, "mask", 0.0, f64::from(u32::MAX))?;
    Ok(system::mask(Some(js::to_uint32(&mode)? & 0o777)).into())
}

fn text_of(value: &Value) -> Option<String> {
    let Value::String(text) = value else {
        return None;
    };
    Some(text.to_string()).filter(|text| !text.contains('\0'))
}

/// `execve(path, arguments, environment)`: runs another program in the place of this one.
fn execute(call: &Call<'_>) -> Completion {
    let process = process()?;
    let message = "process.execve is an experimental feature and might change at any time";
    call!(&process, "emitWarning", message, "ExperimentalWarning");
    let path = check_string(call.borrowed(0), "execPath")?.to_string();
    let mut arguments = Vec::new();
    let given = call.borrowed(1);
    if !given.is_undefined() {
        check_array(given, "args")?;
        for (index, own) in js::create_list_from_array_like(given)?
            .into_iter()
            .enumerate()
        {
            let reason = "must be a string without null bytes";
            let text = text_of(&own);
            arguments
                .push(text.ok_or_else(|| invalid_value(&format!("args[{index}]"), &own, reason))?);
        }
    }
    let environment = match call.argument(2) {
        Value::Undefined => get!(&process, "env"),
        given => given,
    };
    check_object(&environment, "env")?;
    let mut variables = Vec::new();
    let names = js::create_list_from_array_like(&js::object_keys(&environment)?)?;
    for name in names {
        let value = js::get_element(&environment, &name)?;
        let Some(variable) = text_of(&name).zip(text_of(&value)) else {
            let reason = "must be an object with string keys and values without null bytes";
            return Err(invalid_value("env", &environment, reason));
        };
        variables.push(variable);
    }
    let failed = system::execute(&path, &arguments, &variables);
    // As Node, which ends as a crash here.
    let message = format!(
        "process.execve failed with error code {}\n",
        system::code_of(failed)
    );
    crate::common::write_to(&get!(&process, "stderr"), &message)?;
    call!(&process, "abort");
    Ok(Value::Undefined)
}

#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn add_to_process(call: &Call<'_>) -> Completion {
    let Value::Object(process) = call.borrowed(0) else {
        return Ok(Value::Undefined);
    };
    process.define_functions(&[("umask", 1, mask)]);
    if cfg!(windows) {
        return Ok(Value::Undefined);
    }
    process.define_functions(&[
        ("getuid", 0, |_| Ok(system::ids()[0].into())),
        ("geteuid", 0, |_| Ok(system::ids()[1].into())),
        ("getgid", 0, |_| Ok(system::ids()[2].into())),
        ("getegid", 0, |_| Ok(system::ids()[3].into())),
        ("getgroups", 0, groups),
        ("initgroups", 2, initialise_groups),
        ("setgroups", 1, set_groups),
        ("setegid", 1, |call| {
            set(call, "Group", system::set_group, true, "setegid")
        }),
        ("seteuid", 1, |call| {
            set(call, "User", system::set_user, true, "seteuid")
        }),
        ("setgid", 1, |call| {
            set(call, "Group", system::set_group, false, "setgid")
        }),
        ("setuid", 1, |call| {
            set(call, "User", system::set_user, false, "setuid")
        }),
        ("execve", 1, execute),
    ]);
    Ok(Value::Undefined)
}

/// The part of `process` with these.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        let add = js::native_method("", 1, add_to_process);
        optional::provide_part("process/credentials".into(), add);
        Object::new()
    });
    Ok(made.into())
}
