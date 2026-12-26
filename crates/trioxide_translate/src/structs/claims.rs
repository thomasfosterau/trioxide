//! What objects have to be because of the private names that code uses on them.
//!
//! `it.#name` throws unless `it` is an instance of the class that declares `#name`. So where
//! nothing is known of `it`, the instance can be taken out of the object that stands for it, or
//! there is an error.
//!
//! The same goes for what `new` makes of a value that can only be one of certain classes.
//!
//! The same goes for other uses of a variable that never changes: those that only run after such a
//! use, and those before one that nothing can keep from running.

use std::mem;

use oxc_ast::ast::{
    ArrowFunctionExpression, AssignmentExpression, AssignmentPattern, AssignmentTarget,
    AssignmentTargetWithDefault, AwaitExpression, CallExpression, ChainExpression, Class,
    ConditionalExpression, DoWhileStatement, Expression, ForInStatement, ForOfStatement,
    ForStatement, FormalParameter, Function, IdentifierReference, IfStatement, LabeledStatement,
    LogicalExpression, NewExpression, PrivateFieldExpression, PropertyDefinition, ReturnStatement,
    StaticBlock, SwitchStatement, TaggedTemplateExpression, ThrowStatement, TryStatement,
    WhileStatement, YieldExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Scoping;
use oxc_syntax::{node::NodeId, operator::AssignmentOperator, scope::ScopeFlags, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Candidate, Key, ModuleContext, StructId, Ty, Walker};

/// What the lowering needs to take an instance out of any value.
#[derive(Debug, Clone)]
pub struct Claim {
    pub of: StructId,
    /// The numbers of the classes that have the name, if others share the struct.
    pub classes: Option<Vec<usize>>,
    /// The private name, unless this is a `new`.
    pub name: Option<NodeId>,
    /// Whether the use only assigns to it.
    pub is_write: bool,
}

/// A use of a private name of a candidate.
#[derive(Debug, Clone, Copy)]
pub(super) struct Use {
    pub class: usize,
    name: Option<NodeId>,
    is_write: bool,
    /// Whether `?.` precedes the name, which doesn't throw for `undefined`.
    is_optional: bool,
}

impl Use {
    /// The type that the object has to have.
    pub fn ty(self) -> Ty {
        Ty {
            undefined: self.is_optional,
            ..Ty::instance(self.class)
        }
    }
}

/// The uses of private names of candidates, by the module and node of the object.
#[derive(Debug, Default)]
pub struct Uses(FxHashMap<(usize, NodeId), Use>);

impl Uses {
    pub(super) fn find(modules: &[ModuleContext<'_, '_>], candidates: &[Candidate<'_>]) -> Self {
        let mut owners = FxHashMap::default();
        for (class, candidate) in candidates.iter().enumerate() {
            let methods = candidate.methods.iter().map(|(key, _)| key.property());
            for key in methods.chain(candidate.fields.iter().map(|it| it.key)) {
                if let Key::Private(id) = key {
                    owners.insert(id, class);
                }
            }
        }
        let mut all = Self::default();
        for (place, module) in modules.iter().enumerate() {
            let mut finder = Finder {
                module: place,
                private_id: &*module.private_id,
                scoping: module.scoping,
                owners: &owners,
                found: &mut all.0,
                proven: Vec::new(),
                pending: Vec::new(),
                parameters: FxHashSet::default(),
            };
            finder.visit_program(module.program);
        }
        all
    }
}

struct Finder<'f> {
    module: usize,
    private_id: super::PrivateIds<'f>,
    /// The candidates that declare each private name.
    owners: &'f FxHashMap<usize, usize>,
    found: &'f mut FxHashMap<(usize, NodeId), Use>,
    scoping: &'f Scoping,
    /// The variables that are known to have an instance where this is.
    proven: Vec<(SymbolId, Use)>,
    /// The uses of variables that nothing but expressions without calls has followed.
    pending: Vec<(SymbolId, NodeId)>,
    parameters: FxHashSet<SymbolId>,
}

impl Finder<'_> {
    /// Goes through something that may not run, or only partly.
    fn branch(&mut self, visit: impl FnOnce(&mut Self)) {
        self.pending.clear();
        let count = self.proven.len();
        visit(self);
        self.proven.truncate(count);
        self.pending.clear();
    }

    /// The variable, if it has one value from when it can be read.
    fn constant(&self, it: &IdentifierReference<'_>) -> Option<SymbolId> {
        let reference = self.scoping.get_reference(it.reference_id.get()?);
        let symbol = reference.symbol_id()?;
        let is_constant = self.scoping.symbol_flags(symbol).is_block_scoped()
            || self.parameters.contains(&symbol)
                && self.scoping.symbol_redeclarations(symbol).is_empty();
        (is_constant && !self.scoping.symbol_is_mutated(symbol)).then_some(symbol)
    }

    /// Notes that the object of a private name was an instance.
    fn prove(&mut self, it: &PrivateFieldExpression<'_>) {
        let Expression::Identifier(object) = &it.object else {
            return;
        };
        let Some(symbol) = self.constant(object) else {
            return;
        };
        let used = self.found.get(&(self.module, object.node_id.get()));
        let Some(used) = used.copied().filter(|it| !it.is_optional) else {
            return;
        };
        for (_, node) in self.pending.extract_if(.., |it| it.0 == symbol) {
            self.found.entry((self.module, node)).or_insert(used);
        }
        if !self.proven.iter().any(|it| it.0 == symbol) {
            self.proven.push((symbol, used));
        }
    }

    fn add(&mut self, it: &PrivateFieldExpression<'_>, is_write: bool) {
        let is_known = matches!(
            it.object,
            Expression::ThisExpression(_) | Expression::Super(_)
        );
        if is_known {
            return;
        }
        let name = it.field.node_id.get();
        let owner = (self.private_id)(name).and_then(|id| self.owners.get(&id));
        if let Some(&class) = owner {
            let place = (self.module, it.object.node_id());
            self.found.entry(place).or_insert(Use {
                class,
                name: Some(name),
                is_write,
                is_optional: it.optional,
            });
        }
    }
}

impl<'a> Visit<'a> for Finder<'_> {
    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        match &it.left {
            AssignmentTarget::PrivateFieldExpression(left)
                if it.operator == AssignmentOperator::Assign =>
            {
                self.add(left, true);
                self.visit_expression(&left.object);
                self.visit_expression(&it.right);
                self.prove(left);
            }
            AssignmentTarget::ArrayAssignmentTarget(_)
            | AssignmentTarget::ObjectAssignmentTarget(_) => {
                self.visit_expression(&it.right);
                self.branch(|this| this.visit_assignment_target(&it.left));
            }
            _ if it.operator.is_logical() => {
                self.visit_assignment_target(&it.left);
                self.branch(|this| this.visit_expression(&it.right));
            }
            _ => walk::walk_assignment_expression(self, it),
        }
    }

    fn visit_private_field_expression(&mut self, it: &PrivateFieldExpression<'a>) {
        self.add(it, false);
        walk::walk_private_field_expression(self, it);
        self.prove(it);
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        let Some(symbol) = self.constant(it) else {
            return;
        };
        let node = it.node_id.get();
        match self.proven.iter().find(|it| it.0 == symbol) {
            Some((_, used)) => {
                self.found.entry((self.module, node)).or_insert(*used);
            }
            None => self.pending.push((symbol, node)),
        }
    }

    // What can throw, or let other code run.

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        // An instance is no function, which only the call says.
        if !matches!(it.callee, Expression::Identifier(_)) {
            self.visit_expression(&it.callee);
        }
        self.visit_arguments(&it.arguments);
        self.pending.clear();
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        if !matches!(it.callee, Expression::Identifier(_)) {
            self.visit_expression(&it.callee);
        }
        self.visit_arguments(&it.arguments);
        self.pending.clear();
    }

    fn visit_tagged_template_expression(&mut self, it: &TaggedTemplateExpression<'a>) {
        if !matches!(it.tag, Expression::Identifier(_)) {
            self.visit_expression(&it.tag);
        }
        self.visit_template_literal(&it.quasi);
        self.pending.clear();
    }

    fn visit_await_expression(&mut self, it: &AwaitExpression<'a>) {
        walk::walk_await_expression(self, it);
        self.pending.clear();
    }

    fn visit_yield_expression(&mut self, it: &YieldExpression<'a>) {
        walk::walk_yield_expression(self, it);
        self.pending.clear();
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        walk::walk_return_statement(self, it);
        self.pending.clear();
    }

    fn visit_throw_statement(&mut self, it: &ThrowStatement<'a>) {
        walk::walk_throw_statement(self, it);
        self.pending.clear();
    }

    // What only runs partly, or at another time.

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        self.visit_expression(&it.test);
        self.branch(|this| this.visit_statement(&it.consequent));
        if let Some(alternate) = &it.alternate {
            self.branch(|this| this.visit_statement(alternate));
        }
    }

    fn visit_conditional_expression(&mut self, it: &ConditionalExpression<'a>) {
        self.visit_expression(&it.test);
        self.branch(|this| this.visit_expression(&it.consequent));
        self.branch(|this| this.visit_expression(&it.alternate));
    }

    fn visit_logical_expression(&mut self, it: &LogicalExpression<'a>) {
        self.visit_expression(&it.left);
        self.branch(|this| this.visit_expression(&it.right));
    }

    fn visit_chain_expression(&mut self, it: &ChainExpression<'a>) {
        self.branch(|this| walk::walk_chain_expression(this, it));
    }

    fn visit_assignment_pattern(&mut self, it: &AssignmentPattern<'a>) {
        self.branch(|this| walk::walk_assignment_pattern(this, it));
    }

    fn visit_assignment_target_with_default(&mut self, it: &AssignmentTargetWithDefault<'a>) {
        self.branch(|this| walk::walk_assignment_target_with_default(this, it));
    }

    fn visit_formal_parameter(&mut self, it: &FormalParameter<'a>) {
        let names = it.pattern.get_binding_identifiers();
        let symbols = names.iter().filter_map(|it| it.symbol_id.get());
        self.parameters.extend(symbols);
        self.branch(|this| walk::walk_formal_parameter(this, it));
    }

    fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
        self.branch(|this| {
            if let Some(init) = &it.init {
                this.visit_for_statement_init(init);
            }
            if let Some(test) = &it.test {
                this.visit_expression(test);
            }
            this.branch(|this| this.visit_statement(&it.body));
            if let Some(update) = &it.update {
                this.branch(|this| this.visit_expression(update));
            }
        });
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        self.visit_expression(&it.right);
        self.branch(|this| this.visit_for_statement_left(&it.left));
        self.branch(|this| this.visit_statement(&it.body));
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        self.visit_expression(&it.right);
        self.branch(|this| this.visit_for_statement_left(&it.left));
        self.branch(|this| this.visit_statement(&it.body));
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        self.visit_expression(&it.test);
        self.branch(|this| this.visit_statement(&it.body));
    }

    fn visit_do_while_statement(&mut self, it: &DoWhileStatement<'a>) {
        self.branch(|this| this.visit_statement(&it.body));
        self.branch(|this| this.visit_expression(&it.test));
    }

    fn visit_labeled_statement(&mut self, it: &LabeledStatement<'a>) {
        self.branch(|this| walk::walk_labeled_statement(this, it));
    }

    fn visit_switch_statement(&mut self, it: &SwitchStatement<'a>) {
        self.visit_expression(&it.discriminant);
        for case in &it.cases {
            self.branch(|this| this.visit_switch_case(case));
        }
    }

    fn visit_try_statement(&mut self, it: &TryStatement<'a>) {
        self.branch(|this| this.visit_block_statement(&it.block));
        if let Some(handler) = &it.handler {
            self.branch(|this| this.visit_catch_clause(handler));
        }
        if let Some(finalizer) = &it.finalizer {
            self.branch(|this| this.visit_block_statement(finalizer));
        }
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        self.branch(|this| walk::walk_class(this, it));
    }

    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        self.branch(|this| walk::walk_property_definition(this, it));
    }

    fn visit_static_block(&mut self, it: &StaticBlock<'a>) {
        self.branch(|this| walk::walk_static_block(this, it));
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.branch(|this| walk::walk_arrow_function_expression(this, it));
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        // Code before a declaration can call it.
        let outer = it.is_declaration().then(|| mem::take(&mut self.proven));
        self.branch(|this| walk::walk_function(this, it, flags));
        if let Some(outer) = outer {
            self.proven = outer;
        }
    }
}

impl<'a> Walker<'_, '_, 'a> {
    /// The class that an expression has to give an instance of because code uses a private name
    /// on it, if nothing else says that. `ty` is what is known of it otherwise.
    pub(super) fn claimed(&self, expression: &Expression<'a>, ty: Ty) -> Option<Use> {
        let node = expression.node_id();
        let named = self.context.claims.0.get(&(self.module, node)).copied();
        let claim = named.or_else(|| self.claimed_new(expression))?;
        let families = &self.context.families;
        let is_known = match ty.only() {
            Some(class) if class < self.context.candidates.len() => {
                families.line(class).any(|it| it == claim.class)
            }
            Some(_) => true,
            None => ty == Ty::default() && !self.settled.contains(&(self.module, node)),
        };
        let is_open = !self.dropped[claim.class] && !self.is_boxable(claim.class);
        (is_open && !is_known && self.unclaimed != Some(node)).then_some(claim)
    }

    /// The class whose instances `new` makes, if it gets that as a value.
    fn claimed_new(&self, expression: &Expression<'a>) -> Option<Use> {
        let Expression::NewExpression(it) = expression else {
            return None;
        };
        if self.constructed(it).is_some() {
            return None;
        }
        Some(Use {
            class: self.own_ty(&it.callee).makes?,
            name: None,
            is_write: false,
            is_optional: false,
        })
    }

    /// Whether nothing is known so far to give a value to what `new` constructs, as in
    /// `new (makers.get(name)!)()` before what adds to `makers`.
    pub(super) fn constructs_nothing(&self, it: &NewExpression<'a>) -> bool {
        let callee = self.own_ty(&it.callee);
        (callee.is_nullish() || callee == Ty::default())
            && !self.settled.contains(&(self.module, it.node_id.get()))
    }

    /// Notes the object of a private name if nothing is known to give it a value.
    pub(super) fn note_valueless(&mut self, object: &Expression<'a>) {
        let place = (self.module, object.node_id());
        if self.context.claims.0.contains_key(&place) && self.own_ty(object) == Ty::default() {
            self.valueless.insert(place);
        }
    }

    /// Takes those that still have no value for what they have to be, and returns whether there
    /// are any.
    pub(super) fn settle_claims(&mut self) -> bool {
        let valueless = mem::take(&mut self.valueless);
        let count = self.settled.len();
        self.settled.extend(valueless);
        self.settled.len() > count
    }

    /// Goes through an expression that has to give an instance of a class.
    pub(super) fn walk_claimed(&mut self, expression: &Expression<'a>, claim: Use) {
        let node = expression.node_id();
        let outer = self.unclaimed.replace(node);
        self.visit_expression(expression);
        self.unclaimed = outer;
        if self.is_checking {
            self.hand_out(Ty::instance(claim.class));
            self.claims.push((self.module, node, claim));
        }
    }

    /// What the lowering needs of a use, if anything makes instances of the class.
    pub(super) fn claim(&self, it: Use, of: StructId, number: impl Fn(usize) -> usize) -> Claim {
        let families = &self.context.families;
        let count = families.members(families.root(it.class)).len();
        let classes: Vec<usize> = families.below(it.class).collect();
        let is_shared = classes.len() < count;
        Claim {
            of,
            classes: is_shared.then(|| classes.into_iter().map(number).collect()),
            name: it.name,
            is_write: it.is_write,
        }
    }
}
