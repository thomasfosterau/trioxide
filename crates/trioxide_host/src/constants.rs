//! `node:constants`: those of `node:os` and `node:fs` in one. Node's also has those of
//! `node:crypto`.

use trioxide_ecma::{self as js, Call, Completion, Object, Value};

use crate::{access::call, fs, os};

/// `node:constants`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let own = Object::new();
        let system = os::constants()?.into();
        for group in ["dlopen", "errno", "priority", "signals"] {
            let group = js::get_v(&system, &js::to_property_key(&Value::from(group))?)?;
            js::copy_data_properties(&own, &group, &[])?;
        }
        js::copy_data_properties(&own, &fs::constants_object().into(), &[])?;
        let class = js::host_global_at(js::site!("Object"))?;
        call!(&class, "freeze", &own);
        own
    });
    Ok(exports.into())
}
