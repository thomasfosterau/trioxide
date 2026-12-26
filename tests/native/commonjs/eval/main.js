// Direct `eval` in sloppy and strict code: it sees and declares the variables around it.

function attempt(run) {
  try {
    return run();
  } catch (error) {
    return `${error.name}: ${error.message}`;
  }
}

function variables(a) {
  let b = 2;
  const c = 3;
  eval('var made = a + b + c; b = 10; a = 20');
  console.log(a, b, made, typeof missing, arguments[0]);
  const read = () => made;
  eval('made = 5');
  console.log(read(), delete made, typeof made);
  console.log(attempt(() => eval('c = 1')), attempt(() => eval('var b')));
  console.log(attempt(() => eval('later')));
  let later = 1;
  {
    let b = 'inner';
    console.log(eval('b + later'));
  }
  try {
    throw 'thrown';
  } catch (caught) {
    eval('var caught = caught + "!"');
    console.log(caught);
  }
}

function functions() {
  eval('function declared(n) { return n ? n + declared(n - 1) : 0 }');
  console.log(declared(3), eval('arguments.length'));
  const arrow = (x) => eval('x + this.y + arguments.length');
  console.log(arrow(1));
  const named = function self(n) {
    return eval('self = 1; typeof self') + n;
  };
  console.log(named(1));
  console.log(((x = eval('1 + 1')) => x)());
  const counters = [];
  for (let i = 0; i < 3; i++) counters.push(eval('() => i++'));
  console.log(counters.map((it) => it() + it()));
}

function parameters(
  before = () => typeof made,
  made2 = eval('var made = "in parameters"; made + "!"'),
  after = () => eval('made'),
) {
  var local = 1;
  console.log(before(), made2, after(), made, eval('made + local'));
  const nested = (list = [1].map((it) => eval('var one = it; one + 1'))) => list + typeof one;
  console.log(nested());
}

function calls() {
  eval('function sloppy() { return this === globalThis } function own() { "use strict"; return this }');
  console.log(sloppy(), own());
  with ({ method() { return this.tag; }, tag: 'with' }) {
    console.log(method(), own(), eval('method()'), eval('own()'));
  }
}

function strict() {
  'use strict';
  eval('var hidden = 1');
  console.log(typeof hidden, attempt(() => eval('undeclared = 1')), eval('typeof this'));
}

class Shape {
  constructor(name) {
    this.name = name;
  }
  describe() {
    return `a ${this.name}`;
  }
}

class Square extends Shape {
  #side = 2;
  area = eval('this.#side ** 2');
  static kind = eval('this.name');
  constructor() {
    eval('super("square")');
    this.isNew = eval('new.target === Square');
  }
  describe() {
    return eval('super.describe() + ` of ${this.#side}`');
  }
  grow() {
    eval('this.#side++; this.area = this.#side ** 2');
    return this;
  }
  static has(it) {
    return eval('#side in it');
  }
}

function indirect() {
  var scope = 'local';
  const other = eval;
  console.log(other('typeof scope'), (0, eval)('typeof scope'), eval('scope'));
  {
    const eval = (code) => `not run: ${code}`;
    console.log(eval('scope'));
  }
  console.log(eval(), eval(5));
}

function* values(n) {
  const got = yield eval('n + 1');
  yield eval('got * 2');
}

with ({ p: 5 }) {
  console.log(eval('p + 1'), eval('p = 6, p'), eval('var fromWith = p'), fromWith);
}
variables(1);
functions.call({ y: 5 }, 1, 2);
strict();
parameters();
calls();
const square = new Square();
console.log(square, square.describe(), square.grow().area, Square.kind, Square.has(square), Square.has({}));
indirect();
const both = values(1);
console.log(both.next().value, both.next(4).value);
console.log(eval('this === module.exports'), eval('typeof require'));
(async () => {
  const slow = Promise.resolve(3);
  console.log(await eval('(async () => (await slow) + 1)()'));
})();

// Inside of a class its name means the class, whatever its variable has.
{
  class Named {
    static read = () => Named;
    static readCode = () => eval('Named');
    itself() {
      return Named;
    }
  }
  const kept = Named;
  Named = null;
  console.log(kept.read() === kept, kept.readCode() === kept, new kept().itself() === kept, Named);
}

// Functions have a `this`, `arguments` and `super` of their own.
({
  method() {
    'use strict';
    console.log(attempt(function () { return eval('super.toString'); }).split(':')[0]);
    console.log(eval('#!\n1'), attempt(() => new (class { field = eval('arguments'); })()).split(':')[0]);
  },
}).method();
console.log(eval('"\ud800a"').charCodeAt(0), eval('/\udfff/').source.charCodeAt(0), eval('"\u{10ffff}"').codePointAt(0));

// The text of a function can be run again.
{
  const methods = {
    async *a() {},
    get b() {
      return 1;
    },
    set c(value) {},
    d() {},
  };
  class Sample {
    static static() {}
    e() {}
  }
  function add(a, b = 2) {
    return a + b;
  }
  const again = (it) => eval(`(${it})`);
  console.log(again(add)(1), again((a) => a * 2)(4), new (again(Sample))().e.name);
  const text = (it) => String(it).replace(/\s+/g, ' ');
  const { get } = Object.getOwnPropertyDescriptor(methods, 'b');
  const { set } = Object.getOwnPropertyDescriptor(methods, 'c');
  console.log([methods.a, get, set, methods.d, Sample.static, Sample.prototype.e].map(text));
  console.log(String(Math.max));
}
