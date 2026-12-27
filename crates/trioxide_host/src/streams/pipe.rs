//! `readable.pipe(target)` and `unpipe`.

use trioxide_ecma::{
    self as js, Call, Completion, Cyclic, Header, Instance, Links, Value, ValueLink,
};

use super::{
    Readable, emit, fail, function_of, has_listeners, is_nullish, listen, not_a_stream,
    readable_of,
    state::{Flow, RareList},
    unlisten,
};

/// One stream that is piped into another.
struct Pipe {
    header: Header,
    source: ValueLink,
    target: ValueLink,
    /// The listener for `drain`, once the target was full.
    on_drain: ValueLink,
    /// The other listeners, in the order of [`At`].
    listeners: [ValueLink; 6],
}

/// Which listener.
#[derive(Clone, Copy)]
enum At {
    End,
    Data,
    Error,
    Close,
    Finish,
    Unpipe,
}

impl Cyclic for Pipe {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.value(&self.source);
        links.value(&self.target);
        links.value(&self.on_drain);
        self.listeners.iter().for_each(|it| links.value(it));
    }
}

type Piping = Instance<Pipe>;

/// A method of an array or a set that a state shows.
macro_rules! of_list {
    ($list:expr, $name:literal $(, $argument:expr)*) => {
        js::Method::member($list, js::site!($name))?.call(&[$(js::Value::clone(&$argument)),*], $name)
    };
}

/// The state of the stream that is read, which was one when `pipe` was called.
fn state_of(source: &Value) -> Completion<Readable> {
    readable_of!(source).ok_or_else(not_a_stream)
}

impl Pipe {
    fn listener(&self, at: At) -> Value {
        self.listeners[at as usize].get()
    }

    fn unpipe(this: &Piping) -> Completion<()> {
        let source = this.source.get();
        js::Method::member(&source, js::site!("unpipe"))?
            .call(&[this.target.get()], "source.unpipe")?;
        Ok(())
    }

    /// Stops reading until the target has room.
    fn wait_for_drain(this: &Piping) -> Completion<()> {
        let (source, target) = (this.source.get(), this.target.get());
        let state = state_of(&source)?;
        if is_nullish(state.await_drain_writers.peek()) {
            let set = js::evaluate_new(&js::host_global_at(js::site!("Set"))?, &[], "Set")?;
            state.link_value(|it| &it.await_drain_writers, set);
        }
        of_list!(&state.await_drain_writers.get(), "add", target)?;
        js::Method::member(&source, js::site!("pause"))?.call(&[], "source.pause")?;
        if !this.on_drain.peek().is_undefined() {
            return Ok(());
        }
        let on_drain = function_of(&js::key!("onDrain"), 0, this, |call| {
            let [pipe] = call.instances();
            Self::drained(pipe.instance())?;
            Ok(Value::Undefined)
        });
        this.link_value(|it| &it.on_drain, on_drain.clone());
        listen!(&target, "on", "drain", &on_drain);
        Ok(())
    }

    fn drained(this: &Piping) -> Completion<()> {
        let source = this.source.get();
        let full = state_of(&source)?.await_drain_writers.get();
        if !is_nullish(&full) {
            of_list!(&full, "delete", this.target.get())?;
            if js::to_boolean(&js::get_v_at(&full, js::site!("size"))?) {
                return Ok(());
            }
        }
        if has_listeners!(&source, "data") {
            js::Method::member(&source, js::site!("resume"))?.call(&[], "source.resume")?;
        }
        Ok(())
    }

    fn on_data(this: &Piping, chunk: Value) -> Completion<()> {
        let target = this.target.get();
        let result =
            js::Method::member(&target, js::site!("write"))?.call(&[chunk], "target.write")?;
        if js::is_strictly_equal(&result, false) {
            let pipes = RareList::array(&state_of(this.source.peek())?, |it| &it.pipes);
            if js::to_boolean(&of_list!(&pipes, "includes", target)?) {
                Self::wait_for_drain(this)?;
            }
        }
        Ok(())
    }

    fn on_error(this: &Piping, error: Value) -> Completion<()> {
        let target = this.target.get();
        Self::unpipe(this)?;
        unlisten!(&target, "error", &this.listener(At::Error));
        if has_listeners!(&target, "error") {
            return Ok(());
        }
        let mut own = js::get_v_at(&target, js::site!("_writableState"))?;
        if !js::to_boolean(&own) {
            own = js::get_v_at(&target, js::site!("_readableState"))?;
        }
        if js::to_boolean(&own) && !js::to_boolean(&js::get_v_at(&own, js::site!("errorEmitted"))?)
        {
            return fail(&target, error, false);
        }
        emit!(&target, "error", error)?;
        Ok(())
    }

    /// The target emitted `unpipe`, with the stream it was piped from and `{ hasUnpiped }`.
    fn on_unpipe(this: &Piping, from: &Value, info: &Value) -> Completion<()> {
        let (source, target) = (this.source.get(), this.target.get());
        if !js::is_strictly_equal(from, &source) {
            return Ok(());
        }
        if !is_nullish(info) {
            if js::to_boolean(&js::get_v_at(info, js::site!("hasUnpiped"))?) {
                return Ok(());
            }
            js::put_value(info, &js::key!("hasUnpiped"), true.into())?;
        }
        unlisten!(&target, "close", &this.listener(At::Close));
        unlisten!(&target, "finish", &this.listener(At::Finish));
        unlisten!(&target, "error", &this.listener(At::Error));
        unlisten!(&target, "unpipe", &this.listener(At::Unpipe));
        let on_drain = this.on_drain.get();
        if !on_drain.is_undefined() {
            unlisten!(&target, "drain", &on_drain);
        }
        unlisten!(&source, "end", &this.listener(At::End));
        unlisten!(&source, "data", &this.listener(At::Data));
        if !on_drain.is_undefined() {
            let full = state_of(&source)?.await_drain_writers.get();
            if !is_nullish(&full) && js::to_boolean(&of_list!(&full, "has", target)?) {
                Self::drained(this)?;
            }
        }
        Ok(())
    }
}

/// Makes one of a pipe's listeners, a function that calls `$code` with the pipe and its arguments.
macro_rules! listener {
    ($pipe:expr, $at:ident, $name:literal, $length:literal, $code:expr) => {{
        let listener = function_of(&js::key!($name), $length, $pipe, |call| {
            let [pipe] = call.instances();
            let code: fn(&Piping, &Call<'_>) -> Completion<()> = $code;
            code(pipe.instance(), call)?;
            Ok(Value::Undefined)
        });
        $pipe.link_value(|it| &it.listeners[At::$at as usize], listener.clone());
        listener
    }};
}

/// Whether a stream is one of the process's own, which others don't end.
fn is_standard(stream: &Value) -> Completion<bool> {
    // A program that never names it has none.
    let Ok(process) = js::host_global_at(js::site!("process")) else {
        return Ok(false);
    };
    if process.is_nullish() {
        return Ok(false);
    }
    Ok(
        js::is_strictly_equal(stream, &js::get_v_at(&process, js::site!("stdout"))?)
            || js::is_strictly_equal(stream, &js::get_v_at(&process, js::site!("stderr"))?),
    )
}

/// `readable.pipe(target, options)`.
pub(super) fn pipe(call: &Call<'_>) -> Completion {
    let (source, target, options) = (call.this, call.borrowed(0), call.borrowed(1));
    let state = state_of(source)?;
    of_list!(&RareList::array(&state, |it| &it.pipes), "push", target)?;
    let ends = is_nullish(options)
        || !js::is_strictly_equal(&js::get_v_at(options, js::site!("end"))?, false);
    let pipe = &Instance::new(Pipe {
        header: Header::new(),
        source: ValueLink::new(source.clone()),
        target: ValueLink::new(target.clone()),
        on_drain: ValueLink::default(),
        listeners: Default::default(),
    });
    let on_end = if ends && !is_standard(target)? {
        listener!(pipe, End, "onend", 0, |pipe, _| {
            js::Method::member(&pipe.target.get(), js::site!("end"))?
                .call(&[], "target.end")
                .map(drop)
        })
    } else {
        listener!(pipe, End, "unpipe", 0, |pipe, _| Pipe::unpipe(pipe))
    };
    if state.end_emitted.get() {
        js::next_tick(move || js::call(&on_end, &Value::Undefined, &[]));
    } else {
        listen!(source, "once", "end", &on_end);
    }
    let on_data = listener!(pipe, Data, "ondata", 1, |pipe, call| {
        Pipe::on_data(pipe, call.argument(0))
    });
    listen!(source, "on", "data", &on_data);
    let on_error = listener!(pipe, Error, "onerror", 1, |pipe, call| {
        Pipe::on_error(pipe, call.argument(0))
    });
    listen!(target, "prependListener", "error", &on_error);
    let on_close = listener!(pipe, Close, "onclose", 0, |pipe, _| {
        unlisten!(&pipe.target.get(), "finish", &pipe.listener(At::Finish));
        Pipe::unpipe(pipe)
    });
    let on_finish = listener!(pipe, Finish, "onfinish", 0, |pipe, _| {
        unlisten!(&pipe.target.get(), "close", &pipe.listener(At::Close));
        Pipe::unpipe(pipe)
    });
    listen!(target, "once", "close", &on_close);
    listen!(target, "once", "finish", &on_finish);
    let on_unpipe = listener!(pipe, Unpipe, "onunpipe", 2, |pipe, call| {
        Pipe::on_unpipe(pipe, call.borrowed(0), call.borrowed(1))
    });
    listen!(target, "on", "unpipe", &on_unpipe);
    emit!(target, "pipe", source.clone())?;
    let needs_drain = js::get_v_at(target, js::site!("writableNeedDrain"))?;
    if js::is_strictly_equal(&needs_drain, true) {
        Pipe::wait_for_drain(pipe)?;
    } else if state.flowing.get() != Flow::Flowing {
        js::Method::member(source, js::site!("resume"))?.call(&[], "source.resume")?;
    }
    Ok(target.clone())
}

/// `readable.unpipe(target)`, or from all without one.
pub(super) fn unpipe(call: &Call<'_>) -> Completion {
    let (source, target) = (call.this, call.borrowed(0));
    let state = state_of(source)?;
    let pipes = RareList::array(&state, |it| &it.pipes);
    let mut removed = js::iterable_to_list(&pipes, "pipes")?;
    if target.is_undefined() {
        let none = js::create_array_from_list([]);
        state.link_value(|it| it.pipes.link(), none.into());
    } else {
        let Some(at) = removed
            .iter()
            .position(|own| js::is_strictly_equal(own, target))
        else {
            return Ok(source.clone());
        };
        of_list!(&pipes, "splice", Value::from(at), Value::from(1))?;
        removed = vec![target.clone()];
    }
    if removed.is_empty() {
        return Ok(source.clone());
    }
    let left = js::get_v_at(
        &RareList::array(&state, |it| &it.pipes),
        js::site!("length"),
    )?;
    if js::is_strictly_equal(&left, 0.0) {
        js::Method::member(source, js::site!("pause"))?.call(&[], "source.pause")?;
    }
    for own in removed {
        let info = js::object_literal(js::literal![js::key!("hasUnpiped")], [false.into()]);
        emit!(&own, "unpipe", source.clone(), info.into())?;
    }
    Ok(source.clone())
}
