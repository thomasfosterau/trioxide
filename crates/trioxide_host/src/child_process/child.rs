//! `ChildProcess`, over the programs that [`crate::child`] starts.

use std::{cell::OnceCell, rc::Rc};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, Object, Symbol, Throw, Value,
};

use crate::{
    access::{call, get, is, put},
    child::{self, Limits, PIPE, Request},
    common::{closure, object},
    errors::{invalid_type, invalid_value},
    events, ipc, net,
    os::{name_of_error, name_of_signal, number_of_signal},
    streams::{Class, constructed_by},
    tcp,
};

/// The error of a call to the system, given its number.
pub(crate) fn numbered_error(number: i32, syscall: &str) -> Object {
    let code = name_of_error(number);
    let error = js::error_object(ErrorKind::Error, &format!("{syscall} {code}"));
    for (name, value) in [
        ("errno", Value::from(number)),
        ("code", code.into()),
        ("syscall", syscall.into()),
    ] {
        error.define_value(name, value, Attributes::ALL);
    }
    error
}

/// The number of a signal that is given by its name or its number.
pub(super) fn signal_number(signal: &Value) -> Completion<i32> {
    let found = match signal {
        Value::Number(_) => {
            let number = js::to_int32(signal)?;
            let is_whole = js::is_strictly_equal(signal, f64::from(number));
            (is_whole && name_of_signal(number).is_some()).then_some(number)
        }
        Value::String(name) => number_of_signal(&name.to_string().to_uppercase()),
        _ => None,
    };
    if let Some(number) = found {
        return Ok(number);
    }
    let message = format!("Unknown signal: {}", js::to_string(signal)?);
    let code = "ERR_UNKNOWN_SIGNAL";
    Err(js::coded_error(ErrorKind::Type, code, &message))
}

/// The list that a name for all three streams stands for.
pub(super) fn list_of_streams(name: &Value) -> Completion<Vec<Value>> {
    let known = ["ignore", "overlapped", "pipe"];
    if known.iter().any(|known| js::is_text(name, known)) {
        return Ok(vec![name.clone(); 3]);
    }
    if js::is_text(name, "inherit") {
        return Ok((0..3).map(Value::from).collect());
    }
    Err(invalid_value("stdio", name, "is invalid"))
}

/// What a descriptor of a program is.
struct Stream {
    descriptor: Option<i32>,
    /// The stream that has the descriptor.
    source: Option<Value>,
}

impl Stream {
    fn of(descriptor: Option<i32>) -> Self {
        Self {
            descriptor,
            source: None,
        }
    }
}

struct Streams {
    list: Vec<Stream>,
    /// Which of them is the channel.
    channel: Option<usize>,
}

impl Streams {
    fn read(stdio: &Value, is_sync: bool) -> Completion<Self> {
        let mut given = if matches!(stdio, Value::String(_)) {
            list_of_streams(stdio)?
        } else if js::is_array(stdio)? {
            js::create_list_from_array_like(stdio)?
        } else {
            return Err(invalid_value("stdio", stdio, "is invalid"));
        };
        given.resize(given.len().max(3), Value::Undefined);
        let mut streams = Self {
            list: Vec::with_capacity(given.len()),
            channel: None,
        };
        for (index, own) in given.iter().enumerate() {
            let stream = streams.read_one(index, own, is_sync)?;
            streams.list.extend(stream);
        }
        Ok(streams)
    }

    fn read_one(&mut self, index: usize, own: &Value, is_sync: bool) -> Completion<Option<Stream>> {
        let descriptor = match own {
            Value::Undefined | Value::Null if index < 3 => Some(PIPE),
            Value::Undefined | Value::Null => None,
            Value::Number(number) => Some(if number.get() < 0.0 {
                PIPE
            } else {
                js::to_int32(own)?
            }),
            Value::String(name) => match name.to_string().as_str() {
                "ignore" => None,
                "pipe" | "overlapped" => Some(PIPE),
                "inherit" => i32::try_from(index).ok(),
                "ipc" => {
                    self.take_channel(index, is_sync)?;
                    Some(PIPE)
                }
                _ => return no_input(own, is_sync),
            },
            _ => {
                if js::instanceof_operator(own, &net::socket()?.into())? {
                    let descriptor = net::socket::descriptor(own)?;
                    if descriptor != -1 {
                        return Ok(Some(Stream {
                            descriptor: Some(descriptor),
                            source: Some(own.clone()),
                        }));
                    }
                }
                let descriptor = get!(own, "fd");
                if !matches!(descriptor, Value::Number(_)) {
                    if js::viewed_part(own).is_some() {
                        return no_input(own, is_sync);
                    }
                    return Err(invalid_value("stdio", own, "is invalid"));
                }
                Some(js::to_int32(&descriptor)?)
            }
        };
        Ok(Some(Stream::of(descriptor)))
    }

    fn take_channel(&mut self, index: usize, is_sync: bool) -> Completion<()> {
        let error = |code, message| js::coded_error(ErrorKind::Error, code, message);
        if is_sync {
            let message = "IPC cannot be used with synchronous forks";
            return Err(error("ERR_IPC_SYNC_FORK", message));
        }
        if self.channel.replace(index).is_some() {
            let message = "Child process can have only one IPC pipe";
            return Err(error("ERR_IPC_ONE_PIPE", message));
        }
        Ok(())
    }

    fn descriptors(&self) -> Vec<Option<i32>> {
        self.list.iter().map(|own| own.descriptor).collect()
    }
}

/// Data as a stream, which as in Node is left out where a program is run to its end, so that it has
/// one descriptor less.
fn no_input(own: &Value, is_sync: bool) -> Completion<Option<Stream>> {
    if is_sync {
        return Ok(None);
    }
    let message = format!(
        "Asynchronous forks do not support Buffer, TypedArray, DataView or string input: {}",
        js::inspect(own)
    );
    let code = "ERR_INVALID_SYNC_FORK_INPUT";
    Err(js::coded_error(ErrorKind::Type, code, &message))
}

fn texts(list: &Value) -> Completion<Vec<String>> {
    let list = js::create_list_from_array_like(list)?;
    let texts = list.iter().map(|it| Ok(js::to_string(it)?.to_string()));
    texts.collect()
}

fn request(options: &Value, streams: &Streams) -> Completion<Request> {
    let number = |value: Value| {
        if value.is_nullish() {
            Ok(None)
        } else {
            js::to_uint32(&value).map(Some)
        }
    };
    let directory = get!(options, "cwd");
    let variables = texts(&get!(options, "envPairs"))?.into_iter();
    let variables = variables.filter_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        Some((name.to_owned(), value.to_owned()))
    });
    Ok(Request {
        file: js::to_string(&get!(options, "file"))?.to_string(),
        arguments: texts(&get!(options, "args"))?,
        variables: variables.collect(),
        directory: if directory.is_nullish() {
            None
        } else {
            Some(js::to_string(&directory)?.to_string())
        },
        descriptors: streams.descriptors(),
        is_detached: is!(options, "detached"),
        user: number(get!(options, "uid"))?,
        group: number(get!(options, "gid"))?,
    })
}

thread_local! {
    static ID: Symbol = Symbol::new(Some("kId".into()));
    static GIVEN_AWAY: Symbol = Symbol::new(Some("kGivenAway".into()));
}

/// The number of the program that a child has, while it runs.
fn id_of(child: &Value) -> Completion<Option<u32>> {
    let id = js::get_v(child, &ID.with(Clone::clone).into())?;
    Ok(if id.is_undefined() {
        None
    } else {
        Some(js::to_uint32(&id)?)
    })
}

fn set_hidden(object: &Value, key: Symbol, value: Value) {
    let hidden = Attributes {
        writable: true,
        configurable: true,
        ..Attributes::NONE
    };
    if let Value::Object(object) = object {
        object.define_value(key, value, hidden);
    }
}

fn set_id(child: &Value, id: Value) {
    set_hidden(child, ID.with(Clone::clone), id);
}

pub(super) fn class() -> Completion<Rc<Class>> {
    thread_local!(static CLASS: OnceCell<Rc<Class>> = const { OnceCell::new() });
    if let Some(class) = CLASS.with(|own| own.get().cloned()) {
        return Ok(class);
    }
    let parent = events::class()?;
    let (constructor, prototype) = js::native_class("ChildProcess", 0, Some(&parent), |call| {
        constructed_by(call, &*class()?, |child, _| start(child))
    })?;
    prototype.define_functions(&[
        ("spawn", 1, spawn),
        ("kill", 1, kill),
        ("ref", 0, |call| {
            if let Some(id) = id_of(call.this)? {
                child::reference(id, true);
            }
            Ok(Value::Undefined)
        }),
        ("unref", 0, |call| {
            if let Some(id) = id_of(call.this)? {
                child::reference(id, false);
            }
            Ok(Value::Undefined)
        }),
    ]);
    let dispose = js::native_method("[Symbol.dispose]", 0, |call| {
        if !is!(call.this, "killed") {
            call!(call.this, "kill");
        }
        Ok(Value::Undefined)
    });
    prototype.define_value(Symbol::dispose(), dispose, Attributes::ALL);
    let made = Rc::new(Class {
        constructor,
        prototype,
    });
    Ok(CLASS.with(|own| own.get_or_init(|| made).clone()))
}

fn start(child: &Value) -> Completion<()> {
    events::start(child, &Value::Undefined)?;
    put!(child, "_closesNeeded", 1);
    put!(child, "_closesGot", 0);
    put!(child, "connected", false);
    put!(child, "signalCode", Value::Null);
    put!(child, "exitCode", Value::Null);
    put!(child, "killed", false);
    put!(child, "spawnfile", Value::Null);
    set_id(child, Value::Undefined);
    Ok(())
}

/// Something of a child closed: a stream, its channel or the program itself.
fn close_one(child: &Value) -> Completion<()> {
    let count = js::to_number(&get!(child, "_closesGot"))? + 1.0;
    put!(child, "_closesGot", count);
    if js::is_strictly_equal(&get!(child, "_closesNeeded"), count) {
        let (code, signal) = (get!(child, "exitCode"), get!(child, "signalCode"));
        call!(child, "emit", "close", code, signal);
    }
    Ok(())
}

fn expect_closing(child: &Value, change: f64) -> Completion<()> {
    let count = js::to_number(&get!(child, "_closesNeeded"))? + change;
    put!(child, "_closesNeeded", count);
    Ok(())
}

/// A listener for when something of a child closes.
fn on_close(child: &Value) -> Value {
    closure("", [child], |call| {
        let [child] = call.values();
        close_one(child)?;
        Ok(Value::Undefined)
    })
}

fn streams_of(child: &Value) -> Completion<Vec<Value>> {
    let streams = get!(child, "stdio");
    if streams.is_nullish() {
        return Ok(Vec::new());
    }
    let mut streams = js::create_list_from_array_like(&streams)?;
    streams.retain(|stream| !stream.is_nullish());
    Ok(streams)
}

/// The errors that programs get as an event. The others are thrown.
const LATER: [&str; 5] = ["EACCES", "EAGAIN", "EMFILE", "ENFILE", "ENOENT"];

/// `spawn(options)`.
fn spawn(call: &Call<'_>) -> Completion {
    let (this, options) = (call.this, call.borrowed(0));
    if options.as_object().is_none_or(Object::is_callable) {
        return Err(invalid_type("options", "of type object", options));
    }
    let stdio = match get!(options, "stdio") {
        stdio if js::to_boolean(&stdio) => stdio,
        _ => "pipe".into(),
    };
    let streams = Streams::read(&stdio, false)?;
    check_serialization(&get!(options, "serialization"))?;
    if get!(options, "envPairs").is_nullish() {
        put!(options, "envPairs", js::create_array_from_list([]));
    }
    if let Some(channel) = streams.channel {
        let pairs = get!(options, "envPairs");
        let descriptor = format!("NODE_CHANNEL_FD={channel}");
        call!(
            &pairs,
            "push",
            descriptor,
            "NODE_CHANNEL_SERIALIZATION_MODE=json"
        );
    }
    let file = get!(options, "file");
    if !matches!(file, Value::String(_)) {
        return Err(invalid_type("options.file", "of type string", &file));
    }
    put!(this, "spawnfile", file);
    if get!(options, "args").is_nullish() {
        put!(options, "args", js::create_array_from_list([]));
    }
    let arguments = get!(options, "args");
    if !js::is_array(&arguments)? {
        let expected = "an instance of Array";
        return Err(invalid_type("options.args", expected, &arguments));
    }
    put!(this, "spawnargs", arguments);

    let result = child::spawn(request(options, &streams)?, || {
        closure("", [this], |call| {
            let [child] = call.values();
            on_exit(child, call.argument(0), call.borrowed(1))?;
            Ok(Value::Undefined)
        })
    });
    let failed = result.as_ref().err().copied().unwrap_or(0);
    let mut pipes = Vec::new();
    let own = this.clone();
    match result {
        Ok(started) => {
            set_id(this, started.id.into());
            let process = started.process.map(Value::from);
            put!(this, "pid", process.unwrap_or_default());
            pipes = started.pipes;
            js::next_tick(move || Ok(call!(&own, "emit", "spawn")));
        }
        Err(number) => {
            if !LATER.contains(&name_of_error(number)) {
                return Err(Throw::new(numbered_error(number, "spawn").into()));
            }
            put!(this, "pid", Value::Undefined);
            js::next_tick(move || {
                on_exit(&own, number.into(), &Value::Undefined)?;
                Ok(Value::Undefined)
            });
        }
    }
    open_streams(this, &streams, &pipes)?;
    Ok(failed.into())
}

fn check_serialization(name: &Value) -> Completion<()> {
    if name.is_undefined() || js::is_text(name, "json") {
        return Ok(());
    }
    if !js::is_text(name, "advanced") {
        let expected = "must be one of: undefined, 'json', 'advanced'";
        return Err(invalid_value("options.serialization", name, expected));
    }
    Err(js::coded_error(
        ErrorKind::Error,
        "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM",
        "Compiled programs only have the serialization 'json'",
    ))
}

/// Makes `stdio` and the channel of a child, given the own ends of its pipes.
fn open_streams(child: &Value, streams: &Streams, pipes: &[Option<i32>]) -> Completion<()> {
    let mut all = Vec::with_capacity(streams.list.len());
    for (index, own) in streams.list.iter().enumerate() {
        if streams.channel == Some(index) {
            expect_closing(child, 1.0)?;
            all.push(Value::Null);
            continue;
        }
        if let Some(source) = &own.source {
            // The other program reads it from now on.
            call!(source, "pause");
            net::socket::hold_reading(source)?;
            set_hidden(source, GIVEN_AWAY.with(Clone::clone), true.into());
        }
        if own.descriptor != Some(PIPE) {
            all.push(Value::Null);
            continue;
        }
        let handle = pipes
            .get(index)
            .copied()
            .flatten()
            .map(tcp::open_descriptor);
        let is_output = index > 0;
        let options = object([
            ("handle", handle.unwrap_or_default()),
            ("readable", is_output.into()),
            ("writable", true.into()),
        ]);
        let socket = js::evaluate_new(&net::socket()?.into(), &[options.into()], "Socket")?;
        if is_output {
            expect_closing(child, 1.0)?;
            call!(&socket, "on", "close", on_close(child));
        }
        all.push(socket);
    }
    let list = js::create_array_from_list(all.iter().cloned());
    put!(child, "stdio", list);
    let mut all = all.into_iter();
    put!(child, "stdin", all.next().unwrap_or_default());
    put!(child, "stdout", all.next().unwrap_or_default());
    put!(child, "stderr", all.next().unwrap_or_default());
    if let Some(channel) = streams.channel {
        match pipes.get(channel).copied().flatten() {
            Some(descriptor) => {
                ipc::set_up(child, descriptor, on_close(child))?;
            }
            None => expect_closing(child, -1.0)?,
        }
    }
    Ok(())
}

/// What happens when a program ended, or couldn't start: then the code is the number of an error.
fn on_exit(child: &Value, code: Value, signal: &Value) -> Completion<()> {
    set_id(child, Value::Undefined);
    let number = if code.is_undefined() {
        0
    } else {
        js::to_int32(&code)?
    };
    if js::to_boolean(signal) {
        let name = name_of_signal(js::to_int32(signal)?);
        put!(child, "signalCode", name.map_or(Value::Null, Value::from));
    } else {
        put!(child, "exitCode", code);
    }
    let input = get!(child, "stdin");
    if !input.is_nullish() {
        call!(&input, "destroy");
    }
    if number < 0 {
        let file = get!(child, "spawnfile");
        let has_file = js::to_boolean(&file);
        let syscall = if has_file {
            format!("spawn {}", js::to_string(&file)?)
        } else {
            "spawn".to_owned()
        };
        let error = numbered_error(number, &syscall);
        if has_file {
            error.define_value("path", file, Attributes::ALL);
        }
        let arguments = call!(&get!(child, "spawnargs"), "slice", 1);
        error.define_value("spawnargs", arguments, Attributes::ALL);
        for stream in streams_of(child)? {
            call!(&stream, "destroy");
        }
        call!(child, "emit", "error", error);
    } else {
        let (code, signal) = (get!(child, "exitCode"), get!(child, "signalCode"));
        call!(child, "emit", "exit", code, signal);
    }
    let own = child.clone();
    js::next_tick(move || {
        // Nothing may be left that the output of the program waits for.
        for stream in streams_of(&own)? {
            let is_given_away = js::get_v(&stream, &GIVEN_AWAY.with(Clone::clone).into())?;
            if is!(&stream, "readable") && !js::to_boolean(&is_given_away) {
                call!(&stream, "resume");
            }
        }
        Ok(Value::Undefined)
    });
    close_one(child)
}

/// `kill(signal)`.
fn kill(call: &Call<'_>) -> Completion {
    let this = call.this;
    let number = match call.borrowed(0) {
        Value::Undefined => signal_number(&"SIGTERM".into())?,
        signal if js::is_strictly_equal(signal, 0.0) => 0,
        signal => signal_number(signal)?,
    };
    let Some(id) = id_of(this)? else {
        return Ok(false.into());
    };
    let failed = child::kill(id, number);
    if failed == 0 {
        put!(this, "killed", true);
        return Ok(true.into());
    }
    match name_of_error(failed) {
        "EINVAL" | "ENOSYS" => return Err(Throw::new(numbered_error(failed, "kill").into())),
        "ESRCH" => {}
        _ => {
            call!(this, "emit", "error", numbered_error(failed, "kill"));
        }
    }
    Ok(false.into())
}

/// Runs a program to its end.
pub(super) fn run(options: &Value) -> Completion {
    let stdio = match get!(options, "stdio") {
        stdio if js::to_boolean(&stdio) => stdio,
        _ => "pipe".into(),
    };
    let mut streams = Streams::read(&stdio, true)?;
    let (input, encoding) = (get!(options, "input"), get!(options, "encoding"));
    let is_text = js::to_boolean(&encoding) && !js::is_text(&encoding, "buffer");
    let mut bytes = Vec::new();
    if js::to_boolean(&input) {
        if let Some(first) = streams.list.first_mut() {
            *first = Stream::of(Some(PIPE));
        }
        if matches!(input, Value::String(_)) {
            let class = js::host_global_at(js::site!("Buffer"))?;
            let own = if is_text {
                encoding.clone()
            } else {
                Value::Undefined
            };
            let made = call!(&class, "from", input, own);
            bytes = js::with_bytes(&made, <[u8]>::to_vec).unwrap_or_default();
        } else if js::viewed_part(&input).is_some() {
            bytes = js::with_bytes(&input, <[u8]>::to_vec).unwrap_or_default();
        } else {
            let expected = "of type string or an instance of Buffer, TypedArray, or DataView";
            return Err(invalid_type("options.stdio[0]", expected, &input));
        }
    }
    let timeout = get!(options, "timeout");
    let most = get!(options, "maxBuffer");
    let signal = get!(options, "killSignal");
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it's checked"
    )]
    let limits = Limits {
        input: bytes,
        timeout: if timeout.is_nullish() {
            0
        } else {
            js::to_number(&timeout)? as u64
        },
        size: if most.is_nullish() {
            f64::INFINITY
        } else {
            js::to_number(&most)?
        },
        signal: if signal.is_nullish() {
            signal_number(&"SIGTERM".into())?
        } else {
            js::to_int32(&signal)?
        },
    };
    let done = child::run(request(options, &streams)?, limits);
    let number_or_null = |number: Option<i32>| number.map_or(Value::Null, Value::from);
    let mut outputs = None;
    if let Some(all) = done.outputs {
        let mut shown = Vec::new();
        for output in all {
            let Some(output) = output else {
                shown.push(Value::Null);
                continue;
            };
            let output = crate::buffer::create(output);
            shown.push(if is_text {
                call!(&output, "toString", encoding.clone())
            } else {
                output
            });
        }
        outputs = Some(shown);
    }
    let file = get!(options, "file");
    let result = Object::new();
    let set = |name: &str, value: Value| {
        result.define_value(name, value, Attributes::ALL);
    };
    let error = done.error.map(|number| {
        let file = js::to_string(&file)?;
        Ok::<_, Throw>(numbered_error(number, &format!("spawnSync {file}")))
    });
    let error = error.transpose()?;
    if let Some(error) = &error {
        set("error", error.into());
    }
    set("status", number_or_null(done.code));
    let signal = done.signal.and_then(name_of_signal);
    set("signal", signal.map_or(Value::Null, Value::from));
    let list = outputs
        .as_ref()
        .map(|all| js::create_array_from_list(all.iter().cloned()));
    set("output", list.map_or(Value::Null, |list| (&list).into()));
    set("pid", done.process.into());
    let part = |index: usize| {
        let all = outputs.as_ref();
        all.and_then(|all| all.get(index))
            .cloned()
            .unwrap_or_default()
    };
    set("stdout", part(1));
    set("stderr", part(2));
    if let Some(error) = error {
        error.define_value("path", file, Attributes::ALL);
        let arguments = call!(&get!(options, "args"), "slice", 1);
        error.define_value("spawnargs", arguments, Attributes::ALL);
    }
    Ok(result.into())
}
