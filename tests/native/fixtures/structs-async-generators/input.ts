// `for await` over async generators whose objects nothing sees.

class Item {
  constructor(readonly name: string, public count = 1) {}
  get text() { return `${this.name}:${this.count}`; }
}

const log: string[] = [];
const note = (text: string) => { log.push(text); };

/** Notes something in each of the next jobs, to compare when code goes on. */
function ticks(label: string, count: number) {
  let promise = Promise.resolve();
  for (let i = 0; i < count; i++) promise = promise.then(() => note(`${label}${i}`));
}

async function* numbers(n: number) {
  for (let i = 0; i < n; i++) { note(`make ${i}`); yield i; }
  note('made');
}

async function* items(names: string[]) {
  try {
    for (const name of names) {
      if (name === 'bad') throw new Error('bad item');
      if (name === 'slow') await null;
      yield new Item(name, name.length);
    }
  } finally {
    note('closing');
    await null;
    note('closed');
  }
}

async function* doubled(names: string[]) {
  for await (const item of items(names)) { item.count *= 2; yield item; yield new Item(`${item.name}!`); }
}

async function* delegating() { yield 'a'; yield* items2(); yield* ['x', 'y']; return 5; }
async function* items2() { yield 'b'; yield 'c'; }
async function* promises() { yield Promise.resolve(1); yield new Promise<number>((resolve) => setTimeout(resolve, 1, 2)); yield Promise.reject(new Error('rejected')); }
async function* stubborn() { try { yield 1; yield 2; } finally { yield 3; note('never'); } }
async function* failing() { try { yield 1; } finally { throw new Error('in finally'); } }
async function* tree(depth: number): AsyncGenerator<Item> {
  if (depth > 0) for await (const it of tree(depth - 1)) yield it;
  yield new Item('level', depth);
  if (depth > 0) for await (const it of tree(depth - 1)) yield it;
}
async function* early() { yield 1; return Promise.resolve(7); }

class Bag {
  constructor(private all: Item[]) {}
  async *[Symbol.asyncIterator]() { for (const it of this.all) yield it; }
  async *sorted(by: (it: Item) => number) { const all = [...this.all].sort((a, b) => by(a) - by(b)); for (const it of all) { await null; yield it; } }
}

async function order() {
  ticks('t', 12);
  for await (const n of numbers(3)) { note(`got ${n}`); if (n === 1) { await null; note('waited'); } }
  note('end');
  ticks('u', 14);
  for await (const it of items(['a', 'slow', 'c'])) { note(it.text); if (it.name === 'slow') break; }
  note('left');
  ticks('v', 9);
  try { for await (const it of items(['a', 'bad'])) note(it.text); } catch (error) { note((error as Error).message); }
  ticks('w', 9);
  try { for await (const it of items(['a', 'b'])) { note(it.text); throw new Error('loop'); } } catch (error) { note((error as Error).message); }
}

async function found(names: string[], length: number) {
  for await (const it of items(names)) if (it.count === length) return it;
  return null;
}

async function nested() {
  let sum = 0;
  outer: for await (const a of numbers(4)) {
    for await (const b of numbers(3)) {
      if (b === 2) continue outer;
      if (a === 3) break outer;
      sum += a * 10 + b;
    }
  }
  return sum;
}

async function others() {
  for await (const it of doubled(['p', 'qq'])) note(it.text);
  for await (const it of delegating()) note(typeof it === 'string' ? it : it);
  try { for await (const it of promises()) note(String(it)); } catch (error) { note((error as Error).message); }
  for await (const it of stubborn()) { note(String(it)); break; }
  try { for await (const it of failing()) { note(String(it)); break; } } catch (error) { note((error as Error).message); }
  let text = '';
  for await (const it of tree(3)) text += it.count;
  note(text);
  for await (const it of early()) note(String(it));
  const bag = new Bag([new Item('z', 3), new Item('y', 1), new Item('x', 2)]);
  for await (const { name, count } of bag) note(name + count);
  for await (const it of bag.sorted((it) => it.count)) note(it.text);
  for await (const [a, b] of pairs()) note(`${a} ${b}`);
  const kept: (() => string)[] = [];
  for await (const it of items(['k', 'll'])) kept.push(() => it.text);
  note(kept.map((it) => it()).join());
  let last: Item | undefined;
  for await (last of items(['one', 'two!'])) ;
  note(last!.text);
}
async function* pairs() { yield [1, 'one'] as const; yield [2, 'two'] as const; }

/** What needs objects for its generators. */
async function* shown(names: string[]) { for (const name of names) yield new Item(name); }
async function objects() {
  const all = shown(['m', 'n']);
  const first = await all.next();
  note((first.value as Item).text);
  for await (const it of all) note((it as Item).text);
  note(String((await all.next()).done));
  const both = await Promise.all([numbers(1).next(), numbers(1).return(4)]);
  note(JSON.stringify(both));
}

export async function main() {
  await order();
  await Promise.all([others(), Promise.resolve()]);
  note((await found(['a', 'bb', 'ccc'], 2))!.text);
  note(String(await found([], 2)));
  note(String(await nested()));
  await objects();
  const both = await Promise.all([nested(), nested()]);
  note(both.join());
  console.log(log.join('\n'));
}
