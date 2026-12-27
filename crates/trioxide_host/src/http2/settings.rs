//! The settings of a session, as programs have them and as pairs of a number and a value.

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Value};

use super::{
    errors::{
        check_optional, check_optional_object, invalid_setting, packed_length,
        too_many_custom_settings,
    },
    protocol::{frame, session::Settings},
};
use crate::{
    access::{call, get, is},
    buffer,
    common::{self, process},
    errors::invalid_type,
    http1::entries,
};

const MOST_CUSTOM: usize = 10;
const UINT32: f64 = 4_294_967_295.0;

/// What a setting can be: on or off, or a number from one to another.
#[derive(Clone, Copy)]
enum Kind {
    Switch,
    Number(f64, f64),
}

/// The number, the name and the values of each setting.
const KNOWN: [(u16, &str, Kind); 7] = [
    (1, "headerTableSize", Kind::Number(0.0, UINT32)),
    (2, "enablePush", Kind::Switch),
    (3, "maxConcurrentStreams", Kind::Number(0.0, UINT32)),
    (4, "initialWindowSize", Kind::Number(0.0, 2_147_483_647.0)),
    (5, "maxFrameSize", Kind::Number(16384.0, 16_777_215.0)),
    (
        MAX_HEADER_LIST_SIZE,
        "maxHeaderListSize",
        Kind::Number(0.0, UINT32),
    ),
    (8, "enableConnectProtocol", Kind::Switch),
];
const MAX_HEADER_LIST_SIZE: u16 = 6;

/// `getDefaultSettings()`.
#[expect(clippy::unnecessary_wraps, reason = "as all functions")]
pub(super) fn default_settings(_: &Call<'_>) -> Completion {
    let settings = Object::create(None);
    let all: [(&str, Value); 9] = [
        ("headerTableSize", 4096.into()),
        ("enablePush", true.into()),
        ("initialWindowSize", 65535.into()),
        ("maxFrameSize", 16384.into()),
        ("maxConcurrentStreams", UINT32.into()),
        ("maxHeaderSize", 65535.into()),
        ("maxHeaderListSize", 65535.into()),
        ("enableConnectProtocol", false.into()),
        ("customSettings", Value::Undefined),
    ];
    for (name, value) in all {
        if !value.is_undefined() {
            settings.define_value(name, value, Attributes::ALL);
        }
    }
    Ok(settings.into())
}

fn check_range(name: &str, value: &Value, least: f64, most: f64) -> Completion<()> {
    let is_right = match value {
        Value::Undefined => true,
        Value::Number(number) => !(number.get() < least || number.get() > most),
        _ => false,
    };
    if is_right {
        return Ok(());
    }
    Err(invalid_setting(name, value, Some((least, most))))
}

/// Checks what a program says that its side allows.
pub(super) fn check_settings(settings: &Value) -> Completion<()> {
    if settings.is_undefined() {
        return Ok(());
    }
    let custom = get!(settings, "customSettings");
    check_optional(&custom, "customSettings", "an instance of Number")?;
    let custom = entries(&custom)?;
    if custom.len() > MOST_CUSTOM {
        return Err(too_many_custom_settings());
    }
    for (id, value) in custom {
        let number = |value: &Value| Ok(Value::from(js::to_number(value)?));
        check_range("customSettings:id", &number(&id.into())?, 0.0, 65535.0)?;
        check_range("customSettings:value", &number(&value)?, 0.0, UINT32)?;
    }
    for (_, name, kind) in KNOWN {
        if let Kind::Number(least, most) = kind {
            check_range(name, &common::get(settings, name)?, least, most)?;
        }
    }
    check_range(
        "maxHeaderSize",
        &get!(settings, "maxHeaderSize"),
        0.0,
        UINT32,
    )?;
    for (_, name, kind) in KNOWN {
        if let Kind::Switch = kind {
            let value = common::get(settings, name)?;
            if !matches!(value, Value::Undefined | Value::Boolean(_)) {
                return Err(invalid_setting(name, &value, None));
            }
        }
    }
    Ok(())
}

/// Checks and copies the option that says which of the other side's own settings to tell.
pub(crate) fn take_custom_ids(options: &Object) -> Completion<()> {
    let given = get!(&options.into(), "remoteCustomSettings");
    super::errors::check_optional_array(&given, "options.remoteCustomSettings")?;
    if !given.is_undefined() {
        let ids = js::create_list_from_array_like(&given)?;
        if ids.len() > MOST_CUSTOM {
            return Err(too_many_custom_settings());
        }
        let ids = js::create_array_from_list(ids);
        options.define_value("remoteCustomSettings", ids, Attributes::ALL);
    }
    Ok(())
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "in range"
)]
fn whole(number: f64) -> u32 {
    number as u32
}

/// The pairs of settings in the order in which they are sent.
pub(super) fn pairs_of(settings: &Value) -> Completion<Vec<(u16, u32)>> {
    let mut known = Vec::new();
    let mut others = Vec::new();
    let set = |pairs: &mut Vec<(u16, u32)>, id: u16, value: u32| match pairs
        .iter_mut()
        .find(|(own, _)| *own == id)
    {
        Some((_, own)) => *own = value,
        None => pairs.push((id, value)),
    };
    for (id, value) in entries(&get!(settings, "customSettings"))? {
        let Value::Number(number) = &value else {
            continue;
        };
        let id = Value::from(js::to_number(&id.into())?);
        let own = js::to_number(&id)?;
        if !(own > 0.0 && own <= 65535.0) {
            return Err(invalid_setting("Range Error", &id, Some((0.0, 65535.0))));
        }
        if !(number.get() > 0.0 && number.get() <= UINT32) {
            return Err(invalid_setting("Range Error", &value, Some((0.0, UINT32))));
        }
        #[expect(clippy::cast_possible_truncation, reason = "in range")]
        let own = whole(own) as u16;
        let is_known = KNOWN.iter().any(|(id, ..)| *id == own);
        let pairs = if is_known { &mut known } else { &mut others };
        set(pairs, own, whole(number.get()));
    }
    for (id, name, kind) in KNOWN {
        let mut value = common::get(settings, name)?;
        if id == MAX_HEADER_LIST_SIZE {
            let other = get!(settings, "maxHeaderSize");
            if !other.is_undefined() && !js::is_strictly_equal(&other, &value) {
                let text = "settings.maxHeaderSize overwrite settings.maxHeaderListSize";
                call!(&process()?, "emitWarning", text);
                value = other;
            }
        }
        match (kind, value) {
            (Kind::Switch, Value::Boolean(value)) => set(&mut known, id, value.get().into()),
            (Kind::Number(..), Value::Number(value)) => set(&mut known, id, whole(value.get())),
            _ => {}
        }
    }
    known.sort_by_key(|(id, _)| *id);
    known.extend(others);
    Ok(known)
}

fn put(settings: &Object, id: u16, value: u32) -> Completion<()> {
    let known = KNOWN.iter().find(|(own, ..)| *own == id);
    let Some((_, name, kind)) = known else {
        let mut custom = get!(&settings.into(), "customSettings");
        if custom.is_nullish() {
            custom = Object::new().into();
            settings.define_value("customSettings", custom.clone(), Attributes::ALL);
        }
        if let Value::Object(custom) = custom {
            custom.define_value(id.to_string().as_str(), value, Attributes::ALL);
        }
        return Ok(());
    };
    if id == MAX_HEADER_LIST_SIZE {
        settings.define_value("maxHeaderSize", value, Attributes::ALL);
    }
    let value = match kind {
        Kind::Switch => (value != 0).into(),
        Kind::Number(..) => Value::from(value),
    };
    settings.define_value(*name, value, Attributes::ALL);
    Ok(())
}

/// The settings of one side of a session. Of those that Node doesn't know it tells the ones in
/// `custom`, or all.
pub(super) fn object_of(settings: &Settings, custom: Option<&Value>) -> Completion {
    let object = Object::new();
    // Their order is that of Node's.
    for name in [
        "headerTableSize",
        "enablePush",
        "initialWindowSize",
        "maxFrameSize",
        "maxConcurrentStreams",
        "maxHeaderListSize",
        "maxHeaderSize",
        "enableConnectProtocol",
    ] {
        object.define_value(name, 0, Attributes::ALL);
    }
    let shown = match custom {
        Some(ids) => Some(js::create_list_from_array_like(ids)?),
        None => None,
    };
    for (id, value) in settings.pairs() {
        let is_shown = KNOWN.iter().any(|(own, ..)| *own == id)
            || shown.as_ref().is_none_or(|ids| {
                ids.iter()
                    .any(|it| js::is_strictly_equal(it, f64::from(id)))
            });
        if is_shown {
            put(&object, id, value)?;
        }
    }
    Ok(object.into())
}

/// `getPackedSettings(settings)`.
pub(super) fn packed_settings(call: &Call<'_>) -> Completion {
    let settings = call.borrowed(0);
    check_optional_object(settings, "settings")?;
    check_settings(settings)?;
    let own = Object::new();
    js::copy_data_properties(&own, settings, &[])?;
    let mut packed = Vec::new();
    frame::write_settings(&pairs_of(&own.into())?, &mut packed);
    Ok(buffer::create(packed))
}

/// `getUnpackedSettings(packed, options)`.
pub(super) fn unpacked_settings(call: &Call<'_>) -> Completion {
    let (packed, options) = (call.borrowed(0), call.borrowed(1));
    let array_buffer = js::host_global_at(js::site!("ArrayBuffer"))?;
    let is_view = js::to_boolean(&call!(&array_buffer, "isView", packed.clone()));
    if !is_view || get!(packed, "length").is_undefined() {
        let expected = "an instance of Buffer or TypedArray";
        return Err(invalid_type("buf", expected, packed));
    }
    let bytes = js::create_list_from_array_like(packed)?;
    if !bytes.len().is_multiple_of(6) {
        return Err(packed_length());
    }
    let settings = Object::new();
    for entry in bytes.chunks(6) {
        let mut number = 0_u64;
        for byte in entry {
            number = number << 8 | u64::from(js::to_uint32(byte)? & 0xff);
        }
        #[expect(clippy::cast_possible_truncation, reason = "a part of it")]
        put(&settings, (number >> 32) as u16, number as u32)?;
    }
    let settings = settings.into();
    if !options.is_nullish() && is!(options, "validate") {
        check_settings(&settings)?;
    }
    Ok(settings)
}
