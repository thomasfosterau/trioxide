// `process.finalization`, which calls functions with the objects that are left when the program ends.

import { invalidArgumentType } from 'internal/errors';
import { provide } from 'internal/optional';

const EVENTS = ['exit', 'beforeExit'];

function createFinalization(process) {
  let registry = null;
  const references = { __proto__: null, exit: [], beforeExit: [] };
  const listeners = { __proto__: null, exit: () => callAll('exit'), beforeExit: () => callAll('beforeExit') };

  function callAll(event) {
    for (const { object, call } of references[event]) {
      const own = object.deref();
      if (own !== undefined) call(own, event);
    }
    references[event] = [];
  }

  function keep(event, isKept) {
    if (references[event].length === 0) return;
    references[event] = references[event].filter(isKept);
    if (references[event].length === 0) process.removeListener(event, listeners[event]);
  }

  function add(event, object, call) {
    if (object === null || (typeof object !== 'object' && typeof object !== 'function')) {
      throw invalidArgumentType('obj', 'of type object', object);
    }
    if (references[event].length === 0) process.on(event, listeners[event]);
    const reference = { object: new WeakRef(object), call };
    registry ??= new FinalizationRegistry((gone) => {
      for (const own of EVENTS) keep(own, (it) => it !== gone);
    });
    registry.register(object, reference, object);
    references[event].push(reference);
  }

  const warned = new Set();
  function warn(name) {
    if (warned.has(name)) return;
    warned.add(name);
    process.emitWarning(
      `process.finalization.${name} is an experimental feature and might change at any time`,
      'ExperimentalWarning',
    );
  }

  return {
    register(object, call) {
      warn('register');
      add('exit', object, call);
    },
    registerBeforeExit(object, call) {
      warn('registerBeforeExit');
      add('beforeExit', object, call);
    },
    unregister(object) {
      warn('unregister');
      registry?.unregister(object);
      for (const event of EVENTS) keep(event, (it) => it.object.deref() !== object);
    },
  };
}

provide('process/finalization', (process) => {
  process.finalization = createFinalization(process);
});
