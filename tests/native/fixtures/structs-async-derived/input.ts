// `then`, `catch` and `finally` of promises whose types stay known.

interface Row {
  id: number;
  name: string;
}

const log: string[] = [];

async function find(id: number): Promise<Row> {
  if (id < 0) throw new RangeError(`no row ${id}`);
  return { id, name: `row ${id}` };
}

async function slow(id: number, jobs: number): Promise<Row> {
  for (let i = 0; i < jobs; i++) await null;
  return find(id);
}

class Cache {
  private readonly pending = new Map<number, Promise<Row>>();
  loads = 0;

  // Asks for each row once at a time.
  load(id: number): Promise<Row> {
    let promise = this.pending.get(id);
    if (!promise) {
      this.loads++;
      promise = slow(id, 2).finally(() => this.pending.delete(id));
      this.pending.set(id, promise);
    }
    return promise;
  }

  get size(): number {
    return this.pending.size;
  }
}

// The same for any promise, and with functions that are used again.
async function timed(name: string, promise: Promise<unknown>): Promise<void> {
  let jobs = 0;
  let isDone = false;
  const done = (): void => {
    isDone = true;
  };
  promise.then(done, done);
  while (!isDone) {
    await null;
    jobs++;
  }
  log.push(`${name}: ${jobs}`);
}

async function jobsOf(name: string, start: () => Promise<Row>): Promise<void> {
  let isDone = false;
  let jobs = 0;
  const waits = (async () => {
    try {
      const row = await start();
      log.push(`${name} gives ${row.name}`);
    } catch (error) {
      log.push(`${name} throws ${error}`);
    }
    isDone = true;
  })();
  while (!isDone) {
    await null;
    jobs++;
  }
  await waits;
  log.push(`after ${jobs}`);
}

function handler(row: Row): number {
  return row.id * 100;
}

const spare = (): Row => ({ id: 0, name: "spare" });

async function values(): Promise<void> {
  const name = await find(1).then((row) => row.name);
  log.push(name.toUpperCase());
  const price = await find(2).then((row) => row.id * 10).then((it) => it + 1);
  log.push(price.toFixed(1));
  log.push(`${await find(3).then(handler)}`);
  const row = await find(-1).catch(spare);
  log.push(row.name);
  log.push((await find(4).catch(spare)).name);
  const either = (id: number) => find(id).then((it) => it.name, (error: Error) => error.message);
  log.push(await either(5), await either(-5));
  const missing = await find(6).then((it) => (it.id > 6 ? it : null));
  log.push(`${missing?.name}`);
  log.push(`${await find(7).then(() => {})}`);
}

async function order(): Promise<void> {
  await jobsOf("then", () => find(1).then((it) => ({ id: 2, name: `${it.name}!` })));
  await jobsOf("then with a promise", () => find(1).then((it) => find(it.id + 1)));
  await jobsOf("then with a slow one", () => find(1).then((it) => slow(it.id + 1, 3)));
  await jobsOf("then with async", () => find(1).then(async (it) => ({ ...it, id: 3 })));
  await jobsOf("then that throws", () => find(1).then((it) => find(-it.id)));
  await jobsOf("then of a rejected one", () => find(-2).then((it) => find(it.id)));
  await jobsOf("catch", () => find(-1).catch(() => find(9)));
  await jobsOf("catch of nothing", () => slow(1, 1).catch(() => find(9)));
  await jobsOf("catch that throws", () => slow(-1, 1).catch((error) => {
    throw new Error(`again: ${error.message}`);
  }));
  await jobsOf("finally", () => find(1).finally(() => log.push("finally")));
  await jobsOf("finally of a rejected one", () => slow(-1, 1).finally(() => log.push("finally")));
  await jobsOf("finally that throws", () => find(1).finally(() => {
    throw new TypeError("in finally");
  }));
  await jobsOf("finally that waits", () => find(1).finally(async () => {
    await null;
  }));
  await jobsOf("finally that waits for one", () => find(1).finally(() => slow(2, 2)));
  await jobsOf("finally that rejects", () => find(1).finally(() => find(-3)));
  await jobsOf("all three", () =>
    slow(-4, 1)
      .then((it) => ({ ...it, name: "never" }))
      .catch(() => ({ id: 0, name: "all" }))
      .finally(() => {
        log.push("last");
      }));
}

async function shared(): Promise<void> {
  const row = slow(8, 1);
  const seen: string[] = [];
  const first = row.then((it) => seen.push(`first ${it.name}`));
  const second = row.then((it) => seen.push(`second ${it.name}`));
  seen.push((await row).name);
  log.push(`${await first} ${await second} ${seen.join(", ")}`);
}

// Functions that can be anything, or missing.
async function untyped(): Promise<void> {
  const numbers = async (it: number) => {
    if (it < 0) throw new Error("negative");
    return it;
  };
  const jobs = async (name: string, start: () => Promise<unknown>) => {
    let isDone = false;
    let count = 0;
    void start().then((it) => {
      log.push(`${name} gives ${it}`);
      isDone = true;
    }, (reason) => {
      log.push(`${name} throws ${reason}`);
      isDone = true;
    });
    while (!isDone) {
      await null;
      count++;
    }
    log.push(`after ${count}`);
  };
  const handlers = JSON.parse('{ "none": null, "text": "no function" }');
  await jobs("String", () => numbers(1).then(String));
  await jobs("Promise.resolve", () => numbers(1).then((it) => it).then(Number));
  await jobs("catch String", () => numbers(-1).catch(String));
  await jobs("nothing", () => numbers(2).then(handlers.none));
  await jobs("no function", () => numbers(-2).then(handlers.text, handlers.text));
  await jobs("undefined first", () => numbers(-3).then(undefined, (error: Error) => error.message));
  await jobs("null", () => numbers(-3).catch(null));
  const optional = (then?: (it: number) => number) => numbers(4).then(then);
  await jobs("missing", () => optional());
  await jobs("there", () => optional((it) => it * 2));
}

async function caching(): Promise<void> {
  const cache = new Cache();
  const [a, b] = await Promise.all([cache.load(1), cache.load(1)]);
  log.push(`${a === b} ${cache.loads} ${cache.size}`);
  log.push(`${(await cache.load(1)).name} ${cache.loads}`);
  const failed = await cache.load(-1).then((it) => it.name, (error: Error) => `${error}`);
  log.push(`${failed} ${cache.size}`);
  const next = await cache.load(1).then((it) => cache.load(it.id + 1));
  log.push(next.name);
  const some = new Map([[1, slow(1, 1)]]);
  for (const id of [1, 2]) {
    const found = await find(id).then((it) => some.get(it.id));
    log.push(found ? found.name : "none");
  }
  try {
    await some.get(3)!.then((it) => it.name);
  } catch (error) {
    log.push((error as Error).message);
  }
}

export async function main(): Promise<void> {
  await values();
  await order();
  await shared();
  await untyped();
  await caching();
  await timed("untyped", Promise.resolve(1).then((it) => it + 1));
  console.log(log.join("\n"));
}
