//! `util.types`, whose functions go by what an object is rather than by its prototype.

use trioxide_ecma::{self as js, Call, Completion, Object, Value};

pub(crate) const TYPED_ARRAYS: [&str; 12] = [
    "Uint8Array",
    "Uint8ClampedArray",
    "Uint16Array",
    "Uint32Array",
    "Int8Array",
    "Int16Array",
    "Int32Array",
    "Float16Array",
    "Float32Array",
    "Float64Array",
    "BigInt64Array",
    "BigUint64Array",
];

fn is_one(call: &Call<'_>, kinds: &[&str]) -> Value {
    is_kind(call.borrowed(0), kinds).into()
}

/// Whether what an object is has one of these names.
pub(crate) fn is_kind(value: &Value, kinds: &[&str]) -> bool {
    js::object_kind(value).is_some_and(|kind| kinds.contains(&kind))
}

/// `ArrayBuffer.isView(value)`.
pub(crate) fn is_view(value: &Value) -> bool {
    is_kind(value, &TYPED_ARRAYS) || is_kind(value, &["DataView"])
}

/// Whether a value is a key, by what `node:crypto` says if the program has that.
fn is_key(value: &Value, part: &str) -> Completion<bool> {
    let check = crate::optional::part(&part.into());
    if check.is_undefined() {
        return Ok(false);
    }
    let found = js::call(&check, &Value::Undefined, std::slice::from_ref(value))?;
    Ok(js::to_boolean(&found))
}

/// `isKeyObject(value)`.
pub(crate) fn is_key_object(value: &Value) -> Completion<bool> {
    is_key(value, "isKeyObject")
}

/// `isCryptoKey(value)`.
pub(crate) fn is_crypto_key(value: &Value) -> Completion<bool> {
    is_key(value, "isCryptoKey")
}

macro_rules! kinds {
    ($($name:literal: $($kind:literal)*;)*) => {
        &[$(($name, 1, |call| Ok(is_one(call, &[$($kind),*])))),*]
    };
}

/// The object `util.types`.
pub(crate) fn object() -> Object {
    crate::exports!({
        let own = Object::new();
        own.define_functions(kinds! {
            "isExternal": ;
            "isDate": "Date";
            "isArgumentsObject": "Arguments";
            "isBigIntObject": "BigInt";
            "isBooleanObject": "Boolean";
            "isNumberObject": "Number";
            "isStringObject": "String";
            "isSymbolObject": "Symbol";
            "isBoxedPrimitive": "BigInt" "Boolean" "Number" "String" "Symbol";
            "isNativeError": "Error";
            "isRegExp": "RegExp";
            "isAsyncFunction": "AsyncFunction" "AsyncGeneratorFunction";
            "isGeneratorFunction": "GeneratorFunction" "AsyncGeneratorFunction";
            "isGeneratorObject": "Generator";
            "isPromise": "Promise";
            "isMap": "Map";
            "isSet": "Set";
            "isMapIterator": "Map Iterator";
            "isSetIterator": "Set Iterator";
            "isWeakMap": "WeakMap";
            "isWeakSet": "WeakSet";
            "isArrayBuffer": "ArrayBuffer";
            "isDataView": "DataView";
            "isSharedArrayBuffer": "SharedArrayBuffer";
            "isProxy": "Proxy";
            "isModuleNamespaceObject": "Module";
            "isAnyArrayBuffer": "ArrayBuffer" "SharedArrayBuffer";
        });
        own.define_functions(&[
            ("isArrayBufferView", 1, |call| {
                Ok(is_view(call.borrowed(0)).into())
            }),
            ("isTypedArray", 1, |call| Ok(is_one(call, &TYPED_ARRAYS))),
        ]);
        own.define_functions(kinds! {
            "isUint8Array": "Uint8Array";
            "isUint8ClampedArray": "Uint8ClampedArray";
            "isUint16Array": "Uint16Array";
            "isUint32Array": "Uint32Array";
            "isInt8Array": "Int8Array";
            "isInt16Array": "Int16Array";
            "isInt32Array": "Int32Array";
            "isFloat16Array": "Float16Array";
            "isFloat32Array": "Float32Array";
            "isFloat64Array": "Float64Array";
            "isBigInt64Array": "BigInt64Array";
            "isBigUint64Array": "BigUint64Array";
        });
        own.define_functions(&[
            ("isKeyObject", 1, |call| {
                Ok(is_key_object(call.borrowed(0))?.into())
            }),
            ("isCryptoKey", 1, |call| {
                Ok(is_crypto_key(call.borrowed(0))?.into())
            }),
        ]);
        own
    })
}

/// `internal/util/types`.
pub fn types(_: &Call<'_>) -> Completion {
    Ok(crate::exports!(crate::common::object([("types", object().into())])).into())
}

/// `node:util/types`.
pub fn all_types(_: &Call<'_>) -> Completion {
    Ok(object().into())
}

/// What the older functions of `node:util` check, such as `util.isDate`.
pub(crate) fn is_error(value: &Value) -> Completion<bool> {
    if is_kind(value, &["Error"]) {
        return Ok(true);
    }
    let class = js::host_global_at(js::site!("Error"))?;
    Ok(class.as_callable().is_some() && js::instanceof_operator(value, &class)?)
}
