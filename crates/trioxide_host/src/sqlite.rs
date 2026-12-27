//! `node:sqlite`: databases in `SQLite`'s format.
//!
//! They are Turso's, which is a rewrite of `SQLite` in Rust. Turso words some errors in its own
//! way, so [`Problem`] has them as `SQLite` does.

mod backup;
mod database;
mod functions;
mod statement;

use std::{cell::RefCell, sync::Arc};

use trioxide_ecma::{
    self as js, Attributes, BigInt, Call, Completion, ErrorKind, Object, Throw, Value,
};
use turso_core::{Connection, LimboError, Numeric, Value as Datum};

use crate::common::object;

type Outcome<T> = Result<T, LimboError>;

/// `SQLite`'s numbers for errors.
mod code {
    pub const ERROR: u32 = 1;
    pub const BUSY: u32 = 5;
    pub const LOCKED: u32 = 6;
    pub const READONLY: u32 = 8;
    pub const INTERRUPT: u32 = 9;
    pub const IOERR: u32 = 10;
    pub const CORRUPT: u32 = 11;
    pub const FULL: u32 = 13;
    pub const CANTOPEN: u32 = 14;
    pub const TOOBIG: u32 = 18;
    pub const CONSTRAINT: u32 = 19;
    pub const RANGE: u32 = 25;
    pub const NOTADB: u32 = 26;
    pub const CONSTRAINT_CHECK: u32 = 275;
    pub const CONSTRAINT_FOREIGNKEY: u32 = 787;
    pub const CONSTRAINT_NOTNULL: u32 = 1299;
    pub const CONSTRAINT_PRIMARYKEY: u32 = 1555;
    pub const CONSTRAINT_TRIGGER: u32 = 1811;
    pub const CONSTRAINT_UNIQUE: u32 = 2067;
    pub const CONSTRAINT_DATATYPE: u32 = 3091;
}

const CANNOT_OPEN: &str = "unable to open database file";

/// What `SQLite` says of a code. An extended code has the plain one in its lowest byte.
fn describe(code: u32) -> &'static str {
    match code & 0xff {
        code::ERROR => "SQL logic error",
        4 => "query aborted",
        code::BUSY => "database is locked",
        code::LOCKED => "database table is locked",
        code::READONLY => "attempt to write a readonly database",
        code::INTERRUPT => "interrupted",
        code::IOERR => "disk I/O error",
        code::CORRUPT => "database disk image is malformed",
        code::FULL => "database or disk is full",
        code::CANTOPEN => CANNOT_OPEN,
        code::TOOBIG => "string or blob too big",
        code::CONSTRAINT => "constraint failed",
        code::RANGE => "column index out of range",
        code::NOTADB => "file is not a database",
        _ => "unknown error",
    }
}

/// What `SQLite` says of a constraint. Turso adds the error's number to some, and has `t.(a, b)`
/// for `t.a, t.b`.
fn plain(message: &str) -> String {
    let message = message.strip_suffix(" (19)").unwrap_or(message);
    let Some((start, columns)) = message.split_once(".(") else {
        return message.to_owned();
    };
    let (Some((label, table)), Some(columns)) =
        (start.rsplit_once(": "), columns.strip_suffix(')'))
    else {
        return message.to_owned();
    };
    let columns: Vec<_> = columns
        .split(", ")
        .map(|name| format!("{table}.{name}"))
        .collect();
    format!("{label}: {}", columns.join(", "))
}

/// Whether the columns that a message names are the primary key of their table.
fn is_primary_key(connection: &Arc<Connection>, columns: &str) -> bool {
    let columns: Vec<_> = columns
        .split(", ")
        .map(|name| name.split_once('.'))
        .collect();
    let Some(Some((table, _))) = columns.first() else {
        return false;
    };
    let table = table.replace('\'', "''");
    let query = format!("SELECT name FROM pragma_table_info('{table}') WHERE pk > 0 ORDER BY pk");
    let rows = connection
        .prepare(query)
        .and_then(|mut statement| statement.run_collect_rows());
    rows.is_ok_and(|rows| {
        rows.len() == columns.len()
            && rows.iter().zip(&columns).all(|(row, column)| {
                matches!((row.first(), column), (Some(Datum::Text(own)), Some((_, name)))
                    if own.as_str().eq_ignore_ascii_case(name))
            })
    })
}

fn constraint(connection: &Arc<Connection>, message: &str) -> u32 {
    if let Some(columns) = message.strip_prefix("UNIQUE constraint failed: ") {
        return if is_primary_key(connection, columns) {
            code::CONSTRAINT_PRIMARYKEY
        } else {
            code::CONSTRAINT_UNIQUE
        };
    }
    let known = [
        ("NOT NULL constraint", code::CONSTRAINT_NOTNULL),
        ("CHECK constraint", code::CONSTRAINT_CHECK),
        ("FOREIGN KEY constraint", code::CONSTRAINT_FOREIGNKEY),
        ("cannot store", code::CONSTRAINT_DATATYPE),
    ];
    let is_known = |(start, _): &&(&str, u32)| message.starts_with(start);
    known
        .iter()
        .find(is_known)
        .map_or(code::CONSTRAINT, |(_, code)| *code)
}

/// What is wrong, as `SQLite` says it.
#[derive(Debug)]
struct Problem {
    code: u32,
    message: String,
}

impl Problem {
    fn new(code: u32, message: impl Into<String>) -> Self {
        let message = message.into();
        Self { code, message }
    }

    /// For a mistake of the program.
    fn error(message: impl Into<String>) -> Self {
        Self::new(code::ERROR, message)
    }

    fn of(connection: &Arc<Connection>, error: &LimboError) -> Self {
        let message = error.to_string();
        match error {
            // Turso says this of a connection that only reads.
            _ if message.ends_with("in query_only mode") => {
                Self::new(code::READONLY, describe(code::READONLY))
            }
            LimboError::Constraint(own) => {
                let own = plain(own);
                Self::new(constraint(connection, &own), own)
            }
            LimboError::ForeignKeyConstraint(own) => Self::new(code::CONSTRAINT_FOREIGNKEY, own),
            LimboError::Raise(_, own) => Self::new(code::CONSTRAINT_TRIGGER, own),
            LimboError::Busy | LimboError::BusySnapshot => {
                Self::new(code::BUSY, describe(code::BUSY))
            }
            LimboError::StatementsInProgress(_) => Self::new(code::BUSY, message),
            LimboError::TableLocked => Self::new(code::LOCKED, message),
            LimboError::ReadOnly => Self::new(code::READONLY, message),
            LimboError::Interrupt => Self::new(code::INTERRUPT, describe(code::INTERRUPT)),
            LimboError::CompletionError(_) => Self::new(code::IOERR, describe(code::IOERR)),
            LimboError::Corrupt(_) => Self::new(code::CORRUPT, describe(code::CORRUPT)),
            LimboError::DatabaseFull => Self::new(code::FULL, message),
            LimboError::TooBig => Self::new(code::TOOBIG, message),
            LimboError::NotADB => Self::new(code::NOTADB, describe(code::NOTADB)),
            LimboError::ParseError(own) | LimboError::TxError(own) => {
                const START: &str =
                    "is an extension aggregate and cannot be used as a window function";
                Self::error(match own.strip_suffix(START) {
                    Some(name) => format!("{name}may not be used as a window function"),
                    None => own.clone(),
                })
            }
            _ => Self::error(message),
        }
    }

    #[cold]
    fn throw(self) -> Throw {
        let error = js::coded_error(ErrorKind::Error, "ERR_SQLITE_ERROR", &self.message);
        if let Value::Object(error) = error.value() {
            error.define_value("errcode", f64::from(self.code), Attributes::ALL);
            error.define_value("errstr", describe(self.code), Attributes::ALL);
        }
        error
    }
}

/// What an operation gave, or what a function of the program threw while it ran.
fn settle<T>(result: Result<T, Problem>) -> Completion<T> {
    match functions::thrown() {
        Some(error) => Err(error),
        None => result.map_err(Problem::throw),
    }
}

#[cold]
fn invalid_state(message: &str) -> Throw {
    js::coded_error(ErrorKind::Error, "ERR_INVALID_STATE", message)
}

fn check(is_right: bool, name: &str, expected: &str) -> Completion<()> {
    if is_right {
        return Ok(());
    }
    let message = format!("The \"{name}\" argument must be {expected}.");
    Err(js::coded_error(
        ErrorKind::Type,
        "ERR_INVALID_ARG_TYPE",
        &message,
    ))
}

fn check_text<'v>(value: &'v Value, name: &str) -> Completion<&'v js::JsString> {
    match value {
        Value::String(text) => Ok(text),
        _ => check(false, name, "a string").map(|()| unreachable!("it isn't right")),
    }
}

fn check_flag(value: &Value, name: &str) -> Completion<bool> {
    check(matches!(value, Value::Boolean(_)), name, "a boolean")?;
    Ok(js::to_boolean(value))
}

/// An option that is a boolean, or what it is when it's left out.
fn flag(options: &Value, name: &str, otherwise: bool) -> Completion<bool> {
    match option(options, name)? {
        Value::Undefined => Ok(otherwise),
        value => check_flag(&value, &format!("options.{name}")),
    }
}

/// An option, where there may be no options.
fn option(options: &Value, name: &str) -> Completion {
    if options.is_undefined() {
        return Ok(Value::Undefined);
    }
    js::get_v(options, &name.into())
}

/// Whether a value is an integer of 32 bits.
fn is_integer(value: &Value) -> bool {
    let own = match value {
        Value::Number(own) => own.get(),
        _ => return false,
    };
    own.trunc().total_cmp(&own).is_eq()
        && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&own)
}

fn is_view(value: &Value) -> bool {
    js::viewed_part(value).is_some()
}

/// An integer of a database, which has to fit a Number unless the program asks for `BigInt`s.
#[expect(clippy::cast_precision_loss, reason = "only what fits is a Number")]
fn integer(value: i64, is_big: bool) -> Completion {
    const MOST: u64 = (1 << 53) - 1;
    if is_big {
        return Ok(BigInt::from(value).into());
    }
    if value.unsigned_abs() > MOST {
        let message =
            format!("Value is too large to be represented as a JavaScript number: {value}");
        return Err(js::coded_error(
            ErrorKind::Range,
            "ERR_OUT_OF_RANGE",
            &message,
        ));
    }
    Ok((value as f64).into())
}

fn to_js(datum: &Datum, is_big: bool) -> Completion {
    Ok(match datum {
        Datum::Null => Value::Null,
        Datum::Numeric(Numeric::Integer(value)) => integer(*value, is_big)?,
        Datum::Numeric(Numeric::Float(value)) => f64::from(*value).into(),
        Datum::Text(text) => text.as_str().into(),
        Datum::Blob(bytes) => js::create_uint8_array(bytes.clone()).into(),
    })
}

/// The class `name`, whose objects no program can make.
fn closed_class(name: &str, functions: &[(&str, u32, js::Code)]) -> (Object, Object) {
    let made = js::native_class(name, 0, None, |_| {
        let code = "ERR_ILLEGAL_CONSTRUCTOR";
        Err(js::coded_error(
            ErrorKind::Error,
            code,
            "Illegal constructor",
        ))
    });
    let (class, prototype) = made.expect("it extends nothing");
    prototype.define_functions(functions);
    (class, prototype)
}

fn this<'c, T: 'static>(call: &'c Call<'_>) -> Completion<&'c T> {
    js::host_data(call.this).ok_or_else(|| js::type_error("Illegal invocation"))
}

/// The classes for a thread.
struct Classes {
    database: (Object, Object),
    statement: (Object, Object),
    iterator: (Object, Object),
}

fn with_classes<T>(read: impl FnOnce(&Classes) -> T) -> T {
    thread_local!(static CLASSES: RefCell<Option<Classes>> = const { RefCell::new(None) });
    CLASSES.with_borrow_mut(|own| {
        read(own.get_or_insert_with(|| Classes {
            database: database::make_class(),
            statement: statement::make_class(),
            iterator: statement::make_iterator_class(),
        }))
    })
}

/// The exports of `node:sqlite`.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports! {{
        let constants = object([
            ("SQLITE_CHANGESET_OMIT", 0.into()),
            ("SQLITE_CHANGESET_REPLACE", 1.into()),
            ("SQLITE_CHANGESET_ABORT", 2.into()),
            ("SQLITE_CHANGESET_DATA", 1.into()),
            ("SQLITE_CHANGESET_NOTFOUND", 2.into()),
            ("SQLITE_CHANGESET_CONFLICT", 3.into()),
            ("SQLITE_CHANGESET_CONSTRAINT", 4.into()),
            ("SQLITE_CHANGESET_FOREIGN_KEY", 5.into()),
        ]);
        let (database, statement) = with_classes(|classes| {
            (Value::from(&classes.database.0), Value::from(&classes.statement.0))
        });
        let exports = object([
            ("DatabaseSync", database),
            ("StatementSync", statement),
            ("constants", constants.into()),
        ]);
        exports.define_functions(&[("backup", 2, backup::backup)]);
        exports
    }};
    Ok(made.into())
}
