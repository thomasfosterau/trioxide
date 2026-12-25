// The ids of asynchronous operations, and the hooks that hear of them (`node:async_hooks`). The runtime
// tells of its own operations and of promises, `AsyncResource` of those of programs.

import { codedError } from 'internal/errors';
import { provide } from 'internal/optional';
import { end, hear_promises, set_hook } from 'native:async_context';

const EVENTS = ['init', 'before', 'after', 'destroy', 'promiseResolve'];

let lastId = 1;
/** What runs outside of any operation that has an id */
const outermost = { id: 0, trigger: 0, resource: {} };
/** The operations that run now, the innermost last */
const stack = [outermost];
/** The enabled hooks: a new list for each change, as hooks may change it while they are called */
let hooks = [];
let callbackOf;
const promises = new WeakMap();

function emit(event, ...args) {
  for (const hook of hooks) {
    try {
      callbackOf(hook, event)?.apply(hook, args);
    } catch (error) {
      // Nothing can go on from an error in a hook.
      process.stderr.write(`${error?.stack ?? `Error: ${error}`}\n`);
      process.exit(1);
    }
  }
}

const executing = () => stack.at(-1);

/** Numbers an operation, and tells of it. */
function init(type, resource = {}, trigger = executing().id) {
  const operation = { id: ++lastId, trigger, resource };
  emit('init', operation.id, type, trigger, resource);
  return operation;
}

function before(operation) {
  stack.push(operation);
  emit('before', operation.id);
}

function after(operation) {
  emit('after', operation.id);
  if (executing().id === operation.id) stack.pop();
}

function destroy({ id }) {
  emit('destroy', id);
}

/** The operation of a promise. Its hooks may have missed how it began. */
function ofPromise(promise, parent) {
  let operation = promises.get(promise);
  if (operation === undefined) {
    const trigger = parent === undefined ? executing().id : ofPromise(parent).id;
    operation = { id: ++lastId, trigger };
    promises.set(promise, operation);
  }
  return operation;
}

/** Tells of the promises that nothing can reach any more. Made when a hook asks for that. */
let collected;

const heard = {
  init,
  before,
  after,
  destroy,
  thrown() {
    while (stack.length > 1) after(executing());
  },
  promiseInit(promise, parent) {
    const { id, trigger } = ofPromise(promise, parent);
    emit('init', id, 'PROMISE', trigger, promise);
    collected?.register(promise, { id });
  },
  promiseBefore: (promise) => before({ ...ofPromise(promise), resource: promise }),
  promiseAfter: (promise) => after(ofPromise(promise)),
  promiseSettled: (promise) => emit('promiseResolve', ofPromise(promise).id),
};
set_hook((event, ...args) => heard[event](...args));

function change(list) {
  hooks = list;
  if (hooks.some((hook) => callbackOf(hook, 'destroy'))) collected ??= new FinalizationRegistry(destroy);
  hear_promises(hooks.length > 0);
}

class AsyncHook {
  #callbacks = {};

  static {
    callbackOf = (hook, event) => hook.#callbacks[event];
  }

  constructor(callbacks) {
    for (const event of EVENTS) {
      const callback = callbacks[event];
      if (callback !== undefined && typeof callback !== 'function') {
        throw codedError(TypeError, 'ERR_ASYNC_CALLBACK', `hook.${event} must be a function`);
      }
      this.#callbacks[event] = callback;
    }
  }

  enable() {
    if (!hooks.includes(this)) change([...hooks, this]);
    return this;
  }

  disable() {
    change(hooks.filter((hook) => hook !== this));
    return this;
  }
}

const createHook = (callbacks) => new AsyncHook(callbacks);
const executionAsyncId = () => executing().id;
const triggerAsyncId = () => executing().trigger;
const executionAsyncResource = () => executing().resource;

/** Tells of an `AsyncResource`, which is over once the program can't use it any more. */
function initResource(type, resource, trigger, isDestroyedByProgram) {
  if (hooks.length > 0 && type === '') {
    lastId++;
    throw codedError(TypeError, 'ERR_ASYNC_TYPE', `Invalid name for async "type": ${type}`);
  }
  const operation = init(type, resource, trigger);
  if (!isDestroyedByProgram) collected?.register(resource, { id: operation.id }, operation);
  // It would keep the resource.
  operation.resource = undefined;
  return operation;
}

function destroyResource(operation) {
  collected?.unregister(operation);
  end(operation);
}

provide('async_hooks', {
  after, before, createHook, destroyResource, executionAsyncId, executionAsyncResource, initResource, triggerAsyncId,
});
