// Promises that programs keep as values: in variables, lists, `Map`s and fields, and what several
// `return`s give.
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
async function count(it: number, jobs = 0): Promise<number> {
  for (let i = 0; i < jobs; i++) await null;
  return it * 2;
}
async function nothing(jobs: number): Promise<void> {
  for (let i = 0; i < jobs; i++) await null;
}

/** Counts the jobs that run until `work` is done. */
async function timed(name: string, work: () => Promise<unknown>): Promise<void> {
  let jobs = 0;
  let isDone = false;
  const ticking = (async () => {
    while (!isDone && jobs < 60) {
      jobs++;
      await null;
    }
  })();
  let result: unknown;
  try {
    result = await work();
  } catch (error) {
    result = String(error);
  }
  isDone = true;
  log(name, jobs, JSON.stringify(result));
  await ticking;
}

class Cache {
  #rows = new Map<number, Promise<Row>>();
  loads = 0;
  get(id: number, jobs: number): Promise<Row> {
    const known = this.#rows.get(id);
    if (known) return known;
    this.loads++;
    const made = slowRow(id, jobs);
    this.#rows.set(id, made);
    return made;
  }
  has(id: number, it: Promise<Row>): boolean {
    return this.#rows.get(id) === it;
  }
}

class Lazy {
  pending: Promise<Row> | null = null;
  last?: Promise<number>;
  constructor(readonly id: number) {}
  async load(jobs: number): Promise<Row> {
    this.pending ??= slowRow(this.id, jobs);
    return this.pending;
  }
  async settled(): Promise<Row | null> {
    return await this.pending;
  }
  async lastCount(): Promise<number | undefined> {
    return await this.last;
  }
}

function choose(id: number, jobs: number): Promise<Row> {
  if (jobs === 0) return row(id);
  return id > 5 ? slowRow(id, jobs) : slowRow(id * 10, jobs);
}
function maybe(id: number): Promise<Row> | undefined {
  if (id > 2) return slowRow(id, 1);
  return undefined;
}
async function caught(id: number): Promise<Row | string> {
  const it = choose(id, 1);
  try {
    return await it;
  } catch (error) {
    return String(error);
  }
}
async function inTry(it: Promise<number>): Promise<number> {
  try {
    return it;
  } catch {
    return -1;
  } finally {
    log("finally");
  }
}

export async function main(): Promise<void> {
  const cache = new Cache();
  for (const jobs of [0, 1, 3]) {
    await timed(`first ${jobs}`, async () => cache.get(jobs, jobs));
    await timed(`again ${jobs}`, async () => (await cache.get(jobs, jobs)).name);
    await timed(`both ${jobs}`, async () => {
      const [a, b] = [cache.get(jobs + 10, jobs), cache.get(jobs + 10, jobs)];
      return [a === b, cache.has(jobs + 10, a), (await a) === (await b)];
    });
  }
  log(cache.loads);

  const all: Promise<Row>[] = [];
  for (let id = 0; id < 5; id++) all.push(slowRow(id, 5 - id));
  await timed("list", async () => {
    let names = "";
    for (const it of all) names += (await it).name;
    return names;
  });
  all[1] = row(9);
  await timed("replaced", async () => [(await all[1]!).name, (await all[2]!).id]);

  for (const jobs of [0, 1, 2]) {
    const lazy = new Lazy(jobs);
    await timed(`null ${jobs}`, () => lazy.settled());
    await timed(`lazy ${jobs}`, async () => (await Promise.all([lazy.load(jobs), lazy.load(9)])).map((it) => it.name));
    await timed(`settled ${jobs}`, () => lazy.settled());
    await timed(`undefined ${jobs}`, () => lazy.lastCount());
    lazy.last = count(jobs, jobs);
    await timed(`last ${jobs}`, () => lazy.lastCount());
  }

  await timed("choose 0", async () => (await choose(1, 0)).name);
  await timed("choose 1", async () => (await choose(1, 1)).name);
  await timed("choose 2", async () => (await choose(6, 2)).name);
  await timed("maybe 1", async () => (await maybe(1))?.name);
  await timed("maybe 3", async () => (await maybe(3))?.name);
  await timed("caught", () => caught(-1));
  await timed("in try", () => inTry(count(4, 2)));

  // One that something waits for when it settles, and once more after that.
  const rejected = slowRow(-4, 2);
  await timed("rejected", async () => (await rejected).name);
  await timed("rejected again", async () => (await rejected).name);

  let waiting = nothing(3);
  const order: string[] = [];
  const waiter = async (name: string, it: Promise<void>): Promise<void> => {
    await it;
    order.push(name);
  };
  const waiters = [waiter("a", waiting), waiter("b", waiting)];
  waiting = nothing(0);
  waiters.push(waiter("c", waiting));
  for (const it of waiters) await it;
  log(order.join());

  // Not awaited at all.
  void slowRow(1, 1);
  count(3);
  await nothing(3);
}
