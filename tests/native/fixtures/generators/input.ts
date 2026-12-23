// Generators and iterators: every way to resume, delegation, closing, infinite sequences, helpers.

function* basics(): Generator<number, string, string> {
  const got = yield 1;
  console.log("got", got);
  try {
    const more = yield 2;
    console.log("more", more);
  } catch (error) {
    console.log("caught", error);
    yield 99;
  } finally {
    console.log("finally");
  }
  return "done";
}
function* outer(): Generator<any, any, any> {
  const result = yield* inner();
  yield result;
  yield* [10, 20];
  yield* "hi";
}
function* inner() {
  try {
    const x: string = yield "a";
    yield x + "!";
  } catch (e) {
    yield `inner caught ${e}`;
  } finally {
    yield "cleanup";
  }
  return "inner result";
}
function* naturals() {
  for (let n = 0; ; n++) yield n;
}
function* fibonacci(): Generator<number> {
  let [a, b] = [0, 1];
  while (true) { yield a; [a, b] = [b, a + b]; }
}
class Tree<T> {
  constructor(public value: T, public left?: Tree<T>, public right?: Tree<T>) {}
  *[Symbol.iterator](): Generator<T> {
    if (this.left) yield* this.left;
    yield this.value;
    if (this.right) yield* this.right;
  }
}
const manual = {
  from: 1, to: 3,
  [Symbol.iterator]() {
    let at = this.from; const to = this.to;
    return { next: () => (at <= to ? { value: at++, done: false } : { value: undefined, done: true }), return() { console.log("returned"); return {}; } };
  },
};

export function main() {
  let g = basics();
  console.log(g.next("ignored"), g.next("one"), g.next("two"), g.next());
  g = basics();
  g.next(); g.next();
  console.log(g.throw("oops"), g.next(), g.next());
  g = basics();
  g.next(); g.next("x");
  console.log(g.return("early"), g.next());
  g = basics();
  console.log(g.return("unstarted"), g.next());
  try { basics().throw(new Error("before start")); } catch (e) { console.log((e as Error).message); }
  console.log([...outer()]);
  let o = outer();
  console.log(o.next(), o.next("X"), o.throw("E"), o.next(), o.next());
  o = outer();
  console.log(o.next(), o.return("R"), o.next());
  for (const n of naturals()) { if (n > 3) break; console.log(n); }
  console.log(fibonacci().filter((x) => x % 2 === 0).map((x) => x * 10).drop(1).take(4).toArray());
  console.log([...new Tree(4, new Tree(2, new Tree(1)), new Tree(6))]);
  console.log([...manual], Math.max(...manual), Array.from(manual, (x) => x * 2), new Set(manual));
  for (const x of manual) { if (x === 2) break; }
  const [only] = manual;
  console.log(only, Object.prototype.toString.call(g), g[Symbol.iterator]() === g, typeof g.next);
  const running: any = (function* () { try { running.next(); } catch (e) { yield (e as Error).message; } })();
  console.log(running.next());
  console.log(naturals().some((x) => x > 5), naturals().take(5).reduce((a, b) => a + b), naturals().flatMap((x) => [x, x]).take(5).toArray());
  const lazy = (function* () { console.log("started"); yield 1; })();
  console.log("created"); lazy.next();
  const entries = new Map([["a", 1]]).entries();
  console.log(entries.next(), entries.next(), [..."ab"].entries().toArray(), entries);
  const args = (function* (...a: number[]) { yield arguments.length; yield* a; yield this as any; }).call("self" as any, 1, 2);
  console.log([...args]);
  const gen = function* () {};
  console.log(gen.constructor.name, Object.getPrototypeOf(gen()) === gen.prototype, gen());
}
