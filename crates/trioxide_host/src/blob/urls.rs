//! The URLs of blobs (<https://w3c.github.io/FileAPI/#url>), which each thread has its own of.

use std::{cell::RefCell, collections::HashMap};

use trioxide_ecma::{self as js, Call, Completion, Instance, Object, Value};
use url::Url;

use super::{Blob, blob_behind};
use crate::{crypto::random::uuid, errors::invalid_type, optional::provide_part};

const PREFIX: &str = "nodedata:";

thread_local! {
    /// The blobs by the ids in their URLs.
    static KNOWN: RefCell<HashMap<String, Instance<Blob>>> = RefCell::default();
}

fn id_of(value: &Value) -> Completion<Option<String>> {
    let url = Url::parse(&js::to_string(value)?.to_string()).ok();
    Ok(url.and_then(|it| it.path().strip_prefix(PREFIX).map(str::to_owned)))
}

/// `internal/object_urls`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let own = Object::new();
        own.define_functions(&[
            ("create", 1, |call| {
                let Some(blob) = blob_behind(call.borrowed(0)) else {
                    let expected = "an instance of Blob";
                    return Err(invalid_type("obj", expected, call.borrowed(0)));
                };
                let copy = blob.copy()?;
                let id = uuid();
                let url = format!("blob:{PREFIX}{id}");
                KNOWN.with_borrow_mut(|known| known.insert(id, copy));
                Ok(url.into())
            }),
            ("revoke", 1, |call| {
                let id = id_of(call.borrowed(0))?;
                let _old = id.and_then(|id| KNOWN.with_borrow_mut(|known| known.remove(&id)));
                Ok(Value::Undefined)
            }),
            // A new copy each time, as in Node.
            ("resolve", 1, |call| {
                let id = id_of(call.borrowed(0))?;
                let blob = id.and_then(|id| KNOWN.with_borrow(|known| known.get(&id).cloned()));
                Ok(match blob {
                    Some(blob) => js::face(&blob.copy()?).into(),
                    None => Value::Undefined,
                })
            }),
        ]);
        provide_part("objectUrls".into(), own.into());
        Object::new()
    });
    Ok(exports.into())
}
