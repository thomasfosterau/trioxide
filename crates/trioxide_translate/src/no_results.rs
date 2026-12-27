//! Functions that only return `undefined`, as Rust functions without a result.
//!
//! Lowering makes every function without a type of its own return a `js::Value`. Callers of one
//! that only returns `undefined` would get that value in memory, and drop it, nearly always
//! without looking at it. This looks at the Rust of the whole program afterwards, and has such
//! functions return a `js::Completion<()>`.
//!
//! Rust checks the result: a function that this got wrong doesn't compile.

use rustc_hash::FxHashSet;
use syn::{
    Block, Expr, ExprAsync, ExprClosure, ExprReturn, File, Item, ItemFn, Macro, Path, ReturnType,
    Stmt,
    parse::Parse,
    token,
    visit::{self, Visit},
    visit_mut::{self, VisitMut},
};

use crate::infallible::{FunctionId, Functions, called, calls, completion, functions, is_path};
use crate::infallible::{in_macro, named};

/// Has the functions in `files`, which are named after their modules, return nothing if all they
/// return is `undefined`.
pub fn lower(files: &mut [(String, File)]) {
    let functions = functions(files);
    let mut found: Vec<Found> = Vec::new();
    found.resize_with(functions.len(), Found::default);
    let mut kept = FxHashSet::default();
    for (module, file) in &*files {
        for item in &file.items {
            let mut finder = Finder {
                module,
                functions: &functions,
                found: Found::default(),
                kept: &mut kept,
                nested: 0,
            };
            if let Item::Fn(it) = item {
                finder.function(it);
                found[functions[&(module.clone(), it.sig.ident.to_string())]] = finder.found;
            } else {
                finder.visit_item(item);
            }
        }
    }
    let empty = empty(&found, &kept);
    for (module, file) in files {
        let mut changer = Changer {
            module,
            functions: &functions,
            empty: &empty,
            is_empty: false,
        };
        for item in &mut file.items {
            match item {
                Item::Fn(it) => changer.function(it),
                it => changer.visit_item_mut(it),
            }
        }
    }
}

/// What a function returns.
#[derive(Default)]
struct Found {
    /// Whether that is a completion with a value of any type.
    returns_value: bool,
    /// Whether it can be something else than `undefined`, apart from what `passes_on` return.
    has_result: bool,
    /// The functions whose results it returns.
    passes_on: Vec<FunctionId>,
}

/// The functions that only return `undefined`.
fn empty(found: &[Found], kept: &FxHashSet<FunctionId>) -> Vec<bool> {
    let mut empty: Vec<bool> = found
        .iter()
        .enumerate()
        .map(|(id, it)| it.returns_value && !it.has_result && !kept.contains(&id))
        .collect();
    loop {
        let mut has_changed = false;
        for (id, it) in found.iter().enumerate() {
            if empty[id] && !it.passes_on.iter().all(|it| empty[*it]) {
                empty[id] = false;
                has_changed = true;
            }
        }
        if !has_changed {
            return empty;
        }
    }
}

/// Whether this is `js::Completion` or `js::Completion<js::Value>`.
fn returns_value(it: &ReturnType) -> bool {
    match completion(it) {
        Some(None) => true,
        Some(Some(syn::Type::Path(it))) => is_path(&it.path, &["js", "Value"]),
        _ => false,
    }
}

/// What is in an `Ok(…)`.
fn completed(it: &Expr) -> Option<&Expr> {
    match it {
        Expr::Call(call) if calls(it, &["Ok"]) => call.args.first(),
        _ => None,
    }
}

fn is_undefined(it: &Expr) -> bool {
    matches!(it, Expr::Path(it) if is_path(&it.path, &["js", "Value", "Undefined"]))
}

/// Collects what functions return.
struct Finder<'f> {
    module: &'f str,
    functions: &'f Functions,
    found: Found,
    /// Functions used as values or by macros, which this can't change.
    kept: &'f mut FxHashSet<FunctionId>,
    /// How many closures, `async` blocks and inner functions this is in, which return on their own.
    nested: usize,
}

impl Finder<'_> {
    fn function(&mut self, it: &ItemFn) {
        self.found.returns_value = it.sig.asyncness.is_none() && returns_value(&it.sig.output);
        self.visit_block(&it.block);
        if self.found.returns_value {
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
        // `Ok(f()?)` is `f()`.
        let passed = match completed(it) {
            Some(Expr::Try(it)) => &it.expr,
            _ => it,
        };
        if let Some(function) = called(passed, self.module, self.functions) {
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
            it => {
                let is_empty = completed(it).is_some_and(is_undefined) || calls(it, &["Err"]);
                self.found.has_result |= !is_empty;
            }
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

    fn visit_expr_return(&mut self, it: &'ast ExprReturn) {
        if self.nested == 0
            && let Some(it) = &it.expr
        {
            self.returned(it);
        }
        visit::visit_expr_return(self, it);
    }

    fn visit_expr_call(&mut self, it: &'ast syn::ExprCall) {
        let is_known = matches!(&*it.func, Expr::Path(it)
            if named(&it.path, self.module, self.functions).is_some());
        if is_known {
            for it in &it.args {
                self.visit_expr(it);
            }
        } else {
            visit::visit_expr_call(self, it);
        }
    }

    fn visit_path(&mut self, it: &'ast Path) {
        // Something else than a call wants the function as it is.
        let function = match it.get_ident() {
            Some(it) => {
                let name = (self.module.to_owned(), it.to_string());
                self.functions.get(&name).copied()
            }
            None => named(it, self.module, self.functions),
        };
        self.kept.extend(function);
        visit::visit_path(self, it);
    }

    fn visit_macro(&mut self, it: &'ast Macro) {
        self.visit_path(&it.path);
        self.kept.extend(in_macro(it, self.module, self.functions));
    }
}

/// Changes the functions and what calls them.
struct Changer<'f> {
    module: &'f str,
    functions: &'f Functions,
    empty: &'f [bool],
    /// Whether this is in a function that returns nothing now, and not in a closure.
    is_empty: bool,
}

impl Changer<'_> {
    /// Whether an expression calls a function that returns nothing now.
    fn calls_empty(&self, it: &Expr) -> bool {
        called(it, self.module, self.functions).is_some_and(|it| self.empty[it])
    }

    /// Changes a function at the top level of a module.
    fn function(&mut self, it: &mut ItemFn) {
        let name = (self.module.to_owned(), it.sig.ident.to_string());
        self.is_empty = self.empty[self.functions[&name]];
        if self.is_empty {
            it.sig.output = parsed("-> js::Completion<()>");
            self.visit_end(&mut it.block);
        } else {
            self.visit_block_mut(&mut it.block);
        }
        self.is_empty = false;
    }

    /// Changes a block that the function returns the value of.
    fn visit_end(&mut self, it: &mut Block) {
        let last = match it.stmts.last_mut() {
            Some(Stmt::Expr(_, None)) => it.stmts.pop(),
            _ => None,
        };
        self.visit_block_mut(it);
        if let Some(Stmt::Expr(mut last, None)) = last {
            self.visit_returned(&mut last);
            it.stmts.push(Stmt::Expr(last, None));
        }
    }

    fn visit_returned(&mut self, it: &mut Expr) {
        if completed(it).is_some_and(is_undefined) {
            *it = parsed("Ok(())");
            return;
        }
        if let Some(Expr::Try(passed)) = completed(it)
            && self.calls_empty(&passed.expr)
        {
            *it = (*passed.expr).clone();
        }
        match it {
            Expr::Paren(it) => self.visit_returned(&mut it.expr),
            Expr::Block(it) => self.visit_end(&mut it.block),
            Expr::If(it) => {
                self.visit_expr_mut(&mut it.cond);
                self.visit_end(&mut it.then_branch);
                if let Some((_, it)) = &mut it.else_branch {
                    self.visit_returned(it);
                }
            }
            Expr::Match(it) => {
                self.visit_expr_mut(&mut it.expr);
                for arm in &mut it.arms {
                    self.visit_pat_mut(&mut arm.pat);
                    self.visit_returned(&mut arm.body);
                }
            }
            // What it returns is right as it is.
            it if self.calls_empty(it) => visit_mut::visit_expr_mut(self, it),
            it => self.visit_expr_mut(it),
        }
    }
}

impl VisitMut for Changer<'_> {
    // One in another function.
    fn visit_item_fn_mut(&mut self, it: &mut ItemFn) {
        let outer = std::mem::take(&mut self.is_empty);
        visit_mut::visit_item_fn_mut(self, it);
        self.is_empty = outer;
    }

    fn visit_expr_closure_mut(&mut self, it: &mut ExprClosure) {
        let outer = std::mem::take(&mut self.is_empty);
        visit_mut::visit_expr_closure_mut(self, it);
        self.is_empty = outer;
    }

    fn visit_expr_async_mut(&mut self, it: &mut ExprAsync) {
        let outer = std::mem::take(&mut self.is_empty);
        visit_mut::visit_expr_async_mut(self, it);
        self.is_empty = outer;
    }

    fn visit_expr_return_mut(&mut self, it: &mut ExprReturn) {
        match &mut it.expr {
            Some(it) if self.is_empty => self.visit_returned(it),
            Some(it) => self.visit_expr_mut(it),
            None => {}
        }
    }

    fn visit_stmt_mut(&mut self, it: &mut Stmt) {
        // Nothing uses the result.
        if let Stmt::Expr(Expr::Try(tried), Some(_)) = it
            && self.calls_empty(&tried.expr)
        {
            visit_mut::visit_expr_mut(self, &mut tried.expr);
        } else {
            visit_mut::visit_stmt_mut(self, it);
        }
    }

    fn visit_expr_mut(&mut self, it: &mut Expr) {
        if let Expr::Try(tried) = it
            && self.calls_empty(&tried.expr)
        {
            visit_mut::visit_expr_mut(self, &mut tried.expr);
            let tried = std::mem::replace(it, Expr::PLACEHOLDER);
            *it = parsed("{ js::Value::Undefined }");
            if let Expr::Block(it) = it {
                let tried = Stmt::Expr(tried, Some(token::Semi::default()));
                it.block.stmts.insert(0, tried);
            }
        } else if self.calls_empty(it) {
            visit_mut::visit_expr_mut(self, it);
            let call = std::mem::replace(it, Expr::PLACEHOLDER);
            *it = parsed("call.map(|()| js::Value::Undefined)");
            if let Expr::MethodCall(it) = it {
                *it.receiver = call;
            }
        } else {
            visit_mut::visit_expr_mut(self, it);
        }
    }
}

/// Rust written here as syntax.
fn parsed<T: Parse>(code: &str) -> T {
    match syn::parse_str(code) {
        Ok(it) => it,
        Err(error) => unreachable!("`{code}`: {error}"),
    }
}
