//! Sloppy code in ES modules.
//!
//! A `CommonJS` file is compiled as an ES module that has the file's code in a function. Module
//! code is strict, but this function's need not be: it is as strict as the file says it is.
//! Such a module is parsed as `CommonJS`, and the errors about the module syntax around the
//! file's code don't count.

use oxc_diagnostics::OxcDiagnostic;

/// How the module of a sloppy file starts.
pub const SLOPPY_START: &str = "import{define as $sloppy}from";
/// What comes right before the file's code.
pub const SLOPPY_CODE: &str = "function(exports,require,module,__filename,__dirname){";

/// Whether a module is a sloppy file's.
#[must_use]
pub fn is_sloppy(source: &str) -> bool {
    source.starts_with(SLOPPY_START)
}

/// Whether an error is about code that a program has, and not about the module syntax around it.
#[must_use]
pub fn is_own_error(source: &str, error: &OxcDiagnostic) -> bool {
    if !is_sloppy(source) {
        return true;
    }
    let start = source.find(SLOPPY_CODE).unwrap_or(0);
    let mut labels = error.labels.iter();
    !labels.any(|label| label.offset() < u32::try_from(start).unwrap_or(u32::MAX))
}
