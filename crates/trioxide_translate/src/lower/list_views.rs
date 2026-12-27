//! Lists of Numbers and other plain values that a loop uses. As for typed arrays
//! ([`super::array_views`]), the generated code finds out once before the loop where their elements
//! are. An assignment can still make a list longer, which moves them, so it looks again after one
//! that did.
//!
//! Before a loop like `for (let i = 0; i < limit; i++)`, it also finds out whether the lists have all
//! elements that the loop uses with `i`. For that case there is a loop without any checks, in which
//! LLVM can use vector instructions.

use std::fmt::Write as _;

use oxc_ast::ast::{Expression, Statement};
use oxc_syntax::{operator::LogicalOperator, symbol::SymbolId};

use super::{
    Capture, Lowerer, Stored,
    array_views::{Home, Uses},
    shared_rounds::compared,
    structs::stored_element,
};
use crate::{
    analysis::{FrameId, Storage, Type},
    structs::StructId,
};

/// `variable + offset`, or only the offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Index {
    variable: Option<SymbolId>,
    offset: i32,
}

/// An element of a list that a loop uses.
pub(super) struct ListUse<'e, 'a> {
    list: &'e Expression<'a>,
    of: StructId,
    /// What holds the list, if that is known.
    home: Option<Home>,
    index: Option<Index>,
    is_written: bool,
    /// Whether elements are copied, and nothing is freed when they are replaced.
    is_plain: bool,
}

/// A variable for the elements of a list.
pub(super) struct ListView {
    home: Home,
    frame: FrameId,
    of: StructId,
    name: String,
    /// The list, for when the variable isn't enough.
    list: Stored,
}

/// The variables that say whether lists have all elements that a loop uses.
pub(super) struct Rounds {
    frame: FrameId,
    /// What the loop counts with.
    variable: SymbolId,
    /// The variable with the integer that it stays below.
    limit: String,
    /// The variable that is `true` if they do.
    is_covered: String,
    /// The lists, and the largest offset from `variable` of each.
    lists: Vec<(Home, i32)>,
}

/// How to use an element of a list whose elements are at hand.
#[derive(Debug, Clone)]
pub(super) struct ElementView {
    name: String,
    list: Stored,
    /// Code that says whether the element surely is there, if its index isn't negative.
    inside: Option<String>,
    /// Looks again where the elements are, of all lists that the assigned one could be.
    again: String,
    index: String,
    item: String,
}

impl ElementView {
    /// Reads the element.
    pub(super) fn get(&self, index: &str) -> String {
        let Self { name, item, .. } = self;
        let key = &self.index;
        let read = match &self.inside {
            // SAFETY: `ListView::covers` was asked before the loop.
            Some(inside) => format!("unsafe {{ {name}.at_inside({key}, {inside}) }}"),
            None => format!("{name}.at({key})"),
        };
        let place = &self.list.place;
        let again = self
            .list
            .wrap(&format!("js::Viewed::at_again(&{place}, {key})?"));
        format!(
            "({{ let {key} = {index}; match {read} {{ Some({item}) => {item}, None => {again} }} }})"
        )
    }

    /// Assigns the element, as a statement.
    pub(super) fn set(&self, index: &str, value: &str) -> String {
        let Self {
            name, item, again, ..
        } = self;
        let key = &self.index;
        let put = match &self.inside {
            // SAFETY: as in `get`.
            Some(inside) => format!("unsafe {{ {name}.put_inside({key}, {inside}, {item}) }}"),
            None => format!("{name}.put({key}, {item})"),
        };
        let place = &self.list.place;
        let put_again = self
            .list
            .wrap(&format!("js::Viewed::put_again(&{place}, {key}, {item})?"));
        format!(
            "{{ let ({key}, {item}) = ({index}, {value}); if !{put} {{ {put_again}; {again} }} }}"
        )
    }
}

impl<'a> Lowerer<'_, 'a> {
    /// Whether a variable stays the same in a loop.
    fn keeps_variable(&self, symbol: SymbolId, uses: &Uses<'_, 'a>) -> bool {
        if uses.written.contains(&symbol) {
            return false;
        }
        // Functions could assign others.
        let is_own = || {
            self.variable(symbol).is_some_and(|it| {
                matches!(
                    it.storage,
                    Storage::Constant | Storage::Local | Storage::Fixed
                )
            })
        };
        let mut references = self.module.scoping.get_resolved_references(symbol);
        uses.called.is_empty() || is_own() || !references.any(oxc_semantic::Reference::is_write)
    }

    /// Whether what `home` is stays the same in a loop.
    fn keeps(&self, home: &Home, uses: &Uses<'_, 'a>) -> bool {
        match home {
            Home::Variable(symbol) => self.keeps_variable(*symbol, uses),
            Home::Field(object, name) => {
                object.is_none_or(|it| self.keeps_variable(it, uses))
                    && !uses.fields.contains(name)
                    && (uses.called.is_empty() || !self.calls_assign(name, uses))
            }
            Home::Row(rows, index, of) => {
                index
                    .variable
                    .is_none_or(|it| self.keeps_variable(it, uses))
                    && self.keeps(rows, uses)
                    && uses.lists.iter().all(|it| it.is_plain || !it.is_written)
                    && !self.calls_change(*of, uses)
            }
        }
    }

    /// Whether functions that a loop calls can change the elements of a kind of list.
    fn calls_change(&self, of: StructId, uses: &Uses<'_, 'a>) -> bool {
        let changes = &self.module.analysis.function_changes;
        !uses.called.is_empty() && changes.have(&uses.called, of, 0)
    }

    /// Whether functions that a loop calls can assign a field with this name.
    fn calls_assign(&self, name: &str, uses: &Uses<'_, 'a>) -> bool {
        let analysis = &self.module.analysis;
        analysis.structs.all.iter().enumerate().any(|(of, it)| {
            let mut fields = it.fields.iter().enumerate();
            fields.any(|(field, it)| {
                it.name == name
                    && (analysis.function_changes).have(&uses.called, StructId(of), field)
            })
        })
    }

    /// `variable`, `variable + 1`, `1` and so on.
    fn index_of(&self, it: &Expression<'a>) -> Option<Index> {
        let offset = |variable| {
            let offset = self.offset(it, variable)?;
            Some(Index {
                variable: Some(variable),
                offset,
            })
        };
        let variable = |it: &Expression<'a>| match it.get_inner_expression() {
            Expression::Identifier(id) => self
                .settled(id)
                .filter(|it| self.variable(*it).is_some_and(|it| it.ty == Type::Number)),
            _ => None,
        };
        match it.get_inner_expression() {
            Expression::Identifier(_) => offset(variable(it)?),
            Expression::BinaryExpression(binary) => {
                offset(variable(&binary.left).or_else(|| variable(&binary.right))?)
            }
            _ => Some(Index {
                variable: None,
                offset: super::shared_rounds::literal(it)?,
            }),
        }
    }

    /// What holds the list that an expression evaluates to.
    fn list_home(&self, list: &Expression<'a>) -> Option<Home> {
        match list.get_inner_expression() {
            Expression::Identifier(id) => {
                let symbol = self.symbol(id)?;
                // These aren't on the heap.
                if self.module.analysis.arrays.contains(&symbol) || self.slice(list).is_some() {
                    return None;
                }
            }
            Expression::ComputedMemberExpression(it) if !it.optional => {
                let (rows, _) = self.module.analysis.list(&it.object)?;
                if rows.is_nullable {
                    return None;
                }
                let home = self.list_home(&it.object)?;
                return Some(Home::Row(
                    Box::new(home),
                    self.index_of(&it.expression)?,
                    rows.of,
                ));
            }
            // Such a field may not be there yet.
            Expression::StaticMemberExpression(it)
                if self
                    .instance_field(&it.object, &it.property.name)?
                    .late
                    .is_some() =>
            {
                return None;
            }
            Expression::PrivateFieldExpression(it)
                if self
                    .instance_field(&it.object, &self.module.analysis.private_field(&it.field))?
                    .late
                    .is_some() =>
            {
                return None;
            }
            _ => {}
        }
        self.home(list)
    }

    /// Notes that a loop uses an element of a list.
    pub(super) fn uses_list<'e>(
        &self,
        list: &'e Expression<'a>,
        index: &Expression<'a>,
        uses: &mut Uses<'e, 'a>,
        is_written: bool,
    ) -> Option<()> {
        let (ty, element) = self.module.analysis.list(list)?;
        uses.lists.push(ListUse {
            list,
            of: ty.of,
            home: self.list_home(list),
            index: self.index_of(index),
            is_written,
            is_plain: stored_element(element).is_copied(),
        });
        Some(())
    }

    /// Opens a block that has the elements of the lists at hand which a loop uses, and returns how
    /// many there are.
    pub(super) fn view_lists(&mut self, uses: &Uses<'_, 'a>, out: &mut String) -> Option<usize> {
        let kept = |it: &ListUse<'_, 'a>| {
            let home = it.home.as_ref().filter(|it| self.keeps(it, uses));
            home.cloned()
        };
        // Without a look at these, nothing would tell that they moved.
        let unseen: Vec<StructId> = uses
            .lists
            .iter()
            .filter(|it| it.is_written && kept(it).is_none())
            .map(|it| it.of)
            .collect();
        let mut found: Vec<(Home, &Expression<'a>, StructId)> = Vec::new();
        for it in &uses.lists {
            if !it.is_plain || unseen.contains(&it.of) || self.calls_change(it.of, uses) {
                continue;
            }
            let Some(home) = kept(it) else { continue };
            if self.list_view(&home).is_none() && found.iter().all(|(other, ..)| *other != home) {
                found.push((home, it.list, it.of));
            }
        }
        if found.is_empty() {
            return None;
        }
        out.push_str("{ ");
        let count = found.len();
        for (home, list, of) in found {
            let list = self.object_of(list, false).place();
            let name = self.unique("items");
            let view = list.wrap(&format!("js::Viewed::view(&{})", list.place));
            let _ = write!(out, "let mut {name} = {view}; ");
            self.list_views.push(ListView {
                home,
                frame: self.frame,
                of,
                name,
                list,
            });
        }
        Some(count)
    }

    fn list_view(&self, home: &Home) -> Option<&ListView> {
        let mut views = self.list_views.iter();
        views.find(|it| it.home == *home && it.frame == self.frame)
    }

    /// The elements of a list, if they are at hand.
    fn viewed_list(&self, list: &Expression<'a>) -> Option<&ListView> {
        if self.list_views.is_empty() {
            return None;
        }
        self.list_view(&self.list_home(list)?)
    }

    /// Whether the elements of the list that an expression evaluates to are at hand.
    pub(super) fn is_viewed(&self, list: &Expression<'a>) -> bool {
        self.viewed_list(list).is_some()
    }

    /// How to use `list[index]`, if the elements of the list are at hand. `is_whole` says whether
    /// the code for the index is an `i64`.
    pub(super) fn element_view(
        &self,
        list: &Expression<'a>,
        index: &Expression<'a>,
        is_whole: bool,
    ) -> Option<ElementView> {
        let view = self.viewed_list(list)?;
        let key = self.temporary("key");
        let inside =
            self.index_of(index)
                .filter(|_| is_whole)
                .and_then(|Index { variable, offset }| {
                    let rounds = self.rounds.iter().rev().find(|it| {
                        it.frame == self.frame
                            && Some(it.variable) == variable
                            && it.lists.iter().any(|(home, _)| *home == view.home)
                    })?;
                    let Rounds {
                        limit, is_covered, ..
                    } = rounds;
                    Some(match offset {
                        0 => format!("{is_covered} && {key} < {limit}"),
                        _ => format!("{is_covered} && {key}.wrapping_sub({offset}) < {limit}"),
                    })
                });
        let mut again = String::new();
        for it in &self.list_views {
            if it.frame == self.frame && it.of == view.of {
                let look = format!("js::Viewed::view_again(&{})", it.list.place);
                let _ = write!(again, "{} = {}; ", it.name, it.list.wrap(&look));
            }
        }
        Some(ElementView {
            name: view.name.clone(),
            list: view.list.clone(),
            inside,
            again,
            index: key,
            item: self.temporary("item"),
        })
    }

    /// `list.length`, if the elements of the list are at hand: a `u32`.
    pub(super) fn viewed_length(&self, list: &Expression<'a>) -> Option<String> {
        let ListView { name, list, .. } = self.viewed_list(list)?;
        let length = list.wrap(&format!("js::Viewed::length_again(&{})?", list.place));
        Some(format!(
            "(match {name}.length() {{ Some(length) => length, None => {length} }})"
        ))
    }

    /// Declares variables that say whether lists have all elements that a loop uses, if its test
    /// starts with a comparison of what it counts with. Returns its test then.
    pub(super) fn cover_rounds(
        &mut self,
        test: &Expression<'a>,
        update: Option<&Expression<'a>>,
        body: &Statement<'a>,
        out: &mut String,
    ) -> Option<Covered> {
        if self.list_views.is_empty() {
            return None;
        }
        let mut first = test.get_inner_expression();
        while let Expression::LogicalExpression(it) = first
            && it.operator == LogicalOperator::And
        {
            first = it.left.get_inner_expression();
        }
        let (counted, limit, until) = compared(first)?;
        let Index { variable, offset } = self.index_of(counted)?;
        let variable = variable?;
        if !self
            .variable(variable)
            .is_some_and(|it| it.storage == Storage::Local && it.range.is_some())
        {
            return None;
        }
        let mut uses = Uses::default();
        let is_alone = self.calculates(test, &mut uses)
            && update.is_none_or(|it| self.calculates(it, &mut uses))
            && self.runs_alone(body, &mut uses);
        if !is_alone {
            return None;
        }
        let mut lists: Vec<(Home, i32)> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        let mut has_others = false;
        for it in &uses.lists {
            let view = it.home.as_ref().and_then(|home| self.list_view(home));
            let index = it.index.filter(|it| it.variable == Some(variable));
            let (Some(view), Some(Index { offset, .. })) = (view, index) else {
                has_others |= it.is_written;
                continue;
            };
            if let Some((_, most)) = lists.iter_mut().find(|(home, _)| *home == view.home) {
                *most = offset.max(*most);
            } else {
                lists.push((view.home.clone(), offset));
                names.push(view.name.clone());
            }
        }
        if lists.is_empty() {
            return None;
        }
        let is_length = self.stays_same(limit, &uses)?;
        let limit = self.expression(limit);
        let limit = match (limit.is_whole(), until) {
            (true, "below") => limit.to_whole(),
            (true, _) => format!("{}.saturating_add(1)", limit.to_whole()),
            _ => format!("js::limit_{until}({})", limit.to_number()),
        };
        let limit = match offset {
            0 => limit,
            _ => format!("{limit}.saturating_sub({offset})"),
        };
        let (name, is_covered) = (self.unique("limit"), self.unique("is_covered"));
        let covers = names.iter().zip(&lists);
        let covers: Vec<_> = covers
            .map(|(list, (_, offset))| format!("{list}.covers({name}, {offset})"))
            .collect();
        let _ = writeln!(
            out,
            "let {name}: i64 = {limit}; let {is_covered} = {};",
            covers.join(" && ")
        );
        let variable_name = self.name(Capture::Symbol(variable));
        self.rounds.push(Rounds {
            frame: self.frame,
            variable,
            limit: name.clone(),
            is_covered: is_covered.clone(),
            lists,
        });
        let own = self.condition(test);
        let is_below = format!("{variable_name} < {name}");
        let is_all = std::ptr::eq(first, test.get_inner_expression());
        // An assignment can make a list longer.
        let can_grow = is_length && uses.lists.iter().any(|it| it.is_written);
        let test = match (is_all, can_grow) {
            (true, false) => is_below,
            (true, true) if !has_others => {
                format!("(if {is_covered} {{ {is_below} }} else {{ {own} }})")
            }
            _ => own,
        };
        Some(Covered { test, is_covered })
    }

    /// A loop for lists that have all elements, and one for others.
    pub(super) fn covered_loop(&mut self, covered: Option<&Covered>, code: String) -> String {
        let Some(Covered { is_covered, .. }) = covered else {
            return code;
        };
        self.rounds.pop();
        // More copies of the loops in it would be too many.
        let loops = code.matches("while ").count() + code.matches("loop {").count();
        if loops > 1 {
            return code;
        }
        format!(
            "if {is_covered} {{ let {is_covered} = true; {code} }} else {{ let {is_covered} = false; {code} }}\n"
        )
    }

    /// Whether the limit of a loop is a list's length, which only an assignment to an element
    /// changes there. `None` if it could be something else in each round.
    fn stays_same(&self, limit: &Expression<'a>, uses: &Uses<'_, 'a>) -> Option<bool> {
        let is_number = self.type_of(limit) == Type::Number;
        match limit.get_inner_expression() {
            Expression::NumericLiteral(_) => Some(false),
            Expression::Identifier(id) => {
                let symbol = self.settled(id)?;
                (is_number && self.keeps_variable(symbol, uses)).then_some(false)
            }
            Expression::StaticMemberExpression(it)
                if it.property.name == "length" && !it.optional =>
            {
                self.viewed_list(&it.object).map(|_| true)
            }
            Expression::StaticMemberExpression(_) | Expression::PrivateFieldExpression(_) => {
                (is_number && self.keeps(&self.home(limit)?, uses)).then_some(false)
            }
            _ => None,
        }
    }

    /// Looks at what a loop does, and has the elements of the arrays that it uses at hand.
    pub(super) fn view_elements(&mut self, it: &Statement<'a>, out: &mut String) -> Opened {
        let mut opened = Opened::default();
        if !matches!(
            it,
            Statement::ForStatement(_)
                | Statement::WhileStatement(_)
                | Statement::DoWhileStatement(_)
        ) {
            return opened;
        }
        let mut uses = Uses::default();
        if self.runs_alone(it, &mut uses) {
            opened.lists = self.view_lists(&uses, out);
            opened.arrays = self.view_arrays(uses, out);
        }
        opened
    }
}

/// A loop whose lists were asked for all elements that it uses.
pub(super) struct Covered {
    pub(super) test: String,
    /// The variable that is `true` if they have them.
    is_covered: String,
}

/// How many arrays a loop has at hand, if any.
#[derive(Default)]
pub(super) struct Opened {
    pub(super) arrays: Option<usize>,
    pub(super) lists: Option<usize>,
}
