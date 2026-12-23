//! `RegExp` (ECMA-262 §22.2). The `regress` crate compiles and runs the patterns.

use std::{cell::RefCell, fmt, rc::Rc};

use regress::{Match, Regex};

use crate::{
    Attributes, Call, Completion, JsString, Object, PropertyKey, StringBuilder, Symbol, Value,
    builtins::{
        Slots,
        iterator::{self, Brand},
        string::{Substitution, get_substitution},
    },
    create_array_from_list, error,
    function::{self, get_prototype_from_constructor},
    get_v, is_regexp, key,
    operations::{set, species_constructor, to_length},
    realm::{Intrinsics, intrinsics},
    same_value, to_boolean, to_integer_or_infinity, to_object, to_string, to_uint32,
};

/// `[[OriginalSource]]`, `[[OriginalFlags]]` and `[[RegExpMatcher]]`.
pub struct RegExp {
    pub(crate) source: JsString,
    pub(crate) flags: JsString,
    regex: Regex,
    is_ascii_safe: bool,
}

impl fmt::Debug for RegExp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "/{}/{}", self.source, self.flags)
    }
}

/// Each flag with its property.
const FLAGS: [(char, &str); 8] = [
    ('d', "hasIndices"),
    ('g', "global"),
    ('i', "ignoreCase"),
    ('m', "multiline"),
    ('s', "dotAll"),
    ('u', "unicode"),
    ('v', "unicodeSets"),
    ('y', "sticky"),
];

impl RegExp {
    /// The part of `RegExpInitialize` that only depends on the pattern.
    pub(crate) fn compile(source: &JsString, flags: &JsString) -> Completion<Rc<Self>> {
        let text = flags.to_string();
        let is_valid = text.chars().enumerate().all(|(index, flag)| {
            FLAGS.iter().any(|(known, _)| *known == flag)
                && !text.chars().take(index).any(|other| other == flag)
        }) && !(text.contains('u') && text.contains('v'));
        if !is_valid {
            return Err(error::syntax_error(&format!(
                "Invalid flags supplied to RegExp constructor '{text}'"
            )));
        }
        let is_unicode = text.contains(['u', 'v']);
        let points: Vec<u32> = if is_unicode {
            let mut index = 0;
            std::iter::from_fn(|| {
                let (point, width) = source.code_point_at(index)?;
                index += width;
                Some(point)
            })
            .collect()
        } else {
            source.to_units().into_iter().map(u32::from).collect()
        };
        let regex = Regex::from_unicode(points.into_iter(), text.as_str()).map_err(|problem| {
            error::syntax_error(&format!(
                "Invalid regular expression: /{source}/{text}: {}",
                problem.text
            ))
        })?;
        Ok(Rc::new(Self {
            source: source.clone(),
            flags: flags.clone(),
            // Under these flags some characters outside ASCII match ones in it.
            is_ascii_safe: !(is_unicode && text.contains('i')),
            regex,
        }))
    }

    fn has(&self, flag: char) -> bool {
        self.flags
            .as_ascii()
            .is_some_and(|flags| flags.contains(flag))
    }

    fn is_unicode(&self) -> bool {
        self.has('u') || self.has('v')
    }

    /// Runs the matcher at `start` and, unless the expression is sticky, after it.
    fn find(&self, text: &JsString, start: usize) -> Option<Match> {
        let found = with_input(text, |input| match input {
            Input::Ascii(text) if self.is_ascii_safe => {
                self.regex.find_from_ascii(text, start).next()
            }
            Input::Ascii(text) => {
                let units: Vec<u16> = text.bytes().map(u16::from).collect();
                self.regex.find_from_utf16(&units, start).next()
            }
            Input::Units(units) if self.is_unicode() => {
                self.regex.find_from_utf16(units, start).next()
            }
            Input::Units(units) => self.regex.find_from_ucs2(units, start).next(),
        })?;
        (!self.has('y') || found.start() == start).then_some(found)
    }
}

/// A string as `regress` reads it.
#[derive(Debug)]
enum Input {
    Ascii(Box<str>),
    Units(Vec<u16>),
}

thread_local! {
    /// The string matched last: loops match the same one again and again.
    static INPUT: RefCell<Option<(JsString, Rc<Input>)>> = const { RefCell::new(None) };
}

fn with_input<T>(text: &JsString, action: impl FnOnce(&Input) -> T) -> T {
    let known = INPUT.with_borrow(|input| match input {
        Some((of, input)) if of.is_same(text) => Some(input.clone()),
        _ => None,
    });
    let input = known.unwrap_or_else(|| {
        let input = Rc::new(match text.as_ascii() {
            Some(text) => Input::Ascii(text.into()),
            None => Input::Units(text.to_units()),
        });
        INPUT.set(Some((text.clone(), input.clone())));
        input
    });
    action(&input)
}

fn slots(value: &Value) -> Option<Rc<RegExp>> {
    match value {
        Value::Object(object) if let Slots::RegExp(regexp) = object.slots() => {
            Some(regexp.borrow().clone())
        }
        _ => None,
    }
}

/// `RegExpAlloc` and `RegExpInitialize`.
fn allocate(prototype: Object, regexp: Rc<RegExp>) -> Object {
    let object = Object::with_slots(Some(prototype), Slots::RegExp(RefCell::new(regexp)));
    object.define(
        key!("lastIndex"),
        0.0.into(),
        Attributes {
            writable: true,
            enumerable: false,
            configurable: false,
        },
    );
    object
}

/// Evaluates a regular expression literal: each time to a new object.
pub fn regexp_create(regexp: &Rc<RegExp>) -> Value {
    allocate(intrinsics().regexp_prototype.clone(), regexp.clone()).into()
}

/// Compiles the pattern of a literal. The compiler has checked its syntax.
pub fn regexp_literal(source: &str, flags: &str) -> Completion<Rc<RegExp>> {
    RegExp::compile(&source.into(), &flags.into())
}

/// A regular expression literal, whose pattern is compiled once.
#[macro_export]
macro_rules! regexp {
    ($source:literal, $flags:literal) => {{
        ::std::thread_local!(
            static PATTERN: $crate::Completion<::std::rc::Rc<$crate::RegExp>> =
                $crate::regexp_literal($source, $flags)
        );
        PATTERN.with(|pattern| match pattern {
            Ok(pattern) => Ok($crate::regexp_create(pattern)),
            Err(error) => Err(error.clone()),
        })
    }};
}

fn construct(call: &Call<'_>) -> Completion {
    let (pattern, flags) = (call.argument(0), call.argument(1));
    let is_pattern_regexp = is_regexp(&pattern)?;
    let new_target = if let Some(new_target) = call.new_target {
        new_target.clone()
    } else {
        let own = intrinsics().regexp();
        if is_pattern_regexp && flags.is_undefined() {
            let constructor = get_v(&pattern, &key!("constructor"))?;
            if same_value(&constructor, &(&own).into()) {
                return Ok(pattern);
            }
        }
        own
    };
    let (source, flags) = if let Some(regexp) = slots(&pattern) {
        let flags = if flags.is_undefined() {
            regexp.flags.clone()
        } else {
            to_string(&flags)?
        };
        (regexp.source.clone(), flags)
    } else {
        let (source, flags) = if is_pattern_regexp {
            let source = get_v(&pattern, &key!("source"))?;
            let flags = if flags.is_undefined() {
                get_v(&pattern, &key!("flags"))?
            } else {
                flags
            };
            (source, flags)
        } else {
            (pattern, flags)
        };
        let text = |value: &Value| {
            if value.is_undefined() {
                Ok(JsString::empty())
            } else {
                to_string(value)
            }
        };
        (text(&source)?, text(&flags)?)
    };
    let prototype = get_prototype_from_constructor(&new_target, &intrinsics().regexp_prototype)?;
    Ok(allocate(prototype, RegExp::compile(&source, &flags)?).into())
}

/// `EscapeRegExpPattern`.
fn escape_pattern(source: &JsString) -> JsString {
    if source.is_empty() {
        return "(?:)".into();
    }
    let mut out = StringBuilder::default();
    let mut in_class = false;
    let mut is_escaped = false;
    for unit in source.to_units() {
        let character = u8::try_from(unit).unwrap_or(0);
        match character {
            b'\n' => out.push_str(if is_escaped { "n" } else { "\\n" }),
            b'\r' => out.push_str(if is_escaped { "r" } else { "\\r" }),
            b'/' if !in_class && !is_escaped => out.push_str("\\/"),
            _ if unit == 0x2028 => out.push_str(if is_escaped { "u2028" } else { "\\u2028" }),
            _ if unit == 0x2029 => out.push_str(if is_escaped { "u2029" } else { "\\u2029" }),
            _ => out.push_unit(unit),
        }
        if is_escaped {
            is_escaped = false;
        } else {
            match character {
                b'\\' => is_escaped = true,
                b'[' => in_class = true,
                b']' => in_class = false,
                _ => {}
            }
        }
    }
    out.finish()
}

/// How a regular expression prints: `/source/flags`.
pub(crate) fn literal(object: &Object) -> Option<String> {
    let regexp = slots(&object.into())?;
    Some(format!(
        "/{}/{}",
        escape_pattern(&regexp.source),
        regexp.flags
    ))
}

/// `AdvanceStringIndex`.
fn advance(text: &JsString, index: usize, is_unicode: bool) -> usize {
    if is_unicode {
        index + text.code_point_at(index).map_or(1, |(_, width)| width)
    } else {
        index + 1
    }
}

fn last_index(object: &Object) -> Completion<usize> {
    to_length(&object.get(&key!("lastIndex"), &object.into())?)
}

fn set_last_index(object: &Object, index: usize) -> Completion<()> {
    set(object, &key!("lastIndex"), index.into())
}

/// What `RegExp.$1` and the like are about, from the legacy features proposal: the last
/// successful match of any expression.
struct LastMatch {
    text: JsString,
    /// The match and its first nine groups.
    ranges: [Option<regress::Range>; 10],
    last_group: Option<regress::Range>,
}

thread_local! {
    static LAST_MATCH: RefCell<Option<LastMatch>> = const { RefCell::new(None) };
    /// `RegExp.input`: the last match's text, or what the program set it to since.
    static LAST_INPUT: RefCell<JsString> = RefCell::new(JsString::empty());
}

impl LastMatch {
    fn new(text: &JsString, found: &Match) -> Self {
        let mut ranges = [const { None }; 10];
        for (range, group) in ranges.iter_mut().zip(found.groups()) {
            *range = group;
        }
        let last_group = found.captures.last().cloned().flatten();
        Self {
            text: text.clone(),
            ranges,
            last_group,
        }
    }

    /// Part of the last match's text; empty before anything has matched.
    fn part(select: impl FnOnce(&Self) -> Option<regress::Range>) -> Value {
        LAST_MATCH.with_borrow(|last| {
            let part = last.as_ref().and_then(|last| {
                select(last).map(|range| last.text.substring(range.start, range.end))
            });
            part.unwrap_or_else(JsString::empty).into()
        })
    }

    #[expect(clippy::unnecessary_wraps, reason = "a built-in function")]
    fn group<const N: usize>(_: &Call<'_>) -> Completion {
        Ok(Self::part(|last| last.ranges[N].clone()))
    }
}

/// `RegExp.$1` to `$9`, `lastMatch` and the others.
fn set_up_last_match(constructor: &Object) {
    fn matched(last: &LastMatch) -> regress::Range {
        last.ranges[0].clone().unwrap_or_default()
    }
    let ignore: function::Code = |_| Ok(Value::Undefined);
    let input: function::Code = |_| Ok(LAST_INPUT.with_borrow(JsString::clone).into());
    let set_input: function::Code = |call| {
        LAST_INPUT.set(to_string(&call.argument(0))?);
        Ok(Value::Undefined)
    };
    let last_group: function::Code = |_| Ok(LastMatch::part(|last| last.last_group.clone()));
    let left: function::Code = |_| Ok(LastMatch::part(|last| Some(0..matched(last).start)));
    let right: function::Code = |_| {
        Ok(LastMatch::part(|last| {
            Some(matched(last).end..last.text.len())
        }))
    };
    for (name, get, set) in [
        ("input", input, set_input),
        ("$_", input, set_input),
        ("lastMatch", LastMatch::group::<0>, ignore),
        ("$&", LastMatch::group::<0>, ignore),
        ("lastParen", last_group, ignore),
        ("$+", last_group, ignore),
        ("leftContext", left, ignore),
        ("$`", left, ignore),
        ("rightContext", right, ignore),
        ("$'", right, ignore),
        ("$1", LastMatch::group::<1>, ignore),
        ("$2", LastMatch::group::<2>, ignore),
        ("$3", LastMatch::group::<3>, ignore),
        ("$4", LastMatch::group::<4>, ignore),
        ("$5", LastMatch::group::<5>, ignore),
        ("$6", LastMatch::group::<6>, ignore),
        ("$7", LastMatch::group::<7>, ignore),
        ("$8", LastMatch::group::<8>, ignore),
        ("$9", LastMatch::group::<9>, ignore),
    ] as [(&str, function::Code, function::Code); 19]
    {
        constructor.accessor(name, get, Some(set));
    }
}

/// The start of `RegExpBuiltinExec`: matches, and updates `lastIndex`.
fn find(object: &Object, regexp: &RegExp, text: &JsString) -> Completion<Option<Match>> {
    let start = last_index(object)?;
    let keeps_index = regexp.has('g') || regexp.has('y');
    let start = if keeps_index { start } else { 0 };
    let found = if start > text.len() {
        None
    } else {
        regexp.find(text, start)
    };
    if let Some(found) = &found {
        LAST_MATCH.set(Some(LastMatch::new(text, found)));
        LAST_INPUT.set(text.clone());
    }
    if keeps_index {
        set_last_index(object, found.as_ref().map_or(0, Match::end))?;
    }
    Ok(found)
}

/// `RegExpBuiltinExec`.
fn builtin_exec(object: &Object, regexp: &RegExp, text: &JsString) -> Completion {
    let Some(found) = find(object, regexp, text)? else {
        return Ok(Value::Null);
    };
    let part = |range: Option<regress::Range>| match range {
        Some(range) => text.substring(range.start, range.end).into(),
        None => Value::Undefined,
    };
    let result = create_array_from_list(found.groups().map(part));
    result.define(key!("index"), found.start().into(), Attributes::ALL);
    result.define(key!("input"), text.clone().into(), Attributes::ALL);
    let groups = |value: &dyn Fn(Option<regress::Range>) -> Value| {
        let mut names = found.named_groups().peekable();
        if names.peek().is_none() {
            return Value::Undefined;
        }
        let groups = Object::create(None);
        for (name, range) in names {
            groups.define(PropertyKey::from(name), value(range), Attributes::ALL);
        }
        groups.into()
    };
    result.define(key!("groups"), groups(&part), Attributes::ALL);
    if regexp.has('d') {
        let pair = |range: Option<regress::Range>| match range {
            Some(range) => create_array_from_list([range.start.into(), range.end.into()]).into(),
            None => Value::Undefined,
        };
        let indices = create_array_from_list(found.groups().map(pair));
        indices.define(key!("groups"), groups(&pair), Attributes::ALL);
        result.define(key!("indices"), indices.into(), Attributes::ALL);
    }
    Ok(result.into())
}

/// `RegExpExec`.
fn exec(object: &Object, text: &JsString) -> Completion {
    let this: Value = object.into();
    let method = object.get(&key!("exec"), &this)?;
    if method.as_callable().is_some() && !is_original_exec(&method) {
        let result = crate::call(&method, &this, &[text.clone().into()])?;
        return if matches!(result, Value::Object(_) | Value::Null) {
            Ok(result)
        } else {
            Err(error::type_error(
                "object null is not a function or its return value is not iterable",
            ))
        };
    }
    match slots(&this) {
        Some(regexp) => builtin_exec(object, &regexp, text),
        None => Err(super::incompatible_receiver("RegExp.prototype.exec", &this)),
    }
}

thread_local!(static ORIGINAL_EXEC: std::cell::OnceCell<Object> = const { std::cell::OnceCell::new() });

fn is_original_exec(method: &Value) -> bool {
    ORIGINAL_EXEC.with(|exec| match (exec.get(), method) {
        (Some(exec), Value::Object(method)) => exec == method,
        _ => false,
    })
}

fn this_object<'v>(call: &Call<'v>, method: &str) -> Completion<&'v Object> {
    call.this.as_object().ok_or_else(|| {
        super::incompatible_receiver(&format!("RegExp.prototype.{method}"), call.this)
    })
}

fn flags_of(object: &Object) -> Completion<JsString> {
    to_string(&object.get(&key!("flags"), &object.into())?)
}

fn contains(flags: &JsString, flag: &str) -> bool {
    flags.index_of(&flag.into(), 0).is_some()
}

fn is_unicode(flags: &JsString) -> bool {
    contains(flags, "u") || contains(flags, "v")
}

/// Moves `lastIndex` on after an empty match.
fn step_over_empty(object: &Object, text: &JsString, unicode: bool) -> Completion<()> {
    let index = last_index(object)?;
    set_last_index(object, advance(text, index, unicode))
}

/// `RegExp.prototype[Symbol.match]`.
fn match_(call: &Call<'_>) -> Completion {
    let object = this_object(call, "@@match")?;
    let text = to_string(&call.argument(0))?;
    let flags = flags_of(object)?;
    if !contains(&flags, "g") {
        return exec(object, &text);
    }
    set_last_index(object, 0)?;
    let mut matches = Vec::new();
    loop {
        let result = exec(object, &text)?;
        if matches!(result, Value::Null) {
            break;
        }
        let matched = to_string(&get_v(&result, &key!("0"))?)?;
        if matched.is_empty() {
            step_over_empty(object, &text, is_unicode(&flags))?;
        }
        matches.push(matched.into());
    }
    Ok(if matches.is_empty() {
        Value::Null
    } else {
        create_array_from_list(matches).into()
    })
}

/// `RegExp.prototype[Symbol.matchAll]`.
fn match_all(call: &Call<'_>) -> Completion {
    let object = this_object(call, "@@matchAll")?;
    let text = to_string(&call.argument(0))?;
    let constructor = species_constructor(object, &intrinsics().regexp())?;
    let flags = flags_of(object)?;
    let matcher = crate::evaluate_new(
        &constructor.into(),
        &[object.into(), flags.clone().into()],
        "RegExp",
    )?;
    let matcher = to_object(&matcher)?;
    set_last_index(&matcher, last_index(object)?)?;
    let mut is_done = false;
    Ok(iterator::create(Brand::RegExpString, move || {
        if is_done {
            return Ok(None);
        }
        let result = exec(&matcher, &text)?;
        if matches!(result, Value::Null) {
            return Ok(None);
        }
        if !contains(&flags, "g") {
            is_done = true;
            return Ok(Some(result));
        }
        if to_string(&get_v(&result, &key!("0"))?)?.is_empty() {
            step_over_empty(&matcher, &text, is_unicode(&flags))?;
        }
        Ok(Some(result))
    }))
}

/// `RegExp.prototype[Symbol.replace]`.
fn replace(call: &Call<'_>) -> Completion {
    let object = this_object(call, "@@replace")?;
    let text = to_string(&call.argument(0))?;
    let replacement = call.argument(1);
    let is_function = replacement.as_callable().is_some();
    let template = if is_function {
        JsString::empty()
    } else {
        to_string(&replacement)?
    };
    let flags = flags_of(object)?;
    let is_global = contains(&flags, "g");
    if is_global {
        set_last_index(object, 0)?;
    }
    let mut results = Vec::new();
    loop {
        let result = exec(object, &text)?;
        if matches!(result, Value::Null) {
            break;
        }
        if !is_global {
            results.push(result);
            break;
        }
        if to_string(&get_v(&result, &key!("0"))?)?.is_empty() {
            step_over_empty(object, &text, is_unicode(&flags))?;
        }
        results.push(result);
    }
    let mut out = StringBuilder::default();
    let mut next = 0;
    for result in results {
        let count = to_length(&get_v(&result, &key!("length"))?)?;
        let matched = to_string(&get_v(&result, &key!("0"))?)?;
        #[expect(clippy::cast_precision_loss, reason = "lengths are under 2^53")]
        let position =
            to_integer_or_infinity(&get_v(&result, &key!("index"))?)?.clamp(0.0, text.len() as f64);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to the string"
        )]
        let position = position as usize;
        let mut captures = Vec::new();
        for index in 1..count {
            let capture = get_v(&result, &PropertyKey::from_index(index))?;
            captures.push(if capture.is_undefined() {
                capture
            } else {
                to_string(&capture)?.into()
            });
        }
        let mut groups = get_v(&result, &key!("groups"))?;
        let mut replaced = StringBuilder::default();
        if is_function {
            let mut arguments = vec![matched.clone().into()];
            arguments.append(&mut captures);
            arguments.extend([position.into(), text.clone().into()]);
            if !groups.is_undefined() {
                arguments.push(groups);
            }
            let value = crate::call(&replacement, &Value::Undefined, &arguments)?;
            replaced.push(&to_string(&value)?);
        } else {
            if !groups.is_undefined() {
                groups = to_object(&groups)?.into();
            }
            let of = Substitution {
                matched: &matched,
                text: &text,
                position,
                captures: &captures,
                groups: &groups,
            };
            get_substitution(&mut replaced, &of, &template)?;
        }
        if position >= next {
            out.push(&text.substring(next, position));
            out.push(&replaced.finish());
            next = position + matched.len();
        }
    }
    if next < text.len() {
        out.push(&text.substring(next, text.len()));
    }
    Ok(out.finish().into())
}

/// `RegExp.prototype[Symbol.search]`.
fn search(call: &Call<'_>) -> Completion {
    let object = this_object(call, "@@search")?;
    let text = to_string(&call.argument(0))?;
    let this: Value = object.into();
    let previous = object.get(&key!("lastIndex"), &this)?;
    if !same_value(&previous, &0.0.into()) {
        set_last_index(object, 0)?;
    }
    let result = exec(object, &text)?;
    let current = object.get(&key!("lastIndex"), &this)?;
    if !same_value(&current, &previous) {
        set(object, &key!("lastIndex"), previous)?;
    }
    if matches!(result, Value::Null) {
        return Ok((-1.0).into());
    }
    get_v(&result, &key!("index"))
}

/// `RegExp.prototype[Symbol.split]`.
fn split(call: &Call<'_>) -> Completion {
    let object = this_object(call, "@@split")?;
    let text = to_string(&call.argument(0))?;
    let constructor = species_constructor(object, &intrinsics().regexp())?;
    let flags = flags_of(object)?;
    let unicode = is_unicode(&flags);
    let new_flags = if contains(&flags, "y") {
        flags
    } else {
        flags.concat(&"y".into())
    };
    let splitter = crate::evaluate_new(
        &constructor.into(),
        &[object.into(), new_flags.into()],
        "RegExp",
    )?;
    let splitter = to_object(&splitter)?;
    let limit = match call.argument(1) {
        Value::Undefined => u32::MAX,
        limit => to_uint32(&limit)?,
    };
    let mut parts: Vec<Value> = Vec::new();
    let is_full = |parts: &Vec<Value>| u32::try_from(parts.len()).is_ok_and(|count| count == limit);
    if limit == 0 {
        return Ok(create_array_from_list(parts).into());
    }
    if text.is_empty() {
        if matches!(exec(&splitter, &text)?, Value::Null) {
            parts.push(text.into());
        }
        return Ok(create_array_from_list(parts).into());
    }
    let mut start = 0;
    let mut index = 0;
    while index < text.len() {
        // Without its own `exec`, the splitter can skip to where it next matches.
        if let Some(next) = next_match(&splitter, &text, index)? {
            index = next;
            if index >= text.len() {
                break;
            }
        }
        set_last_index(&splitter, index)?;
        let result = exec(&splitter, &text)?;
        let end = if matches!(result, Value::Null) {
            start
        } else {
            last_index(&splitter)?.min(text.len())
        };
        if end == start {
            index = advance(&text, index, unicode);
            continue;
        }
        parts.push(text.substring(start, index).into());
        if is_full(&parts) {
            return Ok(create_array_from_list(parts).into());
        }
        start = end;
        let count = to_length(&get_v(&result, &key!("length"))?)?;
        for capture in 1..count {
            parts.push(get_v(&result, &PropertyKey::from_index(capture))?);
            if is_full(&parts) {
                return Ok(create_array_from_list(parts).into());
            }
        }
        index = start;
    }
    parts.push(text.substring(start, text.len()).into());
    Ok(create_array_from_list(parts).into())
}

/// Where an unmodified expression matches at or after `index`; the text's length if nowhere.
fn next_match(object: &Object, text: &JsString, index: usize) -> Completion<Option<usize>> {
    let this: Value = object.into();
    if !is_original_exec(&object.get(&key!("exec"), &this)?) {
        return Ok(None);
    }
    Ok(slots(&this).map(|regexp| {
        let found = with_input(text, |input| match input {
            Input::Ascii(text) if regexp.is_ascii_safe => {
                regexp.regex.find_from_ascii(text, index).next()
            }
            Input::Units(units) if !regexp.is_unicode() => {
                regexp.regex.find_from_ucs2(units, index).next()
            }
            _ => regexp.find(text, index),
        });
        match found {
            Some(found) => found.start(),
            None if regexp.is_unicode() => index,
            None => text.len(),
        }
    }))
}

/// `RegExp.escape`.
fn escape(call: &Call<'_>) -> Completion {
    let Value::String(text) = call.argument(0) else {
        return Err(error::type_error("Argument must be a string"));
    };
    let mut out = StringBuilder::default();
    let mut index = 0;
    while let Some((point, width)) = text.code_point_at(index) {
        let character = char::from_u32(point).unwrap_or('\u{fffd}');
        let is_lone = char::from_u32(point).is_none();
        if index == 0 && character.is_ascii_alphanumeric() {
            out.push_str(&format!("\\x{point:02x}"));
        } else if "^$\\.*+?()[]{}|/".contains(character) {
            out.push_str("\\");
            out.push_code_point(point);
        } else if let Some(control) = match character {
            '\t' => Some("\\t"),
            '\n' => Some("\\n"),
            '\u{b}' => Some("\\v"),
            '\u{c}' => Some("\\f"),
            '\r' => Some("\\r"),
            _ => None,
        } {
            out.push_str(control);
        } else if ",-=<>#&!%:;@~'`\"".contains(character)
            || is_lone
            || crate::operations::is_whitespace(u16::try_from(point).unwrap_or(0))
        {
            if point <= 0xFF {
                out.push_str(&format!("\\x{point:02x}"));
            } else {
                out.push_str(&format!("\\u{point:04x}"));
            }
        } else {
            out.push_code_point(point);
        }
        index += width;
    }
    Ok(out.finish().into())
}

/// The getter of a flag's property.
fn flag(call: &Call<'_>, flag: char, name: &str) -> Completion {
    if let Some(regexp) = slots(call.this) {
        return Ok(regexp.has(flag).into());
    }
    if call.this.as_object() == Some(&intrinsics().regexp_prototype) {
        return Ok(Value::Undefined);
    }
    Err(error::type_error(&format!(
        "RegExp.prototype.{name} getter called on non-RegExp object"
    )))
}

pub(super) fn set_up(realm: &Intrinsics) {
    let prototype = &realm.regexp_prototype;
    let constructor = realm.constructor("RegExp", 2, prototype, construct);
    constructor.methods(&[("escape", 1, escape)]);
    constructor.getter(Symbol::species(), |call| Ok(call.this.clone()));
    set_up_last_match(&constructor);
    realm.set_function(crate::realm::IntrinsicFunction::regexp, constructor);

    let exec_method = function::builtin("exec", 1, |call| {
        let Some(regexp) = slots(call.this) else {
            return Err(super::incompatible_receiver(
                "RegExp.prototype.exec",
                call.this,
            ));
        };
        let object = this_object(call, "exec")?;
        builtin_exec(object, &regexp, &to_string(&call.argument(0))?)
    });
    prototype.define("exec", (&exec_method).into(), Attributes::HIDDEN);
    ORIGINAL_EXEC.with(|original| original.set(exec_method).expect("set up once"));

    let getters: [(&str, function::Code); 8] = [
        ("dotAll", |call| flag(call, 's', "dotAll")),
        ("global", |call| flag(call, 'g', "global")),
        ("hasIndices", |call| flag(call, 'd', "hasIndices")),
        ("ignoreCase", |call| flag(call, 'i', "ignoreCase")),
        ("multiline", |call| flag(call, 'm', "multiline")),
        ("sticky", |call| flag(call, 'y', "sticky")),
        ("unicode", |call| flag(call, 'u', "unicode")),
        ("unicodeSets", |call| flag(call, 'v', "unicodeSets")),
    ];
    for (name, code) in getters {
        prototype.getter(name, code);
    }
    prototype.getter("flags", |call| {
        let object = this_object(call, "flags")?;
        let mut flags = StringBuilder::default();
        for (flag, name) in FLAGS {
            if to_boolean(&object.get(&PropertyKey::from(name), call.this)?) {
                flags.push_str(flag.encode_utf8(&mut [0; 4]));
            }
        }
        Ok(flags.finish().into())
    });
    prototype.getter("source", |call| {
        if let Some(regexp) = slots(call.this) {
            return Ok(escape_pattern(&regexp.source).into());
        }
        if call.this.as_object() == Some(&intrinsics().regexp_prototype) {
            return Ok("(?:)".into());
        }
        Err(error::type_error(
            "RegExp.prototype.source getter called on non-RegExp object",
        ))
    });
    prototype.methods(&[
        ("compile", 2, |call| {
            let Value::Object(object) = call.this else {
                return Err(super::incompatible_receiver(
                    "RegExp.prototype.compile",
                    call.this,
                ));
            };
            let Slots::RegExp(slot) = object.slots() else {
                return Err(super::incompatible_receiver(
                    "RegExp.prototype.compile",
                    call.this,
                ));
            };
            let text = |value: Value| match value {
                Value::Undefined => Ok(JsString::empty()),
                value => to_string(&value),
            };
            let compiled = match slots(&call.argument(0)) {
                Some(regexp) => regexp,
                None => RegExp::compile(&text(call.argument(0))?, &text(call.argument(1))?)?,
            };
            slot.replace(compiled);
            set_last_index(object, 0)?;
            Ok(object.into())
        }),
        ("test", 1, |call| {
            let object = this_object(call, "test")?;
            let text = to_string(&call.argument(0))?;
            if is_original_exec(&object.get(&key!("exec"), call.this)?)
                && let Some(regexp) = slots(call.this)
            {
                return Ok(find(object, &regexp, &text)?.is_some().into());
            }
            Ok((!matches!(exec(object, &text)?, Value::Null)).into())
        }),
        ("toString", 0, |call| {
            let object = this_object(call, "toString")?;
            let mut out = StringBuilder::default();
            out.push_str("/");
            out.push(&to_string(&object.get(&key!("source"), call.this)?)?);
            out.push_str("/");
            out.push(&to_string(&object.get(&key!("flags"), call.this)?)?);
            Ok(out.finish().into())
        }),
    ]);
    prototype.symbol_method(Symbol::match_(), 1, match_);
    prototype.symbol_method(Symbol::match_all(), 1, match_all);
    prototype.symbol_method(Symbol::replace(), 2, replace);
    prototype.symbol_method(Symbol::search(), 1, search);
    prototype.symbol_method(Symbol::split(), 2, split);
}
