//! `PerformanceEntry`, and what all kinds of entries have.

use trioxide_ecma::{self as js, Attributes, Call, Code, Completion, JsString, Object, Value};

use super::{GETTER, resource::Resource, show, with_classes};
use crate::common::{get, illegal_constructor, invalid_this, object};

/// An entry of any class.
pub(super) struct Entry {
    pub name: Value,
    pub kind: JsString,
    pub start: f64,
    pub duration: f64,
    pub more: More,
}

/// What only some entries have.
pub(super) enum More {
    /// Of those of Node's own.
    Node(Value),
    Mark(Value),
    Measure(Value),
    Resource(Box<Resource>),
}

pub(super) fn entry_of(value: &Value) -> Option<&Entry> {
    js::host_data(value)
}

fn this<'c>(call: &'c Call<'_>) -> Completion<&'c Entry> {
    entry_of(call.this).ok_or_else(|| invalid_this("PerformanceEntry"))
}

/// The properties of an entry, as it says them itself.
fn to_object(call: &Call<'_>) -> Completion<Object> {
    let get = |name| get(call.this, name);
    Ok(object([
        ("name", get("name")?),
        ("entryType", get("entryType")?),
        ("startTime", get("startTime")?),
        ("duration", get("duration")?),
    ]))
}

fn custom() -> js::Symbol {
    js::shared_symbol("nodejs.util.inspect.custom")
}

pub(super) fn make_class() -> Completion<(Object, Object)> {
    let made = js::native_class("PerformanceEntry", 0, None, |_| Err(illegal_constructor()))?;
    let prototype = &made.1;
    let accessors: [(&str, Code); 4] = [
        ("name", |call| Ok(this(call)?.name.clone())),
        ("entryType", |call| Ok(this(call)?.kind.clone().into())),
        ("startTime", |call| Ok(this(call)?.start.into())),
        ("duration", |call| Ok(this(call)?.duration.into())),
    ];
    for (name, get) in accessors {
        prototype.define_accessor(name, get, None, GETTER);
    }
    prototype.define_functions(&[("toJSON", 0, |call| {
        this(call)?;
        Ok(to_object(call)?.into())
    })]);
    prototype.define_symbol_method(custom(), 3, |call| {
        let name = js::to_string(&get(&get(call.this, "constructor")?, "name")?)?;
        show(call, &name.to_string(), || {
            js::Method::member(call.this, js::site!("toJSON"))?.call(&[], "toJSON")
        })
    });
    Ok(made)
}

/// The classes of entries with a detail.
const DETAILED: [&str; 3] = [
    "PerformanceNodeEntry",
    "PerformanceMark",
    "PerformanceMeasure",
];
const NODE: usize = 0;
pub(super) const MARK: usize = 1;
pub(super) const MEASURE: usize = 2;

/// The detail of an entry of one of the classes in [`DETAILED`].
fn detail<const CLASS: usize>(call: &Call<'_>) -> Completion {
    match (entry_of(call.this).map(|entry| &entry.more), CLASS) {
        (Some(More::Node(detail)), NODE)
        | (Some(More::Mark(detail)), MARK)
        | (Some(More::Measure(detail)), MEASURE) => Ok(detail.clone()),
        _ => Err(invalid_this(DETAILED[CLASS])),
    }
}

/// Adds what the classes of entries with a detail have.
pub(super) fn add_detail<const CLASS: usize>(prototype: &Object, attributes: Attributes) {
    prototype.define_accessor("detail", detail::<CLASS>, None, attributes);
    prototype.define_methods(&[("toJSON", 0, |call| {
        let detail = detail::<CLASS>(call)?;
        let own = to_object(call)?;
        own.define_value("detail", detail, Attributes::ALL);
        Ok(own.into())
    })]);
}

pub(super) fn make_node_class(entry: &Object) -> Completion<(Object, Object)> {
    let name = DETAILED[NODE];
    let made = js::native_class(name, 0, Some(entry), |_| Err(illegal_constructor()))?;
    add_detail::<NODE>(&made.1, Attributes::CONFIGURABLE);
    Ok(made)
}

/// The object for an entry.
pub(super) fn create(entry: Entry) -> Value {
    let prototype = with_classes(|classes| {
        let class = match entry.more {
            More::Node(_) => &classes.node_entry,
            More::Mark(_) => &classes.mark,
            More::Measure(_) => &classes.measure,
            More::Resource(_) => &classes.resource,
        };
        Value::from(&class.1)
    });
    js::host_object(&prototype, Box::new(entry)).into()
}
