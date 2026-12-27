//! What fails a test.

use trioxide_ecma::{self as js, Attributes, Completion, ErrorKind, Value};

use crate::common::get;

pub(super) const CANCELLED_BY_PARENT: &str = "cancelledByParent";
pub(super) const ABORTED: &str = "testAborted";
pub(super) const SUBTESTS_FAILED: &str = "subtestsFailed";
pub(super) const CODE_FAILURE: &str = "testCodeFailure";
pub(super) const TIMEOUT_FAILURE: &str = "testTimeoutFailure";
pub(super) const HOOK_FAILURE: &str = "hookFailed";

/// The failures that are about an error of the program's, which the reporters show instead.
pub(super) const FROM_PROGRAM: [&str; 4] = [
    CODE_FAILURE,
    HOOK_FAILURE,
    "uncaughtException",
    "unhandledRejection",
];

thread_local! {
    /// Marks the failures that are made here.
    static MARK: js::PrivateName = js::PrivateName::new("#failure");
}

/// `ERR_TEST_FAILURE`, for an error or for a reason in words.
pub(super) fn test_failure(error: &Value, kind: &str) -> Completion {
    let mut message = Value::Undefined;
    if !error.is_nullish() {
        message = get(error, "message")?;
    }
    if message.is_nullish() {
        message = error.clone();
    }
    let message = match &message {
        Value::String(message) => message.to_string(),
        other => js::inspect(other),
    };
    let failure = js::coded_error(ErrorKind::Error, "ERR_TEST_FAILURE", &message).into_value();
    if let Value::Object(object) = &failure {
        object.define_value("failureType", kind, Attributes::ALL);
        object.define_value("cause", error.clone(), Attributes::ALL);
        MARK.with(|mark| object.set_private_field(mark, true.into()));
    }
    Ok(failure)
}

/// Whether [`test_failure`] made an error.
pub(super) fn is_test_failure(error: &Value) -> bool {
    matches!(error, Value::Object(error)
        if MARK.with(|mark| error.private_field(mark)).is_some())
}
