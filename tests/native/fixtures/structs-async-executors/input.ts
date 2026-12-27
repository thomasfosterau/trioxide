// `new Promise(…)` whose function is written there, which Rust gets as a closure.
const log = (...it: unknown[]): void => console.log(...it);
function sleep(ms: number): Promise<string> {
  return new Promise((resolve) => {
    setTimeout(() => resolve(`slept ${ms}`), ms);
  });
}
const plain = (value: number) => new Promise<number>((resolve) => resolve(value));
class Gate {
  #open: (() => void) | undefined;
  readonly opened: Promise<void>;
  count = 0;
  constructor() {
    this.opened = new Promise<void>((resolve) => {
      this.#open = resolve;
      this.count += 1;
    });
  }
  open(): void {
    this.#open?.();
  }
}
async function run(): Promise<void> {
  log(await sleep(2), await plain(3));
  let made = 0;
  const failing = new Promise<number>((_, reject) => {
    made += 1;
    reject(new RangeError("no"));
  });
  await failing.catch((error: Error) => log(error.message, made));
  const thrown = new Promise<number>(() => {
    made += 1;
    throw new TypeError("thrown");
  });
  await thrown.catch((error: Error) => log(error.name, made));
  // Too late to change anything.
  const late = new Promise<number>((resolve) => {
    resolve(1);
    resolve(2);
    throw new Error("ignored");
  });
  log(await late);
  const early = new Promise<string>((resolve, reject) => {
    if (made > 1) {
      resolve("early");
      return;
    }
    reject(new Error("never"));
  });
  log(await early);
  const other = new Promise<string>(function (resolve) {
    resolve(sleep(1));
  });
  log(await other);
  const { promise, resolve } = Promise.withResolvers<number>();
  resolve(5);
  log(await new Promise((done) => promise.then(done)));
  const gate = new Gate();
  setTimeout(() => gate.open(), 1);
  log(await gate.opened, gate.count);
  await new Promise<void>((done, fail) => {
    process.nextTick((error?: Error) => (error ? fail(error) : done()));
  });
  let kept: ((value: number) => void) | undefined;
  const held = new Promise<number>((resolve) => (kept = resolve));
  log(typeof kept, kept?.length, kept?.name);
  kept?.(9);
  log(await held);
  const list = [3, 1, 2].map((it) => new Promise<number>((resolve) => setTimeout(resolve, it, it * 2)));
  log(await Promise.all(list));
  const asynchronous = await new Promise<number>(async (resolve) => {
    await null;
    resolve(8);
  });
  log(asynchronous);
  function withArguments(..._rest: number[]): Promise<number> {
    return new Promise(function () {
      arguments[0](arguments.length);
    });
  }
  log(await withArguments(1));
  await new Promise<number>((resolve, reject, ...more: unknown[]) => resolve(more.length)).then(log);
  await new Promise<number>((resolve = () => {}, { name } = () => {}) => (log(name === ""), resolve(1))).then(log);
}

let evaluated = 0;

/** Parameters with defaults, the function's own name, and a rejection that comes too late. */
async function parameters(): Promise<void> {
  const defaulted = new Promise<number>((resolve, reject = (evaluated++, () => {})) => resolve(evaluated));
  const named = new Promise<number>(function executor(resolve, _reject) {
    resolve(executor.length);
  });
  let late: ((error: Error) => void) | undefined;
  const settled = new Promise<number>((resolve, reject) => {
    resolve(4);
    late = reject;
  });
  late?.(new Error('late'));
  log(await defaulted, await named, await settled);
}

/** What the function changes around it, also in a loop and in one within another. */
async function nested(items: string[]): Promise<number> {
  let total = 0;
  for (const item of items) {
    await new Promise<void>((resolve, reject) => {
      total += item.length;
      new Promise<number>((inner) => {
        total += 1;
        queueMicrotask(() => inner(total));
      }).then((value) => {
        total = value * 2;
        resolve();
      }, reject);
    });
  }
  return total;
}

/** A class of the program's own that has the name. */
function own(): void {
  const Promise = class {
    constructor(executor: (first: number, second: number) => void) {
      executor(1, 2);
    }
  };
  new Promise((first, second) => log('own', first, second));
}

export async function main() {
  await run();
  await parameters();
  log(await nested(['a', 'bcd']));
  own();
}
