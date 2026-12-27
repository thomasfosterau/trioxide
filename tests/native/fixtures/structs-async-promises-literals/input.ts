// Promises that programs keep, awaited together in a literal, some of them missing.
interface Row { id: number; name: string }
async function row(id: number, jobs = 0): Promise<Row> { for (let i = 0; i < jobs; i++) await null; if (id < 0) throw new RangeError(`no ${id}`); return { id, name: `row ${id}` }; }
class Cache { #all = new Map<number, Promise<Row>>(); get(id: number): Promise<Row> { let it = this.#all.get(id); if (!it) { it = row(id, id % 3); this.#all.set(id, it); } return it; }
  both(a: number, b: number): Promise<[Row, Row]> { return Promise.all([this.get(a), this.get(b)]); }
  async late(a: number, b: number): Promise<Row[]> { return Promise.all([this.get(a), this.get(b)]); } }
async function count(n: number): Promise<number> { await null; return n; }
export async function main() {
  let jobs = 0, done = false; const tick = (async () => { while (!done) { jobs++; await null; } })();
  const at = (name: string, ...it: unknown[]) => console.log(name, jobs, JSON.stringify(it));
  const c = new Cache();
  const [a, b] = await Promise.all([c.get(1), c.get(2)]); at("two", a.id, b.id, a.name.length);
  const [d, e, f] = await Promise.all([c.get(1), 5, row(3)]); at("mixed", d === a, e, f.name);
  const list = await Promise.all([c.get(4), c.get(4)]); at("same", list[0] === list[1], list.length); list.push(a); at("pushed", list.map((it) => it.id));
  const [g, h] = await c.both(1, 5); at("both", g.id + h.id);
  at("late", (await c.late(7, 8)).map((it) => it.name));
  const n = [count(1), count(2)]; const [x, y] = await Promise.all([n[0]!, n[1]!]); at("numbers", x + y);
  const m = new Map([["a", count(3)]]); const some = await Promise.all([m.get("a"), m.get("b")]); at("missing", some[0], some[1] === undefined);
  const held = { first: null as Promise<Row> | null, second: null as Promise<Row> | null }; held.first = row(8, 2);
  const [k, l] = await Promise.all([held.first, held.second]); at("null", k?.name, l === null);
  const lazy = async () => await held.second; at("lazy", (await lazy()) === null);
  try { await Promise.all([c.get(1), c.get(-1)]); } catch (error) { at("error", String(error)); }
  await Promise.all([c.get(1), c.get(2)]); at("nothing"); done = true; await tick;
}
