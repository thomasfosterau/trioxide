//! The methods of buffers that read and write numbers: `readUInt16LE` and so on.

use trioxide_ecma::{self as js, Call, Code, Completion, Object, Throw, Value};

use super::{change_bytes, index, number, out_of_bounds, own_bytes};
use crate::errors;

/// Defines `readUInt8` and so on, which are also called `readUint8`.
pub(super) fn define(prototype: &Object) {
    macro_rules! integers {
        ($($name:literal $size:literal $signed:literal $big:literal,)*) => {
            prototype.define_functions(&[$(
                (concat!("read", $name), 0, read_integer::<$size, $signed, $big>),
                (concat!("write", $name), 1, write_integer::<$size, $signed, $big>),
            )*]);
        };
    }
    integers! {
        "UInt8" 1 false false,
        "UInt16LE" 2 false false,
        "UInt16BE" 2 false true,
        "UInt32LE" 4 false false,
        "UInt32BE" 4 false true,
        "Int8" 1 true false,
        "Int16LE" 2 true false,
        "Int16BE" 2 true true,
        "Int32LE" 4 true false,
        "Int32BE" 4 true true,
    }
    prototype.define_functions(&[
        ("readBigUInt64LE", 0, |call| read_big(call, false, false)),
        ("readBigUInt64BE", 0, |call| read_big(call, false, true)),
        ("readBigInt64LE", 0, |call| read_big(call, true, false)),
        ("readBigInt64BE", 0, |call| read_big(call, true, true)),
        ("writeBigUInt64LE", 1, |call| write_big(call, false, false)),
        ("writeBigUInt64BE", 1, |call| write_big(call, false, true)),
        ("writeBigInt64LE", 1, |call| write_big(call, true, false)),
        ("writeBigInt64BE", 1, |call| write_big(call, true, true)),
        ("readUIntLE", 2, |call| read_sized(call, false, false)),
        ("readUIntBE", 2, |call| read_sized(call, false, true)),
        ("readIntLE", 2, |call| read_sized(call, true, false)),
        ("readIntBE", 2, |call| read_sized(call, true, true)),
        ("writeUIntLE", 3, |call| write_sized(call, false, false)),
        ("writeUIntBE", 3, |call| write_sized(call, false, true)),
        ("writeIntLE", 3, |call| write_sized(call, true, false)),
        ("writeIntBE", 3, |call| write_sized(call, true, true)),
    ]);
    // Node writes these once for each order, and their names tell which.
    let floats: [(&str, &str, u32, Code); 8] = [
        ("readFloatLE", "readFloatForwards", 0, |call| {
            Ok(f64::from(f32::from_le_bytes(read(call, false)?)).into())
        }),
        ("readFloatBE", "readFloatBackwards", 0, |call| {
            Ok(f64::from(f32::from_le_bytes(read(call, true)?)).into())
        }),
        ("readDoubleLE", "readDoubleForwards", 0, |call| {
            Ok(f64::from_le_bytes(read(call, false)?).into())
        }),
        ("readDoubleBE", "readDoubleBackwards", 0, |call| {
            Ok(f64::from_le_bytes(read(call, true)?).into())
        }),
        ("writeFloatLE", "writeFloatForwards", 1, |call| {
            write_float(call, false)
        }),
        ("writeFloatBE", "writeFloatBackwards", 1, |call| {
            write_float(call, true)
        }),
        ("writeDoubleLE", "writeDoubleForwards", 1, |call| {
            write_double(call, false)
        }),
        ("writeDoubleBE", "writeDoubleBackwards", 1, |call| {
            write_double(call, true)
        }),
    ];
    for (name, own_name, length, code) in floats {
        let method = js::native_method(own_name, length, code);
        prototype.define_value(name, method, js::Attributes::ALL);
    }
    alias(prototype);
}

/// Defines `readUint8`, the same function as `readUInt8`, and so on.
fn alias(prototype: &Object) {
    let prototype_value = prototype.into();
    for kind in ["", "8", "16", "32", "Big64"] {
        for order in ["LE", "BE"] {
            for action in ["read", "write"] {
                let (big, size) = match kind {
                    "Big64" => ("Big", "64"),
                    size => ("", size),
                };
                let order = if size == "8" { "" } else { order };
                let name = format!("{action}{big}UInt{size}{order}");
                if let Ok(method) = js::get_v(&prototype_value, &name.as_str().into()) {
                    let name = format!("{action}{big}Uint{size}{order}");
                    prototype.define_value(name.as_str(), method, js::Attributes::ALL);
                }
            }
        }
    }
}

/// An offset, which has to be a Number, that `undefined` stands for 0 in.
#[inline]
fn offset(value: &Value) -> Completion<f64> {
    match value {
        Value::Number(offset) => Ok(offset.get()),
        Value::Undefined => Ok(0.0),
        value => Err(errors::invalid_type("offset", "of type number", value)),
    }
}

/// Where `size` bytes from an offset on are among `length`.
#[inline]
fn place(offset: f64, size: usize, length: usize) -> Option<std::ops::Range<usize>> {
    let start = index(offset);
    #[expect(clippy::float_cmp, reason = "other numbers change")]
    let is_exact = number(start) == offset;
    (is_exact && start <= length && size <= length - start).then(|| start..start + size)
}

/// Whether a number has nothing after its point, which holds for infinity too.
#[expect(clippy::float_cmp, reason = "whole numbers don't change")]
fn is_whole(number: f64) -> bool {
    number.floor() == number
}

/// Why there aren't `size` bytes from an offset on.
#[cold]
fn misplaced(offset: f64, size: usize, length: usize) -> Throw {
    if !is_whole(offset) {
        return errors::out_of_range("offset", "an integer", &offset.into());
    }
    if length < size {
        return out_of_bounds(None);
    }
    let range = format!(">= 0 and <= {}", length - size);
    errors::out_of_range("offset", &range, &offset.into())
}

/// The bytes that start at the offset in the first argument, from the lowest to the highest.
#[inline]
fn read<const N: usize>(call: &Call<'_>, is_big: bool) -> Completion<[u8; N]> {
    let offset = offset(call.borrowed(0))?;
    own_bytes(call, |bytes| {
        let found = place(offset, N, bytes.len());
        let found: Option<[u8; N]> = found.and_then(|it| bytes[it].try_into().ok());
        let mut found = found.ok_or_else(|| misplaced(offset, N, bytes.len()))?;
        if is_big {
            found.reverse();
        }
        Ok(found)
    })?
}

/// Writes bytes at an offset, given from the lowest to the highest. Returns where they end.
#[inline]
fn write<const N: usize>(
    call: &Call<'_>,
    offset: f64,
    mut value: [u8; N],
    is_big: bool,
) -> Completion {
    if is_big {
        value.reverse();
    }
    write_part(call, offset, &value)
}

#[inline]
fn write_part(call: &Call<'_>, offset: f64, value: &[u8]) -> Completion {
    change_bytes(call, |bytes| {
        let Some(place) = place(offset, value.len(), bytes.len()) else {
            return Err(misplaced(offset, value.len(), bytes.len()));
        };
        let end = place.end;
        bytes[place].copy_from_slice(value);
        Ok(end.into())
    })?
}

/// The integer of up to six bytes that these are, from the lowest to the highest.
#[inline]
#[expect(clippy::cast_precision_loss, reason = "it has at most 48 bits")]
fn integer(bytes: &[u8], is_signed: bool) -> f64 {
    let mut all = [0; 8];
    all[..bytes.len()].copy_from_slice(bytes);
    let value = i64::from_le_bytes(all);
    let unused = 64 - 8 * bytes.len();
    if is_signed {
        (value << unused >> unused) as f64
    } else {
        value as f64
    }
}

fn read_integer<const N: usize, const SIGNED: bool, const BIG: bool>(
    call: &Call<'_>,
) -> Completion {
    Ok(integer(&read::<N>(call, BIG)?, SIGNED).into())
}

/// The least and the largest integer of `size` bytes, up to six.
#[inline]
fn limits(size: usize, is_signed: bool) -> (f64, f64) {
    #[expect(clippy::cast_precision_loss, reason = "it has at most 48 bits")]
    let count = (1_u64 << (8 * size)) as f64;
    if is_signed {
        (-count / 2.0, count / 2.0 - 1.0)
    } else {
        (0.0, count - 1.0)
    }
}

/// Why an integer doesn't fit in `size` bytes. `n` is what `BigInt`s end with.
#[cold]
fn too_large(value: &Value, size: usize, is_signed: bool, n: &str) -> Throw {
    let bits = 8 * size;
    let range = match (size, is_signed) {
        (0..=4, _) => {
            let (least, most) = limits(size, is_signed);
            format!(">= {least} and <= {most}")
        }
        (_, false) => format!(">= 0{n} and < 2{n} ** {bits}{n}"),
        (_, true) => {
            let bits = bits - 1;
            format!(">= -(2{n} ** {bits}{n}) and < 2{n} ** {bits}{n}")
        }
    };
    errors::out_of_range("value", &range, value)
}

/// The first argument as an integer of `size` bytes, from the lowest to the highest.
#[inline]
#[expect(clippy::cast_possible_truncation, reason = "it is in the range")]
fn checked_integer(value: f64, size: usize, is_signed: bool) -> Completion<[u8; 8]> {
    let (least, most) = limits(size, is_signed);
    if value > most || value < least {
        return Err(too_large(&value.into(), size, is_signed, ""));
    }
    Ok((value as i64).to_le_bytes())
}

fn write_integer<const N: usize, const SIGNED: bool, const BIG: bool>(
    call: &Call<'_>,
) -> Completion {
    let value = js::to_number(call.borrowed(0))?;
    // Node checks these in another order for single bytes.
    let early = if N == 1 {
        Some(offset(call.borrowed(1))?)
    } else {
        None
    };
    let bytes = checked_integer(value, N, SIGNED)?;
    let offset = early.map_or_else(|| offset(call.borrowed(1)), Ok)?;
    let mut own = [0; N];
    own.copy_from_slice(&bytes[..N]);
    write(call, offset, own, BIG)
}

/// The `byteLength` of `readUIntLE` and the like, which has to be from 1 to 6.
fn checked_size(value: &Value) -> Completion<usize> {
    let Value::Number(size) = value else {
        return Err(errors::invalid_type("byteLength", "of type number", value));
    };
    let size = size.get();
    if !is_whole(size) {
        return Err(errors::out_of_range("byteLength", "an integer", value));
    }
    if (1.0..=6.0).contains(&size) {
        return Ok(index(size));
    }
    Err(errors::out_of_range("byteLength", ">= 1 and <= 6", value))
}

fn read_sized(call: &Call<'_>, is_signed: bool, is_big: bool) -> Completion {
    if let value @ Value::Undefined = call.borrowed(0) {
        return Err(errors::invalid_type("offset", "of type number", value));
    }
    let size = checked_size(call.borrowed(1))?;
    let offset = offset(call.borrowed(0))?;
    own_bytes(call, |bytes| {
        let Some(place) = place(offset, size, bytes.len()) else {
            return Err(misplaced(offset, size, bytes.len()));
        };
        let mut own = [0; 6];
        let own = &mut own[..size];
        own.copy_from_slice(&bytes[place]);
        if is_big {
            own.reverse();
        }
        Ok(integer(own, is_signed).into())
    })?
}

fn write_sized(call: &Call<'_>, is_signed: bool, is_big: bool) -> Completion {
    let size = checked_size(call.borrowed(2))?;
    let value = js::to_number(call.borrowed(0))?;
    if size == 1 && !matches!(call.borrowed(1), Value::Number(_)) {
        return Err(errors::invalid_type(
            "offset",
            "of type number",
            call.borrowed(1),
        ));
    }
    let mut bytes = checked_integer(value, size, is_signed)?;
    let Value::Number(offset) = call.borrowed(1) else {
        return Err(errors::invalid_type(
            "offset",
            "of type number",
            call.borrowed(1),
        ));
    };
    let own = &mut bytes[..size];
    if is_big {
        own.reverse();
    }
    write_part(call, offset.get(), own)
}

fn read_big(call: &Call<'_>, is_signed: bool, is_big: bool) -> Completion {
    let bytes = read(call, is_big)?;
    Ok(if is_signed {
        js::BigInt::from(i64::from_le_bytes(bytes)).into()
    } else {
        js::BigInt::from(u64::from_le_bytes(bytes)).into()
    })
}

fn write_big(call: &Call<'_>, is_signed: bool, is_big: bool) -> Completion {
    let value = call.borrowed(0);
    let (least, most) = if is_signed {
        (i128::from(i64::MIN), i128::from(i64::MAX))
    } else {
        (0, i128::from(u64::MAX))
    };
    let Value::BigInt(own) = value else {
        // Other values are only compared with the limits before they're found not to be one.
        #[expect(clippy::cast_precision_loss, reason = "as such a comparison is")]
        let is_in_range = {
            let number = js::to_number(value)?;
            number.is_nan() || (number >= least as f64 && number <= most as f64)
        };
        if !is_in_range {
            return Err(too_large(value, 8, is_signed, "n"));
        }
        offset(call.borrowed(1))?;
        return Err(js::type_error(
            "Cannot mix BigInt and other types, use explicit conversions",
        ));
    };
    let is_in_range = if let Some(own) = own.small() {
        is_signed || own >= 0
    } else {
        let own = own.to_text(10).parse::<i128>();
        own.is_ok_and(|own| (least..=most).contains(&own))
    };
    if !is_in_range {
        return Err(too_large(value, 8, is_signed, "n"));
    }
    let offset = offset(call.borrowed(1))?;
    write(call, offset, own.low_bits().to_le_bytes(), is_big)
}

fn write_float(call: &Call<'_>, is_big: bool) -> Completion {
    let value = js::to_number(call.borrowed(0))?;
    let offset = offset(call.borrowed(1))?;
    #[expect(clippy::cast_possible_truncation, reason = "the type has fewer digits")]
    let value = value as f32;
    write(call, offset, value.to_le_bytes(), is_big)
}

fn write_double(call: &Call<'_>, is_big: bool) -> Completion {
    let value = js::to_number(call.borrowed(0))?;
    let offset = offset(call.borrowed(1))?;
    write(call, offset, value.to_le_bytes(), is_big)
}
