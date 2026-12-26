//! Finds the variables, fields and results of functions that only ever hold integers, in the whole
//! program at once: what one of them can be depends on what the others can.

use std::rc::Rc;

use oxc_ast::{
    AstKind,
    ast::{Argument, AssignmentExpression, Expression, UpdateExpression},
};
use oxc_semantic::{AstNodes, SymbolFlags};
use oxc_syntax::{node::NodeId, operator::AssignmentOperator, symbol::SymbolId};
use rustc_hash::FxHashMap;

use super::{Analysis, Assigned, Parts, Storage, Type};
use crate::{
    integers::{EXACT, LARGEST, Range, Source, is_literal},
    structs::{self, Form, ListMethod, StructId},
};

/// How often a range can grow before it grows to the next of these at once.
const STEPS: [usize; 3] = [4, 8, 12];

/// How often what the places are given is calculated again after that.
const NARROWINGS: usize = 3;

/// Something that keeps a Number, or gives one.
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
    /// What another place holds.
    Copy(Place),
    Within(Range),
    Unknown,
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
        let is_known = arguments.iter().take(index).all(|it| !it.is_spread());
        let argument = arguments.get(index).and_then(Argument::as_expression);
        argument
            .filter(|_| is_known)
            .map_or(Self::Unknown, Self::Value)
    }
}

/// What is known about the places while their ranges grow.
struct Ranges<'r, 's, 'a> {
    analyses: &'r [Analysis],
    parts: &'r [Parts<'s, 'a>],
    given: FxHashMap<Place, Vec<Given<'r, 'a>>>,
    found: FxHashMap<Place, Range>,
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
    let ranges = ranges.found;
    let structs = Rc::make_mut(&mut all);
    for (place, range) in ranges {
        match place {
            Place::Variable(module, symbol) => {
                if let Some(variable) = analyses[module].variables.get_mut(&symbol) {
                    variable.range = Some(range);
                }
            }
            Place::Field(of, index) => structs[of].fields[index].range = Some(range),
            Place::Result(module, function) => {
                if let Some(function) = analyses[module].direct.get_mut(&function) {
                    function.range = Some(range);
                }
            }
        }
    }
    for place in 0..analyses.len() {
        let mut calls = std::mem::take(&mut analyses[place].imported_calls);
        for it in calls.values_mut() {
            it.range = analyses[it.module].direct[&it.function].range;
        }
        analyses[place].imported_calls = calls;
        analyses[place].structs.all = Rc::clone(&all);
    }
}

impl Ranges<'_, '_, '_> {
    /// Finds the places that only hold Numbers, and all that gives them one.
    fn collect(&mut self) {
        let (analyses, parts) = (self.analyses, self.parts);
        let modules = || analyses.iter().zip(parts).enumerate();
        for (module, (analysis, parts)) in modules() {
            let collector = &parts.collector;
            for (symbol, assigned) in &collector.assigned {
                let flags = collector.scoping.symbol_flags(*symbol);
                let is_candidate = analysis.variables.get(symbol).is_some_and(|it| {
                    it.ty == Type::Number
                        && !it.is_checked
                        && (!flags.intersects(SymbolFlags::FunctionScopedVariable)
                            || collector.parameters.contains(symbol))
                });
                if !is_candidate {
                    continue;
                }
                let mut given = Vec::new();
                for how in assigned {
                    analysis.add_given(collector.nodes, *symbol, how, &mut given);
                }
                let given = given.into_iter().map(|how| Given(module, how));
                self.given
                    .insert(Place::Variable(module, *symbol), given.collect());
            }
            for (id, function) in &analysis.direct {
                if function.returns != Type::Number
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
                self.given
                    .insert(Place::Result(module, *id), returned.collect());
            }
        }
        let structs = analyses.first().map(|it| &it.structs.all);
        for (of, structure) in structs.into_iter().flat_map(|it| it.iter().enumerate()) {
            if !matches!(structure.form, Form::Class | Form::Object) {
                continue;
            }
            for (index, field) in structure.fields.iter().enumerate() {
                if field.ty == Type::Number {
                    self.given.insert(Place::Field(of, index), Vec::new());
                }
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
                    structs::Assigned::Known(_) | structs::Assigned::Undefined => How::Unknown,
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

    fn of(&self, module: usize, expression: &Expression<'_>) -> Option<Range> {
        let analysis = &self.analyses[module];
        let scoping = self.parts[module].collector.scoping;
        analysis.range_in(scoping, expression, &|source| {
            let place = match source {
                Source::Variable(symbol) => Place::Variable(module, symbol),
                Source::Field(StructId(of), index) => Place::Field(of, index),
                Source::Call(call) => {
                    let (module, function) = analysis.called(module, call)?;
                    Place::Result(module, function)
                }
            };
            self.found.get(&place).copied()
        })
    }

    fn or_proven(&self, module: usize, expression: &Expression<'_>) -> Option<Range> {
        let known = &self.analyses[module].known;
        self.of(module, expression)
            .or_else(|| known.range(expression.node_id()))
    }

    /// The range of everything a place is given, or nothing if an `i64` can't hold it.
    fn given(&self, place: Place) -> Option<Range> {
        let current = self.found[&place];
        self.given[&place]
            .iter()
            .try_fold(Range::EMPTY, |range, &Given(module, how)| {
                let analysis = &self.analyses[module];
                let given = match how {
                    How::Value(it) => self.or_proven(module, it)?,
                    How::Compound(it) => {
                        let operator = it.operator.to_binary_operator()?;
                        let right = self.or_proven(module, &it.right)?;
                        analysis.compound_range(it, operator, current, right)?.1
                    }
                    How::Update(it) => analysis.update_range(it, current).1.rounded()?,
                    How::Copy(place) => *self.found.get(&place)?,
                    How::Within(range) => range,
                    How::Unknown => return None,
                };
                Some(range.join(given))
            })
    }

    /// Whether a place is worth keeping as an integer: it counts, or is given what is one. That a
    /// variable is only given literals says little of what else is calculated with it, unless
    /// other code gives it those.
    fn is_natural(&self, place: Place) -> bool {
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
                    let next = given.and_then(|it| grown(current, current.join(it), *growths));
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

impl Analysis {
    /// Adds what an assignment gives a variable.
    fn add_given<'a>(
        &self,
        nodes: &AstNodes<'a>,
        symbol: SymbolId,
        how: &Assigned,
        given: &mut Vec<How<'_, 'a>>,
    ) {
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
                    let taken = taken.find(|it| it.symbol == symbol && it.default.is_none());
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
            _ => How::Unknown,
        });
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
            Some((ListMethod::Reduce, ..)) if index != 2 => How::Unknown,
            Some((ListMethod::Sort, ..)) => How::Unknown,
            Some(_) if index > 0 && self.key_of_callback(nodes, direct).is_none() => {
                How::Within(Range::U32)
            }
            _ => How::Unknown,
        }
    }
}
