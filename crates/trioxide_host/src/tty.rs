//! `native:tty`: terminals.

use trioxide_ecma::{self as js, Call, Completion, Value};

use crate::buffer;

#[cfg(unix)]
pub(crate) use unix as system;
#[cfg(not(unix))]
pub(crate) use unsupported as system;

/// `is_terminal(descriptor)`.
pub fn is_terminal(call: &Call<'_>) -> Completion {
    Ok(system::is_terminal(js::to_int32(&call.argument(0))?).into())
}

/// `is_file(descriptor)`: whether it's a file or a device, and no pipe, socket or terminal.
pub fn is_file(call: &Call<'_>) -> Completion {
    Ok(system::is_file(js::to_int32(&call.argument(0))?).into())
}

/// `window_size(descriptor)`: the columns and rows of a terminal, or `undefined`.
pub fn window_size(call: &Call<'_>) -> Completion {
    let size = system::window_size(js::to_int32(&call.argument(0))?);
    Ok(size.map_or(Value::Undefined, |(columns, rows)| {
        js::create_array_from_list([columns.into(), rows.into()]).into()
    }))
}

/// `write(descriptor, data, encoding)`: writes all of it now. Returns 0 or the number of an error.
pub fn write(call: &Call<'_>) -> Completion {
    let descriptor = js::to_int32(call.borrowed(0))?;
    Ok(write_data(descriptor, call.borrowed(1), call.borrowed(2))
        .1
        .into())
}

/// Writes a text or a buffer. Returns how many bytes that is, and 0 or the number of an error.
pub(crate) fn write_data(descriptor: i32, data: &Value, encoding: &Value) -> (usize, i32) {
    let mut bytes = Vec::new();
    buffer::append(&mut bytes, data, encoding);
    let failed = if descriptor == 1 || descriptor == 2 {
        js::write_standard(descriptor == 2, &bytes);
        0
    } else {
        system::write(descriptor, &bytes)
    };
    (bytes.len(), failed)
}

/// `set_console_streams(stdout, stderr)`: where `console` writes.
pub fn set_console_streams(call: &Call<'_>) -> Completion {
    js::set_console_streams(&call.argument(0), &call.argument(1))?;
    Ok(Value::Undefined)
}

/// `set_raw(descriptor, isRaw)`: whether a terminal gives each key as it is pressed, instead of
/// lines. Returns 0 or the number of an error. The program's end undoes it.
pub fn set_raw(call: &Call<'_>) -> Completion {
    let descriptor = js::to_int32(&call.argument(0))?;
    Ok(system::set_raw(descriptor, js::to_boolean(&call.argument(1))).into())
}

#[cfg(unix)]
pub(crate) mod unix {
    use std::{collections::BTreeMap, os::fd::BorrowedFd, sync::Mutex};

    use rustix::{
        io::Errno,
        termios::{
            ControlModes, InputModes, LocalModes, OptionalActions, OutputModes, SpecialCodeIndex,
            Termios, isatty, tcgetattr, tcgetwinsize, tcsetattr,
        },
    };

    /// How the terminals were before they were raw.
    static ORIGINAL: Mutex<BTreeMap<i32, Termios>> = Mutex::new(BTreeMap::new());

    fn borrow<T>(descriptor: i32, action: impl FnOnce(BorrowedFd<'_>) -> T) -> Option<T> {
        // SAFETY: a descriptor that isn't open makes the call fail, and nothing keeps it.
        (descriptor >= 0).then(|| action(unsafe { BorrowedFd::borrow_raw(descriptor) }))
    }

    pub fn is_terminal(descriptor: i32) -> bool {
        borrow(descriptor, |own| isatty(own)).unwrap_or(false)
    }

    pub fn is_file(descriptor: i32) -> bool {
        use rustix::fs::{FileType, fstat};

        let status = borrow(descriptor, |own| fstat(own)).and_then(Result::ok);
        let kind = status.map(|status| FileType::from_raw_mode(status.st_mode));
        kind.is_some_and(|kind| !matches!(kind, FileType::Fifo | FileType::Socket))
            && !is_terminal(descriptor)
    }

    pub fn window_size(descriptor: i32) -> Option<(u32, u32)> {
        let size = borrow(descriptor, |own| tcgetwinsize(own))?.ok()?;
        Some((size.ws_col.into(), size.ws_row.into()))
    }

    pub fn write(descriptor: i32, mut bytes: &[u8]) -> i32 {
        let result = borrow(descriptor, |own| {
            while !bytes.is_empty() {
                match rustix::io::write(own, bytes) {
                    Err(Errno::INTR) => {}
                    result => bytes = &bytes[result?..],
                }
            }
            Ok(())
        });
        number(result)
    }

    fn number(result: Option<Result<(), Errno>>) -> i32 {
        match result {
            Some(Ok(())) => 0,
            Some(Err(error)) => error.raw_os_error(),
            None => Errno::BADF.raw_os_error(),
        }
    }

    pub fn set_raw(descriptor: i32, is_raw: bool) -> i32 {
        let result = borrow(descriptor, |own| {
            let mut all = ORIGINAL
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !is_raw {
                return all.remove(&descriptor).map_or(Ok(()), |original| {
                    tcsetattr(own, OptionalActions::Drain, &original)
                });
            }
            if all.contains_key(&descriptor) {
                return Ok(());
            }
            let original = tcgetattr(own)?;
            let mut raw = original.clone();
            raw.input_modes -= InputModes::BRKINT
                | InputModes::ICRNL
                | InputModes::INPCK
                | InputModes::ISTRIP
                | InputModes::IXON;
            raw.output_modes |= OutputModes::ONLCR;
            raw.control_modes |= ControlModes::CS8;
            raw.local_modes -=
                LocalModes::ECHO | LocalModes::ICANON | LocalModes::IEXTEN | LocalModes::ISIG;
            raw.special_codes[SpecialCodeIndex::VMIN] = 1;
            raw.special_codes[SpecialCodeIndex::VTIME] = 0;
            tcsetattr(own, OptionalActions::Drain, &raw)?;
            all.insert(descriptor, original);
            trioxide_ecma::set_exit_action(restore);
            Ok(())
        });
        number(result)
    }

    fn restore() {
        let descriptors: Vec<i32> = ORIGINAL
            .lock()
            .map(|all| all.keys().copied().collect())
            .unwrap_or_default();
        for descriptor in descriptors {
            set_raw(descriptor, false);
        }
    }
}

/// What the standard library knows of terminals elsewhere.
#[cfg(not(unix))]
pub(crate) mod unsupported {
    use std::io::IsTerminal;

    pub fn is_terminal(descriptor: i32) -> bool {
        match descriptor {
            0 => std::io::stdin().is_terminal(),
            1 => std::io::stdout().is_terminal(),
            2 => std::io::stderr().is_terminal(),
            _ => false,
        }
    }

    pub const fn is_file(_: i32) -> bool {
        false
    }

    pub const fn window_size(_: i32) -> Option<(u32, u32)> {
        None
    }

    pub const fn write(_: i32, _: &[u8]) -> i32 {
        // ENOSYS
        4054
    }

    pub const fn set_raw(_: i32, _: bool) -> i32 {
        // ENOSYS
        4054
    }
}
