// `for await` loops over other things, and over generators that may or may not need objects.

class Row { constructor(public id: number) {} get twice() { return this.id * 2; } }
async function* rows() { yield new Row(1); yield new Row(2); }

export async function main() {
  for await (let r of [new Row(3), Promise.resolve(new Row(4))]) { console.log(r.twice); r = new Row(9); console.log(r.id); }

  const kept = rows();
  for await (let r of kept) { if (r.id === 1) r = new Row(7); console.log(r.twice); }
  for await (let c of 'ab') { c += '!'; console.log(c); }
  for await (let r of rows()) { r = new Row(r.id + 1); console.log(r.twice); }
  const pick = Math.random() < 2 ? rows : rows;
  for await (let r of pick()) { r = r.id > 1 ? new Row(50) : r; console.log(r.twice); }
  class Source { async *[Symbol.asyncIterator]() { yield new Row(11); } }
  class Other extends Source { async *[Symbol.asyncIterator]() { yield* new Source(); yield new Row(12); } }
  for (const s of [new Source(), new Other()]) for await (const r of s) console.log(r.twice);
  class Then { constructor(public n: number) {} then(f: (n: number) => void) { f(this.n); } }
  async function* thens() { yield new Then(4); }
  for await (const t of thens()) console.log(t);
  function* sync() { yield Promise.resolve(new Row(5)); yield new Row(6); }
  for await (const r of sync()) console.log((r as Row).twice);
  async function* listed(): AsyncGenerator<unknown> { const all = [new Then(5), new Then(6)]; yield* all; }
  for await (const t of listed()) console.log(t);
  async function* either(own: boolean) { yield* own ? rows() : [new Row(8)]; }
  for (const own of [true, false]) for await (const r of either(own)) console.log(r.twice);
}
