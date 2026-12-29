//! The source text of functions, which the JS passes format when they print it.

use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_codegen::Codegen;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::{GetSpan as _, SourceType, Span};
use rustc_hash::FxHashMap;
use trioxide_common::sloppy::is_own_error;
use trioxide_project::Module;

/// How the functions, classes and methods of the program's JavaScript are written, by their text
/// after printing. Those that a pass changes aren't found by it.
pub(crate) fn of(modules: &[Module]) -> FxHashMap<String, String> {
    let mut found: FxHashMap<String, Option<String>> = FxHashMap::default();
    for module in modules {
        if module.source_type.is_javascript() {
            add(&module.source, module.source_type, &mut found);
        }
    }
    let known = found.into_iter();
    known.filter_map(|(key, text)| Some((key, text?))).collect()
}

fn add(source: &str, source_type: SourceType, found: &mut FxHashMap<String, Option<String>>) {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type).parse();
    if parsed
        .diagnostics
        .iter()
        .any(|error| is_own_error(source, error))
    {
        return;
    }
    let codegen = Codegen::new().with_source_text(source);
    let printed = codegen.build(&parsed.program).code;
    let again = Parser::new(&allocator, &printed, source_type).parse();
    let (before, after) = (spans(&parsed.program), spans(&again.program));
    if before.len() != after.len() {
        return;
    }
    for (before, after) in before.into_iter().zip(after) {
        let text = before.source_text(source);
        let entry = found.entry(after.source_text(&printed).to_owned());
        let known = entry.or_insert_with(|| Some(text.to_owned()));
        // Two that are only formatted otherwise can't be told apart.
        if known.as_deref().is_some_and(|known| known != text) {
            *known = None;
        }
    }
}

/// Where functions are, in the order of the code.
fn spans(program: &oxc_ast::ast::Program<'_>) -> Vec<Span> {
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program);
    let nodes = semantic.semantic.nodes();
    let spans = nodes.iter().filter_map(|node| match node.kind() {
        AstKind::MethodDefinition(it) => {
            // Without `static`, which isn't part of a method's text.
            let text = it.span.source_text(program.source_text);
            let rest = text.strip_prefix("static").filter(|_| it.r#static);
            let rest = rest.map_or(text, str::trim_start);
            let skipped = u32::try_from(text.len() - rest.len()).unwrap_or_default();
            Some(Span::new(it.span.start + skipped, it.span.end))
        }
        kind @ (AstKind::Function(_)
        | AstKind::ArrowFunctionExpression(_)
        | AstKind::Class(_)
        | AstKind::ObjectMethodProperty(_)
        | AstKind::ObjectProperty(_)) => Some(kind.span()),
        _ => None,
    });
    spans.collect()
}
