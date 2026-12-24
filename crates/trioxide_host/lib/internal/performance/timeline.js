// The performance timeline: entries, what is buffered of them, and who observes them.

import { checkFunction, checkObject, codedError, invalidArgumentType, invalidArgumentValue } from 'internal/errors';
import { provide } from 'internal/optional';
import { INTERNAL, custom, defineInterface, illegalConstructor, invalidThis } from 'internal/streams/common';
import { now } from 'native:performance';

const { setImmediate } = globalThis;

const SUPPORTED = Object.freeze(['dns', 'function', 'gc', 'http', 'http2', 'mark', 'measure', 'net', 'resource']);

export function missingArguments(...names) {
  const listed = names.map((name) => `"${name}"`).join(' and ');
  const message = `The ${listed} ${names.length === 1 ? 'argument' : 'arguments'} must be specified`;
  return codedError(TypeError, 'ERR_MISSING_ARGS', message);
}

/** Shows an object as something else, unless it's too deep in others. */
export function show(object, name, content, depth, options, inspect) {
  if (depth < 0) return `[${object.constructor.name}]`;
  return `${name} ${inspect(content(), { ...options, depth: options.depth == null ? null : options.depth - 1 })}`;
}

export function makeEnumerable(prototype, names) {
  for (const name of names) Object.defineProperty(prototype, name, { enumerable: true });
}

export class PerformanceEntry {
  #name;
  #entryType;
  #startTime;
  #duration;

  constructor(token = undefined, name = undefined, entryType = undefined, startTime = undefined, duration = undefined) {
    if (token !== INTERNAL) throw illegalConstructor();
    this.#name = name;
    this.#entryType = entryType;
    this.#startTime = startTime;
    this.#duration = duration;
  }

  static #check(value) {
    if (Object(value) !== value || !(#name in value)) throw invalidThis('PerformanceEntry');
    return value;
  }

  get name() {
    return PerformanceEntry.#check(this).#name;
  }

  get entryType() {
    return PerformanceEntry.#check(this).#entryType;
  }

  get startTime() {
    return PerformanceEntry.#check(this).#startTime;
  }

  get duration() {
    return PerformanceEntry.#check(this).#duration;
  }

  toJSON() {
    const { name, entryType, startTime, duration } = PerformanceEntry.#check(this);
    return { name, entryType, startTime, duration };
  }

  [custom](depth, options, inspect) {
    return show(this, this.constructor.name, () => this.toJSON(), depth, options, inspect);
  }
}
makeEnumerable(PerformanceEntry.prototype, ['name', 'entryType', 'startTime', 'duration', 'toJSON']);

/** An entry of Node's own. */
class PerformanceNodeEntry extends PerformanceEntry {
  #detail;

  constructor(name, entryType, startTime, detail) {
    super(INTERNAL, name, entryType, startTime, now() - startTime);
    this.#detail = detail;
  }

  get detail() {
    return this.#detail;
  }

  toJSON() {
    return { ...super.toJSON(), detail: this.#detail };
  }
}

const buffers = { __proto__: null, mark: [], measure: [], resource: [] };

const byStartTime = (one, other) => one.startTime - other.startTime;

/** Adds an entry to the ones that `performance` returns. */
export function buffer(entry) {
  buffers[entry.entryType].push(entry);
}

export const bufferedCount = (type) => buffers[type].length;

export function clearBuffer(type, name) {
  buffers[type] = name === undefined ? [] : buffers[type].filter((entry) => entry.name !== name);
}

export function bufferedEntries(name = undefined, type = undefined) {
  let entries;
  if (type === undefined) entries = [...buffers.mark, ...buffers.measure, ...buffers.resource];
  else entries = [...buffers[type] ?? []];
  if (name !== undefined) entries = entries.filter((entry) => entry.name === name);
  return entries.sort(byStartTime);
}

export class PerformanceObserverEntryList {
  #entries;

  constructor(token = undefined, entries = []) {
    if (token !== INTERNAL) throw illegalConstructor();
    this.#entries = entries.sort(byStartTime);
  }

  static #check(value) {
    if (Object(value) !== value || !(#entries in value)) throw invalidThis('PerformanceObserverEntryList');
    return value.#entries;
  }

  getEntries() {
    return [...PerformanceObserverEntryList.#check(this)];
  }

  getEntriesByType(type) {
    const entries = PerformanceObserverEntryList.#check(this);
    if (arguments.length === 0) throw missingArguments('type');
    const wanted = `${type}`;
    return entries.filter(({ entryType }) => entryType === wanted);
  }

  getEntriesByName(name, type = undefined) {
    const entries = PerformanceObserverEntryList.#check(this);
    if (arguments.length === 0) throw missingArguments('name');
    const wanted = `${name}`;
    return entries.filter((entry) => entry.name === wanted && (type == null || entry.entryType === type));
  }

  [custom](depth, options, inspect) {
    return show(this, 'PerformanceObserverEntryList', () => this.#entries, depth, options, inspect);
  }
}
defineInterface(PerformanceObserverEntryList, ['getEntries', 'getEntriesByType', 'getEntriesByName']);

const observers = new Set();
let pending = new Set();
let isDispatching = false;
let dispatch;
let offer;
/** How many observers there are of each type */
const counts = { __proto__: null };

function schedule(observer) {
  pending.add(observer);
  if (isDispatching) return;
  isDispatching = true;
  setImmediate(() => {
    isDispatching = false;
    const all = pending;
    pending = new Set();
    for (const it of [...all]) dispatch(it);
  });
}

function invalidModification(kind) {
  return new DOMException(`PerformanceObserver can not change to ${kind}`, 'InvalidModificationError');
}

export class PerformanceObserver {
  #entries = [];
  #entryTypes = new Set();
  /** Whether it was given a list of types, once it was given any */
  #isMultiple;
  #callback;

  static {
    offer = (observer, entry) => {
      if (!observer.#entryTypes.has(entry.entryType)) return;
      observer.#entries.push(entry);
      schedule(observer);
    };
    dispatch = (observer) => {
      const list = new PerformanceObserverEntryList(INTERNAL, observer.takeRecords());
      Reflect.apply(observer.#callback, observer, [list, observer]);
    };
  }

  constructor(callback) {
    checkFunction(callback, 'callback');
    this.#callback = callback;
  }

  observe(options = {}) {
    checkObject(options, 'options');
    const { entryTypes, type, buffered } = options;
    if (entryTypes === undefined && type === undefined) {
      throw missingArguments('options.entryTypes', 'options.type');
    }
    if (entryTypes != null && type != null) {
      const reason = 'options.entryTypes can not set with options.type together';
      throw invalidArgumentValue('options.entryTypes', entryTypes, reason);
    }
    if (this.#isMultiple === undefined) this.#isMultiple = type === undefined;
    else if (!this.#isMultiple && entryTypes !== undefined) throw invalidModification('multiple observations');
    else if (this.#isMultiple && type !== undefined) throw invalidModification('single observation');

    if (this.#isMultiple) {
      if (!Array.isArray(entryTypes)) throw invalidArgumentType('options.entryTypes', 'string[]', entryTypes);
      this.#forgetTypes();
      for (const name of entryTypes) if (SUPPORTED.includes(name)) this.#addType(name);
    } else {
      if (!SUPPORTED.includes(type)) return;
      this.#addType(type);
      if (buffered) {
        this.#entries.push(...bufferedEntries(undefined, type));
        schedule(this);
      }
    }
    if (this.#entryTypes.size > 0) observers.add(this);
    else this.disconnect();
  }

  #addType(type) {
    if (this.#entryTypes.has(type)) return;
    this.#entryTypes.add(type);
    counts[type] = (counts[type] ?? 0) + 1;
  }

  #forgetTypes() {
    for (const type of this.#entryTypes) counts[type]--;
    this.#entryTypes.clear();
  }

  disconnect() {
    this.#forgetTypes();
    observers.delete(this);
    pending.delete(this);
    this.#entries = [];
    this.#isMultiple = undefined;
  }

  takeRecords() {
    const entries = this.#entries;
    this.#entries = [];
    return entries;
  }

  static get supportedEntryTypes() {
    return SUPPORTED;
  }

  [custom](depth, options, inspect) {
    const content = () => ({
      connected: observers.has(this),
      pending: pending.has(this),
      entryTypes: [...this.#entryTypes],
      buffer: this.#entries,
    });
    return show(this, 'PerformanceObserver', content, depth, options, inspect);
  }
}
defineInterface(PerformanceObserver, ['observe', 'disconnect', 'takeRecords']);

/** Gives an entry to those that observe its type. */
export function enqueue(entry) {
  for (const observer of observers) offer(observer, entry);
}

/** Whether something observes a type, for modules that only then make entries of it. */
const isObserved = (type) => counts[type] > 0;

/** An entry for something that began at `startTime` and ends now. */
export function finish(name, type, startTime, detail) {
  const entry = new PerformanceNodeEntry(name, type, startTime, detail);
  enqueue(entry);
  return entry;
}

provide('timeline', { isObserved, finish });
