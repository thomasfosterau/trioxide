//! `native:sqlite`: databases in `SQLite`'s format, for `node:sqlite`.
//!
//! They are Turso's, which is a rewrite of `SQLite` in Rust. A database and a statement are
//! functions of an operation and its arguments. What they return if something is wrong is a
//! string: the number that `SQLite` has for the error, a space and what it says.

mod functions;

use std::{
    cell::RefCell,
    fmt::Write as _,
    fs::{self, File},
    io::{Seek as _, SeekFrom, Write as _},
    num::NonZero,
    path::Path,
    rc::{Rc, Weak},
    sync::Arc,
    time::Duration,
};

use trioxide_ecma::{self as js, BigInt, Call, Completion, Value};
use turso_core::{
    Connection, Database, DatabaseOpts, IO, LimboError, MemoryIO, Numeric, OpenFlags, OpenOptions,
    PlatformIO, SqliteDialect, Statement, Value as Datum,
};
use turso_parser::ast::Expr;

pub use functions::set_caller;

type Outcome<T> = Result<T, LimboError>;
/// A statement, until its database closes.
type Slot = RefCell<Option<Statement>>;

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

fn failure(code: u32, message: &str) -> Value {
    format!("{code} {message}").into()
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

/// What a function returns for an error.
fn problem(connection: &Arc<Connection>, error: &LimboError) -> Value {
    let message = error.to_string();
    match error {
        // Turso says this of a connection that only reads.
        _ if message.ends_with("in query_only mode") => {
            failure(code::READONLY, "attempt to write a readonly database")
        }
        LimboError::Constraint(own) => {
            let own = plain(own);
            failure(constraint(connection, &own), &own)
        }
        LimboError::ForeignKeyConstraint(own) => failure(code::CONSTRAINT_FOREIGNKEY, own),
        LimboError::Raise(_, own) => failure(code::CONSTRAINT_TRIGGER, own),
        LimboError::Busy | LimboError::BusySnapshot => failure(code::BUSY, "database is locked"),
        LimboError::StatementsInProgress(_) => failure(code::BUSY, &message),
        LimboError::TableLocked => failure(code::LOCKED, &message),
        LimboError::ReadOnly => failure(code::READONLY, &message),
        LimboError::Interrupt => failure(code::INTERRUPT, "interrupted"),
        LimboError::CompletionError(_) => failure(code::IOERR, "disk I/O error"),
        LimboError::Corrupt(_) => failure(code::CORRUPT, "database disk image is malformed"),
        LimboError::DatabaseFull => failure(code::FULL, &message),
        LimboError::TooBig => failure(code::TOOBIG, &message),
        LimboError::NotADB => failure(code::NOTADB, "file is not a database"),
        LimboError::ParseError(own) | LimboError::TxError(own) => failure(code::ERROR, own),
        _ => failure(code::ERROR, &message),
    }
}

/// An integer as a Number if one can hold it and the program doesn't ask for a `BigInt`.
#[expect(clippy::cast_precision_loss, reason = "only what fits is a Number")]
fn integer(value: i64, is_big: bool) -> Value {
    const MOST: u64 = (1 << 53) - 1;
    if is_big || value.unsigned_abs() > MOST {
        BigInt::from(value).into()
    } else {
        (value as f64).into()
    }
}

fn to_js(datum: &Datum, is_big: bool) -> Value {
    match datum {
        Datum::Null => Value::Null,
        Datum::Numeric(Numeric::Integer(value)) => integer(*value, is_big),
        Datum::Numeric(Numeric::Float(value)) => f64::from(*value).into(),
        Datum::Text(text) => text.as_str().into(),
        Datum::Blob(bytes) => js::create_uint8_array(bytes.clone()).into(),
    }
}

/// What a value of the program is in a database. As in Node, a Number is never an integer.
fn from_js(value: &Value) -> Datum {
    match value {
        Value::Number(number) => Datum::from_f64(number.get()),
        Value::BigInt(own) => Datum::from_i64(i64::try_from(&**own).unwrap_or(0)),
        Value::String(text) => Datum::from_text(text.to_string()),
        value => js::with_bytes(value, |bytes| Datum::from_slice(bytes).ok())
            .flatten()
            .unwrap_or(Datum::Null),
    }
}

/// The next row, or `undefined` after the last.
fn step(statement: &mut Statement, is_big: bool) -> Outcome<Option<Value>> {
    let row = statement.run_one_step_blocking(|| Ok(()), || Ok(()))?;
    Ok(row.map(|row| {
        let values = row.get_values().map(|value| to_js(value, is_big));
        js::create_array_from_list(values).into()
    }))
}

/// For each column: its name, and the name, the table, the type and the database of the column of
/// a table that it is, if it is one.
fn columns(connection: &Arc<Connection>, statement: &Statement) -> Value {
    let program = statement.get_program();
    let databases = connection.list_all_databases();
    let describe = |index: usize| {
        let own = program.result_columns.get(index);
        let origin = own.and_then(|column| match &column.expr {
            Expr::Column { table, column, .. } => {
                let tables = &program.table_references;
                let (_, own) = tables.find_table_by_internal_id(*table)?;
                let database = tables.find_joined_table_by_internal_id(*table);
                let database = database.map_or(0, |table| table.database_id);
                let name = own.get_column_at(*column)?.name.clone()?;
                Some((name, own.get_name().to_owned(), database))
            }
            _ => None,
        });
        let (column, table, database) = match origin {
            Some((column, table, id)) => {
                let name = databases.iter().find(|(own, ..)| *own == id);
                let name = name.map_or("main", |(_, name, _)| name);
                (column.into(), table.into(), name.into())
            }
            None => (Value::Null, Value::Null, Value::Null),
        };
        let kind = statement.get_column_decltype(index);
        [
            statement.get_column_name(index).as_ref().into(),
            column,
            table,
            kind.map_or(Value::Null, Value::from),
            database,
        ]
    };
    js::create_array_from_list((0..statement.num_columns()).flat_map(describe)).into()
}

/// The name of each parameter, or `null` for one without.
fn parameters(statement: &Statement) -> Value {
    let all = statement.parameters();
    let name = |index| {
        let name = NonZero::new(index).and_then(|index| all.name(index));
        name.map_or(Value::Null, Value::from)
    };
    js::create_array_from_list((1..=all.count()).map(name)).into()
}

/// `statement(operation, …)`: 0 begins again, 1 `(index, value)` binds a value, 2 forgets all
/// values, 3 `(isBig)` gives the next row, 4 `(isBig)` gives all rows, 5 runs it to its end, 6
/// gives the parameters, 7 the columns, 8 the text with the values in it and 9 the
/// names of the columns.
fn statement(connection: Arc<Connection>, slot: Rc<Slot>) -> Value {
    js::native_closure("statement", move |call| {
        let operation = crate::size(call, 0, 0)?;
        let is_big = js::to_boolean(&call.argument(1));
        // A function of the program that runs inside of a statement can't use that statement.
        let Ok(mut slot) = slot.try_borrow_mut() else {
            return Ok(failure(code::LOCKED, "statement is running"));
        };
        let Some(own) = slot.as_mut() else {
            return Ok(failure(code::ERROR, "statement has been finalized"));
        };
        let result = match operation {
            0 => own.reset().map(|()| Value::Undefined),
            1 => {
                let index = NonZero::new(crate::size(call, 1, 0)?).unwrap_or(NonZero::<usize>::MIN);
                own.bind_at(index, from_js(&call.argument(2)))
                    .map(|()| Value::Undefined)
            }
            2 => {
                own.clear_bindings();
                Ok(Value::Undefined)
            }
            3 => step(own, is_big).map(Option::unwrap_or_default),
            4 => std::iter::from_fn(|| step(own, is_big).transpose())
                .collect::<Outcome<Vec<_>>>()
                .map(|rows| js::create_array_from_list(rows).into()),
            5 => own.run_ignore_rows().map(|()| Value::Undefined),
            6 => Ok(parameters(own)),
            7 => Ok(columns(&connection, own)),
            8 => Ok(own.expanded_sql().into()),
            _ => {
                let name = |index| own.get_column_name(index).as_ref().into();
                Ok(js::create_array_from_list((0..own.num_columns()).map(name)).into())
            }
        };
        Ok(result.unwrap_or_else(|error| problem(&connection, &error)))
    })
}

/// Copies pages to a file, which begins anew with the first.
fn copy_pages(
    connection: &Arc<Connection>,
    path: &str,
    first: u32,
    count: u32,
) -> Outcome<std::io::Result<()>> {
    let size = connection.get_page_size().get() as usize;
    let mut bytes = Vec::with_capacity(size * count as usize);
    for number in first..first + count {
        let start = bytes.len();
        bytes.resize(start + size, 0);
        connection.try_wal_watermark_read_page(number, &mut bytes[start..], None)?;
    }
    let mut write = || {
        let mut file = if first == 1 {
            // What is left of the database that the copy replaces doesn't belong to the copy.
            for suffix in ["-wal", "-journal", "-shm"] {
                let _ = fs::remove_file(format!("{path}{suffix}"));
            }
            // The copy has all its data in the one file, and no log beside it.
            if let Some(versions) = bytes.get_mut(18..20) {
                versions.fill(1);
            }
            File::create(path)?
        } else {
            File::options().write(true).open(path)?
        };
        file.seek(SeekFrom::Start(u64::from(first - 1) * size as u64))?;
        file.write_all(&bytes)
    };
    Ok(write())
}

/// `database(operation, …)`: 0 `(sql)` prepares a statement, or gives `undefined` for a text
/// without one, 1 `(sql)` runs all in a text, 2
/// closes, 3 gives whether a transaction is open, 4 `(name)` the path of a database, 5 `(isBig)`
/// how many rows the last statement changed and the id of the last that one inserted, 6 `(name,
/// arity, isDeterministic, id)` and 7 `(name, arity, id)` add a function and an aggregate of the
/// program, 8 gives the state that a copy has to stay the same for, and 9 `(path, first, count)`
/// copies pages.
fn database(connection: Arc<Connection>) -> Value {
    let statements: RefCell<Vec<Weak<Slot>>> = RefCell::default();
    js::native_closure("database", move |call| {
        let operation = crate::size(call, 0, 0)?;
        let result = match operation {
            0 => {
                let sql = crate::text(call, 1)?.to_string();
                let prepared = connection.prepare(sql);
                if let Err(LimboError::InvalidArgument(own)) = &prepared
                    && own.ends_with("contains no statements")
                {
                    return Ok(Value::Undefined);
                }
                prepared.map(|own| {
                    let slot = Rc::new(RefCell::new(Some(own)));
                    let mut statements = statements.borrow_mut();
                    if statements.len() == statements.capacity() {
                        statements.retain(|other| other.strong_count() > 0);
                    }
                    statements.push(Rc::downgrade(&slot));
                    statement(connection.clone(), slot)
                })
            }
            1 => connection
                .prepare_execute_batch(crate::text(call, 1)?.to_string())
                .map(|()| Value::Undefined),
            2 => {
                for own in statements.take().iter().filter_map(Weak::upgrade) {
                    if let Ok(mut own) = own.try_borrow_mut() {
                        *own = None;
                    }
                }
                connection.close().map(|()| Value::Undefined)
            }
            3 => Ok((!connection.get_auto_commit()).into()),
            4 => {
                let name = crate::text(call, 1)?.to_string();
                let all = connection.list_all_databases();
                let own = all.into_iter().find(|(_, own, _)| *own == name);
                Ok(own.map_or(Value::Undefined, |(_, _, path)| path.into()))
            }
            5 => {
                let is_big = js::to_boolean(&call.argument(1));
                let numbers = [connection.changes(), connection.last_insert_rowid()];
                let numbers = numbers.map(|number| integer(number, is_big));
                Ok(js::create_array_from_list(numbers).into())
            }
            6 | 7 => {
                let name = crate::text(call, 1)?.to_string();
                let arity = i32::try_from(crate::size(call, 2, 0)?).unwrap_or(i32::MAX);
                // One more than how many arguments it takes, or zero for any number.
                let arity = arity - 1;
                let is_deterministic = js::to_boolean(&call.argument(3));
                let id = crate::size(call, 4, 0)?;
                let is_aggregate = operation == 7;
                functions::add(
                    &connection,
                    &name,
                    arity,
                    is_deterministic,
                    id,
                    is_aggregate,
                );
                Ok(Value::Undefined)
            }
            8 => connection.wal_state().map(|state| {
                let mut token = String::new();
                let _ = write!(token, "{}/{}", state.checkpoint_seq_no, state.max_frame);
                token.into()
            }),
            _ => {
                let path = crate::text(call, 1)?.to_string();
                let first = u32::try_from(crate::size(call, 2, 1)?).unwrap_or(1);
                let count = u32::try_from(crate::size(call, 3, 0)?).unwrap_or(0);
                copy_pages(&connection, &path, first, count).map(|written| match written {
                    Ok(()) => Value::Undefined,
                    Err(_) => failure(code::CANTOPEN, CANNOT_OPEN),
                })
            }
        };
        Ok(result.unwrap_or_else(|error| problem(&connection, &error)))
    })
}

struct Settings {
    is_read_only: bool,
    creates: bool,
    timeout: Duration,
    has_foreign_keys: bool,
    has_double_quoted_strings: bool,
}

fn connect(path: &str, settings: &Settings) -> Outcome<Arc<Connection>> {
    let is_memory = path.is_empty() || path == ":memory:";
    let io: Arc<dyn IO> = if is_memory {
        Arc::new(MemoryIO::new())
    } else {
        Arc::new(PlatformIO::new()?)
    };
    let flags = if settings.is_read_only && !is_memory {
        OpenFlags::ReadOnly
    } else {
        OpenFlags::Create
    };
    let features = DatabaseOpts::new()
        .with_attach(true)
        .with_autovacuum(true)
        .with_generated_columns(true)
        .with_vacuum(true)
        .with_views(true)
        .with_without_rowid(true);
    let options = OpenOptions::new(Arc::new(SqliteDialect))
        .flags(flags)
        .db_opts(features);
    let path = if is_memory { ":memory:" } else { path };
    let connection = Database::open(io, path, options)?.connect()?;
    // The process has each file open once, maybe for writing.
    connection.set_query_only(settings.is_read_only);
    connection.set_busy_timeout(settings.timeout);
    connection.set_foreign_keys_enabled(settings.has_foreign_keys);
    connection.set_dqs_dml(settings.has_double_quoted_strings);
    Ok(connection)
}

/// `open(path, isReadOnly, creates, timeout, hasForeignKeys, hasDoubleQuotedStrings)`: a
/// database, in memory if the path is empty or `:memory:`.
pub fn open(call: &Call<'_>) -> Completion {
    let path = crate::text(call, 0)?.to_string();
    let flag = |index| js::to_boolean(&call.argument(index));
    let settings = Settings {
        is_read_only: flag(1),
        creates: flag(2),
        timeout: Duration::from_millis(crate::size(call, 3, 0)? as u64),
        has_foreign_keys: flag(4),
        has_double_quoted_strings: flag(5),
    };
    let is_memory = path.is_empty() || path == ":memory:";
    let own = Path::new(&path);
    if !is_memory && (own.is_dir() || (!settings.creates && !own.exists())) {
        return Ok(failure(code::CANTOPEN, CANNOT_OPEN));
    }
    Ok(match connect(&path, &settings) {
        Ok(connection) => database(connection),
        Err(LimboError::NotADB) => failure(code::NOTADB, "file is not a database"),
        Err(LimboError::LockingError(_)) => failure(code::BUSY, "database is locked"),
        Err(LimboError::Corrupt(_)) => failure(code::CORRUPT, "database disk image is malformed"),
        Err(_) => failure(code::CANTOPEN, CANNOT_OPEN),
    })
}
