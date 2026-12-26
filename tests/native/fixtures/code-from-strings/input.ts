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

export async function main() {
  functions();
  scripts();
  classes();
  await suspended();
  garbage();
}
