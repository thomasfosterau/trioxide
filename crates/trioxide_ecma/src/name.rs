//! Names of properties that a program computes, such as `row[column]` or `this[kState]`.
//!
//! Few of them are used for most accesses. Those get [`Site`]s, as the names in the program's code
//! have, so that nothing has to look up the name or, in objects like the last ones, the property.

use std::cell::{Cell, RefCell};

use rustc_hash::FxHashMap;

use crate::{JsString, PropertyKey, Site, Symbol, lasting, operations::Operand};

/// How many strings are remembered at once.
const REMEMBERED: usize = 256;

/// Longer strings are rarely names.
const MAX_LENGTH: usize = 48;

/// A name gets sites when it is used as a name this often, while it is remembered.
const OFTEN: u32 = 4;

/// How many names can have sites, which live as long as the thread.
const MAX_SITES: usize = 2048;

/// The names used last, each at a place that follows from its address.
type Names = [Name; REMEMBERED];

#[derive(Default)]
struct Name {
    /// Kept, so that nothing else gets its address.
    kept: RefCell<Option<Kept>>,
    address: Cell<usize>,
    uses: Cell<u32>,
    sites: Cell<Option<&'static Sites>>,
}

/// What a property is called.
#[derive(Clone)]
enum Kept {
    Text(JsString),
    Symbol(Symbol),
}

/// What finds a property under a name. Reading and assigning it remember different things of an
/// object without it.
pub(crate) struct Sites {
    pub(crate) get: Site,
    pub(crate) set: Site,
}

thread_local! {
    static NAMES: &'static Names = lasting::keep(std::array::from_fn(|_| Name::default()));
    static SITES: RefCell<FxHashMap<PropertyKey, &'static Sites>> = RefCell::default();
}

/// The accesses to the property that `name` is, if there were some already and it is a String or
/// a Symbol.
#[inline]
pub(crate) fn sites_of(name: impl Operand) -> Option<&'static Sites> {
    if let Some(text) = name.text() {
        return sites_at(text.address(), || {
            let is_likely = text.len() <= MAX_LENGTH && !text.is_stacked();
            is_likely.then(|| Kept::Text(text.clone()))
        });
    }
    let symbol = name.symbol()?;
    sites_at(symbol.address(), || Some(Kept::Symbol(symbol.clone())))
}

/// The accesses to the property whose name is at `address`. `keep` gives the name, if it can have
/// sites.
#[inline]
fn sites_at(address: usize, keep: impl FnOnce() -> Option<Kept>) -> Option<&'static Sites> {
    // Blocks are at least 16 bytes apart.
    let name = &NAMES.with(|names| *names)[(address >> 4 ^ address >> 12) % REMEMBERED];
    if name.address.get() == address
        && let Some(sites) = name.sites.get()
    {
        return Some(sites);
    }
    name.count(address, keep)
}

impl Name {
    #[inline(never)]
    fn count(&self, address: usize, keep: impl FnOnce() -> Option<Kept>) -> Option<&'static Sites> {
        if self.address.get() != address {
            let new = keep()?;
            self.sites.set(None);
            self.uses.set(1);
            self.address.set(address);
            let old = self.kept.replace(Some(new));
            drop(old);
            return None;
        }
        let uses = self.uses.get().saturating_add(1);
        self.uses.set(uses);
        if uses == OFTEN {
            self.sites.set(self.kept.borrow().as_ref().and_then(find));
        }
        self.sites.get()
    }
}

fn find(name: &Kept) -> Option<&'static Sites> {
    let key = match name {
        Kept::Text(text) => PropertyKey::from(text),
        Kept::Symbol(symbol) => symbol.clone().into(),
    };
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
    use super::{MAX_LENGTH, OFTEN, sites_of};
    use crate::{JsString, PropertyKey, Symbol, Value};

    #[test]
    fn strings_used_often_get_the_sites_of_their_text() {
        crate::heap::start();
        let texts = [JsString::from("some name"), JsString::from("some name")];
        // The second can take the place of the first.
        let sites = texts.each_ref().map(|text| {
            assert!((1..OFTEN).all(|_| sites_of(text).is_none()));
            sites_of(text).unwrap()
        });
        assert!(std::ptr::eq(sites[0], sites[1]));
        assert_eq!(sites[0].get.key, PropertyKey::from("some name"));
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
