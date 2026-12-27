// Async functions and generators that never go on are freed with what their variables refer to, and
// others keep all of that. Node collects whenever it likes, so what this prints is in expected.txt.

type Step = (value: unknown) => void;

const never = () => new Promise<unknown>(() => {});

const variable = async (held: object) => {
  const promise = never();
  await promise;
  return held;
};

async function resolver(held: object) {
  let resolve: Step | undefined;
  const promise = new Promise<unknown>((done) => {
    resolve = done;
  });
  await promise;
  resolve?.(held);
}

async function inner(promise: Promise<unknown>, held: object) {
  const own = { held };
  try {
    await promise;
  } finally {
    own.held = own;
  }
}

async function outer(held: object) {
  const promise = never();
  const promises: any = Object.assign([promise], { promise });
  for (const each of promises) {
    const promise = each;
    await inner(promise, held);
  }
}

async function recursive(depth: number, promise: Promise<unknown>, held: object): Promise<void> {
  if (depth === 0) await promise;
  else await recursive(depth - 1, promise, held);
}

async function* asyncValues(promise: Promise<unknown>, held: object) {
  yield held;
  await promise;
}

class Source {
  #values = this.values();
  constructor(readonly held: object) {
    this.#values.next();
  }
  *values() {
    yield this;
    yield this.held;
  }
}

class Waiter {
  promise = never();
  run: Promise<unknown>;
  constructor(readonly held: object) {
    this.run = this.wait();
  }
  async wait() {
    await this.promise;
    return this;
  }
}

const starts: Record<string, (held: object) => unknown> = {
  variable,
  resolver,
  nested: outer,
  recursive: (held) => recursive(5, never(), held),
  method: (held) => new Waiter(held),
  generator: (held) => new Source(held),
  'several waiting'(held) {
    const promise = never();
    const wait = async () => {
      await promise;
      return held;
    };
    return Promise.all([wait(), wait()]);
  },
  'async generator'(held) {
    const promise = never();
    const values = asyncValues(promise, { held, promise });
    values.next();
    values.next();
  },
};

function garbage() {
  for (let i = 0; i < 30_000; i++) {
    const first: { next?: object } = {};
    first.next = { next: first };
  }
}

/** What goes on later must still have all its variables. */
async function goesOn(index: number) {
  let go: Step = () => {};
  const promise = new Promise<unknown>((done) => {
    go = done;
  });
  const own = { index, promise };
  const list = [own, { index: index + 1, promise }];
  setTimeout(() => go(list), 1);
  const nested = async (held: object[]) => {
    const other = { held };
    const seen = await promise;
    return other.held === seen;
  };
  const isSame = await nested(list);
  await null;
  return isSame && list[1].index === own.index + 1 && own.promise === promise;
}

export async function main() {
  const waiting = Array.from({ length: 100 }, (_, index) => goesOn(index));
  for (const [name, start] of Object.entries(starts)) {
    const refs: WeakRef<object>[] = [];
    for (let i = 0; i < 500; i++) {
      const held = {};
      refs.push(new WeakRef(held));
      start(held);
    }
    await null;
    await null;
    garbage();
    console.log(name, refs.filter((ref) => ref.deref()).length);
  }
  console.log((await Promise.all(waiting)).every(Boolean));
}
