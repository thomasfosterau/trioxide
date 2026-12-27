// `yield*` of generators, lists and collections: the order of jobs, what is passed on, and how it ends.

const log: string[] = [];
const note = (s: string) => { log.push(s); };
function ticks(label: string, count: number) { let p = Promise.resolve(); for (let i = 0; i < count; i++) p = p.then(() => note(`${label}${i}`)); }
class Item { constructor(readonly name: string) {} }
async function* leaf(names: string[]) { try { for (const name of names) { if (name === 'bad') throw new Error('bad'); yield new Item(name); } } finally { note('leaf done'); await null; } return names.length; }
async function* list() { yield* [1, 2]; note('between'); yield* [Promise.resolve(3), 4]; }
async function* rejecting() { try { yield* [1, Promise.reject(new Error('no')), 3]; } finally { note('fin'); } }
async function* through() { const n = yield* leaf(['a', 'b']); note(`returned ${n}`); yield new Item('own'); yield* leaf(['c']); }
async function* deep(n: number): AsyncGenerator<Item> { if (n > 0) yield* deep(n - 1); yield new Item(`d${n}`); if (n > 0) yield* deep(n - 1); }
async function* items() { const page = [new Item('p'), new Item('q')]; yield* page; yield* page.map((it) => new Item(it.name + '2')); }
async function* others() { yield* new Set(['s', 't']); yield* 'uv'; yield* (function* () { try { yield 'w'; yield 'x'; } finally { note('sync closed'); } })(); }
class Tree { constructor(readonly name: string, readonly kids: Tree[] = []) {} async *walk(): AsyncGenerator<Tree> { yield this; for (const kid of this.kids) yield* kid.walk(); } }
async function part(label: string, run: () => Promise<void>) { note(`-- ${label}`); ticks(label, 24); try { await run(); } catch (e) { note(`caught ${(e as Error).message}`); } note(`end ${label}`); await new Promise((r) => setTimeout(r, 1)); }

async function* keyed() { const seen = new Map([['k', new Item('m')], ['l', new Item('n')]]); yield* seen.values(); yield* new Set([new Item('o')]); for (const [key] of seen) yield new Item(key); }
async function* entries() { yield* new Map([['x', 1]]); yield* Object.values({ a: 2, b: 3 }); }
async function* growing() { const all = [new Item('1')]; let count = 0; const add = () => { if (count++ < 2) all.push(new Item(`${all.length + 1}`)); }; const loop = (async () => { for (let i = 0; i < 9; i++) { await null; add(); } })(); yield* all; await loop; }
async function* odd(): AsyncGenerator<any> {
  const own: any = [1, 2]; own[Symbol.asyncIterator] = async function* () { yield 'own'; }; yield* own;
  const other: any = [1, 2]; other[Symbol.iterator] = function* () { yield 'other'; }; yield* other;
  const holes: any = [1, 2, 3]; delete holes[1]; yield* holes;
  const getter: any = [1, 2]; Object.defineProperty(getter, 1, { get() { throw new Error('getter'); } }); yield* getter;
}
async function* none(): AsyncGenerator<any> { const it: any = undefined; yield* it; }
async function* number(): AsyncGenerator<any> { const it: any = 3; yield* it; }
async function* stubborn() { try { yield new Item('s1'); } finally { yield new Item('s2'); note('stubborn done'); } }
async function* overStubborn() { try { yield* stubborn(); } finally { note('outer done'); } }
async function* failing() { try { yield new Item('f'); } finally { throw new Error('closing'); } }
async function* overFailing() { yield* failing(); }
async function* late() { yield* (await Promise.resolve([new Item('late')])); return 1; }
function* sync() { const all = [new Item('y1'), new Item('y2')]; try { yield* all; } finally { note('sync fin'); } yield* all.map((it) => new Item(it.name + '!')); }
function* syncAny(): Generator<any> { const all = [1, 2, 3]; const got: unknown = yield* all; note(String(got)); }
function* both() { const all = [new Item('b')]; yield* all; yield* sync(); }

async function run() {
  await part('list', async () => { for await (const x of list()) note(String(x)); });
  await part('rej', async () => { for await (const x of rejecting()) note(String(x)); });
  await part('thr', async () => { for await (const x of through()) note(x.name); });
  await part('brk', async () => { for await (const x of through()) { note(x.name); break; } });
  await part('lbr', async () => { for await (const x of list()) { note(String(x)); if (x === 3) break; } });
  await part('lb1', async () => { for await (const x of list()) { note(String(x)); break; } });
  await part('deep', async () => { let s = ''; for await (const x of deep(3)) s += x.name; note(s); });
  await part('items', async () => { for await (const x of items()) note(x.name); });
  await part('oth', async () => { for await (const x of others()) { note(x); if (x === 'w') break; } });
  await part('tree', async () => { for await (const x of new Tree('r', [new Tree('a', [new Tree('b')]), new Tree('c')]).walk()) note(x.name); });
  await part('bad', async () => { async function* g() { try { yield* leaf(['a', 'bad']); } catch (e) { note((e as Error).message); yield new Item('after'); } } for await (const x of g()) note(x.name); });
  await part('man', async () => { const g = list(); note(JSON.stringify([await g.next(), await g.return(9 as any), await g.next()])); const h = list(); await h.next(); try { await h.throw(new Error('thrown')); } catch { note('threw'); } });
  await part('man2', async () => { async function* o() { try { return yield* leaf(['x', 'y']); } catch (e) { note('in ' + (e as Error).message); } } const g = o(); note(JSON.stringify([await g.next(), await g.throw(new Error('t')), await g.next()])); const h = o(); await h.next(); note(JSON.stringify(await h.return(5))); });
  await part('key', async () => { for await (const x of keyed()) note(x.name); for await (const x of entries()) note(String(x)); });
  await part('grow', async () => { for await (const x of growing()) note(x.name); });
  await part('odd', async () => { for await (const x of odd()) note(String(x)); });
  await part('none', async () => { try { for await (const x of none()) note(String(x)); } catch (e) { note((e as Error).name); } });
  await part('num', async () => { try { for await (const x of number()) note(String(x)); } catch (e) { note((e as Error).name); } });
  await part('stub', async () => { for await (const x of overStubborn()) { note(x.name); break; } });
  await part('fail', async () => { for await (const x of overFailing()) { note(x.name); break; } });
  await part('late', async () => { for await (const x of late()) note(x.name); });
  await part('sync', async () => { for (const x of both()) note(x.name); for (const x of sync()) { note(x.name); break; } note([...sync()].map((it) => it.name).join()); });
  await part('syna', async () => { const g = syncAny(); g.next(); note(JSON.stringify([g.return(4 as any), g.next()])); const h = syncAny(); h.next(); try { h.throw(new Error('x')); } catch { note('threw'); } note([...syncAny()].join()); });
  await Promise.all([part('p1', async () => { for await (const x of deep(2)) note(x.name); }), part('p2', async () => { for await (const x of items()) note(x.name); })]);
}

export async function main() {
  await run();
  console.log(log.join('\n'));
}
