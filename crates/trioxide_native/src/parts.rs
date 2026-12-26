//! Splitting a large program into several crates.
//!
//! rustc keeps all of a crate in memory and compiles it on one thread. A crate for every few
//! megabytes of source keeps both within what a machine has. The modules' code stays the same:
//! each crate's root names the modules that its code refers to, wherever they are.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::Write as _,
};

/// Programs with less source, in bytes, are one crate.
const LARGE: usize = 8 << 20;
/// How much source a crate gets, unless a single module or cycle of modules has more.
const PART: usize = 3 << 20;

/// The start of an item in the root that modules use.
const SHARED: &str = "static TAGS:";
const SHARED_NAME: &str = "TAGS";

/// A library crate with some of a program's modules.
#[derive(Debug, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    /// The crates it depends on.
    pub dependencies: Vec<String>,
    pub root: String,
    /// Indices of its modules in the program.
    pub modules: Vec<usize>,
}

/// The crates for a program with this `main.rs` and `modules`, and what `main.rs` is then. `None`
/// if one crate is enough.
pub fn split(main: &str, modules: &[(String, String)]) -> Option<(Vec<Part>, String)> {
    let size: usize = modules.iter().map(|(_, source)| source.len()).sum();
    (size > LARGE).then(|| split_by(main, modules, PART))
}

fn split_by(main: &str, modules: &[(String, String)], limit: usize) -> (Vec<Part>, String) {
    let shared = shared(main);
    let mut nodes: Vec<(&str, &str)> = modules
        .iter()
        .map(|(path, source)| (path.trim_end_matches(".rs"), source.as_str()))
        .collect();
    if let Some(shared) = shared {
        nodes.push((SHARED_NAME, shared));
    }
    let indices: HashMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(index, (name, _))| (*name, index))
        .collect();
    let references: Vec<BTreeSet<usize>> = nodes
        .iter()
        .map(|(_, source)| {
            root_names(source)
                .filter_map(|name| indices.get(name).copied())
                .collect()
        })
        .collect();

    // Each cycle comes after what it refers to, so crates only depend on earlier ones.
    let mut groups: Vec<(usize, Vec<usize>)> = Vec::new();
    for cycle in cycles(&references) {
        let size: usize = cycle.iter().map(|index| nodes[*index].1.len()).sum();
        match groups.last_mut() {
            Some((total, group)) if *total + size <= limit => {
                *total += size;
                group.extend(cycle);
            }
            _ => groups.push((size, cycle)),
        }
    }

    let name = |part: usize| format!("app_{part}");
    let mut part_of = vec![0; nodes.len()];
    for (part, (_, group)) in groups.iter().enumerate() {
        for index in group {
            part_of[*index] = part;
        }
    }
    let mut parts = Vec::new();
    for (part, (_, group)) in groups.iter().enumerate() {
        let mut root = "//! Compiled from TypeScript by trioxide. Do not edit.\n#![allow(warnings, clippy::all)]\nuse trioxide_ecma as js;\n\n".to_owned();
        let mut others: BTreeMap<usize, BTreeSet<&str>> = BTreeMap::new();
        for index in group {
            for other in &references[*index] {
                if part_of[*other] != part {
                    let names = others.entry(part_of[*other]).or_default();
                    names.insert(nodes[*other].0);
                }
            }
        }
        for (other, names) in &others {
            let names: Vec<&str> = names.iter().copied().collect();
            let _ = writeln!(root, "use {}::{{{}}};", name(*other), names.join(", "));
        }
        for index in group {
            let _ = if *index < modules.len() {
                writeln!(root, "pub mod {};", nodes[*index].0)
            } else {
                write!(root, "pub {}", nodes[*index].1)
            };
        }
        parts.push(Part {
            name: name(part),
            dependencies: others.keys().map(|other| name(*other)).collect(),
            root,
            modules: group
                .iter()
                .copied()
                .filter(|index| *index < modules.len())
                .collect(),
        });
    }

    let mut root = String::new();
    let rest = shared.map_or_else(|| main.to_owned(), |item| main.replacen(item, "", 1));
    for line in rest.lines() {
        let module = line
            .strip_prefix("mod ")
            .and_then(|rest| indices.get(rest.strip_suffix(';')?));
        let _ = match module {
            Some(index) => writeln!(root, "use {}::{};", name(part_of[*index]), nodes[*index].0),
            None => writeln!(root, "{line}"),
        };
        if line == "use trioxide_ecma as js;" && shared.is_some() {
            let part = name(part_of[modules.len()]);
            let _ = writeln!(root, "use {part}::{SHARED_NAME};");
        }
    }
    (parts, root)
}

/// The item of `main.rs` that modules use, which can have several lines.
fn shared(main: &str) -> Option<&str> {
    let start = main.find(&format!("\n{SHARED}"))? + 1;
    let mut end = start;
    for line in main[start..].split_inclusive('\n') {
        end += line.len();
        // Texts are escaped, and a comma follows each.
        if line.trim_end().ends_with("];") {
            return Some(&main[start..end]);
        }
    }
    None
}

/// The names in the crate's root that code refers to. Text in it that looks like such a
/// reference only adds a name. In macros, there can be space around `::`.
fn root_names(source: &str) -> impl Iterator<Item = &str> {
    source.split("crate").skip(1).filter_map(|rest| {
        let name = rest.trim_start().strip_prefix("::")?.trim_start();
        let end = name.find(|it: char| !it.is_ascii_alphanumeric() && it != '_');
        Some(&name[..end.unwrap_or(name.len())])
    })
}

/// The strongly connected components of a graph, each after those it refers to (Tarjan's algorithm).
fn cycles(references: &[BTreeSet<usize>]) -> Vec<Vec<usize>> {
    const NEW: usize = usize::MAX;
    let mut found = Vec::new();
    let mut order = vec![NEW; references.len()];
    let mut lowest = vec![0; references.len()];
    let mut is_open = vec![false; references.len()];
    let mut open = Vec::new();
    let mut count = 0;
    for start in 0..references.len() {
        if order[start] != NEW {
            continue;
        }
        let mut path = vec![(start, references[start].iter())];
        order[start] = count;
        lowest[start] = count;
        count += 1;
        open.push(start);
        is_open[start] = true;
        while let Some((node, rest)) = path.last_mut() {
            let node = *node;
            if let Some(&next) = rest.next() {
                if order[next] == NEW {
                    order[next] = count;
                    lowest[next] = count;
                    count += 1;
                    open.push(next);
                    is_open[next] = true;
                    path.push((next, references[next].iter()));
                } else if is_open[next] {
                    lowest[node] = lowest[node].min(order[next]);
                }
                continue;
            }
            path.pop();
            if let Some((parent, _)) = path.last() {
                lowest[*parent] = lowest[*parent].min(lowest[node]);
            }
            if lowest[node] == order[node] {
                let start = open.iter().rposition(|it| *it == node).unwrap_or(0);
                let cycle = open.split_off(start);
                for member in &cycle {
                    is_open[*member] = false;
                }
                found.push(cycle);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crates_only_refer_to_earlier_ones_and_keep_cycles_together() {
        let module = |name: &str, source: &str| (format!("{name}.rs"), source.to_owned());
        let modules = [
            module("entry", "crate::left::A; crate\n    ::base::B;"),
            module("left", "crate::right::A; &crate::TAGS"),
            module("right", "crate::left::A; crate::unknown::A"),
            module("base", ""),
        ];
        let main = "#![allow(warnings)]\nuse trioxide_ecma as js;\n\nmod entry;\nmod left;\nmod right;\nmod base;\nstatic TAGS: [u8; 1] = [\n    0,\n];\nfn main() { entry::evaluate(&TAGS); }\n";
        let (parts, main) = split_by(main, &modules, 1);
        let start = "//! Compiled from TypeScript by trioxide. Do not edit.\n#![allow(warnings, clippy::all)]\nuse trioxide_ecma as js;\n\n";
        let roots: Vec<_> = parts
            .iter()
            .map(|part| (part.root.strip_prefix(start).unwrap(), &*part.modules))
            .collect();
        assert_eq!(
            roots,
            [
                ("pub static TAGS: [u8; 1] = [\n    0,\n];\n", &[][..]),
                (
                    "use app_0::{TAGS};\npub mod left;\npub mod right;\n",
                    &[1, 2]
                ),
                ("pub mod base;\n", &[3]),
                (
                    "use app_1::{left};\nuse app_2::{base};\npub mod entry;\n",
                    &[0]
                ),
            ]
        );
        assert_eq!(parts[3].dependencies, ["app_1", "app_2"]);
        assert_eq!(
            main,
            "#![allow(warnings)]\nuse trioxide_ecma as js;\nuse app_0::TAGS;\n\nuse app_3::entry;\nuse app_1::left;\nuse app_1::right;\nuse app_2::base;\nfn main() { entry::evaluate(&TAGS); }\n"
        );
    }
}
