// Loops over generators that need no object: how they end, go on and are nested.
import { shared } from "./shared.js";
const log = (...xs: unknown[]) => console.log(...xs);
function* range(from: number, to: number) {
  try { for (let i = from; i < to; i++) yield i; } finally { log("end", from); }
}
function* stubborn() { try { yield 1; yield 2; } finally { yield 3; log("after 3"); } }
function* failing(at: number) { yield 0; if (at > 0) throw new Error("failed " + at); yield 1; }
function* closingFails() { try { yield 1; } finally { throw new Error("in finally"); } }
function* returnsInFinally(): Generator<number, string> { try { yield 1; } finally { return "own"; } }
type Tree = { value: number; left?: Tree; right?: Tree };
function* walk(tree?: Tree): Generator<number> { if (tree) { yield* walk(tree.left); yield tree.value; yield* walk(tree.right); } }
function* walkLoop(tree?: Tree): Generator<number> { if (tree) { for (const x of walkLoop(tree.left)) yield x; yield tree.value; for (const x of walkLoop(tree.right)) yield x; } }
function* depth(n: number): Generator<number> { let sum = 0; if (n > 0) for (const x of depth(n - 1)) sum += x; yield sum + 1; }
function* even(n: number): Generator<string> { yield "even " + n; if (n > 0) yield* odd(n - 1); }
function* odd(n: number): Generator<string> { yield "odd " + n; if (n > 0) yield* even(n - 1); }
function* answer(name: string): Generator<string, string, string> { const a = yield name + "?"; log("got", a); return a + "!"; }
function* conversation(): Generator<string, string, string> { const a = yield* answer("one"); const b = yield* answer("two"); return a + b; }
function* throwing(): Generator<number, void> { try { yield 1; } catch (e) { log("caught", (e as Error).message); yield 2; } }
function* outerThrowing(): Generator<number, void> { yield* throwing(); yield 3; }
function* outerReturning(): Generator<number, string> { try { const x = yield* returnsInFinally(); log("goes on", x); yield 7; return x; } finally { log("outer finally"); yield* range(0, 0); yield* range(5, 6); } }
class Tags { constructor(readonly names: string[]) {} *[Symbol.iterator]() { for (const x of this.names) yield "#" + x; } *entries(): Generator<[number, string]> { let i = 0; for (const x of this) yield [i++, x]; } }
class Pages { constructor(readonly parts: Tags[]) {} *[Symbol.iterator](): Generator<string> { for (const it of this.parts) yield* it; } }
function first(): number { for (const x of range(3, 9)) { if (x > 3) return x; } return -1; }
function attempt(f: () => unknown) { try { log("ok", f()); } catch (e) { log("error", (e as Error).message); } }
async function slow() { for (const x of range(0, 3)) { await null; log("slow", x); if (x === 1) break; } for (const x of range(20, 22)) { try { await Promise.reject(new Error("no")); } catch { log("rejected", x); } } }
async function abandoned() { for (const x of range(100, 103)) { log("waits", x); await new Promise(() => {}); } }
async function throwsOut() { for (const x of range(200, 203)) { await null; throw new Error("out " + x); } }
function* lazily() { for (const x of range(30, 33)) yield x * 2; }
function* labelled() { outer: for (const x of range(0, 3)) { for (const y of range(10, 13)) { if (y === 11) continue outer; if (x === 2) break outer; yield x * 100 + y; } } }
function* spreading(n: number): Generator<number> { if (n > 0) { const all = [...spreading(n - 1)]; yield all.length; yield* all; } yield n; }
function* patterns() { for (const [i, { name = "none", tags: [first, ...more] }] of pairs()) yield [i, name, first, more]; }
function* pairs(): Generator<[number, { name?: string; tags: string[] }]> { yield [1, { name: "a", tags: ["p", "q"] }]; yield [2, { tags: [] }]; }
export function main() {
  for (const x of range(0, 2)) log(x);
  for (const x of stubborn()) { log(x); break; }
  for (const x of stubborn()) log(x);
  attempt(() => { for (const x of failing(1)) log(x); });
  attempt(() => { for (const x of failing(0)) log(x); return "done"; });
  attempt(() => { for (const x of closingFails()) { log(x); break; } });
  attempt(() => { for (const x of closingFails()) { log(x); throw new Error("body"); } });
  attempt(() => { for (const x of closingFails()) { return x; } });
  attempt(() => { for (const x of returnsInFinally()) { return x; } });
  attempt(first);
  const tree: Tree = { value: 4, left: { value: 2, left: { value: 1 }, right: { value: 3 } }, right: { value: 5 } };
  let found = 0; for (const x of walk(tree)) { found = found * 10 + x; if (x === 4) break; } log(found);
  for (const x of walkLoop(tree)) { found = found * 10 + x; } log(found);
  for (const x of depth(50)) log(x);
  for (const x of even(4)) log(x);
  attempt(() => { let n = 0; for (const x of depth(1e6)) n += x; return n; });
  const talk = conversation(); log(talk.next("ignored"), talk.next("a"), talk.next("b"), talk.next("c"));
  const early = conversation(); early.next(); log(early.return("bye"), early.next());
  const t = outerThrowing(); log(t.next(), t.throw(new Error("thrown")), t.next(), t.next());
  const r = outerReturning(); log(r.next(), r.return("asked"), r.next(), r.next());
  const s = outerReturning(); log(s.next(), s.next(), s.next(), s.next(), s.next());
  const tags = new Tags(["a", "b"]); for (const x of tags) log(x);
  for (const [i, x] of tags.entries()) log(i, x);
  for (const x of new Pages([tags, new Tags(["c"])])) log(x);
  const lazy = lazily(); log(lazy.next().value, lazy.return(undefined));
  const dropped = lazily(); dropped.next();
  for (const x of labelled()) log(x);
  log([...range(1, 4)], Math.max(...range(1, 4)), Array.from(range(4, 6)));
  const [a, b] = range(7, 20); log(a, b);
  log([...new Tags(["x", "y"])], [0, ...walk({ value: 9 }), 1], Array.from(new Pages([new Tags(["z"])])), Array.from(failing(0)).length);
  attempt(() => [...failing(2)]); attempt(() => log(...failing(3))); attempt(() => Array.from(closingFails()));
  log(...spreading(4), String.fromCharCode(...range(65, 70)));
  for (const x of patterns()) log(x);
  for (const x of shared(2)) log(x);
  log([...shared(1)]);
  slow().then(() => { log("slow done"); return throwsOut(); }).catch((e) => log(e.message));
  abandoned();
}
