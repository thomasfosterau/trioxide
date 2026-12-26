//! Cyclic Module Records (ECMA-262 §16.2.1.6), for programs that load modules with `import()`.
//!
//! A program without `import()` runs its modules in the order the compiler worked out, and
//! needs no records.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    pin::Pin,
    rc::Rc,
    sync::OnceLock,
    thread::LocalKey,
};

use crate::{
    Attributes, Binding, Completion, Coroutine, JsString, ModuleBinding as _, Object, PropertyKey,
    StatementCompletion, Throw, Value, async_function_start, builtins::Slots, promise,
};

/// A module's code, once it is called.
pub type ModuleEvaluation = Pin<Box<dyn Future<Output = StatementCompletion>>>;

/// A module that other modules can load while the program runs.
#[derive(Debug)]
pub struct ModuleRecord {
    /// `InitializeEnvironment`: creates the module's functions.
    pub instantiate: fn(),
    /// `ExecuteModule`.
    pub evaluate: fn(Coroutine) -> ModuleEvaluation,
    /// The modules it imports, in order.
    pub requests: &'static [&'static LocalKey<ModuleRecord>],
    /// Its `[[Status]]`.
    pub status: RefCell<ModuleStatus>,
}

/// The `[[Status]]` of a [`ModuleRecord`].
#[derive(Debug, Clone, Default)]
pub enum ModuleStatus {
    /// Nothing has asked for the module yet.
    #[default]
    Unlinked,
    /// Its functions exist but it hasn't run.
    Linked,
    /// It is running, or is about to; the promise settles once it is done.
    Evaluating(Object),
    /// It has run, or it threw.
    Evaluated(Completion<()>),
}

type Module = &'static LocalKey<ModuleRecord>;

fn status(module: Module) -> ModuleStatus {
    module.with(|record| record.status.borrow().clone())
}

fn set_status(module: Module, status: ModuleStatus) {
    module.with(|record| record.status.replace(status));
}

fn requests(module: Module) -> &'static [Module] {
    module.with(|record| record.requests)
}

/// A module's `LocalKey` is a constant, which can have several addresses. Its record has one.
fn is_same(a: Module, b: Module) -> bool {
    a.with(|a| b.with(|b| std::ptr::eq(a, b)))
}

/// `Link`.
fn link(module: Module) {
    if !matches!(status(module), ModuleStatus::Unlinked) {
        return;
    }
    set_status(module, ModuleStatus::Linked);
    for request in requests(module) {
        link(request);
    }
    (module.with(|record| record.instantiate))();
}

/// The modules to run before and including `module`, in order, and the promises of the ones
/// already running.
fn collect(
    module: Module,
    order: &mut Vec<Module>,
    seen: &mut Vec<Module>,
    running: &mut Vec<Object>,
) -> Completion<()> {
    if seen.iter().any(|other| is_same(module, other)) {
        return Ok(());
    }
    seen.push(module);
    match status(module) {
        ModuleStatus::Evaluated(completion) => return completion,
        ModuleStatus::Evaluating(promise) => {
            running.push(promise);
            return Ok(());
        }
        ModuleStatus::Unlinked | ModuleStatus::Linked => {}
    }
    for request in requests(module) {
        collect(request, order, seen, running)?;
    }
    order.push(module);
    Ok(())
}

fn depends_on(module: Module, on: Module, seen: &mut Vec<Module>) -> bool {
    if is_same(module, on) {
        return true;
    }
    if seen.iter().any(|other| is_same(module, other)) {
        return false;
    }
    seen.push(module);
    requests(module)
        .iter()
        .any(|request| depends_on(request, on, seen))
}

/// `Link` and `Evaluate`: runs a module after those it imports, unless they have run already.
pub async fn evaluate_module(coroutine: &Coroutine, module: Module) -> StatementCompletion {
    link(module);
    let mut order = Vec::new();
    let mut running = Vec::new();
    collect(module, &mut order, &mut Vec::new(), &mut running)?;
    let done = promise::new_promise();
    promise::mark_handled(&done);
    for module in &order {
        set_status(module, ModuleStatus::Evaluating(done.clone()));
    }
    for promise in running {
        coroutine.await_value(promise.into()).await?;
    }
    for (index, &current) in order.iter().enumerate() {
        let evaluate = current.with(|record| record.evaluate);
        let result = evaluate(coroutine.clone()).await;
        let Err(abrupt) = result else {
            set_status(current, ModuleStatus::Evaluated(Ok(())));
            continue;
        };
        if let crate::Abrupt::Throw(value) = &abrupt {
            for other in &order[index..] {
                set_status(
                    other,
                    if depends_on(other, current, &mut Vec::new()) {
                        ModuleStatus::Evaluated(Err(Throw::new(value.clone())))
                    } else {
                        ModuleStatus::Linked
                    },
                );
            }
            promise::reject_promise(&done, value.clone());
        }
        return Err(abrupt);
    }
    promise::fulfill_promise(&done, Value::Undefined);
    Ok(())
}

/// `import(…)` of a module of the program: `HostLoadImportedModule` and
/// `ContinueDynamicImport`.
pub fn import_module(module: Module, namespace: fn() -> Value) -> Completion {
    async_function_start(move |coroutine| async move {
        // Hosts load modules later, even those they have.
        coroutine.await_value(Value::Undefined).await?;
        evaluate_module(&coroutine, module).await?;
        coroutine.await_value(Value::Undefined).await?;
        Ok(namespace())
    })
}

/// `require` of an ES module that has no top-level `await`, like those it imports: runs it now, unless
/// it has run already.
pub fn require_module(module: Module, namespace: fn() -> Value) -> Completion {
    let result = Rc::new(RefCell::new(None));
    let kept = Rc::clone(&result);
    async_function_start(move |coroutine| async move {
        let evaluated = evaluate_module(&coroutine, module).await;
        kept.replace(Some(match evaluated {
            Err(crate::Abrupt::Throw(value)) => Err(Throw::new(value)),
            _ => Ok(()),
        }));
        Ok(Value::Undefined)
    })?;
    let result = result.take();
    // Otherwise it's already running, and requires itself through others.
    result.unwrap_or_else(|| {
        Err(crate::error::with_code(
            crate::type_error("Cannot require() ES Module in a cycle."),
            "ERR_REQUIRE_CYCLE_MODULE",
        ))
    })?;
    Ok(namespace())
}

/// `require` of an ES module that has to wait for something.
pub fn require_async_module() -> Completion {
    Err(crate::error::with_code(
        crate::error::error(
            "require() cannot be used on an ESM graph with top-level await. Use import() instead.",
        ),
        "ERR_REQUIRE_ASYNC_MODULE",
    ))
}

/// A module `import()` may load: its specifier, its record and what makes its namespace.
pub type KnownModule = (&'static str, Module, fn() -> Value);

/// `import(…)` of a specifier that isn't a constant: one of the modules that `known` lists.
pub fn import_call(specifier: &Value, known: &[KnownModule]) -> Completion {
    let specifier = crate::to_string(specifier);
    let found = specifier.map(|specifier| {
        let module = known.iter().find(|(name, ..)| specifier == **name);
        (specifier, module)
    });
    match found {
        Ok((_, Some(&(_, module, namespace)))) => import_module(module, namespace),
        Ok((specifier, None)) => reject(not_found(&specifier)),
        Err(error) => reject(error),
    }
}

fn reject(error: Throw) -> Completion {
    async_function_start(move |_| async move { Err(error.into()) })
}

fn not_found(specifier: &JsString) -> Throw {
    let error = crate::error::error(&format!(
        "Cannot find module '{specifier}': it isn't part of the compiled program"
    ));
    crate::error::with_code(error, "ERR_MODULE_NOT_FOUND")
}

/// Where a module is at run time, which is relative to the executable, given where its source was
/// relative to the program's.
fn file_of(path: &str) -> PathBuf {
    let mut file = std::env::current_exe().unwrap_or_default();
    file.pop();
    for part in path.split('/') {
        if part == ".." {
            file.pop();
        } else {
            file.push(part);
        }
    }
    file
}

/// The module that the program has for a file. What JavaScript calls `a.js` may have been `a.ts`.
pub(crate) fn find_file(modules: ProcessModules, path: &str) -> Completion<Module> {
    let is_script = |own: &Path| {
        let script = match own.extension().and_then(|extension| extension.to_str()) {
            Some("ts" | "tsx" | "jsx") => own.with_extension("js"),
            Some("mts") => own.with_extension("mjs"),
            Some("cts") => own.with_extension("cjs"),
            _ => return false,
        };
        script == Path::new(path)
    };
    let find = |test: &dyn Fn(&Path) -> bool| modules.iter().find(|(own, _)| test(&file_of(own)));
    let is_program = std::env::current_exe().is_ok_and(|own| own == Path::new(path));
    let found = find(&|own| own == Path::new(path))
        .or_else(|| find(&is_script))
        // `process.argv[1]`, say.
        .or_else(|| modules.first().filter(|_| is_program));
    found.map(|(_, module)| *module).ok_or_else(|| {
        let error = crate::error::error(&format!(
            "Cannot find module '{path}': it isn't part of the compiled program"
        ));
        if let Value::Object(object) = error.value() {
            object.define("code", "MODULE_NOT_FOUND".into(), Attributes::ALL);
            let stack = crate::create_array_from_list([]);
            object.define("requireStack", stack.into(), Attributes::ALL);
        }
        error
    })
}

/// The modules that a process of the program can run, by their paths relative to the program's. The
/// first is the program's own.
type ProcessModules = &'static [(&'static str, Module)];
static PROCESS_MODULES: OnceLock<ProcessModules> = OnceLock::new();

/// Set where the program runs itself to run one of its modules (`fork`): how many arguments come
/// before the module's path.
pub(crate) const PROCESS_VARIABLE: &str = "TRIOXIDE_MODULE";

/// The arguments of the process, as `process.argv` has them.
pub(crate) fn process_arguments() -> Vec<String> {
    let mut own: Vec<String> = std::env::args().collect();
    let skipped = std::env::var(PROCESS_VARIABLE).ok();
    let skipped = skipped.and_then(|count| count.parse::<usize>().ok());
    match skipped {
        Some(skipped) if skipped + 1 < own.len() => {
            own.drain(1..=skipped);
            let path = std::path::absolute(&own[1]).unwrap_or_default();
            own[1] = path.to_string_lossy().into_owned();
        }
        _ => {
            // The executable is both the runtime and the script.
            let program = own.first().cloned();
            own.splice(0..0, program);
        }
    }
    own
}

/// The module that this process is to run.
pub fn process_module(modules: ProcessModules) -> Completion<Module> {
    let _ = PROCESS_MODULES.set(modules);
    if std::env::var_os(PROCESS_VARIABLE).is_none() {
        return Ok(modules[0].1);
    }
    let path = process_arguments().swap_remove(1);
    find_file(modules, &path)
}

/// Whether a process of the program can run the module at `path`.
pub fn has_process_module(path: &str) -> bool {
    let modules = PROCESS_MODULES.get();
    modules.is_some_and(|modules| find_file(modules, path).is_ok())
}

/// `import.meta`. `path` is where the module's source was, relative to the program's.
pub fn import_meta(cell: &'static LocalKey<Binding>, path: &str) -> Value {
    if cell.value().is_undefined() {
        let file = file_of(path);
        let text = file.to_string_lossy();
        let mut url = String::from("file://");
        for byte in text.bytes() {
            if byte.is_ascii_alphanumeric() || b"/-_.!~*'()@:$&+,;=".contains(&byte) {
                url.push(byte.into());
            } else {
                url.push_str(&format!("%{byte:02X}"));
            }
        }
        let meta = Object::with_slots(None, Slots::Ordinary);
        let directory = file.parent().unwrap_or(&file).to_string_lossy();
        for (name, value) in [
            ("dirname", directory.as_ref()),
            ("filename", text.as_ref()),
            ("url", url.as_str()),
        ] {
            meta.define(PropertyKey::from(name), value.into(), Attributes::ALL);
        }
        cell.initialize(meta.into());
    }
    cell.value()
}

/// Declares a module's [`ModuleRecord`].
#[macro_export]
macro_rules! module_record {
    ($name:ident, [$($request:path),* $(,)?], $evaluate:expr) => {
        ::std::thread_local! {
            /// The module's record.
            pub static $name: $crate::ModuleRecord = $crate::ModuleRecord {
                instantiate,
                evaluate: $evaluate,
                requests: &[$(&$request),*],
                status: ::std::default::Default::default(),
            };
        }
    };
}
