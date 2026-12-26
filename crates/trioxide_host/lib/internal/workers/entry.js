// What workerd gets of a program that runs as a Cloudflare Worker. A module that trioxide adds to the
// program calls `start` with the exports of its entry.

import { bindings, fromClass, toEngine, toProgram } from 'internal/workers/bridge';
import { create_function, create_object, set_hooks } from 'native:workers';

const HANDLERS = ['connect', 'email', 'fetch', 'queue', 'scheduled', 'tail', 'tailStream', 'test', 'trace'];

/** The engine's value for one that the entry exports: a class or an object with handlers. */
function fromExport(value) {
  if (typeof value === 'function') return fromClass(value, (context) => new value(toProgram(context), bindings()));
  if (typeof value !== 'object' || value === null) return value;
  const own = [];
  for (const kind of HANDLERS) if (typeof value[kind] === 'function') own.push(kind, fromHandler(value, kind));
  return create_object(own);
}

function fromHandler(object, kind) {
  return create_function((_, [event, , context]) => {
    try {
      return toEngine(object[kind](toProgram(event), bindings(), toProgram(context)));
    } catch (error) {
      throw toEngine(error);
    }
  });
}

export function start(worker) {
  set_hooks(
    () => create_object(Object.keys(worker).flatMap((name) => [name, fromExport(worker[name])])),
    toProgram,
  );
}
