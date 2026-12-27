// node:events

import {
  AbortError,
  checkBoolean,
  checkFunction,
  codedError,
  invalidArgumentType,
  outOfRange,
} from 'internal/errors';
import { provided } from 'internal/optional';
import {
  methods as nativeMethods,
  once_wrapper as onceWrapper,
  target_listeners as targetListeners,
} from 'native:events';
import { inspect } from 'native:util';

const kCapture = Symbol('kCapture');
const kShapeMode = Symbol('shapeMode');
export const captureRejectionSymbol = Symbol.for('nodejs.rejection');
export const errorMonitor = Symbol('events.errorMonitor');

let defaultMaxListeners = 10;
let capturesRejections = false;

function checkCount(value, name) {
  if (typeof value !== 'number') throw invalidArgumentType(name, 'of type number', value);
  if (!(value >= 0)) throw outOfRange(name, '>= 0', value);
}

// A function and not a class, since older code calls it on objects of its own.
export function EventEmitter(options) {
  EventEmitter.init.call(this, options);
}

EventEmitter.prototype._events = undefined;
EventEmitter.prototype._eventsCount = 0;
EventEmitter.prototype._maxListeners = undefined;

EventEmitter.init = function (options) {
  if (this._events === undefined || this._events === Object.getPrototypeOf(this)._events) {
    this._events = { __proto__: null };
    this._eventsCount = 0;
  }
  this._maxListeners = this._maxListeners || undefined;
  this[kShapeMode] = false;
  if (options?.captureRejections) {
    checkBoolean(options.captureRejections, 'options.captureRejections');
    this[kCapture] = true;
  } else this[kCapture] = capturesRejections;
};

function maxListeners(emitter) {
  return emitter._maxListeners === undefined ? defaultMaxListeners : emitter._maxListeners;
}

function throwUnhandled(emitter, error) {
  if (error instanceof Error) throw error;
  const shown = inspect(error);
  const wrapped = codedError(Error, 'ERR_UNHANDLED_ERROR', `Unhandled error. (${shown})`);
  wrapped.context = error;
  throw wrapped;
}

function handleRejection(emitter, promise, type, args) {
  const then = promise?.then;
  if (typeof then !== 'function') return;
  then.call(promise, undefined, (error) => {
    process.nextTick(() => {
      if (typeof emitter[captureRejectionSymbol] === 'function') {
        emitter[captureRejectionSymbol](error, type, ...args);
        return;
      }
      const captures = emitter[kCapture];
      try {
        emitter[kCapture] = false;
        emitter.emit('error', error);
      } finally {
        emitter[kCapture] = captures;
      }
    });
  });
}

function addListener(emitter, type, listener, isFirst) {
  checkFunction(listener, 'listener');
  let events = emitter._events;
  if (events === undefined) {
    events = emitter._events = { __proto__: null };
    emitter._eventsCount = 0;
  } else if (events.newListener !== undefined) {
    emitter.emit('newListener', type, listener.listener ?? listener);
    // A listener may have replaced them.
    events = emitter._events;
  }
  const existing = events[type];
  if (existing === undefined) {
    events[type] = listener;
    emitter._eventsCount++;
    return emitter;
  }
  let list = existing;
  if (typeof existing === 'function') {
    list = events[type] = isFirst ? [listener, existing] : [existing, listener];
  } else if (isFirst) {
    existing.unshift(listener);
  } else {
    existing.push(listener);
  }
  const most = maxListeners(emitter);
  if (most > 0 && list.length > most && !list.warned) {
    list.warned = true;
    const name = emitter.constructor?.name;
    process.stderr.write(
      `(node:${process.pid}) MaxListenersExceededWarning: Possible EventEmitter memory leak detected. ` +
        `${list.length} ${String(type)} listeners added to [${name}]. MaxListeners is ${most}. ` +
        'Use emitter.setMaxListeners() to increase limit\n',
    );
  }
  return emitter;
}

function removeListener(emitter, type, listener) {
  checkFunction(listener, 'listener');
  const events = emitter._events;
  const list = events?.[type];
  if (list === undefined) return emitter;
  if (list === listener || list.listener === listener) {
    if (--emitter._eventsCount === 0) {
      emitter._events = { __proto__: null };
      return emitter;
    }
    delete events[type];
    if (events.removeListener) emitter.emit('removeListener', type, list.listener ?? listener);
  } else if (typeof list !== 'function') {
    const index = list.findLastIndex((own) => own === listener || own.listener === listener);
    if (index < 0) return emitter;
    if (index === 0) list.shift();
    else list.splice(index, 1);
    if (list.length === 1) events[type] = list[0];
    if (events.removeListener !== undefined) emitter.emit('removeListener', type, listener);
  }
  return emitter;
}

function removeAllListeners(emitter, args) {
  const events = emitter._events;
  if (events === undefined) return emitter;
  const [type] = args;
  if (events.removeListener === undefined) {
    if (args.length === 0) {
      emitter._events = { __proto__: null };
      emitter._eventsCount = 0;
    } else if (events[type] !== undefined) {
      emitter._eventsCount--;
      delete events[type];
    }
    return emitter;
  }
  if (args.length === 0) {
    for (const key of Reflect.ownKeys(events)) {
      if (key !== 'removeListener') emitter.removeAllListeners(key);
    }
    emitter.removeAllListeners('removeListener');
    emitter._events = { __proto__: null };
    emitter._eventsCount = 0;
    return emitter;
  }
  const list = events[type];
  if (typeof list === 'function') emitter.removeListener(type, list);
  else if (list !== undefined) {
    for (const listener of [...list].reverse()) emitter.removeListener(type, listener);
  }
  return emitter;
}

function listeners(emitter, type) {
  const list = emitter._events?.[type];
  if (list === undefined) return [];
  return typeof list === 'function' ? [list] : [...list];
}

const methods = {
  setMaxListeners(n) {
    checkCount(n, 'setMaxListeners');
    this._maxListeners = n;
    return this;
  },
  getMaxListeners() {
    return maxListeners(this);
  },
  emit(type, ...args) {
    const events = this._events;
    if (type === 'error') {
      if (events?.[errorMonitor] !== undefined) this.emit(errorMonitor, ...args);
      if (events?.error === undefined) throwUnhandled(this, args[0]);
    }
    const list = events?.[type];
    if (list === undefined) return false;
    const captures = this[kCapture];
    if (typeof list === 'function') {
      const result = list.apply(this, args);
      if (captures && result != null) handleRejection(this, result, type, args);
      return true;
    }
    for (const listener of [...list]) {
      const result = listener.apply(this, args);
      if (captures && result != null) handleRejection(this, result, type, args);
    }
    return true;
  },
  addListener(type, listener) {
    return addListener(this, type, listener, false);
  },
  prependListener(type, listener) {
    return addListener(this, type, listener, true);
  },
  once(type, listener) {
    checkFunction(listener, 'listener');
    return this.on(type, onceWrapper(this, type, listener));
  },
  prependOnceListener(type, listener) {
    checkFunction(listener, 'listener');
    return this.prependListener(type, onceWrapper(this, type, listener));
  },
  removeListener(type, listener) {
    return removeListener(this, type, listener);
  },
  removeAllListeners(...args) {
    return removeAllListeners(this, args);
  },
  listeners(type) {
    return listeners(this, type).map((listener) => listener.listener ?? listener);
  },
  rawListeners(type) {
    return listeners(this, type);
  },
  listenerCount(type, listener) {
    const list = this._events?.[type];
    if (list === undefined) return 0;
    if (listener != null) {
      const own = typeof list === 'function' ? [list] : list;
      return own.filter((it) => it === listener || it.listener === listener).length;
    }
    return typeof list === 'function' ? 1 : list.length;
  },
  eventNames() {
    return this._eventsCount > 0 ? Reflect.ownKeys(this._events) : [];
  },
};
// The common cases of what a server does several times for each request are in Rust.
[
  methods.emit,
  methods.addListener,
  methods.prependListener,
  methods.removeListener,
  methods.once,
  methods.prependOnceListener,
] = nativeMethods(
  methods,
  kCapture,
  () => defaultMaxListeners,
  handleRejection,
).map((method, index) => Object.defineProperty(method, 'length', { value: index === 0 ? 1 : 2 }));
for (const name of Object.keys(methods)) EventEmitter.prototype[name] = methods[name];
EventEmitter.prototype.on = EventEmitter.prototype.addListener;
EventEmitter.prototype.off = EventEmitter.prototype.removeListener;

/** Calls `aborted` once a signal aborts. Returns what undoes it. */
function onAbort(signal, aborted) {
  if (!signal) return () => {};
  signal.addEventListener('abort', aborted, { once: true });
  return () => signal.removeEventListener('abort', aborted);
}

/** Calls a listener once a signal aborts, or soon if it did. Disposing of the result undoes that. */
export function addAbortListener(signal, listener) {
  if (signal === undefined || signal === null || typeof signal !== 'object' || !('aborted' in signal)) {
    throw invalidArgumentType('signal', 'an instance of AbortSignal', signal);
  }
  checkFunction(listener, 'listener');
  let forget = () => {};
  if (signal.aborted) queueMicrotask(() => listener());
  else forget = onAbort(signal, listener);
  return { __proto__: null, [Symbol.dispose]: forget };
}

/** A promise of the next event, with its arguments. */
export async function once(emitter, name, options = {}) {
  const { signal } = options;
  if (signal?.aborted) throw new AbortError(undefined, { cause: signal.reason });
  return new Promise((resolve, reject) => {
    if (typeof emitter.on !== 'function') {
      if (typeof emitter.addEventListener !== 'function') {
        throw invalidArgumentType('emitter', 'an instance of EventEmitter', emitter);
      }
      emitter.addEventListener(name, (event) => resolve([event]), { once: true });
      return;
    }
    let forget = () => {};
    const fired = (...args) => {
      emitter.removeListener('error', failed);
      forget();
      resolve(args);
    };
    const failed = (error) => {
      emitter.removeListener(name, fired);
      forget();
      reject(error);
    };
    emitter.once(name, fired);
    if (name !== 'error') emitter.once('error', failed);
    forget = onAbort(signal, () => {
      emitter.removeListener(name, fired);
      emitter.removeListener('error', failed);
      reject(new AbortError(undefined, { cause: signal.reason }));
    });
  });
}

/** An async iterator over the events of an emitter. */
export function on(emitter, name, options = {}) {
  const { signal, close = [] } = options;
  if (signal?.aborted) throw new AbortError(undefined, { cause: signal.reason });
  const events = [];
  const waiting = [];
  let error = null;
  let isDone = false;
  const received = (...args) => {
    if (waiting.length > 0) waiting.shift().resolve({ value: args, done: false });
    else events.push(args);
  };
  const failed = (reason) => {
    if (waiting.length > 0) waiting.shift().reject(reason);
    else error = { reason };
    iterator.return();
  };
  const finish = () => iterator.return();
  const iterator = {
    next() {
      if (events.length > 0) return Promise.resolve({ value: events.shift(), done: false });
      if (error !== null) {
        const { reason } = error;
        error = null;
        return Promise.reject(reason);
      }
      if (isDone) return Promise.resolve({ value: undefined, done: true });
      return new Promise((resolve, reject) => waiting.push({ resolve, reject }));
    },
    return() {
      isDone = true;
      forget();
      emitter.removeListener(name, received);
      emitter.removeListener('error', failed);
      for (const other of close) emitter.removeListener(other, finish);
      for (const { resolve } of waiting.splice(0)) resolve({ value: undefined, done: true });
      return Promise.resolve({ value: undefined, done: true });
    },
    throw(reason) {
      failed(reason);
    },
    [Symbol.asyncIterator]() {
      return this;
    },
  };
  const forget = onAbort(signal, () => failed(new AbortError(undefined, { cause: signal.reason })));
  emitter.on(name, received);
  if (name !== 'error') emitter.on('error', failed);
  for (const other of close) emitter.on(other, finish);
  return iterator;
}

export function listenerCount(emitter, type) {
  return emitter.listenerCount(type);
}

export function getEventListeners(emitter, type) {
  if (typeof emitter.listeners === 'function') return emitter.listeners(type);
  const listeners = targetListeners(emitter, type);
  if (listeners === undefined) {
    throw invalidArgumentType('emitter', 'an instance of EventEmitter or EventTarget', emitter);
  }
  return listeners;
}

export function getMaxListeners(emitter) {
  return maxListeners(emitter);
}

export function setMaxListeners(n = defaultMaxListeners, ...emitters) {
  checkCount(n, 'setMaxListeners');
  if (emitters.length === 0) defaultMaxListeners = n;
  for (const emitter of emitters) emitter.setMaxListeners?.(n);
}

Object.defineProperty(EventEmitter, 'defaultMaxListeners', {
  enumerable: true,
  get: () => defaultMaxListeners,
  set(value) {
    checkCount(value, 'defaultMaxListeners');
    defaultMaxListeners = value;
  },
});
Object.defineProperty(EventEmitter, 'captureRejections', {
  enumerable: true,
  get: () => capturesRejections,
  set(value) {
    checkBoolean(value, 'EventEmitter.captureRejections');
    capturesRejections = value;
  },
});
Object.assign(EventEmitter, {
  EventEmitter,
  addAbortListener,
  captureRejectionSymbol,
  errorMonitor,
  getEventListeners,
  getMaxListeners,
  listenerCount,
  on,
  once,
  setMaxListeners,
  usingDomains: false,
});

/** It's only there if the program names it. */
export const EventEmitterAsyncResource = provided('events/asyncResource')?.(EventEmitter);
if (EventEmitterAsyncResource !== undefined) EventEmitter.EventEmitterAsyncResource = EventEmitterAsyncResource;

export const { init, usingDomains } = EventEmitter;
export { capturesRejections as captureRejections, defaultMaxListeners };
export default EventEmitter;
