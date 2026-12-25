//! Finding the modules that a program's workers run (`node:worker_threads`), or other processes of
//! it (`node:child_process`). Unlike imports they
//! are named by expressions, so this looks for the ways that programs commonly write a path next
//! to their own.

use std::path::{Path, PathBuf};

use oxc_ast::ast::{
    Argument, BinaryOperator, BindingPattern, CallExpression, Expression, NewExpression,
    ObjectExpression, Program, TemplateLiteral, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan as _, Span};
use rustc_hash::FxHashMap;

/// What an expression stands for, whatever happens at run time.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Known {
    Text(String),
    /// A path, or a `file:` URL.
    Path(PathBuf),
}

/// The files a module names that workers may run, and the workers whose module it doesn't say.
#[derive(Debug, Default)]
pub(crate) struct Found {
    pub paths: Vec<PathBuf>,
    pub unknown: Vec<Span>,
}

struct Finder<'p> {
    path: &'p Path,
    directory: &'p Path,
    /// Variables, by their names. One that hides another only adds a file too many.
    constants: FxHashMap<String, Known>,
    found: Found,
}

pub(crate) fn find(path: &Path, program: &Program<'_>) -> Found {
    let mut finder = Finder {
        path,
        directory: path.parent().unwrap_or(path),
        constants: FxHashMap::default(),
        found: Found::default(),
    };
    finder.visit_program(program);
    finder.found
}

/// The name that is called, without what it's a member of.
fn callee_name<'e>(callee: &'e Expression<'_>) -> Option<&'e str> {
    match callee {
        Expression::Identifier(it) => Some(&it.name),
        Expression::StaticMemberExpression(it) => Some(&it.property.name),
        _ => None,
    }
}

impl Finder<'_> {
    fn note(&mut self, path: PathBuf) {
        if !self.found.paths.contains(&path) {
            self.found.paths.push(path);
        }
    }

    /// Notes a path if it is of another file, which only some calls make.
    fn note_known(&mut self, known: Option<Known>) {
        if let Some(Known::Path(path)) = known
            && path != self.path
            && crate::is_module_path(&path)
        {
            self.note(path);
        }
    }

    /// Notes the module that the processes of a `node:cluster` run.
    fn note_exec(&mut self, settings: &ObjectExpression<'_>) {
        let exec = settings.properties.iter().find_map(|property| {
            let property = property.as_property()?;
            property
                .key
                .is_specific_static_name("exec")
                .then_some(&property.value)
        });
        match exec.and_then(|exec| self.known(exec)) {
            Some(Known::Text(text)) => {
                let path = join(self.directory, &text);
                self.note_known(Some(Known::Path(path)));
            }
            path => self.note_known(path),
        }
    }

    /// Notes the module that a worker or a process runs. Returns whether it says which.
    fn note_run(&mut self, module: &Expression<'_>) -> bool {
        match self.known(module) {
            Some(Known::Path(path)) if crate::is_module_path(&path) => self.note(path),
            // Relative to the directory the program runs in, which usually is its own.
            Some(Known::Text(text)) if text.starts_with("./") || text.starts_with("../") => {
                self.note(join(self.directory, &text));
            }
            _ => return false,
        }
        true
    }

    fn arguments(&self, arguments: &[Argument<'_>]) -> Option<Vec<Known>> {
        arguments
            .iter()
            .map(|argument| self.known(argument.as_expression()?))
            .collect()
    }

    fn known(&self, expression: &Expression<'_>) -> Option<Known> {
        match expression.get_inner_expression() {
            Expression::StringLiteral(it) => Some(Known::Text(it.value.as_str()?.to_owned())),
            Expression::TemplateLiteral(it) => self.known_template(it),
            Expression::Identifier(it) => match &*it.name {
                "__filename" => Some(Known::Path(self.path.to_owned())),
                "__dirname" if !self.constants.contains_key("__dirname") => {
                    Some(Known::Path(self.directory.to_owned()))
                }
                name => self.constants.get(name).cloned(),
            },
            Expression::StaticMemberExpression(it) => {
                let name = &*it.property.name;
                if matches!(it.object, Expression::ImportMeta(_)) {
                    return match name {
                        "url" | "filename" => Some(Known::Path(self.path.to_owned())),
                        "dirname" => Some(Known::Path(self.directory.to_owned())),
                        _ => None,
                    };
                }
                matches!(name, "href" | "pathname").then(|| self.known(&it.object))?
            }
            Expression::BinaryExpression(it) if it.operator == BinaryOperator::Addition => {
                append(self.known(&it.left)?, &self.known(&it.right)?)
            }
            Expression::NewExpression(it) => self.known_url(it),
            Expression::CallExpression(it) => self.known_call(it),
            _ => None,
        }
    }

    fn known_template(&self, it: &TemplateLiteral<'_>) -> Option<Known> {
        let mut parts = it
            .quasis
            .iter()
            .map(|part| part.value.cooked.as_ref()?.as_str());
        let mut known = Known::Text(parts.next()??.to_owned());
        for (expression, text) in it.expressions.iter().zip(parts) {
            let value = self.known(expression)?;
            known = if known == Known::Text(String::new()) {
                value
            } else {
                append(known, &value)?
            };
            known = append(known, &Known::Text(text?.to_owned()))?;
        }
        Some(known)
    }

    /// `new URL(path, base)`.
    fn known_url(&self, it: &NewExpression<'_>) -> Option<Known> {
        if callee_name(&it.callee) != Some("URL") {
            return None;
        }
        match self.arguments(&it.arguments)?.as_slice() {
            [url @ Known::Path(_)] => Some(url.clone()),
            [Known::Text(url), Known::Path(base)] if !url.contains(':') => {
                Some(Known::Path(join(base.parent()?, url)))
            }
            _ => None,
        }
    }

    /// The functions of `node:path` and `node:url` that make paths.
    fn known_call(&self, it: &CallExpression<'_>) -> Option<Known> {
        let name = callee_name(&it.callee)?;
        if name == "toString" {
            let Expression::StaticMemberExpression(callee) = &it.callee else {
                return None;
            };
            return self.known(&callee.object);
        }
        let arguments = self.arguments(&it.arguments)?;
        match (name, arguments.as_slice()) {
            ("fileURLToPath" | "pathToFileURL" | "String", [path @ Known::Path(_)]) => {
                Some(path.clone())
            }
            ("dirname", [Known::Path(path)]) => Some(Known::Path(path.parent()?.to_owned())),
            ("join" | "resolve", [Known::Path(first), rest @ ..]) => {
                let mut path = first.clone();
                for part in rest {
                    let Known::Text(part) = part else {
                        return None;
                    };
                    path = join(&path, part);
                }
                Some(Known::Path(path))
            }
            _ => None,
        }
    }
}

/// Adds the parts of a relative path to another one.
fn join(base: &Path, relative: &str) -> PathBuf {
    let mut path = base.to_owned();
    for part in relative.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                path.pop();
            }
            part => path.push(part),
        }
    }
    path
}

/// A path or text with more text after it.
fn append(start: Known, end: &Known) -> Option<Known> {
    match (start, end) {
        (Known::Text(start), Known::Text(end)) => Some(Known::Text(start + end)),
        (path @ Known::Path(_), Known::Text(end)) if end.is_empty() => Some(path),
        (Known::Path(start), Known::Text(end)) if end.starts_with('/') => {
            Some(Known::Path(join(&start, end)))
        }
        _ => None,
    }
}

impl<'a> Visit<'a> for Finder<'_> {
    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        walk::walk_variable_declarator(self, it);
        if let BindingPattern::BindingIdentifier(name) = &it.id
            && let Some(init) = &it.init
            && let Some(known) = self.known(init)
        {
            self.constants.insert(name.name.to_string(), known);
        }
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        walk::walk_new_expression(self, it);
        let name = callee_name(&it.callee);
        if name == Some("URL") {
            self.note_known(self.known_url(it));
            return;
        }
        let Some(module) = it.arguments.first().and_then(Argument::as_expression) else {
            return;
        };
        if !self.note_run(module) && name == Some("Worker") {
            self.found.unknown.push(module.span());
        }
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        walk::walk_call_expression(self, it);
        let name = callee_name(&it.callee);
        if let (Some("setupPrimary" | "setupMaster"), [Argument::ObjectExpression(settings)]) =
            (name, &it.arguments[..])
        {
            self.note_exec(settings);
        }
        // Of `spawn` the arguments say what runs, if this program does.
        let module = match (name, &it.arguments[..]) {
            (Some("fork"), [module, ..]) => module.as_expression(),
            (Some("spawn" | "spawnSync" | "execFile" | "execFileSync"), [_, arguments, ..]) => {
                match arguments.as_expression() {
                    Some(Expression::ArrayExpression(own)) => {
                        let first = own.elements.first();
                        first.and_then(|first| first.as_expression())
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        if let Some(module) = module {
            self.note_run(module);
        }
        if !matches!(name, Some("fileURLToPath" | "String")) {
            self.note_known(self.known_call(it));
        }
    }

    fn visit_template_literal(&mut self, it: &TemplateLiteral<'a>) {
        walk::walk_template_literal(self, it);
        self.note_known(self.known_template(it));
    }
}

#[cfg(test)]
mod tests {
    use oxc_allocator::Allocator;
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    use super::*;

    fn found(source: &str) -> (Vec<String>, usize) {
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, source, SourceType::ts()).parse();
        let found = find(Path::new("/app/src/main.ts"), &parsed.program);
        let paths = found.paths.iter().map(|path| path.display().to_string());
        (paths.collect(), found.unknown.len())
    }

    #[test]
    fn finds_the_modules_of_workers() {
        for source in [
            "new Worker(new URL('./w.js', import.meta.url))",
            "new Worker('./w.js')",
            "const file = new URL('w.js', import.meta.url); new Worker(file)",
            "new Worker(join(import.meta.dirname, 'w.js'))",
            "new Worker(path.resolve(__dirname, '../src', 'w.js'))",
            "const __dirname = path.dirname(fileURLToPath(import.meta.url)); start(`${__dirname}/w.js`)",
            "threads.start(new URL('../src/w.js', import.meta.url).href)",
        ] {
            assert_eq!(
                found(source),
                (vec!["/app/src/w.js".to_owned()], 0),
                "{source}"
            );
        }
    }

    #[test]
    fn finds_the_modules_of_processes() {
        for source in [
            "fork('./w.js')",
            "child_process.fork(join(__dirname, 'w.js'), ['a'])",
            "cluster.setupPrimary({ exec: 'w.js', silent: true })",
            "spawn(process.execPath, ['../src/w.js'])",
            "execFileSync(process.execPath, [fileURLToPath(new URL('w.js', import.meta.url))])",
        ] {
            assert_eq!(
                found(source),
                (vec!["/app/src/w.js".to_owned()], 0),
                "{source}"
            );
        }
        assert_eq!(found("fork(name); spawn('ls', ['-l'])"), (vec![], 0));
    }

    #[test]
    fn a_worker_can_run_its_own_module() {
        for source in [
            "new Worker(new URL(import.meta.url))",
            "new Worker(import.meta.filename)",
            "new Worker(fileURLToPath(import.meta.url))",
        ] {
            assert_eq!(
                found(source),
                (vec!["/app/src/main.ts".to_owned()], 0),
                "{source}"
            );
        }
        assert_eq!(found("log(import.meta.filename)"), (vec![], 0));
    }

    #[test]
    fn says_which_workers_it_cannot_tell() {
        assert_eq!(found("new Worker(process.argv[2])"), (vec![], 1));
        assert_eq!(
            found("new URL('./data.json', import.meta.url)"),
            (vec![], 0)
        );
    }
}
