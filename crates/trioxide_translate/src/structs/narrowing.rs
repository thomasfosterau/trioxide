//! What tests in the program say about variables and properties that can be a primitive value or an
//! instance.
//!
//! TypeScript narrows such a variable, or a property like `this.child` or `node.left`, in the code
//! that a test like `typeof node === "string"` guards, and this does the same. What a test finds out
//! is forgotten where the program may have changed it since: when something assigns the variable or
//! a property of that name, and for all properties after every call.

use oxc_ast::ast::{
    ArrowFunctionExpression, AssignmentExpression, AssignmentTarget, AwaitExpression,
    BinaryExpression, BreakStatement, CallExpression, Class, ConditionalExpression,
    ContinueStatement, DoWhileStatement, Expression, ForInStatement, ForOfStatement, ForStatement,
    Function, IdentifierReference, IfStatement, LabeledStatement, LogicalExpression, NewExpression,
    Program, ReturnStatement, SimpleAssignmentTarget, Statement, StaticMemberExpression,
    SwitchStatement, TaggedTemplateExpression, ThrowStatement, TryStatement, UnaryExpression,
    VariableDeclarator, WhileStatement, YieldExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Scoping;
use oxc_syntax::{
    node::NodeId,
    operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator},
    scope::ScopeFlags,
    symbol::SymbolId,
};
use rustc_hash::{FxHashMap, FxHashSet};

/// What a value can be, as one bit for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Allowed(u8);

impl Allowed {
    pub const UNDEFINED: Self = Self(1);
    pub const NULL: Self = Self(2);
    pub const BOOLEAN: Self = Self(4 | 128);
    pub const NUMBER: Self = Self(8);
    pub const STRING: Self = Self(16);
    pub const OBJECT: Self = Self(32);
    pub const ARRAY: Self = Self(64);
    pub const TRUE: Self = Self(4);
    pub const FALSE: Self = Self(128);
    const ANY: Self = Self(255);
    const NULLISH: Self = Self(1 | 2);
    const OBJECTS: Self = Self(32 | 64);
    const TRUTHY: Self = Self(4 | 8 | 16 | 32 | 64);
    const FALSY: Self = Self(1 | 2 | 8 | 16 | 128);

    pub fn has(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    fn not(self) -> Self {
        Self(Self::ANY.0 & !self.0)
    }

    fn and(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// What `typeof` gives this name for, of the values that can be in a union with instances.
    fn of_type(name: &str) -> Self {
        match name {
            "undefined" => Self::UNDEFINED,
            "boolean" => Self::BOOLEAN,
            "number" => Self::NUMBER,
            "string" => Self::STRING,
            "object" => Self::OBJECTS.or(Self::NULL),
            _ => Self(0),
        }
    }
}

/// Which of the texts that are literals in the program something is.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Texts<'a> {
    /// The only ones that it can be, if that is known.
    only: Option<Vec<&'a str>>,
    not: Vec<&'a str>,
}

impl<'a> Texts<'a> {
    /// Whether nothing is known.
    fn is_open(&self) -> bool {
        self.only.is_none() && self.not.is_empty()
    }

    pub fn allows(&self, text: &str) -> bool {
        let only = self.only.as_ref();
        only.is_none_or(|only| only.contains(&text)) && !self.not.contains(&text)
    }

    /// What is known if it is one of these too.
    fn within(&mut self, texts: &[&'a str]) {
        let texts = texts.iter().copied();
        let only = texts.filter(|text| self.allows(text)).collect();
        *self = Self {
            only: Some(only),
            not: Vec::new(),
        };
    }

    /// The same if it is none of these.
    fn without(&mut self, texts: &[&'a str]) {
        match &mut self.only {
            Some(only) => only.retain(|text| !texts.contains(text)),
            None => self.not.extend_from_slice(texts),
        }
    }

    /// What is known in both of two cases.
    fn join(&self, other: &Self) -> Self {
        if let (Some(one), Some(more)) = (&self.only, &other.only) {
            let more = more.iter().filter(|it| !one.contains(it));
            return Self {
                only: Some(one.iter().chain(more).copied().collect()),
                not: Vec::new(),
            };
        }
        let mut not = self.not.clone();
        not.extend_from_slice(&other.not);
        not.sort_unstable();
        not.dedup();
        not.retain(|text| !self.allows(text) && !other.allows(text));
        Self { only: None, not }
    }
}

/// What is known of a variable or property somewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts<'a> {
    pub allowed: Allowed,
    /// The variables of the classes that it isn't an instance of.
    pub not: Vec<SymbolId>,
    /// Those of the classes that it is one of.
    pub is: Vec<SymbolId>,
    /// Which text it is, if it is one. For a property of a variable this only holds if nothing
    /// ever assigns one with that name.
    texts: Texts<'a>,
}

impl Facts<'_> {
    const NONE: Self = Self {
        allowed: Allowed::ANY,
        not: Vec::new(),
        is: Vec::new(),
        texts: Texts {
            only: None,
            not: Vec::new(),
        },
    };

    /// Whether anything is known besides the texts.
    fn has_more(&self) -> bool {
        self.allowed != Allowed::ANY || !self.not.is_empty() || !self.is.is_empty()
    }
}

/// What a test can be about.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Place<'a> {
    /// The variable, or `None` for `this`.
    root: Option<SymbolId>,
    /// The names of the properties that lead there.
    path: Vec<&'a str>,
}

impl From<SymbolId> for Place<'_> {
    fn from(symbol: SymbolId) -> Self {
        Self {
            root: Some(symbol),
            path: Vec::new(),
        }
    }
}

type Known<'a> = FxHashMap<Place<'a>, Facts<'a>>;

/// What the program changes.
#[derive(Debug, Clone, Copy)]
enum Change<'a> {
    Variable(SymbolId),
    Property(&'a str),
    /// Any property.
    Properties,
    /// Whatever a function can change.
    Call,
}

/// What is known of variables and properties where the module uses them.
#[derive(Debug, Default)]
pub struct Narrowing<'a> {
    /// By the node of the identifier or member expression.
    facts: FxHashMap<NodeId, Facts<'a>>,
    /// The texts that properties hold of what an expression evaluates to, of which the program reads
    /// another property.
    texts: FxHashMap<NodeId, Vec<(&'a str, Texts<'a>)>>,
    symbols: FxHashSet<SymbolId>,
    names: FxHashSet<&'a str>,
}

impl<'a> Narrowing<'a> {
    pub fn find(program: &Program<'a>, scoping: &Scoping) -> Self {
        let mut finder = Finder {
            scoping,
            found: Self::default(),
            known: Known::default(),
            changes: Vec::new(),
            is_left: false,
            broken: None,
        };
        finder.visit_program(program);
        finder.found
    }

    /// What is known of the variable or property that an expression reads.
    pub fn facts(&self, expression: NodeId) -> Option<&Facts<'a>> {
        self.facts.get(&expression)
    }

    /// Whether the property `name` of what `object` evaluates to can hold this text, if the program
    /// reads another property of that there and never assigns one called `name`.
    pub fn allows(&self, object: NodeId, name: &str, text: &str) -> bool {
        let mut all = self.texts.get(&object).into_iter().flatten();
        all.all(|(of, texts)| *of != name || texts.allows(text))
    }

    /// Whether anything is known of a variable somewhere.
    pub fn has(&self, symbol: SymbolId) -> bool {
        self.symbols.contains(&symbol)
    }

    /// The names of the properties of which something is known somewhere.
    pub fn names(&self) -> &FxHashSet<&'a str> {
        &self.names
    }
}

struct Finder<'s, 'a> {
    scoping: &'s Scoping,
    found: Narrowing<'a>,
    /// What is known here.
    known: Known<'a>,
    /// What the function has changed so far.
    changes: Vec<Change<'a>>,
    /// Whether the statement before this one leaves the block.
    is_left: bool,
    /// What is known where a `break` leaves the loop or `switch` around here, if one does.
    broken: Option<Known<'a>>,
}

/// What was known somewhere, and how many changes there were before.
type Before<'a> = (Known<'a>, usize);

/// What is known in both of two cases.
fn join<'a>(one: &Known<'a>, other: &Known<'a>) -> Known<'a> {
    let mut both = Known::default();
    for (place, facts) in one {
        let Some(others) = other.get(place) else {
            continue;
        };
        let not = facts.not.iter().filter(|it| others.not.contains(it));
        let is = facts.is.iter().filter(|it| others.is.contains(it));
        both.insert(
            place.clone(),
            Facts {
                allowed: facts.allowed.or(others.allowed),
                not: not.copied().collect(),
                is: is.copied().collect(),
                texts: facts.texts.join(&others.texts),
            },
        );
    }
    both
}

fn with<'a>(known: &Known<'a>, place: Place<'a>, allowed: Allowed) -> Known<'a> {
    let mut known = known.clone();
    let facts = known.entry(place).or_insert(Facts::NONE);
    facts.allowed = facts.allowed.and(allowed);
    known
}

/// What an expression evaluates to, if its form says so.
fn literal(it: &Expression<'_>) -> Option<Allowed> {
    Some(match it.get_inner_expression() {
        Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => Allowed::STRING,
        Expression::NumericLiteral(_) => Allowed::NUMBER,
        Expression::BooleanLiteral(_) => Allowed::BOOLEAN,
        Expression::NullLiteral(_) => Allowed::NULL,
        Expression::ObjectExpression(_) => Allowed::OBJECT,
        Expression::ArrayExpression(_) => Allowed::ARRAY,
        Expression::NewExpression(_) => Allowed::OBJECTS,
        _ => return None,
    })
}

impl<'a> Finder<'_, 'a> {
    fn symbol(&self, it: &IdentifierReference<'_>) -> Option<SymbolId> {
        let reference = self.scoping.get_reference(it.reference_id.get()?);
        reference.symbol_id()
    }

    /// Whether only its own function assigns a variable.
    fn is_own(&self, symbol: SymbolId) -> bool {
        let function = |scope| {
            let mut scopes = self.scoping.scope_ancestors(scope);
            scopes.find(|scope| self.scoping.scope_flags(*scope).is_function())
        };
        let own = function(self.scoping.symbol_scope_id(symbol));
        let mut references = self.scoping.get_resolved_references(symbol);
        references.all(|it| !it.is_write() || function(it.scope_id()) == own)
    }

    /// Forgets what a change makes uncertain.
    fn forget(&self, known: &mut Known<'a>, change: Change<'a>) {
        known.retain(|place, facts| {
            let is_kept = match change {
                Change::Variable(symbol) => return place.root != Some(symbol),
                Change::Property(name) => return !place.path.contains(&name),
                Change::Properties => place.path.is_empty(),
                Change::Call => {
                    place.path.is_empty() && place.root.is_some_and(|root| self.is_own(root))
                }
            };
            is_kept || Self::keeps_texts(place, facts, |root| self.is_own(root))
        });
    }

    /// Forgets all but the texts, and returns whether something is left: those of a property that
    /// nothing assigns, of a variable that still holds the same.
    fn keeps_texts(
        place: &Place<'a>,
        facts: &mut Facts<'a>,
        is_same: impl Fn(SymbolId) -> bool,
    ) -> bool {
        if place.path.len() != 1 || facts.texts.is_open() || !place.root.is_none_or(is_same) {
            return false;
        }
        let texts = std::mem::take(&mut facts.texts);
        *facts = Facts {
            texts,
            ..Facts::NONE
        };
        true
    }

    fn change(&mut self, change: Change<'a>) {
        let mut known = std::mem::take(&mut self.known);
        self.forget(&mut known, change);
        self.known = known;
        self.changes.push(change);
    }

    fn before(&self) -> Before<'a> {
        (self.known.clone(), self.changes.len())
    }

    /// Goes back to what was known somewhere, except for what has changed since.
    fn restore(&mut self, (known, count): &Before<'a>) {
        let mut known = known.clone();
        for change in &self.changes[*count..] {
            if known.is_empty() {
                break;
            }
            self.forget(&mut known, *change);
        }
        self.known = known;
    }

    /// The variable or property that an expression reads.
    fn place(&self, it: &Expression<'a>) -> Option<Place<'a>> {
        match it.get_inner_expression() {
            Expression::Identifier(id) => {
                let symbol = self.symbol(id)?;
                let is_variable = self.scoping.symbol_redeclarations(symbol).is_empty()
                    && self.scoping.symbol_flags(symbol).is_variable();
                is_variable.then(|| symbol.into())
            }
            Expression::ThisExpression(_) => Some(Place {
                root: None,
                path: Vec::new(),
            }),
            Expression::StaticMemberExpression(it) => self.property(it),
            _ => None,
        }
    }

    fn property(&self, it: &StaticMemberExpression<'a>) -> Option<Place<'a>> {
        let mut place = self.place(&it.object).filter(|_| !it.optional)?;
        place.path.push(it.property.name.as_str());
        Some(place)
    }

    /// Notes what is known of what an expression reads.
    fn note(&mut self, node: NodeId, place: &Place<'a>) {
        let Some(facts) = self.known.get(place) else {
            return;
        };
        if !facts.has_more() {
            return;
        }
        self.found.facts.insert(node, facts.clone());
        match (place.path.last(), place.root) {
            (Some(name), _) => {
                self.found.names.insert(name);
            }
            (None, Some(symbol)) => {
                self.found.symbols.insert(symbol);
            }
            (None, None) => {}
        }
    }

    /// Notes which texts the properties hold of what an expression evaluates to, for the others
    /// that the program reads.
    fn note_texts(&mut self, object: &Expression<'a>) {
        if self.known.is_empty() {
            return;
        }
        let Some(place) = self.place(object) else {
            return;
        };
        let known = self.known.iter().filter_map(|(it, facts)| {
            let (name, path) = it.path.split_last()?;
            let is_one = it.root == place.root && path == place.path && !facts.texts.is_open();
            is_one.then(|| (*name, facts.texts.clone()))
        });
        let known: Vec<_> = known.collect();
        if !known.is_empty() {
            self.found.texts.insert(object.node_id(), known);
        }
    }

    /// The variable or property that a comparison is about, and the text that it is compared to.
    fn compared_text(&self, it: &BinaryExpression<'a>) -> Option<(Place<'a>, &'a str)> {
        [(&it.left, &it.right), (&it.right, &it.left)]
            .into_iter()
            .find_map(|(left, right)| match right.get_inner_expression() {
                Expression::StringLiteral(text) => Some((self.place(left)?, text.value.as_str()?)),
                _ => None,
            })
    }

    /// Notes that a variable or property was assigned what an expression evaluates to.
    fn assigned(&mut self, place: Place<'a>, value: &Expression<'a>) {
        if let Some(allowed) = literal(value) {
            self.known = with(&self.known, place, allowed);
        }
    }

    /// What an expression gives the type of.
    fn typed(&self, it: &Expression<'a>) -> Option<Place<'a>> {
        match it.get_inner_expression() {
            Expression::UnaryExpression(it) if it.operator == UnaryOperator::Typeof => {
                self.place(&it.argument)
            }
            _ => None,
        }
    }

    /// What a comparison is about, and what it can be if that is `true` and `false`.
    fn compared(&self, it: &BinaryExpression<'a>) -> Option<(Place<'a>, Allowed, Allowed)> {
        let is_strict = matches!(
            it.operator,
            BinaryOperator::StrictEquality | BinaryOperator::StrictInequality
        );
        for (left, right) in [(&it.left, &it.right), (&it.right, &it.left)] {
            let right = right.get_inner_expression();
            if let (Some(place), Expression::StringLiteral(name)) = (self.typed(left), right) {
                let allowed = Allowed::of_type(name.value.as_str()?);
                return Some((place, allowed, allowed.not()));
            }
            let Some(place) = self.place(left) else {
                continue;
            };
            let is_undefined = right.is_void_0() || self.is_undefined(right);
            let is_null = matches!(right, Expression::NullLiteral(_));
            let only = match right {
                _ if (is_undefined || is_null) && !is_strict => Allowed::NULLISH,
                _ if is_undefined => Allowed::UNDEFINED,
                _ if is_null => Allowed::NULL,
                _ if !is_strict => continue,
                Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => {
                    return Some((place, Allowed::STRING, Allowed::ANY));
                }
                Expression::NumericLiteral(_) => {
                    return Some((place, Allowed::NUMBER, Allowed::ANY));
                }
                Expression::BooleanLiteral(it) if it.value => Allowed::TRUE,
                Expression::BooleanLiteral(_) => Allowed::FALSE,
                _ => continue,
            };
            return Some((place, only, only.not()));
        }
        None
    }

    fn is_undefined(&self, it: &Expression<'_>) -> bool {
        matches!(it, Expression::Identifier(id)
            if id.name == "undefined" && self.symbol(id).is_none())
    }

    /// What `Array.isArray` is asked about.
    fn array_test(&self, it: &CallExpression<'a>) -> Option<Place<'a>> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let Expression::Identifier(array) = &member.object else {
            return None;
        };
        let is_test = array.name == "Array"
            && member.property.name == "isArray"
            && self.symbol(array).is_none();
        let [argument] = &it.arguments[..] else {
            return None;
        };
        self.place(argument.as_expression()?).filter(|_| is_test)
    }
}

impl<'a> Finder<'_, 'a> {
    /// Goes through a condition. Returns what is known if it is truthy, and if it isn't.
    fn condition(&mut self, it: &Expression<'a>) -> [Known<'a>; 2] {
        match it {
            Expression::ParenthesizedExpression(it) => self.condition(&it.expression),
            Expression::UnaryExpression(it) if it.operator == UnaryOperator::LogicalNot => {
                let [yes, no] = self.condition(&it.argument);
                [no, yes]
            }
            Expression::LogicalExpression(it) if it.operator != LogicalOperator::Coalesce => {
                let [yes, no] = self.condition(&it.left);
                let is_and = it.operator == LogicalOperator::And;
                self.known.clone_from(if is_and { &yes } else { &no });
                let [right_yes, right_no] = self.condition(&it.right);
                if is_and {
                    [right_yes, join(&no, &right_no)]
                } else {
                    [join(&yes, &right_yes), right_no]
                }
            }
            _ => {
                self.visit_expression(it);
                self.told(it)
            }
        }
    }

    /// What a test tells that isn't made of others.
    fn told(&self, it: &Expression<'a>) -> [Known<'a>; 2] {
        let known = &self.known;
        let told = match it {
            Expression::BinaryExpression(it) if it.operator.is_equality() => {
                self.compared(it).map(|(place, same, other)| {
                    let is_negated = matches!(
                        it.operator,
                        BinaryOperator::Inequality | BinaryOperator::StrictInequality
                    );
                    if is_negated {
                        (place, other, same)
                    } else {
                        (place, same, other)
                    }
                })
            }
            Expression::BinaryExpression(it) if it.operator == BinaryOperator::Instanceof => {
                let class = match &it.right {
                    Expression::Identifier(class) => self.symbol(class),
                    _ => None,
                };
                let Some((place, class)) = self.place(&it.left).zip(class) else {
                    return [known.clone(), known.clone()];
                };
                let mut no = known.clone();
                no.entry(place.clone())
                    .or_insert(Facts::NONE)
                    .not
                    .push(class);
                let mut yes = with(known, place.clone(), Allowed::OBJECTS);
                yes.entry(place).or_insert(Facts::NONE).is.push(class);
                return [yes, no];
            }
            Expression::CallExpression(it) => self
                .array_test(it)
                .map(|place| (place, Allowed::ARRAY, Allowed::ARRAY.not())),
            it => self
                .place(it)
                .map(|place| (place, Allowed::TRUTHY, Allowed::FALSY)),
        };
        let mut told = match told {
            Some((place, yes, no)) => [with(known, place.clone(), yes), with(known, place, no)],
            None => [known.clone(), known.clone()],
        };
        if let Expression::BinaryExpression(it) = it
            && it.operator.is_equality()
            && let Some((place, text)) = self.compared_text(it)
        {
            let [same, other] = &mut told;
            let (same, other) = match it.operator {
                BinaryOperator::Equality | BinaryOperator::StrictEquality => (same, other),
                _ => (other, same),
            };
            let facts = same.entry(place.clone()).or_insert(Facts::NONE);
            facts.texts.within(&[text]);
            let facts = other.entry(place).or_insert(Facts::NONE);
            facts.texts.without(&[text]);
        }
        told
    }

    /// Goes through code of which nothing is known afterwards that isn't before it.
    fn apart(&mut self, visit: impl FnOnce(&mut Self)) {
        let before = self.before();
        visit(self);
        self.restore(&before);
        self.is_left = false;
    }

    /// Goes through a function's code, which runs at another time.
    fn within(&mut self, visit: impl FnOnce(&mut Self)) {
        let was_left = std::mem::replace(&mut self.is_left, false);
        let (known, count) = self.before();
        let scoping = self.scoping;
        self.known.retain(|place, facts| {
            let is_fixed = |root| !scoping.symbol_is_mutated(root);
            place.path.is_empty() && place.root.is_some_and(is_fixed)
                || place.root.is_some() && Self::keeps_texts(place, facts, is_fixed)
        });
        let broken = self.broken.take();
        self.apart(visit);
        self.broken = broken;
        self.known = known;
        self.changes.truncate(count);
        self.is_left = was_left;
    }

    /// Goes through a loop that changes something, whose `visit` returns what is known if it ends
    /// by itself.
    fn looped(
        &mut self,
        changes: Vec<Change<'a>>,
        visit: impl FnOnce(&mut Self) -> Option<Known<'a>>,
    ) {
        for change in changes {
            self.change(change);
        }
        let outer = self.broken.take();
        let ended = visit(self);
        let broken = std::mem::replace(&mut self.broken, outer);
        self.known = match (ended, broken) {
            (Some(ended), Some(broken)) => join(&ended, &broken),
            (Some(known), None) | (None, Some(known)) => known,
            (None, None) => Known::default(),
        };
        self.is_left = false;
    }

    /// Goes through the body of a loop that runs while `test` is truthy.
    fn repeated(
        &mut self,
        test: Option<&Expression<'a>>,
        body: &Statement<'a>,
    ) -> Option<Known<'a>> {
        let ended = test.map(|test| {
            let [yes, no] = self.condition(test);
            self.known = yes;
            no
        });
        self.is_left = false;
        self.visit_statement(body);
        ended
    }

    /// Goes through a loop that can end before any of its turns.
    fn each(&mut self, changes: Vec<Change<'a>>, visit: impl FnOnce(&mut Self)) {
        self.looped(changes, |this| {
            let before = this.known.clone();
            this.is_left = false;
            visit(this);
            Some(before)
        });
    }
}

/// Finds what code changes when it runs.
struct Changes<'s, 'a> {
    scoping: &'s Scoping,
    found: Vec<Change<'a>>,
}

impl<'a> Changes<'_, 'a> {
    fn find(scoping: &Scoping, visit: impl FnOnce(&mut Changes<'_, 'a>)) -> Vec<Change<'a>> {
        let mut changes = Changes {
            scoping,
            found: Vec::new(),
        };
        visit(&mut changes);
        changes.found
    }
}

/// What assigning to something changes, besides variables.
fn target<'a>(it: &SimpleAssignmentTarget<'a>) -> Option<Change<'a>> {
    match it {
        SimpleAssignmentTarget::AssignmentTargetIdentifier(_) => None,
        SimpleAssignmentTarget::StaticMemberExpression(it) => {
            Some(Change::Property(it.property.name.as_str()))
        }
        _ => Some(Change::Properties),
    }
}

impl<'a> Visit<'a> for Changes<'_, 'a> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        let reference = it
            .reference_id
            .get()
            .map(|it| self.scoping.get_reference(it));
        if let Some(reference) = reference
            && reference.is_write()
            && let Some(symbol) = reference.symbol_id()
        {
            self.found.push(Change::Variable(symbol));
        }
    }

    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        walk::walk_simple_assignment_target(self, it);
        self.found.extend(target(it));
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        walk::walk_unary_expression(self, it);
        if it.operator == UnaryOperator::Delete {
            self.found.push(Change::Properties);
        }
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        walk::walk_call_expression(self, it);
        self.found.push(Change::Call);
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        walk::walk_new_expression(self, it);
        self.found.push(Change::Call);
    }

    fn visit_tagged_template_expression(&mut self, it: &TaggedTemplateExpression<'a>) {
        walk::walk_tagged_template_expression(self, it);
        self.found.push(Change::Call);
    }

    fn visit_await_expression(&mut self, it: &AwaitExpression<'a>) {
        walk::walk_await_expression(self, it);
        self.found.push(Change::Call);
    }

    fn visit_yield_expression(&mut self, it: &YieldExpression<'a>) {
        walk::walk_yield_expression(self, it);
        self.found.push(Change::Call);
    }

    fn visit_class(&mut self, _: &Class<'a>) {
        self.found.push(Change::Call);
    }

    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
}

impl<'a> Visit<'a> for Finder<'_, 'a> {
    fn visit_expression(&mut self, it: &Expression<'a>) {
        if !self.known.is_empty()
            && let Expression::StaticMemberExpression(member) = it
            && let Some(place) = self.property(member)
        {
            self.note(member.node_id.get(), &place);
        }
        walk::walk_expression(self, it);
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        let Some(symbol) = self.symbol(it) else {
            return;
        };
        let reference = it
            .reference_id
            .get()
            .map(|it| self.scoping.get_reference(it));
        if reference.is_some_and(oxc_syntax::reference::Reference::is_write) {
            self.change(Change::Variable(symbol));
            return;
        }
        self.note(it.node_id.get(), &symbol.into());
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        self.note_texts(&it.object);
        walk::walk_static_member_expression(self, it);
    }

    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        walk::walk_simple_assignment_target(self, it);
        if let Some(change) = target(it) {
            self.change(change);
        }
    }

    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        let left = it.left.as_simple_assignment_target();
        if let Some(change) = left.and_then(target) {
            self.visit_assignment_target(&it.left);
            self.visit_expression(&it.right);
            self.change(change);
        } else {
            self.visit_expression(&it.right);
            self.visit_assignment_target(&it.left);
        }
        if it.operator != AssignmentOperator::Assign {
            return;
        }
        let place = match &it.left {
            AssignmentTarget::AssignmentTargetIdentifier(id) => self.symbol(id).map(Place::from),
            AssignmentTarget::StaticMemberExpression(member) => self.property(member),
            _ => None,
        };
        if let Some(place) = place {
            self.assigned(place, &it.right);
        }
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let (Some(value), true) = (&it.init, it.id.is_object_pattern()) {
            self.note_texts(value);
        }
        walk::walk_variable_declarator(self, it);
        if let Some(value) = &it.init
            && let Some(id) = it.id.get_binding_identifier()
            && let Some(symbol) = id.symbol_id.get()
            && self.scoping.symbol_is_mutated(symbol)
        {
            self.assigned(symbol.into(), value);
        }
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        walk::walk_unary_expression(self, it);
        if it.operator == UnaryOperator::Delete {
            self.change(Change::Properties);
        }
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        walk::walk_call_expression(self, it);
        self.change(Change::Call);
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        walk::walk_new_expression(self, it);
        self.change(Change::Call);
    }

    fn visit_tagged_template_expression(&mut self, it: &TaggedTemplateExpression<'a>) {
        walk::walk_tagged_template_expression(self, it);
        self.change(Change::Call);
    }

    fn visit_await_expression(&mut self, it: &AwaitExpression<'a>) {
        walk::walk_await_expression(self, it);
        self.change(Change::Call);
    }

    fn visit_yield_expression(&mut self, it: &YieldExpression<'a>) {
        walk::walk_yield_expression(self, it);
        self.change(Change::Call);
    }

    fn visit_conditional_expression(&mut self, it: &ConditionalExpression<'a>) {
        let before = self.before();
        let [yes, no] = self.condition(&it.test);
        self.known = yes;
        self.visit_expression(&it.consequent);
        self.known = no;
        self.visit_expression(&it.alternate);
        self.restore(&before);
    }

    fn visit_logical_expression(&mut self, it: &LogicalExpression<'a>) {
        let before = self.before();
        let [yes, no] = self.condition(&it.left);
        match it.operator {
            LogicalOperator::And => self.known = yes,
            LogicalOperator::Or => self.known = no,
            LogicalOperator::Coalesce => {}
        }
        self.visit_expression(&it.right);
        self.restore(&before);
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        let [yes, no] = self.condition(&it.test);
        self.known = yes;
        self.is_left = false;
        self.visit_statement(&it.consequent);
        let after = std::mem::replace(&mut self.known, no);
        let is_left = std::mem::replace(&mut self.is_left, false);
        if let Some(alternate) = &it.alternate {
            self.visit_statement(alternate);
        }
        if self.is_left {
            self.known = after;
            self.is_left = is_left;
        } else if !is_left {
            self.known = join(&after, &self.known);
        }
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        walk::walk_return_statement(self, it);
        self.is_left = true;
    }

    fn visit_throw_statement(&mut self, it: &ThrowStatement<'a>) {
        walk::walk_throw_statement(self, it);
        self.is_left = true;
    }

    fn visit_break_statement(&mut self, it: &BreakStatement<'a>) {
        if it.label.is_none() {
            let known = match &self.broken {
                Some(broken) => join(broken, &self.known),
                None => self.known.clone(),
            };
            self.broken = Some(known);
        }
        self.is_left = true;
    }

    fn visit_continue_statement(&mut self, _: &ContinueStatement<'a>) {
        self.is_left = true;
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        let changes = Changes::find(self.scoping, |all| walk::walk_while_statement(all, it));
        self.looped(changes, |this| this.repeated(Some(&it.test), &it.body));
    }

    fn visit_do_while_statement(&mut self, it: &DoWhileStatement<'a>) {
        let changes = Changes::find(self.scoping, |all| walk::walk_do_while_statement(all, it));
        self.looped(changes, |this| {
            this.is_left = false;
            let before = this.known.clone();
            this.visit_statement(&it.body);
            this.known = before;
            let [_, no] = this.condition(&it.test);
            Some(no)
        });
    }

    fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
        if let Some(init) = &it.init {
            self.visit_for_statement_init(init);
        }
        let changes = Changes::find(self.scoping, |all| {
            it.test.iter().for_each(|test| all.visit_expression(test));
            it.update
                .iter()
                .for_each(|update| all.visit_expression(update));
            all.visit_statement(&it.body);
        });
        self.looped(changes, |this| {
            let before = this.known.clone();
            let ended = this.repeated(it.test.as_ref(), &it.body);
            if let Some(update) = &it.update {
                this.known = before;
                this.visit_expression(update);
            }
            ended
        });
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        let changes = Changes::find(self.scoping, |all| walk::walk_for_of_statement(all, it));
        self.each(changes, |this| walk::walk_for_of_statement(this, it));
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        let changes = Changes::find(self.scoping, |all| walk::walk_for_in_statement(all, it));
        self.each(changes, |this| walk::walk_for_in_statement(this, it));
    }

    fn visit_labeled_statement(&mut self, it: &LabeledStatement<'a>) {
        self.apart(|this| walk::walk_labeled_statement(this, it));
    }

    fn visit_try_statement(&mut self, it: &TryStatement<'a>) {
        let before = self.before();
        self.visit_block_statement(&it.block);
        if let Some(handler) = &it.handler {
            let after = std::mem::take(&mut self.known);
            let is_left = std::mem::replace(&mut self.is_left, false);
            self.restore(&before);
            self.visit_catch_clause(handler);
            if self.is_left {
                self.known = after;
                self.is_left = is_left;
            } else if !is_left {
                self.known = join(&after, &self.known);
            }
        }
        if let Some(finalizer) = &it.finalizer {
            self.restore(&before);
            self.is_left = false;
            let count = self.changes.len();
            self.visit_block_statement(finalizer);
            // It runs after a `break` before it.
            if self.changes.len() > count {
                self.broken = self.broken.take().map(|_| Known::default());
            }
        }
    }

    fn visit_switch_statement(&mut self, it: &SwitchStatement<'a>) {
        self.visit_expression(&it.discriminant);
        let place = self.typed(&it.discriminant);
        let name = |test: &Expression<'a>| match test {
            Expression::StringLiteral(name) => Some(Allowed::of_type(name.value.as_str()?)),
            _ => None,
        };
        let text = |test: &Expression<'a>| match test {
            Expression::StringLiteral(text) => text.value.as_str(),
            _ => None,
        };
        let told = self.place(&it.discriminant);
        let tests = it.cases.iter().filter_map(|case| case.test.as_ref());
        let texts: Vec<&'a str> = tests.clone().filter_map(text).collect();
        let named = tests.filter_map(name).fold(Allowed(0), Allowed::or);
        let before = self.before();
        let outer = self.broken.take();
        self.is_left = true;
        for case in &it.cases {
            let (after, is_left) = (self.known.clone(), self.is_left);
            self.restore(&before);
            if let Some(test) = &case.test {
                self.visit_expression(test);
            }
            let allowed = case.test.as_ref().map_or(Some(named.not()), name);
            if let Some((place, allowed)) = place.clone().zip(allowed) {
                self.known = with(&self.known, place, allowed);
            }
            if let Some(place) = told.clone() {
                let facts = self.known.entry(place).or_insert(Facts::NONE);
                match &case.test {
                    Some(test) => {
                        if let Some(text) = text(test) {
                            facts.texts.within(&[text]);
                        }
                    }
                    None => facts.texts.without(&texts),
                }
            }
            if !is_left {
                // The case before goes on here.
                self.known = join(&after, &self.known);
            }
            self.is_left = false;
            self.visit_statements(&case.consequent);
        }
        if it.cases.iter().all(|case| case.test.is_some()) {
            // None of the cases can be the one, or the last one goes on here.
            let last = std::mem::take(&mut self.known);
            self.restore(&before);
            if let Some(place) = place {
                self.known = with(&self.known, place, named.not());
            }
            if let Some(place) = told {
                let facts = self.known.entry(place).or_insert(Facts::NONE);
                facts.texts.without(&texts);
            }
            if !self.is_left {
                self.known = join(&last, &self.known);
            }
            self.is_left = false;
        }
        if let Some(broken) = std::mem::replace(&mut self.broken, outer) {
            self.known = if self.is_left {
                broken
            } else {
                join(&broken, &self.known)
            };
            self.is_left = false;
        }
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.within(|this| {
            if !it.is_expression() {
                // Something can call it before the tests around it.
                this.known.clear();
            }
            walk::walk_function(this, it, flags);
        });
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.within(|this| walk::walk_arrow_function_expression(this, it));
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        self.within(|this| walk::walk_class(this, it));
        self.change(Change::Call);
    }
}
