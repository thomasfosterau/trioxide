//! Rust names for JavaScript's.

use oxc_syntax::identifier::{is_identifier_part, is_identifier_start};
use rustc_hash::FxHashSet;

use crate::declared::{field_of_object, untyped_name};

/// Names a generated function can't use for the program's variables.
const RESERVED: &[&str] = &[
    // What generated code calls its own things.
    "js",
    "call",
    "caller",
    "coroutine",
    "yields",
    "loop_body",
    "returned",
    "joined_text",
    "text_start",
    "this",
    "arguments",
    "argument_count",
    "new_target",
    "home_object",
    "active_function",
    "MODULE",
    // Rust's keywords.
    "as",
    "async",
    "await",
    "break",
    "const",
    "continue",
    "crate",
    "dyn",
    "else",
    "enum",
    "extern",
    "false",
    "fn",
    "for",
    "if",
    "impl",
    "in",
    "let",
    "loop",
    "match",
    "mod",
    "move",
    "mut",
    "pub",
    "ref",
    "return",
    "self",
    "static",
    "struct",
    "super",
    "trait",
    "true",
    "type",
    "unsafe",
    "use",
    "where",
    "while",
    "abstract",
    "become",
    "box",
    "do",
    "final",
    "gen",
    "macro",
    "override",
    "priv",
    "try",
    "typeof",
    "unsized",
    "virtual",
    "yield",
    "union",
];

/// The names in use in one Rust scope.
#[derive(Debug, Default)]
pub struct Names(FxHashSet<String>);

impl Names {
    /// A variable's name.
    pub fn variable(&mut self, name: &str) -> String {
        let field = field_of_object(name).map_or(String::new(), |it| format!("_{it}"));
        self.unique(snake_case(&format!("{}{field}", untyped_name(name))))
    }

    /// A static's or constant's name.
    pub fn constant(&mut self, name: &str) -> String {
        self.unique(snake_case(untyped_name(name)).to_uppercase())
    }

    /// A name for something generated that is in scope while the program's code is.
    pub fn unique(&mut self, name: String) -> String {
        let name = if RESERVED.contains(&&*name) {
            format!("{name}_")
        } else {
            name
        };
        let mut candidate = name.clone();
        let mut count = 1;
        while !self.0.insert(candidate.clone()) {
            count += 1;
            candidate = format!("{name}_{count}");
        }
        candidate
    }

    /// A name for a temporary that only generated code sees: it may shadow other temporaries,
    /// but no variable of the program.
    pub fn temporary(&self, name: &str) -> String {
        let mut candidate = name.to_owned();
        while self.0.contains(&candidate) {
            candidate.push('_');
        }
        candidate
    }
}

/// `fooBar`, `FooBar` and `FOO_BAR` become `foo_bar`.
pub fn snake_case(name: &str) -> String {
    let mut out = String::new();
    let characters: Vec<char> = name.chars().collect();
    for (index, &character) in characters.iter().enumerate() {
        if !character.is_alphanumeric() || !is_identifier_part(character) {
            if !out.is_empty() && !out.ends_with('_') {
                out.push('_');
            }
            continue;
        }
        let previous = index.checked_sub(1).map(|index| characters[index]);
        let starts_word = character.is_uppercase()
            && previous.is_some_and(|previous| {
                previous.is_lowercase()
                    || previous.is_numeric()
                    || previous.is_uppercase()
                        && characters
                            .get(index + 1)
                            .is_some_and(|next| next.is_lowercase())
            });
        if starts_word && !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
        out.extend(character.to_lowercase());
    }
    let trimmed = out.trim_end_matches('_');
    if trimmed.is_empty() {
        return "value".to_owned();
    }
    if !trimmed.starts_with(is_identifier_start) {
        return format!("n{trimmed}");
    }
    trimmed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_rusts() {
        let mut names = Names::default();
        assert_eq!(names.variable("fooBar"), "foo_bar");
        assert_eq!(names.variable("foo_bar"), "foo_bar_2");
        assert_eq!(names.variable("$"), "value");
        assert_eq!(names.variable("type"), "type_");
        assert_eq!(names.constant("parseHTMLText"), "PARSE_HTML_TEXT");
        assert_eq!(names.constant("module"), "MODULE_");
        assert_eq!(names.variable("_1"), "n1");
        // A mark can't start a name.
        assert_eq!(names.variable("_\u{8d4}"), "n\u{8d4}");
        assert_eq!(names.temporary("foo_bar"), "foo_bar_");
    }
}
