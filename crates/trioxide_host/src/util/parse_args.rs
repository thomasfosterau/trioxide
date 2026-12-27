//! `util.parseArgs`.

use std::collections::VecDeque;

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, Throw, Value,
};

use crate::{
    common::{get, object, own, process},
    errors::{self, check_boolean, check_object, check_string},
};

#[cold]
fn invalid_option(message: &str) -> Throw {
    js::coded_error(
        ErrorKind::Type,
        "ERR_PARSE_ARGS_INVALID_OPTION_VALUE",
        message,
    )
}

fn check_list(value: &Value, name: &str) -> Completion<Vec<Value>> {
    if !js::is_array(value)? {
        return Err(errors::invalid_type(name, "an instance of Array", value));
    }
    js::create_list_from_array_like(value)
}

/// What the program says of an option.
struct Known {
    name: JsString,
    is_text: bool,
    short: Option<JsString>,
    has_several: bool,
    default: Value,
}

impl Known {
    fn read(name: JsString, option: &Value) -> Completion<Self> {
        let place = format!("options.{name}");
        check_object(option, &place)?;
        let kind = own(option, "type")?;
        let is_text = match &kind {
            Value::String(kind) if *kind == *"string" => true,
            Value::String(kind) if *kind == *"boolean" => false,
            _ => {
                let place = format!("{place}.type");
                return Err(errors::invalid_type(&place, "('string|boolean')", &kind));
            }
        };
        let has = |part: &str| js::object_has_own(option, &Value::from(part));
        let mut short = None;
        if has("short")? {
            let value = get(option, "short")?;
            let place = format!("{place}.short");
            let text = check_string(&value, &place)?;
            if text.len() != 1 {
                let reason = "must be a single character";
                return Err(errors::invalid_value(&place, &value, reason));
            }
            short = Some(text.clone());
        }
        let mut has_several = false;
        if has("multiple")? {
            has_several = check_boolean(&own(option, "multiple")?, &format!("{place}.multiple"))?;
        }
        let default = own(option, "default")?;
        if !default.is_undefined() {
            let place = format!("{place}.default");
            let check = |value: &Value, place: &str| {
                if is_text {
                    check_string(value, place).map(|_| ())
                } else {
                    check_boolean(value, place).map(|_| ())
                }
            };
            if has_several {
                for (index, item) in check_list(&default, &place)?.iter().enumerate() {
                    check(item, &format!("{place}[{index}]"))?;
                }
            } else {
                check(&default, &place)?;
            }
        }
        Ok(Self {
            name,
            is_text,
            short,
            has_several,
            default,
        })
    }

    fn shown(&self) -> String {
        let short = self.short.as_ref();
        let short = short.map_or_else(String::new, |short| format!("-{short}, "));
        format!("{short}--{}", self.name)
    }
}

/// An option that was given.
struct Given {
    name: JsString,
    raw_name: JsString,
    value: Option<JsString>,
    is_inline: bool,
    /// The token for the program.
    token: Object,
}

enum Token {
    Option(Given),
    Positional(JsString, Object),
    End(Object),
}

/// Splits the arguments into options, positionals and the `--` that ends the options.
struct Parser<'o> {
    options: &'o [Known],
    rest: VecDeque<JsString>,
    index: i32,
    /// How many of the next arguments were one, such as `-abc`.
    grouped: usize,
    tokens: Vec<Token>,
}

const DASH: u16 = b'-' as u16;

impl Parser<'_> {
    fn known(&self, name: &JsString) -> Option<&Known> {
        self.options.iter().find(|option| option.name == *name)
    }

    fn takes_text(&self, name: &JsString) -> bool {
        self.known(name).is_some_and(|option| option.is_text)
    }

    /// The name of the option with a short name, which is its own if there is none.
    fn name_of(&self, argument: &JsString, at: usize) -> JsString {
        let short = argument.substring(at, at + 1);
        let found = self
            .options
            .iter()
            .find(|option| option.short.as_ref() == Some(&short));
        found.map_or(short, |option| option.name.clone())
    }

    fn positional(&mut self, value: JsString) {
        let token = object([
            ("kind", "positional".into()),
            ("index", self.index.into()),
            ("value", value.clone().into()),
        ]);
        self.tokens.push(Token::Positional(value, token));
    }

    fn option(&mut self, name: JsString, raw_name: JsString, inline: Option<JsString>) {
        let is_inline = inline.is_some();
        let index = self.index;
        let mut value = inline;
        if value.is_none() && self.takes_text(&name) {
            value = self.rest.pop_front();
            self.index += i32::from(value.is_some());
        }
        let shown = |value: Option<Value>| value.unwrap_or_default();
        let token = object([
            ("kind", "option".into()),
            ("name", name.clone().into()),
            ("rawName", raw_name.clone().into()),
            ("index", index.into()),
            ("value", shown(value.clone().map(Value::from))),
            (
                "inlineValue",
                shown(value.as_ref().map(|_| is_inline.into())),
            ),
        ]);
        self.tokens.push(Token::Option(Given {
            name,
            raw_name,
            value,
            is_inline,
            token,
        }));
    }

    fn parse(&mut self) {
        while let Some(argument) = self.rest.pop_front() {
            if self.grouped > 0 {
                self.grouped -= 1;
            } else {
                self.index += 1;
            }
            let length = argument.len();
            let is_dash = |at| argument.code_unit_at(at) == Some(DASH);
            match (is_dash(0), is_dash(1)) {
                (true, true) if length == 2 => {
                    let token = object([
                        ("kind", "option-terminator".into()),
                        ("index", self.index.into()),
                    ]);
                    self.tokens.push(Token::End(token));
                    for value in std::mem::take(&mut self.rest) {
                        self.index += 1;
                        self.positional(value);
                    }
                }
                (true, true) => {
                    if let Some(at) = argument.index_of(&"=".into(), 3) {
                        self.option(
                            argument.substring(2, at),
                            argument.substring(0, at),
                            Some(argument.substring(at + 1, length)),
                        );
                    } else {
                        self.option(argument.substring(2, length), argument, None);
                    }
                }
                (true, false) if length > 1 => self.short(argument),
                _ => self.positional(argument),
            }
        }
    }

    /// `-a`, `-abc`, or `-aVALUE`.
    fn short(&mut self, argument: JsString) {
        let length = argument.len();
        let name = self.name_of(&argument, 1);
        if length == 2 {
            return self.option(name, argument, None);
        }
        if self.takes_text(&name) {
            let value = argument.substring(2, length);
            return self.option(name, argument.substring(0, 2), Some(value));
        }
        let mut parts = Vec::new();
        for at in 1..length {
            let takes_rest = self.takes_text(&self.name_of(&argument, at));
            let end = if takes_rest { length } else { at + 1 };
            parts.push(JsString::from("-").concat(&argument.substring(at, end)));
            if takes_rest {
                // The rest is its value.
                break;
            }
        }
        self.grouped = parts.len();
        for part in parts.into_iter().rev() {
            self.rest.push_front(part);
        }
    }
}

struct Settings {
    is_strict: bool,
    allows_positionals: bool,
    allows_negative: bool,
}

/// The name without `no-`.
fn positive(name: &JsString) -> Option<JsString> {
    let no = JsString::from("no-");
    name.has_at(&no, 0).then(|| name.substring(3, name.len()))
}

/// What strict parsing throws for an option.
fn check_usage(settings: &Settings, options: &[Known], given: &Given) -> Completion<()> {
    let find = |name: &JsString| options.iter().find(|option| option.name == *name);
    let negated = || {
        let positive = positive(&given.name).filter(|_| settings.allows_negative)?;
        find(&positive).filter(|option| !option.is_text)
    };
    let raw = &given.raw_name;
    let Some(option) = find(&given.name).or_else(negated) else {
        let hint = if settings.allows_positionals {
            format!(
                ". To specify a positional argument starting with a '-', place it at the end of \
                 the command after '--', as in '-- \"{raw}\""
            )
        } else {
            String::new()
        };
        let message = format!("Unknown option '{raw}'{hint}");
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_PARSE_ARGS_UNKNOWN_OPTION",
            &message,
        ));
    };
    if option.is_text && given.value.is_none() {
        let message = format!("Option '{} <value>' argument missing", option.shown());
        return Err(invalid_option(&message));
    }
    if !option.is_text && given.value.is_some() {
        let message = format!("Option '{}' does not take an argument", option.shown());
        return Err(invalid_option(&message));
    }
    let is_like_option = |value: &JsString| value.len() > 1 && value.code_unit_at(0) == Some(DASH);
    if !given.is_inline && given.value.as_ref().is_some_and(is_like_option) {
        let example = if raw.has_at(&"--".into(), 0) {
            format!("'{raw}=-XYZ'")
        } else {
            format!("'--{}=-XYZ' or '{raw}-XYZ'", given.name)
        };
        return Err(invalid_option(&format!(
            "Option '{raw}' argument is ambiguous.\n\
             Did you forget to specify the option argument for '{raw}'?\n\
             To specify an option argument starting with a dash use {example}."
        )));
    }
    Ok(())
}

/// The options that were given, with their values.
struct Values(Vec<(JsString, Value, bool)>);

impl Values {
    fn store(&mut self, settings: &Settings, options: &[Known], given: &Given) {
        if given.name == *"__proto__" {
            return;
        }
        let mut name = given.name.clone();
        let mut value = given.value.clone().map_or(Value::from(true), Value::from);
        if settings.allows_negative
            && given.value.is_none()
            && let Some(positive) = positive(&name)
        {
            name = positive;
            value = false.into();
            given
                .token
                .define_value("name", name.clone(), Attributes::ALL);
        }
        let has_several = options.iter().any(|it| it.name == name && it.has_several);
        self.0.push((name, value, has_several));
    }

    /// As an object, in the order in which each option came first.
    fn into_object(self, options: &[Known]) -> Object {
        let mut found: Vec<(JsString, Vec<Value>, bool)> = Vec::new();
        for (name, value, has_several) in self.0 {
            match found.iter_mut().find(|(own, ..)| *own == name) {
                Some((_, values, true)) => values.push(value),
                Some((_, values, false)) => *values = vec![value],
                None => found.push((name, vec![value], has_several)),
            }
        }
        let object = Object::create(None);
        for (name, mut values, has_several) in found {
            let value = if has_several {
                js::create_array_from_list(values).into()
            } else {
                values.pop().unwrap_or_default()
            };
            object.define_value(&name, value, Attributes::ALL);
        }
        for option in options {
            let is_given = object.get_own_property(&(&option.name).into());
            if !option.default.is_undefined()
                && option.name != *"__proto__"
                && matches!(is_given, Ok(None))
            {
                object.define_value(&option.name, option.default.clone(), Attributes::ALL);
            }
        }
        object
    }
}

/// `parseArgs(config)`.
pub(super) fn parse_args(call: &Call<'_>) -> Completion {
    let config = match call.borrowed(0) {
        Value::Undefined => &Object::new().into(),
        config => config,
    };
    let setting = |name: &str, default: Value| -> Completion {
        let value = own(config, name)?;
        Ok(if value.is_nullish() { default } else { value })
    };
    let mut args = own(config, "args")?;
    if args.is_nullish() {
        let argv = js::get_v_at(&process()?, js::site!("argv"))?;
        let own = js::create_list_from_array_like(&argv)?.into_iter().skip(2);
        args = js::create_array_from_list(own).into();
    }
    let strict = setting("strict", true.into())?;
    let positionals = setting("allowPositionals", (!js::to_boolean(&strict)).into())?;
    let tokens = setting("tokens", false.into())?;
    let negative = setting("allowNegative", false.into())?;
    let options = setting("options", Object::create(None).into())?;
    let args = check_list(&args, "args")?;
    let settings = Settings {
        is_strict: check_boolean(&strict, "strict")?,
        allows_positionals: check_boolean(&positionals, "allowPositionals")?,
        allows_negative: {
            check_boolean(&tokens, "tokens")?;
            check_boolean(&negative, "allowNegative")?
        },
    };
    check_object(&options, "options")?;
    let mut known = Vec::new();
    for name in js::object_names(&options)? {
        let option = js::get_v(&options, &(&name).into())?;
        known.push(Known::read(name, &option)?);
    }

    let mut parser = Parser {
        options: &known,
        rest: args.iter().map(js::to_string).collect::<Completion<_>>()?,
        index: -1,
        grouped: 0,
        tokens: Vec::new(),
    };
    parser.parse();
    let parsed = parser.tokens;
    let mut values = Values(Vec::new());
    let mut others = Vec::new();
    for token in &parsed {
        match token {
            Token::Option(given) => {
                if settings.is_strict {
                    check_usage(&settings, &known, given)?;
                }
                values.store(&settings, &known, given);
            }
            Token::Positional(value, _) => {
                if !settings.allows_positionals {
                    let message = format!(
                        "Unexpected argument '{value}'. This command does not take positional \
                         arguments"
                    );
                    return Err(js::coded_error(
                        ErrorKind::Type,
                        "ERR_PARSE_ARGS_UNEXPECTED_POSITIONAL",
                        &message,
                    ));
                }
                others.push(Value::from(value.clone()));
            }
            Token::End(_) => {}
        }
    }
    let result = object([
        ("values", values.into_object(&known).into()),
        ("positionals", js::create_array_from_list(others).into()),
    ]);
    if js::to_boolean(&tokens) {
        let shown = parsed.into_iter().map(|token| match token {
            Token::Option(Given { token, .. })
            | Token::Positional(_, token)
            | Token::End(token) => token.into(),
        });
        result.define_value("tokens", js::create_array_from_list(shown), Attributes::ALL);
    }
    Ok(result.into())
}
