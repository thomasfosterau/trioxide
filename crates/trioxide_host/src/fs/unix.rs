//! What `native:fs` asks of Linux, macOS and the BSDs.

use std::{
    collections::HashMap,
    ffi::OsString,
    fs::{DirBuilder, File, FileType, Metadata, Permissions},
    io,
    os::{
        fd::{AsFd, AsRawFd},
        unix::{
            ffi::OsStringExt,
            fs::{DirBuilderExt, FileExt, FileTypeExt, MetadataExt, PermissionsExt},
        },
    },
    path::{Path, PathBuf},
    sync::Arc,
};

use rustix::{
    fs::{Access, AtFlags, CWD, Mode, OFlags, Timespec, Timestamps},
    io::Errno,
};

use super::stats::Stats;

pub const O_RDONLY: u32 = OFlags::RDONLY.bits();
pub const O_WRONLY: u32 = OFlags::WRONLY.bits();
pub const O_RDWR: u32 = OFlags::RDWR.bits();
pub const O_CREAT: u32 = OFlags::CREATE.bits();
pub const O_EXCL: u32 = OFlags::EXCL.bits();
pub const O_TRUNC: u32 = OFlags::TRUNC.bits();
pub const O_APPEND: u32 = OFlags::APPEND.bits();
pub const O_SYNC: u32 = OFlags::SYNC.bits();

macro_rules! codes {
    ($errno:expr, $($name:ident $code:literal)*) => {
        match $errno {
            $(Errno::$name => $code,)*
            _ => "UNKNOWN",
        }
    };
}

/// An error's code and its number.
pub fn code(error: &io::Error) -> (&'static str, i32) {
    let errno = Errno::from_io_error(error).unwrap_or(match error.kind() {
        io::ErrorKind::NotADirectory => Errno::NOTDIR,
        io::ErrorKind::InvalidInput => Errno::INVAL,
        _ => Errno::IO,
    });
    let code = codes!(errno,
        ACCESS "EACCES" AGAIN "EAGAIN" BADF "EBADF" BUSY "EBUSY" EXIST "EEXIST"
        FAULT "EFAULT" FBIG "EFBIG" INTR "EINTR" INVAL "EINVAL" IO "EIO" ISDIR "EISDIR"
        LOOP "ELOOP" MFILE "EMFILE" MLINK "EMLINK" NAMETOOLONG "ENAMETOOLONG" NFILE "ENFILE"
        NODEV "ENODEV" NOENT "ENOENT" NOMEM "ENOMEM" NOSPC "ENOSPC" NOSYS "ENOSYS"
        NOTDIR "ENOTDIR" NOTEMPTY "ENOTEMPTY" NOTSUP "ENOTSUP" NOTTY "ENOTTY" NXIO "ENXIO"
        OVERFLOW "EOVERFLOW" PERM "EPERM" PIPE "EPIPE" ROFS "EROFS" SPIPE "ESPIPE"
        TXTBSY "ETXTBSY" XDEV "EXDEV"
    );
    (code, -errno.raw_os_error())
}

pub fn bad_descriptor() -> io::Error {
    Errno::BADF.into()
}

pub fn path(bytes: Vec<u8>) -> PathBuf {
    OsString::from_vec(bytes).into()
}

pub fn bytes(name: OsString) -> Vec<u8> {
    name.into_vec()
}

/// Only Windows has prefixes.
pub fn without_prefix(path: PathBuf) -> PathBuf {
    path
}

pub fn descriptor(file: &File, _: &HashMap<i32, Arc<File>>) -> i32 {
    file.as_raw_fd()
}

/// A standard stream, given a descriptor below 3.
pub fn standard_stream(descriptor: i32) -> io::Result<File> {
    let owned = match descriptor {
        0 => io::stdin().as_fd().try_clone_to_owned(),
        1 => io::stdout().as_fd().try_clone_to_owned(),
        _ => io::stderr().as_fd().try_clone_to_owned(),
    };
    owned.map(File::from)
}

pub fn open(path: &Path, flags: u32, mode: u32) -> io::Result<File> {
    let flags = OFlags::from_bits_retain(flags) | OFlags::CLOEXEC;
    super::files::retry(|| Ok(rustix::fs::open(path, flags, mode_of(mode))?)).map(File::from)
}

fn mode_of(mode: u32) -> Mode {
    #[allow(
        clippy::useless_conversion,
        clippy::unnecessary_fallible_conversions,
        reason = "macOS has 16 bits"
    )]
    Mode::from_bits_retain((mode & 0o7777).try_into().unwrap_or_default())
}

pub fn read_at(file: &File, bytes: &mut [u8], position: u64) -> io::Result<usize> {
    file.read_at(bytes, position)
}

pub fn write_at(file: &File, bytes: &[u8], position: u64) -> io::Result<usize> {
    file.write_at(bytes, position)
}

pub fn stats(metadata: &Metadata) -> Stats {
    let time = |seconds, rest: i64| (seconds, u32::try_from(rest).unwrap_or(0));
    Stats {
        numbers: [
            metadata.dev(),
            metadata.mode().into(),
            metadata.nlink(),
            metadata.uid().into(),
            metadata.gid().into(),
            metadata.rdev(),
            metadata.blksize(),
            metadata.ino(),
            metadata.size(),
            metadata.blocks(),
        ],
        times: [
            time(metadata.atime(), metadata.atime_nsec()),
            time(metadata.mtime(), metadata.mtime_nsec()),
            time(metadata.ctime(), metadata.ctime_nsec()),
            super::stats::created(metadata),
        ],
    }
}

#[allow(
    clippy::cast_sign_loss,
    clippy::unnecessary_cast,
    clippy::cast_lossless,
    trivial_numeric_casts,
    reason = "each system has its own types"
)]
pub fn statfs(path: &Path) -> io::Result<[u64; 7]> {
    let stats = rustix::fs::statfs(path)?;
    Ok([
        stats.f_type as u64,
        stats.f_bsize as u64,
        stats.f_blocks as u64,
        stats.f_bfree as u64,
        stats.f_bavail as u64,
        stats.f_files as u64,
        stats.f_ffree as u64,
    ])
}

pub fn access(path: &Path, mode: u32) -> io::Result<()> {
    Ok(rustix::fs::access(path, Access::from_bits_retain(mode))?)
}

pub fn chmod(path: &Path, mode: u32) -> io::Result<()> {
    std::fs::set_permissions(path, Permissions::from_mode(mode))
}

pub fn fchmod(file: &File, mode: u32) -> io::Result<()> {
    file.set_permissions(Permissions::from_mode(mode))
}

/// -1 leaves an owner as it is.
fn owner(id: u32) -> Option<u32> {
    (id != u32::MAX).then_some(id)
}

pub fn chown(path: &Path, user: u32, group: u32, is_followed: bool) -> io::Result<()> {
    if is_followed {
        std::os::unix::fs::chown(path, owner(user), owner(group))
    } else {
        std::os::unix::fs::lchown(path, owner(user), owner(group))
    }
}

pub fn fchown(file: &File, user: u32, group: u32) -> io::Result<()> {
    std::os::unix::fs::fchown(file, owner(user), owner(group))
}

fn timestamps(accessed: (i64, u32), modified: (i64, u32)) -> Timestamps {
    let time = |(seconds, rest): (i64, u32)| Timespec {
        tv_sec: seconds,
        tv_nsec: rest.into(),
    };
    Timestamps {
        last_access: time(accessed),
        last_modification: time(modified),
    }
}

pub fn utimes(
    path: &Path,
    accessed: (i64, u32),
    modified: (i64, u32),
    is_followed: bool,
) -> io::Result<()> {
    let flags = if is_followed {
        AtFlags::empty()
    } else {
        AtFlags::SYMLINK_NOFOLLOW
    };
    let times = timestamps(accessed, modified);
    Ok(rustix::fs::utimensat(CWD, path, &times, flags)?)
}

pub fn futimes(file: &File, accessed: (i64, u32), modified: (i64, u32)) -> io::Result<()> {
    Ok(rustix::fs::futimens(file, &timestamps(accessed, modified))?)
}

pub fn symlink(target: &Path, path: &Path, _: bool) -> io::Result<()> {
    std::os::unix::fs::symlink(target, path)
}

pub fn make_directory(path: &Path, mode: u32) -> io::Result<()> {
    DirBuilder::new().mode(mode).create(path)
}

/// As libuv: a copy has the original's permissions, and a file copied to itself stays as it is.
pub fn copy_file(from: &Path, to: &Path, mode: u32) -> io::Result<()> {
    let [is_new, may_clone, must_clone] = [1, 2, 4].map(|flag| mode & flag != 0);
    let mut source = File::open(from)?;
    let metadata = source.metadata()?;
    let mut flags = OFlags::WRONLY | OFlags::CREATE;
    if is_new {
        flags |= OFlags::EXCL;
    }
    let mut copy = open(to, flags.bits(), metadata.mode())?;
    let own = copy.metadata()?;
    if (own.dev(), own.ino()) == (metadata.dev(), metadata.ino()) {
        return Ok(());
    }
    let copied = (|| {
        if own.len() > 0 {
            copy.set_len(0)?;
        }
        copy.set_permissions(metadata.permissions())?;
        if may_clone || must_clone {
            match clone(&copy, &source) {
                Err(error) if must_clone => return Err(error),
                Err(_) => {}
                Ok(()) => return Ok(()),
            }
        }
        io::copy(&mut source, &mut copy).map(drop)
    })();
    if copied.is_err() {
        let _ = std::fs::remove_file(to);
    }
    copied
}

#[cfg(target_os = "linux")]
fn clone(copy: &File, source: &File) -> io::Result<()> {
    Ok(rustix::fs::ioctl_ficlone(copy, source)?)
}

#[cfg(not(target_os = "linux"))]
fn clone(_: &File, _: &File) -> io::Result<()> {
    Err(Errno::NOTSUP.into())
}

/// The `UV_DIRENT_…` of an entry that isn't a file, a directory or a link.
pub fn special_kind(file_type: FileType) -> u32 {
    if file_type.is_fifo() {
        4
    } else if file_type.is_socket() {
        5
    } else if file_type.is_char_device() {
        6
    } else if file_type.is_block_device() {
        7
    } else {
        0
    }
}

pub const CONSTANTS: &[(&str, u32)] = &[
    ("O_RDONLY", OFlags::RDONLY.bits()),
    ("O_WRONLY", OFlags::WRONLY.bits()),
    ("O_RDWR", OFlags::RDWR.bits()),
    ("UV_DIRENT_UNKNOWN", 0),
    ("UV_DIRENT_FILE", 1),
    ("UV_DIRENT_DIR", 2),
    ("UV_DIRENT_LINK", 3),
    ("UV_DIRENT_FIFO", 4),
    ("UV_DIRENT_SOCKET", 5),
    ("UV_DIRENT_CHAR", 6),
    ("UV_DIRENT_BLOCK", 7),
    ("S_IFMT", 0o170_000),
    ("S_IFREG", 0o100_000),
    ("S_IFDIR", 0o040_000),
    ("S_IFCHR", 0o020_000),
    ("S_IFBLK", 0o060_000),
    ("S_IFIFO", 0o010_000),
    ("S_IFLNK", 0o120_000),
    ("S_IFSOCK", 0o140_000),
    ("O_CREAT", OFlags::CREATE.bits()),
    ("O_EXCL", OFlags::EXCL.bits()),
    ("UV_FS_O_FILEMAP", 0),
    ("O_NOCTTY", OFlags::NOCTTY.bits()),
    ("O_TRUNC", OFlags::TRUNC.bits()),
    ("O_APPEND", OFlags::APPEND.bits()),
    ("O_DIRECTORY", OFlags::DIRECTORY.bits()),
    #[cfg(target_os = "linux")]
    ("O_NOATIME", OFlags::NOATIME.bits()),
    ("O_NOFOLLOW", OFlags::NOFOLLOW.bits()),
    ("O_SYNC", OFlags::SYNC.bits()),
    // `rustix` has `O_SYNC` for it on Linux, which is one bit more.
    #[cfg(target_os = "linux")]
    ("O_DSYNC", OFlags::SYNC.bits() & !0x0010_0000),
    #[cfg(not(target_os = "linux"))]
    ("O_DSYNC", OFlags::DSYNC.bits()),
    #[cfg(target_os = "linux")]
    ("O_DIRECT", OFlags::DIRECT.bits()),
    ("O_NONBLOCK", OFlags::NONBLOCK.bits()),
    ("S_IRWXU", 0o700),
    ("S_IRUSR", 0o400),
    ("S_IWUSR", 0o200),
    ("S_IXUSR", 0o100),
    ("S_IRWXG", 0o070),
    ("S_IRGRP", 0o040),
    ("S_IWGRP", 0o020),
    ("S_IXGRP", 0o010),
    ("S_IRWXO", 0o007),
    ("S_IROTH", 0o004),
    ("S_IWOTH", 0o002),
    ("S_IXOTH", 0o001),
    ("F_OK", 0),
    ("R_OK", 4),
    ("W_OK", 2),
    ("X_OK", 1),
];
