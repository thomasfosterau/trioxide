//! `setTimeout` of streams and sessions: an event after some time in which nothing happened.

use trioxide_ecma::{self as js, Call, Completion, Value, ValueLink};

use super::state::{Session, Stream};
use crate::{
    access::{call, is, put},
    errors::{check_function, invalid_type, out_of_range},
    functions::closure,
    streams::emit,
};

fn refresh_timer(timer: &ValueLink) {
    let timer = timer.peek();
    if !timer.is_undefined() {
        js::refresh_host_timer(timer);
    }
}

impl Session {
    /// Something happened, so its timeout starts again.
    pub(crate) fn refresh(&self) {
        if !self.state.is_destroyed.get() {
            refresh_timer(&self.state.timer);
        }
    }

    /// Whether something large is on its way still, which may take long.
    fn is_busy(&self, write_queue: f64) -> bool {
        let state = &self.state;
        let count = state.sent_count.get();
        write_queue > 0.0
            && state.is_open.get()
            && state.sent_count_at_write.replace(count) != count
    }
}

impl Stream {
    /// The same for a stream, whose session isn't idle either.
    pub(crate) fn refresh(&self) -> Completion<()> {
        if is!(&self.object, "destroyed") {
            return Ok(());
        }
        refresh_timer(&self.state.timer);
        if let Some(session) = self.session()? {
            session.refresh();
        }
        Ok(())
    }
}

fn on_inactive(call: &Call<'_>) -> Completion {
    let [object] = call.values();
    if is!(object, "destroyed") {
        return Ok(Value::Undefined);
    }
    if let Some(stream) = Stream::of(object)? {
        let session = stream.session()?;
        if session.is_some_and(|it| it.is_busy(stream.state.write_queue.get())) {
            stream.refresh()?;
            return Ok(Value::Undefined);
        }
    } else if let Some(session) = Session::of(object)?
        && session.is_busy(session.state.write_queue.get())
    {
        session.refresh();
        return Ok(Value::Undefined);
    }
    emit!(object, "timeout")
}

/// Changes the timer of a stream or a session, whose old one stops.
fn put_timer(object: &Value, timer: Value) -> Completion<()> {
    let old = if let Some(stream) = Stream::of(object)? {
        let old = stream.state.timer.get();
        stream.state.link_value(|it| &it.timer, timer);
        old
    } else {
        let session = Session::this(object)?;
        let old = session.state.timer.get();
        session.state.link_value(|it| &it.timer, timer);
        old
    };
    if !old.is_undefined() {
        js::clear_host_timer(&old);
    }
    Ok(())
}

/// `setTimeout(delay, callback)`.
pub(super) fn set_timeout(call: &Call<'_>) -> Completion {
    let (object, delay, callback) = (call.this, call.borrowed(0), call.borrowed(1));
    if is!(object, "destroyed") {
        return Ok(object.clone());
    }
    put!(object, "timeout", delay.clone());
    let Value::Number(number) = delay else {
        return Err(invalid_type("msecs", "of type number", delay));
    };
    let number = number.get();
    if !(number >= 0.0 && number.is_finite()) {
        let range = "a non-negative finite number";
        return Err(out_of_range("msecs", range, delay));
    }
    put_timer(object, Value::Undefined)?;
    let has_callback = !callback.is_undefined();
    if has_callback {
        check_function(callback, "callback")?;
    }
    if number == 0.0 {
        if has_callback {
            let name = js::string!("timeout");
            call!(object, "removeListener", name, callback.clone());
        }
        return Ok(object.clone());
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "in range"
    )]
    let delay = number.clamp(1.0, f64::from(i32::MAX)) as u64;
    put_timer(
        object,
        js::set_host_timer(closure([object], on_inactive), delay),
    )?;
    if let Some(stream) = Stream::of(object)?
        && let Some(session) = stream.session()?
    {
        session.refresh();
    }
    if has_callback {
        call!(object, "once", js::string!("timeout"), callback.clone());
    }
    Ok(object.clone())
}
