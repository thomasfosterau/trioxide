//! `DatabaseSync`.

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    path::Path,
    rc::{Rc, Weak},
    sync::Arc,
    time::Duration,
};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, Symbol, Value,
};
use turso_core::{
    Connection, Database, DatabaseOpts, IO, LimboError, MemoryIO, OpenFlags, OpenOptions,
    PlatformIO, SqliteDialect,
};

use super::{
    CANNOT_OPEN, Outcome, Problem, check, check_flag, check_text, code, describe, flag,
    functions::{self, Code, Defined},
    invalid_state, is_integer, option, settle, statement,
    statement::Slot,
    this, with_classes,
};
use crate::common::{is_function, is_object};

/// A database from when it opens until it closes, which its statements share.
pub(super) struct Open {
    connection: Arc<Connection>,
    is_closed: Cell<bool>,
    statements: RefCell<Vec<Weak<Slot>>>,
    /// The numbers of the functions that the program defined.
    functions: RefCell<Vec<usize>>,
}

impl Open {
    pub(super) fn connection(&self) -> &Arc<Connection> {
        &self.connection
    }

    pub(super) fn is_closed(&self) -> bool {
        self.is_closed.get()
    }

    /// Does something with the connection.
    pub(super) fn with<T>(
        &self,
        act: impl FnOnce(&Arc<Connection>) -> Outcome<T>,
    ) -> Completion<T> {
        settle(self.attempt(act))
    }

    fn attempt<T>(&self, act: impl FnOnce(&Arc<Connection>) -> Outcome<T>) -> Result<T, Problem> {
        act(&self.connection).map_err(|error| Problem::of(&self.connection, &error))
    }

    fn close(&self) -> Completion<()> {
        self.is_closed.set(true);
        self.functions
            .take()
            .into_iter()
            .for_each(functions::forget);
        for own in self.statements.take().iter().filter_map(Weak::upgrade) {
            if let Ok(mut own) = own.try_borrow_mut() {
                *own = None;
            }
        }
        self.with(|connection| connection.close())
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.functions
            .take()
            .into_iter()
            .for_each(functions::forget);
    }
}

/// Where a database is, and what the query of its URL says of how to open it.
pub(super) struct Place {
    pub path: String,
    mode: Option<String>,
}

struct Settings {
    is_read_only: bool,
    timeout: Duration,
    has_foreign_keys: bool,
    has_double_quoted_strings: bool,
}

struct DatabaseSync {
    open: RefCell<Option<Rc<Open>>>,
    place: Place,
    settings: Settings,
    statements: statement::Settings,
    allows_extensions: bool,
    /// The names of the functions that the program defined, in lower case.
    names: RefCell<HashSet<String>>,
}

fn decode(text: &str) -> Completion<String> {
    js::decode_uri_component(&text.into()).map(|text| text.to_string())
}

/// The path in a `file:` URL.
fn read_url(text: &str) -> Completion<Place> {
    let text = text.split('#').next().unwrap_or("");
    let (path, query) = text.split_once('?').unwrap_or((text, ""));
    let path = match path.strip_prefix("//") {
        Some(rest) => rest.find('/').map_or("", |start| &rest[start..]),
        None => path,
    };
    let mut mode = None;
    for pair in query.split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        if decode(name)? == "mode" {
            mode = Some(decode(value)?);
        }
    }
    if let Some(mode) = &mode
        && !["ro", "rw", "rwc", "memory"].contains(&mode.as_str())
    {
        return Err(Problem::error(format!("no such access mode: {mode}")).throw());
    }
    let path = match mode.as_deref() {
        Some("memory") => ":memory:".to_owned(),
        _ => decode(path)?,
    };
    Ok(Place { path, mode })
}

/// What a path, its bytes or a URL says to open.
pub(super) fn read_path(value: &Value, name: &str) -> Completion<Place> {
    let text = if js::object_kind(value) == Some("Uint8Array") {
        js::with_bytes(value, |bytes| String::from_utf8_lossy(bytes).into_owned())
    } else if is_object(value)
        && let Value::String(text) = js::get_v_at(value, js::site!("href"))?
    {
        let text = text.to_string();
        if !text.starts_with("file:") {
            let message = "The URL must be of scheme file:";
            return Err(js::coded_error(
                ErrorKind::Type,
                "ERR_INVALID_URL_SCHEME",
                message,
            ));
        }
        Some(text)
    } else if let Value::String(text) = value {
        Some(text.to_string())
    } else {
        None
    };
    let expected = "a string, Uint8Array, or URL without null bytes";
    let text = text.filter(|text| !text.contains('\0'));
    check(text.is_some(), name, expected)?;
    let text = text.unwrap_or_default();
    match text.strip_prefix("file:") {
        Some(rest) => read_url(rest),
        None => Ok(Place {
            path: text,
            mode: None,
        }),
    }
}

fn connect(path: &str, is_read_only: bool, settings: &Settings) -> Outcome<Arc<Connection>> {
    let is_memory = path.is_empty() || path == ":memory:";
    let io: Arc<dyn IO> = if is_memory {
        Arc::new(MemoryIO::new())
    } else {
        Arc::new(PlatformIO::new()?)
    };
    let flags = if is_read_only && !is_memory {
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
    connection.set_query_only(is_read_only);
    connection.set_busy_timeout(settings.timeout);
    connection.set_foreign_keys_enabled(settings.has_foreign_keys);
    connection.set_dqs_dml(settings.has_double_quoted_strings);
    Ok(connection)
}

impl DatabaseSync {
    fn opened(&self) -> Completion<Rc<Open>> {
        let open = self.open.borrow().clone();
        open.ok_or_else(|| invalid_state("database is not open"))
    }

    fn open(&self) -> Completion<()> {
        if self.open.borrow().is_some() {
            return Err(invalid_state("database is already open"));
        }
        let Place { path, mode } = &self.place;
        let is_read_only = self.settings.is_read_only || mode.as_deref() == Some("ro");
        let creates = !is_read_only && mode.as_deref() != Some("rw");
        let is_memory = path.is_empty() || path == ":memory:";
        let own = Path::new(path);
        let opened = if !is_memory && (own.is_dir() || (!creates && !own.exists())) {
            Err(Problem::new(code::CANTOPEN, CANNOT_OPEN))
        } else {
            connect(path, is_read_only, &self.settings).map_err(|error| {
                let code = match error {
                    LimboError::NotADB => code::NOTADB,
                    LimboError::LockingError(_) => code::BUSY,
                    LimboError::Corrupt(_) => code::CORRUPT,
                    _ => code::CANTOPEN,
                };
                Problem::new(code, describe(code))
            })
        };
        let open = Open {
            connection: settle(opened)?,
            is_closed: Cell::new(false),
            statements: RefCell::default(),
            functions: RefCell::default(),
        };
        *self.open.borrow_mut() = Some(Rc::new(open));
        Ok(())
    }

    fn close(&self) -> Completion<()> {
        let open = self.opened()?;
        *self.open.borrow_mut() = None;
        open.close()
    }

    /// Does something with SQL. This knows two mistakes better than Turso does.
    fn compile<T>(
        &self,
        open: &Open,
        sql: &str,
        act: impl FnOnce(&Arc<Connection>) -> Outcome<T>,
    ) -> Completion<T> {
        settle(open.attempt(act).map_err(|mut problem| {
            let message = &problem.message;
            if let Some(name) = message.strip_prefix("no such function: ")
                && self.names.borrow().contains(&name.to_lowercase())
            {
                problem.message = format!("wrong number of arguments to function {name}()");
            } else if let Some(name) = message.strip_prefix("no such column: ")
                && sql.contains(&format!("\"{name}\""))
            {
                problem.message = format!(
                    "no such column: \"{name}\" - should this be a string literal in single-quotes?"
                );
            }
            problem
        }))
    }

    fn define(
        &self,
        open: &Open,
        name: &JsString,
        arity: i32,
        is_deterministic: bool,
        own: Defined,
    ) {
        let name = name.to_string();
        let id = functions::add(&open.connection, &name, arity, is_deterministic, own);
        self.names.borrow_mut().insert(name.to_lowercase());
        open.functions.borrow_mut().push(id);
    }
}

fn own<'c>(call: &'c Call<'_>) -> Completion<&'c DatabaseSync> {
    this(call)
}

/// The database that `sourceDb` of `backup` has open.
pub(super) fn opened(value: &Value) -> Completion<Rc<Open>> {
    let own = js::host_data::<DatabaseSync>(value);
    check(own.is_some(), "sourceDb", "an object")?;
    own.expect("this was checked").opened()
}

fn construct(call: &Call<'_>) -> Completion {
    if call.new_target.is_none() {
        let code = "ERR_CONSTRUCT_CALL_REQUIRED";
        let message = "Cannot call constructor without `new`";
        return Err(js::coded_error(ErrorKind::Type, code, message));
    }
    let place = read_path(call.borrowed(0), "path")?;
    let options = call.borrowed(1);
    check(
        options.is_undefined() || is_object(options),
        "options",
        "an object",
    )?;
    let is_open = flag(options, "open", true)?;
    let is_read_only = flag(options, "readOnly", false)?;
    let has_foreign_keys = flag(options, "enableForeignKeyConstraints", true)?;
    let has_double_quoted_strings = flag(options, "enableDoubleQuotedStringLiterals", false)?;
    let allows_extensions = flag(options, "allowExtension", false)?;
    let timeout = option(options, "timeout")?;
    check(
        timeout.is_undefined() || is_integer(&timeout),
        "options.timeout",
        "an integer",
    )?;
    let timeout = match &timeout {
        Value::Number(timeout) => Duration::from_secs_f64(timeout.get().max(0.0) / 1000.0),
        _ => Duration::ZERO,
    };
    let own = DatabaseSync {
        open: RefCell::default(),
        place,
        settings: Settings {
            is_read_only,
            timeout,
            has_foreign_keys,
            has_double_quoted_strings,
        },
        statements: statement::Settings {
            reads_big_ints: Cell::new(flag(options, "readBigInts", false)?),
            returns_arrays: Cell::new(flag(options, "returnArrays", false)?),
            allows_bare_names: Cell::new(flag(options, "allowBareNamedParameters", true)?),
            allows_unknown_names: Cell::new(flag(options, "allowUnknownNamedParameters", false)?),
        },
        allows_extensions,
        names: RefCell::default(),
    };
    if is_open {
        own.open()?;
    }
    let default = with_classes(|classes| classes.database.1.clone());
    let prototype = js::prototype_for(call, &default)?;
    let made = js::host_object(&prototype.into(), Box::new(own));
    let shape = Attributes::ENUMERABLE;
    let is_open: js::Code = |call| Ok(self::own(call)?.open.borrow().is_some().into());
    made.define_accessor("isOpen", is_open, None, shape);
    let is_transaction: js::Code = |call| {
        let open = self::own(call)?.opened()?;
        Ok((!open.connection.get_auto_commit()).into())
    };
    made.define_accessor("isTransaction", is_transaction, None, shape);
    made.define_value(
        js::shared_symbol("sqlite-type"),
        "node:sqlite",
        Attributes::ALL,
    );
    Ok(made.into())
}

fn prepare(call: &Call<'_>) -> Completion {
    let own = own(call)?;
    let open = own.opened()?;
    let sql = check_text(call.borrowed(0), "sql")?;
    let text = sql.to_string();
    let prepared = own.compile(&open, &text, |connection| match connection.prepare(&text) {
        Err(LimboError::InvalidArgument(own)) if own.ends_with("contains no statements") => {
            Ok(None)
        }
        prepared => prepared.map(Some),
    })?;
    let slot = Rc::new(RefCell::new(prepared));
    {
        let mut statements = open.statements.borrow_mut();
        if statements.len() == statements.capacity() {
            statements.retain(|other| other.strong_count() > 0);
        }
        statements.push(Rc::downgrade(&slot));
    }
    let settings = own.statements.clone();
    Ok(statement::create(open, slot, sql.clone(), settings))
}

fn exec(call: &Call<'_>) -> Completion {
    let own = own(call)?;
    let open = own.opened()?;
    let sql = check_text(call.borrowed(0), "sql")?.to_string();
    own.compile(&open, &sql, |connection| {
        connection.prepare_execute_batch(&sql)
    })?;
    Ok(Value::Undefined)
}

fn location(call: &Call<'_>) -> Completion {
    let open = own(call)?.opened()?;
    let name = match call.borrowed(0) {
        Value::Undefined => "main".to_owned(),
        name => check_text(name, "dbName")?.to_string(),
    };
    let all = open.connection.list_all_databases();
    let path = all.into_iter().find(|(_, own, _)| *own == name);
    Ok(match path {
        Some((_, _, path)) if !path.is_empty() && path != ":memory:" => path.into(),
        _ => Value::Null,
    })
}

/// How many parameters a function has.
#[expect(clippy::cast_possible_truncation, reason = "saturates")]
fn length_of(function: &Value) -> Completion<i32> {
    let length = js::get_v_at(function, js::site!("length"))?;
    Ok(js::to_number(&length)? as i32)
}

fn function(call: &Call<'_>) -> Completion {
    let own = own(call)?;
    let open = own.opened()?;
    let name = check_text(call.borrowed(0), "name")?;
    let (options, run) = match call.arguments {
        [_, options, run, ..] => (options, run),
        _ => (&Value::Undefined, call.borrowed(1)),
    };
    check(
        call.arguments.len() < 3 || is_object(options),
        "options",
        "an object",
    )?;
    let has_big_ints = flag(options, "useBigIntArguments", false)?;
    let is_variadic = flag(options, "varargs", false)?;
    let is_deterministic = flag(options, "deterministic", false)?;
    flag(options, "directOnly", false)?;
    check(is_function(run), "function", "a function")?;
    let arity = if is_variadic { -1 } else { length_of(run)? };
    let code = Code::Function(run.clone());
    own.define(
        &open,
        name,
        arity,
        is_deterministic,
        Defined { has_big_ints, code },
    );
    Ok(Value::Undefined)
}

fn aggregate(call: &Call<'_>) -> Completion {
    let own = own(call)?;
    let open = own.opened()?;
    let options = call.borrowed(1);
    let start = js::get_v_at(options, js::site!("start"))?;
    let expected = "a function or a primitive value";
    check(!start.is_undefined(), "options.start", expected)?;
    let step = js::get_v_at(options, js::site!("step"))?;
    check(is_function(&step), "options.step", "a function")?;
    let result = js::get_v_at(options, js::site!("result"))?;
    let has_big_ints = flag(options, "useBigIntArguments", false)?;
    let is_variadic = flag(options, "varargs", false)?;
    flag(options, "directOnly", false)?;
    let inverse = js::get_v_at(options, js::site!("inverse"))?;
    let mut arity = length_of(&step)?;
    if !inverse.is_undefined() {
        check(is_function(&inverse), "options.inverse", "a function")?;
        arity = arity.max(length_of(&inverse)?);
    }
    if is_variadic {
        let message = "Compiled programs don't have aggregates with varargs";
        return Err(Problem::error(message).throw());
    }
    let name = js::to_string(call.borrowed(0))?;
    let result = if is_function(&result) {
        result
    } else {
        Value::Undefined
    };
    let code = Code::Aggregate {
        start,
        step,
        result,
    };
    let arity = (arity - 1).max(0);
    own.define(&open, &name, arity, false, Defined { has_big_ints, code });
    Ok(Value::Undefined)
}

/// A method for what Turso doesn't have.
fn missing(call: &Call<'_>, message: &str) -> Completion {
    own(call)?.opened()?;
    Err(Problem::error(message).throw())
}

fn enable_load_extension(call: &Call<'_>) -> Completion {
    let own = own(call)?;
    own.opened()?;
    if check_flag(call.borrowed(0), "allow")? && !own.allows_extensions {
        return Err(invalid_state(
            "Cannot enable extension loading because it was disabled at database creation.",
        ));
    }
    Ok(Value::Undefined)
}

fn load_extension(call: &Call<'_>) -> Completion {
    let own = own(call)?;
    own.opened()?;
    if !own.allows_extensions {
        return Err(invalid_state("extension loading is not allowed"));
    }
    check_text(call.borrowed(0), "path")?;
    missing(call, "Compiled programs can't load extensions of SQLite")
}

pub(super) fn make_class() -> (Object, Object) {
    let made = js::native_class("DatabaseSync", 0, None, construct);
    let (class, prototype) = made.expect("it extends nothing");
    prototype.define_functions(&[
        ("open", 0, |call| {
            own(call)?.open()?;
            Ok(Value::Undefined)
        }),
        ("close", 0, |call| {
            own(call)?.close()?;
            Ok(Value::Undefined)
        }),
        ("prepare", 0, prepare),
        ("exec", 0, exec),
        ("function", 0, function),
        ("location", 0, location),
        ("aggregate", 0, aggregate),
        ("createSession", 0, |call| {
            missing(call, "Compiled programs don't have sessions of SQLite")
        }),
        ("applyChangeset", 0, |call| {
            missing(call, "Compiled programs don't have changesets of SQLite")
        }),
        ("enableLoadExtension", 0, enable_load_extension),
        ("loadExtension", 0, load_extension),
    ]);
    prototype.define_symbol_method(Symbol::dispose(), 0, |call| {
        let own = own(call)?;
        if own.open.borrow().is_some() {
            own.close()?;
        }
        Ok(Value::Undefined)
    });
    (class, prototype)
}
