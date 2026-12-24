//! Property accesses in compiled code, which remember where they found the property.
//!
//! An access usually sees objects of one shape. While it does, the property is in the same place
//! each time, so nothing has to be looked up.

use std::cell::{Cell, OnceCell};

use crate::{
    Completion, Object, PropertyKey, Value,
    builtins::typed_array::numeric_index,
    get_v, key, known_number,
    object::Data,
    operations::prototype_of_primitive,
    properties::{Layout, Shape},
    put_value,
};

/// How many more kinds of objects than one an access remembers.
const MORE: usize = 3;

/// One place in the program that reads or writes the property under a fixed key.
#[derive(Debug)]
pub struct Site {
    pub(crate) key: PropertyKey,
    pub(crate) is_length: bool,
    /// Whether typed arrays take the key for an index.
    pub(crate) is_numeric: bool,
    first: Entry,
    /// What it found in objects of other kinds than the first.
    more: OnceCell<Box<[Entry; MORE]>>,
    /// Which of `more` is the next to go.
    next: Cell<usize>,
}

/// The layout of an object's own properties, and where an access found its property then.
#[derive(Debug, Default)]
struct Entry {
    layout: Cell<Option<Layout>>,
    place: Cell<Option<Place>>,
    /// The position in `place` if the property is the object's own, for speed.
    own: Cell<Option<usize>>,
}

impl Entry {
    #[inline]
    fn find(&self, layout: Layout, is_it: impl Fn(&Place) -> bool) -> Option<Place> {
        if self.layout.get() != Some(layout) {
            return None;
        }
        self.place.get().filter(is_it)
    }

    /// Whether this is empty, no longer holds, or is of the same objects as what was just found.
    fn is_replaced_by(&self, layout: Layout, place: &Place) -> bool {
        let Some(old) = self.place.get() else {
            return true;
        };
        let is_same = self.layout.get() == Some(layout);
        match (old.chain(), place.chain()) {
            (Some(old), Some(new)) => {
                old.version != new.version || is_same && old.first == new.first
            }
            _ => is_same,
        }
    }
}

/// Where an access found its property, in objects of one layout.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Place {
    /// It is the object's own.
    Own { position: usize, is_writable: bool },
    /// It is that of an object in the prototype chain, which holds it while the chain is as it
    /// was.
    Inherited {
        chain: Chain,
        holder: *const Data,
        position: usize,
    },
    /// There is none.
    Missing(Chain),
    /// An assignment adds it to the object, which then has this shape.
    Added { chain: Chain, shape: &'static Shape },
}

/// What a prototype chain was like.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Chain {
    /// The object's prototype.
    pub(crate) first: *const Data,
    /// How often any chain that an access looked at had changed.
    pub(crate) version: u64,
}

impl Site {
    /// The access to `name`, which lives as long as the program. For [`site!`](crate::site!).
    pub fn new(name: &str) -> &'static Self {
        Self::of(name.into())
    }

    /// The access to the property under `key`, which must not be an array index.
    pub(crate) fn of(key: PropertyKey) -> &'static Self {
        crate::lasting::keep(Self {
            is_length: key == key!("length"),
            is_numeric: numeric_index(&key).is_some(),
            key,
            first: Entry::default(),
            more: OnceCell::new(),
            next: Cell::new(0),
        })
    }

    /// The position of the property that the access found first, if that was the own one of an
    /// object of this layout.
    #[inline]
    pub(crate) fn first_own(&self, layout: Layout) -> Option<usize> {
        if self.first.layout.get() != Some(layout) {
            return None;
        }
        self.first.own.get()
    }

    /// What the access found first, if that was in an object of this layout.
    #[inline]
    pub(crate) fn first(&self, layout: Layout) -> Option<Place> {
        self.first.find(layout, |_| true)
    }

    /// What the access found in an object of this layout, as `is_it` recognises.
    #[inline]
    pub(crate) fn find(&self, layout: Layout, is_it: impl Fn(&Place) -> bool) -> Option<Place> {
        if let Some(place) = self.first.find(layout, &is_it) {
            return Some(place);
        }
        let more = self.more.get()?;
        more.iter().find_map(|it| it.find(layout, &is_it))
    }

    /// Remembers what the access found, in place of what is out of date.
    pub(crate) fn note(&self, layout: Layout, place: Place) {
        let entry = if self.first.is_replaced_by(layout, &place) {
            &self.first
        } else {
            let more = self.more.get_or_init(Box::default);
            let entry = more.iter().find(|it| it.is_replaced_by(layout, &place));
            entry.unwrap_or_else(|| {
                let next = self.next.get();
                self.next.set((next + 1) % MORE);
                &more[next]
            })
        };
        entry.layout.set(Some(layout));
        entry.place.set(Some(place));
        entry.own.set(match place {
            Place::Own { position, .. } => Some(position),
            _ => None,
        });
    }
}

impl Place {
    fn chain(&self) -> Option<Chain> {
        match self {
            Self::Own { .. } => None,
            Self::Inherited { chain, .. } | Self::Added { chain, .. } | Self::Missing(chain) => {
                Some(*chain)
            }
        }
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

/// The [`Site`] of an access to the property under a well-known Symbol.
macro_rules! symbol_site {
    ($name:ident) => {{
        ::std::thread_local!(
            static SITE: &'static $crate::Site = $crate::Site::of($crate::Symbol::$name().into())
        );
        SITE.with(|site| *site)
    }};
}
pub(crate) use symbol_site;

impl Object {
    /// `Get` of a property with a fixed name.
    #[inline]
    pub(crate) fn read(&self, site: &'static Site) -> Completion {
        get_v_at(&self.into(), site)
    }
}

/// [`get_v`] of a property with a fixed name.
#[inline]
pub fn get_v_at(value: &Value, site: &'static Site) -> Completion {
    if let Value::Object(object) = value {
        if let Some(own) = object.own_at(site) {
            return Ok(own);
        }
        if let Some(found) = object.get_at(site, value) {
            return found;
        }
        if site.is_length
            && let Some(array) = object.as_array()
        {
            return Ok(array.length().into());
        }
    } else if site.is_length {
        if let Value::String(text) = value {
            return Ok(text.len().into());
        }
    } else if let Some(prototype) = prototype_of_primitive(value)
        && let Some(found) = prototype.get_at(site, value)
    {
        return found;
    }
    get_v(value, &site.key)
}

/// [`put_value`] of a property with a fixed name.
#[inline]
pub fn put_value_at(value: &Value, site: &'static Site, new: Value) -> Completion<()> {
    let new = match value {
        Value::Object(object) => match object.set_at(site, new, value) {
            Ok(result) => return result,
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
