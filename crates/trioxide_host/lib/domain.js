// `node:domain`: objects that hear of the errors of what they cause. The domain is part of the async
// context, so that it is back when the runtime calls something that was given to it in a domain.

import { EventEmitter } from 'events';
import { codedError } from 'internal/errors';
import { provide } from 'internal/optional';
import { current, enter as enterContext } from 'native:async_context';
import process from 'process';

const KEY = { name: 'domain' };
/** The domains that were entered and not left, until the runtime calls something else */
const stack = [];
/** What the context holds if `stack` belongs to it */
let live;
let value = null;

/** The active domain, which is the last on the stack unless a program sets `process.domain` */
export let active = null;

function read() {
  const entry = current()?.get(KEY);
  if (entry !== live) {
    live = entry;
    stack.length = 0;
    if (entry) stack.push(entry.domain);
    active = value = entry ? entry.domain : undefined;
  }
  return value;
}

function activate(domain) {
  const context = new Map(current());
  live = domain ? { domain } : undefined;
  if (live) context.set(KEY, live);
  else context.delete(KEY);
  enterContext(context.size > 0 ? context : undefined);
  active = value = domain;
}

const activateLast = () => activate(stack.at(-1));

function clear() {
  stack.length = 0;
  activate(null);
}

const hears = (emitter) => emitter.listenerCount('error') > 0;

function mark(object, domain) {
  Object.defineProperty(object, 'domain', { configurable: true, enumerable: false, value: domain, writable: true });
}

export class Domain extends EventEmitter {
  constructor() {
    super();
    this.members = [];
  }

  _errorHandler(error) {
    if ((typeof error === 'object' && error !== null) || typeof error === 'function') {
      mark(error, this);
      error.domainThrown = true;
    }
    // Its listeners don't run in the domain itself.
    while (read() === this) this.exit();
    let isCaught = false;
    if (stack.length === 0) {
      if (hears(this)) isCaught = this.emit('error', error);
    } else {
      try {
        isCaught = this.emit('error', error);
      } catch (other) {
        if (stack.length === 0) throw other;
        activateLast();
        isCaught = value._errorHandler(other);
      }
    }
    clear();
    return isCaught;
  }

  enter() {
    read();
    stack.push(this);
    activate(this);
  }

  exit() {
    read();
    const index = stack.lastIndexOf(this);
    if (index === -1) return;
    stack.splice(index);
    activateLast();
  }

  add(emitter) {
    if (emitter.domain === this) return;
    if (emitter.domain) emitter.domain.remove(emitter);
    // Domains that are in each other would never stop handing on their errors.
    if (this.domain && emitter instanceof Domain) {
      for (let own = this.domain; own; own = own.domain) if (own === emitter) return;
    }
    mark(emitter, this);
    this.members.push(emitter);
  }

  remove(emitter) {
    emitter.domain = null;
    const index = this.members.indexOf(emitter);
    if (index !== -1) this.members.splice(index, 1);
  }

  run(callback, ...args) {
    this.enter();
    const result = Reflect.apply(callback, this, args);
    this.exit();
    return result;
  }

  intercept(callback) {
    const domain = this;
    return function runIntercepted(error, ...args) {
      if (error instanceof Error) {
        error.domainBound = callback;
        error.domainThrown = false;
        mark(error, domain);
        domain.emit('error', error);
        return undefined;
      }
      domain.enter();
      const result = Reflect.apply(callback, this, args);
      domain.exit();
      return result;
    };
  }

  bind(callback) {
    const domain = this;
    function runBound(...args) {
      domain.enter();
      const result = Reflect.apply(callback, this, args);
      domain.exit();
      return result;
    }
    mark(runBound, this);
    return runBound;
  }
}
Domain.prototype.members = undefined;

export function createDomain() {
  return new Domain();
}

Object.defineProperty(process, 'domain', {
  enumerable: true,
  configurable: true,
  get: read,
  set(domain) {
    read();
    activate(domain);
  },
});

process.setUncaughtExceptionCaptureCallback = () => {
  throw codedError(
    Error,
    'ERR_DOMAIN_CANNOT_SET_UNCAUGHT_EXCEPTION_CAPTURE',
    'The `domain` module is in use, which is mutually exclusive with calling process.setUncaughtExceptionCaptureCallback()',
  );
};

provide('process/domain', {
  hears() {
    read();
    return stack.some(hears);
  },
  /** Gives an error that nothing caught to the active domain, if one on the stack listens. */
  handle(error) {
    const domain = read();
    if (domain && stack.some(hears)) {
      domain._errorHandler(error);
      return true;
    }
    clear();
    return false;
  },
  /** Gives a rejection that nothing handled to the domain it happened in. */
  reject(reason) {
    const domain = read();
    clear();
    return Boolean(domain) && domain.emit('error', reason);
  },
});

const { init } = EventEmitter;
const { emit } = EventEmitter.prototype;
EventEmitter.usingDomains = true;

EventEmitter.init = function (options) {
  mark(this, null);
  const domain = read();
  if (domain && !(this instanceof Domain)) this.domain = domain;
  return init.call(this, options);
};

EventEmitter.prototype.emit = function (...args) {
  const { domain } = this;
  const [type, error] = args;
  if (domain == null || this === process || (type === 'error' && this.listenerCount(type) > 0)) {
    return Reflect.apply(emit, this, args);
  }
  if (type === 'error') {
    const own = error || codedError(Error, 'ERR_UNHANDLED_ERROR', 'Unhandled error.');
    if (typeof own === 'object') {
      own.domainEmitter = this;
      mark(own, domain);
      own.domainThrown = false;
    }
    // The listeners run in what is around the active domain.
    const before = read();
    const entered = [...stack];
    while (stack.length > 0 && stack.at(-1) === before) stack.pop();
    activate(stack.at(-1) ?? null);
    domain.emit('error', own);
    stack.splice(0, stack.length, ...entered);
    activate(before);
    return false;
  }
  domain.enter();
  const isHeard = Reflect.apply(emit, this, args);
  domain.exit();
  return isHeard;
};

export { stack as _stack, createDomain as create };

export default {
  _stack: stack,
  Domain,
  createDomain,
  create: createDomain,
  get active() {
    return read();
  },
};
