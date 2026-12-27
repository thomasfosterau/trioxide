//! Texts that several functions write together, so that each needs no String of its own.
//!
//! A function that returns a text has a copy that adds the text to a [`TextWriter`] of its caller
//! instead. Templates, `+`, `+=` and `list.map(…).join(…)` make their text that way if a part of
//! it comes from such a function.

use std::{cell::Cell, mem};

use crate::{
    Completion, JsString,
    list::ListElement,
    operations::{MAX_LENGTH, check_length},
    string::{Piece, StringBuilder},
    text::{GrowingText, Part, pieces},
};

/// What is at most copied into a String of its own size, instead of giving away the memory.
const MOST_COPIED: usize = 4096;

/// How long a text has to be to be shared instead of copied, if there is nothing longer before it.
/// Without that, `text = text + f(x)` would copy the whole text each time.
const SHARED: usize = 4096;

thread_local! {
    /// The memory that the last text was written in.
    static ROOM: Cell<Option<StringBuilder>> = const { Cell::new(None) };
}

/// A text to which functions add what they return.
#[derive(Debug, Default)]
pub struct TextWriter {
    /// What comes before `text`: long texts that are shared with others, and what was before those.
    before: Option<JsString>,
    text: StringBuilder,
    /// The length, also of what is left out as it is too long.
    length: usize,
}

impl TextWriter {
    /// An empty text.
    #[inline]
    #[must_use]
    pub fn new() -> Self {
        let text = ROOM.take();
        Self {
            before: None,
            text: text.unwrap_or_else(|| StringBuilder::with_capacity(1024)),
            length: 0,
        }
    }

    /// Adds the string-concatenation of all parts.
    #[expect(
        clippy::inline_always,
        reason = "what each part is is only known where it is made"
    )]
    #[inline(always)]
    pub fn concat<const N: usize>(&mut self, parts: &[Part<'_>; N]) {
        self.push_pieces(&pieces(parts));
    }

    /// Adds an element of a joined list.
    #[inline]
    pub fn add<E: ListElement>(&mut self, element: &E) -> Completion<()> {
        if !element.is_nullish() {
            self.push_pieces(&[Piece::Text(&element.text()?)]);
        }
        Ok(())
    }

    #[inline]
    fn push_pieces<const N: usize>(&mut self, pieces: &[Piece<'_>; N]) {
        let added = pieces.iter().map(|piece| piece.len()).sum::<usize>();
        self.length += added;
        if self.length > MAX_LENGTH {
            return;
        }
        if added >= SHARED {
            self.push_long(pieces);
        } else {
            self.text.push_pieces(pieces);
        }
    }

    #[cold]
    #[inline(never)]
    fn push_long(&mut self, pieces: &[Piece<'_>]) {
        for piece in pieces {
            match piece {
                Piece::Text(text)
                    if text.len() >= SHARED
                        && text.len() >= self.text.len()
                        && self.before.as_ref().is_none_or(|it| it.len() <= text.len()) =>
                {
                    let before = self.joined();
                    self.before = Some(if before.is_empty() {
                        JsString::clone(text)
                    } else {
                        before.concat(text)
                    });
                    self.text.clear();
                }
                _ => self.text.push_pieces(&[*piece]),
            }
        }
    }

    /// The text so far.
    fn joined(&self) -> JsString {
        match &self.before {
            None => self.text.copy(),
            Some(before) if self.text.len() == 0 => before.clone(),
            Some(before) => {
                let after = Piece::Units(self.text.units());
                JsString::of_pieces(&[Piece::Text(before), after])
            }
        }
    }

    /// How long the text is so far, for [`Self::cut`].
    #[inline]
    #[must_use]
    pub fn mark(&self) -> usize {
        self.length
    }

    /// Takes away what was added since a mark.
    #[inline]
    pub fn cut(&mut self, mark: usize) {
        if self.length == mark {
            return;
        }
        self.length = mark;
        if let Some(before) = &mut self.before {
            if mark < before.len() {
                *before = before.substring(0, mark);
            }
            self.text.truncate(mark - before.len());
        } else {
            self.text.truncate(mark);
        }
    }

    /// The whole text, after which this is empty.
    #[inline]
    pub fn finish(&mut self) -> Completion<JsString> {
        check_length(self.length)?;
        if self.before.is_none() && self.text.len() > MOST_COPIED {
            return Ok(mem::take(&mut self.text).finish());
        }
        let copy = self.joined();
        self.before = None;
        let mut text = mem::take(&mut self.text);
        text.clear();
        ROOM.set(Some(text));
        Ok(copy)
    }
}

/// The text of a list that is joined while its elements are added to it.
pub(crate) struct Separated<'w, 's> {
    pub text: &'w mut TextWriter,
    separator: &'s str,
    /// How many code units the separator has.
    separator_length: usize,
    /// How many separators there are.
    count: u32,
}

impl<'w, 's> Separated<'w, 's> {
    pub(crate) fn new(text: &'w mut TextWriter, separator: &'s str) -> Self {
        Self {
            text,
            separator,
            separator_length: separator.encode_utf16().count(),
            count: 0,
        }
    }

    /// Adds the separators before an index.
    #[inline]
    pub(crate) fn separate(&mut self, index: u32) {
        while self.count < index {
            self.count += 1;
            self.text.length += self.separator_length;
            if self.text.length <= MAX_LENGTH {
                self.text.text.push_str(self.separator);
            }
        }
    }
}

/// `text += …`, where a program's variable holds `text` and `write` adds the rest.
#[inline]
pub fn append_written(
    text: &mut impl GrowingText,
    write: impl FnOnce(&mut TextWriter) -> Completion<()>,
) -> Completion<()> {
    let text = text.growing();
    let start = text.len();
    let mut writer = TextWriter {
        before: None,
        text: StringBuilder::taking(text),
        length: start,
    };
    let result = write(&mut writer).and_then(|()| check_length(writer.length));
    if result.is_err() {
        writer.cut(start);
    }
    *text = if writer.before.is_some() {
        writer.joined()
    } else {
        writer.text.into_text()
    };
    result
}

#[cfg(test)]
mod tests {
    use super::{TextWriter, append_written};
    use crate::{JsString, text::Part};

    fn long(unit: &str) -> JsString {
        JsString::from(unit.repeat(5000).as_str())
    }

    /// Texts as long as these share their memory, which nothing else shows.
    #[test]
    fn long_texts_stay_whole() {
        let (first, second) = (long("a"), long("é→"));
        let mut writer = TextWriter::new();
        writer.concat(&[Part::ascii("<"), Part::text(&first), Part::ascii(">")]);
        let mark = writer.mark();
        writer.concat(&[Part::text(&second), Part::ascii("!")]);
        let middle = mark + 3;
        writer.cut(middle);
        writer.concat(&[Part::ascii("?")]);
        writer.cut(mark - 2);
        writer.concat(&[Part::ascii("."), Part::text(&second), Part::text(&first)]);
        let expected = format!(
            "<{}.{}{}",
            "a".repeat(4999),
            "é→".repeat(5000),
            "a".repeat(5000)
        );
        let text = writer.finish().expect("it isn't too long");
        assert_eq!(text, JsString::from(expected.as_str()));
    }

    #[test]
    fn long_texts_are_added_to_others() {
        let mut text = JsString::from("start ");
        for _ in 0..3 {
            append_written(&mut text, |writer| {
                writer.concat(&[Part::text(&long("b")), Part::ascii(" ")]);
                Ok(())
            })
            .expect("it isn't too long");
        }
        let expected = format!("start {}", format!("{} ", "b".repeat(5000)).repeat(3));
        assert_eq!(text, JsString::from(expected.as_str()));
    }
}
