//! Template blocks.

use std::{cell::RefCell, rc::Rc};

use crate::{
    Data, Key, List, Slot, Target,
    dom::Range,
    state::{Scope, effect, on_end},
    throw,
};

/// What a block shows now.
struct Content {
    scope: Rc<Scope>,
    range: Range,
}

impl Content {
    fn new(at: Target, build: impl FnOnce(Target)) -> Self {
        let mut range = None;
        let scope = Scope::enter(|| {
            let new = Range::new(at);
            range = Some(new);
            build(new.end(at));
        });
        Self {
            scope,
            range: range.expect("the scope ran"),
        }
    }

    fn remove(self) {
        // While the host still knows the nodes.
        self.range.remove();
        self.scope.end();
    }
}

/// Shows what `build` makes for `key`, and makes it anew when the key changes.
pub fn switch<K: PartialEq + Clone + 'static>(
    at: Target,
    key: impl Fn() -> K + 'static,
    build: impl Fn(Target, K) + 'static,
) {
    let at = Range::new(at).end(at);
    let shown: Rc<RefCell<Option<(K, Content)>>> = Rc::default();
    let ended = shown.clone();
    effect(move || {
        let new = key();
        let old = shown.borrow_mut().take();
        let content = match old {
            Some((old, content)) if old == new => content,
            old => {
                if let Some((_, content)) = old {
                    content.remove();
                }
                Content::new(at, |at| build(at, new.clone()))
            }
        };
        *shown.borrow_mut() = Some((new, content));
    });
    on_end(move || {
        if let Some((_, content)) = ended.take() {
            content.scope.end();
        }
    });
}

/// `{#if}`.
pub fn if_block(
    at: Target,
    test: impl Fn() -> bool + 'static,
    consequent: impl Fn(Target) + 'static,
    alternate: impl Fn(Target) + 'static,
) {
    switch(at, test, move |at, shown| {
        if shown {
            consequent(at);
        } else {
            alternate(at);
        }
    });
}

/// An element of an `{#each}` block.
struct Row<T> {
    key: Key,
    item: Slot<T>,
    index: Slot<f64>,
    content: Content,
}

/// `{#each items as item (key)}`.
pub fn keyed_each<T: Data>(
    at: Target,
    items: impl Fn() -> List<T> + 'static,
    key: impl Fn(T, f64) -> Key + 'static,
    build: impl Fn(Target, Slot<T>, Slot<f64>) + 'static,
    fallback: impl Fn(Target) + 'static,
) {
    let at = Range::new(at).end(at);
    let rows: Rc<RefCell<Vec<Row<T>>>> = Rc::default();
    let empty: Rc<RefCell<Option<Content>>> = Rc::default();
    let (ended_rows, ended_empty) = (rows.clone(), empty.clone());
    effect(move || {
        let items = items().to_vec();
        if !items.is_empty()
            && let Some(content) = empty.take()
        {
            content.remove();
        }
        let mut old: std::collections::BTreeMap<Key, Row<T>> = rows
            .take()
            .into_iter()
            .map(|row| (row.key.clone(), row))
            .collect();
        let mut new = Vec::with_capacity(items.len());
        let mut keys = std::collections::BTreeSet::new();
        for (index, item) in items.into_iter().enumerate() {
            #[expect(clippy::cast_precision_loss, reason = "arrays are shorter than 2^53")]
            let index = index as f64;
            let key = key(item.clone(), index);
            if !keys.insert(key.clone()) {
                throw("Error: each_key_duplicate: a keyed each block has duplicate keys");
            }
            new.push((old.remove(&key), key, item, index));
        }
        for row in old.into_values() {
            row.content.remove();
        }
        // From the end, so that what a row goes before is in place.
        let mut next = at;
        let mut placed = Vec::with_capacity(new.len());
        for (row, key, item, index) in new.into_iter().rev() {
            let row = if let Some(row) = row {
                row.item.set(item);
                row.index.set(index);
                row.content.range.move_to(next);
                row
            } else {
                let item = Slot::tracked(item);
                let index = Slot::tracked(index);
                let content = Content::new(next, |at| build(at, item.clone(), index.clone()));
                Row {
                    key,
                    item,
                    index,
                    content,
                }
            };
            next = row.content.range.before(at);
            placed.push(row);
        }
        placed.reverse();
        if placed.is_empty() && empty.borrow().is_none() {
            *empty.borrow_mut() = Some(Content::new(at, &fallback));
        }
        *rows.borrow_mut() = placed;
    });
    on_end(move || {
        for row in ended_rows.take() {
            row.content.scope.end();
        }
        if let Some(content) = ended_empty.take() {
            content.scope.end();
        }
    });
}

/// `{#each items as item}`: elements are told apart by position.
pub fn each<T: Data>(
    at: Target,
    items: impl Fn() -> List<T> + 'static,
    build: impl Fn(Target, Slot<T>, Slot<f64>) + 'static,
    fallback: impl Fn(Target) + 'static,
) {
    keyed_each(at, items, |_, index| Key::from(index), build, fallback);
}
