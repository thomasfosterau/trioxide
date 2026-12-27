//! `native:file_url`: the path that a file's URL stands for.

use trioxide_ecma::{self as js, Call, Completion, ErrorKind, Object, Throw, Value};

/// Whether an object is a URL, of whichever class.
pub(crate) fn is_url(value: &Value) -> Completion<bool> {
    if value.is_nullish() || !js::to_boolean(value) {
        return Ok(false);
    }
    let get = |site| js::get_v_at(value, site);
    Ok(js::to_boolean(&get(js::site!("href"))?)
        && js::to_boolean(&get(js::site!("protocol"))?)
        && get(js::site!("auth"))?.is_undefined()
        && get(js::site!("path"))?.is_undefined())
}

#[cold]
fn error(code: &str, message: &str) -> Throw {
    js::coded_error(ErrorKind::Type, code, message)
}

/// Throws unless a URL is of a file.
pub(crate) fn check_file_url(url: &Value) -> Completion<()> {
    let is = |site, text: &str| {
        let value = js::get_v_at(url, site)?;
        Ok(matches!(&value, Value::String(own) if *own == *text))
    };
    if !is(js::site!("protocol"), "file:")? {
        return Err(error(
            "ERR_INVALID_URL_SCHEME",
            "The URL must be of scheme file",
        ));
    }
    if !cfg!(windows) && !is(js::site!("hostname"), "")? {
        let platform = if cfg!(target_os = "macos") {
            "darwin"
        } else {
            std::env::consts::OS
        };
        let message = format!("File URL host must be \"localhost\" or empty on {platform}");
        return Err(error("ERR_INVALID_FILE_URL_HOST", &message));
    }
    Ok(())
}

/// The path of the URL of a file.
pub(crate) fn path_of(url: &Value) -> Completion {
    check_file_url(url)?;
    let pathname = js::to_string(&js::get_v_at(url, js::site!("pathname"))?)?;
    let shown = pathname.to_string().to_ascii_lowercase();
    if shown.contains("%2f") || (cfg!(windows) && shown.contains("%5c")) {
        let other = if cfg!(windows) { "\\ or " } else { "" };
        let message = format!("File URL path must not include encoded {other}/ characters");
        return Err(error("ERR_INVALID_FILE_URL_PATH", &message));
    }
    let path = js::decode_uri_component(&pathname)?;
    if !cfg!(windows) {
        return Ok(path.into());
    }
    let path = path.to_string().replace('/', "\\");
    let hostname = js::to_string(&js::get_v_at(url, js::site!("hostname"))?)?;
    if !hostname.is_empty() {
        return Ok(format!("\\\\{hostname}{path}").into());
    }
    match path.as_bytes() {
        [b'\\', letter, b':', ..] if letter.is_ascii_alphabetic() => Ok(path[1..].into()),
        _ => Err(error(
            "ERR_INVALID_FILE_URL_PATH",
            "File URL path must be absolute",
        )),
    }
}

/// `isUrl`, `checkFileUrl` and `pathOf`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        exports.define_functions(&[
            ("isUrl", 1, |call| Ok(is_url(call.borrowed(0))?.into())),
            ("checkFileUrl", 1, |call| {
                check_file_url(call.borrowed(0))?;
                Ok(Value::Undefined)
            }),
            ("pathOf", 1, |call| path_of(call.borrowed(0))),
        ]);
        exports
    });
    Ok(exports.into())
}
