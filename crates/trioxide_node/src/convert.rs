//! JavaScript's conversions between strings and numbers.

use std::fmt::Write as _;

/// `Number::toString(x)`.
pub fn number_to_string(x: f64) -> String {
    ryu_js::Buffer::new().format(x).to_string()
}

/// `ToBoolean` of a number.
pub fn truthy_number(x: f64) -> bool {
    x != 0.0 && !x.is_nan()
}

/// `s.length`: UTF-16 code units.
#[expect(
    clippy::cast_precision_loss,
    reason = "strings are far shorter than 2^53"
)]
pub fn string_length(s: &str) -> f64 {
    s.encode_utf16().count() as f64
}

/// A number as `console.log` prints it: `-0` keeps its sign.
pub fn inspect_number(x: f64) -> String {
    if x == 0.0 && x.is_sign_negative() {
        "-0".into()
    } else {
        number_to_string(x)
    }
}

/// `JSON.stringify(x)` of a number.
pub fn json_number(x: f64) -> String {
    if x.is_finite() {
        number_to_string(x)
    } else {
        "null".into()
    }
}

/// `JSON.stringify(s)` of a string.
pub fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// JavaScript's `WhiteSpace` and `LineTerminator`: `White_Space` without U+0085, plus the BOM.
pub fn is_js_whitespace(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}

/// `Number(s)`.
pub fn number_from_string(s: &str) -> f64 {
    let s = s.trim_matches(is_js_whitespace);
    if s.is_empty() {
        return 0.0;
    }
    if let Some((prefix, digits)) = s.split_at_checked(2) {
        let bits = match prefix {
            "0x" | "0X" => 4,
            "0o" | "0O" => 3,
            "0b" | "0B" => 1,
            _ => 0,
        };
        if bits != 0 {
            return parse_radix(digits, bits);
        }
    }
    let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
    // Rust also accepts `inf`, `infinity` and `nan`, which JS doesn't.
    let numeric = unsigned == "Infinity"
        || (unsigned.starts_with(|c: char| c.is_ascii_digit() || c == '.')
            && unsigned
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-')));
    if numeric {
        s.parse().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    }
}

/// Digits in base `2^bits`, correctly rounded however many there are.
#[expect(
    clippy::cast_precision_loss,
    reason = "u128 to f64 rounds to nearest, ties to even, as JS does"
)]
fn parse_radix(digits: &str, bits: u32) -> f64 {
    if digits.is_empty() {
        return f64::NAN;
    }
    let mut value = 0_u128;
    let mut dropped = 0_i32;
    for c in digits.chars() {
        let Some(digit) = c.to_digit(1 << bits) else {
            return f64::NAN;
        };
        if value >> 120 == 0 {
            value = value << bits | u128::from(digit);
        } else {
            // Below the rounding position only "is anything set" matters.
            value |= u128::from(digit != 0);
            dropped = dropped.saturating_add(bits.cast_signed());
        }
    }
    value as f64 * 2_f64.powi(dropped)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Expected values printed by Node.
    #[test]
    fn number_from_string_follows_js() {
        for (input, expected) in [
            ("", 0.0),
            (" \u{feff}\n12 ", 12.0),
            ("1.", 1.0),
            (".5", 0.5),
            ("-1e3", -1000.0),
            ("+Infinity", f64::INFINITY),
            ("0x1F", 31.0),
            ("0b101", 5.0),
            ("0x20000000000001", 9_007_199_254_740_992.0),
            (
                "0x1000000000000080000000000000000001",
                5_444_517_870_735_016_624_339_813_333_537_466_089_472.0,
            ),
        ] {
            assert_eq!(
                number_from_string(input).to_bits(),
                expected.to_bits(),
                "{input:?}"
            );
        }
        for input in [
            "inf", "nan", "infinity", "1_0", "12px", "-0x1", "0x", "e5", ".", "1 2", "\u{85}1",
            "+-1",
        ] {
            assert!(number_from_string(input).is_nan(), "{input:?}");
        }
    }
}
