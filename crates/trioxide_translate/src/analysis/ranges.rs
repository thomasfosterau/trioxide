//! Finds the variables, fields and results of functions that only ever hold integers, in the whole
//! program at once: what one of them can be depends on what the others can. Those that hold
//! `BigInt`s which no Rust integer is large enough for keep them as any other value.

use std::rc::Rc;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, AssignmentExpression, BinaryExpression, Expression, ForOfStatement, ForStatement,
        ForStatementLeft, UpdateExpression,
    },
};
use oxc_semantic::{AstNodes, Scoping, SymbolFlags};
use oxc_syntax::{
    node::NodeId,
    operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UpdateOperator},
    symbol::SymbolId,
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Analysis, Assigned, Parts, Storage, Type, update_results};
use crate::{
    bigints::Width,
    integers::{EXACT, LARGEST, Range, Source, bitwise, is_literal},
    structs::{self, Form, ListMethod},
};

/// How often a range can grow before it grows to the next of these at once.
const STEPS: [usize; 3] = [4, 8, 12];

/// How often what the places are given is calculated again after that.
const NARROWINGS: usize = 3;

/// The same for a `BigInt`, which can double each time.
const MOST_GROWTHS: usize = 40;

/// A program never runs more additions than this in a loop: that would take months.
const MOST_STEPS: i128 = 1 << 53;

/// What a `js::OptionalInteger` can hold besides `undefined`.
const OPTIONAL: Range = Range {
    min: i32::MIN as i128 + 1,
    max: i32::MAX as i128,
};

/// Something that keeps a Number or `BigInt`, or gives one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Place {
    /// A variable of the module at this place in the program.
    Variable(usize, SymbolId),
    /// The number of the struct, and that of the field.
    Field(usize, usize),
    /// What a function returns.
    Result(usize, NodeId),
}

/// Something that gives a place a value, in the module with this number.
#[derive(Clone, Copy)]
struct Given<'r, 'a>(usize, How<'r, 'a>);

#[derive(Clone, Copy)]
enum How<'r, 'a> {
    Value(&'r Expression<'a>),
    /// `+=` and so on.
    Compound(&'r AssignmentExpression<'a>),
    Update(&'r UpdateExpression<'a>),
    /// What `for` changes a variable by, which nothing else changes, while a test says that it is
    /// on one side of the other operand.
    Loop(Step<'r, 'a>, &'r BinaryExpression<'a>),
    /// What another place holds.
    Copy(Place),
    Within(Range),
    Undefined,
    Unknown,
}

/// What is added to a `BigInt`.
#[derive(Clone, Copy)]
struct Step<'r, 'a> {
    /// `1n` if there is none.
    by: Option<&'r Expression<'a>>,
    is_subtracted: bool,
}

impl<'a> How<'_, 'a> {
    /// The argument that a call passes to the parameter at `index`.
    fn argument(nodes: &AstNodes<'a>, call: NodeId, index: usize) -> Self {
        if let AstKind::AssignmentExpression(it) = nodes.kind(call)
            && it.operator == AssignmentOperator::Assign
        {
            return Self::Value(&it.right);
        }
        let arguments: &[Argument<'a>] = match nodes.kind(call) {
            AstKind::CallExpression(call) => &call.arguments,
            AstKind::NewExpression(new) => &new.arguments,
            _ => &[],
        };
        if arguments.iter().take(index + 1).any(Argument::is_spread) {
            return Self::Unknown;
        }
        match arguments.get(index) {
            Some(it) => it.as_expression().map_or(Self::Unknown, Self::Value),
            None if matches!(nodes.kind(call), AstKind::CallExpression(_)) => Self::Undefined,
            None => Self::Unknown,
        }
    }
}

/// What is known about the places while their ranges grow.
struct Ranges<'r, 's, 'a> {
    analyses: &'r [Analysis],
    parts: &'r [Parts<'s, 'a>],
    given: FxHashMap<Place, Vec<Given<'r, 'a>>>,
    found: FxHashMap<Place, Range>,
    /// The places that hold `BigInt`s.
    bigints: FxHashSet<Place>,
    /// Those that can also be `undefined`, among them the elements of lists. Of Numbers, only
    /// integers of 32 bits are worth another form there.
    optional: FxHashSet<Place>,
}

/// Gives the variables, fields and functions the ranges of those that can be an `i64`.
pub(super) fn find(analyses: &mut [Analysis], parts: &[Parts<'_, '_>]) {
    let Some(first) = analyses.first() else {
        return;
    };
    let mut all = Rc::clone(&first.structs.all);
    let mut ranges = Ranges {
        analyses,
        parts,
        given: FxHashMap::default(),
        found: FxHashMap::default(),
        bigints: FxHashSet::default(),
        optional: FxHashSet::default(),
    };
    ranges.collect();
    loop {
        ranges.solve();
        // Without one, those that depend on it may no longer be worth it either.
        let places = ranges.found.iter();
        let others: Vec<Place> = places
            .filter(|(place, range)| range.is_empty() || !ranges.is_natural(**place))
            .map(|(place, _)| *place)
            .collect();
        if others.is_empty() {
            break;
        }
        for place in others {
            ranges.found.remove(&place);
        }
    }
    let Ranges {
        found,
        bigints,
        optional,
        ..
    } = ranges;
    let structs = Rc::make_mut(&mut all);
    for (place, range) in found {
        let bigint = if optional.contains(&place) {
            Type::OptionalBigInt(Width::of_optional(range))
        } else {
            Type::BigInt(Width::of(range))
        };
        let is_bigint = bigints.contains(&place);
        let keep = |ty: &mut Type, of: &mut Option<Range>| {
            *of = Some(range);
            if is_bigint {
                *ty = bigint;
            }
        };
        match place {
            Place::Variable(module, symbol) => {
                if let Some(variable) = analyses[module].variables.get_mut(&symbol) {
                    keep(&mut variable.ty, &mut variable.range);
                }
            }
            Place::Field(of, index) => {
                let is_list = structs[of].form == Form::List;
                let field = &mut structs[of].fields[index];
                keep(&mut field.ty, &mut field.range);
                if is_list && !is_bigint {
                    field.ty = Type::OptionalInteger;
                }
            }
            Place::Result(module, function) => {
                if let Some(function) = analyses[module].direct.get_mut(&function) {
                    keep(&mut function.returns, &mut function.range);
                }
            }
        }
    }
    let settle = |ty: &mut Type| {
        if ty.defined() == Type::BigInt(Width::Unknown) {
            *ty = Type::Any;
        }
    };
    for field in structs.iter_mut().flat_map(|it| &mut it.fields) {
        settle(&mut field.ty);
    }
    for analysis in analyses.iter_mut() {
        for variable in analysis.variables.values_mut() {
            settle(&mut variable.ty);
        }
        for function in analysis.direct.values_mut() {
            settle(&mut function.returns);
        }
        analysis.has_ranges = true;
    }
    for place in 0..analyses.len() {
        let mut calls = std::mem::take(&mut analyses[place].imported_calls);
        for it in calls.values_mut() {
            it.range = analyses[it.module].direct[&it.function].range;
        }
        analyses[place].imported_calls = calls;
        analyses[place].structs.all = Rc::clone(&all);
        update_results(analyses, place);
    }
}

impl<'r, 'a> Ranges<'r, '_, 'a> {
    /// Finds the places that only hold Numbers, and all that gives them one.
    fn collect(&mut self) {
        let (analyses, parts) = (self.analyses, self.parts);
        let is_followed = |ty: Type| matches!(ty.defined(), Type::Number | Type::BigInt(_));
        let modules = || analyses.iter().zip(parts).enumerate();
        for (module, (analysis, parts)) in modules() {
            let collector = &parts.collector;
            for (symbol, assigned) in &collector.assigned {
                let flags = collector.scoping.symbol_flags(*symbol);
                let is_candidate = analysis.variables.get(symbol).is_some_and(|it| {
                    is_followed(it.ty)
                        && !it.is_checked
                        // Other `var`s may be `undefined` first.
                        && (it.ty == Type::Number
                            || !flags.intersects(SymbolFlags::FunctionScopedVariable)
                            || collector.parameters.contains(symbol))
                });
                if !is_candidate {
                    continue;
                }
                let mut given = Vec::new();
                let ty = analysis.variables[symbol].ty;
                let is_bigint = matches!(ty.defined(), Type::BigInt(_));
                for how in assigned {
                    // Only its declaration and this change it.
                    let step = (is_bigint && assigned.len() == 2)
                        .then(|| loop_step(collector.scoping, collector.nodes, *symbol, how));
                    match step.flatten() {
                        Some(step) => given.push(step),
                        None => analysis.add_given(collector.nodes, *symbol, how, &mut given),
                    }
                }
                let given = given.into_iter().map(|how| Given(module, how));
                self.add(Place::Variable(module, *symbol), ty, given.collect());
            }
            for (id, function) in &analysis.direct {
                if !is_followed(function.returns)
                    || function.is_callback()
                    || function.is_value()
                    || function.is_coroutine()
                {
                    continue;
                }
                let returned = function.return_statements.iter().map(|node| {
                    let value = match collector.nodes.kind(*node) {
                        AstKind::ReturnStatement(it) => it.argument.as_ref(),
                        AstKind::ArrowFunctionExpression(it) => it.body.as_expression(),
                        _ => None,
                    };
                    Given(module, value.map_or(How::Unknown, How::Value))
                });
                let place = Place::Result(module, *id);
                self.add(place, function.returns, returned.collect());
            }
        }
        let structs = analyses.first().map(|it| &it.structs.all);
        for (of, structure) in structs.into_iter().flat_map(|it| it.iter().enumerate()) {
            for (index, field) in structure.fields.iter().enumerate() {
                let ty = match (structure.form, field.ty) {
                    // Reading past the end gives `undefined`.
                    (Form::List, ty) if is_followed(ty) => ty.or_undefined(),
                    (Form::Class | Form::Object, ty @ (Type::Number | Type::BigInt(_))) => ty,
                    _ => continue,
                };
                self.add(Place::Field(of, index), ty, Vec::new());
            }
        }
        for (module, (analysis, parts)) in modules() {
            let nodes = parts.collector.nodes;
            let several = analysis.dispatches.iter();
            let several = several.flat_map(|(call, all)| all.iter().map(move |(_, it)| (call, it)));
            for (call, it) in analysis.imported_calls.iter().chain(several) {
                let function = &analyses[it.module].direct[&it.function];
                for (index, parameter) in function.parameters.iter().enumerate() {
                    if let Some(given) = self.given.get_mut(&Place::Variable(it.module, *parameter))
                    {
                        given.push(Given(module, How::argument(nodes, *call, index)));
                    }
                }
            }
            // A call of one of several can only return these as any other value.
            for it in analysis.dispatches.values().flatten().map(|(_, it)| it) {
                let place = Place::Result(it.module, it.function);
                if (self.bigints.contains(&place) || self.optional.contains(&place))
                    && let Some(given) = self.given.get_mut(&place)
                {
                    given.push(Given(module, How::Unknown));
                }
            }
            for &(of, index, value) in &parts.field_values {
                let Some(given) = self.given.get_mut(&Place::Field(of.0, index)) else {
                    continue;
                };
                let how = match value {
                    structs::Assigned::Value(it) => How::Value(it),
                    structs::Assigned::Compound(it) => How::Compound(it),
                    structs::Assigned::Update(it) => How::Update(it),
                    structs::Assigned::Property(object, name) => analysis
                        .field_place(object, name)
                        .map_or(How::Unknown, |(of, index)| {
                            How::Copy(Place::Field(of.0, index))
                        }),
                    structs::Assigned::Result(function) => {
                        How::Copy(Place::Result(module, function))
                    }
                    structs::Assigned::Field(of, index) => How::Copy(Place::Field(of.0, index)),
                    structs::Assigned::Undefined => How::Undefined,
                    structs::Assigned::Known(_) => How::Unknown,
                };
                given.push(Given(module, how));
            }
        }
        self.found = self
            .given
            .keys()
            .map(|place| (*place, Range::EMPTY))
            .collect();
    }

    fn add(&mut self, place: Place, ty: Type, given: Vec<Given<'r, 'a>>) {
        match ty {
            Type::BigInt(_) => {
                self.bigints.insert(place);
            }
            Type::OptionalNumber => {
                self.optional.insert(place);
            }
            Type::OptionalBigInt(_) => {
                self.optional.insert(place);
                self.bigints.insert(place);
            }
            _ => {}
        }
        self.given.insert(place, given);
    }

    /// What is known of the range of a variable and so on in a module.
    fn source(&self, module: usize, source: Source) -> Option<Range> {
        let place = match source {
            Source::Variable(symbol) => Place::Variable(module, symbol),
            Source::Field(of, index) => Place::Field(of.0, index),
            Source::Call(call) => {
                let (module, function) = self.analyses[module].called(module, call)?;
                Place::Result(module, function)
            }
        };
        self.found.get(&place).copied()
    }

    fn of(&self, module: usize, expression: &Expression<'_>) -> Option<Range> {
        let scoping = self.parts[module].collector.scoping;
        self.analyses[module].range_in(scoping, expression, &|it| self.source(module, it))
    }

    /// The same for one that gives `BigInt`s.
    fn of_bigint(&self, module: usize, expression: &Expression<'_>) -> Option<Range> {
        let scoping = self.parts[module].collector.scoping;
        self.analyses[module].bigint_range_in(scoping, expression, &|it| self.source(module, it))
    }

    fn or_proven(&self, module: usize, expression: &Expression<'_>) -> Option<Range> {
        let known = &self.analyses[module].known;
        self.of(module, expression)
            .or_else(|| known.range(expression.node_id()))
    }

    /// The range of an expression that may be `undefined`, if it isn't.
    fn of_optional(&self, module: usize, expression: &Expression<'_>) -> Option<Range> {
        let proven = self.or_proven(module, expression);
        match self.of_element(module, expression) {
            Some(range) => Some(range.within(proven)),
            None => proven,
        }
    }

    /// The same as far as that follows from what lists and other places hold.
    fn of_element(&self, module: usize, expression: &Expression<'_>) -> Option<Range> {
        let analysis = &self.analyses[module];
        let scoping = self.parts[module].collector.scoping;
        let of = |it: &Expression<'_>| self.of_optional(module, it);
        let element = |list: &Expression<'_>| {
            let (list, _) = analysis.list(list)?;
            self.found.get(&Place::Field(list.of.0, 0)).copied()
        };
        match expression {
            Expression::ParenthesizedExpression(it) => of(&it.expression),
            Expression::ConditionalExpression(it) => {
                Some(of(&it.consequent)?.join(of(&it.alternate)?))
            }
            Expression::LogicalExpression(it) if it.operator != LogicalOperator::And => {
                Some(of(&it.left)?.join(of(&it.right)?))
            }
            Expression::ComputedMemberExpression(it) => {
                element(&it.object).or_else(|| analysis.typed_element_range(scoping, it))
            }
            Expression::CallExpression(it) if let Some((_, method)) = analysis.list_call(it) => {
                let Expression::StaticMemberExpression(member) = &it.callee else {
                    return None;
                };
                let is_element = method.gives_element();
                is_element.then(|| element(&member.object)).flatten()
            }
            _ if analysis.type_of(scoping, expression) == Type::Undefined => Some(Range::EMPTY),
            _ => {
                let source = analysis.source(scoping, expression)?;
                let is_optional = analysis.type_of_source(source) == Some(Type::OptionalNumber);
                self.source(module, source).filter(|_| is_optional)
            }
        }
    }

    /// The range of everything that a place is given which can be `undefined`, if an `i32` holds
    /// that and one more value.
    fn given_optional(&self, place: Place) -> Option<Range> {
        let mut range = Range::EMPTY;
        for &Given(module, how) in &self.given[&place] {
            range = range.join(match how {
                How::Value(it) => self.of_optional(module, it)?,
                // Of `undefined`, operators on bits make 0, and all others NaN.
                How::Compound(it) => bitwise(it.operator.to_binary_operator()?)?,
                How::Copy(place) => *self.found.get(&place)?,
                How::Within(range) => range,
                How::Undefined => Range::EMPTY,
                How::Update(_) | How::Loop(..) | How::Unknown => return None,
            });
        }
        (range.is_empty() || range.within(Some(OPTIONAL)) == range).then_some(range)
    }

    /// The range of everything a place is given, or nothing if an `i64` can't hold it.
    fn given(&self, place: Place) -> Option<Range> {
        if self.bigints.contains(&place) {
            return self.given_bigints(place);
        }
        if self.optional.contains(&place) {
            return self.given_optional(place);
        }
        let current = self.found[&place];
        self.given[&place]
            .iter()
            .try_fold(Range::EMPTY, |range, &Given(module, how)| {
                let analysis = &self.analyses[module];
                let given = match how {
                    How::Value(it) => self.or_proven(module, it)?,
                    How::Compound(it) => {
                        let operator = it.operator.to_binary_operator()?;
                        let right = self.or_proven(module, &it.right);
                        analysis.compound_range(it, operator, current, right)?.1
                    }
                    How::Update(it) => analysis.update_range(it, current).1.rounded()?,
                    How::Copy(place) => *self.found.get(&place)?,
                    How::Within(range) => range,
                    How::Loop(..) | How::Undefined | How::Unknown => return None,
                };
                Some(range.join(given))
            })
    }

    /// The same for one that holds `BigInt`s, of which an `i128` holds everything that is
    /// followed.
    ///
    /// Sums would never stop growing here. So the range of what else it is given is extended by
    /// as much as all additions that a program has the time for can change it.
    fn given_bigints(&self, place: Place) -> Option<Range> {
        let current = self.found[&place];
        let mut range = Range::EMPTY;
        let mut steps = Vec::new();
        let mut ends = Vec::new();
        let is_undefined = |module: usize, it: &Expression<'_>| {
            let scoping = self.parts[module].collector.scoping;
            self.analyses[module].type_of(scoping, it) == Type::Undefined
        };
        let is_optional = self.optional.contains(&place);
        for &Given(module, how) in &self.given[&place] {
            range = range.join(match how {
                How::Undefined if is_optional => continue,
                How::Value(it) if is_optional && is_undefined(module, it) => continue,
                How::Value(it) => match self.step_of(place, module, it) {
                    Some(step) => {
                        steps.push(self.stepped(module, step)?);
                        continue;
                    }
                    None => self.of_bigint(module, it)?,
                },
                How::Compound(it) => {
                    let operator = it.operator.to_binary_operator()?;
                    if let BinaryOperator::Addition | BinaryOperator::Subtraction = operator {
                        let step = Step {
                            by: Some(&it.right),
                            is_subtracted: operator == BinaryOperator::Subtraction,
                        };
                        steps.push(self.stepped(module, step)?);
                        continue;
                    }
                    let right = self.of_bigint(module, &it.right)?;
                    Range::of_bigints(operator, current, right)?
                }
                How::Update(it) => {
                    steps.push(self.stepped(module, Step::of(it))?);
                    continue;
                }
                How::Loop(step, test) => {
                    let step = self.stepped(module, step)?;
                    match self.end(module, test, step) {
                        Some(end) => ends.push(end),
                        None => steps.push(step),
                    }
                    continue;
                }
                How::Copy(place) => *self.found.get(&place)?,
                How::Within(range) => range,
                How::Undefined | How::Unknown => return None,
            });
        }
        if range.is_empty() {
            return Some(range);
        }
        let first = range;
        for step in steps.into_iter().filter(|it| !it.is_empty()) {
            let extended = Range {
                min: first.min + step.min.min(0).checked_mul(MOST_STEPS)?,
                max: first.max + step.max.max(0).checked_mul(MOST_STEPS)?,
            };
            range = range.join(extended.followed()?);
        }
        ends.iter()
            .fold(range, |range, end| range.join(*end))
            .followed()
    }

    /// The range of what a step adds.
    fn stepped(&self, module: usize, step: Step<'_, '_>) -> Option<Range> {
        let by = match step.by {
            Some(by) => self.of_bigint(module, by)?,
            None => Range::only(1),
        };
        if step.is_subtracted {
            Range::of_negated(oxc_syntax::operator::UnaryOperator::UnaryNegation, by)
        } else {
            Some(by)
        }
    }

    /// `e` if the value given to the variable `x` is `x + e` or `x - e`.
    fn step_of(
        &self,
        place: Place,
        module: usize,
        value: &'r Expression<'a>,
    ) -> Option<Step<'r, 'a>> {
        let Expression::BinaryExpression(it) = value else {
            return None;
        };
        let scoping = self.parts[module].collector.scoping;
        let is_itself = |it: &Expression<'_>| {
            matches!(self.analyses[module].source(scoping, it), Some(Source::Variable(symbol))
                if place == Place::Variable(module, symbol))
        };
        let (by, is_subtracted) = match it.operator {
            BinaryOperator::Addition if is_itself(&it.left) => (&it.right, false),
            BinaryOperator::Addition if is_itself(&it.right) => (&it.left, false),
            BinaryOperator::Subtraction if is_itself(&it.left) => (&it.right, true),
            _ => return None,
        };
        Some(Step {
            by: Some(by),
            is_subtracted,
        })
    }

    /// What a variable that a loop changes by `step` as long as `test` is true can get to be.
    fn end(&self, module: usize, test: &BinaryExpression<'_>, step: Range) -> Option<Range> {
        let end = &test.right;
        let end = self
            .of_bigint(module, end)
            .or_else(|| self.or_proven(module, end))?;
        if step.is_empty() || end.is_empty() {
            return Some(Range::EMPTY);
        }
        // Until the test, it is at most what passed the one before, and one more step.
        let last = match test.operator {
            BinaryOperator::LessThan if step.min >= 0 => end.max + step.max - 1,
            BinaryOperator::LessEqualThan if step.min >= 0 => end.max + step.max,
            BinaryOperator::GreaterThan if step.max <= 0 => end.min + step.min + 1,
            BinaryOperator::GreaterEqualThan if step.max <= 0 => end.min + step.min,
            _ => return None,
        };
        Some(Range::only(last))
    }

    /// Whether a place is worth keeping as an integer: it counts, or is given what is one. That a
    /// variable is only given literals says little of what else is calculated with it, unless
    /// other code gives it those.
    fn is_natural(&self, place: Place) -> bool {
        // Any other form of a `BigInt` is slower.
        if self.bigints.contains(&place) {
            return true;
        }
        if self.optional.contains(&place) {
            let is_list = matches!(place, Place::Field(..));
            return self.given[&place]
                .iter()
                .any(|&Given(module, how)| match how {
                    // Lists that change, like those of flags, gain from being smaller. Constant
                    // ones are mostly factors of other Numbers.
                    How::Value(it) => {
                        !is_literal(it) || is_list && !self.is_in_array_literal(module, it)
                    }
                    How::Undefined => false,
                    _ => true,
                });
        }
        // A function that only returns Numbers it was given as such would have to convert them.
        let is_result = match place {
            Place::Field(..) => return true,
            Place::Result(..) => true,
            Place::Variable(module, symbol) => {
                if self.analyses[module].variables[&symbol].storage == Storage::Constant
                    || self.parts[module].collector.parameters.contains(&symbol)
                {
                    return true;
                }
                false
            }
        };
        self.given[&place]
            .iter()
            .any(|&Given(module, how)| match how {
                How::Value(it) => (is_result || !is_literal(it)) && self.of(module, it).is_some(),
                How::Unknown => false,
                _ => true,
            })
    }

    /// Whether a value is one of those between the brackets of `[a, b]`.
    fn is_in_array_literal(&self, module: usize, value: &Expression<'_>) -> bool {
        let nodes = self.parts[module].collector.nodes;
        matches!(
            nodes.parent_kind(value.node_id()),
            AstKind::ArrayExpression(_)
        )
    }

    /// Lets the ranges grow until they hold everything the places are given.
    fn solve(&mut self) {
        loop {
            let mut places: Vec<Place> = self.found.keys().copied().collect();
            places.sort_unstable();
            for range in self.found.values_mut() {
                *range = Range::EMPTY;
            }
            let count = places.len();
            let mut growths = vec![0; count];
            loop {
                let mut changed = false;
                for (place, growths) in places.iter().zip(&mut growths) {
                    let Some(&current) = self.found.get(place) else {
                        continue;
                    };
                    let given = self.given(*place);
                    let next = given.and_then(|it| {
                        let next = current.join(it);
                        if self.bigints.contains(place) {
                            return (*growths < MOST_GROWTHS)
                                .then(|| grown_bigint(current, next, *growths));
                        }
                        if self.optional.contains(place) {
                            let is_often = *growths >= STEPS[0] && next != current;
                            return Some(if is_often { OPTIONAL } else { next });
                        }
                        grown(current, next, *growths)
                    });
                    changed |= next != Some(current);
                    match next {
                        Some(next) => {
                            *growths += usize::from(next != current && !current.is_empty());
                            self.found.insert(*place, next);
                        }
                        None => {
                            self.found.remove(place);
                        }
                    }
                }
                if !changed {
                    break;
                }
            }
            // Those that are left can have grown for something that one that isn't gave them.
            if self.found.len() < count {
                continue;
            }
            // They can have grown too far, as what bounds them can come later. What follows from
            // ranges that hold everything holds everything too.
            for place in places.iter().cycle().take(count * NARROWINGS) {
                if let Some(given) = self.given(*place) {
                    let current = self.found[place];
                    self.found.insert(*place, given.within(Some(current)));
                }
            }
            return;
        }
    }
}

impl<'a> Step<'_, 'a> {
    fn of(it: &UpdateExpression<'a>) -> Self {
        Self {
            by: None,
            is_subtracted: it.operator == UpdateOperator::Decrement,
        }
    }
}

/// How a `for` loop changes its variable, if `how` is that and its test compares the variable.
fn loop_step<'r, 'a>(
    scoping: &Scoping,
    nodes: &AstNodes<'a>,
    symbol: SymbolId,
    how: &Assigned,
) -> Option<How<'r, 'a>> {
    let (Assigned::Update(node) | Assigned::Assignment(node)) = how else {
        return None;
    };
    let step = match nodes.kind(*node) {
        AstKind::UpdateExpression(it) => Step::of(it),
        AstKind::AssignmentExpression(it) => Step {
            by: Some(&it.right),
            is_subtracted: match it.operator.to_binary_operator()? {
                BinaryOperator::Addition => false,
                BinaryOperator::Subtraction => true,
                _ => return None,
            },
        },
        _ => return None,
    };
    let AstKind::ForStatement(ForStatement {
        test: Some(Expression::BinaryExpression(test)),
        update: Some(update),
        ..
    }) = nodes.parent_kind(*node)
    else {
        return None;
    };
    let Expression::Identifier(id) = &test.left else {
        return None;
    };
    let tested = scoping.get_reference(id.reference_id.get()?).symbol_id();
    (update.node_id() == *node && tested == Some(symbol)).then_some(How::Loop(step, test))
}

/// `next`, further in the directions in which it has grown often.
fn grown(current: Range, next: Range, growths: usize) -> Option<Range> {
    if next == current || growths < STEPS[0] {
        return Some(next);
    }
    let end = match growths {
        _ if growths < STEPS[1] => EXACT,
        _ if growths < STEPS[2] => LARGEST,
        _ => return None,
    };
    Some(Range {
        min: if next.min < current.min {
            next.min.min(-end)
        } else {
            next.min
        },
        max: if next.max > current.max {
            next.max.max(end)
        } else {
            next.max
        },
    })
}

/// The same for `BigInt`s. What a mask or `BigInt.asUintN` bounds is reached at once that way, and
/// not by one addition at a time.
fn grown_bigint(current: Range, next: Range, growths: usize) -> Range {
    if growths < STEPS[0] {
        return next;
    }
    let ends = [u32::MAX.into(), u64::MAX.into()];
    let up = |value: i128| ends.into_iter().find(|end| value <= *end).unwrap_or(value);
    Range {
        min: match next.min {
            min if min >= current.min => min,
            0.. => 0,
            min => !up(!min),
        },
        max: if next.max > current.max {
            up(next.max)
        } else {
            next.max
        },
    }
}

impl Analysis {
    /// Adds what an assignment gives a variable.
    fn add_given<'a>(
        &self,
        nodes: &AstNodes<'a>,
        symbol: SymbolId,
        how: &Assigned,
        given: &mut Vec<How<'_, 'a>>,
    ) {
        if matches!(how, Assigned::Undefined) && self.variables[&symbol].starts_blank() {
            return;
        }
        given.push(match how {
            Assigned::Declarator(node) => match nodes.kind(*node) {
                AstKind::VariableDeclarator(it) => {
                    it.init.as_ref().map_or(How::Unknown, How::Value)
                }
                _ => How::Unknown,
            },
            Assigned::Assignment(node) => match nodes.kind(*node) {
                AstKind::AssignmentExpression(it) if it.operator.is_assign() => {
                    How::Value(&it.right)
                }
                AstKind::AssignmentExpression(it) if !it.operator.is_logical() => How::Compound(it),
                _ => How::Unknown,
            },
            Assigned::Update(node) => match nodes.kind(*node) {
                AstKind::UpdateExpression(it) => How::Update(it),
                _ => How::Unknown,
            },
            Assigned::Property(node) => match nodes.kind(*node) {
                AstKind::VariableDeclarator(it) => {
                    let taken = structs::taken_apart(&it.id).unwrap_or_default();
                    let mut taken = taken.iter();
                    let taken = taken.find(|it| {
                        it.symbol == symbol && it.default.is_none() && it.rest.is_none()
                    });
                    let field = taken.zip(it.init.as_ref());
                    let field = field.and_then(|(it, init)| self.field_place(init, it.name));
                    field.map_or(How::Unknown, |(of, index)| {
                        How::Copy(Place::Field(of.0, index))
                    })
                }
                _ => How::Unknown,
            },
            Assigned::Arguments(index, calls) => {
                let calls = calls.iter();
                given.extend(calls.map(|call| How::argument(nodes, *call, *index)));
                return;
            }
            Assigned::Callback(index, function) => self.given_by_list(nodes, *function, *index),
            Assigned::Element(node) | Assigned::Entry(node, true) => match nodes.kind(*node) {
                AstKind::ForOfStatement(it) if self.numbered_loop(it).is_some() => {
                    How::Within(Range::U32)
                }
                AstKind::ForOfStatement(it) => self.given_by_loop(it),
                _ => How::Unknown,
            },
            Assigned::Entry(node, false) => match nodes.kind(*node) {
                AstKind::ForOfStatement(it) => self.given_by_loop(it),
                _ => How::Unknown,
            },
            Assigned::Undefined => How::Undefined,
            _ => How::Unknown,
        });
    }

    /// The elements that a loop over a list, or over its entries, gives a variable of its own.
    fn given_by_loop<'r, 'a>(&self, it: &ForOfStatement<'a>) -> How<'r, 'a> {
        if !matches!(it.left, ForStatementLeft::VariableDeclaration(_)) {
            return How::Unknown;
        }
        let list = match self.numbered_loop(it) {
            Some((list, ..)) => Some(list),
            None => self.list(&it.right).map(|(list, _)| list),
        };
        list.map_or(How::Unknown, |list| How::Copy(Place::Field(list.of.0, 0)))
    }

    /// What a list's method passes to a parameter of a closure.
    fn given_by_list<'r, 'a>(
        &self,
        nodes: &AstNodes<'a>,
        function: NodeId,
        index: usize,
    ) -> How<'r, 'a> {
        let direct = &self.direct[&function];
        match self.callback(nodes, direct) {
            Some((method, ..))
                if method == ListMethod::Replace
                    || method.is_reduction() && index == 0
                    || method.callback().is_some_and(|(most, _)| index >= most) =>
            {
                How::Unknown
            }
            Some((method, ..))
                if index == 0 || index == 1 && (method.is_reduction() || method.is_sort()) =>
            {
                self.list_of_callback(nodes, direct)
                    .map_or(How::Unknown, |list| How::Copy(Place::Field(list.of.0, 0)))
            }
            Some(_) if self.key_of_callback(nodes, direct).is_none() => How::Within(Range::U32),
            _ => How::Unknown,
        }
    }
}
