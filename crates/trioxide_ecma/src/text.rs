//! What the language does with strings, for operands that the compiler knows are Strings and
//! Numbers. A position that a program leaves out is `None`.

use std::{borrow::Cow, cmp::Ordering, thread::LocalKey};

use smallvec::SmallVec;

use crate::{
    Completion, JsString, Value,
    builtins::string::{Substitution, get_substitution, lower_case, upper_case},
    environment::{Binding, Slot},
    error,
    instance::{Field, ValuePlace},
    list::{ListKey, OptionalNumber, OptionalString},
    operations::{Hint, NumberText, check_length, to_primitive, to_string, trim_string, trimmed},
    string::{Piece, StackText, StringBuilder, Units, latin1_unit},
};

/// One of the operands of a chain of `+`, or a part of a template.
pub struct Part<'t>(Content<'t>);

enum Content<'t> {
    Text(&'t JsString),
    Units(Units<'t>),
    /// More than U+00FF.
    Unit([u16; 1]),
    Ascii(&'static str),
    Number(NumberText),
}

impl<'t> Part<'t> {
    /// A String.
    #[inline]
    pub fn text(text: &'t JsString) -> Self {
        Self(Content::Text(text))
    }

    /// A literal of only ASCII characters.
    #[inline]
    pub const fn ascii(text: &'static str) -> Self {
        Self(Content::Ascii(text))
    }

    /// The String of `unit`, or `otherwise`.
    #[inline]
    pub fn unit(unit: Option<u16>, otherwise: &'static str) -> Self {
        let Some(unit) = unit else {
            return Self::ascii(otherwise);
        };
        Self(match latin1_unit(unit) {
            Some(units) => Content::Units(Units::Latin1(units)),
            None => Content::Unit([unit]),
        })
    }

    /// `text.slice(start, end)`.
    #[inline]
    pub fn slice(text: &'t JsString, start: Option<f64>, end: Option<f64>) -> Self {
        let (start, end) = sliced(text, start, end);
        Self(Content::Units(text.units().range(start, end)))
    }

    /// `text.substring(start, end)`.
    #[inline]
    pub fn between(text: &'t JsString, start: Option<f64>, end: Option<f64>) -> Self {
        let (start, end) = between(text, start, end);
        if end - start == text.len() {
            return Self(Content::Text(text));
        }
        Self(Content::Units(text.units().range(start, end)))
    }

    /// `text.trim()`.
    #[inline]
    pub fn trim(text: &'t JsString) -> Self {
        Self::trimmed(text, true, true)
    }

    /// `text.trimStart()`.
    #[inline]
    pub fn trim_start(text: &'t JsString) -> Self {
        Self::trimmed(text, true, false)
    }

    /// `text.trimEnd()`.
    #[inline]
    pub fn trim_end(text: &'t JsString) -> Self {
        Self::trimmed(text, false, true)
    }

    #[inline]
    fn trimmed(text: &'t JsString, is_start: bool, is_end: bool) -> Self {
        let (start, end) = trimmed(text, is_start, is_end);
        if end - start == text.len() {
            return Self(Content::Text(text));
        }
        Self(Content::Units(text.units().range(start, end)))
    }

    /// `ToString` of a String or `undefined`.
    #[inline]
    pub fn optional(text: &'t OptionalString) -> Self {
        if text.is_undefined() {
            Self::ascii("undefined")
        } else {
            Self::text(text.known_text())
        }
    }

    /// `ToString` of a Number.
    #[inline]
    pub fn number(number: f64) -> Self {
        Self(Content::Number(NumberText::new(number)))
    }

    /// `ToString` of a Boolean.
    #[inline]
    pub const fn boolean(boolean: bool) -> Self {
        Self::ascii(if boolean { "true" } else { "false" })
    }

    #[inline]
    fn len(&self) -> usize {
        match &self.0 {
            Content::Text(text) => text.len(),
            Content::Ascii(text) => text.len(),
            Content::Units(units) => units.len(),
            Content::Unit(_) => 1,
            Content::Number(number) => number.as_bytes().len(),
        }
    }

    #[expect(
        clippy::inline_always,
        reason = "what each part is is only known where it is made"
    )]
    #[inline(always)]
    fn piece(&self) -> Piece<'_> {
        Piece::Units(match &self.0 {
            Content::Text(text) => return Piece::Text(text),
            Content::Units(units) => *units,
            Content::Unit(unit) => Units::Utf16(unit),
            Content::Ascii(text) => Units::Latin1(text.as_bytes()),
            Content::Number(number) => Units::Latin1(number.as_bytes()),
        })
    }
}

impl StackText {
    /// `text.slice(start, end)`.
    #[inline]
    pub fn slice<'p>(
        &'p mut self,
        text: &'p JsString,
        start: Option<f64>,
        end: Option<f64>,
    ) -> &'p JsString {
        let (start, end) = sliced(text, start, end);
        self.part(text, start, end)
    }

    /// `text.substring(start, end)`.
    #[inline]
    pub fn between<'p>(
        &'p mut self,
        text: &'p JsString,
        start: Option<f64>,
        end: Option<f64>,
    ) -> &'p JsString {
        let (start, end) = between(text, start, end);
        self.part(text, start, end)
    }

    /// `text.trim()`.
    #[inline]
    pub fn trim<'p>(&'p mut self, text: &'p JsString) -> &'p JsString {
        let (start, end) = trimmed(text, true, true);
        self.part(text, start, end)
    }

    /// `text.trimStart()`.
    #[inline]
    pub fn trim_start<'p>(&'p mut self, text: &'p JsString) -> &'p JsString {
        let (start, end) = trimmed(text, true, false);
        self.part(text, start, end)
    }

    /// `text.trimEnd()`.
    #[inline]
    pub fn trim_end<'p>(&'p mut self, text: &'p JsString) -> &'p JsString {
        let (start, end) = trimmed(text, false, true);
        self.part(text, start, end)
    }

    /// [`concat`].
    #[expect(
        clippy::inline_always,
        reason = "what each part is is only known where it is made"
    )]
    #[inline(always)]
    pub fn concat<const N: usize>(&mut self, parts: &[Part<'_>; N]) -> Completion<&JsString> {
        self.short_or(&pieces(parts), || concat(parts))
    }
}

/// How many code units pieces have together, if a string can have so many.
#[inline]
fn length_of(pieces: &[Piece<'_>]) -> Completion<usize> {
    let length = pieces.iter().map(|piece| piece.len()).sum();
    check_length(length)?;
    Ok(length)
}

#[expect(
    clippy::inline_always,
    reason = "what each part is is only known where it is made"
)]
#[inline(always)]
pub(crate) fn pieces<'p, const N: usize>(parts: &'p [Part<'_>; N]) -> [Piece<'p>; N] {
    // Unlike a loop, `array::from_fn` isn't always inlined.
    let mut pieces = [Piece::Units(Units::Latin1(&[])); N];
    for (piece, part) in pieces.iter_mut().zip(parts) {
        *piece = part.piece();
    }
    pieces
}

/// The string-concatenation of all parts.
///
/// This is inlined, as the compiler then knows what each part is.
#[expect(
    clippy::inline_always,
    reason = "what each part is is only known where it is made"
)]
#[inline(always)]
pub fn concat<const N: usize>(parts: &[Part<'_>; N]) -> Completion<JsString> {
    concat_pieces(&pieces(parts))
}

#[inline]
fn concat_pieces<const N: usize>(pieces: &[Piece<'_>; N]) -> Completion<JsString> {
    match JsString::of_short_pieces(pieces) {
        Some(text) => Ok(text),
        None => concat_any(pieces),
    }
}

#[inline(never)]
fn concat_any(pieces: &[Piece<'_>]) -> Completion<JsString> {
    let length = length_of(pieces)?;
    // Often nothing is before or after a text.
    if let Some(Piece::Text(text)) = pieces.iter().find(|piece| piece.len() == length) {
        return Ok(JsString::clone(text));
    }
    Ok(JsString::of_pieces(pieces))
}

/// `text += parts`, where a program's variable holds `text`.
#[expect(
    clippy::inline_always,
    reason = "what each part is is only known where it is made"
)]
#[inline(always)]
pub fn append<const N: usize>(
    text: &mut impl GrowingText,
    parts: &[Part<'_>; N],
) -> Completion<()> {
    let (text, pieces) = (text.growing(), pieces(parts));
    if text.append_short(&pieces) {
        return Ok(());
    }
    append_any(text, &pieces)
}

#[inline(never)]
fn append_any(text: &mut JsString, pieces: &[Piece<'_>]) -> Completion<()> {
    let added = pieces.iter().map(|piece| piece.len()).sum::<usize>();
    check_length(text.len() + added)?;
    if added > 0 {
        text.append(pieces);
    }
    Ok(())
}

/// `text = before + text + after`, where a program's variable holds `text`.
#[expect(
    clippy::inline_always,
    reason = "what each part is is only known where it is made"
)]
#[inline(always)]
pub fn surround<const N: usize, const M: usize>(
    text: &mut impl GrowingText,
    before: &[Part<'_>; N],
    after: &[Part<'_>; M],
) -> Completion<()> {
    let (text, before, after) = (text.growing(), pieces(before), pieces(after));
    if text.surround_short(&before, &after) {
        return Ok(());
    }
    surround_any(text, &before, &after)
}

#[inline(never)]
fn surround_any(text: &mut JsString, before: &[Piece<'_>], after: &[Piece<'_>]) -> Completion<()> {
    let added = before.iter().chain(after).map(|piece| piece.len());
    let added = added.sum::<usize>();
    check_length(text.len() + added)?;
    if added > 0 {
        text.surround(before, after);
    }
    Ok(())
}

/// `text + parts`, where nothing uses `text` after this.
#[inline]
pub fn appended<const N: usize>(mut text: JsString, parts: &[Part<'_>; N]) -> Completion<JsString> {
    if text.is_only() {
        append(&mut text, parts)?;
        return Ok(text);
    }
    if text.is_empty() {
        return concat(parts);
    }
    let mut all: SmallVec<[Piece<'_>; 8]> = SmallVec::new();
    all.push(Piece::Text(&text));
    all.extend(pieces(parts));
    concat_any(&all)
}

/// A String that only its owner changes, or `undefined`.
pub trait GrowingText {
    /// The String that it is once something is added to it.
    fn growing(&mut self) -> &mut JsString;
}

impl GrowingText for JsString {
    #[inline]
    fn growing(&mut self) -> &mut JsString {
        self
    }
}

impl GrowingText for OptionalString {
    #[inline]
    fn growing(&mut self) -> &mut JsString {
        if self.is_undefined() {
            *self = JsString::from("undefined").into();
        }
        self.known_text_mut()
    }
}

/// Where a program keeps a String that several functions can change.
pub trait TextPlace {
    /// Has `change` change what is there, which must not run code of the program.
    fn update<R>(&self, change: impl FnOnce(&mut JsString) -> R) -> R;
}

impl TextPlace for Field<OptionalString> {
    #[inline]
    fn update<R>(&self, change: impl FnOnce(&mut JsString) -> R) -> R {
        Self::update(self, |held| change(held.growing()))
    }
}

impl TextPlace for Binding {
    #[inline]
    fn update<R>(&self, change: impl FnOnce(&mut JsString) -> R) -> R {
        self.update_text(change)
    }
}

impl TextPlace for Slot<'_> {
    #[inline]
    fn update<R>(&self, change: impl FnOnce(&mut JsString) -> R) -> R {
        self.update_text(change)
    }
}

impl<T: TextPlace> TextPlace for &T {
    #[inline]
    fn update<R>(&self, change: impl FnOnce(&mut JsString) -> R) -> R {
        T::update(self, change)
    }
}

impl TextPlace for &'static LocalKey<Binding> {
    #[inline]
    fn update<R>(&self, change: impl FnOnce(&mut JsString) -> R) -> R {
        self.with(|binding| binding.update_text(change))
    }
}

/// `place += parts`, where evaluating the parts can't change what is there.
#[expect(
    clippy::inline_always,
    reason = "what each part is is only known where it is made"
)]
#[inline(always)]
pub fn grow<const N: usize>(place: impl TextPlace, parts: &[Part<'_>; N]) -> Completion<()> {
    let pieces = pieces(parts);
    if place.update(|text| text.append_short(&pieces)) {
        return Ok(());
    }
    grow_any(&place, &pieces)
}

#[inline(never)]
fn grow_any(place: &impl TextPlace, pieces: &[Piece<'_>]) -> Completion<()> {
    let added = pieces.iter().map(|piece| piece.len()).sum::<usize>();
    check_length(place.update(|text| text.len()) + added)?;
    if added > 0 {
        place.update(|text| text.append(pieces));
    }
    Ok(())
}

/// `place += parts`, where the place can hold any value and evaluating the parts can't change what
/// is there.
#[expect(
    clippy::inline_always,
    reason = "what each part is is only known where it is made"
)]
#[inline(always)]
pub fn grow_value<const N: usize>(
    place: &impl ValuePlace,
    parts: &[Part<'_>; N],
) -> Completion<()> {
    let pieces = pieces(parts);
    if place.update_text(|text| text.append_short(&pieces)) == Some(true) {
        return Ok(());
    }
    grow_any_value(place, &pieces)
}

#[inline(never)]
fn grow_any_value(place: &impl ValuePlace, pieces: &[Piece<'_>]) -> Completion<()> {
    if let Some(result) = place.update_text(|text| append_any(text, pieces)) {
        return result;
    }
    let mut text = owned_to_text(place.held())?;
    append_any(&mut text, pieces)?;
    place.set_text(text);
    Ok(())
}

/// `place = text + parts`, where `text` is what was in `place` before the parts were evaluated.
#[expect(
    clippy::inline_always,
    reason = "what each part is is only known where it is made"
)]
#[inline(always)]
pub fn append_to<const N: usize>(
    place: impl TextPlace,
    text: JsString,
    parts: &[Part<'_>; N],
) -> Completion<()> {
    // What changes the place is only a text that isn't too long.
    let added = parts.iter().map(Part::len).sum::<usize>();
    check_length(text.len() + added)?;
    place.update(|held| {
        if held.is_same(&text) {
            // It can grow in place if nothing else has it.
            drop(text);
        } else {
            *held = text;
        }
        append(held, parts)
    })
}

/// The `length` of a concatenation.
#[expect(clippy::cast_possible_truncation, reason = "strings aren't that long")]
#[inline]
pub fn concatenation_length<const N: usize>(parts: &[Part<'_>; N]) -> Completion<u32> {
    let length = parts.iter().map(Part::len).sum();
    check_length(length)?;
    Ok(length as u32)
}

/// `concatenation === text`, where `text` can be `undefined`.
#[inline]
pub fn concatenation_is<const N: usize>(
    parts: &[Part<'_>; N],
    text: &impl AsText,
) -> Completion<bool> {
    let pieces = pieces(parts);
    let length = length_of(&pieces)?;
    Ok(text
        .as_text()
        .is_some_and(|text| text.len() == length && has_pieces(text, &pieces)))
}

/// `text === concatenation`, evaluated in that order.
#[inline]
pub fn is_concatenation<const N: usize>(
    text: &impl AsText,
    parts: &[Part<'_>; N],
) -> Completion<bool> {
    concatenation_is(parts, text)
}

/// A String, or what can be `undefined`.
pub trait AsText {
    /// The String.
    fn as_text(&self) -> Option<&JsString>;
}

impl AsText for JsString {
    #[inline]
    fn as_text(&self) -> Option<&JsString> {
        Some(self)
    }
}

impl AsText for OptionalString {
    #[inline]
    fn as_text(&self) -> Option<&JsString> {
        (!self.is_undefined()).then(|| self.known_text())
    }
}

/// Whether `text` starts with the pieces, which aren't longer.
#[inline(never)]
fn has_pieces(text: &JsString, pieces: &[Piece<'_>]) -> bool {
    let mut start = 0;
    pieces.iter().all(|piece| {
        let units = match *piece {
            Piece::Text(text) => text.units(),
            Piece::Units(units) => units,
        };
        let is_there = text.units().has_at(units, start);
        start += units.len();
        is_there
    })
}

/// `ToString` of what `+` adds to a String.
#[inline]
pub fn to_text(value: &Value) -> Completion<JsString> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Object(_) => to_string(&to_primitive(value, Hint::Default)?),
        value => to_string(value),
    }
}

/// [`to_text`] of a value that nothing else needs.
#[inline]
pub fn owned_to_text(value: Value) -> Completion<JsString> {
    match value {
        Value::String(text) => Ok(text),
        value => to_text(&value),
    }
}

/// `ToString` of a value that nothing else needs.
#[inline]
pub fn owned_to_string(value: Value) -> Completion<JsString> {
    match value {
        Value::String(text) => Ok(text),
        value => to_string(&value),
    }
}

/// `String(value)`.
pub fn string_of(value: &Value) -> Completion<JsString> {
    match value {
        Value::Symbol(symbol) => Ok(symbol.descriptive_string().into()),
        value => to_string(value),
    }
}

/// [`string_of`] a value that nothing else needs.
#[inline]
pub fn owned_string_of(value: Value) -> Completion<JsString> {
    match value {
        Value::String(text) => Ok(text),
        value => string_of(&value),
    }
}

/// The String in a value that the compiler proved to be one.
#[inline]
pub fn known_string(value: &Value) -> &JsString {
    match value {
        Value::String(text) => text,
        _ => crate::operations::disproved(),
    }
}

/// The String that a value is, which the compiler proved to be one.
#[inline]
pub fn into_string(value: Value) -> JsString {
    match value {
        Value::String(text) => text,
        _ => crate::operations::disproved(),
    }
}

/// `value === text`.
#[inline]
pub fn is_string(value: &Value, text: &JsString) -> bool {
    matches!(value, Value::String(own) if own == text)
}

/// `ToIntegerOrInfinity` of a position, if it isn't negative.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Rust makes a NaN 0 and what is too large the largest"
)]
#[inline]
fn place(position: f64) -> Option<usize> {
    let is_negative = position <= -1.0;
    (!is_negative).then_some(position as usize)
}

/// An absolute position, clamped to the string.
#[inline]
fn clamped(position: f64, length: usize) -> usize {
    place(position).unwrap_or(0).min(length)
}

/// A position that counts from the end if it is negative, clamped to the string.
#[inline]
fn relative(position: f64, length: usize) -> usize {
    match place(position) {
        Some(place) => place.min(length),
        None => length.saturating_sub(place(-position).unwrap_or(0)),
    }
}

/// Where `slice` starts and ends.
#[inline]
fn sliced(text: &JsString, start: Option<f64>, end: Option<f64>) -> (usize, usize) {
    let start = relative(start.unwrap_or(0.0), text.len());
    let end = end.map_or(text.len(), |end| relative(end, text.len()));
    (start, end.max(start))
}

/// Where `substring` starts and ends.
#[inline]
fn between(text: &JsString, start: Option<f64>, end: Option<f64>) -> (usize, usize) {
    let start = clamped(start.unwrap_or(0.0), text.len());
    let end = end.map_or(text.len(), |end| clamped(end, text.len()));
    (start.min(end), start.max(end))
}

#[expect(clippy::cast_precision_loss, reason = "strings aren't that long")]
#[inline]
fn number(index: Option<usize>) -> f64 {
    index.map_or(-1.0, |index| index as f64)
}

/// The methods of `String.prototype`, and what else programs do with strings.
impl JsString {
    /// Its `length`.
    #[expect(clippy::cast_possible_truncation, reason = "strings aren't that long")]
    #[inline]
    pub fn length(&self) -> u32 {
        self.len() as u32
    }

    /// `this === text`, for a literal of only ASCII characters.
    #[inline]
    pub fn is(&self, text: &'static str) -> bool {
        self.is_ascii_text(text.as_bytes())
    }

    /// How it compares with a literal of only ASCII characters.
    #[inline]
    pub fn order(&self, text: &'static str) -> Option<Ordering> {
        Some(match self.units() {
            Units::Latin1(units) => units.cmp(text.as_bytes()),
            Units::Utf16(units) => units.iter().copied().cmp(text.bytes().map(u16::from)),
        })
    }

    /// The String of `unit`, or `undefined`.
    #[inline]
    #[must_use]
    pub fn of_unit(unit: Option<u16>) -> OptionalString {
        unit.map_or(OptionalString::UNDEFINED, |unit| {
            Self::from_unit(unit).into()
        })
    }

    /// The String of `unit`, or the empty one.
    #[inline]
    #[must_use]
    pub fn of_unit_or_empty(unit: Option<u16>) -> Self {
        unit.map_or_else(Self::empty, Self::from_unit)
    }

    /// `this[index]`.
    #[inline]
    pub fn element(&self, index: impl ListKey) -> OptionalString {
        match self.unit(index) {
            Some(unit) => Self::from_unit(unit).into(),
            None => OptionalString::UNDEFINED,
        }
    }

    /// `this.split(separator)`.
    pub fn split(&self, separator: &Self) -> Vec<OptionalString> {
        if separator.is_empty() {
            let units = (0..self.len()).filter_map(|index| self.code_unit_at(index));
            return units.map(|unit| Self::from_unit(unit).into()).collect();
        }
        let mut parts = Vec::new();
        let mut start = 0;
        while let Some(position) = self.index_of(separator, start) {
            parts.push(self.substring(start, position).into());
            start = position + separator.len();
        }
        parts.push(self.substring(start, self.len()).into());
        parts
    }

    /// `this.localeCompare(other)`.
    pub fn locale_compare(&self, other: &Self) -> Completion<f64> {
        crate::builtins::string::compare_in_locale(self, other)
    }

    /// The code unit that `this[index]` is made of.
    #[inline]
    pub fn unit(&self, index: impl ListKey) -> Option<u16> {
        self.code_unit_at(index.index()? as usize)
    }

    /// `charAt`.
    #[inline]
    #[must_use]
    pub fn char_at(&self, position: f64) -> Self {
        match place(position) {
            Some(place) if let Some(unit) = self.code_unit_at(place) => Self::from_unit(unit),
            _ => Self::empty(),
        }
    }

    /// `charCodeAt`.
    #[inline]
    pub fn char_code_at(&self, position: f64) -> f64 {
        let unit = place(position).and_then(|place| self.code_unit_at(place));
        unit.map_or(f64::NAN, f64::from)
    }

    /// `charCodeAt`, for a position that the compiler knows to be inside.
    #[inline]
    pub fn known_code_at(&self, index: impl ListKey) -> u32 {
        self.units().known_code_at(index)
    }

    /// `charCodeAt`, for a position that can be an integer.
    #[inline]
    pub fn code_at(&self, index: impl ListKey) -> f64 {
        self.unit(index).map_or(f64::NAN, f64::from)
    }

    /// `codePointAt` for a position that can be an integer.
    #[inline]
    pub fn point(&self, index: impl ListKey) -> OptionalNumber {
        self.units().point(index)
    }

    /// `codePointAt`.
    #[inline]
    pub fn point_at(&self, position: f64) -> OptionalNumber {
        let point = place(position).and_then(|place| self.code_point_at(place));
        point.map_or(OptionalNumber::UNDEFINED, |(point, _)| {
            f64::from(point).into()
        })
    }

    /// `endsWith`.
    #[inline]
    pub fn ends_with(&self, search: &Self, end: Option<f64>) -> bool {
        let end = end.map_or(self.len(), |end| clamped(end, self.len()));
        end.checked_sub(search.len())
            .is_some_and(|start| self.has_at(search, start))
    }

    /// `startsWith`.
    #[inline]
    pub fn starts_with(&self, search: &Self, start: Option<f64>) -> bool {
        self.has_at(search, clamped(start.unwrap_or(0.0), self.len()))
    }

    /// `includes`.
    #[inline]
    pub fn includes(&self, search: &Self, start: Option<f64>) -> bool {
        let start = clamped(start.unwrap_or(0.0), self.len());
        self.index_of(search, start).is_some()
    }

    /// `includes` of the character that is this code unit, or of `undefined`.
    #[inline]
    #[must_use]
    pub fn includes_unit(&self, unit: Option<u16>) -> bool {
        match unit {
            Some(unit) => self.units().position(unit, 0).is_some(),
            None => self.includes(&crate::text!("undefined"), None),
        }
    }

    /// `indexOf`.
    #[inline]
    pub fn first_index(&self, search: &Self, start: Option<f64>) -> f64 {
        number(self.index_of(search, clamped(start.unwrap_or(0.0), self.len())))
    }

    /// `lastIndexOf`.
    #[inline]
    pub fn last_index(&self, search: &Self, start: Option<f64>) -> f64 {
        let start = start.filter(|start| !start.is_nan());
        let start = start.map_or(self.len(), |start| clamped(start, self.len()));
        number(self.last_index_of(search, start))
    }

    /// `slice`.
    #[inline]
    #[must_use]
    pub fn slice(&self, start: Option<f64>, end: Option<f64>) -> Self {
        let (start, end) = sliced(self, start, end);
        self.substring(start, end)
    }

    /// `substring`.
    #[inline]
    #[must_use]
    pub fn between(&self, start: Option<f64>, end: Option<f64>) -> Self {
        let (start, end) = between(self, start, end);
        self.substring(start, end)
    }

    /// `trim`.
    #[must_use]
    pub fn trim(&self) -> Self {
        trim_string(self, true, true)
    }

    /// `trimStart`.
    #[must_use]
    pub fn trim_start(&self) -> Self {
        trim_string(self, true, false)
    }

    /// `trimEnd`.
    #[must_use]
    pub fn trim_end(&self) -> Self {
        trim_string(self, false, true)
    }

    /// `toLowerCase`.
    #[must_use]
    pub fn to_lower_case(&self) -> Self {
        lower_case(self)
    }

    /// `toUpperCase`.
    #[must_use]
    pub fn to_upper_case(&self) -> Self {
        upper_case(self)
    }

    /// `repeat`.
    pub fn repeat(&self, count: f64) -> Completion<Self> {
        if count <= -1.0 || count.is_infinite() {
            let message = format!("Invalid count value: {}", crate::number_to_string(count));
            return Err(error::range_error(&message));
        }
        if self.is_empty() {
            return Ok(self.clone());
        }
        let count = place(count).unwrap_or(0);
        check_length(self.len().saturating_mul(count))?;
        Ok(match self.units() {
            Units::Latin1(units) => Self::from_latin1(&[&units.repeat(count)]),
            Units::Utf16(units) => Self::from_utf16(&units.repeat(count)),
        })
    }

    /// `padStart`.
    pub fn pad_start(&self, length: f64, filler: Option<&Self>) -> Completion<Self> {
        if let Some(padded) = self.pad_start_shortly(length, filler) {
            return Ok(padded);
        }
        Ok(self.padding(length, filler)?.concat(self))
    }

    /// `padEnd`.
    pub fn pad_end(&self, length: f64, filler: Option<&Self>) -> Completion<Self> {
        Ok(self.concat(&self.padding(length, filler)?))
    }

    /// [`pad_start`](Self::pad_start) of a short text, such as a number in a table or a date.
    #[inline]
    fn pad_start_shortly(&self, length: f64, filler: Option<&Self>) -> Option<Self> {
        let length = place(length).unwrap_or(0);
        if length <= self.len() {
            return Some(self.clone());
        }
        let filler = match filler.map(Self::units) {
            None => b' ',
            Some(Units::Latin1(&[unit])) => unit,
            _ => return None,
        };
        let Units::Latin1(units) = self.units() else {
            return None;
        };
        let padding = [filler; 32];
        let padding = padding.get(..length - units.len())?;
        Some(Self::from_latin1(&[padding, units]))
    }

    /// What `StringPad` adds.
    fn padding(&self, length: f64, filler: Option<&Self>) -> Completion<Self> {
        let length = place(length).unwrap_or(0);
        let filler = filler.map_or_else(|| Cow::Owned(" ".into()), Cow::Borrowed);
        if length <= self.len() || filler.is_empty() {
            return Ok(Self::empty());
        }
        check_length(length)?;
        let count = length - self.len();
        Ok(match filler.units() {
            Units::Latin1(units) => {
                let units: Vec<u8> = units.iter().copied().cycle().take(count).collect();
                Self::from_latin1(&[&units])
            }
            Units::Utf16(units) => {
                let units: Vec<u16> = units.iter().copied().cycle().take(count).collect();
                Self::from_utf16(&units)
            }
        })
    }

    /// `replace` of a String with one.
    pub fn replace(&self, search: &Self, template: &Self) -> Completion<Self> {
        let first = self.index_of(search, 0);
        self.replace_at(first, search, template, false)
    }

    /// `replaceAll` of a String with one.
    pub fn replace_all(&self, search: &Self, template: &Self) -> Completion<Self> {
        let first = self.index_of(search, 0);
        self.replace_at(first, search, template, true)
    }

    fn replace_at(
        &self,
        mut found: Option<usize>,
        search: &Self,
        template: &Self,
        all: bool,
    ) -> Completion<Self> {
        if found.is_none() {
            return Ok(self.clone());
        }
        let mut out = StringBuilder::with_capacity(self.len() + template.len());
        let mut end = 0;
        while let Some(position) = found {
            out.push_range(self, end, position);
            let substitution = Substitution {
                matched: search,
                text: self,
                position,
                captures: &[],
                groups: &Value::Undefined,
            };
            get_substitution(&mut out, &substitution, template)?;
            check_length(out.len())?;
            end = position + search.len();
            found = if all {
                self.index_of(search, position + search.len().max(1))
            } else {
                None
            };
        }
        out.push_range(self, end, self.len());
        check_length(out.len())?;
        Ok(out.finish())
    }
}

/// The code unit that `String.fromCharCode` makes a String of.
#[expect(clippy::cast_possible_truncation, reason = "`ToUint16`")]
#[inline]
pub fn unit_of(number: f64) -> u16 {
    crate::number_to_uint32(number) as u16
}

/// The characters of a String, for a `for`-`of` loop.
#[derive(Debug)]
pub struct Characters {
    text: JsString,
    next: usize,
}

impl Characters {
    /// Those of `text`.
    #[inline]
    #[must_use]
    pub fn new(text: JsString) -> Self {
        Self { text, next: 0 }
    }

    /// Those of the value of the expression `name` in a `for`-`of` loop.
    #[inline]
    pub fn of(text: &OptionalString, name: &str) -> Completion<Self> {
        match text.text() {
            Some(text) => Ok(Self::new(text.clone())),
            None => Err(crate::list::undefined_not_iterable(name)),
        }
    }
}

impl Iterator for Characters {
    type Item = JsString;

    #[inline]
    fn next(&mut self) -> Option<JsString> {
        let unit = self.text.code_unit_at(self.next)?;
        let start = self.next;
        if (0xD800..0xDC00).contains(&unit)
            && let Some((_, width @ 2)) = self.text.code_point_at(start)
        {
            self.next += width;
            return Some(self.text.substring(start, self.next));
        }
        self.next += 1;
        Some(JsString::from_unit(unit))
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let most = self.text.len() - self.next;
        // Two units can be one character.
        let is_exact = matches!(self.text.units(), Units::Latin1(_));
        let least = if is_exact { most } else { most.div_ceil(2) };
        (least, Some(most))
    }
}

impl Units<'_> {
    /// The string's `length`.
    #[expect(clippy::cast_possible_truncation, reason = "no string is longer")]
    #[inline]
    #[must_use]
    pub fn length(self) -> u32 {
        self.len() as u32
    }

    /// The code unit that `text[index]` is made of.
    #[inline]
    pub fn unit(self, index: impl ListKey) -> Option<u16> {
        let index = index.index()? as usize;
        match self {
            Self::Latin1(units) => units.get(index).copied().map(u16::from),
            Self::Utf16(units) => units.get(index).copied(),
        }
    }

    /// `text.codePointAt(index)`, for a position that can be an integer.
    #[inline]
    pub fn point(self, index: impl ListKey) -> OptionalNumber {
        let Some(index) = index.index() else {
            return OptionalNumber::UNDEFINED;
        };
        let point = match self {
            Self::Latin1(units) => units.get(index as usize).copied().map(u32::from),
            Self::Utf16(units) => match units.get(index as usize..) {
                Some([first @ 0xD800..0xDC00, second @ 0xDC00..0xE000, ..]) => {
                    let (first, second) = (u32::from(*first), u32::from(*second));
                    Some(0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00))
                }
                Some([unit, ..]) => Some(u32::from(*unit)),
                _ => None,
            },
        };
        point.map_or(OptionalNumber::UNDEFINED, |point| f64::from(point).into())
    }

    /// `text[index]`.
    #[inline]
    pub fn element(self, index: impl ListKey) -> OptionalString {
        match self.unit(index) {
            Some(unit) => JsString::from_unit(unit).into(),
            None => OptionalString::UNDEFINED,
        }
    }

    /// `text.charCodeAt(index)`, for a position that the compiler knows to be inside.
    #[inline]
    pub fn known_code_at(self, index: impl ListKey) -> u32 {
        self.unit(index)
            .map_or_else(|| crate::operations::disproved(), u32::from)
    }

    /// `text.charCodeAt(index)`, for a position that can be an integer.
    #[inline]
    pub fn code_at(self, index: impl ListKey) -> f64 {
        self.unit(index).map_or(f64::NAN, f64::from)
    }
}

#[cfg(test)]
mod tests {
    use super::{Part, StackText, concat};
    use crate::{JsString, Value, function::lent};

    #[test]
    fn positions_are_those_of_the_language() {
        let text = JsString::from("abcde");
        let slice = |start, end| text.slice(Some(start), end).to_string();
        assert_eq!(slice(-2.5, None), "de");
        assert_eq!(slice(-0.5, Some(2.9)), "ab");
        assert_eq!(slice(f64::NAN, Some(-4.0)), "a");
        assert_eq!(slice(f64::NEG_INFINITY, Some(f64::INFINITY)), "abcde");
        assert_eq!(slice(3.0, Some(1.0)), "");
        assert_eq!(text.between(Some(3.0), Some(-1.0)).to_string(), "abc");
        assert!(text.char_code_at(-1.0).is_nan());
        assert!(text.char_code_at(f64::INFINITY).is_nan());
        assert_eq!(text.char_code_at(-0.9).to_bits(), 97_f64.to_bits());
        assert_eq!(text.element(1.5), super::OptionalString::UNDEFINED);
    }

    #[test]
    fn what_keeps_a_stacked_string_copies_it() {
        let long = JsString::from("0123456789".repeat(50).as_str());
        let wide = JsString::from("ab\u{416}cd");
        let mut kept = Vec::new();
        let mut values = Vec::new();
        for start in [0.0, 100.0, 495.0] {
            let (mut one, mut other, mut short) =
                (StackText::new(), StackText::new(), StackText::new());
            let part = one.slice(&long, Some(start), None);
            let inside = other.slice(part, Some(2.0), Some(300.0));
            kept.extend([part.clone(), inside.clone(), inside.slice(Some(1.0), None)]);
            let made = short
                .concat(&[Part::number(start), Part::ascii("-"), Part::text(&wide)])
                .expect("it is short");
            values.push(Value::clone(&lent(made)));
            let end = one.slice(made, Some(-2.0), None);
            kept.extend([made.clone(), end.clone(), end.concat(made)]);
            let narrow = other.slice(&wide, Some(0.0), Some(2.0));
            assert_eq!((narrow, end), (&"ab".into(), &"cd".into()));
            // Its place is used again.
            kept.push(other.trim(&" x ".into()).clone());
        }
        drop(long);
        let lengths: Vec<_> = kept.iter().map(JsString::len).collect();
        assert_eq!(lengths[..7], [500, 298, 297, 7, 2, 9, 1]);
        assert_eq!(lengths[14..], [5, 3, 2, 9, 2, 11, 1]);
        assert_eq!(kept[8].to_string(), "2345678901".repeat(30)[..298]);
        assert_eq!(kept[19].to_string(), "cd495-ab\u{416}cd");
        for (value, start) in values.iter().zip(["0", "100", "495"]) {
            let expected = Value::from(format!("{start}-ab\u{416}cd").as_str());
            assert!(crate::is_strictly_equal(value, &expected));
        }
    }

    #[test]
    fn concatenations_keep_every_unit() {
        let long = JsString::from("x".repeat(200).as_str());
        let wide = JsString::from("\u{1F600}");
        let parts = |first| {
            [
                Part::text(first),
                Part::ascii("-"),
                Part::number(1.5),
                Part::text(&wide),
                Part::boolean(true),
            ]
        };
        for first in [&long, &wide] {
            let Ok(joined) = concat(&parts(first)) else {
                panic!("it is short");
            };
            assert_eq!(joined.to_string(), format!("{first}-1.5\u{1F600}true"));
        }
    }
}
