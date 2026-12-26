//! `native:performance`: clocks, and what the event loop has done.

use trioxide_ecma::{
    self as js, Call, Completion, Value,
    clock::{SystemTime, UNIX_EPOCH},
};

/// `now()`: milliseconds since the program started.
pub fn now(_: &Call<'_>) -> Completion {
    Ok(js::now().into())
}

/// `time_origin()`: when the program started, in milliseconds since 1970.
pub fn time_origin(_: &Call<'_>) -> Completion {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let time = since.map_or(0.0, |since| since.as_secs_f64() * 1000.0);
    // Node's has microseconds.
    Ok((((time - js::now()) * 1000.0).round() / 1000.0).into())
}

/// `loop_times()`: a list of when the event loop started and ended, or -1, how long it was idle,
/// and how many turns, events and events it didn't wait for it had.
#[expect(clippy::cast_precision_loss, reason = "the counts are small")]
pub fn loop_times(_: &Call<'_>) -> Completion {
    let times = js::loop_times();
    let all = [
        times.start.unwrap_or(-1.0),
        times.exit.unwrap_or(-1.0),
        times.idle,
        times.turns as f64,
        times.events as f64,
        times.waiting_events as f64,
    ];
    Ok(js::create_array_from_list(all.map(Value::from)).into())
}
