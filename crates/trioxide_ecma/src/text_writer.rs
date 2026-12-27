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

thread_local! {
    /// The memory that the last text was written in.
    static ROOM: Cell<Option<StringBuilder>> = const { Cell::new(None) };
}

/// A text to which functions add what they return.
#[derive(Debug, Default)]
pub struct TextWriter {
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
        self.length += pieces.iter().map(|piece| piece.len()).sum::<usize>();
        if self.length <= MAX_LENGTH {
            self.text.push_pieces(pieces);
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
        if self.length != mark {
            self.length = mark;
            self.text.truncate(mark);
        }
    }

    /// The whole text, after which this is empty.
    #[inline]
    pub fn finish(&mut self) -> Completion<JsString> {
        check_length(self.length)?;
        let mut text = mem::take(&mut self.text);
        if text.len() > MOST_COPIED {
            return Ok(text.finish());
        }
        let copy = text.copy();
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
        text: StringBuilder::taking(text),
        length: start,
    };
    let result = write(&mut writer).and_then(|()| check_length(writer.length));
    if result.is_err() {
        writer.cut(start);
    }
    *text = writer.text.into_text();
    result
}
