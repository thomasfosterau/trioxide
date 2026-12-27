// The functions that settle promises are freed with what waits for those, also if that is what
// holds the functions.

class Channel {
  readonly mark: object = {};
  readonly takers: ((value: number) => void)[] = [];
  private pending: Promise<number> | null = null;

  receive(): Promise<number> {
    return new Promise((resolve) => this.takers.push(resolve));
  }

  // Waits for something that only this channel can send.
  async forever(): Promise<number> {
    return (await this.receive()) + this.takers.length;
  }

  keep(): void {
    this.pending = this.forever();
  }

  get isWaiting(): boolean {
    return this.pending !== null;
  }
}

interface Owner {
  mark: object;
  settle: ((owner: Owner) => void) | null;
  promise: Promise<Owner> | null;
}

function own(isSettled: boolean): Owner {
  const owner: Owner = { mark: {}, settle: null, promise: null };
  owner.promise = new Promise((resolve) => {
    owner.settle = resolve;
  });
  if (isSettled) owner.settle!(owner);
  return owner;
}

async function local(refs: WeakRef<object>[]): Promise<void> {
  const channel = new Channel();
  refs.push(new WeakRef(channel.mark));
  const it = await channel.receive();
  channel.takers.length = it;
}

function garbage(): void {
  for (let i = 0; i < 30_000; i++) own(true);
}

export async function main(): Promise<void> {
  const starts: [string, (refs: WeakRef<object>[]) => void][] = [
    ['waiting', (refs) => {
      const channel = new Channel();
      void channel.forever();
      refs.push(new WeakRef(channel.mark));
    }],
    ['kept', (refs) => {
      const channel = new Channel();
      channel.keep();
      if (channel.isWaiting) refs.push(new WeakRef(channel.mark));
    }],
    ['local', (refs) => void local(refs)],
    ['pending', (refs) => refs.push(new WeakRef(own(false).mark))],
    ['settled', (refs) => refs.push(new WeakRef(own(true).mark))],
  ];
  for (const [name, start] of starts) {
    const refs: WeakRef<object>[] = [];
    for (let i = 0; i < 500; i++) start(refs);
    await new Promise<void>((resolve) => setTimeout(() => resolve(), 1));
    garbage();
    console.log(name, refs.length, refs.filter((ref) => ref.deref()).length);
  }
}
