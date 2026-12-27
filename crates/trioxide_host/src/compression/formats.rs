//! zlib's own formats in `node:zlib`.

use trioxide_ecma::{self as js, Completion, Value};

use super::{Flushes, Format, Made, option, optional_number};
use crate::{
    codec::{AnyCodec, Problem},
    deflate::{self, Settings, deflater, inflater},
    errors::invalid_type,
};

const FLUSHES: Flushes = Flushes {
    most: 5,
    usual: 0,
    finish: 4,
    full: 3,
};
const LEAST_WINDOW: u32 = 8;
const MOST_WINDOW: u32 = 15;

pub(super) fn check_level(level: &Value, name: &str) -> Completion<f64> {
    optional_number(level, name, -1.0, 9.0, -1.0)
}

pub(super) fn check_strategy(strategy: &Value, name: &str) -> Completion<f64> {
    optional_number(strategy, name, 0.0, 4.0, 0.0)
}

/// What the program says of each format.
struct Options {
    window_bits: i32,
    level: f64,
    memory: f64,
    strategy: f64,
    dictionary: Vec<u8>,
}

fn read(options: &Value, least: u32, has_own_window: bool) -> Completion<Options> {
    let bits = option(options, "windowBits")?;
    let window_bits = if has_own_window && !js::to_boolean(&bits) {
        // The data tells.
        0.0
    } else {
        let (least, most) = (f64::from(least), f64::from(MOST_WINDOW));
        optional_number(&bits, "options.windowBits", least, most, most)?
    };
    let level = check_level(&option(options, "level")?, "options.level")?;
    let memory = option(options, "memLevel")?;
    let memory = optional_number(&memory, "options.memLevel", 1.0, 9.0, 8.0)?;
    let strategy = check_strategy(&option(options, "strategy")?, "options.strategy")?;
    let dictionary = option(options, "dictionary")?;
    let bytes = js::with_bytes(&dictionary, <[u8]>::to_vec);
    if bytes.is_none() && !dictionary.is_undefined() {
        let expected = "an instance of Buffer, TypedArray, DataView, or ArrayBuffer";
        return Err(invalid_type("options.dictionary", expected, &dictionary));
    }
    Ok(Options {
        window_bits: js::to_int32(&window_bits.into())?,
        level,
        memory,
        strategy,
        dictionary: bytes.unwrap_or_default(),
    })
}

fn made(own: &Options, mode: u32, codec: Result<AnyCodec, Problem>) -> Completion<Made> {
    let made = Made::new(codec)?;
    Ok(made.with_settings(own.level, own.strategy, mode))
}

/// Compresses. `bits` is what the size of the window is in this format.
fn compressing(options: &Value, mode: u32, least: u32, bits: fn(i32) -> i32) -> Completion<Made> {
    let mut own = read(options, least, false)?;
    let settings = Settings {
        window_bits: bits(own.window_bits),
        level: js::to_int32(&own.level.into())?,
        memory: js::to_int32(&own.memory.into())?,
        strategy: js::to_int32(&own.strategy.into())?,
    };
    let dictionary = std::mem::take(&mut own.dictionary);
    made(&own, mode, deflater(settings, dictionary))
}

fn decompressing(options: &Value, mode: u32, format: deflate::Format) -> Completion<Made> {
    let mut own = read(options, LEAST_WINDOW, format != deflate::Format::Raw)?;
    let bits = u8::try_from(own.window_bits).unwrap_or(15);
    let dictionary = std::mem::take(&mut own.dictionary);
    made(&own, mode, inflater(format, bits, dictionary))
}

/// zlib has no raw windows of 256 bytes.
fn widen(options: &Value) -> Completion<()> {
    if js::is_strictly_equal(&option(options, "windowBits")?, 8.0) {
        js::put_value_at(options, js::site!("windowBits"), 9.into())?;
    }
    Ok(())
}

macro_rules! format {
    ($name:ident, $index:literal, |$options:ident| $create:expr) => {
        pub(super) struct $name;

        impl Format for $name {
            const NAME: &'static str = stringify!($name);
            const INDEX: usize = $index;
            const FLUSHES: Flushes = FLUSHES;

            fn create($options: &Value) -> Completion<Made> {
                $create
            }
        }
    };
}

format!(Deflate, 0, |options| compressing(options, 1, 8, |bits| {
    bits
}));
format!(Inflate, 1, |options| decompressing(
    options,
    2,
    deflate::Format::Zlib
));
format!(Gzip, 2, |options| compressing(options, 3, 9, |bits| bits
    + 16));
format!(Gunzip, 3, |options| decompressing(
    options,
    4,
    deflate::Format::Gzip
));
format!(DeflateRaw, 4, |options| {
    widen(options)?;
    compressing(options, 5, 8, |bits| -bits)
});
format!(InflateRaw, 5, |options| decompressing(
    options,
    6,
    deflate::Format::Raw
));
format!(Unzip, 6, |options| decompressing(
    options,
    7,
    deflate::Format::Unknown
));
