// Async functions that return the promise of a call, which they wait for one job later.
const log = (...it: unknown[]): void => console.log(...it);
interface Row {
  id: number;
  name: string;
}
async function row(id: number): Promise<Row> {
  return { id, name: `row ${id}` };
}
async function slowRow(id: number, jobs: number): Promise<Row> {
  for (let i = 0; i < jobs; i++) await null;
  if (id < 0) throw new RangeError(`no row ${id}`);
  return { id, name: `slow ${id}` };
}
async function count(it: number): Promise<number> {
  return it * 2;
}
async function one(id: number): Promise<Row> {
  return row(id);
}
async function slow(id: number, jobs: number): Promise<Row> {
  return slowRow(id, jobs);
}
async function either(id: number, jobs: number): Promise<Row | undefined> {
  if (id === 0) return undefined;
  return jobs > 0 ? slowRow(id, jobs) : row(id);
}
async function pair(id: number, jobs: number) {
  return Promise.all([slowRow(id, jobs), count(id)]);
}
async function mixed(id: number, value: Promise<string>) {
  const first = row(id);
  return Promise.all([first, value, "plain", count(id), 7]);
}
const rows = async (ids: number[], jobs: number) => Promise.all(ids.map((id) => slowRow(id, jobs)));
const arrows = async (ids: number[]) =>
  Promise.all(
    ids.map(async (id) => {
      const { name } = await row(id);
      return `${name}!`;
    }),
  );
async function countdown(from: number): Promise<number> {
  if (from === 0) return 0;
  return countdown(from - 1);
}
async function caught(id: number): Promise<Row | string> {
  try {
    // This `return` doesn't wait, so that the block below catches nothing.
    return slowRow(id, 1);
  } catch {
    return "never";
  } finally {
    log("finally", id);
  }
}
async function closing(ids: number[]): Promise<Row | null> {
  function* each() {
    try {
      yield* ids;
    } finally {
      log("closed");
    }
  }
  for (const id of each()) return row(id);
  return null;
}
class Repository {
  #made = 0;
  async find(id: number): Promise<Row> {
    this.#made += 1;
    return row(id + this.#made);
  }
  async both(id: number) {
    return Promise.all([this.find(id), this.find(id)]);
  }
}
class Loud extends Repository {
  override async find(id: number): Promise<Row> {
    log("find", id);
    return super.find(id);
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
/** The order in which two that start together end. */
async function raced(): Promise<void> {
  const order: string[] = [];
  const add = async (name: string, promise: Promise<unknown>) => {
    await promise;
    order.push(name);
  };
  await Promise.all([
    add("slow 0", slow(1, 0)),
    add("direct 1", slowRow(1, 1)),
    add("slow 1", slow(1, 1)),
    add("direct 2", slowRow(1, 2)),
    add("slow 2", slow(1, 2)),
    add("pair 1", pair(1, 1)),
    add("direct 3", slowRow(1, 3)),
    add("pair 0", pair(1, 0)),
    add("direct 4", slowRow(1, 4)),
    add("rows", rows([1, 2], 1)),
    add("one", one(1)),
    add("direct 5", slowRow(1, 5)),
  ]);
  log(order.join(", "));
}
export async function main(): Promise<void> {
  await timed("one", async () => {
    const it = await one(1);
    return it.name;
  });
  for (let jobs = 0; jobs < 4; jobs++) {
    await timed(`slow ${jobs}`, async () => (await slow(2, jobs)).name);
    await timed(`thrown ${jobs}`, async () => (await slow(-2, jobs)).name);
    await timed(`pair ${jobs}`, async () => {
      const [first, second] = await pair(3, jobs);
      return first.name + second;
    });
    await timed(`failed pair ${jobs}`, async () => await pair(-3, jobs));
    await timed(`rows ${jobs}`, async () => {
      const all = await rows([1, 2, 3], jobs);
      return all.map((it) => it.name).join();
    });
    await timed(`either ${jobs}`, async () => (await either(4, jobs))?.name);
  }
  await timed("either", async () => String(await either(0, 0)));
  await timed("rows", async () => await rows([], 0));
  await timed("arrows", async () => (await arrows([1, 2])).join());
  await timed("mixed", async () => await mixed(5, count(6).then(() => "later")));
  await timed("countdown", async () => await countdown(5));
  await timed("caught", async () => await caught(1));
  await timed("not caught", async () => await caught(-1));
  await timed("closing", async () => await closing([8, 9]));
  await timed("repository", async () => {
    const [a, b] = await new Repository().both(1);
    return a.name + b.name;
  });
  await timed("loud", async () => {
    const [a, b] = await new Loud().both(1);
    return a.name + b.name;
  });
  let next = 0;
  await timed("sequence", async () => await ((next = 3), count(next)));
  await raced();
}
