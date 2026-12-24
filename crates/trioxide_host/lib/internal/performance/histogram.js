// The histograms of `node:perf_hooks`.

import { checkInteger, checkObject, codedError, invalidArgumentType, outOfRange } from 'internal/errors';
import { provide } from 'internal/optional';
import {
  INTERNAL, custom, defineClone, illegalConstructor, invalidThis, invalidValue,
} from 'internal/streams/common';
import { show } from 'internal/performance/timeline';
import { histogram } from 'native:histogram';

const MAX = Number.MAX_SAFE_INTEGER;
const MAX_BIGINT = 2n ** 63n - 1n;

let handleOf;

export class Histogram {
  /** Does what its first argument names. */
  #handle;
  #percentiles;

  static {
    handleOf = (object, name = 'Histogram') => {
      if (Object(object) !== object || !(#handle in object)) throw invalidThis(name);
      return object.#handle;
    };
  }

  constructor(token = undefined, handle = undefined, percentiles = new Map()) {
    if (token !== INTERNAL) throw illegalConstructor();
    this.#handle = handle;
    this.#percentiles = percentiles;
  }

  get count() {
    return Number(this.countBigInt);
  }

  get countBigInt() {
    return handleOf(this)('count');
  }

  get min() {
    return Number(this.minBigInt);
  }

  get minBigInt() {
    return handleOf(this)('min');
  }

  get max() {
    return Number(this.maxBigInt);
  }

  get maxBigInt() {
    return handleOf(this)('max');
  }

  get mean() {
    return handleOf(this)('mean');
  }

  get exceeds() {
    return Number(this.exceedsBigInt);
  }

  get exceedsBigInt() {
    return handleOf(this)('exceeds');
  }

  get stddev() {
    return handleOf(this)('stddev');
  }

  percentile(percentile) {
    return Number(this.percentileBigInt(percentile));
  }

  percentileBigInt(percentile) {
    const handle = handleOf(this);
    if (typeof percentile !== 'number') throw invalidArgumentType('percentile', 'of type number', percentile);
    if (!(percentile > 0 && percentile <= 100)) throw outOfRange('percentile', '> 0 && <= 100', percentile);
    return handle('percentile', percentile);
  }

  /** The same map each time. */
  get percentiles() {
    const all = this.percentilesBigInt;
    for (const [percentile, value] of all) all.set(percentile, Number(value));
    return all;
  }

  get percentilesBigInt() {
    const all = handleOf(this)('percentiles');
    this.#percentiles.clear();
    for (const [percentile, value] of all) this.#percentiles.set(percentile, value);
    return this.#percentiles;
  }

  reset() {
    handleOf(this)('reset');
  }

  toJSON() {
    const { count, min, max, mean, exceeds, stddev, percentiles } = this;
    return { count, min, max, mean, exceeds, stddev, percentiles: Object.fromEntries(percentiles) };
  }

  [custom](depth, options, inspect) {
    const content = () => {
      const { min, max, mean, exceeds, stddev, count, percentiles } = this;
      return { min, max, mean, exceeds, stddev, count, percentiles };
    };
    return show(this, 'Histogram', content, depth, options, inspect);
  }
}
// Copies count together, on other threads too.
defineClone(Histogram, {
  name: 'Histogram',
  clone: (object) => new Histogram(INTERNAL, handleOf(object)),
  send: (object) => handleOf(object),
  receive: (handle) => new Histogram(INTERNAL, handle),
});

let isRecordable;

class RecordableHistogram extends Histogram {
  #isRecordable = true;

  static {
    isRecordable = (value) => Object(value) === value && #isRecordable in value;
  }

  static #check(value) {
    if (!isRecordable(value)) throw invalidThis('RecordableHistogram');
    return handleOf(value);
  }

  record(value) {
    const handle = RecordableHistogram.#check(this);
    if (typeof value !== 'bigint') {
      checkInteger(value, 'val', 1);
    } else if (value < 1n || value > MAX_BIGINT) {
      throw codedError(RangeError, 'ERR_OUT_OF_RANGE', 'value is out of range');
    }
    handle('record', value);
  }

  recordDelta() {
    RecordableHistogram.#check(this)('recordDelta');
  }

  add(other) {
    const handle = RecordableHistogram.#check(this);
    if (!isRecordable(other)) throw invalidArgumentType('other', 'an instance of RecordableHistogram', other);
    const from = handleOf(other);
    for (const [value, count] of from('values')) handle('add', value, count);
    handle('merge', from('count'), from('exceeds'), from('previous'));
  }
}
defineClone(RecordableHistogram, {
  name: 'RecordableHistogram',
  clone: (object) => createRecordable(handleOf(object)),
  send: (object) => handleOf(object),
  receive: createRecordable,
});

function createRecordable(handle) {
  const object = new RecordableHistogram(INTERNAL, handle);
  object.constructor = RecordableHistogram;
  return object;
}

export function createHistogram(options = {}) {
  checkObject(options, 'options');
  const { lowest = 1, highest = MAX, figures = 3 } = options;
  if (typeof lowest !== 'bigint') checkInteger(lowest, 'options.lowest', 1, MAX);
  if (typeof highest !== 'bigint') {
    checkInteger(highest, 'options.highest', 2 * lowest, MAX);
  } else if (highest < 2n * lowest) {
    throw invalidValue(RangeError, 'property', 'options.highest', highest);
  }
  checkInteger(figures, 'options.figures', 1, 5);
  return createRecordable(histogram(lowest, highest, figures));
}

provide('isRecordable', isRecordable);
