//! `process.loadEnvFile`.

use trioxide_ecma::{self as js, Call, Completion, Object, Value};

use crate::{
    access::{call, get, put},
    common::process,
    fs, optional, util,
};

/// `loadEnvFile(path)`.
fn load(call: &Call<'_>) -> Completion {
    let path = match call.argument(0) {
        path if path.is_nullish() => ".env".into(),
        path => path,
    };
    let content = call!(&fs::exports(call)?, "readFileSync", path, "utf8");
    let variables = Object::new();
    for (name, value) in util::variables(&js::to_string(&content)?.to_string()) {
        variables.define_value(name.as_str(), value, js::Attributes::ALL);
    }
    let env = get!(&process()?, "env");
    let variables = Value::from(variables);
    let mut names = js::enumerate_object_properties(&variables)?;
    while let Some(name) = names.step_value()? {
        // The environment wins over the file.
        if js::get_element(&env, &name)?.is_undefined() {
            let value = js::get_element(&variables, &name)?;
            js::put_value(&env, &js::to_property_key(&name)?, value)?;
        }
    }
    Ok(Value::Undefined)
}

/// The part of `process` with it.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        let add = js::native_method("", 1, |call| {
            let load = js::native_method("loadEnvFile", 0, load);
            put!(call.borrowed(0), "loadEnvFile", load);
            Ok(Value::Undefined)
        });
        optional::provide_part("process/environment".into(), add);
        Object::new()
    });
    Ok(made.into())
}
