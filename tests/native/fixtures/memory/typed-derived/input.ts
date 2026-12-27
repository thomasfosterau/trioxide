// What `then`, `catch` and `finally` make is freed, also if their functions hold what holds the
// promises.

// Has the promise that it came from.
class Chain {
  constructor(
    readonly from: Promise<Chain>,
    readonly loader: Loader,
  ) {}
}

class Loader {
  readonly mark: object = {};
  private readonly pending = new Map<number, Promise<number>>();
  private readonly wakers: ((value: number) => void)[] = [];
  private last: Promise<string> | null = null;
  private itself: Promise<Loader> | null = null;
  private count = 0;

  private start(id: number): Promise<number> {
    return new Promise((resolve) => {
      this.wakers.push(resolve);
      if (id < 0) resolve(id);
    });
  }

  // Settled at once if the id is negative.
  load(id: number): Promise<number> {
    const promise = this.start(id).finally(() => this.pending.delete(id + 1));
    this.pending.set(id, promise);
    return promise;
  }

  // The functions hold the loader, which holds the promise.
  describe(id: number): void {
    this.last = this.load(id)
      .then((it) => it + this.pending.size)
      .then((it) => {
        this.count++;
        return `${it}`;
      });
  }

  recover(id: number): void {
    this.last = this.load(id)
      .then((it): number => {
        throw new Error(`${it} of ${this.count}`);
      })
      .catch((error: Error) => error.message + this.wakers.length);
  }

  // A promise that waits for another one that the function returns.
  chain(id: number): void {
    this.last = this.load(-1).then(() => this.load(id)).then((it) => `${it} ${this.count}`);
  }

  // What it is for leads back to the loader.
  settleWithItself(id: number): void {
    this.itself = this.load(id).then((): Loader => this);
    this.last = this.itself.then((it) => `${it.count}`);
  }

  settleWithChain(id: number, refs: WeakRef<object>[]): void {
    refs.push(new WeakRef(this.mark));
    const made: Promise<Chain> = this.load(id).then((): Chain => new Chain(made, this));
    made.then((it) => (this.count += it.from === made ? 1 : 0));
  }

  get isWaiting(): boolean {
    return this.last !== null;
  }
}

async function local(refs: WeakRef<object>[]): Promise<void> {
  const loader = new Loader();
  refs.push(new WeakRef(loader.mark));
  const it = await loader.load(1).then((it) => it + 1);
  loader.describe(it);
}

class Pair {
  other: Pair | null = null;
}

// Has the collector run.
function garbage(): void {
  for (let i = 0; i < 100_000; i++) {
    const pair = new Pair();
    pair.other = new Pair();
    pair.other.other = pair;
  }
}

function start(use: (loader: Loader) => void, refs: WeakRef<object>[]): void {
  const loader = new Loader();
  use(loader);
  if (loader.isWaiting) refs.push(new WeakRef(loader.mark));
}

export async function main(): Promise<void> {
  const starts: [string, (refs: WeakRef<object>[]) => void][] = [
    ['then', (refs) => start((loader) => loader.describe(1), refs)],
    ['then of a settled one', (refs) => start((loader) => loader.describe(-1), refs)],
    ['catch', (refs) => start((loader) => loader.recover(1), refs)],
    ['catch of a settled one', (refs) => start((loader) => loader.recover(-1), refs)],
    ['another promise', (refs) => start((loader) => loader.chain(1), refs)],
    ['another settled one', (refs) => start((loader) => loader.chain(-1), refs)],
    ['itself', (refs) => start((loader) => loader.settleWithItself(-1), refs)],
    ['itself later', (refs) => start((loader) => loader.settleWithItself(1), refs)],
    ['chain', (refs) => start((loader) => loader.settleWithChain(1, refs), [])],
    ['local', (refs) => void local(refs)],
  ];
  for (const [name, start] of starts) {
    const refs: WeakRef<object>[] = [];
    for (let i = 0; i < 500; i++) start(refs);
    // The collector looks at them while they wait, too.
    garbage();
    await new Promise<void>((resolve) => setTimeout(() => resolve(), 1));
    garbage();
    await new Promise<void>((resolve) => setTimeout(() => resolve(), 1));
    for (let i = 0; i < 8; i++) garbage();
    console.log(name, refs.length, refs.filter((ref) => ref.deref()).length);
  }
}
