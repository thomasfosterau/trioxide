//! Deep equality, for `node:assert` and `util.isDeepStrictEqual`.

use trioxide_ecma::{self as js, Call, Completion, Object, PropertyKey, Value};

use super::types::{is_crypto_key, is_error, is_key_object, is_kind, is_view};
use crate::common::{call_built_in, get, is_instance, is_object};

/// How values are compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// By `===` and prototypes.
    Strict,
    /// By `==`.
    Loose,
    /// Strictly, but the first value may have more than the second.
    Partial,
}

/// Whether two values are equal, with all that is in them.
pub(crate) fn are_equal(a: &Value, b: &Value, mode: Mode) -> Completion<bool> {
    let mut comparison = Comparison {
        mode,
        pending: Vec::new(),
    };
    comparison.are_equal(a, b)
}

/// What kind of object a value is. A proxy is compared like any object.
fn kind(object: &Value) -> &'static str {
    match js::object_kind(object) {
        None | Some("Proxy") => "Object",
        Some(kind) => kind,
    }
}

fn is_index(key: &PropertyKey) -> bool {
    let name = key.to_js_string();
    let Some(text) = name.as_ascii() else {
        return false;
    };
    let is_plain = text == "0" || !text.starts_with(['0', '+']);
    is_plain && text.parse::<u32>().is_ok_and(|index| index != u32::MAX)
}

fn has_enumerable(object: &Object, key: &PropertyKey) -> Completion<bool> {
    let property = object.get_own_property(key)?;
    Ok(property.is_some_and(|it| it.attributes.enumerable))
}

/// The enumerable properties, those of a list without its elements.
fn keys_of(object: &Object, with_symbols: bool, is_list: bool) -> Completion<Vec<PropertyKey>> {
    let mut keys = Vec::new();
    for key in object.own_property_keys()? {
        let is_wanted = if key.is_symbol() {
            with_symbols
        } else {
            !is_list || !is_index(&key)
        };
        if is_wanted && has_enumerable(object, &key)? {
            keys.push(key);
        }
    }
    Ok(keys)
}

/// The indices of the elements that a list has.
fn indices_of(list: &Object) -> Completion<Vec<PropertyKey>> {
    let mut keys = list.own_property_keys()?;
    keys.retain(|key| !key.is_symbol() && is_index(key));
    Ok(keys)
}

/// Whether the items of `b` are among those of `a` in the same order.
fn is_subsequence(a: &[u8], b: &[u8]) -> bool {
    let mut rest = a.iter();
    b.iter().all(|byte| rest.any(|own| own == byte))
}

/// The number of items of an array, a map or a set.
macro_rules! size_of {
    ($object:expr, $name:literal) => {
        js::to_number(&js::get_v_at($object, js::site!($name))?)
    };
}

/// Whether an object only inherits from `Object.prototype`, or from nothing.
fn is_plain(object: &Value) -> Completion<bool> {
    let Value::Object(object) = object else {
        return Ok(false);
    };
    Ok(match object.get_prototype_of()? {
        Some(prototype) => prototype.get_prototype_of()?.is_none(),
        None => true,
    })
}

fn has_own(object: &Value, name: &str) -> Completion<bool> {
    js::object_has_own(object, &Value::from(name))
}

struct Comparison {
    mode: Mode,
    /// The objects that are being compared, further out.
    pending: Vec<(Object, Object)>,
}

impl Comparison {
    fn are_equal(&mut self, a: &Value, b: &Value) -> Completion<bool> {
        if js::is_strictly_equal(a, b) {
            return Ok(self.mode == Mode::Loose || js::same_value(a, b));
        }
        if is_object(a)
            && is_object(b)
            && let (Value::Object(one), Value::Object(other)) = (a, b)
        {
            let _depth = js::Depth::enter()?;
            return self.are_equal_objects((a, one), (b, other));
        }
        let is_nan = |value: &Value| matches!(value, Value::Number(it) if it.get().is_nan());
        if is_nan(a) && is_nan(b) {
            return Ok(true);
        }
        Ok(self.mode == Mode::Loose
            && !is_object(a)
            && !is_object(b)
            && js::is_loosely_equal(a, b)?)
    }

    fn are_equal_objects(
        &mut self,
        (a, one): (&Value, &Object),
        (b, other): (&Value, &Object),
    ) -> Completion<bool> {
        if self.mode == Mode::Strict {
            let class = js::get_v_at(a, js::site!("constructor"))?;
            let is_same = if !class.is_undefined()
                && one.get_own_property(&js::key!("constructor"))?.is_none()
            {
                js::is_strictly_equal(&class, &js::get_v_at(b, js::site!("constructor"))?)
            } else {
                one.get_prototype_of()? == other.get_prototype_of()?
            };
            if !is_same {
                return Ok(false);
            }
        }
        if js::object_to_string(a)? != js::object_to_string(b)? || !self.have_equal_slots(a, b)? {
            return Ok(false);
        }
        let is_pending = |pair: &(Object, Object)| pair.0 == *one && pair.1 == *other;
        if self.pending.iter().any(is_pending) {
            return Ok(true);
        }
        self.pending.push((one.clone(), other.clone()));
        let is_list = js::is_array(a)? || is_view(a);
        let are_equal = self.have_equal_properties((a, one), (b, other), is_list)?
            && self.have_equal_items((a, one), (b, other))?;
        self.pending.pop();
        Ok(are_equal)
    }

    /// What an object is besides its properties and items.
    fn have_equal_slots(&mut self, a: &Value, b: &Value) -> Completion<bool> {
        match (is_error(a)?, is_error(b)?) {
            (true, true) => return self.are_equal_errors(a, b),
            (false, false) => {}
            _ => return Ok(false),
        }
        match (js::is_array(a)?, js::is_array(b)?) {
            (true, true) => {
                return Ok(self.have_fitting_sizes(size_of!(a, "length")?, size_of!(b, "length")?));
            }
            (false, false) => {}
            _ => return Ok(false),
        }
        let own = kind(a);
        let buffers = ["ArrayBuffer", "SharedArrayBuffer"];
        if is_kind(a, &buffers) && is_kind(b, &buffers) {
            return Ok(self.have_equal_bytes(a, b));
        }
        if own != kind(b) {
            return Ok(false);
        }
        if is_view(a) {
            // Floats differ where their bytes do, but for the zeros and `NaN`.
            if self.mode == Mode::Loose && own.starts_with("Float") {
                let (one, other) = (
                    js::create_list_from_array_like(a)?,
                    js::create_list_from_array_like(b)?,
                );
                let mut pairs = one.iter().zip(&other);
                return Ok(one.len() == other.len()
                    && pairs.all(|(one, other)| js::is_strictly_equal(one, other)));
            }
            return Ok(self.have_equal_bytes(a, b));
        }
        Ok(match own {
            "Date" => js::same_value(
                &call_built_in("Date", "getTime", a)?,
                &call_built_in("Date", "getTime", b)?,
            ),
            "RegExp" => {
                for name in ["source", "flags", "lastIndex"] {
                    if !js::is_strictly_equal(&get(a, name)?, &get(b, name)?) {
                        return Ok(false);
                    }
                }
                true
            }
            "Set" | "Map" => self.have_fitting_sizes(size_of!(a, "size")?, size_of!(b, "size")?),
            "BigInt" | "Boolean" | "Number" | "String" | "Symbol" => js::same_value(
                &call_built_in(own, "valueOf", a)?,
                &call_built_in(own, "valueOf", b)?,
            ),
            "WeakMap" | "WeakSet" => false,
            "Promise" => true,
            // Most objects are of no class that is the library's.
            _ if is_plain(a)? => true,
            _ => return self.are_equal_instances(a, b),
        })
    }

    fn have_equal_bytes(&self, a: &Value, b: &Value) -> bool {
        let is_partial = self.mode == Mode::Partial;
        js::with_bytes(a, |one| {
            js::with_bytes(b, |other| {
                one == other
                    || (is_partial && one.len() > other.len() && is_subsequence(one, other))
            })
        })
        .flatten()
        .unwrap_or(false)
    }

    /// The library's own classes, which keep what they are to themselves.
    fn are_equal_instances(&mut self, a: &Value, b: &Value) -> Completion<bool> {
        if is_instance(a, "URL")? {
            return Ok(
                is_instance(b, "URL")? && js::is_strictly_equal(&get(a, "href")?, &get(b, "href")?)
            );
        }
        if is_key_object(a)? {
            return Ok(is_key_object(b)? && {
                let equals = js::Method::member(a, js::site!("equals"))?;
                js::to_boolean(&equals.call(std::slice::from_ref(b), "a.equals")?)
            });
        }
        if is_crypto_key(a)? {
            if !is_crypto_key(b)? {
                return Ok(false);
            }
            for name in ["type", "extractable", "algorithm", "usages"] {
                if !self.are_equal(&get(a, name)?, &get(b, name)?)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn have_fitting_sizes(&self, a: f64, b: f64) -> bool {
        a.total_cmp(&b).is_eq() || (self.mode == Mode::Partial && a > b)
    }

    fn are_equal_errors(&mut self, a: &Value, b: &Value) -> Completion<bool> {
        let is_partial = self.mode == Mode::Partial;
        let Value::Object(other) = b else {
            return Ok(false);
        };
        for name in ["message", "name", "cause", "errors"] {
            // Enumerable ones are among the properties.
            if has_enumerable(other, &name.into())? {
                continue;
            }
            let wanted = get(b, name)?;
            let is_empty = matches!(&wanted, Value::String(text) if text.is_empty());
            if is_partial && (wanted.is_undefined() || (name == "message" && is_empty)) {
                continue;
            }
            if !self.are_equal(&get(a, name)?, &wanted)? {
                return Ok(false);
            }
        }
        let (one, other) = (has_own(a, "cause")?, has_own(b, "cause")?);
        Ok(one == other || (is_partial && !other))
    }

    fn have_equal_properties(
        &mut self,
        (a, one): (&Value, &Object),
        (b, other): (&Value, &Object),
        is_list: bool,
    ) -> Completion<bool> {
        let with_symbols = self.mode != Mode::Loose;
        let keys = keys_of(other, with_symbols, is_list)?;
        if self.mode != Mode::Partial && keys.len() != keys_of(one, with_symbols, is_list)?.len() {
            return Ok(false);
        }
        for key in keys {
            if !has_enumerable(one, &key)?
                || !self.are_equal(&js::get_v(a, &key)?, &js::get_v(b, &key)?)?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn have_equal_items(
        &mut self,
        (a, one): (&Value, &Object),
        (b, other): (&Value, &Object),
    ) -> Completion<bool> {
        if js::is_array(a)? {
            return if self.mode == Mode::Partial {
                self.has_elements((a, one), (b, other))
            } else {
                self.have_equal_elements((a, one), (b, other))
            };
        }
        match kind(a) {
            "Set" => self.have_equal_members(a, b),
            "Map" => self.have_equal_entries(a, b),
            _ => Ok(true),
        }
    }

    /// Whether the elements of `b` are among those of `a` in the same order.
    fn has_elements(
        &mut self,
        (a, one): (&Value, &Object),
        (b, other): (&Value, &Object),
    ) -> Completion<bool> {
        let mut own = indices_of(one)?.into_iter();
        for index in indices_of(other)? {
            let wanted = js::get_v(b, &index)?;
            loop {
                let Some(index) = own.next() else {
                    return Ok(false);
                };
                if self.are_equal(&js::get_v(a, &index)?, &wanted)? {
                    break;
                }
            }
        }
        Ok(true)
    }

    fn have_equal_elements(
        &mut self,
        (a, one): (&Value, &Object),
        (b, other): (&Value, &Object),
    ) -> Completion<bool> {
        let mut index = 0_u32;
        // Comparing can run code that changes the length.
        while f64::from(index) < size_of!(a, "length")? {
            let key = PropertyKey::from_index(index as usize);
            let (own, wanted) = (js::get_v(a, &key)?, js::get_v(b, &key)?);
            let is_hole = |object: &Object, value: &Value| {
                Ok(value.is_undefined() && object.get_own_property(&key)?.is_none())
            };
            let is_missing = is_hole(one, &own)?;
            if is_missing != is_hole(other, &wanted)? {
                return Ok(false);
            }
            if !is_missing && !self.are_equal(&own, &wanted)? {
                return Ok(false);
            }
            index += 1;
        }
        Ok(true)
    }

    /// Whether each of `wanted` is equal to one of `candidates`, and no two to the same.
    fn can_be_matched<const N: usize>(
        &mut self,
        mut candidates: Vec<[Value; N]>,
        wanted: &[[Value; N]],
    ) -> Completion<bool> {
        for item in wanted {
            let mut found = None;
            for (index, candidate) in candidates.iter().enumerate() {
                let mut is_it = true;
                for (one, other) in candidate.iter().zip(item) {
                    is_it = is_it && self.are_equal(one, other)?;
                }
                if is_it {
                    found = Some(index);
                    break;
                }
            }
            let Some(index) = found else {
                return Ok(false);
            };
            candidates.remove(index);
        }
        Ok(true)
    }

    fn have_equal_members(&mut self, a: &Value, b: &Value) -> Completion<bool> {
        let missing = |of: &Value, from: &Value| -> Completion<Vec<[Value; 1]>> {
            let has = js::Method::member(from, js::site!("has"))?;
            let mut missing = Vec::new();
            for item in js::iterable_to_list(of, "set")? {
                if !js::to_boolean(&has.call(std::slice::from_ref(&item), "set.has")?) {
                    missing.push([item]);
                }
            }
            Ok(missing)
        };
        let wanted = missing(b, a)?;
        if self.mode != Mode::Loose && wanted.iter().any(|[item]| !is_object(item)) {
            return Ok(false);
        }
        if wanted.is_empty() {
            return Ok(true);
        }
        let candidates = missing(a, b)?;
        self.can_be_matched(candidates, &wanted)
    }

    fn have_equal_entries(&mut self, a: &Value, b: &Value) -> Completion<bool> {
        let entries = |map: &Value| -> Completion<Vec<[Value; 2]>> {
            let list = js::iterable_to_list(map, "map")?;
            let pair =
                |entry: &Value| Ok([js::get_element_at(entry, 0)?, js::get_element_at(entry, 1)?]);
            list.iter().map(pair).collect()
        };
        let has = js::Method::member(a, js::site!("has"))?;
        let find = js::Method::member(a, js::site!("get"))?;
        let mut matched = Vec::new();
        let mut wanted = Vec::new();
        for [key, value] in entries(b)? {
            let only = std::slice::from_ref(&key);
            if js::to_boolean(&has.call(only, "map.has")?)
                && self.are_equal(&find.call(only, "map.get")?, &value)?
            {
                matched.push(key);
            } else if self.mode != Mode::Loose && !is_object(&key) {
                return Ok(false);
            } else {
                wanted.push([key, value]);
            }
        }
        if wanted.is_empty() {
            return Ok(true);
        }
        let mut candidates = entries(a)?;
        candidates.retain(|[key, _]| !matched.iter().any(|it| js::same_value_zero(it, key)));
        self.can_be_matched(candidates, &wanted)
    }
}

fn compared(call: &Call<'_>, mode: Mode) -> Completion {
    Ok(are_equal(call.borrowed(0), call.borrowed(1), mode)?.into())
}

/// `util.isDeepStrictEqual(a, b)`.
pub(super) fn is_deep_strict_equal(call: &Call<'_>) -> Completion {
    compared(call, Mode::Strict)
}

/// `internal/util/comparisons`.
pub fn comparisons(_: &Call<'_>) -> Completion {
    Ok(crate::exports!({
        let own = Object::new();
        own.define_functions(&[
            ("isDeepEqual", 2, |call| compared(call, Mode::Loose)),
            ("isDeepStrictEqual", 2, is_deep_strict_equal),
            ("isPartialStrictEqual", 2, |call| {
                compared(call, Mode::Partial)
            }),
        ]);
        own
    })
    .into())
}
