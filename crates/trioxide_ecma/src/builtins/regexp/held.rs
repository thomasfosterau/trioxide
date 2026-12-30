//! Regular expressions of which a program only uses methods and `lastIndex`.

use std::{cell::Cell, rc::Rc};

use super::{Found, RegExp, match_array, remember, texts};
use crate::{JsString, Made, Value, lasting::keep, list::OptionalString, to_length};

/// What the constant for a literal holds if nothing sees its object, which this has no need of.
#[derive(Debug)]
pub struct Pattern {
    regexp: Rc<RegExp>,
    /// Its only property that changes.
    last_index: Cell<f64>,
}

/// The [`Pattern`] of a literal, which is made once.
#[macro_export]
macro_rules! pattern {
    ($source:literal, $flags:literal, $matcher:expr) => {{
        ::std::thread_local!(
            static PATTERN: $crate::Made<$crate::Pattern> = const { $crate::Made::new() }
        );
        PATTERN.with(|it| {
            it.get_or(|it| match $crate::regexp_literal($source, $flags, $matcher) {
                Ok(regexp) => $crate::Pattern::first(regexp, it),
                Err(_) => ::std::unreachable!("the compiler wrote its matcher"),
            })
        })
    }};
}

impl Pattern {
    /// The one of an expression that was just made, kept in `made`. For [`pattern!`].
    #[cold]
    #[inline(never)]
    pub fn first(regexp: Rc<RegExp>, made: &Made<Self>) -> &'static Self {
        made.set(keep(Self {
            regexp,
            last_index: Cell::new(0.0),
        }))
    }

    /// `lastIndex`.
    #[inline]
    pub fn last_index(&self) -> f64 {
        self.last_index.get()
    }

    /// Sets that, and returns the same.
    #[inline]
    pub fn set_last_index(&self, index: f64) -> f64 {
        self.last_index.set(index);
        index
    }

    /// `test(text)`. The last argument is whether something could ask for `RegExp.$1`.
    #[inline]
    pub fn test(&self, text: &JsString, is_remembered: bool) -> bool {
        if !is_remembered && let Some((matcher, units)) = self.regexp.matcher(text) {
            if !self.has_state() {
                return (matcher.find)(units, 0, false, &mut []).is_some();
            }
            if let Some(start) = self.start(text) {
                let found = (matcher.find)(units, start, self.regexp.is_sticky, &mut []);
                self.move_on(found.map(|(_, end)| end));
                return found.is_some();
            }
        }
        self.find(text, is_remembered).is_some()
    }

    /// `exec(text)`, as an `Option` of what the match and its groups are.
    pub fn exec(&self, text: &JsString, is_remembered: bool) -> Option<Vec<OptionalString>> {
        Some(texts(&self.find(text, is_remembered)?, text))
    }

    /// The same as an array with an `index` and so on, or `null`.
    pub fn exec_to_array(&self, text: &JsString, is_remembered: bool) -> Value {
        self.find(text, is_remembered)
            .map_or(Value::Null, |it| match_array(&self.regexp, &it, text))
    }

    /// Whether it starts at `lastIndex`.
    #[inline]
    fn has_state(&self) -> bool {
        self.regexp.is_global || self.regexp.is_sticky
    }

    /// `lastIndex`, if that is in the text.
    #[inline]
    fn start(&self, text: &JsString) -> Option<usize> {
        let index = self.last_index.get();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "compared with what it was"
        )]
        let whole = index as u32;
        let start = if f64::from(whole).to_bits() == index.to_bits() {
            whole as usize
        } else {
            to_length(&index.into()).unwrap_or(0)
        };
        (start <= text.len()).then_some(start)
    }

    /// Sets `lastIndex` to where a match ends, or to 0 if there is none.
    #[inline]
    fn move_on(&self, end: Option<usize>) {
        #[expect(clippy::cast_precision_loss, reason = "lengths are under 2^53")]
        self.last_index.set(end.unwrap_or(0) as f64);
    }

    /// `RegExpBuiltinExec`.
    fn find(&self, text: &JsString, is_remembered: bool) -> Option<Found> {
        let found = if self.has_state() {
            let found = self
                .start(text)
                .and_then(|start| self.regexp.find(text, start));
            self.move_on(found.as_ref().map(Found::end));
            found
        } else {
            self.regexp.find(text, 0)
        };
        if is_remembered && let Some(found) = &found {
            remember(text, found);
        }
        found
    }
}
