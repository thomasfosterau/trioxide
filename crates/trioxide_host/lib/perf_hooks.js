// node:perf_hooks

import { checkInteger, checkObject } from 'internal/errors';
import {
  Performance,
  PerformanceEntry,
  PerformanceMark,
  PerformanceMeasure,
  PerformanceObserver,
  PerformanceObserverEntryList,
  PerformanceResourceTiming,
  performance,
} from 'internal/performance';
import { Histogram, createHistogram } from 'internal/performance/histogram';
import { INTERNAL, invalidThis } from 'internal/streams/common';
import { histogram } from 'native:histogram';

const { clearInterval, setInterval } = globalThis;

/** Nanoseconds */
const HOUR = 3.6e12;

const constants = Object.defineProperties({}, Object.fromEntries(Object.entries({
  NODE_PERFORMANCE_GC_MAJOR: 4,
  NODE_PERFORMANCE_GC_MINOR: 1,
  NODE_PERFORMANCE_GC_INCREMENTAL: 8,
  NODE_PERFORMANCE_GC_WEAKCB: 16,
  NODE_PERFORMANCE_GC_FLAGS_NO: 0,
  NODE_PERFORMANCE_GC_FLAGS_CONSTRUCT_RETAINED: 2,
  NODE_PERFORMANCE_GC_FLAGS_FORCED: 4,
  NODE_PERFORMANCE_GC_FLAGS_SYNCHRONOUS_PHANTOM_PROCESSING: 8,
  NODE_PERFORMANCE_GC_FLAGS_ALL_AVAILABLE_GARBAGE: 16,
  NODE_PERFORMANCE_GC_FLAGS_ALL_EXTERNAL_MEMORY: 32,
  NODE_PERFORMANCE_GC_FLAGS_SCHEDULE_IDLE: 64,
}).map(([name, value]) => [name, { value, enumerable: true }])));

/** What Node calls the map that such a histogram has. */
class SafeMap extends Map {}

/** How long the event loop takes from one turn of a timer to the next. */
class ELDHistogram extends Histogram {
  #resolution;
  #record;
  #timer;

  constructor(token = undefined, resolution = undefined) {
    const handle = token === INTERNAL ? histogram(1, HOUR, 3) : undefined;
    super(token, handle, new SafeMap());
    this.#resolution = resolution;
    this.#record = () => handle('recordDelta');
  }

  static #check(value) {
    if (Object(value) !== value || !(#timer in value)) throw invalidThis('ELDHistogram');
  }

  enable() {
    ELDHistogram.#check(this);
    if (this.#timer !== undefined) return false;
    this.#timer = setInterval(this.#record, this.#resolution).unref();
    return true;
  }

  disable() {
    ELDHistogram.#check(this);
    if (this.#timer === undefined) return false;
    clearInterval(this.#timer);
    this.#timer = undefined;
    return true;
  }
}

function monitorEventLoopDelay(options = {}) {
  checkObject(options, 'options');
  const { resolution = 10 } = options;
  checkInteger(resolution, 'options.resolution', 1);
  return new ELDHistogram(INTERNAL, resolution);
}

export {
  Performance,
  PerformanceEntry,
  PerformanceMark,
  PerformanceMeasure,
  PerformanceObserver,
  PerformanceObserverEntryList,
  PerformanceResourceTiming,
  constants,
  createHistogram,
  monitorEventLoopDelay,
  performance,
};
const all = {
  Performance,
  PerformanceEntry,
  PerformanceMark,
  PerformanceMeasure,
  PerformanceObserver,
  PerformanceObserverEntryList,
  PerformanceResourceTiming,
  monitorEventLoopDelay,
  createHistogram,
  performance,
};
export default Object.defineProperty(all, 'constants', { value: constants, enumerable: true });
