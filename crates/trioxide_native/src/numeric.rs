//! The numeric functions a generated program calls, compiled by the WASM islands' backend.

use oxc_allocator::Allocator;
use oxc_ast::ast::{Declaration, Expression, Statement};
use oxc_parser::Parser;
use rustc_hash::FxHashMap;
use trioxide_analysis::Facts;
use trioxide_common::{ModuleId, Span};
use trioxide_rust::{
    IslandRequest, NoExtraFacts, SourceModule,
    eligibility::{Candidate, Eligibility, candidates},
    islands,
};
use trioxide_wasm::{AbiType, IslandSource};

/// A function of an island crate.
#[derive(Debug, Clone)]
pub struct NumericFn {
    /// The path to call it by.
    pub path: String,
    /// What the path takes.
    pub params: Vec<AbiType>,
    /// What it returns.
    pub ret: Option<AbiType>,
}

/// What became of the numeric functions the entry refers to.
#[derive(Debug, Default)]
pub struct Numeric {
    /// The compiled ones.
    pub functions: FxHashMap<(ModuleId, String), NumericFn>,
    /// Why the others weren't compiled.
    pub rejected: FxHashMap<(ModuleId, String), String>,
    /// Their crates.
    pub islands: Vec<IslandSource>,
}

/// Compiles those of `wanted` (functions by module and name) that the backend can.
pub fn compile(
    modules: &[SourceModule<'_>],
    facts: &Facts,
    wanted: &[(ModuleId, String)],
) -> Numeric {
    let mut out = Numeric::default();
    let candidates = candidates(modules, facts, &NoExtraFacts, &[]);
    let mut chosen = Vec::new();
    for key in wanted {
        let candidate = candidates
            .iter()
            .find(|c| c.function.module == key.0 && c.name == key.1);
        match candidate.map_or_else(
            || Err("it isn't a top-level function declaration of that module".to_string()),
            |candidate| check(modules, candidate),
        ) {
            Ok(function) => chosen.push(function),
            Err(reason) => {
                out.rejected.insert(key.clone(), reason);
            }
        }
    }
    let request = IslandRequest {
        automatic: &chosen,
        ..IslandRequest::default()
    };
    for island in islands(modules, facts, &NoExtraFacts, &request).islands {
        // Arrays live in the islands' WASM memory arena, which the glue resets after a call.
        let uses_memory = island
            .source
            .files
            .values()
            .any(|source| source.contains("abi::") || source.contains("array::"));
        let crate_name = format!("island_{}", island.source.spec.id.0.replace('-', "_"));
        for export in &island.source.spec.exports {
            let key = (island.module, export.name.clone());
            if uses_memory {
                out.rejected.insert(
                    key,
                    "it, or a function compiled with it, uses arrays or objects".into(),
                );
                continue;
            }
            out.functions.insert(
                key,
                NumericFn {
                    // The function itself is private; its shim takes the ABI's scalars.
                    path: format!("{crate_name}::__abi_{}", export.wasm_name),
                    params: export.params.iter().map(|p| p.ty.clone()).collect(),
                    ret: export.ret.clone(),
                },
            );
        }
        if !uses_memory {
            out.islands.push(island.source);
        }
    }
    for key in wanted {
        if !out.functions.contains_key(key) {
            out.rejected
                .entry(key.clone())
                .or_insert_with(|| "the Rust backend couldn't compile it".into());
        }
    }
    out
}

fn check(
    modules: &[SourceModule<'_>],
    candidate: &Candidate,
) -> Result<trioxide_common::NodeRef, String> {
    match &candidate.eligibility {
        Some(Eligibility::Eligible) => Ok(candidate.function),
        Some(Eligibility::Ineligible(reasons)) => Err(reasons.first().map_or_else(
            || "the Rust backend couldn't compile it".into(),
            |reason| {
                let position = modules
                    .iter()
                    .find(|m| m.id == reason.function.module)
                    .map(|module| {
                        let before = &module.source[..reason.span.start as usize];
                        format!(
                            " ({}:{})",
                            module.path.display(),
                            before.matches('\n').count() + 1
                        )
                    })
                    .unwrap_or_default();
                format!("{}{position}", reason.message)
            },
        )),
        None if candidate.never_called => {
            Err("the analysis found no call of it, so its arguments are unknown".into())
        }
        None => Err("a \"use js\" or \"use wasm\" directive places it".into()),
    }
}

/// The first statement of `module` that does something when the module loads, which the
/// binary, containing only its numeric functions, would skip.
pub fn load_effect(module: &SourceModule<'_>) -> Option<Span> {
    fn declares(declaration: &Declaration<'_>) -> bool {
        match declaration {
            Declaration::FunctionDeclaration(_)
            | Declaration::TSTypeAliasDeclaration(_)
            | Declaration::TSInterfaceDeclaration(_) => true,
            Declaration::VariableDeclaration(variables) => variables.declarations.iter().all(|d| {
                d.id.get_binding_identifier().is_some()
                    && matches!(
                        &d.init,
                        Some(Expression::NumericLiteral(_) | Expression::BooleanLiteral(_))
                    )
            }),
            _ => false,
        }
    }
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, module.source, module.source_type).parse();
    parsed
        .program
        .body
        .iter()
        .find(|statement| !match statement {
            Statement::EmptyStatement(_)
            | Statement::ImportDeclaration(_)
            | Statement::ExportNamedDeclaration(_) => true,
            Statement::ExportDeclaration(export) => declares(&export.declaration),
            statement => statement.as_declaration().is_some_and(declares),
        })
        .map(oxc_span::GetSpan::span)
}
