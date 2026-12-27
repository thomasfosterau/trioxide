// Lists of promises that programs keep and await together, and those that `Promise.resolve` gives.
const log = (...it: unknown[]): void => console.log(...it);
interface Row { id: number; name: string }
async function slowRow(id: number, jobs: number): Promise<Row> {
  for (let i = 0; i < jobs; i++) await null;
  if (id < 0) throw new RangeError(`no row ${id}`);
  return { id, name: `slow ${id}` };
}
async function count(it: number, jobs = 0): Promise<number> {
  for (let i = 0; i < jobs; i++) await null;
  if (it < 0) throw new RangeError(`count ${it}`);
  return it * 2;
}
async function timed(name: string, work: () => Promise<unknown>): Promise<void> {
  let jobs = 0;
  let isDone = false;
  const ticking = (async () => { while (!isDone && jobs < 60) { jobs++; await null; } })();
  let result: unknown;
  try { result = await work(); } catch (error) { result = String(error); }
  isDone = true;
  log(name, jobs, JSON.stringify(result));
  await ticking;
}
class Loader {
  #loading = new Map<string, Promise<number>>();
  #known = new Map<string, number>();
  load(key: string): Promise<number> {
    const known = this.#known.get(key);
    if (known !== undefined) return Promise.resolve(known);
    let it = this.#loading.get(key);
    if (!it) { it = this.fetch(key); this.#loading.set(key, it); }
    return it;
  }
  private async fetch(key: string): Promise<number> {
    await null;
    this.#known.set(key, key.length);
    this.#loading.delete(key);
    return key.length;
  }
}
type Step = (it: number) => Promise<number>;
class Service {
  ready: Promise<void> | undefined;
  state = 0;
  start(): Promise<void> { return (this.ready ??= this.connect()); }
  async connect(): Promise<void> { await null; await null; this.state++; }
  async use(): Promise<number> { await this.start(); return this.state; }
}
async function all(jobs: number): Promise<Row[]> {
  const list: Promise<Row>[] = [];
  for (let i = 0; i < 4; i++) list.push(slowRow(i, (i * jobs) % 3));
  const rows = await Promise.all(list);
  rows.push({ id: 9, name: "more" });
  return rows;
}
async function failing(): Promise<number> {
  const list: Promise<number>[] = [];
  for (let i = 0; i < 4; i++) list.push(count(i === 2 ? -1 : i, 4 - i));
  const all = await Promise.all(list);
  return all.reduce((a, b) => a + b, 0);
}
async function iterated(): Promise<string> {
  const list: Promise<Row>[] = [slowRow(1, 3), slowRow(2, 1)];
  let text = "";
  for await (const it of list) text += it.name;
  return text;
}
async function twice(): Promise<number> {
  const list = [count(1), count(2, 2)];
  const a = await Promise.all(list);
  list.push(count(4, 1));
  const b = await Promise.all(list);
  return a.length * 10 + b.length + b[2]!;
}
function resolved(it: number): Promise<number> { return it > 1 ? Promise.resolve(it) : count(it, 1); }
function none(it: boolean): Promise<void> { return it ? Promise.resolve() : wait(2); }
async function wait(jobs: number): Promise<void> { for (let i = 0; i < jobs; i++) await null; }
async function inOrder(tasks: Array<() => Promise<number>>, limit: number): Promise<number[]> {
  const results: number[] = [];
  const running: Promise<void>[] = [];
  let next = 0;
  const run = async (): Promise<void> => { while (next < tasks.length) { const at = next++; results[at] = await tasks[at]!(); } };
  for (let i = 0; i < limit; i++) running.push(run());
  await Promise.all(running);
  return results;
}
export async function main(): Promise<void> {
  const loader = new Loader();
  await timed("load", async () => [await loader.load("one"), await loader.load("one")]);
  await timed("together", async () => { const [a, b] = [loader.load("three"), loader.load("three")]; return [a === b, await a, await b]; });
  const service = new Service();
  await timed("service", async () => { const a = service.use(); const b = service.use(); return [await a, await b]; });
  await timed("service again", () => service.use());
  for (const jobs of [0, 1, 2]) await timed(`all ${jobs}`, () => all(jobs));
  // A list of promises with objects, whose own promise only an `await` uses, later.
  await timed("held", async () => {
    const ask = async (it: number): Promise<string> => { await null; return `${it}!`; };
    const waiting = Promise.all([ask(1), ask(2)]);
    const known = Promise.resolve(await count(4));
    log("waiting");
    return [await waiting, await known, (await waiting).length];
  });
  await timed("failing", failing);
  await timed("iterated", iterated);
  await timed("twice", twice);
  await timed("empty", async () => { const none: Promise<number>[] = []; return (await Promise.all(none)).length; });
  await timed("missing", async () => {
    const known = new Map([["a", slowRow(1, 2)]]);
    const list: Promise<Row>[] = [];
    for (const key of ["a", "b"]) list.push(known.get(key)!);
    const rows = await Promise.all(list);
    return [rows.length, rows[0]!.name, rows[1] === undefined];
  });
  await timed("missing numbers", async () => {
    const known = new Map([["a", count(1, 2)]]);
    const list: Promise<number>[] = [];
    for (const key of ["a", "b"]) list.push(known.get(key)!);
    return (await Promise.all(list)).map((it) => String(it));
  });
  await timed("resolved 1", () => resolved(1));
  await timed("resolved 2", async () => (await resolved(2)) + 1);
  await timed("none", async () => { await none(true); await none(false); });
  const steps: Step[] = [(it) => count(it), async (it) => it + 1, (it) => Promise.resolve(it * 3)];
  await timed("steps", async () => { let it = 1; for (const step of steps) it = await step(it); return it; });
  await timed("kept steps", async () => { const made = steps.map((step) => step(2)); let sum = 0; for (const it of made) sum += await it; return sum; });
  const maybe: { run?: () => Promise<number> } = {};
  await timed("optional", async () => { const a = await maybe.run?.(); maybe.run = () => count(3, 1); const b = maybe.run?.(); return [a === undefined, await b]; });
  await timed("limit", () => inOrder([1, 2, 3, 4, 5].map((it) => () => count(it, it % 3)), 2));
  await timed("race", async () => { const a = count(1, 5); const b = count(2, 1); return Promise.race([a, b]); });
  await timed("settled", async () => { const list = [count(1), count(-1, 1)]; return (await Promise.allSettled(list)).map((it) => it.status); });
  await timed("then", async () => { const a = count(1, 1); return a.then((it) => it + 1); });
  const lost = slowRow(-7, 1);
  await timed("handled in time", async () => { try { await lost; } catch (error) { return (error as Error).message; } return ""; });
}
