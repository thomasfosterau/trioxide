import {
  AsyncResource,
  asyncWrapProviders,
  createHook,
  executionAsyncId,
  executionAsyncResource,
  triggerAsyncId,
} from 'node:async_hooks';
import { stat } from 'node:fs';

const lines: string[] = [];
let first = 0;

/** Ids count from the first one here. */
const shown = (id: number) => (id === 0 ? 'none' : id - first);
const note = (...values: unknown[]) => void lines.push(values.join(' '));
/** The classes of other resources are Node's own. */
const kindOf = ({ constructor: { name } }: object) => (/^(Timeout|Immediate|Promise)$/.test(name) ? name : '');
const here = (label: string) =>
  note(label, shown(executionAsyncId()), 'from', shown(triggerAsyncId()), kindOf(executionAsyncResource()));

const wait = (delay: number) => new Promise<void>((resolve) => setTimeout(resolve, delay));

function tryIt(label: string, run: () => unknown): void {
  try {
    note(label, run());
  } catch (error) {
    const { name, code, message } = error as NodeJS.ErrnoException;
    note(label, name, code, message);
  }
}

/** Runs something from a timer, with the events of what it causes. */
async function observe(label: string, run: () => void): Promise<void> {
  const destroyed: number[] = [];
  const types = new Map<number, string>();
  const hook = createHook({
    init(id, type, trigger, resource: object) {
      types.set(id, type);
      note('init', shown(id), type, 'from', shown(trigger), kindOf(resource));
    },
    before: (id) => note('before', shown(id), types.get(id)),
    after: (id) => note('after', shown(id)),
    destroy: (id) => void destroyed.push(id),
    promiseResolve: (id) => note('resolve', shown(id)),
  });
  await wait(1);
  note(`--- ${label}`);
  setTimeout(() => {
    first = executionAsyncId();
    hook.enable();
    run();
  }, 1);
  await wait(30);
  hook.disable();
  // When promises are destroyed depends on the garbage collector.
  const known = destroyed.filter((id) => types.has(id) && types.get(id) !== 'PROMISE');
  note('destroyed', ...known.map((id) => `${types.get(id)}-${shown(id)}`).sort());
}

export async function main(): Promise<void> {
  await observe('queues', () => {
    here('timer');
    process.nextTick(() => here('tick'));
    queueMicrotask(() => here('microtask'));
    setImmediate(() => here('immediate'));
    const timer = setTimeout(() => {
      here('timeout');
      note(executionAsyncResource() === timer);
    }, 1);
    clearTimeout(setTimeout(() => {}, 1000));
  });
  await observe('interval', () => {
    let count = 0;
    const interval = setInterval(() => {
      here('interval');
      if (++count === 2) clearInterval(interval);
    }, 1);
  });
  await observe('then', () => {
    Promise.resolve(1).then(() => here('then'));
    new Promise((_, reject) => reject(1)).catch(() => here('catch')).finally(() => here('finally'));
  });
  await observe('await', () => {
    void (async () => {
      here('start');
      await 1;
      here('first');
      await Promise.resolve();
      here('second');
      return Promise.resolve(3);
    })();
  });
  await observe('files', () => stat('.', () => here('stat')));
  await observe('resources', () => {
    const resource = new AsyncResource('MINE');
    note(shown(resource.asyncId()), shown(resource.triggerAsyncId()));
    const result = resource.runInAsyncScope(
      function (this: string, own: number) {
        here(this);
        note(executionAsyncResource() === resource);
        return own + 1;
      },
      'scope',
      1,
    );
    note(result);
    tryIt('throws', () =>
      resource.runInAsyncScope(() => {
        throw new Error('inside');
      }),
    );
    here('after');
    resource.emitDestroy();
    const child = new AsyncResource('CHILD', { triggerAsyncId: resource.asyncId(), requireManualDestroy: true });
    child.bind(() => here('bound'))();
    tryIt('type', () => new AsyncResource(''));
    tryIt('trigger', () => new AsyncResource('MINE', { triggerAsyncId: 'x' as unknown as number }));
    tryIt('hook', () => createHook({ before: 1 as unknown as () => void }));
  });
  await wait(1);
  // What throws is over too.
  const events: string[] = [];
  const hook = createHook({ before: () => void events.push('before'), after: () => void events.push('after') });
  process.once('uncaughtException', (error) => {
    hook.disable();
    events.push(error.message);
  });
  setImmediate(() => {
    hook.enable();
    process.nextTick(() => {
      throw new Error('nobody catches');
    });
  });
  await wait(5);
  note(...events, shown(executionAsyncId()));
  note(asyncWrapProviders.PROMISE, Object.keys(asyncWrapProviders).length);
  console.log(lines.join('\n'));
}
