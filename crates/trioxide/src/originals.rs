//! The files that a bundle was made of, found through its source map, and their types.
//!
//! A bundler prints JavaScript, so what the original files declare is gone from it. Its source map
//! says where each name came from, and the types are those that TypeScript finds there.

use std::path::{Component, Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_sourcemap::SourceMap;
use oxc_span::{SourceType, Span};
use oxc_syntax::node::NodeId;
use rustc_hash::FxHashMap;
use trioxide_common::ModuleId;
use trioxide_project::Module;
use trioxide_types::{ClassId, OracleInput, SourceText, Type, TypeOracle, Written, default_oracle};

use crate::{
    calculated_names::Target,
    declared_names::{
        At, Classes, classes_with_private_names, trusted_holders, trusted_names, trusted_targets,
        trusted_values,
    },
    declared_properties::Doubts,
    declared_values::Value,
};

/// TypeScript's errors that say that a value isn't of the type that something is declared to have,
/// or can be `null` where the types say it can't.
const CONTRADICTIONS: [&str; 10] = [
    "TS2322", "TS2345", "TS2531", "TS2532", "TS2533", "TS2769", "TS18047", "TS18048", "TS18049",
    "TS2416",
];

/// The original files of all bundled modules.
pub(crate) struct Originals {
    oracle: Box<dyn TypeOracle>,
    bundles: FxHashMap<ModuleId, Bundle>,
}

struct Original {
    path: PathBuf,
    source: String,
    lines: Lines,
    /// Where the names are of the variables and functions whose types can be trusted.
    names: FxHashMap<u32, Span>,
    /// The same of those that can only be trusted to hold instances of a class, and of fields.
    holders: FxHashMap<u32, Span>,
    /// Where the names of classes with a `#name` are.
    classes: FxHashMap<u32, Span>,
    /// The assignments to properties whose names are calculated, by where they start.
    targets: FxHashMap<u32, Vec<Target>>,
    /// The values whose types can be trusted, by where they start.
    values: FxHashMap<u32, Vec<Value>>,
}

/// Where the names in a module that a bundler made come from.
struct Bundle {
    names: FxHashMap<u32, (usize, Span)>,
    holders: FxHashMap<u32, (usize, Span)>,
    /// What it calls the classes of the files.
    classes: Vec<(usize, Span, String)>,
    /// The same for what is assigned properties whose names are calculated.
    targets: FxHashMap<u32, (usize, Vec<Target>)>,
    /// The same for values.
    values: FxHashMap<u32, (usize, Vec<Value>)>,
}

impl Originals {
    /// Finds the files of the modules that have source maps, if there are any, and their classes.
    pub fn of(modules: &[Module], root: &Path) -> Option<(Self, Classes)> {
        let mut files: Vec<Original> = Vec::new();
        let mut by_path: FxHashMap<PathBuf, Option<usize>> = FxHashMap::default();
        let mut bundles = FxHashMap::default();
        for module in modules.iter().filter(|it| !it.source_type.is_typescript()) {
            if let Some(bundle) = Bundle::of(module, &mut files, &mut by_path) {
                bundles.insert(module.id, bundle);
            }
        }
        if bundles.is_empty() {
            return None;
        }
        let mut oracle = default_oracle();
        let sources: Vec<SourceText<'_>> = files
            .iter()
            .enumerate()
            .map(|(index, file)| SourceText {
                module: id(index),
                path: &file.path,
                source: &file.source,
            })
            .collect();
        oracle.load(&OracleInput {
            root,
            tsconfig: None,
            modules: &sources,
            check: true,
            check_js: true,
        });
        // A program that is compiled from TypeScript passes its checks. Nothing says so for a
        // library in JavaScript, whose authors may use other options.
        let is_wrong: Vec<bool> = files
            .iter()
            .enumerate()
            .map(|(index, file)| {
                !is_typescript(&file.path)
                    && oracle.diagnostics(id(index)).iter().any(|it| {
                        let code = it.code.as_deref();
                        code.is_some_and(|code| CONTRADICTIONS.contains(&code))
                    })
            })
            .collect();
        for bundle in bundles.values_mut() {
            bundle.names.retain(|_, (file, _)| !is_wrong[*file]);
            bundle.holders.retain(|_, (file, _)| !is_wrong[*file]);
            bundle.targets.retain(|_, (file, _)| !is_wrong[*file]);
            bundle.values.retain(|_, (file, _)| !is_wrong[*file]);
        }
        // Two bundles can both have a copy of a class.
        let mut names: FxHashMap<ClassId, Vec<String>> = FxHashMap::default();
        let mut declarations: FxHashMap<ModuleId, Vec<(Span, NodeId)>> = FxHashMap::default();
        for (file, span, name) in bundles.values().flat_map(|it| &it.classes) {
            let of_file = declarations.entry(id(*file)).or_default();
            let known = of_file.iter().find(|(at, _)| at == span);
            let node = known.map_or_else(|| NodeId::from_usize(of_file.len()), |(_, node)| *node);
            if known.is_none() {
                of_file.push((*span, node));
            }
            let class = ClassId {
                module: id(*file),
                node,
            };
            names.entry(class).or_default().push(name.clone());
        }
        for (file, declarations) in declarations {
            oracle.register_declarations(file, &declarations);
        }
        let sources = files.iter().filter_map(|file| {
            let source_type = SourceType::from_path(&file.path).ok()?;
            Some((&*file.source, source_type))
        });
        let names = names.into_iter().filter_map(|(class, mut names)| {
            let name = names.pop()?;
            names.is_empty().then_some((class, name))
        });
        let classes = Classes::of_originals(names.collect(), sources, modules);
        Some((Self { oracle, bundles }, classes))
    }

    /// The type that the variable or function whose name is at `span` in a bundled module is
    /// declared to have.
    pub fn symbol_type_at(&mut self, module: ModuleId, span: Span) -> Option<Type> {
        let (file, original) = *self.bundles.get(&module)?.names.get(&span.start)?;
        self.oracle.symbol_type_at(id(file), original)
    }

    /// The same for one, or a field, that can only be trusted to hold instances of a class.
    pub fn holder_type_at(&mut self, module: ModuleId, span: Span) -> Option<Type> {
        let (file, original) = *self.bundles.get(&module)?.holders.get(&span.start)?;
        self.oracle.symbol_type_at(id(file), original)
    }

    /// What an assignment in a bundled module can reach by the types of the original.
    pub fn written_at(&mut self, module: ModuleId, target: &Target) -> Option<Written> {
        let bundle = self.bundles.get(&module)?;
        let (file, originals) = bundle.targets.get(&target.span.start)?;
        // Several can start in one place: `a[b][c] = d[e] = f`.
        let mut same = originals.iter().filter(|it| it.path == target.path);
        let original = same.next()?;
        self.oracle.written_at(id(*file), original.span)
    }

    /// The type that the original declares for a value in a bundled module.
    pub fn value_type(&mut self, module: ModuleId, value: &Value, doubts: &Doubts) -> Option<Type> {
        let (file, originals) = self.bundles.get(&module)?.values.get(&value.span.start)?;
        let original = originals.iter().find(|it| it.path == value.path)?;
        let ty = self.oracle.type_at(id(*file), original.span)?;
        let oracle = &mut self.oracle;
        let mut type_at = |at| match at {
            At::Name(span) => oracle.symbol_type_at(id(*file), span),
            At::Value(span) => oracle.type_at(id(*file), span),
        };
        let can_trust = original.can_trust(doubts, &ty, &mut type_at);
        can_trust.then_some(ty)
    }

    /// Whether the module has original files.
    pub fn has(&self, module: ModuleId) -> bool {
        self.bundles.contains_key(&module)
    }
}

impl Original {
    /// The file at a path, unless a bundler has seen another one there.
    fn read(path: PathBuf, content: Option<&str>) -> Option<Self> {
        // What a framework makes of its own kinds of files has variables of other types, such as
        // the signals that Svelte makes of those in `.svelte.ts` files.
        let name = path.file_name()?.to_str()?;
        let (stem, extension) = name.rsplit_once('.')?;
        if !matches!(extension, "js" | "mjs" | "ts" | "mts") || stem.ends_with(".svelte") {
            return None;
        }
        let source = std::fs::read_to_string(&path).ok()?;
        if content.is_some_and(|content| content != source) {
            return None;
        }
        let source_type = SourceType::from_path(&path).ok()?;
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, &source, source_type).parse();
        let program = &parsed.program;
        // Without types in comments, JavaScript only has those that TypeScript guesses.
        let has_types = source_type.is_typescript()
            || program.comments.iter().any(|it| {
                it.is_jsdoc() && {
                    let text = it.content_span().source_text(&source);
                    ["@param {", "@type {", "@returns {", "@return {"]
                        .iter()
                        .any(|tag| text.contains(tag))
                }
            });
        if !parsed.diagnostics.is_empty() || !has_types {
            return None;
        }
        let names = trusted_names(program);
        let names = names.into_iter().map(|it| (it.start, it)).collect();
        let holders = trusted_holders(program).into_iter();
        let holders = holders.map(|it| (it.start, it)).collect();
        let classes = classes_with_private_names(program).into_iter();
        let classes = classes.map(|it| (it.start, it)).collect();
        let mut targets: FxHashMap<u32, Vec<Target>> = FxHashMap::default();
        for target in trusted_targets(program) {
            targets.entry(target.span.start).or_default().push(target);
        }
        let mut values: FxHashMap<u32, Vec<Value>> = FxHashMap::default();
        for value in trusted_values(program) {
            values.entry(value.span.start).or_default().push(value);
        }
        let lines = Lines::of(&source);
        Some(Self {
            path,
            source,
            lines,
            names,
            holders,
            classes,
            targets,
            values,
        })
    }
}

impl Bundle {
    fn of(
        module: &Module,
        files: &mut Vec<Original>,
        by_path: &mut FxHashMap<PathBuf, Option<usize>>,
    ) -> Option<Self> {
        let folder = module.path.parent()?;
        let (_, name) = module
            .source
            .trim_end()
            .rsplit_once("//# sourceMappingURL=")?;
        let text = std::fs::read_to_string(folder.join(name)).ok()?;
        let map = SourceMap::from_json_string(&text).ok()?;
        let base = folder.join(map.get_source_root().unwrap_or_default());
        let known: Vec<Option<usize>> = map
            .get_sources()
            .zip(map.get_source_contents())
            .map(|(source, content)| {
                let path = resolved(&base.join(source?));
                *by_path.entry(path.clone()).or_insert_with(|| {
                    files.push(Original::read(path, content)?);
                    Some(files.len() - 1)
                })
            })
            .collect();
        let lines = Lines::of(&module.source);
        let mut names = FxHashMap::default();
        let mut holders = FxHashMap::default();
        let mut classes = Vec::new();
        let mut targets = FxHashMap::default();
        let mut values = FxHashMap::default();
        for token in map.get_tokens() {
            let Some((from, index, to)) = (|| {
                let index = (*known.get(token.get_source_id()? as usize)?)?;
                let file = &files[index];
                let from =
                    lines.offset(&module.source, token.get_dst_line(), token.get_dst_col())?;
                let to =
                    file.lines
                        .offset(&file.source, token.get_src_line(), token.get_src_col())?;
                Some((from, index, to))
            })() else {
                continue;
            };
            let file = &files[index];
            if let Some(found) = file.targets.get(&to) {
                // Some start a statement before the spaces of its line.
                let rest = &module.source[from as usize..];
                let spaces = rest.len() - rest.trim_start().len();
                let start = from + u32::try_from(spaces).unwrap_or_default();
                targets.insert(start, (index, found.clone()));
            }
            let is_same = |original: &Span| {
                let name = original.source_text(&file.source);
                let id = token.get_name_id();
                id.is_some_and(|id| map.get_name(id) == Some(name))
                    || is_renamed(name, &module.source[from as usize..])
            };
            if let Some(found) = file.values.get(&to) {
                values.insert(from, (index, found.clone()));
            }
            if let Some(&original) = file.names.get(&to).filter(|it| is_same(it)) {
                names.insert(from, (index, original));
            }
            if let Some(&original) = file.holders.get(&to).filter(|it| is_same(it)) {
                holders.insert(from, (index, original));
            }
            if let Some(&original) = file.classes.get(&to).filter(|it| is_same(it)) {
                let name = identifier(&module.source[from as usize..]);
                if !classes
                    .iter()
                    .any(|(file, at, _)| (*file, *at) == (index, original))
                {
                    classes.push((index, original, name.to_owned()));
                }
            }
        }
        Some(Self {
            names,
            holders,
            classes,
            targets,
            values,
        })
    }
}

/// The name that `text` starts with.
fn identifier(text: &str) -> &str {
    let is_part = |it: char| it.is_alphanumeric() || matches!(it, '_' | '$');
    &text[..text.find(|it| !is_part(it)).unwrap_or(text.len())]
}

/// Whether `text` starts with the name, or one that a bundler makes of it when two files have it.
/// Variables that a bundler adds have other names, though the map may lead to some variable.
fn is_renamed(name: &str, text: &str) -> bool {
    let Some(rest) = text.strip_prefix(name) else {
        return false;
    };
    let suffix = identifier(rest);
    let digits = suffix.strip_prefix(['$', '_']).unwrap_or(suffix);
    digits.bytes().all(|it| it.is_ascii_digit())
}

fn is_typescript(path: &Path) -> bool {
    SourceType::from_path(path).is_ok_and(SourceType::is_typescript)
}

/// Where the lines of a text start.
struct Lines(Vec<u32>);

impl Lines {
    fn of(text: &str) -> Self {
        let breaks = text.bytes().zip(1..).filter(|(byte, _)| *byte == b'\n');
        Self(
            std::iter::once(0)
                .chain(breaks.map(|(_, next)| next))
                .collect(),
        )
    }

    /// The offset of a column in UTF-16 code units.
    fn offset(&self, text: &str, line: u32, column: u32) -> Option<u32> {
        let start = *self.0.get(line as usize)?;
        let line = text[start as usize..].split('\n').next()?;
        if line.is_ascii() {
            return (column as usize <= line.len()).then_some(start + column);
        }
        let mut units = 0;
        for (offset, character) in line.char_indices() {
            if units == column {
                return Some(start + u32::try_from(offset).ok()?);
            }
            units += u32::try_from(character.len_utf16()).ok()?;
        }
        None
    }
}

/// Ids of original files are only known to their own oracle.
fn id(index: usize) -> ModuleId {
    ModuleId::new(u32::try_from(index).expect("file count fits u32"))
}

/// The path without `..`.
fn resolved(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            part => out.push(part),
        }
    }
    out
}
