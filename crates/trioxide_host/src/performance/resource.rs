//! The entries of what `fetch` got (Resource Timing).

use std::cell::{Cell, RefCell};

use trioxide_ecma::{self as js, Attributes, Call, Code, Completion, Object, Value};

use super::{
    GETTER,
    entry::{Entry, More, create, entry_of},
    tell_full, timeline,
};
use crate::common::{get, illegal_constructor, invalid_this, name_interface};

/// What a response's head counts for.
const HEAD_SIZE: f64 = 300.0;

/// What such an entry has besides the other properties.
pub(super) struct Resource {
    /// The timing info of the Fetch Standard.
    info: Value,
    initiator: Value,
    cache_mode: Value,
    status: Value,
    delivery: Value,
}

struct Buffer {
    limit: Cell<usize>,
    /// The entries that there was no room for.
    waiting: RefCell<Vec<Value>>,
    is_full: Cell<bool>,
}

thread_local! {
    static BUFFER: Buffer = const {
        Buffer {
            limit: Cell::new(250),
            waiting: RefCell::new(Vec::new()),
            is_full: Cell::new(false),
        }
    };
}

pub(super) fn set_buffer_size(size: usize) {
    BUFFER.with(|buffer| buffer.limit.set(size));
}

fn this<'c>(call: &'c Call<'_>) -> Completion<(&'c Entry, &'c Resource)> {
    match entry_of(call.this) {
        Some(
            entry @ Entry {
                more: More::Resource(own),
                ..
            },
        ) => Ok((entry, own)),
        _ => Err(invalid_this("PerformanceResourceTiming")),
    }
}

fn info(call: &Call<'_>, name: &str) -> Completion {
    get(&this(call)?.1.info, name)
}

/// Of the connection, if there was one.
fn connection(call: &Call<'_>, name: &str) -> Completion {
    match info(call, "finalConnectionTimingInfo")? {
        info if info.is_nullish() => Ok(Value::Undefined),
        info => get(&info, name),
    }
}

/// The properties that it has more than other entries, as `toJSON` lists them.
const OWN: [(&str, Code); 19] = [
    ("initiatorType", |call| Ok(this(call)?.1.initiator.clone())),
    ("nextHopProtocol", |call| {
        connection(call, "ALPNNegotiatedProtocol")
    }),
    ("workerStart", |call| {
        info(call, "finalServiceWorkerStartTime")
    }),
    ("redirectStart", |call| info(call, "redirectStartTime")),
    ("redirectEnd", |call| info(call, "redirectEndTime")),
    ("fetchStart", |call| info(call, "postRedirectStartTime")),
    ("domainLookupStart", |call| {
        connection(call, "domainLookupStartTime")
    }),
    ("domainLookupEnd", |call| {
        connection(call, "domainLookupEndTime")
    }),
    ("connectStart", |call| {
        connection(call, "connectionStartTime")
    }),
    ("connectEnd", |call| connection(call, "connectionEndTime")),
    ("secureConnectionStart", |call| {
        connection(call, "secureConnectionStartTime")
    }),
    ("requestStart", |call| {
        info(call, "finalNetworkRequestStartTime")
    }),
    ("responseStart", |call| {
        info(call, "finalNetworkResponseStartTime")
    }),
    ("responseEnd", |call| info(call, "endTime")),
    ("transferSize", |call| {
        let own = this(call)?.1;
        if matches!(&own.cache_mode, Value::String(mode) if *mode == *"local") {
            return Ok(0.into());
        }
        let size = js::to_number(&get(&own.info, "encodedBodySize")?)?;
        Ok((size + HEAD_SIZE).into())
    }),
    ("encodedBodySize", |call| info(call, "encodedBodySize")),
    ("decodedBodySize", |call| info(call, "decodedBodySize")),
    ("deliveryType", |call| Ok(this(call)?.1.delivery.clone())),
    ("responseStatus", |call| Ok(this(call)?.1.status.clone())),
];

pub(super) fn make_class(entry: &Object) -> Completion<(Object, Object)> {
    let name = "PerformanceResourceTiming";
    let made = js::native_class(name, 0, Some(entry), |_| Err(illegal_constructor()))?;
    let prototype = &made.1;
    // Node's has these three itself.
    let shared: [(&str, Code); 3] = [
        ("name", |call| Ok(this(call)?.0.name.clone())),
        ("startTime", |call| Ok(this(call)?.0.start.into())),
        ("duration", |call| Ok(this(call)?.0.duration.into())),
    ];
    for (name, get) in shared {
        prototype.define_accessor(name, get, None, Attributes::CONFIGURABLE);
    }
    for (name, get) in OWN {
        prototype.define_accessor(name, get, None, GETTER);
    }
    prototype.define_functions(&[("toJSON", 0, |call| {
        this(call)?;
        let shown = Object::new();
        let own = OWN.iter().map(|(name, _)| *name);
        for name in ["name", "entryType", "startTime", "duration"]
            .into_iter()
            .chain(own)
        {
            shown.define_value(name, get(call.this, name)?, Attributes::ALL);
        }
        Ok(shown.into())
    })]);
    name_interface(prototype, name);
    Ok(made)
}

/// Adds the entries that wait, as far as the program makes room.
fn add_waiting(_: &Call<'_>) -> Completion {
    BUFFER.with(|own| {
        loop {
            let before = own.waiting.borrow().len();
            if before == 0 {
                break;
            }
            tell_full()?;
            let room = own
                .limit
                .get()
                .saturating_sub(timeline::buffered_resources());
            let kept: Vec<_> = {
                let mut waiting = own.waiting.borrow_mut();
                let count = room.min(waiting.len());
                waiting.drain(..count).collect()
            };
            for entry in kept {
                timeline::buffer("resource", entry);
            }
            // Without any room the rest is lost.
            if before <= own.waiting.borrow().len() {
                own.waiting.take();
            }
        }
        own.is_full.set(false);
        Ok(Value::Undefined)
    })
}

/// `markResourceTiming(info, url, initiatorType, global, cacheMode, bodyInfo, responseStatus,
/// deliveryType)`: adds an entry for what `fetch` got.
pub(super) fn mark_resource_timing(call: &Call<'_>) -> Completion {
    let info = call.argument(0);
    let start = js::to_number(&js::get_v_at(&info, js::site!("startTime"))?)?;
    let end = js::to_number(&js::get_v_at(&info, js::site!("endTime"))?)?;
    let delivery = match call.argument(7) {
        Value::Undefined => "".into(),
        delivery => delivery,
    };
    let entry = create(Entry {
        name: call.argument(1),
        kind: "resource".into(),
        start,
        duration: end - start,
        more: More::Resource(Box::new(Resource {
            info,
            initiator: call.argument(2),
            cache_mode: call.argument(4),
            status: call.argument(6),
            delivery,
        })),
    });
    timeline::enqueue("resource", &entry)?;
    BUFFER.with(|own| {
        if !own.is_full.get() && timeline::buffered_resources() < own.limit.get() {
            timeline::buffer("resource", entry.clone());
            return Ok(entry);
        }
        own.waiting.borrow_mut().push(entry.clone());
        if !own.is_full.replace(true) {
            timeline::soon(add_waiting)?;
        }
        Ok(entry)
    })
}
