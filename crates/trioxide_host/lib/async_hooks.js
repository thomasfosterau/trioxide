// node:async_hooks: the contexts and what binds functions to them. Ids and hooks are in
// `internal/async_hooks`, for programs that name them.

import { checkFunction, codedError, invalidArgumentType } from 'internal/errors';
import { provided } from 'internal/optional';
import { current, enter } from 'native:async_context';

// A context is a map from each storage to its store, which only `disable` changes once it is one.

export class AsyncLocalStorage {
  #defaultValue;
  #name;

  constructor({ defaultValue, name = '' } = {}) {
    this.#defaultValue = defaultValue;
    this.#name = `${name}`;
  }

  static bind(fn) {
    return AsyncResource.bind(fn);
  }

  static snapshot() {
    return AsyncLocalStorage.bind((run, ...args) => run(...args));
  }

  get name() {
    return this.#name;
  }

  enterWith(store) {
    enter(new Map(current()).set(this, store));
  }

  run(store, callback, ...args) {
    const before = enter(new Map(current()).set(this, store));
    try {
      return callback(...args);
    } finally {
      enter(before);
    }
  }

  exit(callback, ...args) {
    return this.run(undefined, callback, ...args);
  }

  getStore() {
    const context = current();
    return context?.has(this) ? context.get(this) : this.#defaultValue;
  }

  disable() {
    current()?.delete(this);
  }
}

const hooks = provided('async_hooks');
let lastId = 1;
let executing = 1;

/** The code of an asynchronous operation, which runs in the context the resource was made in. */
export class AsyncResource {
  #id;
  #trigger;
  #context = current();
  #operation;

  constructor(type, options = {}) {
    if (typeof type !== 'string') throw invalidArgumentType('type', 'of type string', type);
    const own = typeof options === 'number' ? { triggerAsyncId: options } : options;
    const trigger = own.triggerAsyncId ?? hooks?.executionAsyncId() ?? executing;
    if (!Number.isSafeInteger(trigger) || trigger < -1) {
      throw codedError(RangeError, 'ERR_INVALID_ASYNC_ID', `Invalid triggerAsyncId value: ${trigger}`);
    }
    this.#trigger = trigger;
    if (hooks === undefined) this.#id = ++lastId;
    else {
      this.#operation = hooks.initResource(type, this, trigger, Boolean(own.requireManualDestroy));
      this.#id = this.#operation.id;
    }
  }

  static bind(fn, type = undefined, thisArg = undefined) {
    return new AsyncResource(type || fn?.name || 'bound-anonymous-fn').bind(fn, thisArg);
  }

  runInAsyncScope(fn, thisArg, ...args) {
    const before = enter(this.#context);
    const outer = executing;
    executing = this.#id;
    const operation = this.#operation && { ...this.#operation, resource: this };
    if (operation) hooks.before(operation);
    try {
      return Reflect.apply(fn, thisArg, args);
    } finally {
      if (operation) hooks.after(operation);
      executing = outer;
      enter(before);
    }
  }

  bind(fn, thisArg = undefined) {
    checkFunction(fn, 'fn');
    const resource = this;
    const bound = thisArg === undefined
      ? function (...args) {
        return resource.runInAsyncScope(fn, this, ...args);
      }
      : (...args) => resource.runInAsyncScope(fn, thisArg, ...args);
    Object.defineProperty(bound, 'length', { value: fn.length, configurable: true });
    return bound;
  }

  asyncId() {
    return this.#id;
  }

  triggerAsyncId() {
    return this.#trigger;
  }

  emitDestroy() {
    if (this.#operation) hooks.destroyResource(this.#operation);
    return this;
  }
}

/** These are only there if the program names them. */
export const { createHook, executionAsyncId, executionAsyncResource, triggerAsyncId } = hooks ?? {};

const PROVIDERS = [
  'NONE', 'DIRHANDLE', 'DNSCHANNEL', 'ELDHISTOGRAM', 'FILEHANDLE', 'FILEHANDLECLOSEREQ', 'BLOBREADER',
  'FSEVENTWRAP', 'FSREQCALLBACK', 'FSREQPROMISE', 'GETADDRINFOREQWRAP', 'GETNAMEINFOREQWRAP',
  'HEAPSNAPSHOT', 'HTTP2SESSION', 'HTTP2STREAM', 'HTTP2PING', 'HTTP2SETTINGS', 'HTTPINCOMINGMESSAGE',
  'HTTPCLIENTREQUEST', 'JSSTREAM', 'JSUDPWRAP', 'MESSAGEPORT', 'PIPECONNECTWRAP', 'PIPESERVERWRAP',
  'PIPEWRAP', 'PROCESSWRAP', 'PROMISE', 'QUERYWRAP', 'QUIC_ENDPOINT', 'QUIC_LOGSTREAM', 'QUIC_PACKET',
  'QUIC_SESSION', 'QUIC_STREAM', 'QUIC_UDP', 'SHUTDOWNWRAP', 'SIGNALWRAP', 'STATWATCHER', 'STREAMPIPE',
  'TCPCONNECTWRAP', 'TCPSERVERWRAP', 'TCPWRAP', 'TTYWRAP', 'UDPSENDWRAP', 'UDPWRAP', 'SIGINTWATCHDOG',
  'WORKER', 'WORKERCPUPROFILE', 'WORKERCPUUSAGE', 'WORKERHEAPSNAPSHOT', 'WORKERHEAPSTATISTICS',
  'WRITEWRAP', 'ZLIB', 'CHECKPRIMEREQUEST', 'PBKDF2REQUEST', 'KEYPAIRGENREQUEST', 'KEYGENREQUEST',
  'KEYEXPORTREQUEST', 'CIPHERREQUEST', 'DERIVEBITSREQUEST', 'HASHREQUEST', 'RANDOMBYTESREQUEST',
  'RANDOMPRIMEREQUEST', 'SCRYPTREQUEST', 'SIGNREQUEST', 'TLSWRAP', 'VERIFYREQUEST',
];
/** The types of Node's own operations. The runtime has some of them. */
export const asyncWrapProviders = Object.freeze({
  __proto__: null,
  ...Object.fromEntries(PROVIDERS.map((name, index) => [name, index])),
});

export default {
  AsyncLocalStorage,
  AsyncResource,
  asyncWrapProviders,
  createHook,
  executionAsyncId,
  executionAsyncResource,
  triggerAsyncId,
};
