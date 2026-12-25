import diagnostics, { channel, hasSubscribers, subscribe, tracingChannel, unsubscribe } from 'node:diagnostics_channel';

type Trace = Record<string, unknown>;

export async function main(): Promise<void> {
  const own = channel('fixture');
  console.log(own.hasSubscribers, own.name, own === channel('fixture'), own instanceof diagnostics.Channel);
  const listen = (message: unknown, name: string | symbol) => console.log('got', message, name);
  subscribe('fixture', listen);
  console.log(hasSubscribers('fixture'), hasSubscribers('other'));
  own.publish({ a: 1 });
  console.log(unsubscribe('fixture', listen), unsubscribe('fixture', listen), own.hasSubscribers);
  own.publish('nobody');
  const symbol = Symbol('own');
  subscribe(symbol, listen);
  channel(symbol).publish(1);
  for (const bad of [() => channel(1 as never), () => own.subscribe(1 as never), () => tracingChannel(1 as never)]) {
    try {
      bad();
    } catch (error) {
      console.log((error as NodeJS.ErrnoException).code, (error as Error).message);
    }
  }

  // Stores.
  const store = {
    current: undefined as unknown,
    run(value: unknown, next: () => unknown) {
      const before = this.current;
      this.current = value;
      try {
        return next();
      } finally {
        this.current = before;
      }
    },
  };
  own.bindStore(store as never, (data) => ({ wrapped: data }) as never);
  console.log(own.runStores(5, function (this: unknown, x: number) { return [store.current, this, x]; }, 'self', 9));
  console.log(own.unbindStore(store as never), store.current);

  // Tracing.
  const tracing = tracingChannel('work');
  console.log(tracing.hasSubscribers, tracing.start.name, tracing.traceSync((x: number) => x + 1, {}, undefined, 1));
  const show = (event: string) => (context: unknown) => {
    const { result, error, id } = context as Trace;
    console.log(event, id, result, (error as Error)?.message);
  };
  const handlers = {
    start: show('start'),
    end: show('end'),
    asyncStart: show('asyncStart'),
    asyncEnd: show('asyncEnd'),
    error: show('error'),
  };
  tracing.subscribe(handlers);
  console.log(tracing.traceSync((x: number) => x * 2, { id: 1 }, undefined, 4));
  try {
    tracing.traceSync(() => { throw new Error('sync'); }, { id: 2 });
  } catch (error) {
    console.log('caught', (error as Error).message);
  }
  console.log(await tracing.tracePromise(async (x: number) => x, { id: 3 }, undefined, 6));
  await tracing.tracePromise(async () => { throw new Error('async'); }, { id: 4 }).catch((e) => console.log(e.message));
  await new Promise<void>((resolve) => {
    tracing.traceCallback(
      (x: number, done: (error: Error | null, value?: number) => void) => setImmediate(() => done(null, x)),
      -1,
      { id: 5 },
      undefined,
      3,
      (_error: Error | null, value?: number) => {
        console.log('called', value);
        resolve();
      },
    );
  });
  console.log(tracing.unsubscribe(handlers), tracing.unsubscribe(handlers), tracing.hasSubscribers);
}
