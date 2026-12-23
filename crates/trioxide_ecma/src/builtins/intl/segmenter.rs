//! `Intl.Segmenter` (ECMA-402 §19).

use std::{cell::Cell, rc::Rc};

use icu_segmenter::{
    GraphemeClusterSegmenter, SentenceSegmenter, WordSegmenter,
    options::{SentenceBreakInvariantOptions, WordBreakInvariantOptions},
};

use super::{
    IntlSlots, Service, canonicalize_locale_list, define_class, locale_matcher, lookup,
    options_object, prototypes, record, slots, string_option, supported_locales_of,
};
use crate::{
    Call, Completion, JsString, Object, Symbol, Value,
    builtins::{Slots, create_from_constructor, incompatible_receiver},
    create_iter_result_object, to_integer_or_infinity, to_string,
};

const NAME: &str = "Intl.Segmenter";

/// The internal slots of an `Intl.Segmenter`.
#[derive(Debug)]
pub(crate) struct Segmenter {
    locale: String,
    granularity: &'static str,
}

/// A text and where its segments end.
#[derive(Debug)]
struct Segmented {
    text: JsString,
    /// The end of each segment, and whether it is like a word.
    ends: Vec<(usize, bool)>,
    has_words: bool,
}

/// The internal slots of what `segment` returns.
#[derive(Debug)]
pub(crate) struct Segments(Rc<Segmented>);

/// The internal slots of its iterators.
#[derive(Debug)]
pub(crate) struct SegmentIterator {
    segmented: Rc<Segmented>,
    next: Cell<usize>,
}

impl Segmented {
    fn new(text: JsString, granularity: &str) -> Self {
        let units = text.to_units();
        let ends = match granularity {
            "word" => WordSegmenter::new_dictionary(WordBreakInvariantOptions::default())
                .segment_utf16(&units)
                .iter_with_word_type()
                .map(|(end, kind)| (end, kind.is_word_like()))
                .collect::<Vec<_>>(),
            "sentence" => SentenceSegmenter::new(SentenceBreakInvariantOptions::default())
                .segment_utf16(&units)
                .map(|end| (end, false))
                .collect(),
            _ => GraphemeClusterSegmenter::new()
                .segment_utf16(&units)
                .map(|end| (end, false))
                .collect(),
        };
        Self {
            text,
            // Its first boundary is the start of the text.
            ends: ends.into_iter().filter(|(end, _)| *end > 0).collect(),
            has_words: granularity == "word",
        }
    }

    /// `CreateSegmentDataObject`.
    fn segment(&self, index: usize) -> Option<Value> {
        let (end, is_word) = *self.ends.get(index)?;
        let start = index.checked_sub(1).map_or(0, |before| self.ends[before].0);
        let mut properties = vec![
            ("segment", self.text.substring(start, end).into()),
            ("index", start.into()),
            ("input", self.text.clone().into()),
        ];
        if self.has_words {
            properties.push(("isWordLike", is_word.into()));
        }
        Some(record(&properties))
    }
}

fn this_segmenter<'v>(call: &Call<'v>, method: &str) -> Completion<&'v Segmenter> {
    match slots(call.this) {
        Some(IntlSlots::Segmenter(segmenter)) => Ok(segmenter),
        _ => Err(incompatible_receiver(method, call.this)),
    }
}

fn this_segments<'v>(call: &Call<'v>, method: &str) -> Completion<&'v Rc<Segmented>> {
    match slots(call.this) {
        Some(IntlSlots::Segments(Segments(segmented))) => Ok(segmented),
        _ => Err(incompatible_receiver(method, call.this)),
    }
}

fn create(call: &Call<'_>) -> Completion<Segmenter> {
    let requested = canonicalize_locale_list(&call.argument(0))?;
    let options = options_object(call.argument(1))?;
    locale_matcher(&options, NAME)?;
    let granularities = ["grapheme", "word", "sentence"];
    let granularity = string_option(&options, "granularity", &granularities, NAME)?;
    Ok(Segmenter {
        locale: lookup(&requested, Service::Segmentation).0.to_string(),
        granularity: granularity.unwrap_or("grapheme"),
    })
}

fn with_slots(prototype: &Object, slots: IntlSlots) -> Value {
    Object::with_slots(Some(prototype.clone()), Slots::Intl(Box::new(slots))).into()
}

pub(super) fn set_up(intl: &Object) {
    let prototype = &prototypes().segmenter;
    let constructor = define_class(intl, "Segmenter", prototype, |call| {
        if call.new_target.is_none() {
            return create_from_constructor(call, NAME, &prototypes().segmenter, Slots::Ordinary)
                .map(Value::from);
        }
        let slots = Slots::Intl(Box::new(IntlSlots::Segmenter(create(call)?)));
        Ok(create_from_constructor(call, NAME, &prototypes().segmenter, slots)?.into())
    });
    constructor.methods(&[("supportedLocalesOf", 1, |call| {
        supported_locales_of(call, Service::Segmentation, NAME)
    })]);
    prototype.methods(&[
        ("resolvedOptions", 0, |call| {
            let own = this_segmenter(call, "Intl.Segmenter.prototype.resolvedOptions")?;
            Ok(record(&[
                ("locale", own.locale.as_str().into()),
                ("granularity", own.granularity.into()),
            ]))
        }),
        ("segment", 1, |call| {
            let own = this_segmenter(call, "Intl.Segmenter.prototype.segment")?;
            let segmented = Segmented::new(to_string(&call.argument(0))?, own.granularity);
            let slots = IntlSlots::Segments(Segments(Rc::new(segmented)));
            Ok(with_slots(&prototypes().segments, slots))
        }),
    ]);

    let prototype = &prototypes().segments;
    prototype.methods(&[("containing", 1, |call| {
        let own = this_segments(call, "%SegmentsPrototype%.containing")?;
        let index = to_integer_or_infinity(&call.argument(0))?;
        if index < 0.0 || !index.is_finite() {
            return Ok(Value::Undefined);
        }
        let index = crate::number_to_index(index);
        let segment = own.ends.partition_point(|(end, _)| *end <= index);
        Ok(own.segment(segment).unwrap_or_default())
    })]);
    prototype.symbol_method(Symbol::iterator(), 0, |call| {
        let own = this_segments(call, "%SegmentsPrototype%[Symbol.iterator]")?;
        let slots = IntlSlots::SegmentIterator(SegmentIterator {
            segmented: own.clone(),
            next: Cell::new(0),
        });
        Ok(with_slots(&prototypes().segment_iterator, slots))
    });

    let prototype = &prototypes().segment_iterator;
    prototype.methods(&[("next", 0, |call| {
        let Some(IntlSlots::SegmentIterator(own)) = slots(call.this) else {
            return Err(incompatible_receiver(
                "%SegmentIterator.prototype%.next",
                call.this,
            ));
        };
        let segment = own.segmented.segment(own.next.get());
        if segment.is_some() {
            own.next.set(own.next.get() + 1);
        }
        let is_done = segment.is_none();
        Ok(create_iter_result_object(
            segment.unwrap_or_default(),
            is_done,
        ))
    })]);
    prototype.to_string_tag("Segmenter String Iterator");
}
