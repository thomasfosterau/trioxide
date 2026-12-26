//! Runs source text that a compiled program only gets while it runs: `eval`, functions made of
//! strings, and scripts.
//!
//! The text is parsed, checked for early errors, compiled to instructions for a stack machine
//! ([`code`], [`compile`]) and run ([`machine`]). Everything else is the runtime's: the values,
//! functions, scopes and operations are those of compiled code, so that both can use each other.

mod code;
mod compile;
mod declarations;
mod machine;
mod names;
mod outside;
mod text;

use std::rc::Rc;

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{Expression, Function, Program, Statement},
};
use oxc_parser::{ParseOptions, Parser};
use oxc_semantic::{AstNodes, SemanticBuilder};
use oxc_span::{GetSpan, SourceType};

pub use self::declarations::share_script_scope;
pub(crate) use self::declarations::{
    ScriptScope, assign_script_variable, is_script_variable, read_script_variable,
};
pub use self::outside::evaluate_in_scopes;
use self::{
    code::{Compiled, FunctionScope, Layout},
    compile::Start,
    declarations::Destination,
    machine::{Machine, Scope},
    text::SourceText,
};
use crate::{
    Call, Completion, FunctionKind, JsString, Object, Throw, Value, error,
    function::get_prototype_from_constructor, realm::intrinsics, to_string,
};

/// What code can use that is around it.
#[derive(Debug, Default)]
struct Surroundings {
    /// The function that `new.target`, `super` and `arguments` are of.
    function: Option<FunctionScope>,
    private_names: Vec<String>,
}

impl Surroundings {
    fn of(outer: &[Rc<Layout>]) -> Self {
        let variables = outer.iter().map(|layout| layout.variables.borrow());
        let names = variables.flat_map(|variables| {
            let names = variables.iter().map(|it| it.name.to_string());
            names.filter(|it| it.starts_with('#')).collect::<Vec<_>>()
        });
        Self {
            function: outer.iter().rev().find_map(|layout| layout.function),
            private_names: names.collect(),
        }
    }

    /// Whether an error is about something that is there, though not in the source text.
    fn allows(&self, message: &str) -> bool {
        let Some(function) = self.function else {
            return self.allows_private(message);
        };
        function.has_target && message == "Unexpected new.target expression"
            || function.has_super && message.contains("'super' can only be referenced in")
            || function.is_derived && message.contains("Super calls are not permitted outside")
            || self.allows_private(message)
    }

    fn allows_private(&self, message: &str) -> bool {
        message.starts_with("Private ") && {
            let names = &mut self.private_names.iter();
            names.any(|name| message.contains(&format!("'{name}'")))
        }
    }
}

/// Parses source text and has `run` use it, unless it has early errors.
fn parse<T>(
    source: &str,
    surroundings: &Surroundings,
    run: impl FnOnce(&Program<'_>) -> Completion<T>,
) -> Completion<T> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::script())
        .with_options(ParseOptions {
            parse_regular_expression: true,
            ..ParseOptions::default()
        })
        .parse();
    let program = allocator.alloc(parsed.program);
    let built = SemanticBuilder::new()
        .with_build_nodes(true)
        .with_check_syntax_error(true)
        .build(program);
    for error in parsed.diagnostics.iter().chain(&built.diagnostics) {
        if !surroundings.allows(&error.message) {
            return Err(error::syntax_error(&error.message));
        }
    }
    if parsed.fatal_error {
        return Err(error::syntax_error("Invalid or unexpected token"));
    }
    if surroundings.function.is_some_and(|it| it.is_initializer)
        && uses_arguments(built.semantic.nodes())
    {
        return Err(error::syntax_error(
            "'arguments' is not allowed in class field initializer or static initialization block",
        ));
    }
    run(program)
}

/// Whether code uses the `arguments` of the function around it.
fn uses_arguments(nodes: &AstNodes<'_>) -> bool {
    nodes.iter().any(|node| {
        matches!(node.kind(), AstKind::IdentifierReference(id) if id.name == "arguments")
            && !nodes
                .ancestor_kinds(node.id())
                .any(|kind| matches!(kind, AstKind::Function(_)))
    })
}

/// `ScriptEvaluation`: runs a script. Its variables are global.
pub fn evaluate_script(source: &JsString) -> Completion {
    let source = SourceText::new(source);
    parse(&source.text, &Surroundings::default(), |program| {
        run(&source, program, Kind::Script, false, Vec::new())
    })
}

/// Throws an error of the current realm if source text for an indirect `eval` has early errors.
pub(crate) fn check_eval(source: &JsString) -> Completion<()> {
    parse(
        &SourceText::new(source).text,
        &Surroundings::default(),
        |_| Ok(()),
    )
}

/// `PerformEval` for a string in an indirect `eval`.
pub(crate) fn evaluate_string(source: &JsString) -> Completion {
    evaluate_directly(source, false, Vec::new())
}

/// `PerformEval` for a string. Without scopes it is indirect.
fn evaluate_directly(source: &JsString, is_strict: bool, scopes: Vec<Scope>) -> Completion {
    let mut source = SourceText::new(source);
    let text = &mut source.text;
    if is_strict {
        // A comment at the start of the code would be an error later on.
        if text.starts_with("#!") {
            text.replace_range(..2, "//");
        }
        text.insert_str(0, "\"use strict\";");
    }
    let layouts: Vec<_> = scopes.iter().map(|it| it.layout.clone()).collect();
    parse(&source.text, &Surroundings::of(&layouts), |program| {
        run(&source, program, Kind::Eval, is_strict, scopes)
    })
}

/// The global `eval` as a function, which is an indirect one.
pub(crate) fn evaluate_indirectly(call: &Call<'_>) -> Completion {
    match call.arguments.first() {
        Some(Value::String(source)) => evaluate_string(source),
        Some(value) => Ok(value.clone()),
        None => Ok(Value::Undefined),
    }
}

/// Whether this is the global `eval`, which runs its code in the scopes around a call.
fn is_eval(function: &Value) -> bool {
    function.as_object() == Some(&intrinsics().eval())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Script,
    Eval,
}

fn run(
    source: &SourceText,
    program: &Program<'_>,
    kind: Kind,
    in_strict_code: bool,
    scopes: Vec<Scope>,
) -> Completion {
    let directives = program.directives.as_slice();
    let is_strict = directives.iter().any(|it| it.directive == "use strict");
    let outer: Rc<[_]> = scopes.iter().map(|it| it.layout.clone()).collect();
    let destination = match kind {
        Kind::Script => Destination::Global { deletable: false },
        Kind::Eval => Destination::of_eval(&outer, is_strict),
    };
    let mut variables = names::variables(&program.body, is_strict, &names::Names::default());
    let lexical = names::lexical(&program.body, false);
    let is_script = kind == Kind::Script;
    declarations::check(&mut variables, &lexical, destination, &outer, is_script)?;
    let code = compile::script(
        source,
        &Start {
            statements: &program.body,
            // The first one was added.
            directives: &directives[usize::from(in_strict_code)..],
            variables,
            lexical,
            destination,
            is_strict,
            is_script,
            outer,
        },
    )?;
    Machine::new(code, scopes).run_script()
}

/// `CreateDynamicFunction`: a function whose parameters and body are strings.
pub(crate) fn create_function(call: &Call<'_>, kind: FunctionKind) -> Completion {
    let mut parameters = SourceText::default();
    let mut body = SourceText::default();
    for (index, argument) in call.arguments.iter().enumerate() {
        let text = SourceText::new(&to_string(argument)?);
        if index + 1 == call.arguments.len() {
            body = text;
        } else {
            if index > 0 {
                parameters.text.push(',');
            }
            parameters.push(&text);
        }
    }
    let realm = intrinsics();
    let (prefix, default) = match kind {
        FunctionKind::Async => ("async function", &realm.async_function_prototype),
        FunctionKind::Generator => ("function*", &realm.generator_function_prototype),
        FunctionKind::AsyncGenerator => {
            ("async function*", &realm.async_generator_function_prototype)
        }
        _ => ("function", &realm.function_prototype),
    };
    let text = |parameters: &str, body: &str| {
        format!("({prefix} anonymous({parameters}\n) {{\n{body}\n}})")
    };
    // Each has to be complete, so that they can't end the function together.
    for source in [text(&parameters.text, ""), text("", &body.text)] {
        parse(&source, &Surroundings::default(), |program| {
            only_function(program).map(|_| ())
        })?;
    }
    let all = text(&parameters.text, &body.text);
    parameters.push(&body);
    let source = parameters.with(all);
    let compiled = parse(&source.text, &Surroundings::default(), |program| {
        let function = only_function(program)?;
        compile::function(&source, function, &source.text[1..source.text.len() - 1])
    })?;
    let function = machine::make_function(&compiled, None, &[]);
    if let Some(target) = call.new_target {
        let prototype = get_prototype_from_constructor(target, default)?;
        function.set_prototype_of(Some(prototype))?;
    }
    Ok(function.into())
}

/// The function that is all of a program, in parentheses.
fn only_function<'a, 'p>(program: &'p Program<'a>) -> Result<&'p Function<'a>, Throw> {
    if let ([], [Statement::ExpressionStatement(statement)]) =
        (program.directives.as_slice(), program.body.as_slice())
        && let Expression::ParenthesizedExpression(expression) = &statement.expression
        && let Expression::FunctionExpression(function) = &expression.expression
        && expression.span() == program.span
    {
        return Ok(function);
    }
    Err(error::syntax_error("Unexpected token '}'"))
}

/// The source text of a function that was made here.
pub(crate) fn source_of(function: &Object) -> Option<JsString> {
    Compiled::of(function).map(|code| code.source.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a script evaluates to, or the error it throws.
    fn run(source: &str) -> String {
        let value = evaluate_script(&source.into()).unwrap_or_else(Throw::into_value);
        to_string(&value).map_or_else(|_| "?".into(), |text| text.to_string())
    }

    #[track_caller]
    fn check(source: &str, expected: &str) {
        assert_eq!(run(source), expected, "{source}");
    }

    #[test]
    fn expressions() {
        check("1 + 2 * 3", "7");
        check(
            "var a = [1, , ...[2, 3]]; a.length + ':' + a.join()",
            "4:1,,2,3",
        );
        check(
            "({a: 1, ['b' + 1]: 2, get c() { return this.a + 5 }}).c",
            "6",
        );
        check(
            "var o = {f() { return this.x }, x: 3}; o.f() + (o.f)() + (o?.f)()",
            "9",
        );
        check(
            "var o = null; '' + o?.a.b.c() + (delete o?.a)",
            "undefinedtrue",
        );
        check(
            "var i = 1; var o = {x: 5}; i++ + ++i + o.x-- + o['x']",
            "13",
        );
        check("var a = null; a ??= 4; a &&= a + 1; a ||= 9; a", "5");
        check(
            "var o = {a: 1, z: 0}; o.a ||= 7; o['z'] ||= 8; o.a + o.z",
            "9",
        );
        check(
            "typeof missing + typeof 1n + `a${1}b${null}`",
            "undefinedbiginta1bnull",
        );
        check("missing", "ReferenceError: missing is not defined");
        check("((s, ...v) => s.raw.join('|') + v)`a\\n${1}b`", "a\\n|b1");
        check("/a(.)/u.exec('xab')[1]", "b");
        check(
            "var f = () => {}; var g = function () {}; f.name + g.name",
            "fg",
        );
        check(
            "(function () { return typeof this })() + (function () { 'use strict'; return typeof this })()",
            "objectundefined",
        );
        check(
            "null.x",
            "TypeError: Cannot read properties of null (reading 'x')",
        );
        check("Math.max(...[1, 5], 2)", "5");
    }

    #[test]
    fn statements() {
        check(
            "var s = ''; for (let i = 0; i < 5; i++) { if (i == 1) continue; if (i == 4) break; s += i } s",
            "023",
        );
        check(
            "var f = []; for (let i = 0; i < 3; i++) f.push(() => i); f.map(g => g()).join()",
            "0,1,2",
        );
        check(
            "var s = ''; for (var k in {a: 1, b: 2}) s += k; for (const [x, y = 3] of [[1], [4, 5]]) s += x + y; s",
            "ab49",
        );
        check(
            "a: for (var i of [1, 2]) { for (var j of [1, 2]) { if (j == 2) continue a; if (i == 2) break a } } i + ',' + j",
            "2,1",
        );
        check(
            "var s = ''; for (var x of [1, 2, 3]) switch (x) { case 1: s += 'a'; case 2: s += 'b'; continue; default: s += 'c' } s",
            "abbc",
        );
        check(
            "var s = ''; try { try { throw 1 } catch (e) { s += e; throw 2 } finally { s += 'f' } } catch ({constructor: {name}}) { s += name } s",
            "1fNumber",
        );
        check(
            "(function () { for (var x of [1]) try { return 'a' } finally { return 'b' } })()",
            "b",
        );
        check(
            "(function () { l: try { return 'a' } finally { break l } return 'c' })()",
            "c",
        );
        check(
            "var closed = 0; var it = {[Symbol.iterator]() { return {next() { return {value: 1} }, return() { closed++; return {} }} }}; for (var x of it) break; var [y] = it; closed",
            "2",
        );
        check("with ({a: 1}) { var b = a; a = 2 } b", "1");
        check(
            "var {a, ...r} = {a: 1, b: 2, c: 3}; ({b: a, ...r} = {b: 5, d: 6}); a + JSON.stringify(r)",
            "5{\"d\":6}",
        );
        check("{ let x = 1; { let x = 2 } x }", "1");
        check(
            "{ x; let x }",
            "ReferenceError: Cannot access 'x' before initialization",
        );
        check(
            "const c = 1; c = 2",
            "TypeError: Assignment to constant variable.",
        );
        check("1; do { 2; continue; 3 } while (false)", "2");
        check("1; if (false) 2", "undefined");
        check("1; var x = 5;", "1");
        check("{ function g() { return 1 } } g()", "1");
        check(
            "var log = ''; { using r = {[Symbol.dispose]() { log += 'd' }}; log += 'b' } log",
            "bd",
        );
    }

    #[test]
    fn functions() {
        check(
            "function f(a, b = a + 1, ...c) { return a + b + c.length } f(1) + ',' + f(1, 2, 3, 4) + f.length",
            "3,51",
        );
        check(
            "function f(a) { arguments[0] = 5; a++; return a + arguments[0] } f(1)",
            "12",
        );
        check(
            "function f(a) { 'use strict'; arguments[0] = 5; return a } f(1)",
            "1",
        );
        check(
            "function f(a, g = () => a) { var a; a = 2; return g() + a } f(1)",
            "3",
        );
        check(
            "var f = function g(n) { g = 1; return n ? n * g(n - 1) : 1 }; f(5)",
            "120",
        );
        check(
            "function F(x) { this.x = x; this.t = new.target === F } var o = new F(3); o.x + '' + o.t",
            "3true",
        );
        check(
            "function* g() { var x = yield 1; try { yield x * 2 } finally { yield 'f' } } var i = g(); [i.next().value, i.next(4).value, i.return(7).value, i.next().value].join()",
            "1,8,f,7",
        );
        check(
            "function* g() { yield* [1, 2]; return 3 } [...g()].join()",
            "1,2",
        );
        check(
            "function f() { return f.toString() } f()",
            "function f() { return f.toString() }",
        );
        check(
            "(async () => { for await (var x of [1]) await x })() instanceof Promise",
            "true",
        );
        check("function f() { return arguments.length } f(1, 2)", "2");
    }

    #[test]
    fn classes() {
        check(
            "{ class A { constructor(x) { this.x = x } m() { return this.x } static s() { return 's' } get y() { return 2 } } var a = new A(1); a.m() + A.s() + a.y }",
            "1s2",
        );
        check(
            "{ class A { m() { return 'a' } } class B extends A { m() { return super.m() + 'b' } } new B().m() }",
            "ab",
        );
        check(
            "{ class A { #p = 1; static #c = 0; inc() { A.#c++; return ++this.#p } static c() { return A.#c } #m() { return 'm' } has(o) { return #p in o } n() { return this.#m() } get #g() { return 3 } g() { return this.#g } } var a = new A(); '' + a.inc() + a.inc() + A.c() + a.has(a) + a.has({}) + a.n() + a.g() }",
            "232truefalsem3",
        );
        check(
            "{ class A { a = 1; ['b' + 1] = function () {}; static c = this.name; static { this.d = 4 } } var a = new A(); a.a + a.b1.name + A.c + A.d }",
            "1b1A4",
        );
        check(
            "{ class A { constructor(...a) { this.n = a.length } } class B extends A { f = this.n } new B(1, 2).f }",
            "2",
        );
        check(
            "{ class A {} class B extends A { constructor() { var f = () => super(); f(); this.x = 1 } } new B().x }",
            "1",
        );
        check(
            "{ class A {} class B extends A { constructor() { this.x } } new B() }",
            "ReferenceError: Must call super constructor in derived class before accessing 'this' or returning from derived constructor",
        );
        check(
            "{ var C = class {}; var o = {D: class {}, ['E']: class {}}; C.name + o.D.name + o.E.name }",
            "CDE",
        );
        check(
            "{ class A {} A() }",
            "TypeError: Class constructor A cannot be invoked without 'new'",
        );
        check(
            "{ var o = {__proto__: {m() { return 'p' }}, m() { return super.m() + 'o' }}; o.m() }",
            "po",
        );
    }

    #[test]
    fn eval_sees_and_declares_variables() {
        check(
            "function f(a) { let b = 2; eval('var c = a + b; b = 5'); return c + b } f(1)",
            "8",
        );
        check(
            "function f() { 'use strict'; eval('var z = 1'); return typeof z } f()",
            "undefined",
        );
        check(
            "var x = 'g'; function f() { var x = 'l'; return eval('x') + (0, eval)('x') } f()",
            "lg",
        );
        check(
            "function f() { return eval('this.a + typeof new.target') } f.call({a: 1})",
            "1undefined",
        );
        check(
            "function f(a = eval('var q = 1'), b = () => q) { var q = 2; return b() + q } f()",
            "3",
        );
        check("(0, eval)('var made = 1'); delete made", "true");
        check("var kept = 1; delete kept", "false");
        check(
            "function f() { let x; eval('var x') } f()",
            "SyntaxError: Identifier 'x' has already been declared",
        );
        check(
            "{ class A { #x = 1; m() { return eval('this.#x') } } new A().m() }",
            "1",
        );
        check(
            "{ class A { x = eval('arguments') } new A() }",
            "SyntaxError: 'arguments' is not allowed in class field initializer or static initialization block",
        );
        check(
            "eval('new.target')",
            "SyntaxError: Unexpected new.target expression",
        );
        check("eval('{ function h() { return 1 } }'); h()", "1");
        check("eval(5) + eval('') + eval('1;;;')", "NaN");
    }

    #[test]
    fn eval_uses_the_scopes_of_compiled_code() {
        let make = "{ let x = 1; let made = Object.create(null); \
            [eval, 'scope', 'let x', () => x, (v) => x = v, 'const c', () => 5, undefined, \
            'evaluated', made, 'function super', 'let %this', () => ({x}), undefined, \
            'let %function', () => [(k) => k + '!', (k, v) => x = k + v], undefined, \
            'var a', () => made.a, (v) => made.a = v, 'scope', 'let x', () => 'hidden', undefined] }";
        let eval = |code: &str| {
            let list = evaluate_script(&make.into()).unwrap_or_else(|_| panic!("it is valid"));
            let list = crate::create_list_from_array_like(&list).unwrap_or_default();
            let (eval, scopes) = list.split_first().expect("it has scopes");
            let callee = crate::Callee {
                function: eval.clone(),
                this: Value::Undefined,
            };
            let value = evaluate_in_scopes(&callee, &[code.into()], "eval", false, scopes);
            to_string(&value.unwrap_or_else(Throw::into_value))
                .map_or_else(|_| "?".into(), |text| text.to_string())
        };
        assert_eq!(eval("x += c; x + this.x"), "12");
        assert_eq!(eval("c = 1"), "TypeError: Assignment to constant variable.");
        assert_eq!(
            eval("var y = 2; (() => delete y)() + typeof y"),
            "trueundefined"
        );
        assert_eq!(eval("var a = 3; a + 1"), "4");
        assert_eq!(eval("super.m + (super.n = 1) + x"), "m!1n1");
        assert_eq!(
            eval("super()"),
            "SyntaxError: Super calls are not permitted outside constructors or in nested functions inside constructors."
        );
    }

    #[test]
    fn scripts_share_declarations() {
        check(
            "let shared = 1; const fixed = 2; function g1() { return shared }",
            "undefined",
        );
        check("shared = 3; g1()", "3");
        check("fixed = 3", "TypeError: Assignment to constant variable.");
        check(
            "let shared",
            "SyntaxError: Identifier 'shared' has already been declared",
        );
        check("'shared' in globalThis", "false");
        check("'g1' in globalThis", "true");
    }

    #[test]
    fn functions_from_strings() {
        check("Function('a', 'b', 'return a + b')(1, 2)", "3");
        check(
            "new Function('a,b', 'c', 'return a + b + c').toString()",
            "function anonymous(a,b,c\n) {\nreturn a + b + c\n}",
        );
        check(
            "Function('/*', '*/){')",
            "SyntaxError: Unterminated multiline comment",
        );
        check(
            "var x = 1; (function () { var x = 2; return Function('return x')() })()",
            "1",
        );
        check(
            "var G = Object.getPrototypeOf(function* () {}).constructor; [...G('yield 1; yield 2')()].join() + G('').name",
            "1,2anonymous",
        );
        check(
            "Function('}); (function () {')",
            "SyntaxError: Unexpected token '}'",
        );
    }
}
