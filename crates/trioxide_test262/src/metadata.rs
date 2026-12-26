//! What the comment at the start of a test says about it.
//!
//! The comment is YAML, of which tests use little: `key: value`, lists in brackets or with a line
//! per item, and one nested table (`negative`).

/// When a test must fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Before anything runs.
    Parse,
    /// While its imports are looked up.
    Resolution,
    /// While it runs.
    Runtime,
}

/// The error a test must end with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Negative {
    pub phase: Phase,
    /// The name of the error's constructor.
    pub error: String,
}

/// What a test needs and expects.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Metadata {
    pub flags: Vec<String>,
    /// The files of the harness it needs besides those that all have.
    pub includes: Vec<String>,
    /// The parts of the language it is about.
    pub features: Vec<String>,
    pub negative: Option<Negative>,
}

impl Metadata {
    /// Reads a test's metadata. A test without any gets the defaults.
    pub fn of(source: &str) -> Self {
        let Some((_, rest)) = source.split_once("/*---") else {
            return Self::default();
        };
        let Some((yaml, _)) = rest.split_once("---*/") else {
            return Self::default();
        };
        // Some tests are about line endings, their own included.
        let yaml = yaml.replace("\r\n", "\n").replace('\r', "\n");
        Self {
            flags: list(&yaml, "flags"),
            includes: list(&yaml, "includes"),
            features: list(&yaml, "features"),
            negative: negative(&yaml),
        }
    }

    pub fn has_flag(&self, name: &str) -> bool {
        self.flags.iter().any(|flag| flag == name)
    }
}

/// What a key at the start of a line has after it, up to the next such key.
fn entry<'y>(yaml: &'y str, key: &str) -> Option<&'y str> {
    let mut start = None;
    let mut position = 0;
    for line in yaml.split_inclusive('\n') {
        let is_key = line.starts_with(|c: char| c.is_ascii_alphabetic());
        if let Some(start) = start
            && is_key
        {
            return Some(&yaml[start..position]);
        }
        if let Some(rest) = line.strip_prefix(key)
            && rest.starts_with(':')
        {
            start = Some(position + key.len() + 1);
        }
        position += line.len();
    }
    start.map(|start| &yaml[start..])
}

fn list(yaml: &str, key: &str) -> Vec<String> {
    let Some(text) = entry(yaml, key) else {
        return Vec::new();
    };
    let items: Vec<&str> = match text.trim_start().strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or(rest).split(',').collect(),
        None => text
            .lines()
            .filter_map(|line| line.trim_start().strip_prefix("- "))
            .collect(),
    };
    items
        .into_iter()
        .map(|item| item.trim().to_owned())
        .filter(|item| !item.is_empty())
        .collect()
}

fn negative(yaml: &str) -> Option<Negative> {
    let text = entry(yaml, "negative")?;
    let field = |name: &str| {
        text.lines()
            .find_map(|line| line.trim().strip_prefix(name)?.strip_prefix(':'))
            .map(str::trim)
    };
    Some(Negative {
        phase: match field("phase")? {
            "parse" => Phase::Parse,
            "resolution" => Phase::Resolution,
            _ => Phase::Runtime,
        },
        error: field("type")?.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_forms_of_lists_and_the_negative_table() {
        let found = Metadata::of(
            "// (c)\n/*---\ndescription: >\n    flags: [not, these]\nflags: [onlyStrict, async]\n\
             includes:\n  - a.js\n  - b.js\nfeatures: [\n  x-y,\n  z\n]\nnegative:\n  \
             phase: parse\n  type: SyntaxError\nesid: x\n---*/\nflags: [no]",
        );
        assert_eq!(found.flags, ["onlyStrict", "async"]);
        assert_eq!(found.includes, ["a.js", "b.js"]);
        assert_eq!(found.features, ["x-y", "z"]);
        assert_eq!(
            found.negative,
            Some(Negative {
                phase: Phase::Parse,
                error: "SyntaxError".to_owned()
            })
        );
        assert_eq!(Metadata::of("1;"), Metadata::default());
    }
}
