//! The names of the system's errors, by their numbers.

use trioxide_ecma::{self as js, Call, Completion, Value};

use self::system::number_of_error;
use crate::errors::{self, DESCRIPTIONS};

#[cfg(not(target_family = "wasm"))]
use crate::os as system;

/// The errors of a Cloudflare Worker, which are Linux's.
#[cfg(target_family = "wasm")]
mod system {
    const ERRORS: &[(&str, i32)] = &[
        ("E2BIG", 7),
        ("EACCES", 13),
        ("EADDRINUSE", 98),
        ("EADDRNOTAVAIL", 99),
        ("EAFNOSUPPORT", 97),
        ("EAGAIN", 11),
        ("EALREADY", 114),
        ("EBADF", 9),
        ("EBADMSG", 74),
        ("EBUSY", 16),
        ("ECANCELED", 125),
        ("ECHILD", 10),
        ("ECONNABORTED", 103),
        ("ECONNREFUSED", 111),
        ("ECONNRESET", 104),
        ("EDEADLK", 35),
        ("EDESTADDRREQ", 89),
        ("EDOM", 33),
        ("EDQUOT", 122),
        ("EEXIST", 17),
        ("EFAULT", 14),
        ("EFBIG", 27),
        ("EHOSTDOWN", 112),
        ("EHOSTUNREACH", 113),
        ("EIDRM", 43),
        ("EILSEQ", 84),
        ("EINPROGRESS", 115),
        ("EINTR", 4),
        ("EINVAL", 22),
        ("EIO", 5),
        ("EISCONN", 106),
        ("EISDIR", 21),
        ("ELOOP", 40),
        ("EMFILE", 24),
        ("EMLINK", 31),
        ("EMSGSIZE", 90),
        ("EMULTIHOP", 72),
        ("ENAMETOOLONG", 36),
        ("ENETDOWN", 100),
        ("ENETRESET", 102),
        ("ENETUNREACH", 101),
        ("ENFILE", 23),
        ("ENOBUFS", 105),
        ("ENODATA", 61),
        ("ENODEV", 19),
        ("ENOENT", 2),
        ("ENOEXEC", 8),
        ("ENOLCK", 37),
        ("ENOLINK", 67),
        ("ENOMEM", 12),
        ("ENOMSG", 42),
        ("ENONET", 64),
        ("ENOPROTOOPT", 92),
        ("ENOSPC", 28),
        ("ENOSR", 63),
        ("ENOSTR", 60),
        ("ENOSYS", 38),
        ("ENOTCONN", 107),
        ("ENOTDIR", 20),
        ("ENOTEMPTY", 39),
        ("ENOTSOCK", 88),
        ("ENOTSUP", 95),
        ("ENOTTY", 25),
        ("ENXIO", 6),
        ("EOVERFLOW", 75),
        ("EPERM", 1),
        ("EPIPE", 32),
        ("EPROTO", 71),
        ("EPROTONOSUPPORT", 93),
        ("EPROTOTYPE", 91),
        ("ERANGE", 34),
        ("EREMOTEIO", 121),
        ("EROFS", 30),
        ("ESHUTDOWN", 108),
        ("ESOCKTNOSUPPORT", 94),
        ("ESPIPE", 29),
        ("ESRCH", 3),
        ("ESTALE", 116),
        ("ETIME", 62),
        ("ETIMEDOUT", 110),
        ("ETXTBSY", 26),
        ("EUNATCH", 49),
        ("EXDEV", 18),
    ];

    pub(super) fn number_of_error(name: &str) -> Option<i32> {
        let found = ERRORS.iter().find(|(own, _)| *own == name);
        found.map(|(_, number)| -number)
    }
}

/// Those that are libuv's own, and so have the same number everywhere.
const OWN: [(&str, i32); 18] = [
    ("EAI_ADDRFAMILY", -3000),
    ("EAI_AGAIN", -3001),
    ("EAI_BADFLAGS", -3002),
    ("EAI_CANCELED", -3003),
    ("EAI_FAIL", -3004),
    ("EAI_FAMILY", -3005),
    ("EAI_MEMORY", -3006),
    ("EAI_NODATA", -3007),
    ("EAI_NONAME", -3008),
    ("EAI_OVERFLOW", -3009),
    ("EAI_SERVICE", -3010),
    ("EAI_SOCKTYPE", -3011),
    ("EAI_BADHINTS", -3013),
    ("EAI_PROTOCOL", -3014),
    ("ECHARSET", -4080),
    ("EFTYPE", -4028),
    ("EOF", -4095),
    ("UNKNOWN", -4094),
];

/// libuv's number for an error.
fn number_of(name: &str) -> Option<i32> {
    let own = OWN.iter().find(|(own, _)| *own == name);
    own.map(|(_, number)| *number)
        .or_else(|| number_of_error(name))
}

/// The number, the name and the description of each error that the system has.
fn known() -> impl Iterator<Item = (i32, &'static str, &'static str)> {
    let numbered = |(name, description): &(&'static str, &'static str)| {
        Some((number_of(name)?, *name, *description))
    };
    DESCRIPTIONS.iter().filter_map(numbered)
}

fn check(value: &Value) -> Completion<f64> {
    let Value::Number(number) = value else {
        return Err(errors::invalid_type("err", "of type number", value));
    };
    let number = number.get();
    let is_safe = js::is_integer(number) && number.abs() <= errors::MAX_SAFE_INTEGER;
    if number >= 0.0 || !is_safe {
        return Err(errors::out_of_range("err", "a negative integer", value));
    }
    Ok(number)
}

fn find(number: f64) -> Option<(&'static str, &'static str)> {
    // The last one of those with the same number.
    let found = known().filter(|(own, ..)| f64::from(*own).total_cmp(&number).is_eq());
    found
        .last()
        .map(|(_, name, description)| (name, description))
}

/// `getSystemErrorMap()`.
pub(super) fn map(_: &Call<'_>) -> Completion {
    let entries = known().map(|(number, name, description)| {
        let entry = js::create_array_from_list([name.into(), description.into()]);
        js::create_array_from_list([number.into(), entry.into()]).into()
    });
    let entries = js::create_array_from_list(entries).into();
    js::evaluate_new(&js::host_global_at(js::site!("Map"))?, &[entries], "Map")
}

/// `getSystemErrorMessage(number)`.
pub(super) fn message(call: &Call<'_>) -> Completion {
    let found = find(check(call.borrowed(0))?);
    Ok(found.map_or(Value::Undefined, |(_, description)| description.into()))
}

/// `getSystemErrorName(number)`.
pub(super) fn name(call: &Call<'_>) -> Completion {
    let number = check(call.borrowed(0))?;
    Ok(match find(number) {
        Some((name, _)) => name.into(),
        None => format!("Unknown system error {}", js::number_to_string(number)).into(),
    })
}
