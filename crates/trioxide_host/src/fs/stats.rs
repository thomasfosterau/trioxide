//! What `node:fs` says about files: `Stats`, `StatFs`, `Dirent` and the constants.

use std::{cell::OnceCell, fs::Metadata, time::UNIX_EPOCH};

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, PropertyKey, Symbol, Value};

use super::system;

/// What a file's metadata says, in the order `Stats` has it.
#[derive(Debug, Clone)]
pub(super) struct Stats {
    pub numbers: [u64; 10],
    /// Seconds and nanoseconds.
    pub times: [(i64, u32); 4],
}

const NUMBERS: [&str; 10] = [
    "dev", "mode", "nlink", "uid", "gid", "rdev", "blksize", "ino", "size", "blocks",
];
const TIMES: [&str; 4] = ["atime", "mtime", "ctime", "birthtime"];
const MILLISECONDS: [&str; 4] = ["atimeMs", "mtimeMs", "ctimeMs", "birthtimeMs"];
const NANOSECONDS: [&str; 4] = ["atimeNs", "mtimeNs", "ctimeNs", "birthtimeNs"];

/// The bits of a mode that say what a file is.
const TYPE: u32 = 0o170_000;
pub(super) const DIRECTORY: u32 = 0o040_000;
pub(super) const FILE: u32 = 0o100_000;
pub(super) const LINK: u32 = 0o120_000;
pub(super) const BLOCK_DEVICE: u32 = 0o060_000;
pub(super) const CHARACTER_DEVICE: u32 = 0o020_000;
pub(super) const PIPE: u32 = 0o010_000;
pub(super) const SOCKET: u32 = 0o140_000;

/// The `UV_DIRENT_…` of a directory and a link.
pub(super) const DIRECTORY_ENTRY: u32 = 2;
pub(super) const LINK_ENTRY: u32 = 3;

struct Classes {
    stats: Object,
    stats_prototype: Object,
    bigint_prototype: Object,
    statfs_prototype: Object,
    dirent: Object,
    dirent_prototype: Object,
    /// The key of the kind of a `Dirent`.
    kind: Symbol,
    keys: [Vec<PropertyKey>; 3],
}

thread_local! {
    static CLASSES: OnceCell<Classes> = const { OnceCell::new() };
}

fn classes<T>(read: impl FnOnce(&Classes) -> T) -> T {
    CLASSES.with(|own| read(own.get_or_init(make_classes)))
}

/// Each question about what a file is, with the bits of its mode and its `UV_DIRENT_…`.
macro_rules! questions {
    ($($name:literal $bits:ident $kind:literal;)*) => {
        const STATS_QUESTIONS: &[(&str, u32, js::Code)] = &[$(
            ($name, 0, |call| is_of(call, $bits)),
        )*];
        const DIRENT_QUESTIONS: &[(&str, u32, js::Code)] = &[$(
            ($name, 0, |call| is_entry(call, $kind)),
        )*];
        /// The `UV_DIRENT_…` of what is at a path.
        fn entry_kind(bits: u32) -> u32 {
            match bits {
                $($bits => $kind,)*
                _ => 0,
            }
        }
    };
}
questions! {
    "isDirectory" DIRECTORY 2;
    "isFile" FILE 1;
    "isBlockDevice" BLOCK_DEVICE 7;
    "isCharacterDevice" CHARACTER_DEVICE 6;
    "isSymbolicLink" LINK 3;
    "isFIFO" PIPE 4;
    "isSocket" SOCKET 5;
}

fn is_of(call: &Call<'_>, bits: u32) -> Completion {
    let mode = js::get_v_at(call.this, js::site!("mode"))?;
    let mode = js::to_number(&as_number(&mode)?)?;
    Ok((js::to_uint32(&mode.into())? & TYPE == bits).into())
}

fn is_entry(call: &Call<'_>, kind: u32) -> Completion {
    let own = js::get_v(call.this, &classes(|it| it.kind.clone()).into())?;
    Ok(js::is_strictly_equal(&own, &Value::from(kind)).into())
}

/// `Number(value)`.
fn as_number(value: &Value) -> Completion {
    Ok(match value {
        Value::BigInt(own) => own.to_string().parse().unwrap_or(f64::NAN).into(),
        value => js::to_number(value)?.into(),
    })
}

fn make_classes() -> Classes {
    let made = || -> Completion<Classes> {
        let (base, base_prototype) = js::native_class("StatsBase", 0, None, |call| {
            Ok(js::prototype_for(call, &Object::new())
                .map(|own| Object::create(Some(own)))?
                .into())
        })?;
        base_prototype.define_functions(STATS_QUESTIONS);
        let (stats, stats_prototype) = js::native_class("Stats", 14, Some(&base), construct_stats)?;
        let (_, bigint_prototype) =
            js::native_class("BigIntStats", 0, Some(&base), construct_stats)?;
        for prototype in [&stats_prototype, &bigint_prototype] {
            define_dates(prototype);
        }
        let (_, statfs_prototype) = js::native_class("StatFs", 1, None, construct_nothing)?;
        let (dirent, dirent_prototype) = js::native_class("Dirent", 3, None, construct_dirent)?;
        dirent_prototype.define_methods(DIRENT_QUESTIONS);
        Ok(Classes {
            stats,
            stats_prototype,
            bigint_prototype,
            statfs_prototype,
            dirent,
            dirent_prototype,
            kind: Symbol::new(Some("type".into())),
            keys: [&NUMBERS[..], &MILLISECONDS, &NANOSECONDS]
                .map(|names| names.iter().map(|&name| name.into()).collect()),
        })
    };
    made().expect("the classes they extend are there")
}

fn construct_nothing(_: &Call<'_>) -> Completion {
    Err(js::type_error("Illegal constructor"))
}

fn construct_stats(call: &Call<'_>) -> Completion {
    let prototype = classes(|it| it.stats_prototype.clone());
    let own = Object::create(Some(js::prototype_for(call, &prototype)?));
    for (index, name) in NUMBERS.iter().chain(&MILLISECONDS).enumerate() {
        own.define_value(*name, call.argument(index), Attributes::ALL);
    }
    Ok(own.into())
}

fn construct_dirent(call: &Call<'_>) -> Completion {
    if call.new_target.is_none() {
        return Err(js::type_error(
            "Class constructor Dirent cannot be invoked without 'new'",
        ));
    }
    let prototype = classes(|it| it.dirent_prototype.clone());
    let own = Object::create(Some(js::prototype_for(call, &prototype)?));
    fill_dirent(&own, call.argument(0), call.argument(1), &call.argument(2));
    Ok(own.into())
}

fn fill_dirent(own: &Object, name: Value, kind: Value, parent: &Value) {
    own.literal_property(js::key!("name"), name);
    own.literal_property(js::key!("parentPath"), parent.clone());
    own.literal_property(js::key!("path"), parent.clone());
    own.literal_property(classes(|it| it.kind.clone()).into(), kind);
}

/// An entry of a directory.
pub(super) fn dirent(name: Value, kind: u32, parent: &Value) -> Object {
    let own = Object::create(Some(classes(|it| it.dirent_prototype.clone())));
    fill_dirent(&own, name, kind.into(), parent);
    own
}

/// Defines the dates, which are made when something asks for them.
fn define_dates(prototype: &Object) {
    fn get<const I: usize>(call: &Call<'_>) -> Completion {
        let milliseconds = js::get_v(call.this, &MILLISECONDS[I].into())?;
        let time = js::to_number(&as_number(&milliseconds)?)?;
        let class = js::host_global_at(js::site!("Date"))?;
        let rounded = (time + 0.5).floor();
        let date = js::evaluate_new(&class, &[rounded.into()], "Date")?;
        js::put_value(call.this, &TIMES[I].into(), date)?;
        js::get_v(call.this, &TIMES[I].into())
    }
    #[expect(clippy::unnecessary_wraps, reason = "the code of a function")]
    fn set<const I: usize>(call: &Call<'_>) -> Completion {
        if let Value::Object(own) = call.this {
            let attributes = Attributes {
                writable: true,
                ..Attributes::NONE
            };
            own.define_value(TIMES[I], call.argument(0), attributes);
        }
        Ok(Value::Undefined)
    }
    let all: [(js::Code, js::Code); 4] = [
        (get::<0>, set::<0>),
        (get::<1>, set::<1>),
        (get::<2>, set::<2>),
        (get::<3>, set::<3>),
    ];
    for (name, (get, set)) in TIMES.into_iter().zip(all) {
        prototype.define_accessor(name, get, Some(set), Attributes::ALL);
    }
}

#[expect(clippy::cast_precision_loss, reason = "as in Node")]
fn number(value: u64, is_bigint: bool) -> Value {
    if is_bigint {
        js::BigInt::from(value).into()
    } else {
        (value as f64).into()
    }
}

impl Stats {
    pub fn of(metadata: &Metadata) -> Self {
        system::stats(metadata)
    }

    /// What `fs.watchFile` says of a file that doesn't exist.
    #[cfg(feature = "watch")]
    pub fn none() -> Self {
        Self {
            numbers: [0; 10],
            times: [(0, 0); 4],
        }
    }

    /// Whether a file is as it was, but for having been read.
    #[cfg(feature = "watch")]
    pub fn is_unchanged(&self, before: &Self) -> bool {
        // Links, blocks and the kind of a device don't count, as in Node.
        let is_same = |at: usize| self.numbers[at] == before.numbers[at];
        [0, 1, 3, 4, 7, 8].into_iter().all(is_same) && self.times[1..] == before.times[1..]
    }

    pub fn mode(&self) -> u32 {
        u32::try_from(self.numbers[1]).unwrap_or(0)
    }

    /// Which of the kinds above it is.
    pub fn kind(&self) -> u32 {
        self.mode() & TYPE
    }

    pub fn entry_kind(&self) -> u32 {
        entry_kind(self.kind())
    }

    /// Whether both are of one file.
    pub fn is_same(&self, other: &Self) -> bool {
        let of = |stats: &Self| (stats.numbers[0], stats.numbers[7]);
        of(self) == of(other) && of(other).0 != 0 && of(other).1 != 0
    }

    #[expect(clippy::cast_precision_loss, reason = "as in Node")]
    pub fn into_value(self, is_bigint: bool) -> Value {
        classes(|classes| {
            let prototype = if is_bigint {
                &classes.bigint_prototype
            } else {
                &classes.stats_prototype
            };
            let stats = Object::create(Some(prototype.clone()));
            let [numbers, milliseconds, nanoseconds] = &classes.keys;
            for (key, value) in numbers.iter().zip(self.numbers) {
                stats.literal_property(key.clone(), number(value, is_bigint));
            }
            if !is_bigint {
                for (key, (seconds, rest)) in milliseconds.iter().zip(self.times) {
                    let time = seconds as f64 * 1000.0 + f64::from(rest) / 1e6;
                    stats.literal_property(key.clone(), time.into());
                }
                return stats.into();
            }
            let times = self
                .times
                .map(|(seconds, rest)| i128::from(seconds) * 1_000_000_000 + i128::from(rest));
            for (key, time) in milliseconds.iter().zip(times) {
                stats.literal_property(key.clone(), js::BigInt::from(time / 1_000_000).into());
            }
            for (key, time) in nanoseconds.iter().zip(times) {
                stats.literal_property(key.clone(), js::BigInt::from(time).into());
            }
            stats.into()
        })
    }
}

/// The numbers of a file system.
pub(super) fn statfs(numbers: [u64; 7], is_bigint: bool) -> Value {
    let stats = Object::create(Some(classes(|it| it.statfs_prototype.clone())));
    let names = [
        "type", "bsize", "blocks", "bfree", "bavail", "files", "ffree",
    ];
    for (name, value) in names.into_iter().zip(numbers) {
        stats.literal_property(name.into(), number(value, is_bigint));
    }
    stats.into()
}

/// When a file was made, if the system knows.
pub(super) fn created(metadata: &Metadata) -> (i64, u32) {
    let Ok(time) = metadata.created() else {
        return (0, 0);
    };
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => (
            i64::try_from(after.as_secs()).unwrap_or(i64::MAX),
            after.subsec_nanos(),
        ),
        Err(before) => (
            -i64::try_from(before.duration().as_secs()).unwrap_or(i64::MAX),
            0,
        ),
    }
}

/// `Stats` and `Dirent`.
pub(super) fn constructors() -> [Object; 2] {
    classes(|it| [it.stats.clone(), it.dirent.clone()])
}

/// `fs.constants`.
pub(crate) fn constants() -> Object {
    crate::exports!({
        let constants = Object::create(None);
        let own = [("UV_FS_SYMLINK_DIR", 1), ("UV_FS_SYMLINK_JUNCTION", 2)];
        let copying = [
            ("UV_FS_COPYFILE_EXCL", 1),
            ("COPYFILE_EXCL", 1),
            ("UV_FS_COPYFILE_FICLONE", 2),
            ("COPYFILE_FICLONE", 2),
            ("UV_FS_COPYFILE_FICLONE_FORCE", 4),
            ("COPYFILE_FICLONE_FORCE", 4),
        ];
        for &(name, value) in own.iter().chain(system::CONSTANTS).chain(&copying) {
            constants.define_value(name, value, Attributes::ENUMERABLE);
        }
        constants
    })
}

/// `internal/fs/stats`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let own = Object::new();
        let [stats, dirent] = constructors();
        own.define_value("Stats", stats, Attributes::ALL);
        own.define_value("Dirent", dirent, Attributes::ALL);
        own.define_value("constants", constants(), Attributes::ALL);

        own
    });
    Ok(exports.into())
}
