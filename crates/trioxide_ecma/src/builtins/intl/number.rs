//! Writes numbers in a locale, as ICU's number formatter does (ECMA-402 §16.5).

use std::ops::Range;

use super::{
    data,
    decimal::{Amount, Decimal, DigitOptions},
    plural::Plurals,
};

/// What a part of a formatted number is: `formatToParts` gives it as `type`.
pub(super) type Kind = &'static str;

pub(super) type Parts = Vec<(Kind, String)>;

/// Parts with their `source`.
pub(super) type RangeParts = Vec<(Kind, String, &'static str)>;

/// The locale's signs and separators.
#[derive(Debug)]
struct Symbols {
    decimal: &'static str,
    group: &'static str,
    percent: &'static str,
    plus: &'static str,
    minus: &'static str,
    approximately: &'static str,
    exponential: &'static str,
    infinity: &'static str,
    nan: &'static str,
    range: &'static str,
    digits: [char; 10],
}

/// A piece of what is before or after the digits.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Literal(String),
    Currency,
    Percent,
    Plus,
    Minus,
}

/// A CLDR number pattern, such as `#,##0.00 ¤`.
#[derive(Debug, Clone, Default)]
struct Pattern {
    prefix: Vec<Token>,
    suffix: Vec<Token>,
    /// What negative numbers have instead, if they don't just have a sign in front.
    negative: Option<(Vec<Token>, Vec<Token>)>,
    /// How many digits the last group and the others have, 0 without groups.
    grouping: (usize, usize),
    has_digits: bool,
    zeros: i32,
}

fn is_digit(c: char) -> bool {
    matches!(c, '#' | '0' | ',' | '.')
}

impl Pattern {
    fn parse(text: &str) -> Self {
        let (positive, negative) = split_unquoted(text);
        let (prefix, digits, suffix) = split_digits(positive);
        let whole = digits.split('.').next().unwrap_or_default();
        let mut groups = whole.rsplit(',');
        let last = groups.next().unwrap_or_default().len();
        let grouping = match (groups.next(), groups.next()) {
            (None, _) => (0, 0),
            (Some(_), None) => (last, last),
            (Some(group), Some(_)) => (last, group.len()),
        };
        let zeros = digits.bytes().filter(|b| *b == b'0').count();
        Self {
            prefix: tokens(prefix),
            suffix: tokens(suffix),
            negative: negative.map(|negative| {
                let (prefix, _, suffix) = split_digits(negative);
                (tokens(prefix), tokens(suffix))
            }),
            grouping,
            has_digits: !digits.is_empty(),
            zeros: i32::try_from(zeros).unwrap_or(0),
        }
    }
}

/// Splits a pattern at its `;`.
fn split_unquoted(text: &str) -> (&str, Option<&str>) {
    let mut is_quoted = false;
    for (index, c) in text.char_indices() {
        match c {
            '\'' => is_quoted = !is_quoted,
            ';' if !is_quoted => return (&text[..index], Some(&text[index + 1..])),
            _ => {}
        }
    }
    (text, None)
}

/// Splits a pattern into what is before its digits, them, and what is after them.
fn split_digits(text: &str) -> (&str, &str, &str) {
    let mut is_quoted = false;
    let start = text.char_indices().find_map(|(index, c)| {
        if c == '\'' {
            is_quoted = !is_quoted;
        }
        (!is_quoted && matches!(c, '#' | '0')).then_some(index)
    });
    let Some(start) = start else {
        return (text, "", "");
    };
    let end = text[start..]
        .find(|c| !is_digit(c))
        .map_or(text.len(), |length| start + length);
    (&text[..start], &text[start..end], &text[end..])
}

fn tokens(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut literal = String::new();
    let mut is_quoted = false;
    let mut characters = text.chars().peekable();
    while let Some(c) = characters.next() {
        let token = match c {
            '\'' if characters.peek() == Some(&'\'') => {
                characters.next();
                literal.push('\'');
                continue;
            }
            '\'' => {
                is_quoted = !is_quoted;
                continue;
            }
            _ if is_quoted => {
                literal.push(c);
                continue;
            }
            '¤' => Token::Currency,
            '%' => Token::Percent,
            '+' => Token::Plus,
            '-' => Token::Minus,
            _ => {
                literal.push(c);
                continue;
            }
        };
        if !literal.is_empty() {
            tokens.push(Token::Literal(std::mem::take(&mut literal)));
        }
        tokens.push(token);
    }
    if !literal.is_empty() {
        tokens.push(Token::Literal(literal));
    }
    tokens
}

/// Texts by plural category, `other` last.
pub(super) type Plural = Vec<(&'static str, String)>;

pub(super) fn plural<'p>(texts: &'p Plural, category: &str) -> &'p str {
    texts
        .iter()
        .find(|(own, _)| *own == category)
        .or(texts.last())
        .map_or("", |(_, text)| text)
}

/// The patterns of a value of `cldr.mjs`'s `plurals`.
pub(super) fn plural_fields(fields: impl Iterator<Item = &'static str>) -> Plural {
    fields
        .filter_map(|field| field.split_once(':'))
        .map(|(category, text)| (category, text.to_string()))
        .collect()
}

/// The numbers of one magnitude in compact notation.
#[derive(Debug)]
struct CompactStep {
    magnitude: i32,
    /// How many digits to leave out.
    shift: i32,
    /// By category, or for exactly `0` or `1`. None if these numbers are written in full.
    patterns: Vec<(&'static str, Pattern)>,
}

/// What a number is a quantity of.
#[derive(Debug, Clone)]
pub(super) enum Style {
    Decimal,
    Percent,
    Currency {
        code: String,
        /// `symbol`, `narrowSymbol`, `code` or `name`.
        display: &'static str,
        is_accounting: bool,
    },
    Unit {
        name: String,
        /// `short`, `narrow` or `long`.
        display: &'static str,
    },
}

/// Everything that decides how a number is written.
#[derive(Debug, Clone)]
pub(super) struct Settings {
    pub style: Style,
    pub digits: DigitOptions,
    /// `None` for no separators.
    pub grouping: Option<&'static str>,
    pub notation: &'static str,
    pub compact_display: &'static str,
    pub sign_display: &'static str,
}

/// A locale's way of writing numbers.
#[derive(Debug)]
pub(super) struct Formatter {
    pub settings: Settings,
    symbols: Symbols,
    pattern: Pattern,
    /// How many digits the first group needs at least.
    least_group: usize,
    compact: Vec<CompactStep>,
    currency: String,
    /// Texts around the number for units and named currencies.
    outer: Option<(Kind, Plural)>,
    pub plurals: Plurals,
    percent_kind: Kind,
    scale: i32,
}

/// A number's pieces, from the inside out.
#[derive(Debug, Clone)]
struct Pieces {
    amount: Amount,
    number: Parts,
    exponent: Parts,
    prefix: Parts,
    suffix: Parts,
    category: &'static str,
}

/// The text that a character of a sign stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sign {
    None,
    Plus,
    Minus,
}

/// Whether a currency needs a space between this character and a digit.
fn needs_space(c: char) -> bool {
    let is_symbol = matches!(
        c,
        '$' | '+' | '<'..='>' | '^' | '`' | '|' | '~' | '¢'..='©' | '¬' | '®'..='±' | '´' | '¸'
            | '×' | '÷' | '֏' | '؋' | '৲' | '৳' | '৻' | '૱' | '௹' | '฿' | '៛'
            | '\u{20a0}'..='\u{20cf}' | '\u{a838}' | '\u{fdfc}' | '\u{fe69}' | '\u{ff04}'
            | '\u{ffe0}'..='\u{ffe6}'
    ) && c != '§';
    !is_symbol && !c.is_whitespace()
}

/// ICU's `PatternProps::isWhiteSpace`, which no-break spaces aren't.
fn is_pattern_space(c: char) -> bool {
    matches!(
        c,
        '\t'..='\r' | ' ' | '\u{85}' | '\u{200e}' | '\u{200f}' | '\u{2028}' | '\u{2029}'
    )
}

fn is_han(c: char) -> bool {
    c == '〇' || ('\u{4e00}'..='\u{9fff}').contains(&c)
}

/// Puts a space between a currency that ends in a letter and the digits.
fn keep_apart(prefix: &mut Parts, number: &Parts, suffix: &mut Parts) {
    let is_digit = |part: Option<&(Kind, String)>| {
        // ICU doesn't take Han digits for ones.
        part.is_some_and(|(kind, text)| {
            matches!(*kind, "integer" | "fraction") && !text.starts_with(is_han)
        })
    };
    let space = ("literal", "\u{a0}".to_string());
    if is_digit(number.first())
        && let Some(("currency", text)) = prefix.last()
        && text.chars().next_back().is_some_and(needs_space)
    {
        prefix.push(space.clone());
    }
    if is_digit(number.last())
        && let Some(("currency", text)) = suffix.first()
        && text.chars().next().is_some_and(needs_space)
    {
        suffix.insert(0, space);
    }
}

fn text_length(parts: &Parts) -> usize {
    parts.iter().map(|(_, text)| text.chars().count()).sum()
}

impl Formatter {
    pub fn new(
        locale: &icu_locale::Locale,
        system: &str,
        settings: Settings,
        is_range: bool,
    ) -> Self {
        let tag = icu_locale::Locale::from(locale.id.clone()).to_string();
        let find = |key: &str| data::system_value(&tag, key, system).unwrap_or_default();
        let is_compact = settings.notation == "compact";
        let mut symbols: Vec<&'static str> = find("symbols").split(data::FIELD).collect();
        symbols.resize(12, "");
        let currency = match &settings.style {
            Style::Currency { code, display, .. } => currency_symbol(&tag, code, display),
            _ => String::new(),
        };
        let is_named = matches!(
            settings.style,
            Style::Currency {
                display: "name",
                ..
            }
        );
        // Some currencies have a format of their own in some locales. As in ICU, that of the
        // region's currency is for all others.
        let own_format: Vec<&'static str> = match &settings.style {
            Style::Currency { code, .. } => data::find(&tag, &format!("!{code}"))
                .or_else(|| {
                    let region = locale.id.region?.to_string();
                    let usual = data::fields("und", "currencies")
                        .find_map(|field| field.strip_prefix(&*region)?.strip_prefix(':'))?;
                    data::find(&tag, &format!("!{usual}"))
                })
                .map(|format| format.split(data::FIELD).collect())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        if let [_, decimal, group] = own_format[..] {
            symbols[9] = decimal;
            symbols[10] = group;
        }
        let pattern = match &settings.style {
            _ if !own_format.is_empty() => own_format[0],
            Style::Currency { is_accounting, .. } if !is_named => {
                // CLDR has other patterns for currencies that end in a letter.
                find(if *is_accounting {
                    "accounting"
                } else {
                    "standard"
                })
            }
            Style::Percent if !is_compact => find("percent"),
            Style::Unit { name, display } if is_percent(name, display, is_range) && !is_compact => {
                find("percent")
            }
            _ => find("decimal"),
        };
        let outer = match &settings.style {
            Style::Currency { code, .. } if is_named => {
                Some(("currency", currency_names(&tag, system, code)))
            }
            Style::Percent if is_compact => Some(("unit", unit_patterns(&tag, "percent", "short"))),
            Style::Unit { name, display } if !is_percent(name, display, is_range) || is_compact => {
                Some(("unit", unit_patterns(&tag, name, display)))
            }
            _ => None,
        };
        let compact = if is_compact {
            let key = match &settings.style {
                Style::Currency { .. } if !is_named => "compact-currency",
                _ if settings.compact_display == "long" => "compact-long",
                _ => "compact-short",
            };
            compact_steps(find(key))
        } else {
            Vec::new()
        };
        let is_currency = matches!(settings.style, Style::Currency { .. });
        let either = |own: &'static str, usual: &'static str| {
            if is_currency && !own.is_empty() {
                own
            } else {
                usual
            }
        };
        let range = find("range");
        Self {
            symbols: Symbols {
                decimal: either(symbols[9], symbols[0]),
                group: either(symbols[10], symbols[1]),
                percent: symbols[2],
                plus: symbols[3],
                minus: symbols[4],
                approximately: symbols[5],
                exponential: symbols[6],
                infinity: symbols[7],
                nan: symbols[8],
                range: range
                    .strip_prefix("{0}")
                    .and_then(|range| range.strip_suffix("{1}"))
                    .unwrap_or("–"),
                digits: data::digits(system)
                    .unwrap_or(['0', '1', '2', '3', '4', '5', '6', '7', '8', '9']),
            },
            pattern: Pattern::parse(pattern),
            least_group: data::find(&tag, "group")
                .and_then(|n| n.parse().ok())
                .unwrap_or(1),
            compact,
            currency,
            outer,
            plurals: Plurals::new(locale, false),
            percent_kind: if matches!(settings.style, Style::Unit { .. }) {
                "unit"
            } else {
                "percentSign"
            },
            scale: if matches!(settings.style, Style::Percent) {
                2
            } else {
                0
            },
            settings,
        }
    }

    /// Localised digits.
    fn digits(&self, digits: &[u8]) -> String {
        digits
            .iter()
            .map(|digit| self.symbols.digits[usize::from(*digit)])
            .collect()
    }

    /// The digits before the point, in groups.
    fn whole(&self, digits: &[u8], parts: &mut Parts) {
        let (mut primary, mut secondary) = self.pattern.grouping;
        let least = match self.settings.grouping {
            None => usize::MAX,
            Some("always") => {
                if primary == 0 {
                    (primary, secondary) = (3, 3);
                }
                1
            }
            Some("min2") => self.least_group.max(2),
            Some(_) => self.least_group,
        };
        if primary == 0 || least == usize::MAX || digits.len() < primary + least {
            parts.push(("integer", self.digits(digits)));
            return;
        }
        let end = digits.len() - primary;
        let mut start = 0;
        let mut length = end % secondary;
        if length == 0 {
            length = secondary;
        }
        while start < end {
            parts.push(("integer", self.digits(&digits[start..start + length])));
            parts.push(("group", self.symbols.group.into()));
            start += length;
            length = secondary;
        }
        parts.push(("integer", self.digits(&digits[end..])));
    }

    /// The step of compact notation for numbers of a magnitude.
    fn step(&self, magnitude: i32) -> Option<&CompactStep> {
        self.compact
            .iter()
            .rev()
            .find(|step| step.magnitude <= magnitude)
    }

    /// By how much to scale a number of a magnitude, in compact or scientific notation.
    fn shift(&self, magnitude: i32) -> i32 {
        match self.settings.notation {
            "compact" => self.step(magnitude).map_or(0, |step| step.shift),
            "scientific" => magnitude,
            "engineering" => magnitude - magnitude.rem_euclid(3),
            _ => 0,
        }
    }

    /// Rounds a number. Gives it, how many fraction digits it has at least, and its exponent.
    fn round(&self, number: &Decimal) -> (Decimal, i32, i32) {
        let magnitude = number.magnitude() + if number.is_zero() { 0 } else { self.scale };
        let mut shift = if number.is_zero() {
            0
        } else {
            self.shift(magnitude)
        };
        let round = |shift: i32| {
            let mut own = number.clone();
            own.scale(self.scale - shift);
            let least = self.settings.digits.round(&mut own);
            (own, least)
        };
        let (mut own, mut least) = round(shift);
        // 999.9 thousand becomes 1 million.
        if !own.is_zero() && own.magnitude() + shift != magnitude {
            let next = self.shift(magnitude + 1);
            if next != shift {
                shift = next;
                (own, least) = round(shift);
            }
        }
        (own, least, shift)
    }

    /// The category of a rounded number.
    fn plural_category(
        &self,
        own: &Decimal,
        (whole, fraction): (&[u8], &[u8]),
        shift: i32,
    ) -> &'static str {
        if shift < 0 {
            // The rules are for the number in full.
            let mut own = own.clone();
            own.scale(shift);
            self.plurals.select(&own.whole(), &own.fraction(), 0)
        } else {
            self.plurals.select(whole, fraction, shift)
        }
    }

    /// `ResolvePlural`: the category that a number has as it is written.
    pub fn category(&self, amount: &Amount) -> &'static str {
        let Amount::Finite(number) = amount else {
            return "other";
        };
        let (own, least, shift) = self.round(number);
        let (whole, fraction) = self.settings.digits.digits(&own, least);
        self.plural_category(&own, (&whole, &fraction), shift)
    }

    /// With other rules for categories than those of cardinal numbers.
    pub fn with_plurals(self, plurals: Plurals) -> Self {
        Self { plurals, ..self }
    }

    fn sign(&self, amount: &Amount) -> Sign {
        let (is_negative, is_zero) = match amount {
            Amount::NaN => (false, true),
            Amount::Infinite { is_negative } => (*is_negative, false),
            Amount::Finite(number) => (number.is_negative, number.is_zero()),
        };
        match self.settings.sign_display {
            "never" => Sign::None,
            "exceptZero" | "negative" if is_zero => Sign::None,
            _ if is_negative => Sign::Minus,
            "always" | "exceptZero" => Sign::Plus,
            _ => Sign::None,
        }
    }

    fn pieces(&self, amount: &Amount, is_approximate: bool) -> Pieces {
        let mut number = Parts::new();
        let mut exponent = Parts::new();
        let mut category = "other";
        let mut pattern = &self.pattern;
        let mut literal = "literal";
        let mut rounded = amount.clone();
        match amount {
            Amount::NaN => number.push(("nan", self.symbols.nan.into())),
            Amount::Infinite { .. } => number.push(("infinity", self.symbols.infinity.into())),
            Amount::Finite(own) => {
                let (own, least, shift) = self.round(own);
                let digits = &self.settings.digits;
                let (whole, fraction) = digits.digits(&own, least);
                self.whole(&whole, &mut number);
                if !fraction.is_empty() {
                    number.push(("decimal", self.symbols.decimal.into()));
                    number.push(("fraction", self.digits(&fraction)));
                }
                let is_compact = self.settings.notation == "compact";
                category = self.plural_category(&own, (&whole, &fraction), shift);
                if is_compact {
                    let category = self.plurals.select(&whole, &fraction, 0);
                    let step = self
                        .step(own.magnitude() + shift)
                        .filter(|_| !own.is_zero());
                    if let Some(step) = step.filter(|step| !step.patterns.is_empty()) {
                        let exact = match &*own.digits {
                            [1] if own.exponent == 0 => "1",
                            _ => category,
                        };
                        let found = step.patterns.iter().find(|(key, _)| *key == exact);
                        let found = found
                            .or_else(|| step.patterns.iter().find(|(key, _)| *key == category))
                            .or(step.patterns.last());
                        if let Some((_, own)) = found {
                            pattern = own;
                            literal = "compact";
                        }
                        if !pattern.has_digits {
                            number.clear();
                        }
                    }
                } else if self.settings.notation != "standard" {
                    let separator = self.symbols.exponential;
                    exponent.push(("exponentSeparator", separator.into()));
                    if shift < 0 {
                        exponent.push(("exponentMinusSign", self.symbols.minus.into()));
                    }
                    let digits = Decimal::parse(&shift.unsigned_abs().to_string()).whole();
                    let digits = if digits.is_empty() { vec![0] } else { digits };
                    exponent.push(("exponentInteger", self.digits(&digits)));
                }
                let mut own = own;
                own.scale(shift);
                rounded = Amount::Finite(own);
            }
        }
        let sign = self.sign(&rounded);
        let (prefix, suffix) = self.affixes(pattern, sign, is_approximate, literal);
        Pieces {
            amount: rounded,
            number,
            exponent,
            prefix,
            suffix,
            category,
        }
    }

    /// What goes before and after the digits.
    fn affixes(
        &self,
        pattern: &Pattern,
        sign: Sign,
        is_approximate: bool,
        literal: Kind,
    ) -> (Parts, Parts) {
        let has_plus =
            pattern.prefix.contains(&Token::Plus) || pattern.suffix.contains(&Token::Plus);
        let replaces_minus = sign == Sign::Plus && !has_plus;
        let needs_sign = sign == Sign::Minus || replaces_minus || is_approximate;
        let negative = pattern.negative.as_ref().filter(|(before, after)| {
            let has_minus = before.contains(&Token::Minus) || after.contains(&Token::Minus);
            sign == Sign::Minus || (has_minus && needs_sign)
        });
        let mut signs = Parts::new();
        if is_approximate {
            signs.push(("approximatelySign", self.symbols.approximately.into()));
        }
        if replaces_minus {
            signs.push(("plusSign", self.symbols.plus.into()));
        } else if sign == Sign::Minus {
            signs.push(("minusSign", self.symbols.minus.into()));
        }
        let write = |tokens: &[Token], parts: &mut Parts| {
            for token in tokens {
                match token {
                    Token::Literal(text) => parts.push((literal, text.clone())),
                    Token::Currency => parts.push(("currency", self.currency.clone())),
                    Token::Percent => parts.push((self.percent_kind, self.symbols.percent.into())),
                    Token::Plus => parts.push(("plusSign", self.symbols.plus.into())),
                    Token::Minus if signs.is_empty() => {
                        parts.push(("minusSign", self.symbols.minus.into()));
                    }
                    Token::Minus => parts.extend(signs.iter().cloned()),
                }
            }
        };
        let mut prefix = Parts::new();
        let mut suffix = Parts::new();
        if let Some((before, after)) = negative {
            write(before, &mut prefix);
            write(after, &mut suffix);
        } else {
            if needs_sign {
                prefix.extend(signs.iter().cloned());
            }
            write(&pattern.prefix, &mut prefix);
            write(&pattern.suffix, &mut suffix);
        }
        (prefix, suffix)
    }

    /// The unit or named currency around a number of a category. `None` in the middle if there
    /// is nothing in place of the number.
    fn outer(&self, category: &str) -> Option<(Parts, Parts, bool)> {
        let (kind, patterns) = self.outer.as_ref()?;
        let pattern = plural(patterns, category);
        Some(match pattern.split_once("{0}") {
            Some((before, after)) => (
                vec![(*kind, before.into())],
                vec![(*kind, after.into())],
                true,
            ),
            None => (vec![(*kind, pattern.into())], Parts::new(), false),
        })
    }

    pub fn format(&self, amount: &Amount) -> Parts {
        tidy(self.whole_number(self.pieces(amount, false)))
    }

    /// A number's parts and its plural category.
    pub fn format_with_category(&self, amount: &Amount) -> (Parts, &'static str) {
        let pieces = self.pieces(amount, false);
        let category = pieces.category;
        (tidy(self.whole_number(pieces)), category)
    }

    fn whole_number(&self, mut pieces: Pieces) -> Parts {
        keep_apart(&mut pieces.prefix, &pieces.number, &mut pieces.suffix);
        let mut inner = pieces.prefix;
        inner.extend(pieces.number);
        inner.extend(pieces.exponent);
        inner.extend(pieces.suffix);
        match self.outer(pieces.category) {
            None => inner,
            Some((mut parts, after, has_number)) => {
                if has_number {
                    parts.extend(inner);
                }
                parts.extend(after);
                parts
            }
        }
    }

    /// `PartitionNumberRangePattern`: each part with its `source`.
    pub fn format_range(&self, start: &Amount, end: &Amount) -> RangeParts {
        let mut first = self.pieces(start, false);
        let mut second = self.pieces(end, false);
        let is_zero = |amount: &Amount| matches!(amount, Amount::Finite(own) if own.is_zero());
        let are_zero = is_zero(start) && is_zero(end) && first.prefix == second.prefix;
        if first.amount == second.amount || are_zero {
            let parts = tidy(self.whole_number(self.pieces(start, true)));
            return parts
                .into_iter()
                .map(|(kind, text)| (kind, text, "shared"))
                .collect();
        }
        // As ICU does, what is the same around both is written once if it's long enough.
        let category = self.plurals.range(first.category, second.category);
        let outer = self.outer(category);
        let is_middle_shared = first.prefix == second.prefix
            && first.suffix == second.suffix
            && text_length(&first.prefix) + text_length(&first.suffix) > 1;
        let is_spaced = !first.exponent.is_empty()
            || (!is_middle_shared && text_length(&first.prefix) + text_length(&first.suffix) > 0);
        // ICU finds where the numbers are before it puts a space after a currency before both,
        // and then is off by one.
        let mut shift = 0;
        if is_middle_shared {
            let length = first.prefix.len();
            keep_apart(&mut first.prefix, &first.number, &mut Parts::new());
            shift = first.prefix.len() - length;
            keep_apart(&mut Parts::new(), &second.number, &mut second.suffix);
        } else {
            keep_apart(&mut first.prefix, &first.number, &mut first.suffix);
            keep_apart(&mut second.prefix, &second.number, &mut second.suffix);
        }
        let mut separator = self.symbols.range.to_string();
        if is_spaced {
            if !separator.starts_with(is_pattern_space) {
                separator.insert(0, ' ');
            }
            if !separator.ends_with(is_pattern_space) {
                separator.push(' ');
            }
        }

        let (mut parts, after) = outer.map_or_else(Default::default, |(a, b, _)| (a, b));
        let mut rest = Parts::new();
        if is_middle_shared {
            parts.append(&mut first.prefix);
            first.suffix.clear();
            second.prefix.clear();
            rest.append(&mut second.suffix);
        }
        rest.extend(after);
        let mut add = |own: &[Parts]| {
            let start = units(&parts);
            parts.extend(own.iter().flatten().cloned());
            start - shift..units(&parts) - shift
        };
        let start = add(&[first.prefix, first.number, first.exponent, first.suffix]);
        add(&[vec![("literal", separator)]]);
        let end = add(&[second.prefix, second.number, second.exponent, second.suffix]);
        parts.extend(rest);

        let mut position = 0;
        tidy(parts)
            .into_iter()
            .map(|(kind, text)| {
                let from = position;
                position += text.encode_utf16().count();
                let is_in = |range: &Range<usize>| range.start <= from && position <= range.end;
                let source = if is_in(&start) {
                    "startRange"
                } else if is_in(&end) {
                    "endRange"
                } else {
                    "shared"
                };
                (kind, text, source)
            })
            .collect()
    }
}

/// How long a text is in UTF-16.
fn units(parts: &Parts) -> usize {
    parts
        .iter()
        .map(|(_, text)| text.encode_utf16().count())
        .sum()
}

/// As ICU does, takes the spaces at the ends out of the parts, and joins literals.
fn tidy(parts: Parts) -> Parts {
    fn push(out: &mut Parts, kind: Kind, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some((last, own)) = out.last_mut()
            && *last == kind
            && !matches!(kind, "integer" | "group")
        {
            own.push_str(text);
        } else {
            out.push((kind, text.into()));
        }
    }
    let is_blank = |c: char| c.is_whitespace() || matches!(c, '\u{200e}' | '\u{200f}' | '\u{61c}');
    let mut joined = Parts::new();
    for (kind, text) in parts {
        push(&mut joined, kind, &text);
    }
    let mut out = Parts::new();
    for (kind, text) in joined {
        if matches!(kind, "group" | "literal") {
            push(&mut out, kind, &text);
            continue;
        }
        let trimmed = text.trim_start_matches(is_blank);
        push(&mut out, "literal", &text[..text.len() - trimmed.len()]);
        let own = trimmed.trim_end_matches(is_blank);
        push(&mut out, kind, own);
        push(&mut out, "literal", &trimmed[own.len()..]);
    }
    out
}

/// Whether ICU writes a unit as it does percentages. It leaves out what they are per.
fn is_percent(unit: &str, display: &str, is_range: bool) -> bool {
    display != "long" && (unit == "percent" || (!is_range && unit.starts_with("percent-per-")))
}

fn compact_steps(value: &'static str) -> Vec<CompactStep> {
    let mut steps: Vec<CompactStep> = Vec::new();
    for field in value.split(data::FIELD) {
        let mut parts = field.splitn(3, ':');
        let (Some(magnitude), Some(category), Some(text)) =
            (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let magnitude = magnitude.parse().unwrap_or(0);
        if steps.last().is_none_or(|step| step.magnitude != magnitude) {
            steps.push(CompactStep {
                magnitude,
                shift: 0,
                patterns: Vec::new(),
            });
        }
        let Some(step) = steps.last_mut() else {
            continue;
        };
        // `0` alone means that these numbers are written in full.
        if text == "0" {
            continue;
        }
        let pattern = Pattern::parse(text);
        if pattern.zeros > 0 {
            step.shift = magnitude - pattern.zeros + 1;
        }
        step.patterns.push((category, pattern));
    }
    steps
}

/// How a currency is written next to a number.
fn currency_symbol(tag: &str, code: &str, display: &str) -> String {
    let mut fields = data::fields(tag, &format!("${code}"));
    let symbol = fields.next().filter(|symbol| !symbol.is_empty());
    let narrow = fields.next().filter(|symbol| !symbol.is_empty());
    match display {
        // Some formats have the symbol next to the name.
        "symbol" | "name" => symbol,
        "narrowSymbol" => narrow.or(symbol),
        _ => None,
    }
    .unwrap_or(code)
    .into()
}

/// The patterns of a named currency: `{0} US dollars`.
fn currency_names(tag: &str, system: &str, code: &str) -> Plural {
    let patterns = data::system_value(tag, "named", system)
        .filter(|patterns| !patterns.is_empty())
        .unwrap_or("other:{0} {1}");
    let patterns = plural_fields(patterns.split(data::FIELD));
    let mut names = plural_fields(data::fields(tag, &format!("${code}")).skip(3));
    if names.is_empty() {
        names.push(("other", code.into()));
    }
    ["zero", "one", "two", "few", "many", "other"]
        .into_iter()
        .map(|category| {
            let name = plural(&names, category);
            (category, plural(&patterns, category).replace("{1}", name))
        })
        .collect()
}

/// The patterns of a unit: `{0} kilometers per hour`.
fn unit_patterns(tag: &str, name: &str, display: &str) -> Plural {
    let find = |name: &str| plural_fields(data::fields(tag, &format!("{display} {name}")));
    let mut own = find(name);
    if !own.is_empty() {
        own.retain(|(category, _)| *category != "per");
        return own;
    }
    let Some((numerator, denominator)) = name.split_once("-per-") else {
        return vec![("other", format!("{{0}} {name}"))];
    };
    let mut denominator = find(denominator);
    let per = denominator.pop_if(|(key, _)| *key == "per").map_or_else(
        || {
            let pattern = data::find(tag, &format!("{display} per")).unwrap_or("{0}/{1}");
            let one = plural(&denominator, "one").replace("{0}", "");
            pattern.replace("{1}", one.trim())
        },
        |(_, pattern)| pattern,
    );
    find(numerator)
        .into_iter()
        .filter(|(category, _)| *category != "per")
        .map(|(category, pattern)| (category, per.replace("{0}", &pattern)))
        .collect()
}
