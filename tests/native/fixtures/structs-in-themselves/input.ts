// Objects whose own functions use the variable that holds them.

interface Counter {
  count: number;
  next(): number;
  twice: () => number;
  parts: { read(): number }[];
}

const log: string[] = [];

function attempt(run: () => unknown): string {
  try {
    return String(run());
  } catch (error) {
    return String(error);
  }
}

function createCounter(start: number): Counter {
  const counter: Counter = {
    count: start,
    next() {
      counter.count += 1;
      return counter.count;
    },
    twice: () => counter.next() + counter.next(),
    parts: [{ read: () => counter.count }, { read() { return -counter.count; } }],
  };
  return counter;
}

interface Named { name: string; self(): Named; rename(name: string): string }

// The variable has no value yet when the function runs.
function early(kind: number): string {
  const call = <T>(run: () => T): T => run();
  if (kind === 0) {
    const named: Named = {
      name: call(() => named.name),
      self: () => named,
      rename: (name) => (named.name = name),
    };
    return named.name;
  }
  if (kind === 1) {
    const named: Named = {
      name: `${{ toString: () => named.name }}`,
      self: () => named,
      rename: (name) => (named.name = name),
    };
    return named.name;
  }
  if (kind === 2) {
    const keep = (it: () => Named): string => attempt(it);
    const named: Named = {
      name: 'late',
      self: () => named,
      rename: (name) => (named.name = name),
    };
    return `${keep(() => named)} ${keep(named.self)}`.replaceAll('[object Object]', 'object');
  }
  const { name } = { name: call(() => name) } as { name: string };
  return name;
}

// The object may be a new one each time, or another after an assignment.
function replaced(): string {
  let named: Named = {
    name: 'first',
    self: () => named,
    rename: (name) => (named.name = name),
  };
  const first = named;
  named = { name: 'second', self: () => first, rename: (name) => name };
  first.rename('changed');
  return [first.name, named.name, first.self().name, named.self().name].join();
}

function inLoops(): string {
  const all: Counter[] = [];
  for (let i = 0; i < 3; i++) {
    const counter: Counter = {
      count: i * 10,
      next: () => (counter.count += i),
      twice: () => counter.next() * 2,
      parts: [],
    };
    all.push(counter);
  }
  for (const counter of all) counter.next();
  return all.map((it) => `${it.twice()} ${it.count}`).join();
}

// Something still runs a function of the object after the last other use of it.
function lastUse(): () => number {
  const counter: Counter = {
    count: 1,
    next() {
      const old = counter.count;
      counter.twice = () => old;
      counter.parts = [];
      counter.count = 100;
      return old + counter.twice() + counter.count;
    },
    twice: () => 0,
    parts: [{ read: () => counter.next() }],
  };
  return counter.parts[0].read;
}

function* steps(): Generator<number> {
  const counter: Counter = {
    count: 5,
    next: () => ++counter.count,
    twice: () => counter.next() + counter.next(),
    parts: [],
  };
  yield counter.next();
  yield counter.twice();
  yield counter.count;
}

async function later(): Promise<number> {
  const counter: Counter = {
    count: 7,
    next: () => ++counter.count,
    twice: () => counter.next() + counter.next(),
    parts: [],
  };
  await null;
  counter.next();
  await null;
  return counter.twice() + counter.count;
}

const shared: Counter = {
  count: 40,
  next: () => ++shared.count,
  twice: () => shared.next() + shared.next(),
  parts: [{ read: () => shared.count }],
};

export async function main() {
  log.length = 0;
  const counter = createCounter(1);
  log.push(String(counter.next()), String(counter.twice()));
  log.push(counter.parts.map((it) => it.read()).join());
  for (const kind of [0, 1, 2, 3]) log.push(attempt(() => early(kind)));
  log.push(replaced(), inLoops());
  const last = lastUse();
  log.push(String(last()), String(last()));
  log.push([...steps()].join(), String(await later()));
  log.push(String(shared.twice()), String(shared.parts[0].read()));
  // Many of them, which are cycles that nothing refers to any more.
  let sum = 0;
  for (let i = 0; i < 20_000; i++) sum += createCounter(i).twice();
  log.push(String(sum));
  return log.join('\n');
}
