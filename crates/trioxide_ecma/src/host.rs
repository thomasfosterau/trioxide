//! The host: what Node provides around the language. The event loop, timers, `console` and
//! the parts of `process` programs commonly use.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    io::Write as _,
    process::ExitCode,
    time::{Duration, Instant},
};

use rustc_hash::FxHashMap;

use crate::{
    Attributes, Call, Completion, Coroutine, Object, PrivateElement, PrivateName,
    StatementCompletion, Symbol, Throw, Value, call, create_array_from_list, error, get_v,
    inspect::{format, inspect},
    key,
    promise::{run_jobs, take_unhandled_rejection},
    realm::{Intrinsics, intrinsics},
    to_number, to_string,
};

/// Stack space for the program: enough for the deepest recursion calls may reach
/// (`function::MAX_DEPTH`). Only what is used is ever backed by memory.
const STACK_SIZE: usize = 1 << 30;

type Task = Box<dyn FnOnce() -> Completion>;

struct Timer {
    callback: Value,
    arguments: Vec<Value>,
    /// Milliseconds after the program started.
    due: u64,
    /// Among timers due at once, the first set goes first.
    order: u64,
    delay: u64,
    repeats: bool,
    /// Whether it keeps the program running.
    referenced: bool,
    object: Value,
}

#[derive(Default)]
struct EventLoop {
    timers: RefCell<FxHashMap<u64, Timer>>,
    immediates: RefCell<VecDeque<(u64, Task)>>,
    ticks: RefCell<VecDeque<Task>>,
    /// The time this turn of the loop started.
    now: Cell<u64>,
    next_id: Cell<u64>,
}

thread_local! {
    static LOOP: EventLoop = EventLoop::default();
    static START: Instant = Instant::now();
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static GROUP: RefCell<String> = const { RefCell::new(String::new()) };
    static COUNTS: RefCell<FxHashMap<String, u32>> = RefCell::default();
    static CLOCKS: RefCell<FxHashMap<String, Instant>> = RefCell::default();
    static TIMER_ID: PrivateName = PrivateName::new("timer");
}

/// Runs a program to its end: evaluates its modules, then its event loop.
pub fn run<F>(program: impl FnOnce(Coroutine) -> F + Send + 'static) -> ExitCode
where
    F: Future<Output = StatementCompletion<Value>> + 'static,
{
    let thread = std::thread::Builder::new()
        .stack_size(STACK_SIZE)
        .spawn(move || {
            START.with(|_| ());
            let finished = crate::async_function_start(program);
            run_event_loop();
            if let Ok(Value::Object(promise)) = finished
                && crate::promise::is_pending(&promise)
            {
                write_error("Warning: Detected unsettled top-level await");
                exit(13);
            }
            // Dropping the program's objects one by one would only take time.
            exit(exit_code());
        })
        .expect("a thread can be started");
    match thread.join() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(70),
    }
}

fn exit_code() -> i32 {
    let process = get_v(&(&intrinsics().global).into(), &key!("process")).unwrap_or_default();
    get_v(&process, &key!("exitCode"))
        .and_then(|code| crate::to_int32(&code))
        .unwrap_or(0)
}

fn exit(code: i32) -> ! {
    flush();
    std::process::exit(code)
}

/// Reports an error nothing caught, and stops the program as Node does.
pub(crate) fn report_uncaught(throw: &Throw) -> ! {
    let Throw(value) = throw;
    let is_error = matches!(value, Value::Object(object) if matches!(object.slots(), crate::builtins::Slots::Error));
    let shown = inspect(value);
    write_error(&if is_error {
        format!("Uncaught:\n{shown}\n\nCompiled with trioxide")
    } else {
        format!("Uncaught {shown}\n(Use an Error to see where it was thrown)")
    });
    exit(1)
}

fn write_error(text: &str) {
    flush();
    let _ = writeln!(std::io::stderr(), "{text}");
}

fn write_output(text: &str) {
    let is_long = OUTPUT.with_borrow_mut(|output| {
        output.extend_from_slice(text.as_bytes());
        output.len() > 1 << 14
    });
    if is_long {
        flush();
    }
}

fn flush() {
    OUTPUT.with_borrow_mut(|output| {
        let mut stdout = std::io::stdout().lock();
        let _ = stdout.write_all(output);
        let _ = stdout.flush();
        output.clear();
    });
}

/// Runs jobs and `process.nextTick` callbacks until there are none, then checks for unhandled
/// rejections.
fn run_microtasks() {
    loop {
        run_jobs();
        let Some(tick) = LOOP.with(|own| own.ticks.borrow_mut().pop_front()) else {
            break;
        };
        run_task(tick);
        while let Some(tick) = LOOP.with(|own| own.ticks.borrow_mut().pop_front()) {
            run_task(tick);
        }
    }
    if let Some(throw) = take_unhandled_rejection() {
        report_uncaught(&throw);
    }
}

fn run_task(task: Task) {
    if let Err(throw) = task() {
        report_uncaught(&throw);
    }
}

fn elapsed() -> u64 {
    START.with(|start| u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX))
}

fn run_event_loop() {
    run_microtasks();
    loop {
        LOOP.with(|own| own.now.set(elapsed()));
        while let Some(timer) = next_due_timer() {
            run_task(timer);
            run_microtasks();
        }
        let immediates = LOOP.with(|own| own.immediates.take());
        for (_, immediate) in immediates {
            run_task(immediate);
            run_microtasks();
        }
        let (has_immediates, next) = LOOP.with(|own| {
            let timers = own.timers.borrow();
            let next = timers
                .values()
                .any(|timer| timer.referenced)
                .then(|| timers.values().map(|timer| timer.due).min().unwrap_or(0));
            (!own.immediates.borrow().is_empty(), next)
        });
        if has_immediates {
            continue;
        }
        let Some(next) = next else {
            return;
        };
        let wait = next.saturating_sub(elapsed());
        if wait > 0 {
            flush();
            std::thread::sleep(Duration::from_millis(wait));
        }
    }
}

/// Takes the next timer that is due, or schedules it again if it repeats.
fn next_due_timer() -> Option<Task> {
    LOOP.with(|own| {
        let now = own.now.get();
        let mut timers = own.timers.borrow_mut();
        let id = *timers
            .iter()
            .filter(|(_, timer)| timer.due <= now)
            .min_by_key(|(_, timer)| (timer.due, timer.order))?
            .0;
        let timer = timers.get_mut(&id)?;
        let (callback, arguments, this) = (
            timer.callback.clone(),
            timer.arguments.clone(),
            timer.object.clone(),
        );
        if timer.repeats {
            timer.due = now + timer.delay;
            timer.order = next_id(own);
        } else {
            timers.remove(&id);
        }
        Some(Box::new(move || call(&callback, &this, &arguments)) as Task)
    })
}

fn next_id(event_loop: &EventLoop) -> u64 {
    let id = event_loop.next_id.get() + 1;
    event_loop.next_id.set(id);
    id
}

fn function_argument(call: &Call<'_>) -> Completion {
    let callback = call.argument(0);
    if callback.as_callable().is_none() {
        let error = error::type_error(&format!(
            "The \"callback\" argument must be of type function. Received {}",
            inspect(&callback)
        ));
        if let Throw(Value::Object(error)) = &error {
            error.define("code", "ERR_INVALID_ARG_TYPE".into(), Attributes::ALL);
        }
        return Err(error);
    }
    Ok(callback)
}

fn number(id: u64) -> Value {
    #[expect(clippy::cast_precision_loss, reason = "there are fewer timers")]
    let id = id as f64;
    id.into()
}

/// The object `setTimeout`, `setInterval` and `setImmediate` return.
fn timer_object(name: &str, id: u64) -> Object {
    thread_local!(static PROTOTYPES: RefCell<Vec<(String, Object)>> = const { RefCell::new(Vec::new()) });
    let prototype = PROTOTYPES.with_borrow_mut(|prototypes| {
        if let Some((_, prototype)) = prototypes.iter().find(|(own, _)| own == name) {
            return prototype.clone();
        }
        let prototype = Object::new();
        let constructor = crate::function::builtin_constructor(name, 0, |_| {
            Err(error::type_error("Illegal constructor"))
        });
        constructor.define("prototype", (&prototype).into(), Attributes::NONE);
        prototype.define("constructor", constructor.into(), Attributes::HIDDEN);
        prototype.methods(&[
            ("ref", 0, |call| reference(call, true)),
            ("unref", 0, |call| reference(call, false)),
            ("hasRef", 0, |call| {
                let id = timer_id(call.this);
                Ok(LOOP
                    .with(|own| {
                        own.timers
                            .borrow()
                            .get(&id)
                            .is_some_and(|timer| timer.referenced)
                    })
                    .into())
            }),
            ("refresh", 0, |call| {
                let id = timer_id(call.this);
                LOOP.with(|own| {
                    if let Some(timer) = own.timers.borrow_mut().get_mut(&id) {
                        timer.due = own.now.get() + timer.delay;
                        timer.order = next_id(own);
                    }
                });
                Ok(call.this.clone())
            }),
            ("close", 0, |call| {
                clear(call.this);
                Ok(call.this.clone())
            }),
        ]);
        prototype.symbol_method(Symbol::to_primitive(), 0, |call| {
            Ok(number(timer_id(call.this)))
        });
        prototype.symbol_method(Symbol::dispose(), 0, |call| {
            clear(call.this);
            Ok(Value::Undefined)
        });
        prototypes.push((name.into(), prototype.clone()));
        prototype
    });
    let object = Object::create(Some(prototype));
    TIMER_ID.with(|name| object.set_private_element(name, PrivateElement::Field(number(id))));
    object
}

fn reference(call: &Call<'_>, referenced: bool) -> Completion {
    let id = timer_id(call.this);
    LOOP.with(|own| {
        if let Some(timer) = own.timers.borrow_mut().get_mut(&id) {
            timer.referenced = referenced;
        }
    });
    Ok(call.this.clone())
}

/// The id of a timer object, or of a number made from one. 0 is no timer's.
fn timer_id(value: &Value) -> u64 {
    let id = match value {
        Value::Object(object) => match TIMER_ID.with(|name| object.private_element(name)) {
            Some(PrivateElement::Field(id)) => to_number(&id),
            _ => Ok(0.0),
        },
        value @ (Value::Number(_) | Value::String(_)) => to_number(value),
        _ => Ok(0.0),
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "saturates"
    )]
    let id = id.unwrap_or(0.0) as u64;
    id
}

fn clear(timer: &Value) {
    let id = timer_id(timer);
    LOOP.with(|own| {
        // Dropped after the borrow, since callbacks can own anything.
        let removed = own.timers.borrow_mut().remove(&id);
        own.immediates.borrow_mut().retain(|(own, _)| *own != id);
        drop(removed);
    });
}

fn set_timer(call: &Call<'_>, repeats: bool) -> Completion {
    let callback = function_argument(call)?;
    let delay = to_number(&call.argument(1))?;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "in range"
    )]
    let delay = if (1.0..=2_147_483_647.0).contains(&delay) {
        delay as u64
    } else {
        1
    };
    let id = LOOP.with(next_id);
    let object = Value::from(timer_object("Timeout", id));
    LOOP.with(|own| {
        own.timers.borrow_mut().insert(
            id,
            Timer {
                callback,
                arguments: call.arguments.get(2..).unwrap_or(&[]).to_vec(),
                due: own.now.get().max(elapsed()) + delay,
                order: id,
                delay,
                repeats,
                referenced: true,
                object: object.clone(),
            },
        );
    });
    Ok(object)
}

/// Defines the host's globals.
pub(crate) fn set_up(realm: &Intrinsics) {
    realm.global.methods(&[
        ("setTimeout", 2, |call| set_timer(call, false)),
        ("setInterval", 2, |call| set_timer(call, true)),
        ("setImmediate", 1, |call| {
            let callback = function_argument(call)?;
            let arguments = call.arguments[1..].to_vec();
            let id = LOOP.with(next_id);
            let object = Value::from(timer_object("Immediate", id));
            let this = object.clone();
            let task: Task = Box::new(move || self::call(&callback, &this, &arguments));
            LOOP.with(|own| own.immediates.borrow_mut().push_back((id, task)));
            Ok(object)
        }),
        ("clearTimeout", 1, clear_timer),
        ("clearInterval", 1, clear_timer),
        ("clearImmediate", 1, clear_timer),
    ]);
    set_up_console(realm);
    set_up_process(realm);
    let performance = Object::create(Some(realm.object_prototype.clone()));
    performance.methods(&[("now", 0, |_| {
        Ok((START.with(Instant::elapsed).as_secs_f64() * 1000.0).into())
    })]);
    performance.to_string_tag("Performance");
    realm.define_global("performance", performance.into());
}

fn clear_timer(call: &Call<'_>) -> Completion {
    clear(&call.argument(0));
    Ok(Value::Undefined)
}

/// A line of console output, indented by the open groups.
fn grouped(text: &str) -> String {
    GROUP.with_borrow(|indentation| {
        if indentation.is_empty() {
            format!("{text}\n")
        } else {
            let text = text.replace('\n', &format!("\n{indentation}"));
            format!("{indentation}{text}\n")
        }
    })
}

fn log(call: &Call<'_>) -> Completion {
    write_output(&grouped(&format(call.arguments)?));
    Ok(Value::Undefined)
}

fn log_error(call: &Call<'_>) -> Completion {
    write_error(grouped(&format(call.arguments)?).trim_end_matches('\n'));
    Ok(Value::Undefined)
}

fn label(call: &Call<'_>) -> Completion<String> {
    match call.argument(0) {
        Value::Undefined => Ok("default".into()),
        label => Ok(to_string(&label)?.to_string()),
    }
}

fn clock(call: &Call<'_>, stop: bool) -> Completion {
    let label = label(call)?;
    let started = CLOCKS.with_borrow_mut(|clocks| {
        if stop {
            clocks.remove(&label)
        } else {
            clocks.get(&label).copied()
        }
    });
    if let Some(started) = started {
        let milliseconds = started.elapsed().as_secs_f64() * 1000.0;
        write_output(&grouped(&format!("{label}: {milliseconds:.3}ms")));
    }
    Ok(Value::Undefined)
}

fn set_up_console(realm: &Intrinsics) {
    let console = Object::create(Some(realm.object_prototype.clone()));
    console.methods(&[
        ("log", 0, log),
        ("info", 0, log),
        ("debug", 0, log),
        ("error", 0, log_error),
        ("warn", 0, log_error),
        ("trace", 0, |call| {
            write_error(&grouped(&format!("Trace: {}", format(call.arguments)?)));
            Ok(Value::Undefined)
        }),
        ("dir", 0, |call| {
            write_output(&grouped(&inspect(&call.argument(0))));
            Ok(Value::Undefined)
        }),
        ("assert", 0, |call| {
            if !crate::to_boolean(&call.argument(0)) {
                let rest = call.arguments.get(1..).unwrap_or(&[]);
                write_error(&if rest.is_empty() {
                    "Assertion failed".into()
                } else {
                    format!("Assertion failed: {}", format(rest)?)
                });
            }
            Ok(Value::Undefined)
        }),
        ("group", 0, |call| {
            if !call.arguments.is_empty() {
                log(call)?;
            }
            GROUP.with_borrow_mut(|indentation| indentation.push_str("  "));
            Ok(Value::Undefined)
        }),
        ("groupEnd", 0, |_| {
            GROUP.with_borrow_mut(|indentation| {
                indentation.truncate(indentation.len().saturating_sub(2));
            });
            Ok(Value::Undefined)
        }),
        ("count", 0, |call| {
            let label = label(call)?;
            let count = COUNTS.with_borrow_mut(|counts| {
                let count = counts.entry(label.clone()).or_default();
                *count += 1;
                *count
            });
            write_output(&grouped(&format!("{label}: {count}")));
            Ok(Value::Undefined)
        }),
        ("countReset", 0, |call| {
            let label = label(call)?;
            COUNTS.with_borrow_mut(|counts| counts.remove(&label));
            Ok(Value::Undefined)
        }),
        ("time", 0, |call| {
            let label = label(call)?;
            CLOCKS.with_borrow_mut(|clocks| clocks.insert(label, Instant::now()));
            Ok(Value::Undefined)
        }),
        ("timeEnd", 0, |call| clock(call, true)),
        ("timeLog", 0, |call| clock(call, false)),
    ]);
    let grouped = get_v(&(&console).into(), &key!("group")).expect("just defined");
    console.define("groupCollapsed", grouped, Attributes::HIDDEN);
    console.to_string_tag("console");
    realm.define_global("console", console.into());
}

fn set_up_process(realm: &Intrinsics) {
    let process = Object::create(Some(realm.object_prototype.clone()));
    let all = Attributes::ALL;
    let arguments = std::env::args().map(Value::from);
    // The executable is both the runtime and the script.
    let program = std::env::args().next().map(Value::from);
    process.define(
        "argv",
        create_array_from_list(program.into_iter().chain(arguments)).into(),
        all,
    );
    let environment = Object::create(Some(realm.object_prototype.clone()));
    for (name, value) in std::env::vars() {
        environment.define(name.as_str(), value.into(), all);
    }
    process.define("env", environment.into(), all);
    process.define("exitCode", Value::Undefined, all);
    process.define("pid", std::process::id().into(), all);
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        os => os,
    };
    process.define("platform", platform.into(), all);
    process.methods(&[
        ("cwd", 0, |_| {
            let directory = std::env::current_dir().unwrap_or_default();
            Ok(directory.to_string_lossy().into_owned().into())
        }),
        ("exit", 1, |call| match call.argument(0) {
            Value::Undefined => exit(exit_code()),
            code => exit(crate::to_int32(&code)?),
        }),
        ("nextTick", 1, |call| {
            let callback = function_argument(call)?;
            let arguments = call.arguments[1..].to_vec();
            let task: Task = Box::new(move || self::call(&callback, &Value::Undefined, &arguments));
            LOOP.with(|own| own.ticks.borrow_mut().push_back(task));
            Ok(Value::Undefined)
        }),
        ("uptime", 0, |_| {
            Ok(START.with(Instant::elapsed).as_secs_f64().into())
        }),
    ]);
    let time = crate::function::builtin("hrtime", 1, |_| {
        let elapsed = START.with(Instant::elapsed);
        Ok(create_array_from_list([
            elapsed.as_secs_f64().floor().into(),
            elapsed.subsec_nanos().into(),
        ])
        .into())
    });
    time.methods(&[("bigint", 0, |_| {
        Ok(crate::BigInt::from(START.with(Instant::elapsed).as_nanos()).into())
    })]);
    process.define("hrtime", time.into(), Attributes::HIDDEN);
    let write: [(&str, crate::Code); 2] = [
        ("stdout", |call| {
            write_output(&to_string(&call.argument(0))?.to_string());
            Ok(true.into())
        }),
        ("stderr", |call| {
            flush();
            let text = to_string(&call.argument(0))?.to_string();
            let _ = std::io::stderr().write_all(text.as_bytes());
            Ok(true.into())
        }),
    ];
    for (name, code) in write {
        let stream = Object::create(Some(realm.object_prototype.clone()));
        stream.methods(&[("write", 1, code)]);
        stream.define("isTTY", false.into(), all);
        process.define(name, stream.into(), all);
    }
    process.to_string_tag("process");
    realm.define_global("process", process.into());
}
