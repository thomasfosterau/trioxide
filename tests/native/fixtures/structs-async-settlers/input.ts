// `new Promise((resolve, reject) => …)` whose `resolve` and `reject` wait somewhere with their types.

interface User {
  id: number;
  name: string;
}

interface Request {
  id: number;
  resolve: (user: User) => void;
  reject: (reason: Error) => void;
}

class Loader {
  private queue: Request[] = [];
  batches = 0;

  load(id: number): Promise<User> {
    return new Promise((resolve, reject) => {
      this.queue.push({ id, resolve, reject });
      if (this.queue.length === 1) queueMicrotask(() => this.flush());
    });
  }

  private flush(): void {
    const queue = this.queue;
    this.queue = [];
    this.batches++;
    for (const { id, resolve, reject } of queue) {
      if (id < 0) reject(new Error(`no user ${id}`));
      else resolve({ id, name: `user ${id}` });
    }
  }
}

class Mutex {
  private isLocked = false;
  private waiting: (() => void)[] = [];

  async acquire(): Promise<void> {
    if (!this.isLocked) {
      this.isLocked = true;
      return;
    }
    await new Promise<void>((resolve) => {
      this.waiting.push(resolve);
    });
  }

  release(): void {
    const next = this.waiting.shift();
    if (next) next();
    else this.isLocked = false;
  }
}

class Channel<T> {
  private values: T[] = [];
  private takers: ((value: T) => void)[] = [];

  send(value: T): void {
    const taker = this.takers.shift();
    if (taker) taker(value);
    else this.values.push(value);
  }

  receive(): Promise<T> {
    const value = this.values.shift();
    if (value !== undefined) return Promise.resolve(value);
    return new Promise((resolve) => this.takers.push(resolve));
  }
}

class Deferred<T> {
  resolve!: (value: T) => void;
  reject!: (reason: unknown) => void;
  readonly promise: Promise<T>;

  constructor() {
    this.promise = new Promise((resolve, reject) => {
      this.resolve = resolve;
      this.reject = reject;
    });
  }
}

const log: string[] = [];

async function loading(): Promise<void> {
  const loader = new Loader();
  const [a, b] = await Promise.all([loader.load(1), loader.load(2)]);
  log.push(`${a.name} and ${b.name} in ${loader.batches}`);
  try {
    await loader.load(-1);
  } catch (error) {
    log.push((error as Error).message);
  }
}

async function locking(): Promise<void> {
  const mutex = new Mutex();
  const work = async (name: string) => {
    await mutex.acquire();
    log.push(`${name} starts`);
    await null;
    log.push(`${name} ends`);
    mutex.release();
  };
  await Promise.all([work("a"), work("b"), work("c")]);
}

async function sending(): Promise<void> {
  const channel = new Channel<User>();
  const receive = async () => {
    let total = 0;
    for (let i = 0; i < 4; i++) total += (await channel.receive()).id;
    return total;
  };
  const total = receive();
  for (let id = 1; id <= 4; id++) {
    channel.send({ id, name: "" });
    if (id % 2) await null;
  }
  log.push(`total ${await total}`);
}

// Only the first call counts.
async function settlingTwice(): Promise<void> {
  const once = await new Promise<number>((resolve, reject) => {
    resolve(1);
    resolve(2);
    reject(new Error("late"));
    throw new Error("later");
  });
  log.push(`${once}`);
  const thrown = new Promise<number>(() => {
    throw new RangeError("thrown");
  });
  try {
    await thrown;
  } catch (error) {
    log.push(String(error));
  }
}

async function deferring(): Promise<void> {
  const text = new Deferred<string>();
  const failure = new Deferred<number>();
  const both = (async () => {
    const got = await text.promise;
    log.push(got);
    try {
      return await failure.promise;
    } catch (error) {
      return String(error);
    }
  })();
  text.resolve("deferred");
  await null;
  failure.reject("failed");
  log.push(`${await both}`);
}

// What is resolved with a promise waits for that, and has a job for its `then`.
async function resolvingWithPromises(): Promise<void> {
  const order: string[] = [];
  const outer = new Promise<number>((resolve) => {
    resolve(Promise.resolve(5));
  });
  const ticks = (async () => {
    for (let i = 0; i < 5; i++) {
      await null;
      order.push(`tick ${i}`);
    }
  })();
  order.push(`outer ${await outer}`);
  await ticks;
  log.push(order.join(", "));
}

// Functions that only have a name for one of the parameters, or for none.
async function rejecting(): Promise<void> {
  const failing = (message: string): Promise<number> =>
    new Promise((_, reject) => {
      setTimeout(() => reject(new Error(message)), 1);
    });
  for (const message of ["late", "later"]) {
    const promise = failing(message);
    try {
      log.push(`${await promise}`);
    } catch (error) {
      log.push(`${error}`);
    }
  }
}

async function sleeping(): Promise<void> {
  const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
  const later = <T>(value: T, ms: number) =>
    new Promise<T>((resolve) => {
      setTimeout(() => resolve(value), ms);
    });
  const start = later({ id: 9, name: "nine" }, 2);
  await sleep(1);
  log.push((await start).name);
}

export async function main(): Promise<void> {
  await loading();
  await locking();
  await sending();
  await settlingTwice();
  await deferring();
  await resolvingWithPromises();
  await rejecting();
  await sleeping();
  console.log(log.join("\n"));
}
