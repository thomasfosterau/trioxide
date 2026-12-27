//! When the parts of a fetch happened, if the program has a timeline for it.

use std::cell::Cell;

use trioxide_ecma::{self as js, JsString, Value};

use crate::{common::object, optional::part};

/// "Fetch timing info".
#[derive(Default)]
pub(super) struct Timing {
    start: f64,
    redirect_start: Cell<f64>,
    redirect_end: Cell<f64>,
    post_redirect_start: Cell<f64>,
    request_start: Cell<f64>,
    response_start: Cell<f64>,
    is_connected: Cell<bool>,
    encoded_size: Cell<f64>,
    decoded_size: Cell<f64>,
}

fn mark() -> Value {
    part(&js::text!("markResourceTiming"))
}

impl Timing {
    /// For a fetch that starts now, if something can report it.
    pub(super) fn start() -> Option<Self> {
        if mark().is_undefined() {
            return None;
        }
        let start = js::now();
        Some(Self {
            start,
            post_redirect_start: Cell::new(start),
            ..Self::default()
        })
    }

    pub(super) fn redirect(&self) {
        let now = js::now();
        self.redirect_end.set(now);
        self.post_redirect_start.set(now);
        if self.redirect_start.get() == 0.0 {
            self.redirect_start.set(self.start);
        }
    }

    pub(super) fn start_request(&self) {
        self.is_connected.set(true);
        self.request_start.set(js::now());
    }

    pub(super) fn start_response(&self) {
        self.response_start.set(js::now());
    }

    pub(super) fn add_encoded(&self, length: usize) {
        self.encoded_size.update(|size| size + number(length));
    }

    pub(super) fn add_decoded(&self, length: usize) {
        self.decoded_size.update(|size| size + number(length));
    }

    /// Adds it to the timeline. Like undici it doesn't say how long it took to connect.
    pub(super) fn report(&self, url: JsString) {
        let time = self.post_redirect_start.get();
        let connection = if self.is_connected.get() {
            object([
                ("domainLookupStartTime", time.into()),
                ("domainLookupEndTime", time.into()),
                ("connectionStartTime", time.into()),
                ("connectionEndTime", time.into()),
                ("secureConnectionStartTime", time.into()),
                ("ALPNNegotiatedProtocol", Value::Undefined),
            ])
            .into()
        } else {
            Value::Null
        };
        let info = object([
            ("startTime", self.start.into()),
            ("redirectStartTime", self.redirect_start.get().into()),
            ("redirectEndTime", self.redirect_end.get().into()),
            ("postRedirectStartTime", time.into()),
            ("finalServiceWorkerStartTime", 0.into()),
            (
                "finalNetworkResponseStartTime",
                self.response_start.get().into(),
            ),
            (
                "finalNetworkRequestStartTime",
                self.request_start.get().into(),
            ),
            ("endTime", js::now().into()),
            ("encodedBodySize", self.encoded_size.get().into()),
            ("decodedBodySize", self.decoded_size.get().into()),
            ("finalConnectionTimingInfo", connection),
        ]);
        let arguments = [
            info.into(),
            url.into(),
            "fetch".into(),
            js::Realm::current().global(),
            "".into(),
        ];
        // It only fails if the program replaced what a timeline needs.
        let _marked = js::call(&mark(), &Value::Undefined, &arguments);
    }
}

#[expect(clippy::cast_precision_loss, reason = "bodies are shorter")]
const fn number(length: usize) -> f64 {
    length as f64
}
