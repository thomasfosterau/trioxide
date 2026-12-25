//! `native:credentials`: the user and the groups the program runs as.
//!
//! What sets them takes numbers or names, and returns `undefined`, the index of the argument that
//! names nobody (from 1), or an array with the code of the system's error, its number and its description.

use trioxide_ecma::{Call, Completion};

#[cfg(unix)]
mod system {
    use nix::{
        errno::Errno,
        unistd::{
            Gid, Group, Uid, User, getegid, geteuid, getgid, getgroups, getuid, initgroups,
            setegid, seteuid, setgid, setgroups, setuid,
        },
    };
    use trioxide_ecma::{self as js, Call, Completion, Value};

    fn list(values: impl IntoIterator<Item = Value>) -> Value {
        js::create_array_from_list(values).into()
    }

    /// `ids()`: the user, the effective user, the group and the effective group.
    pub fn ids() -> Value {
        let ids = [
            getuid().as_raw(),
            geteuid().as_raw(),
            getgid().as_raw(),
            getegid().as_raw(),
        ];
        list(ids.map(Value::from))
    }

    pub fn groups() -> Value {
        let groups = getgroups().unwrap_or_default();
        list(groups.into_iter().map(|group| group.as_raw().into()))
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

    fn done(result: Result<(), Errno>) -> Value {
        match result {
            Ok(()) => Value::Undefined,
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
                list([code.into(), (error as i32).into(), words.into()])
            }
        }
    }

    pub fn set_user(call: &Call<'_>) -> Completion {
        let Some(user) = user(&call.argument(0))? else {
            return Ok(1.into());
        };
        let is_effective = js::to_boolean(&call.argument(1));
        Ok(done(if is_effective {
            seteuid(user)
        } else {
            setuid(user)
        }))
    }

    pub fn set_group(call: &Call<'_>) -> Completion {
        let Some(group) = group(&call.argument(0))? else {
            return Ok(1.into());
        };
        let is_effective = js::to_boolean(&call.argument(1));
        Ok(done(if is_effective {
            setegid(group)
        } else {
            setgid(group)
        }))
    }

    pub fn set_groups(call: &Call<'_>) -> Completion {
        let mut groups = Vec::with_capacity(call.arguments.len());
        for (index, value) in (1_u32..).zip(call.arguments) {
            let Some(group) = group(value)? else {
                return Ok(index.into());
            };
            groups.push(group);
        }
        Ok(done(setgroups(&groups)))
    }

    pub fn initialise_groups(call: &Call<'_>) -> Completion {
        let name = match id(&call.argument(0))? {
            Id::Name(name) => Some(name),
            Id::Number(number) => {
                let user = User::from_uid(Uid::from_raw(number)).ok().flatten();
                user.map(|user| user.name)
            }
        };
        let Some(name) = name.and_then(|name| std::ffi::CString::new(name).ok()) else {
            return Ok(1.into());
        };
        let Some(group) = group(&call.argument(1))? else {
            return Ok(2.into());
        };
        Ok(done(initgroups(&name, group)))
    }

    /// Runs another program in the place of this one, which only returns if it can't.
    pub fn execute(call: &Call<'_>) -> Completion {
        use std::os::unix::process::CommandExt;

        let text = |value: Value| js::to_string(&value).map(|text| text.to_string());
        let mut texts = call.arguments.iter().cloned().map(text);
        let path = texts.next().transpose()?.unwrap_or_default();
        let count = js::to_uint32(&call.argument(1))? as usize;
        let rest: Vec<String> = texts.skip(1).collect::<Completion<_>>()?;
        let (arguments, environment) = rest.split_at(count.min(rest.len()));
        let environment = environment.iter().filter_map(|own| own.split_once('='));
        js::flush_output();
        let error = std::process::Command::new(&path)
            .args(arguments)
            .env_clear()
            .envs(environment)
            .exec();
        Ok(done(Err(Errno::from_raw(
            error.raw_os_error().unwrap_or_default(),
        ))))
    }
}

#[cfg(not(unix))]
mod system {
    use trioxide_ecma::{Call, Completion, Value};

    pub const fn ids() -> Value {
        Value::Undefined
    }

    pub const fn groups() -> Value {
        Value::Undefined
    }

    pub fn set_user(_: &Call<'_>) -> Completion {
        Ok(Value::Undefined)
    }

    pub use self::{
        set_user as set_group, set_user as set_groups, set_user as initialise_groups,
        set_user as execute,
    };
}

/// `ids()`: the numbers of the user, the effective user, the group and the effective group.
pub fn ids(_: &Call<'_>) -> Completion {
    Ok(system::ids())
}

/// `groups()`: the numbers of the other groups.
pub fn groups(_: &Call<'_>) -> Completion {
    Ok(system::groups())
}

/// `set_user(user, isEffective)`
pub fn set_user(call: &Call<'_>) -> Completion {
    system::set_user(call)
}

/// `set_group(group, isEffective)`
pub fn set_group(call: &Call<'_>) -> Completion {
    system::set_group(call)
}

/// `set_groups(...groups)`
pub fn set_groups(call: &Call<'_>) -> Completion {
    system::set_groups(call)
}

/// `initialise_groups(user, group)`: the groups a user is in, and another.
pub fn initialise_groups(call: &Call<'_>) -> Completion {
    system::initialise_groups(call)
}

/// `execute(path, count, ...arguments, ...environment)`: runs another program in the place of
/// this one, with `count` arguments and variables like `NAME=value`. Returns the error if it can't.
pub fn execute(call: &Call<'_>) -> Completion {
    system::execute(call)
}
