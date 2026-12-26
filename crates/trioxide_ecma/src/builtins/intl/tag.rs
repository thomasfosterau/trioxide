//! Language tags (`unicode_bcp47_locale_id`), in canonical form.

use std::{fmt, ops, str::FromStr};

use icu_locale::{
    LanguageIdentifier, Locale, LocaleCanonicalizer, LocaleExpander,
    extensions::{transform, unicode},
    subtags::{Language, language, region, script},
};

/// A locale. ICU4X has no languages of five to eight letters, so one is kept beside the rest,
/// whose language is `und` then. There is no data for any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tag {
    locale: Locale,
    long_language: Option<Box<str>>,
}

impl ops::Deref for Tag {
    type Target = Locale;

    fn deref(&self) -> &Locale {
        &self.locale
    }
}

impl ops::DerefMut for Tag {
    fn deref_mut(&mut self) -> &mut Locale {
        &mut self.locale
    }
}

impl From<Locale> for Tag {
    fn from(locale: Locale) -> Self {
        Self {
            locale,
            long_language: None,
        }
    }
}

impl fmt::Display for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.long_language {
            None => self.locale.fmt(f),
            Some(language) => {
                let text = self.locale.to_string();
                write!(f, "{language}{}", text.strip_prefix("und").unwrap_or(&text))
            }
        }
    }
}

fn is_long_language(text: &str) -> bool {
    (5..=8).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphabetic())
}

impl FromStr for Tag {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        // ICU4X reads underscores as separators too.
        if text.contains('_') {
            return Err(());
        }
        let language = text.split('-').next().unwrap_or_default();
        if is_long_language(language) {
            return Ok(Self {
                locale: format!("und{}", &text[language.len()..])
                    .parse()
                    .map_err(drop)?,
                long_language: Some(language.to_ascii_lowercase().into()),
            });
        }
        text.parse::<Locale>().map(Into::into).map_err(drop)
    }
}

/// Keys of `-u-` whose value `yes` is another name for `true`.
const BOOLEANS: [unicode::Key; 5] = [
    unicode::key!("kb"),
    unicode::key!("kc"),
    unicode::key!("kh"),
    unicode::key!("kk"),
    unicode::key!("kn"),
];

/// Values of `-u-` keywords with another name that is preferred, which ICU4X doesn't replace.
const KEYWORD_ALIASES: [(unicode::Key, &str, &str); 5] = [
    (unicode::key!("ca"), "ethiopic-amete-alem", "ethioaa"),
    (unicode::key!("ca"), "islamicc", "islamic-civil"),
    (unicode::key!("ks"), "primary", "level1"),
    (unicode::key!("ks"), "tertiary", "level3"),
    (unicode::key!("ms"), "imperial", "uksystem"),
];

/// The same for time zones: names that aren't used any more, and IANA's that have the form of a
/// keyword's value.
const ZONE_ALIASES: [(&str, &str); 50] = [
    ("aqams", "aqmcm"),
    ("aukns", "auhba"),
    ("caffs", "cawnp"),
    ("camtr", "cator"),
    ("canpg", "cator"),
    ("capnt", "caiql"),
    ("cathu", "cator"),
    ("cayzf", "caedm"),
    ("cet", "bebru"),
    ("cnckg", "cnsha"),
    ("cnhrb", "cnsha"),
    ("cnkhg", "cnurc"),
    ("cst6cdt", "uschi"),
    ("cuba", "cuhav"),
    ("eet", "grath"),
    ("egypt", "egcai"),
    ("eire", "iedub"),
    ("est", "papty"),
    ("est5edt", "usnyc"),
    ("factory", "unk"),
    ("gaza", "gazastrp"),
    ("gmt0", "gmt"),
    ("hongkong", "hkhkg"),
    ("hst", "ushnl"),
    ("iceland", "isrey"),
    ("iran", "irthr"),
    ("israel", "jeruslm"),
    ("jamaica", "jmkin"),
    ("japan", "jptyo"),
    ("libya", "lytip"),
    ("met", "bebru"),
    ("mncoq", "mnuln"),
    ("mst", "usphx"),
    ("mst7mdt", "usden"),
    ("mxstis", "mxtij"),
    ("navajo", "usden"),
    ("poland", "plwaw"),
    ("portugal", "ptlis"),
    ("prc", "cnsha"),
    ("pst8pdt", "uslax"),
    ("roc", "twtpe"),
    ("rok", "krsel"),
    ("turkey", "trist"),
    ("uaozh", "uaiev"),
    ("uauzh", "uaiev"),
    ("uct", "utc"),
    ("umjon", "ushnl"),
    ("usnavajo", "usden"),
    ("wet", "ptlis"),
    ("zulu", "utc"),
];

/// The same for `-t-` fields.
const FIELD_ALIASES: [(transform::Key, &str, &str); 5] = [
    (transform::key!("d0"), "name", "charname"),
    (transform::key!("m0"), "beta-metsehaf", "betamets"),
    (transform::key!("m0"), "ies-jes", "iesjes"),
    (transform::key!("m0"), "names", "prprname"),
    (transform::key!("m0"), "tekie-alibekit", "tekieali"),
];

/// The preferred name of a keyword's value, if it is another one.
fn preferred(key: unicode::Key, value: &str) -> Option<&'static str> {
    if value == "yes" && BOOLEANS.contains(&key) {
        return Some("");
    }
    if key == unicode::key!("tz") {
        let (_, name) = ZONE_ALIASES.iter().find(|(alias, _)| *alias == value)?;
        return Some(name);
    }
    KEYWORD_ALIASES
        .iter()
        .find(|(own, alias, _)| *own == key && *alias == value)
        .map(|(_, _, name)| *name)
}

/// Adds the likely subtags.
fn maximize(id: &mut LanguageIdentifier) {
    LocaleExpander::new_extended().maximize(id);
    // ICU4X leaves some as they are. CLDR's data has a match for all of them: `und` itself.
    if id.language.is_unknown() {
        id.language = language!("en");
        id.script.get_or_insert(script!("Latn"));
        id.region.get_or_insert(region!("US"));
    }
}

impl Tag {
    /// `CanonicalizeUnicodeLocaleId`.
    pub fn canonicalize(&mut self) {
        LocaleCanonicalizer::new_extended().canonicalize(&mut self.locale);
        let keywords = &mut self.locale.extensions.unicode.keywords;
        let aliases: Vec<_> = keywords
            .iter()
            .filter_map(|(key, value)| Some((*key, preferred(*key, &value.to_string())?)))
            .collect();
        for (key, value) in aliases {
            if let Ok(value) = value.parse() {
                keywords.set(key, value);
            }
        }
        let fields = &mut self.locale.extensions.transform.fields;
        for (key, alias, name) in FIELD_ALIASES {
            if fields
                .get(&key)
                .is_some_and(|value| value.to_string() == alias)
                && let Ok(value) = name.parse()
            {
                fields.set(key, value);
            }
        }
    }

    /// Its language subtag.
    pub fn language(&self) -> String {
        match &self.long_language {
            Some(language) => language.to_string(),
            None => self.id.language.to_string(),
        }
    }

    /// Replaces the language. `None` if the text isn't a language subtag.
    #[must_use]
    pub fn with_language(mut self, text: &str) -> Option<Self> {
        if is_long_language(text) {
            self.locale.id.language = Language::UNKNOWN;
            self.long_language = Some(text.to_ascii_lowercase().into());
        } else {
            self.locale.id.language = text.parse().ok()?;
            self.long_language = None;
        }
        Some(self)
    }

    /// `GetLocaleBaseName`: the tag without its extensions.
    pub fn base_name(&self) -> String {
        Self {
            locale: self.id.clone().into(),
            long_language: self.long_language.clone(),
        }
        .to_string()
    }

    /// Adds the likely subtags.
    pub fn maximize(&mut self) {
        if self.long_language.is_none() {
            maximize(&mut self.locale.id);
        }
    }

    /// Takes the likely subtags away.
    pub fn minimize(&mut self) {
        if self.long_language.is_some() {
            return;
        }
        let mut full = self.id.clone();
        maximize(&mut full);
        let mut language = full.clone();
        (language.script, language.region) = (None, None);
        let mut with_region = full.clone();
        with_region.script = None;
        let mut with_script = full.clone();
        with_script.region = None;
        self.locale.id = [language, with_region, with_script]
            .into_iter()
            .find(|short| {
                let mut own = short.clone();
                maximize(&mut own);
                own == full
            })
            .unwrap_or(full);
    }
}
