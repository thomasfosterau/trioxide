//! `node:module`, for programs whose modules are all known when they are compiled.

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Value};

use crate::{
    access::{call, get, put},
    commonjs,
    errors::invalid_value,
    file_url, optional,
};

const WRAPPER: [&str; 2] = [
    "(function (exports, require, module, __filename, __dirname) { ",
    "\n});",
];

/// The path of a file that is given as one or as a URL.
fn path_of_file(filename: &Value) -> Completion<String> {
    let text = |path: &Value| Ok(js::to_string(path)?.to_string());
    if file_url::is_url(filename)? {
        return text(&file_url::path_of(filename)?);
    }
    if let Value::String(name) = filename {
        let name = name.to_string();
        if commonjs::is_absolute(&name) {
            return Ok(name);
        }
        if name.starts_with("file:") {
            let class = crate::url::url_class()?;
            if js::to_boolean(&call!(&class, "canParse", filename.clone())) {
                let url = js::evaluate_new(&class, std::slice::from_ref(filename), "URL")?;
                return text(&file_url::path_of(&url)?);
            }
        }
    }
    let reason = "must be a file URL object, file URL string, or absolute path string";
    Err(invalid_value("filename", filename, reason))
}

fn create_require(call: &Call<'_>) -> Completion {
    let mut path = path_of_file(call.borrowed(0))?;
    // For a directory, as if a file of it asked.
    if path.ends_with('/') {
        path.push_str("noop.js");
    }
    let class = commonjs::module_class()?.into();
    let path = Value::from(path);
    let module = js::evaluate_new(&class, std::slice::from_ref(&path), "Module")?;
    put!(&module, "filename", path);
    let directory = get!(&module, "path");
    let paths = call!(&class, "_nodeModulePaths", directory);
    put!(&module, "paths", paths);
    commonjs::make_require(&module)
}

#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn nothing(_: &Call<'_>) -> Completion {
    Ok(Value::Undefined)
}

fn empty_with<const N: usize>(properties: [(&str, Value); N]) -> Object {
    let object = Object::create(None);
    for (name, value) in properties {
        object.define_value(name, value, Attributes::ALL);
    }
    object
}

fn find_package(call: &Call<'_>) -> Completion {
    let find = optional::required_part(&"module/packageJson".into(), "`findPackageJSON`")?;
    js::call(&find, &Value::Undefined, call.arguments)
}

/// `node:module`, which is the class `Module`.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        let class = commonjs::module_class()?;
        let statuses = [
            ("FAILED", 0.into()),
            ("ENABLED", 1.into()),
            ("ALREADY_ENABLED", 2.into()),
            ("DISABLED", 3.into()),
        ];
        let statuses = empty_with(statuses).into();
        let constants = empty_with([("compileCacheStatus", statuses)]);
        let wrapper = js::create_array_from_list(WRAPPER.map(Value::from));
        let source_map = optional::part(&"module/sourceMap".into());
        class.define_value("SourceMap", source_map, Attributes::ALL);
        class.define_value("constants", constants, Attributes::ALL);
        class.define_functions(&[
            ("createRequire", 1, create_require),
            // Compiled programs have no code to keep.
            ("enableCompileCache", 0, |_| {
                Ok(crate::common::object([("status", 3.into())]).into())
            }),
            ("findPackageJSON", 0, find_package),
            ("findSourceMap", 0, nothing),
            ("flushCompileCache", 0, nothing),
            ("getCompileCacheDir", 0, nothing),
            ("getSourceMapsSupport", 0, |_| {
                let names = ["enabled", "nodeModules", "generatedCode"];
                Ok(empty_with(names.map(|name| (name, false.into()))).into())
            }),
        ]);
        let none = js::create_array_from_list([]);
        class.define_value("globalPaths", none, Attributes::ALL);
        class.define_functions(&[("wrap", 1, |call| {
            let script = js::to_string(call.borrowed(0))?;
            let [start, end] = WRAPPER;
            Ok(format!("{start}{script}{end}").into())
        })]);
        class.define_value("wrapper", wrapper, Attributes::ALL);
        class
    });
    Ok(made.into())
}
