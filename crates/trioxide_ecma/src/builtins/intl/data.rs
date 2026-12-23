//! CLDR's data for numbers, as `data/cldr.mjs` packs it: a deflated chunk of text for each
//! language, which is inflated when it is first needed.

use std::{cell::RefCell, rc::Rc};

use rustc_hash::FxHashMap;

/// What separates the fields of a value.
pub(super) const FIELD: char = '\u{1f}';

const NUMBERS: &[u8] = include_bytes!("../../../data/numbers.bin");

type Entries = FxHashMap<&'static str, &'static str>;

/// A locale's data: what differs from its parent.
struct Section {
    parent: &'static str,
    entries: Rc<Entries>,
}

thread_local!(static SECTIONS: RefCell<FxHashMap<String, Option<Rc<Section>>>> = RefCell::default());

/// The text of a language's chunk.
fn chunk(language: &str) -> Option<&'static str> {
    thread_local!(static CHUNKS: RefCell<FxHashMap<String, Option<&'static str>>> = RefCell::default());
    if let Some(text) = CHUNKS.with(|chunks| chunks.borrow().get(language).copied()) {
        return text;
    }
    let text = inflate(language);
    CHUNKS.with(|chunks| chunks.borrow_mut().insert(language.into(), text));
    text
}

fn inflate(language: &str) -> Option<&'static str> {
    let end = NUMBERS.windows(2).position(|pair| pair == b"\n\n")?;
    let index = std::str::from_utf8(&NUMBERS[..end]).ok()?;
    let mut start = end + 2;
    for line in index.lines() {
        let (own, length) = line.split_once(' ')?;
        let length: usize = length.parse().ok()?;
        if own == language {
            let text =
                miniz_oxide::inflate::decompress_to_vec(&NUMBERS[start..start + length]).ok()?;
            return String::from_utf8(text).ok().map(|text| &*text.leak());
        }
        start += length;
    }
    None
}

fn section(locale: &str) -> Option<Rc<Section>> {
    if let Some(section) = SECTIONS.with(|sections| sections.borrow().get(locale).cloned()) {
        return section;
    }
    let language = locale.split('-').next().unwrap_or(locale);
    let section = chunk(language).and_then(|text| {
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
    SECTIONS.with(|sections| sections.borrow_mut().insert(locale.into(), section.clone()));
    section
}

/// The value of a key in a locale, or in what it inherits from.
pub(super) fn find(locale: &str, key: &str) -> Option<&'static str> {
    let mut own = section(locale).or_else(|| section("und"))?;
    loop {
        if let Some(value) = own.entries.get(key) {
            return Some(value);
        }
        own = section(own.parent)?;
    }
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
