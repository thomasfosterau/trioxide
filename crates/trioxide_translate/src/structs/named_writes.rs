//! Assignments to properties whose names the program calculates, but which start with a known text
//! that no member has: `theClass.prototype['is' + name] = true`.

use oxc_ast::ast::{
    BindingPattern, Expression, PropertyKey, SimpleAssignmentTarget, VariableDeclaration,
};
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::node::NodeId;
use oxc_syntax::operator::BinaryOperator;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Candidate, Key, ModuleContext};

/// What the program assigns to properties that aren't members of the classes it declares.
#[derive(Debug, Default)]
pub struct NamedWrites<'a> {
    /// The assignment targets of each module that can't be a member of a class or an object
    /// literal.
    pub(super) targets: FxHashSet<(usize, NodeId)>,
    /// How the names of those start.
    starts: Vec<&'a str>,
    /// The names of the properties that it assigns to a `prototype`.
    prototypes: FxHashSet<&'a str>,
}

impl<'a> NamedWrites<'a> {
    pub(super) fn find(modules: &[ModuleContext<'_, 'a>], candidates: &[Candidate<'a>]) -> Self {
        let mut names = FxHashSet::default();
        let mut prototypes = FxHashSet::default();
        let mut writes = Vec::new();
        for (place, module) in modules.iter().enumerate() {
            let mut finder = Finder {
                module,
                starts: FxHashMap::default(),
                targets: Vec::new(),
                names: &mut names,
                prototypes: &mut prototypes,
            };
            finder.visit_program(module.program);
            let Finder {
                starts, targets, ..
            } = finder;
            writes.extend(targets.into_iter().filter_map(|(node, key)| {
                let start = match key {
                    Start::Text(it) => it,
                    Start::Constant(symbol) => starts.get(&symbol).copied()?,
                };
                Some(((place, node), start))
            }));
        }
        for candidate in candidates {
            let methods = candidate.methods.iter().map(|(key, _)| key.property());
            let keys = methods.chain(candidate.fields.iter().map(|it| it.key));
            names.extend(keys.filter_map(|key| match key {
                Key::Public(name) => Some(name),
                _ => None,
            }));
        }
        let is_new = |start: &str| !names.iter().any(|name| name.starts_with(start));
        writes.retain(|(_, start)| is_new(start));
        Self {
            targets: writes.iter().map(|(target, _)| *target).collect(),
            starts: writes.into_iter().map(|(_, start)| start).collect(),
            prototypes,
        }
    }

    /// Whether instances could inherit a property with a name that their class doesn't declare.
    pub(super) fn may_be_inherited(&self, name: &str) -> bool {
        self.prototypes.contains(name) || self.starts.iter().any(|start| name.starts_with(start))
    }
}

/// How the name of a property starts.
enum Start<'a> {
    Text(&'a str),
    /// As the value of a variable does.
    Constant(SymbolId),
}

struct Finder<'f, 'c, 'a> {
    module: &'f ModuleContext<'c, 'a>,
    /// How the values of constants start.
    starts: FxHashMap<SymbolId, &'a str>,
    targets: Vec<(NodeId, Start<'a>)>,
    /// All names of properties in the source.
    names: &'f mut FxHashSet<&'a str>,
    prototypes: &'f mut FxHashSet<&'a str>,
}

impl<'a> Visit<'a> for Finder<'_, '_, 'a> {
    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        for it in it.declarations.iter().filter(|_| it.kind.is_const()) {
            if let BindingPattern::BindingIdentifier(id) = &it.id
                && let Some(start) = it.init.as_ref().and_then(start_of)
            {
                self.starts.insert(id.symbol_id(), start);
            }
        }
        walk::walk_variable_declaration(self, it);
    }

    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        if let SimpleAssignmentTarget::ComputedMemberExpression(it) = it {
            let start = match &it.expression {
                Expression::Identifier(id) => {
                    let symbol = |it| self.module.scoping.get_reference(it).symbol_id();
                    let symbol = id.reference_id.get().and_then(symbol);
                    symbol.map(Start::Constant)
                }
                key => start_of(key).map(Start::Text),
            };
            self.targets
                .extend(start.map(|start| (it.node_id.get(), start)));
        }
        if let SimpleAssignmentTarget::StaticMemberExpression(it) = it {
            let name = it.property.name.as_str();
            if matches!(&it.object, Expression::StaticMemberExpression(it)
                if it.property.name == "prototype")
            {
                self.prototypes.insert(name);
            }
        }
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_property_key(&mut self, it: &PropertyKey<'a>) {
        match it {
            PropertyKey::StaticIdentifier(id) => {
                self.names.insert(id.name.as_str());
            }
            PropertyKey::StringLiteral(name) => self.names.extend(name.value.as_str()),
            _ => {}
        }
        walk::walk_property_key(self, it);
    }
}

/// The text that a string starts with, if part of it is calculated.
fn start_of<'a>(it: &Expression<'a>) -> Option<&'a str> {
    let text = match it {
        Expression::BinaryExpression(it) if it.operator == BinaryOperator::Addition => {
            match &it.left {
                Expression::StringLiteral(text) => text.value.as_str()?,
                left => start_of(left)?,
            }
        }
        Expression::TemplateLiteral(it) => it.quasis.first()?.value.cooked.as_ref()?.as_str()?,
        Expression::ParenthesizedExpression(it) => start_of(&it.expression)?,
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}
