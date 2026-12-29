//! Sloppy code in ES modules.
//!
//! A `CommonJS` file is compiled as an ES module that has the file's code in a function. Module
//! code is strict, but this function's need not be: it is as strict as the file says it is.
//! Such a module is parsed as `CommonJS`, and the errors about the module syntax around the
//! file's code don't count.

use oxc_diagnostics::OxcDiagnostic;

/// How the module of a sloppy file starts.
pub const SLOPPY_START: &str = "import{define as $sloppy}from";
/// How the module of a sloppy file starts after `oxc_codegen` formats it.
const SLOPPY_FORMATTED_START: &str = "import { define as $sloppy } from";
/// What comes right before the file's code.
pub const SLOPPY_CODE: &str = "function(exports,require,module,__filename,__dirname){";
const SLOPPY_FORMATTED_CODES: [&str; 2] = [
    "function(exports, require, module, __filename, __dirname) {",
    "function (exports, require, module, __filename, __dirname) {",
];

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
    source.starts_with(SLOPPY_START)
        || source.starts_with(SLOPPY_FORMATTED_START)
        || is_script(source)
}

fn code_start(source: &str) -> Option<usize> {
    if is_script(source) {
        return source.find(SCRIPT_CODE);
    }
    if let Some(pos) = source.find(SLOPPY_CODE) {
        return Some(pos);
    }
    let call = source.find("$sloppy(")?;
    let rest = &source[call..];
    SLOPPY_FORMATTED_CODES
        .iter()
        .find_map(|marker| rest.find(marker))
        .map(|offset| call + offset)
}

/// Whether an error is about code that a program has, and not about the module syntax around it.
#[must_use]
pub fn is_own_error(source: &str, error: &OxcDiagnostic) -> bool {
    if !is_sloppy(source) {
        return true;
    }
    let start = code_start(source).unwrap_or(0);
    let mut labels = error.labels.iter();
    !labels.any(|label| label.offset() < u32::try_from(start).unwrap_or(u32::MAX))
}

#[cfg(test)]
mod tests {
    use oxc_diagnostics::OxcDiagnostic;
    use oxc_span::Span;

    use super::{is_own_error, is_sloppy};

    fn error_at(offset: u32) -> OxcDiagnostic {
        OxcDiagnostic::error("bad").with_label(Span::sized(offset, 1))
    }

    #[test]
    fn recognizes_raw_and_formatted_sloppy_headers_and_error_offsets() {
        let raw = "import{define as $sloppy}from\"global:internal/commonjs\";\
                   export const $module=$sloppy(import.meta.filename,{},{},{},\
                   function(exports,require,module,__filename,__dirname){var x=1;\n});\n";
        let formatted = "import { define as $sloppy } from \"global:internal/commonjs\";\n\
                         export const $module = $sloppy(import.meta.filename, {}, {}, {}, \
                         function(exports, require, module, __filename, __dirname) {\n\
                         var x = 1;\n});\n";
        let spaced = "import { define as $sloppy } from \"global:internal/commonjs\";\n\
                      export const $module = $sloppy(import.meta.filename, {}, {}, {}, \
                      function (exports, require, module, __filename, __dirname) {\n\
                      var x = 1;\n});\n";

        for source in [raw, formatted, spaced] {
            assert!(is_sloppy(source), "expected sloppy: {source}");
            let fn_offset = u32::try_from(
                source
                    .find("function(")
                    .or_else(|| source.find("function ("))
                    .expect("callback header"),
            )
            .unwrap();
            let body_offset = u32::try_from(source.find("var x").expect("body")).unwrap();
            assert!(!is_own_error(source, &error_at(0)));
            assert!(!is_own_error(source, &error_at(fn_offset - 1)));
            assert!(is_own_error(source, &error_at(body_offset)));
        }

        let esm = "export const x = 1;\n";
        assert!(!is_sloppy(esm));
        assert!(is_own_error(esm, &error_at(0)));
    }
}
