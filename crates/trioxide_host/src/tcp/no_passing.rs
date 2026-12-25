//! The functions for sockets of other processes, on systems where sockets can't go to one.

use std::io::ErrorKind;

use trioxide_ecma::{Call, Completion};

use crate::failure::failure;

macro_rules! unsupported {
    ($($name:ident),* $(,)?) => {$(
        /// Returns an error.
        pub fn $name(_: &Call<'_>) -> Completion {
            Ok(failure(&ErrorKind::Unsupported.into()))
        }
    )*};
}

unsupported!(
    hold,
    hold_bound,
    hold_path,
    listen_held,
    open_held,
    take_descriptors,
    write_with,
);
