// Code that the program only gets while it runs: functions made of strings, and `eval` that isn't
// called directly, which runs in the global scope.

const evaluate = eval;

function attempt(source: string): unknown {
  try {
    return evaluate(source);
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
}

function functions() {
  const add = new Function('a', 'b', 'return a + b');
  console.log(add(1, 2), add.name, add.length, add.toString());
  console.log(Function('a, b = 2', '...rest', 'return a + b + rest.length')(1, undefined, 3, 4));
  const render = new Function('data', 'let out = ""; for (const { name, n = 0 } of data) out += `<b>${name}</b>${n}`; return out');
  console.log(render([{ name: 'x', n: 1 }, { name: 'y' }]));
  const Point = new Function('x', 'this.x = x') as unknown as new (x: number) => { x: number };
  console.log(new Point(4).x, new Point(1) instanceof Point);
  const map = new Function('list', 'f', 'return list.map(f)');
  console.log(map([1, 2, 3], (x: number) => x * 2));
}

function scripts() {
  console.log(attempt('var fromEval = 1; function twice(x) { return x * 2 } fromEval + twice(4)'));
  console.log((globalThis as any).twice(21), 'fromEval' in globalThis);
  console.log(attempt('typeof attempt'), attempt('this === globalThis'));
  console.log(attempt('delete globalThis.fromEval && typeof fromEval'));
  console.log(attempt('"use strict"; var hidden = 1; typeof hidden'), 'hidden' in globalThis);
  console.log(attempt('missing.x'), attempt('null.x'), attempt('const c = 1; c++'));
  console.log(attempt('outer: for (var i = 0; ; i++) { for (;;) { if (i > 2) break outer; continue outer } } i'));
  console.log(attempt('try { throw 1 } catch (e) { e + 1 } finally { 5 }'));
  console.log(attempt('with ({ a: 1, b: 2 }) { a + b }'));
  delete (globalThis as any).twice;
}

function classes() {
  const { Dog, log } = attempt(`(() => {
    const log = [];
    class Animal {
      #name;
      static count = 0;
      constructor(name) { this.#name = name; Animal.count++ }
      get name() { return this.#name }
      speak() { return this.name + ' makes a sound' }
    }
    class Dog extends Animal {
      tricks = [];
      static { log.push('made ' + this.name) }
      speak() { return super.speak().replace('a sound', 'woof') }
      *[Symbol.iterator]() { yield* this.tricks }
    }
    return { Dog, log };
  })()`) as any;
  const dog = new Dog('Rex');
  dog.tricks.push('sit', 'roll');
  console.log(dog.speak(), [...dog], Dog.count, log, dog);
  class Puppy extends Dog {
    speak() {
      return `${super.speak()}!`;
    }
  }
  console.log(new Puppy('Bit').speak());
}

async function suspended() {
  const AsyncFunction = (async () => {}).constructor as FunctionConstructor;
  const GeneratorFunction = Object.getPrototypeOf(function* () {}).constructor;
  const wait = new AsyncFunction('list', 'let sum = 0; for await (const x of list) sum += x; return sum');
  console.log(await wait([1, Promise.resolve(2), 3]));
  await new AsyncFunction('throw new RangeError("no")')().catch((error: Error) => console.log(error.message));
  const numbers = new GeneratorFunction('n', 'try { while (n--) yield n } finally { yield "end" }');
  for (const n of numbers(3)) {
    console.log(n);
    if (n === 1) break;
  }
  console.log([...numbers(2)]);
}

function garbage() {
  const make = new Function('n', 'const self = { n, get: () => self.n }; return self');
  let sum = 0;
  for (let i = 0; i < 200; i++) sum += make(i).get();
  console.log(sum);
}

// Code that runs often remembers where the properties are that it reads and assigns.
function often() {
  const read = new Function('it', 'return [it.value, it["value"], it["0"], it?.other]');
  const write = new Function('it', 'value', '"use strict"; it.value = value; it["text"] = value; return it');
  const sloppy = new Function('it', 'value', 'it.value = value; return it.value');
  const base = { value: 'inherited', other: 1 };
  const kinds: any[] = [
    { value: 1 },
    { 0: 'zero', value: 2 },
    Object.create(base),
    { get value(): any { return 'got'; }, set value(it: any) { log.push(it); } },
    'text',
    ['first'],
    Object.freeze({ value: 'frozen', text: 'too' }),
  ];
  const log: unknown[] = [];
  for (let round = 0; round < 30; round++) {
    const results: string[] = [];
    for (const it of kinds) {
      results.push(JSON.stringify(read(it)));
      for (const assign of [write, sloppy]) {
        try {
          results.push(JSON.stringify(assign(it, round)));
        } catch (error) {
          results.push((error as Error).message);
        }
      }
      if (round % 5 === 4 && it !== kinds[4] && Object.isExtensible(it)) delete it.value;
    }
    base.other = round;
    if (round % 6 === 0) console.log(round, results.join(' '));
  }
  console.log(log.length);
  for (let i = 0; i < 12; i++) {
    for (const nothing of [null, undefined]) {
      try {
        (i % 2 ? read : write)(nothing, i);
      } catch (error) {
        if (i > 9) console.log((error as Error).message);
      }
    }
  }

  const make = new Function('a', 'b', `
    return [{ a, b }, { a, b: 1, a: b }, { b, 1: a, a }, { 'x y': a, "b": b }, { __proto__: a, b }, { a, ...b }, {},
      { a: function () {}, b: () => {}, c: class {} }];
  `);
  for (let i = 0; i < 3; i++) console.log(make({ i }, { i: -i }), Object.keys(make(1, 2)[2]), make(1, 2)[7].a.name);
  // The value of a property can be the object that the last one made.
  let last: any;
  for (let i = 0; i < 5; i++) last = make(last, i)[0];
  console.log(JSON.stringify(last));

  const loops = new Function(`
    const kept = [];
    for (let i = 0; i < 3; i++) kept.push(() => i);
    for (let i = 0, get = () => i; i < 3; i++) kept.push(get);
    for (let i = 0; i < 2; i++) for (let j = 0; j < 2; j++) kept.push({ sum() { return i * 10 + j } }.sum);
    let sum = 0;
    for (let i = 0; i < 4; i++) { if (i === 1) continue; for (let j = i; j < 4; j++) { if (j === 3) break; sum += i * j; } }
    for (let i = 0; i < 2; i++) kept.push(eval('() => i'));
    for (let i = 0; i < 2; i++) { const it = class { static i = i; static get() { return i } }; kept.push(it.get); }
    for (let i = 0; kept.length < 20; kept.push(() => i), i++);
    return [sum, ...kept.map((it) => it())];
  `);
  console.log(loops().join());
  const counters = new Function(`
    let text = '4', big = 1n; const it = { a: 1, get b() { return 'x' } };
    text++; big--; it.a++; it['a']--; (it.a)++; it.b++;
    const kept = [text++, it.a--, big++, --text];
    let i = 0;
    for (i++; i < 5; i++, text++);
    return [text, big, it.a, it.b, i, ...kept];
  `);
  console.log(counters());
  try {
    new Function('const fixed = 1; fixed++')();
  } catch (error) {
    console.log((error as Error).message);
  }
  const callee = new Function('it', 'a', 'return [it.f(a, it.f(1, 2)), it["f"](...[a, 3]), (0, it.f)(a, 4), it.g?.(a), new it.F(a).a]');
  for (let i = 0; i < 12; i++) {
    const it = { f(a: unknown, b: unknown) { return [this === it, a, b]; }, F: function (this: any, a: number) { this.a = a; } };
    if (i > 10) console.log(JSON.stringify(callee(it, i)));
  }
  try {
    new Function('it', 'const a = [1, it.missing(2)]; return a')({});
  } catch (error) {
    console.log((error as Error).message);
  }
}

export async function main() {
  often();
  functions();
  scripts();
  classes();
  await suspended();
  garbage();
}
