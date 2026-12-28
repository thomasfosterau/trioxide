//! Cyclic Module Records (ECMA-262 §16.2.1.6), for programs whose modules can run in more than one
//! order: they load some with `import()`, defer some, or have some that don't wait for others with
//! top-level `await`.
//!
//! Any other program runs its modules in the order the compiler worked out, and needs no records.

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    pin::Pin,
    rc::Rc,
    sync::OnceLock,
    thread::LocalKey,
};

use crate::{
    Abrupt, Attributes, Binding, Completion, Coroutine, JsString, ModuleBinding as _, Object,
    PropertyKey, StatementCompletion, Throw, Value, async_function_start, builtins::Slots, key,
    promise,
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
    /// `[[HasTLA]]`: whether it uses `await` outside functions.
    pub has_await: bool,
    /// Its `[[RequestedModules]]`: the modules it imports, in order.
    pub requests: &'static [ModuleRequest],
    /// What changes as it is linked and evaluated.
    pub state: RefCell<ModuleState>,
}

/// A module that another one imports.
#[derive(Debug, Clone, Copy)]
pub enum ModuleRequest {
    /// Runs before the module that imports it.
    Evaluation(Module),
    /// `import defer`: runs once something uses its namespace object.
    Deferred(Module),
}

impl ModuleRequest {
    fn module(self) -> Module {
        match self {
            Self::Evaluation(module) | Self::Deferred(module) => module,
        }
    }
}

/// The fields of a Cyclic Module Record that change.
#[derive(Debug, Default)]
pub struct ModuleState {
    status: Status,
    /// `[[EvaluationError]]`.
    error: Option<Value>,
    /// `[[DFSAncestorIndex]]`.
    ancestor: usize,
    /// `[[CycleRoot]]`.
    root: Option<Module>,
    /// `[[AsyncEvaluationOrder]]`.
    order: Order,
    /// `[[TopLevelCapability]]`'s promise.
    promise: Option<Object>,
    /// `[[AsyncParentModules]]`.
    parents: Vec<Module>,
    /// `[[PendingAsyncDependencies]]`.
    pending: usize,
}

/// The `[[Status]]` of a [`ModuleRecord`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Status {
    /// Nothing has asked for the module yet.
    #[default]
    Unlinked,
    /// Its functions exist but it hasn't run.
    Linked,
    Evaluating,
    /// It waits, or modules that it depends on do.
    EvaluatingAsync,
    /// It has run, or it threw.
    Evaluated,
}

/// An `[[AsyncEvaluationOrder]]`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Order {
    #[default]
    Unset,
    At(usize),
    Done,
}

type Module = &'static LocalKey<ModuleRecord>;

fn status(module: Module) -> Status {
    module.with(|record| record.state.borrow().status)
}

fn change<T>(module: Module, change: impl FnOnce(&mut ModuleState) -> T) -> T {
    module.with(|record| change(&mut record.state.borrow_mut()))
}

fn error_of(module: Module) -> Option<Value> {
    change(module, |state| state.error.clone())
}

fn has_await(module: Module) -> bool {
    module.with(|record| record.has_await)
}

fn requests(module: Module) -> &'static [ModuleRequest] {
    module.with(|record| record.requests)
}

/// A module's `LocalKey` is a constant, which can have several addresses. Its record has one.
fn is_same(a: Module, b: Module) -> bool {
    a.with(|a| b.with(|b| std::ptr::eq(a, b)))
}

/// `IsModuleSCCEvaluated`: whether a module has run, and so have all those that it forms a cycle
/// with.
fn is_evaluated(module: Module) -> bool {
    let root = change(module, |state| state.root).unwrap_or(module);
    status(root) == Status::Evaluated
}

fn has(modules: &[Module], module: Module) -> bool {
    modules.iter().any(|other| is_same(module, other))
}

/// `Link`.
fn link(module: Module) {
    if status(module) != Status::Unlinked {
        return;
    }
    change(module, |state| state.status = Status::Linked);
    for request in requests(module) {
        link(request.module());
    }
    (module.with(|record| record.instantiate))();
}

/// `Evaluate`: runs a module after those it imports, unless they have run already. Gives the promise
/// for when all of that is done.
fn evaluate(module: Module) -> Object {
    let module = match status(module) {
        Status::EvaluatingAsync | Status::Evaluated => {
            change(module, |state| state.root).unwrap_or(module)
        }
        _ => module,
    };
    if let Some(promise) = change(module, |state| state.promise.clone()) {
        return promise;
    }
    let promise = promise::new_promise();
    change(module, |state| state.promise = Some(promise.clone()));
    let mut stack = Vec::new();
    match evaluate_inner(module, &mut stack, 0) {
        Ok(_) => {
            if !matches!(change(module, |state| state.order), Order::At(_)) {
                promise::fulfill_promise(&promise, Value::Undefined);
            }
        }
        Err(error) => {
            let error = error.into_value();
            for module in stack {
                change(module, |state| {
                    state.status = Status::Evaluated;
                    state.error = Some(error.clone());
                });
            }
            promise::reject_promise(&promise, error);
        }
    }
    promise
}

/// `InnerModuleEvaluation`.
fn evaluate_inner(module: Module, stack: &mut Vec<Module>, mut index: usize) -> Completion<usize> {
    match status(module) {
        Status::EvaluatingAsync | Status::Evaluated => {
            return error_of(module).map_or(Ok(index), |error| Err(Throw::new(error)));
        }
        Status::Evaluating => return Ok(index),
        Status::Unlinked | Status::Linked => {}
    }
    let own_index = index;
    change(module, |state| {
        state.status = Status::Evaluating;
        state.ancestor = own_index;
        state.pending = 0;
    });
    index += 1;
    stack.push(module);
    let mut needed: Vec<Module> = Vec::new();
    for request in requests(module) {
        match request {
            ModuleRequest::Evaluation(request) if has(&needed, request) => {}
            ModuleRequest::Evaluation(request) => needed.push(request),
            ModuleRequest::Deferred(request) => {
                let mut waiting = Vec::new();
                gather_async_dependencies(request, &mut Vec::new(), &mut waiting);
                for module in waiting {
                    if !has(&needed, module) {
                        needed.push(module);
                    }
                }
            }
        }
    }
    for mut needed in needed {
        index = evaluate_inner(needed, stack, index)?;
        if status(needed) == Status::Evaluating {
            let ancestor = change(needed, |state| state.ancestor);
            change(module, |state| {
                state.ancestor = state.ancestor.min(ancestor);
            });
        } else {
            needed = change(needed, |state| state.root).unwrap_or(needed);
            if let Some(error) = error_of(needed) {
                return Err(Throw::new(error));
            }
        }
        let waits = change(needed, |state| {
            let waits = matches!(state.order, Order::At(_));
            if waits {
                state.parents.push(module);
            }
            waits
        });
        if waits {
            change(module, |state| state.pending += 1);
        }
    }
    let pending = change(module, |state| state.pending);
    if pending > 0 || has_await(module) {
        thread_local! {
            static NEXT: Cell<usize> = const { Cell::new(0) };
        }
        change(module, |state| {
            state.order = Order::At(NEXT.replace(NEXT.get() + 1));
        });
        if pending == 0 {
            execute_async(module);
        }
    } else {
        execute(module)?;
    }
    if change(module, |state| state.ancestor) == own_index {
        while let Some(member) = stack.pop() {
            change(member, |state| {
                state.status = if state.order == Order::Unset {
                    Status::Evaluated
                } else {
                    Status::EvaluatingAsync
                };
                state.root = Some(module);
            });
            if is_same(member, module) {
                break;
            }
        }
    }
    Ok(index)
}

/// `ExecuteModule`, of a module without `await`.
fn execute(module: Module) -> Completion<()> {
    let result = Rc::new(RefCell::new(Ok(())));
    let kept = Rc::clone(&result);
    let evaluate = module.with(|record| record.evaluate);
    async_function_start(move |coroutine| async move {
        if let Err(Abrupt::Throw(value)) = evaluate(coroutine).await {
            *kept.borrow_mut() = Err(Throw::new(value));
        }
        Ok(Value::Undefined)
    })?;
    result.replace(Ok(()))
}

/// `ExecuteAsyncModule`.
fn execute_async(module: Module) {
    let evaluate = module.with(|record| record.evaluate);
    let done = async_function_start(move |coroutine| async move {
        evaluate(coroutine).await?;
        Ok(Value::Undefined)
    });
    let Ok(Value::Object(done)) = done else {
        return;
    };
    promise::then_native(&done, move |completion| match completion {
        Ok(_) => fulfilled(module),
        Err(error) => rejected(module, &error.into_value()),
    });
}

/// Marks a module as done, and says so to those that wait for its promise.
fn finish(module: Module, error: Option<&Value>) {
    change(module, |state| {
        state.status = Status::Evaluated;
        state.order = Order::Done;
        state.error = error.cloned();
    });
}

fn settle(module: Module, error: Option<&Value>) {
    if let Some(promise) = change(module, |state| state.promise.clone()) {
        match error {
            None => promise::fulfill_promise(&promise, Value::Undefined),
            Some(error) => promise::reject_promise(&promise, error.clone()),
        }
    }
}

/// `AsyncModuleExecutionFulfilled`.
fn fulfilled(module: Module) {
    if status(module) == Status::Evaluated {
        return;
    }
    finish(module, None);
    settle(module, None);
    let mut ready = Vec::new();
    gather_available_ancestors(module, &mut ready);
    ready.sort_by_key(|module| change(module, |state| state.order));
    for module in ready {
        if status(module) == Status::Evaluated {
            continue;
        }
        if has_await(module) {
            execute_async(module);
            continue;
        }
        match execute(module) {
            Ok(()) => {
                finish(module, None);
                settle(module, None);
            }
            Err(error) => rejected(module, &error.into_value()),
        }
    }
}

/// `GatherAvailableAncestors`.
fn gather_available_ancestors(module: Module, ready: &mut Vec<Module>) {
    for parent in change(module, |state| state.parents.clone()) {
        let root = change(parent, |state| state.root).unwrap_or(parent);
        if has(ready, parent) || error_of(root).is_some() {
            continue;
        }
        let pending = change(parent, |state| {
            state.pending = state.pending.saturating_sub(1);
            state.pending
        });
        if pending == 0 {
            ready.push(parent);
            if !has_await(parent) {
                gather_available_ancestors(parent, ready);
            }
        }
    }
}

/// `AsyncModuleExecutionRejected`.
fn rejected(module: Module, error: &Value) {
    if status(module) == Status::Evaluated {
        return;
    }
    finish(module, Some(error));
    settle(module, Some(error));
    for parent in change(module, |state| state.parents.clone()) {
        rejected(parent, error);
    }
}

/// `GatherAsynchronousTransitiveDependencies`: the modules with `await` that `module` needs, which
/// can't be deferred.
fn gather_async_dependencies(module: Module, seen: &mut Vec<Module>, found: &mut Vec<Module>) {
    if has(seen, module) {
        return;
    }
    seen.push(module);
    if status(module) == Status::Evaluating || is_evaluated(module) {
        return;
    }
    if has_await(module) {
        found.push(module);
        return;
    }
    for request in requests(module) {
        gather_async_dependencies(request.module(), seen, found);
    }
}

/// `ReadyForSyncExecution`.
fn is_ready(module: Module, seen: &mut Vec<Module>) -> bool {
    if has(seen, module) {
        return true;
    }
    seen.push(module);
    match status(module) {
        Status::Evaluated => is_evaluated(module),
        Status::Evaluating | Status::EvaluatingAsync => false,
        Status::Unlinked | Status::Linked => {
            let mut requests = requests(module).iter();
            !has_await(module) && requests.all(|request| is_ready(request.module(), seen))
        }
    }
}

/// `EvaluateModuleSync`, of a module that is [ready](is_ready).
fn evaluate_sync(module: Module) -> Completion<()> {
    promise::mark_handled(&evaluate(module));
    let root = change(module, |state| state.root).unwrap_or(module);
    error_of(root).map_or(Ok(()), |error| Err(Throw::new(error)))
}

/// Runs a module for the first use of its deferred namespace object.
pub(crate) fn evaluate_deferred(module: Module) -> Completion<()> {
    if !is_ready(module, &mut Vec::new()) {
        return Err(crate::type_error(
            "Cannot use a deferred module that is being evaluated",
        ));
    }
    evaluate_sync(module)
}

/// `Link` and `Evaluate`: runs a module after those it imports, unless they have run already.
pub async fn evaluate_module(coroutine: &Coroutine, module: Module) -> StatementCompletion {
    link(module);
    let promise = evaluate(module);
    if !promise::is_pending(&promise) {
        promise::mark_handled(&promise);
        let root = change(module, |state| state.root).unwrap_or(module);
        return error_of(root).map_or(Ok(()), |error| Err(Abrupt::Throw(error)));
    }
    coroutine.await_value(promise.into()).await?;
    Ok(())
}

/// `import(…)` of a module of the program: `HostLoadImportedModule` and
/// `ContinueDynamicImport`.
pub fn import_module(module: Module, namespace: fn() -> Value) -> Completion {
    async_function_start(move |coroutine| async move {
        // Hosts load modules later, even those they have.
        coroutine.await_value(Value::Undefined).await?;
        link(module);
        coroutine.await_value(evaluate(module).into()).await?;
        Ok(namespace())
    })
}

/// `import.defer(…)` of a module of the program: runs only what can't be deferred.
pub fn import_deferred_module(module: Module, namespace: fn() -> Value) -> Completion {
    async_function_start(move |coroutine| async move {
        coroutine.await_value(Value::Undefined).await?;
        link(module);
        let mut waiting = Vec::new();
        gather_async_dependencies(module, &mut Vec::new(), &mut waiting);
        let promises: Vec<Object> = waiting.into_iter().map(evaluate).collect();
        for promise in &promises {
            promise::mark_handled(promise);
        }
        if promises.is_empty() {
            coroutine.await_value(Value::Undefined).await?;
        }
        for promise in promises {
            coroutine.await_value(promise.into()).await?;
        }
        Ok(namespace())
    })
}

/// `require` of an ES module that has no top-level `await`, like those it imports: runs it now, unless
/// it has run already.
pub fn require_module(module: Module, namespace: fn() -> Value) -> Completion {
    link(module);
    // Otherwise it's already running, and requires itself through others.
    if !is_ready(module, &mut Vec::new()) {
        return Err(crate::error::with_code(
            crate::type_error("Cannot require() ES Module in a cycle."),
            "ERR_REQUIRE_CYCLE_MODULE",
        ));
    }
    evaluate_sync(module)?;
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

/// `import.source(…)` of a module of the program: what a module that isn't JavaScript exports as its
/// source. JavaScript has none.
pub fn import_module_source(module: Module, namespace: fn() -> Value) -> Completion {
    let name = PropertyKey::from("[[ModuleSource]]");
    async_function_start(move |coroutine| async move {
        coroutine.await_value(Value::Undefined).await?;
        let namespace = namespace();
        let object = namespace.as_object().expect("it is an object");
        if !object.has_property(&name)? {
            return Err(crate::error::syntax_error(
                "Source phase import object is not defined for the module",
            )
            .into());
        }
        link(module);
        coroutine.await_value(evaluate(module).into()).await?;
        Ok(object.get(&name, &namespace)?)
    })
}

/// The attribute `type` in the options of an `import(…)`.
fn import_type(options: &Value) -> Completion<Option<JsString>> {
    if options.is_undefined() {
        return Ok(None);
    }
    let Value::Object(options) = options else {
        return Err(crate::type_error(
            "The second argument of import() must be an object",
        ));
    };
    let attributes = match options.get(&key!("with"), &options.into())? {
        Value::Undefined => return Ok(None),
        Value::Object(attributes) => attributes,
        _ => {
            return Err(crate::type_error(
                "The 'options' argument of import() must be an object",
            ));
        }
    };
    let mut entries = Vec::new();
    for key in attributes.own_property_keys()? {
        if key.is_symbol() {
            continue;
        }
        let property = attributes.get_own_property(&key)?;
        if property.is_some_and(|it| it.attributes.enumerable) {
            entries.push((key.clone(), attributes.get(&key, &(&attributes).into())?));
        }
    }
    for (_, value) in &entries {
        if !matches!(value, Value::String(_)) {
            return Err(crate::type_error("Import attribute value must be a string"));
        }
    }
    let mut kind = None;
    for (key, value) in entries {
        let Value::String(value) = value else {
            continue;
        };
        if key != key!("type") || !["bytes", "json", "text"].iter().any(|it| value == **it) {
            let error = crate::type_error(&format!(
                "Import attribute \"{}\" with value \"{value}\" is not supported",
                key.to_js_string()
            ));
            let code = "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED";
            return Err(crate::error::with_code(error, code));
        }
        kind = Some(value);
    }
    Ok(kind)
}

/// `import(…)` of a specifier that isn't a constant, or with options: one of the modules that
/// `known` lists. `import` is [`import_module`], [`import_deferred_module`] or
/// [`import_module_source`].
pub fn import_call(
    specifier: &Value,
    options: Option<&Value>,
    known: &[KnownModule],
    import: fn(Module, fn() -> Value) -> Completion,
) -> Completion {
    let found = crate::to_string(specifier).and_then(|specifier| {
        let kind = options.map_or(Ok(None), import_type)?;
        let name = match kind {
            // As the compiler calls a module that isn't just the file.
            Some(kind) => format!("{kind}:{specifier}"),
            None => specifier.to_string(),
        };
        let module = known.iter().find(|(own, ..)| name == **own);
        Ok((specifier, module))
    });
    match found {
        Ok((_, Some(&(_, module, namespace)))) => import(module, namespace),
        Ok((specifier, None)) => reject(not_found(&specifier)),
        Err(error) => reject(error),
    }
}

thread_local! {
    /// The modules that code in texts may import.
    static REGISTERED: RefCell<Vec<KnownModule>> = const { RefCell::new(Vec::new()) };
}

/// Lets the code in a module's texts import these modules. Where several modules call different ones
/// the same, the last to run wins.
pub fn register_modules(modules: &[KnownModule]) {
    REGISTERED.with_borrow_mut(|registered| {
        registered
            .splice(..0, modules.iter().copied())
            .for_each(drop);
    });
}

/// `import(…)` in code from a text.
#[cfg(feature = "interpret")]
pub(crate) fn import_registered(specifier: &Value, options: Option<&Value>) -> Completion {
    let known = REGISTERED.with_borrow(Clone::clone);
    import_call(specifier, options, &known, import_module)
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
        let meta = Object::with_slots(None, Slots::ordinary());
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
    ($name:ident, $has_await:expr, [$($phase:ident $request:path),* $(,)?], $evaluate:expr) => {
        ::std::thread_local! {
            /// The module's record.
            pub static $name: $crate::ModuleRecord = $crate::ModuleRecord {
                instantiate,
                evaluate: $evaluate,
                has_await: $has_await,
                requests: &[$($crate::ModuleRequest::$phase(&$request)),*],
                state: ::std::default::Default::default(),
            };
        }
    };
}
