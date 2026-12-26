// `with`: names that mean a property of an object if that has one while the program runs.

function attempt(label, run) {
  try {
    console.log(label, run());
  } catch (error) {
    console.log(label, String(error));
  }
}

// Reading, assigning and what stays outside
function reads(object) {
  var a = 1, count = 0, text = 'out';
  let fixed = 'let';
  const constant = 'const';
  with (object) {
    console.log(a, text, fixed, constant, typeof a, typeof missing, typeof count);
    a = a + 1;
    count += 5;
    text += '!';
    count++;
    console.log(a++, ++a, count--, --count, -a, `${text}`);
    fixed = fixed.length;
  }
  return [a, count, text, fixed, constant];
}
var own = { a: 10, text: 'in' };
console.log(reads({}), reads(own), own);
var all = { a: 'x', count: '1', text: 2, fixed: [1, 2], constant: null, missing: 1 };
console.log(reads(all), all);
var numbers = { a: 5n, count: 2 ** 40 };
attempt('mixes', () => reads(numbers));
console.log(numbers);

// Logical assignment, and what isn't evaluated
function logical(object) {
  var x = 0, y = 1, z = null, calls = 0;
  const value = (it) => (calls++, it);
  with (object) {
    x ||= value('x');
    y &&= value('y');
    z ??= value('z');
    x ||= value('not');
    z ??= value('not');
  }
  return [x, y, z, calls];
}
var some = { x: 0, z: undefined };
console.log(logical({}), logical(some), some);

// Calls
function method() {
  return this === globalThis ? 'global' : this;
}
var receiver = { method, name: 'receiver', tag(strings, ...values) { return [this.name, strings.raw, values]; } };
function tag() {
  return 'outer tag';
}
with (receiver) {
  console.log(method().name, method?.().name, (() => method().name)(), tag`a${1}b`);
  console.log(new (function () { this.made = name; })());
}
with ({}) {
  console.log(method(), method?.(), tag`x`);
}
with ({ nothing: null, list: [3, 1, 2], push: 'push', length: 7, name: 'n', call: (it) => it }) {
  console.log(nothing?.(), nothing?.a.b, list.sort().length, push, length, call(name));
  attempt('call', () => nothing());
  attempt('undefined', () => unknown());
  attempt('read', () => unknown);
  console.log(list.map((it) => it + length), Math.max(...list, length), parseInt('12px'));
}
with (Math) console.log(max(1, 2), floor(PI), typeof min);
with ([1, 2, 3]) {
  // Arrays keep newer methods out.
  var values = 'values', keys = 'keys';
  console.log(join('-'), length, values, keys, typeof push);
}

// Names of functions
var named = { f: 0, g: 0, h: 0 };
with (named) {
  f = function () {};
  g = () => {};
  h = class {};
  var outside = function () {};
  [f.other = function () {}] = [];
  ({ g2: g = () => 1 } = {});
}
console.log(named.f.name, named.g.name, named.h.name, outside.name, named.g());

// `var` belongs to the function, but its value may not
function declares(object) {
  with (object) {
    var a = 'a', { b, c: [d = 'default', ...e] = [1, 2, 3], ...others } = { b: 'b', o: 1 };
    var unset;
    for (var i = 0, n = 3; i < n; i++);
    for (var key in { k: 1, l: 2 });
    for (var item of [1, 2]) var last = item;
    let inner = 'inner';
    const { a: again } = { a: 'again' };
    function declared() {
      return [a, inner, again];
    }
  }
  return [a, b, d, e, others, unset, i, n, key, item, last, declared()];
}
console.log(declares({}));
var takes = { a: 0, b: 0, d: 0, e: 0, i: 0, n: 0, key: 0, item: 0, last: 0, unset: 'own', declared: 'own', inner: 'own', again: 'own', others: 0 };
console.log(declares(takes), takes);
with ({ a: 1 }) for (var a = 5 in {});
console.log(a);
with ({}) try { throw 1; } catch (caught) { var caught = 2; console.log(caught); }
console.log(caught);

// Destructuring
var parts = { p: 0, q: 0, rest: 0 };
var p, q, r, rest;
with (parts) {
  [p, r = 'r', ...rest] = [1, undefined, 3, 4];
  ({ p: q, q: p = p, ...rest } = { p: 'one', z: 26 });
  ({ q, r } = { r: 'short' });
  for ({ p } of [{ p: 'loop' }]);
  for ([q] in { xyz: 1 });
  [p, q] = [q, p];
}
console.log(parts, p, q, r, rest);

// Functions keep the object
var state = { total: 0 };
var steps = [];
for (let i = 0; i < 3; i++) {
  with ({ i: i * 10 }) steps.push(() => i, (by) => (state.total += by));
}
console.log(steps[0](), steps[2](), steps[4](), steps[1](5), state);
with (state) {
  function nested(total) {
    return total;
  }
  var changes = {
    add: function (by) { total += by; return total; },
    get total() { return total; },
    total2: total,
  };
  var shadowed = (function () { var total = 'own'; return total; })();
  var Counter = class {
    static of = total;
    value = total;
    bump() { return total++; }
    lost() { return total; }
  };
}
console.log(nested(1), changes.add(2), changes.total, changes.total2, shadowed);
var counter = new Counter();
console.log(Counter.of, counter.value, counter.bump(), state.total);
delete state.total;
attempt('strict', () => counter.lost());
attempt('sloppy', () => changes.add(1));
state.total = 'back';
console.log(counter.lost());

// Assignments whose object changes meanwhile, and in what order they look names up, are left to
// Test262: V8 does that otherwise than ECMA-262.
var changing = { x: 1 };
var x = 'outer';
with (changing) console.log(delete x, delete x, delete absent, x);

// The innermost object with the name counts
var log = [];
var spy = (name, names) => new Proxy(names, {
  get(target, key) { log.push(`${name} get ${String(key)}`); return target[key]; },
});
with (spy('outer', { v: 1, w: 2 })) with (spy('inner', { w: 3 })) {
  console.log(v, w, typeof v, typeof w, typeof log);
}
console.log(log.join('\n'));

// `Symbol.unscopables`
var unscoped = { x: 'in', y: 'in', [Symbol.unscopables]: { x: true, y: false } };
var y = 'out';
with (unscoped) {
  console.log(x, y);
  x = 'changed';
  y = 'changed';
}
console.log(x, y, unscoped);

// What it takes
attempt('null', () => { with (null) x; });
attempt('undefined', () => { with (undefined) x; });
with ('text') console.log(length, toUpperCase());
with (5) console.log(toFixed(2));
with ({ undefined: 1, NaN: 2, arguments: 3, Infinity: 4, globalThis: 5 }) {
  console.log(undefined, NaN, arguments, Infinity, typeof globalThis, { undefined, __proto__: null });
}
function passes() {
  with ({}) return [arguments.length, arguments[0], (() => arguments[1])(), delete arguments];
}
console.log(passes(1, 2, 3));
function mapped(first) {
  with (arguments) length = 5;
  with ({}) { arguments[0] = 'mapped'; first += '!'; }
  return [first, arguments[0], arguments.length];
}
console.log(mapped('first'));
function defaults(a, b = () => a) {
  with ({ a: 'with' }) return [a, b(), ((c = a) => c)()];
}
console.log(defaults('parameter'));

// Leaving it
function leaves(object) {
  outer: for (var i = 0; ; i++) {
    with (object) {
      if (i === 1) continue outer;
      if (i > limit) break outer;
    }
    log.push(i);
  }
  with (object) try { return limit; } finally { limit = 'finally'; }
}
log = [];
var limits = { limit: 3 };
console.log(leaves(limits), limits, log);

// Generators and asynchronous functions
function* yields(object) {
  var got = 'none';
  with (object) {
    got = yield got;
    got += yield got;
    yield* [got, object];
  }
  return got;
}
for (const object of [{}, { got: 'own' }]) {
  const generator = yields(object);
  console.log(generator.next(), generator.next('a'), generator.next('b'), [...generator]);
}
async function waits(object) {
  let sum = 1;
  with (object) {
    sum += await 2;
    for await (sum of [Promise.resolve(sum * 2)]);
    await null;
    return [sum, await (async () => sum)()];
  }
}
(async () => {
  const object = { sum: 10 };
  console.log(await waits({}), await waits(object), object);
})();

// A constant, and a variable before it has a value
const settled = 1;
attempt('constant', () => { with ({}) settled = 2; });
attempt('early', () => { with ({}) try { return early; } catch (error) { return error.name; } });
attempt('early', () => { with ({ early: 'found' }) return early; });
let early = 1;
with ({}) { undeclared = 1; undeclared++; }
console.log(undeclared, settled, early);
