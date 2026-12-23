//! CLDR's data, as `data/cldr.mjs` packs it: a deflated chunk of text for each language, which
//! is inflated when it is first needed.

use std::{cell::RefCell, rc::Rc};

use rustc_hash::FxHashMap;

/// What separates the fields of a value.
pub(super) const FIELD: char = '\u{1f}';

/// A file of locale data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pack {
    /// What most of `Intl` needs.
    Numbers,
    /// For `Intl.DisplayNames`.
    #[cfg(feature = "intl-names")]
    Names,
    /// For `Intl.DateTimeFormat`.
    #[cfg(feature = "intl-dates")]
    Dates,
}

impl Pack {
    const fn contents(self) -> &'static [u8] {
        match self {
            Self::Numbers => include_bytes!("../../../data/numbers.bin"),
            #[cfg(feature = "intl-names")]
            Self::Names => include_bytes!("../../../data/names.bin"),
            #[cfg(feature = "intl-dates")]
            Self::Dates => include_bytes!("../../../data/dates.bin"),
        }
    }
}

type Entries = FxHashMap<&'static str, &'static str>;

/// A locale's data: what differs from its parent.
struct Section {
    parent: &'static str,
    entries: Rc<Entries>,
}

/// What has been read of a file.
#[derive(Default)]
struct Cache {
    chunks: FxHashMap<String, Option<&'static str>>,
    sections: FxHashMap<String, Option<Rc<Section>>>,
}

thread_local!(static CACHES: [RefCell<Cache>; 3] = std::array::from_fn(|_| RefCell::default()));

fn cache<T>(pack: Pack, read: impl FnOnce(&RefCell<Cache>) -> T) -> T {
    CACHES.with(|caches| read(&caches[pack as usize]))
}

/// The text of a language's chunk.
fn chunk(pack: Pack, language: &str) -> Option<&'static str> {
    if let Some(text) = cache(pack, |own| own.borrow().chunks.get(language).copied()) {
        return text;
    }
    let text = inflate(pack.contents(), language);
    cache(pack, |own| {
        own.borrow_mut().chunks.insert(language.into(), text)
    });
    text
}

fn inflate(contents: &[u8], language: &str) -> Option<&'static str> {
    let end = contents.windows(2).position(|pair| pair == b"\n\n")?;
    let index = std::str::from_utf8(&contents[..end]).ok()?;
    let mut start = end + 2;
    for line in index.lines() {
        let (own, length) = line.split_once(' ')?;
        let length: usize = length.parse().ok()?;
        if own == language {
            let text =
                miniz_oxide::inflate::decompress_to_vec(&contents[start..start + length]).ok()?;
            return String::from_utf8(text).ok().map(|text| &*text.leak());
        }
        start += length;
    }
    None
}

fn section(pack: Pack, locale: &str) -> Option<Rc<Section>> {
    if let Some(section) = cache(pack, |own| own.borrow().sections.get(locale).cloned()) {
        return section;
    }
    let language = locale.split('-').next().unwrap_or(locale);
    let section = chunk(pack, language).and_then(|text| {
        let header = format!("@{locale} ");
        let start = if text.starts_with(&header) {
            0
        } else {
            text.find(&format!("\n{header}"))? + 1
        };
        let mut lines = text[start + header.len()..].lines();
        let parent = lines.next()?;
        let entries = lines
            .take_while(|line| !line.starts_with('@'))
            .filter_map(|line| line.split_once('='))
            .collect();
        Some(Rc::new(Section {
            parent,
            entries: Rc::new(entries),
        }))
    });
    cache(pack, |own| {
        own.borrow_mut()
            .sections
            .insert(locale.into(), section.clone())
    });
    section
}

/// The value of a key in a locale, or in what it inherits from.
pub(super) fn find_in(pack: Pack, locale: &str, key: &str) -> Option<&'static str> {
    let mut own = section(pack, locale).or_else(|| section(pack, "und"))?;
    loop {
        if let Some(value) = own.entries.get(key) {
            return Some(value);
        }
        own = section(pack, own.parent)?;
    }
}

/// `find_in` for what most of `Intl` needs.
pub(super) fn find(locale: &str, key: &str) -> Option<&'static str> {
    find_in(Pack::Numbers, locale, key)
}

/// The fields of a value.
pub(super) fn fields(locale: &str, key: &str) -> impl Iterator<Item = &'static str> + use<> {
    find(locale, key)
        .into_iter()
        .flat_map(|value| value.split(FIELD))
}

/// The fields of a value for a numbering system, or those for Western digits.
pub(super) fn system_value(locale: &str, key: &str, system: &str) -> Option<&'static str> {
    find(locale, &format!("{key} {system}")).or_else(|| find(locale, &format!("{key} latn")))
}

/// The digits of a numbering system, if there is such a positional one.
pub(super) fn digits(system: &str) -> Option<[char; 10]> {
    let digits: Vec<char> = find("und", &format!("digits {system}"))?.chars().collect();
    digits.try_into().ok()
}
