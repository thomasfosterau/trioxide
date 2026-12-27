//! Short forms of what Node's modules do most with the objects of programs.

/// `object.name`.
macro_rules! get {
    ($object:expr, $name:literal) => {
        ::trioxide_ecma::get_v_at($object, ::trioxide_ecma::site!($name))?
    };
}

/// Whether `object.name` is true.
macro_rules! is {
    ($object:expr, $name:literal) => {
        ::trioxide_ecma::to_boolean(&$crate::access::get!($object, $name))
    };
}

/// `object.name = value`.
#[cfg(any(
    feature = "child_process",
    feature = "cluster",
    feature = "commonjs",
    feature = "credentials",
    feature = "duplexify",
    feature = "fs_streams",
    feature = "http1",
    feature = "ipc",
    feature = "process",
    feature = "tls",
    feature = "watch",
    feature = "web_transfer",
    feature = "worker_threads"
))]
macro_rules! put {
    ($object:expr, $name:literal, $value:expr) => {{
        let value = ::trioxide_ecma::Value::from($value);
        ::trioxide_ecma::put_value_at($object, ::trioxide_ecma::site!($name), value)?;
    }};
}

/// `object.name(…)`.
macro_rules! call {
    ($object:expr, $name:literal $(, $argument:expr)* $(,)?) => {
        ::trioxide_ecma::Method::member($object, ::trioxide_ecma::site!($name))?
            .call(&[$(::trioxide_ecma::Value::from($argument)),*], $name)?
    };
}

#[cfg(any(
    feature = "child_process",
    feature = "cluster",
    feature = "commonjs",
    feature = "credentials",
    feature = "duplexify",
    feature = "fs_streams",
    feature = "http1",
    feature = "ipc",
    feature = "process",
    feature = "tls",
    feature = "watch",
    feature = "web_transfer",
    feature = "worker_threads"
))]
pub(crate) use put;
pub(crate) use {call, get, is};
