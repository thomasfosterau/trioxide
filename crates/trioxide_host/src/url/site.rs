//! The class `URL`.

use std::{
    cell::{OnceCell, RefCell},
    rc::Rc,
};

use trioxide_ecma::{
    self as js, Attributes, Call, Code, Completion, ErrorKind, JsString, Object, Throw, Value,
};

use super::{
    Address, SEARCH, base, check_count, define_class, is_too_deep,
    params::{self, Query},
};
use crate::optional::required_part;

thread_local!(static PROTOTYPE: OnceCell<Object> = const { OnceCell::new() });

/// What a `URL` holds.
struct Site {
    /// Its `searchParams` change it too.
    address: Rc<RefCell<Address>>,
    /// Its `searchParams` once something used them, and what is in them. The object doesn't refer to
    /// this one, so there is no cycle unless a program makes one.
    params: RefCell<Option<(Value, Rc<Query>)>>,
}

impl Address {
    /// The query without its `?`.
    fn query(&self) -> JsString {
        let search = self.part(SEARCH);
        search.substring(1.min(search.len()), search.len())
    }
}

impl Site {
    fn of(value: &Value) -> Completion<&Self> {
        js::host_data(value).ok_or_else(not_a_url)
    }

    /// Gives `searchParams` what the query has now.
    fn reload(&self) {
        if let Some((_, query)) = &*self.params.borrow() {
            query.parse(&self.address.borrow().query());
        }
    }
}

#[cold]
fn not_a_url() -> Throw {
    js::type_error("Receiver must be an instance of class URL")
}

#[cold]
pub(crate) fn invalid(input: Option<&JsString>, base: Option<JsString>) -> Throw {
    let error = js::coded_error(ErrorKind::Type, "ERR_INVALID_URL", "Invalid URL").into_value();
    if let Value::Object(error) = &error {
        for (name, value) in [("input", input.cloned()), ("base", base)] {
            if let Some(value) = value {
                error.define_value(name, value, Attributes::ALL);
            }
        }
    }
    Throw::new(error)
}

fn default_prototype() -> Object {
    PROTOTYPE.with(|own| own.get().cloned().unwrap_or_default())
}

fn object(prototype: Object, address: Address) -> Value {
    let site = Site {
        address: Rc::new(RefCell::new(address)),
        params: RefCell::new(None),
    };
    js::host_object(&prototype.into(), Box::new(site)).into()
}

/// `new URL(url, base)`.
fn construct(call: &Call<'_>) -> Completion {
    if call.new_target.is_none() {
        let message = "Class constructor URL cannot be invoked without 'new'";
        return Err(js::type_error(message));
    }
    check_count(call, &["url"])?;
    let input = js::to_string(call.borrowed(0))?;
    let base = base(call)?;
    let Some(address) = Address::parse(&input, base.as_ref()) else {
        return Err(invalid(Some(&input), base));
    };
    let prototype = js::prototype_for(call, &default_prototype())?;
    Ok(object(prototype, address))
}

/// What the static methods that take a URL and a base got.
fn given(call: &Call<'_>) -> Completion<Option<Address>> {
    check_count(call, &["url"])?;
    let input = js::to_string(call.borrowed(0))?;
    Ok(Address::parse(&input, base(call)?.as_ref()))
}

fn can_parse(call: &Call<'_>) -> Completion {
    Ok(given(call)?.is_some().into())
}

fn parse(call: &Call<'_>) -> Completion {
    let address = given(call)?;
    Ok(address.map_or(Value::Null, |it| object(default_prototype(), it)))
}

fn create_object_url(call: &Call<'_>) -> Completion {
    let urls = required_part(&"objectUrls".into(), "URL.createObjectURL")?;
    js::Method::member(&urls, js::site!("create"))?.call(&[call.argument(0)], "create")
}

fn revoke_object_url(call: &Call<'_>) -> Completion {
    check_count(call, &["url"])?;
    let urls = required_part(&"objectUrls".into(), "URL.revokeObjectURL")?;
    js::Method::member(&urls, js::site!("revoke"))?.call(&[call.argument(0)], "revoke")?;
    Ok(Value::Undefined)
}

fn part<const PART: usize>(call: &Call<'_>) -> Completion {
    let site = Site::of(call.this)?;
    Ok(Value::String(site.address.borrow().part(PART)))
}

fn set_part<const PART: usize>(call: &Call<'_>) -> Completion {
    let site = Site::of(call.this)?;
    let value = js::to_string(call.borrowed(0))?.to_string();
    site.address.borrow_mut().set(PART, &value);
    if PART == SEARCH {
        site.reload();
    }
    Ok(Value::Undefined)
}

fn set_href(call: &Call<'_>) -> Completion {
    let site = Site::of(call.this)?;
    let href = js::to_string(call.borrowed(0))?;
    let address = Address::parse(&href, None).ok_or_else(|| invalid(None, None))?;
    *site.address.borrow_mut() = address;
    site.reload();
    Ok(Value::Undefined)
}

/// `searchParams`, the same each time.
fn search_params(call: &Call<'_>) -> Completion {
    let site = Site::of(call.this)?;
    let mut own = site.params.borrow_mut();
    let (object, _) = own.get_or_insert_with(|| {
        let query = Rc::new(Query::default());
        query.parse(&site.address.borrow().query());
        let object = params::of_address(Rc::clone(&query), Rc::clone(&site.address));
        (object, query)
    });
    Ok(object.clone())
}

/// The properties of a URL in the order in which it has and shows them.
const PARTS: [(&str, Code, Option<Code>); 12] = [
    ("href", part::<0>, Some(set_href)),
    ("origin", part::<1>, None),
    ("protocol", part::<2>, Some(set_part::<2>)),
    ("username", part::<3>, Some(set_part::<3>)),
    ("password", part::<4>, Some(set_part::<4>)),
    ("host", part::<5>, Some(set_part::<5>)),
    ("hostname", part::<6>, Some(set_part::<6>)),
    ("port", part::<7>, Some(set_part::<7>)),
    ("pathname", part::<8>, Some(set_part::<8>)),
    ("search", part::<SEARCH>, Some(set_part::<SEARCH>)),
    ("searchParams", search_params, None),
    ("hash", part::<10>, Some(set_part::<10>)),
];

/// `url[inspect.custom](depth, options, inspect)`.
fn shown(call: &Call<'_>) -> Completion {
    if is_too_deep(call) {
        return Ok(call.this.clone());
    }
    let parts = Object::new();
    for (name, ..) in PARTS {
        let value = js::get_v(call.this, &name.into())?;
        parts.define_value(name, value, Attributes::ALL);
    }
    let class = js::get_v_at(call.this, js::site!("constructor"))?;
    let name = js::to_string(&js::get_v_at(&class, js::site!("name"))?)?;
    let arguments = [parts.into(), call.argument(1)];
    let text = js::call(call.borrowed(2), &Value::Undefined, &arguments)?;
    Ok(format!("{name} {}", js::to_string(&text)?).into())
}

/// The class, which is global from then on.
pub(super) fn make_class() -> Completion<Object> {
    let (constructor, prototype) = js::native_class("URL", 1, None, construct)?;
    constructor.define_functions(&[
        ("parse", 1, parse),
        ("canParse", 1, can_parse),
        ("createObjectURL", 1, create_object_url),
        ("revokeObjectURL", 1, revoke_object_url),
    ]);
    prototype.define_functions(&[("toString", 0, part::<0>)]);
    for (name, get, set) in PARTS {
        prototype.define_accessor(name, get, set, Attributes::ALL);
    }
    prototype.define_functions(&[("toJSON", 0, part::<0>)]);
    let custom = js::shared_symbol("nodejs.util.inspect.custom");
    prototype.define_symbol_method(custom, 3, shown);
    define_class("URL", &constructor, &prototype);
    PROTOTYPE.with(|own| {
        own.get_or_init(|| prototype);
    });
    Ok(constructor)
}
