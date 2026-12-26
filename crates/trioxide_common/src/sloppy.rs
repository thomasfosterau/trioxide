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

/// The function that a script's code is passed to, as a function without parameters. Its variables
/// and functions are properties of the global object, which no code of a file's is.
pub const SCRIPT: &str = "$script";
/// How a module starts that holds scripts.
pub const SCRIPT_START: &str = "import{define as $script}from";
/// What comes right before the first script's code.
pub const SCRIPT_CODE: &str = "function(){";

/// Whether a module holds scripts.
#[must_use]
pub fn is_script(source: &str) -> bool {
    source.starts_with(SCRIPT_START)
}

/// Whether a module is a sloppy file's, or holds scripts.
#[must_use]
pub fn is_sloppy(source: &str) -> bool {
    source.starts_with(SLOPPY_START) || is_script(source)
}

/// Whether an error is about code that a program has, and not about the module syntax around it.
#[must_use]
pub fn is_own_error(source: &str, error: &OxcDiagnostic) -> bool {
    if !is_sloppy(source) {
        return true;
    }
    let code = if is_script(source) {
        SCRIPT_CODE
    } else {
        SLOPPY_CODE
    };
    let start = source.find(code).unwrap_or(0);
    let mut labels = error.labels.iter();
    !labels.any(|label| label.offset() < u32::try_from(start).unwrap_or(u32::MAX))
}
