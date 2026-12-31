//! Names of properties that a program computes, such as `row[column]` or `this[kState]`.
//!
//! Few of them are used for most accesses. Those get [`Site`]s, as the names in the program's code
//! have, so that nothing has to look up the name or, in objects like the last ones, the property.

use std::cell::{Cell, RefCell};

use rustc_hash::FxHashMap;

use crate::{JsString, PropertyKey, Site, lasting, operations::Operand};

/// How many strings are remembered at once.
const REMEMBERED: usize = 256;

/// Longer strings are rarely names.
const MAX_LENGTH: usize = 48;

/// A name gets sites when it is used as a name this often, while it is remembered.
const OFTEN: u32 = 4;

/// How many names can have sites, which live as long as the thread.
const MAX_SITES: usize = 2048;

/// How often other strings have to need the place of one with sites before they get it.
const LASTING: u32 = 16;

/// The strings used last, each at a place that follows from its address.
type Texts = [Text; REMEMBERED];

#[derive(Default)]
struct Text {
    /// Kept, so that nothing else gets its address.
    kept: RefCell<Option<JsString>>,
    address: Cell<usize>,
    name: Name,
}

/// What is known of a name.
#[derive(Default)]
pub(crate) struct Name {
    /// How often it was used, and once it has sites, how long it still keeps its place.
    uses: Cell<u32>,
    sites: Cell<Option<&'static Sites>>,
}

/// What finds a property under a name. Reading and assigning it remember different things of an
/// object without it.
pub(crate) struct Sites {
    pub(crate) get: Site,
    pub(crate) set: Site,
}

thread_local! {
    static TEXTS: &'static Texts = lasting::keep(std::array::from_fn(|_| Text::default()));
    static SITES: RefCell<FxHashMap<PropertyKey, &'static Sites>> = RefCell::default();
}

/// The accesses to the property that `name` is, if there were some already and it is a String or
/// a Symbol.
#[inline]
pub(crate) fn sites_of(name: impl Operand) -> Option<&'static Sites> {
    if let Some(text) = name.text() {
        let address = text.address();
        // Blocks are at least 16 bytes apart.
        let place = &TEXTS.with(|texts| *texts)[(address >> 4 ^ address >> 12) % REMEMBERED];
        if place.address.get() == address
            && let Some(sites) = place.name.sites.get()
        {
            return Some(sites);
        }
        return place.count(address, text);
    }
    let symbol = name.symbol()?;
    let name = symbol.name();
    name.sites
        .get()
        .or_else(|| name.count(|| symbol.clone().into()))
}

impl Text {
    #[inline(never)]
    fn count(&self, address: usize, text: &JsString) -> Option<&'static Sites> {
        if self.address.get() == address {
            return self.name.count(|| PropertyKey::from(text));
        }
        if text.len() > MAX_LENGTH || text.is_stacked() {
            return None;
        }
        let uses = self.name.uses.get();
        if self.name.sites.get().is_some() && uses > 0 {
            self.name.uses.set(uses - 1);
            return None;
        }
        self.name.sites.set(None);
        self.name.uses.set(1);
        self.address.set(address);
        let old = self.kept.replace(Some(text.clone()));
        drop(old);
        None
    }
}

impl Name {
    #[inline(never)]
    fn count(&self, key: impl FnOnce() -> PropertyKey) -> Option<&'static Sites> {
        let uses = self.uses.get().saturating_add(1);
        self.uses.set(uses);
        if uses == OFTEN {
            self.sites.set(find(key()));
            self.uses.set(LASTING);
        }
        self.sites.get()
    }
}

fn find(key: PropertyKey) -> Option<&'static Sites> {
    if matches!(key, PropertyKey::Index(_)) {
        return None;
    }
    SITES.with_borrow_mut(|sites| {
        if let Some(known) = sites.get(&key) {
            return Some(*known);
        }
        if sites.len() >= MAX_SITES {
            return None;
        }
        let new = lasting::keep(Sites {
            get: Site::computed(key.clone()),
            set: Site::computed(key.clone()),
        });
        sites.insert(key, new);
        Some(new)
    })
}

#[cfg(test)]
mod tests {
    use super::{LASTING, MAX_LENGTH, OFTEN, REMEMBERED, sites_of};
    use crate::{JsString, PropertyKey, Symbol, Value};

    #[test]
    fn strings_used_often_get_the_sites_of_their_text() {
        crate::heap::start();
        let texts = [JsString::from("some name"), JsString::from("some name")];
        let sites = texts.each_ref().map(|text| {
            assert!((1..OFTEN).all(|_| sites_of(text).is_none()));
            // The second can need the place of the first, which keeps it for a while.
            (0..=LASTING).find_map(|_| sites_of(text)).unwrap()
        });
        assert!(std::ptr::eq(sites[0], sites[1]));
        assert_eq!(sites[0].get.key, PropertyKey::from("some name"));
    }

    #[test]
    fn strings_that_come_and_go_leave_the_sites_of_others() {
        crate::heap::start();
        let text = JsString::from("a lasting name");
        assert!((0..OFTEN).any(|_| sites_of(&text).is_some()));
        // Only a few of them get to the same place.
        let others: Vec<_> = (0..REMEMBERED)
            .map(|index| JsString::from(format!("the name {index}").as_str()))
            .collect();
        assert!(others.iter().all(|other| sites_of(other).is_none()));
        assert!(sites_of(&text).is_some());
    }

    #[test]
    fn symbols_get_sites_of_their_own() {
        crate::heap::start();
        let symbols = [0; 2].map(|_| Value::from(Symbol::new(Some("state".into()))));
        let sites = symbols.each_ref().map(|symbol| {
            assert!((1..OFTEN).all(|_| sites_of(symbol).is_none()));
            sites_of(symbol).unwrap()
        });
        assert!(!std::ptr::eq(sites[0], sites[1]));
    }

    #[test]
    fn indexes_and_long_strings_get_none() {
        crate::heap::start();
        for text in ["12".to_owned(), "x".repeat(MAX_LENGTH + 1)] {
            let text = JsString::from(text.as_str());
            assert!((0..=OFTEN).all(|_| sites_of(&text).is_none()));
        }
    }
}
