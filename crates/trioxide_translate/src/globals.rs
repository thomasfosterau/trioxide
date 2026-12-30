//! Calls of global functions, and of `test` of regular expressions, that Rust code makes directly.

use oxc_ast::{
    AstKind,
    ast::{
        Argument, CallExpression, Expression, IdentifierReference, NewExpression, RegExpFlags,
        RegExpLiteral,
    },
};
use oxc_semantic::Scoping;
use oxc_syntax::{node::NodeId, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_types::BuiltInClass;

use crate::{
    analysis::{Analysis, Assigned, Collector, Type},
    held_patterns,
    intrinsics::Changes,
    structs::replacing::replacement,
};

/// A global function that can't be another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobalFunction {
    Number,
    String,
    ParseFloat,
    ParseInt,
    IsNan,
    IsFinite,
    IsInteger,
    Boolean,
    /// `String.fromCharCode`.
    FromCharCode,
}

impl GlobalFunction {
    /// What it returns, whatever it is given.
    pub fn returns(self) -> Type {
        match self {
            Self::Number | Self::ParseFloat | Self::ParseInt => Type::Number,
            Self::String | Self::FromCharCode => Type::String,
            Self::IsNan | Self::IsFinite | Self::IsInteger | Self::Boolean => Type::Boolean,
        }
    }
}

/// A regular expression that `test` of a String doesn't change.
#[derive(Debug, Clone)]
pub struct Pattern {
    pub source: String,
    pub flags: String,
}

impl Pattern {
    fn of(it: &RegExpLiteral<'_>) -> Option<Self> {
        let is_stateless = !it.regex.flags.intersects(RegExpFlags::G | RegExpFlags::Y);
        is_stateless.then(|| Self::new(it))
    }

    /// One that `split` or `replace` uses, which doesn't change with `g` either.
    pub fn splitting(it: &RegExpLiteral<'_>) -> Option<Self> {
        let is_sticky = it.regex.flags.contains(RegExpFlags::Y);
        (!is_sticky).then(|| Self::new(it))
    }

    pub fn new(it: &RegExpLiteral<'_>) -> Self {
        Self {
            source: it.regex.pattern.text.to_string(),
            flags: it.regex.flags.to_string(),
        }
    }
}

/// What [`Analysis::pattern_test`] finds.
#[derive(Debug, Clone)]
pub enum Tested {
    /// One that has no state.
    Stateless(Pattern),
    /// The constant that holds one without an object.
    Held(SymbolId),
}

/// The constants that hold a regular expression, of which the module only calls `test`.
pub fn patterns(
    collector: &Collector<'_, '_>,
    is_constant: impl Fn(SymbolId) -> bool,
) -> FxHashMap<SymbolId, Pattern> {
    let mut patterns = FxHashMap::default();
    for (symbol, assigned) in &collector.assigned {
        if let [Assigned::Declarator(node)] = &assigned[..]
            && let AstKind::VariableDeclarator(it) = collector.nodes.kind(*node)
            && let Some(Expression::RegExpLiteral(literal)) = &it.init
            && !collector.scoping.symbol_is_mutated(*symbol)
            && is_constant(*symbol)
            && let Some(pattern) = Pattern::of(literal)
        {
            patterns.insert(*symbol, pattern);
        }
    }
    // What gets hold of the object could change it.
    let others: FxHashSet<SymbolId> = patterns
        .keys()
        .copied()
        .filter(|symbol| {
            let mut uses = collector.scoping.get_resolved_references(*symbol);
            !uses.all(|it| {
                let mut around = collector.nodes.ancestor_kinds(it.node_id());
                matches!(around.next(), Some(AstKind::StaticMemberExpression(member))
                    if member.property.name == "test" && !member.optional)
                    && matches!(around.next(), Some(AstKind::CallExpression(call))
                    if matches!(&call.callee, Expression::StaticMemberExpression(member)
                        if matches!(&member.object, Expression::Identifier(id)
                            if id.reference_id.get().is_some_and(|id| {
                                collector.scoping.get_reference(id).symbol_id() == Some(*symbol)
                            }))))
            })
        })
        .collect();
    patterns.retain(|symbol, _| !others.contains(symbol));
    patterns
}

/// The constants that a regular expression literal makes. A program could still give them properties
/// of their own.
pub fn regexps(collector: &Collector<'_, '_>) -> FxHashMap<SymbolId, Pattern> {
    let mut regexps = FxHashMap::default();
    for (symbol, assigned) in &collector.assigned {
        if let [Assigned::Declarator(node)] = &assigned[..]
            && let AstKind::VariableDeclarator(it) = collector.nodes.kind(*node)
            && let Some(Expression::RegExpLiteral(literal)) = &it.init
            && !collector.scoping.symbol_is_mutated(*symbol)
        {
            regexps.insert(*symbol, Pattern::new(literal));
        }
    }
    regexps
}

/// A built-in function that takes any values.
#[derive(Debug, Clone, Copy)]
pub struct BuiltIn {
    /// The runtime's function.
    pub rust: &'static str,
    pub returns: Type,
}

/// See [`Analysis::pattern_replace`].
#[derive(Debug)]
pub struct PatternReplace<'e, 'a> {
    pub object: &'e Expression<'a>,
    /// The type of the object.
    pub ty: Type,
    pub pattern: Pattern,
    pub replacement: &'e Expression<'a>,
}

/// Whether nothing in the module declares the variable.
pub fn is_unresolved(scoping: &Scoping, id: &IdentifierReference<'_>) -> bool {
    let reference = id.reference_id.get();
    reference.is_some_and(|it| scoping.get_reference(it).symbol_id().is_none())
}

/// The class of the language that this makes an instance of, unless something replaced the global
/// variable.
pub fn new_built_in(scoping: &Scoping, it: &NewExpression<'_>) -> Option<BuiltInClass> {
    let Expression::Identifier(id) = &it.callee else {
        return None;
    };
    let mut classes = BuiltInClass::ALL.into_iter();
    let class = classes.find(|class| id.name == class.name())?;
    is_unresolved(scoping, id).then_some(class)
}

/// The function that a call calls, if it is a global one, which gets one argument. Only
/// `parseInt` can have a second.
pub fn global_call(
    changes: &Changes,
    scoping: &Scoping,
    it: &CallExpression<'_>,
) -> Option<GlobalFunction> {
    if changes.globals || it.optional || !it.arguments.iter().all(|it| it.as_expression().is_some())
    {
        return None;
    }
    let function = match &it.callee {
        Expression::Identifier(id) if is_unresolved(scoping, id) => match id.name.as_str() {
            "Number" => GlobalFunction::Number,
            "String" => GlobalFunction::String,
            "Boolean" => GlobalFunction::Boolean,
            "parseFloat" => GlobalFunction::ParseFloat,
            "parseInt" => GlobalFunction::ParseInt,
            "isNaN" => GlobalFunction::IsNan,
            "isFinite" => GlobalFunction::IsFinite,
            _ => return None,
        },
        Expression::StaticMemberExpression(member) if !member.optional => {
            let Expression::Identifier(id) = &member.object else {
                return None;
            };
            if !is_unresolved(scoping, id) {
                return None;
            }
            if id.name == "String"
                && member.property.name == "fromCharCode"
                && !changes.string_functions
            {
                return (it.arguments.len() == 1).then_some(GlobalFunction::FromCharCode);
            }
            if id.name != "Number" {
                return None;
            }
            match member.property.name.as_str() {
                "parseFloat" => GlobalFunction::ParseFloat,
                "parseInt" => GlobalFunction::ParseInt,
                "isNaN" => GlobalFunction::IsNan,
                "isFinite" => GlobalFunction::IsFinite,
                "isInteger" => GlobalFunction::IsInteger,
                _ => return None,
            }
        }
        _ => return None,
    };
    let most = if function == GlobalFunction::ParseInt {
        2
    } else {
        1
    };
    (1..=most).contains(&it.arguments.len()).then_some(function)
}

/// What a call of a function of `Object` calls, with how many arguments, and what it returns.
pub fn object_function(name: &str) -> Option<(&'static str, usize, Type)> {
    Some(match name {
        "keys" => ("object_keys", 1, Type::Any),
        "values" => ("object_values", 1, Type::Any),
        "entries" => ("object_entries", 1, Type::Any),
        "getOwnPropertyNames" => ("object_own_names", 1, Type::Any),
        "getOwnPropertySymbols" => ("object_own_symbols", 1, Type::Any),
        "create" => ("object_create", 1, Type::Any),
        "getPrototypeOf" => ("object_prototype_of", 1, Type::Any),
        "hasOwn" => ("object_has_own", 2, Type::Boolean),
        "is" => ("object_is", 2, Type::Boolean),
        _ => return None,
    })
}

/// The same for calls of functions of `Object.prototype` as in
/// `Object.prototype.toString.call(value)`.
pub fn prototype_function(name: &str) -> Option<(&'static str, usize, Type)> {
    Some(match name {
        "toString" => ("object_to_string", 1, Type::String),
        "hasOwnProperty" => ("has_own_property", 2, Type::Boolean),
        _ => return None,
    })
}

/// Whether a call of `callee`, such as `Array.isArray`, with `count` arguments needs no object for
/// the function.
pub fn is_direct(callee: &str, count: usize) -> bool {
    let function = match callee.rsplit_once('.') {
        Some(("Object", name)) => object_function(name),
        Some(("Object.prototype", _)) => None,
        Some((function, "call")) => function
            .strip_prefix("Object.prototype.")
            .and_then(prototype_function),
        Some(("Array", "isArray")) => return count == 1,
        Some(("Number", name)) => {
            return count == 1
                && matches!(
                    name,
                    "parseFloat" | "parseInt" | "isNaN" | "isFinite" | "isInteger"
                );
        }
        _ => None,
    };
    function.is_some_and(|(_, expected, _)| expected == count)
}

impl Analysis {
    /// See [`global_call`].
    pub fn global_call(
        &self,
        scoping: &Scoping,
        it: &CallExpression<'_>,
    ) -> Option<GlobalFunction> {
        global_call(&self.changes, scoping, it)
    }

    /// What a call of a function of `Object` or `Array` calls, for arguments of any type.
    pub fn built_in(&self, scoping: &Scoping, it: &CallExpression<'_>) -> Option<BuiltIn> {
        // Lists and dictionaries have functions of their own.
        let has_struct = |it: NodeId| self.structs.types.contains_key(&it);
        if self.changes.globals || it.optional || has_struct(it.node_id.get()) {
            return None;
        }
        let arguments = it.arguments.iter().map(|it| it.as_expression());
        let arguments: Vec<&Expression<'_>> = arguments.collect::<Option<_>>()?;
        if arguments.iter().any(|it| has_struct(it.node_id())) {
            return None;
        }
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        if member.optional {
            return None;
        }
        let name = member.property.name.as_str();
        let is_named = |it: &Expression<'_>, name: &str| {
            matches!(it, Expression::Identifier(id)
                if id.name == name && is_unresolved(scoping, id))
        };
        let (rust, count, returns) = match &member.object {
            // `Object.prototype.toString.call(value)`.
            Expression::StaticMemberExpression(function)
                if name == "call"
                    && !function.optional
                    && self.is_object_prototype(scoping, &function.object) =>
            {
                prototype_function(&function.property.name)?
            }
            object if is_named(object, "Array") && name == "isArray" => {
                ("is_array", 1, Type::Boolean)
            }
            object if is_named(object, "Object") => object_function(name)?,
            _ => return None,
        };
        (arguments.len() == count).then_some(BuiltIn { rust, returns })
    }

    /// Whether this is a call of `Object.is`, which nothing changes.
    pub fn is_same_value(&self, scoping: &Scoping, it: &CallExpression<'_>) -> bool {
        !self.changes.globals
            && !it.optional
            && matches!(&it.callee, Expression::StaticMemberExpression(member)
                if member.property.name == "is"
                    && !member.optional
                    && matches!(&member.object, Expression::Identifier(id)
                        if id.name == "Object" && is_unresolved(scoping, id)))
    }

    /// Whether this is `Object.prototype`, which nothing changes.
    pub fn is_object_prototype(&self, scoping: &Scoping, it: &Expression<'_>) -> bool {
        !self.changes.globals
            && matches!(it, Expression::StaticMemberExpression(member)
                if member.property.name == "prototype"
                    && !member.optional
                    && matches!(&member.object, Expression::Identifier(id)
                        if id.name == "Object" && is_unresolved(scoping, id)))
    }

    /// The Number whose `toString` a call calls, and the radix that is given.
    pub fn to_radix<'e, 'a>(
        &self,
        scoping: &Scoping,
        it: &'e CallExpression<'a>,
    ) -> Option<(&'e Expression<'a>, u32)> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let radix = match &it.arguments[..] {
            [] => Some(10),
            [Argument::NumericLiteral(radix)] => {
                (2_u32..=36).find(|it| f64::from(*it).to_bits() == radix.value.to_bits())
            }
            _ => None,
        };
        let is_plain = !self.changes.globals
            && !it.optional
            && !member.optional
            && member.property.name == "toString"
            && self.type_of(scoping, &member.object) == Type::Number;
        Some((&member.object, radix.filter(|_| is_plain)?))
    }

    /// The Number whose `toFixed` a call calls, and how many digits that is given.
    pub fn to_fixed<'e, 'a>(
        &self,
        scoping: &Scoping,
        it: &'e CallExpression<'a>,
    ) -> Option<(&'e Expression<'a>, &'e Expression<'a>)> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        if self.changes.globals
            || it.optional
            || member.optional
            || member.property.name != "toFixed"
            || it.arguments.len() != 1
        {
            return None;
        }
        let digits = it.arguments.first()?.as_expression()?;
        let is_number = |it| self.type_of(scoping, it) == Type::Number;
        (is_number(&member.object) && is_number(digits)).then_some((&member.object, digits))
    }

    /// The regular expression whose `test` a call calls, and what that is given.
    pub fn pattern_test<'e, 'a>(
        &self,
        scoping: &Scoping,
        it: &'e CallExpression<'a>,
    ) -> Option<(Tested, &'e Expression<'a>)> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        if self.changes.patterns
            || it.optional
            || member.optional
            || member.property.name != "test"
            || it.arguments.len() != 1
        {
            return None;
        }
        let pattern = match &member.object {
            Expression::RegExpLiteral(it) => Tested::Stateless(Pattern::of(it)?),
            Expression::Identifier(id) => {
                let symbol = scoping.get_reference(id.reference_id.get()?).symbol_id()?;
                match self.patterns.get(&symbol) {
                    Some(pattern) => Tested::Stateless(pattern.clone()),
                    None => Tested::Held(self.held_pattern(scoping, &member.object)?),
                }
            }
            _ => return None,
        };
        Some((pattern, it.arguments.first()?.as_expression()?))
    }

    /// The constant that an expression reads, if that holds a regular expression without an object.
    pub fn held_pattern(&self, scoping: &Scoping, it: &Expression<'_>) -> Option<SymbolId> {
        if self.held_patterns.is_empty() {
            return None;
        }
        let Expression::Identifier(id) = it.without_parentheses() else {
            return None;
        };
        let symbol = scoping.get_reference(id.reference_id.get()?).symbol_id()?;
        self.held_patterns.contains_key(&symbol).then_some(symbol)
    }

    /// The constant with a regular expression whose `exec` a call calls, and what that is given.
    pub fn held_exec<'e, 'a>(
        &self,
        scoping: &Scoping,
        it: &'e CallExpression<'a>,
    ) -> Option<(SymbolId, &'e Expression<'a>)> {
        let (object, name, text) = held_patterns::method(it)?;
        let symbol = self.held_pattern(scoping, object)?;
        (name == "exec").then_some((symbol, text))
    }

    /// `text.replace(/pattern/, replacement)` whose function is a closure.
    pub fn replacing<'e, 'a>(
        &self,
        it: &'e CallExpression<'a>,
    ) -> Option<(&'e Expression<'a>, &'e RegExpLiteral<'a>)> {
        let (callback, pattern) = replacement(it)?;
        let direct = self.direct.get(&callback.function.node_id())?;
        direct.is_callback().then_some((callback.function, pattern))
    }

    /// `object.replace(/pattern/, replacement)`, which needs no object for the pattern if `object`
    /// is a String.
    pub fn pattern_replace<'e, 'a>(
        &self,
        scoping: &Scoping,
        it: &'e CallExpression<'a>,
    ) -> Option<PatternReplace<'e, 'a>> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let [pattern, replacement] = &it.arguments[..] else {
            return None;
        };
        let Expression::RegExpLiteral(pattern) = pattern.as_expression()? else {
            return None;
        };
        let is_every = member.property.name == "replaceAll";
        let is_plain = !self.changes.patterns
            && !self.changes.strings
            && !it.optional
            && !member.optional
            && !matches!(member.object, Expression::Super(_))
            && (is_every || member.property.name == "replace")
            && (!is_every || pattern.regex.flags.contains(RegExpFlags::G))
            && !self.calls_directly(it.node_id.get());
        let ty = self.type_of(scoping, &member.object);
        if !is_plain || matches!(ty, Type::Instance(_)) {
            return None;
        }
        Some(PatternReplace {
            object: &member.object,
            ty,
            pattern: Pattern::splitting(pattern)?,
            replacement: replacement.as_expression()?,
        })
    }
}
