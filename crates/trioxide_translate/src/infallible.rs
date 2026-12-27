//! Functions that can't throw, as Rust functions that return their value.
//!
//! Lowering makes every function return a `js::Completion`, as most of what JavaScript does can
//! throw. This looks at the Rust of the whole program afterwards: where nothing in a function has
//! a `?` or an `Err`, other than for calls of functions that can't throw either, there is nothing
//! to tell its callers. The same goes for the check of the stack's depth, which only functions
//! that could run again before they return need.
//!
//! Rust checks the result: a function that this got wrong doesn't compile.

use proc_macro2::Span;
use rustc_hash::{FxHashMap, FxHashSet};
use syn::{
    Block, Expr, ExprAsync, ExprCall, ExprClosure, ExprMethodCall, ExprPath, ExprReturn, ExprTry,
    File, GenericArgument, Ident, ImplItem, Item, ItemFn, Macro, Path, PathArguments, PathSegment,
    ReturnType, Stmt, Type, TypePath, token,
    visit::{self, Visit},
    visit_mut::{self, VisitMut},
};

use crate::stack;

/// A function by its number.
pub type FunctionId = usize;

/// The functions at the top level of the program's modules, by module and name.
pub type Functions = FxHashMap<(String, String), FunctionId>;

/// Has the functions in `files`, which are named after their modules, return their value instead
/// of a completion if they can't throw.
pub fn lower(files: &mut [(String, File)]) {
    let functions = functions(files);
    let mut found: Vec<Found> = Vec::new();
    found.resize_with(functions.len(), Found::default);
    let mut kept = FxHashSet::default();
    let mut methods = Vec::new();
    for (module, file) in &*files {
        for item in &file.items {
            let mut finder = Finder {
                module,
                functions: &functions,
                found: Found::default(),
                kept: &mut kept,
                nested: 0,
            };
            match item {
                Item::Fn(it) => {
                    finder.function(it);
                    found[functions[&(module.clone(), it.sig.ident.to_string())]] = finder.found;
                }
                Item::Impl(it) => {
                    for item in &it.items {
                        if let ImplItem::Fn(it) = item {
                            finder.visit_block(&it.block);
                            let name = it.sig.ident.to_string();
                            methods.push((name, std::mem::take(&mut finder.found)));
                        }
                    }
                }
                it => finder.visit_item(it),
            }
        }
    }
    let calm = calm(&found, &methods);
    let plain = plain(&found, &calm, &kept);
    for (module, file) in files {
        let mut changer = Changer {
            module,
            functions: &functions,
            calm: &calm,
            plain: &plain,
            returns_value: false,
        };
        for item in &mut file.items {
            match item {
                Item::Fn(it) => changer.function(it),
                it => changer.visit_item_mut(it),
            }
        }
    }
}

/// The functions at the top level of `files`, numbered.
pub fn functions(files: &[(String, File)]) -> Functions {
    let mut functions = Functions::default();
    for (module, file) in files {
        for item in &file.items {
            if let Item::Fn(it) = item {
                let id = functions.len();
                functions.insert((module.clone(), it.sig.ident.to_string()), id);
            }
        }
    }
    functions
}

/// What matters about a function.
#[derive(Default)]
struct Found {
    /// Whether it returns a completion that callers get at once.
    returns_completion: bool,
    checks_depth: bool,
    /// Whether something else than another function of the program can make it throw.
    throws: bool,
    /// The functions whose completions it passes on.
    passes_on: Vec<FunctionId>,
    /// The functions that it or closures in it mention.
    uses: Vec<FunctionId>,
    /// The names of the methods that it calls.
    methods: FxHashSet<String>,
    /// Whether it uses something that could run any function.
    is_noisy: bool,
}

/// The functions that nothing they do can run again, and that only call such.
fn calm(found: &[Found], methods: &[(String, Found)]) -> Vec<bool> {
    let mut calm = vec![false; found.len()];
    // Methods of generated types are known by their names alone.
    let mut noisy: FxHashSet<&str> = methods.iter().map(|(name, _)| name.as_str()).collect();
    loop {
        let is_calm = |it: &Found, calm: &[bool], noisy: &FxHashSet<&str>| {
            !it.is_noisy
                && it.uses.iter().all(|it| calm[*it])
                && !it.methods.iter().any(|it| noisy.contains(it.as_str()))
        };
        let mut has_changed = false;
        for (id, it) in found.iter().enumerate() {
            if !calm[id] && is_calm(it, &calm, &noisy) {
                calm[id] = true;
                has_changed = true;
            }
        }
        let still = methods.iter().filter(|(_, it)| !is_calm(it, &calm, &noisy));
        let still: FxHashSet<&str> = still.map(|(name, _)| name.as_str()).collect();
        has_changed |= still.len() < noisy.len();
        noisy = still;
        if !has_changed {
            return calm;
        }
    }
}

/// The functions that can return their value instead of a completion.
fn plain(found: &[Found], calm: &[bool], kept: &FxHashSet<FunctionId>) -> Vec<bool> {
    let mut plain: Vec<bool> = found
        .iter()
        .enumerate()
        .map(|(id, it)| {
            it.returns_completion
                && !it.throws
                && (!it.checks_depth || calm[id])
                && !kept.contains(&id)
        })
        .collect();
    loop {
        let mut has_changed = false;
        for (id, it) in found.iter().enumerate() {
            let is_plain = |other: &FunctionId| plain[*other] || !found[*other].returns_completion;
            if plain[id] && !it.passes_on.iter().all(is_plain) {
                plain[id] = false;
                has_changed = true;
            }
        }
        if !has_changed {
            return plain;
        }
    }
}

/// The function that a path in a module is the name of.
pub fn named(path: &Path, module: &str, functions: &Functions) -> Option<FunctionId> {
    let mut segments = path.segments.iter().map(|it| it.ident.to_string());
    let module = match segments.next()?.as_str() {
        "self" => module.to_owned(),
        "crate" => segments.next()?,
        _ => return None,
    };
    let function = segments.next()?;
    functions.get(&(module, function)).copied()
}

/// The function that an expression calls.
pub fn called(it: &Expr, module: &str, functions: &Functions) -> Option<FunctionId> {
    let Expr::Call(it) = it else { return None };
    let Expr::Path(it) = &*it.func else {
        return None;
    };
    named(&it.path, module, functions)
}

pub fn is_path(it: &Path, names: &[&str]) -> bool {
    it.segments.len() == names.len() && it.segments.iter().zip(names).all(|(a, b)| a.ident == b)
}

/// Whether an expression calls a function with this path.
pub fn calls(it: &Expr, names: &[&str]) -> bool {
    matches!(it, Expr::Call(it)
        if matches!(&*it.func, Expr::Path(it) if is_path(&it.path, names)))
}

/// Whether this is `let _depth = js::Depth::enter()?;`.
fn is_depth_check(it: &Stmt) -> bool {
    matches!(it, Stmt::Local(it)
        if it.init.as_ref().is_some_and(|it| matches!(&*it.expr, Expr::Try(it)
            if calls(&it.expr, &["js", "Depth", "enter"]))))
}

/// The type in a `js::Completion<T>`, or `None` inside if it is the default one.
#[expect(
    clippy::option_option,
    reason = "not a completion, or one without a type"
)]
pub fn completion(it: &ReturnType) -> Option<Option<&Type>> {
    let ReturnType::Type(_, ty) = it else {
        return None;
    };
    let Type::Path(it) = &**ty else { return None };
    if !is_path(&it.path, &["js", "Completion"]) {
        return None;
    }
    match &it.path.segments.last()?.arguments {
        PathArguments::AngleBracketed(it) => match it.args.first()? {
            GenericArgument::Type(it) => Some(Some(it)),
            _ => None,
        },
        _ => Some(None),
    }
}

/// Collects what matters about a function.
struct Finder<'f> {
    module: &'f str,
    functions: &'f Functions,
    found: Found,
    /// Functions used as values or by macros, which this can't change.
    kept: &'f mut FxHashSet<FunctionId>,
    /// How many closures, `async` blocks and inner functions this is in, which have completions of their own.
    nested: usize,
}

impl Finder<'_> {
    fn function(&mut self, it: &ItemFn) {
        // `js::module_environment!` calls a module's `evaluate`.
        self.found.returns_completion = it.sig.asyncness.is_none()
            && it.sig.ident != "evaluate"
            && completion(&it.sig.output).is_some();
        // The check comes first.
        let mut statements = &it.block.stmts[..];
        if let [first, rest @ ..] = statements
            && is_depth_check(first)
        {
            self.found.checks_depth = true;
            statements = rest;
        }
        for it in statements {
            self.visit_stmt(it);
        }
        if self.found.returns_completion {
            self.end(&it.block);
        }
    }

    /// Goes through what a block evaluates to, which the function returns.
    fn end(&mut self, it: &Block) {
        if let Some(Stmt::Expr(it, None)) = it.stmts.last() {
            self.returned(it);
        }
    }

    fn returned(&mut self, it: &Expr) {
        if let Some(function) = called(it, self.module, self.functions) {
            self.found.passes_on.push(function);
            return;
        }
        match it {
            Expr::Return(_) => {}
            Expr::Paren(it) => self.returned(&it.expr),
            Expr::Block(it) if it.label.is_none() => self.end(&it.block),
            Expr::If(it) => {
                self.end(&it.then_branch);
                if let Some((_, it)) = &it.else_branch {
                    self.returned(it);
                }
            }
            Expr::Match(it) => {
                for arm in &it.arms {
                    self.returned(&arm.body);
                }
            }
            it => self.found.throws |= !calls(it, &["Ok"]),
        }
    }
}

impl<'ast> Visit<'ast> for Finder<'_> {
    // One in another function.
    fn visit_item_fn(&mut self, it: &'ast ItemFn) {
        self.nested += 1;
        visit::visit_item_fn(self, it);
        self.nested -= 1;
    }

    fn visit_expr_closure(&mut self, it: &'ast ExprClosure) {
        self.nested += 1;
        visit::visit_expr_closure(self, it);
        self.nested -= 1;
    }

    fn visit_expr_async(&mut self, it: &'ast ExprAsync) {
        self.nested += 1;
        visit::visit_expr_async(self, it);
        self.nested -= 1;
    }

    fn visit_expr_try(&mut self, it: &'ast ExprTry) {
        if self.nested == 0 {
            match called(&it.expr, self.module, self.functions) {
                Some(function) => self.found.passes_on.push(function),
                None => self.found.throws = true,
            }
        }
        visit::visit_expr_try(self, it);
    }

    fn visit_expr_return(&mut self, it: &'ast ExprReturn) {
        if self.nested == 0
            && let Some(it) = &it.expr
        {
            self.returned(it);
        }
        visit::visit_expr_return(self, it);
    }

    fn visit_expr_call(&mut self, it: &'ast ExprCall) {
        self.found.is_noisy |= match &*it.func {
            // The closures that variables hold are those of functions that wait for this, and
            // what they call counts there.
            Expr::Path(it) => {
                let is_known = named(&it.path, self.module, self.functions).is_some();
                let first = &it.path.segments[0].ident;
                !is_known && (first == "self" || first == "crate" || first == "super")
            }
            Expr::Closure(_) => false,
            Expr::Paren(it) => !matches!(&*it.expr, Expr::Closure(_)),
            // Anything can be in a field.
            _ => true,
        };
        let function = match &*it.func {
            Expr::Path(it) => named(&it.path, self.module, self.functions),
            _ => None,
        };
        if let Some(function) = function {
            self.found.uses.push(function);
            for it in &it.args {
                self.visit_expr(it);
            }
        } else {
            visit::visit_expr_call(self, it);
        }
    }

    fn visit_expr_method_call(&mut self, it: &'ast ExprMethodCall) {
        let name = it.method.to_string();
        self.found.is_noisy |= stack::runs_functions(&name);
        self.found.methods.insert(name);
        visit::visit_expr_method_call(self, it);
    }

    fn visit_path(&mut self, it: &'ast Path) {
        if it.segments.len() > 1 && it.segments[0].ident == "js" {
            self.found.is_noisy |= !stack::is_quiet(&it.segments[1].ident.to_string());
        }
        // Something else than a call wants the function as it is.
        let function = match it.get_ident() {
            Some(it) => {
                let name = (self.module.to_owned(), it.to_string());
                self.functions.get(&name).copied()
            }
            None => named(it, self.module, self.functions),
        };
        self.found.uses.extend(function);
        self.kept.extend(function);
        visit::visit_path(self, it);
    }

    fn visit_macro(&mut self, it: &'ast Macro) {
        self.visit_path(&it.path);
        for function in in_macro(it, self.module, self.functions) {
            self.kept.insert(function);
            self.found.uses.push(function);
        }
        let tokens = it.tokens.to_string();
        let mut words = words(&tokens);
        while let Some(word) = words.next() {
            self.found.is_noisy |=
                word == "js" && words.clone().next().is_none_or(|it| !stack::is_quiet(it));
        }
    }
}

/// The names and numbers in the text of a macro's tokens.
fn words(tokens: &str) -> impl Iterator<Item = &str> + Clone {
    tokens
        .split(|it: char| !it.is_alphanumeric() && it != '_')
        .filter(|it| !it.is_empty())
}

/// The functions that a macro's tokens name.
pub fn in_macro(it: &Macro, module: &str, functions: &Functions) -> Vec<FunctionId> {
    let tokens = it.tokens.to_string();
    let words: Vec<&str> = words(&tokens).collect();
    let word = |index: usize| words.get(index).map(|it| (*it).to_owned());
    let name = |(index, it): (usize, &&str)| match *it {
        "self" => word(index + 1).map(|name| (module.to_owned(), name)),
        "crate" => word(index + 1).zip(word(index + 2)),
        _ => None,
    };
    let names = words.iter().enumerate().filter_map(name);
    names.filter_map(|it| functions.get(&it).copied()).collect()
}

/// Changes the functions and what calls them.
struct Changer<'f> {
    module: &'f str,
    functions: &'f Functions,
    calm: &'f [bool],
    plain: &'f [bool],
    /// Whether this is in a function that returns its value now, and not in a closure.
    returns_value: bool,
}

impl Changer<'_> {
    /// Whether an expression calls a function that returns its value now.
    fn is_plain(&self, it: &Expr) -> bool {
        called(it, self.module, self.functions).is_some_and(|it| self.plain[it])
    }

    /// Changes a function at the top level of a module.
    fn function(&mut self, it: &mut ItemFn) {
        let name = (self.module.to_owned(), it.sig.ident.to_string());
        let id = self.functions[&name];
        if self.calm[id] && it.block.stmts.first().is_some_and(is_depth_check) {
            it.block.stmts.remove(0);
        }
        self.returns_value = self.plain[id];
        if self.returns_value {
            it.sig.output = value_type(&it.sig.output);
            self.end(&mut it.block);
        }
        self.visit_block_mut(&mut it.block);
        self.returns_value = false;
    }

    /// Changes what a block evaluates to from a completion to its value.
    fn end(&self, it: &mut Block) {
        if let Some(Stmt::Expr(it, None)) = it.stmts.last_mut() {
            self.returned(it);
        }
        if let Some(Stmt::Expr(Expr::Tuple(end), None)) = it.stmts.last()
            && end.elems.is_empty()
        {
            it.stmts.pop();
        }
    }

    fn returned(&self, it: &mut Expr) {
        match it {
            Expr::Paren(it) => self.returned(&mut it.expr),
            Expr::Block(it) => self.end(&mut it.block),
            Expr::If(it) => {
                self.end(&mut it.then_branch);
                if let Some((_, it)) = &mut it.else_branch {
                    self.returned(it);
                }
            }
            Expr::Match(it) => {
                for arm in &mut it.arms {
                    self.returned(&mut arm.body);
                }
            }
            Expr::Call(call) if matches!(&*call.func, Expr::Path(it) if it.path.is_ident("Ok")) => {
                if let Some(value) = call.args.pop() {
                    *it = value;
                }
            }
            // The visit takes the `?` away again, and gives calls without one a completion.
            it if self.is_plain(it) => {
                let call = std::mem::replace(it, Expr::PLACEHOLDER);
                *it = Expr::Try(ExprTry {
                    attrs: Vec::new(),
                    expr: Box::new(call),
                    question_token: token::Question::default(),
                });
            }
            _ => {}
        }
    }
}

impl VisitMut for Changer<'_> {
    // One in another function.
    fn visit_item_fn_mut(&mut self, it: &mut ItemFn) {
        let outer = std::mem::take(&mut self.returns_value);
        visit_mut::visit_item_fn_mut(self, it);
        self.returns_value = outer;
    }

    fn visit_expr_closure_mut(&mut self, it: &mut ExprClosure) {
        let outer = std::mem::take(&mut self.returns_value);
        visit_mut::visit_expr_closure_mut(self, it);
        self.returns_value = outer;
    }

    fn visit_expr_async_mut(&mut self, it: &mut ExprAsync) {
        let outer = std::mem::take(&mut self.returns_value);
        visit_mut::visit_expr_async_mut(self, it);
        self.returns_value = outer;
    }

    fn visit_expr_return_mut(&mut self, it: &mut ExprReturn) {
        if self.returns_value
            && let Some(it) = &mut it.expr
        {
            self.returned(it);
        }
        visit_mut::visit_expr_return_mut(self, it);
    }

    fn visit_expr_mut(&mut self, it: &mut Expr) {
        if let Expr::Try(tried) = it
            && self.is_plain(&tried.expr)
        {
            let mut call = std::mem::replace(&mut *tried.expr, Expr::PLACEHOLDER);
            visit_mut::visit_expr_mut(self, &mut call);
            *it = call;
        } else if self.is_plain(it) {
            visit_mut::visit_expr_mut(self, it);
            let call = std::mem::replace(it, Expr::PLACEHOLDER);
            *it = completed(call);
        } else {
            visit_mut::visit_expr_mut(self, it);
        }
    }
}

fn path(names: &[&str]) -> Path {
    let segments = names.iter().map(|name| Ident::new(name, Span::call_site()));
    Path {
        leading_colon: None,
        segments: segments.map(PathSegment::from).collect(),
    }
}

/// The type of the value in a completion.
fn value_type(it: &ReturnType) -> ReturnType {
    let value = match completion(it) {
        Some(Some(Type::Tuple(it))) if it.elems.is_empty() => return ReturnType::Default,
        Some(Some(it)) => it.clone(),
        _ => Type::Path(TypePath {
            attrs: Vec::new(),
            qself: None,
            path: path(&["js", "Value"]),
        }),
    };
    ReturnType::Type(token::RArrow::default(), Box::new(value))
}

/// `js::Completion::Ok(value)`.
fn completed(value: Expr) -> Expr {
    Expr::Call(ExprCall {
        attrs: Vec::new(),
        func: Box::new(Expr::Path(ExprPath {
            attrs: Vec::new(),
            qself: None,
            path: path(&["js", "Completion", "Ok"]),
        })),
        paren_token: token::Paren::default(),
        args: std::iter::once(value).collect(),
    })
}
