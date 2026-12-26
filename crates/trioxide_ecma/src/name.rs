//! Names of properties that a program computes, such as `row[column]`.
//!
//! Few of them are used for most accesses. Those get [`Site`]s, as the names in the program's code
//! have, so that nothing has to look up the name or, in objects like the last ones, the property.

use std::cell::{Cell, RefCell};

use rustc_hash::FxHashMap;

use crate::{JsString, PropertyKey, Site, lasting};

/// How many strings are remembered at once.
const REMEMBERED: usize = 256;

/// Longer strings are rarely names.
const MAX_LENGTH: usize = 48;

/// A string gets sites when it is used as a name this often, while it is remembered.
const OFTEN: u32 = 4;

/// How many names can have sites, which live as long as the thread.
const MAX_SITES: usize = 2048;

/// The strings used last, each at a place that follows from its address.
type Names = [Name; REMEMBERED];

#[derive(Default)]
struct Name {
    /// Kept, so that no other string gets its address.
    text: RefCell<Option<JsString>>,
    address: Cell<usize>,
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
    static NAMES: &'static Names = lasting::keep(std::array::from_fn(|_| Name::default()));
    static SITES: RefCell<FxHashMap<PropertyKey, &'static Sites>> = RefCell::default();
}

/// The accesses to the property called `text`, if there were some already.
#[inline]
pub(crate) fn sites_of(text: &JsString) -> Option<&'static Sites> {
    let address = text.address();
    // Blocks are at least 16 bytes apart.
    let name = &NAMES.with(|names| *names)[(address >> 4 ^ address >> 12) % REMEMBERED];
    if name.address.get() == address
        && let Some(sites) = name.sites.get()
    {
        return Some(sites);
    }
    name.count(text)
}

impl Name {
    #[inline(never)]
    fn count(&self, text: &JsString) -> Option<&'static Sites> {
        let address = text.address();
        if self.address.get() != address {
            if text.len() > MAX_LENGTH || text.is_stacked() {
                return None;
            }
            self.sites.set(None);
            self.uses.set(1);
            self.address.set(address);
            let old = self.text.replace(Some(text.clone()));
            drop(old);
            return None;
        }
        let uses = self.uses.get().saturating_add(1);
        self.uses.set(uses);
        if uses == OFTEN {
            self.sites.set(find(text));
        }
        self.sites.get()
    }
}

fn find(text: &JsString) -> Option<&'static Sites> {
    let key = PropertyKey::from(text);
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
    use crate::{JsString, PropertyKey};

    #[test]
    fn strings_used_often_get_the_sites_of_their_text() {
        crate::heap::start();
        let texts = [JsString::from("some name"), JsString::from("some name")];
        for text in &texts {
            for _ in 1..OFTEN {
                assert!(sites_of(text).is_none());
            }
        }
        let sites = texts.each_ref().map(|text| sites_of(text).unwrap());
        assert!(std::ptr::eq(sites[0], sites[1]));
        assert_eq!(sites[0].get.key, PropertyKey::from("some name"));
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
