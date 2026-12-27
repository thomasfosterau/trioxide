//! Changes to the text of a module.

use oxc_span::Span;

/// Another text for a part of a source.
#[derive(Debug, Clone)]
pub(crate) struct Edit {
    pub span: Span,
    pub text: String,
}

impl Edit {
    /// Adds a text at a place.
    pub(crate) fn insert(at: u32, text: String) -> Self {
        Self {
            span: Span::empty(at),
            text,
        }
    }
}

/// The text of a part of a source with other texts at some places.
pub(crate) fn apply(source: &str, whole: Span, mut edits: Vec<Edit>) -> String {
    edits.sort_by_key(|it| (it.span.start, it.span.end));
    let mut out = String::new();
    let mut done = whole.start;
    for edit in edits {
        if edit.span.start < done {
            continue;
        }
        out.push_str(Span::new(done, edit.span.start).source_text(source));
        out.push_str(&edit.text);
        done = edit.span.end;
    }
    out.push_str(Span::new(done, whole.end).source_text(source));
    out
}
