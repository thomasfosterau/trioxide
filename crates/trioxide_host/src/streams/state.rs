//! What streams keep for themselves: `_readableState` and `_writableState`.
//!
//! Programs can see these, and some change them, so they have the names that Node gives them.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

use trioxide_ecma::{
    self as js, Call, Completion, Cyclic, Face, Faced, FacedClass, Header, Instance, Links, Object,
    Value, ValueLink,
};

/// A part of a state: how JavaScript reads and assigns it.
trait Part: Default {
    fn read<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self) -> Value;
    fn write<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self, value: Value);
    fn trace(&self, _: &mut Links<'_, '_>) {}
}

impl Part for Cell<bool> {
    fn read<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self) -> Value {
        part(state).get().into()
    }

    fn write<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self, value: Value) {
        part(state).set(js::to_boolean(&value));
    }
}

impl Part for Cell<f64> {
    fn read<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self) -> Value {
        part(state).get().into()
    }

    fn write<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self, value: Value) {
        part(state).set(js::to_number(&value).unwrap_or(f64::NAN));
    }
}

impl Part for Cell<i32> {
    fn read<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self) -> Value {
        part(state).get().into()
    }

    fn write<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self, value: Value) {
        part(state).set(js::to_int32(&value).unwrap_or(0));
    }
}

impl Part for ValueLink {
    fn read<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self) -> Value {
        part(state).get()
    }

    fn write<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self, value: Value) {
        state.link_value(part, value);
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.value(self);
    }
}

/// Whether a readable stream gives its data by itself.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flow {
    /// Nothing has said.
    #[default]
    Unknown,
    Paused,
    Flowing,
}

impl Flow {
    pub(super) fn of(value: &Value) -> Self {
        match value {
            Value::Undefined | Value::Null => Self::Unknown,
            value if js::to_boolean(value) => Self::Flowing,
            _ => Self::Paused,
        }
    }

    pub(super) fn to_value(self) -> Value {
        match self {
            Self::Unknown => Value::Null,
            Self::Paused => false.into(),
            Self::Flowing => true.into(),
        }
    }
}

impl Part for Cell<Flow> {
    fn read<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self) -> Value {
        part(state).get().to_value()
    }

    fn write<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self, value: Value) {
        part(state).set(Flow::of(&value));
    }
}

/// An array that most streams never need, made when JavaScript first asks for it.
#[derive(Default)]
pub(crate) struct RareList(ValueLink);

impl RareList {
    pub(super) fn link(&self) -> &ValueLink {
        &self.0
    }

    pub(super) fn array<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self) -> Value {
        if part(state).0.peek().is_undefined() {
            let array = js::create_array_from_list([]);
            state.link_value(|it| &part(it).0, array.into());
        }
        part(state).0.get()
    }
}

impl Part for RareList {
    fn read<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self) -> Value {
        Self::array(state, part)
    }

    fn write<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self, value: Value) {
        state.link_value(|it| &part(it).0, value);
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.value(&self.0);
    }
}

/// What a stream has read. JavaScript gets a copy.
#[derive(Default)]
pub(crate) struct Chunks(pub(super) RefCell<VecDeque<Value>>);

impl Part for Chunks {
    fn read<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self) -> Value {
        let chunks: Vec<Value> = part(state).0.borrow().iter().cloned().collect();
        js::create_array_from_list(chunks).into()
    }

    fn write<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self, value: Value) {
        let chunks = js::create_list_from_array_like(&value).unwrap_or_default();
        for chunk in &chunks {
            state.note(chunk);
        }
        let _old = part(state).0.replace(chunks.into());
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        if links.is_visiting() {
            self.0.borrow().iter().for_each(|chunk| links.any(chunk));
        } else {
            // Dropped once the borrow has ended.
            let _old = self.0.take();
        }
    }
}

/// A chunk that waits to be written.
#[derive(Debug, Clone)]
pub(super) struct Pending {
    pub(super) chunk: Value,
    pub(super) encoding: Value,
    /// `undefined` if there is none.
    pub(super) callback: Value,
}

impl Pending {
    /// What `_writev` gets.
    pub(super) fn to_object(&self) -> Object {
        let callback = match &self.callback {
            Value::Undefined => js::native_function("nop", |_| Ok(Value::Undefined)),
            callback => callback.clone(),
        };
        let keys = js::literal![
            js::key!("chunk"),
            js::key!("encoding"),
            js::key!("callback")
        ];
        js::object_literal(keys, [self.chunk.clone(), self.encoding.clone(), callback])
    }

    fn of_object(value: &Value) -> Completion<Self> {
        Ok(Self {
            chunk: js::get_v_at(value, js::site!("chunk"))?,
            encoding: js::get_v_at(value, js::site!("encoding"))?,
            callback: js::get_v_at(value, js::site!("callback"))?,
        })
    }

    fn values(&self) -> [&Value; 3] {
        [&self.chunk, &self.encoding, &self.callback]
    }
}

/// The chunks that wait to be written. JavaScript gets a copy.
#[derive(Default)]
pub(crate) struct Buffered(pub(super) RefCell<VecDeque<Pending>>);

impl Buffered {
    pub(super) fn len(&self) -> usize {
        self.0.borrow().len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.borrow().is_empty()
    }
}

impl Part for Buffered {
    fn read<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self) -> Value {
        let all: Vec<Pending> = part(state).0.borrow().iter().cloned().collect();
        js::create_array_from_list(all.iter().map(|it| it.to_object().into())).into()
    }

    fn write<S: Cyclic>(state: &Instance<S>, part: impl Fn(&S) -> &Self, value: Value) {
        let all = js::create_list_from_array_like(&value).unwrap_or_default();
        let all: Completion<VecDeque<Pending>> = all.iter().map(Pending::of_object).collect();
        let all = all.unwrap_or_default();
        for value in all.iter().flat_map(Pending::values) {
            state.note(value);
        }
        let _old = part(state).0.replace(all);
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        if links.is_visiting() {
            let all = self.0.borrow();
            all.iter()
                .flat_map(Pending::values)
                .for_each(|value| links.any(value));
        } else {
            let _old = self.0.take();
        }
    }
}

/// What to call once the write that is under way is over.
#[derive(Debug, Default)]
pub(crate) enum Outstanding {
    /// There is no such write.
    #[default]
    None,
    /// `undefined` if there is nothing to call.
    One(Value),
    /// The callbacks of all that `_writev` got.
    Many(Vec<Value>),
}

impl Outstanding {
    pub(super) fn callbacks(&self) -> &[Value] {
        match self {
            Self::None => &[],
            Self::One(callback) => std::slice::from_ref(callback),
            Self::Many(callbacks) => callbacks,
        }
    }

    /// Calls them. The values that are `undefined` are for nothing.
    pub(super) fn call(&self, argument: &Value) -> Completion<()> {
        for callback in self.callbacks() {
            if !callback.is_undefined() {
                js::call(callback, &Value::Undefined, std::slice::from_ref(argument))?;
            }
        }
        Ok(())
    }

    fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::One(own), Self::One(other)) => js::is_strictly_equal(own, other),
            _ => false,
        }
    }
}

/// Values that JavaScript doesn't see.
#[derive(Default)]
pub(crate) struct Callbacks(pub(super) RefCell<Vec<Value>>);

/// Writes that finished at once and share a tick.
#[derive(Debug)]
pub(super) struct AfterWrite {
    pub(super) count: Cell<i32>,
    pub(super) callbacks: Outstanding,
}

/// The [`AfterWrite`] that other writes can still join.
#[derive(Debug, Default)]
pub(crate) struct Joinable(RefCell<Option<Rc<AfterWrite>>>);

impl Joinable {
    /// Adds a write to it, or gives back its callbacks if they are others.
    pub(super) fn join(&self, callbacks: Outstanding) -> Option<Outstanding> {
        if let Some(own) = &*self.0.borrow()
            && own.callbacks.is_same(&callbacks)
        {
            own.count.update(|count| count + 1);
            return None;
        }
        Some(callbacks)
    }

    pub(super) fn set(&self, own: &Rc<AfterWrite>) {
        let _old = self.0.replace(Some(own.clone()));
    }

    pub(super) fn leave(&self, own: &Rc<AfterWrite>) {
        if self
            .0
            .borrow()
            .as_ref()
            .is_some_and(|it| Rc::ptr_eq(it, own))
        {
            let _old = self.0.take();
        }
    }
}

/// Declares a state: its struct, and the class that JavaScript sees.
macro_rules! state {
    (
        $(#[$about:meta])*
        $name:ident as $class:literal, $objects:ident, $construct:expr;
        $($(#[$field_about:meta])* $field:ident $key:literal: $kind:ty,)*
        @hidden
        $($(#[$hidden_about:meta])* $hidden:ident: $hidden_kind:ty,)*
    ) => {
        $(#[$about])*
        #[derive(Default)]
        pub(crate) struct $name {
            header: Header,
            face: Face,
            $($(#[$field_about])* pub(crate) $field: $kind,)*
            $($(#[$hidden_about])* pub(crate) $hidden: $hidden_kind,)*
        }

        impl Cyclic for $name {
            fn header(&self) -> &Header {
                &self.header
            }

            fn trace(&self, links: &mut Links<'_, '_>) {
                links.face(&self.face);
                $(Part::trace(&self.$field, links);)*
                self.trace_hidden(links);
            }
        }

        thread_local! {
            pub(super) static $objects: FacedClass = FacedClass::of_struct(
                $class,
                2,
                js::Extends::Nothing,
                vec![$(js::key!($key)),*],
                $construct,
                |_| Ok(()),
            );
        }

        const _: () = {
            /// The positions of the fields.
            #[expect(non_camel_case_types, reason = "they are the names of fields")]
            enum At {
                $($field,)*
            }

            impl Faced for $name {
                fn face(&self) -> &Face {
                    &self.face
                }

                fn class(&self) -> &'static std::thread::LocalKey<FacedClass> {
                    &$objects
                }

                fn read(this: &Instance<Self>, field: usize) -> Value {
                    $(if field == At::$field as usize {
                        return Part::read(this, |it: &Self| &it.$field);
                    })*
                    Value::Undefined
                }

                fn position(&self, name: &[u8]) -> Option<usize> {
                    $(if name == $key.as_bytes() {
                        return Some(At::$field as usize);
                    })*
                    None
                }

                fn write(this: &Instance<Self>, field: usize, value: Value) -> Completion<()> {
                    $(if field == At::$field as usize {
                        Part::write(this, |it: &Self| &it.$field, value);
                        return Ok(());
                    })*
                    Ok(())
                }

                fn is_assigned(&self, _: usize) -> bool {
                    true
                }
            }
        };
    };
}

state! {
    /// `_readableState`.
    ReadableState as "ReadableState", READABLE_STATES, construct_readable;
    object_mode "objectMode": Cell<bool>,
    high_water_mark "highWaterMark": Cell<f64>,
    buffer "buffer": Chunks,
    length "length": Cell<f64>,
    pipes "pipes": RareList,
    flowing "flowing": Cell<Flow>,
    ended "ended": Cell<bool>,
    end_emitted "endEmitted": Cell<bool>,
    reading "reading": Cell<bool>,
    constructed "constructed": Cell<bool>,
    sync "sync": Cell<bool>,
    need_readable "needReadable": Cell<bool>,
    emitted_readable "emittedReadable": Cell<bool>,
    readable_listening "readableListening": Cell<bool>,
    resume_scheduled "resumeScheduled": Cell<bool>,
    reading_more "readingMore": Cell<bool>,
    data_emitted "dataEmitted": Cell<bool>,
    errored "errored": ValueLink,
    error_emitted "errorEmitted": Cell<bool>,
    destroyed "destroyed": Cell<bool>,
    closed "closed": Cell<bool>,
    close_emitted "closeEmitted": Cell<bool>,
    emit_close "emitClose": Cell<bool>,
    auto_destroy "autoDestroy": Cell<bool>,
    /// A `Set`, or `null` as long as `pipe` waits for none.
    await_drain_writers "awaitDrainWriters": ValueLink,
    is_paused "isPaused": Cell<bool>,
    decoder "decoder": ValueLink,
    encoding "encoding": ValueLink,
    readable "readable": Cell<bool>,
    @hidden
    /// Whether the next tick may emit `end`.
    is_ending: Cell<bool>,
    /// The callback of a transform's write that waits until something reads.
    transform_callback: ValueLink,
}

impl ReadableState {
    fn trace_hidden(&self, links: &mut Links<'_, '_>) {
        links.value(&self.transform_callback);
    }

    /// Forgets which of the streams that this one is piped to are full.
    pub(super) fn forget_writers(this: &Instance<Self>) {
        if !this.await_drain_writers.peek().is_null() {
            this.link_value(|it| &it.await_drain_writers, Value::Null);
        }
    }

    /// `new ReadableState(options, isDuplex)`.
    pub(super) fn create(options: &Value, is_duplex: bool) -> Completion<Instance<Self>> {
        let own = Self {
            object_mode: Cell::new(false),
            constructed: Cell::new(true),
            sync: Cell::new(true),
            emit_close: Cell::new(true),
            auto_destroy: Cell::new(true),
            readable: Cell::new(true),
            errored: ValueLink::new(Value::Null),
            await_drain_writers: ValueLink::new(Value::Null),
            decoder: ValueLink::new(Value::Null),
            encoding: ValueLink::new(Value::Null),
            ..Self::default()
        };
        if !js::to_boolean(options) {
            own.high_water_mark.set(default_mark(false));
            return Ok(Instance::new(own));
        }
        let is_set = |value: Completion| Ok(js::to_boolean(&value?));
        let object_mode = is_set(js::get_v_at(options, js::site!("objectMode")))?
            || is_duplex && is_set(js::get_v_at(options, js::site!("readableObjectMode")))?;
        own.object_mode.set(object_mode);
        let mut mark = js::get_v_at(options, js::site!("highWaterMark"))?;
        if is_duplex && is_nullish(&mark) {
            mark = js::get_v_at(options, js::site!("readableHighWaterMark"))?;
        }
        let name = if is_duplex {
            "options.readableHighWaterMark"
        } else {
            "options.highWaterMark"
        };
        own.high_water_mark
            .set(checked_mark(&mark, name, object_mode)?);
        let isnt_false = |value: Completion| Ok(!js::is_strictly_equal(&value?, false));
        own.emit_close
            .set(isnt_false(js::get_v_at(options, js::site!("emitClose")))?);
        own.auto_destroy
            .set(isnt_false(js::get_v_at(options, js::site!("autoDestroy")))?);
        let encoding = js::get_v_at(options, js::site!("encoding"))?;
        let own = Instance::new(own);
        if js::to_boolean(&encoding) {
            let decoder = crate::string_decoder::decoder(&encoding)?;
            own.link_value(|it| &it.decoder, decoder);
            own.link_value(|it| &it.encoding, encoding);
        }
        Ok(own)
    }

    /// `new ReadableState({ highWaterMark: mark }, false)` without allocating an options object.
    #[cfg(feature = "http1")]
    pub(super) fn create_with_mark(mark: &Value) -> Completion<Instance<Self>> {
        let high_water_mark = checked_mark(mark, "options.highWaterMark", false)?;
        Ok(Instance::new(Self {
            object_mode: Cell::new(false),
            constructed: Cell::new(true),
            sync: Cell::new(true),
            emit_close: Cell::new(true),
            auto_destroy: Cell::new(true),
            readable: Cell::new(true),
            high_water_mark: Cell::new(high_water_mark),
            errored: ValueLink::new(Value::Null),
            await_drain_writers: ValueLink::new(Value::Null),
            decoder: ValueLink::new(Value::Null),
            encoding: ValueLink::new(Value::Null),
            ..Self::default()
        }))
    }
}

state! {
    /// `_writableState`.
    WritableState as "WritableState", WRITABLE_STATES, construct_writable;
    object_mode "objectMode": Cell<bool>,
    high_water_mark "highWaterMark": Cell<f64>,
    final_called "finalCalled": Cell<bool>,
    need_drain "needDrain": Cell<bool>,
    ending "ending": Cell<bool>,
    ended "ended": Cell<bool>,
    finished "finished": Cell<bool>,
    prefinished "prefinished": Cell<bool>,
    destroyed "destroyed": Cell<bool>,
    decode_strings "decodeStrings": Cell<bool>,
    default_encoding "defaultEncoding": ValueLink,
    length "length": Cell<f64>,
    writing "writing": Cell<bool>,
    corked "corked": Cell<i32>,
    sync "sync": Cell<bool>,
    buffered "buffered": Buffered,
    constructed "constructed": Cell<bool>,
    pending_callbacks "pendingcb": Cell<i32>,
    errored "errored": ValueLink,
    error_emitted "errorEmitted": Cell<bool>,
    emit_close "emitClose": Cell<bool>,
    auto_destroy "autoDestroy": Cell<bool>,
    closed "closed": Cell<bool>,
    close_emitted "closeEmitted": Cell<bool>,
    writable "writable": Cell<bool>,
    @hidden
    is_flushing: Cell<bool>,
    outstanding: RefCell<Outstanding>,
    /// How much of `length` is being written.
    write_length: Cell<f64>,
    after_write: Joinable,
    /// What waits for the end of the stream.
    waiting: Callbacks,
}

impl WritableState {
    fn trace_hidden(&self, links: &mut Links<'_, '_>) {
        if links.is_visiting() {
            let outstanding = self.outstanding.borrow();
            let waiting = self.waiting.0.borrow();
            let callbacks = outstanding.callbacks().iter().chain(&*waiting);
            callbacks.for_each(|callback| links.any(callback));
        } else {
            let _old = (self.outstanding.take(), self.waiting.0.take());
        }
    }

    /// `new WritableState(options, isDuplex)`.
    pub(super) fn create(options: &Value, is_duplex: bool) -> Completion<Instance<Self>> {
        let own = Self {
            decode_strings: Cell::new(true),
            sync: Cell::new(true),
            constructed: Cell::new(true),
            emit_close: Cell::new(true),
            auto_destroy: Cell::new(true),
            writable: Cell::new(true),
            errored: ValueLink::new(Value::Null),
            default_encoding: ValueLink::new(js::string!("utf8")),
            ..Self::default()
        };
        if !js::to_boolean(options) {
            own.high_water_mark.set(default_mark(false));
            return Ok(Instance::new(own));
        }
        let is_set = |value: Completion| Ok(js::to_boolean(&value?));
        let object_mode = is_set(js::get_v_at(options, js::site!("objectMode")))?
            || is_duplex && is_set(js::get_v_at(options, js::site!("writableObjectMode")))?;
        own.object_mode.set(object_mode);
        let mut mark = js::get_v_at(options, js::site!("highWaterMark"))?;
        if is_duplex && is_nullish(&mark) {
            mark = js::get_v_at(options, js::site!("writableHighWaterMark"))?;
        }
        let name = if is_duplex {
            "options.writableHighWaterMark"
        } else {
            "options.highWaterMark"
        };
        own.high_water_mark
            .set(checked_mark(&mark, name, object_mode)?);
        let isnt_false = |value: Completion| Ok(!js::is_strictly_equal(&value?, false));
        own.decode_strings.set(isnt_false(js::get_v_at(
            options,
            js::site!("decodeStrings"),
        ))?);
        own.emit_close
            .set(isnt_false(js::get_v_at(options, js::site!("emitClose")))?);
        own.auto_destroy
            .set(isnt_false(js::get_v_at(options, js::site!("autoDestroy")))?);
        let encoding = js::get_v_at(options, js::site!("defaultEncoding"))?;
        let own = Instance::new(own);
        if js::to_boolean(&encoding) {
            own.link_value(|it| &it.default_encoding, encoding);
        }
        Ok(own)
    }
}

fn construct_readable(call: &Call<'_>) -> Completion {
    let state = ReadableState::create(call.borrowed(0), js::to_boolean(call.borrowed(1)))?;
    Ok(js::face(&state).into())
}

fn construct_writable(call: &Call<'_>) -> Completion {
    let state = WritableState::create(call.borrowed(0), js::to_boolean(call.borrowed(1)))?;
    Ok(js::face(&state).into())
}

fn is_nullish(value: &Value) -> bool {
    matches!(value, Value::Undefined | Value::Null)
}

thread_local! {
    static DEFAULT_MARK: Cell<f64> = const { Cell::new(65536.0) };
    static DEFAULT_OBJECT_MARK: Cell<f64> = const { Cell::new(16.0) };
}

/// How much streams buffer that don't say.
pub(super) fn default_mark(object_mode: bool) -> f64 {
    if object_mode {
        DEFAULT_OBJECT_MARK.get()
    } else {
        DEFAULT_MARK.get()
    }
}

pub(super) fn set_default_mark(object_mode: bool, mark: f64) {
    if object_mode {
        DEFAULT_OBJECT_MARK.set(mark);
    } else {
        DEFAULT_MARK.set(mark);
    }
}

fn checked_mark(mark: &Value, name: &str, object_mode: bool) -> Completion<f64> {
    match mark {
        Value::Undefined | Value::Null => Ok(default_mark(object_mode)),
        Value::Number(number) if js::is_integer(number.get()) && number.get() >= 0.0 => {
            Ok(number.get())
        }
        mark => Err(super::failures::wrong_mark(name, mark)),
    }
}
