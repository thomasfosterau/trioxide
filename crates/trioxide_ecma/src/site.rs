//! Property accesses in compiled code, which remember where they found the property.
//!
//! An access usually sees objects of one shape. While it does, the property is in the same place
//! each time, so nothing has to be looked up.

use std::cell::Cell;

use crate::{
    Completion, PropertyKey, Value, get_v, key, known_number,
    properties::{Layout, Shape},
    put_value,
};

/// One place in the program that reads or writes the property under a fixed key.
#[derive(Debug)]
pub struct Site {
    pub(crate) key: PropertyKey,
    pub(crate) is_length: bool,
    pub(crate) found: Cell<Option<Found>>,
}

/// Where an access found its property.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Found {
    /// The object's shape.
    pub(crate) shape: &'static Shape,
    /// The layout of its prototype, if that is what has the property.
    pub(crate) holder: Option<Layout>,
    pub(crate) position: usize,
    /// Whether an assignment can go there: the object has it itself, and it isn't read-only.
    pub(crate) is_writable: bool,
}

impl Site {
    /// The access to `name`, which lives as long as the program. For [`site!`](crate::site!).
    pub fn new(name: &str) -> &'static Self {
        let key = PropertyKey::from(name);
        Box::leak(Box::new(Self {
            is_length: key == key!("length"),
            key,
            found: Cell::new(None),
        }))
    }
}

/// The [`Site`] of a property access.
#[macro_export]
macro_rules! site {
    ($text:literal) => {{
        ::std::thread_local!(static SITE: &'static $crate::Site = $crate::Site::new($text));
        SITE.with(|site| *site)
    }};
}

/// [`get_v`] of a property with a fixed name.
#[inline]
pub fn get_v_at(value: &Value, site: &'static Site) -> Completion {
    if let Value::Object(object) = value {
        if let Some(found) = object.get_at(site) {
            return Ok(found);
        }
        if site.is_length
            && let Some(array) = object.as_array()
        {
            return Ok(array.length().into());
        }
    }
    get_v(value, &site.key)
}

/// [`put_value`] of a property with a fixed name.
#[inline]
pub fn put_value_at(value: &Value, site: &'static Site, new: Value) -> Completion<()> {
    let new = match value {
        Value::Object(object) => match object.set_at(site, new) {
            Ok(()) => return Ok(()),
            Err(new) => new,
        },
        _ => new,
    };
    put_value(value, &site.key, new)
}

/// [`get_v_at`] of a property that the compiler proved to be a Number.
#[inline]
pub fn get_number_at(value: &Value, site: &'static Site) -> Completion<f64> {
    if let Value::Object(object) = value
        && let Some(number) = object.number_at(site)
    {
        return Ok(number);
    }
    Ok(known_number(&get_v_at(value, site)?))
}

/// [`put_value_at`] of a Number.
#[inline]
pub fn put_number_at(value: &Value, site: &'static Site, new: f64) -> Completion<()> {
    if let Value::Object(object) = value
        && object.set_number_at(site, new)
    {
        return Ok(());
    }
    put_value_at(value, site, Value::Number(new))
}

#[cfg(test)]
mod tests {
    use super::Site;
    use super::{get_v_at, put_value_at};
    use crate::{Attributes, Object, Property, Value, put_value, realm::intrinsics};

    fn object(prototype: Option<Object>, names: &[&str]) -> Value {
        let _ = intrinsics();
        let object = Object::create(prototype);
        for name in names {
            object.store(
                &(*name).into(),
                Property::data(Value::String((*name).into()), Attributes::ALL),
            );
        }
        object.into()
    }

    fn read(site: &'static Site, value: &Value) -> String {
        match get_v_at(value, site).unwrap() {
            Value::String(text) => text.to_string(),
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn finds_the_property_whatever_the_shape() {
        crate::heap::start();
        let site = Site::new("x");
        let shapes = [object(None, &["x", "y"]), object(None, &["y", "x"])];
        let without = object(None, &["y"]);
        for _ in 0..3 {
            for value in &shapes {
                assert_eq!(read(site, value), "x");
                assert_eq!(read(site, value), "x");
            }
            assert_eq!(read(site, &without), "undefined");
        }
    }

    #[test]
    fn follows_changes_of_the_prototype() {
        crate::heap::start();
        let site = Site::new("m");
        let parent = object(None, &["m"]);
        let other = object(None, &["a", "m"]);
        let child = object(parent.as_object().cloned(), &["own"]);
        assert_eq!(read(site, &child), "m");
        assert_eq!(read(site, &child), "m");
        put_value(&parent, &"m".into(), 1.0.into()).unwrap();
        assert_eq!(read(site, &child), "1");
        let object = child.as_object().unwrap();
        object.set_prototype_of(other.as_object().cloned()).unwrap();
        assert_eq!(read(site, &child), "m");
        object.set_prototype_of(None).unwrap();
        assert_eq!(read(site, &child), "undefined");
        object
            .set_prototype_of(parent.as_object().cloned())
            .unwrap();
        parent.as_object().unwrap().delete(&"m".into()).unwrap();
        assert_eq!(read(site, &child), "undefined");
        put_value(&child, &"m".into(), 2.0.into()).unwrap();
        assert_eq!(read(site, &child), "2");
    }

    #[test]
    fn follows_changes_of_a_prototype_with_its_own_keys() {
        crate::heap::start();
        let site = Site::new("push");
        let array: Value = crate::create_array_from_list([]).into();
        let prototype = &intrinsics().array_prototype;
        let push = prototype.get_own_property(&"push".into()).unwrap().unwrap();
        let is_push = |value: &Value| {
            let found = get_v_at(value, site).unwrap();
            matches!(found, Value::Object(function) if function.is_callable())
        };
        assert!(is_push(&array));
        assert!(is_push(&array));
        // A new value in the same place.
        let property = |text: &str| Property::data(Value::String(text.into()), Attributes::ALL);
        prototype.store(&"push".into(), property("new"));
        assert_eq!(read(site, &array), "new");
        // Another place.
        prototype.delete(&"concat".into()).unwrap();
        assert_eq!(read(site, &array), "new");
        prototype.delete(&"push".into()).unwrap();
        assert_eq!(read(site, &array), "undefined");
        prototype.store(&"push".into(), push);
        assert!(is_push(&array));
        put_value(&array, &"push".into(), Value::String("own".into())).unwrap();
        assert_eq!(read(site, &array), "own");
    }

    #[test]
    fn a_write_respects_read_only_properties() {
        crate::heap::start();
        let site = Site::new("x");
        let open = object(None, &["x"]);
        let frozen = object(None, &["x"]);
        put_value_at(&open, site, 1.0.into()).unwrap();
        put_value_at(&open, site, 2.0.into()).unwrap();
        frozen
            .as_object()
            .unwrap()
            .store(&"x".into(), Property::data(Value::Null, Attributes::NONE));
        assert!(put_value_at(&frozen, site, 3.0.into()).is_err());
        assert_eq!(read(site, &open), "2");
        assert_eq!(read(site, &frozen), "null");
    }
}
