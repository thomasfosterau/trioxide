// Which test some code belongs to: the async context tells, so that it is known after awaiting too.

import { current, enter } from 'native:async_context';

const KEY = { name: 'test' };

/** Runs the reporters, whose errors no test has caused. */
export const REPORTERS = { name: 'reporters' };

export const currentTest = () => current()?.get(KEY);

/** Makes what runs a function as code of `test`, in the context there is now. */
export function scopeOf(test) {
  const context = new Map(current()).set(KEY, test);
  return (fn, receiver, ...args) => {
    const before = enter(context);
    try {
      return Reflect.apply(fn, receiver, args);
    } finally {
      enter(before);
    }
  };
}
