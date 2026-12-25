// `mock.timers`: timers and dates of a time that only passes when a test says so.

import { addAbortListener, EventEmitter, on } from 'events';
import {
  AbortError,
  checkArray,
  checkNumber,
  checkString,
  codedError,
  invalidArgumentType,
  invalidArgumentValue,
} from 'internal/errors';
import { provide } from 'internal/optional';
import timers from 'timers';
import timersPromises from 'timers/promises';

const APIS = ['setTimeout', 'setInterval', 'setImmediate', 'Date', 'scheduler.wait'];
const TIMEOUT_MAX = 2 ** 31 - 1;

const invalidState = (message) => codedError(Error, 'ERR_INVALID_STATE', `Invalid state: ${message}`);
const isBefore = (a, b) => a.runAt < b.runAt || (a.runAt === b.runAt && a.id < b.id);

class Timeout {
  constructor(id, callback, runAt, interval, args) {
    this.id = id;
    this.callback = callback;
    this.runAt = runAt;
    this.interval = interval;
    this.args = args;
  }

  hasRef() {
    return true;
  }

  ref() {
    return this;
  }

  unref() {
    return this;
  }

  refresh() {
    return this;
  }
}

/** A heap, whose order Node shows: `runAll` goes by its last element. */
class Queue {
  #heap = [];

  get first() {
    return this.#heap[0];
  }

  get last() {
    return this.#heap.at(-1);
  }

  insert(timer) {
    this.#heap.push(timer);
    this.#rise(this.#heap.length - 1);
  }

  remove(timer) {
    const index = this.#heap.indexOf(timer);
    if (index === -1) return false;
    const last = this.#heap.pop();
    if (index < this.#heap.length) {
      this.#heap[index] = last;
      if (index > 0 && isBefore(last, this.#heap[(index - 1) >> 1])) this.#rise(index);
      else this.#sink(index);
    }
    return true;
  }

  clear() {
    this.#heap = [];
  }

  #rise(index) {
    const heap = this.#heap;
    const timer = heap[index];
    while (index > 0) {
      const parent = (index - 1) >> 1;
      if (!isBefore(timer, heap[parent])) break;
      heap[index] = heap[parent];
      index = parent;
    }
    heap[index] = timer;
  }

  #sink(index) {
    const heap = this.#heap;
    const timer = heap[index];
    for (;;) {
      let child = 2 * index + 1;
      if (child >= heap.length) break;
      if (child + 1 < heap.length && isBefore(heap[child + 1], heap[child])) child++;
      if (!isBefore(heap[child], timer)) break;
      heap[index] = heap[child];
      index = child;
    }
    heap[index] = timer;
  }
}

/** Rejects when the signal of the options of a timer aborts it. */
function onAbort(signal, listener) {
  if (signal === undefined) return undefined;
  if (signal === null || typeof signal !== 'object' || !('aborted' in signal)) {
    throw invalidArgumentType('options.signal', 'an instance of AbortSignal', signal);
  }
  const error = () => new AbortError(undefined, { cause: signal.reason });
  if (signal.aborted) throw error();
  return addAbortListener(signal, () => listener(error()));
}

export class MockTimers {
  #now = 0;
  #isEnabled = false;
  #lastId = 0;
  #queue = new Queue();
  /** What `enable` replaced: objects, names and descriptors */
  #replaced = [];

  constructor() {
    process.emitWarning(
      'The MockTimers API is an experimental feature and might change at any time',
      'ExperimentalWarning',
    );
  }

  #create(isInterval, callback, delay, ...args) {
    if (delay > TIMEOUT_MAX) delay = 1;
    const timer = new Timeout(++this.#lastId, callback, this.#now + delay, isInterval ? delay : undefined, args);
    this.#queue.insert(timer);
    return timer;
  }

  #clear = (timer) => {
    if (this.#queue.remove(timer)) timer.interval = undefined;
  };

  #setTimeout = (callback, delay, ...args) => this.#create(false, callback, delay, ...args);
  #setInterval = (callback, delay, ...args) => this.#create(true, callback, delay, ...args);
  #setImmediate = (callback, ...args) => this.#create(false, callback, -1, ...args);

  async #wait(delay, value, options) {
    const { promise, resolve, reject } = Promise.withResolvers();
    const listener = onAbort(options?.signal, reject);
    const timer = this.#create(false, resolve, delay);
    try {
      await promise;
      return value;
    } finally {
      listener?.[Symbol.dispose]();
      this.#clear(timer);
    }
  }

  async *#repeat(delay, value, options) {
    const emitter = new EventEmitter();
    const listener = onAbort(options?.signal, (error) => emitter.emit('error', error));
    const events = on(emitter, 'data');
    const timer = this.#create(true, () => emitter.emit('data'), delay);
    try {
      // eslint-disable-next-line no-unused-vars
      for await (const _ of events) yield value;
    } finally {
      listener?.[Symbol.dispose]();
      this.#clear(timer);
    }
  }

  /** `Date`, with the time of the mock where it takes none. */
  #createDate() {
    const Original = globalThis.Date;
    if (Original.isMock) throw invalidState('Date is already being mocked!');
    const time = () => this.#now;
    // eslint-disable-next-line no-unused-vars
    function MockDate(year, month, date, hours, minutes, seconds, ms) {
      if (!new.target) return Original.prototype.toString.call(new Original(time()));
      return arguments.length === 0 ? new Original(time()) : new Original(...arguments);
    }
    const { prototype, ...properties } = Object.getOwnPropertyDescriptors(Original);
    Object.defineProperties(MockDate, properties);
    MockDate.now = function now() {
      return time();
    };
    MockDate.toString = function toString() {
      return Function.prototype.toString.call(Original);
    };
    Object.defineProperties(MockDate, {
      isMock: { enumerable: true, value: true },
    });
    MockDate.prototype = prototype.value;
    return MockDate;
  }

  #replace(object, name, value) {
    this.#replaced.push([object, name, Object.getOwnPropertyDescriptor(object, name)]);
    object[name] = value;
  }

  #replaceApi(api) {
    if (api === 'Date') {
      this.#replace(globalThis, 'Date', this.#createDate());
      return;
    }
    if (api === 'scheduler.wait') {
      this.#replace(timersPromises.scheduler, 'wait', (delay, options) => this.#wait(delay, undefined, options));
      return;
    }
    const kind = api.slice('set'.length);
    const start = { Timeout: this.#setTimeout, Interval: this.#setInterval, Immediate: this.#setImmediate }[kind];
    for (const object of [globalThis, timers]) {
      this.#replace(object, api, start);
      this.#replace(object, `clear${kind}`, this.#clear);
    }
    const promised = {
      Timeout: (delay, value, options) => this.#wait(delay, value, options),
      Interval: (delay, value, options) => this.#repeat(delay, value, options),
      Immediate: (value, options) => this.#wait(-1, value, options),
    };
    this.#replace(timersPromises, api, promised[kind]);
  }

  #checkEnabled() {
    if (!this.#isEnabled) {
      throw invalidState('You should enable MockTimers first by calling the .enable function');
    }
  }

  #checkTime(time) {
    if (time < 0) throw invalidArgumentValue('time', 'positive integer', time);
  }

  enable(options = {}) {
    if (this.#isEnabled) throw invalidState('MockTimers is already enabled!');
    let { now, apis } = { ...options };
    if (Number.isNaN(now)) {
      throw invalidArgumentValue('now', now, `epoch must be a positive integer received ${now}`);
    }
    now ||= 0;
    apis ||= APIS;
    checkArray(apis, 'options.apis');
    apis.forEach((api, index) => checkString(api, `options.apis[${index}]`));
    for (const api of apis) {
      if (!APIS.includes(api)) {
        throw invalidArgumentValue('options.apis', api, `option ${api} is not supported`);
      }
    }
    if (now instanceof Date) {
      now = now.getTime();
    } else {
      checkNumber(now, 'initialTime');
      this.#checkTime(now);
    }
    this.#now = now;
    for (const api of apis) this.#replaceApi(api);
    this.#isEnabled = true;
  }

  tick(time = 1) {
    this.#checkEnabled();
    this.#checkTime(time);
    this.#now += time;
    for (let timer = this.#queue.first; timer && timer.runAt <= this.#now; timer = this.#queue.first) {
      Reflect.apply(timer.callback, undefined, timer.args);
      // The callback may have cleared it, or added one that comes before.
      if (this.#queue.first?.id === timer.id) this.#queue.remove(timer);
      if (timer.interval !== undefined) {
        timer.runAt += timer.interval;
        this.#queue.insert(timer);
      }
    }
  }

  setTime(time = 0) {
    checkNumber(time, 'time');
    this.#checkTime(time);
    this.#checkEnabled();
    this.#now = time;
  }

  runAll() {
    this.#checkEnabled();
    const { last } = this.#queue;
    if (last) this.tick(last.runAt - this.#now);
  }

  reset() {
    if (!this.#isEnabled) return;
    for (const [object, name, descriptor] of this.#replaced) Object.defineProperty(object, name, descriptor);
    this.#replaced = [];
    this.#isEnabled = false;
    this.#now = 0;
    this.#queue.clear();
  }

  [Symbol.dispose]() {
    this.reset();
  }
}

provide('test/timers', { MockTimers });
