// Generators whose code calls the body of the loop that goes through them: how loops are left, what the
// body can change meanwhile, and generators that also need a coroutine.
const log = (...xs: unknown[]) => console.log(...xs);
class Item { constructor(public id: number, public next: Item | null = null) {} }
class Chain {
  head: Item | null = null;
  add(id: number) { this.head = new Item(id, this.head); return this; }
  *[Symbol.iterator](): Generator<Item> { let at = this.head; while (at) { yield at; at = at.next; } }
  *ids(): Generator<number> { for (const item of this) yield item.id; }
  *pairs(): Generator<[number, Item]> { let i = 0; for (const item of this) yield [i++, item]; }
}
class Branch {
  constructor(readonly name: string, readonly children: Branch[] = []) {}
  *walk(depth = 0): Generator<Branch> { yield this; for (const it of this.children) yield* it.walk(depth + 1); }
  *names(): Generator<string> { try { yield this.name; for (const it of this.children) yield* it.names(); } finally { log("left", this.name); } }
}
function* range(from: number, to: number, step = 1): Generator<number> { for (let i = from; i < to; i += step) yield i; }
function* closing(name: string): Generator<number> { try { yield 1; yield 2; } finally { log("closed", name); } }
function* closingFails(): Generator<number> { try { yield 1; yield 2; } finally { throw new Error("in finally"); } }
function* catching(): Generator<number> { try { yield 1; yield 2; } catch (e) { log("never", e); } }
function* failing(): Generator<number> { yield 1; throw new Error("own"); }
function* goesOn(): Generator<number> { for (const x of range(0, 3)) { try { yield x; } finally { continue; } } }
function* yieldsLast(): Generator<number> { try { yield 1; } finally { yield 2; log("after 2"); } }
function* result(): Generator<number, string> { yield 1; return "result"; }
function* usesResult(): Generator<number, void> { const it = yield* result(); log("goes on with", it); yield it.length; }
function* early(n: number): Generator<number> { for (const x of range(0, 10)) { if (x === n) return; yield x; } log("not early"); }
function* permutations(items: number[]): Generator<number[]> {
  if (items.length <= 1) { yield items; return; }
  for (let i = 0; i < items.length; i++)
    for (const rest of permutations([...items.slice(0, i), ...items.slice(i + 1)])) yield [items[i], ...rest];
}
function* helped(items: number[]): Generator<number> {
  function twice(x: number) { return x * 2; }
  const more = (x: number) => twice(x) + 1;
  for (const x of items) yield more(x);
}
function* lists(items: Item[], ids: Set<number>): Generator<number> { yield* ids; for (const it of items) yield it.id; yield* [7, 8]; }
function* deep(n: number): Generator<number> { if (n > 0) yield* deep(n - 1); yield n; }
function* texts(text: string): Generator<string> { for (const word of text.split(" ")) if (word) yield word; }
function* mixed(n: number): Generator<number | string> { yield* range(0, n); yield "text"; yield* texts("a b"); }
function* maybe(items: number[], at: number[]): Generator<number | undefined> { for (const i of at) yield items[i]; yield; yield -0; yield NaN; }
function* flags(n: number): Generator<boolean> { for (const x of range(0, n)) yield x % 2 === 0; }
function* first(at: number): Generator<number> { yield 1.5; if (at > 0) yield* second(at - 1); }
function* second(at: number): Generator<number> { yield 2; if (at > 0) yield* first(at - 1); }
function* defaults(text = "abc", n = 2, on = true): Generator<string> { if (on) for (let i = 0; i < n; i++) yield text[i]; }
function attempt(name: string, f: () => unknown) { try { log(name, f()); } catch (e) { log(name, "error", (e as Error).message); } }
function find(to: number) { for (const x of range(0, 100)) { for (const y of closing("inner " + x)) { if (x * y === to) return [x, y]; } } return null; }
function labelled() {
  const seen: number[] = [];
  outer: for (const x of range(0, 5)) {
    for (const y of range(0, 5)) {
      if (y === 1) continue;
      if (y === 3) continue outer;
      if (x === 3) break outer;
      seen.push(x * 10 + y);
    }
  }
  return seen.join();
}
async function waits() {
  let sum = 0;
  for (const x of range(0, 4)) { await null; sum += x; }
  for (const x of range(0, 4)) sum += x;
  for (const it of new Chain().add(1).add(2)) { sum += it.id; await null; }
  for (const it of new Chain().add(1).add(2)) sum += it.id;
  return sum;
}
export async function main() {
  const chain = new Chain().add(1).add(2).add(3);
  for (const it of chain) { log(it.id); if (it.id === 2) break; }
  // The body changes what the generator goes through, and the variables with its arguments.
  for (const it of chain) { if (it.id === 2 && it.next) it.next = new Item(9, it.next); log("item", it.id); }
  let current = chain; let n = 3;
  for (const it of current) { current = new Chain().add(100); log(it.id, current.head!.id); }
  for (const x of range(0, n)) { n += 5; log(x, n); }
  let text = "one two  three"; for (const word of texts(text)) { text += "!"; log(word, text); }
  for (const [i, it] of chain.pairs()) log(i, it.id);
  log([...chain.ids()], Array.from(chain.ids()), Math.max(...chain.ids()), [...chain].length);
  const tree = new Branch("a", [new Branch("b", [new Branch("c")]), new Branch("d")]);
  for (const it of tree.walk()) { log(it.name); if (it.name === "c") break; }
  for (const it of tree.names()) { log(it); if (it === "c") break; }
  log([...tree.names()].join());
  attempt("break", () => { for (const x of closing("break")) { if (x) break; } return "done"; });
  attempt("throw", () => { for (const x of closing("throw")) throw new Error("body " + x); });
  attempt("both", () => { for (const x of closingFails()) throw new Error("body " + x); });
  attempt("finally", () => { for (const x of closingFails()) if (x) break; });
  attempt("return", () => { for (const x of closingFails()) return x; });
  attempt("catching", () => { for (const x of catching()) throw new Error("not for it " + x); });
  attempt("failing", () => { let sum = 0; try { for (const x of failing()) sum += x; } finally { log("sum", sum); } });
  attempt("goes on", () => { const seen = []; for (const x of goesOn()) { seen.push(x); if (x === 1) break; } return seen; });
  attempt("last", () => { const seen = []; for (const x of yieldsLast()) { seen.push(x); break; } return seen; });
  attempt("find", () => find(6));
  for (const x of usesResult()) log(x);
  for (const x of usesResult()) { log(x); break; }
  log([...early(3)], [...early(20)].length, labelled());
  log([...permutations([1, 2, 3])].map((it) => it.join("")).join(" "));
  for (const it of permutations([1, 2, 3])) if (it[0] === 2) { log(it); break; }
  log([...helped([1, 2])]); for (const x of helped([3])) log(x);
  for (const x of lists([new Item(4)], new Set([5, 6]))) { if (x === 8) break; log(x); }
  let count = 0; for (const x of deep(200)) count += x; log(count);
  attempt("too deep", () => { let sum = 0; for (const x of deep(1e6)) sum += x; return sum; });
  for (const x of mixed(2)) log(typeof x, x);
  for (const x of maybe([5, 6], [1, 4])) log(x, Object.is(x, -0)); log([...maybe([1], [0, 1])]);
  for (const x of flags(3)) log(x); log([...first(3)], [...defaults()], [...defaults("xy", 3)], [...defaults(undefined, 1)], [...defaults("z", 1, false)]);
  for (const x of texts("p q")) log(x.toUpperCase());
  // The same generators as objects.
  const it = range(0, 3); log(it.next(), it.return(5), it.next());
  const ids = chain.ids(); log(ids.next().value, [...ids]);
  const [a, , b] = range(5, 20, 5); log(a, b);
  const functions: (() => number)[] = [];
  for (const x of range(0, 3)) functions.push(() => x * 10); log(functions.map((f) => f()));
  log(await waits());
}
