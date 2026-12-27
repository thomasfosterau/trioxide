// What an async function has while it waits is freed if nothing can wake it, also if it runs as part
// of the caller of a function that returns its promise.
type Layer = (server: Server, next: () => Promise<number>) => Promise<number>;

class Server {
  readonly mark: object = {};
  private readonly wakers: (() => void)[] = [];
  private last: Promise<number> | null = null;
  private readonly layers: Layer[] = [];

  constructor(private readonly waits: boolean) {
    this.layers.push(async (server, next) => server.layers.length + (await next()));
    this.layers.push(async (server, next) => {
      const given = await next();
      await server.wake();
      return given;
    });
  }

  handle(): void {
    this.last = this.run(0);
  }

  get isRunning(): boolean {
    return this.last !== null;
  }

  private async run(index: number): Promise<number> {
    const layer = this.layers[index];
    if (!layer) return this.waits ? this.wake().then(() => index) : index;
    return await layer(this, () => this.run(index + 1));
  }

  private wake(): Promise<void> {
    return new Promise<void>((resolve) => {
      this.wakers.push(resolve);
    });
  }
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

function start(waits: boolean, refs: WeakRef<object>[]): void {
  const server = new Server(waits);
  server.handle();
  if (server.isRunning) refs.push(new WeakRef(server.mark));
}

export async function main(): Promise<void> {
  for (const waits of [true, false]) {
    const refs: WeakRef<object>[] = [];
    for (let i = 0; i < 500; i++) start(waits, refs);
    garbage();
    await new Promise<void>((resolve) => setTimeout(() => resolve(), 1));
    garbage();
    await new Promise<void>((resolve) => setTimeout(() => resolve(), 1));
    for (let i = 0; i < 8; i++) garbage();
    console.log(waits, refs.length, refs.filter((ref) => ref.deref()).length);
  }
}
