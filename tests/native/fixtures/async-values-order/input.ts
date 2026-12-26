// The order in which code runs when async functions are values, whose awaited calls make no
// promise in compiled programs.

import { AsyncLocalStorage } from 'node:async_hooks';

const log: string[] = [];
type Step = (label: string, left: number) => Promise<unknown>;
type Either = (label: string) => unknown;

/** Notes each turn of the microtask queue until told to stop. */
function ticks(): () => void {
  let runs = true;
  let count = 0;
  void (async () => {
    while (runs && count < 200) {
      log.push(String(count++));
      await null;
    }
  })();
  return () => {
    runs = false;
  };
}

function flush(title: string): void {
  console.log(title, log.splice(0).join(' '));
}

const steps: Record<string, Step> = {
  plain: async (label) => label,
  waits: async (label) => {
    await null;
    return label;
  },
  nested: async (label, left) => {
    log.push(`${label}${left}`);
    if (left > 0) await steps.nested(label, left - 1);
    log.push(`${label}/${left}`);
    return left;
  },
  promise: async (label) => Promise.resolve(label),
  thenable: async (label) => ({
    then(done: (value: string) => void) {
      log.push('then');
      done(`${label} thenable`);
    },
  }),
  throws: async (label) => {
    throw new Error(label);
  },
  later: async (label) => {
    await null;
    throw new Error(label);
  },
  passes: (label, left) => steps.nested(label, left),
};

async function order(): Promise<void> {
  for (const name of Object.keys(steps)) {
    const stop = ticks();
    try {
      log.push(`got ${await steps[name](name, 2)}`);
    } catch (error) {
      log.push(`caught ${(error as Error).message}`);
    }
    stop();
    await null;
    flush(name);
  }
}

async function together(): Promise<void> {
  const step: Step = async (label, left) => {
    for (; left > 0; left--) {
      log.push(label + left);
      await steps.waits(label, 0);
    }
    return label;
  };
  const kept = [step, steps.nested];
  const results = await Promise.all([kept[0]('a', 3), kept[1]('b', 3), kept[0]('c', 2)]);
  flush(`together ${results.join()}`);
}

async function mixed(): Promise<void> {
  const kinds: Either[] = [
    (label) => label,
    async (label) => `${label}!`,
    (label) => Promise.reject(new Error(label)),
    (label) => {
      if (label) throw new Error(`sync ${label}`);
      return undefined;
    },
  ];
  for (const [index, kind] of kinds.entries()) {
    const stop = ticks();
    try {
      log.push(String(await kind(`k${index}`)));
    } catch (error) {
      log.push((error as Error).message);
    }
    stop();
    flush(`mixed ${index}`);
  }
  // An error in what isn't async is thrown at once.
  try {
    void kinds[3]('now');
  } catch (error) {
    console.log((error as Error).message);
  }
}

const store = new AsyncLocalStorage<string>();
async function contexts(): Promise<void> {
  const seen: Step[] = [
    async (label) => {
      await null;
      log.push(`${label} ${store.getStore()}`);
      return store.run('inner', async () => {
        await seen[1](label, 0);
        log.push(`${label} ${store.getStore()}`);
      });
    },
    async (label) => {
      log.push(`${label}: ${store.getStore()}`);
      store.enterWith('entered');
      await null;
      log.push(`${label}: ${store.getStore()}`);
    },
  ];
  await store.run('outer', async () => {
    await seen[0]('one', 0);
    log.push(`after ${store.getStore()}`);
    await seen[1]('two', 0);
    log.push(`after ${store.getStore()}`);
  });
  flush('contexts');
}

// Infinite recursion rejects, however the calls are made.
async function depth(): Promise<void> {
  const calls: Step[] = [async (label, left) => 1 + Number(await calls[0](label, left + 1))];
  try {
    await calls[0]('deep', 0);
  } catch (error) {
    console.log((error as Error).name);
  }
  const sum: Step[] = [async (label, left) => (left ? 1 + Number(await sum[0](label, left - 1)) : 0)];
  console.log(await sum[0]('sum', 3000));
}

// One that never goes on, and generators that await such calls.
async function others(): Promise<void> {
  const never: Step[] = [() => new Promise(() => {}), async (label) => never[0](label, 0)];
  void (async () => {
    await never[1]('never', 0);
    console.log('unreachable');
  })();
  async function* values(): AsyncGenerator<unknown> {
    try {
      yield await steps.waits('first', 0);
      yield await steps.nested('second', 1);
      yield await steps.later('third', 0);
    } finally {
      await steps.nested('finally', 1);
    }
  }
  try {
    for await (const value of values()) log.push(String(value));
  } catch (error) {
    log.push((error as Error).message);
  }
  flush('generator');
}

export async function main(): Promise<void> {
  await order();
  await together();
  await mixed();
  await contexts();
  await depth();
  await others();
}
