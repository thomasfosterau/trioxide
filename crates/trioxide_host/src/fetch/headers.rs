//! `Headers` and header lists (Fetch Standard §2.2.2 and §5.1).

use std::{cell::RefCell, rc::Rc};

use trioxide_ecma::{
    self as js, Call, Completion, Face, Header, Instance, JsString, Object, PropertyKey, Value,
};

use crate::webidl::{
    define_iterable, failure, for_each, is_object, not_convertible, require_arguments, show_as,
    this, to_byte_string, to_sequence,
};
use crate::{
    http::{has_line_end, is_name, normalized},
    web_streams::common::{Class, Member, check_new, constructed, faces, record},
};

/// The headers of a list. Those whose names only differ in case are combined.
#[derive(Default, Clone)]
struct List {
    headers: Vec<Entry>,
    /// The values of `Set-Cookie`, which can't be combined.
    cookies: Vec<JsString>,
}

#[derive(Clone)]
struct Entry {
    /// The name in lower case.
    lower: JsString,
    /// The name as it was first given.
    name: JsString,
    value: JsString,
}

impl List {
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
        self.headers.push(Entry {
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
        &'h self,
        headers: impl Iterator<Item = &'h Entry>,
        name: impl Fn(&'h Entry) -> &'h JsString,
    ) -> Vec<[JsString; 2]> {
        let mut texts = Vec::with_capacity(self.headers.len());
        for header in headers {
            let name = name(header);
            let mut add = |value: &JsString| texts.push([name.clone(), value.clone()]);
            if is(&header.lower, "set-cookie") {
                self.cookies.iter().for_each(add);
            } else {
                add(&header.value);
            }
        }
        texts
    }

    /// "Sort and combine".
    fn sorted(&self) -> Vec<[JsString; 2]> {
        let mut headers: Vec<&Entry> = self.headers.iter().collect();
        headers.sort_by(|a, b| match (a.lower.as_ascii(), b.lower.as_ascii()) {
            (Some(a), Some(b)) => a.cmp(b),
            _ => a.lower.to_units().cmp(&b.lower.to_units()),
        });
        self.separated(headers.into_iter(), |header| &header.lower)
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

/// A header list, which an object of `Headers` and a request or response share.
#[derive(Default)]
pub(crate) struct HeaderList {
    list: RefCell<List>,
    /// The headers as iterators give them, sorted and combined, until the list changes.
    sorted: RefCell<Option<Vec<[JsString; 2]>>>,
}

impl Clone for HeaderList {
    fn clone(&self) -> Self {
        Self {
            list: RefCell::new(self.list.borrow().clone()),
            sorted: RefCell::default(),
        }
    }
}

impl HeaderList {
    fn change(&self, change: impl FnOnce(&mut List)) {
        change(&mut self.list.borrow_mut());
        *self.sorted.borrow_mut() = None;
    }

    pub(crate) fn has(&self, name: &str) -> bool {
        self.list.borrow().position(&name.into()).is_some()
    }

    pub(crate) fn get(&self, name: &JsString) -> Option<JsString> {
        let list = self.list.borrow();
        list.position(name)
            .map(|position| list.headers[position].value.clone())
    }

    /// Adds a valid header.
    pub(crate) fn append(&self, name: impl Into<JsString>, value: impl Into<JsString>) {
        self.change(|list| list.append(name.into(), value.into()));
    }

    pub(crate) fn set(&self, name: impl Into<JsString>, value: impl Into<JsString>) {
        self.change(|list| list.set(name.into(), value.into()));
    }

    pub(crate) fn delete(&self, name: &str) {
        self.change(|list| list.remove(&name.into()));
    }

    pub(crate) fn clear(&self) {
        self.change(|list| *list = List::default());
    }

    /// Takes the headers of another list instead.
    #[cfg(feature = "workers")]
    pub(crate) fn replace(&self, other: Self) {
        self.change(|list| *list = other.list.into_inner());
    }

    /// The headers in the order they were given, with each cookie on its own.
    pub(crate) fn separated(&self) -> Vec<[JsString; 2]> {
        let list = self.list.borrow();
        list.separated(list.headers.iter(), |header| &header.name)
    }

    /// The headers in the order they were given, with the cookies combined.
    pub(crate) fn combined(&self) -> Vec<[JsString; 2]> {
        let list = self.list.borrow();
        let headers = list.headers.iter();
        headers
            .map(|it| [it.name.clone(), it.value.clone()])
            .collect()
    }

    /// A header by its place among those sorted and combined.
    fn sorted_at(&self, index: usize) -> Option<(Value, Value)> {
        let mut sorted = self.sorted.borrow_mut();
        let sorted = sorted.get_or_insert_with(|| self.list.borrow().sorted());
        let [name, value] = sorted.get(index)?;
        Some((Value::String(name.clone()), Value::String(value.clone())))
    }
}

/// What stands behind an object of `Headers`.
pub(crate) struct Headers {
    header: Header,
    face: Face,
    pub(crate) list: Rc<HeaderList>,
    pub(crate) is_immutable: bool,
}

record!(Headers, |_own| &FACES, [], |_this, _links| {});

const NAME: &str = "Headers";

thread_local! {
    static CLASS: Class = make_class();
    static ITERATORS: js::PairIterators = {
        let prototype = Object::create(Some(js::iterator_prototype()));
        let iterators = js::PairIterators::new(prototype.clone(), NAME);
        prototype.to_string_tag("Headers Iterator");
        iterators
    };
    /// The method `entries`, which iterates headers unless a program changed that.
    static ENTRIES: Value = CLASS.with(|class| {
        js::get_v_at(&(&class.prototype).into(), js::site!("entries")).unwrap_or_default()
    });
}

faces! { CLASS = FACES }

fn make_class() -> Class {
    let class = Class::new(
        NAME,
        0,
        construct,
        &[
            Member::Method("append", 2, append),
            Member::Method("delete", 1, delete),
            Member::Method("get", 1, get),
            Member::Method("has", 1, has),
            Member::Method("set", 2, set),
            Member::Method("getSetCookie", 0, |call| {
                let headers = this::<Headers>(call)?;
                let list = headers.list.list.borrow();
                let cookies = list.cookies.iter().cloned().map(Value::String);
                Ok(js::create_array_from_list(cookies).into())
            }),
        ],
        |call| {
            let own = Object::new();
            for [name, value] in this::<Headers>(call)?.list.combined() {
                own.define_value(&name, value, js::Attributes::ALL);
            }
            show_as(call, NAME, &own, None)
        },
    );
    let methods: [js::Code; 4] = [
        |call| iterate(call, 0),
        |call| iterate(call, 1),
        |call| iterate(call, 2),
        |call| {
            let headers = this::<Headers>(call)?;
            for_each(call, NAME, |index| headers.list.sorted_at(index))
        },
    ];
    define_iterable(&class.prototype, methods);
    js::set_clone_steps(&class.prototype, Value::Null);
    class.tagged(NAME)
}

pub(super) fn class() -> Object {
    CLASS.with(|it| it.constructor.clone())
}

/// The object of a header list.
pub(crate) fn create(list: Rc<HeaderList>, is_immutable: bool) -> Instance<Headers> {
    Instance::new(Headers {
        header: Header::new(),
        face: Face::default(),
        list,
        is_immutable,
    })
}

fn construct(call: &Call<'_>) -> Completion {
    check_new(call, NAME)?;
    let list = HeaderList::default();
    let init = call.borrowed(0);
    if !init.is_undefined() {
        fill(&list, to_headers_init(init, "Headers contructor", "init")?)?;
    }
    let headers = create(Rc::new(list), false);
    CLASS.with(|class| constructed(call, &headers, &class.prototype))
}

fn iterate(call: &Call<'_>, part: u32) -> Completion {
    let list = Rc::clone(&this::<Headers>(call)?.list);
    Ok(ITERATORS.with(|it| it.over(part, move |index| list.sorted_at(index))))
}

/// A name that a call has as its first argument.
fn checked_name(call: &Call<'_>, prefix: &str) -> Completion<JsString> {
    if let Value::String(name) = call.borrowed(0)
        && is_name(name)
    {
        return Ok(name.clone());
    }
    require_arguments(call, 1, prefix)?;
    let name = to_byte_string(call.borrowed(0), prefix, "name")?;
    check_name(&name, prefix)?;
    Ok(name)
}

fn check_name(name: &JsString, prefix: &str) -> Completion<()> {
    if is_name(name) {
        return Ok(());
    }
    let message = format!("\"{name}\" is an invalid header name.");
    Err(failure(prefix, &message))
}

/// The value as a list has it, for a name and a value that may be a header.
fn checked_value(name: &JsString, value: &JsString, prefix: &str) -> Completion<JsString> {
    let value = normalized(value);
    check_name(name, prefix)?;
    if has_line_end(&value) {
        let message = format!("\"{value}\" is an invalid header value.");
        return Err(failure(prefix, &message));
    }
    Ok(value)
}

impl Headers {
    fn check_mutable(&self) -> Completion<()> {
        if self.is_immutable {
            return Err(js::type_error("immutable"));
        }
        Ok(())
    }
}

/// The valid header that a call has as arguments.
fn checked_header(call: &Call<'_>, prefix: &str) -> Completion<[JsString; 2]> {
    require_arguments(call, 2, prefix)?;
    let name = to_byte_string(call.borrowed(0), prefix, "name")?;
    let value = to_byte_string(call.borrowed(1), prefix, "value")?;
    let value = checked_value(&name, &value, prefix)?;
    Ok([name, value])
}

fn append(call: &Call<'_>) -> Completion {
    let headers = this::<Headers>(call)?;
    let [name, value] = checked_header(call, "Headers.append")?;
    headers.check_mutable()?;
    headers.list.append(name, value);
    Ok(Value::Undefined)
}

fn set(call: &Call<'_>) -> Completion {
    let headers = this::<Headers>(call)?;
    let [name, value] = checked_header(call, "Headers.set")?;
    headers.check_mutable()?;
    headers.list.set(name, value);
    Ok(Value::Undefined)
}

fn delete(call: &Call<'_>) -> Completion {
    let headers = this::<Headers>(call)?;
    let name = checked_name(call, "Headers.delete")?;
    headers.check_mutable()?;
    headers.list.change(|list| list.remove(&name));
    Ok(Value::Undefined)
}

fn get(call: &Call<'_>) -> Completion {
    let headers = this::<Headers>(call)?;
    let value = headers.list.get(&checked_name(call, "Headers.get")?);
    Ok(value.map_or(Value::Null, Value::String))
}

fn has(call: &Call<'_>) -> Completion {
    let headers = this::<Headers>(call)?;
    let name = checked_name(call, "Headers.has")?;
    Ok(headers.list.list.borrow().position(&name).is_some().into())
}

/// Names and values. A list that a program gave can have pairs that aren't any.
pub(crate) enum HeadersInit {
    Pairs(Vec<[JsString; 2]>),
    Lists(Vec<Vec<JsString>>),
}

/// Appends headers, of which some may be invalid.
pub(crate) fn fill(list: &HeaderList, init: HeadersInit) -> Completion<()> {
    let append = |name: JsString, value: &JsString| {
        let value = checked_value(&name, value, "Headers.append")?;
        list.append(name, value);
        Ok(())
    };
    match init {
        HeadersInit::Pairs(pairs) => {
            for [name, value] in pairs {
                append(name, &value)?;
            }
        }
        HeadersInit::Lists(lists) => {
            for pair in lists {
                let length = pair.len();
                let [name, value] = <[JsString; 2]>::try_from(pair).map_err(|_| {
                    let message =
                        format!("expected name/value pair to be length 2, found {length}.");
                    failure("Headers constructor", &message)
                })?;
                append(name, &value)?;
            }
        }
    }
    Ok(())
}

/// Web IDL's `HeadersInit`.
pub(crate) fn to_headers_init(
    value: &Value,
    prefix: &str,
    argument: &str,
) -> Completion<HeadersInit> {
    if !is_object(value) {
        let types = [
            "sequence<sequence<ByteString>>",
            "record<ByteString, ByteString>",
        ];
        return Err(not_convertible("Headers constructor", "Argument 1", &types));
    }
    let iterator = js::get_v(value, &js::Symbol::iterator().into())?;
    if let Some(headers) = js::instance_behind::<Headers>(value)
        && ENTRIES.with(|entries| js::is_strictly_equal(entries, &iterator))
    {
        return Ok(HeadersInit::Pairs(headers.list.separated()));
    }
    let plain = if iterator.is_nullish() {
        plain_record(value)
    } else {
        plain_pairs(value, &iterator)
    };
    if let Some(pairs) = plain {
        return Ok(HeadersInit::Pairs(pairs));
    }
    if crate::functions::is_function(&iterator) {
        let lists = to_sequence(
            value,
            (prefix, argument),
            Some(iterator),
            |pair, argument| {
                to_sequence(pair, (prefix, argument), None, |text, argument| {
                    to_byte_string(text, prefix, argument)
                })
            },
        );
        return Ok(HeadersInit::Lists(lists?));
    }
    let mut pairs = Vec::new();
    for key in value
        .as_object()
        .map(Object::own_property_keys)
        .transpose()?
        .unwrap_or_default()
    {
        let name = to_byte_string(&key.to_value(), prefix, argument)?;
        let own = to_byte_string(&js::get_v(value, &key)?, prefix, argument)?;
        pairs.push([name, own]);
    }
    Ok(HeadersInit::Pairs(pairs))
}

/// The names and values of a record if all are byte strings and reading them runs no code.
fn plain_record(record: &Value) -> Option<Vec<[JsString; 2]>> {
    let entries = js::plain_entries(record)?.into_iter();
    entries
        .map(|(key, value)| {
            let is_symbol = matches!(key, PropertyKey::Symbol(_));
            (!is_symbol).then(|| Some([byte_string(key.to_value())?, byte_string(value)?]))?
        })
        .collect()
}

/// The same for a list of pairs. `iterator` is its `Symbol.iterator`.
fn plain_pairs(list: &Value, iterator: &Value) -> Option<Vec<[JsString; 2]>> {
    let pairs = js::plain_elements(list, iterator)?.into_iter();
    pairs
        .map(|pair| {
            // Pairs are lists too, which are read the same way if they have the same iterator.
            let [name, value] =
                <[Value; 2]>::try_from(js::plain_elements(&pair, iterator)?).ok()?;
            Some([byte_string(name)?, byte_string(value)?])
        })
        .collect()
}

fn byte_string(value: Value) -> Option<JsString> {
    let Value::String(text) = value else {
        return None;
    };
    let is_it = text.as_ascii().is_some() || text.to_units().iter().all(|unit| *unit <= 0xff);
    is_it.then_some(text)
}
