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

  // What the objects look like.
  const plain: any = channel('plain');
  console.log(plain, Object.keys(plain), diagnostics.Channel.name, diagnostics.Channel.length, Object.keys(diagnostics));
  const first = (message: unknown) => {
    console.log('first', message);
    plain.unsubscribe(first);
    plain.subscribe(second);
  };
  const second = (message: unknown) => console.log('second', message);
  plain.subscribe(first);
  plain.subscribe(second);
  console.log(plain._subscribers.length, plain._stores.size, plain instanceof diagnostics.Channel, plain.hasSubscribers);
  plain.publish(1);
  plain.publish(2);
  console.log(plain.unsubscribe(second), plain.unsubscribe(second), plain.unsubscribe(second), plain.hasSubscribers);
  console.log(plain.unbindStore(store), plain.runStores(1, function (this: unknown, x: number) { return [this, x]; }, 'self', 2));
  console.log(new diagnostics.Channel('plain') === plain, new (diagnostics.Channel as any)(5).name);
  try {
    (diagnostics.Channel as any)('plain');
  } catch (error) {
    console.log((error as Error).message);
  }

  // Two stores, the last bound runs first.
  const named = (name: string) => ({
    run(value: unknown, next: () => unknown) {
      console.log('enter', name, value);
      const result = next();
      console.log('leave', name);
      return result;
    },
  });
  const stores = [named('a'), named('b')] as any[];
  plain.bindStore(stores[0]);
  plain.bindStore(stores[1], (data: number) => data * 2);
  plain.bindStore(stores[1], (data: number) => data * 3);
  console.log(plain.runStores(5, () => 'done'));

  // What subscribers and transforms throw comes later.
  const caught: string[] = [];
  const onError = (error: Error) => caught.push(error.message);
  process.on('uncaughtException', onError);
  plain.unbindStore(stores[0]);
  plain.bindStore(stores[1], () => { throw new Error('transform'); });
  plain.subscribe(() => { throw new Error('subscriber'); });
  plain.subscribe(() => console.log('still called'));
  console.log(plain.runStores(5, () => 'done'), caught.length);
  await new Promise((resolve) => setImmediate(resolve));
  process.off('uncaughtException', onError);
  console.log(caught);

  // Tracing with channels of the program's own, and positions of callbacks.
  const parts = Object.fromEntries(['start', 'end', 'asyncStart', 'asyncEnd', 'error'].map((name) => [name, channel(`own:${name}`)]));
  const mine: any = tracingChannel(parts as any);
  console.log(mine.start === parts.start, Object.keys(mine), mine.constructor.name, mine.hasSubscribers);
  for (const bad of [{ ...parts, end: {} }, null, () => {}]) {
    try {
      tracingChannel(bad as never);
    } catch (error) {
      console.log((error as NodeJS.ErrnoException).code, (error as Error).message);
    }
  }
  mine.subscribe({ error: show('error'), end: show('end') });
  console.log(mine.hasSubscribers, mine.unsubscribe({ start: show }));
  const traced = mine.traceCallback(
    function (this: unknown, x: number, done: (error: Error) => void, y: number) {
      console.log('self', this, x, y);
      done.call('caller', new Error('failed'));
      return 'result';
    },
    1, { id: 6 }, 'own', 1, function (this: unknown, error: Error) { console.log('back', this, error.message); }, 2,
  );
  console.log(traced);
  try {
    mine.traceCallback(() => {}, 5, {}, undefined, 1);
  } catch (error) {
    console.log((error as NodeJS.ErrnoException).code);
  }
  try {
    mine.traceCallback(() => { throw new Error('right away'); }, 0, { id: 7 }, undefined, () => {});
  } catch (error) {
    console.log((error as Error).message);
  }
  console.log(await mine.tracePromise(() => ({ then: (resolve: (value: number) => void) => resolve(8) }), { id: 8 }));
}
