//! `StatementSync` and its iterator.

use std::{
    cell::{Cell, OnceCell, RefCell},
    num::NonZero,
    rc::Rc,
    sync::Arc,
};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, PropertyKey, Value,
};
use turso_core::{Connection, Statement, Value as Datum};
use turso_parser::ast::Expr;

use super::{
    Outcome, Problem, check_flag, closed_class, code, database::Open, integer, invalid_state,
    is_view, settle, this, to_js, with_classes,
};
use crate::common::object;

/// What a program can change of its statements.
#[derive(Debug, Clone)]
pub(super) struct Settings {
    pub allows_bare_names: Cell<bool>,
    pub allows_unknown_names: Cell<bool>,
    pub reads_big_ints: Cell<bool>,
    pub returns_arrays: Cell<bool>,
}

/// A statement, until its database closes. Text without a statement in it has none.
pub(super) type Slot = RefCell<Option<Statement>>;

struct Prepared {
    open: Rc<Open>,
    slot: Rc<Slot>,
    sql: JsString,
    settings: Settings,
    /// The name of each parameter that has one.
    parameters: OnceCell<Vec<Option<String>>>,
    has_unique_names: Cell<bool>,
    /// The names of the columns, which a change of a table can change.
    names: RefCell<Vec<(String, PropertyKey)>>,
}

/// What a value of the program is in a database. As in Node, a Number is never an integer.
fn from_js(value: &Value) -> Datum {
    match value {
        Value::Number(number) => Datum::from_f64(number.get()),
        Value::BigInt(own) => Datum::from_i64(own.to_i64().unwrap_or(0)),
        Value::String(text) => Datum::from_text(text.to_string()),
        value => js::with_bytes(value, |bytes| Datum::from_slice(bytes).ok())
            .flatten()
            .unwrap_or(Datum::Null),
    }
}

/// For each column: its name, and the name, the table, the type and the database of the column of
/// a table that it is, if it is one.
fn describe_columns(connection: &Arc<Connection>, statement: &Statement) -> Vec<Value> {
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
        let own = object([
            ("column", column),
            ("database", database),
            ("name", statement.get_column_name(index).as_ref().into()),
            ("table", table),
            ("type", kind.map_or(Value::Null, Value::from)),
        ]);
        without_prototype(own).into()
    };
    (0..statement.num_columns()).map(describe).collect()
}

fn without_prototype(own: Object) -> Object {
    let _ = own.set_prototype_of(None);
    own
}

impl Prepared {
    fn check(&self) -> Completion<()> {
        if self.open.is_closed() || matches!(self.slot.try_borrow().as_deref(), Ok(None)) {
            return Err(invalid_state("statement has been finalized"));
        }
        Ok(())
    }

    /// Does something with the statement of Turso, which a function of the program that it runs
    /// can't use.
    fn with<T>(&self, act: impl FnOnce(&mut Statement) -> Outcome<T>) -> Completion<T> {
        let result = match self.slot.try_borrow_mut().as_deref_mut() {
            Ok(Some(own)) => act(own).map_err(|error| Problem::of(self.open.connection(), &error)),
            Ok(None) => Err(Problem::error("statement has been finalized")),
            Err(_) => Err(Problem::new(code::LOCKED, "statement is running")),
        };
        settle(result)
    }

    fn reset(&self) -> Completion<()> {
        self.with(Statement::reset)
    }

    fn parameters(&self) -> Completion<&[Option<String>]> {
        if let Some(own) = self.parameters.get() {
            return Ok(own);
        }
        let names = self.with(|own| {
            let all = own.parameters();
            let name = |index| all.name(NonZero::new(index)?);
            Ok((1..=all.count()).map(name).collect())
        })?;
        Ok(self.parameters.get_or_init(|| names))
    }

    /// Checks that names without what they start with are of one parameter each.
    fn check_bare_names(&self, parameters: &[Option<String>]) -> Completion<()> {
        if self.has_unique_names.get() {
            return Ok(());
        }
        let names: Vec<_> = parameters.iter().flatten().collect();
        for (index, name) in names.iter().enumerate() {
            let bare = &name[1..];
            let other = names[..index].iter().rfind(|other| other[1..] == *bare);
            if let Some(other) = other.filter(|other| other != &name) {
                return Err(invalid_state(&format!(
                    "Cannot create bare named parameter '{bare}' because of conflicting names \
                     '{other}' and '{name}'."
                )));
            }
        }
        self.has_unique_names.set(true);
        Ok(())
    }

    fn bind_one(&self, index: usize, count: usize, value: &Value) -> Completion<()> {
        match value {
            Value::BigInt(own) if own.to_i64().is_none() => {
                let message = "BigInt value is too large to bind.";
                return Err(js::coded_error(
                    ErrorKind::Type,
                    "ERR_INVALID_ARG_VALUE",
                    message,
                ));
            }
            Value::BigInt(_) | Value::Number(_) | Value::String(_) | Value::Null => {}
            value if is_view(value) => {}
            _ => {
                let message = format!(
                    "Provided value cannot be bound to SQLite parameter {}.",
                    index + 1
                );
                return Err(js::coded_error(
                    ErrorKind::Type,
                    "ERR_INVALID_ARG_TYPE",
                    &message,
                ));
            }
        }
        let place = NonZero::<usize>::MIN.saturating_add(index);
        if index >= count {
            return Err(Problem::new(code::RANGE, super::describe(code::RANGE)).throw());
        }
        self.with(|own| own.bind_at(place, from_js(value)))
    }

    /// Begins again with the arguments of a call.
    fn bind(&self, values: &[Value]) -> Completion<()> {
        self.check()?;
        self.with(|own| {
            own.reset()?;
            own.clear_bindings();
            Ok(())
        })?;
        let (named, values) = match values {
            [Value::Object(named), rest @ ..] if !is_view(&values[0]) => (Some(named), rest),
            _ => (None, values),
        };
        if named.is_none() && values.is_empty() {
            return Ok(());
        }
        let parameters = self.parameters()?;
        if let Some(named) = named {
            self.bind_names(parameters, named)?;
        }
        let is_plain =
            |name: &Option<String>| name.as_ref().is_none_or(|name| name.starts_with('?'));
        let mut index = 0;
        for value in values {
            while parameters.get(index).is_some_and(|name| !is_plain(name)) {
                index += 1;
            }
            self.bind_one(index, parameters.len(), value)?;
            index += 1;
        }
        Ok(())
    }

    fn bind_names(&self, parameters: &[Option<String>], named: &Object) -> Completion<()> {
        let allows_bare_names = self.settings.allows_bare_names.get();
        if allows_bare_names {
            self.check_bare_names(parameters)?;
        }
        let place = |name: &str| {
            let all = || parameters.iter().map(|own| own.as_deref().unwrap_or("\0"));
            let index = all().position(|own| own == name);
            index.or_else(|| {
                let mut all = all();
                all.rposition(|own| own.get(1..) == Some(name))
                    .filter(|_| allows_bare_names)
            })
        };
        let value = Value::from(named);
        for key in named.own_property_keys()? {
            if key.is_symbol() {
                continue;
            }
            let name = key.to_js_string();
            let own = named.get_own_property(&key)?;
            if !own.is_some_and(|own| own.attributes.enumerable) {
                continue;
            }
            match place(&name.to_string()) {
                Some(index) => {
                    self.bind_one(index, parameters.len(), &js::get_v(&value, &key)?)?;
                }
                None if self.settings.allows_unknown_names.get() => {}
                None => return Err(invalid_state(&format!("Unknown named parameter '{name}'"))),
            }
        }
        Ok(())
    }

    /// The values of the next row, or `None` after the last.
    fn step(&self) -> Completion<Option<Vec<Value>>> {
        let is_big = self.settings.reads_big_ints.get();
        let row = self.with(|own| {
            let row = own.run_one_step_blocking(|| Ok(()), || Ok(()))?;
            Ok(row.map(|row| {
                let values = row.get_values().map(|value| to_js(value, is_big));
                values.collect::<Completion<Vec<_>>>()
            }))
        })?;
        row.transpose()
    }

    fn read_names(&self) -> Completion<()> {
        if self.settings.returns_arrays.get() {
            return Ok(());
        }
        self.with(|own| {
            let mut names = self.names.borrow_mut();
            names.truncate(own.num_columns());
            for index in 0..own.num_columns() {
                let name = own.get_column_name(index);
                if names
                    .get(index)
                    .is_some_and(|(own, _)| own == name.as_ref())
                {
                    continue;
                }
                let known = (name.to_string(), name.as_ref().into());
                match names.get_mut(index) {
                    Some(own) => *own = known,
                    None => names.push(known),
                }
            }
            Ok(())
        })
    }

    fn to_row(&self, values: Vec<Value>) -> Value {
        if self.settings.returns_arrays.get() {
            return js::create_array_from_list(values).into();
        }
        let row = Object::create(None);
        for ((_, name), value) in self.names.borrow().iter().zip(values) {
            row.define_value(name.clone(), value, Attributes::ALL);
        }
        row.into()
    }

    fn all(&self) -> Completion {
        let mut rows = Vec::new();
        while let Some(row) = self.step()? {
            if rows.is_empty() {
                self.read_names()?;
            }
            rows.push(self.to_row(row));
        }
        Ok(js::create_array_from_list(rows).into())
    }

    fn get(&self) -> Completion {
        let Some(row) = self.step()? else {
            return Ok(Value::Undefined);
        };
        self.read_names()?;
        Ok(self.to_row(row))
    }

    fn run(&self) -> Completion {
        self.with(Statement::run_ignore_rows)?;
        let is_big = self.settings.reads_big_ints.get();
        let connection = self.open.connection();
        Ok(object([
            (
                "lastInsertRowid",
                integer(connection.last_insert_rowid(), is_big)?,
            ),
            ("changes", integer(connection.changes(), is_big)?),
        ])
        .into())
    }

    /// Runs the statement with the arguments of a call, and begins again after it.
    fn use_once(&self, call: &Call<'_>, act: impl FnOnce(&Self) -> Completion) -> Completion {
        self.bind(call.arguments)?;
        let result = act(self);
        let reset = self.reset();
        let result = result?;
        reset?;
        Ok(result)
    }
}

fn own<'c>(call: &'c Call<'_>) -> Completion<&'c Prepared> {
    this(call)
}

/// A method that changes a setting.
fn change(call: &Call<'_>, name: &str, setting: fn(&Settings) -> &Cell<bool>) -> Completion {
    let own = own(call)?;
    own.check()?;
    setting(&own.settings).set(check_flag(call.borrowed(0), name)?);
    Ok(Value::Undefined)
}

fn columns(call: &Call<'_>) -> Completion {
    let own = own(call)?;
    own.check()?;
    let columns = own.with(|statement| Ok(describe_columns(own.open.connection(), statement)))?;
    Ok(js::create_array_from_list(columns).into())
}

pub(super) fn make_class() -> (Object, Object) {
    closed_class(
        "StatementSync",
        &[
            ("iterate", 0, iterate),
            ("all", 0, |call| own(call)?.use_once(call, Prepared::all)),
            ("get", 0, |call| own(call)?.use_once(call, Prepared::get)),
            ("run", 0, |call| own(call)?.use_once(call, Prepared::run)),
            ("columns", 0, columns),
            ("setAllowBareNamedParameters", 0, |call| {
                change(call, "allowBareNamedParameters", |own| {
                    &own.allows_bare_names
                })
            }),
            ("setAllowUnknownNamedParameters", 0, |call| {
                change(call, "enabled", |own| &own.allows_unknown_names)
            }),
            ("setReadBigInts", 0, |call| {
                change(call, "readBigInts", |own| &own.reads_big_ints)
            }),
            ("setReturnArrays", 0, |call| {
                change(call, "returnArrays", |own| &own.returns_arrays)
            }),
        ],
    )
}

/// A `StatementSync`.
pub(super) fn create(open: Rc<Open>, slot: Rc<Slot>, sql: JsString, settings: Settings) -> Value {
    let prototype = with_classes(|classes| Value::from(&classes.statement.1));
    let prepared = Prepared {
        open,
        slot,
        sql,
        settings,
        parameters: OnceCell::new(),
        has_unique_names: Cell::new(false),
        names: RefCell::default(),
    };
    let made = js::host_object(&prototype, Box::new(prepared));
    let shape = Attributes::ENUMERABLE;
    made.define_accessor(
        "sourceSQL",
        |call| {
            let own = own(call)?;
            own.check()?;
            Ok(own.sql.clone().into())
        },
        None,
        shape,
    );
    made.define_accessor(
        "expandedSQL",
        |call| {
            let own = own(call)?;
            own.check()?;
            own.with(|own| Ok(own.expanded_sql().into()))
        },
        None,
        shape,
    );
    made.into()
}

struct Rows {
    /// The `StatementSync`.
    statement: Value,
    is_first: Cell<bool>,
    is_done: Cell<bool>,
}

fn iterate(call: &Call<'_>) -> Completion {
    own(call)?.bind(call.arguments)?;
    let prototype = with_classes(|classes| Value::from(&classes.iterator.1));
    let own = Rows {
        statement: call.this.clone(),
        is_first: Cell::new(true),
        is_done: Cell::new(false),
    };
    Ok(js::host_object(&prototype, Box::new(own)).into())
}

fn iterated(value: Option<Value>) -> Value {
    let own = object([
        ("done", value.is_none().into()),
        ("value", value.unwrap_or(Value::Null)),
    ]);
    without_prototype(own).into()
}

pub(super) fn make_iterator_class() -> (Object, Object) {
    let made = closed_class(
        "StatementSyncIterator",
        &[
            ("next", 0, |call| {
                let own: &Rows = this(call)?;
                let statement: &Prepared = prepared(own);
                statement.check()?;
                if own.is_done.get() {
                    return Ok(iterated(None));
                }
                let Some(row) = statement.step()? else {
                    own.is_done.set(true);
                    statement.reset()?;
                    return Ok(iterated(None));
                };
                if own.is_first.replace(false) {
                    statement.read_names()?;
                }
                Ok(iterated(Some(statement.to_row(row))))
            }),
            ("return", 0, |call| {
                let own: &Rows = this(call)?;
                let statement = prepared(own);
                statement.check()?;
                statement.reset()?;
                own.is_done.set(true);
                Ok(iterated(None))
            }),
        ],
    );
    let _ = made.1.set_prototype_of(Some(js::iterator_prototype()));
    made
}

fn prepared(rows: &Rows) -> &Prepared {
    js::host_data(&rows.statement).expect("only statements make iterators")
}
