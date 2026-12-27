//! `findPackageJSON` of `node:module`. It looks at the disk, as programs read what it finds.

use std::path::Path;

use trioxide_ecma::{self as js, Call, Completion, ErrorKind, Object, Throw, Value};

use crate::{errors::check_string, file_url, optional, url::file_url_of};

fn is_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|found| found.is_file())
}

#[cold]
fn not_found(what: &str, base: &str) -> Throw {
    let message = format!("Cannot find {what} imported from {base}");
    js::coded_error(ErrorKind::Error, "ERR_MODULE_NOT_FOUND", &message)
}

fn shown(path: &Path) -> Value {
    path.to_string_lossy().into_owned().into()
}

/// The name of a package that a specifier starts with.
fn package_name(specifier: &str) -> &str {
    let mut parts = specifier.match_indices('/').map(|(at, _)| at);
    let first = parts.next().unwrap_or(specifier.len());
    if specifier.starts_with('@') && first > 1 && first + 1 < specifier.len() {
        let second = parts.next().unwrap_or(specifier.len());
        if second > first + 1 {
            return &specifier[..second];
        }
    }
    &specifier[..first]
}

fn of_package(specifier: &str, base: &str) -> Completion {
    let name = package_name(specifier);
    let parents = Path::new(base).ancestors().skip(1);
    let mut all = parents.map(|own| own.join("node_modules").join(name).join("package.json"));
    let found = all.find(|path| is_file(path));
    found
        .map(|path| shown(&path))
        .ok_or_else(|| not_found(&format!("package '{name}'"), base))
}

fn can_parse(class: &Value, given: &[Value]) -> Completion<bool> {
    let method = js::Method::member(class, js::site!("canParse"))?;
    Ok(js::to_boolean(&method.call(given, "URL.canParse")?))
}

fn find(call: &Call<'_>) -> Completion {
    if call.arguments.is_empty() {
        let message = "The \"specifier\" argument must be specified";
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_MISSING_ARGS",
            message,
        ));
    }
    let specifier = Value::from(js::to_string(call.borrowed(0))?);
    let wanted = js::to_string(&specifier)?.to_string();
    let base = match call.argument(1) {
        Value::Undefined => "data:".into(),
        base => base,
    };
    let class = crate::url::url_class()?;
    let from = if file_url::is_url(&base)? {
        base
    } else {
        check_string(&base, "base")?;
        let text = js::to_string(&base)?.to_string();
        if Path::new(&text).is_absolute() {
            file_url_of(text)?
        } else {
            js::evaluate_new(&class, &[base], "URL")?
        }
    };
    let path_of = |url: &Value| Ok(js::to_string(&file_url::path_of(url)?)?.to_string());
    if !wanted.is_empty()
        && !wanted.starts_with(['.', '/'])
        && !can_parse(&class, std::slice::from_ref(&specifier))?
    {
        return of_package(&wanted, &path_of(&from)?);
    }
    let both = [specifier, from.clone()];
    if !can_parse(&class, &both)? {
        let base = js::to_string(&from)?;
        let message = format!(
            "Failed to resolve module specifier \"{wanted}\" from \"{base}\": Invalid relative \
             URL or base scheme is not hierarchical."
        );
        let code = "ERR_UNSUPPORTED_RESOLVE_REQUEST";
        return Err(js::coded_error(ErrorKind::Type, code, &message));
    }
    let target = path_of(&js::evaluate_new(&class, &both, "URL")?)?;
    let path = Path::new(&target);
    let is_directory = path.is_dir();
    if !is_directory && !is_file(path) {
        return Err(not_found(&format!("module '{target}'"), &path_of(&from)?));
    }
    let starts_there = is_directory && target.ends_with('/');
    let parents = path.ancestors().skip(usize::from(!starts_there));
    let mut all = parents.map(|own| own.join("package.json"));
    let found = all.find(|path| is_file(path));
    Ok(found.map(|path| shown(&path)).unwrap_or_default())
}

/// Adds the function to `node:module`.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        let find = js::native_method("findPackageJSON", 1, find);
        optional::provide_part("module/packageJson".into(), find);
        Object::new()
    });
    Ok(made.into())
}

#[cfg(test)]
mod tests {
    use super::package_name;

    #[test]
    fn a_scope_is_part_of_the_name() {
        let names = ["a", "a/b", "@a/b/c", "@a/b", "@a"].map(package_name);
        assert_eq!(names, ["a", "a", "@a/b", "@a/b", "@a"]);
    }
}
