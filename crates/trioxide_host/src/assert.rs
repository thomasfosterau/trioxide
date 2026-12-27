//! `node:assert`.

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, Symbol, Throw, Value,
};

use crate::{
    common::{get, is_function, is_instance, is_object, object},
    errors,
    util::{
        comparisons::{Mode, are_equal},
        types::{is_error, is_kind},
    },
    warning,
};

mod calls;
mod error;

thread_local! {
    /// Where an `Assert` keeps its options.
    static OPTIONS: Symbol = Symbol::new(Some("options".into()));
}

/// The option `diff` of the `Assert` whose method this is.
fn diff_of(this: &Value) -> Completion {
    if this.is_nullish() {
        return Ok(Value::Undefined);
    }
    let key = OPTIONS.with(|symbol| symbol.clone().into());
    let options = js::get_v(this, &key)?;
    if options.is_nullish() {
        return Ok(Value::Undefined);
    }
    get(&options, "diff")
}

fn is_regexp(value: &Value) -> bool {
    is_kind(value, &["RegExp"])
}

/// Whether a value is `Error` or a class that extends it.
fn is_error_class(value: &Value) -> Completion<bool> {
    let base = js::host_global_at(js::site!("Error"))?;
    let mut object = value.as_object().cloned();
    while let Some(own) = object {
        object = own.get_prototype_of()?;
        let is_base = |it: &Object| js::is_strictly_equal(&Value::from(it), &base);
        if object.as_ref().is_some_and(is_base) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `pattern.exec(text) !== null`.
fn matches(pattern: &Value, text: &Value) -> Completion<bool> {
    let found = js::Method::member(pattern, js::site!("exec"))?
        .call(std::slice::from_ref(text), "expected.exec")?;
    Ok(!matches!(found, Value::Null))
}

/// `String(value)`.
fn text_of(value: &Value) -> Completion<JsString> {
    match value {
        Value::Symbol(_) => Ok(js::inspect(value).as_str().into()),
        value => js::to_string(value),
    }
}

fn is_named(value: &Value) -> Completion<Option<String>> {
    if value.is_nullish() {
        return Ok(None);
    }
    let name = get(value, "name")?;
    Ok(if js::to_boolean(&name) {
        Some(js::to_string(&name)?.to_string())
    } else {
        None
    })
}

/// What an assertion says when it fails.
struct Failure<'v> {
    actual: &'v Value,
    expected: &'v Value,
    message: Value,
    operator: Value,
}

impl Failure<'_> {
    /// A new `AssertionError`.
    fn into_error(self, this: &Value) -> Completion {
        let options = object([
            ("actual", self.actual.clone()),
            ("expected", self.expected.clone()),
            ("message", self.message),
            ("operator", self.operator),
            ("diff", diff_of(this)?),
        ]);
        let class = error::class()?.into();
        js::evaluate_new(&class, &[options.into()], "AssertionError")
    }

    /// Throws it, or the message if that is an error. `is_generated` is whether Node says so,
    /// where that isn't whether there is a message.
    #[cold]
    fn fail<T>(self, this: &Value, is_generated: Option<bool>) -> Completion<T> {
        if is_instance(&self.message, "Error")? {
            return Err(Throw::new(self.message));
        }
        let error = self.into_error(this)?;
        if let Some(is_generated) = is_generated {
            put(&error, "generatedMessage", is_generated)?;
        }
        Err(Throw::new(error))
    }
}

fn put(error: &Value, name: &str, value: impl Into<Value>) -> Completion<()> {
    js::put_value(error, &name.into(), value.into())?;
    Ok(())
}

/// `assert(value, message)`. Node also quotes the expression, which a compiled program doesn't
/// have.
fn ok(call: &Call<'_>) -> Completion {
    let (value, message) = (call.borrowed(0), call.borrowed(1));
    if js::to_boolean(value) {
        return Ok(Value::Undefined);
    }
    if is_error(message)? {
        return Err(Throw::new(message.clone()));
    }
    let is_empty = call.arguments.is_empty();
    let failure = Failure {
        actual: value,
        expected: &true.into(),
        message: if is_empty {
            "No value argument passed to `assert.ok()`".into()
        } else {
            message.clone()
        },
        operator: "==".into(),
    };
    failure.fail(call.this, Some(is_empty || message.is_nullish()))
}

/// Compares the first two arguments.
#[inline]
fn compare(
    call: &Call<'_>,
    operator: &str,
    holds: impl FnOnce(&Value, &Value) -> Completion<bool>,
) -> Completion {
    if call.arguments.len() < 2 {
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_MISSING_ARGS",
            "The \"actual\" and \"expected\" arguments must be specified",
        ));
    }
    let (actual, expected) = (call.borrowed(0), call.borrowed(1));
    if holds(actual, expected)? {
        return Ok(Value::Undefined);
    }
    let failure = Failure {
        actual,
        expected,
        message: call.argument(2),
        operator: operator.into(),
    };
    failure.fail(call.this, None)
}

fn is_nan(value: &Value) -> bool {
    matches!(value, Value::Number(number) if number.get().is_nan())
}

fn are_loosely_equal(a: &Value, b: &Value) -> Completion<bool> {
    Ok(js::is_loosely_equal(a, b)? || (is_nan(a) && is_nan(b)))
}

fn not(outcome: Completion<bool>) -> Completion<bool> {
    outcome.map(|it| !it)
}

/// `assert.fail(message)`.
fn fail(call: &Call<'_>) -> Completion {
    let (actual, expected) = (call.borrowed(0), call.borrowed(1));
    if call.arguments.len() <= 1 {
        if is_instance(actual, "Error")? {
            return Err(Throw::new(actual.clone()));
        }
        let is_generated = actual.is_nullish();
        let failure = Failure {
            actual: if is_generated {
                actual
            } else {
                &Value::Undefined
            },
            expected: &Value::Undefined,
            message: if is_generated {
                "Failed".into()
            } else {
                actual.clone()
            },
            operator: "fail".into(),
        };
        return failure.fail(call.this, Some(is_generated || !js::to_boolean(actual)));
    }
    thread_local!(static HAS_WARNED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    if !HAS_WARNED.replace(true) {
        let message = "assert.fail() with more than one argument is deprecated. \
                       Please use assert.strictEqual() instead or only pass a message.";
        warning::deprecated(&message.into(), &"DEP0094".into(), call.function.into())?;
    }
    let operator = match call.borrowed(3) {
        _ if call.arguments.len() == 2 => "!=".into(),
        operator if operator.is_nullish() => "fail".into(),
        operator => operator.clone(),
    };
    let failure = Failure {
        actual,
        expected,
        message: call.argument(2),
        operator,
    };
    failure.fail(call.this, None)
}

/// Whether a property that should match a regular expression does.
fn matches_property(actual: &Value, expected: &Value) -> Completion<bool> {
    Ok(matches!(actual, Value::String(_)) && is_regexp(expected) && matches(expected, actual)?)
}

/// What an error is compared by, in the message: those of the properties that it has. For what is
/// expected, those that match show the actual ones.
fn compared(class: &Object, source: &Value, keys: &[Value], actual: Option<&Value>) -> Completion {
    let own = Object::create(Some(class.clone()));
    for key in keys {
        if !js::has_property(source, key)? {
            continue;
        }
        let key = js::to_property_key(key)?;
        let mut value = js::get_v(source, &key)?;
        if let Some(actual) = actual {
            let other = js::get_v(actual, &key)?;
            if matches_property(&other, &value)? {
                value = other;
            }
        }
        own.define_value(key, value, Attributes::ALL);
    }
    Ok(own.into())
}

fn check_error_properties(this: &Value, check: &Check<'_>) -> Completion<()> {
    let Check {
        actual,
        expected,
        message,
        operator,
    } = check;
    let names = js::object_names(expected)?;
    let mut keys: Vec<Value> = names.into_iter().map(Into::into).collect();
    if is_instance(expected, "Error")? {
        keys.extend(["name".into(), "message".into()]);
    } else if keys.is_empty() {
        let reason = "may not be an empty object";
        return Err(errors::invalid_value("error", expected, reason));
    }
    for key in &keys {
        let name = js::to_property_key(key)?;
        let (own, wanted) = (js::get_v(actual, &name)?, js::get_v(expected, &name)?);
        if matches_property(&own, &wanted)?
            || (js::has_property(actual, key)? && are_equal(&own, &wanted, Mode::Strict)?)
        {
            continue;
        }
        if js::to_boolean(message) {
            let failure = Failure {
                actual,
                expected,
                message: message.clone(),
                operator: (*operator).into(),
            };
            return failure.fail(this, None);
        }
        let (_, class) = js::native_class("Comparison", 0, None, |_| Ok(Value::Undefined))?;
        let failure = Failure {
            actual: &compared(&class, actual, &keys, None)?,
            expected: &compared(&class, expected, &keys, Some(actual))?,
            message: Value::Undefined,
            operator: "deepStrictEqual".into(),
        };
        let error = failure.into_error(this)?;
        put(&error, "actual", (*actual).clone())?;
        put(&error, "expected", (*expected).clone())?;
        put(&error, "operator", *operator)?;
        return Err(Throw::new(error));
    }
    Ok(())
}

/// Why an error isn't the expected one, or nothing if it is.
fn describe_mismatch(actual: &Value, expected: &Value) -> Completion<Option<String>> {
    if is_regexp(expected) {
        let text = text_of(actual)?.into();
        if matches(expected, &text)? {
            return Ok(None);
        }
        return Ok(Some(format!(
            "The input did not match the regular expression {}. Input:\n\n{}\n",
            js::inspect(expected),
            js::inspect(&text)
        )));
    }
    if !get(expected, "prototype")?.is_undefined() && js::instanceof_operator(actual, expected)? {
        return Ok(None);
    }
    if is_error_class(expected)? {
        let own_name = js::to_string(&get(expected, "name")?)?.to_string();
        let start = format!("The error is expected to be an instance of \"{own_name}\". Received ");
        if !is_error(actual)? {
            let shown = js::inspect_with_options(actual, &object([("depth", (-1).into())]).into())?;
            return Ok(Some(format!("{start}\"{shown}\"")));
        }
        let name = match is_named(&get(actual, "constructor")?)? {
            Some(name) => name,
            None => js::to_string(&get(actual, "name")?)?.to_string(),
        };
        let own = if name == own_name {
            "an error with identical name but a different prototype.".to_owned()
        } else {
            format!("\"{name}\"")
        };
        let message = get(actual, "message")?;
        let message = if js::to_boolean(&message) {
            format!("\n\nError message:\n\n{}", js::to_string(&message)?)
        } else {
            String::new()
        };
        return Ok(Some(format!("{start}{own}{message}")));
    }
    let this = Object::new().into();
    let result = js::call(expected, &this, std::slice::from_ref(actual))?;
    if matches!(&result, Value::Boolean(it) if it.get()) {
        return Ok(None);
    }
    let name = match is_named(expected)? {
        Some(name) => format!("\"{name}\" "),
        None => String::new(),
    };
    let caught = if is_error(actual)? {
        format!("\n\nCaught error:\n\n{}", js::to_string(actual)?)
    } else {
        String::new()
    };
    Ok(Some(format!(
        "The {name}validation function is expected to return \"true\". Received {}{caught}",
        js::inspect(&result)
    )))
}

/// An error that a function threw, and what it should be.
struct Check<'v> {
    actual: &'v Value,
    expected: &'v Value,
    message: Value,
    operator: &'static str,
}

fn check_error(this: &Value, check: Check<'_>) -> Completion<()> {
    let (actual, expected) = (check.actual, check.expected);
    if !is_function(expected) && !is_regexp(expected) {
        if is_object(actual) {
            return check_error_properties(this, &check);
        }
        let failure = Failure {
            actual,
            expected,
            message: check.message,
            operator: "deepStrictEqual".into(),
        };
        let error = failure.into_error(this)?;
        put(&error, "operator", check.operator)?;
        return Err(Throw::new(error));
    }
    let Some(mismatch) = describe_mismatch(actual, expected)? else {
        return Ok(());
    };
    let has_message = js::to_boolean(&check.message);
    let failure = Failure {
        actual,
        expected,
        message: if has_message {
            check.message
        } else {
            mismatch.into()
        },
        operator: check.operator.into(),
    };
    let error = failure.into_error(this)?;
    put(&error, "generatedMessage", !has_message)?;
    Err(Throw::new(error))
}

/// What a function throws.
fn thrown_by(run: &Value) -> Completion<Option<Value>> {
    errors::check_function(run, "fn")?;
    Ok(js::call(run, &Value::Undefined, &[])
        .err()
        .map(Throw::into_value))
}

fn is_promise(value: &Value) -> Completion<bool> {
    Ok(is_kind(value, &["Promise"])
        || (is_object(value)
            && is_function(&get(value, "then")?)
            && is_function(&get(value, "catch")?)))
}

/// The promise of a function, or the one given.
fn promise_of(source: &Value) -> Completion {
    if !is_function(source) {
        if is_promise(source)? {
            return Ok(source.clone());
        }
        let expected = "of type function or an instance of Promise";
        return Err(errors::invalid_type("promiseFn", expected, source));
    }
    let promise = js::call(source, &Value::Undefined, &[])?;
    if is_promise(&promise)? {
        return Ok(promise);
    }
    let received = errors::describe_received(&promise)?;
    let received = received.strip_prefix(" Received").unwrap_or(&received);
    let message = format!(
        "Expected instance of Promise to be returned from the \"promiseFn\" function but \
         got{received}."
    );
    Err(js::coded_error(
        ErrorKind::Type,
        "ERR_INVALID_RETURN_VALUE",
        &message,
    ))
}

#[cold]
fn ambiguous(message: &str) -> Throw {
    js::coded_error(
        ErrorKind::Type,
        "ERR_AMBIGUOUS_ARGUMENT",
        &format!("The \"error/message\" argument is ambiguous. {message}"),
    )
}

/// `: message` or a full stop.
fn ending(message: &Value) -> Completion<String> {
    Ok(if js::to_boolean(message) {
        format!(": {}", js::to_string(message)?)
    } else {
        ".".to_owned()
    })
}

/// What an assertion was called with.
struct Given<'v> {
    this: &'v Value,
    arguments: &'v [Value],
}

impl<'v> Given<'v> {
    fn of(call: &Call<'v>) -> Self {
        Self {
            this: call.this,
            arguments: call.arguments,
        }
    }

    fn argument(&self, index: usize) -> &'v Value {
        self.arguments.get(index).unwrap_or(&Value::Undefined)
    }
}

/// Checks what was thrown for `throws` and `rejects`, whose arguments after the first say what
/// that should be.
fn expect_error(given: &Given<'_>, operator: &'static str, thrown: Option<Value>) -> Completion {
    let (mut expected, mut message) = (given.argument(1), given.argument(2).clone());
    let is_other = || {
        let kinds = "of type function or an instance of Error, RegExp, or Object";
        Err(errors::invalid_type("error", kinds, given.argument(1)))
    };
    if let Value::String(text) = expected {
        if given.arguments.len() == 3 {
            return is_other();
        }
        match &thrown {
            Some(actual) if is_object(actual) => {
                if js::is_strictly_equal(&get(actual, "message")?, expected) {
                    let message =
                        format!("The error message \"{text}\" is identical to the message.");
                    return Err(ambiguous(&message));
                }
            }
            Some(actual) if js::is_strictly_equal(actual, expected) => {
                let message = format!("The error \"{text}\" is identical to the message.");
                return Err(ambiguous(&message));
            }
            _ => {}
        }
        message = expected.clone();
        expected = &Value::Undefined;
    } else if !expected.is_nullish() && expected.as_object().is_none() {
        return is_other();
    }
    let Some(actual) = thrown else {
        let kind = kind_of(operator);
        let name = match is_named(expected)? {
            Some(name) => format!(" ({name})"),
            None => String::new(),
        };
        let message = format!("Missing expected {kind}{name}{}", ending(&message)?);
        let failure = Failure {
            actual: &Value::Undefined,
            expected,
            message: message.into(),
            operator: operator.into(),
        };
        return failure.fail(given.this, None);
    };
    if js::to_boolean(expected) {
        let check = Check {
            actual: &actual,
            expected,
            message,
            operator,
        };
        check_error(given.this, check)?;
    }
    Ok(Value::Undefined)
}

fn kind_of(operator: &str) -> &'static str {
    match operator {
        "rejects" | "doesNotReject" => "rejection",
        _ => "exception",
    }
}

/// Checks what was thrown for `doesNotThrow` and `doesNotReject`.
fn expect_no_error(given: &Given<'_>, operator: &'static str, thrown: Option<Value>) -> Completion {
    let Some(actual) = thrown else {
        return Ok(Value::Undefined);
    };
    let (expected, message) = match given.argument(1) {
        message @ Value::String(_) => (&Value::Undefined, message),
        expected => (expected, given.argument(2)),
    };
    let is_unwanted = if !js::to_boolean(expected) {
        true
    } else if !is_function(expected) && !is_regexp(expected) {
        let kinds = "of type function or an instance of RegExp";
        return Err(errors::invalid_type("expected", kinds, expected));
    } else if is_error_class(expected)? {
        js::instanceof_operator(&actual, expected)?
    } else {
        describe_mismatch(&actual, expected)?.is_none()
    };
    if !is_unwanted {
        return Err(Throw::new(actual));
    }
    let own = if actual.is_nullish() {
        Value::Undefined
    } else {
        get(&actual, "message")?
    };
    let message = format!(
        "Got unwanted {}{}\nActual message: \"{}\"",
        kind_of(operator),
        ending(message)?,
        js::to_string(&own)?
    );
    let failure = Failure {
        actual: &actual,
        expected,
        message: message.into(),
        operator: operator.into(),
    };
    failure.fail(given.this, None)
}

/// Waits for the promise of the first argument, and checks how it settled.
fn when_settled(call: &Call<'_>, check: fn(&Given<'_>, Option<Value>) -> Completion) -> Completion {
    let (this, arguments) = (call.this.clone(), call.arguments.to_vec());
    js::async_function_start(|own| async move {
        let given = Given {
            this: &this,
            arguments: &arguments,
        };
        let promise = promise_of(given.argument(0))?;
        let thrown = own.await_value(promise).await.err().map(Throw::into_value);
        Ok(check(&given, thrown)?)
    })
}

fn check_match(call: &Call<'_>, operator: &str, is_wanted: bool) -> Completion {
    let (text, pattern, message) = (call.borrowed(0), call.borrowed(1), call.borrowed(2));
    if !is_regexp(pattern) {
        return Err(errors::invalid_type(
            "regexp",
            "an instance of RegExp",
            pattern,
        ));
    }
    let is_text = matches!(text, Value::String(_));
    if is_text && matches(pattern, text)? == is_wanted {
        return Ok(Value::Undefined);
    }
    if is_instance(message, "Error")? {
        return Err(Throw::new(message.clone()));
    }
    let has_message = js::to_boolean(message);
    let shown = js::inspect(text);
    let message = if has_message {
        message.clone()
    } else if is_text {
        let start = if is_wanted {
            "The input did not match"
        } else {
            "The input was expected to not match"
        };
        let pattern = js::inspect(pattern);
        format!("{start} the regular expression {pattern}. Input:\n\n{shown}\n").into()
    } else {
        let kind = js::to_string(&js::typeof_operator(text))?;
        format!("The \"string\" argument must be of type string. Received type {kind} ({shown})")
            .into()
    };
    let failure = Failure {
        actual: text,
        expected: pattern,
        message,
        operator: operator.into(),
    };
    failure.fail(call.this, Some(!has_message))
}

fn if_error(call: &Call<'_>) -> Completion {
    let error = call.borrowed(0);
    if error.is_nullish() {
        return Ok(Value::Undefined);
    }
    let mut shown = None;
    if is_object(error)
        && let Value::String(message) = get(error, "message")?
    {
        let class = get(error, "constructor")?;
        shown = Some(if message.is_empty() && js::to_boolean(&class) {
            js::to_string(&get(&class, "name")?)?.to_string()
        } else {
            message.to_string()
        });
    }
    let shown = shown.unwrap_or_else(|| js::inspect(error));
    let failure = Failure {
        actual: error,
        expected: &Value::Null,
        message: format!("ifError got unwanted exception: {shown}").into(),
        operator: "ifError".into(),
    };
    failure.fail(call.this, Some(false))
}

const ASSERTIONS: &[(&str, u32, js::Code)] = &[
    ("fail", 5, fail),
    ("equal", 3, |call| compare(call, "==", are_loosely_equal)),
    ("notEqual", 3, |call| {
        compare(call, "!=", |a, b| not(are_loosely_equal(a, b)))
    }),
    ("deepEqual", 3, |call| {
        compare(call, "deepEqual", |a, b| are_equal(a, b, Mode::Loose))
    }),
    ("notDeepEqual", 3, |call| {
        compare(call, "notDeepEqual", |a, b| {
            not(are_equal(a, b, Mode::Loose))
        })
    }),
    ("deepStrictEqual", 3, |call| {
        compare(call, "deepStrictEqual", |a, b| {
            are_equal(a, b, Mode::Strict)
        })
    }),
    ("notDeepStrictEqual", 3, |call| {
        compare(call, "notDeepStrictEqual", |a, b| {
            not(are_equal(a, b, Mode::Strict))
        })
    }),
    ("strictEqual", 3, |call| {
        compare(call, "strictEqual", |a, b| Ok(js::same_value(a, b)))
    }),
    ("notStrictEqual", 3, |call| {
        compare(call, "notStrictEqual", |a, b| Ok(!js::same_value(a, b)))
    }),
    ("partialDeepStrictEqual", 3, |call| {
        compare(call, "partialDeepStrictEqual", |a, b| {
            are_equal(a, b, Mode::Partial)
        })
    }),
    ("match", 3, |call| check_match(call, "match", true)),
    ("doesNotMatch", 3, |call| {
        check_match(call, "doesNotMatch", false)
    }),
    ("throws", 1, |call| {
        expect_error(&Given::of(call), "throws", thrown_by(call.borrowed(0))?)
    }),
    ("rejects", 1, |call| {
        when_settled(call, |given, thrown| expect_error(given, "rejects", thrown))
    }),
    ("doesNotThrow", 1, |call| {
        expect_no_error(
            &Given::of(call),
            "doesNotThrow",
            thrown_by(call.borrowed(0))?,
        )
    }),
    ("doesNotReject", 1, |call| {
        when_settled(call, |given, thrown| {
            expect_no_error(given, "doesNotReject", thrown)
        })
    }),
    ("ifError", 1, if_error),
];

/// The names whose functions are others in strict mode.
const STRICT: &[(&str, &str)] = &[
    ("equal", "strictEqual"),
    ("deepEqual", "deepStrictEqual"),
    ("notEqual", "notStrictEqual"),
    ("notDeepEqual", "notDeepStrictEqual"),
];

/// Makes the functions of an object the strict ones.
fn make_strict(own: &Object) -> Completion<()> {
    let assertions = Value::from(assertions());
    for (name, strict) in STRICT {
        put(&own.into(), name, get(&assertions, strict)?)?;
    }
    Ok(())
}

/// The functions that every kind of `assert` has.
fn assertions() -> Object {
    crate::exports!({
        let own = Object::new();
        own.define_functions(ASSERTIONS);
        own
    })
}

/// `new Assert(options)`: an own set of assertions, with options.
fn construct(call: &Call<'_>) -> Completion {
    let Some(new_target) = call.new_target else {
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_CONSTRUCT_CALL_REQUIRED",
            "Class constructor Assert cannot be invoked without `new`",
        ));
    };
    let options = object([("strict", true.into())]);
    js::copy_data_properties(&options, call.borrowed(0), &[])?;
    let options = Value::from(options);
    let diff = get(&options, "diff")?;
    let is_known = |it: &str| js::is_strictly_equal(&diff, &Value::from(it));
    if !diff.is_undefined() && !is_known("simple") && !is_known("full") {
        let reason = "must be one of: 'simple', 'full'";
        return Err(errors::invalid_value("options.diff", &diff, reason));
    }
    let prototype = js::get_v_at(&new_target.into(), js::site!("prototype"))?;
    let own = Object::create(prototype.as_object().cloned());
    own.define_value("AssertionError", error::class()?, Attributes::ALL);
    let is_strict = js::to_boolean(&get(&options, "strict")?);
    let key = OPTIONS.with(Clone::clone);
    own.define_value(key, options, Attributes::NONE);
    if is_strict {
        make_strict(&own)?;
    }
    Ok(own.into())
}

/// `node:assert`.
fn make_exports() -> Completion<Object> {
    let assertions = Value::from(assertions());
    let (class, prototype) = js::native_class("Assert", 1, None, construct)?;
    js::copy_data_properties(&prototype, &assertions, &[])?;
    prototype.define_functions(&[("ok", 0, ok)]);

    let [assert, strict] = ["ok", "strict"].map(|name| js::native_method(name, 0, ok));
    let (Value::Object(own), Value::Object(strict_own)) = (&assert, &strict) else {
        unreachable!("functions are objects");
    };
    own.define_value("AssertionError", error::class()?, Attributes::ALL);
    own.define_value("CallTracker", calls::class()?, Attributes::ALL);
    own.define_value("ok", assert.clone(), Attributes::ALL);
    js::copy_data_properties(own, &assertions, &[])?;

    js::copy_data_properties(strict_own, &assert, &[])?;
    make_strict(strict_own)?;
    strict_own.define_value("Assert", &class, Attributes::ALL);
    own.define_value("strict", strict.clone(), Attributes::ALL);
    strict_own.define_value("strict", strict.clone(), Attributes::ALL);
    own.define_value("Assert", class, Attributes::ALL);
    Ok(own.clone())
}

fn exports_object() -> Completion<Object> {
    Ok(crate::exports!(make_exports()?))
}

/// `node:assert`.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(exports_object()?.into())
}

/// `node:assert/strict`.
pub fn strict(_: &Call<'_>) -> Completion {
    get(&exports_object()?.into(), "strict")
}
