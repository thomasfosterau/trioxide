use crate::throw;

/// A `URL` object. `url` and Node both implement the WHATWG URL standard.
#[derive(Debug, Clone)]
pub struct Url(::url::Url);

impl Url {
    /// `new URL(input)` or `new URL(input, base)`.
    pub fn new(input: &str, base: Option<&str>) -> Self {
        let parsed = match base {
            Some(base) => ::url::Url::parse(base).and_then(|base| base.join(input)),
            None => ::url::Url::parse(input),
        };
        parsed.map_or_else(|_| throw("TypeError: Invalid URL"), Self)
    }

    /// `url.pathname`.
    pub fn pathname(&self) -> String {
        self.0.path().to_string()
    }

    /// `url.search`.
    pub fn search(&self) -> String {
        match self.0.query() {
            None | Some("") => String::new(),
            Some(query) => format!("?{query}"),
        }
    }

    /// `url.searchParams.get(name)`.
    pub fn search_param(&self, name: &str) -> Option<String> {
        self.0
            .query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    }
}
