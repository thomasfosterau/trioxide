//! Whether a program can change what arrays and other objects inherit.
//!
//! It can if it gets hold of a prototype and does more with it than to compare it or to ask for
//! its properties. A constant that holds one counts as the prototype itself.

use oxc_ast::AstKind;
use oxc_ast::ast::{
    BinaryExpression, BindingPattern, CallExpression, ClassHeritage, ComputedMemberExpression,
    Declaration, ExportDeclaration, Expression, IdentifierReference, ImportSpecifier,
    NewExpression, Program, PropertyKey, SimpleAssignmentTarget, StaticMemberExpression,
    StringLiteral, SwitchCase, UnaryExpression, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{AstNodes, Scoping};
use oxc_syntax::{
    operator::{BinaryOperator, UnaryOperator},
    symbol::SymbolId,
};
use rustc_hash::FxHashSet;

use crate::{environment::is_given_global, named_callbacks, reads::Reads};

/// Which prototypes a program can change.
#[derive(Debug, Clone, Copy, Default)]
pub struct Changes {
    /// Whether a module can get hold of `Array.prototype` or `Object.prototype`, other than to
    /// read a property of theirs. Without them nothing can change how elements are read or
    /// iterated, or what `push` does.
    pub arrays: bool,
    /// The same of `String.prototype`, which says what iterating over a String gives.
    pub strings: bool,
    /// The same of `Map.prototype` and `Set.prototype`.
    pub collections: bool,
    /// Whether a module can change what the objects of generators inherit.
    pub generators: bool,
    /// Whether a module can change `JSON`.
    pub json: bool,
    /// The same of `console`.
    pub console: bool,
    /// Whether a module can change a global function or its properties.
    pub globals: bool,
    /// Whether a module can change the functions of `String`.
    pub string_functions: bool,
    /// Whether a module can change the functions of `BigInt`.
    pub bigints: bool,
    /// The same of `RegExp.prototype` as of the prototypes above.
    pub patterns: bool,
    /// Whether a module can read `RegExp.$1` and the like.
    pub last_match: bool,
    /// Whether a module does more with `Error` and those that extend it than to make errors, to
    /// test for them and to extend the classes.
    pub errors: bool,
    /// Whether a module makes objects with the prototype of another, as in
    /// `Object.create(Object.getPrototypeOf(it))`. They have the methods of its class but aren't
    /// instances that a constructor made.
    pub clones: bool,
    /// Whether a module does more with `Promise` than to make promises, to test for them and to call
    /// its functions, or can change what they inherit, or hear of each promise.
    pub promises: bool,
    /// Whether a module uses the constructor of an object or a global such as `Array` as a key, as
    /// in `parts.set(part.constructor, part)`, so that others may get it from there.
    keyed: bool,
    /// Whether a module would change a built-in class that it got that way: it does something
    /// with the `prototype` of a value, or assigns a property that has the name of a built-in
    /// function, unless that is of a class or an object of its own.
    patches_classes: bool,
}

/// The function of `node:async_hooks` with which a program hears of each promise that is made.
const HEARS_PROMISES: &str = "createHook";

/// The language's classes of errors that a class can extend and still be a struct.
pub fn native_error(name: &str) -> Option<&'static str> {
    Some(match name {
        "Error" => "Error",
        "TypeError" => "TypeError",
        "RangeError" => "RangeError",
        "SyntaxError" => "SyntaxError",
        "ReferenceError" => "ReferenceError",
        _ => return None,
    })
}

impl Changes {
    /// What a module can change.
    pub fn of(program: &Program<'_>, scoping: &Scoping, nodes: &AstNodes<'_>) -> Self {
        let mut finder = Finder {
            reads: Reads {
                nodes,
                scoping,
                can_read_members: true,
                can_read_name: true,
                can_be_key: false,
            },
            scoping,
            found: false,
            string: false,
            prototype: false,
            string_prototype: false,
            collection: false,
            collection_prototype: false,
            json: false,
            console: false,
            globals: false,
            is_converter: false,
            string_function: false,
            bigints: false,
            pattern: false,
            pattern_property: false,
            errors: false,
            clones: false,
            promises: false,
            keyed: false,
            patches: false,
            holders: FxHashSet::default(),
            prototypes: FxHashSet::default(),
            inherited: FxHashSet::default(),
            escaped: FxHashSet::default(),
            keys: FxHashSet::default(),
        };
        finder.visit_program(program);
        // Nothing can change the prototype through an object that inherits from it.
        let clones = finder.clones || !finder.prototypes.is_disjoint(&finder.inherited);
        let others = finder.inherited.difference(&finder.prototypes);
        finder.escaped.extend(others.copied());
        finder.found |= !finder.holders.is_disjoint(&finder.escaped);
        let has_string = finder.string || finder.is_converter;
        let strings = finder.string_prototype || has_string && finder.prototype;
        finder.globals |= finder.is_converter && finder.prototype;
        let collections = finder.collection_prototype || finder.collection && finder.prototype;
        Self {
            arrays: finder.found,
            strings: finder.found || strings,
            collections: finder.found || collections,
            generators: finder.found || finder.prototype,
            json: finder.found || finder.json,
            console: finder.found || finder.console,
            globals: finder.found || finder.globals,
            string_functions: finder.found
                || finder.globals
                || finder.string
                || finder.string_function,
            bigints: finder.found || finder.globals || finder.bigints,
            patterns: finder.found || finder.pattern,
            last_match: finder.found || finder.pattern || finder.pattern_property,
            errors: finder.found || finder.errors,
            clones: finder.found || clones,
            promises: finder.found || finder.promises,
            keyed: finder.keyed,
            patches_classes: finder.patches,
        }
    }

    /// What either of two modules can change.
    #[must_use]
    pub fn join(self, other: Self) -> Self {
        Self {
            arrays: self.arrays || other.arrays,
            strings: self.strings || other.strings,
            collections: self.collections || other.collections,
            generators: self.generators || other.generators,
            json: self.json || other.json,
            console: self.console || other.console,
            globals: self.globals || other.globals,
            string_functions: self.string_functions || other.string_functions,
            bigints: self.bigints || other.bigints,
            patterns: self.patterns || other.patterns,
            last_match: self.last_match || other.last_match,
            errors: self.errors || other.errors,
            clones: self.clones || other.clones,
            promises: self.promises || other.promises,
            keyed: self.keyed || other.keyed,
            patches_classes: self.patches_classes || other.patches_classes,
        }
    }

    /// The same once all modules are joined, as one may change what another uses as a key.
    #[must_use]
    pub fn settle(self) -> Self {
        if !self.keyed || !self.patches_classes {
            return self;
        }
        Self {
            arrays: true,
            strings: true,
            collections: true,
            generators: true,
            json: true,
            console: true,
            globals: true,
            string_functions: true,
            bigints: true,
            patterns: true,
            last_match: true,
            errors: true,
            clones: true,
            promises: true,
            ..self
        }
    }
}

struct Finder<'s, 'n> {
    reads: Reads<'s, 'n>,
    scoping: &'s Scoping,
    /// Whether it gets hold of `Array.prototype` or `Object.prototype`.
    found: bool,
    /// Whether it uses `String` as a value.
    string: bool,
    /// Whether it reads the `prototype` of something else than a global.
    prototype: bool,
    /// Whether it gets hold of `String.prototype` by that name.
    string_prototype: bool,
    /// The same for `Map` and `Set`.
    collection: bool,
    collection_prototype: bool,
    /// Whether it does something else with `JSON` than to read its properties.
    json: bool,
    /// Whether it does something else with `console` than to read its properties.
    console: bool,
    /// Whether it assigns a global, or does more with `Number` than to call it or its functions.
    globals: bool,
    /// Whether it gives a method such as `map` `Number` or `String`, which that then calls.
    is_converter: bool,
    /// Whether it assigns a property of `String`.
    string_function: bool,
    /// Whether it does more with `BigInt` than to call it or its functions.
    bigints: bool,
    /// Whether it does more with `RegExp` than to make one, to test for one, or to read its
    /// properties.
    pattern: bool,
    /// Whether it reads its properties.
    pattern_property: bool,
    /// Whether it uses one of the classes of errors as a value, or their properties other than to
    /// call `Error.captureStackTrace` or to look whether there is such a function.
    errors: bool,
    /// Whether it gives `Object.create` the prototype of an object right away.
    clones: bool,
    /// Whether it uses `Promise` as a value, its `prototype` other than to read it, or assigns its
    /// properties.
    promises: bool,
    /// Whether it uses the constructor of an object or a global such as `Array` as a key.
    keyed: bool,
    /// Whether it does what [`Changes::patches_classes`] says.
    patches: bool,
    /// Constants that hold a prototype or a property of `globalThis`.
    holders: FxHashSet<SymbolId>,
    /// Those of them that hold the prototype of an object.
    prototypes: FxHashSet<SymbolId>,
    /// Variables that are the first argument of `Object.create`.
    inherited: FxHashSet<SymbolId>,
    /// Variables that are used for more than [`Finder::visit_read`] allows.
    escaped: FxHashSet<SymbolId>,
    /// Constants that hold a Symbol, which is no name of a global.
    keys: FxHashSet<SymbolId>,
}

impl<'a> Finder<'_, '_> {
    /// Goes through an expression whose value is only compared, or asked for its properties.
    fn visit_read(&mut self, it: &Expression<'a>) {
        match it.without_parentheses() {
            Expression::Identifier(_) | Expression::StringLiteral(_) => {}
            Expression::StaticMemberExpression(member)
                if member.property.name == "prototype" && self.global(&member.object).is_some() => {
            }
            Expression::StaticMemberExpression(member) if member.property.name == "constructor" => {
                self.visit_expression(&member.object);
            }
            it if self.holds(it) => self.visit_parts(it),
            it => self.visit_expression(it),
        }
    }

    /// Whether this is what a constant can hold: the prototype of an object, or a property of
    /// `globalThis`.
    fn holds(&self, it: &Expression<'a>) -> bool {
        match it {
            Expression::CallExpression(call) => self
                .reader(call)
                .is_some_and(|name| name == "getPrototypeOf"),
            Expression::ComputedMemberExpression(member) => {
                self.is_global_object(&member.object) && !member.expression.is_string_literal()
            }
            _ => false,
        }
    }

    /// Goes through what is in an expression that [`Self::holds`].
    fn visit_parts(&mut self, it: &Expression<'a>) {
        match it {
            Expression::CallExpression(call) => self.visit_read_arguments(call),
            Expression::ComputedMemberExpression(member) => {
                self.visit_expression(&member.expression);
            }
            _ => {}
        }
    }

    fn visit_read_arguments(&mut self, it: &CallExpression<'a>) {
        for argument in &it.arguments {
            match argument.as_expression() {
                Some(argument) => self.visit_read(argument),
                None => self.visit_argument(argument),
            }
        }
    }

    /// The name of the function that this calls, if it only looks at its arguments.
    fn reader<'e>(&self, it: &'e CallExpression<'a>) -> Option<&'e str> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let name = member.property.name.as_str();
        let object = self.global(&member.object)?;
        let is_reader = matches!(object, "Object" | "Reflect")
            && matches!(
                name,
                "getPrototypeOf"
                    | "getOwnPropertyNames"
                    | "getOwnPropertySymbols"
                    | "ownKeys"
                    | "keys"
                    | "has"
                    | "hasOwn"
                    | "is"
            );
        is_reader.then_some(name)
    }

    /// What `Object.create` gets as the prototype, if that is a variable or the prototype of an
    /// object.
    fn parent_given<'e>(&self, it: &'e CallExpression<'a>) -> Option<&'e Expression<'a>> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let is_create =
            member.property.name == "create" && self.global(&member.object) == Some("Object");
        let parent = it
            .arguments
            .first()
            .filter(|_| is_create)?
            .as_expression()?;
        let parent = parent.without_parentheses();
        let is_prototype = matches!(parent, Expression::CallExpression(_)) && self.holds(parent);
        let is_variable = matches!(parent, Expression::Identifier(id) if !self.is_unresolved(id));
        (is_prototype || is_variable).then_some(parent)
    }

    fn is_global_object(&self, it: &Expression<'a>) -> bool {
        matches!(self.global(it), Some("globalThis" | "global"))
    }

    /// Whether this property of `object` is a global that only the program defines, as in
    /// `globalThis.__CACHE__ = …`. No built-in function depends on one.
    fn is_own_global(&self, object: &Expression<'a>, name: &str) -> bool {
        self.is_global_object(object) && !is_way(name) && !is_given_global(name)
    }

    fn symbol(&self, id: &IdentifierReference<'a>) -> Option<SymbolId> {
        self.scoping
            .get_reference(id.reference_id.get()?)
            .symbol_id()
    }

    /// Whether this calls `Symbol` or `Symbol.for`.
    fn is_symbol(&self, it: &Expression<'a>) -> bool {
        let Expression::CallExpression(call) = it else {
            return false;
        };
        let callee = match &call.callee {
            Expression::StaticMemberExpression(it) if it.property.name == "for" => &it.object,
            callee => callee,
        };
        matches!(callee, Expression::Identifier(id)
            if id.name == "Symbol" && self.is_unresolved(id))
    }

    /// Whether this is `globalThis[key]` with a constant that holds a Symbol.
    fn is_keyed(&self, it: &ComputedMemberExpression<'a>) -> bool {
        self.is_global_object(&it.object)
            && matches!(&it.expression, Expression::Identifier(id)
                if self.symbol(id).is_some_and(|symbol| self.keys.contains(&symbol)))
    }
}

impl Finder<'_, '_> {
    /// `Array`, `Object` or one that leads to them, if this is a global.
    fn global<'e>(&self, expression: &'e Expression<'_>) -> Option<&'e str> {
        let Expression::Identifier(id) = expression else {
            return None;
        };
        let reference = self.scoping.get_reference(id.reference_id.get()?);
        (reference.symbol_id().is_none() && is_global(&id.name)).then_some(id.name.as_str())
    }

    /// Whether this can only be something that the program made, so no built-in class.
    fn is_own(&self, it: &Expression<'_>) -> bool {
        let id = match it {
            Expression::ThisExpression(_) | Expression::Super(_) | Expression::NewTarget(_) => {
                return true;
            }
            Expression::Identifier(id) => id,
            _ => return false,
        };
        let reference = id
            .reference_id
            .get()
            .map(|it| self.scoping.get_reference(it));
        let symbol = reference.and_then(oxc_syntax::reference::Reference::symbol_id);
        let Some(symbol) = symbol.filter(|it| !self.scoping.symbol_is_mutated(*it)) else {
            return false;
        };
        match self
            .reads
            .nodes
            .kind(self.scoping.symbol_declaration(symbol))
        {
            AstKind::Class(_) | AstKind::Function(_) => true,
            AstKind::VariableDeclarator(it) => {
                matches!(it.id, BindingPattern::BindingIdentifier(_))
                    && matches!(
                        it.init,
                        Some(
                            Expression::ClassExpression(_)
                                | Expression::FunctionExpression(_)
                                | Expression::ObjectExpression(_)
                                | Expression::ArrayExpression(_)
                        )
                    )
            }
            _ => false,
        }
    }

    /// Whether this is the global `String`.
    fn is_string(&self, expression: &Expression<'_>) -> bool {
        matches!(expression, Expression::Identifier(id)
            if id.name == "String" && self.is_unresolved(id))
    }

    /// Whether this is the global `Map` or `Set`.
    fn is_collection(&self, expression: &Expression<'_>) -> bool {
        matches!(expression, Expression::Identifier(id)
            if matches!(id.name.as_str(), "Map" | "Set") && self.is_unresolved(id))
    }

    fn is_json(&self, expression: &Expression<'_>) -> bool {
        matches!(expression, Expression::Identifier(id)
            if id.name == "JSON" && self.is_unresolved(id))
    }

    fn is_console(&self, expression: &Expression<'_>) -> bool {
        matches!(expression, Expression::Identifier(id)
            if id.name == "console" && self.is_unresolved(id))
    }

    fn is_named(&self, expression: &Expression<'_>, name: &str) -> bool {
        matches!(expression, Expression::Identifier(id)
            if id.name == name && self.is_unresolved(id))
    }

    fn is_error(&self, expression: &Expression<'_>) -> bool {
        matches!(expression, Expression::Identifier(id)
            if native_error(&id.name).is_some() && self.is_unresolved(id))
    }

    fn is_unresolved(&self, id: &IdentifierReference<'_>) -> bool {
        let reference = id.reference_id.get();
        reference.is_none_or(|it| self.scoping.get_reference(it).symbol_id().is_none())
    }

    /// `Array.prototype`, `Object.prototype` or `String.prototype`.
    fn is_prototype(&self, expression: &Expression<'_>) -> bool {
        matches!(expression, Expression::StaticMemberExpression(it)
            if it.property.name == "prototype"
                && (self.global(&it.object).is_some() || self.is_string(&it.object)))
    }
}

fn is_global(name: &str) -> bool {
    matches!(
        name,
        "Array" | "Object" | "Reflect" | "globalThis" | "global"
    )
}

/// Whether a property with this name can lead to a prototype, or is one of the globals.
fn is_way(name: &str) -> bool {
    matches!(
        name,
        "__proto__" | "constructor" | "getPrototypeOf" | "Array" | "Object" | "Reflect"
    )
}

/// Whether this is a function of `Array`, `Object` or another class, not of what they make.
fn is_static_function(name: &str) -> bool {
    matches!(
        name,
        "from"
            | "of"
            | "isArray"
            | "assign"
            | "create"
            | "entries"
            | "freeze"
            | "fromEntries"
            | "groupBy"
            | "hasOwn"
            | "is"
            | "isFrozen"
            | "isInteger"
            | "keys"
            | "values"
            | "defineProperty"
            | "defineProperties"
            | "fromCharCode"
            | "raw"
            | "all"
            | "allSettled"
            | "any"
            | "race"
            | "reject"
            | "resolve"
    )
}

impl<'a> Visit<'a> for Finder<'_, '_> {
    fn visit_expression(&mut self, it: &Expression<'a>) {
        // `Array.prototype.slice` and `Object.prototype.hasOwnProperty` are only read.
        if let Expression::StaticMemberExpression(member) = it
            && self.is_prototype(&member.object)
            && !is_way(&member.property.name)
        {
            return;
        }
        walk::walk_expression(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        if it.operator == UnaryOperator::Delete {
            walk::walk_expression(self, &it.argument);
        } else {
            walk::walk_unary_expression(self, it);
        }
    }

    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        let is_own = matches!(&it.expression, Expression::StringLiteral(name)
            if name.value.as_str().is_some_and(|name| self.is_own_global(&it.object, name)));
        if !self.is_keyed(it) && !is_own {
            walk::walk_computed_member_expression(self, it);
        }
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let (BindingPattern::BindingIdentifier(id), Some(init)) = (&it.id, &it.init)
            && let Some(symbol) = id.symbol_id.get()
        {
            if self.is_symbol(init) && !self.scoping.symbol_is_mutated(symbol) {
                self.keys.insert(symbol);
            } else if self.holds(init) && self.reads.only_reads(init.node_id()) {
                self.visit_parts(init);
                return;
            } else if self.holds(init) {
                self.holders.insert(symbol);
                if matches!(init, Expression::CallExpression(_)) {
                    self.prototypes.insert(symbol);
                }
                self.visit_parts(init);
                return;
            }
        }
        walk::walk_variable_declarator(self, it);
    }

    fn visit_export_declaration(&mut self, it: &ExportDeclaration<'a>) {
        if let Declaration::VariableDeclaration(declaration) = &it.declaration {
            let ids = declaration.declarations.iter();
            let ids = ids.flat_map(|it| it.id.get_binding_identifiers());
            self.escaped.extend(ids.filter_map(|id| id.symbol_id.get()));
        }
        walk::walk_export_declaration(self, it);
    }

    fn visit_switch_case(&mut self, it: &SwitchCase<'a>) {
        if let Some(test) = &it.test {
            self.visit_read(test);
        }
        self.visit_statements(&it.consequent);
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        let name = it.property.name.as_str();
        if matches!(name, "constructor" | "prototype" | "__proto__")
            && self.reads.only_reads(it.node_id.get())
        {
            if self.global(&it.object).is_none() {
                self.visit_expression(&it.object);
            }
            return;
        }
        let as_key = Reads {
            can_be_key: true,
            ..self.reads
        };
        if name == "constructor" && as_key.only_reads(it.node_id.get()) {
            self.keyed = true;
            self.visit_expression(&it.object);
            return;
        }
        self.found |= is_way(name);
        self.promises |= name == HEARS_PROMISES;
        // In a static method, that of the class above.
        self.found |= name == "prototype" && matches!(it.object, Expression::Super(_));
        // `globalThis.console`.
        self.console |= name == "console";
        if self.is_named(&it.object, "RegExp") {
            self.pattern |= name == "prototype";
            self.pattern_property = true;
        } else if self.is_named(&it.object, "Number") {
            self.globals |= name == "prototype";
        } else if self.is_error(&it.object) {
            self.errors |= name != "captureStackTrace";
        } else if self.is_named(&it.object, "Promise") {
            self.promises |= name == "prototype";
        } else if self.is_named(&it.object, "BigInt") {
            // Nothing here depends on what BigInts inherit.
        } else if self.global(&it.object).is_some() {
            self.found |= name == "prototype";
        } else if self.is_string(&it.object) {
            self.string_prototype |= name == "prototype";
        } else if self.is_collection(&it.object) {
            self.collection_prototype |= name == "prototype";
        } else if !self.is_json(&it.object) && !self.is_console(&it.object) {
            self.prototype |= name == "prototype";
            let is_this = matches!(it.object, Expression::ThisExpression(_));
            self.patches |= name == "prototype" && (is_this || !self.is_own(&it.object));
            self.visit_expression(&it.object);
        }
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Some(name) = self.reader(it) {
            self.found |= name == "getPrototypeOf" && !self.reads.only_reads(it.node_id.get());
            self.visit_read_arguments(it);
            return;
        }
        if let Some(parent) = self.parent_given(it) {
            if let Expression::Identifier(id) = parent {
                self.inherited.extend(self.symbol(id));
            } else {
                self.clones = true;
                self.visit_parts(parent);
            }
            for argument in it.arguments.iter().skip(1) {
                self.visit_argument(argument);
            }
            return;
        }
        if matches!(&it.callee, Expression::StaticMemberExpression(member)
            if self.is_error(&member.object) && member.property.name == "captureStackTrace")
        {
            // It only looks at its second argument, often `this.constructor`.
            if let Some(object) = it.arguments.first() {
                self.visit_argument(object);
            }
            for argument in it.arguments.iter().skip(1) {
                match argument.as_expression() {
                    Some(argument) => self.visit_read(argument),
                    None => self.visit_argument(argument),
                }
            }
            return;
        }
        if self.global(&it.callee).is_none()
            && !self.is_string(&it.callee)
            && !self.is_named(&it.callee, "Number")
            && !self.is_named(&it.callee, "BigInt")
            && !self.is_named(&it.callee, "RegExp")
            && !self.is_error(&it.callee)
        {
            self.visit_expression(&it.callee);
        }
        if let Some((function, _)) = named_callbacks::argument(it)
            && (self.is_string(function) || self.is_named(function, "Number"))
        {
            self.is_converter = true;
            for argument in it.arguments.iter().skip(1) {
                self.visit_argument(argument);
            }
            return;
        }
        self.visit_arguments(&it.arguments);
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        if self.global(&it.callee).is_none()
            && !self.is_collection(&it.callee)
            && !self.is_named(&it.callee, "RegExp")
            && !self.is_named(&it.callee, "Promise")
            && !self.is_error(&it.callee)
        {
            self.visit_read(&it.callee);
        }
        self.visit_arguments(&it.arguments);
    }

    fn visit_class_heritage(&mut self, it: &ClassHeritage<'a>) {
        // Extending one of these changes nothing that it or its instances inherit.
        let is_inert = self.is_error(&it.expression)
            || self.is_collection(&it.expression)
            || self.global(&it.expression) == Some("Array");
        if !is_inert {
            walk::walk_class_heritage(self, it);
        }
    }

    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        self.errors |= matches!(it, SimpleAssignmentTarget::StaticMemberExpression(it)
            if self.is_error(&it.object));
        self.json |= matches!(it, SimpleAssignmentTarget::StaticMemberExpression(it)
            if self.is_json(&it.object));
        self.console |= matches!(it, SimpleAssignmentTarget::StaticMemberExpression(it)
            if self.is_console(&it.object));
        self.globals |= match it {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => self.is_unresolved(id),
            SimpleAssignmentTarget::StaticMemberExpression(it) => {
                self.is_named(&it.object, "Number")
            }
            _ => false,
        };
        self.string_function |= matches!(it, SimpleAssignmentTarget::StaticMemberExpression(it)
            if self.is_string(&it.object));
        self.promises |= matches!(it, SimpleAssignmentTarget::StaticMemberExpression(it)
            if self.is_named(&it.object, "Promise"));
        self.bigints |= matches!(it, SimpleAssignmentTarget::StaticMemberExpression(it)
            if self.is_named(&it.object, "BigInt"));
        // `Array.from = …`.
        self.found |= matches!(it, SimpleAssignmentTarget::StaticMemberExpression(it)
            if self.global(&it.object).is_some() && !self.is_own_global(&it.object, &it.property.name));
        self.patches |= matches!(it, SimpleAssignmentTarget::StaticMemberExpression(it)
            if is_static_function(&it.property.name) && !self.is_own(&it.object));
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        if it.operator.is_equality() {
            self.visit_read(&it.left);
            self.visit_read(&it.right);
            return;
        }
        self.visit_expression(&it.left);
        let is_test = it.operator == BinaryOperator::Instanceof;
        if !is_test
            || self.global(&it.right).is_none()
                && !self.is_collection(&it.right)
                && !self.is_named(&it.right, "RegExp")
                && !self.is_named(&it.right, "Promise")
                && !self.is_error(&it.right)
        {
            self.visit_expression(&it.right);
        }
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if self.is_unresolved(it) {
            // The properties of `globalThis` are the other globals.
            let reads = Reads {
                can_read_members: !matches!(it.name.as_str(), "globalThis" | "global"),
                ..self.reads
            };
            if is_global(&it.name) && !reads.only_reads(it.node_id.get()) {
                let as_key = Reads {
                    can_be_key: reads.can_read_members,
                    ..reads
                };
                let is_key = as_key.only_reads(it.node_id.get());
                self.keyed |= is_key;
                self.found |= !is_key;
            }
            self.string |= it.name == "String";
            self.collection |= matches!(it.name.as_str(), "Map" | "Set");
            self.json |= it.name == "JSON";
            self.console |= it.name == "console";
            self.globals |= it.name == "Number";
            self.bigints |= it.name == "BigInt";
            self.pattern |= it.name == "RegExp";
            self.promises |= it.name == "Promise";
            self.errors |= native_error(&it.name).is_some();
        }
        self.escaped.extend(self.symbol(it));
    }

    fn visit_property_key(&mut self, it: &PropertyKey<'a>) {
        // `const { prototype } = String`.
        self.prototype |= it.is_specific_static_name("prototype");
        self.patches |= it.is_specific_static_name("prototype");
        self.promises |= it.is_specific_static_name(HEARS_PROMISES);
        walk::walk_property_key(self, it);
    }

    fn visit_import_specifier(&mut self, it: &ImportSpecifier<'a>) {
        self.promises |= it.imported.name() == HEARS_PROMISES;
        walk::walk_import_specifier(self, it);
    }

    fn visit_string_literal(&mut self, it: &StringLiteral<'a>) {
        let text = it.value.as_str();
        self.found |= text.is_some_and(|text| is_way(text) || text == "prototype");
        // The module has the same object.
        self.console |= matches!(text, Some("console" | "node:console"));
    }
}
