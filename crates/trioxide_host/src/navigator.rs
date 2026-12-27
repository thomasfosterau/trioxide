//! `navigator`, with the values Node gives it.

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Value};

use crate::common::illegal_constructor;

/// Node's name for the processor.
fn architecture() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "x86" => "ia32",
        "aarch64" => "arm64",
        "powerpc64" => "ppc64",
        name => name,
    }
}

fn platform() -> String {
    let system = match std::env::consts::OS {
        // Browsers say these on any processor.
        "macos" => return "MacIntel".into(),
        "windows" => return "Win32".into(),
        "linux" => "Linux",
        "freebsd" => "FreeBSD",
        "openbsd" => "OpenBSD",
        name => name,
    };
    let processor = match (system, architecture()) {
        ("Linux", "ia32") => "i686",
        ("Linux", "x64") => "x86_64",
        ("FreeBSD" | "OpenBSD", "ia32") => "i386",
        ("FreeBSD" | "OpenBSD", "x64") => "amd64",
        (_, name) => name,
    };
    format!("{system} {processor}")
}

/// The language of the environment, as ICU reads it.
fn language() -> String {
    let name = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
        .unwrap_or_default();
    let name = name.split(['.', '@']).next().unwrap_or_default();
    let is_language = name
        .split('_')
        .all(|part| matches!(part.len(), 2..=4) && part.chars().all(|c| c.is_ascii_alphanumeric()));
    if is_language {
        name.replace('_', "-")
    } else {
        "en-US".into()
    }
}

/// The values that don't change, once there is a `navigator`.
struct Navigator {
    own: Object,
    parallelism: usize,
    languages: Value,
}

thread_local! {
    static NAVIGATOR: std::cell::RefCell<Option<Navigator>> = const { std::cell::RefCell::new(None) };
}

fn with_navigator(
    call: &Call<'_>,
    member: &str,
    read: impl FnOnce(&Navigator) -> Value,
) -> Completion {
    NAVIGATOR.with_borrow(|navigator| match navigator {
        Some(navigator) if call.this.as_object() == Some(&navigator.own) => Ok(read(navigator)),
        _ => Err(js::type_error(&format!(
            "Cannot read private member #{member} from an object whose class did not declare it"
        ))),
    })
}

fn make() -> Completion<Object> {
    let (class, prototype) =
        js::native_class("Navigator", 0, None, |_| Err(illegal_constructor()))?;
    let getters: [(&str, js::Code); 5] = [
        ("hardwareConcurrency", |call| {
            with_navigator(call, "availableParallelism", |it| it.parallelism.into())
        }),
        ("language", |_| Ok(language().into())),
        ("languages", |call| {
            with_navigator(call, "languages", |it| it.languages.clone())
        }),
        ("userAgent", |call| {
            with_navigator(call, "userAgent", |_| "Node.js/22".into())
        }),
        ("platform", |call| {
            with_navigator(call, "platform", |_| platform().into())
        }),
    ];
    let attributes = Attributes {
        writable: false,
        ..Attributes::ALL
    };
    for (name, code) in getters {
        prototype.define_accessor(name, code, None, attributes);
    }
    let own = Object::create(Some(prototype));
    let languages = Value::from(js::create_array_from_list([language().into()]));
    let object = js::host_global_at(js::site!("Object"))?;
    js::Method::member(&object, js::site!("freeze"))?
        .call(std::slice::from_ref(&languages), "Object.freeze")?;
    NAVIGATOR.set(Some(Navigator {
        own: own.clone(),
        parallelism: std::thread::available_parallelism().map_or(1, usize::from),
        languages,
    }));
    js::define_library_global("Navigator", &class.into(), Attributes::HIDDEN);
    js::define_library_global("navigator", &own.into(), Attributes::ALL);
    Ok(Object::new())
}

/// Defines the globals `navigator` and `Navigator`.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(crate::exports!({ make()? }).into())
}
