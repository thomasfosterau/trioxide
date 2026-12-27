//! What `native:fs` asks of Windows.

use std::{
    collections::HashMap,
    ffi::OsString,
    fs::{File, FileTimes, FileType, Metadata, OpenOptions},
    io::{self, ErrorKind},
    os::windows::{
        fs::{FileExt, MetadataExt, OpenOptionsExt},
        io::AsHandle,
    },
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use super::stats::Stats;

pub const O_RDONLY: u32 = 0;
pub const O_WRONLY: u32 = 1;
pub const O_RDWR: u32 = 2;
pub const O_APPEND: u32 = 8;
pub const O_CREAT: u32 = 0x100;
pub const O_TRUNC: u32 = 0x200;
pub const O_EXCL: u32 = 0x400;
/// Windows has none of its own.
pub const O_SYNC: u32 = 0;

/// `FILE_FLAG_BACKUP_SEMANTICS`, without which directories don't open.
const BACKUP_SEMANTICS: u32 = 0x0200_0000;
/// `FILE_FLAG_OPEN_REPARSE_POINT`: a link rather than what it leads to.
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
/// `FILE_WRITE_ATTRIBUTES`.
const WRITE_ATTRIBUTES: u32 = 0x0100;

/// An error's code, and libuv's number for it.
pub fn code(error: &io::Error) -> (&'static str, i32) {
    match error.kind() {
        ErrorKind::AlreadyExists => ("EEXIST", -4075),
        ErrorKind::BrokenPipe => ("EPIPE", -4047),
        ErrorKind::CrossesDevices => ("EXDEV", -4037),
        ErrorKind::DirectoryNotEmpty => ("ENOTEMPTY", -4051),
        ErrorKind::InvalidFilename | ErrorKind::NotFound => ("ENOENT", -4058),
        ErrorKind::InvalidInput => ("EINVAL", -4071),
        ErrorKind::IsADirectory => ("EISDIR", -4068),
        ErrorKind::NotADirectory => ("ENOTDIR", -4052),
        ErrorKind::PermissionDenied => ("EPERM", -4048),
        ErrorKind::ReadOnlyFilesystem => ("EROFS", -4043),
        ErrorKind::ResourceBusy => ("EBUSY", -4082),
        ErrorKind::StorageFull => ("ENOSPC", -4055),
        ErrorKind::Unsupported => ("ENOSYS", -4054),
        _ => match error.raw_os_error() {
            Some(6) => ("EBADF", -4083),
            Some(32 | 33) => ("EBUSY", -4082),
            _ => ("UNKNOWN", -4094),
        },
    }
}

pub fn bad_descriptor() -> io::Error {
    io::Error::from_raw_os_error(6)
}

pub fn path(bytes: Vec<u8>) -> PathBuf {
    String::from_utf8_lossy(&bytes).into_owned().into()
}

pub fn bytes(name: OsString) -> Vec<u8> {
    name.to_string_lossy().into_owned().into_bytes()
}

/// A path as programs write it.
pub fn without_prefix(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|path| path.strip_prefix(r"\\?\")) {
        Some(rest) => match rest.strip_prefix(r"UNC\") {
            Some(share) => format!(r"\\{share}").into(),
            None => rest.into(),
        },
        None => path,
    }
}

/// Windows has handles, so descriptors are numbers given here.
pub fn descriptor(_: &File, open: &HashMap<i32, Arc<File>>) -> i32 {
    (3..)
        .find(|descriptor| !open.contains_key(descriptor))
        .unwrap_or(i32::MAX)
}

/// A standard stream, given a descriptor below 3.
pub fn standard_stream(descriptor: i32) -> io::Result<File> {
    let owned = match descriptor {
        0 => io::stdin().as_handle().try_clone_to_owned(),
        1 => io::stdout().as_handle().try_clone_to_owned(),
        _ => io::stderr().as_handle().try_clone_to_owned(),
    };
    owned.map(File::from)
}

pub fn open(path: &Path, flags: u32, _: u32) -> io::Result<File> {
    let has = |flag| flags & flag != 0;
    let is_written = has(O_WRONLY | O_RDWR);
    OpenOptions::new()
        .read(!has(O_WRONLY))
        .write(is_written && !has(O_APPEND))
        .append(is_written && has(O_APPEND))
        .truncate(is_written && has(O_TRUNC))
        .create(is_written && has(O_CREAT))
        .create_new(is_written && has(O_CREAT) && has(O_EXCL))
        .custom_flags(BACKUP_SEMANTICS)
        .open(path)
}

pub fn read_at(file: &File, bytes: &mut [u8], position: u64) -> io::Result<usize> {
    file.seek_read(bytes, position)
}

pub fn write_at(file: &File, bytes: &[u8], position: u64) -> io::Result<usize> {
    file.seek_write(bytes, position)
}

/// Seconds and nanoseconds since 1970 of the 100 nanoseconds since 1601 that Windows counts.
fn since_epoch(time: u64) -> (i64, u32) {
    let seconds = i64::try_from(time / 10_000_000).unwrap_or(i64::MAX) - 11_644_473_600;
    let rest = u32::try_from(time % 10_000_000 * 100).unwrap_or(0);
    (seconds, rest)
}

pub fn stats(metadata: &Metadata) -> Stats {
    let kind = if metadata.is_symlink() {
        0o120_000
    } else if metadata.is_dir() {
        0o040_000
    } else {
        0o100_000
    };
    let permissions = if metadata.permissions().readonly() {
        0o444
    } else {
        0o666
    };
    let written = since_epoch(metadata.last_write_time());
    Stats {
        numbers: [
            0,
            kind | permissions,
            1,
            0,
            0,
            0,
            4096,
            0,
            metadata.file_size(),
            metadata.file_size().div_ceil(512),
        ],
        times: [
            since_epoch(metadata.last_access_time()),
            written,
            written,
            super::stats::created(metadata),
        ],
    }
}

pub fn statfs(_: &Path) -> io::Result<[u64; 7]> {
    Err(ErrorKind::Unsupported.into())
}

pub fn access(path: &Path, mode: u32) -> io::Result<()> {
    let metadata = std::fs::metadata(path)?;
    if mode & 2 != 0 && !metadata.is_dir() && metadata.permissions().readonly() {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

pub fn chmod(path: &Path, mode: u32) -> io::Result<()> {
    let mut permissions = std::fs::metadata(path)?.permissions();
    permissions.set_readonly(mode & 0o200 == 0);
    std::fs::set_permissions(path, permissions)
}

pub fn fchmod(file: &File, mode: u32) -> io::Result<()> {
    let mut permissions = file.metadata()?.permissions();
    permissions.set_readonly(mode & 0o200 == 0);
    file.set_permissions(permissions)
}

/// Windows has no such owners, and libuv pretends that it worked.
#[expect(clippy::unnecessary_wraps, reason = "Unix can fail")]
pub fn chown(_: &Path, _: u32, _: u32, _: bool) -> io::Result<()> {
    Ok(())
}

#[expect(clippy::unnecessary_wraps, reason = "Unix can fail")]
pub fn fchown(_: &File, _: u32, _: u32) -> io::Result<()> {
    Ok(())
}

fn system_time((seconds, rest): (i64, u32)) -> SystemTime {
    let whole = Duration::from_secs(seconds.unsigned_abs());
    let start = if seconds < 0 {
        UNIX_EPOCH - whole
    } else {
        UNIX_EPOCH + whole
    };
    start + Duration::from_nanos(rest.into())
}

pub fn utimes(
    path: &Path,
    accessed: (i64, u32),
    modified: (i64, u32),
    is_followed: bool,
) -> io::Result<()> {
    let flags = if is_followed { 0 } else { OPEN_REPARSE_POINT };
    let file = OpenOptions::new()
        .access_mode(WRITE_ATTRIBUTES)
        .custom_flags(BACKUP_SEMANTICS | flags)
        .open(path)?;
    futimes(&file, accessed, modified)
}

pub fn futimes(file: &File, accessed: (i64, u32), modified: (i64, u32)) -> io::Result<()> {
    file.set_times(
        FileTimes::new()
            .set_accessed(system_time(accessed))
            .set_modified(system_time(modified)),
    )
}

pub fn symlink(target: &Path, path: &Path, is_directory: bool) -> io::Result<()> {
    if is_directory {
        std::os::windows::fs::symlink_dir(target, path)
    } else {
        std::os::windows::fs::symlink_file(target, path)
    }
}

pub fn make_directory(path: &Path, _: u32) -> io::Result<()> {
    std::fs::create_dir(path)
}

pub fn copy_file(from: &Path, to: &Path, mode: u32) -> io::Result<()> {
    if mode & 4 != 0 {
        return Err(ErrorKind::Unsupported.into());
    }
    if mode & 1 != 0 && to.try_exists()? {
        return Err(ErrorKind::AlreadyExists.into());
    }
    std::fs::copy(from, to).map(drop)
}

pub fn special_kind(_: FileType) -> u32 {
    0
}

pub const CONSTANTS: &[(&str, u32)] = &[
    ("O_RDONLY", 0),
    ("O_WRONLY", O_WRONLY),
    ("O_RDWR", O_RDWR),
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
    ("S_IFIFO", 0o010_000),
    ("S_IFLNK", 0o120_000),
    ("O_CREAT", O_CREAT),
    ("O_EXCL", O_EXCL),
    ("UV_FS_O_FILEMAP", 0x2000_0000),
    ("O_TRUNC", O_TRUNC),
    ("O_APPEND", O_APPEND),
    ("S_IRUSR", 0o400),
    ("S_IWUSR", 0o200),
    ("F_OK", 0),
    ("R_OK", 4),
    ("W_OK", 2),
    ("X_OK", 1),
];
