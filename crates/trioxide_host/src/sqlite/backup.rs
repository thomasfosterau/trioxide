//! `backup`, which copies a database while the program goes on.

use std::{
    fs::{self, File},
    io::{Seek as _, SeekFrom, Write as _},
    sync::Arc,
};

use trioxide_ecma::{self as js, Call, Completion, Deferred, Value};
use turso_core::{Connection, Numeric, Value as Datum};

use super::{
    CANNOT_OPEN, Outcome, Problem, check, check_text, code, database, is_integer, option, settle,
};
use crate::common::{is_function, is_object, object};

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

fn count_pages(connection: &Arc<Connection>) -> Outcome<u32> {
    let rows = connection
        .prepare("PRAGMA page_count")?
        .run_collect_rows()?;
    Ok(match rows.first().and_then(|row| row.first()) {
        Some(Datum::Numeric(Numeric::Integer(count))) => u32::try_from(*count).unwrap_or(0),
        _ => 0,
    })
}

/// A copy that isn't finished.
struct Copy {
    source: Value,
    path: String,
    /// How many pages each turn copies, or zero for all.
    rate: u32,
    progress: Value,
    /// What the database was like when the copy began.
    state: Option<(u32, u64)>,
    total: u32,
    /// The next page.
    first: u32,
}

impl Copy {
    /// Copies some pages, and all of them again if the database changed meanwhile. Returns whether
    /// that were the last.
    fn go_on(&mut self) -> Completion<bool> {
        let open = database::opened(&self.source)?;
        let state = open.with(|connection| connection.wal_state())?;
        let state = Some((state.checkpoint_seq_no, state.max_frame));
        if self.state != state {
            self.state = state;
            self.first = 1;
            self.total = open.with(count_pages)?;
        }
        let left = (self.total + 1).saturating_sub(self.first);
        let count = if self.rate > 0 {
            self.rate.min(left)
        } else {
            left
        };
        let copied = open.with(|own| copy_pages(own, &self.path, self.first, count))?;
        settle(copied.map_err(|_| Problem::new(code::CANTOPEN, CANNOT_OPEN)))?;
        self.first += count;
        if left > count && !self.progress.is_undefined() {
            let shown = object([
                ("totalPages", f64::from(self.total).into()),
                ("remainingPages", f64::from(left - count).into()),
            ]);
            js::call(&self.progress, &Value::Undefined, &[shown.into()])?;
        }
        Ok(left <= count)
    }
}

/// A promise for the next turn of the event loop.
fn next_turn() -> Completion {
    let done = Deferred::new();
    let promise = done.promise();
    let resolve = js::native_closure("", move |_| {
        done.resolve(Value::Undefined);
        Ok(Value::Undefined)
    });
    js::call(
        &js::host_global_at(js::site!("setImmediate"))?,
        &Value::Undefined,
        &[resolve],
    )?;
    Ok(promise)
}

/// `backup(sourceDb, path, options)`
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a rate below zero is one for all pages"
)]
pub(super) fn backup(call: &Call<'_>) -> Completion {
    let source = call.borrowed(0);
    database::opened(source)?;
    let path = call.borrowed(1);
    let is_path = matches!(path, Value::String(_)) || is_object(path);
    check(is_path, "destination", "a string")?;
    let path = database::read_path(path, "destination")?.path;
    let options = call.borrowed(2);
    check(
        options.is_undefined() || is_object(options),
        "options",
        "an object",
    )?;
    let rate = option(options, "rate")?;
    check(
        rate.is_undefined() || is_integer(&rate),
        "options.rate",
        "an integer",
    )?;
    let names = [option(options, "source")?, option(options, "target")?];
    for (value, name) in names.iter().zip(["options.source", "options.target"]) {
        if !value.is_undefined() {
            check_text(value, name)?;
        }
    }
    let progress = option(options, "progress")?;
    let is_right = progress.is_undefined() || is_function(&progress);
    check(is_right, "options.progress", "a function")?;
    let mut copy = Copy {
        source: source.clone(),
        path,
        rate: match &rate {
            Value::Number(rate) => rate.get().max(0.0) as u32,
            _ => 100,
        },
        progress,
        state: None,
        total: 0,
        first: 1,
    };
    js::async_function_start(|coroutine| async move {
        for name in names {
            if let Value::String(name) = name
                && name != *"main"
            {
                return Err(Problem::error(format!("unknown database {name}"))
                    .throw()
                    .into());
            }
        }
        loop {
            coroutine.await_value(next_turn()?).await?;
            if copy.go_on()? {
                return Ok(f64::from(copy.total).into());
            }
        }
    })
}
