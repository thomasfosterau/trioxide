//! From a test to a program that trioxide can compile.
//!
//! Test262's tests are scripts, or modules if they say so. No file of a program for trioxide is a
//! script, but code in a function that is passed to `$script` is compiled as one. A test in strict
//! code becomes a module where it means the same as one, since that is what programs are.

use std::{
    fmt::Write as _,
    fs, io,
    path::{Path, PathBuf},
};

use oxc_allocator::Allocator;
use oxc_ast::ast::{Class, Function, ThisExpression};
use oxc_ast_visit::Visit;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use oxc_syntax::scope::ScopeFlags;
use trioxide_common::sloppy::{SCRIPT, SCRIPT_CODE, SCRIPT_START};

use crate::metadata::{Metadata, Phase};

const PRINT: &str = "function print(value) { console.log(String(value)); }\n";
/// What a test prints when it ends, unless it says itself how it ended.
pub const FINISHED: &str = "Test262:Finished";

/// What finds the variables of a script on the global object, besides `this`.
const LOOKS_AT_GLOBALS: [&str; 6] = [
    "eval",
    "Function(",
    "Function (",
    "globalThis",
    "$262",
    "fnGlobalObject",
];

/// How the code of a test is run. Most tests are run as sloppy and as strict code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Variant {
    Module,
    Sloppy,
    Strict,
}

impl Variant {
    pub fn name(self) -> &'static str {
        match self {
            Self::Module => "module",
            Self::Sloppy => "sloppy",
            Self::Strict => "strict",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Module, Self::Sloppy, Self::Strict]
            .into_iter()
            .find(|variant| variant.name() == name)
    }

    /// The ways that a test asks to be run.
    pub fn of(metadata: &Metadata) -> &'static [Self] {
        // Agents of trioxide can always wait for others.
        if metadata.has_flag("CanBlockIsFalse") {
            &[]
        } else if metadata.has_flag("module") {
            &[Self::Module]
        } else if metadata.has_flag("raw") || metadata.has_flag("noStrict") {
            &[Self::Sloppy]
        } else if metadata.has_flag("onlyStrict") {
            &[Self::Strict]
        } else {
            &[Self::Sloppy, Self::Strict]
        }
    }
}

/// The files that define what tests use.
#[derive(Debug, Clone)]
pub struct Harness {
    directory: PathBuf,
    /// Where [`DEFINE`] is.
    define: PathBuf,
}

impl Harness {
    /// The harness of a checkout of Test262.
    pub fn of(checkout: &Path) -> io::Result<Self> {
        let define = checkout.join("trioxide-define.mjs");
        fs::write(&define, DEFINE)?;
        let source = checkout.join("node_modules/<module source>");
        fs::create_dir_all(&source)?;
        fs::write(source.join("index.mjs"), MODULE_SOURCE)?;
        fs::write(source.join("package.json"), r#"{ "main": "index.mjs" }"#)?;
        Ok(Self {
            directory: checkout.join("harness"),
            define,
        })
    }

    /// The code that comes before a test's own.
    fn code(&self, metadata: &Metadata) -> io::Result<String> {
        let mut files = vec!["assert.js", "sta.js"];
        if metadata.has_flag("async") {
            files.push("doneprintHandle.js");
        }
        files.extend(metadata.includes.iter().map(String::as_str));
        let mut code = PRINT.to_owned();
        for file in files {
            code.push_str(&fs::read_to_string(self.directory.join(file))?);
            code.push('\n');
        }
        Ok(code)
    }
}

/// The module that calls the function that has a test's code.
const DEFINE: &str = "export function define(code) { code.call(globalThis); }\n";

/// The module `<module source>`, which Test262 asks hosts for: one that has a source object.
const MODULE_SOURCE: &str = "const prototype = Object.create($262.AbstractModuleSource.prototype);
const source = Object.create(prototype);
export { source as '[[ModuleSource]]' };
";

/// Makes a program of a test: what its file would have.
pub fn program(
    test: &str,
    metadata: &Metadata,
    variant: Variant,
    harness: &Harness,
) -> io::Result<String> {
    let is_raw = metadata.has_flag("raw")
        || metadata
            .negative
            .as_ref()
            .is_some_and(|it| it.phase != Phase::Runtime);
    let before = if is_raw {
        String::new()
    } else {
        harness.code(metadata)?
    };
    let after = if is_raw || metadata.has_flag("async") {
        String::new()
    } else {
        format!("\n;console.log({FINISHED:?});\n")
    };
    if variant != Variant::Sloppy {
        let entry = format!("{before}{test}{after}");
        // A test that expects an error may clash with a global variable.
        let looks_at_globals =
            metadata.negative.is_some() || LOOKS_AT_GLOBALS.iter().any(|it| test.contains(it));
        if variant == Variant::Module
            || !is_raw && !looks_at_globals && means_the_same_in_a_module(&entry)
        {
            return Ok(entry);
        }
    }
    let directive = match variant {
        Variant::Strict => "\"use strict\";\n",
        // `-->` is only a comment at the start of a line.
        _ => "\n",
    };
    // A comment that can be elsewhere than at the start of a file ends where `#!` does too.
    let test = match test.strip_prefix("#!") {
        Some(rest) => format!("//{rest}"),
        None => test.to_owned(),
    };
    // The test is a script of its own, so its directives stay at the start of one. It is in that of
    // the harness, whose `let`s and classes it sees.
    let define = harness.define.display().to_string();
    let mut entry = format!("{SCRIPT_START}{define:?};{SCRIPT}({SCRIPT_CODE}{before}");
    let _ = write!(
        entry,
        "{SCRIPT}({SCRIPT_CODE}{directive}{test}\n}});{after}\n}});\n"
    );
    Ok(entry)
}

/// Whether a script in strict code does the same as a module with its text, as far as it can tell
/// without looking at the global object.
fn means_the_same_in_a_module(source: &str) -> bool {
    /// Looks for the script's own `this`.
    struct Outside {
        has_this: bool,
    }
    impl<'a> Visit<'a> for Outside {
        fn visit_this_expression(&mut self, _: &ThisExpression) {
            self.has_this = true;
        }
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
        fn visit_class(&mut self, _: &Class<'a>) {}
    }

    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::mjs()).parse();
    if !parsed.diagnostics.is_empty() || has_early_errors(&parsed.program) {
        return false;
    }
    let mut outside = Outside { has_this: false };
    outside.visit_program(&parsed.program);
    !outside.has_this
}

fn has_early_errors(program: &oxc_ast::ast::Program<'_>) -> bool {
    !SemanticBuilder::new()
        .with_check_syntax_error(true)
        .build(program)
        .diagnostics
        .is_empty()
}

/// Whether trioxide's parser rejects the test itself, without anything around it: what isn't
/// allowed in a script may be in a function, such as `return`.
pub fn is_rejected(test: &str, variant: Variant) -> bool {
    let (source, kind) = match variant {
        Variant::Module => (test.to_owned(), SourceType::mjs()),
        Variant::Sloppy => (test.to_owned(), SourceType::script()),
        Variant::Strict => (format!("\"use strict\";\n{test}"), SourceType::script()),
    };
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, &source, kind).parse();
    !parsed.diagnostics.is_empty() || has_early_errors(&parsed.program)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_code_without_a_global_this_becomes_a_module() {
        assert!(means_the_same_in_a_module(
            "function f() { return this; } f();"
        ));
        assert!(!means_the_same_in_a_module("var global = this;"));
        assert!(!means_the_same_in_a_module("const f = () => this;"));
        assert!(!means_the_same_in_a_module("var await = 1;"));
        assert!(!means_the_same_in_a_module("let a; let a;"));
    }

    #[test]
    fn rejects_what_only_functions_allow() {
        assert!(is_rejected("return;", Variant::Sloppy));
        assert!(!is_rejected("with ({}) {}", Variant::Sloppy));
        assert!(is_rejected("with ({}) {}", Variant::Strict));
    }
}
