// node:diagnostics_channel.

import { checkFunction, invalidArgumentType } from 'internal/errors';

/** What a subscriber throws doesn't reach the publisher. */
function throwLater(error) {
  process.nextTick(() => {
    throw error;
  });
}

/** The channels by name, which are only kept while they have subscribers or something uses them. */
const channels = new Map();
const unused = new FinalizationRegistry((name) => {
  if (channels.get(name)?.deref() === undefined) channels.delete(name);
});
const inUse = new Set();

export class Channel {
  #subscribers = [];
  #stores = new Map();

  constructor(name) {
    this.name = name;
    channels.set(name, new WeakRef(this));
    unused.register(this, name);
  }

  #update() {
    if (this.hasSubscribers) inUse.add(this);
    else inUse.delete(this);
  }

  get hasSubscribers() {
    return this.#subscribers.length > 0 || this.#stores.size > 0;
  }

  subscribe(subscription) {
    checkFunction(subscription, 'subscription');
    // Those a message is being published to stay the same.
    this.#subscribers = [...this.#subscribers, subscription];
    this.#update();
  }

  unsubscribe(subscription) {
    const index = this.#subscribers.indexOf(subscription);
    if (index === -1) return false;
    this.#subscribers = this.#subscribers.toSpliced(index, 1);
    this.#update();
    return true;
  }

  bindStore(store, transform) {
    this.#stores.set(store, transform);
    this.#update();
  }

  unbindStore(store) {
    const wasBound = this.#stores.delete(store);
    this.#update();
    return wasBound;
  }

  publish(data) {
    for (const subscriber of this.#subscribers) {
      try {
        subscriber(data, this.name);
      } catch (error) {
        throwLater(error);
      }
    }
  }

  runStores(data, run, self, ...values) {
    let next = () => {
      this.publish(data);
      return Reflect.apply(run, self, values);
    };
    for (const [store, transform = (value) => value] of this.#stores) {
      const inner = next;
      next = () => {
        let context;
        try {
          context = transform(data);
        } catch (error) {
          throwLater(error);
          return inner();
        }
        return store.run(context, inner);
      };
    }
    return next();
  }
}

export function channel(name) {
  const known = channels.get(name)?.deref();
  if (known) return known;
  if (typeof name !== 'string' && typeof name !== 'symbol') {
    throw invalidArgumentType('channel', 'one of type string or symbol', name);
  }
  return new Channel(name);
}

export const subscribe = (name, subscription) => channel(name).subscribe(subscription);
export const unsubscribe = (name, subscription) => channel(name).unsubscribe(subscription);
export const hasSubscribers = (name) => channels.get(name)?.deref()?.hasSubscribers ?? false;

const EVENTS = ['start', 'end', 'asyncStart', 'asyncEnd', 'error'];

function eventChannel(source, event) {
  if (typeof source === 'string') return channel(`tracing:${source}:${event}`);
  if (typeof source !== 'object' || source === null) {
    throw invalidArgumentType(
      'nameOrChannels',
      'of type string or an instance of TracingChannel or Object',
      source,
    );
  }
  const own = source[event];
  if (!(own instanceof Channel)) {
    throw invalidArgumentType(`nameOrChannels.${event}`, 'an instance of Channel', own);
  }
  return own;
}

class TracingChannel {
  constructor(source) {
    for (const event of EVENTS) {
      Object.defineProperty(this, event, { value: eventChannel(source, event) });
    }
  }

  get hasSubscribers() {
    return EVENTS.some((event) => this[event]?.hasSubscribers);
  }

  subscribe(handlers) {
    for (const event of EVENTS) {
      if (handlers[event]) this[event]?.subscribe(handlers[event]);
    }
  }

  unsubscribe(handlers) {
    let areAllGone = true;
    for (const event of EVENTS) {
      if (handlers[event] && !this[event]?.unsubscribe(handlers[event])) areAllGone = false;
    }
    return areAllGone;
  }

  #fail(context, error) {
    context.error = error;
    this.error.publish(context);
  }

  /** Runs what `run` starts, between the events `start` and `end`. */
  #trace(context, run) {
    return this.start.runStores(context, () => {
      try {
        return run();
      } catch (error) {
        this.#fail(context, error);
        throw error;
      } finally {
        this.end.publish(context);
      }
    });
  }

  traceSync(run, context = {}, self = undefined, ...values) {
    if (!this.hasSubscribers) return Reflect.apply(run, self, values);
    return this.#trace(context, () => {
      context.result = Reflect.apply(run, self, values);
      return context.result;
    });
  }

  tracePromise(run, context = {}, self = undefined, ...values) {
    if (!this.hasSubscribers) return Reflect.apply(run, self, values);
    const settle = () => {
      this.asyncStart.publish(context);
      this.asyncEnd.publish(context);
    };
    return this.#trace(context, () => {
      const result = Reflect.apply(run, self, values);
      const promise = result instanceof Promise ? result : Promise.resolve(result);
      return promise.then(
        (value) => {
          context.result = value;
          settle();
          return value;
        },
        (error) => {
          this.#fail(context, error);
          settle();
          return Promise.reject(error);
        },
      );
    });
  }

  traceCallback(run, position = -1, context = {}, self = undefined, ...values) {
    if (!this.hasSubscribers) return Reflect.apply(run, self, values);
    const channels = this;
    const callback = values.at(position);
    checkFunction(callback, 'callback');
    function traced(error, result) {
      if (error) channels.#fail(context, error);
      else context.result = result;
      channels.asyncStart.runStores(context, () => {
        try {
          return Reflect.apply(callback, this, arguments);
        } finally {
          channels.asyncEnd.publish(context);
        }
      });
    }
    values.splice(position, 1, traced);
    return this.#trace(context, () => Reflect.apply(run, self, values));
  }
}

export const tracingChannel = (source) => new TracingChannel(source);

export default { channel, hasSubscribers, subscribe, tracingChannel, unsubscribe, Channel };
