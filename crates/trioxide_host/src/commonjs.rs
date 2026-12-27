//! `CommonJS` modules. The compiler makes an ES module of each file, which gives its code to
//! `define` as the function that Node would wrap it in. `require` runs that once it's needed, so
//! this is what decides the order.

mod resolve;

use std::{cell::RefCell, collections::HashMap};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, Object, PrivateName, Value,
};

#[cfg(feature = "module")]
pub(crate) use self::resolve::is_absolute;
use self::resolve::{directory_of, resolve_path};
use crate::{
    access::{call, get, put},
    common::{closure, made_by, object, own, process},
    errors::{check_string, invalid_value},
    optional,
};

/// The modules of Node's that are found with or without `node:`.
const PUBLIC: &[&str] = &[
    "_http_agent",
    "_http_client",
    "_http_common",
    "_http_incoming",
    "_http_outgoing",
    "_http_server",
    "_stream_duplex",
    "_stream_passthrough",
    "_stream_readable",
    "_stream_transform",
    "_stream_wrap",
    "_stream_writable",
    "_tls_common",
    "_tls_wrap",
    "assert",
    "assert/strict",
    "async_hooks",
    "buffer",
    "child_process",
    "cluster",
    "console",
    "constants",
    "crypto",
    "dgram",
    "diagnostics_channel",
    "dns",
    "dns/promises",
    "domain",
    "events",
    "fs",
    "fs/promises",
    "http",
    "http2",
    "https",
    "inspector",
    "inspector/promises",
    "module",
    "net",
    "os",
    "path",
    "path/posix",
    "path/win32",
    "perf_hooks",
    "process",
    "punycode",
    "querystring",
    "readline",
    "readline/promises",
    "repl",
    "stream",
    "stream/consumers",
    "stream/promises",
    "stream/web",
    "string_decoder",
    "sys",
    "timers",
    "timers/promises",
    "tls",
    "trace_events",
    "tty",
    "url",
    "util",
    "util/types",
    "v8",
    "vm",
    "wasi",
    "worker_threads",
    "zlib",
];
/// Those that are only found with `node:`.
const PREFIXED: [&str; 4] = ["sea", "sqlite", "test", "test/reporters"];

/// What a file requires with constant specifiers: `{ request: () => file }` for those of
/// `CommonJS`, and `{ request: [path, () => exports] }` for ES modules.
struct Links {
    filename: String,
    wrapped: Value,
    modules: Value,
}

#[derive(Default)]
struct Program {
    /// The files of the program by their paths: `{ filename, code, exports }`, with the code of
    /// each, or a function that returns the exports of an ES module.
    files: HashMap<String, Value>,
    links: Vec<Links>,
    /// Where in the list the links of a file are.
    linked: HashMap<String, usize>,
    main: Value,
}

thread_local! {
    static PROGRAM: RefCell<Program> = RefCell::default();
    static PARENT: PrivateName = PrivateName::new("parent");
}

fn file(path: &str) -> Option<Value> {
    PROGRAM.with_borrow(|program| program.files.get(path).cloned())
}

fn has_file(path: &str) -> bool {
    PROGRAM.with_borrow(|program| program.files.contains_key(path))
}

fn add_file(path: String, code: Value, exports: Value) -> Value {
    let filename = Value::from(path.as_str());
    let file: Value = object([("filename", filename), ("code", code), ("exports", exports)]).into();
    PROGRAM.with_borrow_mut(|program| program.files.insert(path, file.clone()));
    file
}

fn text_of(value: &Value) -> Completion<String> {
    Ok(js::to_string(value)?.to_string())
}

fn parent_of(module: &Value) -> Value {
    let parent = |module: &Object| PARENT.with(|name| module.private_field(name));
    module.as_object().and_then(parent).unwrap_or_default()
}

fn set_parent(module: &Value, parent: Value) {
    if let Value::Object(module) = module {
        PARENT.with(|name| module.set_private_field(name, parent));
    }
}

fn is_known(name: &Value) -> bool {
    let Value::String(name) = name else {
        return false;
    };
    let name = name.to_string();
    match name.strip_prefix("node:") {
        Some(own) => PUBLIC.contains(&own) || PREFIXED.contains(&own),
        None => PUBLIC.contains(&&*name),
    }
}

#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn is_builtin(call: &Call<'_>) -> Completion {
    Ok(is_known(call.borrowed(0)).into())
}

fn adopt(parent: &Value, child: &Value) -> Completion<()> {
    if parent.is_nullish() {
        return Ok(());
    }
    let children = get!(parent, "children");
    if js::to_boolean(&children) && !js::to_boolean(&call!(&children, "includes", child.clone())) {
        call!(&children, "push", child.clone());
    }
    Ok(())
}

/// `Module(id, parent)`.
fn construct(call: &Call<'_>) -> Completion {
    let module = made_by(call, call.function)?;
    let id = match call.argument(0) {
        Value::Undefined => "".into(),
        id => id,
    };
    let parent = call.argument(1);
    put!(&module, "id", id.clone());
    check_string(&id, "path")?;
    put!(&module, "path", directory_of(&text_of(&id)?));
    put!(&module, "exports", Object::new());
    set_parent(&module, parent.clone());
    adopt(&parent, &module)?;
    put!(&module, "filename", Value::Null);
    put!(&module, "loaded", false);
    put!(&module, "children", js::create_array_from_list([]));
    Ok(module)
}

fn new_module(filename: &str, parent: &Value) -> Completion {
    let class = module_class()?.into();
    js::evaluate_new(&class, &[filename.into(), parent.clone()], "Module")
}

/// What `Module._extensions` has for each kind of file: runs it for a module.
fn run(call: &Call<'_>) -> Completion {
    let [module, filename] = [call.borrowed(0), call.borrowed(1)];
    let path = text_of(filename)?;
    let Some(file) = file(&path) else {
        return Err(not_part(&path));
    };
    let make = get!(&file, "exports");
    if js::to_boolean(&make) {
        let mut exports = js::call(&make, &Value::Undefined, &[])?;
        let whole = Value::from("module.exports");
        if js::object_has_own(&exports, &whole)? {
            exports = js::get_v(&exports, &js::to_property_key(&whole)?)?;
        }
        put!(module, "exports", exports);
        return Ok(Value::Undefined);
    }
    let filename = get!(&file, "filename");
    let directory = directory_of(&text_of(&filename)?).into();
    let exports = get!(module, "exports");
    let given = [
        exports.clone(),
        make_require(module)?,
        module.clone(),
        filename,
        directory,
    ];
    js::call(&get!(&file, "code"), &exports, &given)?;
    Ok(Value::Undefined)
}

#[cold]
fn not_part(request: &str) -> js::Throw {
    let message = format!("Cannot find module '{request}': it isn't part of the compiled program");
    let error = js::error_object(ErrorKind::Error, &message);
    error.define_value("code", "MODULE_NOT_FOUND", Attributes::ALL);
    js::Throw::new(error.into())
}

/// The `require` of a module.
pub(crate) fn make_require(module: &Value) -> Completion {
    let class = Value::from(module_class()?);
    let require = closure("require", [module], |call| {
        let [module] = call.values();
        Ok(call!(module, "require", call.argument(0)))
    });
    let resolve = closure("resolve", [module, &class], |call| {
        let [module, class] = call.values();
        let request = call.borrowed(0);
        check_string(request, "request")?;
        let (request, options) = (request.clone(), call.argument(1));
        let resolved = call!(
            class,
            "_resolveFilename",
            request,
            module.clone(),
            false,
            options
        );
        Ok(resolved)
    });
    let paths = closure("paths", [module], |call| {
        let [module] = call.values();
        check_string(call.borrowed(0), "request")?;
        resolve::lookup_paths(call.borrowed(0), module)
    });
    put!(&resolve, "paths", paths);
    put!(&require, "resolve", resolve);
    let main = PROGRAM.with_borrow(|program| program.main.clone());
    put!(&require, "main", main);
    put!(&require, "extensions", get!(&class, "_extensions"));
    put!(&require, "cache", get!(&class, "_cache"));
    Ok(require)
}

fn place(module: &Value, filename: &str) -> Completion<()> {
    put!(module, "filename", filename);
    let paths = resolve::node_module_paths(&directory_of(filename))?;
    put!(module, "paths", paths);
    Ok(())
}

/// `module.load(filename)`.
fn load_file(call: &Call<'_>) -> Completion {
    let module = call.this;
    let filename = text_of(call.borrowed(0))?;
    place(module, &filename)?;
    let extensions = get!(&module_class()?.into(), "_extensions");
    let name = filename.rsplit('/').next().unwrap_or_default();
    let extension = name.rfind('.').filter(|at| at + 1 < name.len());
    let extension = extension.map_or(".js", |at| &name[at..]);
    let mut code = js::get_v(&extensions, &extension.into())?;
    if code.is_nullish() {
        code = get!(&extensions, ".js");
    }
    js::call(&code, &extensions, &[module.clone(), filename.into()])?;
    put!(module, "loaded", true);
    Ok(Value::Undefined)
}

/// `module.require(id)`.
fn require(call: &Call<'_>) -> Completion {
    let id = call.borrowed(0);
    check_string(id, "id")?;
    if js::is_text(id, "") {
        return Err(invalid_value("id", id, "must be a non-empty string"));
    }
    let class = module_class()?.into();
    Ok(call!(&class, "_load", id.clone(), call.this.clone(), false))
}

fn start_with(module: &Value) -> Completion<()> {
    PROGRAM.with_borrow_mut(|program| program.main = module.clone());
    js::begin_with_ticks();
    put!(&process()?, "mainModule", module.clone());
    put!(module, "id", ".");
    Ok(())
}

/// `Module._load(request, parent, isMain)`.
fn load(call: &Call<'_>) -> Completion {
    let [given, parent, is_main] = [call.borrowed(0), call.borrowed(1), call.borrowed(2)];
    let request = text_of(given)?;
    let name = request.strip_prefix("node:");
    let built_in = js::map_get(
        &optional::built_in_modules()?,
        &name.unwrap_or(&request).into(),
    );
    if let Some(module) = built_in
        && (name.is_some() || is_known(given))
    {
        return Ok(module);
    }
    if name.is_some() {
        let message = format!("No such built-in module: {request}");
        let code = "ERR_UNKNOWN_BUILTIN_MODULE";
        return Err(js::coded_error(ErrorKind::Error, code, &message));
    }
    let class = module_class()?.into();
    let (parent, is_main) = (parent.clone(), is_main.clone());
    let filename = call!(
        &class,
        "_resolveFilename",
        given.clone(),
        parent.clone(),
        is_main.clone()
    );
    let cache = get!(&class, "_cache");
    let key = js::to_property_key(&filename)?;
    let cached = js::get_v(&cache, &key)?;
    if js::to_boolean(&cached) {
        adopt(&parent, &cached)?;
        return Ok(get!(&cached, "exports"));
    }
    let filename = text_of(&filename)?;
    if !has_file(&filename) {
        // A module of Node's that isn't in the program.
        return Err(not_part(&request));
    }
    let module = new_module(&filename, &parent)?;
    if js::to_boolean(&is_main) {
        start_with(&module)?;
    }
    js::put_value(&cache, &key, module.clone())?;
    let method = js::Method::member(&module, js::site!("load"))?;
    if let Err(error) = method.call(&[filename.into()], "module.load") {
        js::delete_property(&cache, &key)?;
        if !parent.is_nullish() {
            let children = get!(&parent, "children");
            if !children.is_nullish() {
                let index = call!(&children, "indexOf", module.clone());
                if !js::is_strictly_equal(&index, -1.0) {
                    call!(&children, "splice", index, 1);
                }
            }
        }
        return Err(error);
    }
    Ok(get!(&module, "exports"))
}

/// `Module`.
pub(crate) fn module_class() -> Completion<Object> {
    Ok(crate::exports!({
        let (class, prototype) = js::native_class("Module", 0, None, construct)?;
        prototype.define_accessor(
            "parent",
            |call| Ok(parent_of(call.this)),
            Some(|call| {
                set_parent(call.this, call.argument(0));
                Ok(Value::Undefined)
            }),
            Attributes::CONFIGURABLE,
        );
        prototype.define_functions(&[("load", 1, load_file), ("require", 1, require)]);
        let names = PUBLIC.iter().map(|&name| Value::from(name));
        let names = js::create_array_from_list(names.collect::<Vec<_>>());
        let extensions = Object::create(None);
        extensions.define_functions(&[(".js", 2, run), (".json", 2, run)]);
        class.define_value("builtinModules", names, Attributes::ALL);
        class.define_functions(&[("isBuiltin", 1, is_builtin)]);
        class.define_value("_cache", Object::create(None), Attributes::ALL);
        class.define_value("Module", &class, Attributes::ALL);
        class.define_value("_extensions", extensions, Attributes::ALL);
        class.define_functions(&[
            ("_nodeModulePaths", 1, |call| {
                let path = js::to_string(call.borrowed(0))?.to_string();
                resolve::node_module_paths(&path)
            }),
            ("_resolveLookupPaths", 2, |call| {
                resolve::lookup_paths(call.borrowed(0), call.borrowed(1))
            }),
            ("_resolveFilename", 4, resolve::resolve_filename),
            ("_load", 3, load),
        ]);
        class
    }))
}

/// The names and values of what the compiler wrote as an object.
fn entries_of(object: &Value) -> Completion<Vec<(Value, Value)>> {
    let Value::Object(own) = object else {
        return Ok(Vec::new());
    };
    let keys = own.own_property_keys()?.into_iter();
    keys.map(|key| Ok((key.to_value(), js::get_v(object, &key)?)))
        .collect()
}

/// `link(filename, wrapped, modules, names)`: tells what the file at `filename` requires: files,
/// ES modules with their exports, and Node's modules.
fn link(call: &Call<'_>) -> Completion {
    let filename = text_of(call.borrowed(0))?;
    let [wrapped, modules, names] = [1, 2, 3].map(|index| call.argument(index));
    let directory = directory_of(&filename);
    for (_, module) in entries_of(&modules)? {
        let path = text_of(&js::get_element(&module, 0.0)?)?;
        let own = resolve_path(&[&directory, &path])?;
        if !has_file(&own) {
            add_file(own, Value::Undefined, js::get_element(&module, 1.0)?);
        }
    }
    let links = Links {
        filename: filename.clone(),
        wrapped,
        modules,
    };
    PROGRAM.with_borrow_mut(|program| {
        if let Some(&at) = program.linked.get(&filename) {
            program.links[at] = links;
        } else {
            program.linked.insert(filename, program.links.len());
            program.links.push(links);
        }
    });
    let built_in = optional::built_in_modules()?;
    for (name, make) in entries_of(&names)? {
        let module = js::call(&make, &Value::Undefined, &[])?;
        if !module.is_undefined() {
            call!(&built_in, "set", name, module);
        }
    }
    Ok(Value::Undefined)
}

/// `define(filename, wrapped, modules, names, code)`: registers the code of a file.
fn define(call: &Call<'_>) -> Completion {
    link(call)?;
    let filename = text_of(call.borrowed(0))?;
    Ok(add_file(filename, call.argument(4), Value::Undefined))
}

/// `enter(filename, wrapped, modules, names)`: what the file that the program starts with has, if
/// its code is that of an ES module.
fn enter(call: &Call<'_>) -> Completion {
    link(call)?;
    let filename = text_of(call.borrowed(0))?;
    if !has_file(&filename) {
        add_file(filename.clone(), Value::Undefined, Value::Undefined);
    }
    let module = new_module(&filename, &Value::Null)?;
    start_with(&module)?;
    let cache = get!(&module_class()?.into(), "_cache");
    let key = js::to_property_key(&Value::from(filename.as_str()))?;
    js::put_value(&cache, &key, module.clone())?;
    place(&module, &filename)?;
    let finish = closure("finish", [&module], |call| {
        let [module] = call.values();
        put!(module, "loaded", true);
        Ok(get!(module, "exports"))
    });
    let own = object([
        ("exports", get!(&module, "exports")),
        ("require", make_require(&module)?),
        ("module", module),
        ("__dirname", directory_of(&filename).into()),
        ("__filename", filename.into()),
        ("finish", finish),
    ]);
    Ok(own.into())
}

/// `evaluate(file, isMain)`: runs a file that an ES module imports, or that the program starts
/// with.
fn evaluate(call: &Call<'_>) -> Completion {
    let filename = get!(call.borrowed(0), "filename");
    let is_main = call.argument(1);
    let parent = if js::to_boolean(&is_main) {
        Value::Null
    } else {
        Value::Undefined
    };
    let class = module_class()?.into();
    Ok(call!(&class, "_load", filename, parent, is_main))
}

/// `pick(exports, name)`: what an ES module gets for a name that it imports from a file.
fn pick(call: &Call<'_>) -> Completion {
    let exports = call.borrowed(0);
    if !matches!(exports, Value::Object(_)) {
        return Ok(Value::Undefined);
    }
    own(exports, &text_of(call.borrowed(1))?)
}

/// `internal/commonjs`.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        let own = Object::new();
        own.define_functions(&[
            ("define", 5, define),
            ("enter", 4, enter),
            ("evaluate", 2, evaluate),
            ("link", 4, link),
            ("pick", 2, pick),
        ]);
        own
    });
    Ok(made.into())
}
