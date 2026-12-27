//! Short strings that data repeats, such as `"shipped"` in many rows of a JSON text.
//!
//! A parser makes each string of its text, and many are the same as one that it made shortly
//! before. This remembers some of the last ones, so that those share its memory.

use std::cell::Cell;

use super::{JsString, Units};
use crate::lasting;

/// Longer strings are seldom repeated.
const LONGEST: usize = 32;

/// How many strings are remembered, each in the one place that its code units give it. A power of
/// two.
const PLACES: usize = 256;

/// How many more strings of a length may be new than are repeated before this stops looking for
/// those. What one property holds often has about one length: a date is always new, and a status
/// hardly ever.
const MOST_CREDIT: i32 = 1 << 8;

/// What a repeated string is worth in new ones.
const WORTH: i32 = 4;

/// How many strings go without a look after that.
const PAUSE: i32 = 1 << 12;

/// How many then have to show that looking is worth it again.
const TRIAL: i32 = 1 << 6;

/// The first and last code units, which is all of them in a string of at most 16.
type Ends = (u64, u64);

struct Place {
    ends: Cell<Ends>,
    text: Cell<Option<JsString>>,
}

struct Repeated {
    places: [Place; PLACES],
    /// For each length, how many more may be new, or if negative, how many go without a look.
    credit: [Cell<i32>; LONGEST + 1],
}

thread_local! {
    static REPEATED: Cell<Option<&'static Repeated>> = const { Cell::new(None) };
}

fn ends_of(units: &[u8]) -> Ends {
    let length = units.len();
    if let (Some(first), Some(last)) = (units.first_chunk::<8>(), units.last_chunk::<8>()) {
        (u64::from_le_bytes(*first), u64::from_le_bytes(*last))
    } else if let (Some(first), Some(last)) = (units.first_chunk::<4>(), units.last_chunk::<4>()) {
        let (first, last) = (u32::from_le_bytes(*first), u32::from_le_bytes(*last));
        (u64::from(first), u64::from(last))
    } else if length > 0 {
        let at = |index: usize| u64::from(units[index]);
        (at(0) | at(length / 2) << 8, at(length - 1))
    } else {
        (0, 0)
    }
}

impl Repeated {
    #[cold]
    #[inline(never)]
    fn first() -> &'static Self {
        let repeated = lasting::keep(Self {
            places: [const {
                Place {
                    ends: Cell::new((0, 0)),
                    text: Cell::new(None),
                }
            }; PLACES],
            credit: [const { Cell::new(MOST_CREDIT) }; LONGEST + 1],
        });
        REPEATED.set(Some(repeated));
        repeated
    }

    #[inline]
    fn string(&self, units: &[u8]) -> JsString {
        let length = units.len();
        let credit = &self.credit[length];
        let left = credit.get();
        if left <= 0 {
            credit.set(if left == 0 { TRIAL } else { left + 1 });
            return JsString::from_latin1(&[units]);
        }
        let ends = ends_of(units);
        let mixed =
            (ends.0 ^ ends.1.rotate_left(29) ^ length as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let place = &self.places[(mixed >> 56) as usize % PLACES];
        if place.ends.get() == ends {
            // SAFETY: nothing else looks at the place before this returns.
            if let Some(text) = unsafe { &*place.text.as_ptr() }
                && text.len() == length
                && (length <= 16 || matches!(text.units(), Units::Latin1(own) if own == units))
            {
                credit.set((left + WORTH).min(MOST_CREDIT));
                return text.clone();
            }
        }
        credit.set(if left == 1 { -PAUSE } else { left - 1 });
        let text = JsString::from_latin1(&[units]);
        place.ends.set(ends);
        place.text.set(Some(text.clone()));
        text
    }
}

impl JsString {
    /// The string of code units that are all at most U+00FF, which data may repeat.
    #[inline]
    pub(crate) fn of_data(units: &[u8]) -> Self {
        if units.len() > LONGEST {
            return Self::from_latin1(&[units]);
        }
        REPEATED.get().unwrap_or_else(Repeated::first).string(units)
    }

    /// The same of any code units, as text has them that isn't all up to U+00FF.
    pub(crate) fn of_wide_data(units: &[u16]) -> Self {
        let mut narrow = [0; LONGEST];
        if let Some(narrow) = narrow.get_mut(..units.len()) {
            let mut all = 0;
            for (to, unit) in narrow.iter_mut().zip(units) {
                let [low, high] = unit.to_le_bytes();
                *to = low;
                all |= high;
            }
            if all == 0 {
                return Self::of_data(narrow);
            }
        }
        Self::from_utf16(units)
    }
}

#[cfg(test)]
mod tests {
    use super::{JsString, LONGEST, MOST_CREDIT, PAUSE};

    fn is_shared(text: &str) -> bool {
        let of = |text: &str| JsString::of_data(text.as_bytes());
        of(text).address() == of(text).address()
    }

    #[test]
    fn repeated_strings_share_memory() {
        for length in 0..=LONGEST {
            assert!(is_shared(&"x".repeat(length)), "{length}");
        }
        assert!(!is_shared(&"x".repeat(LONGEST + 1)));
        let wide: Vec<u16> = "shipped".encode_utf16().collect();
        let narrow = JsString::of_data(b"shipped");
        assert_eq!(JsString::of_wide_data(&wide).address(), narrow.address());
        assert_eq!(JsString::of_wide_data(&[0x173, 0x68]).len(), 2);
    }

    #[test]
    fn similar_strings_stay_apart() {
        // Each differs from the one before in one place, also where only the middle does.
        for length in 1..=LONGEST {
            for place in 0..length {
                let mut units = vec![b'a'; length];
                let before = JsString::of_data(&units);
                units[place] = b'b';
                let after = JsString::of_data(&units);
                assert_ne!(before, after, "{length} {place}");
                assert_eq!(after, JsString::from_latin1(&[&units]));
            }
        }
    }

    #[test]
    fn strings_that_are_always_new_are_not_looked_for() {
        let mut number = 10_000_000;
        let mut look = |count: i32| {
            for _ in 0..count {
                number += 1;
                let text: String = i32::to_string(&number);
                drop(JsString::of_data(text.as_bytes()));
            }
        };
        assert!(is_shared("released"));
        look(MOST_CREDIT);
        assert!(!is_shared("released"));
        // Others are of another length.
        assert!(is_shared("shipped"));
        look(PAUSE);
        assert!(is_shared("released"));
    }
}
