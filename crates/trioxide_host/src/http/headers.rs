//! Header lists (Fetch Standard §2.2.2), which `Headers`, `Request` and `Response` are over.

use std::cell::RefCell;

use trioxide_ecma::{self as js, Call, Completion, JsString, PropertyKey, Value};

use super::{has_line_end_in, is_token_text, normalized};

/// A header list. Headers whose names only differ in case are combined.
#[derive(Default, Clone)]
struct HeaderList {
    headers: Vec<Header>,
    /// The values of `Set-Cookie`, which can't be combined.
    cookies: Vec<JsString>,
}

#[derive(Clone)]
struct Header {
    /// The name in lower case.
    lower: JsString,
    /// The name as it was first given.
    name: JsString,
    value: JsString,
}

/// What a list's object holds.
struct Shared {
    list: RefCell<HeaderList>,
    /// What `sort_headers` returned, until the list changes.
    sorted: RefCell<Option<Value>>,
}

impl HeaderList {
    fn position(&self, name: &JsString) -> Option<usize> {
        let mut headers = self.headers.iter();
        if let Some(name) = name.as_ascii() {
            return headers.position(|it| is(&it.lower, name));
        }
        let lower = lower_case(name);
        headers.position(|it| it.lower == lower)
    }

    fn append(&mut self, name: JsString, value: JsString) {
        if is(&name, "set-cookie") {
            self.cookies.push(value.clone());
        }
        if let Some(position) = self.position(&name) {
            let header = &mut self.headers[position];
            let separator = if is(&name, "cookie") { "; " } else { ", " };
            header.value = header.value.concat(&separator.into()).concat(&value);
        } else {
            self.add(name, value);
        }
    }

    fn add(&mut self, name: JsString, value: JsString) {
        self.headers.push(Header {
            lower: lower_case(&name),
            name,
            value,
        });
    }

    fn set(&mut self, name: JsString, value: JsString) {
        if is(&name, "set-cookie") {
            self.cookies = vec![value.clone()];
        }
        if let Some(position) = self.position(&name) {
            let header = &mut self.headers[position];
            header.name = name;
            header.value = value;
        } else {
            self.add(name, value);
        }
    }

    fn remove(&mut self, name: &JsString) {
        if is(name, "set-cookie") {
            self.cookies.clear();
        }
        if let Some(position) = self.position(name) {
            self.headers.remove(position);
        }
    }

    /// The names and values, with each cookie on its own.
    fn separated<'h>(
        &self,
        headers: impl Iterator<Item = &'h Header>,
        name: impl Fn(&'h Header) -> &'h JsString,
    ) -> Vec<Value> {
        let mut pairs = Vec::with_capacity(self.headers.len());
        for header in headers {
            let name = name(header);
            if is(&header.lower, "set-cookie") {
                pairs.extend(self.cookies.iter().map(|cookie| pair(name, cookie)));
            } else {
                pairs.push(pair(name, &header.value));
            }
        }
        pairs
    }
}

/// Whether two names are the same but for case.
fn is(name: &JsString, other: &str) -> bool {
    name.len() == other.len()
        && name
            .as_ascii()
            .is_some_and(|name| name.eq_ignore_ascii_case(other))
}

fn lower_case(name: &JsString) -> JsString {
    match name.as_ascii() {
        Some(text) if !text.bytes().any(|byte| byte.is_ascii_uppercase()) => name.clone(),
        Some(text) => text.to_ascii_lowercase().into(),
        // Only Latin-1, as names are bytes.
        None => {
            let units = name.to_units().into_iter().map(|unit| match unit {
                0x41..=0x5a | 0xc0..=0xd6 | 0xd8..=0xde => unit + 0x20,
                unit => unit,
            });
            JsString::from_utf16(&units.collect::<Vec<u16>>())
        }
    }
}

fn pair(name: &JsString, value: &JsString) -> Value {
    let pair = [name, value].map(|text| Value::String(text.clone()));
    js::create_array_from_list(pair).into()
}

fn shared<'c>(call: &'c Call<'_>) -> &'c Shared {
    js::host_data(call.borrowed(0)).expect("only the library calls this, with a list")
}

/// Changes the list of a call.
fn change(call: &Call<'_>, change: impl FnOnce(&mut HeaderList)) {
    let shared = shared(call);
    change(&mut shared.list.borrow_mut());
    *shared.sorted.borrow_mut() = None;
}

/// `create_headers(prototype, other)`: a list with the headers of another one, if there is one.
pub fn create_headers(call: &Call<'_>) -> Completion {
    let list = match js::host_data::<Shared>(call.borrowed(1)) {
        Some(other) => other.list.borrow().clone(),
        None => HeaderList::default(),
    };
    let shared = Shared {
        list: RefCell::new(list),
        sorted: RefCell::new(None),
    };
    Ok(js::host_object(call.borrowed(0), Box::new(shared)).into())
}

/// `has_header(list, name)`.
pub fn has_header(call: &Call<'_>) -> Completion {
    let name = crate::text(call, 1)?;
    Ok(shared(call).list.borrow().position(&name).is_some().into())
}

/// `get_header(list, name)`: its value or `null`.
pub fn get_header(call: &Call<'_>) -> Completion {
    let name = crate::text(call, 1)?;
    let list = shared(call).list.borrow();
    Ok(list.position(&name).map_or(Value::Null, |position| {
        Value::String(list.headers[position].value.clone())
    }))
}

/// `find_header(list, name)`: its value or `null`, and `undefined` if `name` isn't a name.
pub fn find_header(call: &Call<'_>) -> Completion {
    match call.borrowed(1) {
        Value::String(name) if is_token_text(name) => get_header(call),
        _ => Ok(Value::Undefined),
    }
}

/// The name and the value of a call, if those are strings that a header can have.
fn valid_header(call: &Call<'_>) -> Option<(JsString, JsString)> {
    let (Value::String(name), Value::String(value)) = (call.borrowed(1), call.borrowed(2)) else {
        return None;
    };
    let is_valid = is_token_text(name) && value.as_ascii().is_some();
    let value = is_valid.then(|| normalized(value))?;
    (!has_line_end_in(&value)).then(|| (name.clone(), value))
}

/// `append_valid(list, name, value)`: returns whether it did, which it doesn't for a header that
/// needs conversions or errors.
pub fn append_valid(call: &Call<'_>) -> Completion {
    let header = valid_header(call);
    let is_valid = header.is_some();
    if let Some((name, value)) = header {
        change(call, |list| list.append(name, value));
    }
    Ok(is_valid.into())
}

/// `set_valid(list, name, value)`, which returns what `append_valid` does.
pub fn set_valid(call: &Call<'_>) -> Completion {
    let header = valid_header(call);
    let is_valid = header.is_some();
    if let Some((name, value)) = header {
        change(call, |list| list.set(name, value));
    }
    Ok(is_valid.into())
}

/// `append_header(list, name, value)`, of a valid header.
pub fn append_header(call: &Call<'_>) -> Completion {
    let (name, value) = (crate::text(call, 1)?, crate::text(call, 2)?);
    change(call, |list| list.append(name, value));
    Ok(Value::Undefined)
}

/// `set_header(list, name, value)`, of a valid header.
pub fn set_header(call: &Call<'_>) -> Completion {
    let (name, value) = (crate::text(call, 1)?, crate::text(call, 2)?);
    change(call, |list| list.set(name, value));
    Ok(Value::Undefined)
}

/// `delete_header(list, name)`.
pub fn delete_header(call: &Call<'_>) -> Completion {
    let name = crate::text(call, 1)?;
    change(call, |list| list.remove(&name));
    Ok(Value::Undefined)
}

/// `clear_headers(list)`.
pub fn clear_headers(call: &Call<'_>) -> Completion {
    change(call, |list| *list = HeaderList::default());
    Ok(Value::Undefined)
}

/// `list_cookies(list)`: the values of `Set-Cookie`.
pub fn list_cookies(call: &Call<'_>) -> Completion {
    let list = shared(call).list.borrow();
    let cookies = list.cookies.iter().cloned().map(Value::String);
    Ok(js::create_array_from_list(cookies).into())
}

/// `list_headers(list)`: pairs in the order they were given, with each cookie on its own.
pub fn list_headers(call: &Call<'_>) -> Completion {
    let list = shared(call).list.borrow();
    let pairs = list.separated(list.headers.iter(), |header| &header.name);
    Ok(js::create_array_from_list(pairs).into())
}

/// `combine_headers(list)`: pairs in the order they were given, with the cookies combined.
pub fn combine_headers(call: &Call<'_>) -> Completion {
    let list = shared(call).list.borrow();
    let pairs = list.headers.iter().map(|it| pair(&it.name, &it.value));
    Ok(js::create_array_from_list(pairs).into())
}

/// `sort_headers(list)`: "sort and combine". The library doesn't change what this returns.
pub fn sort_headers(call: &Call<'_>) -> Completion {
    let shared = shared(call);
    if let Some(sorted) = &*shared.sorted.borrow() {
        return Ok(sorted.clone());
    }
    let list = shared.list.borrow();
    let mut headers: Vec<&Header> = list.headers.iter().collect();
    headers.sort_by(|a, b| match (a.lower.as_ascii(), b.lower.as_ascii()) {
        (Some(a), Some(b)) => a.cmp(b),
        _ => a.lower.to_units().cmp(&b.lower.to_units()),
    });
    let pairs = list.separated(headers.into_iter(), |header| &header.lower);
    let sorted: Value = js::create_array_from_list(pairs).into();
    *shared.sorted.borrow_mut() = Some(sorted.clone());
    Ok(sorted)
}

/// `header_pairs(init, iterator)`: the names and values, one after the other, of a list of pairs
/// or a record if those are all byte strings and reading them runs no code. Otherwise
/// `undefined`. `iterator` is the list's `Symbol.iterator`.
pub fn header_pairs(call: &Call<'_>) -> Completion {
    let (init, iterator) = (call.borrowed(0), call.borrowed(1));
    let pairs = if iterator.is_nullish() {
        entries(init)
    } else {
        elements(init, iterator)
    };
    Ok(pairs.map_or(Value::Undefined, |pairs| {
        js::create_array_from_list(pairs).into()
    }))
}

fn entries(record: &Value) -> Option<Vec<Value>> {
    let mut pairs = Vec::new();
    for (key, value) in js::plain_entries(record)? {
        if matches!(key, PropertyKey::Symbol(_)) {
            return None;
        }
        pairs.extend([byte_string(key.to_value())?, byte_string(value)?]);
    }
    Some(pairs)
}

fn elements(list: &Value, iterator: &Value) -> Option<Vec<Value>> {
    let mut pairs = Vec::new();
    for pair in js::plain_elements(list, iterator)? {
        // Pairs are lists too, which are read the same way if they have the same iterator.
        let [name, value] = <[Value; 2]>::try_from(js::plain_elements(&pair, iterator)?).ok()?;
        pairs.extend([byte_string(name)?, byte_string(value)?]);
    }
    Some(pairs)
}

fn byte_string(value: Value) -> Option<Value> {
    let Value::String(text) = &value else {
        return None;
    };
    let is_it = text.as_ascii().is_some() || text.to_units().iter().all(|unit| *unit <= 0xff);
    is_it.then_some(value)
}

/// `append_pairs(list, pairs)`: appends what `header_pairs` returned, as far as the headers are
/// valid. Returns the index of the first that isn't, or -1.
pub fn append_pairs(call: &Call<'_>) -> Completion {
    let shared = shared(call);
    *shared.sorted.borrow_mut() = None;
    let pairs = js::create_list_from_array_like(call.borrowed(1))?;
    let mut invalid = -1.0;
    let mut own = shared.list.borrow_mut();
    for (index, [name, value]) in pairs.as_chunks().0.iter().enumerate() {
        let (name, value) = (js::to_string(name)?, js::to_string(value)?);
        let value = normalized(&value);
        if !is_token_text(&name) || has_line_end_in(&value) {
            invalid = f64::from(u32::try_from(index * 2).unwrap_or(u32::MAX));
            break;
        }
        own.append(name, value);
    }
    Ok(invalid.into())
}
