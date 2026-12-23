// node:timers/promises

import { AbortError, invalidArgumentType } from 'internal/errors';

const globals = globalThis;

function wait(start, stop, value, options) {
  const { signal, ref = true } = options;
  if (typeof ref !== 'boolean') {
    return Promise.reject(invalidArgumentType('options.ref', 'of type boolean', ref));
  }
  const aborted = () => new AbortError(undefined, { cause: signal.reason });
  if (signal?.aborted) return Promise.reject(aborted());
  return new Promise((resolve, reject) => {
    const timer = start(() => {
      signal?.removeEventListener('abort', cancel);
      resolve(value);
    });
    const cancel = () => {
      stop(timer);
      reject(aborted());
    };
    if (!ref) timer.unref();
    signal?.addEventListener('abort', cancel, { once: true });
  });
}

export function setTimeout(delay, value, options = {}) {
  return wait((done) => globals.setTimeout(done, delay), globals.clearTimeout, value, options);
}

export function setImmediate(value, options = {}) {
  return wait((done) => globals.setImmediate(done), globals.clearImmediate, value, options);
}

export async function* setInterval(delay, value, options = {}) {
  const { signal, ref = true } = options;
  const aborted = () => new AbortError(undefined, { cause: signal.reason });
  if (signal?.aborted) throw aborted();
  let due = 0;
  let wake;
  const timer = globals.setInterval(() => {
    due++;
    wake?.();
  }, delay);
  if (!ref) timer.unref();
  const cancel = () => {
    globals.clearInterval(timer);
    wake?.();
  };
  signal?.addEventListener('abort', cancel, { once: true });
  try {
    while (!signal?.aborted) {
      if (due === 0) await new Promise((resolve) => (wake = resolve));
      for (; due > 0; due--) yield value;
    }
    throw aborted();
  } finally {
    globals.clearInterval(timer);
    signal?.removeEventListener('abort', cancel);
  }
}

export const scheduler = {
  wait: (delay, options) => setTimeout(delay, undefined, options),
  yield: () => setImmediate(),
};

export default { scheduler, setImmediate, setInterval, setTimeout };
