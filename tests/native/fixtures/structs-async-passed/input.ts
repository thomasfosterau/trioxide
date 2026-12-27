// Functions that aren't async and return the promise of a call, which Rust gets without an object.
import { find, load, pair, size, slowRow, type Row } from "./store.js";
const log = (...it: unknown[]): void => console.log(...it);
const again = (id: number, jobs: number) => find(id, jobs);
function nested(id: number, jobs: number) {
  const add = (it: number) => it + 1;
  return again(add(id), jobs);
}
function named(id: number, jobs: number) {
  const suffix = "!";
  return Promise.all([
    size(id),
    (async () => {
      const { name } = await slowRow(id, jobs);
      return name + suffix;
    })(),
  ]);
}
function texts(ids: number[]) {
  return Promise.all(
    ids.map(async (id) => {
      const it = await slowRow(id, 1);
      return it.name;
    }),
  );
}
function primitives(count: number) {
  const list = [count, count + 1];
  return Promise.all(list.map((it) => size(it)));
}
// Something else than an `await` uses these.
function used(id: number) {
  const only = [id];
  return Promise.all(only.map((it) => slowRow(it, 1)));
}
const uses: (typeof used)[] = [used];
function kept(id: number) {
  const twice = (it: number) => it * 2;
  return slowRow(twice(id), 1);
}
const cache = new Map<number, Promise<Row>>();
// What this maps isn't known.
function mapped(ids: Iterable<number>) {
  return Promise.all(Array.from(ids, (id) => id + 1).map((id) => slowRow(id, 1)));
}
async function late(ids: number[], jobs: number) {
  return load(ids, jobs);
}
async function lateFind(id: number, jobs: number) {
  return again(id, jobs);
}
class Store {
  #reads = 0;
  readonly rows = new Map<number, Row>();
  constructor(readonly name: string) {}
  async read(id: number, jobs: number): Promise<Row> {
    this.#reads += 1;
    const row = await slowRow(id, jobs);
    this.rows.set(id, row);
    return row;
  }
  get(id: number, jobs: number) {
    return this.read(id, jobs);
  }
  both(id: number, jobs: number) {
    return Promise.all([this.read(id, jobs), this.get(id + 1, jobs)]);
  }
  all(ids: number[], jobs: number) {
    return Promise.all(ids.map((id) => this.read(id, jobs)));
  }
  // The class below has another of this name.
  first(jobs: number) {
    return this.read(1, jobs);
  }
  get reads(): number {
    return this.#reads;
  }
}
class Quick extends Store {
  readonly #row: Row = { id: 0, name: "quick" };
  override first(jobs: number): Promise<Row> {
    if (jobs > 1) return Promise.resolve(this.#row);
    return super.first(jobs);
  }
  override get(id: number, jobs: number) {
    const given = () => id + 10;
    return this.read(given(), jobs);
  }
}
class Service {
  readonly #store: Store;
  constructor(store: Store) {
    this.#store = store;
  }
  pair(id: number, jobs: number) {
    return this.#store.both(id, jobs);
  }
  async late(id: number, jobs: number) {
    return this.#store.both(id, jobs);
  }
}
/** Says in which of the jobs that come one after the other this ends. */
async function timed(name: string, start: () => Promise<unknown>): Promise<void> {
  let job = 0;
  let isDone = false;
  const ticking = (async () => {
    while (!isDone) {
      job += 1;
      await null;
    }
  })();
  try {
    const result = await start();
    log(name, job, JSON.stringify(result));
  } catch (error) {
    log(name, job, String(error));
  }
  isDone = true;
  await ticking;
}
export async function main(): Promise<void> {
  for (let jobs = 0; jobs < 4; jobs++) {
    await timed(`load ${jobs}`, async () => (await load([1, 2, 3], jobs)).map((it) => it.name));
    await timed(`empty ${jobs}`, async () => (await load([], jobs)).length);
    await timed(`failed ${jobs}`, async () => (await load([1, -2, -3], jobs)).length);
    await timed(`pair ${jobs}`, async () => {
      const [a, b, c, d, e] = await pair(4, jobs);
      return a.name + b + c.name + d + e;
    });
    await timed(`thrown ${jobs}`, async () => (await pair(99, jobs)).length);
    await timed(`find ${jobs}`, async () => (await find(5, jobs)).name);
    await timed(`not found ${jobs}`, async () => (await again(-5, jobs)).name);
    await timed(`nested ${jobs}`, async () => (await nested(6, jobs)).name);
    await timed(`named ${jobs}`, async () => (await named(7, jobs)).join());
    await timed(`late ${jobs}`, async () => (await late([8, 9], jobs)).map((it) => it.name));
    await timed(`late find ${jobs}`, async () => (await lateFind(8, jobs)).name);
    await timed(`together ${jobs}`, async () => {
      const [rows, row, both] = await Promise.all([
        load([1], jobs),
        nested(2, jobs),
        named(3, jobs),
      ]);
      return rows[0]!.name + row.name + both[1];
    });
    await timed(`held ${jobs}`, async () => {
      const rows = load([1, 2], jobs);
      const row = nested(2, jobs);
      return (await row).name + (await rows).length;
    });
  }
  for (const store of [new Store("store"), new Quick("quick")]) {
    const service = new Service(store);
    for (let jobs = 0; jobs < 4; jobs++) {
      await timed(`${store.name} get ${jobs}`, async () => (await store.get(1, jobs)).name);
      await timed(`${store.name} first ${jobs}`, async () => (await store.first(jobs)).name);
      await timed(`${store.name} all ${jobs}`, async () => (await store.all([1, 2], jobs)).length);
      await timed(`${store.name} no ${jobs}`, async () => (await store.all([1, -2], jobs)).length);
      await timed(`${store.name} pair ${jobs}`, async () => {
        const [a, b] = await service.pair(1, jobs);
        return a.name + b.name;
      });
      await timed(`${store.name} late ${jobs}`, async () => {
        const [a, b] = await service.late(1, jobs);
        return a.name + b.name;
      });
    }
    log(store.reads, store.rows.size);
  }
  await timed("texts", async () => (await texts([1, 2])).join());
  await timed("primitives", async () => {
    const [a, b] = await primitives(3);
    return a! + b!;
  });
  await timed("used", async () => (await used(1)).length + (await uses[0]!(2)).length);
  cache.set(1, kept(1));
  await timed("kept", async () => (await kept(2)).name + (await cache.get(1))!.name);
  await timed("mapped", async () => (await mapped(new Set([1, 2]))).map((it) => it.name));
  const order: string[] = [];
  const add = async (name: string, promise: Promise<unknown>) => {
    await promise;
    order.push(name);
  };
  await Promise.all([
    add("direct 1", slowRow(1, 1)),
    add("load 1", load([1, 2], 1)),
    add("direct 2", slowRow(1, 2)),
    add("nested 1", nested(1, 1)),
    add("direct 3", slowRow(1, 3)),
    add("late 0", late([1], 0)),
    add("named 1", named(1, 1)),
    add("direct 4", slowRow(1, 4)),
  ]);
  log(order.join(", "));
}
