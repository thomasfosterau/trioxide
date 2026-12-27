// Async functions, and others that return promises, which are values: in objects, lists and
// variables, or passed to other functions.
const log = (...it: unknown[]): void => console.log(...it);
interface Row {
  id: number;
  name: string;
}
async function load(id: number, jobs = 0): Promise<Row> {
  for (let i = 0; i < jobs; i++) await null;
  if (id < 0) throw new RangeError(`no row ${id}`);
  return { id, name: `row ${id}` };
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

const api = {
  prefix: "api",
  now: async (id: number): Promise<Row> => ({ id, name: `now ${id}` }),
  async later(id: number, jobs: number): Promise<Row> {
    const row = await load(id, jobs);
    return { id: row.id, name: `later ${row.name}` };
  },
  passes: (id: number, jobs: number) => load(id, jobs),
  body(id: number, jobs: number): Promise<Row> {
    log("body", id);
    return load(id, jobs);
  },
  both: (id: number, jobs: number) => Promise.all([load(id, jobs), load(id + 1), id]),
  each: (ids: number[], jobs: number) => Promise.all(ids.map((id) => load(id, jobs))),
  count: async (ids: number[]) => ids.length,
  nothing: async (): Promise<void> => {},
  async fails(id: number): Promise<number> {
    if (id > 0) throw new Error(`fails ${id}`);
    return id;
  },
};

type Finder = (id: number, jobs: number) => Promise<Row | undefined>;
// Each is for something narrower than what the calls get.
const finders: Finder[] = [
  async (id) => (id > 2 ? { id, name: "found" } : undefined),
  (id, jobs) => load(id, jobs),
  async (id, jobs) => load(id, jobs),
  async () => undefined,
  (id, jobs) => api.later(id, jobs),
];
const outer: Finder[] = [(id, jobs) => finders[id % finders.length]!(id, jobs)];

type Step = (it: Row) => Promise<Row>;
const steps: Step[] = [
  async (it) => ({ id: it.id + 1, name: it.name }),
  async (it) => {
    await null;
    it.name += "!";
    return it;
  },
];
async function pipeline(it: Row): Promise<Row> {
  let row = it;
  for (const step of steps) row = await step(row);
  return row;
}
function compose(all: Step[]): Step {
  return all.reduce((before, after) => async (it) => after(await before(it)));
}

async function retry<T>(run: (attempt: number) => Promise<T>, times: number): Promise<T> {
  for (let i = 1; ; i++) {
    try {
      return await run(i);
    } catch (error) {
      if (i === times) throw error;
    }
  }
}
function twice(run: () => Promise<Row>) {
  return Promise.all([run(), run()]);
}
const wrapped = (run: () => Promise<Row>) => async () => {
  const row = await run();
  return `${row.id}`;
};

/** Some of these return no promise. */
type Handler = (id: number) => Promise<Row> | Row;
const handlers: Handler[] = [
  (id) => ({ id, name: "at once" }),
  async (id) => ({ id, name: "async" }),
  (id) => load(id),
  (id) => handlers[0]!(id),
];
const middleware: ((next: () => Promise<string>) => Promise<string>)[] = [
  async (next) => `a(${await next()})`,
  (next) => next(),
  async (next) => `b(${await next()})`,
];
function run(index: number): Promise<string> {
  const current = middleware[index];
  return current ? current(() => run(index + 1)) : Promise.resolve("end");
}

/** Methods whose functions hold what is around them. */
function store(first: Row[]) {
  let rows = first;
  let reads = 0;
  return {
    async get(id: number): Promise<Row | undefined> {
      reads += 1;
      await null;
      return rows.find((it) => it.id === id);
    },
    async add(name: string): Promise<Row> {
      const row = { id: rows.length, name };
      rows = [...rows, row];
      await null;
      return row;
    },
    reload: (ids: number[]) => Promise.all(ids.map((id) => load(id))),
    reads: () => reads,
  };
}
class Poller {
  polls = 0;
  poll = async (id: number): Promise<Row> => {
    this.polls += 1;
    await null;
    return { id, name: `poll ${this.polls}` };
  };
  direct = (id: number) => load(id + this.polls);
  onRow: ((row: Row) => Promise<number>) | null = null;
}
class Thenable {
  value = 3;
  // biome-ignore lint/suspicious/noThenProperty: this is what the test is for.
  then(resolve: (it: number) => void) {
    resolve(this.value);
  }
}
const thenables = { make: async () => new Thenable(), given: async (it: unknown) => it };
interface Visitor {
  visit(this: Visitor, id: number): Promise<string>;
  name: string;
}
const visitor: Visitor = {
  name: "visitor",
  async visit(id) {
    await null;
    return `${this.name} ${id}`;
  },
};
const shared: Record<string, (id: number) => Promise<Row>> = {
  a: async (id) => ({ id, name: "a" }),
  b: (id) => load(id, 2),
};

async function raced(): Promise<void> {
  const order: string[] = [];
  const add = async (name: string, promise: Promise<unknown>) => {
    await promise;
    order.push(name);
  };
  await Promise.all([
    add("now", api.now(1)),
    add("later", api.later(1, 0)),
    add("passes", api.passes(1, 0)),
    add("direct 1", load(1, 1)),
    add("both", api.both(1, 0)),
    add("direct 2", load(1, 2)),
    add("finder", finders[1]!(1, 1)),
    add("outer", outer[0]!(1, 1)),
    add("late", finders[2]!(1, 1)),
    add("direct 3", load(1, 3)),
    add("direct 4", load(1, 4)),
    add("run", run(0)),
    add("direct 5", load(1, 5)),
    add("handler", Promise.resolve(handlers[2]!(1))),
  ]);
  log(order.join(", "));
}

export async function main(): Promise<void> {
  await timed("now", async () => (await api.now(1)).name);
  for (let jobs = 0; jobs < 3; jobs++) {
    await timed(`later ${jobs}`, async () => (await api.later(1, jobs)).name);
    await timed(`thrown ${jobs}`, async () => (await api.later(-1, jobs)).name);
    await timed(`passes ${jobs}`, async () => (await api.passes(1, jobs)).name);
    await timed(`passes thrown ${jobs}`, async () => (await api.passes(-1, jobs)).name);
    await timed(`body ${jobs}`, async () => (await api.body(1, jobs)).name);
    await timed(`both ${jobs}`, async () => {
      const [a, b, c] = await api.both(1, jobs);
      return a.name + b.name + c;
    });
    await timed(`both thrown ${jobs}`, async () => await api.both(-2, jobs));
    await timed(`each ${jobs}`, async () => (await api.each([1, 2], jobs)).map((it) => it.name));
    for (let i = 0; i < finders.length; i++) {
      await timed(`finder ${i} ${jobs}`, async () => (await finders[i]!(i, jobs))?.name);
      await timed(`outer ${i} ${jobs}`, async () => (await outer[0]!(i + 5, jobs))?.id);
    }
    await timed(`held ${jobs}`, async () => {
      const first = api.later(1, jobs);
      const second = finders[2]!(2, jobs);
      const a = await first;
      return `${a.name} ${(await second)?.name}`;
    });
    await timed(`together ${jobs}`, async () => {
      const [a, b, c] = await Promise.all([api.later(1, jobs), finders[1]!(2, jobs), api.count([1])]);
      return `${a.name} ${b?.name} ${c}`;
    });
    await timed(`mapped ${jobs}`, async () => {
      const all = await Promise.all([1, 2, 3].map((id) => api.passes(id, jobs)));
      return all.map((it) => it.name).join();
    });
    await timed(`returned ${jobs}`, async () => api.passes(3, jobs));
    await timed(`unknown ${jobs}`, () => api.passes(4, jobs) as Promise<unknown>);
  }
  await timed("count", async () => (await api.count([1, 2])) + 1);
  await timed("nothing", async () => String(await api.nothing()));
  await timed("fails", async () => await api.fails(1));
  await timed("fails not", async () => (await api.fails(0)) + 1);
  await timed("then", () => api.now(5).then((it) => it.name));
  await timed("catch", () => api.fails(5).catch((error: Error) => error.message));
  await timed("pipeline", async () => (await pipeline({ id: 1, name: "x" })).name);
  await timed("composed", async () => (await compose(steps)({ id: 1, name: "y" })).name);
  await timed("retry", async () => (await retry((i) => load(i - 3), 5)).name);
  await timed("retry async", async () => (await retry(async (i) => load(i - 3, 1), 5)).id);
  await timed("retry thrown", async () => (await retry((i) => load(-i), 3)).id);
  await timed("retry number", async () => (await retry(async (i) => i * 2, 1)) + 1);
  await timed("twice", async () => (await twice(() => load(1, 1))).length);
  await timed("wrapped", async () => (await wrapped(() => load(7))()) + "!");
  for (const [i, handler] of handlers.entries()) {
    await timed(`handler ${i}`, async () => (await handler(i)).name);
  }
  await timed("middleware", () => run(0));
  await timed("middleware end", async () => (await run(3)).length);
  const rows = store([{ id: 0, name: "zero" }]);
  await timed("store", async () => {
    const added = await rows.add("one");
    const [a, b] = await Promise.all([rows.get(added.id), rows.get(5)]);
    return `${a?.name} ${b?.name} ${rows.reads()} ${(await rows.reload([4])).length}`;
  });
  const poller = new Poller();
  await timed("poller", async () => {
    const first = await poller.poll(1);
    const second = await poller.direct(1);
    poller.onRow = async (row) => row.id;
    return `${first.name} ${second.name} ${await poller.onRow(second)} ${await poller.onRow?.(first)}`;
  });
  await timed("thenable", async () => (await thenables.make()) as unknown);
  await timed("given", async () => await thenables.given(Promise.resolve(4)));
  await timed("visitor", async () => await visitor.visit(1));
  for (const name of ["a", "b", "c"]) {
    await timed(`shared ${name}`, async () => (await shared[name]?.(1))?.name);
  }
  await timed("list", async () => {
    const all = await Promise.all([3, 1].map(api.now));
    return all.map((it) => it.id).join();
  });
  await timed("filtered", async () => [1, 2].filter((id) => finders[id]!(id, 0) !== undefined).length);
  await timed("dropped", async () => {
    api.now(1);
    api.passes(1, 1);
    void finders[0]!(1, 1);
    await null;
    return "done";
  });
  const { now, both } = api;
  await timed("taken", async () => (await now(1)).id + (await both(1, 1)).length);
  const calls: Promise<Row>[] = [];
  for (let i = 0; i < 3; i++) calls.push(api.later(i, 3 - i));
  await timed("pushed", async () => (await Promise.all(calls)).map((it) => it.id).join());
  await raced();
}
