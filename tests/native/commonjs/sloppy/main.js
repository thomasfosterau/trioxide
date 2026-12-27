// Code that isn't strict. Each section prints what strict code does otherwise.

var strict = require('./strict.js');
var show = require('./show.js');

function attempt(label, run) {
  try {
    console.log(label, run());
  } catch (error) {
    console.log(label, String(error));
  }
}

// `this`
function self() {
  return this;
}
console.log(self() === globalThis, self.call(null) === globalThis, strict.self() === undefined);
console.log(typeof self.call(1), self.call('ab').length, self.call(show) === show);
console.log([1].map(self)[0] === globalThis, (() => this === module.exports)());
var arrows = function () {
  return [() => this, () => typeof this][1]();
};
console.log(arrows(), arrows.call(5), strict.arrows());
Object.defineProperty(Number.prototype, 'kind', { get: function () { return typeof this; }, configurable: true });
Object.defineProperty(Number.prototype, 'strictKind', { get: strict.kind, configurable: true });
console.log((5).kind, (5).strictKind);
delete Number.prototype.kind;
delete Number.prototype.strictKind;
function Point(x) {
  this.x = x;
}
Point.prototype.double = function () {
  var self = this;
  return function () {
    return self.x * 2;
  };
};
console.log(new Point(4).double()(), new Point(3));
function* generates() {
  yield this === globalThis;
}
console.log(generates().next().value);
(async function () {
  await null;
  console.log('async', this === globalThis);
})();

// Global variables
undeclared = 5;
console.log(undeclared, globalThis.undeclared, delete undeclared, typeof undeclared);
attempt('read', function () {
  return undeclared;
});
function leaks() {
  leaked = leaked2 = 1;
  for (index = 0; index < 3; index++);
  return index;
}
console.log(leaks(), leaked + leaked2, index);
attempt('strict', function () {
  strict.leak();
});

// What fails without an error
var frozen = Object.freeze({ a: 1, list: Object.freeze([1, 2]) });
frozen.a = 2;
frozen.b = 3;
frozen['a'] += 5;
frozen.a++;
frozen.list[0] = 9;
frozen.list.length = 0;
console.log(frozen, delete frozen.a, delete frozen['a'], delete frozen.none);
var getter = { get only() { return 1; } };
getter.only = 5;
console.log(getter.only, (getter.only = 7));
var text = 'abc';
text.length = 1;
text[0] = 'z';
text.own = 1;
console.log(text, text.own, delete text.length);
undefined = 1;
NaN = 2;
console.log(undefined, NaN);
attempt('null', function () {
  null.x = 1;
});
attempt('setter', function () {
  ({ set x(value) { throw new TypeError('own ' + value); } }).x = 1;
});
attempt('strict frozen', function () {
  strict.assign(frozen);
});
var named = function own() {
  own = 1;
  return typeof own;
};
console.log(named());
attempt('constant', function () {
  const constant = 1;
  constant = 2;
});
var variable = 1;
console.log(delete variable, variable, delete self);

// `arguments`
function tied(a, b) {
  arguments[0] = 'changed';
  b = 'too';
  arguments[2] = 'more';
  return [a, arguments[1], arguments.length, b];
}
console.log(tied(1, 2), tied(1), tied());
function untied(a) {
  delete arguments[0];
  arguments[0] = 1;
  return a;
}
console.log(untied('kept'));
function described(a) {
  Object.defineProperty(arguments, '0', { value: 'defined', writable: false });
  var before = a;
  a = 'later';
  return [before, arguments[0], Object.getOwnPropertyDescriptor(arguments, '0')];
}
console.log(described(1));
function passes(a, b) {
  show.change(arguments);
  return a + b;
}
console.log(passes(1, 2));
function captured(a) {
  var set = (value) => { arguments[0] = value; };
  set(8);
  return function () {
    return a;
  };
}
console.log(captured(1)());
function reads() {
  var sum = 0;
  for (var i = 0; i < arguments.length; i++) sum += arguments[i];
  return [sum, Array.prototype.slice.call(arguments, 1), Math.max.apply(null, arguments), [...arguments]];
}
console.log(reads(1, 2, 3));
function shows(a) {
  a = 2;
  return arguments;
}
console.log(shows(1, 'x'), Object.prototype.toString.call(shows()), Object.keys(shows(1, 2)));
console.log((function (n) { return n < 2 ? 1 : n * arguments.callee(n - 1); })(5));
attempt('strict callee', strict.callee);
function defaults(a, b = 2) {
  a = 5;
  return arguments[0];
}
console.log(defaults(1));
function twice(a, a) {
  arguments[1] = 'second';
  return a;
}
console.log(twice(1, 2));
var strictArguments = function (a) {
  'use strict';
  a = 2;
  return [arguments[0], this];
};
console.log(strictArguments(1));

// Functions in blocks
console.log(typeof inBlock, typeof never);
{
  console.log(inBlock());
  function inBlock() {
    return 'in a block';
  }
}
if (false) {
  function never() {}
}
console.log(inBlock(), typeof never);
if (true) function single() { return 'single'; }
else function other() {}
console.log(single(), typeof other);
label: function labelled() { return 'labelled'; }
console.log(labelled());
function chooses(first) {
  if (first) {
    function chosen() { return 'first'; }
  } else {
    function chosen() { return 'second'; }
  }
  return chosen();
}
console.log(chooses(true), chooses(false));
// Each block's function stays its own, and the last one that was reached is also the variable.
function replaces(own, taken) {
  var kept = [];
  var variable = 'before';
  function declared() { return 'outer'; }
  let lexical = 'lexical';
  kept.push(variable, declared());
  {
    function variable() { return 1; }
    function declared() { return 'inner'; }
    function lexical() { return 'never'; }
    function taken() { return 'never'; }
    kept.push(() => variable(), typeof taken);
    {
      kept.push(typeof nested);
      {
        function nested() { return 'inner block'; }
      }
    }
  }
  {
    function variable() { return 2; }
    kept.push(() => variable());
  }
  try {
    throw 'caught';
  } catch (error) {
    { function error() { return 'after'; } }
  }
  kept.push(variable(), declared(), lexical, taken, nested(), error());
  return kept.map((it) => (typeof it === 'function' ? it() : it));
}
console.log(replaces(1, 'parameter'));
function shares() {
  var kept = [typeof shared];
  {
    kept.push(shared());
    function shared() { return 1; }
    kept.push(() => shared());
  }
  kept.push(shared());
  {
    function shared() { return 2; }
    shared = 3;
    kept.push(shared);
  }
  kept.push(shared());
  return kept.map((it) => (typeof it === 'function' ? it() : it));
}
console.log(shares());
function after() {
  { function later() { return 'block'; } }
  var seen = later();
  function later() { return 'function'; }
  return [seen, later()];
}
console.log(after());
switch (1) {
  case 1:
    function inSwitch() { return 'switch'; }
}
console.log(inSwitch());
for (var turn = 0; turn < 2; turn++) {
  function last() { return turn; }
}
console.log(last());
console.log(strict.inBlock());

// Syntax
var let = 1, static = 2, yield = 3, await = 4, package = 5, interface = 6;
console.log(let + static + yield + await + package + interface);
console.log(010, 0777, 089, '\101\0\x41', '\8');
<!-- a comment
console.log('html');
--> another
console.log(function (a, b) { return a; }.length);
module.exports = self;

// Parameters with the same name
function twice(a, b, a) {
  return [a, b];
}
console.log(twice(1, 2, 3), twice(1));

// Functions in blocks next to a `let` with their name
(function () {
  console.log(typeof f);
  {
    let f = 123;
    if (true) function f() {}
    console.log(f);
  }
  console.log(typeof f);
  {
    if (true) function g() { return 'g'; }
    console.log(g());
  }
  console.log(g());
})();
(function () {
  function same() {}
  var same = 1;
})();

// `arguments` in parameters is never the body's
(function (x = arguments) {
  function arguments() {}
  console.log(typeof arguments, typeof x, x.length);
})();

// All of a block sees the last of several functions.
(function () {
  {
    console.log(f());
    function f() { return 3; }
    console.log(f());
    function f() { return 4; }
    console.log(f());
  }
  console.log(f());
  {
    console.log(g());
    function g() { return 3; }
    console.log(g());
    l: function g() { return 4; }
    console.log(g());
  }
  console.log(g());
})();

// Functions in blocks inside of a `catch` with their name
(function () {
  try {
    throw 1;
  } catch (f) {
    {
      function f() { return 2; }
      console.log(f(), typeof f);
    }
    console.log(f);
  }
  console.log(typeof f);
})();
(function () {
  try {
    throw { f: 1 };
  } catch ({ f }) {
    {
      function f() {}
    }
    console.log(f);
  }
  console.log(typeof f);
})();

// `arguments` as a variable
function assigned() {
  arguments = [arguments.length, 'assigned'];
  return arguments;
}
console.log(assigned(1, 2).join());
function declared(first) {
  var before = typeof arguments;
  var arguments = arguments[1] || 'none';
  return { before, arguments };
}
console.log(declared(1, 'second'), declared(1));
function inDefault(read = () => arguments) {
  var arguments = 'own';
  return [arguments, read().length];
}
console.log(inDefault().join(), inDefault(undefined, 1).join());
function inArrows() {
  var own = (arguments) => { arguments += 1; return arguments; };
  var declared = () => { var arguments = 'declared'; return arguments; };
  var evaluated = () => { eval("var arguments = 'evaluated'"); return arguments; };
  { let arguments = 'block'; arguments += 1; own.block = arguments; }
  return [own(1), declared(), evaluated(), own.block, arguments.length].join();
}
console.log(inArrows(1, 2));
function inParameters(first = eval('arguments.length'), second = (arguments = 'assigned')) {
  return [first, second, arguments].join();
}
console.log(inParameters(undefined, undefined, 3), inParameters(1, 2, 3));
function argumentsInBlock() {
  var before = typeof arguments;
  {
    function arguments() {}
  }
  return [before, typeof arguments].join();
}
console.log(argumentsInBlock());
function spreads() {
  [arguments = 4] = [];
  return arguments;
}
console.log(spreads());
async function inLoop() {
  for ([arguments] of [[6]]) return arguments;
}
inLoop().then(console.log);
function takes() {
  ({ arguments } = { arguments: 5 });
  ({ arguments = arguments + 1 } = {});
  return { arguments };
}
console.log(takes());

// What only functions of sloppy code have
console.log(Object.getOwnPropertyNames(self).join(), self.caller, self.arguments);
console.log(Object.getOwnPropertyNames(strict.self).join());
attempt('strict caller', () => strict.self.caller);

// Classes are strict, all of them
function inClass() {
  return class {
    [(Object.freeze({}).key = 'key')]() {}
  };
}
attempt('computed key', () => typeof inClass());

// Assigning to what a call returns, which is an error once it runs
function target() {
  console.log('called');
  return {};
}
for (const assign of [
  () => { target() = console.log('not evaluated'); },
  () => { target() += 1; },
  () => { target()++; },
  () => { for (target() of [1]) console.log('not run'); },
]) {
  try {
    assign();
  } catch (error) {
    console.log(error.name);
  }
}
