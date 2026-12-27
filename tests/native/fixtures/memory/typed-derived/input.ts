// What `then`, `catch` and `finally` make is freed, also if their functions hold what holds the
// promises.

class Loader {
  readonly mark: object = {};
  private readonly pending = new Map<number, Promise<number>>();
  private readonly wakers: ((value: number) => void)[] = [];
  private last: Promise<string> | null = null;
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

function garbage(): void {
  for (let i = 0; i < 30_000; i++) new Loader().describe(-1);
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
    ['local', (refs) => void local(refs)],
  ];
  for (const [name, start] of starts) {
    const refs: WeakRef<object>[] = [];
    for (let i = 0; i < 500; i++) start(refs);
    await new Promise<void>((resolve) => setTimeout(() => resolve(), 1));
    garbage();
    await new Promise<void>((resolve) => setTimeout(() => resolve(), 1));
    garbage();
    console.log(name, refs.length, refs.filter((ref) => ref.deref()).length);
  }
}
